//! What a control costs while nothing changes. It counts and takes no time, so it says the same on a busy computer.
//!
//! The mouse goes back and forth by a fraction of a pixel over many places of each control. Nothing it shows changes with that, so it
//! asks for no new frame and should allocate nothing. Some controls still do, and [`STILL_ALLOCATE`] says how much, so that it can only
//! become less. A new control gets its line in [`controls`] and none there.

use std::rc::Rc;

use allocation_counter::measure;
use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::Canvas;
use horizon_hidl::Value;
use horizon_input::{InputEvent, InputState};
use horizon_layout::{Fill, Style};
use horizon_ui::board::{Board, BoardLink, BoardPage, BoardPart};
use horizon_ui::commands::MenuModel;
use horizon_ui::controls::{Tool, Toolbar};
use horizon_ui::details::{Block, Details, Holds, Page, PageRow};
use horizon_ui::dialogs::{ColorPicker, Dialog, DialogChoice};
use horizon_ui::floating_card::FloatingCard;
use horizon_ui::lists::{LineList, ListLine};
use horizon_ui::look::{Family, Icon};
use horizon_ui::menus::{ContextMenu, MenuBar, MenuEntries};
use horizon_ui::new_project::{ProjectForm, ProjectLanguage, ProjectType};
use horizon_ui::publish::{Package, PublishForm, PublishPlace};
use horizon_ui::settings::{MemorySource, SettingKind, SettingsPage, UiSetting};
use horizon_ui::start_page::{StartArt, StartCard, StartLine, StartPage, StartView};
use horizon_ui::steps_card::{Step, StepsCard};
use horizon_ui::theme::Tone;
use horizon_ui::units::Unit;
use horizon_ui::view::{Asks, Field, Parts, Rows, Said, View, ViewModel};
use horizon_ui::{EmptyState, EventCtx, Ui, Widget};

const ROOM: Rect = Rect::new(0.0, 0.0, 1100.0, 640.0);
/// So many places are looked at beside each other and below each other.
const PLACES: [usize; 2] = [9, 7];

/// The controls that allocate at a move of the mouse, with the most that one move may take. A repair lowers the number or takes the line away.
const STILL_ALLOCATE: [(&str, u64); 15] = [
    ("a bar of tools", 1),
    ("a bar of menus", 26),
    ("an open menu", 446),
    ("a menu of a right click", 478),
    ("a dialog", 20),
    ("a page of details", 5),
    ("a canvas", 5),
    ("a view with three columns", 17),
    ("New Project", 21),
    ("Publish", 8),
    ("the start page", 2),
    ("the settings", 259),
    ("a color picker", 2),
    ("a card with steps", 1),
    ("nothing in it", 6),
];

struct Rig {
    ui: Ui,
    input: InputState,
    time: f64,
}

impl Rig {
    fn new(widget: Box<dyn FnOnce(&mut Ui)>) -> Self {
        let mut ui = Ui::new();
        widget(&mut ui);
        Self { ui, input: InputState::default(), time: 0.0 }
    }

    /// One frame with the mouse at a place. What it allocated and whether it wants to be drawn anew.
    fn moved(&mut self, to: Vec2) -> (u64, bool) {
        self.time += 1.0 / 60.0;
        self.input.push_at(self.time, InputEvent::moved(to));
        let used = measure(|| self.ui.update(&self.input, ROOM, 1.0 / 60.0));
        self.input.end_frame();
        let is_drawn = self.ui.needs_redraw();
        if is_drawn {
            self.ui.draw(&mut Canvas::new(), 1.0);
        }
        (used.count_total, is_drawn)
    }

    /// The most that one move of the mouse allocates where it changes nothing, and how many of all moves had a frame drawn.
    fn moves(&mut self) -> (u64, usize) {
        let [across, down] = PLACES;
        let (mut most, mut drawn) = (0, 0);
        for place in 0..across * down {
            let part = |at: usize, of: usize| (at as f32 + 0.37) / of as f32;
            let at = Vec2::new(ROOM.width * part(place % across, across), ROOM.height * part(place / across, down));
            // What fades in under it comes to its end first.
            for _ in 0..90 {
                self.moved(at);
            }
            for back in 0..8 {
                let (count, is_drawn) = self.moved(at + Vec2::new(if back % 2 == 0 { 0.25 } else { 0.0 }, 0.0));
                most = most.max(count);
                drawn += usize::from(is_drawn);
            }
        }
        (most, drawn)
    }
}

fn filling(widget: impl Widget + 'static) -> Box<dyn FnOnce(&mut Ui)> {
    Box::new(|ui| {
        let id = ui.add(widget);
        ui.set_style(id, Style { fill: Fill::Both, ..Style::default() });
    })
}

/* The controls */

