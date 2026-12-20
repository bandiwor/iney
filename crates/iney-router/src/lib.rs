//! `iney-router` — fast, zero-external-dependency reactive navigation, deep-link, and
//! transition router for `iney` desktop and mobile applications.
//!
//! # Capabilities
//! - **Path Pattern Engine** ([`RoutePattern`], [`RouteParams`], [`QueryParams`], [`RouteLocation`]):
//!   static paths, `:param` segments, `*wildcard` catch-alls, specificity ranking, percent-coded
//!   query strings, and deep-link URI normalization (`iney://chat/42?tab=media`).
//! - **History & Guards** ([`Router`], [`BeforeGuard`], [`GuardDecision`], [`RouterSnapshot`]):
//!   full `push`/`replace`/`back`/`forward`/`go`/`reset` stack, auth/unsaved-changes guards with
//!   loop-safe redirects, and serializable history snapshots for `iney-storage`.
//! - **Compile-Time Type-Safe Routes** ([`TypedRoute`], [`TypedRouter`]):
//!   strongly-typed Rust enum routing with deep-link URL roundtrips.
//! - **Animated UI Outlets** (`feature = "ui"`, enabled by default):
//!   [`router_outlet`] & [`typed_router_outlet`] with critically-damped spring slide/fade
//!   transitions honoring `reduced_motion`.

pub mod pattern;
pub mod router;
#[cfg(test)]
mod tests;
#[cfg(feature = "ui")]
pub mod view;

pub use pattern::{
    DeepLinkPolicy, QueryParams, RouteLocation, RouteParams, RoutePattern, normalize_path,
};
pub use router::{
    AsyncBeforeGuard, BeforeGuard, GuardDecision, GuardFuture, NavDirection, NavOutcome, RouteDef,
    RouteMatch, Router, RouterSnapshot, TypedRoute, TypedRouter,
};
#[cfg(feature = "ui")]
pub use view::{
    RouteMatcher, RoutePanel, TransitionFn, TransitionFrame, TransitionKind, TransitionSpec,
    TransitionStyle, router_outlet, router_outlet_dynamic, typed_router_outlet,
    typed_router_outlet_dynamic,
};
