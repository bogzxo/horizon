//! Low frequency sun shadows from the published terrain and tree cover. The simulation
//! changes only the affected blocks. A frame retains its own snapshot until it is drawn.
use glam::{IVec2, Vec2, Vec3};
use std::collections::HashMap;
use std::sync::Arc;

// A 2048 m block contains 16 by 16 of the smallest streamed cells.
const BLOCK: usize = 64;
pub const SPACING: usize = 32;
const EMPTY: f32 = -1.0e6;
const SIDE: usize = 192;
const STEPS: [usize; 3] = [1, 4, 16];
const HEADER: usize = 4;
const AREA: usize = SIDE * SIDE;
// Keep an unswept copy of the nearest level for rays travelling in other
// directions. Its second plane stores linear canopy colour and cover.
const SURFACE: usize = HEADER + AREA * STEPS.len();
pub(super) const WORDS: u64 = (SURFACE + 2 * AREA) as u64;

#[derive(Default, Clone)]
pub struct SunGround {
    blocks: HashMap<IVec2, Arc<[(f32, u32); BLOCK * BLOCK]>>,
}

impl SunGround {
    /// Replace a square of samples in row order. Its origin is in grid units, not metres.
    /// An empty slice clears an area for which the new cell has no terrain.
    /// Keep the snapshot when a change of detail leaves every sample the same.
    pub fn write(self: &mut Arc<Self>, origin: IVec2, width: usize, heights: &[f32]) {
        let surface: Vec<_> = heights.iter().map(|&y| (y, 0)).collect();
        self.write_surface(origin, width, &surface);
    }

    /// A height together with the canopy reflectance and cover (RGBA8).
    /// Publish both in one snapshot so that a water reflection and its
    /// shadow always use the same cut of the streamed ground.
    pub fn write_surface(self: &mut Arc<Self>, origin: IVec2, width: usize, heights: &[(f32, u32)]) {
        assert!(width > 0 && (heights.is_empty() || width.checked_mul(width) == Some(heights.len())));
        const BLANK: [(f32, u32); BLOCK] = [(EMPTY, 0); BLOCK];
        for row in 0..width {
            let mut x = 0;
            while x < width {
                let p = origin + IVec2::new(x as i32, row as i32);
                let key = p >> BLOCK.trailing_zeros();
                let local = p.as_uvec2() & glam::UVec2::splat(BLOCK as u32 - 1);
                let at = local.y as usize * BLOCK + local.x as usize;
                let n = (BLOCK - local.x as usize).min(width - x);
                let values = if heights.is_empty() { &BLANK[..n] } else { &heights[row * width + x..][..n] };
                let changed = match self.blocks.get(&key) {
                    Some(block) => &block[at..at + n] != values,
                    None => !heights.is_empty(),
                };
                if changed {
                    let blocks = &mut Arc::make_mut(self).blocks;
                    let block = blocks.entry(key).or_insert_with(|| Arc::new([(EMPTY, 0); BLOCK * BLOCK]));
                    Arc::make_mut(block)[at..at + n].copy_from_slice(values);
                }
                x += n;
            }
        }
    }

    fn sample(&self, first: IVec2, step: usize, out: &mut [f32], mut colors: Option<&mut [f32]>) {
        for (row, line) in out.chunks_exact_mut(SIDE).enumerate() {
            let mut x = 0;
            while x < SIDE {
                let p = first + IVec2::new(x as i32, row as i32) * step as i32;
                let local = p.as_uvec2() & glam::UVec2::splat(BLOCK as u32 - 1);
                let n = (BLOCK - local.x as usize).div_ceil(step).min(SIDE - x);
                match self.blocks.get(&(p >> BLOCK.trailing_zeros())) {
                    Some(block) => {
                        let at = local.y as usize * BLOCK + local.x as usize;
                        for (i, value) in line[x..x + n].iter_mut().enumerate() {
                            let (height, color) = block[at + i * step];
                            *value = height;
                            if let Some(rgb) = colors.as_deref_mut() {
                                rgb[row * SIDE + x + i] = f32::from_bits(color);
                            }
                        }
                    }
                    None => {
                        line[x..x + n].fill(EMPTY);
                        if let Some(rgb) = colors.as_deref_mut() {
                            rgb[row * SIDE + x..row * SIDE + x + n].fill(0.0);
                        }
                    }
                }
                x += n;
            }
        }
    }
}

