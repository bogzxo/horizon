//! Scroll, pinch, pressure, pen and multi-touch normalization, apart from any window.
//!
//! Ported from the C# `PreciseScroll`, `Touch` and the gesture half of `Mouse`. Everything
//! here is pure state: the host feeds `InputEvent`s into `InputState` and reads the
//! results back, so the same code replays scripted or recorded input identically.
use crate::{Modifiers, NOTCH_POINTS, Phase, Pointer, PointerKind, Scroll, ScrollPhase, ScrollUnit};
use glam::Vec2;

/// Replaces each non-finite component with zero.
pub(crate) fn finite2(v: Vec2) -> Vec2 {
    Vec2::new(
        if v.x.is_finite() { v.x } else { 0. },
        if v.y.is_finite() { v.y } else { 0. },
    )
}

/// Pressure or force as 0..=1, NaN and infinities read as no pressure.
pub fn normalize_pressure(pressure: f32) -> f32 {
    if pressure.is_finite() {
        pressure.clamp(0., 1.)
    } else {
        0.
    }
}

/// A platform's calibrated force against its maximum as 0..=1. A platform that cannot
/// report a maximum (`max <= 0`) hands over an already normalized value.
pub fn normalize_force(force: f64, max_possible: f64) -> f32 {
    if !force.is_finite() {
        return 0.;
    }
    let normalized = if max_possible.is_finite() && max_possible > 0. {
        force / max_possible
    } else {
        force
    };
    normalize_pressure(normalized as f32)
}

/// Pen tilt as degrees from perpendicular on each axis, within -90..=90.
pub fn normalize_tilt(tilt: Vec2) -> Vec2 {
    finite2(tilt).clamp(Vec2::splat(-90.), Vec2::splat(90.))
}

/// Pen tilt (degrees from perpendicular on X and Y) from the altitude and azimuth angles
/// (radians) of a platform that reports a pen that way. Altitude is measured from the
/// surface, so pi/2 is upright.
pub fn tilt_from_altitude(altitude: f32, azimuth: f32) -> Vec2 {
    if !altitude.is_finite() || !azimuth.is_finite() {
        return Vec2::ZERO;
    }
    let alt = altitude.clamp(0., std::f32::consts::FRAC_PI_2);
    if alt <= 1e-4 {
        // Lying flat, the direction is all that is left of the tilt.
        return Vec2::new(azimuth.cos().signum(), azimuth.sin().signum()) * 90.;
    }
    let (sin_a, cos_a) = alt.sin_cos();
    normalize_tilt(Vec2::new(
        (azimuth.cos() * cos_a).atan2(sin_a).to_degrees(),
        (azimuth.sin() * cos_a).atan2(sin_a).to_degrees(),
    ))
}

/// The arithmetic of trackpad (precise) scrolling and pinching.
///
/// A wheel notch is 1.0 in `InputState::scroll` and is worth [`NOTCH_POINTS`] layout
/// units. On macOS a precise device reports points scaled by 0.1 (one unit is
/// [`PreciseScroll::MAC_POINTS_PER_UNIT`] points), elsewhere fractions of a notch.
pub struct PreciseScroll;

impl PreciseScroll {
    pub const NOTCH_POINTS: f32 = NOTCH_POINTS;
    /// Points one SDL-style wheel unit is on a Mac for a precise device.
    pub const MAC_POINTS_PER_UNIT: f32 = 10.0;
    /// The largest change of size one pinch event is let make.
    pub const MAX_PINCH: f32 = 0.5;
    /// How long fallback momentum waits for the platform's own glide after a release.
    pub const NATIVE_GLIDE_WAIT: f64 = 0.065;
    /// How near a whole number a delta can be and still count as one.
    const WHOLE: f32 = 1e-3;

