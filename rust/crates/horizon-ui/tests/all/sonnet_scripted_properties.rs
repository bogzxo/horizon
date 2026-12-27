//! Live properties, events, rollback and skin metrics of scripted layouts, read from the shipped `.hor` assets and
//! from small scripts that say one thing each. Script coordinates are y-up and the widgets are y-down, converted once
//! at the script boundary, so a test that says `vec(10, 20)` expects `(10, -20)` in a widget that is y-down.
use horizon_core::Color;
use horizon_ui::controls::Label;
use horizon_ui::design::DrawingPanel;
use horizon_ui::forms::{FormPanel, FormValue};
use horizon_ui::layout_script::{LayoutOptions, ScriptedLayout, UiLayout, read};
use horizon_ui::panels::Panel;
use horizon_ui::skin::SkinPack;
use horizon_ui::{Action, Ui};

macro_rules! asset {
    ($path:literal) => {
        include_str!(concat!("../../../../../", $path))
    };
}

fn load(source: &str) -> (Ui, UiLayout) {
    let mut ui = Ui::new();
    let layout = UiLayout::load(&mut ui, source, "fixture").unwrap_or_else(|e| panic!("{e}"));
    (ui, layout)
}

fn scripted(ui: &mut Ui, source: &str) -> ScriptedLayout {
    ScriptedLayout::load(ui, source, "fixture", LayoutOptions::default())
        .unwrap_or_else(|e| panic!("{e}"))
}

fn text(ui: &Ui, layout: &ScriptedLayout, name: &str) -> String {
    read::<Label>(ui, layout.get(name).unwrap())
        .unwrap()
        .text()
        .to_owned()
}

#[test]
fn a_panel_outline_with_no_alpha_is_no_outline() {
    let (ui, layout) = load(
        r#"
let drawn = compositor.stack({ outline: vec(1, 0, 0, 1) });
let plain = compositor.stack({ outline: vec(1, 0, 0, 0) });
"#,
    );
    assert!(
        read::<Panel>(&ui, layout.get("drawn").unwrap())
            .unwrap()
            .outline
            .is_some()
    );
    assert!(
        read::<Panel>(&ui, layout.get("plain").unwrap())
            .unwrap()
            .outline
            .is_none()
    );
}

#[test]
fn a_drawing_takes_its_pan_y_up_and_hands_it_back_the_same_way() {
    let (ui, layout) = load(
        r#"
let canvas = compositor.drawing({ pan: vec(10, 20), zoom: 2 });
let seen = compositor.label({ text: "" });
seen.text = canvas.pan.x + "," + canvas.pan.y;
"#,
    );
    let drawing = read::<DrawingPanel>(&ui, layout.get("canvas").unwrap()).unwrap();
    assert_eq!(drawing.pan.x, 10.0);
    assert_eq!(drawing.pan.y, -20.0);
    assert_eq!(drawing.zoom, 2.0);
    assert_eq!(
        read::<Label>(&ui, layout.get("seen").unwrap())
            .unwrap()
            .text(),
        "10,20"
    );
}

#[test]
fn a_drawings_zoom_is_held_to_what_it_can_do() {
    let (ui, layout) = load(
        r#"
let canvas = compositor.drawing({});
canvas.zoom = 1000;
"#,
    );
    let drawing = read::<DrawingPanel>(&ui, layout.get("canvas").unwrap()).unwrap();
    assert_eq!(drawing.zoom, DrawingPanel::MAX_ZOOM);
}

#[test]
fn a_form_is_given_fields_and_values_and_says_what_changed() {
    let mut ui = Ui::new();
    let mut panel = scripted(
        &mut ui,
        r#"
let said = compositor.label({ text: "" });
let settings = compositor.form({
    fields: [
        { key: "name", title: "Name", kind: "text" },
        { key: "volume", kind: "number" }
    ],
    values: { name: "Ada", volume: 3 },
    on_changed: func(key, value) { said.text = key + "=" + value; },
    on_cleared: func(key) { said.text = "cleared " + key; }
});
"#,
    );
    let form = panel.get("settings").unwrap();
    {
        let form = read::<FormPanel>(&ui, form).unwrap();
        assert_eq!(form.fields().len(), 2);
        assert_eq!(form.value("name"), Some(&FormValue::Text("Ada".to_owned())));
    }
    let _ = panel.dispatch(&mut ui, [(form, Action::Custom("changed:name".to_owned()))]);
    assert!(!panel.failed(), "{:?}", panel.error());
    assert_eq!(text(&ui, &panel, "said"), "name=Ada");
    let _ = panel.dispatch(
        &mut ui,
        [(form, Action::Custom("cleared:volume".to_owned()))],
    );
    assert!(!panel.failed(), "{:?}", panel.error());
    assert_eq!(text(&ui, &panel, "said"), "cleared volume");
}

#[test]
fn a_form_field_of_a_kind_nobody_has_is_said_so() {
    let mut ui = Ui::new();
    let result = UiLayout::load(
        &mut ui,
        r#"let f = compositor.form({ fields: [{ key: "a", kind: "dials" }] });"#,
        "dials",
    );
    let message = result.err().expect("dials is no kind of field");
    assert!(message.contains("dials"), "{message}");
    assert!(ui.roots().is_empty());
}

#[test]
fn a_form_field_of_cards_is_made() {
    let (ui, layout) = load(
        r#"let f = compositor.form({ fields: [{ key: "mode", kind: "cards", choices: ["a", "b"] }] });"#,
    );
    assert_eq!(
        read::<FormPanel>(&ui, layout.get("f").unwrap())
            .unwrap()
            .fields()
            .len(),
        1
    );
}

#[test]
fn a_scroll_panel_takes_a_background_and_a_surface() {
    // C# `Panel`: `background` is the name of a region of the skin (text), `surface_role` one of its surface tokens.
    use horizon_ui::panels::ScrollPanel;
    let (ui, layout) = load(
        r#"
let list = compositor.scroll({ background: "panel", surface_role: "raised" });
"#,
    );
    let list = read::<ScrollPanel>(&ui, layout.get("list").unwrap()).unwrap();
    assert_eq!(
        list.backdrop.surface,
        Some(horizon_ui::theme::SurfaceRole::Raised)
    );
    // A colour is not what a region is called.
    let mut ui = Ui::new();
    let error = UiLayout::load(
        &mut ui,
        r#"let list = compositor.scroll({ background: vec(0.1, 0.1, 0.1, 1) });"#,
        "colour",
    )
    .err()
    .expect("background is the name of a region");
    assert!(error.contains("background"), "{error}");
}

#[test]
fn a_tree_can_be_toggled_by_a_click() {
    let (ui, layout) = load(
        r#"
let files = compositor.tree_view({ toggle_on_click: true });
"#,
    );
    let tree =
        read::<horizon_ui::tree_widget::TreeWidget>(&ui, layout.get("files").unwrap()).unwrap();
    assert!(tree.tree().toggle_on_click());
}

#[test]
fn keys_the_rust_controls_cannot_do_are_refused_by_name() {
    for (source, needle) in [
        (
            r#"let w = compositor.window({ title: "x", icon_file: "a.png" });"#,
            "icon_file",
        ),
        (
            r#"let w = compositor.window({ title: "x", pixel_sized: true });"#,
            "pixel_sized",
        ),
        (
            r#"let n = compositor.notifications({ show: "hello" });"#,
            "show",
        ),
    ] {
        let mut ui = Ui::new();
        let message = UiLayout::load(&mut ui, source, "refused")
            .err()
            .unwrap_or_else(|| panic!("{needle} should be refused"));
        assert!(message.contains(needle), "{needle}: {message}");
        assert!(ui.roots().is_empty(), "{needle} left widgets behind");
    }
}

#[test]
fn a_failing_handler_puts_back_the_properties_it_changed_on_borrowed_widgets() {
    let mut ui = Ui::new();
    let mut panel = scripted(
        &mut ui,
        r#"
let heading = compositor.label({ text: "original" });
let click = compositor.button({ label: "Go", on_pressed: func() {
    heading.text = "temporary";
    heading.padding = vec(9, 9, 9, 9);
    let boom = compositor.label({ intro: "invalid" });
} });
"#,
    );
    let click = panel.get("click").unwrap();
    let _ = panel.dispatch(&mut ui, [(click, Action::Pressed)]);
    assert!(panel.failed());
    assert_eq!(text(&ui, &panel, "heading"), "original");
}

#[test]
fn the_screen_of_a_failed_load_is_taken_back_down() {
    let mut ui = Ui::new();
    let before = ui.roots().len();
    let result = UiLayout::load(
        &mut ui,
        r#"
let a = compositor.stack({});
let b = compositor.drawing({ view_size: vec(1, 1) });
"#,
        "failed",
    );
    assert!(result.is_err());
    assert_eq!(ui.roots().len(), before);
}

#[test]
fn shipped_layouts_load_with_their_live_properties() {
    for source in [
        asset!("samples/AcrylicBank/Assets/ui/bank.layout.hor"),
        asset!("samples/SalesDashboard/Assets/ui/dashboard.layout.hor"),
        asset!("samples/SystemMonitor/Assets/ui/monitor.layout.hor"),
        asset!("Horizon.Testing/Assets/examples/ui/gallery.layout.hor"),
        asset!("Horizon.Testing/Assets/examples/ui/settings.layout.hor"),
    ] {
        let mut ui = Ui::new();
        let layout = UiLayout::load(&mut ui, source, "shipped").unwrap_or_else(|e| panic!("{e}"));
        assert!(!layout.parts.is_empty());
    }
}

