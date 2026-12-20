//! Reactive handle implementations (`Signal<T>`, `ReadSignal<T>`, `Memo<T>`).

use std::any::Any;
use std::marker::PhantomData;
use std::sync::Arc;

use crate::sender::SignalSender;
use crate::{Memo, ReadSignal, STORE, Signal, SlotId, flush_dirty_effects};

/// RAII guard holding a temporarily extracted signal value while deferring downstream effect
/// flushes until the value is restored to its slot (also restores slot & `batch_depth` on unwind).
struct SignalLoanGuard {
    id: SlotId,
    boxed: Option<Box<dyn Any>>,
    notify_on_drop: bool,
}

impl Drop for SignalLoanGuard {
    fn drop(&mut self) {
        let should_flush = STORE.with(|s| {
            let mut store = s.borrow_mut();
            if let Some(boxed) = self.boxed.take()
                && let Some(slot) = store.signal_slot_mut(self.id)
                && slot.value.is_none()
            {
                slot.value = Some(boxed);
            }
            if self.notify_on_drop && !std::thread::panicking() {
                store.notify_signal(self.id);
            }
            store.batch_depth = store.batch_depth.saturating_sub(1);
            store.batch_depth == 0 && !std::thread::panicking()
        });
        if should_flush {
            flush_dirty_effects();
        }
    }
}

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
    ///
    /// Nested writes to other signals inside `f` are batched and flushed after this signal's value
    /// is restored to its slot, preventing re-entrant read panics in dependent effects.
    pub fn with_untracked<R>(self, f: impl FnOnce(&T) -> R) -> R {
        // Temporarily take the boxed value so re-entrant borrows never hit RefCell conflicts,
        // while bumping `batch_depth` so effects never observe the transiently empty slot.
        let boxed = STORE.with(|s| {
            let mut store = s.borrow_mut();
            let slot = store
                .signal_slot_mut(self.id)
                .expect("attempted to read a disposed Signal");
            let val = slot.value.take().expect("re-entrant read of same Signal");
            store.batch_depth += 1;
            val
        });
        let guard = SignalLoanGuard {
            id: self.id,
            boxed: Some(boxed),
            notify_on_drop: false,
        };
        let val_ref = guard
            .boxed
            .as_deref()
            .and_then(<dyn Any>::downcast_ref::<T>)
            .expect("Signal type mismatch in arena");
        f(val_ref)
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
    ///
    /// Nested writes to other signals inside `f` are batched until `self`'s mutated value is
    /// restored, so dependent effects execute once and observe all updated values glitch-free.
    pub fn try_update<R>(self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        let boxed = STORE.with(|s| {
            let mut store = s.borrow_mut();
            let slot = store.signal_slot_mut(self.id)?;
            let val = slot.value.take().expect("re-entrant update of same Signal");
            store.batch_depth += 1;
            Some(val)
        })?;
        let mut guard = SignalLoanGuard {
            id: self.id,
            boxed: Some(boxed),
            notify_on_drop: false,
        };
        let val_mut = guard
            .boxed
            .as_deref_mut()
            .and_then(<dyn Any>::downcast_mut::<T>)
            .expect("Signal type mismatch in arena");
        let out = f(val_mut);
        guard.notify_on_drop = true;
        drop(guard);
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
