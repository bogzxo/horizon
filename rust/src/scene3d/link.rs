//! How a render world gets to the renderer without the two ever waiting for each other.
//!
//! Meshes are sent once, but a frame may be dropped on its way, the device may be lost, and another scene
//! may take the renderer over. So the renderer says which epoch it has, in a [`Link`] both sides hold, and
//! the extraction sends every mesh that is newer. A renderer that starts afresh has epoch 0 and gets all.

use std::fmt;
use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};

#[cfg(not(target_arch = "wasm32"))]
use crate::core::threading::WorkScheduler;
use crate::core::Stopwatch;
use crate::graphics::GraphicsDevice;
use crate::render3d::nanite::gpu::{GpuEnvironment, GpuLight, GpuMaterial};
use crate::render3d::{Caps3D, DebugView, GpuLayers, LightStore, PageJobs, Render3D, RenderWorld3D, Settings3D, View3D};

/// What the renderer tells the extraction.
#[derive(Default)]
pub(super) struct Link {
    /// Every mesh up to this epoch is with the renderer.
    taken: AtomicU64,
    /// The last epoch that was drawn.
    drawn: AtomicU64,
    /// Whether the renderer's device reads BC7: 0 until one has drawn, then 1 for no and 2 for yes.
    bc7: AtomicU8,
}

impl Link {
    pub(super) fn taken(&self) -> u64 {
        self.taken.load(Ordering::Acquire)
    }
    pub(super) fn drawn(&self) -> u64 {
        self.drawn.load(Ordering::Acquire)
    }
    /// `None` until there is a renderer.
    pub(super) fn bc7(&self) -> Option<bool> {
        self.bc7.load(Ordering::Acquire).checked_sub(1).map(|yes| yes != 0)
    }
}

/// One extracted world on its way to the renderer. Cheap to clone. Hand it to
/// [`SceneRenderer3D::draw`], which also reports back that it was drawn.
#[derive(Clone)]
pub struct WorldFrame3D {
    pub(super) world: Arc<RenderWorld3D>,
    /// The meshes in it are those after this epoch. A renderer that has less lacks some.
    pub(super) since: u64,
    pub(super) link: Arc<Link>,
    /// Where the light of its probes is kept.
    pub(super) light: Option<Arc<dyn LightStore>>,
}

impl Deref for WorldFrame3D {
    type Target = RenderWorld3D;
    fn deref(&self) -> &RenderWorld3D {
        &self.world
    }
}

impl fmt::Debug for WorldFrame3D {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorldFrame3D")
            .field("epoch", &self.epoch)
            .field("views", &self.views.len())
            .field("instances", &self.instances.len())
            .finish_non_exhaustive()
    }
}

/// The renderer's end: which meshes it holds, and of which scene.
#[derive(Default)]
pub(super) struct Receiver {
    link: Option<Arc<Link>>,
    taken: u64,
    /// Whether the device reads BC7.
    bc7: bool,
}

impl Receiver {
    fn new(bc7: bool) -> Self {
        Self { link: None, taken: 0, bc7 }
    }

    /// Whether `frame` is from another scene than the last one, so that everything has to be forgotten.
    fn switch(&mut self, frame: &WorldFrame3D) -> bool {
        if self.link.as_ref().is_some_and(|link| Arc::ptr_eq(link, &frame.link)) {
            return false;
        }
        let first = self.link.is_none();
        self.leave();
        self.link = Some(frame.link.clone());
        !first
    }

    /// Call it when the frame is recorded.
    fn drew(&mut self, frame: &WorldFrame3D) {
        // A frame that was made for a renderer with more meshes than this one lacks some. The scene hears
        // about it below and sends them all.
        if frame.since <= self.taken {
            self.taken = self.taken.max(frame.epoch);
        }
        frame.link.bc7.store(1 + u8::from(self.bc7), Ordering::Release);
        frame.link.taken.store(self.taken, Ordering::Release);
        frame.link.drawn.store(frame.epoch, Ordering::Release);
    }

    /// The scene's meshes are gone from the GPU.
    fn leave(&mut self) {
        if let Some(link) = self.link.take() {
            link.taken.store(0, Ordering::Release);
        }
        self.taken = 0;
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.leave();
    }
}

