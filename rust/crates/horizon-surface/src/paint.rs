//! What somebody has painted on a surface, apart from what grows there by itself.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{Read, Write};
use std::sync::Arc;

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use glam::IVec3;

use crate::cells::{Cell, Cells, Reached, around, surface_cell};

/// What a cell has that nobody has painted. Above it there is more than grows by itself, below it less.
pub const NEUTRAL: u8 = 128;
/// Cells along a side of a brick, and all of its cells.
pub(crate) const SIDE: i32 = 8;
pub(crate) const CELLS: usize = (SIDE * SIDE * SIDE) as usize;

type Brick = Box<[u8; CELLS]>;
type Key = [i32; 3];

/// What a brush does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Add,
    /// Takes away, also what grows by itself.
    Remove,
    /// Goes back to what grows by itself.
    Restore,
    /// Evens out what is painted.
    Smooth,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    pub mode: Mode,
    /// Metres along the surface.
    pub radius: f32,
    /// How much one dab does in its middle, from 0 to 1.
    pub strength: f32,
    /// How much of the radius has the full strength, from 0 to 1.
    pub hardness: f32,
}

impl Default for Brush {
    fn default() -> Self {
        Self { mode: Mode::Add, radius: 0.5, strength: 0.3, hardness: 0.3 }
    }
}

impl Brush {
    fn share(&self, away: f32) -> f32 {
        let full = self.radius * self.hardness.clamp(0.0, 0.99);
        let t = 1.0 - ((away - full) / (self.radius - full).max(1e-6)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t) * self.strength.clamp(0.0, 1.0)
    }
}

/// What is painted of one kind. Only bricks that somebody has touched take room.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Paint {
    bricks: BTreeMap<Key, Brick>,
}

/// The bricks of a [`Paint`] as they were before a stroke. [`Paint::swap`] exchanges them for those that are there now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Patch {
    bricks: BTreeMap<Key, Option<Brick>>,
}

impl Patch {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bricks.is_empty()
    }

    pub(crate) fn keys(&self) -> impl Iterator<Item = Key> {
        self.bricks.keys().copied()
    }

    /// Takes up what a later patch has, so that both are one step.
    pub fn join(&mut self, later: Self) {
        for (key, brick) in later.bricks {
            self.bricks.entry(key).or_insert(brick);
        }
    }

    /// Bytes that it takes in memory.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.bricks.values().flatten().count() * CELLS
    }
}

pub(crate) fn key_of(cell: IVec3) -> (Key, usize) {
    let inside = cell.rem_euclid(IVec3::splat(SIDE));
    (cell.div_euclid(IVec3::splat(SIDE)).to_array(), (inside.x + SIDE * (inside.y + SIDE * inside.z)) as usize)
}

