//! Lakes, pools, the sea and rivers.
//!
//! The surface is drawn as nothing but depth, by rings of squares around the camera that follow the table of its waves. Three
//! passes over the tiles of 8 x 8 pixels where it shows do the rest, after everything opaque is lit and has its fog. The first finds
//! how the surface leans and its shadows, the second what it mirrors, and the third what is seen through it, light and foam. A world without water makes nothing
//! of this, no pipeline and no texture.
//!
//! A river isn't level, so it has a mesh of its own along its cuts. It leaves a mark in each pixel that says which piece of it is
//! seen, and the same passes light it then. The ground that it washes over gets darker before that.

mod rings;
mod river;
/// Side in metres of a streamed cell and its stretches of river.
pub const RIVER_CELL: f32 = 128.;
pub use river::ACROSS as RIVER_ACROSS;
mod swell;
mod table;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use bytemuck::{Pod, Zeroable};
use glam::{Quat, Vec2, Vec3, Vec4};
use horizon_nanite::gpu::*;
use horizon_nature::{POINTS, Stretch, WaveTable};
use horizon_gpu::{BindGroupLayoutEntry, BindingResource, ShaderStages, TextureFormat, TextureUsages, TextureViewDimension};

pub use self::rings::Patch;
use self::rings::{CELLS, Rings};
use self::river::{ACROSS, Rivers};
pub use self::swell::swell;
use self::table::LEVELS;
use crate::api::{RenderWorld3D, View3D};
use crate::at_once::{array_at_once, join};
use crate::capture::view_slots;
use crate::frame::FrameContext;
use crate::glass::{ON_TILES, TILE, TILES, TILES_HEAD, brdf_table, make_texture, part, whole};
use crate::inputs::Input;
use crate::late::{First, Late};
use crate::light::{ARRIVING, BRDF, FROXEL_GRID, LightingInputs, RESPONSES};
use crate::pass::*;
use crate::probe::{LOOKUP, TRACE};
use crate::resources::*;
use crate::shaders::{CLEAR, CLOUDS, COMMON, COVER, FOG_LOOK, GI, GUSTS, LIGHTING, SHADOW, TYPES, VOLUMES};
use crate::shadow::{sample_bindings, sample_entries};
use crate::sky::atmosphere::linear_sampler;
use crate::sky::{GpuSkyLight, SKY_LIGHT, bind, filtering, texture_smooth};
use crate::trial::our_module;

/// Visible surfaces and animated wave tables have independent budgets.
pub const MOST_WATERS: usize = 64;
const WAVE_TABLES: usize = 8;
/// Rings of all waters together.
const MOST_RINGS: usize = 512;
/// Squares of a ring each way, and the side of the smallest in metres.
const SQUARES: f32 = 64.0;
/// `STREAKS_LONG` and `STREAKS_AROUND` in land.wgsl.
const STREAKS_LONG: [f64; 2] = [61.0, 23.0];
const STREAKS_AROUND: f64 = 256.0;
/// How fast the streaks go, as a share of the speed of the wind.
const STREAKS_CARRIED: f64 = 0.8;
const SIDE: f32 = 0.25;
const NO_WAVES: u32 = u32::MAX;
const IS_DISC: u32 = 1;
const IS_RIVER: u32 = 2;
const HAS_SHORE: u32 = 4;
/// Signed distance to the dry bank in quarter metres, four samples per word.
pub const SHORE_SIDE: usize = 256;
const SHORE_BYTES: usize = SHORE_SIDE * SHORE_SIDE;
/// The layers after those of the waters have the ripples of all rivers.
const RIPPLES: u32 = 2 * WAVE_TABLES as u32;
/// Metres after which they repeat, and the top of the largest.
const RIPPLES_METRES: f32 = 2.0;
const RIPPLES_HIGHEST: f32 = 0.05;
/// Which piece of which river a pixel shows.
const MARK_FORMAT: TextureFormat = TextureFormat::R32Uint;
/// `Surface` in water.wgsl.
const SURFACE_FORMAT: TextureFormat = TextureFormat::Rgba32Uint;
/// Waves over a river, for whatever asks how high it may be.
const RIVER_HIGHEST: f32 = 0.1;

/// One body of water. Its surface at rest lies level.
#[derive(Clone, Debug)]
pub struct Water {
    /// The middle of the surface at rest.
    pub position: Vec3,
    /// Round the vertical, in radians.
    pub turn: f32,
    /// Length along x, depth, and width along z before the turn.
    pub size: Vec3,
    /// A disc that fills the rectangle, and not the rectangle itself.
    pub is_disc: bool,
    /// Optional sampled shoreline over the local water rectangle, from low x,z to high x,z.
    pub shore: Option<std::sync::Arc<[u32]>>,
    /// The light that deep water sends back, as a share of what falls on it.
    pub color: Vec3,
    /// Metres one can see into it.
    pub clear: f32,
    /// 0 for none at the shore, 1 for as much as there is.
    pub foam: f32,
    /// `None` for a surface without any wave.
    pub waves: Option<std::sync::Arc<WaveTable>>,
    /// How far this frame lies between the two ticks of `waves`, from 0 to 1.
    pub share: f32,
    /// How far the wind has gone since the beginning, along x and z in metres. The ripples go with it.
    pub wind_gone: glam::DVec2,
    /// The cuts of a river from its beginning to its end. `position` and `size` are the box around it then, not turned, and it has no
    /// waves. The renderer knows it again as long as it is the same `Arc`.
    pub river: Option<std::sync::Arc<[Stretch]>>,
}

impl Default for Water {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            turn: 0.0,
            size: Vec3::new(10.0, 2.0, 10.0),
            is_disc: false,
            shore: None,
            color: Vec3::new(0.03, 0.16, 0.14),
            clear: 5.0,
            foam: 1.0,
            waves: None,
            share: 1.0,
            wind_gone: glam::DVec2::ZERO,
            river: None,
        }
    }
}

/// `Water` in waves.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GpuWater {
    place: [f32; 3],
    metres: f32,
    turn: [f32; 2],
    half: [f32; 2],
    taken: [f32; 3],
    depth: f32,
    color: [f32; 3],
    foam: f32,
    lengths: [f32; 2],
    strengths: [f32; 2],
    drifts: [f32; 4],
    table: u32,
    flags: u32,
    highest: f32,
    slope: f32,
    first: u32,
    cuts: u32,
    passed: f32,
    turbulence: f32,
    blend: f32,
    inlet: u32,
    outlet: u32,
    pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GpuWaters {
    count: u32,
    below: u32,
    over: f32,
    has_rings: u32,
    rings_middle: [f32; 2],
    rings_eye: [f32; 2],
    has_rivers: u32,
    clock: f32,
    streaks: [f32; 2],
}

/// `Ring` in draw.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct GpuRing {
    corner: [f32; 2],
    side: f32,
    water: u32,
    hole_from: [f32; 2],
    hole_to: [f32; 2],
}

const C: ShaderStages = ShaderStages::COMPUTE;
const V: ShaderStages = ShaderStages::VERTEX;
const VF: ShaderStages = ShaderStages::VERTEX_FRAGMENT;
const FLAT: TextureViewDimension = TextureViewDimension::D2;
const ARRAY: TextureViewDimension = TextureViewDimension::D2Array;
const WAVES: &str = include_str!("waves.wgsl");
const DRAW: &str = include_str!("draw.wgsl");
const FIND: &str = include_str!("find.wgsl");
const AROUND: &str = include_str!("around.wgsl");
const DROPS: &str = include_str!("drops.wgsl");
const LAND: &str = include_str!("land.wgsl");
const WATER: &str = include_str!("water.wgsl");
const BACK: &str = include_str!("back.wgsl");
const RIVER: &str = include_str!("river.wgsl");
const STREAM: &str = include_str!("stream.wgsl");
const FLOW: &str = include_str!("flow.wgsl");
const SHORE: &str = include_str!("shore.wgsl");
const TABLE_FORMAT: TextureFormat = TextureFormat::Rgba16Float;

