//! Desktop stock-player host with one frame in flight across the three owners, or one more with `simulate_ahead`.
//! The event loop owns AppKit and input, the simulation worker owns GameEngine and
//! World, and the presentation worker consumes completed frame recordings.
use std::{
    sync::atomic::{AtomicU64, Ordering},
    sync::mpsc::{self, Receiver, SyncSender},
    thread::{self, JoinHandle},
};

use horizon_input::{Event, InputEvent, InputState};

use super::ahead::Flight;
use crate::frame_log::{FrameLog, Happened};
#[cfg(feature = "nanite")]
use crate::{graphics::Card, graphics_menu::quality::GraphicsSupport3D, render3d::Stats3D, video::PresentationReport};

// Only plain reports cross back. No device handle or synchronous query on the simulation thread.
// The number of frames in flight bounds the queue, including while the window is occluded.
#[cfg(feature = "nanite")]
enum Feedback {
    Device(Box<(Card, GraphicsSupport3D)>),
    Stats(Box<Stats3D>),
    Video(PresentationReport),
}

#[cfg(feature = "nanite")]
impl Feedback {
    fn device(presenter: &Presenter) -> Self {
        let card = Card::of(&presenter.gpu.adapter);
        let support = GraphicsSupport3D::inspect(&presenter.gpu, Some(&card));
        Self::Device(Box::new((card, support)))
    }

    fn apply(self, engine: &mut GameEngine) {
        match self {
            Self::Device(info) => {
                let (card, support) = *info;
                engine.resources.insert(card);
                engine.resources.insert(support);
                engine.resources.remove::<PresentationReport>();
            }
            Self::Stats(stats) => {
                if let Some(into) = engine.resources.get_mut::<Stats3D>() {
                    *into = *stats;
                }
            }
            Self::Video(report) => {
                engine.resources.insert(report);
            }
        }
    }
}
use super::stock_messages::{Arrivals, Tick, WindowUpdate, pictures};
use super::*;

enum EventLoopMessage {
    Wake,
    Ready,
    /// What the last tick asked of the window, and whether the next one may start before its frame is rendered.
    Window(WindowUpdate, bool),
    /// The render thread has begun with a frame.
    Taken,
    /// A frame came to the display, which gave an image for it at this time.
    Presented(Instant),
    /// A tick had no frame, or that was left out because it shows an older moment.
    NoFrame {
        taken: bool,
    },
    /// The render thread's device is gone and it waits for a [`Display`] to go on with.
    DeviceLost,
    Done(Result<(), RunError>),
}

