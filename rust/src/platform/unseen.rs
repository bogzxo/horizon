//! A game without a window that somebody plays from outside, over its bridge.
//!
//! Its ticks go by when they are asked for and as fast as the computer can, and nothing is drawn meanwhile. A frame is drawn when
//! somebody wants to see one, of any size and from any place, and is waited for until nothing is missing in it. So a game of which
//! nobody wants a frame needs no graphics card at all.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::render::{Film, Until};
use super::{GameEngine, Presenter, RunError, gpu_probe};
use crate::Scene;
use crate::capture::{Capture, CaptureError, Sink};

/// A frame that somebody wants of a game that has no window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UnseenFrame {
    /// The PNG it becomes.
    pub file: PathBuf,
    /// Pixels.
    pub size: [u32; 2],
    /// The interface has the room of a window of this size, at a scale of 1.
    pub as_window: bool,
    /// In 2D, the middle of the frame and how much larger everything is, for somebody who doesn't look through the camera of the
    /// game.
    pub flat: Option<(glam::Vec2, f32)>,
    #[cfg(feature = "nanite")]
    pub look: Option<crate::render3d::Camera>,
    #[cfg(feature = "nanite")]
    pub view: Option<crate::render3d::DebugView>,
    /// It doesn't wait for the bounced light, which takes the longest, and says how much of it is there.
    pub quick: bool,
    /// It follows the last frame after so little time that the two belong together, as in a film. Otherwise it is drawn as if the
    /// camera had cut there, and nothing of the last frame is in it.
    pub follows: bool,
}

/// Frames that are drawn one after the other to see how long they take.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UnseenTrial {
    pub frames: u32,
    /// Pixels.
    pub size: [u32; 2],
    #[cfg(feature = "nanite")]
    pub look: Option<crate::render3d::Camera>,
}

/// What such a trial found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UnseenTimes {
    /// Milliseconds of the graphics card for a frame: the middle one, the slowest of a hundred and the slowest. Empty for a card
    /// that doesn't tell.
    pub gpu: Option<[f32; 3]>,
    /// The same of the processor.
    pub cpu: [f32; 3],
    /// Milliseconds of each step, on average, the longest first.
    pub steps: Vec<(String, f32)>,
    /// Times within each step. These overlap the step totals and must be kept separate.
    pub parts: Vec<(String, f32)>,
    /// What was drawn, by its name.
    pub counts: Vec<(&'static str, u32)>,
    pub draw_calls: u32,
}

/// What the outside wants from [`GameEngine::run_unseen`]. Among the resources of the engine while it runs, and only there, so that
/// whoever answers the bridge can see whether there is a window.
#[derive(Default)]
pub struct Unseen {
    wanted: VecDeque<Wanted>,
    /// Somebody lets ticks go by, so the next one comes at once.
    pub hurries: bool,
}

enum Wanted {
    Frame(UnseenFrame, Box<dyn FnOnce(Result<Option<String>, String>)>),
    Trial(UnseenTrial, Box<dyn FnOnce(Result<UnseenTimes, String>)>),
}

impl Unseen {
    /// Draws the game as it is after this tick and says when the file is there, and what is missing in the frame, if anything.
    pub fn draw(&mut self, frame: UnseenFrame, done: impl FnOnce(Result<Option<String>, String>) + 'static) {
        self.wanted.push_back(Wanted::Frame(frame, Box::new(done)));
    }

    /// Measures the game as it is after this tick.
    pub fn measure(&mut self, trial: UnseenTrial, done: impl FnOnce(Result<UnseenTimes, String>) + 'static) {
        self.wanted.push_back(Wanted::Trial(trial, Box::new(done)));
    }
}

/// So long nobody asks anything before the game looks by itself, as for a model that has been loaded.
const NAP: Duration = Duration::from_millis(50);
/// How long a frame waits for files that were changed. A large model is cooked for minutes, and the one before is shown until then.
#[cfg(feature = "nanite")]
const FOR_NEW_FILES: Duration = Duration::from_secs(120);