const fn written(binding: u32, format: TextureFormat, dimension: TextureViewDimension) -> BindGroupLayoutEntry {
    let BindGroupLayoutEntry { visibility, count, .. } = storage_texture(binding, C, horizon_gpu::StorageTextureAccess::WriteOnly, format);
    let ty = horizon_gpu::BindingType::StorageTexture { access: horizon_gpu::StorageTextureAccess::WriteOnly, format, view_dimension: dimension };
    BindGroupLayoutEntry { binding, visibility, ty, count }
}

const DRAW_STAGE: usize = 0;
const FIND_STAGE: usize = 1;
const AROUND_STAGE: usize = 2;
const LIGHT_STAGE: usize = 3;
const BACK_STAGE: usize = 4;
const RIVER_STAGE: usize = 5;
const SHORE_STAGE: usize = 6;
const SURFACE_STAGE: usize = 7;
const RAYS_STAGE: usize = 8;
/// What lights the water, in this order.
const LIT_BY: [usize; 3] = [SURFACE_STAGE, RAYS_STAGE, LIGHT_STAGE];
/// Corners that the box around a piece of a river and its banks takes.
const BOX: u32 = 36;

/// The last of the three passes that light the water. The first two have the same shader and all but the first group from it.
const LIGHT_PASS: PassDesc = PassDesc {
    entry: "cs_water",
    also: &[],
    kind: PassKind::IndirectCompute,
    max_storage: 7,
    shader: &[
        COMMON, TYPES, SHADOW, FROXEL_GRID, ARRIVING, BRDF, RESPONSES, SKY_LIGHT, CLOUDS, LIGHTING, CLEAR, FOG_LOOK, TRACE, LOOKUP, TILES, ON_TILES,
        WAVES, RIVER, COVER, DROPS, FLOW, GUSTS, LAND, WATER,
    ],
    groups: &[
        &[
            uniform::<GpuView>(0, C),
            uniform::<GpuEnvironment>(1, C),
            uniform::<GpuFroxelView>(2, C),
            uniform::<LightingInputs>(3, C),
            texture_depth(4, C),
            storage(10, C),
            texture_depth(16, C),
            texture_smooth(19, C, FLAT),
            filtering(20, C),
            texture(21, C, horizon_gpu::TextureSampleType::Float { filterable: false }, ARRAY),
            written(23, HDR_FORMAT, FLAT),
            texture_smooth(24, C, TextureViewDimension::D3),
            written(26, MOTION_FORMAT, FLAT),
            storage(27, C),
            texture_smooth(28, C, ARRAY),
            filtering(29, C),
            texture_smooth(32, C, FLAT),
            storage(34, C),
            texture_uint(35, C),
            texture_uint(37, C),
            texture_load(39, C),
        ],
        &[storage(0, C), storage(1, C), texture_smooth(2, C, FLAT), filtering(3, C), uniform::<[GpuLight; MAX_LIGHTS as usize]>(8, C)],
        &[uniform::<GpuSkyLight>(0, C), texture_smooth(1, C, FLAT), texture_smooth(2, C, TextureViewDimension::D3)],
        &sample_bindings(C),
    ],
};

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "vs_water",
        also: &["fs_water"],
        kind: PassKind::Draw,
        max_storage: 2,
        shader: &[COMMON, WAVES, DRAW],
        groups: &[&[
            uniform::<GpuView>(0, V),
            uniform::<[GpuRing; MOST_RINGS]>(1, V),
            storage(2, ShaderStages::FRAGMENT),
            storage(27, V),
            texture_smooth(28, V, ARRAY),
            filtering(29, V),
        ]],
    },
    PassDesc {
        entry: "cs_water_find",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 1,
        shader: &[TILES, FIND],
        groups: &[&[texture_depth(0, C), texture_depth(1, C), storage_mut(2, C), uniform::<[u32; 4]>(27, C)]],
    },
    PassDesc {
        entry: "cs_water_around",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 3,
        shader: &[COMMON, TYPES, SKY_LIGHT, VOLUMES, GI, TILES, ON_TILES, AROUND],
        groups: &[
            &[
                uniform::<GpuView>(0, C),
                texture_depth(1, C),
                uniform::<GpuSkyLight>(2, C),
                written(3, HDR_FORMAT, ARRAY),
                storage(10, C),
                uniform::<[u32; 4]>(27, C),
            ],
            &crate::gi::probe_bindings(C),
        ],
    },
    LIGHT_PASS,
    PassDesc {
        entry: "cs_water_back",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 1,
        shader: &[TILES, ON_TILES, BACK],
        groups: &[&[
            texture_depth(0, C),
            texture_load(1, C),
            written(2, HDR_FORMAT, FLAT),
            texture_depth(3, C),
            storage(10, C),
            uniform::<[u32; 4]>(27, C),
        ]],
    },
    PassDesc {
        entry: "vs_river",
        also: &["fs_river"],
        kind: PassKind::Draw,
        max_storage: 2,
        shader: &[COMMON, WAVES, RIVER, STREAM],
        groups: &[&[uniform::<GpuView>(0, V), storage(27, V), texture_smooth(28, V, ARRAY), filtering(29, V), storage(34, V)]],
    },
    PassDesc {
        entry: "vs_shore",
        also: &["fs_shore"],
        kind: PassKind::Draw,
        max_storage: 2,
        shader: &[COMMON, WAVES, RIVER, SHORE],
        groups: &[&[
            uniform::<GpuView>(0, VF),
            texture_depth(4, ShaderStages::FRAGMENT),
            storage(27, VF),
            texture_smooth(28, VF, ARRAY),
            filtering(29, VF),
            storage(34, VF),
        ]],
    },
    PassDesc {
        entry: "cs_water_surface",
        groups: &[
            &[
                uniform::<GpuView>(0, C),
                uniform::<GpuEnvironment>(1, C),
                uniform::<GpuFroxelView>(2, C),
                uniform::<LightingInputs>(3, C),
                texture_depth(4, C),
                storage(10, C),
                texture_depth(16, C),
                filtering(20, C),
                storage(27, C),
                texture_smooth(28, C, ARRAY),
                filtering(29, C),
                texture_smooth(32, C, FLAT),
                texture_load(33, C),
                storage(34, C),
                texture_uint(35, C),
                written(36, SURFACE_FORMAT, FLAT),
            ],
            LIGHT_PASS.groups[1],
            LIGHT_PASS.groups[2],
            LIGHT_PASS.groups[3],
        ],
        ..LIGHT_PASS
    },
    PassDesc {
        entry: "cs_water_rays",
        groups: &[
            &[
                uniform::<GpuView>(0, C),
                uniform::<GpuEnvironment>(1, C),
                uniform::<GpuFroxelView>(2, C),
                uniform::<LightingInputs>(3, C),
                texture_depth(4, C),
                storage(10, C),
                texture_depth(16, C),
                texture_smooth(19, C, FLAT),
                filtering(20, C),
                texture_load(22, C),
                storage(27, C),
                storage(34, C),
                texture_uint(35, C),
                texture_uint(37, C),
                written(38, HDR_FORMAT, FLAT),
                crate::probe::bindings()[0],
                crate::probe::bindings()[1],
            ],
            LIGHT_PASS.groups[1],
            LIGHT_PASS.groups[2],
            LIGHT_PASS.groups[3],
        ],
        ..LIGHT_PASS
    },
];

