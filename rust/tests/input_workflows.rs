//! Input workflows through a real `GameEngine`, on the public API only: scripted keys and their
//! quit at several frame rates (including a frame that stalls longer than the hold), focus
//! lost mid-hold, the mouse, wheel and text over fixed steps, a DPI change, touch, pressure and
//! gestures, the keyboard as a gamepad, and a gamepad's dead zone and reconnect.
//!
//! No window, no GPU, no real device and no timing: every frame is `GameEngine::tick(dt)` with
//! the delta the test chooses and every event is pushed with `push_input`. What a scene sees is
//! recorded as it reads it, at its `update`, which is when a game reads input.
//!
//! The C# counterparts are `Horizon.Tests/Core/PlatformInputTests.cs` (short taps, scripted chords
//! between slow ticks, cancel, wheel), `QueuedGamepadTests.cs` (dead zone, reconnect) and
//! `InputManagerGamepadsTests.cs`.
//!
//! Not covered here, and not coverable without hardware: a physical keyboard, mouse, touch screen
//! or pad, and rumble (the motors are only set, never felt).
#![cfg(not(target_arch = "wasm32"))]

use horizon::input::{
    GamepadInput, GamepadSnapshot, InputScript, KeyboardGamepad, Phase, Pointer, Scroll,
};
use horizon::prelude::*;