    /// The phase of a trackpad's scroll as AppKit's `NSEvent` says it. `phase` and
    /// `momentum` are `NSEventPhase` flags (began 1, stationary 2, changed 4, ended 8,
    /// cancelled 16, may begin 32).
    pub fn phase_of(phase: i64, momentum: i64) -> ScrollPhase {
        if phase & 1 != 0 {
            ScrollPhase::Touching
        } else if phase & 32 != 0 {
            ScrollPhase::MayBegin
        } else if momentum & (1 | 4 | 2) != 0 {
            ScrollPhase::Momentum
        } else if momentum & (8 | 16) != 0 {
            ScrollPhase::MomentumEnded
        } else if phase & (8 | 16) != 0 {
            ScrollPhase::Released
        } else if phase & (2 | 4) != 0 {
            ScrollPhase::Touching
        } else {
            ScrollPhase::None
        }
    }

    /// The earliest time (seconds) fallback momentum may start after a release was observed.
    pub fn fallback_glide_at(lifted_at: f64, wait_for_native: bool) -> f64 {
        if wait_for_native {
            lifted_at + Self::NATIVE_GLIDE_WAIT
        } else {
            lifted_at
        }
    }

    /// Whether a wheel delta is fractional, which no notched wheel makes.
    pub fn looks_precise(x: f32, y: f32) -> bool {
        let fractional = |v: f32| v.is_finite() && (v - v.round()).abs() > Self::WHOLE;
        fractional(x) || fractional(y)
    }

    /// Layout units a precise delta is worth.
    pub fn to_points(delta: f32, mac: bool) -> f32 {
        delta
            * if mac {
                Self::MAC_POINTS_PER_UNIT
            } else {
                NOTCH_POINTS
            }
    }

    /// The delta as notches, fractional for a precise one.
    pub fn to_notches(delta: f32, mac: bool) -> f32 {
        Self::to_points(delta, mac) / NOTCH_POINTS
    }

    /// The delta as notches for the platform this was compiled for.
    pub fn to_notches_here(delta: f32) -> f32 {
        Self::to_notches(delta, cfg!(target_os = "macos"))
    }

    /// The delta as notches when a layout unit is not a screen point: `units_per_point`
    /// units are a point (1 at 100%, 0.8 at 125%). Only a Mac's trackpad counts in points.
    pub fn to_notches_with(delta: f32, mac: bool, units_per_point: f32) -> f32 {
        let scale = if mac && units_per_point > 0. && units_per_point.is_finite() {
            units_per_point
        } else {
            1.
        };
        Self::to_notches(delta, mac) * scale
    }

    /// [`Self::to_notches_with`] for the platform this was compiled for.
    pub fn to_notches_at(delta: f32, units_per_point: f32) -> f32 {
        Self::to_notches_with(delta, cfg!(target_os = "macos"), units_per_point)
    }

    /// What a turn that zooms (Ctrl and the wheel) is worth in zoom steps: a whole notch is
    /// one step either way whatever its size, while a precise device's fractional tick is
    /// that fraction of a step, so zooming stays smooth.
    pub fn zoom_steps(notches: f32, precise: bool) -> f32 {
        if precise || notches.abs() < 1. {
            notches
        } else {
            notches.signum()
        }
    }

    /// The factor of a number of zoom steps (`step` is the factor of one).
    pub fn zoom_factor(steps: f32, step: f32) -> f32 {
        step.powf(steps)
    }

    /// The factor of a pinch event, where `magnification` is the change of size (0.02 for two
    /// per cent bigger). Clamped so a bad value does not send the zoom to its end.
    pub fn pinch_factor(magnification: f32) -> f32 {
        if !magnification.is_finite() {
            return 1.;
        }
        1. + magnification.clamp(-Self::MAX_PINCH, Self::MAX_PINCH)
    }

    /// What a smart zoom (two finger double tap) goes to: `larger` from the usual size, the
    /// usual size from anywhere else.
    pub fn smart_zoom_target(current: f32, usual: f32, larger: f32) -> f32 {
        if (current - usual).abs() < 0.02 * usual {
            larger
        } else {
            usual
        }
    }
}

