use glam::Vec2;

/// Calibrated spring preset pairing natural response period (seconds) with damping ratio.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UISpringPreset {
    /// Approximate duration of one undamped oscillation in seconds.
    pub response: f32,
    /// Damping ratio (1.0 = critically damped, < 1.0 = underdamped bounce).
    pub damping_ratio: f32,
}

impl UISpringPreset {
    pub const fn new(response: f32, damping_ratio: f32) -> Self {
        Self {
            response,
            damping_ratio,
        }
    }

    /// Critically damped, zero overshoot - layout, chrome, height morphs, fades, sheets.
    pub const SMOOTH: Self = Self::new(0.38, 1.0);
    /// Composed, near-critical settle - matched-geometry pills, tab switching, chooser/menu highlights.
    pub const SNAPPY: Self = Self::new(0.28, 0.96);
    /// Fluid direct-manipulation tracking and tactile press/release without jitter.
    pub const INTERACTIVE: Self = Self::new(0.20, 0.95);
    /// Tasteful organic overshoot.
    pub const BOUNCY: Self = Self::new(0.38, 0.78);
}

/// Zero-allocation analytical damped harmonic oscillator for continuous, interruptible UI motion.
/// Preserves instantaneous velocity across mid-flight target changes and snaps cleanly when settled
/// or when motion speed is disabled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UISpring {
    value: f32,
    target: f32,
    velocity: f32,
    initialized: bool,
}

impl Default for UISpring {
    fn default() -> Self {
        Self {
            value: 0.0,
            target: 0.0,
            velocity: 0.0,
            initialized: false,
        }
    }
}

impl UISpring {
    /// Default normalized position settling tolerance.
    pub const POSITION_EPSILON: f32 = 0.0008;
    const MAX_STEP: f32 = 0.05;

    /// Creates a settled spring at `initial`.
    pub fn new(initial: f32) -> Self {
        Self {
            value: initial,
            target: initial,
            velocity: 0.0,
            initialized: true,
        }
    }

    pub fn value(&self) -> f32 {
        self.value
    }
    pub fn set_value(&mut self, value: f32) {
        self.value = value;
        self.initialized = true;
    }
    pub fn velocity(&self) -> f32 {
        self.velocity
    }
    pub fn set_velocity(&mut self, velocity: f32) {
        self.velocity = velocity;
    }
    pub fn target(&self) -> f32 {
        self.target
    }
    pub fn set_target_value(&mut self, target: f32) {
        self.target = target;
        self.initialized = true;
    }
    pub fn initialized(&self) -> bool {
        self.initialized
    }

    /// Immediately sets the spring to `value` with zero velocity.
    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
        self.initialized = true;
    }

    /// Updates the target position while preserving current value and velocity.
    /// If the spring has not been initialized yet, snaps immediately to `target`.
    pub fn set_target(&mut self, target: f32) {
        if !self.initialized {
            self.snap(target);
            return;
        }
        self.target = target;
    }

    /// Whether the spring is uninitialized or at rest within default settling tolerances.
    pub fn is_settled(&self) -> bool {
        self.is_settled_within(Self::POSITION_EPSILON)
    }

    /// Whether the spring is uninitialized or at rest within `position_epsilon`.
    pub fn is_settled_within(&self, position_epsilon: f32) -> bool {
        if !self.initialized {
            return true;
        }
        let pos_eps = position_epsilon.max(1e-6);
        let vel_eps = (pos_eps * 10.0).min((pos_eps * 2.5).max(0.35));
        (self.target - self.value).abs() <= pos_eps && self.velocity.abs() <= vel_eps
    }

    pub fn step_preset(
        &mut self,
        dt: f32,
        preset: UISpringPreset,
        speed_scale: f32,
        position_epsilon: f32,
    ) -> bool {
        self.step_with(
            dt,
            preset.response,
            preset.damping_ratio,
            speed_scale,
            position_epsilon,
        )
    }

    /// Advances the spring with default speed scale (1.0) and position epsilon.
    pub fn step(&mut self, dt: f32, response: f32, damping_ratio: f32) -> bool {
        self.step_with(dt, response, damping_ratio, 1.0, Self::POSITION_EPSILON)
    }

    /// Advances the spring by `dt` seconds using the exact closed-form damped harmonic
    /// oscillator solution. Returns true while still moving and false once settled.
    pub fn step_with(
        &mut self,
        dt: f32,
        response: f32,
        damping_ratio: f32,
        speed_scale: f32,
        position_epsilon: f32,
    ) -> bool {
        if !self.initialized {
            self.snap(self.target);
            return false;
        }

        if speed_scale <= 0.0 || response <= 0.0 {
            self.snap(self.target);
            return false;
        }

        if dt <= 0.0 {
            return !self.is_settled_within(position_epsilon);
        }

        let clamped_dt = (dt * speed_scale).clamp(0.0, Self::MAX_STEP);
        let zeta = damping_ratio.max(0.01);
        let omega = std::f32::consts::TAU / (response / speed_scale).max(0.001);

        let x0 = self.value - self.target;
        let v0 = self.velocity;

        let (x, v) = if zeta < 1.0 - 1e-4 {
            let omega_d = omega * (1.0 - zeta * zeta).sqrt();
            let decay = (-zeta * omega * clamped_dt).exp();
            let cos = (omega_d * clamped_dt).cos();
            let sin = (omega_d * clamped_dt).sin();
            let a = x0;
            let b = (v0 + zeta * omega * x0) / omega_d;
            let x = decay * (a * cos + b * sin);
            let v = decay
                * ((b * omega_d - a * zeta * omega) * cos - (a * omega_d + b * zeta * omega) * sin);
            (x, v)
        } else if (zeta - 1.0).abs() <= 1e-4 {
            let decay = (-omega * clamped_dt).exp();
            let a = x0;
            let b = v0 + omega * x0;
            let x = decay * (a + b * clamped_dt);
            let v = decay * (v0 - omega * b * clamped_dt);
            (x, v)
        } else {
            let omega_h = omega * (zeta * zeta - 1.0).sqrt();
            let r1 = -zeta * omega + omega_h;
            let r2 = -zeta * omega - omega_h;
            let c1 = (v0 - r2 * x0) / (2.0 * omega_h);
            let c2 = x0 - c1;
            let e1 = (r1 * clamped_dt).exp();
            let e2 = (r2 * clamped_dt).exp();
            (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
        };

        self.value = self.target + x;
        self.velocity = v;

        if !self.value.is_finite()
            || !self.velocity.is_finite()
            || self.is_settled_within(position_epsilon)
        {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }

        true
    }
}

