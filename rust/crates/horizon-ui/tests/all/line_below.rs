//! What stands below the chosen line of a list: texts, places they lead to, and buttons.

use std::rc::Rc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_input::{InputEvent, InputState, Key, MouseButton};
use horizon_layout::{Fill, Style};
use horizon_ui::accessibility::{AccessNode, Role};
use horizon_ui::controls::Tool;
use horizon_ui::lists::{BelowText, LineBelow, LineList, LineSource, ListLine};
use horizon_ui::theme::Tone;
use horizon_ui::{Action, Ui, Widget, WidgetId};

const BOUNDS: Rect = Rect::new(0.0, 0.0, 400.0, 300.0);

/// Lines that know which one they are.
struct Tests(Vec<u64>);

impl LineSource for Tests {
    fn count(&self) -> usize {
        self.0.len()
    }

    fn line(&self, at: usize) -> ListLine {
        ListLine {
            name: format!("test {}", self.0[at]),
            ..ListLine::default()
        }
    }

    fn id(&self, at: usize) -> Option<u64> {
        self.0.get(at).copied()
    }
}

fn reason() -> LineBelow {
    LineBelow {
        texts: vec![
            BelowText::new("coins is 0, not 1", Some(Tone::Danger)),
            BelowText::link("Doors.hor, line 19"),
        ],
        rest: "in the output".to_owned(),
        tools: vec![
            Tool::new("debug", "Debug").with_tip("Runs it in the debugger"),
            Tool::new("again", "Run Again"),
        ],
    }
}

struct Shown {
    ui: Ui,
    id: WidgetId,
    input: InputState,
}

impl Shown {
    fn new(many: u64, chosen: usize, below: LineBelow) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(LineList::new(""));
        ui.set_style(
            id,
            Style {
                fill: Fill::Both,
                ..Style::default()
            },
        );
        ui.set_focus(Some(id));
        let mut shown = Self {
            ui,
            id,
            input: InputState::default(),
        };
        shown.frame();
        let lines = Rc::new(Tests((0..many).collect()));
        shown.list().show(lines, Some(chosen), Some(below));
        shown.frame();
        shown
    }

    fn list(&mut self) -> &mut LineList {
        self.ui.get_mut(self.id).expect("the list")
    }

    fn frame(&mut self) -> Vec<Action> {
        self.ui.update(&self.input, BOUNDS, 0.016);
        self.input.end_frame();
        self.ui.draw(&mut Canvas::new(), 1.0);
        self.ui.drain_actions().map(|(_, action)| action).collect()
    }

    fn click(&mut self, at: Vec2) -> Vec<Action> {
        let mut said = Vec::new();
        for down in [true, false] {
            self.input
                .push(InputEvent::mouse(MouseButton::Left, down, at));
            said.extend(self.frame());
        }
        said
    }

    fn key(&mut self, key: Key) -> Vec<Action> {
        self.input.push(InputEvent::key(key, true));
        self.input.push(InputEvent::key(key, false));
        self.frame()
    }

    fn top(&mut self, line: usize) -> f32 {
        self.list().place(BOUNDS, line).y
    }
}

#[test]
fn what_stands_below_a_line_is_said_with_the_line() {
    let mut shown = Shown::new(8, 2, reason());
    let list = shown.list().access_node(BOUNDS).expect("a node");
    let has_more = |line: &&AccessNode| !line.children.is_empty();
    let lines: Vec<_> = list.children.iter().filter(has_more).collect();
    let [line] = &lines[..] else {
        panic!("{lines:?}");
    };
    assert!(line.is_selected);
    assert!(line.nameless().is_empty(), "{:?}", line.nameless());
    let count = |role| line.walk().filter(|node| node.role == role).count();
    let below = reason();
    let links = below.texts.iter().filter(|text| text.is_link).count();
    assert_eq!(count(Role::Link), links);
    assert_eq!(count(Role::Button), below.tools.len());
}

#[test]
fn the_lines_after_it_make_room() {
    let mut shown = Shown::new(8, 2, reason());
    let high = shown.top(1) - shown.top(0);
    let button = shown.list().button_place(BOUNDS, "again").expect("again");
    let text = shown.list().text_place(BOUNDS, 0).expect("the reason");
    assert_eq!(shown.top(2), high * 2.0);
    assert!(text.y >= shown.top(2) + high, "{text:?}");
    assert!(shown.top(3) >= button.bottom(), "{button:?}");

    // Each line is still found where it is, and none where the texts are.
    for line in 0..8 {
        let on_it = shown.list().place(BOUNDS, line).center();
        assert_eq!(shown.list().at(BOUNDS, on_it), Some(line));
    }
    assert_eq!(shown.list().at(BOUNDS, text.center()), None);

    // With nothing to say there is no room for it.
    shown.list().set_below(None);
    assert_eq!(shown.top(3), high * 3.0);
}

