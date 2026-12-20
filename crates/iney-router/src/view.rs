//! Animated reactive UI router outlets with directional cross-transitions powered by `iney-core` springs.
//!
//! Supports 7 built-in presets ([`TransitionKind`]), custom user-defined transition math
//! ([`TransitionSpec`]), per-route overrides ([`RoutePanel`]), live runtime transition switching
//! ([`router_outlet_dynamic`]), and automatic `reduced_motion` accessibility compliance.

use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use iney_core::{
    ReducedMotionBehavior, SpringConfig, View, col, stack, use_spring_with_reduced_motion,
};
use iney_math::Transform2D;

use crate::router::{NavDirection, Router, TypedRoute, TypedRouter};

/// Input passed to a transition evaluator for one frame of animation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransitionFrame {
    /// Spring progress in `[0.0, 1.0]` (`1.0` = fully active/settled, `0.0` = fully exited).
    pub progress: f32,
    /// `true` for the currently active incoming screen, `false` for the outgoing screen.
    pub entering: bool,
    /// Direction of the navigation that triggered this transition (`Forward`, `Back`, `Replace`).
    pub direction: NavDirection,
}

/// Visual opacity and 2D transform computed for one frame of a screen transition.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransitionStyle {
    pub opacity: f32,
    pub transform: Transform2D,
}

impl TransitionStyle {
    pub const IDENTITY: Self = Self {
        opacity: 1.0,
        transform: Transform2D::IDENTITY,
    };
}

/// Built-in screen transition presets for [`router_outlet`] and [`typed_router_outlet`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TransitionKind {
    /// Horizontal directional parallax slide (`+42px` enter, `-18px` exit) + smooth fade.
    #[default]
    SlideFade,
    /// Vertical sheet glide (`+32px` rise on forward, drop on back) + smooth fade.
    SlideVertical,
    /// Shared-axis Z zoom (`scale 0.93 -> 1.0` enter, `1.0 -> 1.04` exit; reversed on back).
    ZoomIn,
    /// Cupertino/iOS depth stack: incoming slides in `+56px`, outgoing recedes `scale 0.95` + dims.
    DepthPush,
    /// Pure smooth opacity cross-fade without spatial motion.
    Fade,
    /// Snappy elevated rise (`+18px` + `scale 0.96 -> 1.0`) + fade.
    PopRise,
    /// Instantaneous swap with zero animation frames.
    None,
}

