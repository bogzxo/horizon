//! Menus with the keyboard and with a pointer that is in a hurry: letters, rows that are off, menus inside of menus, a bar with
//! too little room and a window with too little height.

use glam::Vec2;
use horizon_core::{Origin, Rect};
use horizon_input::{InputEvent, InputState, Key, Modifiers, MouseButton, Phase, Pointer};
use horizon_layout::Style;
use horizon_ui::commands::{MenuItemModel, MenuModel};
use horizon_ui::controls::TextBox;
use horizon_ui::menus::MenuBar;
use horizon_ui::{Action, ContextMenuEntry, Ui, Widget, WidgetId};

const TITLES: [&str; 10] = ["File", "Edit", "View", "Go", "Run", "Test", "Terminal", "Git", "Agents", "Help"];

fn menu(title: &str, rows: &[&str]) -> MenuModel {
    let mut menu = MenuModel::new(title);
    for (at, row) in rows.iter().enumerate() {
        match *row {
            "-" => menu.add_separator(),
            row => menu.add_item(MenuItemModel::action(at as u64 + 1, row)),
        }
    }
    menu
}

fn git() -> MenuModel {
    let mut git = menu("Git", &["Show Changes", "Commit...", "-", "Pull", "Push", "Sync", "Fetch", "-", "Switch Branch...", "New Branch..."]);
    let mut branches = menu("", &["Rename...", "Delete...", "-", "Merge a Branch...", "Rebase onto a Branch..."]);
    for item in &mut branches.items {
        item.id = item.id.map(|id| id + 100);
    }
    git.add_item(MenuItemModel::submenu("Branches", branches));
    git
}

/// A window with a bar at its top and a text box that has the keyboard.
struct Rig {
    ui: Ui,
    bar: WidgetId,
    text: WidgetId,
    view: Rect,
    alt: bool,
}

impl Rig {
    fn new(menus: Vec<MenuModel>, width: f32, height: f32) -> Self {
        let view = Rect::new(0.0, 0.0, width, height);
        let mut ui = Ui::new();
        let mut bar = MenuBar::new();
        bar.set_menus(menus);
        let bar = ui.add(bar);
        let size = Vec2::new(width, 28.0);
        ui.set_style(bar, Style { anchor: Origin::TopLeft, size, ..Style::default() });
        let text = ui.add(TextBox::new("text"));
        let size = Vec2::new(200.0, 30.0);
        ui.set_style(text, Style { anchor: Origin::BottomRight, size, ..Style::default() });
        let mut rig = Self { ui, bar, text, view, alt: false };
        rig.frame(InputState::default());
        rig.ui.set_focus(Some(text));
        rig
    }

    fn frame(&mut self, input: InputState) {
        self.ui.update(&input, self.view, 0.016);
    }

    fn key(&mut self, key: Key, down: bool) {
        if key == Key::AltLeft {
            self.alt = down;
        }
        let mut input = InputState::default();
        input.modifiers = Modifiers { alt: self.alt, ..Modifiers::default() };
        input.push(InputEvent::key(key, down));
        self.frame(input);
    }

    fn press(&mut self, key: Key) {
        self.key(key, true);
        self.key(key, false);
    }

    fn point(&mut self, phase: Phase, at: Vec2) {
        let mut input = InputState::default();
        input.push(InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)));
        self.frame(input);
    }

    fn click(&mut self, at: Vec2) {
        self.point(Phase::Down, at);
        self.point(Phase::Up, at);
    }

    fn popup(&self) -> Option<Rect> {
        self.ui.overlay_rect(self.bar)
    }

    /// Whether nothing is open any more, once what closed has faded.
    fn is_shut(&mut self) -> bool {
        for _ in 0..20 {
            self.frame(InputState::default());
        }
        self.popup().is_none()
    }

    fn picked(&mut self) -> Vec<u64> {
        let ids = |(_, action)| if let Action::Command(id) = action { Some(id) } else { None };
        self.ui.drain_actions().filter_map(ids).collect()
    }
}

