//! Scripts hand the keys of their texts to the components, which look them up as they measure and paint. Nothing in the
//! script layer turns a key into a text when the script runs, so a language that changes later is followed, and a script
//! that reads a text back reads what it wrote.

use glam::Vec2;
use horizon_content::localization::Localization;
use horizon_content::memory::MemorySource;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_ui::controls::{Button, Label};
use horizon_ui::dialogs::DialogChoice;
use horizon_ui::layout_script::{
    LayoutOptions, LayoutSource, RuntimeOwner, ScriptedLayout, ScriptedScreens, SharedOwner, read,
};
use horizon_ui::{Action, Ui};
use std::cell::RefCell;
use std::rc::Rc;

fn languages() -> MemorySource {
    MemorySource::from_embedded(&[
        (
            "locales/en.hor",
            br#"let strings = { status: "OK" };"#.as_slice(),
        ),
        (
            "locales/fr.hor",
            br#"let strings = { status: "Operation terminee avec succes" };"#.as_slice(),
        ),
    ])
    .unwrap()
}

fn widths(ui: &mut Ui, layout: &ScriptedLayout, names: &[&str]) -> Vec<f32> {
    ui.update(
        &Default::default(),
        Rect::new(0.0, 0.0, 1600.0, 800.0),
        0.016,
    );
    names
        .iter()
        .map(|name| ui.bounds(layout.get(name).unwrap()).unwrap().width)
        .collect()
}

const SCREEN: &str = r#"
let key = compositor.label({ text: "@status" });
let plain = compositor.label({ text: "OK" });
let escaped = compositor.label({ text: "@@status" });
let go = compositor.button({ label: "@status" });
let said = compositor.label({ text: "" });
let setter = compositor.label({ text: "" });
setter.text = "@status";
said.text = key.text + "|" + setter.text + "|" + go.label;
"#;

#[test]
fn a_script_hands_keys_to_its_components_and_the_language_is_followed_after_it_ran() {
    let source = languages();
    let mut lang = Localization::new();
    lang.load(&source, "locales", "en").unwrap();
    let mut ui = Ui::new();
    ui.font = Font::mono();
    ui.set_locale(Some(lang.snapshot()));
    let layout = ScriptedLayout::load(&mut ui, SCREEN, "locale", LayoutOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));

    // What a script reads back is what it wrote, in whatever language is loaded.
    let said = |ui: &Ui| {
        read::<Label>(ui, layout.get("said").unwrap())
            .unwrap()
            .text()
            .to_owned()
    };
    assert_eq!(said(&ui), "@status|@status|@status");
    assert_eq!(
        read::<Label>(&ui, layout.get("key").unwrap())
            .unwrap()
            .text(),
        "@status"
    );

    let names = ["key", "plain", "escaped", "setter"];
    let english = widths(&mut ui, &layout, &names);
    assert_eq!(english[0], english[1], "the key is its text");
    assert_eq!(english[0], english[3], "a key set from the script is too");
    assert!(english[2] > english[0], "@@status is the literal @status");

    lang.load(&source, "locales", "fr").unwrap();
    ui.set_locale(Some(lang.snapshot()));
    let french = widths(&mut ui, &layout, &names);
    assert!(french[0] > english[0], "the key follows the language");
    assert_eq!(french[0], french[3]);
    assert_eq!(french[1], english[1], "a text that is not a key stays");
    assert_eq!(french[2], english[2], "an escaped one too");
    assert_eq!(
        said(&ui),
        "@status|@status|@status",
        "the key is not replaced"
    );

    // The program's own texts come before the game's language and go away again.
    let mut own = Localization::new();
    own.load(&source, "locales", "en").unwrap();
    ui.set_strings(Some(own.snapshot()));
    assert_eq!(widths(&mut ui, &layout, &names), english);
    ui.set_strings(None);
    assert_eq!(widths(&mut ui, &layout, &names), french);
}

#[test]
fn a_button_a_script_made_keeps_its_key_and_follows_the_language() {
    let source = languages();
    let mut lang = Localization::new();
    lang.load(&source, "locales", "en").unwrap();
    let mut ui = Ui::new();
    ui.font = Font::mono();
    ui.set_locale(Some(lang.snapshot()));
    let layout = ScriptedLayout::load(&mut ui, SCREEN, "locale", LayoutOptions::default()).unwrap();
    let go = layout.get("go").unwrap();
    let english = widths(&mut ui, &layout, &["go"])[0];
    lang.load(&source, "locales", "fr").unwrap();
    ui.set_locale(Some(lang.snapshot()));
    assert!(widths(&mut ui, &layout, &["go"])[0] > english);
    assert_eq!(read::<Button>(&ui, go).unwrap().label, "@status");
}

#[test]
fn a_dialog_body_follows_the_language_and_a_failed_action_does_not_turn_a_key_into_a_text() {
    const BODY: &str = r#"
let note = compositor.label({ text: "@status" });
let bad = compositor.button({ label: "Bad", on_pressed: func() {
    note.text = "@status";
    let boom = compositor.label({ intro: "invalid" });
} });
"#;
    let source = languages();
    let mut lang = Localization::new();
    lang.load(&source, "locales", "en").unwrap();
    let mut ui = Ui::new();
    ui.font = Font::mono();
    ui.set_locale(Some(lang.snapshot()));
    let mut screens = ScriptedScreens::<u8>::new(|_| {}, |_| {});
    let owner: SharedOwner = Rc::new(RefCell::new(RuntimeOwner::new("locale")));
    screens
        .make_dialog(
            &mut ui,
            &owner,
            "Heading",
            "Message",
            vec![DialogChoice::new("Close")],
            LayoutSource::new(BODY, "dialog.hor"),
            Vec2::new(400.0, 80.0),
        )
        .expect("the body builds");
    let (note, bad) = {
        let (_, layout) = screens.dialogs().next().unwrap();
        (layout.get("note").unwrap(), layout.get("bad").unwrap())
    };
    let width = |ui: &mut Ui, screens: &ScriptedScreens<u8>| {
        ui.update(
            &Default::default(),
            Rect::new(0.0, 0.0, 1600.0, 800.0),
            0.016,
        );
        screens.place_dialogs(ui, &Font::mono());
        ui.update(
            &Default::default(),
            Rect::new(0.0, 0.0, 1600.0, 800.0),
            0.016,
        );
        ui.bounds(note).unwrap().width
    };
    let english = width(&mut ui, &screens);
    let _ = screens.dispatch(&mut ui, [(bad, Action::Pressed)]);
    assert_eq!(read::<Label>(&ui, note).unwrap().text(), "@status");
    lang.load(&source, "locales", "fr").unwrap();
    ui.set_locale(Some(lang.snapshot()));
    assert!(width(&mut ui, &screens) > english);
    assert_eq!(read::<Label>(&ui, note).unwrap().text(), "@status");
}
