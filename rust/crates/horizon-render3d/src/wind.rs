//! How plants sway in the wind of the world, whose gusts [`horizon_nature`] makes. Everything follows from the time, so the
//! place of a leaf at any moment can be worked out ahead, and two runs with the same times draw the same pictures.

use std::f64::consts::TAU;

use bytemuck::Zeroable;

use horizon_nanite::gpu::GpuWind;
use horizon_nature::{CELLS, FULL, TURN, USUAL, chance};
pub use horizon_nature::{IN_A_GUST, Wind, grain};

/// Phases that plants of one size have. A plant, a branch and a leaf each have one of them.
pub const PHASES: usize = 64;
/// How much of a full swing branches and leaves keep in a breeze.
const CALM: f64 = 0.22;
/// Everything goes to and fro this many times as fast as [`TEMPI`] say.
const PACE: f64 = 0.6;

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

/// What the renderer wants from a wind.
pub trait Sways {
    /// How far off its place the farthest vertex can be, in units of what a full weight and the strongest wind do, and for any
    /// time.
    fn reach(&self) -> f32;
    /// What the shaders read for one moment.
    fn table(&self) -> GpuWind {
        self.table_for(false)
    }
    /// Streamed trees use slower, coherent crown motion on the same gust map.
    fn table_for(&self, forest: bool) -> GpuWind;
}

impl Sways for Wind {
    fn reach(&self) -> f32 {
        // Along, across and up, each at its most, with all three weights full.
        let stem = self.strength();
        let [branch, leaf] = [(stem + breeze(self) * CALM as f32).min(1.0); 2];
        let along = stem + branch + leaf;
        let aside = (branch + leaf) * 0.5;
        // The whole numbers of a way that is turned aside are up to a hundredth too long.
        along.hypot(aside).max(aside) * 1.01
    }

    fn table_for(&self, forest: bool) -> GpuWind {
        // The second one makes the number of a gust 1 where it is as strong as usual. The third is metres a second on average.
        let usual = self.strength() * USUAL * FULL as f32;
        let about = [grain(), if usual > 0.0 { 1.0 / usual } else { 0.0 }, self.speed().length(), 0.0];
        // The map of the gusts takes a fifth of a millisecond, and in calm air nothing in it moves anything.
        if !self.blows() {
            return GpuWind { about, ..Zeroable::zeroed() };
        }
        let breeze = f64::from(breeze(self)) * CALM;
        let way = self.way();
        let time = self.time * PACE;
        let phases = std::array::from_fn(|at| {
            let phase = (at % PHASES) as f64 / PHASES as f64;
            // Whole waves round the phases, so that the last phase goes over into the first.
            let wave = |[slow, quick]: [f64; 2]| {
                let part = |hertz: f64, waves: f64| (TAU * (hertz * time + waves * phase).fract()).sin();
                0.65 * part(slow, 1.0) + 0.35 * part(quick, 3.0)
            };
            let [calm, storm] = &TEMPI[at / PHASES];
            // PACE converts these to 0.20 and 0.31 Hz for the crown
            // and 0.27 to 0.49 Hz for branches. Grass keeps its own pace.
            let tree = forest && at >= PHASES;
            let stem = if tree { [0.34, 0.52] } else { storm.stem };
            let bough = if tree { [0.45, 0.63] } else { calm.branch };
            let part = |share: f64| (share * FULL).round() as i32;
            let pair = |low: i32, high: i32| low & 0xffff | high << 16;
            // A plant that is turned by an angle sees the wind turned back by it.
            let seen = way - TAU * phase;
            let [cos, sin] = [seen.cos(), seen.sin()].map(|part| (part * TURN).round() as i32);
            [
                // It leans with the wind and swings about that.
                pair(part(if tree { 0.86 + 0.14 * wave(stem) } else { 0.72 + 0.28 * wave(stem) }), part(breeze * wave(bough))),
                pair(part(wave(storm.branch)), part(breeze * wave(calm.leaf))),
                part(wave(storm.leaf)) & 0xffff,
                pair(cos, sin),
            ]
        });
        let gusts = self.gusts();
        // Tree drag grows roughly with the square of the local air speed.
        // Keep the same moving fronts, wind direction and grass samples.
        // At steady wind there is no contrast to increase between gusts.
        let peak = (self.strength() * 1023.0).max(1.0);
        let drag = if self.gusts.is_finite() { self.gusts.clamp(0.0, 1.0) } else { 1.0 } * 0.85;
        let word = |number: usize| {
            let word = gusts.cell([number % CELLS, number / CELLS]);
            if !forest {
                return word;
            }
            let strength = (word >> 22) as f32;
            let response = strength * (1.0 - drag * (1.0 - strength / peak).max(0.0));
            (word & 0x003f_ffff) | ((response.round() as u32) << 22)
        };
        let gusts = std::array::from_fn(|at| std::array::from_fn(|part| word(at * 4 + part)));
        GpuWind { about, phases, gusts }
    }
}