fn letters(menu: &MenuModel) -> String {
    menu.letters().iter().flatten().map(|letter| letter.letter).collect()
}

#[test]
fn each_row_and_each_title_has_a_letter_of_its_own() {
    assert_eq!(letters(&git()), "scpuyfwnb");
    let mut bar = horizon_ui::commands::MenuBarModel::default();
    bar.menus = TITLES.iter().map(|title| MenuModel::new(*title)).collect();
    let titles: String = bar.title_letters().iter().filter_map(|(_, letter)| Some(letter.as_ref()?.letter)).collect();
    assert_eq!(titles, "fevgrtmiah");
    // A mark in the label decides, and the letter stands where it is shown.
    let marked = menu("", &["Save && &Close", "Close"]);
    let [close, other] = marked.letters()[..] else { panic!("two rows") };
    assert_eq!(close.map(|letter| (letter.letter, letter.at)), Some(('c', 7)));
    assert_eq!(other.map(|letter| (letter.letter, letter.at)), Some(('l', 1)));
}

/// A menu can have more rows than their first letters go around for, such as the one of Git in the middle of a merge. A row that
/// begins with a letter gives it up before another one has none at all.
#[test]
fn a_long_menu_has_a_letter_for_each_row() {
    const ROWS: [&str; 21] = [
        "Next Conflict", "Previous Conflict", "Accept Current Change", "Accept Incoming Change", "Accept Both Changes", "Open Merge Editor",
        "Continue Merge", "Abort Merge", "Show Changes", "Commit...", "Pull", "Push", "Sync", "Fetch", "Switch Branch...", "New Branch...",
        "Branches", "Current File", "Last Commit", "Stashes", "Tags",
    ];
    let given = letters(&menu("", &ROWS));
    let mut each: Vec<_> = given.chars().collect();
    each.sort_unstable();
    each.dedup();
    assert_eq!((given.len(), each.len()), (ROWS.len(), ROWS.len()), "{given}");
}

#[test]
fn alt_with_letters_goes_into_a_menu_inside_and_gives_the_keyboard_back() {
    let mut rig = Rig::new(vec![menu("File", &["New", "Exit"]), git()], 900.0, 600.0);
    rig.key(Key::AltLeft, true);
    rig.press(Key::G);
    rig.key(Key::AltLeft, false);
    assert!(rig.popup().is_some(), "Alt+G opens Git");
    assert_eq!(rig.ui.focused(), Some(rig.bar));
    rig.press(Key::B);
    assert!(rig.picked().is_empty(), "Branches only opens");
    rig.press(Key::M);
    assert_eq!(rig.picked(), [104]);
    assert_eq!(rig.ui.focused(), Some(rig.text));

    // Alt alone goes to the bar and back again.
    rig.press(Key::AltLeft);
    assert_eq!(rig.ui.focused(), Some(rig.bar));
    rig.press(Key::AltLeft);
    assert_eq!(rig.ui.focused(), Some(rig.text));
    rig.press(Key::AltLeft);
    rig.press(Key::Right);
    rig.press(Key::Down);
    rig.press(Key::Enter);
    assert_eq!(rig.picked(), [1]);

    // With something else in between it was for that.
    rig.key(Key::AltLeft, true);
    rig.press(Key::Down);
    rig.key(Key::AltLeft, false);
    rig.key(Key::AltLeft, true);
    rig.click(Vec2::new(500.0, 300.0));
    rig.key(Key::AltLeft, false);
    assert_ne!(rig.ui.focused(), Some(rig.bar));

    // Where Alt and a letter are for a terminal, it stays shut.
    rig.ui.get_mut::<MenuBar>(rig.bar).expect("the bar").set_takes_letters(false);
    rig.key(Key::AltLeft, true);
    rig.press(Key::F);
    rig.key(Key::AltLeft, false);
    assert!(rig.is_shut());
}

