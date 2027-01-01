//! The passes of the post chain, and what the CPU tells them.

use bytemuck::{Pod, Zeroable};
use horizon_graphics::TONE_MAP_WGSL;
use horizon_nanite::gpu::GpuView;
use horizon_gpu::{
    BindGroupLayoutEntry, BindingType, ShaderStages, StorageTextureAccess, TextureFormat, TextureSampleType, TextureViewDimension,
};

use crate::pass::*;
use crate::resources::HDR_FORMAT;
use crate::shaders::{BLOOM, COMMON, EXPOSURE, GTAO, TAA, TONE_MAP};
use crate::sky::{filtering, texture_smooth};

/// What the passes after lighting share.
const STATE: &str = include_str!("state.wgsl");
const DITHER: &str = include_str!("dither.wgsl");
/// Which pixels the exposure looks at.
const ALL_COUNT: &str = "@group(0) @binding(4) var depth: texture_depth_2d;\nfn counts(pixel: vec2<u32>) -> bool { return true; }\n";
const LIT_COUNT: &str = "fn counts(pixel: vec2<u32>) -> bool { return !is_shown(pixel); }\n";
const IS_SHOWN: &str = include_str!("is_shown.wgsl");
const LOOK_STEPS: &str = include_str!("look_steps.wgsl");
const LENS: &str = include_str!("lens.wgsl");
const FOCUS: &[&str] = &[COMMON, STATE, LENS, include_str!("focus.wgsl")];
const BLUR: &[&str] = &[COMMON, STATE, LENS, include_str!("blur.wgsl")];

pub(super) const CLOSED_FORMAT: TextureFormat = TextureFormat::Rgba8Snorm;
/// `surface_map` in gtao.wgsl.
pub(super) const SURFACE_FORMAT: TextureFormat = TextureFormat::Rg32Uint;
/// `Kept` in gtao.wgsl.
pub(super) const KEPT_FORMAT: TextureFormat = TextureFormat::Rg32Uint;
/// Two halves, as in `pack2x16float`.
pub(super) const PAIR_FORMAT: TextureFormat = TextureFormat::R32Uint;

const C: ShaderStages = ShaderStages::COMPUTE;
const F: ShaderStages = ShaderStages::FRAGMENT;