/// From the world into the axes of a water, as `into_water` does it.
fn into_water(turn: f32, p: Vec3) -> Vec3 {
    Quat::from_rotation_y(-turn) * p
}

/// The rings that cover a water, smallest first. `eye` is the camera in its axes, from the middle of the surface.
///
/// The corners of a ring lie on lines that the next one has as well, so the two fit together wherever the camera is.
fn rings(water: &Water, number: u32, eye: Vec3, out: &mut Vec<GpuRing>) {
    let half = Vec2::new(water.size.x, water.size.z) * 0.5;
    let mut side = SIDE * (eye.y.abs() / 8.0).max(1.0).log2().floor().exp2();
    let mut hole = [Vec2::splat(f32::MAX); 2];
    while out.len() < MOST_RINGS {
        let middle = (Vec2::new(eye.x, eye.z) / (2.0 * side)).round() * 2.0 * side;
        let reach = Vec2::splat(SQUARES * 0.5 * side);
        let [from, to] = [middle - reach, middle + reach];
        if from.cmplt(half).all() && to.cmpgt(-half).all() {
            out.push(GpuRing { corner: from.into(), side, water: number, hole_from: hole[0].into(), hole_to: hole[1].into() });
        }
        if from.cmple(-half).all() && to.cmpge(half).all() {
            break;
        }
        hole = [from, to];
        side *= 2.0;
    }
}

/// Whether any of its box may be in view, waves and all.
fn may_show(water: &Water, eye: Vec3, planes: &[Vec4; 5]) -> bool {
    let highest = water.waves.as_ref().map_or(0.0, |waves| waves.highest);
    let mut half = Vec3::new(water.size.x * 0.5, highest, water.size.z * 0.5);
    let turn = Quat::from_rotation_y(water.turn);
    let mut middle = water.position - eye;
    if water.river.is_some() {
        // It goes down from the top of its box.
        half.y = water.size.y * 0.5 + RIVER_HIGHEST;
        middle.y -= water.size.y * 0.5;
    }
    planes.iter().all(|plane| {
        let along = turn.inverse() * plane.truncate();
        plane.truncate().dot(middle) + along.abs().dot(half) + plane.w >= 0.0
    })
}

/// Whether the eye, or a corner of the picture right before it, may be below the surface.
fn may_be_in(water: &Water, eye: Vec3, near: f32) -> bool {
    if let Some(river) = &water.river {
        let over = river::over(river, eye);
        return over.is_some_and(|over| over > -RIVER_HIGHEST - 4.0 * near && over < water.depth_of_river() + 4.0 * near);
    }
    let point = into_water(water.turn, eye - water.position);
    let local = point.abs() - Vec3::splat(4.0 * near);
    let highest = water.waves.as_ref().map_or(0.0, |waves| waves.highest);
    let y = (eye - water.position).y;
    local.x < water.size.x * 0.5 && local.z < water.size.z * 0.5 && y < highest + 4.0 * near && y > -water.size.y - 4.0 * near
        && water.shore_distance(Vec2::new(point.x, point.z)).is_none_or(|d| d <= 0.5 + 4.0 * near)
}

impl Water {
    /// Signed distance in metres at a local point on a sampled lake. Match fs_water.
    pub fn shore_distance(&self, p: Vec2) -> Option<f32> {
        let field = self.shore.as_ref()?;
        let span = (SHORE_SIDE - 1) as f32;
        let uv = (p / Vec2::new(self.size.x, self.size.z) + Vec2::splat(0.5)).clamp(Vec2::ZERO, Vec2::ONE) * span;
        let origin = uv.floor().min(Vec2::splat(span - 1.0));
        let f = uv - origin;
        let first = origin.y as usize * SHORE_SIDE + origin.x as usize;
        let read = |i: usize| (field[i / 4].to_le_bytes()[i % 4] as f32 - 128.0) * 0.25;
        let row = |i| read(i) * (1.0 - f.x) + read(i + 1) * f.x;
        Some(row(first) * (1.0 - f.y) + row(first + SHORE_SIDE) * f.y)
    }

    /// Metres down to the ground of a river. Its box goes from its highest place to the ground of its lowest.
    fn depth_of_river(&self) -> f32 {
        let lowest = self.river.iter().flat_map(|river| river.iter()).map(|cut| cut.middle.y).fold(f32::MAX, f32::min);
        (self.size.y - (self.position.y - lowest)).max(0.01)
    }
}

/// `ripples` are how high and how steep those of rivers are, `first` is where the cuts of this one begin, and `time` the seconds of the
/// world and those since the last frame.
fn gpu_river(water: &Water, river: &[Stretch], eye: Vec3, ripples: [f32; 2], first: u32, time: [f64; 2]) -> GpuWater {
    let [turns, first_of, second_of] = river::turns(time[0]);
    GpuWater {
        metres: RIPPLES_METRES,
        depth: water.depth_of_river(),
        lengths: [1.27, 0.47],
        drifts: [turns, first_of, second_of, 0.0],
        flags: IS_RIVER,
        highest: ripples[0],
        slope: ripples[1],
        first,
        cuts: river.len() as u32,
        passed: time[1] as f32,
        // It is the same all along a river.
        turbulence: river.first().map_or(1.0, |cut| cut.turbulence),
        ..gpu_water(water, eye, RIPPLES)
    }
}

fn gpu_water(water: &Water, eye: Vec3, table: u32) -> GpuWater {
    let color = water.color.max(Vec3::splat(1.0e-4));
    // What is seen at `clear` metres has lost most of its light, and what the water doesn't send back it has taken away sooner.
    let taken = (Vec3::ONE - (color / color.max_element()).map(f32::ln) * 0.5) * 1.5 / water.clear.max(0.05);
    let metres = water.waves.as_ref().map_or(1.0, |waves| waves.metres);
    // One layer for the ripples one sees at one's feet, and one between them and the waves.
    let small = 0.913;
    let lengths = [(metres * small).sqrt() * 1.071, small];
    let gone = |[c, s]: [f64; 2], length: f32, share: f64| {
        let turn = -f64::from(water.turn);
        let gone = water.wind_gone * share;
        let local = glam::DVec2::new(gone.x * turn.cos() + gone.y * turn.sin(), gone.y * turn.cos() - gone.x * turn.sin());
        let turned = glam::DVec2::new(c * local.x - s * local.y, s * local.x + c * local.y);
        (-turned / f64::from(length)).to_array().map(|v| v.rem_euclid(1.0) as f32)
    };
    // The turns are `TURN_1` and `TURN_2` in water.wgsl. Short waves are slower.
    let [first, second] = [gone([0.7986, 0.6018], lengths[0], 0.15), gone([-0.3289, 0.9444], lengths[1], 0.07)];
    GpuWater {
        place: (water.position - eye).into(),
        metres,
        turn: [water.turn.cos(), water.turn.sin()],
        half: [water.size.x.max(0.01) * 0.5, water.size.z.max(0.01) * 0.5],
        taken: taken.into(),
        depth: water.size.y.max(0.01),
        color: water.color.into(),
        foam: water.foam,
        lengths,
        strengths: [0.8, 0.55],
        drifts: [first[0], first[1], second[0], second[1]],
        table,
        flags: u32::from(water.is_disc) * IS_DISC | u32::from(water.shore.is_some()) * HAS_SHORE,
        highest: water.waves.as_ref().map_or(0.0, |waves| waves.highest),
        slope: water.waves.as_ref().map_or(0.0, |waves| waves.slope),
        first: 0,
        cuts: 0,
        passed: 0.0,
        turbulence: 1.0,
        blend: 1.0,
        inlet: u32::MAX,
        outlet: u32::MAX,
        pad: 0,
    }
}

