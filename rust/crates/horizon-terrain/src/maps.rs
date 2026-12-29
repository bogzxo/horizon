//! Height maps, as other programs for terrain have them: a grey picture with 16 bits for each pixel, as a PNG or as the bare numbers.

use std::fmt;
use std::io::Cursor;

use glam::{IVec2, Vec2};
use image::{ImageBuffer, ImageFormat, Luma};

use crate::brush::round;
use crate::{Area, Heights, Patch};

/// The most pixels along a side.
const MOST: u32 = 8192;

/// How high each pixel is, from 0 to 1, row after row from the least z on.
#[derive(Clone, Debug, PartialEq)]
pub struct HeightMap {
    pub size: [u32; 2],
    pub values: Vec<f32>,
}

/// Why a file is no height map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MapError {
    Png(String),
    /// Bare numbers don't say how wide they are, so they have to be a square. This is how many bytes there are.
    Raw(usize),
    Size(u32, u32),
}

impl fmt::Display for MapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Png(why) => write!(f, "can't read the PNG file: {why}"),
            Self::Raw(bytes) => write!(f, "a RAW height map must be a square with 16 bits per pixel, found {bytes} bytes"),
            Self::Size(x, y) => write!(f, "the size is {x} x {y} pixels, expected 2 to {MOST} on each side"),
        }
    }
}

impl std::error::Error for MapError {}

impl HeightMap {
    /// `None` if there aren't as many values as pixels.
    pub fn new(size: [u32; 2], values: Vec<f32>) -> Option<Self> {
        let is_whole = size.iter().all(|side| (2..=MOST).contains(side)) && values.len() == size[0] as usize * size[1] as usize;
        is_whole.then_some(Self { size, values })
    }

    fn of(size: [u32; 2], values: Vec<f32>) -> Result<Self, MapError> {
        Self::new(size, values).ok_or(MapError::Size(size[0], size[1]))
    }

    /// Reads a PNG. One with colors or with 8 bits counts as well, by how bright it is.
    pub fn from_png(file: &[u8]) -> Result<Self, MapError> {
        let image = image::load_from_memory_with_format(file, ImageFormat::Png).map_err(|why| MapError::Png(why.to_string()))?.into_luma16();
        let size = [image.width(), image.height()];
        Self::of(size, image.into_raw().into_iter().map(|value| f32::from(value) / f32::from(u16::MAX)).collect())
    }

    /// Reads bare numbers of 16 bits, the low byte first, as Unity, Unreal Engine and World Machine write them.
    pub fn from_raw(file: &[u8]) -> Result<Self, MapError> {
        let side = ((file.len() / 2) as f64).sqrt() as usize;
        if side * side * 2 != file.len() || side == 0 {
            return Err(MapError::Raw(file.len()));
        }
        let values = file.chunks_exact(2).map(|pair| f32::from(u16::from_le_bytes([pair[0], pair[1]])) / f32::from(u16::MAX));
        Self::of([side as u32; 2], values.collect())
    }

    fn numbers(&self) -> impl Iterator<Item = u16> + '_ {
        self.values.iter().map(|value| (value.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16)
    }

    pub fn to_png(&self) -> Result<Vec<u8>, MapError> {
        let image: ImageBuffer<Luma<u16>, Vec<u16>> =
            ImageBuffer::from_raw(self.size[0], self.size[1], self.numbers().collect()).ok_or(MapError::Size(self.size[0], self.size[1]))?;
        let mut file = Cursor::new(Vec::new());
        image.write_to(&mut file, ImageFormat::Png).map_err(|why| MapError::Png(why.to_string()))?;
        Ok(file.into_inner())
    }

    pub fn to_raw(&self) -> Vec<u8> {
        self.numbers().flat_map(u16::to_le_bytes).collect()
    }

    /// Whether a file with this name is a height map by its ending.
    pub fn is_name(name: &str) -> bool {
        Self::is_raw(name) || name.to_ascii_lowercase().ends_with(".png")
    }

    fn is_raw(name: &str) -> bool {
        let name = name.to_ascii_lowercase();
        [".raw", ".r16"].iter().any(|ending| name.ends_with(ending))
    }

    /// Reads a file by the ending of its `name`, bare numbers for `.raw` and `.r16` and else a PNG.
    pub fn read(name: &str, file: &[u8]) -> Result<Self, MapError> {
        if Self::is_raw(name) { Self::from_raw(file) } else { Self::from_png(file) }
    }

    /// The bytes for a file, by the ending of its `name` as well.
    pub fn write(&self, name: &str) -> Result<Vec<u8>, MapError> {
        if Self::is_raw(name) { Ok(self.to_raw()) } else { self.to_png() }
    }

