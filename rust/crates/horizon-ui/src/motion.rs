use crate::{Action, Appearance, EventCtx, Paint, Theme, Widget};
use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::Font;
use horizon_input::Event;
use horizon_tween::{MotionLease, UIRubberBand, UISpring, UISpringPreset};

/// Named duration tokens for UI micro-interactions, panels, and overlays (seconds).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionTokens {
    pub micro: f32,
    pub fast: f32,
    pub base: f32,
    pub slow: f32,
}

impl MotionTokens {
    pub const DEFAULT: Self = Self {
        micro: 0.09,
        fast: 0.14,
        base: 0.20,
        slow: 0.28,
    };

    /// Snappy spring preset (`response = 0.22`, `damping_ratio = 1.0`).
    #[must_use]
    pub const fn spring_snappy() -> UISpringPreset {
        UISpringPreset::new(0.22, 1.0)
    }

    /// Smooth spring preset (`response = 0.32`, `damping_ratio = 1.0`).
    #[must_use]
    pub const fn spring_smooth() -> UISpringPreset {
        UISpringPreset::new(0.32, 1.0)
    }

    /// Bouncy spring preset (`response = 0.38`, `damping_ratio = 0.82`).
    #[must_use]
    pub const fn spring_bouncy() -> UISpringPreset {
        UISpringPreset::new(0.38, 0.82)
    }
}

impl Default for MotionTokens {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Evaluates a CSS-style cubic-bezier timing curve `(x1, y1, x2, y2)` at normalized time `t`.
#[must_use]
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 || t >= 1.0 {
        return t;
    }
    let sample = |a1: f32, a2: f32, u: f32| -> f32 {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * a1 + 3.0 * inv * u * u * a2 + u * u * u
    };
    let slope = |a1: f32, a2: f32, u: f32| -> f32 {
        let inv = 1.0 - u;
        3.0 * inv * inv * a1 + 6.0 * inv * u * (a2 - a1) + 3.0 * u * u * (1.0 - a2)
    };
    let mut u = t;
    for _ in 0..6 {
        let dx = sample(x1, x2, u) - t;
        if dx.abs() <= 1e-5 {
            return sample(y1, y2, u).clamp(0.0, 1.0);
        }
        let d = slope(x1, x2, u);
        if d.abs() <= 1e-5 {
            break;
        }
        u = (u - dx / d).clamp(0.0, 1.0);
    }
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..12 {
        let mid = (lo + hi) * 0.5;
        if sample(x1, x2, mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    sample(y1, y2, (lo + hi) * 0.5).clamp(0.0, 1.0)
}

/// Standard UI easing `(0.2, 0.0, 0.0, 1.0)`.
#[must_use]
pub fn ease_standard(t: f32) -> f32 {
    cubic_bezier(0.2, 0.0, 0.0, 1.0, t)
}

/// Entering surface easing `(0.05, 0.7, 0.1, 1.0)`.
#[must_use]
pub fn ease_enter(t: f32) -> f32 {
    cubic_bezier(0.05, 0.7, 0.1, 1.0, t)
}

/// Exiting surface easing `(0.3, 0.0, 0.8, 0.15)`.
#[must_use]
pub fn ease_exit(t: f32) -> f32 {
    cubic_bezier(0.3, 0.0, 0.8, 0.15, t)
}

/// Whether any live motion lease needs another frame.
#[must_use]
pub fn has_active_motion() -> bool {
    MotionLease::active_count() != 0
}

fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn color_lerp(a: Color, b: Color, t: f32) -> Color {
    let t = clamp01(t);
    Color::rgba(
        lerp(a.r, b.r, t),
        lerp(a.g, b.g, t),
        lerp(a.b, b.b, t),
        lerp(a.a, b.a, t),
    )
}

/// Pure elastic overscroll state (C# `UIOverscroll` behavior), platform-independent.
/// Distances are in scroll units; drawing offset is [`shift`](Self::shift).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UIOverscroll {
    /// How far past the end it's drawn right now (past the bottom positive).
    pub stretch: f32,
    /// Current velocity in units/second (same sign convention as stretch).
    pub velocity: f32,
    pulled: f32,
    momentum_absorbed: bool,
    needs_frame: bool,
}

impl UIOverscroll {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub const RESPONSE: f32 = 0.32;
    pub const DAMPING: f32 = 1.0;
    pub const MOST: f32 = 32.0;
    pub const MAX_IMPACT_SPEED: f32 = 240.0;
    const MAX_STEP: f32 = 1.0 / 30.0;

    pub fn active(&self) -> bool {
        self.stretch != 0.0 || self.velocity != 0.0
    }

    pub fn held(&self) -> bool {
        self.pulled != 0.0
    }

    /// Whether the last interaction/step requested another animation frame.
    pub fn needs_frame(&self) -> bool {
        self.needs_frame
    }

    pub fn take_needs_frame(&mut self) -> bool {
        let v = self.needs_frame;
        self.needs_frame = false;
        v
    }

    fn request_frame(&mut self) {
        self.needs_frame = true;
    }

    pub fn band(pull: f32, extent: f32) -> f32 {
        UIRubberBand::clamp(pull, extent.min(Self::MOST), UIRubberBand::DEFAULT_COEFF)
    }

    pub fn unband(stretch: f32, extent: f32) -> f32 {
        UIRubberBand::unclamp(stretch, extent.min(Self::MOST), UIRubberBand::DEFAULT_COEFF)
    }

    /// Trackpad finger move while already past an end.
    /// Returns remaining move that should scroll content.
    pub fn hold(&mut self, move_by: f32, extent: f32) -> f32 {
        if self.pulled == 0.0 {
            if self.stretch == 0.0 {
                return move_by;
            }
            self.pulled = Self::unband(self.stretch, extent);
        }

        let next = self.pulled + move_by;
        if next == 0.0 || next.signum() != self.pulled.signum() {
            // Back through the end: clear band and hand the rest to scroll.
            self.stop();
            return next;
        }

        self.pulled = next;
        self.stretch = Self::band(next, extent);
        self.velocity = 0.0;
        self.request_frame();
        0.0
    }

    /// Pull past an end by `excess` (bottom positive).
    pub fn pull(&mut self, excess: f32, extent: f32) {
        if excess == 0.0 {
            return;
        }
        if self.pulled == 0.0 && self.stretch != 0.0 {
            self.pulled = Self::unband(self.stretch, extent);
        }
        self.pulled += excess;
        self.stretch = Self::band(self.pulled, extent);
        self.velocity = 0.0;
        self.request_frame();
    }

    /// Bounce after momentum hits an end.
    pub fn bounce(&mut self, velocity: f32, speed: f32) {
        if self.active() || self.momentum_absorbed || speed <= 0.0 || !velocity.is_finite() {
            return;
        }
        self.momentum_absorbed = true;
        self.velocity = (velocity * 0.25).clamp(-Self::MAX_IMPACT_SPEED, Self::MAX_IMPACT_SPEED);
        self.request_frame();
    }

