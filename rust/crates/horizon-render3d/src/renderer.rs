//! The renderer the engine and Hex hold: it uploads what changed, records every view, and reads back
//! statistics and picks without ever waiting for the GPU.
//!
//! # What is uploaded
//!
//! `RenderWorld3D::epoch` says how a world follows the one before it. The next number means only
//! `RenderWorld3D::moved` has changed among the instances, the same number means nothing has, and a gap
//! means everything may have. A world with epoch 0 was made by hand and is uploaded whole.

#[cfg(not(target_arch = "wasm32"))]
mod brick_counts;
#[cfg(not(target_arch = "wasm32"))]
mod hardware_counts;
#[cfg(not(target_arch = "wasm32"))]
mod surfaces;
mod forest_pressure;
use forest_pressure::ForestPressure;
use crate::raster::software::audit;

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use bytemuck::{Pod, Zeroable};
use glam::Vec2;
use horizon_core::diagnostics::SlowRender;
use horizon_core::log_warning;
use horizon_graphics::GraphicsDevice;
use horizon_nanite::gpu::*;
use horizon_gpu::ShaderStages;

use crate::budget::Budget;
use crate::closing::Closing;
use crate::forecast::Forecast;
use crate::frame::{self, Commands, FRAME, FrameContext, Passes, Step};
use crate::late::First;
use crate::parts::{self, Parts, mark};
use crate::pass::{self, PassDesc, PassKind};
use crate::raster::software::Choice;
use crate::resources::{
    Capacity, Frozen, Gpu, LAYER_FORMAT, MAX_LIGHTS, SceneResources, Target, ViewResources, storage_buffer, uniform_buffer,
};
use crate::shaders::{COMMON, GEOMETRY, TYPES};
use crate::shadow::MAX_INSTANCES;
use crate::view::{self, ViewInputs};
use crate::wind::Sways;
use crate::{
    Caps3D, DebugView, GpuLayers, LightStore, PageJobs, Pick3D, PickAnswer, PickTicket, Redraw, RenderWorld3D, Stats3D, StrandAt, View3D,
};

/// The largest error of a plant close to the camera, in pixels, while no list is nearly full.
pub(crate) fn near_limit(overlap: f32) -> f32 {
    2.0 / (horizon_nanite::gpu::CELL_GROWTH * overlap)
}

// The first cube level uses max(cubes, 1) on both sides of the cut.
fn preset_leaf_scale(focal: f32, pixels: f32, cubes: f32) -> f32 {
    focal / (pixels.max(0.5) * cubes.max(1.0))
}

// Translation is checked in pixels per cluster. Fast turns and lens
// changes invalidate the previous depth field for the entire view.
fn may_rest_groves(view: &View3D) -> bool {
    let a = &view.camera;
    let b = &view.previous;
    !view.cut && !view.freeze_culling && a.projection == b.projection && a.near == b.near
        && a.rotation.dot(b.rotation).abs() > 0.99999
}

fn may_retry_bricks(view: &View3D) -> bool {
    let a = &view.camera;
    let b = &view.previous;
    !view.cut && !view.freeze_culling && a.projection == b.projection && a.near == b.near
        && a.position.distance_squared(b.position) < 0.75 * 0.75
        && a.rotation.dot(b.rotation).abs() > 0.99999
}

struct ViewState {
    resources: ViewResources,
    /// Of the last frame, in NDC.
    jitter: Vec2,
    /// Frames since it was made.
    age: u32,
    budget: Budget,
    turn_at: Option<f64>,
    /// What the last frame was drawn with, for culling to stay with.
    last: Box<GpuView>,
    #[cfg(not(target_arch = "wasm32"))]
    surfaces: Option<surfaces::Snapshot>,
}

/// What a tool that compares pictures keeps the same from frame to frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HeldStill {
    /// Of every view, in NDC, in place of the one the antialiasing needs.
    pub jitter: Option<Vec2>,
    /// The number of the frame that all noise is made from.
    pub noise: Option<u32>,
}

/// Called before each step of a view.
pub type BeforeStep = Box<dyn FnMut(Step, &mut horizon_gpu::CommandEncoder, &SceneResources) + Send>;

pub struct Render3D {
    gpu: Gpu,
    jobs: Arc<dyn PageJobs>,
    /// Made with the first frame that has a view, so a 2D game never pays for them. They are large, and whoever opens a window
    /// moves its renderer over the stack, so they aren't kept here themselves.
    scene: Option<(Box<SceneResources>, Box<Passes>)>,
    /// See [`begin`](Self::begin).
    begun: Option<Box<Passes>>,
    uploads: Uploads,
    views: Vec<ViewState>,
    sizes: Vec<crate::upscale::Choice>,
    video: (Option<u32>, bool),
    /// Of views whose first frame comes now, with their numbers.
    firsts: Vec<(usize, Budget)>,
    generations: u64,
    frame: u32,
    /// Frames since one brought something or lacked pipelines, until the first scene is whole.
    calm: u32,
    pressure: Pressure,
    logged_pool: Option<u32>,
    forest: Box<ForestPressure>,
    forecast: Forecast,
    picks: Picks,
    closing: Closing,
    timing: Option<Timing>,
    painter: Option<Painter>,
    light: Option<Arc<dyn LightStore>>,
    stats: Box<Stats3D>,
    /// Of the last frame, with its reach.
    wind: Box<Option<(GpuWind, f32)>>,
    held: HeldStill,
    before: Option<BeforeStep>,
    /// Of the switches that shaders have, see [`trial`](crate::trial).
    trial: u32,
}

// What is new here and large belongs in a `Box` or a `Vec`. The main thread of a program may have no more than 1 MB of stack.
const _: () = assert!(size_of::<Render3D>() <= 1024);

// Neither may be a part of a function that goes on afterwards, or it would keep the room on its stack.
#[inline(never)]
fn new_scene(gpu: &Gpu, capacity: Capacity) -> Box<SceneResources> {
    Box::new(SceneResources::growing(gpu, capacity))
}
#[inline(never)]
fn new_passes(gpu: &Gpu) -> Box<Passes> {
    Box::new(Passes::new(gpu))
}
#[inline(never)]
fn begun_passes(gpu: &Gpu) -> Box<Passes> {
    Box::new(Passes::begin(gpu))
}

impl Render3D {
    pub fn new(device: &GraphicsDevice, caps: Caps3D, jobs: Arc<dyn PageJobs>) -> Self {
        crate::trial::begins_on(device.adapter.get_info().backend);
        Self {
            gpu: Gpu { device: device.device.clone(), queue: device.queue.clone(), caps, inputs: Default::default(), start: Default::default() },
            jobs,
            scene: None,
            begun: None,
            uploads: Uploads::default(),
            views: vec![],
            sizes: vec![],
            video: (None, false),
            firsts: vec![],
            generations: 0,
            frame: 0,
            calm: 0,
            pressure: Pressure::default(),
            logged_pool: (std::env::var("HORIZON_LOG_MEMORY").as_deref() == Ok("2")).then_some(0),
            forest: Default::default(),
            forecast: Forecast::default(),
            picks: Picks::default(),
            closing: Closing::default(),
            timing: None,
            painter: None,
            light: None,
            stats: Box::default(),
            wind: Box::new(None),
            held: HeldStill::default(),
            before: None,
            trial: 0,
        }
    }

    /// Takes in what is tried in this run, before anything is made of it.
    fn try_out(&mut self) {
        crate::trial::look();
        horizon_graphics::made::keep_uploads(crate::trial::KEEP_UPLOADS.get() as u32);
        let now = crate::trial::shaders();
        if std::mem::replace(&mut self.trial, now) == now {
            return;
        }
        // Nothing is drawn with these yet, so all of them can be made again.
        if self.begun.as_ref().is_some_and(|passes| passes.is_outdated()) {
            self.begun = None;
        }
        if let Some(passes) = self.scene.as_mut().map(|(_, passes)| passes).or(self.begun.as_mut()) {
            passes.renew(&self.gpu);
        }
    }

    #[cfg(test)]
    pub(crate) fn is_current(&self) -> bool {
        self.scene.as_ref().map(|(_, passes)| passes).or(self.begun.as_ref()).is_some_and(|passes| passes.is_current())
    }

    /// Makes the pipelines that every world needs, for a program that knows there will be one and doesn't have it yet.
    /// [`make`](Self::make) makes the rest.
    pub fn begin(&mut self) {
        self.try_out();
        let gpu = &self.gpu;
        if self.scene.is_some() || self.begun.is_some() {
            return;
        }
        let (painter, picks) = (&mut self.painter, &mut self.picks.pipeline);
        let own = || {
            painter.get_or_insert_with(|| Painter::new(gpu));
            picks.get_or_insert_with(|| PickPipeline::new(gpu));
        };
        self.begun = Some(crate::at_once::join(own, || begun_passes(gpu)).1);
    }

    /// Makes every pipeline and buffer that would else be made when something is first drawn, for a world like this
    /// one. It takes seconds, so call it on a thread of its own while the window goes on. What a pass makes on
    /// first use belongs in [`Passes::make`]. With `all`, glass, fog, reflections and grass are ready too when this world
    /// has none, for an editor, where any scene may come next. Without it they are made on a thread when a later world
    /// needs them, and are missing from its picture until then.
    pub fn make(&mut self, world: &RenderWorld3D, all: bool) {
        self.make_first(world, if all { First::Any } else { First::World });
    }

    /// Makes only what a first frame of this world can't do without: its surfaces with sun, sky and shadows. All else that it needs, like fog
    /// and glass, comes in by itself while frames are drawn, and [`is_making`](Self::is_making) until then. For a view in which somebody
    /// works, who sees the scene seconds earlier.
    pub fn make_least(&mut self, world: &RenderWorld3D) {
        self.make_first(world, First::Least);
    }

    /// Somebody waits for the first scene from here on. Until it is whole its pipelines are compiled on all cores.
    pub fn starts(&mut self) {
        self.gpu.start.begins();
    }

    /// Whether the first scene is whole, or nobody has said that somebody waits for one.
    pub fn has_started(&self) -> bool {
        self.gpu.start.is_over()
    }

    fn make_first(&mut self, world: &RenderWorld3D, first: First) {
        let Some(view) = world.views.first() else { return };
        self.try_out();
        let gpu = &self.gpu;
        let begun = &mut self.begun;
        let (scene, passes) = self.scene.get_or_insert_with(|| {
            let scene = new_scene(gpu, Capacity::new(&view.settings, &gpu.caps));
            (scene, begun.take().unwrap_or_else(|| new_passes(gpu)))
        });
        let (painter, picks) = (&mut self.painter, &mut self.picks.pipeline);
        let own = || {
            painter.get_or_insert_with(|| Painter::new(gpu));
            picks.get_or_insert_with(|| PickPipeline::new(gpu));
        };
        crate::at_once::join(own, || passes.make(gpu, scene, world, view, first));
    }

    /// Makes what [`make`](Self::make) has left out because the world doesn't need it, for a program in which any scene may come next. It
    /// returns at once. All of it is made beside the window, one pass after the other, and no picture waits for it.
    pub fn make_ahead(&mut self) {
        if let Some((scene, passes)) = &mut self.scene {
            passes.ahead(&self.gpu, &scene.sky.sampler);
        }
    }

    /// Takes in new meshes and what moved. Call it once a frame, before [`encode`](Self::encode). A world
    /// without a view is passed over whole, and so are its new meshes.
    pub fn prepare(&mut self, world: &RenderWorld3D) {
        let Some(first) = world.views.first() else { return };
        self.try_out();
        crate::priority::follow();
        let gpu = &self.gpu;
        let begun = &mut self.begun;
        let (scene, passes) = self.scene.get_or_insert_with(|| {
            let scene = new_scene(gpu, Capacity::new(&first.settings, &gpu.caps));
            (scene, begun.take().unwrap_or_else(|| new_passes(gpu)))
        });
        let slow = SlowRender::scope("3D meshes", "take in");
        let pages = Capacity::new(&first.settings, &gpu.caps).heap_pages;
        passes.stream.allow(gpu, scene, pages);
        passes.stream.prepare(gpu, scene, world, &self.jobs);
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.stats.rays = passes.light.rays.prepare(gpu, world, &passes.stream, &*self.jobs);
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.stats.rays.status = if world.views.iter().any(|v| v.settings.rays.enabled()) {
                crate::RayStatus3D::Unsupported
            } else { crate::RayStatus3D::Off };
        }
        passes.material.expect(world.texture_layers);
        drop(slow);
        let slow = SlowRender::scope("3D textures", "take in");
        for error in passes.material.upload(gpu, scene, &world.textures) {
            log_warning!("A texture is left out: {error}.");
        }
        passes.material.ease(gpu, &world.sharper);
        drop(slow);
        let slow = SlowRender::scope("3D instances", "take in");
        let kernels = passes.material.ready_kernels(gpu, &world.materials);
        self.uploads.world(gpu, scene, world, kernels);
        drop(slow);
        self.picks.receive();
        if let Some(timing) = &mut self.timing {
            timing.receive(&gpu.queue, &mut self.stats);
        }
        passes.light.receive_counts(&mut self.stats.light_counts);
        self.stats.water = passes.water.stats;

        // Every view uses the shared lists from the start, so the fullest view counts.
        if self.pressure.needs_free(passes.stream.stats().pages_missing) {
            passes.stream.count_free(scene);
        }
        let stream = passes.stream.stats();
        let counters = (0..world.views.len()).filter_map(|view| passes.stream.counters(view));
        read_counters(&mut self.stats, counters);
        // Reserve headroom for changes of view and for both sides of a streaming transition.
        let bounded = crate::trial::FOREST_PRESSURE.on() && world.views.iter().any(|v| v.settings.vegetation.is_some());
        let mut forest = None;
        let mut capacity = 0.0_f32;
        let mut candidates = 0.0_f32;
        let pressure = world.views.iter().enumerate().filter_map(|(i, view)| {
            let counts = passes.stream.counters(i)?;
            let used = fullest(counts);
            if let Some(tier) = view.settings.vegetation.filter(|_| bounded) {
                capacity = capacity.max(used);
                let both = counts[C_CLUSTERS as usize].saturating_add(counts[C_CLUSTERS as usize + 1]);
                candidates = candidates.max(both as f32 / CLUSTER_CAP as f32);
                let count = counts[C_VISIBLE as usize];
                let target = tier.clusters.max(1);
                let share = count as f32 / target as f32;
                if forest.is_none_or(|(highest, _, _)| share > highest) {
                    forest = Some((share, count, target));
                }
                return None;
            }
            Some(view.settings.vegetation.map_or(used, |tier| {
                used.max(counts[C_VISIBLE as usize] as f32 / tier.clusters.max(1) as f32)
            }))
        });
        let anticipate = crate::trial::NEAR_PRESSURE.on() && world.views.iter().any(|v| v.settings.vegetation.is_some());
        self.pressure.update(pressure.fold(0.0, f32::max), anticipate);
        let base = world.views.iter().filter_map(|v| v.settings.vegetation.map(|tier| tier.forest_level)).min().unwrap_or(0);
        if !bounded || ForestPressure::manual() > 0.0 || world.views.iter().any(|v| v.cut) || self.forest.base() != base {
            *self.forest = ForestPressure::preset(base);
        } else if let Some((_, count, target)) = forest {
            let moving = world.views.iter().any(|v| v.camera.position.distance_squared(v.previous.position) > 0.04
                || v.camera.rotation.dot(v.previous.rotation).abs() <= 0.99999);
            self.forest.moving(capacity, candidates, moving);
            self.forest.update(count, target, capacity);
        }
        let is_sudden = world.views.iter().any(Forecast::is_sudden);
        self.pressure.update_heap([stream.pages_missing, stream.pages_again], stream.pages_free, scene.most_heap_pages, is_sudden);
        let hold = stream.pages_missing > 0 || self.pressure.coarser() > 1.0;
        self.forecast.learn(world);
        let bricks = self.forecast.has_bricks();
        self.stats.over_budget = false;
        for (number, (state, view)) in self.views.iter_mut().zip(&world.views).enumerate() {
            state.budget.limit_for(&view.settings, bricks);
            let triangles = passes.stream.counters(number).map_or(0, |counters| counters[C_TRIANGLES as usize]);
            state.budget.update(triangles, view.settings.triangle_budget, hold, self.pressure.coarser());
            self.stats.over_budget |= state.budget.is_over(view.settings.triangle_budget);
        }
        (self.stats.pages_resident, self.stats.pages_missing) = (stream.pages_resident, stream.pages_missing);
        if let Some(last) = &mut self.logged_pool
            && *last != scene.most_heap_pages
        {
            *last = scene.most_heap_pages;
            horizon_core::log_info!("Geometry pool {} pages of {} bytes, including the coarsest mesh levels.", *last, PAGE_BYTES);
        }
        let is_short = Pressure::is_short([stream.pages_missing, stream.pages_again], stream.pages_free);
        self.stats.shadow_geometry_missing = stream.shadow_geometry_missing;
        self.stats.pages_stuck = is_short || stream.pages_missing > 0 && !passes.stream.is_reading();

