//! Light masks and deferred lighting (plan section 7.1).
//!
//! Units are physical: lux for the sun, candela for omni and spot lights, and candela a square metre in the HDR
//! image. Every colour is linear.

mod counts;
pub mod places;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod tests;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2};
use horizon_graphics::own_shader;
use horizon_nanite::gpu::{GpuEnvironment, GpuFroxelView, GpuLight, GpuView, INSTANCE_SWAYS, LIGHT_SPOT, SUN_SHADOWS};
use wgpu::{BindGroupLayoutEntry, BindingResource, ShaderStages, StorageTextureAccess, TextureViewDimension};

use crate::capture::view_slots;
use crate::frame::FrameContext;
use crate::late::Late;
use crate::pass::*;
use crate::resources::{FROXELS, Gpu, HDR_FORMAT, MAX_LIGHTS, SceneResources, Target, storage_buffer, uniform_buffer};
use crate::shaders::{COMMON, KEPT, LIGHTING, LIGHTS, SHADOW, TYPES};
use crate::shadow::{sample_bindings, sample_entries};
use crate::sky::atmosphere::{Atmosphere, linear_sampler};
use crate::sky::{GpuSkyLight, SKY_LIGHT, TABLE_FORMAT, begin_over_hdr, bind, filtering, over_hdr, texture_smooth};
use crate::{Projection3D, RenderWorld3D, View3D};

/// The grid of the light masks. A pass that reads them declares `froxel` and calls `froxel_of`.
pub const FROXEL_GRID: &str = include_str!("froxels.wgsl");
pub const ARRIVING: &str = include_str!("arriving.wgsl");
/// The answer of a surface to light, without bindings.
pub const BRDF: &str = include_str!("brdf.wgsl");
const SHADOW_BITS: &str = include_str!("shadow_bits.wgsl");
const ONE_READ: &str = include_str!("one_read.wgsl");
const TILE_BITS_TEXT: &str = include_str!("tile_bits.wgsl");
const COUNTED: &str = include_str!("counted.wgsl");
const NEAR: &str = include_str!("near.wgsl");
const BRDF_TABLE: &str = include_str!("brdf_table.wgsl");
pub const KIND: &str = include_str!("kind.wgsl");
const KINDS: &str = include_str!("kinds.wgsl");
const TURNS_TEXT: &str = include_str!("turns.wgsl");

const C: ShaderStages = ShaderStages::COMPUTE;
const F: ShaderStages = ShaderStages::FRAGMENT;
const FLAT: TextureViewDimension = TextureViewDimension::D2;
const NEAREST: BindGroupLayoutEntry = BindGroupLayoutEntry {
    binding: 5,
    visibility: F,
    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
    count: None,
};
/// Texels of the table a side.
const TABLE_SIZE: u32 = 32;
/// Where the froxel grid ends, in metres. Its last slice goes on from there.
const FROXEL_FAR: f32 = 500.0;

const MASKS: usize = 0;
const TABLE: usize = 1;
const LIT: usize = 2;
const BITS: usize = 3;
const SORT: usize = 4;
/// In place of `BITS`, with [`crate::trial::ONE_READ`].
const ONE_READ_BITS: usize = 7;
/// In place of both, with [`crate::trial::TILE_LIST`].
const TILE_BITS: usize = 8;
const BITS_TURNS: usize = 5;
const LIT_TURNS: usize = 6;
/// `KIND_*` in kind.wgsl that something is drawn for, from 0 on.
const DRAWN_KINDS: u32 = 4;

/// Whether pixels take turns with the light. The bits of the sixth merge have another order, which those of the turns don't know.
fn takes_turns() -> bool {
    crate::trial::LIGHT_TURNS.on() && !crate::trial::ONE_READ.on()
}

/// Whether each tile finds its own lamps in tile_bits.wgsl, which has no way to look for things too small for a shadow map.
fn lists_tiles() -> bool {
    use crate::trial::{NEAR_THINGS, ONE_READ, TILE_LIST};
    TILE_LIST.on() && ONE_READ.on() && !NEAR_THINGS.on()
}

/// The slots that lamps may have, as [`assign_slots`] takes them.
fn free_slots() -> u64 {
    let first = if crate::trial::ONE_READ.on() { ONE_READ_SUN } else { LAMP_SUN };
    let more = lists_tiles() && crate::trial::MORE_SLOTS.on();
    ((1 << first) - 1) | if more { ((1 << MORE_SLOTS) - 1) << 32 } else { 0 }
}

/// Which of the passes writes the bits.
fn bits_pass() -> usize {
    match (crate::trial::ONE_READ.on(), lists_tiles()) {
        (true, true) => TILE_BITS,
        (true, false) => ONE_READ_BITS,
        (false, _) => BITS,
    }
}

/// Two bits a light, of the lights that reach a pixel.
const BITS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Uint;
/// What a view keeps of its surfaces for the next frame, see kept.wgsl.
const SURFACE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Uint;