impl Paint {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bricks.is_empty()
    }

    #[must_use]
    pub fn get(&self, cell: IVec3) -> u8 {
        let (key, inside) = key_of(cell);
        self.bricks.get(&key).map_or(NEUTRAL, |brick| brick[inside])
    }

    /// How much more or less than what grows by itself, from -1 to 1.
    #[must_use]
    pub fn more(&self, cell: IVec3) -> f32 {
        more(self.get(cell))
    }

    pub(crate) fn more_on(&self, cells: &Cells, number: IVec3, cell: &Cell) -> f32 {
        let value = self.get(number);
        if value != NEUTRAL || self.is_empty() {
            return more(value);
        }
        // Older files can have paint on the other side of a grid plane. If that cell owns a face, its paint belongs there.
        let old = surface_cell(cell.at, -cell.normal, cells.size());
        more(if old != number && cells.get(old).is_none() { self.get(old) } else { value })
    }

    /// Writes a cell, and keeps in `patch` what its brick had when it was touched for the first time.
    fn set(&mut self, cell: IVec3, value: u8, patch: &mut Patch) {
        let (key, inside) = key_of(cell);
        patch.bricks.entry(key).or_insert_with(|| self.bricks.get(&key).cloned());
        self.bricks.entry(key).or_insert_with(|| Box::new([NEUTRAL; CELLS]))[inside] = value;
    }

    /// One dab of a brush over the cells that [`Cells::reach`] has found. All dabs of a stroke go into the same `patch`. Whether
    /// anything has changed.
    pub fn dab(&mut self, reached: &[Reached], brush: &Brush, patch: &mut Patch) -> bool {
        // All of them look at what was there before the dab.
        let new: Vec<_> = reached
            .iter()
            .filter_map(|reached| {
                let (before, share) = (self.get(reached.cell), brush.share(reached.away));
                let goal = match brush.mode {
                    Mode::Add => 255.0,
                    Mode::Remove => 0.0,
                    Mode::Restore => f32::from(NEUTRAL),
                    Mode::Smooth => self.even(reached.cell),
                };
                let step = (goal - f32::from(before)) * share;
                // A soft brush gets there too, a level at a time.
                let step = if share > 0.004 && step.abs() < 1.0 && (goal - f32::from(before)).abs() >= 1.0 { step.signum() } else { step };
                let after = (f32::from(before) + step).round().clamp(0.0, 255.0) as u8;
                (after != before).then_some((reached.cell, after))
            })
            .collect();
        for (cell, value) in &new {
            self.set(*cell, *value, patch);
        }
        !new.is_empty()
    }

    fn even(&self, cell: IVec3) -> f32 {
        let all = around().map(|beside| cell + beside).chain([cell]);
        all.map(|cell| f32::from(self.get(cell))).sum::<f32>() / 27.0
    }

    /// Goes back to what `patch` has, which then has what was here. The same call again goes forward.
    pub fn swap(&mut self, patch: &mut Patch) {
        for (key, brick) in &mut patch.bricks {
            let now = match brick.take() {
                Some(before) => self.bricks.insert(*key, before),
                None => self.bricks.remove(key),
            };
            *brick = now;
        }
    }

    /// The first cell of each brick that somebody has touched.
    pub fn bricks(&self) -> impl Iterator<Item = IVec3> {
        self.bricks.keys().map(|key| IVec3::from_array(*key) * SIDE)
    }

    /// The same paint for cells of another size, as a model has them after it was cut or scaled up.
    #[must_use]
    pub fn fitted(&self, from: f32, to: &Cells) -> Self {
        if self.is_empty() {
            return Self::default();
        }
        let (mut fitted, mut patch) = (Self::default(), Patch::default());
        for (number, cell) in to.iter() {
            let owned = surface_cell(cell.at, cell.normal, from);
            let mut value = self.get(owned);
            if value == NEUTRAL {
                value = self.get(surface_cell(cell.at, -cell.normal, from));
            }
            if value != NEUTRAL {
                fitted.set(number, value, &mut patch);
            }
        }
        fitted
    }
}

fn more(value: u8) -> f32 {
    ((f32::from(value) - f32::from(NEUTRAL)) / 127.0).max(-1.0)
}

const MAGIC: &[u8; 8] = b"HORPAINT";
const VERSION: u32 = 1;
/// More than any model has, so a broken file doesn't fill the memory.
const MOST_KINDS: u32 = 64;
const MOST_NAME: u32 = 256;
const MOST_BRICKS: u32 = 1 << 18;

/// Why a file has no paint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileError {
    /// Another kind of file.
    Kind,
    /// It was written by a newer Horizon.
    Version(u32),
    /// It ends too early or says something impossible.
    Damaged,
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Kind => write!(f, "not a paint file"),
            Self::Version(version) => write!(f, "paint file version {version} isn't supported, expected {VERSION}"),
            Self::Damaged => write!(f, "the paint file is damaged"),
        }
    }
}

impl std::error::Error for FileError {}

/// A file with everything that is painted on one model, by the names of the kinds. `size` is that of the cells in metres. The same
/// paint gives the same file.
#[must_use]
pub fn write(size: f32, kinds: &BTreeMap<String, Arc<Paint>>) -> Vec<u8> {
    let mut plain = Vec::new();
    let number = |plain: &mut Vec<u8>, number: u32| plain.extend(number.to_le_bytes());
    plain.extend(size.to_le_bytes());
    number(&mut plain, kinds.len() as u32);
    for (name, paint) in kinds {
        // What was painted and taken back leaves nothing.
        let bricks: Vec<_> = paint.bricks.iter().filter(|(_, brick)| brick.iter().any(|value| *value != NEUTRAL)).collect();
        number(&mut plain, name.len() as u32);
        plain.extend(name.as_bytes());
        number(&mut plain, bricks.len() as u32);
        for (key, brick) in bricks {
            plain.extend(key.iter().flat_map(|along| along.to_le_bytes()));
            plain.extend(brick.iter());
        }
    }
    let mut file = MAGIC.to_vec();
    file.extend(VERSION.to_le_bytes());
    let mut packed = ZlibEncoder::new(file, Compression::default());
    // Writing into memory doesn't fail.
    _ = packed.write_all(&plain);
    packed.finish().unwrap_or_default()
}

