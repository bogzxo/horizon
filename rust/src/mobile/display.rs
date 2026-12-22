//! What a phone's screen is like: the surface in pixels, its density, and the part of it the
//! system's bars, cutout and rounded corners leave to the game (the safe area). Pure arithmetic over
//! numbers the platform adapters read, so every rule here is checked on any machine.
//!
//! C# `AndroidDisplayInfo` / `IosDisplayInfo` (size, density, refresh rate) are the reference. C#
//! draws under the cutout and has no safe-area rule; the safe area here is an addition the
//! Rust hosts need because `winit` hands the game the whole surface.

use crate::core::{Insets, Rect};
use crate::desktop::DisplayTimingInfo;
use glam::Vec2;

/// A pixel rectangle by its edges, in one coordinate space (the surface's, or the screen's).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PixelRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PixelRect {
    #[must_use]
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// From an origin and a size, saturating at `i32::MAX`.
    #[must_use]
    pub fn from_origin_size(origin: [i32; 2], size: [u32; 2]) -> Self {
        let far = |o: i32, s: u32| o.saturating_add(i32::try_from(s).unwrap_or(i32::MAX));
        Self::new(
            origin[0],
            origin[1],
            far(origin[0], size[0]),
            far(origin[1], size[1]),
        )
    }

    #[must_use]
    pub const fn width(self) -> i64 {
        self.right as i64 - self.left as i64
    }

    #[must_use]
    pub const fn height(self) -> i64 {
        self.bottom as i64 - self.top as i64
    }
}

/// How much of each edge of the surface the system covers, in physical pixels. All zero where
/// nothing covers the screen (a desktop, a browser) and for a surface that is not fullscreen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SafeArea {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl SafeArea {
    pub const NONE: Self = Self {
        left: 0.0,
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
    };

    /// The insets that take `outer` (the whole surface or screen) down to `inner` (what is
    /// usable). A negative edge, an inner rect that sticks out of the outer one, is no inset. An
    /// inner rect with nothing in it, or none of the outer one, is no information, so no inset
    /// rather than a screen with nothing left to draw on.
    #[must_use]
    pub fn between(outer: PixelRect, inner: PixelRect) -> Self {
        if outer.width() <= 0 || outer.height() <= 0 || inner.width() <= 0 || inner.height() <= 0 {
            return Self::NONE;
        }
        let edge = |value: i64| value.max(0) as f32;
        let area = Self {
            left: edge(i64::from(inner.left) - i64::from(outer.left)),
            top: edge(i64::from(inner.top) - i64::from(outer.top)),
            right: edge(i64::from(outer.right) - i64::from(inner.right)),
            bottom: edge(i64::from(outer.bottom) - i64::from(inner.bottom)),
        };
        // Insets that leave nothing are a rect from another coordinate space, not a screen
        if f64::from(area.left + area.right) >= outer.width() as f64
            || f64::from(area.top + area.bottom) >= outer.height() as f64
        {
            return Self::NONE;
        }
        area
    }

    #[must_use]
    pub fn is_none(&self) -> bool {
        *self == Self::NONE
    }

    /// The larger of each edge, for adding the soft keyboard to the bars.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    /// In logical pixels, the unit the engine's canvases and layouts use. `scale` is physical
    /// pixels to a logical one; a value that is not finite and positive leaves the pixels as they are.
    #[must_use]
    pub fn to_logical(self, scale: f64) -> Insets {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale as f32
        } else {
            1.0
        };
        Insets::new(
            self.left / scale,
            self.top / scale,
            self.right / scale,
            self.bottom / scale,
        )
    }

    /// The rectangle of a logical viewport of `size` that is inside the safe area. Never negative.
    #[must_use]
    pub fn usable(self, size: Vec2, scale: f64) -> Rect {
        let insets = self.to_logical(scale);
        Rect::new(
            insets.left,
            insets.top,
            (size.x - insets.horizontal()).max(0.0),
            (size.y - insets.vertical()).max(0.0),
        )
    }
}

/// Which way the surface is turned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Orientation {
    #[default]
    Portrait,
    Landscape,
}

impl Orientation {
    /// A square surface counts as portrait, as a phone's natural way.
    #[must_use]
    pub const fn of(pixels: [u32; 2]) -> Self {
        if pixels[0] > pixels[1] {
            Self::Landscape
        } else {
            Self::Portrait
        }
    }
}

/// The surface the engine draws into as of one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MobileDisplay {
    /// What is drawn into, in physical pixels.
    pub pixels: [u32; 2],
    /// Physical pixels to a logical one: Android's density, iOS's scale.
    pub scale: f64,
    /// What the display reports for its refresh, unknown when it reports none.
    pub timing: DisplayTimingInfo,
}

impl Default for MobileDisplay {
    fn default() -> Self {
        Self {
            pixels: [0, 0],
            scale: 1.0,
            timing: DisplayTimingInfo::UNKNOWN,
        }
    }
}