/// Where a trackpad's scroll gesture is, for rubber banding at the ends: held by the
/// fingers, let go of, or gliding on the system's momentum.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScrollGesture {
    fingers_on: bool,
    interrupted: bool,
    ignore_native_glide: bool,
    glide_observed: bool,
    glide_ended: bool,
    precise: bool,
    released_at: Option<f64>,
    glide: Vec2,
    pages: Vec2,
    phase: ScrollPhase,
    /// The glide was stopped here. What the system still sends of it is left out.
    stopped: bool,
    /// Where the pointer was and which modifiers were held when the fingers began to move.
    began: Option<(Vec2, Modifiers)>,
}

impl ScrollGesture {
    /// Stops a glide, as a press does. True when one was going and has to be told its end.
    pub(crate) fn stop_glide(&mut self) -> bool {
        let gliding = self.phase == ScrollPhase::Momentum;
        if gliding || self.phase == ScrollPhase::Released {
            self.stopped = true;
        }
        gliding
    }
    /// Whether a scroll belongs to a glide that was stopped.
    pub(crate) fn is_over(&self, scroll: &Scroll) -> bool {
        self.stopped && matches!(scroll.phase, ScrollPhase::Momentum | ScrollPhase::MomentumEnded)
    }
    /// The pointer and the modifiers a scroll goes with. A glide keeps those of its swipe, so moving the
    /// pointer doesn't hand it to another view and pressing Command doesn't make a zoom of it.
    pub(crate) fn belongs_to(&mut self, scroll: &Scroll, mouse: Vec2, modifiers: Modifiers) -> (Vec2, Modifiers) {
        match scroll.phase {
            ScrollPhase::None => (mouse, modifiers),
            ScrollPhase::MayBegin => {
                self.began = None;
                (mouse, modifiers)
            }
            ScrollPhase::Touching => {
                if !self.fingers_on || self.began.is_none() {
                    self.began = Some((mouse, modifiers));
                }
                (mouse, modifiers)
            }
            ScrollPhase::Released | ScrollPhase::Momentum | ScrollPhase::MomentumEnded => {
                self.began.unwrap_or((mouse, modifiers))
            }
        }
    }
    /// Whether the fingers are on the trackpad.
    pub fn fingers_on(&self) -> bool {
        self.fingers_on
    }
    /// Whether this frame's scroll interrupted a glide (fingers touched down again).
    pub fn interrupted(&self) -> bool {
        self.interrupted
    }
    /// Whether any scroll this frame came from a precise device.
    pub fn precise(&self) -> bool {
        self.precise
    }
    /// The platform's own momentum this frame in notches, kept apart from `InputState::scroll`.
    pub fn glide(&self) -> Vec2 {
        self.glide
    }
    /// Whether the platform is reporting its own glide, so a fallback glide is not needed.
    pub fn native_glide_observed(&self) -> bool {
        self.glide_observed
    }
    /// Whether the platform said the glide is over this frame.
    pub fn glide_ended(&self) -> bool {
        self.glide_ended
    }
    /// When the fingers were seen to lift (event time, seconds), until they touch again.
    pub fn released_at(&self) -> Option<f64> {
        self.released_at
    }
    /// Scroll delivered by page this frame, in pages.
    pub fn pages(&self) -> Vec2 {
        self.pages
    }
    /// The phase of the latest scroll event that said one.
    pub fn phase(&self) -> ScrollPhase {
        self.phase
    }

