//! What every program that takes its parts from `horizon_ui::look` relies on: a text that is cut keeps what there is room for, and a
//! button is pressed where the pointer is let go.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{InputEvent, InputState, MouseButton};
use horizon_syntax::{Highlighter, Language};
use horizon_ui::choices::{TabItem, TabStrip};
use horizon_ui::controls::{Button, Shape, TextBox, Tool, Toolbar};
use horizon_ui::lists::TabStripView;
use horizon_ui::look::{Icon, parts, text};
use horizon_ui::theme::Tone;
use horizon_ui::{Action, Theme, Ui, Widget, WidgetId};

const WINDOW: Rect = Rect::new(0.0, 0.0, 400.0, 100.0);

struct Shown {
    ui: Ui,
    id: WidgetId,
    input: InputState,
}

impl Shown {
    fn new(widget: impl Widget) -> Self {
        let mut ui = Ui::new();
        let size = widget.measure(&ui.font, WINDOW.size());
        let id = ui.add(widget);
        ui.style_mut(id).unwrap().size = size;
        let mut shown = Self {
            ui,
            id,
            input: InputState::default(),
        };
        shown.send(InputEvent::moved(WINDOW.max()));
        shown
    }

    fn send(&mut self, event: InputEvent) {
        self.input.push(event);
        self.ui.update(&self.input, WINDOW, 0.1);
        self.input.end_frame();
        self.ui.draw(&mut Canvas::new(), 1.0);
    }

    fn hold(&mut self, down: bool, at: Vec2) {
        self.send(InputEvent::mouse(MouseButton::Left, down, at));
    }

    fn presses(&mut self) -> usize {
        self.ui
            .drain_actions()
            .filter(|(_, action)| *action == Action::Pressed)
            .count()
    }
}

#[test]
fn a_press_that_is_let_go_beside_the_button_does_nothing() {
    let mut shown = Shown::new(Button::new("Run").with_sign(Icon::PLAY));
    let on = shown.ui.bounds(shown.id).unwrap().center();
    let beside = Vec2::new(390.0, 90.0);
    shown.hold(true, on);
    shown.send(InputEvent::moved(beside));
    shown.hold(false, beside);
    assert_eq!(shown.presses(), 0);
    shown.hold(true, on);
    shown.hold(false, on);
    assert_eq!(shown.presses(), 1);
}

#[test]
fn what_holds_behind_a_word_makes_the_button_wider_and_is_only_written_once() {
    let mut shown = Shown::new(Button::new("Problems").shaped(Shape::Word));
    let font = Font::ui();
    let wide = |shown: &Shown| shown.ui.get::<Button>(shown.id).unwrap().width(&font);
    let alone = wide(&shown);
    assert!(Button::say(&mut shown.ui, shown.id, "1", Tone::Danger));
    assert!(!Button::say(&mut shown.ui, shown.id, "1", Tone::Danger));
    assert!(wide(&shown) > alone);
}

#[test]
fn a_text_keeps_as_many_letters_as_there_is_room_for() {
    let font = Font::ui();
    let fit = |text: &str, width: f32| parts::fit(&font, text, 13.0, width).into_owned();
    assert_eq!(fit("short", 200.0), "short");
    assert_eq!(fit("short", 0.0), "");
    for text in [
        "A name that is longer than its row",
        "Größe der Überschrift über allem",
        &"word ".repeat(2_000),
    ] {
        for width in [1.0, 40.0, 90.0, 123.4] {
            let cut = fit(text, width);
            let kept = cut
                .strip_suffix('\u{2026}')
                .expect("the sign that something is missing");
            assert!(text.starts_with(kept));
            assert!(
                kept.is_empty() || font.measure(&cut, 13.0).x <= width,
                "{cut:?} in {width}"
            );
            // A blank in front of the dots is left out, so the next thing to see is the letter behind it.
            let rest = &text[kept.len()..];
            let next = rest.find(|letter: char| !letter.is_whitespace()).unwrap();
            let letter = rest[next..].chars().next().unwrap();
            let blanks = &rest[..next];
            assert!(
                font.measure(&format!("{kept}{blanks}{letter}\u{2026}"), 13.0)
                    .x
                    > width,
                "{cut:?} in {width}"
            );
        }
    }
}

#[test]
fn a_line_of_code_is_written_in_its_colors_and_ends_where_its_letters_do() {
    let font = Font::mono();
    let theme = Theme::dark();
    let code = "let größe = 12; // so";
    let found = Highlighter::new(Language::Hidl).highlight(code);
    let spans = found.line(0).expect("one line");
    let long = Rect::new(10.0, 0.0, 600.0, 20.0);
    let draw = |area: Rect| {
        let mut canvas = Canvas::new();
        let end = parts::code(&mut canvas, &font, &theme, area, code, spans, 13.0);
        let snapshots = Canvas::render_snapshots([&canvas]);
        let mut inks: Vec<_> = snapshots[0]
            .iter()
            .filter(|line| line.starts_with("quads Quad "))
            .filter_map(|line| line.split_once("start: [")?.1.split_once(']'))
            .map(|(ink, _)| ink.to_owned())
            .collect();
        inks.dedup();
        (end, inks.len())
    };
    let (end, inks) = draw(long);
    assert!((end - 10.0 - font.measure(code, 13.0).x).abs() < 0.5);
    assert!(inks > 2, "one color for all of it");
    let short = Rect {
        width: 70.0,
        ..long
    };
    let (end, _) = draw(short);
    assert!(end <= short.right() + 0.5, "it goes on past its room");
}

