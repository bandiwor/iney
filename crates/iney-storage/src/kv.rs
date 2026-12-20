//! Thread-safe persistent key-value store with JSON/binary backends, TTL, namespaces, and migrations.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::atomic::{Durability, read_opt, write_atomic};
use crate::value::{
    CodecError, StorageCodec, StorageValue, decode_binary, decode_json, encode_binary, encode_json,
};

/// Unified error type for `iney-storage` operations.
#[derive(Debug)]
pub enum StorageError {
    Io(std::io::Error),
    Codec(CodecError),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "storage I/O error: {e}"),
            Self::Codec(e) => write!(f, "storage codec error: {e}"),
        }
    }
}

impl std::error::Error for StorageError {}

impl From<std::io::Error> for StorageError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<CodecError> for StorageError {
    fn from(e: CodecError) -> Self {
        Self::Codec(e)
    }
}

/// On-disk serialization format for [`KvStore`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageFormat {
    /// Human-readable pretty JSON (ideal for user-editable `settings.json`).
    Json,
    /// Compact CRC32-verified binary `INYS` format (fastest load/save for sessions & state).
    Binary,
    /// Ephemeral in-memory store (zero disk I/O, ideal for tests & incognito mode).
    Memory,
}

#[derive(Debug, Clone)]
struct StoredRecord {
    value: StorageValue,
    expires_at_ms: Option<u64>,
}

impl StoredRecord {
    fn is_expired(&self, now_ms: u64) -> bool {
        self.expires_at_ms.is_some_and(|exp| now_ms >= exp)
    }
}

#[derive(Debug)]
struct StoreInner {
    path: Option<PathBuf>,
    format: StorageFormat,
    durability: Durability,
    auto_flush: bool,
    revision: u64,
    flushed_revision: u64,
    schema_version: u32,
    records: BTreeMap<String, StoredRecord>,
}

/// Thread-safe, crash-safe persistent key-value store.
///
/// Cheap to clone (`Arc<RwLock<...>>`), supports both JSON and CRC32 binary formats,
/// optional per-key TTL expiration, namespace prefixes, and atomic schema migrations.
#[derive(Debug, Clone)]
pub struct KvStore {
    inner: Arc<RwLock<StoreInner>>,
    flush_lock: Arc<Mutex<()>>,
}

impl KvStore {
    /// Opens (or creates on first write) a pretty JSON key-value store at `path`.
    pub fn open_json(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        Self::open_with(path.as_ref(), StorageFormat::Json, Durability::Strict)
    }

    /// Opens (or creates on first write) a compact CRC32-verified binary store at `path`.
    pub fn open_binary(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        Self::open_with(path.as_ref(), StorageFormat::Binary, Durability::Strict)
    }

    /// Creates an ephemeral in-memory store (zero disk writes).
    pub fn in_memory() -> Self {
        Self {
            inner: Arc::new(RwLock::new(StoreInner {
                path: None,
                format: StorageFormat::Memory,
                durability: Durability::Fast,
                auto_flush: false,
                revision: 0,
                flushed_revision: 0,
                schema_version: 0,
                records: BTreeMap::new(),
            })),
            flush_lock: Arc::new(Mutex::new(())),
        }
    }

    /// Opens a store with explicit format and flush durability policy.
    pub fn open_with(
        path: &Path,
        format: StorageFormat,
        durability: Durability,
    ) -> Result<Self, StorageError> {
        let mut schema_version = 0_u32;
        let mut records = BTreeMap::new();

        if let Some(raw_bytes) = read_opt(path)? {
            let root = match format {
                StorageFormat::Json => {
                    let s = std::str::from_utf8(&raw_bytes)
                        .map_err(|_| CodecError::new("storage JSON file is not valid UTF-8"))?;
                    decode_json(s)?
                }
                StorageFormat::Binary => decode_binary(&raw_bytes)?,
                StorageFormat::Memory => StorageValue::Null,
            };
            unpack_envelope(&root, &mut schema_version, &mut records);
        }

        let now = now_epoch_ms();
        records.retain(|_, rec| !rec.is_expired(now));

        Ok(Self {
            inner: Arc::new(RwLock::new(StoreInner {
                path: Some(path.to_path_buf()),
                format,
                durability,
                auto_flush: true,
                revision: 0,
                flushed_revision: 0,
                schema_version,
                records,
            })),
            flush_lock: Arc::new(Mutex::new(())),
        })
    }

