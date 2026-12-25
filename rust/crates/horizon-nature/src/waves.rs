//! The waves of a water: a square of 64 x 64 points that repeats, each moved sideways and up.
//!
//! Each wave has a length, a way and a speed of its own that never change. The wind only makes them higher or lower. So the
//! waves of any moment follow from the time and the wind that made them, and nothing jumps when the wind turns.

use std::f32::consts::TAU;
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicU64, Ordering};

use glam::{Vec2, Vec3};
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlannerScalar};
use serde::{Deserialize, Serialize};

use crate::chance;

/// Points of a table each way.
pub const POINTS: usize = 64;
/// The shortest wave goes this many times into the length of a table. Shorter ones would have too few points.
const SHORTEST: i32 = 20;
/// The surface folds over where the sideways part changes by a metre over a metre. It never gets further than this.
pub const MOST_FOLDED: f32 = 0.7;
const GRAVITY: f32 = 9.81;

/// Where the points of a surface are in two ticks that follow each other. Physics, scripts and the picture read the same one.
///
/// Point `(x, z)` is number `z * 64 + x`. At rest it lies `x * metres / 64` along x and `z * metres / 64` along z from the
/// middle of the water, in its own axes.
#[derive(Clone, Debug, PartialEq)]
pub struct WaveTable {
    /// Another one when `before` or `now` change.
    pub version: u64,
    /// The length after which it repeats, along x and z.
    pub metres: f32,
    /// How far up or down any point goes at most, in both ticks.
    pub highest: f32,
    /// What is usual for a slope in it, along one axis.
    pub slope: f32,
    pub before: Box<[Vec3]>,
    pub now: Box<[Vec3]>,
}

fn at(x: usize, z: usize) -> usize {
    (z % POINTS) * POINTS + x % POINTS
}

impl WaveTable {
    /// From the points of two ticks.
    pub fn new(version: u64, metres: f32, before: Box<[Vec3]>, now: Box<[Vec3]>) -> Self {
        assert_eq!((before.len(), now.len()), (POINTS * POINTS, POINTS * POINTS), "a table has {POINTS} x {POINTS} points");
        let highest = before.iter().chain(&now).fold(0.0, |most: f32, point| most.max(point.y.abs()));
        let double = 2.0 * metres / POINTS as f32;
        let square = |x: usize, z: usize| {
            let along = (now[at(x + 1, z)].y - now[at(x + POINTS - 1, z)].y) / double;
            let across = (now[at(x, z + 1)].y - now[at(x, z + POINTS - 1)].y) / double;
            along * along + across * across
        };
        let squares: f32 = (0..POINTS * POINTS).map(|i| square(i % POINTS, i / POINTS)).sum();
        let slope = (squares / (POINTS * POINTS) as f32 * 0.5).sqrt();
        Self { version, metres, highest, slope, before, now }
    }

    /// A point between the two ticks.
    pub fn point(&self, i: usize, share: f32) -> Vec3 {
        self.before[i].lerp(self.now[i], share)
    }

    /// The most by which the sideways part changes over a metre.
    pub fn folds(&self) -> f32 {
        folds(&self.before, self.metres).max(folds(&self.now, self.metres))
    }

    /// The place at rest of the point of the surface that is over `place`, and how high the surface is there, between the points
    /// as the picture has it. Both in the axes of the water.
    pub fn at_rest(&self, place: Vec2, share: f32) -> (Vec2, f32) {
        let rest = self.settle(place, |i| self.point(i, share));
        (rest, self.between(rest, |i| self.point(i, share)).y)
    }

    /// The same for the last tick alone, with how far the surface has moved there since the one before.
    pub fn in_tick(&self, place: Vec2) -> (f32, Vec3) {
        let rest = self.settle(place, |i| self.now[i]);
        let now = self.between(rest, |i| self.now[i]);
        (now.y, now - self.between(rest, |i| self.before[i]))
    }

