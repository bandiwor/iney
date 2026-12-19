//! Thread-safe cross-thread signal delivery hub (`SignalSender<T>`).

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex};

use crate::Signal;
use crate::store::WakeCallback;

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

/// Thread-safe handle allowing background threads (network/audio/video/tokio)
/// to update a UI-thread `Signal<T>` and wake the UI event loop immediately.
pub struct SignalSender<T: Send + 'static> {
    pub(crate) signal: Signal<T>,
    pub(crate) hub: Arc<CrossThreadHub>,
}

impl<T: Send + 'static> Clone for SignalSender<T> {
    fn clone(&self) -> Self {
        Self {
            signal: self.signal,
            hub: Arc::clone(&self.hub),
        }
    }
}

impl<T: Send + 'static> fmt::Debug for SignalSender<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignalSender")
            .field("signal", &self.signal)
            .finish_non_exhaustive()
    }
}

impl<T: Send + 'static> SignalSender<T> {
    /// Queues a replacement value for the signal and wakes the UI thread.
    pub fn set(&self, value: T) {
        let sig = self.signal;
        self.hub.push(move || {
            sig.set(value);
        });
    }

    /// Queues an in-place mutation for the signal and wakes the UI thread.
    pub fn update(&self, f: impl FnOnce(&mut T) + Send + 'static) {
        let sig = self.signal;
        self.hub.push(move || {
            sig.update(f);
        });
    }
}
