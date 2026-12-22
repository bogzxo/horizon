//! Brings the pixels of the compute rasteriser into the visibility buffer, with the depth test on. Slot
//! 2G fills it, and adds what S64T and S32 need.

use horizon_nanite::gpu::GpuView;
use wgpu::ShaderStages;

use super::software::Software;
use crate::frame::{FrameContext, Occlusion};
use crate::pass::*;
use crate::resources::Gpu;
use crate::shaders::{COMMON, MERGE};

const F: ShaderStages = ShaderStages::FRAGMENT;

pub const PASSES: &[PassDesc] = &[PassDesc {
    entry: "vs_fullscreen",
    also: &["fs_merge"],
    kind: PassKind::Draw,
    max_storage: 8,
    shader: &[COMMON, MERGE],
    groups: &[&[uniform::<GpuView>(0, F), storage(1, F)]],
}];

pub struct Merge;

impl Merge {
    pub fn new(_gpu: &Gpu) -> Self {
        Self
    }
    pub fn record(&mut self, _ctx: &mut FrameContext<'_>, _pass: Occlusion, _pixels: &Software) {}
}
