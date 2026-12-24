//! Keyboard and mouse input mapping from live `horizon_input::InputState` into deterministic
//! per-tick [`TickInput`] frames consumed by HIDL v1 gameplay scripts.

use std::collections::{BTreeSet, HashSet};

use glam::Vec2;
use horizon_input::{InputState, Key, MouseButton};

use hidl_compiler::gameplay::schema::{ACTIONS, ACTIONS_3D};

use super::TickInput;
use crate::assets2d::layers::manifest_list;

/// What a gamepad's stick held all the way adds to `look_x` and `look_y` in a second, in pixels of the mouse.
const STICK_LOOK: f32 = 1500.0;

/// Every key an action listens to.
const WATCHED_KEYS: &[Key] = &[
    Key::A,
    Key::D,
    Key::W,
    Key::S,
    Key::Left,
    Key::Right,
    Key::Up,
    Key::Down,
    Key::Space,
    Key::ShiftLeft,
    Key::ShiftRight,
    Key::ControlLeft,
    Key::ControlRight,
    Key::J,
    Key::K,
    Key::Z,
    Key::X,
    Key::E,
    Key::F,
    Key::T,
    Key::P,
    Key::Tab,
    Key::Enter,
    Key::C,
    Key::V,
    Key::Escape,
];

/// Parses `actions: [move_x, jump, ...]` from a `project.hor` manifest.
pub fn parse_manifest_actions(manifest_text: &str) -> Vec<String> {
    manifest_list(manifest_text, "actions")
}

/// Turns what the devices do from frame to frame into the input of each tick. A key that goes down is `pressed` in
/// exactly one tick: the next one, however many frames came before it and also when it is up again by then. Later
/// ticks, in the same frame too, only see it `held` for as long as it is down.
#[derive(Default)]
pub struct InputBinder {
    actions: Vec<String>,
    latched_keys: HashSet<Key>,
    latched_buttons: HashSet<MouseButton>,
    /// Whether the mouse or the stick went sideways and up or down in the last tick.
    looked: [bool; 2],
    is_3d: bool,
    /// How far the mouse went since the last tick, in pixels.
    look: Vec2,
    /// See [`ignore_escape`](Self::ignore_escape).
    ignores_escape: bool,
}