impl GameEngine {
    /// Runs a game without a window until it ends or whoever plays it leaves. It is paused from the start, and
    /// [`Unseen`] among its resources takes what is to be drawn.
    pub fn run_unseen<S: Scene>(mut self, scene: S) -> Result<(), RunError> {
        let bell = Arc::new((Mutex::new(false), Condvar::new()));
        let rings = bell.clone();
        self.set_waker(Arc::new(move || {
            *rings.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
            rings.1.notify_one();
        }));
        self.resources.insert(Unseen::default());
        self.start(scene);
        self.is_seen_no_more();
        self.scenes.paused = true;
        let mut presenter: Option<Presenter> = None;
        let mut last = Instant::now();
        while !self.exiting() && self.resources.contains::<crate::LocalBridge>() {
            let elapsed = std::mem::replace(&mut last, Instant::now()).elapsed().as_secs_f32();
            // What moves in the interface goes by the clock of the game too when its ticks come one right after the other.
            let hurried = self.resources.get::<Unseen>().is_some_and(|unseen| unseen.hurries);
            self.tick(if hurried { 1.0 / self.config.physics_hz.max(1) as f32 } else { elapsed });
            while let Some(wanted) = self.resources.get_mut::<Unseen>().and_then(|unseen| unseen.wanted.pop_front()) {
                if let Err(RunError::DeviceLost(why)) = self.draw_unseen(&mut presenter, wanted) {
                    // The next frame gets another device.
                    crate::core::log_warning!("Graphics device lost: {why}");
                    presenter = None;
                }
            }
            self.process_close_request();
            let hurries = self.resources.get::<Unseen>().is_some_and(|unseen| unseen.hurries) || self.scenes.is_transitioning();
            let nap = match (hurries, self.scenes.paused) {
                (true, _) => continue,
                (false, true) => NAP,
                (false, false) => Duration::from_secs_f64(0.5 / f64::from(self.config.physics_hz.max(1))),
            };
            let (woken, ring) = &*bell;
            let woken = woken.lock().unwrap_or_else(PoisonError::into_inner);
            let waited = ring.wait_timeout_while(woken, nap, |woken| !*woken);
            *waited.unwrap_or_else(PoisonError::into_inner).0 = false;
        }
        if let Some(presenter) = &mut presenter {
            presenter.finish_captures();
            presenter.write_light();
            presenter.gpu.keep_pipelines();
        }
        self.finish_scenes();
        Ok(())
    }

    fn draw_unseen(&mut self, presenter: &mut Option<Presenter>, wanted: Wanted) -> Result<(), RunError> {
        let (size, as_window) = match &wanted {
            Wanted::Frame(frame, _) => (frame.size, frame.as_window),
            Wanted::Trial(trial, _) => (trial.size, false),
        };
        let refuse = |wanted: Wanted, why: String| match wanted {
            Wanted::Frame(_, done) => done(Err(why)),
            Wanted::Trial(_, done) => done(Err(why)),
        };
        if presenter.is_none() {
            super::prepare_graphics();
            match Presenter::without_window(size) {
                Ok(new) => {
                    self.resources.insert(new.gpu.clone());
                    #[cfg(feature = "nanite")]
                    self.resources.insert(crate::render3d::Stats3D::default());
                    new.publish_status(self);
                    *presenter = Some(new);
                }
                Err(why) => {
                    refuse(wanted, why.to_string());
                    return Ok(());
                }
            }
        }
        let Some(presenter) = presenter else { return Ok(()) };
        let most = presenter.gpu.device.limits().max_texture_dimension_2d;
        if size.contains(&0) || size.iter().any(|side| *side > most) {
            refuse(wanted, format!("invalid frame size {}x{}. Each side must be 1 to {most} pixels", size[0], size[1]));
            return Ok(());
        }
        // The interface takes as much of the frame at every size as it does at 1080p.
        let scale = if as_window { 1.0 } else { size[1] as f32 / 1080.0 };
        if self.physical != size {
            presenter.resize(size);
        }
        self.resize(size, scale);
        match wanted {
            Wanted::Frame(frame, done) => {
                let drawn = self.draw_unseen_frame(presenter, &frame);
                let lost = matches!(&drawn, Err(RunError::DeviceLost(_)));
                done(drawn.as_ref().map(Clone::clone).map_err(ToString::to_string));
                if lost { drawn.map(drop) } else { Ok(()) }
            }
            Wanted::Trial(trial, done) => {
                let times = self.measure_unseen(presenter, &trial);
                let lost = matches!(&times, Err(RunError::DeviceLost(_)));
                done(times.as_ref().map(Clone::clone).map_err(ToString::to_string));
                if lost { times.map(drop) } else { Ok(()) }
            }
        }
    }

