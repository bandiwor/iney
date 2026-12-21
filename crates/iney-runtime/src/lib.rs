//! Ultra-lightweight event reactor and local async executor for `iney`.
//!
//! - **Linux:** pure-Rust `io_uring` (multishot poll + `IORING_ENTER_EXT_ARG` nanosecond timeouts
//!   + `eventfd` wakeup), with transparent fallback to `epoll` when `io_uring` is restricted.
//! - **Idle CPU:** strictly `0.0%` — sleeps in the kernel until an fd, timer, or cross-thread
//!   `WakerHandle` fires.
//! - **Ecosystem interop:** zero dependency on `tokio`; any external async runtime (`tokio`,
//!   `smol`, thread pools) can bridge into `iney` via `WakerHandle` + `CrossThreadBridge`.

use std::collections::VecDeque;
use std::io;
use std::sync::Arc;
use std::time::Duration;

pub mod executor;
#[cfg(target_os = "linux")]
pub(crate) mod linux;
pub mod stubs;
pub mod timer;

pub use executor::{
    CancelHandle, CancelOnDrop, Executor, FnExecutor, LocalExecutor, LocalExecutorGuard,
    TaskCancelled, TaskHandle, ThreadPoolExecutor, active_local_task_count,
    attach_local_reactor_waker, background_executor, clear_background_executor,
    has_ready_local_tasks, next_local_timeout, reset_local_executor, set_background_executor,
    spawn, spawn_blocking, spawn_local, spawn_on, tick_local,
};
pub use timer::{
    Elapsed, Sleep, Timeout, TimerId, YieldNow, sleep, sleep_until, timeout, yield_now,
};

/// Opaque user token identifying a registered I/O source in the reactor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Token(pub u64);

/// Internal token reserved for the cross-thread wakeup handle.
pub const WAKE_TOKEN: Token = Token(u64::MAX);

/// Readiness interest bitflags for an OS file descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Interest(u8);

impl Interest {
    pub const READABLE: Self = Self(1 << 0);
    pub const WRITABLE: Self = Self(1 << 1);
    pub const BOTH: Self = Self((1 << 0) | (1 << 1));

    #[inline]
    pub const fn is_readable(self) -> bool {
        (self.0 & 1) != 0
    }

    #[inline]
    pub const fn is_writable(self) -> bool {
        (self.0 & 2) != 0
    }
}

/// Readiness event yielded by `Reactor::poll`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub token: Token,
    pub readable: bool,
    pub writable: bool,
    pub error: bool,
    pub hangup: bool,
}

/// Raw OS handle type for I/O registration.
#[cfg(unix)]
pub type RawSource = std::os::fd::RawFd;
#[cfg(not(unix))]
pub type RawSource = isize;

/// Backend engine kind selected at runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReactorKind {
    IoUring,
    Epoll,
    Stub,
}

/// Thread-safe handle that wakes the reactor immediately from any thread.
#[derive(Clone)]
pub struct WakerHandle {
    inner: Arc<dyn WakeBackend>,
}

impl std::fmt::Debug for WakerHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WakerHandle").finish_non_exhaustive()
    }
}

struct CallbackWaker(Arc<dyn Fn() + Send + Sync>);

impl WakeBackend for CallbackWaker {
    fn wake(&self) {
        (self.0)();
    }
}

impl WakerHandle {
    /// Creates a [`WakerHandle`] backed by an arbitrary thread-safe callback (e.g. Win32 `SetEvent`).
    pub fn from_callback(cb: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            inner: Arc::new(CallbackWaker(cb)),
        }
    }

    /// Signals the reactor to wake up immediately. Lock-free and safe from any thread.
    pub fn wake(&self) {
        self.inner.wake();
    }

    /// Converts into an `Arc<dyn Fn() + Send + Sync>` suitable for `iney_reactive::set_wake_callback`.
    pub fn into_callback(self) -> Arc<dyn Fn() + Send + Sync> {
        Arc::new(move || self.wake())
    }
}

pub(crate) trait WakeBackend: Send + Sync {
    fn wake(&self);
}

