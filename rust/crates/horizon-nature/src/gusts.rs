//! The wind and its gusts. Everything follows from the time, so the wind at any place and moment can be worked out, and two
//! runs with the same times have the same.

use std::f64::consts::{PI, TAU};

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

/// Cells a side of the gusts, which repeat after that many.
pub const CELLS: usize = 32;
/// The number of the strongest gust in a cell, and of the farthest that one turns aside.
pub const FULL: f64 = 2047.0;
pub const TURN: f64 = 1023.0;
/// Metres a second of the strongest wind, a gale, taken over gusts and calm alike.
const SPEED: f32 = 17.0;
/// Plants bend as far as they can in less than a gale.
const BENDS: f32 = 1.4;
/// Metres from a gust to the calm beside it.
const SIZE: f32 = 12.0;
/// The wind goes another way in some places by this many degrees at most.
const ASIDE: f64 = 28.0;
/// What a gust that is as strong as they are on average has of the strongest one.
pub const USUAL: f32 = 0.4;
/// How much of the difference between a gust and the calm there is in the air that carries smoke and drops along. The same
/// as in gusts.wgsl.
pub const GUSTY: f32 = 0.6;
/// How many times as fast as on average the air is in the strongest gust.
pub const IN_A_GUST: f32 = 1.0 + (1.0 / USUAL - 1.0) * GUSTY;

/// It comes in gusts that travel over the land, each with a speed of its own.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wind {
    /// Where it blows to, along x and z. Its length does not count.
    pub direction: Vec2,
    /// From 0 for none to 1 for a gale.
    pub strength: f32,
    /// How much it comes and goes, from 0 for a steady one to 1.
    pub gusts: f32,
    /// Seconds. What sways has the place that belongs to this moment.
    pub time: f64,
    /// How far each field of the gusts is from where this wind alone would have brought it, in cells along x and z. A wind
    /// that has always been the same has none of it, see [`Wind::after`].
    pub carried: [[f64; 2]; GUST_FIELDS.len()],
}

impl Default for Wind {
    fn default() -> Self {
        Self { direction: Vec2::X, strength: 0.0, gusts: 1.0, time: 0.0, carried: Default::default() }
    }
}

/// A layer of gusts: how long a wave is in cells, how fast it travels and how many seconds a gust lives.
struct Layer {
    cells: usize,
    speed: f64,
    life: f64,
}
const LAYERS: [Layer; 3] = [
    Layer { cells: 16, speed: 0.7, life: 14.0 },
    Layer { cells: 8, speed: 1.0, life: 8.0 },
    Layer { cells: 4, speed: 1.5, life: 5.0 },
];
/// Every field of the gusts: its layer, a number that its chances come from, and how fast time goes in it. The first three say
/// how strong they are. The last two turn them aside, over long stretches of land and more slowly.
// Not `FIELDS`, because `Deserialize` makes a list of that name for `Wind`, and its length would be taken there.
const GUST_FIELDS: [(usize, u64, f64); 5] = [(0, 0, 1.0), (1, 1, 1.0), (2, 2, 1.0), (0, 8, 0.6), (1, 9, 0.6)];
/// Seconds in which a wind that turns or gets stronger has come most of the way.
const TURNS: f64 = 0.4;
/// How much of each layer grass and bushes feel, and then large plants.
const FELT: [[f64; 3]; 2] = [[0.45, 0.35, 0.2], [0.6, 0.4, 0.0]];
/// What the calm between two gusts has of the strongest one, for grass and bushes and in a breeze.
const CALM: f64 = 0.12;
/// The same for large plants in a gale. A tree is so high that there is always wind in its crown, and it stays bent between two
/// gusts. Grass has to rise again, or no waves would go over it.
const CALM_IN_A_GALE: f64 = 0.45;

impl Wind {
    /// One that blows to this many degrees from x towards z, and has always done so.
    pub fn new(strength: f32, degrees: f32, time: f64) -> Self {
        let way = f64::from(degrees).to_radians();
        Self { direction: Vec2::new(libm::cos(way) as f32, libm::sin(way) as f32), strength, time, ..Self::default() }
    }

