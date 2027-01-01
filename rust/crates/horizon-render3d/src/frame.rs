//! The order of one view (plan section 2.1). Frozen: a slot fills the methods called here and never
//! changes the order.

use horizon_core::diagnostics::SlowRender;
use horizon_nanite::gpu::GpuEnvironment;

use crate::at_once::{Movable, join};
pub use crate::commands::Commands;
use crate::inputs::Input;
use crate::pass::PassDesc;
use crate::resources::{Gpu, SceneResources, ViewResources};
use crate::{HardwareRaster, LightShares, RenderWorld3D, Settings3D, SoftwareRaster, View3D};
use crate::{cull, debug, fog, gi, glass, grass, hair, light, material, particles, post, probe, raster, shadow, sky, stream, tracks, water};

/// The two occlusion passes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Occlusion {
    /// What was visible in the last frame.
    First = 0,
    /// What the first pass took for hidden.
    Second = 1,
}

/// The steps of `cs_make_args`, by the number the shader knows them by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArgsStep {
    FirstNodes = 0,
    FirstClusters = 1,
    SecondInstances = 2,
    SecondNodes = 3,
    SecondClusters = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    /// Pages that arrived, before anything reads them.
    StreamUpload,
    /// Presses into the grass and the snow, before anything reads it. Only in the first view.
    Tracks,
    /// Clears the counters and copies the argument templates.
    ResetArguments,
    InstanceCull(Occlusion),
    /// A dispatch for every two levels of the deepest mesh.
    NodeCull(Occlusion),
    MakeArgs(ArgsStep),
    ClusterCull(Occlusion),
    /// Task and mesh shaders, or vertex pulling. The first pass clears the targets.
    HardwareRaster(Occlusion),
    SoftwareRaster(Occlusion),
    MergeSoftware(Occlusion),
    Hzb(Occlusion),
    ShadowPages,
    LightMasks,
    Classify,
    Shade,
    Motion,
    /// Over what the steps before it have left, as grass is in no visibility buffer.
    Grass,
    /// Strands of hair, straight into the G-buffer too.
    Hair,
    Gtao,
    Gi,
    Reflections,
    Lighting,
    Sky,
    /// The light of materials that look the same by day and at night. Only in a world that has some.
    Unlit,
    Fog,
    /// Lakes and pools, over the picture with everything opaque.
    Water,
    Glass,
    /// Moves them as well, in the first view.
    Particles,
    Taa,
    /// Depth of field, over what TAA has made calm. Only in views whose lens has it.
    Focus,
    /// The same for what moves.
    MotionBlur,
    Bloom,
    Exposure,
    ToneMap,
    /// Draws over the layer when a visualiser is on.
    Debug,
    /// Copies counters and page requests to where the CPU reads them a few frames later.
    ReadBack,
}

use ArgsStep::*;
use Occlusion::{First, Second};
use Step::*;

/// Everything a view records, in order.
pub const FRAME: &[Step] = &[
    StreamUpload,
    Tracks,
    ResetArguments,
    InstanceCull(First),
    NodeCull(First),
    MakeArgs(FirstNodes),
    ClusterCull(First),
    MakeArgs(FirstClusters),
    HardwareRaster(First),
    SoftwareRaster(First),
    MergeSoftware(First),
    Hzb(First),
    InstanceCull(Second),
    MakeArgs(SecondInstances),
    NodeCull(Second),
    MakeArgs(SecondNodes),
    ClusterCull(Second),
    MakeArgs(SecondClusters),
    HardwareRaster(Second),
    SoftwareRaster(Second),
    MergeSoftware(Second),
    Hzb(Second),
    ShadowPages,
    LightMasks,
    Classify,
    Shade,
    Motion,
    Grass,
    Hair,
    Gtao,
    Gi,
    Reflections,
    Lighting,
    Sky,
    Unlit,
    Fog,
    Water,
    Glass,
    Particles,
    Taa,
    Focus,
    MotionBlur,
    Bloom,
    Exposure,
    ToneMap,
    Debug,
    ReadBack,
];

