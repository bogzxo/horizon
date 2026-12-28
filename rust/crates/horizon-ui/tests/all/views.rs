//! A view of a tool: a model that names its parts, and hears what somebody did with them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{InputEvent, InputState, Key, Modifiers, MouseButton, Phase, Pointer, Scroll};
use horizon_layout::{Fill, Style};
use horizon_ui::accessibility::Role;
use horizon_ui::controls::Tool;
use horizon_ui::lists::{LineSource, LineTool, ListLine, Taken};
use horizon_ui::look::Icon;
use horizon_ui::menus::MenuEntries;
use horizon_ui::recalled::Recalled;
use horizon_ui::theme::Tone;
use horizon_ui::view::{Asks, Field, Parts, Rows, Said, Spot, View, ViewModel};
use horizon_ui::{EventCtx, Paint, Ui, Widget, WidgetId};

const HEAD: &str = "head";
const FILTER: &str = "filter";
const PLACE: &str = "place";
const COUNT: &str = "count";
const NAMES: &str = "names";
const QUESTION: &str = "question";

/// The names that a filter leaves. It counts how often it is asked for one.
struct Left {
    all: Rc<Vec<String>>,
    at: Vec<usize>,
    made: Rc<Cell<usize>>,
}

impl LineSource for Left {
    fn count(&self) -> usize {
        self.at.len()
    }

    fn line(&self, at: usize) -> ListLine {
        self.made.set(self.made.get() + 1);
        ListLine {
            name: self.all[self.at[at]].clone(),
            opens: (at == 1).then_some(false),
            tools: vec![LineTool::new(Icon::CLOSE, "Take It Away")],
            ..ListLine::default()
        }
    }

    fn is_head(&self, _at: usize) -> bool {
        false
    }
}

struct Names {
    all: Rc<Vec<String>>,
    left: Rc<Left>,
    filter: String,
    place: String,
    chosen: Option<usize>,
    asks_first: bool,
    has_two_fields: bool,
    made: Rc<Cell<usize>>,
    said: Vec<(&'static str, Said)>,
    picked: Vec<String>,
    built: Cell<usize>,
    asks: Asks,
}

impl Names {
    fn new(many: usize) -> Self {
        let all: Rc<Vec<String>> = Rc::new((0..many).map(|at| format!("name {at}")).collect());
        let made = Rc::new(Cell::new(0));
        let at = (0..many).collect();
        Self {
            left: Rc::new(Left {
                all: Rc::clone(&all),
                at,
                made: Rc::clone(&made),
            }),
            all,
            made,
            filter: String::new(),
            place: String::new(),
            chosen: None,
            asks_first: false,
            has_two_fields: false,
            said: Vec::new(),
            picked: Vec::new(),
            built: Cell::new(0),
            asks: Asks::default(),
        }
    }

    fn show(&mut self, filter: String) {
        let at = (0..self.all.len())
            .filter(|&at| self.all[at].contains(&filter))
            .collect();
        self.left = Rc::new(Left {
            all: Rc::clone(&self.all),
            at,
            made: Rc::clone(&self.made),
        });
        self.filter = filter;
        self.asks.top(NAMES);
    }

    fn heard_since(&mut self) -> Vec<(&'static str, Said)> {
        std::mem::take(&mut self.said)
    }
}

impl ViewModel for Names {
    /// The name that is copied, or the word of a button.
    type Pick = String;

    fn build(&self, parts: &mut Parts) {
        self.built.set(self.built.get() + 1);
        parts.head(
            HEAD,
            "Symbols",
            vec![
                Tool::new("again", "")
                    .with_icon(Some(Icon::REFRESH))
                    .with_tip("Read Again"),
            ],
        );
        parts.field(
            FILTER,
            Field {
                hint: "Filter",
                tools: vec![
                    Tool::letters("case", "Aa", false).with_tip("Match Case"),
                    Tool::letters("regex", ".*", true).with_tip("Regular Expression"),
                ],
                recalls: Some(Recalled::Searches),
                ..Field::new(&self.filter)
            },
        );
        if self.has_two_fields {
            parts.field(
                PLACE,
                Field {
                    label: "In",
                    ..Field::new(&self.place)
                },
            );
            parts.tab_goes_round_the_fields();
        }
        parts.words(COUNT, format!("{} names", self.left.count()), Tone::Neutral);
        if self.asks_first {
            parts.card(
                QUESTION,
                "Take all of them away?",
                vec![Tool::new("yes", "Take Away"), Tool::new("no", "Cancel")],
            );
        }
        let source: Rc<dyn LineSource> = Rc::clone(&self.left) as _;
        parts.list(NAMES, Rows::new(source).chosen(self.chosen).empty("Nobody"));
    }

