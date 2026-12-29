use horizon_input::{InputEvent, InputState, Key, MouseButton, Phase};
use horizon_layout::{Fill, Style};

use super::*;
use crate::{Action, EventCtx, Ui, WidgetId};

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

/// In a page: as high as its rows, without a room of its own around the text.
fn printed(says: &str) -> LogView {
    let mut view = LogView::new("").in_a_page();
    view.show_output(&OutputText::from(says));
    view
}

fn numbered(many: usize) -> String {
    (1..=many).map(|number| format!("line {number}\n")).collect()
}

/// How many rows high it is.
fn high(view: &LogView, width: f32) -> usize {
    (view.measure(&Font::ui(), Vec2::new(width, 0.0)).y / view.high).round() as usize
}

struct InPage {
    view: LogView,
    time: f64,
}

impl InPage {
    fn new(view: LogView) -> Self {
        let mut page = Self { view, time: 0.0 };
        page.does(InputEvent::moved(Vec2::new(-5.0, -5.0)));
        page
    }

    fn does(&mut self, event: InputEvent) -> Vec<Action> {
        let size = self.view.measure(&Font::ui(), Vec2::new(900.0, 0.0));
        let bounds = Rect::new(0.0, 0.0, size.x, size.y);
        let mut ctx = EventCtx::new(bounds, bounds, true, true, false, true, Font::ui());
        self.view.tick(&mut ctx, 0.02);
        self.time += 1.0;
        // As the runtime hands it on: where the pointer goes comes to a control as a motion.
        let (event, mouse) = match event {
            InputEvent::Pointer(pointer) if pointer.phase == Phase::Move => {
                (InputEvent::MouseMotion(pointer.position), pointer.position)
            }
            InputEvent::Pointer(pointer) => (event, pointer.position),
            _ => (event, Vec2::ZERO),
        };
        let event = Event { time: self.time, event, modifiers: horizon_input::Modifiers::default(), mouse };
        self.view.event(&mut ctx, &event);
        ctx.take_actions()
    }

    fn at(&self, row: usize, characters: usize) -> Vec2 {
        let wide = self.view.font.measure("0", text::SIDE).x;
        Vec2::new(wide * characters as f32 + 1.0, self.view.high * (row as f32 + 0.5))
    }

    fn click(&mut self, row: usize, characters: usize) -> Vec<Action> {
        let at = self.at(row, characters);
        self.does(InputEvent::moved(at));
        self.does(InputEvent::mouse(MouseButton::Left, true, at));
        self.does(InputEvent::mouse(MouseButton::Left, false, at))
    }
}

#[test]
fn in_a_page_it_is_as_high_as_its_rows_and_folds() {
    assert_eq!(high(&LogView::new("").in_a_page(), 900.0), 0);
    assert_eq!(high(&printed(&numbered(FOLDS_ABOVE)), 900.0), FOLDS_ABOVE);
    let mut page = InPage::new(printed(&numbered(300)));
    assert_eq!(high(&page.view, 900.0), LEFT_AROUND * 2 + 1);
    assert!(!page.view.accepts_scroll());
    let node = page.view.access_node(Rect::default()).expect("a log");
    assert!(node.find(Role::Button, "220 more lines").is_some());
    assert_eq!(page.click(LEFT_AROUND, 3), [Action::Changed]);
    assert!(page.view.is_open());
    assert_eq!(high(&page.view, 900.0), 301);
    assert_eq!(page.click(LEFT_AROUND, 3), [Action::Changed]);
    assert!(!page.view.is_open());
    page.view.set_running(true);
    assert_eq!(high(&page.view, 900.0), WHILE_RUNNING + 1);
    // What is selected across the fold is copied whole.
    page.view.set_running(false);
    let [from, to] = [page.at(1, 5), page.at(LEFT_AROUND * 2, 6)];
    page.does(InputEvent::mouse(MouseButton::Left, true, from));
    page.does(InputEvent::moved(to));
    page.does(InputEvent::mouse(MouseButton::Left, false, to));
    let said = page.view.marked();
    assert!(said.starts_with("2\nline 3\n") && said.ends_with("\nline 299\nline 3"), "{said}");
    assert_eq!(high(&printed(&numbered(300)).without_folds(), 900.0), 300);
}