impl Step {
    /// For debug groups and [`Stats3D::gpu_ms`](crate::Stats3D::gpu_ms).
    pub fn name(self) -> &'static str {
        match self {
            StreamUpload => "stream upload",
            Tracks => "tracks",
            ResetArguments => "reset arguments",
            InstanceCull(First) => "instance cull 1",
            InstanceCull(Second) => "instance cull 2",
            NodeCull(First) => "node cull 1",
            NodeCull(Second) => "node cull 2",
            MakeArgs(FirstNodes) => "args after nodes 1",
            MakeArgs(FirstClusters) => "args after clusters 1",
            MakeArgs(SecondInstances) => "args after instances 2",
            MakeArgs(SecondNodes) => "args after nodes 2",
            MakeArgs(SecondClusters) => "args after clusters 2",
            ClusterCull(First) => "cluster cull 1",
            ClusterCull(Second) => "cluster cull 2",
            HardwareRaster(First) => "hardware raster 1",
            HardwareRaster(Second) => "hardware raster 2",
            SoftwareRaster(First) => "software raster 1",
            SoftwareRaster(Second) => "software raster 2",
            MergeSoftware(First) => "software merge 1",
            MergeSoftware(Second) => "software merge 2",
            Hzb(First) => "hzb 1",
            Hzb(Second) => "hzb 2",
            ShadowPages => "shadow pages",
            LightMasks => "light masks",
            Classify => "classify",
            Shade => "shade",
            Motion => "motion",
            Grass => "grass",
            Hair => "hair",
            Gtao => "gtao",
            Gi => "gi",
            Reflections => "reflections",
            Lighting => "lighting",
            Sky => "sky",
            Unlit => "unlit colours",
            Fog => "fog",
            Water => "water",
            Glass => "glass",
            Particles => "particles",
            Taa => "taa",
            Focus => "depth of field",
            MotionBlur => "motion blur",
            Bloom => "bloom",
            Exposure => "exposure",
            ToneMap => "tone map",
            Debug => "debug",
            ReadBack => "read back",
        }
    }
}

/// All a step may use.
pub struct FrameContext<'a> {
    pub gpu: &'a Gpu,
    pub encoder: Commands<'a>,
    pub scene: &'a mut SceneResources,
    /// The resources of the view being drawn.
    pub targets: &'a mut ViewResources,
    pub world: &'a RenderWorld3D,
    pub view: &'a View3D,
    /// The view's place in `RenderWorld3D::views`. History a folder keeps is kept a view.
    pub view_index: usize,
    /// Counts up with every encoded frame.
    pub frame: u32,
    /// Node levels to record: those of the deepest mesh that is loaded.
    pub bvh_levels: u32,
    pub hardware: HardwareRaster,
    pub software: SoftwareRaster,
}

impl FrameContext<'_> {
    pub fn environment(&self) -> &GpuEnvironment {
        self.targets.environment.as_ref().unwrap_or(&self.world.environment)
    }
    /// How much of its light the world gives now. The faces of the light probes are lit with all of it.
    pub fn shares(&self) -> &LightShares {
        if self.targets.environment.is_some() { &LightShares::ALL } else { &self.world.shares }
    }
    /// How closed clouds have the sky, from 0 to 1. The light probes know of none.
    pub fn closed(&self) -> f32 {
        if self.targets.environment.is_some() { 0.0 } else { self.world.clouds.closed() }
    }
    /// The surroundings as the shaders see them, with the light that is left of them.
    pub fn seen_environment(&self) -> GpuEnvironment {
        self.shares().on(self.environment())
    }

    /// Ends a piece of the step that is being recorded, which began where the last one ended. `name` begins with that of the step
    /// and a colon.
    pub fn part(&mut self, name: &'static str) {
        if let Some(parts) = &mut self.targets.parts {
            parts.end(&mut self.encoder, name);
        }
    }

    /// Fills the beginning of a buffer that is another one in each view. The faces of a cube share a submission, and all that
    /// `Queue::write_buffer` writes is there before the first of them. So they get it from a belt, in the order of the commands.
    pub fn write(&mut self, buffer: &horizon_gpu::Buffer, bytes: &[u8]) {
        match &mut self.targets.belt {
            Some(belt) => crate::inputs::put(belt, &mut self.encoder, buffer, 0, bytes),
            None => self.gpu.queue.write_buffer(buffer, 0, bytes),
        }
    }

    /// The same for one of the inputs that share a buffer.
    pub(crate) fn give(&mut self, input: &Input, bytes: &[u8]) {
        match &mut self.targets.belt {
            Some(belt) => input.write_now(belt, &mut self.encoder, bytes),
            None => input.write(0, bytes),
        }
    }
}

