//! A page is read and used without the mouse, says everything aloud, and nothing on it lies over anything else.

use horizon_core::Color;
use horizon_input::{Modifiers, Pointer};

use super::place::{Aloud, lay};
use super::*;
use crate::accessibility::Role;
use crate::controls::Tool;

const USUAL: Rect = Rect::new(20.0, 10.0, 990.0, 505.0);
const NARROW: Rect = Rect::new(20.0, 10.0, 420.0, 300.0);
const CARD: Rect = Rect::new(20.0, 10.0, 340.0, 300.0);

/// An extension with one setting of each kind, and what a tool of a language has to say.
fn page() -> Page {
    let mut page = Page::new("todo", "TODO list", "2.0.0, comes with Hex");
    page.tools = vec![Tool::switch("on", "", true).with_tip("Running")];
    let text = Holds::Text { text: "TODO, FIXME".to_owned(), hint: String::new(), is_code: false, is_wrong: false };
    let size = Holds::Number { value: 3.0, range: [0.0, 9.0], step: 1.0, unit: Unit::NONE, has_slider: false, is_whole: true };
    let few = Holds::Choice { names: ["Left", "Right"].map(str::to_owned).to_vec(), chosen: 0 };
    let ink = Holds::Color { color: Color::rgb8(0x5A, 0xA9, 0xE6), usual: String::new(), has_opacity: false, offers: vec![Color::BLACK], title: "Of the theme".to_owned() };
    let many = Holds::Choice { names: (0..6).map(|at| format!("Way {at}")).collect(), chosen: 2 };
    page.blocks = vec![
        Block::words("Every TODO and FIXME of the file in a menu to go to, and in Problems if you want them there."),
        Block::noted("Settings", "1 of 5 differs from the default"),
        Block::Row(PageRow::new("tags", "Tags", text).helped("The words it looks for, with a comma between them. Whole words in capitals only").changed(true)),
        Block::Row(PageRow::new("problems", "In Problems", Holds::Switch(false)).helped("Shows each of them as a warning")),
        Block::Row(PageRow::new("size", "Size", size)),
        Block::Row(PageRow::new("side", "Side", few)),
        Block::Row(PageRow::new("way", "Way", many)),
        Block::Row(PageRow::new("ink", "Ink", ink)),
        Block::Row(PageRow::new("sign", "Sign", Holds::Button(Tool::opens("signs", "Person"))).with_below(vec![
            Block::Tools((0..12).map(|at| Tool::new(format!("sign {at}"), format!("{at}"))).collect()),
        ])),
        Block::section("Commands"),
        Block::Row(PageRow::new("goto", "Go to TODO...", Holds::Keys("Ctrl+Alt+T".to_owned())).with_tool(Tool::new("change", "Change..."))),
        Block::section("Tools"),
        Block::Row(PageRow::value("Runtime", "Python 3.15.2").at("C:/Python315/python.exe").with_tool(Tool::new("other", "Change..."))),
        Block::Row(PageRow::value("Debugger", "missing").in_tone(Tone::Warning).with_below(vec![
            Block::words("With debugpy, F5 stops at your breakpoints."),
            Block::Command { text: "python -m pip install debugpy".to_owned(), tools: vec![Tool::new("copy", "Copy"), Tool::new("install", "Install")] },
        ])),
        Block::Card {
            title: "Do you trust it?".to_owned(),
            tone: Tone::Warning,
            says: "It could read and change the files in the folders you have open.".to_owned(),
            path: "C:/Users/somebody/hex/extensions/line_painter".to_owned(),
            tools: vec![Tool::new("trust", "Trust and Start...")],
        },
        Block::Progress { says: "Installing".to_owned(), share: Some(0.4) },
        Block::Code { lines: vec![CodeLine::new("query(tag: tag)", Vec::new())], is_framed: true },
        Block::Tools(vec![Tool::link("tags", "tags"), Tool::link("spawn", "spawn")]),
        Block::Output("ERROR: Access is denied".to_owned()),
    ];
    page
}

struct Rig {
    details: Details,
    bounds: Rect,
}

impl Rig {
    fn new(bounds: Rect) -> Self {
        let mut details = Details::new();
        details.show(page());
        let mut rig = Self { details, bounds };
        rig.tick();
        rig
    }