/// The first Escape once only let go of the pointer, which the menu held although no button was down.
#[test]
fn one_escape_closes_a_menu_that_a_letter_opened() {
    let mut rig = Rig::new(vec![menu("File", &["New", "Exit"]), git()], 900.0, 600.0);
    rig.key(Key::AltLeft, true);
    rig.press(Key::G);
    rig.key(Key::AltLeft, false);
    assert!(rig.popup().is_some());
    rig.press(Key::Escape);
    assert!(rig.is_shut());
    assert!(rig.picked().is_empty());
}

#[test]
fn a_press_beside_closes_a_menu_that_a_letter_opened() {
    let mut rig = Rig::new(vec![menu("File", &["New", "Exit"]), git()], 900.0, 600.0);
    rig.key(Key::AltLeft, true);
    rig.press(Key::F);
    rig.key(Key::AltLeft, false);
    assert!(rig.popup().is_some());
    rig.click(Vec2::new(500.0, 300.0));
    assert!(rig.is_shut());
    assert_eq!(rig.ui.focused(), Some(rig.text));
    assert!(rig.picked().is_empty());
}

#[test]
fn a_letter_nobody_has_seen_only_goes_to_its_row() {
    let mut rig = Rig::new(vec![menu("File", &["New", "Delete", "Duplicate"])], 900.0, 600.0);
    rig.click(Vec2::new(12.0, 14.0));
    assert!(rig.popup().is_some());
    rig.press(Key::D);
    assert!(rig.picked().is_empty(), "opened with the pointer, no letter is shown yet");
    rig.press(Key::Enter);
    assert_eq!(rig.picked(), [2]);
    rig.click(Vec2::new(12.0, 14.0));
    rig.press(Key::Down);
    rig.press(Key::U);
    assert_eq!(rig.picked(), [3]);
}

#[test]
fn the_keyboard_stops_at_a_row_that_is_off_and_says_why() {
    let mut file = menu("File", &["Save", "Save All", "Close"]);
    file.items[0].off_because("nothing to save, since nothing was typed");
    let wide = |file: &MenuModel| {
        let mut rig = Rig::new(vec![file.clone()], 900.0, 600.0);
        rig.click(Vec2::new(12.0, 14.0));
        rig.popup().expect("the menu").width
    };
    let with_reason = wide(&file);
    file.items[0].why.clear();
    assert!(with_reason > wide(&file) + 50.0, "there is room for the reason from the start");

    let mut rig = Rig::new(vec![file], 900.0, 600.0);
    rig.ui.get_mut::<MenuBar>(rig.bar).expect("the bar").open_menu(0);
    rig.ui.set_focus(Some(rig.bar));
    rig.press(Key::Up);
    rig.press(Key::Enter);
    assert!(rig.picked().is_empty() && rig.popup().is_some(), "on Save, which does nothing");
    rig.press(Key::Down);
    rig.press(Key::Enter);
    assert_eq!(rig.picked(), [2], "it began with the first one that can be used");
}