/// The state of every folder: pipelines, bind groups, history.
pub struct Passes {
    pub stream: stream::Stream,
    pub cull: cull::Cull,
    pub raster: raster::Raster,
    pub shadow: shadow::Shadow,
    pub light: light::Light,
    pub material: material::Material,
    pub post: post::Post,
    pub gi: gi::Gi,
    pub probe: probe::Probe,
    pub sky: sky::Sky,
    pub fog: fog::Fog,
    pub water: Box<water::Lakes>,
    pub glass: glass::Glass,
    pub grass: grass::Grass,
    pub strands: hair::Strands,
    pub tracks: Box<tracks::Tracks>,
    pub particles: particles::Particles,
    pub debug: debug::Debug,
    drawings: crate::debug_draw::Pass,
    /// Of the shaders of [`RENEWED`], for `renew`.
    prints: [u64; RENEWED.len()],
    /// The same of all other passes, see [`is_outdated`](Passes::is_outdated).
    fixed: u64,
}
/// The passes that take new shaders while the program runs, in the order in which [`Passes::renew`] knows them.
const RENEWED: [&[crate::pass::PassDesc]; 9] =
    [light::PASSES, post::PASSES, gi::PASSES, probe::PASSES, glass::PASSES, material::PASSES, water::PASSES, grass::WET_PASSES, hair::PASSES];

impl Passes {
    /// The GPU refused the last frame, so the shadows that belong to it aren't there. The faces of light probes are drawn with
    /// submissions of their own, which go through, and what they found beside such a frame is darkness that would go into a file and
    /// stay. So both begin again, the light from what was kept of it before.
    pub fn begin_again(&mut self) {
        self.gi.forget();
        self.shadow.forget();
    }

    pub fn new(gpu: &Gpu) -> Self {
        Self::beside(gpu, || (raster::Raster::new(gpu), debug::Debug::new(gpu)))
    }

    /// Makes `first` at the same time as what compiles much.
    fn beside(gpu: &Gpu, first: impl FnOnce() -> (raster::Raster, debug::Debug) + Movable) -> Self {
        // Read before anything compiles. The scene that loads meanwhile may set a switch, and then a part of the passes has the
        // shaders from before.
        let (prints, fixed) = (RENEWED.map(crate::trial::print), Self::fixed());
        // Those that compile much.
        let lit = || join(|| light::Light::new(gpu), || sky::Sky::new(gpu));
        let shaded = || join(|| material::Material::new(gpu), || post::Post::new(gpu));
        let (((raster, debug), cull), ((light, sky), (material, post))) =
            join(|| join(first, || cull::Cull::new(gpu)), || join(lit, shaded));
        Self {
            stream: stream::Stream::new(gpu),
            cull,
            raster,
            shadow: shadow::Shadow::new(gpu),
            light,
            material,
            post,
            gi: gi::Gi::new(gpu),
            probe: probe::Probe::new(gpu),
            sky,
            fog: fog::Fog::new(gpu),
            water: Box::new(water::Lakes::new(gpu)),
            glass: glass::Glass::new(gpu),
            grass: grass::Grass::new(gpu),
            strands: Default::default(),
            tracks: Default::default(),
            particles: particles::Particles::new(gpu),
            debug,
            drawings: Default::default(),
            prints,
            fixed,
        }
    }

    /// Whether a pass that [`renew`](Self::renew) doesn't know has other shaders by now.
    pub fn is_outdated(&self) -> bool {
        self.fixed != Self::fixed()
    }

    /// Whether every pass has the shaders that the switches ask for now.
    #[cfg(test)]
    pub fn is_current(&self) -> bool {
        self.prints == RENEWED.map(crate::trial::print) && !self.is_outdated()
    }

    /// Makes what nearly every world draws with on this card, before there is one. The settings of a world can still ask for
    /// others.
    pub fn begin(gpu: &Gpu) -> Self {
        Self::beside(gpu, || {
            let (mut raster, mut debug) = (raster::Raster::new(gpu), debug::Debug::new(gpu));
            let choice = raster.software.choose(&Settings3D::default(), [1920, 1080]);
            let raster::Raster { hardware, software, merge } = &mut raster;
            let software = || join(|| software.make(gpu, choice.software), || merge.make(gpu, choice.software));
            join(|| join(|| hardware.make(gpu, choice.hardware), software), || debug.make(gpu));
            (raster, debug)
        })
    }

