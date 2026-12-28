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
use crate::core::{log_info, log_warning};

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
            return Err(RunError::Render(format!("a frame can't have {}x{} pixels, each side has 1 to {most}", size[0], size[1])));
        }
        let mut presenter = Self::on_device(instance, None, gpu, false, Self::diagnostics_enabled(), None)?;
        presenter.resize(size);
        Ok(presenter)
    }

    /// Waits until the GPU has drawn everything. What it says about a frame is then there for the next one.
    pub(super) fn wait(&self) {
        crate::graphics::poll(&self.gpu.device, wgpu::PollType::wait_indefinitely());
    }
}

impl GameEngine {
    /// Runs a game without a window and writes its frames into files. Nobody plays it: what moves in it moves by itself. The clock of
    /// the game goes on by one frame for each file, however long that took to draw. A scene that begins and a camera that cuts to
    /// another place are drawn until nothing is missing in them, and only then in a file.
    pub fn render<S: Scene>(mut self, scene: S, job: &RenderJob) -> Result<Rendered, RunError> {
        if !RATES.contains(&job.fps) {
            return Err(RunError::Render(format!("{} frames a second are not possible, only {} to {}", job.fps, RATES.start(), RATES.end())));
        }
        std::fs::create_dir_all(&job.folder)
            .map_err(|why| RunError::Render(format!("the frames can't be written to {}: {why}", job.folder.display())))?;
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
        let result = Film { engine: &mut self, presenter: &mut presenter, step: step as f32, hurries: false }.take(job, &writers);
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
            return Err(RunError::Render(format!("only {written} of {} frames are in {}", done.frames, job.folder.display())));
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
        for number in 0..before + job.frames {
            self.engine.capture.is_before = number < before;
            self.engine.tick(self.step);
            let mut file = (number >= before).then(|| writers.frame(number - before)).into_iter().collect::<Vec<_>>();
            if self.is_new() {
                self.settle(Until::Whole)?;
                self.smooth(&mut file)?;
            } else {
                self.present(&mut file)?;
            }
            if number >= before {
                done.frames += 1;
                done.unfinished += u32::from(self.lacks(Until::Sharp).is_some());
            }
            // The camera wants nearly the same in the next frame, so what this one lacked is there by then.
            self.settle(Until::Sharp)?;
            self.engine.process_close_request();
            if self.engine.exiting() {
                break;
            }
            if said.elapsed() > Duration::from_secs(5) {
                said = Instant::now();
                log_info!("[Render] {} of {} frames.", done.frames, job.frames);
            }
        }
        if done.unfinished > 0 {
            log_warning!("In {} of {} frames something was still missing or coarser than it should be.", done.unfinished, done.frames);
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
            let stats = self.engine.resources.get::<crate::render3d::Stats3D>();
            let (pages, light, shadows) = stats.map_or((0, 0, false), |stats| (stats.pages_missing, stats.light_probes_left, stats.shadows_waiting));
            let scene = self.engine.seen_3d()?;
            let (meshes, textures) = scene.left_to_load();
            let mut lack = Lack { held: waited, loading: (meshes + textures) as u32, pages, light: 0, works: scene.is_at_work() };
            if until == Until::Whole {
                lack.light = light;
                lack.held |= !scene.is_whole() || shadows || scene.is_sharpening();
            }
            (lack.held || lack.loading > 0 || lack.pages > 0 || lack.light > 0).then_some(lack)
        }
    }

    /// Draws the same moment again until it lacks nothing.
    pub fn settle(&mut self, until: Until) -> Result<(), RunError> {
        let mut least: Option<(Lack, Instant)> = None;
        if until == Until::Whole {
            // What it lacks is only known once it was drawn.
            self.present(&mut vec![])?;
        }
        while let Some(lack) = self.lacks(until) {
            let (best, since) = least.get_or_insert((lack, Instant::now()));
            if lack.order() < best.order() {
                (*best, *since) = (lack, Instant::now());
            }
            let patience = match (until, lack) {
                _ if self.hurries => PATIENCE_BETWEEN / 20,
                (_, Lack { works: true, loading: 1.., .. }) => PATIENCE_AT_WORK,
                (Until::Sharp, _) => PATIENCE_BETWEEN,
                (_, Lack { held: false, loading: 0, pages: 0, .. }) => PATIENCE_FOR_LIGHT,
                _ => PATIENCE,
            };
            if since.elapsed() > patience {
                if !self.hurries {
                    log_warning!(
                        "The film goes on although {} models and textures, {} pages of geometry and {} light probes are missing. None of them came for {:.0} s.",
                        lack.loading,
                        lack.pages,
                        lack.light,
                        patience.as_secs_f32()
                    );
                }
                self.hurries = true;
                if self.engine.waited {
                    self.engine.show_as_it_is();
                }
                return Ok(());
            }
            if lack.loading > 0 {
                // Whoever loads needs the processor more than a frame that nobody sees.
                std::thread::sleep(Duration::from_millis(5));
            }
            self.engine.tick_still();
            self.present(&mut vec![])?;
        }
        self.hurries = false;
        Ok(())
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
    /// Meshes and textures.
    loading: u32,
    /// Pages of geometry.
    pages: u32,
    /// Light probes.
    light: u32,
    /// A worker is busy with a model.
    works: bool,
}

impl Lack {
    /// Pages come and go while the probes are drawn, so they count only when nothing else gets any further.
    fn order(&self) -> (u32, u32, u32, bool) {
        (self.loading, self.light, self.pages, self.held)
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

    /// Takes the pixels of this frame.
    fn frame(&self, number: u32) -> Sink {
        let frames = self.frames.clone();
        Sink::Pixels(Box::new(move |frame| _ = frames.send((number, frame))))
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
    fn frames_are_written_in_any_order_and_the_first_fault_is_told() {
        let folder = std::env::temp_dir().join(format!("horizon-render-{}", std::process::id()));
        let writers = Writers::new(&folder);
        for number in 0..9 {
            let Sink::Pixels(done) = writers.frame(number) else { panic!("it takes pixels") };
            done(Ok(Capture { width: 2, height: 1, rgba: vec![number as u8; 8] }));
        }
        assert_eq!(writers.finish().unwrap(), 9);
        let names: std::collections::BTreeSet<_> = std::fs::read_dir(&folder).unwrap().map(|file| file.unwrap().file_name()).collect();
        assert_eq!(names, (0..9).map(|number| file_name(number).into()).collect());

        let writers = Writers::new(&folder);
        let Sink::Pixels(done) = writers.frame(3) else { panic!("it takes pixels") };
        done(Err(CaptureError::Readback("the device is gone".into())));
        assert!(writers.finish().unwrap_err().to_string().contains("the device is gone"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_rate_that_makes_no_sense_is_refused_before_anything_starts() {
        struct Empty;
        impl Scene for Empty {}
        let job = RenderJob { folder: "nowhere".into(), size: [64, 64], scale: None, fps: 0.0, frames: 1, after: 0.0 };
        let why = GameEngine::new(crate::EngineConfig::new("test", 64, 64)).render(Empty, &job).unwrap_err();
        assert!(why.to_string().contains("0 frames a second"), "{why}");
        assert!(!Path::new("nowhere").exists());
    }
}
