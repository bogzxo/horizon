//! Floating windows and their stack, rooms between the lines, numbers that can be held, the design-system
//! controls.

use glam::{Vec2, vec2};
use horizon_core::Origin;
use horizon_core::{Color, Rect};
use horizon_graphics::Font;
use horizon_input::{InputEvent, InputState, Key, Modifiers, MouseButton, Phase, Pointer};
use horizon_layout::{Fill, Style};
use horizon_ui::controls::{Button, TextBox};
use horizon_ui::editor::{CodeEditor, ROOM_MAX_SHARE};
use horizon_ui::look::{Icon, Variant, height, space};
use horizon_ui::theme::contrast_ratio;
use horizon_ui::{
    Action, FloatingWindow, ListRow, Paint, Theme, Ui, Widget, WindowSize, WindowStack,
};

const SCREEN: Rect = Rect::new(0., 0., 1440., 900.);

fn frame(ui: &mut Ui, events: &[InputEvent]) {
    let mut input = InputState::default();
    for event in events {
        input.push(event.clone());
    }
    ui.update(&input, SCREEN, 1.0 / 60.0);
}

fn settle(ui: &mut Ui, windows: &mut WindowStack) {
    for _ in 0..40 {
        frame(ui, &[]);
        windows.update(ui);
    }
}

fn key(key: Key) -> InputEvent {
    InputEvent::Key {
        key,
        down: true,
        repeat: false,
    }
}

fn click(at: Vec2) -> [InputEvent; 2] {
    [Phase::Down, Phase::Up]
        .map(|phase| InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)))
}

/// A body that takes whatever room it is given, as lists and pages do.
struct Greedy;

