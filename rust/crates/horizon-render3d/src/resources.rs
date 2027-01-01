//! Buffers and textures that more than one folder uses (plan section 3.4).
//!
//! New memory from wgpu is zero, and everything here is made so that zero is neutral: page 0 of the
//! shadow table means "lit", an occlusion of 0 means "open", a fog of 0 means "clear". So a pass whose
//! slot hasn't run yet leaves a correct input for the passes after it.

use horizon_nanite::gpu::*;

use crate::material::textures::Maps;
use crate::sky::SkyMaps;
use crate::{Caps3D, RenderWorld3D, Settings3D, view};

/// A device and what it can do.
#[derive(Clone)]
pub struct Gpu {
    pub device: horizon_gpu::Device,
    pub queue: horizon_gpu::Queue,
    pub caps: Caps3D,
    pub inputs: crate::inputs::Inputs,
    pub start: crate::late::Start,
}

pub const VISIBILITY_FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Rg32Uint;
pub const DEPTH_FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Depth32Float;
pub const HZB_FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::R32Float;
pub const GB_COLOR_FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Rgba8Unorm;
pub const GB_NORMAL_FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::R32Uint;
pub const GB_PARAMS_FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Rgba8Unorm;
pub const HDR_FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Rgba16Float;
/// Two packed half floats.
pub const MOTION_FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::R32Uint;
pub const LAYER_FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Rgb10a2Unorm;

/// Froxels of the light masks, and lights they have room for.
pub const FROXELS: [u32; 3] = [16, 9, 24];
pub const MAX_LIGHTS: u32 = 1024;
/// Argument slots of each of the two node argument buffers.
pub const NODE_ARGS: u32 = 32;

/// Elements a buffer holds. The baseline is what fits a binding of 128 MiB, and where the plan lets a
/// buffer grow it is where it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capacity {
    pub instances: u32,
    pub meshes: u32,
    pub headers: u32,
    pub bvh_nodes: u32,
    /// Page slots of the geometry heap.
    pub heap_pages: u32,
    /// Virtual pages, `GpuView::page_capacity`.
    pub virtual_pages: u32,
    pub instance_materials: u32,
    pub materials: u32,
}

impl Capacity {
    pub fn new(settings: &Settings3D, caps: &Caps3D) -> Self {
        let binding = caps.max_binding.max(128 << 20);
        let heap = settings.geometry_heap_bytes.clamp(PAGE_BYTES as u64, binding);
        Self {
            instances: 32_768,
            meshes: 16_384,
            headers: (4 << 20) / size_of::<GpuClusterHeader>() as u32,
            bvh_nodes: (2 << 20) / size_of::<GpuBvhNode>() as u32,
            heap_pages: (heap / PAGE_BYTES as u64) as u32,
            virtual_pages: 65_536,
            instance_materials: 262_144,
            materials: 4_096,
        }
    }
}

pub(crate) fn buffer(gpu: &Gpu, label: &str, bytes: u64, usage: horizon_gpu::BufferUsages) -> horizon_gpu::Buffer {
    gpu.device.create_buffer(&horizon_gpu::BufferDescriptor { label: Some(label), size: bytes, usage, mapped_at_creation: false })
}

/// A storage buffer the CPU can fill and tests can read back.
pub fn storage_buffer(gpu: &Gpu, label: &str, bytes: u64) -> horizon_gpu::Buffer {
    use horizon_gpu::BufferUsages as U;
    buffer(gpu, label, bytes, U::STORAGE | U::COPY_DST | U::COPY_SRC)
}

/// The most that every card and every browser takes for a uniform buffer.
pub const MOST_UNIFORM: usize = 64 << 10;
/// A world may have more lamps, but the renderer only hands over the nearest that fit, whichever way they are read.
const _: () = assert!(MAX_LIGHTS as usize * size_of::<GpuLight>() <= MOST_UNIFORM);

/// One that shaders read as storage or as a uniform, so of [`MOST_UNIFORM`] at the most.
pub fn read_both_ways(gpu: &Gpu, label: &str, bytes: u64) -> horizon_gpu::Buffer {
    use horizon_gpu::BufferUsages as U;
    debug_assert!(bytes <= MOST_UNIFORM as u64);
    buffer(gpu, label, bytes, U::STORAGE | U::UNIFORM | U::COPY_DST | U::COPY_SRC)
}