/// A [`Render3D`] and the layers it fills, for whoever presents [`WorldFrame3D`]s. After a lost device make
/// a new one on the new device: the scene sends everything again by itself.
pub struct SceneRenderer3D {
    render: Render3D,
    layers: GpuLayers,
    receiver: Receiver,
    /// Page reads that are under way.
    reads: Arc<AtomicUsize>,
    /// Frames in a row in which nothing changed, and when that began.
    quiet: u32,
    since: Stopwatch,
    /// After how many of them the picture is what it will stay.
    settled: u32,
    /// How the views of the last frame were drawn.
    looks: Vec<([u32; 2], Settings3D, DebugView)>,
    shine: Shine,
}

/// What the last frame's picture was made of beside its shapes, of which the world says itself what is new.
#[derive(Default)]
struct Shine {
    lights: Vec<GpuLight>,
    materials: Vec<GpuMaterial>,
    /// Which of them the instances wear.
    worn: Vec<u32>,
    environment: GpuEnvironment,
}

impl Shine {
    /// Whether `world` has another one, which it then keeps. Allocates only when there is more than ever before.
    fn changes(&mut self, world: &RenderWorld3D) -> bool {
        fn differ<T: bytemuck::Pod>(old: &mut Vec<T>, new: &[T]) -> bool {
            let differ = bytemuck::cast_slice::<T, u8>(old) != bytemuck::cast_slice::<T, u8>(new);
            if differ {
                old.clear();
                old.extend_from_slice(new);
            }
            differ
        }
        let environment = bytemuck::bytes_of(&self.environment) != bytemuck::bytes_of(&world.environment);
        self.environment = world.environment;
        differ(&mut self.lights, &world.lights)
            | differ(&mut self.materials, &world.materials)
            | differ(&mut self.worn, &world.instance_materials)
            | environment
    }
}

/// Counts the reads while they run on the workers.
struct Counted {
    jobs: Arc<dyn PageJobs>,
    running: Arc<AtomicUsize>,
}

