//! The properties of a component a script can read and write after the component is made (`panel.radius = 8`,
//! `drawing.zoom`, `form.values`), for the components `properties.rs` has no case for. A property is the name
//! its C# class exposes. `Ok(false)` and `Ok(None)` say the name is not one of these for this kind of widget, so the
//! caller can go on to the other adapters; an `Err` says the value is wrong.
//!
//! Script coordinates are y up, the UI's are y down: a point, a pan or a size of the drawing is turned over here once,
//! on its way in and out, and the control only ever sees y down.

use super::*;
use crate::display::{Badge, Graph, Icon, Meter, Readout, SegmentBar};
use crate::dock_widget::DockHost;
use crate::forms::{FormField, FormKind, FormValue};
use crate::image_view::ImageView;
use crate::lists::TabStripView;
use crate::look::text;
use crate::notices::NotificationFeed;
use crate::panels::{Divider, ScrollPanel, WindowPanel};
use crate::theme::Tone;
use crate::tree_widget::TreeWidget;

fn col(c: Color) -> Value {
    Value::Vector(vec![c.r, c.g, c.b, c.a])
}

/// A vector as a script has it, with the y turned back up.
pub(super) fn up(v: Vec2) -> Value {
    Value::Vector(vec![v.x, -v.y])
}

/// A vector the script wrote, with the y turned down.
pub(super) fn down(v: Vec2) -> Vec2 {
    Vec2::new(v.x, -v.y)
}

fn num(n: f32) -> Value {
    Value::Number(f64::from(n))
}

fn origin_name(origin: Origin) -> &'static str {
    match origin {
        Origin::TopLeft => "top_left",
        Origin::Top => "top",
        Origin::TopRight => "top_right",
        Origin::Left => "left",
        Origin::Center => "center",
        Origin::Right => "right",
        Origin::BottomLeft => "bottom_left",
        Origin::Bottom => "bottom",
        Origin::BottomRight => "bottom_right",
    }
}

fn fill_name(fill: Fill) -> &'static str {
    match fill {
        Fill::None => "none",
        Fill::Horizontal => "horizontal",
        Fill::Vertical => "vertical",
        Fill::Both => "both",
    }
}

fn tone_name(tone: Tone) -> &'static str {
    match tone {
        Tone::Neutral => "neutral",
        Tone::Accent => "accent",
        Tone::Success => "success",
        Tone::Warning => "warning",
        Tone::Danger => "danger",
        Tone::Info => "info",
    }
}

fn role_name(role: SurfaceRole) -> &'static str {
    role.name()
}

/// What a script says an outline is: a colour, and one that is clear is no outline (as C# has it).
fn outline_of(value: &Value) -> Result<Option<Color>, String> {
    let color = to_color(value, "outline")?;
    Ok((color.a > 0.0).then_some(color))
}

/// A panel's own properties, the ones `Panel` says in C#.
fn panel_set(panel: &mut Panel, k: &str, v: &Value) -> Result<bool, String> {
    match k {
        "color" => panel.color = Some(to_color(v, k)?),
        "radius" => panel.radius = to_f32(v, k)?.max(0.0),
        "outline" => panel.outline = outline_of(v)?,
        "inset" => panel.inset = to_f32(v, k)?.max(0.0),
        "clip" => panel.clip = to_bool(v, k)?,
        "stagger" => panel.stagger = to_f32(v, k)?.max(0.0),
        "template" => panel.template = to_text(v, k)?,
        "preview_count" => panel.preview_count = to_f32(v, k)?.max(0.0) as usize,
        "surface_role" => panel.surface = parse_surface_role(v)?,
        "preserve_focus" => panel.preserve_focus = to_bool(v, k)?,
        _ => return Ok(false),
    }
    Ok(true)
}

fn panel_get(panel: &Panel, k: &str) -> Option<Value> {
    Some(match k {
        "color" => col(panel.color.unwrap_or(Color::rgba(0.0, 0.0, 0.0, 0.0))),
        "radius" => num(panel.radius),
        "outline" => col(panel.outline.unwrap_or(Color::rgba(0.0, 0.0, 0.0, 0.0))),
        "inset" => num(panel.inset),
        "clip" => Value::Bool(panel.clip),
        "stagger" => num(panel.stagger),
        "template" => Value::String(panel.template.clone()),
        "preview_count" => Value::Number(panel.preview_count as f64),
        "surface_role" => Value::String(panel.surface.map_or("none", role_name).to_owned()),
        "preserve_focus" => Value::Bool(panel.preserve_focus),
        _ => return None,
    })
}

/// The properties of a stack or a grid, which the layout and not the widget keeps.
fn layout_set(style: &mut Style, k: &str, v: &Value) -> Result<bool, String> {
    match (&mut style.layout, k) {
        (Layout::Stack { spacing, .. }, "spacing") => *spacing = to_f32(v, k)?,
        (Layout::Stack { stretch, .. }, "stretch") => *stretch = to_bool(v, k)?,
        (Layout::Stack { direction, .. }, "direction") => *direction = parse_direction(v)?,
        (Layout::Grid { columns, .. }, "columns") => {
            let wanted = to_f32(v, k)?;
            if wanted < 1.0 {
                return Err("columns must be at least 1".to_owned());
            }
            *columns = wanted as usize;
        }
        (Layout::Grid { spacing, .. }, "spacing") => *spacing = to_f32(v, k)?,
        _ => return Ok(false),
    }
    Ok(true)
}

