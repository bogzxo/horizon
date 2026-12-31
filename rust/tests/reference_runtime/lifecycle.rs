//! Scene stack and lifecycle changes.
//!
//! C# reference: `Horizon.Tests/Core/SceneReplacementTests.cs`,
//! `Horizon.Tests/Core/Pass1CoreImprovementsTests.cs` (`SceneManager_dispose_cleans_up_*`,
//! `SceneManager_clears_IsLeaving_*`) and `Horizon.Tests/Core/SimulationLoopTests.cs`
//! (`Resynchronizing_*`, a scene change makes the loop forget the time it stood still).
//!
//! Not portable, see the report: `SetSceneSafely` (candidate warm-up, failure callback,
//! rollback to the active scene), `IsWarmupDraw`, `IsLeaving`, `CollectAfterChange` and
//! `AssetScope` have no Rust counterpart, so the four `Failed_*`/`Rejected_*`/
//! `Strict_scene_change_*` C# tests and the success half of the warm-up test have no
//! Rust form yet.
use crate::fixtures::*;
use horizon::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

/// C# `SceneReplacementTests.Successful_replacement_commits_after_warmup_and_rebind`:
/// the candidate is shown once, the generation moves by one and the replaced scene is
/// disposed once (`Assert.Equal(1, candidate.Shows)`, `generation + 1`, `active.Disposals == 1`).
#[test]
fn replace_sets_up_the_new_scene_and_retires_the_old_one_once() {
    let log = Log::default();
    let (a, a_stats) = Probe::new("a", &log);
    let (b, b_stats) = Probe::new("b", &log);
    let mut e = engine(64);
    e.start(a);
    assert_eq!(take(&log), ["a:initialize", "a:shown"]);
    let generation = e.scenes.generation;

    e.scenes.commands.set_scene(b);
    e.tick(0.);

    assert_eq!(take(&log), ["b:initialize", "b:shown", "a:drop"]);
    assert_eq!(e.scenes.generation, generation + 1);
    assert_eq!(a_stats.drops.get(), 1);
    assert_eq!(a_stats.updates.get(), 0, "the old scene never runs again");
    assert_eq!(b_stats.updates.get(), 1, "the new scene runs in the same tick");
    assert_eq!(e.scenes.depth(), 0);
}

/// C# `SceneReplacementTests.Failed_replacement_disposes_candidate_and_keeps_scene_and_stack`
/// (the part that holds without a failing candidate): a scene pushed over another leaves it
/// suspended and untouched (`Assert.True(below.IsSuspended)`, `Assert.Equal(1, scenes.Depth)`),
/// and popping it brings the one below back.
#[test]
fn push_suspends_the_scene_below_and_pop_resumes_it() {
    let log = Log::default();
    let (a, a_stats) = Probe::new("a", &log);
    let (b, b_stats) = Probe::new("b", &log);
    let mut e = engine(64);
    e.start(a);
    take(&log);

    e.scenes.commands.push(b, SceneBelow::Suspended);
    e.tick(0.);
    assert_eq!(take(&log), ["a:suspended", "b:initialize", "b:shown"]);
    assert_eq!(e.scenes.depth(), 1);
    assert!(e.scenes.can_pop());

    e.tick(0.);
    e.tick(0.);
    assert_eq!(a_stats.updates.get(), 0, "a suspended scene is not updated");
    assert_eq!(b_stats.updates.get(), 3);
    assert_eq!(a_stats.draws.get(), 0, "and not drawn");

    let generation = e.scenes.generation;
    e.scenes.commands.pop();
    e.tick(0.);
    assert_eq!(take(&log), ["a:resumed", "a:shown", "b:drop"]);
    assert_eq!(e.scenes.generation, generation + 1);
    assert_eq!(b_stats.drops.get(), 1);
    assert_eq!(e.scenes.depth(), 0);
    assert_eq!(a_stats.updates.get(), 1, "a runs again the tick it comes back");
}

/// C# `SceneReplacementTests.Failed_preparation_preserves_a_new_request_from_another_thread`
/// and `Rejected_scene_cannot_leave_a_redirect_queued`: requests are never lost or merged,
/// each is applied by its own change, in the order they were made.
#[test]
fn queued_changes_apply_one_per_tick_in_order() {
    let log = Log::default();
    let (a, _) = Probe::new("a", &log);
    let (b, _) = Probe::new("b", &log);
    let (c, _) = Probe::new("c", &log);
    let mut e = engine(64);
    e.start(a);
    take(&log);

    e.scenes.commands.push(b, SceneBelow::Suspended);
    e.scenes.commands.push(c, SceneBelow::Suspended);
    e.tick(0.);
    assert_eq!(e.scenes.depth(), 1);
    assert_eq!(take(&log), ["a:suspended", "b:initialize", "b:shown"]);
    e.tick(0.);
    assert_eq!(e.scenes.depth(), 2);
    assert_eq!(take(&log), ["b:suspended", "c:initialize", "c:shown"]);
}