    fn settle(&self, place: Vec2, point: impl Fn(usize) -> Vec3) -> Vec2 {
        let mut rest = place;
        for _ in 0..16 {
            let by = self.between(rest, &point);
            let next = place - Vec2::new(by.x, by.z);
            let moved = (next - rest).length_squared();
            rest = next;
            // A tenth of a millimetre.
            if moved < 1.0e-8 {
                break;
            }
        }
        rest
    }

    fn between(&self, rest: Vec2, point: impl Fn(usize) -> Vec3) -> Vec3 {
        let p = rest / self.metres * POINTS as f32;
        let corner = p.floor();
        let part = p - corner;
        let of = |x: i64, z: i64| {
            let wrap = |v: f32, add: i64| (v as i64).wrapping_add(add).rem_euclid(POINTS as i64) as usize;
            point(wrap(corner.y, z) * POINTS + wrap(corner.x, x))
        };
        of(0, 0).lerp(of(1, 0), part.x).lerp(of(0, 1).lerp(of(1, 1), part.x), part.y)
    }
}

fn folds(points: &[Vec3], metres: f32) -> f32 {
    let step = metres / POINTS as f32;
    let flat = |v: Vec3| Vec2::new(v.x, v.z);
    let most = |x: usize, z: usize| {
        let here = flat(points[at(x, z)]);
        let along = flat(points[at(x + 1, z)]) - here;
        along.length_squared().max((flat(points[at(x, z + 1)]) - here).length_squared())
    };
    (0..POINTS * POINTS).map(|i| most(i % POINTS, i / POINTS)).fold(0.0, f32::max).sqrt() / step
}

/// What the waves of a water depend on besides the wind and the time. Waters that agree in it share a table.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Shape {
    /// The way that the wind has over the water, in metres. Doubled from one to the next, so that lakes of about the same size
    /// have the same waves.
    fetch: f32,
    /// How much higher they are than the wind makes them.
    higher: f32,
    /// Where the x axis of the water points to, along x and z of the world.
    along: Vec2,
}

impl Shape {
    /// `None` for a water that has no waves.
    pub fn new(length: f32, higher: f32, along: Vec2) -> Option<Self> {
        if !(length > 0.0 && higher > 0.0 && length.is_finite() && higher.is_finite()) {
            return None;
        }
        let mut fetch = 8.0;
        while fetch * std::f32::consts::SQRT_2 < length && fetch < 65_536.0 {
            fetch *= 2.0;
        }
        Some(Self { fetch, higher, along })
    }

    /// The length after which the waves repeat. The wind doesn't change it, or they would jump.
    fn metres(&self) -> f32 {
        match self.fetch {
            ..=64.0 => 16.0,
            ..=256.0 => 32.0,
            ..=1024.0 => 64.0,
            ..=8192.0 => 128.0,
            _ => 256.0,
        }
    }