        self.firsts.clear();
        for (number, view) in world.views.iter().enumerate() {
            let is_first = self.views.len() <= number;
            if !is_first && !Forecast::is_sudden(view) {
                continue;
            }
            if is_first {
                self.firsts.push((number, Budget::default()));
            }
            let known = self.views.get_mut(number).map(|state| &mut state.budget);
            let Some(budget) = known.or_else(|| self.firsts.last_mut().map(|(_, budget)| budget)) else { continue };
            budget.limit_for(&view.settings, bricks);
            self.forecast.look(world, view, view::render_size(view));
            if view.settings.triangle_budget > 0 {
                budget.expect(self.forecast.triangles(), view.settings.triangle_budget, view.cut || is_first);
            }
            // What the lists need beyond what the budget already does for them. If that breaks shapes, only lists that really are
            // full may ask for it, which the counts of this frame say.
            let coarser = (self.forecast.lists(Pressure::MOST) / budget.coarser).clamp(1.0, budget.left().max(1.0));
            self.pressure.expect(coarser, view.cut && world.views.len() == 1);
        }
        // Either of the two may have grown since the other was asked.
        let budgets = self.views.iter().take(world.views.len()).map(|state| &state.budget);
        let left = budgets.chain(self.firsts.iter().map(|(_, budget)| budget)).map(Budget::left);
        self.pressure.limit(left.fold(Pressure::MOST, f32::min));
    }

    /// Whether a part of the picture is missing because its pipelines are still being made. See [`make`](Self::make).
    pub fn is_making(&self) -> bool {
        self.scene.as_ref().is_some_and(|(_, passes)| passes.is_making())
    }

    /// The numbers of those in [`RenderWorld3D::soon`] that have all the geometry they need, as of the last [`prepare`](Self::prepare).
    pub fn ready(&self) -> &[u64] {
        self.scene.as_ref().map_or(&[], |(_, passes)| passes.stream.ready())
    }

    /// Those of which nothing at all can be drawn yet.
    pub fn absent(&self) -> &[u64] {
        self.scene.as_ref().map_or(&[], |(_, passes)| passes.stream.absent())
    }

    /// Whether a texture that came in is still getting sharp, a plant is on its way, or light of the probes still comes in, so that the next
    /// picture is another one.
    pub fn is_easing(&self) -> bool {
        self.scene.as_ref().is_some_and(|(_, passes)| passes.material.is_easing() || passes.gi.is_easing() || passes.stream.is_waiting() || self.stats.rays.pending > 0)
    }

    /// Where the light of light probes is kept, so that the scene has it at once the next time. If a program ends before it is
    /// finished, the next one goes on with it.
    pub fn keep_light(&mut self, store: Option<Arc<dyn LightStore>>) {
        self.light = store;
    }

    /// Whether the light probes have light that no file has yet.
    pub fn has_unwritten_light(&self) -> bool {
        self.scene.as_ref().is_some_and(|(_, passes)| passes.gi.has_unsaved())
    }

    /// Hands all light that the probes have over to be written, for a program that ends. `world` is the last one it drew. The
    /// next start goes on from there.
    pub fn write_light(&mut self, world: &RenderWorld3D) {
        if let Some((_, passes)) = &mut self.scene {
            crate::gi::save_now(passes, &self.gpu, world);
        }
    }

    /// Only an accepted evaluation on this same real frame has valid
    /// motion and depth tags. A failed dispatch uses the ordinary present.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn generation_ready(&self) -> bool {
        self.video.1 && self.views.first().is_some_and(|v| {
            v.resources.video == self.video && matches!(&v.resources.evaluation, Some(Ok(r)) if r.result() == Some(Ok(())))
        })
    }

    /// Only use the current full-window view's successfully reconstructed
    /// motion. A spatial fallback or a retained frame has no such guides.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn interpolation_motion(&self, frame: u32) -> Option<&horizon_gpu::MetalFxMotion> {
        if self.video.0 != Some(frame) || !self.generation_ready() {
            return None;
        }
        self.views.first()?.resources.interpolation.as_ref()
    }

    /// Reverse-Z depth for a presentation service. Refuse views retained
    /// from another frame, including a cached editor redraw or a loading tick.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn presentation_depth(&self, frame: u32) -> Option<&horizon_gpu::TextureView> {
        let resources = &self.views.first()?.resources;
        (self.video.0 == Some(frame) && resources.video == self.video).then_some(&resources.depth.view)
    }

    /// Match the real frame's simulation, reconstruction and presentation.
    pub fn set_video_frame(&mut self, id: Option<u32>, for_generation: bool) {
        self.video = (id, for_generation);
    }

    /// What the host of a window knows about the time of its frames, ahead of each of them. The light of a scene that is new is then
    /// found as fast as that allows, and without it by a fixed number of faces a frame.
    pub fn expect_time(&mut self, time: crate::FrameTime) {
        if let Some((_, passes)) = &mut self.scene {
            passes.gi.pace.expect(time);
        }
    }

    /// The GPU refused what the last [`encode`](Self::encode) recorded. Whoever submits it says so, as nobody else can know.
    pub fn frame_was_refused(&mut self) {
        if let Some((_, passes)) = &mut self.scene {
            passes.begin_again();
        }
    }

    /// Whether some light probes have no light at all yet, and what they light is still dark.
    pub fn is_dark(&self) -> bool {
        self.scene.as_ref().is_some_and(|(_, passes)| passes.gi.is_starting())
    }

    /// Whether at least the light probes around the camera have light.
    pub fn has_first_light(&self) -> bool {
        self.scene.as_ref().is_some_and(|(_, passes)| passes.gi.has_first_light())
    }

    /// How far the light of the light probes is, from 0 to 1, and whether all of it is done and handed over to be written.
    pub fn light_progress(&self) -> (f32, bool) {
        self.scene.as_ref().map_or((0.0, false), |(_, passes)| (passes.gi.progress(), passes.gi.is_kept()))
    }

    /// Records every view of `world` and puts its image into `layers`. With `close_apart` in [`trial`](crate::trial) it also submits
    /// that, together with what was in the encoder before, and leaves the encoder empty.
    pub fn encode(&mut self, encoder: &mut horizon_gpu::CommandEncoder, world: &RenderWorld3D, layers: &mut GpuLayers) {
        let Some((scene, passes)) = &mut self.scene else { return };
        passes.raster.software.finish_check(&self.gpu);
        self.frame = self.frame.wrapping_add(1).max(1);
        // The commands of the last frame are submitted.
        #[cfg(not(target_arch = "wasm32"))]
        if let [state] = self.views.as_mut_slice() {
            if let Some(snapshot) = state.surfaces.take() {
                snapshot.save(&self.gpu);
            }
            let period = crate::trial::BRICK_COUNTS.get() as u32;
            let sample = state.last.frame;
            if period > 0 && state.age > 0 && sample > 0 && sample % period == 0 {
                if std::env::var("HORIZON_HARDWARE_COUNTS").as_deref() == Ok("1") {
                    hardware_counts::report(&self.gpu, scene, &state.resources, sample);
                } else {
                    brick_counts::report(&self.gpu, scene, &state.resources, sample);
                }
            }
        }
        // Allocate the retry table only for its trial. A cut starts with
        // fresh evidence even when the frame clock also starts over.
        let compact = crate::trial::GROVE_COMPACT.on();
        let pack = (compact || crate::trial::BRICK_PACK.on()) && crate::trial::GROVE_FIRST.on() && (crate::trial::BRICK_DEPTH.on() || crate::trial::BRICK_EARLY.on());
        let period = if crate::trial::GROVE_FIRST.on() { crate::trial::GROVE_PERIOD.get() as u32 } else { 0 };
        let retry = world.views.len() == 1 && world.views[0].settings.vegetation.is_some()
            && world.views[0].settings.occlusion_culling && !world.views[0].freeze_culling
            && (pack || period >= 2 || (crate::trial::BRICK_RETRY.on() && crate::trial::PLANT_HISTORY.on()));
        if retry {
            let start = u64::from(horizon_nanite::gpu::BRICK_RECORDS) * 4;
            let mut bytes = start + u64::from(VISIBLE_CAP) * if period >= 2 { 32 } else { 16 };
            if period >= 2 && crate::trial::GROVE_CHECK.on() {
                bytes += u64::from(CLUSTER_CAP) * 8;
                if crate::trial::GROVE_AUDIT.on() { bytes += audit::EXTRA; }
            }
            if pack {
                bytes += 16 + u64::from(VISIBLE_CAP) * 4;
                if compact {
                    // Sixteen brick IDs per visible cluster. The optional replay
                    // also needs the skipped halves of partially drawn clusters.
                    bytes += u64::from(VISIBLE_CAP) * 16 * 4;
                    if period >= 2 && crate::trial::GROVE_CHECK.on() { bytes += u64::from(CLUSTER_CAP) * 4; }
                }
            }
            if scene.raster_list.size() < bytes {
                scene.raster_list = storage_buffer(&self.gpu, "raster list with brick history", bytes);
                scene.changed();
            }
            if world.views[0].cut {
                encoder.clear_buffer(&scene.raster_list, start, None);

            }
        }
        self.gpu.inputs.free();
        self.views.truncate(world.views.len());
        self.sizes.resize_with(world.views.len(), Default::default);
        for (i, (choice, view)) in self.sizes.iter_mut().zip(&world.views).enumerate() {
            choice.update(&self.gpu, view, self.views.get(i).map(|s| &s.resources));
        }
        self.stats.reconstruction = self.sizes.first().map(|s| s.stats.clone()).unwrap_or_default();
        self.uploads.lights(&self.gpu, scene, world);
        self.picks.ask(&self.gpu, world, &self.sizes);
        passes.gi.keep_in(self.light.as_ref(), &self.jobs);
        crate::gi::draw_probes(passes, &self.gpu, scene, world, self.frame);
        crate::probe::draw_boxes(passes, &self.gpu, scene, world, self.frame);
        passes.gi.pace.frame_begins(encoder);
        let stats = &mut self.stats;
        stats.forest_cut = 0;
        stats.hair_strands = 0;
        [stats.light_probes, stats.light_probes_left, stats.light_probe_faces, stats.light_probe_steps] = passes.gi.counts();
        self.stats.light_probe_share = passes.gi.progress();
        self.stats.light_probes_left += passes.probe.left();
        if let Some(timing) = &mut self.timing {
            timing.begin(&self.gpu, world.views.len());
        }
        // Shadows go by their texels and not by the error of the view, and what they draw stays in the heap like the rest.
        scene.coarser_shadows = self.pressure.heap;
        let mut error_px: f32 = 0.0;
        let forest = world.views.iter().any(|v| v.settings.vegetation.is_some());
        let wind = (world.wind.table_for(forest), world.wind.reach());
        let wind_before = self.wind.replace(wind).unwrap_or(wind);
        let clouds = crate::clouds::table(&world.clouds);
        let weather = crate::weather::table(&self.gpu, scene, world);
        for (view_index, view) in world.views.iter().enumerate() {
            let resolution = self.sizes[view_index].resolution();
            let size = resolution.rendered;
            if self.views.get(view_index).is_none_or(|v| v.resources.resolution != resolution) {
                self.generations += 1 << 32;
                let resources = ViewResources::with_resolution(&self.gpu, resolution, self.generations);
                let first = self.firsts.iter().position(|(number, _)| *number == view_index);
                let budget = first.map(|at| self.firsts.swap_remove(at).1).unwrap_or_default();
                let mut made = ViewState {
                    resources, jitter: Vec2::ZERO, age: 0, budget, turn_at: None, last: Box::new(GpuView::zeroed()),
                    #[cfg(not(target_arch = "wasm32"))]
                    surfaces: None,
                };
                if view_index < self.views.len() {
                    std::mem::swap(&mut made.budget, &mut self.views[view_index].budget);
                    // It says itself how large its image was.
                    made.resources.frozen = self.views[view_index].resources.frozen.take();
                    self.views[view_index] = made;
                } else {
                    self.views.push(made);
                }
            }
            let state = &mut self.views[view_index];
            // Every step sees the error that is really drawn. The shadows need it to know how far a surface can lie
            // from where they have it.
            let mut coarser = view.clone();
            if resolution.mode != crate::Reconstruction3D::Native {
                coarser.settings.taa = true;
            }
            coarser.settings.threshold_px *= self.pressure.coarser() * state.budget.coarser;
            let view = &coarser;
            error_px = view.settings.threshold_px.max(error_px);
            let Choice { hardware, software, mut sw_max_px } = passes.raster.software.choose(&view.settings, size);
            // The first frame of a view leaves nothing that culling could stay with, so then it is held from the second one on.
            let (was_frozen, has_last) = (state.resources.frozen.is_some(), state.age > 0);
            if view.freeze_culling && !was_frozen && has_last {
                state.resources.frozen = Some(Box::new(Frozen::new(&self.gpu, encoder, &state.last, &state.resources.hzb)));
                state.resources.changed();
            } else if !view.freeze_culling && was_frozen {
                state.resources.frozen = None;
                state.resources.changed();
            }
            if state.resources.frozen.is_some() {
                sw_max_px = view::only_bricks(sw_max_px);
            }
            let scene_frame = view.seconds.filter(|step| *step > 0.0 && crate::trial::SCENE_CLOCK.on())
                .map(|step| (world.seconds / f64::from(step)).round() as u32);
            let jitter = if view::is_jittered(view) { view::jitter(scene_frame.unwrap_or(state.age), size) } else { Vec2::ZERO };
            let again = view.redraw == Redraw::Again && state.age > 0;
            let jitter = self.held.jitter.unwrap_or(if again { state.jitter } else { jitter });
            let inputs = ViewInputs {
                frame: self.held.noise.or(scene_frame).unwrap_or(self.frame),
                instance_count: scene.instances_of(world),
                page_capacity: scene.capacity.virtual_pages,
                size,
                jitter,
                previous_jitter: if view.cut || state.age == 0 { jitter } else { state.jitter },
                hzb_valid: state.age > 0,
                sw_max_px,
            };
            let mut uniform = view::gpu_view(view, &inputs);
            // After a cut nothing has moved.
            let before = if view.cut || state.age == 0 { wind } else { wind_before };
            ((uniform.wind, uniform.detail[2]), (uniform.wind_before, uniform.detail[3])) = (wind, before);
            state.resources.view_projection = glam::Mat4::from_cols_array_2d(&uniform.view_proj);
            uniform.glow[0] = world.shares.glow();
            uniform.clouds = clouds;
            let light = &mut passes.light;
            let strands = passes.strands.cards_from(&self.gpu, world, view, || light.lights_hair(&self.gpu));
            (uniform.clouds.strands, state.resources.strands) = (strands, strands);
            let pixels = view.settings.vegetation.map_or_else(|| crate::trial::CUBE_PX.get(), |tier| tier.brick_px);
            let bounded = view.settings.vegetation.is_some() && crate::trial::FOREST_PRESSURE.on();
            let manual = ForestPressure::manual();
            let forest_code = self.forest.view_code(manual, view, world.seconds, &mut state.turn_at);
            let near = if !bounded { self.pressure.coarser() } else if manual > 0.0 { 1.0 } else { self.forest.near() };
            let brick_limit = if bounded { pixels * near } else { self.pressure.brick_limit(pixels) };
            uniform.glow[1] = view::cubes_count(view.settings.threshold_px, brick_limit, crate::trial::CUBE_LEAST.get());
            uniform.glow[2] = if view.count_culling { 1.0 } else { 0.0 };
            if view.settings.vegetation.is_some() && jitter != Vec2::ZERO {
                uniform.glow[3] = ((inputs.frame.wrapping_mul(3) & 7) as f32) / 8.0;
            }
            if scene_frame.is_some() && crate::trial::BRICK_COUNTS.get() > 0.0 &&
                inputs.frame > 0 && inputs.frame % (crate::trial::BRICK_COUNTS.get() as u32).max(1) == 0
            {
                eprintln!("Brick time {} scene {:.7} wind {:.7} jitter {:?} error {} limit {} pressure {} budget {} forest_cut {}",
                    inputs.frame, world.seconds, world.wind.time, jitter, view.settings.threshold_px,
                    brick_limit, near, state.budget.coarser, if bounded { forest_code - 1 } else { 0 });
            }
            if retry && !crate::trial::GROVE_FIRST.on() && uniform.flags & VIEW_PLANT_HISTORY != 0 && may_retry_bricks(view) {
                uniform.flags |= VIEW_BRICK_RETRY;
            }
            uniform.weather = weather;
            // A film tick can repeat while the renderer loads geometry. Shadows and
            // cameras stamp the same table, even during a held or retried tick.
            uniform.weather.page_stamp = self.frame;
            // The first row of plants uses the same projection in traversal, page requests, both cuts and fades.
            let focal = uniform.lod_scale * view.settings.threshold_px;
            let responsive = view.settings.vegetation.is_some() && crate::trial::NEAR_PRESSURE.on();
            uniform.weather.reserved[2] = self.pressure.near_scale(focal, uniform.detail[1], uniform.glow[1], responsive);
            if let Some(tier) = view.settings.vegetation {
                // Camera only. The independent sun cut must not change with leaf error.
                let leaves = crate::trial::LEAF_ERROR.get();
                uniform.weather.leaf_error = if leaves >= 1.0 { leaves } else { tier.leaf_error };
                // Relative to the preset so that the list pressure response
                // still works. Zero leaves the regular cut alone.
                let ratio = |pixels: f32| if pixels > 0.0 { tier.brick_px / pixels.max(0.5) } else { 1.0 };
                uniform.weather.reserved[0] = ratio(crate::trial::TREE_PX.get());
                uniform.weather.reserved[1] = ratio(crate::trial::GROVE_PX.get());
                if bounded {
                    let code = forest_code;
                    uniform.flags |= code << VIEW_FOREST_SHIFT;
                    self.stats.forest_cut = code - 1;
                    uniform.weather.reserved[3] = preset_leaf_scale(focal, brick_limit, uniform.glow[1]);
                    uniform.weather.reserved[2] = Pressure::default().near_scale(focal, uniform.detail[1], uniform.glow[1], true) / near;
                } else if crate::trial::NEAR_DETAIL.on() {
                    uniform.weather.reserved[3] = preset_leaf_scale(focal, tier.brick_px, uniform.glow[1]);
                }
            }
            if retry && pack {
                uniform.flags |= VIEW_BRICK_PACK;
                if compact { uniform.flags |= VIEW_BRICK_RETRY; }
            }
            if retry && uniform.flags & VIEW_GROVE_FIRST != 0 {
                if period >= 2 && crate::raster::software::checking(world) {
                    uniform.flags |= VIEW_GROVE_CHECK;
                    if crate::trial::GROVE_AUDIT.on() {
                        encoder.clear_buffer(&scene.raster_list, audit::QUEUE, Some(audit::ITEMS - audit::QUEUE + audit::ITEM_BYTES));
                    }
                }
                let last = &state.last;
                let stable = (last.flags ^ uniform.flags) & (15 << VIEW_FOREST_SHIFT) == 0
                    && last.glow[1] == uniform.glow[1] && last.lod_scale == uniform.lod_scale
                    && last.weather.reserved == uniform.weather.reserved && last.frame.wrapping_add(1) == uniform.frame;
                if period >= 2 && stable && may_rest_groves(view) {
                    uniform.flags |= if period >= 4 { VIEW_GROVE_FOUR } else { VIEW_GROVE_TWO };
                } else if period >= 2 {
                    let start = u64::from(BRICK_RECORDS + VISIBLE_CAP * 4) * 4;
                    encoder.clear_buffer(&scene.raster_list, start, None);
                }
            }
            let targets = &mut state.resources;
            targets.jitter_ndc = jitter;
            targets.video = self.video;
            #[cfg(not(target_arch = "wasm32"))]
            {
                targets.evaluation = None;
                targets.interpolation = None;
            }
            let previous_pick = (view.pick_strands && targets.strands_answer && self.picks.records_view(view_index)).then(|| {
                let previous = targets.strand_pick_view.get_or_insert_with(|| uniform_buffer(&self.gpu, "view of the drawn hair", size_of::<GpuView>() as u64)).clone();
                self.gpu.queue.write_buffer(&previous, 0, bytemuck::bytes_of(state.last.as_ref()));
                previous
            });
            self.gpu.queue.write_buffer(&targets.uniform, 0, bytemuck::bytes_of(&uniform));
            if let Some(frozen) = &targets.frozen {
                self.gpu.queue.write_buffer(&frozen.uniform, 0, bytemuck::bytes_of(&view::frozen_now(&frozen.view, &uniform)));
            }
            // With the planes of the camera, so that culling by the view can be turned off and on while it is held.
            *state.last = GpuView { planes: view::planes(&view.camera, size), ..uniform };
            self.uploads.lights_of(encoder, scene, view_index);
            let bvh_levels = passes.stream.bvh_levels();
            let mut ctx = FrameContext {
                gpu: &self.gpu,
                encoder: Commands::new(&self.gpu, encoder).in_parts(&mut self.closing),
                scene: &mut *scene,
                targets: &mut *targets,
                world,
                view,
                view_index,
                frame: self.frame,
                bvh_levels,
                hardware,
                software,
            };
            if let Some(previous) = &previous_pick {
                self.picks.record(&mut ctx, Some(previous));
            }
            ctx.targets.hair_strands = 0;
            start_strand_picking(&mut ctx);
            #[cfg(not(target_arch = "wasm32"))]
            let sample = world.views.len() == 1 && inputs.frame > 0 && scene_frame == Some(inputs.frame)
                && inputs.frame == crate::trial::BRICK_COUNTS.get() as u32;
            let mut before = |step: Step, ctx: &mut FrameContext<'_>| {
                // Lighting is complete. Later passes reuse the light masks and material buffers.
                #[cfg(not(target_arch = "wasm32"))]
                if sample && matches!(step, Step::Sky) {
                    state.surfaces = surfaces::Snapshot::record(ctx);
                }
                if let Some(before) = &mut self.before {
                    before(step, &mut ctx.encoder, ctx.scene);
                }
            };
            match &mut self.timing {
                Some(timing) => timing.record(passes, &mut ctx, &mut before),
                None => frame::record(passes, &mut ctx, &mut before),
            }
            if view.debug == DebugView::Clusters {
                self.painter.get_or_insert_with(|| Painter::new(&self.gpu)).record(&mut ctx);
            }
            passes.debug.frustum(&mut ctx);
            let picture = passes.debug.outline(&mut ctx);
            self.picks.record(&mut ctx, None);
            self.stats.hair_strands += ctx.targets.hair_strands;
            layers.set(view.layer, picture);
            (state.jitter, state.age) = (jitter, state.age.saturating_add(u32::from(!again)));
            (self.stats.hardware, self.stats.software) = (hardware, software);
        }
        if let Some(timing) = &mut self.timing {
            timing.end(encoder);
        }
        passes.gi.pace.frame_ends(encoder);
        self.picks.end(encoder);
        #[cfg(not(target_arch = "wasm32"))]
        { self.stats.rays = passes.light.rays.stats; }
        self.stats.shadows_waiting = passes.shadow.is_waiting();
        self.stats.instances = world.instances.len() as u32;
        self.stats.error_px = error_px;
        self.stats.left_out = passes.cull.left_out().and_then(|left_out| left_out.counted());
        let brings = !world.meshes.is_empty() || !world.textures.is_empty();
        self.gpu.start.goes_on(&mut self.calm, brings, passes.is_making());
        self.closing.submit(&self.gpu, encoder);
    }

    /// For a world that looks like the last one: answers picks and draws the line round what is marked, both from
    /// what the last frame left, and leaves the scene undrawn. So it takes next to no time, also while the GPU has
    /// turned its clock down because nothing moved. `false` when only a whole frame will do, which is so with
    /// several views, as they share the list of what is visible.
    pub fn touch_up(
        &mut self,
        encoder: &mut horizon_gpu::CommandEncoder,
        world: &RenderWorld3D,
        layers: &mut GpuLayers,
    ) -> bool {
        let (Some((scene, passes)), [view], [state]) = (&mut self.scene, &world.views[..], &mut self.views[..]) else {
            return false;
        };
        if state.age == 0 || state.resources.resolution.mode != crate::Reconstruction3D::Native
            || view.settings.reconstruction != crate::Reconstruction3D::Native || state.resources.size != view::render_size(view) {
            return false;
        }
        let kernels = passes.material.ready_kernels(&self.gpu, &world.materials);
        self.uploads.world(&self.gpu, scene, world, kernels);
        self.picks.ask(&self.gpu, world, &self.sizes);
        let bvh_levels = passes.stream.bvh_levels();
        let mut ctx = FrameContext {
            gpu: &self.gpu,
            encoder: Commands::new(&self.gpu, encoder),
            scene,
            targets: &mut state.resources,
            world,
            view,
            view_index: 0,
            frame: self.frame,
            bvh_levels,
            hardware: self.stats.hardware,
            software: self.stats.software,
        };
        let picture = passes.debug.outline(&mut ctx);
        self.picks.record(&mut ctx, None);
        layers.set(view.layer, picture);
        drop(ctx);
        self.picks.end(encoder);
        true
    }

    /// Asks for the answers to the picks of the last frame, once that is submitted. [`prepare`](Self::prepare) does
    /// it too.
    pub fn receive_picks(&mut self) {
        self.picks.receive();
    }

    /// The next world may come from another scene, so nothing of the last one is drawn any more and all handles are free.
    /// Pipelines and buffers stay. The next world has to name all of its meshes. Those that the last one had too, the very
    /// same [`MeshAsset`](horizon_nanite::MeshAsset), are still on the card and are drawn at once. Textures stay where they
    /// are, and whoever gives out their handles may go on with them, see [`texture_layers`](Self::texture_layers).
    pub fn forget_scene(&mut self) {
        let Some((scene, passes)) = &mut self.scene else { return };
        passes.gi.forget();
        passes.probe.forget();
        passes.shadow.forget();
        #[cfg(not(target_arch = "wasm32"))]
        {
            passes.light.rays = Default::default();
            self.stats.rays = Default::default();
        }
        passes.particles.forget();
        if crate::trial::KEEP_SCENE.on() {
            passes.stream.leave(&self.gpu, scene);
        } else {
            passes.stream = crate::stream::Stream::new(&self.gpu);
            // A mesh without a record draws nothing, and a page that isn't in the table isn't read. What reports
            // of older frames say about pages goes with the old stream.
            let write = |buffer: &horizon_gpu::Buffer, bytes: &[u8]| self.gpu.queue.write_buffer(buffer, 0, bytes);
            write(&scene.meshes, bytemuck::cast_slice(&vec![GpuMesh::zeroed(); scene.capacity.meshes as usize]));
            let mut table = vec![NONE; scene.capacity.virtual_pages as usize];
            table.resize(table.len() * 2, 0);
            write(&scene.page_table, bytemuck::cast_slice(&table));
        }
        self.uploads.epoch = 0;
        self.views.clear();
        self.pressure = Pressure::default();
        self.forest = Default::default();
        self.forecast.forget();
    }

    /// Layers that the texture arrays have on the card now, in the order of
    /// [`RenderWorld3D::texture_layers`].
    pub fn texture_layers(&self) -> [u32; crate::TEXTURE_ARRAYS] {
        self.scene.as_ref().map(|(_, passes)| passes.material.map_layers()).unwrap_or_default()
    }

    /// The clusters that the last view of the last frame has drawn, as instance and cluster, in order. Waits for the GPU.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn drawn_clusters(&self) -> Vec<[u32; 2]> {
        let scene = &self.scene.as_ref().expect("a frame was drawn").0;
        let read = |buffer: &horizon_gpu::Buffer| -> Vec<u32> {
            let copy = Late::new(&self.gpu, "read back for a test", buffer.size());
            let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
            encoder.copy_buffer_to_buffer(buffer, 0, &copy.buffer, 0, buffer.size());
            self.gpu.queue.submit([encoder.finish()]);
            copy.state.store(Late::RECORDED, Ordering::Release);
            copy.map();
            self.gpu.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
            copy.take(bytemuck::pod_collect_to_vec).unwrap().unwrap()
        };
        let count = read(&scene.counters)[C_VISIBLE as usize] as usize;
        let mut drawn: Vec<[u32; 2]> = read(&scene.visible_clusters).chunks_exact(2).take(count).map(|pair| [pair[0], pair[1]]).collect();
        drawn.sort_unstable();
        drawn
    }

    /// Two or three frames old. Never waits for the GPU.
    pub fn stats(&self) -> &Stats3D {
        &self.stats
    }

    /// What it holds in main memory, by kind and in bytes. For a log, not for every frame.
    pub fn holds(&self) -> Vec<(&'static str, u64)> {
        self.scene.as_ref().map(|(_, passes)| passes.stream.held()).unwrap_or_default()
    }

    /// For a tool that compares pictures. A game never calls it.
    pub fn hold_still(&mut self, held: HeldStill) {
        self.held = held;
    }

    /// Calls something before each step from now on, for a tool that keeps what a later step overwrites.
    pub fn before_steps(&mut self, before: Option<BeforeStep>) {
        self.before = before;
    }

    /// The buffers all views share, for tools that measure or check a frame. `None` before the first one.
    pub fn scene(&self) -> Option<&SceneResources> {
        self.scene.as_ref().map(|(scene, _)| &**scene)
    }

    /// What was drawn of each field of grass in a view of the last frame, see [`Grass::draws`](crate::grass::Grass::draws).
    pub fn grass_draws(&self, view: usize) -> impl Iterator<Item = &horizon_gpu::Buffer> {
        self.scene.iter().flat_map(move |(_, passes)| passes.grass.draws(view))
    }

    /// The textures of a view of the last frame, for the same tools.
    pub fn targets(&self, view: usize) -> Option<&ViewResources> {
        self.views.get(view).map(|view| &view.resources)
    }

    /// Fills [`Stats3D::gpu_ms`] from now on, or stops it. Every step then ends before the next one starts,
    /// so a frame takes a little longer. Does nothing on a device without timestamps.
    pub fn time_steps(&mut self, on: bool) {
        if !on || !self.gpu.caps.timestamps {
            self.timing = None;
            self.stats.gpu_ms.clear();
            self.stats.gpu_parts.clear();
        } else if self.timing.is_none() {
            self.timing = Some(Timing::default());
        }
    }

    /// The entity under a pixel of a view, counted in [`View3D::extent`], from the visibility buffer of the
    /// next frame. Answers a few frames later. Only the last 16 picks are answered.
    pub fn pick(&mut self, view: usize, pixel: [u32; 2]) -> PickTicket {
        self.picks.start(view, pixel)
    }

    /// The answer to a pick. Once it is not `Pending` the ticket is used up.
    pub fn picked(&mut self, ticket: PickTicket) -> PickAnswer {
        // Lets the callback run even when no more frames are drawn.
        let _ = horizon_graphics::poll(&self.gpu.device, horizon_gpu::PollType::Poll);
        self.picks.answer(ticket)
    }
}

