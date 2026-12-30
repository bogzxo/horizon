use horizon_core::Origin;
use horizon_input::{InputState, Modifiers};
use horizon_layout::Style;

use super::*;
use crate::look::files::kind_of;
use crate::{Ui, WidgetId};

const SCREEN: Rect = Rect::new(0.0, 0.0, 1000.0, 800.0);
const DT: f32 = 1.0 / 60.0;

/// A palette in a window, over everything as a program shows it.
struct Shown {
    ui: Ui,
    input: InputState,
    id: WidgetId,
    time: f64,
}

impl Shown {
    fn new(palette: CommandPalette) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(palette);
        let style = Style {
            anchor: Origin::Top,
            pivot: Some(Origin::Top),
            position: Vec2::new(0.0, CommandPalette::TOP),
            ..Style::default()
        };
        ui.set_style(id, style);
        ui.set_modal(id, true);
        ui.set_keyboard_focus(Some(id));
        let mut shown = Self {
            ui,
            input: InputState::default(),
            id,
            time: 0.0,
        };
        shown.rest();
        shown
    }

    fn rest(&mut self) {
        for _ in 0..30 {
            self.input.end_frame();
            self.time += f64::from(DT);
            self.ui.update(&self.input, SCREEN, DT);
        }
    }

    fn give(&mut self, event: InputEvent) {
        self.input.end_frame();
        self.time += f64::from(DT);
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, SCREEN, DT);
    }

    fn key(&mut self, key: Key) {
        self.give(InputEvent::key(key, true));
        self.give(InputEvent::key(key, false));
    }

    fn with_control(&mut self, key: Key) {
        let control = Modifiers {
            control: !crate::display::PRIMARY_IS_COMMAND,
            super_key: crate::display::PRIMARY_IS_COMMAND,
            ..Modifiers::default()
        };
        self.give(InputEvent::Modifiers(control));
        self.key(key);
        self.give(InputEvent::Modifiers(Modifiers::default()));
    }

    fn types(&mut self, text: &str) {
        for letter in text.chars() {
            self.give(InputEvent::Text(letter.to_string()));
        }
    }

    fn click(&mut self, at: Vec2) {
        self.give(InputEvent::moved(at));
        self.give(InputEvent::mouse(MouseButton::Left, true, at));
        self.give(InputEvent::mouse(MouseButton::Left, false, at));
    }

    fn palette(&self) -> &CommandPalette {
        self.ui.get(self.id).expect("the palette")
    }

    fn change(&mut self, change: impl FnOnce(&mut CommandPalette)) {
        change(self.ui.get_mut(self.id).expect("the palette"));
        self.rest();
    }

    fn chosen(&self) -> &str {
        self.palette().chosen().map_or("nothing", |row| &row.id)
    }

    fn places(&self) -> draw::Places {
        self.palette().places(self.ui.bounds(self.id).expect("a place"))
    }

    fn middle_of(&self, at: usize) -> Vec2 {
        let (palette, list) = (self.palette(), self.places().list);
        let middle = (palette.tops[at] + palette.tops[at + 1]) * 0.5 - palette.scroll;
        Vec2::new(list.center().x, list.y + middle)
    }

    fn actions(&mut self) -> Vec<Action> {
        self.ui.drain_actions().map(|(_, action)| action).collect()
    }
}

fn submitted(id: &str) -> Action {
    Action::Submitted(id.to_owned())
}

fn dismissed() -> Action {
    Action::Custom("dismiss".to_owned())
}

/// Two groups: commands with one that can't be taken, and files, then a row that is only there for whoever goes to it.
fn rows() -> Vec<PaletteRow> {
    vec![
        PaletteRow::head("Commands"),
        PaletteRow::new("stop", "Stop Debugging").saying("no agent running").off(true),
        PaletteRow::new("run", "Run").with_keys("Ctrl+F5"),
        PaletteRow::new("tests", "Run Tests in This File")
            .saying("Test")
            .with_keys("Ctrl+E T"),
        PaletteRow::head("Files"),
        PaletteRow::new("main", "main.rs").with_sign(LineSign::File(kind_of(Path::new("main.rs")).0)),
        PaletteRow::new("text", "Search in the Project").spare(),
    ]
}

fn hosted() -> Shown {
    let mut palette = CommandPalette::of_a_host("A command or a file");
    palette.set_rows(rows());
    Shown::new(palette)
}

fn many(count: usize) -> Vec<PaletteRow> {
    (0..count)
        .map(|at| PaletteRow::new(at.to_string(), format!("Row {at}")))
        .collect()
}

