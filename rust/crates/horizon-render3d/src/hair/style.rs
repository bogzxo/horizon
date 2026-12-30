//! How somebody has changed the hair of a [`Groom`]: where its guides are now, and what else was set for each of them.
//!
//! The strands and the guides of the file stay as they are. Each guide point has a turn and a shift from where it was to where it is,
//! and a strand point goes along with the points of its three guides beside it, see follow.wgsl. So many small changes don't add up to
//! an error, the shape that a strand has around its guides stays, and without changes it is exactly the one of the file.

use std::sync::Arc;

use glam::{Quat, Vec3};

use super::Groom;

/// How far strands stand around their guides, in meters. The box around changed hair has so much room.
const AROUND: f32 = 0.04;
/// From the root on, the share of a strand on which its root is brought back to the skin, as in follow.wgsl.
#[cfg(not(target_arch = "wasm32"))]
const ROOTED: f32 = 0.4;
/// How long a guide may be, as a share of itself in the file.
pub const LONGEST: f32 = 4.0;
/// The number in [`GuideMark::density`] for as many strands as in the file.
pub const DENSE: u8 = 128;
pub const MOST_PARTINGS: usize = 8;
/// Points of all partings together.
pub const MOST_PARTING_POINTS: usize = 256;
pub const MOST_RINGS: usize = 8;

/// What is set for one guide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GuideMark {
    /// The share of its length that there is, from 0 to [`LONGEST`]. What is more than 1 goes on straight from the tip.
    pub length: f32,
    /// How much shorter its cut strands may be than the guide, in 1/255 of 12 mm.
    pub uneven_ends: u8,
    /// How many of its strands there are: [`DENSE`] for all in the file, 0 for none. More than that makes them wider.
    pub density: u8,
    /// How much these are more than what the figure says, in 1/255.
    pub clump: u8,
    pub wave: u8,
    pub frizz: u8,
    /// The side of a parting that it falls to: -1, 1, or 0 far from any.
    pub side: i8,
    /// A second direction at the root, away from the parting. Octahedral, as the normals of strands.
    pub away: [u8; 2],
    /// How far the root is turned from its own direction to `away`, in 1/255.
    pub away_share: u8,
    /// The number of the ring that holds it plus 1, or 0 for none.
    pub ring: u8,
    /// Where along the guide the ring is, in 1/255 of the guide.
    pub ring_at: u8,
}

impl Default for GuideMark {
    fn default() -> Self {
        Self { length: 1.0, uneven_ends: 0, density: DENSE, clump: 0, wave: 0, frizz: 0, side: 0, away: [128, 255], away_share: 0, ring: 0, ring_at: 0 }
    }
}

/// A line on the scalp from which hair falls to both sides.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Parting {
    pub points: Vec<Vec3>,
    /// Meters from the line to where hair isn't turned any more.
    pub reach: f32,
}

/// A hair tie. The guides whose [`GuideMark::ring`] names it go through it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HairRing {
    pub middle: Vec3,
    /// The direction in which hair goes through it.
    pub axis: Vec3,
    pub radius: f32,
}

/// Which way the hair faces at each point of its strands, and how much light arrives there, after a change. It is calculated once after a
/// change, see `Shading`, and kept in the file, so a game has nothing to calculate.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HairShade {
    /// Octahedral, as the normals of a groom.
    pub normals: Vec<[u8; 2]>,
    pub openness: Vec<u8>,
}

/// Changes to a groom. It has as many guides, with as many points, as the groom.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HairStyle {
    /// Where each point of each guide is on the figure at rest, in meters.
    pub places: Vec<Vec3>,
    /// For each guide.
    pub marks: Vec<GuideMark>,
    pub partings: Vec<Parting>,
    pub rings: Vec<HairRing>,
    /// Without it, normals turn along with the guides, and the light that arrives is that in the file.
    pub shade: Option<Arc<HairShade>>,
}

/// What a view has to know of a style before it draws.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Extent {
    /// The box in which the places of its strands are stored.
    pub low: Vec3,
    pub high: Vec3,
    /// The longest guide, as a share of its length in the file, and 1 at least.
    pub longest: f32,
    /// Whether a guide has waves or frizz of its own. They need more points.
    pub is_curled: bool,
}

impl Extent {
    pub(crate) fn of(groom: &Groom, style: Option<&HairStyle>) -> Self {
        let mut extent = Self { low: groom.low, high: groom.high, longest: 1.0, is_curled: false };
        let Some(style) = style else { return extent };
        for (at, place) in style.places.iter().enumerate() {
            if *place != groom.guide_place(at) {
                extent.low = extent.low.min(*place - AROUND);
                extent.high = extent.high.max(*place + AROUND);
            }
        }
        for mark in &style.marks {
            extent.longest = extent.longest.max(mark.length);
            extent.is_curled |= mark.wave > 0 || mark.frizz > 0;
        }
        extent
    }
}

/// How a point of a guide got to where it is: `now = rotation * (then - guide then) + guide then + shift` for what is around it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Turn {
    pub rotation: Quat,
    pub shift: Vec3,
}

impl Turn {
    const NONE: Self = Self { rotation: Quat::IDENTITY, shift: Vec3::ZERO };
}

/// The direction of a guide at each of its points.
fn ways(points: &[Vec3]) -> impl Iterator<Item = Vec3> + '_ {
    (0..points.len()).map(|at| (points[(at + 1).min(points.len() - 1)] - points[at.saturating_sub(1)]).normalize_or_zero())
}

