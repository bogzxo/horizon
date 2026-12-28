//! The column of icons at the edge of a window: where they stand, how one is picked, and what a screen reader hears.

use glam::Vec2;
use horizon_core::{Origin, Rect};
use horizon_input::{InputEvent, InputState, Key, MouseButton, Phase, Pointer};
use horizon_layout::{Fill, Style};
use horizon_ui::accessibility::Role;
use horizon_ui::controls::{Rail, RailEntry};
use horizon_ui::look::{Icon, height, width};
use horizon_ui::{Action, Ui, Widget, WidgetId};

const SCREEN: Rect = Rect::new(0., 0., width::RAIL, 600.);

fn entries() -> Vec<RailEntry> {
    vec![
        RailEntry::new(Icon::FILES, "Explorer").with_keys("Ctrl+Shift+E"),
        RailEntry::new(Icon::SEARCH, "Search"),
        RailEntry::new(Icon::GEAR, "Settings").at_foot(),
    ]
}

fn shown() -> (Ui, WidgetId) {
    let mut ui = Ui::new();
    let rail = ui.add(Rail::new(entries()));
    if let Some(style) = ui.style_mut(rail) {
        *style = Style { anchor: Origin::TopLeft, pivot: Some(Origin::TopLeft), fill: Fill::Both, ..Style::default() };
    }
    send(&mut ui, &[]);
    (ui, rail)
}

fn send(ui: &mut Ui, events: &[InputEvent]) -> Vec<Action> {
    let mut said = Vec::new();
    for event in events.iter().map(Some).chain([None]) {
        let mut input = InputState::default();
        if let Some(event) = event {
            if let InputEvent::Pointer(pointer) = event {
                input.mouse = pointer.position;
            }
            input.push(event.clone());
        }
        ui.update(&input, SCREEN, 1.0 / 60.0);
        said.extend(ui.drain_actions().into_iter().map(|(_, action)| action));
    }
    said
}

fn click(from: Vec2, to: Vec2) -> [InputEvent; 3] {
    [(Phase::Down, from), (Phase::Move, to), (Phase::Up, to)]
        .map(|(phase, at)| InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)))
}

#[test]
fn the_views_stand_at_the_top_and_the_gear_at_the_foot() {
    let rail = Rail::new(entries());
    let [explorer, search, gear] = [0, 1, 2].map(|entry| rail.place_of(SCREEN, entry));
    assert!(explorer.y >= SCREEN.y && search.y > explorer.bottom());
    assert!(gear.bottom() <= SCREEN.bottom() && gear.bottom() > SCREEN.bottom() - height::RAIL);
}

#[test]
fn a_press_picks_an_entry_unless_it_is_let_go_elsewhere() {
    let (mut ui, rail) = shown();
    let [explorer, search] = [0, 1].map(|entry| ui.get::<Rail>(rail).unwrap().place_of(SCREEN, entry).center());
    assert_eq!(send(&mut ui, &click(search, search)), [Action::Selected(1)]);
    assert_eq!(send(&mut ui, &click(search, explorer)), []);
    assert_eq!(ui.focused(), None, "the view that opens takes the keyboard");
}

#[test]
fn the_keys_go_round_and_pick() {
    let (mut ui, rail) = shown();
    ui.set_focus(Some(rail));
    let keys = |keys: &[Key]| keys.iter().map(|key| InputEvent::key(*key, true)).collect::<Vec<_>>();
    assert_eq!(send(&mut ui, &keys(&[Key::Down, Key::Enter])), [Action::Selected(1)]);
    assert_eq!(send(&mut ui, &keys(&[Key::Down, Key::Down, Key::Space])), [Action::Selected(0)]);
    assert_eq!(send(&mut ui, &keys(&[Key::Up, Key::Enter])), [Action::Selected(2)]);
}

#[test]
fn it_says_which_view_is_open_and_what_waits_in_another() {
    let (mut ui, rail) = shown();
    Rail::choose(&mut ui, rail, Some(0));
    Rail::say(&mut ui, rail, 1, "3");
    let node = ui.get::<Rail>(rail).unwrap().access_node(SCREEN).expect("a node");
    assert!(node.role == Role::TabList && node.nameless().is_empty());
    let said: Vec<_> = node.children.iter().map(|entry| (entry.name.as_str(), entry.value.as_str(), entry.is_selected)).collect();
    assert_eq!(said, [("Explorer", "", true), ("Search", "3", false), ("Settings", "", false)]);
    assert_eq!((node.children[0].keys.as_str(), node.children[2].place), ("Ctrl+Shift+E", Some((2, 3))));
    let tip = ui.get::<Rail>(rail).unwrap().tooltip_at(SCREEN, node.children[0].bounds.center());
    assert_eq!(tip.as_deref(), Some("Explorer (Ctrl+Shift+E)"));
}