#[test]
fn calculations_colors_and_units_are_answered() {
    let says = |typed: &str| answer(typed).map(|answer| (answer.says, answer.also));
    let is = |says: &str, also: &str| Some((says.to_owned(), also.to_owned()));
    assert_eq!(says("12 * 3"), is("36", "0x24, 0b100100"));
    assert_eq!(says("(1440 - 280) / 2"), is("580", "0x244, 0b1001000100"));
    assert_eq!(says("2^10 + 48"), is("1072", "0x430, 0b10000110000"));
    assert_eq!(says("-3 * 2.5"), is("-7.5", ""));
    assert_eq!(says("10 / 3"), is("3.333333", "about 3.33"));
    assert_eq!(says("0xFF & 12"), is("12", "0xC, 0b1100"));
    assert_eq!(says("= pi"), is("3.141593", "about 3.14"));
    assert_eq!(says("4096 bytes in kb"), is("4 KB", "4096 B = 4 KB"));
    assert_eq!(says("90 deg in turn"), is("0.25 turn", "90 deg = 0.25 turn"));
    assert_eq!(says("#1E90FF"), is("rgb(30, 144, 255)", "#1E90FF, HSL(210°, 100%, 56%)"));
    assert_eq!(
        says("rgb(30, 144, 255)"),
        is("#1E90FF", "rgb(30, 144, 255), HSL(210°, 100%, 56%)")
    );
    assert_eq!(
        answer("=#fff").and_then(|answer| answer.color),
        Some(horizon_core::Color::WHITE)
    );
    // The beginning of a name, or no calculation at all.
    for typed in [
        "", "pi", "e", "42", "1 / 0", "run", "main.rs", "3d view", "#main", "round", "= hello",
    ] {
        assert_eq!(says(typed), None, "{typed}");
    }
    assert_eq!(answer(&"1+".repeat(500)), None, "too long");
}

#[test]
fn it_looks_through_rows_of_its_own() {
    let rows = [
        "File: Save   (Ctrl+S)",
        "File: Save As   (Ctrl+Shift+S)",
        "Edit: Find   (Ctrl+F)",
    ];
    let mut palette = CommandPalette::new(rows.map(Choice::from_legacy_written).to_vec());
    let names = |palette: &CommandPalette| -> Vec<_> { palette.rows().iter().map(|row| row.name.clone()).collect() };
    assert_eq!(names(&palette), ["Save", "Save As", "Find"]);
    palette.set_recent_items([rows[2].to_owned()]);
    assert_eq!(names(&palette), ["Recently used", "Find", "Other", "Save", "Save As"]);
    assert_eq!(palette.chosen().map(|row| &*row.name), Some("Find"));

    palette.set_query("file sa");
    assert_eq!(names(&palette), ["Save", "Save As"]);
    let row = palette.chosen().expect("a row");
    assert_eq!(
        (&*row.says, &row.marks[..], &row.says_marks[..]),
        ("File", &[(0, 2)][..], &[(0, 4)][..])
    );
    palette.set_item_enabled(rows[0], false);
    assert_eq!(palette.chosen().map(|row| &*row.name), Some("Save As"));
    palette.set_query("nothing like it");
    assert!(palette.rows().is_empty() && palette.chosen().is_none());

    let mut shown = Shown::new(palette);
    shown.key(Key::Enter);
    assert_eq!(shown.actions(), [], "there is nothing to take");
    assert_eq!(shown.palette().query(), "nothing like it");
    shown.change(|palette| palette.set_query("find"));
    shown.key(Key::Enter);
    assert_eq!(shown.actions(), [submitted(rows[2])]);
    assert!(!shown.palette().is_open());
    assert_eq!(shown.palette().recent_items(), [rows[2].to_owned()]);
}

#[test]
fn enter_takes_the_first_row_that_can_be_taken() {
    let mut shown = hosted();
    assert_eq!(shown.chosen(), "run", "neither the head nor what can't be done now");
    shown.key(Key::Enter);
    assert_eq!(shown.actions(), [submitted("run")]);
    assert!(shown.palette().is_open(), "its program closes it");
    assert!(!shown.palette().goes_beside() && !shown.palette().was_pressed());
    shown.with_control(Key::Enter);
    assert!(shown.palette().goes_beside());
    shown.change(|palette| palette.set_rows(rows().split_off(6)));
    assert_eq!(shown.chosen(), "text", "nothing else fits");
}

