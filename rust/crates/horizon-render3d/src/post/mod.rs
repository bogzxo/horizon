//! GTAO, TAA, bloom, exposure and the tone map (plan section 7.6).
//!
//! TAA leaves its result in its own history and not in `ViewResources::hdr`, which saves a copy. The passes after it read
//! that image, or `hdr` when TAA is off. Bloom is added while the tone map draws. The exposure lives on the GPU, and what
//! runs before `cs_exposure_adapt` uses that of the last frame.

mod passes;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod white;

use glam::Mat4;
use horizon_core::MonotonicClock;
use horizon_graphics::ToneMap;
use horizon_nanite::gpu::{TONE_ACES, TONE_NONE};
use wgpu::{BindingResource, TextureUsages};

pub use self::passes::PASSES;
use self::passes::*;
use crate::at_once::at_once;
use crate::frame::FrameContext;
use crate::resources::{Gpu, HDR_FORMAT, LAYER_FORMAT, Target, storage_buffer, uniform_buffer};
use crate::sky::atmosphere::linear_sampler;
use crate::sky::bind;
use crate::view::ORTHO_FAR;
use crate::{Camera, Projection3D, Settings3D};

/// Seconds. A frame that took longer, because something was loaded, doesn't make the exposure jump.
const LONGEST: f32 = 0.1;
/// Metres around a surface that can close it off.
const OCCLUSION_RADIUS: f32 = 1.5;
/// The most a slice may reach to each side, as a share of the image's height. Close to the camera the radius shrinks to it.
const OCCLUSION_REACH: f32 = 0.25;
const BLOOM_LEVELS: u32 = 6;
/// The weights of all of them together, 1, 0.6, 0.6² and so on. `bloom.wgsl` has the 0.6.
const GLOW_IN_ALL: f32 = 2.383;
/// Where the passes after TAA find the image: in one of the two histories or in `ViewResources::hdr`.
const HDR: usize = 2;

/// Textures of a view, which live as long as its size and these switches stay.
struct Images {
    size: [u32; 2],
    settings: [bool; 3],
    occlusion: Option<Occlusion>,
    history: Option<[Target; 2]>,
    /// A copy of the picture for the next frame's reflections, where TAA keeps none.
    kept: Option<Target>,
    /// One view a level, from half the size on. The way up has one less.
    down: Vec<wgpu::TextureView>,
    up: Vec<wgpu::TextureView>,
}

struct Occlusion {
    raw: Target,
    surface: Target,
    /// What the frames before have found, and this one.
    kept: [Target; 2],
    whole: Target,
}

/// Bind groups, which live as long as the images and everything outside of this folder that they name.
struct Groups {
    made_for: [u64; 2],
    occlusion: Option<wgpu::BindGroup>,
    /// The two passes after it, by the image of [`Occlusion::kept`] that is written.
    smooth: Vec<[wgpu::BindGroup; 2]>,
    /// By the history that is written.
    resolve: Vec<wgpu::BindGroup>,
    /// By where the image is. The history's are missing without TAA.
    bloom_first: [Option<wgpu::BindGroup>; 3],
    count: [Option<wgpu::BindGroup>; 3],
    draw: [Option<wgpu::BindGroup>; 3],
    /// From the second level on.
    bloom_down: Vec<wgpu::BindGroup>,
    /// From the last level but one up to the first.
    bloom_up: Vec<wgpu::BindGroup>,
    adapt: wgpu::BindGroup,
}

struct View {
    images: Option<Images>,
    groups: Option<Groups>,
    occlusion_inputs: wgpu::Buffer,
    inputs: wgpu::Buffer,
    /// [`Counted`]
    counted: wgpu::Buffer,
    /// The frame that this view was last prepared in.
    frame: Option<u32>,
    /// The frame that wrote the newest history, and which one that is.
    resolved: Option<u32>,
    newest: usize,
    /// The same for the occlusion.
    closed: Option<u32>,
    newest_closed: usize,
    /// The last frame in which the exposure was measured.
    measured: Option<u32>,
    /// By the clock of [`Post`].
    seconds: f64,
    /// Of the last frame, and whether this one goes on from it.
    camera: Option<Camera>,
    goes_on: bool,
}

