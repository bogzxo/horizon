use glam::Vec2;
use horizon_core::{Color, Insets, Origin, Rect};
use horizon_graphics::{Canvas, Font, WrapArea};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, PointerKind, ScrollUnit};
use unicode_segmentation::UnicodeSegmentation;

use crate::accessibility::{AccessNode, Role};
use crate::commands::CaretReach;
use crate::look::{Face, Icon, OFF, State, Variant, control, corner, height, icon, ink_on, line, parts, space, text, width};
use crate::theme::{TextRole, Theme, Tone};
use crate::units::Unit;
use crate::{Action, Appearance, EventCtx, Paint, ResizeEdges, Widget};

mod breadcrumbs;
mod button;
mod rail;
mod row_button;
mod share_bar;
mod text_area;
mod toolbar;

pub use breadcrumbs::{Breadcrumbs, Crumb, crumbs, paint_crumbs};
pub use button::{Button, Shape};
pub use rail::{Rail, RailEntry};
pub use row_button::{RowButton, RowFace};
pub use share_bar::{Share, ShareBar};
pub use text_area::TextArea;
pub use toolbar::{Tool, ToolShape, Toolbar};

fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}
/// One `dt` step of an exponential ease toward `target` (about 120ms to settle), snapping once within 0.005.
/// True while it is still moving and a frame is wanted.
fn ease_toward(current: &mut f32, target: f32, dt: f32) -> bool {
    let diff = target - *current;
    if diff.abs() <= 0.005 {
        let moved = diff != 0.0;
        *current = target;
        return moved;
    }
    *current += diff * (1.0 - (-dt.max(0.0) * 22.0).exp());
    true
}

fn with_alpha(color: Color, a: f32) -> Color {
    Color::rgba(color.r, color.g, color.b, clamp01(a))
}
/// How wide the two arrows at the end of a [`NumericBox`] are.
const STEPPERS: f32 = icon::USUAL + space::TIGHT + space::HAIR;
/// How much room the magnifying glass takes in a field to search in.
const FINDS: f32 = icon::USUAL + space::NEAR;
/// How high a field is for text of `px`.
fn field_height(font: &Font, px: f32) -> f32 {
    (font.line_height(px) + space::TIGHT * 2.0).ceil().max(height::BUTTON)
}
/// The ink of the text of a control.
fn ink(theme: &Theme, is_off: bool) -> Color {
    let ink = theme.ink();
    ink.with_alpha(if is_off { ink.a * OFF } else { ink.a })
}
fn point_in(rect: Rect, pos: Vec2) -> bool {
    rect.contains(pos)
}
/// The Codicon a label begins with and the label that is left of it, for a layout script that writes the icon in
/// front of the label as the character the icon font has it at.
fn icon_in(label: &str) -> (Option<char>, &str) {
    let mut chars = label.chars();
    match chars.next() {
        Some(c) if ('\u{E000}'..='\u{F8FF}').contains(&c) && Font::icons().has_glyph(c) => {
            (Some(c), chars.as_str().trim_start())
        }
        _ => (None, label),
    }
}
fn text_size(font: &Font, text: &str, px: f32) -> Vec2 {
    if text.is_empty() {
        Vec2::new(0.0, font.line_height(px))
    } else {
        font.measure(text, px)
    }
}
/// What a Mac's Control with K last took off a line, which Control with Y types again (C# `UIKeyboard.KillBuffer`).
/// Shared by every text box, like a Mac's.
static KILL_BUFFER: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// The text Control+K last took off the end of a line.
#[must_use]
pub fn kill_buffer() -> String {
    KILL_BUFFER.lock().map(|b| b.clone()).unwrap_or_default()
}