#[test]
fn the_keys_go_from_row_to_row_and_from_group_to_group() {
    let mut shown = hosted();
    shown.key(Key::Down);
    assert_eq!(shown.actions(), [Action::Selected(3)]);
    assert_eq!(shown.chosen(), "tests");
    shown.key(Key::Down);
    shown.key(Key::Down);
    shown.key(Key::Down);
    assert_eq!(shown.chosen(), "run", "after the last one comes the first");
    shown.key(Key::Up);
    assert_eq!(shown.chosen(), "text");
    shown.key(Key::PageDown);
    assert_eq!(shown.chosen(), "text", "a page stops at the end");
    shown.key(Key::Home);
    assert_eq!(shown.chosen(), "run");
    shown.with_control(Key::Down);
    assert_eq!(shown.chosen(), "main");
    shown.with_control(Key::Up);
    assert_eq!(shown.chosen(), "run");
    // The line has the keys for itself as soon as there is something in it.
    shown.types("ma");
    shown.key(Key::Home);
    shown.types("=");
    assert_eq!(shown.palette().query(), "=ma");
}

#[test]
fn the_rows_of_before_stay_until_others_come() {
    let mut shown = hosted();
    shown.key(Key::Down);
    let _ = shown.actions();
    shown.types("r");
    assert_eq!(shown.actions(), [Action::Changed]);
    assert_eq!(shown.palette().rows(), rows());
    assert_eq!(shown.chosen(), "run", "a new letter begins at the top again");
    shown.key(Key::Down);
    shown.change(|palette| {
        let mut rows = rows();
        rows.insert(1, PaletteRow::new("first", "Run All"));
        palette.set_rows(rows);
    });
    assert_eq!(shown.chosen(), "tests", "somebody went there");
    shown.change(|palette| palette.set_rows(vec![PaletteRow::new("first", "Run All")]));
    assert_eq!(shown.chosen(), "first");
}

#[test]
fn a_press_takes_a_row_and_one_elsewhere_puts_it_away() {
    let mut shown = hosted();
    for at in [0, 1] {
        shown.click(shown.middle_of(at));
        assert_eq!(shown.actions(), [], "a head and a row that can't be taken now");
    }
    shown.click(shown.middle_of(3));
    assert_eq!(shown.actions(), [submitted("tests")]);
    assert!(shown.palette().was_pressed());
    // It is only as tall as its rows, and what lies below it isn't a part of it.
    let card = shown.places().card;
    assert!(card.height < 330.0, "{card:?}");
    shown.click(Vec2::new(card.center().x, card.bottom() - 4.0));
    assert_eq!(shown.actions(), []);
    shown.click(Vec2::new(card.center().x, card.bottom() + 20.0));
    assert_eq!(shown.actions(), [dismissed()]);
    assert!(!shown.palette().is_open());
}

#[test]
fn escape_puts_it_away_and_it_takes_nothing_more() {
    let mut shown = hosted();
    shown.key(Key::Escape);
    assert_eq!(shown.actions(), [dismissed()]);
    shown.key(Key::Enter);
    shown.types("r");
    assert_eq!(shown.actions(), []);
    let id = shown.id;
    shown.ui.dismiss(id);
    shown.rest();
    assert!(!shown.ui.is_alive(id), "it has faded");
}

#[test]
fn a_long_list_scrolls_with_the_keys_the_wheel_and_the_thumb() {
    let mut palette = CommandPalette::of_a_host("").with_most_rows(10);
    let mut rows = many(100);
    rows.insert(0, PaletteRow::head("All"));
    palette.set_rows(rows);
    let mut shown = Shown::new(palette);
    let list = shown.places().list;
    assert_eq!(list.height, 10.0 * shown.palette().line.part);
    shown.key(Key::Up);
    assert_eq!(shown.chosen(), "99");
    assert!(list.contains(shown.middle_of(100)));
    assert!(!list.contains(shown.middle_of(50)));
    shown.key(Key::Down);
    assert_eq!(
        (shown.chosen(), shown.palette().scroll),
        ("0", 0.0),
        "the head of the first row is in sight too"
    );
    shown.key(Key::PageDown);
    assert_eq!(shown.chosen(), "9");
    assert!(list.contains(shown.middle_of(10)));

    shown.change(|palette| palette.to_end(false));
    let thumb = shown.palette().thumb(list).expect("a thumb");
    shown.give(InputEvent::moved(thumb.center()));
    shown.give(InputEvent::mouse(MouseButton::Left, true, thumb.center()));
    let end = Vec2::new(thumb.center().x, SCREEN.bottom());
    shown.give(InputEvent::moved(end));
    shown.give(InputEvent::mouse(MouseButton::Left, false, end));
    assert_eq!(shown.palette().scroll, shown.palette().most());
    assert_eq!(
        (shown.chosen(), shown.palette().is_open()),
        ("0", true),
        "nothing was taken and it stays"
    );
}

