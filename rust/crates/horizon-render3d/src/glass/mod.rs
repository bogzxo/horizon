//! Glass layers (plan section 7.8).
//!
//! Glass is drawn from the masked bin. The passes of the opaque image and of the shadows throw its triangles away, and
//! here they are drawn into a visibility buffer of their own: first the nearest layer, then what is nearest behind that.
//! Each layer becomes a surface as in `shade.wgsl`, and one pass lights them and lays them over the image. After the draw,
//! everything runs only over the tiles of 8 x 8 pixels where a layer shows, as most views have little glass.
//!
//! An instance with a material of the class [`CLASS_GLASS`] has the flags [`instance_flags`] gives. Without them its
//! glass is missing, or is drawn as something opaque without a shader.

pub mod panes;
pub mod seen;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use horizon_nanite::gpu::*;
use horizon_gpu::{BindGroupLayoutEntry, BindingResource, ShaderStages, TextureFormat, TextureViewDimension};

use crate::api::RenderWorld3D;
use crate::at_once::{array_at_once, join};
use crate::frame::{Commands, FrameContext};
use crate::late::{First, Late};
use crate::light::{ARRIVING, BRDF, FROXEL_GRID, LightingInputs, RESPONSES};
use crate::material::textures::map_bindings;
use crate::pass::*;
use crate::probe::{LOOKUP, TRACE};
use crate::inputs::Input;
use crate::resources::*;
use crate::shaders::{CLEAR, CLOUDS, COMMON, DRY, FOG_LOOK, GEOMETRY, GI, GLASS, GUSTS, LIGHTING, MOVES, PROTOTYPE, RESOLVE, SHADE, SHADOW, TYPES, VOLUMES, WIND};
use crate::shadow::{sample_bindings, sample_entries};
use crate::sky::atmosphere::linear_sampler;
use crate::trial::our_module;
use crate::sky::{GpuSkyLight, SKY_LIGHT, TABLE_FORMAT, bind, filtering, texture_smooth};

/// The most layers a view can have, as `glass.wgsl` has room for.
pub const MAX_LAYERS: u32 = 4;
const COLOR_FORMAT: TextureFormat = GB_COLOR_FORMAT;
const DATA_FORMAT: TextureFormat = TextureFormat::Rg32Uint;
/// Levels of the image behind the glass.
const BLUR_LEVELS: u32 = 6;

const C: ShaderStages = ShaderStages::COMPUTE;
const V: ShaderStages = ShaderStages::VERTEX;
const F: ShaderStages = ShaderStages::FRAGMENT;
const FLAT: TextureViewDimension = TextureViewDimension::D2;
const ARRAY: TextureViewDimension = TextureViewDimension::D2Array;

const LIST: &str = include_str!("list.wgsl");
const DRAW: &str = include_str!("draw.wgsl");
const SURFACE: &str = include_str!("surface.wgsl");
const AROUND: &str = include_str!("around.wgsl");
pub(crate) const TILES: &str = include_str!("tiles.wgsl");
const FIND: &str = include_str!("find.wgsl");
pub(crate) const ON_TILES: &str = include_str!("on_tiles.wgsl");
const BACK: &str = include_str!("back.wgsl");
/// Pixels of a tile each way, as the shaders know it.
pub(crate) const TILE: u32 = 8;
/// Before the places of the tiles.
pub(crate) const TILES_HEAD: [u32; 4] = [0, 8, 1, 0];

const fn geometry(stages: ShaderStages) -> [BindGroupLayoutEntry; 5] {
    [storage(0, stages), storage(1, stages), storage(2, stages), storage(3, stages), storage(4, stages)]
}
const fn written(binding: u32, format: TextureFormat) -> BindGroupLayoutEntry {
    storage_texture(binding, C, horizon_gpu::StorageTextureAccess::WriteOnly, format)
}

const ARGS_STAGE: usize = 0;
const LIST_STAGE: usize = 1;
const DRAW_STAGE: usize = 2;
const SURFACE_STAGE: usize = 3;
const BLUR_STAGE: usize = 4;
const AROUND_STAGE: usize = 5;
const OVER_STAGE: usize = 6;
const FIND_STAGE: usize = 7;
const BEHIND_STAGE: usize = 8;
const BACK_STAGE: usize = 9;

