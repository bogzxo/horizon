//! Per-window optical accents, scoped to the calling thread's paint/tick.
use crate::Color;
use std::cell::Cell;

thread_local! { static HEADROOM: Cell<f32> = const { Cell::new(1.0) }; }

/// UI drawing helpers for authored RGB colors. Alpha always remains coverage.
pub struct UiHdr;

impl UiHdr {
    /// SDR by default. Include this value's bits in retained paint keys for emissive content.
    pub fn effective_headroom() -> f32 {
        HEADROOM.get()
    }

    /// Temporarily use the display and power policy's effective budget. Nested
    /// windows and unwinding both restore the previous budget.
    pub fn with_headroom<T>(headroom: f32, draw: impl FnOnce() -> T) -> T {
        struct Restore(f32);
        impl Drop for Restore {
            fn drop(&mut self) {
                HEADROOM.set(self.0);
            }
        }
        let h = if headroom.is_finite() && headroom > 1.01 {
            headroom
        } else {
            1.
        };
        let _restore = Restore(HEADROOM.replace(h));
        draw()
    }

    /// Interpolate the authored gain range over one to three whites.
    pub fn emissive_boost(min: f32, max: f32) -> f32 {
        let h = Self::effective_headroom();
        if h <= 1.01 || !min.is_finite() || !max.is_finite() {
            return 1.;
        }
        let t = ((h - 1.) * 0.5).clamp(0., 1.);
        (min + (max - min) * t).clamp(1., h)
    }

    /// Apply the selected gain without saturating RGB or scaling alpha.
    pub fn boost_rgb(color: Color, boost: f32) -> Color {
        if !boost.is_finite() || boost <= 1.001 {
            color
        } else {
            Color::rgba(color.r * boost, color.g * boost, color.b * boost, color.a)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unwind_restores_outer_window() {
        UiHdr::with_headroom(2., || {
            let result = std::panic::catch_unwind(|| UiHdr::with_headroom(3., || panic!("paint")));
            assert!(result.is_err());
            assert_eq!(UiHdr::effective_headroom(), 2.);
        });
    }

    #[test]
    fn nested_windows_restore_and_invalid_reports_are_sdr() {
        assert_eq!(UiHdr::effective_headroom(), 1.);
        UiHdr::with_headroom(2., || {
            assert_eq!(UiHdr::emissive_boost(1., 2.), 1.5);
            assert_eq!(UiHdr::emissive_boost(3., 5.), 2.);
            for h in [1.01, -1., f32::NAN, f32::INFINITY] {
                assert_eq!(
                    UiHdr::with_headroom(h, || UiHdr::emissive_boost(2., 3.)),
                    1.
                );
            }
            assert_eq!(UiHdr::effective_headroom(), 2.);
        });
        assert_eq!(UiHdr::effective_headroom(), 1.);
        let c = Color::rgba(1., 0.5, 0., 0.25);
        assert_eq!(UiHdr::boost_rgb(c, 2.), Color::rgba(2., 1., 0., 0.25));
        assert_eq!(UiHdr::boost_rgb(c, 1.001), c);
    }
}
