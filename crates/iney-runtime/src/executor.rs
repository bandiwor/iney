//! Local UI-thread async executor (`LocalExecutor` + `spawn_local`), runtime-agnostic
//! background [`Executor`] trait (`spawn` / `spawn_blocking`), built-in lazy worker pools,
//! and cancellable [`TaskHandle`] / [`CancelHandle`].

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use crate::WakerHandle;
use crate::timer::{TimerEntry, TimerId, TimerSlot};

static NEXT_EXECUTOR_ID: AtomicU64 = AtomicU64::new(1);

// =========================================================================
// Task Cancellation & Join Handles
// =========================================================================

/// Error returned when awaiting a [`TaskHandle`] whose task was cancelled before finishing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskCancelled;

impl fmt::Display for TaskCancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("task was cancelled")
    }
}

impl std::error::Error for TaskCancelled {}

struct JoinChannel<T> {
    result: Mutex<Option<Result<T, TaskCancelled>>>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl<T> JoinChannel<T> {
    fn new() -> Self {
        Self {
            result: Mutex::new(None),
            waker: Arc::new(Mutex::new(None)),
        }
    }

    fn complete(&self, value: Result<T, TaskCancelled>) {
        if let Ok(mut slot) = self.result.lock()
            && slot.is_none()
        {
            *slot = Some(value);
        }
        let w = self.waker.lock().ok().and_then(|mut g| g.take());
        if let Some(waker) = w {
            waker.wake();
        }
    }
}

type CancelCallbackSlot = Arc<Mutex<Option<Box<dyn FnOnce(bool) + Send>>>>;

/// Thread-safe, `Clone` cancellation controller for any local or background task.
///
/// Dropping a `CancelHandle` does **not** cancel the task; call [`Self::cancel`] explicitly or
/// wrap it with [`Self::cancel_on_drop`] (or register it via `iney_reactive::on_cleanup`).
#[derive(Clone)]
pub struct CancelHandle {
    cancelled: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    /// Optional `(executor_id, task_id, generation)` for synchronous cancellation when called on
    /// the exact owning UI-thread executor.
    local_slot: Option<(u64, usize, u64)>,
    /// Callback invoked on cancellation (marks `JoinState` cancelled & wakes the task for immediate drop).
    on_cancel: CancelCallbackSlot,
}

impl fmt::Debug for CancelHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancelHandle")
            .field("cancelled", &self.is_cancelled())
            .field("finished", &self.is_finished())
            .finish()
    }
}

impl CancelHandle {
    /// Cancels the associated task immediately. Idempotent and safe to call from any thread.
    pub fn cancel(&self) {
        if self.cancelled.swap(true, Ordering::AcqRel) {
            return;
        }
        let dropped_locally = self
            .local_slot
            .is_some_and(|(executor_id, task_id, generation)| {
                cancel_current_local_slot(executor_id, task_id, generation, &self.cancelled)
            });
        if let Ok(mut slot) = self.on_cancel.lock()
            && let Some(cb) = slot.take()
        {
            cb(dropped_locally);
        }
    }

    /// Returns `true` if [`Self::cancel`] has been called.
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Returns `true` if the task has already finished (or been cancelled).
    #[inline]
    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire) || self.is_cancelled()
    }

    /// Converts into an RAII guard that cancels the task automatically when dropped.
    pub fn cancel_on_drop(self) -> CancelOnDrop {
        CancelOnDrop { handle: Some(self) }
    }
}

/// RAII guard that cancels a task when dropped unless [`Self::detach`] is called.
#[derive(Debug)]
pub struct CancelOnDrop {
    handle: Option<CancelHandle>,
}

impl CancelOnDrop {
    /// Disarms automatic cancellation on drop, letting the task finish in the background.
    pub fn detach(mut self) {
        self.handle = None;
    }

    /// Cancels the task immediately.
    pub fn cancel(mut self) {
        if let Some(h) = self.handle.take() {
            h.cancel();
        }
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            h.cancel();
        }
    }
}

