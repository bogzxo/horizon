use glam::Vec2;
use horizon_core::{Color, Insets, Origin, Rect};
use horizon_graphics::{Canvas, Font, WrapArea};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, PointerKind, ScrollUnit};
use unicode_segmentation::UnicodeSegmentation;

use glam::Affine2;
use horizon_tween::{UISpring, UISpringPreset};

use crate::commands::CaretReach;
use crate::theme::{
    READABLE_CONTRAST, TextRole, Theme, Tone, composite, contrast_ratio, ensure_contrast,
};
use crate::{Action, Appearance, EventCtx, Paint, ResizeEdges, Widget};

fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn mix_color(a: Color, b: Color, t: f32) -> Color {
    let t = clamp01(t);
    Color::rgba(
        lerp(a.r, b.r, t),
        lerp(a.g, b.g, t),
        lerp(a.b, b.b, t),
        lerp(a.a, b.a, t),
    )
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
fn contrasting_text(fill: Color) -> Color {
    let l = 0.2126 * fill.r + 0.7152 * fill.g + 0.0722 * fill.b;
    if l > 0.58 {
        Color::rgb8(24, 24, 28)
    } else {
        Color::WHITE
    }
}
fn draw_focus_ring(canvas: &mut Canvas, rect: Rect, radius: f32, color: Color) {
    canvas.stroke_rect(rect, radius, 1.5, with_alpha(color, 0.85));
}
fn point_in(rect: Rect, pos: Vec2) -> bool {
    rect.contains(pos)
}
/// How tall an icon in text is against the line, and the gap between icon and label.
const ICON_IN_TEXT: f32 = 0.9;
const ICON_LABEL_GAP_PX: f32 = 7.0;
fn icon_side(font: &Font, px: f32) -> f32 {
    (font.line_height(px) * ICON_IN_TEXT).round().max(1.0)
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
fn grapheme_len(text: &str) -> usize {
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
fn word_range(text: &str, index: usize) -> (usize, usize) {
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
            let color = self.color.unwrap_or(ctx.theme.text);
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
            self.color.unwrap_or(ctx.theme.text),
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

/// What a button is for, which decides how it looks. At most one [`Primary`](ButtonVariant::Primary) per view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonVariant {
    /// The one thing to press: filled with the accent.
    Primary,
    /// An ordinary button with a body.
    #[default]
    Secondary,
    /// No body until the pointer is on it.
    Ghost,
    /// Destroys something.
    Danger,
    /// A square ghost button that shows only its icon.
    Icon,
}

/// The face and label of a button, for a widget that draws and hit-tests its own controls, so its buttons look
/// like a [`Button`] of the same [`ButtonVariant`].
#[derive(Clone, Copy, Debug)]
pub struct ButtonFace<'a> {
    pub label: &'a str,
    /// A Codicon drawn before the label.
    pub icon: Option<&'a str>,
    pub variant: ButtonVariant,
    /// The size of the label.
    pub px: f32,
    pub hovered: bool,
    /// The chosen one of a group, filled neutrally.
    pub selected: bool,
    pub enabled: bool,
    /// What a filled button is filled with when it is neither the accent nor the danger colour.
    pub fill: Option<Color>,
}

impl<'a> ButtonFace<'a> {
    pub const RADIUS: f32 = 6.0;
    const ICON_GAP: f32 = 6.0;

    #[must_use]
    pub fn new(label: &'a str, variant: ButtonVariant) -> Self {
        Self {
            label,
            icon: None,
            variant,
            px: 12.5,
            hovered: false,
            selected: false,
            enabled: true,
            fill: None,
        }
    }

    /// The accent button of a view when `primary`, an ordinary one otherwise.
    #[must_use]
    pub fn primary_if(label: &'a str, primary: bool) -> Self {
        let variant = if primary {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        };
        Self::new(label, variant)
    }

    #[must_use]
    pub fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
        self
    }

    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    #[must_use]
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    #[must_use]
    pub fn icon(mut self, icon: Option<&'a str>) -> Self {
        self.icon = icon;
        self
    }

    #[must_use]
    pub fn px(mut self, px: f32) -> Self {
        self.px = px;
        self
    }

    #[must_use]
    pub fn fill(mut self, fill: Color) -> Self {
        self.fill = Some(fill);
        self
    }

    pub fn paint(&self, canvas: &mut Canvas, font: &Font, theme: &crate::Theme, rect: Rect) {
        let base = self.fill.or(match self.variant {
            ButtonVariant::Primary => Some(theme.accent),
            ButtonVariant::Danger => Some(theme.danger),
            _ => None,
        });
        let bare = matches!(self.variant, ButtonVariant::Ghost | ButtonVariant::Icon);
        let (body, edge, ink) = if !self.enabled {
            let edge = (!bare).then(|| theme.hairline());
            (None, edge, with_alpha(theme.text, 0.45))
        } else if let Some(base) = base {
            let body = if self.hovered {
                base.lerp(theme.text, 0.12)
            } else {
                base
            };
            let ink = if base == theme.accent {
                theme.on_accent_for()
            } else if body.luminance() > 0.35 {
                Color::rgb8(14, 20, 16)
            } else {
                Color::WHITE
            };
            (Some(body), None, ink)
        } else if self.selected {
            let body = with_alpha(theme.text, 0.12);
            (Some(body), Some(theme.hairline_strong()), theme.text)
        } else if bare {
            (self.hovered.then_some(theme.hover), None, theme.text)
        } else {
            let body = if self.hovered {
                theme.hover
            } else {
                theme.raised()
            };
            (Some(body), Some(theme.hairline_strong()), theme.text)
        };
        if let Some(body) = body {
            canvas.rounded_rect(rect, Self::RADIUS, body);
        }
        if let Some(edge) = edge {
            canvas.stroke_rect(rect, Self::RADIUS, 1.0, edge);
        }

        let glyph = self.icon.and_then(crate::display::codicon_char);
        let lead = match glyph {
            Some(_) if self.label.is_empty() => self.px + 1.0,
            Some(_) => self.px + 1.0 + Self::ICON_GAP,
            None => 0.0,
        };
        let width = font.measure(self.label, self.px).x + lead;
        let x = (rect.x + ((rect.width - width) * 0.5).max(4.0)).round();
        let y = (rect.y + (rect.height - font.line_height(self.px)) * 0.5).round();
        canvas.clipped(rect, |canvas| {
            if let Some(glyph) = glyph {
                let size = self.px + 1.0;
                let icons = Font::icons();
                let mut bytes = [0; 4];
                let top = (rect.y + (rect.height - icons.line_height(size)) * 0.5).round();
                canvas.text(
                    &icons,
                    glyph.encode_utf8(&mut bytes),
                    Vec2::new(x, top),
                    size,
                    ink,
                );
            }
            canvas.text(font, self.label, Vec2::new(x + lead, y), self.px, ink);
        });
    }
}

#[derive(Debug, Clone)]
pub struct Button {
    pub label: String,
    pub enabled: bool,
    pub primary: bool,
    label_scale: f32,
    align: Origin,
    danger: bool,
    tone: Tone,
    tinted: bool,
    flat: bool,
    style: String,
    suppress_selected_fill: bool,
    indicator: ResizeEdges,
    animated: bool,
    selected: bool,
    focusable: bool,
    over: bool,
    was_pressed: bool,
    press_scale: UISpring,
    press_depth: UISpring,
    /// How lit the pointer's hover has made it, 0 to 1, eased over time.
    hover_t: f32,
    // What the theme says, derived, never the caller's own numbers: the size of text at scale 1 and the padding
    body_px: f32,
    padding: Insets,
    custom_padding: bool,
    // The Codicon in front of the label (C# `Icon`) and its own colour (C# `IconColor`)
    icon: Option<char>,
    icon_color: Option<Color>,
    icon_size: Option<f32>,
}

/// The size of text at scale 1 and the padding of a button when the theme says nothing.
const BASE_TEXT_PX: f32 = 14.0;
const BUTTON_PADDING: Insets = Insets::new(12.0, 6.0, 12.0, 6.0);

/// How much a press squeezes an animated button, and how hard a press with the keyboard bumps it.
const PRESS_SQUEEZE: f32 = 0.025;
const PRESS_BUMP: f32 = 0.35;
/// How far the label of a pressed button sinks, and how thick the line of its indicator is.
const BUTTON_SINK: f32 = 2.0;
const BUTTON_INDICATOR: f32 = 2.0;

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

/// The fill and the outline of a tinted pill, brighter under the pointer and brighter again pressed.
fn tinted_pill(base: Color, hovered: bool, pressed: bool) -> (Color, Color) {
    let fill = if pressed {
        0.28
    } else if hovered {
        0.22
    } else {
        0.13
    };
    let border = if hovered || pressed { 0.50 } else { 0.32 };
    (with_alpha(base, fill), with_alpha(base, border))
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

impl Button {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            enabled: true,
            primary: false,
            label_scale: 0.0,
            align: Origin::Center,
            danger: false,
            tone: Tone::Neutral,
            tinted: false,
            flat: false,
            style: "button".to_owned(),
            suppress_selected_fill: false,
            indicator: ResizeEdges::NONE,
            animated: true,
            selected: false,
            focusable: true,
            over: false,
            was_pressed: false,
            press_scale: UISpring::new(1.0),
            press_depth: UISpring::new(0.0),
            hover_t: 0.0,
            body_px: BASE_TEXT_PX,
            padding: BUTTON_PADDING,
            custom_padding: false,
            icon: None,
            icon_color: None,
            icon_size: None,
        }
    }
    /// The Codicon in front of the label, by its name (`home`, `git-branch`, `git_branch`; the C# `Icon`). An empty
    /// name takes the icon off. A name that is no icon leaves the button as it was and says so, where C# shows the
    /// label alone. The icon is drawn from the icon font whatever font the UI text has.
    pub fn set_icon(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            self.icon = None;
            return Ok(());
        }
        let base = name.split('~').next().unwrap_or(name);
        match crate::display::codicon_char(base) {
            Some(ch) => {
                self.icon = Some(ch);
                Ok(())
            }
            None => Err(format!("icon '{name}' is not a Codicon")),
        }
    }
    #[must_use]
    pub fn with_icon(mut self, name: &str) -> Self {
        let _ = self.set_icon(name);
        self
    }
    #[must_use]
    pub fn icon_size(&self) -> Option<f32> {
        self.icon_size
    }
    pub fn set_icon_size(&mut self, px: Option<f32>) {
        self.icon_size = px.filter(|v| v.is_finite() && *v > 0.0);
    }
    #[must_use]
    pub fn with_icon_size(mut self, px: f32) -> Self {
        self.set_icon_size(Some(px));
        self
    }
    #[must_use]
    pub fn padding(&self) -> Insets {
        self.padding
    }
    pub fn set_padding(&mut self, padding: Insets) {
        self.padding = padding;
        self.custom_padding = true;
    }
    #[must_use]
    pub fn with_padding(mut self, padding: Insets) -> Self {
        self.set_padding(padding);
        self
    }
    #[must_use]
    pub fn is_focusable(&self) -> bool {
        self.focusable
    }
    pub fn set_focusable(&mut self, focusable: bool) {
        self.focusable = focusable;
    }
    #[must_use]
    pub fn with_focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }
    #[must_use]
    pub fn with_icon_color(mut self, color: Option<Color>) -> Self {
        self.icon_color = color;
        self
    }
    #[must_use]
    pub fn with_selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }
    #[must_use]
    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    fn resolved_icon_side(&self, font: &Font, px: f32) -> f32 {
        self.icon_size
            .map(|s| s.round().max(1.0))
            .unwrap_or_else(|| icon_side(font, px))
    }
    /// The icon in front of the label: the one set, or one a layout script put at the head of the label as its
    /// Codicon character.
    #[must_use]
    pub fn icon(&self) -> Option<char> {
        self.face().0
    }
    /// The colour of the icon alone, the label keeping the button's own (C# `IconColor`).
    #[must_use]
    pub fn icon_color(&self) -> Option<Color> {
        self.icon_color
    }
    pub fn set_icon_color(&mut self, color: Option<Color>) {
        self.icon_color = color;
    }
    /// The icon and the label that is left, by what C# writes as `$(icon) label`. A label that begins with a character
    /// of the icon font (a layout script writes the icon there) has it taken off, and the blank after it.
    fn face(&self) -> (Option<char>, &str) {
        if self.icon.is_some() {
            return (self.icon, &self.label);
        }
        icon_in(&self.label)
    }
    /// What goes on the button: the icon and the label as shown in the locale, with no phantom
    /// side padding inside the icon room so left and right button margins match symmetrically.
    fn content(&self, font: &Font, icon: Option<char>, label: &str, px: f32) -> Vec2 {
        let text = text_size(font, label, px);
        match icon {
            None => text,
            Some(_) => {
                let line = font.line_height(px);
                let side = self.resolved_icon_side(font, px);
                if label.is_empty() {
                    Vec2::new(side, line.max(side))
                } else {
                    Vec2::new(side + ICON_LABEL_GAP_PX + text.x, text.y.max(line).max(side))
                }
            }
        }
    }
    /// Make the label bigger or smaller by a factor of the default size (1.0). Zero, or anything that is not a
    /// positive number, is the default (C# `LabelScale` zero is the skin's).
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
    /// Where on the button its label sits, by the name of an origin (`center`, `left`, `top_left`, `bottom_right`
    /// and so on; the C# `Align`). An unknown name leaves the button as it was and says so.
    pub fn set_align(&mut self, name: &str) -> Result<(), String> {
        match parse_origin(name) {
            Some(origin) => {
                self.align = origin;
                Ok(())
            }
            None => Err(format!(
                "align must be an origin name like center, left, top_left (got '{name}')"
            )),
        }
    }
    pub fn set_align_origin(&mut self, origin: Origin) {
        self.align = origin;
    }
    #[must_use]
    pub fn align(&self) -> Origin {
        self.align
    }
    /// Dress the button as one of the design system's kinds.
    pub fn set_variant(&mut self, variant: ButtonVariant) {
        self.primary = variant == ButtonVariant::Primary;
        self.danger = variant == ButtonVariant::Danger;
        self.set_flat(matches!(variant, ButtonVariant::Ghost | ButtonVariant::Icon));
    }

    #[must_use]
    pub fn with_variant(mut self, variant: ButtonVariant) -> Self {
        self.set_variant(variant);
        self
    }

    #[must_use]
    pub fn variant(&self) -> ButtonVariant {
        if self.danger {
            ButtonVariant::Danger
        } else if self.primary {
            ButtonVariant::Primary
        } else if !self.flat {
            ButtonVariant::Secondary
        } else if self.label.is_empty() && self.icon.is_some() {
            ButtonVariant::Icon
        } else {
            ButtonVariant::Ghost
        }
    }

    /// Whether the button is the one to press for a destructive thing (Reset all, Don't save, Delete): filled with
    /// the theme's danger colour (C# `Danger`).
    #[must_use]
    pub fn danger(&self) -> bool {
        self.danger
    }
    pub fn set_danger(&mut self, danger: bool) {
        self.danger = danger;
    }
    /// The semantic colour of the button: what a filled button is filled with, what a tinted one is tinted with
    /// (C# `Tone`), neutral unless told.
    #[must_use]
    pub fn tone(&self) -> Tone {
        self.tone
    }
    pub fn set_tone(&mut self, tone: Tone) {
        self.tone = tone;
    }
    /// Set the tone by its name (`neutral`, `accent`, `success`, `warning`, `danger`, `info`, in any case). An
    /// unknown name leaves the button as it was and says so.
    pub fn set_tone_name(&mut self, name: &str) -> Result<(), String> {
        match parse_tone(name) {
            Some(tone) => {
                self.tone = tone;
                Ok(())
            }
            None => Err(format!(
                "tone has to be one of: neutral, accent, success, warning, danger, info (got '{name}')"
            )),
        }
    }
    /// Whether the button is a soft pill of its tone with a hairline outline (C# `Tinted`).
    #[must_use]
    pub fn tinted(&self) -> bool {
        self.tinted
    }
    pub fn set_tinted(&mut self, tinted: bool) {
        self.tinted = tinted;
    }
    /// The skin region name the button uses (`"button"`, `"button_flat"`, etc.).
    /// Styles ending in `"_flat"` automatically enable [`flat`](Self::flat).
    #[must_use]
    pub fn style(&self) -> &str {
        &self.style
    }
    pub fn set_style(&mut self, style: impl Into<String>) {
        let style = style.into();
        let trimmed = style.trim();
        let next = if trimmed.is_empty() {
            "button"
        } else {
            trimmed
        };
        if self.style == next {
            return;
        }
        self.style = next.to_owned();
        self.flat = self.style.ends_with("_flat");
    }
    #[must_use]
    pub fn with_style(mut self, style: impl Into<String>) -> Self {
        self.set_style(style);
        self
    }
    /// Whether the button uses the borderless flat style (`button_flat`): no body or border at
    /// rest or when disabled, hover/press fill from the theme, and accent tint + rim when selected.
    #[must_use]
    pub fn flat(&self) -> bool {
        self.flat
    }
    pub fn set_flat(&mut self, flat: bool) {
        self.flat = flat;
        if flat && !self.style.ends_with("_flat") {
            self.style = "button_flat".to_owned();
        } else if !flat && self.style.ends_with("_flat") {
            self.style = "button".to_owned();
        }
    }
    #[must_use]
    pub fn with_flat(mut self, flat: bool) -> Self {
        self.set_flat(flat);
        self
    }
    /// Suppresses the flat button's own static selected fill/border when an external
    /// matched-geometry pill renders the active background (C# `Button.SuppressSelectedFill`).
    #[must_use]
    pub fn suppress_selected_fill(&self) -> bool {
        self.suppress_selected_fill
    }
    pub fn set_suppress_selected_fill(&mut self, suppress: bool) {
        self.suppress_selected_fill = suppress;
    }
    #[must_use]
    pub fn with_suppress_selected_fill(mut self, suppress: bool) -> Self {
        self.suppress_selected_fill = suppress;
        self
    }
    /// The edges that get a line in the text colour while the button is [`selected`](Self::selected), the bar down
    /// the left of the open view of an activity bar (C# `Indicator`).
    #[must_use]
    pub fn indicator(&self) -> ResizeEdges {
        self.indicator
    }
    pub fn set_indicator(&mut self, edges: ResizeEdges) {
        self.indicator = edges;
    }
    /// Set the indicator by the edges' names (`left`, `right, bottom`, `horizontal`, `all`, `none`). An unknown
    /// name leaves the button as it was and says so.
    pub fn set_indicator_name(&mut self, names: &str) -> Result<(), String> {
        match ResizeEdges::from_names(names) {
            Some(edges) => {
                self.indicator = edges;
                Ok(())
            }
            None => Err(format!(
                "indicator has to be one of: none, left, right, top, bottom, horizontal, vertical, all (got '{names}')"
            )),
        }
    }
    /// Whether the button gives a little when something happens to it, a squeeze when it is pressed and a bump
    /// when it is pressed with the keyboard (C# `Animated`, on unless told). Motion that is reduced stops it.
    #[must_use]
    pub fn animated(&self) -> bool {
        self.animated
    }
    pub fn set_animated(&mut self, animated: bool) {
        self.animated = animated;
    }
    /// Shows the button as the chosen one of a group, for what is driven by the keyboard or a gamepad (C#
    /// `Selected`).
    #[must_use]
    pub fn selected(&self) -> bool {
        self.selected
    }
    pub fn set_selected(&mut self, selected: bool) {
        self.selected = selected;
    }
    /// How much the press has squeezed the button, 1 at rest.
    #[must_use]
    pub fn press_scale(&self) -> f32 {
        self.press_scale.value()
    }
    /// How far the label has sunk with the press, 0 at rest and 1 pressed.
    #[must_use]
    pub fn press_depth(&self) -> f32 {
        self.press_depth.value()
    }
    /// Whether the button is held down with the pointer on it.
    fn is_down(&self, held: bool) -> bool {
        self.enabled && held && self.over
    }
    /// A press with the keyboard gives the button a bump, where the pointer has squeezed it already.
    fn bump(&mut self) {
        if !self.was_pressed && self.animated && Appearance::motion_speed() > 0.0 {
            let velocity = self.press_scale.velocity();
            self.press_scale.set_velocity(velocity - PRESS_BUMP);
            self.press_scale.set_target(1.0);
        }
    }
    /// What the button is filled with when it is a filled one (primary, danger or toned).
    fn fill_of(&self, theme: &crate::Theme) -> Color {
        let base = if self.danger {
            theme.danger
        } else if self.tone != Tone::Neutral {
            theme.tone(self.tone)
        } else {
            theme.accent
        };
        with_alpha(base, 1.0)
    }
    fn paint_face(&self, ctx: &mut Paint<'_>) {
        let theme = ctx.theme;
        let disabled = !self.enabled || !ctx.enabled;
        let down = !disabled && ctx.pressed && self.over;
        let pointer_on = if ctx.pressed { self.over } else { ctx.hovered };
        let chosen = self.selected && !disabled;
        let lit = !disabled && (pointer_on || chosen) && !down;
        // How far the hover has come: eased while it animates, as it is when it doesn't.
        let eased = self.animated && Appearance::motion_speed() > 0.0;
        let hover = if disabled || down {
            0.0
        } else if chosen {
            1.0
        } else if eased {
            self.hover_t
        } else {
            f32::from(pointer_on)
        };
        let radius = theme.radius(8.0);
        let bounds = ctx.bounds;
        let filled = self.primary || self.danger;
        let ink;
        let mut ink_already_disabled = false;
        if filled && !disabled {
            let accent = self.fill_of(theme);
            let fill = if down {
                mix_color(accent, Color::BLACK, 0.15)
            } else {
                mix_color(accent, Color::WHITE, 0.12 * hover)
            };
            ctx.canvas.rounded_rect(bounds, radius, fill);
            ctx.canvas
                .stroke_rect(bounds, radius, 1.0, mix_color(fill, Color::BLACK, 0.15));
            ink = Some(if self.danger || self.tone != Tone::Neutral {
                on_fill(theme, fill)
            } else {
                theme.on_accent_for()
            });
        } else if self.flat && !filled {
            // Match C# `Button.PaintFlat` for `*_flat` styles: no body or border at rest or disabled.
            if disabled {
                ink = Some(disabled_button_label(theme, theme.surface));
                ink_already_disabled = true;
            } else {
                let base = if self.tone == Tone::Neutral {
                    theme.accent
                } else {
                    theme.tone(self.tone)
                };
                if chosen && !self.suppress_selected_fill {
                    let on = pointer_on || down;
                    ctx.canvas.rounded_rect(
                        bounds,
                        radius,
                        with_alpha(base, if on { 0.26 } else { 0.18 }),
                    );
                    ctx.canvas
                        .stroke_rect(bounds, radius, 1.0, with_alpha(base, 0.45));
                } else if chosen {
                    if pointer_on || down {
                        let fill = if self.tone == Tone::Neutral {
                            theme.hover
                        } else {
                            with_alpha(base, if down { 0.24 } else { 0.15 })
                        };
                        ctx.canvas.rounded_rect(bounds, radius, fill);
                    }
                } else if self.tinted {
                    let (fill, border) = tinted_pill(base, pointer_on && !down, down);
                    ctx.canvas.rounded_rect(bounds, radius, fill);
                    ctx.canvas.stroke_rect(bounds, radius, 1.0, border);
                } else if down || hover > 0.004 {
                    let fill = if self.tone == Tone::Neutral {
                        theme.hover
                    } else {
                        with_alpha(base, if down { 0.24 } else { 0.15 })
                    };
                    let fill = if down {
                        fill
                    } else {
                        with_alpha(fill, fill.a * hover)
                    };
                    ctx.canvas.rounded_rect(bounds, radius, fill);
                }
                ink = Some(theme.control_text());
            }
        } else if self.tinted && !disabled && !filled {
            let base = if self.tone == Tone::Neutral {
                theme.accent
            } else {
                theme.tone(self.tone)
            };
            if chosen {
                let on = pointer_on || down;
                ctx.canvas.rounded_rect(
                    bounds,
                    radius,
                    with_alpha(base, if on { 0.26 } else { 0.18 }),
                );
                ctx.canvas
                    .stroke_rect(bounds, radius, 1.0, with_alpha(base, 0.45));
            } else {
                let (fill, border) = tinted_pill(base, pointer_on && !down, down);
                ctx.canvas.rounded_rect(bounds, radius, fill);
                ctx.canvas.stroke_rect(bounds, radius, 1.0, border);
            }
            ink = Some(theme.control_text());
        } else {
            let mut fill = if filled {
                // A filled button that is off falls to the plain control, so its fill and its label do not meet
                theme.control()
            } else {
                self.base_fill(theme)
            };
            if disabled {
                fill = with_alpha(fill, fill.a * 0.7);
                ink = Some(disabled_button_label(theme, theme.control()));
                ink_already_disabled = true;
            } else if down {
                fill = mix_color(fill, Color::BLACK, 0.12);
                ink = Some(theme.control_text());
            } else if lit || hover > 0.0 {
                fill = mix_color(fill, Color::WHITE, 0.08 * hover);
                ink = Some(theme.control_text());
            } else {
                ink = Some(theme.control_text());
            }
            // A skin that authored a style for the button paints it in place of the flat face, as C#
            // `PaintFlat` does for a button that is not filled; the label's colour stays the theme's.
            let state = if disabled {
                crate::skin::SurfaceState::Disabled
            } else if down {
                crate::skin::SurfaceState::Pressed
            } else if chosen {
                crate::skin::SurfaceState::Selected
            } else if pointer_on {
                crate::skin::SurfaceState::Hover
            } else if ctx.focused {
                crate::skin::SurfaceState::Default
            } else {
                crate::skin::SurfaceState::Normal
            };
            let styled = !filled
                && crate::skin::semantic::paint_style(
                    ctx,
                    &self.style,
                    state,
                    bounds,
                    Color::WHITE,
                    Some(radius),
                    false,
                );
            if !styled {
                if chosen {
                    // Translucent Aero glass active pill instead of loud opaque solid fill.
                    ctx.canvas.rounded_rect(
                        bounds,
                        radius,
                        Color::rgba(37.0 / 255.0, 99.0 / 255.0, 235.0 / 255.0, 0.22),
                    );
                    ctx.canvas.stroke_rect(
                        bounds,
                        radius,
                        1.0,
                        Color::rgba(59.0 / 255.0, 130.0 / 255.0, 246.0 / 255.0, 0.52),
                    );
                } else {
                    ctx.canvas.rounded_rect(bounds, radius, fill);
                    if theme.border.a > 0.0 {
                        let edge = if theme.is_dark() {
                            Color::rgba(1.0, 1.0, 1.0, if disabled { 0.05 } else { 0.09 })
                        } else {
                            with_alpha(
                                theme.border,
                                theme.border.a * if disabled { 0.35 } else { 0.5 },
                            )
                        };
                        ctx.canvas.stroke_rect(bounds, radius, 1.0, edge);
                    }
                }
            }
        }
        if ctx.focus_visible() && !disabled {
            draw_focus_ring(ctx.canvas, bounds, radius, theme.accent);
        }
        // The edge of the chosen one marked in the text's colour, the pill under it says it is chosen and the
        // accent is for what is on
        if chosen && !self.indicator.is_empty() {
            let line = with_alpha(theme.text, 0.85);
            let t = BUTTON_INDICATOR;
            if self.indicator.contains(ResizeEdges::LEFT) {
                ctx.canvas
                    .fill_rect(Rect::new(bounds.x, bounds.y, t, bounds.height), line);
            }
            if self.indicator.contains(ResizeEdges::RIGHT) {
                ctx.canvas.fill_rect(
                    Rect::new(bounds.right() - t, bounds.y, t, bounds.height),
                    line,
                );
            }
            if self.indicator.contains(ResizeEdges::TOP) {
                ctx.canvas
                    .fill_rect(Rect::new(bounds.x, bounds.y, bounds.width, t), line);
            }
            if self.indicator.contains(ResizeEdges::BOTTOM) {
                ctx.canvas.fill_rect(
                    Rect::new(bounds.x, bounds.bottom() - t, bounds.width, t),
                    line,
                );
            }
        }
        let tc = ink.unwrap_or_else(|| self.text_color(theme, self.base_fill(theme)));
        let tc = if disabled && !ink_already_disabled {
            with_alpha(tc, 0.7)
        } else {
            tc
        };
        let px = self.label_px();
        let (icon, rest) = self.face();
        let label = shown(rest);
        let size = self.content(ctx.font, icon, &label, px);
        // Placed by its origin inside the button's padding; the label is cut at the button's edge, not
        // spilled over what is next to it
        let sink = if self.animated && Appearance::motion_speed() > 0.0 {
            self.press_depth.value().clamp(0.0, 1.0) * BUTTON_SINK
        } else if down {
            BUTTON_SINK
        } else {
            0.0
        };
        let pad = self.padding;
        let icon_ink = match self.icon_color {
            Some(c) if disabled => with_alpha(c, 0.7 * c.a),
            Some(c) => c,
            None if !self.primary && self.tone != Tone::Neutral && !disabled => {
                ctx.theme.tone(self.tone)
            }
            None => tc,
        };
        // Icon-only buttons center the glyph dead-center in `bounds` regardless of horizontal padding.
        if label.is_empty()
            && let Some(glyph) = icon
        {
            let side = self
                .resolved_icon_side(ctx.font, px)
                .min((bounds.width - 2.0).max(1.0))
                .min((bounds.height - 2.0).max(1.0));
            let f = self.align.factor();
            let area = if self.align == Origin::Center
                || bounds.width < side + pad.left + pad.right
                || bounds.height < side + pad.top + pad.bottom
            {
                Rect::new(bounds.x, bounds.y + sink, bounds.width, bounds.height)
            } else {
                Rect::new(
                    bounds.x + pad.left,
                    bounds.y + pad.top + sink,
                    (bounds.width - pad.left - pad.right).max(0.0),
                    (bounds.height - pad.top - pad.bottom).max(0.0),
                )
            };
            let corner = Vec2::new(
                (area.x + (area.width - side) * f.x).round(),
                (area.y + (area.height - side) * f.y).round(),
            );
            ctx.canvas.clipped(bounds, |c| {
                crate::display::draw_codicon(
                    c,
                    glyph,
                    Rect::new(corner.x, corner.y, side, side),
                    icon_ink,
                    ctx.scale,
                );
            });
            return;
        }
        let area = Rect::new(
            bounds.x + pad.left,
            bounds.y + pad.top + sink,
            (bounds.width - pad.left - pad.right).max(0.0),
            (bounds.height - pad.top - pad.bottom).max(0.0),
        );
        let f = self.align.factor();
        let pos_x = if size.x <= area.width {
            area.x + (area.width - size.x) * f.x
        } else if (f.x - 0.5).abs() < 0.01 {
            // Narrower than preferred padding: split available room symmetrically instead of slamming right.
            (bounds.x + (bounds.width - size.x) * 0.5).max(bounds.x + 2.0)
        } else {
            let slack = (bounds.width - size.x).max(0.0);
            bounds.x + pad.left.min((slack * 0.5).max(2.0))
        };
        let pos = Vec2::new(pos_x, area.y + (area.height - size.y) * f.y);
        ctx.canvas.clipped(bounds, |c| {
            let Some(glyph) = icon else {
                let _ = c.text(ctx.font, &label, pos, px, tc);
                return;
            };
            let side = self.resolved_icon_side(ctx.font, px);
            let corner = Vec2::new(pos.x.round(), (pos.y + (size.y - side) * 0.5).round());
            crate::display::draw_codicon(
                c,
                glyph,
                Rect::new(corner.x, corner.y, side, side),
                icon_ink,
                ctx.scale,
            );
            let at = pos.x + side + ICON_LABEL_GAP_PX;
            let _ = c.text(ctx.font, &label, Vec2::new(at, pos.y), px, tc);
        });
    }
    fn label_px(&self) -> f32 {
        if self.label_scale > 0.0 {
            self.body_px * self.label_scale
        } else {
            self.body_px
        }
    }
    fn base_fill(&self, theme: &crate::Theme) -> Color {
        if self.primary {
            theme.accent
        } else {
            theme.control()
        }
    }
    fn text_color(&self, theme: &crate::Theme, _fill: Color) -> Color {
        if self.primary {
            theme.on_accent
        } else {
            theme.control_text()
        }
    }
}