/// The next smaller level of a picture, for reflections too.
pub const BLUR: PassDesc = PassDesc {
    entry: "cs_glass_blur",
    also: &[],
    kind: PassKind::Compute,
    max_storage: 0,
    shader: &[COMMON, include_str!("blur.wgsl")],
    groups: &[&[texture_smooth(0, C, FLAT), written(1, HDR_FORMAT), filtering(2, C)]],
};

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_glass_args",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 3,
        shader: &[COMMON, LIST],
        groups: &[&[storage(0, C), storage_mut(1, C), storage_mut(2, C)]],
    },
    PassDesc {
        entry: "cs_glass_list",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 6,
        shader: &[COMMON, LIST],
        groups: &[&[storage(0, C), storage_mut(2, C), storage(3, C), storage(4, C), storage(5, C), storage_mut(6, C)]],
    },
    PassDesc {
        entry: "vs_glass",
        also: &["fs_glass"],
        kind: PassKind::IndirectDraw,
        max_storage: 8,
        shader: &[COMMON, TYPES, GEOMETRY, DRAW],
        groups: &[
            &[uniform::<GpuView>(0, V), texture_depth(1, F), texture_depth(2, F)],
            &geometry(V),
            &[storage(0, V), storage(1, V), storage(2, V)],
        ],
    },
    PassDesc {
        entry: "cs_glass_surface",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 8,
        shader: &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, RESOLVE, MOVES, PROTOTYPE, SHADE, DRY, TILES, ON_TILES, SURFACE],
        groups: &[
            &[
                uniform::<GpuView>(0, C),
                texture_uint(1, C),
                written(6, MOTION_FORMAT),
                written(7, COLOR_FORMAT),
                written(8, DATA_FORMAT),
                storage(10, C),
            ],
            &geometry(C),
            &[storage(0, C), storage(1, C)],
            &map_bindings(C),
        ],
    },
    BLUR,
    PassDesc {
        entry: "cs_glass_around",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 3,
        shader: &[COMMON, TYPES, SKY_LIGHT, VOLUMES, GI, TILES, ON_TILES, AROUND],
        groups: &[
            &[
                uniform::<GpuView>(0, C),
                texture_depth(1, C),
                texture_uint(2, C),
                uniform::<GpuSkyLight>(3, C),
                written(4, HDR_FORMAT),
                storage(10, C),
            ],
            &crate::gi::probe_bindings(C),
        ],
    },
    PassDesc {
        entry: "cs_glass_over",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 5,
        shader: &[COMMON, TYPES, SHADOW, FROXEL_GRID, ARRIVING, BRDF, RESPONSES, SKY_LIGHT, CLOUDS, LIGHTING, CLEAR, FOG_LOOK, TRACE, LOOKUP, TILES, ON_TILES, GLASS],
        groups: &[
            &[
                uniform::<GpuView>(0, C),
                uniform::<GpuEnvironment>(1, C),
                uniform::<GpuFroxelView>(2, C),
                uniform::<LightingInputs>(3, C),
                texture_depth(4, C),
                texture(16, C, horizon_gpu::TextureSampleType::Depth, ARRAY),
                texture(17, C, horizon_gpu::TextureSampleType::Float { filterable: false }, ARRAY),
                texture(18, C, horizon_gpu::TextureSampleType::Uint, ARRAY),
                texture_smooth(19, C, FLAT),
                filtering(20, C),
                texture(21, C, horizon_gpu::TextureSampleType::Float { filterable: false }, ARRAY),
                texture_load(22, C),
                written(23, HDR_FORMAT),
                texture_smooth(24, C, TextureViewDimension::D3),
                storage(10, C),
                crate::probe::bindings()[0],
                crate::probe::bindings()[1],
                texture_smooth(25, C, FLAT),
            ],
            &[storage(0, C), storage(1, C), texture_smooth(2, C, FLAT), filtering(3, C), uniform::<[GpuLight; MAX_LIGHTS as usize]>(8, C)],
            &[uniform::<GpuSkyLight>(0, C), texture_smooth(1, C, FLAT)],
            &sample_bindings(C),
        ],
    },
    PassDesc {
        entry: "cs_glass_find",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 1,
        shader: &[TILES, FIND],
        groups: &[&[texture_uint(1, C), storage_mut(2, C)]],
    },
    PassDesc {
        entry: "cs_glass_find_behind",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 2,
        shader: &[TILES, FIND],
        groups: &[&[texture_uint(1, C), storage_mut(2, C), storage(3, C)]],
    },
    PassDesc {
        entry: "cs_glass_back",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 1,
        shader: &[TILES, ON_TILES, BACK],
        groups: &[&[texture_depth(0, C), texture_load(1, C), written(2, HDR_FORMAT), storage(10, C)]],
    },
];

/// The flags an instance with these materials needs for its glass to be drawn, 0 without glass.
///
/// In a mesh that was cooked with its glass slots as `RasterClass::Masked`, [`INSTANCE_GLASS`] alone is enough. Then the rest
/// of the mesh stays in the opaque bin, which is faster.
pub fn instance_flags<'a>(materials: impl IntoIterator<Item = &'a GpuMaterial>) -> u32 {
    if materials.into_iter().any(is_glass) { INSTANCE_GLASS | INSTANCE_FORCE_MASKED } else { 0 }
}
pub fn is_glass(material: &GpuMaterial) -> bool {
    material.shader_class & (CLASSES - 1) == CLASS_GLASS
}

