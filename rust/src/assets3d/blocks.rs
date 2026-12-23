//! Textures in blocks, which take a quarter of the memory: BC7, and BC5 for normal maps. Intel's encoder makes them,
//! once for each texture.
//!
//! The blocks lie next to the cooked PNG with the same name, all levels behind each other, the largest first.

use std::borrow::Cow;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use intel_tex_2::{RgSurface, RgbaSurface, bc5, bc7};

use super::cache::{file_failure, mark_used, save};
use super::service::Live;
use super::{CookFailure, TextureFile, TextureKind};
use crate::render3d::api::{CookedTexture, TextureFormat3D};

/// Up to this many pixels a level is small.
const SMALL: u32 = 128;

fn blocks(size: u32) -> usize {
    size.div_ceil(4).pow(2) as usize * 16
}

fn level_sizes(size: u32) -> impl Iterator<Item = u32> {
    (0..=size.ilog2()).map(move |level| size >> level)
}

fn path(texture: &TextureFile) -> PathBuf {
    texture.file.with_extension(if texture.kind == TextureKind::Normal { "bc5" } else { "bc7" })
}

fn format(kind: TextureKind) -> TextureFormat3D {
    if kind == TextureKind::Normal { TextureFormat3D::Bc5 } else { TextureFormat3D::Bc7 }
}

/// Takes the blocks from the disk, or makes them from the PNG and leaves them there. Levels larger than `largest` are
/// left out, and nothing of them is read.
pub fn load(texture: &TextureFile, largest: u32) -> Result<CookedTexture, CookFailure> {
    let file = path(texture);
    let whole: usize = level_sizes(texture.size).map(blocks).sum();
    // The length is all there is to check. The name stands for the content, and a file is written as a whole.
    if mark_used(&file)
        && let Some(bytes) = read(&file, whole, level_sizes(texture.size).filter(|size| *size > largest).map(blocks).sum())
    {
        let size = texture.size.min(largest);
        let mut rest = &bytes[..];
        let mips = level_sizes(size).map(|size| {
            let (mip, after) = rest.split_at(blocks(size));
            rest = after;
            mip.to_vec()
        });
        return Ok(CookedTexture { format: format(texture.kind), size, mips: mips.collect() });
    }
    let made = encode(&texture.load()?, texture.kind);
    let written = save(&file, &Live::default(), |out| {
        made.mips.iter().try_for_each(|mip| out.write_all(mip)).map_err(|e| file_failure(&file, e))
    });
    if let Err(failure) = written {
        // The texture is good all the same. The next start has to make it again.
        crate::core::log_warning!("A texture in blocks could not be kept: {failure}");
    }
    Ok(made.from(largest))
}

/// What a file of `whole` bytes has behind the first `skip` of them.
fn read(file: &Path, whole: usize, skip: usize) -> Option<Vec<u8>> {
    let mut file = File::open(file).ok()?;
    if file.metadata().ok()?.len() != whole as u64 {
        return None;
    }
    let mut bytes = vec![0; whole - skip];
    file.seek(SeekFrom::Start(skip as u64)).ok()?;
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

/// `texture` has to be `Rgba8`.
pub fn encode(texture: &CookedTexture, kind: TextureKind) -> CookedTexture {
    let mips = if kind == TextureKind::Normal { two_channels(texture) } else { four_channels(texture) };
    CookedTexture { format: format(kind), size: texture.size, mips }
}

/// The texels of a level, and how many there are each way. The encoder wants whole blocks. What is past the edge is
/// never read, and repeating the last texel costs nothing.
fn whole<const N: usize>(size: u32, mip: &[u8]) -> (u32, Cow<'_, [u8]>) {
    let texels = mip.as_chunks::<4>().0;
    if size >= 4 && N == 4 {
        return (size, mip.into());
    }
    let side = size.max(4);
    let at = |i: u32| ((i / side).min(size - 1) * size + (i % side).min(size - 1)) as usize;
    (side, (0..side * side).flat_map(|i| texels[at(i)].into_iter().take(N)).collect())
}

/// Red and green in BC5. It gave 23 normal maps 54 dB and more. The quick BC7 went down to 26 and took 16 times as long.
fn two_channels(texture: &CookedTexture) -> Vec<Vec<u8>> {
    let mips = level_sizes(texture.size).zip(&texture.mips).map(|(size, mip)| {
        let (size, data) = whole::<2>(size, mip);
        bc5::compress_blocks(&RgSurface { data: &data, width: size, height: size, stride: size * 2 })
    });
    mips.collect()
}

fn four_channels(texture: &CookedTexture) -> Vec<Vec<u8>> {
    let opaque = texture.mips.first().is_none_or(|mip| mip.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    // The first start waits for this, and a street has hundreds of textures. The next better settings take 4 to 20
    // times as long. They would bring colours from 53 to 59 dB up to 54 to 61.
    let quick = if opaque { bc7::opaque_ultra_fast_settings() } else { bc7::alpha_ultra_fast_settings() };
    // In the small levels a block has many colours, and they take no time.
    let good = if opaque { bc7::opaque_fast_settings() } else { bc7::alpha_fast_settings() };
    let mips = level_sizes(texture.size).zip(&texture.mips).map(|(size, mip)| {
        let settings = if size > SMALL { &quick } else { &good };
        let (size, data) = whole::<4>(size, mip);
        bc7::compress_blocks(settings, &RgbaSurface { data: &data, width: size, height: size, stride: size * 4 })
    });
    mips.collect()
}
