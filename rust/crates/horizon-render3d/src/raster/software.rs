//! The compute rasteriser for small clusters, in its three variants (plan section 5.5), and the choice of how
//! a view is drawn.

use std::mem::offset_of;

use horizon_graphics::own_shader;
use horizon_nanite::gpu::{BIN_SOFTWARE, GpuFrameArgs, GpuRasterParams, GpuView};
use horizon_gpu::{BindGroupLayoutEntry, ShaderStages, StorageTextureAccess, TextureFormat};

use crate::at_once::join;
use crate::frame::{FrameContext, Occlusion};
use crate::material::textures::map_bindings;
use crate::pass::*;
use crate::raster::geometry_bindings;
use crate::resources::{Gpu, uniform_buffer};
use crate::shaders::{BRICK, COMMON, DETAIL, GEOMETRY, GUSTS, RESOLVE, SOFTWARE, SOFTWARE32, SOFTWARE64, SOFTWARE64_TEXTURE, TYPES, WIND};
use crate::{Caps3D, HardwareRaster, Settings3D, SoftwareRaster};

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod tests;

mod grove;
pub(crate) mod audit;
mod mask;
use crate::shaders::BRICK_SHAPE as SHAPE;
const MASK: &str = include_str!("software/mask.wgsl");
pub(crate) use grove::checking;

const C: ShaderStages = ShaderStages::COMPUTE;
const SLOTS: usize = 2048;
const VIEW: &[BindGroupLayoutEntry] = &[
    uniform::<GpuView>(0, C), uniform_offset::<GpuRasterParams>(1, C), uniform::<[[u32; 8]; SLOTS]>(2, C), texture_load(3, C), texture_depth(4, C),
];
const MAPS: &[BindGroupLayoutEntry] = &map_bindings(C);
// The prepass writes one survivor mask per visible slot after the bins.
// Reuse the same binding to keep all three paths within eight buffers.
const MASK_GEOMETRY: [BindGroupLayoutEntry; 7] = {
    let mut bindings = geometry_bindings(C, C);
    bindings[5] = storage_mut(5, C);
    bindings
};

const fn variant(
    also: &'static [&'static str],
    shader: &'static [&'static str],
    groups: &'static [&'static [BindGroupLayoutEntry]],
) -> PassDesc {
    PassDesc { entry: "cs_software", also, kind: PassKind::IndirectCompute, max_storage: 8, shader, groups }
}

/// S64, S64T and S32, in this order.
pub const PASSES: &[PassDesc] = &[
    variant(
        &["cs_splats"],
        &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, SOFTWARE, DETAIL, RESOLVE, SHAPE, BRICK, SOFTWARE64],
        &[VIEW, &geometry_bindings(C, C), &[storage_mut(0, C)], MAPS],
    ),
    variant(
        &["cs_forget", "cs_splats"],
        &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, SOFTWARE, DETAIL, RESOLVE, SHAPE, BRICK, SOFTWARE64_TEXTURE],
        &[
            VIEW,
            &geometry_bindings(C, C),
            &[storage_texture(0, C, StorageTextureAccess::Atomic, TextureFormat::R64Uint)],
            MAPS,
        ],
    ),
    variant(
        &["cs_splats"],
        &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, SOFTWARE, DETAIL, RESOLVE, SHAPE, BRICK, SOFTWARE32],
        &[VIEW, &geometry_bindings(C, C), &[storage_mut(0, C)], MAPS],
    ),
    PassDesc {
        entry: "cs_grove_check", also: &["cs_grove_difference"], kind: PassKind::IndirectCompute, max_storage: 8,
        shader: &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, SOFTWARE, DETAIL, RESOLVE, SHAPE, BRICK, include_str!("software/grove.wgsl")],
        groups: &[VIEW, &geometry_bindings(C, C), &[storage_mut(0, C), texture_uint(1, C)], MAPS],
    },
    mask::PASS,
];

/// Bytes a pixel takes, whichever way it is kept.
pub const PIXEL_BYTES: u64 = 8;

