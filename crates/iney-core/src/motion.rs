//! Compositor-friendly spring physics and reduced-motion-aware animation primitives.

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
    /// Snappy micro-interaction (buttons, toggles, tab indicators).
    pub const SNAPPY: Self = Self {
        stiffness: 420.0,
        damping: 32.0,
        mass: 1.0,
    };

    /// Natural popover / drawer disclosure with subtle overshoot.
    pub const POPOVER: Self = Self {
        stiffness: 340.0,
        damping: 26.0,
        mass: 1.0,
    };

    /// Smooth scroll / sheet settle.
    pub const GENTLE: Self = Self {
        stiffness: 220.0,
        damping: 26.0,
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
        (self.target - self.value).abs() < 1e-3 && self.velocity.abs() < 1e-3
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
        let k = self.config.stiffness;
        let c = self.config.damping;
        let inv_m = 1.0 / self.config.mass.max(0.01);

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
