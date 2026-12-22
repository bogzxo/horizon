//! Reference tests for C# `UISkinPackTests`, `UISkin.Loading`, `UITheme`, `UIPalette`, and
//! `SpriteSheetDefinition` gaps not already covered by `skin_pack.rs` or `reference_sheets.rs`.
//!
//! Shipped-asset invariants (credits, exact theme titles/terminal entries, pixel-level layer
//! separation, `smooth: true` filtering) are kept distinct from general loader rules so that
//! format tests do not invent restrictions the C# loader does not enforce (templates, aliases,
//! trim/rotation/mirror metadata, and tiled sprites remain accepted).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use glam::{Affine2, Vec2};
use horizon_atlas::{AsepriteFile, NineSlice, SpriteSheetDefinition};
use horizon_core::{Color, Insets, Rect};
use horizon_graphics::draw_list::{Draw2D, image_identity};
use horizon_graphics::{BlendMode, Canvas, Filter, Font, Image, TextLayout};
use horizon_ui::Ui;
use horizon_ui::controls::Button;
use horizon_ui::skin::{
    AssetResolver, FsResolver, Palette, Skin, SkinPack, SkinRenderer, SkinSprite, SkinState,
    SkinnedSurface,
};
use horizon_ui::theme::Theme;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../Horizon/Assets/uix")
}

fn folder(skin: &str) -> PathBuf {
    root().join(skin)
}

fn load_shipped(skin: &str, theme: Option<&str>) -> SkinPack {
    SkinPack::load_themed(&format!("{skin}/skin.hor"), &FsResolver::new(root()), theme)
        .unwrap_or_else(|e| panic!("{skin} {theme:?}: {e}"))
}

fn close(a: Color, b: Color, eps: f32) -> bool {
    (a.r - b.r).abs() <= eps
        && (a.g - b.g).abs() <= eps
        && (a.b - b.b).abs() <= eps
        && (a.a - b.a).abs() <= eps
}

/// Minimal in-memory asset resolver with directory listing for `themes/*.hor`.
struct MemAssets {
    files: BTreeMap<String, Vec<u8>>,
}

impl MemAssets {
    fn from_text(entries: &[(&str, &str)]) -> Self {
        Self {
            files: entries
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.as_bytes().to_vec()))
                .collect(),
        }
    }

    fn insert_bytes(&mut self, path: &str, bytes: Vec<u8>) {
        self.files.insert(path.to_owned(), bytes);
    }
}

impl AssetResolver for MemAssets {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.files.get(path).cloned()
    }

    fn list(&self, directory: &str, extension: &str) -> Vec<String> {
        let prefix = if directory.is_empty() || directory == "." {
            String::new()
        } else {
            format!("{directory}/")
        };
        self.files
            .keys()
            .filter_map(|p| {
                if prefix.is_empty() {
                    Some(p.as_str())
                } else {
                    p.strip_prefix(prefix.as_str())
                }
            })
            .filter(|name| !name.contains('/') && name.to_ascii_lowercase().ends_with(extension))
            .map(str::to_owned)
            .collect()
    }
}

/// Minimal valid 1-frame Aseprite binary with zero layers.
fn empty_layer_aseprite(width: u16, height: u16) -> Vec<u8> {
    let mut frame = Vec::new();
    let frame_size = 16u32;
    frame.extend_from_slice(&frame_size.to_le_bytes());
    frame.extend_from_slice(&0xF1FAu16.to_le_bytes());
    frame.extend_from_slice(&0u16.to_le_bytes()); // old chunks
    frame.extend_from_slice(&100u16.to_le_bytes()); // duration ms
    frame.extend_from_slice(&[0u8; 2]); // reserved
    frame.extend_from_slice(&0u32.to_le_bytes()); // new chunks = 0

    let mut header = vec![0u8; 128];
    let total_size = (128 + frame.len()) as u32;
    header[0..4].copy_from_slice(&total_size.to_le_bytes());
    header[4..6].copy_from_slice(&0xA5E0u16.to_le_bytes());
    header[6..8].copy_from_slice(&1u16.to_le_bytes()); // frames
    header[8..10].copy_from_slice(&width.to_le_bytes());
    header[10..12].copy_from_slice(&height.to_le_bytes());
    header[12..14].copy_from_slice(&32u16.to_le_bytes()); // RGBA
    header.extend_from_slice(&frame);
    header
}

