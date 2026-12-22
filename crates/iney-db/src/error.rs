//! Error types for [`crate::Database`] operations, migrations, pooling, and row decoding.

use std::fmt;
use std::io;

/// Unified error type returned by `iney-db` operations.
#[derive(Debug)]
pub enum DbError {
    /// Underlying SQLite error (syntax, constraint violation, busy timeout, etc.).
    Sql(rusqlite::Error),
    /// Filesystem / directory creation error.
    Io(io::Error),
    /// Forward schema migration error (out-of-order versions, failed DDL, etc.).
    Migration(String),
    /// Type mismatch or missing column while decoding a [`crate::DbRow`].
    Decode(String),
    /// Background task cancelled before completing.
    Cancelled,
    /// Invalid configuration or identifier passed to query builder / FTS helper.
    InvalidInput(String),
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sql(err) => write!(f, "SQLite error: {err}"),
            Self::Io(err) => write!(f, "database I/O error: {err}"),
            Self::Migration(msg) => write!(f, "migration error: {msg}"),
            Self::Decode(msg) => write!(f, "row decode error: {msg}"),
            Self::Cancelled => f.write_str("database task cancelled"),
            Self::InvalidInput(msg) => write!(f, "invalid database input: {msg}"),
        }
    }
}

impl std::error::Error for DbError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sql(err) => Some(err),
            Self::Io(err) => Some(err),
            Self::Migration(_) | Self::Decode(_) | Self::Cancelled | Self::InvalidInput(_) => None,
        }
    }
}

impl From<rusqlite::Error> for DbError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sql(err)
    }
}

impl From<io::Error> for DbError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// Convenience result alias for `iney-db`.
pub type DbResult<T> = Result<T, DbError>;
