//! Tooltips of a [`UiCompositor`]: the next one comes at once, a press or a key puts them away.
use glam::{Vec2, vec2};
use horizon_core::{Origin, Rect};
use horizon_input::{InputEvent, InputState, Key};
use horizon_layout::Style;
use horizon_ui::WidgetId;
use horizon_ui::compositor::{ModuleId, UiCompositor};
use horizon_ui::controls::Button;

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
