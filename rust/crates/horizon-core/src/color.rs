use glam::Vec4;
use std::{fmt, str::FromStr};

/// Why text was not a color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorParseError {
    /// Not 3, 4, 6 or 8 hex digits after an optional `#`.
    Length(usize),
    /// A character that is not a hex digit.
    Digit(char),
}

impl fmt::Display for ColorParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Length(n) => write!(f, "expected 3, 4, 6 or 8 hex digits, found {n}"),
            Self::Digit(c) => write!(f, "{c:?} is not a hex digit"),
        }
    }
}

impl std::error::Error for ColorParseError {}

/// Straight-alpha color. UI colors use sRGB values. Convert RGB to linear before lighting.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const WHITE: Self = Self::rgb8(255, 255, 255);
    pub const BLACK: Self = Self::rgb8(0, 0, 0);
    pub const TRANSPARENT: Self = Self::rgba8(0, 0, 0, 0);
    pub const RED: Self = Self::rgb8(255, 0, 0);
    pub const GREEN: Self = Self::rgb8(0, 255, 0);
    pub const BLUE: Self = Self::rgb8(0, 0, 255);
    pub const YELLOW: Self = Self::rgb8(255, 255, 0);
    pub const CYAN: Self = Self::rgb8(0, 255, 255);
    pub const MAGENTA: Self = Self::rgb8(255, 0, 255);
    pub const GRAY: Self = Self::rgb8(128, 128, 128);
    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }
    pub const fn rgb(r: f32, g: f32, b: f32) -> Self {
        Self::rgba(r, g, b, 1.)
    }
    pub const fn rgba8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self::rgba(
            r as f32 / 255.,
            g as f32 / 255.,
            b as f32 / 255.,
            a as f32 / 255.,
        )
    }
    pub const fn rgb8(r: u8, g: u8, b: u8) -> Self {
        Self::rgba8(r, g, b, 255)
    }
    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }
    pub const fn to_array(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }
    pub fn to_rgba8(self) -> [u8; 4] {
        self.to_array().map(|v| (v * 255.).round() as u8)
    }
    pub fn to_packed(self) -> u32 {
        u32::from_le_bytes(self.to_rgba8())
    }
    pub const fn from_packed(value: u32) -> Self {
        let [r, g, b, a] = value.to_le_bytes();
        Self::rgba8(r, g, b, a)
    }
    /// Parses `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`, the `#` optional.
    pub fn from_hex(text: &str) -> Result<Self, ColorParseError> {
        let digits = text.trim().trim_start_matches('#');
        let mut values = [0u8; 8];
        let mut count = 0;
        for c in digits.chars() {
            let value = c.to_digit(16).ok_or(ColorParseError::Digit(c))?;
            if count == values.len() {
                return Err(ColorParseError::Length(digits.chars().count()));
            }
            values[count] = value as u8;
            count += 1;
        }
        let pair = |i: usize| values[i] << 4 | values[i + 1];
        let short = |i: usize| values[i] * 17;
        Ok(match count {
            3 => Self::rgb8(short(0), short(1), short(2)),
            4 => Self::rgba8(short(0), short(1), short(2), short(3)),
            6 => Self::rgb8(pair(0), pair(2), pair(4)),
            8 => Self::rgba8(pair(0), pair(2), pair(4), pair(6)),
            n => return Err(ColorParseError::Length(n)),
        })
    }

    /// `#rrggbb`, or `#rrggbbaa` when not fully opaque.
    pub fn to_hex(self) -> String {
        let [r, g, b, a] = self.to_rgba8();
        if a == 255 {
            format!("#{r:02x}{g:02x}{b:02x}")
        } else {
            format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
        }
    }

    /// From hue in degrees and saturation, value and alpha in 0 to 1.
    pub fn from_hsva(hue: f32, saturation: f32, value: f32, alpha: f32) -> Self {
        let h = hue.rem_euclid(360.) / 60.;
        let s = saturation.clamp(0., 1.);
        let v = value.clamp(0., 1.);
        let channel = |n: f32| {
            let k = (n + h) % 6.;
            v - v * s * k.min(4. - k).clamp(0., 1.)
        };
        Self::rgba(channel(5.), channel(3.), channel(1.), alpha)
    }

    /// Hue in degrees, then saturation, value and alpha in 0 to 1.
    pub fn to_hsva(self) -> [f32; 4] {
        let max = self.r.max(self.g).max(self.b);
        let min = self.r.min(self.g).min(self.b);
        let delta = max - min;
        let hue = if delta <= f32::EPSILON {
            0.
        } else if max == self.r {
            60. * ((self.g - self.b) / delta).rem_euclid(6.)
        } else if max == self.g {
            60. * ((self.b - self.r) / delta + 2.)
        } else {
            60. * ((self.r - self.g) / delta + 4.)
        };
        let saturation = if max <= f32::EPSILON { 0. } else { delta / max };
        [hue, saturation, max, self.a]
    }

    /// Relative luminance of the sRGB color, 0 for black to 1 for white.
    pub fn luminance(self) -> f32 {
        let l = self.linear();
        0.2126 * l.r + 0.7152 * l.g + 0.0722 * l.b
    }

    /// Every channel pinned to 0 through 1.
    pub fn clamped(self) -> Self {
        Vec4::from(self).clamp(Vec4::ZERO, Vec4::ONE).into()
    }

    /// This color drawn over `below`, straight alpha in and out.
    pub fn over(self, below: Self) -> Self {
        let a = self.a + below.a * (1. - self.a);
        if a <= 0. {
            return Self::TRANSPARENT;
        }
        let mix = |top: f32, bottom: f32| (top * self.a + bottom * below.a * (1. - self.a)) / a;
        Self::rgba(
            mix(self.r, below.r),
            mix(self.g, below.g),
            mix(self.b, below.b),
            a,
        )
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        Vec4::from(self).lerp(other.into(), t).into()
    }
    pub fn premultiplied(self) -> Self {
        Self::rgba(self.r * self.a, self.g * self.a, self.b * self.a, self.a)
    }
    pub fn linear(self) -> Self {
        let f = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        Self::rgba(f(self.r), f(self.g), f(self.b), self.a)
    }
    pub fn srgb(self) -> Self {
        let f = |v: f32| {
            if v <= 0.0031308 {
                v * 12.92
            } else {
                1.055 * v.powf(1. / 2.4) - 0.055
            }
        };
        Self::rgba(f(self.r), f(self.g), f(self.b), self.a)
    }
}
impl From<Vec4> for Color {
    fn from(c: Vec4) -> Self {
        Self::rgba(c.x, c.y, c.z, c.w)
    }
}
impl From<Color> for Vec4 {
    fn from(c: Color) -> Self {
        Self::from_array(c.to_array())
    }
}
impl From<[u8; 4]> for Color {
    fn from([r, g, b, a]: [u8; 4]) -> Self {
        Self::rgba8(r, g, b, a)
    }
}
impl FromStr for Color {
    type Err = ColorParseError;
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::from_hex(text)
    }
}
impl std::ops::Mul<f32> for Color {
    type Output = Self;
    fn mul(self, rhs: f32) -> Self {
        (Vec4::from(self) * rhs).into()
    }
}
impl std::ops::Add for Color {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        (Vec4::from(self) + Vec4::from(rhs)).into()
    }
}
impl std::ops::Mul for Color {
    type Output = Self;
    fn mul(self, rhs: Self) -> Self {
        (Vec4::from(self) * Vec4::from(rhs)).into()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrips_every_channel() {
        for c in 0..=255 {
            let s = Color::rgba8(c, 255 - c, 194, c);
            assert_eq!(s.linear().srgb().to_rgba8(), s.to_rgba8());
            assert_eq!(Color::from_packed(s.to_packed()), s);
        }
        assert_eq!(Color::RED.to_packed(), 0xff0000ff);
    }
}
