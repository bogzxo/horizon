//! Script property adapters shared by constructors and live layout handlers.
use super::*;
use crate::controls::TextArea;
use crate::display::{Badge, Meter, Readout};
use crate::editor::CodeEditor;
use crate::code_preview::CodePreview;

fn color(c: Color) -> Value {
    Value::Vector(vec![c.r, c.g, c.b, c.a])
}
fn pair(v: Vec2) -> Value {
    Value::Vector(vec![v.x, v.y])
}
fn strings(items: &[String]) -> Value {
    Value::Array(items.iter().cloned().map(Value::String).collect())
}
fn index(i: Option<usize>) -> Value {
    Value::Number(i.map_or(-1.0, |v| v as f64))
}
fn texts(v: &Value, k: &str) -> Result<Vec<String>, String> {
    v.as_array()
        .ok_or_else(|| format!("{k} expects an array"))?
        .iter()
        .map(|x| to_text(x, k))
        .collect()
}
fn choose(items: &[String], k: &str, v: &Value) -> Result<usize, String> {
    let ix = if k == "value" {
        let text = to_text(v, k)?;
        items.iter().position(|x| x == &text)
    } else {
        v.as_f64()
            .filter(|i| *i >= 0.0 && i.fract() == 0.0)
            .map(|i| i as usize)
    };
    ix.filter(|i| *i < items.len())
        .ok_or_else(|| format!("invalid option for {k}"))
}

