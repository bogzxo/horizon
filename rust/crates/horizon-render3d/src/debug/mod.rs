//! The views of [`DebugView`] but `Clusters`, and what an editor draws over the finished image (plan section 13.4): a line round what
//! is marked and the edges of a frozen view. And for [`SHOW_TURNS`](crate::trial::SHOW_TURNS) a map of what goes on with older
//! answers. The pipelines are made when they are first wanted.
//!
//! Wireframe and LOD read the visibility buffer. Normals, roughness and metallic are taken from the G-buffer before light and glass use
//! it for something else, and `Lighting` makes every surface grey there. Overdraw draws all visible clusters once more and counts, and
//! `Culling` draws those that were left out, see [`left_out`](crate::cull::left_out).

use std::collections::BTreeMap;

use glam::{Mat4, Vec3};
use horizon_gpu::{BindingResource, ShaderStages};

use horizon_nanite::gpu::GpuView;

use crate::at_once::join;
use crate::cull::left_out::{self, LeftOut};
use crate::frame::FrameContext;
use crate::pass::{self, PassDesc, PassKind};
use crate::raster::hardware::depth_state;
use crate::resources::{DEPTH_FORMAT, GB_COLOR_FORMAT, Gpu, LAYER_FORMAT, Target, args_buffer, uniform_buffer};
use crate::shaders::{COMMON, DEBUG, GEOMETRY, GUSTS, TYPES, WIND};
use crate::DebugView;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

/// In `GpuInstance::user`, for what [`View3D::outline`](crate::View3D::outline) draws its line round.
pub const MARKED: u32 = 1;

const F: ShaderStages = ShaderStages::FRAGMENT;
const V: ShaderStages = ShaderStages::VERTEX;
const C: ShaderStages = ShaderStages::COMPUTE;

const GROUPS: &[&[horizon_gpu::BindGroupLayoutEntry]] = &[
    &[pass::uniform::<GpuView>(0, F), pass::texture_uint(1, F), pass::texture_depth(2, F)],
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

/// A pass of views.wgsl.
const fn view_of(fragment: &'static [&'static str], groups: &'static [&'static [horizon_gpu::BindGroupLayoutEntry]]) -> PassDesc {
    PassDesc {
        entry: "vs_view",
        also: fragment,
        kind: PassKind::Draw,
        max_storage: 0,
        shader: &[COMMON, include_str!("views.wgsl")],
        groups,
    }
}

/// What the vertices of a cluster are decoded from, in the order of [`geometry_of`].
const GEOMETRY_OF: &[horizon_gpu::BindGroupLayoutEntry] =
    &[pass::storage(0, V), pass::storage(1, V), pass::storage(2, V), pass::storage(3, V), pass::storage(4, V)];
const LISTED: &[&str] = &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, include_str!("listed.wgsl")];

const OUTLINE: usize = 0;
const WIRE: usize = 1;
const WAITS: usize = 2;
const LOD: usize = 3;
const NORMALS: usize = 4;
const ROUGHNESS_METALLIC: usize = 5;
const NEUTRAL: usize = 6;
const KEPT: usize = 7;
const OVERDRAW: usize = 8;
const LEFT_OUT: usize = 9;
const FRUSTUM: usize = 10;
const DRAWN: usize = 11;
const LEFT_OUT_COLOR: usize = 12;
const DRAWN_ARGS: usize = 13;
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
    over(&["fs_lod"]),
    view_of(&["fs_normals"], &[&[pass::texture_depth(1, F), pass::texture_uint(2, F)]]),
    view_of(&["fs_roughness_metallic"], &[&[pass::texture_depth(1, F), pass::texture_load(3, F), pass::texture_load(4, F)]]),
    view_of(&["fs_neutral"], &[&[pass::texture_depth(1, F)]]),
    view_of(&["fs_kept"], &[&[pass::texture_load(5, F)]]),
    view_of(&["fs_overdraw"], &[&[pass::texture_load(5, F)]]),
    view_of(&["fs_left_out"], &[&[pass::texture_depth(1, F), pass::texture_load(5, F), pass::texture_depth(6, F)]]),
    view_of(&["fs_frustum"], &[&[pass::uniform::<GpuView>(0, F), pass::texture_depth(1, F), pass::uniform::<Corners>(7, F)]]),
    PassDesc {
        entry: "vs_drawn",
        also: &["fs_drawn"],
        kind: PassKind::IndirectDraw,
        max_storage: 5,
        shader: LISTED,
        groups: &[&[pass::uniform::<GpuView>(0, V)], GEOMETRY_OF],
    },
    PassDesc {
        entry: "vs_left_out",
        also: &["fs_left_out_color"],
        kind: PassKind::IndirectDraw,
        max_storage: 6,
        shader: LISTED,
        groups: &[&[pass::uniform::<GpuView>(0, V), pass::storage(1, V)], GEOMETRY_OF],
    },
    PassDesc {
        entry: "cs_drawn",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 2,
        shader: &[COMMON, include_str!("drawn.wgsl")],
        groups: &[&[pass::storage(0, C), pass::storage_mut(1, C)]],
    },
];

