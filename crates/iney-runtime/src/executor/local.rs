//! Single-threaded UI-thread async executor (`!Send` futures + integrated timers).

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::fmt;
use std::future::Future;
use std::num::NonZeroU64;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::task::{Context, Wake, Waker};
use std::time::{Duration, Instant};

use crate::WakerHandle;
use crate::timer::{TimerEntry, TimerId, TimerSlot};

use super::{CancelHandle, JoinChannel, TaskCancelled, TaskHandle};

/// Local executor IDs start at `2` so `0` is the `NonZeroU64` niche and `1` identifies the
/// shared background timer driver.
static NEXT_EXECUTOR_ID: AtomicU64 = AtomicU64::new(2);

struct LocalTask {
    future: RefCell<Option<Pin<Box<dyn Future<Output = ()>>>>>,
    queued: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    id: usize,
    generation: u64,
}

struct TaskWaker {
    task_id: usize,
    generation: u64,
    queued: Arc<AtomicBool>,
    ready_queue: Arc<Mutex<VecDeque<(usize, u64)>>>,
    reactor_waker: Arc<RwLock<Option<WakerHandle>>>,
}

impl Wake for TaskWaker {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        // Coalesce duplicate wakes for the same task until it is polled again.
        if !self.queued.swap(true, Ordering::AcqRel) {
            if let Ok(mut q) = self.ready_queue.lock() {
                q.push_back((self.task_id, self.generation));
            }
            if let Ok(rw) = self.reactor_waker.read()
                && let Some(w) = rw.as_ref()
            {
                w.wake();
            }
        }
    }
}

struct LocalExecutorInner {
    executor_id: NonZeroU64,
    tasks: RefCell<Vec<Option<Rc<LocalTask>>>>,
    free_slots: RefCell<Vec<usize>>,
    next_generation: RefCell<u64>,
    ready: Arc<Mutex<VecDeque<(usize, u64)>>>,
    timers: RefCell<BinaryHeap<Reverse<TimerEntry>>>,
    next_timer_id: RefCell<u64>,
    reactor_waker: Arc<RwLock<Option<WakerHandle>>>,
}

impl LocalExecutorInner {
    fn new(reactor_waker: Option<WakerHandle>) -> Self {
        let raw = NEXT_EXECUTOR_ID.fetch_add(1, Ordering::Relaxed);
        let executor_id = NonZeroU64::new(raw.max(2)).expect("local executor id >= 2");
        Self {
            executor_id,
            tasks: RefCell::new(Vec::new()),
            free_slots: RefCell::new(Vec::new()),
            next_generation: RefCell::new(1),
            ready: Arc::new(Mutex::new(VecDeque::new())),
            timers: RefCell::new(BinaryHeap::new()),
            next_timer_id: RefCell::new(1),
            reactor_waker: Arc::new(RwLock::new(reactor_waker)),
        }
    }

    fn set_reactor_waker(&self, waker: Option<WakerHandle>) {
        if let Ok(mut rw) = self.reactor_waker.write() {
            *rw = waker;
        }
    }

    fn active_task_count(&self) -> usize {
        self.tasks.borrow().iter().filter(|t| t.is_some()).count()
    }

    fn has_ready_tasks(&self) -> bool {
        self.ready.lock().is_ok_and(|q| !q.is_empty())
    }