impl InputBinder {
    /// Creates a binder exposing `manifest_actions` plus built-in defaults.
    pub fn new(manifest_actions: Vec<String>) -> Self {
        let mut set = BTreeSet::new();
        for name in ACTIONS {
            set.insert((*name).to_owned());
        }
        for name in manifest_actions {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                set.insert(trimmed.to_owned());
            }
        }
        Self {
            actions: set.into_iter().collect(),
            latched_keys: HashSet::new(),
            latched_buttons: HashSet::new(),
            looked: [false; 2],
            is_3d: false,
            look: Vec2::ZERO,
            ignores_escape: false,
        }
    }

    /// For a 3D project, where W is the way forward and doesn't jump, and the mouse looks around.
    pub fn in_3d(self) -> Self {
        let actions = self.actions.into_iter().chain(ACTIONS_3D.iter().map(|&name| name.to_owned()));
        Self { is_3d: true, ..Self::new(actions.collect()) }
    }

    /// Actions tracked by this binder.
    pub fn actions(&self) -> &[String] {
        &self.actions
    }

    /// Takes note of what went down in this frame, and adds up the way of the mouse. Call it exactly once per
    /// frame, before the frame's ticks, also in a frame without one.
    pub fn observe(&mut self, input: &InputState) {
        self.look += input.relative_motion;
        if self.ignores_escape && !input.key(Key::Escape).down {
            self.ignores_escape = false;
        }
        for &key in WATCHED_KEYS {
            if input.key(key).pressed && !(self.ignores_escape && key == Key::Escape) {
                self.latched_keys.insert(key);
            }
        }
        for button in [MouseButton::Left, MouseButton::Right] {
            if input.button(button).pressed {
                self.latched_buttons.insert(button);
            }
        }
    }

    /// Leaves out Escape until it is let go, also the press that [`observe`](Self::observe) just saw. For whoever
    /// gave the mouse back with it, so that the same press doesn't do something else as well.
    pub fn ignore_escape(&mut self) {
        self.latched_keys.remove(&Key::Escape);
        self.ignores_escape = true;
    }

    /// Leaves out the way of the mouse since the last tick, while it moves about freely and not for the game.
    pub fn ignore_look(&mut self) {
        self.look = Vec2::ZERO;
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
        let held_key = |k: Key| input.key(k).down && !(self.ignores_escape && k == Key::Escape);
        let pressed_key = |k: Key| self.latched_keys.contains(&k);
        let held_btn = |b: MouseButton| input.button(b).down;
        let pressed_btn = |b: MouseButton| self.latched_buttons.contains(&b);

        let any_held = |keys: &[Key], btns: &[MouseButton]| {
            keys.iter().copied().any(held_key) || btns.iter().copied().any(held_btn)
        };
        let any_pressed = |keys: &[Key], btns: &[MouseButton]| {
            keys.iter().copied().any(pressed_key) || btns.iter().copied().any(pressed_btn)
        };

        let left = held_key(Key::A) || held_key(Key::Left);
        let right = held_key(Key::D) || held_key(Key::Right);
        let down = held_key(Key::S) || held_key(Key::Down);
        let up = held_key(Key::W) || held_key(Key::Up);

        let axis_x = (i8::from(right) - i8::from(left)) as f32;
        let axis_y = (i8::from(up) - i8::from(down)) as f32;

        let mut tick = TickInput::default();
        let looks = [look.x != 0.0, look.y != 0.0];

        for action in &self.actions {
            let (axis, held, pressed) = match action.as_str() {
                "move_x" | "steer" => {
                    let p = any_pressed(&[Key::A, Key::D, Key::Left, Key::Right], &[]);
                    (axis_x, axis_x != 0.0, p)
                }
                "move_y" => {
                    let p = any_pressed(&[Key::W, Key::S, Key::Up, Key::Down], &[]);
                    (axis_y, axis_y != 0.0, p)
                }
                "look_x" => (look.x, looks[0], looks[0] && !self.looked[0]),
                "look_y" => (look.y, looks[1], looks[1] && !self.looked[1]),
                "jump" if self.is_3d => {
                    let h = any_held(&[Key::Space], &[]);
                    (f32::from(u8::from(h)), h, any_pressed(&[Key::Space], &[]))
                }
                "sprint" => {
                    let h = any_held(&[Key::ShiftLeft, Key::ShiftRight], &[]);
                    let p = any_pressed(&[Key::ShiftLeft, Key::ShiftRight], &[]);
                    (f32::from(u8::from(h)), h, p)
                }
                "crouch" => {
                    let h = any_held(&[Key::ControlLeft, Key::C], &[]);
                    let p = any_pressed(&[Key::ControlLeft, Key::C], &[]);
                    (f32::from(u8::from(h)), h, p)
                }
                "toggle_view" => {
                    let h = any_held(&[Key::V], &[]);
                    (f32::from(u8::from(h)), h, any_pressed(&[Key::V], &[]))
                }
                "jump" => {
                    let h = any_held(&[Key::Space, Key::W, Key::Up, Key::Z, Key::K], &[]);
                    let p = any_pressed(&[Key::Space, Key::W, Key::Up, Key::Z, Key::K], &[]);
                    (f32::from(u8::from(h)), h, p)
                }
                "run" => {
                    let h = any_held(&[Key::ShiftLeft, Key::ShiftRight, Key::X, Key::J], &[]);
                    let p = any_pressed(&[Key::ShiftLeft, Key::ShiftRight, Key::X, Key::J], &[]);
                    (f32::from(u8::from(h)), h, p)
                }
                "fire" | "shoot" => {
                    let h = any_held(&[Key::J, Key::Z, Key::ControlLeft], &[MouseButton::Left]);
                    let p = any_pressed(&[Key::J, Key::Z, Key::ControlLeft], &[MouseButton::Left]);
                    (f32::from(u8::from(h)), h, p)
                }
                "attack" => {
                    let h = any_held(&[Key::J, Key::Z, Key::K, Key::X], &[MouseButton::Left]);
                    let p = any_pressed(&[Key::J, Key::Z, Key::K, Key::X], &[MouseButton::Left]);
                    (f32::from(u8::from(h)), h, p)
                }
                "dash" => {
                    let h = any_held(&[Key::Space, Key::ShiftLeft, Key::ShiftRight], &[]);
                    let p = any_pressed(&[Key::Space, Key::ShiftLeft, Key::ShiftRight], &[]);
                    (f32::from(u8::from(h)), h, p)
                }
                "interact" => {
                    let h = any_held(&[Key::E, Key::Enter, Key::F], &[MouseButton::Right]);
                    let p = any_pressed(&[Key::E, Key::Enter, Key::F], &[MouseButton::Right]);
                    (f32::from(u8::from(h)), h, p)
                }
                "throttle" | "accelerate" => {
                    let h = any_held(&[Key::W, Key::Up], &[]);
                    let p = any_pressed(&[Key::W, Key::Up], &[]);
                    (f32::from(u8::from(h)), h, p)
                }
                "brake" => {
                    let h = any_held(&[Key::S, Key::Down], &[]);
                    let p = any_pressed(&[Key::S, Key::Down], &[]);
                    (f32::from(u8::from(h)), h, p)
                }
                "turbo" => {
                    let h = any_held(
                        &[Key::Space, Key::ShiftLeft, Key::ShiftRight, Key::Z, Key::X],
                        &[],
                    );
                    let p = any_pressed(
                        &[Key::Space, Key::ShiftLeft, Key::ShiftRight, Key::Z, Key::X],
                        &[],
                    );
                    (f32::from(u8::from(h)), h, p)
                }
                "sunset_toggle" => {
                    let h = any_held(&[Key::Tab, Key::T], &[]);
                    let p = any_pressed(&[Key::Tab, Key::T], &[]);
                    (f32::from(u8::from(h)), h, p)
                }
                "quit" => {
                    let h = any_held(&[Key::Escape], &[]);
                    (f32::from(u8::from(h)), h, any_pressed(&[Key::Escape], &[]))
                }
                "render_toggle" | "pipeline_toggle" => {
                    let h = any_held(&[Key::P], &[]);
                    let p = any_pressed(&[Key::P], &[]);
                    (f32::from(u8::from(h)), h, p)
                }
                _ => (0.0, false, false),
            };
            tick.actions.push((action.clone(), axis, held, pressed));
        }

        self.latched_keys.clear();
        self.latched_buttons.clear();
        self.looked = looks;
        tick
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_input::InputEvent;

    fn action(tick: &TickInput, name: &str) -> (f32, bool, bool) {
        let (_, axis, held, pressed) = tick.actions.iter().find(|(a, ..)| a == name).expect("action present");
        (*axis, *held, *pressed)
    }

    #[test]
    fn the_mouse_looks_around_in_3d() {
        let mut binder = InputBinder::new(vec!["jump".into()]).in_3d();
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
    fn an_escape_that_gave_the_mouse_back_does_nothing_else() {
        let mut binder = InputBinder::new(vec!["quit".into()]);
        let mut input = InputState::default();
        let press = |input: &mut InputState, down| {
            input.end_frame();
            input.push(InputEvent::key(Key::Escape, down));
        };
        press(&mut input, true);
        binder.observe(&input);
        binder.ignore_escape();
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
                actions: [move_x, jump, sunset_toggle, custom_action],
            }
        "#;
        let actions = parse_manifest_actions(manifest);
        assert_eq!(actions, vec!["move_x", "jump", "sunset_toggle", "custom_action"]);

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
