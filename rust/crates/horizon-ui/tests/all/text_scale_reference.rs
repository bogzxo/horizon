//! Reference checks for C# `UIFont` / `DistanceFieldFont` `text_scale` parity in `layout_script.rs`.
//!
//! C# skins declare `font.size` via `stbtt_ScaleForPixelHeight(info, emSize) = emSize / (ascent - descent)`,
//! whereas `horizon_graphics::Font` (fontdue/rustybuzz) interprets `px` as pixels per em (`units_per_em`).
//! These tests verify that scripted layouts convert `font.size * text_scale` into em pixels matching C#
//! line height, baseline, glyph width, default vs explicit scales, wrapping/auto-sizing, and non-compounding
//! control sizing across shipped TrueType fonts and UI scales.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font, TextOptions};
use horizon_input::InputState;
use horizon_ui::choices::{Dropdown, ListBox, Table};
use horizon_ui::controls::{Button, Label, ProgressBar, TextBox, Toggle};
use horizon_ui::display::{Badge, Readout};
use horizon_ui::forms::FormPanel;
use horizon_ui::layout_script::{LayoutOptions, ScriptedLayout, read as read_scripted};
use horizon_ui::menus::MenuBar;
use horizon_ui::skin::{AssetResolver, Skin, SkinPack};
use horizon_ui::{Ui, Widget, WidgetId};

struct MemoryAssets {
    files: Vec<(String, String)>,
}

impl AssetResolver for MemoryAssets {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let want = path.replace('\\', "/");
        self.files
            .iter()
            .find(|(p, _)| p.replace('\\', "/") == want)
            .map(|(_, body)| body.as_bytes().to_vec())
    }
}

fn flat_pack(font_size: u32, default_scale: f32) -> SkinPack {
    let skin = format!(
        r#"let skin = {{
    title: "FlatTest",
    font: {{ dir: "Assets/fonts/inter/", file: "inter.ttf", size: {font_size} }},
    text_scale: {default_scale},
    text_sizes: {{ caption: 0.13, heading: 0.19, title: 0.24 }}
}};"#
    );
    let assets = MemoryAssets {
        files: vec![("skin/skin.hor".to_owned(), skin)],
    };
    SkinPack::load("skin/skin.hor", &assets).expect("load flat test skin")
}

fn bitmap_pack(default_scale: f32) -> SkinPack {
    let skin = format!(
        r#"let skin = {{
    title: "BitmapTest",
    font: {{ dir: "Assets/fonts/klaxon_mono/", file: "klaxon_mono.fnt" }},
    text_scale: {default_scale}
}};"#
    );
    let assets = MemoryAssets {
        files: vec![("skin/skin.hor".to_owned(), skin)],
    };
    SkinPack::load("skin/skin.hor", &assets).expect("load bitmap test skin")
}

fn read<T: Widget + 'static>(ui: &Ui, id: WidgetId) -> &T {
    read_scripted::<T>(ui, id).expect("expected widget type")
}

fn near(a: f32, b: f32, tol: f32) -> bool {
    (a - b).abs() <= tol
}

fn expected_em(font: &Font, skin_size: f32, text_scale: f32) -> f32 {
    (skin_size * text_scale) / (font.ascent(1.0) + font.descent(1.0))
}

