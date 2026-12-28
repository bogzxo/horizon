//! Which button of a dialog is where, what Enter and Escape answer, and what happens with more than there is room for.

use glam::{Vec2, vec2};
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, Modifiers, Scroll};
use horizon_ui::dialogs::{Dialog, DialogChoice, DialogOutcome};
use horizon_ui::look::Icon;
use horizon_ui::{EventCtx, Widget};

const WINDOW: Rect = Rect::new(0.0, 0.0, 1280.0, 800.0);

fn press(dialog: &mut Dialog, window: Rect, event: InputEvent) {
    let mut ctx = EventCtx::new(window, window, true, true, false, true, Font::inter());
    dialog.event(&mut ctx, &Event { time: 0.0, event, modifiers: Modifiers::default(), mouse: window.center() });
}

fn answered(mut dialog: Dialog, key: Key) -> Option<String> {
    press(&mut dialog, WINDOW, InputEvent::key(key, true));
    match dialog.outcome() {
        Some(DialogOutcome::Choice { label, .. }) => Some(label.clone()),
        Some(DialogOutcome::Cancelled) => None,
        None => panic!("{key:?} answers nothing"),
    }
}

/// The names of the buttons from the left to the right.
fn from_the_left(dialog: &Dialog, window: Rect) -> Vec<String> {
    let mut named: Vec<_> = dialog.button_rects(&Font::inter(), window).into_iter().zip(dialog.choices()).collect();
    named.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
    named.into_iter().map(|(_, choice)| choice.label.clone()).collect()
}

fn save() -> Dialog {
    Dialog::new(
        "Save 2 files before Hex closes?",
        "PlayerController.hor\nGate.hor",
        vec![DialogChoice::new("Save Both"), DialogChoice::new("Don't Save"), DialogChoice::new("Cancel")],
    )
}

fn delete() -> Dialog {
    Dialog::new(
        "Delete the branch slower-gate?",
        "2 commits are only there. They are lost with it.",
        vec![DialogChoice::new("Delete It").risky(true), DialogChoice::new("Show the Commits").aside(), DialogChoice::new("Keep It")],
    )
}

#[test]
fn the_usual_answer_is_at_the_right_and_enter_gives_it() {
    let dialog = save();
    assert_eq!(from_the_left(&dialog, WINDOW), ["Cancel", "Don't Save", "Save Both"]);
    assert_eq!(dialog.primary_button(), Some(0));
    let (card, buttons) = (dialog.card_rect(&Font::inter(), WINDOW), dialog.button_rects(&Font::inter(), WINDOW));
    assert_eq!(buttons[0].right(), card.right() - 18.0);
    assert_eq!(buttons[2].x, card.x + 18.0, "what gives up stands alone at the left");
    assert_eq!(answered(save(), Key::Enter).as_deref(), Some("Save Both"));
    assert_eq!(answered(save(), Key::Escape).as_deref(), Some("Cancel"));
}

#[test]
fn a_question_that_cannot_be_undone_has_the_careful_answer_where_enter_is() {
    let dialog = delete();
    assert_eq!(from_the_left(&dialog, WINDOW), ["Show the Commits", "Delete It", "Keep It"]);
    assert_eq!(dialog.primary_button(), None, "no button stands out");
    assert_eq!(dialog.focused_button(), 2);
    assert_eq!(answered(delete(), Key::Enter).as_deref(), Some("Keep It"));
    assert_eq!(answered(delete(), Key::Escape).as_deref(), Some("Keep It"));

    // The keys go through them as they stand there.
    let mut dialog = dialog;
    let mut seen = Vec::new();
    for key in [Key::Left, Key::Left, Key::Left, Key::Right] {
        press(&mut dialog, WINDOW, InputEvent::key(key, true));
        seen.push(dialog.choices()[dialog.focused_button()].label.clone());
    }
    assert_eq!(seen, ["Delete It", "Show the Commits", "Keep It", "Show the Commits"]);
}

#[test]
fn escape_answers_nothing_where_every_answer_changes_something() {
    let changed = || {
        Dialog::new(
            "Gate.hor changed outside of Hex",
            "",
            vec![DialogChoice::new("Take the File").risky(true), DialogChoice::new("Compare").aside(), DialogChoice::new("Keep Mine")],
        )
        .that_can_be_left()
    };
    assert_eq!(answered(changed(), Key::Escape), None);
    assert_eq!(answered(changed(), Key::Enter).as_deref(), Some("Keep Mine"));
}

#[test]
fn a_long_name_and_a_long_path_stay_inside_of_the_card() {
    let font = Font::inter();
    let path = format!("D:\\Games\\{}\\scripts\\enemies\\{}.hor", "a_folder_with_a_name_".repeat(6), "warden_of_the_gate_".repeat(5));
    let dialog = Dialog::new(format!("Open {path}?"), path.clone(), vec![DialogChoice::new("Open"), DialogChoice::new("Cancel")]).with_code(path);
    let short = Dialog::new("Open?", "x", vec![DialogChoice::new("Open"), DialogChoice::new("Cancel")]).with_code("x");
    let (long, short) = (dialog.card_rect(&font, WINDOW), short.card_rect(&font, WINDOW));
    assert_eq!(long.width, short.width, "it grows down, not to the side");
    let line = font.line_height(14.0);
    assert!(long.height > short.height + line * 6.0, "each of the three takes some lines more: {long:?} {short:?}");
}

