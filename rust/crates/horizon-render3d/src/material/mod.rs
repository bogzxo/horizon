//! Sorting tiles by shader class, the G-buffer and motion (plan section 6), and the maps of materials.
//!
//! What the G-buffer holds is written down at the top of `shade.wgsl`.

pub mod textures;
mod crowns;
mod fragment;
pub use crowns::{Crown, CrownTable};

use horizon_nanite::gpu::{
    CLASS_CLEARCOAT, CLASS_FOLIAGE, CLASS_GROUND, CLASS_PROTOTYPE, CLASS_STANDARD, CLASS_UNLIT, CLASSES, GpuMaterial, GpuView, KERNEL_ALL, KERNEL_DETAIL, KERNEL_DETAIL_LAYER, KERNEL_LAYER, KERNEL_RELIEF, KERNEL_RELIEF_DETAIL, KERNELS,
    MATERIAL_SLOPE_ACCENT,
};
use horizon_gpu::{BindGroupLayoutEntry, BindingResource, ShaderStages, StorageTextureAccess};

use self::textures::{MapArrays, MapError, map_bindings};
use crate::at_once::{at_once, join};
use crate::{RenderWorld3D, TEXTURE_ARRAYS, TexturePart, Weather3D};
use crate::capture::view_slots;
use crate::late::{First, Late};
use crate::frame::{Commands, FrameContext};
use crate::growth::Growths;
use crate::pass::*;
use crate::resources::*;
use crate::shaders::{
    CLASSIFY, CLASSIFY_MOVES, COMMON, COVER, DRIFT, DROPS, DRY, GEOMETRY, GROUND, GROWTH, GUSTS, KERNELS as KERNEL_CODE, MATERIALS, MOVES, PROTOTYPE, PUDDLES, RESOLVE, SHADE,
    TYPES, WET, WIND,
};
use crate::trial::CLASSIFY_MOVES as BOTH_AT_ONCE;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

/// One sun that never changes, for an image without deferred lighting. Off, because the folder `light` lights it.
pub const FIXED_SUN: bool = false;

const C: ShaderStages = ShaderStages::COMPUTE;
/// Group 1 as `geometry.wgsl` declares it.
const GEOMETRY_GROUP: &[BindGroupLayoutEntry] = &[storage(0, C), storage(1, C), storage(2, C), storage(3, C), storage(4, C)];

const fn written(binding: u32, format: horizon_gpu::TextureFormat) -> BindGroupLayoutEntry {
    storage_texture(binding, C, StorageTextureAccess::WriteOnly, format)
}

const SHADE_GROUPS: &[&[BindGroupLayoutEntry]] = &[
    &[
        uniform::<GpuView>(0, C),
        texture_uint(1, C),
        written(2, GB_COLOR_FORMAT),
        written(3, GB_NORMAL_FORMAT),
        written(4, GB_PARAMS_FORMAT),
        written(5, HDR_FORMAT),
    ],
    GEOMETRY_GROUP,
    MATERIAL_GROUP,
    &map_bindings(C),
];
const MATERIAL_GROUP: &[BindGroupLayoutEntry] = &[
    storage(0, C),
    storage(1, C),
    storage(2, C),
    uniform::<CrownTable>(3, C),
    texture(4, C, horizon_gpu::TextureSampleType::Float { filterable: true }, horizon_gpu::TextureViewDimension::D3),
    texture_uint(5, C),
];
/// The same with the map of what is under a roof.
const WET_GROUPS: &[&[BindGroupLayoutEntry]] = &[
    &[
        uniform::<GpuView>(0, C),
        texture_uint(1, C),
        written(2, GB_COLOR_FORMAT),
        written(3, GB_NORMAL_FORMAT),
        written(4, GB_PARAMS_FORMAT),
        written(5, HDR_FORMAT),
        texture_load(7, C),
    ],
    GEOMETRY_GROUP,
    MATERIAL_GROUP,
    &map_bindings(C),
];

/// The materials, and the lists of tiles to be filled.
const CLASSIFY_GROUP: &[BindGroupLayoutEntry] = &[storage(0, C), storage(1, C), storage_mut(2, C)];
const MOTION_GROUP: &[BindGroupLayoutEntry] =
    &[uniform::<GpuView>(0, C), texture_uint(1, C), written(6, MOTION_FORMAT), texture_depth(9, C)];

const SHADE_SHADER: &[&str] = &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, RESOLVE, MOVES, PROTOTYPE, SHADE, DRY];
const WET_SHADER: &[&str] = &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, RESOLVE, MOVES, PROTOTYPE, SHADE, COVER, DROPS, PUDDLES, WET];
const KERNEL_SHADER: &[&str] = &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, RESOLVE, MOVES, PROTOTYPE, SHADE, DRY, GROWTH, KERNEL_CODE];
const WET_KERNEL_SHADER: &[&str] =
    &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, RESOLVE, MOVES, PROTOTYPE, SHADE, COVER, DROPS, PUDDLES, WET, GROWTH, KERNEL_CODE];

