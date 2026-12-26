//! Reference and regression tests for skin color propagation, theme precedence, contrast
//! resolution, and C# `UIPalette` / `UISkinTokens` semantics (`acrylic_dark`, `acrylic_light`,
//! `aero_utility`, `horizon`, `graphite`, `light`).

use std::collections::BTreeMap;

use horizon_core::{Color, Rect};
use horizon_graphics::Canvas;
use horizon_input::InputState;
use horizon_ui::controls::Button;
use horizon_ui::display::Readout;
use horizon_ui::panels::{Collapsible, StatusBar};
use horizon_ui::skin::palette::{self, Palette, READS, contrast, luminance};
use horizon_ui::skin::{AssetResolver, SkinPack};
use horizon_ui::theme::{
    QUIET_CONTRAST, SurfaceRole, TextRole, Theme, Tokens, authored_height_to_em,
    authored_height_to_em_with_ratio, contrast_ratio, font_height_ratio, opaque_over_black,
    towards,
};
use horizon_ui::{Paint, Ui, Widget};

const FLAT_SKIN: &str = include_str!("../../../../../Horizon/Assets/uix/flat/skin.hor");
const HORIZON_HOR: &str = include_str!("../../../../../Horizon/Assets/uix/flat/themes/horizon.hor");
const GRAPHITE_HOR: &str = include_str!("../../../../../Horizon/Assets/uix/flat/themes/graphite.hor");
const LIGHT_HOR: &str = include_str!("../../../../../Horizon/Assets/uix/flat/themes/light.hor");
const ACRYLIC_DARK_HOR: &str =
    include_str!("../../../../../samples/AcrylicBank/Assets/uix/flat/themes/acrylic_dark.hor");
const ACRYLIC_LIGHT_HOR: &str =
    include_str!("../../../../../samples/AcrylicBank/Assets/uix/flat/themes/acrylic_light.hor");
const AERO_UTILITY_HOR: &str =
    include_str!("../../../../../samples/SystemMonitor/Assets/uix/flat/themes/aero_utility.hor");

struct FlatFiles;

const FLAT_FILES: &[(&str, &str)] = &[
    ("flat/skin.hor", FLAT_SKIN),
    ("flat/themes/horizon.hor", HORIZON_HOR),
    ("flat/themes/graphite.hor", GRAPHITE_HOR),
    ("flat/themes/light.hor", LIGHT_HOR),
    ("flat/themes/acrylic_dark.hor", ACRYLIC_DARK_HOR),
    ("flat/themes/acrylic_light.hor", ACRYLIC_LIGHT_HOR),
    ("flat/themes/aero_utility.hor", AERO_UTILITY_HOR),
];

impl AssetResolver for FlatFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        FLAT_FILES
            .iter()
            .find(|(k, _)| *k == path)
            .map(|(_, v)| v.as_bytes().to_vec())
    }

    fn list(&self, directory: &str, extension: &str) -> Vec<String> {
        let prefix = format!("{directory}/");
        FLAT_FILES
            .iter()
            .filter_map(|(k, _)| k.strip_prefix(prefix.as_str()))
            .filter(|name| !name.contains('/') && name.ends_with(extension))
            .map(str::to_owned)
            .collect()
    }
}

fn load_flat(theme: &str) -> SkinPack {
    SkinPack::load_themed("flat/skin.hor", &FlatFiles, Some(theme))
        .unwrap_or_else(|e| panic!("flat/{theme}: {e}"))
}

fn close(a: Color, b: Color, eps: f32) -> bool {
    (a.r - b.r).abs() <= eps
        && (a.g - b.g).abs() <= eps
        && (a.b - b.b).abs() <= eps
        && (a.a - b.a).abs() <= eps
}

