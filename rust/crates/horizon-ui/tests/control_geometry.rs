//! Geometry and pointer contracts of the controls, ported from the C# checks that measure them:
//! `Horizon.Testing/Checks/UIPartsCheck.cs` ("textbox: the button is in the box..." and "dialog: it has a body
//! between its text and its buttons...") and the selection part of `UITextCheck.cs`. Every pointer and key here
//! goes through [`Ui::update`], the way a window delivers it: hit testing, focus, capture and the enabled state of
//! the real runtime, no widget called by hand.

use glam::{Vec2, vec2};
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{InputEvent, InputState, Key, Modifiers, MouseButton};
use horizon_layout::Style;
use horizon_ui::controls::{Button, Label, TextBox, parse_origin};
use horizon_ui::dialogs::{Dialog, DialogChoice};
use horizon_ui::{Action, Appearance, Ui, Widget, WidgetId};

const SCREEN: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);
const DT: f32 = 1.0 / 60.0;

/// A UI with one widget of a given size at the top left, laid out once.
struct Rig {
    ui: Ui,
    input: InputState,
    id: WidgetId,
    time: f64,
}

impl Rig {
    fn new(widget: impl horizon_ui::Widget, size: Vec2) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(widget);
        ui.set_style(
            id,
            Style {
                size,
                ..Default::default()
            },
        );
        let input = InputState::default();
        ui.update(&input, SCREEN, DT);
        Self {
            ui,
            input,
            id,
            time: 0.0,
        }
    }

    fn bounds(&self) -> Rect {
        self.ui.bounds(self.id).expect("laid out")
    }

    fn step(&mut self, event: InputEvent) {
        self.input.end_frame();
        self.time += 0.02;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, SCREEN, DT);
    }

    fn move_to(&mut self, at: Vec2) {
        self.step(InputEvent::moved(at));
    }

    fn press(&mut self, at: Vec2) {
        self.move_to(at);
        self.step(InputEvent::mouse(MouseButton::Left, true, at));
    }

    fn release(&mut self, at: Vec2) {
        self.step(InputEvent::mouse(MouseButton::Left, false, at));
    }

    fn click(&mut self, at: Vec2) {
        self.press(at);
        self.release(at);
    }

    fn actions(&mut self) -> Vec<Action> {
        self.ui.drain_actions().map(|(_, action)| action).collect()
    }

    fn type_text(&mut self, text: &str) {
        self.step(InputEvent::Text(text.to_owned()));
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.input.end_frame();
        self.time += 0.02;
        self.input
            .push_at(self.time, InputEvent::Modifiers(modifiers));
        self.input.push_at(self.time, InputEvent::key(key, true));
        self.ui.update(&self.input, SCREEN, DT);
        // The hand lets go of Ctrl before it types: text typed with it held is a shortcut, not text
        self.input.end_frame();
        self.time += 0.02;
        self.input
            .push_at(self.time, InputEvent::Modifiers(Modifiers::default()));
        self.ui.update(&self.input, SCREEN, DT);
    }

    fn text_box(&self) -> &TextBox {
        self.ui.get::<TextBox>(self.id).expect("text box")
    }
}

/// The modifier the platform copies and selects all with.
fn primary() -> Modifiers {
    Modifiers {
        control: !cfg!(target_os = "macos"),
        super_key: cfg!(target_os = "macos"),
        ..Default::default()
    }
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1.0e-3
}

#[test]
fn the_button_is_in_the_box_on_the_left_unless_told_otherwise() {
    // C# "textbox: the button is in the box, on the left unless told otherwise"
    let font = Font::mono();
    let _ = &font;
    let mut field = TextBox::new("button").with_button("...");
    assert!(field.has_button());
    let bounds = Rect::new(60.0, 100.0, 360.0, 44.0);
    let button = field.button_bounds(bounds);
    assert!(button.x >= bounds.x);
    assert!(button.right() < bounds.center().x);
    assert!(
        near(button.width, bounds.height),
        "as wide as the box is tall"
    );
    assert!(near(button.height, bounds.height));

    field.set_button_on_right(true);
    let right = field.button_bounds(bounds);
    assert!(
        right.x > bounds.center().x,
        "told to, the button is on the right"
    );
    assert!(near(right.right(), bounds.right()));

    // "button_width" is the width, though never more than half of the box
    field.set_button_width(80.0);
    assert!(near(field.button_bounds(bounds).width, 80.0));
    field.set_button_width(1000.0);
    assert!(near(field.button_bounds(bounds).width, bounds.width * 0.5));

    // No label is no button, and nothing is where it was
    field.set_button("");
    assert!(!field.has_button());
    assert_eq!(field.button_bounds(bounds), Rect::ZERO);
}

#[test]
fn the_text_has_what_the_button_leaves() {
    let plain = TextBox::new("text");
    let mut field = TextBox::new("text").with_button("...");
    let bounds = Rect::new(0.0, 0.0, 360.0, 44.0);
    let whole = plain.content_bounds(bounds);
    let beside = field.content_bounds(bounds);
    let button = field.button_bounds(bounds);
    assert!(
        beside.x >= button.right() + 4.0 - 1.0e-3,
        "after the button on the left"
    );
    assert!(near(beside.right(), whole.right()));
    field.set_button_on_right(true);
    let beside = field.content_bounds(bounds);
    assert!(near(beside.x, whole.x));
    assert!(beside.right() <= field.button_bounds(bounds).x - 4.0 + 1.0e-3);
}

#[test]
fn a_press_on_the_button_presses_it_and_does_not_start_typing() {
    // C# "textbox: a click on it presses it and doesn't start typing" / "a click on the rest is for typing"
    let mut rig = Rig::new(TextBox::new("button").with_button("..."), vec2(360.0, 44.0));
    let bounds = rig.bounds();
    let button = rig.text_box().button_bounds(bounds);
    let caret = rig.text_box().caret();

    rig.move_to(button.center());
    assert!(
        rig.text_box().button_hovered(),
        "the pointer is over the button"
    );
    assert!(!rig.text_box().button_pressed());

    rig.press(button.center());
    assert!(rig.text_box().button_pressed(), "pressed while it is down");
    let actions = rig.actions();
    assert_eq!(
        actions
            .iter()
            .filter(|a| matches!(a, Action::Pressed))
            .count(),
        1,
        "it does what it does when the press is made, once"
    );
    assert_eq!(rig.text_box().caret(), caret, "the press moved no caret");
    assert!(rig.text_box().selection().is_none());

    rig.release(button.center());
    assert!(!rig.text_box().button_pressed());
    assert!(
        !rig.actions().iter().any(|a| matches!(a, Action::Pressed)),
        "and the release is not another press"
    );

    // The rest of the box is for typing
    let text_at = vec2(bounds.x + bounds.width * 0.7, bounds.center().y);
    rig.click(text_at);
    assert!(!rig.actions().iter().any(|a| matches!(a, Action::Pressed)));
    assert_eq!(rig.ui.focused(), Some(rig.id));
}

#[test]
fn a_press_that_began_on_the_button_is_the_buttons_till_it_is_let_go() {
    let mut rig = Rig::new(
        TextBox::new("some text here").with_button("..."),
        vec2(360.0, 44.0),
    );
    let bounds = rig.bounds();
    let button = rig.text_box().button_bounds(bounds);
    rig.press(button.center());
    let _ = rig.actions();
    // Dragged away over the text, nothing is selected
    rig.move_to(vec2(bounds.x + 200.0, bounds.center().y));
    assert!(
        !rig.text_box().button_hovered(),
        "the pointer left the button"
    );
    assert!(rig.text_box().selection().is_none());
    rig.release(vec2(bounds.x + 200.0, bounds.center().y));
    assert!(!rig.text_box().button_pressed());
    assert!(!rig.actions().iter().any(|a| matches!(a, Action::Pressed)));
}

#[test]
fn a_disabled_box_has_a_dead_button() {
    let mut field = TextBox::new("button").with_button("...");
    field.enabled = false;
    let mut rig = Rig::new(field, vec2(360.0, 44.0));
    let bounds = rig.bounds();
    let button = rig.text_box().button_bounds(bounds);
    rig.click(button.center());
    assert!(rig.actions().is_empty());
    assert!(!rig.text_box().button_pressed());
}

#[test]
fn the_box_is_as_wide_again_as_its_button() {
    let font = Font::mono();
    let plain = TextBox::new("button");
    let with = TextBox::new("button").with_button("...");
    let a = horizon_ui::Widget::measure(&plain, &font, vec2(800.0, 600.0));
    let b = horizon_ui::Widget::measure(&with, &font, vec2(800.0, 600.0));
    let gap = 4.0;
    assert!(
        near(b.x - a.x, b.y + gap),
        "a button as wide as the box is tall and a small gap to the text"
    );
    assert!(near(a.y, b.y));
}