const BITS_GROUPS: &[&[BindGroupLayoutEntry]] = &[
    &[
        uniform::<GpuView>(0, C),
        uniform::<GpuEnvironment>(1, C),
        uniform::<GpuFroxelView>(2, C),
        texture_depth(4, C),
        texture_uint(6, C),
        texture_load(7, C),
        storage_texture(12, C, StorageTextureAccess::WriteOnly, BITS_FORMAT),
        storage_mut(14, C),
        storage_mut(15, C),
    ],
    &[storage(0, C), storage(1, C), storage(4, C)],
    &[],
    &sample_bindings(C),
];

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_light_masks",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 2,
        shader: &[COMMON, TYPES, FROXEL_GRID, LIGHTS],
        groups: &[&[uniform::<GpuFroxelView>(0, C), storage(1, C), storage_mut(2, C)]],
    },
    PassDesc {
        entry: "cs_brdf_table",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 0,
        shader: &[COMMON, BRDF, BRDF_TABLE],
        groups: &[&[storage_texture(0, C, StorageTextureAccess::WriteOnly, TABLE_FORMAT)]],
    },
    PassDesc {
        entry: "vs_lighting",
        also: &["fs_lighting"],
        kind: PassKind::Draw,
        max_storage: 7,
        shader: &[COMMON, TYPES, SHADOW, FROXEL_GRID, ARRIVING, BRDF, SKY_LIGHT, KIND, LIGHTING],
        groups: &[
            &[
                uniform::<GpuView>(0, F),
                uniform::<GpuEnvironment>(1, F),
                uniform::<GpuFroxelView>(2, F),
                uniform::<LightingInputs>(3, F),
                texture_depth(4, F),
                texture_load(5, F),
                texture_uint(6, F),
                texture_load(7, F),
                texture_smooth(8, F, FLAT),
                texture_smooth(9, F, FLAT),
                texture_smooth(10, F, FLAT),
                texture_uint(13, F),
                storage(15, F),
                texture_load(23, F),
            ],
            &[storage(0, F), storage(1, F), texture_smooth(2, F, FLAT), filtering(3, F), storage(4, F), NEAREST],
            &[uniform::<GpuSkyLight>(0, F), texture_smooth(1, F, FLAT)],
            &sample_bindings(F),
        ],
    },
    PassDesc {
        entry: "cs_shadow_bits",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 7,
        shader: &[COMMON, TYPES, SHADOW, FROXEL_GRID, COUNTED, NEAR, SHADOW_BITS],
        groups: BITS_GROUPS,
    },
    PassDesc {
        entry: "cs_light_kinds",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 1,
        shader: &[COMMON, KIND, KINDS],
        groups: &[&[
            uniform::<LightingInputs>(3, C),
            texture_depth(4, C),
            texture_load(7, C),
            texture_uint(13, C),
            storage_mut(15, C),
        ]],
    },
    PassDesc {
        entry: "cs_bits_turns",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 7,
        shader: &[COMMON, TYPES, SHADOW, FROXEL_GRID, COUNTED, NEAR, SHADOW_BITS, KEPT, KIND, TURNS_TEXT, include_str!("bits_turns.wgsl")],
        groups: &[
            &[
                uniform::<GpuView>(0, C),
                uniform::<GpuEnvironment>(1, C),
                uniform::<GpuFroxelView>(2, C),
                uniform::<LightingInputs>(3, C),
                texture_depth(4, C),
                texture_uint(6, C),
                texture_load(7, C),
                storage_texture(12, C, StorageTextureAccess::WriteOnly, BITS_FORMAT),
                storage_mut(14, C),
                storage_mut(15, C),
                texture_uint(16, C),
                texture_uint(17, C),
                texture_uint(18, C),
                storage_texture(19, C, StorageTextureAccess::WriteOnly, SURFACE_FORMAT),
            ],
            &[storage(0, C), storage(1, C), storage(4, C)],
            &[],
            &sample_bindings(C),
        ],
    },
    PassDesc {
        entry: "cs_direct_turns",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 7,
        shader: &[
            COMMON, TYPES, SHADOW, FROXEL_GRID, ARRIVING, BRDF, SKY_LIGHT, KIND, LIGHTING, KEPT, TURNS_TEXT,
            include_str!("direct_turns.wgsl"),
        ],
        groups: &[
            &[
                uniform::<GpuView>(0, C),
                uniform::<GpuEnvironment>(1, C),
                uniform::<GpuFroxelView>(2, C),
                uniform::<LightingInputs>(3, C),
                texture_depth(4, C),
                texture_load(5, C),
                texture_uint(6, C),
                texture_load(7, C),
                texture_uint(13, C),
                storage(15, C),
                texture_uint(16, C),
                texture_load(20, C),
                storage_texture(21, C, StorageTextureAccess::WriteOnly, HDR_FORMAT),
                texture_uint(22, C),
            ],
            &[
                storage(0, C),
                storage(1, C),
                texture_smooth(2, C, FLAT),
                filtering(3, C),
                storage(4, C),
                BindGroupLayoutEntry { visibility: C, ..NEAREST },
            ],
            &[uniform::<GpuSkyLight>(0, C)],
            &sample_bindings(C),
        ],
    },
    PassDesc {
        entry: "cs_shadow_bits",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 7,
        shader: &[COMMON, TYPES, SHADOW, FROXEL_GRID, COUNTED, NEAR, ONE_READ],
        groups: BITS_GROUPS,
    },
    PassDesc {
        entry: "cs_tile_bits",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 7,
        shader: &[COMMON, TYPES, SHADOW, FROXEL_GRID, ARRIVING, COUNTED, NEAR, ONE_READ, TILE_BITS_TEXT],
        groups: BITS_GROUPS,
    },
];

