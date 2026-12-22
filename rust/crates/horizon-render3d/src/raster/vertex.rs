//! Tier 2: vertex pulling with `draw_indirect`. Slot 1E fills it.

use horizon_nanite::gpu::{GpuRasterParams, GpuView};
use wgpu::ShaderStages;

use crate::pass::*;
use crate::raster::geometry_bindings;
use crate::shaders::{COMMON, GEOMETRY, RASTER};

const V: ShaderStages = ShaderStages::VERTEX;

pub const PASSES: &[PassDesc] = &[PassDesc {
    entry: "vs_visibility",
    also: &["fs_visibility"],
    kind: PassKind::IndirectDraw,
    max_storage: 7,
    shader: &[COMMON, GEOMETRY, RASTER],
    groups: &[&[uniform::<GpuView>(0, V), uniform_offset::<GpuRasterParams>(1, V)], &geometry_bindings(V, V)],
}];