    /// Enables or disables automatic atomic flush after every write (`true` by default).
    /// Disable temporarily when writing many keys in a batch, then call [`Self::flush`].
    pub fn set_auto_flush(&self, enabled: bool) {
        let mut guard = self.inner.write().expect("kv store lock poisoned");
        guard.auto_flush = enabled;
    }

    /// Returns the stored schema version (defaults to `0` for new stores).
    pub fn schema_version(&self) -> u32 {
        self.inner
            .read()
            .expect("kv store lock poisoned")
            .schema_version
    }

    /// Runs an atomic forward migration closure whenever `self.schema_version() < target_version`.
    ///
    /// Executes `migrate_fn` against an isolated staging copy so partial mutations are rolled back
    /// automatically if `migrate_fn` returns `Err(_)`. Data and the new schema version are published
    /// together only on success.
    pub fn migrate(
        &self,
        target_version: u32,
        migrate_fn: impl FnOnce(u32, &Self) -> Result<(), StorageError>,
    ) -> Result<bool, StorageError> {
        let (current, staged_records) = {
            let guard = self.inner.read().expect("kv store lock poisoned");
            if guard.schema_version >= target_version {
                return Ok(false);
            }
            (guard.schema_version, guard.records.clone())
        };

        let staging = Self {
            inner: Arc::new(RwLock::new(StoreInner {
                path: None,
                format: StorageFormat::Memory,
                durability: Durability::Fast,
                auto_flush: false,
                revision: 0,
                flushed_revision: 0,
                schema_version: current,
                records: staged_records,
            })),
            flush_lock: Arc::new(Mutex::new(())),
        };

        migrate_fn(current, &staging)?;

        let final_records = staging
            .inner
            .read()
            .expect("staging kv lock poisoned")
            .records
            .clone();
        {
            let mut guard = self.inner.write().expect("kv store lock poisoned");
            if guard.schema_version >= target_version {
                return Ok(false);
            }
            guard.records = final_records;
            guard.schema_version = target_version;
            guard.revision = guard.revision.wrapping_add(1);
        }
        self.flush()?;
        Ok(true)
    }

    /// Retrieves and decodes a typed value by key, returning `None` if absent, expired, or mismatched type.
    pub fn get<T: StorageCodec>(&self, key: &str) -> Option<T> {
        let now = now_epoch_ms();
        let guard = self.inner.read().expect("kv store lock poisoned");
        let rec = guard.records.get(key)?;
        if rec.is_expired(now) {
            return None;
        }
        T::from_storage(&rec.value)
    }

    /// Retrieves a typed value or returns `default` if absent/expired.
    pub fn get_or<T: StorageCodec>(&self, key: &str, default: T) -> T {
        self.get(key).unwrap_or(default)
    }

    /// Stores a typed value persistently (flushing immediately if `auto_flush` is enabled).
    pub fn set<T: StorageCodec>(
        &self,
        key: impl Into<String>,
        value: &T,
    ) -> Result<(), StorageError> {
        self.set_raw(key.into(), value.to_storage(), None)
    }

    /// Stores a typed value that automatically expires after `ttl`.
    pub fn set_with_ttl<T: StorageCodec>(
        &self,
        key: impl Into<String>,
        value: &T,
        ttl: Duration,
    ) -> Result<(), StorageError> {
        let expires_at = now_epoch_ms().saturating_add(ttl.as_millis() as u64);
        self.set_raw(key.into(), value.to_storage(), Some(expires_at))
    }

