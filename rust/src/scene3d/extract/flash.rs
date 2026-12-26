//! What lightning does to a frame: more light of the sky for a moment, and the bolt. No lamp, no shadow and no light probe is
//! made for it, because all of that would come too late and cost too much.

use glam::Vec3;

use crate::nature::{BoltPiece, Strike, WeatherNow};
use crate::render3d::nanite::gpu::GpuEnvironment;
use crate::render3d::{Bolt, LightShares};

use super::under::{ambient_lux, sky_lux};

/// Metres above the ground where a bolt begins, if there are no clouds that say it.
const HEIGHT: f32 = 900.0;
/// How many times the light of the sky and the ambient light a flash may add at most. In the dusk a real one adds far more, which made the whole frame
/// white at once and nearly black after it, because the auto exposure follows. That is hard on the eyes and harmful to some.
const MOST: f32 = 4.0;
/// Lux that both are taken to give at least when the bolt is held back. At night there may be none, and the auto exposure is used to
/// the dark, so a bolt without a limit would be the brightest flash of all.
const NIGHT: f32 = 2.0;
/// Candela a square metre of the bolt and of the clouds around it, for a lux below them.
const BOLT: f32 = 20.0;
const GLOW: f32 = 1.2;
/// How much brighter the clouds get when all of it stays in them.
const INSIDE: f32 = 2.5;

