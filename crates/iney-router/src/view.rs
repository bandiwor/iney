//! Animated reactive UI router outlets powered by `iney-core` springs and `stack()`.

use iney_core::{SpringConfig, View, col, stack, use_entry_spring};
use iney_math::Transform2D;

use crate::router::{NavDirection, Router, TypedRoute, TypedRouter};

/// Visual transition style used by [`router_outlet`] and [`typed_router_outlet`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransitionKind {
    /// Subtle directional slide (`±14px`) + smooth opacity fade based on `NavDirection`.
    #[default]
    SlideFade,
    /// Pure crisp opacity fade (`0.84 -> 1.0`) without spatial displacement.
    Fade,
    /// Instantaneous swap with zero animation frames.
    None,
}

/// Renders the active route panel from `panels` (`Vec<(route_id, View)>`) with spring transitions.
///
/// Respects `reduced_motion()` and settles cleanly to 0% idle CPU after navigation finishes.
pub fn router_outlet(
    router: &Router,
    transition: TransitionKind,
    reduced_motion: impl Fn() -> bool + Copy + 'static,
    panels: Vec<(&'static str, View)>,
) -> View {
    let mut container = stack().w_full().flex_grow(1.0);

    for (route_id, view) in panels {
        let r_vis = router.clone();
        let r_spring = router.clone();
        let r_dir = router.clone();

        let is_active = move || r_vis.current_match().is_some_and(|m| m.id == route_id);

        let mut panel = col().w_full().h_full().visible_when(is_active).child(view);

        if !matches!(transition, TransitionKind::None) {
            let progress = use_entry_spring(
                SpringConfig::SNAPPY,
                move || r_spring.current_match().is_some_and(|m| m.id == route_id),
                reduced_motion,
            );
            panel = panel.bind_opacity(move || {
                let p = progress.get().clamp(0.0, 1.0);
                0.84 + 0.16 * p
            });
            if matches!(transition, TransitionKind::SlideFade) {
                panel = panel.bind_transform(move || {
                    if reduced_motion() {
                        return Transform2D::IDENTITY;
                    }
                    let p = progress.get().clamp(0.0, 1.0);
                    let sign = match r_dir.direction() {
                        NavDirection::Forward => 1.0_f32,
                        NavDirection::Back => -1.0_f32,
                        NavDirection::Initial | NavDirection::Replace => 0.0_f32,
                    };
                    Transform2D::translate((1.0 - p) * 14.0 * sign, 0.0)
                });
            }
        }

        container = container.child(panel);
    }

    container
}

/// Predicate matching a [`TypedRoute`] panel inside [`typed_router_outlet`].
pub type RouteMatcher<R> = Box<dyn Fn(&R) -> bool>;

/// Type-safe animated outlet for [`TypedRouter`] matching panels via a predicate per route variant.
pub fn typed_router_outlet<R: TypedRoute>(
    router: &TypedRouter<R>,
    transition: TransitionKind,
    reduced_motion: impl Fn() -> bool + Copy + 'static,
    panels: Vec<(RouteMatcher<R>, View)>,
) -> View {
    let mut container = stack().w_full().flex_grow(1.0);

    for (matcher, view) in panels {
        let matcher = std::rc::Rc::new(matcher);
        let m_vis = std::rc::Rc::clone(&matcher);
        let r_vis = router.clone();
        let r_spring = router.clone();
        let r_dir = router.clone();

        let mut panel = col()
            .w_full()
            .h_full()
            .visible_when(move || m_vis(&r_vis.current()))
            .child(view);

        if !matches!(transition, TransitionKind::None) {
            let m_sp = std::rc::Rc::clone(&matcher);
            let progress = use_entry_spring(
                SpringConfig::SNAPPY,
                move || m_sp(&r_spring.current()),
                reduced_motion,
            );
            panel = panel.bind_opacity(move || {
                let p = progress.get().clamp(0.0, 1.0);
                0.84 + 0.16 * p
            });
            if matches!(transition, TransitionKind::SlideFade) {
                panel = panel.bind_transform(move || {
                    if reduced_motion() {
                        return Transform2D::IDENTITY;
                    }
                    let p = progress.get().clamp(0.0, 1.0);
                    let sign = match r_dir.direction() {
                        NavDirection::Forward => 1.0_f32,
                        NavDirection::Back => -1.0_f32,
                        NavDirection::Initial | NavDirection::Replace => 0.0_f32,
                    };
                    Transform2D::translate((1.0 - p) * 14.0 * sign, 0.0)
                });
            }
        }

        container = container.child(panel);
    }

    container
}