#[test]
fn aero_utility_preserves_dark_navy_text_and_muted_ink_on_light_cards() {
    let skin = load_flat("aero_utility");
    let flat_base = SkinPack::from_hidl(FLAT_SKIN).unwrap().resolve_theme();
    let standalone = SkinPack::from_hidl(&format!("{AERO_UTILITY_HOR}\nlet skin = theme;"))
        .unwrap()
        .apply_to_theme(&flat_base);

    let mut ui = Ui::new();
    ui.set_skin(Some(skin.clone()));
    ui.set_theme(standalone);
    let t = ui.theme;

    let palette = skin.palette(&flat_base);
    eprintln!(
        "aero_utility: tokens.colors[dim_text_color]={:?} text_color={:?} surface={:?} panel_color={:?}",
        skin.tokens.colors.get("dim_text_color"),
        skin.tokens.colors.get("text_color"),
        skin.tokens.colors.get("surface"),
        skin.tokens.colors.get("panel_color"),
    );
    eprintln!(
        "aero_utility: standalone text={:?} muted={:?} surface={:?} elevated={:?} border={:?}",
        standalone.text,
        standalone.muted,
        standalone.surface,
        standalone.elevated,
        standalone.border,
    );
    eprintln!(
        "aero_utility: ui.theme text={:?} muted={:?} readable_muted={:?} surface={:?} elevated={:?} border={:?} control_text={:?}",
        t.text,
        t.muted,
        t.readable_muted(),
        t.surface,
        t.elevated,
        t.border,
        t.control_text(),
    );
    eprintln!(
        "aero_utility: palette.dim_text={:?} palette.text={:?} palette.control_text={:?} palette.panel={:?} palette.control={:?}",
        palette.dim_text, palette.text, palette.control_text, palette.panel, palette.control,
    );

    assert!(t.is_light(), "aero_utility must be a light theme");
    assert!(
        close(t.text, Color::rgba(0.094, 0.137, 0.196, 1.0), 0.01),
        "text was {:?}",
        t.text
    );
    assert!(
        close(t.muted, Color::rgba(0.251, 0.337, 0.431, 1.0), 0.01),
        "muted was {:?}",
        t.muted
    );
    assert!(
        close(
            t.control_text(),
            Color::rgba(0.078, 0.125, 0.184, 1.0),
            0.01
        ),
        "control_text was {:?}",
        t.control_text()
    );
    assert!(
        contrast_ratio(t.text, Color::WHITE) >= READS,
        "text contrast on white card too low: {}",
        contrast_ratio(t.text, Color::WHITE)
    );
    assert!(
        contrast_ratio(t.readable_muted(), Color::WHITE) >= READS,
        "readable_muted contrast on white card too low: {}",
        contrast_ratio(t.readable_muted(), Color::WHITE)
    );
    // Surface styles parsed and retained on the SkinPack.
    assert!(!skin.metrics.surface_styles.is_empty());
    assert!(
        skin.metrics
            .surface_styles
            .has("button", horizon_ui::skin::SurfaceState::Normal)
    );
}

#[test]
fn acrylic_dark_system_accent_and_on_accent_match_csharp_palette_contract() {
    let skin = load_flat("acrylic_dark");
    let flat_base = SkinPack::from_hidl(FLAT_SKIN).unwrap().resolve_theme();
    let standalone = SkinPack::from_hidl(&format!("{ACRYLIC_DARK_HOR}\nlet skin = theme;"))
        .unwrap()
        .apply_to_theme(&flat_base);

    let mut ui = Ui::new();
    ui.set_skin(Some(skin.clone()));
    ui.set_theme(standalone);
    let t = ui.theme;

    eprintln!(
        "acrylic_dark: accent={:?} on_accent={:?} on_accent_for={:?} bar_text={:?} text={:?} surface={:?} elevated={:?} border={:?} hover={:?}",
        t.accent,
        t.on_accent,
        t.on_accent_for(),
        t.bar_text(),
        t.text,
        t.surface,
        t.elevated,
        t.border,
        t.hover,
    );
    eprintln!(
        "acrylic_dark: contrast(white, accent)={} contrast(panel, accent)={} contrast(on_accent, accent)={} contrast(on_accent_for, accent)={}",
        contrast_ratio(Color::WHITE, t.accent),
        contrast_ratio(opaque_over_black(t.surface), t.accent),
        contrast_ratio(t.on_accent, t.accent),
        contrast_ratio(t.on_accent_for(), t.accent),
    );
    eprintln!(
        "acrylic_dark: theme.control()={:?} vs elevated(palette.control)={:?}",
        t.control(),
        t.elevated,
    );

    assert!(t.is_dark());
    // System accent default is #007AFF.
    assert!(close(t.accent, Color::rgba(0.0, 0.478, 1.0, 1.0), 1e-3));
    // C# UIPalette.OnAccent compares bar_text (WHITE, ~4.02:1) vs text (~3.8:1),
    // and only falls back to panel (~3.9:1) if panel beats best. So C# picks WHITE.
    assert!(
        close(t.on_accent, Color::WHITE, 1e-3),
        "expected C# UIPalette.OnAccent WHITE on system blue, got {:?}",
        t.on_accent
    );
}

