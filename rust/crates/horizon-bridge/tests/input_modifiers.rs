//! Modifiers on key events as `InputManager.Events.cs` (line 161) treats them: an event that says
//! it carries a modifier snapshot (`hasModifierSnapshot`, including modifiers held before the
//! editor attached) is taken at its word, and one that does not leaves the receiver to work the
//! modifiers out from the keys it has seen held.

use horizon_bridge::{InputEvent, apply_bridge_events_to_input_state};
use horizon_input::{InputState, Key, Modifiers};

const SHIFT: u32 = 1;
const CONTROL: u32 = 2;

#[test]
fn a_key_with_a_snapshot_sets_the_modifiers_even_when_their_keys_were_never_seen() {
    let mut state = InputState::default();
    apply_bridge_events_to_input_state(&mut state, &[InputEvent::key_down("A", SHIFT | CONTROL)]);
    assert!(state.down(Key::A));
    assert!(state.modifiers.shift && state.modifiers.control);
    assert!(!state.modifiers.alt && !state.modifiers.super_key);
}

#[test]
fn a_key_with_a_snapshot_of_nothing_clears_modifiers_the_receiver_thought_were_held() {
    let mut state = InputState::default();
    state.push(horizon_input::InputEvent::Modifiers(Modifiers {
        shift: true,
        ..Default::default()
    }));
    let mut key = InputEvent::key_down("B", 0);
    key.has_modifier_snapshot = Some(true);
    apply_bridge_events_to_input_state(&mut state, &[key]);
    assert!(!state.modifiers.shift);
}

#[test]
fn a_key_without_a_snapshot_leaves_the_modifiers_to_the_keys_that_are_held() {
    let mut state = InputState::default();
    let mut key = InputEvent::key_down("A", 0);
    key.modifiers = Some(SHIFT);
    assert_eq!(key.has_modifier_snapshot, None);
    apply_bridge_events_to_input_state(&mut state, &[key]);
    assert!(state.down(Key::A));
    assert!(!state.modifiers.shift, "no snapshot, no shift key down");

    apply_bridge_events_to_input_state(&mut state, &[InputEvent::key_down("ShiftLeft", 0)]);
    assert!(state.modifiers.shift, "the shift key itself is a held key");
}

#[test]
fn a_key_a_game_sends_says_what_it_held_even_when_that_is_nothing() {
    for (held, bits) in [(false, None), (true, Some(SHIFT))] {
        let event = horizon_input::Event {
            time: 0.5,
            event: horizon_input::InputEvent::Key {
                key: Key::A,
                down: true,
                repeat: false,
            },
            modifiers: Modifiers {
                shift: held,
                ..Default::default()
            },
            mouse: glam::Vec2::ZERO,
        };
        let wire = InputEvent::from_horizon(&event).unwrap();
        assert_eq!(wire.modifiers, bits);
        assert_eq!(wire.has_modifier_snapshot, Some(true));
        let back = wire.to_horizon().unwrap();
        assert_eq!(back.modifiers.shift, held);
    }
}

#[test]
fn a_mask_given_to_a_key_constructor_is_a_snapshot_and_none_is_not() {
    assert_eq!(
        InputEvent::key_down("A", SHIFT).has_modifier_snapshot,
        Some(true)
    );
    assert_eq!(
        InputEvent::key_up("A", CONTROL).has_modifier_snapshot,
        Some(true)
    );
    assert_eq!(InputEvent::key_down("A", 0).has_modifier_snapshot, None);
}
