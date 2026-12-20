//! Unit and integration tests for `iney-storage`.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use crate::{
    AppDirs, DiskCache, Durability, KvStore, StorageValue, decode_binary, decode_json,
    encode_binary, encode_json, write_atomic,
};

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let id = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("iney-storage-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("mkdir temp");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn app_dirs_resolves_standard_and_portable_roots() {
    let tmp = TempDir::new("dirs");
    let dirs = AppDirs::in_root(&tmp.path);
    dirs.ensure_all().expect("ensure all dirs");
    assert!(dirs.config_dir.is_dir());
    assert!(dirs.data_dir.is_dir());
    assert!(dirs.cache_dir.is_dir());
    assert!(dirs.state_dir.is_dir());

    let app_dirs = AppDirs::for_app("dev.iney.chat");
    assert_eq!(app_dirs.app_id, "dev.iney.chat");
    assert!(
        app_dirs
            .config_file("settings.json")
            .ends_with("settings.json")
    );
}

#[test]
fn json_and_crc32_binary_codecs_roundtrip_and_detect_corruption() {
    let mut nested = BTreeMap::new();
    nested.insert(String::from("flag"), StorageValue::Bool(true));
    nested.insert(String::from("int"), StorageValue::Int(-42));
    nested.insert(String::from("float"), StorageValue::Float(3.5));
    nested.insert(
        String::from("text"),
        StorageValue::Str(String::from("Привет, мир!\n🚀 \"quotes\"")),
    );
    nested.insert(
        String::from("blob"),
        StorageValue::Bytes(vec![0xDE, 0xAD, 0xBE, 0xEF]),
    );
    nested.insert(
        String::from("list"),
        StorageValue::List(vec![StorageValue::Int(1), StorageValue::Null]),
    );
    let root = StorageValue::Map(nested);

    // JSON roundtrip (including UTF-8 emoji, quotes, and tagged Bytes).
    let json = encode_json(&root);
    let decoded_json = decode_json(&json).expect("decode json");
    assert_eq!(decoded_json, root);

    // Binary INYS v1 roundtrip + CRC32 tamper detection!
    let mut bin = encode_binary(&root);
    let decoded_bin = decode_binary(&bin).expect("decode binary");
    assert_eq!(decoded_bin, root);

    // Flip 1 bit in payload and verify CRC32 catches corruption!
    let last = bin.len() - 1;
    bin[last] ^= 0x01;
    assert!(decode_binary(&bin).is_err());
}

#[test]
fn kv_store_supports_json_binary_persistence_namespaces_ttl_and_migrations() {
    let tmp = TempDir::new("kv");
    let json_path = tmp.path.join("settings.json");

    {
        let store = KvStore::open_json(&json_path).expect("open json kv");
        let ui = store.namespace("ui");
        ui.set("theme", &String::from("dark")).expect("set theme");
        ui.set("volume", &72_i32).expect("set volume");
        store
            .set_with_ttl(
                "ephemeral",
                &String::from("temp"),
                Duration::from_millis(25),
            )
            .expect("set ttl");
        assert_eq!(store.get::<String>("ephemeral").as_deref(), Some("temp"));

        // Run v0 -> v1 migration.
        let migrated = store
            .migrate(1, |from, s| {
                assert_eq!(from, 0);
                s.set("migrated_from", &i32::try_from(from).unwrap_or(0))
            })
            .expect("migrate v1");
        assert!(migrated);
        // Second call at v1 is a no-op!
        assert!(!store.migrate(1, |_, _| Ok(())).expect("noop migrate"));
    }

    // Wait for ephemeral key to expire, then reopen from disk!
    thread::sleep(Duration::from_millis(40));
    {
        let reopened = KvStore::open_json(&json_path).expect("reopen json kv");
        assert_eq!(reopened.schema_version(), 1);
        assert_eq!(
            reopened.namespace("ui").get::<String>("theme").as_deref(),
            Some("dark")
        );
        assert_eq!(reopened.namespace("ui").get::<i32>("volume"), Some(72));
        assert_eq!(reopened.get::<String>("ephemeral"), None);
        assert_eq!(reopened.keys_with_prefix("ui.").len(), 2);
    }

    // Binary KV persistence + atomic overwrite test.
    let bin_path = tmp.path.join("session.inys");
    {
        let bin_store = KvStore::open_binary(&bin_path).expect("open bin");
        bin_store.set_auto_flush(false);
        bin_store
            .set("token", &vec![1_u8, 2, 3, 4])
            .expect("set token");
        bin_store.set("user_id", &99_001_u64).expect("set uid");
        bin_store.flush().expect("flush bin");
    }
    let bin_reopened = KvStore::open_binary(&bin_path).expect("reopen bin");
    assert_eq!(bin_reopened.get::<Vec<u8>>("token"), Some(vec![1, 2, 3, 4]));
    assert_eq!(bin_reopened.get::<u64>("user_id"), Some(99_001));

    // Atomic write helper directly.
    let raw_file = tmp.path.join("nested/dir/raw.dat");
    write_atomic(&raw_file, b"hello-atomic", Durability::Strict).expect("write atomic");
    assert_eq!(fs::read(&raw_file).expect("read"), b"hello-atomic");
}

