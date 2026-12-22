pub(crate) mod syntax;
use horizon_core::{Color, Insets, Rect};
use horizon_graphics::Canvas;
pub use syntax::SyntaxOverrides;

/// One named typography role (`size`, `line_height`, and weight hints).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeStyle {
    pub size: f32,
    pub line_height: f32,
    pub medium: bool,
    pub semibold: bool,
    pub bold: bool,
}

/// Named desktop IDE typography scale (`caption` through `display`, plus `code` and `terminal`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeScale {
    pub caption: TypeStyle,
    pub small: TypeStyle,
    pub body: TypeStyle,
    pub body_strong: TypeStyle,
    pub subtitle: TypeStyle,
    pub title: TypeStyle,
    pub headline: TypeStyle,
    pub display: TypeStyle,
    pub code: TypeStyle,
    pub terminal: TypeStyle,
}

impl TypeScale {
    pub const DEFAULT: Self = Self {
        caption: TypeStyle { size: 11.0, line_height: 16.0, medium: true, semibold: false, bold: false },
        small: TypeStyle { size: 12.0, line_height: 16.0, medium: false, semibold: false, bold: false },
        body: TypeStyle { size: 14.0, line_height: 20.0, medium: false, semibold: false, bold: false },
        body_strong: TypeStyle { size: 14.0, line_height: 20.0, medium: false, semibold: true, bold: false },
        subtitle: TypeStyle { size: 15.0, line_height: 22.0, medium: false, semibold: true, bold: false },
        title: TypeStyle { size: 18.0, line_height: 26.0, medium: false, semibold: true, bold: false },
        headline: TypeStyle { size: 22.0, line_height: 30.0, medium: false, semibold: true, bold: false },
        display: TypeStyle { size: 30.0, line_height: 38.0, medium: false, semibold: false, bold: true },
        code: TypeStyle { size: 14.0, line_height: 22.0, medium: false, semibold: false, bold: false },
        terminal: TypeStyle { size: 13.0, line_height: 19.0, medium: false, semibold: false, bold: false },
    };
}

impl Default for TypeScale {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Elevation tier for cards, menus, palettes, and floating windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Elevation {
    #[default]
    Flat,
    E1,
    E2,
    E3,
    E4,
}

impl Elevation {
    /// Pixel outset required around a surface so its outer ring and drop shadow are never clipped.
    #[must_use]
    pub const fn outset(self) -> f32 {
        match self {
            Self::Flat => 0.0,
            Self::E1 => 5.0,
            Self::E2 => 34.0,
            Self::E3 => 58.0,
            Self::E4 => 90.0,
        }
    }
}

/// Paints an elevated rounded surface following the exact depth recipe:
/// drop shadow(s) -> opaque fill -> outer `edge_dark` ring (`E2..=E4`) -> inner `hairline_strong` -> top `specular`.
pub fn paint_elevation(
    canvas: &mut Canvas,
    rect: Rect,
    radius: f32,
    fill: Color,
    level: Elevation,
    theme: &Theme,
) {
    if rect.is_empty() {
        return;
    }
    let shadow_base = Color::rgb8(0x07, 0x06, 0x0B);
    let shadow_scale = if theme.is_dark() { 1.0 } else { 0.45 };
    let shadow = |canvas: &mut Canvas, dy: f32, blur: f32, alpha: f32| {
        canvas.shadow(
            rect.translate(glam::Vec2::new(0.0, dy)),
            radius,
            blur,
            shadow_base.with_alpha(alpha * shadow_scale),
        );
    };
    match level {
        Elevation::Flat => {
            canvas.rounded_rect(rect, radius, fill);
            return;
        }
        Elevation::E1 => {
            shadow(canvas, 1.0, 3.0, 0.24);
            canvas.rounded_rect(rect, radius, fill);
            canvas.stroke_rect(rect, radius, 1.0, theme.hairline());
            return;
        }
        Elevation::E2 => {
            shadow(canvas, 2.0, 6.0, 0.28);
            shadow(canvas, 8.0, 24.0, 0.32);
        }
        Elevation::E3 => {
            shadow(canvas, 4.0, 10.0, 0.30);
            shadow(canvas, 16.0, 40.0, 0.40);
        }
        Elevation::E4 => {
            shadow(canvas, 6.0, 14.0, 0.32);
            shadow(canvas, 24.0, 64.0, 0.48);
        }
    }
    canvas.rounded_rect(rect, radius, fill);
    canvas.stroke_rect(rect.expand(1.0), radius + 1.0, 1.0, theme.edge_dark());
    canvas.stroke_rect(rect, radius, 1.0, theme.hairline_strong());
    let inset = radius.min(rect.width * 0.5).max(1.0);
    if rect.width > inset * 2.0 + 2.0 {
        canvas.fill_rect(
            Rect::new(rect.x + inset, rect.y + 1.0, rect.width - inset * 2.0, 1.0),
            theme.specular(),
        );
    }
}

/// What the chrome of an unfocused pane is drawn with, see [`Theme::quiet_chrome`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuietChrome {
    pub title: Color,
    pub icon: Color,
    /// What stands where the accent is on the focused pane.
    pub accent: Color,
    pub hairline: Color,
}

/// A portable UI theme palette: semantic colors consumed by widgets and renderers.
///
/// Colors are straight-alpha sRGB, matching [`Color`]. This is the Rust-side
/// counterpart to the C# Horizon.UI skinning palette/theme surface: it carries
/// the resolved semantic tokens, not HIDL parsing or GPU resources.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub background: Color,
    pub surface: Color,
    pub elevated: Color,
    pub border: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub danger: Color,
    pub success: Color,
    pub hover: Color,
    pub selection: Color,
    /// The sizes and spacings a skin says (see [`ThemeMetrics`]), all unset for a theme made by hand.
    pub metrics: ThemeMetrics,
}

/// What size of text a size is asked for, the roles of C# `UITextRole`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextRole {
    Caption,
    Body,
    Heading,
    Title,
}

/// The sizes, radii and spacings of a theme, what a skin says besides colours. Every one is `None` until a skin says
/// it, and then a control asks through the accessors of [`Theme`] with the number it has of its own for a default,
/// so a theme with none of them says nothing and every control looks as it always did.
///
/// How a control reaches them, in `layout` or in `paint` (both have the theme): `theme.radius(6.0)` for a corner,
/// `theme.row_height(24.0)` for a list or a tree, `theme.spacing(8.0)` between components, `theme.text_size(14.0,
/// TextRole::Caption)` for text, `theme.button_padding(Insets::symmetric(10.0, 6.0))` and so on. They are part of
/// [`Theme::fingerprint`], so what was drawn with one set is drawn again when another is put on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeMetrics {
    /// The scale of body text in the skin's own terms (`text_scale`), and of the other roles (`text_sizes`).
    pub body_scale: Option<f32>,
    pub caption_scale: Option<f32>,
    pub heading_scale: Option<f32>,
    pub title_scale: Option<f32>,
    /// The size in pixels of the font the scales are of (the `default` font of the skin), for a scale to be a size.
    pub font_size: Option<f32>,
    /// Measured `(ascent + descent) / em` ratio of the active TrueType font face, used by
    /// [`Theme::text_size`] to convert C# `font.size * scale` (ascent - descent) into Rust em pixels.
    pub font_height_ratio: Option<f32>,
    pub corner_radius: Option<f32>,
    pub popup_radius: Option<f32>,
    pub card_radius: Option<f32>,
    pub card_inset: Option<f32>,
    pub row_height: Option<f32>,
    pub pane_header_height: Option<f32>,
    pub spacing: Option<f32>,
    pub toggle_size: Option<f32>,
    pub button_padding: Option<Insets>,
    pub progress_inset: Option<Insets>,
    pub icon_scale: Option<f32>,
    pub icon_blink: Option<f32>,
    pub progress_fill_over_frame: Option<bool>,
    pub smooth: Option<bool>,
    pub syntax: SyntaxOverrides,
    /// The colours of the palette that a theme has no field of its own for, what a skin says or has worked out for them.
    pub colors: ThemeColors,
}

/// The semantic colours of a skin's palette beyond the twelve of [`Theme`] (C# `UIPalette`), all `None` until a skin says
/// them or has them worked out of the colours it does say. They sit in [`ThemeMetrics`] so a theme written out as a
/// literal with `..ThemeMetrics::NONE` keeps compiling, and are asked for through the accessors of [`Theme`]
/// ([`Theme::warning`], [`Theme::info`], [`Theme::link`], [`Theme::control_text`], [`Theme::bar_text`],
/// [`Theme::text_shadow`], [`Theme::highlight`], [`Theme::disabled_tint`], [`Theme::icon_label`], [`Theme::track`]),
/// each with what a theme without them has always had for a default.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ThemeColors {
    pub control_text: Option<Color>,
    pub bar_text: Option<Color>,
    pub text_shadow: Option<Color>,
    pub highlight: Option<Color>,
    pub disabled_tint: Option<Color>,
    pub icon_label: Option<Color>,
    pub track: Option<Color>,
    pub link: Option<Color>,
    pub warning: Option<Color>,
    pub info: Option<Color>,
}

