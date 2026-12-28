use horizon_input::{InputState, Pointer};

use super::*;
use crate::Ui;

const WIDE: f32 = 440.0;

fn card(said: &str, choices: &[&str]) -> NoticeCard {
    let choices = choices.iter().map(|choice| (*choice).to_owned()).collect();
    NoticeCard::new(Words::of(said), Icon::WARNING, Tone::Warning).with_choices(choices)
}

fn trust() -> NoticeCard {
    card(
        "It can run code\nTrust it only if",
        &["Trust and Start", "Not Now"],
    )
    .that_asks(Some(1))
}

fn places(card: &NoticeCard) -> Places {
    card.shown(false).places(&Font::ui(), WIDE)
}

#[test]
fn the_first_sentence_is_the_title() {
    let words = |said| {
        let words = Words::of(said);
        (words.title, words.reason)
    };
    let pair = |title: &str, reason: &str| (title.to_owned(), reason.to_owned());
    assert_eq!(
        words("Unsaved text is back\napp.ts, 14 lines"),
        pair("Unsaved text is back", "app.ts, 14 lines")
    );
    assert_eq!(
        words("The debugger is missing. Without it F5 only runs."),
        pair("The debugger is missing", "Without it F5 only runs.")
    );
    assert_eq!(
        words("Saved settings.hor v1. now"),
        pair("Saved settings.hor v1. now", "")
    );
    assert_eq!(words("Only one sentence."), pair("Only one sentence.", ""));
}

#[test]
fn a_choice_that_has_no_room_starts_a_row() {
    let apart = space::NEAR;
    assert_eq!(
        button_places(&[100.0, 80.0], 40.0, 300.0),
        [(40.0, 0, 100.0), (140.0 + apart, 0, 80.0)]
    );
    assert_eq!(
        button_places(&[180.0, 160.0, 50.0], 40.0, 300.0),
        [(40.0, 0, 180.0), (40.0, 1, 160.0), (200.0 + apart, 1, 50.0)]
    );
    assert_eq!(button_places(&[900.0], 40.0, 300.0), [(40.0, 0, 260.0)]);
    assert!(button_places(&[], 40.0, 300.0).is_empty());
}

#[test]
fn a_question_has_a_foot_and_what_tells_something_has_its_button_beside_the_words() {
    let tells = places(&card(
        "Unsaved text is back\napp.ts, 14 lines",
        &["Compare"],
    ));
    assert_eq!(tells.foot, 0.0);
    assert!(
        tells.choices[0].right() < WIDE && tells.cross.right() <= tells.choices[0].x,
        "{tells:?}"
    );
    let asks = places(&trust());
    assert!(
        asks.foot > 0.0
            && asks
                .choices
                .iter()
                .all(|choice| choice.y > asks.foot && choice.bottom() < asks.height)
    );
    assert_eq!(
        (asks.choices[0].height, asks.choices[0].y),
        (asks.choices[1].height, asks.choices[1].y)
    );
    // Many words make it higher and never wider.
    let long = places(&card(&"word ".repeat(200), &[]));
    assert!(
        long.title
            .iter()
            .all(|line| parts::bold().measure(line, text::NAME).x <= WIDE)
    );
    assert!(long.height > 100.0);
}

/// The bar of what is under way stands below the words and beside the button.
#[test]
fn a_bar_makes_a_card_higher_and_leaves_its_button_alone() {
    let card = card("Building the project\nhorizon-ui", &["Cancel"]);
    let plain = places(&card);
    let mut shown = card.shown(false);
    shown.progress = Some(0.4);
    let under_way = shown.places(&Font::ui(), WIDE);
    assert!(under_way.height > plain.height);
    assert!(under_way.bar.right() <= under_way.choices[0].x);
    assert!(under_way.bar.bottom() < under_way.height);
}

/// The keyboard begins at the choice that changes nothing, and the arrows go to the other.
#[test]
fn enter_presses_the_careful_choice() {
    let window = Rect::new(0.0, 0.0, 600.0, 300.0);
    let mut ui = Ui::new();
    let id = ui.add(trust());
    ui.style_mut(id).unwrap().size = Vec2::new(WIDE, 140.0);
    ui.set_focus(Some(id));
    let mut input = InputState::default();
    let mut send = |ui: &mut Ui, event: InputEvent| {
        input.push(event);
        ui.update(&input, window, 0.1);
        input.end_frame();
        ui.draw(&mut Canvas::new(), 1.0);
        ui.drain_actions()
            .filter_map(|(_, action)| Pressed::of(&action))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        send(&mut ui, InputEvent::key(Key::Enter, true)),
        [Pressed::Choice(1)]
    );
    assert_eq!(send(&mut ui, InputEvent::key(Key::Left, true)), []);
    assert_eq!(
        send(&mut ui, InputEvent::key(Key::Enter, true)),
        [Pressed::Choice(0)]
    );
    assert_eq!(
        send(&mut ui, InputEvent::key(Key::Escape, true)),
        [Pressed::Closed]
    );

    // A press that is pulled off the button is none.
    let at = {
        let card = ui.get::<NoticeCard>(id).unwrap();
        let area = ui.bounds(id).unwrap();
        card.shown(true).places(&ui.font, area.width).choices[0]
            .translate(area.min())
            .center()
    };
    let mouse = |phase, at| InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left));
    assert_eq!(send(&mut ui, mouse(Phase::Down, at)), []);
    assert_eq!(send(&mut ui, mouse(Phase::Up, at)), [Pressed::Choice(0)]);
    send(&mut ui, mouse(Phase::Down, at));
    assert_eq!(send(&mut ui, mouse(Phase::Up, Vec2::new(590.0, 290.0))), []);
}
