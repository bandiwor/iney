//! Thread-safe cross-thread signal delivery hub (`SignalSender<T>`) with latest-value coalescing
//! for `set()` (bounding memory to 1 frame for video/media streams) and FIFO ordering for `update()`.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::store::WakeCallback;
use crate::{Signal, SlotId};

pub(crate) struct PendingCrossThreadTask {
    pub(crate) apply: Box<dyn FnOnce() + Send>,
}

struct QueueState {
    queue: VecDeque<Option<PendingCrossThreadTask>>,
    head_seq: u64,
    pending_sets: HashMap<SlotId, u64>,
}

pub(crate) struct CrossThreadHub {
    state: Mutex<QueueState>,
    wake_pending: AtomicBool,
    wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl CrossThreadHub {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(QueueState {
                queue: VecDeque::new(),
                head_seq: 0,
                pending_sets: HashMap::new(),
            }),
            wake_pending: AtomicBool::new(false),
            wake: Mutex::new(None),
        }
    }

    /// Queues a `set()` for `slot_id`, replacing any earlier unconsumed `set()` for the same
    /// signal in-place so high-frequency producers (e.g. 1080p video frames) never accumulate RAM.
    pub(crate) fn push_set(&self, slot_id: SlotId, task: impl FnOnce() + Send + 'static) {
        let mut evicted: Option<PendingCrossThreadTask> = None;
        if let Ok(mut st) = self.state.lock() {
            if let Some(old_seq) = st.pending_sets.get(&slot_id).copied() {
                let idx = (old_seq - st.head_seq) as usize;
                if let Some(slot) = st.queue.get_mut(idx) {
                    evicted = slot.replace(PendingCrossThreadTask {
                        apply: Box::new(task),
                    });
                    drop(st);
                    // Drop the replaced payload outside the mutex lock!
                    drop(evicted);
                    self.notify_wake();
                    return;
                }
            }
            let seq = st.head_seq + st.queue.len() as u64;
            st.queue.push_back(Some(PendingCrossThreadTask {
                apply: Box::new(task),
            }));
            st.pending_sets.insert(slot_id, seq);
        }
        drop(evicted);
        self.notify_wake();
    }

    /// Queues a stateful `update()` in strict FIFO order.
    pub(crate) fn push_update(&self, slot_id: SlotId, task: impl FnOnce() + Send + 'static) {
        if let Ok(mut st) = self.state.lock() {
            // An intervening `update()` breaks coalescing with subsequent `set()`s so ordering stays exact.
            st.pending_sets.remove(&slot_id);
            st.queue.push_back(Some(PendingCrossThreadTask {
                apply: Box::new(task),
            }));
        }
        self.notify_wake();
    }

    fn notify_wake(&self) {
        if !self.wake_pending.swap(true, Ordering::AcqRel)
            && let Ok(guard) = self.wake.lock()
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
        self.wake_pending.store(false, Ordering::Release);
        if let Ok(mut st) = self.state.lock() {
            st.pending_sets.clear();
            st.head_seq = 0;
            st.queue.drain(..).flatten().collect()
        } else {
            Vec::new()
        }
    }
}

/// Thread-safe (`Send + Sync`) handle allowing background threads (network/audio/video/tokio)
/// to safely queue updates to a UI-thread `Signal<T>` and wake the UI event loop immediately.
///
/// Consecutive `set()` calls for the same signal coalesce to the latest value (bounding memory
/// for video/audio frame streams), while `update()` calls preserve strict FIFO order.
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
    /// Queues a replacement value for the signal (coalescing unconsumed `set`s) and wakes the UI thread.
    pub fn set(&self, value: T) {
        let id = self.id;
        self.hub.push_set(id, move || {
            let sig = Signal::<T> {
                id,
                _marker: PhantomData,
            };
            sig.set(value);
        });
    }

    /// Queues an in-place mutation for the signal in FIFO order and wakes the UI thread.
    /// Silently ignored if the target signal was disposed before delivery.
    pub fn update(&self, f: impl FnOnce(&mut T) + Send + 'static) {
        let id = self.id;
        self.hub.push_update(id, move || {
            let sig = Signal::<T> {
                id,
                _marker: PhantomData,
            };
            let _ = sig.try_update(f);
        });
    }
}