/// Made with the first water.
struct Kit {
    layouts: Vec<Vec<horizon_gpu::BindGroupLayout>>,
    draw: horizon_gpu::RenderPipeline,
    river: horizon_gpu::RenderPipeline,
    shore: horizon_gpu::RenderPipeline,
    rivers: Rivers,
    /// How high the ripples of rivers are, and how steep.
    ripples: [f32; 2],
    /// By stage. The draws have none, and neither has the light, see [`Lights`].
    compute: [Option<horizon_gpu::ComputePipeline>; PASSES.len()],
    sampler: horizon_gpu::Sampler,
    repeating: horizon_gpu::Sampler,
    brdf: horizon_gpu::TextureView,
    tiles_head: horizon_gpu::Buffer,
    tables: horizon_gpu::Texture,
    /// How high the waves are that something has made, around the first view.
    rings: horizon_gpu::Texture,
}

fn compute_pipeline(gpu: &Gpu, stage: usize, layouts: &[horizon_gpu::BindGroupLayout], constants: &[(&str, f64)]) -> horizon_gpu::ComputePipeline {
    let pass = &PASSES[stage];
    gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
        label: Some(pass.entry),
        layout: Some(&pass.pipeline_layout(&gpu.device, layouts)),
        module: &our_module(&gpu.device, pass.module()),
        entry_point: Some(pass.entry),
        compilation_options: horizon_gpu::PipelineCompilationOptions { constants, ..Default::default() },
        cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
    })
}

