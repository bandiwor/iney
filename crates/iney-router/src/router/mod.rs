//! History stack, route table, navigation guards, redirects, persistence snapshots, and `TypedRouter`.

mod guards;
mod navigation;
#[cfg(test)]
mod tests;
mod typed;
mod types;

use std::fmt;
use std::future::Future;
use std::sync::{Arc, RwLock};

use crate::pattern::{DeepLinkPolicy, RouteLocation, RouteParams, RoutePattern, normalize_path};

pub use typed::{TypedRoute, TypedRouter};
pub use types::{
    AsyncBeforeGuard, BeforeGuard, GuardDecision, GuardFuture, NavDirection, NavOutcome, RouteDef,
    RouteMatch, RouterSnapshot,
};

use types::{RouterCore, trim_history_window};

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
                guard.async_nav_seq = guard.async_nav_seq.wrapping_add(1);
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
        let Some(loc) = self.parse_deep_link(uri) else {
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

    fn parse_deep_link(&self, uri: &str) -> Option<RouteLocation> {
        let policy = self
            .core
            .read()
            .expect("router lock poisoned")
            .deep_link_policy
            .clone();
        policy.parse_allowed(uri)
    }

    #[cfg_attr(
        not(feature = "reactive"),
        allow(unused_variables, clippy::unused_self)
    )]
    fn set_navigating(&self, navigating: bool) {
        #[cfg(feature = "reactive")]
        self.navigating_sig.set(navigating);
    }

    #[cfg_attr(
        not(feature = "reactive"),
        allow(unused_variables, clippy::unused_self, clippy::needless_pass_by_value)
    )]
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