#[test]
fn surface_tokens_and_role_precedence_cover_states_and_overrides() {
    let skin = load_flat("acrylic_dark");
    let t = skin.resolve_theme();
    let tokens = Tokens::new(t);

    let normal = tokens.resolve_surface(SurfaceRole::Control);
    let hovered = tokens.resolve_surface(SurfaceRole::ControlHover);
    let disabled = tokens.resolve_surface(SurfaceRole::ControlDisabled);
    let status = tokens.resolve_surface(SurfaceRole::Status);

    assert!(
        disabled.fill.a < normal.fill.a,
        "disabled control must fade fill"
    );
    assert!(
        disabled.border.a < normal.border.a,
        "disabled control must fade border"
    );
    assert!(
        hovered.border.a >= normal.border.a,
        "hovered border should not weaken"
    );
    assert!(close(status.fill, t.surface, 1e-4));

    // A theme that writes surface/text/accent takes back derived keys from the skin,
    // while keeping explicit overrides written by the theme itself.
    let explicit_skin = SkinPack::from_hidl(
        r#"let skin = {
            surface: vec(0.1, 0.1, 0.1, 1.0),
            text_color: vec(0.9, 0.9, 0.9, 1.0),
            border_color: vec(1.0, 1.0, 1.0, 0.5),
            dim_text_color: vec(0.7, 0.7, 0.7, 1.0),
            themes: {
                recolored: {
                    surface: vec(0.95, 0.95, 0.95, 1.0),
                    text_color: vec(0.1, 0.1, 0.1, 1.0)
                },
                pinned: {
                    surface: vec(0.95, 0.95, 0.95, 1.0),
                    text_color: vec(0.1, 0.1, 0.1, 1.0),
                    dim_text_color: vec(0.25, 0.3, 0.35, 1.0)
                }
            }
        };"#,
    )
    .unwrap();
    let mut recolored = explicit_skin.clone();
    recolored.select_theme(Some("recolored")).unwrap();
    let rt = recolored.resolve_theme();
    assert!(rt.is_light());
    assert!(close(rt.border, Color::rgba(0.1, 0.1, 0.1, 0.12), 0.01));
    assert!(
        contrast_ratio(rt.muted, rt.surface) >= READS,
        "recolored derived dim_text must be readable on light surface"
    );

    let mut pinned = explicit_skin;
    pinned.select_theme(Some("pinned")).unwrap();
    let pt = pinned.resolve_theme();
    assert!(close(pt.muted, Color::rgba(0.25, 0.3, 0.35, 1.0), 0.01));
}

#[test]
fn palette_on_accent_matches_csharp_for_dark_mid_and_light_accents() {
    let base = Theme::dark();
    // Dark theme with white bar_text and bright orange accent: text/bar_text both fail 4.5, panel beats both.
    let mut orange: BTreeMap<String, Color> = BTreeMap::new();
    orange.insert("panel_color".into(), Color::rgba(0.08, 0.09, 0.12, 1.0));
    orange.insert("text_color".into(), Color::rgba(0.92, 0.94, 0.97, 1.0));
    orange.insert("bar_text_color".into(), Color::WHITE);
    orange.insert("accent_color".into(), Color::rgba(1.0, 0.65, 0.2, 1.0));
    let p = Palette::from_colors(&base, &orange);
    let accent = Color::rgba(1.0, 0.65, 0.2, 1.0);
    assert!(
        contrast(p.panel, accent) > contrast(Color::WHITE, accent),
        "sanity: dark panel beats white on orange"
    );
    assert!(luminance(p.panel) < 0.05);
    let skin = SkinPack::from_hidl(
        r#"let skin = {
            panel_color: vec(0.08, 0.09, 0.12, 1.0),
            text_color: vec(0.92, 0.94, 0.97, 1.0),
            bar_text_color: vec(1.0, 1.0, 1.0, 1.0),
            accent_color: vec(1.0, 0.65, 0.2, 1.0)
        };"#,
    )
    .unwrap();
    let t = skin.resolve_theme();
    assert!(close(t.on_accent, Color::rgba(0.08, 0.09, 0.12, 1.0), 1e-3));

    // Malformed theme color values are ignored/rejected without corrupting palette derivation.
    assert!(
        SkinPack::from_hidl(r#"let skin = { themes: { bad: { surface: vec(0,0,0,1) }, } };"#)
            .is_ok()
    );
    assert!(palette::key_of("dim_text_color") == Some("dim_text_color"));
    assert!(palette::key_of("muted") == Some("dim_text_color"));
}