fn is_rough(material: &GpuMaterial) -> bool {
    is_glass(material) && material.roughness >= 0.05
}
/// Whether pixels of this glass may be rough. The bumps of a normal map that are smaller than a pixel make it so as well.
fn may_blur(material: &GpuMaterial) -> bool {
    is_rough(material) || is_glass(material) && material.normal_map & 0x8000 != 0
}
/// How many levels of the picture behind the glass there are. Smooth glass shows it as sharp as it is, and without glass there is
/// none.
pub fn levels_behind(ctx: &FrameContext<'_>) -> u32 {
    let [width, height] = ctx.targets.size;
    let rough = ctx.view.settings.glass_layers > 0 && ctx.world.materials.iter().any(is_rough);
    if rough { BLUR_LEVELS.min(width.max(height).ilog2() + 1) } else { 1 }
}

/// The large textures of a view. While a scene loads its buffers grow again and again, and these stay then.
struct Images {
    depth: horizon_gpu::Texture,
    color: horizon_gpu::Texture,
    data: horizon_gpu::Texture,
    /// In its first level come the pixels with glass, and in the others is what is behind them, smaller and smaller.
    behind: horizon_gpu::Texture,
    around: horizon_gpu::Texture,
}

/// What has to be made again when a buffer or texture behind it was replaced.
struct ViewState {
    /// Of the scene, the view, the maps and the sky.
    made_for: [u64; 4],
    /// `Glass::made` when these were made.
    number: u64,
    layers: u32,
    /// See [`levels_behind`].
    levels: u32,
    /// Whether there was glass in view, so that the layers are those of this frame.
    is_drawn: bool,
    /// Whether any of it needs the smaller levels of what is behind it.
    blurs_it: bool,
    inputs: Input,
    visibility: horizon_gpu::TextureView,
    images: Images,
    /// By layer: the depth to draw into, the inputs of the draw, and those of the surface.
    depths: Vec<horizon_gpu::TextureView>,
    draws: Vec<horizon_gpu::BindGroup>,
    /// The tiles where it shows, and what finds them.
    tiles: Vec<horizon_gpu::Buffer>,
    finds: Vec<horizon_gpu::BindGroup>,
    surfaces: Vec<horizon_gpu::BindGroup>,
    /// By layer, with light probes.
    around: Vec<horizon_gpu::BindGroup>,
    /// By level of `behind`, from 1 on, with its size in workgroups.
    blurs: Vec<(horizon_gpu::BindGroup, [u32; 2])>,
    /// By `frame & 1`, as the fog is in another volume each frame.
    over: [horizon_gpu::BindGroup; 2],
    over_rest: [horizon_gpu::BindGroup; 3],
    back: horizon_gpu::BindGroup,
    args: horizon_gpu::BindGroup,
    list: horizon_gpu::BindGroup,
    draw_geometry: horizon_gpu::BindGroup,
    draw_materials: horizon_gpu::BindGroup,
    surface_geometry: horizon_gpu::BindGroup,
    surface_materials: horizon_gpu::BindGroup,
    maps: horizon_gpu::BindGroup,
}

/// Made with the first glass, so a world without any pays nothing.
struct Kit {
    layouts: Vec<Vec<horizon_gpu::BindGroupLayout>>,
    /// By stage. The draw has none.
    compute: [Option<horizon_gpu::ComputePipeline>; PASSES.len()],
    draw: horizon_gpu::RenderPipeline,
    sampler: horizon_gpu::Sampler,
    /// The same as lighting has, see brdf_table.wgsl.
    table: horizon_gpu::TextureView,
    /// Stands for the layer before the first one.
    no_layer: horizon_gpu::TextureView,
    /// Stands for the smaller levels of the picture when all glass is smooth.
    no_smaller: horizon_gpu::TextureView,
    list: horizon_gpu::Buffer,
    list_args: horizon_gpu::Buffer,
    draw_args: horizon_gpu::Buffer,
    /// [`TILES_HEAD`], copied before every list of tiles.
    tiles_head: horizon_gpu::Buffer,
}

#[derive(Default)]
pub struct Glass {
    kit: Late<Kit>,
    /// The last stage with the shadows of plants that sway.
    swaying: Late<horizon_gpu::ComputePipeline>,
    views: Vec<Option<ViewState>>,
    /// How often a view got new textures.
    made: u64,
}

pub(crate) fn make_texture(
    gpu: &Gpu,
    label: &str,
    [width, height]: [u32; 2],
    [layers, levels]: [u32; 2],
    format: TextureFormat,
    usage: horizon_gpu::TextureUsages,
) -> horizon_gpu::Texture {
    gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
        label: Some(label),
        size: horizon_gpu::Extent3d { width, height, depth_or_array_layers: layers },
        mip_level_count: levels,
        sample_count: 1,
        dimension: horizon_gpu::TextureDimension::D2,
        format,
        usage: usage | horizon_gpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}
