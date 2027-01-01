//! Screen-space reflections (plan section 7.4). Rays go over the depth image, see `trace.wgsl`, and find their light in the
//! picture of the frame before. What they don't find comes from the boxes with a picture of their own, see [`boxes`], and
//! then from the light probes and the sky, which lighting mixes in.
//!
//! Glass follows rays of its own in the same pyramid of depths, over the picture of its own frame.

mod boxes;
mod turns;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub(crate) use self::boxes::{LOOKUP, bindings, entries};
pub use self::boxes::{Shown, draw_boxes};

use horizon_nanite::gpu::GpuView;
use horizon_gpu::{BindingResource, ShaderStages, StorageTextureAccess, TextureUsages, TextureViewDimension};

use crate::api::{RenderWorld3D, View3D};
use crate::at_once::{at_once, join};
use crate::capture::view_slots;
use crate::frame::FrameContext;
use crate::late::{First, Late};
use crate::pass::*;
use crate::resources::{Gpu, HDR_FORMAT, HZB_FORMAT, Target};
use crate::shaders::{COMMON, KEPT, REFLECT};
use crate::sky::atmosphere::linear_sampler;
use crate::sky::{bind, filtering, texture_smooth};
use crate::view::hzb_size;

/// Following a ray over the screen, for every pass that declares what it needs.
pub const TRACE: &str = include_str!("trace.wgsl");
/// The pyramid of depths that they go through.
const NEAR: &str = include_str!("near.wgsl");

const C: ShaderStages = ShaderStages::COMPUTE;
const FLAT: TextureViewDimension = TextureViewDimension::D2;
/// Levels of the last frame's picture, from half its size on.
const LEVELS: u32 = 5;

// The portable pipeline needs no ray resources. The native variant
// substitutes a world-space continuation at the same point, before probes.
const SCREEN_ONLY: &str = "
fn store_reflection(pixel: vec2<u32>, light: vec4<f32>) { textureStore(reflections, pixel, light); }
fn continue_reflection(light: vec4<f32>, p: vec3<f32>, n: vec3<f32>, way: vec3<f32>, roughness: f32) -> vec4<f32> { return light; }";
#[cfg(not(target_arch = "wasm32"))]
mod hardware;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) const NATIVE_PASSES: &[&PassDesc] = &[&hardware::PASS, &hardware::FILTER];

const FIRST: usize = 0;
const NEXT: usize = 1;
const BLUR: usize = 2;
const REFLECTED: usize = 3;
const IN_TURNS: usize = 7;
const SOFTEN: usize = 8;

/// How many levels of the pyramid a dispatch makes.
const LEVELS_AT_ONCE: usize = 4;
const fn near_level(binding: u32) -> horizon_gpu::BindGroupLayoutEntry {
    storage_texture(binding, C, StorageTextureAccess::WriteOnly, HZB_FORMAT)
}