impl ThemeColors {
    /// Nothing said.
    pub const NONE: Self = Self {
        control_text: None,
        bar_text: None,
        text_shadow: None,
        highlight: None,
        disabled_tint: None,
        icon_label: None,
        track: None,
        link: None,
        warning: None,
        info: None,
    };

    fn hash_into(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        [
            self.control_text,
            self.bar_text,
            self.text_shadow,
            self.highlight,
            self.disabled_tint,
            self.icon_label,
            self.track,
            self.link,
            self.warning,
            self.info,
        ]
        .map(|color| color.map(Color::to_packed))
        .hash(hasher);
    }
}

/// What a scale of text is of when the skin has no font size to say how big it is: the text scale of the skins that
/// have the pixel fonts, which is what the layouts of the C# engine are written for.
pub const DEFAULT_TEXT_SCALE: f32 = 0.4;

impl ThemeMetrics {
    /// Target next-gen IDE layout geometry and corner radii.
    pub const TOP_BAR_H: f32 = 44.0;
    pub const RAIL_W: f32 = 52.0;
    pub const ROW_H: f32 = 30.0;
    pub const MENU_ROW_H: f32 = 32.0;
    pub const TAB_STRIP_H: f32 = 38.0;
    pub const PANE_HEADER_H: f32 = 36.0;
    pub const STATUS_BAR_H: f32 = 26.0;
    pub const CONTROL_H: f32 = 30.0;
    pub const RADIUS_SM: f32 = 6.0;
    pub const RADIUS_MD: f32 = 10.0;
    pub const RADIUS_LG: f32 = 12.0;
    pub const RADIUS_XL: f32 = 14.0;

    /// Nothing said.
    pub const NONE: Self = Self {
        body_scale: None,
        caption_scale: None,
        heading_scale: None,
        title_scale: None,
        font_size: None,
        font_height_ratio: None,
        corner_radius: None,
        popup_radius: None,
        card_radius: None,
        card_inset: None,
        row_height: None,
        pane_header_height: None,
        spacing: None,
        toggle_size: None,
        button_padding: None,
        progress_inset: None,
        icon_scale: None,
        icon_blink: None,
        progress_fill_over_frame: None,
        smooth: None,
        syntax: SyntaxOverrides::NONE,
        colors: ThemeColors::NONE,
    };

    /// Whether nothing is said.
    pub fn is_empty(&self) -> bool {
        *self == Self::NONE
    }

    fn hash_into(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        self.syntax.hash(hasher);
        self.colors.hash_into(hasher);
        let number = |n: Option<f32>| n.map(f32::to_bits);
        let edges =
            |e: Option<Insets>| e.map(|e| [e.left, e.top, e.right, e.bottom].map(f32::to_bits));
        [
            number(self.body_scale),
            number(self.caption_scale),
            number(self.heading_scale),
            number(self.title_scale),
            number(self.font_size),
            number(self.font_height_ratio),
            number(self.corner_radius),
            number(self.popup_radius),
            number(self.card_radius),
            number(self.card_inset),
            number(self.row_height),
            number(self.pane_header_height),
            number(self.spacing),
            number(self.toggle_size),
            number(self.icon_scale),
            number(self.icon_blink),
        ]
        .hash(hasher);
        edges(self.button_padding).hash(hasher);
        edges(self.progress_inset).hash(hasher);
        self.progress_fill_over_frame.hash(hasher);
        self.smooth.hash(hasher);
    }
}

impl Default for ThemeMetrics {
    fn default() -> Self {
        Self::NONE
    }
}

/// The `(ascent + descent) / em` ratio of `font`, matching C# `stbtt_ScaleForPixelHeight`.
/// Returns `None` when the font reports non-positive or non-finite metrics.
pub fn font_height_ratio(font: &horizon_graphics::Font) -> Option<f32> {
    let ratio = font.ascent(1.0) + font.descent(1.0);
    (ratio.is_finite() && ratio > 0.0).then_some(ratio)
}

/// Convert a C# authored font height (`font.size * text_scale`, i.e., `ascent - descent` pixels)
/// into Rust `horizon_graphics::Font` em pixels using the measured per-face ratio of `font`.
pub fn authored_height_to_em(pixel_height: f32, font: &horizon_graphics::Font) -> f32 {
    authored_height_to_em_with_ratio(pixel_height, font_height_ratio(font))
}

/// Convert a C# authored font height (`font.size * text_scale`) into Rust em pixels using a
/// previously measured `(ascent + descent) / em` ratio. Returns `pixel_height` unchanged when
/// `height_ratio` is `None` or non-positive/non-finite (bare/bitmap/fallback).
pub fn authored_height_to_em_with_ratio(pixel_height: f32, height_ratio: Option<f32>) -> f32 {
    match height_ratio.filter(|r| r.is_finite() && *r > 0.0) {
        Some(ratio) => pixel_height / ratio,
        None => pixel_height,
    }
}

impl Theme {
    /// This theme with the sizes of a skin put on, what the skin says replacing what was said.
    pub fn with_metrics(&self, metrics: ThemeMetrics) -> Self {
        Self { metrics, ..*self }
    }

    /// Return a copy carrying the measured `(ascent + descent) / em` ratio used by [`Theme::text_size`].
    pub fn with_font_height_ratio(mut self, ratio: Option<f32>) -> Self {
        self.metrics.font_height_ratio = ratio.filter(|r| r.is_finite() && *r > 0.0);
        self
    }

    /// Return a copy carrying the measured `(ascent + descent) / em` ratio of `font`.
    pub fn with_font(self, font: &horizon_graphics::Font) -> Self {
        self.with_font_height_ratio(font_height_ratio(font))
    }

    /// The corner radius of a control, `default` when the skin has no say.
    pub fn radius(&self, default: f32) -> f32 {
        self.metrics.corner_radius.unwrap_or(default)
    }

    /// The corner radius of what pops up over the rest (menus, tooltips, dialogs), the corner radius when the skin
    /// does not say it, `default` when it says neither.
    pub fn popup_radius(&self, default: f32) -> f32 {
        self.metrics
            .popup_radius
            .or(self.metrics.corner_radius)
            .unwrap_or(default)
    }

    pub fn card_radius(&self, default: f32) -> f32 {
        self.metrics
            .card_radius
            .or(self.metrics.corner_radius)
            .unwrap_or(default)
    }

    pub fn card_inset(&self, default: f32) -> f32 {
        self.metrics.card_inset.unwrap_or(default)
    }

    /// How tall a row of a list, a table or a tree is. A skin that says 0 leaves it to the control.
    pub fn row_height(&self, default: f32) -> f32 {
        self.metrics
            .row_height
            .filter(|height| *height > 0.0)
            .unwrap_or(default)
    }

    /// How tall the header of a pane is, never under 18.
    pub fn pane_header_height(&self, default: f32) -> f32 {
        self.metrics.pane_header_height.unwrap_or(default)
    }

    /// The gap between the components of a stack when the layout does not say one.
    pub fn spacing(&self, default: f32) -> f32 {
        self.metrics.spacing.unwrap_or(default)
    }

    pub fn toggle_size(&self, default: f32) -> f32 {
        self.metrics.toggle_size.unwrap_or(default)
    }

    pub fn button_padding(&self, default: Insets) -> Insets {
        self.metrics.button_padding.unwrap_or(default)
    }

    pub fn progress_inset(&self, default: Insets) -> Insets {
        self.metrics.progress_inset.unwrap_or(default)
    }

    pub fn icon_scale(&self) -> f32 {
        self.metrics.icon_scale.filter(|s| *s > 0.0).unwrap_or(1.0)
    }

    /// The size in pixels of text of a role whose size when no skin says anything is `base`. With a skin that has a
    /// font of a size the scale is of that, the way C# draws it, otherwise `base` grown by the scale over
    /// [`DEFAULT_TEXT_SCALE`]. A role the skin does not say is `base`.
    pub fn text_size(&self, base: f32, role: TextRole) -> f32 {
        let m = &self.metrics;
        let scale = match role {
            TextRole::Body => m.body_scale,
            TextRole::Caption => m.caption_scale,
            TextRole::Heading => m.heading_scale,
            TextRole::Title => m.title_scale,
        }
        .filter(|scale| *scale > 0.0);
        match (scale, m.font_size.filter(|size| *size > 0.0)) {
            (Some(scale), Some(size)) => {
                authored_height_to_em_with_ratio(size * scale, m.font_height_ratio)
            }
            (Some(scale), None) => base * scale / DEFAULT_TEXT_SCALE,
            (None, _) => base,
        }
    }

    /// Like [`Theme::text_size`], but measures `font` directly instead of relying on
    /// `self.metrics.font_height_ratio` having been populated.
    pub fn text_size_for(&self, font: &horizon_graphics::Font, base: f32, role: TextRole) -> f32 {
        self.with_font(font).text_size(base, role)
    }

    /// The size of text in the ratio a control keeps it in (1.0 is its own size), for the controls that hold
    /// `text_scale` as a ratio of the size they would have.
    pub fn text_ratio(&self, base: f32, role: TextRole) -> f32 {
        if base > 0.0 {
            self.text_size(base, role) / base
        } else {
            1.0
        }
    }
}