const fn shade_pass(entry: &'static str, shader: &'static [&'static str]) -> PassDesc {
    PassDesc {
        entry,
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 8,
        shader,
        groups: SHADE_GROUPS,
    }
}
const fn wet_pass(entry: &'static str, shader: &'static [&'static str]) -> PassDesc {
    PassDesc { groups: WET_GROUPS, ..shade_pass(entry, shader) }
}

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_classify",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 8,
        shader: &[COMMON, TYPES, GEOMETRY, MATERIALS, CLASSIFY],
        groups: &[&[texture_uint(1, C)], GEOMETRY_GROUP, CLASSIFY_GROUP],
    },
    // In the order of `SHADED`.
    shade_pass("cs_shade_standard", SHADE_SHADER),
    shade_pass("cs_shade_prototype", SHADE_SHADER),
    shade_pass("cs_shade_clearcoat", SHADE_SHADER),
    shade_pass("cs_shade_unlit", SHADE_SHADER),
    shade_pass("cs_shade_foliage", SHADE_SHADER),
    shade_pass("cs_shade_ground", &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, RESOLVE, MOVES, PROTOTYPE, SHADE, DRY, DRIFT, GROUND]),
    PassDesc {
        entry: "cs_motion",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 5,
        shader: SHADE_SHADER,
        groups: &[MOTION_GROUP, GEOMETRY_GROUP],
    },
    // Only made with `trial::PLAIN_TILES`.
    shade_pass("cs_shade_plain", SHADE_SHADER),
    // Only made with `trial::CLASSIFY_MOVES`. Its groups are those of `cs_motion` and of `cs_classify`.
    PassDesc {
        entry: "cs_classify_moves",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 8,
        shader: &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, RESOLVE, MOVES, CLASSIFY, CLASSIFY_MOVES],
        groups: &[MOTION_GROUP, GEOMETRY_GROUP, CLASSIFY_GROUP],
    },
    // Compiled once for each entry of `KERNELS` that a scene uses, dry and wet.
    shade_pass("cs_shade_kernel", KERNEL_SHADER),
    wet_pass("cs_shade_kernel", WET_KERNEL_SHADER),
    fragment::pass(false),
    fragment::pass(true),
    // In the order of `WETTED`, and always the last. Only made once something is wet.
    wet_pass("cs_shade_standard", WET_SHADER),
    wet_pass("cs_shade_prototype", WET_SHADER),
    wet_pass("cs_shade_clearcoat", WET_SHADER),
    wet_pass("cs_shade_foliage", WET_SHADER),
    wet_pass("cs_shade_ground", &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, RESOLVE, MOVES, PROTOTYPE, SHADE, COVER, DROPS, PUDDLES, WET, DRIFT, GROUND]),
    wet_pass("cs_shade_plain", WET_SHADER),
];

/// Where [`PASSES`] holds each entry point.
const CLASSIFY_PASS: usize = 0;
const SHADE_PASS: usize = 1;
const GROUND_PASS: usize = 6;
const MOTION_PASS: usize = 7;
const PLAIN_PASS: usize = 8;
const CLASSIFY_MOVES_PASS: usize = 9;
const KERNEL_PASS: usize = 10;
const WET_KERNEL_PASS: usize = 11;
/// The stages that have a second version for wet surfaces. What shines by itself looks the same in the rain.
const WETTED: [usize; 6] = [SHADE_PASS, SHADE_PASS + 1, SHADE_PASS + 2, SHADE_PASS + 4, GROUND_PASS, PLAIN_PASS];
const WET_PASS: usize = PASSES.len() - WETTED.len();
/// `PLAIN_TILES` in classify.wgsl, a list beside those of the classes.
const PLAIN_TILES: u32 = 8;
/// Classes that have a shader here.
const SHADED: [u32; MOTION_PASS - SHADE_PASS] =
    [CLASS_STANDARD, CLASS_PROTOTYPE, CLASS_CLEARCOAT, CLASS_UNLIT, CLASS_FOLIAGE, CLASS_GROUND];
/// What the time of each of them is called.
const SHADED_NAMES: [&str; SHADED.len()] =
    ["shade: standard", "shade: prototype", "shade: clearcoat", "shade: unlit", "shade: foliage", "shade: ground"];

/// Pixels of a tile each way.
const TILE: u32 = 8;

/// What the shaders of the materials read and write of a view, in group 0.
fn shade_entries(targets: &ViewResources) -> [(u32, BindingResource<'_>); 6] {
    fn image(target: &Target) -> BindingResource<'_> {
        BindingResource::TextureView(&target.view)
    }
    [
        (0, targets.uniform.as_entire_binding()),
        (1, BindingResource::TextureView(&targets.visibility.view)),
        (2, image(&targets.gb_color)),
        (3, image(&targets.gb_normal)),
        (4, image(&targets.gb_params)),
        (5, image(&targets.hdr)),
    ]
}

