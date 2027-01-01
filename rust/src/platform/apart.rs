//! A game on a thread of its own, beside the one of its window.
//!
//! The window's thread only passes on what happens to the window. So the window answers at once while the game loads a scene or
//! has a slow tick, and the game goes on while somebody drags the window or changes its size, for which Windows keeps that thread.
//!
//! - The game's thread runs the same [`Host`] as every other program. What [`Host`] wants of the event loop goes through a
//!   [`WindowLoop`], which hands it to the window's thread.
//! - The window's thread never waits for the game. The game may wait for the window, as it does when it makes one.
//! - The renderer has a third thread, see [`ahead`](super::ahead).
//!
//! On macOS a window may only be touched by its own thread, so the player has a host of another kind there, `stock_player`.

use std::cell::Cell;
use std::sync::LazyLock;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

use super::*;

/// As much as the main thread of a program has, see `build.rs`. Only addresses, memory is taken where the stack is used.
const STACK: usize = 8 << 20;

/// How many threads the player gives a game. With 1 it runs everything in the event loop, 2 gives the game a thread beside the one of
/// its window, and 3 the renderer one too. `HORIZON_THREADS` sets it. The default stays at 1 pending the desktop sample measurements.
pub fn game_threads() -> u32 {
    static THREADS: LazyLock<u32> = LazyLock::new(|| {
        let set = std::env::var("HORIZON_THREADS").ok().and_then(|text| text.trim().parse().ok());
        set.filter(|threads| (1..=3).contains(threads)).unwrap_or(1)
    });
    *THREADS
}

/// What the window's thread passes on to the game's.
pub(super) enum Arrived {
    Resumed,
    Window(WindowId, WindowEvent),
    Motion(DeviceEvent, #[cfg(feature = "nanite")] u64),
    /// Not from the window, but from a thread that works for the host.
    Host(HostEvent),
}

/// What the game's thread wants of the window's.
enum ToWindow {
    Errand(Box<dyn FnOnce(&ActiveEventLoop) + Send>),
    /// The game's thread is at its end.
    Ended,
}

#[derive(Clone)]
pub(super) struct SurfaceOwner(EventLoopProxy<ToWindow>);

impl SurfaceOwner {
    pub fn create(
        &self,
        instance: horizon_gpu::Instance,
        window: Arc<Window>,
    ) -> Result<horizon_gpu::Surface<'static>, RunError> {
        // winit exposes the window handle on its owning thread. Passing the
        // Arc to wgpu also keeps the native window alive for the surface.
        let (give, given) = mpsc::sync_channel(1);
        self.0
            .send_event(ToWindow::Errand(Box::new(move |_| {
                let _ = give.send(instance.create_surface(window));
            })))
            .map_err(|_| RunError::StockPlayer("the window thread has stopped".into()))?;
        Ok(given
            .recv()
            .map_err(|_| RunError::StockPlayer("the window thread has stopped".into()))??)
    }
}

/// The event loop as the game's thread sees it.
pub(super) struct Line {
    window: EventLoopProxy<ToWindow>,
    flow: Cell<ControlFlow>,
    exits: Cell<bool>,
}

impl Line {
    pub fn surface_owner(&self) -> SurfaceOwner {
        SurfaceOwner(self.window.clone())
    }

    pub fn exit(&self) {
        self.exits.set(true);
    }

    pub fn set_control_flow(&self, flow: ControlFlow) {
        self.flow.set(flow);
    }

    /// Runs `errand` on the window's thread and waits for what it gives.
    pub fn ask<R: Send + 'static>(&self, errand: impl FnOnce(&ActiveEventLoop) -> R + Send + 'static) -> R {
        let (give, given) = mpsc::sync_channel(1);
        let _ = self.window.send_event(ToWindow::Errand(Box::new(move |events| drop(give.send(errand(events))))));
        given.recv().expect("the window's thread ends after the game's")
    }

    /// The next thing that has happened. `None` if the time that the host wanted to wait is over before.
    fn next(&self, come: &Receiver<Arrived>) -> Result<Option<Arrived>, Closed> {
        match self.flow.get() {
            ControlFlow::Poll => now(come),
            ControlFlow::Wait => come.recv().map(Some).map_err(|_| Closed),
            ControlFlow::WaitUntil(at) => wait_until(come, at),
        }
    }
}