    /// Makes now what the passes would else make when they are first used, see
    /// [`Render3D::make`](crate::Render3D::make). Every pass that puts something off like that has a line here.
    pub fn make(&mut self, gpu: &Gpu, scene: &mut SceneResources, world: &RenderWorld3D, view: &View3D, first: crate::late::First) {
        let sampler = scene.sky.sampler.clone();
        let choice = self.raster.software.choose(&view.settings, crate::view::render_size(view));
        let (raster, cull) = (&mut self.raster, &mut self.cull);
        let captures = first.needs(gi::is_wanted(world) || !world.probes.is_empty());
        let one = || {
            let raster::Raster { hardware, software, merge } = raster;
            let software = || join(|| software.make(gpu, choice.software), || merge.make(gpu, choice.software));
            join(|| hardware.make(gpu, choice.hardware), software);
            // Light probes and reflection probes draw with pipelines of their own, already in the first frame.
            hardware.make_captures(gpu, captures);
        };
        let two = || join(|| self.light.make(gpu, world, first), || self.debug.make(gpu));
        let three = || join(|| self.shadow.make(gpu, scene, view.settings.shadow_pool), || self.gi.make(gpu, world, first));
        let (glass, water) = (&mut self.glass, &mut self.water);
        let clear = || join(|| glass.make(gpu, world, first), || water.make(gpu, world, first));
        let four = || join(clear, || self.probe.make(gpu, world, view, first));
        let five = || join(|| self.fog.make(gpu, &sampler, world, first), || join(|| self.grass.make(gpu, world, first), || self.strands.make(gpu, world, first)));
        let ground = || join(|| self.tracks.make(gpu, world, first), || self.material.make(gpu, world, first));
        let six = || join(|| self.particles.make(gpu, &sampler, world, first), ground);
        let seven = || join(|| cull.make_captures(gpu, captures), || self.post.make(gpu, world, view, first));
        join(one, || join(two, || join(three, || join(four, || join(five, || join(six, seven))))));
    }

    /// Has the pipelines made that the scene doesn't need but a later one may, beside the window and one pass after the other.
    pub fn ahead(&mut self, gpu: &Gpu, sampler: &horizon_gpu::Sampler) {
        self.light.ahead(gpu);
        self.glass.ahead(gpu);
        self.probe.ahead(gpu);
        self.fog.ahead(gpu, sampler);
        self.grass.ahead(gpu);
        self.water.ahead(gpu);
        self.particles.ahead(gpu, sampler);
        self.tracks.ahead(gpu);
    }

    /// Makes the passes again whose shaders are others than they were, see [`trial`](crate::trial). The other passes take new
    /// shaders only when the program starts.
    pub(crate) fn renew(&mut self, gpu: &Gpu) {
        let now = RENEWED.map(crate::trial::print);
        let was = std::mem::replace(&mut self.prints, now);
        if now[0] != was[0] {
            self.light = light::Light::new(gpu);
        }
        if now[1] != was[1] {
            self.post = post::Post::new(gpu);
        }
        if now[2] != was[2] {
            self.gi.renew();
        }
        if now[3] != was[3] {
            self.probe.renew();
        }
        if now[4] != was[4] {
            self.glass.renew();
        }
        if now[5] != was[5] {
            self.material.renew(gpu);
        }
        if now[6] != was[6] {
            self.water.renew();
        }
        if now[7] != was[7] {
            self.grass.renew();
        }
        if now[8] != was[8] {
            self.strands = Default::default();
        }
    }