/// `LightingInputs` in lighting.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub(crate) struct LightingInputs {
    /// `GI_*`
    pub gi: u32,
    /// 1 for a face of a cube, 2 for one of a light probe.
    pub capture: u32,
    /// 1 if the pass before has listed the lamps of each tile.
    pub tile_lamps: u32,
    pub lights: u32,
    /// 1 if the frame before was one of the same view, for pixels that take turns.
    pub goes_on: u32,
    pub unused: [u32; 3],
}

/// The froxel grid of a view with `lights` lights.
pub fn froxel_view(view: &View3D, size: [u32; 2], lights: u32) -> GpuFroxelView {
    let camera = &view.camera;
    let size = Vec2::new(size[0] as f32, size[1] as f32);
    let wide = Vec2::new(size.x / size.y, 1.0) * (1.0 + 2.0 / size);
    let tan_half = match camera.projection {
        Projection3D::Perspective { fov } => wide * (fov.to_radians() * 0.5).tan(),
        Projection3D::Orthographic { height } => wide * height * -0.5,
    };
    let z_near = camera.near.clamp(0.01, 100.0);
    GpuFroxelView {
        view: Mat4::from_quat(camera.rotation.conjugate()).to_cols_array_2d(),
        tan_half: tan_half.into(),
        z_near,
        z_far: FROXEL_FAR,
        dims: FROXELS,
        light_count: lights.min(MAX_LIGHTS),
    }
}

/// Bind groups of a view, and the uniforms that only it knows.
struct ViewGroup {
    /// Of the scene and of the view.
    made_for: [u64; 2],
    /// Copied into `SceneResources::froxel_view` when the view is drawn.
    froxel: wgpu::Buffer,
    inputs: wgpu::Buffer,
    /// For even and odd frames, which only differ with `turns`.
    group: [wgpu::BindGroup; 2],
    /// Writes the bits that `group` reads.
    bits: wgpu::BindGroup,
    /// Sorts the tiles by what they need.
    sort: [wgpu::BindGroup; 2],
    turns: Option<Turns>,
}

/// What a view goes on from when its pixels take turns, see turns.wgsl. An even frame writes the first of two images each and
/// reads the second.
struct Turns {
    bits: [wgpu::BindGroup; 2],
    lit: [wgpu::BindGroup; 2],
    /// The last frame that wrote one, and the number of the slots its bits belong to.
    last: Option<[u32; 2]>,
}

/// Bind groups that hold as long as `SceneResources::generation` does.
struct SceneGroups {
    made_for: u64,
    masks: wgpu::BindGroup,
    lights: wgpu::BindGroup,
    shadows: wgpu::BindGroup,
    bits_lights: wgpu::BindGroup,
    bits_shadows: wgpu::BindGroup,
    /// Lights and shadows for `cs_direct_turns`.
    turns: Option<[wgpu::BindGroup; 2]>,
}

/// `LAMP_*` in shadow.wgsl.
const LAMP_SUN: u32 = 31;
/// `LEFT_SUN_SHADOW` in shadow.wgsl, and `LEFT_LAMP_SHADOWS` with `LEFT_LAMPS`. Without either of them there are no bits to find.
const LEFT_SUN_SHADOW: u32 = 1;
const LEFT_LAMP_SHADOWS: u32 = 2 + 4;
/// `ONE_READ_SUN` in one_read.wgsl.
const ONE_READ_SUN: u32 = 28;
const LAMP_OPEN: u32 = 32;
const LAMP_ALONE: u32 = 33;
const LAMP_MORE: u32 = 64;
/// How many there are from `LAMP_MORE` on. The last two bits of the word say something else.
const MORE_SLOTS: u32 = 30;

/// The slot of each light with shadows in the image of `cs_shadow_bits`. Two lights that can reach the same point never have
/// the same one.
struct LampSlots {
    /// One word a light.
    buffer: wgpu::Buffer,
    slots: Vec<u32>,
    /// The balls that the lights they were made for shine in, with a negative range for one without shadows.
    made_for: Vec<[f32; 4]>,
    /// There is a light with shadows.
    any: bool,
    /// Goes up when a light gets another slot, so bits of a frame before belong to others.
    changes: u32,
}

impl LampSlots {
    fn new(gpu: &Gpu) -> Self {
        let room = MAX_LIGHTS as usize;
        let buffer = storage_buffer(gpu, "light slots", u64::from(MAX_LIGHTS) * 4);
        Self { buffer, slots: Vec::with_capacity(room), made_for: Vec::with_capacity(room), any: false, changes: 0 }
    }

    /// Lights that stay where they are keep their slots, and cost nothing.
    fn update(&mut self, gpu: &Gpu, lights: &[GpuLight]) {
        let lights = lights.iter().take(MAX_LIGHTS as usize);
        let cones = lists_tiles() && crate::trial::MORE_SLOTS.on();
        let shape = |l: &GpuLight| {
            let [x, y, z, reach] = if cones { ball_of(l) } else { [l.position[0], l.position[1], l.position[2], l.range] };
            [x, y, z, if l.shadow != 0 { reach } else { -1.0 }]
        };
        if lights.clone().map(shape).eq(self.made_for.iter().copied()) {
            return;
        }
        self.made_for.clear();
        self.made_for.extend(lights.map(shape));
        let before = self.slots.clone();
        assign_slots(&self.made_for, free_slots(), &mut self.slots);
        self.changes += u32::from(before != self.slots);
        self.any = self.slots.iter().any(|slot| *slot != LAMP_OPEN);
        gpu.queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&self.slots));
    }
}