    fn context(&self) -> EventCtx {
        let screen = Rect::new(0.0, 0.0, 1100.0, 700.0);
        EventCtx::new(self.bounds, screen, true, true, false, true, Font::ui())
    }

    fn tick(&mut self) {
        let mut ctx = self.context();
        self.details.tick(&mut ctx, 0.5);
    }

    /// Whether somebody took it.
    fn send(&mut self, event: InputEvent, modifiers: Modifiers, mouse: Vec2) -> bool {
        let mut ctx = self.context();
        self.details.event(&mut ctx, &Event { time: 0.0, event, modifiers, mouse });
        let is_taken = ctx.consumed();
        self.tick();
        is_taken
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) -> bool {
        self.send(InputEvent::Key { key, down: true, repeat: false }, modifiers, Vec2::ZERO)
    }

    fn click(&mut self, at: Vec2) {
        for phase in [Phase::Down, Phase::Up] {
            self.send(InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)), Modifiers::default(), at);
        }
    }

    /// Brings something into view and presses it.
    fn press(&mut self, id: &str) -> Vec<DetailsEvent> {
        let area = self.details.place_of(self.bounds, id).unwrap_or_else(|| panic!("nothing is called {id}"));
        self.details.scroll = (self.details.scroll + area.center().y - self.bounds.center().y).max(0.0);
        self.tick();
        let area = self.details.place_of(self.bounds, id).unwrap();
        self.click(area.center());
        self.details.take_events()
    }
}

#[test]
fn each_control_says_what_somebody_wants_and_changes_nothing_by_itself() {
    let mut rig = Rig::new(USUAL);
    assert_eq!(rig.press("on"), [DetailsEvent::Switched("on".to_owned(), false)]);
    assert_eq!(rig.press("problems"), [DetailsEvent::Switched("problems".to_owned(), true)]);
    assert_eq!(rig.press("change"), [DetailsEvent::Pressed("change".to_owned())]);
    assert_eq!(rig.press("install"), [DetailsEvent::Pressed("install".to_owned())]);
    assert_eq!(rig.press("trust"), [DetailsEvent::Pressed("trust".to_owned())]);
    assert_eq!(rig.press("spawn"), [DetailsEvent::Pressed("spawn".to_owned())]);
    assert_eq!(rig.press("signs"), [DetailsEvent::Pressed("signs".to_owned())]);
    assert_eq!(rig.press("sign 11"), [DetailsEvent::Pressed("sign 11".to_owned())]);
    // The page is as the program described it until it describes another one.
    assert_eq!(*rig.details.page(), page());
    assert_eq!(rig.press("problems"), [DetailsEvent::Switched("problems".to_owned(), true)]);
}

#[test]
fn a_title_stands_beside_the_image_of_its_page_and_the_rest_below_both() {
    let place = |image: Option<PageImage>| {
        let mut page = Page::new("about", "A program", "What it is for");
        page.image = image;
        page.blocks = vec![Block::Row(PageRow::value("Version", "5.0"))];
        let laid = lay(&page, &[], &Font::mono(), 560.0);
        let row = laid.aloud.iter().find_map(|said| match said {
            Aloud::Says { name, area, .. } if name == "Version" => Some(*area),
            _ => None,
        });
        let title = laid.aloud.iter().find_map(|said| match said {
            Aloud::Says { name, area, .. } if name == "A program" => Some(*area),
            _ => None,
        });
        (title.expect("a title"), row.expect("a row"))
    };
    let (plain, first) = place(None);
    let (title, row) = place(Some(PageImage { image: Image::solid(Color::WHITE), side: 84.0 }));
    assert!(title.x >= plain.x + 84.0, "{title:?} beside {plain:?}");
    assert!(title.y > plain.y, "in the middle of the image");
    assert_eq!(row.x, first.x, "a row begins at the left again");
    assert!(row.y >= plain.y + 84.0, "{row:?}");
}

