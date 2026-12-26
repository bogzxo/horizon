//! HIDL key and screen behavior from UIScriptedLayoutTests and UIScriptedScreensTests.
use horizon_ui::{
    Action, Ui,
    controls::Label,
    layout_script::{
        KeyChord, LayoutOptions, LayoutSource, RuntimeOwner, ScriptedLayout, ScriptedScreens,
        SharedOwner, read,
    },
    panels::{Panel, TabPanel},
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[test]
fn modifiers_fallback_and_failure_are_handled_by_the_live_script() {
    let mut ui = Ui::new();
    let mut view = ScriptedLayout::load(
        &mut ui,
        r#"
 let log = compositor.label({text:""});
 func on_key(layout, key, shift, alt) {
     log.text = log.text + "/" + key;
     if (key == "up") { let invalid = compositor.label({intro:"invalid"}); }
     return key == "alt+shift+z";
 }
 "#,
        "keys.hor",
        LayoutOptions::default(),
    )
    .unwrap();
    let id = view.get("log").unwrap();
    let text = |ui: &Ui| read::<Label>(ui, id).unwrap().text().to_owned();
    assert!(!view.press(&mut ui, "left", true, false, false));
    assert_eq!(text(&ui), "/shift+left/left");
    assert!(view.press(&mut ui, "z", true, true, false));
    assert_eq!(text(&ui), "/shift+left/left/alt+shift+z");
    let before = text(&ui);
    assert!(!view.press(&mut ui, "up", false, false, false));
    assert!(view.failed());
    assert_eq!(text(&ui), before);
    assert!(!view.press(&mut ui, "z", true, true, false));
    assert_eq!(text(&ui), before);
    assert_eq!(
        KeyChord::new("pgup", false, false, false)
            .unwrap()
            .script_name(),
        "page_up"
    );
}

/// A layout that makes its rows anew over and over, while the program takes the old ones away.
#[test]
fn rows_that_are_gone_leave_no_handlers() {
    let mut ui = Ui::new();
    let mut view = ScriptedLayout::load(
        &mut ui,
        r#"
 let log = compositor.label({text:""});
 let panel = compositor.panel({});
 func rows() {
     let all = [];
     for (i in [1, 2, 3]) { all.push({ title: "row " + i, action: func() { log.text = "row " + i; } }); }
     return all;
 }
 func on_key(layout, key) {
     if (key != "a") { return false; }
     for (row in rows()) { compositor.button({ parent: panel, label: row.title, on_pressed: row.action }); }
     return true;
 }
 "#,
        "rows.hor",
        LayoutOptions::default(),
    )
    .unwrap();
    let panel = view.get("panel").unwrap();
    let widgets = view.layout().layers.len();
    for _ in 0..200 {
        for row in ui.children(panel).unwrap().to_vec() {
            ui.remove(row);
        }
        assert!(view.press(&mut ui, "a", false, false, false), "{:?}", view.error());
    }
    assert_eq!(view.bindings().len(), 3);
    assert_eq!(view.layout().layers.len(), widgets);
    // Those that are there still answer.
    let last = *ui.children(panel).unwrap().last().unwrap();
    assert!(view.dispatch(&mut ui, [(last, Action::Pressed)]).is_empty());
    let log = view.get("log").unwrap();
    assert_eq!(read::<Label>(&ui, log).unwrap().text(), "row 3");
}

#[test]
fn failed_view_and_page_roll_back_without_notifications_or_leftovers() {
    for page in [false, true] {
        let mut ui = Ui::new();
        let problems = Rc::new(RefCell::new(Vec::<String>::new()));
        let log = problems.clone();
        let mut screens = ScriptedScreens::<u8>::new(move |s| log.borrow_mut().push(s), |_| {});
        let owner: SharedOwner = Rc::new(RefCell::new(RuntimeOwner::new("script")));
        assert!(screens.forget_owner(&mut ui, &owner).is_empty());
        let bad = LayoutSource::new(
            r#"let old = compositor.label({text:"temporary"}); let bad = compositor.label({intro:"invalid"});"#,
            "missing.hor",
        );
        let parent = if page {
            ui.add(TabPanel::new())
        } else {
            ui.add(Panel::new())
        };
        if page {
            let count = Rc::new(Cell::new(0));
            let touched = count.clone();
            let tabs = ui.get::<TabPanel>(parent).unwrap().tabs().to_vec();
            assert!(
                screens
                    .make_page(
                        &mut ui,
                        &owner,
                        "Notes",
                        bad,
                        parent,
                        Box::new(move || touched.set(touched.get() + 1))
                    )
                    .is_none()
            );
            assert_eq!(ui.get::<TabPanel>(parent).unwrap().tabs(), tabs);
            assert_eq!(count.get(), 0);
            assert_eq!(screens.pages().count(), 0);
        } else {
            assert!(
                screens
                    .make_view(&mut ui, &owner, "notes", 1, bad, parent, None)
                    .is_none()
            );
            assert!(screens.view(&1, "notes").is_none());
        }
        assert!(ui.children(parent).unwrap().is_empty());
        assert!(!screens.any());
        assert_eq!(problems.borrow().len(), 1);
        assert!(problems.borrow()[0].contains("script"));
    }
}

#[test]
fn shipped_title_starts_at_leading_edge_without_explicit_stack_options() {
    use glam::Vec2;
    use horizon_core::Rect;
    use horizon_input::InputState;
    use horizon_ui::menus::MenuBar;
    let mut ui = Ui::new();
    let source = include_str!("../../../../../samples/HelloDesktopApp/Assets/notes.layout.hor");
    let layout =
        ScriptedLayout::load(&mut ui, source, "notes.layout.hor", LayoutOptions::default()).unwrap();
    let menu = layout.get("menu").unwrap();
    let bar = ui.get_mut::<MenuBar>(menu).unwrap();
    let file = bar.add_menu_title("File");
    bar.add_item_action(file, "Clear", 1, "");
    for width in [960., 720.] {
        ui.update(
            &InputState::default(),
            Rect::new(0., 0., width, 600.),
            0.016,
        );
        let rect = ui.bounds(menu).unwrap();
        assert_eq!(
            ui.hit_test(Vec2::new(55., rect.center().y)),
            Some(menu),
            "{rect:?}"
        );
    }
}

#[test]
fn what_a_script_does_with_a_new_size_is_seen_while_the_panel_comes_in() {
    use horizon_core::Rect;
    use horizon_input::InputState;
    use horizon_ui::visual::Intro;
    let mut ui = Ui::new();
    let source = r#"
compositor.design({ size: vec(1600, 900), fit: "contain" });
let panel = compositor.stack({ padding: 24, spacing: 14, intro: "pop", intro_time: 0.3 });
let title = compositor.label({ parent: panel, text: "Bits and pieces", text_scale: 0.4 });
func on_resize(layout, w, h) { title.text = "resized"; panel.intro_time = w; }
"#;
    let mut layout = ScriptedLayout::load(&mut ui, source, "panel", LayoutOptions::default()).unwrap();
    let panel = layout.get("panel").unwrap();
    assert_eq!(ui.visual(panel).unwrap().intro, Intro::Pop);
    assert_eq!(ui.visual(panel).unwrap().intro_time, 0.3);
    for i in 0..30 {
        ui.update(
            &InputState::default(),
            Rect::new(0., 0., 1600. + i as f32, 900.),
            0.016,
        );
        layout.tick(&mut ui, 0.016);
        assert!(!layout.failed(), "{:?}", layout.error());
        assert!(layout.room(&ui).x > 0.);
    }
    assert_eq!(
        read::<Label>(&ui, layout.get("title").unwrap())
            .unwrap()
            .text(),
        "resized"
    );
    assert_eq!(ui.visual(panel).unwrap().intro_time, 1629.);
}