/// What [`write`] has written: the size of the cells, and what is painted.
pub fn read(file: &[u8]) -> Result<(f32, BTreeMap<String, Arc<Paint>>), FileError> {
    let packed = file.strip_prefix(MAGIC).ok_or(FileError::Kind)?;
    let (version, packed) = packed.split_first_chunk::<4>().ok_or(FileError::Damaged)?;
    let version = u32::from_le_bytes(*version);
    if version != VERSION {
        return Err(FileError::Version(version));
    }
    let mut plain = ZlibDecoder::new(packed);
    let size = f32::from_le_bytes(take(&mut plain)?);
    if !(size.is_finite() && size > 0.0) {
        return Err(FileError::Damaged);
    }
    let mut kinds = BTreeMap::new();
    for _ in 0..count(&mut plain, MOST_KINDS)? {
        let mut name = vec![0; count(&mut plain, MOST_NAME)? as usize];
        plain.read_exact(&mut name).map_err(|_| FileError::Damaged)?;
        let name = String::from_utf8(name).map_err(|_| FileError::Damaged)?;
        let mut paint = Paint::default();
        for _ in 0..count(&mut plain, MOST_BRICKS)? {
            let key = [take(&mut plain)?, take(&mut plain)?, take(&mut plain)?].map(i32::from_le_bytes);
            // Farther away than any cell, and their numbers would run over.
            if key.iter().any(|along| along.unsigned_abs() > 1 << 24) {
                return Err(FileError::Damaged);
            }
            paint.bricks.insert(key, Box::new(take(&mut plain)?));
        }
        kinds.insert(name, Arc::new(paint));
    }
    Ok((size, kinds))
}

fn take<const N: usize>(from: &mut impl Read) -> Result<[u8; N], FileError> {
    let mut bytes = [0; N];
    from.read_exact(&mut bytes).map_err(|_| FileError::Damaged)?;
    Ok(bytes)
}