/// The place of a variant in [`PASSES`] and in every array by variant. `None` for `Off`.
pub(super) fn number(software: SoftwareRaster) -> Option<usize> {
    match software {
        SoftwareRaster::S64 => Some(0),
        SoftwareRaster::S64Texture => Some(1),
        SoftwareRaster::S32 => Some(2),
        SoftwareRaster::Off => None,
    }
}

/// Epochs a pixel can tell apart, apart from 0 for one that was never written.
const EPOCHS: [u32; 3] = [127, 127, 3];

/// A [`GpuRasterParams`] for every epoch, pass and phase. They never change, so any number of views can be
/// recorded before the queue sees the first.
pub(super) struct Params {
    pub buffer: horizon_gpu::Buffer,
    stride: u32,
}

impl Params {
    fn new(gpu: &Gpu) -> Self {
        let size = size_of::<GpuRasterParams>();
        let stride = size.next_multiple_of(gpu.device.limits().min_uniform_buffer_offset_alignment as usize);
        let mut bytes = vec![0; stride * (EPOCHS[0] as usize + 1) * 4];
        for (slot, bytes) in (0u32..).zip(bytes.chunks_exact_mut(stride)) {
            let params = GpuRasterParams { bin: BIN_SOFTWARE, second_pass: slot / 2 % 2, phase: slot % 2, pad: slot / 4 };
            bytes[..size].copy_from_slice(bytemuck::bytes_of(&params));
        }
        let buffer = uniform_buffer(gpu, "software raster parameters", bytes.len() as u64);
        gpu.queue.write_buffer(&buffer, 0, &bytes);
        Self { buffer, stride: stride as u32 }
    }

    pub fn offset(&self, epoch: u32, pass: Occlusion, phase: u32) -> u32 {
        (epoch * 4 + pass as u32 * 2 + phase) * self.stride
    }

    pub fn binding(&self) -> horizon_gpu::BindingResource<'_> {
        horizon_gpu::BindingResource::Buffer(horizon_gpu::BufferBinding {
            buffer: &self.buffer,
            offset: 0,
            size: horizon_gpu::BufferSize::new(size_of::<GpuRasterParams>() as u64),
        })
    }
}

enum Kept {
    Buffer(horizon_gpu::Buffer),
    Texture(horizon_gpu::TextureView),
}

/// The pixels of one variant. The views share them, because each is merged before the next is drawn.
pub(super) struct Pixels {
    /// For a buffer only their product counts.
    size: [u32; 2],
    kept: Kept,
    /// Differs from that of every earlier one.
    pub generation: u64,
    /// Epoch of what was drawn last.
    pub epoch: u32,
}

impl Pixels {
    fn new(gpu: &Gpu, variant: usize, size: [u32; 2], generation: u64) -> Self {
        // New memory from wgpu is zero, which is epoch 0.
        let kept = if variant == 1 {
            let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
                label: Some("software pixels"),
                size: horizon_gpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: horizon_gpu::TextureDimension::D2,
                format: TextureFormat::R64Uint,
                usage: horizon_gpu::TextureUsages::STORAGE_BINDING | horizon_gpu::TextureUsages::STORAGE_ATOMIC,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            Kept::Texture(texture.create_view(&Default::default()))
        } else {
            Kept::Buffer(gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
                label: Some("software pixels"),
                size: u64::from(size[0]) * u64::from(size[1]) * PIXEL_BYTES,
                usage: horizon_gpu::BufferUsages::STORAGE | horizon_gpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }))
        };
        Self { size, kept, generation, epoch: 0 }
    }

    /// Whether a view of this size has room. A larger view may have been here first.
    fn holds(&self, size: [u32; 2]) -> bool {
        match self.kept {
            Kept::Buffer(_) => {
                u64::from(self.size[0]) * u64::from(self.size[1]) >= u64::from(size[0]) * u64::from(size[1])
            }
            Kept::Texture(_) => self.size[0] >= size[0] && self.size[1] >= size[1],
        }
    }

    pub fn binding(&self) -> horizon_gpu::BindingResource<'_> {
        match &self.kept {
            Kept::Buffer(buffer) => buffer.as_entire_binding(),
            Kept::Texture(view) => horizon_gpu::BindingResource::TextureView(view),
        }
    }
}

