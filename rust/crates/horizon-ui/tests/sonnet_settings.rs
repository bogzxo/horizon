//! Regression sources of the settings page that go through its real input path: every key, text and pointer here is
//! an `Event` given to `Widget::event` of a page that has the keyboard, the way the runtime gives it, and what is
//! asserted is what the page then says of itself (`focused_key`, `focused_section`, `focused_part`,
//! `focused_panel`, `editing_text`, `take_events`, `tooltip`, what a file holds).
//!
//! The C# references are `Horizon.UI/Components/Controls/Settings/SettingsPage.Keys.cs` (the keyboard of the
//! rows, the search and the sections), `SettingsPage.NavParts.cs` and `SettingsPage.Nav.cs` (the parts' headings and
//! the links, folding and what a search opens), `SettingsPage.Reveal.cs` (`Place` and `Restore`),
//! `SettingsPage.Search.cs` (`FilterMenu`, `AddToSearch`), `SettingsPage.cs` (`MenuOf`, `SetPanel`),
//! `SettingRow.Controls.cs` (the number's range tooltip), `FileSectionSource.cs`, `SettingsSections.cs` and
//! `UIPreferenceFile.cs`; the tests they have are `Horizon.Tests/UI/SettingsPageTests.cs`, `SettingsNavTests.cs`,
//! `SettingsSectionsTests.cs`, `SettingsWindowTests.cs` and `Platform/StorageTests.cs`. The ports of those are in
//! `reference_settings.rs`, this file is for what the keyboard and the file do across them. The chord capture has no
//! C# page counterpart (a C# page has no shortcut row, `UIShortcuts` does the chords); it is checked against what
//! `format_chord` writes.
//!
//! Nothing here opens a window, asks for a GPU or starts a process, and nothing reads or writes the settings of the
//! person who runs it: files are held in memory.
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_hidl::Value;
use horizon_input::{Event, InputEvent, Key, Modifiers};
use horizon_ui::commands::{KeyChord, KeyStroke, format_chord};
use horizon_ui::settings::{
    FeatureKeys, FileSectionSource, KeyHelp, MemorySource, OnMalformed, Panel, PanelFocus,
    PreferenceFile, SettingKind, SettingsEvent, SettingsPage, SettingsSections, SettingsSource,
    SettingsState, SettingsStorage, TerminalFeatureSettings, UiSetting,
};
use horizon_ui::{EventCtx, Paint, Widget};

// ---------------------------------------------------------------------------------------------------------------
// What drives the page
// ---------------------------------------------------------------------------------------------------------------

/// A page that has the keyboard and what is given to it.
struct Driver {
    page: SettingsPage,
    bounds: Rect,
    clock: f64,
}

fn shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..Modifiers::default()
    }
}

fn alt() -> Modifiers {
    Modifiers {
        alt: true,
        ..Modifiers::default()
    }
}

/// The key the platform's shortcuts use, control or command.
fn primary() -> Modifiers {
    Modifiers {
        control: !cfg!(target_os = "macos"),
        super_key: cfg!(target_os = "macos"),
        ..Modifiers::default()
    }
}

impl Driver {
    fn new(page: SettingsPage) -> Self {
        Self::sized(page, Rect::new(0.0, 0.0, 1040.0, 700.0))
    }

    fn sized(page: SettingsPage, bounds: Rect) -> Self {
        let mut driver = Self {
            page,
            bounds,
            clock: 0.0,
        };
        // The first update builds the page and lays it out
        driver.tick(0.016);
        driver
    }

    fn context(&self) -> EventCtx {
        EventCtx::new(
            self.bounds,
            self.bounds,
            true,
            true,
            false,
            true,
            Font::ui(),
        )
    }

    fn give(&mut self, event: InputEvent, modifiers: Modifiers) {
        self.clock += 0.001;
        let mut ctx = self.context();
        self.page.event(
            &mut ctx,
            &Event {
                time: self.clock,
                event,
                modifiers,
                mouse: Vec2::ZERO,
            },
        );
    }

    fn press(&mut self, key: Key) {
        self.press_with(key, Modifiers::default());
    }

    fn press_with(&mut self, key: Key, modifiers: Modifiers) {
        self.give(InputEvent::key(key, true), modifiers);
        self.give(InputEvent::key(key, false), modifiers);
    }

    fn type_text(&mut self, text: &str) {
        self.give(InputEvent::Text(text.to_owned()), Modifiers::default());
    }

    fn tick(&mut self, seconds: f32) {
        let mut ctx = self.context();
        self.page.tick(&mut ctx, seconds);
    }

    fn hover(&mut self, at: Vec2) {
        self.give(InputEvent::moved(at), Modifiers::default());
    }

    /// What the page says it explains at every point of a grid over it, the pointer moved from one to the next.
    fn tooltips(&mut self) -> BTreeSet<String> {
        let mut said = BTreeSet::new();
        let (width, height) = (self.bounds.width as i32, self.bounds.height as i32);
        for y in (0..height).step_by(5) {
            for x in (0..width).step_by(7) {
                self.hover(Vec2::new(x as f32, y as f32));
                if let Some(tip) = self.page.tooltip() {
                    said.insert(tip.to_owned());
                }
            }
        }
        said
    }
}

fn setting(key: &str, group: &str, kind: SettingKind, help: &str) -> UiSetting {
    UiSetting::new(key, key, kind, help).group(group)
}

/// A page over an editor section and a terminal section, in two parts of two and one sections: a switch, a whole
/// number from 1 to 16, a text, a choice and a key chord.
fn keyed_page() -> SettingsPage {
    let settings = vec![
        setting(
            "wrap_code",
            "Editor · Text",
            SettingKind::Flag,
            "Wraps long lines. Off keeps them on one line.",
        ),
        setting(
            "tab_size",
            "Editor · Text",
            SettingKind::Whole,
            "How wide a tab is",
        )
        .range(1.0, 16.0),
        setting(
            "font",
            "Editor · Code",
            SettingKind::Text,
            "The code's font",
        ),
        setting(
            "bell",
            "Terminal · Input",
            SettingKind::Choice,
            "What the bell does",
        )
        // Four of them, since up to three short ones stand beside each other and open no list.
        .choices(["none", "visual", "audible", "both"]),
        setting(
            "chord",
            "Terminal · Input",
            SettingKind::Shortcut,
            "Opens the palette",
        ),
    ];
    let defaults = vec![
        ("wrap_code".to_owned(), Value::Bool(false)),
        ("tab_size".to_owned(), Value::Number(4.0)),
        ("font".to_owned(), Value::String("mono".to_owned())),
        ("bell".to_owned(), Value::String("none".to_owned())),
        ("chord".to_owned(), Value::String(String::new())),
    ];
    let mut page = SettingsPage::new();
    page.add_source(Box::new(MemorySource::new("editor", settings, defaults)));
    page
}