/// Handle to a spawned local (`spawn_local`), background (`spawn`), or blocking (`spawn_blocking`) task.
///
/// - Dropping `TaskHandle` **detaches** the task (it continues running to completion).
/// - Awaiting `TaskHandle<T>` resolves to `Ok(T)` on completion or `Err(TaskCancelled)` if cancelled.
/// - Call [`Self::cancel`] or [`Self::cancel_handle`] to abort the task early.
pub struct TaskHandle<T = ()> {
    join: Arc<JoinChannel<T>>,
    cancel: CancelHandle,
}

impl<T> fmt::Debug for TaskHandle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskHandle")
            .field("cancelled", &self.is_cancelled())
            .field("finished", &self.is_finished())
            .finish()
    }
}

impl<T> TaskHandle<T> {
    /// Cancels the task immediately.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Returns a cloneable `Send + Sync` [`CancelHandle`] (ideal for `on_cleanup` or UI buttons).
    pub fn cancel_handle(&self) -> CancelHandle {
        self.cancel.clone()
    }

    /// Returns `true` if [`Self::cancel`] was called.
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Returns `true` if the task has completed or been cancelled.
    #[inline]
    pub fn is_finished(&self) -> bool {
        self.cancel.is_finished()
    }

    /// Converts into an RAII guard that cancels the task when dropped.
    pub fn cancel_on_drop(self) -> CancelOnDrop {
        self.cancel.cancel_on_drop()
    }

    /// Non-blocking check for the completed output if the task has already finished.
    pub fn try_take(&self) -> Option<Result<T, TaskCancelled>> {
        if let Some(res) = self.join.result.lock().ok().and_then(|mut g| g.take()) {
            return Some(res);
        }
        if self.cancel.is_cancelled() {
            return Some(Err(TaskCancelled));
        }
        None
    }
}

impl<T> Future for TaskHandle<T> {
    type Output = Result<T, TaskCancelled>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if let Some(res) = self.join.result.lock().ok().and_then(|mut g| g.take()) {
            return Poll::Ready(res);
        }
        if self.cancel.is_cancelled() {
            return Poll::Ready(Err(TaskCancelled));
        }
        if let Ok(mut slot) = self.join.waker.lock() {
            *slot = Some(cx.waker().clone());
        }
        // Re-check after registering waker to close any race with completion/cancellation.
        if let Some(res) = self.join.result.lock().ok().and_then(|mut g| g.take()) {
            return Poll::Ready(res);
        }
        if self.cancel.is_cancelled() {
            return Poll::Ready(Err(TaskCancelled));
        }
        Poll::Pending
    }
}

// =========================================================================
// Local UI-Thread Executor (`!Send` futures + integrated timers)
// =========================================================================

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
    executor_id: u64,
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
        let executor_id = NEXT_EXECUTOR_ID.fetch_add(1, Ordering::Relaxed);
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
        executor_id: u64,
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

            task.queued.store(false, Ordering::Release);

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
    #[allow(clippy::missing_const_for_thread_local)]
    static CURRENT_LOCAL: RefCell<Option<Rc<LocalExecutorInner>>> = const { RefCell::new(None) };
}

fn current_local_inner() -> Rc<LocalExecutorInner> {
    CURRENT_LOCAL.with(|cell| {
        let mut slot = cell.borrow_mut();
        Rc::clone(slot.get_or_insert_with(|| Rc::new(LocalExecutorInner::new(None))))
    })
}