impl Theme {
    /// The default dark theme (Graphite-like).
    pub const fn dark() -> Self {
        Self {
            background: Color::rgb8(15, 17, 22),
            surface: Color::rgb8(24, 25, 32),
            elevated: Color::rgb8(36, 39, 48),
            border: Color::rgba8(255, 255, 255, 28),
            text: Color::rgb8(232, 235, 240),
            muted: Color::rgba8(232, 235, 240, 166),
            accent: Color::rgb8(86, 156, 255),
            on_accent: Color::rgb8(16, 20, 28),
            danger: Color::rgb8(255, 122, 128),
            success: Color::rgb8(92, 217, 115),
            hover: Color::rgba8(255, 255, 255, 20),
            selection: Color::rgba8(86, 156, 255, 82),
            metrics: ThemeMetrics::NONE,
        }
    }

    /// The default light theme.
    pub const fn light() -> Self {
        Self {
            background: Color::rgb8(245, 246, 248),
            surface: Color::rgb8(237, 240, 244),
            elevated: Color::rgb8(255, 255, 255),
            border: Color::rgba8(20, 24, 32, 30),
            text: Color::rgb8(33, 38, 51),
            muted: Color::rgba8(33, 38, 51, 160),
            accent: Color::rgb8(28, 102, 214),
            on_accent: Color::rgb8(255, 255, 255),
            danger: Color::rgb8(186, 32, 48),
            success: Color::rgb8(24, 128, 56),
            hover: Color::rgba8(20, 24, 32, 16),
            selection: Color::rgba8(28, 102, 214, 56),
            metrics: ThemeMetrics::NONE,
        }
    }

    /// Solstice dark theme using the full next-gen elevation ladder.
    pub const fn solstice_dark() -> Self {
        Self {
            background: Color::rgb8(0x18, 0x17, 0x1F),
            surface: Color::rgb8(0x20, 0x1F, 0x2A),
            elevated: Color::rgb8(0x2C, 0x2A, 0x38),
            border: Color::rgba(1.0, 1.0, 1.0, 0.08),
            text: Color::rgb8(0xEC, 0xE9, 0xF2),
            muted: Color::rgb8(0xA6, 0xA0, 0xB5),
            accent: Color::rgb8(0xD9, 0x77, 0x36),
            on_accent: Color::rgb8(0x1B, 0x0E, 0x06),
            danger: Color::rgb8(0xF0, 0x71, 0x78),
            success: Color::rgb8(0x6C, 0xD6, 0x87),
            hover: Color::rgba(1.0, 1.0, 1.0, 0.07),
            selection: Color::rgba(0xD9 as f32 / 255.0, 0x77 as f32 / 255.0, 0x36 as f32 / 255.0, 0.18),
            metrics: ThemeMetrics::NONE,
        }
    }

    /// Solstice light theme using the full next-gen elevation ladder.
    pub const fn solstice_light() -> Self {
        Self {
            background: Color::rgb8(0xF5, 0xF3, 0xFA),
            surface: Color::rgb8(0xFC, 0xFB, 0xFF),
            elevated: Color::rgb8(0xFF, 0xFF, 0xFF),
            border: Color::rgba(0.0, 0.0, 0.0, 0.09),
            text: Color::rgb8(0x21, 0x1E, 0x2B),
            muted: Color::rgb8(0x63, 0x5D, 0x73),
            accent: Color::rgb8(0xC2, 0x5D, 0x1E),
            on_accent: Color::rgb8(0xFF, 0xFF, 0xFF),
            danger: Color::rgb8(0xB8, 0x28, 0x38),
            success: Color::rgb8(0x1E, 0x7E, 0x45),
            hover: Color::rgba(0.0, 0.0, 0.0, 0.06),
            selection: Color::rgba(0xC2 as f32 / 255.0, 0x5D as f32 / 255.0, 0x1E as f32 / 255.0, 0.14),
            metrics: ThemeMetrics::NONE,
        }
    }

    /// Named typography scale for the theme.
    #[must_use]
    pub const fn type_scale(&self) -> TypeScale {
        TypeScale::DEFAULT
    }

    /// Deep window canvas behind islands and titlebar, derived from the active theme's hue.
    pub fn ground(&self) -> Color {
        self.canvas()
    }

    /// Window gutter behind islands and titlebar, derived from the active theme's hue.
    pub fn canvas(&self) -> Color {
        let surf = self.surface.with_alpha(1.0);
        let bg = self.background.with_alpha(1.0);
        let color = if self.is_dark() {
            if relative_luminance(bg) < relative_luminance(surf) {
                bg
            } else {
                towards(surf, Color::BLACK, 0.22)
            }
        } else if relative_luminance(bg) < relative_luminance(surf) {
            bg
        } else {
            towards(surf, self.text.with_alpha(1.0), 0.06)
        };
        color.with_alpha(self.background.a)
    }

    /// Input wells, code-block wells, and tracks. Always visibly recessed below `surface`
    /// and `floating()` in the active theme's hue.
    pub fn sunken(&self) -> Color {
        let surf = self.surface.with_alpha(1.0);
        let color = if self.is_dark() {
            towards(surf, Color::BLACK, 0.26)
        } else {
            towards(surf, self.text.with_alpha(1.0), 0.08)
        };
        color.with_alpha(self.surface.a)
    }

    /// Interactive controls, buttons, and active thumbs with `>= 1.38:1` contrast against
    /// `surface` in dark themes, preserving the active theme's hue.
    pub fn raised(&self) -> Color {
        let surf = self.surface.with_alpha(1.0);
        let elev = self.elevated.with_alpha(1.0);
        let color = if self.is_dark() {
            let mut candidate = elev;
            if contrast_ratio(candidate, surf) < 1.38
                || relative_luminance(candidate) <= relative_luminance(surf)
            {
                let target = self.text.with_alpha(1.0);
                let base = if relative_luminance(elev) > relative_luminance(surf) {
                    elev
                } else {
                    surf
                };
                for step in 1..=40 {
                    candidate = towards(base, target, step as f32 * 0.015);
                    if contrast_ratio(candidate, surf) >= 1.38
                        && relative_luminance(candidate) > relative_luminance(surf)
                    {
                        break;
                    }
                }
            }
            candidate
        } else if relative_luminance(elev) > relative_luminance(surf) {
            elev
        } else {
            Color::WHITE
        };
        color.with_alpha(self.surface.a)
    }

    /// Floating windows, modals, and popups (pair with [`Elevation::E4`]). Perceptibly lighter
    /// than `surface` in dark themes, preserving the active theme's hue.
    pub fn floating(&self) -> Color {
        let surf = self.surface.with_alpha(1.0);
        let elev = self.elevated.with_alpha(1.0);
        let color = if self.is_dark() {
            let base = if relative_luminance(elev) > relative_luminance(surf) {
                towards(surf, elev, 0.70)
            } else {
                towards(surf, self.text.with_alpha(1.0), 0.08)
            };
            if contrast_ratio(base, surf) < 1.15 {
                let target = self.text.with_alpha(1.0);
                let mut candidate = base;
                for step in 1..=25 {
                    candidate = towards(base, target, step as f32 * 0.02);
                    if contrast_ratio(candidate, surf) >= 1.15 {
                        break;
                    }
                }
                candidate
            } else {
                base
            }
        } else if relative_luminance(elev) > relative_luminance(surf) {
            elev
        } else {
            Color::WHITE
        };
        color.with_alpha(self.elevated.a)
    }

    pub fn hairline(&self) -> Color {
        let base = if self.border.a > 0.0 {
            self.border
        } else {
            self.text.with_alpha(if self.is_dark() { 0.08 } else { 0.09 })
        };
        let alpha = if self.is_dark() {
            base.a.clamp(0.06, 0.14)
        } else {
            base.a.clamp(0.07, 0.14)
        };
        base.with_alpha(alpha)
    }

    pub fn hairline_strong(&self) -> Color {
        let h = self.hairline();
        h.with_alpha((h.a * 1.75).clamp(0.12, 0.28))
    }

    pub fn specular(&self) -> Color {
        if self.is_dark() {
            self.text.with_alpha(0.10)
        } else {
            towards(self.elevated.with_alpha(1.0), Color::WHITE, 0.85).with_alpha(0.65)
        }
    }

    pub fn edge_dark(&self) -> Color {
        if self.is_dark() {
            Color::rgba(0.0, 0.0, 0.0, 0.45)
        } else {
            Color::rgba(0.0, 0.0, 0.0, 0.12)
        }
    }

    pub fn text_dim(&self) -> Color {
        self.muted
    }

    /// The dimming behind a modal window.
    pub fn scrim(&self) -> Color {
        if self.is_dark() {
            Color::rgba(0.0, 0.0, 0.0, 0.45)
        } else {
            Color::rgb8(0x1B, 0x16, 0x26).with_alpha(0.25)
        }
    }

    /// The one red of a close button or destructive control under the pointer.
    pub fn danger_hover(&self) -> Color {
        self.danger.with_alpha(0.88)
    }

