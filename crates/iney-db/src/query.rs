//! Safe parameterized SQL query builders (`SelectQuery`, `InsertQuery`, `UpdateQuery`,
//! `DeleteQuery`) and ranked full-text search helper (`Fts5Table`).

use std::fmt::Write as _;

use crate::error::{DbError, DbResult};
use crate::value::SqlValue;

/// Sort direction for [`SelectQuery::order_by`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderDir {
    Asc,
    Desc,
}

impl OrderDir {
    const fn as_sql(self) -> &'static str {
        match self {
            Self::Asc => "ASC",
            Self::Desc => "DESC",
        }
    }
}

/// Validates that `ident` is a safe SQL identifier (`[A-Za-z_][A-Za-z0-9_]*`, optional `table.col`).
pub(crate) fn validate_ident(ident: &str) -> DbResult<&str> {
    if ident.is_empty() {
        return Err(DbError::InvalidInput(String::from("empty SQL identifier")));
    }
    for part in ident.split('.') {
        let mut chars = part.chars();
        let Some(first) = chars.next() else {
            return Err(DbError::InvalidInput(format!(
                "invalid SQL identifier '{ident}'"
            )));
        };
        if !(first.is_ascii_alphabetic() || first == '_')
            || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(DbError::InvalidInput(format!(
                "unsafe SQL identifier '{ident}'"
            )));
        }
    }
    Ok(ident)
}

/// Parameterized `SELECT` builder preventing SQL injection while compiling to clean SQLite queries.
#[derive(Debug, Clone)]
pub struct SelectQuery {
    table: String,
    columns: Vec<String>,
    wheres: Vec<String>,
    params: Vec<SqlValue>,
    orders: Vec<(String, OrderDir)>,
    limit: Option<usize>,
    offset: Option<usize>,
}

impl SelectQuery {
    /// Starts a `SELECT * FROM <table>` query.
    #[must_use]
    pub fn from(table: impl Into<String>) -> Self {
        Self {
            table: table.into(),
            columns: Vec::new(),
            wheres: Vec::new(),
            params: Vec::new(),
            orders: Vec::new(),
            limit: None,
            offset: None,
        }
    }

    /// Selects explicit column list instead of `*`.
    #[must_use]
    pub fn columns(mut self, cols: &[&str]) -> Self {
        self.columns = cols.iter().map(|c| (*c).to_owned()).collect();
        self
    }

    /// Adds `col = ?`.
    #[must_use]
    pub fn where_eq(mut self, col: &str, val: impl Into<SqlValue>) -> Self {
        self.wheres.push(format!("{col} = ?"));
        self.params.push(val.into());
        self
    }

    /// Adds `col != ?`.
    #[must_use]
    pub fn where_ne(mut self, col: &str, val: impl Into<SqlValue>) -> Self {
        self.wheres.push(format!("{col} != ?"));
        self.params.push(val.into());
        self
    }

    /// Adds `col > ?`.
    #[must_use]
    pub fn where_gt(mut self, col: &str, val: impl Into<SqlValue>) -> Self {
        self.wheres.push(format!("{col} > ?"));
        self.params.push(val.into());
        self
    }

    /// Adds `col >= ?`.
    #[must_use]
    pub fn where_gte(mut self, col: &str, val: impl Into<SqlValue>) -> Self {
        self.wheres.push(format!("{col} >= ?"));
        self.params.push(val.into());
        self
    }

    /// Adds `col < ?`.
    #[must_use]
    pub fn where_lt(mut self, col: &str, val: impl Into<SqlValue>) -> Self {
        self.wheres.push(format!("{col} < ?"));
        self.params.push(val.into());
        self
    }

    /// Adds `col <= ?`.
    #[must_use]
    pub fn where_lte(mut self, col: &str, val: impl Into<SqlValue>) -> Self {
        self.wheres.push(format!("{col} <= ?"));
        self.params.push(val.into());
        self
    }

    /// Adds `col LIKE ?`.
    #[must_use]
    pub fn where_like(mut self, col: &str, pattern: impl Into<String>) -> Self {
        self.wheres.push(format!("{col} LIKE ?"));
        self.params.push(SqlValue::Text(pattern.into()));
        self
    }

    /// Adds `col IN (?, ?, ...)` (or `1 = 0` when `values` is empty).
    #[must_use]
    pub fn where_in<V: Into<SqlValue>>(
        mut self,
        col: &str,
        values: impl IntoIterator<Item = V>,
    ) -> Self {
        let vals: Vec<SqlValue> = values.into_iter().map(Into::into).collect();
        if vals.is_empty() {
            self.wheres.push(String::from("1 = 0"));
        } else {
            let placeholders = vec!["?"; vals.len()].join(", ");
            self.wheres.push(format!("{col} IN ({placeholders})"));
            self.params.extend(vals);
        }
        self
    }