#[test]
fn text_scale_makes_the_box_taller_and_max_length_counts_utf16_units() {
    let font = Font::mono();
    let mut field = TextBox::new("");
    let small = horizon_ui::Widget::measure(&field, &font, vec2(800.0, 600.0));
    field.set_text_scale(2.0);
    let big = horizon_ui::Widget::measure(&field, &font, vec2(800.0, 600.0));
    assert!(big.y > small.y);

    let mut rig = Rig::new(TextBox::new(""), vec2(240.0, 36.0));
    rig.ui
        .get_mut::<TextBox>(rig.id)
        .expect("text box")
        .set_max_length(3);
    rig.click(rig.bounds().center());
    // A surrogate pair is two units in C#, so one such character and one letter fit in three, not two such
    rig.type_text("\u{1F600}a");
    assert_eq!(rig.text_box().text(), "\u{1F600}a");
    rig.type_text("\u{1F600}");
    assert_eq!(rig.text_box().text(), "\u{1F600}a", "no room for another");
    rig.type_text("b");
    assert_eq!(rig.text_box().text(), "\u{1F600}a", "full is full");
}

#[test]
fn undo_takes_back_typing_and_a_selection_replaces() {
    let mut rig = Rig::new(TextBox::new("hello"), vec2(240.0, 36.0));
    let center = rig.bounds().center();
    rig.click(center);
    let all = primary();
    rig.key(Key::A, all);
    rig.type_text("x");
    assert_eq!(
        rig.text_box().text(),
        "x",
        "typing over a selection replaces it"
    );
    rig.key(Key::Z, all);
    assert_eq!(rig.text_box().text(), "hello", "and undo gives it back");
}

#[test]
fn a_double_click_in_a_box_picks_the_word_and_a_drag_goes_by_words() {
    // C# TextBox.OnPointerDown / OnPointerDrag: a second press at the same place soon after is the word there
    let mut rig = Rig::new(TextBox::new("hello big world"), vec2(300.0, 36.0));
    let bounds = rig.bounds();
    let at = vec2(bounds.x + 14.0, bounds.center().y);
    rig.click(at);
    rig.click(at);
    assert_eq!(
        rig.text_box().selection(),
        Some((0, 5)),
        "the word under the pointer"
    );
    // A press, then the drag into the next word takes it whole
    rig.click(at);
    rig.press(at);
    rig.move_to(vec2(bounds.right() - 20.0, bounds.center().y));
    let (start, end) = rig.text_box().selection().expect("a selection");
    assert_eq!(start, 0);
    assert!(
        end > 5,
        "the word it started on stays in, the ones dragged over are whole"
    );
    rig.release(vec2(bounds.right() - 20.0, bounds.center().y));
}

#[test]
fn align_names_are_the_origins_of_a_layout() {
    use horizon_core::Origin;
    assert_eq!(parse_origin("center"), Some(Origin::Center));
    assert_eq!(parse_origin("Top_Left"), Some(Origin::TopLeft));
    assert_eq!(parse_origin("bottom-right"), Some(Origin::BottomRight));
    assert_eq!(parse_origin("sideways"), None);
    let mut button = Button::new("Go");
    assert!(button.set_align("left").is_ok());
    assert_eq!(button.align(), Origin::Left);
    assert!(button.set_align("sideways").is_err());
    assert_eq!(
        button.align(),
        Origin::Left,
        "a word that is no origin changes nothing"
    );
}

#[test]
fn a_dialog_has_a_body_between_its_text_and_its_buttons() {
    // C# "dialog: it has a body between its text and its buttons, for whatever there is to set"
    let font = Font::mono();
    let without = Dialog::new(
        "Settings",
        "",
        vec![horizon_ui::dialogs::DialogChoice::new("Done")],
    );
    let with = Dialog::new(
        "Settings",
        "A line of text.",
        vec![horizon_ui::dialogs::DialogChoice::new("Done")],
    )
    .with_body_size(vec2(300.0, 90.0));
    assert_eq!(
        without.body_rect(&font, SCREEN),
        Rect::ZERO,
        "none until asked for"
    );

    let card = with.card_rect(&font, SCREEN);
    let body = with.body_rect(&font, SCREEN);
    let buttons = with.button_rects(&font, SCREEN);
    assert!(near(body.width, 300.0) && near(body.height, 90.0));
    assert!(card.contains(body.min()) && card.contains(body.max() - Vec2::splat(0.01)));
    assert!(body.bottom() <= buttons[0].y, "over the buttons");
    assert!(body.y > card.y, "under the heading and the text");

    // The card is as much taller as the body and the gap before the next row
    let taller = Dialog::new(
        "Settings",
        "A line of text.",
        vec![horizon_ui::dialogs::DialogChoice::new("Done")],
    );
    let grown = card.height - taller.card_rect(&font, SCREEN).height;
    assert!(grown > 90.0 && grown < 90.0 + 40.0);
}

#[test]
fn a_label_selects_by_word_and_line_and_copies() {
    // C# Label.Selection: a double click is the word, a triple click the line, ctrl+c copies it
    let mut rig = Rig::new(
        Label::new("alpha beta\ngamma delta").selectable(),
        vec2(200.0, 40.0),
    );
    let bounds = rig.bounds();
    let font = Font::mono();
    let label = rig.ui.get::<Label>(rig.id).expect("label");
    let beta = label.hit_test_char(&font, bounds, bounds.min() + vec2(7.0 * 8.0, 6.0));
    assert!(beta <= label.plain_text().len());
    let (start, end) = label.word_range_at(beta);
    assert_eq!(
        &label.plain_text()[start..end],
        label.plain_text()[start..end].trim()
    );

    let at = bounds.min() + vec2(2.0, 4.0);
    rig.click(at);
    rig.click(at);
    let picked = rig.ui.get::<Label>(rig.id).expect("label").selected_text();
    assert_eq!(picked, "alpha", "a double click is the word");
    rig.click(at);
    assert_eq!(
        rig.ui.get::<Label>(rig.id).expect("label").selected_text(),
        "alpha beta",
        "three clicks on it are the line"
    );
    rig.key(Key::C, primary());
    assert_eq!(rig.ui.take_clipboard().as_deref(), Some("alpha beta"));
    rig.key(Key::Escape, Modifiers::default());
    assert!(!rig.ui.get::<Label>(rig.id).expect("label").has_selection());
}

#[test]
fn a_press_on_the_button_lets_go_of_the_keyboard_and_keeps_the_selection() {
    // The press focuses the box before the box sees it, and the button is not typing: the box lets the keyboard
    // go (EventCtx::blur), once the press is done, with what was selected still selected
    let mut rig = Rig::new(
        TextBox::new("hello world").with_button("..."),
        vec2(360.0, 44.0),
    );
    let bounds = rig.bounds();
    let button = rig.text_box().button_bounds(bounds);
    let at_end = vec2(bounds.x + bounds.width * 0.7, bounds.center().y);
    let near_start = vec2(bounds.x + 70.0, bounds.center().y);

    rig.click(at_end);
    assert_eq!(rig.ui.focused(), Some(rig.id), "typing in the box");
    rig.key(Key::A, primary());
    let selection = rig.text_box().selection();
    assert_eq!(selection, Some((0, 11)));
    let _ = rig.actions();

    rig.press(button.center());
    assert_eq!(
        rig.actions()
            .iter()
            .filter(|a| matches!(a, Action::Pressed))
            .count(),
        1,
        "one press"
    );
    assert_eq!(rig.ui.focused(), None, "and the keyboard is let go");
    assert_eq!(rig.text_box().selection(), selection, "the selection stays");
    rig.release(button.center());
    assert_eq!(rig.ui.focused(), None, "the release does not give it back");
    assert!(!rig.actions().iter().any(|a| matches!(a, Action::Pressed)));

    // An input method in the middle of a composition has it cancelled, and the text is what it was
    rig.click(near_start);
    assert_eq!(
        rig.ui.focused(),
        Some(rig.id),
        "a press in the text is typing"
    );
    rig.step(InputEvent::Composition {
        text: "ab".to_owned(),
        cursor: None,
    });
    assert!(rig.text_box().has_composition());
    rig.press(button.center());
    assert!(
        !rig.text_box().has_composition(),
        "cancelled, not committed"
    );
    assert_eq!(rig.text_box().text(), "hello world");
    assert_eq!(rig.ui.focused(), None);
    rig.release(button.center());

    // And the box takes the keyboard back from a press in its text
    rig.click(near_start);
    assert_eq!(rig.ui.focused(), Some(rig.id));
}

/// Whether motion is reduced is the process's (the tween policy), so the tests that look at a dialog moving take
/// turns, each with motion as it is by default.
static MOTION: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Motion {
    _turn: std::sync::MutexGuard<'static, ()>,
}

impl Motion {
    fn take() -> Self {
        let turn = MOTION.lock().unwrap_or_else(|e| e.into_inner());
        horizon_tween::MotionPolicy::set_reduced_motion(false);
        Self { _turn: turn }
    }
}

impl Drop for Motion {
    fn drop(&mut self) {
        horizon_tween::MotionPolicy::set_reduced_motion(false);
    }
}

/// A box that has the keyboard, and a modal dialog put up over it.
struct Stage {
    ui: Ui,
    input: InputState,
    time: f64,
    field: WidgetId,
    dialog: WidgetId,
    body: Option<WidgetId>,
}

