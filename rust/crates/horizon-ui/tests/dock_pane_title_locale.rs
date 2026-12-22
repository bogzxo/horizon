//! Pane titles of the dock host are resolved where they are painted, as C# `DockWorkspace.Resolve(pane.Title)`
//! does for the tab strip, the group header, the floating title and the drag label: the authored `@key` stays in
//! the pane view and a language change reaches the next paint with no edit to the host. Titles that are not keys
//! (user files, pane contents) are painted as they are.

use horizon_content::{Localization, MemorySource};
use horizon_core::{Origin, Rect};
use horizon_docking::{DockPane, DockSide};
use horizon_graphics::Canvas;
use horizon_input::InputState;
use horizon_layout::Style;
use horizon_ui::dock_widget::{DockHost, DockPaneView};
use horizon_ui::localization::LocaleSnapshot;
use horizon_ui::{Ui, WidgetId};

const SCREEN: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);

fn language(texts: &str) -> LocaleSnapshot {
    let source = MemorySource::from_embedded(&[(
        "lang/xx.hor",
        format!("let strings = {{ {texts} }};").as_bytes(),
    )])
    .expect("source");
    let mut loaded = Localization::new();
    loaded
        .load_from_source(&source, "lang", "xx")
        .expect("language");
    loaded.snapshot()
}

fn english() -> LocaleSnapshot {
    language(r#"a: "Alpha", b: "Beta", c: "Gamma", d: "Delta""#)
}

fn other() -> LocaleSnapshot {
    language(r#"a: "Un", b: "Deux", c: "Trois", d: "Quatre""#)
}

/// A host with `a` and `b` as tabs of one group, `d` docked on its own and `c` floating, titled `titles`.
fn scene(titles: [&str; 4]) -> (Ui, WidgetId) {
    let mut dock = DockHost::new();
    for (id, side, title) in [
        ("a", DockSide::Left, titles[0]),
        ("b", DockSide::Left, titles[1]),
        ("d", DockSide::Right, titles[3]),
        ("c", DockSide::Right, titles[2]),
    ] {
        let mut pane = DockPane::new(id);
        pane.default_side = side;
        pane.default_ratio = 0.5;
        dock.register_pane(pane, DockPaneView::new(id, title))
            .expect("register");
    }
    assert!(dock.dock_to("b", DockSide::Center, Some("a"), 0.5));
    assert!(dock.workspace_mut().float_pane("c", None));
    let mut ui = Ui::new();
    let id = ui.add(dock);
    ui.set_style(
        id,
        Style {
            size: glam::vec2(700.0, 500.0),
            anchor: Origin::TopLeft,
            pivot: Some(Origin::TopLeft),
            ..Style::default()
        },
    );
    ui.update(&InputState::default(), SCREEN, 1.0 / 60.0);
    (ui, id)
}

/// How many primitives the host paints: a glyph is one each, so a title of another length paints another count.
fn painted(ui: &mut Ui) -> usize {
    ui.update(&InputState::default(), SCREEN, 1.0 / 60.0);
    let mut canvas = Canvas::new();
    ui.draw(&mut canvas, 1.0);
    canvas.len()
}

#[test]
fn the_scene_has_tabs_a_single_header_and_a_floating_title_to_paint() {
    let (ui, id) = scene(["a", "b", "c", "d"]);
    let host = ui.get::<DockHost>(id).expect("host");
    let workspace = host.workspace();
    assert!(
        workspace
            .arranged_groups()
            .iter()
            .any(|g| g.tabs.len() == 2),
        "a tab strip"
    );
    assert!(
        workspace
            .arranged_groups()
            .iter()
            .any(|g| g.tabs.len() <= 1 && g.active_pane_id.as_deref() == Some("d")),
        "a header"
    );
    assert_eq!(workspace.arranged_floating().len(), 1, "a floating title");
}

#[test]
fn tab_header_and_floating_titles_paint_what_their_keys_resolve_to_and_the_key_stays() {
    let (mut keyed, key_id) = scene(["@a", "@b", "@c", "@d"]);
    let (mut plain, _) = scene(["Alpha", "Beta", "Gamma", "Delta"]);
    let literal = painted(&mut plain);

    let unresolved = painted(&mut keyed);
    assert_ne!(unresolved, literal, "with no language the key is shown");

    keyed.set_locale(Some(english()));
    assert_eq!(
        painted(&mut keyed),
        literal,
        "tabs, header and floating title read as the text"
    );

    keyed.set_locale(Some(other()));
    assert_ne!(painted(&mut keyed), literal, "a language change repaints");

    keyed.set_locale(None);
    assert_eq!(
        painted(&mut keyed),
        unresolved,
        "no language is the authored key again"
    );

    let host = keyed.get::<DockHost>(key_id).expect("host");
    assert_eq!(
        host.workspace().arranged_groups().len(),
        painted_groups(&keyed, key_id),
        "geometry does not depend on the language"
    );
}

fn painted_groups(ui: &Ui, id: WidgetId) -> usize {
    ui.get::<DockHost>(id)
        .expect("host")
        .workspace()
        .arranged_groups()
        .len()
}

#[test]
fn a_ui_dictionary_takes_precedence_over_the_game_language() {
    let (mut keyed, _) = scene(["@a", "@b", "@c", "@d"]);
    let (mut plain, _) = scene(["Alpha", "Beta", "Gamma", "Delta"]);
    let literal = painted(&mut plain);
    keyed.set_locale(Some(other()));
    keyed.set_strings(Some(english()));
    assert_eq!(painted(&mut keyed), literal);
}

#[test]
fn a_title_that_is_not_a_key_is_painted_as_it_is() {
    // a user's file name and a doubled `@` are not looked up
    let (mut a, _) = scene(["notes.txt", "@@b", "c", "d"]);
    let (mut b, _) = scene(["notes.txt", "@@b", "c", "d"]);
    b.set_locale(Some(english()));
    assert_eq!(painted(&mut a), painted(&mut b));
}