/// Adds the light of all strikes that are seen at this moment, and gives the brightest of their bolts. `part` says how far the
/// frame is from the last tick to this one.
pub(super) fn look(now: &WeatherNow, part: f32, soft: bool, eye: Vec3, environment: &GpuEnvironment, shares: &mut LightShares) -> Option<Bolt> {
    let seconds = now.seconds(part);
    let bright = |strike: &Strike| {
        strike.bright((seconds - strike.begun) as f32, soft) * Strike::lux(strike.away(eye))
    };
    let mut lux = 0.0;
    let mut most: Option<(&Strike, f32)> = None;
    for strike in now.lightning().strikes() {
        let its = bright(strike);
        lux += its;
        if its > most.map_or(0.0, |(_, most)| most) {
            most = Some((strike, its));
        }
    }
    let (strike, its) = most?;
    // At night, or without a sky, the ambient light is all there is. Where that is missing too, only the bolt and the clouds are
    // bright, as there is no light that could get more.
    let around = sky_lux(environment, shares.sky) + ambient_lux(environment, shares.sky);
    if around > 0.0 {
        let more = 1.0 + (lux / around).min(MOST);
        shares.sky = shares.sky.map(|share| share * more);
    }
    // The bolt and its clouds are held back as much, or they would be too bright for the land below them.
    let its = its * (around.max(NIGHT) * MOST / lux).min(1.0);
    let at = strike.ground.seen_from(eye);
    if strike.stays_up() {
        // A piece without a length and a light only says where the clouds are lit.
        return Some(Bolt { at, pieces: vec![BoltPiece::default()], light: 0.0, glow: its * GLOW * INSIDE });
    }
    let height = if now.outside().clouds > 0.0 { crate::nature::CLOUD_HEIGHT.min(1_200.0) } else { HEIGHT };
    // A soft one swells slowly, so all of its channel is there from the start.
    let passed = if soft { 1.0 } else { (seconds - strike.begun) as f32 };
    let pieces = strike.bolt(height, passed);
    Some(Bolt { at, pieces, light: its * BOLT, glow: its * GLOW })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nature::{Weather, strike};
    use crate::render3d::nanite::gpu::{SKY_ATMOSPHERE, SKY_NONE};
    use crate::scene::World;

    #[test]
    fn a_flash_in_the_dusk_is_held_back_with_its_bolt() {
        let mut world = World::new();
        let sky = world.spawn("Sky");
        world.add(sky, Weather::default());
        world.fixed_update(1.0 / 60.0);
        strike(&mut world, Some(Vec3::new(0.0, 0.0, -400.0))).unwrap();
        let seen = |sun: f32| {
            let light = GpuEnvironment { sun_direction: [0.0, -0.5, 0.5], sun_color: [sun; 3], sky_intensity: 1.0, flags: SKY_ATMOSPHERE, ..Default::default() };
            let mut shares = LightShares::ALL;
            let bolt = look(world.resources.get().unwrap(), 1.0, false, Vec3::ZERO, &light, &mut shares).unwrap();
            (shares.sky[1], bolt.light / sky_lux(&light, LightShares::ALL.sky))
        };
        let (dusk, darker) = (seen(400.0), seen(100.0));
        assert!((dusk.0 - 1.0 - MOST).abs() < 1.0e-3 && (darker.0 - dusk.0).abs() < 1.0e-3, "{dusk:?} {darker:?}");
        // For the eye, which gets used to the light, the bolt is as bright in both.
        assert!((dusk.1 / darker.1 - 1.0).abs() < 1.0e-3 && seen(20_000.0).1 < dusk.1, "{dusk:?} {darker:?}");
    }

    /// Whoever divides by the light of the sky gets nothing or no end of it there.
    #[test]
    fn a_flash_at_night_is_held_back_too() {
        let mut world = World::new();
        let sky = world.spawn("Sky");
        world.add(sky, Weather::default());
        world.fixed_update(1.0 / 60.0);
        strike(&mut world, Some(Vec3::new(0.0, 0.0, -400.0))).unwrap();
        // The sun goes from just above the horizon to below it, and then there is no sky at all.
        for (up, flags) in [(1.0e-3, SKY_ATMOSPHERE), (1.0e-12, SKY_ATMOSPHERE), (0.0, SKY_ATMOSPHERE), (-0.5, SKY_ATMOSPHERE), (-0.5, SKY_NONE)] {
            let night = GpuEnvironment { sun_direction: [0.0, -up, 1.0], sun_color: [100.0; 3], sky_intensity: 1.0, flags, ..Default::default() };
            let mut shares = LightShares::ALL;
            let bolt = look(world.resources.get().unwrap(), 1.0, false, Vec3::ZERO, &night, &mut shares).unwrap();
            assert!((bolt.light / (NIGHT * MOST * BOLT) - 1.0).abs() < 1.0e-3 && bolt.glow > 0.0, "{up}: {} and {}", bolt.light, bolt.glow);
            let more = if up > 0.0 { 1.0 + MOST } else { 1.0 };
            assert!(shares.sky.iter().all(|share| (share - more).abs() < 1.0e-3), "{up}: {:?}", shares.sky);
        }
        // The ground is lit all the same where a scene has some ambient light.
        for flags in [SKY_ATMOSPHERE, SKY_NONE] {
            let night = GpuEnvironment { sun_direction: [0.0, 0.5, 1.0], ambient: [0.02; 3], flags, ..Default::default() };
            let mut shares = LightShares::ALL;
            look(world.resources.get().unwrap(), 1.0, false, Vec3::ZERO, &night, &mut shares).unwrap();
            assert_eq!(shares.sky, [1.0 + MOST; 3], "{flags}");
        }
    }

    #[test]
    fn a_flash_is_a_short_weight_on_the_sky_and_nothing_else() {
        let day = GpuEnvironment { sun_direction: [0.0, -0.5, 0.5], sun_color: [20_000.0; 3], sky_intensity: 1.0, flags: SKY_ATMOSPHERE, ..Default::default() };
        let mut world = World::new();
        let sky = world.spawn("Sky");
        world.add(sky, Weather::default());
        world.fixed_update(1.0 / 60.0);
        let seen = |world: &World, soft: bool, part: f32| {
            let mut shares = LightShares::ALL;
            let bolt = look(world.resources.get().unwrap(), part, soft, Vec3::ZERO, &day, &mut shares);
            assert_eq!((shares.sun, shares.lamps), ([1.0; 3], 1.0));
            (shares.sky[1], bolt)
        };
        assert_eq!(seen(&world, false, 1.0), (1.0, None));
        strike(&mut world, Some(Vec3::new(0.0, 0.0, -400.0))).unwrap();
        let (flash, bolt) = seen(&world, false, 1.0);
        let bolt = bolt.unwrap();
        assert!(flash > 2.0 && bolt.at.z == -400.0 && bolt.pieces.len() == crate::nature::BOLT_PIECES && bolt.light > 1_000.0);
        // Before its tick there is nothing, also in a frame between two of them.
        assert_eq!(seen(&world, false, 0.0), (1.0, None));
        let mut most: f32 = 1.0;
        for _ in 0..90 {
            world.fixed_update(1.0 / 60.0);
            most = most.max(seen(&world, true, 1.0).0);
        }
        assert!(most > 1.05 && most - 1.0 < 0.2 * (flash - 1.0), "{most} for a soft one, {flash} for a hard one");
        assert_eq!(seen(&world, true, 1.0), (1.0, None));
        // One in the clouds lights them and the land, and has no bolt.
        strike(&mut world, Some(Vec3::new(0.0, 1_000.0, -400.0))).unwrap();
        let (inside, clouds) = seen(&world, false, 1.0);
        let clouds = clouds.unwrap();
        assert!(inside > 1.2 && inside < flash && clouds.light == 0.0 && clouds.glow > 0.0 && clouds.pieces.len() == 1);
    }
}