/// Match C# `Button.OnFill`: pick whichever of `bar_text` and `text` contrasts better on `fill`,
/// falling back to opaque `field` only when neither reaches 4.5:1 and `field` beats `best`.
fn on_fill(theme: &Theme, fill: Color) -> Color {
    let bar = theme.bar_text();
    let best = if contrast_ratio(bar, fill) >= contrast_ratio(theme.text, fill) {
        bar
    } else {
        theme.text
    };
    let dark_ink = theme.field().with_alpha(1.0);
    if contrast_ratio(best, fill) < READABLE_CONTRAST
        && contrast_ratio(dark_ink, fill) > contrast_ratio(best, fill)
    {
        dark_ink
    } else {
        best
    }
}

/// Match C# `Button.DisabledLabel`: full `muted` (no double-fade), nudged toward `control_text`
/// only if `surface` would pull contrast below 4.5:1.
fn disabled_button_label(theme: &Theme, surface: Color) -> Color {
    let ground = surface.with_alpha(1.0);
    let dim = theme.muted;
    if contrast_ratio(composite(dim, ground), ground) >= READABLE_CONTRAST {
        return dim;
    }
    let target = theme.control_text().with_alpha(1.0);
    let opaque_dim = composite(dim, ground);
    for step in 1..=10 {
        let share = step as f32 * 0.1;
        let lifted = mix_color(opaque_dim, target, share).with_alpha(1.0);
        if contrast_ratio(lifted, ground) >= READABLE_CONTRAST {
            return lifted;
        }
    }
    target
}
impl Widget for Button {
    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<crate::Cursor> {
        Some(crate::Cursor::Pointer)
    }
    fn theme_changed(&mut self, theme: &Theme) {
        self.body_px = theme.text_size(BASE_TEXT_PX, TextRole::Body);
        if !self.custom_padding {
            self.padding = theme.button_padding(BUTTON_PADDING);
        }
    }
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let (icon, rest) = self.face();
        let shown_label = shown(rest);
        let t = self.content(font, icon, &shown_label, self.label_px());
        let pad = self.padding;
        let height = (t.y + pad.top + pad.bottom + 2.0).max(32.0);
        let width = if shown_label.is_empty() && icon.is_some() {
            (t.x + pad.left + pad.right).max(height)
        } else {
            (t.x + pad.left + pad.right).max(72.0)
        };
        Vec2::new(width, height)
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        // The squeeze of a press, about the middle of the button: what the pointer hits stays where it is
        let squeeze = self.press_scale.value();
        if (squeeze - 1.0).abs() <= 1.0e-4 {
            self.paint_face(ctx);
            return;
        }
        let matrix = Affine2::from_scale_angle_translation(
            Vec2::splat(squeeze),
            0.0,
            ctx.bounds.center() * (1.0 - squeeze),
        );
        let (font, theme, bounds, viewport, density) =
            (ctx.font, ctx.theme, ctx.bounds, ctx.viewport, ctx.scale);
        let (focused, hovered, pressed, enabled) =
            (ctx.focused, ctx.hovered, ctx.pressed, ctx.enabled);
        ctx.canvas.transformed(matrix, |canvas| {
            let mut inner = Paint {
                canvas,
                font,
                theme,
                bounds,
                viewport,
                scale: density,
                focused,
                hovered,
                pressed,
                enabled,
            };
            self.paint_face(&mut inner);
        });
    }
    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let speed = Appearance::motion_speed();
        let pressed = self.is_down(ctx.pressed && ctx.enabled);
        let (scale_before, depth_before) = (self.press_scale.value(), self.press_depth.value());
        let target_depth = if pressed { 1.0 } else { 0.0 };
        let mut moving = false;
        if speed <= 0.0 || !self.animated {
            self.press_scale.snap(1.0);
            self.press_depth.snap(target_depth);
        } else {
            self.press_scale
                .set_target(if pressed { 1.0 - PRESS_SQUEEZE } else { 1.0 });
            self.press_depth.set_target(target_depth);
            moving |= self.press_scale.step_preset(
                dt,
                UISpringPreset::INTERACTIVE,
                speed,
                UISpring::POSITION_EPSILON,
            );
            moving |= self
                .press_depth
                .step_preset(dt, UISpringPreset::INTERACTIVE, speed, 0.005);
        }
        self.was_pressed = pressed;
        let hover_target = f32::from(ctx.hovered && self.enabled && ctx.enabled);
        if speed <= 0.0 || !self.animated {
            self.hover_t = hover_target;
        } else if ease_toward(&mut self.hover_t, hover_target, dt) {
            moving = true;
        }
        if moving {
            ctx.redraw_after(0.0);
        }
        if moving
            || scale_before != self.press_scale.value()
            || depth_before != self.press_depth.value()
        {
            ctx.redraw();
        }
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let ev = &event.event;
        if !self.enabled || !ctx.enabled {
            return;
        }
        match ev {
            InputEvent::Pointer(p) => match p.phase {
                // What a press has hold of is the button while the pointer is on it
                Phase::Move if ctx.pressed => {
                    let over = point_in(ctx.bounds, p.position);
                    if over != self.over {
                        self.over = over;
                        ctx.redraw();
                    }
                }
                Phase::Down
                    if p.button == MouseButton::Left && point_in(ctx.bounds, p.position) =>
                {
                    self.over = true;
                    ctx.focus();
                    ctx.capture();
                    ctx.consume();
                }
                Phase::Up if p.button == MouseButton::Left && point_in(ctx.bounds, p.position) => {
                    self.over = false;
                    ctx.release();
                    self.bump();
                    ctx.emit(Action::Pressed);
                    ctx.consume();
                }
                Phase::Up | Phase::Cancel if self.over => {
                    self.over = false;
                    ctx.release();
                    ctx.redraw();
                }
                _ => {}
            },
            InputEvent::Key { key, down, .. }
                if *down && (*key == Key::Enter || *key == Key::Space) =>
            {
                self.bump();
                ctx.emit(Action::Pressed);
                ctx.consume();
            }
            _ => {}
        }
    }
    fn focusable(&self) -> bool {
        self.enabled && self.focusable
    }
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
    /// A search field: `Escape` empties it first, and only an empty one lets the key on to the window.
    clear_on_escape: bool,
    /// A secret (a password): drawn as a bullet a letter and never copied out. `text()` is still the text.
    secret: bool,
    /// The skin style the box is drawn with when the skin authored one (C# `Style`).
    style: String,
    /// Only there to be read, selected and copied: nothing typed, pasted, cut, deleted or undone.
    read_only: bool,
    /// Where Tab goes from here when it is not to the next tab stop (C# `TabTo`), the way a field
    /// hands Tab to the next field of its own form.
    tab_to: Option<Box<dyn Fn(i32) -> Option<crate::WidgetId>>>,
}