/// How much of the swaying in a breeze there is. Only the weakest wind has less than all of it.
fn breeze(wind: &Wind) -> f32 {
    (wind.strength() * 4.0).min(1.0)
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
    use glam::Vec2;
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
        let [mut stem, branch, mut leaf] = [word & 127, word >> 7 & 127, (word >> 14 & 63) * 2].map(|weight| weight as i32);
        if slow && instance.user & 0x3000 != 0 && flags & (INSTANCE_WHOLE | INSTANCE_PART) == 0 {
            stem += (stem * 2) / 3;
            leaf = (leaf * gust + 3070) / 6141;
        }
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

    /// The shader and whoever asks on the processor have the same gust at a place, and the same air.
    #[test]
    fn the_shader_has_the_gusts_that_all_have() {
        assert!(include_str!("wgsl/gusts.wgsl").contains(&format!("const GUSTY = {:?};", horizon_nature::GUSTY)));
        for step in 0..40 {
            let wind = Wind::new(0.05 + step as f32 * 0.03, step as f32 * 31.0, f64::from(step) * 17.7);
            let (table, gusts) = (wind.table(), wind.gusts());
            for at in 0..100 {
                let place = Vec2::new(at as f32 * 5.3 - 200.0, at as f32 * -9.1 + 300.0);
                assert_eq!(gust(place.into(), false, &table), gusts.at(place));
            }
        }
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
    fn streamed_crowns_and_grass_share_gusts_but_keep_their_own_pace() {
        let wind = Wind { strength: 0.6, time: 3.8, ..Wind::default() };
        let normal = wind.table();
        let forest = wind.table_for(true);
        let mut largest_drop = 0;
        for (original, crown) in normal.gusts.iter().flatten().zip(forest.gusts.iter().flatten()) {
            assert_eq!(original & 0x003f_ffff, crown & 0x003f_ffff);
            assert!(crown <= original);
            largest_drop = largest_drop.max((original >> 22) - (crown >> 22));
        }
        assert!(largest_drop > 100);
        let steady = Wind { gusts: 0.0, ..wind };
        assert_eq!(steady.table().gusts, steady.table_for(true).gusts);
        assert_eq!(normal.phases[..PHASES], forest.phases[..PHASES]);
        assert_ne!(normal.phases[PHASES..], forest.phases[PHASES..]);
        assert_eq!(forest.phases, wind.table_for(true).phases);
    }

    #[test]
    fn gusts_move_the_stand_without_moving_the_roots_or_exceeding_the_bounds() {
        let flags = swaying(10, 0) | INSTANCE_SLOW;
        let mut plant = standing([0., 0.], flags);
        let mut top = 0.0_f32;
        let mut travel = [0.0_f32; 2];
        let mut last = [[0.0_f32; 32]; 2];
        for tick in 0..=24 {
            let wind = Wind::new(0.6, 75., tick as f64 * 0.5);
            let table = wind.table_for(true);
            for i in 0..32 {
                plant.world[2][3] = (i as f32 - 16.) * 3.;
                for (j, user) in [0, 2 << 12].into_iter().enumerate() {
                    plant.user = user;
                    let shift = |word| steps(word, &plant, 12, &table).map(|x| x as f32 / 4096.);
                    assert_eq!(shift(0), [0.; 3]);
                    assert!(shift(0x000f_ffff).into_iter().all(|v| v.abs() <= wind.reach()));
                    let z = shift(127)[2];
                    top = top.max(z);
                    if tick > 0 {
                        travel[j] += (z - last[j][i]).abs();
                    }
                    last[j][i] = z;
                }
            }
        }
        assert!(top > 0.7 && travel[1] > 1.5 * travel[0], "peak {top}, half-second travel {travel:?}");
        let shader = include_str!("wgsl/wind.wgsl");
        assert!(shader.contains("stem += (stem * 2) / 3;"));
        assert!(shader.contains("leaf = (leaf * gust.x + 3070) / 6141;"));
        assert!((2.1_f32 + 0.34).hypot(0.22) * 1.01 < 2.5);
    }

    #[test]
    fn neighbours_differ_and_places_keep_their_phase() {
        let row: Vec<u32> = (0..64).map(|at| phase([at as f32 * 0.5, 0.0, 3.0])).collect();
        assert_eq!(row, (0..64).map(|at| phase([at as f32 * 0.5, 9.0, 3.0])).collect::<Vec<_>>());
        assert!(row.windows(2).filter(|pair| pair[0] != pair[1]).count() > 40);
        assert!(row.iter().all(|phase| *phase < 64));
    }
}