#[test]
fn few_names_stand_beside_each_other_and_many_are_in_a_list() {
    let mut rig = Rig::new(USUAL);
    let side = rig.details.place_of(USUAL, "side").unwrap();
    rig.details.scroll = side.y - USUAL.y;
    rig.tick();
    let side = rig.details.place_of(USUAL, "side").unwrap();
    rig.click(Vec2::new(side.right() - 8.0, side.center().y));
    assert_eq!(rig.details.take_events(), [DetailsEvent::Chose("side".to_owned(), 1)]);
    // The one that is chosen already is nothing new.
    rig.click(Vec2::new(side.x + 8.0, side.center().y));
    assert_eq!(rig.details.take_events(), []);

    assert_eq!(rig.press("way"), []);
    assert!(rig.details.has_menu());
    assert!(rig.details.overlay_bounds(USUAL, Rect::new(0.0, 0.0, 1100.0, 700.0)).is_some());
    rig.key(Key::Down, Modifiers::default());
    rig.key(Key::Enter, Modifiers::default());
    let chose = rig.details.take_events();
    assert!(matches!(&chose[..], [DetailsEvent::Chose(row, _)] if row == "way"), "{chose:?}");
    assert!(!rig.details.has_menu());
}

#[test]
fn a_long_asset_choice_fits_its_details_row() {
    let mut page = Page::new("material", "Material", "");
    page.is_small = true;
    let names = vec!["None".to_owned(), "leather_grain_roughness_from_the_original_scan.png".to_owned()];
    page.blocks = vec![Block::Row(PageRow::new("map", "Roughness Map", Holds::Choice { names, chosen: 1 }))];
    let mut rig = Rig::new(CARD);
    rig.details.show(page);
    rig.tick();

    let field = rig.details.access_node(CARD).unwrap();
    let combo = field.find(Role::ComboBox, "Roughness Map").unwrap();
    assert!(combo.bounds.right() <= CARD.right());
    rig.click(Vec2::new(combo.bounds.right() - 8.0, combo.bounds.center().y));
    assert!(rig.details.has_menu(), "the arrow remains inside the clickable control");
}

#[test]
fn selecting_a_map_picture_opens_its_existing_file_choices() {
    let mut page = Page::new("material", "Material", "");
    page.blocks = vec![Block::PictureChoices(vec![PictureChoice {
        id: "map".into(),
        picture: PagePicture { name: "Color".into(), ..PagePicture::default() },
        caption: "Color".into(),
        names: vec!["Inherited".into(), "None".into(), "leather.png".into()],
        chosen: 1,
    }])];
    let mut rig = Rig::new(CARD);
    rig.details.show(page);
    rig.tick();

    let field = rig.details.access_node(CARD).unwrap();
    let picture = field.find(Role::Button, "Color").unwrap();
    rig.click(picture.bounds.center());
    assert!(rig.details.has_menu());
    rig.key(Key::Down, Modifiers::default());
    rig.key(Key::Enter, Modifiers::default());
    assert!(matches!(&rig.details.take_events()[..], [DetailsEvent::Chose(row, _)] if row == "map"));
}

#[test]
fn a_color_is_picked_in_a_card_beside_its_row() {
    let mut rig = Rig::new(USUAL);
    let field = rig.details.access_node(USUAL).unwrap();
    assert_eq!(field.find(Role::ComboBox, "Ink").unwrap().value, "#5AA9E6");
    assert_eq!(rig.press("ink"), []);
    assert!(rig.details.has_menu());
    // From the field with the colors to the code, which is typed over.
    for _ in 0..2 {
        rig.key(Key::Tab, Modifiers::default());
    }
    assert!(rig.details.accepts_text());
    rig.send(InputEvent::Text("#102030".to_owned()), Modifiers::default(), Vec2::ZERO);
    let events = rig.details.take_events();
    let Some(DetailsEvent::Colored(name, color)) = events.last() else { panic!("{events:?}") };
    assert_eq!((name.as_str(), crate::dialogs::color_to_hex(*color).as_str()), ("ink", "#102030"));
    rig.key(Key::Enter, Modifiers::default());
    assert_eq!(rig.details.take_events(), [DetailsEvent::Picked("ink".to_owned())]);
    assert!(!rig.details.has_menu());

    // Escape gives it back what it had.
    rig.press("ink");
    rig.key(Key::Right, Modifiers::default());
    assert!(matches!(&rig.details.take_events()[..], [DetailsEvent::Colored(..)]));
    rig.key(Key::Escape, Modifiers::default());
    let events = rig.details.take_events();
    let [DetailsEvent::Colored(name, color), DetailsEvent::Picked(_)] = &events[..] else { panic!("{events:?}") };
    assert_eq!((name.as_str(), crate::dialogs::color_to_hex(*color).as_str()), ("ink", "#5AA9E6"));
}

