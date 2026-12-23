//! The wind that plants sway in. Everything follows from the time, so the place of a leaf at any moment can be worked out
//! ahead, and two runs with the same times draw the same pictures.

use std::f64::consts::TAU;

use glam::Vec2;

/// Phases a table has. A plant, a branch and a leaf each have one of them.
pub const PHASES: usize = 64;
/// What the strongest wind has in a table.
const FULL: f64 = 2047.0;
const TURN: f64 = 1023.0;

/// The same wind blows everywhere, and its gusts reach plants one after the other by their phases.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wind {
    /// Where it blows to, along x and z. Its length does not count.
    pub direction: Vec2,
    /// From 0 for none to 1 for a storm.
    pub strength: f32,
    /// Seconds. What sways has the place that belongs to this moment.
    pub time: f64,
}

impl Default for Wind {
    fn default() -> Self {
        Self { direction: Vec2::X, strength: 0.0, time: 0.0 }
    }
}

/// What `wind.wgsl` reads for one moment. By phase: how far a stem leans with the wind, a branch swings and a leaf
/// flutters. The last number is by turn, the way of the wind as a plant with that turn sees it.
pub type Table = [[i32; 4]; PHASES];

impl Wind {
    pub fn blows(&self) -> bool {
        self.strength > 0.0
    }

    /// How far off its place the farthest vertex can be, in units of what a full weight and the strongest wind do, and
    /// for any time.
    pub fn reach(&self) -> f32 {
        // Along, across and up, each at its most, with all three weights full.
        let [stem, branch, leaf] = [1.0f32, 1.0, 1.0].map(|most| most * self.strength());
        let along = stem + branch + leaf;
        let aside = (branch + leaf) * 0.5;
        along.hypot(aside).max(aside)
    }

    fn strength(&self) -> f32 {
        if self.strength.is_finite() { self.strength.clamp(0.0, 1.0) } else { 0.0 }
    }

    pub fn table(&self) -> Table {
        let strength = f64::from(self.strength());
        let way = self.direction.try_normalize().unwrap_or(Vec2::X);
        let way = f64::from(way.y).atan2(f64::from(way.x));
        std::array::from_fn(|at| {
            let phase = at as f64 / PHASES as f64;
            // Whole waves round the phases, so that the last phase goes over into the first.
            let wave = |hertz: f64, waves: f64| (TAU * (hertz * self.time + waves * phase).fract()).sin();
            // It leans with the wind, more in a gust, and swings about that.
            let gust = 0.5 + 0.3 * wave(0.11, 1.0) + 0.2 * wave(0.23, 2.0);
            let stem = gust * (0.75 + 0.25 * wave(0.45, 1.0));
            let branch = (0.4 + 0.6 * gust) * (0.7 * wave(0.8, 1.0) + 0.3 * wave(1.9, 3.0));
            let leaf = (0.3 + 0.7 * gust) * (0.6 * wave(3.1, 1.0) + 0.4 * wave(5.3, 2.0));
            let part = |share: f64| (share * strength * FULL).round() as i32;
            // A plant that is turned by an angle sees the wind turned back by it.
            let seen = way - TAU * phase;
            let [cos, sin] = [seen.cos(), seen.sin()].map(|part| (part * TURN).round() as i32);
            [part(stem), part(branch), part(leaf), cos & 0xffff | sin << 16]
        })
    }
}

