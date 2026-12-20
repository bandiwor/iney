//! History stack, route table, navigation guards, redirects, persistence snapshots, and `TypedRouter`.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};

use crate::pattern::{DeepLinkPolicy, RouteLocation, RouteParams, RoutePattern, normalize_path};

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

/// Registered route definition inside a [`Router`].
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

struct RouterCore {
    routes: Vec<RouteDef>,
    fallback_id: Option<String>,
    guards: Vec<BeforeGuard>,
    async_guards: Vec<AsyncBeforeGuard>,
    deep_link_policy: DeepLinkPolicy,
    history: Vec<RouteLocation>,
    index: usize,
    max_history: usize,
    last_direction: NavDirection,
    nav_seq: u64,
    async_nav_seq: u64,
    in_flight_async: usize,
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

/// Reactive, history-backed navigation router supporting dynamic params, wildcards, deep links,
/// navigation guards, redirects, and history snapshots.
#[derive(Clone)]
pub struct Router {
    core: Arc<RwLock<RouterCore>>,
    #[cfg(feature = "reactive")]
    location_sig: iney_reactive::Signal<RouteLocation>,
    #[cfg(feature = "reactive")]
    direction_sig: iney_reactive::Signal<NavDirection>,
    #[cfg(feature = "reactive")]
    nav_seq_sig: iney_reactive::Signal<u64>,
    #[cfg(feature = "reactive")]
    can_back_sig: iney_reactive::Signal<bool>,
    #[cfg(feature = "reactive")]
    can_forward_sig: iney_reactive::Signal<bool>,
    #[cfg(feature = "reactive")]
    navigating_sig: iney_reactive::Signal<bool>,
}

impl fmt::Debug for Router {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let guard = self.core.read().expect("router lock poisoned");
        f.debug_struct("Router")
            .field("current", &guard.history[guard.index])
            .field("history_len", &guard.history.len())
            .field("index", &guard.index)
            .finish_non_exhaustive()
    }
}

impl Router {
    /// Creates a new router initialized at `initial` (e.g. `"/"` or `"/home"`).
    pub fn new(initial: impl Into<RouteLocation>) -> Self {
        let initial_loc = initial.into();
        let core = RouterCore {
            routes: Vec::new(),
            fallback_id: None,
            guards: Vec::new(),
            async_guards: Vec::new(),
            deep_link_policy: DeepLinkPolicy::default(),
            history: vec![initial_loc.clone()],
            index: 0,
            max_history: 128,
            last_direction: NavDirection::Initial,
            nav_seq: 0,
            async_nav_seq: 0,
            in_flight_async: 0,
        };
        Self {
            core: Arc::new(RwLock::new(core)),
            #[cfg(feature = "reactive")]
            location_sig: iney_reactive::create_signal(initial_loc),
            #[cfg(feature = "reactive")]
            direction_sig: iney_reactive::create_signal(NavDirection::Initial),
            #[cfg(feature = "reactive")]
            nav_seq_sig: iney_reactive::create_signal(0),
            #[cfg(feature = "reactive")]
            can_back_sig: iney_reactive::create_signal(false),
            #[cfg(feature = "reactive")]
            can_forward_sig: iney_reactive::create_signal(false),
            #[cfg(feature = "reactive")]
            navigating_sig: iney_reactive::create_signal(false),
        }
    }

    /// Registers a named route pattern (e.g. `router.route("chat", "/chat/:id")`).
    pub fn route(&self, id: impl Into<String>, pattern: &str) -> &Self {
        self.route_with_title(id, pattern, None)
    }

    /// Registers a named route pattern with an optional display title.
    pub fn route_with_title(
        &self,
        id: impl Into<String>,
        pattern: &str,
        title: Option<String>,
    ) -> &Self {
        let mut guard = self.core.write().expect("router lock poisoned");
        guard.routes.push(RouteDef {
            id: id.into(),
            pattern: RoutePattern::compile(pattern),
            title,
        });
        // Keep more specific routes ahead of generic `:param` / `*wildcard` patterns.
        guard
            .routes
            .sort_by_key(|a| std::cmp::Reverse(a.pattern.specificity()));
        self
    }

    /// Sets the fallback route ID returned when no registered pattern matches (e.g. `"not_found"`).
    pub fn fallback(&self, id: impl Into<String>) -> &Self {
        self.core.write().expect("router lock poisoned").fallback_id = Some(id.into());
        self
    }

