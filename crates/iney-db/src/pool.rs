//! Thread-safe WAL SQLite [`Database`] connection pool, statement-cached [`DbConn`] / [`DbTx`],
//! backup/checkpoint utilities, and table-level change notification bus.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior, params_from_iter};

use crate::config::DbConfig;
use crate::error::DbResult;
use crate::migrations::{Migration, current_schema_version, run_migrations};
use crate::query::{DeleteQuery, Fts5Table, FtsHit, InsertQuery, SelectQuery, UpdateQuery};
use crate::value::{DbRow, FromRow, SqlValue};

type ChangeListener = Arc<dyn Fn() + Send + Sync>;

struct ChangeBus {
    next_id: AtomicU64,
    /// Map of lowercased table name -> list of `(listener_id, callback)`.
    by_table: Mutex<HashMap<String, Vec<(u64, ChangeListener)>>>,
    /// Listeners watching ALL table notifications (`"*"`).
    wildcard: Mutex<Vec<(u64, ChangeListener)>>,
}

impl ChangeBus {
    fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            by_table: Mutex::new(HashMap::new()),
            wildcard: Mutex::new(Vec::new()),
        }
    }

    fn subscribe(&self, tables: &[&str], cb: ChangeListener) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if tables.is_empty() || tables.contains(&"*") {
            if let Ok(mut list) = self.wildcard.lock() {
                list.push((id, cb));
            }
            return id;
        }
        if let Ok(mut map) = self.by_table.lock() {
            for &tbl in tables {
                map.entry(tbl.to_ascii_lowercase())
                    .or_default()
                    .push((id, Arc::clone(&cb)));
            }
        }
        id
    }

    fn unsubscribe(&self, listener_id: u64) {
        if let Ok(mut list) = self.wildcard.lock() {
            list.retain(|(id, _)| *id != listener_id);
        }
        if let Ok(mut map) = self.by_table.lock() {
            for list in map.values_mut() {
                list.retain(|(id, _)| *id != listener_id);
            }
            map.retain(|_, list| !list.is_empty());
        }
    }

    fn notify(&self, tables: &[&str]) {
        let mut callbacks: Vec<(u64, ChangeListener)> = Vec::new();
        if let Ok(wild) = self.wildcard.lock()
            && !wild.is_empty()
        {
            callbacks.extend(wild.iter().cloned());
        }
        if !tables.is_empty()
            && let Ok(map) = self.by_table.lock()
            && !map.is_empty()
        {
            for &tbl in tables {
                let maybe_list = if tbl.bytes().any(|b| b.is_ascii_uppercase()) {
                    let lower = tbl.to_ascii_lowercase();
                    map.get(&lower)
                } else {
                    map.get(tbl)
                };
                if let Some(list) = maybe_list {
                    for (id, cb) in list {
                        if !callbacks.iter().any(|(seen, _)| seen == id) {
                            callbacks.push((*id, Arc::clone(cb)));
                        }
                    }
                }
            }
        }
        for (_, cb) in callbacks {
            cb();
        }
    }
}

/// RAII subscription guard automatically unregistering a table-change listener on drop.
pub struct SubscriptionGuard {
    bus: Arc<ChangeBus>,
    id: u64,
}

impl std::fmt::Debug for SubscriptionGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubscriptionGuard")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Drop for SubscriptionGuard {
    fn drop(&mut self) {
        self.bus.unsubscribe(self.id);
    }
}

struct DatabaseInner {
    path: Option<PathBuf>,
    config: DbConfig,
    writer: Mutex<Connection>,
    readers: Vec<Mutex<Connection>>,
    next_reader: AtomicUsize,
    bus: Arc<ChangeBus>,
}

/// High-performance, `Clone + Send + Sync` SQLite database handle backed by a WAL writer/reader
/// pool, LRU prepared statement cache, transactional migrations, FTS5 search, and reactive table
/// change notifications.
#[derive(Clone)]
pub struct Database {
    inner: Arc<DatabaseInner>,
}

