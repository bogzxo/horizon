use super::*;
use crate::commands::parse_key_stroke;
use horizon_graphics::Canvas;

const SCREEN: Rect = Rect::new(0.0, 0.0, 1220.0, 600.0);

fn row(id: &str, group: &str, keys: &[&str]) -> Shortcut {
    Shortcut {
        id: id.to_lowercase().replace(' ', "_"),
        name: id.to_owned(),
        group: group.to_owned(),
        keys: keys.iter().map(|&on| on.to_owned()).collect(),
        ..Shortcut::default()
    }
}

fn rows() -> Vec<Shortcut> {
    let own = Shortcut {
        from: KeysFrom::Own,
        place: "in the palette".to_owned(),
        ..row("Open Beside", "Palette", &["Ctrl+Enter"])
    };
    let named = Shortcut {
        also: vec!["Search Everywhere".to_owned()],
        clashes: true,
        ..row("Go to All", "Go", &["Ctrl+T"])
    };
    let fixed = Shortcut {
        from: KeysFrom::Added("Vim".to_owned()),
        fixed: Some("Defined by the extension Vim".to_owned()),
        ..row("Normal Mode", "Vim", &["Ctrl+["])
    };
    let keys = |on: &'static str| [on];
    vec![
        row("Insert Line Below", "Edit", &keys("Ctrl+Enter")),
        row("Shortcuts", "File", &keys("Ctrl+K Ctrl+S")),
        row("Save", "File", &["Ctrl+S", "F2"]),
        row("New File", "File", &[]),
        own,
        named,
        fixed,
    ]
}

struct Shown {
    page: ShortcutsPage,
    time: f64,
}

impl Shown {
    fn new() -> Self {
        let mut shown = Self {
            page: ShortcutsPage::new(rows()),
            time: 0.0,
        };
        shown.wait(0.016);
        shown
    }

    fn ctx() -> EventCtx {
        EventCtx::new(SCREEN, SCREEN, true, true, false, true, Font::ui())
    }

    fn wait(&mut self, seconds: f32) {
        self.page.tick(&mut Self::ctx(), seconds);
        self.time += f64::from(seconds);
    }

    fn give(&mut self, event: InputEvent, modifiers: Modifiers) {
        self.time += 0.01;
        let mouse = self.page.pointer.unwrap_or_default();
        let event = Event {
            time: self.time,
            event,
            modifiers,
            mouse,
        };
        self.page.event(&mut Self::ctx(), &event);
    }

    /// Presses keys as they are written, such as `Ctrl+S`.
    fn keys(&mut self, written: &str) {
        let stroke = parse_key_stroke(written).expect("a key");
        let held = Modifiers {
            control: stroke.control && !crate::display::PRIMARY_IS_COMMAND,
            shift: stroke.shift,
            alt: stroke.alt,
            super_key: stroke.control && crate::display::PRIMARY_IS_COMMAND,
            ..Modifiers::default()
        };
        self.give(InputEvent::key(stroke.key, true), held);
    }

    fn types(&mut self, text: &str) {
        self.give(InputEvent::Text(text.into()), Modifiers::default());
    }

    fn click(&mut self, at: Vec2) {
        for down in [true, false] {
            self.give(InputEvent::mouse(MouseButton::Left, down, at), Modifiers::default());
        }
    }

    fn names(&self) -> Vec<&str> {
        self.page.shown().map(|row| row.name.as_str()).collect()
    }

    fn chosen(&self) -> &str {
        self.page.chosen().map_or("", |row| &row.name)
    }

    fn events(&mut self) -> Vec<ShortcutsEvent> {
        self.page.take_events()
    }
}

fn give(id: &str, keys: &str) -> ShortcutsEvent {
    ShortcutsEvent::Give {
        id: id.to_owned(),
        keys: keys.to_owned(),
    }
}

