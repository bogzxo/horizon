//! Light masks and deferred lighting (plan section 7.1).
//!
//! Units are physical: lux for the sun, candela for omni and spot lights, and candela a square metre in the HDR
//! image. Every colour is linear.

mod bend;
mod counts;
mod sorting;
mod turns;
pub mod places;
#[cfg(not(target_arch = "wasm32"))]
mod ray_lamps;
#[cfg(not(target_arch = "wasm32"))]
pub use ray_lamps::TRACED as RAY_LAMPS;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod tests;

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2};
use horizon_graphics::own_shader;
use horizon_nanite::gpu::{CLASS_FABRIC, GpuEnvironment, GpuFroxelView, GpuLight, GpuView, INSTANCE_SWAYS, LIGHT_SPOT, SUN_SHADOWS};
use horizon_gpu::{BindGroupLayoutEntry, BindingResource, ShaderStages, StorageTextureAccess, TextureViewDimension};

use crate::at_once::{array_at_once, join};
use crate::capture::view_slots;
use crate::frame::FrameContext;
use crate::late::{First, Late};
use crate::pass::*;
use crate::inputs::Input;
use crate::resources::{FROXELS, Gpu, MAX_LIGHTS, SceneResources, storage_buffer, uniform_buffer};
use crate::shaders::{CLOUDS, COMMON, KEPT, LIGHTING, LIGHTS, SHADOW, TYPES};
use crate::shadow::{sample_bindings, sample_entries};
use crate::sky::atmosphere::{Atmosphere, linear_sampler};
use crate::sky::{GpuSkyLight, SKY_LIGHT, TABLE_FORMAT, bind, filtering, over_hdr, texture_smooth};
use crate::{Projection3D, RenderWorld3D, View3D};

/// The grid of the light masks. A pass that reads them declares `froxel` and calls `froxel_of`.
pub const FROXEL_GRID: &str = include_str!("froxels.wgsl");
pub const ARRIVING: &str = include_str!("arriving.wgsl");
/// The answer of a surface to light, without bindings.
pub const BRDF: &str = include_str!("brdf.wgsl");
/// The answers of fabric, skin and brushed metal. Goes after `BRDF` and in front of `LIGHTING`.
pub const RESPONSES: &str = include_str!("responses.wgsl");
const SHADOW_BITS: &str = include_str!("shadow_bits.wgsl");
const TILE_REACH: &str = concat!(
    include_str!("tile_reach.wgsl"),
    "\nfn comes_through(i: u32, from_here: Asking) -> bool { return lamp_map_visibility(i,from_here); }\n",
);
const HIDDEN: &str = include_str!("hidden.wgsl");
const TILE_BITS: &str = include_str!("tile_bits.wgsl");
const TILE_WORK: &str = include_str!("tile_work.wgsl");
const TURNS: &str = include_str!("turns.wgsl");
const PAST_BITS: &str = include_str!("past_bits.wgsl");
const COUNTED: &str = include_str!("counted.wgsl");
const BRDF_TABLE: &str = include_str!("brdf_table.wgsl");

