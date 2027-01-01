//! GTAO, TAA, bloom, exposure and the tone map (plan section 7.6).
//!
//! TAA leaves its result in its own history and not in `ViewResources::hdr`, which saves a copy. The passes after it read
//! that image, or `hdr` when TAA is off. Bloom is added while the tone map draws. The exposure lives on the GPU, and what
//! runs before `cs_exposure_adapt` uses that of the last frame.
//!
//! Depth of field and motion blur come between TAA and the bloom, so its history stays sharp, and what is blurred glows as it
//! would in a camera. A view with a look, dirt on its lens and the like is drawn by a tone map of its own.

#[cfg(not(target_arch = "wasm32"))]
mod ambient;
mod graded;
#[cfg(not(target_arch = "wasm32"))]
mod reconstruct;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) const NATIVE_PASSES: &[&PassDesc] = &[&ambient::TRACED, &reconstruct::GUIDES, &reconstruct::CONVERT];
mod lens;
mod passes;
mod shown;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod tests;
mod white;

use glam::Mat4;
use horizon_core::MonotonicClock;
use horizon_graphics::ToneMap;
use horizon_nanite::gpu::{TONE_ACES, TONE_NONE, TONE_REINHARD};
use horizon_gpu::{BindingResource, TextureUsages};

pub use self::passes::PASSES;
use self::graded::{Graded, GradedView};
use self::lens::{LensView, blurs, focuses};
use self::passes::*;
use self::shown::{Shown, ShownGroups};
use crate::at_once::at_once;
use crate::frame::FrameContext;
use crate::inputs::Input;
use crate::late::{First, Late};
use crate::pass::PassDesc;
use crate::resources::{Gpu, HDR_FORMAT, LAYER_FORMAT, MOTION_FORMAT, Target, storage_buffer};
use crate::sky::atmosphere::linear_sampler;
use crate::sky::bind;
use crate::trial::GLOW_KEPT;
use crate::view::ORTHO_FAR;
use crate::{Camera, Projection3D, Redraw, RenderWorld3D, Settings3D, View3D};

/// Meter a grey card in open daylight. Allow seven stops of adaptation
/// below it, so a handful of bright gaps cannot turn the floor white.
/// Overcast skies and low suns lower the limit along with the light.
fn daylight_meter(sun: [f32; 3], elevation: f32, closed: f32) -> Option<f32> {
    let lux = sun[0] * 0.2126 + sun[1] * 0.7152 + sun[2] * 0.0722;
    let level = lux * elevation.max(0.0) * (1.0 - closed);
    (level > 0.0).then(|| (level * (0.18 / std::f32::consts::PI)).log2() + 3.0 - 7.0)
}

/// Seconds. A frame that took longer, because something was loaded, doesn't make the exposure jump.
const LONGEST: f32 = 0.1;
/// Metres around a surface that can close it off.
pub(crate) const OCCLUSION_RADIUS: f32 = 1.5;
/// The most a slice may reach to each side, as a share of the image's height. Close to the camera the radius shrinks to it.
const OCCLUSION_REACH: f32 = 0.25;
const BLOOM_LEVELS: u32 = 6;
/// The weights of all of them together, 1, 0.6, 0.6² and so on. `bloom.wgsl` has the 0.6.
const GLOW_IN_ALL: f32 = 2.383;
/// Where the passes after TAA find the image: in one of the two histories, in `ViewResources::hdr`, or where depth of field or
/// motion blur has left it.
const HDR: usize = 2;
const FOCUSED: usize = 3;
const BLURRED: usize = 4;
/// The exposure needs something between the two ends that it leaves out.
const MOST_IGNORED: f32 = 0.45;