const fn smooth(binding: u32, stages: ShaderStages) -> BindGroupLayoutEntry {
    texture_smooth(binding, stages, TextureViewDimension::D2)
}
const fn written(binding: u32, format: TextureFormat) -> BindGroupLayoutEntry {
    storage_texture(binding, C, StorageTextureAccess::WriteOnly, format)
}
/// `texture_3d<f32>` that is only loaded.
const fn cube(binding: u32, stages: ShaderStages) -> BindGroupLayoutEntry {
    texture(binding, stages, TextureSampleType::Float { filterable: false }, TextureViewDimension::D3)
}
const fn written_cube(binding: u32) -> BindGroupLayoutEntry {
    let ty = BindingType::StorageTexture {
        access: StorageTextureAccess::WriteOnly,
        format: HDR_FORMAT,
        view_dimension: TextureViewDimension::D3,
    };
    BindGroupLayoutEntry { binding, visibility: C, ty, count: None }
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

/// By their place in [`PASSES`]. Those up to the tone map are made with [`Post`](super::Post), and the ones after it when a view
/// first has a look or a lens.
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
pub(super) const LOOK: usize = 10;
pub(super) const SEEN: usize = 11;
/// The first of the three for depth of field and then the two for motion blur.
pub(super) const LENS_FIRST: usize = 12;
pub(super) const COUNT_LIT: usize = 17;
pub(super) const SHOWN: usize = 18;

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
            texture_load(10, C),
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
        &[COMMON, STATE, ALL_COUNT, EXPOSURE],
        &[&[uniform::<PostInputs>(0, C), storage_mut(1, C), texture_load(2, C), texture_depth(4, C)]],
    ),
    compute("cs_exposure_adapt", 4, &[COMMON, STATE, ALL_COUNT, EXPOSURE], &[&[uniform::<PostInputs>(0, C), storage_mut(1, C)]]),
    PassDesc {
        entry: "vs_tone_map",
        also: &["fs_tone_map"],
        kind: PassKind::Draw,
        max_storage: 1,
        shader: &[COMMON, STATE, TONE_MAP_WGSL, DITHER, TONE_MAP],
        groups: &[&[uniform::<PostInputs>(0, F), storage(1, F), texture_load(2, F), smooth(3, F), filtering(4, F)]],
    },
    compute(
        "cs_look",
        0,
        &[COMMON, STATE, TONE_MAP_WGSL, LOOK_STEPS, include_str!("look.wgsl")],
        &[&[uniform::<Look>(0, C), cube(1, C), cube(2, C), written_cube(3)]],
    ),
    PassDesc {
        entry: "vs_seen",
        also: &["fs_seen"],
        kind: PassKind::Draw,
        max_storage: 1,
        shader: &[COMMON, STATE, TONE_MAP_WGSL, LOOK_STEPS, DITHER, include_str!("seen.wgsl")],
        groups: &[&[
            uniform::<PostInputs>(0, F),
            storage(1, F),
            smooth(2, F),
            smooth(3, F),
            filtering(4, F),
            uniform::<Seen>(5, F),
            texture_smooth(6, F, TextureViewDimension::D3),
            smooth(7, F),
        ]],
    },
    compute(
        "cs_focus_half",
        1,
        FOCUS,
        &[&[
            uniform::<GpuView>(0, C),
            uniform::<LensInputs>(1, C),
            texture_load(2, C),
            texture_depth(3, C),
            written(9, HDR_FORMAT),
            written(11, PAIR_FORMAT),
            storage(12, C),
            written(13, HDR_FORMAT),
            written(14, HDR_FORMAT),
        ]],
    ),
    compute(
        "cs_focus_gather",
        0,
        FOCUS,
        &[&[
            uniform::<LensInputs>(1, C),
            filtering(4, C),
            smooth(5, C),
            texture_uint(6, C),
            written(9, HDR_FORMAT),
            written(10, HDR_FORMAT),
        ]],
    ),
    compute(
        "cs_focus_lay",
        0,
        FOCUS,
        &[&[
            uniform::<GpuView>(0, C),
            uniform::<LensInputs>(1, C),
            texture_load(2, C),
            texture_depth(3, C),
            filtering(4, C),
            smooth(7, C),
            smooth(8, C),
            written(9, HDR_FORMAT),
        ]],
    ),
    compute(
        "cs_blur_tiles",
        0,
        BLUR,
        &[&[uniform::<GpuView>(0, C), uniform::<LensInputs>(1, C), texture_uint(5, C), written(11, PAIR_FORMAT)]],
    ),
    compute(
        "cs_blur",
        0,
        BLUR,
        &[&[
            uniform::<GpuView>(0, C),
            uniform::<LensInputs>(1, C),
            texture_load(2, C),
            texture_depth(3, C),
            texture_uint(5, C),
            texture_uint(6, C),
            written(9, HDR_FORMAT),
        ]],
    ),
    compute(
        "cs_exposure",
        4,
        &[COMMON, STATE, IS_SHOWN, LIT_COUNT, EXPOSURE],
        &[&[uniform::<PostInputs>(0, C), storage_mut(1, C), texture_load(2, C), texture_load(3, C), texture_depth(4, C)]],
    ),
    PassDesc {
        entry: "vs_shown",
        also: &["fs_shown"],
        kind: PassKind::Draw,
        max_storage: 1,
        shader: &[COMMON, STATE, TONE_MAP_WGSL, IS_SHOWN, include_str!("shown.wgsl")],
        groups: &[&[uniform::<PostInputs>(0, F), storage(1, F), texture_load(2, F), texture_load(3, F), texture_depth(4, F)]],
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
    pub ray_reach: f32,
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
    pub ignored: f32,
    /// The columns of the white balance.
    pub white: [[f32; 4]; 3],
    pub to_brighter: f32,
    pub to_darker: f32,
    pub glow_taken: f32,
    pub bolt: u32,
    pub hair: [u32; 4],
}

/// `Look` in look.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(super) struct Look {
    pub white: [[f32; 4]; 3],
    pub gain: [f32; 3],
    pub saturation: f32,
    pub lift: [f32; 3],
    pub contrast: f32,
    pub power: [f32; 3],
    pub curve: u32,
    pub tables: [LookTable; 2],
}

/// The four numbers in `Look` for each table.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub(super) struct LookTable {
    pub from: [f32; 3],
    pub share: f32,
    pub over: [f32; 3],
    pub pad: f32,
}

/// `Seen` in seen.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(super) struct Seen {
    pub vignette: f32,
    pub aberration: f32,
    pub dirt: f32,
    pub graded: u32,
    pub corner: [f32; 2],
    pub pad: [f32; 2],
}

/// `LensInputs` in lens.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(super) struct LensInputs {
    pub spread: f32,
    pub widest: f32,
    pub focus: f32,
    pub blades: f32,
    pub shutter: f32,
    pub longest: f32,
    pub reach: u32,
    pub frame: u32,
    pub far: f32,
    pub pad: [f32; 3],
}

// By the shaders.
const _: () = assert!(size_of::<PostInputs>() == 128 && size_of::<Look>() == 160);
const _: () = assert!(size_of::<Seen>() == 32 && size_of::<LensInputs>() == 48);

/// `Counted` in exposure.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(super) struct Counted {
    pub exposure: f32,
    /// Base 2 logarithms of candela a square metre.
    pub mean: f32,
    pub measured: f32,
    pub ground_gain: f32,
    pub bins: [u32; 64],
    pub sky: u32,
}
