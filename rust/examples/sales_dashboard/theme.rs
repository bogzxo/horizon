use glam::Vec2;
use horizon::prelude::*;
use horizon::ui::Theme;

const ACRYLIC_SLATE_HOR: &str =
    include_str!("../../../samples/SalesDashboard/Assets/uix/flat/themes/acrylic_slate.hor");
const AERO_GLASS_HOR: &str =
    include_str!("../../../samples/SalesDashboard/Assets/uix/flat/themes/aero_glass.hor");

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
    pub const ALL: [Self; 4] = [Self::Acrylic, Self::Mica, Self::MicaAlt, Self::Solid];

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
            Self::Solid => "Solid",
        }
    }

    pub const fn state_label(self) -> &'static str {
        match self {
            Self::Solid => "Solid",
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
    AcrylicSlate,
    AeroGlass,
    Horizon,
    VisualStudio,
    Light,
}

impl ThemeKind {
    pub const ALL: [Self; 5] = [
        Self::AcrylicSlate,
        Self::AeroGlass,
        Self::Horizon,
        Self::VisualStudio,
        Self::Light,
    ];

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "aero_glass" | "aero" => Self::AeroGlass,
            "horizon" => Self::Horizon,
            "visual_studio" | "vs" => Self::VisualStudio,
            "light" => Self::Light,
            _ => Self::AcrylicSlate,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::AcrylicSlate => "acrylic_slate",
            Self::AeroGlass => "aero_glass",
            Self::Horizon => "horizon",
            Self::VisualStudio => "visual_studio",
            Self::Light => "light",
        }
    }

    pub const fn menu_title(self) -> &'static str {
        match self {
            Self::AcrylicSlate => "Acrylic Slate",
            Self::AeroGlass => "Aero Glass (Glossy)",
            Self::Horizon => "Horizon",
            Self::VisualStudio => "Visual Studio",
            Self::Light => "Light",
        }
    }

    pub const fn is_light(self) -> bool {
        matches!(self, Self::AeroGlass | Self::Light)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SurfacePalette {
    pub theme: Theme,
    pub clear_color: Color,
    pub card_bg: Color,
    pub toolbar_bg: Color,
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
                ThemeKind::AcrylicSlate => ACRYLIC_SLATE_HOR,
                ThemeKind::AeroGlass => AERO_GLASS_HOR,
                ThemeKind::Horizon => {
                    include_str!("../../../Horizon/Assets/uix/flat/themes/horizon.hor")
                }
                ThemeKind::VisualStudio => {
                    include_str!("../../../Horizon/Assets/uix/flat/themes/visual_studio.hor")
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
        Color::rgba(0.07, 0.09, 0.12, 1.0)
    };
    let card_bg = if light {
        Color::rgba(0.99, 0.995, 1.0, if active { 0.76 } else { 1.0 })
    } else {
        Color::rgba(0.11, 0.14, 0.19, if active { 0.66 } else { 0.98 })
    };
    let toolbar_bg = card_bg;
    let border = if light {
        Color::rgba(0.14, 0.26, 0.42, 0.20)
    } else {
        Color::rgba(0.74, 0.84, 1.0, 0.14)
    };

    theme.background = base_bg;
    theme.surface = card_bg;
    theme.border = border;
    theme.on_accent = theme.on_accent_for();

    SurfacePalette {
        theme,
        clear_color: base_bg,
        card_bg,
        toolbar_bg,
        border,
    }
}

/// Renders layered WebGPU 2D atmospheric blooms behind translucent panels when OS
/// DWM acrylic/mica composition is unavailable (including Wasm/browser targets).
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
            (Color::rgb(0.07, 0.09, 0.12), Color::rgb(0.07, 0.09, 0.12))
        }
        (_, true) => (Color::rgb(0.90, 0.94, 0.99), Color::rgb(0.96, 0.97, 0.99)),
        (_, false) => (Color::rgb(0.06, 0.08, 0.12), Color::rgb(0.10, 0.12, 0.18)),
    };
    canvas.gradient(viewport, 0.0, top, bottom, false);

    if backdrop == BackdropKind::Solid {
        return;
    }

    let drift_x = (time * 0.16).sin() * 24.0;
    let drift_y = (time * 0.11).cos() * 16.0;
    let (bloom_a, bloom_b, bloom_c) = match (backdrop, light) {
        (BackdropKind::Acrylic, false) => (
            Color::rgba(0.24, 0.56, 0.96, 0.16),
            Color::rgba(0.22, 0.80, 0.62, 0.11),
            Color::rgba(0.62, 0.44, 0.96, 0.10),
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
        viewport.x + w * 0.20 + drift_x,
        viewport.y + h * 0.26 + drift_y,
    );
    let c2 = Vec2::new(
        viewport.x + w * 0.80 - drift_x,
        viewport.y + h * 0.32 - drift_y,
    );
    let c3 = Vec2::new(viewport.x + w * 0.52, viewport.y + h * 0.82 + drift_y * 0.6);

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
    ("flat/themes/acrylic_slate.hor", ACRYLIC_SLATE_HOR),
    ("flat/themes/aero_glass.hor", AERO_GLASS_HOR),
    ("flat/themes/horizon.hor", include_str!("../../../Horizon/Assets/uix/flat/themes/horizon.hor")),
    ("flat/themes/visual_studio.hor", include_str!("../../../Horizon/Assets/uix/flat/themes/visual_studio.hor")),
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