pub(crate) fn current_local_executor_id() -> Option<u64> {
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

fn cancel_current_local_slot(
    executor_id: u64,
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

// =========================================================================
// Runtime-Agnostic Background `Executor` Trait + Lazy Zero-Dep Worker Pools
// =========================================================================

/// Pluggable background async runtime interface (zero mandatory external dependencies).
///
/// Simple apps automatically use the built-in lazy [`ThreadPoolExecutor`]. Applications that rely
/// on ecosystem libraries tied to `tokio` or `smol` can implement this 1-method trait and pass it
/// to `App::new().executor(...)` or [`set_background_executor`].
///
/// ```ignore
/// // Example Tokio adapter (in user crate, zero tokio dep inside iney):
/// struct TokioExecutor(tokio::runtime::Handle);
/// impl iney_runtime::Executor for TokioExecutor {
///     fn spawn(&self, future: Pin<Box<dyn Future<Output = ()> + Send + 'static>>) {
///         self.0.spawn(future);
///     }
///     fn spawn_blocking(&self, job: Box<dyn FnOnce() + Send + 'static>) {
///         self.0.spawn_blocking(job);
///     }
/// }
/// ```
pub trait Executor: Send + Sync + 'static {
    /// Spawns a `Send` future onto this executor.
    fn spawn(&self, future: Pin<Box<dyn Future<Output = ()> + Send + 'static>>);

    /// Runs a blocking CPU or disk closure on a dedicated blocking pool (defaults to built-in pool).
    fn spawn_blocking(&self, job: Box<dyn FnOnce() + Send + 'static>) {
        default_blocking_pool().execute(job);
    }
}

/// Lightweight closure-based [`Executor`] adapter for one-line integration with any runtime.
pub struct FnExecutor<F> {
    spawn_fn: F,
}

impl<F> FnExecutor<F>
where
    F: Fn(Pin<Box<dyn Future<Output = ()> + Send + 'static>>) + Send + Sync + 'static,
{
    pub const fn new(spawn_fn: F) -> Self {
        Self { spawn_fn }
    }
}

impl<F> fmt::Debug for FnExecutor<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FnExecutor").finish_non_exhaustive()
    }
}

impl<F> Executor for FnExecutor<F>
where
    F: Fn(Pin<Box<dyn Future<Output = ()> + Send + 'static>>) + Send + Sync + 'static,
{
    fn spawn(&self, future: Pin<Box<dyn Future<Output = ()> + Send + 'static>>) {
        (self.spawn_fn)(future);
    }
}

// ---- Built-in lazy zero-dependency multi-threaded future executor ----

const TASK_IDLE: u8 = 0;
const TASK_QUEUED: u8 = 1;
const TASK_RUNNING: u8 = 2;
const TASK_RUNNING_NOTIFIED: u8 = 3;
const TASK_COMPLETED: u8 = 4;

struct SendTask {
    future: Mutex<Option<Pin<Box<dyn Future<Output = ()> + Send + 'static>>>>,
    state: AtomicU8,
    queue: Arc<SendQueue>,
}

struct SendQueueState {
    tasks: VecDeque<Arc<SendTask>>,
    shutdown: bool,
}

struct SendQueue {
    state: Mutex<SendQueueState>,
    cond: Condvar,
}

impl SendQueue {
    fn push(&self, task: Arc<SendTask>) {
        if let Ok(mut st) = self.state.lock() {
            if st.shutdown {
                return;
            }
            st.tasks.push_back(task);
            self.cond.notify_one();
        }
    }

    fn pop_blocking(&self) -> Option<Arc<SendTask>> {
        let Ok(mut st) = self.state.lock() else {
            return None;
        };
        loop {
            if let Some(t) = st.tasks.pop_front() {
                return Some(t);
            }
            if st.shutdown {
                return None;
            }
            let Ok(next) = self.cond.wait(st) else {
                return None;
            };
            st = next;
        }
    }

    fn shutdown(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.shutdown = true;
            self.cond.notify_all();
        }
    }
}

impl Wake for SendTask {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        loop {
            match self.state.load(Ordering::Acquire) {
                TASK_IDLE => {
                    if self
                        .state
                        .compare_exchange_weak(
                            TASK_IDLE,
                            TASK_QUEUED,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        self.queue.push(Arc::clone(self));
                        return;
                    }
                }
                TASK_RUNNING => {
                    if self
                        .state
                        .compare_exchange_weak(
                            TASK_RUNNING,
                            TASK_RUNNING_NOTIFIED,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        // Worker currently polling this task will re-enqueue once the future
                        // is returned to `self.future`.
                        return;
                    }
                }
                TASK_QUEUED | TASK_RUNNING_NOTIFIED | TASK_COMPLETED => return,
                _ => unreachable!(),
            }
        }
    }
}

/// Ensures a panicking `poll` marks the task completed rather than leaving it stuck in `RUNNING`.
struct SendPollGuard<'a> {
    state: &'a AtomicU8,
    disarmed: bool,
}