    /// This wind, where `before` blew until now. The gusts go on from where they are, although their way so far would have been
    /// another in this one, and plants get a moment to lean over to the other side.
    pub fn after(mut self, before: &Self) -> Self {
        if !before.blows() {
            return self;
        }
        let passed = self.time - before.time;
        // A world that stands still, as in an editor, has the new wind at once, and so has one that was somewhere else in time.
        if passed > 0.0 && passed < 1.0 {
            let part = 1.0 - libm::exp(-passed / TURNS);
            let more = f64::from(self.strength - before.strength);
            if more.abs() > 0.002 {
                self.strength = before.strength + (more * part) as f32;
            }
            let more = f64::from(self.gusts - before.gusts);
            if more.abs() > 0.002 {
                self.gusts = before.gusts + (more * part) as f32;
            }
            let from = before.way();
            let turn = (self.way() - from + PI).rem_euclid(TAU) - PI;
            if turn.abs() > 0.001 {
                let way = from + turn * part;
                self.direction = Vec2::new(libm::cos(way) as f32, libm::sin(way) as f32);
            }
        }
        self.carried = std::array::from_fn(|at| {
            // What the time alone would have made of both.
            let [was, is] = [before, &self].map(|wind| wind.gone(at, self.time));
            [0, 1].map(|axis| before.carried[at][axis] + was[axis] - is[axis])
        });
        self
    }

    /// The wind at a moment between this one and a later one, for a frame between two ticks.
    pub fn until(&self, later: &Self, part: f32) -> Self {
        if part >= 1.0 || self == later || !self.blows() || !later.blows() {
            return *later;
        }
        let part = f64::from(part.max(0.0));
        let time = self.time + (later.time - self.time) * part;
        let mut wind = Self {
            direction: self.direction.lerp(later.direction, part as f32),
            strength: self.strength + (later.strength - self.strength) * part as f32,
            gusts: self.gusts + (later.gusts - self.gusts) * part as f32,
            time,
            ..Self::default()
        };
        wind.carried = std::array::from_fn(|at| {
            let [was, is, own] = [(self, self.time), (later, later.time), (&wind, time)].map(|(wind, time)| wind.gone(at, time));
            [0, 1].map(|axis| {
                let [from, to] = [was[axis] + self.carried[at][axis], is[axis] + later.carried[at][axis]];
                from + (to - from) * part - own[axis]
            })
        });
        wind
    }

    /// The angle it blows to.
    pub fn way(&self) -> f64 {
        let way = self.direction.try_normalize().unwrap_or(Vec2::X);
        libm::atan2(f64::from(way.y), f64::from(way.x))
    }

    /// How far it has brought a field until `time`, in cells along x and z.
    fn gone(&self, field: usize, time: f64) -> [f64; 2] {
        let (layer, seed, pace) = GUST_FIELDS[field];
        // A breeze walks and a storm runs.
        let speed = (2.4 + 7.2 * f64::from(self.strength())) * f64::from(grain()) / 64.0;
        // It hurries and dawdles, but never goes back.
        let (time, own) = (time * pace, 23.0 + 7.0 * seed as f64);
        let gone = speed * LAYERS[layer].speed * (time + 0.09 * own * libm::sin(TAU * (time / own + 0.37 * seed as f64)));
        let way = self.way();
        [libm::cos(way) * gone, libm::sin(way) * gone]
    }

    pub fn blows(&self) -> bool {
        self.strength() > 0.0
    }

    /// Metres a second in which it carries the air along, on average.
    pub fn speed(&self) -> Vec3 {
        let strength = if self.blows() { self.strength.min(1.0) } else { 0.0 };
        let way = self.direction.try_normalize().unwrap_or(Vec2::X) * strength * SPEED;
        Vec3::new(way.x, 0.0, way.y)
    }

    /// How strong it is for what bends in it, from 0 to 1.
    pub fn strength(&self) -> f32 {
        let strength = self.strength * BENDS;
        if strength.is_finite() { strength.clamp(0.0, 1.0) } else { 0.0 }
    }