/// One layer and one level.
pub(crate) fn part(texture: &horizon_gpu::Texture, layer: u32, level: u32) -> horizon_gpu::TextureView {
    texture.create_view(&horizon_gpu::TextureViewDescriptor {
        dimension: Some(FLAT),
        base_array_layer: layer,
        array_layer_count: Some(1),
        base_mip_level: level,
        mip_level_count: Some(1),
        ..Default::default()
    })
}
pub(crate) fn whole(texture: &horizon_gpu::Texture) -> horizon_gpu::TextureView {
    texture.create_view(&horizon_gpu::TextureViewDescriptor { dimension: Some(ARRAY), ..Default::default() })
}

/// Fills a table of its own with the pass of the lighting, as the lighting keeps its table to itself.
pub(crate) fn brdf_table(gpu: &Gpu) -> horizon_gpu::TextureView {
    let pass = crate::light::PASSES.iter().find(|pass| pass.entry == "cs_brdf_table").expect("lighting makes its table");
    let table = make_texture(gpu, "BRDF table of the glass", [32; 2], [1; 2], TABLE_FORMAT, horizon_gpu::TextureUsages::STORAGE_BINDING);
    let table = table.create_view(&Default::default());
    let layouts = pass.bind_group_layouts(&gpu.device);
    let group = bind(gpu, pass.entry, &layouts[0], &[(0, BindingResource::TextureView(&table))]);
    let source = horizon_gpu::ShaderSource::Wgsl(pass.source().into());
    let pipeline = gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
        label: Some(pass.entry),
        layout: Some(&pass.pipeline_layout(&gpu.device, &layouts)),
        module: &gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor { label: Some(pass.entry), source }),
        entry_point: Some(pass.entry),
        compilation_options: Default::default(),
        cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let mut compute = encoder.begin_compute_pass(&Default::default());
    compute.set_pipeline(&pipeline);
    compute.set_bind_group(0, &group, &[]);
    compute.dispatch_workgroups(4, 4, 1);
    drop(compute);
    gpu.queue.submit([encoder.finish()]);
    table
}

fn compute(encoder: &mut Commands<'_>, record: &dyn Fn(&mut horizon_gpu::ComputePass<'_>)) {
    record(encoder.compute("glass"));
}