/// At a receiver keep the height of the shadow cast by earlier columns only.
/// The running horizon drops as the sunlight travels. Each scan line shifts
/// by the rounded minor-axis displacement, avoiding repeated interpolation
/// across a narrow ridge. Light travels *along* direction.
fn sweep(map: &mut [f32], direction: Vec3, spacing: f32) {
    let along_x = direction.x.abs() >= direction.z.abs();
    let (major, minor) = if along_x { (direction.x, direction.z) } else { (direction.z, direction.x) };
    if major.abs() < 1.0e-5 || direction.y >= 0.0 {
        map.fill(EMPTY);
        return;
    }
    let fall = -direction.y * spacing / major.abs();
    let drift = minor / major.abs();
    let mut horizon = [EMPTY; SIDE];
    let mut previous = 0;
    for i in 0..SIDE {
        let line = if major > 0.0 { i } else { SIDE - 1 - i };
        let shift = (i as f32 * drift).round() as i32;
        if shift > previous {
            horizon.rotate_right(1);
            horizon[0] = EMPTY;
        } else if shift < previous {
            horizon.rotate_left(1);
            horizon[SIDE - 1] = EMPTY;
        }
        previous = shift;
        for (j, high) in horizon.iter_mut().enumerate() {
            let at = if along_x { j * SIDE + line } else { line * SIDE + j };
            let cast = (*high - fall).max(EMPTY);
            *high = map[at].max(cast);
            map[at] = cast;
        }
    }
}

#[derive(Default)]
pub(super) struct Distant {
    source: Option<Arc<SunGround>>,
    centre: IVec2,
    direction: Vec3,
    data: Vec<f32>,
}

impl Distant {
    /// One upload for all views. The map stays in world space when the camera
    /// moves within a 512 metre square. Static worlds do no work after that.
    pub(super) fn update(&mut self, ctx: &crate::frame::FrameContext<'_>, reset: bool) {
        let Some(ground) = ctx.world.sun_ground.as_ref() else {
            self.source = None;
            return;
        };
        let eye = ctx.world.views.first().unwrap_or(ctx.view).camera.position;
        let centre = (Vec2::new(eye.x, eye.z) / 512.0).round().as_ivec2() * 16;
        let direction = Vec3::from(ctx.world.environment.sun_direction);
        if !reset && self.source.as_ref().is_some_and(|last| Arc::ptr_eq(last, ground))
            && self.centre == centre && self.direction == direction
        {
            return;
        }
        self.source = Some(ground.clone());
        self.centre = centre;
        self.direction = direction;
        self.data.resize(WORDS as usize, 0.0);
        self.data[..2].copy_from_slice(&(centre.as_vec2() * SPACING as f32).to_array());
        self.data[2] = f32::from_bits(SURFACE as u32);
        let (shadow, rest) = self.data.split_at_mut(SURFACE);
        let (top, colors) = rest.split_at_mut(AREA);
        for (step, map) in STEPS.into_iter().zip(shadow[HEADER..].chunks_exact_mut(AREA)) {
            let first = centre - IVec2::splat((SIDE / 2 * step) as i32);
            ground.sample(first, step, map, (step == 1).then_some(&mut *colors));
            if step == 1 {
                top.copy_from_slice(map);
            }
            sweep(map, direction, (step * SPACING) as f32);
        }
        let table = &ctx.scene.shadow_table;
        ctx.gpu.queue.write_buffer(table, table.size() - WORDS * 4, bytemuck::cast_slice(&self.data));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ridge_shades_the_valley_but_not_itself() {
        for axis in [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z] {
            let mut heights = vec![0.0; SIDE * SIDE];
            let at = SIDE * (SIDE / 2) + SIDE / 2;
            heights[at] = 100.0;
            sweep(&mut heights, axis - Vec3::Y, 32.0);
            let stride = axis.x as isize + SIDE as isize * axis.z as isize;
            assert!(heights[at] < 0.0);
            assert_eq!(heights[at.wrapping_add_signed(stride)], 68.0);
            assert_eq!(heights[at.wrapping_add_signed(3 * stride)], 4.0);
            assert!(heights[at.wrapping_add_signed(4 * stride)] < 0.0);
        }
    }

    #[test]
    fn diagonal_shadows_move_one_row_per_column_and_stop_at_the_edge() {
        for (dx, dz) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
            let mut heights = vec![0.0; SIDE * SIDE];
            let row = if dz > 0 { SIDE - 2 } else { 1 };
            let column = SIDE / 2;
            heights[row * SIDE + column] = 100.0;
            sweep(&mut heights, Vec3::new(dx as f32, -1.0, dz as f32), 32.0);
            let next = (row as i32 + dz) as usize * SIDE + (column as i32 + dx) as usize;
            assert_eq!(heights[next], 68.0);
            assert_eq!(heights.iter().filter(|&&h| h > 0.0).count(), 1);
        }
    }

