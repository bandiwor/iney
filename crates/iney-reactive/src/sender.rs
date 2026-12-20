//! Thread-safe cross-thread signal delivery hub (`SignalSender<T>`).

use std::collections::VecDeque;
use std::fmt;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex};

use crate::store::WakeCallback;
use crate::{Signal, SlotId};

pub(crate) struct PendingCrossThreadTask {
    pub(crate) apply: Box<dyn FnOnce() + Send>,
}

pub(crate) struct CrossThreadHub {
    queue: Mutex<VecDeque<PendingCrossThreadTask>>,
    wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl CrossThreadHub {
    pub(crate) fn new() -> Self {
        Self {
            queue: Mutex::new(VecDeque::new()),
            wake: Mutex::new(None),
        }
    }

    pub(crate) fn push(&self, task: impl FnOnce() + Send + 'static) {
        if let Ok(mut q) = self.queue.lock() {
            q.push_back(PendingCrossThreadTask {
                apply: Box::new(task),
            });
        }
        if let Ok(guard) = self.wake.lock()
            && let Some(cb) = guard.as_ref()
        {
            cb();
        }
    }

    pub(crate) fn set_wake(&self, cb: Option<WakeCallback>) {
        if let Ok(mut guard) = self.wake.lock() {
            *guard = cb;
        }
    }

    pub(crate) fn drain(&self) -> Vec<PendingCrossThreadTask> {
        if let Ok(mut q) = self.queue.lock() {
            q.drain(..).collect()
        } else {
            Vec::new()
        }
    }
}

/// Thread-safe (`Send + Sync`) handle allowing background threads (network/audio/video/tokio)
/// to safely queue updates to a UI-thread `Signal<T>` and wake the UI event loop immediately.
///
/// Updates targeting a signal whose scope was already disposed are safely ignored on delivery.
pub struct SignalSender<T: Send + 'static> {
    pub(crate) id: SlotId,
    pub(crate) hub: Arc<CrossThreadHub>,
    pub(crate) _marker: PhantomData<fn(T) -> T>,
}

impl<T: Send + 'static> Clone for SignalSender<T> {
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            hub: Arc::clone(&self.hub),
            _marker: PhantomData,
        }
    }
}

impl<T: Send + 'static> fmt::Debug for SignalSender<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignalSender")
            .field("index", &self.id.index)
            .field("generation", &self.id.generation)
            .finish_non_exhaustive()
    }
}

impl<T: Send + 'static> SignalSender<T> {
    /// Queues a replacement value for the signal and wakes the UI thread.
    pub fn set(&self, value: T) {
        let id = self.id;
        self.hub.push(move || {
            let sig = Signal::<T> {
                id,
                _marker: PhantomData,
            };
            sig.set(value);
        });
    }

    /// Queues an in-place mutation for the signal and wakes the UI thread.
    /// Silently ignored if the target signal was disposed before delivery.
    pub fn update(&self, f: impl FnOnce(&mut T) + Send + 'static) {
        let id = self.id;
        self.hub.push(move || {
            let sig = Signal::<T> {
                id,
                _marker: PhantomData,
            };
            let _ = sig.try_update(f);
        });
    }
}
