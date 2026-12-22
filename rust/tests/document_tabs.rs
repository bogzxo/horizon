#[path = "../examples/document_tabs/model.rs"]
mod model;
use horizon::{secondary::document_ancestors, ui::controls::TextBox};
#[test]
fn rejected_transfer_keeps_edit_focus_identity_and_reordered_tabs() {
    let (mut pages, mut strip) = model::Pages::new(&[
        ("a", "same", "first"),
        ("b", "same", "second"),
        ("c", "other", "third"),
    ]);
    strip.move_tab(1, 0);
    strip.set_active(0);
    let before = strip.save_state();
    let page = pages.docs.get_mut("b").unwrap();
    page.ui
        .as_mut()
        .unwrap()
        .get_mut::<TextBox>(page.editor)
        .unwrap()
        .set_text("unsaved \u{03bb}");
    pages.detach(&mut strip, 0, None);
    assert!(pages.docs["b"].ui.is_none());
    assert_eq!(strip.len(), 2);
    pages.reclaim();
    pages.pump(&mut strip);
    pages.pump(&mut strip);
    assert_eq!(strip.save_state(), before);
    let page = &pages.docs["b"];
    let ui = page.ui.as_ref().unwrap();
    assert_eq!(ui.focused(), Some(page.editor));
    assert_eq!(
        ui.get::<TextBox>(page.editor).unwrap().text(),
        "unsaved \u{03bb}"
    );
    assert!(pages.notice.contains("unavailable"));
    let mut invalid = before.clone();
    invalid.order[0] = invalid.order[1].clone();
    assert!(!strip.restore_state(&invalid));
    assert_eq!(strip.save_state(), before);
}
#[test]
fn proxy_ancestors_are_ordered_without_launching_anything() {
    let folder = std::path::Path::new("docs").join("guide");
    assert_eq!(
        document_ancestors(folder.join("file.txt")),
        vec![folder, "docs".into()]
    );
}

#[test]
fn unavailable_secondary_does_not_steal_the_active_document() {
    let (mut pages, mut strip) =
        model::Pages::new(&[("left", "Left", "a"), ("right", "Right", "b")]);
    let initial = strip.save_state();
    pages.detach(&mut strip, 1, None);
    pages.pump(&mut strip);
    assert_eq!(strip.save_state(), initial);
}

#[test]
fn proxy_handoff_consumes_only_the_accepted_drag_and_release() {
    use horizon::{prelude::vec2, secondary::DocumentProxyDrag, ui::panels::ProxyEvent::*};
    let mut route = DocumentProxyDrag::default();
    let event = |y| Drag("work/notes.md".into(), vec2(32., y));
    assert!(matches!(
        route.route(event(12.), 10., |_, _| panic!("still inside")),
        Some(Drag(..))
    ));
    assert!(matches!(
        route.route(event(9.), 10., |_, _| false),
        Some(Drag(..))
    ));
    assert!(matches!(
        route.route(event(8.), 10., |path, at| {
            assert_eq!(path, std::path::Path::new("work/notes.md"));
            assert_eq!(at, vec2(32., 8.));
            true
        }),
        Some(Cancel)
    ));
    assert!(
        route
            .route(event(6.), 10., |_, _| panic!("duplicate handoff"))
            .is_none()
    );
    let release = || Drop("work/notes.md".into(), vec2(32., 3.));
    assert!(route.route(release(), 10., |_, _| unreachable!()).is_none());
    assert!(matches!(
        route.route(release(), 10., |_, _| unreachable!()),
        Some(Drop(..))
    ));
}

#[test]
fn a_failed_open_puts_the_edit_back_in_its_slot_with_the_tab_that_was_active() {
    use horizon::secondary::SecondaryWindowEvent::{OpenFailed, UnsupportedPlatform};
    let (mut pages, mut strip) =
        model::Pages::new(&[("a", "A", "one"), ("b", "B", "two"), ("c", "C", "three")]);
    strip.set_active(2);
    let page = pages.docs.get_mut("b").unwrap();
    page.ui
        .as_mut()
        .unwrap()
        .get_mut::<TextBox>(page.editor)
        .unwrap()
        .set_text("dirty b");
    let before = strip.save_state();
    // No queue hands the window UI straight back; that UI is what a host that failed to open one returns.
    pages.detach(&mut strip, 1, None);
    assert_eq!(strip.len(), 2);
    let Some(UnsupportedPlatform { tag, ui }) = pages.events("b").pop() else {
        panic!("the portable fallback says so at once");
    };
    assert!(pages.settle(
        &mut strip,
        "b",
        OpenFailed {
            tag,
            error: "no window".into(),
            ui
        }
    ));
    assert_eq!(
        strip.save_state(),
        before,
        "slot, order and active tab as before"
    );
    let page = &pages.docs["b"];
    assert_eq!(page.ui.as_ref().unwrap().focused(), Some(page.editor));
    assert_eq!(
        page.ui
            .as_ref()
            .unwrap()
            .get::<TextBox>(page.editor)
            .unwrap()
            .text(),
        "dirty b"
    );
    assert!(pages.notice.contains("no window"));
    assert!(page.window_id.is_none());
}