/// What a pass that follows the rays reads and writes.
const REFLECTED_GROUP: &[horizon_gpu::BindGroupLayoutEntry] = &[
    uniform::<GpuView>(0, C),
    texture_depth(1, C),
    texture_load(2, C),
    texture_uint(4, C),
    texture_load(5, C),
    texture_uint(6, C),
    texture_smooth(7, C, FLAT),
    texture_smooth(8, C, FLAT),
    filtering(9, C),
    storage_texture(10, C, StorageTextureAccess::WriteOnly, HDR_FORMAT),
    texture_smooth(11, C, FLAT),
    texture_load(12, C),
    texture_load(13, C),
    storage_texture(14, C, StorageTextureAccess::WriteOnly, HDR_FORMAT),
    bindings()[0],
    bindings()[1],
];

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_near_first",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 0,
        shader: &[NEAR],
        groups: &[&[texture_depth(0, C), near_level(2), near_level(3), near_level(4), near_level(5)]],
    },
    PassDesc {
        entry: "cs_near_next",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 0,
        shader: &[NEAR],
        groups: &[&[texture_load(1, C), near_level(2), near_level(3), near_level(4), near_level(5)]],
    },
    crate::glass::BLUR,
    PassDesc {
        entry: "cs_reflect",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 0,
        shader: &[COMMON, TRACE, LOOKUP, REFLECT, SCREEN_ONLY],
        groups: &[REFLECTED_GROUP],
    },
    boxes::PASSES[0],
    boxes::PASSES[1],
    boxes::PASSES[2],
    // This one only with `trial::REFLECT_TURNS`.
    PassDesc {
        entry: "cs_reflect_turns",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 0,
        shader: &[COMMON, TRACE, LOOKUP, REFLECT, SCREEN_ONLY, KEPT, include_str!("turns.wgsl")],
        groups: &[REFLECTED_GROUP, turns::HISTORY],
    },
    // This one only with `trial::SOFT_REFLECTIONS`.
    PassDesc {
        entry: "cs_soften",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 0,
        shader: &[COMMON, include_str!("soften.wgsl")],
        groups: &[&[
            uniform::<GpuView>(0, C),
            texture_depth(1, C),
            texture_uint(2, C),
            texture_load(3, C),
            texture_load(4, C),
            texture_smooth(5, C, FLAT),
            filtering(6, C),
            storage_texture(7, C, StorageTextureAccess::WriteOnly, HDR_FORMAT),
        ]],
    },
];

struct Stage {
    layout: horizon_gpu::BindGroupLayout,
    pipeline: horizon_gpu::ComputePipeline,
}

/// The pass in which pixels take turns, and the layout of its second group.
struct TurnStage {
    history: horizon_gpu::BindGroupLayout,
    pipeline: horizon_gpu::ComputePipeline,
}

/// Made with the first view that mirrors anything.
struct Kit {
    stages: Vec<Stage>,
    /// Made with the first view that takes turns.
    in_turns: Option<TurnStage>,
    /// Made with the first view that softens the edges.
    soften: Option<Stage>,
    sampler: horizon_gpu::Sampler,
    /// Stands for the last picture where there is none.
    black: horizon_gpu::TextureView,
}

/// The pyramid, with a group for every four levels and what the screen covers of the first of them.
struct Near {
    made_for: u64,
    texture: horizon_gpu::Texture,
    view: horizon_gpu::TextureView,
    steps: Vec<(horizon_gpu::BindGroup, [u32; 2])>,
}

struct Mirrored {
    /// Its view has the first level only. The others are for the picture behind the glass, which comes here later in the frame.
    target: Target,
    /// The first level of the pyramid as it was in the last frame.
    near: Target,
    smaller: Target,
    /// `spreads` of reflect.wgsl.
    spreads: Target,
    /// What the rays found, before `cs_soften` leaves it in `target`.
    sharp: Option<(Target, horizon_gpu::BindGroup)>,
}

/// What reads one picture of the last frame. TAA has two, which take turns.
struct Last {
    view: horizon_gpu::TextureView,
    blurs: Vec<(horizon_gpu::BindGroup, [u32; 2])>,
    /// For each of `ViewResources::indirect`.
    reflect: [horizon_gpu::BindGroup; 2],
}

#[derive(Default)]
struct ViewState {
    near: Option<Near>,
    mirrored: Option<Mirrored>,
    lasts: Vec<Last>,
    /// With rays over the screen, and not only with boxes.
    rays: bool,
    turns: Option<turns::Turns>,
    #[cfg(not(target_arch = "wasm32"))]
    hardware: Option<hardware::Resources>,
}

#[derive(Default)]
pub struct Probe {
    boxes: boxes::Boxes,
    kit: Late<Kit>,
    #[cfg(not(target_arch = "wasm32"))]
    hardware: Late<hardware::Program>,
    views: Vec<ViewState>,
}

fn compile(gpu: &Gpu, pass: &PassDesc, layouts: &[horizon_gpu::BindGroupLayout]) -> horizon_gpu::ComputePipeline {
    let source = horizon_gpu::ShaderSource::Wgsl(pass.source().into());
    let module = crate::trial::our_module(&gpu.device, horizon_gpu::ShaderModuleDescriptor { label: Some(pass.entry), source });
    gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
        label: Some(pass.entry),
        layout: Some(&pass.pipeline_layout(&gpu.device, layouts)),
        module: &module,
        entry_point: Some(pass.entry),
        // A tile writes its shared memory before it reads it.
        compilation_options: horizon_gpu::PipelineCompilationOptions { zero_initialize_workgroup_memory: false, ..Default::default() },
        cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
    })
}