    /// Caps the maximum retained history depth (default `128`).
    ///
    /// Applied immediately: if existing history exceeds `max.max(1)`, entries are trimmed around
    /// the current active entry and reactive history flags (`can_back`, `can_forward`, `nav_seq`)
    /// are updated in sync.
    pub fn max_history(&self, max: usize) -> &Self {
        let trimmed = {
            let mut guard = self.core.write().expect("router lock poisoned");
            let cap = max.max(1);
            guard.max_history = cap;
            let mut idx = guard.index;
            if trim_history_window(&mut guard.history, &mut idx, cap) {
                guard.index = idx;
                guard.nav_seq = guard.nav_seq.wrapping_add(1);
                let can_b = guard.index > 0;
                let can_f = guard.index + 1 < guard.history.len();
                Some((guard.nav_seq, can_b, can_f))
            } else {
                None
            }
        };
        #[cfg(feature = "reactive")]
        if let Some((seq, can_b, can_f)) = trimmed {
            iney_reactive::batch(|| {
                self.can_back_sig.set(can_b);
                self.can_forward_sig.set(can_f);
                self.nav_seq_sig.set(seq);
            });
        }
        #[cfg(not(feature = "reactive"))]
        let _ = trimmed;
        self
    }

    /// Attaches a navigation guard invoked before every transition.
    pub fn before_each(
        &self,
        guard_fn: impl Fn(&RouteLocation, &RouteLocation) -> GuardDecision + Send + Sync + 'static,
    ) -> &Self {
        self.core
            .write()
            .expect("router lock poisoned")
            .guards
            .push(Arc::new(guard_fn));
        self
    }

    /// Attaches an asynchronous navigation guard invoked by [`Self::push_async`],
    /// [`Self::replace_async`], [`Self::go_async`], [`Self::back_async`], and [`Self::forward_async`].
    ///
    /// Useful for async auth checks, permission verification, or preloading route data before
    /// committing a transition.
    pub fn before_each_async<F, Fut>(&self, guard_fn: F) -> &Self
    where
        F: Fn(RouteLocation, RouteLocation) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = GuardDecision> + Send + 'static,
    {
        self.core
            .write()
            .expect("router lock poisoned")
            .async_guards
            .push(Arc::new(move |from, to| Box::pin(guard_fn(from, to))));
        self
    }

    /// Configures the [`DeepLinkPolicy`] enforced by [`Self::open_url`].
    pub fn set_deep_link_policy(&self, policy: DeepLinkPolicy) -> &Self {
        self.core
            .write()
            .expect("router lock poisoned")
            .deep_link_policy = policy;
        self
    }

    /// Validates an external deep-link URI against the active [`DeepLinkPolicy`] and navigates to
    /// it if permitted, returning [`NavOutcome::Blocked`] for disallowed schemes or hosts.
    pub fn open_url(&self, uri: &str) -> NavOutcome {
        let policy = self
            .core
            .read()
            .expect("router lock poisoned")
            .deep_link_policy
            .clone();
        let Some(loc) = policy.parse_allowed(uri) else {
            return NavOutcome::Blocked;
        };
        self.push(loc)
    }

    /// Returns `true` while an asynchronous navigation guard is currently pending
    /// (reactively tracked when `feature = "reactive"` is enabled).
    pub fn navigating(&self) -> bool {
        #[cfg(feature = "reactive")]
        {
            self.navigating_sig.get()
        }
        #[cfg(not(feature = "reactive"))]
        {
            self.core
                .read()
                .expect("router lock poisoned")
                .in_flight_async
                > 0
        }
    }

    /// Current active location (reactively tracked when `feature = "reactive"` is enabled).
    pub fn location(&self) -> RouteLocation {
        #[cfg(feature = "reactive")]
        {
            self.location_sig.get()
        }
        #[cfg(not(feature = "reactive"))]
        {
            let guard = self.core.read().expect("router lock poisoned");
            guard.history[guard.index].clone()
        }
    }

    /// Current active location without subscribing reactive scopes.
    pub fn location_untracked(&self) -> RouteLocation {
        let guard = self.core.read().expect("router lock poisoned");
        guard.history[guard.index].clone()
    }

    /// Last navigation direction (reactively tracked when `feature = "reactive"` is enabled).
    pub fn direction(&self) -> NavDirection {
        #[cfg(feature = "reactive")]
        {
            self.direction_sig.get()
        }
        #[cfg(not(feature = "reactive"))]
        {
            self.core
                .read()
                .expect("router lock poisoned")
                .last_direction
        }
    }

    /// Monotonically increasing navigation counter (useful for triggering transitions).
    pub fn nav_seq(&self) -> u64 {
        #[cfg(feature = "reactive")]
        {
            self.nav_seq_sig.get()
        }
        #[cfg(not(feature = "reactive"))]
        {
            self.core.read().expect("router lock poisoned").nav_seq
        }
    }

