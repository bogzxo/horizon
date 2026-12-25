//! Keyboard, mouse and gamepad from live `horizon_input::InputState` into deterministic
//! per-tick [`TickInput`] frames consumed by HIDL v1 gameplay scripts.

use std::collections::HashSet;

use glam::Vec2;
use hidl_compiler::{
    gameplay::schema::{KEYS, MOUSE, PAD},
    packages::{self, Action, Button},
};
use horizon_core::Rect;
use horizon_input::{Gamepad, GamepadInput, InputState, Key, MouseButton};

use super::{TickInput, host::buttons_of};

/// What a gamepad's stick held all the way adds to `look_x` and `look_y` in a second, in pixels of the mouse.
const STICK_LOOK: f32 = 1500.0;

/// The `actions` of a `project.hor`, each as it stands there with its keys: `map: [M, Tab]`.
pub fn parse_manifest_actions(manifest_text: &str) -> Vec<String> {
    packages::actions(manifest_text).iter().map(Action::to_string).collect()
}

/// Something a player holds down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Held {
    Key(Key),
    Mouse(MouseButton),
    Pad(GamepadInput),
}

impl Held {
    /// What `project.hor` calls so. Every name the checker knows is one, see the test below.
    fn of(button: &Button) -> Option<Self> {
        Some(match button {
            Button::Key(name) => Self::Key(Key::parse(name)?),
            Button::Mouse(name) => Self::Mouse(match *name {
                "Left" => MouseButton::Left,
                "Right" => MouseButton::Right,
                "Middle" => MouseButton::Middle,
                "Button4" => MouseButton::Button4,
                "Button5" => MouseButton::Button5,
                _ => return None,
            }),
            Button::Pad(name) => Self::Pad(GamepadInput::parse(name)?),
        })
    }

    fn went_down(self, input: &InputState) -> bool {
        match self {
            Self::Key(key) => input.key(key).pressed,
            Self::Mouse(button) => input.button(button).pressed,
            Self::Pad(button) => input.gamepads.last_used().is_some_and(|pad| pad.was_pressed(button)),
        }
    }

    /// Whether it is down, and from 0 to 1 how far.
    fn state(self, input: &InputState) -> (bool, f32) {
        let whole = |down: bool| (down, f32::from(u8::from(down)));
        match self {
            Self::Key(key) => whole(input.key(key).down),
            Self::Mouse(button) => whole(input.button(button).down),
            Self::Pad(button) => match input.gamepads.last_used() {
                Some(pad) => (pad.is_down(button), pushed(pad, button)),
                None => (false, 0.0),
            },
        }
    }
}

/// How far a button, a trigger or one way of a stick is pushed.
fn pushed(pad: &Gamepad, button: GamepadInput) -> f32 {
    use GamepadInput::*;
    let state = &pad.state;
    let far = match button {
        LeftTrigger => state.left_trigger,
        RightTrigger => state.right_trigger,
        LeftStickUp => state.left_stick.y,
        LeftStickDown => -state.left_stick.y,
        LeftStickRight => state.left_stick.x,
        LeftStickLeft => -state.left_stick.x,
        RightStickUp => state.right_stick.y,
        RightStickDown => -state.right_stick.y,
        RightStickRight => state.right_stick.x,
        RightStickLeft => -state.right_stick.x,
        _ => f32::from(u8::from(pad.is_down(button))),
    };
    far.clamp(0.0, 1.0)
}

/// An action with what does it.
#[derive(Clone, Debug)]
struct Bound {
    name: String,
    minus: Vec<Held>,
    plus: Vec<Held>,
}

impl Bound {
    fn new(action: Action) -> Self {
        let held = |buttons: &[Button]| buttons.iter().filter_map(Held::of).collect();
        Self { minus: held(&action.minus), plus: held(&action.plus), name: action.name }
    }
    fn all(&self) -> impl Iterator<Item = Held> {
        self.minus.iter().chain(&self.plus).copied()
    }
}

