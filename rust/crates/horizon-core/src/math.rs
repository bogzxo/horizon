//! Scalar helpers and the ways snapshots of common values are blended, after C# `Interpolate`.
use glam::{Vec2, Vec3, Vec4};

use crate::{Color, Insets, Rect, threading::Blendable};

/// `from + (to - from) * amount`, unclamped.
#[inline]
pub fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    from + (to - from) * amount
}

/// Where `value` sits between `from` and `to`, 0 at `from` and 1 at `to`. Zero when they are equal.
#[inline]
pub fn inverse_lerp(from: f32, to: f32, value: f32) -> f32 {
    let span = to - from;
    if span == 0. {
        0.
    } else {
        (value - from) / span
    }
}

/// Maps `value` from one range onto another, unclamped.
#[inline]
pub fn remap(value: f32, from_min: f32, from_max: f32, to_min: f32, to_max: f32) -> f32 {
    lerp(to_min, to_max, inverse_lerp(from_min, from_max, value))
}

/// Hermite ease between 0 at `edge0` and 1 at `edge1`.
#[inline]
pub fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = inverse_lerp(edge0, edge1, value).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Steps `current` toward `target` by at most `max_delta` without overshooting.
#[inline]
pub fn move_toward(current: f32, target: f32, max_delta: f32) -> f32 {
    let delta = target - current;
    if delta.abs() <= max_delta.abs() {
        target
    } else {
        current + delta.signum() * max_delta.abs()
    }
}

/// Whether two values are within `tolerance` of each other.
#[inline]
pub fn approx_eq(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs() <= tolerance
}

/// An angle in degrees wrapped into `[-180, 180)`.
#[inline]
pub fn wrap_degrees(angle: f32) -> f32 {
    (angle + 180.).rem_euclid(360.) - 180.
}

/// An angle in radians wrapped into `[-pi, pi)`.
#[inline]
pub fn wrap_radians(angle: f32) -> f32 {
    (angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

/// Blends two angles in degrees the short way round: 350 to 10 goes through 0.
pub fn lerp_degrees(from: f32, to: f32, amount: f32) -> f32 {
    let mut difference = (to - from) % 360.;
    if difference > 180. {
        difference -= 360.;
    } else if difference < -180. {
        difference += 360.;
    }
    from + difference * amount
}

/// Blends two angles in radians the short way round.
pub fn lerp_radians(from: f32, to: f32, amount: f32) -> f32 {
    from + wrap_radians(to - from) * amount
}

/// Blends two colors packed a byte a channel, channel by channel, rounding to nearest.
pub fn lerp_packed_color(from: u32, to: u32, amount: f32) -> u32 {
    if from == to {
        return from;
    }
    let (from, to) = (from.to_le_bytes(), to.to_le_bytes());
    let mut out = [0u8; 4];
    for ((out, a), b) in out.iter_mut().zip(from).zip(to) {
        let (a, b) = (f32::from(a), f32::from(b));
        *out = (a + (b - a) * amount + 0.5).clamp(0., 255.) as u8;
    }
    u32::from_le_bytes(out)
}

/// For values that change in steps: what it was until the moment, then all the way at what it is.
#[inline]
pub fn hold<T>(from: T, to: T, amount: f32) -> T {
    if amount >= 1. { to } else { from }
}

impl Blendable for Vec2 {
    fn blend(from: Self, to: Self, amount: f32) -> Self {
        from.lerp(to, amount)
    }
}

impl Blendable for Vec3 {
    fn blend(from: Self, to: Self, amount: f32) -> Self {
        from.lerp(to, amount)
    }
}

impl Blendable for Vec4 {
    fn blend(from: Self, to: Self, amount: f32) -> Self {
        from.lerp(to, amount)
    }
}

impl Blendable for Color {
    fn blend(from: Self, to: Self, amount: f32) -> Self {
        from.lerp(to, amount)
    }
}

impl Blendable for Rect {
    fn blend(from: Self, to: Self, amount: f32) -> Self {
        from.lerp(to, amount)
    }
}

impl Blendable for Insets {
    fn blend(from: Self, to: Self, amount: f32) -> Self {
        Self::new(
            lerp(from.left, to.left, amount),
            lerp(from.top, to.top, amount),
            lerp(from.right, to.right, amount),
            lerp(from.bottom, to.bottom, amount),
        )
    }
}