#[test]
fn disk_cache_enforces_lru_byte_budget_and_ttl() {
    let tmp = TempDir::new("cache");
    // Budget of 1024 bytes (minimum floor). Each entry has 12-byte header + 400-byte body = 412 bytes.
    // So max 2 entries (824 bytes) fit simultaneously; inserting a 3rd evicts the LRU one!
    let cache = DiskCache::open(&tmp.path, 1024).expect("open cache");

    let blob_a = vec![b'A'; 400];
    let blob_b = vec![b'B'; 400];
    let blob_c = vec![b'C'; 400];

    cache
        .put("https://cdn.example/a.webp", &blob_a, None)
        .expect("put a");
    cache
        .put("https://cdn.example/b.webp", &blob_b, None)
        .expect("put b");

    // Touch `a` so `b` becomes least-recently-used!
    assert_eq!(
        cache.get("https://cdn.example/a.webp").expect("get a"),
        Some(blob_a.clone())
    );

    // Put `c`: budget exceeded -> `b` must be evicted while `a` and `c` survive!
    cache
        .put("https://cdn.example/c.webp", &blob_c, None)
        .expect("put c");
    assert!(cache.total_bytes() <= 1024);
    assert_eq!(cache.entry_count(), 2);
    assert_eq!(
        cache.get("https://cdn.example/b.webp").expect("get b"),
        None
    );
    assert_eq!(
        cache
            .get("https://cdn.example/a.webp")
            .expect("get a again"),
        Some(blob_a)
    );
    assert_eq!(
        cache.get("https://cdn.example/c.webp").expect("get c"),
        Some(blob_c)
    );

    // TTL expiration on disk cache.
    cache
        .put("short_lived", b"bye", Some(Duration::from_millis(20)))
        .expect("put ttl");
    thread::sleep(Duration::from_millis(35));
    assert_eq!(cache.get("short_lived").expect("expired"), None);
}

#[cfg(feature = "reactive")]
#[test]
fn persisted_signal_auto_loads_and_saves_reactively() {
    use crate::persisted_signal;
    use iney_reactive::reset_runtime;

    let tmp = TempDir::new("reactive");
    let path = tmp.path.join("prefs.json");

    reset_runtime();
    {
        let store = KvStore::open_json(&path).expect("open");
        let lang = persisted_signal(&store, "locale", String::from("en-US"));
        assert_eq!(lang.get_untracked(), "en-US");
        lang.set(String::from("ru-RU"));
    }

    // Reopen fresh runtime & store: persisted signal boots directly into `"ru-RU"`!
    reset_runtime();
    {
        let store = KvStore::open_json(&path).expect("reopen");
        let lang = persisted_signal(&store, "locale", String::from("en-US"));
        assert_eq!(lang.get_untracked(), "ru-RU");
    }
}
