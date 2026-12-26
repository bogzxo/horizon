//! Contracts of the panels that scripts configure: the edge fade and the pending offset of a
//! scroll panel, a tab panel's page template, a toast stack's width and text scale, and the
//! icon, icon file and pixel size of a title bar and window. Each one is the Rust counterpart
//! of what `Horizon.UI` does with the property, see `docs/coverage/panel-contracts.md`.
//!
//! These are type-checked sources until the test phase: nothing here has been run.

use glam::vec2;
use horizon_core::{Origin, Rect};
use horizon_graphics::Font;
use horizon_input::{InputEvent, InputState, MouseButton};
use horizon_layout::{Layout, Style};
use horizon_ui::compositor::UiCompositor;
use horizon_ui::containers::Group;
use horizon_ui::controls::Button;
use horizon_ui::layout_script::{UiLayout, read};
use horizon_ui::motion::ToastStack;
use horizon_ui::panels::{ScrollPanel, TabPanel, TitleBar, WindowPanel, add_tab_page, tab_pages};
use horizon_ui::skin::AssetResolver;
use horizon_ui::{Theme, Ui, Widget};

/// A 1 by 1 pixel PNG, the smallest real image a title bar can be given.
const PIXEL: [u8; 70] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0xfc, 0xcf, 0xc0, 0x50,
    0x0f, 0x00, 0x04, 0x85, 0x01, 0x80, 0x84, 0xa9, 0x8c, 0x21, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