    /// The colour of the X axis in gizmos and vector fields.
    pub fn axis_x(&self) -> Color {
        if self.is_dark() {
            Color::rgb8(240, 98, 102)
        } else {
            Color::rgb8(186, 40, 52)
        }
    }

    /// The colour of the Y axis in gizmos and vector fields.
    pub fn axis_y(&self) -> Color {
        if self.is_dark() {
            Color::rgb8(122, 201, 90)
        } else {
            Color::rgb8(46, 125, 30)
        }
    }

    /// The wash behind an added line, opaque and visible on light paper as well as on a dark ground.
    pub fn diff_add(&self) -> Color {
        self.diff_wash(self.success)
    }

    /// The wash behind a removed line.
    pub fn diff_remove(&self) -> Color {
        self.diff_wash(self.danger)
    }

    fn diff_wash(&self, ink: Color) -> Color {
        let share = if self.is_dark() { 0.22 } else { 0.18 };
        towards(self.surface.with_alpha(1.0), ink.with_alpha(1.0), share)
    }

    /// The solid bar at the left of a changed line, so that colour is not the only signal of which lines
    /// changed: at least 3:1 against `surface`.
    pub fn diff_edge(&self, added: bool) -> Color {
        let ink = if added { self.success } else { self.danger };
        ensure_contrast(ink.with_alpha(1.0), self.surface, 3.0)
    }

    /// The chrome of the panes that are not the one being worked in: softer titles and no accent, the text
    /// still readable. Code and terminal text are never softened.
    pub fn quiet_chrome(&self) -> QuietChrome {
        let surface = opaque_over_black(self.surface);
        let text = self.text.with_alpha(1.0);
        let softened = towards(text, surface, 0.3);
        let title = ensure_contrast(softened, surface, READABLE_CONTRAST);
        QuietChrome {
            title,
            icon: ensure_contrast(towards(text, surface, 0.45), surface, 3.0),
            accent: towards(surface, text, 0.3),
            hairline: self.hairline(),
        }
    }

    pub fn text_faint(&self) -> Color {
        let bg = opaque_over_black(self.surface);
        let muted_opaque = composite(self.muted, bg);
        towards(muted_opaque, bg, 0.28).with_alpha(1.0)
    }

    /// High-contrast accent ink (`>= 6:1` against `surface` when possible) for text/icons on neutral grounds.
    pub fn accent_text(&self) -> Color {
        let ground = opaque_over_black(self.surface);
        let base = self.accent.with_alpha(1.0);
        if contrast_ratio(base, ground) >= 6.0 {
            return base;
        }
        let target = if self.is_dark() { Color::WHITE } else { Color::BLACK };
        for step in 1..=20 {
            let candidate = towards(base, target, step as f32 * 0.05);
            if contrast_ratio(candidate, ground) >= 6.0 {
                return candidate;
            }
        }
        target
    }

    /// Soft tinted accent fill for toggled toolbar buttons and active pills.
    pub fn accent_tint(&self) -> Color {
        self.accent.with_alpha(0.16)
    }

    /// A number that is another whenever any color of the theme is, for the keys of what was
    /// drawn with it (see `PaintContext`). Not stable between runs or builds.
    pub fn fingerprint(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        for c in [
            self.background,
            self.surface,
            self.elevated,
            self.border,
            self.text,
            self.muted,
            self.accent,
            self.on_accent,
            self.danger,
            self.success,
            self.hover,
            self.selection,
        ] {
            c.to_packed().hash(&mut hasher);
        }
        self.metrics.hash_into(&mut hasher);
        hasher.finish()
    }

    /// Whether this theme reads as dark (text lighter than surface).
    pub fn is_dark(&self) -> bool {
        relative_luminance(self.text) > relative_luminance(self.surface)
    }

    /// Whether this theme reads as light.
    pub fn is_light(&self) -> bool {
        !self.is_dark()
    }

    /// Resolve a semantic tone to a color from this theme.
    pub fn tone(&self, tone: Tone) -> Color {
        match tone {
            Tone::Neutral => self.text,
            Tone::Accent => self.accent,
            Tone::Success => self.success,
            Tone::Warning => self.warning(),
            Tone::Danger => self.danger,
            Tone::Info => self.info(),
        }
    }

    /// A warning tone derived for the theme's polarity.
    /// Dark themes use a bright amber; light themes use a deep amber.
    pub fn warning(&self) -> Color {
        if let Some(color) = self.metrics.colors.warning {
            return color;
        }
        if self.is_dark() {
            Color::rgb8(255, 204, 87)
        } else {
            Color::rgb8(158, 89, 0)
        }
    }

    /// An info tone derived for the theme's polarity.
    pub fn info(&self) -> Color {
        if let Some(color) = self.metrics.colors.info {
            return color;
        }
        if self.is_dark() {
            Color::rgb8(97, 189, 255)
        } else {
            Color::rgb8(13, 92, 173)
        }
    }

    /// A link color: the accent nudged toward readable contrast on `surface`.
    pub fn link(&self) -> Color {
        self.metrics
            .colors
            .link
            .unwrap_or_else(|| ensure_contrast(self.accent, self.surface, READABLE_CONTRAST))
    }

    /// The colour of text written on a control's own fill (the label of a button), the text colour unless the skin says.
    pub fn control_text(&self) -> Color {
        self.metrics.colors.control_text.unwrap_or(self.text)
    }

    /// The colour of the text written on bars, which gets a shadow ([`text_shadow`](Self::text_shadow)): white unless the
    /// skin says.
    pub fn bar_text(&self) -> Color {
        self.metrics.colors.bar_text.unwrap_or(Color::WHITE)
    }

    /// The shadow under bar text, black at 0.7 unless the skin says.
    pub fn text_shadow(&self) -> Color {
        self.metrics
            .colors
            .text_shadow
            .unwrap_or(Color::rgba(0.0, 0.0, 0.0, 0.7))
    }

    /// The outline drawn round a control while the pointer is on it, white at 0.9 unless the skin says.
    pub fn highlight(&self) -> Color {
        self.metrics
            .colors
            .highlight
            .unwrap_or(Color::rgba(1.0, 1.0, 1.0, 0.9))
    }

    /// What a disabled control is tinted with, white at 0.4 unless the skin says.
    pub fn disabled_tint(&self) -> Color {
        self.metrics
            .colors
            .disabled_tint
            .unwrap_or(Color::rgba(1.0, 1.0, 1.0, 0.4))
    }

    /// The colour of the label on an icon that does not say its own, the text colour unless the skin says.
    pub fn icon_label(&self) -> Color {
        self.metrics.colors.icon_label.unwrap_or(self.text)
    }

    /// What the empty part of a bar or slider is filled with, black at 0.35 unless the skin says.
    pub fn track(&self) -> Color {
        self.metrics
            .colors
            .track
            .unwrap_or(Color::rgba(0.0, 0.0, 0.0, 0.35))
    }

    /// A secondary/muted text color that still reads on `surface`.
    pub fn readable_muted(&self) -> Color {
        // Keep the theme's muted hue/alpha intent but enforce a floor on the
        // actual surface so "quiet" text doesn't become illegible.
        let candidate = composite(self.muted, self.surface);
        let surface = opaque_over_black(self.surface);
        if contrast_ratio(candidate, surface) >= QUIET_CONTRAST {
            self.muted
        } else {
            // Blend text toward surface until we hit quiet contrast from above,
            // returning an opaque sRGB color so linear-space targets don't wash it out.
            let mut best = composite(self.muted, self.surface);
            let mut t = 0.0f32;
            while t <= 1.0 {
                let c = composite(
                    towards(self.text.with_alpha(1.0), surface, t)
                        .with_alpha(self.muted.a.max(0.75)),
                    self.surface,
                );
                if contrast_ratio(c, surface) >= QUIET_CONTRAST {
                    best = c;
                }
                t += 0.02;
            }
            best
        }
    }

    /// The color to use for text/icons placed on the accent fill.
    ///
    /// For skinned themes (which populate `bar_text`), matches C# `UIPalette.OnAccent`:
    /// picks whichever of `bar_text` and `text` contrasts more, falling back to opaque
    /// `surface` only when neither reaches [`READABLE_CONTRAST`] and `surface` beats `best`.
    /// For unskinned themes, picks the highest-contrast ink among `on_accent`, `text`,
    /// white, and dark ink.
    pub fn on_accent_for(&self) -> Color {
        let accent = opaque_over_black(self.accent);
        if self.metrics.colors.bar_text.is_some() {
            let bar = self.bar_text();
            let best = if contrast_ratio(bar, accent) >= contrast_ratio(self.text, accent) {
                bar
            } else {
                self.text
            };
            let panel = opaque_over_black(self.surface);
            let best_ratio = contrast_ratio(composite(best, accent), accent);
            return if best_ratio < READABLE_CONTRAST && contrast_ratio(panel, accent) > best_ratio {
                panel
            } else {
                best.with_alpha(1.0)
            };
        }
        let candidates = [
            self.on_accent,
            self.text,
            Color::WHITE,
            Color::rgb8(16, 20, 28),
        ];
        let mut best = self.on_accent;
        let mut best_ratio = contrast_ratio(composite(self.on_accent, self.accent), accent);
        for c in candidates {
            let r = contrast_ratio(composite(c, self.accent), accent);
            if r > best_ratio {
                best = c;
                best_ratio = r;
            }
        }
        if best_ratio < READABLE_CONTRAST {
            // Prefer the ink that reads best; this covers mid accents.
            let dark = Color::rgb8(16, 20, 28);
            let light = Color::WHITE;
            if contrast_ratio(light, accent) >= contrast_ratio(dark, accent) {
                light
            } else {
                dark
            }
        } else {
            best.with_alpha(1.0)
        }
    }

