//! `iney-db` — fast bundled SQLite database layer for `iney` applications.
//!
//! # Capabilities
//! - **Zero system dependencies:** compiles bundled `SQLite3` (`rusqlite` + FTS5 + JSON1 + WAL) with
//!   `-O2`/`-O3` optimizations and LRU prepared statement caching (`prepare_cached`).
//! - **Concurrent WAL pooling ([`Database`]):** dedicated serialized writer + concurrent read-only
//!   connection pool tuned with `WAL`, `synchronous = NORMAL`, `foreign_keys = ON`, `mmap_size`,
//!   and `temp_store = MEMORY`.
//! - **Transactional schema migrations ([`Migration`]):** forward versioned DDL tracked atomically
//!   in `_iney_migrations`.
//! - **Parameterized query builders & FTS5 ([`SelectQuery`], [`InsertQuery`], [`UpdateQuery`],
//!   [`DeleteQuery`], [`Fts5Table`]):** zero SQL injection, BM25-ranked full-text search with snippets.
//! - **Async off-UI-thread execution (`feature = "async"`):** `query_async`, `execute_async`,
//!   `write_tx_async` via `iney-runtime::spawn_blocking`.
//! - **Reactive live queries (`feature = "reactive"`):** [`Database::table_version`] and
//!   [`LiveQuery<T>`] automatically refresh UI signals whenever subscribed tables mutate from any thread.

#[cfg(feature = "async")]
pub mod async_db;
pub mod config;
pub mod error;
pub mod migrations;
pub mod pool;
pub mod query;
#[cfg(feature = "reactive")]
pub mod reactive;
#[cfg(test)]
mod tests;
pub mod value;

pub use config::{DbConfig, JournalMode, SynchronousMode};
pub use error::{DbError, DbResult};
pub use migrations::Migration;
pub use pool::{Database, DbConn, DbTx, SubscriptionGuard};
pub use query::{DeleteQuery, Fts5Table, FtsHit, InsertQuery, OrderDir, SelectQuery, UpdateQuery};
#[cfg(feature = "reactive")]
pub use reactive::LiveQuery;
pub use value::{DbRow, FromRow, FromSqlValue, SqlValue};