/// All eight storage bindings are in use. One uniform holds the part of each
/// material needed for alpha testing, in slot order. cull.wgsl keeps instances
/// beyond the table on hardware. Templates share their slots across cells.
struct Cutouts {
    buffer: horizon_gpu::Buffer,
    slots: Vec<[u32; 8]>,
    versions: [u64; 2],
}

fn cutout_slot(m: &horizon_nanite::gpu::GpuMaterial) -> [u32; 8] {
    [
        m.uv_scale[0].to_bits(), m.uv_scale[1].to_bits(), m.base_color[3].to_bits(), m.alpha_cutoff.to_bits(),
        m.base_color_map, m.flags, m.shader_class, 0,
    ]
}

impl Cutouts {
    fn new(gpu: &Gpu) -> Self {
        let buffer = uniform_buffer(gpu, "software cutouts", size_of::<[[u32; 8]; SLOTS]>() as u64);
        Self { buffer, slots: vec![[0; 8]; SLOTS], versions: [0; 2] }
    }

    fn update(&mut self, ctx: &FrameContext<'_>) {
        let world = ctx.world;
        if !self.versions.contains(&0) && self.versions == world.material_versions {
            return;
        }
        self.versions = world.material_versions;
        let mut end = 0;
        for (i, &id) in world.instance_materials.iter().take(SLOTS).enumerate() {
            let slot = world.materials.get(id as usize).map_or([0; 8], cutout_slot);
            if self.slots[i] != slot {
                self.slots[i] = slot;
                end = i + 1;
            }
        }
        if end != 0 {
            ctx.gpu.queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&self.slots[..end]));
        }
    }
}

struct Variant {
    layouts: Vec<horizon_gpu::BindGroupLayout>,
    pipeline: horizon_gpu::ComputePipeline,
    /// cs_forget on S64T, cs_grove_difference on the diagnostic variant.
    secondary: Option<horizon_gpu::ComputePipeline>,
    splats: Option<horizon_gpu::ComputePipeline>,
    mask: Option<mask::Mask>,
    /// Each with the generation it was made for.
    geometry: Option<(u64, horizon_gpu::BindGroup, Option<horizon_gpu::BindGroup>)>,
    maps: Option<(u64, horizon_gpu::BindGroup)>,
    views: Vec<Option<(u64, horizon_gpu::BindGroup)>>,
    pixels: Option<(Pixels, horizon_gpu::BindGroup)>,
}

impl Variant {
    fn new(gpu: &Gpu, variant: usize) -> Self {
        Self::with(gpu, &PASSES[variant], PASSES[variant].source())
    }

