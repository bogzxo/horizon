//! The pixel-art lighting path of the C# `DeferredRenderer2D`, `LightCells.cs` and
//! `shaders/lighting/light_cells.slang`: with a lighting pixel size set, the lights and the
//! ambient occlusion are worked out once per cell of a grid pinned to the world, over what the
//! camera sees, and the lit pass reads the cell its pixel is in, instead of every pixel of the
//! screen marching the same shadows to the same lights.
//!
//! This module holds what is plain arithmetic: which frames build the grid, where the grid is,
//! what it may cost, and the half float packing of the signed distance fields the shader reads.
//! The passes themselves live in `RendererLight2D`.

use glam::Vec2;
use horizon_core::Rect;

/// C# `DeferredRenderer2D.ShouldBuildLightCells`: cells are built when a lighting pixel size is
/// set, they are not switched off, and there is a light or ambient occlusion to work out.
pub fn should_build_light_cells(
    lighting_pixel_size: f32,
    cells_disabled: bool,
    light_count: usize,
    ao_enabled: bool,
) -> bool {
    lighting_pixel_size > 0.0 && !cells_disabled && (light_count > 0 || ao_enabled)
}

/// Settings of the cell grid of a [`RendererLight2D`](crate::RendererLight2D). The defaults build
/// cells whenever a lighting pixel size is set, within limits that fit every WebGPU device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightCellsOptions {
    /// `false` keeps the per-fragment path even with a lighting pixel size, C# `cellsOff`.
    pub enabled: bool,
    /// The most cells across or up. The device's texture limit applies as well.
    pub max_cells_per_axis: u32,
    /// The most cells in all. Two `Rgba16Float` textures of this many cells are 16 bytes a cell.
    pub max_cells: u64,
}

impl Default for LightCellsOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            max_cells_per_axis: 4096,
            max_cells: 2048 * 2048,
        }
    }
}

/// What the last frame did about its cells, for diagnostics and for the hosts that want to say
/// why a frame was lit per fragment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LightCellsStatus {
    /// No frame yet, or a lighting pixel size of 0, or nothing to light.
    NotRequested,
    /// Switched off by [`LightCellsOptions::enabled`].
    Disabled,
    /// The view is not a finite rectangle, or the grid is empty.
    InvalidView,
    /// The grid would have more cells than the limits allow, the frame is lit per fragment, at
    /// the same pixel size.
    TooLarge { across: u32, up: u32 },
    /// The grid was worked out and read by the lit pass.
    Built {
        /// Where the grid starts in the world, a whole number of cells from the origin.
        origin: Vec2,
        /// Cells across and up that were worked out.
        count: [u32; 2],
        /// The size of the textures that hold them, never smaller than `count`.
        capacity: [u32; 2],
    },
}

/// Where the cells of a frame are: C# `LightCells.Build`. A cell either side of the view, so a
/// camera between two cells still has every cell it shows, and an origin that is a whole number of
/// cells from the world's, so a cell is the same pixel of the art from frame to frame however the
/// camera moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightCellGrid {
    /// The lower corner of the first cell, in world units.
    pub origin: Vec2,
    /// Cells across and up.
    pub count: [u32; 2],
    /// The side of a cell, in world units.
    pub pixel_size: f32,
}

impl LightCellGrid {
    /// The grid over `view` (the minimum corner and the size, whichever way Y goes), `None` for a
    /// lighting pixel size or a view that is not finite, or a view that has no size.
    pub fn for_view(view: Rect, pixel_size: f32) -> Option<Self> {
        if !(pixel_size > 0.0)
            || !pixel_size.is_finite()
            || !(view.x.is_finite()
                && view.y.is_finite()
                && view.width.is_finite()
                && view.height.is_finite())
        {
            return None;
        }
        let (width, height) = (view.width.abs(), view.height.abs());
        if width <= f32::EPSILON || height <= f32::EPSILON {
            return None;
        }
        let min_x = view.x.min(view.x + view.width);
        let min_y = view.y.min(view.y + view.height);
        let left = (min_x / pixel_size).floor() - 1.0;
        let bottom = (min_y / pixel_size).floor() - 1.0;
        let across = ((width / pixel_size).ceil() as u32).saturating_add(3);
        let up = ((height / pixel_size).ceil() as u32).saturating_add(3);
        Some(Self {
            origin: Vec2::new(left, bottom) * pixel_size,
            count: [across, up],
            pixel_size,
        })
    }

