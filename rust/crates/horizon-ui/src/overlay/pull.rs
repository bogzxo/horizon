//! A press on a handle that may become a drag.

use glam::Vec2;
use horizon_input::{Event, InputEvent, Key, Modifiers, Phase};

/// How far the pointer goes with its button down before a press is a drag, in logical pixels.
const FAR: f32 = 4.0;
/// More digits than that are no place in a scene.
const MOST: usize = 10;

/// The keys that change what a drag does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PullKeys {
    /// Shift: along one axis, or in the same proportions.
    pub keeps: bool,
    /// Alt: from the middle.
    pub from_middle: bool,
    /// Ctrl, or Command on a Mac: nothing holds it.
    pub is_free: bool,
}

impl From<Modifiers> for PullKeys {
    fn from(keys: Modifiers) -> Self {
        Self { keeps: keys.shift, from_middle: keys.alt, is_free: keys.primary() }
    }
}

/// What an event did to a [`Pull`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullStep {
    /// It asks for something else now.
    Moved,
    /// It was let go and never went anywhere, so it was a click.
    Clicked,
    /// It was let go, and what it asked for last counts.
    Dropped,
    /// Everything stays as it was before.
    Cancelled,
}

/// What is held by the pointer, from where to where, and a number that was typed meanwhile.
///
/// It begins once the pointer has gone 4 pixels. Escape ends it and leaves nothing, Enter ends it where it is. A number that is
/// typed counts in place of the pointer.
#[derive(Clone, Debug)]
pub struct Pull<T> {
    pub held: T,
    from: Vec2,
    to: Vec2,
    keys: PullKeys,
    is_on: bool,
    /// Whether what is held can be asked for a number.
    takes_numbers: bool,
    typed: String,
}

impl<T> Pull<T> {
    #[must_use]
    pub fn new(held: T, at: Vec2, keys: Modifiers) -> Self {
        Self { held, from: at, to: at, keys: keys.into(), is_on: false, takes_numbers: false, typed: String::new() }
    }

    /// A number can be typed meanwhile, such as how many metres something goes.
    #[must_use]
    pub fn with_numbers(mut self) -> Self {
        self.takes_numbers = true;
        self
    }

    /// Where the pointer went down, and where it is.
    #[must_use]
    pub const fn way(&self) -> (Vec2, Vec2) {
        (self.from, self.to)
    }

    #[must_use]
    pub const fn keys(&self) -> PullKeys {
        self.keys
    }

    /// Whether it is a drag by now.
    #[must_use]
    pub const fn is_on(&self) -> bool {
        self.is_on
    }

    /// What was typed so far, for the note beside the pointer. Empty as long as the pointer counts.
    #[must_use]
    pub fn typed(&self) -> &str {
        &self.typed
    }

    /// The number that was typed, once it is one.
    #[must_use]
    pub fn number(&self) -> Option<f32> {
        self.typed.parse().ok()
    }

    /// Offers an event to it. `None` for one that isn't for it.
    pub fn event(&mut self, event: &Event) -> Option<PullStep> {
        let keys = PullKeys::from(event.modifiers);
        let has_other_keys = std::mem::replace(&mut self.keys, keys) != keys;
        let step = match &event.event {
            InputEvent::Pointer(pointer) => {
                self.to = pointer.position;
                self.is_on |= self.from.distance(self.to) >= FAR;
                match pointer.phase {
                    Phase::Up if self.is_on => Some(PullStep::Dropped),
                    Phase::Up => Some(PullStep::Clicked),
                    Phase::Cancel => Some(PullStep::Cancelled),
                    _ => self.is_on.then_some(PullStep::Moved),
                }
            }
            InputEvent::Focus(false) | InputEvent::Key { key: Key::Escape, down: true, .. } => Some(PullStep::Cancelled),
            InputEvent::Key { key: Key::Enter | Key::KeypadEnter, down: true, .. } if self.is_on => Some(PullStep::Dropped),
            InputEvent::Key { key, down: true, .. } if self.takes_numbers && !event.modifiers.primary() => {
                self.write(*key).then_some(PullStep::Moved)
            }
            _ => None,
        };
        // Whoever holds Shift now wants to see what it does, without moving the pointer for it.
        step.or((has_other_keys && self.is_on).then_some(PullStep::Moved))
    }

    /// Writes a figure to the number, or takes the last one away. Whether the key was one for that.
    fn write(&mut self, key: Key) -> bool {
        if key == Key::Backspace {
            return self.typed.pop().is_some();
        }
        match figure(key) {
            Some('-') if self.typed.starts_with('-') => _ = self.typed.remove(0),
            Some('-') => self.typed.insert(0, '-'),
            Some('.') if self.typed.contains('.') => {}
            Some(figure) if self.typed.len() < MOST => self.typed.push(figure),
            Some(_) => {}
            None => return false,
        }
        self.is_on = true;
        true
    }
}

