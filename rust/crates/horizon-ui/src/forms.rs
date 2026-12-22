use crate::{Action, Cursor, EventCtx, Paint, Widget};
use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};
use std::collections::BTreeMap;

const ROW_H: f32 = 28.0;
const GAP: f32 = 6.0;
const CLEAR_W: f32 = 24.0;
const SECTION_H: f32 = 24.0;
const DEFAULT_W: f32 = 360.0;
const TYPED_AFTER: f32 = 0.6;
/// The room between cards, the width a card is given if there is room, and the widest it gets.
const CARD_GAP: f32 = 8.0;
const CARD_PREFERRED: f32 = 108.0;
const CARD_MAX: f32 = 160.0;

#[derive(Clone, Debug, PartialEq)]
pub enum FormKind {
    Text,
    Secret,
    Number,
    Whole,
    Flag,
    Choice {
        choices: Vec<String>,
    },
    Flags {
        choices: Vec<String>,
    },
    Vec {
        components: usize,
    },
    Pairs,
    List,
    /// One of the choices, shown as a grid of cards that are pressed (a settings page's way of showing a few
    /// choices that deserve to be seen together). The value is a [`FormValue::Text`] of the choice.
    Cards {
        choices: Vec<String>,
    },
}

impl FormKind {
    pub fn choice(choices: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self::Choice {
            choices: choices.into_iter().map(Into::into).collect(),
        }
    }

    pub fn cards(choices: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self::Cards {
            choices: choices.into_iter().map(Into::into).collect(),
        }
    }

    /// The choices of a kind that picks among some, empty for the others.
    pub fn choices(&self) -> &[String] {
        match self {
            Self::Choice { choices } | Self::Flags { choices } | Self::Cards { choices } => choices,
            _ => &[],
        }
    }