impl Kit {
    fn new(gpu: &Gpu) -> Self {
        let layouts: Vec<_> = PASSES.iter().map(|pass| pass.bind_group_layouts(&gpu.device)).collect();
        let draw = || {
            let pass = &PASSES[DRAW_STAGE];
            gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
                label: Some(pass.entry),
                layout: Some(&pass.pipeline_layout(&gpu.device, &layouts[DRAW_STAGE])),
                vertex: horizon_gpu::VertexState {
                    module: &our_module(&gpu.device, pass.module()),
                    entry_point: Some(pass.entry),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                // Seen from below as well.
                primitive: Default::default(),
                depth_stencil: Some(crate::raster::hardware::depth_state()),
                multisample: Default::default(),
                fragment: Some(horizon_gpu::FragmentState {
                    module: &our_module(&gpu.device, pass.module()),
                    entry_point: Some(pass.also[0]),
                    compilation_options: Default::default(),
                    targets: &[Some(MARK_FORMAT.into())],
                }),
                multiview_mask: None,
                cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
            })
        };
        let river = || {
            let pass = &PASSES[RIVER_STAGE];
            let module = our_module(&gpu.device, pass.module());
            gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
                label: Some(pass.entry),
                layout: Some(&pass.pipeline_layout(&gpu.device, &layouts[RIVER_STAGE])),
                vertex: horizon_gpu::VertexState {
                    module: &module,
                    entry_point: Some(pass.entry),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: Some(crate::raster::hardware::depth_state()),
                multisample: Default::default(),
                fragment: Some(horizon_gpu::FragmentState {
                    module: &module,
                    entry_point: Some(pass.also[0]),
                    compilation_options: Default::default(),
                    targets: &[Some(MARK_FORMAT.into())],
                }),
                multiview_mask: None,
                cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
            })
        };
        let shore = || {
            let pass = &PASSES[SHORE_STAGE];
            let module = our_module(&gpu.device, pass.module());
            // What it writes is how much of the light there is left.
            let less = horizon_gpu::BlendComponent {
                src_factor: horizon_gpu::BlendFactor::Zero,
                dst_factor: horizon_gpu::BlendFactor::Src,
                operation: horizon_gpu::BlendOperation::Add,
            };
            gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
                label: Some(pass.entry),
                layout: Some(&pass.pipeline_layout(&gpu.device, &layouts[SHORE_STAGE])),
                vertex: horizon_gpu::VertexState {
                    module: &module,
                    entry_point: Some(pass.entry),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: horizon_gpu::PrimitiveState { cull_mode: Some(horizon_gpu::Face::Front), ..Default::default() },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(horizon_gpu::FragmentState {
                    module: &module,
                    entry_point: Some(pass.also[0]),
                    compilation_options: Default::default(),
                    targets: &[Some(horizon_gpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: Some(horizon_gpu::BlendState { color: less, alpha: less }),
                        write_mask: horizon_gpu::ColorWrites::COLOR,
                    })],
                }),
                multiview_mask: None,
                cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
            })
        };
        let compute = |stage: usize| {
            (![DRAW_STAGE, RIVER_STAGE, SHORE_STAGE].contains(&stage) && !LIT_BY.contains(&stage))
                .then(|| compute_pipeline(gpu, stage, &layouts[stage], &[]))
        };
        let draws = || join(draw, || join(river, shore));
        let (compute, ((draw, (river, shore)), brdf)) = join(|| array_at_once(compute), || join(draws, || brdf_table(gpu)));
        let tiles_head = storage_buffer(gpu, "head of the tiles with water", size_of_val(&TILES_HEAD) as u64);
        gpu.queue.write_buffer(&tiles_head, 0, bytemuck::bytes_of(&TILES_HEAD));
        let repeating = gpu.device.create_sampler(&horizon_gpu::SamplerDescriptor {
            label: Some("waves"),
            address_mode_u: horizon_gpu::AddressMode::Repeat,
            address_mode_v: horizon_gpu::AddressMode::Repeat,
            mag_filter: horizon_gpu::FilterMode::Linear,
            min_filter: horizon_gpu::FilterMode::Linear,
            mipmap_filter: horizon_gpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let layers = RIPPLES + 2;
        let tables =
            make_texture(gpu, "tables of waves", [POINTS as u32; 2], [layers, LEVELS as u32], TABLE_FORMAT, TextureUsages::COPY_DST);
        let still = swell(RIPPLES_METRES, RIPPLES_HIGHEST, 0.0, 0.0);
        table::write(&still, gpu, &tables, RIPPLES, 1.0);
        let ripples = [still.highest, still.slope];
        let rivers = Rivers::new(gpu);
        let rings = make_texture(gpu, "waves made on the water", [CELLS; 2], [1; 2], TextureFormat::R16Float, TextureUsages::COPY_DST);
        Self {
            rings,
            draw,
            river,
            shore,
            rivers,
            ripples,
            compute,
            sampler: linear_sampler(gpu),
            repeating,
            brdf,
            tiles_head,
            tables,
            layouts,
        }
    }

    fn view_state(&self, ctx: &FrameContext<'_>, made_for: [u64; 4], number: u64, capacity: usize) -> ViewState {
        use BindingResource::{Sampler, TextureView};
        let (gpu, scene, targets) = (ctx.gpu, &*ctx.scene, &*ctx.targets);
        let group = |stage: usize, number: usize, entries: &[(u32, BindingResource<'_>)]| {
            bind(gpu, PASSES[stage].entry, &self.layouts[stage][number], entries)
        };
        let size = targets.size;
        // The tests read it.
        let read = if cfg!(test) { TextureUsages::COPY_SRC } else { TextureUsages::empty() };
        let depth = make_texture(gpu, "depth of the water", size, [1; 2], DEPTH_FORMAT, TextureUsages::RENDER_ATTACHMENT | read);
        let depth = depth.create_view(&Default::default());
        let most = size.map(|v| u64::from(v.div_ceil(TILE))).iter().product::<u64>();
        let tiles = {
            use horizon_gpu::BufferUsages as U;
            let (label, usage) = (Some("tiles with water"), U::STORAGE | U::INDIRECT | U::COPY_DST);
            let size = (TILES_HEAD.len() as u64 + most) * 4;
            gpu.device.create_buffer(&horizon_gpu::BufferDescriptor { label, size, usage, mapped_at_creation: false })
        };
        // What surfaces mirror is in the picture by now, so its texture is free. Without reflections it is a single texel.
        let mirrored = targets.reflections.texture();
        let with_water = match [mirrored.width(), mirrored.height()] == size {
            true => part(mirrored, 0, 0),
            false => part(&make_texture(gpu, "picture with water", size, [1; 2], HDR_FORMAT, TextureUsages::STORAGE_BINDING), 0, 0),
        };
        let marks_size = size;
        let marks = part(
            &make_texture(gpu, "visible water surfaces", marks_size, [1; 2], MARK_FORMAT, TextureUsages::RENDER_ATTACHMENT | read),
            0,
            0,
        );
        let probes = targets.probes.is_some();
        let [around_size, layers] = if probes { [size.map(|v| v.div_ceil(4)), [2, 1]] } else { [[1; 2], [2, 1]] };
        let usage = TextureUsages::STORAGE_BINDING | TextureUsages::RENDER_ATTACHMENT;
        let around = make_texture(gpu, "around the water", around_size, layers, HDR_FORMAT, usage);
        let all_around = whole(&around);
        let tables = whole(&self.tables);
        let nothing_above =
            part(&make_texture(gpu, "nothing covers the water", [1; 2], [1; 2], TextureFormat::R32Float, TextureUsages::empty()), 0, 0);
        let made_waves = part(&self.rings, 0, 0);
        let surfaces = part(&make_texture(gpu, "how the water leans", size, [1; 2], SURFACE_FORMAT, TextureUsages::STORAGE_BINDING), 0, 0);
        let half = [size[0].div_ceil(2), size[1]];
        let met = part(&make_texture(gpu, "what the water mirrors", half, [1; 2], HDR_FORMAT, TextureUsages::STORAGE_BINDING), 0, 0);
        let head = Input::of::<[u32; 4]>(gpu);
        let waters = storage_buffer(gpu, "visible water parameters", (size_of::<GpuWaters>() + capacity * size_of::<GpuWater>()) as u64);
        let shores = storage_buffer(gpu, "water edges", (capacity * SHORE_BYTES) as u64);
        let rings = Input::of::<[GpuRing; MOST_RINGS]>(gpu);
        let inputs = Input::of::<LightingInputs>(gpu);
        let uniform = || (0, targets.uniform.as_entire_binding());
        let [boxes, box_images] = crate::probe::entries(&targets.boxes);
        let light = [0, 1].map(|frame: usize| {
            group(
                LIGHT_STAGE,
                0,
                &[
                    uniform(),
                    (1, scene.environment.as_entire_binding()),
                    (2, scene.froxel_view.as_entire_binding()),
                    (3, inputs.binding()),
                    (4, TextureView(&targets.depth.view)),
                    (10, tiles.as_entire_binding()),
                    (16, TextureView(&depth)),
                    (19, TextureView(&targets.hdr.view)),
                    (20, Sampler(&self.sampler)),
                    (21, TextureView(&all_around)),
                    (23, TextureView(&with_water)),
                    (24, TextureView(&targets.fog[frame])),
                    (26, TextureView(&targets.motion.view)),
                    (27, waters.as_entire_binding()),
                    (28, TextureView(&tables)),
                    (29, Sampler(&self.repeating)),
                    (32, TextureView(&made_waves)),
                    (34, self.rivers.buffer.as_entire_binding()),
                    (35, TextureView(&marks)),
                    (37, TextureView(&surfaces)),
                    (39, TextureView(&met)),
                ],
            )
        });
        let surface = group(
            SURFACE_STAGE,
            0,
            &[
                uniform(),
                (1, scene.environment.as_entire_binding()),
                (2, scene.froxel_view.as_entire_binding()),
                (3, inputs.binding()),
                (4, TextureView(&targets.depth.view)),
                (10, tiles.as_entire_binding()),
                (16, TextureView(&depth)),
                (20, Sampler(&self.sampler)),
                (27, waters.as_entire_binding()),
                (28, TextureView(&tables)),
                (29, Sampler(&self.repeating)),
                (32, TextureView(&made_waves)),
                (33, TextureView(scene.cover.view().unwrap_or(&nothing_above))),
                (34, self.rivers.buffer.as_entire_binding()),
                (35, TextureView(&marks)),
                (36, TextureView(&surfaces)),
            ],
        );
        let rays = group(
            RAYS_STAGE,
            0,
            &[
                uniform(),
                (1, scene.environment.as_entire_binding()),
                (2, scene.froxel_view.as_entire_binding()),
                (3, inputs.binding()),
                (4, TextureView(&targets.depth.view)),
                (10, tiles.as_entire_binding()),
                (16, TextureView(&depth)),
                (19, TextureView(&targets.hdr.view)),
                (20, Sampler(&self.sampler)),
                (22, TextureView(&targets.nearest)),
                (27, waters.as_entire_binding()),
                (34, self.rivers.buffer.as_entire_binding()),
                (35, TextureView(&marks)),
                (37, TextureView(&surfaces)),
                (38, TextureView(&met)),
                boxes,
                box_images,
            ],
        );
        let light_rest = [
            group(
                LIGHT_STAGE,
                1,
                &[
                    (0, scene.lights.as_entire_binding()),
                    (1, scene.light_masks.as_entire_binding()),
                    (2, TextureView(&self.brdf)),
                    (3, Sampler(&self.sampler)),
                    (8, scene.lights.as_entire_binding()),
                ],
            ),
            group(
                LIGHT_STAGE,
                2,
                &[(0, scene.sky.light.as_entire_binding()), (1, TextureView(&scene.sky.sky_map)), (2, TextureView(&scene.sky.air))],
            ),
            gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
                label: Some("shadows on water"),
                layout: &self.layouts[LIGHT_STAGE][3],
                entries: &sample_entries(scene),
            }),
        ];
        ViewState {
            made_for,
            number,
            is_drawn: false,
            rings_now: 0,
            draw: group(
                DRAW_STAGE,
                0,
                &[
                    uniform(),
                    (1, rings.binding()),
                    (2, shores.as_entire_binding()),
                    (27, waters.as_entire_binding()),
                    (28, TextureView(&tables)),
                    (29, Sampler(&self.repeating)),
                ],
            ),
            river: group(
                RIVER_STAGE,
                0,
                &[
                    uniform(),
                    (27, waters.as_entire_binding()),
                    (28, TextureView(&tables)),
                    (29, Sampler(&self.repeating)),
                    (34, self.rivers.buffer.as_entire_binding()),
                ],
            ),
            shore: group(
                SHORE_STAGE,
                0,
                &[
                    uniform(),
                    (4, TextureView(&targets.depth.view)),
                    (27, waters.as_entire_binding()),
                    (28, TextureView(&tables)),
                    (29, Sampler(&self.repeating)),
                    (34, self.rivers.buffer.as_entire_binding()),
                ],
            ),
            find: group(
                FIND_STAGE,
                0,
                &[(0, TextureView(&depth)), (1, TextureView(&targets.depth.view)), (2, tiles.as_entire_binding()), (27, head.binding())],
            ),
            around: probes.then(|| Around {
                group: group(
                    AROUND_STAGE,
                    0,
                    &[
                        uniform(),
                        (1, TextureView(&depth)),
                        (2, scene.sky.light.as_entire_binding()),
                        (3, TextureView(&all_around)),
                        (10, tiles.as_entire_binding()),
                        (27, head.binding()),
                    ],
                ),
                known: part(&around, 1, 0),
            }),
            surface,
            rays,
            light,
            light_rest,
            back: group(
                BACK_STAGE,
                0,
                &[
                    (0, TextureView(&depth)),
                    (1, TextureView(&with_water)),
                    (2, TextureView(&targets.hdr.view)),
                    (3, TextureView(&targets.depth.view)),
                    (10, tiles.as_entire_binding()),
                    (27, head.binding()),
                ],
            ),
            depth,
            marks,
            tiles,
            waters,
            shores,
            shore_sources: vec![None; capacity],
            head,
            capacity,
            rings,
            inputs,
        }
    }
}

