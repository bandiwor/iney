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

#[test]
fn panicking_pool_task_completes_handle_and_single_worker_survives() {
    let pool = ThreadPoolExecutor::new(1);

    let panic_handle = spawn_on(&pool, async move {
        panic!("intentional test panic inside pool future");
    });

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut panic_result = None;
    while Instant::now() < deadline {
        if let Some(res) = panic_handle.try_take() {
            panic_result = Some(res);
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        panic_result,
        Some(Err(TaskCancelled)),
        "panicking task must resolve TaskHandle explicitly instead of hanging"
    );
    assert!(panic_handle.is_finished());

    // The single worker thread must stay alive and execute subsequent tasks cleanly!
    let next_handle = spawn_on(&pool, async move { 42_u32 });
    let deadline2 = Instant::now() + Duration::from_secs(2);
    let mut next_result = None;
    while Instant::now() < deadline2 {
        if let Some(res) = next_handle.try_take() {
            next_result = Some(res);
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        next_result,
        Some(Ok(42_u32)),
        "subsequent task on 1-worker pool must run after a previous task panicked"
    );
}

#[test]
fn panicking_blocking_task_completes_handle_and_pool_stays_healthy() {
    let panic_handle = super::spawn_blocking::<u32, _>(|| {
        panic!("intentional test panic inside spawn_blocking");
    });

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut panic_result = None;
    while Instant::now() < deadline {
        if let Some(res) = panic_handle.try_take() {
            panic_result = Some(res);
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(panic_result, Some(Err(TaskCancelled)));
    assert!(panic_handle.is_finished());

    let ok_handle = super::spawn_blocking(|| 99_u32);
    let deadline2 = Instant::now() + Duration::from_secs(2);
    let mut ok_result = None;
    while Instant::now() < deadline2 {
        if let Some(res) = ok_handle.try_take() {
            ok_result = Some(res);
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(ok_result, Some(Ok(99_u32)));
}
