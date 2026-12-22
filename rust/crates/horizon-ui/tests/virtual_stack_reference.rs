//! Reference regression tests for `horizon_layout::VirtualStack` and `horizon_ui::containers::VirtualStackView`.
//!
//! C# reference sources:
//! - `Horizon.Tests/UI/VirtualStackTests.cs`
//! - `Horizon.Tests/UI/HorizonUIUpstreamFixesTests.cs` (`VirtualStack_AnchorTo_overrides_StickToEnd`)
//!
//! Coordinates: C# `UIRect` is Y-up; Rust is Y-down, so C# "top of row at `View.Max.Y`" maps to `top - offset == 0.0`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use glam::Vec2;
use horizon_core::{Insets, Rect};
use horizon_graphics::{Canvas, Font, TextOptions};
use horizon_input::{
    Event, InputEvent, InputState, Key, MouseButton, Phase, Pointer, Scroll, ScrollPhase,
    ScrollUnit,
};
use horizon_layout::{Style, VirtualLayout, VirtualStack};
use horizon_ui::containers::{VirtualStackSource, VirtualStackView, VirtualStackWidget};
use horizon_ui::controls::{Button, CheckBox};
use horizon_ui::{Action, EventCtx, Paint, Ui, Widget};

const VIEW: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 300.0,
    height: 200.0,
};

fn assert_near(actual: f32, expected: f32, tol: f32, what: &str) {
    assert!(
        (actual - expected).abs() <= tol,
        "{what}: got {actual}, expected {expected} (tol {tol})"
    );
}

fn lay_model(
    stack: &mut VirtualStack,
    view: f32,
    width: f32,
    est: f32,
    truth: &dyn Fn(usize) -> f32,
) -> VirtualLayout {
    let mut layout = stack.layout(view, width, |_, _| est);
    for _ in 0..8 {
        let mut changed = false;
        for item in &layout.visible {
            changed |= stack.report_height(item.index, width, truth(item.index));
        }
        if !changed {
            break;
        }
        layout = stack.layout(view, width, |_, _| est);
    }
    layout
}

fn make_ui_with_view(rows: Vec<String>) -> (Ui, horizon_ui::WidgetId) {
    let mut ui = Ui::new();
    let id = ui.add(VirtualStackView::new(rows));
    ui.set_style(
        id,
        Style {
            size: Vec2::new(VIEW.width, VIEW.height),
            ..Style::default()
        },
    );
    (ui, id)
}

fn sample_rows(count: usize) -> Vec<String> {
    (0..count).map(|i| format!("Row {i}")).collect()
}

fn tick(ui: &mut Ui, dt: f32) {
    ui.update(&InputState::default(), VIEW, dt);
}

// ---------------------------------------------------------------------------
// horizon_layout::VirtualStack reference tests (stick_to_end, precedence,
// one-shot anchor shifts, reveal, incremental reflow, no whole-list remeasure)
// ---------------------------------------------------------------------------

// C# VirtualStackTests.At_its_end_it_stays_there_as_rows_come (second half)
#[test]
fn model_stick_to_end_follows_insert_measure_and_remove() {
    let mut stack = VirtualStack::new();
    stack.set_item_count(100);
    stack.set_stick_to_end(true);
    stack.scroll_to_end();
    lay_model(&mut stack, 200.0, 300.0, 20.0, &|_| 20.0);
    assert_near(stack.scroll_offset(), 2000.0 - 200.0, 0.1, "initial end");

    // Append below while stuck to end.
    stack.insert_items(100, 50);
    lay_model(&mut stack, 200.0, 300.0, 20.0, &|_| 20.0);
    assert_near(stack.scroll_offset(), 3000.0 - 200.0, 0.1, "after append");

    // Insert above while stuck to end (C# Following_its_end_it_stays_there_as_rows_come_in_above).
    stack.insert_items(0, 20);
    lay_model(&mut stack, 200.0, 300.0, 20.0, &|_| 20.0);
    assert_near(stack.scroll_offset(), 3400.0 - 200.0, 0.1, "after prepend");

    // Last row grows during measurement while stuck to end.
    stack.item_grew(169);
    lay_model(&mut stack, 200.0, 300.0, 20.0, &|i| {
        if i == 169 { 100.0 } else { 20.0 }
    });
    assert_near(
        stack.scroll_offset(),
        3480.0 - 200.0,
        0.1,
        "after tail measure growth",
    );

    // Remove rows above while stuck to end.
    stack.remove_items(0, 20);
    lay_model(&mut stack, 200.0, 300.0, 20.0, &|i| {
        if i == 149 { 100.0 } else { 20.0 }
    });
    assert_near(
        stack.scroll_offset(),
        3080.0 - 200.0,
        0.1,
        "after remove above",
    );

    // Remove rows from the tail while stuck to end.
    stack.remove_items(140, 10);
    lay_model(&mut stack, 200.0, 300.0, 20.0, &|_| 20.0);
    assert_near(
        stack.scroll_offset(),
        2800.0 - 200.0,
        0.1,
        "after remove tail",
    );

    // Scrolled up, stays where it was put when new rows arrive.
    stack.set_scroll_offset(100.0);
    lay_model(&mut stack, 200.0, 300.0, 20.0, &|_| 20.0);
    stack.insert_items(140, 10);
    lay_model(&mut stack, 200.0, 300.0, 20.0, &|_| 20.0);
    assert_near(stack.scroll_offset(), 100.0, 0.1, "stays scrolled up");
}

// C# HorizonUIUpstreamFixesTests.VirtualStack_AnchorTo_overrides_StickToEnd
#[test]
fn model_anchor_to_overrides_stick_to_end_and_scroll_to_end() {
    let mut stack = VirtualStack::new();
    stack.set_item_count(10);
    stack.set_stick_to_end(true);
    stack.scroll_to_end();
    lay_model(&mut stack, 100.0, 300.0, 40.0, &|_| 40.0);
    assert_near(stack.scroll_offset(), 300.0, 0.1, "at end");

    let offset_before = stack.scroll_offset();
    stack.anchor_to(7);
    stack.set_item_count(14);
    lay_model(&mut stack, 100.0, 300.0, 40.0, &|_| 40.0);
    assert_near(
        stack.scroll_offset(),
        offset_before,
        0.1,
        "anchor beats stick_to_end",
    );

    // Calling anchor_to after scroll_to_end before layout must also win.
    stack.scroll_to_end();
    stack.anchor_to(7);
    stack.insert_items(0, 2);
    lay_model(&mut stack, 100.0, 300.0, 40.0, &|_| 40.0);
    assert_near(
        stack.scroll_offset(),
        offset_before + 80.0,
        0.1,
        "anchor beats earlier scroll_to_end",
    );
}

#[test]
fn model_explicit_offset_before_first_layout_beats_stick_to_end_and_pending_reveal() {
    let mut stack = VirtualStack::new();
    stack.set_item_count(20);
    stack.set_stick_to_end(true);
    stack.scroll_to(18);
    stack.set_scroll_offset(100.0);
    lay_model(&mut stack, 100.0, 300.0, 20.0, &|_| 20.0);
    assert_near(
        stack.scroll_offset(),
        100.0,
        0.1,
        "explicit offset wins before first layout",
    );

    // Deferred offset held past estimated max survives until rows measure taller, even with stick_to_end.
    let mut growing = VirtualStack::new();
    growing.set_item_count(20);
    growing.set_stick_to_end(true);
    growing.set_scroll_offset(250.0);
    let _ = growing.layout(100.0, 300.0, |_, _| 10.0); // est content 200, max 100 -> clamped & held
    assert_near(growing.scroll_offset(), 100.0, 0.1, "clamped on est pass");
    for i in 0..20 {
        growing.report_height(i, 300.0, 30.0); // true content 600, max 500
    }
    let _ = growing.layout(100.0, 300.0, |_, _| 10.0);
    assert_near(
        growing.scroll_offset(),
        250.0,
        0.1,
        "held offset beats stick_to_end after growth",
    );
}

