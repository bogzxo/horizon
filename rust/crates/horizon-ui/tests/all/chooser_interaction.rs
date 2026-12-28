use glam::Vec2;
use horizon_core::Rect;
use horizon_input::{InputEvent, InputState, Key, MouseButton};
use horizon_layout::Style;
use horizon_ui::palette::CommandPalette;
use horizon_ui::{Action, Ui, WidgetId};

const SCREEN: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);
const DT: f32 = 1.0 / 60.0;

struct Rig {
    ui: Ui,
    input: InputState,
    id: WidgetId,
    time: f64,
}
impl Rig {
    fn new(widget: impl horizon_ui::Widget, size: Vec2) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(widget);
        ui.set_style(
            id,
            Style {
                size,
                ..Default::default()
            },
        );
        let input = InputState::default();
        ui.update(&input, SCREEN, DT);
        Self {
            ui,
            input,
            id,
            time: 0.0,
        }
    }
    fn step(&mut self, event: InputEvent) {
        self.input.end_frame();
        self.time += 0.02;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, SCREEN, DT);
    }
    fn key(&mut self, key: Key) {
        self.step(InputEvent::key(key, true));
        self.step(InputEvent::key(key, false));
    }
    fn click(&mut self, at: Vec2) {
        self.step(InputEvent::moved(at));
        self.step(InputEvent::mouse(MouseButton::Left, true, at));
        self.step(InputEvent::mouse(MouseButton::Left, false, at));
    }
    fn actions(&mut self) -> Vec<Action> {
        self.ui.drain_actions().map(|(_, a)| a).collect()
    }
}

#[test]
fn outside_press_cancels_palette_once_and_restores_focus() {
    let mut rig = Rig::new(CommandPalette::new(vec![]), Vec2::new(500., 300.));
    let prior = rig.ui.add(horizon_ui::controls::Button::new("Workspace"));
    rig.ui.set_focus(Some(prior));
    rig.ui.set_modal(rig.id, true);
    rig.ui.update(&InputState::default(), SCREEN, DT);
    assert_eq!(rig.ui.focused(), Some(rig.id));
    rig.click(Vec2::splat(12.));
    assert_eq!(
        rig.actions()
            .iter()
            .filter(|a| matches!(a,Action::Custom(s) if s=="dismiss"))
            .count(),
        1
    );
    assert_eq!(rig.ui.focused(), Some(prior));
    assert!(!rig.ui.focusable_order().contains(&rig.id));
    rig.key(Key::Tab);
    assert_ne!(rig.ui.focused(), Some(rig.id));
}