/// Cross-platform I/O readiness reactor.
pub struct Reactor {
    #[cfg(target_os = "linux")]
    inner: linux::LinuxReactor,
    #[cfg(not(target_os = "linux"))]
    inner: stubs::StubReactor,
}

impl std::fmt::Debug for Reactor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reactor")
            .field("kind", &self.kind())
            .finish()
    }
}

impl Reactor {
    /// Creates the fastest available OS reactor (`io_uring` -> `epoll` on Linux).
    pub fn new() -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        {
            Ok(Self {
                inner: linux::LinuxReactor::new()?,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            Ok(Self {
                inner: stubs::StubReactor::new()?,
            })
        }
    }

    /// Forces `epoll` on Linux (useful for testing fallback parity).
    #[cfg(target_os = "linux")]
    pub fn new_epoll() -> io::Result<Self> {
        Ok(Self {
            inner: linux::LinuxReactor::new_epoll()?,
        })
    }

    pub fn kind(&self) -> ReactorKind {
        self.inner.kind()
    }

    pub fn waker(&self) -> WakerHandle {
        self.inner.waker()
    }

    pub fn register(&mut self, fd: RawSource, token: Token, interest: Interest) -> io::Result<()> {
        self.inner.register(fd, token, interest)
    }

    pub fn modify(&mut self, fd: RawSource, token: Token, interest: Interest) -> io::Result<()> {
        self.inner.modify(fd, token, interest)
    }

    pub fn deregister(&mut self, fd: RawSource, token: Token) -> io::Result<()> {
        self.inner.deregister(fd, token)
    }

    /// Blocks until at least one event arrives, `waker().wake()` is called, or `timeout` elapses.
    /// Returns `true` if the cross-thread waker fired during this wait.
    pub fn poll(&mut self, events: &mut Vec<Event>, timeout: Option<Duration>) -> io::Result<bool> {
        self.inner.poll(events, timeout)
    }
}

/// Zero-dependency bridge enabling any external runtime (e.g. `tokio`, `smol`, worker threads)
/// to push typed messages into `iney`'s UI thread and immediately wake the event loop.
pub struct RuntimeBridge<T: Send + 'static> {
    queue: Arc<std::sync::Mutex<VecDeque<T>>>,
    waker: WakerHandle,
}

impl<T: Send + 'static> Clone for RuntimeBridge<T> {
    fn clone(&self) -> Self {
        Self {
            queue: Arc::clone(&self.queue),
            waker: self.waker.clone(),
        }
    }
}

impl<T: Send + 'static> std::fmt::Debug for RuntimeBridge<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeBridge").finish_non_exhaustive()
    }
}

