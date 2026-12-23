//! Bounded LRU disk blob cache with safe hashed filenames, TTL, and automatic byte-budget eviction.
//!
//! Ideal for caching avatars, video thumbnails, media chunks, and HTTP responses without blowing up disk space.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::ops::Bound;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::atomic::{Durability, read_opt_bounded, write_atomic};
use crate::kv::{StorageError, now_epoch_ms};

const CACHE_MAGIC: &[u8; 4] = b"INYC";
const HEADER_LEN: usize = 12; // 4 magic + 8 expires_at_ms (0 = no expiry)

#[derive(Debug, Clone)]
struct CacheMeta {
    file_name: String,
    size_bytes: u64,
    last_access_seq: u64,
    expires_at_ms: u64,
}

#[derive(Debug)]
struct CacheInner {
    dir: PathBuf,
    max_bytes: u64,
    total_bytes: u64,
    access_seq: u64,
    entries: HashMap<String, CacheMeta>,
    /// Monotonic `last_access_seq -> hash_key` index enabling O(k log N) LRU eviction.
    lru_order: BTreeMap<u64, String>,
}

/// Thread-safe, bounded-size LRU disk cache for binary blobs.
#[derive(Debug, Clone)]
pub struct DiskCache {
    inner: Arc<Mutex<CacheInner>>,
}

impl DiskCache {
    /// Opens or initializes a disk cache in `dir` capped at `max_bytes`.
    pub fn open(dir: impl AsRef<Path>, max_bytes: u64) -> Result<Self, StorageError> {
        let dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir)?;

        let mut entries = HashMap::new();
        let mut lru_order = BTreeMap::new();
        let mut total_bytes = 0_u64;
        let mut access_seq = 0_u64;
        let now = now_epoch_ms();

        // Re-index existing verified INYC cache files on startup and prune expired entries.
        // Never touch or delete foreign/unrelated files residing in the same directory.
        for item in fs::read_dir(&dir)? {
            let item = item?;
            let path = item.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(stem) = owned_cache_stem(name) else {
                continue;
            };
            let Ok(meta) = item.metadata() else {
                continue;
            };
            let len = meta.len();
            if len < HEADER_LEN as u64 {
                continue;
            }
            let Some(expires_at_ms) = read_expiry_header(&path) else {
                continue;
            };
            if expires_at_ms != 0 && now >= expires_at_ms {
                let _ = fs::remove_file(&path);
                continue;
            }
            access_seq += 1;
            total_bytes = total_bytes.saturating_add(len);
            let stem_owned = stem.to_owned();
            lru_order.insert(access_seq, stem_owned.clone());
            entries.insert(
                stem_owned,
                CacheMeta {
                    file_name: name.to_owned(),
                    size_bytes: len,
                    last_access_seq: access_seq,
                    expires_at_ms,
                },
            );
        }

