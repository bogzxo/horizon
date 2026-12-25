//! What clouds, rain and mist make of the light and the fog of a scene. The light changes by its shares alone, so no light probe
//! is drawn again for a cloud.

use glam::Vec3;

use crate::nature::{Clouds, Outside};
use crate::render3d::LightShares;
use crate::render3d::nanite::gpu::{GpuEnvironment, SKY_ATMOSPHERE, SKY_COLOR, SKY_COLOR_SHIFT};
use crate::render3d::trial::{STORM_DARK, STORM_FOG};

const LUMINANCE: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);
/// What a closed sky sends of each colour for what a clear one does, when the sun is high and when it is low. Water turns all
/// colours alike, so the blue is gone, and in the evening there was less of it.
const GREY: [Vec3; 2] = [Vec3::new(1.3, 1.0, 0.8), Vec3::new(1.1, 1.0, 0.95)];
/// The share of the sky's light that is left under the darkest clouds.
const DARK: f32 = 0.3;
/// Steps of the shares, so that a sky that hardly changes isn't worked out anew in every frame.
const STEPS: f32 = 512.0;
/// How much darker the picture gets for each stop of light that the clouds take. An eye makes up for the rest.
const SEEN: f32 = 0.3;
const DARKEST: f32 = 1.2;

/// A fog that comes with the weather: how thick it is at its most, and how fast it thins out with the height.
struct Haze {
    density: f32,
    falloff: f32,
}
const MIST: Haze = Haze { density: 0.08, falloff: 0.05 };
const RAIN: Haze = Haze { density: 0.004, falloff: 0.01 };
const SNOW: Haze = Haze { density: 0.012, falloff: 0.01 };
/// Off the wet ground when the rain is over.
const STEAM: Haze = Haze { density: 0.0008, falloff: 0.06 };

/// How much of its light the scene gets below these clouds.
pub(super) fn shares(clouds: &Clouds, environment: &GpuEnvironment) -> LightShares {
    if clouds.cover <= 0.0 {
        return LightShares::ALL;
    }
    let dense = clouds.dense();
    let grey = if environment.flags & 3 == SKY_COLOR {
        let [r, g, b, _] = (environment.flags >> SKY_COLOR_SHIFT).to_le_bytes();
        let color = Vec3::new(f32::from(r), f32::from(g), f32::from(b)).max(Vec3::ONE);
        Vec3::ONE.lerp(color.dot(LUMINANCE) / color, 0.6)
    } else {
        let high = (-environment.sun_direction[1] / 0.35).clamp(0.0, 1.0);
        GREY[1].lerp(GREY[0], high)
    };
    let dark = 1.0 + (DARK - 1.0) * dense * clouds.heavy;
    let step = |share: f32| (share * STEPS).round() / STEPS;
    let sky = Vec3::ONE.lerp(grey, dense) * dark;
    LightShares { sun: [step(clouds.sun()); 3], sky: sky.to_array().map(step), lamps: 1.0 }
}

fn of(light: [f32; 3], share: [f32; 3]) -> f32 {
    (Vec3::from(light) * Vec3::from(share)).dot(LUMINANCE)
}

/// Roughly what a sky with these shares gives a level ground, by the sun that lights it.
pub(super) fn sky_lux(environment: &GpuEnvironment, share: [f32; 3]) -> f32 {
    match environment.flags & 3 {
        SKY_ATMOSPHERE => 0.15 * of(environment.sun_color, share) * (-environment.sun_direction[1]).max(0.0).sqrt() * environment.sky_intensity,
        SKY_COLOR => {
            let [r, g, b, _] = (environment.flags >> SKY_COLOR_SHIFT).to_le_bytes();
            of([r, g, b].map(|part| f32::from(part) / 255.0 * std::f32::consts::PI), share) * environment.sky_intensity
        }
        _ => 0.0,
    }
}

/// How many stops darker the picture gets by them. The exposure would take a storm for a clear day otherwise.
pub(super) fn darker(shares: &LightShares, environment: &GpuEnvironment) -> f32 {
    let high = -environment.sun_direction[1];
    let sun = |share: [f32; 3]| of(environment.sun_color, share) * high.max(0.0);
    let sky = |share: [f32; 3]| sky_lux(environment, share);
    let around = |share: [f32; 3]| of(environment.ambient, share) * std::f32::consts::PI;
    let all = |shares: &LightShares| sun(shares.sun) + sky(shares.sky) + around(shares.sky);
    let (before, now) = (all(&LightShares::ALL), all(shares));
    if before <= 0.0 || now <= 0.0 {
        return 0.0;
    }
    ((before / now).log2() * SEEN).clamp(0.0, DARKEST) * STORM_DARK.get()
}

/// Adds the fog of the weather to that of the scene. It begins at the same height.
pub(super) fn fog(sky: &Outside, environment: &mut GpuEnvironment) {
    let own = Haze { density: environment.fog_density.max(0.0), falloff: environment.fog_falloff.max(0.0) };
    let more = STORM_FOG.get();
    let parts = [
        (own, 1.0),
        (MIST, sky.fog.max(0.0).powf(1.5)),
        (RAIN, sky.rain * more),
        (SNOW, sky.snow * more),
        (STEAM, sky.wetness * (1.0 - sky.rain) * more),
    ];
    let density: f32 = parts.iter().map(|(haze, share)| haze.density * share).sum();
    if density <= parts[0].0.density {
        return;
    }
    let falloff: f32 = parts.iter().map(|(haze, share)| haze.density * share * haze.falloff).sum();
    (environment.fog_density, environment.fog_falloff) = (density, falloff / density);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noon() -> GpuEnvironment {
        GpuEnvironment {
            sun_direction: [0.0, -1.0, 0.0],
            sun_color: [90_000.0; 3],
            sky_intensity: 1.0,
            flags: SKY_ATMOSPHERE,
            ..Default::default()
        }
    }

    #[test]
    fn a_storm_takes_the_sun_and_most_of_the_sky() {
        let of = |cover: f32, heavy: f32| shares(&Clouds { cover, heavy, ..Default::default() }, &noon());
        assert_eq!(of(0.0, 0.0), LightShares::ALL);
        let (white, storm) = (of(1.0, 0.0), of(1.0, 1.0));
        assert_eq!((white.sun, storm.sun), ([0.0; 3], [0.0; 3]));
        assert!(white.sky[0] > white.sky[2] && white.sky[1] > 0.95, "{white:?}");
        assert!((0.25..0.35).contains(&storm.sky[1]), "{storm:?}");
        let stops = [of(0.3, 0.0), white, storm].map(|shares| darker(&shares, &noon()));
        assert!(stops[0] < stops[1] && stops[1] < stops[2] && stops[2] <= DARKEST, "{stops:?}");
        assert_eq!(darker(&storm, &GpuEnvironment::default()), 0.0, "a night has nothing to lose");
    }

    #[test]
    fn rain_and_mist_add_to_the_fog_of_a_scene() {
        let mut own = GpuEnvironment { fog_density: 0.01, fog_falloff: 0.1, ..noon() };
        let before = own;
        fog(&Outside::default(), &mut own);
        assert_eq!(own, before);
        fog(&Outside { rain: 1.0, ..Default::default() }, &mut own);
        assert!((own.fog_density - 0.014).abs() < 1e-6 && (0.05..0.1).contains(&own.fog_falloff), "{own:?}");
        let mut clear = noon();
        fog(&Outside { fog: 1.0, ..Default::default() }, &mut clear);
        assert!((clear.fog_density - 0.08).abs() < 1e-6);
    }
}