    /// The cell a world position is in, which can be outside of the grid.
    pub fn cell_of(&self, position: Vec2) -> [i32; 2] {
        let cell = ((position - self.origin) / self.pixel_size).floor();
        [cell.x as i32, cell.y as i32]
    }

    /// The middle of a cell, where the lights are worked out from.
    pub fn center_of(&self, cell: [u32; 2]) -> Vec2 {
        self.origin + (Vec2::new(cell[0] as f32, cell[1] as f32) + 0.5) * self.pixel_size
    }

    /// How many cells there are.
    pub fn total(&self) -> u64 {
        u64::from(self.count[0]) * u64::from(self.count[1])
    }

    /// Whether the options and the device allow this grid. `device_limit` is
    /// `max_texture_dimension_2d`.
    pub fn fits(&self, options: &LightCellsOptions, device_limit: u32) -> bool {
        let axis = options.max_cells_per_axis.min(device_limit).max(1);
        self.count[0] <= axis && self.count[1] <= axis && self.total() <= options.max_cells
    }
}

/// How big the textures of the cells are after a frame needs `needed` of them, when they are
/// `current` big. They only grow while the need is anywhere near their size, and shrink to the need
/// (with a little room) after `LightCellsOptions`-independent patience, see `SHRINK_AFTER_FRAMES`.
/// `quiet` counts the frames in a row that needed less than a quarter of their area, and is
/// updated here.
pub(crate) fn fit_capacity(
    current: Option<[u32; 2]>,
    needed: [u32; 2],
    quiet: &mut u32,
) -> [u32; 2] {
    let Some(have) = current else {
        *quiet = 0;
        return needed;
    };
    if needed[0] > have[0] || needed[1] > have[1] {
        *quiet = 0;
        return [needed[0].max(have[0]), needed[1].max(have[1])];
    }
    let quarter =
        u64::from(have[0]) * u64::from(have[1]) > 4 * u64::from(needed[0]) * u64::from(needed[1]);
    if quarter {
        *quiet += 1;
        if *quiet >= SHRINK_AFTER_FRAMES {
            *quiet = 0;
            return needed;
        }
    } else {
        *quiet = 0;
    }
    have
}

/// Frames a grid has to need a quarter of its textures before they are made smaller.
pub(crate) const SHRINK_AFTER_FRAMES: u32 = 120;

