//! Reference tests of the settings, ported from the C# tests of Horizon.UI that the Rust port has an API for:
//!
//! | Rust section                | C# class (`Horizon.Tests/...`)                                              |
//! |-----------------------------|------------------------------------------------------------------------------|
//! | `page_*`, `search_*`        | `UI/SettingsPageTests.cs` (`Horizon.Tests.UI.SettingsPageTests`)             |
//! | `nav_*`                     | `UI/SettingsNavTests.cs` (`Horizon.Tests.UI.SettingsNavTests`)               |
//! | `window_*`                  | `UI/SettingsWindowTests.cs` (`Horizon.Tests.UI.SettingsWindowTests`)         |
//! | `sections_*`, `storage_*`   | `UI/SettingsSectionsTests.cs`, `Platform/StorageTests.cs`                    |
//! | `row_*`                     | `UI/SettingsRowToggleTests.cs`, model level                                  |
//! | `form_*`                    | `UI/UIFormTests.cs`                                                          |
//! | `chord_*`                   | `UI/UIShortcutsTests.cs`                                                     |
//! | `color_*`                   | `UI/Pass3ContainersPopupsColorPickerTests.cs`                                |
//!
//! How the C# tests are read here:
//! - The C# page is given delegates (`ValueOf`, `IsModified`, `OnChanged`, `OnReset`, `DefaultOf`). The Rust page
//!   asks a `SettingsSource`; `fixtures::RecordingSource` is the table of values those delegates shared, behind
//!   one, and the test holds the other end of it.
//! - `Find(text)` is `SettingsPage::set_search`, `RowsShown` the number of `keys_shown`, `UpdateTree` has no
//!   counterpart: the Rust page builds its rows when it is changed.
//! - `Escape()` is a key given to the focused page through `Widget::event`; what the page tells the program is
//!   read with `take_events` (`SettingsEvent::Close` is the C# `OnClose`).
//! - A C# value is a number of `f32`, the Rust `Value::Number` holds an `f64` of it.
//!
//! What is not here, because the Rust API has nothing to ask it with, is listed at the end of the file.
//!
//! Nothing here opens a window, asks for a GPU or starts a process, and nothing reads or writes the settings of the
//! person who runs it: files are in memory or in a folder of the test's own in the temporary files.
#[path = "reference_settings/fixtures.rs"]
mod fixtures;

use fixtures::{
    MemoryStorage, Modified, RecordingSource, TempFolder, held_keys, is_row_shown, linked, made,
    made_nav, press_key, row, rows_shown, strings, text,
};
use glam::Vec2;
use horizon_hidl::Value;
use horizon_input::Key;
use horizon_ui::commands::{
    CommandRegistry, KeyStroke, KeyUse, ShortcutRegistry, ShortcutResolve, format_key_stroke,
};
use horizon_ui::pickers::{color_from_hex, color_to_hex};
use horizon_ui::settings::{
    FileSectionSource, RESET_TO_DEFAULT, SettingKind, SettingsEvent, SettingsPage,
    SettingsSections, SettingsSource, SettingsStorage, SettingsTexts, SettingsWindow, UiSetting,
    in_part, part_of, search,
};

// ---------------------------------------------------------------------------------------------------------------
// SettingsPageTests
// ---------------------------------------------------------------------------------------------------------------

/// `SettingsPageTests.Advanced_rows_are_collapsed_by_section_and_search_and_reveal_can_reach_them`
#[test]
fn page_advanced_rows_are_collapsed_by_section_and_search_and_reveal_can_reach_them() {
    let material = "Appearance · Material";
    let display = "Appearance · Display";
    let (source, _) = RecordingSource::new(
        "editor",
        vec![
            row("blur", material, "").advanced(),
            row("material", material, ""),
            row("brightness", display, "").advanced(),
        ],
        Modified::WhenHeld,
    );
    let mut page = SettingsPage::new();
    page.add_source(Box::new(source));

    assert_eq!(strings(&["material"]), page.keys_shown());
    page.toggle_advanced(material);
    assert_eq!(strings(&["material", "blur"]), page.keys_shown());
    page.set_search("brightness");
    assert_eq!(strings(&["brightness"]), page.keys_shown());
    page.set_search("");
    assert_eq!(strings(&["material", "blur"]), page.keys_shown());

    assert!(page.reveal("brightness"));
    assert_eq!(
        strings(&["material", "blur", "brightness"]),
        page.keys_shown()
    );
}

/// `SettingsPageTests.Card_choices_write_one_value_and_refresh_the_label_help_and_status`
/// (the value a card writes, its label and its help; the status line and the button of a card are drawn, see the end
/// of the file)
#[test]
fn page_card_choices_write_one_value_and_refresh_the_label_and_help() {
    let status = std::rc::Rc::new(std::cell::RefCell::new(Some("Glass is paused.".to_owned())));
    let (source, state) = RecordingSource::new(
        "editor",
        vec![
            UiSetting::new("material", "Material", SettingKind::Cards, "")
                .choices(["solid", "glass"])
                .choice_help(["Opaque panels.", "Translucent panels."]),
        ],
        Modified::WhenHeld,
    );
    state
        .borrow_mut()
        .values
        .insert("material".to_owned(), text("solid"));
    let mut page = SettingsPage::new();
    let paused = status.clone();
    page.choice_disabled_reason_of = Some(Box::new(move |_: &str, value: &str| {
        if value == "glass" {
            paused.borrow().clone()
        } else {
            None
        }
    }));
    page.add_source(Box::new(source));

    // The glass card is disabled while the status says so, a press on it writes nothing
    assert!(!page.enter("material", text("glass")));
    assert_eq!(Some(&text("solid")), page.value_of("material"));

    *status.borrow_mut() = None;
    assert!(page.enter("material", text("glass")));
    assert_eq!(Some(&text("glass")), page.value_of("material"));
    assert_eq!(text("glass"), state.borrow().values["material"]);
    let material = page.setting("material").expect("the page has material");
    assert_eq!("Glass", material.label_of("glass"));
    assert_eq!("Translucent panels.", material.help_of("glass"));
    let told = page.take_events();
    assert_eq!(
        vec![SettingsEvent::Changed {
            key: "material".to_owned(),
            value: text("glass"),
        }],
        told
    );
}

/// `SettingsPageTests.A_search_can_prefer_a_different_part_without_changing_the_page_home`
#[test]
fn search_can_prefer_a_different_part_without_changing_the_page_home() {
    let (source, _) = RecordingSource::new(
        "editor",
        vec![
            row(
                "layout_skin",
                "Editor · Designer",
                "Sets the acrylic colour.",
            ),
            row("material", "Appearance · Material", "").keywords("acrylic"),
        ],
        Modified::WhenHeld,
    );
    let mut page = SettingsPage::new();
    page.home_part = Some("Editor".to_owned());
    page.add_source(Box::new(source));

    page.set_search("acrylic");
    assert_eq!(strings(&["layout_skin", "material"]), page.keys_shown());

    page.search_home_part_of = Some(Box::new(|words: &[String]| {
        (words == ["acrylic".to_owned()]).then(|| "Appearance".to_owned())
    }));
    page.set_search("acrylic");
    assert_eq!(strings(&["material", "layout_skin"]), page.keys_shown());
    assert_eq!(Some("Editor"), page.home_part.as_deref());

    page.set_search("colour");
    assert_eq!(strings(&["layout_skin"]), page.keys_shown());
}