impl Stage {
    fn new(dialog: Dialog, body: bool, reduced: bool) -> Self {
        let mut ui = Ui::new();
        ui.set_appearance(Appearance {
            reduce_motion: reduced,
            ..Default::default()
        });
        let field = ui.add(TextBox::new("note"));
        ui.set_style(
            field,
            Style {
                size: vec2(300.0, 40.0),
                ..Default::default()
            },
        );
        let input = InputState::default();
        ui.update(&input, SCREEN, DT);
        ui.set_keyboard_focus(Some(field));
        assert_eq!(ui.focused(), Some(field));
        let dialog = ui.add(dialog);
        let body = body.then(|| {
            let body = ui.add_child(dialog, TextBox::new(""));
            ui.set_style(
                body,
                Style {
                    size: vec2(200.0, 30.0),
                    ..Default::default()
                },
            );
            ui.get_mut::<Dialog>(dialog)
                .expect("dialog")
                .set_body_tab_stops(true);
            body
        });
        ui.set_modal(dialog, true);
        let mut stage = Self {
            ui,
            input,
            time: 0.0,
            field,
            dialog,
            body,
        };
        stage.frame();
        stage
    }

    fn frame(&mut self) {
        self.input.end_frame();
        self.time += f64::from(DT);
        self.ui.update(&self.input, SCREEN, DT);
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.input.end_frame();
        self.time += 0.02;
        self.input
            .push_at(self.time, InputEvent::Modifiers(modifiers));
        self.input.push_at(self.time, InputEvent::key(key, true));
        self.ui.update(&self.input, SCREEN, DT);
    }

    fn tab(&mut self, back: bool) {
        self.key(
            Key::Tab,
            Modifiers {
                shift: back,
                ..Default::default()
            },
        );
        // The dialog takes the keyboard it is given at its next look after it
        self.frame();
    }

    fn dialog(&self) -> &Dialog {
        self.ui.get::<Dialog>(self.dialog).expect("dialog")
    }

    fn actions(&mut self) -> Vec<Action> {
        self.ui.drain_actions().map(|(_, action)| action).collect()
    }

    fn settle(&mut self) {
        for _ in 0..600 {
            if !self.dialog().is_animating() {
                return;
            }
            self.frame();
        }
        panic!("the dialog never came to rest");
    }
}

fn closed(actions: &[Action]) -> bool {
    actions
        .iter()
        .any(|a| matches!(a, Action::Custom(name) if name == "dialog.closed"))
}

#[test]
fn a_dialog_traps_tab_in_its_buttons_and_gives_the_keyboard_back_when_it_is_gone() {
    let _motion = Motion::take();
    let font = Font::mono();
    let mut stage = Stage::new(
        Dialog::new(
            "Save?",
            "Notes",
            vec![
                DialogChoice::new("Save"),
                DialogChoice::new("Discard"),
                DialogChoice::new("Cancel"),
            ],
        ),
        false,
        false,
    );
    assert_eq!(
        stage.ui.focused(),
        Some(stage.dialog),
        "a modal dialog takes the keyboard"
    );
    assert!(
        stage.dialog().is_animating(),
        "and comes in on its way, not at once"
    );
    let resting = (
        stage.dialog().card_rect(&font, SCREEN),
        stage.dialog().button_rects(&font, SCREEN),
    );
    stage.settle();
    assert_eq!(
        (
            stage.dialog().card_rect(&font, SCREEN),
            stage.dialog().button_rects(&font, SCREEN)
        ),
        resting,
        "what the pointer hits is where the card rests, moving or not"
    );
    assert_eq!(stage.dialog().focused_button(), 0, "the default button");

    // Tab walks the buttons from the right, the last choice the leftmost, and goes round: the box behind the
    // dialog is never reached
    let mut seen = Vec::new();
    for _ in 0..4 {
        stage.tab(false);
        assert_eq!(stage.ui.focused(), Some(stage.dialog), "the keyboard stays");
        seen.push(stage.dialog().focused_button());
    }
    assert_eq!(seen, [2, 1, 0, 2]);
    seen.clear();
    for _ in 0..3 {
        stage.tab(true);
        assert_eq!(stage.ui.focused(), Some(stage.dialog));
        seen.push(stage.dialog().focused_button());
    }
    assert_eq!(seen, [0, 1, 2]);

    // Picking one: the dialog is on its way out, painted and taking nothing, its places where they were
    stage.tab(false);
    let _ = stage.actions();
    stage.key(Key::Enter, Modifiers::default());
    let first = stage.actions();
    assert!(!stage.dialog().is_open());
    assert!(stage.dialog().is_closing() && stage.dialog().is_animating());
    assert!(!stage.dialog().hit_test_visible());
    assert!(!closed(&first), "not gone yet");
    assert_eq!(stage.dialog().card_rect(&font, SCREEN), resting.0);
    assert_eq!(stage.dialog().button_rects(&font, SCREEN), resting.1);

    let mut gone = false;
    for _ in 0..600 {
        stage.frame();
        if closed(&stage.actions()) {
            gone = true;
            break;
        }
    }
    assert!(gone, "it says it is gone, once it is");
    assert!(!stage.dialog().is_closing() && !stage.dialog().is_animating());

    // The host takes the dialog down, and the keyboard goes back to the box that had it
    stage.ui.set_modal(stage.dialog, false);
    stage.frame();
    assert_eq!(stage.ui.focused(), Some(stage.field));
}

#[test]
fn tab_leaves_the_buttons_for_the_body_of_a_dialog_and_comes_back_at_the_end_it_went_in() {
    let _motion = Motion::take();
    let mut stage = Stage::new(
        Dialog::new(
            "Name",
            "",
            vec![DialogChoice::new("Rename"), DialogChoice::new("Cancel")],
        )
        .with_body_size(vec2(200.0, 30.0)),
        true,
        false,
    );
    let body = stage.body.expect("body");
    stage.settle();
    assert_eq!(stage.ui.focused(), Some(stage.dialog));
    assert_eq!(stage.dialog().focused_button(), 0);

    // Forward from the default button, the rightmost: that is the end of the buttons, the body is next, and the
    // buttons again from the leftmost after it
    stage.tab(false);
    assert_eq!(
        stage.ui.focused(),
        Some(body),
        "off the buttons, into the body"
    );
    stage.tab(false);
    assert_eq!(stage.ui.focused(), Some(stage.dialog));
    assert_eq!(
        stage.dialog().focused_button(),
        1,
        "it came forward, so it starts at the leftmost"
    );
    stage.tab(false);
    assert_eq!(stage.ui.focused(), Some(stage.dialog));
    assert_eq!(stage.dialog().focused_button(), 0);
    stage.tab(false);
    assert_eq!(stage.ui.focused(), Some(body));

    // Back: out of the body to the buttons from the rightmost, to the leftmost, and out of them the other way
    stage.tab(true);
    assert_eq!(stage.ui.focused(), Some(stage.dialog));
    assert_eq!(
        stage.dialog().focused_button(),
        0,
        "it came back, so it starts at the rightmost"
    );
    stage.tab(true);
    assert_eq!(stage.ui.focused(), Some(stage.dialog));
    assert_eq!(stage.dialog().focused_button(), 1);
    stage.tab(true);
    assert_eq!(
        stage.ui.focused(),
        Some(body),
        "and out of the buttons the other way"
    );
}

#[test]
fn a_dialog_comes_and_goes_at_once_when_motion_is_reduced() {
    let _motion = Motion::take();
    let font = Font::mono();
    let mut stage = Stage::new(
        Dialog::sheet(
            "Save?",
            "Notes",
            vec![DialogChoice::new("Save"), DialogChoice::new("Cancel")],
        ),
        false,
        true,
    );
    assert!(
        !stage.dialog().is_animating(),
        "it is where it is, with no way in"
    );
    assert_eq!(stage.ui.focused(), Some(stage.dialog));
    let resting = stage.dialog().card_rect(&font, SCREEN);

    stage.key(Key::Enter, Modifiers::default());
    let mut seen = stage.actions();
    assert!(!stage.dialog().is_open());
    assert!(
        !stage.dialog().is_closing() && !stage.dialog().is_animating(),
        "and no way out"
    );
    for _ in 0..3 {
        stage.frame();
        seen.extend(stage.actions());
    }
    assert!(closed(&seen), "it still says it is gone");
    assert_eq!(stage.dialog().card_rect(&font, SCREEN), resting);
    stage.ui.set_modal(stage.dialog, false);
    stage.frame();
    assert_eq!(stage.ui.focused(), Some(stage.field));
}

#[test]
fn a_sheet_slides_in_on_a_spring_and_what_is_hit_is_where_it_rests() {
    let _motion = Motion::take();
    let font = Font::mono();
    let still = Dialog::sheet("Save?", "Notes", vec![DialogChoice::new("Save")]);
    let (card, buttons) = (
        still.card_rect(&font, SCREEN),
        still.button_rects(&font, SCREEN),
    );
    let mut stage = Stage::new(
        Dialog::sheet("Save?", "Notes", vec![DialogChoice::new("Save")]),
        false,
        false,
    );
    assert!(stage.dialog().is_animating());
    for _ in 0..3 {
        assert_eq!(stage.dialog().card_rect(&font, SCREEN), card);
        assert_eq!(stage.dialog().button_rects(&font, SCREEN), buttons);
        stage.frame();
    }
    stage.settle();
    assert_eq!(stage.dialog().card_rect(&font, SCREEN), card);
    assert!(stage.dialog().is_open() && !stage.dialog().is_closing());
}

