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
    NoFrame { taken: bool },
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
    extent: [u32; 2],
    captures: Vec<Sink>,
    /// See [`GameEngine::moment`].
    moment: u64,
}

fn simulation(
    make: impl FnOnce([u32; 2], f32) -> Result<GameEngine, String>,
    ticks: Receiver<Tick>,
    render: SyncSender<Recorded>,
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
    let mut arrivals = Arrivals::default();
    #[cfg(feature = "gamepad")]
    let mut gamepad = GamepadHost::new();
    for mut tick in std::iter::once(first).chain(ticks) {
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
        let frame = engine.tick(tick.elapsed);
        let held = drawable.then(|| {
            let mut copy = frame.hold();
            copy.dt = frame.dt;
            copy
        });
        let captures = pictures(&mut engine, drawable);
        let moment = engine.moment();
        newest.store(moment, Ordering::Release);
        let recorded = held.map(|frame| Recorded { frame, extent: tick.extent, captures, moment });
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
    engine.finish_scenes();
    Ok(())
}

/// Draws the frames as they come. A lost device is replaced by one made with `make`, on a display the
/// event loop sends. The scene comes back by itself: what a new presenter has not seen is sent again.
fn presentation(
    make: impl Fn(Display) -> Result<Presenter, RunError>,
    displays: Receiver<Display>,
    frames: Receiver<Recorded>,
    newest: &AtomicU64,
    proxy: &EventLoopProxy<EventLoopMessage>,
) -> Result<(), RunError> {
    let Ok(first) = displays.recv() else {
        return Ok(());
    };
    let mut presenter = make(first)?;
    if proxy.send_event(EventLoopMessage::Ready).is_err() {
        return Ok(());
    }
    let mut losses = 0;
    let mut captures = Vec::new();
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
        presenter.acquired = None;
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
            }
            Err(error) => return Err(error),
        }
        let at = presenter.acquired.unwrap_or_else(Instant::now);
        if proxy.send_event(EventLoopMessage::Presented(at)).is_err() {
            break;
        }
    }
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
        if !self.hidden {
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
                self.error = Some(RunError::StockPlayer(format!(
                    "simulation queue closed: {error}"
                )));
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
                            presentation(make, given, frames, &newest, &proxy)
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
                        let result = run_worker(|| simulation(make, requests, render, &made, &proxy));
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
                if matches!(other, WindowEvent::Focused(_)) {
                    self.commands.settle_pointer(window);
                }
                let time = self.start.elapsed().as_secs_f64();
                let routed = crate::keys::route_input(
                    &other,
                    window.scale_factor() as f32,
                    &mut self.input,
                    time,
                );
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