/// `SettingsPageTests.Modified_leaves_only_the_changed_rows_and_words_narrow_it_further`
#[test]
fn search_modified_leaves_only_the_changed_rows_and_words_narrow_it_further() {
    let (mut page, _) = made(&["wrap_code", "scrollback"]);
    assert_eq!(5, rows_shown(&page));

    page.set_search("@modified");
    assert_eq!(2, rows_shown(&page));
    assert_eq!("2 settings found", page.found_text());

    page.set_search("@Modified wrap");
    assert_eq!(1, rows_shown(&page));
    assert_eq!("1 setting found", page.found_text());

    page.set_search("");
    assert_eq!(5, rows_shown(&page));
    assert_eq!("", page.found_text());
}

/// `SettingsPageTests.Escape_empties_the_search_first_and_closes_the_page_after`
#[test]
fn page_escape_empties_the_search_first_and_closes_the_page_after() {
    let (mut page, _) = made(&[]);
    page.set_search("wrap");

    press_key(&mut page, Key::Escape);
    assert_eq!("", page.search_text());
    assert_eq!(5, rows_shown(&page));
    assert!(!page.take_events().contains(&SettingsEvent::Close));

    press_key(&mut page, Key::Escape);
    assert_eq!(
        1,
        page.take_events()
            .iter()
            .filter(|event| **event == SettingsEvent::Close)
            .count()
    );
}

/// `SettingsPageTests.Escape_closes_the_settings_window_with_a_search_active`
#[test]
fn window_escape_closes_the_settings_window_with_a_search_active() {
    let mut window = SettingsWindow::new(Vec::new(), &[]);
    window.page_mut().set_search("size");

    press_key(window.page_mut(), Key::Escape);
    let closed = window
        .page_mut()
        .take_events()
        .iter()
        .filter(|event| **event == SettingsEvent::Close)
        .count();
    assert_eq!(1, closed);
    assert_eq!("size", window.page().search_text());
}

/// `SettingsPageTests.The_sections_down_the_left_narrow_to_what_the_search_found_and_dot_the_changed_ones`
/// (the sections the page makes headings of; the dots are drawn, see the end of the file)
#[test]
fn page_sections_narrow_to_what_the_search_found() {
    let (mut page, _) = made(&["scrollback"]);
    assert_eq!(
        strings(&["Editor · Text", "Terminal · Text", "Look · Theme"]),
        page.sections_shown()
    );

    page.set_search("wrap");
    assert_eq!(strings(&["Editor · Text"]), page.sections_shown());
}

/// `SettingsPageTests.A_rows_menu_has_its_reset_only_while_its_changed_and_its_line_of_hidl`
/// (the reset the menu's first item does; the menu itself and the copied line are built by the page's drawing, see
/// the end of the file)
#[test]
fn page_a_rows_reset_puts_it_back_only_while_its_changed() {
    let (mut page, _) = made(&["theme"]);
    assert!(page.is_modified("theme"));
    assert!(!page.is_modified("tab_size"));

    assert!(page.reset("theme"));
    assert!(!page.is_modified("theme"));
    assert_eq!(
        vec![SettingsEvent::Reset {
            key: "theme".to_owned(),
        }],
        page.take_events()
    );
    assert!(!page.reset("nothing"));
}

/// `SettingsPageTests.Lighting_words_makes_markup_in_the_text_plain_and_runs_overlapping_words_together`
/// (the ranges the words are found at; the markup is made by the page's drawing, see the end of the file)
#[test]
fn search_lighting_words_runs_overlapping_words_together() {
    let words = |words: &[&str]| strings(words);
    assert_eq!(
        vec![0..4],
        search::highlight_ranges("wrap code", &words(&["wra", "rap"]))
    );
    assert!(search::highlight_ranges("wrap code", &words(&["tab"])).is_empty());
    assert!(search::highlight_ranges("wrap code", &words(&[])).is_empty());
}

/// `SettingsPageTests.The_search_finds_a_setting_by_one_of_its_choices_as_written_or_as_the_dropdown_says_it`
#[test]
fn search_finds_a_setting_by_one_of_its_choices_as_written_or_as_the_dropdown_says_it() {
    let (source, _) = RecordingSource::new(
        "editor",
        vec![
            UiSetting::new("effects", "Effects", SettingKind::Choice, "How much moves")
                .group("Look · Effects")
                .choices(["none", "subtle", "all"]),
            UiSetting::new("pull", "Pull", SettingKind::Choice, "What a pull does")
                .group("Git · Sync")
                .choices(["merge", "fast_forward_only"]),
            row("tab_size", "Editor · Text", "How wide a tab is"),
        ],
        Modified::WhenHeld,
    );
    let mut page = SettingsPage::new();
    page.add_source(Box::new(source));

    page.set_search("subtle");
    assert_eq!(1, rows_shown(&page));
    page.set_search("forward only");
    assert_eq!(1, rows_shown(&page));
    assert_eq!("1 setting found", page.found_text());
}

/// `SettingsPageTests.At_id_leaves_only_the_setting_of_that_key_and_modified_narrows_it_to_nothing_unchanged`
#[test]
fn search_at_id_leaves_only_the_setting_of_that_key_and_modified_narrows_it_to_nothing_unchanged() {
    let (mut page, _) = made(&[]);

    page.set_search("@id:wrap_code");
    assert_eq!(1, rows_shown(&page));
    assert_eq!("1 setting found", page.found_text());

    // The key whole, wrap alone is no key
    page.set_search("@id:wrap");
    assert_eq!(0, rows_shown(&page));
    assert!(page.says_nothing_found());

    page.set_search("@id:wrap_code @modified");
    assert_eq!(0, rows_shown(&page));

    // Picked off the funnel with no key after it yet it narrows nothing
    page.set_search("@id:");
    assert_eq!(5, rows_shown(&page));
    assert!(!page.says_nothing_found());
}

/// `SettingsPageTests.At_section_leaves_only_the_sections_with_the_word_in_their_name_and_hides_the_panels_of_the_rest`
/// (the rows each search leaves; the panels a page holds are a part of the C# page the Rust page has no API for)
#[test]
fn search_at_section_leaves_only_the_sections_with_the_word_in_their_name() {
    let (mut page, _) = made(&[]);

    // The section after the dot or the part before it, whatever the case
    page.set_search("@section:EDITOR");
    assert_eq!(3, rows_shown(&page));

    page.set_search("@section:text");
    assert_eq!(4, rows_shown(&page));

    page.set_search("@section:text wrap");
    assert_eq!(2, rows_shown(&page));

    page.set_search("@section:theme");
    assert_eq!(1, rows_shown(&page));

    // With nothing after it yet it narrows nothing
    page.set_search("@section:");
    assert_eq!(5, rows_shown(&page));
}