    fn spawn<T: 'static>(&self, fut: impl Future<Output = T> + 'static) -> TaskHandle<T> {
        let id = {
            let mut free = self.free_slots.borrow_mut();
            if let Some(slot) = free.pop() {
                slot
            } else {
                let mut tasks = self.tasks.borrow_mut();
                let id = tasks.len();
                tasks.push(None);
                id
            }
        };
        let generation = {
            let mut gen_ref = self.next_generation.borrow_mut();
            let g = *gen_ref;
            *gen_ref = g.wrapping_add(1).max(1);
            g
        };

        let cancelled = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let queued = Arc::new(AtomicBool::new(true));
        let join = Arc::new(JoinChannel::<T>::new());

        let join_done = Arc::clone(&join);
        let cancel_done = Arc::clone(&cancelled);
        let fin_done = Arc::clone(&finished);
        let wrapped = async move {
            let out = fut.await;
            fin_done.store(true, Ordering::Release);
            let res = if cancel_done.load(Ordering::Acquire) {
                Err(TaskCancelled)
            } else {
                Ok(out)
            };
            join_done.complete(res);
        };

        let task = Rc::new(LocalTask {
            future: RefCell::new(Some(Box::pin(wrapped))),
            queued: Arc::clone(&queued),
            cancelled: Arc::clone(&cancelled),
            finished: Arc::clone(&finished),
            id,
            generation,
        });
        self.tasks.borrow_mut()[id] = Some(task);

        let waker_for_cancel = Arc::new(TaskWaker {
            task_id: id,
            generation,
            queued,
            ready_queue: Arc::clone(&self.ready),
            reactor_waker: Arc::clone(&self.reactor_waker),
        });
        let join_waker_cancel = Arc::clone(&join.waker);
        let cancel = CancelHandle {
            cancelled,
            finished,
            local_slot: Some((self.executor_id, id, generation)),
            on_cancel: Arc::new(Mutex::new(Some(Box::new(move |dropped_locally| {
                let w = join_waker_cancel.lock().ok().and_then(|mut g| g.take());
                if let Some(waker) = w {
                    waker.wake();
                }
                // Only wake the executor if the task was cancelled from another executor, another
                // thread, or mid-poll.
                if !dropped_locally {
                    waker_for_cancel.wake_by_ref();
                }
            })))),
        };

        if let Ok(mut q) = self.ready.lock() {
            q.push_back((id, generation));
        }

        TaskHandle { join, cancel }
    }

    fn cancel_slot(
        &self,
        executor_id: NonZeroU64,
        task_id: usize,
        generation: u64,
        cancelled_flag: &Arc<AtomicBool>,
    ) -> bool {
        if self.executor_id != executor_id {
            return false;
        }
        // Drop the future synchronously if the slot matches the exact owner and is not mid-poll.
        let removed = {
            let Ok(mut tasks) = self.tasks.try_borrow_mut() else {
                return false;
            };
            let matches = tasks
                .get(task_id)
                .and_then(Option::as_ref)
                .is_some_and(|t| {
                    t.generation == generation && Arc::ptr_eq(&t.cancelled, cancelled_flag)
                });
            if !matches {
                return false;
            }
            let is_mid_poll = tasks[task_id]
                .as_ref()
                .is_some_and(|t| t.future.try_borrow().is_err() || t.future.borrow().is_none());
            if is_mid_poll {
                // Will be dropped immediately when `tick()` finishes the current `poll()`.
                return false;
            }
            let taken = tasks[task_id].take();
            if taken.is_some()
                && let Ok(mut free) = self.free_slots.try_borrow_mut()
            {
                free.push(task_id);
            }
            taken
        };
        let was_removed = removed.is_some();
        // Drop outside `self.tasks` borrow so future destructors can safely cancel/spawn tasks.
        drop(removed);
        was_removed
    }

    fn register_timer(&self, deadline: Instant, slot: Arc<TimerSlot>) -> TimerId {
        let mut next = self.next_timer_id.borrow_mut();
        let id = TimerId(*next);
        *next += 1;
        self.timers
            .borrow_mut()
            .push(Reverse(TimerEntry { deadline, id, slot }));
        id
    }

    fn next_timeout(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut timers = self.timers.borrow_mut();
        while let Some(Reverse(top)) = timers.peek() {
            if top.slot.cancelled.load(Ordering::Acquire) {
                let _ = timers.pop();
            } else {
                return Some(top.deadline.saturating_duration_since(now));
            }
        }
        None
    }

    fn tick(&self) -> usize {
        const MAX_POLLS_PER_TICK: usize = 4096;
        self.fire_due_timers();
        let mut polled = 0;

        while polled < MAX_POLLS_PER_TICK {
            let next_entry = self.ready.lock().ok().and_then(|mut q| q.pop_front());
            let Some((task_id, generation)) = next_entry else {
                break;
            };
            let task = {
                let tasks = self.tasks.borrow();
                tasks.get(task_id).and_then(Option::as_ref).cloned()
            };
            let Some(task) = task else {
                continue;
            };
            if task.generation != generation {
                continue;
            }
            if task.cancelled.load(Ordering::Acquire) {
                let dropped = {
                    let mut tasks = self.tasks.borrow_mut();
                    let taken = tasks[task_id].take();
                    if taken.is_some() {
                        self.free_slots.borrow_mut().push(task_id);
                    }
                    taken
                };
                drop(dropped);
                continue;
            }

            // Use `AcqRel` swap (not plain `Release` store) so any cross-thread `wake_by_ref()`
            // that observed `queued == true` and skipped re-enqueueing synchronizes-with this poll
            // on weakly-ordered architectures (e.g. ARM64 / Android).
            let _ = task.queued.swap(false, Ordering::AcqRel);

            let Some(mut fut) = task.future.borrow_mut().take() else {
                continue;
            };

            let waker = Waker::from(Arc::new(TaskWaker {
                task_id: task.id,
                generation: task.generation,
                queued: Arc::clone(&task.queued),
                ready_queue: Arc::clone(&self.ready),
                reactor_waker: Arc::clone(&self.reactor_waker),
            }));
            let mut cx = Context::from_waker(&waker);
            polled += 1;

            let poll_res = fut.as_mut().poll(&mut cx);
            let done_or_cancelled = poll_res.is_ready() || task.cancelled.load(Ordering::Acquire);
            if done_or_cancelled {
                task.finished.store(true, Ordering::Release);
                drop(fut);
                let mut tasks = self.tasks.borrow_mut();
                if tasks
                    .get(task_id)
                    .and_then(Option::as_ref)
                    .is_some_and(|t| t.generation == generation)
                {
                    tasks[task_id] = None;
                    self.free_slots.borrow_mut().push(task_id);
                }
            } else {
                *task.future.borrow_mut() = Some(fut);
            }
            self.fire_due_timers();
        }
        polled
    }

    fn fire_due_timers(&self) {
        let now = Instant::now();
        let mut due = Vec::new();
        {
            let mut heap = self.timers.borrow_mut();
            while let Some(Reverse(top)) = heap.peek() {
                if top.slot.cancelled.load(Ordering::Acquire) {
                    let _ = heap.pop();
                } else if top.deadline <= now {
                    if let Some(Reverse(entry)) = heap.pop()
                        && let Some(waker) = entry.slot.take_waker()
                    {
                        due.push(waker);
                    }
                } else {
                    break;
                }
            }
        }
        for waker in due {
            waker.wake();
        }
    }

    fn clear(&self) {
        let old = std::mem::take(&mut *self.tasks.borrow_mut());
        self.free_slots.borrow_mut().clear();
        if let Ok(mut q) = self.ready.lock() {
            q.clear();
        }
        self.timers.borrow_mut().clear();
        drop(old);
    }
}

