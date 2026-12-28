use horizon_input::{InputEvent, InputState, Key, MouseButton};
use horizon_layout::{Fill, Style};

use super::*;
use crate::{Action, Ui, WidgetId};

struct Shown {
    ui: Ui,
    id: WidgetId,
    input: InputState,
    time: f64,
}

const BOUNDS: Rect = Rect::new(0.0, 0.0, 400.0, 100.0);

impl Shown {
    fn new(view: LogView) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(view);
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
            time: 0.0,
        };
        shown.push(1.0, InputEvent::moved(Vec2::new(-5.0, -5.0)));
        shown
    }

    fn push(&mut self, seconds: f64, event: InputEvent) -> Vec<Action> {
        self.time += seconds;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, BOUNDS, 0.02);
        self.input.end_frame();
        self.ui.draw(&mut Canvas::new(), 1.0);
        self.ui.drain_actions().map(|(_, action)| action).collect()
    }

    fn key(&mut self, key: Key) -> Vec<Action> {
        self.push(0.1, InputEvent::key(key, true))
    }

    fn mouse(&mut self, seconds: f64, down: bool, at: Vec2) -> Vec<Action> {
        self.push(seconds, InputEvent::mouse(MouseButton::Left, down, at))
    }

    fn view(&mut self) -> &mut LogView {
        self.ui.get_mut::<LogView>(self.id).expect("the log")
    }

    /// Where a character of a line is.
    fn at(&mut self, line: usize, characters: usize) -> Vec2 {
        let view = self.view();
        let inside = view.inside(BOUNDS);
        let wide = view.font.measure("0", text::SIDE).x;
        Vec2::new(
            inside.x + wide * characters as f32 + 0.5,
            inside.y + view.high * (line as f32 + 0.5),
        )
    }
}

fn lines(many: usize) -> impl Iterator<Item = LogLine> {
    (0..many).map(|at| LogLine::new(format!("line number {at}")))
}

#[test]
fn it_stays_at_its_end_until_somebody_goes_up() {
    let mut view = LogView::new("Nothing yet");
    view.set_lines(lines(50));
    let mut shown = Shown::new(view);
    let most = shown.view().max_scroll(BOUNDS.height);
    assert_eq!(shown.view().scroll_y, most);
    shown.key(Key::PageUp);
    let there = shown.view().scroll_y;
    assert!(there < most && !shown.view().is_following());
    shown.view().push(LogLine::new("one more"));
    shown.key(Key::ShiftLeft);
    assert_eq!(
        shown.view().scroll_y,
        there,
        "it stays where somebody reads"
    );
    shown.key(Key::End);
    shown.view().push(LogLine::new("and another"));
    shown.key(Key::ShiftLeft);
    let view = shown.view();
    assert_eq!(view.scroll_y, view.max_scroll(BOUNDS.height));
}

#[test]
fn text_is_marked_over_lines_and_copied() {
    let mut view = LogView::new("");
    view.set_lines(lines(3));
    let mut shown = Shown::new(view);
    let [from, to] = [shown.at(0, 5), shown.at(1, 4)];
    shown.mouse(1.0, true, from);
    shown.push(0.1, InputEvent::moved(to));
    shown.mouse(0.1, false, to);
    assert_eq!(shown.view().marked(), "number 0\nline");
    // A double click takes a word.
    for down in [true, false, true, false] {
        shown.mouse(if down { 0.05 } else { 0.02 }, down, shown_at(&from));
    }
    assert_eq!(shown.view().marked(), "number");
    shown.key(Key::Escape);
    assert_eq!(shown.view().marked(), "");
}

fn shown_at(at: &Vec2) -> Vec2 {
    *at + Vec2::new(8.0, 0.0)
}

