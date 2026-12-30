//! A `.groom` file: strands of hair on the head of a figure at rest, with the bones they follow.
//!
//! All numbers are little endian. The file begins with the eight bytes `GROOM`, 0, 0 and the version, then:
//!
//! | What | As |
//! |---|---|
//! | strands, points of a strand, guides, bones, pairs of bones | 5 `u32` |
//! | what was changed: moved guides, marked guides, partings, points of all partings, rings, points with a new normal | 6 `u32` |
//! | the lowest and the highest corner of the box around all points | 6 `f32` |
//! | the material slot of the hair cards that the strands replace | a length in one byte, then UTF-8 |
//! | the name of each bone | the same |
//! | two bones for each pair | 2 `u8` |
//! | the rest, packed with zlib | see below |
//!
//! The packed part holds, one after the other:
//!
//! | For each | What | As |
//! |---|---|---|
//! | point | its place in the box | 3 `u16` |
//! | point | the pair of bones in the lowest 4 bits, above it the share of the second bone in 1/4095 | `u16` |
//! | point | the direction out of the hair, octahedral | 2 `u8` |
//! | point | the share of the light from all around that arrives there | `u8` |
//! | point | the thickness, as a share | `u8` |
//! | strand | the guide it was grown around, and two more beside it | 3 `u16` |
//! | strand | the shares of these two in 1/255. The first has the rest | 2 `u8` |
//! | strand | where along its guide the strand begins and ends, in 1/255 | 2 `u8` |
//! | point of a guide | its place in the box | 3 `u16` |
//! | moved guide | its number, in rising order | `u16` |
//! | point of a moved guide | where it is now, in meters | 3 `f32` |
//! | marked guide | its number, in rising order | `u16` |
//! | marked guide | a [`GuideMark`] | an `f32` and 10 `u8`, followed by the uneven-ends byte in version 3 |
//! | parting | how far it reaches in meters, and how many points it has | an `f32` and a `u32` |
//! | point of a parting | where it is, in meters | 3 `f32` |
//! | ring | its middle, its axis and its radius | 7 `f32` |
//! | point with a new normal | how much its normal differs from the one above | 2 `u8` |
//! | point with a new normal | how much its share of the light differs | `u8` |
//!
//! Either all points have a new normal or none has.
//!
//! The last seven are the [`HairStyle`]. A file that nobody has changed has none of them.
//!
//! Everything about points of strands, and the places of guides in the box, is stored as the difference to the point before it on the
//! same strand, the low bytes of a table first and then the high ones. Points go from the root to the tip. Strands are in random order,
//! so the first `n` of them are an even selection, which is how fewer are drawn from a distance.

use std::io::{Read, Write};
use std::sync::Arc;

use glam::Vec3;

use super::style::{GuideMark, HairRing, HairShade, HairStyle, LONGEST, MOST_PARTING_POINTS, MOST_PARTINGS, MOST_RINGS, Parting};

const START: &[u8; 8] = b"GROOM\0\0\x02";
const UNEVEN_ENDS_VERSION: u8 = 3;
/// What a file may have at most. The numbers of a broken file must not ask for all the memory there is.
const MOST_STRANDS: u32 = 65_535;
const MOST_POINTS: u32 = 32;
const MOST_BONES: u32 = 32;
/// The pair of a point has 4 bits.
pub const MOST_PAIRS: usize = 16;

#[derive(Debug, thiserror::Error)]
pub enum GroomError {
    #[error("this is no .groom file")]
    NoGroom,
    #[error("this .groom file has version {0}, and only versions 2 and 3 can be read: take the file of the same name from a new 3D project, or make it again from its source")]
    Version(u8),
    #[error("the .groom file ends too early")]
    TooShort,
    #[error("the .groom file has {0}")]
    Wrong(String),
}

/// The parts of a head whose hair is set apart from the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum HairRegion {
    /// Hair that falls beside or over the face, and the short hairs above the forehead.
    Fringe,
    Crown,
    Sides,
    Nape,
    /// What hangs from the bones of a ponytail or a braid.
    Tail,
}

impl HairRegion {
    pub const ALL: [Self; 5] = [Self::Fringe, Self::Crown, Self::Sides, Self::Nape, Self::Tail];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Fringe => "Fringe",
            Self::Crown => "Crown",
            Self::Sides => "Sides",
            Self::Nape => "Nape",
            Self::Tail => "Tail",
        }
    }
}

