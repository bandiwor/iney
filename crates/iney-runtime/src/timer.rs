//! Zero-idle-CPU async timers (`sleep`, `sleep_until`, `timeout`, `yield_now`) backed by
//! `LocalExecutor` + `Reactor` on the UI thread and a lazy timer thread on background executors.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fmt;
use std::future::Future;
use std::num::NonZeroU64;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use crate::executor::{current_local_executor_id, register_local_timer};

/// Unique timer identifier inside `LocalExecutor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimerId(pub(crate) u64);

/// Shared state between a [`Sleep`] future and its registered timer entry, allowing waker updates
/// and cancellation in place without re-pushing onto the timer heap.
pub(crate) struct TimerSlot {
    pub(crate) cancelled: AtomicBool,
    pub(crate) waker: Mutex<Option<Waker>>,
}

impl TimerSlot {
    pub(crate) fn new(waker: Option<Waker>) -> Self {
        Self {
            cancelled: AtomicBool::new(false),
            waker: Mutex::new(waker),
        }
    }

    pub(crate) fn update_waker(&self, waker: &Waker) {
        if let Ok(mut guard) = self.waker.lock() {
            let needs_replace = guard
                .as_ref()
                .is_none_or(|existing| !existing.will_wake(waker));
            if needs_replace {
                *guard = Some(waker.clone());
            }
        }
    }

    pub(crate) fn take_waker(&self) -> Option<Waker> {
        self.waker.lock().ok().and_then(|mut g| g.take())
    }
}

pub(crate) struct TimerEntry {
    pub(crate) deadline: Instant,
    pub(crate) id: TimerId,
    pub(crate) slot: Arc<TimerSlot>,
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

/// Sentinel `registered_target` for the background timer thread (`local_executor_id >= 2`).
const BG_TIMER_TARGET: NonZeroU64 = NonZeroU64::MIN;

/// Future returned by [`sleep`] and [`sleep_until`].
///
/// On the UI thread this integrates directly with `LocalExecutor` and `Reactor::poll` (0 extra threads,
/// exact `io_uring` / `epoll_pwait2` nanosecond timeouts, 0.0% idle CPU). On background `Executor`
/// threads it falls back transparently to a single lazily spawned timer thread.
pub struct Sleep {
    deadline: Instant,
    /// `None` = not registered yet, `Some(BG_TIMER_TARGET)` (`1`) = background timer driver,
    /// `Some(id)` (`>= 2`) = local executor `id` (`Option<NonZeroU64>` = `8 B` vs `16 B`).
    registered_target: Option<NonZeroU64>,
    slot: Arc<TimerSlot>,
}

const _: () = {
    assert!(size_of::<Sleep>() == size_of::<Instant>() + 16);
};

impl fmt::Debug for Sleep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sleep")
            .field("deadline", &self.deadline)
            .field("registered", &self.registered_target.is_some())
            .finish_non_exhaustive()
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        self.slot.cancelled.store(true, Ordering::Release);
    }
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if Instant::now() >= self.deadline {
            self.slot.cancelled.store(true, Ordering::Release);
            return Poll::Ready(());
        }
        let target = current_local_executor_id().unwrap_or(BG_TIMER_TARGET);
        if self.registered_target == Some(target) {
            // Update waker in place on the existing timer entry without changing deadline.
            self.slot.update_waker(cx.waker());
        } else {
            // Either first poll or migrated to a different executor: cancel any prior registration
            // and register a fresh slot on the current executor/driver keeping the same deadline.
            if self.registered_target.is_some() {
                self.slot.cancelled.store(true, Ordering::Release);
                self.slot = Arc::new(TimerSlot::new(Some(cx.waker().clone())));
            } else {
                self.slot.update_waker(cx.waker());
            }
            if target != BG_TIMER_TARGET
                && register_local_timer(self.deadline, Arc::clone(&self.slot))
            {
                self.registered_target = Some(target);
            } else {
                global_bg_timers().register(self.deadline, Arc::clone(&self.slot));
                self.registered_target = Some(BG_TIMER_TARGET);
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
        registered_target: None,
        slot: Arc::new(TimerSlot::new(None)),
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
    fn register(&self, deadline: Instant, slot: Arc<TimerSlot>) {
        let id = TimerId(self.next_id.fetch_add(1, Ordering::Relaxed));
        if let Ok(mut heap) = self.state.lock() {
            let earlier = heap
                .peek()
                .is_none_or(|Reverse(top)| deadline < top.deadline);
            heap.push(Reverse(TimerEntry { deadline, id, slot }));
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
                            if top.slot.cancelled.load(Ordering::Acquire) {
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
                                        && !e.slot.cancelled.load(Ordering::Acquire)
                                        && let Some(w) = e.slot.take_waker()
                                    {
                                        due.push(w);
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