#[test]
fn folder_navigation_resolves_owned_temporary_data_without_launch() {
    let base = std::env::temp_dir().join(format!("horizon-doc-tabs-{}", std::process::id()));
    let nested = base.join("docs").join("notes");
    std::fs::create_dir_all(&nested).unwrap();
    let file = nested.join("today.txt");
    std::fs::write(&file, "hello").unwrap();

    let ancestors = document_ancestors(&file);
    assert_eq!(ancestors.first(), Some(&nested));
    assert!(ancestors.contains(&base.join("docs")));
    assert!(ancestors.contains(&base));

    // Cleanup owned temp data.
    let _ = std::fs::remove_file(&file);
    let _ = std::fs::remove_dir_all(&base);
}
#[test]
fn tearoff_reclaim_restores_dirty_text_and_active_slot() {
    let (mut pages, mut strip) =
        model::Pages::new(&[("a", "A", "one"), ("b", "B", "two"), ("c", "C", "three")]);
    strip.move_tab(2, 0); // c,a,b
    strip.set_active(1); // a active
    let before = strip.save_state();

    // Edit active page then tear it off (unsupported host path returns UI to model on pump).
    let active = strip.active_tab().unwrap().id.clone();
    let editor = pages.docs[&active].editor;
    pages
        .docs
        .get_mut(&active)
        .unwrap()
        .ui
        .as_mut()
        .unwrap()
        .get_mut::<TextBox>(editor)
        .unwrap()
        .set_text("dirty active");
    let active_index = strip.tabs().iter().position(|t| t.id == active).unwrap();
    pages.detach(&mut strip, active_index, None);
    assert!(pages.docs[&active].ui.is_none());

    // Reclaim closes outstanding windows and pump settles returned UI.
    pages.reclaim();
    pages.pump(&mut strip);

    assert_eq!(strip.save_state(), before);
    let page = &pages.docs[&active];
    let ui = page.ui.as_ref().unwrap();
    assert_eq!(ui.focused(), Some(page.editor));
    assert_eq!(
        ui.get::<TextBox>(page.editor).unwrap().text(),
        "dirty active"
    );
    assert!(pages.notice.contains("unavailable") || pages.notice.contains("Reattached"));
}

fn edit(pages: &mut model::Pages, id: &str, text: &str) -> horizon::ui::WidgetId {
    let page = pages.docs.get_mut(id).unwrap();
    let editor = page.editor;
    page.ui
        .as_mut()
        .unwrap()
        .get_mut::<TextBox>(editor)
        .unwrap()
        .set_text(text);
    editor
}

#[test]
fn two_dirty_tabs_torn_off_one_after_the_other_each_come_back_with_their_own_text() {
    let (mut pages, mut strip) =
        model::Pages::new(&[("a", "A", "one"), ("b", "B", "two"), ("c", "C", "three")]);
    let before = strip.save_state();
    let a = edit(&mut pages, "a", "dirty A");
    let c = edit(&mut pages, "c", "dirty C");

    strip.set_active(0);
    pages.detach(&mut strip, 0, None);
    pages.pump(&mut strip);
    let at = strip.tabs().iter().position(|t| t.id == "c").unwrap();
    strip.set_active(at);
    pages.detach(&mut strip, at, None);
    pages.pump(&mut strip);

    assert_eq!(
        strip.save_state().order,
        before.order,
        "ids and order as they were"
    );
    assert_eq!(
        strip.active_tab().unwrap().id,
        "c",
        "the last tab used is the active one"
    );
    let (ui_a, ui_c) = (
        pages.docs["a"].ui.as_ref().unwrap(),
        pages.docs["c"].ui.as_ref().unwrap(),
    );
    assert_eq!(ui_a.get::<TextBox>(a).unwrap().text(), "dirty A");
    assert_eq!(ui_c.get::<TextBox>(c).unwrap().text(), "dirty C");
    assert_eq!(ui_a.focused(), Some(a));
    assert_eq!(ui_c.focused(), Some(c));
    assert!(
        pages
            .docs
            .values()
            .all(|p| p.window_id.is_none() && p.last_close.is_none())
    );
    assert_eq!(
        pages.docs["b"]
            .ui
            .as_ref()
            .unwrap()
            .get::<TextBox>(pages.docs["b"].editor)
            .unwrap()
            .text(),
        "two",
        "the tab nobody touched is untouched"
    );
}

#[test]
fn a_detached_tab_may_get_its_own_window_title_that_is_gone_when_it_returns() {
    let (mut pages, mut strip) = model::Pages::new(&[("a", "Same", "x"), ("b", "Same", "y")]);
    pages.docs.get_mut("b").unwrap().window_title = Some("document-tabs-b-probe".into());
    pages.detach(&mut strip, 1, None);
    pages.pump(&mut strip);
    let page = &pages.docs["b"];
    assert!(page.window_title.is_none(), "one use only");
    assert_eq!(page.title, "Same", "the tab keeps its own title");
    assert_eq!(strip.tabs()[1].label, "Same");
}