/// Minimal RGBA PNG encoder using `image` (via `horizon_graphics` isn't re-exported, so use stored zlib block).
fn tiny_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }
    fn adler32(data: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in data {
            a = (a + u32::from(byte)) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }
    fn chunk(kind: &[u8; 4], data: &[u8], out: &mut Vec<u8>) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut body = Vec::with_capacity(4 + data.len());
        body.extend_from_slice(kind);
        body.extend_from_slice(data);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
    }

    assert_eq!(rgba.len(), (width * height * 4) as usize);
    let mut raw = Vec::with_capacity((height * (1 + width * 4)) as usize);
    for y in 0..height {
        raw.push(0); // filter: None
        let start = (y * width * 4) as usize;
        let end = start + (width * 4) as usize;
        raw.extend_from_slice(&rgba[start..end]);
    }
    // Single uncompressed deflate block (valid for raw < 65535 bytes).
    assert!(raw.len() <= u16::MAX as usize);
    let mut zlib = Vec::with_capacity(raw.len() + 11);
    zlib.extend_from_slice(&[0x78, 0x01, 0x01]); // zlib header + final stored block
    let len = raw.len() as u16;
    zlib.extend_from_slice(&len.to_le_bytes());
    zlib.extend_from_slice(&(!len).to_le_bytes());
    zlib.extend_from_slice(&raw);
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    chunk(b"IHDR", &ihdr, &mut out);
    chunk(b"IDAT", &zlib, &mut out);
    chunk(b"IEND", &[], &mut out);
    out
}

#[derive(Default)]
struct SpriteRecorder {
    sprites: Vec<(usize, Rect, Rect, Color)>,
    fills: Vec<(Rect, Color)>,
}

impl Draw2D for SpriteRecorder {
    fn transformed(&mut self, _matrix: Affine2, draw: impl FnOnce(&mut Self)) {
        draw(self);
    }
    fn blended(&mut self, _mode: BlendMode, draw: impl FnOnce(&mut Self)) {
        draw(self);
    }
    fn clipped(&mut self, _rect: Rect, draw: impl FnOnce(&mut Self)) {
        draw(self);
    }
    fn rounded_rect(&mut self, rect: Rect, _radius: f32, color: Color) {
        self.fills.push((rect, color));
    }
    fn stroke_rect(&mut self, _rect: Rect, _radius: f32, _thickness: f32, _color: Color) {}
    fn gradient(&mut self, _rect: Rect, _radius: f32, _s: Color, _e: Color, _h: bool) {}
    fn shadow(&mut self, _rect: Rect, _radius: f32, _blur: f32, _color: Color) {}
    fn circle(&mut self, _center: Vec2, _radius: f32, _color: Color) {}
    fn line(&mut self, _from: Vec2, _to: Vec2, _width: f32, _color: Color) {}
    fn stroke_polyline(&mut self, _points: &[Vec2], _width: f32, _color: Color, _closed: bool) {}
    fn image(&mut self, image: &Image, rect: Rect, tint: Color) {
        let s = image.size();
        self.sprites.push((
            image_identity(image),
            Rect::new(0.0, 0.0, s.x, s.y),
            rect,
            tint,
        ));
    }
    fn sprite(&mut self, image: &Image, source: Rect, rect: Rect, tint: Color) {
        self.sprites
            .push((image_identity(image), source, rect, tint));
    }
    fn nine_slice(
        &mut self,
        _image: &Image,
        _source: Rect,
        _rect: Rect,
        _border: Insets,
        _tint: Color,
    ) {
    }
    fn fill_triangle(&mut self, _a: Vec2, _b: Vec2, _c: Vec2, _color: Color) {}
    fn fill_triangle_gradient(
        &mut self,
        _a: Vec2,
        _ca: Color,
        _b: Vec2,
        _cb: Color,
        _c: Vec2,
        _cc: Color,
    ) {
    }
    fn fill_polygon(&mut self, _points: &[Vec2], _color: Color) {}
    fn fill_convex_polygon(&mut self, _points: &[Vec2], _color: Color) {}
    fn fill_sector(&mut self, _c: Vec2, _r: f32, _start: f32, _end: f32, _color: Color) {}
    fn draw_text(
        &mut self,
        _font: &Font,
        _layout: &TextLayout,
        _at: Vec2,
        _px: f32,
        _density: f32,
        _color: Color,
    ) {
    }
}