#[test]
fn buttons_that_do_not_fit_beside_each_other_stand_below_each_other() {
    let font = Font::inter();
    let narrow = Rect::new(0.0, 0.0, 330.0, 500.0);
    let dialog = Dialog::new(
        "Run the hooks of the project?",
        "",
        vec![DialogChoice::new("Trust and Continue").risky(true), DialogChoice::new("Commit without the Project's Hooks"), DialogChoice::new("Cancel")],
    );
    let card = dialog.card_rect(&font, narrow);
    let buttons = dialog.button_rects(&font, narrow);
    assert!(narrow.contains(card.min()) && card.right() <= narrow.right());
    for button in &buttons {
        assert!(button.x >= card.x && button.right() <= card.right() && button.bottom() <= card.bottom(), "{button:?} in {card:?}");
    }
    assert!(buttons[2].bottom() <= buttons[0].y && buttons[0].bottom() <= buttons[1].y, "the usual one first: {buttons:?}");
}

#[test]
fn more_text_than_there_is_room_for_scrolls_and_the_buttons_stay() {
    let font = Font::inter();
    let window = Rect::new(0.0, 0.0, 640.0, 300.0);
    let lines = (0..60).map(|line| format!("Line {line}")).collect::<Vec<_>>().join("\n");
    let mut dialog = Dialog::new("Trust it?", lines, vec![DialogChoice::new("Trust It").risky(true), DialogChoice::new("Cancel")]);
    let card = dialog.card_rect(&font, window);
    assert!(card.y >= 0.0 && card.bottom() <= window.bottom(), "{card:?}");
    assert!(dialog.button_rects(&font, window).iter().all(|button| button.bottom() < card.bottom()));
    assert_eq!(dialog.scrolled(), 0.0);
    press(&mut dialog, window, InputEvent::Scroll(Scroll::lines(vec2(0.0, -2.0))));
    let after_the_wheel = dialog.scrolled();
    assert!(after_the_wheel > 0.0);
    press(&mut dialog, window, InputEvent::key(Key::PageDown, true));
    assert!(dialog.scrolled() > after_the_wheel);
    for _ in 0..40 {
        press(&mut dialog, window, InputEvent::key(Key::PageDown, true));
    }
    let end = dialog.scrolled();
    press(&mut dialog, window, InputEvent::key(Key::Down, true));
    assert_eq!(dialog.scrolled(), end, "not past the last line");
    assert_eq!(dialog.card_rect(&font, window), card);
    // Short ones don't scroll at all.
    let mut short = Dialog::info("Done", "Nothing to do.");
    press(&mut short, window, InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, -2.0))));
    assert_eq!(short.scrolled(), 0.0);
}

#[test]
fn a_list_of_facts_grows_until_it_scrolls_and_the_buttons_stay() {
    let font = Font::inter();
    let asks = |count: usize| {
        let facts = (0..count).map(|at| (format!("Editor \u{b7} Setting {at}"), "Off \u{2192} On".to_owned()));
        Dialog::new("Import settings?", "What isn't listed stays.", vec![DialogChoice::new("Import"), DialogChoice::new("Cancel")]).with_facts(facts)
    };
    let highs = [0, 1, 4].map(|count| asks(count).card_rect(&font, WINDOW).height);
    assert_eq!(highs[2] - highs[1], 72.0, "a line for each");
    assert!(highs[1] > highs[0] + 24.0, "and room above the first");
    let mut long = asks(200);
    let card = long.card_rect(&font, WINDOW);
    assert!(card.bottom() <= WINDOW.bottom() && long.button_rects(&font, WINDOW).iter().all(|button| button.bottom() <= card.bottom()));
    let wheel = InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, -3.0)));
    press(&mut long, WINDOW, wheel);
    assert!(long.scrolled() > 0.0);
    let node = long.access_node(WINDOW).expect("a question");
    assert_eq!(node.children.iter().filter(|child| child.value == "Off \u{2192} On").count(), 200, "all of them are said");
}

/// The name of an extension stands in a head of its own, over all the rest, and is read out too.
#[test]
fn a_question_of_an_extension_says_whose_it_is() {
    let font = Font::inter();
    let plain = Dialog::new("Name of the file", "", vec![DialogChoice::new("OK"), DialogChoice::new("Cancel")]).with_body_size(vec2(300.0, 34.0));
    let asked = plain.clone().asked_by(Icon::named("extensions").expect("the icon"), "Release Notes", "an extension");
    let [without, with] = [&plain, &asked].map(|dialog| {
        let card = dialog.card_rect(&font, WINDOW);
        (card, dialog.body_rect(&font, WINDOW).y - card.y)
    });
    assert_eq!(with.0.height - without.0.height, 40.0);
    assert_eq!(with.1 - without.1, 40.0, "the box moves down with the rest");
    let description = |dialog: &Dialog| dialog.access_node(WINDOW).expect("a dialog").description;
    assert_eq!(description(&plain), "");
    assert_eq!(description(&asked), "Release Notes, an extension.");
}
