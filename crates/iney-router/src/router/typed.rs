//! Compile-time type-safe enum routing ([`TypedRoute`] and [`TypedRouter`]).

use crate::pattern::{DeepLinkPolicy, RouteLocation};

use super::{NavDirection, NavOutcome, Router, RouterSnapshot};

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
        let Some(loc) = self.inner.parse_deep_link(uri) else {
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