#[test]
fn base_skin_top_level_overrides_do_not_clobber_selected_theme_and_hex_colors_parse() {
    let skin = SkinPack::from_hidl(
        r##"let skin = {
            surface: vec(0.1, 0.1, 0.1, 1.0),
            text: vec(0.92, 0.94, 0.97, 1.0),
            border: vec(1.0, 1.0, 1.0, 0.5),
            muted: vec(0.7, 0.7, 0.7, 1.0),
            themes: {
                light_override: {
                    surface: vec(0.96, 0.97, 0.99, 1.0),
                    text_color: "#182332",
                    dim_text_color: "#40566e"
                }
            }
        };"##,
    )
    .unwrap();
    let mut themed = skin.clone();
    themed.select_theme(Some("light_override")).unwrap();
    let t = themed.resolve_theme();
    assert!(
        t.is_light(),
        "theme override must flip dark base skin to light"
    );
    assert!(close(t.surface, Color::rgba(0.96, 0.97, 0.99, 1.0), 1e-2));
    assert!(close(t.text, Color::rgb8(0x18, 0x23, 0x32), 1e-2));
    assert!(close(t.muted, Color::rgb8(0x40, 0x56, 0x6e), 1e-2));
    assert!(close(
        t.border,
        Color::rgb8(0x18, 0x23, 0x32).with_alpha(0.12),
        0.02
    ));
}

#[test]
fn explicit_on_accent_is_preserved_and_light_horizon_graphite_themes_resolve_cleanly() {
    let explicit = SkinPack::from_hidl(
        r#"let skin = {
            surface: vec(0.1, 0.12, 0.16, 1.0),
            text_color: vec(0.92, 0.94, 0.97, 1.0),
            accent_color: vec(0.0, 0.478, 1.0, 1.0),
            on_accent: vec(0.95, 0.98, 1.0, 1.0)
        };"#,
    )
    .unwrap()
    .resolve_theme();
    assert!(close(
        explicit.on_accent,
        Color::rgba(0.95, 0.98, 1.0, 1.0),
        1e-3
    ));

    for name in ["acrylic_light", "horizon", "graphite", "light"] {
        let pack = load_flat(name);
        let t = pack.resolve_theme();
        let expected_light = matches!(name, "acrylic_light" | "light");
        assert_eq!(t.is_light(), expected_light, "{name} polarity");
        assert!(
            contrast_ratio(t.text, t.surface) >= READS,
            "{name} text contrast on surface too low"
        );
    }
}

#[test]
fn translucent_light_mode_text_loses_contrast_under_linear_blending() {
    // Diagnostic check proving why sRGB-tuned alpha=0.62 text (Readout unit / derived dim_text)
    // washes out on a linear-space sRGB render target: alpha=0.62 of #182332 over white has
    // sRGB contrast > 4:1, but linear-blended contrast < 3:1.
    let ink = Color::rgba(0.094, 0.137, 0.196, 1.0);
    let bg = Color::WHITE;
    let a = 0.62f32;
    let srgb_blend = Color::rgba(
        ink.r * a + bg.r * (1.0 - a),
        ink.g * a + bg.g * (1.0 - a),
        ink.b * a + bg.b * (1.0 - a),
        1.0,
    );
    let lin_ink = ink.linear();
    let lin_bg = bg.linear();
    let lin_blend = Color::rgba(
        lin_ink.r * a + lin_bg.r * (1.0 - a),
        lin_ink.g * a + lin_bg.g * (1.0 - a),
        lin_ink.b * a + lin_bg.b * (1.0 - a),
        1.0,
    );
    let lin_lum = 0.2126 * lin_blend.r + 0.7152 * lin_blend.g + 0.0722 * lin_blend.b;
    let lin_contrast = (1.05) / (lin_lum + 0.05);
    assert!(contrast_ratio(srgb_blend, bg) > 4.0);
    assert!(
        lin_contrast < 3.0,
        "expected linear contrast < 3.0, got {lin_contrast}"
    );
}

