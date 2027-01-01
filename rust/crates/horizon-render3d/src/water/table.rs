//! The waves of a water as the picture reads them, with the slopes and all levels.

use glam::{Vec2, Vec3};
use half::f16;
use horizon_nature::{POINTS, WaveTable};

use crate::resources::Gpu;

/// Down to a single texel.
pub const LEVELS: usize = 7;

/// What the picture needs to know of each point, level after level: how far it is moved, and its slope along x and z, the mean of
/// its square and how the surface bends.
pub struct Baked {
    pub moved: Vec<Vec<[f32; 4]>>,
    pub slopes: Vec<Vec<[f32; 4]>>,
}

fn at(x: usize, z: usize) -> usize {
    (z % POINTS) * POINTS + x % POINTS
}

/// The mean of four texels each, down to one.
fn levels(first: Vec<[f32; 4]>) -> Vec<Vec<[f32; 4]>> {
    let mut all = vec![first];
    for level in 1..LEVELS {
        let side = POINTS >> level;
        let larger = &all[level - 1];
        let mean = |i: usize| {
            let (x, z) = (i % side * 2, i / side * 2);
            let four = [(x, z), (x + 1, z), (x, z + 1), (x + 1, z + 1)].map(|(x, z)| larger[z * side * 2 + x]);
            std::array::from_fn(|channel| four.iter().map(|texel| texel[channel]).sum::<f32>() * 0.25)
        };
        let next = (0..side * side).map(mean).collect();
        all.push(next);
    }
    all
}

pub fn bake(table: &WaveTable, share: f32) -> Baked {
    let step = table.metres / POINTS as f32;
    let points: Vec<_> = (0..POINTS * POINTS).map(|i| table.point(i, share)).collect();
    let slope = |i: usize| {
        let (x, z) = (i % POINTS, i / POINTS);
        let [left, right] = [points[at(x + POINTS - 1, z)], points[at(x + 1, z)]];
        let [back, front] = [points[at(x, z + POINTS - 1)], points[at(x, z + 1)]];
        // Two ways along the moved surface. What is at right angles to both is its normal.
        let along = Vec3::new(2.0 * step, 0.0, 0.0) + right - left;
        let across = Vec3::new(0.0, 0.0, 2.0 * step) + front - back;
        let normal = across.cross(along);
        let up = normal.y.max(1.0e-3 * normal.length()).max(f32::MIN_POSITIVE);
        let by = -Vec2::new(normal.x, normal.z) / up;
        let bend = (left.y + right.y + back.y + front.y - 4.0 * points[i].y) / (step * step);
        [by.x, by.y, by.length_squared(), bend]
    };
    let moved = points.iter().map(|point| [point.x, point.y, point.z, 0.0]).collect();
    Baked { moved: levels(moved), slopes: levels((0..POINTS * POINTS).map(slope).collect()) }
}

/// Into two layers of a texture, from `layer` on.
pub fn write(table: &WaveTable, gpu: &Gpu, texture: &horizon_gpu::Texture, layer: u32, share: f32) {
    let baked = bake(table, share);
    for (level, (moved, slopes)) in baked.moved.iter().zip(&baked.slopes).enumerate() {
        let half = |value: f32| f16::from_f32(value).to_bits();
        let texels: Vec<[u16; 4]> = moved.iter().chain(slopes).map(|texel| texel.map(half)).collect();
        let side = (POINTS >> level) as u32;
        gpu.queue.write_texture(
            horizon_gpu::TexelCopyTextureInfo {
                texture,
                mip_level: level as u32,
                origin: horizon_gpu::Origin3d { x: 0, y: 0, z: layer },
                aspect: horizon_gpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&texels),
            horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side * 8), rows_per_image: Some(side) },
            horizon_gpu::Extent3d { width: side, height: side, depth_or_array_layers: 2 },
        );
    }
}