fn rows() -> MenuEntries<u32> {
    let mut rows = MenuEntries::new();
    rows.add_head("Merge of gate");
    for at in 0..14 {
        rows.add(format!("Command {at}"), at).shortcut = format!("Ctrl+{at}");
    }
    rows.add("Continue Merge", 20).off_because("unresolved conflicts");
    rows
}

fn menu_bar() -> MenuBar {
    let titles = ["File", "Edit", "View"];
    let menus = titles.map(|title| MenuModel { title: title.to_owned(), ..rows().into_parts().0 });
    let mut bar = MenuBar::new();
    bar.set_menus(menus.into());
    bar
}

fn page() -> Page {
    let number = Holds::Number { value: 0.4, range: [0.0, 1.0], step: 0.0, unit: Unit::PERCENT, has_slider: true, is_whole: false };
    let color = Holds::Color { color: Color::WHITE, usual: String::new(), has_opacity: true, offers: Vec::new(), title: String::new() };
    let choice = Holds::Choice { names: vec!["Left".to_owned(), "Right".to_owned()], chosen: 0 };
    let text = Holds::Text { text: "greeting".to_owned(), hint: String::new(), is_code: true, is_wrong: false };
    let mut blocks = vec![Block::Fold { id: "look".to_owned(), title: "Look".to_owned(), note: String::new(), is_open: true }];
    let rows = [("opacity", number), ("color", color), ("side", choice), ("on", Holds::Switch(true)), ("text", text)];
    blocks.extend(rows.map(|(id, holds)| Block::Row(PageRow::new(id, id, holds).tipped("What it does"))));
    Page { id: "page".to_owned(), title: "Sign".to_owned(), blocks, ..Page::default() }
}

fn details() -> Details {
    let mut details = Details::new();
    details.show(page());
    details
}

fn board() -> Board {
    let part = |at: usize| BoardPart {
        id: format!("part{at}"),
        area: Rect::new((at % 10) as f32 * 60.0, (at / 10) as f32 * 40.0, 50.0, 30.0),
        kind: "label".to_owned(),
        text: format!("Part {at}"),
        fill: Some(Color::rgb(0.3, 0.4, 0.5)),
        ..BoardPart::default()
    };
    let mut board = Board::new(BoardLink::default());
    let chosen = vec!["part12".to_owned()];
    board.show(BoardPage { id: "board".to_owned(), size: Vec2::new(640.0, 400.0), parts: (0..100).map(part).collect(), chosen, snaps: true, ..BoardPage::default() });
    board
}

fn lines(many: usize) -> Vec<ListLine> {
    (0..many).map(|at| ListLine { name: format!("line {at}"), note: "folder".to_owned(), ..ListLine::default() }).collect()
}

/// A view with a bar, a list in each column and a page.
struct Tools {
    lines: Rc<Vec<ListLine>>,
    asks: Asks,
}

impl ViewModel for Tools {
    type Pick = ();

    fn build(&self, parts: &mut Parts) {
        parts.tools("bar", vec![Tool::new("add", "Add").with_tip("Add one"), Tool::switch("grid", "Grid", true).at_end()]);
        parts.below();
        parts.head("names", "Symbols", vec![Tool::words("3")]);
        parts.field("filter", Field { hint: "Filter", is_search: true, ..Field::new("") });
        parts.list("list", Rows::new(self.lines.clone()).chosen(Some(2)));
        parts.beside(260.0);
        parts.list("middle", Rows::new(self.lines.clone()));
        parts.aside(300.0);
        parts.details("page", page());
        parts.status("foot", "Nothing is wrong", Tone::Success, Vec::new());
    }