    /// Looks from outside while `act` draws, and goes on doing so, because the next frame of a film looks from there too. One that
    /// looks from elsewhere has nothing in common with the one before.
    fn from_outside<T>(&mut self, #[cfg(feature = "nanite")] look: Option<crate::render3d::Camera>, act: impl FnOnce(&mut Self) -> T) -> T {
        #[cfg(feature = "nanite")]
        {
            let had = self.resources.remove::<crate::scene3d::LookFrom3D>();
            if let Some(look) = look {
                self.resources.insert(crate::scene3d::LookFrom3D(look));
            }
            if had.map(|had| had.0) != look {
                self.scenes.commands.cut_3d();
            }
        }
        act(self)
    }

    /// Says what is missing in it, if anything.
    fn draw_unseen_frame(&mut self, presenter: &mut Presenter, frame: &UnseenFrame) -> Result<Option<String>, RunError> {
        #[cfg_attr(not(feature = "nanite"), expect(unused_mut))]
        let mut late = None;
        #[cfg(feature = "nanite")]
        {
            let began = Instant::now();
            while self.takes_new_files() {
                if began.elapsed() > FOR_NEW_FILES {
                    late = Some("the new content of a changed file".to_owned());
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let (tell, told) = std::sync::mpsc::channel::<Result<Capture, CaptureError>>();
        let mut file = vec![Sink::Pixels(Box::new(move |capture| _ = tell.send(capture)))];
        #[cfg(feature = "nanite")]
        let kept = self.resources.get::<crate::scene3d::Pipeline3D>().cloned();
        #[cfg(feature = "nanite")]
        if let Some(view) = frame.view {
            self.resources.insert(crate::scene3d::Pipeline3D { debug: view, ..kept.clone().unwrap_or_default() });
        }
        let kept_flat = frame.flat.zip(self.scenes.world_mut()).map(|((position, zoom), world)| {
            world.resources.insert(crate::scene2d::EditorCamera2D { position, zoom })
        });
        let drawn = self.from_outside(
            #[cfg(feature = "nanite")]
            frame.look,
            |engine| -> Result<_, RunError> {
                #[cfg(feature = "nanite")]
                let is_first = engine.awaits_first_3d();
                #[cfg(not(feature = "nanite"))]
                let is_first = false;
                let mut film = Film { engine, presenter, step: 0.0, hurries: false, is_alone: true, is_quick: frame.quick, missing: None };
                if frame.follows && !is_first {
                    film.engine.tick_still();
                    if !film.is_new() {
                        film.present(&mut file)?;
                        film.settle(Until::Sharp)?;
                        return Ok(film.missing);
                    }
                }
                #[cfg(feature = "nanite")]
                {
                    film.engine.scenes.commands.cut_3d();
                    film.engine.still_faces = crate::scene3d::Faces::Just(0);
                }
                film.engine.tick_still();
                film.settle(Until::Whole)?;
                film.smooth(&mut file)?;
                Ok(film.missing)
            },
        );
        #[cfg(feature = "nanite")]
        if frame.view.is_some() {
            match kept {
                Some(kept) => _ = self.resources.insert(kept),
                None => _ = self.resources.remove::<crate::scene3d::Pipeline3D>(),
            }
        }
        if let (Some(kept), Some(world)) = (kept_flat, self.scenes.world_mut()) {
            world.resources.remove::<crate::scene2d::EditorCamera2D>();
            if let Some(kept) = kept {
                world.resources.insert(kept);
            }
        }
        #[cfg(feature = "nanite")]
        {
            self.still_faces = crate::scene3d::Faces::Usual;
        }
        presenter.finish_captures();
        let missing = drawn?;
        let capture = told.recv_timeout(Duration::from_secs(10)).map_err(|_| RunError::Render("the graphics device didn't return the frame".into()))?;
        let saved = capture.and_then(|capture| capture.save_png(&frame.file));
        saved.map_err(|why| RunError::Render(why.to_string()))?;
        Ok(missing.map(|lack| lack.says()).or(late))
    }

    /// Draws the same moment many times, as a camera would that stands still, and leaves out the frames in which it still gets
    /// smooth.
    fn measure_unseen(&mut self, presenter: &mut Presenter, trial: &UnseenTrial) -> Result<UnseenTimes, RunError> {
        #[cfg(feature = "nanite")]
        let kept = self.resources.get::<crate::scene3d::Pipeline3D>().cloned();
        #[cfg(feature = "nanite")]
        self.resources.insert(crate::scene3d::Pipeline3D { time_steps: true, ..kept.clone().unwrap_or_default() });
        let frames = trial.frames.clamp(1, 2000);
        let result = self.from_outside(
            #[cfg(feature = "nanite")]
            trial.look,
            |engine| {
                #[cfg(feature = "nanite")]
                engine.awaits_first_3d();
                let mut film = Film { engine, presenter, step: 0.0, hurries: false, is_alone: true, is_quick: false, missing: None };
                #[cfg(feature = "nanite")]
                {
                    film.engine.still_faces = crate::scene3d::Faces::Just(0);
                }
                film.engine.tick_still();
                let settled = film.settle(Until::Whole);
                #[cfg(feature = "nanite")]
                {
                    // What is measured has the faces that belong to it.
                    film.engine.still_faces = crate::scene3d::Faces::Usual;
                }
                settled?;
                film.smooth(&mut vec![])?;
                // The 3D renderer times its own steps. Without one a frame is timed from its first command to its last.
                film.presenter.probe = Some(gpu_probe::Probe::of_trial(&film.presenter.gpu));
                let (mut cpu, mut gpu) = (Vec::new(), Vec::new());
                #[allow(unused_mut)]
                let mut steps = std::collections::BTreeMap::<&'static str, f32>::new();
                #[allow(unused_mut)]
                let mut parts = std::collections::BTreeMap::<&'static str, f32>::new();
                for _ in 0..frames {
                    film.engine.tick_still();
                    let began = Instant::now();
                    film.presenter.present_engine(film.engine, &mut vec![])?;
                    cpu.push(began.elapsed().as_secs_f32() * 1000.0);
                    film.presenter.gpu.picture_shown();
                    film.presenter.wait();
                    if let Some(why) = film.presenter.device_lost() {
                        return Err(RunError::DeviceLost(why));
                    }
                    let whole = film.presenter.probe.as_mut().and_then(|probe| probe.frame_ms(&film.presenter.gpu));
                    #[cfg(feature = "nanite")]
                    if let Some(stats) = film.engine.resources.get::<crate::render3d::Stats3D>().filter(|stats| !stats.gpu_ms.is_empty()) {
                        gpu.push(stats.gpu_ms.iter().map(|(_, ms)| ms).sum());
                        for (name, ms) in &stats.gpu_ms {
                            *steps.entry(*name).or_default() += ms;
                        }
                        for (name, ms) in &stats.gpu_parts {
                            *parts.entry(*name).or_default() += ms;
                        }
                        continue;
                    }
                    gpu.extend(whole.map(|ms| ms as f32));
                }
                film.presenter.probe = None;
                let measured = gpu.len().max(1) as f32;
                let average = |totals: std::collections::BTreeMap<&str, f32>| {
                    let mut times: Vec<_> = totals.into_iter().map(|(name, ms)| (name.to_owned(), ms / measured)).collect();
                    times.sort_by(|a, b| b.1.total_cmp(&a.1));
                    times
                };
                let steps = average(steps);
                let parts = average(parts);
                #[cfg(feature = "nanite")]
                let counts = film.engine.resources.get::<crate::render3d::Stats3D>().map(|stats| {
                    let mut counts = stats.culled().to_vec();
                    let video = &stats.reconstruction;
                    counts.extend([
                        ("render width", video.rendered[0]), ("render height", video.rendered[1]),
                        ("layer width", video.output[0]), ("layer height", video.output[1]),
                        ("DLSS Ray Reconstruction", u32::from(video.ray_reconstruction)),
                        ("NIS active", u32::from(matches!(video.active, crate::render3d::Reconstruction3D::Nis(_)))),
                        ("MetalFX active", u32::from(matches!(video.active, crate::render3d::Reconstruction3D::MetalFx(..)))),
                        ("RTX Dynamic Vibrance", u32::from(video.vibrance_active)),
                        ("Ray local shadows", u32::from(stats.rays.local_shadows)),
                        ("Ray occlusion", u32::from(stats.rays.occlusion)),
                        ("Ray reflections", u32::from(stats.rays.reflections)),
                        ("Ray sun shadows", u32::from(stats.rays.sun_shadows)),
                        ("RTXGI active", u32::from(stats.rays.rtxgi)),
                        ("DLSS active", u32::from(matches!(video.active, crate::render3d::Reconstruction3D::Dlss(_)))),
                    ]);
                    if stats.rays.instances != 0 {
                        counts.extend([
                            ("ray instances", stats.rays.instances),
                            ("ray triangles", stats.rays.triangles.min(u32::MAX as u64) as u32),
                            ("ray meshes pending", stats.rays.pending),
                            ("ray meshes skipped", stats.rays.skipped),
                            ("RTXGI cache entries", stats.rays.gi_entries),
                            ("RTXGI query budget", stats.rays.gi_queries.min(u32::MAX as u64) as u32),
                        ]);
                    }
                    counts.extend([("loaded geometry pages", stats.pages_resident), ("missing geometry pages", stats.pages_missing), ("light probes", stats.light_probes)]);
                    counts
                });
                #[cfg(not(feature = "nanite"))]
                let counts: Option<Vec<_>> = None;
                let drawn = &film.presenter.stats;
                let draw_calls = (drawn.world_draws.draw_calls + drawn.ui_draws.draw_calls) as u32;
                Ok(UnseenTimes { gpu: spread(gpu), cpu: spread(cpu).unwrap_or_default(), steps, parts, counts: counts.unwrap_or_default(), draw_calls })
            },
        );
        #[cfg(feature = "nanite")]
        match kept {
            Some(kept) => _ = self.resources.insert(kept),
            None => _ = self.resources.remove::<crate::scene3d::Pipeline3D>(),
        }
        result
    }
}

/// The middle one, the slowest of a hundred and the slowest.
fn spread(mut times: Vec<f32>) -> Option<[f32; 3]> {
    times.sort_by(f32::total_cmp);
    let last = times.len().checked_sub(1)?;
    Some([times[last / 2], times[last * 99 / 100], times[last]])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::{BridgeMessage, MemoryLink};

    #[test]
    fn times_are_told_by_their_middle_and_their_worst() {
        assert_eq!(spread(vec![]), None);
        assert_eq!(spread(vec![3.0]), Some([3.0; 3]));
        let times = (1..=200).rev().map(|time| time as f32).collect();
        assert_eq!(spread(times), Some([100.0, 198.0, 200.0]));
    }

    /// Nobody leaves a game behind that has no window to close.
    #[test]
    fn a_game_without_a_window_ends_with_whoever_plays_it() {
        struct Empty;
        impl Scene for Empty {}
        let (game, mut peer) = MemoryLink::pair();
        let played = std::thread::spawn(move || {
            let mut engine = GameEngine::new(crate::EngineConfig::new("test", 64, 64));
            engine.resources.insert(crate::LocalBridge::new(game));
            engine.run_unseen(Empty).map_err(|why| why.to_string())
        });
        peer.send(&BridgeMessage::Ping { id: Some(4) }).unwrap();
        assert!(peer.wait_readable(Duration::from_secs(5)));
        assert_eq!(peer.try_read_message().unwrap(), Some(BridgeMessage::Pong { id: Some(4) }));
        peer.close();
        assert_eq!(played.join().unwrap(), Ok(()));
    }
}
