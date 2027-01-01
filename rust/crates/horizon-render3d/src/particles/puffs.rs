//! The sixteen puffs that smoke is made of: how dense each is at a place, and which way its surface looks there. Beside each is
//! a tongue, for smoke that is drawn out along its way, as flames are: broad behind and pointed ahead. They are worked out once,
//! when the first particles come, so no file has to come along.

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
    let mut tongues = vec![0.0f32; SIDE * SIDE];
    for (at, (dense, tongue)) in dense.iter_mut().zip(&mut tongues).enumerate() {
        let (x, y) = (at % SIDE, at / SIDE);
        let puff = (y / EACH * PUFFS + x / EACH) as u32;
        let place = Vec2::new((x % EACH) as f32 + 0.5, (y % EACH) as f32 + 0.5) / EACH as f32 * 2.0 - 1.0;
        *dense = density(puff, place);
        *tongue = lick(puff, place);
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
        whole.extend([byte(dense[at]), byte(way.x * 0.5 + 0.5), byte(way.y * 0.5 + 0.5), byte(tongues[at])]);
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

/// Noise with ever smaller parts, from 0 to 1.
fn cloud(seed: u32, at: Vec2) -> f32 {
    let (mut sum, mut weight, mut size) = (0.0, 0.0, 2.2);
    for octave in 0..5 {
        let share = 0.55f32.powi(octave);
        sum += noise(seed * 16 + octave as u32, at * size + 40.0) * share;
        weight += share;
        size *= 2.07;
    }
    sum / weight
}

/// How dense a tongue is, from 0 to 1. It goes along y, with its tip where that is 1. Nothing is left at the edge.
fn lick(puff: u32, at: Vec2) -> f32 {
    let up = (at.y + 1.0) * 0.5;
    // It bends to and fro, the more the farther up.
    let bends = |y: f32| noise(200 + puff, Vec2::new(y * 1.4 + 7.0, 0.5));
    let x = at.x - (bends(at.y) - bends(-1.0)) * 0.8 * up;
    let wide = 0.72 * (up / 0.35).min(1.0).sqrt() * (1.0 - ((up - 0.35) / 0.65).max(0.0).powf(1.1)).max(0.0) + 0.001;
    // Drawn out like the tongue, and torn more towards the tip.
    let cloud = cloud(64 + puff, Vec2::new(x * 1.3, at.y * 0.5));
    let body = (1.0 - (x.abs() / wide).powf(1.3) - (cloud - 0.5) * 1.9 * (0.4 + up)).clamp(0.0, 1.0);
    let within = |v: f32| (1.0 - 1.0 / EACH as f32 - v.abs()).max(0.0);
    let end = (within(at.x) / 0.12).min(1.0) * (within(at.y) / 0.1).min(1.0) * (up / 0.25).min(1.0).sqrt();
    (body * (0.45 + cloud * 1.1)).min(1.0) * end
}

/// From 0 to 1. Nothing is left at the edge.
fn density(puff: u32, at: Vec2) -> f32 {
    let cloud = cloud(puff, at);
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

pub fn texture(gpu: &Gpu) -> horizon_gpu::TextureView {
    let size = horizon_gpu::Extent3d { width: SIDE as u32, height: SIDE as u32, depth_or_array_layers: 1 };
    let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
        label: Some("puffs of smoke"),
        size,
        mip_level_count: LEVELS,
        sample_count: 1,
        dimension: horizon_gpu::TextureDimension::D2,
        format: horizon_gpu::TextureFormat::Rgba8Unorm,
        usage: horizon_gpu::TextureUsages::TEXTURE_BINDING | horizon_gpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    for (level, bytes) in levels().iter().enumerate() {
        let side = (SIDE >> level) as u32;
        gpu.queue.write_texture(
            horizon_gpu::TexelCopyTextureInfo { mip_level: level as u32, ..texture.as_image_copy() },
            bytes,
            horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side * 4), rows_per_image: None },
            horizon_gpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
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

#[test]
fn tongues_are_pointed_ahead_and_end_before_their_edge() {
    let whole = &levels()[0];
    for puff in 0..PUFFS * PUFFS {
        let dense = |x: usize, y: usize| whole[((puff / PUFFS * EACH + y) * SIDE + puff % PUFFS * EACH + x) * 4 + 3];
        for along in 0..EACH {
            let edge = [dense(along, 0), dense(along, EACH - 1), dense(0, along), dense(EACH - 1, along)];
            assert_eq!(edge, [0; 4], "tongue {puff} is cut off at its edge");
        }
        // Pixels of a row that show at the birth of a particle. The rows go on along its way.
        let wide = |y: usize| (0..EACH).filter(|x| dense(*x, y) > 30).count();
        let [behind, ahead] = [EACH * 3 / 10, EACH * 9 / 10].map(wide);
        assert!(behind > EACH / 4 && ahead < behind / 2, "tongue {puff} is {behind} pixels wide and {ahead} at its tip");
    }
}