/// Of a frozen view, relative to the camera that looks at it: four of its near plane and then four [`AHEAD`] metres before it.
type Corners = [[f32; 4]; 8];
const AHEAD: f32 = 100.0;

fn corners(frozen: &GpuView, camera: Vec3) -> Corners {
    let back = Mat4::from_cols_array_2d(&frozen.view_proj).inverse();
    let moved = Vec3::from(frozen.camera_pos) - camera;
    // Depth 1 is the near plane, and any other one lies further along the same line, with perspective and without.
    let along = |x: f32, y: f32| {
        let near = back.project_point3(Vec3::new(x, y, 1.0));
        (near, back.project_point3(Vec3::new(x, y, 0.5)) - near)
    };
    let ahead = along(0.0, 0.0).1.normalize();
    let mut out = [[0.0; 4]; 8];
    for (at, [x, y]) in [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]].into_iter().enumerate() {
        let (near, way) = along(x, y);
        out[at] = (near + moved).extend(1.0).into();
        out[at + 4] = (near + way * (AHEAD / way.dot(ahead)) + moved).extend(1.0).into();
    }
    out
}

/// What the passes in which tiles or pixels take turns leave for the map. Nothing while none is wanted.
#[derive(Default)]
pub struct Waits {
    /// The buffer of light/tile_work.wgsl.
    pub tiles: Option<horizon_gpu::Buffer>,
    /// `surface_now` of probe/turns.wgsl.
    pub followed: Option<horizon_gpu::TextureView>,
}

const LABEL: Option<&str> = Some("over the image");
/// Of the textures that listed.wgsl draws into.
const LISTED_FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Rgba8Unorm;

struct Over {
    layouts: Vec<horizon_gpu::BindGroupLayout>,
    pipeline: horizon_gpu::RenderPipeline,
}

impl Over {
    fn new(gpu: &Gpu, pass: &PassDesc, blend: Option<horizon_gpu::BlendState>) -> Self {
        Self::with(gpu, pass, LAYER_FORMAT, blend, None)
    }