pub(super) fn set_bar(b: &mut ProgressBar, k: &str, v: &Value) -> Result<bool, String> {
    match k {
        "ghost" => b.ghost = to_f32(v, k)?.clamp(0.0, 1.0),
        "ghost_color" => b.ghost_color = Some(to_color(v, k)?),
        "fill_color" => {
            let c = to_color(v, k)?;
            b.fill_color = (c.a > 0.0).then_some(c);
        }
        "track_color" => {
            let c = to_color(v, k)?;
            b.track_color = (c.a > 0.0).then_some(c);
        }
        "style" => b.set_style(to_text(v, k)?),
        "reverse" => b.reverse = to_bool(v, k)?,
        "segments" => b.segments = to_f32(v, k)?.max(1.0) as usize,
        "segment_gap" => b.segment_gap = to_f32(v, k)?.max(0.0),
        _ => return Ok(false),
    }
    Ok(true)
}
pub(super) fn set_number(n: &mut NumericBox, k: &str, v: &Value) -> Result<bool, String> {
    match k {
        "value" => n.set_value(v.as_f64().ok_or("expected a number")?),
        "step" => n.step = f64::from(to_f32(v, k)?.max(0.0)),
        "drag_step" => n.drag_step = f64::from(to_f32(v, k)?),
        "allow_decimals" => n.set_allow_decimals(to_bool(v, k)?),
        "is_integer" => n.set_allow_decimals(!to_bool(v, k)?),
        "precision" => n.set_precision(to_f32(v, k)? as usize),
        "empty" => n.set_empty(to_bool(v, k)?),
        "style" => n.set_style(to_text(v, k)?),
        "min" | "max" => {
            let limit = f64::from(to_f32(v, k)?);
            if k == "min" && limit <= n.max {
                n.min = limit;
            } else if k == "max" && limit >= n.min {
                n.max = limit;
            } else {
                return Err("invalid number limits".into());
            }
            n.set_value(n.value);
        }
        _ => return Ok(false),
    }
    Ok(true)
}
impl LayoutHost<'_, '_, '_> {
    pub(super) fn set_control_property(
        &mut self,
        id: WidgetId,
        k: &str,
        v: &Value,
    ) -> Result<(), String> {
        let raw_scale = if matches!(k, "text_scale" | "lbl_scale") {
            to_f32(v, k)?
        } else {
            0.0
        };
        let (size, rel_14) = if matches!(k, "text_scale" | "lbl_scale") {
            (
                self.text_px(
                    if read::<ProgressBar>(self.ui, id).is_some() {
                        text::SMALL
                    } else if read::<Dropdown<String>>(self.ui, id).is_some()
                        || read::<ListBox<String>>(self.ui, id).is_some()
                    {
                        text::NAME
                    } else {
                        14.0
                    },
                    raw_scale,
                ),
                self.relative_text_scale(14.0, 14.0, raw_scale),
            )
        } else {
            (0.0, 0.0)
        };
        let ui = &mut *self.ui;
        let bad = || format!("Can't set widget property '{k}'");
        match k {
            "pos" | "size" | "max_size" | "min_size" | "padding" | "fill" | "anchor" | "pivot" => {
                let style = ui.style_mut(id).ok_or_else(bad)?;
                match k {
                    "pos" => style.position = to_vec2(v, k)? * Vec2::new(1.0, -1.0),
                    "size" => style.size = to_vec2(v, k)?,
                    "min_size" => style.min = to_vec2(v, k)?,
                    "max_size" => style.max = to_vec2(v, k)?,
                    "padding" => style.padding = to_insets(v, k)?,
                    "fill" => style.fill = parse_fill(v)?,
                    "anchor" => style.anchor = parse_origin(v, k)?,
                    _ => style.pivot = Some(parse_origin(v, k)?),
                }
            }
            "layer" => ui.set_layer(id, Some(&to_text(v, k)?)),
            "z" => ui.set_z(id, to_f32(v, k)?.max(0.0) as i32),
            "glass" => ui.set_glass(id, parse_glass(v)?),
            _ if read::<NumericBox>(ui, id).is_some() => {
                if !set_number(control_mut(ui, id)?, k, v)? {
                    return Err(bad());
                }
            }
            _ if read::<ProgressBar>(ui, id).is_some() => {
                let b = control_mut::<ProgressBar>(ui, id)?;
                if k == "text_scale" {
                    b.text_size = size;
                } else if !set_bar(b, k, v)? {
                    return Err(bad());
                }
            }
            _ if read::<Label>(ui, id).is_some() => {
                let l = control_mut::<Label>(ui, id)?;
                match k {
                    "wrap" => l.wrap = to_bool(v, k)?,
                    "markdown" => l.set_markdown(to_bool(v, k)?),
                    "color" => l.color = Some(to_color(v, k)?),
                    "selectable" => l.selectable = to_bool(v, k)?,
                    "text_scale" => l.size = size,
                    "align" => l.align = parse_origin(v, k)?,
                    _ => return Err(bad()),
                }
            }
            _ if read::<TextBox>(ui, id).is_some() => {
                let field = control_mut::<TextBox>(ui, id)?;
                match k {
                    "placeholder" => field.set_placeholder(to_text(v, k)?),
                    "style" => field.set_style(to_text(v, k)?),
                    "max_length" => field.set_max_length(to_f32(v, k)? as usize),
                    "secret" => field.set_secret(to_bool(v, k)?),
                    "text_scale" => field.set_text_scale(rel_14),
                    "button" => field.set_button(to_text(v, k)?),
                    "button_side" => {
                        field.set_button_on_right(super::live::button_side(&to_text(v, k)?)?)
                    }
                    "button_width" => field.set_button_width(to_f32(v, k)?),
                    _ => return Err(bad()),
                }
            }
            _ if read::<Slider>(ui, id).is_some() => {
                let s = control_mut::<Slider>(ui, id)?;
                let n = to_f32(v, k)?;
                match k {
                    "step" => s.step = n.max(0.0),
                    "min" if n <= s.max => s.min = n,
                    "max" if n >= s.min => s.max = n,
                    _ => return Err(bad()),
                }
                s.value = snap_to_step(s.value, s.min, s.max, s.step);
            }
            _ if read::<Dropdown<String>>(ui, id).is_some() => {
                let d = control_mut::<Dropdown<String>>(ui, id)?;
                match k {
                    "index" | "value" => {
                        d.set_selected(choose(d.items(), k, v)?);
                    }
                    "options" | "items" => d.set_items(texts(v, k)?),
                    "max_rows" => d.set_max_rows(to_f32(v, k)? as usize),
                    "text_scale" => d.text_size = size,
                    _ => return Err(bad()),
                }
            }
            _ if read::<ListBox<String>>(ui, id).is_some() => {
                let list = control_mut::<ListBox<String>>(ui, id)?;
                match k {
                    "index" | "value" => list.select_only(choose(list.items(), k, v)?),
                    "items" => list.set_items(texts(v, k)?),
                    "row_height" => list.set_row_height(to_f32(v, k)?.max(1.0)),
                    "text_scale" => list.text_size = size,
                    _ => return Err(bad()),
                }
            }
            _ if read::<Selector>(ui, id).is_some() => {
                let s = control_mut::<Selector>(ui, id)?;
                match k {
                    "index" | "value" => s.set_index(choose(s.options(), k, v)?),
                    "items" | "options" => s.set_options(texts(v, k)?),
                    "text_scale" => s.text_scale = size / 14.0,
                    _ => return Err(bad()),
                }
            }
            _ if read::<TabPanel>(ui, id).is_some() => {
                let tabs = control_mut::<TabPanel>(ui, id)?;
                match k {
                    "selected" | "index" => {
                        tabs.select(choose(tabs.tabs(), k, v)?);
                    }
                    "tabs" => tabs.set_tabs(texts(v, k)?),
                    "prev_hint" => tabs.prev_hint = to_text(v, k)?,
                    "next_hint" => tabs.next_hint = to_text(v, k)?,
                    "text_scale" => {
                        tabs.text_scale = if raw_scale > 0.0 { size / 14.0 } else { 0.0 }
                    }
                    _ => return Err(bad()),
                }
            }
            _ if read::<TextArea>(ui, id).is_some() => {
                let area = control_mut::<TextArea>(ui, id)?;
                match k {
                    "placeholder" => area.hint = to_text(v, k)?,
                    "read_only" => area.set_read_only(to_bool(v, k)?),
                    _ => return Err(bad()),
                }
            }
            _ if read::<CodeEditor>(ui, id).is_some() => {
                let e = control_mut::<CodeEditor>(ui, id)?;
                match k {
                    "read_only" => e.read_only = to_bool(v, k)?,
                    "line_numbers" => e.line_numbers = to_bool(v, k)?,
                    "highlight" => e.highlight = to_bool(v, k)?,
                    "check_syntax" => e.check_syntax = to_bool(v, k)?,
                    "text_scale" => e.set_font_size(size),
                    "color" => e.background = Some(to_color(v, k)?),
                    _ => return Err(bad()),
                }
            }
            "line_numbers" => control_mut::<CodePreview>(ui, id)?.line_numbers = to_bool(v, k)?,
            "lbl_scale" | "text_scale" => control_mut::<Button>(ui, id)?.set_label_scale(rel_14),
            "primary" => control_mut::<Button>(ui, id)?.set_as(Variant::Primary, to_bool(v, k)?),
            "expanded" => control_mut::<Collapsible>(ui, id)?.set_expanded(to_bool(v, k)?),
            "title" => control_mut::<TitleBar>(ui, id)?.title = to_text(v, k)?,
            "color" if read::<ColorPicker>(ui, id).is_some() => {
                control_mut::<ColorPicker>(ui, id)?.set_color(to_color(v, k)?)
            }
            "color" => control_mut::<Panel>(ui, id)?.color = Some(to_color(v, k)?),
            "radius" => control_mut::<Panel>(ui, id)?.radius = to_f32(v, k)?.max(0.0),
            "value" => control_mut::<Meter>(ui, id)?.value = to_f32(v, k)?,
            "unit" => control_mut::<Readout>(ui, id)?.unit = to_text(v, k)?,
            _ => return Err(bad()),
        }
        Ok(())
    }

    pub(super) fn get_control_property(&self, id: WidgetId, k: &str) -> Result<Value, String> {
        let ui = &*self.ui;
        let bad = || format!("Can't read widget property '{k}'");
        let style = ui.style(id).ok_or_else(bad)?;
        let number = |v: f32| Value::Number(f64::from(v));
        Ok(match k {
            "text_scale" | "lbl_scale" => {
                if let Some(b) = read::<TextBox>(ui, id) {
                    return Ok(number(self.relative_to_script(14.0, 14.0, b.text_scale())));
                }
                if let Some(b) = read::<Button>(ui, id) {
                    return Ok(number(self.relative_to_script(14.0, 14.0, b.label_scale())));
                }
                let (px, base) = if let Some(label) = read::<Label>(ui, id) {
                    (label.size, 14.)
                } else if let Some(b) = read::<ProgressBar>(ui, id) {
                    (b.text_size, text::SMALL)
                } else if let Some(e) = read::<CodeEditor>(ui, id) {
                    (e.font_size(), 14.)
                } else if let Some(b) = read::<Dropdown<String>>(ui, id) {
                    (b.text_size, text::NAME)
                } else if let Some(b) = read::<ListBox<String>>(ui, id) {
                    (b.text_size, text::NAME)
                } else if let Some(b) = read::<TabPanel>(ui, id) {
                    (b.text_scale * 14., 14.)
                } else if let Some(b) = read::<Selector>(ui, id) {
                    (b.text_scale * 14., 14.)
                } else {
                    return Err(bad());
                };
                number(px / self.text_px(base, 1.0))
            }
            "pos" => pair(style.position * Vec2::new(1.0, -1.0)),
            "size" => pair(style.size),
            "min_size" => pair(style.min),
            "max_size" => pair(style.max),
            "layer" => Value::String(ui.layer(id).unwrap_or_default().to_owned()),
            "tooltip" => Value::String(ui.tooltip(id).unwrap_or_default().to_owned()),
            "scale" => pair(ui.visual(id).map_or(Vec2::ONE, |v| v.scale)),
            "lift" => number(ui.visual(id).map_or(0.0, |v| v.lift)),
            "text" | "label" => Value::String(if let Some(e) = read::<CodeEditor>(ui, id) {
                e.document().text()
            } else {
                read::<Label>(ui, id)
                    .map(Label::text)
                    .or_else(|| read::<TextBox>(ui, id).map(TextBox::text))
                    .or_else(|| read::<TextArea>(ui, id).map(TextArea::text))
                    .or_else(|| read::<NumericBox>(ui, id).map(NumericBox::text))
                    .or_else(|| read::<Button>(ui, id).map(|b| b.label.as_str()))
                    .or_else(|| read::<Toggle>(ui, id).map(|b| b.label.as_str()))
                    .or_else(|| read::<CodePreview>(ui, id).map(CodePreview::text))
                    .or_else(|| read::<Readout>(ui, id).map(|r| r.value.as_str()))
                    .or_else(|| read::<Badge>(ui, id).map(|b| b.text.as_str()))
                    .ok_or_else(bad)?
                    .to_owned()
            }),
            _ if let Some(n) = read::<NumericBox>(ui, id) => match k {
                "value" => Value::Number(n.value),
                "step" => Value::Number(n.step),
                "drag_step" => Value::Number(n.drag_step),
                "precision" => Value::Number(n.precision as f64),
                "empty" => Value::Bool(n.empty),
                "style" => Value::String(n.style().to_owned()),
                "min" => Value::Number(n.min),
                "max" => Value::Number(n.max),
                "is_integer" => Value::Bool(!n.allow_decimals),
                "allow_decimals" => Value::Bool(n.allow_decimals),
                _ => return Err(bad()),
            },
            _ if let Some(b) = read::<ProgressBar>(ui, id) => match k {
                "ghost" => number(b.ghost),
                "ghost_color" => color(b.ghost_color.unwrap_or(ui.theme.danger)),
                "reverse" => Value::Bool(b.reverse),
                "fill_color" => color(b.fill_color.unwrap_or(Color::rgba(0.0, 0.0, 0.0, 0.0))),
                "track_color" => color(b.track_color.unwrap_or(Color::rgba(0.0, 0.0, 0.0, 0.0))),
                "style" => Value::String(b.style().to_owned()),
                "segments" => Value::Number(b.segments as f64),
                "segment_gap" => number(b.segment_gap),
                _ => return Err(bad()),
            },
            _ if let Some(s) = read::<Slider>(ui, id) => number(match k {
                "min" => s.min,
                "max" => s.max,
                "step" => s.step,
                "value" => s.value,
                _ => return Err(bad()),
            }),
            _ if let Some(l) = read::<Label>(ui, id) => match k {
                "wrap" => Value::Bool(l.wrap),
                "markdown" => Value::Bool(l.markdown()),
                "selectable" => Value::Bool(l.selectable),
                "color" => color(l.color.unwrap_or(Color::WHITE)),
                _ => return Err(bad()),
            },
            _ if let Some(t) = read::<TextBox>(ui, id) => match k {
                "placeholder" => Value::String(t.placeholder.clone()),
                "style" => Value::String(t.style().to_owned()),
                "max_length" => Value::Number(t.max_length() as f64),
                "secret" => Value::Bool(t.is_secret()),
                "button" => Value::String(t.button_label().to_owned()),
                "button_side" => {
                    Value::String(if t.button_on_right() { "right" } else { "left" }.to_owned())
                }
                "button_width" => Value::Number(f64::from(t.button_width())),
                _ => return Err(bad()),
            },
            _ if let Some(d) = read::<Dropdown<String>>(ui, id) => match k {
                "index" => index(d.selected()),
                "value" => Value::String(d.selected_item().cloned().unwrap_or_default()),
                "items" | "options" => strings(d.items()),
                "max_rows" => Value::Number(d.max_rows() as f64),
                _ => return Err(bad()),
            },
            _ if let Some(l) = read::<ListBox<String>>(ui, id) => match k {
                "index" => index(l.current_item()),
                "value" => Value::String(
                    l.current_item()
                        .and_then(|i| l.items().get(i))
                        .cloned()
                        .unwrap_or_default(),
                ),
                "items" => strings(l.items()),
                "row_height" => number(l.row_height()),
                _ => return Err(bad()),
            },
            _ if let Some(s) = read::<Selector>(ui, id) => match k {
                "index" => index(Some(s.index())),
                "value" => Value::String(s.value().to_owned()),
                "options" | "items" => strings(s.options()),
                _ => return Err(bad()),
            },
            _ if let Some(t) = read::<TabPanel>(ui, id) => match k {
                "selected" | "index" => index(Some(t.selected())),
                "tabs" => strings(t.tabs()),
                "prev_hint" => Value::String(t.prev_hint.clone()),
                "next_hint" => Value::String(t.next_hint.clone()),
                _ => return Err(bad()),
            },
            _ if let Some(area) = read::<TextArea>(ui, id) => match k {
                "placeholder" => Value::String(area.hint.clone()),
                "read_only" => Value::Bool(area.is_read_only()),
                _ => return Err(bad()),
            },
            _ if let Some(e) = read::<CodeEditor>(ui, id) => match k {
                "read_only" => Value::Bool(e.read_only),
                "line_numbers" => Value::Bool(e.line_numbers),
                "highlight" => Value::Bool(e.highlight),
                "check_syntax" => Value::Bool(e.check_syntax),
                "color" => color(e.background.unwrap_or(Color::WHITE)),
                _ => return Err(bad()),
            },
            "line_numbers" => {
                Value::Bool(read::<CodePreview>(ui, id).ok_or_else(bad)?.line_numbers)
            }
            "primary" => Value::Bool(read::<Button>(ui, id).ok_or_else(bad)?.variant() == Variant::Primary),
            "expanded" => Value::Bool(read::<Collapsible>(ui, id).ok_or_else(bad)?.is_expanded()),
            "title" => Value::String(read::<TitleBar>(ui, id).ok_or_else(bad)?.title.clone()),
            "color" if let Some(p) = read::<ColorPicker>(ui, id) => color(p.color()),
            "color" => color(
                read::<Panel>(ui, id)
                    .ok_or_else(bad)?
                    .color
                    .unwrap_or(Color::WHITE),
            ),
            "radius" => number(read::<Panel>(ui, id).ok_or_else(bad)?.radius),
            "unit" => Value::String(read::<Readout>(ui, id).ok_or_else(bad)?.unit.clone()),
            "value" => number(read::<Meter>(ui, id).ok_or_else(bad)?.value),
            _ => return Err(bad()),
        })
    }
}