/// `SettingsPageTests.A_sections_menu_resets_every_change_in_it_and_has_nothing_for_a_section_with_none`
/// (what the reset of a section does and what its menu item says; the menu is built by the page's drawing)
#[test]
fn page_a_sections_reset_resets_every_change_in_it_and_has_nothing_for_a_section_with_none() {
    let (mut page, state) = made(&["wrap_code", "tab_size", "theme"]);
    let texts = page.texts().clone();

    assert_eq!(
        "Reset 2 settings in Text",
        SettingsTexts::counted(
            &texts.reset_section_one,
            &texts.reset_section_many,
            2,
            &[("section", "Text")]
        )
    );
    assert_eq!(
        "Reset 1 setting in Theme",
        SettingsTexts::counted(
            &texts.reset_section_one,
            &texts.reset_section_many,
            1,
            &[("section", "Theme")]
        )
    );
    assert_eq!(0, page.reset_section("Terminal · Text"));

    assert_eq!(2, page.reset_section("Editor · Text"));
    assert_eq!(strings(&["theme"]), held_keys(&state));
    assert_eq!(0, page.reset_section("Editor · Text"));
}

/// `SettingsPageTests.A_section_at_a_time_passes_over_the_ones_a_search_left_nothing_in`
#[test]
fn page_a_section_at_a_time_passes_over_the_ones_a_search_left_nothing_in() {
    let (mut page, _) = made(&[]);

    assert!(page.move_section(1));
    assert_eq!(Some("Editor · Text"), page.current_group());
    assert!(page.move_section(1));
    assert_eq!(Some("Terminal · Text"), page.current_group());
    assert!(page.move_section(-1));
    assert_eq!(Some("Editor · Text"), page.current_group());
    assert!(!page.move_section(-1));

    // Terminal has no o in it, the search leaves it out and a section on goes straight past it
    page.set_search("@section:o");
    assert_eq!(
        strings(&["Editor · Text", "Look · Theme"]),
        page.sections_shown()
    );
    assert!(page.move_section(1));
    assert_eq!(Some("Look · Theme"), page.current_group());
    assert!(!page.move_section(1));
}

/// `SettingsPageTests.Nothing_has_the_keyboard_in_a_page_thats_in_no_ui_so_no_row_or_section_is_focused`
#[test]
fn page_nothing_has_the_keyboard_in_a_page_thats_in_no_ui() {
    let (mut page, _) = made(&[]);
    assert_eq!(None, page.focused_key());
    assert_eq!(None, page.focused_section());
    assert!(!page.move_row(-1));
}

/// `SettingsPageTests.Reveal_empties_the_search_and_flashes_the_row_till_it_fades`
/// (the search and the rows; the flash is drawn, see the end of the file)
#[test]
fn page_reveal_empties_the_search() {
    let (mut page, _) = made(&[]);
    page.set_search("wrap");

    assert!(page.reveal("theme"));
    assert!(!page.reveal("nothing"));
    assert_eq!("", page.search_text());
    assert_eq!(5, rows_shown(&page));
}

/// `SettingsPageTests.The_search_finds_a_setting_by_its_keywords_and_by_words_run_together`
#[test]
fn search_finds_a_setting_by_its_keywords_and_by_words_run_together() {
    let (mut page, _) = linked(None);

    for (typed, key) in [
        ("word wrap", "wrap_code"),
        ("wordwrap", "wrap_code"),
        ("font size", "code_zoom"),
        ("tabsize", "tab_size"),
        ("tab width", "tab_size"),
        ("autosave", "auto_save"),
        ("TAB_SIZE", "tab_size"),
    ] {
        page.set_search(typed);
        assert!(is_row_shown(&page, key), "{typed} should find {key}");
        assert_ne!("0 settings found", page.found_text());
    }

    // Every word still has to be in it, word wrap leaves the zoom out and font size the wrap
    page.set_search("word wrap");
    assert!(!is_row_shown(&page, "code_zoom"));
    page.set_search("font size");
    assert!(!is_row_shown(&page, "wrap_code"));

    assert_eq!("wordwrap", search::compact("Word-Wrap"));
    assert_eq!("tabsize", search::compact("tab_size"));

    // A word with no letter in it runs together to nothing, which finds nothing rather than everything
    page.set_search("--");
    assert_eq!(0, rows_shown(&page));
}

/// `SettingsPageTests.A_reset_says_what_it_puts_back`
#[test]
fn page_a_reset_says_what_it_puts_back() {
    let usual = vec![
        ("tab_size", Value::Number(4.0)),
        ("wrap_code", Value::Bool(false)),
        ("auto_save", Value::Bool(true)),
        ("pull", text("ff_only")),
        ("code_zoom", Value::Number(1.0)),
        ("auto_save_delay", Value::Number(0.5)),
        ("picture", text("")),
    ];
    let (page, _) = linked(Some(usual));

    assert_eq!("Reset to 4", page.reset_text("tab_size"));
    assert_eq!("Reset to Off", page.reset_text("wrap_code"));
    assert_eq!("Reset to On", page.reset_text("auto_save"));
    assert_eq!("Reset to Fast-forward only", page.reset_text("pull"));
    assert_eq!("Reset to 1×", page.reset_text("code_zoom"));
    assert_eq!("Reset to 500 ms", page.reset_text("auto_save_delay"));

    // Nothing written, or nobody saying, is the plain one
    assert_eq!(RESET_TO_DEFAULT, page.reset_text("picture"));
    assert_eq!(RESET_TO_DEFAULT, page.reset_text("nothing"));
    assert_eq!(RESET_TO_DEFAULT, linked(None).0.reset_text("tab_size"));
}

/// `SettingsPageTests.A_file_section_says_what_a_setting_comes_as_and_the_window_passes_it_on`
#[test]
fn window_a_file_section_says_what_a_setting_comes_as_and_the_window_passes_it_on() {
    let settings = vec![
        UiSetting::new(
            "tab_size",
            "Tab size",
            SettingKind::Whole,
            "How wide a tab is",
        )
        .group("Editor · Text"),
    ];
    let source = FileSectionSource::new(
        None,
        "editor",
        settings,
        vec![("tab_size".to_owned(), Value::Number(4.0))],
    );
    assert_eq!(Some(Value::Number(4.0)), source.default_value("tab_size"));
    assert_eq!(None, source.default_value("nothing"));

    let window = SettingsWindow::new(vec![Box::new(source)], &[]);
    assert_eq!("Reset to 4", window.page().reset_text("tab_size"));
}

/// `SettingsPageTests.The_window_opens_at_most_of_what_its_in_between_its_least_and_its_most`
#[test]
fn window_opens_at_most_of_what_its_in_between_its_least_and_its_most() {
    let least = Vec2::new(640.0, 420.0);
    let full = SettingsWindow::size_for(Vec2::new(1920.0, 1080.0), least, 1.0);
    assert!((full.x - 1382.4).abs() <= 0.01);
    assert!((full.y - 842.4).abs() <= 0.01);
    // Past the usual most a big screen gets most of it, up to a most of its own
    assert_eq!(
        Vec2::new(3072.0, 1728.0),
        SettingsWindow::size_for(Vec2::new(3840.0, 2160.0), least, 1.0)
    );
    assert_eq!(
        Vec2::new(1152.0, 702.0),
        SettingsWindow::size_for(Vec2::new(1600.0, 900.0), least, 1.0)
    );
    assert_eq!(
        Vec2::new(640.0, 400.0),
        SettingsWindow::size_for(Vec2::new(700.0, 400.0), least, 1.0)
    );
}

