//! Rivers as the card has them: the cuts of all of them in one buffer, which every view reads.

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3, Vec3Swizzles, Vec4};
use horizon_nature::Stretch;

use super::Water;
use crate::resources::{Gpu, storage_buffer};

/// Squares from bank to bank. `ACROSS` in stream.wgsl.
pub const ACROSS: u32 = 8;
/// Of all rivers together. A river has 4,096 at most.
const MOST: usize = 1 << 16;
/// Seconds after which a layer of ripples begins anew, see stream.wgsl.
const PERIOD: f64 = 1.6;
/// After so many seconds [`clock`] begins anew. The patterns of a fall in flow.wgsl go into it without a rest.
const ROUND: f64 = 64.0;
/// The slowest that water counts as for the seconds that it has been on its way, in metres a second.
const SLOWEST: f32 = 0.15;
/// Metres that water falls until most of it is white.
const CLEAR_FALL: f32 = 0.22;
/// Metres over which a river begins and ends where it isn't a lake.
const FADES: f32 = 0.8;

/// `Cut` in river.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuCut {
    /// From the middle of the box around the river.
    middle: [f32; 3],
    half: f32,
    along: [f32; 2],
    speed: f32,
    slope: f32,
    gone: f32,
    own: f32,
    white: f32,
    shown: f32,
    since: f32,
    bend: f32,
    wake: f32,
    pad: f32,
}

/// How much of the water is white where it goes down so steeply, or so fast by itself. A meadow has brooks that go down 2 cm on a
/// metre, and rapids begin at about 8. A fall begins clear at its top, and takes air in on its way down. Wild water breaks as if it went
/// down so much more, and as if it had so much more of the force that is in its speed.
fn breaks(cut: &Stretch) -> f32 {
    let between = |value: f32, from: f32, to: f32| {
        let part = ((value - from) / (to - from)).clamp(0.0, 1.0);
        part * part * (3.0 - 2.0 * part)
    };
    let has_air = 1.0 - (-cut.fallen * cut.turbulence / CLEAR_FALL).exp();
    let steep = between(-cut.slope * cut.turbulence, 0.07, 0.4);
    let fast = between(cut.runs().abs() * cut.turbulence.sqrt(), 1.6, 4.5);
    (steep * has_air).max(0.8 * fast * has_air.max(1.0 - steep))
}

/// Turn over one channel width, sampled in metres so adding more sections
/// doesn't change the strength of the bend. The wake follows the same
/// turn one width downstream, including for a river with reversed flow.
fn turns_at(river: &[Stretch], cut: &Stretch) -> (f32, f32) {
    if river.len() < 2 {
        return (0.0, 0.0);
    }
    let heading = |at: f32| {
        let next = river.partition_point(|c| c.gone < at).clamp(1, river.len() - 1);
        let (a, b) = (&river[next - 1], &river[next]);
        let t = ((at - a.gone) / (b.gone - a.gone).max(0.001)).clamp(0.0, 1.0);
        a.along.lerp(b.along, t).normalize_or_zero()
    };
    let half = cut.half;
    let ahead = half.copysign(cut.speed);
    let before = heading(cut.gone - ahead);
    let after = heading(cut.gone + ahead);
    let upstream = heading(cut.gone - 3.0 * ahead);
    let sign = 1.0_f32.copysign(cut.speed);
    (sign * before.perp_dot(after), sign * upstream.perp_dot(before))
}

