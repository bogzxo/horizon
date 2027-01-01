//! Frames and films of a game without a window: no display, no desktop, nothing that somebody else's window could cover.
//!
//! In a window a frame has to be there when the display wants it, so it is drawn with what is loaded by then. Here every frame waits
//! for what it lacks, and the clock of the game stands still meanwhile. So a film has any size and any frame rate, and it is the same
//! on a slow computer.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{GameEngine, Presenter, RunError, early, event_clock};
use crate::Scene;
use crate::capture::{Capture, CaptureError, Sink};
use crate::core::{log_debug, log_info, log_warning};

/// What [`GameEngine::render`] makes.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderJob {
    /// The frames are `frame_00000.png` and so on in it, and their sound is `sound.wav`.
    pub folder: PathBuf,
    /// Pixels.
    pub size: [u32; 2],
    /// Pixels for a point of the interface. Without it the interface takes as much of the frame at every size as it does at 1080p.
    pub scale: Option<f32>,
    /// Frames for a second of the game.
    pub fps: f64,
    pub frames: u32,
    /// Seconds that the game runs before the first frame.
    pub after: f64,
}

/// How [`GameEngine::render`] went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rendered {
    /// How many frames there are. Fewer than were asked for if the game ended itself.
    pub frames: u32,
    /// Those of them in which some geometry was still coarser than it should be, or a model or texture wasn't there.
    pub unfinished: u32,
}

/// More frames than this in a second, or fewer, and a tick of the physics no longer fits.
const RATES: std::ops::RangeInclusive<f64> = 5.0..=1000.0;
/// Frames in which antialiasing gets smooth after a cut.
const SMOOTH: u32 = 24;
/// How long nothing may get any further while a scene loads. Cooking a large model for the first time takes minutes in which a
/// worker is busy all the time.
const PATIENCE: Duration = Duration::from_secs(60);
const PATIENCE_AT_WORK: Duration = Duration::from_secs(900);
/// The same for the light of the probes, and for the geometry of a frame in the middle of a film.
const PATIENCE_FOR_LIGHT: Duration = Duration::from_secs(20);
const PATIENCE_BETWEEN: Duration = Duration::from_secs(5);
/// How long a single frame waits for something that doesn't come. Somebody waits for it, and hears what is missing.
const PATIENCE_FOR_ONE: Duration = Duration::from_secs(10);
/// The same before the renderer has drawn anything of its scene. When a program runs for the first time its shaders are compiled then, and
/// without them there is nothing to show. It counts from the last one that was done.
#[cfg(feature = "nanite")]
const PATIENCE_FOR_SHADERS: Duration = Duration::from_secs(120);
/// How long it waits altogether for models that are being cooked: in a hurry, and otherwise.
#[cfg(feature = "nanite")]
const MODELS_FOR_ONE: [Duration; 2] = [Duration::from_secs(20), Duration::from_secs(480)];
/// How long it draws the light of the probes once everything else is there: in a hurry, and otherwise.
#[cfg(feature = "nanite")]
const LIGHT_FOR_ONE: [Duration; 2] = [Duration::from_millis(400), Duration::from_secs(30)];
#[cfg(feature = "nanite")]
const SHADOWS_FOR_ONE: Duration = Duration::from_secs(3);
/// Whoever waits for a frame hears this often what it still lacks.
const SAYS_AGAIN: Duration = Duration::from_secs(10);
/// Faces of light probes in a frame that nobody sees. There are more from frame to frame as long as one takes less than the first of
/// these times, and fewer when it takes longer than the second, so that other programs get their turn on the graphics card.
const FACES: std::ops::RangeInclusive<u32> = 24..=384;
const FACES_IN: [Duration; 2] = [Duration::from_millis(16), Duration::from_millis(33)];
/// Threads that write frames. A PNG of 4K takes one of them half a second.
const WRITERS: usize = 4;

