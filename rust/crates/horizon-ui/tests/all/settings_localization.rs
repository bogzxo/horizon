//! The settings page shows its authored texts in the active language, where `UIComponent.Resolve` does in C#: a row's
//! name and sentence (`Label`), a choice's label and a row's buttons (`Button`, `Dropdown`), a placeholder (`TextBox`),
//! the page's title and its own words (`SettingsTexts`, put in labels and buttons). The authored `@key` stays in the
//! settings and the texts, a search reads what was authored, and what a person typed or a setting holds is never a key.
//! Menus (`ContextMenu`, `MenuBar`) and the part headings are not resolved in C#, so they are not here, and tooltips are
//! resolved by the compositor.
//!
//! What is painted is compared by its quad count with a page whose texts are the translations written out: the same
//! count is the same text at the same sizes, and a page with the keys as they are differs from both.
//!
//! These ran on the shared native target and are checked for wasm32 (see `docs/coverage/settings.md`).

use glam::Vec2;
use horizon_content::{Localization, MemorySource as Files};
use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_hidl::Value;
use horizon_layout::Style;
use horizon_ui::localization::LocaleSnapshot;
use horizon_ui::settings::{MemorySource, SettingKind, SettingsPage, SettingsTexts, UiSetting};
use horizon_ui::{Ui, WidgetId};

const SCREEN: Rect = Rect::new(0.0, 0.0, 1100.0, 800.0);