    /// Apply a scroll delta with elastic ends.
    /// `precise` is trackpad/precise scrolling, `held` means finger contact, `gliding` means momentum.
    /// Returns false when a discrete/non-elastic scroll cannot move further.
    pub fn scroll(
        &mut self,
        position: &mut f32,
        mut move_by: f32,
        most: f32,
        extent: f32,
        speed: f32,
        precise: bool,
        held: bool,
        gliding: bool,
        wheel_dt: f32,
        page: bool,
    ) -> bool {
        let most = most.max(0.0);
        *position = (*position).clamp(0.0, most);

        if (self.stretch < 0.0 && *position > 0.5) || (self.stretch > 0.0 && *position < most - 0.5)
        {
            self.stop();
        }

        let elastic = precise && !page;
        if !elastic || (!held && !gliding) {
            if !elastic {
                self.stop();
            }
            let next = (*position + move_by).clamp(0.0, most);
            let moved = next != *position;
            *position = next;
            return moved;
        }

        if held {
            self.momentum_absorbed = false;
        }

        if held && speed > 0.0 {
            move_by = self.hold(move_by, extent);
        }
        if move_by == 0.0 {
            return true;
        }

        let target = *position + move_by;
        *position = target.clamp(0.0, most);
        let excess = target - *position;
        if excess == 0.0 || speed <= 0.0 {
            if excess == 0.0 {
                self.momentum_absorbed = false;
            }
            return true;
        }

        if held {
            self.pull(excess, extent);
        } else if !self.momentum_absorbed {
            let dt = wheel_dt.max(1.0 / 240.0);
            self.bounce(move_by / dt, speed);
        }
        true
    }

    fn let_go(&mut self) {
        self.pulled = 0.0;
        self.momentum_absorbed = true;
    }

    /// Advance spring return. `speed` is animation speed scale (0 disables motion).
    pub fn step(&mut self, dt: f32, speed: f32, held: bool, gliding: bool) {
        if !self.active() {
            self.pulled = 0.0;
            if !gliding && !held {
                self.momentum_absorbed = false;
            }
            return;
        }

        if speed <= 0.0 || dt <= 0.0 {
            self.stop();
            return;
        }

        if self.pulled != 0.0 {
            if held {
                return;
            }
            self.let_go();
            // release starts now, not from long idle dt
            let mut dt = dt;
            dt = dt.min(1.0 / 120.0);
            self.step_spring(dt, speed);
            return;
        }

        let dt = dt.min(Self::MAX_STEP);
        self.step_spring(dt, speed);
    }

    fn step_spring(&mut self, dt: f32, speed: f32) {
        let mut spring = UISpring::new(0.0);
        // Use spring as an integrator by setting current value/velocity manually.
        spring.set_value(self.stretch);
        spring.set_target(0.0);
        spring.set_velocity(self.velocity);
        let moving = spring.step_with(dt, Self::RESPONSE, Self::DAMPING, speed, 0.05);
        let most = Self::MOST.max(self.stretch.abs());
        self.stretch = spring.value().clamp(-most, most);
        self.velocity = spring.velocity();

        if !moving || (self.stretch.abs() < 0.05 && self.velocity.abs() < 2.0) {
            self.stop();
            return;
        }
        self.request_frame();
    }

    pub fn stop(&mut self) {
        self.stretch = 0.0;
        self.velocity = 0.0;
        self.pulled = 0.0;
    }

    /// Visual shift in layout units (content moves opposite scroll direction).
    pub fn shift(&self) -> Vec2 {
        Vec2::new(0.0, self.stretch)
    }
}

/// Paint-only entrance/exit animation state driven by a single clock.
///
/// The clock latches on the first [`tick`](Self::tick) after [`open`](Self::open) or
/// [`close`](Self::close) (never inside `open`/`close` itself) so frame-build time never eats
/// the start of an animation. UI motion `dt` is real time up to `0.25s`, so a window drawn ten
/// times a second still finishes on time; the host already shortens the first step after a sleep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Presence {
    open: bool,
    latched: bool,
    progress: f32,
    enter_duration: f32,
    exit_duration: f32,
    enter_scale: f32,
    exit_scale: f32,
    enter_drop: f32,
    exit_drop: f32,
}

impl Default for Presence {
    fn default() -> Self {
        Self::new(false)
    }
}

impl Presence {
    pub const MAX_DT: f32 = 0.25;
    pub const ENTER_DURATION: f32 = 0.18;
    pub const EXIT_DURATION: f32 = 0.12;

    #[must_use]
    pub const fn new(open: bool) -> Self {
        let p = if open { 1.0 } else { 0.0 };
        Self {
            open,
            latched: true,
            progress: p,
            enter_duration: Self::ENTER_DURATION,
            exit_duration: Self::EXIT_DURATION,
            enter_scale: 0.97,
            exit_scale: 0.98,
            enter_drop: 6.0,
            exit_drop: 4.0,
        }
    }

    #[must_use]
    pub const fn with_durations(mut self, enter: f32, exit: f32) -> Self {
        self.enter_duration = enter;
        self.exit_duration = exit;
        self
    }

    #[must_use]
    pub const fn with_transform(mut self, enter_scale: f32, enter_drop: f32) -> Self {
        self.enter_scale = enter_scale;
        self.enter_drop = enter_drop;
        self
    }

    /// Starts opening smoothly from the current progress.
    pub fn open(&mut self) {
        if self.open {
            return;
        }
        self.open = true;
        self.latched = false;
        if Appearance::motion_speed() <= 0.0 {
            self.progress = 1.0;
            self.latched = true;
        }
    }

    /// Starts closing smoothly from the current progress.
    pub fn close(&mut self) {
        if !self.open {
            return;
        }
        self.open = false;
        self.latched = false;
        if Appearance::motion_speed() <= 0.0 {
            self.progress = 0.0;
            self.latched = true;
        }
    }

    /// Snaps immediately to `open` without animating.
    pub fn snap(&mut self, open: bool) {
        self.open = open;
        self.progress = if open { 1.0 } else { 0.0 };
        self.latched = true;
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open
    }

    #[must_use]
    pub fn is_closing(&self) -> bool {
        !self.open && self.progress > 0.0
    }

    #[must_use]
    pub fn is_visible(&self) -> bool {
        self.open || self.progress > 0.0
    }

    #[must_use]
    pub fn is_animating(&self) -> bool {
        let target = if self.open { 1.0 } else { 0.0 };
        !self.latched || (self.progress - target).abs() > 0.0005
    }

    #[must_use]
    pub fn progress(&self) -> f32 {
        self.progress
    }

