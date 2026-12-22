//! High-performance SQLite connection configuration (WAL, mmap, page cache, busy timeout).

use std::time::Duration;

/// SQLite journaling strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JournalMode {
    /// Write-Ahead Logging: allows concurrent lock-free reads alongside writes (recommended).
    #[default]
    Wal,
    /// Classic rollback journal deleted after every transaction.
    Delete,
    /// In-memory journal (fast for ephemeral caches; not crash-safe).
    Memory,
}

impl JournalMode {
    pub(crate) const fn as_pragma(self) -> &'static str {
        match self {
            Self::Wal => "WAL",
            Self::Delete => "DELETE",
            Self::Memory => "MEMORY",
        }
    }
}

/// SQLite fsync durability mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SynchronousMode {
    /// Fast and crash-safe under WAL (recommended desktop default).
    #[default]
    Normal,
    /// Maximum durability (`fsync` on every transaction commit).
    Full,
    /// No OS sync (only for disposable caches or temporary datasets).
    Off,
}

impl SynchronousMode {
    pub(crate) const fn as_pragma(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Full => "FULL",
            Self::Off => "OFF",
        }
    }
}

/// Tuning parameters applied to every opened SQLite connection in a [`crate::Database`] pool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbConfig {
    /// Journaling mode (default: [`JournalMode::Wal`]).
    pub journal_mode: JournalMode,
    /// Durability level (default: [`SynchronousMode::Normal`]).
    pub synchronous: SynchronousMode,
    /// Timeout before returning `SQLITE_BUSY` on write contention (default: `5s`).
    pub busy_timeout: Duration,
    /// Number of concurrent read-only pooled connections for file-backed WAL databases (default: `4`).
    pub max_readers: usize,
    /// Page cache budget in KiB per connection (default: `16_384` = 16 MiB).
    pub cache_size_kb: u32,
    /// Memory-mapped I/O window in bytes (default: `64 MiB`; `0` disables mmap).
    pub mmap_size_bytes: u64,
    /// Enforce `FOREIGN KEY` constraints on every connection (default: `true`).
    pub foreign_keys: bool,
    /// Keep temporary B-trees and sort buffers in RAM (`PRAGMA temp_store = MEMORY`, default: `true`).
    pub temp_store_memory: bool,
}

impl Default for DbConfig {
    fn default() -> Self {
        Self {
            journal_mode: JournalMode::Wal,
            synchronous: SynchronousMode::Normal,
            busy_timeout: Duration::from_secs(5),
            max_readers: 4,
            cache_size_kb: 16 * 1024,
            mmap_size_bytes: 64 * 1024 * 1024,
            foreign_keys: true,
            temp_store_memory: true,
        }
    }
}

impl DbConfig {
    /// Creates a new configuration initialized with desktop-optimized WAL defaults.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub const fn journal_mode(mut self, mode: JournalMode) -> Self {
        self.journal_mode = mode;
        self
    }

    #[must_use]
    pub const fn synchronous(mut self, mode: SynchronousMode) -> Self {
        self.synchronous = mode;
        self
    }

    #[must_use]
    pub const fn busy_timeout(mut self, timeout: Duration) -> Self {
        self.busy_timeout = timeout;
        self
    }

    #[must_use]
    pub const fn max_readers(mut self, count: usize) -> Self {
        self.max_readers = count;
        self
    }

    #[must_use]
    pub const fn cache_size_kb(mut self, kb: u32) -> Self {
        self.cache_size_kb = kb;
        self
    }

    #[must_use]
    pub const fn mmap_size_bytes(mut self, bytes: u64) -> Self {
        self.mmap_size_bytes = bytes;
        self
    }

    #[must_use]
    pub const fn foreign_keys(mut self, enabled: bool) -> Self {
        self.foreign_keys = enabled;
        self
    }
}
