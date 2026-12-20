//! Ultra-lightweight event reactor and local async executor for `iney`.
//!
//! - **Linux:** pure-Rust `io_uring` (multishot poll + `IORING_ENTER_EXT_ARG` nanosecond timeouts
//!   + `eventfd` wakeup), with transparent fallback to `epoll` when `io_uring` is restricted.
//! - **Idle CPU:** strictly `0.0%` — sleeps in the kernel until an fd, timer, or cross-thread
//!   `WakerHandle` fires.
//! - **Ecosystem interop:** zero dependency on `tokio`; any external async runtime (`tokio`,
//!   `smol`, thread pools) can bridge into `iney` via `WakerHandle` + `CrossThreadBridge`.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
pub(crate) mod linux;
pub mod stubs;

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

impl WakerHandle {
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

/// Unique timer identifier inside `LocalExecutor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimerId(u64);

struct TimerEntry {
    deadline: Instant,
    id: TimerId,
    waker: Waker,
}

impl PartialEq for TimerEntry {
    fn eq(&self, other: &Self) -> bool {
        self.deadline == other.deadline && self.id == other.id
    }
}
impl Eq for TimerEntry {}

impl PartialOrd for TimerEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TimerEntry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.deadline
            .cmp(&other.deadline)
            .then_with(|| self.id.cmp(&other.id))
    }
}

struct Task {
    future: RefCell<Option<Pin<Box<dyn Future<Output = ()>>>>>,
    queued: Arc<AtomicBool>,
    id: usize,
    generation: u64,
}

struct TaskWaker {
    task_id: usize,
    generation: u64,
    queued: Arc<AtomicBool>,
    ready_queue: Arc<std::sync::Mutex<VecDeque<(usize, u64)>>>,
    reactor_waker: Option<WakerHandle>,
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
            if let Some(w) = &self.reactor_waker {
                w.wake();
            }
        }
    }
}

/// Single-threaded local async executor integrated directly with `Reactor`.
pub struct LocalExecutor {
    tasks: Vec<Option<Rc<Task>>>,
    free_slots: Vec<usize>,
    next_generation: u64,
    ready: Arc<std::sync::Mutex<VecDeque<(usize, u64)>>>,
    timers: RefCell<BinaryHeap<Reverse<TimerEntry>>>,
    next_timer_id: RefCell<u64>,
    reactor_waker: Option<WakerHandle>,
}

impl std::fmt::Debug for LocalExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalExecutor")
            .field("active_tasks", &self.active_task_count())
            .finish()
    }
}

impl LocalExecutor {
    pub fn new(reactor_waker: Option<WakerHandle>) -> Self {
        Self {
            tasks: Vec::new(),
            free_slots: Vec::new(),
            next_generation: 1,
            ready: Arc::new(std::sync::Mutex::new(VecDeque::new())),
            timers: RefCell::new(BinaryHeap::new()),
            next_timer_id: RefCell::new(1),
            reactor_waker,
        }
    }

    pub fn active_task_count(&self) -> usize {
        self.tasks.iter().filter(|t| t.is_some()).count()
    }

    /// Spawns a local `!Send` future onto the UI thread executor.
    pub fn spawn(&mut self, fut: impl Future<Output = ()> + 'static) {
        let id = if let Some(slot) = self.free_slots.pop() {
            slot
        } else {
            let id = self.tasks.len();
            self.tasks.push(None);
            id
        };
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let task = Rc::new(Task {
            future: RefCell::new(Some(Box::pin(fut))),
            queued: Arc::new(AtomicBool::new(true)),
            id,
            generation,
        });
        self.tasks[id] = Some(task);
        if let Ok(mut q) = self.ready.lock() {
            q.push_back((id, generation));
        }
        if let Some(w) = &self.reactor_waker {
            w.wake();
        }
    }

    /// Schedules a timer waker to fire at `deadline`.
    pub fn register_timer(&self, deadline: Instant, waker: Waker) -> TimerId {
        let mut next = self.next_timer_id.borrow_mut();
        let id = TimerId(*next);
        *next += 1;
        self.timers.borrow_mut().push(Reverse(TimerEntry {
            deadline,
            id,
            waker,
        }));
        id
    }

    /// Returns the duration until the next timer fires, or `None` if no timers are pending.
    pub fn next_timeout(&self) -> Option<Duration> {
        let now = Instant::now();
        let timers = self.timers.borrow();
        let next = timers.peek()?.0.deadline;
        Some(next.saturating_duration_since(now))
    }

    /// Fires all expired timers and polls all ready tasks until quiescent (bounded per tick).
    /// Returns the number of tasks polled.
    pub fn tick(&mut self) -> usize {
        const MAX_POLLS_PER_TICK: usize = 4096;
        self.fire_due_timers();
        let mut polled = 0;

        while polled < MAX_POLLS_PER_TICK {
            let next_entry = self.ready.lock().ok().and_then(|mut q| q.pop_front());
            let Some((task_id, generation)) = next_entry else {
                break;
            };
            let Some(task) = self.tasks.get(task_id).and_then(Option::as_ref).cloned() else {
                continue;
            };
            if task.generation != generation {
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
                reactor_waker: self.reactor_waker.clone(),
            }));
            let mut cx = Context::from_waker(&waker);
            polled += 1;

            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(()) => {
                    self.tasks[task_id] = None;
                    self.free_slots.push(task_id);
                }
                Poll::Pending => {
                    *task.future.borrow_mut() = Some(fut);
                }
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
                if top.deadline <= now {
                    if let Some(Reverse(entry)) = heap.pop() {
                        due.push(entry.waker);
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
}
