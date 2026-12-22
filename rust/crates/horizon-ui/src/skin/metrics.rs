//! What a skin script says about sizes, spacing and the look of text and code that is not a colour or a sprite:
//! `row_height`, `text_sizes`, `corner_radius`, `button_padding`, `syntax` and the rest. Read the way the C# loader
//! (`UISkin.Loading.cs`) reads them, with the same limits and the same complaints, so a skin that C# takes the
//! Rust UI takes, and what it says is something a program can ask for, not only something kept in a table.

use std::collections::BTreeMap;

use horizon_core::{Color, Insets};
use horizon_hidl::Value;

use super::surfaces::SurfaceStyles;
use super::{SkinLoadError, parse_color};
use crate::theme::ThemeMetrics;

/// The typed sizes, spacings and palettes of a skin. A `None` is something the skin does not say, so what the program
/// has stays.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SkinMetrics {
    /// How tall a row of a list, a table or a tree is, 0 for as tall as a line of its text and a little.
    pub row_height: Option<f32>,
    /// The size of small print as a text scale (`text_sizes.caption`).
    pub caption_scale: Option<f32>,
    /// The size of body text (`text_sizes.body`, which is also the skin's `text_scale`).
    pub body_scale: Option<f32>,
    /// The size of a heading (`text_sizes.heading`).
    pub heading_scale: Option<f32>,
    /// The size of a title (`text_sizes.title`).
    pub title_scale: Option<f32>,
    pub corner_radius: Option<f32>,
    pub popup_radius: Option<f32>,
    pub card_radius: Option<f32>,
    pub card_inset: Option<f32>,
    /// How tall the header of a pane is, at least 18.
    pub pane_header_height: Option<f32>,
    pub icon_blink: Option<f32>,
    pub icon_scale: Option<f32>,
    pub progress_fill_over_frame: Option<bool>,
    pub button_padding: Option<Insets>,
    pub progress_inset: Option<Insets>,
    pub toggle_size: Option<f32>,
    pub spacing: Option<f32>,
    /// How closely packed the components are, by the name C# gives it.
    pub density: Option<String>,
    /// Whether art drawn big to be shown small is smoothed on its way down.
    pub smooth: Option<bool>,
    /// What code is coloured in, by the kind of token (`keyword`, `text`, `number`, ...).
    pub syntax: BTreeMap<String, Color>,
    /// What the terminal is coloured in, by name.
    pub terminal: BTreeMap<String, Color>,
    /// The icons another set of art calls by other names: `icon_sets.pixel.save = "disk"`.
    pub icon_sets: BTreeMap<String, BTreeMap<String, String>>,
    /// The ramps and edges of the surfaces that have a style of their own (`surface_styles`), a role at a time.
    pub surface_styles: SurfaceStyles,
}

fn number(key: &str, value: &Value) -> Result<f32, SkinLoadError> {
    match value {
        Value::Number(n) => Ok(*n as f32),
        _ => Err(SkinLoadError::new(format!("{key} has to be a number."))),
    }
}

fn flag(key: &str, value: &Value) -> Result<bool, SkinLoadError> {
    match value {
        Value::Bool(b) => Ok(*b),
        _ => Err(SkinLoadError::new(format!(
            "{key} has to be true or false."
        ))),
    }
}

/// A number for all four sides, `vec(horizontal, vertical)` or `vec(left, top, right, bottom)`.
fn edges(key: &str, value: &Value) -> Result<Insets, SkinLoadError> {
    let shape = || {
        SkinLoadError::new(format!(
            "{key} has to be a number, a vec(horizontal, vertical) or a vec(left, top, right, bottom)."
        ))
    };
    let parts: Vec<f32> = match value {
        Value::Number(n) => vec![*n as f32],
        Value::Vector(values) => values.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| item.as_f64().map(|n| n as f32).ok_or_else(shape))
            .collect::<Result<_, _>>()?,
        _ => return Err(shape()),
    };
    match parts.as_slice() {
        [all] => Ok(Insets::all(*all)),
        [horizontal, vertical] => Ok(Insets::symmetric(*horizontal, *vertical)),
        [left, top, right, bottom] => Ok(Insets::new(*left, *top, *right, *bottom)),
        _ => Err(shape()),
    }
}