/// The smallest ball around all that a light reaches, `reach` in lights.wgsl: its middle and its radius.
fn ball_of(light: &GpuLight) -> [f32; 4] {
    let ([x, y, z], cos) = (light.position, light.cos_outer);
    if light.kind != LIGHT_SPOT || cos <= 0.0 {
        return [x, y, z, light.range];
    }
    // Past 45 degrees it is the one around the cone's cap.
    let half = 0.5 * light.range / cos;
    let (along, radius) = if cos > std::f32::consts::FRAC_1_SQRT_2 { (half, half) } else { (light.range * cos, light.range * (1.0 - cos * cos).sqrt()) };
    let [dx, dy, dz] = light.direction;
    [x + dx * along, y + dy * along, z + dz * along, radius]
}

/// Gives each sphere the first of the free slots that none before it has which it touches. `free` has a bit for each: the lower half
/// for those from 0 on and the upper one for those from `LAMP_MORE` on.
fn assign_slots(spheres: &[[f32; 4]], free: u64, slots: &mut Vec<u32>) {
    let bit_of = |slot: u32| match slot {
        LAMP_OPEN | LAMP_ALONE => 0,
        LAMP_MORE.. => 1u64 << (slot - LAMP_MORE + 32),
        _ => 1 << slot,
    };
    // Where a level is the longest, the fewest of them lie side by side.
    let extent = |axis: usize| {
        let along = spheres.iter().map(|sphere| sphere[axis]).filter(|at| at.is_finite());
        let (low, high) = along.fold((f32::MAX, f32::MIN), |(low, high), at| (low.min(at), high.max(at)));
        high - low
    };
    let axis = (0..3).max_by(|a, b| extent(*a).total_cmp(&extent(*b))).unwrap_or(0);
    let mut sorted: Vec<_> = (0..spheres.len() as u32).filter(|at| spheres[*at as usize][3] >= 0.0).collect();
    sorted.sort_unstable_by(|a, b| spheres[*a as usize][axis].total_cmp(&spheres[*b as usize][axis]));
    let longest = sorted.iter().map(|at| spheres[*at as usize][3]).fold(0.0, f32::max);
    slots.clear();
    for sphere in spheres {
        let [x, y, z, range] = sphere;
        if !(*range >= 0.0) {
            slots.push(LAMP_OPEN);
            continue;
        }
        let mut taken = !free;
        // A little more than what can touch it, for what adding rounds off.
        let far = (range + longest) * 1.001 + sphere[axis].abs() * 1e-6;
        let first = sorted.partition_point(|at| spheres[*at as usize][axis] < sphere[axis] - far);
        let beside = sorted[first..].iter().take_while(|at| spheres[**at as usize][axis] <= sphere[axis] + far);
        for at in beside {
            // Those behind it in the list have none yet.
            let (other, Some(slot)) = (&spheres[*at as usize], slots.get(*at as usize)) else { continue };
            let [dx, dy, dz] = [other[0] - x, other[1] - y, other[2] - z];
            let reach = other[3] + range;
            if dx * dx + dy * dy + dz * dz < reach * reach {
                taken |= bit_of(*slot);
            }
        }
        slots.push(match taken.trailing_ones() {
            64 => LAMP_ALONE,
            slot @ 32.. => slot - 32 + LAMP_MORE,
            slot => slot,
        });
    }
}

fn compute(gpu: &Gpu, at: usize, layouts: &[wgpu::BindGroupLayout], constants: &[(&str, f64)]) -> wgpu::ComputePipeline {
    let pass = &PASSES[at];
    gpu.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(pass.entry),
        layout: Some(&pass.pipeline_layout(&gpu.device, layouts)),
        module: &own_shader(&gpu.device, pass.module()),
        entry_point: Some(pass.entry),
        compilation_options: wgpu::PipelineCompilationOptions {
            constants,
            // It clears what it adds to by itself, all at once in place of one after the other.
            zero_initialize_workgroup_memory: at != TILE_BITS,
        },
        cache: None,
    })
}

/// What reads shadows.
struct Shadowed {
    lit: wgpu::RenderPipeline,
    bits: wgpu::ComputePipeline,
    /// The bits and the light for pixels that take turns, with [`crate::trial::LIGHT_TURNS`].
    turns: Option<[wgpu::ComputePipeline; 2]>,
}

impl Shadowed {
    fn new(gpu: &Gpu, layouts: &[Vec<wgpu::BindGroupLayout>], constants: &[(&str, f64)]) -> Self {
        // The sky has depth 0, and the triangle lies there too. The shader says how much of what is in the image stays.
        let (behind, kept) = (wgpu::CompareFunction::Less, wgpu::BlendFactor::SrcAlpha);
        let module = own_shader(&gpu.device, PASSES[LIT].module());
        Self {
            lit: over_hdr(gpu, &PASSES[LIT], &module, &layouts[LIT], behind, kept, constants),
            bits: compute(gpu, bits_pass(), &layouts[BITS], constants),
            turns: takes_turns().then(|| [BITS_TURNS, LIT_TURNS].map(|pass| compute(gpu, pass, &layouts[pass], constants))),
        }
    }
}