    fn heard(&mut self, part: &'static str, said: Said, _ctx: &mut EventCtx) {
        match (part, &said) {
            (FILTER, Said::Typed(text)) => self.show(text.clone()),
            (PLACE, Said::Typed(text)) => self.place = text.clone(),
            (HEAD, Said::Pressed(_)) if self.has_two_fields => self.asks.menu(HEAD, 0),
            (NAMES, Said::Chose(at)) => self.chosen = *at,
            _ => {}
        }
        self.said.push((part, said));
    }

    fn asks(&mut self) -> &mut Asks {
        &mut self.asks
    }

    fn key(&mut self, _spot: Spot, key: Key, mods: Modifiers, _ctx: &mut EventCtx) -> bool {
        let is_mine = key == Key::F5 && mods == Modifiers::default();
        if is_mine {
            self.said.push((HEAD, Said::Pressed("again".to_owned())));
        }
        is_mine
    }

    fn pasted(&mut self, _field: &'static str, text: &str, _takes_all: bool) -> Option<String> {
        text.contains('\n').then(|| text.replace('\n', " "))
    }

    fn menu(&self, part: &'static str, at: Option<usize>) -> MenuEntries<String> {
        let mut menu = MenuEntries::new();
        match (part, at) {
            (NAMES, Some(at)) => {
                menu.add("Copy the Name", self.left.line(at).name);
            }
            (HEAD, Some(at)) => {
                menu.add("Read All of Them", format!("button {at}"));
            }
            _ => {}
        }
        menu
    }

    fn picked(&mut self, pick: String, _ctx: &mut EventCtx) {
        self.picked.push(pick);
    }
}

struct Shown {
    ui: Ui,
    id: WidgetId,
    input: InputState,
    time: f64,
}

const ROOM: Rect = Rect::new(0.0, 0.0, 320.0, 600.0);

impl Shown {
    fn new(names: Names) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(View::of(names));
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
        shown.after(InputEvent::moved(Vec2::splat(-5.0)));
        shown.view().heard_since();
        shown
    }

    fn view(&mut self) -> &mut View<Names> {
        self.ui.get_mut(self.id).unwrap()
    }

    fn after(&mut self, event: InputEvent) -> Vec<(&'static str, Said)> {
        // Far enough from the last one to be no double click.
        self.time += 1.0;
        self.input.push_at(self.time, event);
        self.frame();
        self.view().heard_since()
    }

    fn frame(&mut self) {
        self.ui.update(&self.input, ROOM, 1.0 / 60.0);
        self.input.end_frame();
        self.ui.draw(&mut Canvas::new(), 1.0);
    }

    fn key(&mut self, key: Key) -> Vec<(&'static str, Said)> {
        let mut said = self.after(InputEvent::key(key, true));
        said.extend(self.after(InputEvent::key(key, false)));
        said
    }

    fn typed(&mut self, text: &str) -> Vec<(&'static str, Said)> {
        self.after(InputEvent::Text(text.to_owned()))
    }

    fn press(&mut self, at: Vec2) -> Vec<(&'static str, Said)> {
        let mut said = self.after(InputEvent::moved(at));
        for phase in [Phase::Down, Phase::Up] {
            said.extend(self.after(InputEvent::Pointer(Pointer::mouse(
                phase,
                at,
                MouseButton::Left,
            ))));
        }
        said
    }

    fn list(&mut self) -> Rect {
        self.view().place_of(ROOM, Spot::List(NAMES)).unwrap()
    }

    /// The middle of a line, away from its icons.
    fn line(&mut self, at: usize) -> Vec2 {
        let list = self.list();
        let place = self.view().list(NAMES).unwrap().place(list, at);
        Vec2::new(place.x + 60.0, place.center().y)
    }
}

fn pressed(id: &str) -> Said {
    Said::Pressed(id.to_owned())
}

#[test]
fn what_is_typed_reaches_the_model_and_its_lines_are_there_in_the_same_frame() {
    let mut shown = Shown::new(Names::new(200));
    assert_eq!(
        shown.view().spot(),
        Some(Spot::Field(FILTER)),
        "it begins with the first field"
    );
    assert_eq!(shown.typed("19"), [(FILTER, Said::Typed("19".to_owned()))]);
    let list = shown.view().list(NAMES).unwrap();
    assert_eq!((list.count(), list.line(0).name.as_str()), (12, "name 19"));
    shown.typed("x");
    assert_eq!(shown.view().list(NAMES).unwrap().count(), 0);
    shown.key(Key::Backspace);
    assert_eq!(shown.view().filter, "19");
    assert_eq!(shown.view().list(NAMES).unwrap().count(), 12);
}

