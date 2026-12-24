//! The file of a texture in blocks: its levels behind each other, the largest first, and at the end a checksum for each
//! level, also for those that aren't there. So one range from the end brings everything up to a size.

use super::TextureKind;
use super::key::{BC5, BC7, checksum};
use crate::render3d::api::{CookedTexture, TextureFormat3D};

pub fn blocks(size: u32) -> usize {
    size.div_ceil(4).pow(2) as usize * 16
}

pub fn level_sizes(size: u32) -> impl Iterator<Item = u32> {
    (0..=size.ilog2()).map(move |level| size >> level)
}

/// Bytes of the levels from this one on.
pub fn whole_from(size: u32) -> usize {
    level_sizes(size).map(blocks).sum()
}

/// Bytes of the checksums at the end of a file.
pub fn checksums(size: u32) -> usize {
    level_sizes(size).count() * 8
}

/// What the name of the file ends with.
pub fn ending(kind: TextureKind) -> &'static str {
    if kind == TextureKind::Normal { BC5 } else { BC7 }
}

pub fn format(kind: TextureKind) -> TextureFormat3D {
    if kind == TextureKind::Normal { TextureFormat3D::Bc5 } else { TextureFormat3D::Bc7 }
}

/// The same texture without blocks, for a device that can't read them. Of a normal map only red and green count.
#[cfg(any(test, target_arch = "wasm32"))]
pub fn unpacked(texture: &CookedTexture) -> CookedTexture {
    let level = |(size, mip): (u32, &Vec<u8>)| {
        let (side, row) = (size as usize, size as usize * 4);
        let mut texels = vec![0; side * row];
        for (at, block) in mip.as_chunks::<16>().0.iter().enumerate() {
            let mut four = [0; 64];
            if texture.format == TextureFormat3D::Bc5 {
                let mut two = [0; 32];
                bcdec_rs::bc5(block, &mut two, 8, false);
                let pairs = two.as_chunks::<2>().0.iter().zip(four.as_chunks_mut::<4>().0);
                pairs.for_each(|([r, g], to)| *to = [*r, *g, 255, 255]);
            } else {
                bcdec_rs::bc7(block, &mut four, 16);
            }
            let across = side.div_ceil(4);
            let (x, y) = (at % across * 16, at / across * 4);
            // The smallest levels are smaller than a block.
            for (line, from) in four.chunks_exact(16).enumerate().take(side.min(4)) {
                let to = (y + line) * row + x;
                texels[to..to + row.min(16)].copy_from_slice(&from[..row.min(16)]);
            }
        }
        texels
    };
    let mips = level_sizes(texture.size).zip(&texture.mips).map(level).collect();
    CookedTexture { format: TextureFormat3D::Rgba8, size: texture.size, mips }
}

/// The levels from `size` on, out of the end of a file whose texture has `whole` pixels each way. `None` if one of them
/// isn't what was written.
pub fn levels_of(end: &[u8], kind: TextureKind, whole: u32, size: u32) -> Option<CookedTexture> {
    let end = end.get(end.len().checked_sub(whole_from(size) + checksums(whole))?..)?;
    let (mut rest, ends) = end.split_at(whole_from(size));
    let ends = ends.as_chunks::<8>().0;
    let mips = level_sizes(size).zip(&ends[ends.len() - level_sizes(size).count()..]).map(|(size, end)| {
        let (mip, after) = rest.split_at(blocks(size));
        rest = after;
        (checksum(mip) == *end).then(|| mip.to_vec())
    });
    Some(CookedTexture { format: format(kind), size, mips: mips.collect::<Option<_>>()? })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::assets3d::blocks::encode;

    /// A gradient, so that every texel has a place it belongs to.
    fn gradient(size: u32) -> CookedTexture {
        let level = |size: u32| {
            let at = |i: u32| (i * 255 / size.max(2)) as u8;
            (0..size * size).flat_map(|i| [at(i % size), at(i / size), 90, 255]).collect()
        };
        CookedTexture { format: TextureFormat3D::Rgba8, size, mips: level_sizes(size).map(level).collect() }
    }

    #[test]
    fn a_texture_without_its_blocks_is_the_one_they_were_made_of() {
        let plain = gradient(64);
        for (kind, channels) in [(TextureKind::Color, 4), (TextureKind::Normal, 2)] {
            let back = unpacked(&encode(&plain, kind));
            assert_eq!((back.format, back.size, back.mips.len()), (TextureFormat3D::Rgba8, 64, plain.mips.len()));
            for (level, (a, b)) in plain.mips.iter().zip(&back.mips).enumerate() {
                assert_eq!(a.len(), b.len(), "level {level}");
                let texels = a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0);
                let worst = texels.flat_map(|(a, b)| (0..channels).map(|c| a[c].abs_diff(b[c]))).max();
                // Blocks are less exact where it gets steeper, but never by as much as a texel in the wrong place.
                let step = 255 / (64 >> level);
                assert!(worst < Some(12 + step / 2), "{kind:?}, level {level} is off by {worst:?}");
            }
        }
    }

    #[test]
    fn the_end_of_a_file_brings_the_levels_up_to_a_size() {
        let made = encode(&gradient(64), TextureKind::Color);
        let ends: Vec<u8> = made.mips.iter().flat_map(|mip| checksum(mip)).collect();
        let file = [made.mips.concat(), ends].concat();
        assert_eq!(file.len(), whole_from(64) + checksums(64));
        for size in [64, 16, 1] {
            let end = &file[file.len() - whole_from(size) - checksums(64)..];
            let levels = levels_of(end, TextureKind::Color, 64, size).unwrap();
            let from = made.mips.len() - levels.mips.len();
            assert!(levels.size == size && levels.mips == made.mips[from..]);
            assert!(levels_of(&end[1..], TextureKind::Color, 64, size).is_none(), "a part is missing");
            let mut damaged = end.to_vec();
            damaged[3] ^= 1;
            assert!(levels_of(&damaged, TextureKind::Color, 64, size).is_none());
        }
    }
}