// Until release 18 the skin wrote corners of 8 and 14, rows of 28, the padding of a button and more, and every control
// had them on top of its own. They come from the table of Horizon UI now, so the skin must not say them again.
#[test]
fn the_flat_skin_leaves_distances_to_the_table_and_has_its_sizes_of_text() {
    use horizon_graphics::Font;
    use horizon_ui::look::text;
    let pack = SkinPack::from_hidl(asset!("Horizon/Assets/uix/flat/skin.hor"))
        .unwrap_or_else(|e| panic!("{e}"));
    let metrics = &pack.metrics;
    let sizes = [
        metrics.corner_radius,
        metrics.popup_radius,
        metrics.card_radius,
        metrics.card_inset,
        metrics.pane_header_height,
        metrics.row_height,
        metrics.toggle_size,
        metrics.spacing,
    ];
    assert_eq!(sizes, [None; 8]);
    assert!(metrics.button_padding.is_none() && metrics.progress_inset.is_none());

    // A size of text is a share of the 96 pixels that a line of the font is high. The usual one is the scale of the skin itself.
    let metrics = pack.apply_to_theme(&Theme::dark()).metrics;
    let font = Font::inter();
    let line = font.ascent(1.0) + font.descent(1.0);
    for (scale, px) in [
        (metrics.body_scale, text::NAME),
        (metrics.caption_scale, text::SMALL),
        (metrics.heading_scale, text::HEAD),
        (metrics.title_scale, text::PAGE),
    ] {
        let drawn = scale.expect("a size of text") * 96.0 / line;
        assert!((drawn - px).abs() < 0.05, "{drawn} for {px}");
    }
    let syntax = &pack.metrics.syntax;
    assert!(syntax.contains_key("keyword"));
    assert_ne!(syntax["keyword"], Color::TRANSPARENT);
}

#[test]
fn a_skin_with_a_size_of_text_that_does_not_exist_is_refused() {
    let message = SkinPack::from_hidl(r#"let skin = { text_sizes: { huge: 1.0 } };"#)
        .err()
        .expect("huge is not a size of text");
    assert!(message.message.contains("huge"), "{message}");
}

#[test]
fn a_pane_header_is_never_shorter_than_eighteen() {
    let pack = SkinPack::from_hidl(r#"let skin = { pane_header_height: 4 };"#).unwrap();
    assert_eq!(pack.metrics.pane_header_height, Some(18.0));
}

#[test]
fn a_text_box_has_a_button_on_a_side_and_says_when_it_is_pressed() {
    use horizon_ui::controls::TextBox;
    let mut ui = Ui::new();
    let mut panel = scripted(&mut ui, asset_join_server());
    let address = panel.get("address").unwrap();
    {
        let field = read::<TextBox>(&ui, address).unwrap();
        assert_eq!(field.button_label(), "Clear");
        assert!(field.button_on_right());
        assert_eq!(field.button_width(), 96.0);
    }
    let _ = panel.dispatch(&mut ui, [(address, Action::Pressed)]);
    assert!(!panel.failed(), "{:?}", panel.error());
    assert_eq!(read::<TextBox>(&ui, address).unwrap().text(), "");
}

fn asset_join_server() -> &'static str {
    r#"
let address = compositor.textbox({
    text: "127.0.0.1",
    button: "Clear",
    button_side: "right",
    button_width: 96,
    on_button: func() { address.text = ""; }
});
"#
}

#[test]
fn a_text_box_button_side_that_is_not_a_side_is_refused() {
    let mut ui = Ui::new();
    let message = UiLayout::load(
        &mut ui,
        r#"let t = compositor.textbox({ button: "x", button_side: "top" });"#,
        "side",
    )
    .err()
    .expect("top is not a side");
    assert!(message.contains("top"), "{message}");
}

// ---- skin metrics reach the theme, surfaces, inheritance, themes and icons -----------------------------------------

use horizon_ui::skin::{AssetResolver, SurfaceState};
use horizon_ui::theme::{TextRole, Theme};

/// A folder of files in memory, listing what is in a folder the way a real one does.
struct Files(std::collections::BTreeMap<&'static str, &'static str>);

impl AssetResolver for Files {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.0.get(path).map(|text| text.as_bytes().to_vec())
    }

    fn list(&self, directory: &str, extension: &str) -> Vec<String> {
        let prefix = format!("{directory}/");
        self.0
            .keys()
            .filter_map(|path| path.strip_prefix(prefix.as_str()))
            .filter(|name| !name.contains('/') && name.ends_with(extension))
            .map(str::to_owned)
            .collect()
    }
}

#[test]
fn a_skin_puts_its_sizes_on_the_theme() {
    // Flat leaves the distances to the table, so this is one that has its own.
    let pack = SkinPack::from_hidl(
        r#"let skin = {
    corner_radius: 8, popup_radius: 14, card_radius: 14, row_height: 28, spacing: 8, toggle_size: 18,
};"#,
    )
    .unwrap();
    let theme = pack.apply_to_theme(&Theme::dark());
    assert_eq!(theme.radius(3.0), 8.0);
    assert_eq!(theme.popup_radius(3.0), 14.0);
    assert_eq!(theme.card_radius(3.0), 14.0);
    assert_eq!(theme.row_height(20.0), 28.0);
    assert_eq!(theme.spacing(1.0), 8.0);
    assert_eq!(theme.toggle_size(10.0), 18.0);
    // A theme made by hand says nothing, so a control keeps its own number.
    assert_eq!(Theme::dark().radius(3.0), 3.0);
    assert_eq!(Theme::dark().text_size(14.0, TextRole::Caption), 14.0);
    // What was drawn with another set of sizes is drawn again.
    assert_ne!(theme.fingerprint(), Theme::dark().fingerprint());
}

#[test]
fn a_surface_style_is_read_by_role_and_state_and_refused_when_it_is_wrong() {
    let pack = SkinPack::from_hidl(
        r#"let skin = { surface_styles: {
            button: {
                normal: { top: vec(0.2, 0.2, 0.2, 1), bottom: vec(0.1, 0.1, 0.1, 1), radius: 6 },
                hover: { top: vec(0.3, 0.3, 0.3, 1), upper: vec(0.28, 0.28, 0.28, 1), lower: vec(0.2, 0.2, 0.2, 1) }
            }
        } };"#,
    )
    .unwrap();
    let styles = &pack.metrics.surface_styles;
    assert_eq!(
        styles.get("button", SurfaceState::Normal).unwrap().radius,
        6.0
    );
    // A state it says nothing for is its normal one.
    assert_eq!(
        styles.get("button", SurfaceState::Pressed),
        styles.get("button", SurfaceState::Normal)
    );
    assert!(
        styles
            .get("button", SurfaceState::Hover)
            .unwrap()
            .split
            .is_some()
    );
    assert!(styles.get("panel", SurfaceState::Normal).is_none());

    for (source, needle) in [
        (
            r#"let skin = { surface_styles: { b: { glowing: { top: vec(1, 1, 1, 1) } } } };"#,
            "glowing",
        ),
        (
            r#"let skin = { surface_styles: { b: { normal: { bottom: vec(1, 1, 1, 1) } } } };"#,
            "top",
        ),
        (
            r#"let skin = { surface_styles: { b: { normal: { top: vec(1, 1, 1, 1), upper: vec(1, 1, 1, 1) } } } };"#,
            "lower",
        ),
    ] {
        let error = SkinPack::from_hidl(source).err().expect(needle);
        assert!(
            error.message.contains(needle),
            "{needle}: {}",
            error.message
        );
    }
}

#[test]
fn a_skin_inherits_and_its_own_themes_replace_the_ones_it_inherits() {
    let files = Files(
        [
            ("skins/parent.hor", r#"let skin = { corner_radius: 4, spacing: 6, syntax: { keyword: vec(1, 0, 0, 1), number: vec(0, 1, 0, 1) },
                themes: { dark: { background: vec(0, 0, 0, 1) }, old: { background: vec(1, 1, 1, 1) } }, theme: "dark" };"#),
            ("skins/child.hor", r#"let skin = { inherit: "parent.hor", corner_radius: 10, syntax: { keyword: vec(0, 0, 1, 1) },
                themes: { night: { background: vec(0, 0, 0.1, 1) } }, theme: "night" };"#),
        ]
        .into_iter()
        .collect(),
    );
    let pack = SkinPack::load("skins/child.hor", &files).unwrap();
    assert_eq!(pack.metrics.corner_radius, Some(10.0));
    assert_eq!(pack.metrics.spacing, Some(6.0));
    // Code is coloured a colour at a time.
    assert_eq!(pack.metrics.syntax.len(), 2);
    assert_eq!(pack.theme_names().collect::<Vec<_>>(), ["night"]);
    let error = SkinPack::load_themed("skins/child.hor", &files, Some("old"))
        .err()
        .unwrap();
    assert!(
        error.message.contains("no theme called 'old'"),
        "{}",
        error.message
    );
}

