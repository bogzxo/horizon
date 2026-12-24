//! The sixteen puffs that smoke is made of: how dense each is at a place, and which way its surface looks there. They are
//! worked out once, when the first particles come, so no file has to come along.

use glam::Vec2;

use crate::resources::Gpu;

/// Puffs to a side of the picture, and pixels to a side of each.
const PUFFS: usize = 4;
const EACH: usize = 128;
pub const SIDE: usize = PUFFS * EACH;
const LEVELS: u32 = 4;

/// Four bytes for each pixel, the largest level first.
pub fn levels() -> Vec<Vec<u8>> {
    let mut dense = vec![0.0f32; SIDE * SIDE];
    for (at, dense) in dense.iter_mut().enumerate() {
        let (x, y) = (at % SIDE, at / SIDE);
        let puff = (y / EACH * PUFFS + x / EACH) as u32;
        let place = Vec2::new((x % EACH) as f32 + 0.5, (y % EACH) as f32 + 0.5) / EACH as f32 * 2.0 - 1.0;
        *dense = density(puff, place);
    }
    let mut whole = Vec::with_capacity(SIDE * SIDE * 4);
    for at in 0..SIDE * SIDE {
        let (x, y) = (at % SIDE, at / SIDE);
        let side = |low: usize, of: usize| (low.max(of / EACH * EACH + 1) - 1, (low + 1).min(of / EACH * EACH + EACH - 1));
        let ((left, right), (up, down)) = (side(x, x), side(y, y));
        // As if it were a hill: a puff bulges where it is dense. Rows go down and the picture's y goes up.
        let slope = Vec2::new(dense[y * SIDE + left] - dense[y * SIDE + right], dense[down * SIDE + x] - dense[up * SIDE + x]);
        let way = slope * EACH as f32 * 0.5 * 0.35;
        let way = way / (1.0 + way.length_squared()).sqrt();
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        whole.extend([byte(dense[at]), byte(way.x * 0.5 + 0.5), byte(way.y * 0.5 + 0.5), 255]);
    }
    let mut levels = vec![whole];
    for level in 1..LEVELS as usize {
        let (large, side) = (&levels[level - 1], SIDE >> level);
        let mean = |at: usize, part: usize| {
            let from = (at / side * 2 * side * 2 + at % side * 2) * 4 + part;
            let four = [0, 4, side * 8, side * 8 + 4].map(|beside| u32::from(large[from + beside]));
            ((four.iter().sum::<u32>() + 2) / 4) as u8
        };
        let small = (0..side * side).flat_map(|at| [0, 1, 2, 3].map(|part| mean(at, part))).collect();
        levels.push(small);
    }
    levels
}

/// From 0 to 1. Nothing is left at the edge.
fn density(puff: u32, at: Vec2) -> f32 {
    let (mut sum, mut weight, mut size) = (0.0, 0.0, 2.2);
    for octave in 0..5 {
        let share = 0.55f32.powi(octave);
        sum += noise(puff * 16 + octave as u32, at * size + 40.0) * share;
        weight += share;
        size *= 2.07;
    }
    let cloud = sum / weight;
    // The noise pushes the edge in and out, so none of them is a disc.
    let radius = at.length() + (cloud - 0.5) * 0.9;
    let body = (1.0 - radius.max(0.0) / 0.92).clamp(0.0, 1.0);
    // The outermost pixels lie half a pixel within the edge.
    let end = ((1.0 - 1.0 / EACH as f32 - at.length()) / 0.12).clamp(0.0, 1.0);
    (body.sqrt() * (0.45 + cloud * 0.9)).min(1.0) * end
}

/// Smooth noise between 0 and 1 (Perlin 2002, of values).
fn noise(seed: u32, at: Vec2) -> f32 {
    let cell = at.floor();
    let t = at - cell;
    let t = t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let value = |x: i32, y: i32| {
        let mut bits = (cell.x as i32 + x) as u32;
        bits = bits.wrapping_mul(0x9e37_79b9) ^ ((cell.y as i32 + y) as u32).wrapping_mul(0x85eb_ca6b) ^ seed.wrapping_mul(0xc2b2_ae35);
        bits = (bits ^ bits >> 15).wrapping_mul(0x2c1b_3c6d);
        bits = (bits ^ bits >> 12).wrapping_mul(0x297a_2d39);
        (bits ^ bits >> 15) as f32 / u32::MAX as f32
    };
    let row = |y: i32| value(0, y) + (value(1, y) - value(0, y)) * t.x;
    row(0) + (row(1) - row(0)) * t.y
}

pub fn texture(gpu: &Gpu) -> wgpu::TextureView {
    let size = wgpu::Extent3d { width: SIDE as u32, height: SIDE as u32, depth_or_array_layers: 1 };
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("puffs of smoke"),
        size,
        mip_level_count: LEVELS,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    for (level, bytes) in levels().iter().enumerate() {
        let side = (SIDE >> level) as u32;
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo { mip_level: level as u32, ..texture.as_image_copy() },
            bytes,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side * 4), rows_per_image: None },
            wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
        );
    }
    texture.create_view(&Default::default())
}

#[test]
fn puffs_end_before_their_edge_and_are_all_different() {
    let levels = levels();
    let dense = |puff: usize, x: usize, y: usize| levels[0][((puff / PUFFS * EACH + y) * SIDE + puff % PUFFS * EACH + x) * 4];
    let mut sums = vec![];
    for puff in 0..PUFFS * PUFFS {
        for along in 0..EACH {
            let edge = [dense(puff, along, 0), dense(puff, along, EACH - 1), dense(puff, 0, along), dense(puff, EACH - 1, along)];
            assert_eq!(edge, [0; 4], "puff {puff} is cut off at its edge");
        }
        let sum: u32 = (0..EACH * EACH).map(|at| u32::from(dense(puff, at % EACH, at / EACH))).sum();
        let mean = sum / (EACH * EACH) as u32;
        assert!((40..170).contains(&mean), "puff {puff} has a mean density of {mean}");
        sums.push(sum);
    }
    sums.sort_unstable();
    sums.dedup();
    assert_eq!(sums.len(), PUFFS * PUFFS);
    assert_eq!(levels.iter().map(Vec::len).collect::<Vec<_>>(), [0, 1, 2, 3].map(|level| (SIDE >> level) * (SIDE >> level) * 4));
}