#[test]
fn everything_can_be_done_with_the_keyboard() {
    let mut shown = Shown::new(Names::new(200));
    // Down goes into the list and chooses the first line, Up goes back from there.
    assert_eq!(shown.key(Key::Down), [(NAMES, Said::Chose(Some(0)))]);
    assert_eq!(shown.view().spot(), Some(Spot::List(NAMES)));
    assert_eq!(shown.key(Key::Down), [(NAMES, Said::Chose(Some(1)))]);
    assert_eq!(
        shown.key(Key::Enter),
        [(NAMES, Said::Took(1, Taken::Entered))]
    );
    assert_eq!(
        shown.key(Key::Right),
        [(NAMES, Said::Switched(1))],
        "it opens"
    );
    shown.key(Key::Up);
    shown.key(Key::Up);
    assert_eq!(shown.view().spot(), Some(Spot::Field(FILTER)));
    // What was chosen stays chosen, and the list goes on with it.
    assert!(shown.key(Key::Down).is_empty());
    assert_eq!(shown.view().chosen, Some(0));

    // Tab goes through all of it.
    shown.view().asks.keyboard(FILTER);
    shown.frame();
    let mut way = Vec::new();
    for _ in 0..3 {
        way.push(shown.view().spot().unwrap());
        shown.key(Key::Tab);
    }
    assert_eq!(
        way,
        [Spot::Field(FILTER), Spot::Bar(FILTER), Spot::List(NAMES)]
    );
    // A key of the model counts wherever the keyboard is.
    assert_eq!(shown.key(Key::F5), [(HEAD, pressed("again"))]);
}

#[test]
fn tab_goes_round_the_fields_where_the_model_wants_it() {
    let mut names = Names::new(5);
    names.has_two_fields = true;
    let mut shown = Shown::new(names);
    shown.key(Key::Tab);
    assert_eq!(shown.view().spot(), Some(Spot::Field(PLACE)));
    shown.typed("here");
    assert_eq!(shown.view().place, "here");
    shown.key(Key::Tab);
    assert_eq!(shown.view().spot(), Some(Spot::Field(FILTER)));
}

#[test]
fn buttons_and_lines_say_by_their_names_what_was_pressed() {
    let mut names = Names::new(5);
    names.asks_first = true;
    let mut shown = Shown::new(names);
    for (part, at, id) in [
        (HEAD, 0, "again"),
        (FILTER, 1, "regex"),
        (QUESTION, 0, "yes"),
        (QUESTION, 1, "no"),
    ] {
        let place = shown
            .view()
            .button_place(ROOM, part, at)
            .unwrap_or_else(|| panic!("{part} {at}"));
        assert_eq!(shown.press(place.center()), [(part, pressed(id))]);
        assert_eq!(
            shown.view().spot(),
            Some(Spot::Field(FILTER)),
            "a button leaves the keyboard where it is"
        );
    }
    let line = shown.line(2);
    assert_eq!(
        shown.press(line),
        [
            (NAMES, Said::Chose(Some(2))),
            (NAMES, Said::Took(2, Taken::Pressed))
        ]
    );
    let list = shown.list();
    let icon = Vec2::new(list.right() - 14.0, line.y);
    assert_eq!(shown.press(icon), [(NAMES, Said::Tool(2, 0))]);
}