    /// Adds `col IS NULL`.
    #[must_use]
    pub fn where_null(mut self, col: &str) -> Self {
        self.wheres.push(format!("{col} IS NULL"));
        self
    }

    /// Adds `col IS NOT NULL`.
    #[must_use]
    pub fn where_not_null(mut self, col: &str) -> Self {
        self.wheres.push(format!("{col} IS NOT NULL"));
        self
    }

    /// Appends an `ORDER BY col ASC|DESC` clause.
    #[must_use]
    pub fn order_by(mut self, col: &str, dir: OrderDir) -> Self {
        self.orders.push((col.to_owned(), dir));
        self
    }

    #[must_use]
    pub const fn limit(mut self, limit: usize) -> Self {
        self.limit = Some(limit);
        self
    }

    #[must_use]
    pub const fn offset(mut self, offset: usize) -> Self {
        self.offset = Some(offset);
        self
    }

    /// Validates identifiers and renders `(sql, params)`.
    pub fn build(&self) -> DbResult<(String, Vec<SqlValue>)> {
        let table = validate_ident(&self.table)?;
        let cols = if self.columns.is_empty() {
            String::from("*")
        } else {
            for c in &self.columns {
                validate_ident(c)?;
            }
            self.columns.join(", ")
        };
        let mut sql = format!("SELECT {cols} FROM {table}");
        if !self.wheres.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&self.wheres.join(" AND "));
        }
        if !self.orders.is_empty() {
            sql.push_str(" ORDER BY ");
            for (i, (col, dir)) in self.orders.iter().enumerate() {
                validate_ident(col)?;
                if i > 0 {
                    sql.push_str(", ");
                }
                let _ = write!(sql, "{col} {}", dir.as_sql());
            }
        }
        if let Some(lim) = self.limit {
            let _ = write!(sql, " LIMIT {lim}");
        }
        if let Some(off) = self.offset {
            let _ = write!(sql, " OFFSET {off}");
        }
        Ok((sql, self.params.clone()))
    }
}

/// Parameterized `INSERT` / `INSERT OR REPLACE` / `INSERT OR IGNORE` builder.
#[derive(Debug, Clone)]
pub struct InsertQuery {
    table: String,
    conflict: &'static str,
    columns: Vec<String>,
    params: Vec<SqlValue>,
}

impl InsertQuery {
    #[must_use]
    pub fn into(table: impl Into<String>) -> Self {
        Self {
            table: table.into(),
            conflict: "",
            columns: Vec::new(),
            params: Vec::new(),
        }
    }

    #[must_use]
    pub const fn or_replace(mut self) -> Self {
        self.conflict = " OR REPLACE";
        self
    }

    #[must_use]
    pub const fn or_ignore(mut self) -> Self {
        self.conflict = " OR IGNORE";
        self
    }

    #[must_use]
    pub fn set(mut self, col: impl Into<String>, val: impl Into<SqlValue>) -> Self {
        self.columns.push(col.into());
        self.params.push(val.into());
        self
    }

    pub fn build(&self) -> DbResult<(String, Vec<SqlValue>)> {
        let table = validate_ident(&self.table)?;
        if self.columns.is_empty() {
            return Err(DbError::InvalidInput(String::from(
                "INSERT requires at least one column",
            )));
        }
        for c in &self.columns {
            validate_ident(c)?;
        }
        let cols = self.columns.join(", ");
        let placeholders = vec!["?"; self.columns.len()].join(", ");
        let sql = format!(
            "INSERT{} INTO {table} ({cols}) VALUES ({placeholders})",
            self.conflict
        );
        Ok((sql, self.params.clone()))
    }
}

/// Parameterized `UPDATE` builder.
#[derive(Debug, Clone)]
pub struct UpdateQuery {
    table: String,
    sets: Vec<(String, SqlValue)>,
    wheres: Vec<(String, SqlValue)>,
}

impl UpdateQuery {
    #[must_use]
    pub fn table(table: impl Into<String>) -> Self {
        Self {
            table: table.into(),
            sets: Vec::new(),
            wheres: Vec::new(),
        }
    }

    #[must_use]
    pub fn set(mut self, col: impl Into<String>, val: impl Into<SqlValue>) -> Self {
        self.sets.push((col.into(), val.into()));
        self
    }