/// `SettingsPageTests.Dragging_a_slider_does_not_rescan_every_setting_on_every_step`
#[test]
fn page_dragging_a_slider_does_not_rescan_every_setting_on_every_step() {
    let mut rows = vec![
        UiSetting::new(
            "glass_blur",
            "Glass blur",
            SettingKind::Number,
            "How far glass blurs",
        )
        .group("Appearance · Glass")
        .range(0.0, 64.0)
        .step(0.1)
        .slider(),
    ];
    for i in 0..80 {
        rows.push(row(
            &format!("setting_{i}"),
            &format!("Editor · Section {}", i % 5),
            &format!("Help {i}"),
        ));
    }
    let (source, state) = RecordingSource::new("editor", rows, Modified::WhenHeld);
    state
        .borrow_mut()
        .values
        .insert("glass_blur".to_owned(), Value::Number(12.0));
    let mut page = SettingsPage::new();
    page.add_source(Box::new(source));
    state.borrow_mut().modified_asked = 0;

    // 40 continuous slider drag steps where glass_blur remains modified
    for step in 1..=40 {
        assert!(page.enter("glass_blur", Value::Number(12.0 + f64::from(step) * 0.5)));
    }

    // Only the changed row itself is queried per step (40 queries, not 40 * 81 = 3,240)
    assert_eq!(40, state.borrow().modified_asked);
}

// ---------------------------------------------------------------------------------------------------------------
// SettingsNavTests
// ---------------------------------------------------------------------------------------------------------------

const FIRST: &str = "NavFirst";
const SECOND: &str = "NavSecond";

/// `SettingsNavTests.Folding_a_part_hides_its_links_and_never_its_rows`
/// (the part folded and its rows; the links down the left are the page's drawing, see the end of the file)
#[test]
fn nav_folding_a_part_hides_its_links_and_never_its_rows() {
    let (mut page, _) = made_nav(FIRST, SECOND, &[]);

    page.toggle_part(SECOND);
    assert!(page.is_part_collapsed(SECOND));
    assert_eq!(strings(&[FIRST, SECOND]), page.parts());
    assert_eq!(5, rows_shown(&page));
    assert!(is_row_shown(&page, "scrollback"));

    page.toggle_part(SECOND);
    assert!(!page.is_part_collapsed(SECOND));
}

/// `SettingsNavTests.A_search_opens_a_folded_part_it_found_something_in`
#[test]
fn nav_a_search_opens_a_folded_part_it_found_something_in() {
    let (mut page, _) = made_nav(FIRST, SECOND, &[]);

    page.toggle_part(SECOND);
    assert!(page.is_part_collapsed(SECOND));
    page.set_search("bell");
    assert_eq!(
        strings(&[&format!("{SECOND} · Input")]),
        page.sections_shown()
    );
    let parts: Vec<String> = page
        .sections_shown()
        .iter()
        .map(|group| part_of(group, "General"))
        .collect();
    assert_eq!(strings(&[SECOND]), parts);
    assert!(!page.is_part_collapsed(SECOND));
}

/// `SettingsNavTests.A_part_counts_its_changes_and_while_searching_its_hits`
#[test]
fn nav_a_part_counts_its_changes_and_while_searching_its_hits() {
    let (mut page, _) = made_nav(FIRST, SECOND, &["wrap_code", "zoom", "bell"]);
    assert_eq!(2, page.part_count(FIRST));
    assert_eq!(1, page.part_count(SECOND));

    page.set_search("a");
    let hits = page
        .settings()
        .iter()
        .filter(|setting| in_part(&setting.group, FIRST) && is_row_shown(&page, &setting.key))
        .count();
    assert_eq!(hits, page.part_count(FIRST));

    page.set_search("");
    assert_eq!(2, page.part_count(FIRST));
}

/// `SettingsNavTests.A_part_resets_all_its_changes_and_only_its_own`
#[test]
fn nav_a_part_resets_all_its_changes_and_only_its_own() {
    let (mut page, state) = made_nav(FIRST, SECOND, &["wrap_code", "zoom", "bell"]);
    let texts = page.texts().clone();
    assert_eq!(
        format!("Reset 2 changes in {FIRST}"),
        SettingsTexts::counted(
            &texts.reset_part_one,
            &texts.reset_part_many,
            2,
            &[("part", FIRST)]
        )
    );
    assert_eq!(0, page.reset_part("Nowhere"));

    assert_eq!(2, page.reset_part(FIRST));
    assert_eq!(strings(&["bell"]), held_keys(&state));
    assert_eq!(0, page.part_count(FIRST));
    assert_eq!(0, page.reset_part(FIRST));

    assert_eq!(1, page.reset_all());
    assert!(held_keys(&state).is_empty());
}

/// `SettingsNavTests.The_part_of_a_section_is_what_comes_before_its_dot`
#[test]
fn nav_the_part_of_a_section_is_what_comes_before_its_dot() {
    assert_eq!("Editor", part_of("Editor · Text", "General"));
    assert_eq!("Plugins", part_of("Plugins", "General"));
    assert_eq!("General", part_of("", "General"));
}

// ---------------------------------------------------------------------------------------------------------------
// SettingsWindowTests
// ---------------------------------------------------------------------------------------------------------------

/// `SettingsWindowTests.The_parts_go_in_the_order_given_whichever_source_they_came_from_the_rest_after`
#[test]
fn window_the_parts_go_in_the_order_given_whichever_source_they_came_from_the_rest_after() {
    let (terminal, _) = RecordingSource::new(
        "terminal",
        vec![
            row("font", "Terminal · Text", ""),
            row("theme", "Look · Theme", ""),
        ],
        Modified::WhenHeld,
    );
    let (editor, _) = RecordingSource::new(
        "editor",
        vec![
            row("zoom", "Editor · Code", ""),
            row("odd", "Other · Things", ""),
        ],
        Modified::WhenHeld,
    );

    let window = SettingsWindow::new(
        vec![Box::new(terminal), Box::new(editor)],
        &["Look", "Editor", "Terminal"],
    );

    let keys: Vec<&str> = window
        .page()
        .settings()
        .iter()
        .map(|setting| setting.key.as_str())
        .collect();
    assert_eq!(vec!["theme", "zoom", "font", "odd"], keys);
}

/// `SettingsWindowTests.A_change_goes_to_the_source_the_row_came_from`
#[test]
fn window_a_change_goes_to_the_source_the_row_came_from() {
    let (terminal, terminal_values) = RecordingSource::new(
        "terminal",
        vec![row("font", "Terminal · Text", "")],
        Modified::WhenHeld,
    );
    let (editor, editor_values) = RecordingSource::new(
        "editor",
        vec![row("zoom", "Editor · Code", "")],
        Modified::WhenHeld,
    );
    let mut window = SettingsWindow::new(vec![Box::new(terminal), Box::new(editor)], &[]);

    assert!(window.page_mut().enter("zoom", text("2")));
    assert_eq!(text("2"), editor_values.borrow().values["zoom"]);
    assert!(terminal_values.borrow().values.is_empty());
}