#[test]
fn a_narrow_page_measures_the_rows_it_will_have() {
    let view = printed(&format!("{}\nshort", "word ".repeat(40)));
    let wide = view.font.measure("0", text::SIDE).x * 50.5;
    let rows = high(&view, wide);
    assert!(rows > 4, "{rows}");
    let mut page = InPage::new(view);
    assert_eq!(high(&page.view, wide), rows);
    page.view.show_output(&OutputText::from("short"));
    assert_eq!(high(&page.view, wide), 1, "what was measured doesn't stay when the text changes");
}

#[test]
fn a_program_writes_over_its_last_line_and_nothing_else_changes() {
    let mut text = OutputText::from("one\ntwo\n 0%");
    let mut view = LogView::new("").in_a_page();
    view.show_output(&text);
    view.anchor = Place { line: 0, byte: 0 };
    view.caret = Place { line: 1, byte: 3 };
    text.feed("\r50%");
    view.show_output(&text);
    assert_eq!(view.text(), "one\ntwo\n50%");
    assert_eq!(view.marked(), "one\ntwo", "what is above it stays selected");
    let changes = view.changes;
    view.show_output(&text);
    assert_eq!(view.changes, changes, "nothing new is no work");
    text.feed("\x1b[2J\x1b[H\x1b[31mred\x1b[0m plain");
    view.show_output(&text);
    assert_eq!((view.text().as_str(), view.has_mark()), ("red plain", false));
    let line = view.lines().next().expect("a line");
    assert_eq!(line.styles.iter().map(|span| span.range.clone()).collect::<Vec<_>>(), [0..3]);
}

#[test]
fn links_of_the_program_and_of_the_page_lead_somewhere() {
    let find = |line: &str| -> Vec<TerminalLink> {
        let from = line.find("line 3");
        let link = |from| TerminalLink { target: "cell:5".to_owned(), from, to: from + 6, file: None, line: 3, column: 0 };
        from.map(link).into_iter().collect()
    };
    let says = "Cell \x1b[32mIn[5], line 3\x1b[0m\na \x1b]8;;https://a.test/\x07h\x1b[31mere\x1b]8;;\x07 no";
    let mut page = InPage::new(printed(says).with_links(find));
    let target = |page: &InPage| page.view.link().map(|link| link.target.clone());
    assert_eq!(page.click(0, 12), [Action::Selected(0)]);
    assert_eq!(target(&page).as_deref(), Some("cell:5"));
    assert_eq!(page.click(0, 8), []);
    for letter in 2..6 {
        assert_eq!(page.click(1, letter), [Action::Selected(1)], "{letter}");
        assert_eq!(target(&page).as_deref(), Some("https://a.test/"));
    }
    assert_eq!(page.click(1, 7), []);
}

#[test]
fn a_page_of_output_draws_only_what_is_in_sight() {
    let mut view = printed(&"\x1b[1;31mred\x1b[0m and \x1b[44mblue\x1b[0m\n".repeat(150));
    let size = view.measure(&Font::ui(), Vec2::new(900.0, 0.0));
    let bounds = Rect::new(0.0, 0.0, size.x, size.y);
    let mut ctx = EventCtx::new(bounds, bounds, true, true, false, true, Font::ui());
    view.tick(&mut ctx, 0.02);
    let theme = Theme::dark();
    let mut quads = |viewport: Rect| {
        let mut canvas = Canvas::new();
        view.paint(&mut Paint {
            canvas: &mut canvas,
            font: &Font::ui(),
            theme: &theme,
            bounds,
            viewport,
            scale: 1.0,
            focused: false,
            hovered: false,
            pressed: false,
            enabled: true,
        });
        canvas.len()
    };
    let (all, some) = (quads(bounds), quads(Rect::new(0.0, 0.0, 900.0, bounds.height * 0.1)));
    assert!(some > 0 && some * 5 < all, "{some} of {all}");
}