// ---- C# UISkinPackTests gap assertions (shipped assets) -------------------------------------------------------------

#[test]
fn flat_theme_titles_and_usual_first_order_are_distinct() {
    let pack = load_shipped("flat", None);
    let ordered = pack.theme_names_usual_first();
    assert_eq!(ordered[0], "horizon");
    assert_eq!(ordered.len(), pack.themes.len());

    let mut seen = std::collections::BTreeSet::new();
    for name in &ordered {
        assert!(seen.insert(*name), "duplicate theme '{name}'");
        let title = pack.themes[*name]
            .as_object()
            .and_then(|o| o.iter().find(|(k, _)| k == "title"))
            .and_then(|(_, v)| v.as_str())
            .unwrap_or(name);
        assert_ne!(title, *name, "theme '{name}' must have its own title");
        assert!(!title.trim().is_empty(), "theme '{name}' has blank title");
    }
}

#[test]
fn visual_studio_terminal_has_all_sixteen_named_colors_and_campbell_magenta() {
    const NAMES: [&str; 16] = [
        "black",
        "red",
        "green",
        "yellow",
        "blue",
        "magenta",
        "cyan",
        "white",
        "bright_black",
        "bright_red",
        "bright_green",
        "bright_yellow",
        "bright_blue",
        "bright_magenta",
        "bright_cyan",
        "bright_white",
    ];
    let studio = load_shipped("flat", Some("visual_studio"));
    assert_eq!(studio.metrics.terminal.len(), 16);
    for name in NAMES {
        assert!(
            studio.metrics.terminal.contains_key(name),
            "missing terminal color '{name}'"
        );
    }
    let magenta = studio.metrics.terminal["magenta"];
    let expected = 0x88u8 as f32 / 255.0;
    assert!(
        (magenta.r - expected).abs() < 0.005,
        "magenta.r = {}, expected ~{expected}",
        magenta.r
    );
    assert!(
        load_shipped("flat", Some("horizon"))
            .metrics
            .terminal
            .is_empty()
    );
}

#[test]
fn kenney_and_dead_revolver_layers_render_distinct_pixel_data() {
    let kenney_sheet = SpriteSheetDefinition::load(folder("kenney").join("sprites.hor")).unwrap();
    let blue = kenney_sheet.resolve("button", Some("blue")).unwrap();
    let red = kenney_sheet.resolve("button", Some("red")).unwrap();
    assert_eq!(
        (blue.x, blue.y, blue.width, blue.height),
        (red.x, red.y, red.width, red.height)
    );
    let kenney_ase = AsepriteFile::open(&blue.image_path).unwrap();
    let blue_px = kenney_ase
        .render_frame_layer(0, "blue")
        .unwrap()
        .crop(
            blue.x as u32,
            blue.y as u32,
            blue.width as u32,
            blue.height as u32,
        )
        .unwrap();
    let red_px = kenney_ase
        .render_frame_layer(0, "red")
        .unwrap()
        .crop(
            red.x as u32,
            red.y as u32,
            red.width as u32,
            red.height as u32,
        )
        .unwrap();
    assert_ne!(
        blue_px.pixels, red_px.pixels,
        "kenney blue and red button pixels must differ"
    );

    let dr_sheet =
        SpriteSheetDefinition::load(folder("dead_revolver").join("sprites.hor")).unwrap();
    let sakura = dr_sheet.resolve("button", Some("sakura")).unwrap();
    let purple = dr_sheet.resolve("button", Some("purple")).unwrap();
    assert_eq!(sakura.layer.as_deref(), Some("sakura"));
    assert_eq!(purple.layer.as_deref(), Some("purple"));
    let dr_ase = AsepriteFile::open(&sakura.image_path).unwrap();
    let sakura_px = dr_ase
        .render_frame_layer(0, "sakura")
        .unwrap()
        .crop(
            sakura.x as u32,
            sakura.y as u32,
            sakura.width as u32,
            sakura.height as u32,
        )
        .unwrap();
    let purple_px = dr_ase
        .render_frame_layer(0, "purple")
        .unwrap()
        .crop(
            purple.x as u32,
            purple.y as u32,
            purple.width as u32,
            purple.height as u32,
        )
        .unwrap();
    assert_ne!(
        sakura_px.pixels, purple_px.pixels,
        "dead_revolver sakura and purple button pixels must differ"
    );
}