    fn with(gpu: &Gpu, pass: &PassDesc, format: horizon_gpu::TextureFormat, blend: Option<horizon_gpu::BlendState>, depth_stencil: Option<horizon_gpu::DepthStencilState>) -> Self {
        let layouts = pass.bind_group_layouts(&gpu.device);
        let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some(pass.also[0]),
            source: horizon_gpu::ShaderSource::Wgsl(pass.source().into()),
        });
        let pipeline = gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
            label: Some(pass.also[0]),
            layout: Some(&pass.pipeline_layout(&gpu.device, &layouts)),
            vertex: horizon_gpu::VertexState {
                module: &module,
                entry_point: Some(pass.entry),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil,
            multisample: Default::default(),
            fragment: Some(horizon_gpu::FragmentState {
                module: &module,
                entry_point: Some(pass.also[0]),
                compilation_options: Default::default(),
                targets: &[Some(horizon_gpu::ColorTargetState {
                    format,
                    blend,
                    write_mask: horizon_gpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        Self { layouts, pipeline }
    }

    /// A group with these bindings.
    fn bind(&self, gpu: &Gpu, group: usize, entries: &[(u32, BindingResource<'_>)]) -> horizon_gpu::BindGroup {
        let entries: Vec<_> = entries.iter().map(|(binding, r)| horizon_gpu::BindGroupEntry { binding: *binding, resource: r.clone() }).collect();
        gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor { label: LABEL, layout: &self.layouts[group], entries: &entries })
    }

    /// For the passes of debug.wgsl.
    fn draw(&self, ctx: &mut FrameContext<'_>, onto: &horizon_gpu::TextureView, color: [f32; 3]) {
        let (label, scene) = (LABEL, &*ctx.scene);
        let entry = |binding, resource| horizon_gpu::BindGroupEntry { binding, resource };
        let buffers =
            [&scene.instances, &scene.headers, &scene.page_table, &scene.geometry_heap, &scene.visible_clusters];
        let own = ctx.gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label,
            layout: &self.layouts[0],
            entries: &[
                entry(0, ctx.targets.uniform.as_entire_binding()),
                entry(1, horizon_gpu::BindingResource::TextureView(&ctx.targets.visibility.view)),
                entry(2, horizon_gpu::BindingResource::TextureView(&ctx.targets.depth.view)),
            ],
        });
        let geometry = ctx.gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label,
            layout: &self.layouts[1],
            entries: &std::array::from_fn::<_, 5, _>(|at| entry(at as u32, buffers[at].as_entire_binding())),
        });
        self.run(ctx, onto, color, &[own, geometry]);
    }

    /// Draws a list of clusters into textures of its own, which are empty before.
    fn draw_list(
        &self,
        ctx: &mut FrameContext<'_>,
        (onto, depth): (&Target, Option<&Target>),
        list: &horizon_gpu::Buffer,
        reasons: Option<&horizon_gpu::Buffer>,
        (args, at): (&horizon_gpu::Buffer, u64),
    ) {
        let (gpu, scene) = (ctx.gpu, &*ctx.scene);
        let own: Vec<_> = std::iter::once((0, ctx.targets.uniform.as_entire_binding()))
            .chain(reasons.map(|reasons| (1, reasons.as_entire_binding())))
            .collect();
        let buffers = [&scene.instances, &scene.headers, &scene.page_table, &scene.geometry_heap, list];
        let geometry: Vec<_> = (0..).zip(buffers.map(horizon_gpu::Buffer::as_entire_binding)).collect();
        let groups = [self.bind(gpu, 0, &own), self.bind(gpu, 1, &geometry)];
        let mut pass = ctx.encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
            label: Some("a list of clusters"),
            color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                view: &onto.view,
                depth_slice: None,
                resolve_target: None,
                ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT), store: horizon_gpu::StoreOp::Store },
            })],
            depth_stencil_attachment: depth.map(|depth| horizon_gpu::RenderPassDepthStencilAttachment {
                view: &depth.view,
                depth_ops: Some(horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(0.0), store: horizon_gpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &groups[0], &[]);
        pass.set_bind_group(1, &groups[1], &[]);
        pass.draw_indirect(args, at);
    }

    fn run(&self, ctx: &mut FrameContext<'_>, onto: &horizon_gpu::TextureView, color: [f32; 3], groups: &[horizon_gpu::BindGroup]) {
        let mut pass = ctx.encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
            label: LABEL,
            color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                view: onto,
                depth_slice: None,
                resolve_target: None,
                ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Load, store: horizon_gpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        let [r, g, b] = color.map(f64::from);
        pass.set_blend_constant(horizon_gpu::Color { r, g, b, a: 1.0 });
        pass.set_pipeline(&self.pipeline);
        for (at, group) in groups.iter().enumerate() {
            pass.set_bind_group(at as u32, group, &[]);
        }
        pass.draw(0..3, 0..1);
    }
}

