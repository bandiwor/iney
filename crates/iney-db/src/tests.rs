//! Comprehensive unit, WAL concurrency, migration, FTS5, backup, async, and reactive live-query
//! tests for `iney-db`.

#[cfg(all(feature = "reactive", feature = "async"))]
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(all(feature = "reactive", feature = "async"))]
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{
    Database, DbConfig, DeleteQuery, Fts5Table, InsertQuery, Migration, OrderDir, SelectQuery,
    UpdateQuery, sql_params,
};

fn temp_db_path(tag: &str) -> std::path::PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "iney-db-{tag}-{}-{n}-{nanos}.sqlite3",
        std::process::id()
    ))
}

#[test]
fn migrations_crud_query_builder_transactions_and_rollback() {
    let db = Database::open_in_memory().expect("open in-memory db");
    let migrations = [
        Migration::new(
            1,
            "create_items",
            "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, score REAL NOT NULL, done INTEGER NOT NULL DEFAULT 0);",
        ),
        Migration::new(
            2,
            "add_items_index",
            "CREATE INDEX idx_items_score ON items(score DESC);",
        ),
    ];

    assert_eq!(db.schema_version().expect("schema v0"), 0);
    assert_eq!(db.migrate(&migrations).expect("apply 2 migrations"), 2);
    assert_eq!(db.schema_version().expect("schema v2"), 2);
    // Re-running migrations is completely idempotent.
    assert_eq!(db.migrate(&migrations).expect("idempotent migrate"), 0);

    // Insert via QueryBuilder
    let id1 = db
        .insert(
            &InsertQuery::into("items")
                .set("title", "Alpha")
                .set("score", 9.5_f64)
                .set("done", false),
        )
        .expect("insert alpha");
    let id2 = db
        .insert(
            &InsertQuery::into("items")
                .set("title", "Beta")
                .set("score", 14.25_f64)
                .set("done", true),
        )
        .expect("insert beta");
    assert_ne!(id1, id2);

    // Select via QueryBuilder
    let rows: Vec<(i64, String, f64, bool)> = db
        .select(
            &SelectQuery::from("items")
                .columns(&["id", "title", "score", "done"])
                .where_gte("score", 9.0_f64)
                .order_by("score", OrderDir::Desc)
                .limit(10),
        )
        .expect("select items");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].1, "Beta");
    assert!(rows[0].3);
    assert_eq!(rows[1].1, "Alpha");
    assert!(!rows[1].3);

    // Update & Delete via QueryBuilder
    let updated = db
        .update(
            &UpdateQuery::table("items")
                .set("done", true)
                .where_eq("id", id1),
        )
        .expect("update alpha");
    assert_eq!(updated, 1);

    // Failed transaction rolls back cleanly.
    let tx_res: Result<(), _> = db.write_tx(|tx| {
        tx.execute(
            "INSERT INTO items (title, score, done) VALUES (?1, ?2, ?3)",
            &sql_params!["Transient", 1.0_f64, false],
        )?;
        Err(crate::DbError::InvalidInput(String::from("abort tx")))
    });
    assert!(tx_res.is_err());

    let count: (i64,) = db
        .query_one("SELECT COUNT(*) FROM items", &[])
        .expect("count items");
    assert_eq!(count.0, 2, "rolled-back insert must not persist");

    let deleted = db
        .delete(&DeleteQuery::from("items").where_eq("id", id2))
        .expect("delete beta");
    assert_eq!(deleted, 1);
    assert!(db.integrity_check().expect("integrity check"));
}

#[test]
fn wal_file_pool_concurrent_readers_fts5_and_hot_backup() {
    let path = temp_db_path("wal-fts");
    let backup_path = temp_db_path("wal-backup");
    let db =
        Database::open_with_config(&path, DbConfig::new().max_readers(4)).expect("open wal db");

    let fts = Fts5Table::new("docs_fts").expect("fts handle");
    db.ensure_fts5(&fts).expect("create fts5 table");
    db.fts5_upsert(
        &fts,
        "doc-1",
        "Iney GUI Engine",
        "Zero-dependency Vulkan renderer with sub-millisecond virtual list",
    )
    .expect("index doc-1");
    db.fts5_upsert(
        &fts,
        "doc-2",
        "SQLite Storage",
        "Bundled SQLite WAL pool with reactive live queries and FTS5 search",
    )
    .expect("index doc-2");

    // Concurrent reads across 4 OS threads while writer updates another document.
    let mut handles = Vec::new();
    for _ in 0..4 {
        let db_r = db.clone();
        let fts_r = fts.clone();
        handles.push(std::thread::spawn(move || {
            for _ in 0..25 {
                let hits = db_r.fts5_search(&fts_r, "Vulkan", 5).expect("fts search");
                assert_eq!(hits.len(), 1);
                assert_eq!(hits[0].doc_id, "doc-1");
            }
        }));
    }
    for i in 0..10 {
        db.fts5_upsert(
            &fts,
            &format!("extra-{i}"),
            "Note",
            "Background concurrent write under WAL",
        )
        .expect("concurrent write");
    }
    for h in handles {
        h.join().expect("reader thread");
    }

    // Online hot backup & WAL checkpoint.
    db.backup_to(&backup_path).expect("hot backup");
    db.checkpoint_wal().expect("checkpoint wal");
    drop(db);

    let restored = Database::open(&backup_path).expect("open backup db");
    let hits = restored
        .fts5_search(&fts, "SQLite", 5)
        .expect("search restored backup");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].doc_id, "doc-2");
    assert!(restored.integrity_check().expect("backup integrity"));
    drop(restored);

    for p in [&path, &backup_path] {
        let _ = std::fs::remove_file(p);
        let _ = std::fs::remove_file(format!("{}-wal", p.display()));
        let _ = std::fs::remove_file(format!("{}-shm", p.display()));
    }
}