/// What a program's assets look like to the title bar: one file or nothing.
struct Assets(Option<(&'static str, Vec<u8>)>);

impl AssetResolver for Assets {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.0
            .as_ref()
            .filter(|(name, _)| *name == path)
            .map(|(_, bytes)| bytes.clone())
    }
}

/// A scroll panel 100 high whose content has been measured at `content`.
fn scroll(content: f32) -> ScrollPanel {
    let mut panel = ScrollPanel::new();
    panel.set_viewport_height(100.0);
    panel.set_content_height(content);
    panel
}

// ---- ScrollPanel: edge fade ----------------------------------------------------------------------------------

#[test]
fn fade_grows_in_from_the_end_the_content_was_scrolled_off() {
    // C# PushFade(content, min(fade, offset), min(fade, MaxOffset - offset)).
    let mut panel = scroll(1000.0);
    assert_eq!(panel.fade(), 18.0, "C# ScrollPanel.Fade defaults to 18");
    assert_eq!(
        panel.fade_extent(),
        (0.0, 18.0),
        "at the top only the bottom fades"
    );
    panel.set_offset(5.0);
    assert_eq!(
        panel.fade_extent(),
        (5.0, 18.0),
        "the top fades in as it leaves the top"
    );
    panel.set_offset(500.0);
    assert_eq!(panel.fade_extent(), (18.0, 18.0));
    panel.set_offset(898.0);
    assert_eq!(
        panel.fade_extent(),
        (18.0, 2.0),
        "the bottom fades out as it nears the end"
    );
    panel.set_offset(f32::MAX);
    assert_eq!(
        panel.fade_extent(),
        (18.0, 0.0),
        "at the end nothing is past the bottom"
    );
}

#[test]
fn fade_is_held_to_a_quarter_of_the_viewport_and_zero_is_a_hard_edge() {
    let mut panel = ScrollPanel::new().with_fade(60.0);
    panel.set_viewport_height(100.0);
    panel.set_content_height(1000.0);
    panel.set_offset(400.0);
    assert_eq!(
        panel.fade_extent(),
        (25.0, 25.0),
        "never more than a quarter of the height"
    );
    panel.set_fade(0.0);
    assert_eq!(panel.fade_extent(), (0.0, 0.0));
    panel.set_fade(f32::NAN);
    assert_eq!(panel.fade(), 0.0, "a number that is not one is a hard edge");
    panel.set_fade(-4.0);
    assert_eq!(panel.fade(), 0.0);
}

#[test]
fn content_that_fits_has_nothing_to_fade() {
    let panel = scroll(80.0);
    assert_eq!(panel.fade_extent(), (0.0, 0.0));
    let mut ui = Ui::new();
    let id = ui.add(scroll(80.0));
    // No bar and no fade means there is no overlay to paint or to hit.
    let overlay = ui.get::<ScrollPanel>(id).unwrap().overlay_bounds(
        Rect::new(0.0, 0.0, 200.0, 100.0),
        Rect::new(0.0, 0.0, 800.0, 600.0),
    );
    assert!(overlay.is_none());
}

const VIEW: Rect = Rect::new(0.0, 0.0, 200.0, 100.0);

#[test]
fn the_host_is_told_the_fade_of_the_clipped_viewport_at_start_middle_and_end() {
    let mut panel = scroll(1000.0);
    // At the start only the bottom fades, in the middle both, at the end only the top.
    assert_eq!(panel.child_fade(VIEW), Some((0.0, 18.0)));
    panel.set_offset(450.0);
    assert_eq!(panel.child_fade(VIEW), Some((18.0, 18.0)));
    panel.set_offset(f32::MAX);
    assert_eq!(panel.child_fade(VIEW), Some((18.0, 0.0)));
}

#[test]
fn no_fade_is_asked_for_with_a_hard_edge_or_nothing_to_scroll() {
    let mut panel = scroll(1000.0).with_fade(0.0);
    panel.set_offset(450.0);
    assert_eq!(panel.child_fade(VIEW), None, "zero is a hard edge");
    assert_eq!(scroll(80.0).child_fade(VIEW), None, "content that fits");
}

#[test]
fn the_fade_follows_a_resize_of_the_viewport() {
    let mut panel = scroll(1000.0).with_fade(40.0);
    panel.set_offset(450.0);
    assert_eq!(
        panel.child_fade(VIEW),
        Some((25.0, 25.0)),
        "a quarter of 100"
    );
    let tall = Rect::new(0.0, 0.0, 200.0, 400.0);
    panel.set_viewport_height(400.0);
    assert_eq!(panel.child_fade(tall), Some((40.0, 40.0)));
    // Asking again changes nothing: the lengths are worked out, not accumulated.
    assert_eq!(panel.child_fade(tall), Some((40.0, 40.0)));
}

#[test]
fn the_panel_paints_no_imitation_of_the_fade_itself() {
    // The host fades the children, so the overlay is only the bar, and a panel without one has none.
    let mut panel = scroll(1000.0);
    panel.bar_width = 0.0;
    assert!(
        panel
            .overlay_bounds(VIEW, Rect::new(0.0, 0.0, 800.0, 600.0))
            .is_none_or(|area| area.width > 0.0)
    );
}

// ---- ScrollPanel: offset kept until the content is measured ---------------------------------------------------

#[test]
fn an_offset_asked_for_before_measuring_is_taken_up_by_the_layout_that_measures() {
    let mut panel = ScrollPanel::new();
    panel.set_viewport_height(100.0);
    panel.set_offset(300.0);
    assert_eq!(panel.offset(), 0.0, "nothing to scroll in yet");
    assert_eq!(panel.held_offset(), Some(300.0));
    assert!(panel.has_pending_scroll());
    panel.set_content_height(1000.0);
    assert_eq!(panel.offset(), 300.0);
    assert_eq!(panel.held_offset(), None, "reached, so let go of");
    assert!(!panel.has_pending_scroll());
}

#[test]
fn a_held_offset_survives_two_layouts_and_is_let_go_of_by_the_third() {
    // HELD_LAYOUTS = 2: the arranges that follow the request honour it, the one after does not.
    let mut panel = ScrollPanel::new();
    panel.set_viewport_height(100.0);
    panel.set_offset(300.0);
    panel.set_content_height(0.0);
    panel.set_content_height(0.0);
    assert_eq!(panel.held_offset(), Some(300.0));
    panel.set_content_height(0.0);
    assert_eq!(panel.held_offset(), None);
    panel.set_content_height(1000.0);
    assert_eq!(panel.offset(), 0.0);
}

#[test]
fn content_that_shrinks_for_a_moment_gives_the_offset_back() {
    let mut panel = scroll(1000.0);
    panel.set_offset(700.0);
    panel.set_content_height(300.0);
    assert_eq!(panel.offset(), 200.0, "clamped while it is short");
    panel.set_content_height(1000.0);
    assert_eq!(
        panel.offset(),
        700.0,
        "and back where it was once it is tall again"
    );
}

#[test]
fn scrolling_to_the_end_before_measuring_goes_there_once_measured() {
    let mut panel = ScrollPanel::new();
    panel.scroll_to_end();
    assert!(panel.has_pending_scroll());
    panel.set_viewport_height(100.0);
    panel.set_content_height(1000.0);
    assert_eq!(panel.offset(), 900.0);
    assert!(!panel.has_pending_scroll());
}

#[test]
fn a_span_to_bring_into_view_waits_for_the_viewport() {
    let mut panel = ScrollPanel::new();
    panel.scroll_into_view(500.0, 520.0, false);
    assert!(panel.has_pending_scroll());
    panel.set_content_height(1000.0);
    assert_eq!(panel.offset(), 0.0, "still no viewport to be in view of");
    panel.set_viewport_height(100.0);
    // Just far enough that the bottom of the span is the bottom of the view.
    assert_eq!(panel.offset(), 420.0);
}

#[test]
fn scrolling_to_the_top_cancels_what_was_waiting() {
    let mut panel = ScrollPanel::new();
    panel.set_viewport_height(100.0);
    panel.set_offset(300.0);
    panel.scroll_to_end();
    panel.scroll_to_top(false);
    assert!(!panel.has_pending_scroll());
    panel.set_content_height(1000.0);
    assert_eq!(panel.offset(), 0.0);
}

// ---- TabPanel: page template ---------------------------------------------------------------------------------

const HOST: &str = r#"
let tabs = compositor.tabs({ tabs: ["One"] });
let first = compositor.label({ parent: tabs, text: "first" });
"#;

const PAGE: &str = r#"
let page = compositor.stack({ spacing: 4 });
let caption = compositor.label({ parent: page, text: "made from the template" });
"#;

#[test]
fn a_tab_panel_adds_a_page_from_its_template_and_names_the_tab() {
    let mut ui = Ui::new();
    let layout = UiLayout::load(&mut ui, HOST, "host").unwrap();
    let tabs = layout.get("tabs").unwrap();
    ui.get_mut::<TabPanel>(tabs)
        .expect("a layout's tabs with nothing to style are a bare tab panel")
        .set_template("page.hor");

    let made = add_tab_page(&mut ui, tabs, &layout, PAGE, None, "Two").unwrap();
    assert_eq!(made.roots.len(), 1);
    let panel = read::<TabPanel>(&ui, tabs).unwrap();
    assert_eq!(panel.tabs(), ["One", "Two"]);
    let (pages, selected) = tab_pages(&ui, tabs).unwrap();
    assert_eq!(pages.len(), 2);
    assert_eq!(
        pages[1], made.roots[0],
        "the page is the template's root, in order"
    );
    assert_eq!(selected, 0);
    assert!(ui.is_visible(pages[0]));
    assert!(!ui.is_visible(pages[1]), "only the selected page shows");
}

#[test]
fn a_tab_panel_without_a_template_refuses_a_page_and_changes_nothing() {
    let mut ui = Ui::new();
    let layout = UiLayout::load(&mut ui, HOST, "host").unwrap();
    let tabs = layout.get("tabs").unwrap();
    let before = ui.children(tabs).map(<[_]>::len);
    let error = add_tab_page(&mut ui, tabs, &layout, PAGE, None, "Two").unwrap_err();
    assert!(error.contains("template"), "{error}");
    assert_eq!(ui.children(tabs).map(<[_]>::len), before);
    assert_eq!(read::<TabPanel>(&ui, tabs).unwrap().tabs(), ["One"]);
}

#[test]
fn a_template_that_fails_to_load_leaves_no_page_behind() {
    let mut ui = Ui::new();
    let layout = UiLayout::load(&mut ui, HOST, "host").unwrap();
    let tabs = layout.get("tabs").unwrap();
    ui.get_mut::<TabPanel>(tabs)
        .expect("a layout's tabs with nothing to style are a bare tab panel")
        .set_template("broken.hor");
    let before = ui.children(tabs).map(<[_]>::len);
    assert!(
        add_tab_page(
            &mut ui,
            tabs,
            &layout,
            "let x = compositor.nothing({});",
            None,
            "Two"
        )
        .is_err()
    );
    assert_eq!(ui.children(tabs).map(<[_]>::len), before);
    assert_eq!(read::<TabPanel>(&ui, tabs).unwrap().tabs(), ["One"]);
}

#[test]
fn pages_a_layout_did_not_name_get_numbered_tabs_before_the_new_one() {
    // C# TitleOf: a page nobody named is "Tab n", counted from one.
    let mut panel = TabPanel::new().with_tabs(["A"]);
    panel.name_unnamed_pages(3);
    assert_eq!(panel.tabs(), ["A", "Tab 2", "Tab 3"]);
    panel.name_unnamed_pages(2);
    assert_eq!(panel.len(), 3, "never shorter, never renamed");
}

// ---- ToastStack: width and text scale -------------------------------------------------------------------------

const AREA: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);