/// IEEE half float bits of `value`, rounded to nearest even, for `Rg16Float` uploads.
pub(crate) fn f32_to_f16_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32;
    let mantissa = bits & 0x007f_ffff;
    if exponent == 0xff {
        return sign | 0x7c00 | if mantissa != 0 { 0x0200 } else { 0 };
    }
    let e = exponent - 127 + 15;
    if e >= 0x1f {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = mantissa | 0x0080_0000;
        let shift = (14 - e) as u32;
        let half = (m >> shift) as u16;
        let rest = m & ((1u32 << shift) - 1);
        let halfway = 1u32 << (shift - 1);
        let rounded = if rest > halfway || (rest == halfway && half & 1 == 1) {
            half + 1
        } else {
            half
        };
        return sign | rounded;
    }
    let mut half = (((e as u32) << 10) | (mantissa >> 13)) as u16;
    let rest = mantissa & 0x1fff;
    if rest > 0x1000 || (rest == 0x1000 && half & 1 == 1) {
        half += 1;
    }
    sign | half
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_float_packing_is_ieee() {
        for (value, bits) in [
            (0.0f32, 0x0000u16),
            (-0.0, 0x8000),
            (1.0, 0x3c00),
            (-2.0, 0xc000),
            (0.5, 0x3800),
            (65504.0, 0x7bff),
            (65520.0, 0x7c00),
            (1.0e9, 0x7c00),
            (f32::INFINITY, 0x7c00),
            (f32::NEG_INFINITY, 0xfc00),
            (128.25, 0x5802),
            (6.103_515_6e-5, 0x0400),
            (5.960_464_5e-8, 0x0001),
            (1.0e-9, 0x0000),
        ] {
            assert_eq!(f32_to_f16_bits(value), bits, "{value}");
        }
        assert_eq!(f32_to_f16_bits(f32::NAN) & 0x7c00, 0x7c00);
        assert_ne!(f32_to_f16_bits(f32::NAN) & 0x03ff, 0);
        // Round to nearest even: 2049 sits halfway between 2048 and 2050.
        assert_eq!(f32_to_f16_bits(2049.0), f32_to_f16_bits(2048.0));
        assert_eq!(f32_to_f16_bits(2051.0), f32_to_f16_bits(2052.0));
    }

    #[test]
    fn capacity_grows_at_once_and_shrinks_only_after_a_quiet_spell() {
        let mut quiet = 0;
        assert_eq!(fit_capacity(None, [10, 8], &mut quiet), [10, 8]);
        // Needing more in one axis grows that axis and keeps the other.
        assert_eq!(fit_capacity(Some([10, 8]), [12, 6], &mut quiet), [12, 8]);
        // Needing less than the textures, but not under a quarter of them, changes nothing.
        assert_eq!(fit_capacity(Some([12, 8]), [10, 8], &mut quiet), [12, 8]);
        assert_eq!(quiet, 0);
        // Under a quarter of them for long enough shrinks them to the need.
        let mut result = [100, 100];
        for _ in 0..SHRINK_AFTER_FRAMES - 1 {
            result = fit_capacity(Some(result), [10, 10], &mut quiet);
            assert_eq!(result, [100, 100]);
        }
        result = fit_capacity(Some(result), [10, 10], &mut quiet);
        assert_eq!(result, [10, 10]);
        assert_eq!(quiet, 0);
        // A frame that needs more in between starts the wait over.
        let mut quiet = 5;
        assert_eq!(
            fit_capacity(Some([100, 100]), [90, 90], &mut quiet),
            [100, 100]
        );
        assert_eq!(quiet, 0);
    }

    #[test]
    fn grid_is_pinned_to_the_world_and_holds_the_view() {
        let view = Rect::new(10.5, -3.2, 64.0, 36.0);
        let grid = LightCellGrid::for_view(view, 4.0).unwrap();
        // floor(10.5 / 4) - 1 = 1, floor(-3.2 / 4) - 1 = -2, ceil(64 / 4) + 3, ceil(36 / 4) + 3
        assert_eq!(grid.origin, Vec2::new(4.0, -8.0));
        assert_eq!(grid.count, [19, 12]);
        // Moving the view by whole cells moves the grid by the same, by less changes how many
        // cells there are at most.
        let moved =
            LightCellGrid::for_view(Rect::new(10.5 + 8.0, -3.2 - 4.0, 64.0, 36.0), 4.0).unwrap();
        assert_eq!(moved.origin, grid.origin + Vec2::new(8.0, -4.0));
        assert_eq!(moved.count, grid.count);
        for step in 0..40 {
            let x = -50.0 + step as f32 * 3.37;
            let y = 20.0 - step as f32 * 1.91;
            let g = LightCellGrid::for_view(Rect::new(x, y, 33.0, 21.0), 2.5).unwrap();
            // A whole number of cells from the origin of the world.
            assert_eq!((g.origin.x / 2.5).fract(), 0.0);
            assert_eq!((g.origin.y / 2.5).fract(), 0.0);
            // A cell either side of the view.
            assert!(g.origin.x <= x - 2.5 && g.origin.y <= y - 2.5);
            assert!(g.origin.x + g.count[0] as f32 * 2.5 >= x + 33.0 + 2.5);
            assert!(g.origin.y + g.count[1] as f32 * 2.5 >= y + 21.0 + 2.5);
        }
    }

    #[test]
    fn grid_rejects_what_cannot_be_lit() {
        let view = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert!(LightCellGrid::for_view(view, 0.0).is_none());
        assert!(LightCellGrid::for_view(view, -1.0).is_none());
        assert!(LightCellGrid::for_view(view, f32::NAN).is_none());
        assert!(LightCellGrid::for_view(view, f32::INFINITY).is_none());
        assert!(LightCellGrid::for_view(Rect::new(0.0, 0.0, 0.0, 10.0), 1.0).is_none());
        assert!(LightCellGrid::for_view(Rect::new(f32::NAN, 0.0, 5.0, 5.0), 1.0).is_none());
        assert!(LightCellGrid::for_view(Rect::new(0.0, 0.0, f32::INFINITY, 5.0), 1.0).is_none());
        // A view that is drawn with Y down has its minimum corner where the height is negative.
        let flipped = LightCellGrid::for_view(Rect::new(10.0, 40.0, 20.0, -20.0), 5.0).unwrap();
        let upright = LightCellGrid::for_view(Rect::new(10.0, 20.0, 20.0, 20.0), 5.0).unwrap();
        assert_eq!(flipped, upright);
    }

    #[test]
    fn cell_lookup_matches_the_shader() {
        let grid = LightCellGrid::for_view(Rect::new(0.0, 0.0, 16.0, 16.0), 4.0).unwrap();
        // origin (-4, -4), 7 by 7 cells
        assert_eq!(grid.origin, Vec2::new(-4.0, -4.0));
        assert_eq!(grid.count, [7, 7]);
        assert_eq!(grid.cell_of(Vec2::new(0.0, 0.0)), [1, 1]);
        assert_eq!(grid.cell_of(Vec2::new(3.999, 3.999)), [1, 1]);
        assert_eq!(grid.cell_of(Vec2::new(4.0, 4.0)), [2, 2]);
        assert_eq!(grid.cell_of(Vec2::new(-4.0, -4.0)), [0, 0]);
        assert_eq!(grid.cell_of(Vec2::new(-4.5, 0.0)), [-1, 1]);
        assert_eq!(grid.center_of([1, 1]), Vec2::new(2.0, 2.0));
        // Every position of a cell is lit from the middle of it, the same one the shader uses to
        // quantise `(floor(world / cell) + 0.5) * cell`.
        for (x, y) in [(0.3f32, 0.9f32), (3.7, 2.2), (4.01, 7.99)] {
            let p = Vec2::new(x, y);
            let cell = grid.cell_of(p);
            let quantised = ((p / 4.0).floor() + 0.5) * 4.0;
            assert_eq!(grid.center_of([cell[0] as u32, cell[1] as u32]), quantised);
        }
        assert_eq!(grid.total(), 49);
    }

    #[test]
    fn limits_apply_to_both_axes_and_the_total() {
        let options = LightCellsOptions::default();
        let grid = |a: u32, u: u32| LightCellGrid {
            origin: Vec2::ZERO,
            count: [a, u],
            pixel_size: 1.0,
        };
        assert!(grid(2048, 2048).fits(&options, 8192));
        assert!(!grid(2049, 2048).fits(&options, 8192));
        assert!(!grid(4097, 4).fits(&options, 8192));
        assert!(!grid(4096, 4).fits(&options, 2048));
        assert!(grid(100, 100).fits(
            &LightCellsOptions {
                max_cells: 10_000,
                ..options
            },
            8192
        ));
        assert!(!grid(100, 101).fits(
            &LightCellsOptions {
                max_cells: 10_000,
                ..options
            },
            8192
        ));
    }
}
