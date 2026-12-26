//! The themes of the monitor: the C# files, read the way the C# `UISkins.Use("flat", theme)` reads them.
//!
//! The flat skin (`Horizon/Assets/uix/flat/skin.hor`) is the dark theme and every theme file is "written over" it, so a
//! theme is the skin's pack with the theme's pack laid over it. Both are run by the real HIDL runtime and read by
//! [`SkinPack`], nothing here parses text by hand. `aero_utility` is the sample's own file, the others are the engine's.
//!
//! The whole pack is installed on the `Ui` ([`flat_skin`] with `Ui::use_skin`), not only its colours, so the
//! `surface_styles` (the four-stop glossy ramps `aero_utility` gives its buttons) reach the widgets that paint their
//! surfaces through `horizon::ui::skin::paint_surface`.

use horizon::prelude::*;
use horizon::ui::skin::SkinPack;

const FLAT_SKIN: &str = include_str!("../../../Horizon/Assets/uix/flat/skin.hor");

/// Every theme the selector offers, with its file.
const THEMES: [(&str, &str); 4] = [
    (
        "aero_utility",
        include_str!("../../../samples/SystemMonitor/Assets/uix/flat/themes/aero_utility.hor"),
    ),
    (
        "horizon",
        include_str!("../../../Horizon/Assets/uix/flat/themes/horizon.hor"),
    ),
    (
        "graphite",
        include_str!("../../../Horizon/Assets/uix/flat/themes/graphite.hor"),
    ),
    (
        "light",
        include_str!("../../../Horizon/Assets/uix/flat/themes/light.hor"),
    ),
];

/// The names of the themes, in the order of the selector in `monitor.layout.hor`.
pub fn names() -> impl Iterator<Item = &'static str> {
    THEMES.iter().map(|(name, _)| *name)
}

/// Whether the monitor treats a theme as a light one (the C# `activeTheme is "aero_utility" or "light"`).
pub fn is_light(name: &str) -> bool {
    matches!(name, "aero_utility" | "light")
}

/// The colours the monitor paints its cards in over the base of a theme, from the C# `ApplyBackdropAndSurfaces`.
#[derive(Clone, Copy, Debug)]
pub struct Surfaces {
    /// What the window is cleared to when no backdrop shows through.
    pub base: Color,
    pub card: Color,
    pub border: Color,
    /// The tint a translucent window material is given.
    pub acrylic_tint: Color,
}

impl Surfaces {
    /// `active` is whether a backdrop is really showing through, which makes the cards see-through.
    pub fn of(name: &str, active: bool) -> Self {
        if is_light(name) {
            Self {
                base: Color::rgba(0.94, 0.96, 0.99, 1.0),
                card: Color::rgba(0.99, 0.995, 1.0, if active { 0.76 } else { 1.0 }),
                border: Color::rgba(0.24, 0.36, 0.52, 0.26),
                acrylic_tint: Color::rgba(0.94, 0.96, 0.99, 0.40),
            }
        } else {
            Self {
                base: Color::rgba(0.08, 0.10, 0.14, 1.0),
                card: Color::rgba(0.12, 0.15, 0.20, if active { 0.66 } else { 0.98 }),
                border: Color::rgba(0.75, 0.85, 1.0, 0.14),
                acrylic_tint: Color::rgba(0.08, 0.10, 0.14, 0.46),
            }
        }
    }
}

/// The files of the flat skin and of the themes of this app, in memory, at the paths a skin looks for them.
pub struct FlatFiles;

impl horizon::ui::skin::AssetResolver for FlatFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        if path == "flat/skin.hor" {
            return Some(FLAT_SKIN.as_bytes().to_vec());
        }
        let name = path.strip_prefix("flat/themes/")?.strip_suffix(".hor")?;
        THEMES
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, source)| source.as_bytes().to_vec())
    }

    fn list(&self, directory: &str, extension: &str) -> Vec<String> {
        if directory != "flat/themes" {
            return Vec::new();
        }
        THEMES
            .iter()
            .map(|(name, _)| format!("{name}{extension}"))
            .collect()
    }
}

/// The flat skin in the colours of the theme `name`. The C# app puts `UISkins.Use("flat", theme)` on its UI before
/// it builds any of it, so the text sizes of its layout are scales of that skin's font. Set it on the `Ui` before the
/// layout is loaded and whenever the theme changes.
pub fn flat_skin(name: &str) -> Result<SkinPack, String> {
    SkinPack::load_themed("flat/skin.hor", &FlatFiles, Some(name))
        .map_err(|error| format!("flat skin, theme {name}: {error}"))
}

/// The pack of the theme `name`, as the `Ui` is dressed in it with `Ui::use_skin(pack, &FlatFiles)`: its colours are
/// the theme and its `surface_styles` are what the widgets paint their surfaces with.
pub fn pack_for(name: &str) -> Result<SkinPack, String> {
    if !THEMES.iter().any(|(known, _)| *known == name) {
        return Err(format!("Unknown monitor theme {name}"));
    }
    flat_skin(name)
}
