//! A panel with pages: their names, a field and a slider in one line, and cards, a log or lanes of time below it.

use std::cell::Cell;
use std::rc::Rc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_input::{InputEvent, InputState, Key, MouseButton, Phase, Pointer};
use horizon_layout::{Fill, Style};
use horizon_ui::accessibility::Role;
use horizon_ui::controls::{Breadcrumbs, Tool};
use horizon_ui::lists::{Card, CardSource, Taken};
use horizon_ui::log_view::{LogFeed, LogView};
use horizon_ui::look::height;
use horizon_ui::theme::Tone;
use horizon_ui::view::{Asks, Cards, Field, Parts, Said, Spot, View, ViewModel};
use horizon_ui::{EventCtx, Ui, Widget, WidgetId};

const PAGES: &str = "pages";
const WAY: &str = "way";
const SEARCH: &str = "search";
const KINDS: &str = "kinds";
const SIZE: &str = "size";
const FILES: &str = "files";
const LOG: &str = "log";

/// So many files that nobody may look at all of them. It counts those that were asked for.
struct Files {
    many: usize,
    made: Rc<Cell<usize>>,
}

impl CardSource for Files {
    fn count(&self) -> usize {
        self.many
    }

    fn card(&self, at: usize, _pixels: f32) -> Card {
        self.made.set(self.made.get() + 1);
        let card = Card::new(format!("file {at}")).that_says("image");
        if at == 1 { card.with_badge("2 maps", "Show the 2 textures") } else { card }
    }

    fn tip(&self, at: usize) -> Option<String> {
        Some(format!("art/file {at}.png"))
    }
}

struct Dock {
    files: Rc<Files>,
    log: LogFeed,
    is_log: bool,
    chosen: Option<usize>,
    size: f32,
    said: Vec<(&'static str, Said)>,
    asks: Asks,
}

impl ViewModel for Dock {
    type Pick = ();

    fn build(&self, parts: &mut Parts) {
        parts.tools(PAGES, vec![Tool::tab("files", "Files", !self.is_log), Tool::tab("log", "Log", self.is_log)]);
        parts.along_in(90.0, f32::MAX);
        parts.own(WAY, Some(height::BUTTON), Breadcrumbs::new, |way| way.set(["demo", "art"]));
        parts.along_in(120.0, 300.0);
        parts.field(SEARCH, Field { is_search: true, ..Field::new("") });
        parts.along();
        parts.tools(KINDS, vec![Tool::opens("kinds", "All types")]);
        parts.along_in(84.0, 84.0);
        parts.slider(SIZE, self.size, "How large the cards are");
        parts.below();
        if self.is_log {
            parts.own(LOG, None, || LogView::new("No output yet").with_signs().that_clears(), |log| log.show(&self.log));
        } else {
            parts.cards(FILES, Cards::new(Rc::clone(&self.files) as Rc<dyn CardSource>).chosen(self.chosen).sized(self.size));
        }
    }

    fn heard(&mut self, part: &'static str, said: Said, _ctx: &mut EventCtx) {
        match (part, &said) {
            (FILES, Said::Chose(at)) => self.chosen = *at,
            (SIZE, Said::Slid(size)) => self.size = *size,
            (PAGES, Said::Pressed(id)) => self.is_log = id == "log",
            _ => {}
        }
        self.said.push((part, said));
    }

    fn asks(&mut self) -> &mut Asks {
        &mut self.asks
    }

    fn carries(&self, list: &'static str, line: usize) -> Option<String> {
        (list == FILES).then(|| format!("file {line}"))
    }
}

const ROOM: Rect = Rect::new(0.0, 0.0, 1000.0, 260.0);

struct Shown {
    ui: Ui,
    id: WidgetId,
    input: InputState,
    time: f64,
    made: Rc<Cell<usize>>,
}

impl Shown {
    fn new(many: usize) -> Self {
        let made = Rc::new(Cell::new(0));
        let files = Rc::new(Files { many, made: Rc::clone(&made) });
        let dock = Dock { files, log: LogFeed::new(500), is_log: false, chosen: None, size: 0.5, said: Vec::new(), asks: Asks::default() };
        let mut ui = Ui::new();
        let id = ui.add(View::of(dock));
        ui.set_style(id, Style { fill: Fill::Both, ..Style::default() });
        ui.set_focus(Some(id));
        let mut shown = Self { ui, id, input: InputState::default(), time: 0.0, made };
        shown.after(1.0, InputEvent::moved(Vec2::splat(-5.0)));
        shown
    }

