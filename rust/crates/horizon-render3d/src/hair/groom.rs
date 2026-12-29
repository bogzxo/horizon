//! A `.groom` file: strands of hair on the head of a figure at rest, with the bones they follow.
//!
//! All numbers are little endian. The file begins with the eight bytes `GROOM`, 0, 0 and the version, then:
//!
//! | What | As |
//! |---|---|
//! | strands, points of a strand, guides, bones, pairs of bones | 5 `u32` |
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
//! | strand | the guide it was grown around | `u16` |
//! | point of a guide | its place in the box | 3 `u16` |
//!
//! Everything about points is stored as the difference to the point before it on the same strand, the low bytes of a table first and
//! then the high ones. Points go from the root to the tip. Strands are in random order, so the first `n` of them are an even
//! selection, which is how fewer are drawn from a distance.

use std::io::{Read, Write};
use std::sync::Arc;

use glam::Vec3;

const START: &[u8; 8] = b"GROOM\0\0\x01";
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
    #[error("this .groom file has version {0}, and only version 1 can be read")]
    Version(u8),
    #[error("the .groom file ends too early")]
    TooShort,
    #[error("the .groom file has {0}")]
    Wrong(String),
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
    /// For each strand its guide.
    pub guides: Vec<u16>,
    pub guide_places: Vec<[u16; 3]>,
}

impl Groom {
    pub fn strands(&self) -> u32 {
        self.guides.len() as u32
    }

    /// Where a point is on the figure at rest, in meters.
    pub fn place(&self, point: usize) -> Vec3 {
        let share = Vec3::from(self.places[point].map(f32::from)) / 65535.0;
        self.low + (self.high - self.low) * share
    }

    /// The bones of a point, as places in `bones`, and the share of the second.
    pub fn bones_of(&self, point: usize) -> ([u8; 2], f32) {
        let weight = self.weights[point];
        (self.pairs[usize::from(weight & 15)], f32::from(weight >> 4) / 4095.0)
    }

    /// As the shader reads them, three words for each point.
    pub(crate) fn words(&self) -> Vec<[u32; 3]> {
        let two = |low: u16, high: u16| u32::from(low) | u32::from(high) << 16;
        let points = self.places.iter().zip(&self.weights).zip(&self.normals).zip(self.openness.iter().zip(&self.widths));
        points.map(|((([x, y, z], weight), [u, v]), (open, width))| [two(*x, *y), two(*z, *weight), u32::from_le_bytes([*u, *v, *open, *width])]).collect()
    }

    pub fn read(bytes: &[u8]) -> Result<Self, GroomError> {
        let (start, bytes) = bytes.split_first_chunk::<8>().ok_or(GroomError::NoGroom)?;
        if start[..7] != START[..7] {
            return Err(GroomError::NoGroom);
        }
        if start[7] != START[7] {
            return Err(GroomError::Version(start[7]));
        }
        let mut head = Head(bytes);
        let [strands, points, guides, bones, pairs] = head.words()?;
        for (name, count, from, to) in [
            ("strands", strands, 1, MOST_STRANDS),
            ("points on a strand", points, 2, MOST_POINTS),
            ("guides", guides, 1, MOST_STRANDS),
            ("bones", bones, 1, MOST_BONES),
            ("pairs of bones", pairs, 1, MOST_PAIRS as u32),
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
        let size = n * 12 + strands as usize * 2 + m * 6;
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
        let of_strands: Vec<u16> = body.take(strands as usize * 2)?.as_chunks().0.iter().map(|two| u16::from_le_bytes(*two)).collect();
        let guide_places = shorts(body.take(m * 6)?, 3).as_chunks().0.to_vec();
        if weights.iter().any(|weight| usize::from(weight & 15) >= pairs.len()) {
            return Err(GroomError::Wrong("a point with bones that aren't there".into()));
        }
        if of_strands.iter().any(|guide| u32::from(*guide) >= guides) {
            return Err(GroomError::Wrong("a strand with a guide that isn't there".into()));
        }
        Ok(Self { points, low, high, slot, bones, pairs, places, weights, normals, openness, widths, guides: of_strands, guide_places })
    }

    pub fn write(&self) -> Vec<u8> {
        let long = self.points as usize;
        let shorts = |all: &[u16], wide: usize| {
            let all = differences(all, long, wide, u16::wrapping_sub);
            let low = all.iter().map(|value| *value as u8);
            low.chain(all.iter().map(|value| (value >> 8) as u8)).collect::<Vec<u8>>()
        };
        let small = |all: &[u8], wide: usize| differences(all, long, wide, u8::wrapping_sub);
        let body = [
            shorts(self.places.as_flattened(), 3),
            shorts(&self.weights, 1),
            small(self.normals.as_flattened(), 2),
            small(&self.openness, 1),
            small(&self.widths, 1),
            self.guides.iter().flat_map(|guide| guide.to_le_bytes()).collect(),
            shorts(self.guide_places.as_flattened(), 3),
        ]
        .concat();
        let mut out = START.to_vec();
        let guides = self.guide_places.len() / long.max(1);
        for count in [self.guides.len(), long, guides, self.bones.len(), self.pairs.len()] {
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
        let mut packed = flate2::write::ZlibEncoder::new(out, flate2::Compression::best());
        // Writing into memory can't fail.
        let _ = packed.write_all(&body);
        packed.finish().unwrap_or_default()
    }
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
    fn text(&mut self) -> Result<String, GroomError> {
        let long = usize::from(self.take(1)?[0]);
        String::from_utf8(self.take(long)?.to_vec()).map_err(|_| GroomError::Wrong("a name that is no text".into()))
    }
}

/// The hair of one figure in a [`RenderWorld3D`](crate::RenderWorld3D).
#[derive(Clone, Debug)]
pub struct Hair {
    /// The same `Arc` is uploaded once.
    pub groom: Arc<Groom>,
    /// The figure in `RenderWorld3D::instances`. Without a pose or while it isn't visible there are no strands.
    pub instance: u32,
    /// For each bone of the groom its number in the figure. One that the figure lacks is its first bone.
    pub bones: Vec<u32>,
    /// Linear colors.
    pub root: [f32; 3],
    pub tip: [f32; 3],
    /// Meters across a strand near its root.
    pub thickness: f32,
    /// The share of the strands in the file that there are.
    pub density: f32,
    /// From 0 for dull hair to 1 for hair with sharp highlights.
    pub gloss: f32,
}