    /// Advances the single animation clock. Returns `true` while another frame is needed.
    pub fn tick(&mut self, dt: f32) -> bool {
        let speed = Appearance::motion_speed();
        let target = if self.open { 1.0 } else { 0.0 };
        if speed <= 0.0 {
            self.progress = target;
            self.latched = true;
            return false;
        }
        if !self.latched {
            // Latch on the first tick after open()/close() so build/layout work doesn't consume frame 1.
            self.latched = true;
            return true;
        }
        let step_dt = dt.clamp(0.0, Self::MAX_DT) * speed;
        let dur = if self.open {
            self.enter_duration
        } else {
            self.exit_duration
        }
        .max(0.001);
        let delta = step_dt / dur;
        if self.open {
            self.progress = (self.progress + delta).min(1.0);
        } else {
            self.progress = (self.progress - delta).max(0.0);
        }
        if (self.progress - target).abs() <= 0.0005 {
            self.progress = target;
            return false;
        }
        true
    }

    /// Returns `(opacity, scale, dy)` derived from the single progress clock.
    ///
    /// At `progress == 1.0`, returns `(1.0, 1.0, 0.0)` so the settled transform is identity.
    #[must_use]
    pub fn sample(&self) -> (f32, f32, f32) {
        if self.progress >= 1.0 {
            return (1.0, 1.0, 0.0);
        }
        if self.progress <= 0.0 {
            return (0.0, self.exit_scale, self.exit_drop);
        }
        if self.open {
            let e = ease_enter(self.progress);
            // Opacity reaches 1.0 in the first 65% of enter.
            let op = (self.progress / 0.65).clamp(0.0, 1.0);
            let opacity = ease_enter(op);
            let scale = lerp(self.enter_scale, 1.0, e);
            let dy = lerp(self.enter_drop, 0.0, e);
            (opacity, scale, dy)
        } else {
            // Exit runs from 1 -> 0 immediately from frame 1.
            let t = 1.0 - self.progress;
            let e = ease_exit(t);
            let opacity = (1.0 - e).clamp(0.0, 1.0);
            let scale = lerp(1.0, self.exit_scale, e);
            let dy = lerp(0.0, self.exit_drop, e);
            (opacity, scale, dy)
        }
    }
}

/// Spring-driven scroll easing with freewheel momentum detection (ports C# `Win32WheelFling`
/// and `UIScrollEase`), deterministic and platform-independent.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollEase {
    pub goal: Option<f32>,
    pub over: UIOverscroll,
    velocity: f32,
    needs_frame: bool,
    /// Configurable natural frequency (`26.0` general UI, `30.0` CodeEditor).
    omega: f32,
    /// Freewheel detector window state.
    has_wheel: bool,
    wheel_rate_hz: f32,
    wheel_quiet: f32,
    last_dir: f32,
    freewheel_vel: f32,
    freewheel_carry: f32,
    freewheel_max: f32,
    /// Fractional row remainder for `take_rows`.
    row_remainder: f32,
}