    /// The gusts at its moment.
    pub fn gusts(&self) -> Gusts {
        let field = |at: usize| {
            let (own, carried) = (self.gone(at, self.time), self.carried[at]);
            let (layer, seed, pace) = GUST_FIELDS[at];
            Field::new(&LAYERS[layer], seed, self.time * pace, [own[0] + carried[0], own[1] + carried[1]])
        };
        let gusty = if self.gusts.is_finite() { f64::from(self.gusts.clamp(0.0, 1.0)) } else { 1.0 };
        let most = ASIDE.to_radians() * gusty;
        Gusts { strength: f64::from(self.strength()), gusty, speed: self.speed(), most, fields: std::array::from_fn(field) }
    }
}

/// How many 64ths of a cell of the gusts a metre has. From a gust to the calm beside it are four cells in the middle layer.
pub fn grain() -> f32 {
    256.0 / SIZE
}

/// The gusts of one moment, for as many questions as there are.
#[derive(Clone, Debug)]
pub struct Gusts {
    strength: f64,
    /// How much of the difference to the usual wind there is.
    gusty: f64,
    speed: Vec3,
    /// Radians by which they turn aside at most.
    most: f64,
    fields: [Field; GUST_FIELDS.len()],
}

impl Gusts {
    /// A cell of the map as the graphics card reads it: how strong a gust grass feels there, 2047 for the strongest, the sine
    /// of how far it turns aside, 1023 more than it is, and how strong it is for large plants, 1023 for the strongest.
    pub fn cell(&self, at: [usize; 2]) -> u32 {
        let [a, b, c, far, near] = self.fields.each_ref().map(|field| field.at(at));
        let gust = |felt: [f64; 3], calm: f64| {
            let sum = a * felt[0] + b * felt[1] + c * felt[2];
            // Most of the land is calm, and a gust has an edge at which it begins.
            let step = smooth(((sum - 0.4) / 0.32).clamp(0.0, 1.0));
            let usual = f64::from(USUAL);
            self.strength * (usual + (calm + (1.0 - calm) * step - usual) * self.gusty)
        };
        let aside = libm::sin((3.2 * (far - 0.5) + 1.6 * (near - 0.5)).clamp(-1.0, 1.0) * self.most);
        let part = |share: f64, full: f64| (share * full).round() as u32;
        let large = CALM + (CALM_IN_A_GALE - CALM) * self.strength * self.strength;
        part(gust(FELT[0], CALM), FULL) | (((aside * TURN).round() as i32 + 1023) as u32) << 11 | part(gust(FELT[1], large), 1023.0) << 22
    }

    /// The gust at a place on the ground, in the same whole numbers as `gust_at` of gusts.wgsl: how strong it is, 2047 for the
    /// strongest, and the sine of how far it turns aside, 1023 for 1.
    pub fn at(&self, place: Vec2) -> [i32; 2] {
        let cell = |x: i32, y: i32| {
            let word = self.cell([x, y].map(|at| (at & 31) as usize));
            [(word & 2047) as i32, (word >> 11 & 2047) as i32 - 1023]
        };
        let [x, y] = [place.x, place.y].map(|at| (at * grain()).floor() as i32);
        let row = |y: i32| {
            let [left, right] = [cell(x >> 6, y), cell((x >> 6) + 1, y)];
            [0, 1].map(|part| left[part] * (64 - (x & 63)) + right[part] * (x & 63))
        };
        let [low, high] = [row(y >> 6), row((y >> 6) + 1)];
        [0, 1].map(|part| low[part] * (64 - (y & 63)) + high[part] * (y & 63) >> 12)
    }

    /// Metres a second of the air at a place, the same as particles are carried with.
    pub fn air_at(&self, place: Vec3) -> Vec3 {
        if self.strength <= 0.0 || !place.is_finite() {
            return Vec3::ZERO;
        }
        let [gust, aside] = self.at(Vec2::new(place.x, place.z)).map(|part| part as f32);
        let times = 1.0 + (gust / (self.strength as f32 * USUAL * FULL as f32) - 1.0) * GUSTY;
        let sin = aside * GUSTY / TURN as f32;
        let cos = (1.0 - sin * sin).sqrt();
        Vec3::new(self.speed.x * cos - self.speed.z * sin, 0.0, self.speed.x * sin + self.speed.z * cos) * times
    }
}