#[test]
fn a_button_says_what_it_is_for_and_how_it_is_marked() {
    use horizon_ui::ResizeEdges;
    use horizon_ui::controls::{edges_name, tone_name};
    use horizon_ui::look::Variant;
    use horizon_ui::theme::Tone;

    // C# Button: Danger, Tone, Tinted, Indicator, Animated, Selected
    let mut button = Button::new("Delete");
    // It stands still unless told to give, since a program with dozens of them would never be at rest under a pointer.
    assert!(!button.animated());
    assert_eq!(button.variant(), Variant::Secondary);
    assert!(!button.tinted() && !button.selected());
    assert_eq!(button.tone(), Tone::Neutral);
    assert!(button.indicator().is_empty());

    button.set_as(Variant::Danger, true);
    button.set_tinted(true);
    button.set_selected(true);
    button.set_animated(true);
    assert_eq!(button.variant(), Variant::Danger);
    assert!(button.tinted() && button.selected() && button.animated());
    // Something else that it isn't changes nothing, and what it is can be taken back.
    button.set_as(Variant::Primary, false);
    assert_eq!(button.variant(), Variant::Danger);
    button.set_as(Variant::Danger, false);
    assert_eq!(button.variant(), Variant::Secondary);

    assert!(button.set_tone_name("Danger").is_ok());
    assert_eq!(button.tone(), Tone::Danger);
    assert_eq!(tone_name(button.tone()), "danger");
    assert!(button.set_tone_name("purple").is_err());
    assert_eq!(
        button.tone(),
        Tone::Danger,
        "a name that is no tone changes nothing"
    );

    assert!(button.set_indicator_name("left, bottom").is_ok());
    assert_eq!(button.indicator(), ResizeEdges::LEFT | ResizeEdges::BOTTOM);
    assert_eq!(edges_name(button.indicator()), "left, bottom");
    assert!(button.set_indicator_name("middle").is_err());
    assert_eq!(edges_name(button.indicator()), "left, bottom");
    assert!(button.set_indicator_name("none").is_ok());
    assert_eq!(edges_name(button.indicator()), "none");
    assert_eq!(edges_name(ResizeEdges::ALL), "all");
    assert_eq!(edges_name(ResizeEdges::HORIZONTAL), "horizontal");
}

#[test]
fn an_animated_button_squeezes_while_it_is_held_and_a_plain_one_does_not() {
    let _motion = Motion::take();
    let button = |rig: &Rig| rig.ui.get::<Button>(rig.id).expect("button").clone();

    let mut gives = Button::new("Go");
    gives.set_animated(true);
    let mut rig = Rig::new(gives, vec2(120.0, 36.0));
    let inside = rig.bounds().center();
    let outside = vec2(700.0, 500.0);
    assert_eq!(button(&rig).press_scale(), 1.0);
    rig.press(inside);
    for _ in 0..30 {
        rig.step(InputEvent::moved(inside));
    }
    let held = button(&rig);
    assert!(
        held.press_scale() < 1.0 && held.press_scale() > 0.95,
        "squeezed, not crushed ({})",
        held.press_scale()
    );

    // The pointer leaves with the button still held: it is not pressed any more, and lets go
    for _ in 0..60 {
        rig.step(InputEvent::moved(outside));
    }
    assert!((button(&rig).press_scale() - 1.0).abs() < 0.01);
    rig.release(outside);
    assert!(
        !rig.actions().iter().any(|a| matches!(a, Action::Pressed)),
        "let go away from it is no press"
    );

    // A plain one keeps its size. Its label doesn't sink any more, the darker fill says that it is held.
    let mut rig = Rig::new(Button::new("Go"), vec2(120.0, 36.0));
    let inside = rig.bounds().center();
    rig.press(inside);
    for _ in 0..5 {
        rig.step(InputEvent::moved(inside));
    }
    assert_eq!(button(&rig).press_scale(), 1.0);
    rig.release(inside);
    assert_eq!(
        rig.actions()
            .iter()
            .filter(|a| matches!(a, Action::Pressed))
            .count(),
        1
    );
}

#[test]
fn a_toggle_has_a_label_scale_that_makes_it_wider() {
    use horizon_ui::controls::Toggle;
    let font = Font::mono();
    let mut toggle = Toggle::new("Notifications");
    assert_eq!(toggle.label_scale(), 0.0, "the default until told");
    let plain = toggle.measure(&font, Vec2::ZERO);
    toggle.set_label_scale(2.0);
    assert_eq!(toggle.label_scale(), 2.0);
    assert!(toggle.measure(&font, Vec2::ZERO).x > plain.x);
    toggle.set_label_scale(-1.0);
    assert_eq!(
        toggle.label_scale(),
        0.0,
        "what is not a size is the default"
    );
    assert_eq!(toggle.measure(&font, Vec2::ZERO), plain);
}

#[test]
fn a_slider_has_a_handle_style_and_is_dragged_as_before() {
    use horizon_ui::controls::{DEFAULT_SLIDER_HANDLE, Slider};
    let mut slider = Slider::new(0.0, 100.0, 0.0);
    assert_eq!(slider.handle(), DEFAULT_SLIDER_HANDLE);
    slider.set_handle("knob");
    assert_eq!(slider.handle(), "knob");

    let mut rig = Rig::new(slider, vec2(200.0, 24.0));
    let bounds = rig.bounds();
    rig.click(vec2(bounds.x + bounds.width * 0.5, bounds.center().y));
    let value = rig.ui.get::<Slider>(rig.id).expect("slider").value;
    assert!(
        (value - 50.0).abs() < 1.0,
        "a skin with no art for the handle does not move it ({value})"
    );
}

#[test]
fn a_color_picker_takes_an_intensity_from_one_to_four() {
    use horizon_core::Color;
    use horizon_ui::dialogs::ColorPicker;
    let mut picker = ColorPicker::new(Color::rgb8(255, 0, 0));
    assert!(near(picker.intensity(), 1.0));
    picker.set_intensity(2.5);
    assert!(near(picker.intensity(), 2.5));
    assert!(
        near(picker.color().r, 2.5),
        "the colour is as bright as the intensity says"
    );
    picker.set_intensity(9.0);
    assert!(near(picker.intensity(), 4.0));
    picker.set_intensity(0.2);
    assert!(near(picker.intensity(), 1.0));
    picker.set_intensity(f32::NAN);
    assert!(
        near(picker.intensity(), 1.0),
        "what is no number is the least"
    );
}

#[test]
fn a_label_keeps_its_code_language_and_the_components_it_wraps_round() {
    let mut label = Label::new("```\nlet a = 1;\n```");
    label.set_markdown(true);
    assert_eq!(label.code_language(), None);
    label.set_code_language("hidl");
    assert_eq!(label.code_language(), Some("hidl"));
    label.set_code_language("");
    assert_eq!(label.code_language(), None);

    assert!(label.wrap_around().is_empty());
    let mut ui = Ui::new();
    let other = ui.add(Button::new("Portrait"));
    label.set_wrap_around(vec![other]);
    assert_eq!(label.wrap_around(), &[other]);
    assert!(
        label.wrap_areas().is_empty(),
        "the shapes are the host's to give"
    );
}

#[test]
fn an_option_picker_steps_round_by_half_and_key_and_says_what_it_chose() {
    use horizon_ui::dialogs::OptionPicker;
    let mut rig = Rig::new(OptionPicker::new(["low", "mid", "high"]), vec2(220.0, 32.0));
    let bounds = rig.bounds();
    let (left, right) = (
        vec2(bounds.x + 10.0, bounds.center().y),
        vec2(bounds.right() - 10.0, bounds.center().y),
    );

    rig.click(left);
    let actions = rig.actions();
    assert_eq!(
        rig.ui.get::<OptionPicker>(rig.id).expect("picker").index(),
        2,
        "the left half steps back and wraps round to the end"
    );
    assert!(actions.contains(&Action::Selected(2)));
    assert!(actions.contains(&Action::Changed));
    assert!(actions.contains(&Action::Submitted("high".to_string())));

    rig.click(right);
    assert_eq!(
        rig.ui.get::<OptionPicker>(rig.id).expect("picker").value(),
        "low",
        "the right half steps on and wraps round to the start"
    );
    rig.actions();

    rig.key(Key::Left, Modifiers::default());
    assert_eq!(rig.ui.get::<OptionPicker>(rig.id).unwrap().index(), 2);
    rig.key(Key::Enter, Modifiers::default());
    assert_eq!(rig.ui.get::<OptionPicker>(rig.id).unwrap().index(), 0);

    rig.ui.get_mut::<OptionPicker>(rig.id).unwrap().enabled = false;
    rig.actions();
    rig.click(right);
    assert_eq!(rig.ui.get::<OptionPicker>(rig.id).unwrap().index(), 0);
    assert!(
        !rig.actions()
            .iter()
            .any(|a| matches!(a, Action::Selected(_))),
        "a picker that is off picks nothing"
    );
}

#[test]
fn an_option_picker_has_a_text_scale_that_makes_it_taller() {
    use horizon_ui::dialogs::OptionPicker;
    let font = Font::mono();
    let mut picker = OptionPicker::new(["a", "b"]);
    assert_eq!(picker.text_scale(), 0.0, "the default until told");
    let plain = picker.measure(&font, Vec2::ZERO);
    picker.set_text_scale(3.0);
    assert_eq!(picker.text_scale(), 3.0);
    assert!(picker.measure(&font, Vec2::ZERO).y > plain.y);
    picker.set_text_scale(f32::NAN);
    assert_eq!(
        picker.text_scale(),
        0.0,
        "what is not a size is the default"
    );
    assert_eq!(picker.measure(&font, Vec2::ZERO), plain);
}