/// Two-dimensional spring combining independent X and Y springs.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct UISpring2D {
    pub x: UISpring,
    pub y: UISpring,
}

impl UISpring2D {
    pub fn new(initial: Vec2) -> Self {
        Self {
            x: UISpring::new(initial.x),
            y: UISpring::new(initial.y),
        }
    }

    pub fn value(&self) -> Vec2 {
        Vec2::new(self.x.value(), self.y.value())
    }

    pub fn set_value(&mut self, value: Vec2) {
        self.x.set_value(value.x);
        self.y.set_value(value.y);
    }

    pub fn velocity(&self) -> Vec2 {
        Vec2::new(self.x.velocity(), self.y.velocity())
    }

    pub fn set_velocity(&mut self, velocity: Vec2) {
        self.x.set_velocity(velocity.x);
        self.y.set_velocity(velocity.y);
    }

    pub fn target(&self) -> Vec2 {
        Vec2::new(self.x.target(), self.y.target())
    }

    pub fn set_target(&mut self, target: Vec2) {
        self.x.set_target(target.x);
        self.y.set_target(target.y);
    }

    pub fn is_settled(&self) -> bool {
        self.x.is_settled() && self.y.is_settled()
    }

    pub fn is_settled_within(&self, position_epsilon: f32) -> bool {
        self.x.is_settled_within(position_epsilon) && self.y.is_settled_within(position_epsilon)
    }

    pub fn snap(&mut self, value: Vec2) {
        self.x.snap(value.x);
        self.y.snap(value.y);
    }

    pub fn step_preset(
        &mut self,
        dt: f32,
        preset: UISpringPreset,
        speed_scale: f32,
        position_epsilon: f32,
    ) -> bool {
        let mx = self
            .x
            .step_preset(dt, preset, speed_scale, position_epsilon);
        let my = self
            .y
            .step_preset(dt, preset, speed_scale, position_epsilon);
        mx || my
    }

    pub fn step_with(
        &mut self,
        dt: f32,
        response: f32,
        damping_ratio: f32,
        speed_scale: f32,
        position_epsilon: f32,
    ) -> bool {
        let mx = self
            .x
            .step_with(dt, response, damping_ratio, speed_scale, position_epsilon);
        let my = self
            .y
            .step_with(dt, response, damping_ratio, speed_scale, position_epsilon);
        mx || my
    }

    pub fn step(&mut self, dt: f32, response: f32, damping_ratio: f32) -> bool {
        self.step_with(dt, response, damping_ratio, 1.0, UISpring::POSITION_EPSILON)
    }
}

/// Concentric corner radius helpers.
pub struct UICorners;

impl UICorners {
    /// Computes the inner corner radius concentric with `outer_radius` inset by `inset`,
    /// clamped to `min_radius` when `outer_radius` is positive.
    pub fn concentric(outer_radius: f32, inset: f32) -> f32 {
        Self::concentric_min(outer_radius, inset, 4.0)
    }

    pub fn concentric_min(outer_radius: f32, inset: f32, min_radius: f32) -> f32 {
        if outer_radius <= 0.0 {
            0.0
        } else {
            min_radius.max(outer_radius - inset.max(0.0))
        }
    }
}