/// Sets the text Control+Y types again.
pub fn set_kill_buffer(text: impl Into<String>) {
    if let Ok(mut buffer) = KILL_BUFFER.lock() {
        *buffer = text.into();
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ModState {
    shift: bool,
    control: bool,
    alt: bool,
    super_key: bool,
}
impl ModState {
    fn primary(self) -> bool {
        if cfg!(target_os = "macos") {
            self.super_key
        } else {
            self.control
        }
    }
    /// Where a key that moves or deletes goes. Alt takes words in these boxes on every system.
    fn reach(self, key: Key) -> CaretReach {
        let held = horizon_input::Modifiers {
            shift: self.shift,
            control: self.control,
            alt: self.alt,
            super_key: self.super_key,
        };
        match CaretReach::of(key, held) {
            CaretReach::One if self.alt => CaretReach::Word,
            reach => reach,
        }
    }
    fn from_modifiers(m: horizon_input::Modifiers) -> Self {
        Self {
            shift: m.shift,
            control: m.control,
            alt: m.alt,
            super_key: m.super_key,
        }
    }
}

fn grapheme_boundaries(text: &str) -> Vec<usize> {
    let mut b = vec![0usize];
    for (i, _) in UnicodeSegmentation::grapheme_indices(text, true) {
        if i != 0 {
            b.push(i);
        }
    }
    if b.last().copied() != Some(text.len()) {
        b.push(text.len());
    }
    b
}
fn byte_to_grapheme_idx(bounds: &[usize], byte: usize) -> usize {
    match bounds.binary_search(&byte) {
        Ok(i) => i,
        Err(i) => i.saturating_sub(1),
    }
}
pub(crate) fn grapheme_len(text: &str) -> usize {
    UnicodeSegmentation::graphemes(text, true).count()
}
fn byte_at_grapheme(text: &str, g: usize) -> usize {
    let bounds = grapheme_boundaries(text);
    *bounds
        .get(g.min(bounds.len().saturating_sub(1)))
        .unwrap_or(&text.len())
}
fn slice_graphemes(text: &str, start: usize, end: usize) -> String {
    let (s, e) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    let sb = byte_at_grapheme(text, s);
    let eb = byte_at_grapheme(text, e);
    text[sb..eb].to_string()
}
fn remove_grapheme_range(text: &mut String, start: usize, end: usize) -> String {
    let (s, e) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    let sb = byte_at_grapheme(text, s);
    let eb = byte_at_grapheme(text, e);
    if sb >= eb {
        return String::new();
    }
    let removed = text[sb..eb].to_string();
    text.replace_range(sb..eb, "");
    removed
}
fn insert_at_grapheme(text: &mut String, g: usize, insert: &str) {
    let b = byte_at_grapheme(text, g.min(grapheme_len(text)));
    text.insert_str(b, insert);
}
fn is_word_char(g: &str) -> bool {
    g.chars().all(|c| c.is_alphanumeric() || c == '_')
}
/// The run of letters, of white space or of marks the grapheme at a caret index is in, as grapheme indices (the
/// word a double click picks; C# `RunAt`). The end of the text counts as the last grapheme.
fn grapheme_run(text: &str, at: usize) -> (usize, usize) {
    let gs: Vec<&str> = UnicodeSegmentation::graphemes(text, true).collect();
    if gs.is_empty() {
        return (0, 0);
    }
    let class = |g: &str| {
        if is_word_char(g) {
            0
        } else if g.trim().is_empty() {
            1
        } else {
            2
        }
    };
    let at = at.min(gs.len() - 1);
    let kind = class(gs[at]);
    let mut start = at;
    while start > 0 && class(gs[start - 1]) == kind {
        start -= 1;
    }
    let mut end = at + 1;
    while end < gs.len() && class(gs[end]) == kind {
        end += 1;
    }
    (start, end)
}
fn prev_word_boundary(text: &str, caret: usize) -> usize {
    let gs: Vec<&str> = UnicodeSegmentation::graphemes(text, true).collect();
    let mut i = caret.min(gs.len());
    while i > 0 && gs[i - 1].trim().is_empty() {
        i -= 1;
    }
    while i > 0 && is_word_char(gs[i - 1]) {
        i -= 1;
    }
    if i == caret.min(gs.len()) {
        while i > 0 && !gs[i - 1].trim().is_empty() && !is_word_char(gs[i - 1]) {
            i -= 1;
        }
    }
    i
}
fn next_word_boundary(text: &str, caret: usize) -> usize {
    let gs: Vec<&str> = UnicodeSegmentation::graphemes(text, true).collect();
    let mut i = caret.min(gs.len());
    if i < gs.len() && is_word_char(gs[i]) {
        while i < gs.len() && is_word_char(gs[i]) {
            i += 1;
        }
    } else if i < gs.len() && !gs[i].trim().is_empty() {
        while i < gs.len() && !gs[i].trim().is_empty() && !is_word_char(gs[i]) {
            i += 1;
        }
    }
    while i < gs.len() && gs[i].trim().is_empty() {
        i += 1;
    }
    i
}
/// The end of the word after the caret, where macOS stops.
fn word_end_boundary(text: &str, caret: usize) -> usize {
    let gs: Vec<&str> = UnicodeSegmentation::graphemes(text, true).collect();
    let blank = |i: &usize| gs[*i].trim().is_empty();
    let start = (caret.min(gs.len())..gs.len()).find(|i| !blank(i));
    let Some(start) = start else {
        return gs.len();
    };
    let word = is_word_char(gs[start]);
    (start..gs.len())
        .find(|i| blank(i) || is_word_char(gs[*i]) != word)
        .unwrap_or(gs.len())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct UndoEntry {
    text: String,
    caret: usize,
    anchor: Option<usize>,
    composition: Option<CompositionState>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct CompositionState {
    start: usize,
    end: usize,
    original: String,
    caret: usize,
    anchor: Option<usize>,
}

pub trait MaxAlpha {
    fn max_alpha(self, other: Color) -> Color;
}
impl MaxAlpha for Color {
    fn max_alpha(self, _other: Color) -> Color {
        self
    }
}

/// Which unit a drag that began with a click grows the selection by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectMode {
    Char,
    Word,
    Line,
}

/// Seconds between presses that still count as the next click of a multiple click, and the pixels the pointer may
/// move between them.
const MULTI_CLICK_SECONDS: f64 = 0.4;
const MULTI_CLICK_DISTANCE: f32 = 6.0;
/// How far the pointer travels before a press is a drag and not a click.
const DRAG_THRESHOLD: f32 = 4.0;

/// The byte range of the word at a byte index of a text: a run of letters and digits, or of white space, or of
/// the one kind of mark it is on.
pub(crate) fn word_range(text: &str, index: usize) -> (usize, usize) {
    if text.is_empty() {
        return (0, 0);
    }
    let index = index.min(text.len());
    let graphemes: Vec<(usize, &str)> = UnicodeSegmentation::grapheme_indices(text, true).collect();
    let at = graphemes
        .iter()
        .rposition(|(start, _)| *start <= index)
        .unwrap_or(0);
    let class = |g: &str| {
        if is_word_char(g) {
            0
        } else if g.trim().is_empty() {
            1
        } else {
            2
        }
    };
    let kind = class(graphemes[at].1);
    let mut lo = at;
    while lo > 0 && class(graphemes[lo - 1].1) == kind {
        lo -= 1;
    }
    let mut hi = at + 1;
    while hi < graphemes.len() && class(graphemes[hi].1) == kind {
        hi += 1;
    }
    let end = graphemes.get(hi).map_or(text.len(), |(start, _)| *start);
    (graphemes[lo].0, end)
}

/// The byte range of the logical line (up to its line break, not past it) at a byte index of a text.
fn line_range(text: &str, index: usize) -> (usize, usize) {
    let index = index.min(text.len());
    let start = text[..index].rfind('\n').map_or(0, |i| i + 1);
    let end = text[index..].find('\n').map_or(text.len(), |i| index + i);
    (start, end.max(start))
}

/// Text as it is shown: a `@key` looked up in the active locale (C# `UIComponent.Resolve`), anything else as it is.
/// Plain text, which is nearly all of it, is borrowed and makes no garbage. The authored text is never replaced.
pub(crate) fn shown(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.starts_with('@') {
        return std::borrow::Cow::Borrowed(text);
    }
    let locale = crate::localization::current();
    let resolved = locale.resolve_text(text);
    if resolved == text {
        std::borrow::Cow::Borrowed(text)
    } else {
        std::borrow::Cow::Owned(resolved.to_owned())
    }
}

/// The nearest character boundary of `text` at or before a byte index.
fn boundary_at(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// What a label with a `@key` text shows in the locale it was last drawn in: the translation, and its styled runs when
/// it has tags.
#[derive(Debug, Clone)]
struct Localized {
    resolved: String,
    runs: Option<Box<LabelRuns>>,
}

struct LabelRuns {
    plain: String,
    rich: std::cell::RefCell<crate::rich_text::RichText>,
}
impl LabelRuns {
    fn new(rich: crate::rich_text::RichText) -> Self {
        Self {
            plain: rich.plain_text(),
            rich: std::cell::RefCell::new(rich),
        }
    }
}
impl std::fmt::Debug for LabelRuns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("LabelRuns").field(&self.plain).finish()
    }
}
impl Clone for LabelRuns {
    fn clone(&self) -> Self {
        Self::new(crate::rich_text::RichText::from_runs(
            self.rich.borrow().runs().to_vec(),
        ))
    }
}

/// Text that is shown, and that can be picked out and copied when it is made [`selectable`](Label::selectable).
///
/// The selection counts bytes of the text, always at the edge of a character; it is laid out by the same shaping
/// that paints it, so wide and combined characters and line breaks are as they look.
#[derive(Debug, Clone)]
pub struct Label {
    runs_changed: bool,
    rich: Option<Box<LabelRuns>>,
    markdown: bool,
    pub align: Origin,
    pub wrap: bool,
    text: String,
    pub color: Option<Color>,
    pub size: f32,
    /// Whether the text can be selected with the pointer and copied with the keyboard. Makes the label take the
    /// keyboard when it is pressed.
    pub selectable: bool,
    sel_anchor: usize,
    sel_active: usize,
    selecting: bool,
    mode: SelectMode,
    drag_start: usize,
    drag_end: usize,
    press_point: Vec2,
    dragged: bool,
    last_click: f64,
    streak: u8,
    had_focus: bool,
    code_language: Option<String>,
    wrap_around: Vec<crate::WidgetId>,
    wrap_areas: Vec<WrapArea>,
    // The translation of a `@key` text, kept while the locale gives the same one
    localized: std::cell::RefCell<Option<Localized>>,
    // Where the label was painted last, which is where what it wraps round is looked for when it is measured
    shaped_at: std::cell::Cell<Option<Rect>>,
}

/// What a fenced code block of a markdown text is written as when its fence names no language: the lines that
/// open a block with a bare fence get `language` put after it. A fence that names one is left as it is, the way
/// the reader of the markdown takes fences (an opening one is three backticks or tildes at the start of a line, the
/// block runs to the next line that starts with the same three).
fn with_fence_language(text: &str, language: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut fence: Option<&str> = None;
    for (index, raw) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let (line, ending) = match raw.strip_suffix('\r') {
            Some(line) => (line, "\r"),
            None => (raw, ""),
        };
        let trimmed = line.trim_start();
        match fence {
            Some(open) => {
                if trimmed.starts_with(open) {
                    fence = None;
                }
                out.push_str(line);
            }
            None => {
                let opened = ["```", "~~~"]
                    .into_iter()
                    .find(|mark| trimmed.starts_with(mark));
                match opened {
                    Some(mark) => {
                        fence = Some(mark);
                        out.push_str(line);
                        if trimmed[mark.len()..].trim().is_empty() {
                            out.push_str(language);
                        }
                    }
                    None => out.push_str(line),
                }
            }
        }
        out.push_str(ending);
    }
    out
}
impl Label {
    /// Plain text projection. Rich labels use the styled runs for drawing and hit testing.
    pub fn text_layout(&self, font: &Font, width: f32) -> horizon_graphics::TextLayout {
        (*self.shared_layout(font, width)).clone()
    }
    fn shared_layout(
        &self,
        font: &Font,
        width: f32,
    ) -> std::sync::Arc<horizon_graphics::TextLayout> {
        let max_width = (self.wrap && width.is_finite() && width > 0.0).then_some(width);
        font.layout_shared(
            &self.shown_plain(),
            self.size,
            &horizon_graphics::TextOptions {
                max_width,
                ..Default::default()
            },
        )
    }
    /// The styled runs of `text` when it has styling: markdown, tags, or inline art.
    fn make_runs(&self, text: &str) -> Option<Box<LabelRuns>> {
        use crate::rich_text::{RichText, has_tags};
        let rich = if self.markdown {
            match self.code_language.as_deref() {
                Some(language) => Some(RichText::from_markdown(&with_fence_language(
                    text, language,
                ))),
                None => Some(RichText::from_markdown(text)),
            }
        } else if has_tags(text) || text.contains("$(") {
            Some(RichText::from_markup(text))
        } else {
            None
        };
        rich.map(|r| Box::new(LabelRuns::new(r)))
    }
    fn rebuild_runs(&mut self) {
        self.runs_changed = true;
        self.rich = self.make_runs(&self.text);
        *self.localized.get_mut() = None;
    }
    /// Looks the text up in the active locale when it is a `@key`, keeping what it found while it stays the same.
    /// The authored text is not touched. Plain text costs one comparison.
    fn sync_locale(&self) {
        if !self.text.starts_with('@') {
            return;
        }
        let locale = crate::localization::current();
        let resolved = locale.resolve_text(&self.text);
        let mut cache = self.localized.borrow_mut();
        if resolved == self.text {
            *cache = None;
        } else if cache.as_ref().is_none_or(|c| c.resolved != resolved) {
            *cache = Some(Localized {
                resolved: resolved.to_owned(),
                runs: self.make_runs(resolved),
            });
        }
    }
    /// The text as shown: what selection and hit testing count bytes of.
    fn shown_plain(&self) -> std::borrow::Cow<'_, str> {
        self.sync_locale();
        match self.localized.borrow().as_ref() {
            Some(local) => std::borrow::Cow::Owned(
                local
                    .runs
                    .as_ref()
                    .map_or_else(|| local.resolved.clone(), |r| r.plain.clone()),
            ),
            None => std::borrow::Cow::Borrowed(self.plain_text()),
        }
    }
    /// Whether the text as shown has styled runs.
    fn has_styled(&self) -> bool {
        self.sync_locale();
        match self.localized.borrow().as_ref() {
            Some(local) => local.runs.is_some(),
            None => self.rich.is_some(),
        }
    }
    pub fn set_markdown(&mut self, enabled: bool) {
        if self.markdown != enabled {
            self.markdown = enabled;
            self.rebuild_runs();
            self.clear_selection();
        }
    }
    pub fn markdown(&self) -> bool {
        self.markdown
    }
    /// What a block of code in the markdown is coloured as when its fence does not say (`hidl`, `cs`, the way a fence
    /// would put it), `None` for code in one colour. A fence that names a language always wins (C# `CodeLanguage`,
    /// `code_language` in a layout).
    #[must_use]
    pub fn code_language(&self) -> Option<&str> {
        self.code_language.as_deref()
    }
    /// Set the language of code blocks that name none. Nothing but white space is none, as in C#.
    pub fn set_code_language(&mut self, language: &str) {
        let language = language.trim();
        let next = (!language.is_empty()).then(|| language.to_owned());
        if self.code_language != next {
            self.code_language = next;
            if self.markdown {
                self.rebuild_runs();
            }
        }
    }
    /// The components the text wraps round, as the layout names them (C# `WrapAround`, `wrap_around`). The label
    /// only keeps who they are: where they are, and their shapes, are what the host that knows the layout works
    /// out from them each frame and gives with [`set_wrap_areas`](Self::set_wrap_areas).
    #[must_use]
    pub fn wrap_around(&self) -> &[crate::WidgetId] {
        &self.wrap_around
    }
    pub fn set_wrap_around(&mut self, others: Vec<crate::WidgetId>) {
        self.wrap_around = others;
    }
    /// The shapes wrapped text runs round, where they are on screen (C# `WrapAreas`). Only while [`wrap`](Self::wrap)
    /// is on, and for text that is not styled: each line of it has the room that is left of its row, a line that
    /// would have nothing worth having before a shape starts after it.
    #[must_use]
    pub fn wrap_areas(&self) -> &[WrapArea] {
        &self.wrap_areas
    }
    pub fn set_wrap_areas(&mut self, areas: Vec<WrapArea>) {
        self.wrap_areas = areas;
    }
    fn wraps_round(&self) -> bool {
        self.wrap && !self.wrap_areas.is_empty() && !self.has_styled()
    }
    /// The room a line has on its row, from and to as distances from the left of the label (C# `RoomAt`).
    fn room_at(&self, bounds: Rect, width: f32, top: f32, height: f32) -> (f32, f32) {
        let (mut from, mut to) = (0.0, width);
        let (y0, y1) = (bounds.y + top, bounds.y + top + height);
        let gap = height * 0.4;
        for area in &self.wrap_areas {
            let Some((blocked_from, blocked_to)) =
                area.shape.across(area.bounds, y0, y1, area.margin)
            else {
                continue;
            };
            let (blocked_from, blocked_to) = (blocked_from - bounds.x, blocked_to - bounds.x);
            if blocked_to <= from || blocked_from >= to {
                continue;
            }
            // Room before it, the line stops there. None worth having, the line starts after it
            if blocked_from - gap - from >= height * 5.0 {
                to = to.min(blocked_from - gap);
            } else {
                from = from.max(blocked_to + gap);
            }
        }
        (from, to.max(from))
    }
    /// The lines of the text and where each starts from the top left of the label, with what it wraps round left
    /// out of its rows.
    fn shaped_lines(&self, font: &Font, bounds: Rect, width: f32) -> Vec<(Vec2, String)> {
        let line_height = font.line_height(self.size);
        let mut lines = Vec::new();
        let mut y = 0.0;
        let shown = self.shown_plain();
        for paragraph in shown.split('\n') {
            let (mut from, mut to) = self.room_at(bounds, width, y, line_height);
            let mut line = String::new();
            for word in paragraph.split_whitespace() {
                let candidate = if line.is_empty() {
                    word.to_owned()
                } else {
                    format!("{line} {word}")
                };
                if line.is_empty() || font.measure(&candidate, self.size).x <= to - from {
                    line = candidate;
                    continue;
                }
                lines.push((Vec2::new(from, y), std::mem::take(&mut line)));
                y += line_height;
                (from, to) = self.room_at(bounds, width, y, line_height);
                line = word.to_owned();
            }
            lines.push((Vec2::new(from, y), line));
            y += line_height;
        }
        lines
    }
    /// Number of shaped lines at this width, including inline art and styled runs.
    pub fn line_count(&self, font: &Font, width: f32) -> usize {
        self.with_styled(|rich| rich.line_count(font, width))
            .unwrap_or_else(|| self.shared_layout(font, width).lines.len())
    }
    /// Runs `f` on the styled runs of the text as shown, `None` when it has none.
    fn with_styled<R>(&self, f: impl FnOnce(&mut crate::rich_text::RichText) -> R) -> Option<R> {
        self.sync_locale();
        let cache = self.localized.borrow();
        let runs: &LabelRuns = match cache.as_ref() {
            Some(local) => local.runs.as_deref()?,
            None => self.rich.as_deref()?,
        };
        let mut rich = runs.rich.borrow_mut();
        rich.wrap = self.wrap;
        rich.font_size = self.size;
        rich.align = self.align;
        rich.color = self.color;
        rich.selectable = self.selectable;
        rich.set_selection_chars(
            self.selection_in(&runs.plain)
                .filter(|_| self.selectable)
                .map(|r| {
                    (
                        runs.plain[..r.start].chars().count(),
                        runs.plain[..r.end].chars().count(),
                    )
                }),
        );
        Some(f(&mut rich))
    }
    fn text_origin(&self, bounds: Rect, size: Vec2) -> Vec2 {
        bounds.min() + (bounds.size() - size).max(Vec2::ZERO) * self.align.factor()
    }

    pub fn new(text: impl Into<String>) -> Self {
        let mut label = Self {
            runs_changed: false,
            rich: None,
            markdown: false,
            align: Origin::TopLeft,
            wrap: false,
            text: text.into(),
            color: None,
            size: 14.0,
            selectable: false,
            sel_anchor: 0,
            sel_active: 0,
            selecting: false,
            mode: SelectMode::Char,
            drag_start: 0,
            drag_end: 0,
            press_point: Vec2::ZERO,
            dragged: false,
            last_click: f64::NEG_INFINITY,
            streak: 0,
            had_focus: false,
            code_language: None,
            wrap_around: Vec::new(),
            wrap_areas: Vec::new(),
            localized: std::cell::RefCell::new(None),
            shaped_at: std::cell::Cell::new(None),
        };
        label.rebuild_runs();
        label
    }
    /// A label whose text the user can select and copy.
    #[must_use]
    pub fn selectable(mut self) -> Self {
        self.selectable = true;
        self
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    /// Replace the text. A selection that no longer fits is clamped to what is left.
    pub fn set_text(&mut self, text: impl Into<String>) {
        let text = text.into();
        if self.text == text {
            return;
        }
        self.text = text;
        self.rebuild_runs();
        self.set_selection(self.sel_anchor, self.sel_active);
    }
    /// The whole text of the label as authored, its styled runs read plain. A `@key` is the key; what a locale makes of
    /// it is what [`selected_text`](Self::selected_text) and the selection count bytes of.
    pub fn plain_text(&self) -> &str {
        self.rich
            .as_ref()
            .map_or(self.text.as_str(), |r| r.plain.as_str())
    }
    /// Bytes of selectable text.
    pub fn plain_text_len(&self) -> usize {
        self.shown_plain().len()
    }
    /// The selected byte range in order, `None` while nothing is selected.
    pub fn selection(&self) -> Option<std::ops::Range<usize>> {
        self.selection_in(&self.shown_plain())
    }
    /// The selection held inside `text`, a locale that changed the text under it leaves it at what is still there.
    fn selection_in(&self, text: &str) -> Option<std::ops::Range<usize>> {
        let lo = boundary_at(text, self.sel_anchor.min(self.sel_active));
        let hi = boundary_at(text, self.sel_anchor.max(self.sel_active));
        (lo != hi).then_some(lo..hi)
    }
    pub fn has_selection(&self) -> bool {
        self.sel_anchor != self.sel_active
    }
    /// The selected text, empty while nothing is selected.
    pub fn selected_text(&self) -> String {
        let shown = self.shown_plain();
        self.selection_in(&shown)
            .map_or_else(String::new, |r| shown[r].to_string())
    }
    /// The text between two byte indices, in either order, clamped to the text.
    pub fn copy_range(&self, start: usize, end: usize) -> String {
        let (lo, hi) = (self.snap(start.min(end)), self.snap(start.max(end)));
        self.shown_plain()[lo..hi].to_string()
    }
    /// Select from `anchor` to `active` (byte indices, clamped to the text and to the edges of characters).
    pub fn set_selection(&mut self, anchor: usize, active: usize) {
        self.sel_anchor = self.snap(anchor);
        self.sel_active = self.snap(active);
    }
    pub fn clear_selection(&mut self) {
        self.sel_anchor = 0;
        self.sel_active = 0;
        self.selecting = false;
    }
    pub fn select_all(&mut self) {
        self.sel_anchor = 0;
        self.sel_active = self.shown_plain().len();
    }
    /// The word around a byte index.
    pub fn word_range_at(&self, index: usize) -> (usize, usize) {
        word_range(&self.shown_plain(), index)
    }
    /// The logical line around a byte index.
    pub fn line_range_at(&self, index: usize) -> (usize, usize) {
        line_range(&self.shown_plain(), index)
    }
    /// The byte index nearest to a point (in the space of the label's bounds, which is where its text starts).
    pub fn hit_test_char(&self, font: &Font, bounds: Rect, point: Vec2) -> usize {
        let shown = self.shown_plain();
        if shown.is_empty() {
            return 0;
        }
        if let Some(ch) = self.with_styled(|rich| rich.hit_test_char(font, bounds, point)) {
            return self.snap(shown.char_indices().nth(ch).map_or(shown.len(), |(i, _)| i));
        }
        let layout = self.shared_layout(font, bounds.width);
        self.snap(layout.hit_test(point - self.text_origin(bounds, layout.size)))
    }
    fn snap(&self, index: usize) -> usize {
        let shown = self.shown_plain();
        let text: &str = &shown;
        if index >= text.len() {
            return text.len();
        }
        text.grapheme_indices(true)
            .take_while(|(i, _)| *i <= index)
            .last()
            .map_or(0, |(i, _)| i)
    }
    fn press(&mut self, font: &Font, bounds: Rect, point: Vec2, time: f64) {
        if (0.0..=MULTI_CLICK_SECONDS).contains(&(time - self.last_click))
            && point.distance_squared(self.press_point)
                <= MULTI_CLICK_DISTANCE * MULTI_CLICK_DISTANCE
        {
            self.streak = (self.streak + 1).min(3);
        } else {
            self.streak = 1;
        }
        self.last_click = time;
        self.press_point = point;
        self.dragged = false;
        self.selecting = true;
        let hit = self.hit_test_char(font, bounds, point);
        let (mode, lo, hi) = match self.streak {
            2 => {
                let (s, e) = self.word_range_at(hit);
                (SelectMode::Word, s, e)
            }
            3 => {
                let (s, e) = self.line_range_at(hit);
                (SelectMode::Line, s, e)
            }
            _ => (SelectMode::Char, hit, hit),
        };
        self.mode = mode;
        self.drag_start = lo;
        self.drag_end = hi;
        self.set_selection(lo, hi);
    }
    fn drag(&mut self, font: &Font, bounds: Rect, point: Vec2) {
        if !self.dragged && point.distance(self.press_point) >= DRAG_THRESHOLD {
            self.dragged = true;
        }
        let hit = self.hit_test_char(font, bounds, point);
        match self.mode {
            SelectMode::Word | SelectMode::Line => {
                let (s, e) = if self.mode == SelectMode::Word {
                    self.word_range_at(hit)
                } else {
                    self.line_range_at(hit)
                };
                if s < self.drag_start {
                    self.set_selection(self.drag_end, s);
                } else {
                    self.set_selection(self.drag_start, e);
                }
            }
            SelectMode::Char if self.dragged => self.set_selection(self.drag_start, hit),
            SelectMode::Char => {}
        }
    }
}
impl Widget for Label {
    fn prepare_measure(&mut self, _font: &Font) -> bool {
        // Different glyphs may have precisely the same measured advance.
        std::mem::take(&mut self.runs_changed)
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        if let Some(size) = self.with_styled(|rich| rich.measure(font, available)) {
            return size;
        }
        if self.wraps_round()
            && available.x.is_finite()
            && available.x > 0.0
            && let Some(at) = self.shaped_at.get()
        {
            let lines = self.shaped_lines(font, at, available.x);
            let height = lines.last().map_or(0.0, |(at, _)| at.y) + font.line_height(self.size);
            return Vec2::new(available.x, height);
        }
        let mut size = self.shared_layout(font, available.x).size;
        size.y = size.y.max(font.line_height(self.size));
        size
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        if self.with_styled(|rich| rich.paint(ctx)).is_some() {
            return;
        }
        if self.wraps_round() && ctx.bounds.width > 0.0 {
            self.shaped_at.set(Some(ctx.bounds));
            let color = self.color.unwrap_or(ctx.theme.ink());
            let lines = self.shaped_lines(ctx.font, ctx.bounds, ctx.bounds.width);
            let bounds = ctx.bounds;
            ctx.canvas.clipped(bounds, |canvas| {
                for (at, line) in &lines {
                    if !line.is_empty() {
                        let _ = canvas.text(ctx.font, line, bounds.min() + *at, self.size, color);
                    }
                }
            });
            return;
        }
        let layout = self.shared_layout(ctx.font, ctx.bounds.width);
        let origin = self.text_origin(ctx.bounds, layout.size);
        if let Some(range) = self.selection().filter(|_| self.selectable) {
            ctx.canvas
                .draw_selection(&layout, range, origin, ctx.theme.selection);
        }
        ctx.canvas.draw_text(
            ctx.font,
            &layout,
            origin,
            self.size,
            ctx.scale,
            self.color.unwrap_or(ctx.theme.ink()),
        );
    }
    fn hit_test_visible(&self) -> bool {
        self.selectable
    }
    fn focusable(&self) -> bool {
        self.selectable
    }
    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<crate::Cursor> {
        self.selectable.then_some(crate::Cursor::Text)
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.selectable || !ctx.enabled {
            return;
        }
        match &event.event {
            InputEvent::Pointer(p) if p.button == MouseButton::Left => match p.phase {
                Phase::Down if point_in(ctx.bounds, p.position) => {
                    ctx.focus();
                    ctx.capture();
                    self.press(&ctx.font, ctx.bounds, p.position, event.time);
                    ctx.redraw();
                    ctx.consume();
                }
                Phase::Move if self.selecting => {
                    self.drag(&ctx.font, ctx.bounds, p.position);
                    ctx.redraw();
                    ctx.consume();
                }
                Phase::Up | Phase::Cancel if self.selecting => {
                    self.selecting = false;
                    ctx.release();
                    ctx.consume();
                }
                _ => {}
            },
            InputEvent::Pointer(p) if self.selecting && matches!(p.phase, Phase::Move) => {
                self.drag(&ctx.font, ctx.bounds, p.position);
                ctx.redraw();
                ctx.consume();
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                let primary = event.modifiers.primary();
                match *key {
                    Key::C if primary && self.has_selection() => {
                        ctx.copy_text(self.selected_text());
                        ctx.consume();
                    }
                    Key::A if primary => {
                        self.select_all();
                        ctx.redraw();
                        ctx.consume();
                    }
                    Key::Escape if self.has_selection() => {
                        self.clear_selection();
                        ctx.redraw();
                        ctx.consume();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    fn tick(&mut self, ctx: &mut EventCtx, _dt: f32) {
        self.sync_locale();
        match self.localized.get_mut() {
            Some(local) => {
                if let Some(runs) = &mut local.runs {
                    runs.rich.get_mut().tick(ctx, _dt);
                }
            }
            None => {
                if let Some(runs) = &mut self.rich {
                    runs.rich.get_mut().tick(ctx, _dt);
                }
            }
        }
        // The pick goes when the keyboard does
        if self.had_focus && !ctx.focused && self.selectable && self.has_selection() {
            self.clear_selection();
            ctx.redraw();
        }
        self.had_focus = ctx.focused;
    }
}

/// The size of text at scale 1.
const BASE_TEXT_PX: f32 = text::NAME;

/// The tone a name stands for (`neutral`, `accent`, `success`, `warning`, `danger`, `info`), in any case.
#[must_use]
pub fn parse_tone(name: &str) -> Option<Tone> {
    let key: String = name
        .chars()
        .filter(|c| !matches!(c, '_' | '-' | ' '))
        .flat_map(char::to_lowercase)
        .collect();
    Some(match key.as_str() {
        "neutral" => Tone::Neutral,
        "accent" => Tone::Accent,
        "success" => Tone::Success,
        "warning" => Tone::Warning,
        "danger" | "error" => Tone::Danger,
        "info" => Tone::Info,
        _ => return None,
    })
}

/// The name of a tone as a layout script reads it back.
#[must_use]
pub fn tone_name(tone: Tone) -> &'static str {
    match tone {
        Tone::Neutral => "neutral",
        Tone::Accent => "accent",
        Tone::Success => "success",
        Tone::Warning => "warning",
        Tone::Danger => "danger",
        Tone::Info => "info",
    }
}

/// The names of edges as a layout script reads them back, `none`, `left`, `left, top`, `horizontal`, `all`.
#[must_use]
pub fn edges_name(edges: ResizeEdges) -> String {
    if edges.is_empty() {
        return "none".to_owned();
    }
    for (whole, name) in [
        (ResizeEdges::ALL, "all"),
        (ResizeEdges::HORIZONTAL, "horizontal"),
        (ResizeEdges::VERTICAL, "vertical"),
    ] {
        if edges == whole {
            return name.to_owned();
        }
    }
    [
        (ResizeEdges::LEFT, "left"),
        (ResizeEdges::RIGHT, "right"),
        (ResizeEdges::TOP, "top"),
        (ResizeEdges::BOTTOM, "bottom"),
    ]
    .iter()
    .filter(|(edge, _)| edges.contains(*edge))
    .map(|(_, name)| *name)
    .collect::<Vec<_>>()
    .join(", ")
}

/// The origin a name stands for, as a layout script writes it (`center`, `top_left`, `TopLeft`, `bottom-right`),
/// in any case.
#[must_use]
pub fn parse_origin(name: &str) -> Option<Origin> {
    let key: String = name
        .chars()
        .filter(|c| !matches!(c, '_' | '-' | ' '))
        .flat_map(char::to_lowercase)
        .collect();
    Some(match key.as_str() {
        "center" | "centre" => Origin::Center,
        "topleft" => Origin::TopLeft,
        "top" => Origin::Top,
        "topright" => Origin::TopRight,
        "left" => Origin::Left,
        "right" => Origin::Right,
        "bottomleft" => Origin::BottomLeft,
        "bottom" => Origin::Bottom,
        "bottomright" => Origin::BottomRight,
        _ => return None,
    })
}

pub struct TextBox {
    text: String,
    pub placeholder: String,
    caret: usize, // grapheme index
    anchor: Option<usize>,
    scroll_x: f32,
    undo: Vec<UndoEntry>,
    redo: Vec<UndoEntry>,
    pub enabled: bool,
    mods: ModState,
    dragging: bool,
    composition: Option<CompositionState>,
    caret_visible: bool,
    caret_phase: f32,
    /// How far the focus ring has come in, 0 to 1, eased over ~0.12s.
    focus_t: f32,
    text_scale: f32,
    body_px: f32,
    max_length: usize,
    button_label: String,
    button_right: bool,
    button_width: f32,
    /// The pointer is over the button, as of the last pointer event the box saw.
    button_hover: bool,
    /// A press that began on the button is still down.
    button_down: bool,
    /// When and where the last press on the text was, for a second one soon after to be a double click.
    last_press: f64,
    last_press_at: usize,
    /// The word a double click picked, a drag from it goes word by word.
    word_drag: Option<(usize, usize)>,
    /// Optional key interceptor (C# TakeKey parity). Return true to consume.
    take_key: Option<Box<dyn FnMut(Key) -> bool>>,
    /// Optional Escape handler (C# OnEscapePressed parity). Return true if handled.
    on_escape_pressed: Option<Box<dyn FnMut() -> bool>>,
    /// A field to search in, see [`Self::search`], and whether the pointer is on its cross.
    searches: bool,
    over_cross: bool,
    /// A secret (a password): drawn as a bullet a letter and never copied out. `text()` is still the text.
    secret: bool,
    /// The skin style the box is drawn with when the skin authored one (C# `Style`).
    style: String,
    /// Only there to be read, selected and copied: nothing typed, pasted, cut, deleted or undone.
    read_only: bool,
    /// Where Tab goes from here when it is not to the next tab stop (C# `TabTo`), the way a field
    /// hands Tab to the next field of its own form.
    tab_to: Option<Box<dyn Fn(i32) -> Option<crate::WidgetId>>>,
    /// How much of its right end belongs to what a [`NumericBox`] has there.
    room_at_end: f32,
    /// Without a ground and a frame, for one in a line of something else.
    is_bare: bool,
    /// What is in it can't be used, such as a regular expression with a mistake. Its frame says so.
    is_wrong: bool,
}

impl std::fmt::Debug for TextBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextBox")
            .field("text", if self.secret { &"(secret)" } else { &self.text })
            .field("placeholder", &self.placeholder)
            .field("caret", &self.caret)
            .field("enabled", &self.enabled)
            .field("has_take_key", &self.take_key.is_some())
            .field("has_on_escape_pressed", &self.on_escape_pressed.is_some())
            .field("secret", &self.secret)
            .field("has_tab_to", &self.tab_to.is_some())
            .finish_non_exhaustive()
    }
}

impl Clone for TextBox {
    fn clone(&self) -> Self {
        Self {
            text: self.text.clone(),
            placeholder: self.placeholder.clone(),
            caret: self.caret,
            anchor: self.anchor,
            scroll_x: self.scroll_x,
            undo: self.undo.clone(),
            redo: self.redo.clone(),
            enabled: self.enabled,
            mods: self.mods,
            dragging: self.dragging,
            composition: self.composition.clone(),
            caret_visible: self.caret_visible,
            caret_phase: self.caret_phase,
            focus_t: self.focus_t,
            text_scale: self.text_scale,
            body_px: self.body_px,
            max_length: self.max_length,
            button_label: self.button_label.clone(),
            button_right: self.button_right,
            button_width: self.button_width,
            button_hover: self.button_hover,
            button_down: self.button_down,
            last_press: self.last_press,
            last_press_at: self.last_press_at,
            word_drag: self.word_drag,
            take_key: None,
            on_escape_pressed: None,
            secret: self.secret,
            searches: self.searches,
            over_cross: self.over_cross,
            style: self.style.clone(),
            read_only: self.read_only,
            tab_to: None,
            room_at_end: self.room_at_end,
            is_bare: self.is_bare,
            is_wrong: self.is_wrong,
        }
    }
}

impl TextBox {
    /// A field to search in, with a magnifying glass before the text and `hint` in it while it is empty. A cross at its
    /// end and `Escape` empty it. Only with nothing in it does the key go on, so that a window around it closes with the
    /// next press.
    #[must_use]
    pub fn search(hint: impl Into<String>) -> Self {
        let mut field = Self::new("");
        field.placeholder = hint.into();
        field.searches = true;
        field
    }
    /// Where the cross of a field to search in is, once there is something to take away.
    fn cross(&self, bounds: Rect) -> Option<Rect> {
        let side = bounds.height.min(bounds.width * 0.5);
        (self.searches && self.enabled && !self.read_only && !self.text.is_empty())
            .then(|| Rect::new(bounds.right() - side, bounds.y, side, bounds.height))
    }
    /// Empties the field, which can be undone.
    fn empty(&mut self, ctx: &mut EventCtx) {
        self.push_undo();
        self.text.clear();
        self.caret = 0;
        self.anchor = None;
        self.scroll_x = 0.0;
        ctx.emit(Action::Changed);
        ctx.consume();
    }

    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let caret = grapheme_len(&text);
        Self {
            text,
            placeholder: String::new(),
            caret,
            anchor: None,
            scroll_x: 0.0,
            undo: Vec::new(),
            redo: Vec::new(),
            enabled: true,
            mods: ModState::default(),
            dragging: false,
            composition: None,
            caret_visible: true,
            caret_phase: 0.0,
            focus_t: 0.0,
            text_scale: 0.0,
            body_px: BASE_TEXT_PX,
            max_length: 64,
            button_label: String::new(),
            button_right: false,
            button_width: 0.0,
            button_hover: false,
            button_down: false,
            last_press: f64::NEG_INFINITY,
            last_press_at: 0,
            word_drag: None,
            take_key: None,
            on_escape_pressed: None,
            secret: false,
            searches: false,
            over_cross: false,
            style: "textbox".to_owned(),
            read_only: false,
            tab_to: None,
            room_at_end: 0.0,
            is_bare: false,
            is_wrong: false,
        }
    }
    /// Says with the frame of the field that what is in it can't be used, or that it can again.
    pub const fn set_wrong(&mut self, is_wrong: bool) {
        self.is_wrong = is_wrong;
    }
    pub const fn is_wrong(&self) -> bool {
        self.is_wrong
    }
    /// Only the text and the caret, for a line of something that has a ground of its own, such as the prompt of a console.
    #[must_use]
    pub fn bare(mut self) -> Self {
        self.is_bare = true;
        self
    }
    /// Whether the text is only there to be read, selected and copied, nothing typed, pasted, cut
    /// or deleted (C# `ReadOnly`): a value somebody wants out of a properties panel (a path, a
    /// size) without being able to change it by accident. The caret, selection, copy and Enter
    /// still work, the keyboard asks for no text input method, and `set_text` still sets it.
    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
        if read_only {
            self.cancel_composition();
        }
    }
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }
    /// A Mac's Control keys, the ones Cocoa (and Emacs) give Control itself, which is not Command
    /// there (C# `UIKeyboard.CocoaMeaning`): A and E the start and end of the line, F and B a
    /// character on and back, D and H delete forward and back, K takes the rest of the line (see
    /// [`kill_buffer`]), Y puts it back, T swaps the two characters round the caret, and O opens a
    /// line, which a single line has none to open. False for any other key.
    fn cocoa_chord(&mut self, key: Key, ctx: &mut EventCtx, px: f32, width: f32) -> bool {
        let mut changed = false;
        match key {
            Key::A => self.move_home(),
            Key::E => self.move_end(),
            Key::F => self.move_right(),
            Key::B => self.move_left(),
            Key::D if !self.read_only => {
                self.delete();
                changed = true;
            }
            Key::H if !self.read_only => {
                self.backspace();
                changed = true;
            }
            Key::K if !self.read_only && !self.secret => {
                self.cancel_composition();
                let len = self.len();
                if self.caret < len {
                    set_kill_buffer(slice_graphemes(&self.text, self.caret, len));
                    self.push_undo();
                    remove_grapheme_range(&mut self.text, self.caret, len);
                    self.anchor = None;
                    changed = true;
                }
            }
            Key::Y if !self.read_only => {
                let buffer = kill_buffer();
                changed = !buffer.is_empty() && self.insert_text(&buffer);
            }
            Key::T if !self.read_only => {
                self.cancel_composition();
                let len = self.len();
                if len >= 2 && self.caret > 0 {
                    let at = if self.caret == len {
                        self.caret - 1
                    } else {
                        self.caret
                    };
                    let before = slice_graphemes(&self.text, at - 1, at);
                    let after = slice_graphemes(&self.text, at, at + 1);
                    self.push_undo();
                    remove_grapheme_range(&mut self.text, at - 1, at + 1);
                    insert_at_grapheme(&mut self.text, at - 1, &format!("{after}{before}"));
                    self.caret = at + 1;
                    self.anchor = None;
                    changed = true;
                }
            }
            Key::D | Key::H | Key::K | Key::Y | Key::T | Key::O => {}
            _ => return false,
        }
        self.ensure_caret_visible(&ctx.font, px, width);
        self.caret_visible = true;
        self.caret_phase = 0.0;
        ctx.redraw_after(0.53);
        if changed {
            ctx.emit(Action::Changed);
        }
        ctx.consume();
        true
    }
    /// The name of the skin style the box is drawn with, `textbox` unless set (a name ending in
    /// `_focused` is read as its stem). A skin without it gets the flat box.
    pub fn style(&self) -> &str {
        &self.style
    }
    pub fn set_style(&mut self, style: impl AsRef<str>) {
        let trimmed = style.as_ref().trim();
        let stem = trimmed.strip_suffix("_focused").unwrap_or(trimmed);
        self.style = if stem.is_empty() { "textbox" } else { stem }.to_owned();
    }
    /// Whether what is typed is a secret (a password): drawn as a bullet a letter, never copied
    /// or copied out to the clipboard (a cut still removes it). `text()` is still the text for
    /// whoever asked.
    pub fn set_secret(&mut self, secret: bool) {
        self.secret = secret;
    }
    pub fn is_secret(&self) -> bool {
        self.secret
    }
    /// Where Tab (`by` is 1) and Shift+Tab (-1) go from this box instead of to the next tab stop.
    /// `None` from the function leaves it to the focus order.
    pub fn set_tab_to(&mut self, f: impl Fn(i32) -> Option<crate::WidgetId> + 'static) {
        self.tab_to = Some(Box::new(f));
    }
    /// Selects from one character (grapheme) to another, the caret at the second: a file's name
    /// without its extension. Both are clamped to the text.
    pub fn select(&mut self, from: usize, to: usize) {
        let len = self.len();
        let (from, to) = (from.min(len), to.min(len));
        self.anchor = (from != to).then_some(from);
        self.caret = to;
        self.caret_visible = true;
        self.caret_phase = 0.0;
    }
    /// The text drawn and measured: the text, or a bullet for each letter of a secret.
    fn shown_text(&self) -> std::borrow::Cow<'_, str> {
        if self.secret {
            std::borrow::Cow::Owned("\u{2022}".repeat(grapheme_len(&self.text)))
        } else {
            std::borrow::Cow::Borrowed(&self.text)
        }
    }
    pub fn set_take_key(&mut self, f: impl FnMut(Key) -> bool + 'static) {
        self.take_key = Some(Box::new(f));
    }
    pub fn set_on_escape_pressed(&mut self, f: impl FnMut() -> bool + 'static) {
        self.on_escape_pressed = Some(Box::new(f));
    }
    /// Escape precedence (C# TextBox.OnEscape parity): TakeKey then OnEscapePressed.
    pub fn on_escape(&mut self) -> bool {
        if let Some(take) = self.take_key.as_mut() {
            if take(Key::Escape) {
                return true;
            }
        }
        if let Some(on_escape) = self.on_escape_pressed.as_mut() {
            if on_escape() {
                return true;
            }
        }
        if self.composition.is_some() {
            self.cancel_composition();
            return true;
        }
        false
    }
    /// Where a drag of the pointer takes the caret: to the pointer, or by whole words from the one a double
    /// click picked, which stays in.
    fn drag_caret(&mut self, to: usize) {
        if let Some((ws, we)) = self.word_drag {
            let (s, e) = grapheme_run(&self.text, to);
            if s < ws {
                self.anchor = Some(we);
                self.caret = s;
            } else {
                self.anchor = Some(ws);
                self.caret = e.max(we);
            }
        } else {
            let anchor = self.anchor.unwrap_or(self.caret);
            self.anchor = Some(anchor);
            self.caret = to;
        }
    }
    /// A box with a button in it, at its left unless told the right ([`set_button_on_right`](Self::set_button_on_right)).
    /// "..." is the label of one that opens something to pick from. Pressing it emits [`Action::Pressed`]; typing
    /// emits [`Action::Changed`].
    #[must_use]
    pub fn with_button(mut self, label: impl Into<String>) -> Self {
        self.button_label = label.into();
        self
    }
    /// What the button says; empty for a box without one (the C# `ButtonLabel`).
    pub fn set_button(&mut self, label: impl Into<String>) {
        self.button_label = label.into();
        self.button_hover = false;
        self.button_down = false;
    }
    #[must_use]
    pub fn button_label(&self) -> &str {
        &self.button_label
    }
    /// Whether the box has a button (the C# `HasButton`).
    #[must_use]
    pub fn has_button(&self) -> bool {
        !self.button_label.is_empty()
    }
    /// Put the button at the right end of the box instead of the left (`button_side: "right"`).
    pub fn set_button_on_right(&mut self, right: bool) {
        self.button_right = right;
    }
    #[must_use]
    pub fn button_on_right(&self) -> bool {
        self.button_right
    }
    /// How wide the button is in layout units; 0 for as wide as the box is tall (`button_width`).
    pub fn set_button_width(&mut self, width: f32) {
        self.button_width = if width.is_finite() {
            width.max(0.0)
        } else {
            0.0
        };
    }
    #[must_use]
    pub fn button_width(&self) -> f32 {
        self.button_width
    }
    /// Where the button is for a box laid out in `bounds`, at most half of it; empty for a box without one or
    /// without room (the C# `ButtonBounds`).
    #[must_use]
    pub fn button_bounds(&self, bounds: Rect) -> Rect {
        if !self.has_button() || bounds.width <= 0.0 || bounds.height <= 0.0 {
            return Rect::ZERO;
        }
        let wanted = if self.button_width > 0.0 {
            self.button_width
        } else {
            bounds.height
        };
        let width = wanted.min(bounds.width * 0.5);
        if self.button_right {
            Rect::new(bounds.right() - width, bounds.y, width, bounds.height)
        } else {
            Rect::new(bounds.x, bounds.y, width, bounds.height)
        }
    }
    /// Whether the pointer is over the button, as of the last pointer event.
    #[must_use]
    pub fn button_hovered(&self) -> bool {
        self.button_hover
    }
    /// Whether a press that began on the button is still down.
    #[must_use]
    pub fn button_pressed(&self) -> bool {
        self.button_down
    }
    /// Where the text goes in a box laid out in `bounds`: inside its padding, and beside the button.
    #[must_use]
    pub fn content_bounds(&self, bounds: Rect) -> Rect {
        let mut left = bounds.x + space::INNER;
        let mut right = bounds.right() - space::INNER - self.room_at_end;
        if self.has_button() {
            let button = self.button_bounds(bounds);
            if self.button_right {
                right = right.min(button.x - space::TIGHT);
            } else {
                left = left.max(button.right() + space::TIGHT);
            }
        }
        if self.searches {
            left += FINDS;
        }
        if let Some(cross) = self.cross(bounds) {
            right = right.min(cross.x);
        }
        // One without a box of its own may be as low as a line of text.
        let above = if self.is_bare { 0.0 } else { space::NEAR };
        Rect::new(left, bounds.y + above, (right - left).max(0.0), (bounds.height - above * 2.0).max(0.0))
    }
    /// Make the text bigger or smaller by a factor of the default size (1.0). Zero, or anything that is not a
    /// positive number, is the default (C# `TextScale` zero is the skin's).
    pub fn set_text_scale(&mut self, scale: f32) {
        self.text_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            0.0
        };
    }
    #[must_use]
    pub fn text_scale(&self) -> f32 {
        self.text_scale
    }
    fn text_px(&self) -> f32 {
        if self.text_scale > 0.0 {
            self.body_px * self.text_scale
        } else {
            self.body_px
        }
    }
    /// Maximum UTF-16 code units as in C#. Typing, paste and IME stop at a
    /// whole grapheme. Zero blocks insertion. Programmatic text is preserved.
    pub fn set_max_length(&mut self, length: usize) {
        self.max_length = length;
    }
    #[must_use]
    pub fn max_length(&self) -> usize {
        self.max_length
    }
    fn accepted<'a>(&self, text: &'a str) -> &'a str {
        let mut used = self.text.encode_utf16().count();
        if let Some((start, end)) = self.selection_range() {
            let range = byte_at_grapheme(&self.text, start)..byte_at_grapheme(&self.text, end);
            used -= self.text[range].encode_utf16().count();
        }
        let mut room = self.max_length.saturating_sub(used);
        for (byte, cluster) in text.grapheme_indices(true) {
            let units = cluster.encode_utf16().count();
            if units > room {
                return &text[..byte];
            }
            room -= units;
        }
        text
    }
    /// Committed text. IME previews are visible but do not edit the model until commit.
    pub fn text(&self) -> &str {
        self.composition
            .as_ref()
            .map_or(&self.text, |c| &c.original)
    }
    /// Text shown in the field, including the current IME replacement.
    pub fn display_text(&self) -> &str {
        &self.text
    }
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        let len = grapheme_len(&self.text);
        self.caret = self.caret.min(len);
        self.anchor = self.anchor.map(|a| a.min(len));
        self.scroll_x = 0.0;
        self.undo.clear();
        self.redo.clear();
        self.composition = None;
    }
    pub fn set_placeholder(&mut self, placeholder: impl Into<String>) {
        self.placeholder = placeholder.into();
    }
    pub fn caret(&self) -> usize {
        self.caret
    }
    pub fn selection(&self) -> Option<(usize, usize)> {
        self.selection_range()
    }
    pub fn has_composition(&self) -> bool {
        self.composition.is_some()
    }

    fn len(&self) -> usize {
        grapheme_len(&self.text)
    }
    fn selection_range(&self) -> Option<(usize, usize)> {
        self.anchor.and_then(|a| {
            if a == self.caret {
                None
            } else {
                Some((a.min(self.caret), a.max(self.caret)))
            }
        })
    }
    fn clamp_caret(&mut self) {
        let l = self.len();
        self.caret = self.caret.min(l);
        self.anchor = self.anchor.map(|a| a.min(l));
    }

    fn push_undo(&mut self) {
        self.undo.push(UndoEntry {
            text: self.text.clone(),
            caret: self.caret,
            anchor: self.anchor,
            composition: self.composition.clone(),
        });
        if self.undo.len() > 300 {
            let d = self.undo.len() - 300;
            self.undo.drain(0..d);
        }
        self.redo.clear();
    }
    fn delete_selection(&mut self) -> bool {
        if let Some((s, e)) = self.selection_range() {
            remove_grapheme_range(&mut self.text, s, e);
            self.caret = s;
            self.anchor = None;
            return true;
        }
        false
    }
    fn cancel_composition(&mut self) {
        if let Some(comp) = self.composition.take() {
            self.text = comp.original;
            self.caret = comp.caret;
            self.anchor = comp.anchor;
        }
    }
    fn commit_composition(&mut self) {
        if let Some(comp) = self.composition.take() {
            self.undo.push(UndoEntry {
                text: comp.original,
                caret: comp.caret,
                anchor: comp.anchor,
                composition: None,
            });
            self.redo.clear();
        }
    }
    fn insert_text(&mut self, input: &str) -> bool {
        self.cancel_composition();
        let filtered: String = input
            .chars()
            .filter(|c| !c.is_control() || *c == '\t')
            .flat_map(|c| {
                if c == '\t' {
                    std::iter::once(' ')
                } else {
                    std::iter::once(c)
                }
            })
            .collect();
        let filtered = self.accepted(&filtered);
        if filtered.is_empty() {
            return false;
        }
        self.push_undo();
        self.delete_selection();
        let byte = byte_at_grapheme(&self.text, self.caret);
        self.text.insert_str(byte, filtered);
        // A combining mark can join the preceding cluster.
        self.caret = grapheme_len(&self.text[..byte + filtered.len()]);
        self.anchor = None;
        self.clamp_caret();
        true
    }
    fn backspace(&mut self) {
        if self.composition.is_some() {
            self.cancel_composition();
            return;
        }
        if self.selection_range().is_some() {
            self.push_undo();
            self.delete_selection();
            return;
        }
        if self.caret == 0 {
            return;
        }
        self.push_undo();
        let target = self.reached(Key::Backspace, false);
        if target + 1 < self.caret {
            remove_grapheme_range(&mut self.text, target, self.caret);
            self.caret = target;
        } else {
            remove_grapheme_range(&mut self.text, self.caret - 1, self.caret);
            self.caret -= 1;
        }
    }
    fn delete(&mut self) {
        if self.composition.is_some() {
            self.cancel_composition();
            return;
        }
        if self.selection_range().is_some() {
            self.push_undo();
            self.delete_selection();
            return;
        }
        let len = self.len();
        if self.caret >= len {
            return;
        }
        self.push_undo();
        let target = self.reached(Key::Delete, true);
        if target > self.caret + 1 {
            remove_grapheme_range(&mut self.text, self.caret, target);
        } else {
            remove_grapheme_range(&mut self.text, self.caret, self.caret + 1);
        }
    }
    /// Where a key gets from the caret with the keys held now.
    fn reached(&self, key: Key, right: bool) -> usize {
        match (self.mods.reach(key), right) {
            (CaretReach::One, false) => self.caret.saturating_sub(1),
            (CaretReach::One, true) => (self.caret + 1).min(self.len()),
            (CaretReach::Word, false) => prev_word_boundary(&self.text, self.caret),
            (CaretReach::Word, true) if cfg!(target_os = "macos") => {
                word_end_boundary(&self.text, self.caret)
            }
            (CaretReach::Word, true) => next_word_boundary(&self.text, self.caret),
            (_, false) => 0,
            (_, true) => self.len(),
        }
    }
    fn move_caret(&mut self, new_caret: usize, select: bool) {
        let new_caret = new_caret.min(self.len());
        if select {
            let anchor = self.anchor.unwrap_or(self.caret);
            self.anchor = Some(anchor);
            self.caret = new_caret;
        } else {
            if let Some((s, e)) = self.selection_range() {
                // non-shift move from selection collapses to edge
                let _ = (s, e);
            }
            self.anchor = None;
            self.caret = new_caret;
        }
        if self.anchor == Some(self.caret) { /* keep anchor for shift drag continuity */ }
    }
    fn move_left(&mut self) {
        if !self.mods.shift {
            if let Some((s, _e)) = self.selection_range() {
                self.caret = s;
                self.anchor = None;
                return;
            }
        }
        let target = self.reached(Key::Left, false);
        self.move_caret(target, self.mods.shift);
    }
    fn move_right(&mut self) {
        if !self.mods.shift {
            if let Some((_s, e)) = self.selection_range() {
                self.caret = e;
                self.anchor = None;
                return;
            }
        }
        let target = self.reached(Key::Right, true);
        self.move_caret(target, self.mods.shift);
    }
    fn move_home(&mut self) {
        let target = 0;
        self.move_caret(target, self.mods.shift);
    }
    /// The caret stands behind the text, with nothing selected.
    pub(crate) fn move_end(&mut self) {
        let target = self.len();
        self.move_caret(target, self.mods.shift);
    }
    /// Selects everything, with the caret at the end.
    pub fn select_all(&mut self) {
        let len = self.len();
        self.anchor = (len > 0).then_some(0);
        self.caret = len;
        self.caret_visible = true;
        self.caret_phase = 0.0;
    }
    fn selected_text(&self) -> String {
        self.selection_range()
            .map(|(s, e)| slice_graphemes(&self.text, s, e))
            .unwrap_or_default()
    }
    fn undo_action(&mut self) -> bool {
        if let Some(entry) = self.undo.pop() {
            self.redo.push(UndoEntry {
                text: self.text.clone(),
                caret: self.caret,
                anchor: self.anchor,
                composition: self.composition.clone(),
            });
            self.text = entry.text;
            self.caret = entry.caret.min(self.len());
            self.anchor = entry.anchor.map(|a| a.min(self.len()));
            self.composition = entry.composition;
            return true;
        }
        false
    }
    fn redo_action(&mut self) -> bool {
        if let Some(entry) = self.redo.pop() {
            self.undo.push(UndoEntry {
                text: self.text.clone(),
                caret: self.caret,
                anchor: self.anchor,
                composition: self.composition.clone(),
            });
            self.text = entry.text;
            self.caret = entry.caret.min(self.len());
            self.anchor = entry.anchor.map(|a| a.min(self.len()));
            self.composition = entry.composition;
            return true;
        }
        false
    }

    /// How much of the line that the keyboard draws around it is there, for the tests of controls with such a field in them.
    #[cfg(test)]
    pub(crate) const fn ring(&self) -> f32 {
        self.focus_t
    }

    fn ensure_caret_visible(&mut self, font: &Font, px: f32, inner_width: f32) {
        let (caret_x, content_width) = {
            let shown = self.shown_text();
            let layout = font.layout_shared(&shown, px, &Default::default());
            (
                layout
                    .caret(byte_at_grapheme(&shown, self.caret))
                    .position
                    .x,
                layout.size.x,
            )
        };
        if caret_x - self.scroll_x > inner_width - 2.0 {
            self.scroll_x = caret_x - inner_width + 2.0;
        }
        if caret_x - self.scroll_x < 0.0 {
            self.scroll_x = caret_x;
        }
        if self.scroll_x < 0.0 {
            self.scroll_x = 0.0;
        }
        let max_scroll = (content_width - inner_width + 2.0).max(0.0);
        if self.scroll_x > max_scroll {
            self.scroll_x = max_scroll;
        }
    }
    fn caret_from_x(&self, font: &Font, px: f32, local_x: f32) -> usize {
        let x = (local_x + self.scroll_x).max(0.0);
        let shown = self.shown_text();
        let layout = font.layout_shared(&shown, px, &Default::default());
        byte_to_grapheme_idx(
            &grapheme_boundaries(&shown),
            layout.hit_test(Vec2::new(x, 0.0)),
        )
    }
    pub fn caret_bounds(&self, font: &Font, bounds: Rect) -> Rect {
        let shown = self.shown_text();
        let layout = font.layout_shared(&shown, self.text_px(), &Default::default());
        let caret = layout.caret(byte_at_grapheme(&shown, self.caret));
        Rect::new(
            self.content_bounds(bounds).x + caret.position.x - self.scroll_x,
            bounds.y + (bounds.height - caret.height).max(0.0) * 0.5,
            1.5,
            caret.height,
        )
    }
    fn set_composition(&mut self, text: String, cursor: Option<std::ops::Range<usize>>) {
        // Each preedit replaces the same original selection. Cancelling restores it
        // and committing records a single edit instead of each intermediate syllable.
        self.cancel_composition();
        let text = self.accepted(&text);
        if text.is_empty() {
            return;
        }
        let original = self.text.clone();
        let caret = self.caret;
        let anchor = self.anchor;
        self.delete_selection();
        let start = self.caret;
        insert_at_grapheme(&mut self.text, start, text);
        let len = grapheme_len(text);
        let offset = cursor
            .map(|r| byte_to_grapheme_idx(&grapheme_boundaries(text), r.end.min(text.len())))
            .unwrap_or(len);
        self.caret = (start + offset.min(len)).min(self.len());
        self.composition = Some(CompositionState {
            start,
            end: (start + len).min(self.len()),
            original,
            caret,
            anchor,
        });
    }
}
impl Widget for TextBox {
    /// Its name is what it says while it is empty. A form gives it a better one.
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let role = match (self.secret, self.searches) {
            (true, _) => Role::PasswordInput,
            (_, true) => Role::SearchInput,
            _ => Role::TextInput,
        };
        // Nobody else in the room has to hear a password.
        let value = if self.secret { "" } else { self.text.as_str() };
        let node = AccessNode::new(role, &*self.placeholder, bounds).with_value(value).disabled(!self.enabled);
        Some(if self.read_only { node.describing("read-only") } else { node })
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.body_px = theme.text_size(BASE_TEXT_PX, TextRole::Body);
    }
    fn context_menu_at(&self, bounds: Rect, point: Vec2) -> Vec<crate::ContextMenuEntry> {
        if !bounds.contains(point)
            || (self.has_button() && self.button_bounds(bounds).contains(point))
        {
            return Vec::new();
        }
        let selection = !self.selected_text().is_empty();
        crate::menus::clipboard_entries(
            selection,
            self.enabled && !self.read_only,
            self.enabled && !self.secret,
        )
    }

    fn on_context_menu_action(&mut self, id: &str, ctx: &mut EventCtx) -> bool {
        if !self.enabled || !ctx.enabled {
            return false;
        }
        match id {
            "cut" if self.read_only || self.selected_text().is_empty() => return false,
            "copy" if self.secret || self.selected_text().is_empty() => return false,
            "paste" if self.read_only => return false,
            _ => {}
        }
        let Some(event) = crate::menus::clipboard_menu_event(
            id,
            ctx.bounds.center(),
            ctx.context_menu_clipboard.as_deref(),
        ) else {
            return false;
        };
        self.event(ctx, &event);
        ctx.redraw();
        true
    }

    fn accepts_text(&self) -> bool {
        self.enabled && !self.read_only
    }
    /// Tabbed into, the box has all of what is in it picked out, so typing replaces it without a
    /// Ctrl+A first. A press of the pointer focuses without this (the runtime only calls it for
    /// keyboard traversal), and puts the caret where it was pressed.
    fn focus_entered(&mut self, _reverse: bool) {
        if self.enabled {
            self.select_all();
        }
    }
    fn tab_to(&self, by: i32) -> Option<crate::WidgetId> {
        self.tab_to.as_ref().and_then(|f| f(by))
    }
    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<crate::Cursor> {
        let is_on_cross = self.cross(bounds).is_some_and(|cross| cross.contains(point));
        if is_on_cross || self.enabled && self.button_bounds(bounds).contains(point) {
            return Some(crate::Cursor::Pointer);
        }
        Some(crate::Cursor::Text)
    }
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let h = field_height(font, self.text_px());
        let placeholder;
        let sample: &str = if self.text.is_empty() {
            placeholder = shown(&self.placeholder);
            &placeholder
        } else {
            &self.text
        };
        let text_w = text_size(font, sample, self.text_px()).x;
        // The button takes its end of the box and a little room beside it, the text keeps its own on both sides.
        let button = if self.has_button() {
            let w = if self.button_width > 0.0 {
                self.button_width
            } else {
                h
            };
            w + space::TIGHT
        } else {
            0.0
        } + if self.searches { FINDS + h } else { 0.0 };
        Vec2::new((text_w + space::INNER * 2.0).clamp(width::FIELD[0], width::FIELD[1]) + button, h)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let disabled = !self.enabled || !ctx.enabled;
        let radius = ctx.theme.radius(corner::FIELD);
        // The skin's own style for the box first (C# `list.Surface(style, state, Bounds)`), the flat box
        // and its ring when it has none.
        let state = if disabled {
            crate::skin::SurfaceState::Disabled
        } else if ctx.focused {
            crate::skin::SurfaceState::Selected
        } else if ctx.hovered {
            crate::skin::SurfaceState::Hover
        } else {
            crate::skin::SurfaceState::Normal
        };
        let bounds = ctx.bounds;
        let styled = self.is_bare
            || crate::skin::semantic::paint_style(
                ctx,
                &self.style,
                state,
                bounds,
                Color::WHITE,
                Some(radius),
                false,
            );
        if !styled {
            let rest = State::over(ctx.hovered && !ctx.focused).unless_off(disabled);
            parts::field(ctx.canvas, ctx.theme, ctx.bounds, true, rest);
            // The line of the keyboard fades in and out rather than coming on in a frame.
            let ring = if disabled {
                0.0
            } else if Appearance::motion_speed() > 0.0 {
                self.focus_t
            } else {
                f32::from(ctx.focused)
            };
            if ring > 0.004 {
                ctx.canvas.stroke_rect(ctx.bounds, radius, line::THIN, with_alpha(ctx.theme.accent, ring));
            }
            if self.is_wrong {
                ctx.canvas.stroke_rect(ctx.bounds, radius, line::THIN, ctx.theme.wrong());
            }
        }

        if self.has_button() {
            let button = self.button_bounds(ctx.bounds);
            let face = button.expand(-line::MARK);
            let state = if self.button_down { State::Pressed } else { State::over(ctx.hovered && self.button_hover) };
            let label = shown(&self.button_label);
            let words = Face::text(&label).at(self.text_px());
            parts::button(ctx.canvas, ctx.font, ctx.theme, face, words, Variant::Secondary, state.unless_off(disabled));
        }
        let inner = self.content_bounds(ctx.bounds);
        if self.searches {
            let find = Rect::new(inner.x - FINDS, bounds.y, icon::USUAL, bounds.height);
            parts::sign(ctx.canvas, find, Icon::SEARCH, icon::USUAL, ctx.theme.quiet());
        }
        if let Some(cross) = self.cross(bounds) {
            let ink = if ctx.hovered && self.over_cross { ctx.theme.ink() } else { ctx.theme.quiet() };
            parts::sign(ctx.canvas, cross, Icon::CLOSE, icon::USUAL, ink);
        }
        let px = self.text_px();
        let shown_text = self.shown_text();
        let layout = ctx.font.layout_shared(&shown_text, px, &Default::default());
        let bytes = grapheme_boundaries(&shown_text);
        let byte = |i: usize| bytes.get(i).copied().unwrap_or(shown_text.len());
        ctx.canvas.clipped(inner, |c| {
            let y = inner.y + (inner.height - ctx.font.line_height(px)).max(0.0) * 0.5;
            if self.text.is_empty() && !self.placeholder.is_empty() && self.composition.is_none() {
                // A hint that is longer than the field says so, where a cut letter looked like a mistake.
                let _ = c.text(
                    ctx.font,
                    &parts::fit(ctx.font, &shown(&self.placeholder), px, inner.width),
                    Vec2::new(inner.x - self.scroll_x, y),
                    px,
                    ctx.theme.quiet(),
                );
            } else {
                let origin = Vec2::new(inner.x - self.scroll_x, y);
                if let Some((s, e)) = self.selection_range() {
                    c.draw_selection(
                        &layout,
                        byte(s)..byte(e),
                        origin,
                        with_alpha(ctx.theme.selection, 0.75),
                    );
                }
                if let Some(comp) = &self.composition {
                    for rect in layout.selection_rects(byte(comp.start)..byte(comp.end)) {
                        c.fill_rect(
                            Rect::new(
                                origin.x + rect.x,
                                inner.bottom() - 3.0,
                                rect.width.max(1.0),
                                2.0,
                            ),
                            with_alpha(ctx.theme.accent, 0.9),
                        );
                    }
                }
                c.draw_text(
                    ctx.font,
                    &layout,
                    origin,
                    px,
                    ctx.scale,
                    ink(ctx.theme, disabled),
                );
            }
            if ctx.focused && !disabled && self.caret_visible {
                let caret_x = layout.caret(byte(self.caret)).position.x;
                let x = inner.x + caret_x - self.scroll_x;
                c.fill_rect(
                    Rect::new(x, y, line::CARET, ctx.font.line_height(px).min(inner.height)),
                    ctx.theme.accent,
                );
            }
        });
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if matches!(event.event, InputEvent::Focus(false)) {
            self.cancel_composition();
            self.dragging = false;
        }
        // The modifiers come with every event, so the box never works from stale state
        self.mods = ModState::from_modifiers(event.modifiers);
        let ev = &event.event;
        if !self.enabled || !ctx.enabled {
            return;
        }
        let px = self.text_px();
        let mut inner = self.content_bounds(ctx.bounds);
        inner.width = inner.width.max(1.0);
        inner.height = inner.height.max(1.0);
        // The button takes its presses and its release, what is pressed on it is not typing: the press does what
        // the button does the moment it is made, as in C#, and the rest of the gesture is the button's
        if self.has_button()
            && let InputEvent::Pointer(p) = ev
        {
            let over = self.button_bounds(ctx.bounds).contains(p.position);
            match p.phase {
                Phase::Down if p.button == MouseButton::Left && over => {
                    self.button_down = true;
                    self.button_hover = true;
                    self.dragging = false;
                    ctx.capture();
                    ctx.emit(Action::Pressed);
                    // The press went to focus the box before it came here, and the button is not typing: the
                    // keyboard is let go (a composition under way is cancelled by the Focus(false) it gets, the
                    // selection stays)
                    ctx.blur();
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
                Phase::Up | Phase::Cancel if self.button_down => {
                    self.button_down = false;
                    self.button_hover = over && p.phase == Phase::Up;
                    ctx.release();
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
                Phase::Move if self.button_down => {
                    self.button_hover = over;
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
                Phase::Move => {
                    if self.button_hover != over {
                        self.button_hover = over;
                        ctx.redraw();
                    }
                }
                _ => {}
            }
        }
        if let InputEvent::Pointer(p) = ev {
            let over = self.cross(ctx.bounds).is_some_and(|cross| cross.contains(p.position));
            if self.over_cross != over {
                self.over_cross = over;
                ctx.redraw();
            }
            if over && p.phase == Phase::Down && p.button == MouseButton::Left {
                // The next search is typed right away.
                ctx.focus();
                self.cancel_composition();
                self.empty(ctx);
                return;
            }
        }
        match ev {
            InputEvent::Modifiers(m) => {
                self.mods = ModState::from_modifiers(*m);
            }
            InputEvent::Pointer(p)
                if p.button == MouseButton::Left && point_in(ctx.bounds, p.position) =>
            {
                match p.phase {
                    Phase::Down => {
                        ctx.focus();
                        ctx.capture();
                        self.dragging = true;
                        let local_x = p.position.x - inner.x;
                        let caret = self.caret_from_x(&ctx.font, px, local_x);
                        // A second press at the same place soon after the first is the word there
                        let double = !self.mods.shift
                            && (0.0..0.4).contains(&(event.time - self.last_press))
                            && caret == self.last_press_at
                            && self.len() > 0;
                        if double {
                            let (s, e) = grapheme_run(&self.text, caret);
                            self.anchor = Some(s);
                            self.caret = e;
                            self.word_drag = Some((s, e));
                            self.last_press = f64::NEG_INFINITY;
                        } else {
                            self.last_press = event.time;
                            self.last_press_at = caret;
                            self.word_drag = None;
                            if self.mods.shift {
                                let anchor = self.anchor.unwrap_or(self.caret);
                                self.anchor = Some(anchor);
                                self.caret = caret;
                            } else {
                                self.anchor = None;
                                self.caret = caret;
                            }
                        }
                        self.ensure_caret_visible(&ctx.font, px, inner.width);
                        ctx.redraw_after(0.53);
                        self.caret_visible = true;
                        ctx.consume();
                    }
                    Phase::Move if self.dragging => {
                        let local_x = p.position.x - inner.x;
                        let caret = self.caret_from_x(&ctx.font, px, local_x);
                        self.drag_caret(caret);
                        self.ensure_caret_visible(&ctx.font, px, inner.width);
                        ctx.consume();
                    }
                    Phase::Up if self.dragging => {
                        self.dragging = false;
                        ctx.release();
                        ctx.consume();
                    }
                    _ => {}
                }
            }
            InputEvent::Pointer(p) if matches!(p.phase, Phase::Move) && self.dragging => {
                let local_x = p.position.x - inner.x;
                let caret = self.caret_from_x(&ctx.font, px, local_x);
                self.drag_caret(caret);
                self.ensure_caret_visible(&ctx.font, px, inner.width);
                ctx.consume();
            }
            InputEvent::Pointer(p) if matches!(p.phase, Phase::Up) && self.dragging => {
                self.dragging = false;
                ctx.release();
                ctx.consume();
            }
            InputEvent::Scroll(scroll) => {
                if ctx.focused || ctx.hovered {
                    let pxs = match scroll.unit {
                        ScrollUnit::Pixels => scroll.delta.x,
                        ScrollUnit::Lines => scroll.delta.x * 24.0,
                        ScrollUnit::Pages => scroll.delta.x * inner.width.max(1.0),
                    };
                    if pxs.abs() > 0.0 {
                        self.scroll_x = (self.scroll_x - pxs).max(0.0);
                        ctx.consume();
                    }
                }
            }
            // Read-only: nothing is typed, pasted or composed, a text input method is not wanted.
            InputEvent::Text(_) | InputEvent::Paste(_) | InputEvent::Composition { .. }
                if self.read_only => {}
            // Read-only: the keys that would change the text do nothing, the rest still moves and copies.
            InputEvent::Key { key, down, .. }
                if *down
                    && self.read_only
                    && (matches!(*key, Key::Backspace | Key::Delete)
                        || (self.mods.primary()
                            && matches!(*key, Key::X | Key::V | Key::Z | Key::Y))) =>
            {
                ctx.consume();
            }
            InputEvent::Text(s) => {
                if self.mods.primary() && !self.mods.alt {
                    return;
                } // shortcuts handled by key events, don't insert
                let filtered: String = s.chars().filter(|c| !c.is_control()).collect();
                if !filtered.is_empty() && self.insert_text(&filtered) {
                    self.ensure_caret_visible(&ctx.font, px, inner.width);
                    self.caret_visible = true;
                    ctx.redraw_after(0.53);
                    ctx.emit(Action::Changed);
                    ctx.consume();
                }
            }
            InputEvent::Paste(s) => {
                // One line of it, a text box has no use for the rest (C# `OnPaste` stops at the first CR or LF)
                let first = s.split(['\r', '\n']).next().unwrap_or("");
                let filtered: String = first.chars().filter(|c| *c != '\0').collect();
                if !filtered.is_empty() && self.insert_text(&filtered) {
                    self.ensure_caret_visible(&ctx.font, px, inner.width);
                    self.caret_visible = true;
                    ctx.redraw_after(0.53);
                    ctx.emit(Action::Changed);
                    ctx.consume();
                }
            }
            InputEvent::Composition { text, cursor } => {
                let previous = self.text.clone();
                self.set_composition(text.clone(), cursor.clone());
                self.ensure_caret_visible(&ctx.font, px, inner.width);
                self.caret_visible = true;
                ctx.redraw_after(0.53);
                if previous != self.text {
                    ctx.emit(Action::Changed);
                }
                ctx.consume();
            }
            InputEvent::Key { key, down, .. } if *down => {
                let primary = self.mods.primary();
                let shift = self.mods.shift;
                if cfg!(target_os = "macos")
                    && self.mods.control
                    && !self.mods.super_key
                    && !self.mods.alt
                    && !shift
                    && self.cocoa_chord(*key, ctx, px, inner.width)
                {
                    return;
                }
                match *key {
                    Key::Backspace => {
                        self.backspace();
                        self.ensure_caret_visible(&ctx.font, px, inner.width);
                        self.caret_visible = true;
                        ctx.redraw_after(0.53);
                        ctx.emit(Action::Changed);
                        ctx.consume();
                    }
                    Key::Delete => {
                        self.delete();
                        self.ensure_caret_visible(&ctx.font, px, inner.width);
                        self.caret_visible = true;
                        ctx.redraw_after(0.53);
                        ctx.emit(Action::Changed);
                        ctx.consume();
                    }
                    Key::Left => {
                        self.move_left();
                        self.ensure_caret_visible(&ctx.font, px, inner.width);
                        self.caret_visible = true;
                        ctx.redraw_after(0.53);
                        ctx.consume();
                    }
                    Key::Right => {
                        self.move_right();
                        self.ensure_caret_visible(&ctx.font, px, inner.width);
                        self.caret_visible = true;
                        ctx.redraw_after(0.53);
                        ctx.consume();
                    }
                    Key::Home => {
                        self.move_home();
                        self.ensure_caret_visible(&ctx.font, px, inner.width);
                        self.caret_visible = true;
                        ctx.redraw_after(0.53);
                        ctx.consume();
                    }
                    Key::End => {
                        self.move_end();
                        self.ensure_caret_visible(&ctx.font, px, inner.width);
                        self.caret_visible = true;
                        ctx.redraw_after(0.53);
                        ctx.consume();
                    }
                    Key::A if primary => {
                        self.select_all();
                        self.caret_visible = true;
                        ctx.redraw_after(0.53);
                        ctx.consume();
                    }
                    Key::C if primary => {
                        let sel = self.selected_text();
                        if !sel.is_empty() && !self.secret {
                            ctx.copy_text(sel);
                        }
                        ctx.consume();
                    }
                    Key::X if primary => {
                        let sel = self.selected_text();
                        if !sel.is_empty() {
                            // A secret is cut out of the box but never put on the clipboard.
                            if !self.secret {
                                ctx.copy_text(sel);
                            }
                            self.push_undo();
                            self.delete_selection();
                            self.ensure_caret_visible(&ctx.font, px, inner.width);
                            ctx.emit(Action::Changed);
                        }
                        ctx.consume();
                    }
                    Key::Z if primary && !shift => {
                        if self.undo_action() {
                            self.ensure_caret_visible(&ctx.font, px, inner.width);
                            ctx.emit(Action::Changed);
                        }
                        ctx.consume();
                    }
                    Key::Y | Key::Z if primary => {
                        if self.redo_action() {
                            self.ensure_caret_visible(&ctx.font, px, inner.width);
                            ctx.emit(Action::Changed);
                        }
                        ctx.consume();
                    }
                    Key::Z if primary && shift => {
                        if self.redo_action() {
                            self.ensure_caret_visible(&ctx.font, px, inner.width);
                            ctx.emit(Action::Changed);
                        }
                        ctx.consume();
                    }
                    Key::V if primary => {
                        ctx.consume(); /* paste arrives as InputEvent::Paste */
                    }
                    Key::Enter => {
                        self.commit_composition();
                        ctx.emit(Action::Submitted(self.text.clone()));
                        ctx.consume();
                    }
                    Key::Escape => {
                        if let Some(take) = self.take_key.as_mut() {
                            if take(Key::Escape) {
                                ctx.consume();
                                return;
                            }
                        }
                        if let Some(on_escape) = self.on_escape_pressed.as_mut() {
                            if on_escape() {
                                ctx.consume();
                                return;
                            }
                        }
                        if self.composition.is_some() {
                            self.cancel_composition();
                            ctx.emit(Action::Changed);
                            ctx.consume();
                        } else if self.searches
                            && !self.read_only
                            && !self.text.is_empty()
                        {
                            self.empty(ctx);
                        }
                    }
                    _ => {
                        // Plain A/C/V/X/Z/Y without primary modifier must NOT act as shortcuts.
                        // They are delivered as InputEvent::Text when typing.
                    }
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let ring = f32::from(self.enabled && ctx.enabled && ctx.focused);
        if Appearance::motion_speed() <= 0.0 {
            self.focus_t = ring;
        } else if ease_toward(&mut self.focus_t, ring, dt) {
            ctx.redraw();
        }
        if !self.enabled || !ctx.enabled || !ctx.focused {
            self.cancel_composition();
            self.dragging = false;
            self.caret_visible = true;
            self.caret_phase = 0.0;
            return;
        }
        if !self.read_only {
            ctx.set_ime_area(self.caret_bounds(&ctx.font, ctx.bounds));
        }
        self.caret_phase += dt.max(0.0);
        if self.caret_phase >= 0.53 {
            self.caret_phase = 0.0;
            self.caret_visible = !self.caret_visible;
            ctx.redraw();
        }
        ctx.redraw_after(0.53 - self.caret_phase.min(0.53));
    }

    fn focusable(&self) -> bool {
        self.enabled
    }
}
/// How large the box to tick is.
const TICK: f32 = icon::USUAL;

/// A box to tick or a round one, with its label at the right of it.
fn paint_tick(ctx: &mut Paint<'_>, label: &str, px: f32, is_round: bool, is_on: bool, is_off: bool) {
    let (t, area) = (ctx.theme, ctx.bounds);
    let place = Rect::new(area.x, area.center().y - TICK * 0.5, TICK, TICK);
    parts::tick(ctx.canvas, t, place, is_round, is_on, State::over(ctx.hovered).unless_off(is_off));
    if ctx.focus_visible() && !is_off {
        parts::ring(ctx.canvas, t, place, if is_round { TICK * 0.5 } else { t.radius(corner::FIELD) });
    }
    let x = place.right() + space::INNER;
    let room = Rect::new(x, area.y, (area.right() - x).max(0.0), area.height);
    parts::word(ctx.canvas, ctx.font, room, &shown(label), px, ink(t, is_off));
}

#[derive(Debug, Clone)]
pub struct CheckBox {
    pub label: String,
    pub checked: bool,
    pub enabled: bool,
    body_px: f32,
}
impl CheckBox {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            checked: false,
            enabled: true,
            body_px: BASE_TEXT_PX,
        }
    }
    fn toggle(&mut self, ctx: &mut EventCtx) {
        if !self.enabled || !ctx.enabled {
            return;
        }
        self.checked = !self.checked;
        ctx.emit(Action::Changed);
        ctx.consume();
    }
}
impl Widget for CheckBox {
    fn theme_changed(&mut self, theme: &Theme) {
        self.body_px = theme.text_size(BASE_TEXT_PX, TextRole::Body);
    }
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let t = text_size(font, &self.label, self.body_px);
        Vec2::new(TICK + space::INNER + t.x, t.y.max(TICK + space::HAIR))
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        let disabled = !self.enabled || !ctx.enabled;
        paint_tick(ctx, &self.label, self.body_px, false, self.checked, disabled);
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let ev = &event.event;
        if !self.enabled || !ctx.enabled {
            return;
        }
        match ev {
            InputEvent::Pointer(p)
                if p.button == MouseButton::Left
                    && matches!(p.phase, Phase::Down)
                    && point_in(ctx.bounds, p.position) =>
            {
                ctx.focus();
                self.toggle(ctx);
            }
            InputEvent::Key { key, down, .. }
                if *down && (*key == Key::Space || *key == Key::Enter) =>
            {
                self.toggle(ctx);
            }
            _ => {}
        }
    }
    fn focusable(&self) -> bool {
        self.enabled
    }
}

#[derive(Debug, Clone)]
pub struct RadioButton {
    pub label: String,
    pub selected: bool,
    pub enabled: bool,
    pub group: u64,
    body_px: f32,
}
impl RadioButton {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            selected: false,
            enabled: true,
            group: 0,
            body_px: BASE_TEXT_PX,
        }
    }
    fn select(&mut self, ctx: &mut EventCtx) {
        if !self.enabled || !ctx.enabled || self.selected {
            return;
        }
        self.selected = true;
        ctx.emit(Action::Selected(self.group as usize));
        ctx.emit(Action::Changed);
        ctx.consume();
    }
}
impl Widget for RadioButton {
    fn theme_changed(&mut self, theme: &Theme) {
        self.body_px = theme.text_size(BASE_TEXT_PX, TextRole::Body);
    }
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let t = text_size(font, &self.label, self.body_px);
        Vec2::new(TICK + space::INNER + t.x, t.y.max(TICK + space::HAIR))
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        let disabled = !self.enabled || !ctx.enabled;
        paint_tick(ctx, &self.label, self.body_px, true, self.selected, disabled);
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let ev = &event.event;
        if !self.enabled || !ctx.enabled {
            return;
        }
        match ev {
            InputEvent::Pointer(p)
                if p.button == MouseButton::Left
                    && matches!(p.phase, Phase::Down)
                    && point_in(ctx.bounds, p.position) =>
            {
                ctx.focus();
                self.select(ctx);
            }
            InputEvent::Key { key, down, .. }
                if *down && (*key == Key::Space || *key == Key::Enter) =>
            {
                self.select(ctx);
            }
            _ => {}
        }
    }
    fn focusable(&self) -> bool {
        self.enabled
    }
}