    fn with(gpu: &Gpu, desc: &PassDesc, source: String) -> Self {
        let mut layouts = desc.bind_group_layouts(&gpu.device);
        // The legacy comparison compiles an atomic load, which requires a UAV.
        if source.contains("raster_list: array<atomic<u32>>") {
            layouts[1] = gpu.device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
                label: Some("atomic raster list comparison"), entries: &MASK_GEOMETRY,
            });
        }
        let layout = desc.pipeline_layout(&gpu.device, &layouts);
        let source = horizon_gpu::ShaderSource::Wgsl(source.into());
        let module = own_shader(&gpu.device, horizon_gpu::ShaderModuleDescriptor { label: Some(desc.entry), source });
        let fused = u8::from(gpu.device.adapter_info().backend == horizon_gpu::Backend::Dx12);
        let constants = [("FUSED_WORLD", f64::from(fused))];
        let pipeline = |entry: &str| {
            gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&layout),
                module: &module,
                entry_point: Some(entry),
                // Triangles only name corners of their own cluster, and all of those are written first.
                compilation_options: horizon_gpu::PipelineCompilationOptions {
                    constants: &constants,
                    zero_initialize_workgroup_memory: false,
                },
                cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
            })
        };
        let splats = (desc.also.contains(&"cs_splats") && crate::trial::SPLAT_DRAW.on()).then(|| pipeline("cs_splats"));
        let auxiliary = desc.also.iter().copied().find(|name| *name != "cs_splats");
        let (pipeline, (mask, secondary)) = join(
            || pipeline(desc.entry),
            || ((desc.entry == "cs_software").then(|| mask::Mask::new(gpu)), auxiliary.map(&pipeline)),
        );
        Self {
            pipeline,
            mask,
            secondary,
            splats,
            layouts,
            geometry: None,
            maps: None,
            views: vec![],
            pixels: None,
        }
    }

    /// Makes the bind groups again whose buffers were replaced, and lets go of those of closed views.
    fn update(&mut self, ctx: &FrameContext<'_>, params: &Params, cutouts: &Cutouts) {
        let device = &ctx.gpu.device;
        let scene = &*ctx.scene;
        if self.geometry.as_ref().is_none_or(|(made_for, ..)| *made_for != scene.generation()) {
            let buffers = [
                &scene.instances,
                &scene.headers,
                &scene.page_table,
                &scene.geometry_heap,
                &scene.visible_clusters,
                &scene.raster_list,
                &scene.counters,
            ];
            let mut binding = 0;
            let entries = buffers.map(|buffer| {
                binding += 1;
                horizon_gpu::BindGroupEntry { binding: binding - 1, resource: buffer.as_entire_binding() }
            });
            let bind = |layout| device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
                label: Some("software raster geometry"), layout, entries: &entries,
            });
            let writable = self.mask.as_ref().map(|mask| bind(&mask.geometry));
            self.geometry = Some((scene.generation(), bind(&self.layouts[1]), writable));
        }
        let maps = &scene.material_maps;
        if self.maps.as_ref().is_none_or(|(made_for, _)| *made_for != maps.generation()) {
            self.maps = Some((maps.generation(), maps.bind_group(ctx.gpu, &self.layouts[3])));
        }
        self.views.resize_with(ctx.world.views.len().max(ctx.view_index + 1), || None);
        let view = &mut self.views[ctx.view_index];
        if view.as_ref().is_none_or(|(made_for, _)| *made_for != ctx.targets.generation()) {
            let group = device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
                label: Some("software raster view"),
                layout: &self.layouts[0],
                entries: &[
                    horizon_gpu::BindGroupEntry { binding: 0, resource: ctx.targets.uniform.as_entire_binding() },
                    horizon_gpu::BindGroupEntry { binding: 1, resource: params.binding() },
                    horizon_gpu::BindGroupEntry { binding: 2, resource: cutouts.buffer.as_entire_binding() },
                    horizon_gpu::BindGroupEntry { binding: 3, resource: horizon_gpu::BindingResource::TextureView(&ctx.targets.hzb.view) },
                    horizon_gpu::BindGroupEntry { binding: 4, resource: horizon_gpu::BindingResource::TextureView(&ctx.targets.depth.view) },
                ],
            });
            *view = Some((ctx.targets.generation(), group));
        }
    }

    /// Makes the pixels large enough for the view.
    fn make_room(&mut self, gpu: &Gpu, variant: usize, size: [u32; 2], generations: &mut u64) {
        if self.pixels.as_ref().is_some_and(|(pixels, _)| pixels.holds(size)) {
            return;
        }
        // A texture grows in each direction, or two views, one wide and one high, would take turns forever.
        let size = match &self.pixels {
            Some((Pixels { kept: Kept::Texture(_), size: old, .. }, _)) => [size[0].max(old[0]), size[1].max(old[1])],
            _ => size,
        };
        *generations += 1;
        let pixels = Pixels::new(gpu, variant, size, *generations);
        let group = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some("software pixels"),
            layout: &self.layouts[2],
            entries: &[horizon_gpu::BindGroupEntry { binding: 0, resource: pixels.binding() }],
        });
        self.pixels = Some((pixels, group));
    }
}

/// Holds the pixels, which [`Merge`](super::merge::Merge) reads.
pub struct Software {
    pub(super) params: Params,
    cutouts: Cutouts,
    /// Made when a view first asks for them.
    variants: [Option<Variant>; 3],
    generations: u64,
    card: Card,
    check: Option<grove::Check>,
}

impl Software {
    pub fn new(gpu: &Gpu) -> Self {
        Self { params: Params::new(gpu), cutouts: Cutouts::new(gpu), variants: [None, None, None], generations: 0, card: Card::new(gpu), check: None }
    }