/// What the shaders know of each cut. Foam goes with the water, so there is some behind each steep piece.
pub fn cuts_of(river: &[Stretch], position: Vec3) -> impl Iterator<Item = GpuCut> {
    let length = river.last().map_or(0.0, |cut| cut.gone);
    // It comes to an end slowly, but not where it is a lake by then.
    let end = move |cut: Option<&Stretch>, away: f32| match cut {
        Some(cut) if cut.own > 0.5 => (away / FADES.min(length * 0.25).max(1.0e-3)).min(1.0),
        _ => 1.0,
    };
    let (first, last) = (river.first(), river.last());
    let (mut white, mut gone, mut since, mut before) = (0.0_f32, 0.0, 0.0, None);
    river.iter().map(move |cut| {
        let runs = cut.runs();
        let carried = white * (-(cut.gone - gone) / (0.6 + 1.1 * runs.abs())).exp();
        // Against its way for one that flows back to where it begins.
        let mean = (runs + before.replace(runs).unwrap_or(runs)) * 0.5;
        since += (cut.gone - gone) / mean.abs().max(SLOWEST) * if mean < 0.0 { -1.0 } else { 1.0 };
        (white, gone) = (breaks(cut).max(carried), cut.gone);
        let (bend, wake) = turns_at(river, cut);
        GpuCut {
            middle: (cut.middle - position).into(),
            half: cut.half.max(1.0e-3),
            along: cut.along.into(),
            speed: runs,
            slope: cut.slope.clamp(-4.0, 4.0),
            gone: cut.gone,
            own: cut.own,
            white,
            shown: end(first, cut.gone).min(end(last, length - cut.gone)),
            since,
            bend,
            wake,
            pad: 0.0,
        }
    })
}

/// How far the two layers of ripples are: the share of its time that the first one has gone, and which one it is for both. They take
/// turns, so that one is at its best when the other begins anew.
pub fn turns(seconds: f64) -> [f32; 3] {
    let time = seconds / PERIOD;
    let number = |time: f64| time.floor().rem_euclid(1024.0) as f32;
    [time.rem_euclid(1.0) as f32, number(time), number(time + 0.5)]
}

/// The seconds that the patterns of falls go by.
pub fn clock(seconds: f64) -> f32 {
    seconds.rem_euclid(ROUND) as f32
}

/// How far the surface of a river is over the eye, and the metres to it from above. `None` for an eye that isn't over or under it.
pub fn over(river: &[Stretch], eye: Vec3) -> Option<f32> {
    let flat = |at: Vec3| Vec2::new(at.x, at.z);
    let level = |pair: &[Stretch]| {
        let [a, b] = pair else { return None };
        let from = (flat(eye) - flat(a.middle)).dot(a.along);
        let to = (flat(b.middle) - flat(eye)).dot(b.along);
        if from < 0.0 || to < 0.0 {
            return None;
        }
        let part = from / (from + to).max(1.0e-6);
        let away = flat(eye).distance(flat(a.middle).lerp(flat(b.middle), part));
        (away <= a.half + (b.half - a.half) * part).then(|| a.middle.y + (b.middle.y - a.middle.y) * part - eye.y)
    };
    // Of two pieces over each other, as in a bend, the nearer one.
    river.windows(2).filter_map(level).min_by(|a, b| a.abs().total_cmp(&b.abs()))
}

/// Metres from the eye to the nearest cut.
pub fn away(river: &[Stretch], eye: Vec3) -> f32 {
    river.iter().map(|cut| (cut.middle.distance(eye) - cut.half).max(0.0)).fold(f32::MAX, f32::min)
}

/// A section owns the strips starting in one cell, including the one
/// reaching into the next. Both share the original cut at the join.
pub(super) struct Section {
    first: u32,
    end: u32,
    min: Vec3,
    max: Vec3,
}

fn sections(cuts: &[Stretch]) -> Vec<Section> {
    let cell = |cut: &Stretch| (cut.middle.xz() / super::RIVER_CELL).floor();
    let mut out = Vec::new();
    let mut first = 0;
    while first + 1 < cuts.len() {
        let mut end = first + 1;
        while end + 1 < cuts.len() && cell(&cuts[end]) == cell(&cuts[first]) {
            end += 1;
        }
        let mut min = cuts[first].middle;
        let mut max = min;
        for cut in &cuts[first..=end] {
            // Includes the wet bank in shore.wgsl (0.9 m beside, 0.45 above).
            let pad = Vec3::new(cut.half + 1., 0.5, cut.half + 1.);
            min = min.min(cut.middle - pad);
            max = max.max(cut.middle + pad);
        }
        out.push(Section { first: first as u32, end: end as u32, min, max });
        first = end;
    }
    out
}