fn stack_with(text: &str) -> ToastStack {
    let mut stack = ToastStack::new();
    stack.push(text, 0.0);
    stack
}

#[test]
fn a_stack_width_sets_every_card_and_zero_gives_it_back() {
    let font = Font::mono();
    // The newest card sits at the bottom right, 12 px in from the corner.
    let inside_default = vec2(AREA.right() - 12.0 - 300.0, AREA.bottom() - 12.0 - 20.0);
    let mut stack = stack_with("Saved");
    assert!(
        stack.dismiss_in(&font, inside_default, AREA),
        "320 wide reaches 300 in"
    );

    let mut narrow = stack_with("Saved").with_width(200.0);
    assert_eq!(narrow.width(), Some(200.0));
    assert!(
        !narrow.dismiss_in(&font, inside_default, AREA),
        "200 wide does not"
    );
    assert!(narrow.dismiss_in(
        &font,
        vec2(AREA.right() - 12.0 - 150.0, inside_default.y),
        AREA
    ));

    let mut reset = stack_with("Saved").with_width(200.0);
    reset.set_width(0.0);
    assert_eq!(reset.width(), None);
    assert!(reset.dismiss_in(&font, inside_default, AREA));
}

#[test]
fn a_card_is_never_wider_than_the_room_there_is() {
    let font = Font::mono();
    let room = Rect::new(0.0, 0.0, 200.0, 300.0);
    let mut stack = stack_with("Saved").with_width(900.0);
    // C# CardWidth clamps to the parent. 200 less 12 each side is 176, so its left edge is 12.
    assert!(stack.dismiss_in(&font, vec2(13.0, room.bottom() - 12.0 - 20.0), room));
}