    /// The pipelines, ahead of the first frame.
    pub fn make(&mut self, gpu: &Gpu, software: SoftwareRaster) {
        if let Some(number) = number(software) {
            self.variants[number].get_or_insert_with(|| Variant::new(gpu, number));
        }
    }

    /// How to draw a view of `size` pixels.
    pub fn choose(&self, settings: &Settings3D, size: [u32; 2]) -> Choice {
        self.card.choose(settings, size)
    }

    pub(super) fn pixels(&self, software: SoftwareRaster) -> Option<&Pixels> {
        self.variants[number(software)?].as_ref()?.pixels.as_ref().map(|(pixels, _)| pixels)
    }

    /// Draws the software bin of one pass. Does nothing while `FrameContext::software` is `Off`.
    pub fn record(&mut self, ctx: &mut FrameContext<'_>, pass: Occlusion) {
        // One that nothing is drawn with now would keep replaced buffers in memory.
        for variant in self.variants.iter_mut().flatten() {
            variant.geometry.take_if(|(made_for, ..)| *made_for != ctx.scene.generation());
        }
        let Some(number) = number(ctx.software) else { return };
        if pass == Occlusion::Second && grove::active(ctx) {
            if crate::trial::GROVE_AUDIT.on() { audit::keep_depth(ctx); }
            self.check.get_or_insert_with(|| grove::Check::new(ctx))
                .test(ctx, &self.params, &self.cutouts);
        }
        let variant = self.variants[number].get_or_insert_with(|| Variant::new(ctx.gpu, number));
        if pass == Occlusion::First {
            self.cutouts.update(ctx);
        }
        variant.update(ctx, &self.params, &self.cutouts);
        variant.make_room(ctx.gpu, number, ctx.targets.size, &mut self.generations);
        let (Some((_, geometry, writable)), Some((_, view)), Some((pixels, group)), Some((_, maps))) =
            (&variant.geometry, &variant.views[ctx.view_index], &mut variant.pixels, &variant.maps)
        else {
            return;
        };

        // With 64 bits the second pass goes on from the first, which can only bring nearer surfaces. With 32
        // it starts anew.
        let two_phases = ctx.software == SoftwareRaster::S32;
        let mut forget = false;
        if pass == Occlusion::First || two_phases {
            pixels.epoch += 1;
            if pixels.epoch > EPOCHS[number] {
                pixels.epoch = 1;
                forget = true;
            }
        }
        if forget && let Kept::Buffer(buffer) = &pixels.kept {
            ctx.encoder.clear_buffer(buffer, 0, None);
        }
        let depth = pass == Occlusion::Second && ctx.view.settings.vegetation.is_some()
            && ctx.view.settings.occlusion_culling && (crate::trial::BRICK_DEPTH.on() || crate::trial::BRICK_EARLY.on());
        let compact = crate::trial::GROVE_COMPACT.on() && ctx.view.settings.vegetation.is_some()
            && ctx.view.settings.occlusion_culling && (crate::trial::BRICK_DEPTH.on() || crate::trial::BRICK_EARLY.on());
        let pack = (compact || (depth && crate::trial::BRICK_PACK.on())) && crate::trial::GROVE_FIRST.on()
            && ctx.world.views.len() == 1 && !ctx.view.freeze_culling && !ctx.targets.capture;
        if forget && let Some(pipeline) = &variant.secondary {
            let compute = ctx.encoder.compute("software forget");
            compute.set_bind_group(0, view, &[self.params.offset(pixels.epoch, pass, 0)]);
            compute.set_bind_group(1, geometry, &[]);
            compute.set_bind_group(2, &*group, &[]);
            compute.set_bind_group(3, maps, &[]);
            compute.set_pipeline(pipeline);
            compute.dispatch_workgroups(pixels.size[0].div_ceil(8), pixels.size[1].div_ceil(8), 1);
        }
        if depth || pack {
            let mask = variant.mask.as_ref().unwrap();
            if pack { ctx.encoder.clear_buffer(&mask.counters, 0, None); }
            let compute = ctx.encoder.compute("brick depth");
            compute.set_pipeline(&mask.pipeline);
            compute.set_bind_group(0, view, &[self.params.offset(pixels.epoch, pass, 0)]);
            compute.set_bind_group(1, writable.as_ref().unwrap(), &[]);
            compute.set_bind_group(2, &mask.group, &[]);
            let args = offset_of!(GpuFrameArgs, software) as u64;
            compute.dispatch_workgroups_indirect(&ctx.scene.frame_args, args);
            if pack {
                let header = ctx.scene.raster_list.size() - u64::from(horizon_nanite::gpu::VISIBLE_CAP) * 4 - 16;
                ctx.encoder.copy_buffer_to_buffer(&mask.counters, 0, &ctx.scene.frame_args, args, 12);
                if compact {
                    ctx.encoder.copy_buffer_to_buffer(&mask.counters, 12, &ctx.scene.raster_list, header, 8);
                } else {
                    ctx.encoder.copy_buffer_to_buffer(&mask.counters, 12, &ctx.scene.raster_list, header + 12, 4);
                }
            }
            ctx.part(if depth { "software 2: brick depth" } else { "software 1: compact" });
        }
        let compute = ctx.encoder.compute("software draw");
        compute.set_bind_group(1, geometry, &[]);
        compute.set_bind_group(2, &*group, &[]);
        compute.set_bind_group(3, maps, &[]);
        // On S32 all depth writes, including bricks, must finish before
        // either kind of geometry resolves IDs in the second phase.
        for phase in 0..if two_phases { 2 } else { 1 } {
            compute.set_bind_group(0, view, &[self.params.offset(pixels.epoch, pass, phase)]);
            compute.set_pipeline(&variant.pipeline);
            compute.dispatch_workgroups_indirect(&ctx.scene.frame_args, offset_of!(GpuFrameArgs, software) as u64);
            if compact && pack && let Some(splats) = &variant.splats {
                compute.set_pipeline(splats);
                compute.dispatch_workgroups_indirect(&variant.mask.as_ref().unwrap().counters, 20);
            }
        }
        if depth || pack { ctx.part(if depth { "software 2: draw" } else { "software 1: draw" }); }
    }
}