/// Hairs shorter than so many meters don't fall anywhere.
const SHORT: f32 = 0.03;
/// Hair whose tip is as near to where the ponytail begins, in meters, is tied into it.
const TIED: f32 = 0.05;

/// The guides that a strand follows when they are moved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Follows {
    /// The first is the one it was grown around.
    pub guides: [u16; 3],
    /// The shares of the second and the third in 1/255. The first has the rest.
    pub shares: [u8; 2],
    /// Where along its guides the strand begins and ends, in 1/255 of their length.
    pub from: u8,
    pub to: u8,
}

/// Strands of hair. See the head of this module for what each number means.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Groom {
    /// Points of each strand and of each guide.
    pub points: u32,
    pub low: Vec3,
    pub high: Vec3,
    /// The material slot of the cards that the strands replace.
    pub slot: String,
    pub bones: Vec<String>,
    /// Places in `bones`.
    pub pairs: Vec<[u8; 2]>,
    pub places: Vec<[u16; 3]>,
    pub weights: Vec<u16>,
    pub normals: Vec<[u8; 2]>,
    pub openness: Vec<u8>,
    pub widths: Vec<u8>,
    /// For each strand.
    pub follows: Vec<Follows>,
    pub guide_places: Vec<[u16; 3]>,
    /// What somebody has changed, if anything.
    pub style: Option<Arc<HairStyle>>,
}

impl Groom {
    pub fn strands(&self) -> u32 {
        self.follows.len() as u32
    }

    pub fn guides(&self) -> u32 {
        (self.guide_places.len() / self.points.max(1) as usize) as u32
    }

    fn in_box(&self, place: [u16; 3]) -> Vec3 {
        self.low + (self.high - self.low) * (Vec3::from(place.map(f32::from)) / 65535.0)
    }

    /// Where a point of a strand is on the figure at rest, in meters.
    pub fn place(&self, point: usize) -> Vec3 {
        self.in_box(self.places[point])
    }

    /// The same for a point of a guide, without what is changed in `style`.
    pub fn guide_place(&self, point: usize) -> Vec3 {
        self.in_box(self.guide_places[point])
    }

    /// The bones of a point, as places in `bones`, and the share of the second.
    pub fn bones_of(&self, point: usize) -> ([u8; 2], f32) {
        let weight = self.weights[point];
        (self.pairs[usize::from(weight & 15)], f32::from(weight >> 4) / 4095.0)
    }

    /// Meters from the root to the tip of a strand.
    pub fn length(&self, strand: usize) -> f32 {
        let long = self.points as usize;
        (strand * long + 1..(strand + 1) * long).map(|point| self.place(point).distance(self.place(point - 1))).sum()
    }

    /// Where each strand grows, and whether it ends where a ponytail begins. It goes by the place of the root among all roots, the
    /// bones, and where the tip hangs. A figure looks along -Z.
    pub fn regions(&self) -> Vec<(HairRegion, bool)> {
        let long = self.points as usize;
        let ends: Vec<_> = (0..self.follows.len()).map(|strand| (self.place(strand * long), self.place((strand + 1) * long - 1))).collect();
        let low = ends.iter().fold(Vec3::INFINITY, |low, (root, _)| low.min(*root));
        let high = ends.iter().fold(Vec3::NEG_INFINITY, |high, (root, _)| high.max(*root));
        let size = (high - low).max(Vec3::splat(1.0e-6));
        let is_tail = |strand: usize| {
            let (pair, share) = self.bones_of((strand + 1) * long - 1);
            pair[usize::from(share > 0.5)] != self.pairs[0][0]
        };
        let tails: Vec<_> = (0..ends.len()).filter(|strand| is_tail(*strand)).map(|strand| ends[strand].0).collect();
        let knot = (!tails.is_empty()).then(|| tails.iter().sum::<Vec3>() / tails.len() as f32);
        let region = |strand: usize| {
            if is_tail(strand) {
                return (HairRegion::Tail, false);
            }
            let (root, tip) = ends[strand];
            // The border between two regions isn't a line.
            let blur = ((strand as u32).wrapping_mul(0x9e37_79b9) >> 16) as f32 / 65_536.0 * 0.08 - 0.04;
            let at = (root - low) / size + Vec3::splat(blur);
            let is_short = tip.distance(root) < SHORT;
            let in_front = |p: Vec3| (p.z - low.z) / size.z < 0.5;
            let falls = tip.y < root.y - SHORT && (strand * long..(strand + 1) * long).all(|point| in_front(self.place(point)));
            let region = if at.z < 0.35 && if is_short { at.y > 0.6 } else { falls } {
                HairRegion::Fringe
            } else if at.y < 0.4 && at.z > 0.45 {
                HairRegion::Nape
            } else if (at.x - 0.5).abs() > 0.3 && at.y < 0.8 {
                HairRegion::Sides
            } else {
                HairRegion::Crown
            };
            (region, region != HairRegion::Fringe && knot.is_some_and(|knot| knot.distance(tip) < TIED))
        };
        (0..ends.len()).map(region).collect()
    }

