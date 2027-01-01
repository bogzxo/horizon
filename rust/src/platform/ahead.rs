//! The rendering thread. The [`Presenter`] moves to it and gets recorded frames, while the game stays where it is.
//!
//! Every game that has a [thread of its own](super::apart) has one, and every game that asks for
//! [`EngineConfig::simulate_ahead`](crate::EngineConfig::simulate_ahead). Without that the two threads take turns: a tick starts when
//! the frame before it is shown, so a frame takes the time of both parts together. With it a frame is simulated while the one
//! before it is rendered. It takes the time of the longer part, and what the player does is seen up to one frame later.
//!
//! - One frame waits at most. A game that simulates ahead starts its next tick when the rendering thread has taken the last frame.
//! - The game's thread doesn't wait for the other one, which tells it what happened with an event. Only [`Host::bring_back`]
//!   waits, until the frames that are on their way are drawn.
//! - Whatever is rare or needs both, such as another surface, a lost device, a debugger that stops the game, a hidden window or
//!   screenshots at set times, brings the presenter back first. The host then draws as it does for every other game.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use super::*;
use crate::presentation::{DisplayColorStatus, HdrPreference, RenderScalePlan2D};

/// On macOS the player has threads of its own, see `stock_player`. A browser and a phone draw on one thread.
const CAN: bool = cfg!(any(windows, target_os = "linux"));

/// The frames between the thread that simulates and the one that renders, and the time that the next one gets.
#[derive(Debug, Default)]
pub(super) struct Flight {
    sent: u64,
    taken: u64,
    shown: u64,
    /// When the display gave an image for the last frame.
    display: Option<Instant>,
}

impl Flight {
    /// Whether the next tick may start: `ahead` when no frame waits, otherwise when none is on its way.
    pub fn may_begin(&self, ahead: bool) -> bool {
        self.sent == if ahead { self.taken } else { self.shown }
    }

    pub fn sent(&mut self) {
        self.sent += 1;
    }

    pub fn taken(&mut self) {
        self.taken += 1;
    }

    /// `at` is when the display gave an image for it, or when it turned out that there is none.
    pub fn shown(&mut self, at: Instant) {
        self.shown += 1;
        self.display = Some(at);
    }

    /// The seconds of the tick that starts `now`. Ticks start when the other thread has time for them, which is uneven, so the
    /// time between two images of the display counts. `last` is the moment up to which the game has had its time.
    pub fn elapsed(&self, now: Instant, last: &mut Option<Instant>) -> f32 {
        let at = self.display.unwrap_or(now);
        let at = last.map_or(at, |last| last.max(at));
        last.replace(at).map_or(0.0, |last| (at - last).as_secs_f32())
    }
}

/// A frame for the rendering thread, with what the presenter otherwise reads from the engine.
struct Recorded {
    frame: Frame,
    captures: Vec<Sink>,
    extent: [u32; 2],
    /// Frames of an older moment than the newest one are not drawn, see [`GameEngine::moment`].
    moment: u64,
    /// Seconds between two images of a display that holds the game back.
    #[cfg(feature = "nanite")]
    refresh: Option<f64>,
    #[cfg(feature = "nanite")]
    elapsed: f32,
    hdr: HdrPreference,
    power: FramePolicy,
    #[cfg(feature = "nanite")]
    time_steps: bool,
    #[cfg(feature = "nanite")]
    wants_stats: bool,
}

enum Job {
    Draw(Box<Recorded>),
    /// The window came to another display, or that changed.
    DisplayChanged,
}

/// What the rendering thread says.
pub(super) enum Told {
    /// It has begun with a frame, and the next one may come.
    Taken,
    /// It has left out a frame of an older moment.
    LeftOut,
    Shown(Box<Shown>),
    Failed(RunError),
    /// The thread is at its end. Without a word before it, it panicked.
    Ended,
}

/// How a frame went.
pub(super) struct Shown {
    at: Instant,
    /// False if the surface had no image for it.
    came: bool,
    extent: [u32; 2],
    stats: Pipeline2DStats,
    plan: Option<RenderScalePlan2D>,
    color: DisplayColorStatus,
    recovery: SurfaceRecovery,
    refused: Option<RefusedFrames>,
    #[cfg(feature = "nanite")]
    stats3d: Option<Box<crate::render3d::Stats3D>>,
    #[cfg(feature = "nanite")]
    video: crate::video::PresentationReport,
}