impl LayoutHost<'_, '_, '_> {
    /// The first edit to a borrowed control captures its pre-script state.
    pub(super) fn save_control(&mut self, id: WidgetId) {
        if self.saved.contains_key(&id) || self.created.contains(&id) {
            return;
        }
        let Some(node) = self.ui.restore_properties(id) else {
            return;
        };
        let mut restore: Restore = Box::new(|_| {});
        macro_rules! capture {
            ($($kind:ty),+)=>{$(
                if let Some(old)=read::<$kind>(self.ui,id).cloned(){
                    restore=Box::new(move|ui|{if let Ok(widget)=control_mut::<$kind>(ui,id){*widget=old;}});
                }
            )+};
        }
        capture!(
            DrawingPanel,
            Label,
            TextBox,
            Button,
            Toggle,
            ProgressBar,
            Slider,
            NumericBox,
            Dropdown<String>,
            ListBox<String>,
            Selector,
            TabPanel,
            ColorPicker,
            Panel,
            TitleBar,
            Collapsible,
            FormPanel
        );
        if let Some(e) = read::<CodeEditor>(self.ui, id) {
            let original = e.restore_script_state();
            restore = Box::new(move |ui| {
                if let Ok(e) = control_mut::<CodeEditor>(ui, id) {
                    original(e);
                }
            });
        } else if let Some(area) = read::<TextArea>(self.ui, id) {
            let (text, hint, is_read_only) = (area.text().to_owned(), area.hint.clone(), area.is_read_only());
            restore = Box::new(move |ui| {
                if let Ok(area) = control_mut::<TextArea>(ui, id) {
                    area.begin(&text);
                    area.hint = hint;
                    area.set_read_only(is_read_only);
                }
            });
        } else if let Some(b) = read::<Breadcrumbs>(self.ui, id) {
            let parts = b.parts().to_vec();
            restore = Box::new(move |ui| {
                if let Ok(b) = control_mut::<Breadcrumbs>(ui, id) {
                    b.set(parts);
                }
            });
        } else if let Some(r) = read::<Readout>(self.ui, id) {
            let (value, unit) = (r.value.clone(), r.unit.clone());
            restore = Box::new(move |ui| {
                if let Ok(r) = control_mut::<Readout>(ui, id) {
                    r.value = value;
                    r.unit = unit;
                }
            });
        } else if let Some(m) = read::<Meter>(self.ui, id) {
            let value = m.value;
            restore = Box::new(move |ui| {
                if let Ok(m) = control_mut::<Meter>(ui, id) {
                    m.value = value;
                }
            });
        } else if let Some(b) = read::<Badge>(self.ui, id) {
            let text = b.text.clone();
            restore = Box::new(move |ui| {
                if let Ok(b) = control_mut::<Badge>(ui, id) {
                    b.text = text;
                }
            });
        } else if let Some(c) = read::<CodePreview>(self.ui, id) {
            let (text, lines) = (c.text().to_owned(), c.line_numbers);
            restore = Box::new(move |ui| {
                if let Ok(c) = control_mut::<CodePreview>(ui, id) {
                    c.set_text(text);
                    c.line_numbers = lines;
                }
            });
        }
        self.saved.insert(
            id,
            Box::new(move |ui| {
                restore(ui);
                node(ui);
            }),
        );
    }
}