#[derive(Debug, Clone, Copy)]
struct RecordedQuad {
    uv: [f32; 4],
    start: Color,
    style: [f32; 4],
}

impl RecordedQuad {
    fn is_glyph(&self) -> bool {
        self.uv.iter().any(|v| *v != 0.0)
    }
    fn is_border(&self) -> bool {
        !self.is_glyph() && self.style[1] > 0.0
    }
    fn is_fill(&self) -> bool {
        !self.is_glyph() && self.style[1] == 0.0
    }
}

fn parse_array4(s: &str, key: &str) -> Option<[f32; 4]> {
    let idx = s.find(key)?;
    let rest = &s[idx + key.len()..];
    let end = rest.find(']')?;
    let mut vals = rest[..end].split(',').map(|p| p.trim().parse::<f32>().ok());
    Some([vals.next()??, vals.next()??, vals.next()??, vals.next()??])
}

fn paint_quads<W: Widget>(
    widget: &mut W,
    theme: &Theme,
    bounds: Rect,
    hovered: bool,
    pressed: bool,
    enabled: bool,
) -> Vec<RecordedQuad> {
    let font = horizon_graphics::Font::default();
    widget.theme_changed(theme);
    let mut canvas = Canvas::new();
    {
        let mut ctx = Paint {
            canvas: &mut canvas,
            font: &font,
            theme,
            bounds,
            viewport: bounds,
            scale: 1.0,
            focused: false,
            hovered,
            pressed,
            enabled,
        };
        widget.paint(&mut ctx);
    }
    let snaps = Canvas::render_snapshots([&canvas]);
    snaps[0]
        .iter()
        .filter(|line| line.starts_with("quads Quad "))
        .filter_map(|line| {
            let uv = parse_array4(line, "uv: [")?;
            let start = parse_array4(line, "start: [")?;
            let style = parse_array4(line, "style: [")?;
            Some(RecordedQuad {
                uv,
                start: Color::rgba(start[0], start[1], start[2], start[3]),
                style,
            })
        })
        .collect()
}

#[test]
fn theme_text_size_uses_measured_font_height_ratio_and_keeps_bare_bitmap_semantics() {
    let mut ui = Ui::new();
    let ratio =
        font_height_ratio(&ui.font).expect("default font must report positive ascent+descent");
    assert!(ratio > 0.0 && ratio.is_finite());

    let em = authored_height_to_em(96.0 * 0.15, &ui.font);
    assert!((em - (96.0 * 0.15) / ratio).abs() < 1e-5);
    assert!((ui.font.line_height(em) - 96.0 * 0.15).abs() < 1e-2);
    // Fallback returns pixel height unchanged when ratio is missing or invalid.
    assert_eq!(authored_height_to_em_with_ratio(14.4, None), 14.4);
    assert_eq!(authored_height_to_em_with_ratio(14.4, Some(0.0)), 14.4);
    assert_eq!(authored_height_to_em_with_ratio(14.4, Some(f32::NAN)), 14.4);

    // Bare theme without skin metrics keeps base size.
    assert_eq!(Theme::dark().text_size(14.0, TextRole::Body), 14.0);

    // Bitmap/pixel skin (text_scale set, font_size None) scales relative to DEFAULT_TEXT_SCALE (0.4).
    let bitmap_skin = SkinPack::from_hidl(
        r#"let skin = {
            text_scale: 0.8
        };"#,
    )
    .unwrap();
    let bt = bitmap_skin.apply_to_theme(&Theme::dark());
    assert_eq!(bt.metrics.font_size, None);
    assert!((bt.text_size(14.0, TextRole::Body) - 28.0).abs() < 1e-4);

    // Scaled TTF skin: Ui refresh populates metrics.font_height_ratio from ui.font.
    let flat = load_flat("aero_utility");
    ui.set_skin(Some(flat));
    ui.update(
        &InputState::default(),
        Rect::new(0.0, 0.0, 800.0, 600.0),
        1.0 / 60.0,
    );
    assert_eq!(ui.theme.metrics.font_height_ratio, Some(ratio));
    let body_px = ui.theme.text_size(14.0, TextRole::Body);
    let expected_scale = ui.theme.metrics.body_scale.unwrap();
    let expected_size = ui.theme.metrics.font_size.unwrap();
    let expected_em = (expected_size * expected_scale) / ratio;
    assert!(
        (body_px - expected_em).abs() < 1e-4,
        "expected {expected_em}, got {body_px}"
    );
    assert!((ui.theme.text_size_for(&ui.font, 14.0, TextRole::Body) - expected_em).abs() < 1e-4);
}

