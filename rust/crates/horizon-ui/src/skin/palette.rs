//! The colours a skin draws with and how the ones it did not write come out of the ones it did, the way C#
//! `UIPalette.Derive` works them out (`Horizon.UI/Skinning/UIPalette.cs`).
//!
//! A skin or theme that writes its `background`, `surface`, `text_color` and `accent_color` has the field and the track
//! worked out of the background, the panel and the control out of the surface, the control text, the border, the hover,
//! the icon label out of the text, and the highlight, the link and the selection out of the accent. Only what the file
//! writes itself is taken as written. A theme that writes one of those four takes back the colours made out of it
//! that the skin wrote (see [`derived_from`]), whatever the skin said for them.
//!
//! The Rust skin keeps what a script wrote in `SkinTokens::colors` under the names it was written with, which are the
//! C# keys (`panel_color`) and the shorter names a Rust palette object uses (`panel`, `muted`, `danger`). [`names`]
//! says every name a colour may be written under, so the two are one.

use std::collections::{BTreeMap, BTreeSet};

use horizon_core::Color;

use crate::theme::Theme;

/// The contrast words read at, the web's 4.5:1 (C# `UIPalette.READS`).
pub const READS: f32 = 4.5;

/// How far towards the text a raised surface is in the dark.
const RAISED_LIFT: f32 = 0.07;

/// The keys a skin or theme file writes a colour under, the order they are worked out in.
pub const KEYS: [&str; 23] = [
    "background",
    "surface",
    "text_color",
    "accent_color",
    "control_text_color",
    "control_color",
    "field_color",
    "border_color",
    "panel_color",
    "track_color",
    "hover_color",
    "highlight_color",
    "disabled_tint",
    "bar_text_color",
    "text_shadow_color",
    "icon_label_color",
    "dim_text_color",
    "link_color",
    "error_color",
    "warning_color",
    "success_color",
    "info_color",
    "selection_color",
];

/// Every name a colour is written under, the C# key first. The Rust names are what a `colors` object of a Rust skin says.
#[must_use]
pub fn names(key: &str) -> &'static [&'static str] {
    match key {
        "background" => &["background"],
        "surface" => &["surface"],
        "text_color" => &["text_color", "text", "foreground"],
        "accent_color" => &["accent_color", "accent"],
        "control_color" => &["control_color", "elevated", "raised", "control"],
        "field_color" => &["field_color", "field"],
        "border_color" => &["border_color", "border"],
        "panel_color" => &["panel_color", "panel"],
        "hover_color" => &["hover_color", "hover"],
        "dim_text_color" => &["dim_text_color", "muted", "dim_text"],
        "error_color" => &["error_color", "danger", "error"],
        "warning_color" => &["warning_color", "warning"],
        "success_color" => &["success_color", "success"],
        "info_color" => &["info_color", "info"],
        "selection_color" => &["selection_color", "selection"],
        "control_text_color" => &["control_text_color"],
        "track_color" => &["track_color"],
        "highlight_color" => &["highlight_color"],
        "disabled_tint" => &["disabled_tint"],
        "bar_text_color" => &["bar_text_color"],
        "text_shadow_color" => &["text_shadow_color"],
        "icon_label_color" => &["icon_label_color"],
        "link_color" => &["link_color"],
        _ => &[],
    }
}

/// The palette key a name is written for, `None` for what is no colour of the palette.
#[must_use]
pub fn key_of(name: &str) -> Option<&'static str> {
    KEYS.iter().find(|key| names(key).contains(&name)).copied()
}

/// The colours that are worked out of a key when nobody wrote them. A theme that writes the key gets these worked out
/// again even where the skin wrote them (C# `UIPalette.DerivedFrom`).
#[must_use]
pub fn derived_from(key: &str) -> &'static [&'static str] {
    match key_of(key) {
        Some("background") => &["field_color", "track_color"],
        Some("surface") => &["panel_color", "control_color"],
        Some("text_color") => &[
            "control_text_color",
            "border_color",
            "hover_color",
            "icon_label_color",
            "dim_text_color",
        ],
        Some("accent_color") => &["highlight_color", "link_color", "selection_color"],
        _ => &[],
    }
}

