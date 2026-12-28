//! What stands around the rows of the settings page, how many settings differ from their defaults, and a few short choices beside
//! each other.
use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_hidl::Value;
use horizon_input::{Event, InputEvent, Key, Modifiers, MouseButton};
use horizon_ui::settings::{MemorySource, PageButton, SettingKind, SettingsEvent, SettingsPage, UiSetting, in_words};
use horizon_ui::{EventCtx, Widget};

const SCREEN: Rect = Rect::new(0.0, 0.0, 1220.0, 800.0);

struct Shown {
    page: SettingsPage,
    time: f64,
}

impl Shown {
    fn new(page: SettingsPage) -> Self {
        let mut shown = Self { page, time: 0.0 };
        shown.page.tick(&mut shown.ctx(), 0.016);
        shown
    }

    fn ctx(&self) -> EventCtx {
        EventCtx::new(SCREEN, SCREEN, true, true, false, true, Font::ui())
    }

    /// Whether the page took it.
    fn give(&mut self, event: InputEvent, modifiers: Modifiers) -> bool {
        self.time += 0.01;
        let mut ctx = self.ctx();
        let event = Event {
            time: self.time,
            event,
            modifiers,
            mouse: Vec2::ZERO,
        };
        self.page.event(&mut ctx, &event);
        ctx.consumed()
    }

    fn key(&mut self, key: Key) -> bool {
        self.give(InputEvent::key(key, true), Modifiers::default())
    }

    fn back(&mut self) -> bool {
        self.give(
            InputEvent::key(Key::Tab, true),
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        )
    }

    fn press(&mut self, at: Vec2) {
        for down in [true, false] {
            self.give(InputEvent::mouse(MouseButton::Left, down, at), Modifiers::default());
        }
    }

    /// Presses along a line of the page until the page tells `wanted`, and where that was.
    fn press_along(&mut self, y: f32, wanted: &SettingsEvent) -> Option<Vec2> {
        let mut along = (0..122).map(|step| Vec2::new(5.0 + step as f32 * 10.0, y));
        along.find(|at| {
            self.press(*at);
            self.page.take_events().contains(wanted)
        })
    }
}

fn page() -> SettingsPage {
    let choice = |key: &str, choices: &[&str]| {
        UiSetting::new(key, key, SettingKind::Choice, "")
            .group("Editor \u{b7} Text")
            .choices(choices.iter().copied())
    };
    let settings = vec![
        choice("wrap", &["Never", "At the edge", "At 100"]),
        choice("caret", &["Line", "Block", "Underline", "Box"]),
        choice("spaces", &["Only at the beginning", "Everywhere"]),
        UiSetting::new("numbers", "Line numbers", SettingKind::Flag, "").group("Editor \u{b7} Files"),
    ];
    let words = [("wrap", "Never"), ("caret", "Line"), ("spaces", "Everywhere")];
    let mut defaults: Vec<_> = words
        .map(|(key, value)| (key.to_owned(), Value::String(value.to_owned())))
        .into();
    defaults.push(("numbers".to_owned(), Value::Bool(true)));
    let mut page = SettingsPage::new();
    page.show_close = true;
    page.add_source(Box::new(MemorySource::new("editor", settings, defaults)));
    page
}

fn chosen<'a>(shown: &'a Shown, key: &str) -> Option<&'a str> {
    shown.page.value_of(key).and_then(Value::as_str)
}

#[test]
fn a_scope_in_the_head_is_chosen_with_the_pointer_and_the_keyboard() {
    let mut page = page();
    page.set_scopes(vec!["Current".to_owned(), "This Project".to_owned()], 0);
    let mut shown = Shown::new(page);
    assert!(shown.press_along(28.0, &SettingsEvent::Scope(1)).is_some());
    assert_eq!(shown.page.scopes().1, 1);

    // The search has the keyboard first, and the scopes are before it.
    shown.page.focus_search();
    assert!(shown.back());
    assert!(shown.key(Key::Left));
    assert_eq!(shown.page.take_events(), [SettingsEvent::Scope(0)]);
    // There is none before the first one, and what is chosen already isn't told again.
    assert!(shown.key(Key::Left));
    assert!(shown.page.take_events().is_empty());
    assert!(shown.key(Key::Tab) && shown.page.search_has_keyboard());
}

#[test]
fn one_scope_alone_is_no_choice() {
    let mut page = page();
    page.set_scopes(vec!["Current".to_owned()], 0);
    assert!(page.scopes().0.is_empty());
    let mut shown = Shown::new(page);
    shown.page.focus_search();
    assert!(!shown.back(), "the keyboard leaves the page");
}

#[test]
fn a_long_scope_name_shows_its_full_name_in_a_tooltip() {
    let long = "For windows_dark_project_with_a_long_name";
    let mut page = page();
    page.set_scopes(vec!["All Projects".to_owned(), long.to_owned()], 0);
    let mut shown = Shown::new(page);
    let at = shown.press_along(28.0, &SettingsEvent::Scope(1)).expect("the project scope");
    shown.give(InputEvent::moved(at), Modifiers::default());
    assert_eq!(shown.page.tooltip(), Some(long));
    let other = shown.press_along(28.0, &SettingsEvent::Scope(0)).expect("the first scope");
    shown.give(InputEvent::moved(other), Modifiers::default());
    assert_eq!(shown.page.tooltip(), None);
}