/// Single-threaded local async executor integrated directly with `Reactor`.
#[derive(Clone)]
pub struct LocalExecutor {
    inner: Rc<LocalExecutorInner>,
}

impl fmt::Debug for LocalExecutor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalExecutor")
            .field("active_tasks", &self.active_task_count())
            .finish()
    }
}

impl LocalExecutor {
    pub fn new(reactor_waker: Option<WakerHandle>) -> Self {
        Self {
            inner: Rc::new(LocalExecutorInner::new(reactor_waker)),
        }
    }

    /// Installs this executor as the active thread-local executor for [`spawn_local`] and
    /// [`crate::sleep`] until the returned guard is dropped.
    pub fn enter(&self) -> LocalExecutorGuard {
        let prev = CURRENT_LOCAL.with(|cell| cell.borrow_mut().replace(Rc::clone(&self.inner)));
        LocalExecutorGuard { prev }
    }

    /// Updates the reactor wakeup handle attached to this executor.
    pub fn set_reactor_waker(&self, reactor_waker: Option<WakerHandle>) {
        self.inner.set_reactor_waker(reactor_waker);
    }

    pub fn active_task_count(&self) -> usize {
        self.inner.active_task_count()
    }

    pub fn has_ready_tasks(&self) -> bool {
        self.inner.has_ready_tasks()
    }

    /// Spawns a local `!Send` future onto this executor and returns a cancellable [`TaskHandle`].
    pub fn spawn<T: 'static>(&mut self, fut: impl Future<Output = T> + 'static) -> TaskHandle<T> {
        self.inner.spawn(fut)
    }

    /// Schedules a timer waker to fire at `deadline`.
    pub fn register_timer(&self, deadline: Instant, waker: Waker) -> TimerId {
        self.inner
            .register_timer(deadline, Arc::new(TimerSlot::new(Some(waker))))
    }

    /// Returns the duration until the next live timer fires, or `None` if no timers are pending.
    pub fn next_timeout(&self) -> Option<Duration> {
        self.inner.next_timeout()
    }

    /// Fires all expired timers and polls all ready tasks until quiescent (bounded per tick).
    /// Returns the number of tasks polled.
    pub fn tick(&mut self) -> usize {
        let _guard = self.enter();
        self.inner.tick()
    }
}