#[test]
fn shipped_ttf_ascent_descent_ratios_match_csharp_stbtt_metrics() {
    // Verified directly from TTF head.unitsPerEm and hhea (ascent, descent, lineGap):
    //   inter.ttf:         upem=2048, asc=1984, desc=-494, gap=0 -> ad=2478
    //   cascadia_mono.ttf: upem=2048, asc=1900, desc=-480, gap=0 -> ad=2380
    //   hack.ttf:          upem=2048, asc=1901, desc=-483, gap=0 -> ad=2384
    let cases = [
        ("inter", Font::inter(), 2478.0 / 2048.0, 96.0, 0.13),
        (
            "cascadia_mono",
            Font::cascadia_mono(),
            2380.0 / 2048.0,
            55.0,
            0.40,
        ),
        ("hack", Font::mono(), 2384.0 / 2048.0, 96.0, 0.15),
    ];
    for (name, font, expected_ratio, skin_size, scale) in cases {
        let ratio = font.ascent(1.0) + font.descent(1.0);
        assert!(
            near(ratio, expected_ratio, 1e-4),
            "{name}: ascent+descent ratio {ratio} != {expected_ratio}"
        );
        let mut ui = Ui::new();
        ui.font = font.clone();
        ui.set_skin(Some(flat_pack(skin_size as u32, scale)));
        let layout = ScriptedLayout::load(
            &mut ui,
            &format!(r#"let lbl = compositor.label({{ text: "Sample", text_scale: {scale} }});"#),
            "metrics",
            LayoutOptions::default(),
        )
        .expect("load layout");
        let lbl = read::<Label>(&ui, layout.get("lbl").unwrap());
        let target_px_height = skin_size * scale;
        let em = expected_em(&font, skin_size, scale);
        assert!(
            near(lbl.size, em, 1e-3),
            "{name}: label.size={} expected em={}",
            lbl.size,
            em
        );
        assert!(
            near(font.line_height(lbl.size), target_px_height, 1e-3),
            "{name}: line_height={} expected {}",
            font.line_height(lbl.size),
            target_px_height
        );
        // C# DistanceFieldFont.Base = round(ascent * (EmSize / (ascent - descent))).
        let cs_base = (font.ascent(1.0) / ratio * skin_size).round() * scale;
        assert!(
            near(font.ascent(lbl.size), cs_base, 0.15),
            "{name}: baseline={} expected C# baseline≈{}",
            font.ascent(lbl.size),
            cs_base
        );
    }
}

#[test]
fn flat_skin_labels_match_csharp_sales_dashboard_arr_label_and_scales() {
    let mut ui = Ui::new();
    ui.font = Font::inter();
    ui.set_skin(Some(flat_pack(96, 0.15)));
    let layout = ScriptedLayout::load(
        &mut ui,
        r#"
let body = compositor.label({ text: "Body" });
let arr = compositor.label({ text: "Annual Recurring Revenue", dim: true, text_scale: 0.13 });
let small = compositor.label({ text: "Enterprise Direct (48%)", dim: true, text_scale: 0.12 });
let title = compositor.label({ text: "Monthly Bookings vs Target ($K)", bold: true, text_scale: 0.16 });
let readout = compositor.readout({ text: "$4.82M", unit: "ARR", text_scale: 0.24, unit_scale: 0.13 });
let badge = compositor.badge({ text: "+18.2% YoY", text_scale: 0.12 });
"#,
        "dashboard_scales",
        LayoutOptions::default(),
    )
    .expect("load dashboard scales");

    let f = &ui.font;
    for (name, scale) in [
        ("body", 0.15_f32),
        ("arr", 0.13),
        ("small", 0.12),
        ("title", 0.16),
    ] {
        let lbl = read::<Label>(&ui, layout.get(name).unwrap());
        let em = expected_em(f, 96.0, scale);
        assert!(
            near(lbl.size, em, 1e-3),
            "{name}: size={} expected em={}",
            lbl.size,
            em
        );
        assert!(
            near(f.line_height(lbl.size), 96.0 * scale, 1e-3),
            "{name}: line_height={} expected {}",
            f.line_height(lbl.size),
            96.0 * scale
        );
    }

    // Paired screenshot check from C# SalesDashboard (1440x900, flat skin, Inter, text_scale: 0.13):
    // Measured C# ink width of "Annual Recurring Revenue" is ~129 px (old Rust bug rendered ~156 px).
    let arr = read::<Label>(&ui, layout.get("arr").unwrap());
    let measured = f.layout_shared(arr.text(), arr.size, &TextOptions::default());
    assert!(
        near(measured.size.x, 129.75, 2.0),
        "ARR measured width={} expected ~129.75 px (C# screenshot ~129 px, old buggy Rust ~156 px)",
        measured.size.x
    );
    assert!(
        near(measured.size.y, 96.0 * 0.13, 0.1),
        "ARR measured height={} expected {}",
        measured.size.y,
        96.0 * 0.13
    );

    let ro = read::<Readout>(&ui, layout.get("readout").unwrap());
    assert!(near(ro.text_size, expected_em(f, 96.0, 0.24), 1e-3));
    assert!(near(ro.unit_size, expected_em(f, 96.0, 0.13), 1e-3));

    let badge = read::<Badge>(&ui, layout.get("badge").unwrap());
    assert!(near(badge.font_size, expected_em(f, 96.0, 0.12), 1e-3));
}

#[test]
fn skin_via_layout_options_and_fallbacks_preserve_default_contracts() {
    // 1. Flat skin passed only through LayoutOptions (not installed on Ui).
    let mut ui = Ui::new();
    ui.font = Font::inter();
    let empty = MemoryAssets { files: vec![] };
    let skin = Skin::from_pack(flat_pack(96, 0.15), &empty).expect("skin from pack");
    let opts = LayoutOptions {
        skin: Some(&skin),
        ..LayoutOptions::default()
    };
    let layout = ScriptedLayout::load(
        &mut ui,
        r#"
let def = compositor.label({ text: "Default" });
let cap = compositor.label({ text: "Caption", text_scale: 0.13 });
"#,
        "opt_skin",
        opts,
    )
    .expect("load opt_skin");
    assert!(near(
        read::<Label>(&ui, layout.get("def").unwrap()).size,
        expected_em(&ui.font, 96.0, 0.15),
        1e-3
    ));
    assert!(near(
        read::<Label>(&ui, layout.get("cap").unwrap()).size,
        expected_em(&ui.font, 96.0, 0.13),
        1e-3
    ));

    // 2. Bitmap skin (no font.size) retains pixel-skin ratio against 0.4.
    let mut bmp_ui = Ui::new();
    bmp_ui.font = Font::inter();
    bmp_ui.set_skin(Some(bitmap_pack(0.4)));
    let bmp_layout = ScriptedLayout::load(
        &mut bmp_ui,
        r#"
let def = compositor.label({ text: "Default" });
let doubled = compositor.label({ text: "Big", text_scale: 0.8 });
"#,
        "bmp",
        LayoutOptions::default(),
    )
    .expect("load bmp");
    let base = Label::new("").size;
    assert!(near(
        read::<Label>(&bmp_ui, bmp_layout.get("def").unwrap()).size,
        base,
        1e-3
    ));
    assert!(near(
        read::<Label>(&bmp_ui, bmp_layout.get("doubled").unwrap()).size,
        base * 2.0,
        1e-3
    ));

    // 3. Bare UI (no skin) retains widget default for omitted scale and 0.4 ratio for explicit scale.
    let mut bare = Ui::new();
    bare.font = Font::inter();
    let bare_layout = ScriptedLayout::load(
        &mut bare,
        r#"
let def = compositor.label({ text: "Default" });
let small = compositor.label({ text: "Small", text_scale: 0.13 });
"#,
        "bare",
        LayoutOptions::default(),
    )
    .expect("load bare");
    assert!(near(
        read::<Label>(&bare, bare_layout.get("def").unwrap()).size,
        base,
        1e-3
    ));
    assert!(near(
        read::<Label>(&bare, bare_layout.get("small").unwrap()).size,
        base * 0.13 / 0.4,
        1e-3
    ));
}

#[test]
fn compounding_controls_do_not_double_scale_under_flat_skin() {
    let mut ui = Ui::new();
    ui.font = Font::inter();
    ui.set_skin(Some(flat_pack(96, 0.15)));
    let layout = ScriptedLayout::load(
        &mut ui,
        r#"
let btn = compositor.button({ label: "Send Transfer" });
let btn_cap = compositor.button({ label: "Filter", lbl_scale: 0.13 });
let tog = compositor.toggle({ label: "Auto" });
let tb = compositor.textbox({ text: "Hello" });
let tbl = compositor.table({ columns: ["Account", "Owner"], rows: [["Acme", "Alice"]] });
let fm = compositor.form({ fields: [{ key: "name", label: "Name", type: "text" }] });
let dd = compositor.dropdown({ options: ["Global", "EMEA"] });
let lb = compositor.list({ items: ["Row 1", "Row 2"] });
let pb = compositor.progress_bar({ progress: 0.5, show_text: true });
let mb = compositor.menu_bar({ text_scale: 0.14 });
"#,
        "controls",
        LayoutOptions::default(),
    )
    .expect("load controls");

    let viewport = Rect::new(0.0, 0.0, 1280.0, 720.0);
    ui.update(&InputState::default(), viewport, 1.0 / 60.0);

    let f = &ui.font;
    let body_em = expected_em(f, 96.0, 0.15);
    let cap_em = expected_em(f, 96.0, 0.13);
    let menu_em = expected_em(f, 96.0, 0.14);

    // Direct pixel-sized controls.
    assert!(near(
        read::<Dropdown<String>>(&ui, layout.get("dd").unwrap()).text_size,
        body_em,
        1e-3
    ));
    assert!(near(
        read::<ListBox<String>>(&ui, layout.get("lb").unwrap()).text_size,
        body_em,
        1e-3
    ));
    assert!(near(
        read::<ProgressBar>(&ui, layout.get("pb").unwrap()).text_size,
        body_em,
        1e-3
    ));
    assert!(near(
        read::<MenuBar>(&ui, layout.get("mb").unwrap()).text_scale() * 14.0,
        menu_em,
        1e-3
    ));

    // Compounding controls: verify effective scale cancels theme_ratio from Ui::theme().
    let theme_ratio_14 = ui.theme.text_ratio(14.0, horizon_ui::theme::TextRole::Body);
    let theme_ratio_13 = ui.theme.text_ratio(13.0, horizon_ui::theme::TextRole::Body);

    let btn = read::<Button>(&ui, layout.get("btn").unwrap());
    let btn_effective_px = (14.0 * theme_ratio_14) * btn.label_scale();
    assert!(
        near(btn_effective_px, body_em, 1e-3),
        "Button effective px={btn_effective_px} expected {body_em}"
    );

    let btn_cap = read::<Button>(&ui, layout.get("btn_cap").unwrap());
    let btn_cap_effective_px = (14.0 * theme_ratio_14) * btn_cap.label_scale();
    assert!(
        near(btn_cap_effective_px, cap_em, 1e-3),
        "Button(0.13) effective px={btn_cap_effective_px} expected {cap_em}"
    );

    let tog = read::<Toggle>(&ui, layout.get("tog").unwrap());
    let tog_effective_px = (14.0 * theme_ratio_14) * tog.label_scale();
    assert!(
        near(tog_effective_px, body_em, 1e-3),
        "Toggle effective px={tog_effective_px} expected {body_em}"
    );

    let tb = read::<TextBox>(&ui, layout.get("tb").unwrap());
    let tb_effective_px = (14.0 * theme_ratio_14) * tb.text_scale();
    assert!(
        near(tb_effective_px, body_em, 1e-3),
        "TextBox effective px={tb_effective_px} expected {body_em}"
    );

    let tbl = read::<Table<Vec<String>>>(&ui, layout.get("tbl").unwrap());
    let tbl_effective_px = 13.0 * tbl.text_scale() * theme_ratio_13;
    assert!(
        near(tbl_effective_px, body_em, 1e-3),
        "Table effective px={tbl_effective_px} expected {body_em}"
    );

    let fm = read::<FormPanel>(&ui, layout.get("fm").unwrap());
    let fm_effective_px = 14.0 * fm.text_scale() * theme_ratio_13;
    assert!(
        near(fm_effective_px, body_em, 1e-3),
        "FormPanel effective px={fm_effective_px} expected {body_em}"
    );
}

#[test]
fn wrapping_autosize_and_ui_scale_keep_logical_text_size_invariant() {
    let text = "Annual Recurring Revenue across Enterprise Direct and Mid-Market accounts";
    for (ui_scale, display_scale) in [(1.0_f32, 1.0_f32), (1.25, 1.0), (1.0, 1.5), (1.5, 2.0)] {
        let mut ui = Ui::new();
        ui.font = Font::inter();
        ui.set_scales(ui_scale, display_scale);
        ui.set_skin(Some(flat_pack(96, 0.15)));
        let layout = ScriptedLayout::load(
            &mut ui,
            &format!(
                r#"
let wrapped = compositor.label({{ text: "{text}", text_scale: 0.13, wrap: true, size: vec(140, 0) }});
let single = compositor.label({{ text: "Annual Recurring Revenue", text_scale: 0.13 }});
"#
            ),
            "wrap_dpi",
            LayoutOptions::default(),
        )
        .expect("load wrap_dpi");
        let viewport = Rect::new(0.0, 0.0, 1280.0, 720.0);
        ui.update(&InputState::default(), viewport, 1.0 / 60.0);

        let wrapped = read::<Label>(&ui, layout.get("wrapped").unwrap());
        let single = read::<Label>(&ui, layout.get("single").unwrap());
        let em = expected_em(&ui.font, 96.0, 0.13);
        assert!(near(wrapped.size, em, 1e-3), "ui_scale={ui_scale}");
        assert!(near(single.size, em, 1e-3), "ui_scale={ui_scale}");

        let one_line_h = single.measure(&ui.font, Vec2::new(1000.0, 100.0)).y;
        assert!(
            near(one_line_h, 96.0 * 0.13, 0.1),
            "ui_scale={ui_scale}: single line height={one_line_h}"
        );
        let wrapped_h = wrapped.measure(&ui.font, Vec2::new(140.0, 500.0)).y;
        assert!(
            wrapped_h >= one_line_h * 2.0 - 0.1,
            "ui_scale={ui_scale}: expected wrap onto >=2 lines, got h={wrapped_h} (line={one_line_h})"
        );
        // Ensure paint succeeds without panicking at each DPI scale.
        let mut canvas = Canvas::new();
        ui.draw(&mut canvas, ui_scale * display_scale);
        assert!(canvas.len() > 0);
    }
}

#[test]
fn authored_text_scale_roundtrips_through_mutation_and_readback_across_fonts_and_dpi() {
    use horizon_ui::lists::TabStripView;
    use horizon_ui::panels::TabPanel;

    const SCRIPT: &str = r#"
let lbl = compositor.label({ text: "L", text_scale: 0.13 });
let btn = compositor.button({ label: "B", lbl_scale: 0.13 });
let tog = compositor.toggle({ label: "T", lbl_scale: 0.13 });
let tb = compositor.textbox({ text: "X", text_scale: 0.13 });
let tbl = compositor.table({ columns: ["A"], rows: [["1"]], text_scale: 0.13 });
let fm = compositor.form({ fields: [{ key: "n", label: "N", type: "text" }], text_scale: 0.13 });
let strip = compositor.tab_strip({ text_scale: 0.13 });
let tabs = compositor.tabs({ tabs: ["One"], text_scale: 0.13 });
let ro = compositor.readout({ text: "1", unit: "ms", text_scale: 0.24, unit_scale: 0.12 });
let dd = compositor.dropdown({ options: ["A"], text_scale: 0.13 });
let lb = compositor.list({ items: ["A"], text_scale: 0.13 });
let pb = compositor.progress_bar({ progress: 0.5, text_scale: 0.13 });
let sel = compositor.selector({ options: ["A"], text_scale: 0.13 });

// Read back initial authored values before mutation.
let init_check = compositor.label({ text: "" + lbl.text_scale + "," + btn.lbl_scale + "," + tog.lbl_scale + "," + tb.text_scale + "," + tbl.text_scale + "," + fm.text_scale + "," + strip.text_scale + "," + tabs.text_scale + "," + ro.text_scale + "," + ro.unit_scale });

// Mutate in authored units through both properties.rs and live.rs paths.
lbl.text_scale = 0.19;
btn.lbl_scale = 0.19;
tog.lbl_scale = 0.19;
tb.text_scale = 0.19;
tbl.text_scale = 0.19;
fm.text_scale = 0.19;
strip.text_scale = 0.19;
tabs.text_scale = 0.0;
ro.text_scale = 0.30;
ro.unit_scale = 0.14;
dd.text_scale = 0.19;
lb.text_scale = 0.19;
pb.text_scale = 0.19;
sel.text_scale = 0.19;

let after_check = compositor.label({ text: "" + lbl.text_scale + "," + btn.lbl_scale + "," + tog.lbl_scale + "," + tb.text_scale + "," + tbl.text_scale + "," + fm.text_scale + "," + strip.text_scale + "," + tabs.text_scale + "," + ro.text_scale + "," + ro.unit_scale + "," + dd.text_scale + "," + lb.text_scale + "," + pb.text_scale + "," + sel.text_scale });
"#;

    let parse_csv = |s: &str| -> Vec<f32> {
        s.split(',')
            .map(|p| {
                p.parse::<f32>()
                    .unwrap_or_else(|e| panic!("bad float '{p}' in '{s}': {e}"))
            })
            .collect()
    };

    for (name, font, skin_size, (ui_scale, display_scale)) in [
        ("inter_1x", Font::inter(), 96_u32, (1.0_f32, 1.0_f32)),
        ("inter_1.25x", Font::inter(), 96, (1.25, 1.0)),
        ("cascadia_1.5x2", Font::cascadia_mono(), 55, (1.5, 2.0)),
        ("hack_1x", Font::mono(), 96, (1.0, 1.0)),
    ] {
        let mut ui = Ui::new();
        ui.font = font.clone();
        ui.set_scales(ui_scale, display_scale);
        ui.set_skin(Some(flat_pack(skin_size, 0.15)));
        let layout = ScriptedLayout::load(&mut ui, SCRIPT, name, LayoutOptions::default())
            .unwrap_or_else(|e| panic!("{name}: load failed: {e}"));
        let viewport = Rect::new(0.0, 0.0, 1280.0, 720.0);
        ui.update(&InputState::default(), viewport, 1.0 / 60.0);

        let init = parse_csv(read::<Label>(&ui, layout.get("init_check").unwrap()).text());
        let expected_init = [
            0.13_f32, 0.13, 0.13, 0.13, 0.13, 0.13, 0.13, 0.13, 0.24, 0.12,
        ];
        assert_eq!(init.len(), expected_init.len(), "{name}: init count");
        for (i, (got, exp)) in init.iter().zip(expected_init).enumerate() {
            assert!(
                near(*got, exp, 1e-4),
                "{name}: init[{i}]={got} != authored {exp}"
            );
        }

        let after = parse_csv(read::<Label>(&ui, layout.get("after_check").unwrap()).text());
        let expected_after = [
            0.19_f32, 0.19, 0.19, 0.19, 0.19, 0.19, 0.19, 0.0, 0.30, 0.14, 0.19, 0.19, 0.19, 0.19,
        ];
        assert_eq!(after.len(), expected_after.len(), "{name}: after count");
        for (i, (got, exp)) in after.iter().zip(expected_after).enumerate() {
            assert!(
                near(*got, exp, 1e-4),
                "{name}: after[{i}]={got} != authored {exp}"
            );
        }

        // Verify effective rendered em after mutation for TabStripView, Button, Table, FormPanel.
        let em_19 = expected_em(&font, skin_size as f32, 0.19);
        let ratio_13 = ui.theme.text_ratio(13.0, horizon_ui::theme::TextRole::Body);
        let ratio_14 = ui.theme.text_ratio(14.0, horizon_ui::theme::TextRole::Body);

        let strip = read::<TabStripView>(&ui, layout.get("strip").unwrap());
        let strip_px = 13.0 * strip.text_scale() * ratio_13;
        assert!(
            near(strip_px, em_19, 1e-3),
            "{name}: TabStripView px={strip_px} != {em_19}"
        );
        let btn = read::<Button>(&ui, layout.get("btn").unwrap());
        assert!(near((14.0 * ratio_14) * btn.label_scale(), em_19, 1e-3));
        let tbl = read::<Table<Vec<String>>>(&ui, layout.get("tbl").unwrap());
        assert!(near(13.0 * tbl.text_scale() * ratio_13, em_19, 1e-3));
        let fm = read::<FormPanel>(&ui, layout.get("fm").unwrap());
        assert!(near(14.0 * fm.text_scale() * ratio_13, em_19, 1e-3));
        let tabs = read::<TabPanel>(&ui, layout.get("tabs").unwrap());
        assert_eq!(tabs.text_scale, 0.0, "{name}: tabs reset to theme default");
    }
}
