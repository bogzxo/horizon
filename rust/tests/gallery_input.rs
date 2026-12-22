//! Exercise the same event observer as the TouchInput gallery.
#[path = "../examples/gallery2d/touch_log.rs"]
mod touch_log;
use horizon::{
    input::{Phase, Pointer, Scroll},
    prelude::*,
};
use touch_log::TouchLog;

#[test]
fn replay_keeps_event_time_modifiers_distance_and_unicode_tail() {
    let mut input = InputState::default();
    let mut log = TouchLog::default();
    let sample = "λ".repeat(42);
    for (frame, events) in [
        vec![
            InputEvent::mouse(MouseButton::Left, true, vec2(0., 0.)),
            InputEvent::moved(vec2(3., 4.)),
            InputEvent::key(Key::ControlLeft, true),
        ],
        vec![
            InputEvent::key(Key::A, true),
            InputEvent::key(Key::A, false),
            InputEvent::key(Key::ControlLeft, false),
            InputEvent::moved(vec2(6., 8.)),
            InputEvent::mouse(MouseButton::Left, false, vec2(6., 8.)),
            InputEvent::Scroll(Scroll::lines(vec2(0., -2.))),
            InputEvent::Text(sample),
        ],
    ]
    .into_iter()
    .enumerate()
    {
        for (i, event) in events.into_iter().enumerate() {
            input.push_at(frame as f64 + i as f64 * 0.01, event);
        }
        for event in input.events() {
            log.observe(event);
        }
        input.end_frame();
    }
    let display = log.summary();
    assert!(display.contains("drag 10px"));
    assert!(display.contains("wheel -2.0"));
    assert!(display.contains("Ctrl+A"));
    assert!(display.contains(&format!("text 1 {}  ", "λ".repeat(40))));
}

#[test]
fn cancelling_a_touch_does_not_increment_the_mouse_counter() {
    let mut input = InputState::default();
    for phase in [Phase::Down, Phase::Move, Phase::Cancel] {
        input.push(InputEvent::Pointer(Pointer::touch(
            7,
            phase,
            vec2(12., 34.),
            0.4,
        )));
    }
    let mut log = TouchLog::default();
    for e in input.events() {
        log.observe(e);
    }
    let display = log.summary();
    assert!(display.contains("Down 1 (mouse 0)  up 0  cancel 1"));
    assert!(display.contains("Cancel Touch #7"));
}