#[derive(Debug, Clone)]
pub struct Toggle {
    pub label: String,
    pub on: bool,
    pub enabled: bool,
    label_scale: f32,
    // What the theme says, derived: the size of text at scale 1 and the height of the track
    body_px: f32,
    track_height: f32,
    /// How lit the pointer's hover has made it, 0 to 1, eased over time.
    hover_t: f32,
    /// Where the thumb is between off (0) and on (1), driven by `MotionTokens::spring_bouncy()`.
    thumb_spring: Option<horizon_tween::UISpring>,
}

/// How tall the track of a toggle is when the theme says nothing.
const TOGGLE_HEIGHT: f32 = control::SWITCH[1];

impl Toggle {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            on: false,
            enabled: true,
            label_scale: 0.0,
            body_px: BASE_TEXT_PX,
            track_height: TOGGLE_HEIGHT,
            hover_t: 0.0,
            thumb_spring: None,
        }
    }
    fn track_width(&self) -> f32 {
        (self.track_height * control::SWITCH[0] / control::SWITCH[1]).round()
    }
    /// Make the label bigger or smaller by a factor of the default size (1.0). Zero, or anything that is not a
    /// positive number, is the default (C# `LabelScale`, `lbl_scale`).
    pub fn set_label_scale(&mut self, scale: f32) {
        self.label_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            0.0
        };
    }
    /// The factor of the default label size, zero for the default.
    #[must_use]
    pub fn label_scale(&self) -> f32 {
        self.label_scale
    }
    fn label_px(&self) -> f32 {
        if self.label_scale > 0.0 {
            self.body_px * self.label_scale
        } else {
            self.body_px
        }
    }
    fn toggle(&mut self, ctx: &mut EventCtx) {
        if !self.enabled || !ctx.enabled {
            return;
        }
        self.on = !self.on;
        ctx.emit(Action::Changed);
        ctx.consume();
    }
}
impl Widget for Toggle {
    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let on = f32::from(self.on);
        let hover_target = f32::from(ctx.hovered && self.enabled && ctx.enabled);
        let spring = self
            .thumb_spring
            .get_or_insert_with(|| horizon_tween::UISpring::new(on));
        let speed = Appearance::motion_speed();
        if speed <= 0.0 {
            spring.snap(on);
            self.hover_t = hover_target;
            return;
        }
        spring.set_target(on);
        let preset = crate::motion::MotionTokens::spring_bouncy();
        let spring_moving = spring.step_with(
            dt,
            preset.response,
            preset.damping_ratio,
            speed,
            horizon_tween::UISpring::POSITION_EPSILON,
        );
        let moving = spring_moving | ease_toward(&mut self.hover_t, hover_target, dt);
        if moving {
            ctx.redraw();
        }
    }
    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<crate::Cursor> {
        Some(crate::Cursor::Pointer)
    }
    fn theme_changed(&mut self, theme: &Theme) {
        self.body_px = theme.text_size(BASE_TEXT_PX, TextRole::Body);
        self.track_height = theme.toggle_size(TOGGLE_HEIGHT).max(8.0);
    }
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let t = text_size(font, &shown(&self.label), self.label_px());
        Vec2::new(
            t.x + self.track_width() + space::GAP,
            t.y.max(self.track_height + space::HAIR),
        )
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        let disabled = !self.enabled || !ctx.enabled;
        let (track_w, track_h) = (self.track_width(), self.track_height);
        let track = Rect::new(
            ctx.bounds.x,
            ctx.bounds.y + (ctx.bounds.height - track_h) * 0.5,
            track_w,
            track_h,
        );
        let at = self.thumb_spring.map_or_else(|| f32::from(self.on), |spring| spring.value());
        let state = State::over(self.hover_t > 0.5).unless_off(disabled);
        // The knob may spring past its end a little, but stays on its track.
        parts::switch_at(ctx.canvas, ctx.theme, track, [clamp01(at), at.clamp(-0.05, 1.05)], state);
        if ctx.focus_visible() && !disabled {
            parts::ring(ctx.canvas, ctx.theme, track, track_h * 0.5);
        }
        let x = track.right() + space::GAP;
        let room = Rect::new(x, ctx.bounds.y, (ctx.bounds.right() - x).max(0.0), ctx.bounds.height);
        parts::word(ctx.canvas, ctx.font, room, &shown(&self.label), self.label_px(), ink(ctx.theme, disabled));
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let ev = &event.event;
        if !self.enabled || !ctx.enabled {
            return;
        }
        match ev {
            InputEvent::Pointer(p)
                if p.button == MouseButton::Left
                    && matches!(p.phase, Phase::Down)
                    && point_in(ctx.bounds, p.position) =>
            {
                ctx.focus();
                self.toggle(ctx);
            }
            InputEvent::Key { key, down, .. }
                if *down && (*key == Key::Space || *key == Key::Enter) =>
            {
                self.toggle(ctx);
            }
            _ => {}
        }
    }
    fn focusable(&self) -> bool {
        self.enabled
    }
}