#[test]
fn scifi_smooth_flag_uses_linear_filtering_while_pixel_skins_stay_nearest() {
    let resolver = FsResolver::new(root());
    let scifi = Skin::load("scifi/skin.hor", &resolver).unwrap();
    let scifi_btn = scifi
        .renderer()
        .resolve("button", SkinState::Normal)
        .unwrap();
    assert_eq!(scifi_btn.image.filter(), Filter::Linear);

    let dr = Skin::load("dead_revolver/skin.hor", &resolver).unwrap();
    let dr_btn = dr.renderer().resolve("button", SkinState::Normal).unwrap();
    assert_eq!(dr_btn.image.filter(), Filter::Nearest);
}

#[test]
fn shipped_skin_art_reuses_one_decoded_image_buffer_per_sheet_and_layer() {
    let resolver = FsResolver::new(root());
    let kenney = Skin::load_themed("kenney/skin.hor", &resolver, Some("blue")).unwrap();
    let btn = kenney
        .renderer()
        .resolve("button", SkinState::Normal)
        .unwrap();
    let panel = kenney
        .renderer()
        .resolve("panel", SkinState::Normal)
        .unwrap();
    assert_eq!(
        image_identity(&btn.image),
        image_identity(&panel.image),
        "sprites from the same kenney art.aseprite layer share one decoded Image"
    );
    let red = Skin::load_themed("kenney/skin.hor", &resolver, Some("red")).unwrap();
    let red_btn = red.renderer().resolve("button", SkinState::Normal).unwrap();
    assert_ne!(
        image_identity(&btn.image),
        image_identity(&red_btn.image),
        "different theme layers must hold separate Image buffers"
    );
}

// ---- Layered theme defaults, art override, metadata, and load errors -----------------------------------------------

#[test]
fn theme_art_override_selects_the_named_layer_and_rejects_unknown_art() {
    let mut assets = MemAssets::from_text(&[
        (
            "s/skin.hor",
            r#"let skin = {
                title: "Layered",
                sprites: "sprites.hor",
                theme: "paper",
                themes: {
                    alpha: { background: vec(0.1, 0.1, 0.1, 1) },
                    paper: { title: "Paper", base: "alpha", art: "beta", text_color: vec(0.1, 0.1, 0.1, 1) },
                    bad: { art: "ghost" }
                }
            };"#,
        ),
        (
            "s/sprites.hor",
            r#"let sheet = {
                images: {
                    ui: {
                        file: "ui.png",
                        block: 4,
                        themes: { alpha: 0, beta: 1 },
                        sprites: { button: { x: 0, y: 0, w: 4, h: 4 } }
                    }
                }
            };"#,
        ),
    ]);
    let px = [255u8; 8 * 4 * 4];
    assets.insert_bytes("s/ui.png", tiny_png(8, 4, &px));

    let paper = Skin::load_themed("s/skin.hor", &assets, Some("paper")).unwrap();
    let btn = paper
        .renderer()
        .resolve("button", SkinState::Normal)
        .unwrap();
    assert_eq!(
        btn.source.x, 4.0,
        "paper's art:'beta' must select block 1 (x=4)"
    );
    assert!(
        !paper.pack().tokens.metric_types.contains_key("art"),
        "theme 'art' field must not leak into skin metrics"
    );

    let err = Skin::load_themed("s/skin.hor", &assets, Some("bad"))
        .unwrap_err()
        .message;
    assert!(err.contains("ghost") && err.contains("hasn't got"), "{err}");
}