/// Adds up what the views say.
fn read_counters<'a>(stats: &mut Stats3D, views: impl Iterator<Item = &'a [u32; COUNTER_WORDS as usize]>) {
    (stats.instances_seen, stats.instances_put_off) = (0, 0);
    stats.clusters_tested = 0;
    stats.clusters_hardware = 0;
    stats.clusters_software = 0;
    stats.clusters_first = 0;
    stats.triangles = 0;
    stats.triangles_of_cubes = 0;
    stats.vegetation_clusters = [0; 3];
    stats.shadow_pages_drawn = 0;
    stats.shadow_overflow = 0;
    stats.overflow = 0;
    for counters in views {
        let at = |slot: u32| counters[slot as usize];
        // The first level of the first pass has a node for each instance that it lets through.
        stats.instances_seen += at(C_NODES_P1);
        stats.instances_put_off += at(C_OCCLUDED_INSTANCES);
        stats.clusters_tested += at(C_CLUSTERS) + at(C_CLUSTERS + 1);
        stats.clusters_hardware += at(C_RASTER + BIN_OPAQUE) + at(C_RASTER + BIN_MASKED);
        stats.clusters_software += at(C_RASTER + BIN_SOFTWARE);
        stats.clusters_first += (BIN_OPAQUE..=BIN_SOFTWARE).map(|bin| at(C_RASTER_P1 + bin)).sum::<u32>();
        stats.triangles += at(C_TRIANGLES);
        stats.triangles_of_cubes += at(C_CUBES);
        stats.shadow_overflow |= at(crate::shadow::C_SHADOW_OVERFLOW);
        stats.shadow_pages_drawn += at(crate::shadow::C_SHADOW_PAGES);
        for (i, count) in stats.vegetation_clusters.iter_mut().enumerate() {
            *count += at(C_VEGETATION + i as u32);
        }
        stats.overflow |= at(C_OVERFLOW);
    }
}

/// How full the fullest list of a view was that a larger error can help, 1 for one that had no room left.
fn fullest(counters: &[u32; COUNTER_WORDS as usize]) -> f32 {
    let share = |slot: u32, capacity: u32| counters[slot as usize] as f32 / capacity as f32;
    let at = |slot: u32| counters[slot as usize];
    // The first nodes of all instances in view are there with any error, so everything coarser wouldn't help them. Of those
    // that were hidden, some come back into the first list of the second pass, which also has the hidden nodes of all levels.
    // Those do get fewer. The list has at least so many of them, and they have the room that the instances may leave.
    let hidden = at(C_OCCLUDED_INSTANCES);
    let back = at(C_NODES_P2).saturating_sub(hidden);
    let back_share = back as f32 / QUEUE_CAP.saturating_sub(hidden).max(1) as f32;
    let is_first = |level: u32| level == C_NODES_P1 || level == C_NODES_P2;
    let nodes = (C_NODES_P1..C_OCCLUDED_INSTANCES).filter(|level| !is_first(*level)).map(|level| share(level, QUEUE_CAP)).fold(back_share, f32::max);
    let clusters = share(C_CLUSTERS, CLUSTER_CAP).max(share(C_CLUSTERS + 1, CLUSTER_CAP));
    let lists = nodes.max(clusters).max(share(C_VISIBLE, VISIBLE_CAP));
    // One bit stands for all lists of nodes. It says nothing if it may come from too many instances.
    let is_full = |slot: u32| at(slot) >= QUEUE_CAP;
    let too_many = is_full(C_NODES_P1) || is_full(C_OCCLUDED_INSTANCES) || is_full(C_NODES_P2) && back == 0;
    let overflow = at(C_OVERFLOW) & if too_many { !1 } else { !0 };
    if overflow != 0 { lists.max(1.0) } else { lists }
}

/// Makes everything coarser while a list or the page heap is about to overflow.
struct Pressure {
    /// So that the lists have room.
    lists: f32,
    /// Counts show a list is nearly full or will be by the time its next counts arrive.
    /// Only then may detail fall below the chosen pixel limit.
    full: bool,
    /// So that the page heap has.
    heap: f32,
    /// Frames in which pages were missing and the heap had no room, with the pauses of up to [`PAUSE`](Self::PAUSE) between them.
    starved: u32,
    /// Frames since the last of them.
    since: u32,
    /// `heap` and the pages in use when it last began to fall. It is forgotten once that has turned out well.
    from: Option<(f32, u32)>,
    /// The same of a time when it turned out badly: with a finer picture than this, pages were missing again.
    floor: Option<(f32, u32)>,
    /// Frames at the floor, and after how many of them a finer picture is tried again with two thirds of the heap free.
    held: u32,
    wait: u32,
    /// Frames in a row in which `heap` stayed as it was and nothing was missing.
    calm: u32,
    /// Frames whose counts still are of something else than what is shown.
    old: u32,
    /// How full the fullest list was the last time.
    before: f32,
}

impl Default for Pressure {
    fn default() -> Self {
        Self {
            lists: 1.0,
            full: false,
            heap: 1.0,
            starved: 0,
            since: 0,
            from: None,
            floor: None,
            held: 0,
            wait: Self::HELD,
            calm: 0,
            old: 0,
            before: 0.0,
        }
    }
}

impl Pressure {
    /// A camera that turns quickly asks for pages that then replace others. Only a heap that stays short
    /// after this many frames is too small.
    const STARVED: u32 = 30;
    /// Shadows that were drawn while something was missing look again in every 16th frame. What comes back sooner than this is the
    /// same shortage.
    const PAUSE: u32 = 24;
    /// Frames at the floor until it is known that it belongs to what is seen.
    const HELD: u32 = 300;
    /// The part of the heap that may be free without anything getting finer. Where the error comes to rest it lies
    /// between none and this, so a still picture asks for nothing.
    const SPARE: f32 = 0.2;
    /// Frames after which it is sure that everything fits. Shadows are drawn a few at a time, so they ask late.
    const CALM: u32 = 120;
    /// More would leave nothing but the roots.
    const MOST: f32 = 64.0;
    /// Frames from a picture to its counts.
    const LATE: u32 = 4;

    fn coarser(&self) -> f32 {
        self.lists.max(self.heap)
    }

    /// Keep the chosen brick size under the ordinary triangle budget. Once a list is
    /// nearly full, allow the same relief for bricks as for triangles. Otherwise
    /// dividing the error by the fixed pixel limit cancels the response to pressure.
    fn brick_limit(&self, pixels: f32) -> f32 {
        if self.full { pixels * self.lists } else { pixels }
    }

    /// A nearby cell may cover two pixels including raster growth and the overlap between levels.
    /// When the lists are nearly full this limit must rise with the ordinary one, or the same leaves
    /// fill the lists at every error. Cancel the brick multiplier from `errors_of` at the triangle
    /// transition so a larger view error never tightens this cut.
    fn near_scale(&self, focal: f32, overlap: f32, cubes: f32, responsive: bool) -> f32 {
        let limit = near_limit(overlap);
        let pixels = if responsive { self.brick_limit(limit) * cubes.max(1.0) } else { limit };
        focal / pixels
    }

    /// Something else is in view from the next frame on, and with this error it fits. After a cut nothing of the old
    /// error matters any more.
    fn expect(&mut self, coarser: f32, cut: bool) {
        self.full &= !cut;
        if cut || coarser > self.lists {
            self.lists = coarser;
            self.old = Self::LATE;
        }
    }

    /// Forecasts, and what lists may grow to, make nothing coarser than what the budgets of all views have
    /// [`left`](Budget::left).
    fn limit(&mut self, left: f32) {
        if !self.full {
            self.lists = self.lists.min(left.max(1.0));
        }
    }

    /// Whether [`update_heap`](Self::update_heap) would do something else with another number of free pages.
    fn needs_free(&self, missing: u32) -> bool {
        missing > 0 || self.heap > 1.0
    }

    /// Whether the heap has no room for what is missing. Pages that are used by turns throw each other out, and each of them finds
    /// room.
    fn is_short([missing, again]: [u32; 2], free: u32) -> bool {
        missing > 0 && (free == 0 || again > 0)
    }

    /// `missing` pages were asked for and aren't there, of which `again` had been thrown out just before, and `free` of the `most`
    /// that the heap can have are not in use. With `is_sudden` a view shows something else than in the frame before.
    ///
    /// What a scene needs doesn't fall evenly with the error. Many meshes of a kind change their level at nearly the same one,
    /// and shadows that are drawn no longer use their pages. So more than [`SPARE`](Self::SPARE) can be free with one error and
    /// far too little with the next finer one, and a still picture would go to and fro between them for ever. Whoever has
    /// tried that once stays at the coarser one until less is in use than when it was tried.
    ///
    /// The floor may be of another picture, as after a door that opened and closed. So it goes when after a while more is in use
    /// than when it was found, and where two thirds of the heap are free a finer picture is tried now and then, each time after
    /// twice as long.
    fn update_heap(&mut self, [missing, again]: [u32; 2], free: u32, most: u32, is_sudden: bool) {
        let used = most.saturating_sub(free);
        let before = self.heap;
        if is_sudden {
            (self.from, self.floor, self.wait) = (None, None, Self::HELD);
        }
        let is_short = Self::is_short([missing, again], free);
        self.since = if is_short { 0 } else { self.since.saturating_add(1) };
        self.starved = if is_short || self.starved > 0 && self.since < Self::PAUSE { self.starved + 1 } else { 0 };
        let most = most.max(1) as f32;
        let spare = free as f32 / most - Self::SPARE;
        // An answer comes some frames late, and a page counts as in use for some more, so each step is a small part of
        // the way.
        if self.starved >= Self::STARVED {
            if self.starved == Self::STARVED {
                self.floor = self.from.take().filter(|(error, _)| self.heap < *error);
                if self.floor.is_some() {
                    self.wait = self.wait.saturating_mul(2);
                }
            }
            self.held = 0;
            if is_short {
                self.heap *= (1.0 + missing as f32 / most).powf(0.05).max(1.002);
            }
        } else if spare > 0.0 {
            // At the floor a tenth less in use says that something else is in view. More may only be what hasn't gone yet.
            let is_less = |a: u32, b: u32| u64::from(a) * 10 < u64::from(b) * 9;
            if let Some((_, then)) = self.floor.filter(|(error, _)| self.heap <= *error) {
                self.held += 1;
                let is_other = is_less(used, then) || self.held >= Self::HELD && is_less(then, used);
                if is_other || self.held >= self.wait && free as f32 * 1.5 > most {
                    (self.floor, self.held) = (None, 0);
                }
            }
            let least = self.floor.map_or(1.0, |(error, _)| error);
            if self.heap > least {
                self.from.get_or_insert((self.heap, used));
                self.heap = (self.heap / (1.002 + 0.02 * spare)).max(least);
            }
        }
        self.heap = self.heap.clamp(1.0, Self::MOST);
        self.calm = if missing == 0 && self.heap == before { self.calm + 1 } else { 0 };
        if self.calm >= Self::CALM {
            if self.floor.is_none() {
                self.wait = Self::HELD;
            }
            self.from = None;
        }
    }