/// What a presenter is made of. AppKit wants a surface created on the event loop's thread, so that
/// thread makes these and the render thread makes its device from them.
type Display = (horizon_gpu::Instance, horizon_gpu::Surface<'static>);

fn display(window: &Arc<Window>) -> Result<Display, RunError> {
    let instance = Presenter::device_instance();
    let surface = instance.create_surface(window.clone())?;
    Ok((instance, surface))
}

/// Devices lost one after the other without a frame shown before the player gives up.
const MOST_LOSSES: u32 = 3;

struct Recorded {
    frame: Frame,
    #[cfg(feature = "nanite")]
    wants_stats: bool,
    #[cfg(feature = "nanite")]
    time_steps: bool,
    extent: [u32; 2],
    captures: Vec<Sink>,
    /// See [`GameEngine::moment`].
    moment: u64,
}

fn simulation(
    make: impl FnOnce([u32; 2], f32) -> Result<GameEngine, String>,
    ticks: Receiver<Tick>,
    render: SyncSender<Recorded>,
    #[cfg(feature = "nanite")] reports: Receiver<Feedback>,
    newest: &AtomicU64,
    proxy: &EventLoopProxy<EventLoopMessage>,
) -> Result<(), RunError> {
    let Ok(first) = ticks.recv() else {
        return Ok(());
    };
    let mut engine = make(first.extent, first.scale).map_err(RunError::StockPlayer)?;
    #[cfg(feature = "tools")]
    {
        let proxy = proxy.clone();
        engine.set_waker(Arc::new(move || {
            let _ = proxy.send_event(EventLoopMessage::Wake);
        }));
    }
    let capture = engine.capture_options();
    let mut log = FrameLog::new(capture.frame_log.clone(), capture.time_steps);
    if let Some(hook) = log.hook() {
        engine.diagnostics.frames.add_hook(hook);
    }
    let mut arrivals = Arrivals::default();
    #[cfg(feature = "gamepad")]
    let mut gamepad = GamepadHost::new();
    for mut tick in std::iter::once(first).chain(ticks) {
        let diagnostics = Arc::clone(&engine.diagnostics);
        diagnostics.frames.begin_frame();
        let _open = OpenFrame(diagnostics);
        #[cfg(feature = "nanite")]
        for report in reports.try_iter() {
            report.apply(&mut engine);
        }
        let drawable = tick.drawable;
        arrivals.take_in(&mut engine, &mut tick, |input| {
            #[cfg(feature = "gamepad")]
            if drawable {
                gamepad.poll(input, Instant::now());
            }
            #[cfg(not(feature = "gamepad"))]
            let _ = input;
        });
        if tick.close && engine.close_requested() {
            break;
        }
        // On Metal the device lives with presentation. The simulation
        // passes along just the input snapshot and real frame identity.
        let video = drawable.then(|| crate::video::RealFrame::begin(&engine)).flatten();
        engine.tick(tick.elapsed);
        engine.simulated(video);
        let frame = engine.frame();
        let held = drawable.then(|| {
            let mut copy = frame.hold();
            copy.dt = frame.dt;
            copy.loads = frame.loads;
            copy.video = frame.video;
            #[cfg(feature = "nanite")]
            {
                copy.late_view = frame.late_view.clone();
            }
            copy
        });
        let captures = pictures(&mut engine, drawable);
        let moment = engine.moment();
        newest.store(moment, Ordering::Release);
        let recorded = held.map(|frame| Recorded {
            frame,
            extent: tick.extent,
            captures,
            moment,
            #[cfg(feature = "nanite")]
            wants_stats: engine.resources.contains::<Stats3D>(),
            #[cfg(feature = "nanite")]
            time_steps: engine.times_steps(),
        });
        let slow = engine.diagnostics.frames.slow_frame_ms();
        if log.is_on(slow) {
            let words = log.note(Happened {
                step: tick.elapsed.into(),
                later: engine.last_later,
                ticks: engine.last_steps,
                update_us: engine.update_us,
                ..Default::default()
            });
            if slow > 0.0 {
                engine.diagnostics.frames.tell(&words);
            }
        }
        engine.process_close_request();
        if engine.exiting() {
            // Whoever leaves with a picture gets it first.
            if let Some(last) = recorded.filter(|last| !last.captures.is_empty()) {
                let _ = render.send(last);
            }
            break;
        }
        let change = WindowUpdate::take(&mut engine.scenes.commands);
        if proxy.send_event(EventLoopMessage::Window(change, engine.wants_ahead())).is_err() {
            break;
        }
        if let Some(recorded) = recorded {
            if render.send(recorded).is_err() {
                break;
            }
        } else if proxy.send_event(EventLoopMessage::NoFrame { taken: false }).is_err() {
            break;
        }
    }
    log.write();
    engine.finish_scenes();
    Ok(())
}

/// Draws the frames as they come. A lost device is replaced by one made with `make`, on a display the
/// event loop sends. The scene comes back by itself: what a new presenter has not seen is sent again.
fn presentation(
    make: impl Fn(Display) -> Result<Presenter, RunError>,
    displays: Receiver<Display>,
    frames: Receiver<Recorded>,
    #[cfg(feature = "nanite")] reports: mpsc::Sender<Feedback>,
    newest: &AtomicU64,
    proxy: &EventLoopProxy<EventLoopMessage>,
) -> Result<(), RunError> {
    let Ok(first) = displays.recv() else {
        return Ok(());
    };
    // Submission may overlap simulation. Keep separate clocks and row numbers, and
    // omit both the additional profiler and the per-frame statistics when unrequested.
    let asked = crate::CaptureOptions::from_env();
    let mut log = FrameLog::new(asked.frame_log.map(|path| path.with_extension("render.csv")), asked.time_steps);
    let profile = log.hook().map(|hook| {
        let d = Arc::new(EngineDiagnostics::new(60.));
        d.frames.add_hook(hook);
        d
    });
    let mut presenter = make(first)?;
    presenter.set_diagnostics(profile.clone());
    #[cfg(feature = "nanite")]
    let mut last_report = None;
    #[cfg(feature = "nanite")]
    let _ = reports.send(Feedback::device(&presenter));
    if proxy.send_event(EventLoopMessage::Ready).is_err() {
        return Ok(());
    }
    let mut losses = 0;
    let mut captures = Vec::new();
    #[cfg(feature = "nanite")]
    let mut last_frame = None;
    while let Ok(mut recorded) = frames.recv() {
        captures.append(&mut recorded.captures);
        if proxy.send_event(EventLoopMessage::Taken).is_err() {
            break;
        }
        if recorded.moment < newest.load(Ordering::Acquire) {
            if proxy.send_event(EventLoopMessage::NoFrame { taken: true }).is_err() {
                break;
            }
            continue;
        }
        let _open = profile.as_ref().map(|d| {
            d.frames.begin_frame();
            OpenFrame(Arc::clone(d))
        });
        let logging = profile.is_some() && log.is_on(0.);
        presenter.acquired = None;
        presenter.loads = recorded.frame.loads;
        // The presentation thread owns GPU pacing. Simulation can run
        // ahead or skip recordings, so measure successive draws here.
        #[cfg(feature = "nanite")]
        {
            let now = Instant::now();
            let elapsed = last_frame.replace(now).map_or(0., |last| (now - last).as_secs_f32());
            presenter.tell_time(None, elapsed);
        }
        #[cfg(feature = "nanite")]
        if let Some(scene) = &mut presenter.scene3d {
            scene.render_mut().time_steps(recorded.time_steps);
        }
        if presenter.size() != recorded.extent {
            presenter.resize(recorded.extent);
        }
        match presenter.present_capturing(&recorded.frame, &mut captures) {
            Ok(shown) => {
                if shown {
                    losses = 0;
                }
            }
            Err(RunError::DeviceLost(reason)) => {
                losses += 1;
                if losses > MOST_LOSSES {
                    return Err(RunError::DeviceLost(reason));
                }
                // The window can hold one surface at a time.
                drop(presenter);
                if proxy.send_event(EventLoopMessage::DeviceLost).is_err() {
                    return Ok(());
                }
                let Ok(display) = displays.recv() else {
                    return Ok(());
                };
                presenter = make(display)?;
                presenter.set_diagnostics(profile.clone());
                #[cfg(feature = "nanite")]
                {
                    last_frame = None;
                    last_report = None;
                    let _ = reports.send(Feedback::device(&presenter));
                }
            }
            Err(error) => return Err(error),
        }
        #[cfg_attr(not(feature = "nanite"), allow(unused_mut))]
        let mut happened = Happened::default();
        #[cfg(feature = "nanite")]
        {
            let video = presenter.generation.report;
            if last_report != Some(video) {
                last_report = Some(video);
                let _ = reports.send(Feedback::Video(video));
            }
            if let Some(scene) = &presenter.scene3d {
                let stats = scene.render().stats();
                if recorded.wants_stats {
                    let _ = reports.send(Feedback::Stats(Box::new(stats.clone())));
                }
                if logging {
                    log.note_3d(&mut happened, stats);
                }
            }
        }
        if logging {
            log.note(happened);
        }
        let at = presenter.acquired.unwrap_or_else(Instant::now);
        if proxy.send_event(EventLoopMessage::Presented(at)).is_err() {
            break;
        }
    }
    log.write();
    presenter.write_light();
    presenter.finish_captures();
    Ok(())
}

struct Host<F> {
    config: WindowConfig,
    make: Option<F>,
    window: Option<Arc<Window>>,
    proxy: EventLoopProxy<EventLoopMessage>,
    ticks: Option<SyncSender<Tick>>,
    displays: Option<SyncSender<Display>>,
    simulation: Option<JoinHandle<()>>,
    presentation: Option<JoinHandle<()>>,
    input: InputState,
    events: Vec<Event>,
    #[cfg(feature = "nanite")]
    motion: crate::video::Motion,
    start: Instant,
    last: Option<Instant>,
    flight: Flight,
    /// Whether the game wants the next tick before the frame of the last one is rendered.
    ahead: bool,
    ready: bool,
    hidden: bool,
    /// What the simulation was last told of that. It rests while the window is hidden, and has to hear of it first.
    told_hidden: bool,
    pending_wake: bool,
    close: bool,
    clipboard: Clipboard,
    commands: SceneCommands,
    error: Option<RunError>,
}

impl<F> Host<F> {
    fn request(&self) {
        if self.ready
            && self.flight.may_begin(self.ahead)
            && let Some(window) = &self.window
        {
            window.request_redraw();
        }
    }

    /// The next tick may start now. A hidden window only wants one if there is a reason.
    fn go_on(&mut self, events: &ActiveEventLoop) {
        if !self.config.visible {
            self.tick(events);
        } else if !self.hidden {
            self.request();
        } else if self.close || self.pending_wake || !self.told_hidden || !self.events.is_empty() {
            self.tick(events);
        }
    }

    fn tick(&mut self, events: &ActiveEventLoop) {
        let Some(window) = &self.window else { return };
        let Some(ticks) = &self.ticks else { return };
        if !self.ready || !self.flight.may_begin(self.ahead) {
            return;
        }
        let size = window.inner_size();
        let scale = window.scale_factor();
        self.commands.observe_size([size.width, size.height], scale);
        let now = Instant::now();
        let elapsed = if self.ahead {
            self.flight.elapsed(now, &mut self.last)
        } else {
            self.last.replace(now).map_or(0.0, |last| (now - last).as_secs_f32())
        };
        let drawable = !self.hidden && size.width > 0 && size.height > 0;
        let tick = Tick {
            input: std::mem::take(&mut self.events),
            #[cfg(feature = "nanite")]
            motion: self.motion.clone(),
            extent: [size.width, size.height],
            scale: scale as f32,
            elapsed: if drawable { elapsed } else { 0.0 },
            close: std::mem::take(&mut self.close),
            drawable,
            hidden: self.hidden,
            window_status: self.commands.window_status,
            has_pointer: self.commands.has_pointer,
            is_fullscreen: window.fullscreen().is_some(),
        };
        self.pending_wake = false;
        match ticks.try_send(tick) {
            Ok(()) => {
                self.flight.sent();
                self.told_hidden = self.hidden;
            }
            Err(error) => {
                self.error = Some(RunError::StockPlayer(format!("simulation queue closed: {error}")));
                events.exit();
            }
        }
    }
}

impl<F> ApplicationHandler<EventLoopMessage> for Host<F>
where
    F: FnOnce([u32; 2], f32) -> Result<GameEngine, String> + Send + 'static,
{
    fn resumed(&mut self, events: &ActiveEventLoop) {
        let Some(make) = self.make.take() else { return };
        let launch = || -> Result<_, RunError> {
            let window = Arc::new(events.create_window(attributes(&self.config)?)?);
            // The device and its pipeline are created and used on the presentation thread.
            let (displays, given) = mpsc::sync_channel(1);
            let _ = displays.send(display(&window)?);
            let render_window = window.clone();
            let vsync = self.config.vsync;
            let (render, frames) = mpsc::sync_channel(1);
            #[cfg(feature = "nanite")]
            let (reports, feedback) = mpsc::channel();
            let (ticks, requests) = mpsc::sync_channel(1);
            let newest = Arc::new(AtomicU64::new(0));
            let made = newest.clone();
            let proxy = self.proxy.clone();
            self.presentation = Some(
                thread::Builder::new()
                    .name("horizon-render".into())
                    .spawn(move || {
                        let result = run_worker(|| {
                            let make = |(instance, surface): Display| {
                                pollster::block_on(Presenter::create_for_surface(
                                    instance,
                                    surface,
                                    render_window.clone(),
                                    vsync,
                                    Presenter::diagnostics_enabled(),
                                    None,
                                ))
                            };
                            presentation(
                                make,
                                given,
                                frames,
                                #[cfg(feature = "nanite")]
                                reports,
                                &newest,
                                &proxy,
                            )
                        });
                        if result.is_err() {
                            let _ = proxy.send_event(EventLoopMessage::Done(result));
                        }
                    })
                    .map_err(|error| RunError::StockPlayer(error.to_string()))?,
            );
            let proxy = self.proxy.clone();
            self.simulation = Some(
                thread::Builder::new()
                    .name("horizon-simulation".into())
                    .spawn(move || {
                        let result = run_worker(|| {
                            simulation(
                                make,
                                requests,
                                render,
                                #[cfg(feature = "nanite")]
                                feedback,
                                &made,
                                &proxy,
                            )
                        });
                        let _ = proxy.send_event(EventLoopMessage::Done(result));
                    })
                    .map_err(|error| RunError::StockPlayer(error.to_string()))?,
            );
            self.window = Some(window);
            self.ticks = Some(ticks);
            self.displays = Some(displays);
            Ok(())
        };
        if let Err(error) = launch() {
            self.error = Some(error);
            events.exit();
        } else {
            self.request();
        }
    }

    fn user_event(&mut self, events: &ActiveEventLoop, message: EventLoopMessage) {
        match message {
            EventLoopMessage::Wake => {
                self.pending_wake = true;
                if self.hidden {
                    self.tick(events);
                } else {
                    self.request();
                }
            }
            EventLoopMessage::Ready => {
                self.ready = true;
                self.tick(events);
            }
            EventLoopMessage::Window(change, ahead) => {
                self.ahead = ahead;
                if let Some(window) = &self.window {
                    change.put(&mut self.commands);
                    let _ = apply_window_commands(window, &mut self.commands, &mut self.clipboard);
                }
            }
            EventLoopMessage::Taken => {
                self.flight.taken();
                if self.ahead {
                    self.go_on(events);
                }
            }
            EventLoopMessage::Presented(at) => {
                self.flight.shown(at);
                self.go_on(events);
            }
            EventLoopMessage::NoFrame { taken } => {
                if !taken {
                    self.flight.taken();
                }
                self.flight.shown(Instant::now());
                self.go_on(events);
            }
            EventLoopMessage::DeviceLost => {
                let (Some(window), Some(displays)) = (&self.window, &self.displays) else {
                    return;
                };
                match display(window) {
                    // The render thread takes it before it can lose another device.
                    Ok(display) => drop(displays.try_send(display)),
                    Err(error) => {
                        self.error = Some(error);
                        events.exit();
                    }
                }
            }
            EventLoopMessage::Done(result) => {
                self.error = result.err();
                events.exit();
            }
        }
    }

    fn device_event(&mut self, _events: &ActiveEventLoop, _device: DeviceId, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta: (x, y) } = event
            && self.input.focused
            && self.commands.counts_motion()
        {
            #[cfg(feature = "nanite")]
            self.motion.add(x, y);
            self.events.push(Event {
                time: self.start.elapsed().as_secs_f64(),
                event: InputEvent::MouseMotion(glam::Vec2::new(x as f32, y as f32)),
                modifiers: self.input.modifiers,
                mouse: self.input.mouse,
            });
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(window) = &self.window else { return };
        if window.id() != id {
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                self.close = true;
                self.tick(events);
            }
            WindowEvent::Destroyed => events.exit(),
            WindowEvent::RedrawRequested => self.tick(events),
            WindowEvent::Occluded(hidden) => {
                self.hidden = hidden;
                self.last = None;
                if hidden {
                    self.tick(events);
                } else {
                    self.request();
                }
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.last = None;
                self.input.reset_pointer_origin();
                self.request();
            }
            other => {
                #[cfg(target_os = "macos")]
                if matches!(other, WindowEvent::Focused(_)) {
                    self.commands.settle_pointer(window);
                }
                let time = self.start.elapsed().as_secs_f64();
                let routed = crate::keys::route_input(&other, window.scale_factor() as f32, &mut self.input, time);
                if routed.paste
                    && let Some(text) = self.clipboard.text()
                {
                    self.input.push_at(time, InputEvent::Paste(text));
                }
                self.events.extend_from_slice(self.input.events());
                self.input.end_frame();
                if self.hidden && !self.events.is_empty() {
                    self.tick(events);
                } else {
                    self.request();
                }
            }
        }
    }
}