impl Widget for Greedy {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn paint(&self, _ctx: &mut Paint<'_>) {}
}

#[test]
fn a_body_that_takes_all_the_room_stays_under_the_header() {
    let mut ui = Ui::new();
    let mut windows = WindowStack::new();
    let mut window_with_body = |size| {
        let window = ui.add(
            FloatingWindow::new("About")
                .with_size(size)
                .with_body_padding(0.0),
        );
        let fill = Style {
            anchor: Origin::TopLeft,
            pivot: Some(Origin::TopLeft),
            fill: Fill::Both,
            ..Style::default()
        };
        ui.set_style(window, fill);
        let body = ui.add_child(window, Greedy);
        ui.set_style(body, fill);
        (window, body)
    };
    let (window, body) = window_with_body(WindowSize::Small);
    windows.open(&mut ui, window);
    settle(&mut ui, &mut windows);

    let card = ui.get::<FloatingWindow>(window).unwrap().card(SCREEN);
    let body_bounds = ui.bounds(body).unwrap();
    assert_eq!(body_bounds.y, card.y + height::BAR, "under the header of {card:?}");
    assert_eq!(
        body_bounds.bottom(),
        card.bottom(),
        "down to the foot of {card:?}"
    );
    assert_eq!((body_bounds.x, body_bounds.width), (card.x, card.width));
}

#[test]
fn contents_with_a_head_of_their_own_fill_the_card_and_are_moved_by_it() {
    let mut ui = Ui::new();
    let mut windows = WindowStack::new();
    let window = ui.add(
        FloatingWindow::new("Settings")
            .with_size(WindowSize::Medium)
            .with_fixed_height(500.0)
            .with_own_head()
            .with_resizable(vec2(300.0, 200.0)),
    );
    let fill = Style {
        anchor: Origin::TopLeft,
        pivot: Some(Origin::TopLeft),
        fill: Fill::Both,
        ..Style::default()
    };
    ui.set_style(window, fill);
    let body = ui.add_child(window, Greedy);
    ui.set_style(body, fill);
    windows.open(&mut ui, window);
    settle(&mut ui, &mut windows);
    let card = |ui: &Ui| ui.get::<FloatingWindow>(window).unwrap().card(SCREEN);
    let was = card(&ui);
    assert_eq!(ui.bounds(body), Some(was));

    // The window has no cross there, so a press on that place is for the contents.
    frame(&mut ui, &click(vec2(was.right() - 24.0, was.y + 22.0)));
    settle(&mut ui, &mut windows);
    assert_eq!(windows.top(&ui), Some(window));

    let (from, to) = (was.min() + vec2(200.0, 20.0), was.min() + vec2(240.0, 50.0));
    let at = |phase, place| [InputEvent::Pointer(Pointer::mouse(phase, place, MouseButton::Left))];
    frame(&mut ui, &at(Phase::Down, from));
    frame(&mut ui, &at(Phase::Move, to));
    frame(&mut ui, &at(Phase::Up, to));
    settle(&mut ui, &mut windows);
    assert_eq!(card(&ui), was.translate(vec2(40.0, 30.0)));

    frame(&mut ui, &[key(Key::Escape)]);
    settle(&mut ui, &mut windows);
    assert_eq!(windows.top(&ui), None);
}

#[test]
fn a_window_is_centred_fits_its_contents_and_traps_the_keyboard() {
    let mut ui = Ui::new();
    let mut windows = WindowStack::new();
    let behind = ui.add(Button::new("Behind"));
    let window = ui.add(
        FloatingWindow::new("Publish Game")
            .with_size(WindowSize::Medium)
            .with_footer_button("Cancel", Variant::Secondary, 1)
            .with_footer_button("Publish", Variant::Primary, 2),
    );
    let body = ui.add_child(window, Button::new("Body"));
    windows.open(&mut ui, window);
    settle(&mut ui, &mut windows);

    let card = ui.get::<FloatingWindow>(window).unwrap().card(SCREEN);
    assert_eq!(card.width, 800.0);
    assert!((card.center().x - SCREEN.center().x).abs() <= 1.0);
    let body_bounds = ui.bounds(body).unwrap();
    assert!(card.contains(body_bounds.min()) && card.contains(body_bounds.max() - 1.0));
    assert!(
        card.height < SCREEN.height * 0.8,
        "fits its contents: {card:?}"
    );
    assert!(card.height >= body_bounds.height + height::BAR + height::FOOT);
    assert!(ui.is_modal(window));
    assert!(ui.focused().is_some_and(|id| id == window || id == body));
    assert_ne!(ui.hit_test(vec2(4., 4.)), Some(behind), "the scrim covers");

    // The primary button is the last, at the right.
    let publish = ui
        .get::<FloatingWindow>(window)
        .unwrap()
        .footer_button_rect(SCREEN, 1)
        .unwrap();
    // All that stands at the edge of a panel has the same distance from it.
    assert_eq!(publish.right(), card.right() - space::EDGE);
    let _ = ui.drain_actions().count();
    frame(&mut ui, &click(publish.center()));
    assert!(ui.drain_actions().any(|(_, a)| a == Action::Command(2)));
}

#[test]
fn escape_clears_a_search_first_then_closes_only_the_top_window() {
    let mut ui = Ui::new();
    let mut windows = WindowStack::new();
    let below = ui.add(FloatingWindow::new("Settings"));
    let above = ui.add(FloatingWindow::new("Extensions"));
    let search = ui.add_child(above, TextBox::search("Search"));
    windows.open(&mut ui, below);
    windows.open(&mut ui, above);
    settle(&mut ui, &mut windows);
    assert!(ui.z(above) > ui.z(below));
    ui.set_focus(Some(search));
    frame(&mut ui, &[InputEvent::Text("py".into())]);
    assert_eq!(ui.get::<TextBox>(search).unwrap().text(), "py");

    frame(&mut ui, &[key(Key::Escape)]);
    assert_eq!(ui.get::<TextBox>(search).unwrap().text(), "");
    assert_eq!(windows.top(&ui), Some(above));

    frame(&mut ui, &[key(Key::Escape)]);
    assert_eq!(windows.top(&ui), Some(below));
    // It leaves over 140 ms and is then hidden.
    windows.update(&mut ui);
    assert!(ui.is_visible(above));
    settle(&mut ui, &mut windows);
    assert!(!ui.is_visible(above));
    assert_eq!(windows.windows(), [below]);
}

#[test]
fn a_press_on_the_scrim_closes_a_window_without_changes_only() {
    let mut ui = Ui::new();
    let mut windows = WindowStack::new();
    let window = ui.add(FloatingWindow::new("What's Changed").with_size(WindowSize::Small));
    windows.open(&mut ui, window);
    settle(&mut ui, &mut windows);
    ui.get_mut::<FloatingWindow>(window)
        .unwrap()
        .set_modified(true);
    frame(&mut ui, &click(vec2(10., 10.)));
    assert!(ui.get::<FloatingWindow>(window).unwrap().is_open());
    ui.get_mut::<FloatingWindow>(window)
        .unwrap()
        .set_modified(false);
    frame(&mut ui, &click(vec2(10., 10.)));
    assert!(!ui.get::<FloatingWindow>(window).unwrap().is_open());
    settle(&mut ui, &mut windows);
    assert!(windows.is_empty());

    // And it can be opened again.
    windows.open(&mut ui, window);
    settle(&mut ui, &mut windows);
    assert!(ui.is_visible(window));
    assert_eq!(ui.get::<FloatingWindow>(window).unwrap().presence(), 1.0);
}

#[test]
fn design_system_controls_are_consistent_and_readable() {
    for variant in [
        Variant::Primary,
        Variant::Go,
        Variant::Danger,
        Variant::Secondary,
        Variant::Ghost,
    ] {
        assert_eq!(Button::new("Go").with_variant(variant).variant(), variant);
    }
    // One with nothing but an icon has no look of its own, it is a button of a bar of tools without a text.
    let icon = Button::icon_tool(Icon::CLOSE);
    assert_eq!((icon.variant(), icon.icon()), (Variant::Ghost, Some(Icon::CLOSE)));
    assert!(!icon.is_focusable());
    assert_eq!(ListRow::HEIGHT, 24.0);

    for theme in [Theme::dark(), Theme::light()] {
        let quiet = theme.quiet_chrome();
        let surface = theme.surface.with_alpha(1.0);
        assert!(contrast_ratio(quiet.title, surface) >= 4.5);
        assert!(contrast_ratio(theme.diff_edge(true), surface) >= 3.0);
        assert!(contrast_ratio(theme.diff_edge(false), surface) >= 3.0);
        assert_ne!(theme.diff_add(), theme.diff_remove());
        assert!((0..3).all(|axis| contrast_ratio(theme.axis(axis), surface) >= 3.0));
        assert!(theme.scrim().a > 0.0 && theme.scrim() != Color::TRANSPARENT);
    }
}

fn editor_ui(text: &str) -> (Ui, horizon_ui::WidgetId) {
    let mut ui = Ui::new();
    let editor = ui.add(CodeEditor::new(text));
    frame(&mut ui, &[]);
    paint(&mut ui);
    ui.set_focus(Some(editor));
    frame(&mut ui, &[]);
    (ui, editor)
}

fn paint(ui: &mut Ui) {
    let mut canvas = horizon_graphics::Canvas::new();
    ui.draw(&mut canvas, 1.0);
}

#[test]
fn a_room_opens_between_two_lines_takes_the_keys_and_folds_away_on_escape() {
    let text = (0..80)
        .map(|i| format!("let a{i} = {i};\n"))
        .collect::<String>();
    let (mut ui, id) = editor_ui(&text);
    let inner = CodeEditor::new("let peeked = 1;");
    assert!(
        ui.get_mut::<CodeEditor>(id)
            .unwrap()
            .open_room(3, 10_000.0, inner)
    );
    for _ in 0..3 {
        frame(&mut ui, &[]);
        paint(&mut ui);
    }
    let bounds = ui.bounds(id).unwrap();
    let font = horizon_graphics::Font::mono();
    let editor = ui.get::<CodeEditor>(id).unwrap();
    assert_eq!(editor.room_line(), Some(3));
    let room = editor.room_bounds(bounds, &font).unwrap();
    assert!(
        room.height <= bounds.height * ROOM_MAX_SHARE + 0.5,
        "{room:?}"
    );
    assert!(room.height >= editor.effective_line_height(&font));
    assert!(editor.room_has_focus());

    frame(&mut ui, &[InputEvent::Text("x".into())]);
    let editor = ui.get_mut::<CodeEditor>(id).unwrap();
    assert_eq!(
        editor.document().text(),
        text,
        "typing goes into the room, not the code"
    );
    let peeked = editor.room_content_mut::<CodeEditor>().unwrap();
    assert!(peeked.document().text().contains('x'));
    // There is no room inside a room.
    assert!(!peeked.open_room(0, 100.0, Button::new("No")));

    frame(&mut ui, &[key(Key::Escape)]);
    let editor = ui.get_mut::<CodeEditor>(id).unwrap();
    assert!(!editor.room_is_open());
    assert!(editor.take_room_closed());
    assert_eq!(editor.block_spaces().len(), 0);
}

#[test]
fn alt_drag_on_a_number_is_one_undo_step_within_its_range() {
    let text = "let jump: int in 0 to 360 = 340;\n";
    let (mut ui, id) = editor_ui(text);
    let bounds = ui.bounds(id).unwrap();

    // Find the number by asking where the editor puts the caret.
    let number = text.find("340").unwrap();
    let editor = ui.get_mut::<CodeEditor>(id).unwrap();
    let mut start = None;
    'search: for y in (0..40).step_by(4) {
        for x in (40..600).step_by(3) {
            let at = bounds.min() + vec2(x as f32, y as f32);
            if editor
                .text_position_at(at)
                .is_some_and(|p| p.line == 0 && p.column == number + 1)
            {
                start = Some(at);
                break 'search;
            }
        }
    }
    let start = start.expect("the number is on screen");

    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let drag = |ui: &mut Ui, phase: Phase, at: Vec2| {
        frame(
            ui,
            &[
                InputEvent::Modifiers(alt),
                InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)),
            ],
        );
    };
    drag(&mut ui, Phase::Down, start);
    drag(&mut ui, Phase::Move, start + vec2(10.0, 0.0));
    assert!(
        ui.get::<CodeEditor>(id)
            .unwrap()
            .document()
            .text()
            .contains("= 345;")
    );
    drag(&mut ui, Phase::Move, start + vec2(400.0, 0.0));
    assert!(
        ui.get::<CodeEditor>(id)
            .unwrap()
            .document()
            .text()
            .contains("= 360;"),
        "stopped by its range"
    );
    drag(&mut ui, Phase::Up, start + vec2(400.0, 0.0));
    let editor = ui.get_mut::<CodeEditor>(id).unwrap();
    let last = editor.take_scrubbed_number().unwrap();
    assert!(last.done && last.value == 360.0 && last.length == 3);
    editor.document_mut().undo();
    assert_eq!(editor.document().text(), text, "the whole drag is one step");
}

#[test]
fn keyboard_events_keep_their_meaning_outside_a_room() {
    let (mut ui, id) = editor_ui("abc");
    frame(&mut ui, &[InputEvent::Text("z".into())]);
    assert!(
        ui.get::<CodeEditor>(id)
            .unwrap()
            .document()
            .text()
            .contains('z')
    );
    frame(&mut ui, &[key(Key::Escape)]);
    assert!(!ui.get_mut::<CodeEditor>(id).unwrap().take_room_closed());
}