#[test]
fn menus_without_room_move_into_one_whole() {
    let mut menus: Vec<_> = TITLES.iter().map(|title| menu(title, &["One", "Two"])).collect();
    menus[7] = git();
    let mut rig = Rig::new(menus.clone(), 330.0, 600.0);
    let font = rig.ui.font.clone();
    let bar = rig.ui.get::<MenuBar>(rig.bar).expect("the bar");
    let folded = bar.folded_count_for_width(&font, 330.0);
    assert!((2..8).contains(&folded), "{folded}");
    let taken = bar.width_in(&font, 330.0);
    assert!(taken <= 330.0);

    // The pointer on the last button opens a menu of menus.
    rig.click(Vec2::new(taken - 12.0, 14.0));
    let more = rig.popup().expect("the others");
    rig.press(Key::Escape);
    assert!(rig.is_shut());
    // Its letter opens a menu there as it does on the bar.
    rig.key(Key::AltLeft, true);
    rig.press(Key::I);
    rig.key(Key::AltLeft, false);
    assert!(rig.popup().expect("Git").width > more.width + 100.0, "beside the menu of menus");
    rig.press(Key::B);
    rig.press(Key::R);
    assert_eq!(rig.picked(), [101]);
    // In a wider window all of them are back.
    rig.view.width = 1200.0;
    let size = Vec2::new(1200.0, 28.0);
    rig.ui.set_style(rig.bar, Style { anchor: Origin::TopLeft, size, ..Style::default() });
    rig.frame(InputState::default());
    let bar = rig.ui.get::<MenuBar>(rig.bar).expect("the bar");
    assert_eq!(bar.folded_count_for_width(&font, 1200.0), 0);

    let mut rig = Rig::new(menus, 1200.0, 600.0);
    rig.ui.get_mut::<MenuBar>(rig.bar).expect("the bar").set_compact(true);
    rig.click(Vec2::new(17.0, 14.0));
    let all = rig.popup().expect("all of them");
    assert!(all.height > 28.0 * 10.0, "{all:?}");
}

#[test]
fn a_menu_higher_than_the_window_goes_all_the_way() {
    let names: Vec<_> = (0..40).map(|at| format!("Row {at}")).collect();
    let rows: Vec<_> = names.iter().map(String::as_str).collect();
    let mut rig = Rig::new(vec![menu("File", &rows)], 900.0, 400.0);
    let title = rig.ui.bounds(rig.bar).expect("the bar");
    rig.click(Vec2::new(12.0, 14.0));
    let popup = rig.popup().expect("the menu");
    assert!(popup.y >= title.bottom() - 0.5 && popup.bottom() <= 400.0, "never over its title: {popup:?}");
    rig.press(Key::End);
    rig.press(Key::Enter);
    assert_eq!(rig.picked(), [40]);

    // The last row is where the keyboard is, above the lower edge, and can be clicked there.
    rig.click(Vec2::new(12.0, 14.0));
    rig.press(Key::End);
    rig.click(Vec2::new(popup.center().x, popup.bottom() - 14.0));
    assert_eq!(rig.picked(), [40]);

    // The strip at the lower edge isn't the row beneath it, it goes on.
    rig.click(Vec2::new(12.0, 14.0));
    let strip = Vec2::new(popup.center().x, popup.bottom() - 6.0);
    rig.click(strip);
    assert!(rig.picked().is_empty() && rig.popup().is_some());
    rig.point(Phase::Move, strip);
    for _ in 0..200 {
        rig.frame(InputState::default());
    }
    rig.click(Vec2::new(popup.center().x, popup.bottom() - 14.0));
    assert_eq!(rig.picked(), [40]);
}

#[test]
fn a_menu_inside_waits_for_the_pointer_that_is_on_its_way() {
    let mut more = menu("", &["A", "B", "C", "D", "E", "F"]);
    for item in &mut more.items {
        item.id = item.id.map(|id| id + 10);
    }
    let mut file = menu("File", &["New"]);
    file.add_item(MenuItemModel::submenu("Recent", more));
    for name in ["Save", "Save As...", "Close"] {
        file.add_item(MenuItemModel::action(5, name));
    }
    let mut rig = Rig::new(vec![file], 900.0, 600.0);
    rig.click(Vec2::new(12.0, 14.0));
    let first = rig.popup().expect("the menu");
    let recent = Vec2::new(first.x + 40.0, first.y + 4.0 + 28.0 * 1.5);
    rig.point(Phase::Move, recent);
    let both = rig.popup().expect("both");
    assert!(both.width > first.width + 100.0);

    // Down to its third row the pointer crosses Save and Save As.
    let goal = Vec2::new(first.right() + 40.0, recent.y + 28.0 * 2.0);
    for step in 1..=20 {
        rig.point(Phase::Move, recent.lerp(goal, step as f32 / 20.0));
        assert_eq!(rig.popup(), Some(both), "at {step}");
    }
    rig.click(goal);
    assert_eq!(rig.picked(), [13]);

    // One that stays on the way there is on that row.
    rig.click(Vec2::new(12.0, 14.0));
    rig.point(Phase::Move, recent);
    rig.point(Phase::Move, recent.lerp(goal, 0.6));
    assert_eq!(rig.popup(), Some(both));
    for _ in 0..30 {
        rig.frame(InputState::default());
    }
    assert_eq!(rig.popup(), Some(first));
}