    /// Gives each guide the region that contributes most strongly to the strands around it.
    pub fn guide_regions(&self, strands: &[HairRegion]) -> Vec<HairRegion> {
        let mut votes = vec![[0u32; 5]; self.guides() as usize];
        for (strand, &region) in self.follows.iter().zip(strands) {
            let [second, third] = strand.shares.map(u32::from);
            let shares = [255u32.saturating_sub(second + third), second, third];
            for (guide, share) in strand.guides.into_iter().zip(shares) {
                votes[usize::from(guide)][region as usize] += share;
            }
        }
        votes.into_iter().map(|votes| {
            HairRegion::ALL.into_iter().rev().filter(|region| votes[*region as usize] > 0).max_by_key(|region| votes[*region as usize]).unwrap_or(HairRegion::Crown)
        }).collect()
    }

    /// As the shader reads them: three words for each point, then four for each strand and two for each point of a guide. The last two
    /// of a strand are what its guides say, see `Combed` in hair.wgsl.
    pub(crate) fn words(&self) -> Vec<u32> {
        let two = |low: u16, high: u16| u32::from(low) | u32::from(high) << 16;
        let points = self.places.iter().zip(&self.weights).zip(&self.normals).zip(self.openness.iter().zip(&self.widths));
        let points = points.flat_map(|((([x, y, z], weight), [u, v]), (open, width))| [two(*x, *y), two(*z, *weight), u32::from_le_bytes([*u, *v, *open, *width])]);
        let strands = self.regions().into_iter().zip(&self.follows).enumerate().flat_map(|(strand, ((region, is_tied), follows))| {
            // Half floats of 1: all of its length and as many strands as in the file.
            [two(follows.guides[0], region as u16 | u16::from(is_tied) << 3), self.length(strand).to_bits(), two(0x3c00, 0x3c00), 0]
        });
        let guides = self.guide_places.iter().flat_map(|[x, y, z]| [two(*x, *y), u32::from(*z)]);
        points.chain(strands).chain(guides).collect()
    }

