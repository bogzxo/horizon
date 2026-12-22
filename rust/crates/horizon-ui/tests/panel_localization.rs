//! Titles, captions and tab texts of the panels are resolved where they are used, as C#
//! `Resolve(...)` does in `TitleBar`, `WindowPanel`, `Collapsible` and `TabPanel`: the authored
//! `@key` stays in the widget, measure, paint and hit testing all read what it resolves to now,
//! and a language change reaches them with no edit to the widget. Toasts and the status bar are
//! not resolved in C#, so they are not here.
//!
//! These are focused sources: they have not run until a test phase says so.

use horizon_content::{Localization, MemorySource};
use horizon_core::{Origin, Rect};
use horizon_layout::Style;
use horizon_ui::localization::LocaleSnapshot;
use horizon_ui::panels::{Collapsible, TabPanel, TitleBar, WindowPanel};
use horizon_ui::{Ui, WidgetId};

const SCREEN: Rect = Rect::new(0.0, 0.0, 1200.0, 800.0);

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

fn short() -> LocaleSnapshot {
    language(
        r#"win: "Ok", wide_authored_key_of_a_window_that_is_long_to_clear_its_least_width: "Ok", fold: "Ok", tab: "Ok", hint: "Ok", bar: "Ok", cap: "Ok""#,
    )
}

fn long() -> LocaleSnapshot {
    language(
        r#"win: "A translated window title that is far longer",
           fold: "A translated section title that is far longer",
           tab: "A translated tab title that is far longer",
           hint: "A translated hint that is far longer",
           bar: "A translated title that is far longer",
           cap: "A translated caption that is far longer""#,
    )
}

fn placed(ui: &mut Ui, id: WidgetId) {
    ui.set_style(
        id,
        Style {
            anchor: Origin::TopLeft,
            pivot: Some(Origin::TopLeft),
            ..Style::default()
        },
    );
}

fn width(ui: &mut Ui, id: WidgetId) -> f32 {
    ui.update(&horizon_input::InputState::default(), SCREEN, 1.0 / 60.0);
    ui.bounds(id).expect("bounds").width
}

/// The widths of one widget with no language, then a short one, a long one and none again.
fn widths(ui: &mut Ui, id: WidgetId) -> (f32, f32, f32, f32) {
    let none = width(ui, id);
    ui.set_locale(Some(short()));
    let small = width(ui, id);
    ui.set_locale(Some(long()));
    let big = width(ui, id);
    ui.set_locale(None);
    let back = width(ui, id);
    (none, small, big, back)
}

#[test]
fn a_window_title_is_resolved_for_its_size_and_the_key_stays() {
    const KEY: &str = "@wide_authored_key_of_a_window_that_is_long_to_clear_its_least_width";
    let mut ui = Ui::new();
    let win = ui.add(WindowPanel::new(KEY));
    placed(&mut ui, win);
    let (none, small, _big, back) = widths(&mut ui, win);
    assert!(
        small < none,
        "'Ok' is shorter than the long key it stands for"
    );
    assert_eq!(back, none, "no language is the authored text again");
    assert_eq!(ui.get::<WindowPanel>(win).expect("window").title, KEY);
    // A short key whose translation is long asks for more room.
    let short_key = ui.add(WindowPanel::new("@win"));
    placed(&mut ui, short_key);
    let (none, _small, big, back) = widths(&mut ui, short_key);
    assert!(big > none, "the long text asks for more room");
    assert_eq!(back, none);
}

#[test]
fn literal_text_and_the_escaped_at_sign_are_never_looked_up() {
    let mut ui = Ui::new();
    let literal = ui.add(WindowPanel::new("win"));
    placed(&mut ui, literal);
    let escaped = ui.add(WindowPanel::new("@@win"));
    placed(&mut ui, escaped);
    let before = (width(&mut ui, literal), width(&mut ui, escaped));
    ui.set_locale(Some(long()));
    let after = (width(&mut ui, literal), width(&mut ui, escaped));
    assert_eq!(before.0, after.0, "'win' is text, not the key 'win'");
    assert_eq!(before.1, after.1, "'@@win' is the text '@win'");
}

#[test]
fn ui_strings_win_over_the_game_language() {
    let mut ui = Ui::new();
    let win = ui.add(WindowPanel::new("@win"));
    placed(&mut ui, win);
    ui.set_locale(Some(long()));
    let game = width(&mut ui, win);
    ui.set_strings(Some(short()));
    let own = width(&mut ui, win);
    assert!(own < game, "the UI's own string is the one used");
    ui.set_strings(None);
    assert_eq!(width(&mut ui, win), game);
}

#[test]
fn a_collapsible_title_follows_the_language() {
    let mut ui = Ui::new();
    let fold = ui.add(Collapsible::new("@fold"));
    placed(&mut ui, fold);
    let (none, small, big, back) = widths(&mut ui, fold);
    assert!(small < none && big > none);
    assert_eq!(back, none);
    assert_eq!(ui.get::<Collapsible>(fold).expect("fold").title, "@fold");
}

#[test]
fn tab_titles_and_hints_follow_the_language_in_the_header_width() {
    let mut ui = Ui::new();
    let mut tabs = TabPanel::new();
    tabs.add_tab("@tab");
    tabs.prev_hint = "@hint".to_owned();
    let id = ui.add(tabs);
    placed(&mut ui, id);
    let (none, small, big, back) = widths(&mut ui, id);
    assert!(small < none && big > none);
    assert_eq!(back, none);
    let tabs = ui.get::<TabPanel>(id).expect("tabs");
    assert_eq!(tabs.tabs(), ["@tab"], "the authored key stays");
    assert_eq!(tabs.prev_hint, "@hint");
}

#[test]
fn a_title_bar_title_and_caption_follow_the_language() {
    let mut ui = Ui::new();
    let id = ui.add(TitleBar::new("@bar").with_caption("@cap"));
    placed(&mut ui, id);
    let (none, small, big, back) = widths(&mut ui, id);
    assert!(small < none && big > none);
    assert_eq!(back, none);
    assert_eq!(ui.get::<TitleBar>(id).expect("bar").title, "@bar");
}