/// What comes back with the presenter: the pictures that no frame could be drawn for.
type Returned = (Box<Presenter>, Vec<Sink>);

struct Running {
    jobs: Sender<Job>,
    thread: JoinHandle<Returned>,
}

/// The rendering thread, while there is one.
#[derive(Default)]
pub(super) struct Ahead {
    running: Option<Running>,
    /// Messages of a thread that has ended may still be on their way, so each thread has a number.
    number: u64,
    flight: Flight,
    size: [u32; 2],
    moment: Arc<AtomicU64>,
    /// What the pipeline did for the last frame, for the log.
    pub(super) stats: Pipeline2DStats,
    #[cfg(feature = "nanite")]
    pub(super) stats3d: Option<Box<crate::render3d::Stats3D>>,
}

impl Ahead {
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// The size of the surface, while the presenter is away.
    pub fn size(&self) -> Option<[u32; 2]> {
        self.is_running().then_some(self.size)
    }

    pub fn display_changed(&self) {
        if let Some(running) = &self.running {
            let _ = running.jobs.send(Job::DisplayChanged);
        }
    }

    fn start(&mut self, mut presenter: Box<Presenter>, proxy: HostProxy) -> Result<(), Box<Presenter>> {
        self.number += 1;
        (self.flight, self.size) = (Flight::default(), presenter.size());
        presenter.is_apart = true;
        let (jobs, come) = mpsc::channel();
        let (number, moment) = (self.number, self.moment.clone());
        // The presenter goes through a channel, or it would be lost with a thread that can't be made.
        let (give, given) = mpsc::sync_channel::<Box<Presenter>>(1);
        let thread = std::thread::Builder::new().name("horizon-render".into()).spawn(move || {
            let tell = Teller { number, proxy };
            let presenter = given.recv().expect("the host sends it at once");
            draw_frames(presenter, &come, &moment, &tell)
        });
        match thread {
            Ok(thread) => {
                let _ = give.send(presenter);
                self.running = Some(Running { jobs, thread });
                Ok(())
            }
            Err(error) => {
                crate::core::log_warning!("Can't start the rendering thread. simulate_ahead has no effect: {error}");
                presenter.is_apart = false;
                Err(presenter)
            }
        }
    }

    fn send(&mut self, recorded: Recorded) {
        if let Some(running) = &self.running {
            self.moment.store(recorded.moment, Ordering::Release);
            let _ = running.jobs.send(Job::Draw(Box::new(recorded)));
            self.flight.sent();
        }
    }

    /// Ends the thread once it has drawn what it was sent.
    fn end(&mut self) -> Option<Returned> {
        let Running { jobs, thread } = self.running.take()?;
        drop(jobs);
        self.number += 1;
        let (mut presenter, captures) = thread.join().unwrap_or_else(|fault| std::panic::resume_unwind(fault));
        presenter.is_apart = false;
        Some((presenter, captures))
    }
}

impl Drop for Ahead {
    /// The surface goes before its window, and not while the thread draws on it.
    fn drop(&mut self) {
        if let Some(Running { jobs, thread }) = self.running.take() {
            drop(jobs);
            let _ = thread.join();
        }
    }
}

struct Teller {
    number: u64,
    proxy: HostProxy,
}

impl Teller {
    fn tell(&self, told: Told) {
        // Without an event loop the program is ending.
        let _ = self.proxy.send_event(HostEvent::Rendered(self.number, told));
    }
}

impl Drop for Teller {
    /// Also after a panic, or the game would stand still.
    fn drop(&mut self) {
        self.tell(Told::Ended);
    }
}