/// Starts the native player host. The factory runs on the simulation thread so its
/// mutable state never needs to cross threads, including non-Send script and UI state.
/// It calls [`sound::activate_host`](crate::sound::activate_host) before it starts its scene, or
/// the game has no sound. `HORIZON_WINDOW_SIZE` and `HORIZON_VSYNC` win over `config`.
pub fn run_stock_player(
    mut config: WindowConfig,
    make: impl FnOnce([u32; 2], f32) -> Result<GameEngine, String> + Send + 'static,
) -> Result<(), RunError> {
    let asked = crate::CaptureOptions::from_env();
    config.size = asked.window_size.unwrap_or(config.size);
    #[cfg(windows)]
    if std::env::var("HORIZON_WINDOW").as_deref() == Ok("hidden") {
        config.visible = false;
    }
    config.vsync = asked.vsync.unwrap_or(config.vsync);
    let event_loop = EventLoop::<EventLoopMessage>::with_user_event().build()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut host = Host {
        config,
        make: Some(make),
        proxy: event_loop.create_proxy(),
        window: None,
        ticks: None,
        displays: None,
        simulation: None,
        presentation: None,
        input: InputState::default(),
        events: Vec::new(),
        #[cfg(feature = "nanite")]
        motion: Default::default(),
        start: Instant::now(),
        last: None,
        flight: Flight::default(),
        ahead: false,
        ready: false,
        hidden: false,
        told_hidden: false,
        pending_wake: false,
        close: false,
        clipboard: Clipboard::new(),
        commands: SceneCommands::default(),
        error: None,
    };
    let result = event_loop.run_app(&mut host);
    host.ticks.take();
    host.displays.take();
    let panic = [host.simulation.take(), host.presentation.take()]
        .into_iter()
        .flatten()
        .fold(false, |panic, worker| worker.join().is_err() || panic);
    result?;
    if let Some(error) = host.error {
        return Err(error);
    }
    if panic {
        return Err(RunError::StockPlayer("worker panicked".into()));
    }
    Ok(())
}