#[test]
fn button_primary_acrylic_dark_emits_the_ink_that_reads_best() {
    let flat_base = SkinPack::from_hidl(FLAT_SKIN).unwrap().resolve_theme();
    let acrylic = SkinPack::from_hidl(&format!("{ACRYLIC_DARK_HOR}\nlet skin = theme;"))
        .unwrap()
        .apply_to_theme(&flat_base);

    assert!(close(acrylic.on_accent, Color::WHITE, 1e-3));
    assert!(
        close(acrylic.on_accent_for(), Color::WHITE, 1e-3),
        "skinned on_accent_for must match C# UIPalette.OnAccent WHITE, got {:?}",
        acrylic.on_accent_for()
    );

    let mut btn = Button::new("Send Transfer");
    btn.primary = true;
    let quads = paint_quads(
        &mut btn,
        &acrylic,
        Rect::new(0.0, 0.0, 160.0, 36.0),
        false,
        false,
        true,
    );
    let glyphs: Vec<_> = quads.iter().filter(|q| q.is_glyph()).collect();
    assert!(!glyphs.is_empty(), "primary button must emit text glyphs");
    assert!(
        glyphs.iter().all(|q| close(q.start, Color::WHITE, 1e-3)),
        "expected WHITE glyphs on acrylic_dark #007AFF button, got {:?}",
        glyphs[0].start
    );

    // An ink of its own that reads a little worse than the white of the skin's bar gives way to it.
    let mut custom = acrylic;
    custom.on_accent = Color::rgba(0.95, 0.98, 1.0, 1.0);
    let quads = paint_quads(
        &mut btn,
        &custom,
        Rect::new(0.0, 0.0, 160.0, 36.0),
        false,
        false,
        true,
    );
    let glyphs: Vec<_> = quads.iter().filter(|q| q.is_glyph()).collect();
    assert!(!glyphs.is_empty());
    assert!(close(glyphs[0].start, Color::WHITE, 1e-3));
}

#[test]
fn button_flat_idle_disabled_hovered_and_selected_states() {
    let theme = load_flat("acrylic_dark").resolve_theme();
    let bounds = Rect::new(0.0, 0.0, 140.0, 32.0);

    // Idle flat button: no background fill, no border, authored control_text ink.
    let mut btn = Button::new("Overview");
    assert!(!btn.flat());
    btn.set_flat(true);
    assert!(btn.flat());
    let idle = paint_quads(&mut btn, &theme, bounds, false, false, true);
    assert!(
        idle.iter().all(|q| q.is_glyph()),
        "idle flat button must have no body/border, got {idle:?}"
    );
    assert!(close(idle[0].start, theme.control_text(), 1e-3));

    // Disabled flat button: no body/border, quiet muted ink without double-fade.
    let disabled = paint_quads(&mut btn, &theme, bounds, false, false, false);
    assert!(
        disabled.iter().all(|q| q.is_glyph()),
        "disabled flat button must have no body/border"
    );
    assert!(
        contrast_ratio(
            horizon_ui::theme::composite(disabled[0].start, theme.surface),
            opaque_over_black(theme.surface)
        ) >= READS,
        "disabled flat label must remain readable: {:?}",
        disabled[0].start
    );

    // Hovered flat button: subtle hover fill, still no border. Without motion it is there at once.
    btn.set_animated(false);
    let hovered = paint_quads(&mut btn, &theme, bounds, true, false, true);
    let h_fills: Vec<_> = hovered.iter().filter(|q| q.is_fill()).collect();
    let h_borders: Vec<_> = hovered.iter().filter(|q| q.is_border()).collect();
    assert_eq!(h_fills.len(), 1);
    assert!(
        h_borders.is_empty(),
        "hovered neutral flat button must not draw border"
    );
    assert!(close(h_fills[0].start, theme.hover, 1e-3));

    // Selected flat button: accent tint fill (0.18) + rim (0.45), no hover fill stacked.
    btn.set_selected(true);
    let selected = paint_quads(&mut btn, &theme, bounds, false, false, true);
    let s_fills: Vec<_> = selected.iter().filter(|q| q.is_fill()).collect();
    let s_borders: Vec<_> = selected.iter().filter(|q| q.is_border()).collect();
    assert_eq!(s_fills.len(), 1);
    assert_eq!(s_borders.len(), 1);
    assert!(close(s_fills[0].start, theme.accent.with_alpha(0.18), 1e-3));
    assert!(close(
        s_borders[0].start,
        theme.accent.with_alpha(0.45),
        1e-3
    ));
    assert!(
        !s_fills
            .iter()
            .any(|q| close(q.start, theme.accent.with_alpha(0.26), 1e-3))
    );

    // Selected and pointer-hovered flat button: switches to 0.26 fill + 0.45 rim.
    let sel_hov = paint_quads(&mut btn, &theme, bounds, true, false, true);
    let sh_fills: Vec<_> = sel_hov.iter().filter(|q| q.is_fill()).collect();
    let sh_borders: Vec<_> = sel_hov.iter().filter(|q| q.is_border()).collect();
    assert_eq!(sh_fills.len(), 1);
    assert_eq!(sh_borders.len(), 1);
    assert!(close(
        sh_fills[0].start,
        theme.accent.with_alpha(0.26),
        1e-3
    ));
    assert!(close(
        sh_borders[0].start,
        theme.accent.with_alpha(0.45),
        1e-3
    ));
}