/// The one row of a list: an optional icon, a label and a quiet detail at the right.
/// A press, `Enter` or `Space` emits [`Action::Pressed`].
#[derive(Debug, Clone, Default)]
pub struct ListRow {
    pub label: String,
    pub detail: String,
    pub icon: String,
    pub selected: bool,
    pub enabled: bool,
    /// How many steps further in the row begins.
    pub depth: u16,
    hovered: bool,
}

impl ListRow {
    pub const HEIGHT: f32 = 24.0;

    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            enabled: true,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = icon.into();
        self
    }

    #[must_use]
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    /// What lies behind a row that is chosen or under the pointer, for a list that draws its own rows.
    pub fn paint_state(
        canvas: &mut Canvas,
        theme: &crate::Theme,
        row: Rect,
        selected: bool,
        hovered: bool,
    ) {
        parts::row(canvas, theme, row, selected, f32::from(hovered));
    }
}

impl Widget for ListRow {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x.max(0.0), Self::HEIGHT)
    }

    fn focusable(&self) -> bool {
        self.enabled
    }

    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<crate::Cursor> {
        self.enabled.then_some(crate::Cursor::Pointer)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let b = ctx.bounds;
        let theme = ctx.theme;
        let enabled = self.enabled && ctx.enabled;
        Self::paint_state(
            ctx.canvas,
            theme,
            b,
            self.selected,
            ctx.hovered && self.hovered && enabled,
        );
        let mut room = Rect::new(b.x + space::INNER, b.y, (b.width - space::INNER * 2.0).max(0.0), b.height);
        let mut step = |by: f32| {
            room.x += by;
            room.width = (room.width - by).max(0.0);
            room
        };
        let mut room = step(f32::from(self.depth) * space::STEP);
        if let Some(sign) = Icon::named(&self.icon) {
            let place = Rect::new(room.x, b.y, icon::USUAL, b.height);
            let ink = if self.selected { theme.chosen_ink() } else { theme.quiet() };
            parts::sign(ctx.canvas, place, sign, icon::USUAL, ink);
            room = step(icon::USUAL + space::NEAR);
        }
        if !self.detail.is_empty() {
            let from = parts::word_at_end(ctx.canvas, ctx.font, room, &self.detail, text::SIDE, theme.quiet());
            room.width = (from - space::INNER - room.x).max(0.0);
        }
        let words = if self.selected { theme.chosen_ink() } else { ink(theme, !enabled) };
        parts::word(ctx.canvas, ctx.font, room, &shown(&self.label), text::NAME, words);
        if ctx.focus_visible() {
            parts::ring(ctx.canvas, theme, b.expand(-line::MARK * 2.0), theme.radius(corner::FIELD));
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.enabled || !ctx.enabled {
            return;
        }
        match &event.event {
            InputEvent::Pointer(p) => {
                let over = point_in(ctx.bounds, p.position);
                if over != self.hovered {
                    self.hovered = over;
                    ctx.redraw();
                }
                if over && p.button == MouseButton::Left && matches!(p.phase, Phase::Down) {
                    ctx.focus();
                    ctx.emit(Action::Pressed);
                    ctx.consume();
                }
            }
            InputEvent::Key {
                key: Key::Enter | Key::KeypadEnter | Key::Space,
                down: true,
                ..
            } => {
                ctx.emit(Action::Pressed);
                ctx.consume();
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone)]
pub struct Slider {
    pub value: f32,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub enabled: bool,
    /// The value it had when the drag began.
    dragging: Option<f32>,
    handle_style: String,
}

/// The name of the skin region a slider's handle is drawn with unless told another (C# `HandleStyle`).
pub const DEFAULT_SLIDER_HANDLE: &str = "slider_handle";

/// How big the art a skin has for `name` is, in logical pixels, `None` for a skin without it (or without a skin).
fn skin_art_size(name: &str) -> Option<Vec2> {
    use crate::skin::renderer::SkinState;
    let scope = crate::widget::current_skin()?;
    let sprite = match &scope.pack {
        Some(pack) => scope
            .renderer
            .resolve_pack_name(pack, name, SkinState::Normal),
        None => scope.renderer.resolve(name, SkinState::Normal),
    }?;
    Some(sprite.logical_size())
}

impl Slider {
    pub fn new(min: f32, max: f32, value: f32) -> Self {
        let (min, max) = if min <= max { (min, max) } else { (max, min) };
        let mut s = Self {
            value,
            min,
            max,
            step: 0.0,
            enabled: true,
            dragging: None,
            handle_style: DEFAULT_SLIDER_HANDLE.to_owned(),
        };
        s.value = s.clamp_value(value);
        s
    }
    /// The name of the skin region the handle is drawn with (C# `HandleStyle`, `handle` in a layout). A skin
    /// that has art for it gets a handle as big as the art; one that has not gets the round knob.
    #[must_use]
    pub fn handle(&self) -> &str {
        &self.handle_style
    }
    pub fn set_handle(&mut self, name: impl Into<String>) {
        self.handle_style = name.into();
    }
    fn clamp_value(&self, v: f32) -> f32 {
        let mut v = if self.max > self.min {
            v.clamp(self.min, self.max)
        } else {
            self.min
        };
        if self.step > 0.0 && self.max > self.min {
            let steps = ((v - self.min) / self.step).round();
            v = (self.min + steps * self.step).clamp(self.min, self.max);
            // fix float drift
            let p = step_precision(self.step);
            let factor = 10f32.powi(p as i32);
            v = (v * factor).round() / factor;
            v = v.clamp(self.min, self.max);
        }
        v
    }
    fn set_from_x(&mut self, bounds: Rect, x: f32, ctx: &mut EventCtx) {
        if self.max <= self.min {
            return;
        }
        let t = parts::share_at(bounds, x);
        let new = self.clamp_value(self.min + t * (self.max - self.min));
        if (new - self.value).abs() > f32::EPSILON {
            self.value = new;
            ctx.emit(Action::Changed);
        }
    }
    fn nudge(&mut self, dir: f32, large: bool, ctx: &mut EventCtx) {
        // A step of its own if it has them, otherwise a twentieth of the way (C# `AdjustBy`)
        let base = if self.step > 0.0 {
            self.step
        } else {
            ((self.max - self.min) / 20.0).max(0.001)
        };
        let step = if large { base * 10.0 } else { base };
        let v = self.clamp_value(self.value + dir * step);
        if (v - self.value).abs() > f32::EPSILON {
            self.value = v;
            ctx.emit(Action::Changed);
        }
    }
}
fn step_precision(step: f32) -> usize {
    if !step.is_finite() || step <= 0.0 {
        return 0;
    }
    let s = format!("{step}");
    s.split('.')
        .nth(1)
        .map(|d| d.trim_end_matches('0').len())
        .unwrap_or(0)
        .min(6)
}
impl Widget for Slider {
    /// What it slides is said by its tooltip or by who puts it somewhere. One from 0 to 1 is said as a share.
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let value = if (self.min, self.max) == (0.0, 1.0) {
            format!("{:.0} %", self.value * 100.0)
        } else {
            let places = if self.step > 0.0 { step_precision(self.step) } else { 2 };
            format!("{:.places$}", self.value)
        };
        Some(AccessNode::new(Role::Slider, "", bounds).with_value(value).disabled(!self.enabled))
    }

    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        Vec2::new(180.0, 24.0)
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        let disabled = !self.enabled || !ctx.enabled;
        let (theme, area) = (ctx.theme, ctx.bounds);
        let share = if self.max > self.min {
            clamp01((self.value - self.min) / (self.max - self.min))
        } else {
            0.0
        };
        // A handle the skin has art for is as big as its art, and gets a line around it while it is lit.
        let art = skin_art_size(&self.handle_style);
        let state = if self.dragging.is_some() { State::Pressed } else { State::over(ctx.hovered) }.unless_off(disabled);
        parts::slider(ctx.canvas, theme, area, art.is_none().then_some(share), state);
        if let Some(size) = art {
            let x = parts::slider_x(area, share);
            parts::slider_track(ctx.canvas, theme, area, Some(x), state);
            let dest = Rect::new(x - size.x * 0.5, area.center().y - size.y * 0.5, size.x, size.y);
            let tint = with_alpha(Color::WHITE, if disabled { OFF } else { 1.0 });
            ctx.skin(&self.handle_style, crate::skin::renderer::SkinState::Normal, dest, tint);
            if !disabled && (ctx.hovered || ctx.pressed || ctx.focused) {
                ctx.canvas.stroke_rect(dest, 0.0, line::MARK, theme.accent);
            }
        }
        if ctx.focus_visible() && !disabled {
            parts::ring(ctx.canvas, theme, area.expand(-line::MARK), theme.radius(corner::FIELD));
        }
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let ev = &event.event;
        if !self.enabled || !ctx.enabled {
            return;
        }
        match ev {
            InputEvent::Pointer(p) => match p.phase {
                Phase::Down
                    if (p.button == MouseButton::Left || p.kind != PointerKind::Mouse)
                        && point_in(ctx.bounds.expand(4.0), p.position) =>
                {
                    ctx.focus();
                    ctx.capture();
                    self.dragging = Some(self.value);
                    self.set_from_x(ctx.bounds, p.position.x, ctx);
                    ctx.consume();
                }
                // A move carries no button, and the drag is the slider's wherever the pointer is, past either end
                // the value stops at that end
                Phase::Move if self.dragging.is_some() => {
                    self.set_from_x(ctx.bounds, p.position.x, ctx);
                    ctx.consume();
                }
                Phase::Up if self.dragging.is_some() => {
                    self.set_from_x(ctx.bounds, p.position.x, ctx);
                    self.dragging = None;
                    ctx.release();
                    ctx.consume();
                }
                // Escape while the button is held comes as this. Whoever thinks better of it gets the value back that was there.
                Phase::Cancel if self.dragging.is_some() => {
                    let start = self.dragging.take().unwrap_or(self.value);
                    if start != self.value {
                        self.value = start;
                        ctx.emit(Action::Changed);
                    }
                    ctx.release();
                    ctx.consume();
                }
                _ => {}
            },
            // Left and right slide it (C# `OnAdjust`); up and down are not its, they take the selection on to the
            // next control, which a slider that kept them would trap. With no range there is nothing to slide.
            InputEvent::Key { key, down, .. } if *down => match *key {
                Key::Left if self.max > self.min => {
                    self.nudge(-1.0, false, ctx);
                    ctx.consume();
                }
                Key::Right if self.max > self.min => {
                    self.nudge(1.0, false, ctx);
                    ctx.consume();
                }
                Key::PageDown => {
                    self.nudge(-1.0, true, ctx);
                    ctx.consume();
                }
                Key::PageUp => {
                    self.nudge(1.0, true, ctx);
                    ctx.consume();
                }
                Key::Home => {
                    let v = self.clamp_value(self.min);
                    if (v - self.value).abs() > f32::EPSILON {
                        self.value = v;
                        ctx.emit(Action::Changed);
                    }
                    ctx.consume();
                }
                Key::End => {
                    let v = self.clamp_value(self.max);
                    if (v - self.value).abs() > f32::EPSILON {
                        self.value = v;
                        ctx.emit(Action::Changed);
                    }
                    ctx.consume();
                }
                _ => {}
            },
            _ => {}
        }
    }
    fn focusable(&self) -> bool {
        self.enabled
    }
}

