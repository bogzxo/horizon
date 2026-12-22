//! Light masks and deferred lighting (plan section 7.1). Slot 3A fills it.

use horizon_nanite::gpu::GpuFroxelView;
use wgpu::ShaderStages;

use crate::frame::FrameContext;
use crate::pass::*;
use crate::resources::Gpu;
use crate::shaders::{COMMON, LIGHTING, LIGHTS, SHADOW, TYPES};

const C: ShaderStages = ShaderStages::COMPUTE;

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_light_masks",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 2,
        shader: &[COMMON, TYPES, LIGHTS],
        groups: &[&[uniform::<GpuFroxelView>(0, C), storage(1, C), storage_mut(2, C)]],
    },
    PassDesc {
        entry: "cs_lighting",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 6,
        shader: &[COMMON, TYPES, SHADOW, LIGHTING],
        groups: &[],
    },
];

pub struct Light;

impl Light {
    pub fn new(_gpu: &Gpu) -> Self {
        Self
    }
    pub fn masks(&mut self, _ctx: &mut FrameContext<'_>) {}
    /// Reads the inputs other folders leave in `ViewResources` and `SceneResources`.
    pub fn lighting(&mut self, _ctx: &mut FrameContext<'_>) {}
}