    pub fn flags(choices: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self::Flags {
            choices: choices.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum FormValue {
    Text(String),
    Number(f32),
    Bool(bool),
    Vec(Vec<f32>),
    List(Vec<String>),
    Pairs(Vec<(String, String)>),
}

impl FormValue {
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<f32> {
        match self {
            Self::Number(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> bool {
        matches!(self, Self::Bool(true))
    }

    pub fn as_vec(&self) -> Option<&[f32]> {
        match self {
            Self::Vec(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[String]> {
        match self {
            Self::List(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_pairs(&self) -> Option<&[(String, String)]> {
        match self {
            Self::Pairs(v) => Some(v),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FormField {
    pub key: String,
    pub title: String,
    pub kind: FormKind,
    pub group: String,
    pub help: String,
    pub placeholder: String,
    pub default: Option<FormValue>,
    pub read_only: bool,
    pub visible: bool,
    pub min: Option<f32>,
    pub max: Option<f32>,
    pub step: f32,
}

impl FormField {
    pub fn new(key: impl Into<String>, title: impl Into<String>, kind: FormKind) -> Self {
        let key = key.into();
        let title = title.into();
        Self {
            key,
            title,
            kind,
            group: String::new(),
            help: String::new(),
            placeholder: String::new(),
            default: None,
            read_only: false,
            visible: true,
            min: None,
            max: None,
            step: 1.0,
        }
    }

    pub fn group(mut self, group: impl Into<String>) -> Self {
        self.group = group.into();
        self
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = help.into();
        self
    }

    pub fn placeholder(mut self, s: impl Into<String>) -> Self {
        self.placeholder = s.into();
        self
    }

    pub fn default_value(mut self, v: FormValue) -> Self {
        self.default = Some(v);
        self
    }

    pub fn read_only(mut self, v: bool) -> Self {
        self.read_only = v;
        self
    }

    pub fn visible(mut self, v: bool) -> Self {
        self.visible = v;
        self
    }

    pub fn range(mut self, min: f32, max: f32) -> Self {
        self.min = Some(min);
        self.max = Some(max);
        self
    }

    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }
}

#[derive(Clone, Debug, Default)]
struct RowLayout {
    key: String,
    label_rect: Rect,
    editor_rect: Rect,
    clear_rect: Rect,
    row_rect: Rect,
    help: String,
    error: String,
}

#[derive(Clone, Debug, Default)]
struct SectionLayout {
    name: String,
    rect: Rect,
    collapsed: bool,
}

#[derive(Clone, Debug)]
pub struct FormPanel {
    fields: Vec<FormField>,
    values: BTreeMap<String, FormValue>,
    errors: BTreeMap<String, String>,
    caption_width: f32,
    row_width: f32,
    /// The scale of the text, `0.0` for the default.
    text_scale: f32,
    /// How much bigger than the default the theme says text is, apart from `text_scale`, which applies over it.
    theme_text: f32,
    /// The card the pointer is on: its field and where it is among the choices.
    hovered_card: Option<(String, usize)>,
    /// A field to scroll into view at the next tick.
    pending_reveal: Option<String>,
    focus_key: Option<String>,
    focus_vec_index: Option<usize>,
    typing: Option<(String, String)>,
    typed_for: f32,
    rows: Vec<RowLayout>,
    sections: Vec<SectionLayout>,
    collapsed: BTreeMap<String, bool>,
    scroll_y: f32,
    content_height: f32,
    hovered_help: Option<String>,
}

impl Default for FormPanel {
    fn default() -> Self {
        Self {
            fields: Vec::new(),
            values: BTreeMap::new(),
            errors: BTreeMap::new(),
            caption_width: 140.0,
            row_width: 0.0,
            text_scale: 0.0,
            theme_text: 1.0,
            hovered_card: None,
            pending_reveal: None,
            focus_key: None,
            focus_vec_index: None,
            typing: None,
            typed_for: 0.0,
            rows: Vec::new(),
            sections: Vec::new(),
            collapsed: BTreeMap::new(),
            scroll_y: 0.0,
            content_height: 0.0,
            hovered_help: None,
        }
    }
}

impl FormPanel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn fields(&self) -> &[FormField] {
        &self.fields
    }

    pub fn set_fields(&mut self, fields: Vec<FormField>) {
        self.fields = fields;
        self.rows.clear();
        self.sections.clear();
    }

    pub fn push_field(&mut self, field: FormField) {
        self.fields.push(field);
    }

    pub fn caption_width(&self) -> f32 {
        self.caption_width
    }

    pub fn set_caption_width(&mut self, w: f32) {
        self.caption_width = w.max(40.0);
    }

    pub fn row_width(&self) -> f32 {
        self.row_width
    }

    pub fn set_row_width(&mut self, w: f32) {
        self.row_width = w.max(0.0);
    }

    /// The scale of the text, `0.0` for the default.
    pub fn text_scale(&self) -> f32 {
        self.text_scale
    }

    /// Scales the text of the captions and the editors; the rows grow with it. `0.0` (or anything that is not a
    /// size) is the default.
    pub fn set_text_scale(&mut self, scale: f32) {
        self.text_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            0.0
        };
    }

    pub fn with_text_scale(mut self, scale: f32) -> Self {
        self.set_text_scale(scale);
        self
    }

    fn scale(&self) -> f32 {
        let own = if self.text_scale > 0.0 {
            self.text_scale
        } else {
            1.0
        };
        own * self.theme_text
    }

    /// A text size at the form's scale.
    fn px(&self, base: f32) -> f32 {
        base * self.scale()
    }

    /// How tall a row of one line is at the text scale.
    pub fn row_height(&self) -> f32 {
        (ROW_H * self.scale()).round().max(16.0)
    }

    /// The columns and the width of a card in a grid of `count` cards as wide as `width`.
    fn card_grid(width: f32, count: usize) -> (usize, f32) {
        if count == 0 {
            return (1, width.max(1.0));
        }
        let columns = (((width + CARD_GAP) / (CARD_PREFERRED + CARD_GAP)) as usize).clamp(1, count);
        let each = ((width - (columns - 1) as f32 * CARD_GAP) / columns as f32)
            .min(CARD_MAX)
            .max(1.0);
        (columns, each)
    }

    /// Where the cards of a field are in the room its editor has, one per choice, in rows from the top left.
    fn card_rects(&self, editor: Rect, count: usize) -> Vec<Rect> {
        let (columns, each) = Self::card_grid(editor.width, count);
        let row_h = self.row_height();
        (0..count)
            .map(|i| {
                Rect::new(
                    editor.x + (i % columns) as f32 * (each + CARD_GAP),
                    editor.y + (i / columns) as f32 * (row_h + CARD_GAP),
                    each,
                    row_h,
                )
            })
            .collect()
    }

    /// How tall the editor of a field is in `editor_w`: a line, or the rows of cards.
    fn editor_height(&self, field: &FormField, editor_w: f32) -> f32 {
        let row_h = self.row_height();
        match &field.kind {
            FormKind::Cards { choices } if !choices.is_empty() => {
                let (columns, _) = Self::card_grid(editor_w, choices.len());
                let rows = choices.len().div_ceil(columns);
                rows as f32 * row_h + (rows - 1) as f32 * CARD_GAP
            }
            _ => row_h,
        }
    }

    /// The width of an editor in a row `width` wide.
    fn editor_width(&self, width: f32) -> f32 {
        (width - self.caption_width - CLEAR_W - GAP * 2.0).max(60.0)
    }

    /// Flags the fields that are set to something that is not one of their choices (a choice, cards or flags),
    /// and clears the error of the ones that are. Nothing is said for a field that is not set.
    pub fn validate_choices(&mut self) {
        for field in &self.fields {
            let choices = field.kind.choices();
            if choices.is_empty()
                && !matches!(field.kind, FormKind::Choice { .. } | FormKind::Cards { .. })
            {
                continue;
            }
            let bad = match (&field.kind, self.values.get(&field.key)) {
                (FormKind::Choice { .. } | FormKind::Cards { .. }, Some(FormValue::Text(t))) => {
                    (!choices.iter().any(|c| c == t)).then(|| t.clone())
                }
                (FormKind::Flags { .. }, value @ Some(_)) => selected_flags(value)
                    .into_iter()
                    .find(|f| !choices.iter().any(|c| c.eq_ignore_ascii_case(f))),
                _ => None,
            };
            match bad {
                Some(value) => {
                    self.errors.insert(
                        field.key.clone(),
                        format!("'{value}' is not one of the choices"),
                    );
                }
                None => {
                    if self
                        .errors
                        .get(&field.key)
                        .is_some_and(|e| e.ends_with("is not one of the choices"))
                    {
                        self.errors.remove(&field.key);
                    }
                }
            }
        }
    }

    /// Scrolls the form so the row of a field is in view.
    fn reveal_row(&mut self, key: &str, bounds: Rect) {
        let (_, rows, total) = self.compute_layout(bounds);
        let Some(row) = rows.iter().find(|r| r.key == key) else {
            return;
        };
        let max = (total - bounds.height).max(0.0);
        let mut scroll = self.scroll_y;
        if row.row_rect.y < bounds.y {
            scroll -= bounds.y - row.row_rect.y;
        } else if row.row_rect.bottom() > bounds.bottom() {
            scroll += row.row_rect.bottom() - bounds.bottom();
        }
        self.scroll_y = scroll.clamp(0.0, max);
    }

    pub fn value(&self, key: &str) -> Option<&FormValue> {
        self.values.get(key)
    }

    pub fn set_value(&mut self, key: impl Into<String>, value: FormValue) {
        self.values.insert(key.into(), value);
    }

    pub fn clear_value(&mut self, key: &str) {
        self.values.remove(key);
    }

    pub fn values(&self) -> &BTreeMap<String, FormValue> {
        &self.values
    }

    pub fn set_values(&mut self, values: BTreeMap<String, FormValue>) {
        self.values = values;
        self.errors.clear();
    }

    pub fn error(&self, key: &str) -> Option<&str> {
        self.errors.get(key).map(String::as_str)
    }

    pub fn set_error(&mut self, key: impl Into<String>, msg: impl Into<String>) {
        self.errors.insert(key.into(), msg.into());
    }

    pub fn clear_error(&mut self, key: &str) {
        self.errors.remove(key);
    }

    pub fn clear_errors(&mut self) {
        self.errors.clear();
    }

    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    pub fn validate_required(&mut self, keys: &[&str]) {
        for key in keys {
            let missing = self.values.get(*key).is_none();
            if missing {
                self.errors.insert((*key).to_owned(), "Required".to_owned());
            } else {
                self.errors.remove(*key);
            }
        }
    }

    pub fn validate_number_ranges(&mut self) {
        for field in &self.fields {
            let Some(FormValue::Number(n)) = self.values.get(&field.key) else {
                continue;
            };
            if let Some(min) = field.min
                && *n < min
            {
                self.errors.insert(field.key.clone(), format!("Min {min}"));
                continue;
            }
            if let Some(max) = field.max
                && *n > max
            {
                self.errors.insert(field.key.clone(), format!("Max {max}"));
                continue;
            }
            self.errors.remove(&field.key);
        }
    }

    pub fn focus_key(&self) -> Option<&str> {
        self.focus_key.as_deref()
    }

    pub fn focus_field(&mut self, key: &str) -> bool {
        if self.fields.iter().any(|f| f.key == key && f.visible) {
            self.focus_key = Some(key.to_owned());
            self.focus_vec_index = None;
            self.pending_reveal = Some(key.to_owned());
            return true;
        }
        false
    }

    pub fn focus_first_error(&mut self) -> bool {
        let key = self
            .fields
            .iter()
            .find(|f| self.errors.contains_key(&f.key) && f.visible)
            .map(|f| f.key.clone());
        if let Some(k) = key {
            self.pending_reveal = Some(k.clone());
            self.focus_key = Some(k);
            self.focus_vec_index = None;
            return true;
        }
        false
    }

    pub fn set_visible(&mut self, key: &str, visible: bool) {
        if let Some(f) = self.fields.iter_mut().find(|f| f.key == key) {
            f.visible = visible;
        }
    }

    pub fn set_read_only(&mut self, key: &str, read_only: bool) {
        if let Some(f) = self.fields.iter_mut().find(|f| f.key == key) {
            f.read_only = read_only;
        }
    }

    pub fn set_group_collapsed(&mut self, group: impl Into<String>, collapsed: bool) {
        self.collapsed.insert(group.into(), collapsed);
    }

    fn width(&self, bounds: Rect) -> f32 {
        self.width_in(bounds.width)
    }

    fn width_in(&self, available: f32) -> f32 {
        if self.row_width > 0.0 {
            self.row_width
        } else {
            available.max(120.0)
        }
    }

    fn is_group_collapsed(&self, group: &str) -> bool {
        if group.is_empty() {
            return false;
        }
        self.collapsed.get(group).copied().unwrap_or(false)
    }

    fn compute_layout(&self, bounds: Rect) -> (Vec<SectionLayout>, Vec<RowLayout>, f32) {
        let mut sections = Vec::new();
        let mut rows = Vec::new();
        let width = self.width(bounds);
        let editor_w = self.editor_width(width);
        let row_h = self.row_height();
        let mut y = bounds.y - self.scroll_y;
        let start_y = y;
        let mut seen_groups: Vec<String> = Vec::new();
        for field in &self.fields {
            if !field.visible {
                continue;
            }
            if !field.group.is_empty() && !seen_groups.iter().any(|g| g == &field.group) {
                seen_groups.push(field.group.clone());
                let collapsed = self.is_group_collapsed(&field.group);
                let rect = Rect::new(bounds.x, y, width, SECTION_H);
                sections.push(SectionLayout {
                    name: field.group.clone(),
                    rect,
                    collapsed,
                });
                y += SECTION_H + 4.0;
                if collapsed {
                    continue;
                }
            } else if !field.group.is_empty() && self.is_group_collapsed(&field.group) {
                continue;
            }
            let error = self.errors.get(&field.key).cloned().unwrap_or_default();
            let editor_h = self.editor_height(field, editor_w);
            let row_rect = Rect::new(bounds.x, y, width, editor_h);
            let label_rect = Rect::new(bounds.x, y, self.caption_width, row_h);
            let editor_rect = Rect::new(bounds.x + self.caption_width + GAP, y, editor_w, editor_h);
            let clear_rect = Rect::new(editor_rect.right() + GAP, y, CLEAR_W, row_h);
            rows.push(RowLayout {
                key: field.key.clone(),
                label_rect,
                editor_rect,
                clear_rect,
                row_rect,
                help: field.help.clone(),
                error: error.clone(),
            });
            y += editor_h + 4.0;
            if !error.is_empty() {
                y += self.px(14.0);
            }
        }
        let total_h = (y - start_y).max(0.0);
        (sections, rows, total_h)
    }

    fn layout(&mut self, bounds: Rect) {
        let (sections, rows, total_h) = self.compute_layout(bounds);
        self.sections = sections;
        self.rows = rows;
        self.content_height = total_h;
        let max_scroll = (self.content_height - bounds.height).max(0.0);
        if self.scroll_y > max_scroll {
            self.scroll_y = max_scroll;
            let (sections, rows, total_h) = self.compute_layout(bounds);
            self.sections = sections;
            self.rows = rows;
            self.content_height = total_h;
        }
    }

    fn field(&self, key: &str) -> Option<&FormField> {
        self.fields.iter().find(|f| f.key == key)
    }

    fn clamp_number(field: &FormField, mut n: f32) -> f32 {
        if matches!(field.kind, FormKind::Whole) {
            n = n.round();
        }
        if let Some(min) = field.min {
            n = n.max(min);
        }
        if let Some(max) = field.max {
            n = n.min(max);
        }
        n
    }

    fn commit_typed(&mut self, ctx: &mut EventCtx) {
        let Some((key, text)) = self.typing.take() else {
            return;
        };
        self.typed_for = 0.0;
        let Some(field) = self.field(&key).cloned() else {
            return;
        };
        match &field.kind {
            FormKind::Number | FormKind::Whole => {
                if text.trim().is_empty() {
                    self.values.remove(&key);
                    ctx.emit(Action::Custom(format!("cleared:{key}")));
                } else if let Ok(parsed) = text.trim().replace(',', ".").parse::<f32>() {
                    let n = Self::clamp_number(&field, parsed);
                    self.values.insert(key.clone(), FormValue::Number(n));
                    ctx.emit(Action::Changed);
                    ctx.emit(Action::Custom(format!("changed:{key}")));
                }
            }
            FormKind::Vec { components } => {
                let comp_idx = self.focus_vec_index.unwrap_or(0);
                let n_comps = (*components).clamp(2, 4);
                if let Ok(parsed) = text.trim().replace(',', ".").parse::<f32>() {
                    let mut vals = match self.values.get(&key).or(field.default.as_ref()) {
                        Some(FormValue::Vec(v)) => v.clone(),
                        _ => vec![0.0; n_comps],
                    };
                    if vals.len() < n_comps {
                        vals.resize(n_comps, 0.0);
                    }
                    if comp_idx < vals.len() {
                        vals[comp_idx] = parsed;
                    }
                    self.values.insert(key.clone(), FormValue::Vec(vals));
                    ctx.emit(Action::Changed);
                    ctx.emit(Action::Custom(format!("changed:{key}")));
                }
            }
            FormKind::Pairs => {
                if text.trim().is_empty() {
                    self.values.remove(&key);
                    ctx.emit(Action::Custom(format!("cleared:{key}")));
                } else {
                    let parsed = parse_pairs(&text);
                    self.values.insert(key.clone(), FormValue::Pairs(parsed));
                    ctx.emit(Action::Changed);
                    ctx.emit(Action::Custom(format!("changed:{key}")));
                }
            }
            FormKind::List => {
                if text.trim().is_empty() {
                    self.values.remove(&key);
                    ctx.emit(Action::Custom(format!("cleared:{key}")));
                } else {
                    let parsed = parse_list(&text);
                    self.values.insert(key.clone(), FormValue::List(parsed));
                    ctx.emit(Action::Changed);
                    ctx.emit(Action::Custom(format!("changed:{key}")));
                }
            }
            _ => {
                if text.is_empty() {
                    self.values.remove(&key);
                    ctx.emit(Action::Custom(format!("cleared:{key}")));
                } else {
                    self.values.insert(key.clone(), FormValue::Text(text));
                    ctx.emit(Action::Changed);
                    ctx.emit(Action::Custom(format!("changed:{key}")));
                }
            }
        }
        self.errors.remove(&key);
        ctx.redraw();
    }

    fn paint_editor(&self, ctx: &mut Paint<'_>, field: &FormField, rect: Rect, focused: bool) {
        let value = self.values.get(&field.key).or(field.default.as_ref());
        let has_error = self.errors.get(&field.key).is_some_and(|e| !e.is_empty());
        let border = if has_error {
            ctx.theme.danger
        } else if focused {
            ctx.theme.accent
        } else {
            ctx.theme.border
        };
        let bg = if field.read_only {
            ctx.theme.surface
        } else {
            ctx.theme.field()
        };
        let muted = ctx.theme.readable_muted();
        let active_typing = self
            .typing
            .as_ref()
            .and_then(|(k, t)| (k == &field.key).then_some(t.as_str()));

        match &field.kind {
            FormKind::Text | FormKind::Secret | FormKind::Pairs | FormKind::List => {
                ctx.canvas.rounded_rect(rect, ctx.theme.radius(4.0), bg);
                ctx.canvas
                    .stroke_rect(rect, ctx.theme.radius(4.0), 1.0, border);
                let text = active_typing
                    .map(str::to_owned)
                    .unwrap_or_else(|| display_value(value, field));
                let shown = if matches!(field.kind, FormKind::Secret) && !text.is_empty() {
                    "•".repeat(text.chars().count().min(32))
                } else {
                    text
                };
                let is_placeholder = shown.is_empty();
                let color = if is_placeholder {
                    muted
                } else {
                    ctx.theme.text
                };
                let shown = if is_placeholder {
                    field.placeholder.clone()
                } else {
                    shown
                };
                draw_text_in(
                    ctx,
                    &shown,
                    Rect::new(
                        rect.x + 6.0,
                        rect.y,
                        (rect.width - 12.0).max(0.0),
                        rect.height,
                    ),
                    self.px(13.0),
                    color,
                );
            }
            FormKind::Number | FormKind::Whole => {
                ctx.canvas.rounded_rect(rect, ctx.theme.radius(4.0), bg);
                ctx.canvas
                    .stroke_rect(rect, ctx.theme.radius(4.0), 1.0, border);
                let text = if let Some(typed) = active_typing {
                    typed.to_owned()
                } else {
                    match value {
                        Some(FormValue::Number(n)) => {
                            format_number_value(*n, field.kind == FormKind::Whole)
                        }
                        _ => field.placeholder.clone(),
                    }
                };
                let color = if active_typing.is_none() && value.is_none() {
                    muted
                } else {
                    ctx.theme.text
                };
                draw_text_in(
                    ctx,
                    &text,
                    Rect::new(
                        rect.x + 6.0,
                        rect.y,
                        (rect.width - 28.0).max(0.0),
                        rect.height,
                    ),
                    self.px(13.0),
                    color,
                );
                let ax = rect.right() - 18.0;
                draw_text_in(
                    ctx,
                    "▴",
                    Rect::new(ax, rect.y, 16.0, rect.height * 0.5),
                    self.px(10.0),
                    muted,
                );
                draw_text_in(
                    ctx,
                    "▾",
                    Rect::new(ax, rect.y + rect.height * 0.5, 16.0, rect.height * 0.5),
                    self.px(10.0),
                    muted,
                );
            }
            FormKind::Flag => {
                let chk = Rect::new(rect.x, rect.y + 5.0, 18.0, 18.0);
                ctx.canvas.rounded_rect(chk, ctx.theme.radius(4.0), bg);
                ctx.canvas
                    .stroke_rect(chk, ctx.theme.radius(4.0), 1.0, border);
                let on = matches!(value, Some(FormValue::Bool(true)));
                if on {
                    ctx.canvas.rounded_rect(
                        Rect::new(chk.x + 4.0, chk.y + 4.0, 10.0, 10.0),
                        2.0,
                        ctx.theme.accent,
                    );
                }
                let label = if value.is_none() && !field.placeholder.is_empty() {
                    field.placeholder.as_str()
                } else if on {
                    "yes"
                } else {
                    "no"
                };
                draw_text_in(
                    ctx,
                    label,
                    Rect::new(
                        rect.x + 26.0,
                        rect.y,
                        (rect.width - 26.0).max(0.0),
                        rect.height,
                    ),
                    self.px(13.0),
                    ctx.theme.text,
                );
            }
            FormKind::Choice { choices } => {
                ctx.canvas.rounded_rect(rect, ctx.theme.radius(4.0), bg);
                ctx.canvas
                    .stroke_rect(rect, ctx.theme.radius(4.0), 1.0, border);
                let text = match value {
                    Some(FormValue::Text(s)) => s.clone(),
                    _ => field.placeholder.clone(),
                };
                let color = if matches!(value, Some(FormValue::Text(_))) {
                    ctx.theme.text
                } else {
                    muted
                };
                draw_text_in(
                    ctx,
                    &text,
                    Rect::new(
                        rect.x + 6.0,
                        rect.y,
                        (rect.width - 24.0).max(0.0),
                        rect.height,
                    ),
                    self.px(13.0),
                    color,
                );
                draw_text_in(
                    ctx,
                    "▾",
                    Rect::new(rect.right() - 18.0, rect.y, 16.0, rect.height),
                    self.px(12.0),
                    muted,
                );
                let _ = choices;
            }
            FormKind::Flags { choices } => {
                let selected = selected_flags(value);
                for (chip, choice) in flag_chip_rects(ctx.font, rect, choices, self.px(12.0)) {
                    let on = selected.iter().any(|s| s.eq_ignore_ascii_case(choice));
                    ctx.canvas.rounded_rect(
                        chip,
                        ctx.theme.radius(4.0),
                        if on { ctx.theme.selection } else { bg },
                    );
                    ctx.canvas.stroke_rect(
                        chip,
                        ctx.theme.radius(4.0),
                        1.0,
                        if on {
                            ctx.theme.accent
                        } else {
                            ctx.theme.border
                        },
                    );
                    draw_text_in(
                        ctx,
                        choice,
                        Rect::new(
                            chip.x + 6.0,
                            chip.y,
                            (chip.width - 12.0).max(0.0),
                            chip.height,
                        ),
                        self.px(12.0),
                        ctx.theme.text,
                    );
                }
            }
            FormKind::Cards { choices } => {
                let chosen = match value {
                    Some(FormValue::Text(s)) => Some(s.as_str()),
                    _ => None,
                };
                if choices.is_empty() {
                    ctx.canvas.rounded_rect(rect, ctx.theme.radius(4.0), bg);
                    ctx.canvas
                        .stroke_rect(rect, ctx.theme.radius(4.0), 1.0, border);
                    draw_text_in(
                        ctx,
                        &field.placeholder,
                        Rect::new(
                            rect.x + 6.0,
                            rect.y,
                            (rect.width - 12.0).max(0.0),
                            rect.height,
                        ),
                        self.px(13.0),
                        muted,
                    );
                }
                for (i, (card, choice)) in self
                    .card_rects(rect, choices.len())
                    .into_iter()
                    .zip(choices)
                    .enumerate()
                {
                    let on = chosen == Some(choice.as_str());
                    let hot = self
                        .hovered_card
                        .as_ref()
                        .is_some_and(|(key, index)| key == &field.key && *index == i);
                    ctx.canvas
                        .rounded_rect(card, ctx.theme.card_radius(6.0), bg);
                    if on {
                        ctx.canvas.rounded_rect(
                            card,
                            ctx.theme.card_radius(6.0),
                            ctx.theme.selection,
                        );
                    } else if hot && !field.read_only {
                        ctx.canvas
                            .rounded_rect(card, ctx.theme.card_radius(6.0), ctx.theme.hover);
                    }
                    let outline = if on {
                        ctx.theme.accent
                    } else if has_error {
                        ctx.theme.danger
                    } else {
                        ctx.theme.border
                    };
                    ctx.canvas.stroke_rect(
                        card,
                        ctx.theme.card_radius(6.0),
                        if on && focused { 2.0 } else { 1.0 },
                        outline,
                    );
                    let color = if field.read_only {
                        muted
                    } else {
                        ctx.theme.text
                    };
                    let size = ctx.font.measure(choice, self.px(12.5));
                    let room = (card.width - 12.0).max(0.0);
                    let inner = Rect::new(
                        card.x + 6.0 + ((room - size.x).max(0.0)) * 0.5,
                        card.y,
                        room.min(size.x.ceil() + 1.0),
                        card.height,
                    );
                    draw_text_in(ctx, choice, inner, self.px(12.5), color);
                }
            }
            FormKind::Vec { components } => {
                let n = (*components).clamp(2, 4);
                let each = ((rect.width - GAP * (n as f32 - 1.0)) / n as f32).max(20.0);
                let vals = match value {
                    Some(FormValue::Vec(v)) => v.clone(),
                    _ => vec![0.0; n],
                };
                for i in 0..n {
                    let r = Rect::new(rect.x + i as f32 * (each + GAP), rect.y, each, rect.height);
                    let comp_focused = focused && self.focus_vec_index == Some(i);
                    let comp_border = if comp_focused {
                        ctx.theme.accent
                    } else {
                        border
                    };
                    ctx.canvas.rounded_rect(r, ctx.theme.radius(4.0), bg);
                    ctx.canvas
                        .stroke_rect(r, ctx.theme.radius(4.0), 1.0, comp_border);
                    let text = if comp_focused && active_typing.is_some() {
                        active_typing.unwrap_or("").to_owned()
                    } else {
                        let v = vals.get(i).copied().unwrap_or(0.0);
                        format_number_value(v, false)
                    };
                    draw_text_in(
                        ctx,
                        &text,
                        Rect::new(r.x + 4.0, r.y, (r.width - 8.0).max(0.0), r.height),
                        self.px(12.0),
                        ctx.theme.text,
                    );
                }
            }
        }
    }

    fn step_number(&mut self, key: &str, dir: f32, ctx: &mut EventCtx) {
        let Some(field) = self.field(key).cloned() else {
            return;
        };
        if field.read_only {
            return;
        }
        let step = if field.step.abs() > 0.0001 {
            field.step.abs()
        } else {
            1.0
        };
        if let FormKind::Vec { components } = field.kind {
            let n = components.clamp(2, 4);
            let idx = self.focus_vec_index.unwrap_or(0).min(n - 1);
            let mut vals = match self.values.get(key).or(field.default.as_ref()) {
                Some(FormValue::Vec(v)) => v.clone(),
                _ => vec![0.0; n],
            };
            if vals.len() < n {
                vals.resize(n, 0.0);
            }
            vals[idx] += dir * step;
            self.values.insert(key.to_owned(), FormValue::Vec(vals));
        } else {
            let cur = match self.values.get(key).or(field.default.as_ref()) {
                Some(FormValue::Number(n)) => *n,
                _ => 0.0,
            };
            let next = Self::clamp_number(&field, cur + dir * step);
            self.values.insert(key.to_owned(), FormValue::Number(next));
        }
        self.errors.remove(key);
        ctx.emit(Action::Changed);
        ctx.emit(Action::Custom(format!("changed:{key}")));
        ctx.redraw();
    }

    /// The card under a point, among the cards of the rows that were last laid out.
    fn card_at(&self, point: Vec2) -> Option<(String, usize)> {
        let row = self.rows.iter().find(|r| point_in(r.row_rect, point))?;
        let FormKind::Cards { choices } = &self.field(&row.key)?.kind else {
            return None;
        };
        self.card_rects(row.editor_rect, choices.len())
            .into_iter()
            .position(|r| point_in(r, point))
            .map(|i| (row.key.clone(), i))
    }

    /// Moves the chosen card by a key: along the row with left and right, between rows with up and down, to
    /// the first and last with home and end. It stops at the ends, a grid does not wrap. A field with no card
    /// chosen starts at the first (or the last going back).
    fn step_card(&mut self, key: &str, choices: &[String], pressed: Key, ctx: &mut EventCtx) {
        if choices.is_empty() {
            return;
        }
        let width = self
            .rows
            .iter()
            .find(|r| r.key == key)
            .map_or(DEFAULT_W, |r| r.editor_rect.width);
        let (columns, _) = Self::card_grid(width, choices.len());
        let last = choices.len() - 1;
        let current = match self.values.get(key) {
            Some(FormValue::Text(s)) => choices.iter().position(|c| c == s),
            _ => None,
        };
        let target = match (pressed, current) {
            (Key::Home, _) => 0,
            (Key::End, _) => last,
            (Key::Left | Key::Up, None) => last,
            (_, None) => 0,
            (Key::Left, Some(i)) => i.saturating_sub(1),
            (Key::Right, Some(i)) => (i + 1).min(last),
            (Key::Up, Some(i)) => i.saturating_sub(columns),
            (Key::Down, Some(i)) => (i + columns).min(last),
            (_, Some(i)) => i,
        };
        if current == Some(target) {
            return;
        }
        self.values
            .insert(key.to_owned(), FormValue::Text(choices[target].clone()));
        self.errors.remove(key);
        ctx.emit(Action::Changed);
        ctx.emit(Action::Custom(format!("changed:{key}")));
        ctx.redraw();
    }

    fn cycle_choice(&mut self, key: &str, choices: &[String], step: isize, ctx: &mut EventCtx) {
        if choices.is_empty() {
            self.values.remove(key);
        } else {
            let cur = match self.values.get(key) {
                Some(FormValue::Text(s)) => Some(s.as_str()),
                _ => None,
            };
            let cur_idx = cur.and_then(|c| choices.iter().position(|x| x == c));
            let len = choices.len() as isize;
            let next_idx = match cur_idx {
                Some(i) => ((i as isize + step).rem_euclid(len)) as usize,
                None => {
                    if step >= 0 {
                        0
                    } else {
                        choices.len() - 1
                    }
                }
            };
            let next = choices[next_idx].clone();
            self.values.insert(key.to_owned(), FormValue::Text(next));
        }
        self.errors.remove(key);
        ctx.emit(Action::Changed);
        ctx.emit(Action::Custom(format!("changed:{key}")));
        ctx.redraw();
    }
}

fn format_number_value(n: f32, whole: bool) -> String {
    if whole {
        format!("{}", n.round() as i64)
    } else {
        let s = format!("{n:.3}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        if trimmed == "-0" || trimmed.is_empty() {
            "0".to_owned()
        } else {
            trimmed.to_owned()
        }
    }
}

fn selected_flags(value: Option<&FormValue>) -> Vec<String> {
    match value {
        Some(FormValue::List(v)) => v.clone(),
        Some(FormValue::Text(s)) => s
            .split('|')
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

fn flag_chip_rects<'a>(
    font: &Font,
    rect: Rect,
    choices: &'a [String],
    text_px: f32,
) -> Vec<(Rect, &'a str)> {
    let mut out = Vec::new();
    let mut x = rect.x;
    for choice in choices {
        let w = (font.measure(choice, text_px).x + 14.0)
            .max(44.0)
            .min((rect.right() - x).max(0.0));
        if w < 18.0 {
            break;
        }
        let chip = Rect::new(x, rect.y + 3.0, w, (rect.height - 6.0).max(0.0));
        out.push((chip, choice.as_str()));
        x += w + 4.0;
        if x > rect.right() - 20.0 {
            break;
        }
    }
    out
}

fn parse_list(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in line.split(',') {
        let trimmed = part.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

fn parse_pairs(line: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for part in line.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (k, v) = match trimmed.split_once('=') {
            Some((k, v)) => (k.trim(), v.trim()),
            None => (trimmed, ""),
        };
        if k.is_empty() {
            continue;
        }
        if let Some(existing) = out.iter_mut().find(|(ek, _)| ek == k) {
            existing.1 = v.to_owned();
        } else {
            out.push((k.to_owned(), v.to_owned()));
        }
    }
    out
}

fn display_value(value: Option<&FormValue>, field: &FormField) -> String {
    match value {
        Some(FormValue::Text(s)) => s.clone(),
        Some(FormValue::Number(n)) => format_number_value(*n, field.kind == FormKind::Whole),
        Some(FormValue::Bool(b)) => {
            if *b {
                "yes".into()
            } else {
                "no".into()
            }
        }
        Some(FormValue::Vec(v)) => v
            .iter()
            .map(|n| format_number_value(*n, false))
            .collect::<Vec<_>>()
            .join(", "),
        Some(FormValue::List(v)) => v.join(", "),
        Some(FormValue::Pairs(v)) => v
            .iter()
            .map(|(k, val)| format!("{k} = {val}"))
            .collect::<Vec<_>>()
            .join(", "),
        None => String::new(),
    }
}

fn draw_text_in(
    ctx: &mut Paint<'_>,
    text: &str,
    rect: Rect,
    size_px: f32,
    color: horizon_core::Color,
) {
    if text.is_empty() || rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let size = ctx.font.measure(text, size_px);
    let ty = rect.y + ((rect.height - size.y).max(0.0) * 0.5);
    ctx.canvas.clipped(rect, |c| {
        c.text(ctx.font, text, Vec2::new(rect.x, ty), size_px, color);
    });
}

impl FormPanel {
    /// The fields Tab steps through, in the order they are shown: the visible ones, not in a section that is closed.
    fn tab_stops(&self) -> Vec<String> {
        self.fields
            .iter()
            .filter(|f| f.visible && !self.is_group_collapsed(&f.group))
            .map(|f| f.key.clone())
            .collect()
    }
}

impl Widget for FormPanel {
    /// Rows and text are as big as the theme says its text is; the text scale that was set applies over that and
    /// is kept apart, so saying the theme again never adds to it.
    fn theme_changed(&mut self, theme: &crate::Theme) {
        let ratio = theme.text_ratio(13.0, crate::theme::TextRole::Body);
        self.theme_text = if ratio.is_finite() && ratio > 0.0 {
            ratio
        } else {
            1.0
        };
    }

    /// Tab steps from field to field inside the form. At the last field (the first, with Shift) the form leaves
    /// the key alone, so the focus goes on to the next widget.
    fn wants_tab(&self) -> bool {
        true
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        let mut h = 0.0f32;
        let mut seen: Vec<String> = Vec::new();
        for f in &self.fields {
            if !f.visible {
                continue;
            }
            if !f.group.is_empty() && !seen.iter().any(|g| g == &f.group) {
                seen.push(f.group.clone());
                h += SECTION_H + 4.0;
                if self.is_group_collapsed(&f.group) {
                    continue;
                }
            } else if !f.group.is_empty() && self.is_group_collapsed(&f.group) {
                continue;
            }
            h += self.editor_height(f, self.editor_width(self.width_in(available.x))) + 4.0;
            if self.errors.contains_key(&f.key) {
                h += self.px(14.0);
            }
        }
        Vec2::new(
            self.row_width.max(available.x.max(DEFAULT_W)),
            h.max(self.row_height()),
        )
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (sections, rows, _) = self.compute_layout(ctx.bounds);
        let muted = ctx.theme.readable_muted();

        for sec in &sections {
            if sec.rect.bottom() < ctx.bounds.y || sec.rect.y > ctx.bounds.bottom() {
                continue;
            }
            ctx.canvas
                .rounded_rect(sec.rect, ctx.theme.radius(4.0), ctx.theme.surface);
            let mark = if sec.collapsed { "▸" } else { "▾" };
            draw_text_in(
                ctx,
                &format!("{mark} {}", sec.name),
                Rect::new(
                    sec.rect.x + 6.0,
                    sec.rect.y,
                    (sec.rect.width - 12.0).max(0.0),
                    sec.rect.height,
                ),
                12.5,
                ctx.theme.text,
            );
        }

        for row in &rows {
            if row.row_rect.bottom() < ctx.bounds.y || row.row_rect.y > ctx.bounds.bottom() {
                continue;
            }
            let Some(field) = self.field(&row.key) else {
                continue;
            };
            let focused = ctx.focused && self.focus_key.as_deref() == Some(field.key.as_str());
            let label_color = if self.values.contains_key(&field.key) {
                ctx.theme.text
            } else {
                muted
            };
            draw_text_in(
                ctx,
                &field.title,
                Rect::new(
                    row.label_rect.x + 4.0,
                    row.label_rect.y,
                    (row.label_rect.width - 8.0).max(0.0),
                    row.label_rect.height,
                ),
                self.px(13.0),
                label_color,
            );
            self.paint_editor(ctx, field, row.editor_rect, focused);
            if self.values.contains_key(&field.key) && !field.read_only {
                ctx.canvas.stroke_rect(
                    row.clear_rect,
                    ctx.theme.radius(4.0),
                    1.0,
                    ctx.theme.border,
                );
                draw_text_in(
                    ctx,
                    "×",
                    Rect::new(
                        row.clear_rect.x + 6.0,
                        row.clear_rect.y,
                        (row.clear_rect.width - 12.0).max(0.0),
                        row.clear_rect.height,
                    ),
                    self.px(14.0),
                    muted,
                );
            }
            if !row.error.is_empty() {
                let err_rect = Rect::new(
                    row.editor_rect.x,
                    row.row_rect.bottom(),
                    row.editor_rect.width,
                    self.px(14.0),
                );
                draw_text_in(ctx, &row.error, err_rect, 11.0, ctx.theme.danger);
            }
        }

        if let Some(help) = &self.hovered_help {
            let r = Rect::new(
                ctx.bounds.x,
                ctx.bounds.bottom() - 18.0,
                ctx.bounds.width,
                18.0,
            );
            ctx.canvas.fill_rect(r, ctx.theme.elevated);
            draw_text_in(
                ctx,
                help,
                Rect::new(r.x + 6.0, r.y, (r.width - 12.0).max(0.0), r.height),
                self.px(11.0),
                muted,
            );
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.layout(ctx.bounds);
        match &event.event {
            InputEvent::Pointer(p) => {
                if p.phase == Phase::Move {
                    let card = if point_in(ctx.bounds, p.position) {
                        self.card_at(p.position)
                    } else {
                        None
                    };
                    if self.hovered_card != card {
                        self.hovered_card = card;
                        ctx.redraw();
                    }
                    let help = if point_in(ctx.bounds, p.position) {
                        self.rows
                            .iter()
                            .find(|r| point_in(r.row_rect, p.position))
                            .and_then(|r| (!r.help.is_empty()).then(|| r.help.clone()))
                    } else {
                        None
                    };
                    if self.hovered_help != help {
                        self.hovered_help = help;
                        ctx.redraw();
                    }
                    return;
                }
                if p.phase == Phase::Down && p.button == MouseButton::Left {
                    if !point_in(ctx.bounds, p.position) {
                        return;
                    }
                    ctx.focus();
                    for sec in &self.sections.clone() {
                        if point_in(sec.rect, p.position) {
                            let collapsed = self.is_group_collapsed(&sec.name);
                            self.collapsed.insert(sec.name.clone(), !collapsed);
                            ctx.emit(Action::Changed);
                            ctx.consume();
                            ctx.redraw();
                            return;
                        }
                    }
                    for row in &self.rows.clone() {
                        if point_in(row.clear_rect, p.position)
                            && let Some(field) = self.field(&row.key).cloned()
                            && !field.read_only
                            && self.values.contains_key(&field.key)
                        {
                            self.values.remove(&field.key);
                            self.errors.remove(&field.key);
                            if self.typing.as_ref().is_some_and(|(k, _)| k == &field.key) {
                                self.typing = None;
                            }
                            ctx.emit(Action::Custom(format!("cleared:{}", field.key)));
                            ctx.emit(Action::Changed);
                            ctx.consume();
                            ctx.redraw();
                            return;
                        }
                        if point_in(row.row_rect, p.position) {
                            let Some(field) = self.field(&row.key).cloned() else {
                                continue;
                            };
                            if self.focus_key.as_deref() != Some(field.key.as_str()) {
                                self.commit_typed(ctx);
                            }
                            self.focus_key = Some(field.key.clone());
                            self.focus_vec_index = None;
                            self.hovered_help = if field.help.is_empty() {
                                None
                            } else {
                                Some(field.help.clone())
                            };
                            if field.read_only {
                                ctx.consume();
                                ctx.redraw();
                                return;
                            }
                            match &field.kind {
                                FormKind::Flag => {
                                    let on = matches!(
                                        self.values.get(&field.key).or(field.default.as_ref()),
                                        Some(FormValue::Bool(true))
                                    );
                                    self.values.insert(field.key.clone(), FormValue::Bool(!on));
                                    self.errors.remove(&field.key);
                                    ctx.emit(Action::Changed);
                                    ctx.emit(Action::Custom(format!("changed:{}", field.key)));
                                }
                                FormKind::Choice { choices } => {
                                    self.cycle_choice(&field.key, choices, 1, ctx);
                                }
                                FormKind::Flags { choices } => {
                                    let chips: Vec<(Rect, String)> = flag_chip_rects(
                                        &ctx.font,
                                        row.editor_rect,
                                        choices,
                                        self.px(12.0),
                                    )
                                    .into_iter()
                                    .map(|(r, s)| (r, s.to_owned()))
                                    .collect();
                                    if let Some((_, choice)) =
                                        chips.into_iter().find(|(r, _)| point_in(*r, p.position))
                                    {
                                        let mut selected = selected_flags(
                                            self.values.get(&field.key).or(field.default.as_ref()),
                                        );
                                        if let Some(pos) = selected
                                            .iter()
                                            .position(|s| s.eq_ignore_ascii_case(&choice))
                                        {
                                            selected.remove(pos);
                                        } else {
                                            selected.push(choice);
                                        }
                                        if selected.is_empty() {
                                            self.values.remove(&field.key);
                                            ctx.emit(Action::Custom(format!(
                                                "cleared:{}",
                                                field.key
                                            )));
                                        } else {
                                            self.values.insert(
                                                field.key.clone(),
                                                FormValue::List(selected),
                                            );
                                            ctx.emit(Action::Custom(format!(
                                                "changed:{}",
                                                field.key
                                            )));
                                        }
                                        self.errors.remove(&field.key);
                                        ctx.emit(Action::Changed);
                                    }
                                }
                                FormKind::Number | FormKind::Whole => {
                                    if p.position.x >= row.editor_rect.right() - 20.0 {
                                        let dir = if p.position.y
                                            < row.editor_rect.y + row.editor_rect.height * 0.5
                                        {
                                            1.0
                                        } else {
                                            -1.0
                                        };
                                        self.step_number(&field.key, dir, ctx);
                                        ctx.consume();
                                        return;
                                    }
                                    let cur = display_value(self.values.get(&field.key), &field);
                                    self.typing = Some((field.key.clone(), cur));
                                    self.typed_for = 0.0;
                                }
                                FormKind::Vec { components } => {
                                    let n = (*components).clamp(2, 4);
                                    let each = ((row.editor_rect.width - GAP * (n as f32 - 1.0))
                                        / n as f32)
                                        .max(20.0);
                                    for i in 0..n {
                                        let r = Rect::new(
                                            row.editor_rect.x + i as f32 * (each + GAP),
                                            row.editor_rect.y,
                                            each,
                                            row.editor_rect.height,
                                        );
                                        if point_in(r, p.position) {
                                            self.focus_vec_index = Some(i);
                                            let cur = match self
                                                .values
                                                .get(&field.key)
                                                .or(field.default.as_ref())
                                            {
                                                Some(FormValue::Vec(v)) => v
                                                    .get(i)
                                                    .copied()
                                                    .map(|x| format_number_value(x, false))
                                                    .unwrap_or_default(),
                                                _ => String::new(),
                                            };
                                            self.typing = Some((field.key.clone(), cur));
                                            self.typed_for = 0.0;
                                            break;
                                        }
                                    }
                                }
                                FormKind::Cards { choices } => {
                                    let hit = self
                                        .card_rects(row.editor_rect, choices.len())
                                        .into_iter()
                                        .position(|r| point_in(r, p.position));
                                    if let Some(choice) = hit.and_then(|i| choices.get(i)) {
                                        self.values.insert(
                                            field.key.clone(),
                                            FormValue::Text(choice.clone()),
                                        );
                                        self.errors.remove(&field.key);
                                        ctx.emit(Action::Changed);
                                        ctx.emit(Action::Custom(format!("changed:{}", field.key)));
                                    }
                                }
                                FormKind::Text
                                | FormKind::Secret
                                | FormKind::Pairs
                                | FormKind::List => {
                                    let cur = display_value(self.values.get(&field.key), &field);
                                    self.typing = Some((field.key.clone(), cur));
                                    self.typed_for = 0.0;
                                }
                            }
                            ctx.consume();
                            ctx.redraw();
                            return;
                        }
                    }
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                if let Some(focus) = self.focus_key.clone()
                    && let Some(field) = self.field(&focus).cloned()
                {
                    if *key == Key::C
                        && event.modifiers.primary()
                        && !matches!(field.kind, FormKind::Secret)
                    {
                        let text = display_value(
                            self.values.get(&focus).or(field.default.as_ref()),
                            &field,
                        );
                        ctx.copy_text(text);
                        ctx.consume();
                        return;
                    }
                    match key {
                        Key::Tab => {
                            self.commit_typed(ctx);
                            let visible = self.tab_stops();
                            if let Some(pos) = visible.iter().position(|k| k == &focus) {
                                // Tab steps through the fields and then leaves the form, the way it leaves any
                                // other widget, so the keyboard is never stuck in the form
                                let backwards = event.modifiers.shift;
                                if (backwards && pos == 0)
                                    || (!backwards && pos + 1 >= visible.len())
                                {
                                    ctx.redraw();
                                    return;
                                }
                                let next = if backwards { pos - 1 } else { pos + 1 };
                                self.focus_key = visible.get(next).cloned();
                                self.focus_vec_index = None;
                                if let Some(key) = self.focus_key.clone() {
                                    self.reveal_row(&key, ctx.bounds);
                                }
                                ctx.consume();
                                ctx.redraw();
                                return;
                            }
                        }
                        Key::Enter | Key::KeypadEnter => {
                            if let Some((k, _)) = &self.typing
                                && k == &focus
                            {
                                self.commit_typed(ctx);
                                ctx.consume();
                                return;
                            }
                            if matches!(field.kind, FormKind::Flag) && !field.read_only {
                                let on = matches!(
                                    self.values.get(&focus).or(field.default.as_ref()),
                                    Some(FormValue::Bool(true))
                                );
                                self.values.insert(focus.clone(), FormValue::Bool(!on));
                                ctx.emit(Action::Changed);
                                ctx.consume();
                                ctx.redraw();
                                return;
                            }
                            ctx.emit(Action::Submitted(focus));
                            ctx.consume();
                            return;
                        }
                        Key::Escape => {
                            self.typing = None;
                            self.typed_for = 0.0;
                            ctx.consume();
                            ctx.redraw();
                            return;
                        }
                        Key::Backspace => {
                            if let Some((k, t)) = &mut self.typing
                                && k == &focus
                            {
                                t.pop();
                                self.typed_for = 0.0;
                                ctx.consume();
                                ctx.redraw();
                                return;
                            }
                        }
                        Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End
                            if matches!(field.kind, FormKind::Cards { .. }) =>
                        {
                            if let FormKind::Cards { choices } = &field.kind
                                && !field.read_only
                            {
                                self.step_card(&focus, choices, *key, ctx);
                                self.reveal_row(&focus, ctx.bounds);
                                ctx.consume();
                                return;
                            }
                        }
                        Key::Left => {
                            if let FormKind::Choice { choices } = &field.kind
                                && !field.read_only
                            {
                                self.cycle_choice(&focus, choices, -1, ctx);
                                ctx.consume();
                                return;
                            }
                            if let FormKind::Vec { components } = field.kind {
                                let n = components.clamp(2, 4);
                                let cur = self.focus_vec_index.unwrap_or(0);
                                self.commit_typed(ctx);
                                self.focus_vec_index = Some(cur.saturating_sub(1).min(n - 1));
                                ctx.consume();
                                ctx.redraw();
                                return;
                            }
                        }
                        Key::Right => {
                            if let FormKind::Choice { choices } = &field.kind
                                && !field.read_only
                            {
                                self.cycle_choice(&focus, choices, 1, ctx);
                                ctx.consume();
                                return;
                            }
                            if let FormKind::Vec { components } = field.kind {
                                let n = components.clamp(2, 4);
                                let cur = self.focus_vec_index.unwrap_or(0);
                                self.commit_typed(ctx);
                                self.focus_vec_index = Some((cur + 1).min(n - 1));
                                ctx.consume();
                                ctx.redraw();
                                return;
                            }
                        }
                        Key::Up => {
                            if matches!(
                                field.kind,
                                FormKind::Number | FormKind::Whole | FormKind::Vec { .. }
                            ) {
                                self.step_number(&focus, 1.0, ctx);
                                ctx.consume();
                                return;
                            }
                        }
                        Key::Down => {
                            if matches!(
                                field.kind,
                                FormKind::Number | FormKind::Whole | FormKind::Vec { .. }
                            ) {
                                self.step_number(&focus, -1.0, ctx);
                                ctx.consume();
                                return;
                            }
                        }
                        Key::Delete => {
                            if !field.read_only && self.values.contains_key(&focus) {
                                self.values.remove(&focus);
                                self.errors.remove(&focus);
                                ctx.emit(Action::Custom(format!("cleared:{focus}")));
                                ctx.emit(Action::Changed);
                                ctx.consume();
                                ctx.redraw();
                                return;
                            }
                        }
                        _ => {}
                    }
                } else if *key == Key::Tab {
                    let stops = self.tab_stops();
                    let entry = if event.modifiers.shift {
                        stops.last()
                    } else {
                        stops.first()
                    };
                    if let Some(entry) = entry.cloned() {
                        self.focus_key = Some(entry);
                        self.focus_vec_index = None;
                        ctx.consume();
                        ctx.redraw();
                    }
                }
            }
            InputEvent::Text(text) if ctx.focused => {
                if let Some(focus) = self.focus_key.clone()
                    && let Some(field) = self.field(&focus).cloned()
                {
                    if field.read_only || text.is_empty() || text.chars().any(|c| c.is_control()) {
                        return;
                    }
                    match field.kind {
                        FormKind::Text | FormKind::Secret | FormKind::Pairs | FormKind::List => {
                            if let Some((k, t)) = &mut self.typing
                                && k == &focus
                            {
                                t.push_str(text);
                                self.typed_for = 0.0;
                                ctx.consume();
                                ctx.redraw();
                                return;
                            }
                            let mut t = display_value(self.values.get(&focus), &field);
                            t.push_str(text);
                            self.typing = Some((focus, t));
                            self.typed_for = 0.0;
                            ctx.consume();
                            ctx.redraw();
                        }
                        FormKind::Number | FormKind::Whole | FormKind::Vec { .. } => {
                            let filtered: String = text
                                .chars()
                                .filter(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '-'))
                                .collect();
                            if filtered.is_empty() {
                                return;
                            }
                            if let Some((k, t)) = &mut self.typing
                                && k == &focus
                            {
                                t.push_str(&filtered);
                                self.typed_for = 0.0;
                                ctx.consume();
                                ctx.redraw();
                                return;
                            }
                            self.typing = Some((focus, filtered));
                            self.typed_for = 0.0;
                            ctx.consume();
                            ctx.redraw();
                        }
                        _ => {}
                    }
                }
            }
            InputEvent::Scroll(s) if ctx.hovered || ctx.focused => {
                let delta = s.pixels(Vec2::new(ctx.bounds.width, ctx.bounds.height));
                let max_scroll = (self.content_height - ctx.bounds.height).max(0.0);
                self.scroll_y = (self.scroll_y - delta.y).clamp(0.0, max_scroll);
                ctx.consume();
                ctx.redraw();
            }
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if let Some(key) = self.pending_reveal.take() {
            let before = self.scroll_y;
            self.reveal_row(&key, ctx.bounds);
            if self.scroll_y != before {
                ctx.redraw();
            }
        }
        if self.typing.is_some() {
            self.typed_for += dt;
            if self.typed_for >= TYPED_AFTER {
                self.commit_typed(ctx);
            } else {
                ctx.redraw_after(TYPED_AFTER - self.typed_for);
            }
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self, _bounds: Rect, point: Vec2) -> Option<Cursor> {
        if self.sections.iter().any(|s| point_in(s.rect, point)) {
            return Some(Cursor::Pointer);
        }
        let row = self.rows.iter().find(|r| point_in(r.row_rect, point))?;
        let field = self.field(&row.key)?;
        if point_in(row.clear_rect, point) {
            return (self.values.contains_key(&field.key) && !field.read_only)
                .then_some(Cursor::Pointer);
        }
        if field.read_only || !point_in(row.editor_rect, point) {
            return None;
        }
        Some(match &field.kind {
            FormKind::Text | FormKind::Secret | FormKind::Pairs | FormKind::List => Cursor::Text,
            FormKind::Number | FormKind::Whole | FormKind::Vec { .. } => Cursor::Text,
            FormKind::Cards { choices } => {
                if self
                    .card_rects(row.editor_rect, choices.len())
                    .into_iter()
                    .any(|r| point_in(r, point))
                {
                    Cursor::Pointer
                } else {
                    return None;
                }
            }
            FormKind::Flag | FormKind::Choice { .. } | FormKind::Flags { .. } => Cursor::Pointer,
        })
    }

    fn accepts_text(&self) -> bool {
        self.focus_key
            .as_deref()
            .and_then(|key| self.field(key))
            .is_some_and(|f| {
                !f.read_only
                    && matches!(
                        f.kind,
                        FormKind::Text
                            | FormKind::Secret
                            | FormKind::Pairs
                            | FormKind::List
                            | FormKind::Number
                            | FormKind::Whole
                            | FormKind::Vec { .. }
                    )
            })
    }

    fn accepts_scroll(&self) -> bool {
        self.content_height > 0.0
    }
}

fn point_in(rect: Rect, p: Vec2) -> bool {
    rect.contains(p)
}