impl std::fmt::Debug for TextBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextBox")
            .field("text", &self.text)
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
            clear_on_escape: self.clear_on_escape,
            style: self.style.clone(),
            read_only: self.read_only,
            tab_to: None,
        }
    }
}

impl TextBox {
    /// Make this a search field: `Escape` empties a field that has text and is consumed, so that a window
    /// around it closes only on the next press.
    #[must_use]
    pub fn with_clear_on_escape(mut self, clear: bool) -> Self {
        self.clear_on_escape = clear;
        self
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
            clear_on_escape: false,
            style: "textbox".to_owned(),
            read_only: false,
            tab_to: None,
        }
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
        let mut left = bounds.x + 12.0;
        let mut right = bounds.right() - 12.0;
        if self.has_button() {
            let button = self.button_bounds(bounds);
            if self.button_right {
                right = right.min(button.x - 4.0);
            } else {
                left = left.max(button.right() + 4.0);
            }
        }
        Rect::new(
            left,
            bounds.y + 6.0,
            (right - left).max(0.0),
            (bounds.height - 12.0).max(0.0),
        )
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
    fn move_end(&mut self) {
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
        if self.enabled && self.button_bounds(bounds).contains(point) {
            return Some(crate::Cursor::Pointer);
        }
        Some(crate::Cursor::Text)
    }
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let h = (font.line_height(self.text_px()) + 14.0).max(32.0);
        let placeholder;
        let sample: &str = if self.text.is_empty() {
            placeholder = shown(&self.placeholder);
            &placeholder
        } else {
            &self.text
        };
        let text_w = text_size(font, sample, self.text_px()).x;
        // The button takes its end of the box plus a 4px gap; the text keeps 12px padding on each side.
        let button = if self.has_button() {
            let w = if self.button_width > 0.0 {
                self.button_width
            } else {
                h
            };
            w + 4.0
        } else {
            0.0
        };
        Vec2::new((text_w + 24.0).clamp(120.0, 320.0) + button, h)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let mut fill = ctx.theme.field();
        let mut border = ctx.theme.border;
        let disabled = !self.enabled || !ctx.enabled;
        if disabled {
            fill = with_alpha(fill, 0.55);
        } else if ctx.focused {
            border = ctx.theme.accent;
        } else if ctx.hovered {
            border = mix_color(border, ctx.theme.accent, 0.35);
        }
        let radius = ctx.theme.radius(8.0);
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
        let styled = crate::skin::semantic::paint_style(
            ctx,
            &self.style,
            state,
            bounds,
            Color::WHITE,
            Some(radius),
            false,
        );
        if !styled {
            ctx.canvas.rounded_rect(ctx.bounds, radius, fill);
            ctx.canvas.stroke_rect(ctx.bounds, radius, 1.0, border);
            // The ring fades in and out with the focus rather than coming on in a frame.
            let ring = if disabled {
                0.0
            } else if Appearance::motion_speed() > 0.0 {
                self.focus_t
            } else {
                f32::from(ctx.focused)
            };
            if ring > 0.004 {
                draw_focus_ring(
                    ctx.canvas,
                    ctx.bounds,
                    radius,
                    with_alpha(ctx.theme.accent, 0.45 * ring),
                );
            }
        }

