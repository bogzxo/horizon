//! Tooltips of a [`UiCompositor`]: the next one comes at once, a press or a key puts them away.
use glam::{Vec2, vec2};
use horizon_core::{Origin, Rect};
use horizon_graphics::Canvas;
use horizon_input::{InputEvent, InputState, Key};
use horizon_layout::{Fill, Style};
use horizon_ui::{Ui, WidgetId};
use horizon_ui::compositor::{ModuleId, UiCompositor};
use horizon_ui::controls::{Button, Label};

struct Shown {
    compositor: UiCompositor,
    module: ModuleId,
    input: InputState,
}

impl Shown {
    fn new() -> (Self, [WidgetId; 2]) {
        let mut compositor = UiCompositor::new();
        let module = compositor.create_module();
        let buttons = [("Save", 0.0), ("Open", 100.0)].map(|(name, x)| {
            let ui = &mut compositor.module_mut(module).expect("a module").ui;
            let id = ui.add(Button::new(name));
            let place = Style { size: vec2(80.0, 30.0), position: vec2(x, 0.0), anchor: Origin::TopLeft, pivot: Some(Origin::TopLeft), ..Style::default() };
            ui.set_style(id, place);
            compositor.set_tooltip(module, id, format!("{name} (Ctrl+S)\nThe file"));
            id
        });
        (Self { compositor, module, input: InputState::default() }, buttons)
    }

    fn after(&mut self, seconds: f32, event: Option<InputEvent>) -> Option<WidgetId> {
        event.into_iter().for_each(|event| self.input.push(event));
        self.compositor.update(&self.input, Rect::new(0.0, 0.0, 800.0, 600.0), seconds);
        self.input.end_frame();
        self.compositor.tooltip_shown().map(|(module, id)| {
            assert_eq!(module, self.module);
            id
        })
    }
}

#[test]
fn the_next_tooltip_comes_at_once_until_somebody_types() {
    let (mut shown, [save, open]) = Shown::new();
    let at = |x: f32| Some(InputEvent::moved(Vec2::new(x, 15.0)));
    assert_eq!(shown.after(0.01, at(40.0)), None);
    assert_eq!(shown.after(0.3, None), None);
    assert_eq!(shown.after(0.3, None), Some(save));
    assert_eq!(shown.after(0.01, at(140.0)), Some(open));
    // The gap between two buttons is no reason to wait again.
    shown.after(0.01, at(90.0));
    assert_eq!(shown.after(0.01, at(40.0)), Some(save));
    assert_eq!(shown.after(0.01, Some(InputEvent::key(Key::A, true))), None);
    assert_eq!(shown.after(0.01, at(140.0)), None, "after a key it takes its time");
    assert_eq!(shown.after(0.3, None), None);
    assert_eq!(shown.after(0.3, None), Some(open));
}

/// Nothing is seen of a tooltip until it is due, so nothing is drawn for it.
#[test]
fn waiting_for_a_tooltip_draws_nothing() {
    let mut ui = Ui::new();
    let id = ui.add(Label::new("Save"));
    ui.set_style(id, Style { fill: Fill::Both, ..Style::default() });
    ui.set_tooltip(id, Some("Save (Ctrl+S)"));
    let mut input = InputState::default();
    let mut after = |ui: &mut Ui, seconds: f32, event: Option<InputEvent>| {
        event.into_iter().for_each(|event| input.push(event));
        ui.update(&input, Rect::new(0.0, 0.0, 200.0, 40.0), seconds);
        input.end_frame();
        let draws = ui.needs_redraw();
        ui.draw(&mut Canvas::new(), 1.0);
        draws
    };
    after(&mut ui, 0.01, Some(InputEvent::moved(vec2(40.0, 15.0))));
    // The first frames show the words.
    while after(&mut ui, 0.01, None) {
        assert_eq!(ui.tip_shown(), None, "it rests before its tooltip is due");
    }
    let due = ui.redraw_after_seconds().expect("a time to come back at");
    assert!(due > 0.05 && due < 0.5, "{due}");
    assert!(after(&mut ui, due + 0.02, None), "it comes");
    assert_eq!(ui.tip_shown(), Some("Save (Ctrl+S)"));
    assert!(ui.redraw_after_seconds().is_some_and(|next| next < 0.02), "it fades in");
    assert!(after(&mut ui, 0.2, None), "the last step of it is drawn too");
    assert!(!after(&mut ui, 1.0, None), "then it rests");
}