#[test]
fn model_explicit_offset_overrides_anchor_to_and_pan_clears_pending() {
    let mut stack = VirtualStack::new();
    stack.set_item_count(100);
    lay_model(&mut stack, 200.0, 300.0, 20.0, &|_| 20.0);
    stack.set_scroll_offset(400.0);
    lay_model(&mut stack, 200.0, 300.0, 20.0, &|_| 20.0);

    // Explicit offset overrides anchor_to even when rows are inserted above.
    stack.anchor_to(20);
    stack.insert_items(0, 10);
    stack.set_scroll_offset(120.0);
    lay_model(&mut stack, 200.0, 300.0, 20.0, &|_| 20.0);
    assert_near(
        stack.scroll_offset(),
        120.0,
        0.1,
        "explicit offset beats anchor_to",
    );

    // Manual pan clears pending reveal so next layout stays where user panned.
    // (`ensure_visible` always defers into `pending`; `scroll_to` on a clean laid-out stack applies immediately.)
    stack.ensure_visible(80);
    assert!(stack.has_pending_reveal());
    assert!(stack.pan_by(-20.0));
    assert!(!stack.has_pending_reveal());
    lay_model(&mut stack, 200.0, 300.0, 20.0, &|_| 20.0);
    assert_near(
        stack.scroll_offset(),
        100.0,
        0.1,
        "pan beats pending reveal",
    );
}

#[test]
fn model_take_anchor_shift_is_one_shot_and_tracks_measured_deltas() {
    let mut stack = VirtualStack::new();
    stack.set_item_count(100);
    lay_model(&mut stack, 200.0, 300.0, 10.0, &|_| 10.0);
    stack.set_scroll_offset(500.0);
    lay_model(&mut stack, 200.0, 300.0, 10.0, &|_| 10.0);
    assert_near(stack.take_anchor_shift(), 0.0, 0.001, "clean before insert");

    stack.insert_items(0, 5);
    lay_model(&mut stack, 200.0, 300.0, 10.0, &|_| 10.0);
    assert_near(
        stack.take_anchor_shift(),
        50.0,
        0.1,
        "one-shot shift for 5 rows of 10",
    );
    assert_near(
        stack.take_anchor_shift(),
        0.0,
        0.001,
        "shift drained after read",
    );

    // Measuring rows above the anchor emits a positive shift too.
    stack.report_height(0, 300.0, 30.0); // +20 above anchor
    lay_model(&mut stack, 200.0, 300.0, 10.0, &|_| 10.0);
    assert_near(
        stack.take_anchor_shift(),
        20.0,
        0.1,
        "one-shot shift for measured row above",
    );
    assert_near(stack.take_anchor_shift(), 0.0, 0.001, "shift drained again");
}

#[test]
fn model_target_top_vs_minimal_reveal_and_tall_row() {
    let mut stack = VirtualStack::new();
    stack.set_item_count(30);
    lay_model(&mut stack, 100.0, 300.0, 20.0, &|i| {
        if i == 15 { 140.0 } else { 20.0 }
    });
    stack.set_scroll_offset(0.0);
    lay_model(&mut stack, 100.0, 300.0, 20.0, &|i| {
        if i == 15 { 140.0 } else { 20.0 }
    });

    // Minimal reveal of row 6 (tops: 120..140) moves only to 40 (bottom aligned).
    stack.ensure_visible(6);
    lay_model(&mut stack, 100.0, 300.0, 20.0, &|i| {
        if i == 15 { 140.0 } else { 20.0 }
    });
    assert_near(
        stack.scroll_offset(),
        40.0,
        0.1,
        "minimal reveal aligns bottom",
    );

    // Minimal reveal of already visible row 3 does not move.
    stack.ensure_visible(3);
    lay_model(&mut stack, 100.0, 300.0, 20.0, &|i| {
        if i == 15 { 140.0 } else { 20.0 }
    });
    assert_near(
        stack.scroll_offset(),
        40.0,
        0.1,
        "already visible stays put",
    );

    // Target-top reveal of row 3 moves its top to viewport top (60).
    stack.scroll_to(3);
    lay_model(&mut stack, 100.0, 300.0, 20.0, &|i| {
        if i == 15 { 140.0 } else { 20.0 }
    });
    assert_near(stack.scroll_offset(), 60.0, 0.1, "scroll_to aligns top");

    // Minimal reveal of a row taller than viewport (row 15, height 140 > view 100) aligns its top.
    stack.ensure_visible(15);
    lay_model(&mut stack, 100.0, 300.0, 20.0, &|i| {
        if i == 15 { 140.0 } else { 20.0 }
    });
    assert_near(
        stack.scroll_offset(),
        stack.top_of(15),
        0.1,
        "tall row aligns top",
    );
}

#[test]
fn model_incremental_scroll_does_not_remeasure_whole_list() {
    let mut stack = VirtualStack::new();
    let count = 2_000;
    stack.set_item_count(count);

    // Seed initial layout and measure every row in the initial window.
    let init_calls = Cell::new(0usize);
    let mut layout = stack.layout(200.0, 300.0, |_, _| {
        init_calls.set(init_calls.get() + 1);
        20.0
    });
    for item in &layout.visible {
        stack.report_height(item.index, 300.0, 20.0);
    }
    let _ = stack.layout(200.0, 300.0, |_, _| 20.0);

    // Scroll incrementally by 1 row (20 px): `ensure_tops` is clean so `estimate` must NOT be called
    // for already-measured or offscreen rows.
    let measured_before: std::collections::HashSet<usize> = (0..count)
        .filter(|&i| stack.has_measured_height(i, 300.0))
        .collect();
    stack.pan_by(20.0);
    let scroll_calls = Cell::new(0usize);
    layout = stack.layout(200.0, 300.0, |i, _| {
        scroll_calls.set(scroll_calls.get() + 1);
        assert!(
            !measured_before.contains(&i),
            "measured row {i} should not re-estimate"
        );
        20.0
    });
    assert!(
        scroll_calls.get() <= 5,
        "incremental scroll estimated {} rows instead of only newly visible rows",
        scroll_calls.get()
    );
    assert!(layout.visible.len() < 40);

    // `visible_window` on clean layout must also skip estimating already-measured rows.
    let window_calls = Cell::new(0usize);
    let window = stack.visible_window(200.0, 300.0, |_, _| {
        window_calls.set(window_calls.get() + 1);
        20.0
    });
    assert_eq!(window.visible.len(), layout.visible.len());
    assert!(
        window_calls.get() <= 5,
        "visible_window estimated {} rows",
        window_calls.get()
    );

    // Width bucket change invalidates `has_measured_height`.
    let last_measured = layout.visible.first().unwrap().index;
    assert!(stack.has_measured_height(last_measured, 300.0));
    assert!(!stack.has_measured_height(last_measured, 420.0));
}

#[test]
fn model_empty_list_clears_pending_reveal_and_keys_preserve_heights() {
    let mut stack = VirtualStack::new();
    stack.set_item_count(5);
    stack.set_keys([10, 20, 30, 40, 50]);
    lay_model(&mut stack, 200.0, 300.0, 20.0, &|i| {
        if i == 2 { 60.0 } else { 20.0 }
    });
    assert!(stack.has_measured_height(2, 300.0));

    // Inserting above while using stable keys keeps row key 30's measured height of 60.
    stack.insert_items(0, 1);
    stack.set_keys([5, 10, 20, 30, 40, 50]);
    let layout = stack.layout(200.0, 300.0, |_, _| 20.0);
    assert_near(
        layout.visible.iter().find(|r| r.index == 3).unwrap().height,
        60.0,
        0.1,
        "keyed row keeps its height after insert above",
    );

    // Clearing to 0 items clears pending reveals cleanly.
    stack.set_item_count(0);
    stack.scroll_to(3);
    assert!(!stack.has_pending_reveal());
    stack.ensure_visible(3);
    assert!(!stack.has_pending_reveal());
    stack.reset();
    assert_eq!(stack.measured_count(), 0);
    assert_near(stack.scroll_offset(), 0.0, 0.001, "reset offset");
}