    pub fn read(bytes: &[u8]) -> Result<Self, GroomError> {
        let (start, bytes) = bytes.split_first_chunk::<8>().ok_or(GroomError::NoGroom)?;
        if start[..7] != START[..7] {
            return Err(GroomError::NoGroom);
        }
        let has_uneven_ends = start[7] == UNEVEN_ENDS_VERSION;
        if start[7] != START[7] && !has_uneven_ends {
            return Err(GroomError::Version(start[7]));
        }
        let mut head = Head(bytes);
        let [strands, points, guides, bones, pairs, moved, marked, partings, parting_points, rings, shaded] = head.words()?;
        for (name, count, from, to) in [
            ("strands", strands, 1, MOST_STRANDS),
            ("points on a strand", points, 2, MOST_POINTS),
            ("guides", guides, 1, MOST_STRANDS),
            ("bones", bones, 1, MOST_BONES),
            ("pairs of bones", pairs, 1, MOST_PAIRS as u32),
            ("moved guides", moved, 0, guides),
            ("marked guides", marked, 0, guides),
            ("partings", partings, 0, MOST_PARTINGS as u32),
            ("points of partings", parting_points, 0, MOST_PARTING_POINTS as u32),
            ("rings", rings, 0, MOST_RINGS as u32),
            ("points with a new normal", shaded, if shaded == 0 { 0 } else { strands.saturating_mul(points) }, strands.saturating_mul(points)),
        ] {
            if !(from..=to).contains(&count) {
                return Err(GroomError::Wrong(format!("{count} {name}, and {from} to {to} are possible")));
            }
        }
        let corners: [f32; 6] = head.words()?.map(f32::from_bits);
        let (low, high) = (Vec3::from_slice(&corners[..3]), Vec3::from_slice(&corners[3..]));
        if !low.is_finite() || !high.is_finite() || low.cmpgt(high).any() {
            return Err(GroomError::Wrong("no box around its points".into()));
        }
        let slot = head.text()?;
        let bones = (0..bones).map(|_| head.text()).collect::<Result<Vec<_>, _>>()?;
        let pairs: Vec<[u8; 2]> = head.take(pairs as usize * 2)?.as_chunks().0.to_vec();
        if pairs.iter().flatten().any(|bone| usize::from(*bone) >= bones.len()) {
            return Err(GroomError::Wrong("a pair with a bone that isn't there".into()));
        }

        let (n, m) = ((strands * points) as usize, (guides * points) as usize);
        let [moved, marked, partings, parting_points, rings] = [moved, marked, partings, parting_points, rings].map(|count| count as usize);
        let mark_size = MARK + usize::from(has_uneven_ends);
        let changed = moved * (2 + points as usize * 12) + marked * (2 + mark_size) + partings * 8 + parting_points * 12 + rings * 28 + shaded as usize * 3;
        let size = n * 12 + strands as usize * 10 + m * 6 + changed;
        let mut body = Vec::with_capacity(size);
        // One byte more than there may be, to see whether there are too many.
        let unpacked = flate2::read::ZlibDecoder::new(head.0).take(size as u64 + 1).read_to_end(&mut body);
        if unpacked.is_err() || body.len() < size {
            return Err(GroomError::TooShort);
        }
        if body.len() > size {
            return Err(GroomError::Wrong("more points than it says".into()));
        }
        let mut body = Head(&body);
        let long = points as usize;
        let shorts = |bytes: &[u8], wide: usize| {
            let (low, high) = bytes.split_at(bytes.len() / 2);
            let mut all: Vec<u16> = low.iter().zip(high).map(|(low, high)| u16::from_le_bytes([*low, *high])).collect();
            summed(&mut all, long, wide, u16::wrapping_add);
            all
        };
        let small = |bytes: &[u8], wide: usize| {
            let mut all = bytes.to_vec();
            summed(&mut all, long, wide, u8::wrapping_add);
            all
        };
        let places = shorts(body.take(n * 6)?, 3).as_chunks().0.to_vec();
        let weights = shorts(body.take(n * 2)?, 1);
        let normals = small(body.take(n * 2)?, 2).as_chunks().0.to_vec();
        let openness = small(body.take(n)?, 1);
        let widths = small(body.take(n)?, 1);
        let of_strands = numbers(body.take(strands as usize * 6)?);
        let shares = body.take(strands as usize * 2)?.as_chunks::<2>().0;
        let ends = body.take(strands as usize * 2)?.as_chunks::<2>().0;
        let guide_places = shorts(body.take(m * 6)?, 3).as_chunks().0.to_vec();
        if weights.iter().any(|weight| usize::from(weight & 15) >= pairs.len()) {
            return Err(GroomError::Wrong("a point with bones that aren't there".into()));
        }
        if of_strands.iter().any(|guide| u32::from(*guide) >= guides) {
            return Err(GroomError::Wrong("a strand with a guide that isn't there".into()));
        }
        if shares.iter().any(|[a, b]| a.checked_add(*b).is_none()) || ends.iter().any(|[from, to]| from > to) {
            return Err(GroomError::Wrong("a strand that follows its guides by more than all, or backward".into()));
        }
        let follows = of_strands.as_chunks().0.iter().zip(shares).zip(ends).map(|((guides, shares), [from, to])| Follows { guides: *guides, shares: *shares, from: *from, to: *to });
        let follows = follows.collect();
        let mut groom = Self { points, low, high, slot, bones, pairs, places, weights, normals, openness, widths, follows, guide_places, style: None };
        if moved + marked + partings + rings + shaded as usize > 0 {
            groom.style = Some(Arc::new(groom.read_style(&mut body, [moved, marked, partings, rings], shaded > 0, has_uneven_ends)?));
        }
        Ok(groom)
    }