const C: ShaderStages = ShaderStages::COMPUTE;
const F: ShaderStages = ShaderStages::FRAGMENT;
const FLAT: TextureViewDimension = TextureViewDimension::D2;
/// One shader for all pixels, for a test that compares it with two.
static WHOLE: AtomicBool = AtomicBool::new(false);
const NEAREST: BindGroupLayoutEntry = BindGroupLayoutEntry {
    binding: 5,
    visibility: F,
    ty: horizon_gpu::BindingType::Sampler(horizon_gpu::SamplerBindingType::NonFiltering),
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
const SORTED: usize = 5;
const CHANGED: usize = 6;
const BEND: usize = 7;
/// What `filter_places` in shadow_bits.wgsl takes, two places in each. See [`filter_places`].
type FilterPlaces = [[f32; 4]; 40];
/// A bit for each lamp that reaches a pixel, and four for the sun.
const BITS_FORMAT: horizon_gpu::TextureFormat = crate::resources::VISIBILITY_FORMAT;
const BITS_GROUPS: &[&[BindGroupLayoutEntry]] = &[
    &[
        uniform::<GpuView>(0, C),
        uniform::<GpuEnvironment>(1, C),
        uniform::<GpuFroxelView>(2, C),
        uniform::<FilterPlaces>(3, C),
        texture_depth(4, C),
        uniform::<LightingInputs>(5, C),
        texture_load(11, C),
        texture_uint(6, C),
        texture_load(7, C),
        storage_texture(12, C, StorageTextureAccess::WriteOnly, BITS_FORMAT),
        storage_mut(14, C),
        storage_mut(15, C),
    ],
    // The lamps are there twice, for the switch `uniform_views`.
    &[storage(0, C), storage(1, C), storage(4, C), uniform::<[GpuLight; MAX_LIGHTS as usize]>(8, C)],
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
        shader: &[COMMON, TYPES, SHADOW, FROXEL_GRID, ARRIVING, BRDF, RESPONSES, SKY_LIGHT, CLOUDS, LIGHTING],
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
                texture_load(11, F),
                texture_uint(13, F),
                texture_uint(14, F),
                storage(15, F),
                texture_load(16, F),
            ],
            &[storage(0, F), storage(1, F), texture_smooth(2, F, FLAT), filtering(3, F), storage(4, F), NEAREST, uniform::<[GpuLight; MAX_LIGHTS as usize]>(8, F)],
            &[uniform::<GpuSkyLight>(0, F), texture_smooth(1, F, FLAT)],
            &sample_bindings(F),
        ],
    },
    PassDesc {
        entry: "cs_tile_bits",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 7,
        shader: &[COMMON, TYPES, SHADOW, FROXEL_GRID, ARRIVING, COUNTED, SHADOW_BITS, TILE_REACH, HIDDEN, CLOUDS, TILE_BITS],
        groups: BITS_GROUPS,
    },
    // This and the next one only run with `trial::SORT_TILES`.
    PassDesc {
        entry: "cs_sort_tiles",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 6,
        shader: &[COMMON, TYPES, SHADOW, FROXEL_GRID, ARRIVING, SHADOW_BITS, TILE_REACH, TILE_WORK, KEPT, TURNS, PAST_BITS, include_str!("sort_tiles.wgsl")],
        groups: &[
            &[
                uniform::<GpuView>(0, C),
                uniform::<GpuEnvironment>(1, C),
                uniform::<GpuFroxelView>(2, C),
                texture_depth(4, C),
                texture_uint(6, C),
                texture_load(7, C),
                storage_mut(15, C),
                storage_mut(16, C),
                BindGroupLayoutEntry { binding: 17, visibility: C, ..NEAREST },
                texture_load(5, C),
                texture_uint(8, C),
                texture_uint(9, C),
                texture_uint(10, C),
                uniform::<turns::GpuTurns>(11, C),
                storage(18, C),
            ],
            &[storage(0, C), storage(1, C), storage(4, C), uniform::<[GpuLight; MAX_LIGHTS as usize]>(8, C)],
        ],
    },
    PassDesc {
        entry: "cs_sorted_bits",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 5,
        shader: &[COMMON, TYPES, SHADOW, FROXEL_GRID, ARRIVING, SHADOW_BITS, TILE_REACH, TILE_WORK, KEPT, PAST_BITS, include_str!("sorted_bits.wgsl")],
        groups: &[
            &[
                uniform::<GpuView>(0, C),
                uniform::<GpuEnvironment>(1, C),
                uniform::<GpuFroxelView>(2, C),
                uniform::<FilterPlaces>(3, C),
                texture_depth(4, C),
                texture_uint(6, C),
                texture_load(7, C),
                storage_texture(12, C, StorageTextureAccess::WriteOnly, BITS_FORMAT),
                storage(16, C),
                texture_uint(8, C),
                texture_uint(9, C),
                texture_uint(10, C),
                storage_texture(13, C, StorageTextureAccess::WriteOnly, turns::SURFACE_FORMAT),
            ],
            &[storage(0, C), storage(4, C), uniform::<[GpuLight; MAX_LIGHTS as usize]>(8, C)],
            &[],
            &sample_bindings(C),
        ],
    },
    // This one only with `trial::SHADOW_TURNS` or `trial::LIGHT_TURNS`.
    PassDesc {
        entry: "cs_changed_lamps",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 4,
        shader: &[COMMON, TYPES, SHADOW, TURNS, include_str!("changed_lamps.wgsl")],
        groups: &[
            &[uniform::<turns::GpuTurns>(0, C), uniform::<[[u32; 4]; 2160]>(1, C), storage_mut(2, C), storage_mut(3, C)],
            &[],
            &[],
            &sample_bindings(C),
        ],
    },
    bend::PASS,
];

/// `LightingInputs` in lighting.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub(crate) struct LightingInputs {
    /// `GI_*`
    pub gi: u32,
    /// 1 for a face of a cube, 2 for one of a light probe.
    pub capture: u32,
    /// 1 if plain pixels are left to [`Light::plain`].
    pub split: u32,
    /// 1 if fabric, skin and brushed metal are left to [`Light::responses`].
    pub own_light: u32,
    /// Bit zero marks a valid sun visibility image. Bit one marks Bend contacts.
    pub contact: u32,
    pub reserved: [u32; 3],
}

/// Skies of which the bind groups are kept: that of the views, and those of the faces.
const SKIES: usize = 6;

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
    froxel: Input,
    inputs: Input,
    contacts: Option<bend::Contacts>,
    #[cfg(not(target_arch = "wasm32"))]
    traced: Option<crate::rays::RaySun>,
    #[cfg(not(target_arch = "wasm32"))]
    irradiance: Option<horizon_gpu::TextureView>,
    /// For each of `ViewResources::indirect`.
    groups: [horizon_gpu::BindGroup; 2],
    /// Writes the bits that `groups` read.
    bits: horizon_gpu::BindGroup,
    /// The lights of each tile, which `groups` read too.
    list: horizon_gpu::Buffer,
}

/// Bind groups that hold as long as `SceneResources::generation` does.
struct SceneGroups {
    made_for: u64,
    masks: horizon_gpu::BindGroup,
    lights: horizon_gpu::BindGroup,
    shadows: horizon_gpu::BindGroup,
    bits_lights: horizon_gpu::BindGroup,
    bits_shadows: horizon_gpu::BindGroup,
    sort_lights: horizon_gpu::BindGroup,
    sorted_lights: horizon_gpu::BindGroup,
    sorted_shadows: horizon_gpu::BindGroup,
}