// ---------------------------------------------------------------------------
// horizon_ui::containers::VirtualStackView widget tests driven through Ui
// ---------------------------------------------------------------------------

#[test]
fn widget_stick_to_end_through_insert_measure_and_remove() {
    let (mut ui, id) = make_ui_with_view(sample_rows(40));
    {
        let view = ui.get_mut::<VirtualStackView>(id).unwrap();
        view.row_height_estimate = 20.0;
        view.set_stick_to_end(true);
        view.scroll_to_end();
    }
    tick(&mut ui, 0.0);
    let end_0 = {
        let view = ui.get::<VirtualStackView>(id).unwrap();
        let expected = (view.content_height() - VIEW.height).max(0.0);
        assert_near(view.scroll_offset(), expected, 0.5, "initial end");
        expected
    };

    // Append rows at the end -> stays pinned to new end.
    ui.get_mut::<VirtualStackView>(id)
        .unwrap()
        .insert_rows(40, sample_rows(15));
    tick(&mut ui, 0.0);
    let end_1 = {
        let view = ui.get::<VirtualStackView>(id).unwrap();
        let expected = (view.content_height() - VIEW.height).max(0.0);
        assert!(expected > end_0);
        assert_near(
            view.scroll_offset(),
            expected,
            0.5,
            "stays at end after append",
        );
        expected
    };

    // Replace last row with long wrapped text -> grows and stays pinned to new end.
    let long = "wrapped line ".repeat(18);
    ui.get_mut::<VirtualStackView>(id)
        .unwrap()
        .replace_row(54, long);
    tick(&mut ui, 0.0);
    let end_2 = {
        let view = ui.get::<VirtualStackView>(id).unwrap();
        let expected = (view.content_height() - VIEW.height).max(0.0);
        assert!(
            expected > end_1,
            "wrapped tail row should increase content height"
        );
        assert_near(
            view.scroll_offset(),
            expected,
            0.5,
            "stays at end after measure",
        );
        expected
    };

    // Remove rows from the top while stuck to end -> follows shrunk end.
    ui.get_mut::<VirtualStackView>(id)
        .unwrap()
        .remove_rows(0, 10);
    tick(&mut ui, 0.0);
    {
        let view = ui.get::<VirtualStackView>(id).unwrap();
        let expected = (view.content_height() - VIEW.height).max(0.0);
        assert!(expected < end_2);
        assert_near(
            view.scroll_offset(),
            expected,
            0.5,
            "stays at end after remove above",
        );
    }

    // Scrolled up -> anchors the newly measured top row and stays put on subsequent append.
    ui.get_mut::<VirtualStackView>(id)
        .unwrap()
        .set_scroll_offset(60.0);
    tick(&mut ui, 0.0);
    let scrolled_up = ui.get::<VirtualStackView>(id).unwrap().scroll_offset();
    assert!(
        scrolled_up < 200.0,
        "explicit offset should leave stick_to_end, got {scrolled_up}"
    );
    ui.get_mut::<VirtualStackView>(id)
        .unwrap()
        .insert_rows(45, sample_rows(10));
    tick(&mut ui, 0.0);
    assert_near(
        ui.get::<VirtualStackView>(id).unwrap().scroll_offset(),
        scrolled_up,
        0.5,
        "scrolled up ignores append",
    );
}

#[test]
fn widget_scroll_requests_before_first_layout_and_target_top_vs_minimal_reveal() {
    // scroll_to before first layout aligns row top.
    let (mut ui_top, id_top) = make_ui_with_view(sample_rows(60));
    {
        let view = ui_top.get_mut::<VirtualStackView>(id_top).unwrap();
        view.row_height_estimate = 20.0;
        view.scroll_to(25);
    }
    tick(&mut ui_top, 0.0);
    let top_offset = ui_top
        .get::<VirtualStackView>(id_top)
        .unwrap()
        .scroll_offset();
    assert!(
        top_offset > 0.0,
        "scroll_to before first layout should take effect"
    );

    // reveal (minimal) before first layout scrolls less than scroll_to for the same row.
    let (mut ui_min, id_min) = make_ui_with_view(sample_rows(60));
    {
        let view = ui_min.get_mut::<VirtualStackView>(id_min).unwrap();
        view.row_height_estimate = 20.0;
        view.reveal(25);
    }
    tick(&mut ui_min, 0.0);
    let min_offset = ui_min
        .get::<VirtualStackView>(id_min)
        .unwrap()
        .scroll_offset();
    assert!(
        min_offset > 0.0,
        "reveal before first layout should take effect"
    );
    assert!(
        min_offset < top_offset,
        "minimal reveal ({min_offset}) should scroll less than target-top ({top_offset})"
    );

    // Explicit offset before first layout beats stick_to_end (exact when estimate matches measured height).
    let row_h = horizon_graphics::Font::default().line_height(14.0) + 8.0;
    let (mut ui_off, id_off) = make_ui_with_view(sample_rows(60));
    {
        let view = ui_off.get_mut::<VirtualStackView>(id_off).unwrap();
        view.row_height_estimate = row_h;
        view.set_stick_to_end(true);
        view.set_scroll_offset(120.0);
    }
    tick(&mut ui_off, 0.0);
    assert_near(
        ui_off
            .get::<VirtualStackView>(id_off)
            .unwrap()
            .scroll_offset(),
        120.0,
        0.5,
        "explicit offset before first layout beats stick_to_end",
    );

    // scroll_to_end before first layout reaches the real end.
    let (mut ui_end, id_end) = make_ui_with_view(sample_rows(60));
    {
        let view = ui_end.get_mut::<VirtualStackView>(id_end).unwrap();
        view.row_height_estimate = 20.0;
        view.scroll_to_end();
    }
    tick(&mut ui_end, 0.0);
    let view_end = ui_end.get::<VirtualStackView>(id_end).unwrap();
    assert_near(
        view_end.scroll_offset(),
        (view_end.content_height() - VIEW.height).max(0.0),
        0.5,
        "scroll_to_end before first layout reaches end",
    );
}

#[test]
fn widget_anchor_to_and_explicit_offset_precedence() {
    let (mut ui, id) = make_ui_with_view(sample_rows(30));
    {
        let view = ui.get_mut::<VirtualStackView>(id).unwrap();
        view.row_height_estimate = 20.0;
        view.set_stick_to_end(true);
        view.scroll_to_end();
    }
    tick(&mut ui, 0.0);
    let before = ui.get::<VirtualStackView>(id).unwrap().scroll_offset();

    // Anchor row 20 while at end, append below -> offset stays pinned.
    {
        let view = ui.get_mut::<VirtualStackView>(id).unwrap();
        view.anchor_to(20);
        view.insert_rows(30, sample_rows(10));
    }
    tick(&mut ui, 0.0);
    assert_near(
        ui.get::<VirtualStackView>(id).unwrap().scroll_offset(),
        before,
        0.5,
        "anchor_to beats stick_to_end",
    );

    // Explicit offset beats anchor_to when rows are inserted above (estimate matches measured height).
    let row_h = horizon_graphics::Font::default().line_height(14.0) + 8.0;
    {
        let view = ui.get_mut::<VirtualStackView>(id).unwrap();
        view.row_height_estimate = row_h;
        view.anchor_to(20);
        view.insert_rows(0, sample_rows(5));
        view.set_scroll_offset(80.0);
    }
    tick(&mut ui, 0.0);
    assert_near(
        ui.get::<VirtualStackView>(id).unwrap().scroll_offset(),
        80.0,
        0.5,
        "explicit offset beats anchor_to",
    );
}

