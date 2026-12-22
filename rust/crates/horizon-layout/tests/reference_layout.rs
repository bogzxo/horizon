//! Behavioral reference tests for `horizon-layout`, ported from the C# `Horizon.Tests` source.
//!
//! C# reference sources:
//! - `Horizon.Tests/UI/Pass3CompositorAndLayoutTests.cs`
//!   (`Layout_and_tween_channel_replacement_edge_cases_behave_cleanly`, the `UIRect.Shrink` half)
//! - `Horizon.Tests/UI/VirtualStackTests.cs` (the model half of `Horizon.UI.Components.VirtualStack`)
//!
//! `horizon_layout::VirtualStack` is the row model only: heights, tops, the scroll offset and the anchor. The C#
//! `VirtualStack` is also a component that makes, binds and recycles row components; those tests have no home here
//! and are listed at the bottom, not stubbed.
//!
//! Coordinates: C# `UIRect`/`UIEdges` are Y-up (`Shrink` adds `Bottom` to `Min.Y`); Rust is Y-down, so C# `Top` and
//! `Bottom` swap, and "bottom of the row at the view's top" becomes "top of the row" on screen.
//!
//! The model never sees a component, so each test plays the part of the component: it lays the stack out, "measures"
//! the rows that came back as `visible` and reports their true heights (as `VirtualStack.Arrange` does), and lays out
//! again until nothing more is reported.

use glam::Vec2;
use horizon_core::{Insets, Rect};
use horizon_layout::{VirtualLayout, VirtualStack};

const VIEW: f32 = 200.0;
const WIDTH: f32 = 300.0;

/// Lays `stack` out the way the C# component does in `Lay`: realize rows, measure them, report, lay out until still.
fn lay(stack: &mut VirtualStack, truth: &dyn Fn(usize) -> f32, estimate: f32) -> VirtualLayout {
    let mut layout = stack.layout(VIEW, WIDTH, |_, _| estimate);
    for _ in 0..8 {
        let mut changed = false;
        for item in &layout.visible {
            changed |= stack.report_height(item.index, WIDTH, truth(item.index));
        }
        if !changed {
            break;
        }
        layout = stack.layout(VIEW, WIDTH, |_, _| estimate);
    }
    layout
}

/// A stack of `count` rows, each really `height` tall, estimated at `estimate` until measured.
fn rows(count: usize) -> VirtualStack {
    let mut stack = VirtualStack::new();
    stack.set_item_count(count);
    stack
}

/// Where a row's top sits on screen after `layout` (Y-down, the view's top is 0).
fn screen_top(layout: &VirtualLayout, index: usize) -> f32 {
    let item = layout
        .visible
        .iter()
        .find(|item| item.index == index)
        .unwrap_or_else(|| panic!("row {index} is not realized"));
    item.top - layout.offset
}

fn assert_near(actual: f32, expected: f32, what: &str) {
    assert!(
        (actual - expected).abs() <= 0.1,
        "{what}: got {actual}, expected {expected}"
    );
}

#[test]
fn rect_shrink_by_edges_moves_each_side_in() {
    // C#: Pass3CompositorAndLayoutTests.Layout_and_tween_channel_replacement_edge_cases_behave_cleanly
    // `new UIRect(min (10, 20), max (110, 120)).Shrink(new UIEdges(Left 5, Top 10, Right 15, Bottom 20))` gives min
    // (15, 40) and max (95, 110). C# is Y-up, so its Bottom is the Rust Y-down top edge and its Top the bottom edge.
    let rect = Rect::from_corners(Vec2::new(10.0, 20.0), Vec2::new(110.0, 120.0));
    let shrunk = rect.inset(Insets::new(5.0, 20.0, 15.0, 10.0));
    assert_eq!(shrunk.min(), Vec2::new(15.0, 40.0));
    assert_eq!(shrunk.max(), Vec2::new(95.0, 110.0));
}

