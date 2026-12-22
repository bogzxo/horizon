//! Textures in BC7, which take a quarter of the memory. Intel's encoder makes them, once for each texture.
//!
//! The blocks lie next to the cooked PNG with the same name, all levels behind each other, the largest first.

use std::path::PathBuf;

use intel_tex_2::{RgbaSurface, bc7};

use super::cache::{file_failure, mark_used, save};
use super::service::Live;
use super::{CookFailure, TextureFile};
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
    texture.file.with_extension("bc7")
}

/// Takes the blocks from the disk, or makes them from the PNG and leaves them there.
pub fn load(texture: &TextureFile) -> Result<CookedTexture, CookFailure> {
    let file = path(texture);
    let whole: usize = level_sizes(texture.size).map(blocks).sum();
    // The length is all there is to check. The name stands for the content, and a file is written as a whole.
    if mark_used(&file)
        && let Ok(bytes) = std::fs::read(&file)
        && bytes.len() == whole
    {
        let mut rest = &bytes[..];
        let mips = level_sizes(texture.size).map(|size| {
            let (mip, after) = rest.split_at(blocks(size));
            rest = after;
            mip.to_vec()
        });
        return Ok(CookedTexture { format: TextureFormat3D::Bc7, size: texture.size, mips: mips.collect() });
    }
    let made = encode(&texture.load()?);
    let written = save(&file, &Live::default(), |out| {
        made.mips.iter().try_for_each(|mip| out.write_all(mip)).map_err(|e| file_failure(&file, e))
    });
    if let Err(failure) = written {
        // The texture is good all the same. The next start has to make it again.
        crate::core::log_warning!("A texture in BC7 could not be kept: {failure}");
    }
    Ok(made)
}

/// `texture` has to be `Rgba8`.
pub fn encode(texture: &CookedTexture) -> CookedTexture {
    let opaque = texture.mips.first().is_none_or(|mip| mip.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    // The first start waits for this, and a street has hundreds of textures. The next better settings take 4 to 20
    // times as long. They would bring colours from 53 to 59 dB up to 54 to 61, and normals from 43 to 47 up to 49 to 53.
    let quick = if opaque { bc7::opaque_ultra_fast_settings() } else { bc7::alpha_ultra_fast_settings() };
    // In the small levels a block has many colours, and they take no time.
    let good = if opaque { bc7::opaque_fast_settings() } else { bc7::alpha_fast_settings() };
    let mips = level_sizes(texture.size).zip(&texture.mips).map(|(size, mip)| {
        let small;
        let (size, data) = if size >= 4 {
            (size, &mip[..])
        } else {
            // The encoder wants whole blocks. What is past the edge is never read, and repeating it costs nothing.
            let texel = |i: u32| ((i / 4).min(size - 1) * size + (i % 4).min(size - 1)) as usize * 4;
            small = (0..16).flat_map(|i| mip[texel(i)..][..4].to_vec()).collect::<Vec<_>>();
            (4, &small[..])
        };
        let settings = if size > SMALL { &quick } else { &good };
        bc7::compress_blocks(settings, &RgbaSurface { data, width: size, height: size, stride: size * 4 })
    });
    CookedTexture { format: TextureFormat3D::Bc7, size: texture.size, mips: mips.collect() }
}