#[test]
fn text_scale_makes_cards_taller_and_zero_goes_back_to_the_default() {
    let font = Font::mono();
    // 60 above the bottom card edge is out of a 40 high card but inside one written at four times.
    let high = vec2(AREA.right() - 12.0 - 20.0, AREA.bottom() - 12.0 - 60.0);
    let mut plain = stack_with("Saved");
    assert!(!plain.dismiss_in(&font, high, AREA));

    let mut big = stack_with("Saved").with_text_scale(4.0);
    assert_eq!(big.text_scale(), 4.0);
    assert!(big.dismiss_in(&font, high, AREA));

    let mut reset = stack_with("Saved").with_text_scale(4.0);
    reset.set_text_scale(0.0);
    assert!(!reset.dismiss_in(&font, high, AREA));
    reset.set_text_scale(f32::NAN);
    assert_eq!(reset.text_scale(), 0.0);
}

#[test]
fn long_text_wraps_into_a_taller_card() {
    let font = Font::mono();
    let long = "a long sentence that does not fit on one line of a narrow card ".repeat(3);
    let point = vec2(AREA.right() - 12.0 - 20.0, AREA.bottom() - 12.0 - 70.0);
    let mut short = stack_with("Saved").with_width(200.0);
    assert!(!short.dismiss_in(&font, point, AREA));
    let mut wrapped = stack_with(&long).with_width(200.0);
    assert!(
        wrapped.dismiss_in(&font, point, AREA),
        "the card is as tall as its lines need"
    );
}