#[test]
fn the_hex_box_of_a_color_picker_keeps_the_pointer_till_it_is_let_go_anywhere() {
    use horizon_core::Color;
    use horizon_ui::Cursor;
    use horizon_ui::dialogs::ColorPicker;
    let mut rig = Rig::new(ColorPicker::new(Color::rgb8(255, 0, 0)), vec2(260.0, 300.0));
    rig.ui.set_keyboard_focus(None);
    let bounds = rig.bounds();
    // The box is where the pointer is a text cursor.
    let mut at = None;
    let mut y = bounds.y;
    while y < bounds.bottom() && at.is_none() {
        let mut x = bounds.x;
        while x < bounds.right() {
            let point = vec2(x, y);
            let picker = rig.ui.get::<ColorPicker>(rig.id).unwrap();
            if picker.cursor(bounds, point) == Some(Cursor::Text) {
                at = Some(point);
                break;
            }
            x += 4.0;
        }
        y += 4.0;
    }
    let at = at.expect("the picker has a hex box");

    rig.press(at);
    assert_eq!(
        rig.ui.captured(),
        Some(rig.id),
        "the press in the box is the pickers till the end"
    );
    let outside = vec2(bounds.right() + 100.0, bounds.bottom() + 100.0);
    rig.release(outside);
    assert_eq!(rig.ui.captured(), None, "let go outside it still lets go");
    let picker = rig.ui.get::<ColorPicker>(rig.id).unwrap();
    assert_ne!(
        picker.cursor(bounds, outside),
        Some(Cursor::Text),
        "no pointer is left held in the box"
    );
}

#[test]
fn a_color_picker_dialog_gives_back_the_colour_it_was_made_into_and_cancel_the_one_it_had() {
    use horizon_core::Color;
    use horizon_ui::dialogs::ColorPickerDialog;
    let first = Color::rgb8(255, 0, 0);
    let mut dialog = ColorPickerDialog::new("Tint", first);
    dialog.picker_mut().set_intensity(2.0);
    let made = Color {
        a: 0.5,
        ..dialog.picker().color()
    };
    dialog.picker_mut().set_color(made);
    let back = dialog.confirm();
    assert!(near(back.a, 0.5), "the alpha is kept ({})", back.a);
    assert!(back.r > 1.5, "the brightness is kept ({})", back.r);
    assert_eq!(dialog.confirmed_color(), Some(back));
    assert!(!dialog.is_open());

    let mut dialog = ColorPickerDialog::new("Tint", first);
    dialog.picker_mut().set_color(Color::rgb8(0, 255, 0));
    dialog.cancel();
    let c = dialog.picker().color();
    assert!(near(c.r, first.r) && near(c.g, first.g) && near(c.b, first.b));
    assert_eq!(dialog.confirmed_color(), None);
    assert!(!dialog.is_open());
}

#[test]
fn a_color_picker_dialog_is_answered_by_enter_and_escape_through_the_runtime() {
    use horizon_core::Color;
    use horizon_ui::dialogs::ColorPickerDialog;
    let first = Color::rgb8(255, 0, 0);
    let make = |ui: &mut Ui| {
        let id = ui.add(ColorPickerDialog::new("Tint", first));
        ui.set_style(
            id,
            Style {
                size: vec2(800.0, 600.0),
                ..Default::default()
            },
        );
        ui.update(&InputState::default(), SCREEN, DT);
        ui.set_keyboard_focus(Some(id));
        id
    };

    let mut rig = Rig::new(Label::new(""), vec2(1.0, 1.0));
    let id = make(&mut rig.ui);
    rig.key(Key::Enter, Modifiers::default());
    let actions = rig.actions();
    assert!(
        actions.iter().any(|a| matches!(a, Action::Submitted(_))),
        "Enter answers with the colour: {actions:?}"
    );
    assert!(
        rig.ui
            .get::<ColorPickerDialog>(id)
            .unwrap()
            .confirmed_color()
            .is_some()
    );

    let mut rig = Rig::new(Label::new(""), vec2(1.0, 1.0));
    let id = make(&mut rig.ui);
    rig.ui
        .get_mut::<ColorPickerDialog>(id)
        .unwrap()
        .picker_mut()
        .set_color(Color::rgb8(0, 0, 255));
    rig.key(Key::Escape, Modifiers::default());
    let actions = rig.actions();
    assert!(
        actions.contains(&Action::Custom("color_picker_dialog.cancel".to_string())),
        "Escape cancels: {actions:?}"
    );
    let dialog = rig.ui.get::<ColorPickerDialog>(id).unwrap();
    assert!(
        near(dialog.picker().color().r, first.r),
        "and puts back what was there"
    );
    assert_eq!(dialog.confirmed_color(), None);
}

/// A theme that says the sizes of the text and the padding, the way a skin does.
fn skinned() -> horizon_ui::Theme {
    use horizon_core::Insets;
    use horizon_ui::theme::ThemeMetrics;
    horizon_ui::Theme::dark().with_metrics(ThemeMetrics {
        font_size: Some(24.0),
        body_scale: Some(1.0),
        heading_scale: Some(1.0),
        button_padding: Some(Insets::new(40.0, 20.0, 40.0, 20.0)),
        toggle_size: Some(40.0),
        ..ThemeMetrics::NONE
    })
}

#[test]
fn a_theme_sets_the_text_and_padding_a_control_measures_with_and_a_repeat_changes_nothing() {
    use horizon_ui::controls::{CheckBox, NumericBox, Toggle};
    use horizon_ui::dialogs::OptionPicker;
    let font = Font::mono();
    let skin = skinned();
    let plain = horizon_ui::Theme::dark();
    let size = |w: &dyn Widget| w.measure(&font, Vec2::ZERO);

    let mut button = Button::new("OK");
    let mut toggle = Toggle::new("Notifications");
    let mut check = CheckBox::new("Remember");
    let mut text = TextBox::new("note");
    let mut number = NumericBox::new(3.0);
    let mut picker = OptionPicker::new(["a", "b"]);
    let before = [
        size(&button),
        size(&toggle),
        size(&check),
        size(&text),
        size(&number),
        size(&picker),
    ];

    macro_rules! tell {
        ($theme:expr) => {{
            button.theme_changed($theme);
            toggle.theme_changed($theme);
            check.theme_changed($theme);
            text.theme_changed($theme);
            number.theme_changed($theme);
            picker.theme_changed($theme);
        }};
    }
    let all = |button: &Button,
               toggle: &Toggle,
               check: &CheckBox,
               text: &TextBox,
               number: &NumericBox,
               picker: &OptionPicker| {
        [
            size(button),
            size(toggle),
            size(check),
            size(text),
            size(number),
            size(picker),
        ]
    };

    tell!(&skin);
    let once = all(&button, &toggle, &check, &text, &number, &picker);
    for (index, (a, b)) in before.iter().zip(&once).enumerate() {
        assert!(
            b.y > a.y,
            "control {index} is taller for a bigger text and its padding: {a:?} -> {b:?}"
        );
    }
    assert!(
        once[0].x > before[0].x,
        "the button has the padding it was told"
    );
    assert!(
        once[1].x > before[1].x,
        "the toggle has the size it was told"
    );

    tell!(&skin);
    tell!(&skin);
    assert_eq!(
        all(&button, &toggle, &check, &text, &number, &picker),
        once,
        "the theme said again is not said on top of itself"
    );

    tell!(&plain);
    assert_eq!(
        all(&button, &toggle, &check, &text, &number, &picker),
        before,
        "a theme that says nothing gives the defaults back"
    );
}

#[test]
fn a_size_a_caller_set_stays_its_own_when_the_theme_changes() {
    use horizon_ui::controls::Toggle;
    use horizon_ui::dialogs::OptionPicker;
    let font = Font::mono();
    let skin = skinned();

    let mut button = Button::new("OK");
    button.set_label_scale(2.0);
    let mut toggle = Toggle::new("Notifications");
    toggle.set_label_scale(1.5);
    let mut text = TextBox::new("note");
    text.set_text_scale(2.0);
    let mut picker = OptionPicker::new(["a", "b"]);
    picker.set_text_scale(2.0);

    for _ in 0..3 {
        button.theme_changed(&skin);
        toggle.theme_changed(&skin);
        text.theme_changed(&skin);
        picker.theme_changed(&skin);
    }
    assert_eq!(button.label_scale(), 2.0);
    assert_eq!(toggle.label_scale(), 1.5);
    assert_eq!(text.text_scale(), 2.0);
    assert_eq!(picker.text_scale(), 2.0);

    // The scale is of the size the theme says, not of a size said before.
    let mut fresh = Button::new("OK");
    fresh.set_label_scale(2.0);
    fresh.theme_changed(&skin);
    assert_eq!(
        button.measure(&font, Vec2::ZERO),
        fresh.measure(&font, Vec2::ZERO),
        "three themes and one have the same button"
    );
    assert!(
        button.measure(&font, Vec2::ZERO).x > {
            let mut one = Button::new("OK");
            one.theme_changed(&skin);
            one.measure(&font, Vec2::ZERO).x
        },
        "a label scale of 2 is wider than one of 1"
    );
}