    fn view(&mut self) -> &mut View<Dock> {
        self.ui.get_mut(self.id).unwrap()
    }

    fn after(&mut self, seconds: f64, event: InputEvent) -> Vec<(&'static str, Said)> {
        self.time += seconds;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, ROOM, 1.0 / 60.0);
        self.input.end_frame();
        self.ui.draw(&mut Canvas::new(), 1.0);
        std::mem::take(&mut self.view().said)
    }

    fn pointer(&mut self, seconds: f64, phase: Phase, at: Vec2) -> Vec<(&'static str, Said)> {
        self.after(seconds, InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)))
    }

    fn press(&mut self, at: Vec2) -> Vec<(&'static str, Said)> {
        let mut said = self.after(1.0, InputEvent::moved(at));
        said.extend(self.pointer(0.05, Phase::Down, at));
        said.extend(self.pointer(0.05, Phase::Up, at));
        said
    }

    fn place(&mut self, spot: Spot) -> Rect {
        self.view().place_of(ROOM, spot).unwrap()
    }

    /// The middle of the thumbnail of a card.
    fn card(&mut self, at: usize) -> Vec2 {
        let area = self.place(Spot::List(FILES));
        // The size of a card is the usual one where there are many.
        let layout = horizon_ui::lists::CardLayout::new(0.5, 100_000, area.size(), 27.0);
        let place = layout.place(area, at, 0.0);
        Vec2::new(place.center().x, place.y + 50.0)
    }
}

#[test]
fn parts_in_one_line_share_it() {
    let mut shown = Shown::new(10);
    let pages = shown.place(Spot::Bar(PAGES));
    let way = shown.place(Spot::Own(WAY));
    let search = shown.place(Spot::Field(SEARCH));
    let kinds = shown.place(Spot::Bar(KINDS));
    let size = shown.place(Spot::Own(SIZE));
    let all = [pages, way, search, kinds, size];
    assert!(all.windows(2).all(|two| two[0].right() < two[1].x), "{all:?}");
    assert!(all.iter().all(|place| (place.center().y - height::HEAD * 0.5).abs() <= 1.0), "all of them are in the middle: {all:?}");
    assert_eq!((pages.height, search.width, size.width), (height::HEAD, 300.0, 84.0));
    assert!(size.right() < ROOM.right() && size.right() > ROOM.right() - 20.0, "the way has what is left: {size:?}");
    let files = shown.place(Spot::List(FILES));
    assert!(files.y > height::HEAD && files.bottom() == ROOM.bottom(), "{files:?}");
}

#[test]
fn a_hundred_thousand_cards_cost_what_a_screen_of_them_costs() {
    let mut shown = Shown::new(100_000);
    shown.made.set(0);
    let first = shown.card(0);
    let said = shown.after(1.0, InputEvent::moved(first));
    assert_eq!(said, [(FILES, Said::Pointed(Some(0)))]);
    assert!(shown.made.get() < 40, "{} cards were made for a dozen in sight", shown.made.get());
    // Nothing is drawn as long as the pointer stays on the same card.
    for by in [0.0, 3.0] {
        shown.made.set(0);
        shown.time += 1.0;
        shown.input.push_at(shown.time, InputEvent::moved(first + Vec2::splat(by)));
        let ((), who) = horizon_ui::costs::askers_of(|| shown.ui.update(&shown.input, ROOM, 1.0 / 60.0));
        shown.input.end_frame();
        let draws = shown.ui.needs_redraw();
        shown.ui.draw(&mut Canvas::new(), 1.0);
        // The first time it still has to show what the test took out of the model.
        assert!(by == 0.0 || !draws, "the pointer is on the card that it was on, asked by {who:?}");
        // The scroll bar that came with the pointer fades in to its end first.
        let rests = (0..60).any(|_| {
            shown.ui.update(&shown.input, ROOM, 1.0 / 60.0);
            let rests = !shown.ui.needs_redraw();
            shown.ui.draw(&mut Canvas::new(), 1.0);
            rests
        });
        assert!(rests, "the view still asks for frames after a second");
    }
}