/// Textures of a view, which live as long as its size and these switches stay.
struct Images {
    resolution: crate::upscale::Resolution,
    #[cfg(not(target_arch = "wasm32"))]
    reconstruct: Option<Box<reconstruct::Reconstruct>>,
    settings: [bool; 3],
    occlusion: Option<Occlusion>,
    history: Option<[Target; 2]>,
    /// A copy of the picture for the next frame's reflections, where TAA keeps none.
    kept: Option<Target>,
    /// One view a level, from half the size on. The way up has one less.
    down: Vec<horizon_gpu::TextureView>,
    up: Vec<horizon_gpu::TextureView>,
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
    occlusion: Option<horizon_gpu::BindGroup>,
    /// The two passes after it, by the image of [`Occlusion::kept`] that is written.
    smooth: Vec<[horizon_gpu::BindGroup; 2]>,
    /// By the history that is written.
    resolve: Vec<horizon_gpu::BindGroup>,
    /// By where the image is. Those of what a view doesn't have are missing.
    bloom_first: [Option<horizon_gpu::BindGroup>; BLURRED + 1],
    count: [Option<horizon_gpu::BindGroup>; BLURRED + 1],
    draw: [Option<horizon_gpu::BindGroup>; BLURRED + 1],
    /// From the second level on.
    bloom_down: Vec<horizon_gpu::BindGroup>,
    /// From the last level but one up to the first.
    bloom_up: Vec<horizon_gpu::BindGroup>,
    adapt: horizon_gpu::BindGroup,
}

struct View {
    images: Option<Images>,
    groups: Option<Groups>,
    occlusion_inputs: Input,
    inputs: Input,
    /// [`Counted`]
    counted: horizon_gpu::Buffer,
    /// The frame that this view was last prepared in.
    frame: Option<u32>,
    /// The frame that wrote the newest history, and which one that is.
    resolved: Option<u32>,
    newest: usize,
    /// Whether that frame went on from the history before it.
    went_on: bool,
    /// The motion of a frame that may be drawn again, see [`Redraw`], and the last frame that had it. In the next draw nothing moves.
    motion: Option<(Target, u32)>,
    /// The same for the occlusion.
    closed: Option<u32>,
    newest_closed: usize,
    traced_closed: bool,
    /// The last frame in which the exposure was measured.
    measured: Option<u32>,
    /// By the clock of [`Post`].
    seconds: f64,
    /// Of the last frame, and whether this one goes on from it.
    camera: Option<Camera>,
    goes_on: bool,
    lens: Box<LensView>,
    /// Once it has had a look or a lens.
    graded: Option<Box<GradedView>>,
    /// Once there were materials that no light falls on.
    shown: Option<ShownGroups>,
    /// Whether the eye gets used to this frame at once.
    cuts: bool,
}

impl View {
    fn new(gpu: &Gpu) -> Self {
        Self {
            images: None,
            groups: None,
            occlusion_inputs: Input::of::<GtaoInputs>(gpu),
            inputs: Input::of::<PostInputs>(gpu),
            counted: storage_buffer(gpu, "exposure", size_of::<Counted>() as u64),
            frame: None,
            resolved: None,
            newest: 0,
            went_on: false,
            motion: None,
            closed: None,
            newest_closed: 0,
            traced_closed: false,
            measured: None,
            seconds: 0.0,
            camera: None,
            goes_on: false,
            lens: Default::default(),
            graded: None,
            shown: None,
            cuts: false,
        }
    }

    /// Whether this frame takes the place of the last one in the antialiasing.
    fn is_again(&self, ctx: &FrameContext<'_>) -> bool {
        ctx.view.redraw == Redraw::Again && self.resolved.is_some_and(|last| ctx.frame.wrapping_sub(last) == 1)
    }

    /// Keeps the motion of a frame that may be drawn again, and gives it to the one that shows the same moment. A window draws no
    /// frame twice and keeps none.
    fn keep_motion(&mut self, ctx: &mut FrameContext<'_>) {
        if ctx.view.redraw == Redraw::No {
            self.motion = None;
            return;
        }
        let now = &ctx.targets.motion.texture;
        let kept = self.motion.take().filter(|(kept, _)| kept.texture.size() == now.size());
        let again = ctx.view.redraw == Redraw::Again && kept.as_ref().is_some_and(|(_, last)| ctx.frame.wrapping_sub(*last) == 1);
        let kept = kept.map_or_else(
            || Target::new(ctx.gpu, "motion of a frame that may be drawn again", ctx.targets.size, 1, MOTION_FORMAT, TextureUsages::COPY_SRC | TextureUsages::COPY_DST),
            |(kept, _)| kept,
        );
        let [from, to] = if again { [&kept.texture, now] } else { [now, &kept.texture] };
        ctx.encoder.copy_texture_to_texture(from.as_image_copy(), to.as_image_copy(), from.size());
        self.motion = Some((kept, ctx.frame));
    }
}