/// `SettingsWindowTests.The_section_a_key_is_written_in_is_its_sources`
#[test]
fn window_the_section_a_key_is_written_in_is_its_sources() {
    let (terminal, _) = RecordingSource::new(
        "terminal",
        vec![row("font", "Terminal · Text", "")],
        Modified::WhenHeld,
    );
    let (editor, _) = RecordingSource::new(
        "editor",
        vec![row("zoom", "Editor · Code", "")],
        Modified::WhenHeld,
    );
    let window = SettingsWindow::new(vec![Box::new(terminal), Box::new(editor)], &[]);

    assert_eq!(Some("editor".to_owned()), window.section_of("zoom"));
    assert_eq!(Some("terminal".to_owned()), window.section_of("font"));
    assert_eq!(None, window.section_of("nothing"));
}

/// `SettingsWindowTests.A_settings_file_that_doesnt_read_says_why_with_its_line_and_one_that_isnt_there_says_nothing`
#[test]
fn window_a_settings_file_that_doesnt_read_says_why_with_its_line_and_one_that_isnt_there_says_nothing()
 {
    let folder = TempFolder::new("settings-window");
    let path = folder.file("settings.hor");
    let disk = horizon_ui::settings::DiskStorage;
    std::fs::write(
        &path,
        "let settings = {\n    editor: {\n        wrap_code: true,\n        minimap: = false\n    }\n};\n",
    )
    .expect("the test's own file");
    let error = SettingsSections::try_read(&disk, &path).expect_err("a file that doesn't read");
    assert!(error.to_string().contains("line"), "{error}");
    assert_eq!(None, SettingsSections::read(&disk, &path));

    std::fs::write(
        &path,
        "let settings = {\n    editor: {\n        wrap_code: true\n    }\n};\n",
    )
    .expect("the test's own file");
    let read = SettingsSections::try_read(&disk, &path)
        .expect("a file that reads")
        .expect("a file that is there");
    let editor = SettingsSections::section(&read, SettingsSections::EDITOR);
    assert_eq!(
        Some(&Value::Bool(true)),
        editor
            .iter()
            .find(|(key, _)| key == "wrap_code")
            .map(|(_, value)| value)
    );

    assert_eq!(
        Ok(None),
        SettingsSections::try_read(&disk, &folder.file("missing.hor"))
    );
}

// ---------------------------------------------------------------------------------------------------------------
// SettingsSectionsTests and StorageTests
// ---------------------------------------------------------------------------------------------------------------

fn no_help(_: &str, _: &str) -> Option<String> {
    None
}