struct Around {
    group: horizon_gpu::BindGroup,
    /// Its second layer, which says where there is water.
    known: horizon_gpu::TextureView,
}

struct ViewState {
    /// Of the scene, the view, the sky and the rivers.
    made_for: [u64; 4],
    /// `Lakes::made` when these were made.
    number: u64,
    /// Whether any was in view, so that the depth is that of this frame.
    is_drawn: bool,
    rings_now: u32,
    depth: horizon_gpu::TextureView,
    marks: horizon_gpu::TextureView,
    tiles: horizon_gpu::Buffer,
    waters: horizon_gpu::Buffer,
    shores: horizon_gpu::Buffer,
    shore_sources: Vec<Option<std::sync::Arc<[u32]>>>,
    head: Input,
    capacity: usize,
    rings: Input,
    inputs: Input,
    draw: horizon_gpu::BindGroup,
    river: horizon_gpu::BindGroup,
    shore: horizon_gpu::BindGroup,
    find: horizon_gpu::BindGroup,
    around: Option<Around>,
    surface: horizon_gpu::BindGroup,
    rays: horizon_gpu::BindGroup,
    /// By `frame & 1`, as the fog is in another volume each frame.
    light: [horizon_gpu::BindGroup; 2],
    light_rest: [horizon_gpu::BindGroup; 3],
    back: horizon_gpu::BindGroup,
}

/// Which table lies in a pair of layers: where it is in memory, its version, and between which ticks.
type Held = (usize, u64, u32);

fn held_by(water: &Water) -> Option<Held> {
    let waves = water.waves.as_ref()?;
    Some((std::sync::Arc::as_ptr(waves) as usize, waves.version, water.share.clamp(0.0, 1.0).to_bits()))
}

/// Which waves lie where on the card. All views of a frame read the same layers, and what a later view writes there comes before
/// the commands of the first. So a place that one view needs stays as it is until the next frame.
#[derive(Default)]
struct Tables {
    held: [Option<Held>; WAVE_TABLES],
    used: [bool; WAVE_TABLES],
}

impl Tables {
    /// A new frame, in which nobody needs any of them yet.
    fn begin(&mut self) {
        self.used = Default::default();
    }

    fn keep(&mut self, is_needed: impl Fn(Held) -> bool) {
        for (held, used) in self.held.iter().zip(&mut self.used) {
            *used |= held.is_some_and(&is_needed);
        }
    }

    /// Where these waves lie, and whether they still have to be written there. `None` if this frame has too many, which then lie
    /// still.
    fn place_of(&mut self, waves: Held) -> Option<(usize, bool)> {
        let known = self.held.iter().position(|held| *held == Some(waves));
        let at = known.or_else(|| self.used.iter().position(|used| !used))?;
        self.held[at] = Some(waves);
        self.used[at] = true;
        Some((at, known.is_none()))
    }
}

/// The pipelines of [`LIT_BY`].
type Trio = [horizon_gpu::ComputePipeline; LIT_BY.len()];

/// The passes with the light in the ways that a scene may need them. A scene mostly has one of them all the time, so only that is made.
#[derive(Default)]
struct Lights([[Late<Trio>; 2]; 2]);

/// What a scene has that this pass has to know of. Whoever has none of it pays nothing for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Needs {
    /// Any water of the world is a river.
    rivers: bool,
    /// There are plants that sway and throw shadows.
    plants: bool,
}

impl Needs {
    fn of(world: &RenderWorld3D, plants: bool) -> Self {
        // The lake, its tributaries and the plants on its banks can all arrive in different frames.
        // The river pipeline draws both kinds of water. Without plant shadows the shader reads no wind.
        if world.streams_water {
            return Self { rivers: true, plants: crate::trial::PLANT_SHADOWS.on() };
        }
        Self { rivers: world.waters.iter().any(|water| water.river.is_some()), plants }
    }

    fn at_load(world: &RenderWorld3D, always: bool) -> Option<Self> {
        if always {
            return Some(Self { rivers: true, plants: true });
        }
        if !world.streams_water && world.waters.is_empty() {
            return None;
        }
        Some(Self::of(world, world.instances.iter().any(|instance| instance.flags & INSTANCE_SWAYS != 0)))
    }

    fn pipelines(self, gpu: &Gpu, layouts: &[Vec<horizon_gpu::BindGroupLayout>]) -> Trio {
        let mut constants = vec![("RIVERS", f64::from(u8::from(self.rivers)))];
        constants.extend(WITH_PLANTS.iter().filter(|_| self.plants));
        array_at_once(|number| compute_pipeline(gpu, LIT_BY[number], &layouts[LIT_BY[number]], &constants))
    }
}

impl Lights {
    fn of(&mut self, needs: Needs) -> &mut Late<Trio> {
        &mut self.0[usize::from(needs.rivers)][usize::from(needs.plants)]
    }

    fn is_making(&self) -> bool {
        self.0.iter().flatten().any(Late::is_making)
    }

    /// The one for these needs, or until it is there one that can do without the shadows of plants. A river never comes with one that
    /// doesn't know any, as it would lie there like a lake.
    fn ready(&mut self, gpu: &Gpu, needs: Needs, layouts: &[Vec<horizon_gpu::BindGroupLayout>]) -> Option<&Trio> {
        let layouts = layouts.to_vec();
        self.of(needs).get(gpu, move |gpu: &Gpu| needs.pipelines(gpu, &layouts));
        let with_rivers = [Needs { rivers: true, ..needs }, Needs { rivers: true, plants: false }];
        let others = [Needs { plants: false, ..needs }].into_iter().chain(with_rivers);
        let found = std::iter::once(needs)
            .chain(others)
            .find(|other| self.0[usize::from(other.rivers)][usize::from(other.plants)].made().is_some())?;
        self.0[usize::from(found.rivers)][usize::from(found.plants)].made()
    }
}