    /// Stores a [`StorageValue`] directly.
    pub fn set_value(
        &self,
        key: impl Into<String>,
        value: impl Into<StorageValue>,
    ) -> Result<(), StorageError> {
        self.set_raw(key.into(), value.into(), None)
    }

    /// Removes `key`, returning `true` only if a live (non-expired) entry was removed.
    pub fn remove(&self, key: &str) -> Result<bool, StorageError> {
        let now = now_epoch_ms();
        let (was_live, should_flush) = {
            let mut guard = self.inner.write().expect("kv store lock poisoned");
            let removed = guard.records.remove(key);
            let live = removed.as_ref().is_some_and(|rec| !rec.is_expired(now));
            if removed.is_some() {
                guard.revision = guard.revision.wrapping_add(1);
            }
            (live, removed.is_some() && guard.auto_flush)
        };
        if should_flush {
            self.flush()?;
        }
        Ok(was_live)
    }

    /// Returns `true` if `key` exists and is not expired.
    pub fn contains(&self, key: &str) -> bool {
        let now = now_epoch_ms();
        let guard = self.inner.read().expect("kv store lock poisoned");
        guard
            .records
            .get(key)
            .is_some_and(|rec| !rec.is_expired(now))
    }

    /// Returns all non-expired keys matching `prefix` in sorted order.
    pub fn keys_with_prefix(&self, prefix: &str) -> Vec<String> {
        let now = now_epoch_ms();
        let guard = self.inner.read().expect("kv store lock poisoned");
        guard
            .records
            .iter()
            .filter(|(k, rec)| k.starts_with(prefix) && !rec.is_expired(now))
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// Removes all entries in the store.
    pub fn clear(&self) -> Result<(), StorageError> {
        let should_flush = {
            let mut guard = self.inner.write().expect("kv store lock poisoned");
            guard.records.clear();
            guard.revision = guard.revision.wrapping_add(1);
            guard.auto_flush
        };
        if should_flush {
            self.flush()?;
        }
        Ok(())
    }

    /// Creates a scoped view prefixing every key with `"{prefix}."` (e.g. `store.namespace("ui")`).
    pub fn namespace(&self, prefix: impl Into<String>) -> NamespaceView {
        NamespaceView {
            store: self.clone(),
            prefix: prefix.into(),
        }
    }

    /// Atomically flushes pending changes to disk (no-op for `Memory` stores or clean stores).
    ///
    /// Serialized across concurrent clones; if an I/O error occurs, pending revisions remain
    /// marked dirty so a subsequent [`Self::flush`] retry reliably persists them.
    pub fn flush(&self) -> Result<(), StorageError> {
        let _flush_guard = self.flush_lock.lock().expect("kv flush lock poisoned");
        loop {
            let now = now_epoch_ms();
            let snapshot = {
                let mut guard = self.inner.write().expect("kv store lock poisoned");
                guard.records.retain(|_, rec| !rec.is_expired(now));
                if guard.revision == guard.flushed_revision
                    || matches!(guard.format, StorageFormat::Memory)
                {
                    return Ok(());
                }
                let Some(path) = guard.path.clone() else {
                    guard.flushed_revision = guard.revision;
                    return Ok(());
                };
                let envelope = pack_envelope(guard.schema_version, &guard.records);
                let bytes = match guard.format {
                    StorageFormat::Json => encode_json(&envelope).into_bytes(),
                    StorageFormat::Binary => encode_binary(&envelope),
                    StorageFormat::Memory => Vec::new(),
                };
                (path, bytes, guard.durability, guard.revision)
            };

            let (path, bytes, durability, snap_rev) = snapshot;
            write_atomic(&path, &bytes, durability)?;

            let mut guard = self.inner.write().expect("kv store lock poisoned");
            guard.flushed_revision = snap_rev;
            if guard.revision == guard.flushed_revision {
                return Ok(());
            }
        }
    }

    fn set_raw(
        &self,
        key: String,
        value: StorageValue,
        expires_at_ms: Option<u64>,
    ) -> Result<(), StorageError> {
        let should_flush = {
            let mut guard = self.inner.write().expect("kv store lock poisoned");
            guard.records.insert(
                key,
                StoredRecord {
                    value,
                    expires_at_ms,
                },
            );
            guard.revision = guard.revision.wrapping_add(1);
            guard.auto_flush
        };
        if should_flush {
            self.flush()?;
        }
        Ok(())
    }
}

/// Namespace-prefixed view over a [`KvStore`] (`ns.set("theme", ...)` writes `"ui.theme"`).
#[derive(Debug, Clone)]
pub struct NamespaceView {
    store: KvStore,
    prefix: String,
}

impl NamespaceView {
    fn full_key(&self, key: &str) -> String {
        format!("{}.{key}", self.prefix)
    }