#[test]
fn the_themes_next_to_a_skin_file_are_read_and_based_on_each_other() {
    let files = Files(
        [
            (
                "skin/skin.hor",
                r#"let skin = { corner_radius: 8, theme: "dusk" };"#,
            ),
            (
                "skin/themes/dusk.hor",
                r#"let theme = { base: "night", accent_color: vec(1, 0.5, 0, 1) };"#,
            ),
            (
                "skin/themes/night.hor",
                r#"let theme = { corner_radius: 2, background: vec(0, 0, 0.1, 1) };"#,
            ),
            ("skin2/skin.hor", r#"let skin = { theme: "a" };"#),
            ("skin2/themes/a.hor", r#"let theme = { base: "b" };"#),
            ("skin2/themes/b.hor", r#"let theme = { base: "a" };"#),
            ("skin3/skin.hor", r#"let skin = { theme: "a" };"#),
            ("skin3/themes/a.hor", r#"let theme = { font: "x" };"#),
        ]
        .into_iter()
        .collect(),
    );
    let pack = SkinPack::load("skin/skin.hor", &files).unwrap();
    // The theme it is based on goes under it, and the theme goes over the skin.
    assert_eq!(pack.metrics.corner_radius, Some(2.0));
    assert_eq!(pack.theme_names().collect::<Vec<_>>(), ["dusk", "night"]);
    let round = SkinPack::load("skin2/skin.hor", &files).err().unwrap();
    assert!(
        round.message.contains("based on itself"),
        "{}",
        round.message
    );
    let font = SkinPack::load("skin3/skin.hor", &files).err().unwrap();
    assert!(
        font.message.contains("belongs in the skin"),
        "{}",
        font.message
    );
}

#[test]
fn a_set_of_icons_says_another_icon_for_a_name_and_every_other_name_is_itself() {
    let pack = SkinPack::from_hidl(
        r#"let skin = { icon_blink: 5, icon_scale: 1.5, icon_sets: { playstation: { pad_a: "cross" } } };"#,
    )
    .unwrap();
    assert_eq!(pack.resolve_icon("pad_a", "playstation"), "cross");
    assert_eq!(pack.resolve_icon("pad_b", "playstation"), "pad_b");
    assert_eq!(pack.resolve_icon("pad_a", "xbox"), "pad_a");
    assert_eq!(pack.resolve_icon("pad_a", ""), "pad_a");
    assert_eq!(pack.icon_blink(), 5.0);
    assert_eq!(pack.icon_scale(), 1.5);
    assert_eq!(pack.icon_set_names().collect::<Vec<_>>(), ["playstation"]);
}

// ---- the controls the other owners finished -------------------------------------------------------------------------

#[test]
fn a_tree_says_its_looks_and_which_title_was_pressed() {
    use horizon_ui::tree_widget::TreeWidget;
    let mut ui = Ui::new();
    let mut panel = scripted(
        &mut ui,
        r#"
let said = compositor.label({ text: "" });
let files = compositor.tree_view({ indent: 20, radius: 3, takes_keys: false, focus_line: true,
    on_header_pressed: func(column) { said.text = "title " + column; } });
"#,
    );
    let files = panel.get("files").unwrap();
    {
        let tree = read::<TreeWidget>(&ui, files).unwrap();
        assert_eq!(tree.indent(), 20.0);
        assert_eq!(tree.radius(), 3.0);
        assert!(!tree.takes_keys());
        assert!(tree.focus_line());
    }
    let _ = panel.dispatch(
        &mut ui,
        [(files, Action::Custom("tree.header:2".to_owned()))],
    );
    assert!(!panel.failed(), "{:?}", panel.error());
    assert_eq!(text(&ui, &panel, "said"), "title 2");
}

#[test]
fn a_dock_workspace_says_and_takes_its_chrome() {
    use horizon_ui::dock_widget::DockHost;
    let mut ui = Ui::new();
    let panel = scripted(
        &mut ui,
        r#"
let dock = compositor.dock_workspace({ chrome: true, header_height: 30, splitter_size: 6 });
dock.splitter_size = 8;
dock.chrome = false;
"#,
    );
    let dock = read::<DockHost>(&ui, panel.get("dock").unwrap()).unwrap();
    assert_eq!(dock.splitter_size(), 8.0);
    assert!(!dock.chrome());
    assert_eq!(dock.effective_header_height(), 0.0);
}

#[test]
fn a_table_freezes_its_first_column_unless_told_not_to() {
    use horizon_ui::choices::Table;
    let (ui, layout) = load(
        r#"
let frozen = compositor.table({ columns: ["a", "b"], rows: [["1", "2"]] });
let loose = compositor.table({ columns: ["a", "b"], rows: [["1", "2"]], freeze_first: false, text_scale: 0.5 });
"#,
    );
    let frozen = read::<Table<Vec<String>>>(&ui, layout.get("frozen").unwrap()).unwrap();
    let loose = read::<Table<Vec<String>>>(&ui, layout.get("loose").unwrap()).unwrap();
    assert!(frozen.freeze_first());
    assert!(!loose.freeze_first());
    assert_ne!(frozen.text_scale(), loose.text_scale());
}

#[test]
fn the_buttons_toggles_sliders_and_labels_take_what_the_controls_gained() {
    use horizon_ui::controls::{Button, Slider, Toggle};
    let (ui, layout) = load(
        r#"
let ok = compositor.button({ label: "OK", danger: true, tone: "warning", tinted: true, indicator: "left", animated: false, selected: true });
let wide = compositor.toggle({ label: "Wide", lbl_scale: 0.5 });
let volume = compositor.slider({ handle: "knob" });
let doc = compositor.label({ text: "x", code_language: "hidl" });
"#,
    );
    let ok = read::<Button>(&ui, layout.get("ok").unwrap()).unwrap();
    assert_eq!(ok.variant(), horizon_ui::look::Variant::Danger);
    assert!(ok.tinted() && ok.selected() && !ok.animated() && !ok.is_flat());
    let (flat_ui, flat_layout) = load(
        r#"
let plain = compositor.button({ label: "Plain" });
let flat = compositor.button({ label: "Overview", style: "button_flat", selected: true });
let custom = compositor.button({ label: "Filter", style: "nav_flat" });
let spaced = compositor.button({ label: "Trimmed", style: "  button_flat  " });
"#,
    );
    assert!(
        !read::<Button>(&flat_ui, flat_layout.get("plain").unwrap())
            .unwrap()
            .is_flat()
    );
    let flat_btn = read::<Button>(&flat_ui, flat_layout.get("flat").unwrap()).unwrap();
    assert!(flat_btn.is_flat() && flat_btn.selected());
    assert!(
        read::<Button>(&flat_ui, flat_layout.get("custom").unwrap())
            .unwrap()
            .is_flat()
    );
    assert!(
        read::<Button>(&flat_ui, flat_layout.get("spaced").unwrap())
            .unwrap()
            .is_flat()
    );
    assert_eq!(
        read::<Slider>(&ui, layout.get("volume").unwrap())
            .unwrap()
            .handle(),
        "knob"
    );
    assert_ne!(
        read::<Toggle>(&ui, layout.get("wide").unwrap())
            .unwrap()
            .label_scale(),
        0.0
    );
    assert_eq!(
        read::<Label>(&ui, layout.get("doc").unwrap())
            .unwrap()
            .code_language(),
        Some("hidl")
    );

    let mut ui = Ui::new();
    let message = UiLayout::load(
        &mut ui,
        r#"let b = compositor.button({ tone: "loud" });"#,
        "tone",
    )
    .err()
    .expect("loud is not a tone");
    assert!(message.contains("tone"), "{message}");
}

// ---- kinds of the host --------------------------------------------------------------------------------------------

#[test]
fn a_kind_the_host_registers_is_made_by_the_host_and_dressed_by_the_layout() {
    use horizon_ui::layout_script::HostKinds;
    let kinds = HostKinds::new().register("gauge", &["caption"], |request| {
        let caption = request
            .props
            .iter()
            .find(|(key, _)| key == "caption")
            .and_then(|(_, value)| match value {
                horizon_hidl::Value::String(text) => Some(text.clone()),
                _ => None,
            })
            .unwrap_or_default();
        Ok(match request.parent {
            Some(parent) => request.ui.add_child(parent, Label::new(caption)),
            None => request.ui.add(Label::new(caption)),
        })
    });
    let mut ui = Ui::new();
    let options = LayoutOptions {
        kinds: Some(kinds),
        ..LayoutOptions::default()
    };
    let layout = ScriptedLayout::load(
        &mut ui,
        r#"let speed = compositor.gauge({ caption: "km/h", size: vec(80, 20) });"#,
        "gauge",
        options,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        read::<Label>(&ui, layout.get("speed").unwrap())
            .unwrap()
            .text(),
        "km/h"
    );

    // A property the kind does not say it takes is said not to be one.
    let mut ui = Ui::new();
    let options = LayoutOptions {
        kinds: Some(
            HostKinds::new().register("gauge", &[], |request| Ok(request.ui.add(Label::new("")))),
        ),
        ..LayoutOptions::default()
    };
    let error = ScriptedLayout::load(
        &mut ui,
        r#"let g = compositor.gauge({ caption: "x" });"#,
        "gauge",
        options,
    )
    .err()
    .expect("caption is not accepted");
    assert!(error.contains("caption"), "{error}");
}

// ---- panels -------------------------------------------------------------------------------------------------------

#[test]
fn a_scroll_panel_takes_its_fade_and_offset_and_hands_the_fade_back() {
    use horizon_ui::panels::ScrollPanel;
    let (ui, layout) = load(
        r#"
let list = compositor.scroll({ fade: 12, offset: 30 });
let seen = compositor.label({ text: "" });
list.fade = 20;
seen.text = list.fade;
"#,
    );
    let scroll = read::<ScrollPanel>(&ui, layout.get("list").unwrap()).unwrap();
    assert_eq!(scroll.fade(), 20.0);
    assert_eq!(
        read::<Label>(&ui, layout.get("seen").unwrap())
            .unwrap()
            .text(),
        "20"
    );
}

#[test]
fn a_notification_feed_takes_a_width_and_a_text_size_that_the_theme_does_not_override() {
    use horizon_ui::notices::NotificationFeed;
    let (ui, layout) = load(
        r#"
let wide = compositor.notifications({ width: 320, text_scale: 1.5 });
let plain = compositor.notifications({});
"#,
    );
    let wide = read::<NotificationFeed>(&ui, layout.get("wide").unwrap()).unwrap();
    assert_eq!(wide.width, 320.0);
    assert!(wide.text_scale() > 0.0);
    let plain = read::<NotificationFeed>(&ui, layout.get("plain").unwrap()).unwrap();
    assert_eq!(plain.width, 380.0);
    assert_eq!(plain.text_scale(), 0.0);
}

#[test]
fn text_that_comes_from_the_theme_stays_unset_until_a_script_says_a_size() {
    use horizon_ui::panels::{StatusBar, TabPanel, WindowPanel};
    let (ui, layout) = load(
        r#"
let bar = compositor.status_bar({});
let tabs = compositor.tabs({ tabs: ["a"] });
let window = compositor.window({ title: "w", icon: "settings" });
let sized = compositor.window({ title: "s", text_scale: 2 });
"#,
    );
    assert_eq!(
        read::<StatusBar>(&ui, layout.get("bar").unwrap())
            .unwrap()
            .text_scale,
        0.0
    );
    assert_eq!(
        read::<TabPanel>(&ui, layout.get("tabs").unwrap())
            .unwrap()
            .text_scale,
        0.0
    );
    let window = read::<WindowPanel>(&ui, layout.get("window").unwrap()).unwrap();
    assert_eq!(window.text_scale, 0.0);
    assert_eq!(window.icon, "settings");
    assert!(
        read::<WindowPanel>(&ui, layout.get("sized").unwrap())
            .unwrap()
            .text_scale
            > 0.0
    );
}

#[test]
fn a_title_bar_says_where_its_icon_file_is_missing_and_takes_pixel_sized() {
    use horizon_ui::panels::TitleBar;
    let mut ui = Ui::new();
    let bare = ScriptedLayout::load(
        &mut ui,
        r#"let bar = compositor.title_bar({ title: "t", icon_file: "icons/app.png" });"#,
        "no assets",
        LayoutOptions::default(),
    )
    .err()
    .expect("a layout with no assets cannot read an icon file");
    assert!(bare.contains("icon_file"), "{bare}");

    let mut ui = Ui::new();
    let options = LayoutOptions {
        assets: Some(std::rc::Rc::new(Files(std::collections::BTreeMap::new()))),
        ..LayoutOptions::default()
    };
    let missing = ScriptedLayout::load(
        &mut ui,
        r#"let bar = compositor.title_bar({ title: "t", icon_file: "icons/app.png" });"#,
        "missing",
        options,
    )
    .err()
    .expect("a file that is not there is said so");
    assert!(missing.contains("icons/app.png"), "{missing}");

    let mut ui = Ui::new();
    let layout = ScriptedLayout::load(
        &mut ui,
        r#"let bar = compositor.title_bar({ title: "t", pixel_sized: true });"#,
        "pixels",
        LayoutOptions::default(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert!(
        read::<TitleBar>(&ui, layout.get("bar").unwrap())
            .unwrap()
            .pixel_sized
    );
}

#[test]
fn a_tab_page_is_made_from_the_template_the_panel_names() {
    use horizon_ui::panels::TabPanel;
    let mut ui = Ui::new();
    let mut resolver = |file: &str| -> Result<String, String> {
        if file == "page.hor" {
            Ok(r#"let body = compositor.panel({});"#.to_owned())
        } else {
            Err(format!("no file {file}"))
        }
    };
    let layout = UiLayout::load_with_resolver(
        &mut ui,
        r#"
let tabs = compositor.tabs({ tabs: [], template: "page.hor" });
let second = compositor.add_page(tabs, "Second");
"#,
        "pages",
        Some(&mut resolver),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let tabs = layout.get("tabs").unwrap();
    let panel = read::<TabPanel>(&ui, tabs).unwrap();
    assert_eq!(panel.template(), "page.hor");
    assert_eq!(panel.tabs(), ["Second"]);
    assert_eq!(ui.children(tabs).map(<[_]>::len), Some(1));
}

#[test]
fn a_tab_panel_with_no_template_says_it_needs_one_to_add_a_page() {
    let mut ui = Ui::new();
    let mut resolver = |_: &str| -> Result<String, String> { Ok(String::new()) };
    let error = UiLayout::load_with_resolver(
        &mut ui,
        r#"
let tabs = compositor.tabs({ tabs: [] });
let page = compositor.add_page(tabs, "One");
"#,
        "no template",
        Some(&mut resolver),
    )
    .err()
    .expect("a panel with no template makes no page");
    assert!(error.contains("template"), "{error}");
    assert!(ui.roots().is_empty());
}

#[test]
fn a_tab_page_template_that_makes_two_pages_makes_none() {
    let mut ui = Ui::new();
    let mut resolver = |_: &str| -> Result<String, String> {
        Ok("let a = compositor.panel({});\nlet b = compositor.panel({});".to_owned())
    };
    let error = UiLayout::load_with_resolver(
        &mut ui,
        r#"
let tabs = compositor.tabs({ tabs: [], template: "two.hor" });
let page = compositor.add_page(tabs, "One");
"#,
        "two pages",
        Some(&mut resolver),
    )
    .err()
    .expect("a template makes one page");
    assert!(error.contains("one page"), "{error}");
    assert!(ui.roots().is_empty());
}

#[test]
fn a_tree_with_key_events_on_says_so() {
    use horizon_ui::tree_widget::TreeWidget;
    let (ui, layout) = load(r#"let files = compositor.tree_view({ key_events: true });"#);
    let tree = read::<TreeWidget>(&ui, layout.get("files").unwrap()).unwrap();
    assert!(tree.key_events());
    assert!(tree.wants_keys());
}

// ---- derived palettes ---------------------------------------------------------------------------------------------

mod derived {
    use super::*;
    use horizon_ui::skin::Palette;
    use horizon_ui::skin::palette::{READS, contrast, towards};
    use horizon_ui::theme::{READABLE_CONTRAST, contrast_ratio};

    fn close(a: Color, b: Color) -> bool {
        (a.r - b.r).abs() < 1e-4
            && (a.g - b.g).abs() < 1e-4
            && (a.b - b.b).abs() < 1e-4
            && (a.a - b.a).abs() < 1e-4
    }

    fn files(skin: &'static str, theme: &'static str) -> Files {
        Files(
            [
                ("skin/skin.hor", skin),
                (
                    "skin/themes/light.hor",
                    asset!("Horizon/Assets/uix/flat/themes/light.hor"),
                ),
                (
                    "skin/themes/graphite.hor",
                    asset!("Horizon/Assets/uix/flat/themes/graphite.hor"),
                ),
                ("skin/themes/other.hor", theme),
            ]
            .into_iter()
            .collect(),
        )
    }

    const SKIN: &str = r#"let skin = { theme: "light",
        text_color: vec(1, 1, 1, 1), panel_color: vec(0.1, 0.1, 0.1, 1), control_color: vec(0.3, 0.3, 0.3, 1),
        hover_color: vec(0.5, 0.5, 0.5, 0.5), field_color: vec(0.2, 0.2, 0.2, 1), border_color: vec(1, 0, 0, 1) };"#;

    #[test]
    fn a_theme_that_writes_a_source_takes_back_what_the_skin_wrote_for_what_is_made_of_it() {
        let files = files(SKIN, "let theme = {};");
        let pack = SkinPack::load("skin/skin.hor", &files).unwrap();
        let palette = pack.palette(&Theme::dark());
        // The light theme writes background, surface, text, accent and its own track and border.
        assert!(close(palette.field, Color::rgba(1.0, 1.0, 1.0, 1.0)));
        assert!(close(palette.panel, Color::rgba(0.93, 0.94, 0.955, 1.0)));
        assert!(close(palette.track, Color::rgba(0.8, 0.82, 0.86, 1.0)));
        // What the skin wrote for the panel and the control are gone, they come out of the surface and the text.
        assert!(close(
            palette.control,
            towards(palette.panel, palette.text, 0.14)
        ));
        assert!(close(palette.hover, palette.text.with_alpha(0.08)));
        // The theme wrote its border, so the skin's red is not what is drawn.
        assert!(close(palette.border, Color::rgba(0.0, 0.0, 0.0, 0.16)));
        assert!(close(palette.highlight, palette.accent.with_alpha(0.9)));
        assert!(close(palette.selection, palette.accent.with_alpha(0.32)));
        assert!(!palette.is_dark());
        assert!(palette.light_field);
    }

    #[test]
    fn a_theme_that_says_its_accent_is_the_systems_gets_the_systems_blue() {
        let files = files(SKIN, r#"let theme = { accent_color: "system" };"#);
        let pack = SkinPack::load_themed("skin/skin.hor", &files, Some("other")).unwrap();
        let palette = pack.palette(&Theme::dark());
        assert!(close(palette.accent, Color::rgba(0.0, 0.478, 1.0, 1.0)));
        // What is made of the accent follows it.
        assert!(close(palette.highlight, palette.accent.with_alpha(0.9)));
    }

    #[test]
    fn what_the_theme_writes_itself_wins_over_what_would_be_derived() {
        let files = files(SKIN, "let theme = {};");
        let pack = SkinPack::load_themed("skin/skin.hor", &files, Some("graphite")).unwrap();
        let palette = pack.palette(&Theme::dark());
        // Graphite writes a control, a hover and a highlight of its own.
        assert!(close(palette.control, Color::rgba(0.2, 0.2, 0.2, 1.0)));
        assert!(close(palette.hover, Color::rgba(1.0, 1.0, 1.0, 0.06)));
        assert!(close(palette.highlight, Color::rgba(0.0, 0.55, 0.95, 1.0)));
        // And not a panel, which is its surface.
        assert!(close(palette.panel, Color::rgba(0.122, 0.122, 0.122, 1.0)));
        // A link on that panel reads as words do (the blue alone was 3.7:1 there).
        let panel =
            Color::rgba(0.0, 0.0, 0.0, 1.0).lerp(palette.panel.with_alpha(1.0), palette.panel.a);
        assert!(contrast(palette.link, panel) >= READS);
        assert!(palette.is_dark());
    }

    #[test]
    fn a_skin_that_writes_nothing_leaves_the_theme_it_is_put_on_as_it_is() {
        let pack = SkinPack::from_hidl("let skin = {};").unwrap();
        let base = Theme::dark();
        assert_eq!(pack.palette(&base), Palette::of_theme(&base));
        let themed = pack.apply_to_theme(&base);
        assert_eq!(themed.surface, base.surface);
        assert_eq!(themed.accent, base.accent);
    }

    #[test]
    fn a_child_skin_that_says_its_text_has_the_rest_worked_out_with_the_surface_of_its_parent() {
        let files = Files(
            [
                (
                    "skins/parent.hor",
                    r#"let skin = { surface: vec(0.1, 0.1, 0.12, 1), panel_color: vec(0.2, 0.2, 0.2, 1) };"#,
                ),
                (
                    "skins/child.hor",
                    r#"let skin = { inherit: "parent.hor", text_color: vec(0.9, 0.9, 0.9, 1) };"#,
                ),
            ]
            .into_iter()
            .collect(),
        );
        let pack = SkinPack::load("skins/child.hor", &files).unwrap();
        let palette = pack.palette(&Theme::dark());
        // The parent's own panel is its word, the control is worked out of its surface towards the child's text.
        assert!(close(palette.panel, Color::rgba(0.2, 0.2, 0.2, 1.0)));
        assert!(close(
            palette.control,
            towards(Color::rgba(0.1, 0.1, 0.12, 1.0), palette.text, 0.14)
        ));
        assert!(close(palette.border, palette.text.with_alpha(0.12)));
    }

    #[test]
    fn a_theme_based_on_itself_is_refused_with_the_themes_it_goes_round() {
        let files = files(
            SKIN,
            r#"let theme = { base: "other", surface: vec(0, 0, 0, 1) };"#,
        );
        let error = SkinPack::load_themed("skin/skin.hor", &files, Some("other"))
            .err()
            .expect("a theme cannot be its own base");
        assert!(
            error.message.contains("based on itself"),
            "{}",
            error.message
        );
    }

    #[test]
    fn the_colours_put_on_a_theme_still_read_and_keep_what_the_theme_was() {
        let files = files(SKIN, "let theme = {};");
        for name in ["light", "graphite"] {
            let pack = SkinPack::load_themed("skin/skin.hor", &files, Some(name)).unwrap();
            let theme = pack.apply_to_theme(&Theme::dark());
            assert!(
                contrast_ratio(theme.text, theme.surface) >= READABLE_CONTRAST,
                "{name}"
            );
            // The sizes a theme says are not touched by its colours.
            assert_eq!(theme.metrics, pack.apply_to_theme(&Theme::dark()).metrics);
        }
    }
}

// ---- split ramps --------------------------------------------------------------------------------------------------

#[test]
fn a_split_ramp_has_its_step_in_the_middle_a_texel_wide_as_the_column_c_makes() {
    let pack = SkinPack::from_hidl(
        r#"let skin = { surface_styles: { bar: { normal: {
            top: vec(1, 0, 0, 1), upper: vec(0.5, 0, 0, 1), lower: vec(0, 0, 0.5, 1), bottom: vec(0, 0, 1, 1) } } } };"#,
    )
    .unwrap();
    let paint = pack
        .metrics
        .surface_styles
        .get("bar", SurfaceState::Normal)
        .unwrap();
    let near =
        |a: Color, b: Color| (a.r - b.r).abs() + (a.g - b.g).abs() + (a.b - b.b).abs() < 1e-4;
    // The first and the last half row are held, the upper colours end at the 64th row and the lower begin at the 65th.
    assert!(near(paint.ramp_at(0.0), Color::rgba(1.0, 0.0, 0.0, 1.0)));
    assert!(near(
        paint.ramp_at(63.5 / 128.0),
        Color::rgba(0.5, 0.0, 0.0, 1.0)
    ));
    assert!(near(
        paint.ramp_at(64.5 / 128.0),
        Color::rgba(0.0, 0.0, 0.5, 1.0)
    ));
    assert!(near(paint.ramp_at(1.0), Color::rgba(0.0, 0.0, 1.0, 1.0)));
    // Half way between those two rows is half way between the two colours.
    assert!(near(paint.ramp_at(0.5), Color::rgba(0.25, 0.0, 0.25, 1.0)));
}

#[test]
fn a_split_surface_is_drawn_in_bands_and_its_rounded_corners_in_a_scope_of_their_own() {
    use horizon_core::Rect;
    use horizon_graphics::draw_list::DrawList;
    let pack = SkinPack::from_hidl(
        r#"let skin = { surface_styles: {
            square: { normal: { top: vec(1, 1, 1, 1), upper: vec(0.8, 0.8, 0.8, 1), lower: vec(0.4, 0.4, 0.4, 1), bottom: vec(0.2, 0.2, 0.2, 1) } },
            round: { normal: { top: vec(1, 1, 1, 1), upper: vec(0.8, 0.8, 0.8, 1), lower: vec(0.4, 0.4, 0.4, 1), bottom: vec(0.2, 0.2, 0.2, 1), radius: 6 } }
        } };"#,
    )
    .unwrap();
    let styles = &pack.metrics.surface_styles;
    let draw = |role: &str, size: f32| {
        let mut drawn = false;
        let list = DrawList::record(|list| {
            drawn = styles.draw(
                list,
                role,
                SurfaceState::Normal,
                Rect::new(0.0, 0.0, 100.0, size),
                Color::WHITE,
                None,
            );
        });
        (drawn, list.len())
    };
    let (square_drawn, square) = draw("square", 40.0);
    let (round_drawn, round) = draw("round", 40.0);
    assert!(square_drawn && round_drawn);
    assert!(square >= 5, "{square} calls for the bands");
    // Its corners are two scopes of their own, and what they take from the straight part is no more than they add.
    assert!(round >= 5, "{round} calls");
    assert!(!draw("missing", 40.0).0);
}

// ---- icons ----------------------------------------------------------------------------------------------------------

#[test]
fn an_icon_asked_for_with_no_set_is_found_through_the_aliases_and_the_icons_of_the_pack() {
    use horizon_ui::skin::SkinRenderer;
    const PNG: [u8; 70] = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xff, 0xff, 0xff, 0x7f, 0x00, 0x09, 0xfb, 0x03, 0xfd, 0x2a, 0x86, 0xe3, 0x8a, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    struct Art;
    impl AssetResolver for Art {
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            match path {
                "skin.hor" => Some(
                    br#"let skin = {
                        icons: { arrow_up: "icons/arrow_up.png", down: "arrow_down", arrow_down: "icons/arrow_down.png" },
                        aliases: { up: "arrow_up" }
                    };"#
                    .to_vec(),
                ),
                "icons/arrow_up.png" | "icons/arrow_down.png" => Some(PNG.to_vec()),
                _ => None,
            }
        }
    }
    let pack = SkinPack::load("skin.hor", &Art).unwrap_or_else(|e| panic!("{}", e.message));
    let renderer = SkinRenderer::from_skin(&pack, &Art).unwrap_or_else(|e| panic!("{}", e.message));
    // The icon itself, an alias of it and an icon whose file is the name of another one.
    for name in ["arrow_up", "up", "down", "arrow_down"] {
        assert!(renderer.icon(&pack, name, "").is_some(), "{name}");
    }
    assert!(renderer.icon(&pack, "sideways", "").is_none());
}

// ---- scripted dialogs ---------------------------------------------------------------------------------------------

mod dialogs {
    use super::*;
    use glam::Vec2;
    use horizon_ui::dialogs::{Dialog, DialogChoice};
    use horizon_ui::layout_script::{LayoutSource, RuntimeOwner, ScriptedScreens, SharedOwner};
    use std::cell::RefCell;
    use std::rc::Rc;

    type Said = Rc<RefCell<Vec<String>>>;

    fn screens() -> (ScriptedScreens<u8>, SharedOwner, Said, Said) {
        let problems: Said = Rc::default();
        let failures: Said = Rc::default();
        let (p, f) = (problems.clone(), failures.clone());
        let screens = ScriptedScreens::new(
            move |text| p.borrow_mut().push(text),
            move |owner| f.borrow_mut().push(owner.to_owned()),
        );
        let owner: SharedOwner = Rc::new(RefCell::new(RuntimeOwner::new("dialogs")));
        (screens, owner, problems, failures)
    }

    const BODY: &str = r#"
let note = compositor.label({ text: "original" });
let good = compositor.button({ label: "Good", on_pressed: func() { note.text = "pressed"; } });
let bad = compositor.button({ label: "Bad", on_pressed: func() {
    note.text = "temporary";
    let boom = compositor.label({ intro: "invalid" });
} });
"#;

    fn label(ui: &Ui, layout: &ScriptedLayout, name: &str) -> String {
        text(ui, layout, name)
    }

    #[test]
    fn the_buttons_of_a_dialog_body_run_their_callbacks_and_a_failed_one_is_put_back() {
        let mut ui = Ui::new();
        let (mut screens, owner, problems, failures) = screens();
        let dialog = screens
            .make_dialog(
                &mut ui,
                &owner,
                "Heading",
                "Message",
                vec![DialogChoice::new("Close")],
                LayoutSource::new(BODY, "dialog.hor"),
                Vec2::new(240.0, 80.0),
            )
            .expect("the body builds");
        assert!(ui.get::<Dialog>(dialog).is_some());
        let (good, bad) = {
            let (_, layout) = screens.dialogs().next().expect("a dialog with a layout");
            (layout.get("good").unwrap(), layout.get("bad").unwrap())
        };

        let _ = screens.dispatch(&mut ui, [(good, Action::Pressed)]);
        {
            let (_, layout) = screens.dialogs().next().unwrap();
            assert_eq!(label(&ui, layout, "note"), "pressed");
        }
        assert!(problems.borrow().is_empty(), "{:?}", problems.borrow());

        // A callback that fails puts back what it changed before it failed, and the owner is told.
        let _ = screens.dispatch(&mut ui, [(bad, Action::Pressed)]);
        let (_, layout) = screens.dialogs().next().unwrap();
        assert_eq!(label(&ui, layout, "note"), "pressed");
        assert!(!problems.borrow().is_empty() || !failures.borrow().is_empty());
    }

    #[test]
    fn a_dialog_that_says_it_is_closed_is_taken_off_the_screen_with_its_body() {
        let mut ui = Ui::new();
        let (mut screens, owner, _, _) = screens();
        let dialog = screens
            .make_dialog(
                &mut ui,
                &owner,
                "Heading",
                "",
                vec![DialogChoice::new("Close")],
                LayoutSource::new(BODY, "dialog.hor"),
                Vec2::new(240.0, 80.0),
            )
            .unwrap();
        assert_eq!(screens.dialogs().count(), 1);
        let _ = screens.dispatch(
            &mut ui,
            [(dialog, Action::Custom("dialog.closed".to_owned()))],
        );
        assert_eq!(screens.dialogs().count(), 0);
        assert!(ui.get::<Dialog>(dialog).is_none());
        assert!(ui.roots().is_empty());
    }

    #[test]
    fn a_dialog_body_that_does_not_build_leaves_no_dialog_and_says_what_file_it_could_not_read() {
        let mut ui = Ui::new();
        let (mut screens, owner, _, _) = screens();
        let assets: Rc<dyn AssetResolver> = Rc::new(Files(std::collections::BTreeMap::new()));
        let mut source = LayoutSource::new(
            r#"let bar = compositor.title_bar({ title: "t", icon_file: "icons/app.png" });"#,
            "dialog.hor",
        );
        source.assets = Some(assets);
        let made = screens.make_dialog(
            &mut ui,
            &owner,
            "Heading",
            "",
            Vec::new(),
            source,
            Vec2::new(100.0, 40.0),
        );
        assert!(made.is_none());
        assert_eq!(screens.dialogs().count(), 0);
        assert!(ui.roots().is_empty());
    }

    #[test]
    fn a_dialog_body_asks_the_assets_the_caller_gave_it() {
        let mut ui = Ui::new();
        let (mut screens, owner, problems, _) = screens();
        let assets: Rc<dyn AssetResolver> = Rc::new(Files(std::collections::BTreeMap::new()));
        let mut source = LayoutSource::new(
            r#"let bar = compositor.title_bar({ title: "t", icon_file: "icons/app.png" });"#,
            "dialog.hor",
        );
        source.assets = Some(assets);
        let _ = screens.make_dialog(
            &mut ui,
            &owner,
            "Heading",
            "",
            Vec::new(),
            source,
            Vec2::new(100.0, 40.0),
        );
        // What it could not find is named, so the program can tell the person which file is missing.
        assert!(
            problems
                .borrow()
                .iter()
                .any(|said| said.contains("icons/app.png")),
            "{:?}",
            problems.borrow()
        );
    }
}

// ---- surface roles ------------------------------------------------------------------------------------------------

mod surface_roles {
    use super::*;
    use horizon_ui::theme::{SurfaceRole, Tokens};

    fn close(a: Color, b: Color) -> bool {
        (a.r - b.r).abs() < 1e-4
            && (a.g - b.g).abs() < 1e-4
            && (a.b - b.b).abs() < 1e-4
            && (a.a - b.a).abs() < 1e-4
    }

    #[test]
    fn every_role_c_has_is_a_role_here_by_the_name_a_script_writes() {
        // C# `UISurfaceRole` less `None`: 25 roles.
        assert_eq!(SurfaceRole::ALL.len(), 25);
        for role in SurfaceRole::ALL {
            assert_eq!(SurfaceRole::from_name(role.name()), Some(Some(role)));
        }
        for (name, role) in [
            ("Card", SurfaceRole::Card),
            ("PaneHeader", SurfaceRole::PaneHeader),
            ("pane-header", SurfaceRole::PaneHeader),
            ("SCROLLTHUMB", SurfaceRole::ScrollThumb),
            ("Embedded", SurfaceRole::Embedded),
            ("splitter", SurfaceRole::Splitter),
            ("tab", SurfaceRole::Tab),
            ("menu", SurfaceRole::Menu),
            ("tooltip", SurfaceRole::Tooltip),
            ("scroll_track", SurfaceRole::ScrollTrack),
            ("status", SurfaceRole::Status),
        ] {
            assert_eq!(SurfaceRole::from_name(name), Some(Some(role)), "{name}");
        }
        assert_eq!(SurfaceRole::from_name("none"), Some(None));
        assert_eq!(SurfaceRole::from_name("glossy"), None);
    }

    #[test]
    fn a_panel_takes_the_roles_through_a_script_and_hands_them_back_by_name() {
        let (ui, layout) = load(
            r#"
let seen = compositor.label({ text: "" });
let card = compositor.panel({ surface_role: "Card" });
let header = compositor.panel({ surface_role: "pane_header" });
let plain = compositor.panel({});
header.surface_role = "ScrollThumb";
seen.text = card.surface_role + "," + header.surface_role + "," + plain.surface_role;
"#,
        );
        assert_eq!(
            read::<Panel>(&ui, layout.get("card").unwrap())
                .unwrap()
                .surface,
            Some(SurfaceRole::Card)
        );
        assert_eq!(
            read::<Panel>(&ui, layout.get("header").unwrap())
                .unwrap()
                .surface,
            Some(SurfaceRole::ScrollThumb)
        );
        assert_eq!(
            read::<Label>(&ui, layout.get("seen").unwrap())
                .unwrap()
                .text(),
            "card,scroll_thumb,none"
        );
    }

    #[test]
    fn a_surface_role_that_is_none_clears_it_and_one_that_is_nothing_is_refused_with_the_list() {
        let (ui, layout) =
            load(r#"let p = compositor.panel({ surface_role: "card" }); p.surface_role = "none";"#);
        assert_eq!(
            read::<Panel>(&ui, layout.get("p").unwrap())
                .unwrap()
                .surface,
            None
        );
        let mut ui = Ui::new();
        let error = UiLayout::load(
            &mut ui,
            r#"let p = compositor.panel({ surface_role: "glossy" });"#,
            "bad",
        )
        .err()
        .expect("glossy is no role");
        assert!(
            error.contains("pane_header") && error.contains("scroll_thumb"),
            "{error}"
        );
    }

    #[test]
    fn the_new_roles_are_resolved_the_way_c_resolves_them() {
        for theme in [Theme::dark(), Theme::light()] {
            let tokens = Tokens::new(theme);
            let dark = theme.is_dark();
            let panel = theme.surface.with_alpha(1.0);
            let text = theme.text.with_alpha(1.0);

            let card = tokens.resolve_surface(SurfaceRole::Card);
            let toward = if dark { text } else { Color::WHITE };
            let share = if dark { 0.045 } else { 0.45 };
            let expect = panel.lerp(toward.with_alpha(1.0), share);
            assert!(close(card.fill.with_alpha(1.0), expect.with_alpha(1.0)));
            assert_eq!(card.fill.a, theme.surface.a);

            // Nothing fills an embedded section, and a header is a step off the panel towards the control.
            assert_eq!(tokens.resolve_surface(SurfaceRole::Embedded).fill.a, 0.0);
            let header = tokens.resolve_surface(SurfaceRole::PaneHeader);
            assert_eq!(header.border.a, 0.0);
            assert_ne!(header.fill.with_alpha(1.0), panel);

            // Nothing shines through a menu and a tooltip, and the menu has the stronger edge.
            let menu = tokens.resolve_surface(SurfaceRole::Menu);
            let tip = tokens.resolve_surface(SurfaceRole::Tooltip);
            assert_eq!((menu.fill.a, tip.fill.a), (1.0, 1.0));
            assert!(menu.border.a >= tip.border.a);

            // The tab is the control, see-through at most as far as the panel is.
            let tab = tokens.resolve_surface(SurfaceRole::Tab);
            assert!(tab.fill.a <= theme.surface.a + 1e-4);

            // The thumb is the text seen through and the track is nothing.
            let thumb = tokens.resolve_surface(SurfaceRole::ScrollThumb);
            assert!((thumb.fill.a - if dark { 0.24 } else { 0.28 }).abs() < 1e-4);
            assert!(close(thumb.fill.with_alpha(1.0), text));
            let track = tokens.resolve_surface(SurfaceRole::ScrollTrack);
            assert_eq!((track.fill.a, track.border.a), (0.0, 0.0));

            // The splitter is the line colour with the accent for its edge; the status strip is the panel.
            let splitter = tokens.resolve_surface(SurfaceRole::Splitter);
            assert!((splitter.border.a - 0.85).abs() < 1e-4);
            assert_eq!(
                tokens.resolve_surface(SurfaceRole::Status).fill,
                theme.surface
            );
        }
    }

    #[test]
    fn the_corners_and_lines_of_the_roles_follow_the_skins_corner_as_c_works_them_out() {
        // A skin with a corner of 10 and a popup corner of 20: small 6.5 → 7 (round), medium 10, large 20, card 20 (>= 14).
        let pack =
            SkinPack::from_hidl("let skin = { corner_radius: 10, popup_radius: 20 };").unwrap();
        let tokens = Tokens::new(pack.apply_to_theme(&Theme::dark()));
        let shape = |role| tokens.resolve_surface_shape(role, 6.0);
        assert_eq!(shape(SurfaceRole::Control).radius, 7.0);
        assert_eq!(shape(SurfaceRole::Tab).radius, 7.0);
        assert_eq!(shape(SurfaceRole::ScrollThumb).radius, 7.0);
        assert_eq!(shape(SurfaceRole::Panel).radius, 10.0);
        assert_eq!(shape(SurfaceRole::Tooltip).radius, 10.0);
        assert_eq!(shape(SurfaceRole::Menu).radius, 20.0);
        assert_eq!(shape(SurfaceRole::Overlay).radius, 20.0);
        assert_eq!(shape(SurfaceRole::Card).radius, 20.0);
        assert_eq!(shape(SurfaceRole::Embedded).radius, 0.0);
        // Lines: none for what has none in C#, one for the rest.
        assert_eq!(shape(SurfaceRole::ScrollTrack).border_width, 0.0);
        assert_eq!(shape(SurfaceRole::PaneHeader).border_width, 0.0);
        assert_eq!(shape(SurfaceRole::Splitter).border_width, 1.0);
        assert_eq!(shape(SurfaceRole::Status).radius, 0.0);

        // A square skin is square all through, a card too.
        let square = Tokens::new(
            SkinPack::from_hidl("let skin = { corner_radius: 0 };")
                .unwrap()
                .apply_to_theme(&Theme::dark()),
        );
        for role in SurfaceRole::ALL {
            assert_eq!(
                square.resolve_surface_shape(role, 6.0).radius,
                0.0,
                "{role:?}"
            );
        }
        // A theme that says nothing has the corner the control has of its own, a card at least 14.
        let plain = Tokens::new(Theme::dark());
        assert_eq!(
            plain.resolve_surface_shape(SurfaceRole::Panel, 8.0).radius,
            8.0
        );
        assert_eq!(
            plain.resolve_surface_shape(SurfaceRole::Card, 8.0).radius,
            16.0
        );
    }
}

// ---- the colours a theme has no field for, and a whole frame ------------------------------------------------------

mod frames {
    use super::*;
    use glam::Vec2;
    use horizon_core::Rect;
    use horizon_graphics::{Canvas, Font};
    use horizon_input::InputState;
    use horizon_ui::dialogs::DialogChoice;
    use horizon_ui::layout_script::{LayoutSource, RuntimeOwner, ScriptedScreens, SharedOwner};
    use horizon_ui::theme::{SurfaceRole, ThemeColors, Tokens};
    use std::cell::RefCell;
    use std::rc::Rc;

    fn close(a: Color, b: Color) -> bool {
        (a.r - b.r).abs() < 1e-4
            && (a.g - b.g).abs() < 1e-4
            && (a.b - b.b).abs() < 1e-4
            && (a.a - b.a).abs() < 1e-4
    }

    fn files() -> Files {
        Files(
            [
                ("skin/skin.hor", asset!("Horizon/Assets/uix/flat/skin.hor")),
                (
                    "skin/themes/light.hor",
                    asset!("Horizon/Assets/uix/flat/themes/light.hor"),
                ),
                (
                    "skin/themes/graphite.hor",
                    asset!("Horizon/Assets/uix/flat/themes/graphite.hor"),
                ),
            ]
            .into_iter()
            .collect(),
        )
    }

    fn pack(theme: &str) -> SkinPack {
        SkinPack::load_themed("skin/skin.hor", &files(), Some(theme))
            .unwrap_or_else(|e| panic!("{e:?}"))
    }

    #[test]
    fn a_skin_hands_the_colours_the_theme_has_no_field_for_to_the_widgets_that_ask() {
        for name in ["light", "graphite"] {
            let pack = pack(name);
            let base = Theme::dark();
            let theme = pack.apply_to_theme(&base);
            let palette = pack.palette(&base);
            assert!(close(theme.link(), palette.link), "{name} link");
            assert!(close(theme.warning(), palette.warning), "{name} warning");
            assert!(close(theme.info(), palette.info), "{name} info");
            assert!(close(theme.control_text(), palette.control_text), "{name}");
            assert!(close(theme.bar_text(), palette.bar_text), "{name}");
            assert!(close(theme.text_shadow(), palette.text_shadow), "{name}");
            assert!(close(theme.highlight(), palette.highlight), "{name}");
            assert!(
                close(theme.disabled_tint(), palette.disabled_tint),
                "{name}"
            );
            assert!(close(theme.icon_label(), palette.icon_label), "{name}");
            assert!(close(theme.track(), palette.track), "{name}");
            assert_ne!(theme.fingerprint(), base.fingerprint(), "{name}");
        }
        // The light theme writes its own ink for a control and a paler disabled veil than the skin does.
        let light = pack("light").apply_to_theme(&Theme::dark());
        assert!(close(
            light.control_text(),
            Color::rgba(0.1, 0.12, 0.17, 1.0)
        ));
        assert!(close(
            light.disabled_tint(),
            Color::rgba(1.0, 1.0, 1.0, 0.42)
        ));
        assert!(close(light.track(), Color::rgba(0.8, 0.82, 0.86, 1.0)));
    }

    #[test]
    fn a_skin_that_writes_no_colours_leaves_the_theme_as_it_was() {
        let files = Files(
            [("skin/skin.hor", r#"let skin = { title: "Empty" };"#)]
                .into_iter()
                .collect(),
        );
        let pack = SkinPack::load("skin/skin.hor", &files).unwrap();
        let plain = Theme::dark();
        let applied = pack.apply_to_theme(&plain);
        assert_eq!(applied.metrics.colors, ThemeColors::NONE);
        assert_eq!(plain.metrics.colors, ThemeColors::NONE);
        assert!(close(applied.warning(), plain.warning()));
        assert!(close(applied.link(), plain.link()));
        assert!(close(applied.info(), plain.info()));
        assert!(close(applied.control_text(), plain.text));
        assert!(close(applied.highlight(), plain.highlight()));
    }

    #[test]
    fn what_a_person_chose_over_the_skin_is_what_its_colours_are_made_of() {
        let red = Color::rgba(0.9, 0.1, 0.1, 1.0);
        let mut pack = pack("light");
        pack.overrides.accent = Some(red);
        let theme = pack.apply_to_theme(&Theme::dark());
        assert!(close(theme.accent, red));
        // The light theme leaves the highlight to the accent, so it follows the choice, and so does a link.
        assert!(close(theme.highlight(), red.with_alpha(0.9)));
        assert!(!close(theme.link(), pack_link("light")));
    }

    fn pack_link(name: &str) -> Color {
        pack(name).apply_to_theme(&Theme::dark()).link()
    }

    #[test]
    fn a_raised_surface_of_a_skin_and_an_overlay_have_the_alpha_and_the_edge_c_gives_them() {
        let dark = pack("graphite").apply_to_theme(&Theme::dark());
        let light = pack("light").apply_to_theme(&Theme::dark());
        assert!(dark.is_dark());
        assert!(!light.is_dark());

        let raised = Tokens::new(dark).resolve_surface(SurfaceRole::Raised);
        assert!(raised.fill.a >= 0.94);
        assert!(close(
            raised.fill.with_alpha(1.0),
            dark.elevated.with_alpha(1.0)
        ));
        assert!(close(raised.border, dark.border));
        let overlay = Tokens::new(dark).resolve_surface(SurfaceRole::Overlay);
        assert!(close(overlay.fill, dark.elevated.with_alpha(1.0)));
        assert!(close(overlay.border, dark.line()));

        let raised = Tokens::new(light).resolve_surface(SurfaceRole::Raised);
        assert!(raised.fill.a >= 0.96);
        let overlay = Tokens::new(light).resolve_surface(SurfaceRole::Overlay);
        assert!(close(overlay.fill, light.elevated.with_alpha(1.0)));
        assert!(close(overlay.border, light.line()));

        // A theme no skin dressed keeps the fill and the edge it always had.
        let plain = Theme::dark();
        let raised = Tokens::new(plain).resolve_surface(SurfaceRole::Raised);
        assert!(close(raised.fill, plain.elevated));
        assert!(close(raised.border, plain.border));
    }

    #[test]
    fn a_caption_is_the_size_of_the_font_of_the_skin_the_ui_has_when_the_layout_loads() {
        const CAPTIONS: &str = r#"
let body = compositor.label({ text: "Body" });
let caption = compositor.label({ text: "Total Liquid Balance", dim: true, text_scale: 0.13 });
let small = compositor.label({ text: "WINDOW BACKDROP", dim: true, text_scale: 0.12 });
"#;
        // Fixed known Inter TTF metrics (head.unitsPerEm=2048, hhea ascent=1984, descent=-494, lineGap=0):
        // C# stbtt_ScaleForPixelHeight defines skin font.size=96 as ascent - descent, whereas fontdue/rustybuzz
        // interpret Label.size as pixels per em. Expected em = (96 * scale) * (2048 / 2478); expected line height
        // on the loaded Inter face is the exact authored 96 * scale.
        const INTER_UPEM: f32 = 2048.0;
        const INTER_ASC_DESC: f32 = 1984.0 + 494.0;
        let size = |ui: &Ui, layout: &ScriptedLayout, name: &str| {
            read::<Label>(ui, layout.get(name).unwrap()).unwrap().size
        };
        let mut ui = Ui::new();
        ui.font = Font::inter();
        let face_ratio = ui.font.ascent(1.0) + ui.font.descent(1.0);
        assert!(
            (face_ratio - INTER_ASC_DESC / INTER_UPEM).abs() < 1e-4,
            "loaded face ratio {face_ratio} != Inter {INTER_ASC_DESC}/{INTER_UPEM}"
        );
        ui.set_skin(Some(pack("graphite")));
        let layout = scripted(&mut ui, CAPTIONS);
        let usual = pack("graphite").apply_to_theme(&Theme::dark()).metrics;
        let body = usual.body_scale.expect("the scale of the skin");
        for (name, scale) in [("body", body), ("caption", 0.13), ("small", 0.12)] {
            let px = size(&ui, &layout, name);
            let expected_em = (96.0 * scale) * (INTER_UPEM / INTER_ASC_DESC);
            assert!(
                (px - expected_em).abs() < 1e-3,
                "{name}: rendered em {px} != {expected_em}"
            );
            let line_h = ui.font.line_height(px);
            assert!(
                (line_h - 96.0 * scale).abs() < 1e-3,
                "{name}: line height {line_h} != authored {}",
                96.0 * scale
            );
        }
        assert!(size(&ui, &layout, "caption") < size(&ui, &layout, "body"));
        assert!(size(&ui, &layout, "small") < size(&ui, &layout, "caption"));
        // With no skin on the UI, default body stays at the widget default and explicit scale uses the 0.4 pixel-skin ratio.
        let mut bare = Ui::new();
        let bare_base = Label::new("").size;
        let layout = scripted(&mut bare, CAPTIONS);
        assert!((size(&bare, &layout, "body") - bare_base).abs() < 1e-3);
        assert!((size(&bare, &layout, "caption") - bare_base * 0.13 / 0.4).abs() < 1e-3);
        assert!(size(&bare, &layout, "caption") < 6.0);
    }

    type Said = Rc<RefCell<Vec<String>>>;

    const SCREEN: &str = r#"
let title = compositor.label({ text: "Report" });
let mark = compositor.symbol({ icon: "info" });
let go = compositor.button({ label: "Go", on_pressed: func() { title.text = "went"; } });
let fail = compositor.button({ label: "Fail", on_pressed: func() {
    title.text = "temporary";
    let boom = compositor.label({ intro: "invalid" });
} });
"#;

    const BODY: &str = r#"
let note = compositor.label({ text: "inside" });
let again = compositor.button({ label: "Again", on_pressed: func() { note.text = "again"; } });
"#;

    fn frame(ui: &mut Ui, screens: &ScriptedScreens<u8>) -> usize {
        let viewport = Rect::new(0.0, 0.0, 640.0, 480.0);
        ui.update(&InputState::default(), viewport, 1.0 / 60.0);
        screens.place_dialogs(ui, &Font::mono());
        ui.update(&InputState::default(), viewport, 1.0 / 60.0);
        let mut canvas = Canvas::new();
        ui.draw(&mut canvas, 1.0);
        canvas.len()
    }

    #[test]
    fn a_screen_with_a_dialog_and_a_failed_action_draws_in_a_light_skin_and_a_dark_one() {
        for name in ["light", "graphite"] {
            let mut ui = Ui::new();
            ui.font = Font::mono();
            ui.set_skin(Some(pack(name)));
            let problems: Said = Rc::default();
            let failures: Said = Rc::default();
            let (p, f) = (problems.clone(), failures.clone());
            let mut screens = ScriptedScreens::<u8>::new(
                move |text| p.borrow_mut().push(text),
                move |owner| f.borrow_mut().push(owner.to_owned()),
            );
            let owner: SharedOwner = Rc::new(RefCell::new(RuntimeOwner::new("frame")));
            let mut layout = scripted(&mut ui, SCREEN);
            let bare = frame(&mut ui, &screens);
            assert!(bare > 0, "{name}: the screen draws something");

            let dialog = screens
                .make_dialog(
                    &mut ui,
                    &owner,
                    "Heading",
                    "Message",
                    vec![DialogChoice::new("Close")],
                    LayoutSource::new(BODY, "dialog.hor"),
                    Vec2::new(240.0, 80.0),
                )
                .expect("the body builds");
            let with_dialog = frame(&mut ui, &screens);
            assert!(with_dialog > bare, "{name}: the dialog adds to the frame");

            // The action that works changes the screen, the one that fails is put back and only said.
            let (go, fail) = (layout.get("go").unwrap(), layout.get("fail").unwrap());
            let _ = layout.dispatch(&mut ui, [(go, Action::Pressed)]);
            assert_eq!(text(&ui, &layout, "title"), "went");
            let _ = layout.dispatch(&mut ui, [(fail, Action::Pressed)]);
            assert_eq!(text(&ui, &layout, "title"), "went", "{name}");
            let after_error = frame(&mut ui, &screens);
            assert!(after_error > bare, "{name}: still drawing after the error");

            let _ = screens.dispatch(
                &mut ui,
                [(dialog, Action::Custom("dialog.closed".to_owned()))],
            );
            assert_eq!(screens.dialogs().count(), 0);
            let closed = frame(&mut ui, &screens);
            assert!(closed < with_dialog, "{name}: closing takes the dialog off");
            assert!(ui.theme.metrics.colors != ThemeColors::NONE, "{name}");
        }
    }
}

mod groups {
    use super::*;
    use horizon_core::Origin;
    use horizon_ui::containers::Group;

    #[test]
    fn a_script_group_is_a_group_and_keeps_its_anchor_and_pivot() {
        let mut ui = Ui::new();
        let layout = scripted(
            &mut ui,
            r#"
let hud = compositor.group({ anchor: "top_left", pos: vec(40, -40) });
let tilted = compositor.group({ anchor: "top_left", pivot: "center" });
let middle = compositor.group({});
"#,
        );
        for name in ["hud", "tilted", "middle"] {
            assert!(
                ui.get::<Group>(layout.get(name).unwrap()).is_some(),
                "{name} is a Group"
            );
        }
        let hud = ui.style(layout.get("hud").unwrap()).unwrap();
        assert_eq!(hud.anchor, Origin::TopLeft);
        assert_eq!(hud.pivot, None, "no pivot is the anchor");
        // The compositor is y up, the layout y down.
        assert_eq!((hud.position.x, hud.position.y), (40.0, 40.0));
        let tilted = ui.style(layout.get("tilted").unwrap()).unwrap();
        assert_eq!(tilted.anchor, Origin::TopLeft);
        assert_eq!(tilted.pivot, Some(Origin::Center));
        let middle = ui.style(layout.get("middle").unwrap()).unwrap();
        assert_eq!(middle.anchor, Origin::Center);
        assert_eq!(middle.pivot, None);
    }
}