impl<T: Send + 'static> RuntimeBridge<T> {
    pub fn new(waker: WakerHandle) -> Self {
        Self {
            queue: Arc::new(std::sync::Mutex::new(VecDeque::new())),
            waker,
        }
    }

    /// Sends a value from any background thread / `tokio` task and wakes the UI reactor.
    pub fn send(&self, value: T) {
        if let Ok(mut q) = self.queue.lock() {
            q.push_back(value);
        }
        self.waker.wake();
    }

    /// Drains all queued values on the UI thread.
    pub fn drain(&self, out: &mut Vec<T>) {
        if let Ok(mut q) = self.queue.lock() {
            out.extend(q.drain(..));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    #[test]
    fn reactor_cross_thread_wakeup_works() {
        let mut reactor = Reactor::new().expect("create reactor");
        let waker = reactor.waker();

        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            waker.wake();
        });

        let mut events = Vec::new();
        let start = Instant::now();
        let woke = reactor
            .poll(&mut events, Some(Duration::from_secs(2)))
            .expect("poll");
        assert!(woke, "expected cross-thread wake");
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "reactor waited too long: {:?}",
            start.elapsed()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reactor_pipe_readability_on_io_uring_and_epoll() {
        for use_epoll in [false, true] {
            let mut reactor = if use_epoll {
                Reactor::new_epoll().expect("epoll reactor")
            } else {
                Reactor::new().expect("default reactor")
            };

            let mut fds = [0_i32; 2];
            // SAFETY: valid 2-element pointer passed to pipe2.
            let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) };
            assert_eq!(rc, 0);
            let (read_fd, write_fd) = (fds[0], fds[1]);

            let tok = Token(42);
            reactor
                .register(read_fd, tok, Interest::READABLE)
                .expect("register pipe");

            let byte = 0xAB_u8;
            // SAFETY: valid fd and 1-byte buffer.
            let written = unsafe { libc::write(write_fd, (&raw const byte).cast(), 1) };
            assert_eq!(written, 1);

            let mut events = Vec::new();
            let _ = reactor
                .poll(&mut events, Some(Duration::from_millis(500)))
                .expect("poll");
            assert!(
                events.iter().any(|e| e.token == tok && e.readable),
                "missing readable event on {:?}: {events:?}",
                reactor.kind()
            );

            reactor.deregister(read_fd, tok).expect("deregister");
            // SAFETY: closing owned pipe descriptors.
            unsafe {
                libc::close(read_fd);
                libc::close(write_fd);
            }
        }
    }

    #[test]
    fn local_executor_runs_spawned_tasks() {
        let reactor = Reactor::new().expect("reactor");
        let mut exec = LocalExecutor::new(Some(reactor.waker()));
        let done = Rc::new(Cell::new(false));
        let done_clone = Rc::clone(&done);

        exec.spawn(async move {
            done_clone.set(true);
        });

        assert_eq!(exec.active_task_count(), 1);
        let polled = exec.tick();
        assert_eq!(polled, 1);
        assert!(done.get());
        assert_eq!(exec.active_task_count(), 0);
    }

    #[test]
    fn runtime_bridge_delivers_cross_thread_messages() {
        let mut reactor = Reactor::new().expect("reactor");
        let bridge = RuntimeBridge::<&'static str>::new(reactor.waker());
        let sender = bridge.clone();

        std::thread::spawn(move || {
            sender.send("hello-from-tokio-or-worker");
        })
        .join()
        .expect("join");

        let mut events = Vec::new();
        let woke = reactor
            .poll(&mut events, Some(Duration::from_millis(500)))
            .expect("poll");
        assert!(woke);

        let mut msgs = Vec::new();
        bridge.drain(&mut msgs);
        assert_eq!(msgs, vec!["hello-from-tokio-or-worker"]);
    }

    #[test]
    fn spawn_local_cancellation_and_async_timers_work_without_idle_spin() {
        struct DropFlag(Rc<Cell<bool>>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }

        let mut reactor = Reactor::new().expect("reactor");
        let mut exec = LocalExecutor::new(Some(reactor.waker()));
        let _guard = exec.enter();

        // 1. Cancelled task drops its future immediately and clears timers cleanly.
        let dropped = Rc::new(Cell::new(false));
        let d_clone = Rc::clone(&dropped);
        let ran_after_sleep = Rc::new(Cell::new(false));
        let r_clone = Rc::clone(&ran_after_sleep);
        let handle = spawn_local(async move {
            let _flag = DropFlag(d_clone);
            sleep(Duration::from_secs(60)).await;
            r_clone.set(true);
        });
        assert_eq!(exec.tick(), 1);
        assert!(exec.next_timeout().is_some());
        handle.cancel();
        assert!(
            dropped.get(),
            "cancelled local task must drop future promptly"
        );
        assert!(!ran_after_sleep.get());
        assert!(
            exec.next_timeout().is_none(),
            "cancelled timer must not schedule spurious reactor wakeups"
        );

        // 2. Real sleep wakes reactor on deadline with zero polling loop.
        let woke_done = Rc::new(Cell::new(false));
        let w_clone = Rc::clone(&woke_done);
        let _h2 = spawn_local(async move {
            sleep(Duration::from_millis(12)).await;
            w_clone.set(true);
        });
        exec.tick();
        assert!(!woke_done.get());
        let mut events = Vec::new();
        let wait = exec.next_timeout().expect("pending timer");
        reactor
            .poll(&mut events, Some(wait + Duration::from_millis(5)))
            .expect("poll");
        exec.tick();
        assert!(woke_done.get());
    }

    #[test]
    fn spawn_blocking_and_pluggable_executor_bridge_seamlessly_to_local_await() {
        let mut reactor = Reactor::new().expect("reactor");
        let mut exec = LocalExecutor::new(Some(reactor.waker()));
        let _guard = exec.enter();

        // 1. UI-thread task awaits `spawn_blocking` and `spawn` seamlessly via reactor waker!
        let result = Rc::new(Cell::new(0_i32));
        let r_out = Rc::clone(&result);
        let _handle = spawn_local(async move {
            let a = spawn_blocking(|| 20 + 1).await.expect("blocking ok");
            let b = spawn(async move {
                sleep(Duration::from_millis(5)).await;
                21
            })
            .await
            .expect("spawn ok");
            r_out.set(a + b);
        });

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut events = Vec::new();
        while result.get() == 0 && Instant::now() < deadline {
            exec.tick();
            if result.get() != 0 {
                break;
            }
            let _ = reactor.poll(&mut events, Some(Duration::from_millis(50)));
        }
        assert_eq!(result.get(), 42);

        // 2. Custom `Executor` implementation (`FnExecutor`) intercepts `spawn_on`.
        let spawned_hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = Arc::clone(&spawned_hits);
        let custom = FnExecutor::new(move |fut| {
            hits_cb.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                let pool = ThreadPoolExecutor::new(1);
                pool.spawn(fut);
            });
        });
        let h = spawn_on(&custom, async { 7_u32 });
        let deadline2 = Instant::now() + Duration::from_secs(2);
        while !h.is_finished() && Instant::now() < deadline2 {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(spawned_hits.load(Ordering::SeqCst), 1);
        assert_eq!(h.try_take(), Some(Ok(7)));
    }

    #[test]
    fn cancel_handle_respects_executor_ownership_and_works_cross_thread() {
        let mut a = LocalExecutor::new(None);
        let mut b = LocalExecutor::new(None);
        let aa = a.spawn(std::future::pending::<()>());
        let bb = b.spawn(async { 42_u32 });

        // Cancelling task `aa` while inside executor `b` must never touch `bb` in `b`.
        {
            let _g = b.enter();
            aa.cancel();
        }
        b.tick();
        a.tick();
        assert_eq!(b.active_task_count(), 0);
        assert_eq!(a.active_task_count(), 0);
        assert_eq!(bb.try_take(), Some(Ok(42)));
        assert!(aa.is_cancelled());

        // Sending a `CancelHandle` to another thread wakes the owning reactor & cancels cleanly.
        let mut reactor = Reactor::new().expect("reactor");
        let mut exec = LocalExecutor::new(Some(reactor.waker()));
        let task = exec.spawn(std::future::pending::<()>());
        let cancel = task.cancel_handle();
        exec.tick();
        assert_eq!(exec.active_task_count(), 1);

        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            cancel.cancel();
        });
        let mut events = Vec::new();
        let woke = reactor
            .poll(&mut events, Some(Duration::from_secs(2)))
            .expect("poll");
        canceller.join().expect("join canceller");
        assert!(woke);
        exec.tick();
        assert_eq!(exec.active_task_count(), 0);
        assert!(task.is_cancelled());
    }

    #[test]
    fn thread_pool_wake_during_poll_and_yield_now_stress_never_lose_wakes() {
        use std::sync::mpsc;

        let pool = Arc::new(ThreadPoolExecutor::new(2));
        let p = Arc::clone(&pool);
        let (tx, rx) = mpsc::channel();
        let (tx2, rx2) = mpsc::channel();
        let mut first = true;
        let mut tx = Some(tx);
        let mut tx2 = Some(tx2);

        let task = spawn_on(
            &*pool,
            std::future::poll_fn(move |cx| {
                if first {
                    first = false;
                    cx.waker().wake_by_ref();
                    let ping = tx.take().expect("tx");
                    p.spawn(Box::pin(async move {
                        let _ = ping.send(());
                    }));
                    rx.recv_timeout(Duration::from_secs(2)).expect("sync ping");
                    let _ = tx2.take().expect("tx2").send(());
                    std::task::Poll::Pending
                } else {
                    std::task::Poll::Ready(42_u32)
                }
            }),
        );

        rx2.recv_timeout(Duration::from_secs(3))
            .expect("first poll done");
        let deadline = Instant::now() + Duration::from_secs(2);
        while !task.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(task.try_take(), Some(Ok(42)));

        // Stress test: 64 concurrent tasks each yielding 32 times on a 4-worker pool.
        let stress_pool = ThreadPoolExecutor::new(4);
        let completed = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::with_capacity(64);
        for _ in 0..64 {
            let done = Arc::clone(&completed);
            handles.push(spawn_on(&stress_pool, async move {
                for _ in 0..32 {
                    yield_now().await;
                }
                done.fetch_add(1, Ordering::SeqCst);
            }));
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while completed.load(Ordering::SeqCst) < 64 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(completed.load(Ordering::SeqCst), 64);
        for h in handles {
            assert_eq!(h.try_take(), Some(Ok(())));
        }
    }

    #[test]
    fn sleep_wakes_latest_waker_when_repolled() {
        use std::future::Future as _;
        use std::task::{Context, Wake, Waker};

        struct CountWaker(AtomicUsize);
        impl Wake for CountWaker {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        let mut ex = LocalExecutor::new(None);
        let _g = ex.enter();
        let mut timer = Box::pin(sleep(Duration::from_millis(25)));
        let first = Arc::new(CountWaker(AtomicUsize::new(0)));
        let latest = Arc::new(CountWaker(AtomicUsize::new(0)));

        for w in [&first, &latest] {
            let waker = Waker::from(Arc::clone(w));
            assert!(
                timer
                    .as_mut()
                    .poll(&mut Context::from_waker(&waker))
                    .is_pending()
            );
        }
        std::thread::sleep(Duration::from_millis(45));
        ex.tick();
        assert_eq!(first.0.load(Ordering::SeqCst), 0);
        assert_eq!(latest.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn thread_pool_drop_shuts_down_workers_including_self_drop() {
        use std::sync::mpsc;

        // 1. Dropping a pool from outside joins and exits all worker threads cleanly.
        #[cfg(target_os = "linux")]
        let count_async_threads = || {
            std::fs::read_dir("/proc/self/task")
                .expect("read /proc/self/task")
                .flatten()
                .filter(|e| {
                    std::fs::read_to_string(e.path().join("comm"))
                        .unwrap_or_default()
                        .starts_with("iney-async-")
                })
                .count()
        };

        // Ensure the lazy global executor (if used by parallel tests) is already initialized
        // before sampling `/proc/self/task` so parallel test threads cannot skew `before`.
        let _ = background_executor();

        #[cfg(target_os = "linux")]
        let before = count_async_threads();

        for _ in 0..3 {
            let pool = ThreadPoolExecutor::new(2);
            let (tx, rx) = mpsc::channel();
            pool.spawn(Box::pin(async move {
                let _ = tx.send(());
            }));
            rx.recv_timeout(Duration::from_secs(2)).expect("task ran");
            drop(pool);
        }

        // 2. Dropping the last `Arc<ThreadPoolExecutor>` from inside its own worker never deadlocks.
        let self_pool = Arc::new(ThreadPoolExecutor::new(2));
        let moved_pool = Arc::clone(&self_pool);
        let (tx, rx) = mpsc::channel();
        self_pool.spawn(Box::pin(async move {
            let _ = tx.send(());
            drop(moved_pool);
        }));
        drop(self_pool);
        rx.recv_timeout(Duration::from_secs(2))
            .expect("self-drop task ran");

        #[cfg(target_os = "linux")]
        {
            let deadline = Instant::now() + Duration::from_secs(2);
            while count_async_threads() > before && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            let after = count_async_threads();
            assert!(
                after <= before,
                "pool drop leaked async worker threads: before={before}, after={after}"
            );
        }
    }
}