pub fn uniform_buffer(gpu: &Gpu, label: &str, bytes: u64) -> horizon_gpu::Buffer {
    buffer(gpu, label, bytes, horizon_gpu::BufferUsages::UNIFORM | horizon_gpu::BufferUsages::COPY_DST)
}

pub(crate) fn args_buffer(gpu: &Gpu, label: &str, bytes: u64) -> horizon_gpu::Buffer {
    use horizon_gpu::BufferUsages as U;
    buffer(gpu, label, bytes, U::STORAGE | U::INDIRECT | U::COPY_DST | U::COPY_SRC)
}

/// What the shadow passes tell of the pages they have drawn.
#[derive(Default)]
pub struct ShadowNews {
    /// A bit for each page that the last run has drawn, `M_DRAWN` of shadow/store.wgsl. None before there are pages.
    pub drawn: Option<horizon_gpu::Buffer>,
    /// The counters of the culling run for the pages, as cull.wgsl numbers them, if this frame had one.
    pub counters: Option<horizon_gpu::Buffer>,
    /// The frame it is from.
    pub frame: u32,
    /// Goes up by one with a run whose bits say all that is new, and by two where they don't. A frame in which no page has anything to
    /// do has no run. So whoever knows the number of an earlier frame knows whether these bits are all that came since.
    pub runs: u32,
}

impl ShadowNews {
    pub(crate) fn tell(&mut self, frame: u32, rests: bool, everything: bool) {
        self.frame = frame;
        self.runs = self.runs.wrapping_add(if rests { 0 } else { 1 + u32::from(everything) });
    }
}

/// What all views share. Queues, lists and counters are used by one view after the other.
///
/// Whoever replaces a buffer or texture calls [`changed`](Self::changed), and whoever keeps a bind group
/// makes it again when [`generation`](Self::generation) is no longer the one it was made for.
pub struct SceneResources {
    generation: u64,
    pub capacity: Capacity,
    /// How many page slots the geometry heap may grow to. `capacity.heap_pages` is what it has.
    pub most_heap_pages: u32,
    /// Filled from `RenderWorld3D` (2A).
    pub instances: horizon_gpu::Buffer,
    pub instance_materials: horizon_gpu::Buffer,
    pub materials: horizon_gpu::Buffer,
    pub lights: horizon_gpu::Buffer,
    /// One [`GpuEnvironment`].
    pub environment: horizon_gpu::Buffer,
    /// What `environment` holds, once something was written.
    pub(crate) environment_now: Option<GpuEnvironment>,
    /// Filled when a mesh is registered, and by streaming (1C).
    pub meshes: horizon_gpu::Buffer,
    pub headers: horizon_gpu::Buffer,
    pub bvh_nodes: horizon_gpu::Buffer,
    pub geometry_heap: horizon_gpu::Buffer,
    /// Where each virtual page starts in the heap, in words, or `NONE` if it isn't resident. Then their stamps.
    pub page_table: horizon_gpu::Buffer,
    /// Work lists of culling (1D), read by both rasterisers.
    pub work_queue: horizon_gpu::Buffer,
    pub cluster_queue: horizon_gpu::Buffer,
    pub visible_clusters: horizon_gpu::Buffer,
    pub raster_list: horizon_gpu::Buffer,
    pub counters: horizon_gpu::Buffer,
    pub requests: horizon_gpu::Buffer,
    /// Even and odd levels. One buffer can't be read as arguments and written in the same dispatch.
    pub node_args: [horizon_gpu::Buffer; 2],
    /// One [`GpuFrameArgs`].
    pub frame_args: horizon_gpu::Buffer,
    /// [`NODE_ARGS`] times `(0, 1, 1, 0)`, copied over the argument buffers at the start of a view.
    pub args_template: horizon_gpu::Buffer,
    /// 32 words a froxel, written by the light masks (3A), read by lighting and fog.
    pub light_masks: horizon_gpu::Buffer,
    /// One [`GpuFroxelView`] (3A).
    pub froxel_view: horizon_gpu::Buffer,
    /// Of the shadow pages (3B), read by lighting and fog. All three start with a single element.
    pub shadow_views: horizon_gpu::Buffer,
    /// Slot + 1 of each virtual shadow page. 0 stands for no page, which is lit.
    pub shadow_table: horizon_gpu::Buffer,
    pub shadow_atlas: horizon_gpu::TextureView,
    /// Which shadow pages are new, for who keeps something that depends on them.
    pub shadow_news: ShadowNews,
    /// Something sways in the wind, so lighting makes what finds the shadows of plants (`SHADOW_PLANTS` in shadow.wgsl).
    pub plants_sway: bool,
    /// Lighting has that. Until then plants stand upright among all other shadows.
    pub finds_plants: bool,
    /// How much coarser than a texel shadows are drawn, because the heap has no room for the pages of geometry they want. 1
    /// for as fine as they show.
    pub coarser_shadows: f32,
    /// Where the glass of the world is, which [`Glass`](crate::glass::Glass) asks before it draws any.
    pub glass_seen: crate::glass::seen::Seen,
    /// The lights of the world that `lights` has, in the same order.
    pub lamps: crate::light::places::Places,
    /// Set by `Material::upload` (2B). A bind group made of it holds as long as its own generation, which
    /// `changed` has no part in.
    pub material_maps: Maps,
    /// The sky's tables and the sunlight at the camera. `Light::masks` (3A) fills them in the step `LightMasks` of each view,
    /// so in every step after it they belong to this frame and this view, in `Lighting` too. A step before it
    /// would see those of the view drawn last. Without a sky they are single black texels, and the sun is still right.
    pub sky: SkyMaps,
    /// What the ground remembers, for grass and snow. It has a generation of its own.
    pub tracks: crate::tracks::TracksMap,
    /// What lies above each place around the camera. Nothing before there is a weather.
    pub cover: crate::weather::CoverMap,
}