#[derive(Debug, Clone, Default)]
struct Sample {
    focused: bool,
    down: Vec<Key>,
    pressed: Vec<Key>,
    released: Vec<Key>,
    mouse: Vec2,
    mouse_delta: Vec2,
    left: (bool, bool, bool),
    scroll: Vec2,
    text: String,
    touches: Vec<(u64, bool, bool, bool)>,
    touch_count: usize,
    pinch: f32,
    rotation: f32,
    pressure: f32,
    pad: Option<PadSeen>,
    keyboard_pad_a: (bool, bool),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct PadSeen {
    connected: bool,
    id: u64,
    left: Vec2,
    up_down: bool,
    up_pressed: bool,
    a_down: bool,
}

#[derive(Default)]
struct Record(Vec<Sample>);

struct Probe;
impl Scene for Probe {
    fn update(&mut self, c: &mut SceneContext<'_>, _: f32) {
        let i = c.input;
        let sample = Sample {
            focused: i.focused,
            down: i.keys_down().collect(),
            pressed: Key::ALL.iter().copied().filter(|k| i.pressed(*k)).collect(),
            released: Key::ALL
                .iter()
                .copied()
                .filter(|k| i.released(*k))
                .collect(),
            mouse: i.mouse,
            mouse_delta: i.mouse_delta,
            left: {
                let b = i.button(MouseButton::Left);
                (b.down, b.pressed, b.released)
            },
            scroll: i.scroll,
            text: i.text.clone(),
            touches: i
                .touches()
                .iter()
                .map(|t| (t.id, t.was_pressed, t.was_released, t.was_cancelled))
                .collect(),
            touch_count: i.touch_count(),
            pinch: i.gestures().pinch_factor(),
            rotation: i.gestures().rotation(),
            pressure: i.gestures().pressure(),
            pad: i.gamepads.slot(0).map(|p| PadSeen {
                connected: p.is_connected(),
                id: p.id,
                left: p.state.left_stick,
                up_down: p.is_down(GamepadInput::LeftStickUp),
                up_pressed: p.was_pressed(GamepadInput::LeftStickUp),
                a_down: p.is_down(GamepadInput::A),
            }),
            keyboard_pad_a: i
                .gamepads
                .slot_by_id(KeyboardGamepad::DEFAULT_ID)
                .map_or((false, false), |p| {
                    (p.is_down(GamepadInput::A), p.was_pressed(GamepadInput::A))
                }),
        };
        c.resources.get_or_default::<Record>().0.push(sample);
    }
}

fn engine() -> GameEngine {
    let mut engine = GameEngine::new(EngineConfig::default());
    engine.start(Probe);
    engine
}

fn seen(engine: &GameEngine) -> &[Sample] {
    &engine.resources.get::<Record>().expect("a frame ran").0
}

/// The script of the native hello_game sample run: D for 0.53 s and W for 0.34 s, F twice, A for
/// a while, then quit.
fn sample_script() -> InputScript {
    let (script, problems) = InputScript::parse(
        "5.2 hold key:D 0.53\n6.2 hold key:W 0.34\n8.2 tap key:F\n10.2 tap key:F\n\
         12.8 hold key:A 1.5\n15.5 quit\n",
    );
    assert!(problems.is_empty(), "{problems:?}");
    script
}

fn frames_with(samples: &[Sample], key: Key) -> usize {
    samples.iter().filter(|s| s.down.contains(&key)).count()
}
fn presses_of(samples: &[Sample], key: Key) -> usize {
    samples.iter().filter(|s| s.pressed.contains(&key)).count()
}
fn releases_of(samples: &[Sample], key: Key) -> usize {
    samples.iter().filter(|s| s.released.contains(&key)).count()
}

#[test]
fn a_script_is_seen_at_every_frame_rate_even_a_stall_longer_than_the_hold() {
    // 1/60 is a display, 0.25 an idle program (the engine's largest step), 0.6 and 2.5 s are a
    // frame that stalled (a screenshot, a pipeline being built).
    for frame in [1. / 60., 0.1, 0.25, 0.6, 2.5] {
        let mut engine = engine().with_input_script(sample_script());
        let mut clock = 0.;
        let mut quit_at = None;
        for _ in 0..20_000 {
            engine.tick(frame as f32);
            clock += frame;
            if engine.exiting() {
                quit_at = Some(clock);
                break;
            }
        }
        let quit_at = quit_at.unwrap_or_else(|| panic!("{frame}: the script never quit"));
        assert!(
            (15.5 - 1e-3..15.5 + frame + 1e-3).contains(&quit_at),
            "{frame}: quit at {quit_at}, not at 15.5"
        );
        let all = seen(&engine);
        for key in [Key::D, Key::W, Key::F, Key::A] {
            assert!(
                presses_of(all, key) >= 1,
                "{frame}: {key:?} was never pressed"
            );
            assert!(
                frames_with(all, key) >= 1,
                "{frame}: {key:?} was never down at a frame"
            );
        }
        assert_eq!(presses_of(all, Key::D), 1, "{frame}");
        assert_eq!(presses_of(all, Key::W), 1, "{frame}");
        assert_eq!(presses_of(all, Key::F), 2, "{frame}");
        assert_eq!(presses_of(all, Key::A), 1, "{frame}");
        // Nothing is left down once the script is over (one more frame lets go of the rest).
        engine.tick(frame as f32);
        engine.tick(frame as f32);
        let last = seen(&engine).last().unwrap();
        assert!(last.down.is_empty(), "{frame}: stuck {:?}", last.down);
    }
}

#[test]
fn a_hold_that_fits_the_frames_is_down_for_as_long_as_it_is_held() {
    let mut engine = engine().with_input_script(sample_script());
    for _ in 0..(14 * 60) {
        engine.tick(1. / 60.);
    }
    let all = seen(&engine);
    // D was held 0.53 s: 32 frames of 1/60 s, give or take the frame that lets go.
    let d = frames_with(all, Key::D);
    assert!((31..=34).contains(&d), "D down for {d} frames");
    let w = frames_with(all, Key::W);
    assert!((20..=22).contains(&w), "W down for {w} frames");
    assert_eq!(presses_of(all, Key::D), 1);
    assert_eq!(releases_of(all, Key::D), 1);
}

#[test]
fn focus_lost_mid_hold_lets_go_and_the_script_resumes_when_focus_is_back() {
    let mut script = InputScript::new();
    script.hold_key(0.2, Key::D, 3.0);
    let mut engine = engine().with_input_script(script);
    for _ in 0..30 {
        engine.tick(1. / 60.);
    }
    assert!(seen(&engine).last().unwrap().down.contains(&Key::D));

    engine.push_input(InputEvent::Focus(false));
    for _ in 0..10 {
        engine.tick(1. / 60.);
    }
    let blur = &seen(&engine)[30..];
    assert!(
        blur.iter().all(|s| !s.focused),
        "unfocused for those frames"
    );
    assert!(
        blur.iter().all(|s| !s.down.contains(&Key::D)),
        "the window is without focus: nothing is pressed for it"
    );
    assert_eq!(
        releases_of(blur, Key::D),
        1,
        "the loss of focus is a release"
    );

    engine.push_input(InputEvent::Focus(true));
    engine.tick(1. / 60.);
    let back = seen(&engine).last().unwrap();
    assert!(back.focused);
    assert!(
        back.down.contains(&Key::D),
        "the hold the script still has comes back with focus"
    );
}

#[test]
fn a_hold_that_ended_while_the_window_was_unfocused_does_not_come_back() {
    let mut script = InputScript::new();
    script.hold_key(0.1, Key::D, 0.5);
    let mut engine = engine().with_input_script(script);
    for _ in 0..10 {
        engine.tick(1. / 60.);
    }
    engine.push_input(InputEvent::Focus(false));
    for _ in 0..60 {
        engine.tick(1. / 60.);
    }
    engine.push_input(InputEvent::Focus(true));
    for _ in 0..5 {
        engine.tick(1. / 60.);
    }
    let all = seen(&engine);
    assert!(!all.last().unwrap().down.contains(&Key::D));
}

#[test]
fn a_real_key_that_was_down_before_focus_was_lost_is_not_revived() {
    let mut engine = engine();
    engine.push_input(InputEvent::key(Key::Q, true));
    engine.tick(1. / 60.);
    assert!(seen(&engine).last().unwrap().down.contains(&Key::Q));
    engine.push_input(InputEvent::Focus(false));
    engine.push_input(InputEvent::Focus(true));
    for _ in 0..3 {
        engine.tick(1. / 60.);
    }
    let all = seen(&engine);
    assert!(all[1].released.contains(&Key::Q));
    assert!(all.iter().skip(1).all(|s| !s.down.contains(&Key::Q)));
}

#[test]
fn a_tap_pushed_between_two_frames_is_pressed_once_and_let_go_a_frame_later_by_the_pad_only() {
    // A real key down and up inside one frame: `pressed` and `released` both, `down` not (the
    // documented contract of `InputState`); the keyboard pad keeps such a tap, as in C#.
    let mut engine = engine().with_keyboard_gamepad();
    engine.push_input(InputEvent::key(Key::Space, true));
    engine.push_input(InputEvent::key(Key::Space, false));
    engine.tick(1. / 60.);
    engine.tick(1. / 60.);
    let all = seen(&engine);
    assert!(all[0].pressed.contains(&Key::Space) && all[0].released.contains(&Key::Space));
    assert!(!all[0].down.contains(&Key::Space));
    assert_eq!(all[0].keyboard_pad_a, (true, true), "the pad kept the tap");
    assert_eq!(all[1].keyboard_pad_a, (false, false));
}

#[test]
fn mouse_wheel_text_and_quit_over_fixed_steps() {
    let mut engine = engine();
    let steps: Vec<Vec<InputEvent>> = vec![
        vec![InputEvent::moved(vec2(10., 10.))],
        vec![InputEvent::moved(vec2(14., 13.))],
        vec![InputEvent::mouse(MouseButton::Left, true, vec2(14., 13.))],
        vec![InputEvent::mouse(MouseButton::Left, false, vec2(14., 13.))],
        vec![InputEvent::Scroll(Scroll::lines(vec2(0., -2.)))],
        vec![InputEvent::Text("héllo".into())],
        vec![InputEvent::Text("a".into()), InputEvent::Text("b".into())],
        vec![
            InputEvent::mouse(MouseButton::Left, true, vec2(20., 20.)),
            InputEvent::mouse(MouseButton::Left, false, vec2(20., 20.)),
        ],
        vec![],
    ];
    for events in steps {
        for event in events {
            engine.push_input(event);
        }
        engine.tick(1. / 60.);
    }
    let all = seen(&engine);
    assert_eq!(
        all[0].mouse_delta,
        Vec2::ZERO,
        "the first position is not motion"
    );
    assert_eq!(all[1].mouse_delta, vec2(4., 3.));
    assert_eq!(all[1].mouse, vec2(14., 13.));
    assert_eq!(all[2].left, (true, true, false));
    assert_eq!(all[3].left, (false, false, true));
    assert_eq!(all[4].scroll, vec2(0., -2.));
    assert_eq!(all[5].scroll, Vec2::ZERO, "the wheel lasts one frame");
    assert_eq!(all[5].text, "héllo");
    assert_eq!(all[6].text, "ab");
    assert_eq!(all[7].text, "");
    assert_eq!(
        all[7].left,
        (false, true, true),
        "a click inside one frame keeps both edges"
    );
    assert_eq!(all[8].left, (false, false, false));
    assert!(!engine.exiting());
    engine.exit();
    assert!(engine.exiting());
}

#[test]
fn a_dpi_change_is_not_mouse_motion() {
    let mut engine = engine();
    engine.push_input(InputEvent::moved(vec2(100., 100.)));
    engine.tick(1. / 60.);
    // The window moves to a display twice as dense: the same spot is in other coordinates.
    engine.resize([2000, 1200], 2.);
    engine.push_input(InputEvent::moved(vec2(300., 300.)));
    engine.tick(1. / 60.);
    engine.push_input(InputEvent::moved(vec2(310., 300.)));
    engine.tick(1. / 60.);
    let all = seen(&engine);
    assert_eq!(
        all[1].mouse_delta,
        Vec2::ZERO,
        "no jump from the rebased cursor"
    );
    assert_eq!(all[1].mouse, vec2(300., 300.));
    assert_eq!(all[2].mouse_delta, vec2(10., 0.));
    assert_eq!(engine.scale_factor(), 2.);
    assert_eq!(engine.viewport().size(), vec2(1000., 600.));
}

#[test]
fn losing_focus_cancels_buttons_keys_and_touches_and_the_cursor_is_rebased_on_return() {
    let mut engine = engine();
    engine.push_input(InputEvent::moved(vec2(10., 10.)));
    engine.push_input(InputEvent::mouse(MouseButton::Left, true, vec2(10., 10.)));
    engine.push_input(InputEvent::key(Key::ShiftLeft, true));
    engine.push_input(InputEvent::Pointer(Pointer::touch(
        3,
        Phase::Down,
        vec2(50., 50.),
        0.5,
    )));
    engine.tick(1. / 60.);
    assert_eq!(seen(&engine)[0].touch_count, 1);

    engine.push_input(InputEvent::Focus(false));
    engine.tick(1. / 60.);
    let cancelled = &seen(&engine)[1];
    assert!(!cancelled.focused);
    assert_eq!(cancelled.left, (false, false, true));
    assert!(cancelled.released.contains(&Key::ShiftLeft));
    assert_eq!(cancelled.touch_count, 0);
    assert!(
        cancelled.touches.iter().any(|t| t.0 == 3 && t.2 && t.3),
        "the contact is cancelled"
    );

    // Back, the cursor is somewhere else: that is not motion.
    engine.push_input(InputEvent::Focus(true));
    engine.push_input(InputEvent::moved(vec2(400., 300.)));
    engine.tick(1. / 60.);
    let back = &seen(&engine)[2];
    assert!(back.focused);
    assert_eq!(back.mouse_delta, Vec2::ZERO);
    assert_eq!(back.mouse, vec2(400., 300.));
}

#[test]
fn touch_pressure_and_gestures_reach_the_scene_bounded() {
    let mut engine = engine();
    engine.push_input(InputEvent::Pointer(Pointer::touch(
        1,
        Phase::Down,
        vec2(5., 5.),
        1.7,
    )));
    engine.push_input(InputEvent::Pointer(Pointer::touch(
        2,
        Phase::Down,
        vec2(9., 5.),
        0.25,
    )));
    engine.push_input(InputEvent::Magnify(0.2));
    engine.push_input(InputEvent::Rotate(0.5));
    engine.push_input(InputEvent::Pressure {
        stage: 2,
        pressure: 3.0,
    });
    engine.tick(1. / 60.);
    engine.push_input(InputEvent::Pointer(Pointer::touch(
        1,
        Phase::Up,
        vec2(5., 5.),
        0.,
    )));
    engine.push_input(InputEvent::Pointer(Pointer::touch(
        2,
        Phase::Cancel,
        vec2(9., 5.),
        0.,
    )));
    engine.tick(1. / 60.);
    engine.tick(1. / 60.);
    let all = seen(&engine);
    assert_eq!(all[0].touch_count, 2);
    assert!(all[0].touches.iter().all(|t| t.1 && !t.2));
    assert!(all[0].pinch > 1.0 && all[0].pinch.is_finite());
    assert_eq!(all[0].rotation, 0.5);
    assert!(
        (0.0..=1.0).contains(&all[0].pressure),
        "force is bounded, got {}",
        all[0].pressure
    );
    // Both contacts are gone, one let go and one cancelled, each heard of once.
    assert_eq!(all[1].touch_count, 0);
    assert!(all[1].touches.iter().any(|t| t.0 == 1 && t.2 && !t.3));
    assert!(all[1].touches.iter().any(|t| t.0 == 2 && t.2 && t.3));
    assert!(all[2].touches.is_empty(), "the edge lasts one frame");
    assert_eq!(all[2].pinch, 1.0, "gestures last one frame");
    assert_eq!(all[2].rotation, 0.0);
}

#[test]
fn the_keyboard_as_a_gamepad_follows_the_keys_and_is_taken_away_on_focus_loss() {
    let mut engine = engine().with_keyboard_gamepad();
    engine.tick(1. / 60.);
    engine.push_input(InputEvent::key(Key::Space, true));
    engine.tick(1. / 60.);
    engine.tick(1. / 60.);
    engine.push_input(InputEvent::Focus(false));
    engine.tick(1. / 60.);
    let all = seen(&engine);
    assert_eq!(all[0].keyboard_pad_a, (false, false));
    assert_eq!(all[1].keyboard_pad_a, (true, true));
    assert_eq!(
        all[2].keyboard_pad_a,
        (true, false),
        "held, not pressed again"
    );
    assert_eq!(
        all[3].keyboard_pad_a.0, false,
        "focus lost releases the key and so the pad button"
    );
}

#[test]
fn a_gamepad_dead_zone_and_a_reconnect_through_the_engine() {
    let mut engine = engine();
    let pad = 77;
    engine.push_input(InputEvent::GamepadConnected {
        id: pad,
        name: "Controller".into(),
    });
    // Inside the dead zone: nothing pressed, the stick reads zero.
    engine.push_input(InputEvent::GamepadState {
        id: pad,
        state: GamepadSnapshot {
            left_stick: vec2(0.1, -0.1),
            ..Default::default()
        },
    });
    engine.tick(1. / 60.);
    // Past it: a direction is pressed once, then held.
    engine.push_input(InputEvent::GamepadState {
        id: pad,
        state: GamepadSnapshot {
            left_stick: vec2(0., 0.9),
            ..Default::default()
        },
    });
    engine.tick(1. / 60.);
    engine.tick(1. / 60.);
    // A neutral sample lets go of everything.
    engine.push_input(InputEvent::GamepadState {
        id: pad,
        state: GamepadSnapshot::holding(&[GamepadInput::A]),
    });
    engine.tick(1. / 60.);
    engine.push_input(InputEvent::GamepadDisconnected(pad));
    engine.tick(1. / 60.);
    // The same pad comes back under the same id: its slot again, nothing held over.
    engine.push_input(InputEvent::GamepadConnected {
        id: pad,
        name: "Controller".into(),
    });
    engine.tick(1. / 60.);
    let all = seen(&engine);
    let pad_at = |i: usize| all[i].pad.expect("a pad in slot 0");
    assert_eq!(pad_at(0).left, Vec2::ZERO);
    assert!(!pad_at(0).up_down);
    assert!(pad_at(1).up_down && pad_at(1).up_pressed);
    assert!(pad_at(2).up_down && !pad_at(2).up_pressed);
    assert!(pad_at(3).a_down && !pad_at(3).up_down);
    assert!(!pad_at(4).connected && !pad_at(4).a_down);
    let again = pad_at(5);
    assert!(again.connected && again.id == pad && !again.a_down && !again.up_down);
}
