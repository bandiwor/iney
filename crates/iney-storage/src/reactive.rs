//! Fine-grained reactive persistence bridging [`crate::KvStore`] and `iney-reactive` [`Signal`].

use std::cell::Cell;
use std::rc::Rc;

use iney_reactive::{Signal, create_effect, create_signal};

use crate::kv::{KvStore, StorageError};
use crate::value::StorageCodec;

/// Creates a reactive `Signal<T>` backed by `store[key]`.
///
/// 1. Loads the persisted value immediately on creation (falling back to `default`).
/// 2. Automatically persists every subsequent update to `store` (if a transient I/O error
///    occurs, the store keeps the revision dirty so a later `store.flush()` or write retries cleanly).
pub fn persisted_signal<T>(store: &KvStore, key: impl Into<String>, default: T) -> Signal<T>
where
    T: StorageCodec + Clone + 'static,
{
    persisted_signal_with_error(store, key, default, |_| {})
}

/// Like [`persisted_signal`], also invoking `on_error` whenever writing `store[key]` fails.
pub fn persisted_signal_with_error<T>(
    store: &KvStore,
    key: impl Into<String>,
    default: T,
    on_error: impl Fn(StorageError) + 'static,
) -> Signal<T>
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
            if let Err(err) = store_clone.set(&key, &val) {
                on_error(err);
            }
        } else {
            initialized.set(true);
        }
    });

    sig
}