impl SceneResources {
    /// Pages the geometry heap of a renderer starts with, 32 MiB.
    pub const FIRST_HEAP: u32 = 256;

    /// With a small geometry heap, which the streaming makes larger when the scene needs it.
    pub fn growing(gpu: &Gpu, capacity: Capacity) -> Self {
        let first = Capacity { heap_pages: capacity.heap_pages.min(Self::FIRST_HEAP), ..capacity };
        Self { most_heap_pages: capacity.heap_pages, ..Self::new(gpu, first) }
    }

    pub fn new(gpu: &Gpu, capacity: Capacity) -> Self {
        let sized = |label: &str, count: u32, size: usize| storage_buffer(gpu, label, u64::from(count) * size as u64);
        let item = size_of::<GpuWorkItem>();
        let this = Self {
            generation: 0,
            capacity,
            most_heap_pages: capacity.heap_pages,
            instances: sized("instances", capacity.instances, size_of::<GpuInstance>()),
            instance_materials: sized("instance materials", capacity.instance_materials, 4),
            materials: sized("materials", capacity.materials, size_of::<GpuMaterial>()),
            lights: read_both_ways(gpu, "lights", u64::from(MAX_LIGHTS) * size_of::<GpuLight>() as u64),
            environment: uniform_buffer(gpu, "environment", size_of::<GpuEnvironment>() as u64),
            environment_now: None,
            meshes: sized("meshes", capacity.meshes, size_of::<GpuMesh>()),
            headers: sized("cluster headers", capacity.headers, size_of::<GpuClusterHeader>()),
            bvh_nodes: sized("BVH nodes", capacity.bvh_nodes, size_of::<GpuBvhNode>()),
            geometry_heap: sized("geometry heap", capacity.heap_pages, PAGE_BYTES),
            page_table: sized("page table", capacity.virtual_pages, 8),
            work_queue: sized("work queue", QUEUE_CAP * 4, item),
            cluster_queue: sized("cluster queue", CLUSTER_CAP * 2, item),
            visible_clusters: sized("visible clusters", VISIBLE_CAP, size_of::<GpuVisibleCluster>()),
            raster_list: sized("raster list", horizon_nanite::gpu::BRICK_RECORDS, 4),
            counters: sized("counters", COUNTER_WORDS, 4),
            requests: sized("page requests", REQUEST_CAP, 8),
            node_args: ["even node args", "odd node args"].map(|l| args_buffer(gpu, l, u64::from(NODE_ARGS) * 16)),
            frame_args: args_buffer(gpu, "frame args", size_of::<GpuFrameArgs>() as u64),
            args_template: sized("args template", NODE_ARGS, 16),
            light_masks: sized("light masks", FROXELS.iter().product::<u32>() * (MAX_LIGHTS / 32), 4),
            froxel_view: uniform_buffer(gpu, "froxel view", size_of::<GpuFroxelView>() as u64),
            shadow_views: crate::shadow::views_buffer(gpu),
            shadow_table: sized("shadow page table", 1, 4),
            plants_sway: false,
            finds_plants: false,
            coarser_shadows: 1.0,
            glass_seen: Default::default(),
            lamps: Default::default(),
            shadow_atlas: single_texel(gpu, "shadow atlas", DEPTH_FORMAT, horizon_gpu::TextureDimension::D2),
            shadow_news: Default::default(),
            material_maps: Maps::empty(gpu),
            sky: SkyMaps::empty(gpu),
            tracks: crate::tracks::TracksMap::empty(gpu),
            cover: Default::default(),
        };
        let template = [[0u32, 1, 1, 0]; NODE_ARGS as usize];
        gpu.queue.write_buffer(&this.args_template, 0, bytemuck::cast_slice(&template));
        // Zero would name the start of the heap, so no page is resident before it says so.
        let absent = vec![NONE; capacity.virtual_pages as usize];
        gpu.queue.write_buffer(&this.page_table, 0, bytemuck::cast_slice(&absent));
        this
    }