/// `LAMP_*` in shadow.wgsl.
const LAMP_SUN: u32 = 28;
/// `LEFT_SUN_SHADOW` in shadow.wgsl, and `LEFT_LAMP_SHADOWS` with `LEFT_LAMPS`. Without either of them there are no bits to find.
const LEFT_SUN_SHADOW: u32 = 1;
const LEFT_LAMP_SHADOWS: u32 = 2 + 4;
const LEFT_LAMPS: u32 = 4;
const LAMP_OPEN: u32 = 32;
const LAMP_ALONE: u32 = 33;
const LAMP_MORE: u32 = 64;
/// How many there are from `LAMP_MORE` on. The last two bits of the word say something else.
const MORE_SLOTS: u32 = 30;
/// All of them, as [`assign_slots`] takes them.
const SLOTS: u64 = ((1 << LAMP_SUN) - 1) | (((1 << MORE_SLOTS) - 1) << 32);

/// The slot of each light with shadows in the image of `cs_tile_bits`. Two lights that can reach the same point never have
/// the same one.
struct LampSlots {
    /// One word a light.
    buffer: horizon_gpu::Buffer,
    slots: Vec<u32>,
    /// The balls that the lights they were made for shine in, with a negative range for one without shadows.
    made_for: Vec<[f32; 4]>,
    /// The slots there are, a bit for each.
    free: u64,
    /// There is a light with shadows.
    any: bool,
    /// Goes up when a light gets another slot, so bits of a frame before belong to others.
    changes: u32,
}

impl LampSlots {
    fn new(gpu: &Gpu) -> Self {
        let room = MAX_LIGHTS as usize;
        let buffer = storage_buffer(gpu, "light slots", u64::from(MAX_LIGHTS) * 4);
        Self { buffer, slots: Vec::with_capacity(room), made_for: Vec::with_capacity(room), any: false, changes: 0, free: SLOTS }
    }

    /// Lights that stay where they are keep their slots, and cost nothing.
    fn update(&mut self, gpu: &Gpu, lights: &[GpuLight]) {
        let lights = lights.iter().take(MAX_LIGHTS as usize);
        let shape = |l: &GpuLight| {
            let [x, y, z, reach] = ball_of(l);
            [x, y, z, if l.shadow != 0 { reach } else { -1.0 }]
        };
        // The last bit of the second word says something else of the tile then, `TILE_IS_OLD` in past_bits.wgsl.
        let free = if crate::trial::LIGHT_TURNS.on() { SLOTS & !(1 << (31 + MORE_SLOTS)) } else { SLOTS };
        if std::mem::replace(&mut self.free, free) == free && lights.clone().map(shape).eq(self.made_for.iter().copied()) {
            return;
        }
        self.made_for.clear();
        self.made_for.extend(lights.map(shape));
        let before = self.slots.clone();
        assign_slots(&self.made_for, free, &mut self.slots);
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

/// `TILE` and `SUN_TILE` as shadow_bits.wgsl has them, so that they stand in one place only.
fn filter_places() -> Vec<[f32; 2]> {
    let table = |name: &str| {
        let text = SHADOW_BITS.split_once(name).map_or("", |(_, rest)| rest.split(';').next().unwrap_or(""));
        let place = |text: &str| {
            let (x, rest) = text.split_once(", ")?;
            Some([x.parse().ok()?, rest.split_once(')')?.0.parse().ok()?])
        };
        text.split("vec2<f32>(").filter_map(place).collect::<Vec<_>>()
    };
    ["const TILE = ", "const SUN_TILE = "].into_iter().flat_map(table).collect()
}

fn compute(gpu: &Gpu, at: usize, layouts: &[horizon_gpu::BindGroupLayout], constants: &[(&str, f64)]) -> horizon_gpu::ComputePipeline {
    let pass = &PASSES[at];
    gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
        label: Some(pass.entry),
        layout: Some(&pass.pipeline_layout(&gpu.device, layouts)),
        module: &own_shader(&gpu.device, pass.module()),
        entry_point: Some(pass.entry),
        compilation_options: horizon_gpu::PipelineCompilationOptions {
            constants,
            // These clear what they add to by themselves, all at once in place of one after the other.
            zero_initialize_workgroup_memory: at != BITS && at != SORTED && at != MASKS && at != BEND,
        },
        cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
    })
}

fn lit(gpu: &Gpu, layouts: &[Vec<horizon_gpu::BindGroupLayout>], constants: &[(&str, f64)]) -> horizon_gpu::RenderPipeline {
    // The sky has depth 0, and the triangle lies there too. The shader says how much of what is in the image stays.
    let (behind, kept) = (horizon_gpu::CompareFunction::Less, horizon_gpu::BlendFactor::SrcAlpha);
    let module = own_shader(&gpu.device, PASSES[LIT].module());
    over_hdr(gpu, &PASSES[LIT], &module, &layouts[LIT], behind, kept, constants)
}

/// Lights the pixels that need nothing of the shadow maps any more, which are nearly all of a picture. All that leaves, coats and
/// lamps without a slot need is a lot of code. It made every other pixel slower too, by 1.4 to 2 ms on the RTX 3060 in the
/// evening, although it does nothing for them.
const PLAIN: &[(&str, f64)] = &[("PLAIN", 1.0)];
// A streamed outdoor view without local lights or an indirect map never
// asks the expensive lamp or probe paths. It still uses both sides of leaves.
const DAY: &[(&str, f64)] = &[("DAY_VIEW", 1.0), ("LEAVE_OUT", 12.0)];

/// Lights the pixels of strands of hair, which the others leave out.
const HAIR: &[(&str, f64)] = &[("HAIR", 1.0)];

/// Lights fabric, skin and brushed metal, which the others leave out. A scene without any doesn't draw it.
const OWN_LIGHT: &[(&str, f64)] = &[("RESPONSES", 1.0)];