/// What a key writes into a number.
fn figure(key: Key) -> Option<char> {
    const ROW: [Key; 10] = [
        Key::Number0, Key::Number1, Key::Number2, Key::Number3, Key::Number4, Key::Number5, Key::Number6, Key::Number7, Key::Number8, Key::Number9,
    ];
    const PAD: [Key; 10] = [
        Key::Keypad0, Key::Keypad1, Key::Keypad2, Key::Keypad3, Key::Keypad4, Key::Keypad5, Key::Keypad6, Key::Keypad7, Key::Keypad8, Key::Keypad9,
    ];
    if let Some(digit) = ROW.iter().chain(&PAD).position(|known| *known == key) {
        return char::from_digit(digit as u32 % 10, 10);
    }
    match key {
        Key::Minus | Key::KeypadSubtract => Some('-'),
        Key::Period | Key::Comma | Key::KeypadDecimal => Some('.'),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use horizon_input::{MouseButton, Pointer};

    use super::*;

    fn send<T>(pull: &mut Pull<T>, event: InputEvent, modifiers: Modifiers) -> Option<PullStep> {
        pull.event(&Event { time: 0.0, event, modifiers, mouse: Vec2::ZERO })
    }

    fn pointer(phase: Phase, x: f32) -> InputEvent {
        InputEvent::Pointer(Pointer::mouse(phase, Vec2::new(x, 0.0), MouseButton::Left))
    }

    fn pull() -> Pull<()> {
        Pull::new((), Vec2::ZERO, Modifiers::default()).with_numbers()
    }

    #[test]
    fn a_press_is_a_click_until_the_pointer_has_gone_somewhere() {
        let none = Modifiers::default();
        let mut still = pull();
        assert_eq!(send(&mut still, pointer(Phase::Move, 2.0), none), None);
        assert_eq!(send(&mut still, pointer(Phase::Up, 2.0), none), Some(PullStep::Clicked));
        let mut gone = pull();
        assert_eq!(send(&mut gone, pointer(Phase::Move, 9.0), none), Some(PullStep::Moved));
        // Back where it began it is a drag nevertheless.
        assert_eq!(send(&mut gone, pointer(Phase::Up, 0.0), none), Some(PullStep::Dropped));
        assert_eq!(gone.way(), (Vec2::ZERO, Vec2::ZERO));
    }

    #[test]
    fn a_number_can_be_typed_in_place_of_a_movement() {
        let none = Modifiers::default();
        let mut pull = pull();
        for key in [Key::Number2, Key::Period, Key::Period, Key::Keypad5, Key::Minus] {
            assert_eq!(send(&mut pull, InputEvent::key(key, true), none), Some(PullStep::Moved));
        }
        assert_eq!((pull.typed(), pull.number()), ("-2.5", Some(-2.5)));
        send(&mut pull, InputEvent::key(Key::Minus, true), none);
        send(&mut pull, InputEvent::key(Key::Backspace, true), none);
        assert_eq!(pull.number(), Some(2.0));
        assert_eq!(send(&mut pull, InputEvent::key(Key::A, true), none), None);
        assert_eq!(send(&mut pull, InputEvent::key(Key::Enter, true), none), Some(PullStep::Dropped));
    }

    #[test]
    fn nothing_is_typed_where_no_number_is_asked_for() {
        let mut pull = Pull::new((), Vec2::ZERO, Modifiers::default());
        assert_eq!(send(&mut pull, InputEvent::key(Key::Number2, true), Modifiers::default()), None);
        assert_eq!(pull.typed(), "");
    }

    #[test]
    fn a_key_that_is_held_counts_at_once_and_escape_leaves_nothing() {
        let shift = Modifiers { shift: true, ..Modifiers::default() };
        let mut pull = pull();
        // Before it is a drag there is nothing to see of it.
        assert_eq!(send(&mut pull, InputEvent::Modifiers(shift), shift), None);
        send(&mut pull, pointer(Phase::Move, 20.0), shift);
        assert!(pull.keys().keeps);
        assert_eq!(send(&mut pull, InputEvent::Modifiers(Modifiers::default()), Modifiers::default()), Some(PullStep::Moved));
        assert!(!pull.keys().keeps);
        assert_eq!(send(&mut pull, InputEvent::key(Key::Escape, true), Modifiers::default()), Some(PullStep::Cancelled));
    }
}
