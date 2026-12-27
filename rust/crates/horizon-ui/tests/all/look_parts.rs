//! What every program that takes its parts from `horizon_ui::look` relies on: a text that is cut keeps what there is room for, and a
//! button is pressed where the pointer is let go.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{InputEvent, InputState, MouseButton};
use horizon_syntax::{Highlighter, Language};
use horizon_ui::controls::{Button, Shape};
use horizon_ui::look::{Icon, parts};
use horizon_ui::theme::Tone;
use horizon_ui::{Action, Theme, Ui, Widget, WidgetId};

const WINDOW: Rect = Rect::new(0.0, 0.0, 400.0, 100.0);

struct Shown {
    ui: Ui,
    id: WidgetId,
    input: InputState,
}

impl Shown {
    fn new(button: Button) -> Self {
        let mut ui = Ui::new();
        let size = button.measure(&ui.font, Vec2::ZERO);
        let id = ui.add(button);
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
    let fit = |text: &str, width: f32| parts::fit(&font, text, 13.0, width);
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
