//! The passes of the post chain, and what the CPU tells them.

use bytemuck::{Pod, Zeroable};
use horizon_graphics::TONE_MAP_WGSL;
use horizon_nanite::gpu::GpuView;
use wgpu::{BindGroupLayoutEntry, ShaderStages, StorageTextureAccess, TextureFormat, TextureViewDimension};

use crate::pass::*;
use crate::resources::HDR_FORMAT;
use crate::shaders::{BLOOM, COMMON, EXPOSURE, GTAO, TAA, TONE_MAP};
use crate::sky::{filtering, texture_smooth};

/// What the passes after lighting share.
const STATE: &str = include_str!("state.wgsl");

pub(super) const CLOSED_FORMAT: TextureFormat = TextureFormat::Rgba8Snorm;
/// `surface_map` in gtao.wgsl.
pub(super) const SURFACE_FORMAT: TextureFormat = TextureFormat::Rg32Uint;
/// `Kept` in gtao.wgsl.
pub(super) const KEPT_FORMAT: TextureFormat = TextureFormat::Rg32Uint;

const C: ShaderStages = ShaderStages::COMPUTE;
const F: ShaderStages = ShaderStages::FRAGMENT;

const fn smooth(binding: u32, stages: ShaderStages) -> BindGroupLayoutEntry {
    texture_smooth(binding, stages, TextureViewDimension::D2)
}
const fn written(binding: u32, format: TextureFormat) -> BindGroupLayoutEntry {
    storage_texture(binding, C, StorageTextureAccess::WriteOnly, format)
}
const fn compute(
    entry: &'static str,
    max_storage: u32,
    shader: &'static [&'static str],
    groups: &'static [&'static [BindGroupLayoutEntry]],
) -> PassDesc {
    PassDesc { entry, also: &[], kind: PassKind::Compute, max_storage, shader, groups }
}

const BLOOM_LEVEL: &[BindGroupLayoutEntry] =
    &[uniform::<PostInputs>(0, C), storage(1, C), smooth(2, C), filtering(3, C), written(5, HDR_FORMAT)];

/// The compute passes by their place in [`PASSES`]. The tone map comes last.
pub(super) const OCCLUSION: usize = 0;
pub(super) const OCCLUSION_SMOOTH: usize = 1;
pub(super) const OCCLUSION_SPREAD: usize = 2;
pub(super) const RESOLVE: usize = 3;
pub(super) const BLOOM_FIRST: usize = 4;
pub(super) const BLOOM_DOWN: usize = 5;
pub(super) const BLOOM_UP: usize = 6;
pub(super) const COUNT: usize = 7;
pub(super) const ADAPT: usize = 8;
pub(super) const DRAW: usize = 9;

pub const PASSES: &[PassDesc] = &[
    compute(
        "cs_gtao",
        6,
        &[COMMON, STATE, GTAO],
        &[&[
            uniform::<GtaoInputs>(0, C),
            uniform::<GpuView>(9, C),
            texture_depth(1, C),
            texture_uint(2, C),
            texture_load(3, C),
            written(4, CLOSED_FORMAT),
            written(5, SURFACE_FORMAT),
        ]],
    ),
    compute(
        "cs_gtao_smooth",
        6,
        &[COMMON, STATE, GTAO],
        &[&[
            uniform::<GtaoInputs>(0, C),
            uniform::<GpuView>(9, C),
            texture_uint(2, C),
            texture_load(6, C),
            texture_uint(7, C),
            texture_uint(10, C),
            written(11, KEPT_FORMAT),
            texture_uint(12, C),
        ]],
    ),
    compute(
        "cs_gtao_spread",
        6,
        &[COMMON, STATE, GTAO],
        &[&[
            uniform::<GtaoInputs>(0, C),
            uniform::<GpuView>(9, C),
            texture_depth(1, C),
            texture_uint(2, C),
            texture_uint(7, C),
            written(8, CLOSED_FORMAT),
            texture_uint(10, C),
        ]],
    ),
    compute(
        "cs_taa",
        4,
        &[COMMON, STATE, TAA],
        &[&[
            uniform::<GpuView>(0, C),
            uniform::<PostInputs>(1, C),
            storage(2, C),
            texture_load(3, C),
            texture_depth(4, C),
            texture_uint(5, C),
            smooth(6, C),
            filtering(7, C),
            written(8, HDR_FORMAT),
            texture_load(9, C),
        ]],
    ),
    compute("cs_bloom_first", 4, &[COMMON, STATE, BLOOM], &[BLOOM_LEVEL]),
    compute("cs_bloom_down", 4, &[COMMON, STATE, BLOOM], &[BLOOM_LEVEL]),
    compute(
        "cs_bloom_up",
        4,
        &[COMMON, STATE, BLOOM],
        &[&[smooth(2, C), filtering(3, C), texture_load(4, C), written(5, HDR_FORMAT)]],
    ),
    compute(
        "cs_exposure",
        4,
        &[COMMON, STATE, EXPOSURE],
        &[&[uniform::<PostInputs>(0, C), storage_mut(1, C), texture_load(2, C)]],
    ),
    compute("cs_exposure_adapt", 4, &[COMMON, STATE, EXPOSURE], &[&[uniform::<PostInputs>(0, C), storage_mut(1, C)]]),
    PassDesc {
        entry: "vs_tone_map",
        also: &["fs_tone_map"],
        kind: PassKind::Draw,
        max_storage: 1,
        shader: &[COMMON, STATE, TONE_MAP_WGSL, TONE_MAP],
        groups: &[&[uniform::<PostInputs>(0, F), storage(1, F), texture_load(2, F), smooth(3, F), filtering(4, F)]],
    },
];

/// `GtaoInputs` in gtao.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(super) struct GtaoInputs {
    pub to_view: [[f32; 4]; 4],
    pub scale: [f32; 2],
    pub radius: f32,
    pub pixels: f32,
    pub far: f32,
    pub most: f32,
    pub keep: u32,
    pub _pad: u32,
}

/// `PostInputs` in state.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(super) struct PostInputs {
    pub seconds: f32,
    pub bias: f32,
    pub automatic: u32,
    pub cut: u32,
    pub keep_history: u32,
    pub stride: u32,
    pub threshold: f32,
    pub bloom_intensity: f32,
    pub curve: u32,
    pub ev100: f32,
    pub memory: u32,
    pub bolt: u32,
    /// The columns of the white balance.
    pub white: [[f32; 4]; 3],
}

/// `Counted` in exposure.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(super) struct Counted {
    pub exposure: f32,
    /// Base 2 logarithms of candela a square metre.
    pub mean: f32,
    pub measured: f32,
    pub known: u32,
    pub bins: [u32; 64],
}