// C# VirtualStackTests.The_wheel_goes_as_far_as_it_was_turned_through_rows_not_yet_measured
#[test]
fn widget_wheel_easing_goal_shifts_with_measured_rows_inserted_above() {
    let (mut ui, id) = make_ui_with_view(sample_rows(200));
    {
        let view = ui.get_mut::<VirtualStackView>(id).unwrap();
        view.row_height_estimate = 10.0;
        view.set_scroll_offset(600.0);
    }
    tick(&mut ui, 0.0);

    // Focus the view via a click, then send a wheel notch down.
    let mut click = InputState::default();
    click.mouse = VIEW.center();
    click.push(InputEvent::Pointer(Pointer::mouse(
        Phase::Down,
        VIEW.center(),
        MouseButton::Left,
    )));
    ui.update(&click, VIEW, 0.0);

    let mut wheel = InputState::default();
    wheel.mouse = VIEW.center();
    wheel.push(InputEvent::Scroll(Scroll {
        delta: Vec2::new(0.0, -3.0),
        unit: ScrollUnit::Lines,
        phase: ScrollPhase::None,
    }));
    ui.update(&wheel, VIEW, 0.0);

    let goal_before = ui
        .get::<VirtualStackView>(id)
        .unwrap()
        .scroll_goal()
        .expect("wheel notch should set easing goal");
    let offset_before = ui.get::<VirtualStackView>(id).unwrap().scroll_offset();

    // Insert 5 rows above while the wheel easing goal is active.
    ui.get_mut::<VirtualStackView>(id)
        .unwrap()
        .insert_rows(0, sample_rows(5));
    tick(&mut ui, 0.0);

    let goal_after = ui
        .get::<VirtualStackView>(id)
        .unwrap()
        .scroll_goal()
        .expect("easing goal should stay active");
    let offset_after = ui.get::<VirtualStackView>(id).unwrap().scroll_offset();
    let shift = offset_after - offset_before;
    assert!(
        shift >= 40.0,
        "expected positive shift from rows inserted above, got {shift}"
    );
    assert_near(
        goal_after - goal_before,
        shift,
        0.5,
        "easing goal shifts by the same one-shot delta as offset",
    );
}

#[test]
fn widget_replacement_and_reset_clear_stale_heights_and_state() {
    let long_rows: Vec<String> = (0..40).map(|_| "long wrapped text ".repeat(12)).collect();
    let (mut ui, id) = make_ui_with_view(long_rows);
    {
        let view = ui.get_mut::<VirtualStackView>(id).unwrap();
        view.row_height_estimate = 20.0;
        view.set_scroll_offset(400.0);
        view.selected = Some(10);
    }
    tick(&mut ui, 0.0);
    let tall_h = ui.get::<VirtualStackView>(id).unwrap().content_height();
    assert!(
        tall_h > 40.0 * 20.0,
        "wrapped rows should exceed estimate: {tall_h}"
    );

    // Full replacement with short rows clears stale heights, offset, and selection.
    ui.get_mut::<VirtualStackView>(id)
        .unwrap()
        .set_rows(sample_rows(40));
    {
        let view = ui.get::<VirtualStackView>(id).unwrap();
        assert_eq!(view.measured_count(), 0);
        assert_eq!(view.selected, None);
        assert_near(
            view.scroll_offset(),
            0.0,
            0.001,
            "replacement resets offset",
        );
        assert_eq!(view.scroll_goal(), None);
    }
    tick(&mut ui, 0.0);
    let short_h = ui.get::<VirtualStackView>(id).unwrap().content_height();
    assert!(
        short_h < tall_h,
        "short replacement ({short_h}) must be shorter than tall ({tall_h})"
    );

    // Reset empties rows and layout state.
    ui.get_mut::<VirtualStackView>(id).unwrap().reset();
    tick(&mut ui, 0.0);
    let view = ui.get::<VirtualStackView>(id).unwrap();
    assert!(view.rows.is_empty());
    assert_eq!(view.measured_count(), 0);
    assert_eq!(view.selected, None);
    assert_near(view.scroll_offset(), 0.0, 0.001, "reset offset");
    assert_near(view.content_height(), 0.0, 0.001, "reset content height");
}

#[test]
fn widget_incremental_scroll_measures_only_entered_rows_and_paint_and_keys_work() {
    let (mut ui, id) = make_ui_with_view(sample_rows(500));
    ui.get_mut::<VirtualStackView>(id)
        .unwrap()
        .row_height_estimate = 20.0;
    tick(&mut ui, 0.0);
    let initial_measured = ui.get::<VirtualStackView>(id).unwrap().measured_count();
    assert!(
        initial_measured > 0 && initial_measured < 60,
        "only viewport window should be measured, got {initial_measured}"
    );

    // Paint should succeed without panicking or modifying measured count.
    let mut canvas = Canvas::new();
    ui.draw(&mut canvas, 1.0);
    assert_eq!(
        ui.get::<VirtualStackView>(id).unwrap().measured_count(),
        initial_measured
    );

    // Hit testing row at top hits row 0.
    let hit = ui
        .get_mut::<VirtualStackView>(id)
        .unwrap()
        .hit_test_row(VIEW, Vec2::new(40.0, 5.0));
    assert_eq!(hit, Some(0));

    // Focus and press Down -> minimal reveal moves selection without measuring whole list.
    let mut click = InputState::default();
    click.mouse = VIEW.center();
    click.push(InputEvent::Pointer(Pointer::mouse(
        Phase::Down,
        Vec2::new(40.0, 5.0),
        MouseButton::Left,
    )));
    ui.update(&click, VIEW, 0.0);

    let mut down = InputState::default();
    down.push(InputEvent::Key {
        key: Key::Down,
        down: true,
        repeat: false,
    });
    ui.update(&down, VIEW, 0.0);
    assert_eq!(ui.get::<VirtualStackView>(id).unwrap().selected, Some(1));
    assert_eq!(
        ui.get::<VirtualStackView>(id).unwrap().measured_count(),
        initial_measured
    );

    // Small pixel scroll down adds at most a few newly entered rows.
    let mut scroll = InputState::default();
    scroll.mouse = VIEW.center();
    scroll.push(InputEvent::Scroll(Scroll {
        delta: Vec2::new(0.0, -24.0),
        unit: ScrollUnit::Pixels,
        phase: ScrollPhase::Touching,
    }));
    ui.update(&scroll, VIEW, 0.016);
    let after_measured = ui.get::<VirtualStackView>(id).unwrap().measured_count();
    assert!(
        after_measured - initial_measured <= 4,
        "incremental pixel scroll measured too many rows: {initial_measured} -> {after_measured}"
    );
}

// ---------------------------------------------------------------------------
// VirtualStackWidget reusable rich-row tests (Make/Bind/Recycle/KindOf/Refresh/Rebind)
// ---------------------------------------------------------------------------

struct VariableRow {
    index: usize,
    height: f32,
    clicks: Rc<RefCell<Vec<usize>>>,
    focused_seen: bool,
}

