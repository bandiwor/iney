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

#[test]
fn storage_safety_regressions_s1_through_s5() {
    // S1: Failed write keeps dirty revision so retry flush succeeds.
    let tmp = TempDir::new("s1_retry");
    let data_path = tmp.path.join("data.json");
    let store = KvStore::open_json(&data_path).expect("open");
    fs::create_dir(&data_path).expect("block rename with dir");
    assert!(store.set("count", &17_i32).is_err());
    fs::remove_dir(&data_path).expect("unblock");
    store.flush().expect("retry flush");
    assert_eq!(
        KvStore::open_json(&data_path)
            .expect("reopen")
            .get::<i32>("count"),
        Some(17)
    );

    // S2: Failed migration rolls back atomically (no partial writes or version bump).
    let tmp_m = TempDir::new("s2_migrate");
    let m_path = tmp_m.path.join("m.json");
    let m_store = KvStore::open_json(&m_path).expect("open m");
    m_store.set("count", &1_i32).expect("set 1");
    let mig_res = m_store.migrate(1, |_, s| {
        s.set("count", &2_i32)?;
        Err(std::io::Error::other("rollback").into())
    });
    assert!(mig_res.is_err());
    m_store.set("other", &3_i32).expect("set other");
    let reopened = KvStore::open_json(&m_path).expect("reopen m");
    assert_eq!(reopened.schema_version(), 0);
    assert_eq!(reopened.get::<i32>("count"), Some(1));
    assert_eq!(reopened.get::<i32>("other"), Some(3));

    // S3: Reserved prefix strings roundtrip losslessly in JSON alongside legacy `$iney_hex:` bytes.
    for literal in [
        "$iney_hex:4142",
        "$iney_esc:$iney_hex:4142",
        "$iney_esc:plain",
    ] {
        let v = StorageValue::Str(literal.to_owned());
        assert_eq!(decode_json(&encode_json(&v)).expect("roundtrip"), v);
    }
    assert_eq!(
        decode_json("\"$iney_hex:4142\"").expect("legacy bytes"),
        StorageValue::Bytes(vec![0x41, 0x42])
    );

    // S4: remove() returns false for missing or already-expired keys, true once for live keys.
    let mem = KvStore::in_memory();
    assert!(!mem.remove("missing").expect("remove missing"));
    mem.set("live", &1_i32).expect("set live");
    assert!(mem.remove("live").expect("remove live"));
    assert!(!mem.remove("live").expect("remove twice"));
    mem.set_with_ttl("exp", &1_i32, Duration::from_millis(15))
        .expect("set ttl");
    thread::sleep(Duration::from_millis(30));
    assert!(!mem.remove("exp").expect("remove expired"));

    // S5: DiskCache never deletes foreign files during open, eviction, or clear.
    let tmp_c = TempDir::new("s5_cache");
    let foreign_short = tmp_c.path.join("notes.bin");
    let foreign_hex_fake = tmp_c.path.join("0123456789abcdef0123456789abcdef.bin");
    fs::write(&foreign_short, b"hello").expect("write short");
    fs::write(&foreign_hex_fake, b"NOT_INYC_PAYLOAD_OVER_12_BYTES").expect("write fake");
    let cache = DiskCache::open(&tmp_c.path, 1024).expect("open cache");
    assert!(foreign_short.is_file());
    assert!(foreign_hex_fake.is_file());
    cache.put("a", &[1_u8; 600], None).expect("put a");
    cache.put("b", &[2_u8; 600], None).expect("put b");
    cache.clear().expect("clear");
    assert_eq!(fs::read(&foreign_short).expect("read short"), b"hello");
    assert_eq!(
        fs::read(&foreign_hex_fake).expect("read fake"),
        b"NOT_INYC_PAYLOAD_OVER_12_BYTES"
    );
}
