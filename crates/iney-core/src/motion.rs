//! Compositor-friendly spring physics, continuous opt-in loops, and reduced-motion-aware
//! animation scheduler integrated with the vsync event loop (`0.0%` idle CPU once settled).

use std::cell::RefCell;
use std::rc::Rc;

use iney_reactive::{Signal, batch, create_effect, create_signal};

/// Reduced-motion policy aligned with Modern Web Guidance:
/// either snap cleanly to final state (for spatial transforms) or use a gentle opacity fade.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReducedMotionBehavior {
    #[default]
    InstantFinalState,
    GentleFade,
}

/// Critically/under-damped spring parameters for natural physical UI interactions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpringConfig {
    pub stiffness: f32,
    pub damping: f32,
    pub mass: f32,
}

impl SpringConfig {
    /// Critically damped micro-interaction (`~135ms`, zero overshoot/kink: switches, chips, tabs).
    pub const SNAPPY: Self = Self {
        stiffness: 520.0,
        damping: 45.6,
        mass: 1.0,
    };

    /// Critically damped overlay/popover/dialog disclosure (`~145ms`, crisp deceleration).
    pub const POPOVER: Self = Self {
        stiffness: 480.0,
        damping: 43.8,
        mass: 1.0,
    };

    /// Critically damped smooth progress bar and disclosure settle (`~200ms`).
    pub const GENTLE: Self = Self {
        stiffness: 300.0,
        damping: 34.6,
        mass: 1.0,
    };

    /// Short fade config used under `prefers-reduced-motion: reduce` (`~85ms`, zero overshoot).
    pub const REDUCED_FADE: Self = Self {
        stiffness: 900.0,
        damping: 60.0,
        mass: 1.0,
    };
}

/// Single scalar spring-animated value that settles to exact `target` so idle CPU returns to 0%.
#[derive(Debug, Clone, Copy)]
pub struct SpringValue {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub config: SpringConfig,
    pub reduced_motion: ReducedMotionBehavior,
}

impl SpringValue {
    pub fn new(initial: f32, config: SpringConfig) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            config,
            reduced_motion: ReducedMotionBehavior::InstantFinalState,
        }
    }

    pub fn set_target(&mut self, target: f32, prefers_reduced_motion: bool) {
        self.target = target;
        if prefers_reduced_motion && self.reduced_motion == ReducedMotionBehavior::InstantFinalState
        {
            self.value = target;
            self.velocity = 0.0;
        }
    }

    pub fn is_settled(&self) -> bool {
        (self.target - self.value).abs() < 2e-3 && self.velocity.abs() < 5e-3
    }

    /// Advances the spring by `dt_secs` using clamped fixed substeps for stability.
    /// Returns `true` while still animating, `false` once settled.
    pub fn step(&mut self, dt_secs: f32, prefers_reduced_motion: bool) -> bool {
        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        if prefers_reduced_motion && self.reduced_motion == ReducedMotionBehavior::InstantFinalState
        {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }

        let dt = dt_secs.clamp(0.0, 0.05);
        let substeps = 4;
        let h = dt / (substeps as f32);
        let cfg = if prefers_reduced_motion {
            SpringConfig::REDUCED_FADE
        } else {
            self.config
        };
        let k = cfg.stiffness;
        let c = cfg.damping;
        let inv_m = 1.0 / cfg.mass.max(0.01);

        for _ in 0..substeps {
            let force = -k * (self.value - self.target) - c * self.velocity;
            let accel = force * inv_m;
            self.velocity += accel * h;
            self.value += self.velocity * h;
        }

        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }
}

struct SpringTrack {
    spring: SpringValue,
    output: Signal<f32>,
    reduced_motion_fn: Option<Rc<dyn Fn() -> bool>>,
    active: bool,
}

struct LoopTrack {
    phase: f32,
    period_secs: f32,
    output: Signal<f32>,
    enabled_fn: Rc<dyn Fn() -> bool>,
    reduced_motion_fn: Option<Rc<dyn Fn() -> bool>>,
}

#[derive(Default)]
struct Animator {
    springs: Vec<SpringTrack>,
    loops: Vec<LoopTrack>,
}

thread_local! {
    static ANIMATOR: RefCell<Animator> = RefCell::new(Animator::default());
}

/// Clears all registered animations (call alongside `iney_reactive::reset_runtime()` in tests).
pub fn reset_animations() {
    ANIMATOR.with(|a| {
        let mut anim = a.borrow_mut();
        anim.springs.clear();
        anim.loops.clear();
    });
}