/// Turns what the devices do from frame to frame into the input of each tick. A key that goes down is `pressed` in
/// exactly one tick: the next one, however many frames came before it and also when it is up again by then. Later
/// ticks, in the same frame too, only see it `held` for as long as it is down.
#[derive(Default)]
pub struct InputBinder {
    /// By name, as a replay has them.
    actions: Vec<Bound>,
    /// What the project wrote.
    own: Vec<Action>,
    /// What went down since the last tick.
    latched: HashSet<Held>,
    /// Whether the mouse or the stick went sideways and up or down in the last tick.
    looked: [bool; 2],
    /// How far the mouse went since the last tick, in pixels.
    look: Vec2,
    /// See [`leave_out`](Self::leave_out).
    left_out: HashSet<Held>,
    /// Whether the next button is for a script, and which one that was. See [`listen`](Self::listen).
    listens: bool,
    heard: Option<Button>,
    /// Where the pointer is in the picture, see [`point_in`](Self::point_in).
    pointer: Vec2,
}

impl InputBinder {
    /// The actions of the engine and those of the project, as [`parse_manifest_actions`] gives them. One that both
    /// have has the keys of the project.
    pub fn new(manifest_actions: Vec<String>) -> Self {
        Self::with(manifest_actions.iter().filter_map(|entry| packages::action(entry)).collect(), false)
    }

    fn with(own: Vec<Action>, is_3d: bool) -> Self {
        let of_the_engine = packages::engine_actions(is_3d).into_iter();
        let mut all: Vec<_> = of_the_engine.filter(|action| !own.iter().any(|own| own.name == action.name)).collect();
        all.extend(own.iter().cloned());
        // `input.pointer()` is there in 2D as well, where neither has a name of its own.
        for name in ["pointer_x", "pointer_y"] {
            if all.iter().all(|action| action.name != name) {
                all.push(Action { name: name.into(), minus: vec![], plus: vec![] });
            }
        }
        all.sort_by(|a, b| a.name.cmp(&b.name));
        Self { actions: all.into_iter().map(Bound::new).collect(), own, ..Self::default() }
    }

    /// For a 3D project, where W is the way forward and doesn't jump, and the mouse looks around.
    pub fn in_3d(self) -> Self {
        Self::with(self.own, true)
    }

    /// The same actions with nothing pressed yet, for another scene.
    pub fn anew(&self) -> Self {
        Self { actions: self.actions.clone(), own: self.own.clone(), ..Self::default() }
    }

    /// Gives the actions the buttons that [`GameplayHost::take_buttons`](super::GameplayHost::take_buttons) says.
    pub fn set_buttons(&mut self, buttons: &[(String, String)]) {
        for (name, list) in buttons {
            let (name, back) = name.strip_prefix('-').map_or((&name[..], false), |name| (name, true));
            if let Some(bound) = self.actions.iter_mut().find(|bound| bound.name == name) {
                let held = buttons_of(list).filter_map(|button| Held::of(&button)).collect();
                *(if back { &mut bound.minus } else { &mut bound.plus }) = held;
            }
        }
    }

    /// Whether a script waits for a button, which [`GameplayHost::wants_button`](super::GameplayHost::wants_button) says
    /// after each tick. The next one that goes down is for that script and does nothing else.
    pub fn listen(&mut self, on: bool) {
        self.listens = on;
    }

    pub fn listens(&self) -> bool {
        self.listens
    }

    fn hear(&mut self, input: &InputState) {
        let keys = KEYS.iter().map(|name| Button::Key(name));
        let all = keys.chain(MOUSE.iter().map(|name| Button::Mouse(name))).chain(PAD.iter().map(|name| Button::Pad(name)));
        for button in all {
            let Some(held) = Held::of(&button).filter(|held| held.went_down(input)) else { continue };
            self.latched.remove(&held);
            self.left_out.insert(held);
            self.heard.get_or_insert(button);
        }
    }