fn count(from: &mut impl Read, most: u32) -> Result<u32, FileError> {
    let count = u32::from_le_bytes(take(from)?);
    if count > most { Err(FileError::Damaged) } else { Ok(count) }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;
    use crate::cells::tests::block;

    fn wall() -> Cells {
        let (points, faces) = block(Vec3::new(-2.0, 0.0, -0.2), Vec3::new(2.0, 3.0, 0.2));
        Cells::new(&points, &faces, 0.05)
    }

    fn at(x: f32, y: f32) -> Vec3 {
        Vec3::new(x, y, 0.2)
    }

    #[test]
    fn a_stroke_adds_takes_away_and_goes_back_in_one_step() {
        let (cells, mut paint, mut patch) = (wall(), Paint::default(), Patch::default());
        let value = |paint: &Paint, x: f32| paint.more(cells.cell_of(at(x, 1.5) - Vec3::Z * 0.001));
        let mut brush = Brush { strength: 0.5, ..Default::default() };
        for step in 0..10 {
            let reached = cells.reach(at(step as f32 * 0.1, 1.5), Vec3::Z, brush.radius);
            assert!(paint.dab(&reached, &brush, &mut patch));
        }
        assert!(value(&paint, 0.5) > 0.9 && value(&paint, -1.0) == 0.0);
        let painted = paint.clone();
        paint.swap(&mut patch);
        assert!(paint.is_empty() && patch.bytes() > 0);
        paint.swap(&mut patch);
        assert_eq!(paint, painted);

        let reached = cells.reach(at(0.5, 1.5), Vec3::Z, brush.radius);
        for (mode, goal) in [(Mode::Remove, -1.0), (Mode::Restore, 0.0)] {
            brush.mode = mode;
            let mut patch = Patch::default();
            // It comes to an end, also with a brush that hardly does anything.
            brush.strength = 0.02;
            while paint.dab(&reached, &brush, &mut patch) {}
            assert_eq!(value(&paint, 0.5), goal, "{mode:?}");
        }
    }

    #[test]
    fn smoothing_evens_out_an_edge() {
        let (cells, mut paint, mut patch) = (wall(), Paint::default(), Patch::default());
        let reached = cells.reach(at(0.0, 1.5), Vec3::Z, 0.5);
        paint.dab(&reached, &Brush { strength: 1.0, hardness: 0.99, ..Default::default() }, &mut patch);
        let steps = |paint: &Paint| {
            let row: Vec<_> = (0..40).map(|x| paint.get(cells.cell_of(at(x as f32 * 0.05 + 0.02, 1.51) - Vec3::Z * 0.001))).collect();
            row.windows(2).map(|pair| pair[0].abs_diff(pair[1])).max().unwrap()
        };
        let before = steps(&paint);
        let reached = cells.reach(at(0.5, 1.5), Vec3::Z, 0.6);
        for _ in 0..4 {
            paint.dab(&reached, &Brush { mode: Mode::Smooth, radius: 0.6, strength: 1.0, hardness: 0.9 }, &mut patch);
        }
        assert!(before > 100 && steps(&paint) < before / 2, "{before} and {}", steps(&paint));
    }

    #[test]
    fn a_file_has_all_of_it_and_a_broken_one_says_so() {
        let (cells, mut paint, mut patch) = (wall(), Paint::default(), Patch::default());
        // Bricks on both sides of 0.
        paint.dab(&cells.reach(at(0.0, 1.5), Vec3::Z, 0.5), &Brush::default(), &mut patch);
        let kinds = BTreeMap::from([("ivy", Paint::default()), ("moss", paint)].map(|(name, paint)| (name.to_owned(), Arc::new(paint))));
        let file = write(0.05, &kinds);
        assert_eq!(read(&file), Ok((0.05, kinds.clone())));
        assert_eq!(write(0.05, &kinds), file);
        assert!(file.len() < 8 * 1024, "{}", file.len());

        assert_eq!(read(b"something else"), Err(FileError::Kind));
        assert_eq!(read(&file[..file.len() / 2]), Err(FileError::Damaged));
        let mut newer = file.clone();
        newer[8] = 9;
        assert_eq!(read(&newer), Err(FileError::Version(9)));
        // Whatever is wrong with it, nothing worse than an error happens.
        for wrong in 12..file.len() {
            let mut file = file.clone();
            file[wrong] ^= 0x55;
            _ = read(&file);
        }
    }

    #[test]
    fn paint_goes_over_to_other_cells() {
        let (cells, mut paint, mut patch) = (wall(), Paint::default(), Patch::default());
        paint.dab(&cells.reach(at(0.0, 1.5), Vec3::Z, 0.5), &Brush { strength: 1.0, ..Default::default() }, &mut patch);
        let (points, faces) = block(Vec3::new(-2.0, 0.0, -0.2), Vec3::new(2.0, 1.6, 0.2));
        let cut = Cells::new(&points, &faces, 0.1);
        let fitted = paint.fitted(cells.size(), &cut);
        let value = |x| fitted.more(cut.cell_of(at(x, 1.45) - Vec3::Z * 0.001));
        println!("paint on the shorter wall near the brush {:.3}, away {:.3}", value(0.0), value(1.5));
        assert!(value(0.0) > 0.9);
        assert_eq!(value(1.5), 0.0);
    }

    #[test]
    fn paint_on_the_old_side_of_a_grid_plane_is_kept() {
        let cells = wall();
        let owned = surface_cell(at(0.02, 1.52), Vec3::Z, cells.size());
        let cell = cells.get(owned).unwrap();
        let old = surface_cell(cell.at, -cell.normal, cells.size());
        assert_ne!(old, owned);
        let (mut paint, mut patch) = (Paint::default(), Patch::default());
        paint.set(old, u8::MAX, &mut patch);
        assert_eq!(paint.more_on(&cells, owned, cell), 1.0);
        assert_eq!(paint.fitted(cells.size(), &cells).more(owned), 1.0);
    }
}
