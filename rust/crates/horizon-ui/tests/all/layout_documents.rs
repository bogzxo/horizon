//! Layouts in their own form, `layout` and `stack page { }`: read, worked out with the values of a game, and made into
//! widgets that follow those values.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use horizon_core::{Rect, Vec2};
use horizon_input::InputState;
use horizon_ui::compositor::UiFit;
use horizon_ui::controls::{Label, ProgressBar};
use horizon_ui::layout_script::{
    Design, LayoutDocument, LayoutScope, LayoutTree, LayoutView, Reading, UiLayout, is_layout_document, read,
};
use horizon_ui::{Action, Ui, WidgetId};

/// `scene.Hero.stats` with some numbers, and what has a tag.
#[derive(Default)]
struct Game {
    stats: RefCell<HashMap<&'static str, Reading>>,
    coins: usize,
}

impl Game {
    fn with(stats: &[(&'static str, Reading)]) -> Self {
        Self { stats: RefCell::new(stats.iter().cloned().collect()), coins: 3 }
    }
}

impl LayoutScope for Game {
    fn root(&self, name: &str) -> Option<Reading> {
        (name == "scene").then_some(Reading::Handle(0))
    }
    fn member(&self, of: usize, name: &str) -> Result<Reading, String> {
        match (of, name) {
            (0, "Hero" | "Ada") => Ok(Reading::Handle(1)),
            (1, "stats" | "purse") => Ok(Reading::Handle(2)),
            (2, name) => self.stats.borrow().get(name).cloned().ok_or(format!("'stats' has no '{name}'")),
            _ => Err(format!("'{name}' not found")),
        }
    }
    fn query(&self, tag: &str) -> Option<Reading> {
        Some(Reading::List(vec![Reading::Handle(9); if tag == "coin" { self.coins } else { 0 }]))
    }
    fn file(&self, path: &str) -> Result<Arc<LayoutDocument>, String> {
        assert_eq!(path, "hp.layout.hor");
        LayoutDocument::parse("layout\nprogress_bar bar { progress: scene.Hero.stats.hp / 10.0 }").map(Arc::new)
    }
}

const HUD: &str = r#"// what is shown over the game
layout
style quiet { bold, color: 0xffeeaa }
@preview { scene.Hero.stats.coins: 7 }
stack hud {
    anchor: top_left,
    direction: horizontal,
    fill: horizontal,
    size: (0, 40),
    padding: (8, 4),
    color: 0x0f1729b8,
    label title: quiet { "LEVEL 1" },
    label coins { text: $"COINS {scene.Hero.stats.coins}" },
    progress_bar hp { size: 80x12, progress: scene.Hero.stats.hp / 10.0 },
    if (scene.Hero.stats.hp < 3) label low { text: "Careful!" } else label fine { text: "Well" },
    for (word, i in ["a", "b"]) label { text: $"{i}{word}" },
    label left { text: $"{world.query(coin).length} left", if scene.Hero.stats.hp < 3 { color: 0xff0000 } else { bold } },
}
"#;

fn document(source: &str) -> LayoutDocument {
    LayoutDocument::parse(source).unwrap_or_else(|error| panic!("{error}\n{source}"))
}

fn screen(ui: &mut Ui) {
    ui.update(&InputState::default(), Rect::new(0.0, 0.0, 800.0, 450.0), 0.0);
}

fn says(ui: &Ui, id: WidgetId) -> String {
    read::<Label>(ui, id).expect("a label").text().to_owned()
}

fn texts(tree: &LayoutTree) -> Vec<String> {
    let texts = tree.root.children.iter().filter_map(|part| part.property("text"));
    texts.map(|text| text.as_str().unwrap().to_owned()).collect()
}

#[test]
fn a_layout_shows_the_values_of_the_game() {
    let game = Game::with(&[("coins", Reading::Int(12)), ("hp", Reading::Int(5))]);
    let tree = document(HUD).evaluate(&game).unwrap();
    assert_eq!(tree.problems, [""; 0]);
    assert_eq!(texts(&tree), ["LEVEL 1", "COINS 12", "Well", "0a", "1b", "3 left"]);
    // One side of an `if` counts, also where it has only values.
    let left = |tree: &LayoutTree| {
        let part = tree.root.children.last().unwrap();
        ["color", "bold"].map(|name| part.property(name).is_some())
    };
    assert_eq!(left(&tree), [false, true]);
    let mut ui = Ui::new();
    let mut view = LayoutView::build(&mut ui, tree, None).unwrap();
    screen(&mut ui);
    let coins = view.get("coins").unwrap();
    assert_eq!(says(&ui, coins), "COINS 12");
    assert_eq!(read::<ProgressBar>(&ui, view.get("hp").unwrap()).unwrap().value, 0.5);
    let place = ui.bounds(coins).unwrap();
    assert!(place.x > 8.0 && place.y < 40.0, "{place:?}");

    // Only values: the same widgets say something else.
    game.stats.borrow_mut().insert("coins", Reading::Int(13));
    view.update(&mut ui, document(HUD).evaluate(&game).unwrap()).unwrap();
    assert_eq!((view.get("coins"), says(&ui, coins).as_str()), (Some(coins), "COINS 13"));

    // Another part is there now. The others keep their widgets, so whoever types in one goes on typing.
    game.stats.borrow_mut().insert("hp", Reading::Int(2));
    let tree = document(HUD).evaluate(&game).unwrap();
    assert_eq!(left(&tree), [true, false]);
    view.update(&mut ui, tree).unwrap();
    screen(&mut ui);
    assert!(ui.is_alive(coins) && view.get("coins") == Some(coins) && view.get("fine").is_none());
    assert_eq!(says(&ui, view.get("low").unwrap()), "Careful!");
}

#[test]
fn what_is_gone_keeps_its_last_value_and_is_reported() {
    let game = Game::with(&[("coins", Reading::Int(12)), ("hp", Reading::Int(5))]);
    let hud = document(HUD);
    let mut ui = Ui::new();
    let mut view = LayoutView::build(&mut ui, hud.evaluate(&game).unwrap(), None).unwrap();
    game.stats.borrow_mut().remove("coins");
    let tree = hud.evaluate(&game).unwrap();
    assert_eq!(tree.problems, ["13:34: 'stats' has no 'coins'"]);
    view.update(&mut ui, tree).unwrap();
    assert_eq!(says(&ui, view.get("coins").unwrap()), "COINS 12");
}

#[test]
fn without_a_game_there_are_the_values_of_the_preview_and_names() {
    let nothing = |_: &str| Err(String::new());
    let tree = document(HUD).preview(&nothing).unwrap();
    assert_eq!(tree.problems, [""; 0]);
    assert_eq!(texts(&tree), ["LEVEL 1", "COINS 7", "0a", "1b", "{length} left"]);
    // The loader every host has reads this form as well.
    let mut ui = Ui::new();
    let layout = UiLayout::load(&mut ui, HUD, "hud.layout.hor").unwrap();
    assert_eq!(says(&ui, layout.get("coins").unwrap()), "COINS 7");
}

#[test]
fn a_field_that_hides_its_text_says_so_with_it() {
    let text = "layout\nstack form { textbox word { secret: true, on_changed: \"word\" }, textbox name { on_changed: \"name\" } }";
    let mut ui = Ui::new();
    let view = LayoutView::build(&mut ui, document(text).evaluate(&Game::default()).unwrap(), None).unwrap();
    let is_secret = |name| {
        let said = view.said(&ui, view.get(name).unwrap(), &Action::Changed);
        assert_eq!(said.len(), 1, "{name}");
        said[0].is_secret
    };
    assert_eq!((is_secret("word"), is_secret("name")), (true, false));
}

#[test]
fn a_layout_is_put_into_another_one() {
    let game = Game::with(&[("hp", Reading::Int(5))]);
    let source = "layout\ngroup page {\n    include life { file: \"hp.layout.hor\", size: (50, 5) },\n}";
    let tree = document(source).evaluate(&game).unwrap();
    let life = &tree.root.children[0];
    assert_eq!((life.kind.as_str(), life.name.as_deref()), ("progress_bar", Some("life")));
    assert!(life.property("size").is_some() && life.property("progress").is_some());
}

#[test]
fn numbers_are_what_they_are_in_a_script() {
    let game = Game::with(&[("narrow", Reading::F32(0.1)), ("wide", Reading::F64(0.1)), ("n", Reading::Int(7))]);
    for (value, text) in [
        ("7 / 2", "3"),
        ("scene.Hero.stats.n / 2.0", "3.5"),
        ("scene.Hero.stats.narrow * 3", "0.3"),
        ("scene.Hero.stats.wide * 3", "0.30000000000000004"),
        ("round(3.6)", "4"),
        ("clamp(12, 0, 9) + max(1, 2)", "11"),
        ("-scene.Hero.stats.n % 4", "-3"),
        ("if (1 < 2 <= 2) { \"yes\" } else { \"no\" }", "yes"),
        ("!(1 == 1.0) || 2 != 2 ? \"a\" : \"b\"", "b"),
        ("scene.Hero.stats.gone ?? 4", "4"),
        ("$\"{{{1 + 1}}}\"", "{2}"),
        ("[5, 6][1]", "6"),
        ("$menu.start", "@menu.start"),
    ] {
        let tree = document(&format!("layout\nlabel it {{ text: {value} }}")).evaluate(&game).unwrap();
        assert_eq!(tree.root.property("text").and_then(|text| text.as_str()), Some(text), "{value} {:?}", tree.problems);
    }
}

#[test]
fn mistakes_are_named_with_their_place() {
    let game = Game::with(&[("hp", Reading::Int(5))]);
    for (part, says) in [
        ("labl a { }", "2:1: Unknown layout element 'labl'. Did you mean 'label'?"),
        ("label a { txt: \"a\" }", "2:11: 'label' has no property 'txt'. Did you mean 'text'?"),
        ("label a { anchor: \"top\" }", "2:19: Write top without quotes"),
        ("label a { anchor: topp }", "Did you mean 'top'?"),
        ("label a { text: hello }", "2:17: Expected text in quotes: \"hello\""),
        ("label a { color: (1, 1, 1) }", "2:18: 'color' must be a color, 0xRRGGBB, or 0xRRGGBBAA with opacity"),
        ("label a { color: 0xfff }", "2:18: A color must have 6 digits, or 8 with alpha"),
        ("label a { parent: b }", "'label' has no property 'parent'"),
        ("button a { on click => b() }", "Event handlers aren't supported in game layouts"),
        ("label a: big { }", "2:10: Unknown style 'big'"),
        ("label a { text: print(1) }", "2:17: Unknown layout function 'print'"),
        ("label a { text: \"a\"; bold }", "Entries are separated by ',', not ';'"),
        ("label a { } label b { }", ""),
    ] {
        let source = format!("layout\n{part}");
        let error = LayoutDocument::parse(&source).and_then(|layout| layout.evaluate(&game)).unwrap_err();
        assert!(error.contains(says), "{part}: {error}");
    }
    assert!(LayoutDocument::parse("let a = compositor.stack({});").unwrap_err().contains("must start with 'layout'"));
    assert!(is_layout_document("/* a */ // b\n layout\n") && !is_layout_document("layouts"));
}

/// The layout the specification shows, so that it stays one that works.
#[test]
fn the_example_of_the_specification_works() {
    let text = include_str!("../../../../../../hidl/docs/spec/v1/games.md");
    let chapter = text.split("## Layouts").nth(1).expect("the chapter");
    let example = chapter.split("```hor").nth(1).and_then(|block| block.split("```").next()).expect("the example");
    // The line of the fence also says how the block is checked.
    let (_, example) = example.split_once('\n').expect("the text below the fence");
    for (coins, says, bold) in [(4, "4 coins", None), (0, "0 coins", Some(horizon_hidl::Value::Bool(true)))] {
        let game = Game::with(&[("coins", Reading::Int(coins))]);
        let tree = document(example.trim_start()).evaluate(&game).unwrap();
        assert_eq!(tree.problems, [""; 0]);
        assert_eq!(texts(&tree), [says]);
        assert_eq!(tree.root.children[0].property("bold"), bold.as_ref());
    }
}

#[test]
fn a_layout_says_for_which_screen_it_is_made() {
    let design = |entries: &str| {
        let source = format!("layout\n@design {{ {entries} }}\nstack page {{ }}");
        LayoutDocument::parse(&source)?.preview(&|_| Err(String::new())).map(|tree| tree.design)
    };
    let size = Vec2::new(1600.0, 900.0);
    assert_eq!(design("size: (1600, 900)"), Ok(Some(Design { size, fit: UiFit::Contain })));
    assert_eq!(design("size: 1600x900, fit: stretch"), Ok(Some(Design { size, fit: UiFit::Stretch })));
    assert_eq!(document("layout\nstack page { }").preview(&|_| Err(String::new())).unwrap().design, None);
    for wrong in ["", "fit: stretch", "size: (0, 900)", "size: (1600, 900), fit: wide"] {
        assert!(design(wrong).is_err(), "{wrong}");
    }

    let screen = Rect::new(0.0, 0.0, 3200.0, 900.0);
    let (scale, room) = Design { size, fit: UiFit::Contain }.on(screen);
    assert_eq!((scale, room), (1.0, Rect::new(800.0, 0.0, 1600.0, 900.0)));
    assert_eq!(Design { size, fit: UiFit::Stretch }.on(screen), (1.0, screen));
    let half = Rect::new(0.0, 0.0, 800.0, 450.0);
    assert_eq!(Design { size, fit: UiFit::Contain }.on(half), (0.5, Rect::new(0.0, 0.0, 1600.0, 900.0)));
}

/// A game shows code in a label with Markdown, in an editor and in a `code`. An arrow, three dots in one character, a no-break space, a
/// Chinese character and an emoji are drawn like any other sign, wherever they stand in it.
#[test]
fn code_with_characters_of_several_bytes_is_drawn() {
    let area = Rect::new(0.0, 0.0, 640.0, 900.0);
    for odd in ["\u{2192}", "\u{2026}", "\u{a0}", "\u{4ef7}", "\u{1f600}"] {
        let code = format!("let a{odd}= b {odd} c; call({odd}1.5{odd});\\n{odd}// d{odd}\\nlet e = \\\"f{odd}\\\" {odd}");
        let fences: String = ["rust", "js", "json", "hidl", "py", ""].map(|name| format!("```{name}\\n{code}\\n```\\n")).concat();
        let source = format!(
            "layout\nstack page {{\n    label words {{ markdown: true, text: \"{fences}\" }},\n    \
             code_editor writes {{ text: \"{code}\", size: (600, 90) }},\n    code shows {{ text: \"{code}\", size: (600, 90) }},\n}}"
        );
        let mut ui = Ui::new();
        let layout = UiLayout::load(&mut ui, &source, "code.layout.hor").unwrap_or_else(|error| panic!("{error}\n{source}"));
        assert!(says(&ui, layout.get("words").unwrap()).contains(odd));
        ui.update(&InputState::default(), area, 0.016);
        let mut canvas = horizon_graphics::Canvas::new();
        ui.draw(&mut canvas, 1.0);
        assert!(canvas.len() > 100, "{odd:?} is drawn");
    }
}
