//! The reach of a light on a point, against numbers worked out by hand from the C# sources
//! (no adapter, no Rust formula is used to make an expected value):
//!
//! * `Horizon/shaders/lighting/direct.slang` `lightReach`: a point or spot light is `toLight =
//!   position - point`, nothing at `d² >= r²`, else `falloff = (1 - d² / r²)²`; a spot also
//!   multiplies by `smoothstep(cosOuter, cosInner, dot(-toLight, direction) / d)` and is nothing at
//!   0; a directional light has `falloff = 1` and `toLight = -direction * reach`; `reach =
//!   intensity * falloff * shadow`.
//! * `directLight`: `light += color * reach * facing`, `facing = hasNormal ? clamp(dot(normal,
//!   direction) / max(direction.z, 0.05), 0, 2) : 1`, `direction = normalize(float3(toLight,
//!   height))`, `hasNormal = dot(normal.xy, normal.xy) > 0.0025`, and `glow += color * (reach *
//!   falloff * glow * glowScale)`.
//! * `DeferredRenderer2D.TryCollect`: `outer = clamp(ConeAngle, 0, tau) / 2`, `inner = outer *
//!   (1 - clamp(ConeSoftness, 0.01, 1))`, and the cosines of both.
//!
//! The tolerance is 1e-4: every value is a handful of f32 operations on numbers of at most 1.
#![cfg(not(target_arch = "wasm32"))]

use glam::{Vec2, Vec3};
use horizon_lighting::{Light2D, Lighting2D, surface_facing};

const WHITE: Vec3 = Vec3::ONE;

fn near(got: f32, want: f32) {
    assert!((got - want).abs() < 1e-4, "{got} against {want}");
}

fn reach_at(light: Light2D, point: Vec2) -> Option<f32> {
    let mut scene = Lighting2D::new(Vec3::ZERO);
    scene.add_light(light);
    let light = scene.lights[0];
    scene.light_reach(&light, 0, point).map(|r| r.reach)
}

#[test]
fn a_point_light_fades_with_one_minus_distance_squared_over_radius_squared_squared() {
    let lamp = Light2D::point(Vec2::ZERO, WHITE, 40.0, 1.0);
    // The pixel at a fifth of the radius: (1 - 0.2²)² = 0.96² = 0.9216. The linear curve this
    // replaced gave 0.8 x 0.8 = 0.64.
    near(reach_at(lamp, Vec2::new(8.0, 0.0)).unwrap(), 0.9216);
    near(reach_at(lamp, Vec2::ZERO).unwrap(), 1.0);
    // Half the radius: (1 - 0.25)² = 0.5625.
    near(reach_at(lamp, Vec2::new(0.0, -20.0)).unwrap(), 0.5625);
    // Three fifths of a 3-4-5 triangle: d = 30, (1 - 0.5625)² = 0.19140625.
    near(reach_at(lamp, Vec2::new(18.0, 24.0)).unwrap(), 0.19140625);
    // At the radius and beyond there is nothing, not a tiny number.
    assert_eq!(reach_at(lamp, Vec2::new(40.0, 0.0)), None);
    assert_eq!(reach_at(lamp, Vec2::new(100.0, 0.0)), None);
    // The intensity multiplies.
    let bright = Light2D::point(Vec2::ZERO, WHITE, 40.0, 1.5);
    near(reach_at(bright, Vec2::new(0.0, 20.0)).unwrap(), 0.84375);
}

#[test]
fn another_attenuation_is_a_rust_extension_and_two_is_the_c_sharp_curve() {
    assert_eq!(Light2D::default().attenuation, 2.0);
    let at = Vec2::new(8.0, 0.0);
    let mut lamp = Light2D::point(Vec2::ZERO, WHITE, 40.0, 1.0);
    lamp.attenuation = 1.0;
    near(reach_at(lamp, at).unwrap(), 0.96);
    lamp.attenuation = 3.0;
    near(reach_at(lamp, at).unwrap(), 0.884736);
}

#[test]
fn a_spot_is_the_falloff_times_the_smoothstep_between_the_outer_and_inner_cone() {
    // An outer angle of an eighth turn and the default softness 0.5: outer = 45 degrees, inner = 22.5
    // degrees, cosOuter = 0.70710678, cosInner = 0.92387953.
    let spot = Light2D::spot(
        Vec2::ZERO,
        0.0,
        std::f32::consts::FRAC_PI_4,
        WHITE,
        40.0,
        1.0,
    );
    // Straight ahead at 10: (1 - 100 / 1600)² = 0.87890625.
    let ahead = 0.87890625;
    near(reach_at(spot, Vec2::new(10.0, 0.0)).unwrap(), ahead);
    // On the outer edge the smoothstep is 0 and the light is nothing; behind it too.
    assert_eq!(reach_at(spot, Vec2::new(-10.0, 0.0)), None);
    let outer = std::f32::consts::FRAC_PI_4;
    assert_eq!(
        reach_at(
            spot,
            Vec2::new(10.0 * outer.cos(), 10.0 * outer.sin() * 1.0001)
        ),
        None
    );
    // Halfway between the two cosines (0.815493155) the smoothstep is 0.5.
    let angle = 0.815493155f32.acos();
    near(
        reach_at(spot, Vec2::new(10.0 * angle.cos(), 10.0 * angle.sin())).unwrap(),
        0.5 * ahead,
    );
    // Inside the inner cone it is 1: 20 degrees, cos = 0.93969262 >= 0.92387953.
    let inside = 20.0f32.to_radians();
    near(
        reach_at(spot, Vec2::new(10.0 * inside.cos(), 10.0 * inside.sin())).unwrap(),
        ahead,
    );
    // The cone is aimed by the direction: aimed up the same point is out.
    let up = Light2D::spot(
        Vec2::ZERO,
        std::f32::consts::FRAC_PI_2,
        std::f32::consts::FRAC_PI_4,
        WHITE,
        40.0,
        1.0,
    );
    assert_eq!(reach_at(up, Vec2::new(10.0, 0.0)), None);
    near(reach_at(up, Vec2::new(0.0, 10.0)).unwrap(), ahead);
}