fn with_groups<'a>(encoder: &'a mut Commands<'_>, groups: [&horizon_gpu::BindGroup; 4]) -> &'a mut horizon_gpu::ComputePass<'static> {
    let pass = encoder.compute("cs_shade");
    (0..).zip(groups).for_each(|(at, group)| pass.set_bind_group(at, group, &[]));
    pass
}
/// Workgroups in a row of a class's dispatch, as `classify.wgsl` knows it.
const TILE_ROW: u32 = 64;
/// Bytes before the lists of tiles: dispatch arguments for every class.
const ARGS_BYTES: u64 = CLASSES as u64 * 16;

/// The classes that a pixel can have, one bit each. A list of tiles that is always empty needs no dispatch: it does nothing,
/// but the processor and the card have to go through it. Without any materials nobody knows them, and it is all.
fn classes_of(materials: &[GpuMaterial]) -> u32 {
    // What no material has been written for reads as 0, and that is the standard one.
    let known = materials.iter().fold(1 << CLASS_STANDARD, |bits, material| bits | 1 << (material.shader_class & 15));
    if materials.is_empty() { u32::MAX } else { known }
}

/// The lists of [`KERNELS`] that these materials are on, one bit each.
fn kernels_of(materials: &[GpuMaterial]) -> u32 {
    if !crate::trial::KERNELS.on() {
        return 0;
    }
    materials.iter().filter(|material| material.has_kernel()).fold(0, |bits, material| bits | 1 << material.list())
}

/// The looks of prototype blocks (plan section 6.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PrototypePreset {
    /// Floors.
    Slate,
    /// Walls.
    Putty,
    /// What can be climbed or crossed.
    Orange,
    /// Hazards.
    Red,
    /// Accents and objectives.
    Blue,
    Glass,
}

impl PrototypePreset {
    pub const ALL: [Self; 6] = [Self::Slate, Self::Putty, Self::Orange, Self::Red, Self::Blue, Self::Glass];

    pub fn name(self) -> &'static str {
        match self {
            Self::Slate => "slate",
            Self::Putty => "putty",
            Self::Orange => "orange",
            Self::Red => "red",
            Self::Blue => "blue",
            Self::Glass => "glass",
        }
    }
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.name() == name)
    }

    pub fn material(self) -> GpuMaterial {
        const WHITE: u32 = 0x00ff_ffff;
        const BLACK: u32 = 0;
        let line = |color: u32, percent: u32| color | ((percent * 255 + 50) / 100) << 24;
        let (base, major, minor, roughness) = match self {
            Self::Slate => ([0.10, 0.11, 0.13], line(WHITE, 55), line(WHITE, 14), 0.85),
            Self::Putty => ([0.52, 0.49, 0.44], line(BLACK, 45), line(BLACK, 12), 0.90),
            Self::Orange => ([0.85, 0.30, 0.04], line(WHITE, 60), line(WHITE, 18), 0.70),
            Self::Red => ([0.62, 0.03, 0.03], line(WHITE, 60), line(WHITE, 18), 0.70),
            Self::Blue => ([0.05, 0.20, 0.70], line(WHITE, 60), line(WHITE, 18), 0.70),
            Self::Glass => ([0.75, 0.88, 0.92], line(WHITE, 40), 0, 0.05),
        };
        let [r, g, b] = base;
        let glass = self == Self::Glass;
        GpuMaterial {
            base_color: [r, g, b, 1.0],
            roughness,
            shader_class: if glass { horizon_nanite::gpu::CLASS_GLASS } else { CLASS_PROTOTYPE },
            opacity: if glass { 0.18 } else { 1.0 },
            flags: if self == Self::Slate { MATERIAL_SLOPE_ACCENT } else { 0 },
            grid_major: major,
            grid_minor: minor,
            ..Default::default()
        }
    }
}

struct Stage {
    pipeline: horizon_gpu::ComputePipeline,
    layouts: Vec<horizon_gpu::BindGroupLayout>,
}

impl Stage {
    fn new(gpu: &Gpu, pass: &PassDesc, module: &horizon_gpu::ShaderModule, constants: &[(&str, f64)]) -> Self {
        let layouts = pass.bind_group_layouts(&gpu.device);
        let pipeline = gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
            label: Some(pass.entry),
            layout: Some(&pass.pipeline_layout(&gpu.device, &layouts)),
            module,
            entry_point: Some(pass.entry),
            compilation_options: horizon_gpu::PipelineCompilationOptions { constants, ..Default::default() },
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        Self { pipeline, layouts }
    }

