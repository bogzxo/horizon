//! Brings the pixels of the compute rasteriser into the visibility buffer, with the depth test on (plan
//! section 5.5).

use horizon_graphics::own_shader;
use horizon_nanite::gpu::{GpuRasterParams, GpuView};
use horizon_gpu::{BindGroupLayoutEntry, ShaderStages, StorageTextureAccess, TextureFormat};

use super::hardware::depth_state;
use super::software::{Software, number};
use crate::frame::{FrameContext, Occlusion};
use crate::pass::*;
use crate::SoftwareRaster;
use crate::resources::{Gpu, VISIBILITY_FORMAT};
use crate::shaders::{COMMON, MERGE};

const V: ShaderStages = ShaderStages::VERTEX;
const F: ShaderStages = ShaderStages::FRAGMENT;

const fn bindings(pixels: BindGroupLayoutEntry) -> [BindGroupLayoutEntry; 4] {
    [uniform::<GpuView>(0, F), uniform_offset::<GpuRasterParams>(1, V.union(F)), storage(2, V), pixels]
}

const fn variant(shader: &'static [&'static str], groups: &'static [&'static [BindGroupLayoutEntry]]) -> PassDesc {
    PassDesc { entry: "vs_fullscreen", also: &["fs_merge"], kind: PassKind::Draw, max_storage: 8, shader, groups }
}

/// The words `software64.wgsl` writes, low half first. Reading them takes no 64-bit arithmetic.
const PIXEL64: &str = "
@group(0) @binding(3) var<storage, read> sw_pixels: array<vec2<u32>>;
fn pixel_at(at: vec2<u32>) -> Pixel {
    let word = sw_pixels[at.y * u32(view.viewport.x) + at.x];
    return Pixel(((word.y & 0x1ffffffu) << 5u) | (word.x >> 27u), word.x & 0x7ffffffu, word.y >> 25u);
}";
const PIXEL64_TEXTURE: &str = "
@group(0) @binding(3) var sw_image: texture_storage_2d<r64uint, read>;
fn pixel_at(at: vec2<u32>) -> Pixel {
    let both = textureLoad(sw_image, at).x;
    let word = vec2<u32>(u32(both & 0xfffffffflu), u32(both >> 32u));
    return Pixel(((word.y & 0x1ffffffu) << 5u) | (word.x >> 27u), word.x & 0x7ffffffu, word.y >> 25u);
}";
/// A depth and a triangle that `software32.wgsl` writes. The triangle is the later of the two.
const PIXEL32: &str = "
@group(0) @binding(3) var<storage, read> sw_pixels: array<vec2<u32>>;
fn pixel_at(at: vec2<u32>) -> Pixel {
    let word = sw_pixels[at.y * u32(view.viewport.x) + at.x];
    return Pixel(word.x & 0x3fffffffu, word.y & 0x7ffffffu, word.y >> 27u);
}";

/// For S64, S64T and S32, in this order.
pub const PASSES: &[PassDesc] = &[
    variant(&[COMMON, MERGE, PIXEL64], &[&bindings(storage(3, F))]),
    variant(
        &[COMMON, MERGE, PIXEL64_TEXTURE],
        &[&bindings(storage_texture(3, F, StorageTextureAccess::ReadOnly, TextureFormat::R64Uint))],
    ),
    variant(&[COMMON, MERGE, PIXEL32], &[&bindings(storage(3, F))]),
];

struct Variant {
    layout: horizon_gpu::BindGroupLayout,
    pipeline: horizon_gpu::RenderPipeline,
    /// By view, with the generations of the view, the scene and the pixels.
    views: Vec<Option<([u64; 3], horizon_gpu::BindGroup)>>,
}

impl Variant {
    fn new(gpu: &Gpu, desc: &PassDesc) -> Self {
        let mut layouts = desc.bind_group_layouts(&gpu.device);
        let layout = desc.pipeline_layout(&gpu.device, &layouts);
        let source = horizon_gpu::ShaderSource::Wgsl(desc.source().into());
        let module = own_shader(&gpu.device, horizon_gpu::ShaderModuleDescriptor { label: Some("software merge"), source });
        let pipeline = gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
            label: Some("software merge"),
            layout: Some(&layout),
            vertex: horizon_gpu::VertexState {
                module: &module,
                entry_point: Some("vs_fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(depth_state()),
            multisample: Default::default(),
            fragment: Some(horizon_gpu::FragmentState {
                module: &module,
                entry_point: Some("fs_merge"),
                compilation_options: Default::default(),
                targets: &[Some(VISIBILITY_FORMAT.into())],
            }),
            multiview_mask: None,
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        Self { layout: layouts.remove(0), pipeline, views: vec![] }
    }
}

pub struct Merge {
    /// Made when a view first asks for them.
    variants: [Option<Variant>; 3],
}

impl Merge {
    pub fn new(_gpu: &Gpu) -> Self {
        Self { variants: [None, None, None] }
    }

    /// The pipeline, ahead of the first frame.
    pub fn make(&mut self, gpu: &Gpu, software: SoftwareRaster) {
        if let Some(number) = number(software) {
            self.variants[number].get_or_insert_with(|| Variant::new(gpu, &PASSES[number]));
        }
    }

    /// Takes what [`Software::record`] has drawn in the same pass. Of two equally near surfaces the one that
    /// is there already stays.
    pub fn record(&mut self, ctx: &mut FrameContext<'_>, pass: Occlusion, software: &Software) {
        let (Some(number), Some(pixels)) = (number(ctx.software), software.pixels(ctx.software)) else { return };
        let variant = self.variants[number].get_or_insert_with(|| Variant::new(ctx.gpu, &PASSES[number]));
        variant.views.resize_with(ctx.world.views.len().max(ctx.view_index + 1), || None);
        let made_for = [ctx.targets.generation(), ctx.scene.generation(), pixels.generation];
        let view = &mut variant.views[ctx.view_index];
        if view.as_ref().is_none_or(|(old, _)| *old != made_for) {
            *view = None;
        }
        let (_, group) = view.get_or_insert_with(|| {
            let resources = [
                ctx.targets.uniform.as_entire_binding(),
                software.params.binding(),
                ctx.scene.counters.as_entire_binding(),
                pixels.binding(),
            ];
            let mut binding = 0;
            let entries = resources.map(|resource| {
                binding += 1;
                horizon_gpu::BindGroupEntry { binding: binding - 1, resource }
            });
            let group = ctx.gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
                label: Some("software merge"),
                layout: &variant.layout,
                entries: &entries,
            });
            (made_for, group)
        });

        let keep = horizon_gpu::StoreOp::Store;
        let mut render = ctx.encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
            label: Some("software merge"),
            color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                view: &ctx.targets.visibility.view,
                depth_slice: None,
                resolve_target: None,
                ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Load, store: keep },
            })],
            depth_stencil_attachment: Some(horizon_gpu::RenderPassDepthStencilAttachment {
                view: &ctx.targets.depth.view,
                depth_ops: Some(horizon_gpu::Operations { load: horizon_gpu::LoadOp::Load, store: keep }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        render.set_pipeline(&variant.pipeline);
        render.set_bind_group(0, &*group, &[software.params.offset(pixels.epoch, pass, 0)]);
        render.draw(0..3, 0..1);
    }
}