fn language(texts: &str) -> LocaleSnapshot {
    let source = Files::from_embedded(&[(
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

const TITLE: &str = "Preferences of the zebra herd";
const NAME: &str = "Stripe width in the herd";
const HELP: &str = "How wide the stripes of a zebra are across the whole of its coat, which the herd compares every spring at the water";
const FIRST: &str = "Narrow herd";
const SECOND: &str = "Broad herd";
const BUTTON: &str = "Open the herd book";
const HINT: &str = "Type a herd name";
const SEARCH: &str = "Search the whole herd";

fn herd() -> LocaleSnapshot {
    language(&format!(
        r#"page_title: "{TITLE}", name: "{NAME}", help: "{HELP}", first: "{FIRST}", second: "{SECOND}", book: "{BUTTON}", hint: "{HINT}", search: "{SEARCH}""#
    ))
}

const ALL: [&str; 8] = [
    "page_title",
    "name",
    "help",
    "first",
    "second",
    "book",
    "hint",
    "search",
];

/// The page with the texts named in `keyed` as keys and the others as what they are in `herd()` written out.
fn page(keyed: &[&str]) -> SettingsPage {
    let say = |key: &'static str, text: &'static str| {
        if keyed.contains(&key) {
            format!("@{key}")
        } else {
            text.to_owned()
        }
    };
    let settings = vec![
        UiSetting::new(
            "stripes",
            say("name", NAME),
            SettingKind::Choice,
            say("help", HELP),
        )
        .group("Herd · Coat")
        // Four of them, since up to three short ones stand beside each other and open no list.
        .choices(["narrow", "broad", "even", "none"])
        .choice_labels([say("first", FIRST), say("second", SECOND)])
        .buttons([say("book", BUTTON)]),
        UiSetting::new("herd_name", "Herd", SettingKind::Text, "")
            .group("Herd · Coat")
            .placeholder(say("hint", HINT)),
    ];
    let defaults = vec![
        ("stripes".to_owned(), Value::String("narrow".to_owned())),
        ("herd_name".to_owned(), Value::String(String::new())),
    ];
    let mut page = SettingsPage::new();
    page.add_source(Box::new(MemorySource::new("herd", settings, defaults)));
    page.set_title(say("page_title", TITLE));
    let mut texts = SettingsTexts::default();
    texts.search_placeholder = say("search", SEARCH);
    page.set_texts(texts);
    page
}

fn placed(page: SettingsPage) -> (Ui, WidgetId) {
    let mut ui = Ui::new();
    let id = ui.add(page);
    ui.set_style(
        id,
        Style {
            size: Vec2::new(SCREEN.width, SCREEN.height),
            position: Vec2::ZERO,
            ..Default::default()
        },
    );
    (ui, id)
}

/// How many quads the page paints now, after it was updated.
fn drawn(ui: &mut Ui) -> usize {
    ui.update(&horizon_input::InputState::default(), SCREEN, 1.0 / 60.0);
    let mut canvas = Canvas::new();
    ui.draw(&mut canvas, 1.0);
    canvas.len()
}

/// The page's keys are what the language says, for sizes and paint, and the page goes back with the language.
#[test]
fn the_pages_texts_are_what_the_active_language_says_and_the_keys_stay() {
    let (mut written, _) = placed(page(&[]));
    let wanted = drawn(&mut written);

    let (mut keyed, id) = placed(page(&ALL));
    let bare = drawn(&mut keyed);
    assert_ne!(
        bare, wanted,
        "the keys as they are are not the translations"
    );

    keyed.set_locale(Some(herd()));
    assert_eq!(
        drawn(&mut keyed),
        wanted,
        "a page laid out with the keys is laid out again in the language"
    );
    // A dictionary of the UI's own takes precedence over the game's
    keyed.set_locale(None);
    assert_eq!(drawn(&mut keyed), bare);
    keyed.set_strings(Some(herd()));
    assert_eq!(drawn(&mut keyed), wanted);
    keyed.set_strings(None);
    assert_eq!(drawn(&mut keyed), bare);

    // What was authored is still what is stored
    let page = keyed.get::<SettingsPage>(id).expect("page");
    let setting = page.setting("stripes").expect("setting");
    assert_eq!(setting.title, "@name");
    assert_eq!(setting.help, "@help");
    assert_eq!(setting.buttons, vec!["@book".to_owned()]);
    assert_eq!(page.texts().search_placeholder, "@search");
    assert_eq!(page.title(), "@page_title");
}

/// A search is over what was authored (C# `Rank` and `Search` read `Title`, `Help` and `Group` as they are), so a word
/// of the translation finds nothing and a word of the key finds the row.
#[test]
fn a_search_reads_what_was_authored_and_not_the_translation() {
    let (mut ui, id) = placed(page(&ALL));
    ui.set_locale(Some(herd()));
    drawn(&mut ui);
    let page = ui.get_mut::<SettingsPage>(id).expect("page");
    page.set_search("zebra");
    assert!(page.says_nothing_found());
    page.set_search("help");
    assert_eq!(vec!["stripes".to_owned()], page.keys_shown());
    page.set_search("");
}

/// Typed text and stored values are never keys, and `@@` is one `@` written on purpose.
#[test]
fn what_was_typed_or_stored_is_never_a_key_and_two_marks_are_one() {
    let mut text = page(&[]);
    assert!(text.enter("herd_name", Value::String("@name".to_owned())));
    let (mut plain, _) = placed(text);
    let without = drawn(&mut plain);

    let mut text = page(&[]);
    assert!(text.enter("herd_name", Value::String("@name".to_owned())));
    let (mut with, _) = placed(text);
    with.set_locale(Some(herd()));
    assert_eq!(
        drawn(&mut with),
        without,
        "a value that starts with @ is shown as it is"
    );

    let one = |title: &str| {
        let mut page = page(&[]);
        page.set_title(title);
        let (mut ui, _) = placed(page);
        drawn(&mut ui)
    };
    assert_eq!(one("@@literal"), one("@literal"));
}

/// Each text on its own: the page with only that one as a key, in the language, is the page with it written out. A
/// text that one of the paint, size or hit testing paths missed would show here under its name.
#[test]
fn each_text_of_the_page_is_resolved_on_its_own() {
    let (mut written, _) = placed(page(&[]));
    let wanted = drawn(&mut written);
    let mut wrong = Vec::new();
    // The title row is only there when the page has a close button, so its title is checked where it is painted
    // The second choice is only painted while the list is open, which the next test does
    for key in ALL
        .into_iter()
        .filter(|key| !matches!(*key, "page_title" | "second"))
    {
        let (mut bare, _) = placed(page(&[key]));
        if drawn(&mut bare) == wanted {
            wrong.push(format!("{key} as a key is not its text"));
        }
        let (mut ui, _) = placed(page(&[key]));
        ui.set_locale(Some(herd()));
        if drawn(&mut ui) != wanted {
            wrong.push(format!("{key} is not resolved"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// The choice list of a dropdown paints its labels in the language and is as wide as they are.
#[test]
fn an_open_choice_list_has_the_labels_of_the_language() {
    use horizon_input::{InputEvent, InputState, Key};

    fn opened(mut ui: Ui, id: WidgetId) -> (Ui, WidgetId) {
        ui.update(&InputState::default(), SCREEN, 1.0 / 60.0);
        ui.get_mut::<SettingsPage>(id)
            .expect("page")
            .focus_first_row();
        ui.set_keyboard_focus(Some(id));
        let mut input = InputState::default();
        input.push_at(0.01, InputEvent::key(Key::Enter, true));
        ui.update(&input, SCREEN, 1.0 / 60.0);
        input.end_frame();
        ui.update(&input, SCREEN, 1.0 / 60.0);
        assert_eq!(
            Some("stripes"),
            ui.get::<SettingsPage>(id)
                .expect("page")
                .open_dropdown_key()
        );
        (ui, id)
    }

    let (mut written, _) = {
        let (ui, id) = placed(page(&[]));
        opened(ui, id)
    };
    let wanted = drawn(&mut written);
    let (mut bare, _) = {
        let (ui, id) = placed(page(&["first", "second"]));
        opened(ui, id)
    };
    assert_ne!(drawn(&mut bare), wanted);
    bare.set_locale(Some(herd()));
    assert_eq!(drawn(&mut bare), wanted);
}

/// The title row is painted with a close control, and its title is the language's: the page with `@page_title` in a
/// language paints as the page with the title written out.
#[test]
fn the_title_with_a_close_control_is_what_the_language_says() {
    let closable = |keyed: &[&str]| {
        let mut page = page(keyed);
        page.show_close = true;
        placed(page)
    };
    let (mut written, _) = closable(&[]);
    let wanted = drawn(&mut written);
    let (mut bare, _) = closable(&["page_title"]);
    assert_ne!(drawn(&mut bare), wanted, "the key is not the title");
    bare.set_locale(Some(herd()));
    assert_eq!(drawn(&mut bare), wanted);
    bare.set_locale(None);
    assert_ne!(drawn(&mut bare), wanted);
}

/// Built-in keyboard help entries, the F1 overlay heading, and the FileSectionSource save-failure notice
/// keep their English defaults when untranslated and resolve cleanly when `@settings.*` keys are provided.
#[test]
fn keyboard_help_overlay_and_save_failure_notice_localize_with_english_fallback() {
    use horizon_input::{InputEvent, InputState, Key};
    use horizon_ui::settings::{FileSectionSource, SettingsSource, SettingsStorage};
    use std::{
        io,
        path::{Path, PathBuf},
    };

    let mut page = SettingsPage::new();
    page.add_source(Box::new(MemorySource::new(
        "editor",
        vec![UiSetting::new("flag", "Flag", SettingKind::Flag, "Help")],
        vec![],
    )));
    page.focus_first_row();

    // Default English when no translation keys are installed.
    let english = page.keyboard_help();
    assert!(
        english
            .iter()
            .any(|h| h.keys == "Space, Enter" && h.does == "Turn the setting on or off")
    );

    let snap = language(
        r#""settings.help.title": "Teclado", "settings.help.row.flag.toggle.keys": "Espacio, Intro", "settings.help.row.flag.toggle.does": "Activar o desactivar", "settings.save_failed": "no se pudo guardar: {error}""#,
    );

    horizon_ui::localization::with_game(Some(snap.clone()), || {
        let es = page.keyboard_help();
        assert!(
            es.iter()
                .any(|h| h.keys == "Espacio, Intro" && h.does == "Activar o desactivar"),
            "expected localized flag help, got: {es:?}"
        );
    });

    // F1 overlay heading resolves inside a real Ui locale and invalidates paint cleanly.
    let (mut ui, id) = placed(page);
    ui.update(&InputState::default(), SCREEN, 1.0 / 60.0);
    ui.set_keyboard_focus(Some(id));
    let mut input = InputState::default();
    input.push_at(0.01, InputEvent::key(Key::F1, true));
    ui.update(&input, SCREEN, 1.0 / 60.0);
    input.end_frame();
    ui.update(&input, SCREEN, 1.0 / 60.0);
    assert!(ui.get::<SettingsPage>(id).unwrap().keyboard_help_shown());

    let english_overlay = drawn(&mut ui);
    ui.set_locale(Some(snap.clone()));
    let spanish_overlay = drawn(&mut ui);
    assert_ne!(english_overlay, spanish_overlay);
    ui.set_locale(None);
    assert_eq!(drawn(&mut ui), english_overlay);

    // Save-failure notice uses `@settings.save_failed` with `{error}` substitution when present.
    struct FailingStorage;
    impl SettingsStorage for FailingStorage {
        fn read(&self, _: &Path) -> io::Result<String> {
            Err(io::Error::new(io::ErrorKind::NotFound, "missing"))
        }
        fn write(&self, _: &Path, _: &str) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "locked"))
        }
        fn exists(&self, _: &Path) -> bool {
            false
        }
    }

    let notices = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let n = notices.clone();
    let mut source = FileSectionSource::with_storage(
        Some(PathBuf::from("settings.hor")),
        "editor",
        vec![UiSetting::new("flag", "Flag", SettingKind::Flag, "Help")],
        vec![],
        Box::new(FailingStorage),
    );
    source.save_failed = Some(Box::new(move |msg: &str| {
        n.borrow_mut().push(msg.to_owned())
    }));
    horizon_ui::localization::with_game(Some(snap), || {
        source.set("flag", Value::Bool(true));
    });
    assert_eq!(notices.borrow().len(), 1);
    assert!(
        notices.borrow()[0].starts_with("no se pudo guardar: "),
        "unexpected localized notice: {:?}",
        notices.borrow()
    );
    assert!(notices.borrow()[0].contains("locked"));
}