/// A pop with nothing below is not a change: the generation, the stack and the scene stay.
/// (C# `SceneManager` has no pop of the only scene; `Depth` stays 0.)
#[test]
fn popping_the_only_scene_changes_nothing() {
    let log = Log::default();
    let (a, a_stats) = Probe::new("a", &log);
    let mut e = engine(64);
    e.start(a);
    take(&log);
    let generation = e.scenes.generation;

    e.scenes.commands.pop();
    e.tick(0.);

    assert!(take(&log).is_empty());
    assert_eq!(e.scenes.generation, generation);
    assert!(!e.scenes.can_pop());
    assert_eq!(a_stats.drops.get(), 0);
    assert_eq!(a_stats.updates.get(), 1);
}

/// C# `SimulationLoopTests.Resynchronizing_forgets_the_time_that_stood_still` and
/// `Resynchronizing_inside_of_a_tick_lets_the_catching_up_go`: the time a scene set up
/// ahead stood still is not caught up with afterwards. With a 64 Hz step, 0.0234375 s
/// is one step and half a step left over; a change throws the half away.
#[test]
fn a_scene_change_drops_the_time_left_over_from_before_it() {
    let log = Log::default();
    let (a, _) = Probe::new("a", &log);
    let (b, b_stats) = Probe::new("b", &log);
    let mut e = engine(64);
    e.start(a);
    e.tick(0.0234375);
    assert_eq!(e.frame().interpolation, 0.5);

    e.scenes.commands.set_scene(b);
    e.tick(0.);
    assert_eq!(b_stats.fixed.get(), 0);
    assert_eq!(e.frame().interpolation, 0.);

    // Half a step on its own is not a step, which it would be with the old half added.
    e.tick(0.0078125);
    assert_eq!(b_stats.fixed.get(), 0);
    e.tick(0.0078125);
    assert_eq!(b_stats.fixed.get(), 1);
}

/// C# `Pass1CoreImprovementsTests.SceneManager_dispose_cleans_up_active_incoming_preloaded_and_retired_scenes_once`:
/// every scene the engine holds (the stack, a scene kept for later and one set up ahead)
/// is let go of exactly once when the engine is, and none before.
#[test]
fn dropping_the_engine_lets_go_of_every_scene_exactly_once() {
    let log = Log::default();
    let (kept, kept_stats) = Probe::new("kept", &log);
    let (a, a_stats) = Probe::new("a", &log);
    let (b, b_stats) = Probe::new("b", &log);
    let (c, c_stats) = Probe::new("c", &log);
    let mut e = engine(64);
    e.start(kept.kept());
    e.tick(0.);

    // Resetting leaves the kept scene behind, still alive for a restore. It leaves once the new one is shown.
    e.scenes.commands.reset_to(a);
    e.tick(0.);
    assert_eq!(
        take(&log),
        ["kept:initialize", "kept:shown", "a:initialize", "a:shown", "kept:left"]
    );
    e.scenes.commands.push(b, SceneBelow::Suspended);
    e.tick(0.);
    e.scenes.commands.preload(c);
    e.tick(0.);
    for stats in [&kept_stats, &a_stats, &b_stats, &c_stats] {
        assert_eq!(stats.drops.get(), 0);
    }

    drop(e);

    for stats in [&kept_stats, &a_stats, &b_stats, &c_stats] {
        assert_eq!(stats.drops.get(), 1);
    }
}

/// A kept scene comes back with its own callbacks, the one it replaces is let go of, and
/// asking for a scene nobody kept is ignored (it is not a change: the generation stays).
/// C# `SceneManager_clears_IsLeaving_when_reselecting_current_scene_before_change_runs`
/// is the nearest C# check that a request for an already present scene is not a change.
#[test]
fn restore_returns_the_kept_scene_and_unknown_restores_are_ignored() {
    let log = Log::default();
    let (kept, kept_stats) = Probe::new("kept", &log);
    let (a, a_stats) = Probe::new("a", &log);
    let mut e = engine(64);
    e.start(kept.kept());
    e.tick(0.);
    e.scenes.commands.reset_to(a);
    e.tick(0.);
    take(&log);

    e.scenes.commands.restore::<Probe>();
    e.tick(0.);
    assert_eq!(take(&log), ["kept:returned", "kept:shown", "a:drop"]);
    assert_eq!(a_stats.drops.get(), 1);
    assert_eq!(kept_stats.drops.get(), 0);

    let generation = e.scenes.generation;
    e.scenes.commands.restore::<Probe>();
    e.tick(0.);
    assert_eq!(e.scenes.generation, generation);
    assert!(take(&log).is_empty());
}