    /// `fullest` is how full the fullest list was.
    fn update(&mut self, fullest: f32, anticipate: bool) {
        if self.old > 0 {
            self.old -= 1;
            self.before = fullest;
            return;
        }
        // The counts are some frames old. What will be in the lists now if they went on growing as they did?
        let growth = if self.before > 0.0 { (fullest / self.before).clamp(1.0, 1.5) } else { 1.0 };
        let now = fullest * growth.powi(Self::LATE as i32);
        self.before = fullest;
        // A forest can already be at its pixel limit. If the list is growing, waiting for a count
        // above 80% can lose the next four frames. Ignore large relative changes in sparse views.
        self.full |= fullest > 0.8 || (anticipate && fullest > 0.5 && now > 0.8);
        self.lists = match fullest {
            // Fast enough for a list that is full to have room when the first answer is there.
            _ if now > 0.8 => self.lists * (now / 0.7).powf(0.4).min(1.26),
            // Slower than it rises, or it would swing. Four frames in which nothing is known don't fill a list.
            _ if fullest < 0.15 => self.lists / 1.26,
            _ if fullest < 0.3 => self.lists / 1.05,
            _ if fullest < 0.6 => self.lists / 1.005,
            _ => self.lists,
        }
        .clamp(1.0, Self::MOST);
        self.full &= self.lists > 1.0;
    }
}

/// What is in the buffers that the world fills.
#[derive(Default)]
struct Uploads {
    /// Of the world whose instances are uploaded.
    epoch: u64,
    instance_materials: Mirror<u32>,
    materials: Mirror<GpuMaterial>,
    /// The lists of tiles that had a shader at the last upload, one bit each.
    kernels: u32,
    /// The lights of every view, relative to its camera, in turn.
    light_scratch: Vec<GpuLight>,
    light_buffer: Option<horizon_gpu::Buffer>,
    lights: usize,
    told: bool,
    told_lights: bool,
}

impl Uploads {
    /// `kernels` are the lists of tiles that have a shader, see `Material::ready_kernels`.
    fn world(&mut self, gpu: &Gpu, scene: &mut SceneResources, world: &RenderWorld3D, kernels: u32) {
        let needed = world.instances.len().min(MAX_INSTANCES) as u32;
        let follows = self.epoch != 0 && (self.epoch..=self.epoch + 1).contains(&world.epoch);
        let mut whole = world.epoch == 0 || !follows;
        // Everything is written again, so nothing of the old buffer is kept.
        if let Some(count) = larger::<GpuInstance>(gpu, scene.capacity.instances, needed) {
            scene.instances = storage_buffer(gpu, "instances", u64::from(count) * size_of::<GpuInstance>() as u64);
            scene.capacity.instances = count;
            scene.changed();
            whole = true;
        }
        let room = scene.capacity.instances.min(needed);
        if (room as usize) < world.instances.len() && !std::mem::replace(&mut self.told, true) {
            let why = if needed == room { "the limit per scene is reached" } else { "the device doesn't support larger buffers" };
            log_warning!("Only {room} of {} instances are rendered: {why}.", world.instances.len());
        }
        let write = |first: u32, end: u32| {
            let items = &world.instances[first as usize..end as usize];
            if !items.is_empty() {
                let at = u64::from(first) * size_of::<GpuInstance>() as u64;
                gpu.queue.write_buffer(&scene.instances, at, bytemuck::cast_slice(items));
            }
        };
        if whole {
            write(0, room);
            scene.glass_seen.follow(world, room, None);
        } else if world.epoch != self.epoch {
            for range in joined(&world.moved, (NEAR / size_of::<GpuInstance>()) as u32) {
                write(range.start.min(room), range.end.min(room));
            }
            scene.glass_seen.follow(world, room, Some(&world.moved));
        }
        self.epoch = world.epoch;

        if std::mem::replace(&mut self.kernels, kernels) != kernels {
            // The same list goes to the card in another way.
            self.materials.version = 0;
        }
        let shown = with_kernels(&world.materials, kernels);
        let materials = &mut scene.instance_materials;
        let grew = self.instance_materials.upload(
            gpu,
            "instance materials",
            materials,
            &mut scene.capacity.instance_materials,
            &world.instance_materials,
            world.material_versions[0],
        ) | self.materials.upload(
            gpu,
            "materials",
            &mut scene.materials,
            &mut scene.capacity.materials,
            &shown,
            world.material_versions[1],
        );
        if grew {
            scene.changed();
        }
        let seen = crate::fog::seen_environment(world);
        if scene.environment_now.replace(seen) != Some(seen) {
            gpu.queue.write_buffer(&scene.environment, 0, bytemuck::bytes_of(&seen));
        }
    }

    /// Lights are relative to the camera, and each view has its own. All views share the buffer the shaders
    /// read, so they are copied there one view after the other.
    fn lights(&mut self, gpu: &Gpu, scene: &mut SceneResources, world: &RenderWorld3D) {
        let by_place = crate::trial::LAMP_PLACES.on();
        if by_place {
            scene.lamps.follow(world);
        } else {
            scene.lamps.forget();
        }
        let lamps = scene.lamps.now(world);
        self.lights = lamps.len();
        if world.lights.len() > MAX_LIGHTS as usize && !std::mem::replace(&mut self.told_lights, true) {
            let which = if by_place { "nearest" } else { "first" };
            log_warning!("Only the {which} {MAX_LIGHTS} of {} lights are active, the maximum at a time.", world.lights.len());
        }
        if self.lights == 0 {
            return;
        }
        self.light_scratch.clear();
        for view in &world.views {
            let camera = view.camera.position;
            self.light_scratch.extend(lamps.iter().map(|light| {
                let position = (glam::Vec3::from(light.position) - camera).into();
                GpuLight { position, color: world.shares.of_lamp(light), ..*light }
            }));
        }
        let bytes: &[u8] = bytemuck::cast_slice(&self.light_scratch);
        if self.light_buffer.as_ref().is_none_or(|buffer| buffer.size() < bytes.len() as u64) {
            let bytes = (bytes.len() as u64).next_power_of_two();
            self.light_buffer = Some(storage_buffer(gpu, "lights of all views", bytes));
        }
        if let Some(buffer) = &self.light_buffer {
            gpu.queue.write_buffer(buffer, 0, bytes);
        }
    }

    fn lights_of(&self, encoder: &mut horizon_gpu::CommandEncoder, scene: &SceneResources, view: usize) {
        if let (Some(buffer), true) = (&self.light_buffer, self.lights > 0) {
            let bytes = (self.lights * size_of::<GpuLight>()) as u64;
            encoder.copy_buffer_to_buffer(buffer, view as u64 * bytes, &scene.lights, 0, bytes);
        }
    }
}

/// The materials as they can be drawn while only these lists of tiles have a shader.
pub(crate) fn with_kernels(materials: &[GpuMaterial], ready: u32) -> std::borrow::Cow<'_, [GpuMaterial]> {
    let is_missing = |material: &GpuMaterial| material.has_kernel() && ready >> material.list() & 1 == 0;
    if !materials.iter().any(is_missing) {
        return materials.into();
    }
    materials.iter().map(|material| if is_missing(material) { material.plain() } else { *material }).collect()
}

/// The next size of a buffer that is too small, unless it is as large as it can get.
fn larger<T>(gpu: &Gpu, capacity: u32, needed: u32) -> Option<u32> {
    if needed <= capacity {
        return None;
    }
    let limits = gpu.device.limits();
    let most = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size) / size_of::<T>() as u64;
    let count = u64::from(needed).next_power_of_two().min(most) as u32;
    (count > capacity).then_some(count)
}

/// A buffer whose content the CPU keeps too, to upload only what differs. For lists that rarely change.
struct Mirror<T> {
    held: Vec<T>,
    /// Which list that is, or 0 if nobody said.
    version: u64,
}

impl<T> Default for Mirror<T> {
    fn default() -> Self {
        Self { held: vec![], version: 0 }
    }
}

impl<T: Pod> Mirror<T> {
    /// Returns whether the buffer is another one now. A list of the same `version` as the last is the same, unless that is 0.
    fn upload(&mut self, gpu: &Gpu, label: &str, buffer: &mut horizon_gpu::Buffer, capacity: &mut u32, items: &[T], version: u64) -> bool {
        let known = version != 0 && version == self.version && crate::trial::KNOWN_LISTS.on();
        self.version = version;
        if known {
            return false;
        }
        let grown = larger::<T>(gpu, *capacity, items.len() as u32);
        if let Some(count) = grown {
            *buffer = storage_buffer(gpu, label, u64::from(count) * size_of::<T>() as u64);
            *capacity = count;
            self.held.clear();
        }
        let items = &items[..items.len().min(*capacity as usize)];
        for range in differences(&self.held, items) {
            let at = (range.start * size_of::<T>()) as u64;
            gpu.queue.write_buffer(buffer, at, bytemuck::cast_slice(&items[range.clone()]));
            // They come one behind the other, so what is new at the end only ever adds to the list.
            let old = self.held.len().min(range.end);
            self.held[range.start.min(old)..old].copy_from_slice(&items[range.start.min(old)..old]);
            self.held.extend_from_slice(&items[old.max(range.start)..range.end]);
        }
        grown.is_some()
    }
}

/// So many items are compared at a time, and uploaded if one of them is another. An upload of its own costs more than those
/// around it.
const PIECE: usize = 64;

/// Bytes between two pieces of a list that are sent along with them. Every write makes a buffer on the card, and costs the
/// processor as much as copying some ten thousand bytes.
const NEAR: usize = 16 << 10;

/// Sorted ranges without the gaps between them that are at most so long.
fn joined(ranges: &[std::ops::Range<u32>], near: u32) -> impl Iterator<Item = std::ops::Range<u32>> {
    let mut rest = ranges.iter().peekable();
    std::iter::from_fn(move || {
        let mut one = rest.next()?.clone();
        while let Some(next) = rest.next_if(|next| (one.start..=one.end.saturating_add(near)).contains(&next.start)) {
            one.end = one.end.max(next.end);
        }
        Some(one)
    })
}

/// The items of `new` that aren't in the same place in `old`, with some around them. Pieces that lie side by side are one.
fn differences<T: Pod>(old: &[T], new: &[T]) -> Vec<std::ops::Range<usize>> {
    let mut found: Vec<std::ops::Range<usize>> = vec![];
    let shared = old.len().min(new.len());
    for start in (0..shared).step_by(PIECE) {
        let range = start..(start + PIECE).min(shared);
        if bytemuck::cast_slice::<T, u8>(&old[range.clone()]) != bytemuck::cast_slice::<T, u8>(&new[range.clone()]) {
            put(&mut found, range);
        }
    }
    if shared < new.len() {
        put(&mut found, shared..new.len());
    }
    found
}

fn put(found: &mut Vec<std::ops::Range<usize>>, range: std::ops::Range<usize>) {
    match found.last_mut().filter(|last| last.end == range.start) {
        Some(last) => last.end = range.end,
        None => found.push(range),
    }
}

/// A buffer the GPU fills and the CPU reads when it is ready.
pub(crate) struct Late {
    pub(crate) buffer: horizon_gpu::Buffer,
    pub(crate) state: Arc<AtomicU8>,
}

impl Late {
    pub(crate) const FREE: u8 = 0;
    pub(crate) const RECORDED: u8 = 1;
    const MAPPING: u8 = 2;
    const READY: u8 = 3;
    const FAILED: u8 = 4;

    pub(crate) fn new(gpu: &Gpu, label: &str, size: u64) -> Self {
        let usage = horizon_gpu::BufferUsages::MAP_READ | horizon_gpu::BufferUsages::COPY_DST;
        let desc = horizon_gpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false };
        Self { buffer: gpu.device.create_buffer(&desc), state: Arc::new(AtomicU8::new(Self::FREE)) }
    }

    pub(crate) fn state(&self) -> u8 {
        self.state.load(Ordering::Acquire)
    }

    /// Call it when the commands that fill the buffer are submitted: a buffer that is being mapped can't be
    /// part of a submission.
    pub(crate) fn map(&self) {
        if self.state() == Self::RECORDED {
            self.state.store(Self::MAPPING, Ordering::Release);
            let state = self.state.clone();
            self.buffer.map_async(horizon_gpu::MapMode::Read, .., move |result| {
                state.store(if result.is_ok() { Self::READY } else { Self::FAILED }, Ordering::Release);
            });
        }
    }

    /// Reads it once. `None` while it isn't there, and when it never will be `Some(None)`.
    pub(crate) fn take<T>(&self, read: impl FnOnce(&[u8]) -> T) -> Option<Option<T>> {
        let answer = match self.state() {
            Self::READY => {
                let answer = self.buffer.get_mapped_range(..).ok().map(|bytes| read(&bytes));
                self.buffer.unmap();
                answer
            }
            Self::FAILED => None,
            _ => return None,
        };
        self.state.store(Self::FREE, Ordering::Release);
        Some(answer)
    }
}

/// Measures every step. An empty compute pass writes the time at which the work before it is done, which
/// works on every device that has timestamps at all.
#[derive(Default)]
struct Timing {
    queries: Option<(horizon_gpu::QuerySet, horizon_gpu::Buffer)>,
    copies: Vec<Times>,
    recording: Option<usize>,
    views: usize,
}

/// The times of one frame on their way.
struct Times {
    late: Late,
    /// What the steps of each view consisted of, see [`Parts`].
    parts: Vec<Vec<(usize, &'static str)>>,
}

impl Timing {
    /// Views after these are not measured.
    const VIEWS: usize = 4;
    const STEPS: usize = FRAME.len() + 1;
    /// How many pieces of steps are timed in a view.
    const PARTS: usize = 16;
    const MARKS: usize = Self::STEPS + Self::PARTS;
    /// Of each view in the buffer.
    const BYTES_A_VIEW: u64 = ((Self::MARKS * 8) as u64).next_multiple_of(horizon_gpu::QUERY_RESOLVE_BUFFER_ALIGNMENT);
    const BYTES: u64 = Self::VIEWS as u64 * Self::BYTES_A_VIEW;

    fn begin(&mut self, gpu: &Gpu, views: usize) {
        self.views = views.min(Self::VIEWS);
        self.queries.get_or_insert_with(|| {
            let queries = gpu.device.create_query_set(&horizon_gpu::QuerySetDescriptor {
                label: Some("3D steps"),
                ty: horizon_gpu::QueryType::Timestamp,
                count: (Self::VIEWS * Self::MARKS) as u32,
            });
            let usage = horizon_gpu::BufferUsages::QUERY_RESOLVE | horizon_gpu::BufferUsages::COPY_SRC;
            let label = Some("3D step times");
            let desc = horizon_gpu::BufferDescriptor { label, size: Self::BYTES, usage, mapped_at_creation: false };
            (queries, gpu.device.create_buffer(&desc))
        });
        self.recording = self.copies.iter().position(|copy| copy.late.state() == Late::FREE);
        if self.recording.is_none() && self.copies.len() < 4 {
            self.copies.push(Times { late: Late::new(gpu, "3D step times read-back", Self::BYTES), parts: vec![] });
            self.recording = Some(self.copies.len() - 1);
        }
        if let Some(at) = self.recording {
            self.copies[at].parts.clear();
        }
    }

    fn record(
        &mut self,
        passes: &mut Passes,
        ctx: &mut FrameContext<'_>,
        before: &mut dyn FnMut(Step, &mut FrameContext<'_>),
    ) {
        let recording = self.recording.filter(|_| ctx.view_index < self.views);
        let (Some((queries, _)), Some(recording)) = (&self.queries, recording) else {
            return frame::record(passes, ctx, before);
        };
        let first = (ctx.view_index * Self::MARKS) as u32;
        let parts = Parts { queries: queries.clone(), first: first + Self::STEPS as u32, most: Self::PARTS, step: 0, found: vec![] };
        ctx.targets.parts = Some(parts);
        mark(&mut ctx.encoder, queries, first);
        for (at, step) in FRAME.iter().enumerate() {
            if let Some(parts) = &mut ctx.targets.parts {
                parts.step = at;
            }
            before(*step, ctx);
            ctx.encoder.push_debug_group(step.name());
            passes.step(*step, ctx);
            ctx.encoder.pop_debug_group();
            mark(&mut ctx.encoder, queries, first + at as u32 + 1);
        }
        self.copies[recording].parts.push(ctx.targets.parts.take().map(|parts| parts.found).unwrap_or_default());
    }

    fn end(&mut self, encoder: &mut horizon_gpu::CommandEncoder) {
        let (Some((queries, times)), Some(copy)) = (&self.queries, self.recording.take()) else { return };
        let copy = &self.copies[copy];
        for (view, parts) in copy.parts.iter().enumerate() {
            // Only what was written. A device may wait for the others for ever.
            let first = (view * Self::MARKS) as u32;
            let marks = first..first + (Self::STEPS + parts.len()) as u32;
            encoder.resolve_query_set(queries, marks, times, view as u64 * Self::BYTES_A_VIEW);
        }
        encoder.copy_buffer_to_buffer(times, 0, &copy.late.buffer, 0, Self::BYTES);
        copy.late.state.store(Late::RECORDED, Ordering::Release);
    }

    fn receive(&mut self, queue: &horizon_gpu::Queue, stats: &mut Stats3D) {
        let ms = queue.get_timestamp_period() / 1e6;
        for copy in &self.copies {
            copy.late.map();
            copy.late.take(|bytes| {
                let ticks: &[u64] = bytemuck::cast_slice(bytes);
                let views = ticks.chunks_exact(Self::BYTES_A_VIEW as usize / 8).zip(&copy.parts);
                stats.gpu_ms.clear();
                stats.gpu_ms.extend(FRAME.iter().enumerate().map(|(at, step): (usize, &Step)| {
                    let sum: u64 = views.clone().map(|(t, _)| t[at + 1].saturating_sub(t[at])).sum();
                    (step.name(), sum as f32 * ms)
                }));
                stats.gpu_parts.clear();
                for (t, parts) in views {
                    let (steps, ends) = t.split_at(Self::STEPS);
                    parts::ticks(parts, steps, ends).for_each(|(name, ticks)| parts::add(&mut stats.gpu_parts, name, ticks as f32 * ms));
                }
            });
        }
    }
}

fn start_strand_picking(ctx: &mut FrameContext<'_>) {
    ctx.targets.strands_answer = false;
    if !ctx.view.pick_strands {
        ctx.targets.strand_ids = None;
        ctx.targets.strand_pick_view = None;
    }
}

/// `None` stands for a pixel without an answer yet.
struct PickSlot {
    ticket: u64,
    view: usize,
    pixel: [u32; 2],
    late: Option<Late>,
    stage: PickStage,
}

#[derive(Clone, Copy, PartialEq)]
enum PickStage {
    Free,
    /// Waits for the next frame.
    Asked,
    /// Part of the frame that is being recorded.
    Recording,
    Recorded,
    Drawn,
    Done(PickAnswer),
}

/// What `cs_pick` is told.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuPickAsk {
    pixel: [u32; 2],
    slot: u32,
    unused: [u32; 61],
}

/// What it says.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuPick {
    position: [f32; 3],
    hit: u32,
    normal: [f32; 3],
    instance: u32,
    entity: u32,
    strand: u32,
    unused: [u32; 2],
}