    /// The value at a place from 0 to 1 along both sides, smooth between the pixels.
    pub fn at(&self, place: Vec2) -> f32 {
        let last = IVec2::new(self.size[0] as i32 - 1, self.size[1] as i32 - 1);
        let place = place.clamp(Vec2::ZERO, Vec2::ONE) * last.as_vec2();
        let low = place.floor().as_ivec2().min(last - 1);
        let part = place - low.as_vec2();
        let value = |x: i32, y: i32| self.values[((low.y + y) * self.size[0] as i32 + low.x + x) as usize];
        let row = |y: i32| value(0, y) + (value(1, y) - value(0, y)) * part.x;
        row(0) + (row(1) - row(0)) * part.y
    }
}

impl Heights {
    /// Takes the whole of `within` from a map that covers it. 0 in the map is as high as `low` and 1 as `high`, in metres. Gives what
    /// undoes it, or `None` if nothing is another height.
    pub fn take_map(&mut self, map: &HeightMap, [low, high]: [f32; 2], within: Area) -> Option<Patch> {
        if within.is_empty() || !low.is_finite() || !high.is_finite() {
            return None;
        }
        let before = self.clone();
        let (size, whole) = (within.size(), (within.size() - 1).max(IVec2::ONE).as_vec2());
        let place = |number: usize| Vec2::new((number as i32 % size.x) as f32, (number as i32 / size.x) as f32) / whole;
        let heights: Vec<f32> = (0..within.count()).map(|number| round(low + (high - low) * map.at(place(number)))).collect();
        self.write(within, &heights);
        self.tidy(within);
        self.patch(&before, within)
    }

    /// A map with a pixel for each corner of `within`, and the heights in metres that its 0 and its 1 stand for.
    pub fn to_map(&self, within: Area) -> Option<(HeightMap, [f32; 2])> {
        let mut heights = Vec::new();
        self.read(within, &mut heights);
        let (low, high) = heights.iter().fold((f32::MAX, f32::MIN), |(low, high), height| (low.min(*height), high.max(*height)));
        let deep = (high - low).max(1.0e-6);
        let values = heights.into_iter().map(|height| (height - low) / deep).collect();
        let size = within.size().max(IVec2::ZERO).as_uvec2().to_array();
        Some((HeightMap::new(size, values)?, [low, high]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Area = Area { min: IVec2::new(-20, -20), max: IVec2::new(21, 21) };

    /// Goes up along x, from 2 m to 10 m.
    fn slope() -> Heights {
        let mut heights = Heights::new(1.0);
        let all: Vec<f32> = (0..ALL.count()).map(|number| 2.0 + (number % 41) as f32 * 0.2).collect();
        heights.write(ALL, &all);
        heights
    }

    #[test]
    fn a_map_that_is_written_and_read_gives_the_same_land() {
        let (map, range) = slope().to_map(ALL).expect("a map");
        assert_eq!((map.size, range), ([41, 41], [2.0, 10.0]));
        for read in [HeightMap::from_png(&map.to_png().expect("a file")).expect("a PNG"), HeightMap::from_raw(&map.to_raw()).expect("numbers")] {
            let mut heights = Heights::new(1.0);
            let mut patch = heights.take_map(&read, range, ALL).expect("another land");
            for x in [-20.0, -3.5, 0.0, 20.0] {
                let (is, was) = (heights.height_at(Vec2::new(x, 4.0)), slope().height_at(Vec2::new(x, 4.0)));
                assert!((is - was).abs() < 0.005, "{is} and {was} at {x}");
            }
            heights.swap(&mut patch);
            assert_eq!(heights.range(ALL), (0.0, 0.0));
        }
    }

    #[test]
    fn a_small_map_is_stretched_over_the_whole_terrain() {
        let map = HeightMap::new([2, 2], vec![0.0, 1.0, 0.0, 1.0]).expect("a map");
        let mut heights = Heights::new(1.0);
        heights.take_map(&map, [0.0, 40.0], ALL).expect("a slope");
        assert!((heights.height_at(Vec2::ZERO) - 20.0).abs() < 0.01 && (heights.height_at(Vec2::new(20.0, 7.0)) - 40.0).abs() < 0.01);
    }

    #[test]
    fn what_is_no_map_is_refused() {
        assert_eq!(HeightMap::from_raw(&[0; 10]), Err(MapError::Raw(10)));
        assert!(matches!(HeightMap::from_png(b"no picture"), Err(MapError::Png(_))));
        assert!(HeightMap::new([3, 3], vec![0.0; 8]).is_none());
    }
}
