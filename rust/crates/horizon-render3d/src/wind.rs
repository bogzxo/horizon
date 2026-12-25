//! The wind that plants sway in. Everything follows from the time, so the place of a leaf at any moment can be worked out
//! ahead, and two runs with the same times draw the same pictures.

use std::f64::consts::{PI, TAU};

use bytemuck::Zeroable;
use glam::{Vec2, Vec3};

use horizon_nanite::gpu::GpuWind;

use crate::trial;

/// Phases that plants of one size have. A plant, a branch and a leaf each have one of them.
pub const PHASES: usize = 64;
/// What the strongest wind has in a table.
const FULL: f64 = 2047.0;
const TURN: f64 = 1023.0;
/// Cells a side of the gusts, which repeat after that many.
const CELLS: usize = 32;
/// Metres a second of the strongest wind, taken over gusts and calm alike.
const SPEED: f32 = 12.0;
/// What a gust that is as strong as they are on average has of the strongest one.
const USUAL: f32 = 0.4;
/// How much of the difference between a gust and the calm there is in the air that carries smoke and drops along. The same
/// as in gusts.wgsl.
const GUSTY: f32 = 0.6;
/// How many times as fast as on average the air is in the strongest gust.
pub const IN_A_GUST: f32 = 1.0 + (1.0 / USUAL - 1.0) * GUSTY;
/// How much of a full swing branches and leaves keep in a breeze.
const CALM: f64 = 0.22;

/// It comes in gusts that travel over the land, each with a speed of its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wind {
    /// Where it blows to, along x and z. Its length does not count.
    pub direction: Vec2,
    /// From 0 for none to 1 for a storm.
    pub strength: f32,
    /// Seconds. What sways has the place that belongs to this moment.
    pub time: f64,
    /// How far each field of the gusts is from where this wind alone would have brought it, in cells along x and z. A wind
    /// that has always been the same has none of it, see [`Wind::after`].
    pub carried: [[f64; 2]; FIELDS.len()],
}

impl Default for Wind {
    fn default() -> Self {
        Self { direction: Vec2::X, strength: 0.0, time: 0.0, carried: Default::default() }
    }
}

/// How plants go to and fro, in swings a second: a slow wave and a quicker one that is less strong.
struct Tempo {
    stem: [f64; 2],
    branch: [f64; 2],
    leaf: [f64; 2],
}

/// Grass and bushes, and then large plants. The first of each is that of a breeze and the second that of a storm.
const TEMPI: [[Tempo; 2]; 2] = [
    [
        Tempo { stem: [0.0; 2], branch: [0.31, 0.53], leaf: [0.57, 0.93] },
        Tempo { stem: [0.47, 0.83], branch: [0.97, 1.61], leaf: [1.9, 3.1] },
    ],
    [
        Tempo { stem: [0.0; 2], branch: [0.17, 0.29], leaf: [0.47, 0.79] },
        Tempo { stem: [0.16, 0.27], branch: [0.49, 0.81], leaf: [1.5, 2.5] },
    ],
];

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
const FIELDS: [(usize, u64, f64); 5] = [(0, 0, 1.0), (1, 1, 1.0), (2, 2, 1.0), (0, 8, 0.6), (1, 9, 0.6)];
/// Seconds in which a wind that turns or gets stronger has come most of the way.
const TURNS: f64 = 0.4;
/// How much of each layer grass and bushes feel, and then large plants.
const FELT: [[f64; 3]; 2] = [[0.45, 0.35, 0.2], [0.6, 0.4, 0.0]];