/// The largest `sw_max_px` there is. Up to here every product of the edge functions fits 32 bits.
pub const MAX_CLUSTER_PX: f32 = 128.0;

/// How a view is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Choice {
    pub hardware: HardwareRaster,
    pub software: SoftwareRaster,
    /// For `GpuView`. 0 if and only if `software` is `Off`: nobody would draw the software bin.
    pub sw_max_px: f32,
}

/// What a card does best.
struct Best {
    /// Beside S64 or S64T, which take the small clusters.
    beside_software: HardwareRaster,
    /// For clusters of all sizes.
    alone: HardwareRaster,
    /// With S64 and S64T.
    sw_max_px: f32,
}

const NVIDIA: u32 = 0x10de;

/// Cards that were measured, by vendor and backend, with the tests `timing::time_by_split_*`: an RTX 3060 with
/// driver 621.14 at 2560 x 1440, in milliseconds, for clusters of 4 to 128 px, of 8 to 32 px and of 16 to 128 px.
///
/// | | Vulkan | | | DX12 | | |
/// |---|---|---|---|---|---|---|
/// | Vertex pulling | 3.87 | 2.28 | 0.61 | 3.93 | 2.35 | 0.88 |
/// | Mesh shaders | 4.54 | 3.13 | 0.61 | 3.45 | 2.13 | 0.63 |
/// | Vertex pulling, S64 up to 24 px | 2.36 | 2.00 | 0.86 | 2.21 | 1.97 | 1.17 |
/// | Mesh shaders, S64 up to 24 px | 2.28 | 2.07 | 0.86 | 2.36 | 1.88 | 0.92 |
/// | Vertex pulling, S64T up to 24 px | 2.33 | 1.91 | 0.84 | 2.14 | 1.89 | 1.35 |
/// | Mesh shaders, S32 up to 24 px | 3.96 | 3.31 | 0.93 | 3.81 | 3.09 | 0.92 |
///
/// A frame of large clusters pays about 0.3 ms, mostly for the merge, and the others win 0.25 to 2.3 ms. Below 20 px
/// the split leaves much of the gain, and above 32 px large clusters begin to pay. S32 is never the fastest.
const MEASURED: &[(u32, horizon_gpu::Backend, Best)] = &[
    (
        NVIDIA,
        horizon_gpu::Backend::Vulkan,
        Best { beside_software: HardwareRaster::MeshShaders, alone: HardwareRaster::VertexPulling, sw_max_px: 24.0 },
    ),
    (
        NVIDIA,
        horizon_gpu::Backend::Dx12,
        Best { beside_software: HardwareRaster::MeshShaders, alone: HardwareRaster::MeshShaders, sw_max_px: 24.0 },
    ),
];

