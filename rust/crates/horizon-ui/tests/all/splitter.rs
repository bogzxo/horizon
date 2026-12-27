//! Two panes with a line between them.

use glam::Vec2;
use horizon_core::Rect;
use horizon_input::{InputEvent, InputState, Key, MouseButton};
use horizon_layout::{Fill, Style};
use horizon_ui::containers::{SplitAxis, Splitter};
use horizon_ui::controls::Button;
use horizon_ui::{Action, Ui, WidgetId};

const ROOM: Rect = Rect::new(0.0, 0.0, 405.0, 200.0);

struct Panes {
    ui: Ui,
    below: WidgetId,
    line: WidgetId,
    input: InputState,
    time: f64,
}

impl Panes {
    fn new(splitter: Splitter) -> Self {
        let fill = || Style {
            fill: Fill::Both,
            ..Style::default()
        };
        let mut ui = Ui::new();
        let below = ui.add(Button::new("Below"));
        ui.set_style(below, fill());
        let line = ui.add(splitter);
        ui.set_style(line, fill());
        let mut panes = Self {
            ui,
            below,
            line,
            input: InputState::default(),
            time: 0.0,
        };
        panes.after(1.0, InputEvent::moved(Vec2::ONE));
        panes
    }

    fn after(&mut self, seconds: f64, event: InputEvent) {
        self.time += seconds;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, ROOM, 0.02);
        self.input.end_frame();
    }

    fn hold(&mut self, down: bool, at: Vec2) {
        self.after(0.05, InputEvent::mouse(MouseButton::Left, down, at));
    }

    fn splitter(&self) -> &Splitter {
        self.ui.get(self.line).expect("the line")
    }

    fn first(&self) -> f32 {
        self.splitter().first_rect(ROOM).width
    }

    fn middle(&self) -> Vec2 {
        self.splitter().handle_rect(ROOM).center()
    }
}

#[test]
fn the_line_follows_the_pointer_and_stops_where_a_pane_would_be_too_small() {
    let mut panes = Panes::new(Splitter::horizontal(0.5).with_least(80.0, 120.0));
    assert_eq!(panes.first(), 200.0);
    // It is taken a little beside its middle, and doesn't jump there.
    let at = panes.middle() + Vec2::new(2.0, 0.0);
    panes.hold(true, at);
    assert_eq!(panes.first(), 200.0);
    panes.after(0.05, InputEvent::moved(at + Vec2::new(-60.0, 90.0)));
    assert_eq!(panes.first(), 140.0);
    assert!(
        panes
            .ui
            .drain_actions()
            .any(|(id, action)| id == panes.line && action == Action::Changed)
    );
    panes.after(0.05, InputEvent::moved(Vec2::new(5.0, 5.0)));
    assert_eq!(panes.first(), 80.0);
    panes.after(0.05, InputEvent::moved(Vec2::new(400.0, 5.0)));
    assert_eq!(panes.first(), 280.0);
    panes.hold(false, Vec2::new(400.0, 5.0));
    panes.after(0.05, InputEvent::moved(Vec2::new(200.0, 5.0)));
    assert_eq!(panes.first(), 280.0, "it was let go");
}

#[test]
fn a_double_click_puts_it_back_and_what_is_beside_it_gets_its_clicks() {
    let mut panes = Panes::new(Splitter::horizontal(0.3));
    let at = panes.middle();
    panes.after(1.0, InputEvent::moved(at));
    for down in [true, false, true, false] {
        panes.hold(down, at);
    }
    assert_eq!(panes.first(), 200.0);

    panes.ui.drain_actions().count();
    let beside = Vec2::new(30.0, 30.0);
    panes.after(1.0, InputEvent::moved(beside));
    panes.hold(true, beside);
    panes.hold(false, beside);
    let below = panes.below;
    assert!(
        panes
            .ui
            .drain_actions()
            .any(|(id, action)| id == below && action == Action::Pressed)
    );
}

#[test]
fn it_stays_in_the_middle_when_it_comes_near() {
    let mut panes = Panes::new(Splitter::horizontal(0.3).with_snap(12.0));
    let at = panes.middle();
    panes.hold(true, at);
    panes.after(0.05, InputEvent::moved(at + Vec2::new(90.0, 0.0)));
    assert_eq!(panes.first(), 210.0 - 10.0);
    panes.after(0.05, InputEvent::moved(at + Vec2::new(94.0, 0.0)));
    assert_eq!(panes.first(), 214.0);
}

#[test]
fn the_arrow_keys_move_it_and_pressing_it_leaves_the_keyboard() {
    let mut panes = Panes::new(Splitter::horizontal(0.5));
    let below = panes.below;
    panes.ui.set_focus(Some(below));
    let at = panes.middle();
    panes.hold(true, at);
    panes.hold(false, at);
    assert_eq!(panes.ui.focused(), Some(below));
    let line = panes.line;
    panes.ui.set_focus(Some(line));
    panes.after(1.0, InputEvent::key(Key::Right, true));
    assert_eq!(panes.first(), 208.0);
    panes.after(0.1, InputEvent::key(Key::Down, true));
    assert_eq!(panes.first(), 208.0);
}

#[test]
fn two_panes_without_room_share_it() {
    let splitter = Splitter::new(SplitAxis::Vertical, 0.9).with_least(150.0, 150.0);
    let (above, below) = (splitter.first_rect(ROOM), splitter.second_rect(ROOM));
    assert_eq!(above.height, 98.0);
    assert_eq!(below.y, 98.0 + Splitter::GAP);
    assert_eq!(below.bottom(), ROOM.bottom());
}
