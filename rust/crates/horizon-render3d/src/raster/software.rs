//! The compute rasteriser in its three variants. Slot 2G fills it.

use horizon_nanite::gpu::{GpuRasterParams, GpuView};
use wgpu::{BindGroupLayoutEntry, ShaderStages, StorageTextureAccess, TextureFormat};

use crate::frame::{FrameContext, Occlusion};
use crate::pass::*;
use crate::raster::geometry_bindings;
use crate::resources::Gpu;
use crate::shaders::{COMMON, GEOMETRY, SOFTWARE, SOFTWARE32, SOFTWARE64, SOFTWARE64_TEXTURE};

const C: ShaderStages = ShaderStages::COMPUTE;
const VIEW: &[BindGroupLayoutEntry] = &[uniform::<GpuView>(0, C), uniform_offset::<GpuRasterParams>(1, C)];

const fn variant(shader: &'static [&'static str], groups: &'static [&'static [BindGroupLayoutEntry]]) -> PassDesc {
    PassDesc { entry: "cs_software", also: &[], kind: PassKind::IndirectCompute, max_storage: 8, shader, groups }
}

/// S64, S64T and S32, in this order.
pub const PASSES: &[PassDesc] = &[
    variant(&[COMMON, GEOMETRY, SOFTWARE, SOFTWARE64], &[VIEW, &geometry_bindings(C, C), &[storage_mut(0, C)]]),
    variant(
        &[COMMON, GEOMETRY, SOFTWARE, SOFTWARE64_TEXTURE],
        &[
            VIEW,
            &geometry_bindings(C, C),
            &[storage_texture(0, C, StorageTextureAccess::Atomic, TextureFormat::R64Uint)],
        ],
    ),
    variant(&[COMMON, GEOMETRY, SOFTWARE, SOFTWARE32], &[VIEW, &geometry_bindings(C, C), &[storage_mut(0, C)]]),
];

/// Holds the pixels of each view, which [`Merge`](super::merge::Merge) reads.
pub struct Software;

impl Software {
    pub fn new(_gpu: &Gpu) -> Self {
        Self
    }
    /// Does nothing while `FrameContext::software` is `Off`.
    pub fn record(&mut self, _ctx: &mut FrameContext<'_>, _pass: Occlusion) {}
}
