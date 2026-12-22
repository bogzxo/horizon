//! Tier 1: task and mesh shaders. Slot 1E fills it.

use horizon_nanite::gpu::{GpuRasterParams, GpuView};
use wgpu::ShaderStages;

use crate::pass::*;
use crate::raster::geometry_bindings;
use crate::shaders::{COMMON, ENABLE_MESH_SHADER, GEOMETRY, MESH, RASTER};

const T: ShaderStages = ShaderStages::TASK;
const M: ShaderStages = ShaderStages::MESH;

pub const PASSES: &[PassDesc] = &[PassDesc {
    entry: "ts_visibility",
    also: &["ms_visibility", "fs_visibility_mesh"],
    kind: PassKind::IndirectMeshTasks,
    max_storage: 7,
    shader: &[ENABLE_MESH_SHADER, COMMON, GEOMETRY, RASTER, MESH],
    groups: &[
        &[uniform::<GpuView>(0, M), uniform_offset::<GpuRasterParams>(1, T.union(M))],
        &geometry_bindings(M, T),
    ],
}];
