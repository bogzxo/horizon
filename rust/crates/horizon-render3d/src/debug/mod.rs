//! What an editor draws over the finished picture (plan section 13.4): the edges of the triangles, and a line round
//! what is marked. Both read the visibility buffer. And for [`SHOW_TURNS`](crate::trial::SHOW_TURNS) a map of what goes on with older
//! answers. The pipelines are made when they are first wanted.

use wgpu::{BindingResource, ShaderStages};

use horizon_nanite::gpu::GpuView;

use crate::at_once::join;
use crate::frame::FrameContext;
use crate::pass::{self, PassDesc, PassKind};
use crate::resources::{Gpu, LAYER_FORMAT, Target};
use crate::shaders::{COMMON, DEBUG, GEOMETRY, GUSTS, TYPES, WIND};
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
        shader: &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, DEBUG],
        groups: GROUPS,
    }
}

const OUTLINE: usize = 0;
const WIRE: usize = 1;
const WAITS: usize = 2;
pub const PASSES: &[PassDesc] = &[
    over(&["fs_outline"]),
    over(&["fs_wire"]),
    PassDesc {
        entry: "vs_waits",
        also: &["fs_waits"],
        kind: PassKind::Draw,
        max_storage: 1,
        shader: &[COMMON, include_str!("waits.wgsl")],
        groups: &[&[pass::uniform::<GpuView>(0, F), pass::texture_load(1, F), pass::storage(2, F), pass::texture_uint(3, F)]],
    },
];

/// What the passes in which tiles or pixels take turns leave for the map. Nothing while none is wanted.
#[derive(Default)]
pub struct Waits {
    /// The buffer of light/tile_work.wgsl.
    pub tiles: Option<wgpu::Buffer>,
    /// `surface_now` of probe/turns.wgsl.
    pub followed: Option<wgpu::TextureView>,
}

const LABEL: Option<&str> = Some("over the picture");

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

    /// The first two passes.
    fn draw(&self, ctx: &mut FrameContext<'_>, onto: &wgpu::TextureView, color: [f32; 3]) {
        let (label, scene) = (LABEL, &*ctx.scene);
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
        self.run(ctx, onto, color, &[own, geometry]);
    }

    fn run(&self, ctx: &mut FrameContext<'_>, onto: &wgpu::TextureView, color: [f32; 3], groups: &[wgpu::BindGroup]) {
        let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: LABEL,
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
        for (at, group) in groups.iter().enumerate() {
            pass.set_bind_group(at as u32, group, &[]);
        }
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
    waits: Option<Over>,
}

impl Debug {
    pub fn new(_gpu: &Gpu) -> Self {
        Self::default()
    }

    /// The pipelines, ahead of the first frame.
    pub fn make(&mut self, gpu: &Gpu) {
        let Self { outline, wire, .. } = self;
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
        if crate::trial::SHOW_TURNS.on() {
            self.show_waits(ctx);
        }
    }

    /// Draws the map over the picture. Nothing if what it is wanted of doesn't take turns.
    fn show_waits(&mut self, ctx: &mut FrameContext<'_>) {
        let of_reflections = crate::trial::SHOW_TURNS.get() == 3.0;
        let is_there = if of_reflections {
            crate::trial::REFLECT_TURNS.on() && ctx.targets.waits.followed.is_some()
        } else {
            crate::trial::SORT_TILES.on() && ctx.targets.waits.tiles.is_some()
        };
        if !is_there {
            return;
        }
        let gpu = ctx.gpu;
        let over = self.waits.get_or_insert_with(|| Over::new(gpu, &PASSES[WAITS], None));
        let targets = &*ctx.targets;
        // A pass can't read what it draws onto.
        let before = Target::new(gpu, "3D layer without a map", targets.size, 1, LAYER_FORMAT, wgpu::TextureUsages::COPY_DST);
        ctx.encoder.copy_texture_to_texture(targets.layer.texture.as_image_copy(), before.texture.as_image_copy(), before.texture.size());
        // Of the two the shader reads only what its map is of, so anything does for the other.
        let tiles = targets.waits.tiles.as_ref().unwrap_or(&ctx.scene.instances);
        let followed = targets.waits.followed.as_ref().unwrap_or(&targets.visibility.view);
        let resources = [
            targets.uniform.as_entire_binding(),
            BindingResource::TextureView(&before.view),
            tiles.as_entire_binding(),
            BindingResource::TextureView(followed),
        ];
        let entries: Vec<_> = resources.into_iter().enumerate().map(|(at, resource)| wgpu::BindGroupEntry { binding: at as u32, resource }).collect();
        let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor { label: LABEL, layout: &over.layouts[0], entries: &entries });
        let layer = targets.layer.view.clone();
        over.run(ctx, &layer, [0.0; 3], &[group]);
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
