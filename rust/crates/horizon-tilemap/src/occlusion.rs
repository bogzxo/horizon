//! The CPU half of a tile map's geometry occlusion, `TileMapGeometryOcclusion.cs`.
//!
//! The picture it works out is one byte a cell of the map cut into [`TileMap::shadow_cells_per_tile`]
//! cells a tile each way, row 0 the top of the map. 255 is open air and a darker value is shadowed by
//! the solid cells round it. Sending the picture to the GPU, and keeping it by file and signature,
//! is the renderer's.

use std::collections::HashMap;

use crate::map::TileMap;
use crate::silhouette::SilhouetteMask;

/// What [`TileMap::geometry_occlusion`] comes to: `width * height` bytes, one a cell, row 0 on top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeometryOcclusion {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Averages `count` values of `values` starting at `first`, `stride` apart, over a window of
/// `2 * radius + 1` (the edges see zeros beyond them), in place. `scratch` holds `count` values.
pub fn smear(
    values: &mut [f32],
    first: usize,
    stride: usize,
    count: usize,
    radius: usize,
    scratch: &mut [f32],
) {
    let window = (2 * radius + 1) as f32;
    let mut sum = 0.0f32;
    for i in 0..radius.min(count) {
        sum += values[first + i * stride];
    }

    for i in 0..count {
        if i + radius < count {
            sum += values[first + (i + radius) * stride];
        }
        if i > radius {
            sum -= values[first + (i - radius - 1) * stride];
        }
        scratch[i] = sum / window;
    }

    for i in 0..count {
        values[first + i * stride] = scratch[i];
    }
}

/// The same average down every column at once, row by row so memory is walked in order.
/// `col_sums` holds `width` running sums and is cleared first.
pub fn smear_vertical(
    src: &[f32],
    dst: &mut [f32],
    width: usize,
    height: usize,
    radius: usize,
    window: usize,
    col_sums: &mut [f32],
) {
    col_sums[..width].fill(0.0);
    for y in 0..radius.min(height) {
        let row = &src[y * width..(y + 1) * width];
        for (sum, v) in col_sums.iter_mut().zip(row) {
            *sum += *v;
        }
    }

    let window = window as f32;
    for y in 0..height {
        let add_y = y + radius;
        let dst_row = &mut dst[y * width..(y + 1) * width];

        if add_y < height {
            let add = &src[add_y * width..(add_y + 1) * width];
            for (sum, v) in col_sums.iter_mut().zip(add) {
                *sum += *v;
            }
        }
        if y > radius {
            let rem_y = y - radius - 1;
            let rem = &src[rem_y * width..(rem_y + 1) * width];
            for (sum, v) in col_sums.iter_mut().zip(rem) {
                *sum -= *v;
            }
        }
        for (out, sum) in dst_row.iter_mut().zip(col_sums.iter()) {
            *out = *sum / window;
        }
    }
}

impl TileMap {
    /// Works out the geometry occlusion picture, what darkens the air in the corners of the things
    /// that cast shadows, the way a shadow in a corner falls off. `reach` is how far it reaches in
    /// world units and `strength` how dark it gets (0 to 1). `sample` says whether a texel of a tile
    /// image is filled, see [`Self::shadow_caster_texels_with`]. `None` for a map with no cells.
    pub fn geometry_occlusion<F>(
        &self,
        reach: f32,
        strength: f32,
        sample: F,
    ) -> Option<GeometryOcclusion>
    where
        F: FnMut(&str, f32, f32) -> bool,
    {
        let cells = self.shadow_cells_per_tile().max(1);
        let width = self.width.max(0) as usize * cells as usize;
        let height = self.height.max(0) as usize * cells as usize;
        if width == 0 || height == 0 {
            return None;
        }

        // By the shape of every tile, the air in the corners of a pot's tile is air. Row 0 of the
        // picture is the top of the map, the world has its Y going up.
        let mut solid = vec![false; width * height];
        for (x, y) in self.shadow_caster_texels_with(cells, sample) {
            if x >= 0 && y >= 0 && (x as usize) < width && (y as usize) < height {
                solid[(height - 1 - y as usize) * width + x as usize] = true;
            }
        }

        let mut smeared: Vec<f32> = solid.iter().map(|&s| if s { 1.0 } else { 0.0 }).collect();

        // Twice over with a box half the reach wide is a tent, which falls off the way a shadow in a
        // corner does and is a running sum a row, no matter how far it reaches.
        let cell_world = self.tile_size.x.max(self.tile_size.y) / cells as f32;
        let radius = ((reach * 0.5 / cell_world).round_ties_even() as i64).max(1) as usize;
        let window = 2 * radius + 1;
        let mut scratch = vec![0.0f32; width];
        let mut col_sums = vec![0.0f32; width];
        let mut next = vec![0.0f32; width * height];
        for _ in 0..2 {
            for y in 0..height {
                smear(&mut smeared, y * width, 1, width, radius, &mut scratch);
            }
            smear_vertical(
                &smeared,
                &mut next,
                width,
                height,
                radius,
                window,
                &mut col_sums,
            );
            smeared.copy_from_slice(&next);
        }

        // Up against a flat floor half of what is round a spot is solid, and that is the whole of the
        // strength, a corner has more round it and can't get any darker than that. Inside of something
        // solid there is nothing to say, what is drawn there is a face and marched occlusion looks
        // after those.
        let pixels = solid
            .iter()
            .zip(&smeared)
            .map(|(&solid, &smear)| {
                let open = if solid {
                    1.0
                } else {
                    1.0 - strength * (smear * 2.0).min(1.0)
                };
                (open.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8
            })
            .collect();

        Some(GeometryOcclusion {
            width: width as u32,
            height: height as u32,
            pixels,
        })
    }

    /// [`Self::geometry_occlusion`] sampling `SilhouetteMask`s by image path. An image without a
    /// mask counts as filled, like [`Self::shadow_caster_texels_with_masks`].
    pub fn geometry_occlusion_with_masks(
        &self,
        reach: f32,
        strength: f32,
        masks: &HashMap<String, SilhouetteMask>,
    ) -> Option<GeometryOcclusion> {
        self.geometry_occlusion(reach, strength, |path, x, y| {
            masks.get(path).is_none_or(|m| m.filled_f(x, y))
        })
    }
}