#[test]
fn only_the_rows_near_the_view_are_realized() {
    // C#: VirtualStackTests.Only_the_rows_near_the_view_have_components
    let mut stack = rows(1000);
    let layout = lay(&mut stack, &|_| 20.0, 20.0);

    assert_near(layout.content_height, 20_000.0, "content height");
    assert_eq!(layout.visible.first().map(|r| r.index), Some(0));
    let last = layout.visible.last().unwrap().index;
    assert!((9..=25).contains(&last), "last realized row {last}");
    assert!((10..=26).contains(&layout.visible.len()));

    stack.set_scroll_offset(10_000.0);
    let layout = lay(&mut stack, &|_| 20.0, 20.0);
    let first = layout.visible.first().unwrap().index;
    let last = layout.visible.last().unwrap().index;
    assert!((485..=495).contains(&first), "first realized row {first}");
    assert!((510..=525).contains(&last), "last realized row {last}");
    assert!((20..=45).contains(&layout.visible.len()));

    // The row at the offset is at the top of the view
    let top = layout.visible.iter().find(|r| r.index == 500).unwrap();
    assert_near(
        top.top - layout.offset,
        0.0,
        "row 500 sits at the view's top",
    );
    assert_near(top.height, 20.0, "row 500 height");
}

#[test]
fn the_row_at_the_top_stays_put_as_heights_come_in() {
    // C#: VirtualStackTests.The_row_at_the_top_stays_put_as_heights_come_in
    // Estimated at 10, every row is 30 once it is made.
    let mut stack = rows(1000);
    lay(&mut stack, &|_| 30.0, 10.0);
    stack.set_scroll_offset(3000.0);

    let mut anchor = 0;
    while stack.top_of(anchor + 1) <= 3000.0 {
        anchor += 1;
    }
    let into = 3000.0 - stack.top_of(anchor);
    let layout = lay(&mut stack, &|_| 30.0, 10.0);

    // The rows round it measured three times their estimate, and it is where it was on screen
    assert_near(
        stack.scroll_offset(),
        stack.top_of(anchor) + into,
        "offset follows the anchor row",
    );
    assert_near(screen_top(&layout, anchor), -into, "anchor row on screen");
    assert_near(stack.height_at(anchor), 30.0, "anchor row height");

    // Laid out again, nothing moves
    let offset = stack.scroll_offset();
    lay(&mut stack, &|_| 30.0, 10.0);
    assert_near(stack.scroll_offset(), offset, "offset when laid out again");
}

#[test]
fn at_the_end_the_offset_is_the_content_less_the_view() {
    // C#: VirtualStackTests.At_its_end_it_stays_there_as_rows_come (first half: `Offset = float.MaxValue`).
    // StickToEnd (following the end as rows come in) is a component property the model has no part of.
    let mut stack = rows(100);
    lay(&mut stack, &|_| 20.0, 20.0);
    stack.set_scroll_offset(f32::MAX);
    lay(&mut stack, &|_| 20.0, 20.0);
    assert_near(stack.scroll_offset(), 2000.0 - VIEW, "offset at the end");

    // Scrolled up, it stays where it was put
    stack.set_scroll_offset(100.0);
    stack.insert_items(100, 60);
    lay(&mut stack, &|_| 20.0, 20.0);
    assert_near(
        stack.scroll_offset(),
        100.0,
        "offset after rows come in below",
    );
}

#[test]
fn a_row_that_grew_is_taken_at_its_new_height() {
    // C#: VirtualStackTests.A_row_that_grew_is_taken_at_its_new_height
    let mut stack = rows(10);
    lay(&mut stack, &|_| 20.0, 20.0);
    assert_near(stack.content_height(), 200.0, "content before");

    stack.item_grew(9);
    let layout = lay(&mut stack, &|i| if i == 9 { 120.0 } else { 20.0 }, 20.0);
    assert_near(stack.content_height(), 300.0, "content after the row grew");
    assert_near(
        layout.visible.iter().find(|r| r.index == 9).unwrap().height,
        120.0,
        "grown row height",
    );
}