    fn bind(&self, gpu: &Gpu, group: usize, entries: &[(u32, BindingResource<'_>)]) -> horizon_gpu::BindGroup {
        let entries: Vec<_> =
            entries.iter().map(|(binding, r)| horizon_gpu::BindGroupEntry { binding: *binding, resource: r.clone() }).collect();
        gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some("materials"),
            layout: &self.layouts[group],
            entries: &entries,
        })
    }
}

/// Dispatch arguments and lists of tiles of every class. Views use it one after the other.
struct Tiles {
    buffer: horizon_gpu::Buffer,
    /// Copied over the arguments at the start of a view.
    template: horizon_gpu::Buffer,
    /// Tiles a list has room for.
    capacity: u32,
}

impl Tiles {
    fn new(gpu: &Gpu, capacity: u32) -> Self {
        use horizon_gpu::BufferUsages as U;
        let make = |label, size, usage| {
            gpu.device.create_buffer(&horizon_gpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false })
        };
        let bytes = ARGS_BYTES + u64::from(capacity) * u64::from(CLASSES) * 4;
        let buffer = make("tiles by class", bytes, U::STORAGE | U::INDIRECT | U::COPY_DST | U::COPY_SRC);
        let template = make("tile arguments", ARGS_BYTES, U::COPY_DST | U::COPY_SRC);
        gpu.queue.write_buffer(&template, 0, bytemuck::bytes_of(&[[TILE_ROW, 0, 1, 0]; CLASSES as usize]));
        Self { buffer, template, capacity }
    }
}

/// Bind groups that hold as long as `SceneResources::generation` and the list of tiles do.
struct SceneGroups {
    generation: u64,
    /// Of the textures with what grows.
    growths: u64,
    geometry: horizon_gpu::BindGroup,
    classify: horizon_gpu::BindGroup,
    shade: horizon_gpu::BindGroup,
}

/// Bind groups that hold as long as `ViewResources::generation` does.
struct ViewGroups {
    generation: u64,
    classify: horizon_gpu::BindGroup,
    shade: horizon_gpu::BindGroup,
    motion: horizon_gpu::BindGroup,
}

pub struct Material {
    /// In the order of [`PASSES`], up to the last that every scene needs.
    stages: Vec<Stage>,
    fragment: [Late<fragment::Resolve>; 2],
    /// Sorts the tiles and finds the motion. Made with the others while its switch is on, else when it is first wanted.
    classify_moves: Option<Stage>,
    arrays: MapArrays,
    tiles: Tiles,
    crowns: horizon_gpu::Buffer,
    profiles: Option<std::sync::Arc<CrownTable>>,
    growths: Growths,
    scene: Option<SceneGroups>,
    views: Vec<Option<ViewGroups>>,
    /// With the generation of the maps.
    maps: Option<(u64, horizon_gpu::BindGroup)>,
    /// In the order of [`WETTED`], without the last if nothing is plain.
    wet: Late<Vec<Stage>>,
    /// Group 0 of those by view, for the generations of the view and of the scene.
    wet_views: Vec<Option<([u64; 2], horizon_gpu::BindGroup)>>,
    /// In the order of [`KERNELS`], each made when a material first needs it.
    kernels: Box<[Late<Stage>; KERNELS.len()]>,
    wet_kernels: Box<[Late<Stage>; KERNELS.len()]>,
}

fn tiles_of(size: [u32; 2]) -> [u32; 2] {
    size.map(|v| v.div_ceil(TILE))
}

impl Material {
    pub fn new(gpu: &Gpu) -> Self {
        Self::with_sun(gpu, FIXED_SUN)
    }

    fn with_sun(gpu: &Gpu, sun: bool) -> Self {
        let (stages, classify_moves) = Self::both(gpu, sun);
        Self {
            stages,
            fragment: Default::default(),
            classify_moves,
            arrays: MapArrays::new(gpu),
            tiles: Tiles::new(gpu, 1),
            crowns: gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
                label: Some("tree crown profiles"),
                size: size_of::<CrownTable>() as u64,
                usage: horizon_gpu::BufferUsages::UNIFORM | horizon_gpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            profiles: None,
            growths: Growths::new(gpu),
            scene: None,
            views: vec![],
            maps: None,
            wet: Late::default(),
            wet_views: vec![],
            kernels: Box::default(),
            wet_kernels: Box::default(),
        }
    }