/// Even noise from 0 to 1 that travels over the cells and repeats with them.
#[derive(Clone, Debug)]
struct Field {
    /// At most 8 to a side.
    corners: [f64; 64],
    side: usize,
    cells: f64,
    gone: [f64; 2],
}

impl Field {
    fn new(layer: &Layer, seed: u64, time: f64, gone: [f64; 2]) -> Self {
        let side = CELLS / layer.cells;
        // Each life of a corner goes over into the next.
        let lives = time / layer.life;
        let (life, part) = (lives.floor() as i64 as u64, smooth(lives - lives.floor()));
        let mut corners = [0.0; 64];
        for (at, corner) in (0..).zip(&mut corners[..side * side]) {
            let [old, new] = [life, life.wrapping_add(1)].map(|life| chance(at ^ seed << 16 ^ life << 24));
            *corner = old + (new - old) * part;
        }
        Self { corners, side, cells: layer.cells as f64, gone }
    }

    fn at(&self, place: [usize; 2]) -> f64 {
        let [x, y] = [0, 1].map(|axis| (place[axis] as f64 - self.gone[axis]).rem_euclid(CELLS as f64) / self.cells);
        let corner = |right: usize, down: usize| {
            self.corners[(y as usize + down) % self.side * self.side + (x as usize + right) % self.side]
        };
        let [right, down] = [smooth(x.fract()), smooth(y.fract())];
        let row = |down: usize| corner(0, down) + (corner(1, down) - corner(0, down)) * right;
        row(0) + (row(1) - row(0)) * down
    }
}

fn smooth(part: f64) -> f64 {
    part * part * (3.0 - 2.0 * part)
}