/// The window's thread has ended.
#[derive(Debug, PartialEq)]
struct Closed;

fn now<T>(come: &Receiver<T>) -> Result<Option<T>, Closed> {
    match come.try_recv() {
        Ok(arrived) => Ok(Some(arrived)),
        Err(TryRecvError::Empty) => Ok(None),
        Err(TryRecvError::Disconnected) => Err(Closed),
    }
}

/// Waiting for a channel on Windows ends up to 16 ms late, which would spoil the pace of a game with a limited frame rate. Only a
/// sleep is exact there, so the end of the wait is slept in short pieces.
fn wait_until<T>(come: &Receiver<T>, at: Instant) -> Result<Option<T>, Closed> {
    const LATE: Duration = if cfg!(windows) { Duration::from_millis(17) } else { Duration::ZERO };
    const PIECE: Duration = Duration::from_millis(1);
    loop {
        if let Some(arrived) = now(come)? {
            return Ok(Some(arrived));
        }
        let left = at.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        if left <= LATE {
            std::thread::sleep(left.min(PIECE));
            continue;
        }
        match come.recv_timeout(left - LATE) {
            Ok(arrived) => return Ok(Some(arrived)),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Closed),
        }
    }
}

/// The window's thread.
struct Relay(Sender<Arrived>, #[cfg(feature = "nanite")] crate::video::Motion);

impl Relay {
    fn pass_on(&self, arrived: Arrived) {
        // Nobody listens any more while the game's thread ends.
        let _ = self.0.send(arrived);
    }
}

impl ApplicationHandler<ToWindow> for Relay {
    fn resumed(&mut self, _: &ActiveEventLoop) {
        self.pass_on(Arrived::Resumed);
    }

    fn user_event(&mut self, events: &ActiveEventLoop, message: ToWindow) {
        match message {
            ToWindow::Errand(errand) => errand(events),
            ToWindow::Ended => events.exit(),
        }
    }

    fn window_event(&mut self, _: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        self.pass_on(Arrived::Window(id, event));
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta: (_x, _y) } = event {
            #[cfg(feature = "nanite")]
            let at = self.1.add(_x, _y);
            self.pass_on(Arrived::Motion(event, #[cfg(feature = "nanite")] at));
        }
    }
}

/// Tells the window's thread that the game's has ended, also after a panic, or the program would never end.
struct AtTheEnd(EventLoopProxy<ToWindow>);

impl Drop for AtTheEnd {
    fn drop(&mut self) {
        let _ = self.0.send_event(ToWindow::Ended);
    }
}

/// The thread that a game was given by [`on_game_thread`].
pub struct GameThread {
    window: EventLoopProxy<ToWindow>,
    tell: Sender<Arrived>,
    come: Receiver<Arrived>,
    #[cfg(feature = "nanite")]
    motion: crate::video::Motion,
}

impl GameThread {
    /// [`GameEngine::run`] with the window on the program's first thread and the renderer on a third one.
    pub fn run<S: Scene>(self, engine: GameEngine, scene: S) -> Result<(), RunError> {
        let Self { window, tell, come, #[cfg(feature = "nanite")] motion } = self;
        #[cfg(feature = "nanite")]
        let engine = {
            let mut engine = engine;
            engine.resources.insert(motion);
            engine
        };
        let line = Line { window, flow: Cell::new(ControlFlow::Wait), exits: Cell::new(false) };
        let events = WindowLoop(Reached::Apart(&line));
        let mut host = engine.host(HostProxy::Game(tell), scene);
        host.apart = Some(Cell::new(false));
        // As winit goes about it: first everything that has happened, then a frame if one was asked for, then the idle work.
        while !line.exits.get() {
            let Ok(first) = line.next(&come) else { break };
            for arrived in first.into_iter().chain(come.try_iter()) {
                host.arrived(&events, arrived);
            }
            if host.takes_paint()
                && let Some(window) = host.window.as_ref().map(|window| window.id())
            {
                host.window_event(&events, window, WindowEvent::RedrawRequested);
            }
            if line.exits.get() {
                break;
            }
            host.about_to_wait(&events);
            if host.wants_paint() {
                line.set_control_flow(ControlFlow::Poll);
            }
        }
        host.exiting();
        host.error.take().map_or(Ok(()), Err)
    }
}

impl<S: Scene> Host<S> {
    fn wants_paint(&self) -> bool {
        self.apart.as_ref().is_some_and(Cell::get)
    }

    fn takes_paint(&self) -> bool {
        self.apart.as_ref().is_some_and(Cell::take)
    }

    fn arrived(&mut self, events: &WindowLoop<'_>, arrived: Arrived) {
        match arrived {
            Arrived::Resumed => self.resumed(events),
            // The system wants the window drawn again. One frame is enough for that and for whatever else asked for one.
            Arrived::Window(id, WindowEvent::RedrawRequested) if self.window.as_ref().is_some_and(|window| window.id() == id) => {
                self.redraw();
            }
            Arrived::Window(id, event) => self.window_event(events, id, event),
            #[cfg(feature = "nanite")]
            Arrived::Motion(event, at) => {
                if let Some(motion) = self.engine.resources.get_mut::<crate::video::Motion>() {
                    motion.consumed(at);
                }
                self.device_event(event);
            }
            #[cfg(not(feature = "nanite"))]
            Arrived::Motion(event) => self.device_event(event),
            Arrived::Host(event) => self.user_event(events, event),
        }
    }
}

/// Runs `game` on a thread of its own and gives what it returned. The calling thread, which has to be the first one of the program,
/// belongs to the window until then.
///
/// The game is made on its thread, as an engine and a scene don't go from one thread to another:
///
/// ```no_run
/// # use horizon::{EngineConfig, GameEngine, RunError, Scene};
/// # struct Level;
/// # impl Scene for Level {}
/// fn main() -> Result<(), RunError> {
///     horizon::on_game_thread(|thread| {
///         let engine = GameEngine::new(EngineConfig::new("Game", 1280, 720));
///         thread.run(engine, Level)
///     })?
/// }
/// ```
pub fn on_game_thread<T: Send + 'static>(game: impl FnOnce(GameThread) -> T + Send + 'static) -> Result<T, RunError> {
    let events = event_loop::<ToWindow>()?;
    events.set_control_flow(ControlFlow::Wait);
    let (tell, come) = mpsc::channel();
    #[cfg(feature = "nanite")]
    let motion = crate::video::Motion::default();
    let (thread, end) = (GameThread { window: events.create_proxy(), tell: tell.clone(), come,
        #[cfg(feature = "nanite")]
        motion: motion.clone(),
    }, AtTheEnd(events.create_proxy()));
    let game = std::thread::Builder::new()
        .name("horizon-simulation".into())
        .stack_size(STACK)
        .spawn(move || {
            let _end = end;
            game(thread)
        })
        .map_err(|error| RunError::StockPlayer(format!("can't start the game's thread: {error}")))?;
    let mut relay = Relay(tell, #[cfg(feature = "nanite")] motion);
    let ended = events.run_app(&mut relay);
    // The game may still wait for an event if the display has gone.
    drop(relay);
    let given = game.join().unwrap_or_else(|fault| std::panic::resume_unwind(fault));
    ended?;
    Ok(given)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_ends_at_its_time_or_with_what_comes_before() {
        let (tell, come) = mpsc::channel();
        for ms in [0, 3, 25] {
            let began = Instant::now();
            assert_eq!(wait_until(&come, began + Duration::from_millis(ms)), Ok(None));
            assert!(began.elapsed() >= Duration::from_millis(ms), "it ended {:?} after the start, not {ms} ms", began.elapsed());
        }
        let far = Instant::now() + Duration::from_secs(60);
        tell.send(1).unwrap();
        assert_eq!(wait_until(&come, far), Ok(Some(1)));
        let later = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            tell.send(2).unwrap();
        });
        assert_eq!(wait_until(&come, far), Ok(Some(2)));
        later.join().unwrap();
        assert_eq!(wait_until(&come, far), Err(Closed), "nobody is left who could send");
        assert!(Instant::now() < far);
    }

    fn here() -> String {
        std::thread::current().name().unwrap_or_default().to_owned()
    }

    enum Step {
        Start,
        Capturing(Receiver<()>),
        Resizing,
        Detaching(u64),
        Reattaching(u64),
        Closing(Receiver<()>),
    }

    struct Short {
        step: Step,
        ends: Instant,
        tell: Sender<(&'static str, String)>,
    }

    impl Short {
        const RESIZED: [u32; 2] = [480, 240];

        fn capture(&self, ctx: &mut crate::SceneContext<'_>, label: &'static str) -> Receiver<()> {
            let (done, captured) = mpsc::channel();
            let tell = self.tell.clone();
            ctx.commands.captures.push(Sink::Pixels(Box::new(move |picture| {
                let size = picture.map(|picture| [picture.width, picture.height]);
                let _ = tell.send((label, format!("{size:?}")));
                let _ = done.send(());
            })));
            captured
        }
    }

    impl Scene for Short {
        fn update(&mut self, ctx: &mut crate::SceneContext<'_>, _: f32) {
            use crate::{SurfaceState, SurfaceStatus, WindowSize};

            assert!(Instant::now() < self.ends, "the window did not finish its capture and surface changes");
            let status = ctx.resources.get::<SurfaceStatus>();
            match &self.step {
                Step::Start => {
                    let _ = self.tell.send(("tick", here()));
                    self.step = Step::Capturing(self.capture(ctx, "first"));
                }
                Step::Capturing(captured) if captured.try_recv().is_ok() => {
                    ctx.commands.request_inner_size(WindowSize::Physical(Self::RESIZED));
                    self.step = Step::Resizing;
                }
                Step::Resizing if ctx.commands.window_size().physical == Self::RESIZED => {
                    self.step = Step::Detaching(ctx.commands.surface(SurfaceCommand::Detach));
                }
                Step::Detaching(request) if status.is_some_and(|status| status.last_request == *request) => {
                    let status = status.unwrap();
                    assert_eq!(status.error, None, "detaching the surface failed");
                    assert_eq!(status.state, SurfaceState::Detached);
                    self.step = Step::Reattaching(ctx.commands.surface(SurfaceCommand::Reattach));
                }
                Step::Reattaching(request) if status.is_some_and(|status| status.last_request == *request) => {
                    let status = status.unwrap();
                    assert_eq!(status.error, None, "reattaching the surface failed");
                    assert_eq!(status.state, SurfaceState::Attached);
                    assert_eq!(status.extent, Self::RESIZED);
                    self.step = Step::Closing(self.capture(ctx, "reattached"));
                }
                Step::Closing(captured) if captured.try_recv().is_ok() => ctx.commands.exit(),
                _ => {}
            }
            ctx.commands.request_frame();
        }
    }

    #[test]
    #[ignore = "needs a GPU and a desktop"]
    fn a_game_runs_beside_its_window_until_it_ends() {
        let (tell, told) = mpsc::channel();
        let start = move || {
            let mut config = crate::EngineConfig::new("Horizon game thread test", 320, 180);
            config.window.visible = test_level() == Some(WindowLevel::AlwaysOnBottom);
            config.window.vsync = false;
            (GameEngine::new(config), Short { step: Step::Start, ends: Instant::now() + Duration::from_secs(45), tell })
        };
        let expected_thread = if game_threads() == 1 {
            let (engine, scene) = start();
            engine.run(scene).unwrap();
            here()
        } else {
            on_game_thread(move |thread| {
                let line = thread.window.clone();
                let (give, given) = mpsc::channel();
                let _ = line.send_event(ToWindow::Errand(Box::new(move |_| drop(give.send(here())))));
                let window = given.recv_timeout(Duration::from_secs(5)).expect("the window's thread answers");
                assert_ne!(window, here());
                let (engine, scene) = start();
                thread.run(engine, scene).map_err(|error| error.to_string())
            }).unwrap().unwrap();
            "horizon-simulation".to_owned()
        };
        let told: Vec<_> = told.iter().collect();
        assert_eq!(told, [
            ("tick", expected_thread),
            ("first", "Ok([320, 180])".to_owned()),
            ("reattached", "Ok([480, 240])".to_owned()),
        ]);
    }
}