struct Stage {
    layout: horizon_gpu::BindGroupLayout,
    pipeline: horizon_gpu::ComputePipeline,
}

impl Stage {
    /// `emptied` for one that counts on finding zeros in the memory of its groups. The others fill it before they read it.
    fn new(gpu: &Gpu, pass: &PassDesc, emptied: bool) -> Self {
        let device = &gpu.device;
        let layouts = pass.bind_group_layouts(device);
        let pipeline = device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
            label: Some(pass.entry),
            layout: Some(&pass.pipeline_layout(device, &layouts)),
            module: &crate::trial::our_module(device, pass.module()),
            entry_point: Some(pass.entry),
            compilation_options: horizon_gpu::PipelineCompilationOptions {
                zero_initialize_workgroup_memory: emptied,
                ..Default::default()
            },
            cache: horizon_graphics::pipeline_store::of(device).cache(),
        });
        let [layout] = layouts.try_into().expect("each pass has one group");
        Self { layout, pipeline }
    }

    /// Dispatches it over an image of `size`.
    fn run(&self, pass: &mut horizon_gpu::ComputePass<'_>, group: &horizon_gpu::BindGroup, size: [u32; 2]) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.dispatch_workgroups(size[0].div_ceil(8), size[1].div_ceil(8), 1);
    }
}

/// What draws over all of an image, such as a tone map over the layer.
fn draw_stage(gpu: &Gpu, pass: &PassDesc, target: horizon_gpu::ColorTargetState) -> (horizon_gpu::BindGroupLayout, horizon_gpu::RenderPipeline) {
    let device = &gpu.device;
    let (module, layouts) = (crate::trial::our_module(device, pass.module()), pass.bind_group_layouts(device));
    let draw = device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
        label: Some(pass.entry),
        layout: Some(&pass.pipeline_layout(device, &layouts)),
        vertex: horizon_gpu::VertexState {
            module: &module,
            entry_point: Some(pass.entry),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(horizon_gpu::FragmentState {
            module: &module,
            entry_point: Some(pass.also[0]),
            compilation_options: Default::default(),
            targets: &[Some(target)],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: horizon_graphics::pipeline_store::of(device).cache(),
    });
    let [layout] = layouts.try_into().expect("each pass has one group");
    (layout, draw)
}

fn draw_layer(ctx: &mut FrameContext<'_>, draw: &horizon_gpu::RenderPipeline, group: &horizon_gpu::BindGroup) {
    let mut pass = ctx.encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
        label: Some("tone map"),
        color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
            view: &ctx.targets.layer.view,
            depth_slice: None,
            resolve_target: None,
            ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::BLACK), store: horizon_gpu::StoreOp::Store },
        })],
        ..Default::default()
    });
    pass.set_pipeline(draw);
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..3, 0..1);
}

pub struct Post {
    /// The compute passes, in the order of [`PASSES`].
    stages: Vec<Stage>,
    draw_layout: horizon_gpu::BindGroupLayout,
    draw: horizon_gpu::RenderPipeline,
    sampler: horizon_gpu::Sampler,
    black: Target,
    /// In the order of [`PASSES`], from [`LENS_FIRST`] on.
    #[cfg(not(target_arch = "wasm32"))]
    ambient: Late<ambient::Ambient>,
    lens: Late<Vec<Stage>>,
    graded: Late<Box<Graded>>,
    shown: Late<Box<Shown>>,
    views: Vec<View>,
    clock: MonotonicClock,
}

impl Post {
    pub fn new(gpu: &Gpu) -> Self {
        let (draw_layout, draw) = draw_stage(gpu, &PASSES[DRAW], LAYER_FORMAT.into());
        Self {
            stages: at_once(DRAW, |at| Stage::new(gpu, &PASSES[at], at == COUNT)),
            draw_layout,
            draw,
            sampler: linear_sampler(gpu),
            black: Target::new(gpu, "no bloom", [1, 1], 1, HDR_FORMAT, TextureUsages::empty()),
            #[cfg(not(target_arch = "wasm32"))]
            ambient: Late::default(),
            lens: Late::default(),
            graded: Late::default(),
            shown: Late::default(),
            views: vec![],
            clock: MonotonicClock::new(),
        }
    }