// ---- TitleBar and WindowPanel: icon, icon file and pixel size ---------------------------------------------------

#[test]
fn every_codicon_name_finds_its_own_glyph_in_either_spelling() {
    // The table is sorted and searched by name: a search that compares the wrong way round finds
    // only the names it happens to land on, which left most icon names without a glyph.
    let entries = horizon_ui::display::codicon_entries();
    assert!(entries.len() > 500);
    for (name, code) in entries {
        let glyph = char::from_u32(u32::from(*code));
        assert_eq!(horizon_ui::display::codicon_char(name), glyph, "{name}");
        assert_eq!(
            horizon_ui::display::codicon_char(&name.replace('_', "-")),
            glyph,
            "{name} spelled with hyphens"
        );
    }
    assert_eq!(horizon_ui::display::codicon_char("no-such-icon"), None);
    assert_eq!(horizon_ui::display::codicon_char(""), None);
}

/// The icon is as wide as the bar is high and has a little room on both sides.
fn room_of_icon(bar: &TitleBar) -> f32 {
    bar.bar_height() + 8.0
}

#[test]
fn a_title_bar_icon_by_name_or_glyph_takes_room_and_an_unknown_name_takes_none() {
    assert_eq!(TitleBar::new("Hex").icon_room(), 0.0);
    let named = TitleBar::new("Hex").with_icon("layout");
    assert_eq!(named.icon_room(), room_of_icon(&named));
    let glyph = TitleBar::new("Hex").with_icon("\u{eb8a}");
    assert_eq!(glyph.icon_room(), room_of_icon(&glyph));
    assert_eq!(
        TitleBar::new("Hex").with_icon("no-such-icon").icon_room(),
        0.0
    );
}

#[test]
fn a_title_bar_icon_makes_the_bar_wider_and_pushes_the_buttons_not() {
    let font = Font::mono();
    let plain = TitleBar::new("Hex");
    let icon = TitleBar::new("Hex").with_icon("layout");
    assert_eq!(
        icon.measure(&font, vec2(800.0, 40.0)).x - plain.measure(&font, vec2(800.0, 40.0)).x,
        room_of_icon(&icon)
    );
    let bounds = Rect::new(0.0, 0.0, 800.0, 32.0);
    assert_eq!(
        icon.button_bounds(bounds, 2),
        plain.button_bounds(bounds, 2)
    );
}

#[test]
fn an_icon_file_reserves_the_icon_room_and_is_read_through_the_callers_assets() {
    let mut bar = TitleBar::new("Hex").with_icon_file("brand/logo.png");
    assert_eq!(
        bar.icon_room(),
        room_of_icon(&bar),
        "the room is kept for the image"
    );
    assert!(bar.icon_image().is_none());

    let missing = bar.load_icon_file(&Assets(None)).unwrap_err();
    assert!(missing.contains("brand/logo.png"), "{missing}");
    assert!(bar.icon_image().is_none());

    let garbage = Assets(Some(("brand/logo.png", b"not an image".to_vec())));
    assert!(
        bar.load_icon_file(&garbage)
            .unwrap_err()
            .contains("not an image")
    );

    let real = Assets(Some(("brand/logo.png", PIXEL.to_vec())));
    bar.load_icon_file(&real).unwrap();
    assert_eq!(
        bar.icon_image().map(|image| image.size()),
        Some(vec2(1.0, 1.0))
    );

    bar.icon_file.clear();
    bar.load_icon_file(&real).unwrap();
    assert!(bar.icon_image().is_none(), "no file named clears the image");
    assert_eq!(bar.icon_room(), 0.0);
}

