//! Fingers, a mouse and keys driven through the compositor's own routing, the way a platform's events
//! reach a UI, rather than by calling a widget's handlers directly.
//!
//! C# reference: `horizon/Horizon.Tests/UI/UITouchRoutingTests.cs` (19 methods, `UICompositor.Touch.cs`
//! and `UICompositor.Input.cs` for what they exercise). Each test here keeps the C# test's name, order of
//! events and expectations. Where the Rust widgets have no counterpart of a C# property (`IsPressed`,
//! `OnPressed`, `OnContextMenu`) the test reads the same thing the Rust way and says so.
//!
//! - "Pressed" is `Ui::captured`, the button holds the pointer from the press until the release.
//! - "Hovered" is `Ui::hovered`.
//! - A click is an [`Action::Pressed`] drained from the module.
//! - A context menu is a right click that reaches a widget (`ProbeWidget::right_clicks`), because a Rust
//!   widget answers a right click in its own `event`.
//! - The soft keyboard is `Ui::soft_keyboard_requested`. Desktop IME is tested separately.

use std::cell::Cell;
use std::rc::Rc;

use glam::{Vec2, vec2};
use horizon_core::{Origin, Rect};
use horizon_graphics::Font;
use horizon_input::{InputEvent, InputState, Key, MouseButton, Phase, Pointer, Scroll};
use horizon_layout::Style;
use horizon_ui::choices::{Column, ListBox, Table};
use horizon_ui::compositor::{ModuleId, UiCompositor};
use horizon_ui::containers::vstack;
use horizon_ui::controls::{Button, Slider, TextBox};
use horizon_ui::lists::TableView;
use horizon_ui::panels::ScrollPanel;
use horizon_ui::tree::TreeView;
use horizon_ui::tree_widget::TreeWidget;
use horizon_ui::{Action, EventCtx, Paint, Ui, Widget, WidgetId};

const SCREEN: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);
const DT: f32 = 1.0 / 60.0;

/// What a widget that answers a right click sees of a gesture.
#[derive(Clone, Default)]
struct Seen {
    left_downs: Rc<Cell<u32>>,
    left_ups: Rc<Cell<u32>>,
    right_clicks: Rc<Cell<u32>>,
    cancels: Rc<Cell<u32>>,
}

struct ProbeWidget {
    seen: Seen,
}

impl Widget for ProbeWidget {
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        vec2(160.0, 50.0)
    }
    fn paint(&self, _ctx: &mut Paint<'_>) {}
    fn event(&mut self, ctx: &mut EventCtx, event: &horizon_input::Event) {
        let InputEvent::Pointer(p) = &event.event else {
            return;
        };
        let inside = ctx.bounds.contains(p.position);
        match (p.phase, p.button) {
            (Phase::Down, MouseButton::Left) if inside => {
                self.seen.left_downs.set(self.seen.left_downs.get() + 1);
                ctx.capture();
            }
            (Phase::Up, MouseButton::Left) => {
                if ctx.pressed {
                    self.seen.left_ups.set(self.seen.left_ups.get() + 1);
                    ctx.release();
                }
            }
            (Phase::Down, MouseButton::Right) if inside => {
                self.seen.right_clicks.set(self.seen.right_clicks.get() + 1);
                ctx.consume();
            }
            (Phase::Cancel, _) => {
                self.seen.cancels.set(self.seen.cancels.get() + 1);
                ctx.release();
            }
            _ => {}
        }
    }
    fn accepts_scroll(&self) -> bool {
        false
    }
}

/// A compositor with one module, an input queue and a clock, ticked at 60 Hz.
struct Rig {
    compositor: UiCompositor,
    module: ModuleId,
    input: InputState,
    time: f64,
    actions: Vec<(WidgetId, Action)>,
}

fn at(position: Vec2, size: Vec2) -> Style {
    Style {
        size,
        position,
        anchor: Origin::TopLeft,
        pivot: Some(Origin::TopLeft),
        ..Style::default()
    }
}

impl Rig {
    fn new() -> Self {
        let mut compositor = UiCompositor::new();
        let module = compositor.create_module();
        Self {
            compositor,
            module,
            input: InputState::default(),
            time: 0.0,
            actions: Vec::new(),
        }
    }