impl MobileDisplay {
    /// A scale that is not finite and positive is 1, as a platform that cannot say.
    #[must_use]
    pub fn new(pixels: [u32; 2], scale: f64, timing: DisplayTimingInfo) -> Self {
        Self {
            pixels,
            scale: if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                1.0
            },
            timing,
        }
    }

    /// The surface in logical pixels (C# `AndroidDisplayInfo.LogicalSize`).
    #[must_use]
    pub fn logical_size(&self) -> Vec2 {
        Vec2::new(
            (f64::from(self.pixels[0]) / self.scale) as f32,
            (f64::from(self.pixels[1]) / self.scale) as f32,
        )
    }

    #[must_use]
    pub const fn orientation(&self) -> Orientation {
        Orientation::of(self.pixels)
    }

    /// Android's density bucket in dots an inch (320 at xhdpi), a logical measure and not the
    /// panel's real inches. Meaningful only where `scale` is Android's density.
    #[must_use]
    pub fn density_dpi(&self) -> u32 {
        (self.scale * 160.0).round() as u32
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pixels[0] == 0 || self.pixels[1] == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: PixelRect = PixelRect::new(0, 0, 2400, 1080);

    #[test]
    fn a_content_rect_inside_the_screen_gives_the_bars() {
        let area = SafeArea::between(SCREEN, PixelRect::new(84, 0, 2316, 1020));
        assert_eq!(
            area,
            SafeArea {
                left: 84.0,
                top: 0.0,
                right: 84.0,
                bottom: 60.0
            }
        );
    }

    #[test]
    fn a_full_rect_is_no_inset() {
        assert!(SafeArea::between(SCREEN, SCREEN).is_none());
    }

    #[test]
    fn a_rect_sticking_out_is_no_inset() {
        assert!(SafeArea::between(SCREEN, PixelRect::new(-10, -10, 2500, 1100)).is_none());
    }

    #[test]
    fn an_empty_or_far_rect_is_no_information() {
        assert!(SafeArea::between(SCREEN, PixelRect::default()).is_none());
        assert!(SafeArea::between(SCREEN, PixelRect::new(3000, 0, 3100, 100)).is_none());
        assert!(SafeArea::between(PixelRect::default(), SCREEN).is_none());
    }

    #[test]
    fn a_screen_with_an_offset_origin_counts_from_it() {
        let outer = PixelRect::from_origin_size([10, 20], [1170, 2532]);
        let inner = PixelRect::from_origin_size([10, 20 + 141], [1170, 2532 - 141 - 102]);
        let area = SafeArea::between(outer, inner);
        assert_eq!(
            area,
            SafeArea {
                left: 0.0,
                top: 141.0,
                right: 0.0,
                bottom: 102.0
            }
        );
    }

    #[test]
    fn logical_insets_divide_by_the_scale() {
        let insets = SafeArea {
            left: 90.0,
            top: 60.0,
            right: 0.0,
            bottom: 30.0,
        }
        .to_logical(3.0);
        assert_eq!(insets, Insets::new(30.0, 20.0, 0.0, 10.0));
    }

    #[test]
    fn a_bad_scale_leaves_the_pixels() {
        let insets = SafeArea {
            left: 9.0,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
        };
        assert_eq!(insets.to_logical(0.0).left, 9.0);
        assert_eq!(insets.to_logical(f64::NAN).left, 9.0);
    }

    #[test]
    fn usable_is_the_viewport_less_the_insets() {
        let area = SafeArea {
            left: 60.0,
            top: 30.0,
            right: 60.0,
            bottom: 90.0,
        };
        let rect = area.usable(Vec2::new(800.0, 360.0), 3.0);
        assert_eq!(rect, Rect::new(20.0, 10.0, 760.0, 320.0));
    }

    #[test]
    fn usable_is_never_negative() {
        let area = SafeArea {
            left: 500.0,
            top: 0.0,
            right: 500.0,
            bottom: 0.0,
        };
        assert_eq!(area.usable(Vec2::new(100.0, 100.0), 1.0).width, 0.0);
    }

    #[test]
    fn union_takes_the_larger_edge() {
        let bars = SafeArea {
            left: 0.0,
            top: 48.0,
            right: 0.0,
            bottom: 24.0,
        };
        let keyboard = SafeArea {
            bottom: 700.0,
            ..SafeArea::NONE
        };
        assert_eq!(
            bars.union(keyboard),
            SafeArea {
                left: 0.0,
                top: 48.0,
                right: 0.0,
                bottom: 700.0
            }
        );
    }

    #[test]
    fn display_numbers() {
        let d = MobileDisplay::new([2400, 1080], 2.625, DisplayTimingInfo::UNKNOWN);
        assert_eq!(d.orientation(), Orientation::Landscape);
        assert_eq!(d.density_dpi(), 420);
        assert!((d.logical_size().x - 914.285_7).abs() < 0.01);
        assert_eq!(
            MobileDisplay::new([1, 1], -1.0, DisplayTimingInfo::UNKNOWN).scale,
            1.0
        );
        assert_eq!(Orientation::of([1080, 1080]), Orientation::Portrait);
    }
}