#[test]
fn a_ui_hands_its_theme_to_the_controls_before_they_are_measured() {
    let skin = skinned();
    let mut plain = Rig::new(Button::new("OK"), vec2(0.0, 0.0));
    let plain_size = plain.bounds();

    let mut ui = Ui::new();
    ui.set_theme(skin);
    let id = ui.add(Button::new("OK"));
    ui.update(&InputState::default(), SCREEN, DT);
    let themed = ui.bounds(id).expect("laid out");
    assert!(
        themed.width > plain_size.width && themed.height > plain_size.height,
        "the button is as big as the theme makes it: {plain_size:?} -> {themed:?}"
    );
    let _ = &mut plain;
}

fn long_chooser() -> horizon_ui::dialogs::FileChooser {
    use horizon_ui::dialogs::{FileBrowseMode, FileChooser, MemoryFileSystem};
    let mut fs = MemoryFileSystem::new();
    fs.set_home("/home/alice");
    for n in 0..40 {
        fs.add_file(&format!("/home/alice/file{n:02}.txt"), 100, Some("Today"));
    }
    FileChooser::in_memory(
        FileBrowseMode::Open,
        "Open File",
        "/home/alice",
        "",
        Vec::new(),
        fs,
    )
}

/// What a press goes down the list of a chooser: (entry, first y, last y), found a pixel at a time.
fn rows_down(chooser: &horizon_ui::dialogs::FileChooser, bounds: Rect) -> Vec<(usize, f32, f32)> {
    let x = bounds.center().x + 100.0;
    let mut rows: Vec<(usize, f32, f32)> = Vec::new();
    let mut y = bounds.y;
    while y < bounds.bottom() {
        if let Some(index) = chooser.entry_at_point(bounds, vec2(x, y)) {
            match rows.last_mut() {
                Some(last) if last.0 == index => last.2 = y,
                _ => rows.push((index, y, y)),
            }
        }
        y += 1.0;
    }
    rows
}

#[test]
fn a_chooser_says_which_entry_is_under_a_point_by_the_scroll_and_the_header() {
    let mut chooser = long_chooser();
    let bounds = SCREEN;
    assert!(chooser.entries().len() > 30, "more entries than fit");

    let at_top = rows_down(&chooser, bounds);
    let first = at_top.first().expect("some rows are in sight");
    assert_eq!(first.0, 0, "the list starts at its first entry");
    assert!(
        first.1 > bounds.y + 20.0,
        "the title and the header of the list are not entries ({})",
        first.1
    );
    for pair in at_top.windows(2) {
        assert_eq!(pair[1].0, pair[0].0 + 1, "one entry after the other");
        assert!(near(pair[1].1, pair[0].2 + 1.0), "with no gap between");
    }
    assert!(
        at_top.last().unwrap().0 < chooser.entries().len() - 1,
        "the rest is out of sight"
    );
    let row_h = at_top[1].1 - at_top[0].1;
    assert!(row_h > 8.0, "a row has a height ({row_h})");

    // Off the list sideways and above it is no entry.
    assert_eq!(
        chooser.entry_at_point(bounds, vec2(1.0, first.1 + 4.0)),
        None
    );
    assert_eq!(
        chooser.entry_at_point(bounds, vec2(bounds.center().x + 100.0, first.1 - 4.0)),
        None
    );

    // Scrolled by three rows, what was third is first.
    chooser.set_scroll_y(row_h * 3.0);
    let scrolled = rows_down(&chooser, bounds);
    assert_eq!(scrolled[0].0, 3, "the entries scrolled out are not hit");
    assert!(
        near(scrolled[0].1, first.1),
        "the first in sight is at the top"
    );
    // A part of a row scrolled out is still the entry of what is left of it.
    chooser.set_scroll_y(row_h * 3.0 + row_h * 0.5);
    let half = rows_down(&chooser, bounds);
    assert_eq!(half[0].0, 3);
    assert!(
        half[0].2 - half[0].1 < row_h * 0.6,
        "half a row is in sight and half of it is hit"
    );

    // To the very end the last entry is the last one hit and below it is nothing.
    chooser.set_scroll_y(1.0e6);
    let end = rows_down(&chooser, bounds);
    assert_eq!(end.last().unwrap().0, chooser.entries().len() - 1);
}

#[test]
fn a_press_picks_the_entry_the_chooser_says_is_under_it() {
    use horizon_ui::dialogs::FileChooser;
    let mut rig = Rig::new(long_chooser(), vec2(800.0, 600.0));
    let bounds = rig.bounds();
    fn chooser(rig: &Rig) -> &FileChooser {
        rig.ui.get::<FileChooser>(rig.id).unwrap()
    }

    let rows = rows_down(chooser(&rig), bounds);
    let (index, y, _) = rows[2];
    let x = bounds.center().x + 100.0;
    rig.click(vec2(x, y + 3.0));
    assert_eq!(
        chooser(&rig).selected_index(),
        Some(index),
        "the entry that is said to be there is the one picked"
    );

    let row_h = rows[1].1 - rows[0].1;
    rig.ui
        .get_mut::<FileChooser>(rig.id)
        .unwrap()
        .set_scroll_y(row_h * 5.0);
    let rows = rows_down(chooser(&rig), bounds);
    assert_eq!(rows[0].0, 5);
    rig.click(vec2(x, rows[1].1 + 3.0));
    assert_eq!(
        chooser(&rig).selected_index(),
        Some(6),
        "and so it is when the list has been scrolled"
    );
    assert_eq!(
        chooser(&rig).entry_at_point(bounds, vec2(x, rows[1].1 + 3.0)),
        Some(6)
    );
}

#[test]
fn a_chooser_gives_its_outcome_once() {
    use horizon_ui::dialogs::FileOutcome;
    let mut chooser = long_chooser();
    assert_eq!(chooser.take_outcome(), None, "nothing is come to yet");

    let picked = chooser.activate_entry("file03.txt");
    assert_eq!(
        picked,
        Some(FileOutcome::Picked("/home/alice/file03.txt".to_string()))
    );
    assert!(!chooser.is_open());
    assert_eq!(chooser.take_outcome(), picked, "the wrapper has it");
    assert_eq!(chooser.take_outcome(), None, "and has it once");
    assert_eq!(chooser.outcome(), None);

    chooser.reopen();
    assert!(chooser.is_open());
    chooser.cancel();
    assert_eq!(chooser.take_outcome(), Some(FileOutcome::Cancelled));
    assert_eq!(chooser.take_outcome(), None);
    assert_eq!(
        chooser.entry_at_point(SCREEN, vec2(500.0, 200.0)),
        None,
        "a chooser that is shut has no entries to point at"
    );
}

type Seen = std::rc::Rc<std::cell::RefCell<Vec<&'static str>>>;

/// A widget that writes down the presses, releases and wheel turns that reach it.
struct Probe {
    seen: Seen,
}

impl Widget for Probe {
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        vec2(300.0, 40.0)
    }

    fn paint(&self, _ctx: &mut horizon_ui::Paint<'_>) {}

    fn event(&mut self, _ctx: &mut horizon_ui::EventCtx, event: &horizon_input::Event) {
        use horizon_input::Phase;
        match &event.event {
            InputEvent::Pointer(p) if p.phase == Phase::Down => {
                self.seen.borrow_mut().push("press")
            }
            InputEvent::Pointer(p) if p.phase == Phase::Up => {
                self.seen.borrow_mut().push("release")
            }
            InputEvent::Scroll(_) => self.seen.borrow_mut().push("wheel"),
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        true
    }
}

/// A probe at the top left with the keyboard, and perhaps a dialog over the whole screen, all through `Ui::update`.
struct Cover {
    ui: Ui,
    input: InputState,
    time: f64,
    probe: WidgetId,
    dialog: Option<WidgetId>,
    seen: Seen,
    actions: Vec<Action>,
}

impl Cover {
    fn new(dialog: Option<(Dialog, bool)>) -> Self {
        let seen = Seen::default();
        let mut ui = Ui::new();
        let probe = ui.add(Probe { seen: seen.clone() });
        // The default is the middle of the screen, which is where the card of a dialog goes, so it is put by
        // the corner, and what is pressed is found by where it is
        ui.set_style(
            probe,
            Style {
                size: vec2(300.0, 40.0),
                anchor: horizon_core::Origin::TopLeft,
                ..Default::default()
            },
        );
        let input = InputState::default();
        ui.update(&input, SCREEN, DT);
        ui.set_keyboard_focus(Some(probe));
        assert_eq!(ui.focused(), Some(probe));
        let dialog = dialog.map(|(dialog, modal)| {
            let id = ui.add(dialog);
            ui.set_style(
                id,
                Style {
                    size: SCREEN.size(),
                    ..Default::default()
                },
            );
            if modal {
                ui.set_modal(id, true);
            }
            id
        });
        let mut cover = Self {
            ui,
            input,
            time: 0.0,
            probe,
            dialog,
            seen,
            actions: Vec::new(),
        };
        cover.frame();
        cover
    }

    fn frame(&mut self) {
        self.input.end_frame();
        self.time += f64::from(DT);
        self.ui.update(&self.input, SCREEN, DT);
        self.take();
    }

    fn step(&mut self, event: InputEvent) {
        self.input.end_frame();
        self.time += 0.02;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, SCREEN, DT);
        self.take();
    }

    fn take(&mut self) {
        let drained: Vec<Action> = self.ui.drain_actions().map(|(_, a)| a).collect();
        self.actions.extend(drained);
    }

    fn press(&mut self, at: Vec2) {
        self.step(InputEvent::moved(at));
        self.step(InputEvent::mouse(MouseButton::Left, true, at));
    }

    fn release(&mut self, at: Vec2) {
        self.step(InputEvent::mouse(MouseButton::Left, false, at));
    }

    fn wheel(&mut self, at: Vec2) {
        self.step(InputEvent::moved(at));
        self.step(InputEvent::Scroll(horizon_input::Scroll::lines(vec2(
            0.0, -1.0,
        ))));
    }

    fn key(&mut self, key: Key) {
        self.input.end_frame();
        self.time += 0.02;
        self.input.push_at(self.time, InputEvent::key(key, true));
        self.ui.update(&self.input, SCREEN, DT);
        self.take();
    }

    /// A point over the probe, off to its left where no card of a dialog is.
    fn over_probe(&self) -> Vec2 {
        let bounds = self.ui.bounds(self.probe).expect("laid out");
        vec2(bounds.x + 20.0, bounds.center().y)
    }

    fn dialog(&self) -> &Dialog {
        self.ui
            .get::<Dialog>(self.dialog.expect("a dialog"))
            .expect("dialog")
    }

    fn count(&self, what: impl Fn(&Action) -> bool) -> usize {
        self.actions.iter().filter(|a| what(a)).count()
    }

    fn gone(&self) -> usize {
        self.count(|a| matches!(a, Action::Custom(n) if n == "dialog.closed"))
    }
}

