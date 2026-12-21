//! Regression tests for router guard ordering and history/signal synchronization.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use iney_runtime::{LocalExecutor, Reactor, sleep};

use super::{GuardDecision, NavOutcome, Router};

#[test]
fn self_redirect_guard_does_not_bypass_subsequent_sync_or_async_guards() {
    #[cfg(feature = "reactive")]
    iney_reactive::reset_runtime();

    let router = Router::new("/");
    // Guard 1 returns a self-redirect; Guard 2 cancels. Guard 2 MUST still run.
    router.before_each(|_from, to| GuardDecision::Redirect(to.clone()));
    router.before_each(|_from, to| {
        if to.path == "/blocked" {
            GuardDecision::Cancel
        } else {
            GuardDecision::Allow
        }
    });

    assert_eq!(router.push("/blocked"), NavOutcome::Blocked);
    assert_eq!(router.location().path, "/");
    assert_eq!(
        router.push("/allowed"),
        NavOutcome::Committed(crate::RouteLocation::new("/allowed"))
    );

    // Verify the same invariant across sync self-redirect + async cancel guard.
    let async_router = Router::new("/");
    async_router.before_each(|_from, to| GuardDecision::Redirect(to.clone()));
    async_router.before_each_async(|_from, to| async move {
        sleep(Duration::from_millis(2)).await;
        if to.path == "/secret" {
            GuardDecision::Cancel
        } else {
            GuardDecision::Allow
        }
    });

    let mut reactor = Reactor::new().expect("reactor");
    let mut exec = LocalExecutor::new(Some(reactor.waker()));
    let mut events = Vec::new();
    let out = Rc::new(RefCell::new(None::<NavOutcome>));
    let out_cap = Rc::clone(&out);
    let r = async_router.clone();
    let _h = exec.spawn(async move {
        *out_cap.borrow_mut() = Some(r.push_async("/secret").await);
    });
    let start = Instant::now();
    while out.borrow().is_none() && start.elapsed() < Duration::from_secs(2) {
        let _ = exec.tick();
        if out.borrow().is_some() {
            break;
        }
        let _ = reactor.poll(
            &mut events,
            exec.next_timeout().or(Some(Duration::from_millis(5))),
        );
    }
    assert_eq!(out.borrow().clone(), Some(NavOutcome::Blocked));
    assert_eq!(async_router.location().path, "/");
}

#[test]
fn max_history_trim_invalidates_in_flight_go_async_without_signal_desync() {
    #[cfg(feature = "reactive")]
    iney_reactive::reset_runtime();

    let router = Router::new("/a");
    router.push("/b");
    router.push("/c");
    router.before_each_async(|_from, _to| async {
        sleep(Duration::from_millis(15)).await;
        GuardDecision::Allow
    });

    let mut reactor = Reactor::new().expect("reactor");
    let mut exec = LocalExecutor::new(Some(reactor.waker()));
    let mut events = Vec::new();
    let out = Rc::new(RefCell::new(None::<NavOutcome>));
    let out_cap = Rc::clone(&out);
    let r = router.clone();
    let _h = exec.spawn(async move {
        *out_cap.borrow_mut() = Some(r.back_async().await);
    });

    // Start `back_async()` so it awaits the guard, then trim history to 1 (dropping `/a` and `/b`).
    let _ = exec.tick();
    assert!(router.navigating());
    router.max_history(1);

    let start = Instant::now();
    while out.borrow().is_none() && start.elapsed() < Duration::from_secs(2) {
        let _ = exec.tick();
        if out.borrow().is_some() {
            break;
        }
        let _ = reactor.poll(
            &mut events,
            exec.next_timeout().or(Some(Duration::from_millis(5))),
        );
    }
    assert_eq!(out.borrow().clone(), Some(NavOutcome::Blocked));
    assert_eq!(router.location().path, "/c");
    assert_eq!(router.location_untracked().path, "/c");
    assert!(!router.navigating());
}