    /// How many instances of a world are in the buffer. Whoever goes over them asks here and not the world, which may
    /// have more than there is room for.
    pub fn instances_of(&self, world: &RenderWorld3D) -> u32 {
        world.instances.len().min(self.capacity.instances as usize) as u32
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// A buffer or texture was replaced, so bind groups have to be made again.
    pub fn changed(&mut self) {
        self.generation += 1;
    }
}

fn single_texel(gpu: &Gpu, label: &str, format: horizon_gpu::TextureFormat, dimension: horizon_gpu::TextureDimension) -> horizon_gpu::TextureView {
    let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
        label: Some(label),
        size: horizon_gpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension,
        format,
        usage: horizon_gpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    texture.create_view(&Default::default())
}

/// A screen-sized texture with its whole view.
#[derive(Clone)]
pub struct Target {
    pub texture: horizon_gpu::Texture,
    pub view: horizon_gpu::TextureView,
}

impl Target {
    pub fn new(gpu: &Gpu, label: &str, [width, height]: [u32; 2], mips: u32, format: horizon_gpu::TextureFormat, usage: horizon_gpu::TextureUsages) -> Self {
        let [target] = Self::layers(gpu, label, [width, height], mips, format, usage);
        target
    }

    /// Each is a layer of the same texture, so that something else can have all of them as an array.
    pub fn layers<const N: usize>(
        gpu: &Gpu,
        label: &str,
        [width, height]: [u32; 2],
        mips: u32,
        format: horizon_gpu::TextureFormat,
        usage: horizon_gpu::TextureUsages,
    ) -> [Self; N] {
        let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
            label: Some(label),
            size: horizon_gpu::Extent3d { width, height, depth_or_array_layers: N as u32 },
            mip_level_count: mips,
            sample_count: 1,
            dimension: horizon_gpu::TextureDimension::D2,
            format,
            usage: usage | horizon_gpu::TextureUsages::TEXTURE_BINDING | horizon_gpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        std::array::from_fn(|layer| {
            let view = texture.create_view(&horizon_gpu::TextureViewDescriptor {
                dimension: Some(horizon_gpu::TextureViewDimension::D2),
                base_array_layer: layer as u32,
                array_layer_count: Some(1),
                ..Default::default()
            });
            Self { texture: texture.clone(), view }
        })
    }
}

/// What meshes are culled for while [`View3D::freeze_culling`](crate::View3D::freeze_culling) is on.
pub struct Frozen {
    /// The view of the last frame before it, and the buffer that culling reads it from.
    pub view: GpuView,
    pub uniform: horizon_gpu::Buffer,
    /// What that frame hid. The HZB of the view goes on, because fog and ambient occlusion read it too.
    pub hzb: Target,
}

impl Frozen {
    /// Copies the HZB that the last frame left, so it has to be recorded before anything of this frame.
    pub fn new(gpu: &Gpu, encoder: &mut horizon_gpu::CommandEncoder, last: &GpuView, left: &Target) -> Self {
        let texture = &left.texture;
        let (size, mips) = ([texture.width(), texture.height()], texture.mip_level_count());
        let hzb = Target::new(gpu, "HZB of a frozen view", size, mips, HZB_FORMAT, horizon_gpu::TextureUsages::COPY_DST);
        for mip_level in 0..mips {
            let level = |of| horizon_gpu::TexelCopyTextureInfo { mip_level, ..of };
            let extent = horizon_gpu::Extent3d { width: (size[0] >> mip_level).max(1), height: (size[1] >> mip_level).max(1), depth_or_array_layers: 1 };
            encoder.copy_texture_to_texture(level(texture.as_image_copy()), level(hzb.texture.as_image_copy()), extent);
        }
        Self { view: view::frozen(last), uniform: uniform_buffer(gpu, "frozen view", size_of::<GpuView>() as u64), hzb }
    }
}

/// What one view keeps from frame to frame. It is made anew when the size changes, and then its
/// `generation` differs from every earlier one.
pub struct ViewResources {
    pub(crate) resolution: crate::upscale::Resolution,
    pub(crate) jitter_ndc: glam::Vec2,
    pub(crate) video: (Option<u32>, bool),
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) evaluation: Option<horizon_gpu::VideoResult<horizon_gpu::Evaluation>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) interpolation: Option<horizon_gpu::MetalFxMotion>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) vibrance: Option<horizon_gpu::VideoResult<horizon_gpu::Evaluation>>,
    generation: u64,
    /// Rendered pixels.
    pub size: [u32; 2],
    /// Exact jittered camera transform used to rasterise depth this frame.
    pub view_projection: glam::Mat4,
    /// One [`GpuView`], written before the frame is recorded.
    pub uniform: horizon_gpu::Buffer,
    /// `(visible cluster + 1, triangle)`, 0 for the sky.
    pub visibility: Target,
    /// Which lamps reach each pixel, until it is lit. After that it holds what `visibility` does for the glass, a layer after
    /// the other.
    pub reaching: Target,
    pub depth: Target,
    pub hzb: Target,
    pub frozen: Option<Box<Frozen>>,
    /// A layer of one texture with `gb_params`. Once a pixel is lit, both hold what the first two layers of glass are made of.
    pub gb_color: Target,
    pub gb_normal: Target,
    pub gb_params: Target,
    pub hdr: Target,
    pub motion: Target,
    /// The finished image, in display values.
    pub layer: Target,
    /// The same with the line round what is marked, made when something is. Apart from the image, so that another
    /// line needs no other image.
    pub lined: Option<Target>,
    /// Inputs of deferred lighting that other slots make. Each starts as one neutral texel, and its slot
    /// replaces it by one of the size it wants and calls [`changed`](Self::changed).
    ///
    /// Bent normal in rgb and occlusion in alpha, 0 for open (3C).
    pub occlusion: horizon_gpu::TextureView,
    /// Lux of indirect light arriving at a pixel, and in alpha the share of the sky in what is around it (4G). There are two images
    /// where one goes on from the other. A bind group for each of them holds as long as they do, and `indirect_now` says which one
    /// a frame has.
    pub indirect: [horizon_gpu::TextureView; 2],
    pub indirect_now: usize,
    /// What the HDR image was in the last frame when all surfaces were lit, for `trial::LIGHT_TURNS`. One texel without.
    pub lit_before: horizon_gpu::TextureView,
    /// What the map of `trial::SHOW_TURNS` is drawn from.
    pub waits: crate::debug::Waits,
    /// Group 1 of a pass that asks the light probes, see `gi::probe_bindings`. None while there are none.
    pub probes: Option<horizon_gpu::BindGroup>,
    /// Reflected light in rgb, and in alpha how much of it is known. The sky fills the rest (4B). After the lighting the glass keeps the
    /// picture behind it there.
    pub reflections: horizon_gpu::TextureView,
    /// Unjittered units in metres, zero when the specular ray missed.
    #[cfg(not(target_arch = "wasm32"))]
    pub specular_hit: Option<horizon_gpu::TextureView>,
    /// The nearest depth below each texel, with the layout of the HZB, for rays over the screen. One texel without reflections.
    pub nearest: horizon_gpu::TextureView,
    /// The reflection probes, for every pass with `probe::LOOKUP`.
    pub boxes: crate::probe::Shown,
    /// The light of the last frame that was finished before the tone map, and which frame that was.
    pub last: Option<(u32, horizon_gpu::TextureView)>,
    /// Volume of scattered light in rgb and opacity in alpha (4C). Even frames have the first of them and odd ones the other,
    /// and in between each holds the light that the next frame goes on from.
    pub fog: [horizon_gpu::TextureView; 2],
    /// How much of each pixel are particles, which TAA then takes from this frame. One texel without any.
    pub fresh: horizon_gpu::TextureView,
    /// The scene has only begun and the light around the camera isn't there yet, so nobody is used to how bright it is.
    pub begins: bool,
    /// This is a face of a cube, which shows the backs of surfaces too.
    pub capture: bool,
    /// What a face of a light probe is lit by, in place of the surroundings of the world, and which part of the light it is lit for
    /// now. See gi/shares.rs.
    pub environment: Option<GpuEnvironment>,
    pub part: Option<usize>,
    /// Where the faces of a cube get their data from, see [`FrameContext::write`](crate::frame::FrameContext::write).
    pub belt: Option<horizon_gpu::util::StagingBelt>,
    /// Metres up to which this view draws strands in place of hair cards, 0 for cards everywhere, and the pixels in which this frame has
    /// some: left, top, width and height.
    pub strands: f32,
    pub hair: Option<[u32; 4]>,
    pub(crate) hair_strands: u32,
    pub(crate) strand_ids: Option<Target>,
    pub(crate) strand_pick_view: Option<horizon_gpu::Buffer>,
    pub(crate) strands_answer: bool,
    /// While the steps are timed, what they consist of.
    pub(crate) parts: Option<crate::parts::Parts>,
}