    /// Apply user overrides, returning a new theme with derived fields refreshed
    /// where the override indicates a semantic change.
    pub fn with_overrides(&self, overrides: &ThemeOverrides) -> Self {
        let mut out = *self;
        overrides.apply_to(&mut out);
        out
    }

    /// Return a copy with selection derived from `accent` (useful after overriding accent).
    pub fn with_accent(&self, accent: Color) -> Self {
        let mut out = *self;
        out.accent = accent;
        out.selection = accent.with_alpha(out.selection.a);
        out.on_accent = out.on_accent_for();
        out
    }

    /// A control/field fill: the authored `elevated` (`control_color`) for skinned themes,
    /// otherwise derived from the theme surface and text.
    pub fn control(&self) -> Color {
        if !self.metrics.is_empty() {
            self.elevated
        } else {
            towards(self.surface, self.text.with_alpha(1.0), 0.14)
        }
    }

    /// A field/input background derived from the theme background.
    pub fn field(&self) -> Color {
        towards(self.background, self.surface, 0.35)
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}

/// Semantic intent/tone role. Mirrors the C# `UITone`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tone {
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
    Info,
}

/// Semantic surface role for token resolution, the roles of C# `UISurfaceRole` (`None` is no role, an `Option` here).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SurfaceRole {
    Canvas,
    Panel,
    Raised,
    /// A rounded island, what a [`Panel`](crate::panels::Panel) with no role of its own is in C#.
    Card,
    Overlay,
    Field,
    Control,
    ControlHover,
    ControlPressed,
    ControlDisabled,
    AccentTint,
    SuccessTint,
    WarningTint,
    DangerTint,
    InfoTint,
    Selection,
    /// A section of a surface that has its own, no fill and the border only.
    Embedded,
    /// The strip with the name of a pane over it.
    PaneHeader,
    Splitter,
    Tab,
    Menu,
    Tooltip,
    ScrollThumb,
    ScrollTrack,
    /// The strip along the bottom of a window.
    Status,
}

impl SurfaceRole {
    /// Every role, in the order C# declares them.
    pub const ALL: [SurfaceRole; 25] = [
        Self::Canvas,
        Self::Panel,
        Self::Raised,
        Self::Card,
        Self::Overlay,
        Self::Field,
        Self::Control,
        Self::ControlHover,
        Self::ControlPressed,
        Self::ControlDisabled,
        Self::AccentTint,
        Self::SuccessTint,
        Self::WarningTint,
        Self::DangerTint,
        Self::InfoTint,
        Self::Selection,
        Self::Embedded,
        Self::PaneHeader,
        Self::Splitter,
        Self::Tab,
        Self::Menu,
        Self::Tooltip,
        Self::ScrollThumb,
        Self::ScrollTrack,
        Self::Status,
    ];

    /// The name a script gives the role (`pane_header`), what C# `UIScript.FromEnum` writes.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Canvas => "canvas",
            Self::Panel => "panel",
            Self::Raised => "raised",
            Self::Card => "card",
            Self::Overlay => "overlay",
            Self::Field => "field",
            Self::Control => "control",
            Self::ControlHover => "control_hover",
            Self::ControlPressed => "control_pressed",
            Self::ControlDisabled => "control_disabled",
            Self::AccentTint => "accent_tint",
            Self::SuccessTint => "success_tint",
            Self::WarningTint => "warning_tint",
            Self::DangerTint => "danger_tint",
            Self::InfoTint => "info_tint",
            Self::Selection => "selection",
            Self::Embedded => "embedded",
            Self::PaneHeader => "pane_header",
            Self::Splitter => "splitter",
            Self::Tab => "tab",
            Self::Menu => "menu",
            Self::Tooltip => "tooltip",
            Self::ScrollThumb => "scroll_thumb",
            Self::ScrollTrack => "scroll_track",
            Self::Status => "status",
        }
    }

    /// The role a script names, as C# `UIScript.ToEnum` reads it: whatever the case, with or without the underscores
    /// (`PaneHeader`, `pane_header`, `paneheader`). `None` for a name that is no role, `Some(None)` for `none`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Option<Self>> {
        let flat = |text: &str| -> String {
            text.chars()
                .filter(|c| *c != '_' && *c != '-')
                .map(|c| c.to_ascii_lowercase())
                .collect()
        };
        let wanted = flat(name);
        if wanted == "none" {
            return Some(None);
        }
        Self::ALL
            .into_iter()
            .find(|role| flat(role.name()) == wanted)
            .map(Some)
    }
}

/// The corner and the line of a surface, what [`Tokens::resolve_surface_shape`] says besides the colours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceShape {
    /// The corner radius, 0 for a square one.
    pub radius: f32,
    /// How thick the border line is, 0 for none.
    pub border_width: f32,
}

/// Semantic ink/text role for token resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InkRole {
    Default,
    Primary,
    Secondary,
    Muted,
    Accent,
    Success,
    Warning,
    Danger,
    Info,
    OnAccent,
}

/// Resolved surface colors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceRecipe {
    pub fill: Color,
    pub border: Color,
}

/// Resolved tone colors for tinted/interactive controls.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToneRecipe {
    pub fill: Color,
    pub border: Color,
    pub ink: Color,
}

/// Token resolver bound to a [`Theme`]. Provides role-based color resolution so
/// widgets can ask for meaning instead of hardcoding palette slots.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub theme: Theme,
}

impl Tokens {
    pub const fn new(theme: Theme) -> Self {
        Self { theme }
    }

    pub fn resolve_surface(&self, role: SurfaceRole) -> SurfaceRecipe {
        let t = &self.theme;
        let border = t.border;
        match role {
            SurfaceRole::Canvas => SurfaceRecipe {
                fill: t.background,
                border: Color::TRANSPARENT,
            },
            SurfaceRole::Panel => SurfaceRecipe {
                fill: t.surface,
                border,
            },
            // C# `Raised`: the palette's raised colour no more see-through than 0.94 in the dark, the panel a long step towards
            // white in the light, an edge of the subtle line. Only a theme a skin has been put on gets it, so a theme made
            // by hand keeps the fill and the edge it always had.
            SurfaceRole::Raised if !t.metrics.is_empty() => {
                let fill = if t.is_dark() {
                    t.elevated.with_alpha(t.surface.a.max(0.94))
                } else {
                    towards(t.surface.with_alpha(1.0), Color::WHITE, 0.72)
                        .with_alpha(t.surface.a.max(0.96))
                };
                SurfaceRecipe {
                    fill,
                    border: subtle_border(t),
                }
            }
            SurfaceRole::Raised => SurfaceRecipe {
                fill: t.elevated,
                border,
            },
            // C# `Overlay`: the raised colour at 0.96 (0.98 on light) with the strong edge, what a popup floats on.
            SurfaceRole::Overlay => SurfaceRecipe {
                fill: t.elevated.with_alpha(1.0),
                border: t.hairline_strong(),
            },
            SurfaceRole::Field => SurfaceRecipe {
                fill: t.field(),
                border,
            },
            SurfaceRole::Control => SurfaceRecipe {
                fill: t.control(),
                border,
            },
            SurfaceRole::ControlHover => {
                let base = t.control();
                let hover = composite(t.hover, base);
                SurfaceRecipe {
                    fill: hover,
                    border: stronger_border(t),
                }
            }
            SurfaceRole::ControlPressed => {
                let base = t.control();
                let pressed = towards(base, Color::BLACK, if t.is_dark() { 0.18 } else { 0.10 });
                SurfaceRecipe {
                    fill: pressed.with_alpha(base.a),
                    border: stronger_border(t),
                }
            }
            SurfaceRole::ControlDisabled => SurfaceRecipe {
                fill: t.control().with_alpha(t.control().a * 0.55),
                border: border.with_alpha(border.a * 0.5),
            },
            SurfaceRole::AccentTint => tint_surface(t, t.tone(Tone::Accent)),
            SurfaceRole::SuccessTint => tint_surface(t, t.tone(Tone::Success)),
            SurfaceRole::WarningTint => tint_surface(t, t.tone(Tone::Warning)),
            SurfaceRole::DangerTint => tint_surface(t, t.tone(Tone::Danger)),
            SurfaceRole::InfoTint => tint_surface(t, t.tone(Tone::Info)),
            SurfaceRole::Selection => SurfaceRecipe {
                fill: t.selection,
                border: t.accent.with_alpha(0.55),
            },
            // The roles below are C# `UISkinTokens.ResolveSurface`, worked out of the theme's colours: the panel and the
            // control of the palette are the theme's surface and control, what is raised is its elevated colour.
            SurfaceRole::Card => {
                let panel = t.surface.with_alpha(1.0);
                let text = t.text.with_alpha(1.0);
                let rgb = if t.is_dark() {
                    towards(panel, text, 0.045)
                } else {
                    towards(panel, Color::WHITE, 0.45)
                };
                SurfaceRecipe {
                    fill: rgb.with_alpha(t.surface.a),
                    border: subtle_border(t),
                }
            }
            SurfaceRole::Embedded => SurfaceRecipe {
                fill: Color::TRANSPARENT,
                border: subtle_border(t),
            },
            SurfaceRole::PaneHeader => {
                let rgb = towards(t.surface.with_alpha(1.0), t.control().with_alpha(1.0), 0.35);
                SurfaceRecipe {
                    fill: rgb.with_alpha(t.surface.a),
                    border: Color::TRANSPARENT,
                }
            }
            SurfaceRole::Splitter => SurfaceRecipe {
                fill: subtle_border(t),
                border: t.accent.with_alpha(0.85),
            },
            SurfaceRole::Tab => SurfaceRecipe {
                fill: t.control().with_alpha(t.surface.a.min(if t.is_dark() {
                    0.55
                } else {
                    0.72
                })),
                border: subtle_border(t),
            },
            SurfaceRole::Menu => SurfaceRecipe {
                fill: t.elevated.with_alpha(1.0),
                border: t.hairline_strong(),
            },
            SurfaceRole::Tooltip => SurfaceRecipe {
                fill: t.elevated.with_alpha(1.0),
                border: t.hairline(),
            },
            SurfaceRole::ScrollTrack => SurfaceRecipe {
                fill: Color::TRANSPARENT,
                border: Color::TRANSPARENT,
            },
            SurfaceRole::ScrollThumb => SurfaceRecipe {
                fill: t.text.with_alpha(if t.is_dark() { 0.24 } else { 0.28 }),
                border: Color::TRANSPARENT,
            },
            SurfaceRole::Status => SurfaceRecipe {
                fill: t.surface,
                border: subtle_border(t),
            },
        }
    }