#[test]
fn it_belongs_to_the_chosen_line_and_goes_along_with_it() {
    let mut shown = Shown::new(8, 2, reason());
    let high = shown.top(1) - shown.top(0);
    let lines = vec![ListLine::default(); 9];
    shown.list().change_lines(lines, |at| Some(at + 1));
    assert_eq!(shown.top(3), high * 3.0);
    assert!(shown.top(4) > high * 5.0);
    let gone = vec![ListLine::default(); 9];
    shown.list().change_lines(gone, |_| None);
    assert_eq!(shown.top(4), high * 4.0);
    assert!(shown.list().below().is_none());
}

#[test]
fn what_is_pressed_in_it_is_said() {
    let mut shown = Shown::new(8, 2, reason());
    let place = |shown: &mut Shown, which| shown.list().text_place(BOUNDS, which);
    let link = place(&mut shown, 1).expect("the place");
    let on_link = Vec2::new(link.x + 10.0, link.center().y);
    let said = shown.click(on_link);
    assert_eq!(said.iter().find_map(LineList::link), Some(1), "{said:?}");
    assert!(said.iter().all(|action| LineList::tool(action).is_none()));

    let words = place(&mut shown, 0).expect("the reason").center();
    assert_eq!(shown.click(words), [], "words lead nowhere");

    let again = shown.list().button_place(BOUNDS, "again").expect("again");
    let said = shown.click(again.center());
    assert_eq!(said.iter().find_map(LineList::button), Some("again"));
    assert_eq!(shown.list().chosen(), Some(2), "the line stays chosen");
}

#[test]
fn the_keyboard_goes_through_it() {
    let mut shown = Shown::new(8, 2, reason());
    assert_eq!(shown.key(Key::Right), []);
    assert!(shown.list().is_below());
    let said = shown.key(Key::Enter);
    assert_eq!(said.iter().find_map(LineList::link), Some(1));
    shown.key(Key::Down);
    let said = shown.key(Key::Enter);
    assert_eq!(said.iter().find_map(LineList::button), Some("debug"));
    shown.key(Key::Right);
    let said = shown.key(Key::Space);
    assert_eq!(said.iter().find_map(LineList::button), Some("again"));
    // Back out of it, and Enter is about the line again.
    shown.key(Key::Escape);
    assert!(!shown.list().is_below());
    assert_eq!(shown.key(Key::Enter), [Action::Selected(2)]);
    // Down passes by it, and leads out of its last button to the next line.
    shown.key(Key::Down);
    assert_eq!(shown.list().chosen(), Some(3));
    shown.key(Key::Up);
    for _ in 0..3 {
        shown.key(Key::Right);
    }
    shown.key(Key::Down);
    assert_eq!(shown.list().chosen(), Some(3));
}

#[test]
fn a_long_text_shows_its_beginning_and_says_how_much_there_is() {
    let long: Vec<String> = (0..200).map(|at| format!("line {at}")).collect();
    let mut below = reason();
    below.texts[0].says = long.join("\n");
    let mut shown = Shown::new(8, 2, below);
    let row = {
        let link = shown.list().text_place(BOUNDS, 1).expect("the place");
        link.height
    };
    let text = shown.list().text_place(BOUNDS, 0).expect("the text");
    assert!(
        (text.height / row).round() == 61.0,
        "60 rows and one for the rest: {}",
        text.height / row
    );
}

#[test]
fn what_is_read_stays_where_it_is() {
    let mut shown = Shown::new(60, 40, reason());
    shown.list().reveal();
    shown.frame();
    let before = shown.top(40);
    assert!(before > 0.0 && before < BOUNDS.height, "{before}");

    // Five more tests come in above it.
    let more = Rc::new(Tests((100..105).chain(0..60).collect()));
    shown.list().show(more, Some(45), Some(reason()));
    shown.frame();
    assert_eq!(shown.top(45), before);

    // Another line is chosen, and what stood above it is gone. The line that was pressed stays below the pointer.
    shown.list().scroll_lines(3.0);
    shown.frame();
    let below = shown.top(47);
    assert!(below < BOUNDS.height, "{below}");
    let same = Rc::new(Tests((0..60).collect()));
    shown
        .list()
        .show(Rc::clone(&same) as Rc<_>, Some(40), Some(reason()));
    let below = below.min(shown.top(42));
    shown.list().show(same, Some(42), None);
    shown.frame();
    assert_eq!(shown.top(42), below);
}

#[test]
fn a_new_line_at_the_top_is_seen_at_once() {
    let mut shown = Shown::new(60, 3, reason());
    let more = Rc::new(Tests((100..105).chain(0..60).collect()));
    shown.list().show(more, Some(8), Some(reason()));
    shown.frame();
    assert_eq!(shown.top(0), 0.0);
}