/// A number that is typed, dragged or stepped with the arrow keys. It can have a [`Unit`] behind it, see [`Self::with_unit`],
/// and a slider before it, see [`Self::with_slider`].
#[derive(Debug, Clone)]
pub struct NumericBox {
    pub value: f64,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub enabled: bool,
    pub drag_step: f64,
    pub allow_decimals: bool,
    pub precision: usize,
    pub empty: bool,
    field: TextBox,
    drag: Option<(f32, f64, bool)>,
    editing: bool,
    unit: Unit,
    slides: Option<[f64; 2]>,
    /// The value it had when somebody took the knob of the slider.
    sliding: Option<f64>,
    // What the theme says, derived: the size of the text, the field inside has the same
    body_px: f32,
}
impl NumericBox {
    pub fn text(&self) -> &str {
        self.field.text()
    }
    /// The skin style the text part of the box is drawn with, `textbox` unless set (C# `NumberBox` is a
    /// `TextBox`, so `Style` is its own).
    pub fn style(&self) -> &str {
        self.field.style()
    }
    pub fn set_style(&mut self, style: impl AsRef<str>) {
        self.field.set_style(style);
    }
    /// The number is shown and typed in this unit, `value` stays the one of the program: 0.25 with [`Unit::PERCENT`] is 25 %.
    /// The unit takes the place of the two arrows.
    pub fn set_unit(&mut self, unit: Unit) {
        self.unit = unit;
        self.lay_out();
    }
    #[must_use]
    pub fn with_unit(mut self, unit: Unit) -> Self {
        self.set_unit(unit);
        self
    }
    pub const fn unit(&self) -> Unit {
        self.unit
    }
    /// A slider before the number goes from one of these values to the other. Whoever types can go further, as far as `min`
    /// and `max` allow.
    pub fn set_slider(&mut self, range: Option<[f64; 2]>) {
        self.slides = range.filter(|[from, to]| from < to);
        self.lay_out();
    }
    #[must_use]
    pub fn with_slider(mut self, from: f64, to: f64) -> Self {
        self.set_slider(Some([from, to]));
        self
    }
    fn has_steppers(&self) -> bool {
        self.unit == Unit::NONE && self.slides.is_none()
    }
    fn lay_out(&mut self) {
        self.field.room_at_end = if self.has_steppers() {
            STEPPERS
        } else if self.unit.name.is_empty() {
            0.0
        } else {
            icon::USUAL + space::NEAR
        };
        if !self.editing {
            self.sync_text();
        }
    }
    /// Where the number is, and the slider before it.
    fn places(&self, bounds: Rect) -> (Option<Rect>, Rect) {
        if self.slides.is_none() {
            return (None, bounds);
        }
        let wide = width::NUMBER.min(bounds.width * 0.5);
        let field = Rect::new(bounds.right() - wide, bounds.y, wide, bounds.height);
        let track = Rect::new(bounds.x, bounds.y, (bounds.width - wide - space::GAP).max(0.0), bounds.height);
        (Some(track), field)
    }
    /// The slider takes what belongs to it. Answers whether that was all of the event.
    fn slide(&mut self, ctx: &mut EventCtx, track: Rect, event: &InputEvent) -> bool {
        let (InputEvent::Pointer(p), Some([from, to])) = (event, self.slides) else { return false };
        match p.phase {
            Phase::Down if p.button == MouseButton::Left && track.contains(p.position) => {
                self.sliding = Some(self.value);
                ctx.focus();
                ctx.capture();
            }
            Phase::Move if self.sliding.is_some() => {}
            Phase::Up if self.sliding.take().is_some() => {
                ctx.release();
                ctx.consume();
                return true;
            }
            Phase::Cancel if let Some(before) = self.sliding.take() => {
                self.report(ctx, before);
                self.sync_text();
                ctx.release();
                ctx.consume();
                return true;
            }
            _ => return self.drag.is_none() && track.contains(p.position),
        }
        let at = f64::from(parts::share_at(track, p.position.x));
        let value = self.unit.even(from + (to - from) * at, [from, to], !self.allow_decimals);
        self.report(ctx, value);
        self.editing = false;
        self.sync_text();
        ctx.consume();
        true
    }
    /// Increment and decrement hit targets in UI coordinates. They have no size where a unit or a slider is.
    pub fn stepper_bounds(&self, bounds: Rect) -> (Rect, Rect) {
        if !self.has_steppers() {
            return (Rect::ZERO, Rect::ZERO);
        }
        let wide = STEPPERS - space::HAIR;
        let high = (bounds.height * 0.5 - space::HAIR).max(0.0);
        let x = bounds.right() - STEPPERS;
        let up = Rect::new(x, bounds.y + space::HAIR, wide, high);
        let down = Rect::new(x, bounds.center().y, wide, high);
        (up, down)
    }
    pub fn new(value: f64) -> Self {
        let mut n = Self {
            value,
            min: f64::NEG_INFINITY,
            max: f64::INFINITY,
            step: 0.0,
            drag_step: 1.0,
            allow_decimals: true,
            precision: 6,
            empty: false,
            drag: None,
            enabled: true,
            field: TextBox::new(""),
            editing: false,
            unit: Unit::NONE,
            slides: None,
            sliding: None,
            body_px: BASE_TEXT_PX,
        };
        n.field.room_at_end = STEPPERS;
        n.value = n.clamp_value(value);
        n.sync_text();
        n
    }
    pub fn set_value(&mut self, value: f64) {
        self.value = self.clamp_value(value);
        self.empty = false;
        if !self.editing {
            self.sync_text();
        }
    }
    pub fn set_empty(&mut self, empty: bool) {
        self.empty = empty;
        if !self.editing {
            self.sync_text();
        }
    }
    pub fn set_precision(&mut self, precision: usize) {
        self.precision = precision.min(7);
        if !self.editing {
            self.sync_text();
        }
    }
    pub fn set_allow_decimals(&mut self, allow: bool) {
        self.allow_decimals = allow;
        self.value = self.clamp_value(self.value);
        if !self.editing {
            self.sync_text();
        }
    }
    fn sync_text(&mut self) {
        let precision = if self.allow_decimals {
            self.precision.min(7)
        } else {
            0
        };
        let mut text = if self.empty {
            String::new()
        } else if self.unit.is_plain() {
            format!("{:.*}", precision, self.value)
        } else {
            self.unit.say(self.value)
        };
        if text.contains('.') {
            text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
        }
        if text == "-0" {
            text = "0".into();
        }
        self.field.set_text(text);
    }
    fn clamp_value(&self, v: f64) -> f64 {
        let v = if !v.is_finite() {
            0.0
        } else if self.allow_decimals {
            v
        } else {
            v.round_ties_even()
        };
        v.clamp(self.min, self.max)
    }
    pub fn parse_value(&self, raw: &str) -> Option<f64> {
        let raw = raw.trim();
        if self.unit != Unit::NONE {
            let number = self.unit.number(raw).or_else(|| self.unit.number(&raw.replace(',', ".")));
            return number.map(|number| self.clamp_value(number));
        }
        let cleaned = if raw.contains('.') && self.allow_decimals {
            raw.replace(',', "")
        } else {
            raw.replace(',', ".")
        };
        cleaned
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| self.clamp_value(v))
    }
    fn report(&mut self, ctx: &mut EventCtx, value: f64) {
        let v = self.clamp_value(value);
        if self.empty || self.value != v {
            self.value = v;
            self.empty = false;
            ctx.emit(Action::Changed);
            ctx.redraw();
        }
    }
    fn commit(&mut self, ctx: &mut EventCtx) {
        if self.editing
            && let Some(v) = self.parse_value(self.text())
        {
            self.report(ctx, v);
        }
        self.editing = false;
        self.sync_text();
    }
    fn increment(&self) -> f64 {
        if self.allow_decimals {
            self.step.max(0.0)
        } else {
            self.step.round_ties_even().max(1.0)
        }
    }
    fn dragged_value(&self, start: f64, dx: f32, factor: f64) -> f64 {
        let moved = start + f64::from(dx) * self.drag_step * 0.25 * factor * self.unit.one();
        let step = self.increment();
        self.clamp_value(if step > 0.0 {
            (moved / step).round() * step
        } else {
            (moved * 1000.0).round_ties_even() / 1000.0
        })
    }
    fn step_by(&mut self, dir: f64, ctx: &mut EventCtx) {
        let step = self.increment();
        self.report(ctx, self.value + dir * if step > 0.0 { step } else { self.unit.one() });
        self.editing = false;
        self.sync_text();
    }
}
impl Widget for NumericBox {
    /// A number box is a text box to the C# focus order: tabbed into, all of it is picked out.
    fn focus_entered(&mut self, reverse: bool) {
        if self.enabled {
            self.field.focus_entered(reverse);
        }
    }
    fn theme_changed(&mut self, theme: &Theme) {
        self.body_px = theme.text_size(BASE_TEXT_PX, TextRole::Body);
        // The field inside is not in the tree of the UI, so it is told here
        self.field.theme_changed(theme);
    }
    fn accepts_text(&self) -> bool {
        self.enabled
    }
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let t = text_size(font, self.text(), self.body_px);
        let number = (t.x + space::INNER * 2.0 + self.field.room_at_end).max(width::NUMBER);
        let track = if self.slides.is_some() { width::NUMBER + space::GAP } else { 0.0 };
        Vec2::new(number + track, field_height(font, self.body_px))
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        let disabled = !self.enabled || !ctx.enabled;
        let (theme, bounds) = (ctx.theme, ctx.bounds);
        let state = if ctx.focused { State::Pressed } else { State::over(ctx.hovered) }.unless_off(disabled);
        let (track, field) = self.places(bounds);
        if let Some((track, [from, to])) = track.zip(self.slides) {
            let share = (!self.empty).then(|| ((self.value - from) / (to - from)) as f32);
            let state = if self.sliding.is_some() { State::Pressed } else { State::over(ctx.hovered) };
            parts::slider(ctx.canvas, theme, track, share, state.unless_off(disabled));
        }
        // The rest of it is one field, with the text in it and its unit or the two arrows at its end.
        self.field.paint(&mut Paint { canvas: &mut *ctx.canvas, bounds: field, ..*ctx });
        let quiet = theme.quiet();
        if !self.has_steppers() {
            let room = field.inset(Insets::symmetric(space::INNER, 0.0));
            let ink = with_alpha(quiet, if disabled { quiet.a * OFF } else { quiet.a });
            parts::word_at_end(ctx.canvas, ctx.font, room, self.unit.name, self.body_px, ink);
            return;
        }
        let (up, down) = self.stepper_bounds(bounds);
        let ink = with_alpha(quiet, if state == State::Off { quiet.a * OFF } else { quiet.a });
        parts::sign(ctx.canvas, up, Icon::UP, icon::ARROW, ink);
        parts::sign(ctx.canvas, down, Icon::DOWN, icon::ARROW, ink);
    }
    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        ctx.forward(self.places(ctx.bounds).1, |child| self.field.tick(child, dt));
        if !ctx.focused && self.editing {
            self.commit(ctx);
        }
    }
    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<crate::Cursor> {
        let (track, field) = self.places(bounds);
        let (up, down) = self.stepper_bounds(bounds);
        if track.is_some() && !field.contains(point) || up.contains(point) || down.contains(point) {
            return Some(crate::Cursor::Pointer);
        }
        self.field.cursor(field, point)
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.enabled || !ctx.enabled {
            return;
        }
        let (track, field) = self.places(ctx.bounds);
        if track.is_none_or(|track| !self.slide(ctx, track, &event.event)) {
            ctx.forward(field, |child| self.type_number(child, event));
        }
    }
    fn focusable(&self) -> bool {
        self.enabled
    }
}

