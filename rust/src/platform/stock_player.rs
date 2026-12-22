//! Desktop stock-player host with one frame in flight across the three owners.
//! The event loop owns AppKit and input, the simulation worker owns GameEngine and
//! World, and the presentation worker consumes completed frame recordings.
use std::{
    sync::mpsc::{self, Receiver, SyncSender},
    thread::{self, JoinHandle},
};

use horizon_input::{Event, InputEvent, InputState};

use super::*;

enum EventLoopMessage {
    Wake,
    Ready,
    Window(WindowUpdate),
    Presented,
    Done(Result<(), RunError>),
}

struct Tick {
    input: Vec<Event>,
    extent: [u32; 2],
    scale: f32,
    elapsed: f32,
    close: bool,
    drawable: bool,
    window_status: crate::WindowSizeStatus,
}

struct Recorded {
    frame: Frame,
    extent: [u32; 2],
}

#[derive(Default)]
struct WindowUpdate {
    size_request: Option<(u64, crate::WindowSize)>,
    title: Option<String>,
    cursor: Option<winit::window::CursorIcon>,
    ime: Option<bool>,
    ime_area: Option<(horizon_core::Rect, horizon_core::Rect)>,
    copy: Option<String>,
}

impl WindowUpdate {
    fn take(commands: &mut SceneCommands) -> Self {
        Self {
            size_request: commands.size_request.take(),
            title: commands.title.take(),
            cursor: commands.cursor.take(),
            ime: commands.ime.take(),
            ime_area: commands.ime_cursor_area.take(),
            copy: commands.copy.take(),
        }
    }

    fn apply(self, commands: &mut SceneCommands, window: &Window, clipboard: &mut Clipboard) {
        commands.size_request = self.size_request;
        commands.title = self.title;
        commands.cursor = self.cursor;
        commands.ime = self.ime;
        commands.ime_cursor_area = self.ime_area;
        commands.copy = self.copy;
        let _ = apply_window_commands(window, commands, clipboard);
    }
}

fn simulation(
    make: impl FnOnce([u32; 2], f32) -> Result<GameEngine, String>,
    ticks: Receiver<Tick>,
    render: SyncSender<Recorded>,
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
    for tick in std::iter::once(first).chain(ticks) {
        engine.resize(tick.extent, tick.scale);
        engine.scenes.commands.window_status = tick.window_status;
        for event in tick.input {
            engine.input.push_at(event.time, event.event);
        }
        if tick.close && engine.close_requested() {
            break;
        }
        let frame = engine.tick(tick.elapsed);
        let recorded = tick.drawable.then(|| {
            let mut copy = frame.hold();
            copy.dt = frame.dt;
            Recorded {
                frame: copy,
                extent: tick.extent,
            }
        });
        engine.process_close_request();
        if engine.exiting() {
            break;
        }
        let change = WindowUpdate::take(&mut engine.scenes.commands);
        if proxy.send_event(EventLoopMessage::Window(change)).is_err() {
            break;
        }
        if let Some(recorded) = recorded {
            if render.send(recorded).is_err() {
                break;
            }
        } else if proxy.send_event(EventLoopMessage::Presented).is_err() {
            break;
        }
    }
    engine.finish_scenes();
    Ok(())
}

