//! What the window's thread and the simulation's thread of a [stock player](super::stock_player) tell each other.
use super::*;
use crate::input::{Event, InputState};

/// What the simulation needs of the window for one tick.
#[cfg_attr(not(target_os = "macos"), allow(dead_code, reason = "the tests read only a part of it"))]
pub(super) struct Tick {
    pub input: Vec<Event>,
    #[cfg(feature = "nanite")]
    pub motion: crate::video::Motion,
    pub extent: [u32; 2],
    pub scale: f32,
    pub elapsed: f32,
    pub close: bool,
    pub drawable: bool,
    /// The window is minimized or something covers all of it.
    pub hidden: bool,
    pub window_status: crate::WindowSizeStatus,
    pub has_pointer: bool,
    pub is_fullscreen: bool,
}

/// The simulation's end.
#[derive(Default)]
pub(super) struct Arrivals {
    was_hidden: bool,
}

impl Arrivals {
    /// Hands `tick` to the engine. `pads` puts what the gamepads do behind the other input, and runs their motors.
    pub fn take_in(&mut self, engine: &mut GameEngine, tick: &mut Tick, pads: impl FnOnce(&mut InputState)) {
        engine.resize(tick.extent, tick.scale);
        #[cfg(feature = "nanite")]
        engine.resources.insert(tick.motion.clone());
        engine.scenes.commands.window_status = tick.window_status;
        engine.scenes.commands.has_pointer = tick.has_pointer;
        engine.scenes.commands.is_fullscreen = tick.is_fullscreen;
        for event in tick.input.drain(..) {
            engine.input.push_at(event.time, event.event);
        }
        pads(&mut engine.input);
        if std::mem::replace(&mut self.was_hidden, tick.hidden) != tick.hidden {
            crate::sound::on_host_hidden(engine, tick.hidden);
        }
    }
}

/// The pictures that were asked for in a tick. Without a frame there are none, and whoever asked is told.
pub(super) fn pictures(engine: &mut GameEngine, drawable: bool) -> Vec<Sink> {
    let asked = std::mem::take(&mut engine.scenes.commands.captures);
    if drawable {
        return asked;
    }
    Readbacks::refuse(asked, || crate::CaptureError::Readback("the window is covered or minimized".into()));
    Vec::new()
}

/// What a tick asks of the window.
#[derive(Default)]
pub(super) struct WindowUpdate {
    size_request: Option<(u64, crate::WindowSize)>,
    title: Option<String>,
    fullscreen: Option<bool>,
    minimized: Option<bool>,
    maximized: Option<bool>,
    toggle_maximized: bool,
    cursor: Option<winit::window::CursorIcon>,
    ime: Option<bool>,
    ime_area: Option<(horizon_core::Rect, horizon_core::Rect)>,
    copy: Option<String>,
    grab: Option<bool>,
}

impl WindowUpdate {
    pub fn take(commands: &mut SceneCommands) -> Self {
        Self {
            size_request: commands.size_request.take(),
            title: commands.title.take(),
            fullscreen: commands.fullscreen.take(),
            minimized: commands.minimized.take(),
            maximized: commands.maximized.take(),
            toggle_maximized: std::mem::take(&mut commands.toggle_maximized),
            cursor: commands.cursor.take(),
            ime: commands.ime.take(),
            ime_area: commands.ime_cursor_area.take(),
            copy: commands.copy.take(),
            grab: commands.grab.take(),
        }
    }