impl Kit {
    fn new(gpu: &Gpu) -> Self {
        let stage = |pass: &PassDesc| {
            let layouts = pass.bind_group_layouts(&gpu.device);
            let pipeline = compile(gpu, pass, &layouts);
            let [layout] = layouts.try_into().expect("each pass has one group");
            Stage { layout, pipeline }
        };
        let black = Target::new(gpu, "no last picture", [1; 2], 1, HDR_FORMAT, TextureUsages::empty()).view;
        Self { stages: at_once(REFLECTED + 1, |at| stage(&PASSES[at])), sampler: linear_sampler(gpu), black, in_turns: None, soften: None }
    }

    /// The pass in which pixels take turns. It has the first group of the one in which they don't.
    fn in_turns(&mut self, gpu: &Gpu) -> &TurnStage {
        let Self { stages, in_turns, .. } = self;
        in_turns.get_or_insert_with(|| {
            let pass = &PASSES[IN_TURNS];
            let layouts = [stages[REFLECTED].layout.clone(), pass.bind_group_layouts(&gpu.device).remove(1)];
            let pipeline = compile(gpu, pass, &layouts);
            let [_, history] = layouts;
            TurnStage { history, pipeline }
        })
    }

    /// What the rays leave their light in while the edges are softened, and what `cs_soften` reads.
    fn sharp(&mut self, ctx: &FrameContext<'_>, target: &horizon_gpu::TextureView, spreads: &horizon_gpu::TextureView) -> (Target, horizon_gpu::BindGroup) {
        use BindingResource::{Sampler, TextureView};
        let pass = &PASSES[SOFTEN];
        let stage = self.soften.get_or_insert_with(|| {
            let layouts = pass.bind_group_layouts(&ctx.gpu.device);
            let pipeline = compile(ctx.gpu, pass, &layouts);
            let [layout] = layouts.try_into().expect("the pass has one group");
            Stage { layout, pipeline }
        });
        let sharp = Target::new(ctx.gpu, "reflections with sharp edges", ctx.targets.size, 1, HDR_FORMAT, TextureUsages::STORAGE_BINDING);
        let group = bind(ctx.gpu, pass.entry, &stage.layout, &[
            (0, ctx.targets.uniform.as_entire_binding()),
            (1, TextureView(&ctx.targets.depth.view)),
            (2, TextureView(&ctx.targets.gb_normal.view)),
            (3, TextureView(&ctx.targets.gb_params.view)),
            (4, TextureView(&sharp.view)),
            (5, TextureView(spreads)),
            (6, Sampler(&self.sampler)),
            (7, TextureView(target)),
        ]);
        (sharp, group)
    }

