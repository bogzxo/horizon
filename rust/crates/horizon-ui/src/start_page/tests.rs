use horizon_graphics::Canvas;
use horizon_input::InputState;

use super::*;
use crate::{Ui, WidgetId};

const ROOM: Rect = Rect::new(0.0, 0.0, 1600.0, 1000.0);

fn line(icon: Icon, name: &str, does: &str) -> StartLine<String> {
    StartLine::new(icon, name, does.to_owned())
}

fn card(name: &str) -> StartCard<String> {
    StartCard {
        name: name.to_owned(),
        says: "2 h ago".to_owned(),
        says_large: "Main.scene.hor is open, 2 h ago".to_owned(),
        button: "Continue".to_owned(),
        art: StartArt::Sign(Icon::FOLDER, Family::Other),
        tip: format!("C:/games/{name}"),
        does: name.to_owned(),
        forget: Some(("Remove from Recent".to_owned(), format!("forget {name}"))),
    }
}

fn page() -> StartPage<String> {
    let steps = StartSteps {
        title: "Getting Started".to_owned(),
        done: 1,
        of: 5,
        next: "Run a program".to_owned(),
        tip: "Three lines".to_owned(),
        does: "run".to_owned(),
        hide: Some(("Hide Getting Started".to_owned(), "hide".to_owned())),
    };
    StartPage {
        brand: StartBrand { icon: None, name: "Har".to_owned(), name_end: "bor".to_owned(), version: "5.0".to_owned() },
        things: vec![line(Icon::FILE, "New File", "new").with_keys("Ctrl+N".to_owned()), line(Icon::ADD, "New Project...", "project")],
        steps: Some(steps),
        more: vec![line(Icon::GEAR, "Settings", "settings")],
        cards: ["yard", "racer", "notes", "tiles"].map(card).into(),
        all: Some(line(Icon::FOLDER, "14 projects in all", "all")),
        hint: "You can also drop a file here".to_owned(),
    }
}

/// The page in a window of its own.
struct Shown {
    ui: Ui,
    input: InputState,
    root: WidgetId,
    room: Rect,
}

impl Shown {
    fn with(page: StartPage<String>, room: Rect) -> Self {
        let mut ui = Ui::new();
        let root = ui.add(StartView::<String>::default());
        ui.get_mut::<StartView<String>>(root).unwrap().show(page);
        let mut shown = Self { ui, input: InputState::default(), root, room };
        shown.frame();
        shown.ui.set_focus(Some(root));
        shown.frame();
        shown
    }

    fn frame(&mut self) {
        self.ui.update(&self.input, self.room, 0.02);
        self.input.end_frame();
    }

    fn key(&mut self, key: Key) {
        for down in [true, false] {
            self.input.push(InputEvent::key(key, down));
            self.frame();
        }
    }

    fn click(&mut self, at: Vec2) {
        self.input.push(InputEvent::moved(at));
        self.frame();
        for down in [true, false] {
            self.input.push(InputEvent::mouse(MouseButton::Left, down, at));
            self.frame();
        }
    }

    fn view(&self) -> &StartView<String> {
        self.ui.get(self.root).unwrap()
    }

    fn place(&self, spot: Spot) -> Rect {
        self.view().place_of(self.room, spot).expect("it is on show")
    }

    /// What was asked for.
    fn asked(&mut self) -> Vec<String> {
        self.ui.get_mut::<StartView<String>>(self.root).unwrap().take()
    }
}

#[test]
fn enter_goes_on_with_the_last_project() {
    let mut shown = Shown::with(page(), ROOM);
    shown.key(Key::Enter);
    assert_eq!(shown.asked(), ["yard"]);
    // Without one it begins at the top.
    let mut shown = Shown::with(StartPage { cards: Vec::new(), all: None, ..page() }, ROOM);
    shown.key(Key::Enter);
    assert_eq!(shown.asked(), ["new"]);
}

#[test]
fn the_arrow_keys_go_to_what_is_beside() {
    let mut shown = Shown::with(page(), ROOM);
    let mut walk = |keys: &[Key]| {
        keys.iter().for_each(|key| shown.key(*key));
        shown.view().at
    };
    assert_eq!(walk(&[Key::Down]), Spot::Card(1), "the nearest below the large one");
    assert_eq!(walk(&[Key::Right, Key::Right]), Spot::Card(3));
    assert_eq!(walk(&[Key::Right]), Spot::Card(3), "nothing is beyond it");
    assert_eq!(walk(&[Key::Up]), Spot::Card(0));
    assert!(matches!(walk(&[Key::Left]), Spot::Thing(_) | Spot::Step | Spot::More(_)));
    assert_eq!(walk(&[Key::Home]), Spot::Thing(0));
    assert_eq!(walk(&[Key::Down, Key::Down, Key::Down]), Spot::More(0));
}