/// Puts the glass over the picture, with its light.
fn over(gpu: &Gpu, layouts: &[horizon_gpu::BindGroupLayout], constants: &[(&str, f64)]) -> horizon_gpu::ComputePipeline {
    let pass = &PASSES[OVER_STAGE];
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
        let module = |pass: &PassDesc| {
            let source = horizon_gpu::ShaderSource::Wgsl(pass.source().into());
            our_module(&gpu.device, horizon_gpu::ShaderModuleDescriptor { label: Some(pass.entry), source })
        };
        let compute = |stage: usize| {
            let pass = &PASSES[stage];
            if stage == OVER_STAGE {
                return Some(over(gpu, &layouts[stage], &[]));
            }
            (stage != DRAW_STAGE).then(|| {
                gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
                    label: Some(pass.entry),
                    layout: Some(&pass.pipeline_layout(&gpu.device, &layouts[stage])),
                    module: &module(pass),
                    entry_point: Some(pass.entry),
                    compilation_options: Default::default(),
                    cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
                })
            })
        };
        let pass = &PASSES[DRAW_STAGE];
        let both_sides = horizon_gpu::PrimitiveState::default();
        let layout = pass.pipeline_layout(&gpu.device, &layouts[DRAW_STAGE]);
        let draw = || crate::raster::vertex::pipeline(gpu, pass, &layout, &module(pass), both_sides);
        let (compute, (draw, table)) = join(|| array_at_once(compute), || join(draw, || brdf_table(gpu)));
        let args = |label| {
            use horizon_gpu::BufferUsages as U;
            let usage = U::STORAGE | U::INDIRECT;
            gpu.device.create_buffer(&horizon_gpu::BufferDescriptor { label: Some(label), size: 16, usage, mapped_at_creation: false })
        };
        let tiles_head = storage_buffer(gpu, "head of the tiles with glass", size_of_val(&TILES_HEAD) as u64);
        gpu.queue.write_buffer(&tiles_head, 0, bytemuck::bytes_of(&TILES_HEAD));
        let no_layer = make_texture(gpu, "no glass", [1; 2], [1; 2], DEPTH_FORMAT, horizon_gpu::TextureUsages::empty());
        let no_smaller = make_texture(gpu, "no rough glass", [1; 2], [1; 2], HDR_FORMAT, horizon_gpu::TextureUsages::empty());
        Self {
            compute,
            draw,
            sampler: linear_sampler(gpu),
            table,
            no_layer: no_layer.create_view(&Default::default()),
            no_smaller: no_smaller.create_view(&Default::default()),
            list: storage_buffer(gpu, "glass clusters", u64::from(VISIBLE_CAP) * 4),
            list_args: args("glass list arguments"),
            draw_args: args("glass draw arguments"),
            tiles_head,
            layouts,
        }
    }

    fn images(&self, ctx: &FrameContext<'_>, layers: u32, levels: u32) -> Images {
        use horizon_gpu::TextureUsages as U;
        let (gpu, targets) = (ctx.gpu, &*ctx.targets);
        let size = targets.size;
        // Everything opaque is lit, so what it is made of and what it mirrors isn't needed any more.
        let color = &targets.gb_color.texture;
        let color = match color.depth_or_array_layers() >= layers {
            true => color.clone(),
            false => make_texture(gpu, "glass colour", size, [layers, 1], COLOR_FORMAT, U::STORAGE_BINDING),
        };
        let mirrored = targets.reflections.texture();
        // Without reflections it is a single texel.
        let behind = match [mirrored.width(), mirrored.height()] == size && mirrored.mip_level_count() >= levels {
            true => mirrored.clone(),
            false => make_texture(gpu, "behind the glass", size, [1, levels], HDR_FORMAT, U::STORAGE_BINDING),
        };
        // One texel stands for no probes.
        let [around_size, around_layers] =
            if targets.probes.is_some() { [size.map(|v| v.div_ceil(2)), [layers, 1]] } else { [[1; 2], [1; 2]] };
        Images {
            depth: make_texture(gpu, "glass depth", size, [layers, 1], DEPTH_FORMAT, U::RENDER_ATTACHMENT),
            color,
            data: make_texture(gpu, "glass data", size, [layers, 1], DATA_FORMAT, U::STORAGE_BINDING),
            behind,
            around: make_texture(gpu, "around the glass", around_size, around_layers, HDR_FORMAT, U::STORAGE_BINDING),
        }
    }

    fn view_state(&self, ctx: &FrameContext<'_>, made_for: [u64; 4], layers: u32, levels: u32, images: Images) -> ViewState {
        use BindingResource::{Sampler, TextureView};
        use horizon_gpu::TextureUsages as U;
        let (gpu, scene, targets) = (ctx.gpu, &*ctx.scene, &*ctx.targets);
        let group = |stage: usize, number: usize, entries: &[(u32, BindingResource<'_>)]| {
            bind(gpu, PASSES[stage].entry, &self.layouts[stage][number], entries)
        };
        let buffers = |stage: usize, number: usize, list: &[&horizon_gpu::Buffer]| {
            let entries: Vec<_> = (0..).zip(list).map(|(at, b)| (at, b.as_entire_binding())).collect();
            group(stage, number, &entries)
        };

        let size = targets.size;
        let Images { depth, color, data, behind, around: around_image } = &images;
        // The lamps in it are done with.
        let visibility = targets.reaching.view.clone();
        let uniform = || (0, targets.uniform.as_entire_binding());

        let depths: Vec<_> = (0..layers).map(|layer| part(depth, layer, 0)).collect();
        let draws = (0..layers as usize).map(|layer| {
            let before = if layer == 0 { &self.no_layer } else { &depths[layer - 1] };
            group(DRAW_STAGE, 0, &[uniform(), (1, TextureView(&targets.depth.view)), (2, TextureView(before))])
        });
        let most = size.map(|v| u64::from(v.div_ceil(TILE))).iter().product::<u64>();
        let tiles: Vec<_> = (0..layers)
            .map(|_| {
                use horizon_gpu::BufferUsages as U;
                let (label, usage) = (Some("tiles with glass"), U::STORAGE | U::INDIRECT | U::COPY_DST);
                let size = (TILES_HEAD.len() as u64 + most) * 4;
                gpu.device.create_buffer(&horizon_gpu::BufferDescriptor { label, size, usage, mapped_at_creation: false })
            })
            .collect();
        let finds = (0..layers as usize).map(|layer| {
            let mut entries = vec![(1, TextureView(&visibility)), (2, tiles[layer].as_entire_binding())];
            if layer == 0 {
                return group(FIND_STAGE, 0, &entries);
            }
            entries.push((3, tiles[layer - 1].as_entire_binding()));
            group(BEHIND_STAGE, 0, &entries)
        });
        let finds: Vec<_> = finds.collect();
        // The picture has one motion for each pixel, and that of the nearest layer counts.
        let no_motion = make_texture(gpu, "motion of further glass", [1; 2], [1; 2], MOTION_FORMAT, U::STORAGE_BINDING);
        let no_motion = no_motion.create_view(&Default::default());
        let surfaces = (0..layers).map(|layer| {
            let (color, data) = (part(color, layer, 0), part(data, layer, 0));
            let entries = [
                uniform(),
                (1, TextureView(&visibility)),
                (6, TextureView(if layer == 0 { &targets.motion.view } else { &no_motion })),
                (7, TextureView(&color)),
                (8, TextureView(&data)),
                (10, tiles[layer as usize].as_entire_binding()),
            ];
            group(SURFACE_STAGE, 0, &entries)
        });
        let blurs = (1..levels).map(|level| {
            // The first one is the picture itself.
            let larger = if level == 1 { targets.hdr.view.clone() } else { part(behind, 0, level - 1) };
            let smaller = part(behind, 0, level);
            let entries = [(0, TextureView(&larger)), (1, TextureView(&smaller)), (2, Sampler(&self.sampler))];
            (group(BLUR_STAGE, 0, &entries), size.map(|v| (v >> level).max(1).div_ceil(8)))
        });

        let around = (0..if targets.probes.is_some() { layers } else { 0 }).map(|layer| {
            let (data, image) = (part(data, layer, 0), part(around_image, layer, 0));
            let entries = [
                uniform(),
                (1, TextureView(&depths[layer as usize])),
                (2, TextureView(&data)),
                (3, scene.sky.light.as_entire_binding()),
                (4, TextureView(&image)),
                (10, tiles[layer as usize].as_entire_binding()),
            ];
            group(AROUND_STAGE, 0, &entries)
        });

        let inputs = Input::of::<LightingInputs>(gpu);
        let (all_depths, all_colors, all_data) = (whole(depth), whole(color), whole(data));
        let all_around = whole(around_image);
        let behind_smaller = match levels {
            0 | 1 => self.no_smaller.clone(),
            _ => behind.create_view(&horizon_gpu::TextureViewDescriptor { base_mip_level: 1, mip_level_count: Some(levels - 1), ..Default::default() }),
        };
        let with_glass = part(behind, 0, 0);
        let [boxes, box_images] = crate::probe::entries(&targets.boxes);
        let over = [0, 1].map(|frame: usize| {
            group(
                OVER_STAGE,
                0,
                &[
                    uniform(),
                    (1, scene.environment.as_entire_binding()),
                    (2, scene.froxel_view.as_entire_binding()),
                    (3, inputs.binding()),
                    (4, TextureView(&targets.depth.view)),
                    (16, TextureView(&all_depths)),
                    (17, TextureView(&all_colors)),
                    (18, TextureView(&all_data)),
                    (19, TextureView(&targets.hdr.view)),
                    (20, Sampler(&self.sampler)),
                    (21, TextureView(&all_around)),
                    (22, TextureView(&targets.nearest)),
                    (23, TextureView(&with_glass)),
                    (24, TextureView(&targets.fog[frame])),
                    (10, tiles[0].as_entire_binding()),
                    boxes.clone(),
                    box_images.clone(),
                    (25, TextureView(&behind_smaller)),
                ],
            )
        });
        let back = [
            (0, TextureView(&depths[0])),
            (1, TextureView(&with_glass)),
            (2, TextureView(&targets.hdr.view)),
            (10, tiles[0].as_entire_binding()),
        ];
        let over_rest = [
            group(
                OVER_STAGE,
                1,
                &[
                    (0, scene.lights.as_entire_binding()),
                    (1, scene.light_masks.as_entire_binding()),
                    (2, TextureView(&self.table)),
                    (3, Sampler(&self.sampler)),
                    (8, scene.lights.as_entire_binding()),
                ],
            ),
            group(OVER_STAGE, 2, &[(0, scene.sky.light.as_entire_binding()), (1, TextureView(&scene.sky.sky_map))]),
            gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
                label: Some("shadows on glass"),
                layout: &self.layouts[OVER_STAGE][3],
                entries: &sample_entries(scene),
            }),
        ];
        let geometry =
            [&scene.instances, &scene.headers, &scene.page_table, &scene.geometry_heap, &scene.visible_clusters];
        let list = [
            (0, &scene.counters),
            (2, &self.draw_args),
            (3, &scene.instances),
            (4, &scene.visible_clusters),
            (5, &scene.raster_list),
            (6, &self.list),
        ];
        ViewState {
            made_for,
            number: 0,
            is_drawn: false,
            blurs_it: false,
            layers,
            levels,
            draws: draws.collect(),
            surfaces: surfaces.collect(),
            around: around.collect(),
            blurs: blurs.collect(),
            over,
            over_rest,
            back: group(BACK_STAGE, 0, &back),
            args: buffers(ARGS_STAGE, 0, &[&scene.counters, &self.list_args, &self.draw_args]),
            list: group(LIST_STAGE, 0, &list.map(|(at, buffer)| (at, buffer.as_entire_binding()))),
            draw_geometry: buffers(DRAW_STAGE, 1, &geometry),
            draw_materials: buffers(DRAW_STAGE, 2, &[&scene.materials, &scene.instance_materials, &self.list]),
            surface_geometry: buffers(SURFACE_STAGE, 1, &geometry),
            surface_materials: buffers(SURFACE_STAGE, 2, &[&scene.materials, &scene.instance_materials]),
            maps: scene.material_maps.bind_group(gpu, &self.layouts[SURFACE_STAGE][3]),
            inputs,
            visibility,
            images,
            depths,
            tiles,
            finds,
        }
    }
}