impl Presenter {
    /// One that draws into a texture and never shows it.
    pub(super) fn without_window(size: [u32; 2]) -> Result<Self, RunError> {
        let (instance, gpu) = match early::take() {
            Some(found) => found,
            // Says what is wrong if there is none.
            None => {
                let instance = Self::device_instance();
                let gpu = pollster::block_on(Self::device(&instance, None))?;
                (instance, gpu)
            }
        };
        let most = gpu.device.limits().max_texture_dimension_2d;
        if size.contains(&0) || size.iter().any(|side| *side > most) {
            return Err(RunError::Render(format!("invalid frame size {}x{}. Each side must be 1 to {most} pixels", size[0], size[1])));
        }
        let mut presenter = Self::on_device(instance, None, gpu, false, Self::diagnostics_enabled(), None)?;
        presenter.resize(size);
        Ok(presenter)
    }

    /// Waits until the GPU has drawn everything. What it says about a frame is then there for the next one.
    pub(super) fn wait(&self) {
        crate::graphics::poll(&self.gpu.device, horizon_gpu::PollType::wait_indefinitely());
    }
}

impl GameEngine {
    /// Runs a game without a window and writes its frames into files. Nobody plays it: what moves in it moves by itself. The clock of
    /// the game goes on by one frame for each file, however long that took to draw. A scene that begins and a camera that cuts to
    /// another place are drawn until nothing is missing in them, and only then in a file.
    pub fn render<S: Scene>(mut self, scene: S, job: &RenderJob) -> Result<Rendered, RunError> {
        if !RATES.contains(&job.fps) {
            return Err(RunError::Render(format!("invalid frame rate {}. Use {} to {} fps", job.fps, RATES.start(), RATES.end())));
        }
        std::fs::create_dir_all(&job.folder)
            .map_err(|why| RunError::Render(format!("can't write frames to {}: {why}", job.folder.display())))?;
        super::prepare_graphics();
        event_clock();
        let step = 1.0 / job.fps;
        self.begin_film(step, job.folder.join("sound.wav"));

        let mut presenter = Presenter::without_window(job.size)?;
        self.resize(job.size, job.scale.unwrap_or(job.size[1] as f32 / 1080.0));
        self.resources.insert(presenter.gpu.clone());
        #[cfg(feature = "nanite")]
        self.resources.insert(crate::render3d::Stats3D::default());
        presenter.publish_status(&mut self);
        crate::sound::activate_host(&mut self);
        self.start(scene);

        let writers = Writers::new(&job.folder);
        let result = Film { engine: &mut self, presenter: &mut presenter, step: step as f32, hurries: false, is_alone: false, is_quick: false, missing: None }.take(job, &writers);
        // Also what a film that broke off has so far.
        presenter.finish_captures();
        presenter.write_light();
        presenter.gpu.keep_pipelines();
        self.finish_scenes();
        crate::sound::shutdown_host(&mut self);
        drop((self, presenter));
        let written = writers.finish()?;
        let done = result?;
        if written < done.frames {
            return Err(RunError::Render(format!("only {written} of {} frames written to {}", done.frames, job.folder.display())));
        }
        Ok(done)
    }
}

pub(super) struct Film<'a> {
    pub engine: &'a mut GameEngine,
    pub presenter: &'a mut Presenter,
    /// Seconds from one frame to the next.
    pub step: f32,
    /// Something never came, so nobody waits long for it a second time.
    pub hurries: bool,
    /// Somebody waits for this one frame. It has a limit then for what comes last, and says what it goes without.
    pub is_alone: bool,
    /// It waits only shortly for the light of the probes.
    pub is_quick: bool,
    /// What the frame lacks that was waited for last.
    pub missing: Option<Lack>,
}

/// What a scene is waited for.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Until {
    /// Everything that belongs in the frame, the light of the probes too.
    Whole,
    /// Models, textures and geometry. The light comes softly by itself.
    Sharp,
}

