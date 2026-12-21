//! Synchronous and asynchronous navigation guard evaluation and in-flight tracking.

use crate::pattern::RouteLocation;

use super::{GuardDecision, Router};

pub(super) struct NavigatingGuard<'a> {
    router: &'a Router,
}

impl Drop for NavigatingGuard<'_> {
    fn drop(&mut self) {
        self.router.end_async_nav();
    }
}

impl Router {
    pub(super) fn begin_async_nav(&self) -> (u64, NavigatingGuard<'_>) {
        let my_seq = {
            let mut guard = self.core.write().expect("router lock poisoned");
            guard.async_nav_seq = guard.async_nav_seq.wrapping_add(1);
            guard.in_flight_async = guard.in_flight_async.saturating_add(1);
            guard.async_nav_seq
        };
        self.set_navigating(true);
        (my_seq, NavigatingGuard { router: self })
    }

    pub(super) fn begin_async_go(
        &self,
        delta: isize,
    ) -> Option<(usize, RouteLocation, u64, NavigatingGuard<'_>)> {
        let (target_idx, target_loc, my_seq) = {
            let mut guard = self.core.write().expect("router lock poisoned");
            let target_idx = guard.index.checked_add_signed(delta)?;
            let target_loc = guard.history.get(target_idx)?.clone();
            guard.async_nav_seq = guard.async_nav_seq.wrapping_add(1);
            guard.in_flight_async = guard.in_flight_async.saturating_add(1);
            (target_idx, target_loc, guard.async_nav_seq)
        };
        self.set_navigating(true);
        Some((
            target_idx,
            target_loc,
            my_seq,
            NavigatingGuard { router: self },
        ))
    }

    fn end_async_nav(&self) {
        let still_navigating = {
            let mut guard = self.core.write().expect("router lock poisoned");
            guard.in_flight_async = guard.in_flight_async.saturating_sub(1);
            guard.in_flight_async > 0
        };
        self.set_navigating(still_navigating);
    }

    pub(super) async fn evaluate_guards_async(
        &self,
        initial_target: &RouteLocation,
        my_seq: u64,
    ) -> Option<RouteLocation> {
        const MAX_REDIRECTS: usize = 8;
        let (from, sync_guards, async_guards) = {
            let guard = self.core.read().expect("router lock poisoned");
            (
                guard.history[guard.index].clone(),
                guard.guards.clone(),
                guard.async_guards.clone(),
            )
        };

        let mut target = initial_target.clone();
        for _ in 0..MAX_REDIRECTS {
            let mut redirected = false;
            for g in &sync_guards {
                match g(&from, &target) {
                    GuardDecision::Allow => {}
                    GuardDecision::Cancel => return None,
                    GuardDecision::Redirect(next) => {
                        if next != target {
                            target = next;
                            redirected = true;
                            break;
                        }
                    }
                }
            }
            if redirected {
                continue;
            }
            for ag in &async_guards {
                if self
                    .core
                    .read()
                    .expect("router lock poisoned")
                    .async_nav_seq
                    != my_seq
                {
                    return None;
                }
                match ag(from.clone(), target.clone()).await {
                    GuardDecision::Allow => {}
                    GuardDecision::Cancel => return None,
                    GuardDecision::Redirect(next) => {
                        if next != target {
                            target = next;
                            redirected = true;
                            break;
                        }
                    }
                }
            }
            if self
                .core
                .read()
                .expect("router lock poisoned")
                .async_nav_seq
                != my_seq
            {
                return None;
            }
            if !redirected {
                return Some(target);
            }
        }
        None
    }

    pub(super) fn evaluate_guards(&self, initial_target: &RouteLocation) -> Option<RouteLocation> {
        const MAX_REDIRECTS: usize = 8;
        let (from, guards) = {
            let guard = self.core.read().expect("router lock poisoned");
            (guard.history[guard.index].clone(), guard.guards.clone())
        };

        let mut target = initial_target.clone();
        for _ in 0..MAX_REDIRECTS {
            let mut redirected = false;
            for g in &guards {
                match g(&from, &target) {
                    GuardDecision::Allow => {}
                    GuardDecision::Cancel => return None,
                    GuardDecision::Redirect(next) => {
                        if next != target {
                            target = next;
                            redirected = true;
                            break;
                        }
                    }
                }
            }
            if !redirected {
                return Some(target);
            }
        }
        None
    }
}
