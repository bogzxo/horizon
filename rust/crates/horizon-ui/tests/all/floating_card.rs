//! The card that floats over a view: what its edges do to its size, how it is closed, and what of it belongs to its content.

use glam::{Vec2, vec2};
use horizon_core::{Origin, Rect};
use horizon_graphics::Font;
use horizon_input::{InputEvent, InputState, MouseButton, Phase, Pointer};
use horizon_layout::{Fill, Style};
use horizon_ui::accessibility::Role;
use horizon_ui::{Action, FloatingCard, Paint, Ui, Widget, WidgetId};

const SCREEN: Rect = Rect::new(0., 0., 1000., 700.);
const CARD: Rect = Rect::new(500., 40., 400., 300.);

/// A view that takes all the room there is.
struct View;

impl Widget for View {
    fn measure(&self, _: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn paint(&self, _: &mut Paint<'_>) {}
}

fn shown(card: FloatingCard) -> (Ui, WidgetId, WidgetId) {
    let mut ui = Ui::new();
    let card = ui.add(card);
    if let Some(style) = ui.style_mut(card) {
        style.anchor = Origin::TopLeft;
        style.pivot = Some(Origin::TopLeft);
        style.position = vec2(CARD.x, CARD.y);
        style.size = CARD.size();
    }
    let view = ui.add_child(card, View);
    if let Some(style) = ui.style_mut(view) {
        *style = Style { anchor: Origin::TopLeft, pivot: Some(Origin::TopLeft), fill: Fill::Both, ..Style::default() };
    }
    drag(&mut ui, &[]);
    (ui, card, view)
}

/// Goes through the points with the button held, and returns what the widgets had to say.
fn drag(ui: &mut Ui, points: &[Vec2]) -> Vec<(WidgetId, Action)> {
    let mut said = Vec::new();
    let steps = points.iter().enumerate().map(|(at, point)| (if at == 0 { Phase::Down } else { Phase::Move }, *point));
    let end = points.last().map(|point| (Phase::Up, *point));
    for step in steps.chain(end).map(Some).chain([None]) {
        let mut input = InputState::default();
        if let Some((phase, at)) = step {
            input.mouse = at;
            input.push(InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)));
        }
        ui.update(&input, SCREEN, 1.0 / 60.0);
        said.extend(ui.drain_actions());
    }
    said
}

fn wanted(ui: &Ui, card: WidgetId) -> Option<Vec2> {
    ui.get::<FloatingCard>(card).and_then(FloatingCard::wanted)
}

fn says(said: &[(WidgetId, Action)], card: WidgetId, what: &str) -> bool {
    said.iter().any(|(id, action)| *id == card && *action == Action::Custom(what.into()))
}

#[test]
fn its_content_stands_under_the_title_and_above_the_note() {
    let (ui, _, view) = shown(FloatingCard::new("Main"));
    let content = ui.bounds(view).expect("the view is there");
    assert!(content.y >= CARD.y + 30.0 && content.x > CARD.x && content.right() < CARD.right(), "{content:?}");
    assert!(CARD.bottom() - content.bottom() < 8.0, "nothing is below it");

    let mut card = FloatingCard::new("Main");
    card.note = "Drawn from the text alone.".into();
    let (ui, card, view) = shown(card);
    let content = ui.bounds(view).expect("the view is there");
    assert!(CARD.bottom() - content.bottom() > 20.0, "the note has room");
    let node = ui.get::<FloatingCard>(card).and_then(|card| card.access_node(CARD)).expect("a name");
    assert_eq!((node.name.as_str(), node.description.as_str()), ("Main", "Drawn from the text alone."));
    assert!(node.find(Role::Button, "Close Main").is_some());
}

