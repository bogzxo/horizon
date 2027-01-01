//! Waves that something has made on the water. The tick works them out in tiles, see `Ripples` in horizon-nature, and what floats
//! rides on the same heights. Here the tiles around the first view go into one texture, which all views read.

use glam::{DVec2, IVec2, Vec3};
use half::f16;
use horizon_nature::{RIPPLE_CELL, RIPPLE_SIDE};

use crate::resources::Gpu;

/// Tiles of the square each way, and its cells.
const TILES: i32 = 8;
pub const CELLS: u32 = TILES as u32 * RIPPLE_SIDE as u32;
const TILE: f64 = RIPPLE_SIDE as f64 * RIPPLE_CELL as f64;
const LENGTH: f64 = TILE * TILES as f64;

/// The heights of a tile over the water at rest, one row of cells after the other.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Patch {
    /// Its number along x and z, counted in tiles from the middle of the world.
    pub at: IVec2,
    pub heights: Vec<f32>,
}

/// Where a view finds them, in the uniform of its waters.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Seen {
    pub is_there: bool,
    /// The middle of the square from the camera, in metres.
    pub middle: [f32; 2],
    /// Where the camera is in the texture.
    pub eye: [f32; 2],
}

#[derive(Default)]
pub struct Rings {
    origin: IVec2,
    /// A bit for each tile of the texture that isn't flat.
    filled: u64,
}

fn flat(place: Vec3) -> DVec2 {
    DVec2::new(f64::from(place.x), f64::from(place.z))
}

/// A tile keeps its place in the texture while the square goes along with the camera: the world is laid over it again and again.
fn slot(tile: IVec2) -> usize {
    let at = tile & IVec2::splat(TILES - 1);
    (at.y * TILES + at.x) as usize
}

impl Rings {
    /// What has to be written: the place in the texture, and the heights. Those are added up where two waters lie beside each other.
    fn changes(&mut self, patches: &[Patch], camera: Vec3) -> Vec<(usize, Vec<f32>)> {
        self.origin = (flat(camera) / TILE).round().as_ivec2() - TILES / 2;
        let mut found: Vec<(usize, Vec<f32>)> = vec![];
        for patch in patches {
            let away = patch.at - self.origin;
            if away.min_element() < 0 || away.max_element() >= TILES || patch.heights.len() != RIPPLE_SIDE * RIPPLE_SIDE {
                continue;
            }
            let slot = slot(patch.at);
            match found.iter_mut().find(|(there, _)| *there == slot) {
                Some((_, heights)) => heights.iter_mut().zip(&patch.heights).for_each(|(sum, more)| *sum += more),
                None => found.push((slot, patch.heights.clone())),
            }
        }
        let filled = found.iter().fold(0_u64, |bits, (slot, _)| bits | 1 << slot);
        let gone = self.filled & !filled;
        self.filled = filled;
        found.extend((0..64).filter(|slot| gone >> slot & 1 != 0).map(|slot| (slot, vec![0.0; RIPPLE_SIDE * RIPPLE_SIDE])));
        found
    }

    pub fn write(&mut self, gpu: &Gpu, texture: &horizon_gpu::Texture, patches: &[Patch], camera: Vec3) {
        let side = RIPPLE_SIDE as u32;
        for (slot, heights) in self.changes(patches, camera) {
            let texels: Vec<u16> = heights.iter().map(|height| f16::from_f32(*height).to_bits()).collect();
            let (x, y) = (slot as u32 % TILES as u32 * side, slot as u32 / TILES as u32 * side);
            gpu.queue.write_texture(
                horizon_gpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: horizon_gpu::Origin3d { x, y, z: 0 }, aspect: horizon_gpu::TextureAspect::All },
                bytemuck::cast_slice(&texels),
                horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side * 2), rows_per_image: Some(side) },
                horizon_gpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
            );
        }
    }

    pub fn seen_from(&self, camera: Vec3) -> Seen {
        let middle = (self.origin + TILES / 2).as_dvec2() * TILE - flat(camera);
        let eye = (flat(camera) / LENGTH).fract_gl();
        Seen { is_there: self.filled != 0, middle: middle.as_vec2().into(), eye: eye.as_vec2().into() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch(at: IVec2, height: f32) -> Patch {
        Patch { at, heights: vec![height; RIPPLE_SIDE * RIPPLE_SIDE] }
    }

    /// Wherever the camera is, a place of the world stays on its texel.
    #[test]
    fn a_wave_stays_where_it_is_while_the_camera_goes() {
        let place = DVec2::new(3.3, -2.1);
        let tile = (place / TILE).floor().as_ivec2();
        let mut rings = Rings::default();
        for x in [0.0, 1.0, 7.77, -5.0, 20.0] {
            let camera = Vec3::new(x, 2.0, 0.3);
            let changes = rings.changes(&[patch(tile, 0.1)], camera);
            assert_eq!((changes.len(), changes[0].0), (1, slot(tile)));
            let seen = rings.seen_from(camera);
            let from_camera = place - flat(camera);
            assert!((from_camera - DVec2::from(seen.middle.map(f64::from))).abs().max_element() < LENGTH * 0.5);
            // As water.wgsl does it.
            let texel = (from_camera / LENGTH + DVec2::from(seen.eye.map(f64::from))).fract_gl() * f64::from(CELLS);
            let there = (texel / RIPPLE_SIDE as f64).floor().as_ivec2();
            assert_eq!((there.y * TILES + there.x) as usize, slot(tile), "{texel}");
        }
    }

    #[test]
    fn a_tile_that_goes_leaves_flat_water_and_what_is_far_is_left_out() {
        let mut rings = Rings::default();
        assert!(!rings.seen_from(Vec3::ZERO).is_there);
        let two = [patch(IVec2::ZERO, 0.1), patch(IVec2::ZERO, 0.2), patch(IVec2::new(9, 0), 0.3)];
        let changes = rings.changes(&two, Vec3::ZERO);
        assert!(changes.len() == 1 && (changes[0].1[0] - 0.3).abs() < 1.0e-6, "two waters beside each other");
        assert!(rings.seen_from(Vec3::ZERO).is_there);
        assert_eq!(rings.changes(&[], Vec3::ZERO), [(0, vec![0.0; RIPPLE_SIDE * RIPPLE_SIDE])]);
        assert!(!rings.seen_from(Vec3::ZERO).is_there && rings.changes(&[], Vec3::ZERO).is_empty());
    }
}