impl Drop for SendPollGuard<'_> {
    fn drop(&mut self) {
        if !self.disarmed {
            self.state.store(TASK_COMPLETED, Ordering::Release);
        }
    }
}

/// Built-in zero-dependency multi-threaded async [`Executor`].
///
/// Workers sleep on a kernel condvar (**0.0% idle CPU**) and shut down cleanly when dropped
/// (draining already-queued work and joining non-self worker threads without leaking threads).
pub struct ThreadPoolExecutor {
    queue: Arc<SendQueue>,
    workers: Mutex<Vec<std::thread::JoinHandle<()>>>,
}

impl fmt::Debug for ThreadPoolExecutor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ThreadPoolExecutor").finish_non_exhaustive()
    }
}

impl ThreadPoolExecutor {
    pub fn new(worker_count: usize) -> Self {
        let count = worker_count.clamp(1, 16);
        let queue = Arc::new(SendQueue {
            state: Mutex::new(SendQueueState {
                tasks: VecDeque::new(),
                shutdown: false,
            }),
            cond: Condvar::new(),
        });
        let mut handles = Vec::with_capacity(count);
        for idx in 0..count {
            let q = Arc::clone(&queue);
            if let Ok(handle) = std::thread::Builder::new()
                .name(format!("iney-async-{idx}"))
                .spawn(move || {
                    while let Some(task) = q.pop_blocking() {
                        if task
                            .state
                            .compare_exchange(
                                TASK_QUEUED,
                                TASK_RUNNING,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_err()
                        {
                            continue;
                        }
                        let mut fut_opt = if let Ok(mut guard) = task.future.lock() {
                            guard.take()
                        } else {
                            task.state.store(TASK_COMPLETED, Ordering::Release);
                            continue;
                        };
                        let Some(mut fut) = fut_opt.take() else {
                            task.state.store(TASK_COMPLETED, Ordering::Release);
                            continue;
                        };
                        let mut poll_guard = SendPollGuard {
                            state: &task.state,
                            disarmed: false,
                        };
                        let waker = Waker::from(Arc::clone(&task));
                        let mut cx = Context::from_waker(&waker);
                        let is_pending = fut.as_mut().poll(&mut cx).is_pending();
                        poll_guard.disarmed = true;
                        drop(poll_guard);
                        if is_pending {
                            // Restore future BEFORE transitioning out of RUNNING so any worker
                            // observing the re-enqueued task is guaranteed to find `Some(fut)`.
                            if let Ok(mut guard) = task.future.lock() {
                                *guard = Some(fut);
                            } else {
                                task.state.store(TASK_COMPLETED, Ordering::Release);
                                continue;
                            }
                            if task
                                .state
                                .compare_exchange(
                                    TASK_RUNNING,
                                    TASK_IDLE,
                                    Ordering::AcqRel,
                                    Ordering::Acquire,
                                )
                                .is_err()
                            {
                                // Woken while polling (`TASK_RUNNING_NOTIFIED`): re-queue immediately.
                                task.state.store(TASK_QUEUED, Ordering::Release);
                                q.push(task);
                            }
                        } else {
                            drop(fut);
                            task.state.store(TASK_COMPLETED, Ordering::Release);
                        }
                    }
                })
            {
                handles.push(handle);
            }
        }
        Self {
            queue,
            workers: Mutex::new(handles),
        }
    }
}

impl Drop for ThreadPoolExecutor {
    fn drop(&mut self) {
        self.queue.shutdown();
        let current = std::thread::current().id();
        let handles: Vec<_> = self
            .workers
            .lock()
            .map(|mut w| std::mem::take(&mut *w))
            .unwrap_or_default();
        for handle in handles {
            // Avoid self-join deadlock when the last `Arc<ThreadPoolExecutor>` drops inside one
            // of its own worker threads; that worker will exit immediately after returning.
            if handle.thread().id() != current {
                let _ = handle.join();
            }
        }
    }
}

impl Executor for ThreadPoolExecutor {
    fn spawn(&self, future: Pin<Box<dyn Future<Output = ()> + Send + 'static>>) {
        let task = Arc::new(SendTask {
            future: Mutex::new(Some(future)),
            state: AtomicU8::new(TASK_QUEUED),
            queue: Arc::clone(&self.queue),
        });
        self.queue.push(task);
    }
}

// ---- Built-in lazy zero-dependency blocking pool ----

struct BlockingPool {
    jobs: Mutex<VecDeque<Box<dyn FnOnce() + Send + 'static>>>,
    cond: Condvar,
}

impl BlockingPool {
    fn execute(&self, job: Box<dyn FnOnce() + Send + 'static>) {
        if let Ok(mut q) = self.jobs.lock() {
            q.push_back(job);
            self.cond.notify_one();
        }
    }
}

fn default_blocking_pool() -> &'static Arc<BlockingPool> {
    static POOL: OnceLock<Arc<BlockingPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        let count = std::thread::available_parallelism()
            .map_or(2, std::num::NonZeroUsize::get)
            .clamp(2, 8);
        let pool = Arc::new(BlockingPool {
            jobs: Mutex::new(VecDeque::new()),
            cond: Condvar::new(),
        });
        for idx in 0..count {
            let p = Arc::clone(&pool);
            let _ = std::thread::Builder::new()
                .name(format!("iney-blocking-{idx}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let Ok(mut q) = p.jobs.lock() else {
                                return;
                            };
                            loop {
                                if let Some(j) = q.pop_front() {
                                    break j;
                                }
                                let Ok(next) = p.cond.wait(q) else {
                                    return;
                                };
                                q = next;
                            }
                        };
                        job();
                    }
                });
        }
        pool
    })
}