#[derive(Default)]
struct Picks {
    slots: Vec<PickSlot>,
    tickets: u64,
    pipeline: Option<PickPipeline>,
}

struct PickPipeline {
    pipeline: horizon_gpu::ComputePipeline,
    layouts: Vec<horizon_gpu::BindGroupLayout>,
    asks: horizon_gpu::Buffer,
    answers: horizon_gpu::Buffer,
    no_strands: Target,
}

const C: ShaderStages = ShaderStages::COMPUTE;
const F: ShaderStages = ShaderStages::FRAGMENT;

/// Slots of picks that are asked, drawn or not yet fetched.
const PICKS: usize = 16;

const PICK: PassDesc = PassDesc {
    entry: "cs_pick",
    also: &[],
    kind: PassKind::Compute,
    max_storage: 6,
    shader: &[COMMON, GEOMETRY, PICK_WGSL],
    groups: &[
        &[
            pass::uniform::<GpuView>(0, C),
            pass::texture_uint(1, C),
            pass::uniform_offset::<GpuPickAsk>(2, C),
            pass::storage_mut(3, C),
            pass::texture_uint(4, C),
            pass::texture_depth(5, C),
        ],
        &[pass::storage(0, C), pass::storage(1, C), pass::storage(2, C), pass::storage(3, C), pass::storage(4, C)],
    ],
};

const PICK_WGSL: &str = "
struct Ask { pixel: vec2<u32>, slot: u32 }
struct Pick { position: vec3<f32>, hit: u32, normal: vec3<f32>, instance: u32, entity: u32, strand: u32 }
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var visibility: texture_2d<u32>;
@group(0) @binding(2) var<uniform> ask: Ask;
@group(0) @binding(3) var<storage, read_write> picks: array<Pick>;
@group(0) @binding(4) var strand_ids: texture_2d<u32>;
@group(0) @binding(5) var pick_depth: texture_depth_2d;

/// Camera-relative, on the line that a pixel sees.
fn unproject(ndc: vec2<f32>, depth: f32) -> vec3<f32> {
    let p = view.inv_view_proj * vec4<f32>(ndc, depth, 1.0);
    return p.xyz / p.w;
}

@compute @workgroup_size(1)
fn cs_pick() {
    let seen = textureLoad(visibility, ask.pixel, 0).xy;
    var pick = Pick();
    let ndc = (vec2<f32>(ask.pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let strand = textureLoad(strand_ids, min(ask.pixel, textureDimensions(strand_ids, 0) - 1u), 0).xy;
    if strand.y != 0u {
        pick.position = unproject(ndc, textureLoad(pick_depth, ask.pixel, 0)) + view.camera_pos;
        pick.hit = 1u;
        pick.instance = strand.x;
        pick.entity = instances[strand.x].entity;
        pick.strand = strand.y;
    } else if seen.x != 0u {
        let item = visible_clusters[seen.x - 1u];
        let data = cluster_data(item.cluster);
        let v = triangle(item.cluster, data, seen.y).vertices;
        let world = instances[item.instance].world;
        let a = to_world(world, position(item.cluster, data, v.x)) - view.camera_pos;
        let b = to_world(world, position(item.cluster, data, v.y)) - view.camera_pos;
        let c = to_world(world, position(item.cluster, data, v.z)) - view.camera_pos;
        let near = unproject(ndc, 1.0);
        let along = unproject(ndc, 0.5) - near;
        let across = cross(b - a, c - a);
        var normal = across / max(length(across), 1e-30);
        if dot(normal, along) > 0.0 { normal = -normal; }
        // An edge-on triangle has no point under the pixel's centre. One of its corners is close enough.
        let slope = dot(normal, normalize(along));
        var at = a;
        if slope < -1e-4 { at = near + along * (dot(normal, a - near) / dot(normal, along)); }
        pick.position = at + view.camera_pos;
        pick.hit = 1u;
        pick.normal = normal;
        pick.instance = item.instance;
        pick.entity = instances[item.instance].entity;
    }
    picks[ask.slot] = pick;
}
";

fn geometry_entries(scene: &SceneResources) -> [horizon_gpu::BindGroupEntry<'_>; 5] {
    let buffers = [&scene.instances, &scene.headers, &scene.page_table, &scene.geometry_heap, &scene.visible_clusters];
    let mut at = 0;
    buffers.map(|buffer| {
        at += 1;
        horizon_gpu::BindGroupEntry { binding: at - 1, resource: buffer.as_entire_binding() }
    })
}

impl PickPipeline {
    fn new(gpu: &Gpu) -> Self {
        let layouts = PICK.bind_group_layouts(&gpu.device);
        let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some(PICK.entry),
            source: horizon_gpu::ShaderSource::Wgsl(PICK.source().into()),
        });
        let pipeline = gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
            label: Some(PICK.entry),
            layout: Some(&PICK.pipeline_layout(&gpu.device, &layouts)),
            module: &module,
            entry_point: Some(PICK.entry),
            compilation_options: Default::default(),
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        let asks = uniform_buffer(gpu, "picks asked", (PICKS * size_of::<GpuPickAsk>()) as u64);
        let answers = storage_buffer(gpu, "picks", (PICKS * size_of::<GpuPick>()) as u64);
        let no_strands = Target::new(gpu, "no visible strands", [1, 1], 1, horizon_gpu::TextureFormat::Rg32Uint, horizon_gpu::TextureUsages::empty());
        Self { pipeline, layouts, asks, answers, no_strands }
    }
}

impl Picks {
    fn start(&mut self, view: usize, pixel: [u32; 2]) -> PickTicket {
        self.tickets += 1;
        let at = (self.tickets as usize - 1) % PICKS;
        if at == self.slots.len() {
            let stage = PickStage::Free;
            self.slots.push(PickSlot { ticket: 0, view: 0, pixel: [0; 2], late: None, stage });
        }
        let slot = &mut self.slots[at];
        // The answer to a pick nobody fetched may still be on its way into the old buffer.
        slot.late.take_if(|late| late.state() != Late::FREE);
        (slot.ticket, slot.view, slot.pixel, slot.stage) = (self.tickets, view, pixel, PickStage::Asked);
        PickTicket(self.tickets)
    }

    fn answer(&mut self, ticket: PickTicket) -> PickAnswer {
        let slot = self.slots.iter_mut().find(|slot| slot.ticket == ticket.0 && slot.stage != PickStage::Free);
        let Some(slot) = slot else { return PickAnswer::Nothing };
        slot.receive();
        let PickStage::Done(answer) = slot.stage else { return PickAnswer::Pending };
        slot.stage = PickStage::Free;
        answer
    }

    /// The frame before is submitted.
    fn receive(&mut self) {
        for slot in &mut self.slots {
            if let (PickStage::Drawn, Some(late)) = (slot.stage, &slot.late) {
                late.map();
            }
            slot.receive();
        }
    }

    /// Tells the shader which pixels the frame that starts is asked about.
    fn ask(&mut self, gpu: &Gpu, world: &RenderWorld3D, sizes: &[crate::upscale::Choice]) {
        if self.slots.iter().all(|slot| slot.stage != PickStage::Asked) {
            return;
        }
        let pipeline = self.pipeline.get_or_insert_with(|| PickPipeline::new(gpu));
        for (at, slot) in self.slots.iter_mut().enumerate().filter(|(_, slot)| slot.stage == PickStage::Asked) {
            let inside = |view: &&View3D| slot.pixel[0] < view.extent[0] && slot.pixel[1] < view.extent[1];
            let Some(view) = world.views.get(slot.view).filter(inside) else {
                slot.stage = PickStage::Done(PickAnswer::Nothing);
                continue;
            };
            let size = sizes.get(slot.view).map_or_else(|| view::render_size(view), |choice| choice.resolution().rendered);
            let rendered = |axis: usize| {
                (u64::from(slot.pixel[axis]) * u64::from(size[axis]) / u64::from(view.extent[axis])) as u32
            };
            let ask = GpuPickAsk { pixel: [rendered(0), rendered(1)], slot: at as u32, unused: [0; 61] };
            gpu.queue.write_buffer(&pipeline.asks, (at * size_of::<GpuPickAsk>()) as u64, bytemuck::bytes_of(&ask));
            slot.late.get_or_insert_with(|| Late::new(gpu, "pick read-back", size_of::<GpuPick>() as u64));
            slot.stage = PickStage::Recording;
        }
    }

    fn records_view(&self, view: usize) -> bool {
        self.slots.iter().any(|slot| slot.stage == PickStage::Recording && slot.view == view)
    }

    fn record(&mut self, ctx: &mut FrameContext<'_>, previous: Option<&horizon_gpu::Buffer>) {
        let view = ctx.view_index;
        let here = |slot: &PickSlot| slot.stage == PickStage::Recording && slot.view == view;
        let (Some(pipeline), true) = (&self.pipeline, self.slots.iter().any(here)) else { return };
        let ask = horizon_gpu::BufferBinding {
            buffer: &pipeline.asks,
            offset: 0,
            size: std::num::NonZeroU64::new(size_of::<GpuPickAsk>() as u64),
        };
        let entry = |binding, resource| horizon_gpu::BindGroupEntry { binding, resource };
        let strands = ctx.targets.strand_ids.as_ref().filter(|_| ctx.view.pick_strands && ctx.targets.strands_answer).unwrap_or(&pipeline.no_strands);
        let own = ctx.gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some("pick"),
            layout: &pipeline.layouts[0],
            entries: &[
                entry(0, previous.unwrap_or(&ctx.targets.uniform).as_entire_binding()),
                entry(1, horizon_gpu::BindingResource::TextureView(if previous.is_some() { &pipeline.no_strands.view } else { &ctx.targets.visibility.view })),
                entry(2, horizon_gpu::BindingResource::Buffer(ask)),
                entry(3, pipeline.answers.as_entire_binding()),
                entry(4, horizon_gpu::BindingResource::TextureView(&strands.view)),
                entry(5, horizon_gpu::BindingResource::TextureView(&ctx.targets.depth.view)),
            ],
        });
        let geometry = ctx.gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some("pick geometry"),
            layout: &pipeline.layouts[1],
            entries: &geometry_entries(ctx.scene),
        });
        let pass = ctx.encoder.compute("picks");
        pass.set_pipeline(&pipeline.pipeline);
        pass.set_bind_group(1, &geometry, &[]);
        for (at, slot) in self.slots.iter_mut().enumerate().filter(|(_, slot)| here(slot)) {
            pass.set_bind_group(0, &own, &[(at * size_of::<GpuPickAsk>()) as u32]);
            pass.dispatch_workgroups(1, 1, 1);
            slot.stage = PickStage::Recorded;
        }
    }

    fn end(&mut self, encoder: &mut horizon_gpu::CommandEncoder) {
        let Some(pipeline) = &self.pipeline else { return };
        let bytes = size_of::<GpuPick>() as u64;
        for (at, slot) in self.slots.iter_mut().enumerate().filter(|(_, slot)| slot.stage == PickStage::Recorded) {
            if let Some(late) = &slot.late {
                encoder.copy_buffer_to_buffer(&pipeline.answers, at as u64 * bytes, &late.buffer, 0, bytes);
                late.state.store(Late::RECORDED, Ordering::Release);
            }
            slot.stage = PickStage::Drawn;
        }
    }
}

impl PickSlot {
    fn receive(&mut self) {
        let answer = |bytes: &[u8]| {
            let pick: GpuPick = bytemuck::pod_read_unaligned(bytes);
            match pick.hit {
                0 => PickAnswer::Nothing,
                _ => PickAnswer::Hit(Pick3D {
                    entity: pick.entity,
                    instance: pick.instance,
                    position: pick.position.into(),
                    normal: pick.normal.into(),
                    strand: (pick.strand != 0).then(|| StrandAt {
                        number: (pick.strand & 0xffff) - 1,
                        along: {
                            let code = (pick.strand >> 16).min(65534) as f32;
                            code / (65535.0 - code)
                        },
                    }),
                }),
            }
        };
        if self.stage == PickStage::Drawn
            && let Some(answer) = self.late.as_ref().and_then(|late| late.take(answer))
        {
            self.stage = PickStage::Done(answer.unwrap_or(PickAnswer::Nothing));
        }
    }
}

/// Draws a color of its own for every cluster over the layer, for [`DebugView::Clusters`].
struct Painter {
    pipeline: horizon_gpu::RenderPipeline,
    layouts: Vec<horizon_gpu::BindGroupLayout>,
}

const PAINT: PassDesc = PassDesc {
    entry: "vs_paint",
    also: &["fs_paint"],
    kind: PassKind::Draw,
    max_storage: 5,
    shader: &[COMMON, TYPES, GEOMETRY, PAINT_WGSL],
    groups: &[
        &[pass::uniform::<GpuView>(0, F), pass::texture_uint(1, F), pass::uniform::<GpuEnvironment>(2, F)],
        &[pass::storage(0, F), pass::storage(1, F), pass::storage(2, F), pass::storage(3, F), pass::storage(4, F)],
    ],
};

/// The passes that aren't in the lists of the folders.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) const OWN_PASSES: [&PassDesc; 2] = [&PICK, &PAINT];

const PAINT_WGSL: &str = "
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var visibility: texture_2d<u32>;
@group(0) @binding(2) var<uniform> environment: GpuEnvironment;

@vertex
fn vs_paint(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(vec2<f32>(vec2<u32>(i & 1u, i >> 1u)) * 4.0 - 1.0, 0.0, 1.0);
}

fn color_of(id: u32) -> vec3<f32> {
    var h = id * 0x9e3779b1u;
    h = (h ^ (h >> 15u)) * 0x85ebca77u;
    return 0.15 + 0.75 * vec3<f32>(vec3<u32>(h, h >> 8u, h >> 16u) & vec3<u32>(255u)) / 255.0;
}

fn under_the_sun(normal: vec3<f32>) -> f32 {
    var sun = max(dot(normal, -environment.sun_direction), 0.0);
    if dot(environment.sun_color, vec3<f32>(1.0)) == 0.0 { sun = 0.0; }
    return 0.25 + 0.12 * normal.y + 0.75 * sun;
}

