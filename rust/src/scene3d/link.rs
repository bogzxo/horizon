//! How a render world gets to the renderer without the two ever waiting for each other.
//!
//! Meshes are sent once, but a frame may be dropped on its way, the device may be lost, and another scene
//! may take the renderer over. So the renderer says which epoch it has, in a [`Link`] both sides hold, and
//! the extraction sends every mesh that is newer. A renderer that starts afresh has epoch 0 and gets all.

use std::fmt;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[cfg(not(target_arch = "wasm32"))]
use crate::core::threading::WorkScheduler;
use crate::assets3d::CookId;
use crate::core::Stopwatch;
use crate::graphics::GraphicsDevice;
use crate::render3d::grass::GrassField;
use crate::render3d::particles::Emitter;
use crate::render3d::memory::CardMemory;
use crate::render3d::nanite::gpu::{GpuEnvironment, GpuLight, GpuMaterial};
use crate::render3d::trial::KEEP_SCENE;
use crate::render3d::water::Water;
use crate::render3d::wind::Wind;
use crate::render3d::{
    Caps3D, DebugView, GpuLayers, LightShares, LightStore, PageJobs, PickAnswer, PickTicket, Render3D, RenderWorld3D,
    Settings3D, Soon, Stats3D, TEXTURE_ARRAYS, View3D, Weather3D,
};

use super::held::{Held, Listed};

/// What the renderer tells the extraction.
#[derive(Default)]
pub(super) struct Link {
    /// Every mesh up to this epoch is with the renderer.
    taken: AtomicU64,
    /// The last epoch that was drawn.
    drawn: AtomicU64,
    /// So many pictures in a row brought nothing new and lacked no geometry.
    whole: AtomicU32,
    /// Last reason the renderer reset the count of complete pictures.
    pending: AtomicU8,
    /// The last picture lacked nothing but the light of the probes, see `SceneRenderer3D::waits_for_light`.
    lights: AtomicBool,
    /// The last picture goes without some pages of geometry because they can't come, see [`Patience`].
    without: AtomicBool,
    /// The last picture went without what needs pipelines that were still being made.
    pipelines: AtomicBool,
    /// How many pages of geometry the renderer held after the last picture, and how many it lacked.
    pages: [AtomicU32; 2],
    /// How much of the light that a cover waits for is there, from 0 to 1 as the bits of an `f32`.
    lit: AtomicU32,
    /// Whether the renderer's device reads BC7: 0 until one has drawn, then 1 for no and 2 for yes.
    bc7: AtomicU8,
    /// Which texture the extraction put behind which handle, and the epoch in which it was sent.
    maps: Mutex<Vec<(u16, CookId, u64)>>,
    /// What the renderer had when it came from another scene. The extraction takes it once.
    heritage: Mutex<Option<Heritage>>,
    /// Whether a frame that would look like the last one is left undrawn.
    rests: AtomicBool,
    /// Whether the scene goes without a picture until the renderer is made.
    patient: AtomicBool,
    talk: Mutex<Talk>,
    /// Whether the renderer wants to log what the extraction holds, and the answer.
    asks_held: AtomicBool,
    held: Mutex<Held>,
    /// Who of [`RenderWorld3D::soon`] can be drawn without holes. `None` until a renderer has said so.
    ready: Mutex<Option<Vec<u64>>>,
    /// Those of which it can't draw anything yet.
    absent: Mutex<Vec<u64>>,
}

/// Textures of the scene before that are still on the card.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Heritage {
    pub maps: Vec<(u16, CookId)>,
    /// How many layers each array has.
    pub layers: [u32; TEXTURE_ARRAYS],
}

impl Link {
    pub fn name_maps(&self, maps: impl Iterator<Item = (u16, CookId, u64)>) {
        let mut own = self.maps.lock().unwrap_or_else(PoisonError::into_inner);
        own.clear();
        own.extend(maps);
    }

    pub fn take_heritage(&self) -> Option<Heritage> {
        self.heritage.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    /// Whether the renderer has the geometry of these. Without a renderer nobody waits for one.
    pub fn are_ready(&self, ids: impl IntoIterator<Item = u64>) -> bool {
        let ready = self.ready.lock().unwrap_or_else(PoisonError::into_inner);
        ready.as_ref().is_none_or(|ready| ids.into_iter().all(|id| ready.contains(&id)))
    }

    pub fn is_ready(&self, ids: &[u64]) {
        let mut ready = self.ready.lock().unwrap_or_else(PoisonError::into_inner);
        let ready = ready.get_or_insert_default();
        ready.clear();
        ready.extend_from_slice(ids);
    }

    /// Whether the renderer has nothing at all to draw for this one.
    pub fn lacks(&self, id: u64) -> bool {
        self.absent.lock().unwrap_or_else(PoisonError::into_inner).contains(&id)
    }

    pub fn is_absent(&self, ids: &[u64]) {
        let mut absent = self.absent.lock().unwrap_or_else(PoisonError::into_inner);
        absent.clear();
        absent.extend_from_slice(ids);
    }

    /// Calls `held` only if somebody asked since the last time.
    pub fn tell_held(&self, held: impl FnOnce() -> Held) {
        if self.asks_held.swap(false, Ordering::AcqRel) {
            *self.held.lock().unwrap_or_else(PoisonError::into_inner) = held();
        }
    }
}

/// What a scene without a renderer of its own asks for, and is told. Locked for moments only.
#[derive(Default)]
pub(super) struct Talk {
    /// The number of the last pick.
    asked: u64,
    /// The last few, oldest first.
    picks: Vec<Ask>,
    /// Kept only for a scene that wants them.
    stats: Option<Stats3D>,
}

/// One pick on its way to the renderer and back.
struct Ask {
    number: u64,
    stage: Stage,
}

enum Stage {
    Asked { view: usize, pixel: [u32; 2] },
    Drawing(PickTicket),
    Answered(PickAnswer),
}

/// More picks than this at once are of no use, and the renderer answers no more.
const MOST_PICKS: usize = 16;

impl Talk {
    fn ask(&mut self, view: usize, pixel: [u32; 2]) -> PickTicket {
        if self.picks.len() == MOST_PICKS {
            self.picks.remove(0);
        }
        self.asked += 1;
        self.picks.push(Ask { number: self.asked, stage: Stage::Asked { view, pixel } });
        PickTicket(self.asked)
    }

    /// Once the answer is not `Pending` the ticket is used up.
    fn answer(&mut self, ticket: PickTicket) -> PickAnswer {
        let Some(at) = self.picks.iter().position(|ask| ask.number == ticket.0) else {
            return PickAnswer::Nothing;
        };
        let Stage::Answered(answer) = self.picks[at].stage else { return PickAnswer::Pending };
        self.picks.remove(at);
        answer
    }

    fn is_waiting(&self) -> bool {
        self.picks.iter().any(|ask| !matches!(ask.stage, Stage::Answered(_)))
    }