    fn ui(&mut self) -> &mut Ui {
        &mut self.compositor.module_mut(self.module).expect("module").ui
    }

    fn ui_ref(&self) -> &Ui {
        &self.compositor.module(self.module).expect("module").ui
    }

    fn button(&mut self, label: &str, position: Vec2) -> WidgetId {
        let ui = self.ui();
        let id = ui.add(Button::new(label));
        ui.set_style(id, at(position, vec2(160.0, 50.0)));
        id
    }

    fn probe(&mut self, position: Vec2) -> (WidgetId, Seen) {
        let seen = Seen::default();
        let ui = self.ui();
        let id = ui.add(ProbeWidget { seen: seen.clone() });
        ui.set_style(id, at(position, vec2(160.0, 50.0)));
        (id, seen)
    }

    fn tick(&mut self, ticks: usize) {
        for _ in 0..ticks {
            self.time += f64::from(DT);
            self.compositor.update(&self.input, SCREEN, DT);
            self.input.end_frame();
            self.actions.extend(
                self.compositor
                    .drain_actions()
                    .into_iter()
                    .map(|(_, widget, action)| (widget, action)),
            );
        }
    }

    /// The screen point of the middle of a widget, after the layout of the last tick.
    fn center(&self, id: WidgetId) -> Vec2 {
        let module = self.compositor.module(self.module).expect("module");
        let bounds = module.ui.bounds(id).expect("bounds");
        module.to_screen(bounds.center())
    }

    fn push(&mut self, event: InputEvent) {
        // Events are stamped with the time of the tick that reads them
        self.input.push_at(self.time + f64::from(DT), event);
    }

    fn finger(&mut self, phase: Phase, id: u64, position: Vec2) {
        self.push(InputEvent::Pointer(Pointer::touch(
            id, phase, position, 1.0,
        )));
    }

    fn mouse(&mut self, phase: Phase, position: Vec2, button: MouseButton) {
        self.push(InputEvent::Pointer(Pointer::mouse(phase, position, button)));
    }

    fn mouse_move(&mut self, position: Vec2) {
        self.mouse(Phase::Move, position, MouseButton::Unknown);
    }

    /// A finger down, one tick, up, two ticks.
    fn tap(&mut self, id: u64, position: Vec2) {
        self.finger(Phase::Down, id, position);
        self.tick(1);
        self.finger(Phase::Up, id, position);
        self.tick(2);
    }

    fn clicks(&self, id: WidgetId) -> usize {
        self.actions
            .iter()
            .filter(|(widget, action)| *widget == id && *action == Action::Pressed)
            .count()
    }

    fn pressed(&self, id: WidgetId) -> bool {
        self.ui_ref().captured() == Some(id)
    }

    fn hovered(&self, id: WidgetId) -> bool {
        self.ui_ref().hovered() == Some(id)
    }

    fn offset(&self, scroll: WidgetId) -> f32 {
        self.ui_ref()
            .get::<ScrollPanel>(scroll)
            .expect("scroll panel")
            .offset()
    }

    fn long_press_ticks(&self) -> usize {
        (self.compositor.long_press_time / DT) as usize + 3
    }
}

struct ScrollList {
    scroll: WidgetId,
    row: WidgetId,
    slider: WidgetId,
}

/// A vertical stack in the top left of what scrolls it, as tall as its rows.
fn top_stack(ui: &mut Ui, parent: WidgetId) -> WidgetId {
    let stack = vstack(ui, 0.0);
    ui.reparent(stack, Some(parent));
    let style = ui.style_mut(stack).expect("stack style");
    style.anchor = Origin::TopLeft;
    style.pivot = Some(Origin::TopLeft);
    stack
}

fn row_style() -> Style {
    Style {
        size: vec2(260.0, 40.0),
        ..Style::default()
    }
}