impl Glass {
    pub fn new(_gpu: &Gpu) -> Self {
        Self::default()
    }

    /// The pipelines, ahead of the first frame, if it has glass or `always`.
    pub fn make(&mut self, gpu: &Gpu, world: &RenderWorld3D, first: First) {
        let glass = first.needs_or_may(world.materials.iter().any(is_glass));
        let Self { kit, swaying, .. } = self;
        let sways = first.needs_or_may(world.instances.iter().any(|instance| instance.flags & INSTANCE_SWAYS != 0));
        let layouts = || PASSES[OVER_STAGE].bind_group_layouts(&gpu.device);
        let plants = || swaying.prepare(glass && sways, || over(gpu, &layouts(), WITH_PLANTS));
        join(plants, || kit.prepare(glass, || Kit::new(gpu)));
    }

    /// For a later scene, see [`Late::ahead`].
    pub fn ahead(&mut self, gpu: &Gpu) {
        self.kit.ahead(gpu, Kit::new);
        self.swaying.ahead(gpu, |gpu| over(gpu, &PASSES[OVER_STAGE].bind_group_layouts(&gpu.device), WITH_PLANTS));
    }

    /// Makes the pipelines again from new shaders.
    pub(crate) fn renew(&mut self) {
        (self.kit, self.swaying) = (Late::default(), Late::default());
        self.views.clear();
    }