    #[must_use]
    pub fn where_eq(mut self, col: impl Into<String>, val: impl Into<SqlValue>) -> Self {
        self.wheres.push((col.into(), val.into()));
        self
    }

    pub fn build(&self) -> DbResult<(String, Vec<SqlValue>)> {
        let table = validate_ident(&self.table)?;
        if self.sets.is_empty() {
            return Err(DbError::InvalidInput(String::from(
                "UPDATE requires at least one SET column",
            )));
        }
        let mut params = Vec::with_capacity(self.sets.len() + self.wheres.len());
        let mut set_parts = Vec::with_capacity(self.sets.len());
        for (col, val) in &self.sets {
            validate_ident(col)?;
            set_parts.push(format!("{col} = ?"));
            params.push(val.clone());
        }
        let mut sql = format!("UPDATE {table} SET {}", set_parts.join(", "));
        if !self.wheres.is_empty() {
            let mut where_parts = Vec::with_capacity(self.wheres.len());
            for (col, val) in &self.wheres {
                validate_ident(col)?;
                where_parts.push(format!("{col} = ?"));
                params.push(val.clone());
            }
            sql.push_str(" WHERE ");
            sql.push_str(&where_parts.join(" AND "));
        }
        Ok((sql, params))
    }
}

/// Parameterized `DELETE FROM` builder.
#[derive(Debug, Clone)]
pub struct DeleteQuery {
    table: String,
    wheres: Vec<(String, SqlValue)>,
}

impl DeleteQuery {
    #[must_use]
    pub fn from(table: impl Into<String>) -> Self {
        Self {
            table: table.into(),
            wheres: Vec::new(),
        }
    }

    #[must_use]
    pub fn where_eq(mut self, col: impl Into<String>, val: impl Into<SqlValue>) -> Self {
        self.wheres.push((col.into(), val.into()));
        self
    }

    pub fn build(&self) -> DbResult<(String, Vec<SqlValue>)> {
        let table = validate_ident(&self.table)?;
        let mut sql = format!("DELETE FROM {table}");
        let mut params = Vec::with_capacity(self.wheres.len());
        if !self.wheres.is_empty() {
            let mut parts = Vec::with_capacity(self.wheres.len());
            for (col, val) in &self.wheres {
                validate_ident(col)?;
                parts.push(format!("{col} = ?"));
                params.push(val.clone());
            }
            sql.push_str(" WHERE ");
            sql.push_str(&parts.join(" AND "));
        }
        Ok((sql, params))
    }
}

/// Ranked FTS5 full-text search hit returned by [`Fts5Table::search`].
#[derive(Debug, Clone, PartialEq)]
pub struct FtsHit {
    pub doc_id: String,
    pub rank: f64,
    pub snippet: String,
}

/// Ergonomic wrapper around a SQLite FTS5 virtual table (`unicode61` tokenizer, BM25 ranking,
/// and snippet extraction) for instant desktop search bars and command palettes.
#[derive(Debug, Clone)]
pub struct Fts5Table {
    name: String,
}

impl Fts5Table {
    /// Creates an [`Fts5Table`] handle for virtual table `name`.
    pub fn new(name: impl Into<String>) -> DbResult<Self> {
        let name = name.into();
        validate_ident(&name)?;
        Ok(Self { name })
    }

    /// Table name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// DDL statement creating the FTS5 virtual table (`doc_id UNINDEXED`, `title`, `body`).
    #[must_use]
    pub fn create_sql(&self) -> String {
        format!(
            "CREATE VIRTUAL TABLE IF NOT EXISTS {} USING fts5(doc_id UNINDEXED, title, body, tokenize='unicode61')",
            self.name
        )
    }

    /// SQL statement deleting an indexed document by `doc_id`.
    #[must_use]
    pub fn delete_sql(&self) -> String {
        format!("DELETE FROM {} WHERE doc_id = ?1", self.name)
    }

    /// SQL statement inserting an indexed document `(doc_id, title, body)`.
    #[must_use]
    pub fn insert_sql(&self) -> String {
        format!(
            "INSERT INTO {} (doc_id, title, body) VALUES (?1, ?2, ?3)",
            self.name
        )
    }

    /// SQL statement executing a BM25-ranked search returning `(doc_id, rank, snippet)`.
    #[must_use]
    pub fn search_sql(&self) -> String {
        format!(
            "SELECT doc_id, bm25({t}) AS rank, snippet({t}, 2, '[', ']', '…', 12) \
             FROM {t} WHERE {t} MATCH ?1 ORDER BY rank LIMIT ?2",
            t = self.name
        )
    }
}