impl HairStyle {
    /// The hair of the groom as it is in the file.
    pub fn new(groom: &Groom) -> Self {
        let guides = groom.guides() as usize;
        Self { places: (0..groom.guide_places.len()).map(|at| groom.guide_place(at)).collect(), marks: vec![GuideMark::default(); guides], ..Self::default() }
    }

    /// Whether it was made for this groom.
    pub fn fits(&self, groom: &Groom) -> bool {
        let points = groom.places.len();
        let is_shade = |shade: &Arc<HairShade>| shade.normals.len() == points && shade.openness.len() == points;
        self.places.len() == groom.guide_places.len() && self.marks.len() == groom.guides() as usize && self.shade.as_ref().is_none_or(is_shade)
    }

    /// The turn of each guide point. Each one turns on from the point before it by as little as there is, so that hair around a guide
    /// doesn't twist.
    pub(crate) fn turns(&self, groom: &Groom) -> Vec<Turn> {
        let long = groom.points as usize;
        let mut turns = Vec::with_capacity(self.places.len());
        let mut then = vec![Vec3::ZERO; long];
        for (guide, now) in self.places.chunks_exact(long).enumerate() {
            then.iter_mut().enumerate().for_each(|(at, place)| *place = groom.guide_place(guide * long + at));
            if then == now {
                turns.extend(std::iter::repeat_n(Turn::NONE, long));
                continue;
            }
            let mut rotation = Quat::IDENTITY;
            for ((from, to), (then, now)) in ways(&then).zip(ways(now)).zip(then.iter().zip(now)) {
                let from = rotation * from;
                // Points that lie on each other have no direction.
                if from != Vec3::ZERO && to != Vec3::ZERO {
                    rotation = (Quat::from_rotation_arc(from.normalize(), to) * rotation).normalize();
                }
                turns.push(Turn { rotation, shift: *now - *then });
            }
        }
        turns
    }
}

/// How much of a strand its guides leave, as a share of its length in the file, and how many strands there are for each one in the file. The
/// same as in follow.wgsl.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn left(groom: &Groom, strand: usize, style: &HairStyle) -> (f32, f32) {
    let own = &groom.follows[strand];
    let ([second, third], from, to) = (own.shares.map(|share| f32::from(share) / 255.0), f32::from(own.from) / 255.0, f32::from(own.to) / 255.0);
    let marks = own.guides.map(|guide| style.marks[usize::from(guide)]);
    let mean = |value: &dyn Fn(&GuideMark) -> f32| value(&marks[0]) * (1.0 - second - third) + value(&marks[1]) * second + value(&marks[2]) * third;
    let (long, density) = (mean(&|mark| mark.length), mean(&|mark| f32::from(mark.density)) / f32::from(DENSE));
    let reach = (to - from).max(1.0 / 255.0);
    let mut left = if long > 1.0 { 1.0 + (long - 1.0) / reach.max(0.1) } else { ((long - from) / reach).clamp(0.0, 1.0) };
    let uneven = mean(&|mark| f32::from(mark.uneven_ends)) / 255.0;
    if uneven > 0.0 && left > 0.0 && left < 1.0 {
        let seed = (strand as u32 + 19_881).wrapping_mul(0x9e3779b9);
        let hash = (seed ^ (seed >> 15)).wrapping_mul(0xc2b2ae35);
        let fraction = ((hash ^ (hash >> 13)) & 0xffff) as f32 / 65536.0;
        left = (left - 0.012 * uneven * fraction / groom.length(strand).max(0.001)).max(0.0);
    }
    (left, if left <= 0.0 { 0.0 } else { density })
}

/// Where each point of each strand is in a style, on the figure at rest. The same as follow.wgsl calculates on the graphics card.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn follow(groom: &Groom, style: &HairStyle) -> Vec<Vec3> {
    let long = groom.points as usize;
    let turns = style.turns(groom);
    let mut places = vec![Vec3::ZERO; groom.places.len()];
    super::field::each_part(&mut places, long, |strand, places| {
        let own = &groom.follows[strand];
        let ([second, third], from, to) = (own.shares.map(|share| f32::from(share) / 255.0), f32::from(own.from) / 255.0, f32::from(own.to) / 255.0);
        let shares = [1.0 - second - third, second, third];
        let gone = |share: f32, place: Vec3| {
            let along = (from + (to - from) * share) * (long - 1) as f32;
            let first = (along as usize).min(long - 2);
            let part = (along - first as f32).min(1.0);
            let mut off = Vec3::ZERO;
            for (guide, share) in own.guides.into_iter().zip(shares) {
                for (at, weight) in [(first, share * (1.0 - part)), (first + 1, share * part)] {
                    let point = usize::from(guide) * long + at;
                    let turn = &turns[point];
                    // Nothing at all where nothing is changed, and no rounding either.
                    if weight > 0.0 && *turn != Turn::NONE {
                        let beside = place - groom.guide_place(point);
                        off += weight * (turn.rotation * beside - beside + turn.shift);
                    }
                }
            }
            off
        };
        let root = gone(0.0, groom.place(strand * long));
        for (at, to) in places.iter_mut().enumerate() {
            let (share, place) = (at as f32 / (long - 1) as f32, groom.place(strand * long + at));
            let part = (share / ROOTED).min(1.0);
            *to = place + gone(share, place) - root * (1.0 - part * part * (3.0 - 2.0 * part));
        }
    });
    places
}