#[test]
fn a_command_is_found_by_its_name_its_keys_and_what_others_call_it() {
    let mut shown = Shown::new();
    shown.types("line");
    assert_eq!(shown.names(), ["Insert Line Below"]);
    shown.keys("Escape");
    assert_eq!(shown.names().len(), 7);
    shown.types("search");
    assert_eq!(shown.names(), ["Go to All"]);
    assert_eq!(
        shown.page.says_behind(&shown.page.rows[5]),
        "Go, also called Search Everywhere"
    );
    for (words, found) in [
        ("@modified", "Open Beside"),
        ("@conflicts", "Go to All"),
        ("@source:extension", "Normal Mode"),
        ("@when:palette", "Open Beside"),
        ("@source:default file new", "New File"),
    ] {
        shown.page.search_for(words);
        assert_eq!(shown.names(), [found], "{words}");
    }
    shown.page.search_for("nothing of the kind");
    assert!(shown.names().is_empty() && shown.page.chosen().is_none());
}

#[test]
fn keys_that_are_pressed_show_all_that_is_on_them() {
    let mut shown = Shown::new();
    shown.types("save");
    shown.keys("Ctrl+Enter");
    assert_eq!(shown.names(), ["Insert Line Below", "Open Beside"]);
    let (says, tone, _) = shown.page.plate_says().expect("two commands have the same keys");
    assert!(says.starts_with(&format!("2 commands use {}", crate::display::shortcut_shown("Ctrl+Enter", crate::display::PRIMARY_IS_COMMAND))) && tone == Tone::Info, "{says}");
    // The first keys of two show what goes on with others, and those two go together.
    shown.keys("Ctrl+K");
    assert_eq!(shown.names(), ["Shortcuts"]);
    shown.keys("Ctrl+S");
    assert_eq!(shown.names(), ["Shortcuts"]);
    shown.keys("Ctrl+S");
    assert_eq!(shown.names(), ["Save"]);
    shown.keys("F2");
    assert_eq!(shown.names(), ["Save"]);
    shown.keys("Ctrl+F9");
    assert!(shown.names().is_empty());
    // A letter begins a name.
    shown.types("n");
    shown.types("e");
    shown.types("w");
    assert_eq!(shown.names(), ["New File"]);
    shown.keys("Escape");
    assert!(shown.events().is_empty());
    shown.keys("Escape");
    assert_eq!(shown.events(), [ShortcutsEvent::Close]);
}

/// Some countries write an @ with Control and Alt, which are the keys of a shortcut too.
#[test]
fn a_letter_that_is_written_with_control_and_alt_is_typed() {
    let mut shown = Shown::new();
    shown.keys("Ctrl+Alt+Q");
    shown.types("@");
    shown.types("modified");
    assert_eq!((shown.page.search(), shown.names()), ("@modified", vec!["Open Beside"]));
}

#[test]
fn enter_gives_a_command_other_keys() {
    let mut shown = Shown::new();
    for _ in 0..4 {
        shown.keys("Down");
    }
    assert_eq!(shown.chosen(), "New File");
    shown.keys("Enter");
    assert!(shown.page.takes_keys() && shown.page.wants_tab() && !shown.page.accepts_text());
    shown.keys("Escape");
    assert!(!shown.page.takes_keys() && shown.events().is_empty());
    // One key is enough when no second one comes, and letters and Tab are keys like others.
    shown.keys("Enter");
    shown.keys("Ctrl+N");
    shown.types("n");
    shown.wait(1.0);
    assert!(shown.events().is_empty());
    shown.wait(0.3);
    assert_eq!(shown.events(), [give("new_file", "Ctrl+N")]);
    shown.keys("Enter");
    shown.keys("Ctrl+K");
    shown.keys("N");
    assert_eq!(shown.events(), [give("new_file", "Ctrl+K N")]);
    assert!(!shown.page.takes_keys());
}

#[test]
fn keys_can_be_taken_away_and_put_back() {
    let mut shown = Shown::new();
    shown.keys("Down");
    shown.keys("Delete");
    shown.keys("Backspace");
    let id = || "insert_line_below".to_owned();
    assert_eq!(
        shown.events(),
        [ShortcutsEvent::Clear { id: id() }, ShortcutsEvent::PutBack { id: id() }]
    );
    // They belong to the words as long as there are some.
    shown.types("sa");
    shown.keys("Backspace");
    assert_eq!(shown.events(), []);
    assert_eq!(shown.page.search(), "s");
}

