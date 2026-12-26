//! A tile of heights as an EXR file, 32 bits and without loss. Two tiles that are the same give the same file.

use std::fmt;
use std::io::Cursor;

use exr::prelude::{
    AnyChannel, AnyChannels, Encoding, FlatImage, FlatSamples, Image, ReadChannels, ReadLayers, SmallVec, WritableImage, read,
};
use glam::IVec2;

use crate::TILE;

/// Why a file is no tile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileError {
    /// It can't be read at all.
    Exr(String),
    /// It has other than 256 times 256 pixels.
    Size(usize, usize),
    /// None of its channels is called Y or R.
    Channel,
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exr(why) => write!(f, "it can't be read as EXR, {why}"),
            Self::Size(x, y) => write!(f, "it has {x} times {y} pixels and not {TILE} times {TILE}"),
            Self::Channel => write!(f, "it has no channel Y or R with the heights"),
        }
    }
}

impl std::error::Error for FileError {}

/// The name of the file of a tile, by its place along x and z.
pub fn tile_name(tile: IVec2) -> String {
    format!("{}_{}.exr", tile.x, tile.y)
}

/// The other way round. `None` for a file that is no tile.
pub fn tile_of_name(name: &str) -> Option<IVec2> {
    let (x, z) = name.strip_suffix(".exr")?.split_once('_')?;
    let tile = IVec2::new(x.parse().ok()?, z.parse().ok()?);
    // So that no two names mean the same tile.
    (tile_name(tile) == name).then_some(tile)
}

/// The file with the heights of a tile, row after row.
pub fn write_tile(heights: &[f32]) -> Result<Vec<u8>, FileError> {
    let side = TILE as usize;
    if heights.len() != side * side {
        return Err(FileError::Size(heights.len(), 1));
    }
    let channel = AnyChannel::new("Y", FlatSamples::F32(heights.to_vec()));
    let channels = AnyChannels::sort(SmallVec::from_iter([channel]));
    let image = Image::from_encoded_channels((side, side), Encoding::SMALL_LOSSLESS, channels);
    let mut file = Cursor::new(Vec::new());
    image.write().non_parallel().to_buffered(&mut file).map_err(|why| FileError::Exr(why.to_string()))?;
    Ok(file.into_inner())
}

/// The heights in the file of a tile.
pub fn read_tile(file: &[u8]) -> Result<Vec<f32>, FileError> {
    let read = read().no_deep_data().largest_resolution_level().all_channels().all_layers().all_attributes().non_parallel();
    let image: FlatImage = read.from_buffered(Cursor::new(file)).map_err(|why| FileError::Exr(why.to_string()))?;
    let layer = image.layer_data.into_iter().next().ok_or(FileError::Channel)?;
    let side = TILE as usize;
    if (layer.size.x(), layer.size.y()) != (side, side) {
        return Err(FileError::Size(layer.size.x(), layer.size.y()));
    }
    let named = |name: &str| layer.channel_data.list.iter().find(|channel| channel.name.eq_case_insensitive(name));
    let channel = named("Y").or_else(|| named("R")).ok_or(FileError::Channel)?;
    // What isn't a number is flat ground, or the first brush over it would spread it.
    Ok(channel.sample_data.values_as_f32().map(|height| if height.is_finite() { height } else { 0.0 }).collect())
}