#[test]
fn a_color_that_is_not_set_says_so_and_its_card_begins_somewhere() {
    let mut rig = Rig::new(USUAL);
    let mut next = page();
    let usual = Holds::Color { color: Color::WHITE, usual: "as usual".to_owned(), has_opacity: false, offers: Vec::new(), title: String::new() };
    next.blocks = vec![Block::Row(PageRow::new("ink", "Ink", usual))];
    rig.details.show(next);
    rig.tick();
    let said = |rig: &Rig| rig.details.slots.last().and_then(|slot| slot.bar()).map(|bar| (bar.tools()[0].text.clone(), bar.tools()[0].swatch));
    assert_eq!(said(&rig), Some(("as usual".to_owned(), None)));
    rig.press("ink");
    assert!(rig.details.has_menu(), "the card is open");
}

#[test]
fn a_name_says_what_it_means_and_a_value_that_is_cut_says_all_of_it() {
    let long = "$\"COINS LEFT {scene.Gate.gate.left} OF {scene.Gate.gate.all} IN THIS YARD\"";
    let mut page = Page::new("part", "coins", "label");
    page.is_small = true;
    page.blocks = vec![
        Block::Row(PageRow::value("text", "").at(long).tipped("Text of the label")),
        Block::Row(PageRow::value("short", "COINS")),
    ];
    let mut details = Details::new();
    details.show(page);
    let laid = details.laid(CARD.width);
    assert_eq!(laid.tips.iter().map(|(_, tip)| &**tip).collect::<Vec<_>>(), ["Text of the label", long]);
    for (area, tip) in &laid.tips {
        assert_eq!(details.tooltip_at(CARD, CARD.min() + area.center()).as_ref(), Some(tip));
    }
    assert_eq!(details.tooltip_at(CARD, CARD.max() - Vec2::ONE), None);
}

#[test]
fn a_program_takes_the_keyboard_to_a_row() {
    let mut rig = Rig::new(CARD);
    rig.details.show(Page { is_small: true, ..page() });
    assert!(rig.details.go_to("tags") && rig.details.accepts_text());
    assert!(rig.details.go_to("spawn") && !rig.details.accepts_text());
    rig.tick();
    let place = rig.details.place_of(CARD, "spawn").unwrap();
    assert!(CARD.y <= place.y && place.bottom() <= CARD.bottom(), "it is in view: {place:?}");
    assert!(!rig.details.go_to("nothing"));
}

#[test]
fn tab_goes_through_every_control_and_brings_it_into_view() {
    let mut rig = Rig::new(NARROW);
    rig.details.focus_entered(false);
    let mut seen = vec![rig.details.at.unwrap()];
    rig.tick();
    while rig.key(Key::Tab, Modifiers::default()) {
        let at = rig.details.at.unwrap();
        let area = rig.details.on_screen(NARROW, rig.details.laid(NARROW.width).slots[at]);
        assert!(area.y >= NARROW.y && area.bottom() <= NARROW.bottom(), "{at} is at {area:?}");
        seen.push(at);
    }
    // Behind the last one Tab leaves the page.
    let all: Vec<usize> = (0..rig.details.slots.len()).collect();
    assert_eq!(seen, all);
    while rig.key(Key::Tab, Modifiers { shift: true, ..Modifiers::default() }) {
        seen.pop();
    }
    assert_eq!((seen.len(), rig.details.at), (1, Some(0)));
}

