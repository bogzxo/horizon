//! Sky and atmosphere (plan section 7.5).

pub mod atmosphere;
pub(crate) mod bolt;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use horizon_nanite::gpu::{GpuEnvironment, GpuView, SKY_NONE};
use wgpu::{BindGroupLayoutEntry, BindingResource, ShaderStages, TextureFormat, TextureViewDimension};

pub use self::atmosphere::{GpuSkyLight, SkyMaps};
use crate::capture::view_slots;
use crate::frame::FrameContext;
use crate::pass::*;
use crate::resources::{DEPTH_FORMAT, Gpu, HDR_FORMAT, ViewResources, uniform_buffer};
use crate::shaders::{BOLT, CLOUDS, COMMON, SKY, TYPES};

/// The functions that read [`SkyMaps`], for any pass that binds them.
pub const SKY_LIGHT: &str = include_str!("light.wgsl");

const F: ShaderStages = ShaderStages::FRAGMENT;
const VF: ShaderStages = ShaderStages::VERTEX_FRAGMENT;

/// `texture_2d<f32>` that is read with a filter.
pub(crate) const fn texture_smooth(binding: u32, stages: ShaderStages, dimension: TextureViewDimension) -> BindGroupLayoutEntry {
    texture(binding, stages, wgpu::TextureSampleType::Float { filterable: true }, dimension)
}
pub(crate) const fn filtering(binding: u32, stages: ShaderStages) -> BindGroupLayoutEntry {
    let ty = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
    BindGroupLayoutEntry { binding, visibility: stages, ty, count: None }
}

/// `cs_*` make the tables, when [`Light::masks`](crate::light::Light::masks) asks for it. `vs_sky` draws the sky.
pub const PASSES: &[PassDesc] = &[
    atmosphere::TABLES[0],
    atmosphere::TABLES[1],
    atmosphere::TABLES[2],
    atmosphere::TABLES[3],
    atmosphere::TABLES[4],
    atmosphere::TABLES[5],
    atmosphere::TABLES[6],
    DRAW,
];

const DRAW: PassDesc = PassDesc {
    entry: "vs_sky",
    also: &["fs_sky"],
    kind: PassKind::Draw,
    max_storage: 4,
    shader: &[COMMON, TYPES, SKY_LIGHT, CLOUDS, BOLT, SKY],
    groups: &[
        &[uniform::<GpuView>(0, VF), uniform::<GpuEnvironment>(1, F), texture_depth(2, F), uniform::<bolt::GpuBolt>(3, F)],
        &[
            uniform::<GpuSkyLight>(0, VF),
            texture_smooth(1, F, TextureViewDimension::D2),
            texture_smooth(2, F, TextureViewDimension::D3),
            filtering(3, F),
        ],
    ],
};

/// A triangle over the whole view that blends into the HDR image and only reads the depth.
pub(crate) fn over_hdr(
    gpu: &Gpu,
    pass: &PassDesc,
    module: &wgpu::ShaderModule,
    layouts: &[wgpu::BindGroupLayout],
    depth_compare: wgpu::CompareFunction,
    keep: wgpu::BlendFactor,
    constants: &[(&str, f64)],
) -> wgpu::RenderPipeline {
    let add = |dst_factor| wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor,
        operation: wgpu::BlendOperation::Add,
    };
    gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(pass.entry),
        layout: Some(&pass.pipeline_layout(&gpu.device, layouts)),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some(pass.entry),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(depth_compare),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(pass.also[0]),
            compilation_options: wgpu::PipelineCompilationOptions { constants, ..Default::default() },
            targets: &[Some(wgpu::ColorTargetState {
                format: HDR_FORMAT,
                blend: Some(wgpu::BlendState { color: add(keep), alpha: add(wgpu::BlendFactor::One) }),
                write_mask: wgpu::ColorWrites::COLOR,
            })],
        }),
        multiview_mask: None,
        cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
    })
}

/// The pass that goes with [`over_hdr`].
pub(crate) fn begin_over_hdr<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    targets: &ViewResources,
    label: &str,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &targets.hdr.view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
        })],
        // Without operations the depth is read only, so the shader may load it as well.
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &targets.depth.view,
            depth_ops: None,
            stencil_ops: None,
        }),
        ..Default::default()
    })
}