impl Wind {
    /// This wind, where `before` blew until now. The gusts go on from where they are, although their way so far would have been
    /// another in this one, and plants get a moment to lean over to the other side.
    pub fn after(mut self, before: &Self) -> Self {
        if !before.blows() {
            return self;
        }
        let passed = self.time - before.time;
        // A world that stands still, as in an editor, has the new wind at once, and so has one that was somewhere else in time.
        if passed > 0.0 && passed < 1.0 {
            let part = 1.0 - (-passed / TURNS).exp();
            let more = f64::from(self.strength - before.strength);
            if more.abs() > 0.002 {
                self.strength = before.strength + (more * part) as f32;
            }
            let from = before.way();
            let turn = (self.way() - from + PI).rem_euclid(TAU) - PI;
            if turn.abs() > 0.001 {
                self.direction = Vec2::from_angle((from + turn * part) as f32);
            }
        }
        self.carried = std::array::from_fn(|at| {
            // What the time alone would have made of both.
            let [was, is] = [before, &self].map(|wind| wind.gone(at, self.time));
            [0, 1].map(|axis| before.carried[at][axis] + was[axis] - is[axis])
        });
        self
    }

    /// The angle it blows to.
    fn way(&self) -> f64 {
        let way = self.direction.try_normalize().unwrap_or(Vec2::X);
        f64::from(way.y).atan2(f64::from(way.x))
    }

    /// How far it has brought a field until `time`, in cells along x and z.
    fn gone(&self, field: usize, time: f64) -> [f64; 2] {
        let (layer, seed, pace) = FIELDS[field];
        // A breeze walks and a storm runs.
        let speed = (3.0 + 9.0 * f64::from(self.strength())) * f64::from(trial::GUST_SPEED.get()) * f64::from(grain()) / 64.0;
        // It hurries and dawdles, but never goes back.
        let (time, own) = (time * pace, 23.0 + 7.0 * seed as f64);
        let gone = speed * LAYERS[layer].speed * (time + 0.09 * own * (TAU * (time / own + 0.37 * seed as f64)).sin());
        let way = self.way();
        [way.cos() * gone, way.sin() * gone]
    }

    pub fn blows(&self) -> bool {
        self.strength() > 0.0
    }

    /// How far off its place the farthest vertex can be, in units of what a full weight and the strongest wind do, and
    /// for any time.
    pub fn reach(&self) -> f32 {
        // Along, across and up, each at its most, with all three weights full.
        let stem = self.strength();
        let [branch, leaf] = [(stem + self.breeze() * CALM as f32).min(1.0); 2];
        let along = stem + branch + leaf;
        let aside = (branch + leaf) * 0.5;
        // The whole numbers of a way that is turned aside are up to a hundredth too long.
        along.hypot(aside).max(aside) * 1.01
    }

    /// Metres a second in which it carries the air along, on average.
    pub fn speed(&self) -> Vec3 {
        let strength = if self.blows() { self.strength.min(1.0) * trial::WIND_STRENGTH.get() } else { 0.0 };
        let way = self.direction.try_normalize().unwrap_or(Vec2::X) * strength * SPEED;
        Vec3::new(way.x, 0.0, way.y)
    }

    fn strength(&self) -> f32 {
        let strength = self.strength * trial::WIND_STRENGTH.get();
        if strength.is_finite() { strength.clamp(0.0, 1.0) } else { 0.0 }
    }

    /// How much of the swaying in a breeze there is. Only the weakest wind has less than all of it.
    fn breeze(&self) -> f32 {
        (self.strength() * 4.0).min(1.0)
    }

