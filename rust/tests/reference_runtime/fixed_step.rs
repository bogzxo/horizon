//! Fixed-step simulation, interpolation, pause and input edge delivery while catching up.
//!
//! C# reference: `Horizon.Tests/Core/SimulationLoopTests.cs`
//! (`Equal_rates_give_every_tick_one_of_each_with_a_fixed_step`,
//! `Falling_behind_makes_up_for_a_few_ticks_and_lets_the_rest_go`),
//! `Horizon.Tests/Bridge/HorizonPhase7SkylineAndPauseTests.cs`
//! (`SceneManager_Paused_freezes_SceneTime_and_RenderDt_then_Step_and_Unpause_behave_cleanly`,
//! `GameEngine_AdvanceRuntime_keeps_TotalTime_in_sync_when_stepped_while_paused`) and
//! `Horizon.Tests/Core/PlatformInputTests.cs`
//! (`Mouse_live_state_updates_before_the_tick_and_short_click_survives`,
//! `Wheel_accumulates_for_one_tick`).
//!
//! The C# loop ticks at 100/120 Hz; here the engine's fixed rate is 64 or 128 Hz so that
//! every time in a test is exact in binary floating point and nothing depends on rounding.
use crate::fixtures::*;
use horizon::input::Scroll;
use horizon::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// C# `Equal_rates_give_every_tick_one_of_each_with_a_fixed_step`: one tick per step, every
/// step the same length, and after one second of them the scene has lived one second.
#[test]
fn equal_rates_give_every_tick_one_fixed_step_of_the_same_length() {
    let log = Log::default();
    let (a, stats) = Probe::new("a", &log);
    let mut e = engine(128);
    e.start(a);

    for _ in 0..128 {
        e.tick(1. / 128.);
    }

    assert_eq!(stats.fixed.get(), 128);
    assert_eq!(stats.updates.get(), 128);
    assert!(stats.fixed_dt.borrow().iter().all(|&dt| dt == 1. / 128.));
    assert!(stats.update_dt.borrow().iter().all(|&dt| dt == 1. / 128.));
    assert_eq!(stats.time.get(), 1.0);
    assert_eq!(e.total_time, 1.0);
    assert_eq!(e.runtime, 1.0);
}

/// Time that is not a whole step is carried, and what is left over is how far between
/// two steps the frame is drawn (`Frame::interpolation`). 0.0234375 s is one and a half
/// 64 Hz steps.
#[test]
fn the_remainder_of_a_step_is_the_interpolation_of_the_frame() {
    let log = Log::default();
    let (a, stats) = Probe::new("a", &log);
    let mut e = engine(64);
    e.start(a);

    e.tick(0.0234375);
    assert_eq!(stats.fixed.get(), 1);
    assert_eq!(e.frame().interpolation, 0.5);

    // The half left plus another one and a half is exactly two steps.
    e.tick(0.0234375);
    assert_eq!(stats.fixed.get(), 3);
    assert_eq!(e.frame().interpolation, 0.0);
    assert_eq!(*stats.draw_alpha.borrow(), [0.5, 0.0]);
}

/// Update runs once a tick before the fixed steps, which run as many times as are due.
#[test]
fn update_runs_once_then_the_fixed_steps_as_many_as_are_due() {
    let log = Log::default();
    let (a, stats) = Probe::new("a", &log);
    let mut e = engine(64);
    e.start(a);

    e.tick(0.03125);

    assert_eq!(*stats.order.borrow(), ["update", "fixed", "fixed"]);
    assert_eq!(*stats.update_dt.borrow(), [0.03125]);
    assert_eq!(*stats.fixed_dt.borrow(), [0.015625, 0.015625]);
}

/// C# `Falling_behind_makes_up_for_a_few_ticks_and_lets_the_rest_go`: after a long stall
/// (C# a whole second, here a clamped quarter second of the whole second) at most the
/// catch-up cap of steps (C# `MAX_CATCH_UP` 4) are made up, the rest is let go, and the
/// engine carries on at its rate, not in a rush.
#[test]
fn a_long_stall_makes_up_the_cap_and_lets_the_rest_go() {
    let log = Log::default();
    let (a, stats) = Probe::new("a", &log);
    let mut e = engine_with(64, 4);
    e.start(a);

    e.tick(1.0);
    assert_eq!(stats.fixed.get(), 4, "C#: made = 4, in 1..=4");
    // The wall clock kept the whole second, the simulation only a clamped quarter of it.
    assert_eq!(e.runtime, 1.0);
    assert_eq!(e.total_time, 0.25);
    assert_eq!(e.frame().dt, 0.25);

    e.tick(0.015625);
    assert_eq!(stats.fixed.get() - 4, 1, "one step, at its rate");
}