/// Creates a reactive spring-animated `Signal<f32>` driven automatically by the frame loop.
/// Settles to exact `target` so idle CPU drops back to `0.0%`.
pub fn use_spring(
    initial: f32,
    config: SpringConfig,
    behavior: ReducedMotionBehavior,
    target: impl Fn() -> f32 + 'static,
) -> Signal<f32> {
    register_spring(initial, config, behavior, None, target)
}

/// Like [`use_spring`], also consulting a reactive `reduced_motion` signal (e.g. `theme.get().reduced_motion`).
pub fn use_spring_with_reduced_motion(
    initial: f32,
    config: SpringConfig,
    behavior: ReducedMotionBehavior,
    reduced_motion: impl Fn() -> bool + 'static,
    target: impl Fn() -> f32 + 'static,
) -> Signal<f32> {
    register_spring(
        initial,
        config,
        behavior,
        Some(Rc::new(reduced_motion)),
        target,
    )
}

/// Entry reveal spring (`0.0 -> 1.0`) for popovers, dialogs, drawers, toasts, and disclosures.
///
/// - Starts settled at `1.0` if already open on mount, or `0.0` if closed (zero boot CPU).
/// - Opening animates smoothly `0.0 -> 1.0` with `config` (or crisp `REDUCED_FADE` under reduced motion).
/// - Closing snaps the hidden spring immediately back to `0.0` so invisible overlays consume zero ticks.
pub fn use_entry_spring(
    config: SpringConfig,
    open: impl Fn() -> bool + 'static,
    reduced_motion: impl Fn() -> bool + 'static,
) -> Signal<f32> {
    let initial = if open() { 1.0 } else { 0.0 };
    let output = create_signal(initial);
    let mut spring = SpringValue::new(initial, config);
    spring.reduced_motion = ReducedMotionBehavior::GentleFade;
    let reduced_rc: Rc<dyn Fn() -> bool> = Rc::new(reduced_motion);

    let idx = ANIMATOR.with(|a| {
        let mut anim = a.borrow_mut();
        let idx = anim.springs.len();
        anim.springs.push(SpringTrack {
            spring,
            output,
            reduced_motion_fn: Some(Rc::clone(&reduced_rc)),
            active: false,
        });
        idx
    });

    create_effect(move || {
        let is_open = open();
        let reduced = reduced_rc();
        let snapped = ANIMATOR.with(|a| {
            let mut anim = a.borrow_mut();
            let track = anim.springs.get_mut(idx)?;
            if !is_open {
                // Hidden: snap cleanly back to 0.0 with zero idle ticks.
                track.spring.value = 0.0;
                track.spring.velocity = 0.0;
                track.spring.target = 0.0;
                track.active = false;
                Some(0.0)
            } else if (track.spring.value - 1.0).abs() < 1e-3 && track.spring.target >= 0.999 {
                track.active = false;
                None
            } else {
                track.spring.set_target(1.0, reduced);
                track.active = !track.spring.is_settled();
                if track.active {
                    None
                } else {
                    Some(track.spring.value)
                }
            }
        });
        if let Some(val) = snapped {
            output.set_if_changed(val);
        }
    });

    output
}

fn register_spring(
    initial: f32,
    config: SpringConfig,
    behavior: ReducedMotionBehavior,
    reduced_motion_fn: Option<Rc<dyn Fn() -> bool>>,
    target: impl Fn() -> f32 + 'static,
) -> Signal<f32> {
    let output = create_signal(initial);
    let mut spring = SpringValue::new(initial, config);
    spring.reduced_motion = behavior;
    let idx = ANIMATOR.with(|a| {
        let mut anim = a.borrow_mut();
        let idx = anim.springs.len();
        anim.springs.push(SpringTrack {
            spring,
            output,
            reduced_motion_fn: reduced_motion_fn.clone(),
            active: false,
        });
        idx
    });

    create_effect(move || {
        let next_target = target();
        let reduced = reduced_motion_fn.as_ref().is_some_and(|f| f());
        let snapped = ANIMATOR.with(|a| {
            let mut anim = a.borrow_mut();
            let track = anim.springs.get_mut(idx)?;
            track.spring.set_target(next_target, reduced);
            if track.spring.is_settled() {
                track.active = false;
                Some(track.spring.value)
            } else {
                track.active = true;
                None
            }
        });
        if let Some(val) = snapped {
            output.set_if_changed(val);
        }
    });

    output
}

