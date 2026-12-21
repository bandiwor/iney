//! Synchronous and asynchronous history transitions, resets, and snapshot persistence.

use crate::pattern::RouteLocation;

use super::types::trim_history_window;
use super::{NavDirection, NavOutcome, Router, RouterSnapshot};

impl Router {
    /// Pushes a new route onto the history stack (truncating any forward entries).
    pub fn push(&self, target: impl Into<RouteLocation>) -> NavOutcome {
        let target_loc = target.into();
        let Some(resolved) = self.evaluate_guards(&target_loc) else {
            return NavOutcome::Blocked;
        };

        let (loc_out, dir, seq, can_b, can_f) = {
            let mut guard = self.core.write().expect("router lock poisoned");
            guard.async_nav_seq = guard.async_nav_seq.wrapping_add(1);
            if guard.history[guard.index] == resolved {
                return NavOutcome::NoOp;
            }
            let next_len = guard.index + 1;
            guard.history.truncate(next_len);
            guard.history.push(resolved.clone());
            if guard.history.len() > guard.max_history {
                let overflow = guard.history.len() - guard.max_history;
                guard.history.drain(0..overflow);
            }
            guard.index = guard.history.len() - 1;
            guard.last_direction = NavDirection::Forward;
            guard.nav_seq = guard.nav_seq.wrapping_add(1);
            (
                resolved,
                guard.last_direction,
                guard.nav_seq,
                guard.index > 0,
                false,
            )
        };
        self.sync_signals(loc_out.clone(), dir, seq, can_b, can_f);
        NavOutcome::Committed(loc_out)
    }

    /// Asynchronously pushes a new route after running both sync and async navigation guards.
    ///
    /// Stale-navigation safe: if another navigation starts before this one completes, this
    /// transition aborts cleanly and returns [`NavOutcome::Blocked`].
    pub async fn push_async(&self, target: impl Into<RouteLocation>) -> NavOutcome {
        let target_loc = target.into();
        let (my_seq, _guard) = self.begin_async_nav();
        let Some(resolved) = self.evaluate_guards_async(&target_loc, my_seq).await else {
            return NavOutcome::Blocked;
        };

        let (loc_out, dir, seq, can_b, can_f) = {
            let mut guard = self.core.write().expect("router lock poisoned");
            if guard.async_nav_seq != my_seq {
                return NavOutcome::Blocked;
            }
            if guard.history[guard.index] == resolved {
                return NavOutcome::NoOp;
            }
            let next_len = guard.index + 1;
            guard.history.truncate(next_len);
            guard.history.push(resolved.clone());
            if guard.history.len() > guard.max_history {
                let overflow = guard.history.len() - guard.max_history;
                guard.history.drain(0..overflow);
            }
            guard.index = guard.history.len() - 1;
            guard.last_direction = NavDirection::Forward;
            guard.nav_seq = guard.nav_seq.wrapping_add(1);
            (
                resolved,
                guard.last_direction,
                guard.nav_seq,
                guard.index > 0,
                false,
            )
        };
        self.sync_signals(loc_out.clone(), dir, seq, can_b, can_f);
        NavOutcome::Committed(loc_out)
    }

    /// Replaces the current history entry without growing the stack.
    pub fn replace(&self, target: impl Into<RouteLocation>) -> NavOutcome {
        let target_loc = target.into();
        let Some(resolved) = self.evaluate_guards(&target_loc) else {
            return NavOutcome::Blocked;
        };
        self.commit_replace_resolved(resolved)
    }