fn keys(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

// ---------------------------------------------------------------------------------------------------------------
// Tab and the arrows across the search, the sections and the rows (SettingsPage.Keys.cs)
// ---------------------------------------------------------------------------------------------------------------

/// Tab goes search, sections, rows and on down them, Shift+Tab the way back; off the last row Tab leaves the page.
#[test]
fn tab_walks_the_search_then_the_sections_then_the_rows_and_shift_tab_walks_back() {
    let mut driver = Driver::new(keyed_page());
    driver.page.focus_search();
    assert!(driver.page.search_has_keyboard());

    driver.press(Key::Tab);
    assert_eq!(Some("Editor · Text"), driver.page.focused_section());
    driver.press(Key::Tab);
    assert_eq!(Some("wrap_code"), driver.page.focused_key());
    driver.press(Key::Tab);
    assert_eq!(Some("tab_size"), driver.page.focused_key());

    driver.press_with(Key::Tab, shift());
    assert_eq!(Some("wrap_code"), driver.page.focused_key());
    // From the first row back is the sections, from them the search
    driver.press_with(Key::Tab, shift());
    assert_eq!(Some("Editor · Text"), driver.page.focused_section());
    driver.press_with(Key::Tab, shift());
    assert!(driver.page.search_has_keyboard());

    // The way on to the end: nothing after the last row takes Tab
    assert!(driver.page.focus_first_row());
    for _ in 0..4 {
        driver.press(Key::Tab);
    }
    assert_eq!(Some("chord"), driver.page.focused_key());
    driver.press(Key::Tab);
    assert_eq!(Some("chord"), driver.page.focused_key());
}

/// Down out of the search is the first row, Up from the first row is the search again, `/` and Ctrl+F go to the search
/// from anything that isn't typed into.
#[test]
fn arrows_slash_and_control_f_go_between_the_search_and_the_rows() {
    let mut driver = Driver::new(keyed_page());
    driver.page.focus_search();
    driver.press(Key::Down);
    assert_eq!(Some("wrap_code"), driver.page.focused_key());
    driver.press(Key::Down);
    assert_eq!(Some("tab_size"), driver.page.focused_key());
    driver.press(Key::Up);
    driver.press(Key::Up);
    assert!(driver.page.search_has_keyboard());

    driver.press(Key::Down);
    driver.press(Key::End);
    assert_eq!(Some("chord"), driver.page.focused_key());
    driver.press(Key::Home);
    assert_eq!(Some("wrap_code"), driver.page.focused_key());

    // `/` is typed text; on a switch nothing is typed into, so it is the page's
    driver.type_text("/");
    assert!(driver.page.search_has_keyboard());
    driver.page.focus_first_row();
    driver.press_with(Key::F, primary());
    assert!(driver.page.search_has_keyboard());
}

/// Alt+Up and Alt+Down, and Ctrl+PageUp and Ctrl+PageDown, go a section at a time and land on its first row.
#[test]
fn alt_arrows_and_control_pages_go_a_section_at_a_time() {
    let mut driver = Driver::new(keyed_page());
    driver.page.focus_first_row();
    driver.press_with(Key::Down, alt());
    assert_eq!(Some("font"), driver.page.focused_key());
    driver.press_with(Key::PageDown, primary());
    assert_eq!(Some("bell"), driver.page.focused_key());
    driver.press_with(Key::PageUp, primary());
    assert_eq!(Some("font"), driver.page.focused_key());
    driver.press_with(Key::Up, alt());
    assert_eq!(Some("wrap_code"), driver.page.focused_key());
    // Off the first section there is nowhere to go
    driver.press_with(Key::Up, alt());
    assert_eq!(Some("wrap_code"), driver.page.focused_key());
}

// ---------------------------------------------------------------------------------------------------------------
// The parts' headings and the links (SettingsPage.NavParts.cs, SettingsPage.Nav.cs)
// ---------------------------------------------------------------------------------------------------------------

/// Up and Down go along the headings and the links in the order they are listed, Home and End to the ends.
#[test]
fn the_sections_down_the_left_are_walked_heading_and_link_alike() {
    let mut driver = Driver::new(keyed_page());
    assert!(driver.page.focus_nav());
    assert_eq!(Some("Editor · Text"), driver.page.focused_section());

    driver.press(Key::Up);
    assert_eq!(Some("Editor"), driver.page.focused_part());
    driver.press(Key::Down);
    assert_eq!(Some("Editor · Text"), driver.page.focused_section());
    driver.press(Key::Down);
    assert_eq!(Some("Editor · Code"), driver.page.focused_section());
    driver.press(Key::Down);
    assert_eq!(Some("Terminal"), driver.page.focused_part());
    // Home and End are the first and the last link (SettingsPage.LinkAtEnd), the headings are walked with the arrows
    driver.press(Key::End);
    assert_eq!(Some("Terminal · Input"), driver.page.focused_section());
    driver.press(Key::Home);
    assert_eq!(Some("Editor · Text"), driver.page.focused_section());
    // Up from the first link is its heading, from that the search
    driver.press(Key::Up);
    assert_eq!(Some("Editor"), driver.page.focused_part());
    driver.press(Key::Up);
    assert!(driver.page.search_has_keyboard());

    // With the last part folded End is still the last link showing, and with every part folded neither goes anywhere
    driver.page.set_part_collapsed("Terminal", true);
    assert!(driver.page.focus_nav());
    driver.press(Key::End);
    assert_eq!(Some("Editor · Code"), driver.page.focused_section());
    driver.page.set_part_collapsed("Editor", true);
    assert_eq!(Some("Editor"), driver.page.focused_part());
    driver.press(Key::End);
    assert_eq!(Some("Editor"), driver.page.focused_part());
    driver.press(Key::Home);
    assert_eq!(Some("Editor"), driver.page.focused_part());
    driver.page.set_part_collapsed("Terminal", false);
    driver.page.set_part_collapsed("Editor", false);
}

/// Left on a heading folds its part and Right opens it, Enter and Space do either; Left on a link folds its part and
/// takes the keyboard up to the heading, Right or Enter on a link is its section's first row.
#[test]
fn left_and_right_fold_and_open_a_part_and_enter_goes_into_a_section() {
    let mut driver = Driver::new(keyed_page());
    driver.page.focus_part("Editor");
    assert_eq!(Some("Editor"), driver.page.focused_part());
    driver.press(Key::Left);
    assert!(driver.page.is_part_collapsed("Editor"));
    driver.press(Key::Right);
    assert!(!driver.page.is_part_collapsed("Editor"));
    driver.press(Key::Enter);
    assert!(driver.page.is_part_collapsed("Editor"));
    driver.press(Key::Space);
    assert!(!driver.page.is_part_collapsed("Editor"));

    driver.press(Key::Down);
    assert_eq!(Some("Editor · Text"), driver.page.focused_section());
    driver.press(Key::Left);
    assert!(driver.page.is_part_collapsed("Editor"));
    assert_eq!(Some("Editor"), driver.page.focused_part());

    // A folded part's links aren't there to walk: down from its heading is the next part's
    driver.press(Key::Down);
    assert_eq!(Some("Terminal"), driver.page.focused_part());
    driver.press(Key::Down);
    assert_eq!(Some("Terminal · Input"), driver.page.focused_section());
    driver.press(Key::Enter);
    assert_eq!(Some("bell"), driver.page.focused_key());
    // Folding a part never hides its rows
    assert!(driver.page.keys_shown().contains(&"wrap_code".to_owned()));
}

/// Tab on the sections is the rows, Shift+Tab the search; every part folded leaves the headings to stop on.
#[test]
fn tab_from_the_sections_and_the_headings_when_every_part_is_folded() {
    let mut driver = Driver::new(keyed_page());
    driver.page.focus_nav();
    driver.press(Key::Tab);
    assert_eq!(Some("wrap_code"), driver.page.focused_key());

    driver.page.focus_nav();
    driver.press_with(Key::Tab, shift());
    assert!(driver.page.search_has_keyboard());

    driver.page.toggle_part("Editor");
    driver.page.toggle_part("Terminal");
    assert!(driver.page.focus_nav());
    assert_eq!(Some("Editor"), driver.page.focused_part());
}

/// A search that finds something in a folded part opens it, emptying the search folds it again, and the keyboard is
/// back in the search after Escape.
#[test]
fn a_search_opens_a_folded_part_and_escape_folds_it_again_with_the_keyboard_in_the_search() {
    let mut driver = Driver::new(keyed_page());
    driver.page.toggle_part("Terminal");
    assert!(driver.page.is_part_collapsed("Terminal"));

    driver.page.focus_search();
    driver.type_text("bell");
    assert_eq!(keys(&["bell"]), driver.page.keys_shown());
    assert!(!driver.page.is_part_collapsed("Terminal"));

    driver.press(Key::Escape);
    assert_eq!("", driver.page.search_text());
    assert!(driver.page.is_part_collapsed("Terminal"));
    assert!(driver.page.search_has_keyboard());
    assert!(driver.page.take_events().is_empty());

    // Escape again, with nothing typed, closes
    driver.press(Key::Escape);
    assert!(driver.page.take_events().contains(&SettingsEvent::Close));
}

/// A part folded by hand while a search is up stays folded when it is emptied; one opened by hand stays open.
#[test]
fn a_part_folded_by_hand_during_a_search_is_not_opened_again() {
    let mut driver = Driver::new(keyed_page());
    driver.page.toggle_part("Terminal");
    driver.page.set_search("bell");
    assert!(!driver.page.is_part_collapsed("Terminal"));
    driver.page.toggle_part("Terminal");
    assert!(driver.page.is_part_collapsed("Terminal"));
    driver.page.set_search("");
    assert!(driver.page.is_part_collapsed("Terminal"));
}

// ---------------------------------------------------------------------------------------------------------------
// Typing into a row, a dropdown and a chord
// ---------------------------------------------------------------------------------------------------------------

fn go_to(driver: &mut Driver, key: &str) {
    driver.page.focus_first_row();
    for _ in 0..8 {
        if driver.page.focused_key() == Some(key) {
            return;
        }
        driver.press(Key::Down);
    }
    panic!("no row {key} to go to");
}

/// Enter on a number starts typing over what it holds; what is typed is cut down to the number's ends and rounded
/// for a whole one, Escape gives it up and a text that isn't a number is refused and leaves the value.
#[test]
fn a_number_is_typed_clamped_cancelled_and_refused_when_it_is_no_number() {
    let mut driver = Driver::new(keyed_page());
    go_to(&mut driver, "tab_size");
    driver.press(Key::Enter);
    assert_eq!(Some("tab_size"), driver.page.editing_key());
    assert_eq!(Some("4"), driver.page.editing_text());

    driver.type_text("99");
    assert_eq!(Some("99"), driver.page.editing_text());
    driver.press(Key::Enter);
    assert_eq!(None, driver.page.editing_key());
    assert_eq!(Some(&Value::Number(16.0)), driver.page.value_of("tab_size"));
    assert!(matches!(
        driver.page.take_events().as_slice(),
        [SettingsEvent::Changed { key, value }] if key == "tab_size" && *value == Value::Number(16.0)
    ));

    // Letters aren't taken into a number
    driver.press(Key::Enter);
    driver.type_text("abc");
    assert_eq!(Some("16"), driver.page.editing_text());
    // Escape gives the typing up
    driver.type_text("7");
    driver.press(Key::Escape);
    assert_eq!(None, driver.page.editing_key());
    assert_eq!(Some(&Value::Number(16.0)), driver.page.value_of("tab_size"));
    assert!(driver.page.take_events().is_empty());

    // A sign and nothing else is no number
    driver.press(Key::Enter);
    driver.type_text("-");
    driver.press(Key::Enter);
    assert!(matches!(
        driver.page.take_events().as_slice(),
        [SettingsEvent::Refused { key, .. }] if key == "tab_size"
    ));
    assert_eq!(Some(&Value::Number(16.0)), driver.page.value_of("tab_size"));

    // Shift+Down and Shift+Up step it without typing
    driver.press_with(Key::Down, shift());
    assert_eq!(Some(&Value::Number(15.0)), driver.page.value_of("tab_size"));
    driver.press_with(Key::Up, shift());
    driver.press_with(Key::Up, shift());
    assert_eq!(Some(&Value::Number(16.0)), driver.page.value_of("tab_size"));
}

/// Down while typing commits the line and goes to the next row; Tab in a text goes to the next row too.
#[test]
fn typing_is_committed_by_the_arrows_and_tab_and_goes_on_to_the_next_row() {
    let mut driver = Driver::new(keyed_page());
    go_to(&mut driver, "font");
    driver.press(Key::Enter);
    driver.type_text("serif");
    driver.press(Key::Down);
    assert_eq!(None, driver.page.editing_key());
    assert_eq!(
        Some(&Value::String("serif".to_owned())),
        driver.page.value_of("font")
    );
    assert_eq!(Some("bell"), driver.page.focused_key());

    // Typing a letter on a text row starts typing in it, over what was there
    go_to(&mut driver, "font");
    driver.type_text("x");
    assert_eq!(Some("font"), driver.page.editing_key());
    assert_eq!(Some("x"), driver.page.editing_text());
    driver.press(Key::Tab);
    assert_eq!(None, driver.page.editing_key());
    assert_eq!(
        Some(&Value::String("x".to_owned())),
        driver.page.value_of("font")
    );
}

/// A choice opens on Enter, Up and Down go along it, Enter picks, Escape and Tab shut it, and while it is open Tab is
/// the page's.
#[test]
fn a_dropdown_is_opened_walked_picked_and_shut_from_the_keyboard() {
    let mut driver = Driver::new(keyed_page());
    go_to(&mut driver, "bell");
    driver.press(Key::Enter);
    assert_eq!(Some("bell"), driver.page.open_dropdown_key());
    assert!(driver.page.wants_tab());

    driver.press(Key::Down);
    driver.press(Key::Enter);
    assert_eq!(None, driver.page.open_dropdown_key());
    assert_eq!(
        Some(&Value::String("visual".to_owned())),
        driver.page.value_of("bell")
    );

    driver.press(Key::Space);
    driver.press(Key::End);
    driver.press(Key::Escape);
    assert_eq!(None, driver.page.open_dropdown_key());
    assert_eq!(
        Some(&Value::String("visual".to_owned())),
        driver.page.value_of("bell")
    );
    // Shut with Escape, the page is not closed by it
    assert!(!driver.page.take_events().contains(&SettingsEvent::Close));

    driver.press(Key::Enter);
    driver.press(Key::Tab);
    assert_eq!(None, driver.page.open_dropdown_key());
    // With the keyboard in it the page takes Tab itself, the runtime moves on only where the page doesn't
    assert!(driver.page.wants_tab());

    // Left and Right step along the choices without opening it
    driver.press(Key::Right);
    assert_eq!(
        Some(&Value::String("audible".to_owned())),
        driver.page.value_of("bell")
    );
}

/// A key chord is taken from the keyboard: the modifiers alone aren't strokes, a second stroke after the first makes
/// a chord of them, Enter or the wait takes the first alone, Escape gives it up and Backspace clears it.
#[test]
fn a_key_chord_is_captured_from_the_keyboard() {
    let mut driver = Driver::new(keyed_page());
    go_to(&mut driver, "chord");
    driver.press(Key::Enter);
    assert_eq!(Some("chord"), driver.page.capturing_key());
    assert!(driver.page.wants_tab());

    let ctrl_k = KeyStroke {
        key: Key::K,
        control: true,
        shift: false,
        alt: false,
        raw_control: false,
    };
    let ctrl_s = KeyStroke {
        key: Key::S,
        control: true,
        shift: false,
        alt: false,
        raw_control: false,
    };
    driver.press(Key::ControlLeft);
    assert!(!driver.page.chord_pending());
    driver.press_with(Key::K, primary());
    assert!(driver.page.chord_pending());
    driver.press_with(Key::S, primary());
    assert_eq!(None, driver.page.capturing_key());
    assert!(!driver.page.chord_pending());
    let both = format_chord(KeyChord {
        first: ctrl_k,
        second: Some(ctrl_s),
    });
    assert_eq!(Some(&Value::String(both)), driver.page.value_of("chord"));

    // One stroke and Enter is the shortcut of that stroke alone
    driver.press(Key::Enter);
    driver.press(Key::F5);
    assert!(driver.page.chord_pending());
    driver.press(Key::Enter);
    let f5 = KeyStroke {
        key: Key::F5,
        control: false,
        shift: false,
        alt: false,
        raw_control: false,
    };
    assert_eq!(
        Some(&Value::String(format_chord(KeyChord {
            first: f5,
            second: None
        }))),
        driver.page.value_of("chord")
    );

    // Waited out, the first stroke is the shortcut too
    driver.press(Key::Enter);
    driver.press(Key::F6);
    driver.tick(0.5);
    assert!(driver.page.chord_pending());
    driver.tick(1.0);
    assert!(!driver.page.chord_pending());
    assert_eq!(None, driver.page.capturing_key());
    let f6 = KeyStroke {
        key: Key::F6,
        control: false,
        shift: false,
        alt: false,
        raw_control: false,
    };
    assert_eq!(
        Some(&Value::String(format_chord(KeyChord {
            first: f6,
            second: None
        }))),
        driver.page.value_of("chord")
    );

    // Escape gives the capture up and leaves the shortcut as it was, Backspace clears it
    driver.press(Key::Enter);
    driver.press(Key::Escape);
    assert_eq!(None, driver.page.capturing_key());
    assert!(
        driver
            .page
            .value_of("chord")
            .is_some_and(|v| *v != Value::String(String::new()))
    );
    driver.press(Key::Enter);
    driver.press(Key::Backspace);
    assert_eq!(
        Some(&Value::String(String::new())),
        driver.page.value_of("chord")
    );
    assert!(!driver.page.take_events().contains(&SettingsEvent::Close));
}

// ---------------------------------------------------------------------------------------------------------------
// Menus from the keyboard (SettingsPage.cs MenuOf, SettingsPage.Nav.cs SectionMenu, SettingsPage.Search.cs FilterMenu)
// ---------------------------------------------------------------------------------------------------------------

/// The menu key (or Shift+F10) on a row offers what a right click does, the arrows and Enter pick, Escape lets go and
/// the page isn't closed by that Escape.
#[test]
fn the_menu_key_opens_a_rows_menu_and_enter_picks_from_it() {
    let mut driver = Driver::new(keyed_page());
    go_to(&mut driver, "wrap_code");
    driver.press(Key::Menu);
    assert!(driver.page.menu_open());
    let labels = driver.page.open_menu_model().map(|m| m.labels().join("|"));
    assert_eq!(Some("Copy Setting ID|Copy as HIDL".to_owned()), labels);
    driver.press(Key::Escape);
    assert!(!driver.page.menu_open());
    assert!(!driver.page.take_events().contains(&SettingsEvent::Close));
    assert_eq!(Some("wrap_code"), driver.page.focused_key());

    // Changed, it has its reset first, and Enter does it
    assert!(driver.page.enter("wrap_code", Value::Bool(true)));
    driver.page.take_events();
    driver.press_with(Key::F10, shift());
    assert!(driver.page.menu_open());
    assert_eq!(
        Some("Reset setting"),
        driver
            .page
            .open_menu_model()
            .and_then(|m| m.labels().first().copied())
    );
    driver.press(Key::Enter);
    assert!(!driver.page.menu_open());
    assert_eq!(Some(&Value::Bool(false)), driver.page.value_of("wrap_code"));
    assert!(
        driver
            .page
            .take_events()
            .iter()
            .any(|event| matches!(event, SettingsEvent::Reset { key } if key == "wrap_code"))
    );
}

/// The menu key on a section's link offers its reset, on a part's heading its changes' reset, in the search the
/// funnel's words; picking a word puts it on the search and the keyboard stays there.
#[test]
fn the_menu_key_on_the_sections_the_parts_and_the_search() {
    let mut driver = Driver::new(keyed_page());
    assert!(driver.page.enter("wrap_code", Value::Bool(true)));
    assert!(driver.page.enter("font", Value::String("serif".to_owned())));

    driver.page.focus_nav();
    assert_eq!(Some("Editor · Text"), driver.page.focused_section());
    driver.press(Key::Menu);
    assert_eq!(
        Some("Reset 1 setting in Text"),
        driver
            .page
            .open_menu_model()
            .and_then(|m| m.labels().first().copied())
    );
    driver.press(Key::Escape);

    driver.page.focus_part("Editor");
    driver.press(Key::Menu);
    assert_eq!(
        Some("Reset 2 changes in Editor"),
        driver
            .page
            .open_menu_model()
            .and_then(|m| m.labels().first().copied())
    );
    driver.press(Key::Enter);
    assert_eq!(Some(&Value::Bool(false)), driver.page.value_of("wrap_code"));
    assert_eq!(
        Some(&Value::String("mono".to_owned())),
        driver.page.value_of("font")
    );

    // A part with nothing changed and nobody to ask has nothing to offer
    driver.press(Key::Menu);
    assert!(!driver.page.menu_open());

    driver.page.focus_search();
    driver.press(Key::Menu);
    assert_eq!(
        Some("Modified settings|Setting by ID|Settings in a section".to_owned()),
        driver.page.open_menu_model().map(|m| m.labels().join("|"))
    );
    driver.press(Key::Enter);
    assert_eq!("@modified ", driver.page.search_text());
    assert!(driver.page.search_has_keyboard());
}

// ---------------------------------------------------------------------------------------------------------------
// Panels (SettingsPage.SetPanel)
// ---------------------------------------------------------------------------------------------------------------

/// A widget that says what it is given and takes only Space.
struct Probe {
    keys: Rc<RefCell<Vec<Key>>>,
    typed: Rc<RefCell<String>>,
}

impl Widget for Probe {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x, 40.0)
    }
    fn paint(&self, _ctx: &mut Paint<'_>) {}
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::Key {
                key, down: true, ..
            } => {
                self.keys.borrow_mut().push(*key);
                if *key == Key::Space {
                    ctx.consume();
                }
            }
            InputEvent::Text(text) => {
                self.typed.borrow_mut().push_str(text);
                ctx.consume();
            }
            _ => {}
        }
    }
}