/// Whether a material of this world has a response that needs [`OWN_LIGHT`].
fn has_own_light(world: &RenderWorld3D) -> bool {
    crate::trial::RESPONSES.on() && crate::trial::KERNELS.on() && world.materials.iter().any(|material| material.has_kernel() && material.response() >= CLASS_FABRIC)
}

/// What reads shadows.
struct Shadowed {
    lit: horizon_gpu::RenderPipeline,
    bits: horizon_gpu::ComputePipeline,
}

impl Shadowed {
    fn new(gpu: &Gpu, layouts: &[Vec<horizon_gpu::BindGroupLayout>], constants: &[(&str, f64)]) -> Self {
        let (lit, bits) = join(|| lit(gpu, layouts, constants), || compute(gpu, BITS, &layouts[BITS], constants));
        Self { lit, bits }
    }
}

/// A shader for the bits of the shadows: what it leaves out, whether it is one of two that share the work, and whether it knows of plants.
type BitsKind = [u32; 3];

/// Those that know only of the sun or only of lamps, see [`BITS_APART`](crate::trial::BITS_APART). Which one a frame asks for changes with
/// the first plant, the first lamp and the last light of the sun, and each takes seconds to compile. So they are made beside the window,
/// and [`Shadowed::bits`], which knows of everything, does their work until they are there.
#[derive(Default)]
struct Apart {
    made: Vec<(BitsKind, Late<horizon_gpu::ComputePipeline>)>,
    /// Whether a window goes on meanwhile. A tool or a test waits for them.
    window: bool,
    /// Whether any scene may come next, as in an editor. Then those that no frame has asked for yet are made too, one after the other.
    any: bool,
    /// Whether a test wants to see frames without them.
    #[cfg(test)]
    held: bool,
}

impl Apart {
    const ALL: [[u32; 2]; 4] = [[LEFT_LAMPS, 1], [LEFT_SUN_SHADOW, 1], [LEFT_LAMPS, 0], [LEFT_SUN_SHADOW, 0]];

    fn at(&mut self, kind: BitsKind) -> usize {
        self.made.iter().position(|(made, _)| *made == kind).unwrap_or_else(|| {
            self.made.push((kind, Late::beside(self.window)));
            self.made.len() - 1
        })
    }

    fn is_making(&self) -> bool {
        self.made.iter().any(|(_, late)| late.is_making())
    }

    /// Orders it if nobody has, and takes it in once it is there.
    fn ask(&mut self, gpu: &Gpu, layouts: &[horizon_gpu::BindGroupLayout], kind: BitsKind) -> usize {
        let at = self.at(kind);
        let layouts = layouts.to_vec();
        self.made[at].1.get(gpu, move |gpu| {
            let [left, apart, plants] = kind.map(f64::from);
            compute(gpu, BITS, &layouts, &[("LEAVE_OUT", left), ("SUN_APART", apart), ("SHADOW_PLANTS", plants)])
        });
        at
    }

    /// The `wanted` ones, or none of them while one is missing, because one of two alone leaves out what the other one finds.
    fn get(&mut self, gpu: &Gpu, layouts: &[horizon_gpu::BindGroupLayout], wanted: &[BitsKind]) -> Vec<&horizon_gpu::ComputePipeline> {
        #[cfg(test)]
        if self.held {
            return vec![];
        }
        let at: Vec<_> = wanted.iter().map(|kind| self.ask(gpu, layouts, *kind)).collect();
        if self.any && !self.is_making() {
            let all = [0, 1].into_iter().flat_map(|plants| Self::ALL.map(|[left, apart]| [left, apart, plants]));
            let next = all.into_iter().find(|kind| self.made.iter().all(|(made, _)| made != kind));
            next.map(|kind| self.ask(gpu, layouts, kind));
        }
        at.into_iter().map(|at| self.made[at].1.made()).collect::<Option<_>>().unwrap_or_default()
    }
}

pub struct Light {
    layouts: Vec<Vec<horizon_gpu::BindGroupLayout>>,
    masks: horizon_gpu::ComputePipeline,
    bend: Option<horizon_gpu::ComputePipeline>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) rays: crate::rays::RayWorld,
    #[cfg(not(target_arch = "wasm32"))]
    ray_lamps: Late<ray_lamps::Lamps>,
    /// See [`PLAIN`].
    plain: horizon_gpu::RenderPipeline,
    daylight: Late<horizon_gpu::RenderPipeline>,
    /// See [`HAIR`].
    hair: Late<horizon_gpu::RenderPipeline>,
    /// See [`OWN_LIGHT`].
    responses: Late<horizon_gpu::RenderPipeline>,
    still: Shadowed,
    /// The same with the shadows of plants that sway.
    swaying: Late<Shadowed>,
    /// With [`crate::trial::LEAVE_OUT`] and [`crate::trial::LIGHT_COUNTS`], what they were at, and `plain` with the first.
    tried: Option<([u32; 3], Shadowed, horizon_gpu::RenderPipeline)>,
    apart: Apart,
    sorting: sorting::Sorting,
    counts: counts::Counts,
    slots: LampSlots,
    pub(crate) table: horizon_gpu::TextureView,
    /// Fills the table, once.
    make_table: Option<(horizon_gpu::ComputePipeline, horizon_gpu::BindGroup)>,
    sampler: horizon_gpu::Sampler,
    nearest: horizon_gpu::Sampler,
    /// See [`filter_places`].
    places: horizon_gpu::Buffer,
    atmosphere: Atmosphere,
    views: Vec<Option<ViewGroup>>,
    scene: Option<SceneGroups>,
    /// With the generation of the maps.
    /// With their generations, the one that was made last at the end. The faces of the light probes go to and fro between some.
    skies: Vec<(u64, horizon_gpu::BindGroup)>,
    /// The sky that the light probes see, once there are some.
    fixed_sky: Option<Box<Atmosphere>>,
}