impl TransitionKind {
    /// All built-in presets in display order.
    pub const ALL: &'static [Self] = &[
        Self::SlideFade,
        Self::SlideVertical,
        Self::ZoomIn,
        Self::DepthPush,
        Self::Fade,
        Self::PopRise,
        Self::None,
    ];

    /// Short human-readable label for UI selectors.
    pub const fn label(self) -> &'static str {
        match self {
            Self::SlideFade => "Slide ↔",
            Self::SlideVertical => "Slide ↕",
            Self::ZoomIn => "Zoom",
            Self::DepthPush => "Depth",
            Self::Fade => "Fade",
            Self::PopRise => "Pop",
            Self::None => "Instant",
        }
    }

    /// Stable persistence key (for storing in `iney-storage::KvStore`).
    pub const fn as_key(self) -> &'static str {
        match self {
            Self::SlideFade => "slide_fade",
            Self::SlideVertical => "slide_vertical",
            Self::ZoomIn => "zoom_in",
            Self::DepthPush => "depth_push",
            Self::Fade => "fade",
            Self::PopRise => "pop_rise",
            Self::None => "none",
        }
    }

    /// Restores a preset from its [`Self::as_key`] identifier.
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "slide_fade" => Some(Self::SlideFade),
            "slide_vertical" => Some(Self::SlideVertical),
            "zoom_in" => Some(Self::ZoomIn),
            "depth_push" => Some(Self::DepthPush),
            "fade" => Some(Self::Fade),
            "pop_rise" => Some(Self::PopRise),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    /// Recommended spring physics for this preset.
    pub const fn spring_config(self) -> SpringConfig {
        match self {
            Self::DepthPush | Self::SlideVertical => SpringConfig::GENTLE,
            Self::PopRise => SpringConfig::POPOVER,
            _ => SpringConfig::SNAPPY,
        }
    }

    /// Evaluates opacity and transform for a single frame of this preset.
    pub fn evaluate(self, frame: TransitionFrame) -> TransitionStyle {
        let p = frame.progress.clamp(0.0, 1.0);
        let inv = 1.0 - p;
        let dir_sign = match frame.direction {
            NavDirection::Forward => 1.0_f32,
            NavDirection::Back => -1.0_f32,
            NavDirection::Initial | NavDirection::Replace => 0.0_f32,
        };

        match self {
            Self::None => TransitionStyle {
                opacity: if frame.entering { 1.0 } else { 0.0 },
                transform: Transform2D::IDENTITY,
            },
            Self::Fade => TransitionStyle {
                opacity: p,
                transform: Transform2D::IDENTITY,
            },
            Self::SlideFade => {
                let dx = if frame.entering {
                    inv * 42.0 * dir_sign
                } else {
                    -inv * 18.0 * dir_sign
                };
                TransitionStyle {
                    opacity: p,
                    transform: Transform2D::translate(dx, 0.0),
                }
            }
            Self::SlideVertical => {
                let dy = if frame.entering {
                    inv * 32.0 * dir_sign
                } else {
                    -inv * 16.0 * dir_sign
                };
                TransitionStyle {
                    opacity: p,
                    transform: Transform2D::translate(0.0, dy),
                }
            }
            Self::ZoomIn => {
                let scale = if frame.entering {
                    if dir_sign >= 0.0 {
                        0.93 + 0.07 * p
                    } else {
                        1.05 - 0.05 * p
                    }
                } else if dir_sign >= 0.0 {
                    1.0 + 0.04 * inv
                } else {
                    1.0 - 0.06 * inv
                };
                TransitionStyle {
                    opacity: p,
                    transform: Transform2D::scale(scale, scale),
                }
            }
            Self::DepthPush => {
                if dir_sign == 0.0 {
                    return TransitionStyle {
                        opacity: p,
                        transform: Transform2D::IDENTITY,
                    };
                }
                if dir_sign > 0.0 {
                    // Forward: incoming slides over from right; outgoing recedes slightly and dims.
                    if frame.entering {
                        TransitionStyle {
                            opacity: (0.25 + 0.75 * p).min(1.0),
                            transform: Transform2D::translate(inv * 56.0, 0.0),
                        }
                    } else {
                        let s = 0.95 + 0.05 * p;
                        TransitionStyle {
                            opacity: 0.45 * p,
                            transform: Transform2D::translate(-inv * 16.0, 0.0)
                                .then(Transform2D::scale(s, s)),
                        }
                    }
                } else {
                    // Back: incoming emerges from background scale; outgoing slides off to the right.
                    if frame.entering {
                        let s = 0.95 + 0.05 * p;
                        TransitionStyle {
                            opacity: (0.45 + 0.55 * p).min(1.0),
                            transform: Transform2D::translate(-inv * 16.0, 0.0)
                                .then(Transform2D::scale(s, s)),
                        }
                    } else {
                        TransitionStyle {
                            opacity: p,
                            transform: Transform2D::translate(inv * 56.0, 0.0),
                        }
                    }
                }
            }
            Self::PopRise => {
                let s = 0.96 + 0.04 * p;
                let dy = if frame.entering {
                    inv * 18.0
                } else {
                    -inv * 10.0
                };
                TransitionStyle {
                    opacity: p,
                    transform: Transform2D::translate(0.0, dy).then(Transform2D::scale(s, s)),
                }
            }
        }
    }
}

