//! Fine-grained reactive persistence bridging [`crate::KvStore`] and `iney-reactive` [`Signal`].

use std::cell::Cell;
use std::rc::Rc;

use iney_reactive::{Signal, create_effect, create_signal};

use crate::kv::{KvStore, StorageError};
use crate::value::StorageCodec;

/// Creates a reactive `Signal<T>` backed by `store[key]`.
///
/// 1. Loads the persisted value immediately on creation (falling back to `default`).
/// 2. Persists subsequent updates via [`KvStore::set_deferred`] (coalesced background queue,
///    zero blocking disk I/O or `fsync` on the UI thread; guaranteed final flush on `store.flush()`
///    or when the last [`KvStore`] handle drops).
pub fn persisted_signal<T>(store: &KvStore, key: impl Into<String>, default: T) -> Signal<T>
where
    T: StorageCodec + Clone + 'static,
{
    let key = key.into();
    let initial = store.get(&key).unwrap_or(default);
    let sig = create_signal(initial);

    let store_clone = store.clone();
    let initialized = Rc::new(Cell::new(false));
    create_effect(move || {
        let val = sig.get();
        if initialized.get() {
            store_clone.set_deferred(&key, &val);
        } else {
            initialized.set(true);
        }
    });

    sig
}

/// Like [`persisted_signal`], also invoking `on_error` whenever background persistence fails.
///
/// Errors reported from the coalesced background flush thread are bridged safely onto the UI
/// thread via `iney_reactive::SignalSender`.
pub fn persisted_signal_with_error<T>(
    store: &KvStore,
    key: impl Into<String>,
    default: T,
    on_error: impl Fn(StorageError) + 'static,
) -> Signal<T>
where
    T: StorageCodec + Clone + 'static,
{
    use std::sync::{Arc, Mutex};

    let errors: Arc<Mutex<Vec<StorageError>>> = Arc::new(Mutex::new(Vec::new()));
    let err_seq = create_signal(0_u64);
    let err_tx = err_seq.sender();
    let errors_push = Arc::clone(&errors);
    store.set_background_error_handler(move |err| {
        if let Ok(mut q) = errors_push.lock() {
            q.push(err);
        }
        err_tx.update(|n| *n = n.wrapping_add(1));
    });
    create_effect(move || {
        let _ = err_seq.get();
        let drained: Vec<StorageError> = errors
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default();
        for err in drained {
            on_error(err);
        }
    });
    persisted_signal(store, key, default)
}