#[test]
fn the_probe_sees_a_press_a_release_and_a_wheel_when_nothing_covers_it() {
    let mut cover = Cover::new(None);
    let at = cover.over_probe();
    cover.press(at);
    cover.release(at);
    cover.wheel(at);
    assert_eq!(*cover.seen.borrow(), ["press", "release", "wheel"]);
}

#[test]
fn a_modal_dialog_keeps_press_release_and_wheel_from_what_is_behind_it_to_the_end() {
    let _motion = Motion::take();
    let font = Font::mono();
    let mut cover = Cover::new(Some((
        Dialog::new(
            "Delete?",
            "This cannot be undone.",
            vec![
                DialogChoice::new("Delete"),
                DialogChoice::new("Keep Changes"),
            ],
        ),
        true,
    )));
    assert_eq!(
        cover.ui.focused(),
        cover.dialog,
        "the keyboard is the dialog's"
    );
    let card = cover.dialog().card_rect(&font, SCREEN);
    let behind = cover.over_probe();
    assert!(
        !card.contains(behind),
        "the point is over the probe, off the card"
    );

    // Over the probe, off the card, and on the card where there is no button
    for at in [
        behind,
        vec2(card.center().x, card.y + 6.0),
        vec2(card.x + 4.0, card.y + 4.0),
    ] {
        cover.press(at);
        cover.release(at);
        cover.wheel(at);
    }
    assert!(
        cover.seen.borrow().is_empty(),
        "nothing reached what is behind: {:?}",
        cover.seen.borrow()
    );
    assert_eq!(cover.ui.focused(), cover.dialog, "and the keyboard stayed");
    assert!(
        cover.dialog().is_open(),
        "a press off the buttons picks nothing"
    );
    assert_eq!(
        cover.count(|a| matches!(a, Action::Submitted(_))),
        0,
        "no outcome yet"
    );

    // Picked: on its way out, taking nothing, and still nothing behind it gets the pointer
    cover.key(Key::Enter);
    assert!(cover.dialog().is_closing());
    assert_eq!(cover.gone(), 0, "not gone yet");
    // A frame at a time, for as long as it is going
    let mut tried = 0;
    while cover.dialog().is_closing() && tried < 600 {
        for at in [behind, vec2(card.center().x, card.y + 6.0)] {
            if !cover.dialog().is_closing() {
                break;
            }
            cover.press(at);
            cover.release(at);
            cover.wheel(at);
            tried += 1;
        }
    }
    assert!(
        tried >= 2,
        "it was going while the pointer was tried ({tried})"
    );
    assert!(
        cover.seen.borrow().is_empty(),
        "nothing reached what is behind while it went: {:?}",
        cover.seen.borrow()
    );

    for _ in 0..600 {
        if cover.gone() > 0 {
            break;
        }
        cover.frame();
    }
    assert_eq!(cover.gone(), 1, "it is gone, once");
    for _ in 0..30 {
        cover.frame();
    }
    assert_eq!(cover.gone(), 1, "and never again");
    assert_eq!(
        cover.count(|a| matches!(a, Action::Submitted(label) if label == "Delete")),
        1,
        "the choice is given once"
    );
    assert_eq!(
        cover.count(|a| matches!(a, Action::Custom(n) if n.starts_with("dialog.choice:"))),
        1
    );

    // The host takes it down and the keyboard goes back to what had it
    let dialog = cover.dialog.expect("a dialog");
    cover.ui.set_modal(dialog, false);
    cover.frame();
    assert_eq!(cover.ui.focused(), Some(cover.probe));
    assert_eq!(cover.gone(), 1);
}

#[test]
fn a_press_outside_a_popup_dismisses_it_and_neither_it_nor_its_release_reaches_what_is_behind() {
    let _motion = Motion::take();
    let font = Font::mono();
    let mut cover = Cover::new(Some((
        Dialog::popup(
            "Rename",
            "",
            vec![DialogChoice::new("OK"), DialogChoice::new("Cancel")],
        ),
        false,
    )));
    let card = cover.dialog().card_rect(&font, SCREEN);
    let behind = cover.over_probe();
    assert!(!card.contains(behind));

    // The wheel off the card, with it up, is the dialog's to take or let go, not what is behind's
    cover.wheel(behind);
    assert!(cover.seen.borrow().is_empty(), "{:?}", cover.seen.borrow());

    cover.press(behind);
    assert!(cover.dialog().cancelled_outside(), "the press dismisses it");
    assert!(!cover.dialog().is_open());
    cover.release(behind);
    assert!(
        cover.seen.borrow().is_empty(),
        "the press and its release are the popup's: {:?}",
        cover.seen.borrow()
    );
    assert_eq!(
        cover.count(|a| matches!(a, Action::Custom(n) if n == "dialog.cancel")),
        1,
        "the way it went is given once"
    );
    for _ in 0..600 {
        if cover.gone() > 0 {
            break;
        }
        cover.frame();
    }
    for _ in 0..30 {
        cover.frame();
    }
    assert_eq!(cover.gone(), 1, "gone once");
    assert_eq!(
        cover.count(|a| matches!(a, Action::Custom(n) if n == "dialog.cancel")),
        1
    );
}

#[test]
fn popup_release_is_paired_across_reopen_removal_and_reduced_motion() {
    let _motion = Motion::take();
    for reduced in [false, true] {
        horizon_tween::MotionPolicy::set_reduced_motion(reduced);
        let mut cover = Cover::new(Some((
            Dialog::popup("Pick", "", vec![DialogChoice::new("OK")]),
            false,
        )));
        let id = cover.dialog.unwrap();
        let at = cover.over_probe();
        cover.input.end_frame();
        for down in [true, false] {
            cover.time += 0.01;
            cover
                .input
                .push_at(cover.time, InputEvent::mouse(MouseButton::Left, down, at));
        }
        cover.ui.update(&cover.input, SCREEN, DT);
        assert!(!cover.dialog().is_open());
        assert_eq!(cover.ui.captured(), None);
        assert!(cover.seen.borrow().is_empty());
        cover.ui.get_mut::<Dialog>(id).unwrap().reopen();
        cover.frame();
        assert!(cover.dialog().is_open());
        cover.press(at);
        assert!(cover.dialog().cancelled_outside());
        assert!(cover.ui.remove(id));
        cover.step(InputEvent::mouse(MouseButton::Right, true, at));
        cover.step(InputEvent::mouse(MouseButton::Right, false, at));
        cover.release(at);
        assert_eq!(*cover.seen.borrow(), ["press", "release"]);
        cover.press(at);
        cover.release(at);
        assert_eq!(
            *cover.seen.borrow(),
            ["press", "release", "press", "release"]
        );
        assert_eq!(cover.ui.captured(), None);
    }
}