    fn commit_replace_resolved(&self, resolved: RouteLocation) -> NavOutcome {
        let (loc_out, dir, seq, can_b, can_f) = {
            let mut guard = self.core.write().expect("router lock poisoned");
            guard.async_nav_seq = guard.async_nav_seq.wrapping_add(1);
            let idx = guard.index;
            if guard.history[idx] == resolved {
                return NavOutcome::NoOp;
            }
            guard.history[idx] = resolved.clone();
            guard.last_direction = NavDirection::Replace;
            guard.nav_seq = guard.nav_seq.wrapping_add(1);
            (
                resolved,
                guard.last_direction,
                guard.nav_seq,
                idx > 0,
                idx + 1 < guard.history.len(),
            )
        };
        self.sync_signals(loc_out.clone(), dir, seq, can_b, can_f);
        NavOutcome::Committed(loc_out)
    }

    /// Asynchronously replaces the current history entry after running sync and async guards.
    pub async fn replace_async(&self, target: impl Into<RouteLocation>) -> NavOutcome {
        let target_loc = target.into();
        let (my_seq, _guard) = self.begin_async_nav();
        let Some(resolved) = self.evaluate_guards_async(&target_loc, my_seq).await else {
            return NavOutcome::Blocked;
        };

        let (loc_out, dir, seq, can_b, can_f) = {
            let mut guard = self.core.write().expect("router lock poisoned");
            if guard.async_nav_seq != my_seq {
                return NavOutcome::Blocked;
            }
            let idx = guard.index;
            if guard.history[idx] == resolved {
                return NavOutcome::NoOp;
            }
            guard.history[idx] = resolved.clone();
            guard.last_direction = NavDirection::Replace;
            guard.nav_seq = guard.nav_seq.wrapping_add(1);
            (
                resolved,
                guard.last_direction,
                guard.nav_seq,
                idx > 0,
                idx + 1 < guard.history.len(),
            )
        };
        self.sync_signals(loc_out.clone(), dir, seq, can_b, can_f);
        NavOutcome::Committed(loc_out)
    }

    /// Navigates one step backward in history.
    pub fn back(&self) -> NavOutcome {
        self.go(-1)
    }

    /// Navigates one step forward in history.
    pub fn forward(&self) -> NavOutcome {
        self.go(1)
    }

    /// Asynchronously navigates one step backward in history.
    pub async fn back_async(&self) -> NavOutcome {
        self.go_async(-1).await
    }

    /// Asynchronously navigates one step forward in history.
    pub async fn forward_async(&self) -> NavOutcome {
        self.go_async(1).await
    }

    /// Asynchronously moves `delta` steps in history after running sync and async guards.
    pub async fn go_async(&self, delta: isize) -> NavOutcome {
        if delta == 0 {
            return NavOutcome::NoOp;
        }
        let Some((target_idx, target_loc, my_seq, _guard)) = self.begin_async_go(delta) else {
            return NavOutcome::NoOp;
        };

        let Some(resolved) = self.evaluate_guards_async(&target_loc, my_seq).await else {
            return NavOutcome::Blocked;
        };

        let dir = if resolved != target_loc {
            NavDirection::Replace
        } else if delta < 0 {
            NavDirection::Back
        } else {
            NavDirection::Forward
        };
        let (seq, can_b, can_f) = {
            let mut guard = self.core.write().expect("router lock poisoned");
            if guard.async_nav_seq != my_seq {
                return NavOutcome::Blocked;
            }
            if resolved == target_loc {
                guard.index = target_idx.min(guard.history.len().saturating_sub(1));
            } else {
                let idx = guard.index;
                if guard.history[idx] == resolved {
                    return NavOutcome::NoOp;
                }
                guard.history[idx] = resolved.clone();
            }
            guard.last_direction = dir;
            guard.nav_seq = guard.nav_seq.wrapping_add(1);
            (
                guard.nav_seq,
                guard.index > 0,
                guard.index + 1 < guard.history.len(),
            )
        };
        self.sync_signals(resolved.clone(), dir, seq, can_b, can_f);
        NavOutcome::Committed(resolved)
    }