/// Takes from `colors` what a theme that writes `written` has the skin's colours worked out again for: the colours
/// made out of each key it writes, unless it writes them too.
pub fn forget_derived(colors: &mut BTreeMap<String, Color>, written: &BTreeSet<&'static str>) {
    for key in written {
        for derived in derived_from(key) {
            if written.contains(derived) {
                continue;
            }
            for name in names(derived) {
                colors.remove(*name);
            }
        }
    }
}

/// The palette keys a set of colours says, by whichever name they were written under.
#[must_use]
pub fn given_keys(colors: &BTreeMap<String, Color>) -> BTreeSet<&'static str> {
    colors.keys().filter_map(|name| key_of(name)).collect()
}

/// Every colour a skin draws with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub text: Color,
    pub control_text: Color,
    pub control: Color,
    pub field: Color,
    pub border: Color,
    pub panel: Color,
    pub track: Color,
    pub hover: Color,
    pub accent: Color,
    pub highlight: Color,
    pub disabled_tint: Color,
    pub bar_text: Color,
    pub text_shadow: Color,
    pub icon_label: Color,
    pub dim_text: Color,
    pub link: Color,
    pub error: Color,
    pub warning: Color,
    pub success: Color,
    pub info: Color,
    pub selection: Color,
    /// Whether code is written on a light field, which picks a language's light colours over its dark ones.
    pub light_field: bool,
}

impl Palette {
    /// The palette a theme has before a skin says anything, with C#'s own defaults for what a theme has no colour for.
    #[must_use]
    pub fn of_theme(theme: &Theme) -> Self {
        Self {
            text: theme.text,
            control_text: theme.text,
            control: theme.elevated,
            field: theme.background,
            border: theme.border,
            panel: theme.surface,
            track: Color::rgba(0.0, 0.0, 0.0, 0.35),
            hover: theme.hover,
            accent: theme.accent,
            highlight: Color::rgba(1.0, 1.0, 1.0, 0.9),
            disabled_tint: Color::rgba(1.0, 1.0, 1.0, 0.4),
            bar_text: Color::rgba(1.0, 1.0, 1.0, 1.0),
            text_shadow: Color::rgba(0.0, 0.0, 0.0, 0.7),
            icon_label: theme.text,
            dim_text: theme.muted,
            link: theme.accent,
            error: theme.danger,
            warning: Color::rgba(1.0, 0.80, 0.34, 1.0),
            success: theme.success,
            info: Color::rgba(0.38, 0.74, 1.0, 1.0),
            selection: theme.selection,
            light_field: light_field(theme.background, theme.surface),
        }
    }

    /// Sets a colour by its key. `background` and `surface` are no colours of the palette, they are what the others are
    /// derived from, so this says `false` for them.
    pub fn set(&mut self, key: &str, color: Color) -> bool {
        match key {
            "text_color" => self.text = color,
            "control_text_color" => self.control_text = color,
            "control_color" => self.control = color,
            "field_color" => self.field = color,
            "border_color" => self.border = color,
            "panel_color" => self.panel = color,
            "track_color" => self.track = color,
            "hover_color" => self.hover = color,
            "accent_color" => self.accent = color,
            "highlight_color" => self.highlight = color,
            "disabled_tint" => self.disabled_tint = color,
            "bar_text_color" => self.bar_text = color,
            "text_shadow_color" => self.text_shadow = color,
            "icon_label_color" => self.icon_label = color,
            "dim_text_color" => self.dim_text = color,
            "link_color" => self.link = color,
            "error_color" => self.error = color,
            "warning_color" => self.warning = color,
            "success_color" => self.success = color,
            "info_color" => self.info = color,
            "selection_color" => self.selection = color,
            _ => return false,
        }
        true
    }

