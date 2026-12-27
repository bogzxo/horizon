//! A button's icon: the C# `Button.Icon` written `$(name) label`, drawn from the Codicon font whatever font the UI text
//! has. The real `.hor` layouts (`samples/AcrylicBank/Assets/ui/bank.layout.hor`, the Sales dashboard and the System monitor)
//! give `compositor.button({ label, icon })`, which the layout script writes as the icon's character at the head of the
//! label. Inter has no glyph for that character, so the UI font falls back to the icon font.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::InputState;
use horizon_ui::controls::Button;
use horizon_ui::display::codicon_char;
use horizon_ui::look::{Icon, height, icon, space};
use horizon_ui::{Paint, Theme, Ui, Widget, WidgetId};

const SCREEN: Rect = Rect::new(0.0, 0.0, 900.0, 600.0);

/// Every icon name of bank.layout.hor's buttons.
const BANK_ICONS: [&str; 9] = [
    "home",
    "credit-card",
    "lock",
    "arrow-swap",
    "file-text",
    "sparkle",
    "layers",
    "stop",
    "briefcase",
];

fn icon_char(name: &str) -> char {
    codicon_char(name).unwrap_or_else(|| panic!("'{name}' is a Codicon"))
}

/// What the layout script makes of `{ label, icon }`.
fn scripted(icon: &str, label: &str) -> Button {
    Button::new(format!("{}  {label}", icon_char(icon)))
}

fn width(button: &Button) -> f32 {
    button.measure(&Font::default(), Vec2::splat(1000.0)).x
}

#[test]
fn inter_has_no_glyph_for_an_icon_and_the_ui_font_takes_it_from_the_icon_font() {
    let (inter, ui, icons) = (Font::inter(), Font::default(), Font::icons());
    for name in BANK_ICONS {
        let ch = icon_char(name);
        assert!(!inter.has_glyph(ch), "{name}: Inter alone draws a box");
        assert!(ui.has_glyph(ch), "{name}: the UI font has it");
        assert!(icons.has_glyph(ch), "{name}: the icon font has it");
    }
}

#[test]
fn every_catalogued_name_finds_its_character_and_the_icon_font_draws_it() {
    use horizon_ui::display::codicon_entries;
    let icons = Font::icons();
    let entries = codicon_entries();
    assert!(entries.len() >= 570, "the catalogue of the font's names");
    for (name, code) in entries {
        let ch = codicon_char(name).unwrap_or_else(|| panic!("'{name}' is not found"));
        assert_eq!(u32::from(ch), u32::from(*code), "{name}");
        assert!(icons.has_glyph(ch), "{name}: the icon font has no glyph");
        // Either spelling of the same name
        assert_eq!(codicon_char(&name.replace('_', "-")), Some(ch), "{name}");
    }
}

#[test]
fn an_icon_takes_its_room_and_a_gap_before_the_label() {
    // The table says how large an icon beside a text is and how far from it, the same in every control.
    let (room, gap) = (icon::USUAL, space::NEAR);
    let label = "Treasury Vault Transfers";
    let plain = width(&Button::new(label));
    for name in BANK_ICONS {
        let from_script = width(&scripted(name, label));
        let mut set = Button::new(label);
        set.set_icon(name).unwrap();
        let from_setter = width(&set);
        assert!(
            (from_script - (plain + room + gap)).abs() < 0.01,
            "{name}: icon {from_script} label {plain} room {room} gap {gap}"
        );
        assert!(
            (from_script - from_setter).abs() < 0.001,
            "{name}: the script's form and the setter measure alike"
        );
        // A name goes to an icon that Horizon draws where there is one, a character is always the Codicon.
        assert_eq!(set.icon(), Icon::named(name));
        assert_eq!(scripted(name, label).icon(), Some(Icon::codicon(icon_char(name))));
    }
}

#[test]
fn an_icon_alone_is_its_room_and_a_label_of_blanks_is_not_an_icon_label() {
    let font = Font::default();
    let alone = Button::new(icon_char("home").to_string());
    assert_eq!(alone.icon(), Some(Icon::codicon(icon_char("home"))));
    let size = alone.measure(&font, Vec2::splat(1000.0));
    assert!(
        size.x == size.y && size.y == height::BUTTON,
        "a square as high as every other button: {size}"
    );
}

#[test]
fn a_name_that_is_no_icon_is_refused_and_a_character_that_is_none_stays_text() {
    let mut button = Button::new("Save");
    assert!(button.set_icon("no-such-icon").is_err());
    assert_eq!(button.icon(), None);
    button.set_icon("save").unwrap();
    assert!(button.icon().is_some());
    button.set_icon("").unwrap();
    assert_eq!(button.icon(), None, "an empty name takes the icon off");
    // A private use character the icon font has no picture for is text like any other
    let none = (0xE000u32..=0xF8FF)
        .rev()
        .filter_map(char::from_u32)
        .find(|c| !Font::icons().has_glyph(*c))
        .expect("the icon font does not fill the whole private use area");
    assert_eq!(Button::new(format!("{none}x")).icon(), None);
}