#[test]
fn a_list_of_many_kinds_keeps_its_height() {
    let mut palette = CommandPalette::of_a_host("").that_keeps_its_height();
    palette.set_rows(many(3));
    let mut shown = Shown::new(palette);
    let tall = shown.places().card;
    shown.change(|palette| palette.set_rows(many(50)));
    assert_eq!(shown.places().card, tall);
    shown.change(|palette| palette.set_rows(Vec::new()));
    assert_eq!(shown.places().card, tall);
}

#[test]
fn a_question_for_a_text_gives_the_text() {
    let mut palette = CommandPalette::of_a_host("Name").that_takes_text();
    palette.set_rows(vec![PaletteRow::head("Rename this branch")]);
    palette.set_query("gate-");
    let mut shown = Shown::new(palette);
    shown.types("12*3");
    assert!(shown.palette().answer().is_none(), "it is a name");
    shown.key(Key::Enter);
    assert_eq!(shown.actions().last(), Some(&submitted("gate-12*3")));
}

#[test]
fn an_answer_is_copied_when_nothing_else_fits() {
    let mut shown = hosted();
    shown.types("12*3");
    assert_eq!(shown.palette().rows()[0].name, "= 36");
    assert_eq!(shown.chosen(), "run", "the rows of before");
    shown.change(|palette| palette.set_rows(rows().split_off(6)));
    assert_eq!(shown.chosen(), CommandPalette::ANSWER);
    let _ = shown.actions();
    shown.key(Key::Enter);
    assert_eq!(shown.actions(), [submitted(CommandPalette::ANSWER)]);
    assert_eq!(shown.ui.take_clipboard().as_deref(), Some("36"));
    // With a sign before it there is no doubt.
    shown.change(|palette| {
        palette.set_query("=2+2");
        palette.set_rows(rows());
    });
    assert_eq!(shown.chosen(), CommandPalette::ANSWER);
    shown.change(|palette| palette.set_answers(false));
    shown.types("0");
    assert!(shown.palette().answer().is_none());
    assert_eq!(shown.palette().rows(), rows());
}

#[test]
fn a_row_that_is_cut_says_its_whole_words() {
    let long = "a very long name of a file that nobody can read in one line, however wide it is ".repeat(2);
    let mut palette = CommandPalette::of_a_host("");
    palette.set_rows(vec![
        PaletteRow::new("short", "main.rs").saying("src"),
        PaletteRow::new("long", &*long).saying("src"),
    ]);
    let shown = Shown::new(palette);
    let bounds = shown.ui.bounds(shown.id).expect("a place");
    assert_eq!(shown.palette().tooltip_at(bounds, shown.middle_of(0)), None);
    assert_eq!(
        shown.palette().tooltip_at(bounds, shown.middle_of(1)),
        Some(format!("{long}\nsrc"))
    );
}

fn side(step: usize) -> PaletteSide {
    let pair = |id: &str, name: &str| (id.to_owned(), name.to_owned());
    PaletteSide {
        title: "Run".to_owned(),
        says: "Builds the program and starts it.".to_owned(),
        steps_title: "Speed".to_owned(),
        steps: vec![pair("Slow", ""), pair("Usual", "Auto"), pair("Fast", "")],
        step,
        buttons_title: "Use as Default".to_owned(),
        buttons: vec![pair("all", "Everywhere"), pair("here", "Here")],
        ..PaletteSide::default()
    }
}

fn stepped() -> Action {
    Action::Custom(CommandPalette::STEPPED.to_owned())
}

fn beside() -> Shown {
    let mut shown = hosted();
    shown.change(|palette| palette.set_side(Some(side(1))));
    shown
}

#[test]
fn left_and_right_go_through_the_steps_beside_the_rows() {
    let mut shown = beside();
    let step = |shown: &Shown| shown.palette().side().expect("a side").step;
    shown.types("r");
    let _ = shown.actions();
    shown.key(Key::Right);
    shown.key(Key::Right);
    assert_eq!((step(&shown), shown.actions()), (2, vec![stepped()]), "it stops at the last one");
    shown.key(Key::Left);
    assert_eq!(step(&shown), 1);
    shown.key(Key::Enter);
    assert_eq!(shown.actions(), [stepped(), submitted("run")], "the row is taken with its step");
    shown.change(|palette| palette.set_side(None));
    shown.key(Key::Left);
    shown.types("b");
    assert_eq!(shown.palette().query(), "br", "without steps the keys belong to the line");
}