    /// The waves that a wind of so many metres a second makes here in time.
    pub fn swell(&self, wind: Vec2) -> Swell {
        let metres = self.metres();
        let speed = wind.length();
        let mut swell = Swell { metres, sharp: 0.0, waves: vec![] };
        if !(speed > 0.05 && speed.is_finite()) {
            return swell;
        }
        // Into the axes of the water.
        let way = Vec2::new(wind.dot(self.along), wind.dot(self.along.perp())) / speed;
        // JONSWAP, what was measured in the North Sea on how waves grow with the wind and its way over the water.
        let slowest = 22.0 * libm::cbrtf(GRAVITY * GRAVITY / (speed * self.fetch));
        let length = TAU * GRAVITY / (slowest * slowest);
        // Higher waves are longer ones. Those too short for the table are left to the ripples of the picture.
        let length = (length * self.higher.max(1.0)).clamp(metres / 12.0, metres / 4.0);
        let height = (0.0016 * speed * (self.fetch / GRAVITY).sqrt()).min(0.0214 * speed * speed);
        // Steeper than this they would break.
        let height = (height * self.higher).min(length / 8.0);

        let (one, usual) = (TAU / metres, TAU / length);
        let mut energy = 0.0;
        for z in -SHORTEST..=SHORTEST {
            for x in -SHORTEST..=SHORTEST {
                let number = Vec2::new(x as f32, z as f32);
                let times = number.length();
                if times == 0.0 || times >= SHORTEST as f32 {
                    continue;
                }
                let own = number / times;
                let towards = own.dot(way);
                if towards <= 0.0 {
                    continue;
                }
                let k = times * one;
                let ratio = usual / k;
                let from_peak = (1.0 / ratio).sqrt() - 1.0;
                let width: f32 = if from_peak <= 0.0 { 0.07 } else { 0.09 };
                let peak = libm::expf(-from_peak * from_peak / (2.0 * width * width));
                let fades = 1.0 - (times / SHORTEST as f32) * (times / SHORTEST as f32);
                let strength = ratio.powi(4) * libm::expf(-1.25 * ratio * ratio + 1.194 * peak) * towards * towards * fades;
                if strength < 1.0e-5 {
                    continue;
                }
                energy += strength;
                let seed = ((x + SHORTEST) as u64) << 8 | (z + SHORTEST) as u64;
                swell.waves.push(Wave {
                    number: [x, z],
                    way: own,
                    speed: f64::from(GRAVITY * k).sqrt(),
                    begins: chance(seed) * std::f64::consts::TAU,
                    height: strength.sqrt(),
                });
            }
        }
        // The usual height of waves is four times what is usual for the surface, and that of one wave is its square by two.
        let scale = height / 4.0 / (energy * 0.5).sqrt();
        let mut bends = 0.0;
        for wave in &mut swell.waves {
            wave.height *= scale;
            let k = Vec2::new(wave.number[0] as f32, wave.number[1] as f32).length() * one;
            bends += (k * wave.height) * (k * wave.height) * 0.5;
        }
        // Among so many points there is one that is over four times as steep as usual.
        swell.sharp = (0.6 / (4.3 * bends.sqrt())).min(1.0);
        swell
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Wave {
    /// How often it goes into the length of the table, along x and z.
    number: [i32; 2],
    /// Where it runs to.
    way: Vec2,
    /// How far it turns in a second, and where it began.
    speed: f64,
    begins: f64,
    height: f32,
}

/// The waves that a wind has made.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Swell {
    metres: f32,
    /// How far points go sideways, which makes the crests sharp. 1 as in deep water.
    sharp: f32,
    waves: Vec<Wave>,
}

impl Swell {
    pub fn is_calm(&self) -> bool {
        self.waves.is_empty()
    }

    /// Where the points are at this moment.
    pub fn points(&self, seconds: f64) -> Box<[Vec3]> {
        const NONE: Complex<f32> = Complex::new(0.0, 0.0);
        // Two numbers go through at once. The first has the height and the way along x, the second the one along z.
        let mut first = vec![NONE; POINTS * POINTS];
        let mut second = first.clone();
        let place = |n: i32| n.rem_euclid(POINTS as i32) as usize;
        for wave in &self.waves {
            let turned = (wave.begins - wave.speed * seconds) % std::f64::consts::TAU;
            let (sin, cos) = libm::sincos(turned);
            let half = Complex::new(cos as f32, sin as f32) * (wave.height * 0.5);
            let [x, z] = wave.number;
            let (here, there) = (place(z) * POINTS + place(x), place(-z) * POINTS + place(-x));
            let aside = wave.way * self.sharp;
            first[here] += half * (1.0 - aside.x);
            first[there] += half.conj() * (1.0 + aside.x);
            second[here] += Complex::new(-half.im, half.re) * aside.y;
            second[there] += Complex::new(-half.im, -half.re) * aside.y;
        }
        let fft = plan();
        let mut scratch = vec![NONE; fft.get_inplace_scratch_len()];
        for field in [&mut first, &mut second] {
            for row in field.chunks_exact_mut(POINTS).filter(|row| row.iter().any(|number| *number != NONE)) {
                fft.process_with_scratch(row, &mut scratch);
            }
            for x in 0..POINTS {
                for z in 0..x {
                    field.swap(z * POINTS + x, x * POINTS + z);
                }
            }
            fft.process_with_scratch(field, &mut scratch);
        }
        let point = |i: usize| {
            let turned = (i % POINTS) * POINTS + i / POINTS;
            Vec3::new(first[turned].im, first[turned].re, second[turned].re)
        };
        let mut points: Box<[Vec3]> = (0..POINTS * POINTS).map(point).collect();
        let folds = folds(&points, self.metres);
        if folds > MOST_FOLDED * 0.99 {
            let less = MOST_FOLDED * 0.99 / folds;
            points.iter_mut().for_each(|point| *point *= Vec3::new(less, 1.0, less));
        }
        points
    }