#[test]
fn a_hidden_row_takes_no_room_and_no_gap() {
    // C#: VirtualStackTests.A_hidden_row_takes_no_room_and_no_gap
    let mut stack = rows(10);
    stack.set_spacing(8.0);
    // Hidden rows are the odd ones: zero tall.
    lay(&mut stack, &|i| if i % 2 == 0 { 20.0 } else { 0.0 }, 20.0);

    // Five rows of 20 with four gaps between them, as a stack leaves out what isn't visible
    assert_near(
        stack.content_height(),
        5.0 * 20.0 + 4.0 * 8.0,
        "content height",
    );
}

#[test]
fn a_reset_lets_everything_go() {
    // C#: VirtualStackTests.A_reset_lets_every_component_go (the model half: heights, tops, offset)
    let mut stack = rows(50);
    lay(&mut stack, &|_| 20.0, 20.0);
    assert!(stack.measured_count() > 0);

    stack.reset();
    assert_eq!(stack.measured_count(), 0);
    assert_near(stack.content_height(), 0.0, "content after reset");
    assert_near(stack.top_of(10), 0.0, "tops after reset");
    assert_near(stack.scroll_offset(), 0.0, "offset after reset");
}

#[test]
fn rows_put_in_above_leave_what_is_in_sight_where_it_is() {
    // C#: VirtualStackTests.Rows_put_in_above_leave_what_is_in_sight_where_it_is
    let mut stack = rows(200);
    lay(&mut stack, &|_| 20.0, 20.0);
    stack.set_scroll_offset(1010.0);
    let before = lay(&mut stack, &|_| 20.0, 20.0);
    let was = screen_top(&before, 50);

    stack.insert_items(0, 10);
    let after = lay(&mut stack, &|_| 20.0, 20.0);

    assert_near(
        stack.scroll_offset(),
        1210.0,
        "offset after rows put in above",
    );
    assert_near(
        screen_top(&after, 60),
        was,
        "row 50 is row 60 now, on the same spot",
    );
}

#[test]
fn rows_put_in_below_never_move_the_view() {
    // C#: VirtualStackTests.Rows_put_in_below_never_move_the_view
    let mut stack = rows(200);
    lay(&mut stack, &|_| 20.0, 20.0);
    stack.set_scroll_offset(1010.0);
    lay(&mut stack, &|_| 20.0, 20.0);

    stack.insert_items(150, 10);
    lay(&mut stack, &|_| 20.0, 20.0);
    assert_near(
        stack.scroll_offset(),
        1010.0,
        "offset after rows put in below",
    );
}

#[test]
fn rows_taken_out_above_leave_what_is_in_sight_where_it_is() {
    // C#: VirtualStackTests.Rows_taken_out_above_leave_what_is_in_sight_where_it_is
    let mut stack = rows(200);
    lay(&mut stack, &|_| 20.0, 20.0);
    stack.set_scroll_offset(1010.0);
    let before = lay(&mut stack, &|_| 20.0, 20.0);
    let was = screen_top(&before, 50);

    stack.remove_items(0, 10);
    let after = lay(&mut stack, &|_| 20.0, 20.0);

    assert_near(
        stack.scroll_offset(),
        810.0,
        "offset after rows taken out above",
    );
    assert_near(
        screen_top(&after, 40),
        was,
        "row 50 is row 40 now, on the same spot",
    );
}

#[test]
fn a_scroll_between_two_layouts_goes_on_from_where_the_rows_put_in_above_left_it() {
    // C#: VirtualStackTests.A_scroll_between_two_layouts_goes_on_from_where_the_rows_put_in_above_left_it
    // `stack.Pan(0, -15)` moves the view fifteen pixels up the content without saying where it is outright, then ten
    // rows come in over it before it is laid out. `pan_by` is that pan; `set_scroll_offset` is `Offset = ...`, which
    // says it outright (see `an_offset_said_outright_is_taken_as_it_is_with_rows_put_in_above`).
    let mut stack = rows(200);
    lay(&mut stack, &|_| 20.0, 20.0);
    stack.set_scroll_offset(1010.0);
    let before = lay(&mut stack, &|_| 20.0, 20.0);
    let was = screen_top(&before, 50);

    assert!(stack.pan_by(-15.0));
    stack.insert_items(0, 10);
    let after = lay(&mut stack, &|_| 20.0, 20.0);

    assert_near(
        stack.scroll_offset(),
        1010.0 - 15.0 + 200.0,
        "offset after a pan and rows put in above",
    );
    // The content moved down 15 pixels under the view
    assert_near(
        screen_top(&after, 60),
        was + 15.0,
        "row 50 (now 60) on screen",
    );
}