    /// Takes one scroll event and returns what to add to the frame's wheel notches.
    pub(crate) fn hear(&mut self, scroll: &Scroll, time: f64) -> Vec2 {
        let delta = finite2(scroll.delta);
        if scroll.unit == ScrollUnit::Pages {
            self.pages += delta;
            return Vec2::ZERO;
        }
        let notches = if scroll.unit == ScrollUnit::Pixels {
            delta / NOTCH_POINTS
        } else {
            delta
        };
        if scroll.phase != ScrollPhase::None {
            self.phase = scroll.phase;
        }
        match scroll.phase {
            ScrollPhase::MayBegin | ScrollPhase::Touching => {
                self.interrupted |= scroll.phase == ScrollPhase::MayBegin || !self.fingers_on;
                self.fingers_on = scroll.phase == ScrollPhase::Touching;
                self.ignore_native_glide = true;
                self.glide_observed = false;
                self.glide_ended = false;
                self.glide = Vec2::ZERO;
                self.released_at = None;
                self.stopped = false;
            }
            ScrollPhase::Momentum | ScrollPhase::MomentumEnded => {
                if self.ignore_native_glide {
                    return Vec2::ZERO;
                }
                self.fingers_on = false;
                self.glide_observed = true;
                self.glide_ended = scroll.phase == ScrollPhase::MomentumEnded;
                self.glide += notches;
                return Vec2::ZERO;
            }
            ScrollPhase::Released => {
                if self.fingers_on {
                    self.released_at = Some(time);
                }
                self.fingers_on = false;
                self.ignore_native_glide = false;
            }
            ScrollPhase::None => {}
        }
        self.precise |= notches != Vec2::ZERO
            && (scroll.unit == ScrollUnit::Pixels
                || PreciseScroll::looks_precise(delta.x, delta.y)
                || matches!(scroll.phase, ScrollPhase::Touching | ScrollPhase::Released));
        notches
    }

    /// Lets go of fingers that were never said to come off (the window lost the pointer).
    pub(crate) fn release_fingers(&mut self) {
        self.fingers_on = false;
        self.ignore_native_glide = true;
        self.glide = Vec2::ZERO;
        self.glide_observed = false;
        self.glide_ended = false;
        self.released_at = None;
        self.interrupted = true;
    }

    pub(crate) fn end_frame(&mut self) {
        if self.glide_ended {
            self.glide_observed = false;
        }
        self.glide = Vec2::ZERO;
        self.glide_ended = false;
        self.pages = Vec2::ZERO;
        self.interrupted = false;
        self.precise = false;
    }
}

/// Steps made of a swipe, for what goes on by one at a time (a choice, a row). A trackpad sends dozens of
/// small events where a wheel sends one a notch.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SwipeSteps {
    rest: f32,
}

impl SwipeSteps {
    /// The whole steps of `each` points that `points` more make, with the sign of `points`.
    pub fn take(&mut self, points: f32, each: f32) -> i32 {
        if self.rest * points < 0. {
            self.rest = 0.;
        }
        self.rest += points / each;
        let whole = self.rest.trunc();
        self.rest -= whole;
        whole as i32
    }
}

/// Trackpad pinch, rotate, swipe, smart zoom and force-touch state.
#[derive(Debug, Clone, PartialEq)]
pub struct GestureState {
    magnify: f32,
    pinch: f32,
    smart_magnify: bool,
    swipe: Vec2,
    rotation: f32,
    force_click: bool,
    pressure: f32,
    pressure_stage: u8,
    last_stage: u8,
}

impl Default for GestureState {
    fn default() -> Self {
        Self {
            magnify: 0.,
            pinch: 1.,
            smart_magnify: false,
            swipe: Vec2::ZERO,
            rotation: 0.,
            force_click: false,
            pressure: 0.,
            pressure_stage: 0,
            last_stage: 0,
        }
    }
}

impl GestureState {
    /// Summed change of size this frame, each event clamped to `PreciseScroll::MAX_PINCH`.
    pub fn magnify(&self) -> f32 {
        self.magnify
    }
    /// The scale factor of this frame's pinches (product of each event's factor), 1 at rest.
    pub fn pinch_factor(&self) -> f32 {
        self.pinch
    }
    /// A two finger double tap happened this frame.
    pub fn smart_magnify(&self) -> bool {
        self.smart_magnify
    }
    /// Summed swipe delta this frame.
    pub fn swipe(&self) -> Vec2 {
        self.swipe
    }
    /// Summed rotation this frame, in the platform's units (winit reports degrees).
    pub fn rotation(&self) -> f32 {
        self.rotation
    }
    /// A force click (pressure stage 2, or an explicit event) happened this frame.
    pub fn force_click(&self) -> bool {
        self.force_click
    }
    /// Force Touch pressure within the active stage, 0..=1, 0 at stage 0.
    pub fn pressure(&self) -> f32 {
        self.pressure
    }
    /// Force Touch stage, 0..=2.
    pub fn pressure_stage(&self) -> u8 {
        self.pressure_stage
    }

