//! Core router data structures, guard types, history snapshots, and window trimming.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::pattern::{DeepLinkPolicy, RouteLocation, RouteParams, RoutePattern};

/// Direction of the most recent navigation (drives directional slide/fade UI transitions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NavDirection {
    #[default]
    Initial,
    Forward,
    Back,
    Replace,
}

/// Decision returned by a navigation guard before committing a route transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardDecision {
    /// Proceed with the requested navigation.
    Allow,
    /// Abort navigation and stay on the current route.
    Cancel,
    /// Redirect to a different location (e.g. `/login?next=/admin`).
    Redirect(RouteLocation),
}

/// Guard callback inspected before every navigation (`from`, `to`).
pub type BeforeGuard = Arc<dyn Fn(&RouteLocation, &RouteLocation) -> GuardDecision + Send + Sync>;

/// Boxed future returned by an asynchronous navigation guard.
pub type GuardFuture = Pin<Box<dyn Future<Output = GuardDecision> + Send + 'static>>;

/// Async navigation guard inspected before asynchronous transitions (`from`, `to`).
pub type AsyncBeforeGuard = Arc<dyn Fn(RouteLocation, RouteLocation) -> GuardFuture + Send + Sync>;

/// Outcome of calling `push` / `replace` / `back` / `forward`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavOutcome {
    Committed(RouteLocation),
    Blocked,
    NoOp,
}

/// Registered route definition inside a [`super::Router`].
#[derive(Debug, Clone)]
pub struct RouteDef {
    pub id: String,
    pub pattern: RoutePattern,
    pub title: Option<String>,
}

/// Result of matching a [`RouteLocation`] against the registered route table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteMatch {
    pub id: String,
    pub location: RouteLocation,
    pub params: RouteParams,
    pub title: Option<String>,
}

/// Serializable snapshot of router history for persisting across restarts (e.g. via `iney-storage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouterSnapshot {
    pub entries: Vec<String>,
    pub index: usize,
}

pub(super) struct RouterCore {
    pub(super) routes: Vec<RouteDef>,
    pub(super) fallback_id: Option<String>,
    pub(super) guards: Vec<BeforeGuard>,
    pub(super) async_guards: Vec<AsyncBeforeGuard>,
    pub(super) deep_link_policy: DeepLinkPolicy,
    pub(super) history: Vec<RouteLocation>,
    pub(super) index: usize,
    pub(super) max_history: usize,
    pub(super) last_direction: NavDirection,
    pub(super) nav_seq: u64,
    pub(super) async_nav_seq: u64,
    pub(super) in_flight_async: usize,
}

impl fmt::Debug for RouterCore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RouterCore")
            .field("routes", &self.routes.len())
            .field("index", &self.index)
            .field("history_len", &self.history.len())
            .field("last_direction", &self.last_direction)
            .finish_non_exhaustive()
    }
}

/// Trims `entries` to at most `max_hist` items while preserving `entries[*index]`.
/// Returns `true` if `entries` was modified.
pub(super) fn trim_history_window(
    entries: &mut Vec<RouteLocation>,
    index: &mut usize,
    max_hist: usize,
) -> bool {
    let cap = max_hist.max(1);
    if entries.len() <= cap {
        return false;
    }
    let raw_idx = (*index).min(entries.len() - 1);
    let start = if raw_idx + 1 >= cap {
        (raw_idx + 1 - cap).min(entries.len() - cap)
    } else {
        0
    };
    let end = (start + cap).min(entries.len());
    entries.drain(end..);
    entries.drain(..start);
    *index = raw_idx - start;
    true
}