    #[cfg(feature = "reactive")]
    pub const fn location_signal(&self) -> iney_reactive::Signal<RouteLocation> {
        self.location_sig
    }

    pub fn can_back(&self) -> bool {
        #[cfg(feature = "reactive")]
        {
            self.can_back_sig.get()
        }
        #[cfg(not(feature = "reactive"))]
        {
            self.core.read().expect("router lock poisoned").index > 0
        }
    }

    pub fn can_forward(&self) -> bool {
        #[cfg(feature = "reactive")]
        {
            self.can_forward_sig.get()
        }
        #[cfg(not(feature = "reactive"))]
        {
            let g = self.core.read().expect("router lock poisoned");
            g.index + 1 < g.history.len()
        }
    }

    pub fn history_len(&self) -> usize {
        self.core
            .read()
            .expect("router lock poisoned")
            .history
            .len()
    }

    /// Returns `true` if the active path equals `path` exactly (reactively tracked).
    pub fn is_active(&self, path: &str) -> bool {
        self.location().path == normalize_path(path)
    }

    /// Returns `true` if the active path equals or starts with `prefix` segment-wise.
    pub fn is_prefix(&self, prefix: &str) -> bool {
        let cur = self.location().path;
        let p = normalize_path(prefix);
        if p == "/" {
            return cur == "/";
        }
        cur == p
            || cur
                .strip_prefix(&p)
                .is_some_and(|rest| rest.starts_with('/'))
    }

    /// Matches the current active location against registered routes (reactively tracked).
    pub fn current_match(&self) -> Option<RouteMatch> {
        let loc = self.location();
        self.match_location(&loc)
    }

    /// Matches an arbitrary [`RouteLocation`] against registered routes (and fallback if set).
    pub fn match_location(&self, loc: &RouteLocation) -> Option<RouteMatch> {
        let guard = self.core.read().expect("router lock poisoned");
        for def in &guard.routes {
            if let Some(params) = def.pattern.matches(&loc.path) {
                return Some(RouteMatch {
                    id: def.id.clone(),
                    location: loc.clone(),
                    params,
                    title: def.title.clone(),
                });
            }
        }
        guard.fallback_id.as_ref().map(|fid| RouteMatch {
            id: fid.clone(),
            location: loc.clone(),
            params: RouteParams::new(),
            title: None,
        })
    }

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
        let target_opt = {
            let guard = self.core.read().expect("router lock poisoned");
            guard
                .index
                .checked_add_signed(delta)
                .and_then(|idx| guard.history.get(idx).cloned().map(|loc| (idx, loc)))
        };
        let Some((target_idx, target_loc)) = target_opt else {
            return NavOutcome::NoOp;
        };

        let (my_seq, _guard) = self.begin_async_nav();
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
            guard
                .index
                .checked_add_signed(delta)
                .and_then(|idx| guard.history.get(idx).cloned().map(|loc| (idx, loc)))
        };
        let Some((target_idx, target_loc)) = target_opt else {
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
            guard.async_nav_seq = guard.async_nav_seq.wrapping_add(1);
            guard.index = target_idx.min(guard.history.len().saturating_sub(1));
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

    fn begin_async_nav(&self) -> (u64, NavigatingGuard<'_>) {
        let my_seq = {
            let mut guard = self.core.write().expect("router lock poisoned");
            guard.async_nav_seq = guard.async_nav_seq.wrapping_add(1);
            guard.in_flight_async = guard.in_flight_async.saturating_add(1);
            guard.async_nav_seq
        };
        #[cfg(feature = "reactive")]
        self.navigating_sig.set(true);
        (my_seq, NavigatingGuard { router: self })
    }

    fn end_async_nav(&self) {
        let still_navigating = {
            let mut guard = self.core.write().expect("router lock poisoned");
            guard.in_flight_async = guard.in_flight_async.saturating_sub(1);
            guard.in_flight_async > 0
        };
        #[cfg(feature = "reactive")]
        self.navigating_sig.set(still_navigating);
        #[cfg(not(feature = "reactive"))]
        let _ = still_navigating;
    }

    async fn evaluate_guards_async(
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
                        if next == target {
                            return Some(target);
                        }
                        target = next;
                        redirected = true;
                        break;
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
                        if next == target {
                            return Some(target);
                        }
                        target = next;
                        redirected = true;
                        break;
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

    fn evaluate_guards(&self, initial_target: &RouteLocation) -> Option<RouteLocation> {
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
                        if next == target {
                            return Some(target);
                        }
                        target = next;
                        redirected = true;
                        break;
                    }
                }
            }
            if !redirected {
                return Some(target);
            }
        }
        None
    }

    #[allow(unused_variables)]
    fn sync_signals(
        &self,
        loc: RouteLocation,
        dir: NavDirection,
        seq: u64,
        can_b: bool,
        can_f: bool,
    ) {
        #[cfg(feature = "reactive")]
        {
            iney_reactive::batch(|| {
                self.direction_sig.set(dir);
                self.can_back_sig.set(can_b);
                self.can_forward_sig.set(can_f);
                self.location_sig.set(loc);
                self.nav_seq_sig.set(seq);
            });
        }
    }
}

