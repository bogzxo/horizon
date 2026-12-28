//! The shapes that a button of a bar can have: what a press on each does, and what somebody is told who doesn't see it.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_input::{InputEvent, InputState, Key, MouseButton};
use horizon_layout::{Fill, Style};
use horizon_ui::accessibility::{AccessNode, Role};
use horizon_ui::controls::{Tool, Toolbar};
use horizon_ui::{Action, Ui, Widget, WidgetId};

const ROOM: Rect = Rect::new(0.0, 0.0, 900.0, 40.0);

fn one_of_each() -> Toolbar {
    Toolbar::new(vec![
        Tool::words("3 of 12"),
        Tool::new("add", "Add").off_because("The file can only be read."),
        Tool::choice("list", "List", true),
        Tool::choice("tree", "Tree", false),
        Tool::letters("words", "ab", true).with_tip("Whole Words"),
        Tool::switch("live", "Live", false),
        Tool::opens("branch", "main"),
        Tool::link("definition", "greeting"),
    ])
}

/// What the bar says of its buttons, with where they are.
fn buttons() -> Vec<AccessNode> {
    one_of_each().access_node(ROOM).expect("a bar is said").children
}

struct Shown {
    ui: Ui,
    id: WidgetId,
    input: InputState,
    time: f64,
}

impl Shown {
    fn new() -> Self {
        let mut ui = Ui::new();
        let id = ui.add(one_of_each());
        ui.set_style(id, Style { fill: Fill::Both, ..Style::default() });
        let mut shown = Self { ui, id, input: InputState::default(), time: 0.0 };
        shown.after(InputEvent::moved(Vec2::new(-5.0, -5.0)));
        shown
    }

    fn after(&mut self, event: InputEvent) {
        self.time += 0.5;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, ROOM, 0.02);
        self.input.end_frame();
        self.ui.draw(&mut Canvas::new(), 1.0);
    }

    fn said(&mut self) -> Vec<String> {
        let said = self.ui.drain_actions().filter_map(|(_, action)| match action {
            Action::Custom(id) => Some(id),
            _ => None,
        });
        said.collect()
    }

    fn press(&mut self, at: Vec2) -> Vec<String> {
        self.after(InputEvent::moved(at));
        for down in [true, false] {
            self.after(InputEvent::mouse(MouseButton::Left, down, at));
        }
        self.said()
    }

    fn key(&mut self, key: Key) -> Vec<String> {
        self.after(InputEvent::key(key, true));
        self.after(InputEvent::key(key, false));
        self.said()
    }
}

#[test]
fn each_shape_says_what_it_is_and_how_it_stands() {
    let said: Vec<_> = buttons().into_iter().map(|node| (node.role, node.name)).collect();
    let expected = [
        (Role::Label, "3 of 12"),
        (Role::Button, "Add"),
        (Role::RadioButton, "List"),
        (Role::RadioButton, "Tree"),
        (Role::Switch, "Whole Words"),
        (Role::Switch, "Live"),
        (Role::ComboBox, "main"),
        (Role::Link, "greeting"),
    ];
    assert_eq!(said, expected.map(|(role, name)| (role, name.to_owned())));
    let all = buttons();
    assert!(all[1].is_disabled && all[1].description.contains("can only be read"), "why it is off: {:?}", all[1].description);
    assert_eq!([all[2].is_selected, all[3].is_selected], [true, false]);
    assert_eq!([all[4].is_checked, all[5].is_checked], [Some(true), Some(false)]);
}

#[test]
fn a_press_says_the_name_of_what_can_be_used_and_words_say_nothing() {
    let mut shown = Shown::new();
    let said: Vec<_> = buttons().iter().map(|node| shown.press(node.bounds.center())).collect();
    let nothing = Vec::<String>::new();
    assert_eq!(said[..2], [nothing.clone(), nothing]);
    let rest: Vec<_> = said[2..].concat();
    assert_eq!(rest, ["list", "tree", "words", "live", "branch", "definition"]);
}

#[test]
fn the_keyboard_passes_over_what_cannot_be_used() {
    let mut shown = Shown::new();
    shown.ui.set_focus(Some(shown.id));
    let mut said = Vec::new();
    for _ in 0..6 {
        said.extend(shown.key(Key::Enter));
        shown.key(Key::Right);
    }
    assert_eq!(said, ["list", "tree", "words", "live", "branch", "definition"]);
}