    /// The pipelines for wet surfaces, ahead of the first frame, if this world needs them. An editor doesn't have them ready
    /// either: they are as much work as all others here, and few scenes have rain.
    pub fn make(&mut self, gpu: &Gpu, world: &RenderWorld3D, first: First) {
        let needed = world.weather.as_ref().is_some_and(Weather3D::gets_wet);
        if crate::trial::FRAGMENT_MATERIAL.on() {
            for (i, stage) in self.fragment.iter_mut().enumerate() {
                stage.prepare(first.needs(i == 0 || needed), || fragment::Resolve::new(gpu, i == 1));
            }
        }
        let Self { wet, kernels, wet_kernels, .. } = self;
        let used = kernels_of(&world.materials);
        let each = |kernels: &mut [Late<Stage>], needed: bool, pass: usize| {
            for (list, kernel) in KERNELS.into_iter().zip(kernels) {
                kernel.prepare(first.needs(needed && used >> list & 1 != 0), || Self::kernel(gpu, pass, list));
            }
        };
        let extra = || each(&mut wet_kernels[..], needed, WET_KERNEL_PASS);
        join(|| wet.prepare(first.needs(needed), || Self::wet_stages(gpu)), || join(|| each(&mut kernels[..], true, KERNEL_PASS), extra));
    }

    /// The lists of tiles whose kernels are ready among those that `materials` need, one bit each. The others are started. Until
    /// they are there, their materials are drawn by [`GpuMaterial::plain`].
    pub(crate) fn ready_kernels(&mut self, gpu: &Gpu, materials: &[GpuMaterial]) -> u32 {
        let used = kernels_of(materials);
        let wanted = KERNELS.into_iter().zip(&mut self.kernels[..]).filter(|(list, _)| used >> list & 1 != 0);
        wanted.fold(0, |ready, (list, kernel)| {
            let made = kernel.get(gpu, move |gpu| Self::kernel(gpu, KERNEL_PASS, list)).is_some();
            ready | u32::from(made) << list
        })
    }

    /// The shader of one list of tiles.
    fn kernel(gpu: &Gpu, pass: usize, list: u32) -> Stage {
        let source = horizon_gpu::ShaderSource::Wgsl(PASSES[pass].source().into());
        let module = crate::trial::our_module(&gpu.device, horizon_gpu::ShaderModuleDescriptor { label: Some("kernels.wgsl"), source });
        let has = |lists: &[u32]| f64::from(u8::from(lists.contains(&list)));
        let constants = [
            ("KERNEL_LIST", f64::from(list)),
            ("HAS_DETAIL", has(&[KERNEL_DETAIL, KERNEL_DETAIL_LAYER, KERNEL_RELIEF_DETAIL, KERNEL_ALL])),
            ("HAS_LAYER", has(&[KERNEL_LAYER, KERNEL_DETAIL_LAYER, KERNEL_ALL])),
            ("HAS_RELIEF", has(&[KERNEL_RELIEF, KERNEL_RELIEF_DETAIL, KERNEL_ALL])),
        ];
        Stage::new(gpu, &PASSES[pass], &module, &constants)
    }

    pub fn is_making(&self) -> bool {
        self.fragment.iter().any(Late::is_making) || self.wet.is_making() || self.kernels.iter().chain(&self.wet_kernels[..]).any(Late::is_making)
    }

    /// How many kernels are there, dry and wet.
    #[cfg(test)]
    pub fn kernels_made(&self) -> [usize; 2] {
        [&self.kernels, &self.wet_kernels].map(|kernels| kernels.iter().filter(|kernel| kernel.is_made()).count())
    }

    #[cfg(test)]
    pub fn has_wet(&self) -> bool {
        self.wet.is_made()
    }

    /// Makes the pipelines again from new shaders. The textures stay.
    pub(crate) fn renew(&mut self, gpu: &Gpu) {
        (self.stages, self.classify_moves) = Self::both(gpu, FIXED_SUN);
        (self.scene, self.maps) = (None, None);
        self.wet = Late::default();
        (self.kernels, self.wet_kernels) = (Box::default(), Box::default());
        self.views.clear();
        self.wet_views.clear();
    }

    /// What every frame needs.
    fn both(gpu: &Gpu, sun: bool) -> (Vec<Stage>, Option<Stage>) {
        join(|| Self::stages(gpu, sun), || BOTH_AT_ONCE.on().then(|| Self::classify_moves(gpu)))
    }

    fn classify_moves(gpu: &Gpu) -> Stage {
        let pass = &PASSES[CLASSIFY_MOVES_PASS];
        let source = horizon_gpu::ShaderSource::Wgsl(pass.source().into());
        let module = crate::trial::our_module(&gpu.device, horizon_gpu::ShaderModuleDescriptor { label: Some(pass.entry), source });
        Stage::new(gpu, pass, &module, &[])
    }