/// A scroll panel of twelve rows, the second of them a slider. `row_probe` makes the first row a probe.
fn add_scroll_list(rig: &mut Rig, probe: Option<Seen>) -> ScrollList {
    let ui = rig.ui();
    let scroll = ui.add(ScrollPanel::new());
    ui.set_style(scroll, at(vec2(250.0, 150.0), vec2(300.0, 200.0)));
    let stack = top_stack(ui, scroll);
    let mut row = None;
    let mut slider = None;
    for i in 0..12 {
        if i == 1 {
            let id = ui.add_child(stack, Slider::new(0.0, 1.0, 0.5));
            ui.set_style(id, row_style());
            slider = Some(id);
            continue;
        }
        let id = match (i, &probe) {
            (0, Some(seen)) => ui.add_child(stack, ProbeWidget { seen: seen.clone() }),
            _ => ui.add_child(stack, Button::new(format!("Row {i}"))),
        };
        ui.set_style(id, row_style());
        row.get_or_insert(id);
    }
    ScrollList {
        scroll,
        row: row.expect("row"),
        slider: slider.expect("slider"),
    }
}

#[test]
fn a_tap_clicks_once_and_leaves_nothing_hovered() {
    let mut rig = Rig::new();
    let button = rig.button("Go", vec2(320.0, 275.0));
    rig.tick(1);
    let spot = rig.center(button);

    rig.finger(Phase::Down, 1, spot);
    rig.tick(1);
    assert!(rig.pressed(button), "a finger down presses the button");
    assert!(rig.hovered(button), "and it is hovered while it is down");
    assert_eq!(rig.clicks(button), 0);

    rig.finger(Phase::Up, 1, spot);
    rig.tick(3);
    assert_eq!(rig.clicks(button), 1);
    assert!(!rig.pressed(button));
    assert!(!rig.hovered(button), "a finger that is up is over nothing");
    assert_eq!(rig.ui_ref().hovered(), None);
}

#[test]
fn a_tap_quicker_than_a_tick_still_clicks_exactly_once() {
    let mut rig = Rig::new();
    let button = rig.button("Go", vec2(320.0, 275.0));
    rig.tick(1);
    let spot = rig.center(button);

    rig.finger(Phase::Down, 7, spot);
    rig.finger(Phase::Up, 7, spot);
    rig.tick(4);
    assert_eq!(rig.clicks(button), 1);
}

#[test]
fn a_cancelled_finger_never_clicks() {
    let mut rig = Rig::new();
    let button = rig.button("Go", vec2(320.0, 275.0));
    rig.tick(1);
    let spot = rig.center(button);

    rig.finger(Phase::Down, 1, spot);
    rig.tick(1);
    rig.finger(Phase::Cancel, 1, spot);
    rig.tick(3);
    assert_eq!(rig.clicks(button), 0);
    assert!(!rig.pressed(button));
    assert!(!rig.hovered(button));
}

#[test]
fn a_second_finger_neither_clicks_nor_steals_the_first_ones_press() {
    let mut rig = Rig::new();
    let first = rig.button("A", vec2(150.0, 275.0));
    let second = rig.button("B", vec2(490.0, 275.0));
    rig.tick(1);
    let (first_at, second_at) = (rig.center(first), rig.center(second));

    rig.finger(Phase::Down, 1, first_at);
    rig.tick(1);
    rig.finger(Phase::Down, 2, second_at);
    rig.tick(1);

    // Both are there for a game, by their own ids
    assert_eq!(rig.input.touch_count(), 2);
    assert!(rig.input.touch(1).is_some());
    assert!(rig.input.touch(2).is_some());
    assert!(rig.pressed(first));
    assert!(!rig.pressed(second));

    rig.finger(Phase::Up, 2, second_at);
    rig.tick(2);
    assert_eq!(rig.clicks(second), 0);
    assert!(rig.pressed(first));

    rig.finger(Phase::Up, 1, first_at);
    rig.tick(2);
    assert_eq!(rig.clicks(first), 1);
    assert_eq!(rig.clicks(second), 0);
}