#[derive(Default)]
pub struct Lakes {
    pub stats: WaterStats,
    warned: u32,
    kit: Late<Kit>,
    lights: Lights,
    views: Vec<Option<ViewState>>,
    tables: Tables,
    /// How often a view got new textures.
    made: u64,
    rings: Rings,
    /// The seconds of the last two frames.
    seconds: [f64; 2],
    /// Metres that the wind has taken the streaks on lakes so far. The sum and not speed by time, so they don't leap when the wind changes.
    blown: f64,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaterStats {
    pub visible: u32,
    pub omitted: u32,
    pub wave_layers: u32,
    pub unsimulated: u32,
    pub ring_limit: u32,
}

/// Share an animated spectrum only when exact per-body tables no longer fit.
/// Wind direction is measured in the local axes of each body.
fn wave_class(water: &Water) -> Option<[i32; 5]> {
    let waves = water.waves.as_ref()?;
    let wind = water.wind_gone.as_vec2();
    let angle = if wind.length_squared() > 0.0 { wind.y.atan2(wind.x) - water.turn } else { 0.0 };
    Some([
        (waves.metres * 10.0).round() as i32,
        (waves.highest * 10.0).round() as i32,
        (water.size.y.max(0.1).log2().floor() as i32).min(5),
        (angle.cos() * 8.0).round() as i32,
        (angle.sin() * 8.0).round() as i32,
    ])
}

fn representatives(shown: &[&Water]) -> Vec<usize> {
    let mut unique = Vec::new();
    for water in shown {
        if let Some(key) = held_by(water)
            && !unique.contains(&key)
        {
            unique.push(key);
        }
    }
    (0..shown.len())
        .map(|i| {
            if unique.len() > WAVE_TABLES
                && let Some(class) = wave_class(shown[i])
            {
                return shown[..i].iter().position(|other| wave_class(other) == Some(class)).unwrap_or(i);
            }
            i
        })
        .collect()
}

/// The nearest excluded wave table marks the boundary of the simulated area.
fn wave_blend(distance: f32, limit: Option<f32>, table: u32) -> f32 {
    if table == NO_WAVES {
        return 0.0;
    }
    let Some(edge) = limit else {
        return 1.0;
    };
    let t = ((edge - distance) / (edge * 0.25).max(0.5)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Lakes {
    pub fn new(_gpu: &Gpu) -> Self {
        Self::default()
    }

    /// The pipelines, ahead of the first frame, if the world has water or `always`.
    pub fn make(&mut self, gpu: &Gpu, world: &RenderWorld3D, first: First) {
        let Self { kit, lights, .. } = self;
        let always = first == First::Any;
        let needs = Needs::at_load(world, always);
        let water = first.needs(needs.is_some());
        let sways = needs.is_some_and(|n| n.plants);
        let rivers = needs.is_some_and(|n| n.rivers);
        let layouts = || PASSES.iter().map(|pass| pass.bind_group_layouts(&gpu.device)).collect::<Vec<_>>();
        let new = |plants: bool| Needs { rivers, plants }.pipelines(gpu, &layouts());
        // The others come when a scene needs them, and know from here on that a window goes on meanwhile.
        lights.0.iter_mut().flatten().for_each(|light| light.prepare(false, || unreachable!()));
        let [plain, swaying] = &mut lights.0[usize::from(rivers)];
        let light = || join(|| plain.prepare(water && (always || !sways), || new(false)), || swaying.prepare(water && sways, || new(true)));
        join(light, || kit.prepare(water, || Kit::new(gpu)));
    }

    /// For a later scene, see [`Late::ahead`].
    pub fn ahead(&mut self, gpu: &Gpu) {
        self.kit.ahead(gpu, Kit::new);
        for plants in [false, true] {
            let needs = Needs { rivers: true, plants };
            self.lights.of(needs).ahead(gpu, move |gpu| {
                needs.pipelines(gpu, &PASSES.iter().map(|pass| pass.bind_group_layouts(&gpu.device)).collect::<Vec<_>>())
            });
        }
    }

    /// Makes the pipelines again from new shaders.
    pub(crate) fn renew(&mut self) {
        *self = Self { made: self.made, ..Default::default() };
    }

    #[cfg(test)]
    pub fn is_made(&self) -> bool {
        self.kit.is_made()
    }

    pub fn is_making(&self) -> bool {
        self.kit.is_making() || self.lights.is_making()
    }

    /// The depth of the surface of a view after [`Self::surface`], and a number that is another one when the texture is.
    pub fn nearest(&self, view_index: usize) -> Option<(u64, &horizon_gpu::TextureView)> {
        let state = self.views.get(view_index)?.as_ref().filter(|state| state.is_drawn)?;
        Some((state.number, &state.depth))
    }

    /// The layers that hold the waves of a water, which are written if they are others than in the last frame.
    fn table_of(tables: &mut Tables, kit: &Kit, gpu: &Gpu, water: &Water) -> u32 {
        let Some((key, waves)) = held_by(water).zip(water.waves.as_ref()) else { return NO_WAVES };
        let Some((at, is_new)) = tables.place_of(key) else { return NO_WAVES };
        if is_new {
            table::write(waves, gpu, &kit.tables, 2 * at as u32, water.share.clamp(0.0, 1.0));
        }
        2 * at as u32
    }

    /// Draws the depth of the surface and finds the tiles where it shows. Says whether there may be any for [`Self::light`].
    pub fn surface(&mut self, ctx: &mut FrameContext<'_>) -> bool {
        self.views.resize_with(view_slots(ctx), || None);
        if ctx.view_index == 0 {
            self.tables.begin();
            self.stats = WaterStats::default();
            self.seconds = [self.seconds[1], ctx.world.seconds];
            let passed = (self.seconds[1] - self.seconds[0]).clamp(0.0, 0.25);
            self.blown += STREAKS_CARRIED * f64::from(ctx.world.wind.speed().length()) * passed;
        }
        if ctx.world.waters.is_empty() {
            self.views[ctx.view_index] = None;
            self.rings = Rings::default();
            return false;
        }
        let Some(kit) = self.kit.get(ctx.gpu, Kit::new) else { return false };
        kit.rivers.take(ctx.gpu, &ctx.world.waters);
        let kit = &*kit;
        let View3D { camera, .. } = *ctx.view;
        let planes = crate::view::planes(&camera, ctx.targets.size).map(Vec4::from);
        let mut shown: Vec<_> = ctx
            .world
            .waters
            .iter()
            .filter(|water| may_be_in(water, camera.position, camera.near) || may_show(water, camera.position, &planes))
            .collect();
        let capacity = shown.len().clamp(1, MOST_WATERS).next_power_of_two();
        let made_for = [ctx.scene.generation(), ctx.targets.generation(), ctx.scene.sky.generation(), kit.rivers.version];
        let state = &mut self.views[ctx.view_index];
        if state.as_ref().is_some_and(|state| state.made_for != made_for || state.capacity < capacity) {
            // The old textures go first, so that two sets of them never exist at once.
            *state = None;
        }
        let made = &mut self.made;
        let state = state.get_or_insert_with(|| {
            *made += 1;
            kit.view_state(ctx, made_for, *made, capacity)
        });
        state.is_drawn = !shown.is_empty();
        if shown.is_empty() {
            return false;
        }
        let away = |water: &Water| {
            if let Some(river) = &water.river {
                return river::away(river, camera.position).powi(2);
            }
            let local = into_water(water.turn, camera.position - water.position);
            let half = Vec3::new(water.size.x, 0.0, water.size.z) * 0.5;
            (local.abs() - half).max(Vec3::ZERO).length_squared()
        };
        shown.sort_by_cached_key(|water| away(water).to_bits());
        self.stats.omitted += shown.len().saturating_sub(MOST_WATERS) as u32;
        shown.truncate(MOST_WATERS);
        self.stats.visible += shown.len() as u32;

        // The square goes along with the first view.
        if ctx.view_index == 0 {
            self.rings.write(ctx.gpu, &kit.rings, &ctx.world.ripples, camera.position);
        }
        let seen = self.rings.seen_from(camera.position);
        let below = shown.iter().position(|water| may_be_in(water, camera.position, camera.near));
        let all = GpuWaters {
            count: shown.len() as u32,
            below: below.map_or(0, |number| number as u32 + 1),
            over: below.map_or(0.0, |number| match &shown[number].river {
                Some(river) => river::over(river, camera.position).unwrap_or(0.0),
                None => shown[number].position.y - camera.position.y,
            }),
            has_rings: u32::from(seen.is_there),
            rings_middle: seen.middle,
            rings_eye: seen.eye,
            has_rivers: u32::from(shown.iter().any(|water| water.river.is_some())),
            clock: river::clock(ctx.world.seconds),
            streaks: STREAKS_LONG.map(|metres| (self.blown / metres).rem_euclid(STREAKS_AROUND) as f32),
            ..Zeroable::zeroed()
        };
        let mut parameters = vec![GpuWater::zeroed(); shown.len()];
        let mut list = vec![];
        // Those that another water already has first, so that nobody overwrites them.
        let owners = representatives(&shown);
        let mut chosen = Vec::new();
        for &owner in &owners {
            let water = shown[owner];
            if let Some(key) = held_by(water)
                && !chosen.contains(&key)
            {
                chosen.push(key);
            }
        }
        let limit = if chosen.len() > WAVE_TABLES {
            shown.iter().find(|water| held_by(water) == Some(chosen[WAVE_TABLES])).map(|w| away(w).sqrt())
        } else {
            None
        };
        chosen.truncate(WAVE_TABLES);
        self.tables.keep(|held| chosen.contains(&held));
        // A frame that comes after a long rest begins anew.
        let passed = Some(self.seconds[1] - self.seconds[0]).filter(|passed| (0.0..0.1).contains(passed)).unwrap_or(0.0);
        let mut streams = vec![];
        for (number, water) in shown.iter().enumerate() {
            if let Some(river) = &water.river {
                let first = kit.rivers.first(river);
                parameters[number] = gpu_river(water, river, camera.position, kit.ripples, first.map_or(0, |v| v.0), [ctx.world.seconds, passed]);
                let nearest = |p: Vec3| {
                    shown
                        .iter()
                        .enumerate()
                        .filter(|(_, w)| w.river.is_none())
                        .min_by_key(|(_, w)| {
                            let d = into_water(w.turn, p - w.position).abs();
                            (d - Vec3::new(w.size.x, 0.0, w.size.z) * 0.5).max(Vec3::ZERO).length_squared().to_bits()
                        })
                        .map_or(u32::MAX, |(i, _)| i as u32)
                };
                if let (Some(a), Some(b)) = (river.first(), river.last()) {
                    parameters[number].inlet = nearest(a.middle);
                    parameters[number].outlet = nearest(b.middle);
                }
                if first.is_none() {
                    self.stats.omitted += 1;
                }
                if let Some((_, sections)) = first {
                    river::draws(&mut streams, number as u32, sections, camera.position, &planes, parameters[number].depth);
                }
                continue;
            }
            let table = Self::table_of(&mut self.tables, kit, ctx.gpu, shown[owners[number]]);
            parameters[number] = gpu_water(water, camera.position, table);
            if let Some(shore) = &water.shore
                && state.shore_sources[number].as_ref().is_none_or(|old| !std::sync::Arc::ptr_eq(old, shore))
            {
                assert_eq!(shore.len() * 4, SHORE_BYTES);
                ctx.gpu.queue.write_buffer(&state.shores, (number * SHORE_BYTES) as u64, bytemuck::cast_slice(shore.as_ref()));
                state.shore_sources[number] = Some(shore.clone());
            }
            if water.waves.is_some() {
                if table == NO_WAVES {
                    self.stats.unsimulated += 1;
                }
                let blend = wave_blend(away(water).sqrt(), limit, table);
                parameters[number].blend = blend;
                parameters[number].highest *= blend;
            }
            rings(water, number as u32, into_water(water.turn, camera.position - water.position), &mut list);
        }
        self.stats.wave_layers = self.tables.used.iter().filter(|&&used| used).count() as u32;
        if list.len() >= MOST_RINGS {
            self.stats.ring_limit += 1;
        }
        for (bit, count, what) in [
            (1, self.stats.omitted, "surfaces omitted"),
            (2, self.stats.unsimulated, "surfaces without waves"),
            (4, self.stats.ring_limit, "views at the water grid limit"),
        ] {
            if count > 0 && self.warned & bit == 0 {
                self.warned |= bit;
                horizon_core::log_warning!("Water budget reached. {count} {what}.");
            }
        }
        state.rings_now = list.len() as u32;
        state.head.write(0, &bytemuck::bytes_of(&all)[..16]);
        ctx.gpu.queue.write_buffer(&state.waters, 0, bytemuck::bytes_of(&all));
        ctx.gpu.queue.write_buffer(&state.waters, size_of::<GpuWaters>() as u64, bytemuck::cast_slice(&parameters));
        if !list.is_empty() {
            state.rings.write(0, bytemuck::cast_slice(&list));
        }
        let gi = ctx.environment().gi_mode.min(ctx.view.settings.gi as u32);
        state.inputs.write(0, bytemuck::bytes_of(&LightingInputs { gi, ..Default::default() }));

        let encoder = &mut ctx.encoder;
        encoder.copy_buffer_to_buffer(&kit.tiles_head, 0, &state.tiles, 0, kit.tiles_head.size());
        let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
            label: Some("depth of the water"),
            color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                view: &state.marks,
                depth_slice: None,
                resolve_target: None,
                ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT), store: horizon_gpu::StoreOp::Store },
            })],
            depth_stencil_attachment: Some(horizon_gpu::RenderPassDepthStencilAttachment {
                view: &state.depth,
                depth_ops: Some(horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(0.0), store: horizon_gpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&kit.draw);
        pass.set_bind_group(0, &state.draw, &[]);
        pass.draw(0..(SQUARES * SQUARES) as u32 * 6, 0..state.rings_now);
        drop(pass);
        if kit.rivers.version > 0 {
            let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some("depth of rivers"),
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view: &state.marks,
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Load, store: horizon_gpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(horizon_gpu::RenderPassDepthStencilAttachment {
                    view: &state.depth,
                    depth_ops: Some(horizon_gpu::Operations { load: horizon_gpu::LoadOp::Load, store: horizon_gpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&kit.river);
            pass.set_bind_group(0, &state.river, &[]);
            for &(number, first, end) in &streams {
                pass.draw(first * ACROSS * 6..end * ACROSS * 6, number..number + 1);
            }
        }
        if !streams.is_empty() {
            let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some("wet ground at rivers"),
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view: &ctx.targets.hdr.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Load, store: horizon_gpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&kit.shore);
            pass.set_bind_group(0, &state.shore, &[]);
            for (number, first, end) in streams {
                pass.draw(first * BOX..end * BOX, number..number + 1);
            }
        }
        if let Some(around) = &state.around {
            encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some("around the water"),
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view: &around.known,
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Load, store: horizon_gpu::StoreOp::Store },
                })],
                ..Default::default()
            });
        }
        let [columns, rows] = ctx.targets.size.map(|v| v.div_ceil(TILE));
        let pass = encoder.compute("water");
        kit.compute[FIND_STAGE].iter().for_each(|find| pass.set_pipeline(find));
        pass.set_bind_group(0, &state.find, &[]);
        pass.dispatch_workgroups(columns, rows, 1);
        if let (Some(around), Some(probes), Some(pipeline)) = (&state.around, &ctx.targets.probes, &kit.compute[AROUND_STAGE]) {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &around.group, &[]);
            pass.set_bind_group(1, probes, &[]);
            pass.dispatch_workgroups_indirect(&state.tiles, 0);
        }
        ctx.part("water: surface");
        true
    }

    /// Lights it and lays it over the picture as it is now.
    pub fn light(&mut self, ctx: &mut FrameContext<'_>) {
        let Some(kit) = self.kit.get(ctx.gpu, Kit::new) else { return };
        let Some(state) = self.views.get(ctx.view_index).and_then(Option::as_ref) else { return };
        let needs = Needs::of(ctx.world, ctx.scene.finds_plants);
        // In the first frames of a scene there is none yet, and its water isn't seen.
        let Some(lights) = self.lights.ready(ctx.gpu, needs, &kit.layouts) else { return };
        let pass = ctx.encoder.compute("water");
        for (number, group) in (1..).zip(&state.light_rest) {
            pass.set_bind_group(number, group, &[]);
        }
        for (pipeline, group) in lights.iter().zip([&state.surface, &state.rays, &state.light[(ctx.frame & 1) as usize]]) {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups_indirect(&state.tiles, 0);
        }
        kit.compute[BACK_STAGE].iter().for_each(|back| pass.set_pipeline(back));
        pass.set_bind_group(0, &state.back, &[]);
        pass.dispatch_workgroups_indirect(&state.tiles, 0);
        ctx.part("water: light");
    }
}
