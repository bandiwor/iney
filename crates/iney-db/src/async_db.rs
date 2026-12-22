//! Non-blocking async SQLite helpers running on `iney-runtime`'s background blocking thread pool
//! so queries and transactions never stall the 60+ FPS UI thread.

use iney_runtime::spawn_blocking;

use crate::error::{DbError, DbResult};
use crate::pool::{Database, DbConn, DbTx};
use crate::query::{DeleteQuery, Fts5Table, FtsHit, InsertQuery, SelectQuery, UpdateQuery};
use crate::value::{FromRow, SqlValue};

impl Database {
    /// Executes a parameterized write statement off the UI thread.
    pub async fn execute_async(&self, sql: String, params: Vec<SqlValue>) -> DbResult<usize> {
        let db = self.clone();
        spawn_blocking(move || db.execute(&sql, &params))
            .await
            .map_err(|_| DbError::Cancelled)?
    }

    /// Executes a parameterized write statement off the UI thread and notifies `affected_tables`.
    pub async fn execute_on_async(
        &self,
        affected_tables: Vec<String>,
        sql: String,
        params: Vec<SqlValue>,
    ) -> DbResult<usize> {
        let db = self.clone();
        spawn_blocking(move || {
            let refs: Vec<&str> = affected_tables.iter().map(String::as_str).collect();
            db.execute_on(&refs, &sql, &params)
        })
        .await
        .map_err(|_| DbError::Cancelled)?
    }

    /// Runs a parameterized read query on a background reader connection and decodes rows via [`FromRow`].
    pub async fn query_async<T: FromRow + Send + 'static>(
        &self,
        sql: String,
        params: Vec<SqlValue>,
    ) -> DbResult<Vec<T>> {
        let db = self.clone();
        spawn_blocking(move || db.query::<T>(&sql, &params))
            .await
            .map_err(|_| DbError::Cancelled)?
    }

    /// Runs a [`SelectQuery`] asynchronously on a pooled reader connection.
    pub async fn select_async<T: FromRow + Send + 'static>(
        &self,
        query: SelectQuery,
    ) -> DbResult<Vec<T>> {
        let db = self.clone();
        spawn_blocking(move || db.select::<T>(&query))
            .await
            .map_err(|_| DbError::Cancelled)?
    }

    /// Runs an [`InsertQuery`] asynchronously and notifies affected table subscribers.
    pub async fn insert_async(&self, query: InsertQuery) -> DbResult<i64> {
        let db = self.clone();
        spawn_blocking(move || db.insert(&query))
            .await
            .map_err(|_| DbError::Cancelled)?
    }

    /// Runs an [`UpdateQuery`] asynchronously and notifies affected table subscribers.
    pub async fn update_async(&self, query: UpdateQuery) -> DbResult<usize> {
        let db = self.clone();
        spawn_blocking(move || db.update(&query))
            .await
            .map_err(|_| DbError::Cancelled)?
    }

    /// Runs a [`DeleteQuery`] asynchronously and notifies affected table subscribers.
    pub async fn delete_async(&self, query: DeleteQuery) -> DbResult<usize> {
        let db = self.clone();
        spawn_blocking(move || db.delete(&query))
            .await
            .map_err(|_| DbError::Cancelled)?
    }

    /// Runs a parameterized query off the UI thread returning the optional first row.
    pub async fn query_opt_async<T: FromRow + Send + 'static>(
        &self,
        sql: String,
        params: Vec<SqlValue>,
    ) -> DbResult<Option<T>> {
        let db = self.clone();
        spawn_blocking(move || db.query_opt::<T>(&sql, &params))
            .await
            .map_err(|_| DbError::Cancelled)?
    }

    /// Runs a parameterized query off the UI thread expecting at least one row.
    pub async fn query_one_async<T: FromRow + Send + 'static>(
        &self,
        sql: String,
        params: Vec<SqlValue>,
    ) -> DbResult<T> {
        let db = self.clone();
        spawn_blocking(move || db.query_one::<T>(&sql, &params))
            .await
            .map_err(|_| DbError::Cancelled)?
    }

    /// Executes an arbitrary read closure off the UI thread on a pooled reader connection.
    pub async fn read_with_async<R, F>(&self, f: F) -> DbResult<R>
    where
        R: Send + 'static,
        F: FnOnce(&DbConn<'_>) -> DbResult<R> + Send + 'static,
    {
        let db = self.clone();
        spawn_blocking(move || db.read_with(f))
            .await
            .map_err(|_| DbError::Cancelled)?
    }

    /// Executes an atomic write transaction off the UI thread.
    pub async fn write_tx_async<R, F>(&self, f: F) -> DbResult<R>
    where
        R: Send + 'static,
        F: FnOnce(&DbTx<'_>) -> DbResult<R> + Send + 'static,
    {
        let db = self.clone();
        spawn_blocking(move || db.write_tx(f))
            .await
            .map_err(|_| DbError::Cancelled)?
    }

    /// Executes an atomic write transaction off the UI thread and broadcasts change notifications
    /// to `affected_tables` after commit.
    pub async fn write_tx_on_async<R, F>(&self, affected_tables: Vec<String>, f: F) -> DbResult<R>
    where
        R: Send + 'static,
        F: FnOnce(&DbTx<'_>) -> DbResult<R> + Send + 'static,
    {
        let db = self.clone();
        spawn_blocking(move || {
            let refs: Vec<&str> = affected_tables.iter().map(String::as_str).collect();
            db.write_tx_on(&refs, f)
        })
        .await
        .map_err(|_| DbError::Cancelled)?
    }

    /// Runs a ranked FTS5 search asynchronously off the UI thread.
    pub async fn fts5_search_async(
        &self,
        fts: Fts5Table,
        query: String,
        limit: usize,
    ) -> DbResult<Vec<FtsHit>> {
        let db = self.clone();
        spawn_blocking(move || db.fts5_search(&fts, &query, limit))
            .await
            .map_err(|_| DbError::Cancelled)?
    }
}
