//! The way to where one is, and a list of single lines.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_input::{InputEvent, InputState, Key, MouseButton};
use horizon_layout::{Fill, Style};
use horizon_ui::controls::Breadcrumbs;
use horizon_ui::lists::{LineList, LinePart, LineTool, LineValue, ListLine};
use horizon_ui::look::Icon;
use horizon_ui::theme::Tone;
use horizon_ui::{Action, Ui, Widget, WidgetId};

/// One widget that fills a place.
struct Shown {
    ui: Ui,
    id: WidgetId,
    room: Rect,
    input: InputState,
    time: f64,
}

impl Shown {
    fn new(widget: impl Widget + 'static, width: f32, height: f32) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(widget);
        ui.set_style(
            id,
            Style {
                fill: Fill::Both,
                ..Style::default()
            },
        );
        let mut shown = Self {
            ui,
            id,
            room: Rect::new(0.0, 0.0, width, height),
            input: InputState::default(),
            time: 0.0,
        };
        shown.after(1.0, InputEvent::moved(Vec2::new(-5.0, -5.0)));
        shown
    }

    fn after(&mut self, seconds: f64, event: InputEvent) {
        self.time += seconds;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, self.room, 0.02);
        self.input.end_frame();
        self.ui.draw(&mut Canvas::new(), 1.0);
    }

    fn press(&mut self, at: Vec2) -> Vec<Action> {
        self.after(1.0, InputEvent::moved(at));
        for down in [true, false] {
            self.after(0.05, InputEvent::mouse(MouseButton::Left, down, at));
        }
        self.said()
    }

    fn key(&mut self, key: Key) -> Vec<Action> {
        self.after(0.1, InputEvent::key(key, true));
        self.after(0.1, InputEvent::key(key, false));
        self.said()
    }

    fn said(&mut self) -> Vec<Action> {
        self.ui.drain_actions().map(|(_, action)| action).collect()
    }

    /// What a press says at each place along the middle, each answer once.
    fn along(&mut self) -> Vec<Action> {
        let mut all = Vec::new();
        let mut x = 1.0;
        while x < self.room.width {
            for said in self.press(Vec2::new(x, self.room.height * 0.5)) {
                if all.last() != Some(&said) {
                    all.push(said);
                }
            }
            x += 4.0;
        }
        all
    }
}

const WAY: [&str; 4] = [
    "a folder with a long name",
    "another long folder",
    "src",
    "main.rs",
];

#[test]
fn each_word_of_the_way_can_be_pressed() {
    let mut shown = Shown::new(Breadcrumbs::with_parts(WAY).bar(), 600.0, 30.0);
    assert_eq!(shown.along(), [0, 1, 2, 3].map(Action::Selected));
}

#[test]
fn where_the_way_does_not_fit_its_end_stays() {
    let mut shown = Shown::new(Breadcrumbs::with_parts(WAY).bar(), 170.0, 30.0);
    assert_eq!(
        shown.along(),
        [2, 3].map(Action::Selected),
        "the ellipsis goes nowhere"
    );
    let mut shown = Shown::new(Breadcrumbs::with_parts(WAY).bar(), 60.0, 30.0);
    assert_eq!(
        shown.along(),
        [Action::Selected(3)],
        "the last one is cut short"
    );
}

#[test]
fn the_arrow_keys_go_along_the_way() {
    let mut shown = Shown::new(Breadcrumbs::with_parts(WAY).bar(), 600.0, 30.0);
    shown.ui.set_focus(Some(shown.id));
    assert_eq!(shown.key(Key::Enter), [Action::Selected(3)]);
    shown.key(Key::Left);
    shown.key(Key::Left);
    assert_eq!(shown.key(Key::Enter), [Action::Selected(1)]);
    shown.key(Key::Home);
    shown.key(Key::Left);
    assert_eq!(shown.key(Key::Space), [Action::Selected(0)]);
}

fn lines(many: usize) -> Vec<ListLine> {
    (0..many)
        .map(|at| ListLine {
            name: format!("line {at}"),
            ..ListLine::default()
        })
        .collect()
}

#[test]
fn a_line_is_chosen_with_the_pointer_or_the_keys() {
    let mut list = LineList::new("Nothing here");
    list.set_lines(lines(5));
    let high = list.whole() / 5.0;
    let mut shown = Shown::new(list, 300.0, 200.0);
    assert_eq!(
        shown.press(Vec2::new(40.0, high * 1.5)),
        [Action::Selected(1)]
    );
    shown.ui.set_focus(Some(shown.id));
    assert!(
        shown.key(Key::Down).is_empty(),
        "a line is only taken with Enter"
    );
    assert_eq!(shown.key(Key::Enter), [Action::Selected(2)]);
    assert!(
        shown.press(Vec2::new(40.0, 195.0)).is_empty(),
        "there is no line"
    );
}