#[test]
fn a_finger_dragged_over_a_list_scrolls_it_and_clicks_nothing() {
    let mut rig = Rig::new();
    let list = add_scroll_list(&mut rig, None);
    rig.tick(2);
    assert!(
        rig.ui_ref()
            .get::<ScrollPanel>(list.scroll)
            .unwrap()
            .max_offset()
            > 0.0,
        "twelve rows of forty are more than two hundred"
    );

    let start = rig.center(list.row);
    rig.finger(Phase::Down, 1, start);
    rig.tick(1);
    // Up the screen, which is content moving up, which is further down the list
    for step in 1..=8 {
        rig.finger(Phase::Move, 1, start - vec2(0.0, step as f32 * 10.0));
        rig.tick(1);
    }

    assert!(rig.compositor.is_touch_panning());
    assert!(!rig.pressed(list.row));
    let scrolled = rig.offset(list.scroll);
    assert!(scrolled > 40.0, "scrolled {scrolled}");

    rig.finger(Phase::Up, 1, start - vec2(0.0, 80.0));
    rig.tick(3);
    assert_eq!(rig.clicks(list.row), 0);
    assert!(!rig.compositor.is_touch_panning());
    assert_eq!(rig.ui_ref().hovered(), None);
}

#[test]
fn a_wobble_inside_the_slop_is_still_a_tap_on_a_row() {
    let mut rig = Rig::new();
    let list = add_scroll_list(&mut rig, None);
    rig.tick(2);

    let start = rig.center(list.row);
    rig.finger(Phase::Down, 1, start);
    rig.tick(1);
    rig.finger(Phase::Move, 1, start + vec2(3.0, -4.0));
    rig.tick(1);
    rig.finger(Phase::Up, 1, start + vec2(3.0, -4.0));
    rig.tick(2);
    assert_eq!(rig.clicks(list.row), 1);
    assert_eq!(rig.offset(list.scroll), 0.0);
}

#[test]
fn a_slider_in_a_list_keeps_its_drag() {
    let mut rig = Rig::new();
    let list = add_scroll_list(&mut rig, None);
    rig.tick(2);

    let start = rig.center(list.slider);
    rig.finger(Phase::Down, 1, start);
    rig.tick(1);
    for step in 1..=6 {
        rig.finger(
            Phase::Move,
            1,
            start + vec2(step as f32 * 15.0, -(step as f32) * 12.0),
        );
        rig.tick(1);
    }
    rig.finger(Phase::Up, 1, start + vec2(90.0, -72.0));
    rig.tick(2);

    let value = rig.ui_ref().get::<Slider>(list.slider).unwrap().value;
    assert!(value > 0.6, "value {value}");
    assert_eq!(rig.offset(list.scroll), 0.0);
}

#[test]
fn a_list_at_its_end_hands_the_drag_to_the_list_it_is_in() {
    let mut rig = Rig::new();
    let (outer, inner) = {
        let ui = rig.ui();
        let outer = ui.add(ScrollPanel::new());
        ui.set_style(outer, at(vec2(240.0, 100.0), vec2(320.0, 220.0)));
        let outer_stack = top_stack(ui, outer);
        let inner = ui.add_child(outer_stack, ScrollPanel::new());
        ui.set_style(
            inner,
            Style {
                size: vec2(280.0, 120.0),
                ..Style::default()
            },
        );
        let inner_stack = top_stack(ui, inner);
        for i in 0..4 {
            let b = ui.add_child(inner_stack, Button::new(format!("Inner {i}")));
            ui.set_style(
                b,
                Style {
                    size: vec2(240.0, 40.0),
                    ..Style::default()
                },
            );
        }
        for i in 0..8 {
            let b = ui.add_child(outer_stack, Button::new(format!("Outer {i}")));
            ui.set_style(
                b,
                Style {
                    size: vec2(280.0, 40.0),
                    ..Style::default()
                },
            );
        }
        (outer, inner)
    };
    rig.tick(2);
    let inner_max = rig.ui_ref().get::<ScrollPanel>(inner).unwrap().max_offset();
    assert!(inner_max > 0.0);
    assert!(rig.ui_ref().get::<ScrollPanel>(outer).unwrap().max_offset() > 0.0);

    rig.ui()
        .get_mut::<ScrollPanel>(inner)
        .unwrap()
        .set_offset(inner_max);
    rig.tick(1);
    let start = rig.center(inner);
    rig.finger(Phase::Down, 1, start);
    rig.tick(1);
    for step in 1..=6 {
        rig.finger(Phase::Move, 1, start - vec2(0.0, step as f32 * 12.0));
        rig.tick(1);
    }
    rig.finger(Phase::Up, 1, start - vec2(0.0, 72.0));
    rig.tick(1);

    assert!((rig.offset(inner) - inner_max).abs() < 0.01);
    let moved = rig.offset(outer);
    assert!(moved > 20.0, "outer {moved}");
}