impl Widget for VariableRow {
    fn focusable(&self) -> bool {
        true
    }
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        // Height depends on width bucket so viewport resize remeasurement is observable.
        let h = if available.x < 180.0 {
            self.height * 2.0
        } else {
            self.height
        };
        Vec2::new(available.x, h)
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        ctx.canvas.fill_rect(ctx.bounds, ctx.theme.surface);
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if let InputEvent::Pointer(p) = &event.event {
            if p.phase == Phase::Down && p.button == MouseButton::Left {
                self.clicks.borrow_mut().push(self.index);
                self.focused_seen = true;
                ctx.focus();
                ctx.emit(Action::Custom(format!("row:{}", self.index)));
                ctx.consume();
            }
        }
    }
}

fn make_rich_ui(widget: VirtualStackWidget, size: Vec2) -> (Ui, horizon_ui::WidgetId) {
    let mut ui = Ui::new();
    let id = ui.add(widget);
    ui.set_style(
        id,
        Style {
            size,
            ..Style::default()
        },
    );
    (ui, id)
}

// C# VirtualStackTests.Components_are_used_again_for_rows_of_their_kind
#[test]
fn widget_rich_rows_pool_by_kind_and_respect_most_kept() {
    let made = Rc::new(Cell::new(0usize));
    let bound = Rc::new(Cell::new(0usize));
    let recycled = Rc::new(Cell::new(0usize));
    let made_c = made.clone();
    let bound_c = bound.clone();
    let recycled_c = recycled.clone();

    let source = VirtualStackSource::new(move |i| {
        made_c.set(made_c.get() + 1);
        if i % 2 == 0 {
            Box::new(Button::new(format!("Btn {i}")))
        } else {
            Box::new(CheckBox::new(format!("Chk {i}")))
        }
    })
    .with_kind_of(|i| (i % 2) as u64)
    .with_bind(move |i, w| {
        bound_c.set(bound_c.get() + 1);
        if i % 2 == 0 {
            let b = (w as &mut dyn std::any::Any)
                .downcast_mut::<Button>()
                .expect("kind 0 must always pool Button");
            b.label = format!("Btn {i}");
        } else {
            let c = (w as &mut dyn std::any::Any)
                .downcast_mut::<CheckBox>()
                .expect("kind 1 must always pool CheckBox");
            c.label = format!("Chk {i}");
            c.checked = false;
        }
    })
    .with_recycle(move |_, _| {
        recycled_c.set(recycled_c.get() + 1);
    });

    let mut stack = VirtualStackWidget::new(2_000, source);
    stack.estimate = 32.0;
    // Default `most_kept = 16` per kind matches C# `MostKept = 16` and reuses pooled rows heavily.
    assert_eq!(stack.most_kept, 16);
    let (mut ui, id) = make_rich_ui(stack, Vec2::new(300.0, 200.0));
    tick(&mut ui, 0.0);

    for step in 1..=20 {
        ui.get_mut::<VirtualStackWidget>(id)
            .unwrap()
            .set_scroll_offset((step * 800) as f32);
        tick(&mut ui, 0.0);
        let w = ui.get::<VirtualStackWidget>(id).unwrap();
        assert!(w.pooled_count(0) <= 16, "kind 0 pool exceeded most_kept");
        assert!(w.pooled_count(1) <= 16, "kind 1 pool exceeded most_kept");
        assert!(
            w.realized_count() < 40,
            "realized window too large: {}",
            w.realized_count()
        );
    }

    assert!(recycled.get() > 0, "expected recycled rows during scroll");
    assert!(
        bound.get() > made.get(),
        "expected pool reuse: made={}, bound={}",
        made.get(),
        bound.get()
    );

    // Tight `most_kept = 4` strictly caps each kind pool.
    let bound_tight = Rc::new(Cell::new(0usize));
    let bound_tight_c = bound_tight.clone();
    let mut tight = VirtualStackWidget::new(
        500,
        VirtualStackSource::new(|i| {
            if i % 2 == 0 {
                Box::new(Button::new(format!("Btn {i}")))
            } else {
                Box::new(CheckBox::new(format!("Chk {i}")))
            }
        })
        .with_kind_of(|i| (i % 2) as u64)
        .with_bind(move |_, _| {
            bound_tight_c.set(bound_tight_c.get() + 1);
        }),
    );
    tight.estimate = 32.0;
    tight.most_kept = 4;
    let (mut ui_tight, id_tight) = make_rich_ui(tight, Vec2::new(300.0, 200.0));
    tick(&mut ui_tight, 0.0);
    for step in 1..=6 {
        ui_tight
            .get_mut::<VirtualStackWidget>(id_tight)
            .unwrap()
            .set_scroll_offset((step * 800) as f32);
        tick(&mut ui_tight, 0.0);
        let w = ui_tight.get::<VirtualStackWidget>(id_tight).unwrap();
        assert!(w.pooled_count(0) <= 4, "kind 0 pool exceeded tight cap 4");
        assert!(w.pooled_count(1) <= 4, "kind 1 pool exceeded tight cap 4");
    }
    assert!(bound_tight.get() > 0);
}

#[test]
fn widget_rich_rows_interaction_focus_clip_and_picking() {
    let checked = Rc::new(RefCell::new(vec![false; 100]));
    let checked_bind = checked.clone();
    let checked_make = checked.clone();
    let pressed = Rc::new(RefCell::new(Vec::<usize>::new()));
    let pressed_make = pressed.clone();
    let pressed_bind = pressed.clone();

    let source = VirtualStackSource::new(move |i| {
        if i % 2 == 0 {
            let mut cb = CheckBox::new(format!("Item {i}"));
            cb.checked = checked_make.borrow()[i];
            Box::new(cb)
        } else {
            let mut row = VariableRow {
                index: i,
                height: 32.0,
                clicks: pressed_make.clone(),
                focused_seen: false,
            };
            let _ = &mut row;
            Box::new(row)
        }
    })
    .with_kind_of(|i| (i % 2) as u64)
    .with_bind(move |i, w| {
        if i % 2 == 0 {
            let cb = (w as &mut dyn std::any::Any)
                .downcast_mut::<CheckBox>()
                .unwrap();
            cb.label = format!("Item {i}");
            cb.checked = checked_bind.borrow()[i];
        } else {
            let vr = (w as &mut dyn std::any::Any)
                .downcast_mut::<VariableRow>()
                .unwrap();
            vr.index = i;
            vr.clicks = pressed_bind.clone();
            vr.focused_seen = false;
        }
    });

    let mut stack = VirtualStackWidget::new(100, source);
    stack.estimate = 32.0;
    stack.padding = Insets::new(12.0, 12.0, 12.0, 12.0);
    let (mut ui, id) = make_rich_ui(stack, Vec2::new(300.0, 200.0));
    tick(&mut ui, 0.0);

    // Click inside top padding (y=4 < padding.top=12) must NOT hit row 0.
    let mut pad_click = InputState::default();
    pad_click.mouse = Vec2::new(40.0, 4.0);
    pad_click.push(InputEvent::Pointer(Pointer::mouse(
        Phase::Down,
        Vec2::new(40.0, 4.0),
        MouseButton::Left,
    )));
    ui.update(&pad_click, VIEW, 0.0);
    assert!(pressed.borrow().is_empty());
    assert!(
        !ui.get::<VirtualStackWidget>(id)
            .unwrap()
            .row_as::<CheckBox>(0)
            .unwrap()
            .checked
    );

    // Click row 1 (VariableRow) inside padded viewport -> focuses row 1 and records click.
    let row1_y = 12.0 + ui.get::<VirtualStackWidget>(id).unwrap().top_of(1) + 8.0;
    let mut row1_down = InputState::default();
    row1_down.mouse = Vec2::new(40.0, row1_y);
    row1_down.push(InputEvent::Pointer(Pointer::mouse(
        Phase::Down,
        Vec2::new(40.0, row1_y),
        MouseButton::Left,
    )));
    ui.update(&row1_down, VIEW, 0.0);
    assert_eq!(*pressed.borrow(), vec![1]);
    assert_eq!(
        ui.get::<VirtualStackWidget>(id).unwrap().focused_row(),
        Some(1)
    );

    // Scrolling the focused row out of view clears focused_row so recycled widgets don't inherit focus.
    ui.get_mut::<VirtualStackWidget>(id)
        .unwrap()
        .set_scroll_offset(1_600.0);
    tick(&mut ui, 0.0);
    assert_eq!(
        ui.get::<VirtualStackWidget>(id).unwrap().focused_row(),
        None
    );

    // Draw clipped viewport without panicking.
    let mut canvas = Canvas::new();
    ui.draw(&mut canvas, 1.0);
}