/// The phase of a plant by its place: gusts go over the land, and neighbours don't sway as one.
pub fn phase(place: [f32; 3]) -> u32 {
    let [x, _, z] = place.map(f64::from);
    // One wave of gusts is some 40 m long.
    let wave = (x * 0.8 + z * 0.6) / 40.0;
    let bits =
        ((x * 128.0).round() as i64 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ ((z * 128.0).round() as i64 as u64);
    let own = (bits.wrapping_mul(0xd6e8_feb8_6659_fd93) >> 32) as u32 as f64 / f64::from(u32::MAX);
    ((wave - 0.2 * own).rem_euclid(1.0) * PHASES as f64) as u32 % PHASES as u32
}

#[cfg(test)]
pub mod tests {
    use bytemuck::Zeroable;
    use horizon_nanite::gpu::*;
    use horizon_nanite::payload::PREFIX_WORDS;

    use super::*;

    /// A storm at a moment, and at the one before it.
    pub fn blow(view: &mut GpuView, time: f64) {
        let wind = |time| Wind { direction: Vec2::new(0.8, -0.6), strength: 1.0, time };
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

    /// What `sway_steps` of `wind.wgsl` gives.
    pub fn steps(word: u32, flags: u32, power: u32, table: &Table) -> [i32; 3] {
        let at = |phase: u32| table[(phase & 63) as usize];
        let phase = flags >> INSTANCE_PHASE_SHIFT;
        let [stem, branch, leaf] = [word & 127, word >> 7 & 127, (word >> 14 & 63) * 2].map(|weight| weight as i32);
        let (on_branch, on_leaf) = (phase + (word >> 20), phase + (word >> 26));
        let across = (branch * at(on_branch + 16)[1] + leaf * at(on_leaf + 16)[2]) / 2;
        let along = stem * at(phase)[0] + branch * at(on_branch)[1] + leaf * at(on_leaf)[2];
        let way = at(flags >> INSTANCE_TURN_SHIFT)[3];
        let (cos, sin) = (i32::from(way as u16 as i16), way >> 16);
        [along * cos - across * sin, across * 1023, along * sin + across * cos]
            .map(|moved| moved + (1 << (27 - power)) >> (28 - power))
    }

    #[test]
    fn nothing_goes_farther_than_the_reach() {
        let mut most = 0f32;
        for step in 0..500u32 {
            let wind = Wind { strength: 1.0, time: f64::from(step) * 0.37, ..Default::default() };
            let table = wind.table();
            for turn in 0..64 {
                let word = 127 | 127 << 7 | 63 << 14 | step.wrapping_mul(0x9e37_79b9) << 20;
                let gone = steps(word, swaying(step * 7, turn), 12, &table).map(|steps| steps as f32 / 4096.0);
                most = most.max(gone.into_iter().fold(0.0, |most, by| most.max(by.abs())));
                assert!(gone.into_iter().all(|by| by.abs() <= wind.reach()), "{gone:?}");
            }
        }
        println!("{most} of {}", Wind { strength: 1.0, ..Default::default() }.reach());
        let _ = GpuView::zeroed();
    }

    #[test]
    fn a_table_stays_within_what_the_shader_can_hold() {
        for step in 0..4000 {
            let wind = Wind { strength: 1.0, time: f64::from(step) * 0.37, direction: Vec2::new(0.3, -2.0) };
            for [stem, branch, leaf, way] in wind.table() {
                assert!(
                    (0..=2047).contains(&stem) && branch.abs() <= 2047 && leaf.abs() <= 2047,
                    "{stem} {branch} {leaf}"
                );
                let (cos, sin) = (i32::from(way as u16 as i16), way >> 16);
                assert!((f64::from(cos * cos + sin * sin).sqrt() - TURN).abs() < 1.5, "{cos} {sin}");
            }
        }
        // All weights full: along the wind, and turned.
        let along = 127i64 * 2047 * 2 + 126 * 2047;
        let across = (127 * 2047 + 126 * 2047) / 2;
        assert!((along + across) * 1023 < i64::from(i32::MAX));
    }

    #[test]
    fn no_wind_moves_nothing() {
        assert!(Wind::default().table().iter().all(|[stem, branch, leaf, _]| [*stem, *branch, *leaf] == [0; 3]));
        assert_eq!(Wind::default().reach(), 0.0);
        let broken = Wind { strength: f32::NAN, direction: Vec2::ZERO, ..Wind::default() };
        assert!(broken.table().iter().all(|entry| entry[..3] == [0; 3]));
    }

    #[test]
    fn neighbours_differ_and_places_keep_their_phase() {
        let row: Vec<u32> = (0..64).map(|at| phase([at as f32 * 0.5, 0.0, 3.0])).collect();
        assert_eq!(row, (0..64).map(|at| phase([at as f32 * 0.5, 9.0, 3.0])).collect::<Vec<_>>());
        assert!(row.windows(2).filter(|pair| pair[0] != pair[1]).count() > 40);
        assert!(row.iter().all(|phase| *phase < 64));
    }
}
