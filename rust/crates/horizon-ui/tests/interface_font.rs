//! Another font for the interface. It holds for the whole process, so this test has one of its own.
use horizon_graphics::Font;
use horizon_ui::look::parts;
use horizon_ui::{Theme, Ui};

#[test]
fn every_interface_takes_another_font_with_its_theme() {
    let shipped = Font::ui();
    let (mut usual, mut own) = (Ui::new(), Ui::new());
    own.font = Font::mono();
    let bold = parts::bold();
    assert_eq!(usual.font.id(), shipped.id());

    Font::set_ui(Some(&Font::cascadia_mono()));
    let other = Font::ui();
    assert_ne!(other.id(), shipped.id());
    assert_eq!(other.id(), Font::ui().id(), "it is one font, so nothing is laid out twice");
    assert_eq!(other.measure("iii", 20.0).x, other.measure("MMM", 20.0).x, "its own letters");
    assert!(other.has_glyph('\u{eb4b}'), "the icons come from the usual one");
    for ui in [&mut usual, &mut own] {
        ui.set_theme(Theme::light());
    }
    assert_eq!(usual.font.id(), other.id());
    assert_eq!(own.font.id(), Font::mono().id(), "a font of its own stays");
    assert_eq!(parts::bold().measure("i", 20.0).x, parts::bold().measure("M", 20.0).x);

    Font::set_ui(None);
    usual.set_theme(Theme::dark());
    assert_eq!((Font::ui().id(), usual.font.id()), (shipped.id(), shipped.id()));
    assert!(std::ptr::eq(parts::bold(), bold), "there is one for each font");
}