#[test]
fn a_flicked_list_carries_on_after_the_finger_lifts() {
    let mut rig = Rig::new();
    let list = add_scroll_list(&mut rig, None);
    rig.tick(2);

    let start = rig.center(list.row);
    rig.finger(Phase::Down, 1, start);
    rig.tick(1);
    for step in 1..=4 {
        rig.finger(Phase::Move, 1, start - vec2(0.0, step as f32 * 20.0));
        rig.tick(1);
    }
    rig.finger(Phase::Up, 1, start - vec2(0.0, 80.0));
    rig.tick(1);
    let lifted = rig.offset(list.scroll);
    rig.tick(10);
    let after = rig.offset(list.scroll);
    assert!(after > lifted, "{after} after {lifted}");
}

#[test]
fn a_long_press_opens_the_context_menu_and_does_not_click() {
    let mut rig = Rig::new();
    let (probe, seen) = rig.probe(vec2(320.0, 275.0));
    rig.tick(1);
    let spot = rig.center(probe);

    rig.finger(Phase::Down, 1, spot);
    rig.tick(rig.long_press_ticks());
    assert_eq!(seen.right_clicks.get(), 1, "what a right click would do");
    assert!(!rig.pressed(probe), "and the press is let go of");

    rig.finger(Phase::Up, 1, spot);
    rig.tick(2);
    assert_eq!(seen.right_clicks.get(), 1);
    assert_eq!(seen.left_ups.get(), 0, "the press is not a click");
}

#[test]
fn a_long_press_with_nothing_to_offer_is_a_held_click() {
    let mut rig = Rig::new();
    let button = rig.button("Go", vec2(320.0, 275.0));
    rig.tick(1);
    let spot = rig.center(button);

    rig.finger(Phase::Down, 1, spot);
    rig.tick(rig.long_press_ticks());
    rig.finger(Phase::Up, 1, spot);
    rig.tick(2);
    assert_eq!(rig.clicks(button), 1);
}

#[test]
fn a_tapped_text_box_takes_the_focus_on_release_asks_for_the_soft_keyboard_and_types() {
    let mut rig = Rig::new();
    let (text_box, button) = {
        let ui = rig.ui();
        let text_box = ui.add(TextBox::new(""));
        ui.set_style(text_box, at(vec2(280.0, 200.0), vec2(240.0, 40.0)));
        (text_box, ())
    };
    let _ = button;
    let go = rig.button("Go", vec2(320.0, 400.0));
    rig.tick(1);
    let spot = rig.center(text_box);

    rig.finger(Phase::Down, 1, spot);
    rig.tick(1);
    assert_ne!(
        rig.ui_ref().focused(),
        Some(text_box),
        "not until it is let go of"
    );
    rig.finger(Phase::Up, 1, spot);
    rig.tick(1);
    assert_eq!(rig.ui_ref().focused(), Some(text_box));
    assert!(
        rig.ui_ref().ime_enabled(),
        "the text input method is enabled"
    );
    assert!(
        rig.ui_ref().soft_keyboard_requested(),
        "the soft keyboard is asked for"
    );

    rig.push(InputEvent::Text("hi!".to_owned()));
    rig.tick(1);
    rig.push(InputEvent::key(Key::Backspace, true));
    rig.push(InputEvent::key(Key::Backspace, false));
    rig.tick(2);
    assert_eq!(rig.ui_ref().get::<TextBox>(text_box).unwrap().text(), "hi");

    let go_at = rig.center(go);
    rig.tap(2, go_at);
    assert_ne!(rig.ui_ref().focused(), Some(text_box));
    assert!(!rig.ui_ref().ime_enabled());
    assert!(
        !rig.ui_ref().soft_keyboard_requested(),
        "and it is put away again"
    );
}