/// C# `SceneManager.Preload` (`Pass1CoreImprovementsTests`): a scene set up ahead is
/// initialized but not shown, taking its place later does not initialize it again, and
/// preloading another lets go of the first.
#[test]
fn a_preloaded_scene_is_initialized_ahead_and_not_again_when_it_takes_over() {
    let log = Log::default();
    let (a, a_stats) = Probe::new("a", &log);
    let (b, b_stats) = Probe::new("b", &log);
    let (c, c_stats) = Probe::new("c", &log);
    let mut e = engine(64);
    e.start(a);
    take(&log);

    e.scenes.commands.preload(b);
    e.tick(0.);
    assert_eq!(take(&log), ["b:initialize"]);
    assert_eq!(b_stats.updates.get(), 0, "set up, but not running");

    e.scenes.commands.preload(c);
    e.tick(0.);
    let logged = take(&log);
    assert!(logged.contains(&"b:drop".to_owned()), "{logged:?}");
    assert!(logged.contains(&"c:initialize".to_owned()), "{logged:?}");
    assert_eq!(b_stats.drops.get(), 1);
    assert_eq!(c_stats.drops.get(), 0);

    e.scenes.commands.replace_preloaded::<Probe>(None);
    e.tick(0.);
    assert_eq!(take(&log), ["c:shown", "a:drop"]);
    assert_eq!(a_stats.drops.get(), 1);
    assert_eq!(c_stats.updates.get(), 1);

    // Nothing is set up ahead any more, asking for it is not a change.
    let generation = e.scenes.generation;
    e.scenes.commands.replace_preloaded::<Probe>(None);
    e.tick(0.);
    assert_eq!(e.scenes.generation, generation);
}

/// C# `SceneManager` transition steps: cover, one last frame of the old scene, swap,
/// uncover. With a 0.25 s cover and 0.25 s uncover and 0.125 s ticks the old scene is
/// updated for two ticks, replaced at the start of the third, and the cover is off after
/// the fifth. (C# `SceneReplacementTests` checks the swap happens after the warm-up draw.)
#[test]
fn a_transition_covers_swaps_after_the_last_frame_and_uncovers() {
    let log = Log::default();
    let (a, a_stats) = Probe::new("a", &log);
    let (b, b_stats) = Probe::new("b", &log);
    let mut e = engine(64);
    e.start(a);
    take(&log);

    e.scenes
        .commands
        .replace(b, Some(SceneTransition::fade_through(Color::BLACK, 0.25, 0.25)));
    let mut trace = Vec::new();
    for _ in 0..5 {
        e.tick(0.125);
        trace.push((
            e.scenes.is_transitioning(),
            e.frame().presentation.transition.is_some(),
            a_stats.updates.get(),
            b_stats.updates.get(),
            take(&log),
        ));
    }

    let none: Vec<String> = Vec::new();
    let swapped = vec!["b:initialize".to_owned(), "b:shown".to_owned(), "a:drop".to_owned()];
    assert_eq!(
        trace,
        vec![
            (true, true, 1, 0, none.clone()),
            (true, true, 2, 0, none),
            (true, true, 2, 1, swapped),
            (true, true, 2, 2, Vec::new()),
            (false, false, 2, 3, Vec::new()),
        ]
    );
}

/// `SceneCommands::report_unfinished` (the C# `SceneManager.ReportUnfinished` the
/// replacement test calls from a warm-up draw): the new scene stays covered while it
/// reports itself unfinished, for at most half a second, then the cover comes off.
#[test]
fn an_unfinished_scene_is_held_covered_for_at_most_half_a_second() {
    let log = Log::default();
    let (a, _) = Probe::new("a", &log);
    let unfinished = Rc::new(Cell::new(true));
    let (b, _) = Probe::new("b", &log);
    let b = b.unfinished_while(&unfinished);
    let mut e = engine(64);
    e.start(a);

    e.scenes
        .commands
        .replace(b, Some(SceneTransition::fade_through(Color::BLACK, 0.25, 0.25)));
    let trace: Vec<bool> = (0..8)
        .map(|_| {
            e.tick(0.125);
            e.scenes.is_transitioning()
        })
        .collect();

    // Two ticks covering, then held for four draws (0.5 s), then two uncovering.
    assert_eq!(trace, [true, true, true, true, true, true, true, false]);
}