    pub fn table(&self, before: Box<[Vec3]>, now: Box<[Vec3]>) -> WaveTable {
        static VERSION: AtomicU64 = AtomicU64::new(1);
        WaveTable::new(VERSION.fetch_add(1, Ordering::Relaxed), self.metres, before, now)
    }
}

/// The plain one without the instructions of a certain processor, so that the last bit is the same on all of them.
fn plan() -> &'static dyn Fft<f32> {
    static PLAN: OnceLock<Arc<dyn Fft<f32>>> = OnceLock::new();
    &**PLAN.get_or_init(|| FftPlannerScalar::new().plan_fft_inverse(POINTS))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GALE: Vec2 = Vec2::new(17.0, 0.0);

    /// Four times what is usual for the surface, as seamen tell the height of waves.
    fn height(points: &[Vec3]) -> f32 {
        4.0 * (points.iter().map(|point| point.y * point.y).sum::<f32>() / points.len() as f32).sqrt()
    }

    #[test]
    fn waves_are_as_high_as_wind_and_water_make_them() {
        for (length, higher, wind, expected) in
            [(60.0, 1.0, GALE, 0.07), (1000.0, 1.0, GALE, 0.28), (1000.0, 1.0, GALE * 0.5, 0.14), (60.0, 3.0, GALE, 0.21)]
        {
            let swell = Shape::new(length, higher, Vec2::X).unwrap().swell(wind);
            let real = height(&swell.points(3.0));
            assert!((real / expected - 1.0).abs() < 0.12, "{length} m, {higher} times, {wind}: {real} and not {expected}");
        }
        assert!(Shape::new(60.0, 1.0, Vec2::X).unwrap().swell(Vec2::ZERO).is_calm());
        assert_eq!(Shape::new(60.0, 0.0, Vec2::X), None);
    }

    /// The sum of all waves, one after the other.
    #[test]
    fn the_table_is_the_sum_of_its_waves() {
        let swell = Shape::new(200.0, 1.0, Vec2::X).unwrap().swell(Vec2::new(8.0, 5.0));
        let points = swell.points(12.5);
        for (x, z) in [(0, 0), (5, 0), (0, 9), (37, 50)] {
            let at_rest = Vec2::new(x as f32, z as f32) * swell.metres / POINTS as f32;
            let mut sum = Vec3::ZERO;
            for wave in &swell.waves {
                let k = Vec2::new(wave.number[0] as f32, wave.number[1] as f32) * TAU / swell.metres;
                let turned = f64::from(k.dot(at_rest)) + wave.begins - wave.speed * 12.5;
                let (sin, cos) = turned.sin_cos();
                let aside = -sin as f32 * swell.sharp * wave.way;
                sum += Vec3::new(aside.x, cos as f32, aside.y) * wave.height;
            }
            assert!((points[z * POINTS + x] - sum).length() < 1.0e-4, "{} and not {sum}", points[z * POINTS + x]);
        }
    }

