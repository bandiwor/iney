//! Thread-safe persistent key-value store with JSON/binary backends, TTL, namespaces, and migrations.

use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::atomic::{Durability, read_opt, write_atomic};
use crate::value::{
    CodecError, StorageCodec, StorageValue, decode_binary, decode_json, encode_binary_kv_envelope,
    encode_json_kv_envelope,
};

/// Unified error type for `iney-storage` operations.
#[derive(Debug)]
pub enum StorageError {
    Io(std::io::Error),
    Codec(CodecError),
    /// A concurrent write or deletion modified the store while an isolated operation (such as
    /// [`KvStore::migrate`]) was running. No data was overwritten; retry with fresh state.
    Conflict,
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "storage I/O error: {e}"),
            Self::Codec(e) => write!(f, "storage codec error: {e}"),
            Self::Conflict => {
                f.write_str("storage write conflict: store was modified concurrently")
            }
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
    /// Expiration timestamp in Unix epoch milliseconds (`NonZeroU64` niche: `8 B` vs `16 B`;
    /// `None` = never expires, epoch `0` is clamped to `1` so already-expired records stay expired).
    expires_at_ms: Option<NonZeroU64>,
}

const _: () = {
    assert!(size_of::<StoredRecord>() == size_of::<StorageValue>() + 8);
};

impl StoredRecord {
    #[inline]
    fn encode_expiry(ms: Option<u64>) -> Option<NonZeroU64> {
        ms.map(|v| NonZeroU64::new(v.max(1)).expect("clamped >= 1"))
    }

