use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;
use std::time::{Duration, Instant};

use super::{TaskCancelled, ThreadPoolExecutor, spawn_on};

struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[test]
fn detached_pending_pool_task_does_not_leak_reference_cycle() {
    let pool = ThreadPoolExecutor::new(1);
    let polled = Arc::new(AtomicBool::new(false));
    let dropped = Arc::new(AtomicBool::new(false));

    let polled_bg = Arc::clone(&polled);
    let flag = DropFlag(Arc::clone(&dropped));
    let handle = spawn_on(
        &pool,
        std::future::poll_fn(move |_cx| {
            let _ = &flag;
            polled_bg.store(true, Ordering::Release);
            Poll::<()>::Pending
        }),
    );

    let deadline = Instant::now() + Duration::from_secs(2);
    while !polled.load(Ordering::Acquire) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(polled.load(Ordering::Acquire));

    // Detach the task without cancelling, then shut down the pool. Because `CancellableFuture`
    // only holds a `Weak` to `task_waker`, dropping `handle` breaks any `Arc<SendTask>` cycle.
    drop(handle);
    drop(pool);

    let drop_deadline = Instant::now() + Duration::from_secs(2);
    while !dropped.load(Ordering::Acquire) && Instant::now() < drop_deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        dropped.load(Ordering::Acquire),
        "detached pending task must drop cleanly without leaking an Arc<SendTask> cycle"
    );
}

#[test]
fn cancelled_pool_task_drops_future_promptly_and_reports_cancelled() {
    let pool = ThreadPoolExecutor::new(1);
    let polled = Arc::new(AtomicBool::new(false));
    let dropped = Arc::new(AtomicBool::new(false));

    let polled_bg = Arc::clone(&polled);
    let flag = DropFlag(Arc::clone(&dropped));
    let handle = spawn_on(
        &pool,
        std::future::poll_fn(move |_cx| {
            let _ = &flag;
            polled_bg.store(true, Ordering::Release);
            Poll::<u32>::Pending
        }),
    );

    let deadline = Instant::now() + Duration::from_secs(2);
    while !polled.load(Ordering::Acquire) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(polled.load(Ordering::Acquire));

    handle.cancel();

    let drop_deadline = Instant::now() + Duration::from_secs(2);
    while !dropped.load(Ordering::Acquire) && Instant::now() < drop_deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(dropped.load(Ordering::Acquire));
    assert_eq!(handle.try_take(), Some(Err(TaskCancelled)));
}