fn run_worker(run: impl FnOnce() -> Result<(), RunError>) -> Result<(), RunError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
        .unwrap_or_else(|_| Err(RunError::StockPlayer("worker panicked".into())))
}

#[cfg(all(test, feature = "nanite"))]
#[test]
fn simulation_receives_device_changes_without_enabling_unrequested_counters() {
    let mut game = GameEngine::new(Default::default());
    let support = GraphicsSupport3D { adapter: "Test GPU".into(), ..Default::default() };
    let card = Card {
        name: support.adapter.clone(),
        kind: horizon_gpu::DeviceType::IntegratedGpu,
        backend: horizon_gpu::Backend::Metal,
        memory: None,
        unified: None,
    };
    Feedback::Video(PresentationReport { extra_requested: 1, ..Default::default() }).apply(&mut game);
    assert_eq!(game.resources.get::<PresentationReport>().unwrap().extra_requested, 1);
    Feedback::Device(Box::new((card.clone(), support.clone()))).apply(&mut game);
    assert_eq!(game.resources.get::<GraphicsSupport3D>(), Some(&support));
    assert_eq!(game.resources.get::<Card>(), Some(&card));
    assert!(!game.resources.contains::<PresentationReport>());
    Feedback::Stats(Box::default()).apply(&mut game);
    assert!(!game.resources.contains::<Stats3D>());
    game.resources.insert(Stats3D::default());
    let mut stats = Box::<Stats3D>::default();
    stats.reconstruction.rendered = [1600, 900];
    Feedback::Stats(stats).apply(&mut game);
    assert_eq!(game.resources.get::<Stats3D>().unwrap().reconstruction.rendered, [1600, 900]);
}