impl Film<'_> {
    fn take(&mut self, job: &RenderJob, writers: &Writers) -> Result<Rendered, RunError> {
        let before = (job.after * job.fps).round() as u32;
        let (mut done, mut said) = (Rendered::default(), Instant::now());
        let mut retried = 0;
        #[cfg(feature = "nanite")]
        {
            self.engine.redraw = crate::render3d::Redraw::May;
        }
        for number in 0..before + job.frames {
            self.engine.capture.is_before = number < before;
            self.engine.tick(self.step);
            let mut output = (number >= before).then(PendingFrame::default);
            let mut capture = || output.as_mut().map_or_else(Vec::new, PendingFrame::draw);
            let mut timed_out = false;
            if self.is_new() {
                self.settle(Until::Whole)?;
                timed_out = self.hurries;
                self.smooth(&mut capture())?;
            } else {
                self.present(&mut capture())?;
            }
            // Redraw the same simulation tick until the geometry is ready.
            // Only the last readback may reach the PNG writers.
            self.settle_with(Until::Sharp, capture)?;
            if let Some(output) = output {
                self.presenter.finish_captures();
                let frame = number - before;
                if output.draws > 1 {
                    retried += 1;
                    log_info!("[Render] Frame {frame} required {} draws.", output.draws);
                }
                if timed_out || self.hurries {
                    log_warning!("[Render] Frame {frame} incomplete after timeout.");
                    done.unfinished += 1;
                }
                output.write(writers, frame)?;
                done.frames += 1;
            }
            self.engine.process_close_request();
            if self.engine.exiting() {
                break;
            }
            if said.elapsed() > Duration::from_secs(5) {
                said = Instant::now();
                log_info!("[Render] {} of {} frames", done.frames, job.frames);
            }
        }
        log_info!("[Render] Retried {retried} of {} frames.", done.frames);
        if done.unfinished > 0 {
            log_warning!("Content was missing or not at full detail in {} of {} frames.", done.unfinished, done.frames);
        }
        Ok(done)
    }

    pub fn present(&mut self, file: &mut Vec<Sink>) -> Result<(), RunError> {
        // Whatever the game asked for itself, as with `capture_screenshot`.
        file.append(&mut self.engine.scenes.commands.captures);
        self.presenter.present_engine(self.engine, file)?;
        self.presenter.gpu.picture_shown();
        self.presenter.wait();
        self.presenter.readbacks.poll(&self.presenter.gpu);
        self.presenter.device_lost().map_or(Ok(()), |why| Err(RunError::DeviceLost(why)))
    }

    /// Whether the frame that comes next has nothing to do with the last one, or its scene is still held.
    pub fn is_new(&self) -> bool {
        #[cfg(feature = "nanite")]
        let cuts = self.engine.frame().world3d.as_ref().is_some_and(|world| world.views.iter().any(|view| view.cut));
        #[cfg(not(feature = "nanite"))]
        let cuts = false;
        cuts || self.engine.waited
    }

    /// What a scene in 3D still lacks, smaller the further it is.
    pub fn lacks(&mut self, until: Until) -> Option<Lack> {
        #[cfg(not(feature = "nanite"))]
        {
            _ = until;
            None
        }
        #[cfg(feature = "nanite")]
        {
            let waited = self.engine.waited;
            let (preparing, preparing_works) = self.engine.preparing_3d();
            let stats = self.engine.resources.get::<crate::render3d::Stats3D>().cloned().unwrap_or_default();
            let scene = self.engine.seen_3d()?;
            let (meshes, textures) = scene.left_to_load();
            // Textures that only get sharper count too, or a film would show what loads slowly without its detail.
            let loading = (meshes + textures.max(scene.left_to_sharpen()) + scene.grooms_to_load()) as u32;
            let (pages, share) = (stats.pages_missing, stats.light_probe_share);
            // A figure that comes in the middle of a film has its strands of hair in its first frame.
            let shaders = scene.lacks_pipelines();
            let held = waited || shaders || preparing > 0;
            let mut lack = Lack {
                held,
                shaders,
                loading,
                preparing,
                pages,
                light: 0,
                steps: 0,
                share,
                shadows: false,
                works: scene.is_at_work() || preparing_works,
            };
            if until == Until::Whole {
                (lack.light, lack.steps, lack.shadows) = (stats.light_probes_left, stats.light_probe_steps, stats.shadows_waiting);
                lack.held |= !scene.is_whole() || scene.is_sharpening();
            }
            (lack.held || lack.loading > 0 || lack.preparing > 0 || lack.pages > 0 || lack.light > 0 || lack.shadows).then_some(lack)
        }
    }

    /// A line in the log every [`SAYS_AGAIN`] while a frame waits, or nobody could tell a slow disk from a program that hangs.
    fn says_what_lacks(&mut self, lack: &Lack, began: Instant, said: &mut Instant) {
        if said.elapsed() < SAYS_AGAIN {
            return;
        }
        *said = Instant::now();
        let mut parts = vec![lack.says()];
        #[cfg(feature = "nanite")]
        if let Some(scene) = self.engine.seen_3d() {
            let ((meshes, textures), [pages, _]) = (scene.left_to_load(), scene.pages());
            parts.push(format!("{meshes} meshes and {textures} textures not loaded, {pages} geometry pages loaded"));
            if !scene.is_whole() {
                parts.push(format!("the renderer waits for {}", scene.waiting_for()));
            }
        }
        if lack.works {
            parts.push("a worker is busy with a model".into());
        }
        log_info!("[Render] Waiting for {:.0} s. Missing: {}.", began.elapsed().as_secs_f32(), parts.join("; "));
    }

    /// Draws the same moment again until it lacks nothing.
    pub fn settle(&mut self, until: Until) -> Result<(), RunError> {
        #[cfg(feature = "nanite")]
        if self.is_alone && until == Until::Whole {
            return self.settle_one();
        }
        self.settle_with(until, Vec::new)
    }

    /// The same for a single frame that somebody waits for. First comes everything but the light of the probes, whose faces have shadows
    /// drawn as well, so that those of the frame never seem to be done beside them. Then that light has its time, as much as there is.
    #[cfg(feature = "nanite")]
    fn settle_one(&mut self) -> Result<(), RunError> {
        use crate::graphics::pipeline_store::compiled;
        use crate::scene3d::Faces;
        self.missing = None;
        let hurry = usize::from(!self.is_quick);
        self.engine.still_faces = Faces::Just(0);
        // What it lacks is only known once it was drawn.
        self.present(&mut vec![])?;
        let (began, mut shaders, mut draws) = (Instant::now(), compiled(), 1);
        let (mut least, mut only_shadows): (Option<(Lack, Instant)>, Option<Instant>) = (None, None);
        let mut said = began;
        while let Some(lack) = self.lacks(Until::Whole) {
            self.says_what_lacks(&lack, began, &mut said);
            let (best, since) = least.get_or_insert((lack, Instant::now()));
            if lack.order() < best.order() || compiled() != shaders {
                (*best, *since, shaders) = (lack, Instant::now(), compiled());
            }
            let is_drawn = self.engine.seen_3d().is_some_and(|scene| scene.was_drawn());
            let is_only_shadows = !lack.held && lack.loading == 0 && lack.preparing == 0 && lack.pages == 0;
            only_shadows = only_shadows.or(Some(Instant::now())).filter(|_| is_only_shadows);
            let patience = match lack {
                _ if !is_drawn => PATIENCE_FOR_SHADERS,
                Lack { works: true, loading: 1.., .. } | Lack { works: true, preparing: 1.., .. } => MODELS_FOR_ONE[hurry],
                _ => PATIENCE_FOR_ONE,
            };
            let is_late = is_drawn && (lack.loading > 0 || lack.preparing > 0) && began.elapsed() > MODELS_FOR_ONE[hurry];
            if since.elapsed() > patience || is_late || only_shadows.is_some_and(|since| since.elapsed() > SHADOWS_FOR_ONE) {
                if !is_drawn {
                    self.engine.still_faces = Faces::Usual;
                    let (waited, shaders) = (began.elapsed().as_secs(), compiled());
                    return Err(RunError::Render(format!("the renderer hasn't drawn the scene after {waited} s, {shaders} shader pipelines are compiled")));
                }
                self.missing = Some(lack);
                break;
            }
            if !is_drawn || lack.loading > 0 || lack.preparing > 0 {
                // Whoever loads or compiles needs the processor more than a frame that nobody sees.
                std::thread::sleep(Duration::from_millis(5));
            }
            self.engine.tick_still();
            self.present(&mut vec![])?;
            draws += 1;
        }
        if self.engine.waited {
            self.engine.show_as_it_is();
        }
        let whole = began.elapsed();
        let mut faces = *FACES.start();
        while self.light().is_some_and(|share| share < 1.0) && began.elapsed() - whole < LIGHT_FOR_ONE[hurry] {
            let drawn = Instant::now();
            self.engine.still_faces = Faces::Just(faces);
            self.engine.tick_still();
            self.present(&mut vec![])?;
            faces = Self::next_faces(faces, drawn.elapsed());
            draws += 1;
        }
        self.engine.still_faces = Faces::Just(0);
        if let Some(share) = self.light().filter(|share| *share < 1.0) {
            let lack = self.missing.get_or_insert(Lack { held: false, shaders: false, loading: 0, preparing: 0, pages: 0, light: 0, steps: 0, share, shadows: false, works: false });
            (lack.light, lack.share) = (1, share);
        }
        log_debug!(
            "[Render] A frame is there after {:.2} s and {draws} draws, {:.2} s of them for the light of the probes. Missing: {:?}",
            began.elapsed().as_secs_f32(),
            (began.elapsed() - whole).as_secs_f32(),
            self.missing
        );
        Ok(())
    }

    /// How far the light of the probes is, from 0 to 1, in a scene that has some.
    #[cfg(feature = "nanite")]
    fn light(&self) -> Option<f32> {
        let stats = self.engine.resources.get::<crate::render3d::Stats3D>()?;
        (stats.light_probes > 0).then_some(stats.light_probe_share)
    }

    /// How many faces the next frame draws after one that took so long.
    fn next_faces(faces: u32, took: Duration) -> u32 {
        let next = match took {
            took if took < FACES_IN[0] => faces * 2,
            took if took > FACES_IN[1] => faces / 2,
            _ => faces,
        };
        next.clamp(*FACES.start(), *FACES.end())
    }

    fn settle_with(&mut self, until: Until, mut capture: impl FnMut() -> Vec<Sink>) -> Result<(), RunError> {
        let mut way = Way::default();
        let (began, mut draws, mut faces) = (Instant::now(), 0, *FACES.start());
        let (mut said, mut since) = (began, began);
        if until == Until::Whole {
            // What it lacks is only known once it was drawn.
            self.present(&mut vec![])?;
        }
        while let Some(lack) = self.lacks(until) {
            self.says_what_lacks(&lack, began, &mut said);
            if way.goes_on(&lack, crate::graphics::pipeline_store::compiled()) {
                since = Instant::now();
            }
            let is_only_light = !lack.held && lack.loading == 0 && lack.preparing == 0 && lack.pages == 0;
            let patience = Self::patience(until, lack, self.hurries, is_only_light);
            if since.elapsed() > patience {
                if !self.hurries {
                    log_warning!(
                        "Rendering continues without {}. Nothing was loaded for {:.0} s.",
                        lack.says(),
                        patience.as_secs_f32()
                    );
                }
                self.hurries = true;
                self.light_with(0);
                if self.engine.waited {
                    self.engine.show_as_it_is();
                }
                return Ok(());
            }
            if lack.loading > 0 || lack.preparing > 0 {
                // Whoever loads needs the processor more than a frame that nobody sees.
                std::thread::sleep(Duration::from_millis(5));
            }
            let drawn = Instant::now();
            // Between two frames of a film the draws of the same moment take each other's place, or edges would be smoothed further in
            // this frame than in the ones around it, which is seen as a jump.
            #[cfg(feature = "nanite")]
            let usual = self.engine.redraw;
            #[cfg(feature = "nanite")]
            if until == Until::Sharp && usual == crate::render3d::Redraw::May {
                self.engine.redraw = crate::render3d::Redraw::Again;
            }
            self.engine.tick_still();
            #[cfg(feature = "nanite")]
            {
                self.engine.redraw = usual;
            }
            self.present(&mut capture())?;
            draws += 1;
            if until == Until::Whole {
                faces = Self::next_faces(faces, drawn.elapsed());
                self.light_with(faces);
            }
        }
        self.light_with(0);
        self.hurries = false;
        log_debug!("[Render] Nothing is missing after {:.2} s and {draws} draws.", began.elapsed().as_secs_f32());
        Ok(())
    }

    /// How long a film frame waits for what is missing before continuing.
    fn patience(until: Until, lack: Lack, hurries: bool, is_only_light: bool) -> Duration {
        match (until, lack) {
            _ if hurries => PATIENCE_BETWEEN / 20,
            (_, Lack { works: true, loading: 1.., .. } | Lack { works: true, preparing: 1.., .. }) => PATIENCE_AT_WORK,
            (Until::Sharp, _) => PATIENCE_BETWEEN,
            _ if is_only_light && !lack.shadows => PATIENCE_FOR_LIGHT,
            _ => PATIENCE,
        }
    }

    /// How many faces of light probes the next frames draw at least, 0 for as many as usual.
    fn light_with(&mut self, faces: u32) {
        #[cfg(feature = "nanite")]
        {
            self.engine.still_faces = if faces > 0 { crate::scene3d::Faces::AtLeast(faces) } else { crate::scene3d::Faces::Usual };
        }
        #[cfg(not(feature = "nanite"))]
        let _ = faces;
    }

    /// Begins anew with a scene that is whole now: the exposure goes by its final light, and antialiasing gets some frames of the
    /// same moment. The last of them goes into the file.
    pub fn smooth(&mut self, file: &mut Vec<Sink>) -> Result<(), RunError> {
        #[cfg(feature = "nanite")]
        self.engine.scenes.commands.cut_3d();
        for left in (0..SMOOTH).rev() {
            self.engine.tick_still();
            if left == 0 {
                self.present(file)?;
            } else {
                self.present(&mut vec![])?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Lack {
    /// The scene has never been whole, or something of it is still being made.
    held: bool,
    /// Something isn't drawn because its shaders are still being compiled.
    shaders: bool,
    /// Meshes and textures.
    loading: u32,
    /// Surface growth or plant preparation still waiting or computing.
    preparing: u32,
    /// Pages of geometry.
    pages: u32,
    /// Light probes without their final light, how often they are still drawn at most, and how far all of their light is, from 0 to 1.
    light: u32,
    steps: u32,
    share: f32,
    /// Shadows are still being drawn.
    shadows: bool,
    /// A worker is busy with a model or surface growth.
    works: bool,
}

/// The least that a film has lacked so far, the fewest steps its light still had, and how many pipelines were compiled.
#[derive(Default)]
struct Way {
    least: Option<Lack>,
    steps: Option<u32>,
    shaders: u32,
}

impl Way {
    /// Whether it got any further. The light counts by itself: before the renderer has drawn anything no probe is known, so less
    /// than that is never missing again, and no probe is finished before the last round of all of them. So do the pipelines, which can
    /// take minutes when a new version starts for the first time.
    fn goes_on(&mut self, lack: &Lack, shaders: u32) -> bool {
        let is_less = self.least.is_none_or(|least| lack.order() < least.order());
        let is_lighter = lack.steps > 0 && self.steps.is_none_or(|steps| lack.steps < steps);
        if is_less {
            self.least = Some(*lack);
        }
        if is_lighter {
            self.steps = Some(lack.steps);
        }
        let is_compiled = std::mem::replace(&mut self.shaders, shaders) != shaders;
        is_less || is_lighter || is_compiled
    }
}

impl Lack {
    /// Pages come and go while the probes are drawn, so they count only when nothing else gets any further.
    fn order(&self) -> (u32, u32, u32, u32, bool, bool) {
        (self.loading, self.preparing, self.light, self.pages, self.held, self.shadows)
    }

    /// What is missing, for whoever looks at the frame.
    pub fn says(&self) -> String {
        let count = |count: u32, one: &str, many: &str| match count {
            0 => None,
            1 => Some(format!("1 {one}")),
            _ => Some(format!("{count} {many}")),
        };
        let parts = [
            self.shaders.then(|| "effects whose shaders are still being compiled".to_owned()),
            count(self.loading, "model or texture", "models or textures"),
            count(self.preparing, "surface growth", "surface growths"),
            count(self.pages, "page of geometry", "pages of geometry"),
            (self.light > 0).then(|| format!("a part of the bounced light, which is at {:.0} %", (self.share * 100.0).min(99.0))),
            self.shadows.then(|| "a part of the shadows".to_owned()),
        ];
        let parts: Vec<_> = parts.into_iter().flatten().collect();
        if parts.is_empty() { "the finest detail of models or textures".to_owned() } else { parts.join(", ") }
    }
}

/// Each draw replaces the previous receiver. A late callback for a discarded
/// draw cannot overwrite the final image, even if it completes out of order.
#[derive(Default)]
struct PendingFrame {
    draws: u32,
    latest: Option<Receiver<Result<Capture, CaptureError>>>,
}

impl PendingFrame {
    fn draw(&mut self) -> Vec<Sink> {
        let (send, receive) = sync_channel(1);
        self.latest = Some(receive);
        self.draws += 1;
        vec![Sink::Pixels(Box::new(move |pixels| _ = send.send(pixels)))]
    }

    fn write(self, writers: &Writers, number: u32) -> Result<(), RunError> {
        let pixels = self.latest.and_then(|rx| rx.try_recv().ok())
            .ok_or_else(|| RunError::Render(format!("missing readback for frame {number}")))?;
        writers.frames.send((number, pixels)).map_err(|_| RunError::Render(format!("failed to queue frame {number}")))
    }
}

/// Threads that write the frames, so that the next one is drawn meanwhile. If they fall behind, the film waits for them, or its frames
/// would fill the memory.
struct Writers {
    folder: PathBuf,
    frames: SyncSender<(u32, Result<Capture, CaptureError>)>,
    /// Each says how many it has written, and the first that couldn't be.
    threads: Vec<JoinHandle<Result<u32, CaptureError>>>,
}

type Frames = Arc<Mutex<Receiver<(u32, Result<Capture, CaptureError>)>>>;

impl Writers {
    fn new(folder: &Path) -> Self {
        let (frames, come) = sync_channel(1);
        let come: Frames = Arc::new(Mutex::new(come));
        let threads = (0..WRITERS).map(|_| {
            let (come, folder) = (come.clone(), folder.to_owned());
            std::thread::spawn(move || {
                let mut written = Ok(0);
                loop {
                    let next = come.lock().unwrap_or_else(PoisonError::into_inner).recv();
                    let Ok((number, frame)) = next else { return written };
                    let result = frame.and_then(|frame| frame.save_png(folder.join(file_name(number))));
                    written = written.and_then(|before| result.map(|()| before + 1));
                }
            })
        });
        Self { folder: folder.to_owned(), frames, threads: threads.collect() }
    }

    /// Waits for the last one, and says how many there are.
    fn finish(self) -> Result<u32, RunError> {
        drop(self.frames);
        let written = self.threads.into_iter().map(|thread| thread.join().unwrap_or(Ok(0))).sum::<Result<u32, _>>();
        written.map_err(|why| RunError::Render(format!("{} is incomplete: {why}", self.folder.display())))
    }
}

fn file_name(number: u32) -> String {
    format!("frame_{number:05}.png")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn film_writes_only_the_last_draw_of_a_retried_tick() {
        let (frames, saved) = sync_channel(1);
        let writers = Writers { folder: PathBuf::new(), frames, threads: vec![] };
        let mut frame = PendingFrame::default();
        let Some(Sink::Pixels(late)) = frame.draw().pop() else { panic!() };
        let Some(Sink::Pixels(retry)) = frame.draw().pop() else { panic!() };
        retry(Ok(Capture { width: 1, height: 1, rgba: vec![42; 4] }));
        late(Err(CaptureError::Readback("discarded draw".into())));
        assert_eq!(frame.draws, 2);
        assert!(saved.try_recv().is_err());
        frame.write(&writers, 17).unwrap();
        let (number, image) = saved.try_recv().unwrap();
        assert_eq!(number, 17);
        assert_eq!(image.unwrap().rgba, [42; 4]);
        assert!(saved.try_recv().is_err());
    }

    #[test]
    fn frames_are_written_in_any_order_and_the_first_fault_is_told() {
        let folder = std::env::temp_dir().join(format!("horizon-render-{}", std::process::id()));
        let writers = Writers::new(&folder);
        for number in 0..9 {
            writers.frames.send((number, Ok(Capture { width: 2, height: 1, rgba: vec![number as u8; 8] }))).unwrap();
        }
        assert_eq!(writers.finish().unwrap(), 9);
        let names: std::collections::BTreeSet<_> = std::fs::read_dir(&folder).unwrap().map(|file| file.unwrap().file_name()).collect();
        assert_eq!(names, (0..9).map(|number| file_name(number).into()).collect());

        let writers = Writers::new(&folder);
        writers.frames.send((3, Err(CaptureError::Readback("the device is gone".into())))).unwrap();
        assert!(writers.finish().unwrap_err().to_string().contains("the device is gone"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// A slow computer needs more than a minute for the light of a room. No probe is known at first, and then all of them are left
    /// until the last round.
    #[test]
    fn a_film_waits_as_long_as_its_light_gets_further() {
        let lack = |loading, light, steps| Lack { held: true, shaders: false, loading, preparing: 0, pages: 0, light, steps, share: 0.0, shadows: light > 0, works: false };
        let mut way = Way::default();
        assert!(way.goes_on(&lack(2, 0, 0), 0));
        assert!(way.goes_on(&lack(0, 0, 0), 0), "the models are there");
        assert!(!way.goes_on(&lack(0, 0, 0), 0), "the shaders are still being made");
        assert!(way.goes_on(&lack(0, 196, 3000), 0), "the light begins");
        assert!(!way.goes_on(&lack(0, 196, 3000), 0), "nothing is drawn");
        assert!(way.goes_on(&lack(0, 196, 2999), 0), "one more is drawn");
        assert!(way.goes_on(&lack(0, 196, 40), 0));
        assert!(!way.goes_on(&lack(0, 196, 900), 0), "the light begins again");
        assert!(!way.goes_on(&lack(0, 196, 40), 0), "and is no further than before");
        assert!(way.goes_on(&lack(0, 196, 39), 0));
        assert!(way.goes_on(&lack(0, 196, 39), 1), "a pipeline is compiled");
        assert!(!way.goes_on(&lack(0, 196, 39), 1));
    }

    #[test]
    fn a_film_does_not_give_up_after_five_seconds_while_growth_is_working() {
        let growing = Lack { held: true, shaders: false, loading: 0, preparing: 1, pages: 0, light: 0, steps: 0, share: 0.0, shadows: false, works: true };
        assert_eq!(Film::patience(Until::Sharp, growing, false, false), PATIENCE_AT_WORK);
        assert_eq!(Film::patience(Until::Whole, growing, false, false), PATIENCE_AT_WORK);
        assert!(growing.says().contains("surface growth"), "{}", growing.says());
    }

    #[test]
    fn a_rate_that_makes_no_sense_is_refused_before_anything_starts() {
        struct Empty;
        impl Scene for Empty {}
        let job = RenderJob { folder: "nowhere".into(), size: [64, 64], scale: None, fps: 0.0, frames: 1, after: 0.0 };
        let why = GameEngine::new(crate::EngineConfig::new("test", 64, 64)).render(Empty, &job).unwrap_err();
        assert!(why.to_string().contains("invalid frame rate 0"), "{why}");
        assert!(!Path::new("nowhere").exists());
    }
}