    /// Makes ahead of the first frame what the look and the lens of this view need, and the unlit materials of the world.
    pub fn make(&mut self, gpu: &Gpu, world: &RenderWorld3D, view: &View3D, first: First) {
        #[cfg(not(target_arch = "wasm32"))]
        self.ambient.prepare(first.needs(gpu.caps.ray_queries && view.settings.gtao && view.settings.rays.occlusion), || {
            ambient::Ambient::new(gpu, self.stages[OCCLUSION].layout.clone())
        });
        self.shown.prepare(first.needs(shown::is_wanted(world)), || Box::new(Shown::new(gpu)));
        self.lens.prepare(first.needs(focuses(view) || blurs(view)), || lens::stages(gpu));
        self.graded.prepare(first.needs(graded::is_wanted(&view.settings)), || Box::new(Graded::new(gpu)));
    }

    pub fn is_making(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.ambient.is_making() { return true; }
        self.lens.is_making() || self.graded.is_making() || self.shown.is_making()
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
        if view.images.as_ref().is_none_or(|i| i.resolution != ctx.targets.resolution || i.settings != switches) {
            view.images = Some(Images::new(ctx.gpu, ctx.targets, switches, &self.sampler));
            (view.groups, view.resolved, view.closed) = (None, None, None);
        }
        if view.lens.fit(ctx.gpu, ctx.targets.resolution.output, focuses(ctx.view), blurs(ctx.view)) {
            view.groups = None;
        }
        if view.graded.is_some() && !graded::is_wanted(settings) {
            view.graded = None;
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
            let view = &mut self.views[ctx.view_index];
            view.groups = Some(groups);
            view.lens.forget_groups();
            view.shown = None;
            if let Some(graded) = &mut view.graded {
                graded.forget_groups();
            }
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
        view.cuts = ctx.view.cut || ctx.view.covered || ctx.targets.begins;
        let environment = ctx.environment();
        let [width,height] = ctx.targets.resolution.output;
        let shortest = width.min(height);
        let mut daylight = None;
        if settings.auto_exposure && settings.vegetation.is_some() && settings.landscape_light != crate::LandscapeLight::Basic
            && crate::trial::DAYLIGHT_METER.on()
        {
            // Clouds dim the sun in seen_environment already. Start with
            // the unattenuated light so the weather only enters once.
            daylight = daylight_meter(environment.sun_color, -environment.sun_direction[1], ctx.closed());
        }
        let keeps_history = if view.is_again(ctx) { view.went_on } else { view.goes_on && view.resolved.is_some_and(|f| ctx.frame.wrapping_sub(f) == 1) };
        view.went_on = keeps_history;
        let inputs = PostInputs {
            // While fog and the like come in one after the other the exposure stays, or it would go up and down with them.
            seconds: if ctx.gpu.start.lacks_pipelines() { 0.0 } else { ctx.view.seconds.unwrap_or((now - view.seconds) as f32).clamp(0.0, LONGEST) },
            bias: environment.exposure_bias,
            automatic: if daylight.is_some() { 2 } else { settings.auto_exposure.into() },
            cut: view.cuts.into(),
            keep_history: keeps_history.into(),
            stride: stride(shortest),
            threshold: settings.bloom_threshold.max(0.0),
            bloom_intensity: if switches[2] { settings.bloom_intensity / GLOW_IN_ALL } else { 0.0 },
            curve: curve(environment.tone_map) as u32,
            ev100: daylight.unwrap_or(settings.exposure_ev100),
            memory: settings.taa_memory.into(),
            ignored: settings.exposure_ignored.clamp(0.0, MOST_IGNORED),
            white: white::balance(settings.white_temperature, settings.white_tint)
                .to_cols_array_2d()
                .map(|[r, g, b]| [r, g, b, 0.0]),
            to_brighter: settings.exposure_to_brighter.max(0.0),
            to_darker: settings.exposure_to_darker.max(0.0),
            glow_taken: if switches[2] && GLOW_KEPT.on() { settings.bloom_intensity.min(1.0) } else { 0.0 },
            bolt: ctx.world.bolt.as_ref().is_some_and(|bolt| bolt.light > 0.0).into(),
            hair: ctx.targets.hair.unwrap_or_default(),
        };
        view.inputs.write(0, bytemuck::bytes_of(&inputs));
        (view.frame, view.seconds) = (Some(ctx.frame), now);
    }

    fn groups(&self, ctx: &FrameContext<'_>, made_for: [u64; 2]) -> Groups {
        use BindingResource::{Sampler, TextureView as Texture};
        let (gpu, targets, view) = (ctx.gpu, &*ctx.targets, &self.views[ctx.view_index]);
        let images = view.images.as_ref().expect("made just before");
        let make = |pass: usize, entries: &[(u32, BindingResource<'_>)]| {
            bind(gpu, PASSES[pass].entry, &self.stages[pass].layout, entries)
        };
        let (inputs, counted) = (view.inputs.binding(), view.counted.as_entire_binding());
        let histories = images.history.as_ref().map(|h| [&h[0].view, &h[1].view]);
        let picture = |at: usize| if at == HDR { Some(&targets.hdr.view) } else { images.picture(at).or(view.lens.picture(at)) };

        let given = view.occlusion_inputs.binding();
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
        let resolve = |histories: [&horizon_gpu::TextureView; 2]| {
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
                    (10, Texture(&targets.gb_params.view)),
                ];
                make(RESOLVE, &entries)
            };
            vec![one(0), one(1)]
        };
        let level = |pass: usize, source: &horizon_gpu::TextureView, written: &horizon_gpu::TextureView| {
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
        let glow = images.glow().unwrap_or(&self.black.view);
        let draw = |picture: &horizon_gpu::TextureView| {
            let entries = [
                (0, inputs.clone()),
                (1, counted.clone()),
                (2, Texture(picture)),
                (3, Texture(glow)),
                (4, Sampler(&self.sampler)),
            ];
            bind(gpu, "tone map", &self.draw_layout, &entries)
        };
        let count = |picture: &horizon_gpu::TextureView| {
            make(COUNT, &[(0, inputs.clone()), (1, counted.clone()), (2, Texture(picture)), (4, depth.clone())])
        };
        let places = [0, 1, HDR, FOCUSED, BLURRED];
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
        if view.lens.blurred == Some(frame) {
            BLURRED
        } else if view.lens.focused == Some(frame) {
            FOCUSED
        } else if view.resolved == Some(frame) {
            view.newest
        } else {
            HDR
        }
    }

    /// Leaves `ViewResources::occlusion`.
    pub(crate) fn gtao(&mut self, ctx: &mut FrameContext<'_>, #[cfg(not(target_arch = "wasm32"))] rays: &mut crate::rays::RayWorld) {
        self.prepare(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        let traced = self.ambient_ready(ctx, rays);
        #[cfg(target_arch = "wasm32")]
        let traced = false;
        let Some((view, images, groups)) = self.ready(ctx) else { return };
        let written = 1 - view.newest_closed;
        let (Some(occlusion), Some(first)) = (&images.occlusion, &groups.occlusion) else { return };
        let [smooth, spread] = &groups.smooth[written];
        // Without TAA there is no jitter that a mean could even out, and a picture is made of its own frame alone.
        let goes_on = view.traced_closed == traced && view.goes_on && view.closed.is_some_and(|f| ctx.frame.wrapping_sub(f) == 1);
        let keep = (goes_on && ctx.view.settings.taa).into();
        let inputs = GtaoInputs { keep, ..occlusion_inputs(ctx, OCCLUSION_RADIUS) };
        view.occlusion_inputs.write(0, bytemuck::bytes_of(&inputs));
        let pass = ctx.encoder.compute(if traced { "Ray-traced ambient occlusion" } else { "GTAO" });
        let half = [occlusion.raw.texture.width(), occlusion.raw.texture.height()];
        if traced {
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.ambient.made().expect("ready").dispatch(pass, first, half);
                rays.stats.occlusion = true;
            }
        } else {
            self.run(pass, OCCLUSION, first, half);
        }
        self.run(pass, OCCLUSION_SMOOTH, smooth, half);
        self.run(pass, OCCLUSION_SPREAD, spread, half);
        let view = &mut self.views[ctx.view_index];
        view.traced_closed = traced;
        (view.newest_closed, view.closed) = (written, Some(ctx.frame));
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn capture_guides(&mut self, ctx: &mut FrameContext<'_>, table: &horizon_gpu::TextureView) {
        self.prepare(ctx);
        if let Some(images) = &mut self.views[ctx.view_index].images
            && let Some(reconstruct) = &mut images.reconstruct
        {
            reconstruct.capture(ctx, table, &self.sampler);
        }
    }

    pub fn taa(&mut self, ctx: &mut FrameContext<'_>) {
        self.prepare(ctx);
        // The native resolver can redo a sample against an older history
        // image. A provider already consumed that sample, so a retry uses
        // the newly rendered (stationary) motion without a camera cut.
        if ctx.targets.resolution.native_taa() {
            self.views[ctx.view_index].keep_motion(ctx);
        }
        let Some((view, images, groups)) = self.ready(ctx) else { return };
        #[cfg(not(target_arch = "wasm32"))]
        if !ctx.targets.resolution.native_taa() && let Some(reconstruct) = &images.reconstruct {
            reconstruct.record(ctx, !view.went_on || view.cuts);
            let view = &mut self.views[ctx.view_index];
            (view.newest,view.resolved)=(0,Some(ctx.frame));
            return;
        }
        // One that takes the place of the last frame writes over what that one has left, and reads what was there before it.
        let written = if view.is_again(ctx) { view.newest } else { 1 - view.newest };
        let Some(group) = groups.resolve.get(written) else { return self.keep(ctx) };
        self.run(ctx.encoder.compute("TAA"), RESOLVE, group, ctx.targets.size);
        ctx.targets.last = images.history.as_ref().map(|h| (ctx.frame, h[written].view.clone()));
        #[cfg(not(target_arch = "wasm32"))]
        if let (Some(reconstruct), Some(history)) = (&images.reconstruct, &images.history) {
            reconstruct.after_taa(ctx, history, written);
        }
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
        let size = |level: usize| [0, 1].map(|axis| (ctx.targets.resolution.output[axis] >> (level + 1)).max(1));
        let pass = ctx.encoder.compute("bloom");
        self.run(pass, BLOOM_FIRST, first, size(0));
        for (level, group) in groups.bloom_down.iter().enumerate() {
            self.run(pass, BLOOM_DOWN, group, size(level + 1));
        }
        for (group, level) in groups.bloom_up.iter().zip((0..images.up.len()).rev()) {
            self.run(pass, BLOOM_UP, group, size(level));
        }
    }

    pub fn exposure(&mut self, ctx: &mut FrameContext<'_>) {
        self.prepare(ctx);
        let Some((view, _, groups)) = self.ready(ctx) else { return };
        if view.measured == Some(ctx.frame) {
            return;
        }
        let Some(count) = &groups.count[Self::picture(view, ctx.frame)] else { return };
        let pass = ctx.encoder.compute("exposure");
        if ctx.view.settings.auto_exposure {
            let [width, height] = if Self::picture(view, ctx.frame)==HDR {ctx.targets.size} else {ctx.targets.resolution.output};
            let stride = stride(width.min(height));
            self.run(pass, COUNT, count, [width.div_ceil(stride), height.div_ceil(stride)]);
        }
        self.run(pass, ADAPT, &groups.adapt, [1, 1]);
        self.views[ctx.view_index].measured = Some(ctx.frame);
    }

    /// Draws `ViewResources::layer`.
    pub fn tone_map(&mut self, ctx: &mut FrameContext<'_>) {
        self.prepare(ctx);
        if !graded::is_wanted(&ctx.view.settings) || !self.draw_graded(ctx) {
            let Some((view, _, groups)) = self.ready(ctx) else { return };
            let Some(group) = &groups.draw[Self::picture(view, ctx.frame)] else { return };
            draw_layer(ctx, &self.draw, group);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if ctx.targets.resolution.vibrance {
            let options = ctx.view.settings.enhancements;
            ctx.targets.vibrance = Some(ctx.encoder.dynamic_vibrance(horizon_gpu::DynamicVibranceFrame {
                frame: ctx.targets.video.0.unwrap_or(ctx.frame),
                view: ctx.view_index as u32,
                scene: &ctx.targets.layer.texture,
                intensity: options.vibrance.clamp(0.,1.),
                saturation_boost: options.saturation_boost.clamp(0.,1.),
            }));
        }
    }

    fn run(&self, pass: &mut horizon_gpu::ComputePass<'_>, stage: usize, group: &horizon_gpu::BindGroup, size: [u32; 2]) {
        self.stages[stage].run(pass, group, size);
    }
}

impl Images {
    fn new(gpu: &Gpu, targets:&crate::resources::ViewResources, settings: [bool; 3], sampler:&horizon_gpu::Sampler) -> Self {
        let resolution=targets.resolution;
        let size=targets.size;
        #[cfg(target_arch = "wasm32")]
        let _=sampler;
        let [gtao, taa, bloom] = settings;
        let target = |label: &str, size, format| Target::new(gpu, label, size, 1, format, TextureUsages::STORAGE_BINDING);
        let half = size.map(|v| v.div_ceil(2));
        let occlusion = gtao.then(|| Occlusion {
            raw: target("GTAO", half, CLOSED_FORMAT),
            surface: target("GTAO surfaces", half, SURFACE_FORMAT),
            kept: [(); 2].map(|_| target("GTAO over the frames", half, KEPT_FORMAT)),
            whole: target("occlusion", size, CLOSED_FORMAT),
        });
        let history = (taa && resolution.native_taa()).then(|| [(); 2].map(|_| target("TAA history", size, HDR_FORMAT)));
        #[cfg(not(target_arch = "wasm32"))]
        let reconstruct = (resolution.mode != crate::Reconstruction3D::Native)
            .then(|| Box::new(reconstruct::Reconstruct::new(gpu, targets, sampler, history.as_ref())));
        let first = resolution.output.map(|v| (v / 2).max(1));
        let levels = if bloom { BLOOM_LEVELS.min(first[0].max(first[1]).ilog2() + 1) } else { 0 };
        let pyramid = |label: &str, levels: u32| -> Vec<horizon_gpu::TextureView> {
            if levels == 0 {
                return vec![];
            }
            let whole = Target::new(gpu, label, first, levels, HDR_FORMAT, TextureUsages::STORAGE_BINDING);
            let level = |base_mip_level| horizon_gpu::TextureViewDescriptor {
                label: Some(label),
                base_mip_level,
                mip_level_count: Some(1),
                ..Default::default()
            };
            (0..levels).map(|mip| whole.texture.create_view(&level(mip))).collect()
        };
        let (down, up) = (pyramid("bloom down", levels), pyramid("bloom up", levels.saturating_sub(1)));
        Self { resolution, settings, occlusion, history, kept: None, down, up,
            #[cfg(not(target_arch = "wasm32"))]
            reconstruct,
        }
    }

    /// The history at this place.
    fn picture(&self, at: usize) -> Option<&horizon_gpu::TextureView> {
        #[cfg(not(target_arch = "wasm32"))]
        if at < 2 && let Some(r) = &self.reconstruct {return Some(&r.output.view);}
        Some(&self.history.as_ref()?.get(at)?.view)
    }
    /// The glow of all sizes together.
    fn glow(&self) -> Option<&horizon_gpu::TextureView> {
        self.up.first().or(self.down.first())
    }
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

/// `GpuEnvironment::tone_map` numbers the curves another way than `ToneMap`.
fn curve(tone_map: u32) -> ToneMap {
    match tone_map {
        TONE_NONE => ToneMap::None,
        TONE_ACES => ToneMap::Aces,
        TONE_REINHARD => ToneMap::Reinhard,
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
        ray_reach: ctx.view.settings.rays.reach(),
    }
}