    /// The renderer that had them is gone, so the next one is asked again. Where they were drawn is forgotten
    /// by then, and a click from before means nothing in the new picture.
    fn give_up(&mut self) {
        for ask in &mut self.picks {
            if matches!(ask.stage, Stage::Drawing(_)) {
                ask.stage = Stage::Answered(PickAnswer::Nothing);
            }
        }
    }
}

impl Link {
    fn talk(&self) -> MutexGuard<'_, Talk> {
        self.talk.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub(super) fn rest_when_still(&self, on: bool) {
        self.rests.store(on, Ordering::Release);
    }
    pub(super) fn wait_for_renderer(&self, on: bool) {
        self.patient.store(on, Ordering::Release);
    }
    pub(super) fn ask(&self, view: usize, pixel: [u32; 2]) -> PickTicket {
        self.talk().ask(view, pixel)
    }
    pub(super) fn answer(&self, ticket: PickTicket) -> PickAnswer {
        self.talk().answer(ticket)
    }
    pub(super) fn read_stats(&self, into: &mut Stats3D) {
        into.clone_from(self.talk().stats.get_or_insert_default());
    }
    pub(super) fn taken(&self) -> u64 {
        self.taken.load(Ordering::Acquire)
    }
    pub(super) fn drawn(&self) -> u64 {
        self.drawn.load(Ordering::Acquire)
    }
    pub(super) fn waiting_for(&self) -> String {
        let why = match self.pending.load(Ordering::Acquire) {
            1 => "new meshes or textures",
            2 => "a camera cut",
            3 => "geometry page reads",
            4 => "finer geometry",
            5 => "graphics pipelines",
            6 => "probe lighting",
            7 => "collision or plant preparation",
            8 => "native ray geometry",
            _ => "the first complete frame",
        };
        let frames = self.whole.load(Ordering::Acquire);
        format!("{frames} of {} consecutive complete frames after {why}", Self::WHOLE)
    }

    /// The renderer hears some frames later what a picture lacked.
    const WHOLE: u32 = 8;
    pub(super) fn is_whole(&self) -> bool {
        self.whole.load(Ordering::Acquire) >= Self::WHOLE
    }
    /// The picture counts as whole after so many more. By then the renderer has heard of what they lacked.
    pub(super) fn looks_again(&self) {
        const MORE: u32 = 4;
        self.whole.fetch_min(Self::WHOLE - MORE, Ordering::AcqRel);
    }
    /// Pages of geometry the renderer holds, and those the last picture lacked.
    pub(super) fn pages(&self) -> [u32; 2] {
        self.pages.each_ref().map(|pages| pages.load(Ordering::Acquire))
    }
    pub(super) fn preparing_ground(&self) {
        self.pending.store(7, Ordering::Release);
        self.drew(true);
    }
    pub(super) fn drew(&self, lacks: bool) {
        let before = self.whole.load(Ordering::Acquire);
        self.whole.store(if lacks { 0 } else { before.saturating_add(1) }, Ordering::Release);
    }
    pub(super) fn lacks_pipelines(&self) -> bool {
        self.pipelines.load(Ordering::Acquire)
    }
    /// How much of the light that a loading screen waits for was there with the last picture, from 0 to 1.
    pub(super) fn lit(&self) -> f32 {
        f32::from_bits(self.lit.load(Ordering::Acquire))
    }
    /// Whether nothing but the light of the probes was missing in the last picture. The renderer knows how long that may take.
    pub(super) fn waits_for_light(&self) -> bool {
        self.lights.load(Ordering::Acquire)
    }
    pub(super) fn lacks_only_light(&self, is: bool) {
        self.lights.store(is, Ordering::Release);
    }
    /// Whether the last picture lacked geometry that nobody waits for any more, because it can't come.
    pub(super) fn goes_without_pages(&self) -> bool {
        self.without.load(Ordering::Acquire)
    }
    /// Says what the device reads before its renderer is made, so that the scene's textures are read beside it.
    fn will_read(&self, device: &GraphicsDevice) {
        let caps = Caps3D::offered(device.device.features(), &device.device.limits());
        self.bc7.store(1 + u8::from(caps.bc), Ordering::Release);
    }

    /// Whether the device reads BC7. `None` until there is one.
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

impl WorldFrame3D {
    /// Whether it is the view of an editor, see [`Extractor3D::rest_when_still`](super::Extractor3D::rest_when_still).
    pub(crate) fn rests(&self) -> bool {
        self.link.rests.load(Ordering::Acquire)
    }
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
    /// Textures of the scene before, until the first frame of this one is recorded.
    left: Option<Vec<(u16, CookId)>>,
}

impl Receiver {
    fn new(bc7: bool) -> Self {
        Self { link: None, taken: 0, bc7, left: None }
    }

    /// Whether `frame` is from another scene than the last one, so that everything has to be forgotten.
    fn switch(&mut self, frame: &WorldFrame3D) -> bool {
        if self.link.as_ref().is_some_and(|link| Arc::ptr_eq(link, &frame.link)) {
            return false;
        }
        let first = self.link.is_none();
        self.left = self.link.as_ref().filter(|_| KEEP_SCENE.on()).map(|link| {
            let maps = link.maps.lock().unwrap_or_else(PoisonError::into_inner);
            // What was sent later never got here.
            maps.iter().filter(|(_, _, epoch)| *epoch <= self.taken).map(|(handle, id, _)| (*handle, *id)).collect()
        });
        self.leave();
        self.link = Some(frame.link.clone());
        !first
    }

    /// Call it when the frame is recorded. `layers` is how many each array of textures has now.
    fn drew(&mut self, frame: &WorldFrame3D, layers: impl FnOnce() -> [u32; TEXTURE_ARRAYS]) {
        // Before the scene hears of the device, because then it gives out its first handles.
        if let Some(maps) = self.left.take() {
            let heritage = Heritage { maps, layers: layers() };
            *frame.link.heritage.lock().unwrap_or_else(PoisonError::into_inner) = Some(heritage);
        }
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
            if KEEP_SCENE.on() {
                // When it is drawn again the handles may be others, so it gives none out until then.
                link.bc7.store(0, Ordering::Release);
            }
            link.whole.store(0, Ordering::Release);
            link.talk().give_up();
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
    /// How the views of the last frame were drawn, and the line round what is marked in them.
    looks: Vec<([u32; 2], Settings3D, DebugView, [bool; 2])>,
    lines: Vec<Option<[f32; 3]>>,
    shine: Shine,
    wind: Option<Wind>,
    card: Option<CardLog>,
    /// The last frame, while the light of its probes has yet to be written.
    unwritten: Option<WorldFrame3D>,
    /// The last frame of a covered picture that lacked nothing but light, and how long it has waited for that.
    dawn: Option<(Stopwatch, Dawn)>,
    /// The last frame of a covered picture, and how long it has waited for geometry in vain.
    patience: Option<(Stopwatch, Patience)>,
    /// What a view that stands still is drawn for, and since when the last frame is there.
    outstanding: Outstanding,
    /// What the last picture was to have ready.
    soon: Vec<Soon>,
    debug_drawings: u64,
    /// Whether the pipelines that only a later scene may need are still to be ordered, once the first scene is whole.
    ahead: bool,
    drawn: Stopwatch,
}

/// How long a loading screen waits for the light of the probes. First until each has some, as what they would light has only an estimate
/// before that. In a large scene that takes minutes, so it only waits a while once those around the camera have it. Then a moment more, in
/// which the walls lose their blotches: the first light of a probe is that of few rays, and its neighbours even it out.
#[derive(Debug, Default)]
struct Dawn {
    /// All seconds, those without light in which no frame stood still, and those since each probe has some.
    since: f32,
    dark: f32,
    evens: f32,
    is_lit: bool,
    is_over: bool,
}

impl Dawn {
    /// Seconds that a cover stays for nothing but light once the probes around the camera have some. The others go by an estimate then.
    const LONGEST_DARK: f32 = 5.0;
    /// Seconds that it stays when all have some. After two nobody sees a blotch, and from then on the light only gets a little brighter,
    /// which takes twenty more.
    const LONGEST_EVENS: f32 = 2.0;
    /// Seconds after which a cover comes off in any case once nothing but light is missing, also when no probe around the camera has any.
    /// On a very busy computer the light of the sky is better to look at than a loading screen.
    const LONGEST: f32 = 15.0;