pub(crate) fn bind(
    gpu: &Gpu,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    entries: &[(u32, BindingResource<'_>)],
) -> wgpu::BindGroup {
    let entries: Vec<_> =
        entries.iter().map(|(binding, r)| wgpu::BindGroupEntry { binding: *binding, resource: r.clone() }).collect();
    gpu.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(label), layout, entries: &entries })
}

pub(crate) const TABLE_FORMAT: TextureFormat = TextureFormat::Rgba16Float;

/// Draws the sky from the tables in `SceneResources::sky`.
pub struct Sky {
    layouts: Vec<wgpu::BindGroupLayout>,
    pipeline: wgpu::RenderPipeline,
    /// With the generations of the scene and of the view, by view.
    views: Vec<Option<([u64; 2], wgpu::BindGroup)>>,
    /// By view, and whether there is a bolt in it. A new buffer is full of zeros, which is none.
    bolts: Vec<(wgpu::Buffer, bool)>,
    maps: Option<(u64, wgpu::BindGroup)>,
}

impl Sky {
    pub fn new(gpu: &Gpu) -> Self {
        let layouts = DRAW.bind_group_layouts(&gpu.device);
        let (nearer, lost) = (wgpu::CompareFunction::GreaterEqual, wgpu::BlendFactor::OneMinusSrcAlpha);
        let module = gpu.device.create_shader_module(DRAW.module());
        Self { pipeline: over_hdr(gpu, &DRAW, &module, &layouts, nearer, lost, &[]), layouts, views: vec![], bolts: vec![], maps: None }
    }

    pub fn record(&mut self, ctx: &mut FrameContext<'_>) {
        if ctx.environment().flags & 3 == SKY_NONE {
            return;
        }
        let maps = &ctx.scene.sky;
        if self.maps.as_ref().is_none_or(|(made_for, _)| *made_for != maps.generation()) {
            use BindingResource::{Sampler, TextureView};
            let entries = [
                (0, maps.light.as_entire_binding()),
                (1, TextureView(&maps.sky_view)),
                (2, TextureView(&maps.air)),
                (3, Sampler(&maps.sampler)),
            ];
            self.maps = Some((maps.generation(), bind(ctx.gpu, "sky maps", &self.layouts[1], &entries)));
        }
        let slots = view_slots(ctx);
        self.views.resize_with(slots, || None);
        if self.bolts.len() < slots {
            self.bolts.resize_with(slots, || (uniform_buffer(ctx.gpu, "lightning", size_of::<bolt::GpuBolt>() as u64), false));
        }
        // What a probe sees stays for many frames, and a bolt is gone in the next.
        let seen = ctx.world.bolt.as_ref().filter(|_| !ctx.targets.capture);
        let (bolt, is_there) = &mut self.bolts[ctx.view_index];
        if seen.is_some() || *is_there {
            *is_there = seen.is_some();
            let mut now = vec![0u32; size_of::<bolt::GpuBolt>() / 4];
            if let Some(seen) = seen {
                let now = bytemuck::from_bytes_mut(bytemuck::cast_slice_mut(&mut now));
                seen.on_screen(&ctx.view.camera, ctx.targets.size, now);
            }
            ctx.write(bolt, bytemuck::cast_slice(&now));
        }
        let made_for = [ctx.scene.generation(), ctx.targets.generation()];
        let view = &mut self.views[ctx.view_index];
        if view.as_ref().is_none_or(|(old, _)| *old != made_for) {
            let entries = [
                (0, ctx.targets.uniform.as_entire_binding()),
                (1, ctx.scene.environment.as_entire_binding()),
                (2, BindingResource::TextureView(&ctx.targets.depth.view)),
                (3, bolt.as_entire_binding()),
            ];
            *view = Some((made_for, bind(ctx.gpu, "sky view", &self.layouts[0], &entries)));
        }
        let (Some((_, view)), Some((_, maps))) = (view, &self.maps) else { return };
        let pass = ctx.encoder.over_hdr(ctx.targets, "sky");
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &*view, &[]);
        pass.set_bind_group(1, maps, &[]);
        pass.draw(0..3, 0..1);
    }
}