fn layout_get(style: &Style, k: &str) -> Option<Value> {
    Some(match (&style.layout, k) {
        (Layout::Stack { spacing, .. }, "spacing") => num(*spacing),
        (Layout::Stack { stretch, .. }, "stretch") => Value::Bool(*stretch),
        (Layout::Stack { direction, .. }, "direction") => Value::String(
            match direction {
                Direction::Vertical => "vertical",
                Direction::Horizontal => "horizontal",
            }
            .to_owned(),
        ),
        (Layout::Grid { columns, .. }, "columns") => Value::Number(*columns as f64),
        (Layout::Grid { spacing, .. }, "spacing") => num(*spacing),
        _ => return None,
    })
}

/// What a script's value is to a form: a number, a flag, a text, a list of texts, a list of numbers or an object of
/// texts, by the kind of the field it is for (a `flags` field is written `"standing | crouching"`).
pub(super) fn form_value_of(
    kind: Option<&FormKind>,
    key: &str,
    v: &Value,
) -> Result<FormValue, String> {
    form_value(kind, key, v)
}

fn form_value(kind: Option<&FormKind>, key: &str, v: &Value) -> Result<FormValue, String> {
    let what = format!("the value of '{key}'");
    Ok(match (kind, v) {
        (Some(FormKind::Flags { .. }), Value::String(text)) => FormValue::List(
            text.split('|')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(str::to_owned)
                .collect(),
        ),
        (Some(FormKind::Vec { .. }), Value::Vector(values)) => FormValue::Vec(values.clone()),
        (_, Value::Number(n)) => FormValue::Number(*n as f32),
        (_, Value::Bool(b)) => FormValue::Bool(*b),
        (_, Value::String(text)) => FormValue::Text(text.clone()),
        (_, Value::Vector(values)) => FormValue::Vec(values.clone()),
        (_, Value::Array(items))
            if items.iter().all(|i| matches!(i, Value::Number(_))) && !items.is_empty() =>
        {
            FormValue::Vec(
                items
                    .iter()
                    .map(|item| to_f32(item, &what))
                    .collect::<Result<_, _>>()?,
            )
        }
        (_, Value::Array(items)) => FormValue::List(
            items
                .iter()
                .map(|item| to_text(item, &what))
                .collect::<Result<_, _>>()?,
        ),
        (_, Value::Object(entries)) => FormValue::Pairs(
            entries
                .iter()
                .map(|(name, item)| Ok((name.clone(), to_text(item, &what)?)))
                .collect::<Result<_, String>>()?,
        ),
        _ => {
            return Err(format!(
                "{what} must be a number, a boolean, text, a list or an object"
            ));
        }
    })
}

/// What a form's value is to a script, the other way round.
pub(super) fn form_script_value(kind: Option<&FormKind>, v: &FormValue) -> Value {
    match (kind, v) {
        (Some(FormKind::Flags { .. }), FormValue::List(items)) => Value::String(items.join(" | ")),
        (_, FormValue::Text(text)) => Value::String(text.clone()),
        (_, FormValue::Number(n)) => num(*n),
        (_, FormValue::Bool(b)) => Value::Bool(*b),
        (_, FormValue::Vec(values)) => Value::Vector(values.clone()),
        (_, FormValue::List(items)) => {
            Value::Array(items.iter().cloned().map(Value::String).collect())
        }
        (_, FormValue::Pairs(pairs)) => Value::Object(
            pairs
                .iter()
                .map(|(name, text)| (name.clone(), Value::String(text.clone())))
                .collect(),
        ),
    }
}

/// Which end of a text box its button is at, `"left"` or `"right"`. C# takes anything but `"right"` as the left,
/// here a name that is neither is said to be wrong.
pub(super) fn button_side(name: &str) -> Result<bool, String> {
    match name {
        "right" => Ok(true),
        "left" => Ok(false),
        other => Err(format!(
            "'{other}' isn't a valid side for the button of a textbox. Use left or right."
        )),
    }
}

/// A field of a form the script describes: `{ key, title, kind, choices, default, unset, help, group, read_only,
/// step, components }`, the way C# reads one.
pub(super) fn form_field(item: &Value) -> Result<FormField, String> {
    let Value::Object(entries) = item else {
        return Err("the fields of a form must be a list of objects.".to_owned());
    };
    let get = |name: &str| entries.iter().find(|(k, _)| k == name).map(|(_, v)| v);
    let text = |name: &str| -> Result<Option<String>, String> {
        get(name).map(|v| to_text(v, name)).transpose()
    };
    let key = text("key")?.unwrap_or_default();
    if key.is_empty() {
        return Err("a form field requires a key.".to_owned());
    }
    let kind_name = text("kind")?.unwrap_or_else(|| "text".to_owned());
    let choices = match get("choices") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| to_text(item, "choices"))
            .collect::<Result<Vec<_>, _>>()?,
        _ => Vec::new(),
    };
    let components = get("components")
        .map(|v| to_f32(v, "components"))
        .transpose()?
        .map_or(2, |n| n.max(1.0) as usize);
    let kind = match kind_name.to_ascii_lowercase().as_str() {
        "number" => FormKind::Number,
        "whole" => FormKind::Whole,
        "flag" => FormKind::Flag,
        "text" => FormKind::Text,
        "secret" => FormKind::Secret,
        "choice" => FormKind::Choice { choices },
        "flags" => FormKind::Flags { choices },
        "vec" => FormKind::Vec { components },
        "pairs" => FormKind::Pairs,
        "list" => FormKind::List,
        "cards" => FormKind::Cards { choices },
        other => {
            return Err(format!(
                "'{other}' isn't a field type. Use number, whole, flag, text, choice, flags, vec, pairs, list or secret."
            ));
        }
    };
    let title = text("title")?.unwrap_or_else(|| key.replace('_', " "));
    let mut field = FormField::new(key.clone(), title, kind.clone());
    if let Some(unset) = text("unset")? {
        field = field.placeholder(unset);
    }
    if let Some(help) = text("help")? {
        field = field.help(help);
    }
    if let Some(group) = text("group")? {
        field = field.group(group);
    }
    if let Some(v) = get("read_only") {
        field = field.read_only(to_bool(v, "read_only")?);
    }
    if let Some(v) = get("step") {
        field = field.step(to_f32(v, "step")?);
    } else if kind == FormKind::Whole {
        field = field.step(1.0);
    } else {
        field = field.step(0.1);
    }
    if let Some(v) = get("default").filter(|v| !matches!(v, Value::Null)) {
        field = field.default_value(form_value(Some(&kind), &key, v)?);
    }
    Ok(field)
}