    /// Reads the colours a skin wrote into a palette, then works the rest out of them. The palette starts as `theme`,
    /// which is what stays for everything the skin leaves alone when it writes no colour at all.
    #[must_use]
    pub fn from_colors(theme: &Theme, colors: &BTreeMap<String, Color>) -> Self {
        let mut palette = Self::of_theme(theme);
        let given = given_keys(colors);
        if given.is_empty() {
            palette.light_field = field_is_light(&palette);
            return palette;
        }
        let mut written: BTreeMap<&'static str, Color> = BTreeMap::new();
        for key in &given {
            let Some(color) = names(key).iter().find_map(|name| colors.get(*name)) else {
                continue;
            };
            written.insert(key, *color);
            palette.set(key, *color);
        }
        palette.derive(&written);
        palette
    }

    /// Works out the colours a file did not write from the ones it did. `given` holds the colours the file wrote by their
    /// keys, `background` and `surface` among them when it did.
    pub fn derive(&mut self, given: &BTreeMap<&'static str, Color>) {
        let has = |key: &str| given.contains_key(key);

        if let Some(background) = given.get("background") {
            if !has("field_color") {
                self.field = *background;
            }
            if !has("track_color") {
                self.track = *background;
            }
        }

        if let Some(surface) = given.get("surface") {
            if !has("panel_color") {
                self.panel = *surface;
            }
            // A control stands a step off its panel, towards the text, so a button is seen on the panel it sits on.
            if !has("control_color") {
                self.control = towards(*surface, self.text, 0.14);
            }
        }

        if let Some(text) = given.get("text_color") {
            if !has("control_text_color") {
                self.control_text = *text;
            }
            if !has("icon_label_color") {
                self.icon_label = *text;
            }
            if !has("border_color") {
                self.border = text.with_alpha(0.12);
            }
            if !has("hover_color") {
                self.hover = text.with_alpha(0.08);
            }
        }

        // The quiet text is the text seen through, whatever the text is, unless the theme has one of its own. Seen
        // through no further than it still reads at 4.5:1 on what floats over the window.
        if !has("dim_text_color") {
            self.dim_text = self.text.with_alpha(self.text.a * 0.62);
            let raised = self.raised();
            let mut seen = 0.66;
            while seen <= 1.0 && contrast(self.dim_text, raised) < READS {
                self.dim_text = self.text.with_alpha(self.text.a * seen);
                seen += 0.04;
            }
        }

        if let Some(accent) = given.get("accent_color") {
            if !has("highlight_color") {
                self.highlight = accent.with_alpha(0.9);
            }
            if !has("selection_color") {
                self.selection = accent.with_alpha(0.32);
            }
        }

        // The panel as the eye gets it, over black where it is see-through, is what the coloured text has to read on.
        let black = Color::rgba(0.0, 0.0, 0.0, 1.0);
        let white = Color::rgba(1.0, 1.0, 1.0, 1.0);
        let panel = black.lerp(self.panel.with_alpha(1.0), self.panel.a);
        let light_panel = luminance(panel) > 0.18;

        // A link is the accent, pulled towards black on a light panel and towards white on a dark one, as far as it
        // takes for it to read there as words do.
        if !has("link_color") {
            self.link = self.accent;
            let away = if light_panel { black } else { white };
            let mut share = 0.05;
            while share <= 0.71 && contrast(self.link, panel) < READS {
                self.link = towards(self.accent, away, share);
                share += 0.05;
            }
        }

        // What has gone wrong, right or nearly so, in colours that read on this palette, light ones on a dark panel and
        // deep ones on a light one.
        let away = if light_panel { black } else { white };
        if !has("error_color") {
            self.error = if light_panel {
                Color::rgba(0.65, 0.08, 0.1, 1.0)
            } else {
                Color::rgba(1.0, 0.48, 0.50, 1.0)
            };
        }
        if !has("warning_color") {
            let base = if light_panel {
                Color::rgba(0.62, 0.35, 0.0, 1.0)
            } else {
                Color::rgba(1.0, 0.80, 0.34, 1.0)
            };
            self.warning = nudge_for_contrast(base, away, panel, 3.1);
        }
        if !has("success_color") {
            self.success = if light_panel {
                Color::rgba(0.0, 0.4, 0.12, 1.0)
            } else {
                Color::rgba(0.36, 0.85, 0.45, 1.0)
            };
        }
        if !has("info_color") {
            let base = if light_panel {
                Color::rgba(0.05, 0.36, 0.68, 1.0)
            } else {
                Color::rgba(0.38, 0.74, 1.0, 1.0)
            };
            self.info = nudge_for_contrast(base, away, panel, 3.1);
        }

        self.light_field = field_is_light(self);
    }