    /// Takes note of what went down in this frame, and adds up the way of the mouse. Call it exactly once per
    /// frame, before the frame's ticks, also in a frame without one.
    pub fn observe(&mut self, input: &InputState) {
        self.look += input.relative_motion;
        // One that was let go and pressed again in the same frame counts again.
        self.left_out.retain(|held| held.state(input).0 && !held.went_down(input));
        self.latched.extend(self.actions.iter().flat_map(Bound::all).filter(|held| held.went_down(input)));
        if self.listens {
            self.hear(input);
        }
    }

    /// Leaves out these keys, mouse buttons and buttons of a gamepad until they are let go, also the press that
    /// [`observe`](Self::observe) just saw. For whoever did something with them, such as a layout with a button that Space
    /// pressed, so that the same press doesn't do something else as well.
    pub fn leave_out(&mut self, keys: &[Key], buttons: &[MouseButton], pads: &[GamepadInput]) {
        let keys = keys.iter().copied().map(Held::Key);
        let pads = pads.iter().copied().map(Held::Pad);
        for held in keys.chain(buttons.iter().copied().map(Held::Mouse)).chain(pads) {
            self.latched.remove(&held);
            self.left_out.insert(held);
        }
    }

    /// Leaves out the way of the mouse since the last tick, while it moves about freely and not for the game.
    pub fn ignore_look(&mut self) {
        self.look = Vec2::ZERO;
    }

    /// Notes where the pointer is in the picture, for `pointer_x` and `pointer_y`: 0 is the middle, up is 1 at the upper
    /// edge, and to the right counts in the same unit. So whoever looks through a camera needs no size of a window, and a
    /// replay sees the same. `None` while the game holds the mouse, when it points to the middle.
    pub fn point_in(&mut self, view: Option<Rect>, input: &InputState) {
        let half = view.map_or(0.0, |view| view.height * 0.5);
        self.pointer = match view {
            Some(view) if half > 0.0 => {
                let off = input.mouse - Vec2::new(view.x + view.width * 0.5, view.y + half);
                Vec2::new(off.x, -off.y) / half
            }
            _ => Vec2::ZERO,
        };
    }

    /// The input of the next tick: what is held now, and what [`observe`](Self::observe) saw go down since the
    /// last tick.
    pub fn take_tick_input(&mut self, input: &InputState) -> TickInput {
        self.take_tick_input_for(input, 1.0 / 60.0)
    }