/// Creates a continuous `0.0..1.0` phase signal for opt-in loading animations (spinners, shimmers).
///
/// Only ticks when `active()` returns `true` (keeping idle/hidden views at `0.0%` CPU) and slows
/// down gently (`5×` slower) under `reduced_motion` per Modern Web Guidance.
pub fn use_animation_loop(
    period_secs: f32,
    active: impl Fn() -> bool + 'static,
    reduced_motion: impl Fn() -> bool + 'static,
) -> Signal<f32> {
    let output = create_signal(0.0_f32);
    ANIMATOR.with(|a| {
        a.borrow_mut().loops.push(LoopTrack {
            phase: 0.0,
            period_secs: period_secs.max(0.2),
            output,
            enabled_fn: Rc::new(active),
            reduced_motion_fn: Some(Rc::new(reduced_motion)),
        });
    });
    output
}

/// Returns `true` if any spring is currently unsettled or any continuous loop is active.
pub fn has_active_animations() -> bool {
    ANIMATOR.with(|a| {
        let anim = a.borrow();
        anim.springs.iter().any(|s| s.active) || anim.loops.iter().any(|l| (l.enabled_fn)())
    })
}

/// Steps all active animations by `dt_secs` inside a single glitch-free reactive batch.
/// Returns `true` if another frame should be scheduled, `false` once everything is settled.
pub fn tick_animations(dt_secs: f32, global_reduced_motion: bool) -> bool {
    let dt = dt_secs.clamp(0.0, 0.05);
    let mut updates: Vec<(Signal<f32>, f32)> = Vec::new();
    let mut any_running = false;

    ANIMATOR.with(|a| {
        let mut anim = a.borrow_mut();
        for track in &mut anim.springs {
            if !track.active {
                continue;
            }
            let reduced =
                global_reduced_motion || track.reduced_motion_fn.as_ref().is_some_and(|f| f());
            let still_moving = track.spring.step(dt, reduced);
            track.active = still_moving;
            updates.push((track.output, track.spring.value));
            if still_moving {
                any_running = true;
            }
        }
        for lp in &mut anim.loops {
            if !(lp.enabled_fn)() {
                continue;
            }
            let reduced =
                global_reduced_motion || lp.reduced_motion_fn.as_ref().is_some_and(|f| f());
            let period = if reduced {
                lp.period_secs * 5.0
            } else {
                lp.period_secs
            };
            lp.phase = (lp.phase + dt / period).fract();
            updates.push((lp.output, lp.phase));
            any_running = true;
        }
    });

    if !updates.is_empty() {
        batch(|| {
            for (sig, val) in updates {
                sig.set_if_changed(val);
            }
        });
    }
    any_running
}

#[cfg(test)]
mod tests {
    use super::*;
    use iney_reactive::reset_runtime;

    #[test]
    fn spring_converges_cleanly_and_respects_reduced_motion() {
        let mut spring = SpringValue::new(0.0, SpringConfig::SNAPPY);
        spring.set_target(1.0, false);
        let mut steps = 0;
        while spring.step(1.0 / 120.0, false) && steps < 600 {
            steps += 1;
        }
        assert!(spring.is_settled());
        assert!((spring.value - 1.0).abs() < 1e-3);

        // Under reduced motion, snaps cleanly to final state without leaving hidden.
        spring.set_target(0.0, true);
        assert!(spring.is_settled());
        assert!((spring.value - 0.0).abs() < 1e-6);
    }

    #[test]
    fn reactive_animator_ticks_to_settlement_then_goes_idle() {
        reset_runtime();
        reset_animations();
        let target = create_signal(0.0_f32);
        let animated = use_spring(
            0.0,
            SpringConfig::SNAPPY,
            ReducedMotionBehavior::InstantFinalState,
            move || target.get(),
        );
        assert!(!has_active_animations());

        target.set(1.0);
        assert!(has_active_animations());
        assert!(tick_animations(1.0 / 60.0, false));
        assert!(animated.get_untracked() > 0.01);

        for _ in 0..240 {
            if !tick_animations(1.0 / 60.0, false) {
                break;
            }
        }
        assert!(!has_active_animations(), "animator must idle once settled");
        assert!((animated.get_untracked() - 1.0).abs() < 1e-3);
    }
}