    pub fn get<T: StorageCodec>(&self, key: &str) -> Option<T> {
        self.store.get(&self.full_key(key))
    }

    pub fn get_or<T: StorageCodec>(&self, key: &str, default: T) -> T {
        self.store.get_or(&self.full_key(key), default)
    }

    pub fn set<T: StorageCodec>(&self, key: &str, value: &T) -> Result<(), StorageError> {
        self.store.set(self.full_key(key), value)
    }

    pub fn set_with_ttl<T: StorageCodec>(
        &self,
        key: &str,
        value: &T,
        ttl: Duration,
    ) -> Result<(), StorageError> {
        self.store.set_with_ttl(self.full_key(key), value, ttl)
    }

    pub fn remove(&self, key: &str) -> Result<bool, StorageError> {
        self.store.remove(&self.full_key(key))
    }

    pub fn nested(&self, sub: &str) -> Self {
        Self {
            store: self.store.clone(),
            prefix: format!("{}.{sub}", self.prefix),
        }
    }

    pub const fn root(&self) -> &KvStore {
        &self.store
    }
}

fn pack_envelope(schema_version: u32, records: &BTreeMap<String, StoredRecord>) -> StorageValue {
    let mut values_map = BTreeMap::new();
    let mut ttl_map = BTreeMap::new();
    for (k, rec) in records {
        values_map.insert(k.clone(), rec.value.clone());
        if let Some(exp) = rec.expires_at_ms {
            ttl_map.insert(k.clone(), StorageValue::Int(exp as i64));
        }
    }
    let mut root = BTreeMap::new();
    root.insert(
        String::from("_schema_version"),
        StorageValue::Int(i64::from(schema_version)),
    );
    root.insert(String::from("data"), StorageValue::Map(values_map));
    if !ttl_map.is_empty() {
        root.insert(String::from("_expires_ms"), StorageValue::Map(ttl_map));
    }
    StorageValue::Map(root)
}

fn unpack_envelope(
    root: &StorageValue,
    schema_version: &mut u32,
    records: &mut BTreeMap<String, StoredRecord>,
) {
    let Some(map) = root.as_map() else {
        return;
    };
    if let Some(ver) = map
        .get("_schema_version")
        .and_then(StorageValue::as_i64)
        .and_then(|v| u32::try_from(v).ok())
    {
        *schema_version = ver;
    }
    let ttl_map = map.get("_expires_ms").and_then(StorageValue::as_map);
    if let Some(data_map) = map.get("data").and_then(StorageValue::as_map) {
        for (k, v) in data_map {
            let expires_at_ms = ttl_map
                .and_then(|m| m.get(k))
                .and_then(StorageValue::as_i64)
                .and_then(|v| u64::try_from(v).ok());
            records.insert(
                k.clone(),
                StoredRecord {
                    value: v.clone(),
                    expires_at_ms,
                },
            );
        }
    } else {
        // Gracefully load flat user-authored JSON objects as well!
        for (k, v) in map {
            if !k.starts_with('_') {
                records.insert(
                    k.clone(),
                    StoredRecord {
                        value: v.clone(),
                        expires_at_ms: None,
                    },
                );
            }
        }
    }
}

pub(crate) fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}