fn default_async_executor() -> Arc<dyn Executor> {
    static DEFAULT: OnceLock<Arc<dyn Executor>> = OnceLock::new();
    Arc::clone(DEFAULT.get_or_init(|| {
        let workers = std::thread::available_parallelism()
            .map_or(2, std::num::NonZeroUsize::get)
            .clamp(2, 4);
        Arc::new(ThreadPoolExecutor::new(workers))
    }))
}

static GLOBAL_EXECUTOR: OnceLock<RwLock<Option<Arc<dyn Executor>>>> = OnceLock::new();

fn global_executor_slot() -> &'static RwLock<Option<Arc<dyn Executor>>> {
    GLOBAL_EXECUTOR.get_or_init(|| RwLock::new(None))
}

/// Installs a custom background [`Executor`] (such as Tokio or Smol) for [`spawn`] and [`spawn_blocking`].
pub fn set_background_executor(executor: Arc<dyn Executor>) {
    if let Ok(mut slot) = global_executor_slot().write() {
        *slot = Some(executor);
    }
}

/// Clears any custom background executor, reverting to the built-in lazy [`ThreadPoolExecutor`].
pub fn clear_background_executor() {
    if let Ok(mut slot) = global_executor_slot().write() {
        *slot = None;
    }
}

/// Returns the active background [`Executor`] (custom if configured, otherwise the built-in pool).
pub fn background_executor() -> Arc<dyn Executor> {
    if let Ok(slot) = global_executor_slot().read()
        && let Some(exec) = slot.as_ref()
    {
        return Arc::clone(exec);
    }
    default_async_executor()
}

/// Abortable future wrapper used by [`spawn`] and [`spawn_on`] so [`TaskHandle::cancel`] drops
/// the inner future promptly and delivers `Err(TaskCancelled)` to any awaiter.
struct CancellableFuture<T, F> {
    future: Option<F>,
    cancelled: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    join: Arc<JoinChannel<T>>,
    task_waker: Arc<Mutex<Option<Waker>>>,
}