#[test]
fn others_that_have_the_keys_lose_them_or_keep_them() {
    let mut shown = Shown::new();
    let settle = |others_keep| ShortcutsEvent::Settle {
        id: "save".to_owned(),
        keys: "Ctrl+T".to_owned(),
        others_keep,
    };
    for (rights, wanted) in [(0, Some(settle(false))), (1, Some(settle(true))), (5, None)] {
        shown.page.ask("save", "Ctrl+T", vec!["Go to All".to_owned()]);
        let (says, _, buttons) = shown.page.plate_says().unwrap();
        assert!(
            says.contains("Go to All") && buttons[0] == "Reassign from Go to All",
            "{says} {buttons:?}"
        );
        for _ in 0..rights {
            shown.keys("Right");
        }
        shown.keys("Enter");
        assert_eq!(shown.events(), Vec::from_iter(wanted));
        assert!(!shown.page.is_asking());
    }
}

#[test]
fn keys_of_something_that_was_added_stay_as_they_are() {
    let mut shown = Shown::new();
    shown.page.search_for("vim");
    for key in ["Enter", "Down"] {
        shown.keys(key);
        assert!(!shown.page.takes_keys());
    }
    shown.page.for_chosen(|id| ShortcutsEvent::Clear { id });
    assert_eq!(shown.page.hint(), ("Defined by the extension Vim", Tone::Warning));
    assert!(shown.events().is_empty());
}

#[test]
fn a_press_chooses_a_row_and_two_change_its_keys() {
    let mut shown = Shown::new();
    let place = |shown: &Shown, at| shown.page.row_place(&shown.page.places(SCREEN), at).center();
    let at = place(&shown, 2);
    shown.click(at);
    assert_eq!((shown.chosen(), shown.page.takes_keys()), ("Save", false));
    shown.click(at);
    assert!(shown.page.takes_keys());
    shown.keys("Escape");
    let places = shown.page.places(SCREEN);
    let pencil = places.pencil(shown.page.row_place(&places, 0)).center();
    shown.click(pencil);
    assert!(shown.page.takes_keys() && shown.chosen() == "Insert Line Below");
    // The words in the head leave only those they count, and all of them at the second press.
    for wanted in [1, 7] {
        shown.click(places.changed.unwrap().center());
        assert_eq!(shown.names().len(), wanted);
    }
    // A column sorts from the start, from the end, and not at all.
    for first in ["Go to All", "Shortcuts", "Insert Line Below"] {
        shown.click(places.columns[0].center());
        assert_eq!(shown.names()[0], first);
    }
    shown.click(places.put_back.unwrap().center());
    assert_eq!(shown.events(), [ShortcutsEvent::PutBackAll]);
}

#[test]
fn other_rows_leave_what_is_chosen_and_looked_for() {
    let mut shown = Shown::new();
    shown.types("file");
    shown.keys("Down");
    assert_eq!(shown.chosen(), "Save");
    let mut rows = rows();
    rows.remove(0);
    rows[1].keys = vec!["Ctrl+Alt+S".to_owned()];
    shown.page.set_rows(rows);
    assert_eq!(
        (shown.chosen(), shown.names()),
        ("Save", vec!["Shortcuts", "Save", "New File"])
    );
}

#[test]
fn a_long_list_scrolls_with_the_keys_and_stands_still_afterwards() {
    let many = (0..300).map(|at| row(&format!("Command {at}"), "Many", &[]));
    let mut shown = Shown::new();
    shown.page.set_rows(many.collect());
    shown.keys("Down");
    shown.keys("End");
    let places = shown.page.places(SCREEN);
    let last = shown.page.row_place(&places, 299);
    assert!(
        (last.bottom() - places.list.bottom()).abs() < 0.5,
        "{last:?} {:?}",
        places.list
    );
    let mut canvas = Canvas::new();
    let theme = Theme::dark();
    shown.page.paint(&mut Paint {
        canvas: &mut canvas,
        font: &Font::ui(),
        theme: &theme,
        bounds: SCREEN,
        viewport: SCREEN,
        scale: 1.0,
        focused: true,
        hovered: false,
        pressed: false,
        enabled: true,
    });
    let mut ctx = Shown::ctx();
    shown.page.tick(&mut ctx, 0.016);
    assert!(!ctx.smooth_requested(), "nothing moves any more");
}