impl View {
    fn new(gpu: &Gpu) -> Self {
        Self {
            images: None,
            groups: None,
            occlusion_inputs: uniform_buffer(gpu, "GTAO inputs", size_of::<GtaoInputs>() as u64),
            inputs: uniform_buffer(gpu, "post inputs", size_of::<PostInputs>() as u64),
            counted: storage_buffer(gpu, "exposure", size_of::<Counted>() as u64),
            frame: None,
            resolved: None,
            newest: 0,
            closed: None,
            newest_closed: 0,
            measured: None,
            seconds: 0.0,
            camera: None,
            goes_on: false,
        }
    }
}

struct Stage {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
}

pub struct Post {
    /// The compute passes, in the order of [`PASSES`].
    stages: Vec<Stage>,
    draw_layout: wgpu::BindGroupLayout,
    draw: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    black: Target,
    views: Vec<View>,
    clock: MonotonicClock,
}

impl Post {
    pub fn new(gpu: &Gpu) -> Self {
        let device = &gpu.device;
        let module = |at: usize| {
            let source = wgpu::ShaderSource::Wgsl(PASSES[at].source().into());
            crate::trial::our_module(device, wgpu::ShaderModuleDescriptor { label: Some(PASSES[at].entry), source })
        };
        let stage = |at: usize| {
            let pass = &PASSES[at];
            let layouts = pass.bind_group_layouts(device);
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(pass.entry),
                layout: Some(&pass.pipeline_layout(device, &layouts)),
                module: &module(at),
                entry_point: Some(pass.entry),
                compilation_options: wgpu::PipelineCompilationOptions {
                    // Only the bins of the exposure count on it. The others fill their memory before they read it.
                    zero_initialize_workgroup_memory: at == COUNT,
                    ..Default::default()
                },
                cache: None,
            });
            let [layout] = layouts.try_into().expect("each pass has one group");
            Stage { layout, pipeline }
        };
        let pass = &PASSES[DRAW];
        let (module, layouts) = (module(DRAW), pass.bind_group_layouts(device));
        let draw = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(pass.entry),
            layout: Some(&pass.pipeline_layout(device, &layouts)),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some(pass.entry),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(pass.also[0]),
                compilation_options: Default::default(),
                targets: &[Some(LAYER_FORMAT.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let [draw_layout] = layouts.try_into().expect("each pass has one group");
        Self {
            stages: at_once(DRAW, stage),
            draw_layout,
            draw,
            sampler: linear_sampler(gpu),
            black: Target::new(gpu, "no bloom", [1, 1], 1, HDR_FORMAT, TextureUsages::empty()),
            views: vec![],
            clock: MonotonicClock::new(),
        }
    }

    /// Every step calls this. The first one in a frame brings the view up to date.
    fn prepare(&mut self, ctx: &mut FrameContext<'_>) {
        let wanted = ctx.world.views.len().max(ctx.view_index + 1);
        self.views.truncate(wanted);
        self.views.resize_with(wanted, || View::new(ctx.gpu));
        let settings = &ctx.view.settings;
        let switches = [settings.gtao, settings.taa, blooms(settings)];
        let now = self.clock.seconds();
        let view = &mut self.views[ctx.view_index];
        if view.images.as_ref().is_none_or(|i| i.size != ctx.targets.size || i.settings != switches) {
            view.images = Some(Images::new(ctx.gpu, ctx.targets.size, switches));
            (view.groups, view.resolved, view.closed) = (None, None, None);
        }
        // The neutral texel comes back when GTAO goes off, as the lighting knows no switch for it.
        let closed = view.images.as_ref().and_then(|i| i.occlusion.as_ref()).map_or(&self.black.view, |o| &o.whole.view);
        if ctx.targets.occlusion != *closed {
            ctx.targets.occlusion = closed.clone();
            ctx.targets.changed();
        }
        let made_for = [ctx.scene.generation(), ctx.targets.generation()];
        if view.groups.as_ref().is_none_or(|g| g.made_for != made_for) {
            let groups = self.groups(ctx, made_for);
            self.views[ctx.view_index].groups = Some(groups);
        }

        let view = &mut self.views[ctx.view_index];
        if view.frame == Some(ctx.frame) {
            return;
        }
        let camera = view.camera.replace(ctx.view.camera);
        view.goes_on = !ctx.view.cut && camera.is_some_and(|last| same_place(&last, &ctx.view.previous));
        if !view.goes_on {
            ctx.targets.last = None;
        }
        let environment = ctx.environment();
        let shortest = ctx.targets.size[0].min(ctx.targets.size[1]);
        let inputs = PostInputs {
            seconds: ctx.view.seconds.unwrap_or((now - view.seconds) as f32).clamp(0.0, LONGEST),
            bias: environment.exposure_bias,
            automatic: settings.auto_exposure.into(),
            cut: (ctx.view.cut || ctx.view.covered || ctx.targets.begins).into(),
            keep_history: (view.goes_on && view.resolved.is_some_and(|f| ctx.frame.wrapping_sub(f) == 1)).into(),
            stride: stride(shortest),
            threshold: settings.bloom_threshold.max(0.0),
            bloom_intensity: if switches[2] { settings.bloom_intensity / GLOW_IN_ALL } else { 0.0 },
            curve: curve(environment.tone_map) as u32,
            ev100: settings.exposure_ev100,
            memory: settings.taa_memory.into(),
            pad: 0,
            white: white::balance(settings.white_temperature, settings.white_tint)
                .to_cols_array_2d()
                .map(|[r, g, b]| [r, g, b, 0.0]),
        };
        ctx.gpu.queue.write_buffer(&view.inputs, 0, bytemuck::bytes_of(&inputs));
        (view.frame, view.seconds) = (Some(ctx.frame), now);
    }

    fn groups(&self, ctx: &FrameContext<'_>, made_for: [u64; 2]) -> Groups {
        use BindingResource::{Sampler, TextureView as Texture};
        let (gpu, targets, view) = (ctx.gpu, &*ctx.targets, &self.views[ctx.view_index]);
        let images = view.images.as_ref().expect("made just before");
        let make = |pass: usize, entries: &[(u32, BindingResource<'_>)]| {
            bind(gpu, PASSES[pass].entry, &self.stages[pass].layout, entries)
        };
        let (inputs, counted) = (view.inputs.as_entire_binding(), view.counted.as_entire_binding());
        let histories = images.history.as_ref().map(|h| [&h[0].view, &h[1].view]);
        let picture = |at: usize| if at == HDR { Some(&targets.hdr.view) } else { histories.map(|h| h[at]) };

        let given = view.occlusion_inputs.as_entire_binding();
        let uniform = targets.uniform.as_entire_binding();
        let (depth, normal) = (Texture(&targets.depth.view), Texture(&targets.gb_normal.view));
        let occlusion = images.occlusion.as_ref().map(|o| {
            let first = [
                (0, given.clone()),
                (1, depth.clone()),
                (2, normal.clone()),
                (3, Texture(&targets.hzb.view)),
                (4, Texture(&o.raw.view)),
                (5, Texture(&o.surface.view)),
                (9, uniform.clone()),
            ];
            make(OCCLUSION, &first)
        });
        let smooth = images.occlusion.as_ref().map_or(vec![], |o| {
            let one = |written: usize| {
                let smooth = [
                    (0, given.clone()),
                    (2, normal.clone()),
                    (6, Texture(&o.raw.view)),
                    (7, Texture(&o.surface.view)),
                    (9, uniform.clone()),
                    (10, Texture(&o.kept[1 - written].view)),
                    (11, Texture(&o.kept[written].view)),
                    (12, Texture(&targets.motion.view)),
                ];
                let spread = [
                    (0, given.clone()),
                    (1, depth.clone()),
                    (2, normal.clone()),
                    (7, Texture(&o.surface.view)),
                    (8, Texture(&o.whole.view)),
                    (9, uniform.clone()),
                    (10, Texture(&o.kept[written].view)),
                ];
                [make(OCCLUSION_SMOOTH, &smooth), make(OCCLUSION_SPREAD, &spread)]
            };
            vec![one(0), one(1)]
        });
        let resolve = |histories: [&wgpu::TextureView; 2]| {
            let one = |written: usize| {
                let entries = [
                    (0, targets.uniform.as_entire_binding()),
                    (1, inputs.clone()),
                    (2, counted.clone()),
                    (3, Texture(&targets.hdr.view)),
                    (4, Texture(&targets.depth.view)),
                    (5, Texture(&targets.motion.view)),
                    (6, Texture(histories[1 - written])),
                    (7, Sampler(&self.sampler)),
                    (8, Texture(histories[written])),
                    (9, Texture(&targets.fresh)),
                ];
                make(RESOLVE, &entries)
            };
            vec![one(0), one(1)]
        };
        let level = |pass: usize, source: &wgpu::TextureView, written: &wgpu::TextureView| {
            let entries = [
                (0, inputs.clone()),
                (1, counted.clone()),
                (2, Texture(source)),
                (3, Sampler(&self.sampler)),
                (5, Texture(written)),
            ];
            make(pass, &entries)
        };
        let up = |at: usize| {
            let below = images.up.get(at + 1).unwrap_or(&images.down[at + 1]);
            let entries = [
                (2, Texture(below)),
                (3, Sampler(&self.sampler)),
                (4, Texture(&images.down[at])),
                (5, Texture(&images.up[at])),
            ];
            make(BLOOM_UP, &entries)
        };
        let glow = images.up.first().or(images.down.first()).unwrap_or(&self.black.view);
        let draw = |picture: &wgpu::TextureView| {
            let entries = [
                (0, inputs.clone()),
                (1, counted.clone()),
                (2, Texture(picture)),
                (3, Texture(glow)),
                (4, Sampler(&self.sampler)),
            ];
            bind(gpu, "tone map", &self.draw_layout, &entries)
        };
        let count = |picture: &wgpu::TextureView| {
            make(COUNT, &[(0, inputs.clone()), (1, counted.clone()), (2, Texture(picture))])
        };
        let places = [0, 1, HDR];
        Groups {
            made_for,
            occlusion,
            smooth,
            resolve: histories.map_or(vec![], resolve),
            bloom_first: places.map(|at| Some(level(BLOOM_FIRST, picture(at)?, images.down.first()?))),
            count: places.map(|at| Some(count(picture(at)?))),
            draw: places.map(|at| Some(draw(picture(at)?))),
            bloom_down: images.down.windows(2).map(|pair| level(BLOOM_DOWN, &pair[0], &pair[1])).collect(),
            bloom_up: (0..images.up.len()).rev().map(up).collect(),
            adapt: make(ADAPT, &[(0, inputs.clone()), (1, counted.clone())]),
        }
    }

    /// The view after [`prepare`](Self::prepare), with its images and groups.
    fn ready(&self, ctx: &FrameContext<'_>) -> Option<(&View, &Images, &Groups)> {
        let view = self.views.get(ctx.view_index)?;
        Some((view, view.images.as_ref()?, view.groups.as_ref()?))
    }

    /// Where the image is now.
    fn picture(view: &View, frame: u32) -> usize {
        if view.resolved == Some(frame) { view.newest } else { HDR }
    }

    /// Leaves `ViewResources::occlusion`.
    pub fn gtao(&mut self, ctx: &mut FrameContext<'_>) {
        self.prepare(ctx);
        let Some((view, images, groups)) = self.ready(ctx) else { return };
        let written = 1 - view.newest_closed;
        let (Some(occlusion), Some(first)) = (&images.occlusion, &groups.occlusion) else { return };
        let [smooth, spread] = &groups.smooth[written];
        // Without TAA there is no jitter that a mean could even out, and a picture is made of its own frame alone.
        let goes_on = view.goes_on && view.closed.is_some_and(|f| ctx.frame.wrapping_sub(f) == 1);
        let keep = (goes_on && ctx.view.settings.taa).into();
        let inputs = GtaoInputs { keep, ..occlusion_inputs(ctx, OCCLUSION_RADIUS) };
        ctx.gpu.queue.write_buffer(&view.occlusion_inputs, 0, bytemuck::bytes_of(&inputs));
        let mut pass = begin(ctx.encoder, "GTAO");
        let half = [occlusion.raw.texture.width(), occlusion.raw.texture.height()];
        self.run(&mut pass, OCCLUSION, first, half);
        self.run(&mut pass, OCCLUSION_SMOOTH, smooth, half);
        self.run(&mut pass, OCCLUSION_SPREAD, spread, half);
        drop(pass);
        let view = &mut self.views[ctx.view_index];
        (view.newest_closed, view.closed) = (written, Some(ctx.frame));
    }

    pub fn taa(&mut self, ctx: &mut FrameContext<'_>) {
        self.prepare(ctx);
        let Some((view, images, groups)) = self.ready(ctx) else { return };
        let written = 1 - view.newest;
        let Some(group) = groups.resolve.get(written) else { return self.keep(ctx) };
        self.run(&mut begin(ctx.encoder, "TAA"), RESOLVE, group, ctx.targets.size);
        ctx.targets.last = images.history.as_ref().map(|h| (ctx.frame, h[written].view.clone()));
        let view = &mut self.views[ctx.view_index];
        (view.newest, view.resolved) = (written, Some(ctx.frame));
    }

    /// Without TAA the picture is copied, as the next frame writes over it before anything can be mirrored.
    fn keep(&mut self, ctx: &mut FrameContext<'_>) {
        let Some(images) = &mut self.views[ctx.view_index].images else { return };
        if !ctx.view.settings.reflections || ctx.targets.capture {
            (images.kept, ctx.targets.last) = (None, None);
            return;
        }
        let new = || Target::new(ctx.gpu, "last picture", ctx.targets.size, 1, HDR_FORMAT, TextureUsages::COPY_DST);
        let kept = images.kept.get_or_insert_with(new);
        let (from, to) = (&ctx.targets.hdr.texture, &kept.texture);
        ctx.encoder.copy_texture_to_texture(from.as_image_copy(), to.as_image_copy(), from.size());
        ctx.targets.last = Some((ctx.frame, kept.view.clone()));
    }

    pub fn bloom(&mut self, ctx: &mut FrameContext<'_>) {
        self.prepare(ctx);
        if !blooms(&ctx.view.settings) {
            return;
        }
        // The threshold needs an exposure, and that of the last frame says nothing about a new place.
        if ctx.view.cut || self.views[ctx.view_index].measured.is_none() {
            self.exposure(ctx);
        }
        let Some((view, images, groups)) = self.ready(ctx) else { return };
        let Some(first) = &groups.bloom_first[Self::picture(view, ctx.frame)] else { return };
        let size = |level: usize| [0, 1].map(|axis| (ctx.targets.size[axis] >> (level + 1)).max(1));
        let mut pass = begin(ctx.encoder, "bloom");
        self.run(&mut pass, BLOOM_FIRST, first, size(0));
        for (level, group) in groups.bloom_down.iter().enumerate() {
            self.run(&mut pass, BLOOM_DOWN, group, size(level + 1));
        }
        for (group, level) in groups.bloom_up.iter().zip((0..images.up.len()).rev()) {
            self.run(&mut pass, BLOOM_UP, group, size(level));
        }
    }

    pub fn exposure(&mut self, ctx: &mut FrameContext<'_>) {
        self.prepare(ctx);
        let Some((view, _, groups)) = self.ready(ctx) else { return };
        if view.measured == Some(ctx.frame) {
            return;
        }
        let Some(count) = &groups.count[Self::picture(view, ctx.frame)] else { return };
        let mut pass = begin(ctx.encoder, "exposure");
        if ctx.view.settings.auto_exposure {
            let [width, height] = ctx.targets.size;
            let stride = stride(width.min(height));
            self.run(&mut pass, COUNT, count, [width.div_ceil(stride), height.div_ceil(stride)]);
        }
        self.run(&mut pass, ADAPT, &groups.adapt, [1, 1]);
        drop(pass);
        self.views[ctx.view_index].measured = Some(ctx.frame);
    }

    /// Draws `ViewResources::layer`.
    pub fn tone_map(&mut self, ctx: &mut FrameContext<'_>) {
        self.prepare(ctx);
        let Some((view, _, groups)) = self.ready(ctx) else { return };
        let Some(group) = &groups.draw[Self::picture(view, ctx.frame)] else { return };
        let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("tone map"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &ctx.targets.layer.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.draw);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Dispatches a pass over an image of `size`.
    fn run(&self, pass: &mut wgpu::ComputePass<'_>, stage: usize, group: &wgpu::BindGroup, size: [u32; 2]) {
        pass.set_pipeline(&self.stages[stage].pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.dispatch_workgroups(size[0].div_ceil(8), size[1].div_ceil(8), 1);
    }
}

impl Images {
    fn new(gpu: &Gpu, size: [u32; 2], settings: [bool; 3]) -> Self {
        let [gtao, taa, bloom] = settings;
        let target = |label: &str, size, format| Target::new(gpu, label, size, 1, format, TextureUsages::STORAGE_BINDING);
        let half = size.map(|v| v.div_ceil(2));
        let occlusion = gtao.then(|| Occlusion {
            raw: target("GTAO", half, CLOSED_FORMAT),
            surface: target("GTAO surfaces", half, SURFACE_FORMAT),
            kept: [(); 2].map(|_| target("GTAO over the frames", half, KEPT_FORMAT)),
            whole: target("occlusion", size, CLOSED_FORMAT),
        });
        let history = taa.then(|| [(); 2].map(|_| target("TAA history", size, HDR_FORMAT)));
        let first = size.map(|v| (v / 2).max(1));
        let levels = if bloom { BLOOM_LEVELS.min(first[0].max(first[1]).ilog2() + 1) } else { 0 };
        let pyramid = |label: &str, levels: u32| -> Vec<wgpu::TextureView> {
            if levels == 0 {
                return vec![];
            }
            let whole = Target::new(gpu, label, first, levels, HDR_FORMAT, TextureUsages::STORAGE_BINDING);
            let level = |base_mip_level| wgpu::TextureViewDescriptor {
                label: Some(label),
                base_mip_level,
                mip_level_count: Some(1),
                ..Default::default()
            };
            (0..levels).map(|mip| whole.texture.create_view(&level(mip))).collect()
        };
        let (down, up) = (pyramid("bloom down", levels), pyramid("bloom up", levels.saturating_sub(1)));
        Self { size, settings, occlusion, history, kept: None, down, up }
    }
}

fn begin<'e>(encoder: &'e mut wgpu::CommandEncoder, label: &str) -> wgpu::ComputePass<'e> {
    encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(label), timestamp_writes: None })
}