#[test]
fn a_menu_opens_on_a_line_or_below_a_button_and_gives_back_what_its_entry_stands_for() {
    let mut names = Names::new(5);
    names.has_two_fields = true;
    let mut shown = Shown::new(names);
    // A right click chooses the line that the menu is about.
    let line = shown.line(2);
    let said = shown.after(InputEvent::Pointer(Pointer::mouse(
        Phase::Down,
        line,
        MouseButton::Right,
    )));
    assert_eq!(said, [(NAMES, Said::Chose(Some(2)))]);
    let id = shown.id;
    let open = |shown: &Shown| {
        shown
            .ui
            .get::<View<Names>>(id)
            .unwrap()
            .overlay_bounds(ROOM, ROOM)
    };
    assert!(open(&shown).is_some_and(|menu| menu.contains(line + Vec2::splat(8.0))));
    shown.key(Key::Down);
    shown.key(Key::Enter);
    assert_eq!(open(&shown), None);
    assert_eq!(shown.view().picked, ["name 2"]);
    assert_eq!(
        shown.view().chosen,
        Some(2),
        "the keys were those of the menu"
    );
    // The key for menus does the same, and Escape puts it away.
    let rows = |shown: &Shown| {
        let view = shown.ui.access_tree().swap_remove(0);
        let menu = view.children.into_iter().find(|node| node.role == Role::Menu)?;
        Some(menu.children.into_iter().map(|row| row.name).collect::<Vec<_>>())
    };
    assert_eq!(rows(&shown), None);
    shown.key(Key::Menu);
    assert!(open(&shown).is_some());
    assert_eq!(rows(&shown).unwrap_or_default(), ["Copy the Name"], "a screen reader finds it");
    shown.key(Key::Escape);
    assert!(open(&shown).is_none());
    // A button that the model gives one.
    let button = shown.view().button_place(ROOM, HEAD, 0).unwrap();
    shown.press(button.center());
    assert!(open(&shown).is_some_and(|menu| menu.y >= button.bottom()));
    shown.key(Key::Down);
    shown.key(Key::Enter);
    assert_eq!(
        shown.view().picked.last().map(String::as_str),
        Some("button 0")
    );
}

#[test]
fn the_view_shows_what_a_program_changed_in_the_model() {
    let mut shown = Shown::new(Names::new(5));
    shown.typed("4");
    let before = shown.view().built.get();
    shown.frame();
    // The test itself looks at the model with each `view`, which may change it, so the count is taken in between.
    let after: &View<Names> = shown.ui.get(shown.id).unwrap();
    assert!(after.built.get() <= before + 1);
    let built = after.built.get();
    shown.frame();
    let after: &View<Names> = shown.ui.get(shown.id).unwrap();
    assert_eq!(
        after.built.get(),
        built,
        "nothing is made anew while nothing changes"
    );

    let view = shown.view();
    view.show(String::new());
    view.chosen = Some(3);
    view.asks.keyboard(NAMES);
    shown.frame();
    let view: &View<Names> = shown.ui.get(shown.id).unwrap();
    let list = view.list(NAMES).unwrap();
    assert_eq!(
        (list.count(), list.chosen(), view.spot()),
        (5, Some(3), Some(Spot::List(NAMES)))
    );
}

#[test]
fn a_pasted_text_may_become_another_one() {
    let mut shown = Shown::new(Names::new(5));
    shown.after(InputEvent::Paste("two\nlines".to_owned()));
    assert_eq!(shown.view().filter, "two lines");
}

#[test]
fn the_arrow_up_brings_back_what_was_searched_for_before() {
    Recalled::Searches.restore(vec!["first".to_owned(), "second".to_owned()]);
    let mut shown = Shown::new(Names::new(5));
    shown.key(Key::Up);
    assert_eq!(shown.view().filter, "second");
    shown.key(Key::Up);
    assert_eq!(shown.view().filter, "first");
    shown.key(Key::Down);
    assert_eq!(shown.view().filter, "second");
}

/// However long the list is, only what is in sight is made.
#[test]
fn a_hundred_thousand_lines_cost_what_a_screen_of_them_costs() {
    let mut shown = Shown::new(Names::new(100_000));
    let made = Rc::clone(&shown.view().made);
    let list = shown.list();
    let in_sight = (list.height / 24.0) as usize + 2;
    assert!(
        (1..=in_sight).contains(&made.get()),
        "{} of {in_sight}",
        made.get()
    );
    let mut most = 0;
    let mut cost = |shown: &mut Shown, does: &mut dyn FnMut(&mut Shown)| {
        let before = made.get();
        does(shown);
        most = most.max(made.get() - before);
    };
    shown.key(Key::Down);
    cost(&mut shown, &mut |shown| {
        shown.key(Key::End);
    });
    assert_eq!(shown.view().chosen, Some(99_999));
    cost(&mut shown, &mut |shown| {
        shown.typed("7");
    });
    cost(&mut shown, &mut |shown| {
        shown.key(Key::Home);
    });
    for _ in 0..120 {
        cost(&mut shown, &mut Shown::frame);
    }
    assert!(
        most <= in_sight * 3,
        "{most} lines at once, {in_sight} are in sight"
    );
}