fn no_fog(gpu: &Gpu) -> [horizon_gpu::TextureView; 2] {
    let texel = single_texel(gpu, "fog", horizon_gpu::TextureFormat::Rgba16Float, horizon_gpu::TextureDimension::D3);
    [texel.clone(), texel]
}

fn no_fresh(gpu: &Gpu) -> horizon_gpu::TextureView {
    single_texel(gpu, "no particles", horizon_gpu::TextureFormat::R8Unorm, horizon_gpu::TextureDimension::D2)
}

impl ViewResources {
    /// `generation` has to be one no earlier resources of this view had.
    pub fn new(gpu: &Gpu, size: [u32; 2], generation: u64) -> Self {
        Self::with_resolution(gpu, crate::upscale::Resolution::native(size), generation)
    }

    pub(crate) fn with_resolution(gpu: &Gpu, resolution: crate::upscale::Resolution, generation: u64) -> Self {
        let size = resolution.rendered;
        use horizon_gpu::TextureUsages as U;
        let target = |label: &str, format, usage| Target::new(gpu, label, size, 1, format, usage);
        let (hzb_size, hzb_mips) = view::hzb_size(size);
        let input = |label: &str, dimension| single_texel(gpu, label, horizon_gpu::TextureFormat::Rgba16Float, dimension);
        let flat = horizon_gpu::TextureDimension::D2;
        const { assert!(matches!((GB_COLOR_FORMAT, GB_PARAMS_FORMAT), (horizon_gpu::TextureFormat::Rgba8Unorm, horizon_gpu::TextureFormat::Rgba8Unorm))) };
        let surface = U::STORAGE_BINDING | U::RENDER_ATTACHMENT;
        let [gb_color, gb_params] = Target::layers(gpu, "G-buffer colour and parameters", size, 1, GB_COLOR_FORMAT, surface);
        Self {
            generation,
            size,
            resolution,
            jitter_ndc: glam::Vec2::ZERO,
            video: (None, false),
            #[cfg(not(target_arch = "wasm32"))]
            evaluation: None,
            #[cfg(not(target_arch = "wasm32"))]
            interpolation: None,
            #[cfg(not(target_arch = "wasm32"))]
            vibrance: None,
            view_projection: glam::Mat4::IDENTITY,
            uniform: uniform_buffer(gpu, "view", size_of::<GpuView>() as u64),
            visibility: target("visibility", VISIBILITY_FORMAT, U::RENDER_ATTACHMENT),
            reaching: target("lights that reach a pixel", VISIBILITY_FORMAT, U::STORAGE_BINDING | U::RENDER_ATTACHMENT),
            depth: target("depth", DEPTH_FORMAT, U::RENDER_ATTACHMENT),
            hzb: Target::new(gpu, "HZB", hzb_size, hzb_mips, HZB_FORMAT, U::STORAGE_BINDING),
            frozen: None,
            gb_color,
            gb_normal: target("G-buffer normal", GB_NORMAL_FORMAT, surface),
            gb_params,
            hdr: target("HDR colour", HDR_FORMAT, U::STORAGE_BINDING | U::RENDER_ATTACHMENT),
            motion: target("motion", MOTION_FORMAT, U::STORAGE_BINDING | U::RENDER_ATTACHMENT | U::COPY_SRC | U::COPY_DST),
            layer: Target::new(gpu, "3D layer", resolution.output, 1, LAYER_FORMAT,
                if resolution.vibrance { U::RENDER_ATTACHMENT | U::STORAGE_BINDING } else { U::RENDER_ATTACHMENT }),
            lined: None,
            occlusion: input("occlusion", flat),
            indirect: {
                let none = input("indirect light", flat);
                [none.clone(), none]
            },
            indirect_now: 0,
            lit_before: input("light of a frame", flat),
            waits: Default::default(),
            probes: None,
            reflections: input("reflections", flat),
            #[cfg(not(target_arch = "wasm32"))]
            specular_hit: None,
            nearest: single_texel(gpu, "no nearest depths", HZB_FORMAT, flat),
            boxes: crate::probe::Shown::new(gpu),
            last: None,
            fog: no_fog(gpu),
            fresh: no_fresh(gpu),
            begins: false,
            capture: false,
            environment: None,
            part: None,
            belt: None,
            strands: 0.0,
            hair: None,
            hair_strands: 0,
            strand_ids: None,
            strand_pick_view: None,
            strands_answer: false,
            parts: None,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn changed(&mut self) {
        self.generation += 1;
    }
    /// The fog is one neutral texel again.
    pub(crate) fn no_fog(&mut self, gpu: &Gpu) {
        self.fog = no_fog(gpu);
        self.changed();
    }
    /// No particles any more.
    pub(crate) fn no_fresh(&mut self, gpu: &Gpu) {
        self.fresh = no_fresh(gpu);
        self.changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_capacities_fit_a_baseline_binding() {
        let limit = u64::from(horizon_gpu::Limits::default().max_storage_buffer_binding_size);
        assert_eq!(limit, 128 << 20);
        for settings in [Settings3D::low(), Settings3D::default(), Settings3D::high()] {
            let c = Capacity::new(&settings, &Caps3D::default());
            assert!(u64::from(c.heap_pages) * PAGE_BYTES as u64 <= limit);
            assert!(u64::from(c.instances) * size_of::<GpuInstance>() as u64 <= limit);
            assert!(u64::from(CLUSTER_CAP) * 2 * size_of::<GpuWorkItem>() as u64 <= limit);
        }
        assert_eq!(Capacity::new(&Settings3D::default(), &Caps3D::default()).heap_pages, 1024);
        let large = Caps3D { max_binding: 2 << 30, ..Default::default() };
        assert_eq!(Capacity::new(&Settings3D::high(), &large).heap_pages, 16_384);
    }
}