/// Adds up what is drawn.
const SUM: horizon_gpu::BlendState = {
    let part = horizon_gpu::BlendComponent { src_factor: horizon_gpu::BlendFactor::One, dst_factor: horizon_gpu::BlendFactor::One, operation: horizon_gpu::BlendOperation::Add };
    horizon_gpu::BlendState { color: part, alpha: part }
};

/// How the line is put over the image. The shader says how much of it is on a pixel, and the constant what colour
/// it has.
const OVER: horizon_gpu::BlendState = horizon_gpu::BlendState {
    color: horizon_gpu::BlendComponent {
        src_factor: horizon_gpu::BlendFactor::Constant,
        dst_factor: horizon_gpu::BlendFactor::OneMinusSrcAlpha,
        operation: horizon_gpu::BlendOperation::Add,
    },
    alpha: horizon_gpu::BlendComponent {
        src_factor: horizon_gpu::BlendFactor::One,
        dst_factor: horizon_gpu::BlendFactor::OneMinusSrcAlpha,
        operation: horizon_gpu::BlendOperation::Add,
    },
};

#[derive(Default)]
pub struct Debug {
    outline: Option<Over>,
    wire: Option<Over>,
    waits: Option<Over>,
    /// The other passes that draw, by their place in [`PASSES`].
    others: BTreeMap<usize, Over>,
    /// The pipeline of `DRAWN_ARGS`, the buffer it fills and the layout of its group.
    drawn: Option<(horizon_gpu::ComputePipeline, horizon_gpu::Buffer, horizon_gpu::BindGroupLayout)>,
    corners: Option<horizon_gpu::Buffer>,
    /// What one pass of a view leaves for the next one. They go when no view needs them.
    kept: Option<Target>,
    kept_depth: Option<Target>,
}

