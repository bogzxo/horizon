//! The keyboard as one more gamepad, so a game written for gamepads (its menus, actions,
//! "press any button to join") is played on a keyboard without a line of it knowing.
use crate::{
    GamepadBindings, GamepadInput, GamepadKind, GamepadPoller, InputEvent, InputState, Key,
    gamepad::keyboard_state,
};

/// Which key is which input when nobody says otherwise, the same as the keyboard icons of
/// the C# `KeyboardGamepad`: WASD is the d-pad and the arrows the left stick, space the
/// bottom button and escape the right one, enter is start.
pub const DEFAULT_KEYBOARD_MAPPING: &[(Key, GamepadInput)] = &[
    (Key::W, GamepadInput::DPadUp),
    (Key::S, GamepadInput::DPadDown),
    (Key::A, GamepadInput::DPadLeft),
    (Key::D, GamepadInput::DPadRight),
    (Key::Up, GamepadInput::LeftStickUp),
    (Key::Down, GamepadInput::LeftStickDown),
    (Key::Left, GamepadInput::LeftStickLeft),
    (Key::Right, GamepadInput::LeftStickRight),
    (Key::Space, GamepadInput::A),
    (Key::Escape, GamepadInput::B),
    (Key::E, GamepadInput::X),
    (Key::Tab, GamepadInput::Y),
    (Key::Q, GamepadInput::LeftBumper),
    (Key::R, GamepadInput::RightBumper),
    (Key::Z, GamepadInput::LeftTrigger),
    (Key::C, GamepadInput::RightTrigger),
    (Key::ShiftLeft, GamepadInput::LeftStick),
    (Key::ControlLeft, GamepadInput::RightStick),
    (Key::Backspace, GamepadInput::Back),
    (Key::Enter, GamepadInput::Start),
];

/// Reads the keys of an [`InputState`] into a gamepad slot of its own. The pad has bindings
/// like any other (including keyboard chords, see `GamepadBindings::bind_keys`) and its
/// kind is [`GamepadKind::Keyboard`], which is how a game shows keys in its prompts.
///
/// Call [`KeyboardGamepad::update`] (or poll it as a [`GamepadPoller`]) once per frame,
/// before anybody reads the gamepads and before `InputState::end_frame`.
#[derive(Debug, Clone)]
pub struct KeyboardGamepad {
    id: u64,
    name: String,
    mapping: Vec<(Key, GamepadInput)>,
    bindings: Option<GamepadBindings>,
}

impl Default for KeyboardGamepad {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyboardGamepad {
    /// The id the keyboard pad has unless another is asked for, out of the way of real devices.
    pub const DEFAULT_ID: u64 = u64::MAX;

    pub fn new() -> Self {
        Self::with_mapping(Self::DEFAULT_ID, DEFAULT_KEYBOARD_MAPPING)
    }

    pub fn with_mapping(id: u64, mapping: &[(Key, GamepadInput)]) -> Self {
        Self {
            id,
            name: "Keyboard".to_owned(),
            mapping: mapping.to_vec(),
            bindings: None,
        }
    }

    /// What the keyboard is called, and so which slot it takes back: the one a loaded file had a
    /// gamepad of that name in.
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// What the actions are on for a keyboard nobody has bound yet, keys straight (see
    /// `GamepadBindings::bind_each_key`). The keyboard of a file saved before there were keys
    /// gets these too. Without them the keyboard starts out with the default bindings of the
    /// gamepads, the actions then only go by the inputs the keys stand in for.
    pub fn with_bindings(mut self, bindings: GamepadBindings) -> Self {
        self.bindings = Some(bindings);
        self
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn mapping(&self) -> &[(Key, GamepadInput)] {
        &self.mapping
    }

    /// Makes `key` stand for `input`. A key stands for one input, so it leaves whatever it
    /// stood for before; other keys that stand for the same input keep doing so.
    pub fn map(&mut self, key: Key, input: GamepadInput) -> &mut Self {
        self.mapping.retain(|&(k, _)| k != key);
        self.mapping.push((key, input));
        self
    }

    /// Moves an input onto exactly one key, the way a "press the key for jump" menu does: the
    /// keys that stood for it lose it, and `key` leaves whatever it stood for.
    pub fn remap(&mut self, input: GamepadInput, key: Key) -> &mut Self {
        self.mapping.retain(|&(k, i)| i != input && k != key);
        self.mapping.push((key, input));
        self
    }

    /// Stops a key standing for an input at all, true if it did.
    pub fn unmap(&mut self, key: Key) -> bool {
        let before = self.mapping.len();
        self.mapping.retain(|&(k, _)| k != key);
        self.mapping.len() != before
    }

    /// Back to [`DEFAULT_KEYBOARD_MAPPING`].
    pub fn reset(&mut self) {
        self.mapping = DEFAULT_KEYBOARD_MAPPING.to_vec();
    }

    /// Moves the keyboard pad on to what the keys are doing, connecting it first if it is not.
    pub fn update(&mut self, input: &mut InputState) {
        if input.gamepads.slot_by_id(self.id).is_none() {
            input
                .gamepads
                .expect_keyboard(self.id, self.bindings.clone());
            input.push(InputEvent::GamepadConnected {
                id: self.id,
                name: self.name.clone(),
            });
        }
        let has_keys = input
            .gamepads
            .slot_by_id(self.id)
            .is_some_and(|p| p.bindings.has_keys());
        let (snapshot, keys) = keyboard_state(input, &self.mapping, has_keys);
        if let Some(pad) = input.gamepads.by_id_mut(self.id) {
            pad.set_keyboard_state(snapshot, keys);
        }
    }

    /// Takes the keyboard pad away, its slot (and bindings) stay for the next time.
    pub fn disconnect(&self, input: &mut InputState) {
        if input.gamepads.slot_by_id(self.id).is_some() {
            input.push(InputEvent::GamepadDisconnected(self.id));
        }
    }
}

impl GamepadPoller for KeyboardGamepad {
    fn poll(&mut self, input: &mut InputState, _dt_seconds: f32) {
        self.update(input);
    }
    fn name(&self) -> &'static str {
        "keyboard"
    }
}

/// Whether a connected pad is the keyboard rather than a device.
pub fn is_keyboard_gamepad(input: &InputState, id: u64) -> bool {
    input
        .gamepads
        .slot_by_id(id)
        .is_some_and(|p| p.kind == GamepadKind::Keyboard)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_pad_connects_and_follows_keys() {
        let mut input = InputState::default();
        let mut pad = KeyboardGamepad::new();
        input.push(InputEvent::key(Key::Space, true));
        pad.update(&mut input);
        let p = input
            .gamepads
            .slot_by_id(KeyboardGamepad::DEFAULT_ID)
            .unwrap();
        assert!(p.button(GamepadInput::A).pressed);
        assert_eq!(p.kind, GamepadKind::Keyboard);
        input.end_frame();
        input.push(InputEvent::key(Key::Space, false));
        pad.update(&mut input);
        let p = input
            .gamepads
            .slot_by_id(KeyboardGamepad::DEFAULT_ID)
            .unwrap();
        assert!(p.button(GamepadInput::A).released);
    }

    #[test]
    fn remap_moves_an_input_to_one_key() {
        let mut pad = KeyboardGamepad::new();
        pad.remap(GamepadInput::A, Key::J);
        assert!(pad.mapping().contains(&(Key::J, GamepadInput::A)));
        assert!(!pad.mapping().contains(&(Key::Space, GamepadInput::A)));
        assert!(pad.unmap(Key::J) && !pad.unmap(Key::J));
    }
}
