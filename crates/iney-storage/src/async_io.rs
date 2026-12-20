//! Non-blocking background disk I/O wrappers powered by `iney_runtime::spawn_blocking`.
//!
//! Keeps the UI thread strictly non-blocking during file opens, JSON/binary decoding,
//! `fsync` flushes, and LRU cache reads/writes.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use iney_runtime::spawn_blocking;

use crate::atomic::{Durability, read_opt, write_atomic};
use crate::cache::DiskCache;
use crate::kv::{KvStore, StorageError, StorageFormat};
use crate::value::StorageCodec;

fn cancelled_io() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "async storage task cancelled")
}

/// Crash-safe atomic file write executed on the background blocking pool.
pub async fn write_atomic_async(
    path: impl Into<PathBuf>,
    bytes: Vec<u8>,
    durability: Durability,
) -> io::Result<()> {
    let path = path.into();
    spawn_blocking(move || write_atomic(&path, &bytes, durability))
        .await
        .map_err(|_| cancelled_io())?
}

/// Non-blocking file read returning `Ok(None)` when the file does not exist.
pub async fn read_opt_async(path: impl Into<PathBuf>) -> io::Result<Option<Vec<u8>>> {
    let path = path.into();
    spawn_blocking(move || read_opt(&path))
        .await
        .map_err(|_| cancelled_io())?
}

impl KvStore {
    /// Opens a JSON key-value store on a background blocking thread.
    pub async fn open_json_async(path: impl Into<PathBuf>) -> Result<Self, StorageError> {
        let path = path.into();
        spawn_blocking(move || Self::open_json(&path))
            .await
            .map_err(|_| StorageError::Io(cancelled_io()))?
    }

    /// Opens a CRC32-verified binary key-value store on a background blocking thread.
    pub async fn open_binary_async(path: impl Into<PathBuf>) -> Result<Self, StorageError> {
        let path = path.into();
        spawn_blocking(move || Self::open_binary(&path))
            .await
            .map_err(|_| StorageError::Io(cancelled_io()))?
    }

    /// Opens a key-value store with explicit format and durability on a background thread.
    pub async fn open_with_async(
        path: impl Into<PathBuf>,
        format: StorageFormat,
        durability: Durability,
    ) -> Result<Self, StorageError> {
        let path = path.into();
        spawn_blocking(move || Self::open_with(&path, format, durability))
            .await
            .map_err(|_| StorageError::Io(cancelled_io()))?
    }

    /// Encodes `value` and writes/flushes it on a background blocking thread.
    pub async fn set_async<T: StorageCodec>(
        &self,
        key: impl Into<String>,
        value: &T,
    ) -> Result<(), StorageError> {
        let store = self.clone();
        let key = key.into();
        let encoded = value.to_storage();
        spawn_blocking(move || store.set_value(key, encoded))
            .await
            .map_err(|_| StorageError::Io(cancelled_io()))?
    }

    /// Removes `key` and flushes (if `auto_flush` is enabled) on a background blocking thread.
    pub async fn remove_async(&self, key: impl Into<String>) -> Result<bool, StorageError> {
        let store = self.clone();
        let key = key.into();
        spawn_blocking(move || store.remove(&key))
            .await
            .map_err(|_| StorageError::Io(cancelled_io()))?
    }

    /// Atomically flushes pending changes to disk on a background blocking thread.
    pub async fn flush_async(&self) -> Result<(), StorageError> {
        let store = self.clone();
        spawn_blocking(move || store.flush())
            .await
            .map_err(|_| StorageError::Io(cancelled_io()))?
    }
}

impl DiskCache {
    /// Opens and indexes a bounded LRU disk cache on a background blocking thread.
    pub async fn open_async(dir: impl Into<PathBuf>, max_bytes: u64) -> Result<Self, StorageError> {
        let dir = dir.into();
        spawn_blocking(move || Self::open(&dir, max_bytes))
            .await
            .map_err(|_| StorageError::Io(cancelled_io()))?
    }

    /// Reads a cached blob on a background blocking thread.
    pub async fn get_async(&self, key: impl Into<String>) -> Result<Option<Vec<u8>>, StorageError> {
        let cache = self.clone();
        let key = key.into();
        spawn_blocking(move || cache.get(&key))
            .await
            .map_err(|_| StorageError::Io(cancelled_io()))?
    }

    /// Writes a cached blob and runs LRU eviction on a background blocking thread.
    pub async fn put_async(
        &self,
        key: impl Into<String>,
        payload: Vec<u8>,
        ttl: Option<Duration>,
    ) -> Result<(), StorageError> {
        let cache = self.clone();
        let key = key.into();
        spawn_blocking(move || cache.put(&key, &payload, ttl))
            .await
            .map_err(|_| StorageError::Io(cancelled_io()))?
    }

    /// Removes a cached entry on a background blocking thread.
    pub async fn remove_async(&self, key: impl Into<String>) -> Result<bool, StorageError> {
        let cache = self.clone();
        let key = key.into();
        spawn_blocking(move || cache.remove(&key))
            .await
            .map_err(|_| StorageError::Io(cancelled_io()))?
    }

    /// Clears all cached files from disk on a background blocking thread.
    pub async fn clear_async(&self) -> Result<(), StorageError> {
        let cache = self.clone();
        spawn_blocking(move || cache.clear())
            .await
            .map_err(|_| StorageError::Io(cancelled_io()))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iney_runtime::{LocalExecutor, Reactor};
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn async_atomic_kv_and_disk_cache_roundtrip() {
        let dir = std::env::temp_dir().join(format!("iney-storage-async-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let mut reactor = Reactor::new().expect("reactor");
        let mut exec = LocalExecutor::new(Some(reactor.waker()));
        let done = Rc::new(RefCell::new(
            None::<(String, Option<Vec<u8>>, Option<Vec<u8>>)>,
        ));
        let done_cap = Rc::clone(&done);
        let dir_cap = dir.clone();

        let _handle = exec.spawn(async move {
            let raw_path = dir_cap.join("raw.txt");
            write_atomic_async(&raw_path, b"async-ok".to_vec(), Durability::Fast)
                .await
                .expect("write_atomic_async");
            let raw = read_opt_async(&raw_path).await.expect("read_opt_async");

            let kv = KvStore::open_json_async(dir_cap.join("settings.json"))
                .await
                .expect("open_json_async");
            kv.set_async("theme", &String::from("dark"))
                .await
                .expect("set_async");
            kv.flush_async().await.expect("flush_async");

            let reopened = KvStore::open_json_async(dir_cap.join("settings.json"))
                .await
                .expect("reopen");
            let theme: String = reopened.get("theme").expect("theme");

            let cache = DiskCache::open_async(dir_cap.join("cache"), 64 * 1024)
                .await
                .expect("open_async");
            cache
                .put_async("avatar:1", b"png-bytes".to_vec(), None)
                .await
                .expect("put_async");
            let blob = cache.get_async("avatar:1").await.expect("get_async");

            *done_cap.borrow_mut() = Some((theme, raw, blob));
        });

        let mut events = Vec::new();
        let start = std::time::Instant::now();
        while done.borrow().is_none() && start.elapsed() < Duration::from_secs(2) {
            let _ = exec.tick();
            if done.borrow().is_some() {
                break;
            }
            let _ = reactor.poll(&mut events, Some(Duration::from_millis(50)));
        }

        let (theme, raw, blob) = done.borrow_mut().take().expect("async storage finished");
        assert_eq!(theme, "dark");
        assert_eq!(raw.as_deref(), Some(b"async-ok".as_slice()));
        assert_eq!(blob.as_deref(), Some(b"png-bytes".as_slice()));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