    /// What the shaders read for one moment.
    pub fn table(&self) -> GpuWind {
        // The second one makes the number of a gust 1 where it is as strong as usual.
        let usual = self.strength() * USUAL * FULL as f32;
        let about = [grain(), if usual > 0.0 { 1.0 / usual } else { 0.0 }, 0.0, 0.0];
        // The map of the gusts takes a fifth of a millisecond, and in calm air nothing in it moves anything.
        if !self.blows() {
            return GpuWind { about, ..Zeroable::zeroed() };
        }
        let breeze = f64::from(self.breeze()) * CALM;
        let way = self.way();
        let time = self.time * f64::from(trial::WIND_TREMBLE.get());
        let phases = std::array::from_fn(|at| {
            let phase = (at % PHASES) as f64 / PHASES as f64;
            // Whole waves round the phases, so that the last phase goes over into the first.
            let wave = |[slow, quick]: [f64; 2]| {
                let part = |hertz: f64, waves: f64| (TAU * (hertz * time + waves * phase).fract()).sin();
                0.65 * part(slow, 1.0) + 0.35 * part(quick, 3.0)
            };
            let [calm, storm] = &TEMPI[at / PHASES];
            let part = |share: f64| (share * FULL).round() as i32;
            let pair = |low: i32, high: i32| low & 0xffff | high << 16;
            // A plant that is turned by an angle sees the wind turned back by it.
            let seen = way - TAU * phase;
            let [cos, sin] = [seen.cos(), seen.sin()].map(|part| (part * TURN).round() as i32);
            [
                // It leans with the wind and swings about that.
                pair(part(0.72 + 0.28 * wave(storm.stem)), part(breeze * wave(calm.branch))),
                pair(part(wave(storm.branch)), part(breeze * wave(calm.leaf))),
                part(wave(storm.leaf)) & 0xffff,
                pair(cos, sin),
            ]
        });
        GpuWind { about, phases, gusts: self.gusts() }
    }

    fn gusts(&self) -> [[u32; 4]; CELLS * CELLS / 4] {
        let strength = f64::from(self.strength());
        let field = |at: usize| {
            let (own, carried) = (self.gone(at, self.time), self.carried[at]);
            let (layer, seed, pace) = FIELDS[at];
            Field::new(&LAYERS[layer], seed, self.time * pace, [own[0] + carried[0], own[1] + carried[1]])
        };
        let (layers, turns) = ([0, 1, 2].map(field), [3, 4].map(field));
        let contrast = f64::from(trial::GUST_CONTRAST.get());
        let most = f64::from(trial::GUST_TURN.get()).to_radians();
        let gust = |parts: [f64; 3], felt: [f64; 3]| {
            let sum: f64 = parts.iter().zip(felt).map(|(part, felt)| part * felt).sum();
            // Most of the land is calm, and a gust has an edge at which it begins.
            let step = ((sum - 0.4) / 0.32).clamp(0.0, 1.0);
            let own = 0.12 + 0.88 * step * step * (3.0 - 2.0 * step);
            strength * (0.45 + (own - 0.45) * contrast)
        };
        let word = |number: usize| {
            let place = [number % CELLS, number / CELLS];
            let parts = layers.each_ref().map(|layer| layer.at(place));
            let [small, large] = FELT.map(|felt| gust(parts, felt));
            let [far, near] = turns.each_ref().map(|layer| layer.at(place) - 0.5);
            let aside = ((3.2 * far + 1.6 * near).clamp(-1.0, 1.0) * most).sin();
            let part = |share: f64, full: f64| (share * full).round() as u32;
            part(small, FULL) | (((aside * TURN).round() as i32 + 1023) as u32) << 11 | part(large, 1023.0) << 22
        };
        std::array::from_fn(|at| std::array::from_fn(|part| word(at * 4 + part)))
    }
}

/// How many 64ths of a cell of the gusts a metre has. From a gust to the calm beside it are four cells in the middle layer.
pub fn grain() -> f32 {
    256.0 / trial::GUST_SIZE.get().max(1.0)
}