impl ScrollEase {
    #[must_use]
    pub fn new() -> Self {
        Self {
            omega: Self::OMEGA,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_omega(mut self, omega: f32) -> Self {
        self.set_omega(omega);
        self
    }

    pub fn set_omega(&mut self, omega: f32) {
        if omega.is_finite() && omega > 1.0 {
            self.omega = omega;
        }
    }

    pub const OMEGA: f32 = 40.0;
    pub const CODE_EDITOR_OMEGA: f32 = 42.0;
    const FREEWHEEL_WINDOW: f32 = 0.08;
    const FREEWHEEL_THRESHOLD_HZ: f32 = 8.0;
    const FREEWHEEL_QUIET_S: f32 = 0.14;
    const FREEWHEEL_MAX_MULT: f32 = 4.5;
    const FRICTION_ACTIVE: f32 = 5.5;
    const FRICTION_COAST: f32 = 11.0;
    const STOP_SPEED: f32 = 2.0;

    fn active_omega(&self) -> f32 {
        if self.omega > 1.0 {
            self.omega
        } else {
            Self::OMEGA
        }
    }

    pub fn needs_frame(&self) -> bool {
        self.needs_frame || self.goal.is_some() || self.over.active() || self.coasting()
    }

    pub fn take_needs_frame(&mut self) -> bool {
        let v = self.needs_frame || self.goal.is_some() || self.over.active() || self.coasting();
        self.needs_frame = false;
        let _ = self.over.take_needs_frame();
        v
    }

    pub(crate) fn coasting(&self) -> bool {
        self.freewheel_vel.abs() > Self::STOP_SPEED || self.freewheel_carry != 0.0
    }

    fn request_frame(&mut self) {
        self.needs_frame = true;
    }

    /// Wheel/discrete scroll: detects rapid freewheeling (`>= 8 notches/s` in `80ms` window)
    /// and switches seamlessly between critically-damped goal spring and momentum coasting.
    pub fn wheel(&mut self, now: f32, by: f32, most: f32) {
        self.over.stop();
        let most = most.max(0.0);
        let dir = if by > 0.0 {
            1.0
        } else if by < 0.0 {
            -1.0
        } else {
            0.0
        };
        if dir == 0.0 {
            return;
        }
        // Opposite notch immediately cancels prior momentum/velocity.
        if self.last_dir != 0.0 && dir != self.last_dir {
            self.velocity = 0.0;
            self.freewheel_vel = 0.0;
            self.freewheel_carry = 0.0;
            self.wheel_rate_hz = 0.0;
            self.goal = Some(now.clamp(0.0, most));
        }
        self.last_dir = dir;
        self.freewheel_max = most;
        if self.has_wheel && self.wheel_quiet <= Self::FREEWHEEL_WINDOW {
            self.wheel_rate_hz = (self.wheel_rate_hz + 1.0 / self.wheel_quiet.max(0.012)).min(80.0);
        } else if self.has_wheel && self.wheel_quiet <= Self::FREEWHEEL_QUIET_S {
            self.wheel_rate_hz *= 0.65;
        } else {
            // Cold first notch after silence always starts in notched spring mode.
            self.wheel_rate_hz = 0.0;
        }
        self.has_wheel = true;
        self.wheel_quiet = 0.0;

        if self.wheel_rate_hz >= Self::FREEWHEEL_THRESHOLD_HZ {
            let mult = (self.wheel_rate_hz / Self::FREEWHEEL_THRESHOLD_HZ)
                .clamp(1.0, Self::FREEWHEEL_MAX_MULT);
            let boost = by * mult * 4.5;
            self.freewheel_vel = (self.freewheel_vel * 0.5 + boost).clamp(-18_000.0, 18_000.0);
            self.freewheel_carry += self.goal.take().map_or(0.0, |goal| goal - now);
            self.velocity = 0.0;
            self.request_frame();
            return;
        }

        let origin = if let Some(g) = self.goal {
            if (g - now) * by < 0.0 {
                if self.velocity * by < 0.0 {
                    self.velocity = 0.0;
                }
                now.clamp(0.0, most)
            } else {
                g.clamp(0.0, most)
            }
        } else {
            now.clamp(0.0, most)
        };
        self.goal = Some((origin + by).clamp(0.0, most));
        self.request_frame();
    }

    /// Consumes whole discrete row steps from accumulated fractional wheel delta, preserving remainder.
    pub fn take_rows(&mut self, delta_px: f32, row_h: f32) -> i32 {
        if row_h <= 0.0 || !row_h.is_finite() {
            return 0;
        }
        self.row_remainder += delta_px / row_h;
        let whole = self.row_remainder.trunc() as i32;
        self.row_remainder -= whole as f32;
        whole
    }

    /// Precise/trackpad scroll. Returns false when outer scroll should consume.
    pub fn precise(
        &mut self,
        now: &mut f32,
        by: f32,
        most: f32,
        extent: f32,
        speed: f32,
        held: bool,
        gliding: bool,
        wheel_dt: f32,
        page: bool,
    ) -> bool {
        self.goal = None;
        self.velocity = 0.0;
        self.freewheel_vel = 0.0;
        self.freewheel_carry = 0.0;
        self.over.scroll(
            now, by, most, extent, speed, true, held, gliding, wheel_dt, page,
        )
    }

    pub fn to(&mut self, goal: f32, most: f32) {
        self.over.stop();
        self.freewheel_vel = 0.0;
        self.freewheel_carry = 0.0;
        self.goal = Some(goal.clamp(0.0, most.max(0.0)));
        self.request_frame();
    }

    pub fn stop(&mut self) {
        self.goal = None;
        self.velocity = 0.0;
        self.freewheel_vel = 0.0;
        self.freewheel_carry = 0.0;
        self.needs_frame = false;
        self.has_wheel = false;
        self.last_dir = 0.0;
        self.wheel_rate_hz = 0.0;
        self.row_remainder = 0.0;
        self.over.stop();
    }

    pub fn clamp(&mut self, most: f32) {
        self.freewheel_max = most.max(0.0);
        if let Some(goal) = self.goal {
            self.goal = Some(goal.clamp(0.0, self.freewheel_max));
        }
    }

    /// Step toward goal or coast freewheel momentum. Returns new position.
    pub fn step(&mut self, now: f32, dt: f32, speed: f32) -> f32 {
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let quiet_before = self.wheel_quiet;
        self.wheel_quiet += dt;
        if self.wheel_quiet > Self::FREEWHEEL_QUIET_S {
            self.wheel_rate_hz = 0.0;
        }
        if self.coasting() {
            if speed <= 0.0 {
                self.freewheel_vel = 0.0;
                let carry = std::mem::take(&mut self.freewheel_carry);
                return (now + carry).clamp(0.0, self.freewheel_max);
            }
            let active_dt = dt.min((Self::FREEWHEEL_QUIET_S - quiet_before).max(0.0));
            let mut travel = 0.0;
            for (time, friction) in [
                (active_dt, Self::FRICTION_ACTIVE),
                (dt - active_dt, Self::FRICTION_COAST),
            ] {
                let exponent = -friction * time * speed;
                let decay = exponent.exp();
                let consumed = -exponent.exp_m1();
                travel += (self.freewheel_vel / friction + self.freewheel_carry) * consumed;
                self.freewheel_vel *= decay;
                self.freewheel_carry *= decay;
            }
            if self.freewheel_carry.abs() <= 0.25 {
                travel += std::mem::take(&mut self.freewheel_carry);
            }
            let next = (now + travel).clamp(0.0, self.freewheel_max);
            if (next <= 0.0 && travel < 0.0) || (next >= self.freewheel_max && travel > 0.0) {
                self.freewheel_vel = 0.0;
                self.freewheel_carry = 0.0;
            } else if self.freewheel_vel.abs() <= Self::STOP_SPEED {
                self.freewheel_vel = 0.0;
            }
            return next;
        }
        let Some(goal) = self.goal else {
            return now;
        };
        // No motion: it is where it was going at once
        if speed <= 0.0 {
            self.goal = None;
            self.velocity = 0.0;
            return goal;
        }
        let step_dt = dt * speed;
        if step_dt <= 0.0 {
            return now;
        }
        let omega = self.active_omega();
        let x = now - goal;
        let temp = (self.velocity + omega * x) * step_dt;
        let exp = (-omega * step_dt).exp();
        self.velocity = (self.velocity - omega * temp) * exp;
        let next = goal + (x + temp) * exp;

        if (goal - next).abs() <= 0.75 && self.velocity.abs() <= 12.0 {
            self.goal = None;
            self.velocity = 0.0;
            return goal;
        }

        next
    }
}

/// High-level freewheel-aware smooth scroll state wrapping [`ScrollEase`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SmoothScroll {
    ease: ScrollEase,
    offset: f32,
}

impl SmoothScroll {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_omega(omega: f32) -> Self {
        Self {
            ease: ScrollEase::new().with_omega(omega),
            offset: 0.0,
        }
    }

    #[must_use]
    pub fn offset(&self) -> f32 {
        self.offset
    }

    #[must_use]
    pub fn painted_offset(&self) -> f32 {
        self.offset.round()
    }

    pub fn set_offset(&mut self, offset: f32, max: f32) {
        self.ease.stop();
        self.offset = offset.clamp(0.0, max.max(0.0));
    }

    pub fn wheel(&mut self, by: f32, max: f32) {
        self.ease.wheel(self.offset, by, max);
    }

    pub fn pixel(&mut self, by: f32, max: f32) {
        self.ease.stop();
        self.offset = (self.offset + by).clamp(0.0, max.max(0.0));
    }

    pub fn to(&mut self, goal: f32, max: f32) {
        self.ease.to(goal, max);
    }

    pub fn stop(&mut self) {
        self.ease.stop();
    }

    pub fn clamp(&mut self, max: f32) {
        let m = max.max(0.0);
        self.offset = self.offset.clamp(0.0, m);
        self.ease.clamp(m);
    }

    pub fn take_rows(&mut self, delta_px: f32, row_h: f32) -> i32 {
        self.ease.take_rows(delta_px, row_h)
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        self.ease.needs_frame()
    }

    /// Steps the scroll physics and returns `true` if offset changed or motion is still active.
    pub fn tick(&mut self, dt: f32, max: f32) -> bool {
        self.ease.clamp(max);
        let before = self.offset;
        let speed = Appearance::motion_speed();
        self.offset = self.ease.step(self.offset, dt, speed).clamp(0.0, max.max(0.0));
        let active = self.ease.take_needs_frame();
        (self.offset - before).abs() > 0.01 || active
    }
}
/// Small deterministic animation bridge for hover/press visuals.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HoverPressMotion {
    pub hover: f32,
    pub press: f32,
    pub hover_speed: f32,
    pub press_speed: f32,
}

impl Default for HoverPressMotion {
    fn default() -> Self {
        Self {
            hover: 0.0,
            press: 0.0,
            hover_speed: 12.0,
            press_speed: 18.0,
        }
    }
}

impl HoverPressMotion {
    pub fn new() -> Self {
        Self::default()
    }