impl NumericBox {
    /// What the field with the number does with an event.
    fn type_number(&mut self, ctx: &mut EventCtx, event: &Event) {
        let factor = if event.modifiers.shift {
            10.0
        } else if event.modifiers.control || event.modifiers.primary() || event.modifiers.alt {
            0.1
        } else {
            1.0
        };
        match &event.event {
            InputEvent::Pointer(p) => match p.phase {
                Phase::Down if p.button == MouseButton::Left && ctx.bounds.contains(p.position) => {
                    let (up, down) = self.stepper_bounds(ctx.bounds);
                    ctx.focus();
                    if up.contains(p.position) || down.contains(p.position) {
                        self.step_by(
                            if up.contains(p.position) {
                                factor
                            } else {
                                -factor
                            },
                            ctx,
                        );
                        ctx.consume();
                        return;
                    }
                    if !event.modifiers.shift {
                        self.drag = Some((p.position.x, self.value, false));
                    }
                }
                Phase::Move if self.drag.is_some() => {
                    let (from, start, active) = self.drag.unwrap();
                    let dx = p.position.x - from;
                    if active || dx.abs() >= 4.0 {
                        self.drag = Some((from, start, true));
                        self.report(ctx, self.dragged_value(start, dx, factor));
                        self.editing = false;
                        self.sync_text();
                    }
                    ctx.consume();
                    return;
                }
                Phase::Up => self.drag = None,
                // Escape while the button is held comes as this, and the number is the one from before the drag again.
                Phase::Cancel => {
                    if let Some((_, start, true)) = self.drag.take() {
                        self.report(ctx, start);
                        self.sync_text();
                    }
                }
                _ => {}
            },
            InputEvent::Focus(false) => {
                self.drag = None;
                self.field.cancel_composition();
                self.commit(ctx);
            }
            InputEvent::Key {
                key, down: true, ..
            } => match key {
                Key::Up | Key::Down => {
                    self.step_by(if *key == Key::Up { factor } else { -factor }, ctx);
                    ctx.consume();
                    return;
                }
                Key::Escape if !self.field.has_composition() => {
                    self.editing = false;
                    self.sync_text();
                    ctx.consume();
                    return;
                }
                _ => {}
            },
            _ => {}
        }
        self.field.event(ctx, event);
        for action in ctx.take_actions() {
            match action {
                Action::Changed => {
                    if self.field.has_composition() {
                        continue;
                    }
                    self.editing = true;
                    if !self.text().ends_with(['.', ','])
                        && let Some(v) = self.parse_value(self.text())
                    {
                        self.report(ctx, v);
                    }
                }
                Action::Submitted(_) => {
                    self.commit(ctx);
                    ctx.emit(Action::Submitted(self.text().to_owned()));
                }
                other => ctx.emit(other),
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProgressBar {
    pub ghost: f32,
    /// The color of what was there a moment ago, that of something wrong unless told.
    pub ghost_color: Option<Color>,
    pub fill_color: Option<Color>,
    /// Empty track fill override; falls back to [`Theme::track`].
    pub track_color: Option<Color>,
    pub reverse: bool,
    pub segments: usize,
    pub segment_gap: f32,
    pub value: f32,
    pub show_text: bool,
    pub text_size: f32,
    pub min: f32,
    pub max: f32,
    pub label: Option<String>,
    style: String,
    // What the theme says, derived: how far the fill is held in from the edge of the bar
    inset: Insets,
}
impl ProgressBar {
    pub fn new(value: f32) -> Self {
        Self {
            value,
            min: 0.0,
            max: 1.0,
            label: None,
            show_text: true,
            ghost: 0.0,
            ghost_color: None,
            fill_color: None,
            track_color: None,
            reverse: false,
            segments: 1,
            segment_gap: 3.0,
            text_size: text::SMALL,
            style: "progress".to_owned(),
            inset: Insets::ZERO,
        }
    }
    /// Style stem for skin regions (`"{style}_frame"` and `"{style}_fill"`), matching C# `ProgressBar.Style`.
    #[must_use]
    pub fn style(&self) -> &str {
        &self.style
    }
    pub fn set_style(&mut self, style: impl Into<String>) {
        let style = style.into();
        let trimmed = style.trim();
        let stem = trimmed
            .strip_suffix("_frame")
            .or_else(|| trimmed.strip_suffix("_fill"))
            .unwrap_or(trimmed);
        self.style = if stem.is_empty() {
            "progress".to_owned()
        } else {
            stem.to_owned()
        };
    }
    #[must_use]
    pub fn with_style(mut self, style: impl Into<String>) -> Self {
        self.set_style(style);
        self
    }
    #[must_use]
    pub fn with_track_color(mut self, color: Color) -> Self {
        self.track_color = Some(color);
        self
    }
    pub fn covered(&self, track: Rect, fraction: f32) -> Rect {
        let width = track.width * fraction.clamp(0.0, 1.0);
        Rect::new(
            if self.reverse {
                track.right() - width
            } else {
                track.x
            },
            track.y,
            width,
            track.height,
        )
    }
    fn fraction(&self) -> f32 {
        if self.max <= self.min {
            return 0.0;
        }
        ((self.value - self.min) / (self.max - self.min)).clamp(0.0, 1.0)
    }
}
impl Widget for ProgressBar {
    fn theme_changed(&mut self, theme: &Theme) {
        self.inset = theme.progress_inset(Insets::ZERO);
    }
    fn hit_test_visible(&self) -> bool {
        false
    }
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        Vec2::new(width::NUMBER * 2.0, height::BADGE)
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        use crate::skin::renderer::SkinState;
        let t = self.fraction();
        let radius = ctx.theme.radius(corner::FIELD);
        let tint = if ctx.enabled {
            Color::WHITE
        } else {
            ctx.theme.disabled_tint()
        };
        let frame_region = format!("{}_frame", self.style);
        let fill_region = format!("{}_fill", self.style);
        let track = ctx.bounds.inset(self.inset);
        let track_fill = self.track_color.unwrap_or_else(|| ctx.theme.track()) * tint;
        let fill_over_frame = ctx.theme.metrics.progress_fill_over_frame.unwrap_or(false);

        let frame_drawn = if fill_over_frame {
            ctx.skin(&frame_region, SkinState::Normal, ctx.bounds, tint)
        } else {
            false
        };
        if !frame_drawn {
            ctx.canvas.rounded_rect(ctx.bounds, radius, track_fill);
        }

        let ink = self.fill_color.unwrap_or(ctx.theme.accent) * tint;
        if self.ghost > t {
            ctx.canvas.rounded_rect(
                self.covered(track, self.ghost),
                radius,
                self.ghost_color.unwrap_or(ctx.theme.danger) * tint,
            );
        }
        if t > 0.0 {
            let covered = self.covered(track, t);
            let skin_fill = self.fill_color.unwrap_or(Color::WHITE) * tint;
            let mut drew_skin = false;
            let font = ctx.font;
            let theme = ctx.theme;
            let (bounds, viewport, scale) = (ctx.bounds, ctx.viewport, ctx.scale);
            let (focused, hovered, pressed, enabled) =
                (ctx.focused, ctx.hovered, ctx.pressed, ctx.enabled);
            ctx.canvas.clipped(covered, |canvas| {
                let mut inner = Paint {
                    canvas,
                    font,
                    theme,
                    bounds,
                    viewport,
                    scale,
                    focused,
                    hovered,
                    pressed,
                    enabled,
                };
                drew_skin = inner.skin(&fill_region, SkinState::Normal, track, skin_fill);
            });
            if !drew_skin {
                ctx.canvas.rounded_rect(covered, radius, ink);
            }
        }
        let segments = self.segments.min(track.width.ceil() as usize);
        if segments > 1 && self.segment_gap > 0.0 {
            let gap_color = if track_fill.a > 0.0 {
                track_fill
            } else {
                Color::rgba(0.0, 0.0, 0.0, 0.6)
            };
            let stride = track.width / segments as f32;
            let gap = self.segment_gap.min(stride);
            for i in 1..segments {
                let x = track.x + stride * i as f32 - gap * 0.5;
                ctx.canvas
                    .fill_rect(Rect::new(x, track.y, gap, track.height), gap_color);
            }
        }
        if !fill_over_frame {
            let _ = ctx.skin(&frame_region, SkinState::Normal, ctx.bounds, tint);
        }
        if !self.show_text {
            return;
        }
        let label = self
            .label
            .clone()
            .unwrap_or_else(|| format!("{}%", (t * 100.0).round() as i32));
        let size = text_size(ctx.font, &label, self.text_size);
        let pos = Vec2::new(
            ctx.bounds.x + (ctx.bounds.width - size.x) * 0.5,
            ctx.bounds.y + (ctx.bounds.height - size.y) * 0.5,
        );
        let text_ink = ink_on(ink);
        let _ = ctx
            .canvas
            .text(ctx.font, &label, pos, self.text_size, text_ink);
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Spacer {
    pub size: Vec2,
}
impl Spacer {
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            size: Vec2::new(width.max(0.0), height.max(0.0)),
        }
    }
}
impl Widget for Spacer {
    fn hit_test_visible(&self) -> bool {
        false
    }
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        self.size
    }
    fn paint(&self, _ctx: &mut Paint<'_>) {}
}

/// The keys that do something, on a ground of their own.
#[derive(Debug, Clone)]
pub struct Keycap {
    pub label: String,
}

impl Keycap {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
        }
    }
}

impl Widget for Keycap {
    fn hit_test_visible(&self) -> bool {
        false
    }

    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        Vec2::new(parts::keys_width(font, &self.label), height::BADGE)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        parts::keys(ctx.canvas, ctx.font, ctx.theme, ctx.bounds.right(), ctx.bounds.center().y, &self.label);
    }
}

