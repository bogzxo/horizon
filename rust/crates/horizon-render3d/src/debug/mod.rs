//! What an editor draws over the finished picture (plan section 13.4): the edges of the triangles, and a line round
//! what is marked. Both read the visibility buffer. Their pipelines are made when they are first wanted.

use wgpu::ShaderStages;

use horizon_nanite::gpu::GpuView;

use crate::at_once::join;
use crate::frame::FrameContext;
use crate::pass::{self, PassDesc, PassKind};
use crate::resources::{Gpu, LAYER_FORMAT, Target};
use crate::shaders::{COMMON, DEBUG, GEOMETRY, TYPES, WIND};
use crate::DebugView;

/// In `GpuInstance::user`, for what [`View3D::outline`](crate::View3D::outline) draws its line round.
pub const MARKED: u32 = 1;

const F: ShaderStages = ShaderStages::FRAGMENT;

const GROUPS: &[&[wgpu::BindGroupLayoutEntry]] = &[
    &[pass::uniform::<GpuView>(0, F), pass::texture_uint(1, F)],
    &[pass::storage(0, F), pass::storage(1, F), pass::storage(2, F), pass::storage(3, F), pass::storage(4, F)],
];

const fn over(fragment: &'static [&'static str]) -> PassDesc {
    PassDesc {
        entry: "vs_over",
        also: fragment,
        kind: PassKind::Draw,
        max_storage: 5,
        shader: &[COMMON, TYPES, GEOMETRY, WIND, DEBUG],
        groups: GROUPS,
    }
}

const OUTLINE: usize = 0;
const WIRE: usize = 1;
pub const PASSES: &[PassDesc] = &[over(&["fs_outline"]), over(&["fs_wire"])];

struct Over {
    layouts: Vec<wgpu::BindGroupLayout>,
    pipeline: wgpu::RenderPipeline,
}

impl Over {
    fn new(gpu: &Gpu, pass: &PassDesc, blend: Option<wgpu::BlendState>) -> Self {
        let layouts = pass.bind_group_layouts(&gpu.device);
        let module = gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(pass.also[0]),
            source: wgpu::ShaderSource::Wgsl(pass.source().into()),
        });
        let pipeline = gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(pass.also[0]),
            layout: Some(&pass.pipeline_layout(&gpu.device, &layouts)),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some(pass.entry),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(pass.also[0]),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: LAYER_FORMAT,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        Self { layouts, pipeline }
    }

    fn draw(&self, ctx: &mut FrameContext<'_>, onto: &wgpu::TextureView, color: [f32; 3]) {
        let (label, scene) = (Some("over the picture"), &*ctx.scene);
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        let buffers =
            [&scene.instances, &scene.headers, &scene.page_table, &scene.geometry_heap, &scene.visible_clusters];
        let own = ctx.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label,
            layout: &self.layouts[0],
            entries: &[
                entry(0, ctx.targets.uniform.as_entire_binding()),
                entry(1, wgpu::BindingResource::TextureView(&ctx.targets.visibility.view)),
            ],
        });
        let geometry = ctx.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label,
            layout: &self.layouts[1],
            entries: &std::array::from_fn::<_, 5, _>(|at| entry(at as u32, buffers[at].as_entire_binding())),
        });
        let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: onto,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        let [r, g, b] = color.map(f64::from);
        pass.set_blend_constant(wgpu::Color { r, g, b, a: 1.0 });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &own, &[]);
        pass.set_bind_group(1, &geometry, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// How the line is put over the picture. The shader says how much of it is on a pixel, and the constant what colour
/// it has.
const OVER: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Constant,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
};

#[derive(Default)]
pub struct Debug {
    outline: Option<Over>,
    wire: Option<Over>,
}

impl Debug {
    pub fn new(_gpu: &Gpu) -> Self {
        Self::default()
    }

    /// The pipelines, ahead of the first frame.
    pub fn make(&mut self, gpu: &Gpu) {
        let Self { outline, wire } = self;
        let wire = || _ = wire.get_or_insert_with(|| Over::new(gpu, &PASSES[WIRE], None));
        join(wire, || _ = outline.get_or_insert_with(|| Over::new(gpu, &PASSES[OUTLINE], Some(OVER))));
    }

    /// Whether [`record`](Self::record) draws this view, so that nothing else has to.
    pub fn draws(view: DebugView) -> bool {
        view == DebugView::Triangles
    }

    /// Does nothing for a picture as the game has it.
    pub fn record(&mut self, ctx: &mut FrameContext<'_>) {
        if Self::draws(ctx.view.debug) {
            let layer = ctx.targets.layer.view.clone();
            self.wire.get_or_insert_with(|| Over::new(ctx.gpu, &PASSES[WIRE], None)).draw(ctx, &layer, [0.0; 3]);
        }
    }

    /// The finished picture, with the line round what is marked over whatever the view shows. The picture without it
    /// stays as it is.
    pub fn outline(&mut self, ctx: &mut FrameContext<'_>) -> wgpu::TextureView {
        let layer = &ctx.targets.layer;
        let Some(color) = ctx.view.outline else { return layer.view.clone() };
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST;
        let make = || Target::new(ctx.gpu, "3D layer with a line", ctx.targets.size, 1, LAYER_FORMAT, usage);
        let lined = ctx.targets.lined.get_or_insert_with(make);
        let whole = layer.texture.size();
        ctx.encoder.copy_texture_to_texture(layer.texture.as_image_copy(), lined.texture.as_image_copy(), whole);
        let lined = lined.view.clone();
        self.outline.get_or_insert_with(|| Over::new(ctx.gpu, &PASSES[OUTLINE], Some(OVER))).draw(ctx, &lined, color);
        lined
    }
}