fn wants_contacts(ctx: &FrameContext<'_>) -> bool {
    ctx.view.settings.contact_shadows && !ctx.targets.capture && ctx.environment().flags & SUN_SHADOWS != 0
        && ctx.seen_environment().sun_color.iter().any(|&c| c > 0.0)
}

impl Light {
    pub fn new(gpu: &Gpu) -> Self {
        let layouts: Vec<_> = PASSES.iter().map(|pass| pass.bind_group_layouts(&gpu.device)).collect();
        let table = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
            label: Some("BRDF table"),
            size: horizon_gpu::Extent3d { width: TABLE_SIZE, height: TABLE_SIZE, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: horizon_gpu::TextureDimension::D2,
            format: TABLE_FORMAT,
            usage: horizon_gpu::TextureUsages::STORAGE_BINDING
                | horizon_gpu::TextureUsages::TEXTURE_BINDING
                | horizon_gpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let table = table.create_view(&Default::default());
        let into_table = bind(gpu, "BRDF table", &layouts[TABLE][0], &[(0, BindingResource::TextureView(&table))]);
        let list = |at: usize| compute(gpu, at, &layouts[at], &[]);
        let places = uniform_buffer(gpu, "places of the filter", size_of::<FilterPlaces>() as u64);
        gpu.queue.write_buffer(&places, 0, bytemuck::cast_slice(&filter_places()));
        // The longest of all to compile.
        let light = || join(|| lit(gpu, &layouts, PLAIN), || Shadowed::new(gpu, &layouts, &[]));
        let lists = || array_at_once(|at| list([MASKS, TABLE][at]));
        let ((plain, still), ([masks, make_table], atmosphere)) = join(light, || join(lists, || Atmosphere::new(gpu)));
        Self {
            masks,
            bend: None,
            #[cfg(not(target_arch = "wasm32"))]
            rays: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            ray_lamps: Late::default(),
            plain,
            still,
            daylight: Late::default(),
            hair: Late::default(),
            responses: Late::default(),
            swaying: Late::default(),
            tried: None,
            apart: Apart::default(),
            sorting: sorting::Sorting::new(gpu),
            counts: counts::Counts::new(gpu),
            slots: LampSlots::new(gpu),
            make_table: Some((make_table, into_table)),
            table,
            sampler: linear_sampler(gpu),
            nearest: gpu.device.create_sampler(&horizon_gpu::SamplerDescriptor { label: Some("nearest"), ..Default::default() }),
            places,
            atmosphere,
            views: vec![],
            scene: None,
            skies: vec![],
            fixed_sky: None,
            layouts,
        }
    }

    /// What the sky needs, ahead of the first frame with one, and what plants need if there are some or `always`.
    pub fn make(&mut self, gpu: &Gpu, world: &RenderWorld3D, first: First) {
        let sways = world.instances.iter().any(|instance| instance.flags & INSTANCE_SWAYS != 0);
        (self.apart.window, self.apart.any) = (true, first == First::Any);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let wants = gpu.caps.ray_queries && world.views.iter().any(|view| view.settings.rays.local_shadows)
                && world.lights.iter().any(|light| light.shadow != 0);
            self.ray_lamps.prepare(first.needs(wants), || ray_lamps::Lamps::new(gpu, self.layouts[BITS].clone()));
        }
        let Self { atmosphere, swaying, daylight, hair, responses, layouts, .. } = self;
        daylight.prepare(first.needs(crate::trial::DAY_DRAW.get() == 2.0), || lit(gpu, layouts, DAY));
        let plants = || swaying.prepare(first.needs_or_may(sways), || Shadowed::new(gpu, layouts, WITH_PLANTS));
        let strands = || hair.prepare(first.needs(!world.hair.is_empty()), || lit(gpu, layouts, HAIR));
        let own = || responses.prepare(first.needs(has_own_light(world)), || lit(gpu, layouts, OWN_LIGHT));
        join(plants, || join(|| join(strands, own), || atmosphere.make(gpu)));
    }

    /// For a later scene, see [`Late::ahead`].
    pub fn ahead(&mut self, gpu: &Gpu) {
        self.apart.any = true;
        let layouts = self.layouts.clone();
        self.swaying.ahead(gpu, move |gpu| Shadowed::new(gpu, &layouts, WITH_PLANTS));
    }

    /// Whether strands of hair can be lit. If not, what they need is made beside the picture.
    pub fn lights_hair(&mut self, gpu: &Gpu) -> bool {
        let layouts = self.layouts.clone();
        self.hair.get(gpu, move |gpu| lit(gpu, &layouts, HAIR)).is_some()
    }

    pub fn is_making(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.rays.indirect.is_making() || self.ray_lamps.is_making() { return true; }
        self.swaying.is_making() || self.daylight.is_making() || self.hair.is_making() || self.responses.is_making()
    }