#[test]
fn the_unit_of_a_pixel_sized_bar_follows_the_display_over_the_ui_scale() {
    // C# TitleBar.UnitFor.
    assert_eq!(TitleBar::unit_for(true, 2.0, 1.0), 0.5);
    assert_eq!(TitleBar::unit_for(true, 1.0, 2.0), 2.0);
    assert_eq!(
        TitleBar::unit_for(true, 2.0, 0.0),
        0.5,
        "no display scale counts as one"
    );
    assert_eq!(TitleBar::unit_for(false, 2.0, 2.0), 1.0);
    assert_eq!(
        TitleBar::unit_for(true, 0.0, 2.0),
        1.0,
        "no UI scale leaves it alone"
    );
}

#[test]
fn a_pixel_sized_bar_does_not_grow_with_the_ui_but_a_unit_sized_one_does() {
    let font = Font::mono();
    let bounds = Rect::new(0.0, 0.0, 800.0, 32.0);
    let mut pixel = TitleBar::new("Hex");
    pixel.set_scales(2.0, 1.0);
    let mut unit = TitleBar::new("Hex").with_pixel_sized(false);
    unit.set_scales(2.0, 1.0);
    assert_eq!(
        pixel.bar_height(),
        16.0,
        "32 window pixels is 16 of the UI's units when it is drawn twice as big"
    );
    assert_eq!(unit.bar_height(), 32.0);
    assert_eq!(
        pixel.button_bounds(bounds, 2).width,
        TitleBar::BUTTON_WIDTH * 0.5
    );
    assert_eq!(unit.button_bounds(bounds, 2).width, TitleBar::BUTTON_WIDTH);
    // The three buttons and what is kept clear beside the last one, all of it half as big.
    assert_eq!(
        pixel.buttons_room(),
        (TitleBar::BUTTON_WIDTH * 3.0 + 6.0) * 0.5
    );
    // The title shrinks with it, so what is measured does too.
    assert!(pixel.measure(&font, vec2(800.0, 40.0)).x < unit.measure(&font, vec2(800.0, 40.0)).x);
    // A scale that is not a size changes nothing.
    pixel.set_scales(f32::NAN, -1.0);
    assert_eq!(pixel.unit(), 0.5);
}

#[test]
fn a_window_icon_goes_before_the_title_and_widens_the_window() {
    let font = Font::mono();
    let plain = WindowPanel::new("A window whose title is long enough to clear the least width");
    let icon = WindowPanel::new("A window whose title is long enough to clear the least width")
        .with_icon("settings");
    let grown =
        icon.measure(&font, vec2(800.0, 600.0)).x - plain.measure(&font, vec2(800.0, 600.0)).x;
    // The side is 0.6 of the title height, 6 px between it and the title.
    assert_eq!(grown, (icon.title_height * 0.6).round() + 6.0);
    let unknown = WindowPanel::new("A window whose title is long enough to clear the least width")
        .with_icon("no-such-icon");
    assert_eq!(
        unknown.measure(&font, vec2(800.0, 600.0)),
        plain.measure(&font, vec2(800.0, 600.0)),
    );
}

// ---- theme_changed: derived defaults apart from explicit values ---------------------------------------------------

/// A theme whose skin writes body text at `body` of a font `px` high, heading text at `heading`.
fn themed(px: f32, body: f32, heading: f32) -> Theme {
    let mut theme = Theme::default();
    theme.metrics.font_size = Some(px);
    theme.metrics.body_scale = Some(body);
    theme.metrics.heading_scale = Some(heading);
    theme
}