    /// Whether it waits on, `elapsed` seconds after the last frame. `is_near` is whether the probes around the camera have light, and
    /// `is_done` whether nothing about the light changes any more.
    fn waits(&mut self, is_dark: bool, is_near: bool, is_done: bool, elapsed: f32) -> bool {
        if is_dark && self.is_lit {
            // Other probes than before.
            *self = Self::default();
        }
        if self.is_over {
            return false;
        }
        self.since += elapsed;
        // The first faces with light may hold up a frame for seconds on a busy computer, and no light comes in meanwhile.
        let counts = elapsed.min(STANDS_STILL);
        let is_enough = if is_dark {
            self.dark += counts;
            is_near && self.dark >= Self::LONGEST_DARK
        } else {
            self.evens += if self.is_lit { counts } else { 0.0 };
            self.is_lit = true;
            is_done || self.evens >= Self::LONGEST_EVENS
        };
        self.is_over = is_enough || self.since >= Self::LONGEST;
        !self.is_over
    }

    /// How much of the wait is over, from 0 to 1. `progress` is that of the light itself.
    fn share(&self, progress: f32) -> f32 {
        const DARK: f32 = Dawn::LONGEST_DARK / (Dawn::LONGEST_DARK + Dawn::LONGEST_EVENS);
        if self.is_over {
            1.0
        } else if self.is_lit {
            (DARK + (1.0 - DARK) * self.evens / Self::LONGEST_EVENS).min(0.99)
        } else {
            DARK * progress.max(self.dark / Self::LONGEST_DARK).min(1.0)
        }
    }
}

/// How long a loading screen waits for pages of geometry that can't come. In a scene that is larger than the memory for geometry some
/// are always missing, and those of a damaged file never arrive. A slow disk is no reason to give up: as long as a page is being read
/// and there is room for it, the scene stays covered.
#[derive(Debug, Default)]
struct Patience {
    /// The most pages that were ever there.
    most: u32,
    /// Seconds in which none of those that were missing could come.
    stuck: f32,
    /// The error of the last frame in pixels, the frames and seconds since it changed if it ever has, and how long the cover has stayed
    /// for that.
    error: f32,
    still: Option<(u32, f32)>,
    finer: f32,
}

impl Patience {
    /// Seconds after which it is over. By then what is asked for first is there, because the most urgent pages are read first.
    const LONGEST: f32 = 1.0;
    /// What a frame counts at most. While the graphics card is busy with something else one can take seconds, and then a single frame
    /// would decide.
    const FRAME: f32 = 0.1;

    /// Whether what is missing isn't worth another frame, `elapsed` seconds after the last one. Then that stays so until there are more
    /// pages than ever.
    fn is_over(&mut self, stats: &Stats3D, elapsed: f32) -> bool {
        let elapsed = elapsed.min(Self::FRAME);
        if stats.pages_resident > self.most {
            (self.most, self.stuck) = (stats.pages_resident, 0.0);
        } else if self.stuck < Self::LONGEST && stats.pages_missing > 0 {
            // In a full heap pages throw each other out, and between two of them there is room for a moment.
            self.stuck = if stats.pages_stuck { self.stuck + elapsed } else { (self.stuck - elapsed).max(0.0) };
        }
        self.stuck >= Self::LONGEST
    }

    /// Seconds that a cover stays at most for a finer level, and what a frame counts of them. On a busy computer that is 60 frames.
    const LONGEST_FINER: f32 = 3.0;
    const FINER_FRAME: f32 = 0.05;
    /// Frames and seconds without another error after which it stays as it is. When the memory has room again the renderer first makes
    /// sure that nothing is missing any more, for some 36 frames, and only then draws finer.
    const STILL: (u32, f32) = (48, 0.25);
    /// How many times the error that the settings ask for nobody sees any more.
    const FINE: f32 = 1.5;

    /// Whether the scene is about to get finer by itself. While much of it comes at once everything is drawn coarser for a while, for the
    /// memory or the lists of the renderer. Then nothing is missing at that level, and plants would be seen as cubes that shrink. A scene
    /// that stays coarser, because its triangle budget or the memory asks for it, isn't waited for. `asked` is the error of the settings.
    fn gets_finer(&mut self, stats: &Stats3D, asked: f32, elapsed: f32) -> bool {
        let before = std::mem::replace(&mut self.error, stats.error_px);
        if before > 0.0 && (stats.error_px - before).abs() > before * 0.0005 {
            self.still = Some((0, 0.0));
        } else if let Some((frames, seconds)) = &mut self.still {
            (*frames, *seconds) = (*frames + 1, *seconds + elapsed);
        }
        let changes = self.still.is_some_and(|(frames, seconds)| frames < Self::STILL.0 || seconds < Self::STILL.1);
        let is = changes && stats.error_px > asked * Self::FINE && self.finer < Self::LONGEST_FINER;
        self.finer += if is { elapsed.min(Self::FINER_FRAME) } else { 0.0 };
        is
    }
}

/// How long a view that stands still is drawn for geometry that isn't there. A page that couldn't be read is asked for again some
/// seconds later, and after a shortage of memory the renderer first makes sure that everything fits and then draws finer. Both only
/// go on with the next frame, so a view that stopped before would stay coarse until somebody moves the camera.
#[derive(Debug, Default)]
struct Outstanding {
    /// The most pages that were there since the scene last changed, and the error of the last frame in pixels.
    most: u32,
    error: f32,
    /// Seconds without more pages or another error, and seconds in all.
    stuck: f32,
    all: f32,
}

impl Outstanding {
    /// Seconds without anything new after which missing pages can't come, and after which the renderer stays at its level.
    const PAGES: f32 = 10.0;
    const LEVEL: f32 = 4.0;
    /// And in all. In a memory that is too small pages throw each other out for ever.
    const LONGEST: f32 = 60.0;
    /// What a frame counts at most, see [`Patience::FRAME`].
    const FRAME: f32 = 0.1;

    /// Whether more is to come, `elapsed` seconds after the last frame. `asked` is the error of the settings.
    fn is_coming(&mut self, stats: &Stats3D, asked: f32, elapsed: f32) -> bool {
        let elapsed = elapsed.min(Self::FRAME);
        let is_other = (stats.error_px - self.error).abs() > self.error * 0.0005;
        self.stuck = if is_other || stats.pages_resident > self.most { 0.0 } else { self.stuck + elapsed };
        (self.most, self.error, self.all) = (self.most.max(stats.pages_resident), stats.error_px, self.all + elapsed);
        let lacks = stats.pages_missing > 0 && self.stuck < Self::PAGES;
        let is_coarse = stats.error_px > asked * Patience::FINE && self.stuck < Self::LEVEL;
        (lacks || is_coarse) && self.all < Self::LONGEST
    }
}

/// Logs what the graphics card holds for the program whenever it changes, with `HORIZON_LOG_MEMORY=1`. Windows
/// counts it as private memory of the program too, so whoever looks for main memory has to take it off.
/// `HORIZON_LOG_MEMORY=2` also lists what it is made of, on the card and in main memory.
struct CardLog {
    device: horizon_gpu::Device,
    asked: Stopwatch,
    held: u64,
    lists: bool,
    /// When the last list was written, and what was in use then.
    listed: Option<(Stopwatch, u64)>,
}

/// Seconds between two lists at least. One is written when what is in use is another by a twentieth.
const LIST_EVERY: f32 = 5.0;

impl CardLog {
    fn on(device: &GraphicsDevice) -> Option<Self> {
        let value = std::env::var("HORIZON_LOG_MEMORY").unwrap_or_default();
        let wanted = !value.is_empty() && value != "0";
        wanted.then(|| Self {
            device: device.device.clone(),
            asked: Stopwatch::start(),
            held: 0,
            lists: value == "2",
            listed: None,
        })
    }