// C# VirtualStackTests.A_row_given_another_component_is_shown_with_it & A_reset_lets_every_component_go
#[test]
fn widget_rich_rows_insert_refresh_rebind_and_replacement_drop_stale_handlers() {
    let old_clicks = Rc::new(RefCell::new(Vec::<usize>::new()));
    let old_clicks_c = old_clicks.clone();
    let heights = Rc::new(RefCell::new(vec![20.0f32; 20]));
    let heights_make = heights.clone();
    let heights_bind = heights.clone();
    let old_clicks_bind = old_clicks.clone();

    let source = VirtualStackSource::new(move |i| {
        Box::new(VariableRow {
            index: i,
            height: heights_make.borrow()[i],
            clicks: old_clicks_c.clone(),
            focused_seen: false,
        })
    })
    .with_kind_of(|_| 0)
    .with_bind(move |i, w| {
        let vr = (w as &mut dyn std::any::Any)
            .downcast_mut::<VariableRow>()
            .expect("kind 0 pools VariableRow");
        vr.index = i;
        vr.height = heights_bind.borrow()[i];
        vr.clicks = old_clicks_bind.clone();
        vr.focused_seen = false;
    })
    .with_key_of(|i| i as u64);

    let mut stack = VirtualStackWidget::new(20, source);
    stack.estimate = 20.0;
    let (mut ui, id) = make_rich_ui(stack, Vec2::new(300.0, 200.0));
    tick(&mut ui, 0.0);
    assert_near(
        ui.get::<VirtualStackWidget>(id).unwrap().content_height(),
        400.0,
        0.5,
        "initial content height",
    );

    // Click row 2 to focus it, then insert 2 rows above -> focus shifts from 2 to 4.
    let mut click = InputState::default();
    click.mouse = Vec2::new(40.0, 45.0);
    click.push(InputEvent::Pointer(Pointer::mouse(
        Phase::Down,
        Vec2::new(40.0, 45.0),
        MouseButton::Left,
    )));
    ui.update(&click, VIEW, 0.0);
    assert_eq!(
        ui.get::<VirtualStackWidget>(id).unwrap().focused_row(),
        Some(2)
    );
    heights.borrow_mut().insert(0, 20.0);
    heights.borrow_mut().insert(0, 20.0);
    ui.get_mut::<VirtualStackWidget>(id)
        .unwrap()
        .insert_items(0, 2);
    tick(&mut ui, 0.0);
    assert_eq!(
        ui.get::<VirtualStackWidget>(id).unwrap().focused_row(),
        Some(4)
    );

    // Refresh row 3 with a taller height -> reflows to reflect new height.
    heights.borrow_mut()[3] = 50.0;
    ui.get_mut::<VirtualStackWidget>(id).unwrap().refresh(3);
    tick(&mut ui, 0.0);
    assert_near(
        ui.get::<VirtualStackWidget>(id).unwrap().content_height(),
        21.0 * 20.0 + 50.0,
        0.5,
        "refreshed row height",
    );

    // Rebind recycles realized rows into the pool while preserving measured height.
    ui.get_mut::<VirtualStackWidget>(id).unwrap().rebind();
    assert_eq!(
        ui.get::<VirtualStackWidget>(id).unwrap().realized_count(),
        0
    );
    assert!(ui.get::<VirtualStackWidget>(id).unwrap().pooled_count(0) > 0);
    assert_near(
        ui.get::<VirtualStackWidget>(id).unwrap().content_height(),
        21.0 * 20.0 + 50.0,
        0.5,
        "rebind keeps measured height",
    );

    // Replace source -> drops old pooled/realized widgets and prevents old handlers from firing.
    let new_clicks = Rc::new(RefCell::new(Vec::<usize>::new()));
    let new_clicks_c = new_clicks.clone();
    old_clicks.borrow_mut().clear();
    ui.get_mut::<VirtualStackWidget>(id).unwrap().set_source(
        10,
        VirtualStackSource::new(move |i| {
            Box::new(VariableRow {
                index: i,
                height: 24.0,
                clicks: new_clicks_c.clone(),
                focused_seen: false,
            })
        }),
    );
    assert_eq!(
        ui.get::<VirtualStackWidget>(id)
            .unwrap()
            .total_pooled_count(),
        0
    );
    assert_eq!(
        ui.get::<VirtualStackWidget>(id).unwrap().focused_row(),
        None
    );
    tick(&mut ui, 0.0);

    let mut new_click = InputState::default();
    new_click.mouse = Vec2::new(40.0, 10.0);
    new_click.push(InputEvent::Pointer(Pointer::mouse(
        Phase::Down,
        Vec2::new(40.0, 10.0),
        MouseButton::Left,
    )));
    ui.update(&new_click, VIEW, 0.0);
    assert!(
        old_clicks.borrow().is_empty(),
        "old handler must never fire after set_source"
    );
    assert_eq!(*new_clicks.borrow(), vec![0]);

    // Reset empties realized and pooled state.
    ui.get_mut::<VirtualStackWidget>(id).unwrap().reset();
    assert_eq!(
        ui.get::<VirtualStackWidget>(id).unwrap().realized_count(),
        0
    );
    assert_eq!(
        ui.get::<VirtualStackWidget>(id)
            .unwrap()
            .total_pooled_count(),
        0
    );
}