/// For every other card, until it has a row of its own. Mesh shaders lost only with small clusters, and beside a
/// software raster they get few. Without one, vertex pulling asks least of a driver. A split at 16 px takes the
/// clusters with which S64 and S64T won most, 1.5 to 2.6 times as fast as the hardware up to 12 px, and leaves
/// those to the hardware that a card with a faster raster or slower atomics would lose with.
const UNTESTED: Best =
    Best { beside_software: HardwareRaster::MeshShaders, alone: HardwareRaster::VertexPulling, sw_max_px: 16.0 };

/// What the choice depends on, read once.
struct Card {
    caps: Caps3D,
    /// Atomics on textures are a feature of their own beside the 64 bits.
    texture_atomics: bool,
    vendor: u32,
    backend: horizon_gpu::Backend,
    /// How many pixels fit a buffer.
    most_pixels: u64,
    /// Longest side of a texture.
    longest: u32,
}

impl Card {
    fn new(gpu: &Gpu) -> Self {
        let (info, limits) = (gpu.device.adapter_info(), gpu.device.limits());
        Self {
            caps: gpu.caps,
            texture_atomics: gpu.device.features().contains(horizon_gpu::Features::TEXTURE_ATOMIC),
            vendor: info.vendor,
            backend: info.backend,
            most_pixels: limits.max_storage_buffer_binding_size.min(limits.max_buffer_size) / PIXEL_BYTES,
            longest: limits.max_texture_dimension_2d,
        }
    }

    fn can(&self, software: SoftwareRaster, size: [u32; 2]) -> bool {
        let fits = u64::from(size[0]) * u64::from(size[1]) <= self.most_pixels;
        match software {
            SoftwareRaster::S64 => self.caps.int64_buffer && fits,
            SoftwareRaster::S64Texture => {
                self.caps.int64_texture && self.texture_atomics && size[0].max(size[1]) <= self.longest
            }
            SoftwareRaster::S32 => fits,
            SoftwareRaster::Off => true,
        }
    }

    /// What the settings ask for, as far as the card can do it, and for the rest what it does best.
    fn choose(&self, settings: &Settings3D, size: [u32; 2]) -> Choice {
        let measured = MEASURED.iter().find(|(vendor, backend, _)| (*vendor, *backend) == (self.vendor, self.backend));
        let best = measured.map_or(&UNTESTED, |(.., best)| best);
        let able = |software: &SoftwareRaster| self.can(*software, size);
        let software = settings.software_raster.filter(able).unwrap_or_else(|| {
            let fastest = [SoftwareRaster::S64, SoftwareRaster::S64Texture].into_iter().find(able);
            fastest.unwrap_or(SoftwareRaster::Off)
        });
        let split = settings.sw_max_px.unwrap_or(match software {
            SoftwareRaster::S64 | SoftwareRaster::S64Texture => best.sw_max_px,
            // Slower than the hardware, so its split has to be asked for too.
            SoftwareRaster::S32 | SoftwareRaster::Off => 0.0,
        });
        // A size that is no number draws nothing in software.
        let (software, sw_max_px) = match software {
            SoftwareRaster::Off => (software, 0.0),
            _ if split > 0.0 => (software, split.min(MAX_CLUSTER_PX)),
            _ => (SoftwareRaster::Off, 0.0),
        };
        let fast = matches!(software, SoftwareRaster::S64 | SoftwareRaster::S64Texture);
        let hardware = settings.hardware_raster.unwrap_or(if fast { best.beside_software } else { best.alone });
        let hardware = if self.caps.mesh_shaders { hardware } else { HardwareRaster::VertexPulling };
        Choice { hardware, software, sw_max_px }
    }
}