#[test]
fn a_row_held_stays_put_as_rows_estimated_short_come_in_over_it_and_measure_taller() {
    // C#: VirtualStackTests.A_row_held_stays_put_as_rows_estimated_short_come_in_over_it_and_measure_taller
    // At the very top, rows read back go in between the first row and the second, estimated at 10 and 30 once they
    // are made. The second row stays where it was on screen, not the first.
    let mut stack = rows(40);
    let before = lay(&mut stack, &|_| 30.0, 10.0);
    let was = screen_top(&before, 1);

    stack.anchor_to(1);
    stack.insert_items(1, 50);
    let after = lay(&mut stack, &|_| 30.0, 10.0);

    assert!(
        after.visible.iter().any(|r| r.index == 51),
        "row 51 realized"
    );
    assert_near(screen_top(&after, 51), was, "held row on screen");
    assert!(
        stack.scroll_offset() > 30.0 * 5.0,
        "offset {}",
        stack.scroll_offset()
    );

    // Laid out again, nothing moves
    let offset = stack.scroll_offset();
    let again = lay(&mut stack, &|_| 30.0, 10.0);
    assert_near(stack.scroll_offset(), offset, "offset when laid out again");
    assert_near(screen_top(&again, 51), was, "held row when laid out again");
}

#[test]
fn an_offset_said_outright_is_taken_as_it_is_with_rows_put_in_above() {
    // C#: VirtualStackTests.An_offset_said_outright_is_taken_as_it_is_with_rows_put_in_above
    let mut stack = rows(200);
    lay(&mut stack, &|_| 20.0, 20.0);
    stack.set_scroll_offset(1010.0);
    lay(&mut stack, &|_| 20.0, 20.0);

    stack.insert_items(0, 10);
    stack.set_scroll_offset(500.0);
    lay(&mut stack, &|_| 20.0, 20.0);
    assert_near(stack.scroll_offset(), 500.0, "offset said outright");
}

#[test]
fn a_reveal_asked_before_the_rows_are_measured_lands_on_the_row() {
    // C#: VirtualStackTests.At_its_end_it_stays_there_as_rows_come (`ScrollTo(99)`), and the wheel test's reason:
    // a scroll to a row asked for before its place is known goes there once it is.
    let mut stack = rows(100);
    stack.scroll_to(60);
    let layout = lay(&mut stack, &|_| 20.0, 20.0);
    assert_near(
        stack.scroll_offset(),
        stack.top_of(60),
        "offset at row 60's top",
    );
    assert_near(
        screen_top(&layout, 60),
        0.0,
        "row 60 at the top of the view",
    );
}

// Not ported (the Rust model has no counterpart, and none is stubbed):
// - `An_empty_padded_view_recycles_rows_and_makes_no_new_ones`: `Padding`, `Make`, `Recycle`, `Realized`.
// - `At_its_end_it_stays_there_as_rows_come`, second half, and `Following_its_end_it_stays_there_as_rows_come_in_above`:
//   `StickToEnd`/`ScrollToEnd`.
// - `Components_are_used_again_for_rows_of_their_kind`, `A_row_given_another_component_is_shown_with_it`: `KindOf`,
//   `Bind`, `Refresh`, `Rebind`, `ComponentOf`.
// - `The_wheel_goes_as_far_as_it_was_turned_through_rows_not_yet_measured`: `Wheel` and `UpdateTree` scroll easing.