#[test]
fn unselected_theme_with_missing_base_fails_on_default_load() {
    let assets = MemAssets::from_text(&[
        (
            "skin.hor",
            r#"let skin = {
                title: "T",
                theme: "dark",
                themes: { zinc: {}, dark: {} }
            };"#,
        ),
        ("themes/lost.hor", r#"let theme = { base: "nowhere" };"#),
    ]);
    let err = SkinPack::load("skin.hor", &assets).unwrap_err().message;
    assert!(err.contains("hasn't got"), "{err}");
}

#[test]
fn theme_rejects_skin_only_properties_and_bad_field_types() {
    let refused = SkinPack::from_hidl(
        r#"let skin = { title: "T", themes: { wide: { button_padding: "20" } } };"#,
    )
    .unwrap_err()
    .message;
    assert!(refused.contains("belongs in the skin"), "{refused}");

    for bad in [
        r#"let skin = { themes: 5 };"#,
        r#"let skin = { regions: 5 };"#,
        r#"let skin = { themes: { t: { title: 42 } } };"#,
        r#"let skin = { themes: { t: { art: 42 } } };"#,
        r#"let skin = { themes: { t: { base: 42 } } };"#,
    ] {
        assert!(
            SkinPack::from_hidl(bad).is_err(),
            "expected error for: {bad}"
        );
    }
}

#[test]
fn plain_palette_without_written_colors_keeps_defaults_and_is_dark_matches_luminance() {
    let base = Theme::dark();
    let plain = Palette::from_colors(&base, &BTreeMap::new());
    assert!(close(plain.panel, base.surface, 1e-5));
    assert_eq!(
        plain.is_dark(),
        horizon_ui::skin::palette::luminance(plain.text)
            > horizon_ui::skin::palette::luminance(plain.panel)
    );
}

#[test]
fn sheet_self_inheritance_and_malformed_fields_fail_cleanly() {
    let self_ref = r#"let sheet = { images: {}, inherit: "sprites.hor" };"#;
    let err = SpriteSheetDefinition::load_from_source_with_bytes("sprites.hor", self_ref, |p| {
        if p == "sprites.hor" {
            Ok(self_ref.as_bytes().to_vec())
        } else {
            Err("missing".into())
        }
    })
    .unwrap_err()
    .to_string();
    assert!(err.contains("circular") || err.contains("itself"), "{err}");

    for bad in [
        r#"let sheet = { images: {}, inherit: 5 };"#,
        r#"let sheet = { images: {}, inherit: { sheet: "b.hor", scale: "big" } };"#,
        r#"let sheet = { images: { a: { file: "a.png", size: vec(8, 8), sprites: { s: { x: 0, y: 0, w: "bad" } } } } };"#,
        r#"let sheet = { images: { a: { file: "a.png", scale: "bad", sprites: { s: { x: 0, y: 0, w: 4, h: 4 } } } } };"#,
        r#"let sheet = { images: { a: { file: "a.png", block: 8, themes: { blue: 0 }, fallback: 1, sprites: { s: { x: 0, y: 0, w: 4, h: 4 } } } } };"#,
        r#"let sheet = { images: { a: { file: "a.png", sprites: { s: { x: 0, y: 0, w: 4, h: 4, time: "slow" } } } } };"#,
        r#"let sheet = { images: { a: { file: "a.png", sprites: { s: { x: 0, y: 0, w: 4, h: 4, block: "one" } } } } };"#,
    ] {
        assert!(
            SpriteSheetDefinition::load_from_source_with_bytes("s.hor", bad, |_| Err(
                "missing".into()
            ))
            .is_err(),
            "expected sheet error for: {bad}"
        );
    }

    let empty_ase = empty_layer_aseprite(4, 4);
    let layered = r#"let sheet = { images: { a: { file: "empty.aseprite", themes: "layers", sprites: { s: { x: 0, y: 0, w: 4, h: 4 } } } } };"#;
    let err = SpriteSheetDefinition::load_from_source_with_bytes("s.hor", layered, |p| {
        if p == "empty.aseprite" {
            Ok(empty_ase.clone())
        } else {
            Err("missing".into())
        }
    })
    .unwrap_err()
    .to_string();
    assert!(err.contains("no layers"), "{err}");
}

// ---- Frame order, pixel borders, invalid rects, nine-slice clamping, no false bans --------------------------------