/// C# `GameEngine_AdvanceRuntime_*` and `SceneManager_Paused_freezes_SceneTime_*`. A paused
/// engine does not update or step its scenes and their time stands still; `step()` runs
/// exactly one update and one fixed step and stays paused, none of it leaks into the ticks
/// after, and unpausing resumes normally.
#[test]
fn pause_freezes_the_scene_and_a_step_runs_exactly_one_tick() {
    let log = Log::default();
    let (a, stats) = Probe::new("a", &log);
    let mut e = engine(64);
    e.start(a);

    // C# `UpdateState(0.05f)`: scene time advances by the update.
    e.tick(0.046875);
    assert_eq!(stats.updates.get(), 1);
    assert_eq!(stats.time.get(), 0.046875);
    let before = stats.fixed.get();

    // Paused: repeated ticks do nothing to the scene (C# `StateTicks` stays 1, `Time` 0.05).
    e.scenes.paused = true;
    e.tick(0.5);
    e.tick(0.5);
    assert_eq!(stats.updates.get(), 1);
    assert_eq!(stats.fixed.get(), before);
    assert_eq!(e.scenes.time(), 0.046875);

    // C# `TimeScale = 2; Step(); UpdateState(0.01f)`: one tick, still paused, time moved on.
    e.time_scale = 2.0;
    e.scenes.step();
    e.tick(0.015625);
    assert!(e.scenes.paused);
    assert_eq!(stats.updates.get(), 2);
    assert_eq!(stats.fixed.get(), before + 1);
    assert!(e.scenes.time() > 0.046875);

    // C# "pending step accumulator does NOT leak": the next paused tick is a no-op.
    let frozen = e.scenes.time();
    e.tick(0.015625);
    assert_eq!(stats.updates.get(), 2);
    assert_eq!(stats.fixed.get(), before + 1);
    assert_eq!(e.scenes.time(), frozen);

    // Unpausing resumes advancing normally.
    e.time_scale = 1.0;
    e.scenes.paused = false;
    e.tick(0.015625);
    assert_eq!(stats.updates.get(), 3);
    assert!(e.scenes.time() > frozen);
    assert_eq!(stats.fixed.get(), before + 2);
}

/// C# `SceneManager_Paused_freezes_SceneTime_and_RenderDt_*`: while paused the scene is
/// drawn with a delta of zero (`Assert.Equal(0.0f, scene.LastRenderDt)`) so animation
/// driven by the draw delta stands still, and with the real one again once unpaused
/// (`Assert.Equal(0.016f, scene.LastRenderDt, 4)`).
///
/// Known to be at odds with the engine today: `GameEngine::tick` sets `Frame::dt` to the
/// clamped elapsed time whether the engine is paused or not.
#[test]
fn a_paused_frame_is_drawn_with_a_delta_of_zero() {
    let log = Log::default();
    let (a, stats) = Probe::new("a", &log);
    let mut e = engine(64);
    e.start(a);

    e.tick(0.03125);
    e.scenes.paused = true;
    e.tick(0.25);
    e.scenes.paused = false;
    e.tick(0.015625);

    assert_eq!(*stats.draw_dt.borrow(), [0.03125, 0.0, 0.015625]);
}

/// C# `TimeScale` in `SceneManager.UpdateState`: the scene's update delta and the number
/// of fixed steps follow the time scale, the real clock does not.
#[test]
fn the_time_scale_scales_the_update_the_steps_and_the_scene_clock() {
    let log = Log::default();
    let (a, stats) = Probe::new("a", &log);
    let mut e = engine(64);
    e.start(a);
    e.time_scale = 2.0;

    e.tick(0.015625);

    assert_eq!(*stats.update_dt.borrow(), [0.03125]);
    assert_eq!(stats.fixed.get(), 2);
    assert_eq!(stats.time.get(), 0.03125);
    assert_eq!(e.runtime, 0.015625);
    assert_eq!(e.total_time, 0.03125);
}