    /// Changes with the shaders of the passes that [`renew`](Self::renew) doesn't know.
    pub fn fixed() -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let known = |pass: &crate::pass::PassDesc| RENEWED.iter().copied().flatten().any(|other| (other.entry, other.shader) == (pass.entry, pass.shader));
        let mut print = DefaultHasher::new();
        pass_table().iter().filter(|pass| !known(pass)).for_each(|pass| pass.source().hash(&mut print));
        print.finish()
    }

    /// Whether a part of the picture is missing because its pipelines are still being made.
    pub fn is_making(&self) -> bool {
        self.light.is_making()
            || self.water.is_making()
            || self.material.is_making()
            || self.glass.is_making()
            || self.probe.is_making()
            || self.fog.is_making()
            || self.grass.is_making()
            || self.strands.is_making()
            || self.tracks.is_making()
            || self.particles.is_making()
            || self.post.is_making()
            || self.gi.is_making()
            || self.cull.is_making()
            || self.raster.hardware.is_making()
    }

    /// Whether the faces of a cube can be drawn. If not, what they need is made beside the picture.
    pub fn draws_faces(&mut self, gpu: &Gpu) -> bool {
        // Both begin to be made in the same frame.
        [self.raster.hardware.draws_faces(gpu), self.cull.draws_faces(gpu)] == [true; 2]
    }

    /// One step. Tests can record any part of the frame with it.
    pub fn step(&mut self, step: Step, ctx: &mut FrameContext<'_>) {
        let _slow = SlowRender::scope(step.name(), "record");
        match step {
            StreamUpload => self.stream.upload(ctx),
            Tracks => self.tracks.record(ctx),
            ResetArguments => self.cull.reset(ctx),
            InstanceCull(pass) => self.cull.instances(ctx, pass),
            NodeCull(pass) => self.cull.nodes(ctx, pass),
            MakeArgs(step) => self.cull.make_args(ctx, step),
            ClusterCull(pass) => self.cull.clusters(ctx, pass),
            HardwareRaster(pass) => self.raster.hardware.record(ctx, pass),
            SoftwareRaster(pass) => {
                if pass == Occlusion::Second { self.cull.after_hardware(ctx); }
                self.raster.software.record(ctx, pass);
            }
            MergeSoftware(pass) => {
                self.raster.merge.record(ctx, pass, &self.raster.software);
                if pass == Occlusion::Second { self.raster.software.compare_check(ctx); }
            }
            Hzb(pass) => self.cull.hzb(ctx, pass),
            ShadowPages => self.shadow.record(ctx, self.stream.loaded(), self.stream.stats().pages_missing),
            LightMasks => self.light.masks(ctx),
            Classify => self.material.classify(ctx),
            Shade => self.material.shade(ctx),
            Motion => self.material.motion(ctx),
            Grass => self.grass.record(ctx),
            Hair => self.strands.record(ctx),
            Gtao => {
                self.debug.surfaces(ctx);
                self.post.gtao(ctx,
                    #[cfg(not(target_arch = "wasm32"))] &mut self.light.rays,
                );
            }
            Gi => {
                self.gi.record(ctx);
                #[cfg(not(target_arch = "wasm32"))]
                self.light.rays.record_indirect(ctx);
            }
            Reflections => self.probe.record(ctx,
                #[cfg(not(target_arch = "wasm32"))] &mut self.light.rays,
            ),
            Lighting => {
                self.light.lighting(ctx);
                #[cfg(not(target_arch = "wasm32"))]
                if ctx.targets.resolution.guided() {
                    self.post.capture_guides(ctx, &self.light.table);
                }
            }
            Sky => self.sky.record(ctx),
            Unlit => self.post.shown(ctx),
            Fog => self.fog.record(ctx, &self.gi),
            Water => {
                if self.water.surface(ctx) {
                    // What flies behind the surface is seen through it. The picture is split only once, so with glass in the world that
                    // is done at the panes, and then what is under water is missing.
                    if !ctx.world.materials.iter().any(glass::is_glass)
                        && self.particles.prepare(ctx, &self.gi)
                        && let Some(nearest) = self.water.nearest(ctx.view_index)
                    {
                        self.particles.behind(ctx, nearest);
                    }
                    self.water.light(ctx);
                }
            }
            Glass => {
                self.post.exposure_without_shown(ctx);
                // Smoke behind a pane has to be in the picture that the pane is laid over, and then it takes its colour.
                let both = crate::trial::SMOKE_BEHIND.on() && ctx.world.materials.iter().any(glass::is_glass);
                let flies = both && self.particles.prepare(ctx, &self.gi);
                if self.glass.layers(ctx) {
                    if let Some(nearest) = self.glass.nearest(ctx.view_index).filter(|_| flies) {
                        self.particles.behind(ctx, nearest);
                    }
                    self.glass.over(ctx);
                }
            }
            Particles => {
                let nearest = self.glass.nearest(ctx.view_index).or(self.water.nearest(ctx.view_index));
                self.particles.record(ctx, &self.gi, nearest);
            },
            Taa => self.post.taa(ctx),
            Focus => self.post.focus(ctx),
            MotionBlur => self.post.motion_blur(ctx),
            Bloom => self.post.bloom(ctx),
            Exposure => self.post.exposure(ctx),
            ToneMap => self.post.tone_map(ctx),
            Debug => {
                self.cull.ask_why(ctx);
                self.debug.record(ctx, self.cull.left_out());
                self.drawings.record(ctx);
            }
            ReadBack => self.stream.read_back(ctx),
        }
    }
}

