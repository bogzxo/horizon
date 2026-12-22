use glam::Vec2;
use horizon::prelude::*;
use horizon::ui::Theme;

const ACRYLIC_DARK_HOR: &str =
    include_str!("../../../samples/AcrylicBank/Assets/uix/flat/themes/acrylic_dark.hor");
const ACRYLIC_LIGHT_HOR: &str =
    include_str!("../../../samples/AcrylicBank/Assets/uix/flat/themes/acrylic_light.hor");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackdropKind {
    #[default]
    Acrylic,
    Mica,
    MicaAlt,
    Solid,
}

impl BackdropKind {
    pub fn host(self) -> horizon::desktop::BackdropKind {
        use horizon::desktop::BackdropKind as Host;
        match self {
            Self::Acrylic => Host::Acrylic,
            Self::Mica => Host::Mica,
            Self::MicaAlt => Host::MicaAlt,
            Self::Solid => Host::None,
        }
    }
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mica" => Self::Mica,
            "mica_alt" | "mica-alt" | "micaalt" => Self::MicaAlt,
            "none" | "solid" => Self::Solid,
            _ => Self::Acrylic,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Acrylic => "Acrylic",
            Self::Mica => "Mica",
            Self::MicaAlt => "MicaAlt",
            Self::Solid => "None",
        }
    }

    pub const fn state_label(self) -> &'static str {
        match self {
            Self::Solid => "Off",
            _ => "WebGPU Frosted Fallback",
        }
    }

    pub const fn is_translucent(self) -> bool {
        !matches!(self, Self::Solid)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeKind {
    #[default]
    AcrylicDark,
    AcrylicLight,
    Horizon,
    Graphite,
    Light,
}

impl ThemeKind {
    pub const ALL: [Self; 5] = [
        Self::AcrylicDark,
        Self::AcrylicLight,
        Self::Horizon,
        Self::Graphite,
        Self::Light,
    ];

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "acrylic_light" => Self::AcrylicLight,
            "horizon" => Self::Horizon,
            "graphite" => Self::Graphite,
            "light" => Self::Light,
            _ => Self::AcrylicDark,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::AcrylicDark => "acrylic_dark",
            Self::AcrylicLight => "acrylic_light",
            Self::Horizon => "horizon",
            Self::Graphite => "graphite",
            Self::Light => "light",
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::AcrylicDark => "Acrylic Dark",
            Self::AcrylicLight => "Acrylic Light",
            Self::Horizon => "Horizon",
            Self::Graphite => "Graphite",
            Self::Light => "Light",
        }
    }

    pub const fn is_light(self) -> bool {
        matches!(self, Self::AcrylicLight | Self::Light)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SurfacePalette {
    pub theme: Theme,
    pub clear_color: Color,
    pub card_bg: Color,
    pub rail_bg: Color,
    pub border: Color,
}

pub fn build_palette(
    kind: ThemeKind,
    backdrop: BackdropKind,
    reduce_transparency: bool,
) -> SurfacePalette {
    // HIDL parsing is kept off the draw path after the first use of each theme.
    thread_local! {static CACHE:std::cell::RefCell<std::collections::HashMap<&'static str,Theme>>=Default::default();}
    let mut theme = CACHE.with(|cache| {
        *cache.borrow_mut().entry(kind.id()).or_insert_with(|| {
            let source = match kind {
                ThemeKind::AcrylicDark => ACRYLIC_DARK_HOR,
                ThemeKind::AcrylicLight => ACRYLIC_LIGHT_HOR,
                ThemeKind::Horizon => {
                    include_str!("../../../Horizon/Assets/uix/flat/themes/horizon.hor")
                }
                ThemeKind::Graphite => {
                    include_str!("../../../Horizon/Assets/uix/flat/themes/graphite.hor")
                }
                ThemeKind::Light => {
                    include_str!("../../../Horizon/Assets/uix/flat/themes/light.hor")
                }
            };
            use horizon::ui::skin::SkinPack;
            let base =
                SkinPack::from_hidl(include_str!("../../../Horizon/Assets/uix/flat/skin.hor"))
                    .expect("flat/skin.hor")
                    .resolve_theme();
            SkinPack::from_hidl(&format!("{source}\nlet skin = theme;"))
                .unwrap_or_else(|e| panic!("{}: {e}", kind.id()))
                .apply_to_theme(&base)
        })
    });
    let light = kind.is_light();
    let active = backdrop.is_translucent() && !reduce_transparency;
    let base_bg = if light {
        Color::rgba(0.94, 0.96, 0.99, 1.0)
    } else {
        Color::rgba(0.08, 0.10, 0.14, 1.0)
    };
    let card_bg = if light {
        Color::rgba(0.99, 0.995, 1.0, if active { 0.72 } else { 1.0 })
    } else {
        Color::rgba(0.12, 0.15, 0.20, if active { 0.66 } else { 0.98 })
    };
    let rail_bg = if light {
        Color::rgba(0.95, 0.97, 1.0, if active { 0.52 } else { 0.96 })
    } else {
        Color::rgba(0.09, 0.11, 0.16, if active { 0.48 } else { 0.96 })
    };
    let border = if light {
        Color::rgba(0.10, 0.20, 0.35, 0.14)
    } else {
        Color::rgba(0.75, 0.85, 1.0, 0.14)
    };

    theme.surface = card_bg;
    theme.border = border;
    theme.background = base_bg;

    SurfacePalette {
        theme,
        clear_color: base_bg,
        card_bg,
        rail_bg,
        border,
    }
}

/// Renders a layered WebGPU 2D atmospheric backdrop behind translucent Acrylic/Mica panels
/// when native DWM/compositor transparency is unavailable.
pub fn paint_backdrop_canvas(
    canvas: &mut Canvas,
    viewport: Rect,
    backdrop: BackdropKind,
    theme: ThemeKind,
    time: f32,
) {
    if viewport.is_empty() {
        return;
    }
    let light = theme.is_light();
    let (top, bottom) = match (backdrop, light) {
        (BackdropKind::Solid, true) => (Color::rgb(0.94, 0.96, 0.99), Color::rgb(0.94, 0.96, 0.99)),
        (BackdropKind::Solid, false) => {
            (Color::rgb(0.08, 0.10, 0.14), Color::rgb(0.08, 0.10, 0.14))
        }
        (_, true) => (Color::rgb(0.90, 0.94, 0.99), Color::rgb(0.96, 0.97, 0.99)),
        (_, false) => (Color::rgb(0.06, 0.08, 0.12), Color::rgb(0.10, 0.12, 0.18)),
    };
    canvas.gradient(viewport, 0.0, top, bottom, false);

    if backdrop == BackdropKind::Solid {
        return;
    }

    let drift_x = (time * 0.18).sin() * 26.0;
    let drift_y = (time * 0.13).cos() * 18.0;
    let (bloom_a, bloom_b, bloom_c) = match (backdrop, light) {
        (BackdropKind::Acrylic, false) => (
            Color::rgba(0.22, 0.56, 0.96, 0.16),
            Color::rgba(0.20, 0.80, 0.62, 0.11),
            Color::rgba(0.55, 0.42, 0.95, 0.10),
        ),
        (BackdropKind::Acrylic, true) => (
            Color::rgba(0.28, 0.62, 0.98, 0.16),
            Color::rgba(0.32, 0.82, 0.68, 0.12),
            Color::rgba(0.52, 0.66, 0.98, 0.12),
        ),
        (BackdropKind::Mica, false) => (
            Color::rgba(0.30, 0.50, 0.82, 0.12),
            Color::rgba(0.18, 0.44, 0.66, 0.09),
            Color::rgba(0.34, 0.38, 0.58, 0.08),
        ),
        (BackdropKind::Mica, true) => (
            Color::rgba(0.65, 0.80, 0.98, 0.18),
            Color::rgba(0.76, 0.88, 0.96, 0.14),
            Color::rgba(0.84, 0.82, 0.98, 0.12),
        ),
        (BackdropKind::MicaAlt, false) => (
            Color::rgba(0.38, 0.46, 0.78, 0.15),
            Color::rgba(0.22, 0.62, 0.74, 0.11),
            Color::rgba(0.58, 0.44, 0.76, 0.10),
        ),
        (BackdropKind::MicaAlt, true) => (
            Color::rgba(0.55, 0.74, 0.98, 0.20),
            Color::rgba(0.62, 0.88, 0.82, 0.15),
            Color::rgba(0.74, 0.70, 0.98, 0.14),
        ),
        (BackdropKind::Solid, _) => unreachable!(),
    };

    let w = viewport.width;
    let h = viewport.height;
    let c1 = Vec2::new(
        viewport.x + w * 0.22 + drift_x,
        viewport.y + h * 0.24 + drift_y,
    );
    let c2 = Vec2::new(
        viewport.x + w * 0.82 - drift_x,
        viewport.y + h * 0.30 - drift_y,
    );
    let c3 = Vec2::new(viewport.x + w * 0.54, viewport.y + h * 0.84 + drift_y * 0.6);

    for (center, radius, color) in [
        (c1, w.max(h) * 0.34, bloom_a),
        (c2, w.max(h) * 0.30, bloom_b),
        (c3, w.max(h) * 0.32, bloom_c),
    ] {
        for ring in 1..=3 {
            let factor = ring as f32 / 3.0;
            canvas.circle(
                center,
                radius * factor,
                color.with_alpha(color.a * (1.2 - factor * 0.8)),
            );
        }
    }
}

use horizon::ui::skin::{AssetResolver, SkinPack};

/// The files of the flat skin and of this app's themes, in memory, at the paths a skin looks for them. The C# app
/// puts `UISkins.Use("flat", theme)` on its UI before it builds any of it, so the text sizes of its layout are
/// scales of that skin's font, not of the pixel skins' 0.4 a UI without a skin falls back to.
struct FlatFiles;

const FLAT_FILES: &[(&str, &str)] = &[
    ("flat/skin.hor", include_str!("../../../Horizon/Assets/uix/flat/skin.hor")),
    ("flat/themes/acrylic_dark.hor", ACRYLIC_DARK_HOR),
    ("flat/themes/acrylic_light.hor", ACRYLIC_LIGHT_HOR),
    ("flat/themes/horizon.hor", include_str!("../../../Horizon/Assets/uix/flat/themes/horizon.hor")),
    ("flat/themes/graphite.hor", include_str!("../../../Horizon/Assets/uix/flat/themes/graphite.hor")),
    ("flat/themes/light.hor", include_str!("../../../Horizon/Assets/uix/flat/themes/light.hor")),
];

impl AssetResolver for FlatFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        FLAT_FILES
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, text)| text.as_bytes().to_vec())
    }

    fn list(&self, directory: &str, extension: &str) -> Vec<String> {
        let prefix = format!("{directory}/");
        FLAT_FILES
            .iter()
            .filter_map(|(path, _)| path.strip_prefix(prefix.as_str()))
            .filter(|name| !name.contains('/') && name.ends_with(extension))
            .map(str::to_owned)
            .collect()
    }
}

/// The flat skin in the colours of `the theme`, to be set on a `Ui` before its layout is loaded and again when the theme
/// changes. Parsed once for each theme.
pub fn flat_skin(kind: ThemeKind) -> SkinPack {
    thread_local! {static CACHE:std::cell::RefCell<std::collections::HashMap<&'static str,SkinPack>>=Default::default();}
    let id = kind.id();
    CACHE.with(|cache| {
        cache
            .borrow_mut()
            .entry(id)
            .or_insert_with(|| {
                SkinPack::load_themed("flat/skin.hor", &FlatFiles, Some(id))
                    .unwrap_or_else(|e| panic!("flat skin, theme {id}: {e}"))
            })
            .clone()
    })
}