#[test]
fn what_is_typed_stays_while_the_page_is_described_again() {
    let mut rig = Rig::new(USUAL);
    rig.press("tags");
    rig.key(Key::End, Modifiers::default());
    rig.send(InputEvent::Text("X".to_owned()), Modifiers::default(), Vec2::ZERO);
    let typed = rig.details.take_events();
    assert_eq!(typed, [DetailsEvent::Typed("tags".to_owned(), "TODO, FIXMEX".to_owned())]);
    let mut next = page();
    if let Block::Row(row) = &mut next.blocks[2]
        && let Holds::Text { text, .. } = &mut row.holds
    {
        *text = "TODO, FIXMEX".to_owned();
    }
    // A row that comes in above doesn't take the keyboard from it.
    next.blocks.insert(2, Block::Row(PageRow::new("first", "First", Holds::Switch(true))));
    assert!(rig.details.show(next.clone()));
    assert!(!rig.details.show(next));
    rig.send(InputEvent::Text("Y".to_owned()), Modifiers::default(), Vec2::ZERO);
    let typed = rig.details.take_events();
    assert_eq!(typed, [DetailsEvent::Typed("tags".to_owned(), "TODO, FIXMEXY".to_owned())]);
    // Another page begins at its top, without the keyboard anywhere.
    rig.details.scroll = 40.0;
    rig.details.show(Page { id: "emmet".to_owned(), ..page() });
    assert_eq!((rig.details.scroll, rig.details.at), (0.0, None));
}

#[test]
fn a_program_hears_that_somebody_left_the_field_they_typed_in() {
    let mut rig = Rig::new(USUAL);
    let left = [DetailsEvent::Left("tags".to_owned())];
    assert!(rig.details.go_to("tags"));
    rig.key(Key::Tab, Modifiers::default());
    assert_eq!(rig.details.take_events(), Vec::new(), "nothing was typed");

    assert!(rig.details.go_to("tags"));
    rig.send(InputEvent::Text("!".to_owned()), Modifiers::default(), Vec2::ZERO);
    assert!(matches!(rig.details.take_events().as_slice(), [DetailsEvent::Typed(row, _)] if row == "tags"));
    rig.key(Key::Tab, Modifiers::default());
    assert_eq!(rig.details.take_events(), left);
    rig.tick();
    assert_eq!(rig.details.take_events(), Vec::new(), "it is said once");

    // The keyboard goes to another part of the window.
    assert!(rig.details.go_to("tags"));
    rig.send(InputEvent::Text("?".to_owned()), Modifiers::default(), Vec2::ZERO);
    rig.details.take_events();
    let mut ctx = rig.context();
    ctx.focused = false;
    rig.details.tick(&mut ctx, 0.1);
    assert_eq!(rig.details.take_events(), left);
}

#[test]
fn nothing_lies_over_anything_else_in_a_narrow_window_either() {
    for (bounds, is_small) in [(USUAL, false), (NARROW, false), (CARD, true)] {
        let mut rig = Rig::new(bounds);
        rig.details.show(Page { is_small, ..page() });
        let laid = rig.details.laid(bounds.width);
        for (at, one) in laid.slots.iter().enumerate() {
            assert!(one.x >= 0.0 && one.right() <= bounds.width, "{} is at {one:?}", rig.details.slots[at].key);
            for (other, two) in laid.slots.iter().enumerate().skip(at + 1) {
                assert!(!one.intersects(*two), "{} and {} in {}", rig.details.slots[at].key, rig.details.slots[other].key, bounds.width);
            }
        }
        for item in &laid.items {
            let place::Item::Words { said, at, px, letters, .. } = item else { continue };
            let font = match letters {
                place::Letters::Usual => Font::ui(),
                place::Letters::Bold => crate::look::parts::bold().clone(),
                place::Letters::Code => Font::mono(),
            };
            let words = Rect::new(at.x, at.y, font.measure(said, *px).x, font.line_height(*px) - 2.0);
            assert!(words.right() <= bounds.width, "{said}");
            for (at, slot) in laid.slots.iter().enumerate() {
                assert!(!words.intersects(*slot), "{said} and {} in {}", rig.details.slots[at].key, bounds.width);
            }
        }
        assert!(laid.high > bounds.height);
    }
}