// C# VirtualStackTests.An_empty_padded_view_recycles_rows_and_makes_no_new_ones & A_hidden_row_takes_no_room_and_no_gap
#[test]
fn widget_rich_rows_empty_padded_view_recycles_and_hidden_rows_skip_spacing() {
    let made = Rc::new(Cell::new(0usize));
    let recycled = Rc::new(Cell::new(0usize));
    let made_c = made.clone();
    let recycled_c = recycled.clone();
    let clicks = Rc::new(RefCell::new(Vec::new()));
    let clicks_c = clicks.clone();

    let source = VirtualStackSource::new(move |i| {
        made_c.set(made_c.get() + 1);
        Box::new(VariableRow {
            index: i,
            height: 20.0,
            clicks: clicks_c.clone(),
            focused_seen: false,
        })
    })
    .with_kind_of(|_| 0)
    .with_bind(|_, _| {})
    .with_recycle(move |_, _| {
        recycled_c.set(recycled_c.get() + 1);
    });

    let mut stack = VirtualStackWidget::new(50, source);
    stack.estimate = 20.0;
    stack.padding = Insets::new(0.0, 10.0, 0.0, 10.0);
    stack.most_kept = 64;
    let (mut ui, id) = make_rich_ui(stack, Vec2::new(300.0, 20.0));
    // Padded height is 0 (20 - 10 - 10): no rows realized or made.
    ui.update(
        &InputState::default(),
        Rect::new(0.0, 0.0, 300.0, 20.0),
        0.0,
    );
    assert_eq!(
        ui.get::<VirtualStackWidget>(id).unwrap().realized_range(),
        None
    );
    assert_eq!(made.get(), 0);

    // Grow viewport -> realizes rows.
    ui.set_style(
        id,
        Style {
            size: Vec2::new(300.0, 200.0),
            ..Style::default()
        },
    );
    tick(&mut ui, 0.0);
    let realized_before = ui.get::<VirtualStackWidget>(id).unwrap().realized_count();
    let made_before = made.get();
    assert!(realized_before > 0);

    // Shrink back to empty padded view -> recycles all realized rows.
    ui.set_style(
        id,
        Style {
            size: Vec2::new(300.0, 20.0),
            ..Style::default()
        },
    );
    ui.update(
        &InputState::default(),
        Rect::new(0.0, 0.0, 300.0, 20.0),
        0.0,
    );
    assert_eq!(
        ui.get::<VirtualStackWidget>(id).unwrap().realized_range(),
        None
    );
    assert_eq!(recycled.get(), realized_before);

    // Expand again -> reuses pool without creating any new widgets.
    ui.set_style(
        id,
        Style {
            size: Vec2::new(300.0, 200.0),
            ..Style::default()
        },
    );
    tick(&mut ui, 0.0);
    assert_eq!(
        ui.get::<VirtualStackWidget>(id).unwrap().realized_count(),
        realized_before
    );
    assert_eq!(made.get(), made_before);

    // Hidden zero-height rows take no room and no spacing gap.
    let clicks2 = Rc::new(RefCell::new(Vec::new()));
    let mut hidden_stack = VirtualStackWidget::new(
        10,
        VirtualStackSource::new(move |i| {
            Box::new(VariableRow {
                index: i,
                height: if i % 2 == 0 { 20.0 } else { 0.0 },
                clicks: clicks2.clone(),
                focused_seen: false,
            })
        }),
    );
    hidden_stack.spacing = 8.0;
    hidden_stack.estimate = 20.0;
    let (mut ui2, id2) = make_rich_ui(hidden_stack, Vec2::new(300.0, 200.0));
    tick(&mut ui2, 0.0);
    assert_near(
        ui2.get::<VirtualStackWidget>(id2).unwrap().content_height(),
        5.0 * 20.0 + 4.0 * 8.0,
        0.5,
        "hidden rows skip spacing",
    );
}

#[test]
fn widget_rich_rows_resize_remeasures_and_wheel_cancels_pending_reveal() {
    let clicks = Rc::new(RefCell::new(Vec::new()));
    let mut stack = VirtualStackWidget::new(
        50,
        VirtualStackSource::new(move |i| {
            Box::new(VariableRow {
                index: i,
                height: 20.0,
                clicks: clicks.clone(),
                focused_seen: false,
            })
        }),
    );
    stack.estimate = 20.0;
    let (mut ui, id) = make_rich_ui(stack, Vec2::new(300.0, 200.0));
    tick(&mut ui, 0.0);
    let wide_h = ui.get::<VirtualStackWidget>(id).unwrap().content_height();

    // Narrow viewport below 180px -> width bucket change remeasures rows taller.
    let narrow = Rect::new(0.0, 0.0, 150.0, 200.0);
    ui.set_style(
        id,
        Style {
            size: Vec2::new(narrow.width, narrow.height),
            ..Style::default()
        },
    );
    ui.update(&InputState::default(), narrow, 0.0);
    let narrow_h = ui.get::<VirtualStackWidget>(id).unwrap().content_height();
    assert!(
        narrow_h > wide_h,
        "narrow viewport should remeasure rows taller: {wide_h} -> {narrow_h}"
    );

    // Wheel notch immediately cancels pending reveal inside a real integrated `Ui::update` call.
    let (mut ui2, id2) = make_rich_ui(
        VirtualStackWidget::new(
            50,
            VirtualStackSource::new(|i| Box::new(Button::new(format!("B{i}")))),
        ),
        Vec2::new(300.0, 200.0),
    );
    ui2.get_mut::<VirtualStackWidget>(id2).unwrap().reveal(40);
    let mut wheel = InputState::default();
    wheel.mouse = VIEW.center();
    wheel.push(InputEvent::Scroll(Scroll {
        delta: Vec2::new(0.0, -1.0),
        unit: ScrollUnit::Lines,
        phase: ScrollPhase::None,
    }));
    ui2.update(&wheel, VIEW, 0.0);
    assert!(
        ui2.get::<VirtualStackWidget>(id2).unwrap().scroll_offset() < 200.0,
        "Ui::update wheel notch should cancel pending reveal to row 40, got {}",
        ui2.get::<VirtualStackWidget>(id2).unwrap().scroll_offset()
    );
}

#[test]
fn widget_text_view_spacing_padding_true_wrap_and_wheel_cancels_pending() {
    let wrapped_text = "word ".repeat(30);
    let (mut ui, id) =
        make_ui_with_view(vec![wrapped_text.clone(), "short".into(), "short 2".into()]);
    {
        let view = ui.get_mut::<VirtualStackView>(id).unwrap();
        view.row_height_estimate = 20.0;
        view.spacing = 6.0;
        view.padding = Insets::new(10.0, 12.0, 10.0, 12.0);
    }
    tick(&mut ui, 0.0);
    let view = ui.get::<VirtualStackView>(id).unwrap();
    let wrap_w = (VIEW.width - 20.0 - 18.0).max(20.0);
    let opts = TextOptions {
        max_width: Some(wrap_w),
        ..TextOptions::default()
    };
    let font = Font::default();
    let expected_row0 = (font.layout_shared(&wrapped_text, 14.0, &opts).size.y + 8.0).max(20.0);
    let expected_short = (font.layout_shared("short", 14.0, &opts).size.y + 8.0).max(20.0);
    let expected_total = expected_row0 + 2.0 * expected_short + 2.0 * 6.0;
    assert_near(
        view.content_height(),
        expected_total,
        0.5,
        "true TextOptions wrap + spacing height",
    );

    // Verify submitted paint geometry actually wraps across multiple Y bands within wrap_w.
    let mut canvas = Canvas::new();
    ui.draw(&mut canvas, 1.0);
    let mut ys: Vec<i32> = Vec::new();
    let max_x = 10.0 + 1.0 + 8.0 + wrap_w + 4.0;
    for (_, rect) in canvas.quad_geometry() {
        // Ignore full-row background/border quads wider than wrap_w.
        if rect.width >= VIEW.width - 25.0 || rect.y < 12.0 || rect.y > expected_row0 + 12.0 {
            continue;
        }
        if rect.height > 0.0 && rect.height <= 18.0 {
            assert!(
                rect.right() <= max_x,
                "wrapped glyph quad overflowed right edge: {:?} > {max_x}",
                rect
            );
            let bucket_y = (rect.y / 6.0).round() as i32;
            if !ys.contains(&bucket_y) {
                ys.push(bucket_y);
            }
        }
    }
    assert!(
        ys.len() >= 2,
        "expected wrapped text to submit glyphs on multiple lines, got y buckets {ys:?}"
    );

    // Hit testing inside padding returns None.
    assert_eq!(
        ui.get_mut::<VirtualStackView>(id)
            .unwrap()
            .hit_test_row(VIEW, Vec2::new(50.0, 4.0)),
        None
    );
    assert_eq!(
        ui.get_mut::<VirtualStackView>(id)
            .unwrap()
            .hit_test_row(VIEW, Vec2::new(50.0, 20.0)),
        Some(0)
    );

    // Wheel notch cancels pending reveal inside a real integrated `Ui::update` call.
    let (mut ui2, id2) = make_ui_with_view(sample_rows(60));
    ui2.get_mut::<VirtualStackView>(id2).unwrap().reveal(50);
    let mut wheel = InputState::default();
    wheel.mouse = VIEW.center();
    wheel.push(InputEvent::Scroll(Scroll {
        delta: Vec2::new(0.0, -1.0),
        unit: ScrollUnit::Lines,
        phase: ScrollPhase::None,
    }));
    ui2.update(&wheel, VIEW, 0.0);
    assert!(
        ui2.get::<VirtualStackView>(id2).unwrap().scroll_offset() < 200.0,
        "Ui::update wheel notch should cancel pending reveal on VirtualStackView, got {}",
        ui2.get::<VirtualStackView>(id2).unwrap().scroll_offset()
    );
}