impl LayoutHost<'_, '_, '_> {
    fn ratio_to_script(&self, base: f32, ratio: f32) -> Value {
        num(ratio * base / self.text_px(base, 1.0))
    }

    /// The ratio of a control's default text size that a script's `text_scale` stands for.
    fn script_to_ratio(&self, base: f32, v: &Value, k: &str) -> Result<f32, String> {
        Ok(self.text_px(base, to_f32(v, k)?) / base)
    }

    /// Sets a property of a component by the name C# gives it. Says whether the component has one by that name.
    pub(super) fn set_live_property(
        &mut self,
        id: WidgetId,
        k: &str,
        v: &Value,
    ) -> Result<bool, String> {
        // The ones every component has, with the y of a script's world turned over.
        match k {
            "fill" => {
                let mut style = *self.ui.style(id).ok_or("missing widget")?;
                style.fill = parse_fill(v)?;
                share_line(self.ui, self.ui.parent(id), &mut style);
                *self.ui.style_mut(id).ok_or("missing widget")? = style;
                return Ok(true);
            }
            "anchor" | "pivot" | "padding" => {
                let style = self.ui.style_mut(id).ok_or("missing widget")?;
                match k {
                    "anchor" => style.anchor = parse_origin(v, k)?,
                    "pivot" => style.pivot = Some(parse_origin(v, k)?),
                    _ => style.padding = to_insets(v, k)?,
                }
                return Ok(true);
            }
            _ => {}
        }
        let ratio = |this: &Self, base: f32| this.script_to_ratio(base, v, k);
        let px = |this: &Self, base: f32| Ok::<f32, String>(this.text_px(base, to_f32(v, k)?));
        // For the text that comes from the theme until a size is said: nothing above zero goes back to the theme's.
        let explicit = |this: &Self, base: f32| {
            let scale = to_f32(v, k)?;
            Ok::<f32, String>(if scale > 0.0 {
                this.text_px(base, scale) / base
            } else {
                0.0
            })
        };

        if read::<ScrollPanel>(self.ui, id).is_some() {
            let scroll = control_mut::<ScrollPanel>(self.ui, id)?;
            match k {
                "offset" => scroll.set_offset(to_f32(v, k)?),
                "wheel_step" => scroll.wheel_step = to_f32(v, k)?.max(0.0),
                "bar_width" => scroll.bar_width = to_f32(v, k)?.max(0.0),
                "bar_gap" => scroll.bar_gap = to_f32(v, k)?.max(0.0),
                "fade" => scroll.set_fade(to_f32(v, k)?),
                _ => return panel_set(&mut scroll.backdrop, k, v),
            }
            return Ok(true);
        }
        if read::<Collapsible>(self.ui, id).is_some() {
            let scale = explicit(self, 14.0);
            let c = control_mut::<Collapsible>(self.ui, id)?;
            match k {
                "title" => c.title = to_text(v, k)?,
                "expanded" => c.set_expanded(to_bool(v, k)?),
                "collapse_time" => c.collapse_time = to_f32(v, k)?.max(0.0),
                "header_height" => c.header_height = to_f32(v, k)?.max(0.0),
                "text_scale" => c.text_scale = scale?,
                "title_color" => c.title_color = Some(to_color(v, k)?),
                _ => {
                    if panel_set(&mut c.backdrop, k, v)? {
                        return Ok(true);
                    }
                    let style = self.ui.style_mut(id).ok_or("missing widget")?;
                    return layout_set(style, k, v);
                }
            }
            return Ok(true);
        }
        if read::<TabPanel>(self.ui, id).is_some() {
            let scale = explicit(self, 14.0);
            let t = control_mut::<TabPanel>(self.ui, id)?;
            match k {
                "text_scale" => t.text_scale = scale?,
                "template" => t.set_template(to_text(v, k)?),
                "header_height" => t.header_height = to_f32(v, k)?.max(0.0),
                "header_align" => t.header_align = parse_origin(v, k)?,
                "spacing" => t.spacing = to_f32(v, k)?.max(0.0),
                "tab_padding" => t.tab_padding = to_f32(v, k)?.max(0.0),
                "accent" => t.accent = Some(to_color(v, k)?),
                "color" => t.color = Some(to_color(v, k)?),
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<TitleBar>(self.ui, id).is_some() {
            let scale = ratio(self, 14.0);
            let bar = control_mut::<TitleBar>(self.ui, id)?;
            match k {
                "caption" => bar.caption = to_text(v, k)?,
                "icon" => bar.icon = resolve_icon_text(&to_text(v, k)?),
                "icon_file" => {
                    bar.icon_file = to_text(v, k)?;
                    let mut loaded = std::mem::replace(bar, TitleBar::new(""));
                    let outcome = self.load_title_icon(&mut loaded);
                    *control_mut::<TitleBar>(self.ui, id)? = loaded;
                    outcome?;
                    return Ok(true);
                }
                "pixel_sized" => bar.pixel_sized = to_bool(v, k)?,
                "icon_color" => {
                    let c = to_color(v, k)?;
                    bar.icon_color = (c.a > 0.0).then_some(c);
                }
                "window_buttons" => bar.window_buttons = to_bool(v, k)?,
                "height" => bar.height = to_f32(v, k)?.max(0.0),
                "text_scale" => bar.text_scale = scale?,
                "proxy_path" => bar.proxy_path = to_text(v, k)?,
                "document_modified" => bar.document_modified = to_bool(v, k)?,
                "spacing" | "stretch" => {
                    let style = self.ui.style_mut(id).ok_or("missing widget")?;
                    return layout_set(style, k, v);
                }
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<WindowPanel>(self.ui, id).is_some() {
            let scale = explicit(self, 14.0);
            let w = control_mut::<WindowPanel>(self.ui, id)?;
            match k {
                "title" => w.title = to_text(v, k)?,
                "icon" => w.icon = to_text(v, k)?.trim().to_owned(),
                "closable" => w.closable = to_bool(v, k)?,
                "resize_grip" => w.resize_grip = to_bool(v, k)?,
                "movable" => w.movable = to_bool(v, k)?,
                "title_height" => w.title_height = to_f32(v, k)?.max(0.0),
                "text_scale" => w.text_scale = scale?,
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<Divider>(self.ui, id).is_some() {
            let d = control_mut::<Divider>(self.ui, id)?;
            match k {
                "direction" => d.orientation = parse_orientation(v)?,
                "thickness" => d.thickness = to_f32(v, k)?.max(0.0),
                "color" => d.color = Some(to_color(v, k)?),
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<Spacer>(self.ui, id).is_some() {
            if k != "space" {
                return Ok(false);
            }
            control_mut::<Spacer>(self.ui, id)?.size = to_vec2(v, k)?;
            return Ok(true);
        }
        if read::<Breadcrumbs>(self.ui, id).is_some() {
            let scale = ratio(self, 14.0);
            let b = control_mut::<Breadcrumbs>(self.ui, id)?;
            match k {
                "text_scale" => b.text_scale = scale?,
                "parts" => b.set(texts_of(v, k)?),
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<DrawingPanel>(self.ui, id).is_some() {
            let d = control_mut::<DrawingPanel>(self.ui, id)?;
            match k {
                "zoom" => {
                    d.zoom = to_f32(v, k)?.clamp(DrawingPanel::MIN_ZOOM, DrawingPanel::MAX_ZOOM)
                }
                "pan" => d.pan = down(to_vec2(v, k)?),
                "navigable" => d.pannable = to_bool(v, k)?,
                "color" => d.background = Some(to_color(v, k)?),
                "view_size" => return Err("view_size is read-only.".to_owned()),
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<Badge>(self.ui, id).is_some() {
            let size = px(self, 12.0);
            let b = control_mut::<Badge>(self.ui, id)?;
            match k {
                "text" => b.text = to_text(v, k)?,
                "icon" => b.icon = to_text(v, k)?,
                "tone" => b.tone = super::kinds::parse_tone(v)?,
                "dot" => b.dot = to_bool(v, k)?,
                "pulse" => b.pulse = to_bool(v, k)?,
                "text_scale" => b.font_size = size?,
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<Graph>(self.ui, id).is_some() {
            let g = control_mut::<Graph>(self.ui, id)?;
            match k {
                "bars" => g.set_bars(to_f32(v, k)?.max(1.0) as usize),
                "top" => g.top = to_f32(v, k)?,
                "line" => g.line = to_f32(v, k)?,
                "budget" => g.budget = to_f32(v, k)?,
                "unit" => g.unit = to_text(v, k)?,
                "boxed" => g.boxed = to_bool(v, k)?,
                "bar_width" => g.bar_width = to_f32(v, k)?.max(0.0),
                "peaks_only" => g.peaks_only = to_bool(v, k)?,
                "color" => g.color = Some(to_color(v, k)?),
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<SegmentBar>(self.ui, id).is_some() {
            let s = control_mut::<SegmentBar>(self.ui, id)?;
            match k {
                "whole" => s.whole = to_f32(v, k)?.max(0.0),
                "track_color" => s.track_color = Some(to_color(v, k)?),
                "marker" => s.marker = to_f32(v, k)?,
                "ahead_opacity" => s.ahead_opacity = to_f32(v, k)?.clamp(0.0, 1.0),
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<Meter>(self.ui, id).is_some() {
            let m = control_mut::<Meter>(self.ui, id)?;
            match k {
                "color" => m.color = Some(to_color(v, k)?),
                "track_color" => m.track_color = Some(to_color(v, k)?),
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<Readout>(self.ui, id).is_some() {
            let (text, unit) = (px(self, 16.0), px(self, 12.0));
            let r = control_mut::<Readout>(self.ui, id)?;
            match k {
                "text" => r.value = to_text(v, k)?,
                "text_scale" => r.text_size = text?,
                "unit_scale" => r.unit_size = unit?,
                "color" => r.color = Some(to_color(v, k)?),
                "unit_color" => r.unit_color = Some(to_color(v, k)?),
                "align" => r.align = parse_origin(v, k)?,
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<Icon>(self.ui, id).is_some() {
            let i = control_mut::<Icon>(self.ui, id)?;
            match k {
                "icon" => i.name = to_text(v, k)?,
                "color" => i.color = Some(to_color(v, k)?),
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<NotificationFeed>(self.ui, id).is_some() {
            let scale = explicit(self, text::NAME);
            let stack = control_mut::<NotificationFeed>(self.ui, id)?;
            match k {
                "most_shown" => stack.max_shown = to_f32(v, k)?.max(1.0) as usize,
                "width" => {
                    let width = to_f32(v, k)?;
                    stack.width = if width > 0.0 { width } else { 380.0 };
                }
                "text_scale" => stack.set_text_scale(scale?),
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<StatusBar>(self.ui, id).is_some() {
            let scale = explicit(self, 14.0);
            let s = control_mut::<StatusBar>(self.ui, id)?;
            match k {
                "color" => s.color = Some(to_color(v, k)?),
                "text_color" => s.text_color = Some(to_color(v, k)?),
                "text_scale" => s.text_scale = scale?,
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<MenuBar>(self.ui, id).is_some() {
            if k != "text_scale" {
                return Ok(false);
            }
            let scale = ratio(self, 14.0)?;
            control_mut::<MenuBar>(self.ui, id)?.set_text_scale(scale);
            return Ok(true);
        }
        if read::<ColorPicker>(self.ui, id).is_some() {
            let p = control_mut::<ColorPicker>(self.ui, id)?;
            match k {
                "show_alpha" => p.show_alpha = to_bool(v, k)?,
                "show_intensity" => p.show_intensity = to_bool(v, k)?,
                "intensity" => p.set_intensity(to_f32(v, k)?),
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<Button>(self.ui, id).is_some() {
            let b = control_mut::<Button>(self.ui, id)?;
            match k {
                "align" => b.set_align(&to_text(v, k)?)?,
                "icon" => b.set_icon(&to_text(v, k)?)?,
                "danger" => b.set_as(Variant::Danger, to_bool(v, k)?),
                "tone" => b.set_tone_name(&to_text(v, k)?)?,
                "tinted" => b.set_tinted(to_bool(v, k)?),
                "indicator" => b.set_indicator_name(&to_text(v, k)?)?,
                "animated" => b.set_animated(to_bool(v, k)?),
                "selected" => b.set_selected(to_bool(v, k)?),
                "flat" => b.set_as(Variant::Ghost, to_bool(v, k)?),
                "style" => b.set_style(to_text(v, k)?),
                "suppress_selected_fill" => b.set_suppress_selected_fill(to_bool(v, k)?),
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<Toggle>(self.ui, id).is_some() {
            let scale: Result<f32, String> = if k == "lbl_scale" {
                Ok(self.relative_text_scale(14.0, 14.0, to_f32(v, k)?))
            } else {
                Ok(0.0)
            };
            return match k {
                "label" => {
                    control_mut::<Toggle>(self.ui, id)?.label = to_text(v, k)?;
                    Ok(true)
                }
                "lbl_scale" => {
                    control_mut::<Toggle>(self.ui, id)?.set_label_scale(scale?);
                    Ok(true)
                }
                _ => Ok(false),
            };
        }
        if read::<Slider>(self.ui, id).is_some() {
            if k != "handle" {
                return Ok(false);
            }
            control_mut::<Slider>(self.ui, id)?.set_handle(to_text(v, k)?);
            return Ok(true);
        }
        if read::<Label>(self.ui, id).is_some() {
            match k {
                "code_language" => {
                    let language = to_text(v, k)?;
                    control_mut::<Label>(self.ui, id)?.set_code_language(&language);
                }
                "wrap_around" => {
                    let others = self.widget_list(v, k)?;
                    control_mut::<Label>(self.ui, id)?.set_wrap_around(others);
                }
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<TabStripView>(self.ui, id).is_some() {
            let scale: Result<f32, String> = if k == "text_scale" {
                Ok(self.relative_text_scale(13.0, 13.0, to_f32(v, k)?))
            } else {
                Ok(0.0)
            };
            let t = control_mut::<TabStripView>(self.ui, id)?;
            match k {
                "text_scale" => t.set_text_scale(scale?),
                "max_tab_width" => t.set_max_tab_width(to_f32(v, k)?),
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<DockHost>(self.ui, id).is_some() {
            let dock = control_mut::<DockHost>(self.ui, id)?;
            match k {
                "chrome" | "chrome_style" => super::kinds::apply_dock_chrome_value(dock, v)?,
                "header_height" => dock.set_header_height(to_f32(v, k)?),
                "splitter_size" => dock.set_splitter_size(to_f32(v, k)?),
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if self.ui.get::<RegionImage>(id).is_some() {
            let image = self.ui.get_mut::<RegionImage>(id).ok_or("missing widget")?;
            match k {
                "region" => image.region = to_text(v, k)?,
                "tint" => image.tint = to_color(v, k)?,
                "animated" => image.animated = to_bool(v, k)?,
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<ImageView>(self.ui, id).is_some() {
            match k {
                "tint" => control_mut::<ImageView>(self.ui, id)?.tint = to_color(v, k)?,
                "file" => {
                    let file = to_text(v, k)?;
                    let assets = self.assets.clone().ok_or_else(|| {
                        "an image file requires assets. Load the layout with an asset source."
                            .to_owned()
                    })?;
                    let bytes = assets
                        .read(&file)
                        .ok_or_else(|| format!("can't read '{file}'."))?;
                    let image =
                        horizon_graphics::Image::decode(&bytes, horizon_graphics::Filter::Linear)
                            .map_err(|error| format!("can't read '{file}': {error}"))?;
                    control_mut::<ImageView>(self.ui, id)?.set_image(Some(image));
                }
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<TreeWidget>(self.ui, id).is_some() {
            let size = px(self, 14.0);
            let t = control_mut::<TreeWidget>(self.ui, id)?;
            match k {
                "row_height" => t.set_row_height(to_f32(v, k)?.max(1.0)),
                "text_scale" => t.set_font_size(size?),
                "guides" => t.set_show_guides(to_bool(v, k)?),
                "toggle_on_click" => t.tree_mut().set_toggle_on_click(to_bool(v, k)?),
                "indent" => t.set_indent(to_f32(v, k)?),
                "color" => t.set_color(Some(to_color(v, k)?)),
                "radius" => t.set_radius(to_f32(v, k)?),
                "takes_keys" => t.set_takes_keys(to_bool(v, k)?),
                "focus_line" => t.set_focus_line(to_bool(v, k)?),
                "key_events" => t.set_key_events(to_bool(v, k)?),
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<Table<Vec<String>>>(self.ui, id).is_some() {
            let scale: Result<f32, String> = if k == "text_scale" {
                Ok(self.relative_text_scale(13.0, 13.0, to_f32(v, k)?))
            } else {
                Ok(0.0)
            };
            let t = control_mut::<Table<Vec<String>>>(self.ui, id)?;
            match k {
                "row_height" => t.set_row_height(to_f32(v, k)?.max(1.0)),
                "text_scale" => t.set_text_scale(scale?),
                "freeze_first" => t.set_freeze_first(to_bool(v, k)?),
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if read::<FormPanel>(self.ui, id).is_some() {
            let scale: Result<f32, String> = if k == "text_scale" {
                Ok(self.relative_text_scale(14.0, 13.0, to_f32(v, k)?))
            } else {
                Ok(0.0)
            };
            let f = control_mut::<FormPanel>(self.ui, id)?;
            match k {
                "text_scale" => f.set_text_scale(scale?),
                "caption_width" => f.set_caption_width(to_f32(v, k)?.max(0.0)),
                "row_width" => f.set_row_width(to_f32(v, k)?.max(0.0)),
                "fields" => {
                    let Value::Array(items) = v else {
                        return Err("the fields of a form must be a list of objects.".to_owned());
                    };
                    f.set_fields(items.iter().map(form_field).collect::<Result<_, _>>()?);
                }
                "values" => {
                    let Value::Object(entries) = v else {
                        return Err("the values of a form must be an object with one entry per field.".to_owned());
                    };
                    let mut values = BTreeMap::new();
                    for (key, value) in entries {
                        let kind = f.fields().iter().find(|x| x.key == *key).map(|x| &x.kind);
                        values.insert(key.clone(), form_value(kind, key, value)?);
                    }
                    f.set_values(values);
                }
                _ => return Ok(false),
            }
            return Ok(true);
        }
        // A stack or a grid of panels: the panel's own properties, then the layout's.
        if read::<Panel>(self.ui, id).is_some() {
            if panel_set(control_mut::<Panel>(self.ui, id)?, k, v)? {
                return Ok(true);
            }
            let style = self.ui.style_mut(id).ok_or("missing widget")?;
            return layout_set(style, k, v);
        }
        Ok(false)
    }

    /// Reads a property of a component by the name C# gives it, `None` when the component has none by that name.
    pub(super) fn get_live_property(&self, id: WidgetId, k: &str) -> Result<Option<Value>, String> {
        let ui = &*self.ui;
        let style = ui.style(id).ok_or("missing widget")?;
        match k {
            "anchor" => return Ok(Some(Value::String(origin_name(style.anchor).to_owned()))),
            "pivot" => {
                return Ok(Some(Value::String(
                    origin_name(style.pivot.unwrap_or(style.anchor)).to_owned(),
                )));
            }
            "fill" => return Ok(Some(Value::String(fill_name(style.fill).to_owned()))),
            "padding" => {
                let p = style.padding;
                return Ok(Some(Value::Vector(vec![p.left, p.top, p.right, p.bottom])));
            }
            "z" => return Ok(Some(Value::Number(f64::from(ui.z(id).unwrap_or(0))))),
            "glass" => return Ok(Some(num(ui.glass(id).map_or(0.0, |g| g.blur)))),
            _ => {}
        }
        if let Some(s) = read::<ScrollPanel>(ui, id) {
            return Ok(match k {
                "offset" => Some(num(s.offset())),
                "wheel_step" => Some(num(s.wheel_step)),
                "bar_width" => Some(num(s.bar_width)),
                "bar_gap" => Some(num(s.bar_gap)),
                "fade" => Some(num(s.fade())),
                _ => panel_get(&s.backdrop, k),
            });
        }
        if let Some(c) = read::<Collapsible>(ui, id) {
            return Ok(match k {
                "title" => Some(Value::String(c.title.clone())),
                "expanded" => Some(Value::Bool(c.is_expanded())),
                "collapse_time" => Some(num(c.collapse_time)),
                "header_height" => Some(num(c.header_height)),
                "text_scale" => Some(self.ratio_to_script(14.0, c.text_scale)),
                "title_color" => Some(col(c.title_color.unwrap_or(Color::WHITE))),
                _ => panel_get(&c.backdrop, k).or_else(|| layout_get(style, k)),
            });
        }
        if let Some(t) = read::<TabPanel>(ui, id) {
            return Ok(match k {
                "header_height" => Some(num(t.header_height)),
                "header_align" => Some(Value::String(origin_name(t.header_align).to_owned())),
                "spacing" => Some(num(t.spacing)),
                "tab_padding" => Some(num(t.tab_padding)),
                "text_scale" => Some(self.ratio_to_script(14.0, t.text_scale)),
                "template" => Some(Value::String(t.template().to_owned())),
                "accent" => Some(col(t.accent.unwrap_or(Color::WHITE))),
                "color" => Some(col(t.color.unwrap_or(Color::WHITE))),
                _ => None,
            });
        }
        if let Some(bar) = read::<TitleBar>(ui, id) {
            return Ok(match k {
                "caption" => Some(Value::String(bar.caption.clone())),
                "icon" => Some(Value::String(bar.icon.clone())),
                "icon_file" => Some(Value::String(bar.icon_file.clone())),
                "pixel_sized" => Some(Value::Bool(bar.pixel_sized)),
                "icon_color" => Some(col(bar
                    .icon_color
                    .unwrap_or(Color::rgba(0.0, 0.0, 0.0, 0.0)))),
                "window_buttons" => Some(Value::Bool(bar.window_buttons)),
                "height" => Some(num(bar.height)),
                "text_scale" => Some(self.ratio_to_script(14.0, bar.text_scale)),
                "proxy_path" => Some(Value::String(bar.proxy_path.clone())),
                "document_modified" => Some(Value::Bool(bar.document_modified)),
                "spacing" | "stretch" => layout_get(style, k),
                _ => None,
            });
        }
        if let Some(w) = read::<WindowPanel>(ui, id) {
            return Ok(match k {
                "title" => Some(Value::String(w.title.clone())),
                "icon" => Some(Value::String(w.icon.clone())),
                "closable" => Some(Value::Bool(w.closable)),
                "resize_grip" => Some(Value::Bool(w.resize_grip)),
                "movable" => Some(Value::Bool(w.movable)),
                "title_height" => Some(num(w.title_height)),
                "text_scale" => Some(self.ratio_to_script(14.0, w.text_scale)),
                _ => None,
            });
        }
        if let Some(d) = read::<Divider>(ui, id) {
            return Ok(match k {
                "direction" => Some(Value::String(
                    match d.orientation {
                        Orientation::Vertical => "vertical",
                        Orientation::Horizontal => "horizontal",
                    }
                    .to_owned(),
                )),
                "thickness" => Some(num(d.thickness)),
                "color" => Some(col(d.color.unwrap_or(Color::WHITE))),
                _ => None,
            });
        }
        if let Some(s) = read::<Spacer>(ui, id) {
            return Ok((k == "space").then(|| Value::Vector(vec![s.size.x, s.size.y])));
        }
        if let Some(b) = read::<Breadcrumbs>(ui, id) {
            return Ok(match k {
                "text_scale" => Some(self.ratio_to_script(
                    14.0,
                    if b.text_scale > 0.0 {
                        b.text_scale
                    } else {
                        1.0
                    },
                )),
                "parts" => Some(Value::Array(
                    b.parts().iter().cloned().map(Value::String).collect(),
                )),
                _ => None,
            });
        }
        if let Some(d) = read::<DrawingPanel>(ui, id) {
            return Ok(match k {
                "zoom" => Some(num(d.zoom)),
                "pan" => Some(up(d.pan)),
                "navigable" => Some(Value::Bool(d.pannable)),
                "color" => Some(col(d.background.unwrap_or(Color::rgba(0.0, 0.0, 0.0, 0.0)))),
                "view_size" => Some(Value::Vector(vec![d.view_size().x, d.view_size().y])),
                _ => None,
            });
        }
        if let Some(b) = read::<Badge>(ui, id) {
            return Ok(match k {
                "text" => Some(Value::String(b.text.clone())),
                "icon" => Some(Value::String(b.icon.clone())),
                "tone" => Some(Value::String(tone_name(b.tone).to_owned())),
                "dot" => Some(Value::Bool(b.dot)),
                "pulse" => Some(Value::Bool(b.pulse)),
                "text_scale" => Some(num(b.font_size / self.text_px(12.0, 1.0))),
                _ => None,
            });
        }
        if let Some(g) = read::<Graph>(ui, id) {
            return Ok(match k {
                "bars" => Some(Value::Number(g.bars() as f64)),
                "top" => Some(num(g.top)),
                "line" => Some(num(g.line)),
                "budget" => Some(num(g.budget)),
                "unit" => Some(Value::String(g.unit.clone())),
                "boxed" => Some(Value::Bool(g.boxed)),
                "bar_width" => Some(num(g.bar_width)),
                "peaks_only" => Some(Value::Bool(g.peaks_only)),
                "color" => Some(col(g.color.unwrap_or(Color::WHITE))),
                _ => None,
            });
        }
        if let Some(s) = read::<SegmentBar>(ui, id) {
            return Ok(match k {
                "whole" => Some(num(s.whole)),
                "track_color" => Some(col(s.track_color.unwrap_or(Color::WHITE))),
                "marker" => Some(num(s.marker)),
                "ahead_opacity" => Some(num(s.ahead_opacity)),
                _ => None,
            });
        }
        if let Some(m) = read::<Meter>(ui, id) {
            return Ok(match k {
                "color" => Some(col(m.color.unwrap_or(Color::WHITE))),
                "track_color" => Some(col(m.track_color.unwrap_or(Color::WHITE))),
                _ => None,
            });
        }
        if let Some(r) = read::<Readout>(ui, id) {
            return Ok(match k {
                "text_scale" => Some(num(r.text_size / self.text_px(16.0, 1.0))),
                "unit_scale" => Some(num(r.unit_size / self.text_px(12.0, 1.0))),
                "color" => Some(col(r.color.unwrap_or(Color::WHITE))),
                "unit_color" => Some(col(r.unit_color.unwrap_or(Color::WHITE))),
                "align" => Some(Value::String(origin_name(r.align).to_owned())),
                _ => None,
            });
        }
        if let Some(i) = read::<Icon>(ui, id) {
            return Ok(match k {
                "icon" => Some(Value::String(i.name.clone())),
                "color" => Some(col(i.color.unwrap_or(Color::WHITE))),
                _ => None,
            });
        }
        if let Some(t) = read::<NotificationFeed>(ui, id) {
            return Ok(match k {
                "most_shown" => Some(Value::Number(t.max_shown as f64)),
                "width" => Some(num(t.width)),
                "text_scale" => Some(num(self.relative_to_script(text::NAME, text::NAME, t.text_scale()))),
                _ => None,
            });
        }
        if let Some(s) = read::<StatusBar>(ui, id) {
            return Ok(match k {
                "color" => Some(col(s.color.unwrap_or(Color::WHITE))),
                "text_color" => Some(col(s.text_color.unwrap_or(Color::WHITE))),
                "text_scale" => Some(self.ratio_to_script(14.0, s.text_scale)),
                _ => None,
            });
        }
        if let Some(m) = read::<MenuBar>(ui, id) {
            return Ok((k == "text_scale").then(|| self.ratio_to_script(14.0, m.text_scale())));
        }
        if let Some(p) = read::<ColorPicker>(ui, id) {
            return Ok(match k {
                "show_alpha" => Some(Value::Bool(p.show_alpha)),
                "show_intensity" => Some(Value::Bool(p.show_intensity)),
                "intensity" => Some(num(p.intensity())),
                _ => None,
            });
        }
        if let Some(b) = read::<Button>(ui, id) {
            return Ok(match k {
                "align" => Some(Value::String(origin_name(b.align()).to_owned())),
                "danger" => Some(Value::Bool(b.variant() == Variant::Danger)),
                "tone" => Some(Value::String(tone_name(b.tone()).to_owned())),
                "tinted" => Some(Value::Bool(b.tinted())),
                "indicator" => Some(Value::String(crate::controls::edges_name(b.indicator()))),
                "animated" => Some(Value::Bool(b.animated())),
                "selected" => Some(Value::Bool(b.selected())),
                "flat" => Some(Value::Bool(b.is_flat())),
                "style" => Some(Value::String(b.style().to_owned())),
                "suppress_selected_fill" => Some(Value::Bool(b.suppress_selected_fill())),
                _ => None,
            });
        }
        if let Some(t) = read::<Toggle>(ui, id) {
            return Ok(match k {
                "label" => Some(Value::String(t.label.clone())),
                "lbl_scale" => Some(num(self.relative_to_script(14.0, 14.0, t.label_scale()))),
                _ => None,
            });
        }
        if let Some(s) = read::<Slider>(ui, id) {
            return Ok((k == "handle").then(|| Value::String(s.handle().to_owned())));
        }
        if let Some(l) = read::<Label>(ui, id) {
            return Ok(match k {
                "code_language" => Some(Value::String(l.code_language().unwrap_or("").to_owned())),
                "wrap_around" => Some(Value::Array(
                    l.wrap_around()
                        .iter()
                        .filter_map(|other| self.widgets.iter().position(|w| w == other))
                        .map(|index| super::widget_handle(self.scope, index))
                        .collect(),
                )),
                _ => None,
            });
        }
        if let Some(t) = read::<TabStripView>(ui, id) {
            return Ok(match k {
                "text_scale" => Some(num(self.relative_to_script(13.0, 13.0, t.text_scale()))),
                "max_tab_width" => Some(num(t.max_tab_width())),
                _ => None,
            });
        }
        if let Some(dock) = read::<DockHost>(ui, id) {
            return Ok(match k {
                "chrome" => Some(Value::Bool(dock.chrome())),
                "chrome_style" => Some(Value::String(
                    super::kinds::dock_chrome_name(dock.chrome_style()).to_owned(),
                )),
                "header_height" => Some(num(dock.effective_header_height())),
                "splitter_size" => Some(num(dock.effective_splitter_size())),
                _ => None,
            });
        }
        if let Some(image) = ui.get::<RegionImage>(id) {
            return Ok(match k {
                "region" => Some(Value::String(image.region.clone())),
                "tint" => Some(col(image.tint)),
                "animated" => Some(Value::Bool(image.animated)),
                _ => None,
            });
        }
        if let Some(image) = read::<ImageView>(ui, id) {
            return Ok((k == "tint").then(|| col(image.tint)));
        }
        if let Some(t) = read::<TreeWidget>(ui, id) {
            return Ok(match k {
                "toggle_on_click" => Some(Value::Bool(t.tree().toggle_on_click())),
                "row_height" => Some(num(t.row_height())),
                "text_scale" => Some(num(t.font_size() / self.text_px(14.0, 1.0))),
                "guides" => Some(Value::Bool(t.show_guides())),
                "indent" => Some(num(t.indent())),
                "color" => Some(col(t.color().unwrap_or(Color::TRANSPARENT))),
                "radius" => Some(num(t.radius())),
                "takes_keys" => Some(Value::Bool(t.takes_keys())),
                "focus_line" => Some(Value::Bool(t.focus_line())),
                "key_events" => Some(Value::Bool(t.key_events())),
                _ => None,
            });
        }
        if let Some(t) = read::<Table<Vec<String>>>(ui, id) {
            return Ok(match k {
                "row_height" => Some(num(t.row_height())),
                "text_scale" => Some(num(self.relative_to_script(13.0, 13.0, t.text_scale()))),
                "freeze_first" => Some(Value::Bool(t.freeze_first())),
                _ => None,
            });
        }
        if let Some(f) = read::<FormPanel>(ui, id) {
            return Ok(match k {
                "caption_width" => Some(num(f.caption_width())),
                "row_width" => Some(num(f.row_width())),
                "text_scale" => Some(num(self.relative_to_script(14.0, 13.0, f.text_scale()))),
                "values" => Some(Value::Object(
                    f.values()
                        .iter()
                        .map(|(key, value)| {
                            let kind = f.fields().iter().find(|x| x.key == *key).map(|x| &x.kind);
                            (key.clone(), form_script_value(kind, value))
                        })
                        .collect(),
                )),
                _ => None,
            });
        }
        if let Some(p) = read::<Panel>(ui, id) {
            return Ok(panel_get(p, k).or_else(|| layout_get(style, k)));
        }
        Ok(None)
    }
}

fn texts_of(v: &Value, k: &str) -> Result<Vec<String>, String> {
    match v {
        Value::Array(items) => items.iter().map(|x| to_text(x, k)).collect(),
        _ => Err(format!("{k} expects an array")),
    }
}