/// The rendering thread. It ends when nobody sends frames any more, or with the first one that fails.
fn draw_frames(mut presenter: Box<Presenter>, jobs: &Receiver<Job>, moment: &AtomicU64, teller: &Teller) -> Returned {
    let mut captures = Vec::new();
    for job in jobs {
        let mut recorded = match job {
            Job::Draw(recorded) => recorded,
            Job::DisplayChanged => {
                presenter.display_changed();
                continue;
            }
        };
        // Whoever asked for a picture gets the next frame if this one is left out or doesn't come.
        captures.append(&mut recorded.captures);
        teller.tell(Told::Taken);
        if recorded.moment < moment.load(Ordering::Acquire) {
            teller.tell(Told::LeftOut);
            continue;
        }
        match presenter.draw_recorded(&recorded, &mut captures) {
            Ok(shown) => teller.tell(Told::Shown(Box::new(shown))),
            Err(error) => {
                teller.tell(Told::Failed(error));
                break;
            }
        }
    }
    (presenter, captures)
}

impl Presenter {
    /// [`present_engine`](Self::present_engine) without the engine, whose part [`Host::rendered`] does.
    fn draw_recorded(&mut self, recorded: &Recorded, captures: &mut Vec<Sink>) -> Result<Shown, RunError> {
        if self.size() != recorded.extent {
            self.resize(recorded.extent);
        }
        #[cfg(feature = "nanite")]
        self.tell_time(recorded.refresh, recorded.elapsed);
        let color = self.settle_color(recorded.hdr, recorded.power);
        #[cfg(feature = "nanite")]
        if self.scene3d.is_none() && recorded.frame.world3d.as_ref().is_some_and(|world| !world.rests()) {
            self.gpu.can_draw_3d()?;
        }
        let errors = self.errors.count();
        self.acquired = None;
        let came = self.present_capturing(&recorded.frame, captures)?;
        if came {
            self.gpu.picture_shown();
        }
        let refused = (came && self.refused_frames.count(&self.errors, errors)).then(|| self.refused_frames.clone());
        #[cfg(feature = "nanite")]
        let stats3d = self.scene3d.as_mut().and_then(|scene| {
            let render = scene.render_mut();
            let hair_editor = recorded.frame.world3d.as_ref().is_some_and(|world| world.views.iter().any(|view| view.pick_strands));
            render.time_steps(recorded.time_steps || hair_editor);
            recorded.wants_stats.then(|| Box::new(render.stats().clone()))
        });
        Ok(Shown {
            at: self.acquired.unwrap_or_else(Instant::now),
            came,
            extent: self.size(),
            stats: self.stats(),
            plan: self.pipeline.last_scale_plan().cloned(),
            color,
            recovery: self.recovery.clone(),
            refused,
            #[cfg(feature = "nanite")]
            stats3d,
            #[cfg(feature = "nanite")]
            video: self.generation.report,
        })
    }
}

impl<S: Scene> Host<S> {
    /// Whether the next tick has to wait for the rendering thread: until it has begun with the last frame if the game simulates
    /// ahead, otherwise until that is shown.
    pub(super) fn awaits_frame(&self) -> bool {
        self.ahead.is_running() && !self.ahead.flight.may_begin(self.engine.wants_ahead())
    }

    /// Whether frames are rendered on a thread of their own: in a game that has a thread itself, and in one that simulates ahead.
    pub(super) fn draws_apart(&self) -> bool {
        let engine = &self.engine;
        #[cfg(any(windows, target_os = "linux"))]
        let is_apart = self.apart.is_some() && apart::game_threads() > 2;
        #[cfg(not(any(windows, target_os = "linux")))]
        let is_apart = false;
        CAN && (engine.wants_ahead() || is_apart && engine.may_draw_apart())
            && self.pacer.mode() == RunMode::Game
            && self.window.is_some()
            // The window is shown with its first frame, which the host draws itself.
            && self.scene.is_none()
            && self.start.opened.is_some()
            && !self.hidden_for_exit
            && !self.hidden()
            && !engine.exiting()
            && self.secondary.is_empty()
            // A surface that is lost or detached is a matter of the host.
            && engine.scenes.commands.surface_requests.is_empty()
            && self.presenter.as_ref().is_none_or(|p| p.surface.is_some() && !p.detached && p.device_lost().is_none())
    }