impl<T: Send + 'static, F: Future<Output = T> + Send + 'static> Future for CancellableFuture<T, F> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        // SAFETY: `future` is structurally pinned inside `CancellableFuture` and never moved out.
        let this = unsafe { self.get_unchecked_mut() };
        if this.cancelled.load(Ordering::Acquire) {
            this.future = None;
            this.finished.store(true, Ordering::Release);
            this.join.complete(Err(TaskCancelled));
            return Poll::Ready(());
        }
        if let Ok(mut tw) = this.task_waker.lock() {
            *tw = Some(cx.waker().clone());
        }
        let Some(fut) = this.future.as_mut() else {
            return Poll::Ready(());
        };
        // SAFETY: `this` is pinned so `&mut *fut` is pinned for the lifetime of `this`.
        match unsafe { Pin::new_unchecked(fut) }.poll(cx) {
            Poll::Ready(out) => {
                this.future = None;
                this.finished.store(true, Ordering::Release);
                if let Ok(mut tw) = this.task_waker.lock() {
                    *tw = None;
                }
                let res = if this.cancelled.load(Ordering::Acquire) {
                    Err(TaskCancelled)
                } else {
                    Ok(out)
                };
                this.join.complete(res);
                Poll::Ready(())
            }
            Poll::Pending => {
                if this.cancelled.load(Ordering::Acquire) {
                    this.future = None;
                    this.finished.store(true, Ordering::Release);
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            }
        }
    }
}

/// Spawns a `Send` async task onto the active background [`Executor`] (built-in pool, Tokio, Smol, etc.).
///
/// The returned [`TaskHandle<T>`] can be `.await`ed directly inside a UI-thread [`spawn_local`] task
/// without polling or blocking the UI event loop.
pub fn spawn<T, F>(fut: F) -> TaskHandle<T>
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let exec = background_executor();
    spawn_on(exec.as_ref(), fut)
}

/// Spawns a `Send` async task onto an explicit [`Executor`] instance.
pub fn spawn_on<T, F>(executor: &dyn Executor, fut: F) -> TaskHandle<T>
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let cancelled = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let join = Arc::new(JoinChannel::<T>::new());
    let task_waker: Arc<Mutex<Option<Waker>>> = Arc::new(Mutex::new(None));

    let wrapped = CancellableFuture {
        future: Some(fut),
        cancelled: Arc::clone(&cancelled),
        finished: Arc::clone(&finished),
        join: Arc::clone(&join),
        task_waker: Arc::clone(&task_waker),
    };
    executor.spawn(Box::pin(wrapped));

    let join_waker_cancel = Arc::clone(&join.waker);
    let cancel = CancelHandle {
        cancelled,
        finished,
        local_slot: None,
        on_cancel: Arc::new(Mutex::new(Some(Box::new(move |_| {
            let w = join_waker_cancel.lock().ok().and_then(|mut g| g.take());
            if let Some(waker) = w {
                waker.wake();
            }
            if let Ok(mut tw) = task_waker.lock()
                && let Some(waker) = tw.take()
            {
                waker.wake();
            }
        })))),
    };

    TaskHandle { join, cancel }
}

/// Runs a heavy synchronous CPU or disk operation on the blocking worker pool and returns a
/// [`TaskHandle<T>`] that can be `.await`ed directly on the UI thread without stalling frames.
pub fn spawn_blocking<T, F>(f: F) -> TaskHandle<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let exec = background_executor();
    let cancelled = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let join = Arc::new(JoinChannel::<T>::new());

    let cancel_bg = Arc::clone(&cancelled);
    let fin_bg = Arc::clone(&finished);
    let join_bg = Arc::clone(&join);

    exec.spawn_blocking(Box::new(move || {
        if cancel_bg.load(Ordering::Acquire) {
            fin_bg.store(true, Ordering::Release);
            join_bg.complete(Err(TaskCancelled));
            return;
        }
        let val = f();
        fin_bg.store(true, Ordering::Release);
        let res = if cancel_bg.load(Ordering::Acquire) {
            Err(TaskCancelled)
        } else {
            Ok(val)
        };
        join_bg.complete(res);
    }));

    let join_waker_cancel = Arc::clone(&join.waker);
    let cancel = CancelHandle {
        cancelled,
        finished,
        local_slot: None,
        on_cancel: Arc::new(Mutex::new(Some(Box::new(move |_| {
            let w = join_waker_cancel.lock().ok().and_then(|mut g| g.take());
            if let Some(waker) = w {
                waker.wake();
            }
        })))),
    };

    TaskHandle { join, cancel }
}