/// Merge visible neighbours into a single draw. Preserve the vertex offset
/// so flow time, foam, picking and wet banks all index the full path.
pub(super) fn draws(
    out: &mut Vec<(u32, u32, u32)>, number: u32, sections: &[Section], eye: Vec3, planes: &[Vec4; 5], depth: f32,
) {
    for section in sections {
        let min = section.min - Vec3::Y * depth;
        let centre = (min + section.max) * 0.5 - eye;
        let half = (section.max - min) * 0.5;
        if planes.iter().any(|p| p.truncate().dot(centre) + p.truncate().abs().dot(half) + p.w < 0.) {
            continue;
        }
        if let Some((owner, _, end)) = out.last_mut()
            && *owner == number && *end == section.first
        {
            *end = section.end;
        } else {
            out.push((number, section.first, section.end));
        }
    }
}

struct Held {
    cuts: Arc<[Stretch]>,
    first: u32,
    sections: Vec<Section>,
}

/// The buffer with the cuts of all rivers of a world.
pub struct Rivers {
    pub buffer: wgpu::Buffer,
    /// Those in it, and the number of the first cut of each.
    held: Vec<Held>,
    /// Another number whenever `buffer` is another one. 0 as long as there was no river, and views need no map of them.
    pub version: u64,
}

impl Rivers {
    pub fn new(gpu: &Gpu) -> Self {
        Self { buffer: storage_buffer(gpu, "no rivers", size_of::<GpuCut>() as u64), held: vec![], version: 0 }
    }

    /// Brings the buffer up to date. It has the rivers of the whole world, as all views of a frame read it.
    pub fn take(&mut self, gpu: &Gpu, waters: &[Water]) {
        let rivers = || waters.iter().filter_map(|water| Some((water.river.as_ref()?, water.position))).filter(|(river, _)| river.len() > 1);
        if rivers().count() == self.held.len() && rivers().zip(&self.held).all(|((new, _), old)| Arc::ptr_eq(new, &old.cuts)) {
            return;
        }
        self.held.clear();
        let mut cuts: Vec<GpuCut> = vec![];
        for (river, position) in rivers() {
            if cuts.len() + river.len() > MOST {
                break;
            }
            self.held.push(Held { cuts: river.clone(), first: cuts.len() as u32, sections: sections(river) });
            cuts.extend(cuts_of(river, position));
        }
        if cuts.is_empty() {
            return;
        }
        let bytes = bytemuck::cast_slice(&cuts);
        if self.version == 0 || (bytes.len() as u64) > self.buffer.size() {
            let room = (bytes.len() as u64).next_power_of_two().max(4096);
            self.buffer = storage_buffer(gpu, "cuts of rivers", room / size_of::<GpuCut>() as u64 * size_of::<GpuCut>() as u64 + size_of::<GpuCut>() as u64);
            self.version += 1;
        }
        gpu.queue.write_buffer(&self.buffer, 0, bytes);
    }