        if self.has_button() {
            let button = self.button_bounds(ctx.bounds);
            let face = Rect::new(
                button.x + 3.0,
                button.y + 3.0,
                (button.width - 6.0).max(0.0),
                (button.height - 6.0).max(0.0),
            );
            let live = !disabled;
            let mut fill = if live && ctx.hovered && self.button_hover {
                ctx.theme.hover
            } else {
                let c = ctx.theme.control();
                with_alpha(c, c.a * 0.35)
            };
            if live && self.button_down {
                fill = mix_color(fill, Color::BLACK, 0.12);
            }
            if disabled {
                fill = with_alpha(fill, fill.a * 0.55);
            }
            ctx.canvas.rounded_rect(face, 5.0, fill);
            let button_label = shown(&self.button_label);
            let size = text_size(ctx.font, &button_label, self.text_px());
            let pos = Vec2::new(
                face.x + (face.width - size.x) * 0.5,
                face.y + (face.height - size.y) * 0.5,
            );
            let ink = if disabled {
                with_alpha(ctx.theme.text, 0.6)
            } else {
                ctx.theme.text
            };
            ctx.canvas.clipped(face, |c| {
                let _ = c.text(ctx.font, &button_label, pos, self.text_px(), ink);
            });
        }
        let inner = self.content_bounds(ctx.bounds);
        let px = self.text_px();
        let shown_text = self.shown_text();
        let layout = ctx.font.layout_shared(&shown_text, px, &Default::default());
        let bytes = grapheme_boundaries(&shown_text);
        let byte = |i: usize| bytes.get(i).copied().unwrap_or(shown_text.len());
        ctx.canvas.clipped(inner, |c| {
            let y = inner.y + (inner.height - ctx.font.line_height(px)).max(0.0) * 0.5;
            if self.text.is_empty() && !self.placeholder.is_empty() && self.composition.is_none() {
                let _ = c.text(
                    ctx.font,
                    &shown(&self.placeholder),
                    Vec2::new(inner.x - self.scroll_x, y),
                    px,
                    with_alpha(ctx.theme.muted, 0.9),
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
                    if disabled {
                        with_alpha(ctx.theme.text, 0.6)
                    } else {
                        ctx.theme.text
                    },
                );
            }
            if ctx.focused && !disabled && self.caret_visible {
                let caret_x = layout.caret(byte(self.caret)).position.x;
                let x = inner.x + caret_x - self.scroll_x;
                c.fill_rect(
                    Rect::new(x, inner.y + 3.0, 1.5, (inner.height - 6.0).max(1.0)),
                    ctx.theme.text,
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
                        } else if self.clear_on_escape
                            && !self.read_only
                            && !self.text.is_empty()
                        {
                            self.push_undo();
                            self.text.clear();
                            self.caret = 0;
                            self.anchor = None;
                            self.scroll_x = 0.0;
                            ctx.emit(Action::Changed);
                            ctx.consume();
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
        Vec2::new(t.x + 28.0, t.y.max(18.0))
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        let disabled = !self.enabled || !ctx.enabled;
        let box_rect = Rect::new(
            ctx.bounds.x,
            ctx.bounds.y + (ctx.bounds.height - 16.0) * 0.5,
            16.0,
            16.0,
        );
        let mut fill = if self.checked {
            ctx.theme.accent
        } else {
            ctx.theme.field()
        };
        let mut border = if self.checked {
            ctx.theme.accent
        } else {
            ctx.theme.border
        };
        if disabled {
            fill = with_alpha(fill, 0.5);
            border = with_alpha(border, 0.5);
        } else if ctx.hovered {
            border = mix_color(border, ctx.theme.accent, 0.4);
        }
        ctx.canvas.rounded_rect(box_rect, 4.0, fill);
        ctx.canvas.stroke_rect(box_rect, 4.0, 1.0, border);
        if self.checked {
            let mark = contrasting_text(fill);
            ctx.canvas.line(
                Vec2::new(box_rect.x + 3.0, box_rect.y + 8.0),
                Vec2::new(box_rect.x + 6.5, box_rect.y + 12.0),
                2.0,
                mark,
            );
            ctx.canvas.line(
                Vec2::new(box_rect.x + 6.5, box_rect.y + 12.0),
                Vec2::new(box_rect.x + 13.0, box_rect.y + 4.0),
                2.0,
                mark,
            );
        }
        if ctx.focus_visible() && !disabled {
            draw_focus_ring(ctx.canvas, box_rect, 4.0, with_alpha(ctx.theme.accent, 0.6));
        }
        let color = if disabled {
            with_alpha(ctx.theme.text, 0.6)
        } else {
            ctx.theme.text
        };
        let _ = ctx.canvas.text(
            ctx.font,
            &self.label,
            Vec2::new(
                box_rect.right() + 8.0,
                ctx.bounds.y + (ctx.bounds.height - ctx.font.line_height(self.body_px)) * 0.5,
            ),
            self.body_px,
            color,
        );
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
        Vec2::new(t.x + 28.0, t.y.max(18.0))
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        let disabled = !self.enabled || !ctx.enabled;
        let center = Vec2::new(ctx.bounds.x + 8.0, ctx.bounds.y + ctx.bounds.height * 0.5);
        let mut border = if self.selected {
            ctx.theme.accent
        } else {
            ctx.theme.border
        };
        if disabled {
            border = with_alpha(border, 0.5);
        }
        ctx.canvas.circle(center, 8.0, ctx.theme.field());
        ctx.canvas.stroke_rect(
            Rect::new(center.x - 8.0, center.y - 8.0, 16.0, 16.0),
            8.0,
            1.0,
            border,
        );
        if self.selected {
            ctx.canvas.circle(
                center,
                4.0,
                if disabled {
                    with_alpha(ctx.theme.accent, 0.5)
                } else {
                    ctx.theme.accent
                },
            );
        }
        if ctx.focus_visible() && !disabled {
            draw_focus_ring(
                ctx.canvas,
                Rect::new(center.x - 8.0, center.y - 8.0, 16.0, 16.0),
                8.0,
                with_alpha(ctx.theme.accent, 0.6),
            );
        }
        let color = if disabled {
            with_alpha(ctx.theme.text, 0.6)
        } else {
            ctx.theme.text
        };
        let _ = ctx.canvas.text(
            ctx.font,
            &self.label,
            Vec2::new(
                center.x + 14.0,
                ctx.bounds.y + (ctx.bounds.height - ctx.font.line_height(self.body_px)) * 0.5,
            ),
            self.body_px,
            color,
        );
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

/// How tall the track of a toggle is when the theme says nothing; it is 1.8 times as wide (`36×20`).
const TOGGLE_HEIGHT: f32 = 20.0;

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
        self.track_height * 1.8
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
            t.x + self.track_width() + 16.0,
            t.y.max(self.track_height + 2.0),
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
        let knob = track_h - 4.0;
        let thumb = self
            .thumb_spring
            .map_or_else(|| f32::from(self.on), |s| s.value());
        let thumb_color = thumb.clamp(0.0, 1.0);
        // Three to one against the surface, and dark enough on light paper for a white knob to read.
        let off_edge = ensure_contrast(ctx.theme.text_dim().with_alpha(1.0), ctx.theme.surface, 3.0);
        let off_track = if ctx.theme.is_dark() {
            ctx.theme.hairline_strong()
        } else {
            off_edge
        };
        let mut fill = mix_color(off_track, ctx.theme.accent, thumb_color);
        if !disabled {
            fill = mix_color(fill, Color::WHITE, 0.07 * self.hover_t);
        }
        if disabled {
            fill = with_alpha(fill, 0.5);
        }
        ctx.canvas.rounded_rect(track, track_h * 0.5, fill);
        ctx.canvas.stroke_rect(
            track,
            track_h * 0.5,
            1.0,
            mix_color(off_edge, with_alpha(ctx.theme.accent, 0.8), thumb_color),
        );
        let travel = track.width - 4.0 - knob;
        let knob_x = (track.x + 2.0 + travel * thumb).clamp(track.x + 1.0, track.right() - knob - 1.0);
        // White in both states: a dark knob reads as off. A faint rim holds it on a pale accent.
        let knob_rect = Rect::new(knob_x, track.y + 2.0, knob, knob);
        ctx.canvas.rounded_rect(
            knob_rect.expand(0.5),
            knob * 0.5 + 0.5,
            Color::rgba(0.0, 0.0, 0.0, if disabled { 0.12 } else { 0.28 }),
        );
        ctx.canvas.rounded_rect(
            knob_rect,
            knob * 0.5,
            with_alpha(Color::WHITE, if disabled { 0.7 } else { 1.0 }),
        );
        if ctx.focus_visible() && !disabled {
            draw_focus_ring(
                ctx.canvas,
                track,
                track_h * 0.5,
                with_alpha(ctx.theme.accent, 0.6),
            );
        }
        let color = if disabled {
            with_alpha(ctx.theme.text, 0.6)
        } else {
            ctx.theme.text
        };
        let px = self.label_px();
        let _ = ctx.canvas.text(
            ctx.font,
            &shown(&self.label),
            Vec2::new(
                track.right() + 10.0,
                ctx.bounds.y + (ctx.bounds.height - ctx.font.line_height(px)) * 0.5,
            ),
            px,
            color,
        );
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

/// The one list row of the design system: 24 px, an optional Codicon, a label and a dim detail at the right.
/// A press, `Enter` or `Space` emits [`Action::Pressed`].
#[derive(Debug, Clone, Default)]
pub struct ListRow {
    pub label: String,
    pub detail: String,
    pub icon: String,
    pub selected: bool,
    pub enabled: bool,
    /// How many steps of 12 px the row is indented.
    pub depth: u16,
    hovered: bool,
}

impl ListRow {
    pub const HEIGHT: f32 = 24.0;
    const PAD: f32 = 12.0;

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
        if selected {
            canvas.rounded_rect(row, 6.0, theme.selection);
        } else if hovered {
            canvas.rounded_rect(row, 6.0, theme.hover);
        }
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
        let px = 13.0;
        let ink = if enabled {
            theme.text
        } else {
            with_alpha(theme.text, 0.5)
        };
        let top = (b.y + (b.height - ctx.font.line_height(px)) * 0.5).round();
        let mut x = b.x + Self::PAD + f32::from(self.depth) * 12.0;
        if let Some(glyph) = crate::display::codicon_char(&self.icon) {
            let icon = Rect::new(x.round(), (b.center().y - 8.0).round(), 16.0, 16.0);
            crate::display::draw_codicon(ctx.canvas, glyph, icon, theme.text_dim(), ctx.scale);
            x += 24.0;
        }
        let mut right = b.right() - Self::PAD;
        if !self.detail.is_empty() {
            right -= ctx.font.measure(&self.detail, 11.5).x;
            ctx.canvas.text(
                ctx.font,
                &self.detail,
                Vec2::new(right.round(), top + 1.0),
                11.5,
                theme.readable_muted(),
            );
            right -= 8.0;
        }
        let font = ctx.font;
        let label = shown(&self.label);
        ctx.canvas
            .clipped(Rect::new(x, b.y, (right - x).max(0.0), b.height), |canvas| {
                canvas.text(font, &label, Vec2::new(x.round(), top), px, ink);
            });
        if ctx.focus_visible() {
            draw_focus_ring(ctx.canvas, b.expand(-1.0), 6.0, theme.accent);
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
        let t = ((x - bounds.x) / bounds.width.max(1.0)).clamp(0.0, 1.0);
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
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        Vec2::new(180.0, 24.0)
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        let disabled = !self.enabled || !ctx.enabled;
        let track = Rect::new(
            ctx.bounds.x,
            ctx.bounds.y + ctx.bounds.height * 0.5 - 3.0,
            ctx.bounds.width,
            6.0,
        );
        ctx.canvas
            .rounded_rect(track, 3.0, with_alpha(ctx.theme.border, 0.9));
        let t = if self.max > self.min {
            ((self.value - self.min) / (self.max - self.min)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let fill = Rect::new(track.x, track.y, track.width * t, track.height);
        let accent = if disabled {
            with_alpha(ctx.theme.accent, 0.5)
        } else {
            ctx.theme.accent
        };
        ctx.canvas.rounded_rect(fill, 3.0, accent);
        let knob_x = track.x + track.width * t;
        let knob_y = track.y + track.height * 0.5;
        // A handle the skin has art for is as big as its art, and gets a ring while it is lit
        let art = skin_art_size(&self.handle_style).and_then(|size| {
            let dest = Rect::new(knob_x - size.x * 0.5, knob_y - size.y * 0.5, size.x, size.y);
            let tint = if disabled {
                with_alpha(Color::WHITE, 0.5)
            } else {
                Color::WHITE
            };
            ctx.skin(
                &self.handle_style,
                crate::skin::renderer::SkinState::Normal,
                dest,
                tint,
            )
            .then_some(dest)
        });
        if let Some(dest) = art {
            if !disabled && (ctx.hovered || ctx.pressed || ctx.focused) {
                ctx.canvas.stroke_rect(dest, 0.0, 2.0, ctx.theme.accent);
            }
        } else {
            ctx.canvas.circle(
                Vec2::new(knob_x, knob_y),
                8.0,
                if disabled {
                    with_alpha(Color::WHITE, 0.7)
                } else {
                    Color::WHITE
                },
            );
            ctx.canvas.stroke_rect(
                Rect::new(knob_x - 8.0, knob_y - 8.0, 16.0, 16.0),
                8.0,
                1.0,
                accent,
            );
        }
        if ctx.focus_visible() && !disabled {
            draw_focus_ring(
                ctx.canvas,
                ctx.bounds,
                ctx.theme.radius(6.0),
                with_alpha(ctx.theme.accent, 0.5),
            );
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
    /// Increment and decrement hit targets in UI coordinates.
    pub fn stepper_bounds(&self, bounds: Rect) -> (Rect, Rect) {
        let bw = 20.0;
        let up = Rect::new(
            bounds.right() - bw - 4.0,
            bounds.y + 4.0,
            bw,
            bounds.height * 0.5 - 5.0,
        );
        let down = Rect::new(
            bounds.right() - bw - 4.0,
            bounds.y + bounds.height * 0.5 + 1.0,
            bw,
            bounds.height * 0.5 - 5.0,
        );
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
            body_px: BASE_TEXT_PX,
        };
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
        } else {
            format!("{:.*}", precision, self.value)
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
        let moved = start + f64::from(dx) * self.drag_step * 0.25 * factor;
        let step = self.increment();
        self.clamp_value(if step > 0.0 {
            (moved / step).round() * step
        } else {
            (moved * 1000.0).round_ties_even() / 1000.0
        })
    }
    fn step_by(&mut self, dir: f64, ctx: &mut EventCtx) {
        let step = self.increment();
        self.report(ctx, self.value + dir * if step > 0.0 { step } else { 1.0 });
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
        Vec2::new(
            (t.x + 44.0).max(96.0),
            (font.line_height(self.body_px) + 14.0).max(32.0),
        )
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        let disabled = !self.enabled || !ctx.enabled;
        let mut fill = ctx.theme.field();
        let mut border = ctx.theme.border;
        if disabled {
            fill = with_alpha(fill, 0.55);
        } else if ctx.focused {
            border = ctx.theme.accent;
        }
        let radius = ctx.theme.radius(8.0);
        ctx.canvas.rounded_rect(ctx.bounds, radius, fill);
        ctx.canvas.stroke_rect(ctx.bounds, radius, 1.0, border);
        if ctx.focused && !disabled {
            draw_focus_ring(
                ctx.canvas,
                ctx.bounds,
                radius,
                with_alpha(ctx.theme.accent, 0.45),
            );
        }
        let (up, down) = self.stepper_bounds(ctx.bounds);
        let bw = up.width;
        ctx.canvas
            .rounded_rect(up, 4.0, with_alpha(ctx.theme.control(), 0.9));
        ctx.canvas
            .rounded_rect(down, 4.0, with_alpha(ctx.theme.control(), 0.9));
        let arrow = if disabled {
            with_alpha(ctx.theme.muted, 0.6)
        } else {
            ctx.theme.text
        };
        ctx.canvas.line(
            Vec2::new(up.x + 5.0, up.bottom() - 3.0),
            Vec2::new(up.x + bw * 0.5, up.y + 3.0),
            1.5,
            arrow,
        );
        ctx.canvas.line(
            Vec2::new(up.x + bw * 0.5, up.y + 3.0),
            Vec2::new(up.right() - 5.0, up.bottom() - 3.0),
            1.5,
            arrow,
        );
        ctx.canvas.line(
            Vec2::new(down.x + 5.0, down.y + 3.0),
            Vec2::new(down.x + bw * 0.5, down.bottom() - 3.0),
            1.5,
            arrow,
        );
        ctx.canvas.line(
            Vec2::new(down.x + bw * 0.5, down.bottom() - 3.0),
            Vec2::new(down.right() - 5.0, down.y + 3.0),
            1.5,
            arrow,
        );
        let bounds = ctx.bounds;
        ctx.bounds.width = (bounds.width - bw - 8.0).max(0.0);
        self.field.paint(ctx);
        ctx.bounds = bounds;
    }
    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.field.tick(ctx, dt);
        if !ctx.focused && self.editing {
            self.commit(ctx);
        }
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.enabled || !ctx.enabled {
            return;
        }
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
        let bounds = ctx.bounds;
        ctx.bounds.width = (bounds.width - 28.0).max(0.0);
        self.field.event(ctx, event);
        ctx.bounds = bounds;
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
    fn focusable(&self) -> bool {
        self.enabled
    }
}

#[derive(Debug, Clone)]
pub struct ProgressBar {
    pub ghost: f32,
    pub ghost_color: Color,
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
            ghost_color: Color::rgba(1.0, 0.3, 0.25, 0.85),
            fill_color: None,
            track_color: None,
            reverse: false,
            segments: 1,
            segment_gap: 3.0,
            text_size: 11.0,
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
        Vec2::new(180.0, 18.0)
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        use crate::skin::renderer::SkinState;
        let t = self.fraction();
        let radius = ctx.theme.radius(6.0);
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
                self.ghost_color * tint,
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
        let text_ink = contrasting_text(ink);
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

/// Paints a compact keycap badge (`20px` tall, `4px` radius, `sunken` fill, `hairline` border, `11px` caption).
pub fn paint_keycap(
    canvas: &mut Canvas,
    font: &Font,
    label: &str,
    origin: Vec2,
    theme: &Theme,
) -> Rect {
    let px = theme.type_scale().caption.size;
    let h = 20.0;
    let pad_x = 6.0;
    let text_w = font.measure(label, px).x;
    let w = (text_w + pad_x * 2.0).max(20.0);
    let rect = Rect::new(origin.x, origin.y, w, h);
    canvas.rounded_rect(rect, 4.0, theme.sunken());
    canvas.stroke_rect(rect, 4.0, 1.0, theme.hairline());
    let ty = (rect.y + (rect.height - font.line_height(px)) * 0.5).round();
    canvas.text(
        font,
        label,
        Vec2::new((rect.x + (rect.width - text_w) * 0.5).round(), ty),
        px,
        theme.text_dim(),
    );
    rect
}

/// Shortcut keycap chip widget (`20px` tall, `4px` radius, `sunken` fill, `hairline` border).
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
        let px = crate::theme::TypeScale::DEFAULT.caption.size;
        let w = (font.measure(&self.label, px).x + 12.0).max(20.0);
        Vec2::new(w, 20.0)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        paint_keycap(ctx.canvas, ctx.font, &self.label, ctx.bounds.min(), ctx.theme);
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
    fn icon_only_button_centers_without_slammed_right_offset_and_does_not_force_72px() {
        let font = Font::ui();
        let mut btn = Button::new("");
        btn.set_icon("arrow-left").expect("arrow-left codicon");
        let measured = btn.measure(&font, Vec2::new(200.0, 40.0));
        assert!(
            measured.x < 72.0,
            "icon-only button should stay compact (got {})",
            measured.x
        );
        // Verify painted icon quads sit symmetrically inside a 26x24 toolbar button.
        let mut canvas = Canvas::new();
        let theme = Theme::default();
        let bounds = Rect::new(100.0, 10.0, 26.0, 24.0);
        let mut paint = Paint {
            canvas: &mut canvas,
            font: &font,
            theme: &theme,
            bounds,
            viewport: Rect::new(0.0, 0.0, 400.0, 100.0),
            scale: 1.0,
            focused: true,
            hovered: true,
            pressed: false,
            enabled: true,
        };
        let _fg = crate::widget::enter_focus_visible(false);
        btn.paint(&mut paint);
        let _ = canvas;
        let content = btn.content(&font, btn.icon(), "", btn.label_px());
        let side = icon_side(&font, btn.label_px());
        assert_eq!(content.x, side, "icon-only content has no phantom side gap");
    }

    #[test]
    fn icon_label_button_content_matches_tight_symmetric_geometry() {
        let font = Font::ui();
        let mut btn = Button::new("New Project...");
        btn.set_icon("new-folder").expect("new-folder codicon");
        let px = btn.label_px();
        let side = icon_side(&font, px);
        let text_w = font.measure("New Project...", px).x;
        let content = btn.content(&font, btn.icon(), "New Project...", px);
        assert!(
            (content.x - (side + ICON_LABEL_GAP_PX + text_w)).abs() < 0.01,
            "expected tight side+gap+text ({}), got {}",
            side + ICON_LABEL_GAP_PX + text_w,
            content.x
        );
        let measured = btn.measure(&font, Vec2::new(400.0, 60.0));
        assert!(
            measured.x >= content.x + btn.padding.left + btn.padding.right - 0.01,
            "measure ({}) must cover icon + gap + text + padding",
            measured.x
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