@fragment
fn fs_paint(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let seen = textureLoad(visibility, vec2<u32>(at.xy), 0).xy;
    var color = mix(vec3<f32>(0.30, 0.42, 0.58), vec3<f32>(0.08, 0.13, 0.24), at.y * view.viewport.w);
    if (environment.flags & 3u) == 2u { color = unpack4x8unorm(environment.flags >> 8u).rgb; }
    if seen.x != 0u {
        let item = visible_clusters[seen.x - 1u];
        let data = cluster_data(item.cluster);
        let t = triangle(item.cluster, data, seen.y);
        let i = instances[item.instance];
        let a = to_world(i.world, position(item.cluster, data, t.vertices.x));
        let b = to_world(i.world, position(item.cluster, data, t.vertices.y));
        let c = to_world(i.world, position(item.cluster, data, t.vertices.z));
        var normal = normalize(cross(b - a, c - a));
        if dot(normal, a - view.camera_pos) > 0.0 && (view.flags & VIEW_ORTHO) == 0u { normal = -normal; }
        color = color_of(item.cluster * 64u + item.instance) * under_the_sun(normal);
    }
    let low = color * 12.92;
    let high = 1.055 * pow(max(color, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return vec4<f32>(select(high, low, color <= vec3<f32>(0.0031308)), 1.0);
}
";

impl Painter {
    fn new(gpu: &Gpu) -> Self {
        let layouts = PAINT.bind_group_layouts(&gpu.device);
        let layout = PAINT.pipeline_layout(&gpu.device, &layouts);
        let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some(PAINT.entry),
            source: horizon_gpu::ShaderSource::Wgsl(PAINT.source().into()),
        });
        let pipeline = gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
            label: Some(PAINT.entry),
            layout: Some(&layout),
            vertex: horizon_gpu::VertexState {
                module: &module,
                entry_point: Some(PAINT.entry),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(horizon_gpu::FragmentState {
                module: &module,
                entry_point: Some(PAINT.also[0]),
                compilation_options: Default::default(),
                targets: &[Some(LAYER_FORMAT.into())],
            }),
            multiview_mask: None,
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        Self { pipeline, layouts }
    }

    fn record(&self, ctx: &mut FrameContext<'_>) {
        let entry = |binding, resource| horizon_gpu::BindGroupEntry { binding, resource };
        let own = ctx.gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some("paint"),
            layout: &self.layouts[0],
            entries: &[
                entry(0, ctx.targets.uniform.as_entire_binding()),
                entry(1, horizon_gpu::BindingResource::TextureView(&ctx.targets.visibility.view)),
                entry(2, ctx.scene.environment.as_entire_binding()),
            ],
        });
        let geometry = ctx.gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some("paint geometry"),
            layout: &self.layouts[1],
            entries: &geometry_entries(ctx.scene),
        });
        let mut pass = ctx.encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
            label: Some(PAINT.entry),
            color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                view: &ctx.targets.layer.view,
                depth_slice: None,
                resolve_target: None,
                ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::BLACK), store: horizon_gpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &own, &[]);
        pass.set_bind_group(1, &geometry, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plant_history_leaves_translation_to_screen_motion() {
        let mut v = View3D { cut: false, ..Default::default() };
        v.previous = v.camera;
        v.camera.position.x += 1.0;
        assert!(may_rest_groves(&v));
        v.camera.position.x += 2.0;
        assert!(may_rest_groves(&v));
        v.camera = v.previous;
        v.camera.rotation *= glam::Quat::from_rotation_y(0.13);
        assert!(!may_rest_groves(&v));
        v.camera = v.previous;
        v.cut = true;
        assert!(!may_rest_groves(&v));
        v.cut = false;
        v.freeze_culling = true;
        assert!(!may_rest_groves(&v));
    }

    #[test]
    fn plant_history_restarts_after_camera_changes() {
        let mut v = View3D { cut: false, ..Default::default() };
        v.previous = v.camera;
        assert!(may_retry_bricks(&v));
        v.cut = true;
        assert!(!may_retry_bricks(&v));
        v.cut = false;
        v.camera.position.x += 1.0;
        assert!(!may_retry_bricks(&v));
        v.camera = v.previous;
        v.camera.rotation *= glam::Quat::from_rotation_y(0.02);
        assert!(!may_retry_bricks(&v));
        v.camera = v.previous;
        v.camera.near *= 2.0;
        assert!(!may_retry_bricks(&v));
    }

    #[test]
    fn the_jitter_stays_in_the_pixel_and_covers_it() {
        let points: Vec<_> = (0..8).map(|frame| view::jitter(frame, [200, 100]) * Vec2::new(100.0, 50.0)).collect();
        assert!(points.iter().all(|p| p.abs().max_element() <= 0.5));
        for (i, a) in points.iter().enumerate() {
            assert!(points[..i].iter().all(|b| a.distance(*b) > 0.15), "{points:?}");
        }
        assert!((points.iter().sum::<Vec2>() / 8.0).length() < 0.1);
        assert_eq!(view::jitter(9, [200, 100]), view::jitter(1, [200, 100]));
    }

    #[test]
    fn only_what_differs_is_written() {
        let long: Vec<u32> = (0..1000).collect();
        let with = |changes: &[usize]| {
            let mut other = long.clone();
            changes.iter().for_each(|at| other[*at] += 1);
            differences(&long, &other)
        };
        assert_eq!(with(&[]), []);
        assert_eq!(with(&[3, 5, 999]), [0..64, 960..1000]);
        assert_eq!(with(&[63, 64]), std::iter::once(0..128).collect::<Vec<_>>());
        assert_eq!(differences::<u32>(&[], &[]), []);
        assert_eq!(differences(&[], &long), std::iter::once(0..1000).collect::<Vec<_>>());
        assert_eq!(differences(&long, &long[..10]), []);
        assert_eq!(differences(&long[..70], &long), std::iter::once(70..1000).collect::<Vec<_>>());
    }

    #[test]
    fn what_moved_side_by_side_is_sent_together() {
        let moved = [0..1, 3..4, 10..12, 40..41];
        assert_eq!(joined(&moved, 6).collect::<Vec<_>>(), [0..12, 40..41]);
        assert_eq!(joined(&moved, 0).collect::<Vec<_>>(), moved);
        // Those who don't sort them get each of them.
        assert_eq!(joined(&[5..6, 0..1], 100).collect::<Vec<_>>(), [5..6, 0..1]);
        assert_eq!(joined(&[], 6).count(), 0);
    }

    #[test]
    fn vegetation_counts_follow_views_and_reset_between_frames() {
        let mut stats = Stats3D::default();
        let mut counters = [0; COUNTER_WORDS as usize];
        counters[crate::shadow::C_SHADOW_PAGES as usize] = 17;
        counters[crate::shadow::C_SHADOW_OVERFLOW as usize] = 4;
        let first = C_VEGETATION as usize;
        counters[first..first + 3].copy_from_slice(&[14, 32, 5]);
        read_counters(&mut stats, [&counters, &counters].into_iter());
        assert_eq!(stats.vegetation_clusters, [28, 64, 10]);
        assert_eq!(stats.shadow_pages_drawn, 34);
        assert_eq!((stats.overflow, stats.shadow_overflow), (0, 4));
        read_counters(&mut stats, std::iter::empty());
        assert_eq!(stats.vegetation_clusters, [0; 3]);
        assert_eq!(stats.shadow_pages_drawn, 0);
        assert_eq!(stats.shadow_overflow, 0);
    }

    #[test]
    fn a_full_list_cannot_change_the_preset_leaf_cut() {
        let mut pressure = Pressure::default();
        for _ in 0..32 {
            pressure.update(1.0, true);
            let pixels = 1.35;
            let cubes = view::cubes_count(pressure.coarser() * 1.1, pressure.brick_limit(pixels), 0.0);
            let scale = preset_leaf_scale(1080.0, pixels, cubes);
            assert!((scale * cubes.max(1.0) - 800.0).abs() < 0.001);
        }
    }

    #[test]
    fn a_full_list_relaxes_near_leaves_before_the_next_counts_arrive() {
        let mut pressure = Pressure::default();
        let near = |p: &Pressure| p.near_scale(720.0, 1.25, 1.0, true);
        let fixed = near(&pressure);
        // Even at the ordinary pixel limit the view needs headroom during a drive.
        for used in [0.5, 0.56] {
            pressure.update(used, true);
            pressure.limit(1.0);
        }
        assert!(near(&pressure) < fixed);
        assert_eq!(pressure.near_scale(720.0, 1.25, 1.0, false), fixed);
        for _ in 0..24 {
            pressure.update(1.0, true);
        }
        assert!(near(&pressure) < fixed / 8.0);
        // The same brick error is used on both sides of the triangle transition.
        assert_eq!(pressure.near_scale(720.0, 1.25, 4.0, true) * 4.0, near(&pressure));
        for _ in 0..64 {
            pressure.update(0.1, true);
        }
        assert_eq!(near(&pressure), fixed);
    }

    #[test]
    fn a_full_list_can_relax_the_plant_limit_until_it_recovers() {
        let mut pressure = Pressure::default();
        let pixels = |p: &Pressure| {
            let error = 2.0 * p.coarser();
            error / view::cubes_count(error, p.brick_limit(1.25), 0.0)
        };
        assert_eq!(pixels(&pressure), 1.25);
        pressure.expect(1.5, false);
        assert_eq!(pixels(&pressure), 1.25);
        for _ in 0..=Pressure::LATE {
            pressure.update(0.92, false);
        }
        assert!(pixels(&pressure) > 1.5);
        assert_eq!(pressure.brick_limit(0.0), 0.0);
        for _ in 0..50 {
            pressure.update(0.1, false);
        }
        assert_eq!(pixels(&pressure), 1.25);
    }

    #[test]
    fn a_full_list_makes_everything_coarser_and_then_it_recovers() {
        let mut pressure = Pressure::default();
        pressure.update(0.7, false);
        assert_eq!(pressure.coarser(), 1.0);
        for _ in 0..4 {
            pressure.update(1.0, false);
        }
        let full = pressure.coarser();
        assert!((1.5..2.0).contains(&full), "{full}");
        // Between the two marks it stays, so it doesn't swing.
        pressure.update(0.7, false);
        assert_eq!(pressure.coarser(), full);
        for _ in 0..40 {
            pressure.update(1.5, false);
        }
        assert_eq!(pressure.coarser(), Pressure::MOST);
        for _ in 0..200 {
            pressure.update(0.1, false);
        }
        assert_eq!(pressure.coarser(), 1.0);
    }

    #[test]
    fn a_turn_of_the_camera_is_short_of_pages_for_a_moment_and_changes_nothing() {
        let mut pressure = Pressure::default();
        (1..Pressure::STARVED).for_each(|_| pressure.update_heap([500, 0], 0, 1_000, false));
        // Pages are missing because they are still being read, and there is room for them.
        (0..1_000).for_each(|_| pressure.update_heap([500, 0], 100, 1_000, false));
        assert_eq!(pressure.coarser(), 1.0);
    }

    /// A view that would like `full` times the pages the heap can hold. With twice the error it wants a part of them
    /// that goes down by `power`. What was in use stays in use for some frames, and answers come late.
    #[test]
    fn a_heap_that_is_too_small_comes_to_rest_with_nothing_missing() {
        const MOST: f32 = 1_000.0;
        for power in [0.5f32, 1.0, 2.0] {
            for full in [1.08f32, 1.5, 3.0, 7.0] {
                let mut pressure = Pressure::default();
                let mut used = std::collections::VecDeque::from([0.0f32; 11]);
                let (mut there, mut late, mut errors, mut missing) = (0.0f32, [0u32; 3], vec![], vec![]);
                for _ in 0..3_000 {
                    let wanted = full * MOST * pressure.coarser().powf(-power);
                    let free = MOST - used.iter().copied().fold(0.0, f32::max);
                    // At most 32 pages come in a frame. What nobody wants makes room for them.
                    there = if wanted > there { there + (wanted - there).min(free).min(32.0) } else { wanted };
                    used.pop_front();
                    used.push_back(there);
                    late = [late[1], late[2], (wanted - there).round() as u32];
                    let free = MOST - used.iter().copied().fold(0.0, f32::max);
                    pressure.update_heap([late[0], 0], free as u32, MOST as u32, false);
                    errors.push(pressure.coarser());
                    missing.push(late[2]);
                }
                let what = format!("{full} times the heap, power {power}");
                let there = missing.iter().rposition(|m| *m > 0).unwrap() + 1;
                println!("{what}: nothing missing after {there} frames, error {:.2} times", errors[2_999]);
                assert!(there < 300, "{what}: pages are missing until frame {there}");
                assert!(errors[2_000..].iter().all(|e| *e == errors[2_999]), "{what}: the error still moves");
                let ideal = full.powf(1.0 / power);
                assert!(errors[2_999] < ideal * 1.1, "{what}: {} is much coarser than {ideal}", errors[2_999]);
                // Then there is room again, as after a turn to a wall.
                (0..1_500).for_each(|_| pressure.update_heap([0; 2], 900, 1_000, false));
                assert_eq!(pressure.coarser(), 1.0, "{what}");
            }
        }
    }

    /// A heap without a card. At most 32 pages come in a frame, what nobody wants makes room, what was in use counts for some more
    /// frames, and answers come late.
    struct Heap {
        pressure: Pressure,
        used: std::collections::VecDeque<f32>,
        there: f32,
        late: [u32; 3],
        /// For how many frames the error has been the same.
        same: u32,
        errors: Vec<f32>,
        missing: Vec<u32>,
    }

    impl Heap {
        const MOST: f32 = 1_000.0;

        fn new() -> Self {
            let used = [0.0; 11].into();
            Self { pressure: Pressure::default(), used, there: 0.0, late: [0; 3], same: 0, errors: vec![], missing: vec![] }
        }

        fn free(&self) -> f32 {
            Self::MOST - self.used.iter().copied().fold(0.0, f32::max)
        }

        /// `wanted` is told the error and for how many frames it has been the same, and answers in parts of the heap. With `is_cut`
        /// the first frame says that it shows something else.
        fn look(&mut self, frames: u32, is_cut: bool, wanted: impl Fn(f32, u32) -> f32) -> f32 {
            for frame in 0..frames {
                let error = self.pressure.coarser();
                self.same = if self.errors.last() == Some(&error) { self.same + 1 } else { 0 };
                self.errors.push(error);
                let wanted = wanted(error, self.same) * Self::MOST;
                let more = (wanted - self.there).min(self.free()).min(32.0);
                self.there = if wanted > self.there { self.there + more } else { wanted };
                self.used.pop_front();
                self.used.push_back(self.there);
                self.late = [self.late[1], self.late[2], (wanted - self.there).round() as u32];
                let free = self.free() as u32;
                self.pressure.update_heap([self.late[0], 0], free, Self::MOST as u32, is_cut && frame == 0);
                self.missing.push(self.late[2]);
            }
            self.pressure.coarser()
        }
    }

    /// Many meshes of a kind change their level with the same error, and shadows use their pages only while they are drawn. With
    /// one error a lot is free then, and with the next finer one far too little.
    #[test]
    fn a_still_picture_comes_to_rest_where_a_little_finer_would_need_far_more() {
        // What is wanted with an error that has been the same for so many frames, in parts of the heap.
        let jumps: [(&str, fn(f32, u32) -> f32); 4] = [
            ("all at once", |error, _| if error < 2.0 { 1.5 } else { 0.7 }),
            ("a small step to far less", |error, _| if error < 1.3 { 2.0 } else { 0.5 }),
            ("halves", |error, _| 3.0 / error.log2().floor().exp2()),
            ("shadows that are drawn once", |error, frames| if frames < 200 { 1.9 / error } else { 0.95 / error }),
        ];
        for (what, wanted) in jumps {
            let mut heap = Heap::new();
            let end = heap.look(3_000, false, wanted);
            let there = heap.missing.iter().rposition(|m| *m > 0).unwrap() + 1;
            println!("{what}: nothing missing after {there} frames, error {end:.2} times");
            assert!(there < 1_000, "{what}: pages are missing until frame {there}");
            assert!(heap.errors[1_500..].iter().all(|e| *e == end), "{what}: the error still moves");
            assert!(end < 4.5, "{what}: {end} is too coarse");
            // The camera turns to a wall.
            assert_eq!(heap.look(1_500, false, |_, _| 0.1), 1.0, "{what}");
        }
    }

    /// Behind the door is much, in front of it little. The floor that is found while it opens again belongs to the picture
    /// before, and what comes after has room for all of it.
    #[test]
    fn shapes_get_fine_again_after_a_cut_and_after_a_door() {
        for closed in [60, 170, 600] {
            for is_cut in [false, true] {
                let what = format!("closed for {closed} frames, cut {is_cut}");
                let mut heap = Heap::new();
                let first = heap.look(1_500, false, |error, _| 3.2 / error);
                assert!((3.0..3.6).contains(&first), "{what}: {first}");
                heap.look(closed, is_cut, |_, _| 0.04);
                let second = heap.look(1_500, is_cut, |error, _| 3.2 / error);
                assert!((3.0..3.6).contains(&second), "{what}: {second}");
                let end = heap.look(1_500, false, |error, _| 0.7 / error);
                assert_eq!(end, 1.0, "{what}: the shapes stay coarse");
            }
        }
    }

    /// Two thirds of the heap are free, and a little finer would need twice what there is. It is tried again, but more and more
    /// rarely.
    #[test]
    fn a_heavy_picture_with_much_room_tries_a_finer_one_more_and_more_rarely() {
        let mut heap = Heap::new();
        let wanted = |error: f32, _: u32| if error < 1.3 { 2.0 } else { 0.3 };
        heap.look(40_000, false, wanted);
        let short: Vec<usize> = (1..heap.missing.len()).filter(|at| heap.missing[*at] > 0 && heap.missing[at - 1] == 0).collect();
        let mut tries: Vec<usize> = vec![];
        for at in short {
            if tries.last().is_none_or(|last| at - last > 200) {
                tries.push(at);
            }
        }
        println!("tried in frames {tries:?}");
        assert!((3..=8).contains(&tries.len()), "{tries:?}");
        assert!(tries[1..].windows(3).all(|t| (t[2] - t[1]) * 2 > (t[1] - t[0]) * 3), "{tries:?}");
        // Another picture begins with a short wait again.
        let waits = heap.pressure.wait;
        heap.look(1, true, wanted);
        assert!(waits > Pressure::HELD * 8 && heap.pressure.wait == Pressure::HELD, "{waits}");
        // What takes its place looks the same to the heap and has room for the finest.
        let mut heap = Heap::new();
        assert!(heap.look(3_000, false, wanted) > 1.3);
        assert_eq!(heap.look(3_000, false, |error, _| 0.33 / error.sqrt()), 1.0);
    }

    /// Shadows that were drawn while something was missing look again in every 16th frame. Their pages count as free in between,
    /// so there is room in every frame and still not enough for all.
    #[test]
    fn a_shortage_that_comes_by_turns_ends_too() {
        let mut pressure = Pressure::default();
        let mut errors = vec![];
        for frame in 0..4_000 {
            let missing = if frame % 16 < 3 { (170.0 * (1.12 - pressure.coarser()) / 0.12).max(0.0) as u32 } else { 0 };
            pressure.update_heap([missing, missing / 2], 100, 471, false);
            errors.push(pressure.coarser());
        }
        assert!((1.1..1.2).contains(&errors[3_999]), "{}", errors[3_999]);
        assert!(errors[2_500..].iter().all(|error| *error == errors[3_999]), "the error still moves");
        // Pages that come for the first time are only on their way.
        let mut pressure = Pressure::default();
        (0..4_000).for_each(|frame| pressure.update_heap([if frame % 16 < 3 { 100 } else { 0 }, 0], 100, 471, false));
        assert_eq!(pressure.coarser(), 1.0);
    }

    /// Counts come three frames late, and a list grows by up to the square of how much finer it gets.
    #[test]
    fn lists_come_to_rest_below_their_end() {
        for power in [0.5f32, 1.0, 1.5, 2.0] {
            for full in [0.5f32, 0.9, 1.2, 3.0, 20.0] {
                let mut pressure = Pressure::default();
                let mut late = [0.0; 3];
                let drawn: Vec<f32> = (0..2000)
                    .map(|_| {
                        pressure.update(late[0], false);
                        let now = full * pressure.coarser().powf(-power);
                        late = [late[1], late[2], now];
                        now
                    })
                    .collect();
                // More than the largest error can help against.
                if full * Pressure::MOST.powf(-power) > 0.7 {
                    continue;
                }
                let over = drawn.iter().rposition(|full| *full > 1.0).map_or(0, |at| at + 1);
                let most = full.ln().max(0.0) / power / 0.14 + 5.0;
                assert!(over as f32 <= most, "{over} frames with {full} and power {power}");
                if full > 1.0 {
                    assert!((0.55..0.85).contains(&drawn[1999]), "{} with {full} and power {power}", drawn[1999]);
                }
            }
        }
    }

    /// A camera that comes near more and more, so that ever more is in the lists.
    #[test]
    fn lists_that_fill_up_steadily_never_get_full() {
        for growth in [1.03f32, 1.06, 1.1] {
            let mut pressure = Pressure::default();
            let mut late = [0.3; 3];
            for frame in 0..600 {
                pressure.update(late[0], false);
                let now = (0.3 * growth.powi(frame)).min(4.0) / pressure.coarser();
                assert!(now <= 1.0, "frame {frame} with {growth}: {now}");
                late = [late[1], late[2], now];
            }
        }
    }

    #[test]
    fn after_a_cut_the_forecast_counts_until_the_picture_is_known() {
        let mut pressure = Pressure::default();
        (0..4).for_each(|_| pressure.update(1.0, false));
        pressure.expect(3.0, true);
        (0..Pressure::LATE).for_each(|_| pressure.update(0.1, false));
        assert_eq!(pressure.coarser(), 3.0);
        pressure.expect(1.5, false);
        assert_eq!(pressure.coarser(), 3.0, "a turn makes nothing finer");
        pressure.expect(1.0, true);
        assert_eq!(pressure.coarser(), 1.0);
    }

    /// The forecast says that the lists need twice the error, and then the budget needs it too.
    #[test]
    fn budget_and_lists_together_keep_to_the_limit() {
        use crate::budget::{Curve, STEPS};
        let start = || {
            let (mut budget, mut pressure) = (Budget::default(), Pressure::default());
            budget.limit(1.0, true);
            pressure.expect(2.0, true);
            pressure.limit(budget.left());
            assert_eq!((budget.coarser, pressure.coarser()), (1.0, 2.0));
            (budget, pressure)
        };
        // By a quick turn.
        let (mut budget, mut pressure) = start();
        budget.expect(Curve([90e6; STEPS]), 3_000_000, false);
        pressure.expect(1.0, false);
        pressure.limit(budget.left());
        assert_eq!((budget.coarser, pressure.coarser()), (2.0, 1.0));
        // Bit by bit, with lists that are half full and grow.
        let (mut budget, mut pressure) = start();
        for frame in 0..200 {
            pressure.update(0.5 + frame as f32 * 1e-3, false);
            budget.update(90_000_000, 3_000_000, true, pressure.coarser());
            pressure.limit(budget.left());
            let together = budget.coarser * pressure.coarser();
            assert!(together <= 2.001, "{together} pixels in frame {frame}");
        }
        assert_eq!((budget.coarser, pressure.coarser()), (2.0, 1.0));
        // Parts would be missing.
        for _ in 0..40 {
            pressure.update(1.0, false);
            pressure.limit(budget.left());
        }
        assert!(pressure.coarser() > 8.0, "{}", pressure.coarser());
        // Not after a cut any more, nor once there is room again.
        let mut other = Pressure { lists: pressure.lists, full: true, ..Pressure::default() };
        other.expect(16.0, true);
        other.limit(1.5);
        assert_eq!(other.coarser(), 1.5);
        (0..200).for_each(|_| pressure.update(0.1, false));
        assert!(pressure.coarser() == 1.0 && !pressure.full);
    }

    #[test]
    fn candidate_lists_have_independent_room_for_each_pass() {
        assert_eq!(size_of::<GpuWorkItem>(), 8);
        assert_eq!(CLUSTER_CAP, 2_097_152);
        let mut counts = [0; COUNTER_WORDS as usize];
        counts[C_CLUSTERS as usize] = CLUSTER_CAP / 2;
        counts[C_CLUSTERS as usize + 1] = CLUSTER_CAP / 2;
        assert_eq!(fullest(&counts), 0.5);
        counts[C_CLUSTERS as usize + 1] = CLUSTER_CAP;
        assert_eq!(fullest(&counts), 1.0);
    }

    #[test]
    fn every_overflow_counts_as_full() {
        let mut counters = [0; COUNTER_WORDS as usize];
        assert_eq!(fullest(&counters), 0.0);
        counters[C_VISIBLE as usize] = VISIBLE_CAP / 2;
        assert_eq!(fullest(&counters), 0.5);
        counters[C_NODES_P1 as usize + 1] = QUEUE_CAP;
        assert_eq!(fullest(&counters), 1.0);
        // More instances than there is room for don't get fewer.
        counters = [0; COUNTER_WORDS as usize];
        (counters[C_NODES_P1 as usize], counters[C_OVERFLOW as usize]) = (QUEUE_CAP, 1);
        assert_eq!(fullest(&counters), 0.0);
        counters[C_OVERFLOW as usize] = 3;
        assert_eq!(fullest(&counters), 1.0);
        counters = [0; COUNTER_WORDS as usize];
        counters[C_OVERFLOW as usize] = 4;
        assert_eq!(fullest(&counters), 1.0);
        // Nor do hidden ones, which have a list of their own and may come back all at once.
        let full_of = |hidden: u32, second: u32, overflow: u32| {
            let mut counters = [0; COUNTER_WORDS as usize];
            counters[C_OCCLUDED_INSTANCES as usize] = hidden;
            counters[C_NODES_P2 as usize] = second;
            counters[C_OVERFLOW as usize] = overflow;
            fullest(&counters)
        };
        assert_eq!(full_of(306_047, 0, 1), 0.0);
        assert_eq!(full_of(306_047, 306_047, 1), 0.0);
        assert_eq!(full_of(QUEUE_CAP / 2, QUEUE_CAP / 2, 0), 0.0);
        // Hidden nodes in the same list do.
        assert_eq!(full_of(0, QUEUE_CAP, 1), 1.0);
        assert_eq!(full_of(0, QUEUE_CAP / 2, 0), 0.5);
        assert_eq!(full_of(QUEUE_CAP / 2, QUEUE_CAP / 4 * 3, 0), 0.5);
        assert_eq!(full_of(QUEUE_CAP / 2, QUEUE_CAP, 1), 1.0);
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn the_shaders_of_the_renderer_are_valid_and_match_their_layouts() {
        use horizon_gpu::naga::{front::wgsl, valid};
        let counts = hardware_counts::source();
        let module = wgsl::parse_str(&counts).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&counts)));
        let checked = valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::all()).validate(&module);
        checked.unwrap_or_else(|e| panic!("{}", e.emit_to_string(&counts)));
        for pass in OWN_PASSES {
            let source = pass.source();
            let module = wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
            let mut validator = valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::all());
            validator.validate(&module).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
            let size = |name: &str| {
                let ty = module.types.iter().find(|(_, ty)| ty.name.as_deref() == Some(name)).unwrap().1;
                ty.inner.size(module.to_ctx()) as usize
            };
            if pass.entry == PICK.entry {
                assert_eq!(size("Pick"), size_of::<GpuPick>());
                assert!(size("Ask") <= size_of::<GpuPickAsk>());
            }
            let bound = pass.groups.iter().map(|group| group.len()).sum::<usize>();
            let used = module.global_variables.iter().filter(|(_, var)| var.binding.is_some()).count();
            assert_eq!(bound, used, "{}", pass.entry);
        }
    }

    /// Runs with `HORIZON_GPU_TEST=1 cargo test -p horizon-render3d renderer -- --ignored`, on the backend
    /// that `HORIZON_RASTER_TEST_BACKEND` names as in all other tests, DX12 on Windows if there is none.
    #[cfg(not(target_arch = "wasm32"))]
    mod on_a_device {
        use super::*;
        use crate::{Camera, GpuLayer, InlineJobs, MeshHandle};
        use glam::Vec3;
        use horizon_nanite::fixtures;

        struct Rig {
            device: GraphicsDevice,
            render: Render3D,
            layers: GpuLayers,
            world: RenderWorld3D,
        }

        impl Rig {
            /// A row of sheets, 100 units from one to the next, and the camera above the first one.
            fn new(instances: u32) -> Self {
                assert_eq!(std::env::var("HORIZON_GPU_TEST").as_deref(), Ok("1"), "set HORIZON_GPU_TEST=1");
                let instance = match std::env::var("HORIZON_RASTER_TEST_BACKEND").as_deref() {
                    Ok("Vulkan") => GraphicsDevice::instance_3d_on(horizon_gpu::Backends::VULKAN),
                    Ok("Metal") => GraphicsDevice::instance_3d_on(horizon_gpu::Backends::METAL),
                    _ => GraphicsDevice::instance_3d(),
                };
                let (device, caps) = pollster::block_on(GraphicsDevice::request_3d(&instance, None)).unwrap();
                println!("{:?}", device.adapter.get_info());
                let render = Render3D::new(&device, caps, Arc::new(InlineJobs));
                let mut world = RenderWorld3D { epoch: 1, ..Default::default() };
                world.meshes.push((MeshHandle(0), Arc::new(fixtures::three_levels())));
                world.instance_materials = vec![0; 8];
                world.materials = vec![GpuMaterial::default()];
                world.instances = (0..instances).map(|i| instance_at(i, 0.0)).collect();
                let down = glam::Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
                let camera = Camera { position: Vec3::Y * 8.0, rotation: down, ..Default::default() };
                world.views = vec![View3D {
                    layer: GpuLayer(0),
                    extent: [320, 200],
                    camera,
                    previous: camera,
                    ..Default::default()
                }];
                Self { device, render, layers: GpuLayers::default(), world }
            }

            fn draw(&mut self) {
                let mut encoder = self.device.device.create_command_encoder(&Default::default());
                self.render.prepare(&self.world);
                self.render.encode(&mut encoder, &self.world, &mut self.layers);
                self.device.queue.submit([encoder.finish()]);
                self.device.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
                self.world.meshes.clear();
            }

            fn touch_up(&mut self) {
                let mut encoder = self.device.device.create_command_encoder(&Default::default());
                assert!(self.render.touch_up(&mut encoder, &self.world, &mut self.layers));
                self.device.queue.submit([encoder.finish()]);
                self.device.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
            }

            /// Its rows are a multiple of 256 bytes as they are.
            fn picture(&self) -> Vec<u8> {
                let view = self.layers.get(GpuLayer(0)).unwrap();
                self.read_pixels(view.texture(), 4)
            }

            fn read_pixels(&self, texture: &horizon_gpu::Texture, bytes_per_pixel: u32) -> Vec<u8> {
                let size = texture.size();
                let row = size.width * bytes_per_pixel;
                let bytes = u64::from(row * size.height);
                let copy = Late::new(&self.render.gpu, "picture read-back", bytes);
                let mut encoder = self.device.device.create_command_encoder(&Default::default());
                let layout = horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None };
                let into = horizon_gpu::TexelCopyBufferInfo { buffer: &copy.buffer, layout };
                encoder.copy_texture_to_buffer(texture.as_image_copy(), into, size);
                self.device.queue.submit([encoder.finish()]);
                copy.state.store(Late::RECORDED, Ordering::Release);
                copy.map();
                self.device.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
                copy.take(<[u8]>::to_vec).unwrap().unwrap()
            }

            fn instances(&self) -> Vec<GpuInstance> {
                let source = &self.render.scene.as_ref().unwrap().0.instances;
                let bytes = (self.world.instances.len() * size_of::<GpuInstance>()) as u64;
                let copy = Late::new(&self.render.gpu, "instances read-back", bytes);
                let mut encoder = self.device.device.create_command_encoder(&Default::default());
                encoder.copy_buffer_to_buffer(source, 0, &copy.buffer, 0, bytes);
                self.device.queue.submit([encoder.finish()]);
                copy.state.store(Late::RECORDED, Ordering::Release);
                copy.map();
                self.device.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
                copy.take(|bytes| bytemuck::cast_slice(bytes).to_vec()).unwrap().unwrap()
            }
        }

        fn instance_at(i: u32, y: f32) -> GpuInstance {
            let rows = [[1.0, 0.0, 0.0, i as f32 * 100.0], [0.0, 1.0, 0.0, y], [0.0, 0.0, 1.0, 0.0]];
            GpuInstance {
                world: rows,
                prev_world: rows,
                flags: INSTANCE_VISIBLE,
                entity: 100 + i,
                max_scale: 1.0,
                pose: 0,
                ..Zeroable::zeroed()
            }
        }

        /// Each ray ends at the light. A shadow-only sheet behind a lamp
        /// must do nothing. Moving it between lamp and floor must block it,
        /// even when the atlas has no current shadow for the panel.
        #[test]
        #[ignore = "needs a native ray query device"]
        fn local_shadow_rays_stop_at_the_lamp_and_follow_refits() {
            use horizon_nanite::gpu::{INSTANCE_SHADOW_ONLY, LIGHT_CASTS_SHADOWS, LIGHT_SPOT};
            let mut rig = Rig::new(2);
            rig.world.views[0].settings.rays.local_shadows = true;
            rig.world.views[0].settings.taa = false;
            let mut lamp = crate::light::tests::lamp(Vec3::Y * 3., Vec3::splat(300.), 8.);
            lamp.shadow = LIGHT_CASTS_SHADOWS;
            rig.world.lights.push(lamp);
            let y = |rig: &mut Rig, height| {
                let sheet = &mut rig.world.instances[1];
                sheet.flags = INSTANCE_SHADOW_ONLY;
                sheet.world = [[1., 0., 0., 0.], [0., 1., 0., height], [0., 0., 1., 0.]];
                sheet.prev_world = sheet.world;
                rig.world.moved = vec![1..2];
            };
            let reaches = |rig: &Rig| {
                let bits = rig.read_pixels(&rig.render.targets(0).unwrap().reaching.texture, 8);
                (90..110).map(|row| (144..176).filter(|&x| bits[(row * 320 + x) * 8] & 1 != 0).count()).sum::<usize>()
            };
            y(&mut rig, 4.5);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                rig.draw();
                let stats = rig.render.stats().rays;
                if stats.local_shadows || stats.status == crate::RayStatus3D::Unsupported || std::time::Instant::now() >= deadline { break; }
            }
            let stats = rig.render.stats().rays;
            assert!(stats.local_shadows && !stats.sun_shadows && stats.hit_bytes == 0, "{stats:?}");
            let behind = reaches(&rig);
            y(&mut rig, 0.7);
            rig.draw();
            let between = reaches(&rig);
            let lamp = &mut rig.world.lights[0];
            lamp.kind = LIGHT_SPOT;
            lamp.direction = [0., -1., 0.];
            lamp.cos_inner = 0.96;
            lamp.cos_outer = 0.7;
            y(&mut rig, 5.);
            rig.draw();
            let spot = reaches(&rig);
            eprintln!("Visibility bits on the floor, behind / between / behind spot: {behind} / {between} / {spot}");
            assert!(behind >= 630 && between <= 10 && spot >= 630, "{:?}", rig.render.stats().rays);
            rig.world.lights[0].shadow = 0;
            rig.draw();
            assert!(!rig.render.stats().rays.local_shadows);
        }

        /// The ceiling only casts shadows. A depth-only estimate cannot see it,
        /// while a traced sample must report it. Removing it must restore
        /// open sky immediately, even after accumulating a dark history.
        #[test]
        #[ignore = "needs a native ray query device"]
        fn ambient_rays_find_a_shadow_only_ceiling_above_an_open_floor() {
            use horizon_nanite::gpu::INSTANCE_SHADOW_ONLY;
            let mut rig = Rig::new(2);
            let settings = &mut rig.world.views[0].settings;
            settings.gtao = true;
            settings.taa = true;
            let ceiling = &mut rig.world.instances[1];
            ceiling.flags = INSTANCE_SHADOW_ONLY;
            ceiling.world = [[1.,0.,0.,0.],[0.,1.,0.,0.32],[0.,0.,1.,0.]];
            ceiling.prev_world = ceiling.world;
            let mean = |rig: &Rig| {
                let texture = rig.render.targets(0).unwrap().occlusion.texture();
                assert_eq!([texture.width(),texture.height()], [320,200]);
                let data = rig.read_pixels(texture, 4);
                let mut total = 0.;
                for y in 90..110 {
                    for x in 144..176 {
                        total += f32::from(data[(y*320+x)*4+3] as i8) / 127.;
                    }
                }
                total / 640.
            };
            for _ in 0..8 { rig.draw(); }
            let open = mean(&rig);
            rig.world.views[0].settings.rays.occlusion = true;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                rig.draw();
                let rays = rig.render.stats().rays;
                if rays.occlusion || rays.status == crate::RayStatus3D::Unsupported || std::time::Instant::now() >= deadline { break; }
            }
            let rays = rig.render.stats().rays;
            assert!(rays.occlusion && !rays.rtxgi && !rays.reflections && !rays.sun_shadows, "{rays:?}");
            assert_eq!(rays.hit_bytes,0);
            for _ in 0..10 { rig.draw(); }
            let closed = mean(&rig);
            rig.world.views[0].settings.rays.occlusion = false;
            rig.draw();
            let restored = mean(&rig);
            assert!(!rig.render.stats().rays.occlusion);
            eprintln!("Ambient occlusion on floor, screen / traced / screen: {open} / {closed} / {restored}");
            assert!(open < 0.12 && closed > open + 0.42 && restored < 0.12, "{rays:?}");
        }

        /// The reflected emissive sheet is behind the camera and marked as
        /// visible without casting shadows. Neither SSR nor a shadow ray can
        /// discover it. A hidden shadow caster must not remain in the image.
        #[test]
        #[ignore = "needs a native ray query device"]
        fn specular_rays_find_a_non_caster_behind_the_camera() {
            use horizon_nanite::gpu::{INSTANCE_NO_SHADOW, INSTANCE_SHADOW_ONLY};
            let mut rig = Rig::new(2);
            let settings = &mut rig.world.views[0].settings;
            settings.reflections = true;
            settings.taa = false;
            settings.auto_exposure = false;
            settings.exposure_ev100 = 7.;
            rig.world.materials[0] = GpuMaterial {
                base_color: [1.; 4], metallic: 1., roughness: 0.04, ..Default::default()
            };
            rig.world.materials.push(GpuMaterial {
                base_color: [0., 0., 0., 1.], emissive: [650., 0., 0.], ..Default::default()
            });
            rig.world.instance_materials[2..4].fill(1);
            let panel = &mut rig.world.instances[1];
            panel.flags = INSTANCE_VISIBLE | INSTANCE_NO_SHADOW;
            panel.material_base = 2;
            panel.world = [[6., 0., 0., 0.], [0., -1., 0., 10.], [0., 0., -6., 0.]];
            panel.prev_world = panel.world;
            panel.max_scale = 6.;
            let count = |rig: &Rig| {
                rig.picture().chunks_exact(4).filter(|p| p[0] > 100 && p[0].saturating_sub(p[1]) > 55).count()
            };
            for _ in 0..8 { rig.draw(); }
            let before = count(&rig);
            rig.world.views[0].settings.rays.reflections = true;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                rig.draw();
                let rays = rig.render.stats().rays;
                if rays.reflections || std::time::Instant::now() >= deadline || rays.status == crate::RayStatus3D::Unsupported
                    || rays.reflection_fallback == Some("Reflection shader unavailable")
                { break; }
            }
            let rays = rig.render.stats().rays;
            assert!(rays.reflections && !rays.rtxgi && !rays.sun_shadows, "{rays:?}");
            for _ in 0..3 { rig.draw(); }
            let lit = count(&rig);
            rig.world.instances[1].flags = INSTANCE_SHADOW_ONLY;
            rig.world.moved.push(1..2);
            rig.world.views[0].cut = true;
            for _ in 0..4 { rig.draw(); }
            let hidden = count(&rig);
            eprintln!("Reflected red pixels in SSR / traced / shadow only: {before} / {lit} / {hidden}");
            assert!(lit > before + 100 && lit > hidden + 100, "{rays:?}");
        }

        /// The card may go while the faces of a probe are drawn, and the game goes on with another.
        #[test]
        #[ignore = "needs a GPU"]
        fn a_card_that_goes_leaves_the_belt_alone() {
            let rig = Rig::new(1);
            let device = &rig.device.device;
            let to = storage_buffer(&rig.render.gpu, "test", 64);
            let mut belt = horizon_gpu::util::StagingBelt::new(device.clone(), 256);
            let mut encoder = device.create_command_encoder(&Default::default());
            crate::inputs::put(&mut belt, &mut encoder, &to, 0, &[1; 64]);
            device.on_uncaptured_error(Arc::new(|_| {}));
            device.destroy();
            // The belt has room for some of them, and then it asks for more.
            for _ in 0..8 {
                crate::inputs::put(&mut belt, &mut encoder, &to, 0, &[2; 64]);
            }
        }

        /// Whatever isn't named as moved is spoilt on the GPU first, and has to stay so.
        #[test]
        #[ignore = "needs a GPU"]
        fn uploads_only_moved_instances() {
            let mut rig = Rig::new(1000);
            rig.draw();
            assert_eq!(rig.instances(), rig.world.instances);

            let spoilt = vec![GpuInstance { user: 7, ..Zeroable::zeroed() }; 1000];
            let spoil = |rig: &Rig| {
                let buffer = &rig.render.scene.as_ref().unwrap().0.instances;
                rig.device.queue.write_buffer(buffer, 0, bytemuck::cast_slice(&spoilt));
            };
            spoil(&rig);
            for i in [3, 4, 700] {
                rig.world.instances[i] = instance_at(i as u32, 1.0);
            }
            (rig.world.epoch, rig.world.moved) = (2, vec![3..5, 700..701]);
            rig.draw();
            let held = rig.instances();
            for i in 0..1000 {
                let moved = [3, 4, 700].contains(&i);
                assert_eq!(held[i], if moved { rig.world.instances[i] } else { spoilt[i] }, "{i}");
            }
            // The same world once more, and then one after a frame that never came.
            spoil(&rig);
            rig.draw();
            assert_eq!(rig.instances(), spoilt);
            rig.world.epoch = 4;
            rig.draw();
            assert_eq!(rig.instances(), rig.world.instances);
            // More than the buffer had room for.
            let more = rig.render.scene.as_ref().unwrap().0.capacity.instances + 1;
            rig.world.instances = (0..more).map(|i| instance_at(i, 0.0)).collect();
            (rig.world.epoch, rig.world.moved) = (5, vec![more - 1..more]);
            rig.draw();
            assert_eq!(rig.instances(), rig.world.instances);
        }

        /// What isn't made here is made on the window's thread when a scene first needs it, and the window stands still.
        #[test]
        #[ignore = "needs a GPU"]
        fn everything_can_be_made_before_a_scene_needs_it() {
            let mut rig = Rig::new(1);
            rig.world.views[0].settings.reflections = false;
            rig.world.environment.fog_density = 0.0;
            let made = |rig: &Rig| {
                let passes = &rig.render.scene.as_ref().unwrap().1;
                [passes.glass.is_made(), passes.probe.is_made(), passes.fog.is_made(), passes.grass.is_made(), passes.particles.is_made()]
            };
            rig.render.make(&rig.world, false);
            assert_eq!(made(&rig), [false; 5], "a game doesn't wait for what it hasn't got");
            rig.world.environment.fog_density = 0.1;
            rig.render.make(&rig.world, false);
            assert_eq!(made(&rig), [false, false, true, false, false]);
            rig.render.make(&rig.world, true);
            assert_eq!(made(&rig), [true; 5]);
        }

        /// An editor shows the scene before its last pipelines are there. The exposure doesn't follow what comes in, and it is over by itself.
        #[test]
        #[ignore = "needs a GPU"]
        fn a_scene_is_shown_before_all_of_its_pipelines_are_there() {
            let mut rig = Rig::new(1);
            rig.world.views[0].settings.reflections = true;
            rig.world.environment.fog_density = 0.1;
            let made = |rig: &Rig| {
                let passes = &rig.render.scene.as_ref().unwrap().1;
                [passes.probe.is_made(), passes.fog.is_made()]
            };
            rig.render.starts();
            rig.render.make_least(&rig.world);
            assert_eq!((made(&rig), rig.render.has_started()), ([false; 2], false));
            rig.draw();
            assert!(rig.render.is_making(), "the first frame has ordered them");
            rig.world.meshes.clear();
            rig.world.epoch += 1;
            rig.draw();
            assert!(rig.render.gpu.start.lacks_pipelines() || !rig.render.is_making());
            let mut left = 0;
            for _ in 0..3000 {
                if rig.render.has_started() {
                    break;
                }
                left += u32::from(made(&rig) == [true; 2]);
                std::thread::sleep(std::time::Duration::from_millis(20));
                rig.world.epoch += 1;
                rig.draw();
            }
            assert_eq!((made(&rig), rig.render.is_making(), rig.render.has_started()), ([true; 2], false, true));
            assert!(left > 0, "it isn't over before they are there");
        }

        /// The editor made all of these before it showed its first scene, which mostly needs none of them.
        #[test]
        #[ignore = "needs a GPU"]
        fn what_a_later_scene_may_need_is_made_while_the_first_one_is_shown() {
            let mut rig = Rig::new(1);
            rig.world.views[0].settings.reflections = false;
            rig.world.environment.fog_density = 0.0;
            rig.render.make(&rig.world, false);
            rig.render.make_ahead();
            let there = |rig: &Rig| {
                let passes = &rig.render.scene.as_ref().unwrap().1;
                [passes.glass.is_there(), passes.probe.is_there(), passes.fog.is_there(), passes.grass.is_there(), passes.particles.is_there()]
            };
            rig.draw();
            assert!(!rig.render.is_making(), "the first picture is whole without them");
            for _ in 0..6000 {
                if there(&rig) == [true; 5] {
                    break;
                }
                assert!(!rig.render.is_making());
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert_eq!(there(&rig), [true; 5]);
            rig.world.environment.fog_density = 0.1;
            rig.world.epoch += 1;
            rig.draw();
            let made = |rig: &Rig| rig.render.scene.as_ref().unwrap().1.fog.is_made();
            assert_eq!((rig.render.is_making(), made(&rig)), (false, true), "the scene with fog has it in its first frame");
        }

        /// The published street stood still for a second when its first window pane arrived.
        #[test]
        #[ignore = "needs a GPU"]
        fn glass_that_comes_later_does_not_hold_up_the_frame() {
            let mut rig = Rig::new(1);
            rig.world.views[0].settings.reflections = false;
            rig.render.make(&rig.world, false);
            rig.draw();
            assert!(!rig.render.is_making());
            rig.world.environment.fog_density = 0.1;
            rig.world.epoch += 1;
            rig.draw();
            let fog = |rig: &Rig| rig.render.scene.as_ref().unwrap().1.fog.is_made();
            assert_eq!((rig.render.is_making(), fog(&rig)), (true, false));
            for _ in 0..1000 {
                if fog(&rig) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
                rig.world.epoch += 1;
                rig.draw();
            }
            assert_eq!((rig.render.is_making(), fog(&rig)), (false, true));
        }

        /// The same for the light probes, whose shaders are the longest of all. The next scene with some finds the pipelines.
        #[test]
        #[ignore = "needs a GPU"]
        fn light_probes_that_come_later_do_not_hold_up_the_frame() {
            let mut rig = Rig::new(1);
            rig.world.views[0].settings.reflections = false;
            rig.world.environment.gi_mode = crate::GiMode::Probes as u32;
            let meshes = rig.world.meshes.clone();
            rig.render.make(&rig.world, false);
            rig.draw();
            assert!(!rig.render.is_making());
            let probes = |rig: &Rig| rig.render.scene.as_ref().unwrap().1.gi.counts()[0];
            rig.world.light_probes = vec![crate::LightProbeVolume {
                entity: 1,
                position: Vec3::Y,
                rotation: glam::Quat::IDENTITY,
                half_extent: Vec3::splat(2.0),
                spacing: 1.0,
                blend: 0.25,
                priority: 0,
            }];
            rig.world.epoch += 1;
            rig.draw();
            assert_eq!((rig.render.is_making(), rig.render.is_dark(), probes(&rig)), (true, true, 0));
            for _ in 0..3000 {
                if probes(&rig) > 0 {
                    break;
                }
                assert!(rig.render.is_making() && rig.render.is_dark(), "a cover would come off before there is light");
                std::thread::sleep(std::time::Duration::from_millis(20));
                rig.world.epoch += 1;
                rig.draw();
            }
            assert!(probes(&rig) > 0 && !rig.render.is_making());
            // Another scene, then one without probes, and one with them again.
            for some in [true, false, true] {
                rig.render.forget_scene();
                let volumes = std::mem::take(&mut rig.world.light_probes);
                rig.world.meshes.clone_from(&meshes);
                if some {
                    rig.world.light_probes.clone_from(&volumes);
                }
                rig.world.epoch += 1;
                rig.draw();
                assert_eq!((rig.render.is_making(), probes(&rig) > 0), (false, some));
                rig.world.light_probes = volumes;
            }
        }

        /// The host says how much time there is, and the faces tell what they take, on the GPU too. It only says something about a
        /// computer that does nothing else meanwhile. The tests of `gi::pace` see with fixed times that the number of faces is right.
        #[test]
        #[ignore = "needs a GPU, and measures"]
        fn time_of_the_first_light_of_a_scene() {
            // Without a display that holds the program back, and with one of 60 images a second.
            let [without, with] = [0.0, 1e3 / 60.0].map(|refresh_ms| {
                let mut rig = Rig::new(1);
                rig.world.environment.gi_mode = crate::GiMode::Probes as u32;
                rig.world.light_probes = vec![crate::LightProbeVolume {
                    entity: 1,
                    position: Vec3::Y,
                    rotation: glam::Quat::IDENTITY,
                    half_extent: Vec3::splat(2.0),
                    spacing: 1.0,
                    blend: 0.25,
                    priority: 0,
                }];
                let (mut frames, mut faces, mut over, mut missed, mut busy_ms) = (0, 0, 0, 0, 0.0);
                // Of the first round, in which the time alone decides. Later there are never more than four times the usual faces, and a
                // fast GPU draws those with any display.
                let mut at_first = (0, 0);
                let mut first = None;
                for frame in 0..5_000 {
                    rig.render.expect_time(crate::FrameTime { more_ms: 3.5, refresh_ms, busy_ms });
                    rig.world.epoch += 1;
                    let begins = rig.render.is_dark();
                    let since = std::time::Instant::now();
                    let mut encoder = rig.device.device.create_command_encoder(&Default::default());
                    rig.render.prepare(&rig.world);
                    rig.render.encode(&mut encoder, &rig.world, &mut rig.layers);
                    rig.device.queue.submit([encoder.finish()]);
                    busy_ms = since.elapsed().as_secs_f32() * 1e3;
                    rig.device.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
                    let waited_ms = since.elapsed().as_secs_f32() * 1e3 - busy_ms;
                    let stats = rig.render.stats();
                    if frame > 0 && stats.light_probe_faces > 0 {
                        let (_, passes) = rig.render.scene.as_ref().unwrap();
                        // In its first seconds a scene may take longer.
                        let early = first.get_or_insert(since).elapsed().as_secs_f32() < 3.0;
                        let [takes, may] = passes.gi.pace.takes(stats.light_probe_faces, early);
                        // What a face takes was measured once more since it was decided how many there are. The usual six are always drawn.
                        over += u32::from(stats.light_probe_faces > 6 && takes > may * 1.2);
                        missed += u32::from(refresh_ms > 0.0 && busy_ms.max(waited_ms) > refresh_ms);
                        (frames, faces) = (frames + 1, faces + stats.light_probe_faces);
                        if begins {
                            at_first = (at_first.0 + 1, at_first.1 + stats.light_probe_faces);
                        }
                    }
                    if frame > 60 && stats.light_probes > 0 && stats.light_probes_left == 0 {
                        break;
                    }
                }
                let (_, passes) = rig.render.scene.as_ref().unwrap();
                let costs = passes.gi.pace.costs();
                println!("refresh {refresh_ms:.1} ms, {faces} faces in {frames} frames, {over} over their time, {missed} too late, {costs:?} ms a face, {at_first:?} frames and faces of the first round");
                assert_eq!(rig.render.stats().light_probes_left, 0);
                assert!(at_first.0 > 0 && costs[0].is_some());
                assert!(costs[1].is_some_and(|ms| ms > 0.0) || !rig.render.gpu.caps.timestamps, "the GPU never told what a face takes");
                // Others work on this computer too while the tests run, so what a frame really took is only written down.
                assert!(over * 20 <= frames, "{over} of {frames}");
                f64::from(at_first.1) / f64::from(at_first.0)
            });
            assert!(with > without * 1.5, "{with} faces a frame with a display of 60 images a second, {without} without");
        }

        #[test]
        #[ignore = "needs a GPU"]
        fn a_pick_names_what_is_under_the_pixel_and_the_statistics_arrive() {
            let mut rig = Rig::new(2);
            rig.render.time_steps(true);
            for epoch in 1..12 {
                rig.world.epoch = epoch;
                rig.draw();
            }
            let stats = rig.render.stats().clone();
            println!("{stats:?}");
            assert_eq!((stats.instances, stats.overflow, stats.pages_missing), (2, 0, 0));
            assert!(stats.pages_resident > 0 && stats.triangles > 0);
            assert!(stats.clusters_hardware + stats.clusters_software > 0);
            // The second sheet lies 100 units away, where the camera doesn't look.
            assert_eq!((stats.instances_seen, stats.instances_put_off), (1, 0));
            assert!((1..=stats.clusters_hardware + stats.clusters_software).contains(&stats.clusters_first));
            assert_eq!(stats.gpu_ms.len(), if rig.render.gpu.caps.timestamps { FRAME.len() } else { 0 });

            let tickets = [[160, 100], [0, 0], [320, 0]].map(|pixel| rig.render.pick(0, pixel));
            assert_eq!(rig.render.picked(tickets[0]), PickAnswer::Pending);
            for _ in 0..4 {
                rig.draw();
            }
            let [hit, sky, outside] = tickets.map(|ticket| rig.render.picked(ticket));
            let PickAnswer::Hit(hit) = hit else { panic!("{hit:?}") };
            println!("{hit:?}");
            assert_eq!((hit.instance, hit.entity), (0, 100));
            assert!(Vec2::new(hit.position.x, hit.position.z).length() < 0.1, "{hit:?}");
            assert!((hit.normal.length() - 1.0).abs() < 1e-4 && hit.normal.y > 0.0);
            assert_eq!([sky, outside], [PickAnswer::Nothing; 2]);
            assert_eq!(rig.render.picked(tickets[0]), PickAnswer::Nothing, "a ticket is good for one answer");

            // The same from the picture at rest.
            let ticket = rig.render.pick(0, [160, 100]);
            rig.touch_up();
            rig.render.receive_picks();
            rig.device.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
            let PickAnswer::Hit(again) = rig.render.picked(ticket) else { panic!("nothing was hit") };
            assert_eq!((again.instance, again.entity), (hit.instance, hit.entity));
            // Every frame looks a part of a pixel past the last one.
            assert!(again.position.distance(hit.position) < 0.1, "{again:?}");
        }

        /// A step that forgets to set something would go on with what the step before it has left in the pass.
        #[test]
        #[ignore = "needs a GPU"]
        fn steps_that_share_a_pass_draw_the_same_picture() {
            // From the third on their commands are closed in parts, and those of the last two go to the card one after the other.
            let pictures = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 20.0, 0.0], [1.0, 20.0, 0.0], [0.0, 20.0, 1.0], [1.0, 20.0, 1.0]].map(|[few, apart, early]| {
                crate::trial::FEW_PASSES.set(few);
                crate::trial::CLOSE_APART.set(apart);
                crate::trial::HAND_EARLY.set(early);
                let mut rig = Rig::new(2);
                let world = &mut rig.world;
                world.instances[1] = instance_at(0, 2.0);
                world.instances[1].world[0][3] = 3.0;
                world.instances[1].prev_world = world.instances[1].world;
                world.instances[1].material_base = 4;
                let glass = GpuMaterial { shader_class: horizon_nanite::gpu::CLASS_GLASS, opacity: 0.3, roughness: 0.2, ior: 1.5, ..Default::default() };
                world.instances[1].flags |= crate::glass::instance_flags([&glass]);
                world.materials.push(glass);
                world.instance_materials[4..].fill(1);
                world.lights = vec![GpuLight { position: [1.0, 4.0, 1.0], range: 20.0, color: [900.0, 700.0, 500.0], shadow: 1, source_radius: 0.1, ..Zeroable::zeroed() }];
                world.environment.fog_density = 0.02;
                world.views[0].settings.auto_exposure = false;
                rig.render.make(&rig.world, true);
                for epoch in 1..24 {
                    rig.world.epoch = epoch;
                    rig.draw();
                }
                let parts = rig.render.closing.parts_before;
                println!("few_passes {few}, close_apart {apart}, hand_early {early}: {parts} parts");
                assert!(if apart > 0.0 { parts > 2 } else { parts == 0 });
                rig.picture()
            });
            crate::trial::FEW_PASSES.set(crate::trial::FEW_PASSES.usual);
            crate::trial::CLOSE_APART.set(crate::trial::CLOSE_APART.usual);
            crate::trial::HAND_EARLY.set(crate::trial::HAND_EARLY.usual);
            assert!(pictures[0].chunks(4).any(|pixel| pixel != &pictures[0][..4]), "nothing was drawn");
            let others = [1, 2, 3, 4, 5].map(|way: usize| pictures[0].iter().zip(&pictures[way]).filter(|(one, two)| one != two).count());
            assert_eq!(others, [0; 5], "bytes of {}", pictures[0].len());
        }

        /// The line is the same whether the scene was drawn for it or not, and it goes without a trace.
        #[test]
        #[ignore = "needs a GPU"]
        fn a_line_is_drawn_over_a_picture_at_rest() {
            let mut rig = Rig::new(2);
            rig.world.views[0].settings.taa = false;
            rig.world.views[0].settings.auto_exposure = false;
            for _ in 0..12 {
                rig.world.epoch += 1;
                rig.draw();
            }
            let plain = rig.picture();
            let mark = |rig: &mut Rig, user: u32| {
                rig.world.epoch += 1;
                (rig.world.moved, rig.world.only_marks) = (vec![0..1], true);
                rig.world.instances[0].user = user;
                rig.world.views[0].outline = (user != 0).then_some([1.0, 0.0, 0.0]);
            };
            mark(&mut rig, crate::debug::MARKED);
            rig.touch_up();
            let lined = rig.picture();
            assert_ne!(lined, plain);
            mark(&mut rig, 0);
            rig.touch_up();
            assert!(rig.picture() == plain);
            mark(&mut rig, crate::debug::MARKED);
            rig.draw();
            assert!(rig.picture() == lined);
        }

        #[test]
        #[ignore = "needs a GPU"]
        fn the_outline_follows_a_crate_at_its_contact_with_the_floor() {
            let mut rig = Rig::new(2);
            let cube = horizon_nanite::mesh3d::primitives::cuboid(Vec3::ONE);
            rig.world.meshes[0].1 = Arc::new(horizon_nanite::cook(&cube, &Default::default(), &horizon_nanite::SerialJobs).unwrap());
            let floor = [[8.0, 0.0, 0.0, 0.0], [0.0, 0.2, 0.0, -0.1], [0.0, 0.0, 8.0, 0.0]];
            let front = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.5], [0.0, 0.0, 1.0, 0.0]];
            for (instance, (world, max_scale)) in rig.world.instances.iter_mut().zip([(floor, 8.0), (front, 1.0)]) {
                (instance.world, instance.prev_world, instance.max_scale) = (world, world, max_scale);
            }
            rig.world.views[0].settings.taa = false;
            rig.world.views[0].settings.auto_exposure = false;

            let mark = |rig: &mut Rig, selected: usize| {
                rig.world.epoch += 1;
                (rig.world.moved, rig.world.only_marks) = (vec![0..2], true);
                for (at, instance) in rig.world.instances.iter_mut().enumerate() {
                    instance.user = if at == selected { crate::debug::MARKED } else { 0 };
                }
                rig.world.views[0].outline = Some([1.0, 0.0, 0.0]);
                rig.touch_up();
                rig.picture()
            };

            for (name, eye) in [("from near the floor", Vec3::new(0.0, 2.0, 10.0)), ("from above", Vec3::new(0.0, 8.0, 3.0))] {
                let camera = Camera {
                    position: eye,
                    rotation: glam::Quat::from_mat4(&glam::camera::rh::view::look_at_mat4(eye, Vec3::Y * 0.5, Vec3::Y)).conjugate(),
                    ..Default::default()
                };
                rig.world.views[0].camera = camera;
                rig.world.views[0].previous = camera;
                rig.world.views[0].outline = None;
                (rig.world.moved, rig.world.only_marks) = (vec![0..2], false);
                for instance in &mut rig.world.instances {
                    instance.user = 0;
                }
                for _ in 0..12 {
                    rig.world.epoch += 1;
                    rig.draw();
                }
                let plain = rig.picture();
                let [width, height] = rig.world.views[0].extent;
                let projection = crate::view::view_projection(&camera, width as f32 / height as f32, glam::Vec2::ZERO);
                let pixel = |point: Vec3| {
                    let clip = projection * (point - eye).extend(1.0);
                    let at = (clip.truncate().truncate() / clip.w) * glam::Vec2::new(0.5, -0.5) + glam::Vec2::splat(0.5);
                    (at * glam::Vec2::new(width as f32, height as f32)).floor().as_ivec2()
                };
                let is_lined = |picture: &[u8], x: i32, y: i32| {
                    let i = (y as usize * width as usize + x as usize) * 4;
                    picture[i..i + 4] != plain[i..i + 4]
                };
                let foot = pixel(Vec3::new(0.0, 0.0, 0.5));
                let crate_lined = mark(&mut rig, 1);
                for (edge, point) in [
                    ("left", Vec3::new(-0.5, 0.5, 0.5)),
                    ("right", Vec3::new(0.5, 0.5, 0.5)),
                    ("top", Vec3::new(0.0, 1.0, -0.5)),
                    ("foot", Vec3::new(0.0, 0.0, 0.5)),
                ] {
                    let p = pixel(point);
                    assert!((p.y - 2..=p.y + 3).any(|y| (p.x - 3..=p.x + 3).any(|x| is_lined(&crate_lined, x, y))),
                        "the {edge} of the crate needs a line {name}");
                }
                let floor_lined = mark(&mut rig, 0);
                assert_ne!(floor_lined, plain, "the floor still has an outline {name}");
                assert!((foot.y - 4..foot.y).all(|y| (foot.x - 3..=foot.x + 3).all(|x| !is_lined(&floor_lined, x, y))),
                    "the floor outline must keep off the visible face of the crate {name}");
            }
        }
    }
}