    fn read_style(
        &self, body: &mut Head<'_>, [moved, marked, partings, rings]: [usize; 4], is_shaded: bool, has_uneven_ends: bool,
    ) -> Result<HairStyle, GroomError> {
        let long = self.points as usize;
        let wrong = |what: &str| Err(GroomError::Wrong(what.into()));
        let mut style = HairStyle::new(self);
        let is_list = |list: &[u16]| list.is_sorted_by(|a, b| a < b) && list.last().is_none_or(|last| u32::from(*last) < self.guides());
        let list = numbers(body.take(moved * 2)?);
        if !is_list(&list) {
            return wrong("a moved guide that isn't there, or one twice");
        }
        for guide in list {
            for at in 0..long {
                style.places[usize::from(guide) * long + at] = body.place()?;
            }
        }
        let list = numbers(body.take(marked * 2)?);
        if !is_list(&list) {
            return wrong("a marked guide that isn't there, or one twice");
        }
        for guide in list {
            let [length] = body.words()?.map(f32::from_bits);
            let [density, clump, wave, frizz, side, u, v, away_share, ring, ring_at] = *body.take(MARK - 4)?.first_chunk().ok_or(GroomError::TooShort)?;
            let uneven_ends = if has_uneven_ends { body.take(1)?[0] } else { 0 };
            let side = side as i8;
            if !(0.0..=LONGEST).contains(&length) || !(-1..=1).contains(&side) || usize::from(ring) > rings {
                return wrong("a guide with a length, a side or a ring that is none");
            }
            style.marks[usize::from(guide)] = GuideMark { length, uneven_ends, density, clump, wave, frizz, side, away: [u, v], away_share, ring, ring_at };
        }
        let heads = (0..partings).map(|_| body.words()).collect::<Result<Vec<[u32; 2]>, _>>()?;
        for [reach, points] in heads {
            let reach = f32::from_bits(reach);
            // More of them than there are end too early.
            if points > MOST_PARTING_POINTS as u32 || !reach.is_finite() || reach < 0.0 {
                return wrong("a parting that is none");
            }
            let points = (0..points).map(|_| body.place()).collect::<Result<_, _>>()?;
            style.partings.push(Parting { points, reach });
        }
        for _ in 0..rings {
            let (middle, axis) = (body.place()?, body.place()?);
            let [radius] = body.words()?.map(f32::from_bits);
            if !radius.is_finite() || radius < 0.0 {
                return wrong("a ring without a size");
            }
            style.rings.push(HairRing { middle, axis, radius });
        }
        // What is left has the length that the head of the file says, except for points of partings.
        let shaded = if is_shaded { self.places.len() * 3 } else { 0 };
        if body.0.len() != shaded {
            return wrong("points of a parting that belong to none");
        }
        if is_shaded {
            let (normals, openness) = body.0.split_at(self.places.len() * 2);
            let normals = normals.as_chunks::<2>().0.iter().zip(&self.normals).map(|([u, v], [x, y])| [u.wrapping_add(*x), v.wrapping_add(*y)]).collect();
            let openness = openness.iter().zip(&self.openness).map(|(more, open)| more.wrapping_add(*open)).collect();
            style.shade = Some(Arc::new(HairShade { normals, openness }));
        }
        Ok(style)
    }