    /// Advance toward target state. Returns true while still animating.
    pub fn step(&mut self, hovered: bool, pressed: bool, dt: f32) -> bool {
        let dt = dt.max(0.0);
        let th = if hovered { 1.0 } else { 0.0 };
        let tp = if hovered && pressed { 1.0 } else { 0.0 };
        self.hover = approach(self.hover, th, motion_delta(self.hover_speed, dt));
        self.press = approach(self.press, tp, motion_delta(self.press_speed, dt));
        (self.hover - th).abs() > 0.001 || (self.press - tp).abs() > 0.001
    }

    pub fn snap(&mut self, hovered: bool, pressed: bool) {
        self.hover = if hovered { 1.0 } else { 0.0 };
        self.press = if hovered && pressed { 1.0 } else { 0.0 };
    }
}

/// Deterministic opacity animation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpacityMotion {
    value: f32,
    target: f32,
    speed: f32,
}

impl Default for OpacityMotion {
    fn default() -> Self {
        Self {
            value: 1.0,
            target: 1.0,
            speed: 8.0,
        }
    }
}

impl OpacityMotion {
    pub fn new(value: f32) -> Self {
        let v = clamp01(value);
        Self {
            value: v,
            target: v,
            speed: 8.0,
        }
    }

    pub fn value(&self) -> f32 {
        self.value
    }
    pub fn target(&self) -> f32 {
        self.target
    }
    pub fn set_target(&mut self, target: f32) {
        self.target = clamp01(target);
    }
    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed.max(0.0);
    }
    pub fn snap(&mut self, value: f32) {
        self.value = clamp01(value);
        self.target = self.value;
    }

    /// Returns true while animating.
    pub fn step(&mut self, dt: f32) -> bool {
        self.value = approach(
            self.value,
            self.target,
            motion_delta(self.speed, dt.max(0.0)),
        );
        (self.value - self.target).abs() > 0.001
    }
}

/// Animated expand/collapse with spring-driven progress (0 collapsed .. 1 expanded).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExpandCollapseMotion {
    spring: UISpring,
    expanded: bool,
}

impl Default for ExpandCollapseMotion {
    fn default() -> Self {
        Self {
            spring: UISpring::new(1.0),
            expanded: true,
        }
    }
}

impl ExpandCollapseMotion {
    pub fn new(expanded: bool) -> Self {
        let v = if expanded { 1.0 } else { 0.0 };
        Self {
            spring: UISpring::new(v),
            expanded,
        }
    }

    pub fn expanded(&self) -> bool {
        self.expanded
    }
    pub fn progress(&self) -> f32 {
        clamp01(self.spring.value())
    }
    pub fn is_animating(&self) -> bool {
        !self.spring.is_settled()
    }

    pub fn set_expanded(&mut self, expanded: bool) {
        self.expanded = expanded;
        self.spring.set_target(if expanded { 1.0 } else { 0.0 });
    }

    pub fn toggle(&mut self) {
        self.set_expanded(!self.expanded);
    }

    pub fn snap(&mut self, expanded: bool) {
        self.expanded = expanded;
        self.spring.snap(if expanded { 1.0 } else { 0.0 });
    }

    /// Returns true while animating.
    pub fn step(&mut self, dt: f32) -> bool {
        let speed = Appearance::motion_speed();
        if speed <= 0.0 {
            self.spring.snap(self.spring.target());
            return false;
        }
        self.spring.step_with(dt, 0.28, 1.0, speed, 0.002)
    }

    pub fn expanded_height(&self, full_height: f32) -> f32 {
        (full_height * self.progress()).max(0.0)
    }
}

/// How far a value moves toward its goal in `dt` seconds at `rate` per second: all the way at once while motion
/// is reduced, and at the playback speed otherwise.
fn motion_delta(rate: f32, dt: f32) -> f32 {
    let speed = Appearance::motion_speed();
    if speed <= 0.0 {
        f32::INFINITY
    } else {
        rate * dt * speed
    }
}

fn approach(current: f32, target: f32, delta: f32) -> f32 {
    if !current.is_finite() || !target.is_finite() {
        return target;
    }
    let d = delta.max(0.0);
    if (target - current).abs() <= d {
        target
    } else if target > current {
        current + d
    } else {
        current - d
    }
}

/// A transient toast notification.
#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    pub text: String,
    pub age: f32,
    pub ttl: f32,
    pub alpha: f32,
    pub closing: bool,
    pub width: f32,
    pub tone: crate::theme::Tone,
    slide_t: f32,
}

impl Toast {
    pub fn new(text: impl Into<String>, ttl: f32) -> Self {
        Self {
            text: text.into(),
            age: 0.0,
            ttl: ttl.max(0.0),
            alpha: 0.0,
            closing: false,
            width: 320.0,
            tone: crate::theme::Tone::Accent,
            slide_t: 0.0,
        }
    }

    #[must_use]
    pub fn with_tone(mut self, tone: crate::theme::Tone) -> Self {
        self.tone = tone;
        self
    }

    pub fn is_dead(&self) -> bool {
        self.closing && self.alpha <= 0.001
    }
}

/// Toast stack widget with fade-in/out and redraw scheduling.
#[derive(Clone, Debug, Default)]
pub struct ToastStack {
    toasts: Vec<Toast>,
    pub max_visible: usize,
    pub fade_speed: f32,
    pub padding: f32,
    pub gap: f32,
    /// One width for every card, which wins over each toast's own. `None` leaves each as it is.
    width: Option<f32>,
    /// How big the text is written, a multiple of the control text size. Zero is the default size.
    text_scale: f32,
    /// The text size the skin gives body text, derived from the theme and kept apart from the
    /// explicit [`text_scale`](Self::text_scale). Layout, events and paint all use it, so a card
    /// is the size it is drawn.
    skin_px: f32,
    /// The corner radius the skin gives a card, derived from the theme.
    skin_radius: f32,
}

impl ToastStack {
    /// The text size of a toast at a text scale of one, in pixels.
    pub const TEXT_PX: f32 = 14.0;
    /// The text size of a toast that was given no scale, in pixels.
    const DEFAULT_TEXT_PX: f32 = 14.0;
    /// How far the text is from the edge of its card, across and down.
    const MARGIN: Vec2 = Vec2::new(12.0, 10.0);
    /// The height of a card of one line of text at the default size.
    const MIN_HEIGHT: f32 = 40.0;
    /// How round a card is when the skin says nothing, in pixels.
    const DEFAULT_RADIUS: f32 = crate::theme::ThemeMetrics::RADIUS_MD;
    /// Horizontal slide-in offset for entering/exiting cards, in pixels.
    const SLIDE_PX: f32 = 16.0;
    /// Width of the left semantic tone indicator bar, in pixels.
    const TONE_BAR_W: f32 = 3.0;

    pub fn new() -> Self {
        Self {
            toasts: Vec::new(),
            max_visible: 4,
            fade_speed: 6.0,
            padding: 12.0,
            gap: 8.0,
            width: None,
            text_scale: 0.0,
            skin_px: Self::DEFAULT_TEXT_PX,
            skin_radius: Self::DEFAULT_RADIUS,
        }
    }