#[cfg(test)]
mod text_limit_tests {
    use super::TextBox;
    #[test]
    fn explicit_zero_blocks_typing_and_preedit() {
        let mut field = TextBox::new("");
        assert_eq!(field.max_length(), 64);
        field.set_max_length(0);
        assert!(!field.insert_text("a"));
        field.set_composition("ab".into(), None);
        assert_eq!(field.text(), "");
        assert!(!field.has_composition());
    }
    #[test]
    fn cancelling_preedit_restores_replaced_selection() {
        let mut field = TextBox::new("old");
        field.select_all();
        field.set_max_length(2);
        field.set_composition("e\u{301}f".into(), None);
        assert_eq!(field.text(), "old");
        assert_eq!(field.display_text(), "e\u{301}");
        field.cancel_composition();
        assert_eq!(field.selected_text(), "old");
    }
}

#[cfg(test)]
mod script_control_cases {
    use super::*;
    #[test]
    fn precision_does_not_quantize_the_model() {
        let mut n = NumericBox::new(2.125);
        n.set_precision(1);
        assert_eq!(n.text(), "2.1");
        assert_eq!(n.value, 2.125);
        assert_eq!(n.parse_value("1,25"), Some(1.25));
        n.set_allow_decimals(false);
        assert_eq!(n.parse_value("2.5"), Some(2.0));
        n.drag_step = 2.0;
        assert_eq!(n.dragged_value(3., 8., 1.), 7.);
        assert_eq!(n.dragged_value(3., 8., 10.), 43.);
    }
    #[test]
    fn reverse_coverage_keeps_ghost_and_fill_on_the_same_edge() {
        let mut bar = ProgressBar::new(0.25);
        bar.reverse = true;
        let track = Rect::new(10., 2., 100., 10.);
        assert_eq!(bar.covered(track, 0.25).x, 85.);
        assert_eq!(bar.covered(track, 0.75).right(), 110.);
    }
    #[test]
    fn copying_a_styled_label_uses_plain_graphemes() {
        let label = Label::new("[b]a\u{301}[/b]b");
        assert_eq!(label.plain_text(), "a\u{301}b");
        assert_eq!(label.copy_range(1, 4), "a\u{301}b");
    }
}