    #[cfg(test)]
    pub fn is_there(&self) -> bool {
        self.kit.is_there()
    }
    #[cfg(test)]
    pub fn is_made(&self) -> bool {
        self.kit.is_made()
    }

    pub fn is_making(&self) -> bool {
        self.kit.is_making() || self.swaying.is_making()
    }

    /// The depth of the nearest layer of a view after [`Self::layers`], and a number that is another one when the texture is.
    pub fn nearest(&self, view_index: usize) -> Option<(u64, &horizon_gpu::TextureView)> {
        let state = self.views.get(view_index)?.as_ref().filter(|state| state.is_drawn)?;
        Some((state.number, &state.depths[0]))
    }

    /// Finds the layers and what they are made of. Says whether there is any glass for [`Self::over`].
    pub fn layers(&mut self, ctx: &mut FrameContext<'_>) -> bool {
        let layers = ctx.view.settings.glass_layers.min(MAX_LAYERS);
        self.views.resize_with(ctx.world.views.len().max(ctx.view_index + 1), || None);
        if layers == 0 || !ctx.world.materials.iter().any(is_glass) {
            self.views[ctx.view_index] = None;
            return false;
        }
        let Some(kit) = self.kit.get(ctx.gpu, Kit::new) else { return false };
        let levels = levels_behind(ctx);
        let scene = &*ctx.scene;
        let made_for =
            [scene.generation(), ctx.targets.generation(), scene.material_maps.generation(), scene.sky.generation()];
        let state = &mut self.views[ctx.view_index];
        let mut images = None;
        if state.as_ref().is_none_or(|s| s.made_for != made_for || s.layers != layers || s.levels != levels) {
            // The old textures go first, so that two sets of them never exist at once, or they stay.
            let keeps = |s: &ViewState| s.made_for[1] == made_for[1] && s.layers == layers && s.levels == levels;
            images = state.take().filter(keeps).map(|state| state.images);
        }
        let made = &mut self.made;
        let state = state.get_or_insert_with(|| {
            *made += 1;
            let images = images.unwrap_or_else(|| kit.images(ctx, layers, levels));
            ViewState { number: *made, ..kit.view_state(ctx, made_for, layers, levels, images) }
        });
        // The textures stay, so that a pane that comes into view has nothing to wait for.
        state.is_drawn = !crate::trial::GLASS_SEEN.on() || ctx.scene.glass_seen.is_in(ctx.world, ctx.view, ctx.targets.size);
        if !state.is_drawn {
            return false;
        }
        state.blurs_it = !crate::trial::GLASS_SEEN.on() || ctx.scene.glass_seen.has(ctx.world, ctx.view, ctx.targets.size, may_blur);
        let gi = ctx.environment().gi_mode.min(ctx.view.settings.gi as u32);
        state.inputs.write(0, bytemuck::bytes_of(&LightingInputs { gi, ..Default::default() }));
        for tiles in &state.tiles {
            ctx.encoder.copy_buffer_to_buffer(&kit.tiles_head, 0, tiles, 0, kit.tiles_head.size());
        }

        let [columns, rows] = ctx.targets.size.map(|v| v.div_ceil(TILE));
        let encoder = &mut ctx.encoder;
        let pipeline = |pass: &mut horizon_gpu::ComputePass<'_>, stage: usize| {
            if let Some(pipeline) = &kit.compute[stage] {
                pass.set_pipeline(pipeline);
            }
        };
        compute(encoder, &|pass| {
            pipeline(pass, ARGS_STAGE);
            pass.set_bind_group(0, &state.args, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        });
        compute(encoder, &|pass| {
            pipeline(pass, LIST_STAGE);
            pass.set_bind_group(0, &state.list, &[]);
            pass.dispatch_workgroups_indirect(&kit.list_args, 0);
        });
        for layer in 0..layers as usize {
            let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some("glass layer"),
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view: &state.visibility,
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT), store: horizon_gpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(horizon_gpu::RenderPassDepthStencilAttachment {
                    view: &state.depths[layer],
                    depth_ops: Some(horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(0.0), store: horizon_gpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&kit.draw);
            pass.set_bind_group(0, &state.draws[layer], &[]);
            pass.set_bind_group(1, &state.draw_geometry, &[]);
            pass.set_bind_group(2, &state.draw_materials, &[]);
            pass.draw_indirect(&kit.draw_args, 0);
            drop(pass);
            let tiles = &state.tiles[layer];
            compute(encoder, &|pass| {
                pipeline(pass, if layer == 0 { FIND_STAGE } else { BEHIND_STAGE });
                pass.set_bind_group(0, &state.finds[layer], &[]);
                match layer {
                    0 => pass.dispatch_workgroups(columns, rows, 1),
                    _ => pass.dispatch_workgroups_indirect(&state.tiles[layer - 1], 0),
                }
            });
            compute(encoder, &|pass| {
                pipeline(pass, SURFACE_STAGE);
                pass.set_bind_group(0, &state.surfaces[layer], &[]);
                pass.set_bind_group(1, &state.surface_geometry, &[]);
                pass.set_bind_group(2, &state.surface_materials, &[]);
                pass.set_bind_group(3, &state.maps, &[]);
                pass.dispatch_workgroups_indirect(tiles, 0);
                if let (Some(around), Some(probes)) = (state.around.get(layer), &ctx.targets.probes) {
                    pipeline(pass, AROUND_STAGE);
                    pass.set_bind_group(0, around, &[]);
                    pass.set_bind_group(1, probes, &[]);
                    pass.dispatch_workgroups_indirect(tiles, 0);
                }
            });
        }
        ctx.part("glass: layers");
        true
    }

    /// Lights the layers and lays them over the picture as it is now.
    pub fn over(&mut self, ctx: &mut FrameContext<'_>) {
        let Some(kit) = self.kit.get(ctx.gpu, Kit::new) else { return };
        let Some(state) = self.views.get(ctx.view_index).and_then(Option::as_ref) else { return };
        let mut last = kit.compute[OVER_STAGE].as_ref();
        if ctx.scene.finds_plants {
            let layouts = kit.layouts[OVER_STAGE].clone();
            // Until it is there plants throw no shadow on glass.
            last = self.swaying.get(ctx.gpu, move |gpu| over(gpu, &layouts, WITH_PLANTS)).map(|made| &*made).or(last);
        }
        if state.blurs_it && !state.blurs.is_empty() {
            compute(&mut ctx.encoder, &|pass| {
                kit.compute[BLUR_STAGE].iter().for_each(|blur| pass.set_pipeline(blur));
                for (group, [columns, rows]) in &state.blurs {
                    pass.set_bind_group(0, group, &[]);
                    pass.dispatch_workgroups(*columns, *rows, 1);
                }
            });
        }
        ctx.part("glass: picture behind");
        compute(&mut ctx.encoder, &|pass| {
            last.into_iter().for_each(|last| pass.set_pipeline(last));
            pass.set_bind_group(0, &state.over[(ctx.frame & 1) as usize], &[]);
            for (number, group) in (1..).zip(&state.over_rest) {
                pass.set_bind_group(number, group, &[]);
            }
            pass.dispatch_workgroups_indirect(&state.tiles[0], 0);
        });
        compute(&mut ctx.encoder, &|pass| {
            kit.compute[BACK_STAGE].iter().for_each(|back| pass.set_pipeline(back));
            pass.set_bind_group(0, &state.back, &[]);
            pass.dispatch_workgroups_indirect(&state.tiles[0], 0);
        });
        ctx.part("glass: light");
    }
}