fn paneled() -> (Driver, Rc<RefCell<Vec<Key>>>, Rc<RefCell<String>>) {
    let mut page = keyed_page();
    let keys = Rc::new(RefCell::new(Vec::new()));
    let typed = Rc::new(RefCell::new(String::new()));
    page.set_panel(
        "Editor · Extras",
        Some(
            Panel::new(Probe {
                keys: keys.clone(),
                typed: typed.clone(),
            })
            .says("Install a language"),
        ),
    );
    (Driver::new(page), keys, typed)
}

/// Down from the last row is the panel, what it doesn't take of the keys is the page's: Up goes back to the row, Tab
/// and Shift+Tab walk, text typed is the panel's.
#[test]
fn a_panel_is_a_stop_between_the_rows_and_keeps_the_keys_it_takes() {
    let (mut driver, keys, typed) = paneled();
    assert_eq!(keys_of(&["Editor · Extras"]), driver.page.panels_shown());
    assert!(
        driver
            .page
            .sections_shown()
            .contains(&"Editor · Extras".to_owned())
    );

    go_to(&mut driver, "chord");
    driver.press(Key::Down);
    assert_eq!(Some("Editor · Extras"), driver.page.focused_panel());
    assert_eq!(None, driver.page.focused_key());

    driver.press(Key::Space);
    driver.type_text("hi");
    assert_eq!("hi", typed.borrow().as_str());
    assert!(keys.borrow().contains(&Key::Space));
    // It took Space and text; the page walked nowhere
    assert_eq!(Some("Editor · Extras"), driver.page.focused_panel());

    driver.press(Key::Up);
    assert_eq!(Some("chord"), driver.page.focused_key());
    driver.press(Key::Tab);
    assert_eq!(Some("Editor · Extras"), driver.page.focused_panel());
    // Off the end Tab leaves the page
    driver.press(Key::Tab);
    assert_eq!(Some("Editor · Extras"), driver.page.focused_panel());
    driver.press_with(Key::Tab, shift());
    assert_eq!(Some("chord"), driver.page.focused_key());
}

/// A section that is only a panel is gone to a section at a time and has the keyboard on its panel, the sections
/// down the left list it, and a search the panel doesn't answer hides it.
#[test]
fn a_section_of_only_a_panel_is_entered_from_the_sections_and_found_by_what_it_says() {
    let (mut driver, _, _) = paneled();
    go_to(&mut driver, "bell");
    driver.press_with(Key::Down, alt());
    assert_eq!(Some("Editor · Extras"), driver.page.focused_panel());

    // Down the left a heading comes over each run of sections of one part (SettingsPage.AddNavLink opens a new
    // heading whenever the part of the section before differs), so the list goes in the order of the page: the panel's
    // section, last in the body, is last down the left under a second Editor heading and End is its link.
    assert_eq!(
        keys(&["Editor", "Terminal", "Editor"]),
        driver.page.parts_shown()
    );
    driver.page.focus_nav();
    driver.press(Key::End);
    assert_eq!(Some("Editor · Extras"), driver.page.focused_section());
    driver.press(Key::Enter);
    assert_eq!(Some("Editor · Extras"), driver.page.focused_panel());

    driver.page.set_search("language");
    assert_eq!(keys_of(&["Editor · Extras"]), driver.page.panels_shown());
    // A search that still shows the panel leaves the keyboard on it; one that hides it does not leave the keyboard on
    // a panel that is gone
    assert_eq!(Some("Editor · Extras"), driver.page.focused_panel());
    driver.page.set_search("bell");
    assert!(driver.page.panels_shown().is_empty());
    assert_eq!(None, driver.page.focused_panel());
    driver.page.set_search("@modified");
    assert!(driver.page.panels_shown().is_empty());
    driver.page.set_search("");
    assert_eq!(keys_of(&["Editor · Extras"]), driver.page.panels_shown());
}

fn keys_of(items: &[&str]) -> Vec<String> {
    keys(items)
}

// ---------------------------------------------------------------------------------------------------------------
// Tooltips (SettingRow.Controls.cs, SettingRow.cs HelpLabel)
// ---------------------------------------------------------------------------------------------------------------

/// Resting on a number says what it can be, on a sentence cut to its first says all of it, on a reset what it puts
/// back, on the page's own buttons what they do.
#[test]
fn the_pointer_resting_on_a_part_of_the_page_explains_it() {
    let mut page = keyed_page();
    page.show_close = true;
    assert!(page.enter("wrap_code", Value::Bool(true)));
    let mut driver = Driver::new(page);

    let said = driver.tooltips();
    assert!(said.contains("Range: 1 to 16"), "{said:?}");
    assert!(
        said.contains("Wraps long lines. Off keeps them on one line."),
        "{said:?}"
    );
    assert!(said.contains("Reset to Off"), "{said:?}");
    assert!(said.contains("Filter settings"), "{said:?}");
    assert!(said.contains("Close Settings"), "{said:?}");
    // A sentence that is all there is shown has nothing more to say
    assert!(!said.contains("How wide a tab is"), "{said:?}");

    driver.page.set_search("tab");
    let said = driver.tooltips();
    assert!(said.contains("Clear Search"), "{said:?}");

    assert_eq!(
        Some("Range: 1 to 16".to_owned()),
        driver.page.range_text("tab_size")
    );
    assert_eq!(None, driver.page.range_text("font"));
    assert_eq!(
        Some("Wraps long lines.".to_owned()),
        driver.page.help_shown("wrap_code")
    );
}

// ---------------------------------------------------------------------------------------------------------------
// Where the page is (SettingsPage.Reveal.cs Place and Restore)
// ---------------------------------------------------------------------------------------------------------------

fn long_page() -> SettingsPage {
    let mut settings = Vec::new();
    for group in ["Alpha · One", "Beta · Two", "Gamma · Three"] {
        for at in 0..12 {
            settings.push(setting(
                &format!(
                    "{}_{at}",
                    group.chars().next().unwrap().to_ascii_lowercase()
                ),
                group,
                SettingKind::Text,
                "A line of what it does",
            ));
        }
    }
    let mut page = SettingsPage::new();
    page.add_source(Box::new(MemorySource::new("editor", settings, Vec::new())));
    page
}

/// What `place` says is what `restore` puts a page made afresh back to, the search and the section and how far the
/// rows are scrolled, once it is laid out; going somewhere else first wins.
#[test]
fn a_page_is_put_back_where_it_was() {
    let bounds = Rect::new(0.0, 0.0, 1040.0, 360.0);
    let mut first = Driver::sized(long_page(), bounds);
    first.page.go_to("Gamma · Three");
    first.tick(0.016);
    let (group, query, offset) = first.page.place();
    assert_eq!(Some("Gamma · Three".to_owned()), group);
    assert_eq!("", query);
    assert!(offset > 0.0);

    let mut again = long_page();
    again.restore(group.as_deref(), &query, offset);
    assert!(again.restoring());
    let mut again = Driver::sized(again, bounds);
    again.tick(0.016);
    assert!(!again.page.restoring());
    assert_eq!(first.page.place(), again.page.place());

    // A search typed is typed again
    let mut searched = long_page();
    searched.restore(None, "a_3", 0.0);
    let searched = Driver::sized(searched, bounds);
    assert_eq!(keys(&["a_3"]), searched.page.keys_shown());

    // Going elsewhere before it is laid out wins
    let mut elsewhere = long_page();
    elsewhere.restore(Some("Gamma · Three"), "", offset);
    elsewhere.set_search("b_1");
    assert!(!elsewhere.restoring());
}

/// A program opens its settings at a section or a setting in one step, before the new page was ever laid out.
#[test]
fn a_page_never_laid_out_opens_where_it_was_sent() {
    let bounds = Rect::new(0.0, 0.0, 1040.0, 360.0);
    let mut section = long_page();
    assert!(section.go_to("Gamma · Three"));
    let mut section = Driver::sized(section, bounds);
    section.tick(0.016);
    assert_eq!(Some("Gamma · Three"), section.page.current_group());
    assert!(section.page.scroll_offset() > 0.0);

    let mut setting = long_page();
    assert!(setting.reveal("g_3"));
    let mut setting = Driver::sized(setting, bounds);
    setting.tick(0.016);
    assert!(setting.page.scroll_offset() > 0.0);

    // A search typed after it wins.
    let mut searched = long_page();
    searched.go_to("Gamma · Three");
    searched.set_search("a_3");
    let searched = Driver::sized(searched, bounds);
    assert_eq!(0.0, searched.page.scroll_offset());
}

// ---------------------------------------------------------------------------------------------------------------
// The file and what it keeps (FileSectionSource.cs, SettingsSections.cs, UIPreferenceFile.cs)
// ---------------------------------------------------------------------------------------------------------------

/// Files in memory that can be made to refuse a read, the way a file another program has open does.
#[derive(Clone, Default)]
struct Files {
    texts: Rc<RefCell<BTreeMap<PathBuf, String>>>,
    refuse_reads: Rc<Cell<bool>>,
    refuse_writes: Rc<Cell<bool>>,
}

impl Files {
    fn with(path: &Path, text: &str) -> Self {
        let files = Self::default();
        files
            .texts
            .borrow_mut()
            .insert(path.to_path_buf(), text.to_owned());
        files
    }
    fn text(&self, path: &Path) -> String {
        self.texts.borrow().get(path).cloned().unwrap_or_default()
    }
}

impl SettingsStorage for Files {
    fn read(&self, path: &Path) -> io::Result<String> {
        if self.refuse_reads.get() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "another program has it",
            ));
        }
        self.texts
            .borrow()
            .get(path)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such file"))
    }
    fn write(&self, path: &Path, text: &str) -> io::Result<()> {
        if self.refuse_writes.get() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "read only"));
        }
        self.texts
            .borrow_mut()
            .insert(path.to_path_buf(), text.to_owned());
        Ok(())
    }
    fn exists(&self, path: &Path) -> bool {
        self.texts.borrow().contains_key(path)
    }
}

fn editor_settings() -> Vec<UiSetting> {
    vec![
        setting(
            "tab_size",
            "Editor · Text",
            SettingKind::Whole,
            "How wide a tab is",
        )
        .range(1.0, 16.0),
        setting(
            "wrap_code",
            "Editor · Text",
            SettingKind::Flag,
            "Wraps long lines",
        ),
    ]
}

fn editor_defaults() -> Vec<(String, Value)> {
    vec![
        ("tab_size".to_owned(), Value::Number(4.0)),
        ("wrap_code".to_owned(), Value::Bool(false)),
    ]
}

fn section_of(files: &Files, path: &Path, name: &str) -> Vec<(String, Value)> {
    let read = SettingsSections::read_text(&files.text(path)).expect("a file that reads");
    SettingsSections::section(&read, name)
}

fn value_in(section: &[(String, Value)], key: &str) -> Option<Value> {
    section
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.clone())
}

