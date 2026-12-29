const MAX_DT_SECONDS: f64 = 0.032;
const MAX_SUBSTEP_SECONDS: f64 = 0.004;
const SETTLE_THRESHOLD: f64 = 0.05;

/// Base coefficients from preview-gooey/motion.js, before channel multipliers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpringPreset {
    Smooth,
    #[default]
    Default,
    Jelly,
}

impl SpringPreset {
    pub const fn coefficients(self) -> (f64, f64) {
        match self {
            Self::Smooth => (400.0, 37.0),
            Self::Default => (330.0, 19.0),
            Self::Jelly => (290.0, 12.5),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    position: f64,
    velocity: f64,
}

impl Spring {
    pub fn new(position: f64) -> Self {
        Self {
            position,
            velocity: 0.0,
        }
    }

    pub fn position(&self) -> f64 {
        self.position
    }

    pub fn velocity(&self) -> f64 {
        self.velocity
    }

    /// Use finite targets and validated spring coefficients. Returns true at exact rest.
    pub fn step(&mut self, target: f64, stiffness: f64, damping: f64, dt_seconds: f64) -> bool {
        let mut remaining = if dt_seconds.is_finite() {
            dt_seconds.clamp(0.0, MAX_DT_SECONDS)
        } else if dt_seconds.is_infinite() && dt_seconds.is_sign_positive() {
            MAX_DT_SECONDS
        } else {
            0.0
        };

        while remaining > 0.0 {
            let h = remaining.min(MAX_SUBSTEP_SECONDS);
            self.velocity += (-stiffness * (self.position - target) - damping * self.velocity) * h;
            self.position += self.velocity * h;
            remaining -= h;
        }

        if (self.position - target).abs() < SETTLE_THRESHOLD
            && self.velocity.abs() < SETTLE_THRESHOLD
        {
            self.position = target;
            self.velocity = 0.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Spring;

    fn run_until_settled(
        target: f64,
        stiffness: f64,
        damping: f64,
        max_steps: usize,
    ) -> (usize, f64, Spring) {
        let mut spring = Spring::new(0.0);
        let mut max_position = spring.position();
        for step in 1..=max_steps {
            let settled = spring.step(target, stiffness, damping, 0.008);
            if spring.position() > max_position {
                max_position = spring.position();
            }
            if settled {
                return (step, max_position, spring);
            }
        }
        panic!("spring did not settle within {max_steps} steps");
    }

    #[test]
    fn default_4ms_reference_step() {
        let mut spring = Spring::new(0.0);
        let settled = spring.step(100.0, 330.0, 19.0, 0.004);
        assert!(!settled);
        assert!((spring.velocity() - 132.0).abs() < 1e-9);
        assert!((spring.position() - 0.528).abs() < 1e-9);
    }

    #[test]
    fn presets_settle_to_exact_target() {
        let (_, smooth_peak, smooth) = run_until_settled(100.0, 400.0, 37.0, 500);
        let (_, default_peak, default_s) = run_until_settled(100.0, 330.0, 19.0, 500);
        let (_, jelly_peak, jelly) = run_until_settled(100.0, 290.0, 12.5, 500);

        assert_eq!(smooth.position(), 100.0);
        assert_eq!(smooth.velocity(), 0.0);
        assert_eq!(default_s.position(), 100.0);
        assert_eq!(default_s.velocity(), 0.0);
        assert_eq!(jelly.position(), 100.0);
        assert_eq!(jelly.velocity(), 0.0);
        assert!(jelly_peak > default_peak);
        assert!(default_peak > smooth_peak);
    }

    #[test]
    fn target_reversal_preserves_momentum() {
        let mut spring = Spring::new(0.0);
        for _ in 0..8 {
            assert!(!spring.step(100.0, 330.0, 19.0, 0.004));
        }

        let prev_pos = spring.position();
        let prev_vel = spring.velocity();
        assert!(prev_pos > 0.0);
        assert!(prev_vel > 0.0);

        let expected_vel = prev_vel + (-330.0 * prev_pos - 19.0 * prev_vel) * 0.004;
        let expected_pos = prev_pos + expected_vel * 0.004;
        assert!(!spring.step(0.0, 330.0, 19.0, 0.004));
        assert!((spring.velocity() - expected_vel).abs() < 1e-12);
        assert!((spring.position() - expected_pos).abs() < 1e-12);

        let mut settled = false;
        for _ in 0..500 {
            if spring.step(0.0, 330.0, 19.0, 0.008) {
                settled = true;
                break;
            }
        }
        assert!(settled);
        assert_eq!(spring.position(), 0.0);
        assert_eq!(spring.velocity(), 0.0);
    }

    #[test]
    fn zero_and_negative_dt_do_not_integrate() {
        let mut spring = Spring::new(0.0);
        assert!(!spring.step(100.0, 330.0, 19.0, 0.0));
        assert_eq!(spring.position(), 0.0);
        assert_eq!(spring.velocity(), 0.0);

        assert!(!spring.step(100.0, 330.0, 19.0, -0.01));
        assert_eq!(spring.position(), 0.0);
        assert_eq!(spring.velocity(), 0.0);

        assert!(!spring.step(100.0, 330.0, 19.0, f64::NAN));
        assert_eq!(spring.position(), 0.0);
        assert_eq!(spring.velocity(), 0.0);

        let mut at_rest = Spring::new(42.0);
        assert!(at_rest.step(42.0, 330.0, 19.0, 0.0));
        assert_eq!(at_rest.position(), 42.0);
        assert_eq!(at_rest.velocity(), 0.0);
    }

    #[test]
    fn dt_is_capped_at_32ms() {
        let mut capped = Spring::new(0.0);
        let mut over_1 = Spring::new(0.0);
        let mut over_2 = Spring::new(0.0);
        let mut inf = Spring::new(0.0);

        assert!(!capped.step(100.0, 330.0, 19.0, 0.032));
        assert!(!over_1.step(100.0, 330.0, 19.0, 0.1));
        assert!(!over_2.step(100.0, 330.0, 19.0, 1.0));
        assert!(!inf.step(100.0, 330.0, 19.0, f64::INFINITY));

        assert_eq!(over_1.position(), capped.position());
        assert_eq!(over_1.velocity(), capped.velocity());
        assert_eq!(over_2.position(), capped.position());
        assert_eq!(over_2.velocity(), capped.velocity());
        assert_eq!(inf.position(), capped.position());
        assert_eq!(inf.velocity(), capped.velocity());
    }

    #[test]
    fn substeps_match_explicit_steps() {
        let mut single = Spring::new(0.0);
        let mut split = Spring::new(0.0);

        assert!(!single.step(100.0, 330.0, 19.0, 0.010));
        assert!(!split.step(100.0, 330.0, 19.0, 0.004));
        assert!(!split.step(100.0, 330.0, 19.0, 0.004));
        assert!(!split.step(100.0, 330.0, 19.0, 0.002));

        assert!((single.position() - split.position()).abs() < 1e-12);
        assert!((single.velocity() - split.velocity()).abs() < 1e-12);
    }

    #[test]
    fn exact_rest_snap() {
        let mut near = Spring::new(99.96);
        assert!(near.step(100.0, 330.0, 19.0, 0.0));
        assert_eq!(near.position(), 100.0);
        assert_eq!(near.velocity(), 0.0);

        let mut outside = Spring::new(0.0);
        assert!(!outside.step(0.05, 330.0, 19.0, 0.0));
        assert_eq!(outside.position(), 0.0);
        assert_eq!(outside.velocity(), 0.0);
    }
}