#[test]
fn a_mouse_clicked_text_box_needs_no_soft_keyboard() {
    let mut rig = Rig::new();
    let text_box = {
        let ui = rig.ui();
        let id = ui.add(TextBox::new(""));
        ui.set_style(id, at(vec2(280.0, 280.0), vec2(240.0, 40.0)));
        id
    };
    rig.tick(1);
    let spot = rig.center(text_box);

    rig.mouse_move(spot);
    rig.mouse(Phase::Down, spot, MouseButton::Left);
    rig.tick(1);
    assert_eq!(rig.ui_ref().focused(), Some(text_box));
    rig.mouse(Phase::Up, spot, MouseButton::Left);
    rig.tick(1);
    assert!(rig.ui_ref().ime_enabled(), "desktop IME is available");
    assert!(
        !rig.ui_ref().soft_keyboard_requested(),
        "a mouse brings no soft keyboard"
    );
}

#[test]
fn the_mouse_hovers_again_once_it_moves_after_a_finger() {
    let mut rig = Rig::new();
    let left = rig.button("Left", vec2(150.0, 275.0));
    let right = rig.button("Right", vec2(490.0, 275.0));
    rig.tick(1);
    let (left_at, right_at) = (rig.center(left), rig.center(right));

    rig.mouse_move(left_at);
    rig.tick(1);
    assert!(rig.hovered(left));

    rig.tap(1, right_at);
    assert_eq!(rig.clicks(right), 1);
    assert!(!rig.hovered(left));
    assert!(!rig.hovered(right));

    // The mouse hasn't moved, so it isn't over anything as far as the UI is concerned until it does
    rig.tick(1);
    assert_eq!(rig.ui_ref().hovered(), None);

    rig.mouse_move(left_at + vec2(2.0, 0.0));
    rig.tick(1);
    assert!(rig.hovered(left));

    rig.mouse(Phase::Down, left_at, MouseButton::Left);
    rig.tick(1);
    rig.mouse(Phase::Up, left_at, MouseButton::Left);
    rig.tick(1);
    assert_eq!(rig.clicks(left), 1);
}

#[test]
fn a_finger_waits_while_the_mouse_is_dragging() {
    let mut rig = Rig::new();
    let left = rig.button("Left", vec2(150.0, 275.0));
    let right = rig.button("Right", vec2(490.0, 275.0));
    rig.tick(1);
    let (left_at, right_at) = (rig.center(left), rig.center(right));

    rig.mouse_move(left_at);
    rig.mouse(Phase::Down, left_at, MouseButton::Left);
    rig.tick(1);
    rig.finger(Phase::Down, 1, right_at);
    rig.tick(1);
    rig.finger(Phase::Up, 1, right_at);
    rig.tick(1);
    assert!(rig.pressed(left));
    assert_eq!(rig.clicks(right), 0);

    rig.mouse(Phase::Up, left_at, MouseButton::Left);
    rig.tick(1);
    assert_eq!(rig.clicks(left), 1);
    assert_eq!(rig.clicks(right), 0);
}

#[test]
fn the_right_mouse_button_and_the_wheel_still_route() {
    let mut rig = Rig::new();
    let seen = Seen::default();
    let list = add_scroll_list(&mut rig, Some(seen.clone()));
    rig.tick(2);

    let row_at = rig.center(list.row);
    rig.mouse_move(row_at);
    rig.mouse(Phase::Down, row_at, MouseButton::Right);
    rig.tick(1);
    rig.mouse(Phase::Up, row_at, MouseButton::Right);
    rig.tick(1);
    assert_eq!(seen.right_clicks.get(), 1);

    rig.push(InputEvent::Scroll(Scroll::lines(vec2(0.0, -1.0))));
    rig.tick(30);
    assert!(rig.offset(list.scroll) > 0.0);
}

#[test]
fn middle_click_scrolls_a_panel_and_second_click_stops_it() {
    let mut rig = Rig::new();
    let list = add_scroll_list(&mut rig, None);
    rig.tick(2);
    let spot = rig.center(list.scroll);

    rig.mouse_move(spot);
    rig.mouse(Phase::Down, spot, MouseButton::Middle);
    rig.tick(1);
    rig.mouse(Phase::Up, spot, MouseButton::Middle);
    rig.tick(1);
    assert!(
        rig.compositor.auto_scroll_origin().is_some(),
        "a quick click latches it on"
    );
    rig.mouse_move(spot + vec2(0.0, 70.0));
    rig.tick(20);
    assert!(rig.offset(list.scroll) > 0.0);

    rig.mouse(Phase::Down, spot, MouseButton::Middle);
    rig.tick(1);
    assert_eq!(
        rig.compositor.auto_scroll_origin(),
        None,
        "a second click puts it away"
    );
    let stopped = rig.offset(list.scroll);
    rig.mouse(Phase::Up, spot, MouseButton::Middle);
    rig.tick(10);
    assert_eq!(rig.offset(list.scroll), stopped);
}