struct NonFocusableLabel;

impl Widget for NonFocusableLabel {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x, 24.0)
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        ctx.canvas.fill_rect(ctx.bounds, ctx.theme.surface);
    }
}

#[test]
fn integrated_global_tab_traversal_enters_steps_and_exits_rich_rows() {
    let mut ui = Ui::new();
    let prev = ui.add(Button::new("Prev"));
    ui.set_style(
        prev,
        Style {
            anchor: horizon_core::Origin::TopLeft,
            position: Vec2::new(0.0, 0.0),
            size: Vec2::new(100.0, 32.0),
            ..Style::default()
        },
    );

    let source = VirtualStackSource::new(|i| match i {
        0 => Box::new(Button::new("Row 0 Btn")),
        1 => Box::new(NonFocusableLabel),
        _ => Box::new(CheckBox::new(format!("Row {i} Chk"))),
    });
    let mut stack = VirtualStackWidget::new(3, source);
    stack.estimate = 32.0;
    let stack_id = ui.add(stack);
    ui.set_style(
        stack_id,
        Style {
            anchor: horizon_core::Origin::TopLeft,
            position: Vec2::new(0.0, 40.0),
            size: Vec2::new(300.0, 140.0),
            ..Style::default()
        },
    );

    let next = ui.add(Button::new("Next"));
    ui.set_style(
        next,
        Style {
            anchor: horizon_core::Origin::TopLeft,
            position: Vec2::new(0.0, 200.0),
            size: Vec2::new(100.0, 32.0),
            ..Style::default()
        },
    );

    let screen = Rect::new(0.0, 0.0, 400.0, 300.0);
    let send_tab = |ui: &mut Ui, shift: bool| {
        let mut input = InputState::default();
        if shift {
            input.modifiers.shift = true;
        }
        input.push(InputEvent::key(Key::Tab, true));
        ui.update(&input, screen, 0.0);
    };

    ui.update(&InputState::default(), screen, 0.0);
    ui.set_keyboard_focus(Some(prev));
    assert_eq!(ui.focused(), Some(prev));

    // Forward Tab: prev -> stack row 0 -> skips non-focusable row 1 -> row 2 -> next.
    send_tab(&mut ui, false);
    assert_eq!(ui.focused(), Some(stack_id));
    assert_eq!(
        ui.get::<VirtualStackWidget>(stack_id)
            .unwrap()
            .focused_row(),
        Some(0)
    );

    send_tab(&mut ui, false);
    assert_eq!(ui.focused(), Some(stack_id));
    assert_eq!(
        ui.get::<VirtualStackWidget>(stack_id)
            .unwrap()
            .focused_row(),
        Some(2)
    );

    send_tab(&mut ui, false);
    assert_eq!(ui.focused(), Some(next));
    assert_eq!(
        ui.get::<VirtualStackWidget>(stack_id)
            .unwrap()
            .focused_row(),
        None
    );

    // Reverse Shift+Tab: next -> stack row 2 -> skips row 1 -> row 0 -> prev.
    send_tab(&mut ui, true);
    assert_eq!(ui.focused(), Some(stack_id));
    assert_eq!(
        ui.get::<VirtualStackWidget>(stack_id)
            .unwrap()
            .focused_row(),
        Some(2)
    );

    send_tab(&mut ui, true);
    assert_eq!(ui.focused(), Some(stack_id));
    assert_eq!(
        ui.get::<VirtualStackWidget>(stack_id)
            .unwrap()
            .focused_row(),
        Some(0)
    );

    send_tab(&mut ui, true);
    assert_eq!(ui.focused(), Some(prev));
    assert_eq!(
        ui.get::<VirtualStackWidget>(stack_id)
            .unwrap()
            .focused_row(),
        None
    );

    // Clicking an outer sibling while a row is focused clears internal row focus via Focus(false).
    send_tab(&mut ui, false);
    assert_eq!(
        ui.get::<VirtualStackWidget>(stack_id)
            .unwrap()
            .focused_row(),
        Some(0)
    );
    let mut click_next = InputState::default();
    click_next.mouse = Vec2::new(50.0, 215.0);
    click_next.push(InputEvent::Pointer(Pointer::mouse(
        Phase::Down,
        Vec2::new(50.0, 215.0),
        MouseButton::Left,
    )));
    ui.update(&click_next, screen, 0.0);
    assert_eq!(ui.focused(), Some(next));
    assert_eq!(
        ui.get::<VirtualStackWidget>(stack_id)
            .unwrap()
            .focused_row(),
        None
    );
}

#[test]
fn integrated_disabled_and_covered_wheel_does_not_cancel_pending_reveal() {
    let make_scene = || {
        let mut ui = Ui::new();
        let id = ui.add(VirtualStackView::new(sample_rows(60)));
        ui.set_style(
            id,
            Style {
                anchor: horizon_core::Origin::TopLeft,
                size: Vec2::new(VIEW.width, VIEW.height),
                ..Style::default()
            },
        );
        // Cover the left half with a hit-test-visible blocker.
        let blocker = ui.add(NonFocusableLabel);
        ui.set_style(
            blocker,
            Style {
                anchor: horizon_core::Origin::TopLeft,
                position: Vec2::new(0.0, 0.0),
                size: Vec2::new(150.0, 200.0),
                ..Style::default()
            },
        );
        (ui, id)
    };
    let send_wheel = |ui: &mut Ui, at: Vec2| {
        let mut wheel = InputState::default();
        wheel.mouse = at;
        wheel.push(InputEvent::Scroll(Scroll {
            delta: Vec2::new(0.0, -1.0),
            unit: ScrollUnit::Lines,
            phase: ScrollPhase::None,
        }));
        ui.update(&wheel, VIEW, 0.0);
    };

    // Disabled stack keeps its pending reveal even when scrolled over the uncovered half.
    let (mut ui_dis, id_dis) = make_scene();
    ui_dis.set_enabled(id_dis, false);
    ui_dis
        .get_mut::<VirtualStackView>(id_dis)
        .unwrap()
        .reveal(40);
    send_wheel(&mut ui_dis, Vec2::new(250.0, 100.0));
    ui_dis.set_enabled(id_dis, true);
    tick(&mut ui_dis, 0.0);
    assert!(
        ui_dis
            .get::<VirtualStackView>(id_dis)
            .unwrap()
            .scroll_offset()
            > 200.0,
        "disabled stack must not have pending reveal cancelled by wheel"
    );

    // Wheel over the covering sibling must not cancel the covered stack's pending reveal.
    let (mut ui_cov, id_cov) = make_scene();
    ui_cov
        .get_mut::<VirtualStackView>(id_cov)
        .unwrap()
        .reveal(40);
    send_wheel(&mut ui_cov, Vec2::new(50.0, 100.0));
    assert!(
        ui_cov
            .get::<VirtualStackView>(id_cov)
            .unwrap()
            .scroll_offset()
            > 200.0,
        "wheel over covering sibling must not cancel covered stack's pending reveal"
    );

    // Scroll over the uncovered half DOES cancel a pending reveal on an enabled stack.
    let (mut ui_ok, id_ok) = make_scene();
    ui_ok.get_mut::<VirtualStackView>(id_ok).unwrap().reveal(40);
    send_wheel(&mut ui_ok, Vec2::new(250.0, 100.0));
    assert!(
        ui_ok
            .get::<VirtualStackView>(id_ok)
            .unwrap()
            .scroll_offset()
            < 200.0,
        "uncovered enabled stack should cancel pending reveal on wheel"
    );
}