    #[test]
    fn identical_heights_reuse_a_snapshot_and_an_empty_cell_clears_its_shadow() {
        let mut grid = Arc::new(SunGround::default());
        let start = IVec2::splat(-2);
        grid.write(start, 4, &[9.0; 16]);
        let old = grid.clone();
        grid.write(start, 4, &[9.0; 16]);
        assert!(Arc::ptr_eq(&old, &grid));
        grid.write(IVec2::splat(-1), 2, &[]);
        let mut row = [0.0; SIDE];
        grid.sample(IVec2::new(-2, 0), 1, &mut row, None);
        assert_eq!(row[..4], [9.0, EMPTY, EMPTY, 9.0]);
        old.sample(IVec2::new(-2, 0), 1, &mut row, None);
        assert_eq!(row[..4], [9.0; 4]);
    }

    #[test]
    fn a_color_change_updates_the_reflection_without_moving_the_shadow() {
        let mut grid = Arc::new(SunGround::default());
        let start = IVec2::splat(-1);
        let canopy = u32::from_le_bytes([25, 40, 12, 255]);
        grid.write_surface(start, 2, &[(8.0, canopy); 4]);
        let old = grid.clone();
        grid.write_surface(start, 2, &[(8.0, canopy); 4]);
        assert!(Arc::ptr_eq(&grid, &old));
        grid.write_surface(start, 1, &[(8.0, 0)]);
        let mut row = [0.0; SIDE];
        let mut colors = [1.0; SIDE];
        for (map, first) in [(&old, canopy), (&grid, 0)] {
            map.sample(start, 1, &mut row, Some(&mut colors));
            assert_eq!(row[..3], [8.0, 8.0, EMPTY]);
            assert_eq!(colors[..3].iter().map(|x| x.to_bits()).collect::<Vec<_>>(), [first, canopy, 0]);
        }
        grid.write_surface(start, 2, &[]);
        grid.sample(start, 1, &mut row, Some(&mut colors));
        assert_eq!(row[..2], [EMPTY; 2]);
        assert_eq!(colors[..2], [0.0; 2]);
    }

    #[test]
    fn replacing_a_cell_does_not_change_an_older_frame() {
        let mut grid = Arc::new(SunGround::default());
        grid.write(IVec2::splat(-2), 4, &[9.0; 16]);
        let old = grid.clone();
        grid.write(IVec2::splat(-1), 2, &[7.0; 4]);
        let mut row = [0.0; SIDE];
        old.sample(IVec2::splat(-1), 1, &mut row, None);
        assert_eq!(row[..4], [9.0, 9.0, 9.0, EMPTY]);
        grid.sample(IVec2::splat(-1), 1, &mut row, None);
        assert_eq!(row[..4], [7.0, 7.0, 9.0, EMPTY]);
    }
}