struct NavigatingGuard<'a> {
    router: &'a Router,
}

impl Drop for NavigatingGuard<'_> {
    fn drop(&mut self) {
        self.router.end_async_nav();
    }
}

/// Trait implemented by user-defined enum routes for compile-time type-safe navigation + deep links.
pub trait TypedRoute: Clone + PartialEq + Sized + 'static {
    /// Converts this typed route into a canonical [`RouteLocation`] URL.
    fn to_location(&self) -> RouteLocation;
    /// Parses a [`RouteLocation`] (including deep links) back into a typed route.
    fn from_location(location: &RouteLocation) -> Option<Self>;
}

/// Strongly-typed wrapper over [`Router`] for enum-based screens (`enum AppRoute { ... }`).
#[derive(Debug, Clone)]
pub struct TypedRouter<R: TypedRoute> {
    inner: Router,
    fallback: R,
}

impl<R: TypedRoute> TypedRouter<R> {
    pub fn new(initial: R) -> Self {
        let loc = initial.to_location();
        Self {
            inner: Router::new(loc),
            fallback: initial,
        }
    }

    pub fn with_fallback(mut self, fallback: R) -> Self {
        self.fallback = fallback;
        self
    }

    /// Configures the [`DeepLinkPolicy`] enforced by [`Self::open_url`].
    pub fn with_deep_link_policy(self, policy: DeepLinkPolicy) -> Self {
        self.inner.set_deep_link_policy(policy);
        self
    }

    pub const fn raw(&self) -> &Router {
        &self.inner
    }

    pub fn current(&self) -> R {
        let loc = self.inner.location();
        R::from_location(&loc).unwrap_or_else(|| self.fallback.clone())
    }

    pub fn push(&self, route: &R) -> NavOutcome {
        self.inner.push(route.to_location())
    }

    pub async fn push_async(&self, route: &R) -> NavOutcome {
        self.inner.push_async(route.to_location()).await
    }

    pub fn replace(&self, route: &R) -> NavOutcome {
        self.inner.replace(route.to_location())
    }

    pub async fn replace_async(&self, route: &R) -> NavOutcome {
        self.inner.replace_async(route.to_location()).await
    }

    pub fn navigating(&self) -> bool {
        self.inner.navigating()
    }

    /// Opens an external deep link string (e.g. `"iney://chat/42?tab=media"`), validating it
    /// against the configured [`DeepLinkPolicy`] and returning [`NavOutcome::Blocked`] when rejected.
    pub fn open_url(&self, uri: &str) -> NavOutcome {
        let policy = self
            .inner
            .core
            .read()
            .expect("router lock poisoned")
            .deep_link_policy
            .clone();
        let Some(loc) = policy.parse_allowed(uri) else {
            return NavOutcome::Blocked;
        };
        if let Some(parsed) = R::from_location(&loc) {
            self.inner.push(parsed.to_location())
        } else {
            self.inner.push(self.fallback.to_location())
        }
    }

    pub fn back(&self) -> NavOutcome {
        self.inner.back()
    }

    pub async fn back_async(&self) -> NavOutcome {
        self.inner.back_async().await
    }

    pub fn forward(&self) -> NavOutcome {
        self.inner.forward()
    }

    pub async fn forward_async(&self) -> NavOutcome {
        self.inner.forward_async().await
    }

    pub fn can_back(&self) -> bool {
        self.inner.can_back()
    }

    pub fn can_forward(&self) -> bool {
        self.inner.can_forward()
    }

    pub fn direction(&self) -> NavDirection {
        self.inner.direction()
    }

    pub fn snapshot(&self) -> RouterSnapshot {
        self.inner.snapshot()
    }

    pub fn restore(&self, snap: &RouterSnapshot) {
        self.inner.restore(snap);
    }
}

/// Trims `entries` to at most `max_hist` items while preserving `entries[*index]`.
/// Returns `true` if `entries` was modified.
fn trim_history_window(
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
