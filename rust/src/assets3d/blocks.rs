//! Textures in blocks, which take a quarter of the memory: BC7, and BC5 for normal maps. Intel's encoder makes them,
//! once for each texture.
//!
//! The blocks lie next to the cooked PNG with the same name, in the form of [`levels`](super::levels). Large levels are
//! made when somebody comes close enough to need them, so until then the file begins with a smaller one.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use intel_tex_2::{RgSurface, RgbaSurface, bc5, bc7};

use super::cache::{file_failure, mark_used, save};
use super::key::checksum;
use super::levels::{checksums, ending, format, level_sizes, levels_of, whole_from};
use super::service::Live;
use super::spent::{self, Work};
use super::texture::SIZES;
use super::{CookFailure, TextureFile, TextureKind};
use crate::render3d::api::{CookedTexture, TextureFormat3D};

/// Up to this many pixels a level is small.
const SMALL: u32 = 128;

fn path(texture: &TextureFile) -> PathBuf {
    texture.file.with_extension(ending(texture.kind))
}

/// Takes the blocks from the disk, or makes them from the PNG and leaves them there. Levels larger than `largest` are
/// left out, and nothing of them is made. Those that are on the disk already stay as they are.
pub fn load(texture: &TextureFile, largest: u32) -> Result<CookedTexture, CookFailure> {
    let (file, wanted) = (path(texture), texture.size.min(largest));
    // The name stands for the content, and a file is written as a whole.
    let there = if mark_used(&file) { read(&file, texture, largest) } else { None };
    let there = match there {
        Some(kept) if kept.size == wanted => return Ok(kept),
        smaller => smaller.map_or_else(Vec::new, |kept| kept.mips),
    };
    let sheet = match spent::on(Work::ReadPng, || texture.load_from(largest)) {
        Ok(sheet) => sheet,
        // A finished game has the blocks and not the PNG.
        Err(why) => {
            let again = texture.mender.mend(&file);
            let whole = again.and_then(|file| read(&file, texture, largest)).filter(|kept| kept.size == wanted);
            return whole.ok_or(why);
        }
    };
    let mut sheet = sheet.from(largest);
    // The small levels would come out the same again, and theirs is the slower way for each texel.
    sheet.mips.truncate(sheet.mips.len() - there.len());
    let mut made = spent::on(Work::Blocks, || encode(&sheet, texture.kind));
    made.mips.extend(there);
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

/// The levels up to `largest`, or up to the largest that the file has if that is smaller. Those that nobody needed yet are
/// missing at its start, and its length says how many. `None` if one of them isn't what was written.
fn read(path: &Path, texture: &TextureFile, largest: u32) -> Option<CookedTexture> {
    let file = super::shipped::open(path).ok()?;
    let length = file.size();
    let ends = checksums(texture.size);
    let has = |there: &u32| (whole_from(*there) + ends) as u64 == length;
    let size = level_sizes(texture.size).find(has)?.min(largest);
    let mut bytes = vec![0; whole_from(size) + ends];
    file.read_at(length - bytes.len() as u64, &mut bytes).ok()?;
    let levels = levels_of(&bytes, texture.kind, texture.size, size);
    if levels.is_none() {
        crate::core::log_warning!("{} is damaged. It is made again.", path.display());
    }
    levels
}

/// `texture` has to be `Rgba8`. It may have its largest levels alone.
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

/// Rows of blocks that one thread packs at a time.
const BAND: usize = 16;

/// Makes the blocks of a part of one level again, `[x0, y0, x1, y1]` in pixels, with all four channels and an alpha
/// of 255. `data` is the whole level, and `out` are its blocks.
pub fn pack_opaque_part(size: u32, data: &[u8], [x0, y0, x1, y1]: [u32; 4], out: &mut [u8]) {
    let settings = if size > SMALL { bc7::opaque_ultra_fast_settings() } else { bc7::opaque_fast_settings() };
    if size < 4 {
        let (side, data) = whole::<4>(size, data);
        out.copy_from_slice(&bc7::compress_blocks(
            &settings,
            &RgbaSurface { data: &data, width: side, height: side, stride: side * 4 },
        ));
        return;
    }
    let (x0, y0, x1, y1) = (x0 / 4, y0 / 4, x1.div_ceil(4), y1.div_ceil(4));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let (across, stride, line) = ((x1 - x0) as usize, size as usize * 4, size as usize / 4 * 16);
    // The first stroke on a ground waits for all of its mask.
    let is_much = across * (y1 - y0) as usize >= 4096;
    let mut bands: Vec<_> = out[y0 as usize * line..y1 as usize * line].chunks_mut(BAND * line).enumerate().collect();
    crate::threads::on_each(&mut bands, is_much, |(number, rows)| {
        let (first, high) = (y0 as usize + *number * BAND, rows.len() / line);
        let mut part = Vec::with_capacity(across * 16 * high * 4);
        for row in data.chunks_exact(stride).skip(first * 4).take(high * 4) {
            part.extend_from_slice(&row[x0 as usize * 16..x1 as usize * 16]);
        }
        let surface = RgbaSurface { data: &part, width: (x1 - x0) * 4, height: high as u32 * 4, stride: (x1 - x0) * 16 };
        let made = bc7::compress_blocks(&settings, &surface);
        for (to, from) in rows.chunks_exact_mut(line).zip(made.chunks_exact(across * 16)) {
            to[x0 as usize * 16..x1 as usize * 16].copy_from_slice(from);
        }
    });
}

fn four_channels(texture: &CookedTexture) -> Vec<Vec<u8>> {
    // The first start waits for this, and a street has hundreds of textures. The next better settings take 4 to 20
    // times as long. They would bring colours from 53 to 59 dB up to 54 to 61.
    let quick = [bc7::alpha_ultra_fast_settings(), bc7::opaque_ultra_fast_settings()];
    // In the small levels a block has many colours, and they take no time.
    let good = [bc7::alpha_fast_settings(), bc7::opaque_fast_settings()];
    let mips = level_sizes(texture.size).zip(&texture.mips).map(|(size, mip)| {
        // Of a picture with `Lost` in alpha only the largest level is opaque.
        let opaque = mip.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
        let settings = &if size > SMALL { &quick } else { &good }[usize::from(opaque)];
        let (size, data) = whole::<4>(size, mip);
        bc7::compress_blocks(settings, &RgbaSurface { data: &data, width: size, height: size, stride: size * 4 })
    });
    mips.collect()
}