    /// Sets the width of every card, see [`set_width`](Self::set_width).
    #[must_use]
    pub fn with_width(mut self, width: f32) -> Self {
        self.set_width(width);
        self
    }

    /// How wide every card is, in pixels, when the stack was given a width. A card is never
    /// wider than the room there is for it.
    #[must_use]
    pub fn width(&self) -> Option<f32> {
        self.width
    }

    /// Makes every card, those that are up already too, this wide. Zero, a negative or a
    /// non-finite width goes back to each toast's own.
    pub fn set_width(&mut self, width: f32) {
        self.width = (width.is_finite() && width > 0.0).then_some(width);
    }

    /// Sets how big the text is written, see [`set_text_scale`](Self::set_text_scale).
    #[must_use]
    pub fn with_text_scale(mut self, scale: f32) -> Self {
        self.set_text_scale(scale);
        self
    }

    /// How big the text is written, as a multiple of the control text size; zero for the
    /// default size.
    #[must_use]
    pub fn text_scale(&self) -> f32 {
        self.text_scale
    }

    /// Writes the text of every card at `scale` times the control text size. Zero, a negative
    /// or a non-finite scale goes back to the default size. Cards grow with it: the text wraps
    /// to the card and the card is as tall as its lines need.
    pub fn set_text_scale(&mut self, scale: f32) {
        self.text_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            0.0
        };
    }

    fn text_px(&self) -> f32 {
        if self.text_scale > 0.0 {
            Self::TEXT_PX * self.text_scale
        } else {
            if self.skin_px > 0.0 {
                self.skin_px
            } else {
                Self::DEFAULT_TEXT_PX
            }
        }
    }

    pub fn push(&mut self, text: impl Into<String>, ttl_seconds: f32) {
        self.push_tone(text, ttl_seconds, crate::theme::Tone::Accent);
    }

    pub fn push_tone(
        &mut self,
        text: impl Into<String>,
        ttl_seconds: f32,
        tone: crate::theme::Tone,
    ) {
        self.toasts
            .push(Toast::new(text, ttl_seconds).with_tone(tone));
        let keep = self.max_visible.max(1);
        if self.toasts.len() > keep {
            let drop = self.toasts.len() - keep;
            self.toasts.drain(0..drop);
        }
    }

    pub fn clear(&mut self) {
        self.toasts.clear();
    }

    pub fn len(&self) -> usize {
        self.toasts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.toasts.is_empty()
    }

    pub fn toasts(&self) -> &[Toast] {
        &self.toasts
    }

    /// Deterministic tick. Returns true if animation continues.
    pub fn tick_state(&mut self, dt: f32) -> bool {
        let dt = dt.max(0.0);
        let speed = Appearance::motion_speed();
        let dur = MotionTokens::DEFAULT.base.max(0.001);
        let mut animating = false;
        for t in &mut self.toasts {
            t.age += dt;
            if !t.closing && t.ttl > 0.0 && t.age >= t.ttl {
                t.closing = true;
            }
            let target = if t.closing { 0.0 } else { 1.0 };
            if speed <= 0.0 {
                t.alpha = target;
                t.slide_t = target;
            } else {
                let step = dt * speed / dur;
                if t.closing {
                    t.slide_t = (t.slide_t - step).max(0.0);
                    t.alpha = ease_exit(t.slide_t);
                } else {
                    t.slide_t = (t.slide_t + step).min(1.0);
                    t.alpha = ease_enter(t.slide_t);
                }
            }
            if (t.slide_t - target).abs() > 0.001 || (t.alpha - target).abs() > 0.001 {
                animating = true;
            }
            if !t.closing && t.ttl > 0.0 {
                animating = true; // needs timer for expiry
            }
        }
        self.toasts.retain(|t| !t.is_dead());
        animating
    }

    /// How wide the card of `toast` is within `bounds`.
    fn card_width(&self, toast: &Toast, bounds: Rect) -> f32 {
        self.width
            .unwrap_or(toast.width)
            .min((bounds.width - self.padding * 2.0).max(40.0))
    }

    /// The lines `toast` is written in. Without a font, or while the text is at the default
    /// size, it is one line.
    fn lines<'t>(&self, font: Option<&Font>, toast: &'t Toast, width: f32) -> Vec<&'t str> {
        match font {
            Some(font) if !toast.text.is_empty() => {
                let room = (width - Self::MARGIN.x * 2.0).max(1.0);
                let lines: Vec<&str> = font
                    .wrap(&toast.text, self.text_px(), room)
                    .into_iter()
                    .map(|r| toast.text[r].trim_end_matches(['\n', '\r']))
                    .collect();
                if lines.is_empty() {
                    vec![toast.text.as_str()]
                } else {
                    lines
                }
            }
            _ => vec![toast.text.as_str()],
        }
    }

    /// How tall the card of `toast` is: as tall as its lines need, and at least a card of one
    /// line at the default size.
    fn card_height(&self, font: Option<&Font>, toast: &Toast, width: f32) -> f32 {
        let Some(font) = font else {
            return Self::MIN_HEIGHT;
        };
        let lines = self.lines(Some(font), toast, width).len().max(1) as f32;
        (Self::MARGIN.y * 2.0 + lines * font.line_height(self.text_px())).max(Self::MIN_HEIGHT)
    }

    /// Where every card is in `bounds`, the oldest at the bottom and each above the one before.
    fn layout_cards(&self, font: Option<&Font>, bounds: Rect) -> Vec<Rect> {
        let mut bottom = bounds.bottom() - self.padding;
        self.toasts
            .iter()
            .map(|toast| {
                let w = self.card_width(toast, bounds);
                let h = self.card_height(font, toast, w);
                let rect = Rect::new(bounds.right() - self.padding - w, bottom - h, w, h);
                bottom -= h + self.gap;
                rect
            })
            .collect()
    }

    /// Dismisses the card at `point` of the stack in `bounds`, with every card one line high.
    /// Use [`dismiss_in`](Self::dismiss_in) with the font the stack is painted in, which
    /// knows how tall wrapped cards are.
    pub fn dismiss_at(&mut self, point: Vec2, bounds: Rect) -> bool {
        self.dismiss_with(None, point, bounds)
    }

    /// Dismisses the card at `point` of the stack in `bounds` written in `font`.
    pub fn dismiss_in(&mut self, font: &Font, point: Vec2, bounds: Rect) -> bool {
        self.dismiss_with(Some(font), point, bounds)
    }

    fn dismiss_with(&mut self, font: Option<&Font>, point: Vec2, bounds: Rect) -> bool {
        let cards = self.layout_cards(font, bounds);
        for (i, card) in cards.into_iter().enumerate().rev() {
            if card.contains(point) {
                self.toasts[i].closing = true;
                return true;
            }
        }
        false
    }
}