#[test]
fn button_normal_uses_authored_control_color_and_muted_border_alpha() {
    let flat_base = SkinPack::from_hidl(FLAT_SKIN).unwrap().resolve_theme();
    let acrylic = SkinPack::from_hidl(&format!("{ACRYLIC_DARK_HOR}\nlet skin = theme;"))
        .unwrap()
        .apply_to_theme(&flat_base);
    let aero = SkinPack::from_hidl(&format!("{AERO_UTILITY_HOR}\nlet skin = theme;"))
        .unwrap()
        .apply_to_theme(&flat_base);

    assert!(close(acrylic.control(), acrylic.elevated, 1e-4));
    assert!(close(aero.control(), aero.elevated, 1e-4));

    let mut btn = Button::new("Clear History");
    let bounds = Rect::new(0.0, 0.0, 120.0, 32.0);
    let enabled = paint_quads(&mut btn, &aero, bounds, false, false, true);
    let e_fill = enabled.iter().find(|q| q.is_fill()).unwrap();
    let e_border = enabled.iter().find(|q| q.is_border()).unwrap();
    let e_glyph = enabled.iter().find(|q| q.is_glyph()).unwrap();
    assert!(close(e_fill.start, aero.elevated, 1e-3));
    assert!(
        close(
            e_border.start,
            aero.border.with_alpha(aero.border.a * 0.5),
            1e-3
        ),
        "expected half border alpha, got {:?}",
        e_border.start
    );
    assert!(close(e_glyph.start, aero.control_text(), 1e-3));

    let disabled = paint_quads(&mut btn, &aero, bounds, false, false, false);
    let d_fill = disabled.iter().find(|q| q.is_fill()).unwrap();
    let d_border = disabled.iter().find(|q| q.is_border()).unwrap();
    assert!(close(
        d_fill.start,
        aero.elevated.with_alpha(aero.elevated.a * 0.7),
        1e-3
    ));
    assert!(close(
        d_border.start,
        aero.border.with_alpha(aero.border.a * 0.35),
        1e-3
    ));
}