    /// Puts it in front of the window, for [`apply_window_commands`].
    pub fn put(self, commands: &mut SceneCommands) {
        let Self {
            size_request,
            title,
            fullscreen,
            minimized,
            maximized,
            toggle_maximized,
            cursor,
            ime,
            ime_area,
            copy,
            grab,
        } = self;
        commands.size_request = size_request;
        commands.title = title;
        commands.fullscreen = fullscreen;
        commands.minimized = minimized;
        commands.maximized = maximized;
        commands.toggle_maximized = toggle_maximized;
        commands.cursor = cursor;
        commands.ime = ime;
        commands.ime_cursor_area = ime_area;
        commands.copy = copy;
        commands.grab = grab;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{GamepadInput, GamepadSnapshot, InputEvent};

    struct Empty;
    impl Scene for Empty {}

    fn running() -> GameEngine {
        let mut engine = GameEngine::new(Default::default());
        engine.start(Empty);
        engine
    }

    fn tick(hidden: bool) -> Tick {
        Tick {
            input: Vec::new(),
            #[cfg(feature = "nanite")]
            motion: Default::default(),
            extent: [640, 400],
            scale: 1.,
            elapsed: 0.,
            close: false,
            drawable: !hidden,
            hidden,
            window_status: Default::default(),
            has_pointer: false,
            is_fullscreen: false,
        }
    }

    /// Takes over what a game asked for and returns what the window finds.
    fn sent(ask: impl FnOnce(&mut SceneCommands)) -> SceneCommands {
        let (mut game, mut window) = (SceneCommands::default(), SceneCommands::default());
        ask(&mut game);
        WindowUpdate::take(&mut game).put(&mut window);
        let left = WindowUpdate::take(&mut game);
        assert!(left.fullscreen.is_none() && left.minimized.is_none() && left.maximized.is_none(), "it is sent once");
        assert!(!left.toggle_maximized, "it is sent once");
        window
    }

    #[test]
    fn full_screen_minimize_and_maximize_reach_the_window() {
        for on in [true, false] {
            assert_eq!(sent(|game| game.set_fullscreen(on)).fullscreen, Some(on));
            assert_eq!(sent(|game| game.set_minimized(on)).minimized, Some(on));
            assert_eq!(sent(|game| game.set_maximized(on)).maximized, Some(on));
        }
        assert!(sent(SceneCommands::toggle_maximized).toggle_maximized);
        let window = sent(|_| {});
        assert_eq!([window.fullscreen, window.minimized, window.maximized], [None; 3], "nobody asked");
        assert!(!window.toggle_maximized, "nobody asked");
    }

    #[test]
    fn a_gamepad_reaches_the_game_and_its_rumble_the_gamepad() {
        const PAD: u64 = 7;
        let press = |input: &mut InputState| {
            input.push(InputEvent::GamepadConnected { id: PAD, name: "Pad".into() });
            let mut state = GamepadSnapshot::default();
            state.hold(GamepadInput::A);
            input.push(InputEvent::GamepadState { id: PAD, state });
        };
        let (mut engine, mut arrivals) = (running(), Arrivals::default());
        arrivals.take_in(&mut engine, &mut tick(false), press);
        let held = engine.input.gamepads.by_id_mut(PAD).map(|pad| pad.is_down(GamepadInput::A));
        assert_eq!(held, Some(true), "the game sees the button in the tick that comes now");

        engine.scenes.commands.rumble(0.5, 2.);
        engine.tick(0.);
        let mut runs = 0.;
        arrivals.take_in(&mut engine, &mut tick(false), |input| {
            runs = input.gamepads.by_id_mut(PAD).expect("it is still there").vibration_remaining();
        });
        assert!(runs > 1., "whoever runs the motors finds {runs} seconds to go");
    }

    #[cfg(feature = "audio")]
    #[test]
    fn sound_pauses_while_the_window_is_hidden() {
        let (mut engine, mut arrivals) = (running(), Arrivals::default());
        crate::sound::install_offline(&mut engine, 48_000);
        let mut after = |hidden| {
            arrivals.take_in(&mut engine, &mut tick(hidden), |_| {});
            engine.resources.get::<crate::sound::AudioSystem>().expect("it was installed").is_paused()
        };
        assert_eq!([false, true, true, false].map(&mut after), [false, true, true, false]);
    }

    #[test]
    fn a_picture_goes_with_its_frame_and_is_refused_without_one() {
        let mut engine = running();
        let (tell, told) = std::sync::mpsc::channel();
        for drawable in [true, false] {
            let tell = tell.clone();
            engine.scenes.commands.captures.push(Sink::Pixels(Box::new(move |picture| {
                let _ = tell.send(picture.is_err());
            })));
            assert_eq!(pictures(&mut engine, drawable).len(), usize::from(drawable));
            assert!(engine.scenes.commands.captures.is_empty());
        }
        assert_eq!(told.try_iter().collect::<Vec<_>>(), [true], "only the one without a frame is answered here");
    }
}