#[test]
fn tab_goes_to_the_buttons_beside_the_rows_and_back_to_the_line() {
    let mut shown = beside();
    shown.key(Key::Tab);
    shown.key(Key::Tab);
    shown.key(Key::Enter);
    assert_eq!(shown.actions(), [Action::Custom("here".to_owned())]);
    shown.key(Key::Tab);
    shown.key(Key::Enter);
    assert_eq!(shown.actions(), [submitted("run")]);
    shown.key(Key::Tab);
    shown.key(Key::Down);
    shown.key(Key::Enter);
    assert_eq!(shown.actions(), [Action::Selected(3), submitted("tests")], "another row has the keyboard again");
}

#[test]
fn what_stands_beside_the_rows_is_pressed_there_and_has_names() {
    let mut palette = CommandPalette::of_a_host("").that_keeps_its_height();
    palette.set_rows(rows());
    palette.set_side(Some(side(1)));
    let mut shown = Shown::new(palette);
    let area = shown.places().side;
    let places = side(1).places(area, shown.palette().line.part);
    assert!(shown.places().list.right() <= area.x);
    shown.click(places.steps[0].center());
    assert_eq!(shown.actions(), [stepped()]);
    shown.click(places.buttons[0].center());
    assert_eq!(shown.actions(), [Action::Custom("all".to_owned())]);
    shown.click(Vec2::new(area.center().x, places.buttons[0].y - 40.0));
    assert_eq!((shown.actions(), shown.palette().is_open()), (vec![], true), "nothing is there");

    let node = shown.palette().side_node(area).expect("a node");
    let named: Vec<_> = node.children.iter().map(|child| (child.role, &*child.name)).collect();
    assert_eq!(named, [(Role::ListBox, "Speed"), (Role::Button, "Everywhere"), (Role::Button, "Here")]);
    let steps: Vec<_> = node.children[0].children.iter().map(|step| (&*step.name, step.is_selected)).collect();
    assert_eq!(steps, [("Slow", true), ("Usual", false), ("Fast", false)]);
}

#[test]
fn the_head_of_a_group_stays_until_the_next_one_comes() {
    let mut palette = CommandPalette::of_a_host("").with_most_rows(5).that_keeps_heads();
    let group = |name: &str| [vec![PaletteRow::head(name)], many(20)].concat();
    palette.set_rows([group("One"), group("Two")].concat());
    let mut shown = Shown::new(palette);
    assert_eq!(shown.palette().kept_head(), None, "it stands in its own place");
    let (line, part) = (shown.palette().line.line, shown.palette().line.part);
    shown.change(|palette| palette.scroll = part * 3.0);
    assert_eq!(shown.palette().kept_head(), Some((0, 0.0, line)));
    let list = shown.places().list;
    shown.click(Vec2::new(list.center().x, list.y + line * 0.5));
    assert_eq!(shown.actions(), [], "the row below it isn't in sight there");
    let next = shown.palette().tops[21];
    shown.change(|palette| palette.scroll = next - line * 0.25);
    let (at, above, seen) = shown.palette().kept_head().expect("a head");
    assert_eq!(at, 0);
    assert!((above - line * 0.75).abs() < 0.01 && (seen - line * 0.25).abs() < 0.01, "{above} {seen}");
    // A row that is gone to stands below the head, not behind it.
    shown.change(|palette| palette.choose(30));
    shown.change(|palette| palette.choose(24));
    let (_, _, seen) = shown.palette().kept_head().expect("a head");
    let top = shown.palette().tops[24] - shown.palette().scroll;
    assert!(top >= seen - 0.01, "{top} {seen}");
}

#[test]
fn a_note_and_a_tag_take_room_from_the_name() {
    let name = "a name that is nearly as long as the row is wide, and that a word behind it cuts short";
    let mut palette = CommandPalette::of_a_host("");
    palette.set_rows(vec![
        PaletteRow::new("plain", name),
        PaletteRow::new("more", name).with_note("Extra High").with_tag("Recommended"),
    ]);
    let shown = Shown::new(palette);
    let wide = Font::ui().measure(name, text::NAME).x + 120.0;
    let palette = shown.palette();
    assert!(!palette.is_cut(&palette.rows()[0], wide));
    assert!(palette.is_cut(&palette.rows()[1], wide));
}