/// Whether a view was where this frame says it was. If not, the camera jumped and nobody said so: the motion leads to
/// places that the last frame never showed.
fn same_place(last: &Camera, said: &Camera) -> bool {
    last.position.distance(said.position) < 0.25 && last.rotation.dot(said.rotation).abs() > 0.9997
}

fn blooms(settings: &Settings3D) -> bool {
    settings.bloom && settings.bloom_intensity > 0.0
}

/// Every how many pixels the exposure counts one, so that it counts 180 to 360 along the shorter side of a large view.
fn stride(shortest: u32) -> u32 {
    (shortest / 180).clamp(1, 12)
}

/// The numbers of `GpuEnvironment::tone_map` leave out a curve that `ToneMap` has.
fn curve(tone_map: u32) -> ToneMap {
    match tone_map {
        TONE_NONE => ToneMap::None,
        TONE_ACES => ToneMap::Aces,
        _ => ToneMap::Agx,
    }
}

fn occlusion_inputs(ctx: &FrameContext<'_>, radius: f32) -> GtaoInputs {
    let camera = &ctx.view.camera;
    let [width, height] = ctx.targets.size.map(|v| v as f32);
    let tall = match camera.projection {
        Projection3D::Perspective { fov } => (fov.to_radians() * 0.5).tan(),
        Projection3D::Orthographic { height } => height * 0.5,
    };
    GtaoInputs {
        to_view: Mat4::from_quat(camera.rotation.conjugate()).to_cols_array_2d(),
        scale: [tall * width / height, tall],
        radius,
        pixels: height * 0.25 / tall,
        far: ORTHO_FAR,
        most: height * 0.5 * OCCLUSION_REACH,
        keep: 0,
        _pad: 0,
    }
}