    /// [`take_tick_input`](Self::take_tick_input) for a tick of `dt` seconds, which is how long a gamepad's
    /// stick turned the view.
    pub fn take_tick_input_for(&mut self, input: &InputState, dt: f32) -> TickInput {
        let mut look = std::mem::take(&mut self.look);
        if let Some(pad) = input.gamepads.last_used() {
            // Up is up on a stick, and down the screen for a mouse.
            look += pad.state.right_stick * Vec2::new(1.0, -1.0) * STICK_LOOK * dt;
        }
        let looks = [look.x != 0.0, look.y != 0.0];
        let state = |held: Held| if self.left_out.contains(&held) { (false, 0.0) } else { held.state(input) };
        let mut tick = TickInput { button: self.heard.take().map(|button| button.to_string()), ..TickInput::default() };
        for action in &self.actions {
            let (axis, held, pressed) = match action.name.as_str() {
                "look_x" => (look.x, looks[0], looks[0] && !self.looked[0]),
                "look_y" => (look.y, looks[1], looks[1] && !self.looked[1]),
                "pointer_x" => (self.pointer.x, false, false),
                "pointer_y" => (self.pointer.y, false, false),
                _ => {
                    let far = |all: &[Held]| all.iter().map(|&held| state(held).1).fold(0.0, f32::max);
                    let axis = far(&action.plus) - far(&action.minus);
                    let held = match action.minus.is_empty() {
                        true => action.plus.iter().any(|&held| state(held).0),
                        false => axis != 0.0,
                    };
                    (axis, held, action.all().any(|held| self.latched.contains(&held)))
                }
            };
            tick.actions.push((action.name.clone(), axis, held, pressed));
        }
        self.latched.clear();
        self.looked = looks;
        tick
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_input::{GamepadSnapshot, InputEvent};

    fn action(tick: &TickInput, name: &str) -> (f32, bool, bool) {
        let (_, axis, held, pressed) = tick.actions.iter().find(|(a, ..)| a == name).expect("action present");
        (*axis, *held, *pressed)
    }

    #[test]
    fn the_mouse_looks_around_in_3d() {
        let mut binder = InputBinder::new(Vec::new()).in_3d();
        let mut input = InputState::default();
        // Two frames before the first tick, and none before the second.
        for step in [Vec2::new(3.0, -1.0), Vec2::new(4.5, 0.0)] {
            input.relative_motion = step;
            binder.observe(&input);
        }
        input.push(InputEvent::key(Key::W, true));
        input.push(InputEvent::key(Key::ShiftLeft, true));
        input.relative_motion = Vec2::ZERO;
        binder.observe(&input);
        let tick = binder.take_tick_input(&input);
        assert_eq!(action(&tick, "look_x").0, 7.5);
        assert_eq!(action(&tick, "look_y").0, -1.0);
        assert_eq!(action(&tick, "move_y").0, 1.0);
        assert_eq!(action(&tick, "sprint"), (1.0, true, true));
        assert!(!action(&tick, "jump").1, "W walks in 3D");
        let tick = binder.take_tick_input(&input);
        assert_eq!((action(&tick, "look_x").0, action(&tick, "sprint").2), (0.0, false));
    }

    #[test]
    fn the_pointer_counts_from_the_middle_of_the_picture() {
        for mut binder in [InputBinder::new(Vec::new()), InputBinder::default().in_3d()] {
            let mut input = InputState::default();
            input.mouse = Vec2::new(1100.0, 100.0);
            // A picture of 1600 by 800 that begins at 100, 100.
            let view = Rect::new(100.0, 100.0, 1600.0, 800.0);
            binder.point_in(Some(view), &input);
            let tick = binder.take_tick_input(&input);
            assert_eq!([action(&tick, "pointer_x").0, action(&tick, "pointer_y").0], [0.5, 1.0]);
            input.mouse = Vec2::new(100.0, 900.0);
            binder.point_in(Some(view), &input);
            let tick = binder.take_tick_input(&input);
            assert_eq!([action(&tick, "pointer_x").0, action(&tick, "pointer_y").0], [-2.0, -1.0]);
            binder.point_in(None, &input);
            assert_eq!(action(&binder.take_tick_input(&input), "pointer_x"), (0.0, false, false));
        }
    }

    #[test]
    fn a_gamepad_that_works_a_menu_does_not_walk_as_well() {
        let mut binder = InputBinder::new(Vec::new());
        let mut input = InputState::default();
        input.push(InputEvent::GamepadConnected { id: 1, name: "pad".into() });
        let mut tick = |held: &[GamepadInput], left_out: &[GamepadInput]| {
            input.end_frame();
            input.push(InputEvent::GamepadState { id: 1, state: GamepadSnapshot::holding(held) });
            binder.observe(&input);
            binder.leave_out(&[], &[], left_out);
            let tick = binder.take_tick_input(&input);
            (action(&tick, "move_x").0, action(&tick, "jump").2)
        };
        use GamepadInput::{A, LeftStickRight};
        let both = [A, LeftStickRight];
        assert_eq!(tick(&both, &both), (0.0, false));
        assert_eq!(tick(&both, &[]), (0.0, false), "still held as the menu goes");
        assert_eq!(tick(&[], &[]), (0.0, false));
        assert_eq!(tick(&both, &[]), (1.0, true));
    }

    #[test]
    fn an_escape_that_gave_the_mouse_back_does_nothing_else() {
        let mut binder = InputBinder::new(vec!["quit: [Escape]".into()]);
        let mut input = InputState::default();
        let press = |input: &mut InputState, down| {
            input.end_frame();
            input.push(InputEvent::key(Key::Escape, down));
        };
        press(&mut input, true);
        binder.observe(&input);
        binder.leave_out(&[Key::Escape], &[], &[]);
        assert_eq!(action(&binder.take_tick_input(&input), "quit"), (0.0, false, false));
        // Still down some frames later.
        input.end_frame();
        binder.observe(&input);
        assert_eq!(action(&binder.take_tick_input(&input), "quit"), (0.0, false, false));
        press(&mut input, false);
        binder.observe(&input);
        press(&mut input, true);
        binder.observe(&input);
        assert_eq!(action(&binder.take_tick_input(&input), "quit"), (1.0, true, true));
    }

    #[test]
    fn the_button_a_script_waits_for_does_nothing_else() {
        let mut binder = InputBinder::new(Vec::new());
        let mut input = InputState::default();
        let mut tick = |binder: &mut InputBinder, events: &[InputEvent]| {
            events.iter().for_each(|event| input.push(event.clone()));
            binder.observe(&input);
            let tick = binder.take_tick_input(&input);
            input.end_frame();
            (tick.button.clone(), action(&tick, "jump"))
        };
        let (down, up) = (InputEvent::key(Key::Space, true), InputEvent::key(Key::Space, false));
        assert_eq!(tick(&mut binder, &[down.clone()]), (None, (1.0, true, true)));
        // Held from before, it isn't the next one.
        binder.listen(true);
        assert_eq!(tick(&mut binder, &[]), (None, (1.0, true, false)));
        assert_eq!(tick(&mut binder, &[up.clone()]).0, None);
        assert_eq!(tick(&mut binder, &[down.clone()]), (Some("Space".into()), (0.0, false, false)));
        binder.listen(false);
        assert_eq!(tick(&mut binder, &[]), (None, (0.0, false, false)), "still held");
        // Another scene has the new button as well.
        binder.set_buttons(&[("jump".into(), "F, Pad.A".into()), ("-move_x".into(), "Q".into())]);
        let mut binder = binder.anew();
        assert_eq!(tick(&mut binder, &[up, InputEvent::key(Key::F, true)]).1, (1.0, true, true));
        assert_eq!(tick(&mut binder, &[InputEvent::key(Key::F, false), down]).1, (0.0, false, false));
    }

    #[test]
    fn a_free_mouse_does_not_look_around() {
        let mut binder = InputBinder::new(Vec::new()).in_3d();
        let mut input = InputState::default();
        input.relative_motion = Vec2::new(5.0, 2.0);
        binder.observe(&input);
        binder.ignore_look();
        assert_eq!(action(&binder.take_tick_input(&input), "look_x"), (0.0, false, false));
    }

    #[test]
    fn parses_manifest_actions_and_maps_latched_keys() {
        let manifest = r#"
            project {
                name: "Demo",
                actions: { custom_action: [M, Pad.A], brake: [Q], zoom: { minus: [N], plus: [E, Pad.RightTrigger] } },
            }
        "#;
        let actions = parse_manifest_actions(manifest);
        let zoom = "zoom: { minus: [N], plus: [E, Pad.RightTrigger] }";
        assert_eq!(actions, ["brake: [Q]", "custom_action: [M, Pad.A]", zoom]);

        let mut binder = InputBinder::new(actions);
        let mut input = InputState::default();
        // Quick tap between rendered frames: pressed then released before fixed_update.
        input.push(InputEvent::key(Key::Space, true));
        binder.observe(&input);
        input.end_frame();
        input.push(InputEvent::key(Key::Space, false));
        input.push(InputEvent::key(Key::D, true));
        binder.observe(&input);

        let tick = binder.take_tick_input(&input);
        let find = |name: &str| {
            tick.actions
                .iter()
                .find(|(a, _, _, _)| a == name)
                .map(|(_, axis, held, pressed)| (*axis, *held, *pressed))
                .expect("action present")
        };
        assert_eq!(find("move_x"), (1.0, true, true));
        assert_eq!(find("jump").2, true, "latched Space tap must survive release before tick");
        assert_eq!(find("custom_action"), (0.0, false, false));

        // Next tick without new tap clears edge latch.
        input.end_frame();
        let next = binder.take_tick_input(&input);
        let jump_next = next.actions.iter().find(|(a, _, _, _)| a == "jump").unwrap();
        assert!(!jump_next.3, "edge latch must clear after tick");
    }

    #[test]
    fn a_project_has_keys_of_its_own() {
        let project = "project { actions: { map: [M, Mouse.Middle, Pad.Y], jump: [J], gas: [Pad.RightTrigger], \
                       zoom: { minus: [Q, Pad.LeftStickDown], plus: [E, Pad.LeftStickUp] } } }";
        let binder = InputBinder::new(parse_manifest_actions(project));
        let mut binder = binder.in_3d();
        let mut input = InputState::default();
        let mut after = |events: &[InputEvent]| {
            events.iter().for_each(|event| input.push(event.clone()));
            binder.observe(&input);
            let tick = binder.take_tick_input(&input);
            input.end_frame();
            tick
        };
        let key = |key, down| InputEvent::key(key, down);
        assert_eq!(action(&after(&[key(Key::M, true)]), "map"), (1.0, true, true));
        let tick = after(&[key(Key::M, false), InputEvent::mouse(MouseButton::Middle, true, Vec2::ZERO)]);
        assert_eq!(action(&tick, "map"), (1.0, true, true));
        let tick = after(&[key(Key::Space, true), InputEvent::mouse(MouseButton::Middle, false, Vec2::ZERO)]);
        assert_eq!(action(&tick, "jump"), (0.0, false, false), "the project gave it another key");
        assert_eq!(action(&tick, "map"), (0.0, false, false));
        let tick = after(&[key(Key::J, true), key(Key::Q, true)]);
        assert_eq!((action(&tick, "jump"), action(&tick, "zoom")), ((1.0, true, true), (-1.0, true, true)));
        assert_eq!(action(&after(&[key(Key::Q, false)]), "zoom"), (0.0, false, false));

        let mut state = GamepadSnapshot::holding(&[GamepadInput::Y, GamepadInput::LeftStickUp]);
        state.right_trigger = 0.25;
        let tick = after(&[
            InputEvent::GamepadConnected { id: 1, name: "Pad".into() },
            InputEvent::GamepadState { id: 1, state },
        ]);
        assert_eq!((action(&tick, "map"), action(&tick, "zoom")), ((1.0, true, true), (1.0, true, true)));
        // A trigger pushed a little is not held yet, but its axis says how far.
        assert_eq!(action(&tick, "gas"), (0.25, false, false));
    }

    #[test]
    fn a_gamepad_plays_a_game_that_says_nothing_of_it() {
        let seen = |is_3d: bool, buttons: &[GamepadInput], stick: Vec2| {
            let mut binder = InputBinder::new(Vec::new());
            if is_3d {
                binder = binder.in_3d();
            }
            let mut input = InputState::default();
            let mut state = GamepadSnapshot::holding(buttons);
            if stick != Vec2::ZERO {
                state.left_stick = stick;
            }
            input.push(InputEvent::GamepadConnected { id: 1, name: "Pad".into() });
            input.push(InputEvent::GamepadState { id: 1, state });
            binder.observe(&input);
            binder.take_tick_input(&input)
        };
        use GamepadInput::*;
        for is_3d in [false, true] {
            let tick = seen(is_3d, &[A, DPadLeft, DPadUp], Vec2::ZERO);
            assert_eq!(action(&tick, "jump"), (1.0, true, true));
            assert_eq!((action(&tick, "move_x").0, action(&tick, "move_y").0), (-1.0, 1.0));
            let tick = seen(is_3d, &[], Vec2::new(0.75, 0.0));
            let (far, held, _) = action(&tick, "move_x");
            assert!(far > 0.5 && far < 1.0 && held, "{far}");
            let tick = seen(is_3d, &[], Vec2::new(0.05, 0.05));
            assert_eq!((action(&tick, "move_x").0, action(&tick, "move_y").0), (0.0, 0.0), "a stick at rest");
        }
        let tick = seen(false, &[RightTrigger, Y, Back], Vec2::ZERO);
        for name in ["fire", "shoot", "throttle", "interact", "quit"] {
            assert_eq!(action(&tick, name), (1.0, true, true), "{name}");
        }
        let tick = seen(true, &[LeftStick, B, RightStick], Vec2::ZERO);
        for name in ["sprint", "crouch", "toggle_view"] {
            assert_eq!(action(&tick, name), (1.0, true, true), "{name}");
        }
    }

    /// The compiler, which knows nothing of the engine's input, has the names of its keys.
    #[test]
    fn the_checker_knows_every_key() {
        assert!(KEYS.iter().copied().eq(Key::ALL.iter().map(|key| key.name())));
        assert!(PAD.iter().copied().eq(GamepadInput::ALL.iter().map(|button| button.name())));
        for name in MOUSE {
            assert!(Held::of(&Button::Mouse(name)).is_some(), "{name}");
        }
    }

    /// `(held, pressed)` of an action in each tick, for frames that are key events and a number of ticks.
    fn ticks(is_3d: bool, name: &str, frames: &[(&[(Key, bool)], usize)]) -> Vec<(bool, bool)> {
        let binder = InputBinder::new(Vec::new());
        let mut binder = if is_3d { binder.in_3d() } else { binder };
        let mut input = InputState::default();
        let mut seen = Vec::new();
        for (events, count) in frames {
            for &(key, down) in *events {
                input.push(InputEvent::key(key, down));
            }
            binder.observe(&input);
            for _ in 0..*count {
                let (_, held, pressed) = action(&binder.take_tick_input(&input), name);
                seen.push((held, pressed));
            }
            input.end_frame();
        }
        seen
    }

    #[test]
    fn a_key_press_counts_in_one_tick() {
        const DOWN: &[(Key, bool)] = &[(Key::Space, true)];
        const UP: &[(Key, bool)] = &[(Key::Space, false)];
        const TAP: &[(Key, bool)] = &[(Key::Space, true), (Key::Space, false)];
        for is_3d in [false, true] {
            let jump = |frames: &[(&[(Key, bool)], usize)]| ticks(is_3d, "jump", frames);
            // Two ticks in the frame of the press, then one in each of the next two.
            assert_eq!(
                jump(&[(DOWN, 2), (&[], 1), (UP, 1)]),
                [(true, true), (true, false), (true, false), (false, false)]
            );
            // Frames without a tick, with the key down and up again before the next one.
            assert_eq!(jump(&[(DOWN, 0), (UP, 0), (&[], 2)]), [(false, true), (false, false)]);
            assert_eq!(jump(&[(TAP, 2), (&[], 1)]), [(false, true), (false, false), (false, false)]);
            // Let go and pressed again between two ticks is a second press.
            assert_eq!(jump(&[(DOWN, 1), (UP, 0), (DOWN, 2)]), [(true, true), (true, true), (true, false)]);
        }
    }

    #[test]
    fn a_direction_is_pressed_when_its_key_goes_down() {
        let frames: &[(&[(Key, bool)], usize)] = &[
            (&[(Key::A, true)], 2),
            (&[(Key::D, true)], 1),
            (&[(Key::D, false)], 1),
            (&[(Key::A, false)], 1),
        ];
        // Against A, D stops the move. When it is let go the move goes on, and nobody pressed anything.
        let expected = [(true, true), (true, false), (false, true), (true, false), (false, false)];
        assert_eq!(ticks(false, "move_x", frames), expected);
        assert_eq!(ticks(true, "move_x", frames), expected);
        let tap: &[(&[(Key, bool)], usize)] = &[(&[(Key::A, true)], 0), (&[(Key::A, false)], 2)];
        assert_eq!(ticks(false, "move_x", tap), [(false, true), (false, false)]);
    }
}