    /// What `style` is written as, and how much of it there is: moved guides, marked guides, partings, points of all partings, rings,
    /// points with a new normal.
    fn written_style(&self, has_uneven_ends: bool) -> (Vec<u8>, [usize; 6]) {
        let Some(style) = &self.style else { return (vec![], [0; 6]) };
        let long = self.points as usize;
        let place = |out: &mut Vec<u8>, place: Vec3| place.to_array().iter().for_each(|value| out.extend(value.to_le_bytes()));
        let is_moved = |guide: &usize| (guide * long..(guide + 1) * long).any(|at| style.places[at] != self.guide_place(at));
        let moved: Vec<_> = (0..style.marks.len()).filter(is_moved).collect();
        let marked: Vec<_> = (0..style.marks.len()).filter(|guide| style.marks[*guide] != GuideMark::default()).collect();
        let mut out = vec![];
        moved.iter().for_each(|guide| out.extend((*guide as u16).to_le_bytes()));
        moved.iter().flat_map(|guide| &style.places[guide * long..(guide + 1) * long]).for_each(|at| place(&mut out, *at));
        marked.iter().for_each(|guide| out.extend((*guide as u16).to_le_bytes()));
        for guide in &marked {
            let GuideMark { length, uneven_ends, density, clump, wave, frizz, side, away: [u, v], away_share, ring, ring_at } = style.marks[*guide];
            out.extend(length.to_le_bytes());
            out.extend([density, clump, wave, frizz, side as u8, u, v, away_share, ring, ring_at]);
            if has_uneven_ends {
                out.push(uneven_ends);
            }
        }
        for parting in &style.partings {
            out.extend(parting.reach.to_le_bytes());
            out.extend((parting.points.len() as u32).to_le_bytes());
        }
        style.partings.iter().flat_map(|parting| &parting.points).for_each(|at| place(&mut out, *at));
        for HairRing { middle, axis, radius } in &style.rings {
            place(&mut out, *middle);
            place(&mut out, *axis);
            out.extend(radius.to_le_bytes());
        }
        // Where the hair around a point is as it was, that is 0, and such points take next to no room.
        let shade = style.shade.as_ref().filter(|shade| shade.openness != self.openness || shade.normals != self.normals);
        if let Some(HairShade { normals, openness }) = shade.map(Arc::as_ref) {
            out.extend(normals.as_flattened().iter().zip(self.normals.as_flattened()).map(|(now, then)| now.wrapping_sub(*then)));
            out.extend(openness.iter().zip(&self.openness).map(|(now, then)| now.wrapping_sub(*then)));
        }
        let points = style.partings.iter().map(|parting| parting.points.len()).sum();
        (out, [moved.len(), marked.len(), style.partings.len(), points, style.rings.len(), shade.map_or(0, |shade| shade.openness.len())])
    }

    pub fn write(&self) -> Vec<u8> {
        let long = self.points as usize;
        let shorts = |all: &[u16], wide: usize| {
            let all = differences(all, long, wide, u16::wrapping_sub);
            let low = all.iter().map(|value| *value as u8);
            low.chain(all.iter().map(|value| (value >> 8) as u8)).collect::<Vec<u8>>()
        };
        let small = |all: &[u8], wide: usize| differences(all, long, wide, u8::wrapping_sub);
        let has_uneven_ends = self.style.as_ref().is_some_and(|style| style.marks.iter().any(|mark| mark.uneven_ends != 0));
        let (style, changed) = self.written_style(has_uneven_ends);
        let body = [
            shorts(self.places.as_flattened(), 3),
            shorts(&self.weights, 1),
            small(self.normals.as_flattened(), 2),
            small(&self.openness, 1),
            small(&self.widths, 1),
            self.follows.iter().flat_map(|follows| follows.guides).flat_map(u16::to_le_bytes).collect(),
            self.follows.iter().flat_map(|follows| follows.shares).collect(),
            self.follows.iter().flat_map(|follows| [follows.from, follows.to]).collect(),
            shorts(self.guide_places.as_flattened(), 3),
            style,
        ]
        .concat();
        let mut out = START.to_vec();
        if has_uneven_ends {
            out[7] = UNEVEN_ENDS_VERSION;
        }
        for count in [self.follows.len(), long, self.guides() as usize, self.bones.len(), self.pairs.len()].into_iter().chain(changed) {
            out.extend((count as u32).to_le_bytes());
        }
        for value in self.low.to_array().into_iter().chain(self.high.to_array()) {
            out.extend(value.to_le_bytes());
        }
        for text in std::iter::once(&self.slot).chain(&self.bones) {
            // A longer name is cut between two letters.
            let end = text.floor_char_boundary(255);
            out.push(end as u8);
            out.extend(&text.as_bytes()[..end]);
        }
        out.extend(self.pairs.as_flattened());
        let mut packed = flate2::write::ZlibEncoder::new(out, flate2::Compression::default());
        // Writing into memory can't fail.
        let _ = packed.write_all(&body);
        packed.finish().unwrap_or_default()
    }
}

/// Bytes of a [`GuideMark`] in a file.
const MARK: usize = 14;

fn numbers(bytes: &[u8]) -> Vec<u16> {
    bytes.as_chunks().0.iter().map(|two| u16::from_le_bytes(*two)).collect()
}