    fn view_group(&self, ctx: &FrameContext<'_>) -> ViewGroup {
        use BindingResource::TextureView;
        let (gpu, targets, scene) = (ctx.gpu, &*ctx.targets, &*ctx.scene);
        let (froxel, inputs) = (Input::of::<GpuFroxelView>(gpu), Input::of::<LightingInputs>(gpu));
        // A bit for each lamp there may be, for every 8 x 8 pixels.
        let tiles = u64::from(targets.size[0].div_ceil(8)) * u64::from(targets.size[1].div_ceil(8));
        // And a word for the sun in each row of a tile, see `SUN_APART` in tile_bits.wgsl.
        let list = storage_buffer(gpu, "lamps in a tile", tiles * (u64::from(MAX_LIGHTS / 8) + 32));
        let contacts = wants_contacts(ctx).then(|| bend::Contacts::new(ctx, &self.layouts[BEND][0]));
        let contact_view = contacts.as_ref().map(|c| &c.visibility.view);
        #[cfg(not(target_arch = "wasm32"))]
        let traced = self.rays.sun_scene(ctx).map(|scene| {
            crate::rays::RaySun::new(ctx, scene, self.rays.sun.as_ref().unwrap(), contact_view)
        });
        #[cfg(not(target_arch = "wasm32"))]
        let contact_view = traced.as_ref().map(|s| &s.visibility.view).or(contact_view);
        let to_bits = [
            (0, targets.uniform.as_entire_binding()),
            (1, scene.environment.as_entire_binding()),
            (2, scene.froxel_view.as_entire_binding()),
            (3, self.places.as_entire_binding()),
            (4, TextureView(&targets.depth.view)),
            (5, inputs.binding()),
            (11, TextureView(contact_view.unwrap_or(&targets.gb_params.view))),
            (6, TextureView(&targets.gb_normal.view)),
            (7, TextureView(&targets.gb_params.view)),
            (12, TextureView(&targets.reaching.view)),
            (14, self.counts.buffer.as_entire_binding()),
            (15, list.as_entire_binding()),
        ];
        let lit = |indirect: &horizon_gpu::TextureView| bind(gpu, "lighting view", &self.layouts[LIT][0], &[
            (0, targets.uniform.as_entire_binding()),
            (1, scene.environment.as_entire_binding()),
            (2, scene.froxel_view.as_entire_binding()),
            (3, inputs.binding()),
            (4, TextureView(&targets.depth.view)),
            (5, TextureView(&targets.gb_color.view)),
            (6, TextureView(&targets.gb_normal.view)),
            (7, TextureView(&targets.gb_params.view)),
            (8, TextureView(&targets.occlusion)),
            (9, TextureView(indirect)),
            (10, TextureView(&targets.reflections)),
            // Reuse an existing read-only view when the shader skips this binding.
            (11, TextureView(contact_view.unwrap_or(&targets.gb_params.view))),
            (13, TextureView(&targets.reaching.view)),
            (14, TextureView(&targets.motion.view)),
            (15, list.as_entire_binding()),
            (16, TextureView(&targets.lit_before)),
        ]);
        let images = &targets.indirect;
        #[cfg(not(target_arch = "wasm32"))]
        let irradiance = self.rays.indirect.images(ctx).map(|(views, _)| views);
        #[cfg(not(target_arch = "wasm32"))]
        let images = irradiance.unwrap_or(images);
        let groups = images.each_ref().map(lit);
        let bits = bind(gpu, "lights that reach a pixel", &self.layouts[BITS][0], &to_bits);
        ViewGroup {
            made_for: [scene.generation(), targets.generation()], froxel, inputs, contacts,
            #[cfg(not(target_arch = "wasm32"))]
            traced,
            #[cfg(not(target_arch = "wasm32"))]
            irradiance: irradiance.map(|images| images[0].clone()),
            groups, bits, list,
        }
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
            (8, lights.clone()),
        ];
        let to_bits = [(0, lights.clone()), (1, masks), (4, self.slots.buffer.as_entire_binding()), (8, lights)];
        let [first, _, slots, uniform] = to_bits.clone();
        let shadows = |pass: usize| {
            gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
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
            sort_lights: bind(gpu, "lights of a tile", &self.layouts[SORT][1], &to_bits),
            sorted_lights: bind(gpu, "lights of a sorted tile", &self.layouts[SORTED][1], &[first, slots, uniform]),
            sorted_shadows: shadows(SORTED),
        }
    }

    /// Makes what the view needs again, if something behind it was replaced.
    fn refresh(&mut self, ctx: &FrameContext<'_>) {
        if self.scene.as_ref().is_none_or(|s| s.made_for != ctx.scene.generation()) {
            self.scene = Some(self.scene_groups(ctx.gpu, ctx.scene));
        }
        self.views.resize_with(view_slots(ctx), || None);
        let made_for = [ctx.scene.generation(), ctx.targets.generation()];
        #[cfg(not(target_arch = "wasm32"))]
        self.rays.prepare_sun(ctx);
        if self.views[ctx.view_index].as_ref().is_none_or(|v| {
            #[cfg(not(target_arch = "wasm32"))]
            if v.traced.as_ref().map(|s| &s.scene) != self.rays.sun_scene(ctx)
                || v.irradiance.as_ref() != self.rays.indirect.images(ctx).map(|(images, _)| &images[0])
            { return true; }
            v.made_for != made_for || v.contacts.is_some() != wants_contacts(ctx)
        }) {
            self.views[ctx.view_index] = Some(self.view_group(ctx));
        }
        let maps = &ctx.scene.sky;
        if self.skies.iter().all(|(made_for, _)| *made_for != maps.generation()) {
            let entries = [(0, maps.light.as_entire_binding()), (1, BindingResource::TextureView(&maps.sky_map))];
            if self.skies.len() >= SKIES {
                self.skies.remove(0);
            }
            self.skies.push((maps.generation(), bind(ctx.gpu, "sky light", &self.layouts[LIT][2], &entries)));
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
        match ctx.targets.environment {
            Some(_) => self.fixed_sky.get_or_insert_with(|| Box::new(Atmosphere::second(ctx.gpu, &self.atmosphere))).update(ctx),
            None => self.atmosphere.update(ctx),
        }
        let lamps = ctx.scene.lamps.now(ctx.world);
        let count = lamps.len() as u32;
        self.slots.update(ctx.gpu, lamps);
        self.refresh(ctx);
        let (Some(scene), Some(view)) = (&self.scene, &self.views[ctx.view_index]) else { return };
        let froxel = froxel_view(ctx.view, ctx.targets.size, count);
        ctx.give(&view.froxel, bytemuck::bytes_of(&froxel));
        view.froxel.copy_to(&mut ctx.encoder, &ctx.scene.froxel_view);
        self.sorting.begin(ctx, &self.layouts, &view.list, &self.places);
        let pass = ctx.encoder.compute("light masks");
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
        let sky = self.skies.iter().find(|(made_for, _)| *made_for == ctx.scene.sky.generation());
        let (Some(scene), Some(view), Some((_, sky))) = (&self.scene, &self.views[ctx.view_index], sky) else { return };
        // Not before, because the steps since the masks may have replaced an image, and then the inputs are new and empty.
        let gi = ctx.environment().gi_mode.min(ctx.view.settings.gi as u32);
        let (now, has_image) = (ctx.targets.indirect_now, ctx.targets.indirect[ctx.targets.indirect_now].texture().width() > 1);
        #[cfg(not(target_arch = "wasm32"))]
        let (gi, now, has_image) = self.rays.indirect.images(ctx)
            .map_or((gi, now, has_image), |(_, i)| (crate::GiMode::Probes as u32, i, true));
        // The faces of the light probes come right behind the views of the world.
        let for_probe = ctx.view_index == ctx.world.views.len();
        let capture = if ctx.targets.capture { 1 + u32::from(for_probe) } else { 0 };
        let sun = ctx.environment().flags & SUN_SHADOWS != 0;
        let lamps = if ctx.targets.part.is_some_and(|part| part != crate::gi::shares::LAMPS) { 0 } else { ctx.scene.lamps.now(ctx.world).len() as u32 };
        let list = lamps > 0;
        // A face is lit several times after its masks were made, with lamps and without.
        if ctx.targets.environment.is_some() {
            ctx.give(&view.froxel, bytemuck::bytes_of(&froxel_view(ctx.view, ctx.targets.size, lamps)));
            view.froxel.copy_to(&mut ctx.encoder, &ctx.scene.froxel_view);
        }
        // Keep the ordinary path for lamps, probe maps, captures and diagnostic
        // passes. The texture check mirrors the shader's one-texel sky fallback.
        let mode = crate::trial::DAY_DRAW.get() as u32;
        let single = mode != 0 && !list && capture == 0
            && ctx.view.settings.vegetation.is_some()
            && ctx.view.settings.landscape_light == crate::LandscapeLight::Quality
            && (gi < crate::GiMode::Probes as u32 || !has_image)
            && crate::trial::FOREST_SUN.on() && crate::trial::FOREST_BITS.on()
            && !crate::trial::LIGHT_COUNTS.on() && !crate::trial::LEAVE_OUT.on();
        let daylight = if single && mode == 2 {
            let layouts = self.layouts.clone();
            self.daylight.get(ctx.gpu, move |gpu| lit(gpu, &layouts, DAY)).map(|pipeline| &*pipeline)
        } else {
            None
        };
        let split = capture == 0 && !single && !WHOLE.load(Relaxed);
        // Probes keep only the color of what they see. Until the pipeline is there, a surface with a response of its own is lit like
        // any other.
        let own_light = if capture == 0 && has_own_light(ctx.world) {
            let layouts = self.layouts.clone();
            self.responses.get(ctx.gpu, move |gpu| lit(gpu, &layouts, OWN_LIGHT)).map(|pipeline| &*pipeline)
        } else {
            None
        };
        let contact = if let Some(c) = &view.contacts {
            let pipeline = self.bend.get_or_insert_with(|| compute(ctx.gpu, BEND, &self.layouts[BEND], &[]));
            c.record(ctx, pipeline)
        } else { false };
        let bend = contact;
        #[cfg(not(target_arch = "wasm32"))]
        let contact = if let Some(traced) = &view.traced {
            traced.record(ctx, self.rays.sun.as_ref().unwrap(), contact);
            true
        } else { contact };
        #[cfg(not(target_arch = "wasm32"))]
        let lamp_flags = [
            ctx.view.settings.rays.reach().to_bits(),
            u32::from(self.rays.atlas_casters || self.rays.stats.pending != 0 || self.rays.stats.skipped != 0),
            0,
        ];
        #[cfg(target_arch = "wasm32")]
        let lamp_flags = [0; 3];
        let inputs = LightingInputs {
            gi, capture, split: split.into(), own_light: own_light.is_some().into(),
            contact: u32::from(contact) | (u32::from(bend) << 1), reserved: lamp_flags
        };
        ctx.give(&view.inputs, bytemuck::bytes_of(&inputs));
        let (mut shadowed, mut plain) = (&self.still, &self.plain);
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
            if self.tried.as_ref().is_none_or(|(made, ..)| *made != wanted) {
                let [left, counts, plants] = wanted.map(f64::from);
                let constants = [("LEAVE_OUT", left), ("COUNTS_READS", counts), ("SHADOW_PLANTS", plants)];
                let plain = lit(ctx.gpu, &self.layouts, &[("LEAVE_OUT", left), PLAIN[0]]);
                self.tried = Some((wanted, Shadowed::new(ctx.gpu, &self.layouts, &constants), plain));
            }
            (shadowed, plain) = self.tried.as_ref().map_or((shadowed, plain), |(_, made, plain)| (made, plain));
        }
        let has_sun = sun && left & LEFT_SUN_SHADOW == 0 && ctx.seen_environment().sun_color.iter().any(|part| *part > 0.0);
        let has_lamps = list && left & LEFT_LAMPS == 0;
        // What each of the shaders leaves out, and whether it is one of two.
        let shaders: &[[u32; 2]] = match crate::trial::BITS_APART.get() as u32 {
            0 => &[],
            _ if counting => &[],
            _ if !has_sun => &[[LEFT_SUN_SHADOW, 0]],
            _ if !has_lamps => &[[LEFT_LAMPS, 0]],
            1 => &[],
            _ => &[[LEFT_LAMPS, 1], [LEFT_SUN_SHADOW, 1]],
        };
        #[cfg(not(target_arch = "wasm32"))]
        let traced_lamps = ray_lamps::Lamps::get(
            &mut self.ray_lamps, ctx.gpu, &self.layouts[BITS], self.rays.scene.as_ref(),
            capture == 0 && has_lamps && self.slots.any && ctx.view.settings.rays.local_shadows && !counting && left == 0,
        );
        #[cfg(target_arch = "wasm32")]
        let traced_lamps: Option<(&horizon_gpu::ComputePipeline, &horizon_gpu::BindGroup)> = None;
        let sorts = crate::trial::SORT_TILES.on() && !counting && traced_lamps.is_none();
        let shaders = if sorts { &[] } else { shaders };
        let mut bits = vec![];
        if let Some((pipeline, _)) = traced_lamps {
            bits.push(pipeline);
        } else if !shaders.is_empty() {
            let wanted: Vec<_> = shaders.iter().map(|[leaves, apart]| [left | leaves, *apart, ctx.scene.finds_plants.into()]).collect();
            bits = self.apart.get(ctx.gpu, &self.layouts[BITS], &wanted);
        }
        if bits.is_empty() {
            bits.push(&shadowed.bits);
        }
        if counting {
            self.counts.begin(&mut ctx.encoder);
        }
        let [width, height] = ctx.targets.size;
        let asks = has_sun || (self.slots.any && left & LEFT_LAMP_SHADOWS == 0) || list || counting;
        if asks && sorts {
            let shared = sorting::Shared { sort_lights: &scene.sort_lights, lights: &scene.sorted_lights, shadows: &scene.sorted_shadows };
            // Again, because the steps since the masks may have replaced an image.
            self.sorting.begin(ctx, &self.layouts, &view.list, &self.places);
            self.sorting.record(ctx, &self.layouts, &shared, left, [has_sun, has_lamps], self.slots.changes);
            ctx.part("lighting: shadow bits");
        } else if asks {
            let pass = ctx.encoder.compute("shadow bits");
            pass.set_bind_group(0, &view.bits, &[]);
            pass.set_bind_group(1, &scene.bits_lights, &[]);
            if let Some((_, scene)) = traced_lamps {
                pass.set_bind_group(2, scene, &[]);
                #[cfg(not(target_arch = "wasm32"))]
                { self.rays.stats.local_shadows = true; }
            }
            pass.set_bind_group(3, &scene.bits_shadows, &[]);
            for pipeline in bits {
                pass.set_pipeline(pipeline);
                pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
            }
            ctx.part("lighting: shadow bits");
        }
        if counting {
            self.counts.end(ctx.gpu, &mut ctx.encoder);
        }
        #[cfg(not(target_arch = "wasm32"))]
        let rate = if ctx.targets.capture || ctx.view.cut || ctx.view.debug != crate::DebugView::Lit || ctx.targets.hair.is_some() {
            0
        } else {
            crate::trial::LIGHTING_RATE.get() as u32
        };
        let pass = ctx.encoder.over_hdr(ctx.targets, "lighting");
        #[cfg(not(target_arch = "wasm32"))]
        let coarse = rate != 0 && pass.set_shading_rate(match rate {
            1 => horizon_gpu::ShadingRate::Wide,
            2 => horizon_gpu::ShadingRate::Tall,
            _ => horizon_gpu::ShadingRate::Quad,
        });
        pass.set_bind_group(0, &view.groups[now], &[]);
        pass.set_bind_group(1, &scene.lights, &[]);
        pass.set_bind_group(2, sky, &[]);
        pass.set_bind_group(3, &scene.shadows, &[]);
        // Each pixel is lit by one of them and left as it is by the other.
        for pipeline in split.then_some(plain).into_iter().chain([daylight.unwrap_or(&shadowed.lit)]).chain(own_light) {
            pass.set_pipeline(pipeline);
            pass.draw(0..3, 0..1);
        }
        // A following step can borrow this exact pass for further drawing.
        #[cfg(not(target_arch = "wasm32"))]
        if coarse {
            pass.set_shading_rate(horizon_gpu::ShadingRate::Full);
        }
        if let (Some([x, y, wide, high]), Some(hair)) = (ctx.targets.hair, self.hair.made()) {
            pass.set_scissor_rect(x, y, wide, high);
            pass.set_pipeline(hair);
            pass.draw(0..3, 0..1);
            pass.set_scissor_rect(0, 0, width, height);
        }
        if asks && sorts {
            self.sorting.keep_light(ctx);
        }
        ctx.part("lighting: drawing");
    }
}