    pub(crate) fn hear_magnify(&mut self, amount: f32) {
        if !amount.is_finite() {
            return;
        }
        self.magnify += amount.clamp(-PreciseScroll::MAX_PINCH, PreciseScroll::MAX_PINCH);
        self.pinch *= PreciseScroll::pinch_factor(amount);
    }
    pub(crate) fn hear_smart_magnify(&mut self) {
        self.smart_magnify = true;
    }
    pub(crate) fn hear_swipe(&mut self, delta: Vec2) {
        self.swipe += finite2(delta);
    }
    pub(crate) fn hear_rotate(&mut self, delta: f32) {
        if delta.is_finite() {
            self.rotation += delta;
        }
    }
    pub(crate) fn hear_force_click(&mut self) {
        self.force_click = true;
    }
    pub(crate) fn hear_pressure(&mut self, stage: u8, pressure: f32) {
        let stage = stage.min(2);
        if stage >= 2 && self.last_stage < 2 {
            self.force_click = true;
        }
        self.last_stage = stage;
        self.pressure_stage = stage;
        self.pressure = if stage == 0 {
            0.
        } else {
            normalize_pressure(pressure)
        };
    }
    /// The system took the gesture away (focus lost, pointer cancelled).
    pub(crate) fn cancel(&mut self) {
        self.pressure = 0.;
        self.pressure_stage = 0;
        self.last_stage = 0;
        self.force_click = false;
    }
    pub(crate) fn end_frame(&mut self) {
        self.magnify = 0.;
        self.pinch = 1.;
        self.smart_magnify = false;
        self.swipe = Vec2::ZERO;
        self.rotation = 0.;
        self.force_click = false;
    }
}

/// The last pen sample: tilt (degrees from perpendicular), eraser end and pressure.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PenSample {
    pub tilt: Vec2,
    pub eraser: bool,
    pub pressure: f32,
}

impl PenSample {
    /// Pen and mouse events update the sample (a mouse event means the pen left); touch
    /// events leave it alone so a hand resting beside a pen does not zero it.
    pub(crate) fn hear(&mut self, p: &Pointer) {
        match p.kind {
            PointerKind::Touch => {}
            PointerKind::Mouse => *self = Self::default(),
            PointerKind::Pen if p.phase == Phase::Cancel => *self = Self::default(),
            PointerKind::Pen => {
                *self = Self {
                    tilt: normalize_tilt(p.tilt),
                    eraser: p.eraser,
                    pressure: if p.phase == Phase::Up {
                        0.
                    } else {
                        normalize_pressure(p.pressure)
                    },
                }
            }
        }
    }
}

/// One finger (or pen) contact as of the current frame.
///
/// A contact that went down and came up between two frames is there for one frame with
/// both flags set, and a released one stays for the frame that hears of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TouchPoint {
    pub id: u64,
    pub kind: PointerKind,
    pub position: Vec2,
    pub pressure: f32,
    pub tilt: Vec2,
    pub eraser: bool,
    /// It went down since the last frame.
    pub was_pressed: bool,
    /// It came up since the last frame, or was cancelled.
    pub was_released: bool,
    /// The system took it away (a gesture of its own, focus lost): whatever it was doing
    /// should not finish.
    pub was_cancelled: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct TouchTracker {
    points: Vec<TouchPoint>,
}