/// How many quads one letter of this size is on this computer: one where it is smoothed in grays, two where ClearType
/// erases behind it and then inks it.
fn quads_per_letter(font: &Font, px: f32) -> usize {
    let mut canvas = Canvas::new();
    canvas.text(font, "M", Vec2::ZERO, px, horizon_core::Color::WHITE);
    let quads = canvas.len();
    assert!(quads == 1 || quads == 2, "one letter became {quads} quads");
    quads
}

#[test]
fn an_icon_is_drawn_apart_from_the_label_in_the_icon_font() {
    let font = Font::default();
    let theme = Theme::default();
    let paint = |button: &Button| {
        let mut canvas = Canvas::new();
        let size = button.measure(&font, Vec2::splat(1000.0));
        button.paint(&mut Paint {
            canvas: &mut canvas,
            font: &font,
            theme: &theme,
            bounds: Rect::new(0.0, 0.0, size.x, size.y),
            viewport: SCREEN,
            scale: 1.0,
            focused: false,
            hovered: false,
            pressed: false,
            enabled: true,
        });
        canvas.len()
    };
    let label = "Overview";
    let plain = paint(&Button::new(label));
    let with_icon = paint(&scripted("home", label));
    assert_eq!(
        with_icon,
        plain + quads_per_letter(&font, 14.),
        "one picture more than the label alone, no box and no blank drawn as text"
    );
    // An icon coloured of its own is the same picture drawn in that colour
    let mut tinted = scripted("home", label);
    tinted.set_icon_color(Some(horizon_core::Color::rgb8(250, 180, 40)));
    assert_eq!(paint(&tinted), with_icon);
}

fn language(quit: &str) -> horizon_content::localization::Localization {
    let file = format!("let strings = {{ menu: {{ quit: \"{quit}\" }} }};");
    let source =
        horizon_content::MemorySource::from_embedded(&[("locales/en.hor", file.as_bytes())])
            .unwrap();
    let mut texts = horizon_content::localization::Localization::new();
    texts.load_from_source(&source, "locales", "en").unwrap();
    texts
}

fn laid_out_width(ui: &mut Ui, id: WidgetId) -> f32 {
    ui.update(&InputState::default(), SCREEN, 1.0 / 60.0);
    ui.bounds(id).expect("laid out").width
}

#[test]
fn a_key_label_after_an_icon_is_translated_and_the_authored_text_stays() {
    let (short, long) = (
        language("Go"),
        language("Quit the whole game right now please"),
    );
    let mut ui = Ui::new();
    let scripted_button = ui.add(Button::new(format!("{}  @menu.quit", icon_char("home"))));
    let mut set = Button::new("@menu.quit");
    set.set_icon("home").unwrap();
    let set_button = ui.add(set);
    let key = laid_out_width(&mut ui, scripted_button);
    ui.set_locale(Some(short.snapshot()));
    let in_short = laid_out_width(&mut ui, scripted_button);
    ui.set_locale(Some(long.snapshot()));
    let in_long = laid_out_width(&mut ui, scripted_button);
    assert!(
        in_short <= key && in_long > key,
        "{in_short} {key} {in_long}"
    );
    assert!(
        (laid_out_width(&mut ui, set_button) - in_long).abs() < 0.01,
        "the setter and the script's form are as wide in the language"
    );
    assert_eq!(
        ui.get::<Button>(scripted_button).unwrap().label,
        format!("{}  @menu.quit", icon_char("home")),
        "the authored label is never replaced"
    );
    assert_eq!(ui.get::<Button>(set_button).unwrap().label, "@menu.quit");
    // The icon does not go with the language
    assert_eq!(
        ui.get::<Button>(scripted_button).unwrap().icon(),
        Some(Icon::codicon(icon_char("home")))
    );
}

#[test]
fn a_label_writes_an_icon_as_dollar_name_and_leaves_an_unknown_name_as_written() {
    use horizon_ui::controls::Label;
    let font = Font::default();
    let size = |text: &str| Label::new(text).measure(&font, Vec2::splat(2000.0));
    let plain = size("Overview");
    let with_icon = size("$(home) Overview");
    assert!(
        with_icon.x > plain.x + 8.0,
        "an icon takes room in front of the text: {} {}",
        with_icon.x,
        plain.x
    );
    // A name that is no icon is text, as C# leaves it
    let unknown = size("$(no-such-icon) Overview");
    assert!(
        unknown.x > with_icon.x,
        "'$(no-such-icon) ' is written out in full: {} {}",
        unknown.x,
        with_icon.x
    );
    // Either spelling of a name is the same icon
    assert!((size("$(credit-card) x").x - size("$(credit_card) x").x).abs() < 0.01);
    // and an escape writes it as text
    assert!(size("\\$(home) Overview").x > with_icon.x);
}