/// The names of the sixteen colours of a terminal as a theme writes them, black to white and then the bright half
/// (C# `UIPalette.TerminalNames`).
pub const TERMINAL_NAMES: [&str; 16] = [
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

fn palette(key: &str, value: &Value) -> Result<BTreeMap<String, Color>, SkinLoadError> {
    let Some(entries) = value.as_object() else {
        return Err(SkinLoadError::new(format!(
            "{key} has to be an object of colours."
        )));
    };
    let mut colors = BTreeMap::new();
    for (name, color) in entries {
        let color = parse_color(color).ok_or_else(|| {
            SkinLoadError::new(format!("{key}.{name} has to be a colour, vec(r, g, b, a)."))
        })?;
        colors.insert(name.clone(), color);
    }
    Ok(colors)
}

impl SkinMetrics {
    /// Reads the entries of a skin (or of one of its themes) that are about sizes and looks. What is said now
    /// replaces what was said before under the same name; a name that is not one of these is left to the rest.
    pub(super) fn absorb(&mut self, entries: &[(String, Value)]) -> Result<(), SkinLoadError> {
        for (key, value) in entries {
            match key.as_str() {
                "row_height" => self.row_height = Some(number(key, value)?.max(0.0)),
                "text_sizes" => {
                    let Some(sizes) = value.as_object() else {
                        return Err(SkinLoadError::new("text_sizes has to be an object."));
                    };
                    for (role, size) in sizes {
                        let scale = number(&format!("text_sizes.{role}"), size)?;
                        match role.as_str() {
                            "caption" => self.caption_scale = Some(scale),
                            "body" => self.body_scale = Some(scale),
                            "heading" => self.heading_scale = Some(scale),
                            "title" => self.title_scale = Some(scale),
                            other => {
                                return Err(SkinLoadError::new(format!(
                                    "'{other}' isn't a size of text, caption, body, heading or title."
                                )));
                            }
                        }
                    }
                }
                "corner_radius" => self.corner_radius = Some(number(key, value)?.max(0.0)),
                "popup_radius" => self.popup_radius = Some(number(key, value)?),
                "card_radius" => self.card_radius = Some(number(key, value)?.max(0.0)),
                "card_inset" => self.card_inset = Some(number(key, value)?.max(0.0)),
                "pane_header_height" => {
                    self.pane_header_height = Some(number(key, value)?.max(18.0));
                }
                "icon_blink" => self.icon_blink = Some(number(key, value)?.max(0.0)),
                "icon_scale" => self.icon_scale = Some(number(key, value)?),
                "progress_fill_over_frame" => {
                    self.progress_fill_over_frame = Some(flag(key, value)?);
                }
                "button_padding" => self.button_padding = Some(edges(key, value)?),
                "progress_inset" => self.progress_inset = Some(edges(key, value)?),
                "toggle_size" => self.toggle_size = Some(number(key, value)?),
                "spacing" => self.spacing = Some(number(key, value)?),
                "density" => match value {
                    Value::String(name) => self.density = Some(name.clone()),
                    _ => return Err(SkinLoadError::new("density has to be a name.")),
                },
                "smooth" => self.smooth = Some(flag(key, value)?),
                "syntax" => self.syntax.extend(palette(key, value)?),
                // `terminal` and `icon_sets` are replaced as a whole by a theme or a skin that inherits, as in C#; the
                // objects it adds to a role, an icon or a colour of code at a time are `syntax`, `surface_styles`,
                // `regions` and `icons`.
                "terminal" => {
                    let said = palette(key, value)?;
                    if let Some(name) = said
                        .keys()
                        .find(|name| !TERMINAL_NAMES.contains(&name.as_str()))
                    {
                        return Err(SkinLoadError::new(format!(
                            "'{name}' isn't one of a terminal's sixteen colours, they're {}.",
                            TERMINAL_NAMES.join(", ")
                        )));
                    }
                    self.terminal = said;
                }
                "surface_styles" => {
                    let said = SurfaceStyles::read(value)?;
                    self.surface_styles =
                        std::mem::take(&mut self.surface_styles).merged_with(said);
                }
                "icon_sets" => {
                    let Some(sets) = value.as_object() else {
                        return Err(SkinLoadError::new("icon_sets has to be an object."));
                    };
                    let mut said = BTreeMap::new();
                    for (set, names) in sets {
                        let Some(renamed) = names.as_object() else {
                            return Err(SkinLoadError::new(format!(
                                "icon_sets.{set} has to be an object."
                            )));
                        };
                        let mut other = BTreeMap::new();
                        for (name, icon) in renamed {
                            let Value::String(icon) = icon else {
                                return Err(SkinLoadError::new(format!(
                                    "icon_sets.{set}.{name} has to be text."
                                )));
                            };
                            other.insert(name.clone(), icon.clone());
                        }
                        said.insert(set.clone(), other);
                    }
                    self.icon_sets = said;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The metrics a theme carries, what this says over `base`. `text_scale` is the skin's own, which says the body
    /// size when `text_sizes` does not, and `font_size` the size of its default font.
    pub fn to_theme(
        &self,
        base: ThemeMetrics,
        text_scale: f32,
        font_size: Option<f32>,
    ) -> ThemeMetrics {
        let body = self.body_scale.or((text_scale > 0.0).then_some(text_scale));
        ThemeMetrics {
            syntax: base.syntax.overlay(&self.syntax),
            colors: base.colors,
            body_scale: body.or(base.body_scale),
            caption_scale: self.caption_scale.or(base.caption_scale),
            heading_scale: self.heading_scale.or(base.heading_scale),
            title_scale: self.title_scale.or(base.title_scale),
            font_size: font_size.or(base.font_size),
            font_height_ratio: base.font_height_ratio,
            corner_radius: self.corner_radius.or(base.corner_radius),
            popup_radius: self.popup_radius.or(base.popup_radius),
            card_radius: self.card_radius.or(base.card_radius),
            card_inset: self.card_inset.or(base.card_inset),
            row_height: self.row_height.or(base.row_height),
            pane_header_height: self.pane_header_height.or(base.pane_header_height),
            spacing: self.spacing.or(base.spacing),
            toggle_size: self.toggle_size.or(base.toggle_size),
            button_padding: self.button_padding.or(base.button_padding),
            progress_inset: self.progress_inset.or(base.progress_inset),
            icon_scale: self.icon_scale.or(base.icon_scale),
            icon_blink: self.icon_blink.or(base.icon_blink),
            progress_fill_over_frame: self
                .progress_fill_over_frame
                .or(base.progress_fill_over_frame),
            smooth: self.smooth.or(base.smooth),
        }
    }

    /// This laid under `child`: what the child says replaces what this does, what it does not say stays.
    pub(super) fn merged_with(mut self, child: SkinMetrics) -> SkinMetrics {
        macro_rules! over {
            ($($field:ident),+) => {$(
                if child.$field.is_some() {
                    self.$field = child.$field;
                }
            )+};
        }
        over!(
            row_height,
            caption_scale,
            body_scale,
            heading_scale,
            title_scale,
            corner_radius,
            popup_radius,
            card_radius,
            card_inset,
            pane_header_height,
            icon_blink,
            icon_scale,
            progress_fill_over_frame,
            button_padding,
            progress_inset,
            toggle_size,
            spacing,
            density,
            smooth
        );
        self.syntax.extend(child.syntax);
        if !child.terminal.is_empty() {
            self.terminal = child.terminal;
        }
        if !child.icon_sets.is_empty() {
            self.icon_sets = child.icon_sets;
        }
        self.surface_styles =
            std::mem::take(&mut self.surface_styles).merged_with(child.surface_styles);
        self
    }
}