    /// At most five times a second, because the answer lists every buffer and texture.
    fn frame(&mut self, link: &Link, render: &Render3D) {
        if self.held != 0 && self.asked.elapsed() < 0.2 {
            return;
        }
        self.asked = Stopwatch::start();
        let Some(report) = self.device.generate_allocator_report() else { return };
        if std::mem::replace(&mut self.held, report.total_reserved_bytes) != report.total_reserved_bytes {
            let used = report.total_allocated_bytes >> 20;
            crate::core::log_info!("[Memory] GPU memory: {} MiB reserved, {used} in use.", report.total_reserved_bytes >> 20);
        }
        if self.lists {
            // The answer comes with the next frame, so the first list may have nothing of the scene yet.
            link.asks_held.store(true, Ordering::Release);
        }
        let differs = |last: u64| report.total_allocated_bytes.abs_diff(last) > last / 20;
        if self.lists && self.listed.as_ref().is_none_or(|(since, last)| since.elapsed() > LIST_EVERY && differs(*last)) {
            let mut kinds = link.held.lock().unwrap_or_else(PoisonError::into_inner).clone();
            kinds.extend(render.holds());
            if let Some(card) = CardMemory::of(&self.device) {
                self.listed = Some((Stopwatch::start(), card.used()));
                crate::core::log_info!("[Memory] Allocations by type:\n{}", Listed { kinds, card });
            }
        }
    }
}

/// What the last frame's picture was made of beside its shapes, of which the world says itself what is new.
#[derive(Default)]
struct Shine {
    lights: Vec<GpuLight>,
    materials: Vec<GpuMaterial>,
    /// Which of them the instances wear.
    worn: Vec<u32>,
    /// [`RenderWorld3D::material_versions`] of the two.
    versions: [u64; 2],
    environment: GpuEnvironment,
    grass: Vec<GrassField>,
    emitters: Vec<Emitter>,
    waters: Vec<Water>,
    weather: Option<Weather3D>,
    /// What the clouds leave of the light.
    shares: Option<LightShares>,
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
        let grass = self.grass.len() != world.grass.len()
            || self.grass.iter().zip(&world.grass).any(|(old, new)| !same_grass(old, new));
        if grass {
            self.grass.clone_from(&world.grass);
        }
        let particles = self.emitters != world.emitters;
        if particles {
            self.emitters.clone_from(&world.emitters);
        }
        let waters = self.waters.len() != world.waters.len()
            || self.waters.iter().zip(&world.waters).any(|(old, new)| !same_water(old, new));
        if waters {
            self.waters.clone_from(&world.waters);
        }
        let weather = match (&self.weather, &world.weather) {
            (Some(old), Some(new)) => !same_weather(old, new),
            (old, new) => old.is_some() != new.is_some(),
        };
        if weather {
            self.weather.clone_from(&world.weather);
        }
        let shares = self.shares.replace(world.shares) != Some(world.shares);
        let versions = std::mem::replace(&mut self.versions, world.material_versions);
        let is_new = |list: usize| versions[list] == 0 || versions[list] != world.material_versions[list];
        differ(&mut self.lights, &world.lights)
            | (is_new(0) && differ(&mut self.worn, &world.instance_materials))
            | (is_new(1) && differ(&mut self.materials, &world.materials))
            | environment
            | grass
            | particles
            | waters
            | weather
            | shares
    }
}

/// The seconds go on also while nothing falls, and then they are not seen.
fn same_weather(a: &Weather3D, b: &Weather3D) -> bool {
    let look = |weather: &Weather3D| {
        let on_the_ground = (weather.wetness, weather.puddles, weather.snow_depth);
        (weather.rain, weather.snow, weather.clouds, on_the_ground, weather.cover.as_ref().map(Arc::as_ptr))
    };
    look(a) == look(b)
}

/// The samples of a field and what is under them are never written to, so another `Arc` is another field.
fn same_grass(a: &GrassField, b: &GrassField) -> bool {
    let look = |field: &GrassField| {
        let colors = (field.root, field.tip, field.own);
        let lengths = [field.blade_height, field.blade_width, field.blades, field.full, field.reach];
        (field.origin, field.spacing, field.size, field.low, field.range, lengths, colors)
    };
    Arc::ptr_eq(&a.samples, &b.samples) && Arc::ptr_eq(&a.under, &b.under) && a.earths == b.earths && look(a) == look(b)
}

/// Waves with the same number are the same.
fn same_water(a: &Water, b: &Water) -> bool {
    let look = |water: &Water| {
        let waves = water.waves.as_ref().map(|waves| (waves.version, water.share));
        let place = (water.position, water.turn, water.size, water.is_disc);
        // The same river is the same `Arc`.
        let river = water.river.as_ref().map(std::sync::Arc::as_ptr);
        (place, water.color, water.clear, water.foam, waves, water.wind_gone, river)
    };
    look(a) == look(b)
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

/// A renderer that is made beside the window.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Making3D {
    thread: std::thread::JoinHandle<SceneRenderer3D>,
    /// Takes the first frame. Without it only what every scene needs is made.
    first: Option<std::sync::mpsc::Sender<WorldFrame3D>>,
    /// The newest one, with all that has loaded meanwhile.
    newest: Arc<Mutex<Option<WorldFrame3D>>>,
}

/// So many frames at most are drawn on the thread that makes a renderer, until one brings little. The first has most of the meshes and
/// textures of a scene, which takes a second or longer.
#[cfg(not(target_arch = "wasm32"))]
const CATCH_UP: usize = 8;
/// Seconds that a frame may take in a window.
#[cfg(not(target_arch = "wasm32"))]
const LITTLE: f32 = 0.02;

#[cfg(not(target_arch = "wasm32"))]
impl Making3D {
    /// Can be called before there is a window or a scene. Whoever gives it up lets go of the renderer too.
    pub fn begin(device: &GraphicsDevice) -> Option<Self> {
        let (first, frame) = std::sync::mpsc::channel::<WorldFrame3D>();
        let device = device.clone();
        let newest = Arc::new(Mutex::new(None::<WorldFrame3D>));
        let given = newest.clone();
        let make = move || {
            let mut made = SceneRenderer3D::on(&device);
            let started = Stopwatch::start();
            made.render.starts();
            made.render.begin();
            let begun = started.elapsed();
            let Ok(frame) = frame.recv() else { return made };
            let asked = started.elapsed();
            // Only an editor's view rests. Somebody works in it, and it shows the scene as soon as it can.
            // A scene with glass may be opened after one without. A game gets the pipelines of its glass when its first pane is there.
            made.ahead = frame.link.rests.load(Ordering::Acquire);
            if made.ahead {
                made.render.make_least(&frame);
            } else {
                made.render.make(&frame, false);
            }
            let pipelines = started.elapsed();
            // Some drivers go on compiling when something is first drawn.
            let mut encoder = device.encoder("The first 3D frame");
            made.draw(&mut encoder, &frame);
            let recorded = started.elapsed();
            device.submit(encoder);
            crate::core::log_info!(
                "[Startup] 3D renderer created in the background: pipelines of all scenes {:.0} ms, waited {:.0} ms for the scene, pipelines of the scene {:.0} ms, first frame {:.0} ms, submit {:.0} ms.",
                begun * 1000.0,
                (asked - begun) * 1000.0,
                (pipelines - asked) * 1000.0,
                (recorded - pipelines) * 1000.0,
                (started.elapsed() - recorded) * 1000.0
            );
            for _ in 0..CATCH_UP {
                let Some(frame) = given.lock().unwrap_or_else(PoisonError::into_inner).take() else { break };
                let began = Stopwatch::start();
                let mut encoder = device.encoder("A 3D frame before the first");
                made.draw(&mut encoder, &frame);
                device.submit(encoder);
                if began.elapsed() < LITTLE {
                    break;
                }
            }
            made
        };
        let thread = std::thread::Builder::new().name("3D renderer".into()).spawn(make).ok()?;
        Some(Self { thread, first: Some(first), newest })
    }