/// Records a whole view, and calls `before` ahead of each step.
pub fn record(
    passes: &mut Passes,
    ctx: &mut FrameContext<'_>,
    before: &mut dyn FnMut(Step, &mut FrameContext<'_>),
) {
    for step in FRAME {
        before(*step, ctx);
        // A group ends with the step, and so would the pass that the next one goes on with.
        let named = !crate::trial::FEW_PASSES.on();
        if named {
            ctx.encoder.push_debug_group(step.name());
        }
        passes.step(*step, ctx);
        if named {
            ctx.encoder.pop_debug_group();
        }
        ctx.encoder.cut();
    }
}

/// The descriptions of every pass in the crate, which the tests check.
pub fn pass_table() -> Vec<&'static PassDesc> {
    [
        cull::PASSES,
        cull::left_out::PASSES,
        raster::hardware::PASSES,
        raster::mesh::PASSES,
        raster::vertex::PASSES,
        raster::software::PASSES,
        raster::merge::PASSES,
        shadow::PASSES,
        light::PASSES,
        material::PASSES,
        post::PASSES,
        gi::PASSES,
        probe::PASSES,
        sky::PASSES,
        fog::PASSES,
        water::PASSES,
        glass::PASSES,
        grass::PASSES,
        hair::PASSES,
        tracks::PASSES,
        particles::PASSES,
        debug::PASSES,
        crate::debug_draw::PASSES,
        stream::PASSES,
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// wgpu doesn't look at indirect calls in 3D, see `GraphicsDevice::instance_3d_on`, and DX12 would give 0 here.
    #[test]
    fn no_shader_asks_how_many_groups_there_are() {
        for pass in pass_table() {
            assert!(!pass.source().contains("num_workgroups"), "{}", pass.entry);
        }
    }

    #[test]
    fn frame_follows_the_plan() {
        let names: Vec<_> = FRAME.iter().map(|s| s.name()).collect();
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "each step runs once");
        let at = |step: Step| FRAME.iter().position(|s| *s == step).unwrap();
        // The arguments of a dispatch are made before it, and the lists they count before them.
        for order in [
            [InstanceCull(First), NodeCull(First), MakeArgs(FirstNodes), ClusterCull(First), MakeArgs(FirstClusters)],
            [MakeArgs(FirstClusters), HardwareRaster(First), SoftwareRaster(First), MergeSoftware(First), Hzb(First)],
            [Hzb(First), InstanceCull(Second), MakeArgs(SecondInstances), NodeCull(Second), MakeArgs(SecondNodes)],
            [MakeArgs(SecondNodes), ClusterCull(Second), MakeArgs(SecondClusters), HardwareRaster(Second), Hzb(Second)],
            [Hzb(Second), ShadowPages, LightMasks, Classify, Shade],
            [Shade, Motion, Grass, Gtao, Gi],
            // Whatever keeps a print reads this frame's.
            [StreamUpload, Tracks, Classify, Shade, Grass],
            [Grass, Gtao, Gi, Reflections, Lighting],
            [Motion, Grass, Hair, Gtao, Gi],
            [Fog, Water, Glass, Particles, Taa],
            [Gi, Lighting, Sky, Fog, Water],
            [Lighting, Unlit, Fog, Glass, Exposure],
            [MotionBlur, Bloom, Exposure, ToneMap, ReadBack],
            [Taa, Focus, MotionBlur, Bloom, Exposure],
        ] {
            assert!(order.windows(2).all(|pair| at(pair[0]) < at(pair[1])), "{order:?}");
        }
    }
}