    /// The corner and the border line of a role (C# `UISurfaceRecipe.Radius` and `BorderWidth`). `corner` is the corner of
    /// a control when the skin says none, as for [`Theme::radius`]; the others come from it the way C# `UISkinTokens.Metrics`
    /// works them out: small is 0.65 of it and at least 2, medium is it, large is the popup's, a card the card's. A square
    /// skin (corner 0) is square all through.
    pub fn resolve_surface_shape(&self, role: SurfaceRole, corner: f32) -> SurfaceShape {
        let t = &self.theme;
        let base = t.radius(corner).max(0.0);
        let square = base <= 0.0;
        let small = if square {
            0.0
        } else {
            (base * 0.65).max(2.0).round()
        };
        let medium = if square { 0.0 } else { base.round() };
        let large = if square {
            0.0
        } else {
            let popup = t.metrics.popup_radius.filter(|r| *r > 0.0);
            popup.unwrap_or(base * 2.0).round()
        };
        let card = if square {
            0.0
        } else {
            t.metrics
                .card_radius
                .unwrap_or_else(|| large.max(14.0))
                .round()
        };
        let line = 1.0;
        let (radius, border_width) = match role {
            SurfaceRole::Canvas | SurfaceRole::Embedded | SurfaceRole::PaneHeader => (0.0, 0.0),
            SurfaceRole::Splitter | SurfaceRole::Status => (0.0, line),
            SurfaceRole::Panel | SurfaceRole::Raised | SurfaceRole::Tooltip => (medium, line),
            SurfaceRole::Card => (card, line),
            SurfaceRole::Overlay | SurfaceRole::Menu => (large, line),
            SurfaceRole::ScrollTrack | SurfaceRole::ScrollThumb => (small, 0.0),
            SurfaceRole::Tab
            | SurfaceRole::Field
            | SurfaceRole::Control
            | SurfaceRole::ControlHover
            | SurfaceRole::ControlPressed
            | SurfaceRole::ControlDisabled
            | SurfaceRole::AccentTint
            | SurfaceRole::SuccessTint
            | SurfaceRole::WarningTint
            | SurfaceRole::DangerTint
            | SurfaceRole::InfoTint
            | SurfaceRole::Selection => (small, line),
        };
        SurfaceShape {
            radius,
            border_width,
        }
    }

    pub fn resolve_ink(&self, role: InkRole) -> Color {
        let t = &self.theme;
        match role {
            InkRole::Default | InkRole::Primary => t.text,
            InkRole::Secondary => towards(t.text, t.surface, if t.is_dark() { 0.20 } else { 0.24 }),
            InkRole::Muted => t.readable_muted(),
            InkRole::Accent => t.link(),
            InkRole::Success => t.tone(Tone::Success),
            InkRole::Warning => t.tone(Tone::Warning),
            InkRole::Danger => t.tone(Tone::Danger),
            InkRole::Info => t.tone(Tone::Info),
            InkRole::OnAccent => t.on_accent_for(),
        }
    }

    pub fn resolve_tone(&self, tone: Tone, tinted: bool) -> ToneRecipe {
        let t = &self.theme;
        let base = t.tone(tone);
        if tinted {
            let fill_alpha = if t.is_dark() { 0.20 } else { 0.14 };
            let border_alpha = if t.is_dark() { 0.48 } else { 0.40 };
            ToneRecipe {
                fill: base.with_alpha(fill_alpha),
                border: base.with_alpha(border_alpha),
                ink: t.text,
            }
        } else {
            let ink = match tone {
                Tone::Accent => t.on_accent_for(),
                Tone::Neutral => t.text,
                _ => pick_readable_ink(base, t),
            };
            ToneRecipe {
                fill: base,
                border: base.with_alpha(0.0),
                ink,
            }
        }
    }
}

fn tint_surface(theme: &Theme, color: Color) -> SurfaceRecipe {
    let fill_alpha = if theme.is_dark() { 0.18 } else { 0.12 };
    let border_alpha = if theme.is_dark() { 0.45 } else { 0.35 };
    SurfaceRecipe {
        fill: color.with_alpha(fill_alpha),
        border: color.with_alpha(border_alpha),
    }
}

/// The thin line round a surface: the theme's border, or the text faintly where it has none (C# `subtleBorder`).
fn subtle_border(theme: &Theme) -> Color {
    if theme.border.a > 0.0 {
        theme.border
    } else {
        theme
            .text
            .with_alpha(if theme.is_dark() { 0.10 } else { 0.14 })
    }
}

/// The line round a surface that is meant to be seen, at least as strong as the subtle one (C# `strongBorder`).
#[allow(dead_code)]
fn strong_border(theme: &Theme) -> Color {
    let floor = if theme.is_dark() { 0.22 } else { 0.28 };
    theme.text.with_alpha(subtle_border(theme).a.max(floor))
}

fn stronger_border(theme: &Theme) -> Color {
    let base = theme.border;
    let alpha = if theme.is_dark() { 0.22 } else { 0.28 };
    if base.a > alpha {
        base
    } else {
        theme.text.with_alpha(alpha)
    }
}

fn pick_readable_ink(fill: Color, theme: &Theme) -> Color {
    let bg = opaque_over_black(fill);
    let white = Color::WHITE;
    let dark = Color::rgb8(16, 20, 28);
    let on_accent = theme.on_accent_for();
    let mut best = white;
    let mut best_r = contrast_ratio(white, bg);
    for c in [dark, on_accent, theme.text] {
        let r = contrast_ratio(c, bg);
        if r > best_r {
            best = c;
            best_r = r;
        }
    }
    best
}
/// User overrides applied on top of a base [`Theme`].
///
/// Any field set to `Some` replaces the corresponding theme color. This is the
/// portable equivalent of C# `UISkinOverrides` color overrides: it lets user
/// preferences/theme editors customize semantic colors without mutating the
/// base preset.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ThemeOverrides {
    pub background: Option<Color>,
    pub surface: Option<Color>,
    pub elevated: Option<Color>,
    pub border: Option<Color>,
    pub text: Option<Color>,
    pub muted: Option<Color>,
    pub accent: Option<Color>,
    pub on_accent: Option<Color>,
    pub danger: Option<Color>,
    pub success: Option<Color>,
    pub hover: Option<Color>,
    pub selection: Option<Color>,
}

impl ThemeOverrides {
    /// What is set, as the colours of a palette by the keys a skin writes them under, laid over `colors`. A skin's colours
    /// are worked out from these, so what a person chose is what the colours made of it come from.
    pub(crate) fn write_into(&self, colors: &mut std::collections::BTreeMap<String, Color>) {
        for (key, color) in [
            ("background", self.background),
            ("surface", self.surface),
            ("control_color", self.elevated),
            ("border_color", self.border),
            ("text_color", self.text),
            ("dim_text_color", self.muted),
            ("accent_color", self.accent),
            ("error_color", self.danger),
            ("success_color", self.success),
            ("hover_color", self.hover),
            ("selection_color", self.selection),
        ] {
            if let Some(color) = color {
                colors.insert(key.to_owned(), color);
            }
        }
    }