/// Where the letters of a drawing stand. In what order they are drawn depends on how many texts they are, so they are sorted.
fn letters(canvas: &Canvas) -> Vec<String> {
    let mut places: Vec<String> = Canvas::render_snapshots([canvas])[0]
        .iter()
        .filter(|line| line.starts_with("quads Quad "))
        .filter_map(|line| line.split_once("origin: [")?.1.split_once(']'))
        .map(|(origin, _)| origin.to_owned())
        .collect();
    places.sort_unstable();
    places
}

#[test]
fn the_colors_of_a_line_of_code_leave_its_spaces_where_they_are() {
    let (font, theme) = (Font::mono(), Theme::dark());
    for code in ["vy / this.gravity", "if (a  ==  b) { c = 1; }"] {
        let found = Highlighter::new(Language::Hidl).highlight(code);
        let mut colored = Canvas::new();
        let spans = found.line(0).expect("one line");
        parts::code(&mut colored, &font, &theme, WINDOW, code, spans, 13.0);
        let mut plain = Canvas::new();
        parts::code(&mut plain, &font, &theme, WINDOW, code, &[], 13.0);
        assert_eq!(letters(&colored), letters(&plain), "{code}");
    }
}

#[test]
fn a_field_without_a_box_can_be_as_low_as_a_line_of_text() {
    let row = Rect::new(0.0, 0.0, 200.0, 18.0);
    let [boxed, bare] =
        [TextBox::new(""), TextBox::new("").bare()].map(|field| field.content_bounds(row));
    assert_eq!((bare.y, bare.height), (0.0, 18.0));
    assert!(boxed.height < bare.height);
}

#[test]
fn a_tab_that_is_a_word_says_what_holds_and_grows_with_it() {
    let mut strip = TabStripView::from_labels(["Problems", "Output"]);
    strip.strip.set_face(horizon_ui::look::tabs::WORDS);
    let mut ui = Ui::new();
    let id = ui.add(strip);
    let wide = |ui: &Ui| {
        let strip = &ui.get::<TabStripView>(id).expect("the strip").strip;
        strip.tab_bounds(&ui.font, WINDOW, 1).x
    };
    let before = wide(&ui);
    assert!(TabStripView::say(&mut ui, id, 0, "none", Tone::Neutral));
    assert!(
        !TabStripView::say(&mut ui, id, 0, "none", Tone::Neutral),
        "that is what it says"
    );
    assert!(
        !TabStripView::say(&mut ui, id, 7, "none", Tone::Neutral),
        "there is no such tab"
    );
    let word = ui.font.measure("none", horizon_ui::look::text::NAME).x;
    assert!(wide(&ui) >= before + word);
}

#[test]
fn a_bar_has_words_that_are_only_read_and_names_of_which_one_is_chosen() {
    let bar = Toolbar::new(vec![
        Tool::words("change 1 of 3"),
        Tool::new("next", "").with_icon(Some(Icon::ARROW_DOWN)),
        Tool::choice("beside", "Side by Side", true),
        Tool::choice("unified", "Unified", false),
    ]);
    let mut shown = Shown::new(bar);
    let bounds = shown.ui.bounds(shown.id).unwrap();
    // Each is said once while the pointer is pressed all along the bar.
    let mut said: Vec<String> = Vec::new();
    let mut x = bounds.x + 1.0;
    while x < bounds.right() {
        let at = Vec2::new(x, bounds.center().y);
        shown.hold(true, at);
        shown.hold(false, at);
        said.extend(
            shown
                .ui
                .drain_actions()
                .filter_map(|(_, action)| match action {
                    Action::Custom(id) => Some(id),
                    _ => None,
                }),
        );
        x += 4.0;
    }
    said.dedup();
    assert_eq!(said, ["next", "beside", "unified"]);
}

#[test]
fn a_tab_of_a_file_has_room_for_the_word_behind_its_name() {
    let font = Font::ui();
    let wide = |note: &str| {
        let tab = TabItem::new("gate".to_owned(), "Gate.hor").with_note(note);
        let mut strip = TabStrip::new(vec![tab]);
        strip.set_face(horizon_ui::look::tabs::FILES);
        strip.measure(&font, WINDOW.size()).x
    };
    let word = font.measure("staged", horizon_ui::look::text::SIDE).x;
    assert!(
        wide("staged") >= wide("") + word,
        "{} and {}",
        wide("staged"),
        wide("")
    );
}

/// A small text beside a name, such as the folder of a file or the type of a value, isn't a pixel higher than the name.
#[test]
fn a_small_text_stands_on_the_line_of_the_name_beside_it() {
    let (font, code) = (Font::ui(), Font::mono());
    let base = |area: Rect, font: &Font, px: f32| area.center().y - font.line_height(px) * 0.5 + font.ascent(px);
    let area = Rect::new(4.0, 30.0, 200.0, 27.0);
    let name = base(area, &font, text::NAME);
    assert!((base(area, &font, text::SMALL) - name).abs() > 0.2, "each in the middle for itself, they are apart");
    for (small, px) in [(&font, text::SIDE), (&font, text::SMALL), (&code, text::SIDE)] {
        let placed = parts::level(area, (small, px), (&font, text::NAME));
        assert!((base(placed, small, px) - name).abs() < 0.01, "{px}");
        assert_eq!((placed.x, placed.width, placed.height), (area.x, area.width, area.height));
    }
}