/// Lighting once more, compiled for each kind of tile.
struct Kinds {
    sort: wgpu::ComputePipeline,
    lit: Vec<wgpu::RenderPipeline>,
}

impl Kinds {
    fn new(gpu: &Gpu, layouts: &[Vec<wgpu::BindGroupLayout>], plants: bool) -> Self {
        let module = own_shader(&gpu.device, PASSES[LIT].module());
        let lit = |kind: u32| {
            let constants = [("SHADOW_PLANTS", f64::from(u8::from(plants))), ("LIGHT_KIND", f64::from(kind))];
            let (behind, kept) = (wgpu::CompareFunction::Less, wgpu::BlendFactor::SrcAlpha);
            over_hdr(gpu, &PASSES[LIT], &module, &layouts[LIT], behind, kept, &constants)
        };
        Self { sort: compute(gpu, SORT, &layouts[SORT], &[]), lit: (0..DRAWN_KINDS).map(lit).collect() }
    }
}

pub struct Light {
    layouts: Vec<Vec<wgpu::BindGroupLayout>>,
    masks: wgpu::ComputePipeline,
    still: Shadowed,
    /// The same with the shadows of plants that sway.
    swaying: Late<Shadowed>,
    /// With [`crate::trial::LIGHT_KINDS`], without and with the shadows of plants that sway.
    kinds: [Late<Kinds>; 2],
    /// With [`crate::trial::LEAVE_OUT`] and [`crate::trial::LIGHT_COUNTS`], and what they were at.
    tried: Option<([u32; 3], Shadowed)>,
    counts: counts::Counts,
    slots: LampSlots,
    table: wgpu::TextureView,
    /// Fills the table, once.
    make_table: Option<(wgpu::ComputePipeline, wgpu::BindGroup)>,
    sampler: wgpu::Sampler,
    nearest: wgpu::Sampler,
    /// The shaders were made with [`crate::trial::TILE_LAMPS`] or [`crate::trial::TILE_LIST`], and each tile has a list of its lamps.
    tile_lamps: bool,
    /// The same with [`crate::trial::LIGHT_TURNS`].
    turns: bool,
    /// In the place of the light that turns keep.
    no_direct: Target,
    atmosphere: Atmosphere,
    views: Vec<Option<ViewGroup>>,
    scene: Option<SceneGroups>,
    /// With the generation of the maps, for lighting and for `cs_direct_turns`.
    sky: Option<(u64, [wgpu::BindGroup; 2])>,
}