#[test]
fn tab_goes_through_everything_once() {
    let mut shown = Shown::with(page(), ROOM);
    shown.key(Key::Home);
    let count = shown.view().spots().count();
    let mut seen = vec![shown.view().at];
    for _ in 1..count {
        shown.key(Key::Tab);
        seen.push(shown.view().at);
    }
    assert_eq!(seen, shown.view().spots().collect::<Vec<_>>());
}

#[test]
fn a_press_does_what_stands_there() {
    let mut shown = Shown::with(page(), ROOM);
    for (spot, name) in [
        (Spot::Thing(1), "project"),
        (Spot::Step, "run"),
        (Spot::More(0), "settings"),
        (Spot::Card(2), "notes"),
        (Spot::All, "all"),
    ] {
        shown.click(shown.place(spot).center());
        assert_eq!(shown.asked(), [name]);
    }
    // One that is let go elsewhere does nothing.
    let [from, to] = [Spot::Card(1), Spot::Card(2)].map(|spot| shown.place(spot).center());
    shown.input.push(InputEvent::mouse(MouseButton::Left, true, from));
    shown.frame();
    shown.input.push(InputEvent::moved(to));
    shown.input.push(InputEvent::mouse(MouseButton::Left, false, to));
    shown.frame();
    assert!(shown.asked().is_empty());
}

#[test]
fn a_card_can_be_taken_away_and_the_steps_can_be_hidden() {
    let mut shown = Shown::with(page(), ROOM);
    shown.key(Key::Down);
    shown.key(Key::Delete);
    assert_eq!(shown.asked(), ["forget racer"]);

    let menu = |shown: &Shown, spot| {
        let entries = shown.view().context_menu_at(ROOM, shown.place(spot).center());
        entries.into_iter().map(|entry| entry.label).collect::<Vec<_>>()
    };
    assert_eq!(menu(&shown, Spot::Card(0)), ["Remove from Recent"]);
    assert_eq!(menu(&shown, Spot::Step), ["Hide Getting Started"]);
    assert!(menu(&shown, Spot::Thing(0)).is_empty());

    // A thing to begin with isn't in any list.
    let first = StartCard { forget: None, ..card("lesson") };
    let mut shown = Shown::with(StartPage { cards: vec![first], ..page() }, ROOM);
    assert!(menu(&shown, Spot::Card(0)).is_empty());
    shown.key(Key::Delete);
    assert!(shown.asked().is_empty());
}

#[test]
fn a_low_window_scrolls_to_the_part_with_the_keyboard() {
    let room = Rect::new(0.0, 0.0, 760.0, 420.0);
    let mut shown = Shown::with(page(), room);
    for _ in 0..shown.view().spots().count() {
        shown.key(Key::Tab);
        let at = shown.place(shown.view().at);
        assert!(at.y >= -0.5 && (at.bottom() <= room.bottom() + 0.5 || at.height > room.height), "{at:?}");
    }
}

#[test]
fn it_rests_while_nobody_does_anything() {
    let mut shown = Shown::with(page(), ROOM);
    shown.click(Vec2::new(3.0, 3.0));
    let mut canvas = Canvas::new();
    shown.ui.draw(&mut canvas, 1.0);
    for _ in 0..20 {
        shown.frame();
    }
    shown.ui.draw(&mut canvas, 1.0);
    shown.frame();
    assert!(!shown.ui.needs_redraw());
}

#[test]
fn the_entry_of_a_menu_does_what_it_says() {
    let mut shown = Shown::with(page(), ROOM);
    let mut picks = |spot| {
        let at = shown.place(spot).center();
        shown.input.push(InputEvent::moved(at));
        shown.frame();
        for down in [true, false] {
            shown.input.push(InputEvent::mouse(MouseButton::Right, down, at));
            shown.frame();
        }
        shown.key(Key::Down);
        shown.key(Key::Enter);
        shown.asked()
    };
    assert_eq!(picks(Spot::Step), ["hide"]);
    assert_eq!(picks(Spot::Card(2)), ["forget notes"]);
}

/// What a screen reader reads: the page with its parts, their keys and what their tips say.
#[test]
fn every_part_can_be_read() {
    let shown = Shown::with(page(), ROOM);
    let node = shown.view().access_node(ROOM).expect("the page");
    assert_eq!(node.name, "Harbor");
    let names: Vec<_> = node.children.iter().map(|part| part.name.as_str()).collect();
    assert_eq!(names, ["New File", "New Project...", "Run a program", "Settings", "yard", "racer", "notes", "tiles", "14 projects in all"]);
    assert_eq!(node.children.iter().filter(|part| part.is_focused).map(|part| part.name.as_str()).collect::<Vec<_>>(), ["yard"]);
}