        let cache = Self {
            inner: Arc::new(Mutex::new(CacheInner {
                dir,
                max_bytes: max_bytes.max(1024),
                total_bytes,
                access_seq,
                entries,
                lru_order,
            })),
        };
        cache.evict_to_budget()?;
        Ok(cache)
    }

    /// Reads a cached blob by arbitrary string `key`, updating its LRU recency.
    /// Returns `Ok(None)` on cache miss or TTL expiration.
    pub fn get(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        let hash_key = fnv1a_128_hex(key);
        let mut now_opt = None;
        let path_and_limit = {
            let mut guard = self.inner.lock().expect("disk cache lock poisoned");
            let meta_info = guard.entries.get(&hash_key).map(|m| {
                (
                    m.expires_at_ms,
                    m.last_access_seq,
                    m.size_bytes,
                    m.file_name.clone(),
                )
            });
            if let Some((expires_at_ms, old_seq, size_bytes, file_name)) = meta_info {
                if expires_at_ms != 0 {
                    let now = *now_opt.get_or_insert_with(now_epoch_ms);
                    if now >= expires_at_ms {
                        let path = guard.dir.join(&file_name);
                        if remove_file_if_exists(&path).is_ok() {
                            guard.entries.remove(&hash_key);
                            guard.lru_order.remove(&old_seq);
                            guard.total_bytes = guard.total_bytes.saturating_sub(size_bytes);
                        }
                        return Ok(None);
                    }
                }
                guard.access_seq += 1;
                let seq = guard.access_seq;
                if let Some(m) = guard.entries.get_mut(&hash_key) {
                    m.last_access_seq = seq;
                }
                guard.lru_order.remove(&old_seq);
                guard.lru_order.insert(seq, hash_key.clone());
                Some((guard.dir.join(&file_name), guard.max_bytes))
            } else {
                None
            }
        };

        let Some((path, max_bytes)) = path_and_limit else {
            return Ok(None);
        };
        let Some(mut raw) = read_opt_bounded(&path, max_bytes)? else {
            let mut guard = self.inner.lock().expect("disk cache lock poisoned");
            if let Some(m) = guard.entries.remove(&hash_key) {
                guard.lru_order.remove(&m.last_access_seq);
                guard.total_bytes = guard.total_bytes.saturating_sub(m.size_bytes);
            }
            return Ok(None);
        };
        if raw.len() < HEADER_LEN || &raw[0..4] != CACHE_MAGIC {
            return Ok(None);
        }
        let exp = u64::from_le_bytes([
            raw[4], raw[5], raw[6], raw[7], raw[8], raw[9], raw[10], raw[11],
        ]);
        if exp != 0 {
            let now = *now_opt.get_or_insert_with(now_epoch_ms);
            if now >= exp {
                let _ = self.remove(key);
                return Ok(None);
            }
        }
        let payload_len = raw.len() - HEADER_LEN;
        raw.copy_within(HEADER_LEN.., 0);
        raw.truncate(payload_len);
        Ok(Some(raw))
    }

    /// Inserts or replaces a blob under `key` with optional `ttl`, evicting LRU entries if over budget.
    pub fn put(
        &self,
        key: &str,
        payload: &[u8],
        ttl: Option<Duration>,
    ) -> Result<(), StorageError> {
        let hash_key = fnv1a_128_hex(key);
        let file_name = format!("{hash_key}.bin");
        let expires_at_ms = ttl.map_or(0, |d| now_epoch_ms().saturating_add(d.as_millis() as u64));

        let mut framed = Vec::with_capacity(HEADER_LEN + payload.len());
        framed.extend_from_slice(CACHE_MAGIC);
        framed.extend_from_slice(&expires_at_ms.to_le_bytes());
        framed.extend_from_slice(payload);
        let written_len = framed.len() as u64;

        let path = {
            let guard = self.inner.lock().expect("disk cache lock poisoned");
            guard.dir.join(&file_name)
        };
        write_atomic(&path, &framed, Durability::Fast)?;

        {
            let mut guard = self.inner.lock().expect("disk cache lock poisoned");
            if let Some(old) = guard.entries.remove(&hash_key) {
                guard.lru_order.remove(&old.last_access_seq);
                guard.total_bytes = guard.total_bytes.saturating_sub(old.size_bytes);
            }
            guard.access_seq += 1;
            let seq = guard.access_seq;
            guard.total_bytes = guard.total_bytes.saturating_add(written_len);
            guard.lru_order.insert(seq, hash_key.clone());
            guard.entries.insert(
                hash_key,
                CacheMeta {
                    file_name,
                    size_bytes: written_len,
                    last_access_seq: seq,
                    expires_at_ms,
                },
            );
        }

        self.evict_to_budget()
    }

    /// Removes a specific cached entry from disk and the in-memory index.
    ///
    /// If removing the backing file fails (for any reason other than `NotFound`), the index and
    /// byte counter remain consistent with disk and the I/O error is returned.
    pub fn remove(&self, key: &str) -> Result<bool, StorageError> {
        let hash_key = fnv1a_128_hex(key);
        let mut guard = self.inner.lock().expect("disk cache lock poisoned");
        let Some(meta) = guard.entries.get(&hash_key).cloned() else {
            return Ok(false);
        };
        let path = guard.dir.join(&meta.file_name);
        remove_file_if_exists(&path)?;
        if let Some(removed) = guard.entries.remove(&hash_key) {
            guard.lru_order.remove(&removed.last_access_seq);
            guard.total_bytes = guard.total_bytes.saturating_sub(removed.size_bytes);
        }
        Ok(true)
    }

    /// Evicts least-recently-used entries until `total_bytes <= max_bytes`.
    ///
    /// Entries whose files fail to unlink stay accounted for in the index and byte counter,
    /// and the first I/O error is returned after attempting remaining evictions.
    pub fn evict_to_budget(&self) -> Result<(), StorageError> {
        let mut guard = self.inner.lock().expect("disk cache lock poisoned");
        if guard.total_bytes <= guard.max_bytes {
            return Ok(());
        }
        let dir = guard.dir.clone();
        let mut first_err: Option<std::io::Error> = None;
        let mut cursor_seq = 0_u64;

        while guard.total_bytes > guard.max_bytes {
            let Some((seq, key)) = guard
                .lru_order
                .range((Bound::Excluded(cursor_seq), Bound::Unbounded))
                .next()
                .map(|(&s, k)| (s, k.clone()))
            else {
                break;
            };
            cursor_seq = seq;

            let Some((sz, fname)) = guard
                .entries
                .get(&key)
                .map(|m| (m.size_bytes, m.file_name.clone()))
            else {
                guard.lru_order.remove(&seq);
                continue;
            };

            match remove_file_if_exists(&dir.join(&fname)) {
                Ok(()) => {
                    guard.entries.remove(&key);
                    guard.lru_order.remove(&seq);
                    guard.total_bytes = guard.total_bytes.saturating_sub(sz);
                }
                Err(err) => {
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
        }
        if let Some(err) = first_err {
            return Err(err.into());
        }
        Ok(())
    }

    /// Clears all cached files from disk.
    ///
    /// Any file that fails to delete remains tracked in the index and `total_bytes`, and the
    /// first I/O error is returned.
    pub fn clear(&self) -> Result<(), StorageError> {
        let mut guard = self.inner.lock().expect("disk cache lock poisoned");
        let dir = guard.dir.clone();
        let snapshot: Vec<(String, u64, String)> = guard
            .entries
            .iter()
            .map(|(k, m)| (k.clone(), m.size_bytes, m.file_name.clone()))
            .collect();
        let mut first_err: Option<std::io::Error> = None;
        for (key, sz, fname) in snapshot {
            match remove_file_if_exists(&dir.join(&fname)) {
                Ok(()) => {
                    if let Some(removed) = guard.entries.remove(&key) {
                        guard.lru_order.remove(&removed.last_access_seq);
                    }
                    guard.total_bytes = guard.total_bytes.saturating_sub(sz);
                }
                Err(err) => {
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
        }
        if let Some(err) = first_err {
            return Err(err.into());
        }
        Ok(())
    }

    pub fn total_bytes(&self) -> u64 {
        self.inner
            .lock()
            .expect("disk cache lock poisoned")
            .total_bytes
    }

    pub fn entry_count(&self) -> usize {
        self.inner
            .lock()
            .expect("disk cache lock poisoned")
            .entries
            .len()
    }
}

fn remove_file_if_exists(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn owned_cache_stem(name: &str) -> Option<&str> {
    let stem = name.strip_suffix(".bin")?;
    if stem.len() == 32 && stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        Some(stem)
    } else {
        None
    }
}

fn read_expiry_header(path: &Path) -> Option<u64> {
    use std::io::Read as _;
    let mut f = fs::File::open(path).ok()?;
    let mut buf = [0_u8; HEADER_LEN];
    f.read_exact(&mut buf).ok()?;
    if &buf[0..4] != CACHE_MAGIC {
        return None;
    }
    Some(u64::from_le_bytes([
        buf[4], buf[5], buf[6], buf[7], buf[8], buf[9], buf[10], buf[11],
    ]))
}

/// Deterministic 128-bit FNV-1a hash encoded as 32 lowercase hex characters (safe filename).
pub fn fnv1a_128_hex(input: &str) -> String {
    const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut h = OFFSET;
    for &b in input.as_bytes() {
        h ^= u128::from(b);
        h = h.wrapping_mul(PRIME);
    }
    let bytes = h.to_be_bytes();
    let mut out = String::with_capacity(32);
    for b in bytes {
        out.push(HEX[usize::from(b >> 4)] as char);
        out.push(HEX[usize::from(b & 0x0F)] as char);
    }
    out
}