/// Even noise from 0 to 1 that travels over the cells and repeats with them.
struct Field {
    corners: Vec<f64>,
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
        let corners = (0..(side * side) as u64)
            .map(|at| {
                let [old, new] = [life, life.wrapping_add(1)].map(|life| chance(at ^ seed << 16 ^ life << 24));
                old + (new - old) * part
            })
            .collect();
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
fn chance(of: u64) -> f64 {
    let mut bits = of.wrapping_add(0x9e37_79b9_7f4a_7c15);
    bits = (bits ^ bits >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    bits = (bits ^ bits >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((bits ^ bits >> 31) >> 32) as f64 / f64::from(u32::MAX)
}

/// The phase of a plant by its place. No two plants beside each other sway as one, and gusts don't need it, because they
/// have places of their own.
pub fn phase(place: [f32; 3]) -> u32 {
    let [x, _, z] = place.map(f64::from);
    let steps = |at: f64| (at * 128.0).round() as i64 as u64;
    (chance(steps(x).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ steps(z)) * PHASES as f64) as u32 % PHASES as u32
}

#[cfg(test)]
pub mod tests {
    use horizon_nanite::gpu::*;
    use horizon_nanite::payload::PREFIX_WORDS;

    use super::*;

    /// A storm at a moment, and at the one before it.
    pub fn blow(view: &mut GpuView, time: f64) {
        let wind = |time| Wind { direction: Vec2::new(0.8, -0.6), strength: 1.0, time, ..Wind::default() };
        (view.wind, view.wind_before) = (wind(time).table(), wind(time - 0.05).table());
        (view.detail[2], view.detail[3]) = (wind(time).reach(), wind(time).reach());
    }

    /// The flags of an instance that sways.
    pub fn swaying(phase: u32, turn: u32) -> u32 {
        INSTANCE_SWAYS | (phase & 63) << INSTANCE_PHASE_SHIFT | (turn & 63) << INSTANCE_TURN_SHIFT
    }

    /// The same cluster with a wind word at each vertex. It depends on the place alone, so two clusters agree at the
    /// vertices they share.
    pub fn with_weights(cluster: &[u32], header: &mut GpuClusterHeader, power: u32) -> Vec<u32> {
        let [vertices, triangles] = [0, 1].map(|at| header.counts[at] as usize);
        let words = (header.layout_bits & 255) as usize;
        let (places, rest) = cluster[PREFIX_WORDS..].split_at(vertices * 2);
        let mut made = cluster[..PREFIX_WORDS + vertices * 2].to_vec();
        for (place, attributes) in places.chunks_exact(2).zip(rest.chunks_exact(words)) {
            made.extend_from_slice(attributes);
            made.push(
                (place[0] ^ place[1].rotate_left(13))
                    .wrapping_mul(0x9e37_79b9)
                    .rotate_left(11)
                    .wrapping_mul(0x85eb_ca6b),
            );
        }
        made.extend_from_slice(&rest[vertices * words..][..triangles]);
        header.layout_bits = header.layout_bits & !255 | (words as u32 + 1) | horizon_nanite::sway_bits(power, f32::from_bits(cluster[3]));
        made
    }

    /// What `gust_at` of `gusts.wgsl` gives.
    pub fn gust(place: [f32; 2], slow: bool, table: &GpuWind) -> [i32; 2] {
        let cell = |x: i32, y: i32| {
            let number = ((y & 31) * 32 + (x & 31)) as usize;
            let word = table.gusts[number / 4][number % 4];
            let strong = if slow { (word >> 22) * 2 } else { word & 2047 };
            [strong as i32, (word >> 11 & 2047) as i32 - 1023]
        };
        let [x, y] = place.map(|at| (at * table.about[0]).floor() as i32);
        if slow {
            return cell(x + 32 >> 6, y + 32 >> 6);
        }
        let row = |y: i32| {
            let [left, right] = [cell(x >> 6, y), cell((x >> 6) + 1, y)];
            [0, 1].map(|part| left[part] * (64 - (x & 63)) + right[part] * (x & 63))
        };
        let [low, high] = [row(y >> 6), row((y >> 6) + 1)];
        [0, 1].map(|part| low[part] * (64 - (y & 63)) + high[part] * (y & 63) >> 12)
    }

    /// What `sway_steps` of `wind.wgsl` gives.
    pub fn steps(word: u32, instance: &GpuInstance, power: u32, table: &GpuWind) -> [i32; 3] {
        let flags = instance.flags;
        let slow = flags & INSTANCE_SLOW != 0;
        let [gust, aside] = gust([instance.world[0][3], instance.world[2][3]], slow, table);
        let low = |word: i32| i32::from(word as u16 as i16);
        let at = |phase: u32| {
            let words = &table.phases[(phase & 63) as usize + if slow { 64 } else { 0 }];
            [
                low(words[0]) * gust,
                (words[0] >> 16) * (2047 - gust) + low(words[1]) * gust,
                (words[1] >> 16) * (2047 - gust) + low(words[2]) * gust,
            ]
            .map(|part| part >> 11)
        };
        let phase = flags >> INSTANCE_PHASE_SHIFT;
        let [stem, branch, leaf] = [word & 127, word >> 7 & 127, (word >> 14 & 63) * 2].map(|weight| weight as i32);
        let (on_branch, on_leaf) = (phase + (word >> 20), phase + (word >> 26));
        let across = (branch * at(on_branch + 16)[1] + leaf * at(on_leaf + 16)[2]) / 2;
        let along = stem * at(phase)[0] + branch * at(on_branch)[1] + leaf * at(on_leaf)[2];
        let way = table.phases[(flags >> INSTANCE_TURN_SHIFT & 63) as usize][3];
        let (cos, sin) = (low(way), way >> 16);
        let square = aside * aside >> 10;
        let ahead = 1023 - (square >> 1) - (square * square >> 13);
        let (cos, sin) = (cos * ahead - sin * aside >> 10, cos * aside + sin * ahead >> 10);
        [along * cos - across * sin, across * 1023, along * sin + across * cos]
            .map(|moved| moved + (1 << (27 - power)) >> (28 - power))
    }

    fn standing(at: [f32; 2], flags: u32) -> GpuInstance {
        let world = [[1.0, 0.0, 0.0, at[0]], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, at[1]]];
        GpuInstance { world, flags, ..Zeroable::zeroed() }
    }

    #[test]
    fn nothing_goes_farther_than_the_reach() {
        for strength in [0.05, 0.3, 1.0] {
            let mut most = 0f32;
            for step in 0..300u32 {
                let wind = Wind { strength, time: f64::from(step) * 0.37, ..Default::default() };
                let table = wind.table();
                for turn in 0..64 {
                    let word = 127 | 127 << 7 | 63 << 14 | step.wrapping_mul(0x9e37_79b9) << 20;
                    let slow = if turn % 2 == 0 { INSTANCE_SLOW } else { 0 };
                    let plant = standing([turn as f32 * 7.3, step as f32 * 3.1], swaying(step * 7, turn) | slow);
                    let gone = steps(word, &plant, 12, &table).map(|steps| steps as f32 / 4096.0);
                    most = most.max(gone.into_iter().fold(0.0, |most, by| most.max(by.abs())));
                    assert!(gone.into_iter().all(|by| by.abs() <= wind.reach()), "{gone:?}");
                }
            }
            println!("{most} of {} at {strength}", Wind { strength, ..Default::default() }.reach());
        }
    }

    #[test]
    fn a_table_stays_within_what_the_shader_can_hold() {
        let low = |word: i32| i32::from(word as u16 as i16);
        for step in 0..1000 {
            let wind = Wind { strength: 1.0, time: f64::from(step) * 1.37, direction: Vec2::new(0.3, -2.0), ..Default::default() };
            let table = wind.table();
            for [a, b, c, way] in table.phases {
                assert!((0..=2047).contains(&low(a)));
                assert!([a >> 16, low(b), b >> 16, low(c)].iter().all(|part| part.abs() <= 2047), "{a:x} {b:x} {c:x}");
                let (cos, sin) = (low(way), way >> 16);
                assert!((f64::from(cos * cos + sin * sin).sqrt() - TURN).abs() < 1.5, "{cos} {sin}");
            }
            assert!(table.gusts.iter().flatten().all(|word| (word >> 11 & 2047) <= 2046));
        }
        // All weights full: along the wind, and turned.
        let along = 127i64 * 2047 * 2 + 126 * 2047;
        let across = (127 * 2047 + 126 * 2047) / 2;
        assert!((along + across) * 1034 < i64::from(i32::MAX));
    }

    /// What `air_at` of `gusts.wgsl` gives: how many times as fast as on average.
    fn air(place: [f32; 2], table: &GpuWind) -> f32 {
        1.0 + (gust(place, false, table)[0] as f32 * table.about[1] - 1.0) * GUSTY
    }

    /// Smoke in gusts gets as far as smoke in a steady wind, and never farther than those who look for its ground believe.
    #[test]
    fn the_air_is_as_fast_as_it_says_on_average() {
        let text = include_str!("wgsl/gusts.wgsl");
        assert!(text.contains(&format!("const GUSTY = {GUSTY:?};")), "the shader has another number");
        for strength in [0.1, 0.5] {
            let (mut sum, mut most, mut least) = (0.0, 0f32, f32::MAX);
            for minute in 0..60 {
                let table = Wind { strength, time: f64::from(minute) * 47.0, ..Default::default() }.table();
                for at in 0..400 {
                    let air = air([at as f32 * 7.3, at as f32 * 17.9], &table);
                    (sum, most, least) = (sum + air / 24_000.0, most.max(air), least.min(air));
                }
            }
            println!("{sum} on average, from {least} to {most}");
            assert!((0.9..1.1).contains(&sum) && most <= IN_A_GUST * 1.01 && most > 1.6 && least > 0.4);
        }
        let speeds = [0.0, 0.5, 1.0, 3.0].map(|strength| Wind { strength, direction: Vec2::Y, ..Default::default() }.speed());
        assert!(speeds[0] == Vec3::ZERO && speeds[1].x == 0.0 && speeds[2] == speeds[1] * 2.0 && speeds[3] == speeds[2]);
    }

    /// Gusts and calm patches at the same time, which travel with the wind and are never the same twice.
    #[test]
    fn gusts_travel_over_the_land() {
        let table = |time: f64| Wind { strength: 1.0, time, ..Default::default() }.table();
        let strong = |table: &GpuWind, slow: bool| -> Vec<i32> {
            let shift = if slow { 22 } else { 0 };
            table.gusts.iter().flatten().map(|word| (word >> shift & if slow { 1023 } else { 2047 }) as i32).collect()
        };
        let (mut veers, mut calms) = (0, 0.0);
        for minute in 0..30 {
            let now = table(f64::from(minute) * 60.0);
            let map = strong(&now, false);
            let part = |found: &dyn Fn(i32) -> bool| map.iter().filter(|gust| found(**gust)).count() as f32 / 1024.0;
            let (calm, gust) = (part(&|gust| gust < 700), part(&|gust| gust > 1000));
            assert!(calm > 0.02, "minute {minute} has no calm: {calm}");
            assert!(gust > 0.01, "minute {minute} has no gust: {gust}");
            calms += calm / 30.0;
            veers += now.gusts.iter().flatten().filter(|word| ((**word >> 11 & 2047) as i32 - 1023).abs() > 250).count();
        }
        assert!(calms > 0.3, "so much of the land is calm: {calms}");
        assert!(veers > 1024, "it goes the same way everywhere: {veers}");

        // Half a second later the map fits best when it is pushed along x, by something like 10 m a second.
        let [before, after] = [table(50.0), table(50.5)].map(|table| strong(&table, false));
        let off = |by: usize| -> i64 {
            (0..1024).map(|at| i64::from(after[at] - before[at / 32 * 32 + (at + 32 - by) % 32]).pow(2)).sum()
        };
        let best = (0..32).min_by_key(|by| off(*by)).unwrap();
        assert!((1..=3).contains(&best), "{best} cells");
    }

    /// Between two frames nothing jumps, also when a gust ends or the map begins again.
    #[test]
    fn the_wind_is_smooth() {
        let table = |step: u32| Wind { strength: 1.0, time: 7.0 + f64::from(step) / 60.0, ..Default::default() }.table();
        let plants: Vec<_> = (0..40)
            .map(|at| standing([at as f32 * 11.7 - 200.0, at as f32 * 5.3], swaying(at * 5, at) | [0, INSTANCE_SLOW][at as usize % 2]))
            .collect();
        let mut before = table(0);
        for step in 1..600 {
            let now = table(step);
            for plant in &plants {
                // The stem alone, which leans by a full weight.
                let [from, to] = [&before, &now].map(|table| steps(127, plant, 12, table));
                let moved = [0, 2].map(|axis| (to[axis] - from[axis]) as f32 / 4096.0);
                assert!(moved.iter().all(|by| by.abs() < 0.06), "{moved:?} at {step}");
            }
            before = now;
        }
    }

    /// After ten minutes a gust has gone for miles, and would be somewhere else if the whole way were turned with the wind.
    #[test]
    fn gusts_stay_when_the_wind_turns_or_gets_stronger() {
        let strong = |wind: &Wind| -> Vec<i64> {
            wind.table().gusts.iter().flatten().map(|word| i64::from(word & 2047)).collect()
        };
        let off = |a: &Wind, b: &Wind| -> i64 { strong(a).iter().zip(strong(b)).map(|(a, b)| (a - b).abs()).sum() };
        // Far enough from a storm that the switch for the strength of all winds doesn't make both the strongest there is.
        let before = Wind { strength: 0.5, time: 600.0, ..Default::default() };
        let same = Wind { time: 600.0 + 1.0 / 60.0, ..before };
        assert_eq!(same.after(&before), same, "nothing is carried while it stays the same");
        let usual = off(&before, &same);
        for changed in [Wind { direction: Vec2::from_angle(0.02), ..same }, Wind { strength: 0.49, ..same }] {
            assert!(off(&before, &changed) > usual * 4, "{} by itself, {usual} usually", off(&before, &changed));
            let after = off(&before, &changed.after(&before));
            assert!(after < usual * 3, "{after}, and {usual} usually");
        }

        // It turns round in a moment, not in a frame, and is the wind that was asked for then.
        let behind = |frame: u32| Wind { direction: -Vec2::X, time: 600.0 + f64::from(frame) / 60.0, ..before };
        let mut wind = before;
        for frame in 1..300 {
            let next = behind(frame).after(&wind);
            assert!(next.direction.normalize().dot(wind.direction.normalize()) > 0.98, "frame {frame}");
            assert!(off(&wind, &next) < usual * 4, "frame {frame}");
            wind = next;
        }
        assert_eq!(wind.direction, -Vec2::X);
        // A world that stands still has it at once.
        assert_eq!(Wind { direction: Vec2::Y, ..wind }.after(&wind).direction, Vec2::Y);
    }

    #[test]
    fn no_wind_moves_nothing() {
        let moves = |wind: &Wind| {
            let table = wind.table();
            let word = 127 | 127 << 7 | 63 << 14;
            (0..64).any(|at| steps(word, &standing([at as f32 * 3.0, 0.0], swaying(at, at)), 12, &table) != [0; 3])
        };
        assert!(!moves(&Wind::default()));
        assert_eq!(Wind::default().reach(), 0.0);
        assert!(!moves(&Wind { strength: f32::NAN, direction: Vec2::ZERO, ..Wind::default() }));
        assert!(moves(&Wind { strength: 0.2, time: 3.0, ..Wind::default() }));
    }

    #[test]
    fn neighbours_differ_and_places_keep_their_phase() {
        let row: Vec<u32> = (0..64).map(|at| phase([at as f32 * 0.5, 0.0, 3.0])).collect();
        assert_eq!(row, (0..64).map(|at| phase([at as f32 * 0.5, 9.0, 3.0])).collect::<Vec<_>>());
        assert!(row.windows(2).filter(|pair| pair[0] != pair[1]).count() > 40);
        assert!(row.iter().all(|phase| *phase < 64));
    }
}