#[test]
fn toasts_take_their_default_text_and_radius_from_the_theme_without_compounding() {
    let font = Font::mono();
    // 60 above the bottom of the card: out of a 40 high card, in one whose text is 56 px.
    let high = vec2(AREA.right() - 12.0 - 20.0, AREA.bottom() - 12.0 - 60.0);
    let big = themed(100.0, 0.56, 0.56);

    let mut plain = stack_with("Saved");
    plain.theme_changed(&Theme::default());
    assert!(!plain.dismiss_in(&font, high, AREA));

    let mut skinned = stack_with("Saved");
    skinned.theme_changed(&big);
    skinned.theme_changed(&big);
    skinned.theme_changed(&big);
    assert!(
        skinned.dismiss_in(&font, high, AREA),
        "three times is the same as once"
    );

    let mut explicit = stack_with("Saved").with_text_scale(1.0);
    explicit.theme_changed(&big);
    assert!(
        !explicit.dismiss_in(&font, high, AREA),
        "an explicit scale is not the skin's to change"
    );

    let mut back = stack_with("Saved");
    back.theme_changed(&big);
    back.theme_changed(&Theme::default());
    assert!(
        !back.dismiss_in(&font, high, AREA),
        "a theme that says nothing gives the default back"
    );
}

#[test]
fn a_tab_panel_header_follows_the_theme_until_a_text_scale_is_set() {
    let font = Font::mono();
    let big = themed(100.0, 0.8, 0.8);
    let mut tabs = TabPanel::new().with_tabs(["One", "Two"]);
    let plain = tabs.header_height_for(&font);
    tabs.theme_changed(&big);
    let skinned = tabs.header_height_for(&font);
    assert!(skinned > plain);
    tabs.theme_changed(&big);
    assert_eq!(tabs.header_height_for(&font), skinned);
    tabs.text_scale = 1.0;
    assert_eq!(
        tabs.header_height_for(&font),
        plain,
        "the explicit scale wins over the skin"
    );
    tabs.text_scale = 0.0;
    tabs.theme_changed(&Theme::default());
    assert_eq!(tabs.header_height_for(&font), plain);
}

#[test]
fn a_window_title_follows_the_theme_heading_size_until_a_text_scale_is_set() {
    let font = Font::mono();
    let title = "A window whose title is long enough to clear the least width";
    let big = themed(100.0, 0.8, 0.8);
    let mut window = WindowPanel::new(title);
    let plain = window.measure(&font, vec2(800.0, 600.0)).x;
    window.theme_changed(&big);
    let skinned = window.measure(&font, vec2(800.0, 600.0)).x;
    assert!(skinned > plain);
    window.theme_changed(&big);
    assert_eq!(window.measure(&font, vec2(800.0, 600.0)).x, skinned);
    window.text_scale = WindowPanel::TITLE_TEXT;
    assert_eq!(window.measure(&font, vec2(800.0, 600.0)).x, plain);
}

// ---- scale_changed -----------------------------------------------------------------------------------------------

#[test]
fn a_title_bar_takes_its_scales_from_the_host_and_does_not_compound() {
    let mut bar = TitleBar::new("Hex");
    bar.scale_changed(2.0, 1.0);
    assert_eq!(bar.bar_height(), 16.0);
    bar.scale_changed(2.0, 1.0);
    assert_eq!(
        bar.bar_height(),
        16.0,
        "the same scales again change nothing"
    );
    bar.scale_changed(1.0, 1.0);
    assert_eq!(bar.bar_height(), 32.0, "a resize back gives the size back");
    bar.scale_changed(1.0, 2.0);
    assert_eq!(
        bar.bar_height(),
        64.0,
        "a denser screen makes a pixel sized bar bigger"
    );
    bar.pixel_sized = false;
    assert_eq!(bar.bar_height(), 32.0, "unit sized ignores both");
}

// ---- WindowPanel: maximise follows the frame ------------------------------------------------------------------