#[test]
fn a_long_line_is_broken_and_the_file_in_it_can_be_pressed() {
    let mut view = LogView::new("");
    // The tests of a package run in its folder.
    let file = "src/log_view.rs:12:5";
    let more = "word ".repeat(40);
    view.push(LogLine::new(format!("{file} {}", more.trim_end())));
    view.push(LogLine::new("src/no_such_file.rs:12:5"));
    view.push(LogLine::new("see https://example.org/a"));
    let mut shown = Shown::new(view);
    let press = |shown: &mut Shown, at| {
        shown.push(1.0, InputEvent::moved(at));
        shown.mouse(0.1, true, at);
        shown.mouse(0.1, false, at)
    };
    assert!(shown.view().rows() > 3, "{}", shown.view().rows());
    let whole = shown.view().text();
    assert_eq!(whole.lines().count(), 3, "it is one line to copy");
    shown.key(Key::Home);
    let (on, beside) = (shown.at(0, 3), shown.at(0, 25));
    assert!(press(&mut shown, on).is_empty(), "nobody asked for links");

    let here = env!("CARGO_MANIFEST_DIR").to_owned();
    shown
        .view()
        .set_folders(vec!["C:/no/such/folder".into(), here]);
    assert_eq!(press(&mut shown, on), [Action::Selected(0)]);
    let link = shown.view().link().expect("the file").clone();
    assert!(link.file.is_some_and(|file| file.ends_with("log_view.rs")));
    assert_eq!([link.line, link.column], [12, 5]);
    assert!(press(&mut shown, beside).is_empty());

    // The two lines below it are at the end.
    let rows = shown.view().rows() as usize;
    shown.view().follow();
    shown.push(0.1, InputEvent::moved(Vec2::new(-5.0, -5.0)));
    let [gone, address] = [rows - 2, rows - 1].map(|row| shown.at(row, 6));
    assert!(press(&mut shown, gone).is_empty(), "that file isn't there");
    assert_eq!(press(&mut shown, address), [Action::Selected(2)]);
    assert!(shown.view().link().is_some_and(TerminalLink::is_url));
}

#[test]
fn the_oldest_lines_go_and_the_numbers_stay_right() {
    let mut view = LogView::new("").with_most(10);
    view.set_lines(lines(25));
    assert_eq!(view.len(), 10);
    assert_eq!(
        view.lines().next().map(|line| line.says.as_str()),
        Some("line number 15")
    );
    assert_eq!(view.rows(), 10);
    view.mark_all();
    assert!(view.marked().starts_with("line number 15\n") && view.marked().ends_with("number 24"));
    view.push(LogLine::new("the next"));
    assert!(!view.has_mark(), "a part of what was marked is gone");
}

#[test]
fn a_line_that_goes_on_grows_where_it_is() {
    let mut view = LogView::new("");
    view.grow("nothing to add to");
    assert!(view.is_empty());
    view.set_lines(lines(2));
    view.mark_all();
    let marked = view.marked();
    view.grow(" and more");
    assert_eq!((view.len(), view.rows()), (2, 2));
    assert_eq!(view.text(), "line number 0\nline number 1 and more");
    assert_eq!(view.marked(), marked, "what was marked stays as it was");
}

#[test]
fn the_prompt_answers_and_remembers() {
    let mut view = LogView::new("").with_prompt("An expression");
    view.set_lines(lines(2));
    view.set_history(vec!["one".into(), "two".into()]);
    let mut shown = Shown::new(view);
    shown.push(0.1, InputEvent::Text("vy".into()));
    assert_eq!(shown.view().typed(), "vy");
    shown.key(Key::Up);
    assert_eq!(shown.view().typed(), "two");
    shown.key(Key::Up);
    shown.key(Key::Up);
    assert_eq!(shown.view().typed(), "one");
    shown.key(Key::Down);
    shown.key(Key::Down);
    assert_eq!(
        shown.view().typed(),
        "vy",
        "what was typed before comes back"
    );
    let said = shown.key(Key::Enter);
    assert_eq!(said.last(), Some(&Action::Submitted("vy".into())));
    assert_eq!(shown.view().typed(), "");
    assert!(shown.key(Key::Enter).is_empty(), "nothing isn't an answer");
}