    /// Takes the presenter back once it has drawn what it has. Nothing happens while the host has it.
    pub(super) fn bring_back(&mut self) {
        let size = self.ahead.size;
        let Some((mut presenter, mut captures)) = self.ahead.end() else { return };
        captures.append(&mut self.captures);
        self.captures = captures;
        if presenter.device_lost().is_none() && presenter.size() != size {
            presenter.resize(size);
        }
        if self.minimized && !size.contains(&0) {
            presenter.pipeline.release_light_cells();
        }
        self.presenter = Some(*presenter);
    }

    /// The window has another size while the presenter is away. The next frame brings it along.
    pub(super) fn resize_ahead(&mut self) {
        let Some(window) = &self.window else { return };
        let size = crate::mobile::surface_size(window);
        let scale = window.scale_factor();
        self.engine.scenes.commands.observe_size([size.width, size.height], scale);
        self.minimized = size.width == 0 || size.height == 0 || window.is_minimized().unwrap_or(false);
        let most = self.engine.resources.get::<GraphicsDevice>().map_or(u32::MAX, |gpu| gpu.device.limits().max_texture_dimension_2d);
        self.ahead.size = [size.width.min(most), size.height.min(most)];
        self.engine.resize(self.ahead.size, scale as f32);
    }

    /// A tick of the game and its frame, which goes to the rendering thread. See [`Host::draw`] for all other games.
    pub(super) fn draw_ahead(&mut self, event_loop: &WindowLoop<'_>) {
        if self.awaits_frame() {
            return;
        }
        let video = crate::video::RealFrame::begin(&self.engine);
        let now = Instant::now();
        self.look_at_display(now);
        let (elapsed, raw) = if self.engine.wants_ahead() {
            self.pacer.take_slept();
            let elapsed = self.ahead.flight.elapsed(now, &mut self.last);
            (elapsed, elapsed)
        } else {
            let since = self.since_last(now);
            (since.counts, since.raw)
        };
        self.rest.busy();
        let lap = Lap::start(&self.engine.loops);
        self.pacer.begin_frame();
        #[cfg(feature = "nanite")]
        let paced = crate::render3d::trial::OWN_PACE.on();
        #[cfg(not(feature = "nanite"))]
        let paced = true;
        let waits = paced && self.engine.config.window.vsync;
        self.pacer.note_start(now, waits);
        #[cfg(feature = "nanite")]
        let held = self.pacer.held_every(now).filter(|_| waits);
        #[cfg(feature = "nanite")]
        {
            self.engine.refresh = held.filter(|_| crate::render3d::trial::EVEN_PICTURE.on());
        }
        self.engine.diagnostics.frames.expect_steady(true);
        let diagnostics = Arc::clone(&self.engine.diagnostics);
        diagnostics.frames.begin_frame();
        let _open = OpenFrame(diagnostics);
        #[cfg(feature = "gamepad")]
        {
            let _polling = self.engine.diagnostics.frames.stage(FrameStage::Input);
            self.gamepad.poll(&mut self.engine.input, now);
        }
        self.drain_desktop_commands();
        if self.next_device.trial.is_due(event_clock())
            && let Some(gpu) = self.engine.resources.get::<GraphicsDevice>()
        {
            crate::core::log_warning!("Destroying the graphics device (HORIZON_LOSE_DEVICE)");
            gpu.device.destroy();
        }
        self.engine.clear_override = Some(self.desktop.clear_color_for(self.engine.config.clear_color));
        self.engine.tick(elapsed);
        self.engine.simulated(video);
        self.captures.append(&mut self.engine.scenes.commands.captures);
        #[cfg(feature = "tools")]
        if let Some(sink) = self.engine.editor_frame_sink() {
            self.captures.push(sink);
        }
        let mut frame = self.engine.frame().hold();
        frame.video = self.engine.frame().video;
        #[cfg(feature = "nanite")]
        { frame.late_view = self.engine.frame().late_view.clone(); }
        frame.dt = self.engine.frame().dt;
        self.engine.clear_scale_sample();
        let resources = &self.engine.resources;
        let recorded = Recorded {
            frame,
            captures: std::mem::take(&mut self.captures),
            extent: self.ahead.size().or_else(|| self.presenter.as_ref().map(|p| p.size())).unwrap_or_default(),
            moment: self.engine.moment(),
            #[cfg(feature = "nanite")]
            refresh: held,
            #[cfg(feature = "nanite")]
            elapsed: raw,
            hdr: resources.get::<HdrPreference>().copied().unwrap_or_default(),
            power: self.pacer.power_of(resources.get::<FramePolicy>()),
            #[cfg(feature = "nanite")]
            time_steps: self.engine.times_steps(),
            #[cfg(feature = "nanite")]
            wants_stats: resources.contains::<crate::render3d::Stats3D>()
                || self.frame_log.is_on(self.engine.diagnostics.frames.slow_frame_ms()),
        };
        // The thread starts with the first frame, and again after the host had the presenter.
        if let Some(presenter) = self.presenter.take().map(Box::new) {
            let proxy = self.engine.resources.get::<WakeHandle>().map(|wake| wake.0.clone());
            let started = match proxy {
                Some(proxy) => self.ahead.start(presenter, proxy),
                None => Err(presenter),
            };
            if let Err(presenter) = started {
                self.presenter = Some(*presenter);
                self.captures = recorded.captures;
                self.engine.config.simulate_ahead = false;
                self.pacer.request_frame();
                return;
            }
        }
        self.ahead.send(recorded);
        self.note_frame(elapsed);
        let Some(window) = &self.window else { return };
        let commands = &mut self.engine.scenes.commands;
        let resized = apply_window_commands(window, commands, &mut self.clipboard);
        self.pacer.end_frame(now, commands);
        self.engine.process_close_request();
        lap.record(&mut self.engine.loops, Loop::Render);
        if let Some(log) = &mut self.engine.loops
            && let Some(report) = log.due(Instant::now(), Some(gpu_line(&self.ahead.stats)))
        {
            capture::log(&report);
        }
        if self.engine.exiting() {
            self.hide_for_exit();
            self.bring_back();
            if let Some(p) = &self.presenter {
                p.finish_captures();
            }
            self.secondary.close_all();
            event_loop.exit();
        } else if resized {
            self.resize();
        }
    }