#[test]
fn scattered_frames_custom_indices_and_out_of_bounds_frames_behave_correctly() {
    let mut assets = MemAssets::from_text(&[
        (
            "s/skin.hor",
            r#"let skin = { title: "Anim", sprites: "sprites.hor", art_scale: 2 };"#,
        ),
        (
            "s/sprites.hor",
            r#"let sheet = {
                images: {
                    a: {
                        file: "sheet.png",
                        sprites: {
                            scattered: { x: 0, y: 0, w: 4, h: 4, frames: [vec(8, 0), vec(4, 4)], time: 0.2 },
                            reordered: { x: 0, y: 0, w: 4, h: 4, frames: 3, step: vec(4, 0), indices: [2, 0, 1], time: 0.1 },
                            bad_frame0: { x: 10, y: 0, w: 4, h: 4 },
                            bad_frame1: { x: 8, y: 0, w: 4, h: 4, frames: 2, step: vec(4, 0) },
                            zero_w: { x: 0, y: 0, w: 0, h: 4 }
                        }
                    }
                }
            };"#,
        ),
    ]);
    let px = [200u8; 12 * 8 * 4];
    assets.insert_bytes("s/sheet.png", tiny_png(12, 8, &px));

    let skin = Skin::load("s/skin.hor", &assets).unwrap();
    let r = skin.renderer();

    let scattered = r.resolve("scattered", SkinState::Normal).unwrap();
    assert_eq!(scattered.frames.len(), 3);
    assert_eq!((scattered.frames[0].x, scattered.frames[0].y), (0.0, 0.0));
    assert_eq!((scattered.frames[1].x, scattered.frames[1].y), (8.0, 0.0));
    assert_eq!((scattered.frames[2].x, scattered.frames[2].y), (4.0, 4.0));
    assert_eq!(scattered.frame_at(0.25), scattered.frames[1]);

    let reordered = r.resolve("reordered", SkinState::Normal).unwrap();
    assert_eq!(reordered.frames.len(), 3);
    assert_eq!(
        reordered.source.x, 8.0,
        "first playback frame follows indices[0]=2"
    );
    assert_eq!(reordered.frames[1].x, 0.0);
    assert_eq!(reordered.frames[2].x, 4.0);

    assert!(r.resolve("bad_frame0", SkinState::Normal).is_none());
    assert!(
        r.resolve("bad_frame1", SkinState::Normal).is_none(),
        "frame 1 overflowing the image must be rejected"
    );
    assert!(r.resolve("zero_w", SkinState::Normal).is_none());
}