#[cfg(feature = "reactive")]
#[test]
fn reactive_live_query_sync_and_table_version_auto_refresh() {
    use iney_reactive::{create_scope, dispose_scope, reset_runtime};

    reset_runtime();
    let db = Database::open_in_memory().expect("open mem db");
    db.execute_batch("CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);")
        .expect("create notes");

    let (scope, live) = create_scope(|_| {
        db.live_query_sync(&["notes"], |conn| {
            conn.query::<(i64, String)>("SELECT id, body FROM notes ORDER BY id ASC", &[])
        })
    });

    assert_eq!(live.data.get_untracked(), Some(Vec::new()));

    db.execute_on(
        &["notes"],
        "INSERT INTO notes (body) VALUES (?1)",
        &sql_params!["first note"],
    )
    .expect("insert note");
    assert_eq!(
        live.data.get_untracked().expect("live rows").len(),
        1,
        "live_query_sync must auto-refresh immediately on table mutation"
    );

    db.insert(&InsertQuery::into("notes").set("body", "second note"))
        .expect("insert via builder");
    let rows = live.data.get_untracked().expect("live rows 2");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].1, "second note");

    // Disposing the scope automatically unsubscribes without leaking listeners.
    dispose_scope(scope);
    db.execute_on(
        &["notes"],
        "INSERT INTO notes (body) VALUES (?1)",
        &sql_params!["after dispose"],
    )
    .expect("insert after dispose");
}

#[cfg(all(feature = "reactive", feature = "async"))]
#[test]
fn async_and_reactive_live_query_run_off_ui_thread() {
    use iney_reactive::{create_scope, dispose_scope, drain_cross_thread_updates, reset_runtime};
    use iney_runtime::{spawn_local, tick_local};

    reset_runtime();
    let db = Database::open_in_memory().expect("open mem db");
    db.execute_batch("CREATE TABLE tasks (id INTEGER PRIMARY KEY, name TEXT NOT NULL);")
        .expect("create tasks");

    let (scope, live) = create_scope(|_| {
        db.live_query(&["tasks"], |conn| {
            conn.query::<(i64, String)>("SELECT id, name FROM tasks ORDER BY id ASC", &[])
        })
    });

    let pump_until = |mut pred: Box<dyn FnMut() -> bool>| {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            drain_cross_thread_updates();
            let _ = tick_local();
            drain_cross_thread_updates();
            if pred() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        false
    };

    assert!(
        pump_until(Box::new({
            let live = live.clone();
            move || !live.loading.get_untracked() && live.data.get_untracked().is_some()
        })),
        "initial async live_query must complete"
    );
    assert_eq!(live.data.get_untracked(), Some(Vec::new()));

    // Mutate asynchronously off the UI thread via `execute_on_async`!
    let done = Arc::new(AtomicUsize::new(0));
    let done_bg = Arc::clone(&done);
    let db_bg = db.clone();
    let _h = spawn_local(async move {
        let changed = db_bg
            .execute_on_async(
                vec![String::from("tasks")],
                String::from("INSERT INTO tasks (name) VALUES (?1)"),
                sql_params!["ship sqlite"].to_vec(),
            )
            .await
            .expect("async insert");
        assert_eq!(changed, 1);
        done_bg.store(1, Ordering::Release);
    });

    assert!(
        pump_until(Box::new({
            let live = live.clone();
            move || {
                done.load(Ordering::Acquire) == 1
                    && live
                        .data
                        .get_untracked()
                        .is_some_and(|rows| rows.len() == 1 && rows[0].1 == "ship sqlite")
            }
        })),
        "live_query must auto-refresh from background async write notification"
    );

    dispose_scope(scope);
}
