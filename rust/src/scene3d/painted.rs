//! A mask of ground while somebody paints it: its pixels with all mips as the renderer's arrays want them. Only the part
//! that has changed is made again.

use crate::components3d::{GroundPaint, PixelRect};
use crate::render3d::CookedTexture;
use crate::render3d::api::TextureFormat3D;

/// The mask as a square picture in one of the renderer's sizes.
pub(super) struct Canvas {
    size: u32,
    /// Four bytes a pixel, the largest first.
    levels: Vec<Vec<u8>>,
    /// The same in BC7, for a device that reads it.
    blocks: Option<Vec<Vec<u8>>>,
}

impl Canvas {
    pub fn new(paint: &GroundPaint, size: u32, bc7: bool) -> Self {
        let sides = || (0..=size.ilog2()).map(|level| (size >> level) as usize);
        let mut canvas = Self {
            size,
            levels: sides().map(|side| vec![255; side * side * 4]).collect(),
            blocks: bc7.then(|| sides().map(|side| vec![0; side.div_ceil(4).pow(2) * 16]).collect()),
        };
        let [x1, y1] = paint.pixels();
        canvas.renew(paint, PixelRect { x0: 0, y0: 0, x1, y1 });
        canvas
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    /// Takes over a part of the mask that has changed.
    pub fn renew(&mut self, paint: &GroundPaint, changed: PixelRect) {
        let of = paint.pixels();
        // One pixel more each way, because pixels in between are mixed.
        let low = |at: u32, of: u32| (u64::from(at.saturating_sub(1)) * u64::from(self.size) / u64::from(of)) as u32;
        let high =
            |at: u32, of: u32| ((u64::from(at + 1) * u64::from(self.size)).div_ceil(of.into()) as u32).min(self.size);
        let (x0, y0) = (low(changed.x0, of[0]), low(changed.y0, of[1]));
        let mut rect = PixelRect { x0, y0, x1: high(changed.x1, of[0]), y1: high(changed.y1, of[1]) };
        let size = self.size as usize;
        for y in rect.y0..rect.y1 {
            let row = &mut self.levels[0][(y as usize * size + rect.x0 as usize) * 4..];
            for (x, to) in (rect.x0..rect.x1).zip(row.as_chunks_mut::<4>().0) {
                *to = if of == [self.size; 2] {
                    paint.data()[y as usize * size + x as usize]
                } else {
                    let place = (glam::Vec2::new(x as f32, y as f32) + 0.5) / self.size as f32 - 0.5;
                    let [_, r, g, b] = paint.at(place * paint.metres()).map(|part| (part * 255.0).round() as u8);
                    [r, g, b, 255]
                };
            }
        }
        self.pack(0, rect);
        for level in 1..self.levels.len() {
            rect = PixelRect { x0: rect.x0 / 2, y0: rect.y0 / 2, x1: rect.x1.div_ceil(2), y1: rect.y1.div_ceil(2) };
            let side = size >> level;
            let (finer, coarser) = self.levels.split_at_mut(level);
            let from = finer[level - 1].as_chunks::<4>().0;
            let to = coarser[0].as_chunks_mut::<4>().0;
            for y in rect.y0 as usize..rect.y1 as usize {
                for x in rect.x0 as usize..rect.x1 as usize {
                    let at = y * 2 * side * 2 + x * 2;
                    let four = [from[at], from[at + 1], from[at + side * 2], from[at + side * 2 + 1]];
                    to[y * side + x] = std::array::from_fn(|channel| {
                        ((four.iter().map(|pixel| u32::from(pixel[channel])).sum::<u32>() + 2) / 4) as u8
                    });
                }
            }
            self.pack(level, rect);
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
    fn pack(&mut self, level: usize, rect: PixelRect) {
        if let Some(blocks) = &mut self.blocks {
            let rect = [rect.x0, rect.y0, rect.x1, rect.y1];
            crate::assets3d::pack_opaque_part(self.size >> level, &self.levels[level], rect, &mut blocks[level]);
        }
    }

    /// Nothing here asks for blocks, because no device of these reads them.
    #[cfg(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))]
    fn pack(&mut self, _: usize, _: PixelRect) {}

    pub fn picture(&self) -> CookedTexture {
        let (format, mips) = match &self.blocks {
            Some(blocks) => (TextureFormat3D::Bc7, blocks),
            None => (TextureFormat3D::Rgba8, &self.levels),
        };
        CookedTexture { format, size: self.size, mips: mips.clone() }
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec2;

    use super::*;
    use crate::components3d::GroundPart3D;

    #[test]
    fn a_stroke_gives_the_same_as_a_new_canvas() {
        for (pixels, bc7) in [([512, 512], false), ([512, 512], true), ([300, 700], false)] {
            let mut paint = GroundPaint::new(pixels, Vec2::new(20.0, 30.0));
            let mut canvas = Canvas::new(&paint, 512, bc7);
            for (at, layer) in [(0.0, GroundPart3D::Red), (-9.9, GroundPart3D::Green), (3.3, GroundPart3D::Blue)] {
                let changed = paint.dab(Vec2::splat(at), 1.3, layer, 1.0, 0.8).unwrap();
                canvas.renew(&paint, changed);
            }
            let (now, new) = (canvas.picture(), Canvas::new(&paint, 512, bc7).picture());
            assert!(now.mips == new.mips, "{pixels:?} {bc7}");
            assert_eq!(now.mips.len(), 10);
            if pixels == [512, 512] && !bc7 {
                assert_eq!(now.mips[0].as_chunks::<4>().0, paint.data());
            }
        }
    }
}
