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
            let mut clause = String::with_capacity(col.len() + 6 + vals.len() * 3);
            clause.push_str(col);
            clause.push_str(" IN (");
            for i in 0..vals.len() {
                if i > 0 {
                    clause.push_str(", ");
                }
                clause.push('?');
            }
            clause.push(')');
            self.wheres.push(clause);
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
        for c in &self.columns {
            validate_ident(c)?;
        }
        for (col, _) in &self.orders {
            validate_ident(col)?;
        }

        let mut sql = String::with_capacity(
            32 + table.len()
                + self.columns.len() * 12
                + self.wheres.len() * 16
                + self.orders.len() * 16,
        );
        sql.push_str("SELECT ");
        if self.columns.is_empty() {
            sql.push('*');
        } else {
            for (i, c) in self.columns.iter().enumerate() {
                if i > 0 {
                    sql.push_str(", ");
                }
                sql.push_str(c);
            }
        }
        sql.push_str(" FROM ");
        sql.push_str(table);
        if !self.wheres.is_empty() {
            sql.push_str(" WHERE ");
            for (i, w) in self.wheres.iter().enumerate() {
                if i > 0 {
                    sql.push_str(" AND ");
                }
                sql.push_str(w);
            }
        }
        if !self.orders.is_empty() {
            sql.push_str(" ORDER BY ");
            for (i, (col, dir)) in self.orders.iter().enumerate() {
                if i > 0 {
                    sql.push_str(", ");
                }
                let _ = write!(sql, "{col} {}", dir.as_sql());
            }
        }
        let extra = usize::from(self.limit.is_some()) + usize::from(self.offset.is_some());
        let mut params = Vec::with_capacity(self.params.len() + extra);
        params.extend(self.params.iter().cloned());
        if let Some(lim) = self.limit {
            sql.push_str(" LIMIT ?");
            params.push(SqlValue::from(lim));
        }
        if let Some(off) = self.offset {
            sql.push_str(" OFFSET ?");
            params.push(SqlValue::from(off));
        }
        Ok((sql, params))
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
        let mut sql =
            String::with_capacity(32 + self.conflict.len() + table.len() + self.columns.len() * 14);
        sql.push_str("INSERT");
        sql.push_str(self.conflict);
        sql.push_str(" INTO ");
        sql.push_str(table);
        sql.push_str(" (");
        for (i, c) in self.columns.iter().enumerate() {
            if i > 0 {
                sql.push_str(", ");
            }
            sql.push_str(c);
        }
        sql.push_str(") VALUES (");
        for i in 0..self.columns.len() {
            if i > 0 {
                sql.push_str(", ");
            }
            sql.push('?');
        }
        sql.push(')');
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
        for (col, _) in &self.sets {
            validate_ident(col)?;
        }
        for (col, _) in &self.wheres {
            validate_ident(col)?;
        }
        let mut params = Vec::with_capacity(self.sets.len() + self.wheres.len());
        let mut sql =
            String::with_capacity(24 + table.len() + (self.sets.len() + self.wheres.len()) * 16);
        sql.push_str("UPDATE ");
        sql.push_str(table);
        sql.push_str(" SET ");
        for (i, (col, val)) in self.sets.iter().enumerate() {
            if i > 0 {
                sql.push_str(", ");
            }
            sql.push_str(col);
            sql.push_str(" = ?");
            params.push(val.clone());
        }
        if !self.wheres.is_empty() {
            sql.push_str(" WHERE ");
            for (i, (col, val)) in self.wheres.iter().enumerate() {
                if i > 0 {
                    sql.push_str(" AND ");
                }
                sql.push_str(col);
                sql.push_str(" = ?");
                params.push(val.clone());
            }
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
        for (col, _) in &self.wheres {
            validate_ident(col)?;
        }
        let mut sql = String::with_capacity(20 + table.len() + self.wheres.len() * 16);
        sql.push_str("DELETE FROM ");
        sql.push_str(table);
        let mut params = Vec::with_capacity(self.wheres.len());
        if !self.wheres.is_empty() {
            sql.push_str(" WHERE ");
            for (i, (col, val)) in self.wheres.iter().enumerate() {
                if i > 0 {
                    sql.push_str(" AND ");
                }
                sql.push_str(col);
                sql.push_str(" = ?");
                params.push(val.clone());
            }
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
    create_sql: String,
    delete_sql: String,
    insert_sql: String,
    search_sql: String,
}

impl Fts5Table {
    /// Creates an [`Fts5Table`] handle for virtual table `name`.
    pub fn new(name: impl Into<String>) -> DbResult<Self> {
        let name = name.into();
        validate_ident(&name)?;
        let create_sql = format!(
            "CREATE VIRTUAL TABLE IF NOT EXISTS {name} USING fts5(doc_id UNINDEXED, title, body, tokenize='unicode61')"
        );
        let delete_sql = format!("DELETE FROM {name} WHERE doc_id = ?1");
        let insert_sql = format!("INSERT INTO {name} (doc_id, title, body) VALUES (?1, ?2, ?3)");
        let search_sql = format!(
            "SELECT doc_id, bm25({name}) AS rank, snippet({name}, 2, '[', ']', '…', 12) \
             FROM {name} WHERE {name} MATCH ?1 ORDER BY rank LIMIT ?2"
        );
        Ok(Self {
            name,
            create_sql,
            delete_sql,
            insert_sql,
            search_sql,
        })
    }

    /// Table name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub(crate) fn create_sql_str(&self) -> &str {
        &self.create_sql
    }

    #[must_use]
    pub(crate) fn delete_sql_str(&self) -> &str {
        &self.delete_sql
    }

    #[must_use]
    pub(crate) fn insert_sql_str(&self) -> &str {
        &self.insert_sql
    }

    #[must_use]
    pub(crate) fn search_sql_str(&self) -> &str {
        &self.search_sql
    }

    /// DDL statement creating the FTS5 virtual table (`doc_id UNINDEXED`, `title`, `body`).
    #[must_use]
    pub fn create_sql(&self) -> String {
        self.create_sql.clone()
    }

    /// SQL statement deleting an indexed document by `doc_id`.
    #[must_use]
    pub fn delete_sql(&self) -> String {
        self.delete_sql.clone()
    }

    /// SQL statement inserting an indexed document `(doc_id, title, body)`.
    #[must_use]
    pub fn insert_sql(&self) -> String {
        self.insert_sql.clone()
    }

    /// SQL statement executing a BM25-ranked search returning `(doc_id, rank, snippet)`.
    #[must_use]
    pub fn search_sql(&self) -> String {
        self.search_sql.clone()
    }
}