fn section_value(all: &[(String, Value)], section: &str, key: &str) -> Option<Value> {
    SettingsSections::section(all, section)
        .into_iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

/// `SettingsSectionsTests.The_terminal_writes_its_section_and_keeps_the_editors`
/// (the terminal's own settings class is Hex's, the section is written by a `FileSectionSource` over the same
/// file with the same sections)
#[test]
fn sections_the_terminal_writes_its_section_and_keeps_the_editors() {
    let path = std::path::PathBuf::from("settings-sections.hor");
    let storage = MemoryStorage::default();

    let editor_first = SettingsSections::write(
        &storage,
        None,
        &[(
            SettingsSections::EDITOR,
            vec![("code_zoom".to_owned(), Value::Number(1.5), None)],
        )],
        &no_help,
    );
    storage
        .write(&path, &editor_first)
        .expect("a file in memory");

    let theme = UiSetting::new("theme", "Theme", SettingKind::Text, "The terminal's theme");
    let mut terminal = FileSectionSource::with_storage(
        Some(path.clone()),
        SettingsSections::TERMINAL,
        vec![theme],
        Vec::new(),
        Box::new(storage.clone()),
    )
    .help_with(|section, key| {
        (section == SettingsSections::TERMINAL && key == "theme")
            .then(|| "The terminal's theme".to_owned())
    });
    terminal.set("theme", text("midnight"));
    assert!(!terminal.has_pending());

    let written = storage.text_of(&path).expect("the file was written");
    let all = SettingsSections::read_text(&written).expect("it reads");
    assert!(SettingsSections::is_sectioned(&all));
    assert_eq!(
        Some(Value::Number(1.5)),
        section_value(&all, SettingsSections::EDITOR, "code_zoom")
    );
    assert_eq!(
        Some(text("midnight")),
        section_value(&all, SettingsSections::TERMINAL, "theme")
    );
    assert!(written.contains("#define hex_settings"));
    assert!(!written.contains("#define dusk_settings"));

    // the editor writing its section again keeps the terminal's, its help over every key with it
    let editor_again = SettingsSections::write(
        &storage,
        Some(path.as_path()),
        &[(
            SettingsSections::EDITOR,
            vec![("code_zoom".to_owned(), Value::Number(2.0), None)],
        )],
        &|section: &str, key: &str| {
            (section == SettingsSections::TERMINAL && key == "theme")
                .then(|| "The terminal's theme".to_owned())
        },
    );
    storage
        .write(&path, &editor_again)
        .expect("a file in memory");
    let written = storage.text_of(&path).expect("the file was written");
    assert!(written.contains("// The terminal's theme"));
    let reread = FileSectionSource::with_storage(
        Some(path),
        SettingsSections::TERMINAL,
        Vec::new(),
        Vec::new(),
        Box::new(storage),
    );
    assert_eq!(Some(text("midnight")), reread.get("theme"));
}

/// `SettingsSectionsTests.A_file_from_before_the_sections_is_the_terminals_and_comes_out_in_sections`
#[test]
fn sections_a_file_from_before_the_sections_is_the_terminals_and_comes_out_in_sections() {
    let path = std::path::PathBuf::from("settings-legacy.hor");
    let storage = MemoryStorage::with(
        &path,
        "let settings = { theme: \"slate\", scrollback: 200 };",
    );
    let mut terminal = FileSectionSource::with_storage(
        Some(path.clone()),
        SettingsSections::TERMINAL,
        vec![
            UiSetting::new("theme", "Theme", SettingKind::Text, ""),
            UiSetting::new("scrollback", "Scrollback", SettingKind::Whole, ""),
        ],
        Vec::new(),
        Box::new(storage.clone()),
    );
    assert_eq!(Some(text("slate")), terminal.get("theme"));
    assert_eq!(Some(Value::Number(200.0)), terminal.get("scrollback"));

    // Saving it writes it in sections
    terminal.set("scrollback", Value::Number(200.0));
    let all = SettingsSections::read_text(&storage.text_of(&path).expect("the file was written"))
        .expect("it reads");
    assert!(SettingsSections::is_sectioned(&all));
    assert!(SettingsSections::section(&all, SettingsSections::EDITOR).is_empty());
    assert!(!all.iter().any(|(key, _)| key == "theme"));
}

/// `StorageTests.SettingsAreWrittenThroughStorageAndReadBack`
#[test]
fn storage_settings_are_written_through_storage_and_read_back() {
    let folder = TempFolder::new("storage");
    let path = folder.file("settings.hor");
    let storage = MemoryStorage::default();
    let mut source = FileSectionSource::with_storage(
        Some(path.clone()),
        "game",
        vec![UiSetting::new(
            "volume",
            "Volume",
            SettingKind::Number,
            "How loud",
        )],
        vec![("volume".to_owned(), Value::Number(5.0))],
        Box::new(storage.clone()),
    );

    source.set("volume", Value::Number(8.0));

    assert_eq!(1, storage.commits());
    assert!(!path.exists());
    assert_eq!(Some(Value::Number(8.0)), source.get("volume"));
    assert!(source.is_modified("volume"));
    assert!(SettingsSections::read(&storage, &path).is_some());
}

// ---------------------------------------------------------------------------------------------------------------
// SettingsRowToggleTests, at the level of the model (the clicks are the page's hit testing)
// ---------------------------------------------------------------------------------------------------------------

fn flag_page(initial: bool) -> (SettingsPage, fixtures::Handle) {
    let (source, state) = RecordingSource::new(
        "editor",
        vec![
            UiSetting::new(
                "flag_opt",
                "Enable Feature",
                SettingKind::Flag,
                "Turns the optional feature on. Second sentence keeps a hover tooltip on the help label.",
            )
            .group("Editor · General"),
        ],
        Modified::WhenHeld,
    );
    if initial {
        state
            .borrow_mut()
            .values
            .insert("flag_opt".to_owned(), Value::Bool(true));
    }
    let mut page = SettingsPage::new();
    page.add_source(Box::new(source));
    (page, state)
}

fn changes(page: &mut SettingsPage) -> Vec<(String, Value)> {
    page.take_events()
        .into_iter()
        .filter_map(|event| match event {
            SettingsEvent::Changed { key, value } => Some((key, value)),
            _ => None,
        })
        .collect()
}

/// `SettingsRowToggleTests.Clicking_directly_on_toggle_toggles_exactly_once`
/// (a toggle sets the flag to the other value once, and again the other way)
#[test]
fn row_a_toggle_toggles_exactly_once() {
    let (mut page, _) = flag_page(false);

    assert!(page.enter("flag_opt", Value::Bool(true)));
    assert_eq!(Some(&Value::Bool(true)), page.value_of("flag_opt"));
    assert_eq!(1, changes(&mut page).len());

    assert!(page.enter("flag_opt", Value::Bool(false)));
    assert_eq!(Some(&Value::Bool(false)), page.value_of("flag_opt"));
    assert_eq!(1, changes(&mut page).len());
}

/// `SettingsRowToggleTests.Clicking_reset_resets_modified_flag_without_retoggling`
#[test]
fn row_reset_resets_a_modified_flag_without_retoggling() {
    let (mut page, state) = flag_page(true);
    assert!(page.is_modified("flag_opt"));

    assert!(page.reset("flag_opt"));
    assert!(!state.borrow().values.contains_key("flag_opt"));
    assert!(changes(&mut page).is_empty());
}

/// `SettingsRowToggleTests.Disabled_flag_row_ignores_clicks`
#[test]
fn row_a_disabled_flag_row_ignores_changes() {
    let (mut page, state) = flag_page(false);
    page.disabled_reason_of = Some(Box::new(|_: &str| Some("Disabled by policy".to_owned())));

    assert_eq!(
        Some("Disabled by policy".to_owned()),
        page.disabled_reason("flag_opt")
    );
    assert!(!page.enter("flag_opt", Value::Bool(true)));
    assert!(!state.borrow().values.contains_key("flag_opt"));
    assert!(changes(&mut page).is_empty());
}

// ---------------------------------------------------------------------------------------------------------------
// UIFormTests
// ---------------------------------------------------------------------------------------------------------------

/// `UIFormTests.A_number_changed_is_told_about_a_whole_one_rounded`
#[test]
fn form_a_number_changed_is_told_about_a_whole_one_rounded() {
    let damage = UiSetting::new("damage", "damage", SettingKind::Whole, "");
    assert_eq!(
        Ok(Value::Number(7.0)),
        damage.coerce(&Value::Number(f64::from(6.6_f32)))
    );
}

/// `UIFormTests.Set_from_outside_it_says_nothing_and_shows_the_values`
#[test]
fn form_set_from_outside_shows_the_values() {
    use horizon_ui::forms::{FormField, FormKind, FormPanel, FormValue};
    use std::collections::BTreeMap;

    let mut form = FormPanel::new();
    form.set_fields(vec![
        FormField::new("damage", "damage", FormKind::Number),
        FormField::new("knockdown", "knockdown", FormKind::Flag),
    ]);

    form.set_values(BTreeMap::from([
        ("damage".to_owned(), FormValue::Number(12.0)),
        ("knockdown".to_owned(), FormValue::Bool(true)),
    ]));

    assert_eq!(
        Some(12.0),
        form.value("damage").and_then(FormValue::as_number)
    );
    assert!(form.value("knockdown").is_some_and(FormValue::as_bool));
    assert!(!form.has_errors());
}

/// `UIFormTests.Unset_it_shows_its_default_and_has_no_x_and_the_x_unsets_it`
/// (the value a field has, set and unset, and the default it falls back to; the x is drawn)
#[test]
fn form_unset_it_has_its_default_and_the_unset_forgets_the_value() {
    use horizon_ui::forms::{FormField, FormKind, FormPanel, FormValue};

    let mut form = FormPanel::new();
    form.set_fields(vec![
        FormField::new(
            "level",
            "level",
            FormKind::choice(["mid", "low", "overhead"]),
        )
        .default_value(FormValue::Text("mid".to_owned())),
    ]);
    assert_eq!(None, form.value("level"));
    assert_eq!(
        Some(FormValue::Text("mid".to_owned())),
        form.fields()[0].default
    );

    form.set_value("level", FormValue::Text("low".to_owned()));
    assert_eq!(
        Some("low"),
        form.value("level").and_then(FormValue::as_text)
    );

    form.clear_value("level");
    assert_eq!(None, form.value("level"));
    assert_eq!(
        Some(FormValue::Text("mid".to_owned())),
        form.fields()[0].default
    );
}

// ---------------------------------------------------------------------------------------------------------------
// UIShortcutsTests: the chords a shortcut row of the settings records
// ---------------------------------------------------------------------------------------------------------------

fn stroke(key: Key, control: bool) -> KeyStroke {
    KeyStroke::new(key, control, false, false)
}

fn resolve(
    shortcuts: &mut ShortcutRegistry,
    stroke: KeyStroke,
    typing: bool,
    now: f64,
) -> ShortcutResolve {
    shortcuts.resolve(stroke, typing, now, |_| true)
}

/// `UIShortcutsTests.A_chord_goes_off_on_its_second_key`
#[test]
fn chord_goes_off_on_its_second_key() {
    let mut shortcuts = ShortcutRegistry::new();
    shortcuts.add_raw(
        1,
        stroke(Key::K, true),
        Some(stroke(Key::Z, false)),
        false,
        None,
        false,
    );

    let first = resolve(&mut shortcuts, stroke(Key::K, true), false, 0.0);
    assert_eq!(ShortcutResolve::Pending(stroke(Key::K, true)), first);
    assert_eq!(
        Some("Ctrl+K".to_owned()),
        shortcuts.pending().map(format_key_stroke)
    );

    let second = resolve(&mut shortcuts, stroke(Key::Z, false), false, 0.0);
    assert_eq!(ShortcutResolve::Command(1), second);
    assert_eq!(None, shortcuts.pending());
}

/// `UIShortcutsTests.The_first_key_of_a_chord_alone_is_swallowed`
#[test]
fn chord_the_first_key_of_a_chord_alone_is_swallowed() {
    let mut shortcuts = ShortcutRegistry::new();
    let (chord, single_k, single_q) = (1, 2, 3);
    shortcuts.add_raw(
        chord,
        stroke(Key::K, true),
        Some(stroke(Key::S, true)),
        false,
        None,
        false,
    );
    shortcuts.add_raw(single_k, stroke(Key::K, true), None, false, None, false);
    shortcuts.add_raw(single_q, stroke(Key::Q, false), None, false, None, false);

    // The one key on Ctrl+K hears nothing of it, the chord is waited for
    assert_eq!(
        ShortcutResolve::Pending(stroke(Key::K, true)),
        resolve(&mut shortcuts, stroke(Key::K, true), false, 0.0)
    );

    // A second key that's no chord's says so and sets off nothing, not even Q's own shortcut
    let missed = resolve(&mut shortcuts, stroke(Key::Q, false), false, 0.0);
    assert_eq!(
        ShortcutResolve::ChordMissed {
            first: stroke(Key::K, true),
            second: stroke(Key::Q, false),
        },
        missed
    );
    if let ShortcutResolve::ChordMissed { first, second } = missed {
        assert_eq!(
            "Ctrl+K Q",
            format!("{} {}", format_key_stroke(first), format_key_stroke(second))
        );
    }

    // Escape stops the waiting without a word
    resolve(&mut shortcuts, stroke(Key::K, true), false, 0.0);
    assert_eq!(
        ShortcutResolve::None,
        resolve(&mut shortcuts, stroke(Key::Escape, false), false, 0.0)
    );
    assert_eq!(None, shortcuts.pending());

    // And Ctrl+K Ctrl+S is the chord
    resolve(&mut shortcuts, stroke(Key::K, true), false, 0.0);
    assert_eq!(
        ShortcutResolve::Command(chord),
        resolve(&mut shortcuts, stroke(Key::S, true), false, 0.0)
    );
}

/// `UIShortcutsTests.The_wait_for_a_chords_second_key_runs_out`
#[test]
fn chord_the_wait_for_a_chords_second_key_runs_out() {
    let mut shortcuts = ShortcutRegistry::new();
    let (zen, z) = (1, 2);
    shortcuts.add_raw(
        zen,
        stroke(Key::K, true),
        Some(stroke(Key::Z, false)),
        false,
        None,
        false,
    );
    shortcuts.add_raw(z, stroke(Key::Z, false), None, true, None, false);

    let mut now = 10.0;
    assert_eq!(
        ShortcutResolve::Pending(stroke(Key::K, true)),
        resolve(&mut shortcuts, stroke(Key::K, true), false, now)
    );
    // `UIShortcuts.ChordWait` is two seconds
    now += 2.0 + 0.5;

    // Too late, Z is Z again
    assert_eq!(
        ShortcutResolve::Command(z),
        resolve(&mut shortcuts, stroke(Key::Z, false), false, now)
    );
    assert_eq!(None, shortcuts.pending());
}

/// `UIShortcutsTests.A_one_key_shortcut_on_another_key_goes_off_as_ever`
#[test]
fn chord_a_one_key_shortcut_on_another_key_goes_off_as_ever() {
    let mut shortcuts = ShortcutRegistry::new();
    let (save, zen, other) = (1, 2, 3);
    shortcuts.add_raw(save, stroke(Key::S, true), None, false, None, false);
    shortcuts.add_raw(
        zen,
        stroke(Key::K, true),
        Some(stroke(Key::Z, false)),
        false,
        None,
        false,
    );

    assert_eq!(
        ShortcutResolve::Command(save),
        resolve(&mut shortcuts, stroke(Key::S, true), false, 0.0)
    );
    assert_eq!(None, shortcuts.pending());

    // A chord's second key is its own, Ctrl+K Ctrl+S isn't a save
    shortcuts.add_raw(
        other,
        stroke(Key::K, true),
        Some(stroke(Key::S, true)),
        false,
        None,
        false,
    );
    resolve(&mut shortcuts, stroke(Key::K, true), false, 0.0);
    assert_eq!(
        ShortcutResolve::Command(other),
        resolve(&mut shortcuts, stroke(Key::S, true), false, 0.0)
    );

    // Taken off, the chord's key and the other chord stay as they were
    assert!(shortcuts.has(stroke(Key::K, true), Some(stroke(Key::Z, false))));
    assert!(!shortcuts.has(stroke(Key::K, true), None));
    assert!(
        shortcuts
            .remove(stroke(Key::K, true), Some(stroke(Key::Z, false)))
            .is_some()
    );
    assert!(!shortcuts.has(stroke(Key::K, true), Some(stroke(Key::Z, false))));
    assert!(shortcuts.has(stroke(Key::K, true), Some(stroke(Key::S, true))));
}

/// `UIShortcutsTests.A_chord_that_isnt_for_typing_waits_for_nothing_while_typing`
#[test]
fn chord_that_isnt_for_typing_waits_for_nothing_while_typing() {
    let mut shortcuts = ShortcutRegistry::new();
    shortcuts.add_raw(
        1,
        stroke(Key::K, true),
        Some(stroke(Key::Z, false)),
        false,
        None,
        false,
    );

    resolve(&mut shortcuts, stroke(Key::K, true), true, 0.0);
    assert_eq!(None, shortcuts.pending());
}

/// `UIShortcutsTests.A_command_on_a_chord_is_picked_by_it`
#[test]
fn chord_a_command_on_a_chord_is_picked_by_it() {
    let mut commands = CommandRegistry::new();
    commands.declare_menu("View", &["toggles"]);
    let zen = commands
        .add_command(
            "View/toggles",
            "Zen Mode",
            "Ctrl+K Z",
            "",
            KeyUse::BoundWhileTyping,
            false,
        )
        .expect("a command on a chord");

    let shortcuts = commands.shortcuts_mut();
    resolve(shortcuts, stroke(Key::K, true), true, 0.0);
    assert_eq!(
        ShortcutResolve::Command(zen),
        resolve(shortcuts, stroke(Key::Z, false), true, 0.0)
    );
    assert!(shortcuts.has(stroke(Key::K, true), Some(stroke(Key::Z, false))));
}

/// `UIShortcutsTests.Taking_a_key_with_shift_leaves_the_one_without_it`
#[test]
fn chord_taking_a_key_with_shift_leaves_the_one_without_it() {
    // Visual Studio's zoom took Ctrl+Shift+. and Ctrl+. went off Quick Fix with it
    let mut shortcuts = ShortcutRegistry::new();
    let (quick_fix, zoom) = (1, 2);
    let plain = stroke(Key::Period, true);
    let shifted = KeyStroke::new(Key::Period, true, true, false);
    shortcuts.add_raw(quick_fix, plain, None, false, None, false);
    shortcuts.remove(shifted, None);
    shortcuts.add_raw(zoom, shifted, None, false, Some(true), false);

    assert_eq!(
        ShortcutResolve::Command(quick_fix),
        resolve(&mut shortcuts, plain, false, 0.0)
    );
    assert_eq!(
        ShortcutResolve::Command(zoom),
        resolve(&mut shortcuts, shifted, false, 0.0)
    );
}

// ---------------------------------------------------------------------------------------------------------------
// ColorPicker_hex_formatting_and_span_parsing_roundtrip
// ---------------------------------------------------------------------------------------------------------------

fn near(color: horizon_core::Color, r: f32, g: f32, b: f32, a: f32) -> bool {
    let d = ((color.r - r).powi(2)
        + (color.g - g).powi(2)
        + (color.b - b).powi(2)
        + (color.a - a).powi(2))
    .sqrt();
    d < 0.001
}

/// `Pass3ContainersPopupsColorPickerTests.ColorPicker_hex_formatting_and_span_parsing_roundtrip`
/// (the text a colour is written as and read from; `TryFormatHex` into a span has no Rust counterpart)
#[test]
fn color_hex_formatting_and_parsing_roundtrip() {
    let opaque = horizon_core::Color::rgba(1.0, 0.5, 0.0, 1.0);
    assert_eq!("#FF8000", color_to_hex(opaque));

    let semi = horizon_core::Color::rgba(0.0, 1.0, 0.5, 0.5);
    assert_eq!("#00FF8080", color_to_hex(semi));

    // 3-digit, 6-digit, 8-digit, with/without '#', whitespace, lowercase
    let short = color_from_hex("  #f80 ").expect("a short hex");
    assert!(near(short, 1.0, f32::from(0x88_u8) / 255.0, 0.0, 1.0));

    let with_alpha = color_from_hex("00ff8080").expect("an 8 digit hex");
    assert!(near(
        with_alpha,
        0.0,
        1.0,
        f32::from(0x80_u8) / 255.0,
        f32::from(0x80_u8) / 255.0
    ));

    assert!(color_from_hex("").is_none());
    assert!(color_from_hex("#12345").is_none());
    assert!(color_from_hex("#GGGGGG").is_none());
}

// ---------------------------------------------------------------------------------------------------------------
// What the Rust API has nothing to ask it with, by the C# test that asks it
// ---------------------------------------------------------------------------------------------------------------
//
// These C# tests, or the parts of them named here, are not ported because the Rust port has no public API for what
// they assert. They are not ignored or weakened: each is waiting for its API.
//
// `SettingsPageTests`
// - `FirstSentenceOfHelp` (5 cases): `SettingRow.FirstSentence`, the sentence a row shows of its help.
// - `Card_choices_write_one_value...`: `StatusShown`, `ChoiceShown`, the status line and the card `Button`s
//   (`Enabled`, `Selected`, `OnActivate`); the value written and the label and help are ported.
// - `A_status_action_appears_only_with_its_message_and_follows_refreshes`: `StatusActionOf` and the status button.
// - `The_sections_down_the_left...`: `SectionsChanged`, the dots of the changed sections.
// - `A_rows_menu_has_its_reset...`: `MenuOf` and `LineOf`, the row's menu and the line of HIDL it copies.
// - `A_search_lights_what_it_found...`, `Lighting_words_makes_markup...`: `TitleShown`, `HelpShown`,
//   `SettingsPage.Highlighted`, the text of a row as markup (the ranges are ported).
// - `The_funnel_puts_its_word_on_the_end_of_the_search_once`: `FilterMenu`, `AddToSearch`.
// - `At_section_leaves_only_the_sections...`, `A_panel_isnt_found_by...` (2): `SetPanel` and the panels a page holds.
// - `A_sections_menu_resets...`: `SectionMenu` (the reset of a section is ported).
// - `Reveal_empties_the_search_and_flashes...`, `Reveal_asked_for_before_the_page_is_built...`: `FlashingKey`.
// - `A_row_that_hangs_off_a_switch_is_in_a_little_and_faint...`: `DependentShown`.
// - `The_window_opens_at_most...`: ported; `Escape_closes_the_settings_window...` is ported over `take_events`.
//
// `SettingsNavTests`
// - `Folding_a_part_hides_its_links...`, `Folding_lasts_for_a_page_made_afresh`, `A_search_opens_a_folded_part...`:
//   `SectionsShown` as the links of the nav, `PartsShown` as the parts with links, and the folding kept for the
//   program's life by the part's name (`SettingsPage.IsPartCollapsed` is static in C#, a page's own in Rust).
// - `A_part_resets_all_its_changes...`: `PartMenu`, the menu (the reset and its text are ported).
//
// `SettingsWindowTests`
// - `It_opens_sized_to_what_its_in_once...`, `The_window_minimum_and_title_stay_inside...`,
//   `A_title_drag_can_cross_the_viewport_edge...`, `Title_actions_sit_left_of_the_x...`,
//   `A_window_without_title_actions_has_none_to_click`: `WindowPanel` (title actions, drag, minimum size) is the
//   compositor's window, not the settings window.
//
// `SettingsRowToggleTests`: `Settings_slider_retains_the_declared_detent` (haptics), the click, hit-test and
//   tooltip tests (`RowParts`, `HitTest`, `NoteBounds`, `ResetBounds`): layout and pointer routing of the page.
//
// `SettingsVirtualizationTests`: `Large_settings_page_only_attaches_visible_window...`,
//   `Settings_nav_and_labels_reuse_identically_when_idle`: `RowsScroll`, `PaintVersion`, `UIDrawList.Reused`.
//
// `SettingsSectionsTests`: `TerminalSettings` is Hex's class, the sections of the file are ported over
//   `FileSectionSource`.
//
// `UIFormTests`: `A_row_a_field_and_a_section_a_group`, `Flags_are_a_toggle_a_choice_and_come_out_as_one_text`,
//   `A_vec_is_a_box_a_number`, `Typing_is_told_about_once_it_stops`, `Flags_go_onto_as_many_lines_as_their_words_need`
//   (component trees, and the `OnChanged` callbacks: `FormPanel` tells the program with `Action`s through a `Ui`);
//   `NumberBox_commits_decimal_floats_on_blur_and_normalizes_comma_decimal_separator` and `NumberBoxPrecisionTests`
//   (`NumericBox` has no `Precision`, `AllowDecimals`, `Insert`, `Clear` or `Text`).
//
// `UIShortcutsTests`: `UIShortcuts.Swallowed`, `OnChordPending`, `OnChordMissed`, `OnChordEnded`, `Pending` after an
//   idle update and `ChordWait`: `ShortcutRegistry::resolve` returns them instead, and a wait that runs out is
//   seen at the next key; `Shortcut_matching_uses_both_physical_control_and_super` and the `InputScript` chord
//   (`Keyboard`, `InputScript.Load`).
//
// `Pass3ContainersPopupsColorPickerTests.ColorPicker_hex_formatting...`: `TryFormatHex` into a span.