impl std::fmt::Debug for Database {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Database")
            .field("path", &self.inner.path)
            .field("readers", &self.inner.readers.len())
            .field("journal_mode", &self.inner.config.journal_mode)
            .finish_non_exhaustive()
    }
}

fn configure_connection(conn: &Connection, cfg: &DbConfig, is_writer: bool) -> DbResult<()> {
    conn.busy_timeout(cfg.busy_timeout)?;
    conn.set_prepared_statement_cache_capacity(128);
    if is_writer {
        let mut pragmas = format!(
            "PRAGMA journal_mode = {};\nPRAGMA synchronous = {};\nPRAGMA foreign_keys = {};\nPRAGMA cache_size = -{};",
            cfg.journal_mode.as_pragma(),
            cfg.synchronous.as_pragma(),
            if cfg.foreign_keys { "ON" } else { "OFF" },
            cfg.cache_size_kb,
        );
        if cfg.temp_store_memory {
            pragmas.push_str("\nPRAGMA temp_store = MEMORY;");
        }
        if cfg.mmap_size_bytes > 0 {
            let _ = write!(pragmas, "\nPRAGMA mmap_size = {};", cfg.mmap_size_bytes);
        }
        conn.execute_batch(&pragmas)?;
    } else {
        let mut pragmas = format!(
            "PRAGMA foreign_keys = {};\nPRAGMA cache_size = -{};\nPRAGMA query_only = ON;",
            if cfg.foreign_keys { "ON" } else { "OFF" },
            cfg.cache_size_kb,
        );
        if cfg.temp_store_memory {
            pragmas.push_str("\nPRAGMA temp_store = MEMORY;");
        }
        if cfg.mmap_size_bytes > 0 {
            let _ = write!(pragmas, "\nPRAGMA mmap_size = {};", cfg.mmap_size_bytes);
        }
        conn.execute_batch(&pragmas)?;
    }
    Ok(())
}

impl Database {
    /// Opens (or creates) a persistent file-backed SQLite database using desktop WAL defaults.
    pub fn open(path: impl AsRef<Path>) -> DbResult<Self> {
        Self::open_with_config(path, DbConfig::default())
    }

