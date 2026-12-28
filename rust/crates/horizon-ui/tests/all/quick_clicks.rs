//! A slow frame gets a press and its release together. The controls then do the same as when each came in a frame of its own.

use glam::Vec2;
use horizon_core::{Origin, Rect};
use horizon_graphics::Font;
use horizon_input::{InputEvent, InputState, MouseButton, Phase, Pointer};
use horizon_layout::Style;
use horizon_ui::choices::{ListBox, TabItem, TabStrip};
use horizon_ui::controls::{Button, CheckBox};
use horizon_ui::panels::TitleBar;
use horizon_ui::{Action, Ui, Widget};

const AREA: Rect = Rect::new(0.0, 0.0, 600.0, 200.0);

/// What `control` says after so many clicks at `at`, a tenth of a second from each press and each release to the next. They all
/// come in one frame, or each in its own.
fn says(control: impl Widget + 'static, size: Vec2, at: Vec2, clicks: usize, in_one_frame: bool) -> Vec<Action> {
    let mut ui = Ui::new();
    let id = ui.add(control);
    ui.set_style(id, Style { anchor: Origin::TopLeft, size, ..Style::default() });
    let mut input = InputState::default();
    ui.update(&input, AREA, 0.016);
    input.push_at(0.0, InputEvent::moved(at));
    ui.update(&input, AREA, 0.016);
    input.end_frame();
    ui.drain_actions().for_each(drop);
    let mut said = Vec::new();
    for turn in 0..clicks * 2 {
        let phase = if turn % 2 == 0 { Phase::Down } else { Phase::Up };
        input.push_at(1.0 + turn as f64 * 0.1, InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)));
        if !in_one_frame || turn + 1 == clicks * 2 {
            ui.update(&input, AREA, 0.016);
            input.end_frame();
            said.extend(ui.drain_actions().map(|(_, action)| action));
        }
    }
    assert_eq!(ui.captured(), None, "nothing holds the pointer afterwards");
    said
}

/// Both ways say the same after one click and after two, and never nothing.
fn hears_quick_clicks<W: Widget + 'static>(what: &str, size: Vec2, at: Vec2, control: impl Fn() -> W) -> [Vec<Action>; 2] {
    [1, 2].map(|clicks| {
        let slow = says(control(), size, at, clicks, false);
        assert!(!slow.is_empty(), "{what}, {clicks} slow");
        assert_eq!(says(control(), size, at, clicks, true), slow, "{what}, {clicks} in one frame");
        slow
    })
}

#[test]
fn a_button_counts_every_click_of_a_frame() {
    let size = Vec2::new(80.0, 24.0);
    let [one, two] = hears_quick_clicks("a button", size, size * 0.5, || Button::new("Run"));
    assert_eq!((one, two), (vec![Action::Pressed], vec![Action::Pressed; 2]));
    hears_quick_clicks("a tool button", size, size * 0.5, || Button::tool("Engine"));
    hears_quick_clicks("a check box", size, Vec2::new(8.0, 12.0), || CheckBox::new("Snap"));
}

#[test]
fn a_tab_and_a_row_take_a_click_within_one_frame() {
    let tabs = || TabStrip::new(["Code", "Design", "Both"].map(|name| TabItem::new(name.to_owned(), name)).to_vec());
    let size = Vec2::new(500.0, 32.0);
    let second = tabs().tab_bounds(&Font::ui(), Rect::from_min_size(Vec2::ZERO, size), 1);
    let at = Vec2::new(second.x + 12.0, second.center().y);
    hears_quick_clicks("a tab", size, at, tabs);
    let rows = || ListBox::new(["One", "Two", "Three"].map(str::to_owned).to_vec());
    hears_quick_clicks("a row", Vec2::new(200.0, 120.0), Vec2::new(40.0, 36.0), rows);
}

#[test]
fn a_title_bar_takes_a_click_within_one_frame() {
    let size = Vec2::new(600.0, 32.0);
    let bar = || TitleBar::new("A window");
    for index in 0..3 {
        let at = bar().button_bounds(Rect::from_min_size(Vec2::ZERO, size), index).center();
        hears_quick_clicks("a button of the window", size, at, bar);
    }
    let [one, two] = hears_quick_clicks("the bar itself", size, Vec2::new(300.0, 16.0), bar);
    assert_eq!(one, [Action::Custom("window.drag".into())]);
    assert_eq!(two, [Action::Custom("window.drag".into()), Action::Custom("window.maximize".into())], "a double click");
}