    /// Whether it is being made for a scene that waits for it.
    pub fn is_awaited(&self) -> bool {
        self.first.is_none()
    }
}
/// In a browser its pipelines are what is waited for. With them is the frame it is made for, and since when.
#[cfg(target_arch = "wasm32")]
pub(crate) struct Making3D(crate::render3d::Rehearsal, WorldFrame3D, Stopwatch);

#[cfg(target_arch = "wasm32")]
impl Making3D {
    pub fn is_awaited(&self) -> bool {
        true
    }
}

/// The renderer for a program that draws the frames of a [`GameEngine`](crate::GameEngine) itself. It is made like that of a window, beside the
/// frames, and a scene is missing from them until then.
#[derive(Default)]
pub struct Scenes3D {
    made: Option<Box<SceneRenderer3D>>,
    making: Option<Making3D>,
}

impl Scenes3D {
    /// `None` while it is made. Ask again with the next frame.
    pub fn get(&mut self, device: &GraphicsDevice, frame: &WorldFrame3D) -> Option<&mut SceneRenderer3D> {
        if self.made.is_none() {
            self.made = SceneRenderer3D::ready(device, frame, &mut self.making).map(Box::new);
        }
        self.made.as_deref_mut()
    }

    /// Whether a scene waits for it, or for a part of its pipelines. A picture taken before lacks what those draw.
    pub fn is_making(&self) -> bool {
        self.making.as_ref().is_some_and(Making3D::is_awaited) || self.made.as_ref().is_some_and(|made| made.render.is_making())
    }
}

/// Frames without a change after which every page has arrived.
const QUIET: u32 = 8;
/// And after which the antialiasing has the 40 frames it takes the mean of.
const SMOOTH: u32 = QUIET + 40;
/// Seconds after which it is over in any case. The exposure is then within a hundredth of where it goes: it gets
/// used to the dark at a rate of 1 a second.
const LONGEST: f32 = 5.0;
/// What a frame counts at most of the time that a scene is held for. When the graphics card is busy with something else one can take many
/// seconds, and the scene would be shown without its light.
pub(crate) const STANDS_STILL: f32 = 1.0;
/// Seconds that a program which ends waits at most until its light is written.
const LONGEST_JOBS: f32 = 5.0;

/// A window that closes, a scene view that goes away and a program that ends all come by here.
impl Drop for SceneRenderer3D {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.write_light();
        }
    }
}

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
            lines: vec![],
            shine: Shine::default(),
            wind: None,
            card: CardLog::on(device),
            unwritten: None,
            dawn: None,
            patience: None,
            outstanding: Outstanding::default(),
            soon: vec![],
            debug_drawings: 0,
            ahead: false,
            drawn: Stopwatch::start(),
        }
    }

    /// With everything the device was made with, and two workers of its own.
    pub fn on(device: &GraphicsDevice) -> Self {
        let caps = Caps3D::offered(device.device.features(), &device.device.limits());
        // There are no threads in a browser, where the pages come by themselves or are in memory.
        #[cfg(target_arch = "wasm32")]
        let jobs: Arc<dyn PageJobs> = Arc::new(crate::render3d::InlineJobs);
        #[cfg(not(target_arch = "wasm32"))]
        let jobs: Arc<dyn PageJobs> = Arc::new(WorkScheduler::new(2));
        Self::new(device, caps, jobs)
    }

    /// The renderer for `frame`, or `None` while it is made on a thread of its own for a scene that
    /// [waits for it](super::Extractor3D::wait_for_renderer). It makes its buffers and compiles its shaders with
    /// the first frame it draws, which can take seconds, so that frame is drawn on the thread as well.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn ready(device: &GraphicsDevice, frame: &WorldFrame3D, making: &mut Option<Making3D>) -> Option<Self> {
        if making.is_none() && frame.link.patient.load(Ordering::Acquire) {
            *making = Making3D::begin(device);
        }
        let Some(mut coming) = making.take() else { return Some(Self::on(device)) };
        if coming.first.is_some() {
            // Without a view nothing would be made.
            if frame.views.is_empty() {
                *making = Some(coming);
                return None;
            }
            frame.link.will_read(device);
            // If the thread has ended by a fault that is seen below.
            _ = coming.first.take().map(|first| first.send(frame.clone()));
        } else if !frame.views.is_empty() {
            *coming.newest.lock().unwrap_or_else(PoisonError::into_inner) = Some(frame.clone());
        }
        if !coming.thread.is_finished() {
            *making = Some(coming);
            return None;
        }
        Some(coming.thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
    }

    /// The same in a browser, which has no threads but compiles pipelines beside the page if they are ordered ahead. How
    /// that goes is in `rehearsal.js`.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn ready(device: &GraphicsDevice, frame: &WorldFrame3D, making: &mut Option<Making3D>) -> Option<Self> {
        if let Some(Making3D(rehearsal, first, started)) = making {
            if !rehearsal.is_over() {
                return None;
            }
            crate::core::log_info!("[Startup] Pipelines of the 3D renderer: {:.0} ms.", started.elapsed() * 1000.0);
            let mut made = Self::on(device);
            // By now the scene may have grass, whose pipelines haven't been ordered yet. They are when it is drawn.
            made.render.make(first, false);
            *making = None;
            return Some(made);
        }
        if !frame.link.patient.load(Ordering::Acquire) {
            return Some(Self::on(device));
        }
        // Without a view nothing would be made.
        if !frame.views.is_empty() {
            frame.link.will_read(device);
            let started = Stopwatch::start();
            let rehearsal = crate::render3d::Rehearsal::of(|| Self::on(device).render.make(frame, false));
            *making = Some(Making3D(rehearsal, frame.clone(), started));
        }
        None
    }

    /// Records every view of the frame. Submit `encoder` before the canvas that shows the
    /// [`layers`](Self::layers) is drawn.
    pub fn draw(&mut self, encoder: &mut horizon_gpu::CommandEncoder, frame: &WorldFrame3D) {
        #[cfg(not(target_arch = "wasm32"))]
        self.layers.clear_reprojection();
        if let Some(card) = &mut self.card {
            card.frame(&frame.link, &self.render);
        }
        if frame.views.is_empty() {
            return self.rest();
        }
        let switched = self.receiver.switch(frame);
        if switched {
            self.write_light();
            self.render.forget_scene();
            self.patience = None;
        }
        let still = |view: &View3D| !view.cut && view.camera == view.previous;
        let debug_draw_changed = std::mem::replace(&mut self.debug_drawings, frame.debug_draw.revision()) != frame.debug_draw.revision();
        let changed = !frame.meshes.is_empty()
            || !frame.textures.is_empty()
            || !frame.moved.is_empty() && !frame.only_marks
            // One that never got here may have brought anything.
            || frame.epoch > frame.link.drawn() + 1
            || !frame.views.iter().all(still)
            || self.shine.changes(frame)
            // Nothing looks another way, but there is something to read.
            || self.soon != frame.soon
            || debug_draw_changed
            // What sways is somewhere else at every moment.
            || self.wind.replace(frame.wind).is_some_and(|before| before != frame.wind && (before.blows() || frame.wind.blows()));
        let look = |view: &View3D| (view.extent, view.settings.clone(), view.debug, [view.freeze_culling, view.count_culling]);
        let same = !switched && self.looks.iter().cloned().eq(frame.views.iter().map(look));
        if !same {
            self.looks.clear();
            self.looks.extend(frame.views.iter().map(look));
        }
        let lines = frame.views.iter().map(|view| view.outline);
        let other_line = !frame.moved.is_empty() || !self.lines.iter().copied().eq(lines.clone());
        if other_line {
            self.lines.clear();
            self.lines.extend(lines);
        }
        let stats = self.render.stats();
        if changed || !same {
            self.outstanding = Outstanding::default();
        }
        let asked = frame.views.iter().map(|view| view.settings.threshold_px).fold(0.0, f32::max);
        // Pages on their way over the network aren't among the reads, and neither are those that will be asked for again.
        let coming = self.outstanding.is_coming(stats, asked, self.drawn.lap());
        let unfinished = coming || stats.light_probes_left > 0 || self.render.is_making() || self.render.is_easing();
        if changed || !same || unfinished || self.reads.load(Ordering::Acquire) > 0 {
            (self.quiet, self.since) = (0, Stopwatch::start());
        } else {
            self.quiet = self.quiet.saturating_add(1);
        }
        let needs = |view: &View3D| match (view.debug.is_lit(), view.settings.auto_exposure, view.settings.taa) {
            // Nothing says when the exposure has arrived, so it gets all the time there is.
            (true, true, _) => u32::MAX,
            (true, false, true) => SMOOTH,
            _ => QUIET,
        };
        self.settled = frame.views.iter().map(needs).max().unwrap_or(QUIET);
        // The layers still have this picture.
        let mut rests = frame.link.rests.load(Ordering::Acquire) && !self.is_unsettled();
        if rests && (other_line || frame.link.talk().is_waiting()) {
            self.render.receive_picks();
            self.pass_on_picks(&frame.link);
            rests = self.render.touch_up(encoder, frame, &mut self.layers);
        }
        if self.ahead && (rests || self.render.has_started()) {
            self.ahead = false;
            self.render.make_ahead();
        }
        let was_making = self.render.is_making();
        if !rests {
            self.layers.clear();
            self.render.prepare(frame);
            frame.link.is_ready(self.render.ready());
            frame.link.is_absent(self.render.absent());
            self.soon.clone_from(&frame.soon);
            self.render.keep_light(frame.light.clone());
            self.pass_on_picks(&frame.link);
            self.render.encode(encoder, frame, &mut self.layers);
            self.unwritten = self.render.has_unwritten_light().then(|| frame.clone());
        }
        self.receiver.drew(frame, || self.render.texture_layers());
        // Those that got ready while this picture was recorded are only in the next one.
        frame.link.pipelines.store(was_making || self.render.is_making(), Ordering::Release);
        let brings = !frame.meshes.is_empty() || !frame.textures.is_empty();
        // The first step of a game may put the camera somewhere else, and what is seen from there has yet to come.
        let jumped = frame.views.iter().any(|view| view.covered && view.is_sudden());
        if jumped {
            (self.patience, self.dawn) = (None, None);
        }
        let pages = [self.render.stats().pages_resident, self.render.stats().pages_missing];
        frame.link.pages.iter().zip(pages).for_each(|(link, pages)| link.store(pages, Ordering::Release));
        let [gives_up, gets_finer] = self.gives_up_pages(frame, brings);
        frame.link.without.store(gives_up, Ordering::Release);
        // Pages that throw each other out in a full heap are read for ever.
        let lacks_pages = !gives_up && (pages[1] > 0 || self.reads.load(Ordering::Acquire) > 0);
        // Grass that was painted is there some frames after its ground, and only then its pipelines are made.
        let ray_geometry = self.render.stats().rays.pending > 0;
        let lacks = brings || jumped || lacks_pages || gets_finer || ray_geometry || self.render.is_making();
        let waits_for_light = self.waits_for_light(frame, lacks);
        if lacks || waits_for_light {
            let reason = if brings { 1 } else if jumped { 2 } else if lacks_pages { 3 }
                else if gets_finer { 4 } else if ray_geometry { 8 } else if lacks { 5 } else { 6 };
            frame.link.pending.store(reason, Ordering::Release);
        }
        frame.link.drew(lacks || waits_for_light);
        frame.link.lacks_only_light(!lacks && waits_for_light);
        frame.link.lit.store(self.light_share().to_bits(), Ordering::Release);
        if let Some(stats) = &mut frame.link.talk().stats {
            stats.clone_from(self.render.stats());
        }
    }

    /// Whether a loading screen no longer waits for the geometry that is missing, and whether it waits for a finer level of what is there,
    /// see [`Patience`].
    fn gives_up_pages(&mut self, frame: &WorldFrame3D, brings: bool) -> [bool; 2] {
        if brings || !frame.views.iter().any(|view| view.covered) {
            self.patience = None;
            return [false; 2];
        }
        let (last, patience) = self.patience.get_or_insert_with(|| (Stopwatch::start(), Patience::default()));
        let (stats, elapsed) = (self.render.stats(), last.lap());
        let gives_up = patience.is_over(stats, elapsed);
        let asked = frame.views.iter().map(|view| view.settings.threshold_px).fold(0.0, f32::max);
        // In a memory that is too small the error goes up and down with what is missing.
        [gives_up, patience.gets_finer(stats, asked, elapsed) && !(gives_up && stats.pages_missing > 0)]
    }

    /// Whether the cover of a scene stays because its light isn't there yet, see [`Dawn`]. Light that was kept needs no wait.
    fn waits_for_light(&mut self, frame: &WorldFrame3D, lacks: bool) -> bool {
        let is_dark = self.render.is_dark();
        if !frame.views.iter().any(|view| view.covered) {
            self.dawn = None;
        } else if self.dawn.is_none() && is_dark && !lacks {
            self.dawn = Some((Stopwatch::start(), Dawn::default()));
        }
        let (is_near, is_done) = (self.render.has_first_light(), self.render.light_progress().0 >= 1.0);
        self.dawn.as_mut().is_some_and(|(last, dawn)| dawn.waits(is_dark, is_near, is_done, last.lap()))
    }

    /// How far a loading screen is with the light that it waits for, from 0 to 1.
    fn light_share(&self) -> f32 {
        let progress = self.render.light_progress().0;
        match &self.dawn {
            Some((_, dawn)) => dawn.share(progress),
            None if self.render.is_dark() => Dawn::default().share(progress),
            None => 1.0,
        }
    }

    /// Writes the light that the probes have found and that no file has yet, so that the next start goes on from there. Call it
    /// before a program ends. It waits for the graphics card and the disk, but not for long.
    pub fn write_light(&mut self) {
        let Some(frame) = self.unwritten.take() else { return };
        // An older file of the same light must not come after this one.
        self.wait_for_jobs();
        self.render.write_light(&frame);
        self.wait_for_jobs();
    }

    fn wait_for_jobs(&self) {
        let start = Stopwatch::start();
        while self.reads.load(Ordering::Acquire) > 0 && start.elapsed() < LONGEST_JOBS {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Hands new picks to the renderer and its answers back.
    fn pass_on_picks(&mut self, link: &Link) {
        for ask in &mut link.talk().picks {
            match ask.stage {
                Stage::Asked { view, pixel } => ask.stage = Stage::Drawing(self.render.pick(view, pixel)),
                Stage::Drawing(ticket) => match self.render.picked(ticket) {
                    PickAnswer::Pending => {}
                    answer => ask.stage = Stage::Answered(answer),
                },
                Stage::Answered(_) => {}
            }
        }
    }

    /// Whether the picture may still change although the scene doesn't: pages arrive a few frames after they
    /// were asked for, and what the shaders ask for is known a few frames after that. Then the antialiasing
    /// needs some frames to become smooth, and the exposure some seconds to get used to the light.
    pub fn wants_frame(&self) -> bool {
        let picking = || self.receiver.link.as_ref().is_some_and(|link| link.talk().is_waiting());
        self.is_unsettled() || picking()
    }

    fn is_unsettled(&self) -> bool {
        self.quiet < QUIET || self.quiet < self.settled && self.since.elapsed() < LONGEST
    }

    /// Tells it about a frame without a 3D scene, after which there is nothing to wait for.
    pub fn rest(&mut self) {
        (self.quiet, self.settled) = (QUIET, QUIET);
    }

    /// Whether pages are being read or light written.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn is_reading(&self) -> bool {
        self.reads.load(Ordering::Acquire) > 0
    }

    pub fn layers(&self) -> &GpuLayers {
        &self.layers
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn presentation_layers(&mut self) -> &mut GpuLayers {
        &mut self.layers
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
pub(crate) struct FakeRenderer {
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
            match &self.receiver.left {
                Some(left) => self.textures.retain(|handle, _| left.iter().any(|(kept, _)| kept == handle)),
                None => self.textures.clear(),
            }
            self.epoch = 0;
        }
        for (handle, mesh) in &frame.meshes {
            self.meshes.insert(handle.0, mesh.clone());
        }
        for part in frame.textures.iter().filter(|part| part.is_last()) {
            self.textures.insert(part.handle, part.texture.clone());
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
        let mut layers = [0; TEXTURE_ARRAYS];
        for handle in self.textures.keys() {
            let (array, layer) = (usize::from(handle >> 11 & 15), u32::from(handle & 0x7ff));
            layers[array] = layers[array].max(layer + 1);
        }
        self.receiver.drew(frame, || layers);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `[there, missing]`, and whether those can't come.
    fn pages([pages_resident, pages_missing]: [u32; 2], pages_stuck: bool) -> Stats3D {
        Stats3D { pages_resident, pages_missing, pages_stuck, ..Default::default() }
    }

    /// It stays until each probe has light and two seconds more, in which the walls lose their blotches, and its share never goes back.
    #[test]
    fn a_loading_screen_waits_for_even_light_but_not_for_ever() {
        const FRAME: f32 = 0.05;
        // `at` says after so many seconds whether it is dark, whether those nearby have light and whether all is done.
        let seconds = |dawn: &mut Dawn, at: &dyn Fn(f32) -> [bool; 3]| {
            let mut share = 0.0;
            let frames = (0..1_000).take_while(|frame| {
                let [is_dark, is_near, is_done] = at(*frame as f32 * FRAME);
                let waits = dawn.waits(is_dark, is_near, is_done, FRAME);
                let now = dawn.share(0.0);
                assert!(now >= share && (now < 1.0) == waits, "{share} and then {now}");
                share = now;
                waits
            });
            frames.count() as f32 * FRAME
        };
        let near = |seconds: f32, other: f32| (seconds - other).abs() < 0.2;
        let mut room = Dawn::default();
        let after = seconds(&mut room, &|at| [at < 3.0, at > 1.0, false]);
        assert!(near(after, 5.0), "{after}");
        // Then it is over, unless there are other probes.
        assert!(!room.waits(false, true, false, FRAME) && room.waits(true, false, false, FRAME));
        let after = seconds(&mut Dawn::default(), &|at| [at < 3.0, at > 1.0, at > 3.5]);
        assert!(near(after, 3.5), "light that is done needs no more: {after}");
        let after = seconds(&mut Dawn::default(), &|at| [true, at > 1.0, false]);
        assert!(near(after, 5.0), "a large scene has probes without light for minutes: {after}");
        let after = seconds(&mut Dawn::default(), &|_| [true, false, false]);
        assert!(near(after, 15.0), "a busy computer: {after}");
        // One frame that takes four seconds doesn't decide.
        let mut busy = Dawn::default();
        assert!(busy.waits(false, true, false, FRAME) && busy.waits(false, true, false, 4.0) && busy.share(0.0) < 1.0);
    }

    /// Whoever stands still gets all of the geometry too, and then the view rests.
    #[test]
    fn a_view_at_rest_goes_on_for_geometry_that_is_missing_but_not_for_ever() {
        let frame = 0.05;
        let seconds = |at: &dyn Fn(f32) -> Stats3D| {
            let mut outstanding = Outstanding::default();
            let frames = (0..10_000).take_while(|i| outstanding.is_coming(&at(*i as f32 * frame), 1.0, frame));
            frames.count() as f32 * frame
        };
        let stats = |there: u32, missing: u32, error_px: f32| Stats3D { error_px, ..pages([there, missing], false) };
        assert_eq!(seconds(&|_| stats(100, 0, 1.0)), 0.0, "all of it is there");
        // A page that could not be read is asked for again after some seconds.
        let after = seconds(&|at| if at < 7.0 { stats(99, 1, 1.0) } else { stats(100, 0, 1.0) });
        assert!((6.9..7.2).contains(&after), "{after}");
        let after = seconds(&|_| stats(99, 1, 1.0));
        assert!((9.8..10.3).contains(&after), "it never comes: {after}");
        // The renderer waits two seconds before it draws finer, and then goes there in small steps.
        let after = seconds(&|at| stats(100, 0, 4.0 - (at - 2.0).clamp(0.0, 3.0)));
        assert!((4.4..4.7).contains(&after), "{after}");
        let after = seconds(&|_| stats(100, 0, 4.0));
        assert!((3.8..4.3).contains(&after), "its budget of triangles keeps it coarse: {after}");
        let after = seconds(&|at| stats(100, 5, 4.0 + at.sin()));
        assert!((59.0..61.0).contains(&after), "a memory that is too small: {after}");
    }

    #[test]
    fn a_loading_screen_gives_up_only_what_cannot_come() {
        let frame = 0.04;
        let frames = |patience: &mut Patience, stats: Stats3D| {
            (1..1_000).find(|_| patience.is_over(&stats, frame)).map(|frames| frames as f32 * frame)
        };
        // A disk that takes a minute for a page is waited for, as is one that brings a page now and then.
        assert_eq!(frames(&mut Patience::default(), pages([10, 90], false)), None);
        let mut slow = Patience::default();
        assert!((10..100).all(|there| (0..20).all(|_| !slow.is_over(&pages([there, 100 - there], true), frame))));
        // A full heap isn't, and neither are pages that can't be read.
        let mut full = Patience::default();
        let after = frames(&mut full, pages([100, 381], true)).unwrap();
        assert!((1.0..1.2).contains(&after), "it takes {after} seconds");
        // Then it stays so while they throw each other out, until there is more than ever.
        assert!(full.is_over(&pages([99, 0], false), frame) && full.is_over(&pages([100, 20], false), frame));
        assert!(!full.is_over(&pages([101, 20], false), frame));
        // In the forest there is room for a moment in every few frames.
        let mut swaps = Patience::default();
        let some = |i: u32| pages([4_096 - i % 3, 381 * u32::from(i % 5 != 0)], i % 4 != 0);
        let after = (0..).find(|i| swaps.is_over(&some(*i), frame)).unwrap() as f32 * frame;
        assert!((1.0..3.0).contains(&after), "it takes {after} seconds");
        // One frame that takes ten seconds doesn't decide.
        let mut busy = Patience::default();
        assert!((0..5).all(|_| !busy.is_over(&pages([100, 5], true), 10.0)));
        // A scene that has everything has nothing to give up.
        assert_eq!(frames(&mut Patience::default(), pages([100, 0], false)), None);
    }

    #[test]
    fn a_loading_screen_waits_until_the_scene_gets_no_finer() {
        let error = |error_px: f32| Stats3D { error_px, ..Default::default() };
        // How long it waits for a scene whose error goes this way.
        let seconds = |frame: f32, way: &dyn Fn(i32) -> f32| {
            let mut patience = Patience::default();
            (0..2_000).filter(|i| patience.gets_finer(&error(way(*i)), 1.0, frame)).count() as f32 * frame
        };
        // One that always is as fine as it should be, or as its budget lets it be, doesn't wait at all.
        assert_eq!([seconds(0.016, &|_| 1.0), seconds(0.016, &|_| 3.7)], [0.0; 2]);
        // The memory was short, and now the error falls from eight pixels to one.
        let falls = seconds(0.016, &|i| (8.0 * 0.98f32.powi(i)).max(1.0));
        assert!((1.2..1.5).contains(&falls), "{falls}");
        // First it rises, stays there for as long as the renderer waits, and then it falls.
        let rises = seconds(0.004, &|i| if i < 60 { 1.05f32.powi(i.min(30)) } else { (4.32 * 0.98f32.powi(i - 66)).clamp(1.0, 4.32) });
        assert!((0.4..0.5).contains(&rises), "{rises}");
        // One that has risen and stays there is waited for as long as it could still fall.
        let stays = seconds(0.016, &|i| 1.05f32.powi(i.min(30)));
        assert!((0.9..1.2).contains(&stays), "{stays}");
        // With few frames a second it is as many frames, and an error that falls for half a minute isn't waited for.
        let busy = seconds(0.2, &|i| (8.0 * 0.95f32.powi(i)).max(1.0));
        assert!((6.0..7.0).contains(&busy), "{busy}");
        let slow = seconds(0.016, &|i| 8.0 * 0.999f32.powi(i));
        assert!((2.9..3.1).contains(&slow), "{slow}");
    }

    #[test]
    fn a_viewport_at_rest_sees_that_the_weather_changes() {
        let mut shine = Shine::default();
        let mut world = RenderWorld3D { weather: Some(Weather3D::default()), ..RenderWorld3D::default() };
        shine.changes(&world);
        assert!(!shine.changes(&world));
        // Time goes on without anything that is seen.
        world.weather.as_mut().unwrap().seconds = 3.0;
        assert!(!shine.changes(&world));
        world.weather.as_mut().unwrap().wetness = 0.4;
        assert!(shine.changes(&world) && !shine.changes(&world));
        world.shares.sky[0] = 0.3;
        assert!(shine.changes(&world) && !shine.changes(&world));
        world.weather = None;
        assert!(shine.changes(&world) && !shine.changes(&world));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "requires a graphics adapter"]
    fn a_viewport_at_rest_draws_again_when_its_debug_geometry_changes() {
        use std::time::{Duration, Instant};

        use crate::core::Color;
        use crate::render3d::{Camera, DebugDraw3D, DebugGeometry3D, DebugOcclusion3D, DebugVertex3D, GiMode};
        use crate::scene::World;
        use crate::scene3d::{Extractor3D, ViewRequest3D};
        use glam::Vec3;

        let (device, _) = pollster::block_on(GraphicsDevice::request_3d(&GraphicsDevice::instance_3d(), None)).expect("a GPU");
        let mut renderer = SceneRenderer3D::on(&device);
        let mut extractor = Extractor3D::default();
        extractor.rest_when_still(true);
        let mut world = World::new();
        let view = ViewRequest3D {
            extent: [64, 64],
            camera: Some(Camera::default()),
            settings: Settings3D { gi: GiMode::Off, taa: false, auto_exposure: false, ..Settings3D::default() },
            ..ViewRequest3D::default()
        };
        let mut draw = |renderer: &mut SceneRenderer3D, world: &World| {
            let frame = extractor.extract(world, 1.0, std::slice::from_ref(&view));
            assert!(frame.rests());
            let mut encoder = device.encoder("still debug view");
            renderer.draw(&mut encoder, &frame);
            device.submit(encoder);
            device.device.poll(horizon_gpu::PollType::Wait { submission_index: None, timeout: Some(Duration::from_secs(10)) }).unwrap();
            renderer.wants_frame()
        };
        let settle = |draw: &mut dyn FnMut(&mut SceneRenderer3D, &World) -> bool, renderer: &mut SceneRenderer3D, world: &World| {
            let deadline = Instant::now() + Duration::from_secs(30);
            while draw(renderer, world) {
                assert!(Instant::now() < deadline, "the camera never settled");
            }
            assert!(!draw(renderer, world), "the same picture should stay settled");
        };
        settle(&mut draw, &mut renderer, &world);

        let line = || {
            let mut geometry = DebugGeometry3D::default();
            geometry.line([Vec3::new(-0.5, 0.0, -2.0), Vec3::new(0.5, 0.0, -2.0)]
                .map(|position| DebugVertex3D { position, color: Color::WHITE }));
            geometry
        };
        let mut drawing = DebugDraw3D::default();
        let handle = drawing.keep(line(), DebugOcclusion3D::Hidden);
        world.resources.insert(drawing);
        assert!(draw(&mut renderer, &world), "adding a drawing must wake the settled camera");
        assert_ne!(renderer.debug_drawings, 0);
        settle(&mut draw, &mut renderer, &world);

        assert!(world.resources.get_mut::<DebugDraw3D>().unwrap().remove(handle));
        assert!(draw(&mut renderer, &world), "removing the drawing must wake the settled camera");
        assert_eq!(renderer.debug_drawings, 0);
        settle(&mut draw, &mut renderer, &world);

        world.resources.get_mut::<DebugDraw3D>().unwrap().keep(line(), DebugOcclusion3D::Hidden);
        settle(&mut draw, &mut renderer, &world);
        assert_ne!(renderer.debug_drawings, 0);
        world.resources.remove::<DebugDraw3D>().expect("the draw resource");
        assert!(draw(&mut renderer, &world), "removing the resource must wake the settled camera");
        assert_eq!(renderer.debug_drawings, 0, "the reused frame must forget the old geometry");
        settle(&mut draw, &mut renderer, &world);
    }

    #[test]
    fn a_picture_is_whole_once_nothing_was_lacking_for_some_frames() {
        let link = Link::default();
        let draw = |lacks: &[bool]| {
            lacks.iter().for_each(|lacks| link.drew(*lacks));
            link.is_whole()
        };
        assert!(!draw(&[false; 7]) && draw(&[false]) && !draw(&[true]) && !draw(&[false; 7]) && draw(&[false; 9]));
    }

    #[test]
    fn a_pick_is_answered_once() {
        let mut talk = Talk::default();
        let ticket = talk.ask(0, [3, 4]);
        assert_eq!(talk.answer(ticket), PickAnswer::Pending);
        assert!(talk.is_waiting());
        talk.picks[0].stage = Stage::Drawing(PickTicket(1));
        talk.give_up();
        assert!(!talk.is_waiting());
        assert_eq!(talk.answer(ticket), PickAnswer::Nothing);
        assert!(talk.picks.is_empty());
    }

    #[test]
    fn a_renderer_that_goes_leaves_new_picks_for_the_next_one() {
        let mut talk = Talk::default();
        talk.ask(0, [0, 0]);
        talk.give_up();
        assert!(talk.is_waiting());
        let last = (0..40).map(|_| talk.ask(0, [0, 0])).last().unwrap();
        assert_eq!(talk.picks.len(), MOST_PICKS);
        assert_eq!(talk.answer(last), PickAnswer::Pending);
    }
}
