//! `iney-storage` — zero-external-dependency local storage, crash-safe atomic KV store,
//! bounded LRU disk cache, and reactive persisted signals for `iney` applications.
//!
//! # Features
//! - **Cross-platform directories** ([`AppDirs`]): Linux XDG, macOS, Windows, Android, portable root.
//! - **Crash-safe atomic persistence** ([`write_atomic`], [`Durability`]): write → `fsync` → atomic rename.
//! - **Zero-dep codecs** ([`StorageValue`], [`StorageCodec`]): human-readable pretty JSON AND
//!   compact CRC32-verified binary (`INYS` v1).
//! - **Persistent KV store** ([`KvStore`], [`NamespaceView`]): typed `get`/`set`, per-key TTL,
//!   namespace scoping, batch writes, and forward schema migrations.
//! - **Bounded LRU disk blob cache** ([`DiskCache`]): FNV-1a 128-bit safe filenames, TTL, and
//!   automatic byte-budget eviction for thumbnails, avatars, and HTTP responses.
//! - **Reactive persistence** (`feature = "reactive"`, enabled by default): [`persisted_signal`]
//!   keeps an `iney-reactive` `Signal<T>` synced with disk automatically.

#[cfg(feature = "async")]
pub mod async_io;
pub mod atomic;
pub mod cache;
pub mod dirs;
pub mod kv;
#[cfg(feature = "reactive")]
pub mod reactive;
#[cfg(test)]
mod tests;
pub mod value;

#[cfg(feature = "async")]
pub use async_io::{read_opt_async, write_atomic_async};
pub use atomic::{Durability, read_opt, read_opt_bounded, write_atomic};
pub use cache::{DiskCache, fnv1a_128_hex};
pub use dirs::AppDirs;
pub use kv::{KvStore, NamespaceView, StorageError, StorageFormat};
#[cfg(feature = "reactive")]
pub use reactive::{persisted_signal, persisted_signal_with_error};
pub use value::{
    CodecError, StorageCodec, StorageValue, crc32, decode_binary, decode_json, encode_binary,
    encode_json,
};