/// Values of which `wide` belong to one point and `long` points to one strand, from the differences between them.
fn summed<T: Copy>(all: &mut [T], long: usize, wide: usize, add: impl Fn(T, T) -> T) {
    for strand in all.chunks_mut(long * wide) {
        for at in wide..strand.len() {
            strand[at] = add(strand[at], strand[at - wide]);
        }
    }
}
fn differences<T: Copy>(all: &[T], long: usize, wide: usize, take: impl Fn(T, T) -> T) -> Vec<T> {
    let mut out = all.to_vec();
    for (strand, from) in out.chunks_mut(long * wide).zip(all.chunks(long * wide)) {
        for at in wide..strand.len() {
            strand[at] = take(from[at], from[at - wide]);
        }
    }
    out
}

/// What is left of the bytes.
struct Head<'a>(&'a [u8]);

impl<'a> Head<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], GroomError> {
        let (taken, rest) = self.0.split_at_checked(count).ok_or(GroomError::TooShort)?;
        self.0 = rest;
        Ok(taken)
    }
    fn words<const N: usize>(&mut self) -> Result<[u32; N], GroomError> {
        let bytes = self.take(N * 4)?;
        Ok(std::array::from_fn(|at| u32::from_le_bytes([0, 1, 2, 3].map(|byte| bytes[at * 4 + byte]))))
    }
    fn place(&mut self) -> Result<Vec3, GroomError> {
        let place = Vec3::from(self.words()?.map(f32::from_bits));
        // Further away than that is nobody's head, and the box around it would have no fine steps left.
        if place.is_finite() && place.abs().max_element() <= 100.0 { Ok(place) } else { Err(GroomError::Wrong("a point that is nowhere near".into())) }
    }
    fn text(&mut self) -> Result<String, GroomError> {
        let long = usize::from(self.take(1)?[0]);
        String::from_utf8(self.take(long)?.to_vec()).map_err(|_| GroomError::Wrong("a name that is no text".into()))
    }
}

/// How the hair of a region differs from the rest of the head, as shares of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HairPart {
    /// From 0 to 2.
    pub density: f32,
    /// From 0.1 to 1.5.
    pub length: f32,
}

impl Default for HairPart {
    fn default() -> Self {
        Self { density: 1.0, length: 1.0 }
    }
}

/// The hair of one figure in a [`RenderWorld3D`](crate::RenderWorld3D).
#[derive(Clone, Debug)]
pub struct Hair {
    /// The same `Arc` is uploaded once.
    pub groom: Arc<Groom>,
    /// How its guides are changed. A new `Arc` moves the strands anew, the same one costs nothing. One that wasn't made for the groom
    /// changes nothing.
    pub style: Option<Arc<HairStyle>>,
    /// The figure in `RenderWorld3D::instances`. Without a pose or while it isn't visible there are no strands.
    pub instance: u32,
    /// For each bone of the groom its number in the figure. One that the figure lacks is its first bone.
    pub bones: Vec<u32>,
    /// Linear colors that the hair has as a whole in even light, at the roots and at the tips.
    pub root: [f32; 3],
    pub tip: [f32; 3],
    /// How much darker the hair is where it grows out of the head, from 0 to 1.
    pub root_darkness: f32,
    /// How much the strands differ in how much pigment they have, from 0 to 1.
    pub variation: f32,
    /// Meters across a strand near its root.
    pub thickness: f32,
    /// Meters across a strand at its tip.
    pub tip_thickness: f32,
    /// The share of the strands in the file that there are. Above 1, up to 2, they are wider.
    pub density: f32,
    /// The share of their length, from 0.1 to 1.5. Hair that ends in a ponytail keeps its own.
    pub length: f32,
    /// How far strands come together toward the tip, from 0 to 1.
    pub clumping: f32,
    /// How far waves go to the side, from 0 to 1.
    pub wave: f32,
    /// Meters from one wave to the next.
    pub wave_length: f32,
    /// How far strands stand off by themselves, from 0 to 1.
    pub frizz: f32,
    /// In the order of [`HairRegion::ALL`].
    pub regions: [HairPart; 5],
    /// From 0 for dull hair to 1 for hair with sharp highlights.
    pub gloss: f32,
}