    fn stages(gpu: &Gpu, sun: bool) -> Vec<Stage> {
        let module = |label, pass: usize| {
            let source = horizon_gpu::ShaderSource::Wgsl(PASSES[pass].source().into());
            crate::trial::our_module(&gpu.device, horizon_gpu::ShaderModuleDescriptor { label: Some(label), source })
        };
        let (classify, shade) = (module("classify.wgsl", CLASSIFY_PASS), module("shade.wgsl", SHADE_PASS));
        let ground = module("ground.wgsl", GROUND_PASS);
        let plain = ("PLAIN_ONLY", 1.0);
        let count = if crate::trial::PLAIN_TILES.on() { PLAIN_PASS + 1 } else { PLAIN_PASS };
        at_once(count, |at| match at {
            CLASSIFY_PASS => Stage::new(gpu, &PASSES[at], &classify, &[]),
            PLAIN_PASS => Stage::new(gpu, &PASSES[at], &shade, &[("FIXED_SUN", f64::from(u8::from(sun))), plain]),
            _ => Stage::new(gpu, &PASSES[at], if at == GROUND_PASS { &ground } else { &shade }, &[("FIXED_SUN", f64::from(u8::from(sun)))]),
        })
    }

    fn wet_stages(gpu: &Gpu) -> Vec<Stage> {
        let module = |label, pass: usize| {
            let source = horizon_gpu::ShaderSource::Wgsl(PASSES[pass].source().into());
            crate::trial::our_module(&gpu.device, horizon_gpu::ShaderModuleDescriptor { label: Some(label), source })
        };
        let place = |wetted: usize| WETTED.iter().position(|pass| *pass == wetted).unwrap_or(0);
        let shade = module("shade.wgsl, wet", WET_PASS);
        let ground = module("ground.wgsl, wet", WET_PASS + place(GROUND_PASS));
        let count = if crate::trial::PLAIN_TILES.on() { WETTED.len() } else { place(PLAIN_PASS) };
        at_once(count, |at| {
            let constants: &[(&str, f64)] = if WETTED[at] == PLAIN_PASS { &[("PLAIN_ONLY", 1.0)] } else { &[] };
            Stage::new(gpu, &PASSES[WET_PASS + at], if WETTED[at] == GROUND_PASS { &ground } else { &shade }, constants)
        })
    }

    /// Takes in `RenderWorld3D::textures`, before a frame is recorded, and hands the maps to every pass in
    /// `SceneResources::material_maps`. The answer names the textures that can't be used, whose handles stay
    /// neutral.
    #[must_use]
    pub fn upload(&mut self, gpu: &Gpu, scene: &mut SceneResources, textures: &[TexturePart]) -> Vec<MapError> {
        let errors = self.arrays.upload(gpu, textures);
        scene.material_maps = self.arrays.maps().clone();
        errors
    }

    /// Takes in `RenderWorld3D::sharper` once a frame, after [`upload`](Self::upload).
    pub fn ease(&mut self, gpu: &Gpu, sharper: &[(u16, u8)]) {
        self.arrays.ease(gpu, sharper);
    }

    /// Whether a texture is still getting sharp.
    pub fn is_easing(&self) -> bool {
        self.arrays.is_easing()
    }

    /// Takes in `RenderWorld3D::texture_layers`, before [`upload`](Self::upload).
    pub fn expect(&mut self, layers: [u16; TEXTURE_ARRAYS]) {
        self.arrays.expect(layers);
    }

    /// Layers of each texture array now, in the order of [`map_handle`](textures::map_handle)'s classes.
    pub fn map_layers(&self) -> [u32; TEXTURE_ARRAYS] {
        self.arrays.layers()
    }

    /// The rig of the tests draws many scenes with the same maps.
    #[cfg(test)]
    pub(crate) fn maps(&self) -> &textures::Maps {
        self.arrays.maps()
    }

    fn scene_groups(&self, gpu: &Gpu, scene: &SceneResources) -> SceneGroups {
        let bind = |stage: usize, group, buffers: &[&horizon_gpu::Buffer]| {
            let entries: Vec<_> = (0..).zip(buffers).map(|(at, b)| (at, b.as_entire_binding())).collect();
            self.stages[stage].bind(gpu, group, &entries)
        };
        let geometry =
            [&scene.instances, &scene.headers, &scene.page_table, &scene.geometry_heap, &scene.visible_clusters];
        let materials = [&scene.materials, &scene.instance_materials, &self.tiles.buffer];
        SceneGroups {
            generation: scene.generation(),
            // All stages describe this group alike, so it serves them all. The same goes for the classes.
            geometry: bind(CLASSIFY_PASS, 1, &geometry),
            classify: bind(CLASSIFY_PASS, 2, &materials),
            growths: self.growths.generation,
            shade: self.stages[SHADE_PASS].bind(gpu, 2, &[
                (0, materials[0].as_entire_binding()),
                (1, materials[1].as_entire_binding()),
                (2, materials[2].as_entire_binding()),
                (3, self.crowns.as_entire_binding()),
                (4, BindingResource::TextureView(&self.growths.cells_view)),
                (5, BindingResource::TextureView(&self.growths.table_view)),
            ]),
        }
    }

