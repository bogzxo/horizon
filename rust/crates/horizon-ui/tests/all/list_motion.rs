use horizon_input::Key;
use horizon_ui::choices::{ListBox, Modifiers};

fn make_list(n: usize, row_h: f32, viewport_h: f32) -> ListBox<String> {
    let mut lb = ListBox::new((0..n).map(|i| format!("Item {i}")).collect());
    lb.set_row_height(row_h);
    lb.set_viewport_height(viewport_h);
    lb
}

#[test]
fn wheel_notch_is_three_rows_and_independent_of_row_height() {
    let mut a = make_list(100, 24.0, 96.0);
    a.scroll_discrete_notches(-1.0);
    assert_eq!(a.top_row(), 3.0);

    let mut b = make_list(100, 28.0, 112.0);
    b.scroll_discrete_notches(-1.0);
    assert_eq!(b.top_row(), 3.0);
}

#[test]
fn precise_scroll_is_fractional_pixels() {
    let mut lb = make_list(100, 24.0, 96.0);
    lb.scroll_precise_pixels(12.0);
    assert!((lb.shown_row() - 0.5).abs() < 0.001);
    assert!((lb.scroll_y() - 12.0).abs() < 0.001);
}

#[test]
fn wheel_and_touch_deltas_move_the_viewport_opposite_to_content() {
    use glam::Vec2;
    use horizon_core::Rect;
    use horizon_input::{InputEvent, InputState, Scroll, ScrollPhase, ScrollUnit};
    use horizon_layout::Style;
    use horizon_ui::Ui;

    let mut ui = Ui::new();
    let id = ui.add(make_list(100, 24.0, 96.0));
    ui.set_style(
        id,
        Style {
            size: Vec2::new(200., 96.),
            ..Default::default()
        },
    );
    let screen = Rect::new(0., 0., 200., 96.);
    ui.update(&InputState::default(), screen, 0.);
    for (unit, phase, delta, expected) in [
        (ScrollUnit::Lines, ScrollPhase::None, -1., 72.),
        (ScrollUnit::Pixels, ScrollPhase::Touching, -12.5, 84.5),
        (ScrollUnit::Pixels, ScrollPhase::Touching, 12.5, 72.),
        (ScrollUnit::Pixels, ScrollPhase::None, -0.5, 72.5),
        (ScrollUnit::Lines, ScrollPhase::None, 1., 0.5),
    ] {
        let mut input = InputState::default();
        input.mouse = screen.center();
        input.push(InputEvent::Scroll(Scroll {
            delta: Vec2::new(0., delta),
            unit,
            phase,
        }));
        ui.update(&input, screen, 0.016);
        let y = ui.get::<ListBox<String>>(id).unwrap().scroll_y();
        assert!((y - expected).abs() < 0.001, "{phase:?} {delta}: {y}");
    }
}

#[test]
fn cursor_reveal_is_immediate_but_explicit_scroll_not_snapped_back() {
    let mut lb = make_list(100, 24.0, 96.0); // 4 rows visible
    lb.scroll_discrete_notches(-1.0); // top 3
    assert_eq!(lb.top_row(), 3.0);
    // cursor is still 0; viewport change/layout should not snap back to cursor
    lb.set_viewport_height(96.0);
    assert_eq!(lb.top_row(), 3.0);
    assert_eq!(lb.scroll_y(), 72.0);

    // explicit navigation should reveal immediately
    let _ = lb.handle_key(Key::End, Modifiers::default());
    assert_eq!(lb.current_item(), Some(99));
    assert_eq!(lb.top_row(), 96.0); // 99 - 4 + 1
    let _ = lb.handle_key(Key::Home, Modifiers::default());
    assert_eq!(lb.current_item(), Some(0));
    assert_eq!(lb.top_row(), 0.0);
}

#[test]
fn reduced_motion_tick_snaps() {
    let mut lb = make_list(100, 24.0, 96.0);
    lb.scroll_discrete_notches(-1.0);
    assert!(!lb.tick_scroll(0.016, true));
    assert_eq!(lb.shown_row(), lb.top_row());
}
