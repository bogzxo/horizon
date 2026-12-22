//! The last step of the lit pass, `rollOff` of `Horizon/shaders/renderer2d/deferred.slang`.
//!
//! A colour is left as it is up to 80% of the peak. What is over it is rolled off towards the
//! peak by the exponential shoulder `knee + head * (1 - exp(-(brightest - knee) / head))`, and
//! the colour as a whole is brought down by its brightest channel, so what is lit too brightly
//! keeps the hue of the light instead of going white. The peak is C# `MaxPeak` (default 1).
//!
//! The Rust pass keeps the alpha of the scene it lights. C# returns 1: it lights a G-buffer
//! that is opaque, while a Rust host may light a target that is deliberately transparent (a
//! window with an acrylic backdrop, an overlay), which is why the alpha is not forced.

use glam::Vec3;

/// C# `DeferredRenderer2D.MaxPeak`.
pub const DEFAULT_MAX_PEAK: f32 = 1.0;

/// `rollOff(color, maxPeak)` of C# `deferred.slang`. A `max_peak` of 0 or less (the shader
/// guards with 0.001) is a peak of 1.
pub fn roll_off(color: Vec3, max_peak: f32) -> Vec3 {
    let peak = if max_peak > 0.001 { max_peak } else { 1.0 };
    let knee = 0.8 * peak;
    let brightest = color.x.max(color.y).max(color.z);
    if brightest <= knee {
        return color;
    }
    let head = (peak - knee).max(0.001);
    let rolled = knee + head * (1.0 - (-(brightest - knee) / head).exp());
    color * (rolled / brightest)
}

/// What the renderer hands the shader: C# `MathF.Max(MaxPeak, 0.001f)`, a number that is not
/// one is the default.
pub(crate) fn clamped_peak(max_peak: f32) -> f32 {
    if max_peak.is_finite() {
        max_peak.max(0.001)
    } else {
        DEFAULT_MAX_PEAK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_up_to_the_knee_are_left_alone() {
        for c in [Vec3::ZERO, Vec3::new(0.1, 0.5, 0.79), Vec3::splat(0.8)] {
            assert_eq!(roll_off(c, 1.0), c);
        }
    }

    #[test]
    fn what_is_over_the_knee_rolls_off_towards_the_peak_and_keeps_its_hue() {
        // head = 0.2, a brightest channel of 1.0 comes to 0.8 + 0.2 * (1 - exp(-1)).
        let rolled = roll_off(Vec3::new(1.0, 0.5, 0.25), 1.0);
        let expected = 0.8 + 0.2 * (1.0 - (-1.0f32).exp());
        assert!((rolled.x - expected).abs() < 1e-6, "{rolled:?}");
        // The whole colour is scaled, so the ratios of the channels are the ones of the light.
        assert!((rolled.y / rolled.x - 0.5).abs() < 1e-6);
        assert!((rolled.z / rolled.x - 0.25).abs() < 1e-6);
        // Much brighter does not pass the peak.
        let bright = roll_off(Vec3::new(40.0, 20.0, 10.0), 1.0);
        assert!(
            bright.max_element() <= 1.0 && bright.x > 0.999,
            "{bright:?}"
        );
    }

    #[test]
    fn the_peak_moves_the_knee_and_a_bad_one_is_one() {
        // A peak of 2 leaves colours up to 1.6 as they are.
        assert_eq!(roll_off(Vec3::splat(1.5), 2.0), Vec3::splat(1.5));
        assert_eq!(
            roll_off(Vec3::splat(1.0), 0.0),
            roll_off(Vec3::splat(1.0), 1.0)
        );
        assert_eq!(clamped_peak(-3.0), 0.001);
        assert_eq!(clamped_peak(f32::NAN), DEFAULT_MAX_PEAK);
    }
}