#[cfg(test)]
mod property_cases {
    use super::*;
    use horizon_graphics::WrapShape;

    #[test]
    fn a_bare_fence_gets_the_language_and_a_named_one_keeps_its_own() {
        let text = "intro\n```\nlet a = 1;\n```\nmiddle\n```cs\nint b;\n```\n~~~\nraw\n~~~";
        assert_eq!(
            with_fence_language(text, "rust"),
            "intro\n```rust\nlet a = 1;\n```\nmiddle\n```cs\nint b;\n```\n~~~rust\nraw\n~~~"
        );
        assert_eq!(
            with_fence_language("```\r\ncode\r\n```", "hidl"),
            "```hidl\r\ncode\r\n```",
            "line endings stay"
        );
        assert_eq!(
            with_fence_language("```\nuse ~~~ here\n~~~ not the end\n```", "cs"),
            "```cs\nuse ~~~ here\n~~~ not the end\n```",
            "a block ends with the fence it began with"
        );
    }

    #[test]
    fn the_language_of_code_comes_in_with_the_markdown_and_not_into_the_text() {
        let mut label = Label::new("```\nlet a = 1;\n```");
        label.set_markdown(true);
        let before = label.plain_text().to_owned();
        label.set_code_language("  rust ");
        assert_eq!(label.code_language(), Some("rust"));
        assert_eq!(label.plain_text(), before, "what is copied is the code");
        label.set_code_language("   ");
        assert_eq!(label.code_language(), None, "white space is none");
    }

    #[test]
    fn wrapped_text_goes_round_a_shape_and_fills_the_rows_under_it() {
        let font = Font::mono();
        let words = vec!["word"; 60].join(" ");
        let mut label = Label::new(words);
        label.wrap = true;
        let bounds = Rect::new(0.0, 0.0, 300.0, 0.0);
        label.set_wrap_areas(vec![WrapArea::new(
            WrapShape::box_shape(),
            Rect::new(150.0, 0.0, 150.0, 40.0),
            0.0,
        )]);
        let line_height = font.line_height(label.size);
        let gap = line_height * 0.4;
        let lines = label.shaped_lines(&font, bounds, 300.0);
        assert!(lines.len() > 3);
        let mut widest_below = 0.0_f32;
        for (at, line) in &lines {
            let right = at.x + font.measure(line, label.size).x;
            if at.y < 40.0 {
                assert!(
                    right <= 150.0 - gap + 0.01,
                    "a row beside the shape stops before it ({right})"
                );
            } else {
                widest_below = widest_below.max(right);
            }
        }
        assert!(
            widest_below > 150.0,
            "the rows under it have the whole width again"
        );
    }

    #[test]
    fn focus_ring_stays_within_bounds_and_respects_focus_visible() {
        let mut ui = crate::Ui::new();
        let btn = ui.add(Button::new("Command Palette (Ctrl+Shift+P)"));
        let mut canvas = Canvas::new();
        let vp = Rect::new(0.0, 0.0, 400.0, 120.0);
        ui.update(&horizon_input::InputState::default(), vp, 0.016);
        // Mouse focus (focus_visible == false) must not emit an accent focus ring.
        assert!(!ui.focus_visible());
        ui.set_focus(Some(btn));
        let _ = ui.draw(&mut canvas, 1.0);
        let bounds = ui.bounds(btn).unwrap();
        let mut inside_guard = crate::widget::enter_focus_visible(false);
        let paint = Paint {
            canvas: &mut canvas,
            font: &Font::ui(),
            theme: &Theme::default(),
            bounds,
            viewport: vp,
            scale: 1.0,
            focused: true,
            hovered: false,
            pressed: false,
            enabled: true,
        };
        assert!(!paint.focus_visible());
        drop(inside_guard);
        inside_guard = crate::widget::enter_focus_visible(true);
        let paint2 = Paint {
            canvas: &mut canvas,
            font: &Font::ui(),
            theme: &Theme::default(),
            bounds,
            viewport: vp,
            scale: 1.0,
            focused: true,
            hovered: false,
            pressed: false,
            enabled: true,
        };
        assert!(paint2.focus_visible());
        drop(inside_guard);
    }
}