/// `cargo test --release -p horizon-ui --test all views::measure -- --ignored --nocapture`
#[test]
#[ignore = "measures, for a release build on a computer that does nothing else"]
fn measure_long_lists() {
    for many in [20_000, 100_000, 1_000_000] {
        let mut shown = Shown::new(Names::new(many));
        let list = shown.list();
        shown.after(InputEvent::moved(list.center()));
        let time = |shown: &mut Shown,
                    does: &str,
                    times: usize,
                    step: &mut dyn FnMut(&mut Shown, usize)| {
            let mut all: Vec<f64> = (0..times)
                .map(|at| {
                    let start = Instant::now();
                    step(shown, at);
                    start.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            all.sort_by(f64::total_cmp);
            println!(
                "{many:>9} lines, {does:<22} {:.3} ms, the slowest {:.3} ms",
                all[times / 2],
                all[times - 1]
            );
        };
        time(&mut shown, "a frame at rest", 300, &mut |shown, _| {
            shown.frame()
        });
        time(&mut shown, "a frame of scrolling", 300, &mut |shown, at| {
            let down = if at % 100 < 90 { -3.0 } else { 20.0 };
            shown.input.push_at(
                shown.time,
                InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, down))),
            );
            shown.frame();
        });
        time(
            &mut shown,
            "a letter in the filter",
            60,
            &mut |shown, at| {
                let event = if at % 3 == 2 {
                    InputEvent::key(Key::Backspace, true)
                } else {
                    InputEvent::Text((at % 9).to_string())
                };
                shown.input.push_at(shown.time, event);
                shown.frame();
            },
        );
    }
}

/// How many plain areas are drawn, without the letters.
fn grounds(view: &View<Names>) -> usize {
    let mut canvas = Canvas::new();
    let (theme, font) = (horizon_ui::Theme::default(), Font::ui());
    view.paint(&mut Paint {
        canvas: &mut canvas,
        font: &font,
        theme: &theme,
        bounds: ROOM,
        viewport: ROOM,
        scale: 1.0,
        focused: false,
        hovered: false,
        pressed: false,
        enabled: true,
    });
    let is_plain = |line: &&String| {
        line.starts_with("quads Quad ") && line.contains("uv: [0.0, 0.0, 0.0, 0.0]")
    };
    Canvas::render_snapshots([&canvas])[0]
        .iter()
        .filter(is_plain)
        .count()
}

/// The question stands between the words and the list, and takes its room from the list alone.
#[test]
fn a_part_that_comes_takes_its_room_from_the_list() {
    let mut shown = Shown::new(Names::new(5));
    let (before, drawn) = (shown.list(), grounds(shown.view()));
    shown.view().asks_first = true;
    shown.frame();
    let after = shown.list();
    assert!(
        after.y > before.y + 60.0 && after.bottom() == before.bottom(),
        "{before:?} {after:?}"
    );
    assert!(grounds(shown.view()) > drawn);
}

/// Words with a button, above a list.
struct Told {
    says: &'static str,
    offers: bool,
    asks: Asks,
}

impl ViewModel for Told {
    type Pick = ();

    fn build(&self, parts: &mut Parts) {
        let tools = self.offers.then(|| Tool::new("all", "Search These Files"));
        parts.words_with(COUNT, self.says, Tone::Neutral, tools.into_iter().collect());
        parts.list(NAMES, Rows::new(Rc::new(Vec::<ListLine>::new())));
    }

    fn heard(&mut self, _part: &'static str, _said: Said, _ctx: &mut EventCtx) {}

    fn asks(&mut self) -> &mut Asks {
        &mut self.asks
    }
}

/// The button follows its words, ends with everything else in the view where they come near the edge, and stands below them where
/// both have no room beside each other.
#[test]
fn a_button_stands_behind_its_words_and_never_past_the_edge() {
    let told = |says: &'static str, offers: bool, wide: f32| {
        let room = Rect::new(0.0, 0.0, wide, 400.0);
        let view = View::of(Told {
            says,
            offers,
            asks: Asks::default(),
        });
        let bar = view.place_of(room, Spot::Bar(COUNT)).expect("the button");
        let list = view.place_of(room, Spot::List(NAMES)).expect("the list");
        (bar, list.y)
    };
    let edge = |wide: f32| wide - horizon_ui::look::space::EDGE;
    let near = "1 file over 4 MB not searched";
    let (bar, one_line) = told(near, true, 342.0);
    assert_eq!(bar.right(), edge(342.0));
    let (bar, _) = told(near, true, 1200.0);
    assert!(bar.x > 100.0 && bar.right() < 500.0, "{bar:?}");
    let long = "12 files over 4 MB not searched, 3 that can't be read and 27 files without text not searched";
    let (bar, several) = told(long, true, 342.0);
    assert_eq!(bar.right(), edge(342.0));
    assert!(several > one_line, "the words go on in another line");
    let (bar, below) = told(near, true, 200.0);
    assert!(bar.x < 20.0 && bar.right() <= edge(200.0), "{bar:?}");
    assert!(below > one_line);
    let (bar, plain) = told(near, false, 342.0);
    assert!(bar.width == 0.0 && plain < one_line, "{bar:?}");
}