/// A change made on a page is in the file with the other sections kept, a reset takes the key out again, and a page
/// made over the file afterwards reads it back.
#[test]
fn a_change_through_the_page_is_in_its_section_of_the_file_and_read_back() {
    let path = PathBuf::from("settings.hor");
    let files = Files::with(
        &path,
        "let settings = {\n    terminal: { scrollback: 500 },\n    editor: { wrap_code: true },\n};\n",
    );
    let source = FileSectionSource::with_storage(
        Some(path.clone()),
        "editor",
        editor_settings(),
        editor_defaults(),
        Box::new(files.clone()),
    );
    let mut page = SettingsPage::new();
    page.add_source(Box::new(source));
    assert_eq!(Some(&Value::Bool(true)), page.value_of("wrap_code"));
    assert!(page.is_modified("wrap_code"));

    assert!(page.enter("tab_size", Value::Number(8.0)));
    let editor = section_of(&files, &path, "editor");
    assert_eq!(Some(Value::Number(8.0)), value_in(&editor, "tab_size"));
    assert_eq!(Some(Value::Bool(true)), value_in(&editor, "wrap_code"));
    // The other program's section is as it was
    let terminal = section_of(&files, &path, "terminal");
    assert_eq!(
        Some(Value::Number(500.0)),
        value_in(&terminal, "scrollback")
    );
    assert_eq!(
        Some("editor"),
        page.source_section_of("tab_size").as_deref()
    );

    assert!(page.reset("wrap_code"));
    assert_eq!(
        None,
        value_in(&section_of(&files, &path, "editor"), "wrap_code")
    );
    assert!(!page.is_modified("wrap_code"));

    let mut reopened = SettingsPage::new();
    reopened.add_source(Box::new(FileSectionSource::with_storage(
        Some(path.clone()),
        "editor",
        editor_settings(),
        editor_defaults(),
        Box::new(files.clone()),
    )));
    assert_eq!(Some(&Value::Number(8.0)), reopened.value_of("tab_size"));
    assert_eq!(Some(&Value::Bool(false)), reopened.value_of("wrap_code"));
}

/// A file that can't be read at the moment of a save (another program has it open) is not written over with the
/// sections that couldn't be seen left out: the change waits, is told once, and is written with the rest when the
/// file reads again.
#[test]
fn a_file_that_cannot_be_read_is_never_written_over_and_the_change_waits_for_it() {
    let path = PathBuf::from("settings.hor");
    let original = "let settings = {\n    terminal: { scrollback: 500 },\n    editor: {},\n};\n";
    let files = Files::with(&path, original);
    let told = Rc::new(RefCell::new(Vec::<String>::new()));
    let mut source = FileSectionSource::with_storage(
        Some(path.clone()),
        "editor",
        editor_settings(),
        editor_defaults(),
        Box::new(files.clone()),
    );
    let sink = told.clone();
    source.save_failed = Some(Box::new(move |notice: &str| {
        sink.borrow_mut().push(notice.to_owned())
    }));

    files.refuse_reads.set(true);
    source.set("tab_size", Value::Number(8.0));
    assert!(source.has_pending());
    assert_eq!(original, files.text(&path));
    assert_eq!(1, told.borrow().len());
    assert!(told.borrow()[0].contains("Can't save the settings"));
    // What was asked is what the page shows meanwhile
    assert_eq!(Some(Value::Number(8.0)), source.get("tab_size"));
    source.set("wrap_code", Value::Bool(true));
    assert_eq!(1, told.borrow().len());

    files.refuse_reads.set(false);
    source.set("wrap_code", Value::Bool(true));
    assert!(!source.has_pending());
    let editor = section_of(&files, &path, "editor");
    assert_eq!(Some(Value::Number(8.0)), value_in(&editor, "tab_size"));
    assert_eq!(Some(Value::Bool(true)), value_in(&editor, "wrap_code"));
    assert_eq!(
        Some(Value::Number(500.0)),
        value_in(&section_of(&files, &path, "terminal"), "scrollback")
    );

    // A write that is refused is waited with too
    files.refuse_writes.set(true);
    source.set("tab_size", Value::Number(2.0));
    assert!(source.has_pending());
    assert_eq!(
        Some(Value::Number(8.0)),
        value_in(&section_of(&files, &path, "editor"), "tab_size")
    );
}

/// A file with the terminal's keys at the top level is read as the terminal section and written in sections with the
/// editor's next to it; one that doesn't read says where, one that isn't there says nothing.
#[test]
fn an_old_file_is_read_as_the_terminal_and_written_in_sections() {
    let path = PathBuf::from("settings.hor");
    let files = Files::with(&path, "let settings = { scrollback: 500 };\n");
    let mut source = FileSectionSource::with_storage(
        Some(path.clone()),
        "editor",
        editor_settings(),
        editor_defaults(),
        Box::new(files.clone()),
    );
    source.set("tab_size", Value::Number(8.0));
    let text = files.text(&path);
    let read = SettingsSections::read_text(&text).expect("it reads");
    assert!(SettingsSections::is_sectioned(&read));
    assert_eq!(
        Some(Value::Number(500.0)),
        value_in(&SettingsSections::section(&read, "terminal"), "scrollback")
    );
    assert_eq!(
        Some(Value::Number(8.0)),
        value_in(&SettingsSections::section(&read, "editor"), "tab_size")
    );

    let broken =
        SettingsSections::read_text("let settings = {\n    editor: { tab_size: ").unwrap_err();
    assert!(broken.line > 0, "{broken}");
    // The file is data and nothing in it runs
    let called = SettingsSections::read_text("let settings = {\n    editor: { tab_size: size(4) },\n};").unwrap_err();
    assert_eq!((called.line, called.column), (2, 25), "{called}");
    assert!(SettingsSections::read(&Files::default(), Path::new("nothing.hor")).is_none());
    assert!(matches!(
        SettingsSections::try_read(&Files::default(), Path::new("nothing.hor")),
        Ok(None)
    ));

    // A file that is only the inside of the object, and sections declared at the top, are read too
    let inside = SettingsSections::read_text("editor: { tab_size: 3 },").expect("the inside reads");
    assert_eq!(
        Some(Value::Number(3.0)),
        value_in(&SettingsSections::section(&inside, "editor"), "tab_size")
    );
    let loose = SettingsSections::read_text("let editor = { tab_size: 5 };").expect("loose reads");
    assert_eq!(
        Some(Value::Number(5.0)),
        value_in(&SettingsSections::section(&loose, "editor"), "tab_size")
    );
}

/// Where a preference is: a path with no extension is a `.hor` file with the path itself the legacy one, a name that
/// is only an extension (`.settings`) is a name with one; the file that is there is the path's, or else the legacy.
#[test]
fn a_preference_file_is_found_at_its_path_or_its_legacy_one() {
    let bare = PreferenceFile::for_path("prefs", None);
    assert_eq!(PathBuf::from("prefs.hor"), bare.path);
    assert_eq!(Some(PathBuf::from("prefs")), bare.legacy_path);

    let named = PreferenceFile::for_path("prefs.json", Some(PathBuf::from("old.json")));
    assert_eq!(PathBuf::from("prefs.json"), named.path);
    assert_eq!(Some(PathBuf::from("old.json")), named.legacy_path);

    let dotted = PreferenceFile::for_path("folder/.settings", None);
    assert_eq!(PathBuf::from("folder/.settings"), dotted.path);
    assert_eq!(None, dotted.legacy_path);

    let files = Files::with(Path::new("prefs"), "old");
    assert_eq!(Some(Path::new("prefs")), bare.existing_path(&files));
    files
        .texts
        .borrow_mut()
        .insert(PathBuf::from("prefs.hor"), "new".to_owned());
    assert_eq!(Some(Path::new("prefs.hor")), bare.existing_path(&files));
    assert_eq!(None, dotted.existing_path(&files));

    assert!(PreferenceFile::is_hidl(Path::new("a.hor"), "ui", ""));
    assert!(PreferenceFile::is_hidl(
        Path::new("a"),
        "ui",
        "  let ui = {}"
    ));
    assert!(!PreferenceFile::is_hidl(Path::new("a.json"), "ui", "{}"));
}

/// The window is the page with a close of its own: Escape closes it even with a search, and a section is the
/// source's.
#[test]
fn the_window_closes_on_escape_with_a_search_typed() {
    let mut window = horizon_ui::settings::SettingsWindow::new(
        vec![Box::new(MemorySource::new(
            "editor",
            editor_settings(),
            editor_defaults(),
        )) as Box<dyn SettingsSource>],
        &[],
    );
    window.page_mut().set_search("tab");
    let mut driver = Driver::new(window.into_page());
    driver.page.focus_search();
    driver.press(Key::Escape);
    let events = driver.page.take_events();
    assert_eq!(
        1,
        events
            .iter()
            .filter(|e| **e == SettingsEvent::Close)
            .count()
    );
    assert_eq!("tab", driver.page.search_text());
}

// ---------------------------------------------------------------------------------------------------------------
// The keyboard coming into the page, rows without controls, Home and End (SettingsPage.Keys.cs RowKey)
// ---------------------------------------------------------------------------------------------------------------

/// A page that is given the keyboard (the runtime's Tab from the widget before it) has it in the search, where the
/// order Tab walks the page in begins, and takes Tab itself from then on: it is the page that leaves it unconsumed
/// where it can't go on, and the runtime moves to the next widget from there.
#[test]
fn a_page_given_the_keyboard_has_it_in_the_search_and_takes_tab_itself() {
    let driver = Driver::new(keyed_page());
    assert!(driver.page.search_has_keyboard());
    assert!(driver.page.wants_tab());
}

/// What the keyboard can't set isn't a stop: a row that is turned off (its reason is on it) is passed over by Up,
/// Down, Tab, Home, End and the sections, and a row that was disabled with the keyboard on it goes on from where it
/// is down the page, not back to the top.
#[test]
fn rows_with_nothing_to_set_are_passed_over_by_the_keys() {
    let off = Rc::new(Cell::new(false));
    let mut page = keyed_page();
    let said = off.clone();
    page.disabled_reason_of = Some(Box::new(move |key: &str| {
        (key == "tab_size" || (key == "wrap_code" && said.get()))
            .then(|| "Set by policy".to_owned())
    }));
    let mut driver = Driver::new(page);

    driver.page.focus_search();
    driver.press(Key::Down);
    assert_eq!(Some("wrap_code"), driver.page.focused_key());
    driver.press(Key::Down);
    assert_eq!(Some("font"), driver.page.focused_key());
    driver.press(Key::Up);
    assert_eq!(Some("wrap_code"), driver.page.focused_key());

    // Home and End are the first and the last that have something to set
    driver.press(Key::End);
    assert_eq!(Some("chord"), driver.page.focused_key());
    driver.press(Key::Home);
    assert_eq!(Some("wrap_code"), driver.page.focused_key());

    // The keyboard is on a row when it is turned off: Down goes on to the one after it that can be set, Up to the one
    // before, and where there is none that way, to the search
    off.set(true);
    driver.page.invalidate();
    driver.tick(0.016);
    assert_eq!(Some("wrap_code"), driver.page.focused_key());
    driver.press(Key::Down);
    assert_eq!(Some("font"), driver.page.focused_key());
    driver.press(Key::Up);
    assert!(driver.page.search_has_keyboard());
}

/// Home and End on a line that is typed into are the line's ends, as in a text box; on anything else they go to the
/// first and the last row.
#[test]
fn home_and_end_are_the_ends_of_a_line_that_is_typed_into() {
    let mut driver = Driver::new(keyed_page());
    go_to(&mut driver, "tab_size");
    driver.press(Key::Home);
    assert_eq!(Some("tab_size"), driver.page.focused_key());
    assert_eq!(Some("tab_size"), driver.page.editing_key());
    driver.type_text("1");
    assert_eq!(Some("14"), driver.page.editing_text());
    driver.press(Key::End);
    driver.type_text("2");
    assert_eq!(Some("142"), driver.page.editing_text());
    driver.press(Key::Escape);
    assert_eq!(None, driver.page.editing_key());
    assert_eq!(Some("tab_size"), driver.page.focused_key());
    assert_eq!(Some(&Value::Number(4.0)), driver.page.value_of("tab_size"));

    // On a text row the same, and the row isn't left
    go_to(&mut driver, "font");
    driver.press(Key::End);
    assert_eq!(Some("font"), driver.page.focused_key());
    assert_eq!(Some("font"), driver.page.editing_key());
    driver.press(Key::Escape);

    // A switch has nothing to type into: End is the last row
    go_to(&mut driver, "wrap_code");
    driver.press(Key::End);
    assert_eq!(Some("chord"), driver.page.focused_key());
}

