//! Runtime-agnostic background [`Executor`] trait, built-in zero-dependency worker pools
//! ([`ThreadPoolExecutor`] and blocking pool), and global `spawn` / `spawn_on` / `spawn_blocking`.

use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock, Weak};
use std::task::{Context, Poll, Wake, Waker};

use super::{CancelHandle, JoinChannel, TaskCancelled, TaskHandle};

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
                        let poll_result =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                fut.as_mut().poll(&mut cx)
                            }));
                        poll_guard.disarmed = true;
                        drop(poll_guard);
                        match poll_result {
                            Ok(Poll::Pending) => {
                                // Restore future BEFORE transitioning out of RUNNING so any worker
                                // observing the re-enqueued task is guaranteed to find `Some(fut)`.
                                if let Ok(mut guard) = task.future.lock() {
                                    *guard = Some(fut);
                                } else {
                                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                                        move || drop(fut),
                                    ));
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
                            }
                            Ok(Poll::Ready(())) | Err(_) => {
                                // Drop the completed or panicked future cleanly without killing
                                // the worker thread (`CancellableFuture::drop` guarantees any
                                // awaiting `TaskHandle` resolves cleanly on panic).
                                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                                    move || drop(fut),
                                ));
                                task.state.store(TASK_COMPLETED, Ordering::Release);
                            }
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
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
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
    /// Weak link to the waker slot owned by [`CancelHandle`]'s cancellation callback.
    ///
    /// Holding a [`Weak`] instead of a strong [`Arc`] avoids an `Arc<SendTask>` reference cycle
    /// when a pending task is detached (all handles dropped) and skips storing a waker once
    /// cancellation is no longer reachable.
    task_waker: Weak<Mutex<Option<Waker>>>,
}

impl<T, F> CancellableFuture<T, F> {
    fn clear_task_waker(&self) {
        if let Some(slot) = self.task_waker.upgrade()
            && let Ok(mut tw) = slot.lock()
        {
            *tw = None;
        }
    }
}

impl<T, F> Drop for CancellableFuture<T, F> {
    fn drop(&mut self) {
        self.clear_task_waker();
        // If dropped before completing (e.g. panic during `poll` or executor teardown),
        // mark the task terminated and wake any awaiting `TaskHandle` with `Err(TaskCancelled)`.
        if !self.finished.swap(true, Ordering::AcqRel) {
            self.cancelled.store(true, Ordering::Release);
            self.join.complete(Err(TaskCancelled));
        }
    }
}

impl<T: Send + 'static, F: Future<Output = T> + Send + 'static> Future for CancellableFuture<T, F> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        // SAFETY: `future` is structurally pinned inside `CancellableFuture` and never moved out.
        let this = unsafe { self.get_unchecked_mut() };
        if this.cancelled.load(Ordering::Acquire) {
            this.future = None;
            this.clear_task_waker();
            this.join.complete(Err(TaskCancelled));
            this.finished.store(true, Ordering::Release);
            return Poll::Ready(());
        }
        if let Some(slot) = this.task_waker.upgrade()
            && let Ok(mut tw) = slot.lock()
            && !tw.as_ref().is_some_and(|w| w.will_wake(cx.waker()))
        {
            *tw = Some(cx.waker().clone());
        }
        // Re-check after registering the waker so a concurrent `cancel()` before registration
        // aborts immediately without an unnecessary poll.
        if this.cancelled.load(Ordering::Acquire) {
            this.future = None;
            this.clear_task_waker();
            this.join.complete(Err(TaskCancelled));
            this.finished.store(true, Ordering::Release);
            return Poll::Ready(());
        }
        let Some(fut) = this.future.as_mut() else {
            return Poll::Ready(());
        };
        // SAFETY: `this` is pinned so `&mut *fut` is pinned for the lifetime of `this`.
        match unsafe { Pin::new_unchecked(fut) }.poll(cx) {
            Poll::Ready(out) => {
                this.future = None;
                this.clear_task_waker();
                let res = if this.cancelled.load(Ordering::Acquire) {
                    Err(TaskCancelled)
                } else {
                    Ok(out)
                };
                this.join.complete(res);
                this.finished.store(true, Ordering::Release);
                Poll::Ready(())
            }
            Poll::Pending => {
                if this.cancelled.load(Ordering::Acquire) {
                    this.future = None;
                    this.clear_task_waker();
                    this.join.complete(Err(TaskCancelled));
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
/// The returned [`TaskHandle<T>`] can be `.await`ed directly inside a UI-thread [`super::spawn_local`] task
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
        task_waker: Arc::downgrade(&task_waker),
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
        struct BlockingCompletionGuard<T> {
            cancelled: Arc<AtomicBool>,
            finished: Arc<AtomicBool>,
            join: Arc<JoinChannel<T>>,
        }
        impl<T> Drop for BlockingCompletionGuard<T> {
            fn drop(&mut self) {
                if !self.finished.swap(true, Ordering::AcqRel) {
                    self.cancelled.store(true, Ordering::Release);
                    self.join.complete(Err(TaskCancelled));
                }
            }
        }
        let guard = BlockingCompletionGuard {
            cancelled: Arc::clone(&cancel_bg),
            finished: Arc::clone(&fin_bg),
            join: Arc::clone(&join_bg),
        };
        if cancel_bg.load(Ordering::Acquire) {
            return;
        }
        let val = f();
        let res = if cancel_bg.load(Ordering::Acquire) {
            Err(TaskCancelled)
        } else {
            Ok(val)
        };
        if !fin_bg.swap(true, Ordering::AcqRel) {
            join_bg.complete(res);
        }
        drop(guard);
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
