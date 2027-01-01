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
            store.batch_depth == 0 && store.has_dirty_effects() && !std::thread::panicking()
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
    ///
    /// Outside any reactive effect (for example inside click/key event handlers), this performs
    /// zero subscription work.
    #[inline]
    pub fn get(self) -> T
    where
        T: Clone,
    {
        self.with(Clone::clone)
    }

    /// Reads and clones without subscribing.
    #[inline]
    pub fn get_untracked(self) -> T
    where
        T: Clone,
    {
        self.with_untracked(Clone::clone)
    }

    /// Concise alias for [`Self::get_untracked`] — reads and clones without subscribing.
    #[inline]
    pub fn peek(self) -> T
    where
        T: Clone,
    {
        self.get_untracked()
    }

    /// Borrows the value via `f`, tracking the read in the active effect (if any).
    #[inline]
    pub fn with<R>(self, f: impl FnOnce(&T) -> R) -> R {
        self.with_impl(true, f)
    }

    /// Borrows the value without subscribing.
    ///
    /// Nested writes to other signals inside `f` are batched and flushed after this signal's value
    /// is restored to its slot, preventing re-entrant read panics in dependent effects.
    #[inline]
    pub fn with_untracked<R>(self, f: impl FnOnce(&T) -> R) -> R {
        self.with_impl(false, f)
    }

    /// Returns `true` if this signal's owning reactive scope is still alive.
    #[inline]
    #[must_use]
    pub fn is_alive(self) -> bool {
        STORE.with(|s| s.borrow_mut().signal_slot_mut(self.id).is_some())
    }

    /// Reads and clones the value while subscribing the active effect (if any), returning `None`
    /// if the signal has been disposed.
    #[inline]
    pub fn try_get(self) -> Option<T>
    where
        T: Clone,
    {
        self.try_with(Clone::clone)
    }

    /// Reads and clones without subscribing, returning `None` if the signal has been disposed.
    #[inline]
    pub fn try_get_untracked(self) -> Option<T>
    where
        T: Clone,
    {
        self.try_with_untracked(Clone::clone)
    }

    /// Borrows the value via `f`, tracking the read in the active effect (if any), returning `None`
    /// if the signal has been disposed.
    #[inline]
    pub fn try_with<R>(self, f: impl FnOnce(&T) -> R) -> Option<R> {
        self.try_with_impl(true, f)
    }

    /// Borrows the value without subscribing, returning `None` if the signal has been disposed.
    #[inline]
    pub fn try_with_untracked<R>(self, f: impl FnOnce(&T) -> R) -> Option<R> {
        self.try_with_impl(false, f)
    }

    #[inline]
    fn with_impl<R>(self, track: bool, f: impl FnOnce(&T) -> R) -> R {
        self.try_with_impl(track, f)
            .expect("attempted to read a disposed Signal")
    }

    #[inline]
    fn try_with_impl<R>(self, track: bool, f: impl FnOnce(&T) -> R) -> Option<R> {
        // Temporarily take the boxed value inside a single `STORE` borrow so re-entrant borrows
        // never hit RefCell conflicts, while bumping `batch_depth` so effects never observe the
        // transiently empty slot.
        let boxed = STORE.with(|s| {
            let mut store = s.borrow_mut();
            let slot = store.signal_slot_mut(self.id)?;
            let val = slot.value.take().expect("re-entrant read of same Signal");
            if track && !store.tracking_stack.is_empty() {
                store.record_read(self.id);
            }
            store.batch_depth += 1;
            Some(val)
        })?;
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
        Some(f(val_ref))
    }

    /// Replaces the signal's value and schedules dependent memos/effects.
    pub fn set(self, value: T) {
        let (old_in_place, old_boxed, should_flush) = STORE.with(|s| {
            let mut store = s.borrow_mut();
            let Some(slot) = store.signal_slot_mut(self.id) else {
                return (None, None, false);
            };
            let (old_in_place, old_boxed) = if let Some(existing) = slot
                .value
                .as_deref_mut()
                .and_then(<dyn Any>::downcast_mut::<T>)
            {
                (Some(std::mem::replace(existing, value)), None)
            } else {
                (None, slot.value.replace(Box::new(value)))
            };
            store.notify_signal(self.id);
            let flush = store.batch_depth == 0 && store.has_dirty_effects();
            (old_in_place, old_boxed, flush)
        });
        // Drop the previous value strictly outside the `STORE` mutable borrow so any `Drop` impl
        // can safely touch signals or scopes.
        drop(old_in_place);
        drop(old_boxed);
        if should_flush {
            flush_dirty_effects();
        }
    }

    /// Replaces the value only if `new_value != current_value`. Returns `true` if updated, or
    /// `false` if unchanged or already disposed.
    pub fn set_if_changed(self, value: T) -> bool
    where
        T: PartialEq,
    {
        let Some(changed) = self.try_with_untracked(|cur| cur != &value) else {
            return false;
        };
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

impl Signal<bool> {
    /// Flips a boolean signal (`true <-> false`) in place and returns the new value.
    #[inline]
    pub fn toggle(self) -> bool {
        self.update(|v| {
            *v = !*v;
            *v
        })
    }
}

impl<T: 'static> ReadSignal<T> {
    #[inline]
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

    #[inline]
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

    /// Concise alias for [`Self::get_untracked`].
    #[inline]
    pub fn peek(self) -> T
    where
        T: Clone,
    {
        self.get_untracked()
    }

    #[inline]
    pub fn with<R>(self, f: impl FnOnce(&T) -> R) -> R {
        Signal {
            id: self.id,
            _marker: PhantomData,
        }
        .with(f)
    }

    #[inline]
    #[must_use]
    pub fn is_alive(self) -> bool {
        Signal::<T> {
            id: self.id,
            _marker: PhantomData,
        }
        .is_alive()
    }

    #[inline]
    pub fn try_get(self) -> Option<T>
    where
        T: Clone,
    {
        Signal {
            id: self.id,
            _marker: PhantomData,
        }
        .try_get()
    }

    #[inline]
    pub fn try_get_untracked(self) -> Option<T>
    where
        T: Clone,
    {
        Signal {
            id: self.id,
            _marker: PhantomData,
        }
        .try_get_untracked()
    }

    #[inline]
    pub fn try_with<R>(self, f: impl FnOnce(&T) -> R) -> Option<R> {
        Signal {
            id: self.id,
            _marker: PhantomData,
        }
        .try_with(f)
    }

    #[inline]
    pub fn try_with_untracked<R>(self, f: impl FnOnce(&T) -> R) -> Option<R> {
        Signal {
            id: self.id,
            _marker: PhantomData,
        }
        .try_with_untracked(f)
    }

    #[inline]
    pub fn with_untracked<R>(self, f: impl FnOnce(&T) -> R) -> R {
        Signal {
            id: self.id,
            _marker: PhantomData,
        }
        .with_untracked(f)
    }
}

impl<T: 'static> Memo<T> {
    #[inline]
    pub fn get(self) -> T
    where
        T: Clone,
    {
        self.signal.get()
    }

    #[inline]
    pub fn get_untracked(self) -> T
    where
        T: Clone,
    {
        self.signal.get_untracked()
    }

    /// Concise alias for [`Self::get_untracked`].
    #[inline]
    pub fn peek(self) -> T
    where
        T: Clone,
    {
        self.signal.peek()
    }

    #[inline]
    pub fn with<R>(self, f: impl FnOnce(&T) -> R) -> R {
        self.signal.with(f)
    }

    #[inline]
    pub fn with_untracked<R>(self, f: impl FnOnce(&T) -> R) -> R {
        self.signal.with_untracked(f)
    }

    #[inline]
    pub fn read_signal(self) -> ReadSignal<T> {
        self.signal
    }
}