#[test]
fn a_theme_sets_the_text_of_a_dialog_and_its_hit_rects_follow_it_without_compounding() {
    use horizon_ui::dialogs::ColorPickerDialog;
    let font = Font::mono();
    let skin = skinned();
    let plain = horizon_ui::Theme::dark();
    let make = || {
        Dialog::new(
            "Delete?",
            "This cannot be undone, and so it asks.",
            vec![
                DialogChoice::new("Delete"),
                DialogChoice::new("Keep Changes"),
            ],
        )
    };
    let geometry = |d: &Dialog| (d.card_rect(&font, SCREEN), d.button_rects(&font, SCREEN));

    let mut dialog = make();
    let before = geometry(&dialog);
    dialog.theme_changed(&skin);
    let once = geometry(&dialog);
    assert!(
        once.0.height > before.0.height && once.1[0].width > before.1[0].width,
        "bigger text makes a bigger card and wider buttons"
    );
    dialog.theme_changed(&skin);
    dialog.theme_changed(&skin);
    assert_eq!(geometry(&dialog), once, "said again it changes nothing");
    dialog.theme_changed(&plain);
    assert_eq!(
        geometry(&dialog),
        before,
        "and said nothing it is as it was"
    );

    // What the caller set stays its own through any theme, and is of the size the theme says
    dialog.set_text_scale(2.0);
    let scaled_plain = geometry(&dialog);
    dialog.theme_changed(&skin);
    dialog.theme_changed(&skin);
    assert_eq!(dialog.text_scale(), 2.0);
    let mut fresh = make();
    fresh.set_text_scale(2.0);
    fresh.theme_changed(&skin);
    assert_eq!(geometry(&dialog), geometry(&fresh));
    assert!(geometry(&dialog).0.height > scaled_plain.0.height);
    dialog.set_text_scale(f32::NAN);
    assert_eq!(dialog.text_scale(), 0.0);

    // The picker dialog tells the picker inside it, and its card has the title it is told
    let mut picker = ColorPickerDialog::new("Tint", horizon_core::Color::rgb8(255, 0, 0));
    let card = picker.card_rect(&font, SCREEN);
    picker.theme_changed(&skin);
    let themed = picker.card_rect(&font, SCREEN);
    assert!(themed.height > card.height);
    picker.theme_changed(&skin);
    assert_eq!(picker.card_rect(&font, SCREEN), themed);
    picker.theme_changed(&plain);
    assert_eq!(picker.card_rect(&font, SCREEN), card);

    // The picker keeps its text in the rows it has: its own size does not move
    let mut colors = horizon_ui::dialogs::ColorPicker::new(horizon_core::Color::rgb8(0, 255, 0));
    let size = colors.measure(&font, Vec2::ZERO);
    colors.set_text_scale(3.0);
    colors.theme_changed(&skin);
    assert_eq!(colors.text_scale(), 3.0);
    assert_eq!(colors.measure(&font, Vec2::ZERO), size);
    colors.set_text_scale(-2.0);
    assert_eq!(colors.text_scale(), 0.0);
}

#[test]
fn a_slider_dragged_past_either_end_stops_at_that_end() {
    use horizon_ui::controls::Slider;
    let mut slider = Slider::new(0.0, 100.0, 0.0);
    slider.step = 5.0;
    let mut rig = Rig::new(slider, vec2(200.0, 24.0));
    let bounds = rig.bounds();
    fn value(rig: &Rig) -> f32 {
        rig.ui.get::<Slider>(rig.id).expect("slider").value
    }
    let at = |rig: &Rig, along: f32| {
        vec2(
            rig.bounds().x + rig.bounds().width * along,
            rig.bounds().center().y,
        )
    };

    // The pointer goes down in the middle and on past the end, off the slider altogether
    rig.press(at(&rig, 0.5));
    assert_eq!(value(&rig), 50.0);
    rig.move_to(at(&rig, 1.2));
    assert_eq!(value(&rig), 100.0, "past the end it stops at the end");
    rig.release(at(&rig, 1.2));
    assert_eq!(rig.ui.captured(), None);

    rig.press(at(&rig, 0.9));
    rig.move_to(at(&rig, -0.2));
    assert_eq!(value(&rig), 0.0, "and at the start");
    rig.move_to(at(&rig, 0.5));
    assert_eq!(value(&rig), 50.0, "it follows the pointer back");
    rig.release(at(&rig, 0.5));
    rig.move_to(at(&rig, 0.9));
    assert_eq!(value(&rig), 50.0, "a slider let go of is not dragged");
    assert!(bounds.width > 0.0);
}

/// Escape while the button is held puts the value back, and the drag is over.
#[test]
fn escape_takes_back_what_a_drag_changed() {
    use horizon_ui::controls::{NumericBox, Slider};
    let mut rig = Rig::new(Slider::new(0.0, 100.0, 20.0), vec2(200.0, 24.0));
    // The knob stays on the track at both ends, so its way is a little shorter than the slider.
    let along = |rig: &Rig, along: f32| {
        let bounds = rig.bounds();
        let x = horizon_ui::look::parts::slider_x(bounds, along);
        vec2(x, bounds.center().y)
    };
    let value = |rig: &Rig| rig.ui.get::<Slider>(rig.id).expect("slider").value;
    rig.press(along(&rig, 0.5));
    rig.move_to(along(&rig, 0.8));
    assert!(near(value(&rig), 80.0), "{}", value(&rig));
    rig.key(Key::Escape, Modifiers::default());
    assert_eq!(value(&rig), 20.0);
    assert_eq!(rig.ui.captured(), None);
    rig.move_to(along(&rig, 0.9));
    assert_eq!(value(&rig), 20.0, "it no longer follows the pointer");
    rig.release(along(&rig, 0.9));
    assert_eq!(value(&rig), 20.0);

    let mut rig = Rig::new(NumericBox::new(3.0), vec2(200.0, 28.0));
    let value = |rig: &Rig| rig.ui.get::<NumericBox>(rig.id).expect("a number").value;
    rig.press(along(&rig, 0.2));
    rig.move_to(along(&rig, 0.6));
    assert_ne!(value(&rig), 3.0);
    rig.key(Key::Escape, Modifiers::default());
    assert_eq!(value(&rig), 3.0);
    rig.move_to(along(&rig, 0.7));
    assert_eq!(value(&rig), 3.0, "it no longer follows the pointer");
}

#[test]
fn a_slider_slides_by_left_and_right_and_leaves_up_and_down_to_the_navigation() {
    use horizon_ui::controls::Slider;
    // C#: `Adjust` takes left and right, the navigator moves on up and down; a step is a twentieth of the way
    let mut rig = Rig::new(Slider::new(0.0, 100.0, 50.0), vec2(200.0, 24.0));
    fn value(rig: &Rig) -> f32 {
        rig.ui.get::<Slider>(rig.id).expect("slider").value
    }
    rig.click(rig.bounds().center());
    let start = value(&rig);
    rig.key(Key::Right, Modifiers::default());
    assert!(near(value(&rig), start + 5.0), "{}", value(&rig));
    rig.key(Key::Left, Modifiers::default());
    rig.key(Key::Left, Modifiers::default());
    assert!(near(value(&rig), start - 5.0), "{}", value(&rig));
    rig.key(Key::Up, Modifiers::default());
    rig.key(Key::Down, Modifiers::default());
    assert!(
        near(value(&rig), start - 5.0),
        "up and down do not slide it ({})",
        value(&rig)
    );
}

#[test]
fn a_paste_into_a_text_box_is_the_first_line_of_it() {
    // C# `OnPaste`: up to the first CR or LF, the rest is of no use to a text box
    let pasted = |text: &str| {
        let mut rig = Rig::new(TextBox::new(""), vec2(240.0, 36.0));
        rig.click(rig.bounds().center());
        rig.step(InputEvent::Paste(text.to_owned()));
        rig.text_box().text().to_owned()
    };
    assert_eq!(pasted("one line"), "one line");
    assert_eq!(pasted("first\nsecond\nthird"), "first");
    assert_eq!(pasted("first\r\nsecond"), "first");
    assert_eq!(pasted("first\rsecond"), "first");
    assert_eq!(pasted("first\n"), "first");
    assert_eq!(
        pasted("\nsecond"),
        "",
        "the first line is empty, and that is all there is"
    );
    assert_eq!(pasted("\r\n\r\nthird"), "");
}

#[test]
fn a_selector_and_an_option_picker_step_by_left_and_right_and_leave_up_and_down_alone() {
    use horizon_ui::dialogs::OptionPicker;
    use horizon_ui::prelude::Selector;
    let none = Modifiers::default();

    let mut rig = Rig::new(Selector::new(["one", "two", "three"]), vec2(220.0, 32.0));
    rig.ui.set_keyboard_focus(Some(rig.id));
    assert_eq!(rig.ui.focused(), Some(rig.id));
    assert_eq!(rig.ui.get::<Selector>(rig.id).unwrap().index(), 0);
    rig.key(Key::Down, none);
    rig.key(Key::Up, none);
    assert_eq!(
        rig.ui.get::<Selector>(rig.id).unwrap().index(),
        0,
        "up and down are the navigation's"
    );
    rig.key(Key::Right, none);
    assert_eq!(rig.ui.get::<Selector>(rig.id).unwrap().index(), 1);
    rig.key(Key::Left, none);
    rig.key(Key::Left, none);
    assert_eq!(
        rig.ui.get::<Selector>(rig.id).unwrap().index(),
        2,
        "left goes back, round the end"
    );

    let mut rig = Rig::new(OptionPicker::new(["a", "b", "c"]), vec2(220.0, 32.0));
    rig.ui.set_keyboard_focus(Some(rig.id));
    rig.key(Key::Down, none);
    rig.key(Key::Up, none);
    assert_eq!(rig.ui.get::<OptionPicker>(rig.id).unwrap().index(), 0);
    rig.key(Key::Right, none);
    assert_eq!(rig.ui.get::<OptionPicker>(rig.id).unwrap().index(), 1);
    rig.key(Key::Left, none);
    assert_eq!(rig.ui.get::<OptionPicker>(rig.id).unwrap().index(), 0);
}