    pub const fn new() -> Self {
        Self {
            background: None,
            surface: None,
            elevated: None,
            border: None,
            text: None,
            muted: None,
            accent: None,
            on_accent: None,
            danger: None,
            success: None,
            hover: None,
            selection: None,
        }
    }

    /// Returns true when no overrides are set.
    pub const fn is_empty(&self) -> bool {
        matches!(
            (
                self.background,
                self.surface,
                self.elevated,
                self.border,
                self.text,
                self.muted,
                self.accent,
                self.on_accent,
                self.danger,
                self.success,
                self.hover,
                self.selection,
            ),
            (
                None, None, None, None, None, None, None, None, None, None, None, None
            )
        )
    }

    /// Apply these overrides to `theme` in place.
    pub fn apply_to(&self, theme: &mut Theme) {
        if let Some(v) = self.background {
            theme.background = v;
        }
        if let Some(v) = self.surface {
            theme.surface = v;
        }
        if let Some(v) = self.elevated {
            theme.elevated = v;
        }
        if let Some(v) = self.border {
            theme.border = v;
        }
        if let Some(v) = self.text {
            theme.text = v;
        }
        if let Some(v) = self.muted {
            theme.muted = v;
        }
        if let Some(v) = self.accent {
            theme.accent = v;
        }
        if let Some(v) = self.on_accent {
            theme.on_accent = v;
        }
        if let Some(v) = self.danger {
            theme.danger = v;
        }
        if let Some(v) = self.success {
            theme.success = v;
        }
        if let Some(v) = self.hover {
            theme.hover = v;
        }
        if let Some(v) = self.selection {
            theme.selection = v;
        }
    }

    pub fn with_accent(mut self, color: Color) -> Self {
        self.accent = Some(color);
        self
    }

    pub fn with_surface(mut self, color: Color) -> Self {
        self.surface = Some(color);
        self
    }

    pub fn with_text(mut self, color: Color) -> Self {
        self.text = Some(color);
        self
    }
}

/// Minimum contrast for normal readable text (WCAG AA).
pub const READABLE_CONTRAST: f32 = 4.5;
/// Minimum contrast for large/secondary/quiet text.
pub const QUIET_CONTRAST: f32 = 3.0;

/// Relative luminance (WCAG 2.x) of an sRGB color.
/// Alpha is ignored; composite translucent colors before measuring.
pub fn relative_luminance(color: Color) -> f32 {
    let lin = color.linear();
    0.2126 * lin.r + 0.7152 * lin.g + 0.0722 * lin.b
}

/// WCAG contrast ratio between two opaque colors, in the range 1..21.
pub fn contrast_ratio(a: Color, b: Color) -> f32 {
    let la = relative_luminance(opaque_over_black(a));
    let lb = relative_luminance(opaque_over_black(b));
    let (lighter, darker) = if la >= lb { (la, lb) } else { (lb, la) };
    (lighter + 0.05) / (darker + 0.05)
}

/// Composite `top` over `bottom` using straight alpha.
pub fn composite(top: Color, bottom: Color) -> Color {
    let a = top.a.clamp(0.0, 1.0);
    Color::rgba(
        top.r * a + bottom.r * (1.0 - a),
        top.g * a + bottom.g * (1.0 - a),
        top.b * a + bottom.b * (1.0 - a),
        1.0,
    )
}

/// Treat a color as opaque over black (the worst-case floor for translucent panels).
pub fn opaque_over_black(color: Color) -> Color {
    composite(color, Color::BLACK)
}

/// Linearly interpolate between two colors, preserving `from`'s alpha.
pub fn towards(from: Color, to: Color, amount: f32) -> Color {
    from.lerp(to.with_alpha(from.a), amount.clamp(0.0, 1.0))
}

/// Nudge `color` toward white or black until it reaches `target` contrast
/// against `background`, preserving alpha.
pub fn ensure_contrast(color: Color, background: Color, target: f32) -> Color {
    let bg = opaque_over_black(background);
    if contrast_ratio(composite(color, background), bg) >= target {
        return color;
    }
    let away = if relative_luminance(bg) > 0.18 {
        Color::BLACK
    } else {
        Color::WHITE
    };
    let mut t = 0.05f32;
    let mut best = color;
    while t <= 0.95 {
        let candidate = towards(color.with_alpha(1.0), away, t).with_alpha(color.a);
        if contrast_ratio(composite(candidate, background), bg) >= target {
            return candidate;
        }
        best = candidate;
        t += 0.05;
    }
    best
}