    /// Opens (or creates) a persistent file-backed SQLite database with custom [`DbConfig`].
    pub fn open_with_config(path: impl AsRef<Path>, config: DbConfig) -> DbResult<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }

        let writer = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        configure_connection(&writer, &config, true)?;

        let reader_count = if matches!(config.journal_mode, crate::config::JournalMode::Wal) {
            config.max_readers
        } else {
            0
        };
        let mut readers = Vec::with_capacity(reader_count);
        for _ in 0..reader_count {
            let reader = Connection::open_with_flags(
                &path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            configure_connection(&reader, &config, false)?;
            readers.push(Mutex::new(reader));
        }

        Ok(Self {
            inner: Arc::new(DatabaseInner {
                path: Some(path),
                config,
                writer: Mutex::new(writer),
                readers,
                next_reader: AtomicUsize::new(0),
                bus: Arc::new(ChangeBus::new()),
            }),
        })
    }

    /// Opens a fast isolated in-memory SQLite database (ideal for tests and ephemeral caches).
    pub fn open_in_memory() -> DbResult<Self> {
        let config = DbConfig::default()
            .journal_mode(crate::config::JournalMode::Memory)
            .max_readers(0)
            .mmap_size_bytes(0);
        let conn = Connection::open_in_memory()?;
        configure_connection(&conn, &config, true)?;
        Ok(Self {
            inner: Arc::new(DatabaseInner {
                path: None,
                config,
                writer: Mutex::new(conn),
                readers: Vec::new(),
                next_reader: AtomicUsize::new(0),
                bus: Arc::new(ChangeBus::new()),
            }),
        })
    }

    /// Opens a persistent database inside the platform-standard data directory for `app_id`
    /// (e.g. `~/.local/share/<app_id>/<filename>` on Linux, `%APPDATA%\<app_id>\<filename>` on Windows).
    #[cfg(feature = "storage")]
    pub fn open_app_db(app_id: &str, filename: &str) -> DbResult<Self> {
        let dirs = iney_storage::AppDirs::for_app(app_id);
        dirs.ensure_all()?;
        Self::open(dirs.data_file(filename))
    }

    /// Returns the file path for persistent databases, or `None` for in-memory databases.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.inner.path.as_deref()
    }

    /// Returns the active [`DbConfig`].
    #[must_use]
    pub fn config(&self) -> &DbConfig {
        &self.inner.config
    }

    fn lock_writer(&self) -> MutexGuard<'_, Connection> {
        self.inner
            .writer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn lock_reader(&self) -> MutexGuard<'_, Connection> {
        if self.inner.readers.is_empty() {
            return self.lock_writer();
        }
        let len = self.inner.readers.len();
        let start = self.inner.next_reader.fetch_add(1, Ordering::Relaxed) % len;
        for offset in 0..len {
            let slot = &self.inner.readers[(start + offset) % len];
            if let Ok(guard) = slot.try_lock() {
                return guard;
            }
        }
        self.inner.readers[start]
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Runs all pending forward [`Migration`]s atomically and returns how many were newly applied.
    pub fn migrate(&self, migrations: &[Migration]) -> DbResult<usize> {
        let mut conn = self.lock_writer();
        run_migrations(&mut conn, migrations)
    }

    /// Returns the highest applied migration version (`0` if none have run).
    pub fn schema_version(&self) -> DbResult<u32> {
        let conn = self.lock_reader();
        current_schema_version(&conn)
    }

    /// Executes a raw SQL batch (`CREATE TABLE`, multi-statement scripts) on the writer connection.
    pub fn execute_batch(&self, sql: &str) -> DbResult<()> {
        let conn = self.lock_writer();
        conn.execute_batch(sql)?;
        Ok(())
    }

    /// Executes a parameterized write statement (`INSERT`/`UPDATE`/`DELETE`) using statement caching.
    pub fn execute(&self, sql: &str, params: &[SqlValue]) -> DbResult<usize> {
        let conn = self.lock_writer();
        let mut stmt = conn.prepare_cached(sql)?;
        let changed = stmt.execute(params_from_iter(params.iter()))?;
        Ok(changed)
    }

    /// Executes a parameterized write statement and notifies all reactive listeners subscribed to
    /// `affected_tables`.
    pub fn execute_on(
        &self,
        affected_tables: &[&str],
        sql: &str,
        params: &[SqlValue],
    ) -> DbResult<usize> {
        let changed = self.execute(sql, params)?;
        self.notify_tables(affected_tables);
        Ok(changed)
    }

    /// Executes an [`InsertQuery`], notifying `table` listeners automatically, and returns `last_insert_rowid`.
    pub fn insert(&self, query: &InsertQuery) -> DbResult<i64> {
        let (sql, params) = query.build()?;
        let rowid = {
            let conn = self.lock_writer();
            let mut stmt = conn.prepare_cached(&sql)?;
            stmt.execute(params_from_iter(params.iter()))?;
            conn.last_insert_rowid()
        };
        if let Some(tbl) = extract_table_from_insert(&sql) {
            self.notify_tables(&[tbl]);
        }
        Ok(rowid)
    }

    /// Executes an [`UpdateQuery`], notifying affected table listeners automatically.
    pub fn update(&self, query: &UpdateQuery) -> DbResult<usize> {
        let (sql, params) = query.build()?;
        let changed = self.execute(&sql, &params)?;
        if let Some(tbl) = sql
            .strip_prefix("UPDATE ")
            .and_then(|s| s.split_whitespace().next())
        {
            self.notify_tables(&[tbl]);
        }
        Ok(changed)
    }

    /// Executes a [`DeleteQuery`], notifying affected table listeners automatically.
    pub fn delete(&self, query: &DeleteQuery) -> DbResult<usize> {
        let (sql, params) = query.build()?;
        let changed = self.execute(&sql, &params)?;
        if let Some(tbl) = sql
            .strip_prefix("DELETE FROM ")
            .and_then(|s| s.split_whitespace().next())
        {
            self.notify_tables(&[tbl]);
        }
        Ok(changed)
    }

    /// Runs a parameterized read query on the concurrent reader pool and decodes every row via [`FromRow`].
    pub fn query<T: FromRow>(&self, sql: &str, params: &[SqlValue]) -> DbResult<Vec<T>> {
        let conn = self.lock_reader();
        query_conn(&conn, sql, params, T::from_row)
    }

    /// Runs a parameterized read query with a custom row-mapping closure.
    pub fn query_map<T>(
        &self,
        sql: &str,
        params: &[SqlValue],
        mut map: impl FnMut(&DbRow<'_>) -> DbResult<T>,
    ) -> DbResult<Vec<T>> {
        let conn = self.lock_reader();
        query_conn(&conn, sql, params, &mut map)
    }

    /// Runs a [`SelectQuery`] on the concurrent reader pool and decodes every row via [`FromRow`].
    pub fn select<T: FromRow>(&self, query: &SelectQuery) -> DbResult<Vec<T>> {
        let (sql, params) = query.build()?;
        self.query(&sql, &params)
    }

    /// Runs a parameterized query returning the first matching row, or `Ok(None)` if empty.
    pub fn query_opt<T: FromRow>(&self, sql: &str, params: &[SqlValue]) -> DbResult<Option<T>> {
        let conn = self.lock_reader();
        query_opt_conn(&conn, sql, params, T::from_row)
    }

    /// Runs a parameterized query expecting at least one row and returning the first row.
    pub fn query_one<T: FromRow>(&self, sql: &str, params: &[SqlValue]) -> DbResult<T> {
        self.query_opt(sql, params)?
            .ok_or(crate::error::DbError::Sql(
                rusqlite::Error::QueryReturnedNoRows,
            ))
    }

    /// Runs a multi-statement read-only closure on a pooled reader connection.
    pub fn read_with<R>(&self, f: impl FnOnce(&DbConn<'_>) -> DbResult<R>) -> DbResult<R> {
        let conn = self.lock_reader();
        let wrapper = DbConn { inner: &conn };
        f(&wrapper)
    }

    /// Runs `f` inside an atomic `IMMEDIATE` write transaction (commits on `Ok`, rolls back on `Err`).
    pub fn write_tx<R>(&self, f: impl FnOnce(&DbTx<'_>) -> DbResult<R>) -> DbResult<R> {
        let mut conn = self.lock_writer();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let wrapper = DbTx { inner: &tx };
        let result = f(&wrapper)?;
        tx.commit()?;
        Ok(result)
    }

    /// Runs `f` inside an atomic write transaction and notifies `affected_tables` after commit.
    pub fn write_tx_on<R>(
        &self,
        affected_tables: &[&str],
        f: impl FnOnce(&DbTx<'_>) -> DbResult<R>,
    ) -> DbResult<R> {
        let res = self.write_tx(f)?;
        self.notify_tables(affected_tables);
        Ok(res)
    }

    // ---- FTS5 Full-Text Search helpers ----

    /// Ensures the [`Fts5Table`] virtual table exists.
    pub fn ensure_fts5(&self, fts: &Fts5Table) -> DbResult<()> {
        self.execute_batch(fts.create_sql_str())
    }

    /// Upserts a document into `fts` atomically (`DELETE` + `INSERT` in one transaction).
    pub fn fts5_upsert(
        &self,
        fts: &Fts5Table,
        doc_id: &str,
        title: &str,
        body: &str,
    ) -> DbResult<()> {
        let del_sql = fts.delete_sql_str();
        let ins_sql = fts.insert_sql_str();
        self.write_tx_on(&[fts.name()], |tx| {
            tx.execute(del_sql, &[SqlValue::from(doc_id)])?;
            tx.execute(
                ins_sql,
                &[
                    SqlValue::from(doc_id),
                    SqlValue::from(title),
                    SqlValue::from(body),
                ],
            )?;
            Ok(())
        })
    }

    /// Removes a document from `fts`.
    pub fn fts5_delete(&self, fts: &Fts5Table, doc_id: &str) -> DbResult<usize> {
        self.execute_on(
            &[fts.name()],
            fts.delete_sql_str(),
            &[SqlValue::from(doc_id)],
        )
    }

    /// Runs a BM25-ranked FTS5 search returning up to `limit` hits.
    pub fn fts5_search(&self, fts: &Fts5Table, query: &str, limit: usize) -> DbResult<Vec<FtsHit>> {
        let trimmed = query.trim();
        if trimmed.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        self.query_map(
            fts.search_sql_str(),
            &[SqlValue::from(trimmed), SqlValue::from(limit)],
            |row| {
                Ok(FtsHit {
                    doc_id: row.get(0)?,
                    rank: row.get(1)?,
                    snippet: row.get(2)?,
                })
            },
        )
    }

    // ---- Maintenance & Backup ----

    /// Performs an online hot backup of this database to `dest_path` using SQLite's Backup API.
    pub fn backup_to(&self, dest_path: impl AsRef<Path>) -> DbResult<()> {
        let dest_path = dest_path.as_ref();
        if let Some(parent) = dest_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let src = self.lock_writer();
        let mut dst = Connection::open(dest_path)?;
        let backup = rusqlite::backup::Backup::new(&src, &mut dst)?;
        backup.run_to_completion(128, Duration::from_millis(2), None)?;
        Ok(())
    }

    /// Checkpoints the WAL file (`TRUNCATE`) to reclaim disk space cleanly.
    pub fn checkpoint_wal(&self) -> DbResult<()> {
        let conn = self.lock_writer();
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }

    /// Runs `PRAGMA quick_check` and returns `true` when the database passes integrity verification.
    pub fn integrity_check(&self) -> DbResult<bool> {
        let res: String = self.query_one::<(String,)>("PRAGMA quick_check", &[])?.0;
        Ok(res.eq_ignore_ascii_case("ok"))
    }

    // ---- Table Change Notification Bus ----

    /// Subscribes `callback` to notifications for `tables` (or all tables if `tables` is empty / `["*"]`).
    /// Unsubscribes automatically when the returned [`SubscriptionGuard`] is dropped.
    #[must_use]
    pub fn subscribe_tables(
        &self,
        tables: &[&str],
        callback: impl Fn() + Send + Sync + 'static,
    ) -> SubscriptionGuard {
        let id = self.inner.bus.subscribe(tables, Arc::new(callback));
        SubscriptionGuard {
            bus: Arc::clone(&self.inner.bus),
            id,
        }
    }

    /// Manually broadcasts a change notification to all subscribers watching `tables`.
    pub fn notify_tables(&self, tables: &[&str]) {
        self.inner.bus.notify(tables);
    }
}

fn extract_table_from_insert(sql: &str) -> Option<&str> {
    let idx = sql.find("INTO ")?;
    let rest = &sql[idx + 5..];
    rest.split_whitespace().next()
}

fn query_conn<T>(
    conn: &Connection,
    sql: &str,
    params: &[SqlValue],
    mut map: impl FnMut(&DbRow<'_>) -> DbResult<T>,
) -> DbResult<Vec<T>> {
    let mut stmt = conn.prepare_cached(sql)?;
    let mut rows = stmt.query(params_from_iter(params.iter()))?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let wrapped = DbRow::new(row);
        out.push(map(&wrapped)?);
    }
    Ok(out)
}

fn query_opt_conn<T>(
    conn: &Connection,
    sql: &str,
    params: &[SqlValue],
    mut map: impl FnMut(&DbRow<'_>) -> DbResult<T>,
) -> DbResult<Option<T>> {
    let mut stmt = conn.prepare_cached(sql)?;
    let mut rows = stmt.query(params_from_iter(params.iter()))?;
    if let Some(row) = rows.next()? {
        let wrapped = DbRow::new(row);
        Ok(Some(map(&wrapped)?))
    } else {
        Ok(None)
    }
}

/// Borrowed read connection handle exposed inside [`Database::read_with`].
pub struct DbConn<'a> {
    inner: &'a Connection,
}

impl std::fmt::Debug for DbConn<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DbConn").finish_non_exhaustive()
    }
}

impl DbConn<'_> {
    pub fn query<T: FromRow>(&self, sql: &str, params: &[SqlValue]) -> DbResult<Vec<T>> {
        query_conn(self.inner, sql, params, T::from_row)
    }

    pub fn query_map<T>(
        &self,
        sql: &str,
        params: &[SqlValue],
        mut map: impl FnMut(&DbRow<'_>) -> DbResult<T>,
    ) -> DbResult<Vec<T>> {
        query_conn(self.inner, sql, params, &mut map)
    }

    pub fn query_opt<T: FromRow>(&self, sql: &str, params: &[SqlValue]) -> DbResult<Option<T>> {
        query_opt_conn(self.inner, sql, params, T::from_row)
    }

    pub fn query_one<T: FromRow>(&self, sql: &str, params: &[SqlValue]) -> DbResult<T> {
        self.query_opt(sql, params)?
            .ok_or(crate::error::DbError::Sql(
                rusqlite::Error::QueryReturnedNoRows,
            ))
    }

    pub fn select<T: FromRow>(&self, query: &SelectQuery) -> DbResult<Vec<T>> {
        let (sql, params) = query.build()?;
        self.query(&sql, &params)
    }
}

/// Active SQLite write transaction handle exposed inside [`Database::write_tx`].
pub struct DbTx<'a> {
    inner: &'a Transaction<'a>,
}