    /// Makes the group of the wet surfaces of a view again, if something behind it was replaced. `false` if there is nothing to
    /// draw them with yet.
    fn refresh_wet(&mut self, ctx: &FrameContext<'_>) -> bool {
        // Light probes and reflection probes keep what they saw. They would have to look again with every drop.
        let Some(weather) = ctx.world.weather.as_ref().filter(|weather| weather.gets_wet() && !ctx.targets.capture) else {
            return false;
        };
        // It starts to be made with the first drop, and by then nothing is wet yet.
        let (Some(stages), Some(cover)) = (self.wet.get(ctx.gpu, Self::wet_stages), ctx.scene.cover.view()) else { return false };
        if !weather.is_wet() {
            return false;
        }
        self.wet_views.resize_with(view_slots(ctx), || None);
        let made_for = [ctx.targets.generation(), ctx.scene.generation()];
        let group = &mut self.wet_views[ctx.view_index];
        if group.as_ref().is_none_or(|(old, _)| *old != made_for) {
            let mut entries = shade_entries(ctx.targets).to_vec();
            entries.push((7, BindingResource::TextureView(cover)));
            *group = Some((made_for, stages[0].bind(ctx.gpu, 0, &entries)));
        }
        let used = kernels_of(&ctx.world.materials);
        for (list, kernel) in KERNELS.into_iter().zip(&mut self.wet_kernels[..]).filter(|(list, _)| used >> list & 1 != 0) {
            // While one is missing, its surfaces stay dry.
            kernel.get(ctx.gpu, move |gpu| Self::kernel(gpu, WET_KERNEL_PASS, list));
        }
        true
    }

    fn view_groups(&self, gpu: &Gpu, targets: &ViewResources) -> ViewGroups {
        let [uniform, visibility, ..] = shade_entries(targets);
        let motion = (6, BindingResource::TextureView(&targets.motion.view));
        ViewGroups {
            generation: targets.generation(),
            classify: self.stages[CLASSIFY_PASS].bind(gpu, 0, std::slice::from_ref(&visibility)),
            shade: self.stages[SHADE_PASS].bind(gpu, 0, &shade_entries(targets)),
            motion: self.stages[MOTION_PASS].bind(gpu, 0, &[uniform, visibility, motion, (9, BindingResource::TextureView(&targets.depth.view))]),
        }
    }

    /// Makes what the view needs again, if something behind it was replaced.
    fn refresh(&mut self, ctx: &FrameContext<'_>) {
        let [columns, rows] = tiles_of(ctx.targets.size);
        if let Some(profiles) = &ctx.world.crowns {
            if self.profiles.as_ref().is_none_or(|old| !std::sync::Arc::ptr_eq(old, profiles)) {
                ctx.gpu.queue.write_buffer(&self.crowns, 0, bytemuck::bytes_of(profiles.as_ref()));
                self.profiles = Some(profiles.clone());
            }
        } else if self.profiles.take().is_some() {
            ctx.gpu.queue.write_buffer(&self.crowns, 0, &[0; size_of::<CrownTable>()]);
        }
        if self.tiles.capacity < columns * rows {
            self.tiles = Tiles::new(ctx.gpu, columns * rows);
            self.scene = None;
        }
        self.growths.upload(ctx.gpu, &ctx.world.growths);
        if self.scene.as_ref().is_none_or(|s| s.generation != ctx.scene.generation() || s.growths != self.growths.generation) {
            self.scene = Some(self.scene_groups(ctx.gpu, ctx.scene));
        }
        let maps = &ctx.scene.material_maps;
        if self.maps.as_ref().is_none_or(|(made_for, _)| *made_for != maps.generation()) {
            self.maps = Some((maps.generation(), maps.bind_group(ctx.gpu, &self.stages[SHADE_PASS].layouts[3])));
        }
        // Views that are gone must not keep their textures alive.
        self.views.resize_with(view_slots(ctx), || None);
        if self.views[ctx.view_index].as_ref().is_none_or(|v| v.generation != ctx.targets.generation()) {
            self.views[ctx.view_index] = Some(self.view_groups(ctx.gpu, ctx.targets));
        }
    }

    /// Lists for each class the tiles that show it, and makes the HDR image 0, which stays so where there is only sky.
    pub fn classify(&mut self, ctx: &mut FrameContext<'_>) {
        self.refresh(ctx);
        let moves_too = BOTH_AT_ONCE.on();
        if moves_too && self.classify_moves.is_none() {
            self.classify_moves = Some(Self::classify_moves(ctx.gpu));
        }
        let (Some(scene), Some(view)) = (&self.scene, &self.views[ctx.view_index]) else { return };
        ctx.encoder.copy_buffer_to_buffer(&self.tiles.template, 0, &self.tiles.buffer, 0, ARGS_BYTES);
        // Here and not in `shade`, where it would stand between two compute passes.
        ctx.encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
            label: Some("clear HDR"),
            color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                view: &ctx.targets.hdr.view,
                depth_slice: None,
                resolve_target: None,
                ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT), store: horizon_gpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        let pass = ctx.encoder.compute("cs_classify");
        let (stage, group) = match &self.classify_moves {
            Some(stage) if moves_too => (stage, &view.motion),
            _ => (&self.stages[CLASSIFY_PASS], &view.classify),
        };
        pass.set_pipeline(&stage.pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.set_bind_group(1, &scene.geometry, &[]);
        pass.set_bind_group(2, &scene.classify, &[]);
        let [columns, rows] = tiles_of(ctx.targets.size);
        pass.dispatch_workgroups(columns, rows, 1);
    }