    #[test]
    fn no_surface_folds_over_however_high_its_waves_are() {
        for length in [5.0, 60.0, 400.0, 20_000.0] {
            for higher in [1.0, 4.0, 50.0] {
                let swell = Shape::new(length, higher, Vec2::X).unwrap().swell(GALE);
                for tick in 0..20 {
                    let points = swell.points(f64::from(tick) * 1.7);
                    assert!(folds(&points, swell.metres) <= MOST_FOLDED, "{length} m, {higher} times");
                }
            }
        }
    }

    /// They run with the wind, also in a water that is turned.
    #[test]
    fn waves_run_where_the_wind_blows_to() {
        for along in [Vec2::X, Vec2::Y, Vec2::new(-0.6, 0.8)] {
            let swell = Shape::new(60.0, 1.0, along).unwrap().swell(GALE);
            let moved = |way: Vec2| {
                let table = swell.table(swell.points(0.0), swell.points(0.05));
                let own = Vec2::new(way.dot(along), way.dot(along.perp())) * 0.05;
                let near = |i: usize| {
                    let place = Vec2::new((i % POINTS) as f32, (i / POINTS) as f32) * table.metres / POINTS as f32;
                    let before = table.at_rest(place, 0.0).1;
                    (table.at_rest(place + own, 1.0).1 - before).powi(2)
                };
                (0..POINTS * POINTS).step_by(7).map(near).sum::<f32>()
            };
            // The largest are about 1.4 m long and run at 1.5 m a second.
            let [with, against, across] = [Vec2::X, Vec2::NEG_X, Vec2::Y].map(|way| moved(way * 1.4));
            assert!(with * 3.0 < against && with * 2.0 < across, "{with} {against} {across}");
        }
    }

    /// Whoever asks for the height over a place gets that of the surface which is seen there.
    #[test]
    fn a_place_finds_the_point_that_is_over_it() {
        let swell = Shape::new(500.0, 2.0, Vec2::X).unwrap().swell(GALE);
        let table = swell.table(swell.points(1.0), swell.points(1.1));
        for i in (0..POINTS * POINTS).step_by(97) {
            let rest = Vec2::new((i % POINTS) as f32, (i / POINTS) as f32) * table.metres / POINTS as f32;
            let moved = table.now[i];
            let (found, height) = table.at_rest(rest + Vec2::new(moved.x, moved.z), 1.0);
            assert!((found - rest).length() < 2.0e-3 && (height - moved.y).abs() < 2.0e-3, "{found} {rest} {height} {moved}");
            // It repeats, also far on the other side of the middle.
            let far = table.at_rest(rest + Vec2::new(moved.x, moved.z) - Vec2::splat(3.0 * table.metres), 1.0).1;
            assert!((far - height).abs() < 5.0e-3);
        }
    }

    /// Another number here means that other processors have other waves too, and a game that several play drifts apart.
    #[test]
    fn the_last_bit_is_the_same_everywhere() {
        let points = Shape::new(60.0, 1.0, Vec2::X).unwrap().swell(Vec2::new(6.0, 3.0)).points(100.0);
        let of = |sum: u64, point: &Vec3| {
            point.to_array().iter().fold(sum, |sum, value| (sum ^ u64::from(value.to_bits())).wrapping_mul(0x0000_0100_0000_01b3))
        };
        let again = Shape::new(60.0, 1.0, Vec2::X).unwrap().swell(Vec2::new(6.0, 3.0)).points(100.0);
        let sums = [&points, &again].map(|points| points.iter().fold(0xcbf2_9ce4_8422_2325, of));
        assert_eq!(sums[0], sums[1]);
        println!("the waves of this processor are {:#x}", sums[0]);
    }
}