#[test]
fn a_view_says_its_parts_to_somebody_who_doesnt_see_them() {
    let mut names = Names::new(100_000);
    (names.has_two_fields, names.asks_first) = (true, true);
    let mut shown = Shown::new(names);
    shown.key(Key::Down);
    let all = shown.ui.access_tree();
    let [view] = &all[..] else { panic!("{all:?}") };
    assert_eq!((view.role, view.name.as_str()), (Role::Group, "Symbols"));
    let found = |role, name: &str| {
        view.find(role, name)
            .unwrap_or_else(|| panic!("{name} in {view:?}"))
    };
    found(Role::Heading, "Symbols");
    found(Role::TextInput, "Filter");
    found(Role::TextInput, "In");
    found(Role::Label, "100000 names");
    found(Role::Label, "Take all of them away?");
    found(Role::Button, "Take Away");
    // An icon is called what its help says, a switch with two letters too.
    found(Role::Button, "Read Again");
    assert_eq!(found(Role::Switch, "Match Case").is_checked, Some(false));
    let list = found(Role::Tree, "Symbols");
    assert!(
        list.is_focused && !found(Role::TextInput, "Filter").is_focused,
        "Down went into the list"
    );
    let first = &list.children[0];
    assert_eq!((first.place, first.is_selected), (Some((0, 100_000)), true));
    assert!(list.children.len() < 40, "only what is in sight");
    assert!(view.nameless().is_empty(), "{:?}", view.nameless());
}

/// A tree of its own inside another one, as the panes of a dock are.
struct Pane(Rc<RefCell<Ui>>);

impl Widget for Pane {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.0.borrow_mut().draw(ctx.canvas, 1.0);
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let mut ui = self.0.borrow_mut();
        ui.update(&InputState::default(), ctx.bounds, dt);
        if ui.needs_redraw() {
            ctx.redraw();
        }
    }
}

/// Draws until nobody asks for another frame, and says how many it took.
fn frames_until_rest(ui: &mut Ui) -> usize {
    let mut canvas = Canvas::new();
    for frame in 1..100 {
        ui.update(&InputState::default(), Rect::new(0.0, 0.0, 400.0, 400.0), 1.0 / 60.0);
        canvas.clear();
        ui.draw(&mut canvas, 1.0);
        if !asks_for_a_frame(ui) {
            return frame;
        }
    }
    panic!("it never rests");
}

fn asks_for_a_frame(ui: &Ui) -> bool {
    ui.needs_redraw() || ui.redraw_after_seconds().is_some_and(|after| after < 0.1)
}

/// A program changes a view when an answer comes, which is after the tick of the frame. Nothing else asks for the next one.
#[test]
fn a_view_that_was_changed_after_its_tick_asks_for_one_more_frame_and_then_rests() {
    let told = || View::of(Told { says: "before", offers: false, asks: Asks::default() });
    for is_inside in [false, true] {
        let mut own = Ui::new();
        let view = own.add(told());
        let inner = Rc::new(RefCell::new(own));
        let mut around = Ui::new();
        around.add(Pane(Rc::clone(&inner)));
        let rest = |around: &mut Ui| if is_inside { frames_until_rest(around) } else { frames_until_rest(&mut inner.borrow_mut()) };
        rest(&mut around);
        assert_eq!(rest(&mut around), 1, "at rest");

        inner.borrow_mut().get_mut::<View<Told>>(view).expect("the view").says = "after";
        let mut canvas = Canvas::new();
        if is_inside {
            around.draw(&mut canvas, 1.0);
            assert!(asks_for_a_frame(&around), "the tree around it hears of it");
        } else {
            inner.borrow_mut().draw(&mut canvas, 1.0);
            assert!(asks_for_a_frame(&inner.borrow()));
        }
        let frames = rest(&mut around);
        assert!(frames <= 2, "{frames} frames for one change");
        assert_eq!(inner.borrow().get::<View<Told>>(view).expect("the view").says(COUNT), "after");
    }
}
