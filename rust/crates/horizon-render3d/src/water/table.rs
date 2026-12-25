//! The waves of a water: a square of 64 x 64 points that repeats, each moved sideways and up.

use glam::{Vec2, Vec3};
use half::f16;

use crate::resources::Gpu;

/// Points of a table each way.
pub const POINTS: usize = 64;
/// Down to a single texel.
pub const LEVELS: usize = 7;

/// Where the points of a surface are in two ticks that follow each other. Physics, scripts and the picture read the same one.
///
/// Point `(x, z)` is number `z * 64 + x`. At rest it lies `x * metres / 64` along x and `z * metres / 64` along z from the middle of the
/// water, in its own axes.
/// The sideways part has to change by less than 0.7 m over each metre, or the surface folds over.
#[derive(Clone, Debug, PartialEq)]
pub struct WaveTable {
    /// Another one when `before` or `now` change.
    pub version: u64,
    /// The length after which it repeats, along x and z.
    pub metres: f32,
    /// How far up or down any point goes at most, in both ticks.
    pub highest: f32,
    /// What is usual for a slope in it, along one axis.
    pub slope: f32,
    pub before: Box<[Vec3]>,
    pub now: Box<[Vec3]>,
}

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

impl WaveTable {
    /// From the points of two ticks.
    pub fn new(version: u64, metres: f32, before: Box<[Vec3]>, now: Box<[Vec3]>) -> Self {
        assert_eq!((before.len(), now.len()), (POINTS * POINTS, POINTS * POINTS), "a table has {POINTS} x {POINTS} points");
        let highest = before.iter().chain(&now).fold(0.0, |most: f32, point| most.max(point.y.abs()));
        let mut table = Self { version, metres, highest, slope: 0.0, before, now };
        let squares: f32 = table.bake(1.0).slopes[0].iter().map(|texel| texel[2]).sum();
        table.slope = (squares / (POINTS * POINTS) as f32 * 0.5).sqrt();
        table
    }

    /// A point between the two ticks.
    fn point(&self, i: usize, share: f32) -> Vec3 {
        self.before[i].lerp(self.now[i], share)
    }

    /// The most by which the sideways part changes over a metre.
    pub fn folds(&self) -> f32 {
        let step = self.metres / POINTS as f32;
        let flat = |v: Vec3| Vec2::new(v.x, v.z);
        let of = |points: &[Vec3], x: usize, z: usize| {
            let here = flat(points[at(x, z)]);
            let along = (flat(points[at(x + 1, z)]) - here) / step;
            let across = (flat(points[at(x, z + 1)]) - here) / step;
            along.length().max(across.length())
        };
        let places = (0..POINTS * POINTS).map(|i| (i % POINTS, i / POINTS));
        places.flat_map(|(x, z)| [of(&self.before, x, z), of(&self.now, x, z)]).fold(0.0, f32::max)
    }

    pub fn bake(&self, share: f32) -> Baked {
        let step = self.metres / POINTS as f32;
        let points: Vec<_> = (0..POINTS * POINTS).map(|i| self.point(i, share)).collect();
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
    pub(super) fn write(&self, gpu: &Gpu, texture: &wgpu::Texture, layer: u32, share: f32) {
        let baked = self.bake(share);
        for (level, (moved, slopes)) in baked.moved.iter().zip(&baked.slopes).enumerate() {
            let half = |value: f32| f16::from_f32(value).to_bits();
            let texels: Vec<[u16; 4]> = moved.iter().chain(slopes).map(|texel| texel.map(half)).collect();
            let side = (POINTS >> level) as u32;
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: layer },
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(&texels),
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side * 8), rows_per_image: Some(side) },
                wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 2 },
            );
        }
    }

    /// The place of a point of the moved surface at rest, and how high the surface is there, between the points as the picture has it.
    /// For whoever asks how high the water is at `place`.
    pub fn at_rest(&self, place: Vec2, share: f32) -> (Vec2, f32) {
        let moved = |q: Vec2| {
            let p = q / self.metres * POINTS as f32;
            let corner = p.floor();
            let f = p - corner;
            let side = POINTS as i64;
            let of = |x: i64, z: i64| {
                let wrap = |v: f32, add: i64| (v as i64 + add).rem_euclid(side) as usize;
                self.point(wrap(corner.y, z) * POINTS + wrap(corner.x, x), share)
            };
            of(0, 0).lerp(of(1, 0), f.x).lerp(of(0, 1).lerp(of(1, 1), f.x), f.y)
        };
        let mut q = place;
        for _ in 0..16 {
            let by = moved(q);
            q = place - Vec2::new(by.x, by.z);
        }
        (q, moved(q).y)
    }
}
