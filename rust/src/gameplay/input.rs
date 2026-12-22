//! Keyboard and mouse input mapping from live `horizon_input::InputState` into deterministic
//! per-tick [`TickInput`] frames consumed by HIDL v1 gameplay scripts.

use std::collections::{BTreeSet, HashSet};

use horizon_input::{InputState, Key, MouseButton};

use super::TickInput;

/// Standard action names always exposed even when a project has no `actions: [...]` manifest list.
const DEFAULT_ACTIONS: &[&str] = &[
    "move_x",
    "move_y",
    "steer",
    "jump",
    "run",
    "fire",
    "shoot",
    "attack",
    "dash",
    "interact",
    "throttle",
    "accelerate",
    "brake",
    "turbo",
    "sunset_toggle",
    "render_toggle",
];

/// Parses `actions: [move_x, jump, ...]` from a `project.hor` manifest.
pub fn parse_manifest_actions(manifest_text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut collecting = false;
    let mut buf = String::new();
    for line in manifest_text.lines() {
        let trimmed = line.split("//").next().unwrap_or("").trim();
        if !collecting {
            let Some(rest) = trimmed.strip_prefix("actions") else {
                continue;
            };
            let Some(rest) = rest.trim_start().strip_prefix(':') else {
                continue;
            };
            let Some(after_open) = rest.trim_start().strip_prefix('[') else {
                continue;
            };
            collecting = true;
            if let Some((inside, _)) = after_open.split_once(']') {
                buf.push_str(inside);
                break;
            }
            buf.push_str(after_open);
            buf.push(',');
        } else if let Some((inside, _)) = trimmed.split_once(']') {
            buf.push_str(inside);
            break;
        } else {
            buf.push_str(trimmed);
            buf.push(',');
        }
    }
    for token in buf.split(',') {
        let name = token.trim().trim_matches('"').trim_matches('\'');
        if !name.is_empty() && !out.iter().any(|existing: &String| existing == name) {
            out.push(name.to_owned());
        }
    }
    out
}

/// Latches live keyboard & mouse input between 60 Hz simulation ticks so fast taps between
/// rendered frames are never dropped.
#[derive(Default)]
pub struct InputBinder {
    actions: Vec<String>,
    latched_keys: HashSet<Key>,
    latched_buttons: HashSet<MouseButton>,
    prev_held: HashSet<String>,
}

impl InputBinder {
    /// Creates a binder exposing `manifest_actions` plus built-in defaults.
    pub fn new(manifest_actions: Vec<String>) -> Self {
        let mut set = BTreeSet::new();
        for name in DEFAULT_ACTIONS {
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
            prev_held: HashSet::new(),
        }
    }

    /// Actions tracked by this binder.
    pub fn actions(&self) -> &[String] {
        &self.actions
    }

    /// Latches any `just_pressed` transitions observed on a rendered frame before `fixed_update`.
    pub fn observe(&mut self, input: &InputState) {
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
        ];
        for &key in WATCHED_KEYS {
            if input.key(key).pressed {
                self.latched_keys.insert(key);
            }
        }
        for button in [MouseButton::Left, MouseButton::Right] {
            if input.button(button).pressed {
                self.latched_buttons.insert(button);
            }
        }
    }

    /// Samples the current held state plus any latched edges since the previous fixed tick,
    /// clears latched edges, and returns a deterministic [`TickInput`].
    pub fn take_tick_input(&mut self, input: &InputState) -> TickInput {
        self.observe(input);
        let held_key = |k: Key| input.key(k).down;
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
        let mut next_held = HashSet::new();

        for action in &self.actions {
            let (axis, held, pressed) = match action.as_str() {
                "move_x" | "steer" => (axis_x, axis_x != 0.0, false),
                "move_y" => (axis_y, axis_y != 0.0, false),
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
                "render_toggle" | "pipeline_toggle" => {
                    let h = any_held(&[Key::P], &[]);
                    let p = any_pressed(&[Key::P], &[]);
                    (f32::from(u8::from(h)), h, p)
                }
                _ => (0.0, false, false),
            };
            let rising = pressed || (held && !self.prev_held.contains(action));
            if held {
                next_held.insert(action.clone());
            }
            tick.actions.push((action.clone(), axis, held, rising));
        }

        self.latched_keys.clear();
        self.latched_buttons.clear();
        self.prev_held = next_held;
        tick
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_input::InputEvent;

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
}