#[test]
fn middle_scroll_does_not_start_behind_an_unscrollable_front_panel() {
    let mut rig = Rig::new();
    let list = add_scroll_list(&mut rig, None);
    let front = rig.compositor.create_module();
    {
        let ui = &mut rig.compositor.module_mut(front).expect("front").ui;
        let button = ui.add(Button::new("Front"));
        ui.set_style(button, at(vec2(250.0, 150.0), vec2(300.0, 200.0)));
    }
    rig.tick(2);
    let spot = rig.center(list.scroll);

    rig.mouse_move(spot);
    rig.mouse(Phase::Down, spot, MouseButton::Middle);
    rig.tick(1);
    assert_eq!(rig.compositor.auto_scroll_origin(), None);
    assert_eq!(rig.offset(list.scroll), 0.0);
    rig.compositor.remove_module(front);
}

/// What kind of view a middle-button autoscroll test drives, the three that scroll by rows.
#[derive(Clone, Copy, Debug)]
enum RowView {
    List,
    Tree,
    Table,
}

// Keep the three reference cases independent so a failed list step cannot
// prevent the tree and table assertions from running.
mod middle_scroll_moves_row_views_by_small_continuous_steps_and_stops_on_release {
    use super::*;

    #[test]
    fn list() {
        check(RowView::List);
    }
    #[test]
    fn tree() {
        check(RowView::Tree);
    }
    #[test]
    fn table() {
        check(RowView::Table);
    }

    fn check(kind: RowView) {
        let mut rig = Rig::new();
        let view = {
            let ui = rig.ui();
            let id = match kind {
                RowView::List => ui.add(ListBox::new(
                    (0..80).map(|i| format!("item {i}")).collect::<Vec<_>>(),
                )),
                RowView::Tree => {
                    let mut tree = TreeView::new();
                    for i in 0..80 {
                        let node = tree.create_node(format!("item {i}"));
                        tree.add_root(node);
                    }
                    ui.add(TreeWidget::new(tree))
                }
                RowView::Table => ui.add(TableView::new(Table::new(
                    vec![Column::new("name", "Name", 200.0)],
                    (0..80).map(|i| vec![format!("item {i}")]).collect(),
                ))),
            };
            ui.set_style(id, at(vec2(250.0, 150.0), vec2(300.0, 200.0)));
            id
        };
        rig.compositor.middle_scroll_speed = 0.25;
        rig.tick(2);
        let offset = |rig: &Rig| -> f32 {
            match kind {
                RowView::List => rig
                    .ui_ref()
                    .get::<ListBox<String>>(view)
                    .unwrap()
                    .scroll_y(),
                RowView::Tree => rig
                    .ui_ref()
                    .get::<TreeWidget>(view)
                    .unwrap()
                    .scroll_offset(),
                RowView::Table => rig
                    .ui_ref()
                    .get::<TableView>(view)
                    .unwrap()
                    .table
                    .scroll_y(),
            }
        };
        let spot = rig.center(view);
        rig.mouse_move(spot);
        rig.mouse(Phase::Down, spot, MouseButton::Middle);
        rig.tick(1);
        assert!(rig.compositor.auto_scroll_origin().is_some(), "{kind:?}");
        rig.mouse_move(spot + vec2(0.0, 20.0));
        for tick in 0..8 {
            let before = offset(&rig);
            rig.tick(1);
            let step = offset(&rig) - before;
            assert!(
                (0.01..=1.0).contains(&step),
                "{kind:?} tick {tick} moved {step}"
            );
        }
        rig.mouse(Phase::Up, spot + vec2(0.0, 20.0), MouseButton::Middle);
        rig.tick(1);
        assert_eq!(rig.compositor.auto_scroll_origin(), None, "{kind:?}");
        let stopped = offset(&rig);
        rig.tick(20);
        assert_eq!(offset(&rig), stopped, "{kind:?} stops on release");

        rig.mouse(Phase::Down, spot, MouseButton::Middle);
        rig.tick(1);
        rig.mouse_move(spot - vec2(0.0, 20.0));
        rig.tick(1);
        assert!(offset(&rig) < stopped, "{kind:?} goes back up");
    }
}