#[test]
fn a_directional_light_is_its_intensity_everywhere() {
    // falloff = 1, toLight = -direction * reach, so a light that points down is seen from above.
    let sun = Light2D::directional(-std::f32::consts::FRAC_PI_2, WHITE, 0.7, 400.0);
    let mut scene = Lighting2D::new(Vec3::ZERO);
    scene.add_light(sun);
    for point in [Vec2::ZERO, Vec2::new(5000.0, -3000.0)] {
        let found = scene.light_reach(&sun, 0, point).unwrap();
        near(found.reach, 0.7);
        near(found.falloff, 1.0);
        assert!(found.to_light.x.abs() < 1e-3, "{:?}", found.to_light);
        near(found.to_light.y, 400.0);
    }
}

#[test]
fn a_disabled_or_dark_light_reaches_nothing() {
    let mut lamp = Light2D::point(Vec2::ZERO, WHITE, 40.0, 1.0);
    lamp.enabled = false;
    assert_eq!(reach_at(lamp, Vec2::new(1.0, 0.0)), None);
    let dark = Light2D::point(Vec2::ZERO, WHITE, 40.0, 0.0);
    assert_eq!(reach_at(dark, Vec2::new(1.0, 0.0)), None);
}

#[test]
fn what_a_surface_catches_is_the_normal_over_the_direction_clamped_to_two() {
    let at_the_light = Vec2::ZERO;
    // No normal, a flat one and one that is almost flat (xy² of 0.0016 <= 0.0025): all of it.
    near(surface_facing(None, Vec2::new(48.0, 0.0), 48.0), 1.0);
    near(
        surface_facing(Some(Vec3::Z), Vec2::new(48.0, 0.0), 48.0),
        1.0,
    );
    near(
        surface_facing(
            Some(Vec3::new(0.04, 0.0, 0.999)),
            Vec2::new(1000.0, 0.0),
            48.0,
        ),
        1.0,
    );
    // Light straight above: direction (0, 0, 1), dot = 0.8.
    near(
        surface_facing(Some(Vec3::new(0.6, 0.0, 0.8)), at_the_light, 48.0),
        0.8,
    );
    // Light at 45 degrees and the normal facing it: dot = 1, direction.z = 0.70710678.
    let towards = Vec3::new(0.70710678, 0.0, 0.70710678);
    near(
        surface_facing(Some(towards), Vec2::new(48.0, 0.0), 48.0),
        1.4142135,
    );
    // Leaning away: (-0.6 + 0.8) x 0.70710678 / 0.70710678 = 0.2.
    near(
        surface_facing(Some(Vec3::new(-0.6, 0.0, 0.8)), Vec2::new(48.0, 0.0), 48.0),
        0.2,
    );
    // Facing the light on a low one: the divisor is held at 0.05 and the result at 2.
    near(
        surface_facing(Some(Vec3::X), Vec2::new(1000.0, 0.0), 48.0),
        2.0,
    );
    // Turned right away it is 0, not negative.
    near(
        surface_facing(Some(Vec3::new(-1.0, 0.0, 0.0)), Vec2::new(48.0, 0.0), 48.0),
        0.0,
    );
}

#[test]
fn the_lit_colour_is_colour_times_reach_times_facing_and_the_glow_has_its_own_falloff() {
    // A lamp 48 up at the origin, radius 100, the pixel at (48, 0): d² = 2304, falloff =
    // (1 - 0.2304)² = 0.59228416.
    let mut lamp = Light2D::point(Vec2::ZERO, Vec3::new(1.0, 0.5, 0.25), 100.0, 1.0);
    lamp.height = 48.0;
    lamp.glow = 0.5;
    let mut scene = Lighting2D::new(Vec3::ZERO);
    scene.glow_scale = 2.0;
    scene.add_light(lamp);
    let pixel = Vec2::new(48.0, 0.0);
    let falloff = 0.59228416f32;

    let (lit, glow) = scene.sample_lit_and_glow(pixel);
    for (got, want) in
        [lit.x, lit.y, lit.z]
            .into_iter()
            .zip([falloff, falloff * 0.5, falloff * 0.25])
    {
        near(got, want);
    }
    // C# `glow += color * (reach * falloff * glow * glowScale)`: reach and falloff both.
    let g = falloff * falloff * 0.5 * 2.0;
    for (got, want) in [glow.x, glow.y, glow.z]
        .into_iter()
        .zip([g, g * 0.5, g * 0.25])
    {
        near(got, want);
    }

    // A normal that faces the lamp catches 1.4142135 of it, the glow is not the surface's.
    // The lamp is at the origin and the pixel at +48, so the light is seen towards -x.
    let towards = Vec3::new(-0.70710678, 0.0, 0.70710678);
    let (lit, glow_on) = scene.sample_lit_and_glow_on(pixel, Some(towards));
    near(lit.x, falloff * 1.4142135);
    near(glow_on.x, g);
}