fn presentation(
    mut presenter: Presenter,
    frames: Receiver<Recorded>,
    proxy: &EventLoopProxy<EventLoopMessage>,
) -> Result<(), RunError> {
    while let Ok(recorded) = frames.recv() {
        if presenter.size() != recorded.extent {
            presenter.resize(recorded.extent);
        }
        presenter.present(&recorded.frame)?;
        if proxy.send_event(EventLoopMessage::Presented).is_err() {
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
    simulation: Option<JoinHandle<()>>,
    presentation: Option<JoinHandle<()>>,
    input: InputState,
    events: Vec<Event>,
    start: Instant,
    last: Option<Instant>,
    waiting: bool,
    ready: bool,
    hidden: bool,
    pending_wake: bool,
    close: bool,
    clipboard: Clipboard,
    commands: SceneCommands,
    error: Option<RunError>,
}

impl<F> Host<F> {
    fn request(&self) {
        if self.ready
            && !self.waiting
            && let Some(window) = &self.window
        {
            window.request_redraw();
        }
    }

    fn tick(&mut self, events: &ActiveEventLoop) {
        let Some(window) = &self.window else { return };
        let Some(ticks) = &self.ticks else { return };
        if self.waiting || !self.ready {
            return;
        }
        let size = window.inner_size();
        let scale = window.scale_factor();
        self.commands.observe_size([size.width, size.height], scale);
        let now = Instant::now();
        let elapsed = self
            .last
            .replace(now)
            .map_or(0.0, |last| (now - last).as_secs_f32());
        let drawable = !self.hidden && size.width > 0 && size.height > 0;
        let tick = Tick {
            input: std::mem::take(&mut self.events),
            extent: [size.width, size.height],
            scale: scale as f32,
            elapsed: if drawable { elapsed } else { 0.0 },
            close: std::mem::take(&mut self.close),
            drawable,
            window_status: self.commands.window_status,
        };
        self.pending_wake = false;
        match ticks.try_send(tick) {
            Ok(()) => self.waiting = true,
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
            // AppKit surface creation needs the event-loop thread. The device and
            // its pipeline are created and used on the presentation thread.
            let instance = GraphicsDevice::instance();
            let surface = instance.create_surface(window.clone())?;
            let render_window = window.clone();
            let vsync = self.config.vsync;
            let (render, frames) = mpsc::sync_channel(1);
            let (ticks, requests) = mpsc::sync_channel(1);
            let proxy = self.proxy.clone();
            self.presentation = Some(
                thread::Builder::new()
                    .name("horizon-render".into())
                    .spawn(move || {
                        let result = run_worker(|| {
                            let presenter = pollster::block_on(Presenter::create_for_surface(
                                instance,
                                surface,
                                render_window,
                                vsync,
                                Presenter::diagnostics_enabled(),
                                None,
                            ))?;
                            if proxy.send_event(EventLoopMessage::Ready).is_ok() {
                                presentation(presenter, frames, &proxy)
                            } else {
                                Ok(())
                            }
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
                        let result = run_worker(|| simulation(make, requests, render, &proxy));
                        let _ = proxy.send_event(EventLoopMessage::Done(result));
                    })
                    .map_err(|error| RunError::StockPlayer(error.to_string()))?,
            );
            self.window = Some(window);
            self.ticks = Some(ticks);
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
            EventLoopMessage::Window(change) => {
                if let Some(window) = &self.window {
                    change.apply(&mut self.commands, window, &mut self.clipboard);
                }
            }
            EventLoopMessage::Presented => {
                self.waiting = false;
                if self.hidden {
                    if self.close || self.pending_wake || !self.events.is_empty() {
                        self.tick(events);
                    }
                } else {
                    self.request();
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
                self.request();
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.last = None;
                self.input.reset_pointer_origin();
                self.request();
            }
            other => {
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
pub fn run_stock_player(
    config: WindowConfig,
    make: impl FnOnce([u32; 2], f32) -> Result<GameEngine, String> + Send + 'static,
) -> Result<(), RunError> {
    let event_loop = EventLoop::<EventLoopMessage>::with_user_event().build()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut host = Host {
        config,
        make: Some(make),
        proxy: event_loop.create_proxy(),
        window: None,
        ticks: None,
        simulation: None,
        presentation: None,
        input: InputState::default(),
        events: Vec::new(),
        start: Instant::now(),
        last: None,
        waiting: false,
        ready: false,
        hidden: false,
        pending_wake: false,
        close: false,
        clipboard: Clipboard::new(),
        commands: SceneCommands::default(),
        error: None,
    };
    let result = event_loop.run_app(&mut host);
    host.ticks.take();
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