    fn is_expired(&self, now_ms: u64) -> bool {
        self.expires_at_ms.is_some_and(|exp| now_ms >= exp.get())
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

#[derive(Debug)]
struct StoreCore {
    inner: RwLock<StoreInner>,
    flush_lock: Mutex<()>,
}

impl StoreCore {
    fn new(inner: StoreInner) -> Self {
        Self {
            inner: RwLock::new(inner),
            flush_lock: Mutex::new(()),
        }
    }

    fn flush(&self) -> Result<(), StorageError> {
        let _flush_guard = self.flush_lock.lock().expect("kv flush lock poisoned");
        loop {
            let mut needs_prune = false;
            let snapshot = {
                let guard = self.inner.read().expect("kv store lock poisoned");
                if guard.revision == guard.flushed_revision
                    || matches!(guard.format, StorageFormat::Memory)
                {
                    return Ok(());
                }
                let mut ttl_count = 0_usize;
                let mut now_opt = None;
                for rec in guard.records.values() {
                    if let Some(exp) = rec.expires_at_ms {
                        let now = *now_opt.get_or_insert_with(now_epoch_ms);
                        if now >= exp.get() {
                            needs_prune = true;
                            break;
                        }
                        ttl_count += 1;
                    }
                }
                if needs_prune {
                    None
                } else if let Some(path) = guard.path.clone() {
                    let bytes = encode_records_bytes(
                        guard.format,
                        guard.schema_version,
                        &guard.records,
                        ttl_count,
                    );
                    Some((path, bytes, guard.durability, guard.revision))
                } else {
                    None
                }
            };

            let snapshot = if let Some(snap) = snapshot {
                snap
            } else {
                let mut guard = self.inner.write().expect("kv store lock poisoned");
                if needs_prune {
                    let now = now_epoch_ms();
                    guard.records.retain(|_, rec| !rec.is_expired(now));
                }
                if guard.revision == guard.flushed_revision
                    || matches!(guard.format, StorageFormat::Memory)
                {
                    return Ok(());
                }
                let Some(path) = guard.path.clone() else {
                    guard.flushed_revision = guard.revision;
                    return Ok(());
                };
                let ttl_count = guard
                    .records
                    .values()
                    .filter(|r| r.expires_at_ms.is_some())
                    .count();
                let bytes = encode_records_bytes(
                    guard.format,
                    guard.schema_version,
                    &guard.records,
                    ttl_count,
                );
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
}

type FlushErrorHandler = Box<dyn Fn(StorageError) + Send + Sync>;

struct BgState {
    dirty: bool,
    shutdown: bool,
    coalesce_delay: Duration,
    deadline: Option<Instant>,
    worker: Option<JoinHandle<()>>,
    on_error: Option<FlushErrorHandler>,
    last_error: Option<String>,
}

struct BgFlusher {
    state: Mutex<BgState>,
    cond: Condvar,
}

impl fmt::Debug for BgFlusher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BgFlusher").finish_non_exhaustive()
    }
}

impl BgFlusher {
    fn new() -> Self {
        Self {
            state: Mutex::new(BgState {
                dirty: false,
                shutdown: false,
                coalesce_delay: Duration::from_millis(20),
                deadline: None,
                worker: None,
                on_error: None,
                last_error: None,
            }),
            cond: Condvar::new(),
        }
    }

    fn schedule(self: &Arc<Self>, core: &Arc<StoreCore>) {
        let mut st = self.state.lock().expect("kv bg lock poisoned");
        if st.shutdown {
            return;
        }
        st.dirty = true;
        st.deadline = Some(Instant::now() + st.coalesce_delay);
        if st.worker.is_none() {
            let core_w = Arc::clone(core);
            let bg_w = Arc::clone(self);
            let handle = std::thread::Builder::new()
                .name(String::from("iney-kv-flush"))
                .spawn(move || bg_w.run_worker(&core_w))
                .ok();
            st.worker = handle;
        }
        self.cond.notify_one();
    }

    fn run_worker(&self, core: &StoreCore) {
        loop {
            let should_flush = {
                let Ok(mut st) = self.state.lock() else {
                    return;
                };
                loop {
                    if st.shutdown {
                        let dirty = st.dirty;
                        st.dirty = false;
                        st.deadline = None;
                        break (dirty, true);
                    }
                    if !st.dirty {
                        let Ok(next) = self.cond.wait(st) else {
                            return;
                        };
                        st = next;
                        continue;
                    }
                    if let Some(deadline) = st.deadline {
                        let now = Instant::now();
                        if now < deadline {
                            let wait = deadline.saturating_duration_since(now);
                            let Ok((next, _)) = self.cond.wait_timeout(st, wait) else {
                                return;
                            };
                            st = next;
                            continue;
                        }
                    }
                    st.dirty = false;
                    st.deadline = None;
                    break (true, false);
                }
            };

            let (do_flush, exiting) = should_flush;
            if do_flush {
                if let Err(err) = core.flush() {
                    let msg = err.to_string();
                    let mut st = self.state.lock().expect("kv bg lock poisoned");
                    st.last_error = Some(msg);
                    if let Some(cb) = st.on_error.as_ref() {
                        cb(err);
                    }
                } else if let Ok(mut st) = self.state.lock() {
                    st.last_error = None;
                }
            }
            if exiting {
                return;
            }
        }
    }

    fn shutdown_and_join(&self, core: &StoreCore) {
        let worker = {
            let mut st = self.state.lock().expect("kv bg lock poisoned");
            st.shutdown = true;
            st.deadline = None;
            self.cond.notify_all();
            st.worker.take()
        };
        if let Some(handle) = worker {
            let _ = handle.join();
        }
        // Final best-effort flush in case a write raced right before shutdown without spawning.
        let _ = core.flush();
    }
}

#[derive(Debug)]
struct KvStoreShared {
    core: Arc<StoreCore>,
    bg: Arc<BgFlusher>,
}

impl Drop for KvStoreShared {
    fn drop(&mut self) {
        self.bg.shutdown_and_join(&self.core);
    }
}

/// Thread-safe, crash-safe persistent key-value store.
///
/// Cheap to clone (`Arc<...>`), supports both JSON and CRC32 binary formats,
/// optional per-key TTL expiration, namespace prefixes, atomic schema migrations,
/// and coalesced non-blocking background persistence with guaranteed flush on drop.
#[derive(Debug, Clone)]
pub struct KvStore {
    shared: Arc<KvStoreShared>,
}

impl KvStore {
    fn from_inner(inner: StoreInner) -> Self {
        Self {
            shared: Arc::new(KvStoreShared {
                core: Arc::new(StoreCore::new(inner)),
                bg: Arc::new(BgFlusher::new()),
            }),
        }
    }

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
        Self::from_inner(StoreInner {
            path: None,
            format: StorageFormat::Memory,
            durability: Durability::Fast,
            auto_flush: false,
            revision: 0,
            flushed_revision: 0,
            schema_version: 0,
            records: BTreeMap::new(),
        })
    }

    /// Opens a store with explicit format and flush durability policy.
    ///
    /// When `format` is [`StorageFormat::Memory`], `path` is completely ignored and no filesystem
    /// I/O is performed.
    pub fn open_with(
        path: &Path,
        format: StorageFormat,
        durability: Durability,
    ) -> Result<Self, StorageError> {
        if matches!(format, StorageFormat::Memory) {
            return Ok(Self::in_memory());
        }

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

        if records.values().any(|rec| rec.expires_at_ms.is_some()) {
            let now = now_epoch_ms();
            records.retain(|_, rec| !rec.is_expired(now));
        }

        Ok(Self::from_inner(StoreInner {
            path: Some(path.to_path_buf()),
            format,
            durability,
            auto_flush: true,
            revision: 0,
            flushed_revision: 0,
            schema_version,
            records,
        }))
    }

    /// Enables or disables automatic atomic flush after every write (`true` by default).
    /// Disable temporarily when writing many keys in a batch, then call [`Self::flush`].
    pub fn set_auto_flush(&self, enabled: bool) {
        let mut guard = self
            .shared
            .core
            .inner
            .write()
            .expect("kv store lock poisoned");
        guard.auto_flush = enabled;
    }

    /// Configures the debounce/coalescing window used by background writes
    /// ([`Self::set_deferred`] and `persisted_signal`). Defaults to `20ms`.
    pub fn set_coalesce_delay(&self, delay: Duration) {
        let mut st = self.shared.bg.state.lock().expect("kv bg lock poisoned");
        st.coalesce_delay = delay;
    }

    /// Registers a callback invoked when a coalesced background flush encounters an I/O error.
    pub fn set_background_error_handler(
        &self,
        handler: impl Fn(StorageError) + Send + Sync + 'static,
    ) {
        let mut st = self.shared.bg.state.lock().expect("kv bg lock poisoned");
        st.on_error = Some(Box::new(handler));
    }

    /// Returns the last background flush error message, if any.
    pub fn last_background_error(&self) -> Option<String> {
        self.shared
            .bg
            .state
            .lock()
            .expect("kv bg lock poisoned")
            .last_error
            .clone()
    }

    /// Returns the stored schema version (defaults to `0` for new stores).
    pub fn schema_version(&self) -> u32 {
        self.shared
            .core
            .inner
            .read()
            .expect("kv store lock poisoned")
            .schema_version
    }

    /// Runs an atomic forward migration closure whenever `self.schema_version() < target_version`.
    ///
    /// Executes `migrate_fn` against an isolated staging copy so partial mutations are rolled back
    /// automatically if `migrate_fn` returns `Err(_)`. Before committing, verifies under lock that
    /// no concurrent writes or deletions modified the store (returning [`StorageError::Conflict`]
    /// without losing the concurrent change) and persists the migrated state to disk *before*
    /// advancing the in-memory schema version, so a retry after a transient I/O error succeeds.
    pub fn migrate(
        &self,
        target_version: u32,
        migrate_fn: impl FnOnce(u32, &Self) -> Result<(), StorageError>,
    ) -> Result<bool, StorageError> {
        let (current, start_rev, staged_records) = {
            let guard = self
                .shared
                .core
                .inner
                .read()
                .expect("kv store lock poisoned");
            if guard.schema_version >= target_version {
                return Ok(false);
            }
            (guard.schema_version, guard.revision, guard.records.clone())
        };

        let staging = Self::from_inner(StoreInner {
            path: None,
            format: StorageFormat::Memory,
            durability: Durability::Fast,
            auto_flush: false,
            revision: 0,
            flushed_revision: 0,
            schema_version: current,
            records: staged_records,
        });

        migrate_fn(current, &staging)?;

        let mut final_records = staging
            .shared
            .core
            .inner
            .read()
            .expect("staging kv lock poisoned")
            .records
            .clone();
        if final_records
            .values()
            .any(|rec| rec.expires_at_ms.is_some())
        {
            let now = now_epoch_ms();
            final_records.retain(|_, rec| !rec.is_expired(now));
        }

        let _flush_guard = self
            .shared
            .core
            .flush_lock
            .lock()
            .expect("kv flush lock poisoned");
        let mut guard = self
            .shared
            .core
            .inner
            .write()
            .expect("kv store lock poisoned");
        if guard.schema_version >= target_version {
            return Ok(false);
        }
        if guard.revision != start_rev {
            return Err(StorageError::Conflict);
        }

        // Persist to disk *before* mutating in-memory schema_version/records so an I/O failure
        // leaves memory completely clean and retryable without returning false `Ok(false)`.
        if !matches!(guard.format, StorageFormat::Memory)
            && let Some(path) = guard.path.clone()
        {
            let ttl_count = final_records
                .values()
                .filter(|r| r.expires_at_ms.is_some())
                .count();
            let bytes =
                encode_records_bytes(guard.format, target_version, &final_records, ttl_count);
            write_atomic(&path, &bytes, guard.durability)?;
        }

        guard.records = final_records;
        guard.schema_version = target_version;
        guard.revision = guard.revision.wrapping_add(1);
        guard.flushed_revision = guard.revision;
        Ok(true)
    }

    /// Retrieves and decodes a typed value by key, returning `None` if absent, expired, or mismatched type.
    pub fn get<T: StorageCodec>(&self, key: &str) -> Option<T> {
        let guard = self
            .shared
            .core
            .inner
            .read()
            .expect("kv store lock poisoned");
        let rec = guard.records.get(key)?;
        if let Some(exp) = rec.expires_at_ms
            && now_epoch_ms() >= exp.get()
        {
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

    /// Stores a typed value in memory immediately and schedules a coalesced background flush
    /// without blocking the calling (UI) thread.
    ///
    /// Call [`Self::flush`] to explicitly confirm persistence before exit; dropping the last
    /// [`KvStore`] handle also flushes any pending writes automatically before shutdown.
    pub fn set_deferred<T: StorageCodec>(&self, key: impl Into<String>, value: &T) {
        let should_bg = {
            let mut guard = self
                .shared
                .core
                .inner
                .write()
                .expect("kv store lock poisoned");
            guard.records.insert(
                key.into(),
                StoredRecord {
                    value: value.to_storage(),
                    expires_at_ms: None,
                },
            );
            guard.revision = guard.revision.wrapping_add(1);
            guard.auto_flush
                && !matches!(guard.format, StorageFormat::Memory)
                && guard.path.is_some()
        };
        if should_bg {
            self.shared.bg.schedule(&self.shared.core);
        }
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
        let (was_live, should_flush) = {
            let mut guard = self
                .shared
                .core
                .inner
                .write()
                .expect("kv store lock poisoned");
            let removed = guard.records.remove(key);
            let live = removed.as_ref().is_some_and(|rec| {
                rec.expires_at_ms
                    .is_none_or(|exp| now_epoch_ms() < exp.get())
            });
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
        let guard = self
            .shared
            .core
            .inner
            .read()
            .expect("kv store lock poisoned");
        guard.records.get(key).is_some_and(|rec| {
            rec.expires_at_ms
                .is_none_or(|exp| now_epoch_ms() < exp.get())
        })
    }

    /// Returns all non-expired keys matching `prefix` in sorted order.
    pub fn keys_with_prefix(&self, prefix: &str) -> Vec<String> {
        let guard = self
            .shared
            .core
            .inner
            .read()
            .expect("kv store lock poisoned");
        let mut now_opt = None;
        let mut out = Vec::new();
        for (k, rec) in guard.records.range::<str, _>((
            std::ops::Bound::Included(prefix),
            std::ops::Bound::Unbounded,
        )) {
            if !k.starts_with(prefix) {
                break;
            }
            if let Some(exp) = rec.expires_at_ms {
                let now = *now_opt.get_or_insert_with(now_epoch_ms);
                if now >= exp.get() {
                    continue;
                }
            }
            out.push(k.clone());
        }
        out
    }

    /// Removes all entries in the store.
    pub fn clear(&self) -> Result<(), StorageError> {
        let should_flush = {
            let mut guard = self
                .shared
                .core
                .inner
                .write()
                .expect("kv store lock poisoned");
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
    /// Serialized across concurrent clones and the background flusher; if an I/O error occurs,
    /// pending revisions remain marked dirty so a subsequent [`Self::flush`] retry reliably
    /// persists them.
    pub fn flush(&self) -> Result<(), StorageError> {
        let res = self.shared.core.flush();
        if res.is_ok()
            && let Ok(mut st) = self.shared.bg.state.lock()
        {
            st.dirty = false;
            st.deadline = None;
            st.last_error = None;
        }
        res
    }

    fn set_raw(
        &self,
        key: String,
        value: StorageValue,
        expires_at_ms: Option<u64>,
    ) -> Result<(), StorageError> {
        let should_flush = {
            let mut guard = self
                .shared
                .core
                .inner
                .write()
                .expect("kv store lock poisoned");
            guard.records.insert(
                key,
                StoredRecord {
                    value,
                    expires_at_ms: StoredRecord::encode_expiry(expires_at_ms),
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

fn encode_records_bytes(
    format: StorageFormat,
    schema_version: u32,
    records: &BTreeMap<String, StoredRecord>,
    ttl_count: usize,
) -> Vec<u8> {
    let iter = records.iter().map(|(k, rec)| {
        (
            k.as_str(),
            &rec.value,
            rec.expires_at_ms.map(NonZeroU64::get),
        )
    });
    match format {
        StorageFormat::Json => {
            encode_json_kv_envelope(schema_version, records.len(), ttl_count, iter).into_bytes()
        }
        StorageFormat::Binary => {
            encode_binary_kv_envelope(schema_version, records.len(), ttl_count, iter)
        }
        StorageFormat::Memory => Vec::new(),
    }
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
            let expires_at_ms = StoredRecord::encode_expiry(
                ttl_map
                    .and_then(|m| m.get(k))
                    .and_then(StorageValue::as_i64)
                    .and_then(|v| u64::try_from(v).ok()),
            );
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