impl std::fmt::Debug for DbTx<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DbTx").finish_non_exhaustive()
    }
}

impl DbTx<'_> {
    pub fn execute(&self, sql: &str, params: &[SqlValue]) -> DbResult<usize> {
        let mut stmt = self.inner.prepare_cached(sql)?;
        let changed = stmt.execute(params_from_iter(params.iter()))?;
        Ok(changed)
    }

    pub fn execute_batch(&self, sql: &str) -> DbResult<()> {
        self.inner.execute_batch(sql)?;
        Ok(())
    }

    pub fn insert(&self, query: &InsertQuery) -> DbResult<i64> {
        let (sql, params) = query.build()?;
        self.execute(&sql, &params)?;
        Ok(self.inner.last_insert_rowid())
    }

    pub fn update(&self, query: &UpdateQuery) -> DbResult<usize> {
        let (sql, params) = query.build()?;
        self.execute(&sql, &params)
    }

    pub fn delete(&self, query: &DeleteQuery) -> DbResult<usize> {
        let (sql, params) = query.build()?;
        self.execute(&sql, &params)
    }

    pub fn query<T: FromRow>(&self, sql: &str, params: &[SqlValue]) -> DbResult<Vec<T>> {
        query_conn(self.inner, sql, params, T::from_row)
    }

    pub fn query_map<T>(
        &self,
        sql: &str,
        params: &[SqlValue],
        mut map: impl FnMut(&DbRow<'_>) -> DbResult<T>,
    ) -> DbResult<Vec<T>> {
        query_conn(self.inner, sql, params, &mut map)
    }

    pub fn query_opt<T: FromRow>(&self, sql: &str, params: &[SqlValue]) -> DbResult<Option<T>> {
        query_opt_conn(self.inner, sql, params, T::from_row)
    }

    pub fn query_one<T: FromRow>(&self, sql: &str, params: &[SqlValue]) -> DbResult<T> {
        self.query_opt(sql, params)?
            .ok_or(crate::error::DbError::Sql(
                rusqlite::Error::QueryReturnedNoRows,
            ))
    }

    #[must_use]
    pub fn last_insert_rowid(&self) -> i64 {
        self.inner.last_insert_rowid()
    }
}