#[test]
fn facts_stand_between_the_title_and_the_words_and_are_read_aloud() {
    let fact = |name: &str, says: &str| (name.to_owned(), says.to_owned());
    let with = PaletteSide { under: "Server".to_owned(), facts: vec![fact("User", "shop"), fact("Port", "5432")], ..side(1) };
    let mut palette = CommandPalette::of_a_host("");
    palette.set_side(Some(with.clone()));
    let shown = Shown::new(palette);
    let area = shown.places().side;
    let part = shown.palette().line.part;
    assert!(with.places(area, part).steps[0].y > side(1).places(area, part).steps[0].y + 20.0);
    let node = shown.palette().side_node(area).expect("a node");
    assert_eq!(node.description, "Server. User: shop. Port: 5432. Builds the program and starts it.");
}

/// A side that asks for a password, with a check below it.
fn with_secret(id: &str) -> PaletteSide {
    let secret = PaletteSecret { id: id.to_owned(), title: "Password".to_owned(), hint: "Empty if saved".to_owned(), keeps: "Save".to_owned() };
    PaletteSide { secret: Some(secret), steps: Vec::new(), ..side(0) }
}

fn asking() -> Shown {
    let mut palette = CommandPalette::of_a_host("").that_keeps_its_height();
    palette.set_rows(rows());
    palette.set_side(Some(with_secret("one")));
    Shown::new(palette)
}

#[test]
fn a_secret_beside_the_rows_is_typed_there_and_enter_presses_the_first_button() {
    let mut shown = asking();
    shown.key(Key::Tab);
    shown.types("pass word");
    shown.key(Key::Down);
    assert_eq!((shown.palette().query(), shown.palette().secret()), ("", Some(("one", "pass word"))));
    assert_eq!(shown.chosen(), "run", "the rows stay where they are");
    assert!(shown.actions().is_empty());
    shown.key(Key::Enter);
    assert_eq!(shown.actions(), [Action::Custom("all".to_owned())]);
    shown.key(Key::Tab);
    assert!(!shown.palette().keeps_secret(), "nothing is saved unless somebody wants it");
    shown.key(Key::Space);
    shown.types(" ");
    assert!(shown.palette().keeps_secret());
    assert_eq!(shown.palette().query(), "");
    shown.key(Key::Tab);
    shown.key(Key::Enter);
    assert_eq!(shown.actions(), [Action::Custom("all".to_owned())]);
    let mut shown = asking();
    let places = shown.palette().side().expect("a side").places(shown.places().side, shown.palette().line.part);
    shown.click(places.secret.center());
    shown.types("a");
    shown.click(places.keeps.center());
    assert_eq!((shown.palette().secret(), shown.palette().keeps_secret()), (Some(("one", "a")), true));
    shown.click(shown.places().field.center());
    shown.types("r");
    assert_eq!((shown.palette().query(), shown.palette().secret()), ("r", Some(("one", "a"))));
}

#[test]
fn a_secret_is_gone_with_what_it_belongs_to_and_no_one_reads_it_aloud() {
    let mut shown = asking();
    shown.change(CommandPalette::go_to_secret);
    shown.types("hunter");
    let node = shown.palette().access_node(shown.ui.bounds(shown.id).expect("a place")).expect("a node");
    let words = format!("{node:?}");
    assert!(words.contains("PasswordInput") && words.contains("CheckBox") && !words.contains("hunter"), "{words}");
    assert!(!format!("{:?}", shown.palette().secret).contains("hunter"), "a log can't hold it");
    shown.change(|palette| palette.set_side(Some(PaletteSide { says: "Connecting...".to_owned(), ..with_secret("one") })));
    shown.types("2");
    assert_eq!(shown.palette().secret(), Some(("one", "hunter2")), "it stays while the same is asked for");
    shown.change(|palette| palette.set_side(Some(with_secret("two"))));
    assert_eq!(shown.palette().secret(), Some(("two", "")));
    shown.types("r");
    assert_eq!(shown.palette().query(), "r", "the line above the rows has the keyboard again");
    shown.change(|palette| palette.set_side(Some(side(1))));
    assert_eq!(shown.palette().secret(), None);
    let mut shown = asking();
    shown.key(Key::Tab);
    shown.types("hunter");
    shown.key(Key::Escape);
    assert_eq!(shown.palette().secret(), Some(("one", "")), "a closed one keeps nothing");
}
