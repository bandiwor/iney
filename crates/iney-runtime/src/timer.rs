//! Zero-idle-CPU async timers (`sleep`, `sleep_until`, `timeout`, `yield_now`) backed by
//! `LocalExecutor` + `Reactor` on the UI thread and a lazy timer thread on background executors.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use crate::executor::register_local_timer;

/// Unique timer identifier inside `LocalExecutor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimerId(pub(crate) u64);

pub(crate) struct TimerEntry {
    pub(crate) deadline: Instant,
    pub(crate) id: TimerId,
    pub(crate) waker: Waker,
    pub(crate) cancelled: Arc<AtomicBool>,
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

/// Error returned by [`timeout`] when the inner future did not complete in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elapsed;

impl fmt::Display for Elapsed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("deadline has elapsed")
    }
}

impl std::error::Error for Elapsed {}

/// Future returned by [`sleep`] and [`sleep_until`].
///
/// On the UI thread this integrates directly with `LocalExecutor` and `Reactor::poll` (0 extra threads,
/// exact `io_uring` / `epoll_pwait2` nanosecond timeouts, 0.0% idle CPU). On background `Executor`
/// threads it falls back transparently to a single lazily spawned timer thread.
pub struct Sleep {
    deadline: Instant,
    registered: bool,
    cancelled: Arc<AtomicBool>,
}

impl fmt::Debug for Sleep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sleep")
            .field("deadline", &self.deadline)
            .field("registered", &self.registered)
            .finish_non_exhaustive()
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if Instant::now() >= self.deadline {
            return Poll::Ready(());
        }
        if !self.registered {
            self.registered = true;
            let cancel = Arc::clone(&self.cancelled);
            if !register_local_timer(self.deadline, cx.waker().clone(), Arc::clone(&cancel)) {
                global_bg_timers().register(self.deadline, cx.waker().clone(), cancel);
            }
        }
        Poll::Pending
    }
}

/// Sleeps asynchronously for `duration` without blocking the current thread.
pub fn sleep(duration: Duration) -> Sleep {
    sleep_until(Instant::now() + duration)
}

/// Sleeps asynchronously until `deadline` without blocking the current thread.
pub fn sleep_until(deadline: Instant) -> Sleep {
    Sleep {
        deadline,
        registered: false,
        cancelled: Arc::new(AtomicBool::new(false)),
    }
}

/// Future returned by [`yield_now`], yielding execution once to let other ready tasks run.
#[derive(Debug, Default)]
pub struct YieldNow {
    yielded: bool,
}

impl Future for YieldNow {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if self.yielded {
            Poll::Ready(())
        } else {
            self.yielded = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

/// Cooperatively yields once back to the executor.
pub const fn yield_now() -> YieldNow {
    YieldNow { yielded: false }
}

/// Future returned by [`timeout`].
pub struct Timeout<F> {
    future: F,
    sleep: Sleep,
}

impl<F> fmt::Debug for Timeout<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Timeout")
            .field("sleep", &self.sleep)
            .finish_non_exhaustive()
    }
}

impl<F: Future> Future for Timeout<F> {
    type Output = Result<F::Output, Elapsed>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // SAFETY: structural pinning of `future` and `sleep` (`Timeout` is never moved after pinning).
        let (future, sleep) = unsafe {
            let this = self.get_unchecked_mut();
            (
                Pin::new_unchecked(&mut this.future),
                Pin::new_unchecked(&mut this.sleep),
            )
        };
        if let Poll::Ready(val) = future.poll(cx) {
            return Poll::Ready(Ok(val));
        }
        if sleep.poll(cx).is_ready() {
            return Poll::Ready(Err(Elapsed));
        }
        Poll::Pending
    }
}

/// Awaits `future`, failing with [`Elapsed`] if it does not finish within `duration`.
pub fn timeout<F: Future>(duration: Duration, future: F) -> Timeout<F> {
    Timeout {
        future,
        sleep: sleep(duration),
    }
}

// =========================================================================
// Lazy single-thread timer driver for background `Executor` tasks
// =========================================================================

struct BgTimerDriver {
    state: Mutex<BinaryHeap<Reverse<TimerEntry>>>,
    cond: Condvar,
    next_id: AtomicU64,
}

impl BgTimerDriver {
    fn register(&self, deadline: Instant, waker: Waker, cancelled: Arc<AtomicBool>) {
        let id = TimerId(self.next_id.fetch_add(1, Ordering::Relaxed));
        if let Ok(mut heap) = self.state.lock() {
            let earlier = heap
                .peek()
                .is_none_or(|Reverse(top)| deadline < top.deadline);
            heap.push(Reverse(TimerEntry {
                deadline,
                id,
                waker,
                cancelled,
            }));
            if earlier {
                self.cond.notify_one();
            }
        }
    }
}

fn global_bg_timers() -> &'static Arc<BgTimerDriver> {
    static DRIVER: OnceLock<Arc<BgTimerDriver>> = OnceLock::new();
    DRIVER.get_or_init(|| {
        let driver = Arc::new(BgTimerDriver {
            state: Mutex::new(BinaryHeap::new()),
            cond: Condvar::new(),
            next_id: AtomicU64::new(1),
        });
        let bg = Arc::clone(&driver);
        let _ = std::thread::Builder::new()
            .name("iney-bg-timer".into())
            .spawn(move || {
                let mut due = Vec::new();
                loop {
                    due.clear();
                    let Ok(mut heap) = bg.state.lock() else {
                        return;
                    };
                    loop {
                        while let Some(Reverse(top)) = heap.peek() {
                            if top.cancelled.load(Ordering::Acquire) {
                                let _ = heap.pop();
                            } else {
                                break;
                            }
                        }
                        let Some(Reverse(top)) = heap.peek() else {
                            let Ok(g) = bg.cond.wait(heap) else {
                                return;
                            };
                            heap = g;
                            continue;
                        };
                        let now = Instant::now();
                        if top.deadline <= now {
                            while let Some(Reverse(entry)) = heap.peek() {
                                if entry.deadline <= now {
                                    if let Some(Reverse(e)) = heap.pop()
                                        && !e.cancelled.load(Ordering::Acquire)
                                    {
                                        due.push(e.waker);
                                    }
                                } else {
                                    break;
                                }
                            }
                            break;
                        }
                        let wait_dur = top.deadline.saturating_duration_since(now);
                        let Ok((g, _)) = bg.cond.wait_timeout(heap, wait_dur) else {
                            return;
                        };
                        heap = g;
                    }
                    drop(heap);
                    for w in due.drain(..) {
                        w.wake();
                    }
                }
            });
        driver
    })
}