/// The texture there if it is right for the view, and otherwise a new one.
fn fitting<'a>(there: &'a mut Option<Target>, gpu: &Gpu, label: &str, size: [u32; 2], format: horizon_gpu::TextureFormat) -> &'a Target {
    let fits = |target: &Target| [target.texture.width(), target.texture.height()] == size && target.texture.format() == format;
    if !there.as_ref().is_some_and(fits) {
        *there = Some(Target::new(gpu, label, size, 1, format, horizon_gpu::TextureUsages::RENDER_ATTACHMENT));
    }
    there.as_ref().expect("it was made above")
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

    /// Before anything is lit: keeps what a view shows of the surfaces, or makes them all alike.
    pub fn surfaces(&mut self, ctx: &mut FrameContext<'_>) {
        if ctx.targets.capture {
            return;
        }
        let (gpu, size) = (ctx.gpu, ctx.targets.size);
        let (which, format) = match ctx.view.debug {
            DebugView::Normals => (NORMALS, LAYER_FORMAT),
            DebugView::RoughnessMetallic => (ROUGHNESS_METALLIC, LAYER_FORMAT),
            DebugView::Lighting => (NEUTRAL, GB_COLOR_FORMAT),
            _ => return,
        };
        let over = self.others.entry(which).or_insert_with(|| Over::with(gpu, &PASSES[which], format, None, None));
        let targets = &*ctx.targets;
        let [depth, normal, params, color] = [&targets.depth, &targets.gb_normal, &targets.gb_params, &targets.gb_color];
        let mut entries = vec![(1, BindingResource::TextureView(&depth.view))];
        match which {
            NORMALS => entries.push((2, BindingResource::TextureView(&normal.view))),
            ROUGHNESS_METALLIC => {
                entries.push((3, BindingResource::TextureView(&params.view)));
                entries.push((4, BindingResource::TextureView(&color.view)));
            }
            _ => {}
        }
        let group = over.bind(gpu, 0, &entries);
        let onto = match which {
            NEUTRAL => color.view.clone(),
            _ => fitting(&mut self.kept, gpu, "a view of the surfaces", size, format).view.clone(),
        };
        over.run(ctx, &onto, [0.0; 3], &[group]);
    }

    /// Does nothing for an image as the game has it. `left_out` is of this view.
    pub fn record(&mut self, ctx: &mut FrameContext<'_>, left_out: Option<&LeftOut>) {
        let gpu = ctx.gpu;
        let layer = ctx.targets.layer.view.clone();
        match ctx.view.debug {
            DebugView::Triangles => self.wire.get_or_insert_with(|| Over::new(gpu, &PASSES[WIRE], None)).draw(ctx, &layer, [0.0; 3]),
            DebugView::Lod => self.others.entry(LOD).or_insert_with(|| Over::new(gpu, &PASSES[LOD], None)).draw(ctx, &layer, [0.0; 3]),
            DebugView::Normals | DebugView::RoughnessMetallic => {
                if let Some(kept) = &self.kept {
                    let over = self.others.entry(KEPT).or_insert_with(|| Over::new(gpu, &PASSES[KEPT], None));
                    let group = over.bind(gpu, 0, &[(5, BindingResource::TextureView(&kept.view))]);
                    over.run(ctx, &layer, [0.0; 3], &[group]);
                }
            }
            DebugView::Overdraw => self.overdraw(ctx, &layer),
            DebugView::Culling => {
                if let Some(left_out) = left_out {
                    self.left_out(ctx, &layer, left_out);
                }
            }
            DebugView::Lit | DebugView::Clusters | DebugView::Lighting => (self.kept, self.kept_depth) = (None, None),
        }
        if crate::trial::SHOW_TURNS.on() {
            self.show_waits(ctx);
        }
    }

    /// Draws every cluster that this frame has drawn once more, with nothing in front of it, and counts the triangles on each pixel.
    fn overdraw(&mut self, ctx: &mut FrameContext<'_>, layer: &horizon_gpu::TextureView) {
        let gpu = ctx.gpu;
        let (pipeline, args, layout) = self.drawn.get_or_insert_with(|| {
            let pass = &PASSES[DRAWN_ARGS];
            let mut layouts = pass.bind_group_layouts(&gpu.device);
            let pipeline = gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
                label: Some(pass.entry),
                layout: Some(&pass.pipeline_layout(&gpu.device, &layouts)),
                module: &gpu.device.create_shader_module(pass.module()),
                entry_point: Some(pass.entry),
                compilation_options: Default::default(),
                cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
            });
            (pipeline, args_buffer(gpu, "args of all that is drawn", 16), layouts.remove(0))
        });
        let entry = |binding, buffer: &horizon_gpu::Buffer| (binding, buffer.clone());
        let entries = [entry(0, &ctx.scene.counters), entry(1, args)];
        let entries = entries.each_ref().map(|(binding, buffer)| horizon_gpu::BindGroupEntry { binding: *binding, resource: buffer.as_entire_binding() });
        let group = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor { label: LABEL, layout, entries: &entries });
        let compute = ctx.encoder.compute("all that is drawn");
        compute.set_pipeline(pipeline);
        compute.set_bind_group(0, &group, &[]);
        compute.dispatch_workgroups(1, 1, 1);

        let sum = fitting(&mut self.kept, gpu, "triangles on each pixel", ctx.targets.size, LISTED_FORMAT);
        let list = ctx.scene.visible_clusters.clone();
        self.others
            .entry(DRAWN)
            .or_insert_with(|| Over::with(gpu, &PASSES[DRAWN], LISTED_FORMAT, Some(SUM), None))
            .draw_list(ctx, (sum, None), &list, None, (args, 0));
        let over = self.others.entry(OVERDRAW).or_insert_with(|| Over::new(gpu, &PASSES[OVERDRAW], None));
        let group = over.bind(gpu, 0, &[(5, BindingResource::TextureView(&sum.view))]);
        over.run(ctx, layer, [0.0; 3], &[group]);
    }

    /// Lays what culling has left out over the image, tinted by the reason.
    fn left_out(&mut self, ctx: &mut FrameContext<'_>, layer: &horizon_gpu::TextureView, left_out: &LeftOut) {
        let (gpu, size) = (ctx.gpu, ctx.targets.size);
        let color = fitting(&mut self.kept, gpu, "what is left out", size, LISTED_FORMAT);
        let depth = fitting(&mut self.kept_depth, gpu, "depth of what is left out", size, DEPTH_FORMAT);
        self.others
            .entry(LEFT_OUT_COLOR)
            .or_insert_with(|| Over::with(gpu, &PASSES[LEFT_OUT_COLOR], LISTED_FORMAT, None, Some(depth_state())))
            .draw_list(ctx, (color, Some(depth)), &left_out.listed, Some(&left_out.reasons), (&left_out.args, left_out::DRAW_AT));
        let blend = Some(horizon_gpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let over = self.others.entry(LEFT_OUT).or_insert_with(|| Over::new(gpu, &PASSES[LEFT_OUT], blend));
        let views = [(1, &ctx.targets.depth.view), (5, &color.view), (6, &depth.view)];
        let group = over.bind(gpu, 0, &views.map(|(binding, view)| (binding, BindingResource::TextureView(view))));
        over.run(ctx, layer, [0.0; 3], &[group]);
    }

    /// While culling is frozen, draws the edges of the view that it goes by over whatever is shown.
    pub fn frustum(&mut self, ctx: &mut FrameContext<'_>) {
        let Some(frozen) = &ctx.targets.frozen else { return };
        let gpu = ctx.gpu;
        let buffer = self.corners.get_or_insert_with(|| uniform_buffer(gpu, "corners of a frozen view", size_of::<Corners>() as u64));
        gpu.queue.write_buffer(buffer, 0, bytemuck::bytes_of(&corners(&frozen.view, ctx.view.camera.position)));
        let blend = Some(horizon_gpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let over = self.others.entry(FRUSTUM).or_insert_with(|| Over::new(gpu, &PASSES[FRUSTUM], blend));
        let entries = [
            (0, ctx.targets.uniform.as_entire_binding()),
            (1, BindingResource::TextureView(&ctx.targets.depth.view)),
            (7, buffer.as_entire_binding()),
        ];
        let group = over.bind(gpu, 0, &entries);
        let layer = ctx.targets.layer.view.clone();
        over.run(ctx, &layer, [0.0; 3], &[group]);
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
        let before = Target::new(gpu, "3D layer without a map", targets.size, 1, LAYER_FORMAT, horizon_gpu::TextureUsages::COPY_DST);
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
        let entries: Vec<_> = resources.into_iter().enumerate().map(|(at, resource)| horizon_gpu::BindGroupEntry { binding: at as u32, resource }).collect();
        let group = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor { label: LABEL, layout: &over.layouts[0], entries: &entries });
        let layer = targets.layer.view.clone();
        over.run(ctx, &layer, [0.0; 3], &[group]);
    }

    /// The finished picture, with the line round what is marked over whatever the view shows. The picture without it
    /// stays as it is.
    pub fn outline(&mut self, ctx: &mut FrameContext<'_>) -> horizon_gpu::TextureView {
        let layer = &ctx.targets.layer;
        let Some(color) = ctx.view.outline else { return layer.view.clone() };
        let usage = horizon_gpu::TextureUsages::RENDER_ATTACHMENT | horizon_gpu::TextureUsages::COPY_DST;
        let make = || Target::new(ctx.gpu, "3D layer with a line", ctx.targets.resolution.output, 1, LAYER_FORMAT, usage);
        let lined = ctx.targets.lined.get_or_insert_with(make);
        let whole = layer.texture.size();
        ctx.encoder.copy_texture_to_texture(layer.texture.as_image_copy(), lined.texture.as_image_copy(), whole);
        let lined = lined.view.clone();
        self.outline.get_or_insert_with(|| Over::new(ctx.gpu, &PASSES[OUTLINE], Some(OVER))).draw(ctx, &lined, color);
        lined
    }
}
