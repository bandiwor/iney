//! Ergonomic owned SQL values ([`SqlValue`]), row wrappers ([`DbRow`]), and [`FromRow`] mapping.

use rusqlite::types::{Assign, Value, ValueRef};
use rusqlite::{Row, ToSql};

use crate::error::{DbError, DbResult};

/// Owned, `Send + Sync` SQLite parameter/column value cleanly decoupleable from statement lifetimes.
#[derive(Debug, Clone, PartialEq)]
pub enum SqlValue {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl SqlValue {
    /// Returns `true` if this value is SQL `NULL`.
    #[must_use]
    pub const fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    #[must_use]
    pub const fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Integer(v) => Some(*v),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Real(v) => Some(*v),
            Self::Integer(v) => Some(*v as f64),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s.as_str()),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Blob(b) => Some(b.as_slice()),
            _ => None,
        }
    }
}

impl ToSql for SqlValue {
    fn to_sql(&self, a: Assign<'_>) -> rusqlite::Result<()> {
        match self {
            Self::Null => a.assign_null(),
            Self::Integer(v) => v.to_sql(a),
            Self::Real(v) => v.to_sql(a),
            Self::Text(s) => s.as_str().to_sql(a),
            Self::Blob(b) => b.as_slice().to_sql(a),
        }
    }
}

impl From<Value> for SqlValue {
    fn from(value: Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Integer(v) => Self::Integer(v),
            Value::Real(v) => Self::Real(v),
            Value::Text(s) => Self::Text(s),
            Value::Blob(b) => Self::Blob(b),
        }
    }
}

impl From<bool> for SqlValue {
    fn from(v: bool) -> Self {
        Self::Integer(i64::from(v))
    }
}

impl From<i32> for SqlValue {
    fn from(v: i32) -> Self {
        Self::Integer(i64::from(v))
    }
}

impl From<i64> for SqlValue {
    fn from(v: i64) -> Self {
        Self::Integer(v)
    }
}

impl From<u32> for SqlValue {
    fn from(v: u32) -> Self {
        Self::Integer(i64::from(v))
    }
}

impl From<usize> for SqlValue {
    fn from(v: usize) -> Self {
        Self::Integer(v as i64)
    }
}

impl From<f32> for SqlValue {
    fn from(v: f32) -> Self {
        Self::Real(f64::from(v))
    }
}

impl From<f64> for SqlValue {
    fn from(v: f64) -> Self {
        Self::Real(v)
    }
}

impl From<&str> for SqlValue {
    fn from(s: &str) -> Self {
        Self::Text(s.to_owned())
    }
}

impl From<String> for SqlValue {
    fn from(s: String) -> Self {
        Self::Text(s)
    }
}

impl From<&String> for SqlValue {
    fn from(s: &String) -> Self {
        Self::Text(s.clone())
    }
}

impl From<Vec<u8>> for SqlValue {
    fn from(b: Vec<u8>) -> Self {
        Self::Blob(b)
    }
}

impl From<&[u8]> for SqlValue {
    fn from(b: &[u8]) -> Self {
        Self::Blob(b.to_vec())
    }
}

impl<T: Into<Self>> From<Option<T>> for SqlValue {
    fn from(opt: Option<T>) -> Self {
        match opt {
            Some(v) => v.into(),
            None => Self::Null,
        }
    }
}