/// Custom transition evaluator callback.
pub type TransitionFn = Arc<dyn Fn(TransitionFrame) -> TransitionStyle + Send + Sync>;

/// Flexible transition descriptor: either a built-in [`TransitionKind`] or a custom spring curve.
#[derive(Clone)]
pub enum TransitionSpec {
    Preset(TransitionKind),
    Custom {
        spring: SpringConfig,
        eval: TransitionFn,
    },
}

impl TransitionSpec {
    pub fn custom(
        spring: SpringConfig,
        eval: impl Fn(TransitionFrame) -> TransitionStyle + Send + Sync + 'static,
    ) -> Self {
        Self::Custom {
            spring,
            eval: Arc::new(eval),
        }
    }

    pub const fn is_none(&self) -> bool {
        matches!(self, Self::Preset(TransitionKind::None))
    }

    pub const fn spring_config(&self) -> SpringConfig {
        match self {
            Self::Preset(k) => k.spring_config(),
            Self::Custom { spring, .. } => *spring,
        }
    }

    pub fn evaluate(&self, frame: TransitionFrame) -> TransitionStyle {
        match self {
            Self::Preset(k) => k.evaluate(frame),
            Self::Custom { eval, .. } => eval(frame),
        }
    }
}

impl From<TransitionKind> for TransitionSpec {
    fn from(kind: TransitionKind) -> Self {
        Self::Preset(kind)
    }
}

impl fmt::Debug for TransitionSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Preset(k) => f.debug_tuple("Preset").field(k).finish(),
            Self::Custom { spring, .. } => f
                .debug_struct("Custom")
                .field("spring", spring)
                .finish_non_exhaustive(),
        }
    }
}

/// One route screen registered in [`router_outlet_dynamic`], with an optional per-route transition override.
pub struct RoutePanel {
    pub id: &'static str,
    pub view: View,
    pub transition: Option<TransitionSpec>,
}

impl fmt::Debug for RoutePanel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RoutePanel")
            .field("id", &self.id)
            .field("transition", &self.transition)
            .finish_non_exhaustive()
    }
}

impl RoutePanel {
    pub fn new(id: &'static str, view: View) -> Self {
        Self {
            id,
            view,
            transition: None,
        }
    }

    /// Overrides the outlet's default transition specifically when entering/exiting this route.
    pub fn with_transition(mut self, transition: impl Into<TransitionSpec>) -> Self {
        self.transition = Some(transition.into());
        self
    }
}