/// A random number from 0 to 1 that belongs to `of`.
pub fn chance(of: u64) -> f64 {
    let mut bits = of.wrapping_add(0x9e37_79b9_7f4a_7c15);
    bits = (bits ^ bits >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    bits = (bits ^ bits >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((bits ^ bits >> 31) >> 32) as f64 / f64::from(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn storm(time: f64) -> Wind {
        Wind { strength: 1.0, time, ..Default::default() }
    }

    fn map(wind: &Wind) -> Vec<u32> {
        let gusts = wind.gusts();
        (0..CELLS * CELLS).map(|at| gusts.cell([at % CELLS, at / CELLS])).collect()
    }

    /// Gusts and calm patches at the same time, which travel with the wind and are never the same twice.
    #[test]
    fn gusts_travel_over_the_land() {
        let strong = |time: f64| -> Vec<i32> { map(&storm(time)).iter().map(|word| (word & 2047) as i32).collect() };
        let (mut veers, mut calms) = (0, 0.0);
        for minute in 0..30 {
            let time = f64::from(minute) * 60.0;
            let gusts = strong(time);
            let part = |found: &dyn Fn(i32) -> bool| gusts.iter().filter(|gust| found(**gust)).count() as f32 / 1024.0;
            let (calm, gust) = (part(&|gust| gust < 700), part(&|gust| gust > 1000));
            assert!(calm > 0.02, "minute {minute} has no calm: {calm}");
            assert!(gust > 0.01, "minute {minute} has no gust: {gust}");
            calms += calm / 30.0;
            veers += map(&storm(time)).iter().filter(|word| ((**word >> 11 & 2047) as i32 - 1023).abs() > 250).count();
        }
        assert!(calms > 0.3, "so much of the land is calm: {calms}");
        assert!(veers > 1024, "it goes the same way everywhere: {veers}");

        // Half a second later the map fits best when it is pushed along x, by something like 10 m a second.
        let [before, after] = [strong(50.0), strong(50.5)];
        let off = |by: usize| -> i64 {
            (0..1024).map(|at| i64::from(after[at] - before[at / 32 * 32 + (at + 32 - by) % 32]).pow(2)).sum()
        };
        let best = (0..32).min_by_key(|by| off(*by)).unwrap();
        assert!((1..=3).contains(&best), "{best} cells");
    }

    /// Trees stay bent between two gusts of a gale. In a breeze they rise again, and grass does so in every wind.
    #[test]
    fn large_plants_stay_bent_in_a_gale() {
        let range = |strength: f32| {
            let (mut grass, mut trees) = ((f64::MAX, 0.0_f64), (f64::MAX, 0.0_f64));
            for minute in 0..30 {
                let wind = Wind { strength, time: f64::from(minute) * 60.0, ..Default::default() };
                for word in map(&wind) {
                    let full = f64::from(wind.strength());
                    let [low, high] = [f64::from(word & 2047) / FULL / full, f64::from(word >> 22) / 1023.0 / full];
                    grass = (grass.0.min(low), grass.1.max(low));
                    trees = (trees.0.min(high), trees.1.max(high));
                }
            }
            (grass, trees)
        };
        let ((grass, _), (trees, most)) = range(1.0);
        assert!((grass - CALM).abs() < 0.01 && (trees - CALM_IN_A_GALE).abs() < 0.01 && most <= 1.0, "{grass} {trees} {most}");
        let ((grass, _), (trees, most)) = range(0.15);
        assert!((grass - CALM).abs() < 0.01 && trees < 0.15 && most <= 1.01, "{grass} {trees} {most}");
    }

    /// What is carried in gusts gets as far as in a steady wind, and never farther than those who look ahead believe.
    #[test]
    fn the_air_is_as_fast_as_it_says_on_average() {
        for strength in [0.1, 0.5, 1.0] {
            let (mut sum, mut most, mut least) = (Vec3::ZERO, 0f32, f32::MAX);
            for minute in 0..60 {
                let wind = Wind { strength, time: f64::from(minute) * 47.0, ..Default::default() };
                let gusts = wind.gusts();
                for at in 0..400 {
                    let air = gusts.air_at(Vec3::new(at as f32 * 7.3, 5.0, at as f32 * 17.9)) / wind.speed().x;
                    (sum, most, least) = (sum + air / 24_000.0, most.max(air.length()), least.min(air.length()));
                }
            }
            println!("{sum} on average, from {least} to {most}");
            assert!((0.85..1.1).contains(&sum.x) && sum.z.abs() < 0.1);
            assert!(most <= IN_A_GUST * 1.01 && most > 1.6 && least > 0.4);
        }
        let speeds = [0.0, 0.5, 1.0, 3.0, f32::NAN].map(|strength| Wind { strength, direction: Vec2::Y, ..Default::default() }.speed());
        assert!(speeds[0] == Vec3::ZERO && speeds[1].x == 0.0 && speeds[2] == speeds[1] * 2.0 && speeds[3] == speeds[2]);
        assert_eq!(speeds[4], Vec3::ZERO);
    }

    #[test]
    fn a_steady_wind_is_the_same_everywhere() {
        for time in [0.0, 71.0] {
            let gusts = Wind { gusts: 0.0, ..storm(time) }.gusts();
            for place in [Vec3::ZERO, Vec3::new(131.0, 4.0, -57.0)] {
                assert!(gusts.air_at(place).distance(storm(time).speed()) < 0.02, "{}", gusts.air_at(place));
            }
        }
    }

    /// Frames between two ticks, while the wind turns and gets stronger: nothing goes back or jumps.
    #[test]
    fn a_frame_between_two_ticks_has_the_wind_between_them() {
        let mut before = Wind::new(0.2, 10.0, 4_000.0);
        let mut last: Option<[i32; 2]> = None;
        for tick in 1..120 {
            let now = Wind::new(0.2 + tick as f32 * 0.005, 10.0 + tick as f32 * 0.7, 4_000.0 + f64::from(tick) / 60.0).after(&before);
            assert_eq!(before.until(&now, 1.0), now);
            for part in [0.25, 0.5, 0.75, 1.0] {
                let gust = before.until(&now, part).gusts().at(Vec2::new(31.0, -7.0));
                if let Some(last) = last.replace(gust) {
                    assert!((gust[0] - last[0]).abs() < 40 && (gust[1] - last[1]).abs() < 40, "tick {tick}, {part}: {last:?} to {gust:?}");
                }
            }
            before = now;
        }
    }
}