#[test]
fn the_line_under_the_pointer_has_its_button() {
    let mut list = LineList::new("Nothing here").with_offer("Bring Back");
    list.set_lines(lines(3));
    let mut shown = Shown::new(list, 300.0, 100.0);
    assert_eq!(
        shown.press(Vec2::new(280.0, 12.0)),
        [Action::Custom("0".into())]
    );
    assert_eq!(shown.press(Vec2::new(40.0, 12.0)), [Action::Selected(0)]);
}

#[test]
fn the_chosen_line_comes_into_view() {
    let mut list = LineList::new("Nothing here");
    list.set_lines(lines(40));
    list.choose(Some(39));
    let mut shown = Shown::new(list, 300.0, 100.0);
    assert_eq!(shown.press(Vec2::new(40.0, 88.0)), [Action::Selected(39)]);
}

fn values() -> Vec<ListLine> {
    vec![
        ListLine {
            name: "speed".into(),
            value: Some(LineValue::new("7.5")),
            keeps_room: true,
            tools: vec![
                LineTool::new(Icon::ADD, "Watch it"),
                LineTool::new(Icon::CLOSE, "Take it away"),
            ],
            ..ListLine::default()
        },
        ListLine {
            name: "velocity".into(),
            value: Some(LineValue {
                before: "0".into(),
                now: "7.27 and much more than there is room for in a list this wide".into(),
                tone: Some(Tone::Warning),
            }),
            point: Some((Tone::Warning, true)),
            ..ListLine::default()
        },
    ]
}

#[test]
fn a_line_has_icons_of_its_own() {
    let mut list = LineList::new("Nothing here");
    list.set_lines(values());
    let mut shown = Shown::new(list, 300.0, 100.0);
    let last = shown.press(Vec2::new(285.0, 12.0));
    assert_eq!(LineList::tool(&last[0]), Some((0, 1)), "{last:?}");
    let first = shown.press(Vec2::new(262.0, 12.0));
    assert_eq!(LineList::tool(&first[0]), Some((0, 0)), "{first:?}");
    assert_eq!(shown.press(Vec2::new(40.0, 12.0)), [Action::Selected(0)]);
    // A line without icons is chosen there as well.
    assert_eq!(shown.press(Vec2::new(285.0, 38.0)), [Action::Selected(1)]);
}

/// Such as a breakpoint, which is switched off without going to its line.
#[test]
fn the_point_of_a_line_is_pressed_by_itself() {
    let mut list = LineList::new("Nothing here");
    list.set_lines(values());
    let mut shown = Shown::new(list, 300.0, 100.0);
    assert_eq!(shown.press(Vec2::new(20.0, 38.0)), [Action::Command(1)]);
    assert_eq!(shown.press(Vec2::new(60.0, 38.0)), [Action::Selected(1)]);
    shown.ui.set_focus(Some(shown.id));
    assert_eq!(shown.key(Key::Space), [Action::Command(1)]);
    assert_eq!(shown.press(Vec2::new(20.0, 12.0)), [Action::Selected(0)]);
    assert_eq!(shown.key(Key::Space), [], "it has no point");
}

#[test]
fn a_value_that_is_cut_is_in_the_tooltip() {
    let mut list = LineList::new("Nothing here");
    list.set_lines(values());
    let bounds = Rect::new(0.0, 0.0, 300.0, 100.0);
    assert_eq!(list.tooltip_at(bounds, Vec2::new(60.0, 12.0)), None);
    let said = list.tooltip_at(bounds, Vec2::new(60.0, 38.0));
    assert!(said.is_some_and(
        |said| said.starts_with("velocity\n0 \u{2192} 7.27") && said.ends_with("wide")
    ));
    assert_eq!(
        list.tooltip_at(bounds, Vec2::new(285.0, 12.0)).as_deref(),
        Some("Take it away")
    );
}

#[test]
fn a_value_is_typed_where_it_stands() {
    let mut list = LineList::new("Nothing here");
    list.set_lines(values());
    list.edit(0, LinePart::Value, "7.5", "");
    let mut shown = Shown::new(list, 300.0, 100.0);
    shown.ui.set_focus(Some(shown.id));
    shown.after(0.1, InputEvent::Text("9".into()));
    shown.said();
    assert_eq!(
        shown.key(Key::Enter),
        [Action::Submitted("9".into())],
        "what was there is chosen and typed over"
    );
    assert_eq!(
        shown.key(Key::Enter),
        [Action::Selected(0)],
        "and the keyboard is in the list again"
    );

    let mut list = LineList::new("Nothing here");
    list.set_lines(values());
    list.edit(1, LinePart::Name, "", "An expression");
    assert_eq!((list.is_editing(), list.edited()), (true, Some(1)));
    list.change_lines(values().split_off(1), |at| at.checked_sub(1));
    assert_eq!(
        (list.edited(), list.chosen()),
        (Some(0), Some(0)),
        "it is typed into the same line"
    );
    list.set_lines(Vec::new());
    assert!(!list.is_editing(), "its line is gone");
}