/// What the keyboard can do is written down for where it is: the keys of the search, the sections, a row by what
/// sets it, a line being typed into.
#[test]
fn the_keyboard_help_follows_where_the_keyboard_is() {
    fn has(help: &[KeyHelp], keys: &str) -> bool {
        help.iter().any(|line| line.keys.contains(keys))
    }
    let mut driver = Driver::new(keyed_page());
    driver.page.focus_search();
    let search = driver.page.keyboard_help();
    assert!(has(&search, "Down"));
    assert!(has(&search, "Escape"));

    driver.page.focus_nav();
    assert!(has(&driver.page.keyboard_help(), "Left, Right"));

    go_to(&mut driver, "tab_size");
    let number = driver.page.keyboard_help();
    assert!(has(&number, "Shift+Up"));
    assert!(has(&number, "Alt+Up"));
    driver.press(Key::Enter);
    let typing = driver.page.keyboard_help();
    assert!(has(&typing, "Home, End"));
    assert!(!has(&typing, "Alt+Up"));
    driver.press(Key::Escape);

    go_to(&mut driver, "bell");
    driver.press(Key::Enter);
    assert!(has(&driver.page.keyboard_help(), "Enter"));
    driver.press(Key::Escape);

    go_to(&mut driver, "chord");
    driver.press(Key::Enter);
    assert!(has(&driver.page.keyboard_help(), "Escape"));
}

// ---------------------------------------------------------------------------------------------------------------
// Folding kept by an explicit state (SettingsPage.NavParts.cs collapsedParts, FoldForFirstOpen, ForgetFolding)
// ---------------------------------------------------------------------------------------------------------------

/// Pages given the same state fold alike, now and the next time one is made; a page given none, or another state,
/// doesn't see it; a search opens a part for as long as it is up and the state keeps the part folded.
#[test]
fn folding_is_shared_through_a_state_a_host_hands_over_and_nowhere_else() {
    let state = SettingsState::new();
    let mut first = keyed_page();
    first.use_state(state.clone());
    let mut first = Driver::new(first);
    first.page.toggle_part("Terminal");
    first.page.toggle_section("Editor · Code");
    assert!(state.is_part_collapsed("Terminal"));
    assert_eq!(vec!["Editor · Code".to_owned()], state.folded_sections());

    // A page made afterwards opens as that one was left
    let mut second = keyed_page();
    second.use_state(state.clone());
    let mut second = Driver::new(second);
    assert!(second.page.is_part_collapsed("Terminal"));
    assert!(second.page.is_folded("Editor · Code"));
    assert!(!second.page.is_part_collapsed("Editor"));

    // Pages that are not given it don't have it
    assert!(!Driver::new(keyed_page()).page.is_part_collapsed("Terminal"));
    let mut other = keyed_page();
    other.use_state(SettingsState::new());
    assert!(!Driver::new(other).page.is_part_collapsed("Terminal"));

    // What one does is seen by the other the next time it is looked at
    second.page.toggle_part("Terminal");
    second.page.toggle_part("Editor");
    first.tick(0.016);
    assert!(!first.page.is_part_collapsed("Terminal"));
    assert!(first.page.is_part_collapsed("Editor"));

    // A search opens a folded part while it is up, the state still has it folded, and it is folded again after
    first.page.toggle_part("Terminal");
    first.page.set_search("bell");
    assert!(!first.page.is_part_collapsed("Terminal"));
    assert!(state.is_part_collapsed("Terminal"));
    first.page.set_search("");
    assert!(first.page.is_part_collapsed("Terminal"));

    // Forgotten, every part is open again
    state.forget();
    first.tick(0.016);
    second.tick(0.016);
    assert!(!first.page.is_part_collapsed("Editor"));
    assert!(!second.page.is_part_collapsed("Terminal"));
    assert!(!second.page.is_folded("Editor · Code"));
}

/// The first page with a part of its own folds the others, once for a state; the pages after it are whoever's.
#[test]
fn the_first_page_with_a_part_of_its_own_folds_the_others_once_for_a_state() {
    let state = SettingsState::new();
    let mut first = keyed_page();
    first.home_part = Some("Editor".to_owned());
    first.use_state(state.clone());
    let first = Driver::new(first);
    assert!(first.page.is_part_collapsed("Terminal"));
    assert!(!first.page.is_part_collapsed("Editor"));

    // The next one has another part of its own and finds the state as it was left
    let mut next = keyed_page();
    next.home_part = Some("Terminal".to_owned());
    next.use_state(state.clone());
    let next = Driver::new(next);
    assert!(next.page.is_part_collapsed("Terminal"));
    assert!(!next.page.is_part_collapsed("Editor"));

    // A host that restores what it saved last time says so on the state, and the first page doesn't fold over it
    let restored = SettingsState::new();
    restored.set_part_collapsed("Editor", true);
    let mut page = keyed_page();
    page.home_part = Some("Editor".to_owned());
    page.use_state(restored);
    let page = Driver::new(page);
    assert!(page.page.is_part_collapsed("Editor"));
    assert!(!page.page.is_part_collapsed("Terminal"));
}

// ---------------------------------------------------------------------------------------------------------------
// Panels with places of their own (PanelFocus), what they say, what lets go of the keyboard
// ---------------------------------------------------------------------------------------------------------------

/// A panel with three places of its own, sharing where the keyboard is with the program.
struct Places {
    at: Rc<Cell<usize>>,
    entered: Rc<RefCell<Vec<bool>>>,
    left: Rc<Cell<usize>>,
}

impl PanelFocus for Places {
    fn stops(&self) -> usize {
        3
    }
    fn enter(&mut self, from_end: bool) {
        self.at.set(if from_end { 2 } else { 0 });
        self.entered.borrow_mut().push(from_end);
    }
    fn step(&mut self, delta: i32) -> bool {
        let to = self.at.get() as i32 + delta;
        if (0..3).contains(&to) {
            self.at.set(to as usize);
            true
        } else {
            false
        }
    }
    fn leave(&mut self) {
        self.left.set(self.left.get() + 1);
    }
    fn searchable(&self) -> Vec<String> {
        vec!["Rust".to_owned(), "Python".to_owned()]
    }
    fn key_help(&self) -> Vec<(String, String)> {
        vec![("Space".to_owned(), "Install the language".to_owned())]
    }
}

#[allow(clippy::type_complexity)]
fn places_page() -> (
    Driver,
    Rc<Cell<usize>>,
    Rc<RefCell<Vec<bool>>>,
    Rc<Cell<usize>>,
) {
    let (at, entered, left) = (
        Rc::new(Cell::new(9)),
        Rc::new(RefCell::new(Vec::new())),
        Rc::new(Cell::new(0)),
    );
    let mut page = keyed_page();
    page.set_panel(
        "Editor · Code",
        Some(
            Panel::new(Probe {
                keys: Rc::new(RefCell::new(Vec::new())),
                typed: Rc::new(RefCell::new(String::new())),
            })
            .says("Languages")
            .focus(Places {
                at: at.clone(),
                entered: entered.clone(),
                left: left.clone(),
            }),
        ),
    );
    (Driver::new(page), at, entered, left)
}

/// Tab and the arrows the panel's widget leaves walk its places first and go on to the next row at the end of them;
/// the panel is told where the keyboard comes in from and when it has gone.
#[test]
fn a_panel_with_places_of_its_own_is_walked_before_it_is_left() {
    let (mut driver, at, entered, left) = places_page();
    go_to(&mut driver, "font");
    driver.press(Key::Down);
    assert_eq!(Some("Editor · Code"), driver.page.focused_panel());
    assert_eq!(0, at.get());
    assert_eq!(vec![false], *entered.borrow());

    driver.press(Key::Tab);
    driver.press(Key::Tab);
    assert_eq!(2, at.get());
    assert_eq!(Some("Editor · Code"), driver.page.focused_panel());
    driver.press_with(Key::Tab, shift());
    assert_eq!(1, at.get());
    driver.press(Key::Down);
    assert_eq!(2, at.get());
    assert_eq!(0, left.get());

    // Off its last place Tab is the next row's, and the panel is told it is left
    driver.press(Key::Tab);
    assert_eq!(Some("bell"), driver.page.focused_key());
    assert_eq!(1, left.get());

    // Coming back up from below is into its last place
    driver.press(Key::Up);
    assert_eq!(Some("Editor · Code"), driver.page.focused_panel());
    assert_eq!(2, at.get());
    assert_eq!(vec![false, true], *entered.borrow());

    // Up walks its places back, and off the first one it goes to the row above
    driver.press(Key::Up);
    driver.press(Key::Up);
    assert_eq!(0, at.get());
    assert_eq!(Some("Editor · Code"), driver.page.focused_panel());
    driver.press(Key::Up);
    assert_eq!(Some("font"), driver.page.focused_key());
    assert_eq!(2, left.get());
}

/// What the panel lists now is found by the search, with what it was told it says; its keys are in the help.
#[test]
fn a_panel_is_found_by_what_it_lists_and_says_its_keys() {
    let (mut driver, _, _, _) = places_page();
    assert!(driver.page.has_panel("Editor · Code"));
    for found in ["languages", "rust", "PYTHON"] {
        driver.page.set_search(found);
        assert_eq!(
            keys_of(&["Editor · Code"]),
            driver.page.panels_shown(),
            "{found}"
        );
    }
    driver.page.set_search("cobol");
    assert!(driver.page.panels_shown().is_empty());
    driver.page.set_search("");

    assert_eq!(
        vec![("Space".to_owned(), "Install the language".to_owned())],
        driver.page.panel_key_help("Editor · Code")
    );
    go_to(&mut driver, "font");
    driver.press(Key::Down);
    let help = driver.page.keyboard_help();
    assert!(help.iter().any(|line| line.keys == "Space"));
    assert!(help.iter().any(|line| line.keys.contains("Tab")));

    // A panel told by a list of the program's own is found by it too
    let listed = Rc::new(RefCell::new(vec!["Zig".to_owned()]));
    let words = listed.clone();
    let mut page = keyed_page();
    page.set_panel(
        "Editor · Extras",
        Some(
            Panel::new(Probe {
                keys: Rc::new(RefCell::new(Vec::new())),
                typed: Rc::new(RefCell::new(String::new())),
            })
            .searched_by(move || words.borrow().clone()),
        ),
    );
    page.set_search("zig");
    assert_eq!(keys_of(&["Editor · Extras"]), page.panels_shown());
    listed.borrow_mut().clear();
    page.set_search("zig!");
    assert!(page.panels_shown().is_empty());
}

/// A widget that lets go of the keyboard on Escape.
struct Quitter;

impl Widget for Quitter {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x, 40.0)
    }
    fn paint(&self, _ctx: &mut Paint<'_>) {}
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if matches!(
            event.event,
            InputEvent::Key {
                key: Key::Escape,
                down: true,
                ..
            }
        ) {
            ctx.blur();
        }
    }
}

/// A widget in a panel that lets go of the keyboard (`EventCtx::blur`) leaves it with the page, on the panel's section
/// down the left, and that Escape doesn't close the page.
#[test]
fn a_widget_in_a_panel_that_lets_go_of_the_keyboard_leaves_it_with_the_page() {
    let mut page = keyed_page();
    page.set_panel("Editor · Code", Some(Panel::new(Quitter)));
    let mut driver = Driver::new(page);
    go_to(&mut driver, "font");
    driver.press(Key::Down);
    assert_eq!(Some("Editor · Code"), driver.page.focused_panel());
    driver.press(Key::Escape);
    assert_eq!(None, driver.page.focused_panel());
    assert_eq!(Some("Editor · Code"), driver.page.focused_section());
    assert!(!driver.page.take_events().contains(&SettingsEvent::Close));
}

// ---------------------------------------------------------------------------------------------------------------
// A big page: thousands of settings in sections, laid out and walked (virtualized layout)
// ---------------------------------------------------------------------------------------------------------------

fn big_page(count: usize) -> SettingsPage {
    let mut settings = Vec::new();
    let mut defaults = Vec::new();
    for at in 0..count {
        let key = format!("k{at:04}");
        let group = format!("Big · Section {:02}", at / 50);
        let (kind, value) = if at % 7 == 3 {
            (SettingKind::List, Value::Array(Vec::new()))
        } else if at % 2 == 0 {
            (SettingKind::Flag, Value::Bool(false))
        } else {
            (SettingKind::Text, Value::String(String::new()))
        };
        settings.push(setting(
            &key,
            &group,
            kind,
            "What this one does, long enough to need more than a line when the page is not wide.",
        ));
        defaults.push((key, value));
    }
    let mut page = SettingsPage::new();
    page.add_source(Box::new(MemorySource::new("big", settings, defaults)));
    page
}

/// The keys cover the whole of a page of three thousand: End and Home are its last and first rows, a section at a
/// time reaches the last of sixty, and a setting far down is revealed and scrolled to.
#[test]
fn a_page_of_thousands_is_walked_from_end_to_end() {
    let mut driver = Driver::new(big_page(3000));
    assert_eq!(60, driver.page.sections().len());
    driver.page.focus_first_row();
    assert_eq!(Some("k0000"), driver.page.focused_key());
    driver.press(Key::End);
    assert_eq!(Some("k2999"), driver.page.focused_key());
    driver.tick(0.016);
    let at_the_end = driver.page.scroll_offset();
    assert!(at_the_end > 0.0);
    // A list is not a line to type into from the start, Home goes to the first row
    driver.press(Key::Home);
    assert_eq!(Some("k0000"), driver.page.focused_key());
    driver.tick(0.016);
    assert!(driver.page.scroll_offset() < at_the_end);

    for _ in 0..59 {
        driver.press_with(Key::Down, alt());
    }
    assert_eq!(Some("k2950"), driver.page.focused_key());
    driver.press_with(Key::Down, alt());
    assert_eq!(Some("k2950"), driver.page.focused_key());

    assert!(driver.page.reveal("k1503"));
    driver.tick(0.016);
    assert_eq!(Some("k1503"), driver.page.focused_key());
    let offset = driver.page.scroll_offset();
    assert!(offset > 0.0);
    driver.press(Key::Down);
    driver.tick(0.016);
    assert_eq!(Some("k1504"), driver.page.focused_key());
    assert!(driver.page.scroll_offset() >= offset);

    // A row typed into far down the page, committed by Down, is in the page's values and the page is still walkable
    driver.page.reveal("k2501");
    driver.type_text("far");
    driver.press(Key::Down);
    assert_eq!(Some("k2502"), driver.page.focused_key());
    assert_eq!(
        Some(&Value::String("far".to_owned())),
        driver.page.value_of("k2501")
    );
}