/// Counts down when the read is over, or when it was never run.
struct Running(Arc<AtomicUsize>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl PageJobs for Counted {
    fn start(&self, job: Box<dyn FnOnce() + Send>) {
        self.running.fetch_add(1, Ordering::AcqRel);
        let running = Running(self.running.clone());
        self.jobs.start(Box::new(move || {
            job();
            drop(running);
        }));
    }
}

/// Frames without a change after which every page has arrived.
const QUIET: u32 = 8;
/// And after which the antialiasing has the 40 frames it takes the mean of.
const SMOOTH: u32 = QUIET + 40;
/// Seconds after which it is over in any case. The exposure is then within a hundredth of where it goes: it gets
/// used to the dark at a rate of 1 a second.
const LONGEST: f32 = 5.0;

impl SceneRenderer3D {
    /// Reads of the page streamer go through `jobs`.
    pub fn new(device: &GraphicsDevice, caps: Caps3D, jobs: Arc<dyn PageJobs>) -> Self {
        let reads = Arc::new(AtomicUsize::new(0));
        let render = Render3D::new(device, caps, Arc::new(Counted { jobs, running: reads.clone() }));
        let receiver = Receiver::new(caps.bc);
        Self {
            render,
            layers: GpuLayers::default(),
            receiver,
            reads,
            quiet: 0,
            since: Stopwatch::start(),
            settled: QUIET,
            looks: vec![],
            shine: Shine::default(),
        }
    }

    /// With everything the device was made with, and two workers of its own.
    pub fn on(device: &GraphicsDevice) -> Self {
        let caps = Caps3D::offered(device.device.features(), &device.device.limits());
        // There are no threads in the browser, where the pages are in memory anyway.
        #[cfg(target_arch = "wasm32")]
        let jobs: Arc<dyn PageJobs> = Arc::new(crate::render3d::InlineJobs);
        #[cfg(not(target_arch = "wasm32"))]
        let jobs: Arc<dyn PageJobs> = Arc::new(WorkScheduler::new(2));
        Self::new(device, caps, jobs)
    }

    /// Records every view of the frame. Submit `encoder` before the canvas that shows the
    /// [`layers`](Self::layers) is drawn.
    pub fn draw(&mut self, encoder: &mut wgpu::CommandEncoder, frame: &WorldFrame3D) {
        if frame.views.is_empty() {
            return self.rest();
        }
        if self.receiver.switch(frame) {
            self.render.forget_scene();
        }
        self.layers.clear();
        self.render.prepare(frame);
        self.render.keep_light(frame.light.clone());
        self.render.encode(encoder, frame, &mut self.layers);
        self.receiver.drew(frame);
        let still = |view: &View3D| !view.cut && view.camera == view.previous;
        let changed = !frame.meshes.is_empty()
            || !frame.textures.is_empty()
            || !frame.moved.is_empty()
            || !frame.views.iter().all(still)
            || self.shine.changes(frame);
        let look = |view: &View3D| (view.extent, view.settings.clone(), view.debug);
        let same = self.looks.iter().cloned().eq(frame.views.iter().map(look));
        if !same {
            self.looks.clear();
            self.looks.extend(frame.views.iter().map(look));
        }
        let probes = self.render.stats().light_probes_left > 0;
        if changed || !same || probes || self.reads.load(Ordering::Acquire) > 0 {
            (self.quiet, self.since) = (0, Stopwatch::start());
        } else {
            self.quiet = self.quiet.saturating_add(1);
        }
        let needs = |view: &View3D| match (view.debug, view.settings.auto_exposure, view.settings.taa) {
            // Nothing says when the exposure has arrived, so it gets all the time there is.
            (DebugView::Lit, true, _) => u32::MAX,
            (DebugView::Lit, false, true) => SMOOTH,
            _ => QUIET,
        };
        self.settled = frame.views.iter().map(needs).max().unwrap_or(QUIET);
    }

    /// Whether the picture may still change although the scene doesn't: pages arrive a few frames after they
    /// were asked for, and what the shaders ask for is known a few frames after that. Then the antialiasing
    /// needs some frames to become smooth, and the exposure some seconds to get used to the light.
    pub fn wants_frame(&self) -> bool {
        self.quiet < QUIET || self.quiet < self.settled && self.since.elapsed() < LONGEST
    }

    /// Tells it about a frame without a 3D scene, after which there is nothing to wait for.
    pub fn rest(&mut self) {
        (self.quiet, self.settled) = (QUIET, QUIET);
    }

    pub fn layers(&self) -> &GpuLayers {
        &self.layers
    }

    /// For statistics and picks.
    pub fn render(&self) -> &Render3D {
        &self.render
    }
    pub fn render_mut(&mut self) -> &mut Render3D {
        &mut self.render
    }
}

/// Stands in for the renderer in tests without a GPU.
#[cfg(test)]
#[derive(Default)]
pub(super) struct FakeRenderer {
    receiver: Receiver,
    pub meshes: std::collections::BTreeMap<u32, Arc<dyn crate::render3d::nanite::MeshAsset>>,
    pub textures: std::collections::BTreeMap<u16, Arc<crate::render3d::CookedTexture>>,
    pub instances: Vec<crate::render3d::nanite::gpu::GpuInstance>,
    pub epoch: u64,
    /// Instances copied for the last frame.
    pub uploaded: usize,
}

#[cfg(test)]
impl FakeRenderer {
    pub fn with_bc7() -> Self {
        Self { receiver: Receiver::new(true), ..Default::default() }
    }
    /// Keeps the rules of `Render3D::prepare`.
    pub fn draw(&mut self, frame: &WorldFrame3D) {
        if self.receiver.switch(frame) {
            self.meshes.clear();
            self.textures.clear();
            self.epoch = 0;
        }
        for (handle, mesh) in &frame.meshes {
            self.meshes.insert(handle.0, mesh.clone());
        }
        for (handle, texture) in &frame.textures {
            self.textures.insert(*handle, texture.clone());
        }
        self.instances.resize(frame.instances.len(), bytemuck::Zeroable::zeroed());
        let whole = [0..frame.instances.len() as u32];
        let ranges = if self.epoch != 0 && frame.epoch == self.epoch + 1 { &frame.moved[..] } else { &whole[..] };
        self.uploaded = 0;
        for range in ranges {
            let range = range.start as usize..range.end as usize;
            self.uploaded += range.len();
            self.instances[range.clone()].copy_from_slice(&frame.instances[range]);
        }
        self.epoch = frame.epoch;
        self.receiver.drew(frame);
    }
}