impl Light {
    pub fn new(gpu: &Gpu) -> Self {
        let layouts: Vec<_> = PASSES.iter().map(|pass| pass.bind_group_layouts(&gpu.device)).collect();
        let table = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("BRDF table"),
            size: wgpu::Extent3d { width: TABLE_SIZE, height: TABLE_SIZE, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TABLE_FORMAT,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let table = table.create_view(&Default::default());
        let into_table = bind(gpu, "BRDF table", &layouts[TABLE][0], &[(0, BindingResource::TextureView(&table))]);
        Self {
            masks: compute(gpu, MASKS, &layouts[MASKS], &[]),
            still: Shadowed::new(gpu, &layouts, &[]),
            swaying: Late::default(),
            kinds: Default::default(),
            tried: None,
            counts: counts::Counts::new(gpu),
            slots: LampSlots::new(gpu),
            make_table: Some((compute(gpu, TABLE, &layouts[TABLE], &[]), into_table)),
            table,
            sampler: linear_sampler(gpu),
            nearest: gpu.device.create_sampler(&wgpu::SamplerDescriptor { label: Some("nearest"), ..Default::default() }),
            tile_lamps: lists_tiles() || (crate::trial::TILE_LAMPS.on() && !crate::trial::ONE_READ.on()),
            turns: takes_turns(),
            no_direct: Target::new(gpu, "no kept light", [1, 1], 1, HDR_FORMAT, wgpu::TextureUsages::empty()),
            atmosphere: Atmosphere::new(gpu),
            views: vec![],
            scene: None,
            sky: None,
            layouts,
        }
    }

    /// What the sky needs, ahead of the first frame with one, and what plants need if there are some or `always`.
    pub fn make(&mut self, gpu: &Gpu, world: &RenderWorld3D, always: bool) {
        self.atmosphere.make(gpu);
        let sways = world.instances.iter().any(|instance| instance.flags & INSTANCE_SWAYS != 0);
        self.swaying.prepare(always || sways, || Shadowed::new(gpu, &self.layouts, WITH_PLANTS));
        for (kinds, plants) in self.kinds.iter_mut().zip([false, true]) {
            let needed = crate::trial::LIGHT_KINDS.on() && (always || plants == sways);
            kinds.prepare(needed, || Kinds::new(gpu, &self.layouts, plants));
        }
    }

    pub fn is_making(&self) -> bool {
        self.swaying.is_making() || self.kinds.iter().any(Late::is_making)
    }

    /// Whether the pixels of a view take turns. A face of a cube has no frame before it, and an orthographic view is one of an
    /// editor.
    fn takes_turns(&self, ctx: &FrameContext<'_>) -> bool {
        self.turns && !ctx.targets.capture && matches!(ctx.view.camera.projection, Projection3D::Perspective { .. })
    }

    fn view_group(&self, ctx: &FrameContext<'_>) -> ViewGroup {
        use BindingResource::TextureView;
        let (gpu, targets, scene) = (ctx.gpu, &*ctx.targets, &*ctx.scene);
        let froxel = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("froxel view of a view"),
            size: size_of::<GpuFroxelView>() as u64,
            usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let inputs = uniform_buffer(gpu, "lighting inputs", size_of::<LightingInputs>() as u64);
        let made = |label, format| Target::new(gpu, label, targets.size, 1, format, wgpu::TextureUsages::STORAGE_BINDING);
        let bits_image = || made("lights that reach a pixel", BITS_FORMAT);
        let bits = bits_image();
        // The bits, the surfaces and the light of the other frame of two.
        let kept = self.takes_turns(ctx).then(|| {
            [bits.clone(), bits_image()].map(|bits| [bits, made("surfaces of a frame", SURFACE_FORMAT), made("kept light", HDR_FORMAT)])
        });
        // A bit for each lamp there may be, for every 8 x 8 pixels, and behind them a word for the kind of each.
        let tiles = u64::from(targets.size[0].div_ceil(8)) * u64::from(targets.size[1].div_ceil(8));
        let list = tiles * (4 + if self.tile_lamps { u64::from(MAX_LIGHTS / 8) } else { 0 });
        let list = storage_buffer(gpu, "lamps in a tile", list);
        let to_bits = [
            (0, targets.uniform.as_entire_binding()),
            (1, scene.environment.as_entire_binding()),
            (2, scene.froxel_view.as_entire_binding()),
            (4, TextureView(&targets.depth.view)),
            (6, TextureView(&targets.gb_normal.view)),
            (7, TextureView(&targets.gb_params.view)),
            (12, TextureView(&bits.view)),
            (14, self.counts.buffer.as_entire_binding()),
            (15, list.as_entire_binding()),
        ];
        // The bits and the light that a frame of either kind has made.
        let [even, odd] = [0, 1].map(|now| kept.as_ref().map_or((&bits.view, &self.no_direct.view), |kept| (&kept[now][0].view, &kept[now][2].view)));
        let sort = [even, odd].map(|(bits, _)| {
            let to_sort = [
                (3, inputs.as_entire_binding()),
                (4, TextureView(&targets.depth.view)),
                (7, TextureView(&targets.gb_params.view)),
                (13, TextureView(bits)),
                (15, list.as_entire_binding()),
            ];
            bind(gpu, "kinds of light", &self.layouts[SORT][0], &to_sort)
        });
        let entries = |(bits, direct)| [
            (0, targets.uniform.as_entire_binding()),
            (1, scene.environment.as_entire_binding()),
            (2, scene.froxel_view.as_entire_binding()),
            (3, inputs.as_entire_binding()),
            (4, TextureView(&targets.depth.view)),
            (5, TextureView(&targets.gb_color.view)),
            (6, TextureView(&targets.gb_normal.view)),
            (7, TextureView(&targets.gb_params.view)),
            (8, TextureView(&targets.occlusion)),
            (9, TextureView(&targets.indirect)),
            (10, TextureView(&targets.reflections)),
            (13, TextureView(bits)),
            (15, list.as_entire_binding()),
            (23, TextureView(direct)),
        ];
        let group = [even, odd].map(|images| bind(gpu, "lighting view", &self.layouts[LIT][0], &entries(images)));
        let turns = kept.as_ref().map(|kept| {
            let of = |now: usize| {
                let ([bits, surface, light], [bits_before, surface_before, light_before]) = (&kept[now], &kept[1 - now]);
                let same = [
                    (0, targets.uniform.as_entire_binding()),
                    (1, scene.environment.as_entire_binding()),
                    (2, scene.froxel_view.as_entire_binding()),
                    (3, inputs.as_entire_binding()),
                    (4, TextureView(&targets.depth.view)),
                    (6, TextureView(&targets.gb_normal.view)),
                    (7, TextureView(&targets.gb_params.view)),
                    (15, list.as_entire_binding()),
                    (16, TextureView(&targets.motion.view)),
                ];
                let to_bits = [
                    (12, TextureView(&bits.view)),
                    (14, self.counts.buffer.as_entire_binding()),
                    (17, TextureView(&bits_before.view)),
                    (18, TextureView(&surface_before.view)),
                    (19, TextureView(&surface.view)),
                ];
                let to_light = [
                    (5, TextureView(&targets.gb_color.view)),
                    (13, TextureView(&bits.view)),
                    (20, TextureView(&light_before.view)),
                    (21, TextureView(&light.view)),
                    (22, TextureView(&surface.view)),
                ];
                let bits = [&same[..], &to_bits].concat();
                let lit = [&same[..], &to_light].concat();
                [
                    bind(gpu, "lights that reach a pixel in turns", &self.layouts[BITS_TURNS][0], &bits),
                    bind(gpu, "light in turns", &self.layouts[LIT_TURNS][0], &lit),
                ]
            };
            let [[even_bits, even_lit], [odd_bits, odd_lit]] = [of(0), of(1)];
            Turns { bits: [even_bits, odd_bits], lit: [even_lit, odd_lit], last: None }
        });
        let bits = bind(gpu, "lights that reach a pixel", &self.layouts[BITS][0], &to_bits);
        ViewGroup { made_for: [scene.generation(), targets.generation()], froxel, inputs, group, bits, sort, turns }
    }

    fn scene_groups(&self, gpu: &Gpu, scene: &SceneResources) -> SceneGroups {
        let (lights, masks) = (scene.lights.as_entire_binding(), scene.light_masks.as_entire_binding());
        let to_mask = [(0, scene.froxel_view.as_entire_binding()), (1, lights.clone()), (2, masks.clone())];
        let to_light = [
            (0, lights.clone()),
            (1, masks.clone()),
            (2, BindingResource::TextureView(&self.table)),
            (3, BindingResource::Sampler(&self.sampler)),
            (4, self.slots.buffer.as_entire_binding()),
            (5, BindingResource::Sampler(&self.nearest)),
        ];
        let to_bits = [(0, lights), (1, masks), (4, self.slots.buffer.as_entire_binding())];
        let shadows = |pass: usize| {
            gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("shadows"),
                layout: &self.layouts[pass][3],
                entries: &sample_entries(scene),
            })
        };
        SceneGroups {
            made_for: scene.generation(),
            masks: bind(gpu, "light masks", &self.layouts[MASKS][0], &to_mask),
            lights: bind(gpu, "lights", &self.layouts[LIT][1], &to_light),
            shadows: shadows(LIT),
            bits_lights: bind(gpu, "lights of a pixel", &self.layouts[BITS][1], &to_bits),
            bits_shadows: shadows(BITS),
            turns: self.turns.then(|| [bind(gpu, "lights in turns", &self.layouts[LIT_TURNS][1], &to_light), shadows(LIT_TURNS)]),
        }
    }

    /// Makes what the view needs again, if something behind it was replaced.
    fn refresh(&mut self, ctx: &FrameContext<'_>) {
        if self.scene.as_ref().is_none_or(|s| s.made_for != ctx.scene.generation()) {
            self.scene = Some(self.scene_groups(ctx.gpu, ctx.scene));
        }
        self.views.resize_with(view_slots(ctx), || None);
        let made_for = [ctx.scene.generation(), ctx.targets.generation()];
        let takes_turns = self.takes_turns(ctx);
        if self.views[ctx.view_index].as_ref().is_none_or(|v| v.made_for != made_for || v.turns.is_some() != takes_turns) {
            self.views[ctx.view_index] = Some(self.view_group(ctx));
        }
        let maps = &ctx.scene.sky;
        if self.sky.as_ref().is_none_or(|(made_for, _)| *made_for != maps.generation()) {
            let entries = [(0, maps.light.as_entire_binding()), (1, BindingResource::TextureView(&maps.sky_map))];
            let groups = [
                bind(ctx.gpu, "sky light", &self.layouts[LIT][2], &entries),
                bind(ctx.gpu, "sky light in turns", &self.layouts[LIT_TURNS][2], &entries[..1]),
            ];
            self.sky = Some((maps.generation(), groups));
        }
    }

    /// What was counted some frames ago, or nothing while nobody counts.
    pub fn receive_counts(&self, found: &mut Vec<crate::api::LightCount>) {
        self.counts.receive(found);
        if !crate::trial::LIGHT_COUNTS.on() {
            found.clear();
        }
    }

    /// Fills `SceneResources::sky` for the view, and then marks for each froxel the lights that may reach it.
    pub fn masks(&mut self, ctx: &mut FrameContext<'_>) {
        self.atmosphere.update(ctx);
        let lamps = ctx.scene.lamps.now(ctx.world);
        let count = lamps.len() as u32;
        self.slots.update(ctx.gpu, lamps);
        self.refresh(ctx);
        let (Some(scene), Some(view)) = (&self.scene, &self.views[ctx.view_index]) else { return };
        let froxel = froxel_view(ctx.view, ctx.targets.size, count);
        ctx.write(&view.froxel, bytemuck::bytes_of(&froxel));
        let size = size_of::<GpuFroxelView>() as u64;
        ctx.encoder.copy_buffer_to_buffer(&view.froxel, 0, &ctx.scene.froxel_view, 0, size);
        let mut pass =
            ctx.encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("light masks"), timestamp_writes: None });
        if let Some((pipeline, group)) = self.make_table.take() {
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(TABLE_SIZE / 8, TABLE_SIZE / 8, 1);
        }
        if froxel.light_count > 0 {
            pass.set_pipeline(&self.masks);
            pass.set_bind_group(0, &scene.masks, &[]);
            pass.dispatch_workgroups(FROXELS.iter().product(), 1, 1);
        }
    }

    /// Adds the light of the sun, the lights, the sky and whatever other folders left in `ViewResources` to the emissive
    /// light in the HDR image.
    pub fn lighting(&mut self, ctx: &mut FrameContext<'_>) {
        self.refresh(ctx);
        let (Some(scene), Some(view), Some((_, sky))) = (&self.scene, &mut self.views[ctx.view_index], &self.sky) else { return };
        // Not before, because the steps since the masks may have replaced an image, and then the inputs are new and empty.
        let gi = ctx.environment().gi_mode.min(ctx.view.settings.gi as u32);
        // The faces of the light probes come right behind the views of the world.
        let for_probe = ctx.view_index == ctx.world.views.len();
        let capture = if ctx.targets.capture { 1 + u32::from(for_probe) } else { 0 };
        let sun = ctx.environment().flags & SUN_SHADOWS != 0;
        let lights = ctx.scene.lamps.now(ctx.world).len() as u32;
        let list = self.tile_lamps && lights != 0;
        let mut goes_on = false;
        if let Some(turns) = &mut view.turns {
            let last = turns.last.replace([ctx.frame, self.slots.changes]);
            goes_on = !ctx.view.cut && last == Some([ctx.frame.wrapping_sub(1), self.slots.changes]);
        }
        let inputs = LightingInputs { gi, capture, tile_lamps: list.into(), lights, goes_on: goes_on.into(), unused: [0; 3] };
        ctx.write(&view.inputs, bytemuck::bytes_of(&inputs));
        let now = (ctx.frame & 1) as usize;
        let mut shadowed = &self.still;
        ctx.scene.finds_plants &= crate::trial::PLANT_SHADOWS.on();
        if ctx.scene.plants_sway && crate::trial::PLANT_SHADOWS.on() {
            let layouts = self.layouts.clone();
            if let Some(swaying) = self.swaying.get(ctx.gpu, move |gpu| Shadowed::new(gpu, &layouts, WITH_PLANTS)) {
                shadowed = swaying;
                ctx.scene.finds_plants = true;
            }
        }
        // Not for the faces of a cube, or the probes would have another light and begin again.
        let counting = crate::trial::LIGHT_COUNTS.on() && capture == 0 && ctx.view_index == 0;
        let left = if capture == 0 { crate::trial::LEAVE_OUT.get() as u32 } else { 0 };
        if counting || left != 0 {
            let wanted = [left, counting.into(), ctx.scene.finds_plants.into()];
            if self.tried.as_ref().is_none_or(|(made, _)| *made != wanted) {
                let [left, counts, plants] = wanted.map(f64::from);
                let constants = [("LEAVE_OUT", left), ("COUNTS_READS", counts), ("SHADOW_PLANTS", plants)];
                self.tried = Some((wanted, Shadowed::new(ctx.gpu, &self.layouts, &constants)));
            }
            shadowed = self.tried.as_ref().map_or(shadowed, |(_, made)| made);
        }
        if counting {
            self.counts.begin(ctx.encoder);
        }
        let mut kinds = None;
        if crate::trial::LIGHT_KINDS.on() && capture == 0 && left == 0 {
            let (layouts, plants) = (self.layouts.clone(), ctx.scene.finds_plants);
            kinds = self.kinds[usize::from(plants)].get(ctx.gpu, move |gpu| Kinds::new(gpu, &layouts, plants)).map(|made| &*made);
        }
        let [width, height] = ctx.targets.size;
        if let (Some(turns), Some([bits, lit]), Some([lights, shadows])) = (&view.turns, &shadowed.turns, &scene.turns) {
            let begin = |encoder: &mut wgpu::CommandEncoder, label| {
                encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(label), timestamp_writes: None }).forget_lifetime()
            };
            let mut pass = begin(ctx.encoder, "shadow bits");
            pass.set_pipeline(bits);
            pass.set_bind_group(0, &turns.bits[now], &[]);
            pass.set_bind_group(1, &scene.bits_lights, &[]);
            pass.set_bind_group(3, &scene.bits_shadows, &[]);
            pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
            drop(pass);
            ctx.part("lighting: shadow bits");
            let mut pass = begin(ctx.encoder, "direct light");
            pass.set_pipeline(lit);
            pass.set_bind_group(0, &turns.lit[now], &[]);
            pass.set_bind_group(1, lights, &[]);
            pass.set_bind_group(2, &sky[1], &[]);
            pass.set_bind_group(3, shadows, &[]);
            pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
            drop(pass);
            ctx.part("lighting: light in turns");
        } else if (sun && left & LEFT_SUN_SHADOW == 0) || (self.slots.any && left & LEFT_LAMP_SHADOWS == 0) || list || counting {
            let mut pass = ctx
                .encoder
                .begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("shadow bits"), timestamp_writes: None });
            pass.set_pipeline(&shadowed.bits);
            pass.set_bind_group(0, &view.bits, &[]);
            pass.set_bind_group(1, &scene.bits_lights, &[]);
            pass.set_bind_group(3, &scene.bits_shadows, &[]);
            pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
            drop(pass);
            ctx.part("lighting: shadow bits");
        }
        if counting {
            self.counts.end(ctx.gpu, ctx.encoder);
        }
        if let Some(kinds) = kinds {
            let mut pass = ctx
                .encoder
                .begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("light kinds"), timestamp_writes: None });
            pass.set_pipeline(&kinds.sort);
            pass.set_bind_group(0, &view.sort[now], &[]);
            pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
            drop(pass);
            ctx.part("lighting: kinds");
        }
        let mut pass = begin_over_hdr(ctx.encoder, ctx.targets, "lighting");
        pass.set_bind_group(0, &view.group[now], &[]);
        pass.set_bind_group(1, &scene.lights, &[]);
        pass.set_bind_group(2, &sky[0], &[]);
        pass.set_bind_group(3, &scene.shadows, &[]);
        // Each of them leaves out the tiles of the others.
        for lit in kinds.map_or(std::slice::from_ref(&shadowed.lit), |kinds| &kinds.lit) {
            pass.set_pipeline(lit);
            pass.draw(0..3, 0..1);
        }
        drop(pass);
        ctx.part("lighting: drawing");
    }
}
