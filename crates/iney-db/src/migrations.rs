//! Transactional forward schema migrations tracked in `_iney_migrations`.

use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use crate::error::{DbError, DbResult};

/// A single versioned forward SQL migration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Migration {
    /// Strictly positive monotonically increasing schema version (`1`, `2`, `3`, ...).
    pub version: u32,
    /// Short human-readable migration name (e.g. `"create_notes_table"`).
    pub name: &'static str,
    /// SQL batch executed atomically inside a transaction (`CREATE TABLE`, `CREATE INDEX`, etc.).
    pub sql: &'static str,
}

impl Migration {
    /// Constructs a new [`Migration`].
    #[must_use]
    pub const fn new(version: u32, name: &'static str, sql: &'static str) -> Self {
        Self { version, name, sql }
    }
}

const MIGRATIONS_TABLE_SQL: &str = "\
CREATE TABLE IF NOT EXISTS _iney_migrations (
    version INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    applied_at INTEGER NOT NULL
);";

/// Runs all unapplied migrations atomically on `conn`, returning the count of newly applied versions.
pub(crate) fn run_migrations(conn: &mut Connection, migrations: &[Migration]) -> DbResult<usize> {
    // Validate strictly ascending non-zero versions before touching the DB.
    let mut prev = 0_u32;
    for m in migrations {
        if m.version == 0 {
            return Err(DbError::Migration(format!(
                "migration '{}' must have version >= 1",
                m.name
            )));
        }
        if m.version <= prev {
            return Err(DbError::Migration(format!(
                "migration '{}' version {} is not strictly greater than previous version {}",
                m.name, m.version, prev
            )));
        }
        prev = m.version;
    }

    conn.execute_batch(MIGRATIONS_TABLE_SQL)?;

    let current: u32 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM _iney_migrations",
        [],
        |row| row.get(0),
    )?;

    let mut applied = 0_usize;
    for m in migrations {
        if m.version <= current {
            continue;
        }
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch(m.sql).map_err(|e| {
            DbError::Migration(format!(
                "migration v{} ('{}') failed: {e}",
                m.version, m.name
            ))
        })?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0_i64, |d| d.as_secs() as i64);
        tx.execute(
            "INSERT INTO _iney_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![m.version, m.name, now],
        )?;
        tx.commit()?;
        applied += 1;
    }

    Ok(applied)
}

/// Returns the highest applied schema version (`0` if no migrations have run yet).
pub(crate) fn current_schema_version(conn: &Connection) -> DbResult<u32> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='_iney_migrations')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(0);
    }
    let version: u32 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM _iney_migrations",
        [],
        |row| row.get(0),
    )?;
    Ok(version)
}