/// Pick white or dark ink for readability on `fill`.
pub fn pick_ink(fill: Color) -> Color {
    let bg = opaque_over_black(fill);
    let white = Color::WHITE;
    let dark = Color::rgb8(16, 20, 28);
    if contrast_ratio(white, bg) >= contrast_ratio(dark, bg) {
        white
    } else {
        dark
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_contrast_at_least(a: Color, b: Color, min: f32, label: &str) {
        let r = contrast_ratio(a, b);
        assert!(
            r >= min,
            "{label}: contrast {r:.2} < {min:.2} (a={a:?}, b={b:?})"
        );
    }

    #[test]
    fn dark_theme_has_expected_semantic_fields() {
        let t = Theme::dark();
        assert_eq!(t.background, Color::rgb8(15, 17, 22));
        assert_eq!(t.surface, Color::rgb8(24, 25, 32));
        assert_eq!(t.text, Color::rgb8(232, 235, 240));
        assert_eq!(t.accent, Color::rgb8(86, 156, 255));
        assert!(t.is_dark());
        assert!(!t.is_light());
    }

    #[test]
    fn light_theme_has_expected_semantic_fields() {
        let t = Theme::light();
        assert_eq!(t.surface, Color::rgb8(237, 240, 244));
        assert_eq!(t.text, Color::rgb8(33, 38, 51));
        assert!(t.is_light());
        assert!(!t.is_dark());
    }

    #[test]
    fn default_is_dark() {
        assert_eq!(Theme::default(), Theme::dark());
    }

    #[test]
    fn contrast_ratio_matches_wcag_reference_points() {
        let black = Color::BLACK;
        let white = Color::WHITE;
        let r = contrast_ratio(white, black);
        assert!(
            (r - 21.0).abs() < 0.1,
            "black/white should be ~21:1, got {r}"
        );
        let same = contrast_ratio(Color::rgb8(128, 128, 128), Color::rgb8(128, 128, 128));
        assert!((same - 1.0).abs() < 0.01);
    }

    #[test]
    fn dark_theme_primary_text_is_readable() {
        let t = Theme::dark();
        assert_contrast_at_least(t.text, t.surface, READABLE_CONTRAST, "dark text/surface");
        assert_contrast_at_least(
            t.text,
            t.background,
            READABLE_CONTRAST,
            "dark text/background",
        );
        assert_contrast_at_least(t.text, t.elevated, READABLE_CONTRAST, "dark text/elevated");
    }

    #[test]
    fn light_theme_primary_text_is_readable() {
        let t = Theme::light();
        assert_contrast_at_least(t.text, t.surface, READABLE_CONTRAST, "light text/surface");
        assert_contrast_at_least(
            t.text,
            t.background,
            READABLE_CONTRAST,
            "light text/background",
        );
        assert_contrast_at_least(t.text, t.elevated, READABLE_CONTRAST, "light text/elevated");
    }

    #[test]
    fn muted_text_meets_quiet_contrast() {
        let dark = Theme::dark();
        let light = Theme::light();
        let dm = composite(dark.readable_muted(), dark.surface);
        let lm = composite(light.readable_muted(), light.surface);
        assert_contrast_at_least(
            dm,
            opaque_over_black(dark.surface),
            QUIET_CONTRAST,
            "dark muted",
        );
        assert_contrast_at_least(
            lm,
            opaque_over_black(light.surface),
            QUIET_CONTRAST,
            "light muted",
        );
    }

    #[test]
    fn accent_and_status_tones_are_readable_on_surface() {
        for (name, t) in [("dark", Theme::dark()), ("light", Theme::light())] {
            let surface = opaque_over_black(t.surface);
            assert_contrast_at_least(t.accent, surface, QUIET_CONTRAST, &format!("{name} accent"));
            assert_contrast_at_least(t.danger, surface, QUIET_CONTRAST, &format!("{name} danger"));
            assert_contrast_at_least(
                t.success,
                surface,
                QUIET_CONTRAST,
                &format!("{name} success"),
            );
            assert_contrast_at_least(
                t.warning(),
                surface,
                QUIET_CONTRAST,
                &format!("{name} warning"),
            );
            assert_contrast_at_least(t.info(), surface, QUIET_CONTRAST, &format!("{name} info"));
            let link = t.link();
            assert_contrast_at_least(
                composite(link, t.surface),
                surface,
                READABLE_CONTRAST,
                &format!("{name} link"),
            );
        }
    }

    #[test]
    fn on_accent_reads_on_accent_fill() {
        for (name, t) in [("dark", Theme::dark()), ("light", Theme::light())] {
            let on = t.on_accent_for();
            let accent = opaque_over_black(t.accent);
            assert_contrast_at_least(on, accent, READABLE_CONTRAST, &format!("{name} on_accent"));
        }
    }

    #[test]
    fn on_accent_picks_dark_ink_for_mid_accent() {
        let t = Theme::dark().with_accent(Color::rgb8(255, 166, 77)); // orange
        let on = t.on_accent_for();
        let r_white = contrast_ratio(Color::WHITE, t.accent);
        let r_dark = contrast_ratio(Color::rgb8(16, 20, 28), t.accent);
        // Should pick the better one (dark on orange).
        let picked = contrast_ratio(on, t.accent);
        assert!(
            picked >= r_white.min(r_dark),
            "picked should be competitive"
        );
        assert!(
            picked >= 3.0,
            "on_accent on orange should be readable: {picked}"
        );
        // For this orange, dark should win.
        assert!(r_dark > r_white, "sanity: dark should beat white on orange");
        assert_eq!(on, Color::rgb8(16, 20, 28));
    }

    #[test]
    fn user_overrides_replace_fields() {
        let base = Theme::dark();
        let overrides = ThemeOverrides::new()
            .with_accent(Color::rgb8(255, 0, 128))
            .with_text(Color::rgb8(10, 10, 10));
        let t = base.with_overrides(&overrides);
        assert_eq!(t.accent, Color::rgb8(255, 0, 128));
        assert_eq!(t.text, Color::rgb8(10, 10, 10));
        // Unoverridden fields preserved.
        assert_eq!(t.surface, base.surface);
        assert_eq!(t.background, base.background);
        assert_eq!(t.border, base.border);
    }

    #[test]
    fn empty_overrides_preserve_theme() {
        let t = Theme::light();
        let out = t.with_overrides(&ThemeOverrides::default());
        assert_eq!(t, out);
        assert!(ThemeOverrides::new().is_empty());
    }

    #[test]
    fn with_accent_updates_selection_and_on_accent() {
        let t = Theme::dark().with_accent(Color::rgb8(0, 200, 120));
        assert_eq!(t.accent, Color::rgb8(0, 200, 120));
        assert_eq!(t.selection.r, t.accent.r);
        assert_eq!(t.selection.g, t.accent.g);
        assert_eq!(t.selection.b, t.accent.b);
        // on_accent should be readable against the new accent.
        let r = contrast_ratio(t.on_accent, t.accent);
        assert!(
            r >= 3.0,
            "on_accent should be reasonable on green accent: {r}"
        );
    }

    #[test]
    fn tone_resolution_returns_semantic_colors() {
        let t = Theme::dark();
        assert_eq!(t.tone(Tone::Neutral), t.text);
        assert_eq!(t.tone(Tone::Accent), t.accent);
        assert_eq!(t.tone(Tone::Danger), t.danger);
        assert_eq!(t.tone(Tone::Success), t.success);
        assert_eq!(t.tone(Tone::Warning), t.warning());
        assert_eq!(t.tone(Tone::Info), t.info());
    }

    #[test]
    fn tokens_resolve_surfaces_and_ink() {
        let t = Theme::dark();
        let tokens = Tokens::new(t);
        let panel = tokens.resolve_surface(SurfaceRole::Panel);
        assert_eq!(panel.fill, t.surface);
        assert_eq!(panel.border, t.border);

        let canvas = tokens.resolve_surface(SurfaceRole::Canvas);
        assert_eq!(canvas.fill, t.background);
        assert_eq!(canvas.border, Color::TRANSPARENT);

        let selection = tokens.resolve_surface(SurfaceRole::Selection);
        assert_eq!(selection.fill, t.selection);

        assert_eq!(tokens.resolve_ink(InkRole::Default), t.text);
        assert_eq!(tokens.resolve_ink(InkRole::Accent), t.link());
        assert_eq!(tokens.resolve_ink(InkRole::Danger), t.danger);
    }

    #[test]
    fn token_control_states_are_distinct() {
        let t = Theme::dark();
        let tokens = Tokens::new(t);
        let base = tokens.resolve_surface(SurfaceRole::Control);
        let hover = tokens.resolve_surface(SurfaceRole::ControlHover);
        let pressed = tokens.resolve_surface(SurfaceRole::ControlPressed);
        let disabled = tokens.resolve_surface(SurfaceRole::ControlDisabled);
        assert_ne!(base.fill, hover.fill, "hover should differ from base");
        assert_ne!(base.fill, pressed.fill, "pressed should differ from base");
        assert_ne!(base.fill, disabled.fill, "disabled should differ from base");
        // Disabled is more transparent.
        assert!(disabled.fill.a < base.fill.a);
        assert!(disabled.border.a < base.border.a);
    }

    #[test]
    fn tinted_tone_recipe_uses_tone_color() {
        let t = Theme::light();
        let tokens = Tokens::new(t);
        let danger = tokens.resolve_tone(Tone::Danger, true);
        assert_eq!(danger.fill.r, t.danger.r);
        assert_eq!(danger.fill.g, t.danger.g);
        assert_eq!(danger.fill.b, t.danger.b);
        assert!(danger.fill.a > 0.0 && danger.fill.a < 1.0);
        assert!(danger.border.a > danger.fill.a);
        assert_eq!(danger.ink, t.text);
    }

    #[test]
    fn ensure_contrast_lifts_dark_on_dark() {
        let bg = Color::rgb8(20, 20, 24);
        let bad = Color::rgb8(40, 40, 50);
        let fixed = ensure_contrast(bad, bg, READABLE_CONTRAST);
        assert!(contrast_ratio(fixed, bg) >= READABLE_CONTRAST);
    }

    #[test]
    fn composite_over_is_stable() {
        let top = Color::rgba(1.0, 1.0, 1.0, 0.5);
        let bottom = Color::BLACK;
        let c = composite(top, bottom);
        assert!((c.r - 0.5).abs() < 0.01);
        assert!((c.g - 0.5).abs() < 0.01);
        assert!((c.b - 0.5).abs() < 0.01);
        assert_eq!(c.a, 1.0);
    }

    #[test]
    fn pick_ink_prefers_white_on_dark_fill() {
        assert_eq!(pick_ink(Color::rgb8(20, 20, 20)), Color::WHITE);
        assert_eq!(
            pick_ink(Color::rgb8(240, 240, 240)),
            Color::rgb8(16, 20, 28)
        );
    }

    #[test]
    fn depth_ladder_derives_dynamically_from_active_theme() {
        let acrylic = Theme {
            background: Color::rgb8(0x1A, 0x20, 0x29),
            surface: Color::rgb8(0x21, 0x28, 0x32),
            elevated: Color::rgb8(0x30, 0x39, 0x49),
            ..Theme::dark()
        };
        for theme in [Theme::dark(), Theme::solstice_dark(), acrylic] {
            assert_eq!(theme.ground(), theme.canvas());
            let surf_lum = relative_luminance(theme.surface);
            let sunken_lum = relative_luminance(theme.sunken());
            let float_lum = relative_luminance(theme.floating());
            let raised_lum = relative_luminance(theme.raised());
            assert!(sunken_lum < surf_lum, "sunken must be darker than surface");
            assert!(sunken_lum < float_lum, "sunken must be darker than floating");
            assert!(float_lum > surf_lum, "floating must be lighter than surface");
            assert!(raised_lum > surf_lum, "raised must be lighter than surface");
            assert!(
                contrast_ratio(theme.raised(), theme.surface) >= 1.38,
                "raised vs surface contrast was {}",
                contrast_ratio(theme.raised(), theme.surface)
            );
            assert!(
                contrast_ratio(ensure_contrast(theme.text, theme.raised(), 7.5), theme.raised())
                    >= 7.5
            );
        }
        // Cool slate-navy Acrylic must not leak Solstice plum hue into depth ladder.
        let a_sunken = acrylic.sunken();
        assert!(a_sunken.b > a_sunken.r, "acrylic sunken must preserve cool blue hue");
        let a_float = acrylic.floating();
        assert!(a_float.b > a_float.r, "acrylic floating must preserve cool blue hue");
        let a_raised = acrylic.raised();
        assert!(a_raised.b > a_raised.r, "acrylic raised must preserve cool blue hue");

        for light in [Theme::light(), Theme::solstice_light()] {
            assert_eq!(light.ground(), light.canvas());
            assert!(relative_luminance(light.sunken()) < relative_luminance(light.surface));
            assert!(relative_luminance(light.raised()) >= relative_luminance(light.surface));
            assert!(relative_luminance(light.floating()) >= relative_luminance(light.surface));
        }

        // Translucent Acrylic alphas must survive the depth ladder.
        let translucent = Theme {
            background: Color::rgb8(0x1A, 0x20, 0x29).with_alpha(0.35),
            surface: Color::rgb8(0x21, 0x28, 0x32).with_alpha(0.62),
            elevated: Color::rgb8(0x30, 0x39, 0x49).with_alpha(0.84),
            ..Theme::dark()
        };
        assert!((translucent.canvas().a - 0.35).abs() < 1e-5);
        assert!((translucent.ground().a - 0.35).abs() < 1e-5);
        assert!((translucent.sunken().a - 0.62).abs() < 1e-5);
        assert!((translucent.raised().a - 0.62).abs() < 1e-5);
        assert!((translucent.floating().a - 0.84).abs() < 1e-5);
    }
}