#[test]
fn a_screen_reader_hears_the_page_from_the_top_with_every_control_called_like_its_row() {
    let rig = Rig::new(USUAL);
    let all = rig.details.access_node(USUAL).unwrap();
    assert_eq!(all.nameless(), Vec::<&AccessNode>::new());
    assert_eq!((all.children[0].role, all.children[0].name.as_str()), (Role::Heading, "TODO list"));
    let field = all.find(Role::TextInput, "Tags").expect("the field");
    assert_eq!(field.value, "TODO, FIXME");
    assert_eq!(all.find(Role::Switch, "In Problems").unwrap().is_checked, Some(false));
    assert_eq!(all.find(Role::Switch, "Running").unwrap().is_checked, Some(true));
    assert_eq!(all.find(Role::ComboBox, "Way").unwrap().value, "Way 2");
    assert_eq!(all.find(Role::Group, "Side").unwrap().children.len(), 2);
    let missing = all.find(Role::Row, "Debugger").unwrap();
    assert_eq!(missing.value, "missing");
    assert_eq!(all.find(Role::Row, "Go to TODO...").unwrap().keys, "Ctrl+Alt+T");
    assert_eq!(all.find(Role::ProgressIndicator, "Installing").unwrap().value, "40 %");
    let order: Vec<_> = all.children.iter().map(|part| part.name.as_str()).collect();
    let at = |name: &str| order.iter().position(|part| *part == name).unwrap();
    assert!(at("Tags") < at("In Problems") && at("Debugger") < at("Copy") && at("Copy") < at("Do you trust it?"), "{order:?}");
}

#[test]
fn a_part_folds_with_the_mouse_and_the_arrow_keys_and_says_so() {
    let show = |rig: &mut Rig, is_open: bool| {
        let mut page = Page::new("part", "coins", "label");
        page.is_small = true;
        page.blocks = vec![Block::Fold { id: "place".to_owned(), title: "Place".to_owned(), note: "24, -24".to_owned(), is_open }];
        if is_open {
            let text = Holds::Text { text: "24, -24".to_owned(), hint: String::new(), is_code: true, is_wrong: false };
            page.blocks.push(Block::Row(PageRow::new("pos", "Position", text)));
        }
        page.blocks.push(Block::Fold { id: "motion".to_owned(), title: "Motion".to_owned(), note: String::new(), is_open: false });
        rig.details.show(page);
        rig.tick();
    };
    let mut rig = Rig::new(CARD);
    show(&mut rig, false);
    let place_of = |rig: &Rig, id: &str| rig.details.place_of(rig.bounds, id).expect("the head of a part");
    let closed = place_of(&rig, "motion");
    let pressed = [DetailsEvent::Pressed("place".to_owned())];
    assert_eq!(rig.press("place"), pressed);

    show(&mut rig, true);
    assert!(place_of(&rig, "motion").y > closed.y, "what is in it stands below it");
    let said = rig.details.said_aloud(rig.bounds);
    let head = said.find(Role::Button, "Place").expect("the head");
    assert_eq!((head.is_expanded, head.description.as_str()), (Some(true), "24, -24"));

    assert!(rig.details.go_to("place"));
    assert!(!rig.key(Key::Right, Modifiers::default()), "it is open already");
    assert!(rig.key(Key::Left, Modifiers::default()));
    assert!(rig.key(Key::Enter, Modifiers::default()));
    assert_eq!(rig.details.take_events(), [pressed.clone(), pressed].concat());
}

#[test]
fn a_thumbnail_keeps_its_place_and_its_words_until_it_is_there() {
    let image = Image::from_rgba(40, 20, vec![255; 40 * 20 * 4], horizon_graphics::Filter::Linear).unwrap();
    let mut highs = vec![];
    for image in [None, Some(image)] {
        let is_there = image.is_some();
        let mut page = Page::new("coat", "Coat", "clothes/coat.garment.hor");
        let picture = PagePicture { image, high: 160.0, name: "Outer".to_owned(), says: "Covers torso, arms".to_owned() };
        assert_eq!(picture, picture.clone());
        page.blocks = vec![Block::Picture(picture)];
        let mut rig = Rig::new(CARD);
        rig.details.show(page);
        rig.tick();
        let laid = rig.details.laid(CARD.width);
        let ground = laid.items.iter().find_map(|item| if let place::Item::Card(area) = item { Some(*area) } else { None }).expect("its ground");
        let images: Vec<_> = laid.items.iter().filter_map(|item| if let place::Item::Image(_, area) = item { Some(*area) } else { None }).collect();
        assert_eq!(images.len(), usize::from(is_there));
        for area in images {
            assert!(ground.contains(area.min()) && ground.contains(area.max()) && (area.width / area.height - 2.0).abs() < 0.01, "{area:?}");
        }
        assert!(rig.details.access_node(CARD).unwrap().find(Role::Image, "Outer").is_some());
        highs.push((ground.height, laid.high));
    }
    assert_eq!(highs[0], highs[1]);
}