#[test]
fn a_pan_routes_from_the_original_contact_without_a_mouse_hover() {
    let mut rig = Rig::new();
    let list = add_scroll_list(&mut rig, None);
    rig.tick(2);
    let start = rig.center(list.row);
    rig.finger(Phase::Down, 1, start);
    rig.tick(1);
    for step in 1..=4 {
        rig.finger(Phase::Move, 1, start - vec2(0.0, step as f32 * 10.0));
        rig.tick(1);
        if step > 1 {
            assert!(rig.compositor.is_touch_panning());
            assert!(rig.offset(list.scroll) > 0.);
            assert!(!rig.pressed(list.row));
        }
    }
    rig.finger(Phase::Cancel, 1, start);
    rig.tick(1);
    assert_eq!(rig.clicks(list.row), 0);
    assert!(!rig.compositor.is_touch_panning());
}

#[test]
fn a_held_tooltip_appears_after_lift_and_prevents_a_click() {
    let mut rig = Rig::new();
    let button = rig.button("Go", vec2(320., 275.));
    rig.compositor
        .set_tooltip(rig.module, button, "Open project");
    rig.tick(1);
    let at = rig.center(button);
    rig.finger(Phase::Down, 1, at);
    rig.tick(rig.long_press_ticks());
    assert_eq!(rig.compositor.tooltip_shown(), None);
    assert!(!rig.pressed(button));
    rig.finger(Phase::Up, 1, at);
    rig.tick(2);
    assert_eq!(rig.compositor.tooltip_shown(), Some((rig.module, button)));
    assert_eq!(rig.clicks(button), 0);
}

#[test]
fn replacing_the_scroll_tree_does_not_transfer_a_pan() {
    let mut rig = Rig::new();
    let original = add_scroll_list(&mut rig, None);
    rig.tick(2);
    let start = rig.center(original.row);
    rig.finger(Phase::Down, 7, start);
    rig.tick(1);
    rig.finger(Phase::Move, 7, start - vec2(0., 24.));
    rig.tick(1);
    assert!(rig.offset(original.scroll) > 0.);
    assert!(rig.ui().remove(original.scroll));
    let replacement = add_scroll_list(&mut rig, None);
    rig.tick(2);
    rig.finger(Phase::Move, 7, start - vec2(0., 50.));
    rig.tick(1);
    rig.finger(Phase::Up, 7, start - vec2(0., 50.));
    rig.tick(5);
    assert_eq!(rig.offset(replacement.scroll), 0.);
    assert_eq!(rig.clicks(replacement.row), 0);
}

#[test]
fn tree_scrollability_tracks_the_current_viewport_before_paint() {
    let mut rig = Rig::new();
    let mut tree = TreeView::new();
    for i in 0..6 {
        let node = tree.create_node(format!("row {i}"));
        tree.add_root(node);
    }
    let id = rig.ui().add(TreeWidget::new(tree));
    for (height, overflow) in [(360., false), (70., true), (360., false)] {
        rig.ui()
            .set_style(id, at(vec2(260., 100.), vec2(280., height)));
        rig.tick(2);
        let at = rig.center(id);
        assert_eq!(rig.ui_ref().accepts_scroll(id), overflow);
        assert_eq!(rig.compositor.scrolls_at(at), overflow);
        rig.mouse_move(at);
        rig.mouse(Phase::Down, at, MouseButton::Middle);
        rig.tick(1);
        assert_eq!(rig.compositor.auto_scroll_origin().is_some(), overflow);
        rig.mouse_move(at + vec2(0., 35.));
        rig.tick(3);
        let offset = rig.ui_ref().get::<TreeWidget>(id).unwrap().scroll_offset();
        if overflow {
            assert!(offset > 0.);
        } else {
            assert_eq!(offset, 0.);
        }
        rig.mouse(Phase::Up, at + vec2(0., 35.), MouseButton::Middle);
        rig.tick(1);
    }
}