#[test]
fn cards_say_what_was_done_with_them() {
    let mut shown = Shown::new(100);
    let third = shown.card(2);
    let said = shown.press(third);
    assert_eq!(said, [(FILES, Said::Pointed(Some(2))), (FILES, Said::Chose(Some(2)))]);
    shown.pointer(0.05, Phase::Down, third);
    let said = shown.pointer(0.05, Phase::Up, third);
    assert_eq!(said, [(FILES, Said::Took(2, Taken::Twice))]);
    let said = shown.after(1.0, InputEvent::key(Key::Left, true));
    assert_eq!(said, [(FILES, Said::Chose(Some(1)))]);
    let said = shown.after(1.0, InputEvent::key(Key::Enter, true));
    assert_eq!(said, [(FILES, Said::Took(1, Taken::Entered))]);
    // The badge in the corner of the second one is a button of its own.
    let second = shown.card(1);
    let area = shown.place(Spot::List(FILES));
    let right = (second.x + third.x) * 0.5 - 16.0;
    let badge = Vec2::new(right - 16.0, area.y + 14.0);
    let said = shown.press(badge);
    assert!(said.contains(&(FILES, Said::Tool(1, 0))), "{said:?}");
    let tip = shown.view().tooltip_at(ROOM, badge);
    assert_eq!(tip.as_deref(), Some("Show the 2 textures"));
    let tip = shown.view().tooltip_at(ROOM, second);
    assert_eq!(tip.as_deref(), Some("art/file 1.png"));
}

#[test]
fn a_card_can_be_dragged_out_of_the_view() {
    let mut shown = Shown::new(100);
    let first = shown.card(0);
    shown.after(1.0, InputEvent::moved(first));
    shown.pointer(0.05, Phase::Down, first);
    let said = shown.pointer(0.05, Phase::Move, first + Vec2::new(30.0, 0.0));
    assert!(said.contains(&(FILES, Said::Lifted(0))), "{said:?}");
    let out = Vec2::new(500.0, -40.0);
    shown.pointer(0.05, Phase::Move, out);
    let held = shown.view().held().expect("it goes with the pointer");
    assert_eq!((held.list, held.line, held.at), (FILES, 0, out));
    let said = shown.pointer(0.05, Phase::Up, out);
    assert!(matches!(said[..], [(FILES, Said::DroppedOutside(at, _))] if at == out), "{said:?}");
    assert_eq!(shown.view().chosen, None, "to drag it is no press on it");
}

#[test]
fn a_slider_says_its_value() {
    let mut shown = Shown::new(100);
    let size = shown.place(Spot::Own(SIZE));
    let said = shown.press(Vec2::new(size.x + 1.0, size.center().y));
    let slid = said.iter().find_map(|(part, said)| match said {
        Said::Slid(value) if *part == SIZE => Some(*value),
        _ => None,
    });
    assert!(slid.is_some_and(|value| value < 0.1), "{said:?}");
    assert_eq!(shown.view().tooltip_at(ROOM, size.center()).as_deref(), Some("How large the cards are"));
}

#[test]
fn a_page_with_a_log_shows_what_the_model_was_told() {
    let mut shown = Shown::new(100);
    let pages = shown.place(Spot::Bar(PAGES));
    let second = shown.view().button_place(ROOM, PAGES, 1).unwrap();
    assert_eq!(second.height, pages.height, "the name of a page is as high as the bar");
    shown.press(second.center());
    shown.view().log.push("it begins", Tone::Neutral);
    shown.view().log.push("an error came", Tone::Danger);
    shown.after(0.1, InputEvent::moved(Vec2::splat(-5.0)));
    let says = |shown: &mut Shown| {
        let log = shown.view().own::<LogView>(LOG).expect("the log");
        log.lines().map(|line| line.says.clone()).collect::<Vec<_>>()
    };
    assert_eq!(says(&mut shown), ["it begins", "an error came"]);
    shown.view().log.show_only(Some(Tone::Danger));
    shown.after(0.1, InputEvent::moved(Vec2::splat(-6.0)));
    assert_eq!(says(&mut shown), ["an error came"]);
}

#[test]
fn the_line_of_pages_is_said_to_who_doesnt_see_it() {
    let mut shown = Shown::new(3);
    let node = shown.view().access_node(ROOM).unwrap();
    let find = |role: Role| node.children.iter().filter(|child| child.role == role).collect::<Vec<_>>();
    let tabs = find(Role::Tab);
    assert_eq!(tabs.iter().map(|tab| (&*tab.name, tab.is_selected)).collect::<Vec<_>>(), [("Files", true), ("Log", false)]);
    let size = find(Role::Slider)[0];
    assert_eq!((&*size.name, &*size.value), ("How large the cards are", "50 %"));
    let cards = find(Role::ListBox);
    assert_eq!(cards[0].children.iter().map(|card| &*card.name).collect::<Vec<_>>(), ["file 0", "file 1", "file 2"]);
}