#[test]
fn nine_slice_clamps_oversized_and_negative_borders_and_accepts_extra_sprite_metadata() {
    // Loader accepts unknown/extra metadata (template, alias, trimmed, rotated, mirror, tile)
    // and oversized/negative borders without imposing false format bans.
    let sheet_src = r#"let sheet = {
        images: {
            a: {
                file: "a.png",
                sprites: {
                    fancy: {
                        x: 0, y: 0, w: 16, h: 12,
                        border: vec(12, 10, 12, 10),
                        content: vec(2, 1, 2, 1),
                        template: "panel_base",
                        alias: "panel_alt",
                        trimmed: true,
                        rotated: true,
                        mirror: true,
                        tile: true
                    }
                }
            }
        }
    };"#;
    let sheet = SpriteSheetDefinition::load_from_source_with_bytes("s.hor", sheet_src, |_| {
        Err("unused".into())
    })
    .unwrap();
    assert!(sheet.get("fancy").is_some());

    let image = Image::from_rgba(16, 12, vec![255u8; 16 * 12 * 4], Filter::Nearest).unwrap();
    let mut renderer = SkinRenderer::new();
    renderer.insert(
        "oversized",
        SkinSprite {
            image: image.clone(),
            source: Rect::new(0.0, 0.0, 16.0, 12.0),
            nine_slice: Some(NineSlice {
                left: 12.0,
                top: 10.0,
                right: 12.0,
                bottom: 10.0,
            }),
            content_insets: Insets::all(2.0),
            scale: 1.0,
            tile: true,
            frames: vec![Rect::new(0.0, 0.0, 16.0, 12.0)],
            frame_time: 0.1,
            text_color: None,
        },
    );
    let mut rec = SpriteRecorder::default();
    assert!(renderer.draw(
        &mut rec,
        "oversized",
        SkinState::Normal,
        Rect::new(0.0, 0.0, 10.0, 8.0),
        Color::WHITE,
    ));
    assert!(!rec.sprites.is_empty());
    for (_, src, dst, _) in &rec.sprites {
        assert!(
            src.width >= 0.0 && src.height >= 0.0,
            "negative src rect: {src:?}"
        );
        assert!(
            dst.width >= 0.0 && dst.height >= 0.0,
            "negative dst rect: {dst:?}"
        );
        assert!(
            src.x >= 0.0 && src.y >= 0.0 && src.x + src.width <= 16.0 && src.y + src.height <= 12.0
        );
        assert!(
            dst.x >= 0.0 && dst.y >= 0.0 && dst.x + dst.width <= 10.0 && dst.y + dst.height <= 8.0
        );
    }

    // Alias + region chains work through SkinPack.
    let mut assets = MemAssets::from_text(&[
        (
            "skin.hor",
            r#"let skin = {
                title: "Alias",
                sprites: "sprites.hor",
                aliases: { ok_btn: "button" },
                regions: { confirm: { sprite: "button", tint: vec(1, 0.5, 0.5, 1) } }
            };"#,
        ),
        (
            "sprites.hor",
            r#"let sheet = {
                images: {
                    a: { file: "a.png", sprites: { button: { x: 0, y: 0, w: 4, h: 4 } } }
                }
            };"#,
        ),
    ]);
    assets.insert_bytes("a.png", tiny_png(4, 4, &[255u8; 4 * 4 * 4]));
    let skin = Skin::load("skin.hor", &assets).unwrap();
    assert!(
        skin.renderer()
            .resolve_pack_name(skin.pack(), "ok_btn", SkinState::Normal)
            .is_some()
    );
    let region = skin
        .renderer()
        .region("confirm", SkinState::Normal)
        .unwrap();
    assert!(close(region.tint, Color::rgba(1.0, 0.5, 0.5, 1.0), 1e-4));
}

// ---- Actual widget presentation through production theme ----------------------------------------------------------

#[test]
fn skinned_button_presents_through_production_theme_and_switches_themes_cleanly() {
    let resolver = FsResolver::new(root());
    let blue = Skin::load_themed("kenney/skin.hor", &resolver, Some("blue")).unwrap();
    let yellow = Skin::load_themed("kenney/skin.hor", &resolver, Some("yellow")).unwrap();

    let mut ui = Ui::new();
    let original_theme = ui.theme;
    let input = horizon_input::InputState::default();
    let viewport = Rect::new(0.0, 0.0, 320.0, 200.0);

    blue.apply(&mut ui);
    let btn_id = ui.add(blue.surface("button", Button::new("Play")));
    ui.update(&input, viewport, 1.0 / 60.0);
    let mut blue_canvas = Canvas::new();
    ui.draw(&mut blue_canvas, 1.0);
    assert!(blue_canvas.batch_count() > 0);
    assert_ne!(ui.theme, original_theme);
    assert!(
        close(
            blue.renderer()
                .text_color("button", SkinState::Normal)
                .unwrap(),
            Color::rgba(1.0, 1.0, 1.0, 1.0),
            1e-3
        ),
        "kenney blue solid button uses white ink"
    );

    yellow.apply(&mut ui);
    ui.get_mut::<SkinnedSurface<Button>>(btn_id).unwrap().skin =
        Some(std::sync::Arc::clone(yellow.renderer()));
    ui.update(&input, viewport, 1.0 / 60.0);
    let mut yellow_canvas = Canvas::new();
    ui.draw(&mut yellow_canvas, 1.0);
    assert!(yellow_canvas.batch_count() > 0);
    assert!(
        yellow
            .renderer()
            .text_color("button", SkinState::Normal)
            .unwrap()
            .r
            < 0.3,
        "kenney yellow button overrides ink to dark slate"
    );
    assert_ne!(ui.theme.accent, blue.theme().accent);

    Skin::remove(&mut ui);
    assert_eq!(ui.theme, original_theme);
}
