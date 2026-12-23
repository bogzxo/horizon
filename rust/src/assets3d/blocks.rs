//! Textures in blocks, which take a quarter of the memory: BC7, and BC5 for normal maps. Intel's encoder makes them,
//! once for each texture.
//!
//! The blocks lie next to the cooked PNG with the same name, the levels behind each other, the largest first. Large
//! levels are made when somebody comes close enough to need them, so until then the file begins with a smaller one. At the
//! end is a checksum for each level, also for those that aren't there.

use std::borrow::Cow;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use intel_tex_2::{RgSurface, RgbaSurface, bc5, bc7};

use super::cache::{BC5, BC7, checksum, file_failure, mark_used, save};
use super::service::Live;
use super::texture::SIZES;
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

/// Bytes of the levels from this one on.
fn whole_from(size: u32) -> usize {
    level_sizes(size).map(blocks).sum()
}

/// Bytes of the checksums at the end of a file.
fn checksums(size: u32) -> usize {
    level_sizes(size).count() * 8
}

fn path(texture: &TextureFile) -> PathBuf {
    texture.file.with_extension(if texture.kind == TextureKind::Normal { BC5 } else { BC7 })
}

fn format(kind: TextureKind) -> TextureFormat3D {
    if kind == TextureKind::Normal { TextureFormat3D::Bc5 } else { TextureFormat3D::Bc7 }
}

/// Takes the blocks from the disk, or makes them from the PNG and leaves them there. Levels larger than `largest` are
/// left out, and nothing of them is read or made.
pub fn load(texture: &TextureFile, largest: u32) -> Result<CookedTexture, CookFailure> {
    let file = path(texture);
    // The name stands for the content, and a file is written as a whole.
    if mark_used(&file)
        && let Some(kept) = read(&file, texture, largest)
    {
        return Ok(kept);
    }
    let sheet = match texture.load() {
        Ok(sheet) => sheet,
        // A finished game has the blocks and not the PNG.
        Err(why) => {
            let again = texture.mender.mend(&file);
            return again.and_then(|file| read(&file, texture, largest)).ok_or(why);
        }
    };
    let made = encode(&sheet.from(largest), texture.kind);
    if let Err(failure) = keep(&file, texture.size, &made) {
        // The texture is good all the same. The next start has to make it again.
        crate::core::log_warning!("A texture in blocks could not be kept: {failure}");
    }
    Ok(made)
}

/// Makes the blocks of the levels that every texture starts with. `mips` are those that were just cooked, so nobody
/// has to read the PNG again for a texture that never comes close.
pub fn begin(texture: &TextureFile, mips: &[Vec<u8>]) -> Result<(), CookFailure> {
    let size = texture.size.min(SIZES[0]);
    let mips = mips[(texture.size / size).ilog2() as usize..].to_vec();
    let small = CookedTexture { format: TextureFormat3D::Rgba8, size, mips };
    keep(&path(texture), texture.size, &encode(&small, texture.kind))
}

/// `size` is that of the texture with all of its levels.
fn keep(file: &Path, size: u32, made: &CookedTexture) -> Result<(), CookFailure> {
    let missing = level_sizes(size).count() - made.mips.len();
    let ends: Vec<u8> =
        (0..missing).flat_map(|_| [0; 8]).chain(made.mips.iter().flat_map(|mip| checksum(mip))).collect();
    save(file, &Live::default(), |out| {
        let mut parts = made.mips.iter().chain([&ends]);
        parts.try_for_each(|part| out.write_all(part)).map_err(|e| file_failure(file, e))
    })
}

/// The file, if it has every level.
pub fn finished(texture: &TextureFile) -> Option<PathBuf> {
    let file = path(texture);
    let whole = (whole_from(texture.size) + checksums(texture.size)) as u64;
    file.metadata().is_ok_and(|there| there.len() == whole).then_some(file)
}

/// The levels up to `largest`, if the file has them. Those that nobody needed yet are missing at its start, and its
/// length says how many. `None` too if one of them isn't what was written.
fn read(path: &Path, texture: &TextureFile, largest: u32) -> Option<CookedTexture> {
    let size = texture.size.min(largest);
    let mut file = File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    let ends = checksums(texture.size);
    let has = |there: &u32| (whole_from(*there) + ends) as u64 == length;
    level_sizes(texture.size).take_while(|there| *there >= size).find(has)?;
    let mut bytes = vec![0; whole_from(size) + ends];
    file.seek(SeekFrom::Start(length - bytes.len() as u64)).ok()?;
    file.read_exact(&mut bytes).ok()?;
    let (mut rest, ends) = bytes.split_at(whole_from(size));
    let ends = ends.as_chunks::<8>().0;
    let mips = level_sizes(size).zip(&ends[ends.len() - level_sizes(size).count()..]).map(|(size, end)| {
        let (mip, after) = rest.split_at(blocks(size));
        rest = after;
        (checksum(mip) == *end).then(|| mip.to_vec())
    });
    let Some(mips) = mips.collect::<Option<_>>() else {
        crate::core::log_warning!("{} is damaged. It is made again.", path.display());
        return None;
    };
    Some(CookedTexture { format: format(texture.kind), size, mips })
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