    /// Fills the G-buffer, and the HDR image with what shines by itself.
    pub fn shade(&mut self, ctx: &mut FrameContext<'_>) {
        self.refresh(ctx);
        let is_wet = self.refresh_wet(ctx);
        let mut used = classes_of(&ctx.world.materials);
        let fragment = crate::trial::FRAGMENT_MATERIAL.on() && !ctx.targets.capture && (used & (1 << CLASS_STANDARD) != 0)
            && self.fragment[usize::from(is_wet)].get(ctx.gpu, move |gpu| fragment::Resolve::new(gpu, is_wet))
                .is_some_and(|stage| stage.record(ctx, &self.crowns));
        if fragment {
            used &= !(1 << CLASS_STANDARD);
            ctx.part("shade: standard fragment");
        }
        let (Some(scene), Some(view), Some((_, maps))) = (&self.scene, &self.views[ctx.view_index], &self.maps) else { return };
        let groups = [&view.shade, &scene.geometry, &scene.shade, maps];
        let wet = match self.wet_views.get(ctx.view_index) {
            Some(Some((_, group))) if is_wet => self.wet.made().map(|stages| (stages, group)),
            _ => None,
        };
        // Unlit surfaces have no wet version, so group 0 changes from one to the other.
        let set = |pass: &mut horizon_gpu::ComputePass<'static>, at: usize| {
            let place = WETTED.iter().position(|wetted| *wetted == at);
            match wet {
                Some((stages, group)) => {
                    let stage = place.and_then(|place| stages.get(place));
                    pass.set_pipeline(&stage.unwrap_or(&self.stages[at]).pipeline);
                    pass.set_bind_group(0, if stage.is_some() { group } else { &view.shade }, &[]);
                }
                None => pass.set_pipeline(&self.stages[at].pipeline),
            }
        };
        // They share a pass, unless each of them is timed.
        let is_timed = ctx.targets.parts.is_some();
        let mut pass = with_groups(&mut ctx.encoder, groups);
        let kernels = kernels_of(&ctx.world.materials);
        if KERNELS.into_iter().any(|list| used >> list & 1 != 0) {
            // Where materials without their kernel go, see `GpuMaterial::plain`.
            used |= 1 << CLASS_CLEARCOAT;
        }
        for (at, class) in SHADED.into_iter().enumerate().filter(|(_, class)| used >> class & 1 != 0) {
            set(pass, SHADE_PASS + at);
            pass.dispatch_workgroups_indirect(&self.tiles.buffer, u64::from(class) * 16);
            if is_timed {
                ctx.part(SHADED_NAMES[at]);
                pass = with_groups(&mut ctx.encoder, groups);
            }
        }
        if !fragment && self.stages.len() > PLAIN_PASS {
            set(pass, PLAIN_PASS);
            pass.dispatch_workgroups_indirect(&self.tiles.buffer, u64::from(PLAIN_TILES) * 16);
        }
        for (at, list) in KERNELS.into_iter().enumerate().filter(|(_, list)| kernels >> list & 1 != 0) {
            let Some(dry) = self.kernels[at].made() else { continue };
            let (stage, group) = match (wet, self.wet_kernels[at].made()) {
                (Some((_, group)), Some(stage)) => (stage, group),
                _ => (dry, &view.shade),
            };
            pass.set_pipeline(&stage.pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups_indirect(&self.tiles.buffer, u64::from(list) * 16);
        }
        if is_timed && kernels != 0 {
            ctx.part("shade: kernels");
        }
    }

    /// Nothing where [`classify`](Self::classify) has done it already.
    pub fn motion(&mut self, ctx: &mut FrameContext<'_>) {
        if BOTH_AT_ONCE.on() {
            return;
        }
        self.refresh(ctx);
        let (Some(scene), Some(view)) = (&self.scene, &self.views[ctx.view_index]) else { return };
        let pass = ctx.encoder.compute("cs_motion");
        pass.set_pipeline(&self.stages[MOTION_PASS].pipeline);
        pass.set_bind_group(0, &view.motion, &[]);
        pass.set_bind_group(1, &scene.geometry, &[]);
        let [columns, rows] = tiles_of(ctx.targets.size);
        pass.dispatch_workgroups(columns, rows, 1);
    }
}