    /// The rendering thread has said something.
    pub(super) fn rendered(&mut self, event_loop: &WindowLoop<'_>, number: u64, told: Told) {
        if number != self.ahead.number || !self.ahead.is_running() {
            return;
        }
        match told {
            Told::Taken => self.ahead.flight.taken(),
            Told::LeftOut => self.ahead.flight.shown(Instant::now()),
            Told::Shown(shown) => {
                let shown = *shown;
                self.ahead.flight.shown(shown.at);
                if !shown.came {
                    self.pacer.retry(Instant::now());
                }
                let resources = &mut self.engine.resources;
                #[cfg(feature = "nanite")]
                if resources.get::<crate::video::PresentationReport>() != Some(&shown.video) {
                    resources.insert(shown.video);
                }
                if resources.get::<DisplayColorStatus>() != Some(&shown.color) {
                    resources.insert(shown.color);
                }
                if resources.get::<SurfaceRecovery>() != Some(&shown.recovery) {
                    resources.insert(shown.recovery);
                }
                if let Some(refused) = shown.refused {
                    resources.insert(refused);
                }
                #[cfg(feature = "nanite")]
                if shown.stats3d.is_some() {
                    self.ahead.stats3d = shown.stats3d;
                    if let (Some(into), Some(stats)) = (resources.get_mut::<crate::render3d::Stats3D>(), &self.ahead.stats3d) {
                        into.clone_from(stats);
                    }
                }
                self.ahead.stats = shown.stats;
                publish_submission(&mut self.engine, shown.extent, &Ok(shown.came), || (shown.stats, shown.plan));
            }
            Told::Failed(error) => {
                self.bring_back();
                let result = Err(error);
                publish_submission(&mut self.engine, self.ahead.size, &result, Default::default);
                match result {
                    Err(RunError::DeviceLost(_)) => self.recover(event_loop),
                    Err(error) => self.fail(event_loop, error),
                    Ok(_) => {}
                }
            }
            // The panic goes on here.
            Told::Ended => self.bring_back(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(any(windows, target_os = "linux"))]
    use crate::core::{Color, Rect};

    #[test]
    fn one_frame_waits_at_most() {
        let (now, mut flight) = (Instant::now(), Flight::default());
        assert!(flight.may_begin(true) && flight.may_begin(false));
        flight.sent();
        assert!(!flight.may_begin(true), "the frame still waits");
        flight.taken();
        assert!(flight.may_begin(true), "it is being drawn, so the next one may come");
        assert!(!flight.may_begin(false), "taking turns, it has to be shown first");
        flight.sent();
        assert!(!flight.may_begin(true));
        flight.shown(now);
        assert!(!flight.may_begin(true), "the second one hasn't been taken");
        flight.taken();
        flight.shown(now);
        assert!(flight.may_begin(true) && flight.may_begin(false));
    }

    #[test]
    fn a_tick_gets_the_time_between_two_images_of_the_display() {
        let start = Instant::now();
        let after = |ms: u64| start + Duration::from_millis(ms);
        let (mut flight, mut last) = (Flight::default(), None);
        // Nothing was shown yet, so the clock counts.
        assert_eq!(flight.elapsed(after(0), &mut last), 0.0);
        assert!((flight.elapsed(after(5), &mut last) - 0.005).abs() < 1e-6);
        // Ticks start at uneven times, and the display shows an image every 10 ms.
        let mut sum = 0.0;
        for (shown, began) in [(10, 11), (20, 29), (30, 31), (40, 44)] {
            flight.shown(after(shown));
            sum += flight.elapsed(after(began), &mut last);
            assert_eq!(last, Some(after(shown)));
        }
        assert!((sum - 0.035).abs() < 1e-6);
        // Before the next image there is no more time, and it never goes back.
        assert_eq!(flight.elapsed(after(45), &mut last), 0.0);
        last = Some(after(60));
        flight.shown(after(50));
        assert_eq!(flight.elapsed(after(61), &mut last), 0.0);
        assert_eq!(last, Some(after(60)));
    }

    /// Draws how often it was updated, as 16 stripes that are black or white.
    #[cfg(any(windows, target_os = "linux"))]
    struct Counting(u16);

    #[cfg(any(windows, target_os = "linux"))]
    impl Scene for Counting {
        fn update(&mut self, _: &mut crate::SceneContext<'_>, _: f32) {
            self.0 += 1;
            std::thread::sleep(Duration::from_millis(2));
        }

        fn draw(&mut self, _: &mut crate::SceneContext<'_>, frame: &mut Frame) {
            let width = frame.viewport.width / 16.0;
            for bit in 0..16 {
                let color = if self.0 >> bit & 1 == 1 { Color::WHITE } else { Color::BLACK };
                let stripe = Rect::new(bit as f32 * width, 0.0, width, frame.viewport.height);
                frame.ui_canvas.fill_rect(stripe, color);
            }
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn number_in(picture: &crate::Capture) -> u16 {
        let (width, row) = (picture.width as usize, picture.height as usize / 2);
        let light = |bit: usize| picture.rgba[(row * width + (2 * bit + 1) * width / 32) * 4] > 127;
        (0..16).filter(|&bit| light(bit)).map(|bit| 1 << bit).sum()
    }

    /// What a game with `simulate_ahead` goes through, in one window.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    #[ignore = "needs a GPU and a desktop"]
    fn a_game_simulates_ahead_and_the_host_takes_over_when_it_has_to() {
        type Window = Opened<Counting>;
        let began = Instant::now();
        let mut config = crate::EngineConfig::new("Horizon simulate ahead test", 320, 180);
        (config.window.visible, config.window.vsync, config.simulate_ahead) = (false, false, true);
        let mut events = Events::new().unwrap();
        let mut opened = GameEngine::new(config).open(&events, Counting(0));
        // After an update of its driver a card takes half a minute to come up.
        while opened.backend().is_none() {
            assert!(began.elapsed() < Duration::from_secs(45), "no graphics device");
            assert!(opened.pump(&mut events, Duration::from_millis(5)).unwrap(), "the window closed");
        }
        let mut most = 0;
        // Goes on until `done`, and looks at each step that no more than one frame waits.
        let mut until = |opened: &mut Window, what: &str, done: &mut dyn FnMut(&mut Window) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(15);
            while !done(opened) {
                assert!(Instant::now() < deadline, "never: {what}");
                assert!(opened.pump(&mut events, Duration::from_millis(5)).unwrap(), "the window closed");
                let flight = &opened.0.ahead.flight;
                assert!(flight.sent - flight.taken <= 1, "{flight:?}");
                most = most.max(flight.sent - flight.shown);
            }
        };
        let (send, come) = mpsc::channel();
        let ask = move |opened: &mut Window| {
            let send = send.clone();
            opened.capture_next(move |picture| drop(send.send(picture.map(|picture| (number_in(&picture), picture.width)))));
        };
        let last = std::cell::Cell::new(0);
        // Each picture shows a later frame than the one before.
        let next = |what: &'static str| {
            let (come, last) = (&come, &last);
            move |_: &mut Window| match come.try_recv() {
                Ok(picture) => {
                    let (number, _) = picture.unwrap();
                    assert!(number > last.get(), "{what}: {number} after {}", last.get());
                    last.set(number);
                    true
                }
                Err(_) => false,
            }
        };

        until(&mut opened, "the rendering thread starts", &mut |opened| opened.0.ahead.flight.shown > 30);
        for _ in 0..10 {
            ask(&mut opened);
            until(&mut opened, "a picture while ahead", &mut next("ahead"));
        }
        assert!(opened.0.ahead.is_running(), "a picture needs no change of the way");

        // Off and on again while the game runs.
        opened.engine().scenes.commands.set_simulate_ahead(false);
        until(&mut opened, "off", &mut |opened| !opened.0.ahead.is_running() && opened.0.presenter.is_some());
        ask(&mut opened);
        until(&mut opened, "a picture while off", &mut next("off"));
        assert!(!opened.0.ahead.is_running());
        opened.engine().scenes.commands.set_simulate_ahead(true);
        until(&mut opened, "on again", &mut |opened| opened.0.ahead.flight.shown > 5 && opened.0.ahead.is_running());

        // A debugger, or somebody who looks at the past.
        for hold in [|engine: &mut GameEngine, on| engine.scenes.paused = on, |engine: &mut GameEngine, on| engine.scenes.commands.set_resting(on)] {
            hold(opened.engine(), true);
            until(&mut opened, "held", &mut |opened| !opened.0.ahead.is_running());
            hold(opened.engine(), false);
            opened.redraw();
            until(&mut opened, "goes on", &mut |opened| opened.0.ahead.is_running() && opened.0.ahead.flight.shown > 5);
        }

        // Frames of an older moment may be left out, and who asked for a picture still gets one.
        for _ in 0..20 {
            ask(&mut opened);
            until(&mut opened, "a frame", &mut |opened| opened.0.captures.is_empty());
            opened.engine().scenes.commands.jump_in_time();
            until(&mut opened, "a picture after a jump", &mut next("jump"));
        }

        let _ = opened.0.window.as_ref().unwrap().request_inner_size(winit::dpi::PhysicalSize::new(480, 200));
        until(&mut opened, "another size", &mut |opened| opened.0.ahead.size() == Some([480, 200]));
        ask(&mut opened);
        until(&mut opened, "a picture of another size", &mut next("size"));
        assert_eq!(opened.validation_errors(), 0);

        until(&mut opened, "ahead before the loss", &mut |opened| opened.0.ahead.flight.shown > 5 && opened.0.ahead.is_running());
        let lost = |opened: &mut Window| opened.engine().resources.get::<crate::SurfaceStatus>().and_then(|status| Some(status.last_device_loss.as_ref()?.0));
        let device = |opened: &mut Window| opened.engine().resources.get::<crate::SurfaceStatus>().map(|status| status.device_id);
        let first = device(&mut opened);
        opened.lose_device();
        until(&mut opened, "another device", &mut |opened| device(opened) != first && opened.0.ahead.is_running());
        assert_eq!(lost(&mut opened), first, "the game hears which device is gone");
        ask(&mut opened);
        until(&mut opened, "a picture after the loss", &mut next("loss"));
        assert_eq!(opened.validation_errors(), 0);

        until(&mut opened, "ahead before the end", &mut |opened| opened.0.ahead.is_running());
        assert_eq!(most, 2, "one is drawn and one waits");
        // Closing waits for the thread, and nobody hears of it afterwards.
        drop(opened);
        println!("done after {:.1} s", began.elapsed().as_secs_f32());
    }
}