    fn group(&self, gpu: &Gpu, stage: usize, entries: &[(u32, BindingResource<'_>)]) -> horizon_gpu::BindGroup {
        bind(gpu, PASSES[stage].entry, &self.stages[stage].layout, entries)
    }

    fn near(&self, ctx: &FrameContext<'_>, made_for: u64) -> Near {
        use BindingResource::TextureView;
        let (size, mips) = hzb_size(ctx.targets.size);
        let target = Target::new(ctx.gpu, "nearest depths", size, mips, HZB_FORMAT, TextureUsages::STORAGE_BINDING);
        let views: Vec<_> = (0..mips).map(|mip| level(&target.texture, mip)).collect();
        // They stand in for levels after the last one. Each binding needs a texture of its own.
        let spare = Target::new(ctx.gpu, "no nearest depth", [4, 4], 3, HZB_FORMAT, TextureUsages::STORAGE_BINDING).texture;
        let spare = [0, 1, 2].map(|mip| level(&spare, mip));
        let steps = views.chunks(LEVELS_AT_ONCE).enumerate().map(|(step, made)| {
            let mip = step * LEVELS_AT_ONCE;
            let (stage, input) = match mip.checked_sub(1) {
                None => (FIRST, (0, TextureView(&ctx.targets.depth.view))),
                Some(before) => (NEXT, (1, TextureView(&views[before]))),
            };
            let outputs = (2..).zip(made.iter().chain(&spare).take(LEVELS_AT_ONCE).map(TextureView));
            let entries: Vec<_> = std::iter::once(input).chain(outputs).collect();
            (self.group(ctx.gpu, stage, &entries), ctx.targets.size.map(|v| v.div_ceil(2 << mip)))
        });
        let steps = steps.collect();
        Near { made_for, texture: target.texture, view: target.view, steps }
    }

    fn last(&self, ctx: &FrameContext<'_>, near: &Near, mirrored: &Mirrored, last: &horizon_gpu::TextureView) -> Last {
        use BindingResource::{Sampler, TextureView};
        let texture = &mirrored.smaller.texture;
        let views: Vec<_> = (0..texture.mip_level_count()).map(|mip| level(texture, mip)).collect();
        let has_any = *last != self.black;
        let blurs = views.iter().enumerate().filter(|_| has_any).map(|(mip, view)| {
            let larger = if mip == 0 { last } else { &views[mip - 1] };
            let entries = [(0, TextureView(larger)), (1, TextureView(view)), (2, Sampler(&self.sampler))];
            (self.group(ctx.gpu, BLUR, &entries), [texture.width(), texture.height()].map(|v| (v >> mip).max(1)))
        });
        let targets = &*ctx.targets;
        let [boxes, images] = entries(&targets.boxes);
        let reflect = targets.indirect.each_ref().map(|indirect| self.group(ctx.gpu, REFLECTED, &[
            (0, targets.uniform.as_entire_binding()),
            (1, TextureView(&targets.depth.view)),
            (2, TextureView(&near.view)),
            (4, TextureView(&targets.gb_normal.view)),
            (5, TextureView(&targets.gb_params.view)),
            (6, TextureView(&targets.motion.view)),
            (7, TextureView(last)),
            (8, TextureView(&mirrored.smaller.view)),
            (9, Sampler(&self.sampler)),
            (10, TextureView(mirrored.sharp.as_ref().map_or(&mirrored.target.view, |(sharp, _)| &sharp.view))),
            (11, TextureView(&targets.occlusion)),
            (12, TextureView(&mirrored.near.view)),
            (13, TextureView(indirect)),
            (14, TextureView(&mirrored.spreads.view)),
            boxes.clone(),
            images.clone(),
        ]));
        Last { view: last.clone(), blurs: blurs.collect(), reflect }
    }

    fn run(&self, pass: &mut horizon_gpu::ComputePass<'_>, stage: usize, group: &horizon_gpu::BindGroup, [width, height]: [u32; 2]) {
        pass.set_pipeline(&self.stages[stage].pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
    }
}

fn level(texture: &horizon_gpu::Texture, mip: u32) -> horizon_gpu::TextureView {
    texture.create_view(&horizon_gpu::TextureViewDescriptor { base_mip_level: mip, mip_level_count: Some(1), ..Default::default() })
}

impl Probe {
    pub fn new(_gpu: &Gpu) -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            hardware: Late::beside(true),
            ..Self::default()
        }
    }

    /// The pipelines, ahead of the first frame, if it has reflections or `always`, and those of the boxes if there are any.
    pub fn make(&mut self, gpu: &Gpu, world: &RenderWorld3D, view: &View3D, first: First) {
        let Self { boxes, kit, .. } = self;
        let rays = || kit.prepare(first.needs_or_may(view.settings.reflections), || Kit::new(gpu));
        join(rays, || boxes.make(gpu, world, first));
    }

    /// For a later scene, see [`Late::ahead`].
    pub fn ahead(&mut self, gpu: &Gpu) {
        self.kit.ahead(gpu, Kit::new);
    }

    /// Makes the pipelines again from new shaders. The pictures of the boxes stay.
    pub(crate) fn renew(&mut self) {
        self.kit = Late::default();
        #[cfg(not(target_arch = "wasm32"))]
        { self.hardware = Late::beside(true); }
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
        #[cfg(not(target_arch = "wasm32"))]
        if self.hardware.is_making() { return true; }
        self.kit.is_making() || self.boxes.is_making()
    }

    /// The next world is another one.
    pub fn forget(&mut self) {
        self.boxes.forget();
    }

    /// Reflection probes that wait for a picture.
    pub fn left(&self) -> u32 {
        self.boxes.left()
    }

    /// Leaves `ViewResources::reflections`, and `ViewResources::nearest` for the glass.
    pub(crate) fn record(&mut self, ctx: &mut FrameContext<'_>,
        #[cfg(not(target_arch = "wasm32"))] world: &mut crate::rays::RayWorld,
    ) {
        self.views.resize_with(view_slots(ctx), ViewState::default);
        let state = &mut self.views[ctx.view_index];
        if !ctx.targets.capture && !self.boxes.fits(&ctx.targets.boxes) {
            ctx.targets.boxes = self.boxes.shown(ctx.gpu);
            ctx.targets.changed();
        }
        let boxes = if ctx.targets.capture { 0 } else { self.boxes.show(&ctx.targets.boxes, ctx.view.camera.position) };
        let rays = ctx.view.settings.reflections;
        #[cfg(not(target_arch = "wasm32"))]
        { ctx.targets.specular_hit = None; }
        if !rays && boxes == 0 || ctx.targets.capture {
            // Lighting and glass take a single texel for no reflections.
            if state.near.take().is_some() {
                *state = ViewState::default();
                let none = |format| Target::new(ctx.gpu, "no reflections", [1; 2], 1, format, TextureUsages::empty()).view;
                (ctx.targets.reflections, ctx.targets.nearest) = (none(HDR_FORMAT), none(HZB_FORMAT));
                ctx.targets.changed();
            }
            return;
        }
        let Some(kit) = self.kit.get(ctx.gpu, Kit::new) else { return };
        let behind = crate::glass::levels_behind(ctx);
        let lacks_levels = state.mirrored.as_ref().is_some_and(|mirrored| mirrored.target.texture.mip_level_count() < behind);
        // What this makes itself changes the generation too, so it is looked at first and noted last.
        if state.rays != rays || lacks_levels || state.near.as_ref().is_none_or(|near| near.made_for != ctx.targets.generation()) {
            *state = ViewState { rays, ..Default::default() };
            let mut near = kit.near(ctx, 0);
            let size = ctx.targets.size;
            let half = size.map(|v| v.div_ceil(2));
            let levels = LEVELS.min(half[0].max(half[1]).ilog2() + 1);
            let near_size = if rays { size.map(|v| v.div_ceil(2)) } else { [1; 2] };
            let usage = TextureUsages::STORAGE_BINDING | TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_DST;
            let mut target = Target::new(ctx.gpu, "reflections", size, behind, HDR_FORMAT, usage);
            target.view = level(&target.texture, 0);
            let tiles = size.map(|v| v.div_ceil(8));
            let spreads = Target::new(ctx.gpu, "spread of reflections", tiles, 1, HDR_FORMAT, TextureUsages::STORAGE_BINDING);
            let softens = rays && !ctx.targets.resolution.guided() && crate::trial::SOFT_REFLECTIONS.on() && !crate::trial::ROUGH_HALF.on() && !turns::Turns::wanted(ctx);
            let sharp = softens.then(|| kit.sharp(ctx, &target.view, &spreads.view));
            let mirrored = Mirrored {
                near: Target::new(ctx.gpu, "nearest depths of the last frame", near_size, 1, HZB_FORMAT, TextureUsages::COPY_DST),
                target,
                smaller: Target::new(ctx.gpu, "last picture, smaller", half, levels, HDR_FORMAT, TextureUsages::STORAGE_BINDING),
                spreads,
                sharp,
            };
            // Glass follows rays of its own wherever this has more than a texel.
            let none = || Target::new(ctx.gpu, "no nearest depths", [1; 2], 1, HZB_FORMAT, TextureUsages::empty()).view;
            ctx.targets.nearest = if rays { near.view.clone() } else { none() };
            ctx.targets.reflections = mirrored.target.view.clone();
            ctx.targets.changed();
            near.made_for = ctx.targets.generation();
            (state.near, state.mirrored) = (Some(near), Some(mirrored));
        }
        let (Some(near), Some(mirrored)) = (&state.near, &state.mirrored) else { return };

        #[cfg(not(target_arch = "wasm32"))]
        let traced = hardware::prepare(ctx, world, &mut self.hardware, &mut state.hardware, &kit.stages[REFLECTED].layout);
        #[cfg(not(target_arch = "wasm32"))]
        let can_trace = traced.is_some();
        #[cfg(target_arch = "wasm32")]
        let can_trace = false;
        // The picture of another place, or of long ago, would be mirrored where it never was.
        let last = ctx.targets.last.as_ref().filter(|(frame, _)| rays && ctx.frame.wrapping_sub(*frame) == 1 && !ctx.view.cut);
        let last = last.map(|(_, view)| view.clone()).or_else(|| (boxes > 0 || can_trace).then(|| kit.black.clone()));
        if let Some(view) = &last
            && !state.lasts.iter().any(|l| l.view == *view)
        {
            state.lasts.truncate(1);
            state.lasts.insert(0, kit.last(ctx, near, mirrored, view));
        }
        let last = last.and_then(|view| state.lasts.iter().find(|l| l.view == view));
        if last.is_none() {
            let clear = horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT), store: horizon_gpu::StoreOp::Store };
            ctx.encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some("no reflections yet"),
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view: &mirrored.target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: clear,
                })],
                ..Default::default()
            });
        }
        let pass = ctx.encoder.compute("reflections");
        // Each step of the two chains waits for the one before it in its own chain, and never for the other chain.
        let depths = near.steps.iter().enumerate().filter(|_| rays);
        let depths = depths.map(|(step, made)| (step, if step == 0 { FIRST } else { NEXT }, made));
        let pictures = last.iter().flat_map(|last| &last.blurs).enumerate().map(|(step, made)| (step, BLUR, made));
        let mut both: Vec<_> = depths.chain(pictures).collect();
        if crate::trial::CHAINS_BY_TURNS.on() {
            both.sort_by_key(|(step, ..)| *step);
        }
        for (_, stage, (group, size)) in both {
            kit.run(pass, stage, group, *size);
        }
        ctx.part("reflections: smaller pictures");
        if can_trace || !turns::Turns::wanted(ctx) {
            state.turns = None;
            ctx.targets.waits.followed = None;
        }
        if let Some(last) = last {
            let group = &last.reflect[ctx.targets.indirect_now];
            if !can_trace && turns::Turns::wanted(ctx) {
                let stage = kit.in_turns(ctx.gpu);
                let turns = state.turns.get_or_insert_with(|| turns::Turns::new(ctx.gpu, &stage.history, ctx.targets.size));
                turns.run(ctx, &stage.pipeline, group, &mirrored.target.texture);
            } else {
                let pass = ctx.encoder.compute("reflections");
                #[cfg(not(target_arch = "wasm32"))]
                if let Some((program, resources)) = traced {
                    resources.dispatch(program, pass, group, ctx.targets.size);
                    ctx.targets.specular_hit = Some(resources.distance.clone());
                    world.stats.reflections = true;
                }
                if !can_trace {
                    kit.run(pass, REFLECTED, group, ctx.targets.size);
                }
                if !can_trace && let (Some((_, group)), Some(stage)) = (&mirrored.sharp, &kit.soften) {
                    let [width, height] = ctx.targets.size;
                    pass.set_pipeline(&stage.pipeline);
                    pass.set_bind_group(0, group, &[]);
                    pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
                }
            }
        }
        if rays {
            let size = mirrored.near.texture.size();
            ctx.encoder.copy_texture_to_texture(near.texture.as_image_copy(), mirrored.near.texture.as_image_copy(), size);
        }
        ctx.part("reflections: rays");
    }
}