struct Asks;

impl Widget for Asks {
    fn focusable(&self) -> bool {
        true
    }

    fn measure(&self, _: &horizon_graphics::Font, _: Vec2) -> Vec2 {
        Vec2::new(100.0, 100.0)
    }

    fn paint(&self, _: &mut horizon_ui::Paint<'_>) {}

    fn context_menu_at(&self, _: Rect, _: Vec2) -> Vec<ContextMenuEntry> {
        let tag = |name: &str| ContextMenuEntry::new(format!("tag:{name}"), name);
        vec![
            ContextMenuEntry::new("open", "Open"),
            ContextMenuEntry::menu("Tags", vec![tag("Red"), tag("Green")]),
            ContextMenuEntry::new("paste", "Paste").off_unless(false, "nothing copied"),
        ]
    }
}

#[test]
fn the_menu_of_a_widget_has_menus_inside_too() {
    let view = Rect::new(0.0, 0.0, 600.0, 400.0);
    let mut ui = Ui::new();
    let asks = ui.add(Asks);
    ui.update(&InputState::default(), view, 0.016);
    ui.set_focus(Some(asks));
    let press = |ui: &mut Ui, key: Key| {
        let mut input = InputState::default();
        input.push(InputEvent::key(key, true));
        input.push(InputEvent::key(key, false));
        ui.update(&input, view, 0.016);
    };
    press(&mut ui, Key::Menu);
    assert!(ui.has_open_overlay());
    press(&mut ui, Key::T);
    press(&mut ui, Key::G);
    assert_eq!(ui.take_context_menu_actions(), [(asks, "tag:Green".to_owned())]);
    assert!(!ui.has_open_overlay());
    // What is off does nothing and stays there with its reason.
    press(&mut ui, Key::Menu);
    press(&mut ui, Key::P);
    assert!(ui.take_context_menu_actions().is_empty() && ui.has_open_overlay());
}

/// An application that waits with its rows until a menu opens gives them in the same frame, before anybody sees the old ones.
#[test]
fn a_menu_that_has_just_opened_begins_where_its_new_rows_begin() {
    let mut old = menu("Git", &["Pull", "Push"]);
    let mut rig = Rig::new(vec![old.clone()], 900.0, 600.0);
    // The new rows come in the frame in which it opens, before the keys are let go.
    let open_with = |rig: &mut Rig, menu: &MenuModel, then: Option<Key>| {
        rig.key(Key::AltLeft, true);
        rig.key(Key::G, true);
        assert!(rig.ui.get::<MenuBar>(rig.bar).unwrap().is_open());
        rig.key(Key::G, false);
        rig.key(Key::AltLeft, false);
        if let Some(key) = then {
            rig.press(key);
        }
        rig.ui.get_mut::<MenuBar>(rig.bar).unwrap().set_menus(vec![menu.clone()]);
    };
    // It begins at the first row that can be used, which is another one than before.
    let mut new = menu("Git", &["Continue Merge", "-", "Pull", "Push"]);
    new.items[0].off_because("2 conflicts are left");
    open_with(&mut rig, &new, None);
    rig.press(Key::Enter);
    assert_eq!(rig.picked(), [3]);

    // Once the keyboard went on, it stays where it is.
    open_with(&mut rig, &new, Some(Key::Down));
    rig.press(Key::Enter);
    assert_eq!(rig.picked(), [4]);

    // Neither does it stay open when its rows are gone.
    old.items.clear();
    open_with(&mut rig, &old, None);
    assert!(rig.is_shut());
}