#[test]
fn its_edges_make_it_larger_and_the_right_ones_stay_where_they_are() {
    let (mut ui, card, _) = shown(FloatingCard::new("Main").sized_between(vec2(200., 150.), vec2(600., 500.)));
    let corner = vec2(CARD.x + 1.0, CARD.bottom() - 1.0);
    let said = drag(&mut ui, &[corner, corner + vec2(-60., 40.)]);
    assert!(says(&said, card, FloatingCard::SIZED));
    assert_eq!(wanted(&ui, card), Some(vec2(460., 340.)));

    let left = vec2(CARD.x + 1.0, CARD.center().y);
    drag(&mut ui, &[left, left + vec2(30., 80.)]);
    assert_eq!(wanted(&ui, card), Some(vec2(370., 300.)), "the edge at the left only makes it narrower");

    drag(&mut ui, &[corner, corner + vec2(900., -900.)]);
    assert_eq!(wanted(&ui, card), Some(vec2(200., 150.)), "it never gets so small that nothing is seen");
}

#[test]
fn a_card_of_one_size_stays_as_large_as_it_is() {
    let (mut ui, card, _) = shown(FloatingCard::new("Facts").sized_between(vec2(200., 150.), vec2(200., 150.)));
    let corner = vec2(CARD.x + 1.0, CARD.bottom() - 1.0);
    let said = drag(&mut ui, &[corner, corner + vec2(-60., 40.)]);
    assert!(!says(&said, card, FloatingCard::SIZED));
    assert_eq!(wanted(&ui, card), None);
}

/// In the lower corner it grows to the top, and its close button isn't in the way of that.
#[test]
fn in_the_lower_corner_the_edge_above_makes_it_larger() {
    let mut card = FloatingCard::new("Quick Note").sized_between(vec2(200., 150.), vec2(600., 500.));
    card.sits_below = true;
    let (mut ui, card, _) = shown(card);
    let corner = vec2(CARD.x + 1.0, CARD.y + 1.0);
    drag(&mut ui, &[corner, corner + vec2(-60., -40.)]);
    assert_eq!(wanted(&ui, card), Some(vec2(460., 340.)));
    let below = vec2(CARD.center().x, CARD.bottom() - 1.0);
    drag(&mut ui, &[below, below + vec2(0., 60.)]);
    assert_eq!(wanted(&ui, card), Some(vec2(460., 340.)), "the edge below stays");
    let said = drag(&mut ui, &[FloatingCard::close_place(CARD).center()]);
    assert!(says(&said, card, FloatingCard::CLOSED));
}

#[test]
fn it_closes_when_the_button_is_let_go_over_it() {
    let (mut ui, card, _) = shown(FloatingCard::new("Main"));
    let close = FloatingCard::close_place(CARD).center();
    let said = drag(&mut ui, &[close, close + vec2(-90., 0.)]);
    assert!(!says(&said, card, FloatingCard::CLOSED), "it was let go beside it");
    let said = drag(&mut ui, &[close]);
    assert!(says(&said, card, FloatingCard::CLOSED));
    assert_eq!(wanted(&ui, card), None);
}

#[test]
fn a_card_stands_beside_what_it_is_about_and_inside_of_the_window() {
    let window = Rect::new(8., 8., 1000., 600.);
    let size = vec2(300., 400.);
    for about in [Rect::new(20., 20., 16., 16.), Rect::new(950., 40., 40., 24.), Rect::new(500., 590., 16., 16.), Rect::new(480., 300., 16., 16.)] {
        let place = FloatingCard::beside(about, size, window);
        assert_eq!(place.size(), size);
        assert!(window.contains(place.min()) && place.right() <= window.right() && place.bottom() <= window.bottom(), "{place:?}");
        assert!(place.intersection(about).is_none(), "{place:?} covers {about:?}");
    }
    let about = Rect::new(600., 300., 16., 16.);
    assert!(FloatingCard::beside(about, size, window).x > about.right(), "there is room at the right, although there is more at the left");
    let small = Rect::new(0., 0., 200., 200.);
    assert_eq!(FloatingCard::beside(Rect::new(90., 90., 10., 10.), size, small).min(), Vec2::ZERO, "its title is always there");
}