/// Renders the active route panel from `panels` (`Vec<(route_id, View)>`) with directional spring cross-transitions.
///
/// Respects `reduced_motion()` (gracefully degrading to gentle fade without spatial motion)
/// and settles cleanly to 0% idle CPU after navigation finishes.
pub fn router_outlet(
    router: &Router,
    transition: TransitionKind,
    reduced_motion: impl Fn() -> bool + Copy + 'static,
    panels: Vec<(&'static str, View)>,
) -> View {
    let wrapped = panels
        .into_iter()
        .map(|(id, view)| RoutePanel::new(id, view))
        .collect();
    router_outlet_dynamic(router, move || transition, reduced_motion, wrapped)
}

/// Dynamic reactive outlet that lets the active [`TransitionKind`] change live at runtime
/// (e.g. from a settings selector) AND supports per-route [`RoutePanel::with_transition`] overrides!
pub fn router_outlet_dynamic(
    router: &Router,
    default_transition: impl Fn() -> TransitionKind + Copy + 'static,
    reduced_motion: impl Fn() -> bool + Copy + 'static,
    panels: Vec<RoutePanel>,
) -> View {
    let mut container = stack().w_full().flex_grow(1.0).clip();

    for panel_def in panels {
        let route_id = panel_def.id;
        let override_spec = panel_def.transition;
        let r_active = router.clone();
        let r_dir = router.clone();
        let active_fn: Rc<dyn Fn() -> bool> =
            Rc::new(move || r_active.current_match().is_some_and(|m| m.id == route_id));

        let panel = build_animated_panel(
            panel_def.view,
            active_fn,
            Rc::new(move || r_dir.direction()),
            override_spec,
            default_transition,
            reduced_motion,
        );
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
    typed_router_outlet_dynamic(router, move || transition, reduced_motion, panels)
}

/// Dynamic reactive variant of [`typed_router_outlet`] supporting live transition switching.
pub fn typed_router_outlet_dynamic<R: TypedRoute>(
    router: &TypedRouter<R>,
    default_transition: impl Fn() -> TransitionKind + Copy + 'static,
    reduced_motion: impl Fn() -> bool + Copy + 'static,
    panels: Vec<(RouteMatcher<R>, View)>,
) -> View {
    let mut container = stack().w_full().flex_grow(1.0).clip();

    for (matcher, view) in panels {
        let r_active = router.clone();
        let r_dir = router.clone();
        let active_fn: Rc<dyn Fn() -> bool> = Rc::new(move || matcher(&r_active.current()));

        let panel = build_animated_panel(
            view,
            active_fn,
            Rc::new(move || r_dir.direction()),
            None,
            default_transition,
            reduced_motion,
        );
        container = container.child(panel);
    }

    container
}

fn build_animated_panel(
    view: View,
    is_active: Rc<dyn Fn() -> bool>,
    direction_fn: Rc<dyn Fn() -> NavDirection>,
    override_spec: Option<TransitionSpec>,
    default_transition: impl Fn() -> TransitionKind + Copy + 'static,
    reduced_motion: impl Fn() -> bool + Copy + 'static,
) -> View {
    let initial = if is_active() { 1.0_f32 } else { 0.0_f32 };
    let spring_cfg = override_spec.as_ref().map_or_else(
        || default_transition().spring_config(),
        TransitionSpec::spring_config,
    );

    let act_spring = Rc::clone(&is_active);
    let progress = use_spring_with_reduced_motion(
        initial,
        spring_cfg,
        ReducedMotionBehavior::GentleFade,
        reduced_motion,
        move || if act_spring() { 1.0 } else { 0.0 },
    );

    let act_vis = Rc::clone(&is_active);
    let ov_vis = override_spec.clone();
    let act_op = Rc::clone(&is_active);
    let ov_op = override_spec.clone();
    let dir_op = Rc::clone(&direction_fn);
    let act_tr = is_active;
    let ov_tr = override_spec;
    let dir_tr = direction_fn;

    let eval_style = move |ov: &Option<TransitionSpec>,
                           dir: NavDirection,
                           active: bool,
                           p: f32|
          -> TransitionStyle {
        let effective_none = ov.as_ref().map_or_else(
            || default_transition() == TransitionKind::None,
            TransitionSpec::is_none,
        );
        if effective_none {
            return TransitionStyle {
                opacity: if active { 1.0 } else { 0.0 },
                transform: Transform2D::IDENTITY,
            };
        }
        if reduced_motion() {
            return TransitionStyle {
                opacity: p.clamp(0.0, 1.0),
                transform: Transform2D::IDENTITY,
            };
        }
        let frame = TransitionFrame {
            progress: p,
            entering: active,
            direction: dir,
        };
        match ov {
            Some(spec) => spec.evaluate(frame),
            None => default_transition().evaluate(frame),
        }
    };

    col()
        .w_full()
        .h_full()
        .visible_when(move || {
            let active = act_vis();
            let is_instant = ov_vis.as_ref().map_or_else(
                || default_transition() == TransitionKind::None,
                TransitionSpec::is_none,
            );
            if is_instant {
                active
            } else {
                active || progress.get() > 0.02
            }
        })
        .bind_opacity(move || eval_style(&ov_op, dir_op(), act_op(), progress.get()).opacity)
        .bind_transform(move || eval_style(&ov_tr, dir_tr(), act_tr(), progress.get()).transform)
        .child(view)
}