/// A world drawn by a 2D scene is drawn between the last two fixed steps, by the
/// interpolation of the frame: the entity moves 10 along x each step, a tick of one and
/// a half steps draws it halfway between the poses of the last two steps, and a paused
/// engine keeps drawing the same pose instead of jittering.
#[test]
fn a_2d_scene_draws_the_world_between_the_last_two_fixed_steps() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let fixed = Rc::new(Cell::new(0));
    let mut e = engine(64);
    let scene = Scene2D::new(Mover::new(10., &seen, &fixed), &e.config);
    e.start(scene);

    // Poses: 0 at start, 10 after the first step. Half way between: 5.
    e.tick(0.0234375);
    assert_eq!(fixed.get(), 1);
    assert_eq!(seen.borrow().last(), Some(&5.0));

    // Two more steps (20, 30), the frame sits on the pose before the last: 20.
    e.tick(0.0234375);
    assert_eq!(fixed.get(), 3);
    assert_eq!(seen.borrow().last(), Some(&20.0));

    // No step is due, the frame stays where the clock was: still 20.
    e.tick(0.);
    assert_eq!(seen.borrow().last(), Some(&20.0));

    // Half a step on is half way between 20 and 30.
    e.tick(0.0078125);
    assert_eq!(fixed.get(), 3);
    assert_eq!(seen.borrow().last(), Some(&25.0));

    // Paused, the same pose is drawn however long the frame is.
    e.scenes.paused = true;
    e.tick(0.1);
    e.tick(0.1);
    assert_eq!(fixed.get(), 3);
    assert_eq!(&seen.borrow()[seen.borrow().len() - 3..], [25.0, 25.0, 25.0]);
}

/// Input edges are delivered once, to the first fixed step of a tick, and a catch-up
/// step after it sees the held state without them: a press, a release, a click, typed
/// text or a wheel turn is not replayed. C# `Mouse_live_state_updates_before_the_tick_and_short_click_survives`
/// (the short click is seen), `Wheel_accumulates_for_one_tick` (1.5 and -0.5 notches are 1.0)
/// and `A_scripted_chord_between_two_slow_ticks_is_still_pressed_in_order` (a tap shorter
/// than a tick is still pressed, here also released, in the one tick).
#[test]
fn catch_up_steps_do_not_replay_edges_text_or_wheel_turns() {
    let log = Log::default();
    let (a, stats) = Probe::new("a", &log);
    let mut e = engine(64);
    e.start(a);
    e.tick(0.);

    e.push_input(InputEvent::key(Key::W, true));
    e.push_input(InputEvent::key(Key::A, true));
    e.push_input(InputEvent::key(Key::A, false));
    e.push_input(InputEvent::Text("é".into()));
    e.push_input(InputEvent::Scroll(Scroll::lines(vec2(0., 1.5))));
    e.push_input(InputEvent::Scroll(Scroll::lines(vec2(0., -0.5))));
    e.push_input(InputEvent::moved(vec2(10., 25.)));
    e.push_input(InputEvent::mouse(MouseButton::Left, true, vec2(15., 25.)));
    e.push_input(InputEvent::mouse(MouseButton::Left, false, vec2(17., 25.)));
    stats.update_input.borrow_mut().clear();
    stats.fixed_input.borrow_mut().clear();

    e.tick(0.046875);

    let live = Sample {
        pressed_a: true,
        released_a: true,
        down_a: false,
        down_w: true,
        text: "é".into(),
        scroll_y: 1.0,
        left_pressed: true,
        left_released: true,
        mouse_delta_x: 7.,
    };
    let steady = Sample {
        pressed_a: false,
        released_a: false,
        down_a: false,
        down_w: true,
        text: String::new(),
        scroll_y: 0.,
        left_pressed: false,
        left_released: false,
        mouse_delta_x: 0.,
    };
    assert_eq!(*stats.update_input.borrow(), [live.clone()]);
    assert_eq!(*stats.fixed_input.borrow(), [live, steady.clone(), steady]);

    // The next tick starts from the held state: the edges are gone for everybody.
    e.tick(0.015625);
    let after = Sample {
        down_w: true,
        ..Sample::default()
    };
    assert_eq!(stats.update_input.borrow().last(), Some(&after));
    assert_eq!(stats.fixed_input.borrow().last(), Some(&after));
}