impl Widget for ToastStack {
    fn theme_changed(&mut self, theme: &Theme) {
        // From the base each time, never from what it was, so it cannot compound.
        self.skin_px = theme.text_size(Self::DEFAULT_TEXT_PX, crate::theme::TextRole::Body);
        self.skin_radius = theme.card_radius(Self::DEFAULT_RADIUS);
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x.max(0.0), available.y.max(0.0))
    }

    fn visual_outset(&self) -> f32 {
        crate::theme::Elevation::E3.outset()
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let px = self.text_px();
        let radius = if self.skin_radius >= 0.0 {
            self.skin_radius
        } else {
            Self::DEFAULT_RADIUS
        };
        let line = ctx.font.line_height(px);
        let cards = self.layout_cards(Some(ctx.font), ctx.bounds);
        for (toast, r) in self.toasts.iter().zip(cards) {
            let alpha = toast.alpha.clamp(0.0, 1.0);
            if alpha <= 0.001 {
                continue;
            }
            let slide_x = (1.0 - toast.alpha) * Self::SLIDE_PX;
            let card = r.translate(Vec2::new(slide_x, 0.0));
            let tone_color = ctx.theme.tone(toast.tone);
            ctx.canvas.with_opacity(alpha, |canvas| {
                crate::theme::paint_elevation(
                    canvas,
                    card,
                    radius,
                    ctx.theme.floating(),
                    crate::theme::Elevation::E3,
                    ctx.theme,
                );
                // 3px semantic tone bar clipped cleanly inside the card's left rounded edge.
                let bar = Rect::new(card.x, card.y, Self::TONE_BAR_W, card.height);
                canvas.rounded_rect_corners(bar, [radius, 0.0, 0.0, radius], tone_color);
                // Text inset clears the left tone bar.
                let mut at = Vec2::new(
                    card.x + Self::MARGIN.x + Self::TONE_BAR_W,
                    card.y + Self::MARGIN.y,
                );
                for text_line in self.lines(Some(ctx.font), toast, card.width - Self::TONE_BAR_W) {
                    let _ = canvas.text(ctx.font, text_line, at, px, ctx.theme.text);
                    at.y += line;
                }
            });
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            horizon_input::InputEvent::Pointer(p)
                if p.kind == horizon_input::PointerKind::Mouse
                    && p.phase == horizon_input::Phase::Down
                    && p.button == horizon_input::MouseButton::Left =>
            {
                if self.dismiss_in(&ctx.font, p.position, ctx.bounds) {
                    ctx.consume();
                    ctx.redraw();
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.tick_state(dt) {
            // Keep animating / expiry checks deterministic.
            ctx.redraw_after(1.0 / 60.0);
        }
    }
}

/// Example motion widget: hover/press animated button surface that emits Action::Pressed.
pub struct MotionButton {
    pub label: String,
    pub motion: HoverPressMotion,
    pub action: Option<Action>,
}

impl MotionButton {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            motion: HoverPressMotion::new(),
            action: None,
        }
    }

    pub fn with_action(mut self, action: Action) -> Self {
        self.action = Some(action);
        self
    }
}