#[test]
fn readout_and_status_bar_emit_srgb_preblended_readable_ink_on_aero_utility() {
    let flat_base = SkinPack::from_hidl(FLAT_SKIN).unwrap().resolve_theme();
    let aero = SkinPack::from_hidl(&format!("{AERO_UTILITY_HOR}\nlet skin = theme;"))
        .unwrap()
        .apply_to_theme(&flat_base);

    let mut readout = Readout::new("1.49", "ms");
    let r_quads = paint_quads(
        &mut readout,
        &aero,
        Rect::new(0.0, 0.0, 120.0, 32.0),
        false,
        false,
        true,
    );
    let expected_unit = towards(
        aero.surface.with_alpha(1.0),
        aero.text.with_alpha(1.0),
        0.62,
    )
    .with_alpha(aero.text.a);
    let unit_glyphs: Vec<_> = r_quads
        .iter()
        .filter(|q| q.is_glyph() && !close(q.start, aero.text, 1e-3))
        .collect();
    assert!(!unit_glyphs.is_empty(), "readout unit glyphs expected");
    assert!(
        close(unit_glyphs[0].start, expected_unit, 1e-3),
        "expected opaque sRGB pre-blended unit {expected_unit:?}, got {:?}",
        unit_glyphs[0].start
    );
    assert!((unit_glyphs[0].start.a - 1.0).abs() < 1e-4);
    assert!(
        contrast_ratio(unit_glyphs[0].start, Color::WHITE) >= READS,
        "readout unit on white card must meet 4.5:1, got {}",
        contrast_ratio(unit_glyphs[0].start, Color::WHITE)
    );

    // Explicit unit_color override is honored verbatim.
    let explicit = Color::rgba(0.2, 0.3, 0.4, 0.85);
    readout.unit_color = Some(explicit);
    let r_override = paint_quads(
        &mut readout,
        &aero,
        Rect::new(0.0, 0.0, 120.0, 32.0),
        false,
        false,
        true,
    );
    assert!(
        r_override
            .iter()
            .any(|q| q.is_glyph() && close(q.start, explicit, 1e-3))
    );

    // StatusBar default text is opaque sRGB pre-blended at TEXT_SHARE (0.78).
    let mut bar = StatusBar::new();
    bar.add("Backdrop: None (Off)", false);
    let s_quads = paint_quads(
        &mut bar,
        &aero,
        Rect::new(0.0, 0.0, 400.0, 24.0),
        false,
        false,
        true,
    );
    let s_glyph = s_quads
        .iter()
        .find(|q| q.is_glyph())
        .expect("status bar glyph expected");
    let expected_status = towards(
        aero.surface.with_alpha(1.0),
        aero.text.with_alpha(1.0),
        0.78,
    )
    .with_alpha(aero.text.a);
    assert!(
        close(s_glyph.start, expected_status, 1e-3),
        "expected status ink {expected_status:?}, got {:?}",
        s_glyph.start
    );
    assert!((s_glyph.start.a - 1.0).abs() < 1e-4);
    assert!(contrast_ratio(s_glyph.start, aero.surface) >= READS);

    // Explicit StatusBar::text_color override is honored verbatim.
    bar.text_color = Some(explicit);
    let s_override = paint_quads(
        &mut bar,
        &aero,
        Rect::new(0.0, 0.0, 400.0, 24.0),
        false,
        false,
        true,
    );
    assert!(
        s_override
            .iter()
            .any(|q| q.is_glyph() && close(q.start, explicit, 1e-3))
    );
}

#[test]
fn collapsible_and_readable_muted_emit_opaque_readable_ink_on_light_surface() {
    let mut low_muted = Theme::light();
    low_muted.muted = Color::rgba(0.6, 0.6, 0.6, 0.5);
    let rm = low_muted.readable_muted();
    assert!(
        (rm.a - 1.0).abs() < 1e-4,
        "readable_muted fallback must be opaque, got {rm:?}"
    );
    assert!(contrast_ratio(rm, opaque_over_black(low_muted.surface)) >= QUIET_CONTRAST);

    let flat_base = SkinPack::from_hidl(FLAT_SKIN).unwrap().resolve_theme();
    let aero = SkinPack::from_hidl(&format!("{AERO_UTILITY_HOR}\nlet skin = theme;"))
        .unwrap()
        .apply_to_theme(&flat_base);
    let mut section = Collapsible::new("Runtime Environment");
    let quads = paint_quads(
        &mut section,
        &aero,
        Rect::new(0.0, 0.0, 300.0, 100.0),
        false,
        false,
        true,
    );
    let glyph = quads
        .iter()
        .find(|q| q.is_glyph())
        .expect("collapsible title glyph expected");
    assert!(close(glyph.start, aero.readable_muted(), 1e-3));
    assert!(contrast_ratio(glyph.start, Color::WHITE) >= READS);

    let custom = Color::rgb8(10, 50, 90);
    section.title_color = Some(custom);
    let overridden = paint_quads(
        &mut section,
        &aero,
        Rect::new(0.0, 0.0, 300.0, 100.0),
        false,
        false,
        true,
    );
    assert!(
        overridden
            .iter()
            .any(|q| q.is_glyph() && close(q.start, custom, 1e-3))
    );
}