/// Converts a single SQLite column value into a typed Rust value.
pub trait FromSqlValue: Sized {
    fn from_sql_value(val: ValueRef<'_>) -> DbResult<Self>;
}

impl FromSqlValue for SqlValue {
    fn from_sql_value(val: ValueRef<'_>) -> DbResult<Self> {
        Ok(match val {
            ValueRef::Null => Self::Null,
            ValueRef::Integer(v) => Self::Integer(v),
            ValueRef::Real(v) => Self::Real(v),
            ValueRef::Text(bytes) => {
                let s = std::str::from_utf8(bytes)
                    .map_err(|e| DbError::Decode(format!("invalid UTF-8 text column: {e}")))?;
                Self::Text(s.to_owned())
            }
            ValueRef::Blob(bytes) => Self::Blob(bytes.to_vec()),
        })
    }
}

impl FromSqlValue for i64 {
    fn from_sql_value(val: ValueRef<'_>) -> DbResult<Self> {
        val.as_i64()
            .map_err(|e| DbError::Decode(format!("expected INTEGER column: {e}")))
    }
}

impl FromSqlValue for i32 {
    fn from_sql_value(val: ValueRef<'_>) -> DbResult<Self> {
        let v = i64::from_sql_value(val)?;
        Self::try_from(v).map_err(|_| DbError::Decode(format!("INTEGER {v} out of range for i32")))
    }
}

impl FromSqlValue for u32 {
    fn from_sql_value(val: ValueRef<'_>) -> DbResult<Self> {
        let v = i64::from_sql_value(val)?;
        Self::try_from(v).map_err(|_| DbError::Decode(format!("INTEGER {v} out of range for u32")))
    }
}

impl FromSqlValue for usize {
    fn from_sql_value(val: ValueRef<'_>) -> DbResult<Self> {
        let v = i64::from_sql_value(val)?;
        Self::try_from(v)
            .map_err(|_| DbError::Decode(format!("INTEGER {v} out of range for usize")))
    }
}

impl FromSqlValue for bool {
    fn from_sql_value(val: ValueRef<'_>) -> DbResult<Self> {
        Ok(i64::from_sql_value(val)? != 0)
    }
}

impl FromSqlValue for f64 {
    fn from_sql_value(val: ValueRef<'_>) -> DbResult<Self> {
        match val {
            ValueRef::Real(v) => Ok(v),
            ValueRef::Integer(v) => Ok(v as Self),
            other => Err(DbError::Decode(format!(
                "expected REAL/INTEGER column, got {:?}",
                other.data_type()
            ))),
        }
    }
}

impl FromSqlValue for f32 {
    fn from_sql_value(val: ValueRef<'_>) -> DbResult<Self> {
        Ok(f64::from_sql_value(val)? as Self)
    }
}

impl FromSqlValue for String {
    fn from_sql_value(val: ValueRef<'_>) -> DbResult<Self> {
        val.as_str()
            .map(str::to_owned)
            .map_err(|e| DbError::Decode(format!("expected TEXT column: {e}")))
    }
}

impl FromSqlValue for Vec<u8> {
    fn from_sql_value(val: ValueRef<'_>) -> DbResult<Self> {
        val.as_blob()
            .map(<[u8]>::to_vec)
            .map_err(|e| DbError::Decode(format!("expected BLOB column: {e}")))
    }
}

impl<T: FromSqlValue> FromSqlValue for Option<T> {
    fn from_sql_value(val: ValueRef<'_>) -> DbResult<Self> {
        if matches!(val, ValueRef::Null) {
            Ok(None)
        } else {
            T::from_sql_value(val).map(Some)
        }
    }
}

/// Borrowed view over a single SQLite result row with zero-boilerplate typed getters.
pub struct DbRow<'stmt> {
    inner: &'stmt Row<'stmt>,
}

impl std::fmt::Debug for DbRow<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DbRow")
            .field("columns", &self.column_count())
            .finish()
    }
}

impl<'stmt> DbRow<'stmt> {
    pub(crate) const fn new(inner: &'stmt Row<'stmt>) -> Self {
        Self { inner }
    }

    /// Number of columns in this result row.
    #[must_use]
    pub fn column_count(&self) -> usize {
        self.inner.as_ref().column_count()
    }

    /// Reads column at 0-based `index` as type `T`.
    pub fn get<T: FromSqlValue>(&self, index: usize) -> DbResult<T> {
        let raw = self.inner.get_ref(index)?;
        T::from_sql_value(raw)
    }

    /// Reads column named `name` as type `T`.
    pub fn get_by_name<T: FromSqlValue>(&self, name: &str) -> DbResult<T> {
        let raw = self.inner.get_ref(name)?;
        T::from_sql_value(raw)
    }
}

/// Decodes a [`DbRow`] into a typed Rust struct, primitive, or tuple.
pub trait FromRow: Sized {
    fn from_row(row: &DbRow<'_>) -> DbResult<Self>;
}

impl FromRow for Vec<SqlValue> {
    fn from_row(row: &DbRow<'_>) -> DbResult<Self> {
        let count = row.column_count();
        let mut out = Self::with_capacity(count);
        for i in 0..count {
            out.push(row.get::<SqlValue>(i)?);
        }
        Ok(out)
    }
}

impl<T: FromSqlValue> FromRow for (T,) {
    fn from_row(row: &DbRow<'_>) -> DbResult<Self> {
        Ok((row.get(0)?,))
    }
}

impl<A: FromSqlValue, B: FromSqlValue> FromRow for (A, B) {
    fn from_row(row: &DbRow<'_>) -> DbResult<Self> {
        Ok((row.get(0)?, row.get(1)?))
    }
}

impl<A: FromSqlValue, B: FromSqlValue, C: FromSqlValue> FromRow for (A, B, C) {
    fn from_row(row: &DbRow<'_>) -> DbResult<Self> {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    }
}

impl<A: FromSqlValue, B: FromSqlValue, C: FromSqlValue, D: FromSqlValue> FromRow for (A, B, C, D) {
    fn from_row(row: &DbRow<'_>) -> DbResult<Self> {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    }
}

impl<A: FromSqlValue, B: FromSqlValue, C: FromSqlValue, D: FromSqlValue, E: FromSqlValue> FromRow
    for (A, B, C, D, E)
{
    fn from_row(row: &DbRow<'_>) -> DbResult<Self> {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
        ))
    }
}

/// Builds a stack-allocated `[SqlValue; N]` parameter array concisely (zero heap allocation for
/// `&sql_params![id, "hello", true]`, or `.to_vec()` for async calls).
#[macro_export]
macro_rules! sql_params {
    () => {
        [$crate::SqlValue::Null; 0]
    };
    ($($val:expr),+ $(,)?) => {
        [$($crate::SqlValue::from($val)),+]
    };
}
