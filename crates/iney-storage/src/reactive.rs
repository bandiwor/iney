//! Fine-grained reactive persistence bridging [`crate::KvStore`] and `iney-reactive` [`Signal`].

use std::cell::Cell;
use std::rc::Rc;

use iney_reactive::{Signal, create_effect, create_signal};

use crate::kv::KvStore;
use crate::value::StorageCodec;

/// Creates a reactive `Signal<T>` backed by `store[key]`.
///
/// 1. Loads the persisted value immediately on creation (falling back to `default`).
/// 2. Automatically persists every subsequent update to `store`!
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
            let _ = store_clone.set(&key, &val);
        } else {
            initialized.set(true);
        }
    });

    sig
}
