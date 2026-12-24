//! White balance: which light is to look white, and the matrix that makes it so.

use glam::{DMat3, DVec2, DVec3, Mat3};

/// The light that already looks white, D65, in kelvin.
pub const NEUTRAL: f32 = 6500.0;
/// How far off the curve of daylight and lamps a tint of 1 is, in the CIE 1960 diagram.
const TINT: f64 = 0.05;
/// No part of the light that is to look white counts as less than this. Lamps below 2300 K and strong tints have next to
/// no blue, or less than sRGB can show, and what is left of it would turn into coloured noise.
const LEAST: f64 = 0.1;

/// Linear sRGB to XYZ (IEC 61966-2-1).
const TO_XYZ: DMat3 = DMat3::from_cols_array(&[
    0.4124, 0.2126, 0.0193, 0.3576, 0.7152, 0.1192, 0.1805, 0.0722, 0.9505,
]);
/// Of a glowing body, in the CIE 1960 diagram (Krystek 1985).
fn glowing(t: f64) -> DVec2 {
    DVec2::new(
        (0.860117757 + 1.54118254e-4 * t + 1.28641212e-7 * t * t) / (1.0 + 8.42420235e-4 * t + 7.08145163e-7 * t * t),
        (0.317398726 + 4.22806245e-5 * t + 4.20481691e-8 * t * t) / (1.0 - 2.89741816e-5 * t + 1.61456053e-7 * t * t),
    )
}
/// Of daylight, in the same diagram (CIE 015). The names of its lights are older than the last change of a constant in
/// Planck's law, so 6500 stands for 6504 K.
fn daylight(t: f64) -> DVec2 {
    let k = 1000.0 / (t * 1.4388 / 1.4380);
    let x = if t <= 7000.0 {
        ((-4.6070 * k + 2.9678) * k + 0.09911) * k + 0.244063
    } else {
        ((-2.0064 * k + 1.9018) * k + 0.24748) * k + 0.237040
    };
    into_1960(DVec2::new(x, (-3.0 * x + 2.870) * x - 0.275))
}
fn into_1960(c: DVec2) -> DVec2 {
    DVec2::new(4.0 * c.x, 6.0 * c.y) / (-2.0 * c.x + 12.0 * c.y + 3.0)
}
/// Lamps below 4000 K, daylight above 5000 K, and a mixture between them, as IES TM-30 has it.
fn curve(t: f64) -> DVec2 {
    glowing(t).lerp(daylight(t.max(4000.0)), ((t - 4000.0) / 1000.0).clamp(0.0, 1.0))
}

/// Linear sRGB of a light of this temperature, with a luminance of 1. `tint` above 0 is greener, and below 0 more magenta.
pub(crate) fn light(temperature: f32, tint: f32) -> DVec3 {
    let t = f64::from(temperature).clamp(1500.0, 20_000.0);
    let along = curve(t - 1.0) - curve(t + 1.0);
    // Across the curve, towards green.
    let across = DVec2::new(-along.y, along.x).normalize();
    let c = curve(t) + across * f64::from(tint.clamp(-1.0, 1.0)) * TINT;
    let c = DVec2::new(3.0 * c.x, 2.0 * c.y) / (2.0 * c.x - 8.0 * c.y + 4.0);
    TO_XYZ.inverse() * xyz(c)
}
fn xyz(c: DVec2) -> DVec3 {
    DVec3::new(c.x, c.y, 1.0 - c.x - c.y) / c.y
}

/// Turns linear sRGB so that a light of this temperature and tint comes out white, with a gain for each channel. The
/// renderer multiplies light and paint channel by channel too, so this gives every paint the colour that its texture has.
/// An adaptation of the eye's cones, as Bradford's, does that only for greys here, and turns red walls pink.
pub(super) fn balance(temperature: f32, tint: f32) -> Mat3 {
    if temperature == NEUTRAL && tint == 0.0 {
        return Mat3::IDENTITY;
    }
    DMat3::from_diagonal(1.0 / light(temperature, tint).max(DVec3::splat(LEAST))).as_mat3()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How far a colour is from grey, by its largest and smallest channel.
    fn cast(c: DVec3) -> f64 {
        c.max_element() / c.min_element() - 1.0
    }

    #[test]
    fn lights_are_where_the_tables_have_them() {
        // Illuminant A and three others from the CIE's tables, as x and y.
        for (t, x, y) in [(2856.0, 0.44758, 0.40745), (5500.0, 0.33242, 0.34743), (6500.0, 0.31272, 0.32903), (7500.0, 0.29902, 0.31485)] {
            let c = curve(t);
            let expected = into_1960(DVec2::new(x, y));
            assert!(c.distance(expected) < 2e-4, "{t} K: {c}, not {expected}");
        }
        let steps: Vec<_> = (15..200).map(|t| curve(f64::from(t) * 100.0)).collect();
        assert!(steps.windows(2).all(|p| p[1].x < p[0].x), "warmer to colder without a turn");
    }

    #[test]
    fn neutral_changes_nothing() {
        assert_eq!(balance(NEUTRAL, 0.0), Mat3::IDENTITY);
        let near = balance(NEUTRAL + 0.01, 0.0);
        assert!(near.abs_diff_eq(Mat3::IDENTITY, 1e-3), "no jump beside the neutral setting: {near}");
    }

    #[test]
    fn the_light_that_is_set_becomes_white() {
        for t in [2500.0, 2700.0, 3000.0, 4000.0, 4500.0, 5500.0, 9000.0, 20_000.0] {
            let white = balance(t, 0.0).as_dmat3() * light(t, 0.0);
            assert!((white - DVec3::ONE).abs().max_element() < 1e-3, "{t} K: {white}");
        }
        // Where sRGB has no such light, the image gets no more than ten times as much of anything.
        for t in [1500.0, 2000.0, 3000.0, 5000.0, 20_000.0] {
            for tint in [-1.0, -0.3, 0.5, 1.0] {
                let gain = balance(t, tint) * glam::Vec3::ONE;
                assert!(gain.min_element() > 0.0 && gain.max_element() <= 10.001, "{t} K, {tint}: {gain}");
            }
        }
        let lamp = light(3000.0, 0.0);
        assert!(lamp.x > lamp.y && lamp.y > lamp.z);
        let half = balance(4000.0, 0.0).as_dmat3() * lamp;
        assert!(half.x > half.y && half.y > half.z && cast(half) > 0.3 && cast(half) < cast(lamp), "{half}");
        // A light that is greener than the one set stays green, so more tint makes an image more magenta.
        let green = balance(5000.0, 0.0).as_dmat3() * light(5000.0, 0.5);
        let magenta = balance(5000.0, 0.5).as_dmat3() * light(5000.0, 0.0);
        assert!(green.y > green.x.max(green.z) && magenta.y < magenta.x.min(magenta.z));
    }

    /// With Bradford's cones the red one came out as (0.58, 0.11, 0.10).
    #[test]
    fn paint_has_the_colour_of_its_texture_under_the_light_that_is_set() {
        for t in [2500.0, 3000.0, 5000.0, 9000.0] {
            for paint in [DVec3::new(0.45, 0.10, 0.06), DVec3::new(0.08, 0.20, 0.04), DVec3::new(0.05, 0.10, 0.40)] {
                let seen = balance(t, 0.0).as_dmat3() * (paint * light(t, 0.0));
                assert!((seen / paint - DVec3::ONE).abs().max_element() < 0.01, "{t} K: {seen}, not {paint}");
            }
        }
    }
}