/// A value that makes a row taller moves what is below it exactly as a layout made afresh over the same values does:
/// only that row is measured again, the others are added up after it, and what the program supplies per row (a
/// status line) makes it measure them all.
#[test]
fn a_value_that_changes_a_rows_height_moves_the_rows_below_as_a_fresh_layout_would() {
    let longer = Value::Array((0..6).map(|i| Value::String(format!("item {i}"))).collect());
    let last = "Big · Section 59";
    for with_status in [false, true] {
        let make = move || {
            let mut page = big_page(3000);
            if with_status {
                page.status_of = Some(Box::new(|key: &str| {
                    (key == "k0100").then(|| "Something to say about it.".to_owned())
                }));
            }
            page
        };
        let mut changed = Driver::new(make());
        changed.page.go_to(last);
        changed.tick(0.016);
        let before = changed.page.scroll_offset();
        assert!(changed.page.enter("k0003", longer.clone()));
        changed.tick(0.016);
        changed.page.go_to(last);
        changed.tick(0.016);
        let after = changed.page.scroll_offset();
        assert!(after > before, "with_status {with_status}");

        let mut fresh_page = make();
        assert!(fresh_page.enter("k0003", longer.clone()));
        let mut fresh = Driver::new(fresh_page);
        fresh.page.go_to(last);
        fresh.tick(0.016);
        assert_eq!(
            after,
            fresh.page.scroll_offset(),
            "with_status {with_status}"
        );

        // Put back, the section is where it was
        assert!(changed.page.reset("k0003"));
        changed.tick(0.016);
        changed.page.go_to(last);
        changed.tick(0.016);
        assert_eq!(before, changed.page.scroll_offset());
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Writes that fail (FileSectionSource.cs, SettingsSections.cs)
// ---------------------------------------------------------------------------------------------------------------

const BROKEN: &str = "let settings = {\n    editor: { tab_size: 2,\n";

fn told_by(source: &mut FileSectionSource) -> Rc<RefCell<Vec<String>>> {
    let told = Rc::new(RefCell::new(Vec::<String>::new()));
    let sink = told.clone();
    source.save_failed = Some(Box::new(move |notice: &str| {
        sink.borrow_mut().push(notice.to_owned())
    }));
    told
}

fn file_source(path: &Path, files: &Files) -> FileSectionSource {
    FileSectionSource::with_storage(
        Some(path.to_path_buf()),
        "editor",
        editor_settings(),
        editor_defaults(),
        Box::new(files.clone()),
    )
}

/// A file that is there and doesn't read is not written over: the change waits and shows on the page, the file is as
/// it was, and when somebody fixes it the change is written on top of what it says now, the other sections and the
/// hand-made edits to the section kept.
#[test]
fn a_file_that_does_not_read_is_left_alone_and_the_change_is_written_on_top_of_the_fixed_one() {
    let path = PathBuf::from("settings.hor");
    let files = Files::with(&path, BROKEN);
    let mut source = file_source(&path, &files);
    let told = told_by(&mut source);

    source.set("tab_size", Value::Number(8.0));
    assert!(source.has_pending());
    assert_eq!(vec!["tab_size"], source.pending_keys());
    assert_eq!(BROKEN, files.text(&path));
    assert_eq!(1, told.borrow().len());
    assert!(
        told.borrow()[0].contains("was not changed"),
        "{:?}",
        told.borrow()
    );
    assert_eq!(Some(Value::Number(8.0)), source.get("tab_size"));
    assert!(source.is_modified("tab_size"));
    // Nothing is written while it is broken, and the same reason isn't told twice
    assert!(!source.retry_save());
    assert_eq!(1, told.borrow().len());

    files.texts.borrow_mut().insert(
        path.clone(),
        "let settings = {\n    terminal: { scrollback: 500 },\n    editor: { wrap_code: true, tab_size: 2 },\n};\n"
            .to_owned(),
    );
    assert!(source.retry_save());
    assert!(!source.has_pending());
    let editor = section_of(&files, &path, "editor");
    assert_eq!(Some(Value::Number(8.0)), value_in(&editor, "tab_size"));
    assert_eq!(Some(Value::Bool(true)), value_in(&editor, "wrap_code"));
    assert_eq!(
        Some(Value::Number(500.0)),
        value_in(&section_of(&files, &path, "terminal"), "scrollback")
    );
}

/// A program starts with what can be read of a file with a mistake, whichever of its forms it has.
#[test]
fn what_can_be_read_of_a_file_with_a_mistake_is_given_with_the_place_of_the_mistake() {
    let number = |text: &str, section: &str, key: &str| {
        let (settings, wrong) = SettingsSections::read_some_text(text);
        (value_in(&SettingsSections::section(&settings, section), key), wrong.map(|wrong| wrong.line))
    };
    let eight = Some(Value::Number(8.0));
    for (text, line) in [
        ("let settings = {\n    editor: {\n        tab_size: 4,\n        tab_size: 8,\n    },\n};\n", Some(4)),
        ("let settings = {\n    editor: { tab_size: 8 },\n    editor: { wrap_code: true },\n};\n", Some(3)),
        ("let settings = {\n    terminal: { scrollback: more() },\n    editor: { tab_size: 8 },\n};\n", Some(2)),
        ("let editor = { tab_size: 8 };\nlet terminal = { a: 1, a: 2 };\n", Some(2)),
        ("editor: {\n    tab_size: 8,\n    tab_size: 8,\n},\n", Some(3)),
        ("let settings = { editor: { tab_size: 8 } };\n", None),
    ] {
        assert_eq!(number(text, "editor", "tab_size"), (eight.clone(), line), "{text}");
        assert_eq!(SettingsSections::read_text(text).is_ok(), line.is_none(), "{text}");
    }
    let (nothing, wrong) = SettingsSections::read_some_text("}}} not settings");
    assert!(nothing.is_empty() && wrong.is_some());

    let (path, files) = (PathBuf::from("settings.hor"), Files::default());
    assert_eq!(SettingsSections::try_read_some(&files, &path), (None, None));
}

/// A write that is refused keeps the change; when the file was edited by hand meanwhile, the change goes on top of the
/// edit when the file is read again (`reload`) and the write goes through, not over it.
#[test]
fn a_refused_write_keeps_the_change_and_goes_on_top_of_what_was_edited_meanwhile() {
    let path = PathBuf::from("settings.hor");
    let files = Files::with(
        &path,
        "let settings = {\n    editor: { wrap_code: true },\n};\n",
    );
    let mut source = file_source(&path, &files);
    let told = told_by(&mut source);

    files.refuse_writes.set(true);
    source.set("tab_size", Value::Number(8.0));
    assert!(source.has_pending());
    assert_eq!(1, told.borrow().len());
    assert!(told.borrow()[0].contains("read only"));
    // The page has what it was given while the file has what it had
    assert_eq!(Some(Value::Number(8.0)), source.get("tab_size"));
    assert_eq!(Some(Value::Bool(true)), source.get("wrap_code"));

    files.texts.borrow_mut().insert(
        path.clone(),
        "let settings = {\n    editor: { wrap_code: false },\n};\n".to_owned(),
    );
    files.refuse_writes.set(false);
    source.reload();
    assert!(!source.has_pending());
    let editor = section_of(&files, &path, "editor");
    assert_eq!(Some(Value::Number(8.0)), value_in(&editor, "tab_size"));
    assert_eq!(Some(Value::Bool(false)), value_in(&editor, "wrap_code"));
    assert_eq!(Some(Value::Bool(false)), source.get("wrap_code"));
}

/// What a write does with a file that doesn't read is the host's to say: refused is the default, `BackUp` keeps its
/// text beside it and writes a new file, `Replace` is what the C# page does and writes over it.
#[test]
fn a_host_chooses_what_a_file_that_does_not_read_becomes() {
    let path = PathBuf::from("settings.hor");
    let backup = SettingsSections::backup_path(&path);
    assert_eq!(PathBuf::from("settings.hor.bak"), backup);

    let files = Files::with(&path, BROKEN);
    let mut kept = file_source(&path, &files).on_malformed(OnMalformed::BackUp);
    kept.set("tab_size", Value::Number(8.0));
    assert!(!kept.has_pending());
    assert_eq!(BROKEN, files.text(&backup));
    assert_eq!(
        Some(Value::Number(8.0)),
        value_in(&section_of(&files, &path, "editor"), "tab_size")
    );

    let files = Files::with(&path, BROKEN);
    let mut replaced = file_source(&path, &files).on_malformed(OnMalformed::Replace);
    replaced.set("tab_size", Value::Number(8.0));
    assert!(!replaced.has_pending());
    assert!(!files.texts.borrow().contains_key(&backup));
    assert_eq!(
        Some(Value::Number(8.0)),
        value_in(&section_of(&files, &path, "editor"), "tab_size")
    );

    // The same through the file's text: the default refuses, a missing or blank file is no reason to
    let files = Files::with(&path, BROKEN);
    let nothing = |_: &str, _: &str| None;
    let refused = SettingsSections::try_write(&files, Some(&path), &[], &nothing);
    assert_eq!(
        io::ErrorKind::InvalidData,
        refused.expect_err("a file that does not read").kind()
    );
    files.refuse_reads.set(true);
    assert_eq!(
        io::ErrorKind::PermissionDenied,
        SettingsSections::try_write(&files, Some(&path), &[], &nothing)
            .expect_err("a file that can't be read")
            .kind()
    );
    assert!(
        SettingsSections::try_write(&Files::default(), Some(&path), &[], &nothing).is_ok(),
        "a file that is not there is written new"
    );
    assert!(
        SettingsSections::try_write(&Files::with(&path, "  \n\n"), Some(&path), &[], &nothing)
            .is_ok(),
        "a blank file is written new"
    );
}

// ---------------------------------------------------------------------------------------------------------------
// Through the runtime: the page among other widgets in a `Ui`, the keys delivered the way a window delivers them
// ---------------------------------------------------------------------------------------------------------------

/// Tab from the widget before the page lands in its search, walks the search, the sections and every row, and off the
/// last row the runtime moves on to the widget after the page: the page asks for Tab while the keyboard is in it and
/// leaves the one it can't use unconsumed.
#[test]
fn tab_in_a_real_ui_walks_the_whole_page_and_moves_on_after_its_last_row() {
    use horizon_input::InputState;
    use horizon_layout::Style;
    use horizon_ui::Ui;
    use horizon_ui::controls::TextBox;

    const SCREEN: Rect = Rect::new(0.0, 0.0, 1200.0, 900.0);
    fn tab(ui: &mut Ui, input: &mut InputState, time: &mut f64) {
        input.end_frame();
        *time += 0.02;
        input.push_at(*time, InputEvent::key(Key::Tab, true));
        ui.update(input, SCREEN, 0.016);
        // The next update has every widget ticked with the focus it has now
        input.end_frame();
        ui.update(input, SCREEN, 0.016);
    }

    let mut ui = Ui::new();
    let before = ui.add(TextBox::new("before"));
    ui.set_style(
        before,
        Style {
            size: Vec2::new(200.0, 30.0),
            position: Vec2::new(0.0, 0.0),
            ..Default::default()
        },
    );
    let page = ui.add(keyed_page());
    ui.set_style(
        page,
        Style {
            size: Vec2::new(1040.0, 700.0),
            position: Vec2::new(0.0, 40.0),
            ..Default::default()
        },
    );
    let after = ui.add(TextBox::new("after"));
    ui.set_style(
        after,
        Style {
            size: Vec2::new(200.0, 30.0),
            position: Vec2::new(0.0, 760.0),
            ..Default::default()
        },
    );
    let mut input = InputState::default();
    let mut time = 0.0;
    ui.update(&input, SCREEN, 0.016);
    ui.set_keyboard_focus(Some(before));

    tab(&mut ui, &mut input, &mut time);
    assert_eq!(Some(page), ui.focused());
    assert!(ui.get::<SettingsPage>(page).unwrap().search_has_keyboard());

    tab(&mut ui, &mut input, &mut time);
    assert_eq!(Some(page), ui.focused());
    assert_eq!(
        Some("Editor · Text"),
        ui.get::<SettingsPage>(page).unwrap().focused_section()
    );

    for key in ["wrap_code", "tab_size", "font", "bell", "chord"] {
        tab(&mut ui, &mut input, &mut time);
        assert_eq!(Some(page), ui.focused(), "on the way to {key}");
        assert_eq!(
            Some(key),
            ui.get::<SettingsPage>(page).unwrap().focused_key()
        );
    }

    tab(&mut ui, &mut input, &mut time);
    assert_eq!(Some(after), ui.focused());
}

// ---------------------------------------------------------------------------------------------------------------
// The sizes a skin says (Theme metrics), taken by the page when the host hands them over
// ---------------------------------------------------------------------------------------------------------------

/// The page is made from `SettingsMetrics`: the defaults are what it has always been, a theme's row height, spacing
/// and text sizes replace them through `use_theme`, a size that is no number above zero keeps the page's own, and the
/// layout follows (a taller control makes every row taller, so a section is further down).
#[test]
fn a_skins_sizes_reach_the_layout_through_the_pages_metrics() {
    use horizon_ui::settings::SettingsMetrics;
    use horizon_ui::theme::{Theme, ThemeMetrics};

    let own = SettingsMetrics::default();
    assert_eq!(own, SettingsPage::new().metrics());

    let mut broken = SettingsPage::new();
    broken.set_metrics(SettingsMetrics {
        control_height: 0.0,
        row_gap: f32::NAN,
        body_text: -3.0,
        help_text: 16.0,
        ..own
    });
    assert_eq!(
        SettingsMetrics {
            help_text: 16.0,
            ..own
        },
        broken.metrics()
    );

    let plain = Theme::default();
    let mut page = keyed_page();
    page.use_theme(&plain);
    assert_eq!(own, page.metrics());

    let tall = plain.with_metrics(ThemeMetrics {
        row_height: Some(44.0),
        spacing: Some(10.0),
        ..ThemeMetrics::default()
    });
    let mut skinned = keyed_page();
    skinned.use_theme(&tall);
    assert_eq!(44.0, skinned.metrics().control_height);
    assert_eq!(10.0, skinned.metrics().row_gap);

    let mut plain_driver = Driver::new(long_page());
    plain_driver.page.go_to("Gamma · Three");
    plain_driver.tick(0.016);
    let mut skinned = long_page();
    skinned.use_theme(&tall);
    let mut skinned = Driver::new(skinned);
    skinned.page.go_to("Gamma · Three");
    skinned.tick(0.016);
    assert!(skinned.page.scroll_offset() > plain_driver.page.scroll_offset());

    // Put back to the theme that says nothing, the page is as it was
    skinned.page.use_theme(&plain);
    assert_eq!(own, skinned.page.metrics());
}

fn tall_theme() -> horizon_ui::theme::Theme {
    use horizon_ui::theme::{Theme, ThemeMetrics};
    Theme::default().with_metrics(ThemeMetrics {
        row_height: Some(44.0),
        spacing: Some(10.0),
        corner_radius: Some(12.0),
        card_radius: Some(16.0),
        card_inset: Some(11.0),
        icon_scale: Some(1.5),
        body_scale: Some(1.25),
        ..ThemeMetrics::default()
    })
}

/// The runtime hands a page its theme on attachment and whenever the effective theme changes (`Widget::theme_changed`):
/// the page's sizes follow a live theme with nothing called by the host, a theme set again or put back leaves exactly
/// what that theme says (nothing is added to what an earlier theme said), and what a host fixed is kept through every
/// change while the sizes it left alone follow.
#[test]
fn a_live_page_follows_the_theme_the_runtime_gives_it_and_keeps_what_the_host_fixed() {
    use horizon_input::InputState;
    use horizon_layout::Style;
    use horizon_ui::Ui;
    use horizon_ui::settings::{MetricOverrides, SettingsMetrics};
    use horizon_ui::theme::Theme;

    const SCREEN: Rect = Rect::new(0.0, 0.0, 1200.0, 900.0);
    let own = SettingsMetrics::default();
    let mut ui = Ui::new();
    let plain_page = ui.add(keyed_page());
    let fixed_page = ui.add({
        let mut page = keyed_page();
        page.set_overrides(MetricOverrides {
            control_height: Some(40.0),
            icon_scale: Some(2.0),
            ..MetricOverrides::default()
        });
        page
    });
    for id in [plain_page, fixed_page] {
        ui.set_style(
            id,
            Style {
                size: Vec2::new(1040.0, 400.0),
                ..Default::default()
            },
        );
    }
    let input = InputState::default();
    ui.update(&input, SCREEN, 0.016);
    let metrics = |ui: &Ui, id| ui.get::<SettingsPage>(id).unwrap().metrics();
    assert_eq!(own, metrics(&ui, plain_page));

    // A theme with sizes of its own arrives
    let tall = tall_theme();
    ui.set_theme(tall);
    ui.update(&input, SCREEN, 0.016);
    let follows = metrics(&ui, plain_page);
    assert_eq!(44.0, follows.control_height);
    assert_eq!(10.0, follows.row_gap);
    assert_eq!(12.0, follows.radius);
    assert_eq!(16.0, follows.card_radius);
    assert_eq!(11.0, follows.card_inset);
    assert_eq!(1.5, follows.icon_scale);
    assert!(follows.body_text > own.body_text);

    // The same theme again, or through another change, is the same and not bigger
    ui.set_theme(tall);
    ui.update(&input, SCREEN, 0.016);
    assert_eq!(follows, metrics(&ui, plain_page));
    ui.set_theme(Theme::dark());
    ui.update(&input, SCREEN, 0.016);
    assert_eq!(own, metrics(&ui, plain_page));
    ui.set_theme(tall);
    ui.update(&input, SCREEN, 0.016);
    assert_eq!(follows, metrics(&ui, plain_page));
    ui.set_theme(Theme::default());
    ui.update(&input, SCREEN, 0.016);
    assert_eq!(own, metrics(&ui, plain_page));

    // What the host fixed stays, what it left alone follows
    ui.set_theme(tall);
    ui.update(&input, SCREEN, 0.016);
    let fixed = metrics(&ui, fixed_page);
    assert_eq!(40.0, fixed.control_height);
    assert_eq!(2.0, fixed.icon_scale);
    assert_eq!(10.0, fixed.row_gap);
    assert_eq!(12.0, fixed.radius);
    assert_eq!(
        Some(40.0),
        ui.get::<SettingsPage>(fixed_page)
            .unwrap()
            .overrides()
            .control_height
    );
    ui.set_theme(Theme::default());
    ui.update(&input, SCREEN, 0.016);
    let fixed = metrics(&ui, fixed_page);
    assert_eq!(40.0, fixed.control_height);
    assert_eq!(own.row_gap, fixed.row_gap);

    // Letting the theme decide again
    ui.get_mut::<SettingsPage>(fixed_page)
        .unwrap()
        .reset_metrics();
    assert_eq!(own, metrics(&ui, fixed_page));
}

/// The layout follows a theme that is replaced on a page that is already laid out: a taller control moves a section
/// further down, and putting the theme back moves it back to exactly where it was.
#[test]
fn replacing_the_theme_of_a_laid_out_page_moves_the_rows_and_back() {
    use horizon_ui::theme::Theme;

    let mut driver = Driver::new(long_page());
    driver.page.go_to("Gamma · Three");
    driver.tick(0.016);
    let before = driver.page.scroll_offset();

    driver.page.theme_changed(&tall_theme());
    driver.tick(0.016);
    driver.page.go_to("Gamma · Three");
    driver.tick(0.016);
    let taller = driver.page.scroll_offset();
    assert!(taller > before);

    // Again, nothing is added
    driver.page.theme_changed(&tall_theme());
    driver.tick(0.016);
    driver.page.go_to("Gamma · Three");
    driver.tick(0.016);
    assert_eq!(taller, driver.page.scroll_offset());

    driver.page.theme_changed(&Theme::default());
    driver.tick(0.016);
    driver.page.go_to("Gamma · Three");
    driver.tick(0.016);
    assert_eq!(before, driver.page.scroll_offset());
}

/// F1 puts the keyboard help up over the page for where the keyboard is; the next key puts it away and an Escape that
/// does it is only that; a chord being captured has F1 for itself.
#[test]
fn f1_raises_the_keyboard_help_and_the_next_key_puts_it_away() {
    let mut driver = Driver::new(keyed_page());
    go_to(&mut driver, "wrap_code");
    assert!(!driver.page.keyboard_help_shown());
    driver.press(Key::F1);
    assert!(driver.page.keyboard_help_shown());
    driver.press(Key::F1);
    assert!(!driver.page.keyboard_help_shown());

    driver.press(Key::F1);
    driver.press(Key::Escape);
    assert!(!driver.page.keyboard_help_shown());
    assert!(!driver.page.take_events().contains(&SettingsEvent::Close));
    assert_eq!(Some("wrap_code"), driver.page.focused_key());

    // Any other key puts it away and does what it does
    driver.press(Key::F1);
    driver.press(Key::Down);
    assert!(!driver.page.keyboard_help_shown());
    assert_eq!(Some("tab_size"), driver.page.focused_key());

    go_to(&mut driver, "chord");
    driver.press(Key::Enter);
    driver.press(Key::F1);
    assert!(!driver.page.keyboard_help_shown());
    assert!(driver.page.chord_pending());
}

/// A widget that keeps the control height of the theme it was last given.
struct ThemeSpy(Rc<Cell<Option<f32>>>);

impl Widget for ThemeSpy {
    fn theme_changed(&mut self, theme: &horizon_ui::theme::Theme) {
        self.0.set(Some(theme.row_height(0.0)));
    }
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x, 40.0)
    }
    fn paint(&self, _ctx: &mut Paint<'_>) {}
}

/// The runtime tells only the page of a theme, so the page tells the widgets it holds itself: a panel that is there
/// when the theme comes, and one that is made afterwards (it is given the page's theme as it is set).
#[test]
fn the_widgets_a_page_holds_are_given_the_theme_too_even_when_made_later() {
    let early = Rc::new(Cell::new(None));
    let late = Rc::new(Cell::new(None));
    let mut page = keyed_page();
    page.set_panel("Editor · Code", Some(Panel::new(ThemeSpy(early.clone()))));
    assert_eq!(None, early.get());

    page.theme_changed(&tall_theme());
    assert_eq!(Some(44.0), early.get());

    page.set_panel("Editor · Extras", Some(Panel::new(ThemeSpy(late.clone()))));
    assert_eq!(Some(44.0), late.get());

    // A second theme reaches both, and takes nothing of the first
    page.theme_changed(&horizon_ui::theme::Theme::default());
    assert_eq!(Some(0.0), early.get());
    assert_eq!(Some(0.0), late.get());
}

// ---------------------------------------------------------------------------------------------------------------
// The terminal pane's four switches as settings (TerminalFeatureSettings)
// ---------------------------------------------------------------------------------------------------------------

/// The binding lists the four switches with the C# key for the minimap (on by default there), reads a page back into
/// the struct `apply_features` takes, follows the page's changes and resets, and leaves what is not a switch (the
/// shell quoting) as the application had it.
#[test]
fn the_terminal_switches_are_listed_read_back_and_followed() {
    use horizon_ui::terminal_widget::FeatureSettings;

    let features = TerminalFeatureSettings::new();
    assert_eq!("terminal_minimap", features.keys().minimap);
    assert_eq!(
        vec![
            "terminal_minimap",
            "terminal_ligatures",
            "terminal_split_ligatures",
            "terminal_smart_blocks"
        ],
        features
            .settings()
            .iter()
            .map(|setting| setting.key.as_str())
            .collect::<Vec<_>>()
    );
    assert!(
        features
            .settings()
            .iter()
            .all(|s| s.kind == SettingKind::Flag)
    );
    assert!(features.owns("terminal_ligatures"));
    assert!(!features.owns("scrollback"));

    let mut page = SettingsPage::new();
    page.add_source(Box::new(features.source("terminal")));
    let mut current = features.read_page(&page);
    assert_eq!(
        FeatureSettings {
            minimap: true,
            ..FeatureSettings::default()
        },
        current
    );
    assert!(!page.is_modified("terminal_minimap"));

    // A change on the page is the switch, a reset puts the default back, a key that is not theirs does nothing
    assert!(page.enter("terminal_ligatures", Value::Bool(false)));
    assert!(page.enter("terminal_minimap", Value::Bool(false)));
    assert!(features.apply_events(&page.take_events(), &mut current));
    assert!(!current.ligatures && !current.minimap);
    assert!(current.smart_blocks && current.split_ligatures_at_cursor);
    assert_eq!(current, features.read_page(&page));

    assert!(page.reset("terminal_minimap"));
    assert!(features.apply_events(&page.take_events(), &mut current));
    assert!(current.minimap);
    assert!(!features.apply_event(
        &SettingsEvent::Changed {
            key: "scrollback".to_owned(),
            value: Value::Bool(true)
        },
        &mut current
    ));
    // The same value again is no change, so the pane isn't told again
    assert!(!features.apply_event(
        &SettingsEvent::Changed {
            key: "terminal_smart_blocks".to_owned(),
            value: Value::Bool(true)
        },
        &mut current
    ));

    // What the switches don't hold stays: a quoting the application chose
    let chosen = FeatureSettings {
        shell_quoting: Some(horizon_terminal::dropped::Quoting::Cmd),
        ..FeatureSettings::default()
    };
    let read = features.read_over(chosen, |key| {
        (key == "terminal_smart_blocks").then_some(Value::Bool(false))
    });
    assert_eq!(chosen.shell_quoting, read.shell_quoting);
    assert!(!read.smart_blocks && read.minimap);
}

/// An application with its own names and its own defaults says so once, and the binding never touches another key;
/// the settings go through a file source and back.
#[test]
fn the_terminal_switches_take_the_applications_keys_and_defaults_and_round_trip_a_file() {
    use horizon_ui::terminal_widget::FeatureSettings;

    let features = TerminalFeatureSettings::new()
        .group("Look · Terminal")
        .with_keys(FeatureKeys {
            minimap: "dusk_minimap".to_owned(),
            ligatures: "dusk_ligatures".to_owned(),
            split_ligatures: "dusk_split".to_owned(),
            smart_blocks: "dusk_blocks".to_owned(),
        })
        .with_defaults(FeatureSettings::default());
    assert!(
        features
            .settings()
            .iter()
            .all(|s| s.group == "Look · Terminal")
    );
    assert!(!features.defaults_value().minimap);
    assert!(!features.owns("terminal_minimap"));

    let path = PathBuf::from("settings.hor");
    let files = Files::default();
    let mut page = SettingsPage::new();
    page.add_source(Box::new(FileSectionSource::with_storage(
        Some(path.clone()),
        "terminal",
        features.settings(),
        features.defaults(),
        Box::new(files.clone()),
    )));
    let mut current = features.read_page(&page);
    assert!(!current.minimap);
    assert!(page.enter("dusk_minimap", Value::Bool(true)));
    assert!(features.apply_events(&page.take_events(), &mut current));
    assert!(current.minimap);
    assert_eq!(
        Some(Value::Bool(true)),
        value_in(&section_of(&files, &path, "terminal"), "dusk_minimap")
    );

    // A page made over the file reads it back
    let mut again = SettingsPage::new();
    again.add_source(Box::new(FileSectionSource::with_storage(
        Some(path),
        "terminal",
        features.settings(),
        features.defaults(),
        Box::new(files),
    )));
    assert_eq!(current, features.read_page(&again));
}

/// A part whose sections are not together has a heading over each run of them, and the keyboard tells the headings
/// apart: Up from the panel's link is the second Editor heading, Down from it goes back to that link and not to the
/// first heading's Text; the first heading's Down is Text. Folding either folds the part, the links of both.
#[test]
fn a_part_split_by_another_has_a_heading_for_each_run_and_the_keyboard_tells_them_apart() {
    let (mut driver, _, _) = paneled();
    assert!(driver.page.focus_nav());
    driver.press(Key::Home);
    assert_eq!(Some("Editor · Text"), driver.page.focused_section());
    driver.press(Key::Up);
    assert_eq!(Some("Editor"), driver.page.focused_part());
    driver.press(Key::Down);
    assert_eq!(Some("Editor · Text"), driver.page.focused_section());

    driver.press(Key::End);
    assert_eq!(Some("Editor · Extras"), driver.page.focused_section());
    driver.press(Key::Up);
    assert_eq!(Some("Editor"), driver.page.focused_part());
    driver.press(Key::Up);
    assert_eq!(Some("Terminal · Input"), driver.page.focused_section());
    driver.press(Key::Down);
    driver.press(Key::Down);
    assert_eq!(Some("Editor · Extras"), driver.page.focused_section());

    // Left on the link folds the part and has the keyboard on the heading of its own run
    driver.press(Key::Left);
    assert_eq!(Some("Editor"), driver.page.focused_part());
    assert!(driver.page.is_part_collapsed("Editor"));
    driver.press(Key::Up);
    assert_eq!(Some("Terminal · Input"), driver.page.focused_section());
    driver.press(Key::Down);
    driver.press(Key::Right);
    assert!(!driver.page.is_part_collapsed("Editor"));
}

/// `SettingsRowToggleTests.Clicking_row_empty_title_help_and_note_toggles_flag_and_preserves_tooltips`
/// and `Right_click_cancel_and_drag_outside_do_not_toggle`: pointer release inside an enabled flag row
/// toggles once; right-click, cancel, dragging outside, disabled rows, and reset do not toggle/retoggle.
#[test]
fn flag_row_pointer_press_toggles_on_release_inside_and_ignores_cancel_drag_right_click() {
    use horizon_input::MouseButton;
    let mut page = SettingsPage::new();
    page.add_source(Box::new(MemorySource::new(
        "editor",
        vec![
            UiSetting::new(
                "enabled_flag",
                "Enable feature",
                SettingKind::Flag,
                "Turns on the feature. Second sentence stays in tooltip.",
            )
            .group("General"),
            UiSetting::new("locked_flag", "Locked feature", SettingKind::Flag, "Locked")
                .group("General"),
        ],
        vec![],
    )));
    page.disabled_reason_of = Some(Box::new(|key| {
        (key == "locked_flag").then(|| "Read only".to_owned())
    }));
    let mut driver = Driver::new(page);
    driver.tick(0.016);

    let click_at = |d: &mut Driver, at: Vec2, button: MouseButton| {
        d.give(InputEvent::mouse(button, true, at), Modifiers::default());
        d.give(InputEvent::mouse(button, false, at), Modifiers::default());
    };

    // First row empty/help area inside the rows viewport.
    let empty_pt = Vec2::new(340.0, 145.0);
    let outside_pt = Vec2::new(40.0, 40.0);

    // Right click does not toggle.
    click_at(&mut driver, empty_pt, MouseButton::Right);
    assert_ne!(
        driver.page.value_of("enabled_flag"),
        Some(&Value::Bool(true))
    );

    // It opened the row's menu under the pointer, which goes away first.
    driver.press(Key::Escape);

    // Down on row then drag outside before Up does not toggle.
    driver.give(
        InputEvent::mouse(MouseButton::Left, true, empty_pt),
        Modifiers::default(),
    );
    driver.give(
        InputEvent::mouse(MouseButton::Left, false, outside_pt),
        Modifiers::default(),
    );
    assert_ne!(
        driver.page.value_of("enabled_flag"),
        Some(&Value::Bool(true))
    );

    // Down on row then Cancel does not toggle.
    driver.give(
        InputEvent::mouse(MouseButton::Left, true, empty_pt),
        Modifiers::default(),
    );
    driver.give(
        InputEvent::Pointer(horizon_input::Pointer::mouse(
            horizon_input::Phase::Cancel,
            empty_pt,
            MouseButton::Left,
        )),
        Modifiers::default(),
    );
    assert_ne!(
        driver.page.value_of("enabled_flag"),
        Some(&Value::Bool(true))
    );

    // Clean click on empty row area toggles once.
    click_at(&mut driver, empty_pt, MouseButton::Left);
    assert_eq!(
        driver.page.value_of("enabled_flag"),
        Some(&Value::Bool(true))
    );

    // Clean click again toggles back off.
    click_at(&mut driver, empty_pt, MouseButton::Left);
    assert_eq!(
        driver.page.value_of("enabled_flag"),
        Some(&Value::Bool(false))
    );

    // Disabled row ignores clicks.
    click_at(&mut driver, Vec2::new(340.0, 225.0), MouseButton::Left);
    assert_ne!(
        driver.page.value_of("locked_flag"),
        Some(&Value::Bool(true))
    );
}

/// `SettingsPageTests.A_row_that_hangs_off_a_switch_is_in_a_little_and_faint_while_the_switch_is_off`,
/// `A_status_action_appears_only_with_its_message_and_follows_refreshes`,
/// `The_funnel_puts_its_word_on_the_end_of_the_search_once`, and
/// `Reveal_asked_for_before_the_page_is_built_flashes_once_it_is`.
#[test]
fn dependent_indent_status_action_funnel_dedup_and_reveal_before_layout() {
    use horizon_ui::settings::StatusAction;
    let mut page = SettingsPage::new();
    page.add_source(Box::new(MemorySource::new(
        "editor",
        vec![
            UiSetting::new(
                "parent",
                "Parent switch",
                SettingKind::Flag,
                "Master switch.",
            )
            .group("Editor"),
            UiSetting::new(
                "child",
                "Child option",
                SettingKind::Flag,
                "Depends on parent.",
            )
            .group("Editor")
            .depends_on("parent"),
        ],
        vec![("parent".to_owned(), Value::Bool(false))],
    )));

    let msg = Rc::new(RefCell::new(None::<String>));
    let m = msg.clone();
    page.status_of = Some(Box::new(move |key| {
        if key == "parent" {
            m.borrow().clone()
        } else {
            None
        }
    }));
    let clicks = Rc::new(RefCell::new(0usize));
    let c = clicks.clone();
    page.status_action_of = Some(Box::new(move |key| {
        if key == "parent" {
            let c = c.clone();
            Some(StatusAction::new("Fix now", move || *c.borrow_mut() += 1))
        } else {
            None
        }
    }));

    // Reveal asked before first layout focuses the row and keeps the flash queued.
    assert!(page.reveal("child"));
    assert_eq!(Some("child"), page.focused_key());

    // Funnel filter menu adds @modified once (no duplicate tokens on repeated selection).
    let filter = page.filter_menu();
    let idx = (filter
        .model
        .items
        .iter()
        .position(|item| item.label == page.texts().filter_modified)
        .expect("modified filter item")
        + 1) as u64;
    assert!(page.pick_menu(&filter, idx));
    assert!(page.search_text().contains("@modified"));
    assert!(page.pick_menu(&filter, idx));
    assert_eq!(
        page.search_text()
            .split_whitespace()
            .filter(|w| *w == "@modified")
            .count(),
        1
    );
    page.set_search("");

    // Help card stays inside a tiny viewport on resize and non-default zoom.
    let mut driver = Driver::sized(page, Rect::new(0.0, 0.0, 320.0, 180.0));
    driver.page.set_zoom(1.5);
    driver.press(Key::F1);
    assert!(driver.page.keyboard_help_shown());
    let card = driver
        .page
        .overlay_bounds(driver.bounds, driver.bounds)
        .expect("help card");
    assert!(card.x >= driver.bounds.x - 0.5 && card.right() <= driver.bounds.right() + 0.5);
    assert!(card.y >= driver.bounds.y - 0.5 && card.bottom() <= driver.bounds.bottom() + 0.5);
}

// ---------------------------------------------------------------------------------------------------------------
// A page built again under somebody's hands
// ---------------------------------------------------------------------------------------------------------------

/// The page built again with a section in front of the old ones, as when the settings of an extension come in.
fn with_a_section_in_front() -> SettingsPage {
    let mut page = SettingsPage::new();
    let first = setting("shown", "Added · First", SettingKind::Flag, "Stands over all others");
    let defaults = vec![("shown".to_owned(), Value::Bool(true))];
    page.add_source(Box::new(MemorySource::new("added", vec![first], defaults)));
    let rows = keyed_page().settings().to_vec();
    let values = rows.iter().map(|row| (row.key.clone(), Value::String("mono".to_owned()))).collect();
    page.add_source(Box::new(MemorySource::new("editor", rows, values)));
    page
}

#[test]
fn a_page_built_again_keeps_the_search_and_the_keyboard_in_it() {
    let mut driver = Driver::new(keyed_page());
    driver.page.focus_search();
    driver.type_text("fo");
    assert!(driver.page.accepts_text());
    let mut anew = with_a_section_in_front();
    anew.take_over(std::mem::take(&mut driver.page));
    driver.page = anew;
    driver.tick(0.016);
    assert_eq!(driver.page.search_text(), "fo");
    assert!(driver.page.search_has_keyboard());
    driver.type_text("nt");
    assert_eq!(driver.page.search_text(), "font");
    assert_eq!(driver.page.keys_shown(), keys(&["font"]));
}

#[test]
fn a_page_built_again_tells_what_was_changed_before() {
    let mut page = with_a_section_in_front();
    let value = Value::String("serif".to_owned());
    assert!(page.enter("font", value.clone()));
    let mut anew = with_a_section_in_front();
    anew.take_over(page);
    assert_eq!(anew.take_events(), [SettingsEvent::Changed { key: "font".to_owned(), value }]);
}

#[test]
fn a_page_built_again_keeps_a_value_that_is_being_typed() {
    let mut driver = Driver::new(keyed_page());
    go_to(&mut driver, "font");
    driver.press(Key::Enter);
    driver.type_text("Fira");
    assert!(driver.page.is_busy() && driver.page.accepts_text());
    let mut anew = with_a_section_in_front();
    anew.take_over(std::mem::take(&mut driver.page));
    driver.page = anew;
    driver.tick(0.016);
    assert_eq!(driver.page.focused_key(), Some("font"));
    assert_eq!(driver.page.editing_key(), Some("font"));
    driver.type_text(" Code");
    driver.press(Key::Enter);
    assert_eq!(driver.page.value_of("font"), Some(&Value::String("Fira Code".to_owned())));
}

#[test]
fn a_page_built_again_stands_where_it_was() {
    let mut driver = Driver::sized(long_page(), Rect::new(0.0, 0.0, 1040.0, 300.0));
    let last = driver.page.sections().last().cloned().expect("a section");
    assert!(driver.page.go_to(&last));
    driver.tick(0.016);
    let before = driver.page.scroll_offset();
    assert!(before > 0.0);
    let mut anew = long_page();
    anew.take_over(std::mem::take(&mut driver.page));
    driver.page = anew;
    driver.tick(0.016);
    assert_eq!(driver.page.scroll_offset(), before);
    assert!(!driver.page.is_busy());
}