    /// Moves `delta` steps in history (negative = back, positive = forward).
    pub fn go(&self, delta: isize) -> NavOutcome {
        if delta == 0 {
            return NavOutcome::NoOp;
        }
        let target_opt = {
            let guard = self.core.read().expect("router lock poisoned");
            let seq = guard.nav_seq;
            guard
                .index
                .checked_add_signed(delta)
                .and_then(|idx| guard.history.get(idx).cloned().map(|loc| (idx, loc, seq)))
        };
        let Some((target_idx, target_loc, seq_before)) = target_opt else {
            return NavOutcome::NoOp;
        };

        let Some(resolved) = self.evaluate_guards(&target_loc) else {
            return NavOutcome::Blocked;
        };

        // If a guard redirected us during back/forward, commit the already-approved target
        // directly without re-running the entire guard chain a second time.
        if resolved != target_loc {
            return self.commit_replace_resolved(resolved);
        }

        let dir = if delta < 0 {
            NavDirection::Back
        } else {
            NavDirection::Forward
        };
        let (seq, can_b, can_f) = {
            let mut guard = self.core.write().expect("router lock poisoned");
            if guard.nav_seq != seq_before || guard.history.get(target_idx) != Some(&resolved) {
                return NavOutcome::Blocked;
            }
            guard.async_nav_seq = guard.async_nav_seq.wrapping_add(1);
            guard.index = target_idx;
            guard.last_direction = dir;
            guard.nav_seq = guard.nav_seq.wrapping_add(1);
            (
                guard.nav_seq,
                guard.index > 0,
                guard.index + 1 < guard.history.len(),
            )
        };
        self.sync_signals(resolved.clone(), dir, seq, can_b, can_f);
        NavOutcome::Committed(resolved)
    }

    /// Resets the entire history stack to a single fresh location (e.g. on logout).
    pub fn reset(&self, loc: impl Into<RouteLocation>) {
        let loc = loc.into();
        let seq = {
            let mut guard = self.core.write().expect("router lock poisoned");
            guard.async_nav_seq = guard.async_nav_seq.wrapping_add(1);
            guard.history.clear();
            guard.history.push(loc.clone());
            guard.index = 0;
            guard.last_direction = NavDirection::Replace;
            guard.nav_seq = guard.nav_seq.wrapping_add(1);
            guard.nav_seq
        };
        self.sync_signals(loc, NavDirection::Replace, seq, false, false);
    }

    /// Captures a serializable history snapshot (pair with `iney-storage` to persist across restarts).
    pub fn snapshot(&self) -> RouterSnapshot {
        let guard = self.core.read().expect("router lock poisoned");
        RouterSnapshot {
            entries: guard
                .history
                .iter()
                .map(RouteLocation::to_uri_string)
                .collect(),
            index: guard.index,
        }
    }

    /// Restores history state from a previously saved [`RouterSnapshot`], respecting `max_history`
    /// while preserving the active entry.
    pub fn restore(&self, snap: &RouterSnapshot) {
        if snap.entries.is_empty() {
            return;
        }
        let mut parsed: Vec<RouteLocation> = snap
            .entries
            .iter()
            .map(|s| RouteLocation::parse(s))
            .collect();
        let mut idx = snap.index.min(parsed.len() - 1);
        let (active, can_b, can_f, seq) = {
            let mut guard = self.core.write().expect("router lock poisoned");
            guard.async_nav_seq = guard.async_nav_seq.wrapping_add(1);
            let max_hist = guard.max_history.max(1);
            let _ = trim_history_window(&mut parsed, &mut idx, max_hist);
            let active = parsed[idx].clone();
            let can_b = idx > 0;
            let can_f = idx + 1 < parsed.len();
            guard.history = parsed;
            guard.index = idx;
            guard.last_direction = NavDirection::Initial;
            guard.nav_seq = guard.nav_seq.wrapping_add(1);
            (active, can_b, can_f, guard.nav_seq)
        };
        self.sync_signals(active, NavDirection::Initial, seq, can_b, can_f);
    }
}