    /// The number of the first cut of a river. `None` for one that has no room.
    pub(super) fn first(&self, river: &Arc<[Stretch]>) -> Option<(u32, &[Section])> {
        self.held.iter().find(|held| Arc::ptr_eq(&held.cuts, river)).map(|held| (held.first, held.sections.as_slice()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cut every metre along x, which goes down by `slope` of its number.
    fn river(cuts: usize, own: [f32; 2], slope: impl Fn(usize) -> f32) -> Vec<Stretch> {
        let mut level = 0.0;
        let cut = |number: usize| {
            level += slope(number);
            let own = if number == 0 { own[0] } else if number + 1 == cuts { own[1] } else { 1.0 };
            let middle = Vec3::new(number as f32, level, 0.0);
            Stretch { middle, half: 2.0, along: Vec2::X, speed: 1.0, slope: slope(number), gone: number as f32, own, fallen: 0.0, turbulence: 1.0 }
        };
        (0..cuts).map(cut).collect()
    }

    #[test]
    fn current_follows_bends_in_metres_and_leaves_a_wake_downstream() {
        let mut bed = river(21, [1.0; 2], |_| 0.0);
        for c in &mut bed {
            c.along = Vec2::from_angle((c.gone - 10.0).clamp(-2.0, 2.0) * 0.2);
        }
        let cuts: Vec<_> = cuts_of(&bed, Vec3::ZERO).collect();
        assert!(cuts[10].bend > 0.7 && cuts[10].wake.abs() < 0.001);
        assert!((cuts[14].wake - cuts[10].bend).abs() < 0.001 && cuts[14].bend.abs() < 0.001);
        let mut sparse: Vec<_> = bed.into_iter().step_by(2).collect();
        for c in &mut sparse {
            c.speed = -1.0;
        }
        let reverse: Vec<_> = cuts_of(&sparse, Vec3::ZERO).collect();
        assert!((reverse[5].bend - cuts[10].bend).abs() < 0.001);
        assert!((reverse[3].wake - cuts[10].bend).abs() < 0.001 && reverse[7].wake.abs() < 0.001);
    }

    #[test]
    fn river_sections_keep_the_absolute_cut_numbers() {
        let mut path = river(513, [1., 1.], |_| 0.);
        for cut in &mut path {
            cut.middle.x -= 256.;
        }
        let parts = sections(&path);
        assert_eq!(parts.len(), 4);
        let mut visible = vec![];
        let mut planes = [Vec4::ZERO; 5];
        draws(&mut visible, 5, &parts, Vec3::ZERO, &planes, 1.);
        assert_eq!(visible, [(5, 0, 512)]);
        visible.clear();
        planes[0] = Vec4::new(1., 0., 0., -4.);
        draws(&mut visible, 5, &parts, Vec3::ZERO, &planes, 1.);
        assert_eq!(visible, [(5, 256, 512)]);
    }

    #[test]
    fn foam_begins_where_it_is_steep_and_goes_out_after_it() {
        let mut river = river(30, [1.0; 2], |number| if (10..12).contains(&number) { -0.6 } else { -0.01 });
        // It has hardly fallen yet at the first of the steep cuts.
        for (number, fallen) in [(10, 0.05), (11, 0.9)] {
            river[number].fallen = fallen;
        }
        let white: Vec<_> = cuts_of(&river, Vec3::ZERO).map(|cut| cut.white).collect();
        assert!(white[..10].iter().all(|white| *white < 0.01), "{white:?}");
        assert!((0.1..0.4).contains(&white[10]) && white[11] > 0.95 && white[13] > 0.2 && white[13] < 0.6 && white[25] < 0.01, "{white:?}");
        assert!(white[11..].windows(2).all(|pair| pair[1] <= pair[0]), "{white:?}");
    }

    #[test]
    fn wild_water_breaks_sooner_and_a_smooth_sheet_never() {
        let white = |turbulence: f32| {
            let mut river = river(30, [1.0; 2], |number| if (10..14).contains(&number) { -0.18 } else { -0.03 });
            river.iter_mut().for_each(|cut| (cut.turbulence, cut.fallen) = (turbulence, 0.3));
            cuts_of(&river, Vec3::ZERO).map(|cut| cut.white).collect::<Vec<_>>()
        };
        let [smooth, usual, wild] = [0.0, 1.0, 3.0].map(white);
        assert!(smooth.iter().all(|white| *white == 0.0), "{smooth:?}");
        assert!(usual[5] < 0.01 && (0.05..0.4).contains(&usual[11]) && wild[11] > 0.9 && wild[5] > 0.0, "{usual:?} {wild:?}");
        assert!(usual.iter().zip(&wild).all(|(usual, wild)| wild >= usual));
    }

    /// The strands of a fall came back every 3.2 seconds, and in a film of five one saw it go round.
    #[test]
    fn a_fall_never_looks_the_same_again_before_the_clock_begins_anew() {
        let shader = include_str!("flow.wgsl");
        let turns = ["CURTAINS", "STRANDS", "THREADS"].map(|name| {
            let (_, rest) = shader.split_once(&format!("const {name} = ")).expect(name);
            let (round, turns) = rest.split(';').next().and_then(|time| time.split_once(" / ")).expect("a share of the clock");
            assert_eq!(round.parse(), Ok(ROUND), "{name}");
            turns.parse::<f64>().expect("a number")
        });
        assert!(turns.iter().all(|turns| turns.fract() == 0.0), "{turns:?}");
        // No whole number of seconds or tenths is a whole number of turns for all of them.
        let alike = (1..(ROUND * 10.0) as u32).find(|tenth| {
            let off = |turns: &f64| (turns * f64::from(*tenth) / 10.0 / ROUND + 0.5).rem_euclid(1.0) - 0.5;
            turns.iter().all(|turns| off(turns).abs() < 0.04)
        });
        assert_eq!(alike, None, "{turns:?}");
    }

    /// The pattern of a fall hangs on the second at which its water has come by, so it has to go along as fast as that.
    #[test]
    fn a_second_later_the_water_is_as_far_on_as_its_speed() {
        for back in [1.0, -1.0] {
            let mut river = river(20, [1.0; 2], |_| -1.0);
            river.iter_mut().for_each(|cut| cut.speed = (1.0 + 0.3 * cut.gone) * back);
            let cuts: Vec<_> = cuts_of(&river, Vec3::ZERO).collect();
            for pair in cuts.windows(2) {
                let speed = (pair[1].gone - pair[0].gone) / (pair[1].since - pair[0].since);
                assert!((speed - (pair[0].speed + pair[1].speed) * 0.5).abs() < 1.0e-3 && speed * back > 1.4, "{speed}");
            }
        }
    }

    #[test]
    fn it_ends_slowly_where_no_lake_is() {
        for own in [[1.0, 0.0], [0.0, 1.0]] {
            let cuts: Vec<_> = cuts_of(&river(10, own, |_| 0.0), Vec3::new(3.0, 0.0, 0.0)).collect();
            assert_eq!([cuts[0].shown, cuts[9].shown], own.map(|own| 1.0 - own));
            assert!(cuts[1..9].iter().all(|cut| cut.shown == 1.0) && cuts[0].middle == [-3.0, 0.0, 0.0]);
        }
    }

    #[test]
    fn one_layer_of_ripples_is_there_when_the_other_begins_anew() {
        let mut before = turns(0.0);
        for frame in 1..2000 {
            let now = turns(f64::from(frame) / 60.0 + 1.0e5);
            let share = |at: f32| 1.0 - (2.0 * at.fract() - 1.0).abs();
            // A layer gets another number only while nobody sees it.
            assert!(frame == 1 || now[1] == before[1] || share(now[0]) < 0.03, "{now:?} after {before:?}");
            assert!(frame == 1 || now[2] == before[2] || share(now[0] + 0.5) < 0.03, "{now:?} after {before:?}");
            before = now;
        }
    }

    #[test]
    fn an_eye_knows_how_far_it_is_under_a_river() {
        let river = river(20, [1.0; 2], |_| -0.1);
        // The first cut is 0.1 m down already.
        assert!((over(&river, Vec3::new(9.5, -1.55, 1.0)).unwrap() - 0.5).abs() < 1.0e-4);
        assert_eq!(over(&river, Vec3::new(9.5, -1.55, 2.1)), None, "beside it");
        assert_eq!(over(&river, Vec3::new(-0.1, 0.0, 0.0)), None, "before it");
        assert!((away(&river, Vec3::new(5.0, -0.6, 12.0)) - 10.0).abs() < 1.0e-3);
    }
}