impl Widget for MotionButton {
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let text = font.measure(&self.label, 14.0);
        Vec2::new(text.x + 24.0, (text.y + 16.0).max(32.0))
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let base = ctx.theme.surface;
        let hover = color_lerp(base, ctx.theme.accent, 0.18 * self.motion.hover);
        let pressed = color_lerp(hover, ctx.theme.accent, 0.22 * self.motion.press);
        let bg = if ctx.enabled {
            pressed
        } else {
            base.with_alpha(0.5)
        };
        ctx.canvas.rounded_rect(ctx.bounds, 8.0, bg);
        ctx.canvas
            .stroke_rect(ctx.bounds, 8.0, 1.0, ctx.theme.border);
        let text_size = ctx.font.measure(&self.label, 14.0);
        let tx = Vec2::new(
            ctx.bounds.x + (ctx.bounds.width - text_size.x) * 0.5,
            ctx.bounds.y + (ctx.bounds.height - text_size.y) * 0.5,
        );
        let fg = if ctx.enabled {
            ctx.theme.text
        } else {
            ctx.theme.muted
        };
        let _ = ctx.canvas.text(ctx.font, &self.label, tx, 14.0, fg);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            horizon_input::InputEvent::Pointer(p)
                if p.kind == horizon_input::PointerKind::Mouse
                    && p.phase == horizon_input::Phase::Down
                    && p.button == horizon_input::MouseButton::Left =>
            {
                if ctx.bounds.contains(p.position) && ctx.enabled {
                    ctx.focus();
                    ctx.capture();
                    ctx.consume();
                    ctx.redraw();
                }
            }
            horizon_input::InputEvent::Pointer(p)
                if p.kind == horizon_input::PointerKind::Mouse
                    && p.phase == horizon_input::Phase::Up
                    && p.button == horizon_input::MouseButton::Left =>
            {
                let inside = ctx.bounds.contains(p.position);
                ctx.release();
                if inside && ctx.enabled {
                    if let Some(action) = self.action.clone() {
                        ctx.emit(action);
                    } else {
                        ctx.emit(Action::Pressed);
                    }
                    ctx.consume();
                }
                ctx.redraw();
            }
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.motion.step(ctx.hovered, ctx.pressed, dt) {
            ctx.redraw_after(1.0 / 60.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overscroll_band_round_trip() {
        let b = UIOverscroll::band(100.0, 200.0);
        assert!(b > 0.0 && b < 200.0);
        let raw = UIOverscroll::unband(b, 200.0);
        assert!((raw - 100.0).abs() < 0.1);
    }

    #[test]
    fn overscroll_scroll_clamps_and_bounces() {
        let mut o = UIOverscroll::default();
        let mut pos = 0.0f32;
        let moved = o.scroll(
            &mut pos,
            -20.0,
            100.0,
            200.0,
            1.0,
            true,
            true,
            false,
            1.0 / 120.0,
            false,
        );
        assert!(moved);
        assert_eq!(pos, 0.0);
        assert!(o.stretch < 0.0); // pulled past top
        o.step(1.0 / 60.0, 1.0, false, false);
        assert!(o.active());
    }

    #[test]
    fn scroll_ease_moves_to_goal() {
        let mut s = ScrollEase::default();
        let mut pos = 0.0;
        s.wheel(pos, 120.0, 500.0);
        for _ in 0..6 {
            pos = s.step(pos, 1.0 / 60.0, 1.0);
        }
        assert!(
            pos >= 120.0 * 0.85,
            "smooth scroll should cover >=85% of a 120px step within 6 frames (100ms), got {pos:.2}"
        );
        for _ in 0..12 {
            pos = s.step(pos, 1.0 / 60.0, 1.0);
        }
        assert!((pos - 120.0).abs() < 0.01, "expected exact settle, got {pos:.3}");
        assert!(s.goal.is_none());
    }

    #[test]
    fn freewheel_keeps_the_unconsumed_notch() {
        let mut ease = ScrollEase::new();
        ease.wheel(100.0, 72.0, 3000.0);
        let now = ease.step(100.0, 1.0 / 120.0, 1.0);
        let carried = ease.goal.unwrap() - now;
        let mut no_carry = ease;
        no_carry.goal = None;
        ease.wheel(now, 72.0, 3000.0);
        no_carry.wheel(now, 72.0, 3000.0);
        assert!(ease.coasting());
        let (mut with, mut without) = (now, now);
        for _ in 0..240 {
            with = ease.step(with, 1.0 / 120.0, 1.0);
            without = no_carry.step(without, 1.0 / 120.0, 1.0);
        }
        assert!((with - without - carried).abs() < 0.05);
        assert!(!ease.coasting());
        ease.stop();
        assert!(!ease.needs_frame());
    }

    #[test]
    fn scroll_ease_uses_all_elapsed_time() {
        let mut spring = ScrollEase::new();
        spring.to(200.0, 1000.0);
        let mut divided = spring;
        let single = spring.step(0.0, 0.12, 1.0);
        let subdivided = (0..12).fold(0.0, |at, _| divided.step(at, 0.01, 1.0));
        assert!((single - subdivided).abs() < 0.01);
        assert!(single > 150.0);
    }

    #[test]
    fn hover_press_motion_animates() {
        let mut m = HoverPressMotion::default();
        assert!(m.step(true, false, 1.0 / 60.0));
        assert!(m.hover > 0.0);
        for _ in 0..120 {
            m.step(true, false, 1.0 / 60.0);
        }
        assert!((m.hover - 1.0).abs() < 0.01);
    }

    #[test]
    fn expand_collapse_progress() {
        let mut m = ExpandCollapseMotion::new(false);
        assert_eq!(m.progress(), 0.0);
        m.set_expanded(true);
        let mut moving = true;
        for _ in 0..240 {
            moving = m.step(1.0 / 60.0);
            if !moving {
                break;
            }
        }
        assert!(!moving);
        assert!((m.progress() - 1.0).abs() < 0.01);
        assert_eq!(m.expanded_height(100.0).round(), 100.0);
    }

    #[test]
    fn toast_stack_lifecycle() {
        // `ttl` is how long a toast stays before it fades (C# `Seconds`), so a toast is still on
        // screen and opaque a third of a second into a one second life.
        let mut t = ToastStack::new();
        t.push("hello", 1.0);
        assert_eq!(t.len(), 1);
        for _ in 0..20 {
            t.tick_state(1.0 / 60.0);
        }
        assert!(t.toasts()[0].alpha > 0.5);
        assert!(!t.toasts()[0].closing, "it has not lived its seconds yet");
        // Past its seconds (a little over one) it starts closing, which takes a sixth of a
        // second at the default fade speed, and once faded out it is gone.
        for _ in 0..45 {
            t.tick_state(1.0 / 60.0);
        }
        assert!(t.toasts()[0].closing, "past its seconds it closes");
        for _ in 0..120 {
            t.tick_state(1.0 / 60.0);
        }
        assert!(t.is_empty());
        // A life of zero seconds stays until it is closed.
        t.push("held", 0.0);
        for _ in 0..600 {
            t.tick_state(1.0 / 60.0);
        }
        assert_eq!(t.len(), 1);
    }
}

/// Slide direction for show/hide transitions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlideDirection {
    None,
    Left,
    Right,
    Up,
    Down,
}

/// Reusable slide-show/hide motion (C# UIComponent.Sliding semantics, portable).
/// Uses spring progress 0..1 and emits timed frame demand via EventCtx.
#[derive(Clone, Debug)]
pub struct SlideMotion {
    pub direction: SlideDirection,
    pub duration: f32,
    progress: UISpring,
    target: f32,
    visible: bool,
}

impl SlideMotion {
    pub fn new(direction: SlideDirection, visible: bool) -> Self {
        let v = if visible { 1.0 } else { 0.0 };
        Self {
            direction,
            duration: 0.28,
            progress: UISpring::new(v),
            target: v,
            visible,
        }
    }

    /// How quickly the spring answers: a little under the duration, as C# tunes it.
    fn response(&self) -> f32 {
        self.duration.max(0.06) * 0.65
    }

    pub fn visible(&self) -> bool {
        self.visible
    }
    pub fn amount(&self) -> f32 {
        self.progress.value().clamp(0.0, 1.0)
    }
    pub fn is_animating(&self) -> bool {
        !self.progress.is_settled()
    }

    pub fn set_visible(&mut self, visible: bool, instant: bool) {
        self.visible = visible;
        self.target = if visible { 1.0 } else { 0.0 };
        let reduced = MotionLease::reduced_motion();
        if instant || reduced || self.direction == SlideDirection::None || self.duration <= 0.0 {
            self.progress.snap(self.target);
        } else {
            self.progress.set_target(self.target);
        }
    }

    /// Advances the slide; true while it is still moving.
    pub fn step(&mut self, dt: f32) -> bool {
        if MotionLease::reduced_motion() && !self.progress.is_settled() {
            self.progress.snap(self.target);
            return true;
        }
        let response = self.response();
        self.progress.step(dt, response, 1.0)
    }

    /// Applies slide offset/clip amount to a bounds rect (content slides in/out).
    pub fn slid_bounds(&self, bounds: Rect, full: Vec2) -> Rect {
        let amount = self.amount();
        let w = full.x.max(0.0);
        let h = full.y.max(0.0);
        match self.direction {
            SlideDirection::None => bounds,
            SlideDirection::Left => Rect::new(
                bounds.right() - w * amount,
                bounds.y,
                w * amount,
                bounds.height,
            ),
            SlideDirection::Right => Rect::new(bounds.x, bounds.y, w * amount, bounds.height),
            SlideDirection::Down => Rect::new(
                bounds.x,
                bounds.bottom() - h * amount,
                bounds.width,
                h * amount,
            ),
            SlideDirection::Up => Rect::new(bounds.x, bounds.y, bounds.width, h * amount),
        }
    }

    /// For virtualized/measured layouts: shrink measured axis by slide amount.
    pub fn measure_size(&self, measured: Vec2) -> Vec2 {
        let amount = self.amount();
        match self.direction {
            SlideDirection::Left | SlideDirection::Right => {
                Vec2::new(measured.x * amount, measured.y)
            }
            SlideDirection::Up | SlideDirection::Down => Vec2::new(measured.x, measured.y * amount),
            SlideDirection::None => measured,
        }
    }
}

#[cfg(test)]
mod ten_hertz_tests {
    use super::Presence;

    #[test]
    fn a_180ms_entrance_drawn_ten_times_a_second_ends_within_300ms() {
        let mut presence = Presence::new(false);
        presence.open();
        let mut frames = 0;
        loop {
            frames += 1;
            if !presence.tick(0.1) {
                break;
            }
            assert!(frames < 3, "still animating after {frames} frames");
        }
        assert!(frames <= 3);
    }
}
