//! Waves for tests and samples, a fixed sum of a few dozen that runs with the time. A game has those of its wind.

use std::f32::consts::TAU;

use glam::{Vec2, Vec3};
use horizon_nature::{POINTS, WaveTable};

/// Waves each way that go into the length of a table.
const MOST: i32 = 9;

/// Waves as a wind from -x makes them, at `seconds` and a tick before that, with `highest` metres for the top of the largest.
pub fn swell(metres: f32, highest: f32, seconds: f32, tick: f32) -> WaveTable {
    let one = TAU / metres;
    let mut waves = vec![];
    for x in 0..=MOST {
        for z in -MOST..=MOST {
            let number = Vec2::new(x as f32, z as f32);
            let (length, way) = (number.length(), number.normalize_or_zero());
            // Those along the wind are the largest, and none goes against it.
            let strength = way.x.max(0.0).powi(3) * length.powf(-1.9) * (-2.0 / (length * length)).exp();
            if length > 0.0 && length <= MOST as f32 && strength > 1.0e-4 {
                // Phases that rise evenly from wave to wave would have the crests of many meet at one place.
                let number_of = waves.len() as f32;
                let phase = (number_of * number_of * 0.618_034).fract() * TAU;
                waves.push((number * one, way, strength, (9.81 * length * one).sqrt(), phase));
            }
        }
    }
    // Many crests rarely meet, so the top of all of them together is about three times what is usual.
    let usual = (waves.iter().map(|(_, _, strength, ..)| strength * strength).sum::<f32>() * 0.5).sqrt();
    let scale = highest / (3.0 * usual);
    let points = |seconds: f32, sharp: f32| -> Box<[Vec3]> {
        let point = |i: usize| {
            let at = Vec2::new((i % POINTS) as f32, (i / POINTS) as f32) * metres / POINTS as f32;
            waves.iter().fold(Vec3::ZERO, |sum, (k, way, strength, speed, phase)| {
                let (sin, cos) = (k.dot(at) - speed * seconds + phase).sin_cos();
                let aside = *way * -sin * sharp;
                sum + Vec3::new(aside.x, cos, aside.y) * *strength * scale
            })
        };
        (0..POINTS * POINTS).map(point).collect()
    };
    let made = |sharp| WaveTable::new((seconds.to_bits() as u64) << 32 | metres.to_bits() as u64, metres, points(seconds - tick, sharp), points(seconds, sharp));
    let table = made(1.0);
    // It must not fold over.
    let folds = table.folds();
    if folds > 0.6 { made(0.6 / folds) } else { table }
}