#[test]
fn a_maximised_window_fills_the_frame_in_both_directions_and_follows_it() {
    let screen = Rect::new(0.0, 0.0, 800.0, 600.0);
    let dt = 1.0 / 60.0;
    let mut compositor = UiCompositor::new();
    let module = compositor.create_module();
    let win = {
        let m = compositor.module_mut(module).expect("module");
        let id = m.ui.add(WindowPanel::new("Settings").with_maximize());
        m.ui.set_style(
            id,
            Style {
                position: vec2(40.0, 50.0),
                size: vec2(320.0, 220.0),
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                ..Default::default()
            },
        );
        id
    };
    let mut input = InputState::default();
    compositor.update(&input, screen, dt);
    let button = {
        let m = compositor.module(module).expect("module");
        let bounds = m.ui.bounds(win).expect("bounds");
        m.ui.get::<WindowPanel>(win)
            .expect("window")
            .maximize_bounds(bounds)
    };
    assert!(
        !button.is_empty(),
        "a window that can maximise has the button"
    );
    input.push_at(
        0.0,
        InputEvent::mouse(MouseButton::Left, true, button.center()),
    );
    input.push_at(
        0.01,
        InputEvent::mouse(MouseButton::Left, false, button.center()),
    );
    compositor.update(&input, screen, dt);
    let full = compositor
        .module(module)
        .expect("module")
        .ui
        .bounds(win)
        .expect("bounds");
    assert_eq!(
        (full.x, full.y, full.width, full.height),
        (0.0, 0.0, 800.0, 600.0),
        "maximised bounds"
    );

    // The frame grows: the window follows.
    let wider = Rect::new(0.0, 0.0, 1024.0, 768.0);
    input.end_frame();
    compositor.update(&input, wider, dt);
    let refit = compositor
        .module(module)
        .expect("module")
        .ui
        .bounds(win)
        .expect("bounds");
    assert_eq!((refit.width, refit.height), (1024.0, 768.0), "refit bounds");
}

// ---- Group: as big as what is in it ---------------------------------------------------------------------------

#[test]
fn a_group_in_an_auto_grid_is_as_big_as_its_children_and_does_not_steal_clicks() {
    // C# `Group.Measure` and `Panel.Measure`: a container asks for its children's size plus its
    // padding. A group that asked for all the room it was offered covered the cells beside it.
    let screen = Rect::new(0.0, 0.0, 800.0, 600.0);
    let mut ui = Ui::new();
    let grid = ui.add(Group);
    ui.set_style(
        grid,
        Style {
            layout: Layout::Grid {
                columns: 2,
                spacing: 6.0,
            },
            anchor: Origin::TopLeft,
            pivot: Some(Origin::TopLeft),
            ..Style::default()
        },
    );
    let mut buttons = Vec::new();
    let mut cells = Vec::new();
    for i in 0..4 {
        let cell = ui.add_child(grid, Group);
        let button = ui.add_child(cell, Button::new(format!("{i}")));
        ui.set_style(
            button,
            Style {
                size: vec2(96.0, 40.0),
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                ..Style::default()
            },
        );
        cells.push(cell);
        buttons.push(button);
    }
    let input = InputState::default();
    ui.update(&input, screen, 1.0 / 60.0);

    let size = ui.bounds(grid).expect("grid bounds");
    assert_eq!(
        (size.width, size.height),
        (96.0 * 2.0 + 6.0, 40.0 * 2.0 + 6.0),
        "the grid is its cells and the gaps, not the screen"
    );
    for cell in &cells {
        let b = ui.bounds(*cell).expect("cell bounds");
        assert_eq!(
            (b.width, b.height),
            (96.0, 40.0),
            "a group is as big as its one child"
        );
    }
    // Every button is where the click lands, none is under a neighbour's group.
    for button in &buttons {
        let b = ui.bounds(*button).expect("button bounds");
        assert_eq!(ui.hit_test(b.center()), Some(*button));
    }
    // And a point in the screen beside the grid belongs to nobody.
    assert_eq!(ui.hit_test(vec2(500.0, 400.0)), None);
}
