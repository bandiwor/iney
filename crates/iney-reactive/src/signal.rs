//! Reactive handle implementations (`Signal<T>`, `ReadSignal<T>`, `Memo<T>`).

use std::marker::PhantomData;
use std::sync::Arc;

use crate::sender::SignalSender;
use crate::{Memo, ReadSignal, STORE, Signal, flush_dirty_effects};

impl<T: 'static> Signal<T> {
    #[inline]
    pub fn read_only(self) -> ReadSignal<T> {
        ReadSignal {
            id: self.id,
            _marker: PhantomData,
        }
    }

    /// Creates a `Send + Sync`-friendly sender so background threads can update this signal.
    pub fn sender(self) -> SignalSender<T>
    where
        T: Send,
    {
        let hub = STORE.with(|s| Arc::clone(&s.borrow().hub));
        SignalSender {
            id: self.id,
            hub,
            _marker: PhantomData,
        }
    }

    /// Reads and clones the value while subscribing the active effect (if any).
    pub fn get(self) -> T
    where
        T: Clone,
    {
        self.with(Clone::clone)
    }

    /// Reads and clones without subscribing.
    pub fn get_untracked(self) -> T
    where
        T: Clone,
    {
        self.with_untracked(Clone::clone)
    }

    /// Borrows the value via `f`, tracking the read in the active effect.
    pub fn with<R>(self, f: impl FnOnce(&T) -> R) -> R {
        STORE.with(|s| s.borrow_mut().record_read(self.id));
        self.with_untracked(f)
    }

    /// Borrows the value without subscribing.
    pub fn with_untracked<R>(self, f: impl FnOnce(&T) -> R) -> R {
        // Temporarily take the boxed value so re-entrant reads inside `f` never hit RefCell borrow conflicts.
        let boxed = STORE.with(|s| {
            let mut store = s.borrow_mut();
            let slot = store
                .signal_slot_mut(self.id)
                .expect("attempted to read a disposed Signal");
            slot.value.take().expect("re-entrant read of same Signal")
        });
        let val_ref = boxed
            .downcast_ref::<T>()
            .expect("Signal type mismatch in arena");
        let out = f(val_ref);
        STORE.with(|s| {
            let mut store = s.borrow_mut();
            if let Some(slot) = store.signal_slot_mut(self.id)
                && slot.value.is_none()
            {
                slot.value = Some(boxed);
            }
        });
        out
    }

    /// Replaces the signal's value and schedules dependent memos/effects.
    pub fn set(self, value: T) {
        let should_flush = STORE.with(|s| {
            let mut store = s.borrow_mut();
            let Some(slot) = store.signal_slot_mut(self.id) else {
                return false;
            };
            slot.value = Some(Box::new(value));
            store.notify_signal(self.id);
            store.batch_depth == 0
        });
        if should_flush {
            flush_dirty_effects();
        }
    }

    /// Replaces the value only if `new_value != current_value`. Returns `true` if updated.
    pub fn set_if_changed(self, value: T) -> bool
    where
        T: PartialEq,
    {
        let changed = self.with_untracked(|cur| cur != &value);
        if changed {
            self.set(value);
        }
        changed
    }

    /// Mutates the stored value in place and notifies subscribers.
    pub fn update<R>(self, f: impl FnOnce(&mut T) -> R) -> R {
        self.try_update(f)
            .expect("attempted to update a disposed Signal")
    }

    /// Mutates the stored value in place if the signal is still alive, returning `None` if disposed.
    pub fn try_update<R>(self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        let mut boxed = STORE.with(|s| {
            let mut store = s.borrow_mut();
            let slot = store.signal_slot_mut(self.id)?;
            Some(slot.value.take().expect("re-entrant update of same Signal"))
        })?;
        let val_mut = boxed
            .downcast_mut::<T>()
            .expect("Signal type mismatch in arena");
        let out = f(val_mut);
        let should_flush = STORE.with(|s| {
            let mut store = s.borrow_mut();
            let Some(slot) = store.signal_slot_mut(self.id) else {
                return false;
            };
            if slot.value.is_none() {
                slot.value = Some(boxed);
            }
            store.notify_signal(self.id);
            store.batch_depth == 0
        });
        if should_flush {
            flush_dirty_effects();
        }
        Some(out)
    }
}

impl<T: 'static> ReadSignal<T> {
    pub fn get(self) -> T
    where
        T: Clone,
    {
        Signal {
            id: self.id,
            _marker: PhantomData,
        }
        .get()
    }

    pub fn get_untracked(self) -> T
    where
        T: Clone,
    {
        Signal {
            id: self.id,
            _marker: PhantomData,
        }
        .get_untracked()
    }

    pub fn with<R>(self, f: impl FnOnce(&T) -> R) -> R {
        Signal {
            id: self.id,
            _marker: PhantomData,
        }
        .with(f)
    }
}

impl<T: 'static> Memo<T> {
    pub fn get(self) -> T
    where
        T: Clone,
    {
        self.signal.get()
    }

    pub fn get_untracked(self) -> T
    where
        T: Clone,
    {
        self.signal.get_untracked()
    }

    pub fn read_signal(self) -> ReadSignal<T> {
        self.signal
    }
}