/// RAII guard returned by [`LocalExecutor::enter`].
pub struct LocalExecutorGuard {
    prev: Option<Rc<LocalExecutorInner>>,
}

impl fmt::Debug for LocalExecutorGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalExecutorGuard").finish_non_exhaustive()
    }
}

impl Drop for LocalExecutorGuard {
    fn drop(&mut self) {
        CURRENT_LOCAL.with(|cell| {
            *cell.borrow_mut() = self.prev.take();
        });
    }
}

thread_local! {
    #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local))]
    static CURRENT_LOCAL: RefCell<Option<Rc<LocalExecutorInner>>> = const { RefCell::new(None) };
}

fn current_local_inner() -> Rc<LocalExecutorInner> {
    CURRENT_LOCAL.with(|cell| {
        let mut slot = cell.borrow_mut();
        Rc::clone(slot.get_or_insert_with(|| Rc::new(LocalExecutorInner::new(None))))
    })
}

pub(crate) fn current_local_executor_id() -> Option<NonZeroU64> {
    CURRENT_LOCAL.with(|cell| cell.borrow().as_ref().map(|e| e.executor_id))
}

pub(crate) fn register_local_timer(deadline: Instant, slot: Arc<TimerSlot>) -> bool {
    CURRENT_LOCAL.with(|cell| {
        let current = cell.borrow();
        if let Some(inner) = current.as_ref() {
            inner.register_timer(deadline, slot);
            true
        } else {
            false
        }
    })
}

pub(super) fn cancel_current_local_slot(
    executor_id: NonZeroU64,
    task_id: usize,
    generation: u64,
    cancelled_flag: &Arc<AtomicBool>,
) -> bool {
    CURRENT_LOCAL.with(|cell| {
        let inner = cell.borrow().clone();
        inner.is_some_and(|exec| exec.cancel_slot(executor_id, task_id, generation, cancelled_flag))
    })
}

/// Spawns a `!Send` async task on the current UI thread's [`LocalExecutor`] with direct access
/// to `Signal<T>` and UI state.
///
/// The task continues running even if the returned [`TaskHandle`] is dropped; call
/// [`TaskHandle::cancel`] or register [`TaskHandle::cancel_handle`] with `on_cleanup` to abort it.
pub fn spawn_local<T: 'static>(fut: impl Future<Output = T> + 'static) -> TaskHandle<T> {
    let exec = current_local_inner();
    exec.spawn(fut)
}

/// Polls all ready tasks and expired timers on the current thread's [`LocalExecutor`].
pub fn tick_local() -> usize {
    let exec = current_local_inner();
    exec.tick()
}

/// Returns the timeout until the next pending timer on the current thread's [`LocalExecutor`].
pub fn next_local_timeout() -> Option<Duration> {
    CURRENT_LOCAL.with(|cell| cell.borrow().as_ref().and_then(|e| e.next_timeout()))
}

/// Returns `true` if the current thread's [`LocalExecutor`] has ready tasks queued to poll.
pub fn has_ready_local_tasks() -> bool {
    CURRENT_LOCAL.with(|cell| cell.borrow().as_ref().is_some_and(|e| e.has_ready_tasks()))
}

/// Returns the number of active tasks on the current thread's [`LocalExecutor`].
pub fn active_local_task_count() -> usize {
    CURRENT_LOCAL.with(|cell| cell.borrow().as_ref().map_or(0, |e| e.active_task_count()))
}

/// Attaches or detaches a `Reactor`'s [`WakerHandle`] on the current thread's [`LocalExecutor`].
pub fn attach_local_reactor_waker(waker: Option<WakerHandle>) {
    let exec = current_local_inner();
    exec.set_reactor_waker(waker);
}

/// Clears all pending tasks and timers on the current thread's [`LocalExecutor`] (useful in tests).
pub fn reset_local_executor() {
    CURRENT_LOCAL.with(|cell| {
        let existing = cell.borrow().clone();
        if let Some(exec) = existing {
            exec.clear();
        }
    });
}