    /// Whether the palette is a dark one, text lighter than its panel.
    #[must_use]
    pub fn is_dark(&self) -> bool {
        luminance(self.text) > luminance(self.panel)
    }

    /// The text that reads on the accent, whichever of `bar_text` and `text` stands out more; if neither
    /// reaches [`READS`] (4.5:1), uses the opaque `panel` when it contrasts better (exact port of C# `UIPalette.OnAccent`).
    #[must_use]
    pub fn on_accent(&self) -> Color {
        let accent = self.accent.with_alpha(1.0);
        let best = if contrast(self.bar_text, accent) >= contrast(self.text, accent) {
            self.bar_text
        } else {
            self.text
        };
        let ink = self.panel.with_alpha(1.0);
        if contrast(best, accent) < READS && contrast(ink, accent) > contrast(best, accent) {
            ink
        } else {
            best
        }
    }

    /// What something lifted off the window is filled with: the panel a touch towards the text on a dark palette, the
    /// panel itself on a light one.
    #[must_use]
    pub fn raised(&self) -> Color {
        if self.is_dark() {
            towards(
                self.panel.with_alpha(1.0),
                self.text.with_alpha(1.0),
                RAISED_LIFT,
            )
        } else {
            self.panel.with_alpha(1.0)
        }
    }
}

/// Whether code is written on a light field: the field over the panel over black, as bright as C# calls light.
fn field_is_light(palette: &Palette) -> bool {
    light_field(palette.field, palette.panel)
}
pub(crate) fn light_field(field: Color, panel: Color) -> bool {
    let black = Color::rgba(0.0, 0.0, 0.0, 1.0);
    let panel = black.lerp(panel.with_alpha(1.0), panel.a);
    let field = panel.lerp(field.with_alpha(1.0), field.a);
    luminance(field) > 0.3
}

/// A colour moved part of the way towards another, the alpha of the first kept.
#[must_use]
pub fn towards(from: Color, to: Color, share: f32) -> Color {
    from.lerp(to, share).with_alpha(from.a)
}

fn nudge_for_contrast(base: Color, away: Color, panel: Color, target: f32) -> Color {
    let mut nudged = base;
    let mut share = 0.05;
    while share <= 0.71 && contrast(nudged, panel) < target {
        nudged = towards(base, away, share);
        share += 0.05;
    }
    nudged
}

/// How light a colour is, 0 black to 1 white, the way the eye weighs it (the web's relative luminance).
#[must_use]
pub fn luminance(color: Color) -> f32 {
    let linear = color.linear();
    0.2126 * linear.r + 0.7152 * linear.g + 0.0722 * linear.b
}

/// The contrast between a colour and what it is on, 1 for the same colour and 21 for black on white. The first is laid
/// over the second by its alpha first.
#[must_use]
pub fn contrast(text: Color, on: Color) -> f32 {
    let laid = on.lerp(text.with_alpha(1.0), text.a);
    let (mut lighter, mut darker) = (luminance(laid), luminance(on));
    if lighter < darker {
        std::mem::swap(&mut lighter, &mut darker);
    }
    (lighter + 0.05) / (darker + 0.05)
}