#[test]
fn a_button_of_the_foot_comes_after_the_last_row() {
    let mut page = page();
    let buttons = [
        PageButton::new("Open Settings File").with_tip("The file itself"),
        PageButton::new("Shortcuts"),
    ];
    page.set_foot("settings.hor, saved", buttons.into());
    let mut shown = Shown::new(page);
    let at = shown.press_along(778.0, &SettingsEvent::Foot(0)).expect("the first button");
    shown.give(InputEvent::moved(at), Modifiers::default());
    assert_eq!(shown.page.tooltip(), Some("The file itself"));

    assert!(shown.page.reveal("numbers"));
    shown.page.focus_first_row();
    for _ in 0..3 {
        shown.key(Key::Down);
    }
    assert_eq!(shown.page.focused_key(), Some("numbers"));
    assert!(shown.key(Key::Tab) && shown.key(Key::Tab) && shown.key(Key::Enter));
    assert_eq!(shown.page.take_events(), [SettingsEvent::Foot(1)]);
    assert!(!shown.key(Key::Tab), "the keyboard leaves the page");
    assert!(shown.back() && shown.back());
    assert_eq!(shown.page.focused_key(), Some("numbers"));
}

#[test]
fn a_link_stands_below_the_sections() {
    let mut page = page();
    page.set_links(vec![PageButton::new("More Themes")]);
    let mut shown = Shown::new(page);
    assert!(
        shown
            .press_along(775.0, &SettingsEvent::Link(0))
            .is_some_and(|at| at.x < 250.0)
    );
    shown.page.focus_nav();
    for _ in 0..8 {
        shown.key(Key::Down);
    }
    assert!(shown.key(Key::Enter));
    assert_eq!(shown.page.take_events(), [SettingsEvent::Link(0)]);
}

#[test]
fn a_few_short_choices_go_on_with_enter_and_others_open_a_list() {
    let mut shown = Shown::new(page());
    shown.page.focus_first_row();
    for wanted in ["At the edge", "At 100", "Never"] {
        assert!(shown.key(Key::Enter));
        assert_eq!((chosen(&shown, "wrap"), shown.page.open_dropdown_key()), (Some(wanted), None));
    }
    shown.key(Key::Right);
    assert_eq!(chosen(&shown, "wrap"), Some("At the edge"));
    for key in ["caret", "spaces"] {
        shown.key(Key::Down);
        shown.key(Key::Enter);
        assert_eq!(shown.page.open_dropdown_key(), Some(key), "too many of them, or too long");
        shown.key(Key::Escape);
    }
}

/// Only a list has the room to say why a choice can't be had.
#[test]
fn a_choice_with_one_that_is_refused_opens_a_list() {
    let mut page = page();
    page.choice_disabled_reason_of = Some(Box::new(|_, choice| {
        (choice == "At 100").then(|| "Not in this file".to_owned())
    }));
    let mut shown = Shown::new(page);
    shown.page.focus_first_row();
    shown.key(Key::Enter);
    assert_eq!(shown.page.open_dropdown_key(), Some("wrap"));
}

/// What a list of settings writes beside their names.
#[test]
fn a_value_is_said_in_a_few_words() {
    let of = |kind| UiSetting::new("key", "Name", kind, "");
    let text = |text: &str| Value::String(text.to_owned());
    let size = of(SettingKind::Number).unit("px");
    assert_eq!(in_words(&size, &Value::Number(14.0)), "14 px");
    let delay = of(SettingKind::Number).unit("s");
    assert_eq!(in_words(&delay, &Value::Number(0.35)), "350 ms");
    let switch = of(SettingKind::Flag);
    assert_eq!([true, false].map(|is_on| in_words(&switch, &Value::Bool(is_on))), ["on", "off"]);
    let choice = of(SettingKind::Choice).choices(["off", "after_delay"]).choice_labels(["Never", "After a delay"]);
    assert_eq!(in_words(&choice, &text("after_delay")), "After a delay");
    let word = of(SettingKind::Text);
    assert_eq!(in_words(&word, &text(" JetBrains Mono ")), "JetBrains Mono");
    assert_eq!(in_words(&word, &text(&"long ".repeat(20))), "", "it wouldn't fit");
    // A key or a password is never written anywhere but in its own field.
    assert_eq!(in_words(&of(SettingKind::Secret), &text("sesame")), "");
}

/// A row that means nothing without a certain choice takes no room, and a search finds it all the same.
#[test]
fn a_row_that_only_counts_with_another_choice_comes_and_goes_with_it() {
    let row = |key: &str, kind, choices: [&str; 2]| UiSetting::new(key, key, kind, "").group("Appearance").choices(choices);
    let settings = vec![
        row("theme", SettingKind::Choice, ["plain", "glass"]),
        row("tint", SettingKind::Cards, ["sky", "sea"]).only_with("theme", "glass"),
    ];
    let defaults = [("theme", "plain"), ("tint", "sky")].map(|(key, value)| (key.to_owned(), Value::String(value.to_owned())));
    let mut page = SettingsPage::new();
    page.add_source(Box::new(MemorySource::new("looks", settings, defaults.into())));
    let mut shown = Shown::new(page);
    let rows = |shown: &mut Shown| {
        shown.page.tick(&mut shown.ctx(), 0.016);
        shown.page.keys_shown()
    };
    assert_eq!(rows(&mut shown), ["theme"]);
    shown.page.set_search("tint");
    assert_eq!(rows(&mut shown), ["tint"]);
    shown.page.set_search("");
    shown.page.enter("theme", Value::String("glass".to_owned()));
    assert_eq!(rows(&mut shown), ["theme", "tint"]);
}