impl TouchTracker {
    pub(crate) fn points(&self) -> &[TouchPoint] {
        &self.points
    }
    pub(crate) fn count(&self) -> usize {
        self.points.iter().filter(|p| !p.was_released).count()
    }
    pub(crate) fn get(&self, id: u64) -> Option<&TouchPoint> {
        self.points.iter().find(|p| p.id == id)
    }
    pub(crate) fn apply(&mut self, p: &Pointer) {
        let index = self.points.iter().position(|c| c.id == p.id);
        if p.phase == Phase::Down {
            let point = TouchPoint {
                id: p.id,
                kind: p.kind,
                position: p.position,
                pressure: normalize_pressure(p.pressure),
                tilt: normalize_tilt(p.tilt),
                eraser: p.eraser,
                was_pressed: true,
                was_released: false,
                was_cancelled: false,
            };
            match index {
                Some(i) => self.points[i] = point,
                None => self.points.push(point),
            }
        } else if let Some(i) = index {
            let c = &mut self.points[i];
            if c.was_released {
                return;
            }
            c.position = p.position;
            match p.phase {
                Phase::Up | Phase::Cancel => {
                    c.was_released = true;
                    c.was_cancelled |= p.phase == Phase::Cancel;
                    c.pressure = 0.;
                }
                _ => {
                    c.pressure = normalize_pressure(p.pressure);
                    c.tilt = normalize_tilt(p.tilt);
                    c.eraser = p.eraser;
                }
            }
        }
    }
    pub(crate) fn cancel_all(&mut self) {
        for c in self.points.iter_mut().filter(|c| !c.was_released) {
            c.was_released = true;
            c.was_cancelled = true;
            c.pressure = 0.;
        }
    }
    /// Frame boundary: released contacts are gone, new ones are no longer new.
    pub(crate) fn end_frame(&mut self) {
        self.points.retain(|p| !p.was_released);
        for p in &mut self.points {
            p.was_pressed = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_flags_match_appkit() {
        assert_eq!(PreciseScroll::phase_of(1, 0), ScrollPhase::Touching);
        assert_eq!(PreciseScroll::phase_of(32, 0), ScrollPhase::MayBegin);
        assert_eq!(PreciseScroll::phase_of(0, 4), ScrollPhase::Momentum);
        assert_eq!(PreciseScroll::phase_of(0, 8), ScrollPhase::MomentumEnded);
        assert_eq!(PreciseScroll::phase_of(8, 0), ScrollPhase::Released);
        assert_eq!(PreciseScroll::phase_of(4, 0), ScrollPhase::Touching);
        assert_eq!(PreciseScroll::phase_of(0, 0), ScrollPhase::None);
    }

    #[test]
    fn notches_and_zoom() {
        assert!(PreciseScroll::looks_precise(0.25, 0.));
        assert!(!PreciseScroll::looks_precise(2., -1.));
        assert_eq!(PreciseScroll::to_notches(96., false), 96.);
        assert_eq!(PreciseScroll::to_notches(4.8, true), 1.);
        assert_eq!(PreciseScroll::zoom_steps(3., false), 1.);
        assert_eq!(PreciseScroll::zoom_steps(0.3, false), 0.3);
        assert_eq!(PreciseScroll::zoom_steps(3., true), 3.);
        assert_eq!(PreciseScroll::pinch_factor(9.), 1.5);
        assert_eq!(PreciseScroll::pinch_factor(f32::NAN), 1.);
        assert_eq!(PreciseScroll::smart_zoom_target(1., 1., 2.), 2.);
        assert_eq!(PreciseScroll::smart_zoom_target(2., 1., 2.), 1.);
    }

    #[test]
    fn normalization_is_finite_and_bounded() {
        assert_eq!(normalize_pressure(f32::NAN), 0.);
        assert_eq!(normalize_pressure(7.), 1.);
        assert_eq!(normalize_force(5., 10.), 0.5);
        assert_eq!(normalize_force(0.25, 0.), 0.25);
        assert_eq!(
            normalize_tilt(Vec2::new(200., f32::NAN)),
            Vec2::new(90., 0.)
        );
        let upright = tilt_from_altitude(std::f32::consts::FRAC_PI_2, 1.);
        assert!(upright.length() < 1e-3);
    }
}