    fn heard(&mut self, _part: &'static str, _said: Said, _ctx: &mut EventCtx) {}

    fn asks(&mut self) -> &mut Asks {
        &mut self.asks
    }
}

fn new_project() -> ProjectForm {
    let kind = |id: &str| ProjectType { id: id.to_owned(), name: id.to_owned(), about: "What it is".to_owned(), says: "What somebody gets".to_owned(), ..ProjectType::default() };
    let language = |id: &str| ProjectLanguage {
        id: id.to_owned(),
        name: id.to_owned(),
        letters: "x".to_owned(),
        ink: None,
        about: "Programs".to_owned(),
        words: Vec::new(),
        state: "1.0".to_owned(),
        tone: Tone::Neutral,
        missing: None,
        types: vec![kind("Program"), kind("Library")],
    };
    let mut form = ProjectForm::new(["rust", "c", "go", "python", "zig"].map(language).into(), 2);
    form.begin("tide_table", "D:\\Code");
    form
}

fn publish() -> PublishForm {
    let mut form = PublishForm::new();
    form.set_project("Tide Table", "version 1.2");
    let place = |name: &str| PublishPlace { id: name.to_owned(), name: name.to_owned(), says: "one folder".to_owned(), button: "Publish".to_owned(), ..PublishPlace::default() };
    form.set_places(["Windows", "Linux"].map(place).into());
    form.set_folder("D:\\Code\\dist");
    // While it reads the files a bar moves in it.
    form.set_package(Package::Is { says: "96 MB, 41 files".to_owned(), parts: Vec::new() });
    form
}

fn settings() -> SettingsPage {
    let groups = ["Look", "Text", "Files", "Tests"];
    let setting = |at: usize| {
        let (kind, name) = if at % 2 == 0 { (SettingKind::Number, "Size") } else { (SettingKind::Flag, "Shown") };
        UiSetting::new(format!("setting{at}"), format!("{name} {at}"), kind, "What it changes.").group(groups[at / 10])
    };
    let value = |at: usize| if at % 2 == 0 { Value::Number(1.0) } else { Value::Bool(true) };
    let defaults = (0..40).map(|at| (format!("setting{at}"), value(at)));
    SettingsPage::new().with_source(MemorySource::new("test", (0..40).map(setting).collect(), defaults.collect()))
}

fn start() -> StartView<u32> {
    let card = |at: u32| StartCard {
        name: format!("Project {at}"),
        says: "2 h ago".to_owned(),
        says_large: "Main.scene.hor, 2 h ago".to_owned(),
        button: "Open".to_owned(),
        art: StartArt::Sign(Icon::FOLDER, Family::Other),
        tip: format!("D:/Code/{at}"),
        does: at,
        forget: None,
    };
    let line = |name: &str, does| StartLine::new(Icon::FILE, name, does).with_keys("Ctrl+N".to_owned());
    let page = StartPage {
        things: vec![line("New File", 10), line("New Project...", 11)],
        steps: None,
        more: vec![line("Settings", 12)],
        cards: (0..5).map(card).collect(),
        all: Some(line("14 projects", 13)),
        hint: "Drop a file here to open it".to_owned(),
        ..StartPage::default()
    };
    let mut view = StartView::default();
    view.show(page);
    view
}

fn controls() -> Vec<(&'static str, Box<dyn FnOnce(&mut Ui)>)> {
    let mut list = LineList::new("Nothing here");
    list.set_lines(lines(5_000));
    let mut opened = menu_bar();
    opened.open_menu(1);
    let mut around = ContextMenu::new(rows().into_parts().0);
    around.open_at(Vec2::new(300.0, 100.0));
    let choices = vec![DialogChoice::new("Save"), DialogChoice::new("Don't Save"), DialogChoice::new("Cancel")];
    let mut steps = StepsCard::new("First Steps", vec![Step::new("Open", "In the Explorer."), Step::new("Run it", "Press F5.")]);
    steps.button = "Next".to_owned();
    let bar = vec![Tool::new("undo", "Undo").with_tip("Take it back"), Tool::new("save", "Save").off_because("Nothing changed."), Tool::choice("a", "A", true)];
    vec![
        ("a bar of tools", filling(Toolbar::new(bar))),
        ("a list", filling(list)),
        ("a bar of menus", filling(menu_bar())),
        ("an open menu", filling(opened)),
        ("a menu of a right click", filling(around)),
        ("a dialog", filling(Dialog::new("Save it?", "3 lines changed", choices))),
        ("a page of details", filling(details())),
        ("a canvas", filling(board())),
        ("a view with three columns", filling(View::of(Tools { lines: Rc::new(lines(5_000)), asks: Asks::default() }))),
        ("New Project", filling(new_project())),
        ("Publish", filling(publish())),
        ("the start page", filling(start())),
        ("the settings", filling(settings())),
        ("a color picker", filling(ColorPicker::new(Color::WHITE).with_swatches("In this file", vec![Color::WHITE, Color::BLACK]))),
        ("a floating card", filling(FloatingCard::new("Main"))),
        ("a card with steps", filling(steps)),
        ("nothing in it", filling(EmptyState::new("files", "Nothing is open", "Open a file.").with_button("Open"))),
    ]
}

#[test]
fn the_keys_of_a_mac_cost_no_more_than_the_text_itself() {
    let mut shown = String::new();
    let costs = measure(|| shown = horizon_ui::display::shortcut_shown("Ctrl+Shift+PageUp Ctrl+K Up", true));
    assert_eq!((shown.as_str(), costs.count_total), ("⇧⌘⇞ ⌘K ↑", 1));
}

#[test]
fn a_mouse_that_moves_over_what_stays_the_same_costs_nothing() {
    let allowed = |name: &str| STILL_ALLOCATE.iter().find(|(control, _)| *control == name).map_or(0, |(_, most)| *most);
    let costs = controls().into_iter().map(|(name, control)| (name, Rig::new(control).moves()));
    let too_much: Vec<_> = costs
        .filter(|(name, (most, drawn))| *most > allowed(name) || *drawn > 0)
        .map(|(name, (most, drawn))| format!("{name}: {most} allocations at one move where {} are allowed, {drawn} frames drawn", allowed(name)))
        .collect();
    assert!(too_much.is_empty(), "\n{}", too_much.join("\n"));
}
