//! Instance, node and cluster culling, indirect arguments and the HZB (plan sections 5.2 to 5.4). Slot 1D
//! fills it.

use horizon_nanite::gpu::{GpuCullParams, GpuView};
use wgpu::{BindGroupLayoutEntry, ShaderStages, StorageTextureAccess};

use crate::frame::{ArgsStep, FrameContext, Occlusion};
use crate::pass::*;
use crate::resources::{Gpu, HZB_FORMAT};
use crate::shaders::{ARGS, COMMON, CULL, HZB};

const C: ShaderStages = ShaderStages::COMPUTE;
/// The view, the HZB and the pass being recorded.
const VIEW: &[BindGroupLayoutEntry] = &[uniform::<GpuView>(0, C), texture_load(1, C), uniform_offset::<GpuCullParams>(2, C)];

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_instance_cull",
        also: &[],
        // The second pass is dispatched by `GpuFrameArgs::occluded_instances`.
        kind: PassKind::Compute,
        max_storage: 5,
        shader: &[COMMON, CULL],
        groups: &[VIEW, &[storage(0, C), storage(1, C)], &[storage_mut(0, C), storage_mut(2, C), storage_mut(3, C)]],
    },
    PassDesc {
        entry: "cs_node_cull",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 7,
        shader: &[COMMON, CULL],
        groups: &[
            VIEW,
            &[storage(0, C), storage(1, C), storage(2, C)],
            &[storage_mut(0, C), storage_mut(1, C), storage_mut(2, C), storage_mut(3, C)],
        ],
    },
    PassDesc {
        entry: "cs_cluster_cull",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 8,
        shader: &[COMMON, CULL],
        groups: &[
            VIEW,
            &[storage(0, C), storage(3, C), storage_mut(4, C)],
            &[storage_mut(1, C), storage_mut(2, C), storage_mut(4, C), storage_mut(5, C), storage_mut(6, C)],
        ],
    },
    PassDesc {
        entry: "cs_make_args",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 3,
        shader: &[COMMON, ARGS],
        groups: &[&[uniform_offset::<[u32; 4]>(0, C), storage_mut(1, C), storage_mut(2, C), storage_mut(3, C)]],
    },
    PassDesc {
        entry: "cs_hzb_first",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 0,
        shader: &[COMMON, HZB],
        groups: &[&[texture_depth(0, C), storage_texture(2, C, StorageTextureAccess::WriteOnly, HZB_FORMAT)]],
    },
    PassDesc {
        entry: "cs_hzb_next",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 0,
        shader: &[COMMON, HZB],
        groups: &[&[texture_load(1, C), storage_texture(2, C, StorageTextureAccess::WriteOnly, HZB_FORMAT)]],
    },
];

pub struct Cull;

impl Cull {
    pub fn new(_gpu: &Gpu) -> Self {
        Self
    }
    pub fn reset(&mut self, _ctx: &mut FrameContext<'_>) {}
    pub fn instances(&mut self, _ctx: &mut FrameContext<'_>, _pass: Occlusion) {}
    pub fn nodes(&mut self, _ctx: &mut FrameContext<'_>, _pass: Occlusion) {}
    pub fn make_args(&mut self, _ctx: &mut FrameContext<'_>, _step: ArgsStep) {}
    pub fn clusters(&mut self, _ctx: &mut FrameContext<'_>, _pass: Occlusion) {}
    pub fn hzb(&mut self, _ctx: &mut FrameContext<'_>, _pass: Occlusion) {}
}
