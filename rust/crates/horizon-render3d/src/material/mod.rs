//! Sorting tiles by shader class, the G-buffer and motion (plan section 6). Slot 2B fills it.

use wgpu::{BindGroupLayoutEntry, ShaderStages};

use crate::frame::FrameContext;
use crate::pass::*;
use crate::resources::Gpu;
use crate::shaders::{CLASSIFY, COMMON, GEOMETRY, PROTOTYPE, RESOLVE, SHADE, TYPES};

const C: ShaderStages = ShaderStages::COMPUTE;
/// Group 1 as `geometry.wgsl` declares it.
const GEOMETRY_GROUP: &[BindGroupLayoutEntry] = &[storage(0, C), storage(1, C), storage(2, C), storage(3, C), storage(4, C)];

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_classify",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 8,
        shader: &[COMMON, TYPES, GEOMETRY, CLASSIFY],
        groups: &[&[texture_uint(1, C)], GEOMETRY_GROUP, &[storage(0, C), storage(1, C), storage_mut(2, C)]],
    },
    PassDesc {
        entry: "cs_shade_standard",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 8,
        shader: &[COMMON, TYPES, GEOMETRY, RESOLVE, PROTOTYPE, SHADE],
        groups: &[],
    },
    PassDesc {
        entry: "cs_shade_prototype",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 8,
        shader: &[COMMON, TYPES, GEOMETRY, RESOLVE, PROTOTYPE, SHADE],
        groups: &[],
    },
    PassDesc {
        entry: "cs_shade_clearcoat",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 8,
        shader: &[COMMON, TYPES, GEOMETRY, RESOLVE, PROTOTYPE, SHADE],
        groups: &[],
    },
    PassDesc {
        entry: "cs_shade_unlit",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 8,
        shader: &[COMMON, TYPES, GEOMETRY, RESOLVE, PROTOTYPE, SHADE],
        groups: &[],
    },
    PassDesc {
        entry: "cs_motion",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 5,
        shader: &[COMMON, TYPES, GEOMETRY, RESOLVE, PROTOTYPE, SHADE],
        groups: &[],
    },
];

pub struct Material;

impl Material {
    pub fn new(_gpu: &Gpu) -> Self {
        Self
    }
    pub fn classify(&mut self, _ctx: &mut FrameContext<'_>) {}
    pub fn shade(&mut self, _ctx: &mut FrameContext<'_>) {}
    pub fn motion(&mut self, _ctx: &mut FrameContext<'_>) {}
}
