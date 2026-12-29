use crate::display::{
    IconMotion, IconPose, advance_icon_clock, icon_clock, icon_glyph, icon_known, icon_pose,
    paint_icon_glyph, split_icon_name,
};
use crate::draw_list::{PaintContext, SharedPaint};
use crate::formulas::{self, Formula, Latex, find_outside};
use crate::look::{State, parts, space, text};
use crate::theme::Tone;
use crate::{Action, EventCtx, Paint, Theme, Widget};
use glam::{Affine2, Vec2};
use horizon_core::{Color, Insets, Origin, Rect};
use horizon_graphics::draw_list::Draw2D;
use horizon_graphics::{Font, TextLayout, TextOptions, TextWrap};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, Scroll};
use horizon_syntax::{Highlighter, SyntaxKind};
use std::sync::{Arc, Mutex};
use unicode_segmentation::UnicodeSegmentation;

const MAX_LAYOUT_CACHE: usize = 4;
const SCROLLBAR_W: f32 = 5.0;
// Synthetic bold draws a second pass offset to the right (see paint). Width/advance must include
// this overhang so wrapping, hit-testing, and decorations match the painted glyph extent. The
// overhang belongs to the real right boundary of a contiguous bold sequence, not to every token.
const BOLD_OVERHANG_PX: f32 = 0.55;

// UIFont.BoldAdvance = SPREAD (6) / FIELD_EM (48) * BOLD_GROWTH (0.2).
// Apply it to shaped caret stops, keeping combining marks with their base.
// The separate synthetic ink tail below belongs only to the visible right edge.
fn styled_layout(
    font: &Font,
    text: &str,
    px: f32,
    opts: &TextOptions,
    bold: bool,
) -> Arc<TextLayout> {
    let mut shared = font.layout_shared(text, px, opts);
    if !bold || shared.clusters.is_empty() {
        return shared;
    }
    // Only the widget's cached layout receives these offsets. Mutating the shared
    // font cache would also move plain glyphs on subsequent draws.
    let layout = Arc::make_mut(&mut shared);
    let extra = px * (6.0 / 48.0 * 0.2);
    for line in &mut layout.lines {
        let stops = &mut layout.clusters[line.clusters.clone()];
        let glyphs = &mut layout.glyphs[line.glyphs.clone()];
        // Stops are logical, glyphs visual. Reuse the existing order for LTR.
        let reordered = !stops.is_sorted_by(|a, b| a.x <= b.x);
        if reordered {
            stops.sort_unstable_by(|a, b| a.x.total_cmp(&b.x));
        }
        let mut g = 0;
        for (i, stop) in stops.iter_mut().enumerate() {
            let shift = i as f32 * extra;
            stop.x += shift;
            stop.width += extra;
            // A ligature may have several stops and a base several marks.
            // Move the glyph group only once, by its leftmost visual stop.
            let first = g;
            while g < glyphs.len() && glyphs[g].cluster == stop.joined.start {
                glyphs[g].baseline.x += shift;
                g += 1;
            }
            if g > first || (g > 0 && glyphs[g - 1].cluster == stop.joined.start) {
                glyphs[g - 1].advance += extra;
            }
        }
        if reordered {
            stops.sort_unstable_by_key(|c| c.range.start);
        }
        let content = stops
            .iter()
            .rev()
            .skip_while(|c| text[c.range.clone()].chars().all(char::is_whitespace))
            .count();
        line.width += content as f32 * extra;
        layout.size.x = layout.size.x.max(line.width);
    }
    shared
}

fn apply_bold_tail_overhang(
    pieces: &mut [LaidOutPiece],
    cur_x: &mut f32,
    line: usize,
    piece_x: f32,
    is_bold: bool,
) -> f32 {
    if !is_bold {
        return 0.0;
    }
    if let Some(prev) = pieces.last_mut() {
        if prev.bold
            && prev.bold_overhang > 0.0
            && prev.line == line
            && (prev.x + prev.width - piece_x).abs() < 0.01
        {
            prev.width -= prev.bold_overhang;
            *cur_x -= prev.bold_overhang;
            prev.bold_overhang = 0.0;
        }
    }
    BOLD_OVERHANG_PX
}

fn place_rect(size: Vec2, area: Rect, align: Origin) -> Rect {
    let f = align.factor();
    let offset = (area.size() - size) * f;
    Rect::from_min_size(area.min() + offset, size)
}

fn disabled_color(color: Color, enabled: bool) -> Color {
    if enabled {
        color
    } else {
        color.with_alpha(color.a * 0.45)
    }
}

fn char_to_byte(text: &str, char_index: usize) -> usize {
    if char_index == 0 {
        return 0;
    }
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(b, _)| b)
}

fn byte_to_char(text: &str, byte_index: usize) -> usize {
    let clamped = byte_index.min(text.len());
    text[..clamped].chars().count()
}

/// Maps a syntax token kind to a theme-aware color matching `editor.rs`.
pub fn syntax_color(theme: &Theme, kind: SyntaxKind) -> Color {
    theme.syntax_ink(theme.window()).color(kind)
}

/// How single-line text is truncated when it exceeds available width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextTrimming {
    #[default]
    None,
    End,
    Middle,
}

mod markdown;
mod trim;

/// How many bytes of code between backticks `text` begins with.
pub(crate) fn code_length(text: &str) -> Option<usize> {
    markdown::code(text).map(|(_, length)| length)
}
pub use trim::{UITextTrim, trim_text};

/// Replaces square brackets so markup tags render literally, matching C# `UIRichText.Plain`.
pub fn rich_plain(text: &str) -> String {
    text.replace('[', "(").replace(']', ")")
}

/// Returns `text` unchanged unless it contains recognized style tags, matching C# `UIRichText.Literal`.
pub fn rich_literal(text: &str) -> String {
    if has_tags(text) {
        rich_plain(text)
    } else {
        text.to_owned()
    }
}

/// Escapes Markdown inline control characters (`\`, `*`, `_`, `` ` ``, `~`, `$`) and square-bracket tags.
pub fn markdown_literal(text: &str) -> String {
    let literal = rich_literal(text);
    if !literal.contains(['\\', '*', '_', '`', '~', '$']) {
        return literal;
    }
    let mut out = String::with_capacity(literal.len() + 8);
    for ch in literal.chars() {
        if matches!(ch, '\\' | '*' | '_' | '`' | '~' | '$') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// What a text in Markdown says without its marks, for somebody who copies it into something else. Code stays as it is, and the
/// cells of a table stand apart with a tab.
#[must_use]
pub fn markdown_plain(text: &str) -> String {
    let plain = |said: &str| parse_md_inline(said).into_iter().map(|span| span.text).collect::<String>();
    let row = |cells: &[String]| cells.iter().map(|cell| plain(cell)).collect::<Vec<_>>().join("\t");
    let block = |block: MarkdownBlock| match block {
        MarkdownBlock::Heading { text, .. } | MarkdownBlock::Paragraph(text) | MarkdownBlock::Blockquote(text) => plain(&text),
        MarkdownBlock::ListItem { ordered: true, index, text, .. } => format!("{index}. {}", plain(&text)),
        MarkdownBlock::ListItem { text, .. } => format!("\u{2022} {}", plain(&text)),
        MarkdownBlock::Table { headers, rows } => {
            std::iter::once(&headers).chain(&rows).map(|cells| row(cells)).collect::<Vec<_>>().join("\n")
        }
        MarkdownBlock::CodeBlock { code, .. } => code,
        MarkdownBlock::Formula(latex) => latex,
        MarkdownBlock::Rule => String::new(),
    };
    MarkdownDoc::parse(text).blocks.into_iter().map(block).collect::<Vec<_>>().join("\n")
}

/// Reports whether `text` contains Horizon rich-text tags (`[b]`, `[color:...]`, `[icon:...]`, etc.).
pub fn has_tags(text: &str) -> bool {
    let mut pos = 0usize;
    while let Some(rel) = text[pos..].find('[') {
        let at = pos + rel;
        let Some(rel_end) = text[at + 1..].find(']') else {
            return false;
        };
        let tag = &text[at + 1..at + 1 + rel_end];
        if is_style_tag(tag) {
            return true;
        }
        pos = at + 1;
    }
    false
}

fn is_style_tag(tag: &str) -> bool {
    matches!(
        tag,
        "b" | "/b"
            | "i"
            | "/i"
            | "u"
            | "/u"
            | "s"
            | "/s"
            | "code"
            | "/code"
            | "reset"
            | "/"
            | "/color"
            | "/size"
            | "/link"
    ) || tag.starts_with("color:")
        || tag.starts_with("color=")
        || tag.starts_with("size:")
        || tag.starts_with("size=")
        || tag.starts_with("link:")
        || tag.starts_with("link=")
        || tag.starts_with("icon:")
        || tag.starts_with("icons:")
}

/// A styled segment inside [`RichText`], optionally carrying a hyperlink, syntax token, or inline icon.
#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    pub text: String,
    pub color: Option<Color>,
    pub tone: Option<Tone>,
    pub scale: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub code: bool,
    pub code_block: bool,
    pub syntax: Option<SyntaxKind>,
    pub link: Option<String>,
    pub icon: Option<String>,
    /// A formula in place of the text, which is then what was written, with its dollars.
    pub formula: Option<Latex>,
    pub quote_depth: u8,
    pub bullet: bool,
    pub is_rule: bool,
}

impl Default for TextRun {
    fn default() -> Self {
        Self {
            text: String::new(),
            color: None,
            tone: None,
            scale: 1.0,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            code: false,
            code_block: false,
            syntax: None,
            link: None,
            icon: None,
            formula: None,
            quote_depth: 0,
            bullet: false,
            is_rule: false,
        }
    }
}

impl TextRun {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    pub fn link(text: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            underline: true,
            tone: Some(Tone::Accent),
            link: Some(url.into()),
            ..Self::default()
        }
    }

    pub fn icon(name: impl Into<String>) -> Self {
        Self {
            icon: Some(name.into()),
            ..Self::default()
        }
    }

    /// A formula in LaTeX, without its dollars.
    pub fn formula(latex: impl Into<String>, is_display: bool) -> Self {
        let source = latex.into();
        let mark = if is_display { "$$" } else { "$" };
        Self {
            text: format!("{mark}{source}{mark}"),
            formula: Some(Latex { source, is_display }),
            ..Self::default()
        }
    }

    /// What stands in place of a formula with a mistake: its source, like code and in the color of what is wrong.
    fn refused(&self) -> Self {
        Self {
            formula: None,
            code: true,
            bold: false,
            italic: false,
            tone: Some(Tone::Danger),
            color: None,
            ..self.clone()
        }
    }

    pub fn with_color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    pub fn with_tone(mut self, tone: Tone) -> Self {
        self.tone = Some(tone);
        self
    }

    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = scale.max(0.25);
        self
    }

    pub fn bold(mut self) -> Self {
        self.bold = true;
        self
    }

    pub fn italic(mut self) -> Self {
        self.italic = true;
        self
    }

    pub fn underline(mut self) -> Self {
        self.underline = true;
        self
    }

    pub fn strikethrough(mut self) -> Self {
        self.strikethrough = true;
        self
    }

    pub fn code(mut self) -> Self {
        self.code = true;
        self
    }

    pub fn with_link(mut self, url: impl Into<String>) -> Self {
        self.link = Some(url.into());
        self.underline = true;
        if self.tone.is_none() && self.color.is_none() {
            self.tone = Some(Tone::Accent);
        }
        self
    }
}

/// Resolved hit rectangle for a clickable link run inside [`RichText`].
#[derive(Clone, Debug, PartialEq)]
pub struct LinkRect {
    pub run_index: usize,
    pub url: String,
    pub rect: Rect,
}

/// Grapheme cluster hit-map entry linking visual coordinates to plain-text offsets.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphemeHit {
    pub char_index: usize,
    pub byte_index: usize,
    pub line: usize,
    pub rect: Rect,
}

#[derive(Clone, Debug)]
struct LaidOutPiece {
    run_index: usize,
    line: usize,
    x: f32,
    y_offset: f32,
    width: f32,
    height: f32,
    px: f32,
    text: String,
    layout: Option<Arc<TextLayout>>,
    formula: Option<Arc<Formula>>,
    char_start: usize,
    char_end: usize,
    icon: Option<char>,
    is_rule: bool,
    bullet: bool,
    code_block: bool,
    code: bool,
    bold: bool,
    bold_overhang: f32,
    italic: bool,
    underline: bool,
    strikethrough: bool,
    syntax: Option<SyntaxKind>,
    color: Option<Color>,
    tone: Option<Tone>,
    link: Option<String>,
}

#[derive(Clone, Debug)]
struct LaidOutLine {
    width: f32,
    height: f32,
    top: f32,
    quote_depth: u8,
    code_block: bool,
}

/// Puts the pieces of a line with formulas on one baseline, and answers with the height the line needs. `strut` is how far
/// a line of plain text goes above and below its baseline, `spacing` the share of its height that each text gets.
fn stand_on_baseline(pieces: &mut [LaidOutPiece], strut: Vec2, spacing: f32) -> f32 {
    let extent = |piece: &LaidOutPiece| {
        if let Some(formula) = &piece.formula {
            Some((Vec2::new(formula.ascent(), formula.descent()), 1.0))
        } else {
            let line = piece.layout.as_ref()?.lines.first()?;
            let around = piece.height * (spacing - 1.0) * 0.5;
            Some((Vec2::new(line.baseline, piece.height - line.baseline), around))
        }
    };
    let far = pieces
        .iter()
        .filter_map(|piece| extent(piece))
        .fold(strut, |far, (own, around)| far.max(own + Vec2::splat(around)));
    for piece in pieces {
        piece.y_offset = match extent(piece) {
            Some((own, _)) => far.x - own.x,
            // A bullet or an icon stands beside the middle of the small letters.
            None => far.x - (strut.x * 0.36 + piece.height * 0.5),
        };
    }
    far.x + far.y
}

#[derive(Clone, Debug)]
struct RichLayout {
    pieces: Vec<LaidOutPiece>,
    lines: Vec<LaidOutLine>,
    size: Vec2,
    plain_len: usize,
    plain_text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LayoutCacheKey {
    revision: u64,
    // A layout is the measures of a font, another font (the app's font was changed) is another layout
    font_id: usize,
    max_width_bits: u32,
    font_size_bits: u32,
    line_spacing_bits: u32,
    wrap: bool,
    trim: u8,
}

#[derive(Default)]
struct BoundedLayoutCache {
    entries: Vec<(LayoutCacheKey, Arc<RichLayout>)>,
}

impl BoundedLayoutCache {
    fn get(&mut self, key: LayoutCacheKey) -> Option<Arc<RichLayout>> {
        if let Some(pos) = self.entries.iter().position(|(k, _)| *k == key) {
            let entry = self.entries.remove(pos);
            let layout = entry.1.clone();
            self.entries.push(entry);
            return Some(layout);
        }
        None
    }

    fn insert(&mut self, key: LayoutCacheKey, layout: Arc<RichLayout>) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| *k == key) {
            self.entries.remove(pos);
        } else if self.entries.len() >= MAX_LAYOUT_CACHE {
            self.entries.remove(0);
        }
        self.entries.push((key, layout));
    }

    fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Rich text widget supporting styled [`TextRun`]s, inline Codicon `[icon:]` and `$(name)` glyphs,
/// square-bracket markup, Markdown blocks/links/fences, grapheme-accurate selection, bounded
/// layout reuse via [`Font::layout_shared`], and vertical scrolling.
pub struct RichText {
    markdown: markdown::Index,
    runs: Vec<TextRun>,
    pub font_size: f32,
    pub line_spacing: f32,
    pub wrap: bool,
    pub align: Origin,
    pub padding: Insets,
    pub color: Option<Color>,
    pub muted: bool,
    pub selectable: bool,
    pub trim: TextTrimming,
    pub scroll_y: f32,
    revision: u64,
    cache: Mutex<BoundedLayoutCache>,
    paint_cache: SharedPaint,
    icon_elapsed: f64,
    hovered_link: Option<String>,
    /// What is wrong with the formula under the pointer.
    hovered_mistake: Option<String>,
    pressed_link: Option<String>,
    focused_link: Option<usize>,
    selection: Option<(usize, usize)>,
    drag_anchor: Option<usize>,
    selecting: bool,
    click_streak: u8,
    last_click_time: f64,
    last_click_pos: Vec2,
}

impl Default for RichText {
    fn default() -> Self {
        Self::new()
    }
}

impl RichText {
    pub fn new() -> Self {
        Self {
            markdown: Default::default(),
            runs: Vec::new(),
            font_size: 14.0,
            line_spacing: 1.2,
            wrap: true,
            align: Origin::TopLeft,
            padding: Insets::ZERO,
            color: None,
            muted: false,
            selectable: true,
            trim: TextTrimming::None,
            scroll_y: 0.0,
            revision: 1,
            cache: Mutex::new(BoundedLayoutCache::default()),
            paint_cache: SharedPaint::new(),
            icon_elapsed: 0.0,
            hovered_link: None,
            hovered_mistake: None,
            pressed_link: None,
            focused_link: None,
            selection: None,
            drag_anchor: None,
            selecting: false,
            click_streak: 0,
            last_click_time: -1.0,
            last_click_pos: Vec2::ZERO,
        }
    }

    pub fn from_runs(runs: Vec<TextRun>) -> Self {
        let mut s = Self::new();
        s.runs = runs;
        s
    }

    /// Parses Horizon `[b]`, `[i]`, `[u]`, `[s]`, `[code]`, `[color:...]`, `[size:...]`,
    /// `[link:url]...[/link]`, `[icon:name]`, `[reset]`/`[/]` tags and `$(icon)` markers.
    pub fn from_markup(source: &str) -> Self {
        let mut s = Self::new();
        s.set_markup(source);
        s
    }

    /// Parses Markdown headings, blockquotes, lists, rules, fenced code blocks, links `[label](url)`,
    /// inline styles, and Horizon tags/icons into runs.
    pub fn from_markdown(source: &str) -> Self {
        let mut s = Self::new();
        s.set_markdown(source);
        s
    }

    fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        if let Ok(mut cache) = self.cache.lock() {
            cache.clear();
        }
    }

    pub fn set_runs(&mut self, runs: Vec<TextRun>) {
        self.markdown = Default::default();
        self.runs = runs;
        self.invalidate();
        self.reset_interaction();
    }

    pub fn set_markup(&mut self, source: &str) {
        (self.runs, self.markdown) = parse_rich_source(source, false);
        self.invalidate();
        self.reset_interaction();
    }

    pub fn set_markdown(&mut self, source: &str) {
        (self.runs, self.markdown) = parse_rich_source(source, true);
        self.invalidate();
        self.reset_interaction();
    }

    pub fn push_run(&mut self, run: TextRun) {
        self.runs.push(run);
        self.invalidate();
    }

    pub fn push_text(&mut self, text: impl Into<String>) {
        self.push_run(TextRun::new(text));
    }

    pub fn push_link(&mut self, label: impl Into<String>, url: impl Into<String>) {
        self.push_run(TextRun::link(label, url));
    }

    pub fn clear(&mut self) {
        self.runs.clear();
        self.invalidate();
        self.reset_interaction();
    }

    pub fn runs(&self) -> &[TextRun] {
        &self.runs
    }

    pub fn has_links(&self) -> bool {
        self.runs.iter().any(|r| r.link.is_some())
    }

    pub fn hovered_link(&self) -> Option<&str> {
        self.hovered_link.as_deref()
    }

    /// Number of fenced code blocks in the authored Markdown.
    pub fn code_block_count(&self) -> usize {
        self.markdown.fences
    }

    /// Top of a Markdown heading in content coordinates at the requested width.
    pub fn heading_top(&self, font: &Font, width: f32, slug: &str) -> Option<f32> {
        let key = markdown::slug(slug);
        let (_, run) = self
            .markdown
            .headings
            .iter()
            .find(|(name, _)| name == &key)?;
        let layout = self.layout_cached(
            font,
            if self.wrap {
                (width - self.padding.horizontal()).max(1.)
            } else {
                f32::INFINITY
            },
        );
        let piece = layout.pieces.iter().find(|p| p.run_index == *run)?;
        Some(layout.lines[piece.line].top)
    }

    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for run in &self.runs {
            if !run.is_rule && run.icon.is_none() {
                out.push_str(&run.text);
            }
        }
        out
    }

    pub(crate) fn set_selection_chars(&mut self, selection: Option<(usize, usize)>) {
        self.selection = selection;
    }
    pub fn selection(&self) -> Option<(usize, usize)> {
        self.selection
            .map(|(a, b)| if a <= b { (a, b) } else { (b, a) })
    }

    pub fn select_all(&mut self) {
        let len = self.plain_text().chars().count();
        self.selection = (len > 0).then_some((0, len));
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
        self.drag_anchor = None;
        self.selecting = false;
    }

    pub fn selected_text(&self) -> String {
        let Some((lo, hi)) = self.selection() else {
            return String::new();
        };
        let plain = self.plain_text();
        let start = char_to_byte(&plain, lo);
        let end = char_to_byte(&plain, hi);
        plain[start..end].to_owned()
    }

    pub fn max_scroll(&self, font: &Font, bounds: Rect) -> f32 {
        let content = bounds.inset(self.padding);
        let max_w = if self.wrap {
            content.width.max(1.0)
        } else {
            f32::INFINITY
        };
        let layout = self.layout_cached(font, max_w);
        (layout.size.y - content.height).max(0.0)
    }

    pub fn scroll_to(&mut self, font: &Font, bounds: Rect, y: f32) {
        let max = self.max_scroll(font, bounds);
        self.scroll_y = y.clamp(0.0, max);
    }

    pub fn scroll_by(&mut self, font: &Font, bounds: Rect, delta_y: f32) {
        self.scroll_to(font, bounds, self.scroll_y + delta_y);
    }

    /// Computes clickable link rectangles within `bounds` (accounting for alignment and scroll).
    pub fn link_rects(&self, font: &Font, bounds: Rect) -> Vec<LinkRect> {
        let content = bounds.inset(self.padding);
        let max_w = if self.wrap {
            content.width.max(1.0)
        } else {
            f32::INFINITY
        };
        let layout = self.layout_cached(font, max_w);
        let scroll = self.clamped_scroll(&layout, content);
        let origin = self.layout_origin(&layout, content) - Vec2::new(0.0, scroll);
        let align_x = self.align.factor().x;
        let mut out = Vec::new();
        for piece in &layout.pieces {
            let Some(url) = &piece.link else {
                continue;
            };
            let line = &layout.lines[piece.line];
            let shift = (layout.size.x - line.width) * align_x;
            let rect = Rect::new(
                origin.x + shift + piece.x,
                origin.y + line.top + piece.y_offset,
                piece.width,
                piece.height,
            );
            out.push(LinkRect {
                run_index: piece.run_index,
                url: url.clone(),
                rect,
            });
        }
        out
    }

    /// Returns the URL of the link run at `point`, if any.
    pub fn link_at(&self, font: &Font, bounds: Rect, point: Vec2) -> Option<String> {
        if !bounds.contains(point) {
            return None;
        }
        self.link_rects(font, bounds)
            .into_iter()
            .find(|l| l.rect.contains(point))
            .map(|l| l.url)
    }

    /// Returns a grapheme cluster hit-map across all laid-out text pieces.
    pub fn grapheme_hits(&self, font: &Font, bounds: Rect) -> Vec<GraphemeHit> {
        let content = bounds.inset(self.padding);
        let max_w = if self.wrap {
            content.width.max(1.0)
        } else {
            f32::INFINITY
        };
        let layout = self.layout_cached(font, max_w);
        let scroll = self.clamped_scroll(&layout, content);
        let origin = self.layout_origin(&layout, content) - Vec2::new(0.0, scroll);
        let align_x = self.align.factor().x;
        let mut out = Vec::new();
        let mut byte_cursor = 0usize;
        let mut last_char_end = 0usize;

        for piece in &layout.pieces {
            if piece.char_start > last_char_end {
                byte_cursor += piece.char_start - last_char_end;
            }
            let line = &layout.lines[piece.line];
            let shift = (layout.size.x - line.width) * align_x;
            if piece.formula.is_some() {
                let at = Vec2::new(origin.x + shift + piece.x, origin.y + line.top + piece.y_offset);
                out.push(GraphemeHit {
                    char_index: piece.char_start,
                    byte_index: byte_cursor,
                    line: piece.line,
                    rect: Rect::from_min_size(at, Vec2::new(piece.width, piece.height)),
                });
                byte_cursor += piece.text.len();
            }
            let Some(tl) = &piece.layout else {
                last_char_end = piece.char_end;
                continue;
            };
            let base_x = origin.x + shift + piece.x + if piece.code { 3.0 } else { 0.0 };
            let base_y = origin.y + line.top + piece.y_offset;
            for c in &tl.clusters {
                let local_char = byte_to_char(&piece.text, c.range.start);
                out.push(GraphemeHit {
                    char_index: piece.char_start + local_char,
                    byte_index: byte_cursor + c.range.start,
                    line: piece.line,
                    rect: Rect::new(base_x + c.x, base_y, c.width.max(1.0), piece.height),
                });
            }
            byte_cursor += piece.text.len();
            last_char_end = piece.char_end;
        }
        out
    }

    fn reset_interaction(&mut self) {
        self.scroll_y = 0.0;
        self.hovered_link = None;
        self.hovered_mistake = None;
        self.pressed_link = None;
        self.focused_link = None;
        self.selection = None;
        self.drag_anchor = None;
        self.selecting = false;
        self.click_streak = 0;
    }

    fn distinct_links(&self) -> Vec<String> {
        let mut urls = Vec::new();
        for run in &self.runs {
            if let Some(url) = &run.link
                && !urls.contains(url)
            {
                urls.push(url.clone());
            }
        }
        urls
    }

    /// What is wrong with the formula at a point, if there is one with a mistake.
    fn mistake_at(&self, font: &Font, bounds: Rect, point: Vec2) -> Option<String> {
        if !bounds.contains(point) || self.runs.iter().all(|run| run.formula.is_none()) {
            return None;
        }
        let content = bounds.inset(self.padding);
        let max_w = if self.wrap { content.width.max(1.0) } else { f32::INFINITY };
        let layout = self.layout_cached(font, max_w);
        let scroll = Vec2::new(0.0, self.clamped_scroll(&layout, content));
        let origin = self.layout_origin(&layout, content) - scroll;
        let align_x = self.align.factor().x;
        let piece = layout.pieces.iter().find(|piece| {
            let line = &layout.lines[piece.line];
            let shift = (layout.size.x - line.width) * align_x;
            let at = origin + Vec2::new(shift + piece.x, line.top + piece.y_offset);
            Rect::from_min_size(at, Vec2::new(piece.width, piece.height)).contains(point)
        })?;
        let latex = self.runs.get(piece.run_index)?.formula.as_ref()?;
        let formula = Formula::new(font, &latex.source, latex.is_display, piece.px);
        formula.err().map(|mistake| mistake.text)
    }

    fn clamped_scroll(&self, layout: &RichLayout, content: Rect) -> f32 {
        let max = (layout.size.y - content.height).max(0.0);
        self.scroll_y.clamp(0.0, max)
    }

    fn layout_origin(&self, layout: &RichLayout, content: Rect) -> Vec2 {
        if layout.size.y > content.height {
            let x = place_rect(layout.size, content, self.align).x;
            Vec2::new(x, content.y)
        } else {
            place_rect(layout.size, content, self.align).min()
        }
    }

    fn layout_cached(&self, font: &Font, max_width: f32) -> Arc<RichLayout> {
        let key = LayoutCacheKey {
            revision: self.revision,
            font_id: font.id(),
            max_width_bits: max_width.to_bits(),
            font_size_bits: self.font_size.to_bits(),
            line_spacing_bits: self.line_spacing.to_bits(),
            wrap: self.wrap,
            trim: self.trim as u8,
        };
        if let Ok(mut cache) = self.cache.lock()
            && let Some(hit) = cache.get(key)
        {
            return hit;
        }
        let built = Arc::new(self.compute_layout(font, max_width));
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(key, built.clone());
        }
        built
    }

    fn compute_layout(&self, font: &Font, max_width: f32) -> RichLayout {
        let base_px = self.font_size.max(4.0);
        let base_lh = font.line_height(base_px) * self.line_spacing.max(1.0);
        let mono = Font::mono();
        let wrap = self.wrap && max_width.is_finite() && max_width > 0.0;
        let single_opts = TextOptions {
            wrap: TextWrap::None,
            ..TextOptions::default()
        };

        let mut pieces: Vec<LaidOutPiece> = Vec::new();
        let mut lines: Vec<LaidOutLine> = Vec::new();
        let mut cur_x = 0.0f32;
        let mut cur_line = 0usize;
        let mut cur_line_height = base_lh;
        let mut cur_quote_depth = 0u8;
        let mut cur_code_block = false;
        let mut line_has_content = false;
        let mut char_cursor = 0usize;
        let mut plain_text = String::new();
        // The line has a formula that wants it for itself.
        let mut is_taken = false;

        let flush_line = |lines: &mut Vec<LaidOutLine>,
                          cur_x: &mut f32,
                          cur_line: &mut usize,
                          cur_line_height: &mut f32,
                          cur_quote_depth: &mut u8,
                          cur_code_block: &mut bool,
                          line_has_content: &mut bool| {
            let top = lines.last().map_or(0.0, |l| l.top + l.height);
            lines.push(LaidOutLine {
                width: *cur_x,
                height: (*cur_line_height).max(base_lh * 0.6),
                top,
                quote_depth: *cur_quote_depth,
                code_block: *cur_code_block,
            });
            *cur_line += 1;
            *cur_x = 0.0;
            *cur_line_height = base_lh;
            *cur_quote_depth = 0;
            *cur_code_block = false;
            *line_has_content = false;
        };

        for (run_idx, run) in self.runs.iter().enumerate() {
            let px = (base_px * run.scale.max(0.25)).max(4.0);
            let use_mono = run.code || run.code_block;
            let run_font = if use_mono { &mono } else { font };
            let lh = run_font.line_height(px) * self.line_spacing.max(1.0);
            let quote_pad = if run.quote_depth > 0 {
                run.quote_depth as f32 * 12.0
            } else {
                0.0
            };
            let bullet_pad = if run.bullet { 14.0 } else { 0.0 };
            let code_block_pad = if run.code_block { 8.0 } else { 0.0 };

            if std::mem::take(&mut is_taken) && !run.text.starts_with('\n')
                || line_has_content && run.formula.as_ref().is_some_and(|latex| latex.is_display)
            {
                flush_line(
                    &mut lines,
                    &mut cur_x,
                    &mut cur_line,
                    &mut cur_line_height,
                    &mut cur_quote_depth,
                    &mut cur_code_block,
                    &mut line_has_content,
                );
            }
            let formula = run.formula.as_ref().map(|latex| {
                let room = if wrap { (max_width - quote_pad - bullet_pad).max(1.0) } else { f32::INFINITY };
                Formula::within(font, &latex.source, latex.is_display, px, room)
            });
            let refused = matches!(formula, Some(Err(_))).then(|| run.refused());
            let run = refused.as_ref().unwrap_or(run);
            let run_font = if refused.is_some() { &mono } else { run_font };
            let lh = if refused.is_some() { mono.line_height(px) * self.line_spacing.max(1.0) } else { lh };

            if run.is_rule {
                if line_has_content {
                    flush_line(
                        &mut lines,
                        &mut cur_x,
                        &mut cur_line,
                        &mut cur_line_height,
                        &mut cur_quote_depth,
                        &mut cur_code_block,
                        &mut line_has_content,
                    );
                }
                let rule_h = base_lh * 0.7;
                cur_line_height = rule_h;
                cur_x = if max_width.is_finite() {
                    max_width
                } else {
                    160.0
                };
                pieces.push(LaidOutPiece {
                    run_index: run_idx,
                    line: cur_line,
                    x: 0.0,
                    y_offset: rule_h * 0.5,
                    width: cur_x,
                    height: 1.0,
                    px,
                    text: String::new(),
                    layout: None,
                    formula: None,
                    char_start: char_cursor,
                    char_end: char_cursor,
                    icon: None,
                    is_rule: true,
                    bullet: false,
                    code_block: false,
                    code: false,
                    bold: false,
                    bold_overhang: 0.0,
                    italic: false,
                    underline: false,
                    strikethrough: false,
                    syntax: None,
                    color: run.color,
                    tone: run.tone,
                    link: None,
                });
                flush_line(
                    &mut lines,
                    &mut cur_x,
                    &mut cur_line,
                    &mut cur_line_height,
                    &mut cur_quote_depth,
                    &mut cur_code_block,
                    &mut line_has_content,
                );
                continue;
            }

            if !line_has_content {
                cur_x = quote_pad + bullet_pad + code_block_pad;
                cur_quote_depth = run.quote_depth;
                cur_code_block = run.code_block;
                if run.bullet {
                    pieces.push(LaidOutPiece {
                        run_index: run_idx,
                        line: cur_line,
                        x: quote_pad + 4.0,
                        y_offset: (lh - 5.0) * 0.5,
                        width: 5.0,
                        height: 5.0,
                        px,
                        text: String::new(),
                        layout: None,
                        formula: None,
                        char_start: char_cursor,
                        char_end: char_cursor,
                        icon: None,
                        is_rule: false,
                        bullet: true,
                        code_block: false,
                        code: false,
                        bold: false,
                        bold_overhang: 0.0,
                        italic: false,
                        underline: false,
                        strikethrough: false,
                        syntax: None,
                        color: run.color,
                        tone: run.tone,
                        link: None,
                    });
                }
            } else {
                cur_code_block |= run.code_block;
            }

            if let Some(Ok(formula)) = formula {
                if wrap && line_has_content && cur_x + formula.width() > max_width {
                    flush_line(
                        &mut lines,
                        &mut cur_x,
                        &mut cur_line,
                        &mut cur_line_height,
                        &mut cur_quote_depth,
                        &mut cur_code_block,
                        &mut line_has_content,
                    );
                    cur_x = quote_pad + bullet_pad;
                    cur_quote_depth = run.quote_depth;
                }
                let chars = run.text.chars().count();
                plain_text.push_str(&run.text);
                pieces.push(LaidOutPiece {
                    run_index: run_idx,
                    line: cur_line,
                    x: cur_x,
                    y_offset: 0.0,
                    width: formula.width(),
                    height: formula.ascent() + formula.descent(),
                    px,
                    text: run.text.clone(),
                    layout: None,
                    char_start: char_cursor,
                    char_end: char_cursor + chars,
                    icon: None,
                    is_rule: false,
                    bullet: false,
                    code_block: false,
                    code: false,
                    bold: false,
                    bold_overhang: 0.0,
                    italic: false,
                    underline: run.link.is_some(),
                    strikethrough: run.strikethrough,
                    syntax: None,
                    color: run.color,
                    tone: run.tone,
                    link: run.link.clone(),
                    formula: Some(formula),
                });
                cur_x += pieces.last().map_or(0.0, |piece| piece.width);
                char_cursor += chars;
                line_has_content = true;
                is_taken = run.formula.as_ref().is_some_and(|latex| latex.is_display);
                continue;
            }

            if let Some(icon_name) = &run.icon {
                let side = (px * 0.95).max(8.0);
                if wrap && line_has_content && cur_x + side > max_width {
                    flush_line(
                        &mut lines,
                        &mut cur_x,
                        &mut cur_line,
                        &mut cur_line_height,
                        &mut cur_quote_depth,
                        &mut cur_code_block,
                        &mut line_has_content,
                    );
                    cur_x = quote_pad + bullet_pad + code_block_pad;
                    cur_quote_depth = run.quote_depth;
                    cur_code_block = run.code_block;
                }
                let glyph = icon_glyph(icon_name).unwrap_or('?');
                cur_line_height = cur_line_height.max(lh);
                pieces.push(LaidOutPiece {
                    run_index: run_idx,
                    line: cur_line,
                    x: cur_x,
                    y_offset: (lh - side) * 0.5,
                    width: side,
                    height: side,
                    px,
                    text: String::new(),
                    layout: None,
                    formula: None,
                    char_start: char_cursor,
                    char_end: char_cursor,
                    icon: Some(glyph),
                    is_rule: false,
                    bullet: false,
                    code_block: run.code_block,
                    code: false,
                    bold: false,
                    bold_overhang: 0.0,
                    italic: false,
                    underline: false,
                    strikethrough: false,
                    syntax: None,
                    color: run.color,
                    tone: run.tone,
                    link: run.link.clone(),
                });
                cur_x += side + 3.0;
                line_has_content = true;
                continue;
            }

            let mut seg_iter = run.text.split('\n').enumerate().peekable();
            while let Some((seg_idx, seg)) = seg_iter.next() {
                if seg_idx > 0 {
                    plain_text.push('\n');
                    char_cursor += 1;
                    flush_line(
                        &mut lines,
                        &mut cur_x,
                        &mut cur_line,
                        &mut cur_line_height,
                        &mut cur_quote_depth,
                        &mut cur_code_block,
                        &mut line_has_content,
                    );
                    cur_x = quote_pad + bullet_pad + code_block_pad;
                    cur_quote_depth = run.quote_depth;
                    cur_code_block = run.code_block;
                }

                if seg.is_empty() {
                    continue;
                }

                let trimmed_owned;
                let effective_seg: &str =
                    if !wrap && self.trim != TextTrimming::None && max_width.is_finite() {
                        trimmed_owned =
                            trim_text(run_font, seg, px, (max_width - cur_x).max(0.0), self.trim);
                        &trimmed_owned
                    } else {
                        seg
                    };

                // Code blocks stay unwrapped per line; prose wraps by Unicode word boundaries.
                if run.code_block || !wrap {
                    let tl = styled_layout(run_font, effective_seg, px, &single_opts, run.bold);
                    // Line ink width omits trailing spaces. Between styled spans and
                    // word tokens those spaces still contribute their shaped advance.
                    let base_w = tl.clusters.iter().map(|c| c.width).sum::<f32>()
                        + if run.code && !run.code_block {
                            6.0
                        } else {
                            0.0
                        };
                    let piece_x = cur_x;
                    let bold_overhang = apply_bold_tail_overhang(
                        &mut pieces,
                        &mut cur_x,
                        cur_line,
                        piece_x,
                        run.bold,
                    );
                    let w = base_w + bold_overhang;
                    let tok_chars = effective_seg.chars().count();
                    let text_h = run_font.line_height(px);
                    cur_line_height = cur_line_height.max(lh);
                    plain_text.push_str(effective_seg);
                    pieces.push(LaidOutPiece {
                        run_index: run_idx,
                        line: cur_line,
                        x: cur_x,
                        y_offset: (cur_line_height - text_h) * 0.5,
                        width: w,
                        height: text_h,
                        px,
                        text: effective_seg.to_owned(),
                        layout: Some(tl),
                        formula: None,
                        char_start: char_cursor,
                        char_end: char_cursor + tok_chars,
                        icon: None,
                        is_rule: false,
                        bullet: false,
                        code_block: run.code_block,
                        code: run.code,
                        bold: run.bold,
                        bold_overhang,
                        italic: run.italic,
                        underline: run.underline || run.link.is_some(),
                        strikethrough: run.strikethrough,
                        syntax: run.syntax,
                        color: run.color,
                        tone: run.tone,
                        link: run.link.clone(),
                    });
                    cur_x += w;
                    char_cursor += tok_chars;
                    line_has_content = true;
                    continue;
                }

                for tok in effective_seg.split_word_bounds() {
                    let tok_chars = tok.chars().count();
                    let tl = styled_layout(run_font, tok, px, &single_opts, run.bold);
                    // Line ink width omits trailing spaces. Between styled spans and
                    // word tokens those spaces still contribute their shaped advance.
                    let base_w = tl.clusters.iter().map(|c| c.width).sum::<f32>()
                        + if run.code { 6.0 } else { 0.0 };
                    let is_ws = tok.chars().all(char::is_whitespace);
                    // The previous bold tail moves to this token if it stays on the line.
                    let continues_bold = pieces.last().is_some_and(|p| {
                        p.line == cur_line && p.bold && (p.x + p.width - cur_x).abs() < 0.01
                    });
                    let tentative_w = base_w
                        + if run.bold && !continues_bold {
                            BOLD_OVERHANG_PX
                        } else {
                            0.0
                        };

                    if line_has_content && !is_ws && cur_x + tentative_w > max_width {
                        flush_line(
                            &mut lines,
                            &mut cur_x,
                            &mut cur_line,
                            &mut cur_line_height,
                            &mut cur_quote_depth,
                            &mut cur_code_block,
                            &mut line_has_content,
                        );
                        cur_x = quote_pad + bullet_pad + code_block_pad;
                        cur_quote_depth = run.quote_depth;
                        cur_code_block = run.code_block;
                    }

                    let piece_x = cur_x;
                    let bold_overhang = apply_bold_tail_overhang(
                        &mut pieces,
                        &mut cur_x,
                        cur_line,
                        piece_x,
                        run.bold,
                    );
                    let w = base_w + bold_overhang;

                    if !line_has_content && is_ws {
                        // Don't carry bold overhang for dropped leading whitespace.
                        if bold_overhang > 0.0 {
                            if let Some(prev) = pieces.last_mut() {
                                if prev.bold
                                    && prev.bold_overhang > 0.0
                                    && prev.line == cur_line
                                    && (prev.x + prev.width - cur_x).abs() < 0.01
                                {
                                    prev.width -= prev.bold_overhang;
                                    cur_x -= prev.bold_overhang;
                                    prev.bold_overhang = 0.0;
                                }
                            }
                        }
                        plain_text.push_str(tok);
                        char_cursor += tok_chars;
                        continue;
                    }

                    cur_line_height = cur_line_height.max(lh);
                    let text_h = run_font.line_height(px);
                    plain_text.push_str(tok);
                    pieces.push(LaidOutPiece {
                        run_index: run_idx,
                        line: cur_line,
                        x: cur_x,
                        y_offset: (cur_line_height - text_h) * 0.5,
                        width: w,
                        height: text_h,
                        px,
                        text: tok.to_owned(),
                        layout: Some(tl),
                        formula: None,
                        char_start: char_cursor,
                        char_end: char_cursor + tok_chars,
                        icon: None,
                        is_rule: false,
                        bullet: false,
                        code_block: run.code_block,
                        code: run.code,
                        bold: run.bold,
                        bold_overhang,
                        italic: run.italic,
                        underline: run.underline || run.link.is_some(),
                        strikethrough: run.strikethrough,
                        syntax: run.syntax,
                        color: run.color,
                        tone: run.tone,
                        link: run.link.clone(),
                    });
                    cur_x += w;
                    char_cursor += tok_chars;
                    line_has_content = true;
                }
            }
        }

        if line_has_content || lines.is_empty() {
            flush_line(
                &mut lines,
                &mut cur_x,
                &mut cur_line,
                &mut cur_line_height,
                &mut cur_quote_depth,
                &mut cur_code_block,
                &mut line_has_content,
            );
        }

        let text_h = font.line_height(base_px);
        let above = font.layout_shared("x", base_px, &single_opts).lines.first().map_or(text_h, |line| line.baseline);
        let strut = Vec2::new(above, text_h - above) + Vec2::splat((base_lh - text_h) * 0.5);
        for on_line in pieces.chunk_by_mut(|a, b| a.line == b.line) {
            let line = &mut lines[on_line[0].line];
            if on_line.iter().any(|piece| piece.formula.is_some()) {
                line.height = stand_on_baseline(on_line, strut, self.line_spacing.max(1.0));
                continue;
            }
            for piece in on_line {
                if !piece.is_rule && !piece.bullet {
                    piece.y_offset = (line.height - piece.height) * 0.5;
                }
            }
        }

        let mut total_w = lines.iter().map(|l| l.width).fold(0.0f32, f32::max);
        // A formula with a line for itself has some air around it and stands in the middle.
        let room = if max_width.is_finite() { max_width } else { total_w };
        for piece in &mut pieces {
            let is_display = self.runs[piece.run_index].formula.as_ref().is_some_and(|latex| latex.is_display);
            if piece.formula.is_some() && is_display {
                let air = (base_lh * 0.4).round();
                piece.y_offset += air;
                lines[piece.line].height += air * 2.0;
                if self.align.factor().x == 0.0 {
                    piece.x += ((room - piece.x - piece.width) * 0.5).max(0.0);
                    total_w = total_w.max(piece.x + piece.width);
                }
            }
        }
        let mut top = 0.0;
        for line in &mut lines {
            line.top = top;
            top += line.height;
        }

        let total_h = lines.last().map_or(base_lh, |l| l.top + l.height);
        RichLayout {
            pieces,
            lines,
            size: Vec2::new(total_w, total_h),
            plain_len: char_cursor,
            plain_text,
        }
    }

    pub fn line_count(&self, font: &Font, width: f32) -> usize {
        let max = if self.wrap && width > 0.0 {
            (width - self.padding.horizontal()).max(1.0)
        } else {
            f32::INFINITY
        };
        self.layout_cached(font, max).lines.len()
    }

    pub fn hit_test_char(&self, font: &Font, bounds: Rect, point: Vec2) -> usize {
        let content = bounds.inset(self.padding);
        let max_w = if self.wrap {
            content.width.max(1.0)
        } else {
            f32::INFINITY
        };
        let layout = self.layout_cached(font, max_w);
        if layout.lines.is_empty() {
            return 0;
        }
        let scroll = self.clamped_scroll(&layout, content);
        let origin = self.layout_origin(&layout, content) - Vec2::new(0.0, scroll);
        let align_x = self.align.factor().x;
        let rel_y = point.y - origin.y;

        let line_idx = layout
            .lines
            .iter()
            .position(|l| rel_y <= l.top + l.height)
            .unwrap_or(layout.lines.len() - 1);
        let line = &layout.lines[line_idx];
        let shift = (layout.size.x - line.width) * align_x;
        let local_x = point.x - (origin.x + shift);

        let mut last_on_line = 0usize;
        let mut had_piece = false;

        for piece in layout
            .pieces
            .iter()
            .filter(|p| p.line == line_idx && !p.text.is_empty())
        {
            had_piece = true;
            last_on_line = piece.char_end;
            if piece.formula.is_some() && local_x <= piece.x + piece.width {
                // A formula is one thing, so there is only a place before and one behind it.
                let is_before = local_x < piece.x + piece.width * 0.5;
                return if is_before { piece.char_start } else { piece.char_end };
            }
            if local_x <= piece.x + piece.width
                && let Some(tl) = &piece.layout
            {
                let pad_x = if piece.code && !piece.code_block {
                    3.0
                } else {
                    0.0
                };
                let hit = tl.hit(Vec2::new((local_x - piece.x - pad_x).max(0.0), 0.0));
                return piece.char_start + byte_to_char(&piece.text, hit.index);
            }
        }
        if had_piece {
            last_on_line
        } else {
            layout.plain_len
        }
    }

    fn word_range_at(&self, font: &Font, bounds: Rect, char_idx: usize) -> (usize, usize) {
        let content = bounds.inset(self.padding);
        let max_w = if self.wrap {
            content.width.max(1.0)
        } else {
            f32::INFINITY
        };
        let layout = self.layout_cached(font, max_w);
        let is_there = |piece: &&LaidOutPiece| (piece.char_start..=piece.char_end).contains(&char_idx);
        if let Some(piece) = layout.pieces.iter().filter(|piece| piece.formula.is_some()).find(is_there) {
            return (piece.char_start, piece.char_end);
        }
        let byte = char_to_byte(&layout.plain_text, char_idx);
        for (start_b, word) in layout.plain_text.split_word_bound_indices() {
            let end_b = start_b + word.len();
            if byte >= start_b && byte <= end_b {
                return (
                    byte_to_char(&layout.plain_text, start_b),
                    byte_to_char(&layout.plain_text, end_b),
                );
            }
        }
        (char_idx, char_idx)
    }

    fn line_range_at(&self, font: &Font, bounds: Rect, char_idx: usize) -> (usize, usize) {
        let content = bounds.inset(self.padding);
        let max_w = if self.wrap {
            content.width.max(1.0)
        } else {
            f32::INFINITY
        };
        let layout = self.layout_cached(font, max_w);
        let mut line_start = 0usize;
        for line in layout.plain_text.split('\n') {
            let len = line.chars().count();
            let line_end = line_start + len;
            if char_idx <= line_end {
                return (line_start, line_end);
            }
            line_start = line_end + 1;
        }
        (0, layout.plain_len)
    }
}

/// What painting a [`RichText`] reads of the widget's [`Paint`], so it can run into a recording as well.
struct RichPaint<'a> {
    font: &'a Font,
    theme: &'a Theme,
    bounds: Rect,
    scale: f32,
    focused: bool,
    enabled: bool,
    time: f64,
}

impl RichText {
    /// Whether any inline icon is drawn in motion (`$(sync~spin)`, `$(spinner)`), which needs a frame every tick.
    fn has_animated_icons(&self) -> bool {
        self.runs
            .iter()
            .filter_map(|run| run.icon.as_deref())
            .any(|name| {
                let (base, motion) = split_icon_name(name);
                motion.is_some_and(|m| m != IconMotion::None)
                    || crate::display::DrawnIcon::named(base).is_some()
            })
    }

    /// Seconds on the shared icon clock for this text: its own, never behind the shared clock.
    fn icon_time(&self) -> f64 {
        self.icon_elapsed.max(icon_clock())
    }

    fn paint_into<D: Draw2D>(&self, canvas: &mut D, ctx: &RichPaint<'_>) {
        let content = ctx.bounds.inset(self.padding);
        if content.is_empty() {
            return;
        }
        let max_w = if self.wrap {
            content.width.max(1.0)
        } else {
            f32::INFINITY
        };
        let layout = self.layout_cached(ctx.font, max_w);
        let scroll = self.clamped_scroll(&layout, content);
        let origin = self.layout_origin(&layout, content) - Vec2::new(0.0, scroll);
        let align_x = self.align.factor().x;
        let base_ink = self.color.unwrap_or_else(|| {
            if self.muted {
                ctx.theme.quiet()
            } else {
                ctx.theme.ink()
            }
        });
        let base_ink = disabled_color(base_ink, ctx.enabled);
        let mono = Font::mono();
        let skin = crate::widget::current_skin();
        let sel = self.selection();
        let focused_url = self
            .focused_link
            .and_then(|idx| self.distinct_links().into_iter().nth(idx));

        canvas.clipped(ctx.bounds, |canvas| {
            // Code block backgrounds and quote bars behind text.
            for line in &layout.lines {
                let line_top = origin.y + line.top;
                if line_top + line.height < ctx.bounds.top() || line_top > ctx.bounds.bottom() {
                    continue;
                }
                if line.code_block {
                    let bg = Rect::new(
                        origin.x,
                        line_top,
                        content.width.max(line.width),
                        line.height,
                    );
                    canvas.fill_rect(bg, ctx.theme.field());
                }
                if line.quote_depth > 0 {
                    for d in 0..line.quote_depth {
                        let bx = origin.x + d as f32 * 10.0 + 2.0;
                        let bar = Rect::new(bx, line_top + 1.0, 2.5, (line.height - 2.0).max(1.0));
                        canvas.rounded_rect(
                            bar,
                            1.0,
                            ctx.theme.accent.with_alpha(0.75 - d as f32 * 0.15),
                        );
                    }
                }
            }

            // Coalesce contiguous inline-code pieces from the same run on the same visual line
            // into one continuous rounded pill before painting piece text.
            let mut active_code: Option<(usize, usize, Rect)> = None;
            let flush_code = |canvas: &mut D, active: &mut Option<(usize, usize, Rect)>| {
                if let Some((_, _, rect)) = active.take() {
                    let pill = rect.expand(1.5);
                    canvas.rounded_rect(pill, 4.0, ctx.theme.field());
                }
            };
            for piece in &layout.pieces {
                let line = &layout.lines[piece.line];
                let line_top = origin.y + line.top;
                if line_top + line.height < ctx.bounds.top() || line_top > ctx.bounds.bottom() {
                    flush_code(canvas, &mut active_code);
                    continue;
                }
                if piece.code && !piece.code_block && !piece.is_rule && !piece.bullet {
                    let shift = (layout.size.x - line.width) * align_x;
                    let rect = Rect::new(
                        origin.x + shift + piece.x,
                        line_top + piece.y_offset,
                        piece.width,
                        piece.height,
                    );
                    match &mut active_code {
                        Some((cur_line, cur_run, cur_rect))
                            if *cur_line == piece.line && *cur_run == piece.run_index =>
                        {
                            let min_x = cur_rect.x.min(rect.x);
                            let min_y = cur_rect.y.min(rect.y);
                            let max_x = cur_rect.right().max(rect.right());
                            let max_y = cur_rect.bottom().max(rect.bottom());
                            *cur_rect = Rect::new(min_x, min_y, max_x - min_x, max_y - min_y);
                        }
                        _ => {
                            flush_code(canvas, &mut active_code);
                            active_code = Some((piece.line, piece.run_index, rect));
                        }
                    }
                } else {
                    flush_code(canvas, &mut active_code);
                }
            }
            flush_code(canvas, &mut active_code);

            for piece in &layout.pieces {
                let line = &layout.lines[piece.line];
                let line_top = origin.y + line.top;
                if line_top + line.height < ctx.bounds.top() || line_top > ctx.bounds.bottom() {
                    continue;
                }
                let shift = (layout.size.x - line.width) * align_x;
                let px_x = origin.x + shift + piece.x;
                let px_y = line_top + piece.y_offset;
                let piece_rect = Rect::new(px_x, px_y, piece.width, piece.height);

                if piece.is_rule {
                    canvas.fill_rect(
                        Rect::new(origin.x, px_y, content.width, 1.0),
                        ctx.theme.line(),
                    );
                    continue;
                }
                if piece.bullet {
                    canvas.circle(piece_rect.center(), 2.3, ctx.theme.quiet());
                    continue;
                }

                if piece.formula.is_some()
                    && sel.is_some_and(|(from, to)| piece.char_end > from && piece.char_start < to)
                {
                    canvas.fill_rect(piece_rect.expand(1.0), ctx.theme.selection);
                }

                // Grapheme-cluster selection highlight behind text slice.
                if let Some((slo, shi)) = sel
                    && piece.char_end > slo
                    && piece.char_start < shi
                    && let Some(tl) = &piece.layout
                {
                    let c0 = slo.saturating_sub(piece.char_start);
                    let c1 = shi - piece.char_start;
                    let b0 = char_to_byte(&piece.text, c0);
                    let b1 = char_to_byte(&piece.text, c1);
                    if b1 > b0 {
                        let pad_x = if piece.code && !piece.code_block {
                            3.0
                        } else {
                            0.0
                        };
                        canvas.draw_selection(
                            tl,
                            b0..b1,
                            Vec2::new(px_x + pad_x, px_y),
                            ctx.theme.selection,
                        );
                    }
                }

                let mut ink = if let Some(c) = piece.color {
                    c
                } else if let Some(kind) = piece.syntax {
                    syntax_color(ctx.theme, kind)
                } else if piece.link.is_some() {
                    ctx.theme.link()
                } else if let Some(tone) = piece.tone {
                    ctx.theme.tone(tone)
                } else {
                    base_ink
                };
                ink = disabled_color(ink, ctx.enabled);

                let is_hovered = piece
                    .link
                    .as_ref()
                    .is_some_and(|u| self.hovered_link.as_deref() == Some(u.as_str()));
                let is_focused_link = ctx.focused
                    && piece
                        .link
                        .as_ref()
                        .is_some_and(|u| focused_url.as_deref() == Some(u.as_str()));

                if is_hovered || is_focused_link {
                    canvas.rounded_rect(piece_rect.expand(1.5), 3.0, ctx.theme.filled());
                }

                if let Some(ch) = piece.icon {
                    let icon_px = piece.width.min(piece.height).max(1.0);
                    let motion = self
                        .runs
                        .get(piece.run_index)
                        .and_then(|run| run.icon.as_deref())
                        .and_then(|name| split_icon_name(name).1)
                        .unwrap_or_default();
                    let pose = icon_pose(motion, ctx.time);
                    let side = Vec2::splat(icon_px);
                    let rect = Rect::from_min_size(piece_rect.center() - side * 0.5, side);
                    let ink = ink.with_alpha(ink.a * pose.alpha);
                    if let Some(scope) = &skin
                        && let Some(name) = self.runs[piece.run_index].icon.as_deref()
                    {
                        let state = crate::skin::SkinState::Normal;
                        let name = split_icon_name(name).0;
                        let tint = Color::WHITE.with_alpha(ink.a);
                        let drew = match scope.pack.as_deref() {
                            Some(pack) => scope
                                .renderer
                                .draw_pack(canvas, pack, name, state, rect, tint),
                            None => scope.renderer.draw(canvas, name, state, rect, tint),
                        };
                        if drew {
                            continue;
                        }
                    }
                    if pose == IconPose::REST {
                        paint_icon_glyph(canvas, ch, rect, ink, ctx.scale, ctx.time);
                    } else {
                        let center = rect.center();
                        let xform = Affine2::from_translation(center + pose.offset * icon_px)
                            * Affine2::from_scale_angle_translation(
                                Vec2::splat(pose.scale),
                                pose.rotation,
                                Vec2::ZERO,
                            )
                            * Affine2::from_translation(-center);
                        canvas.transformed(xform, |c| {
                            paint_icon_glyph(c, ch, rect, ink, ctx.scale, ctx.time);
                        });
                    }
                    continue;
                }

                if let Some(formula) = &piece.formula {
                    let at = Vec2::new(px_x, px_y + formula.ascent());
                    formula.paint(canvas, at, ink, ctx.scale.max(1.0));
                }

                if let Some(tl) = &piece.layout {
                    let draw_pos = Vec2::new(
                        px_x + if piece.code && !piece.code_block {
                            3.0
                        } else {
                            0.0
                        },
                        px_y,
                    );
                    let run_font = if piece.code || piece.code_block {
                        &mono
                    } else {
                        ctx.font
                    };
                    let slanted = piece.italic.then(|| run_font.slanted());
                    let run_font = slanted.as_ref().unwrap_or(run_font);
                    let scale = ctx.scale.max(1.0);
                    canvas.draw_shared_text(run_font, tl, draw_pos, piece.px, scale, ink);
                    if piece.bold {
                        let second = draw_pos + Vec2::new(BOLD_OVERHANG_PX, 0.0);
                        let ink = ink.with_alpha(ink.a * 0.6);
                        canvas.draw_shared_text(run_font, tl, second, piece.px, scale, ink);
                    }
                }

                if piece.underline {
                    let thickness = if is_hovered || is_focused_link {
                        1.5
                    } else {
                        1.0
                    };
                    let uy = px_y + piece.height - 1.5;
                    canvas.fill_rect(Rect::new(px_x, uy, piece.width, thickness), ink);
                }

                if piece.strikethrough {
                    let sy = px_y + piece.height * 0.52;
                    canvas.fill_rect(Rect::new(px_x, sy, piece.width, 1.0), ink);
                }
            }

            // Slim vertical scrollbar when content overflows bounds.
            let max_scroll = (layout.size.y - content.height).max(0.0);
            if max_scroll > 0.5 && content.height > 12.0 {
                let track_h = (ctx.bounds.height - 4.0).max(0.0);
                if track_h > 0.5 {
                    let track = Rect::new(
                        ctx.bounds.right() - SCROLLBAR_W - 2.0,
                        ctx.bounds.y + 2.0,
                        SCROLLBAR_W,
                        track_h,
                    );
                    let raw_thumb = content.height / layout.size.y * track_h;
                    let thumb_h = raw_thumb.clamp(18.0_f32.min(track_h), track_h);
                    let thumb_y = track.y + (scroll / max_scroll) * (track_h - thumb_h);
                    let thumb = Rect::new(track.x, thumb_y, track.width, thumb_h);
                    parts::scroll(canvas, ctx.theme, thumb, State::Rest);
                }
            }
        });
    }
}

impl Widget for RichText {
    fn focusable(&self) -> bool {
        self.selectable || self.has_links()
    }

    fn tooltip_at(&self, _bounds: Rect, _point: Vec2) -> Option<String> {
        self.hovered_mistake.clone()
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        let max_w = if self.wrap && available.x.is_finite() && available.x > 0.0 {
            (available.x - self.padding.horizontal()).max(1.0)
        } else {
            f32::INFINITY
        };
        let layout = self.layout_cached(font, max_w);
        layout.size + self.padding.size()
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if !ctx.hovered && self.hovered_link.is_some() {
            self.hovered_link = None;
            ctx.redraw();
        }
        if !ctx.hovered {
            self.hovered_mistake = None;
        }
        if dt > 0.0 && self.has_animated_icons() {
            advance_icon_clock(&mut self.icon_elapsed, dt);
            ctx.redraw();
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.inset(self.padding).is_empty() {
            return;
        }
        // Painted again on any change that shows: the text's own revision, what is drawn over it (selection, link
        // under the pointer, the scroll) and the public styling fields, which a setter cannot see. The size, scale,
        // font, theme and interaction flags are in the context. An icon in motion is another picture every frame.
        let time = self.icon_time();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        {
            use std::hash::Hash;
            self.revision.hash(&mut hasher);
            for v in [
                self.font_size,
                self.line_spacing,
                self.scroll_y,
                self.padding.left,
                self.padding.top,
                self.padding.right,
                self.padding.bottom,
                self.align.factor().x,
                self.align.factor().y,
            ] {
                (v + 0.0).to_bits().hash(&mut hasher);
            }
            (self.wrap, self.muted, self.trim as u8).hash(&mut hasher);
            self.color.map(|c| c.to_packed()).hash(&mut hasher);
            self.selection.hash(&mut hasher);
            self.hovered_link.hash(&mut hasher);
            self.focused_link.hash(&mut hasher);
            if self.has_animated_icons() {
                time.to_bits().hash(&mut hasher);
            }
        }
        let revision = std::hash::Hasher::finish(&hasher);
        let context = PaintContext::of(ctx)
            .with(&Font::mono().id())
            .with(&Font::icons().id());
        let args = RichPaint {
            font: ctx.font,
            theme: ctx.theme,
            bounds: ctx.bounds,
            scale: ctx.scale,
            focused: ctx.focused,
            enabled: ctx.enabled,
            time,
        };
        // A skin can change without changing the document revision.
        if self.runs.iter().any(|run| run.icon.is_some()) && crate::widget::current_skin().is_some()
        {
            self.paint_into(ctx.canvas, &args);
            return;
        }
        self.paint_cache
            .paint(ctx.canvas, revision, &context, |list| {
                self.paint_into(list, &args);
            });
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        match &event.event {
            InputEvent::Scroll(Scroll { .. }) if ctx.bounds.contains(event.mouse) => {
                if let InputEvent::Scroll(scroll) = event.event {
                    let max = self.max_scroll(&ctx.font, ctx.bounds);
                    if max > 0.0 {
                        let dy = -scroll.pixels(ctx.bounds.size()).y;
                        let next = (self.scroll_y + dy).clamp(0.0, max);
                        if (next - self.scroll_y).abs() > 0.01 {
                            self.scroll_y = next;
                            ctx.redraw();
                            ctx.consume();
                        }
                    }
                }
            }
            InputEvent::Pointer(p) => match p.phase {
                Phase::Move => {
                    let hit = self.link_at(&ctx.font, ctx.bounds, p.position);
                    if hit != self.hovered_link {
                        self.hovered_link = hit;
                        ctx.redraw();
                    }
                    self.hovered_mistake = self.mistake_at(&ctx.font, ctx.bounds, p.position);
                    if self.selecting {
                        let idx = self.hit_test_char(&ctx.font, ctx.bounds, p.position);
                        if self.click_streak == 2 {
                            let (ws, we) = self.word_range_at(&ctx.font, ctx.bounds, idx);
                            if let Some(anchor) = self.drag_anchor {
                                let (as_, ae) = self.word_range_at(&ctx.font, ctx.bounds, anchor);
                                self.selection = Some(if ws < as_ { (ae, ws) } else { (as_, we) });
                            }
                        } else if self.click_streak >= 3 {
                            let (ls, le) = self.line_range_at(&ctx.font, ctx.bounds, idx);
                            if let Some(anchor) = self.drag_anchor {
                                let (as_, ae) = self.line_range_at(&ctx.font, ctx.bounds, anchor);
                                self.selection = Some(if ls < as_ { (ae, ls) } else { (as_, le) });
                            }
                        } else if let Some(anchor) = self.drag_anchor {
                            self.selection = Some((anchor, idx));
                        }
                        ctx.redraw();
                    }
                }
                Phase::Down if p.button == MouseButton::Left && ctx.bounds.contains(p.position) => {
                    self.pressed_link = self.link_at(&ctx.font, ctx.bounds, p.position);
                    if (0.0..=0.4).contains(&(event.time - self.last_click_time))
                        && p.position.distance_squared(self.last_click_pos) <= 36.0
                    {
                        self.click_streak = (self.click_streak + 1).min(3);
                    } else {
                        self.click_streak = 1;
                    }
                    self.last_click_time = event.time;
                    self.last_click_pos = p.position;

                    if self.selectable {
                        let idx = self.hit_test_char(&ctx.font, ctx.bounds, p.position);
                        self.drag_anchor = Some(idx);
                        self.selecting = true;
                        self.selection = match self.click_streak {
                            2 => Some(self.word_range_at(&ctx.font, ctx.bounds, idx)),
                            3 => Some(self.line_range_at(&ctx.font, ctx.bounds, idx)),
                            _ => Some((idx, idx)),
                        };
                    }
                    if self.focusable() {
                        ctx.focus();
                        ctx.capture();
                        ctx.consume();
                        ctx.redraw();
                    }
                }
                Phase::Up if p.button == MouseButton::Left => {
                    let was_dragging =
                        self.click_streak <= 1 && self.selection().is_some_and(|(a, b)| b > a);
                    self.selecting = false;
                    ctx.release();
                    if let Some(pressed) = self.pressed_link.take()
                        && !was_dragging
                        && self.link_at(&ctx.font, ctx.bounds, p.position).as_deref()
                            == Some(pressed.as_str())
                    {
                        ctx.emit(Action::Custom(pressed));
                        ctx.consume();
                    }
                    ctx.redraw();
                }
                Phase::Cancel => {
                    self.selecting = false;
                    self.pressed_link = None;
                    ctx.release();
                }
                _ => {}
            },
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => match key {
                Key::C if event.modifiers.primary() && self.selectable => {
                    let selected = self.selected_text();
                    if !selected.is_empty() {
                        ctx.copy_text(selected);
                        ctx.consume();
                    }
                }
                Key::A if event.modifiers.primary() && self.selectable => {
                    self.select_all();
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Escape => {
                    self.clear_selection();
                    self.focused_link = None;
                    ctx.redraw();
                }
                Key::Right | Key::Down if self.has_links() => {
                    let count = self.distinct_links().len();
                    if count > 0 {
                        self.focused_link = Some(self.focused_link.map_or(0, |i| (i + 1) % count));
                        ctx.redraw();
                        ctx.consume();
                    }
                }
                Key::Left | Key::Up if self.has_links() => {
                    let count = self.distinct_links().len();
                    if count > 0 {
                        self.focused_link = Some(match self.focused_link {
                            Some(0) | None => count - 1,
                            Some(i) => i - 1,
                        });
                        ctx.redraw();
                        ctx.consume();
                    }
                }
                Key::Enter | Key::KeypadEnter | Key::Space => {
                    let links = self.distinct_links();
                    if let Some(url) = self.focused_link.and_then(|i| links.get(i)) {
                        ctx.emit(Action::Custom(url.clone()));
                        ctx.consume();
                    }
                }
                Key::PageDown => {
                    let max = self.max_scroll(&ctx.font, ctx.bounds);
                    if max > 0.0 {
                        self.scroll_y = (self.scroll_y + ctx.bounds.height * 0.85).min(max);
                        ctx.redraw();
                        ctx.consume();
                    }
                }
                Key::PageUp => {
                    if self.scroll_y > 0.0 {
                        self.scroll_y = (self.scroll_y - ctx.bounds.height * 0.85).max(0.0);
                        ctx.redraw();
                        ctx.consume();
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
}

#[derive(Clone, Debug)]
struct TagStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
    code: bool,
    color: Option<Color>,
    tone: Option<Tone>,
    scale: f32,
    link: Option<String>,
    quote_depth: u8,
    bullet: bool,
}

impl Default for TagStyle {
    fn default() -> Self {
        Self {
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            code: false,
            color: None,
            tone: None,
            scale: 1.0,
            link: None,
            quote_depth: 0,
            bullet: false,
        }
    }
}

impl TagStyle {
    fn to_run(&self, text: String) -> TextRun {
        TextRun {
            text,
            color: self.color,
            tone: self.tone,
            scale: self.scale,
            bold: self.bold,
            italic: self.italic,
            underline: self.underline || self.link.is_some(),
            strikethrough: self.strikethrough,
            code: self.code,
            code_block: false,
            syntax: None,
            link: self.link.clone(),
            icon: None,
            formula: None,
            quote_depth: self.quote_depth,
            bullet: self.bullet,
            is_rule: false,
        }
    }
}

fn parse_named_color(spec: &str) -> (Option<Color>, Option<Tone>) {
    let s = spec.trim();
    if let Some(hex) = s.strip_prefix('#') {
        let parsed = match hex.len() {
            3 => {
                let b = hex.as_bytes();
                let r = u8::from_str_radix(&format!("{}{}", b[0] as char, b[0] as char), 16).ok();
                let g = u8::from_str_radix(&format!("{}{}", b[1] as char, b[1] as char), 16).ok();
                let bl = u8::from_str_radix(&format!("{}{}", b[2] as char, b[2] as char), 16).ok();
                match (r, g, bl) {
                    (Some(r), Some(g), Some(bl)) => Some(Color::rgb8(r, g, bl)),
                    _ => None,
                }
            }
            6 => u32::from_str_radix(hex, 16).ok().map(|v| {
                Color::rgb8(
                    ((v >> 16) & 0xff) as u8,
                    ((v >> 8) & 0xff) as u8,
                    (v & 0xff) as u8,
                )
            }),
            8 => u32::from_str_radix(hex, 16).ok().map(|v| {
                Color::rgba8(
                    ((v >> 24) & 0xff) as u8,
                    ((v >> 16) & 0xff) as u8,
                    ((v >> 8) & 0xff) as u8,
                    (v & 0xff) as u8,
                )
            }),
            _ => None,
        };
        return (parsed, None);
    }
    match s.to_ascii_lowercase().as_str() {
        "accent" | "highlight" => (None, Some(Tone::Accent)),
        "success" | "green" => (None, Some(Tone::Success)),
        "warning" | "amber" => (None, Some(Tone::Warning)),
        "danger" | "error" | "red" => (None, Some(Tone::Danger)),
        "info" | "blue" => (None, Some(Tone::Info)),
        "text" | "neutral" => (None, Some(Tone::Neutral)),
        "yellow" => (Some(Color::rgb8(245, 200, 66)), None),
        "orange" => (Some(Color::rgb8(255, 148, 64)), None),
        "purple" => (Some(Color::rgb8(178, 132, 255)), None),
        "cyan" => (Some(Color::rgb8(80, 210, 225)), None),
        "pink" => (Some(Color::rgb8(250, 130, 180)), None),
        "white" => (Some(Color::WHITE), None),
        "black" => (Some(Color::BLACK), None),
        "grey" | "gray" => (Some(Color::rgb8(150, 155, 165)), None),
        _ => (None, None),
    }
}

fn is_md_rule(trimmed: &str) -> bool {
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !matches!(first, '-' | '*' | '_') {
        return false;
    }
    let mut count = 1usize;
    for ch in chars {
        if ch == first {
            count += 1;
        } else if ch != ' ' {
            return false;
        }
    }
    count >= 3
}

fn push_highlighted_code_block(code_lines: &[&str], lang: &str, out: &mut Vec<TextRun>) {
    let joined = code_lines.join("\n");
    let highlighter = horizon_syntax::Language::from_fence_info(lang).map(Highlighter::new);
    if let Some(hl) = highlighter {
        let result = hl.highlight(&joined);
        for (line_idx, line) in code_lines.iter().enumerate() {
            if let Some(spans) = result.line(line_idx)
                && !spans.is_empty()
            {
                let mut at = 0usize;
                for span in spans {
                    if span.start > at && span.start <= line.len() {
                        out.push(TextRun {
                            text: line[at..span.start].to_owned(),
                            code_block: true,
                            scale: 0.92,
                            ..TextRun::default()
                        });
                    }
                    let end = (span.start + span.length).min(line.len());
                    if end > span.start {
                        out.push(TextRun {
                            text: line[span.start..end].to_owned(),
                            code_block: true,
                            syntax: Some(span.kind),
                            scale: 0.92,
                            ..TextRun::default()
                        });
                        at = end;
                    }
                }
                if at < line.len() {
                    out.push(TextRun {
                        text: line[at..].to_owned(),
                        code_block: true,
                        scale: 0.92,
                        ..TextRun::default()
                    });
                }
            } else {
                out.push(TextRun {
                    text: (*line).to_owned(),
                    code_block: true,
                    scale: 0.92,
                    ..TextRun::default()
                });
            }
            if line_idx + 1 < code_lines.len() {
                out.push(TextRun {
                    text: "\n".to_owned(),
                    code_block: true,
                    scale: 0.92,
                    ..TextRun::default()
                });
            }
        }
    } else {
        out.push(TextRun {
            text: joined,
            code_block: true,
            scale: 0.92,
            ..TextRun::default()
        });
    }
}

fn parse_rich_source(source: &str, markdown: bool) -> (Vec<TextRun>, markdown::Index) {
    let mut index = markdown::Index::default();
    let mut runs = Vec::new();
    if !markdown {
        parse_inline_tags(
            source,
            TagStyle::default(),
            false,
            &mut runs,
            &Default::default(),
        );
        return (runs, index);
    }

    let raw_lines: Vec<&str> = markdown::without_header(source)
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let mut i = 0usize;
    let references = markdown::references(&raw_lines);
    while i < raw_lines.len() {
        let raw_line = raw_lines[i];
        let trimmed = raw_line.trim_start();

        if let Some((fence, lang)) = markdown::fence(trimmed) {
            let is_math = lang == "math" && cfg!(feature = "formulas");
            index.fences += usize::from(!is_math);
            i += 1;
            let mut block_lines = Vec::new();
            while i < raw_lines.len() && !markdown::ends(raw_lines[i].trim_start(), fence) {
                block_lines.push(raw_lines[i]);
                i += 1;
            }
            if i < raw_lines.len() {
                i += 1;
            }
            if is_math {
                runs.push(TextRun::formula(block_lines.join("\n"), true));
            } else {
                push_highlighted_code_block(&block_lines, lang, &mut runs);
            }
            if i < raw_lines.len() {
                runs.push(TextRun::new("\n"));
            }
            continue;
        }

        // Lines that a formula goes over are one line, whatever else each of them could be.
        let unquoted: Vec<&str>;
        let ahead = if trimmed.starts_with('>') && trimmed.contains(['$', '\\']) {
            unquoted = raw_lines[i..].iter().map_while(|line| line.trim_start().strip_prefix('>')).collect();
            &unquoted[..]
        } else {
            &raw_lines[i..]
        };
        let count = formulas::shown_together(ahead).max(1);
        let joined;
        let mut content = raw_line;
        if count > 1 {
            joined = [raw_line].iter().chain(&ahead[1..count]).copied().collect::<Vec<_>>().join("\n");
            content = &joined;
            i += count - 1;
        }
        let is_formula = count > 1 || formulas::shown_at(trimmed, None).is_some_and(|found| found.is_display);

        if markdown::definition(raw_line).is_some() {
            i += 1;
            continue;
        }
        if let Some(code) = raw_line
            .strip_prefix("    ")
            .or_else(|| raw_line.strip_prefix('\t'))
            .filter(|_| !is_formula)
        {
            push_highlighted_code_block(&[code], "", &mut runs);
            i += 1;
            if i < raw_lines.len() {
                runs.push(TextRun::new("\n"));
            }
            continue;
        }
        if is_md_rule(trimmed) {
            runs.push(TextRun {
                is_rule: true,
                ..TextRun::default()
            });
            i += 1;
            continue;
        }

        let mut base = TagStyle::default();

        while let Some(rest) = content.trim_start().strip_prefix('>') {
            base.quote_depth = base.quote_depth.saturating_add(1);
            content = rest.strip_prefix(' ').unwrap_or(rest);
        }

        let mut heading = false;
        let trimmed_content = content.trim_start();
        let hashes = trimmed_content.bytes().take_while(|b| *b == b'#').count();
        if (1..=6).contains(&hashes) && trimmed_content.as_bytes().get(hashes) == Some(&b' ') {
            base.bold = true;
            base.scale = match hashes {
                1 => 1.5,
                2 => 1.3,
                3 => 1.15,
                _ => 1.0,
            };
            heading = true;
            content = trimmed_content[hashes + 1..].trim_end();
            let without_hashes = content.trim_end_matches('#');
            if without_hashes.ends_with(' ') {
                content = without_hashes.trim_end();
            }
        } else if !trimmed_content.is_empty()
            && let Some(rule) = raw_lines.get(i + 1).map(|s| s.trim())
            && rule.len() >= 2
            && (rule.bytes().all(|b| b == b'=') || rule.bytes().all(|b| b == b'-'))
        {
            heading = true;
            base.bold = true;
            base.scale = if rule.starts_with('=') { 1.5 } else { 1.3 };
            i += 1;
        } else if let Some(rest) = trimmed_content
            .strip_prefix("- ")
            .or_else(|| trimmed_content.strip_prefix("* "))
            .or_else(|| trimmed_content.strip_prefix("+ "))
        {
            base.bullet = true;
            content = rest;
        }

        let start_len = runs.len();
        if base.quote_depth > 0
            && let Some(kind) = content.strip_prefix("[!").and_then(|s| s.strip_suffix(']'))
            && matches!(kind, "WARNING" | "NOTE" | "TIP" | "CAUTION" | "IMPORTANT")
        {
            base.bold = true;
            runs.push(base.to_run(format!("{}{}", &kind[..1], kind[1..].to_lowercase())));
        } else {
            parse_inline_tags(content, base.clone(), true, &mut runs, &references);
        }
        if heading {
            let title = runs[start_len..]
                .iter()
                .map(|r| r.text.as_str())
                .collect::<String>();
            index.headings.push((markdown::slug(&title), start_len));
        }
        if runs.len() == start_len {
            runs.push(base.to_run(String::new()));
        }
        if i + 1 < raw_lines.len() {
            runs.push(TextRun::new("\n"));
        }
        i += 1;
    }
    (runs, index)
}

/// The name in a `$(name)` that `text` begins with, if there is such an icon.
pub(crate) fn icon_at(text: &str) -> Option<&str> {
    let (name, _) = text.strip_prefix("$(")?.split_once(')')?;
    (!name.is_empty() && icon_known(name)).then_some(name)
}

fn parse_inline_tags(
    input: &str,
    base: TagStyle,
    markdown: bool,
    out: &mut Vec<TextRun>,
    references: &markdown::References,
) {
    let mut style = base.clone();
    let mut bold_depth = 0usize;
    let mut color_stack: Vec<(Option<Color>, Option<Tone>)> = Vec::new();
    let mut size_stack: Vec<f32> = Vec::new();
    let mut buf = String::new();
    let bytes = input.as_bytes();
    let mut i = 0usize;

    let flush = |buf: &mut String, style: &TagStyle, out: &mut Vec<TextRun>| {
        if !buf.is_empty() {
            out.push(style.to_run(std::mem::take(buf)));
        }
    };

    while i < bytes.len() {
        let before = input[..i].chars().next_back();
        if markdown
            && let Some(found) = formulas::shown_at(&input[i..], before)
        {
            flush(&mut buf, &style, out);
            let mut length = found.length;
            if found.is_display {
                // They would begin the next line.
                let behind = &input[i + length..];
                length += behind.len() - behind.trim_start_matches([' ', '\t']).len();
            }
            let formula = Latex { source: found.latex.to_owned(), is_display: found.is_display };
            let written = style.to_run(input[i..i + length].to_owned());
            out.push(TextRun { formula: Some(formula), code: false, ..written });
            i += length;
            continue;
        }

        // Backslash escape for markdown and Horizon inline tokens (\[, \$, \*, etc.)
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let next_ch = input[i + 1..].chars().next().unwrap();
            if markdown || matches!(next_ch, '[' | ']' | '$' | '\\') {
                buf.push(next_ch);
                i += 1 + next_ch.len_utf8();
                continue;
            }
        }

        // Inline $(icon) looked up on the real Codicon catalog; unknown names stay literal.
        if let Some(name) = icon_at(&input[i..]) {
            flush(&mut buf, &style, out);
            out.push(TextRun {
                icon: Some(name.to_owned()),
                color: style.color,
                tone: style.tone,
                scale: style.scale,
                link: style.link.clone(),
                quote_depth: style.quote_depth,
                ..TextRun::default()
            });
            i += 3 + name.len();
            continue;
        }

        if markdown {
            let tail = &input[i..];
            if bytes[i] == b'&'
                && let Some((ch, count)) = markdown::entity(tail)
            {
                buf.push(ch);
                i += count;
                continue;
            }
            if bytes[i] == b'<'
                && let Some((tag, _)) = tail.split_once('>')
            {
                match tag {
                    "<br" | "<br/" | "<br /" => buf.push('\n'),
                    "<kbd" | "</kbd" | "<sub" | "</sub" | "<sup" | "</sup" | "<mark" | "</mark" => {
                    }
                    _ => {
                        if style.link.is_none()
                            && let Some((url, n)) = markdown::auto_link(tail)
                        {
                            flush(&mut buf, &style, out);
                            let mut link = style.clone();
                            link.link = Some(url.to_owned());
                            link.underline = true;
                            out.push(link.to_run(url.to_owned()));
                            i += n;
                            continue;
                        }
                        buf.push('<');
                        i += 1;
                        continue;
                    }
                }
                i += tag.len() + 1;
                continue;
            }
            if style.link.is_none()
                && bytes[i] == b'h'
                && (i == 0
                    || !input[..i]
                        .chars()
                        .next_back()
                        .is_some_and(char::is_alphanumeric))
                && let Some((url, n)) = markdown::auto_link(tail)
            {
                flush(&mut buf, &style, out);
                let mut link = style.clone();
                link.link = Some(url.to_owned());
                link.underline = true;
                out.push(link.to_run(url.to_owned()));
                i += n;
                continue;
            }
            if let Some((label, rest)) = tail.strip_prefix('[').and_then(|s| s.split_once(']')) {
                if let Some(note) = label.strip_prefix('^') {
                    buf.push('[');
                    buf.push_str(note);
                    buf.push(']');
                    i += label.len() + 2;
                    continue;
                }
                let target = if let Some((value, remaining)) =
                    rest.strip_prefix('(').and_then(|s| s.split_once(')'))
                {
                    Some((markdown::destination(value), remaining))
                } else if let Some((key, remaining)) =
                    rest.strip_prefix('[').and_then(|s| s.split_once(']'))
                {
                    let key = if key.is_empty() { label } else { key };
                    references
                        .get(&key.to_lowercase())
                        .map(|url| (url.as_str(), remaining))
                } else {
                    None
                };
                if let Some((url, remaining)) = target {
                    flush(&mut buf, &style, out);
                    let mut link = style.clone();
                    link.link = Some(url.to_owned());
                    link.underline = true;
                    if link.color.is_none() && link.tone.is_none() {
                        link.tone = Some(Tone::Accent);
                    }
                    parse_inline_tags(label, link, true, out, references);
                    i = input.len() - remaining.len();
                    continue;
                }
                if input[..i]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_alphanumeric)
                    && matches!(label, "i" | "s" | "b" | "u")
                    && !rest.contains(&format!("[/{label}]"))
                {
                    buf.push_str(&tail[..label.len() + 2]);
                    i += label.len() + 2;
                    continue;
                }
            }
            if bytes[i] == 96
                && let Some((code, n)) = markdown::code(tail)
            {
                flush(&mut buf, &style, out);
                let mut inner = style.clone();
                inner.code = true;
                out.push(inner.to_run(code.to_owned()));
                i += n;
                continue;
            }
            if input[i..].starts_with("**")
                && let Some(end) = find_outside(&input[i + 2..], "**")
            {
                flush(&mut buf, &style, out);
                let mut inner = style.clone();
                inner.bold = true;
                parse_inline_tags(&input[i + 2..i + 2 + end], inner, true, out, references);
                i += 4 + end;
                continue;
            }
            if input[i..].starts_with("~~")
                && let Some(end) = find_outside(&input[i + 2..], "~~")
            {
                flush(&mut buf, &style, out);
                let mut inner = style.clone();
                inner.strikethrough = true;
                parse_inline_tags(&input[i + 2..i + 2 + end], inner, true, out, references);
                i += 4 + end;
                continue;
            }
            let is_in_a_word = bytes[i] == b'_' && before.is_some_and(char::is_alphanumeric);
            if (bytes[i] == b'*' || bytes[i] == b'_')
                && !is_in_a_word
                && let Some(end) = find_outside(&input[i + 1..], &input[i..=i])
                && end > 0
                && !input[i + 1..].starts_with(char::is_whitespace)
                && !input[i + 1..i + 1 + end].ends_with(char::is_whitespace)
            {
                flush(&mut buf, &style, out);
                let mut inner = style.clone();
                inner.italic = true;
                parse_inline_tags(&input[i + 1..i + 1 + end], inner, true, out, references);
                i += 2 + end;
                continue;
            }
        }

        // Square-bracket rich tags: [b], [/b], [color:#fff], [link:url], [icon:name], [reset], [/]
        if bytes[i] == b'['
            && let Some(rel_end) = input[i + 1..].find(']')
        {
            let tag = &input[i + 1..i + 1 + rel_end];
            let mut matched = true;
            match tag {
                "b" | "/b" => {
                    bold_depth = if tag == "b" {
                        bold_depth + 1
                    } else {
                        bold_depth.saturating_sub(1)
                    };
                    let bold = base.bold || bold_depth > 0;
                    // Redundant delimiters must not split a shaped word or ligature.
                    if style.bold != bold {
                        flush(&mut buf, &style, out);
                        style.bold = bold;
                    }
                }
                "i" => {
                    flush(&mut buf, &style, out);
                    style.italic = true;
                }
                "/i" => {
                    flush(&mut buf, &style, out);
                    style.italic = base.italic;
                }
                "u" => {
                    flush(&mut buf, &style, out);
                    style.underline = true;
                }
                "/u" => {
                    flush(&mut buf, &style, out);
                    style.underline = base.underline;
                }
                "s" => {
                    flush(&mut buf, &style, out);
                    style.strikethrough = true;
                }
                "/s" => {
                    flush(&mut buf, &style, out);
                    style.strikethrough = base.strikethrough;
                }
                "code" => {
                    flush(&mut buf, &style, out);
                    style.code = true;
                }
                "/code" => {
                    flush(&mut buf, &style, out);
                    style.code = base.code;
                }
                "/color" => {
                    flush(&mut buf, &style, out);
                    if let Some((c, t)) = color_stack.pop() {
                        style.color = c;
                        style.tone = t;
                    } else {
                        style.color = base.color;
                        style.tone = base.tone;
                    }
                }
                "/size" => {
                    flush(&mut buf, &style, out);
                    style.scale = size_stack.pop().unwrap_or(base.scale);
                }
                "/link" => {
                    flush(&mut buf, &style, out);
                    style.link = None;
                    style.underline = base.underline;
                }
                "reset" | "/" => {
                    flush(&mut buf, &style, out);
                    style = base.clone();
                    bold_depth = 0;
                    color_stack.clear();
                    size_stack.clear();
                }
                _ if tag.starts_with("color:") || tag.starts_with("color=") => {
                    flush(&mut buf, &style, out);
                    color_stack.push((style.color, style.tone));
                    let (c, t) = parse_named_color(&tag[6..]);
                    style.color = c;
                    style.tone = t;
                }
                _ if tag.starts_with("size:") || tag.starts_with("size=") => {
                    flush(&mut buf, &style, out);
                    if let Ok(v) = tag[5..].trim().parse::<f32>() {
                        size_stack.push(style.scale);
                        style.scale = v.clamp(0.25, 6.0);
                    }
                }
                _ if tag.starts_with("link:") || tag.starts_with("link=") => {
                    flush(&mut buf, &style, out);
                    style.link = Some(tag[5..].to_owned());
                    style.underline = true;
                }
                _ if tag.starts_with("icon:") || tag.starts_with("icons:") => {
                    let name = tag.split_once(':').map(|x| x.1.trim()).unwrap_or("");
                    if !name.is_empty() {
                        flush(&mut buf, &style, out);
                        out.push(TextRun {
                            icon: Some(name.to_owned()),
                            color: style.color,
                            tone: style.tone,
                            scale: style.scale,
                            link: style.link.clone(),
                            quote_depth: style.quote_depth,
                            ..TextRun::default()
                        });
                    } else {
                        matched = false;
                    }
                }
                _ => {
                    matched = false;
                }
            }
            if matched {
                i += 2 + rel_end;
                continue;
            }
        }

        let ch = input[i..].chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }

    flush(&mut buf, &style, out);
}

/// Parsed block element inside a [`MarkdownDoc`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkdownBlock {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph(String),
    ListItem {
        ordered: bool,
        index: usize,
        indent: usize,
        text: String,
    },
    Blockquote(String),
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    CodeBlock {
        language: String,
        code: String,
    },
    Rule,
    /// A formula in LaTeX that has its lines for itself, without its dollars.
    Formula(String),
}

/// Inline span emitted while rendering a markdown paragraph/heading/list/table cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MdSpan {
    pub(crate) text: String,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) code: bool,
    pub(crate) link: Option<String>,
    /// A formula in place of the text.
    pub(crate) formula: Option<Latex>,
}

impl MdSpan {
    fn plain(text: String) -> Self {
        Self { text, bold: false, italic: false, code: false, link: None, formula: None }
    }
}

pub(crate) fn parse_md_inline(input: &str) -> Vec<MdSpan> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut bold = false;
    let mut italic = false;
    let flush = |buf: &mut String, bold: bool, italic: bool, out: &mut Vec<MdSpan>| {
        if !buf.is_empty() {
            out.push(MdSpan {
                text: std::mem::take(buf),
                bold,
                italic,
                code: false,
                link: None,
                formula: None,
            });
        }
    };
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(found) = formulas::shown_at(&input[i..], input[..i].chars().next_back()) {
            flush(&mut buf, bold, italic, &mut out);
            out.push(MdSpan {
                formula: Some(Latex { source: found.latex.to_owned(), is_display: found.is_display }),
                ..MdSpan::plain(input[i..i + found.length].to_owned())
            });
            i += found.length;
            continue;
        }
        if bytes[i] == b'\\' && bytes.get(i + 1).is_some_and(u8::is_ascii_punctuation) {
            buf.push(char::from(bytes[i + 1]));
            i += 2;
            continue;
        }
        if bytes[i] == b'`' {
            if let Some(rel) = input[i + 1..].find('`') {
                flush(&mut buf, bold, italic, &mut out);
                out.push(MdSpan {
                    text: input[i + 1..i + 1 + rel].to_owned(),
                    bold: false,
                    italic: false,
                    code: true,
                    link: None,
                    formula: None,
                });
                i += rel + 2;
                continue;
            }
        }
        if bytes[i] == b'[' {
            if let Some(close_br) = input[i + 1..].find(']') {
                let after = i + 1 + close_br + 1;
                if bytes.get(after) == Some(&b'(') {
                    if let Some(close_pa) = input[after + 1..].find(')') {
                        flush(&mut buf, bold, italic, &mut out);
                        out.push(MdSpan {
                            text: input[i + 1..i + 1 + close_br].to_owned(),
                            bold,
                            italic,
                            code: false,
                            link: Some(input[after + 1..after + 1 + close_pa].to_owned()),
                            formula: None,
                        });
                        i = after + 1 + close_pa + 1;
                        continue;
                    }
                }
            }
        }
        if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'*' {
            flush(&mut buf, bold, italic, &mut out);
            bold = !bold;
            i += 2;
            continue;
        }
        if bytes[i] == b'*' || bytes[i] == b'_' {
            // Avoid splitting snake_case identifiers.
            let prev_alnum = i > 0 && input[..i].chars().next_back().is_some_and(char::is_alphanumeric);
            let next_alnum = input[i + 1..].chars().next().is_some_and(char::is_alphanumeric);
            // It opens emphasis only before a word that a second one closes, so that
            // `const char *size` and `a * b` keep their stars.
            let opens = input[i + 1..]
                .chars()
                .next()
                .is_some_and(|c| !c.is_whitespace())
                && find_outside(&input[i + 1..], &input[i..=i]).is_some();
            if !(bytes[i] == b'_' && prev_alnum && next_alnum) && (italic || opens) {
                flush(&mut buf, bold, italic, &mut out);
                italic = !italic;
                i += 1;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }
    flush(&mut buf, bold, italic, &mut out);
    out
}

/// The lines of a code block, those longer than `columns` broken at a space where there is one.
fn wrap_code(code: &str, columns: usize) -> Vec<&str> {
    let columns = columns.max(8);
    let mut out = Vec::new();
    for mut line in code.lines() {
        while let Some((end, _)) = line.char_indices().nth(columns) {
            let head = &line[..end];
            let cut = head
                .rfind(' ')
                .filter(|&at| !head[..at].trim().is_empty())
                .map_or(end, |at| at + 1);
            out.push(&line[..cut]);
            line = &line[cut..];
        }
        out.push(line);
    }
    out
}

/// The colours of each row of a code block, as places in the row and what stands there. The code is read as a whole, so a name has the
/// colour that the lines above give it, also where a line is broken into `rows`.
fn row_colors(language: &str, code: &str, rows: &[&str]) -> Vec<Vec<(usize, usize, SyntaxKind)>> {
    let Some(language) = horizon_syntax::Language::from_fence_info(language) else {
        return vec![Vec::new(); rows.len()];
    };
    let read = Highlighter::new(language).highlight(code);
    let mut rows = rows.iter();
    let mut out = Vec::with_capacity(rows.len());
    for (at, line) in code.lines().enumerate() {
        let spans = read.line(at).unwrap_or_default();
        let mut start = 0;
        while let Some(row) = rows.next() {
            let end = start + row.len();
            let mut last = start;
            let mut colors = Vec::new();
            for span in spans.iter().filter(|span| span.start < end && span.end() > start) {
                let (from, to) = (span.start.max(last), span.end().min(end));
                if from < to {
                    colors.push((from - start, to - start, span.kind));
                    last = to;
                }
            }
            out.push(colors);
            start = end;
            if start >= line.len() {
                break;
            }
        }
    }
    out
}

/// The rows inline code takes. Each but the last ends at a space, or in the middle of a word that alone is wider than
/// `room`. The first one has only `first` behind the words before it, and is empty when nothing fits there. The last has
/// room for `behind`, the full stop that would else begin a row of its own.
fn wrap_inline_code<'a>(code: &'a str, wide: impl Fn(&str) -> f32, first: f32, room: f32, behind: f32) -> Vec<&'a str> {
    if wide(code) + behind <= first {
        return vec![code];
    }
    // As a whole it is read best, on the next row if it has to be.
    if wide(code) + behind <= room {
        return vec!["", code];
    }
    let mut rows = Vec::new();
    let mut left = code;
    let mut has = first;
    while wide(left) + behind > has {
        let spaces = left.match_indices(' ').map(|(at, _)| at + 1);
        let at_space = spaces.take_while(|&at| wide(left[..at].trim_end()) <= has).last();
        let cut = at_space.filter(|&at| at < left.len()).unwrap_or_else(|| {
            if rows.is_empty() && first < room {
                return 0;
            }
            let letters = left.char_indices().map(|(at, letter)| at + letter.len_utf8());
            let fits = letters.take_while(|&at| wide(&left[..at]) <= has).last();
            fits.or_else(|| left.chars().next().map(char::len_utf8)).unwrap_or(0)
        });
        rows.push(&left[..cut]);
        left = &left[cut..];
        has = room;
        if left.is_empty() {
            return rows;
        }
    }
    rows.push(left);
    rows
}

fn split_table_row(line: &str) -> Vec<String> {
    let t = line.trim().trim_start_matches('|').trim_end_matches('|');
    t.split('|').map(|c| c.trim().to_owned()).collect()
}

fn is_table_sep(line: &str) -> bool {
    let t = line.trim();
    t.contains('|')
        && t.chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
        && t.contains('-')
}

/// Stateless parsed Markdown document with layout measurement and Canvas painting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MarkdownDoc {
    pub blocks: Vec<MarkdownBlock>,
}

/// How high a line of a paragraph is with text of `px`.
fn line_of(px: f32) -> f32 {
    (px * 1.43).round()
}

impl MarkdownDoc {
    /// Parses Markdown text into structured blocks (headings, paragraphs, lists, blockquotes,
    /// GFM tables, fenced code blocks, and horizontal rules).
    #[must_use]
    pub fn parse(md: &str) -> Self {
        let mut blocks = Vec::new();
        let lines: Vec<&str> = md.lines().collect();
        let mut i = 0;
        let mut para = Vec::<&str>::new();
        let flush_para = |para: &mut Vec<&str>, blocks: &mut Vec<MarkdownBlock>| {
            if !para.is_empty() {
                blocks.push(MarkdownBlock::Paragraph(para.join(" ")));
                para.clear();
            }
        };
        while i < lines.len() {
            let line = lines[i];
            let trimmed = line.trim();

            // Fenced code block.
            if let Some(rest) = trimmed.strip_prefix("```") {
                flush_para(&mut para, &mut blocks);
                let language = rest.trim().to_owned();
                i += 1;
                let mut code = Vec::new();
                while i < lines.len() && !lines[i].trim().starts_with("```") {
                    code.push(lines[i]);
                    i += 1;
                }
                if i < lines.len() {
                    i += 1;
                }
                blocks.push(if language == "math" && cfg!(feature = "formulas") {
                    MarkdownBlock::Formula(code.join("\n"))
                } else {
                    MarkdownBlock::CodeBlock {
                        language,
                        code: code.join("\n"),
                    }
                });
                continue;
            }

            if let Some((latex, count)) = formulas::shown_block(&lines[i..]) {
                flush_para(&mut para, &mut blocks);
                blocks.push(MarkdownBlock::Formula(latex));
                i += count;
                continue;
            }

            if trimmed.is_empty() {
                flush_para(&mut para, &mut blocks);
                i += 1;
                continue;
            }

            // Horizontal rule.
            if trimmed.len() >= 3
                && (trimmed.chars().all(|c| c == '-' || c == ' ') && trimmed.contains('-')
                    || trimmed.chars().all(|c| c == '*' || c == ' ') && trimmed.contains('*'))
            {
                flush_para(&mut para, &mut blocks);
                blocks.push(MarkdownBlock::Rule);
                i += 1;
                continue;
            }

            // Headings (`#`, `##`, `###`, ...).
            let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
                flush_para(&mut para, &mut blocks);
                blocks.push(MarkdownBlock::Heading {
                    level: hashes as u8,
                    text: trimmed[hashes + 1..].trim().to_owned(),
                });
                i += 1;
                continue;
            }

            // Blockquote.
            if let Some(q) = trimmed.strip_prefix('>') {
                flush_para(&mut para, &mut blocks);
                let mut quote_lines = vec![q.trim_start().to_owned()];
                i += 1;
                while i < lines.len() {
                    if let Some(qn) = lines[i].trim().strip_prefix('>') {
                        quote_lines.push(qn.trim_start().to_owned());
                        i += 1;
                    } else {
                        break;
                    }
                }
                blocks.push(MarkdownBlock::Blockquote(quote_lines.join(" ")));
                continue;
            }

            // GFM Table.
            if trimmed.contains('|') && i + 1 < lines.len() && is_table_sep(lines[i + 1]) {
                flush_para(&mut para, &mut blocks);
                let headers = split_table_row(line);
                i += 2;
                let mut rows = Vec::new();
                while i < lines.len() && lines[i].trim().contains('|') && !lines[i].trim().is_empty()
                {
                    rows.push(split_table_row(lines[i]));
                    i += 1;
                }
                blocks.push(MarkdownBlock::Table { headers, rows });
                continue;
            }

            // Bullet list item.
            let indent = line.chars().take_while(|&c| c == ' ').count() / 2;
            if let Some(item) = trimmed
                .strip_prefix("- ")
                .or_else(|| trimmed.strip_prefix("* "))
                .or_else(|| trimmed.strip_prefix("+ "))
            {
                flush_para(&mut para, &mut blocks);
                blocks.push(MarkdownBlock::ListItem {
                    ordered: false,
                    index: 0,
                    indent,
                    text: item.trim().to_owned(),
                });
                i += 1;
                continue;
            }

            // Ordered list item (`1. item`).
            let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
            if digits > 0
                && trimmed.as_bytes().get(digits) == Some(&b'.')
                && trimmed.as_bytes().get(digits + 1) == Some(&b' ')
            {
                flush_para(&mut para, &mut blocks);
                let index = trimmed[..digits].parse::<usize>().unwrap_or(1);
                blocks.push(MarkdownBlock::ListItem {
                    ordered: true,
                    index,
                    indent,
                    text: trimmed[digits + 2..].trim().to_owned(),
                });
                i += 1;
                continue;
            }

            para.push(trimmed);
            i += 1;
        }
        flush_para(&mut para, &mut blocks);
        Self { blocks }
    }

    /// Measures the total rendered height for a given content width.
    #[must_use]
    pub fn measure(&self, width: f32, font: &Font, mono: &Font) -> Vec2 {
        let h = self.layout_and_paint(
            None,
            Rect::new(0.0, 0.0, width.max(1.0), 0.0),
            font,
            mono,
            &Theme::solstice_dark(),
            Some(&mut Vec::new()),
        );
        Vec2::new(width.max(0.0), h)
    }

    /// The height the blocks take in a card, see [`MarkdownDoc::paint_card`].
    #[must_use]
    pub fn measure_card(&self, width: f32, font: &Font, mono: &Font, theme: &Theme) -> f32 {
        let area = Rect::new(0.0, 0.0, width.max(1.0), 0.0);
        let height = self.layout_and_paint(None, area, font, mono, theme, None);
        // The gap a block keeps to the next one is no part of the last.
        let gap = match self.blocks.last() {
            None | Some(MarkdownBlock::Rule) => 0.0,
            Some(MarkdownBlock::ListItem { .. }) => 4.0,
            Some(MarkdownBlock::Heading { .. }) => 6.0,
            Some(MarkdownBlock::Paragraph(_) | MarkdownBlock::Blockquote(_) | MarkdownBlock::Formula(_)) => 8.0,
            Some(MarkdownBlock::Table { .. } | MarkdownBlock::CodeBlock { .. }) => 10.0,
        };
        height - gap
    }

    /// The width a card needs for its blocks when that is less than `most`.
    #[must_use]
    pub(crate) fn card_width(&self, most: f32, font: &Font, mono: &Font) -> f32 {
        let wide = |block: &MarkdownBlock| match block {
            // Room for the letters on their well, and a little for the rounding of the wrap.
            MarkdownBlock::CodeBlock { code, .. } => code
                .lines()
                .map(|line| mono.measure(line, text::SIDE).x + 34.0)
                .fold(0.0, f32::max),
            MarkdownBlock::Paragraph(text) => font.measure(text, text::NAME).x + 8.0,
            MarkdownBlock::Formula(latex) => {
                Formula::new(font, latex, true, text::NAME).map_or(most, |formula| formula.width() + 8.0)
            }
            _ => most,
        };
        self.blocks.iter().map(wide).fold(0.0, f32::max).min(most)
    }

    /// Paints into a card that takes no presses: code blocks have no header and no Copy button,
    /// and their long lines wrap.
    pub fn paint_card(
        &self,
        canvas: &mut horizon_graphics::Canvas,
        rect: Rect,
        font: &Font,
        mono: &Font,
        theme: &Theme,
    ) {
        self.layout_and_paint(Some(canvas), rect, font, mono, theme, None);
    }

    /// Paints every parsed block into `rect` with zero raw markdown markers.
    pub fn paint(
        &self,
        canvas: &mut horizon_graphics::Canvas,
        rect: Rect,
        font: &Font,
        mono: &Font,
        theme: &Theme,
    ) {
        self.layout_and_paint(Some(canvas), rect, font, mono, theme, Some(&mut Vec::new()));
    }

    fn layout_and_paint(
        &self,
        mut canvas: Option<&mut horizon_graphics::Canvas>,
        rect: Rect,
        font: &Font,
        mono: &Font,
        theme: &Theme,
        mut copy_hits: Option<&mut Vec<(Rect, String)>>,
    ) -> f32 {
        let w = rect.width.max(40.0);
        let mut y = rect.y;
        if let Some(hits) = copy_hits.as_deref_mut() {
            hits.clear();
        }

        for block in &self.blocks {
            match block {
                MarkdownBlock::Heading { level, text } => {
                    if y > rect.y {
                        y += 8.0;
                    }
                    let px = if *level == 1 { text::HEAD } else { text::NAME };
                    let hf = font.semibold();
                    let h = paint_md_inline_flow(
                        canvas.as_deref_mut(),
                        &hf,
                        mono,
                        text,
                        rect.x,
                        y,
                        w,
                        px,
                        line_of(px),
                        theme.ink(),
                        theme,
                    );
                    y += h + 6.0;
                }
                MarkdownBlock::Paragraph(text) => {
                    let h = paint_md_inline_flow(
                        canvas.as_deref_mut(),
                        font,
                        mono,
                        text,
                        rect.x,
                        y,
                        w,
                        text::NAME,
                        line_of(text::NAME),
                        theme.ink(),
                        theme,
                    );
                    y += h + 8.0;
                }
                MarkdownBlock::ListItem {
                    ordered,
                    index,
                    indent,
                    text,
                } => {
                    let pad_x = *indent as f32 * 16.0 + 18.0;
                    let marker = if *ordered {
                        format!("{index}.")
                    } else {
                        "•".to_owned()
                    };
                    if let Some(c) = canvas.as_deref_mut() {
                        c.text(
                            font,
                            &marker,
                            Vec2::new(rect.x + *indent as f32 * 16.0 + 2.0, y),
                            text::NAME,
                            theme.quiet(),
                        );
                    }
                    let h = paint_md_inline_flow(
                        canvas.as_deref_mut(),
                        font,
                        mono,
                        text,
                        rect.x + pad_x,
                        y,
                        (w - pad_x).max(20.0),
                        text::NAME,
                        line_of(text::NAME),
                        theme.ink(),
                        theme,
                    );
                    y += h + 4.0;
                }
                MarkdownBlock::Blockquote(text) => {
                    let pad_x = 14.0;
                    let h = paint_md_inline_flow(
                        None,
                        font,
                        mono,
                        text,
                        rect.x + pad_x,
                        y,
                        (w - pad_x).max(20.0),
                        text::NAME,
                        line_of(text::NAME),
                        theme.quiet(),
                        theme,
                    );
                    if let Some(c) = canvas.as_deref_mut() {
                        c.rounded_rect(Rect::new(rect.x, y + 2.0, 3.0, (h - 4.0).max(8.0)), 1.5, theme.accent.with_alpha(0.7));
                        let _ = paint_md_inline_flow(
                            Some(c),
                            font,
                            mono,
                            text,
                            rect.x + pad_x,
                            y,
                            (w - pad_x).max(20.0),
                            text::NAME,
                            line_of(text::NAME),
                            theme.quiet(),
                            theme,
                        );
                    }
                    y += h + 8.0;
                }
                MarkdownBlock::Formula(latex) => {
                    y += match Formula::within(font, latex, true, text::NAME, w) {
                        Ok(formula) => {
                            let high = formula.ascent() + formula.descent() + space::NEAR * 2.0;
                            if let Some(c) = canvas.as_deref_mut() {
                                let left = rect.x + ((w - formula.width()) * 0.5).max(0.0);
                                let at = Vec2::new(left, y + space::NEAR + formula.ascent());
                                let density = c.text_density();
                                formula.paint(c, at, theme.ink(), density);
                            }
                            high.ceil()
                        }
                        Err(mistake) => {
                            // The source as code, and below it what is wrong with it.
                            let source = latex.split_whitespace().collect::<Vec<_>>().join(" ");
                            let (px, line) = (text::NAME, line_of(text::NAME));
                            let code = [MdSpan { code: true, ..MdSpan::plain(source) }];
                            let flow = Flow::new(font, mono, rect.x, w, px, line, theme.ink());
                            let high = flow.paint(canvas.as_deref_mut(), &code, y, theme);
                            let said = [MdSpan::plain(mistake.text.clone())];
                            let flow = Flow::new(font, mono, rect.x, w, px, line, theme.wrong());
                            high + flow.paint(canvas.as_deref_mut(), &said, y + high, theme)
                        }
                    } + 8.0;
                }
                MarkdownBlock::Rule => {
                    if let Some(c) = canvas.as_deref_mut() {
                        c.fill_rect(Rect::new(rect.x, y + 6.0, w, 1.0), theme.line());
                    }
                    y += 14.0;
                }
                MarkdownBlock::Table { headers, rows } => {
                    let cols = headers.len().max(rows.iter().map(Vec::len).max().unwrap_or(1)).max(1);
                    let col_w = (w / cols as f32).max(48.0);
                    let row_h = 28.0;
                    let total_h = (1 + rows.len()) as f32 * row_h;
                    let table_rect = Rect::new(rect.x, y, col_w * cols as f32, total_h);
                    if let Some(c) = canvas.as_deref_mut() {
                        c.rounded_rect(table_rect, 6.0, theme.field());
                        let header_rect = Rect::new(table_rect.x, table_rect.y, table_rect.width, row_h);
                        c.rounded_rect_corners(header_rect, [6.0, 6.0, 0.0, 0.0], theme.filled());
                        let hf = font.semibold();
                        for (ci, cell) in headers.iter().enumerate() {
                            let cx = table_rect.x + ci as f32 * col_w;
                            c.text(
                                &hf,
                                cell,
                                Vec2::new(cx + 8.0, y + (row_h - hf.line_height(text::SMALL)) * 0.5),
                                text::SMALL,
                                theme.ink(),
                            );
                        }
                        c.fill_rect(Rect::new(table_rect.x, y + row_h, table_rect.width, 1.0), theme.line());
                        for (ri, r) in rows.iter().enumerate() {
                            let ry = y + (ri + 1) as f32 * row_h;
                            for (ci, cell) in r.iter().enumerate() {
                                let cx = table_rect.x + ci as f32 * col_w;
                                c.text(
                                    font,
                                    cell,
                                    Vec2::new(cx + 8.0, ry + (row_h - font.line_height(text::SMALL)) * 0.5),
                                    text::SMALL,
                                    theme.ink(),
                                );
                            }
                            if ri + 1 < rows.len() {
                                c.fill_rect(Rect::new(table_rect.x, ry + row_h, table_rect.width, 1.0), theme.line());
                            }
                        }
                        for ci in 1..cols {
                            let cx = table_rect.x + ci as f32 * col_w;
                            c.fill_rect(Rect::new(cx, table_rect.y, 1.0, table_rect.height), theme.line());
                        }
                        c.stroke_rect(table_rect, 6.0, 1.0, theme.line());
                    }
                    y += total_h + 10.0;
                }
                MarkdownBlock::CodeBlock { language, code } => {
                    let card = copy_hits.is_none();
                    let header_h = if card { 0.0 } else { 28.0 };
                    let code_px = text::SIDE;
                    let line_h = mono.line_height(code_px).max(18.0);
                    let code_lines: Vec<&str> = if card {
                        let advance = mono.measure("0", code_px).x.max(1.0);
                        wrap_code(code, ((w - 24.0) / advance) as usize)
                    } else {
                        code.lines().collect()
                    };
                    let body_h = code_lines.len().max(1) as f32 * line_h + 16.0;
                    let well = Rect::new(rect.x, y, w, header_h + body_h);
                    let copy_rect = Rect::new(well.right() - 56.0, well.y + 4.0, 48.0, 20.0);
                    if let Some(hits) = copy_hits.as_deref_mut() {
                        hits.push((copy_rect, code.clone()));
                    }
                    if let Some(c) = canvas.as_deref_mut() {
                        c.rounded_rect(well, 8.0, theme.field());
                        c.stroke_rect(well, 8.0, 1.0, theme.line());
                    }
                    if !card && let Some(c) = canvas.as_deref_mut() {
                        let lang_label = if language.is_empty() {
                            "text"
                        } else {
                            language.as_str()
                        };
                        c.text(
                            font,
                            lang_label,
                            Vec2::new(well.x + 12.0, well.y + (header_h - font.line_height(text::SMALL)) * 0.5),
                            text::SMALL,
                            theme.quiet(),
                        );
                        c.rounded_rect(copy_rect, 5.0, theme.filled());
                        c.stroke_rect(copy_rect, 5.0, 1.0, theme.line());
                        let cw = font.measure("Copy", text::SMALL).x;
                        c.text(
                            font,
                            "Copy",
                            Vec2::new(
                                copy_rect.x + (copy_rect.width - cw) * 0.5,
                                copy_rect.y + (copy_rect.height - font.line_height(text::SMALL)) * 0.5,
                            ),
                            text::SMALL,
                            theme.quiet(),
                        );
                        c.fill_rect(Rect::new(well.x + 1.0, well.y + header_h, (well.width - 2.0).max(0.0), 1.0), theme.line());
                    }
                    if let Some(c) = canvas.as_deref_mut() {
                        let inner_clip = Rect::new(well.x + 8.0, well.y + header_h + 4.0, (well.width - 16.0).max(0.0), body_h - 8.0);
                        c.clipped(inner_clip, |c| {
                            let mut cy = well.y + header_h + 8.0;
                            for (row, colors) in code_lines.iter().zip(row_colors(language, code, &code_lines)) {
                                let mut run = |from: usize, to: usize, color| {
                                    if from < to {
                                        let x = well.x + 12.0 + mono.offset_of(row, from, code_px);
                                        c.text(mono, &row[from..to], Vec2::new(x, cy), code_px, color);
                                    }
                                };
                                let mut read = 0;
                                for (from, to, kind) in colors {
                                    run(read, from, theme.ink());
                                    run(from, to, syntax_color(theme, kind));
                                    read = to;
                                }
                                run(read, row.len(), theme.ink());
                                cy += line_h;
                            }
                        });
                    }
                    y += well.height + 10.0;
                }
            }
        }
        (y - rect.y).max(0.0)
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_md_inline_flow(
    canvas: Option<&mut horizon_graphics::Canvas>,
    font: &Font,
    mono: &Font,
    text: &str,
    x0: f32,
    y0: f32,
    max_w: f32,
    px: f32,
    line_h: f32,
    base_ink: Color,
    theme: &Theme,
) -> f32 {
    let flow = Flow::new(font, mono, x0, max_w, px, line_h, base_ink);
    flow.paint(canvas, &parse_md_inline(text), y0, theme)
}

/// Words, code and formulas in rows.
struct Flow<'a> {
    font: &'a Font,
    mono: &'a Font,
    x0: f32,
    max_w: f32,
    px: f32,
    line_h: f32,
    ink: Color,
    /// How much more room than a line of text each row needs, above and below. Rows without formulas may be left out.
    rows: Vec<Vec2>,
}

/// Where the next word goes.
struct Pen {
    x: f32,
    /// The top of the line of text in this row.
    y: f32,
    row: usize,
}

impl<'a> Flow<'a> {
    fn new(font: &'a Font, mono: &'a Font, x0: f32, max_w: f32, px: f32, line_h: f32, ink: Color) -> Self {
        Self { font, mono, x0, max_w: max_w.max(20.0), px, line_h, ink, rows: Vec::new() }
    }

    /// Draws the spans if there is a canvas, and answers with the height they take.
    fn paint(
        mut self,
        canvas: Option<&mut horizon_graphics::Canvas>,
        spans: &[MdSpan],
        y0: f32,
        theme: &Theme,
    ) -> f32 {
        if spans.iter().any(|span| span.formula.is_some()) {
            // A row with a high formula moves down as a whole, and what is in a row is only known behind it.
            self.run(spans, None, y0, theme);
        }
        self.run(spans, canvas, y0, theme)
    }

    fn more(&self, row: usize) -> Vec2 {
        self.rows.get(row).copied().unwrap_or(Vec2::ZERO)
    }

    fn break_row(&self, pen: &mut Pen) {
        pen.x = self.x0;
        pen.y += self.more(pen.row).y + self.line_h + self.more(pen.row + 1).x;
        pen.row += 1;
    }

    fn run(
        &mut self,
        spans: &[MdSpan],
        mut canvas: Option<&mut horizon_graphics::Canvas>,
        y0: f32,
        theme: &Theme,
    ) -> f32 {
        let Self { font, mono, x0, px, line_h, .. } = *self;
        let limit = x0 + self.max_w;
        let semibold = font.semibold();
        let mut pen = Pen { x: x0, y: y0 + self.more(0).x, row: 0 };
        // The row has a formula that wants it for itself.
        let mut is_taken = false;
        for (at, sp) in spans.iter().enumerate() {
            if std::mem::take(&mut is_taken) && !sp.text.trim().is_empty() {
                self.break_row(&mut pen);
            }
            let formula = sp.formula.as_ref().map(|latex| {
                (latex.is_display, Formula::within(font, &latex.source, latex.is_display, px, self.max_w))
            });
            let is_refused = matches!(formula, Some((_, Err(_))));
            if let Some((is_display, Ok(formula))) = formula {
                if pen.x > x0 && (is_display || pen.x + formula.width() > limit) {
                    self.break_row(&mut pen);
                }
                if is_display {
                    pen.x += ((self.max_w - formula.width()) * 0.5).max(0.0);
                }
                let line = font.layout_shared("x", px, &TextOptions::default());
                let baseline = (line_h - font.line_height(px)) * 0.5 + line.lines.first().map_or(px, |line| line.baseline);
                let air = if is_display { space::NEAR } else { 1.0 };
                let more = Vec2::new(formula.ascent() - baseline, formula.descent() - (line_h - baseline)) + Vec2::splat(air);
                if self.rows.len() <= pen.row {
                    self.rows.resize(pen.row + 1, Vec2::ZERO);
                }
                self.rows[pen.row] = self.rows[pen.row].max(more.ceil());
                if let Some(c) = canvas.as_deref_mut() {
                    let density = c.text_density();
                    formula.paint(c, Vec2::new(pen.x, pen.y + baseline), self.ink, density);
                }
                pen.x += formula.width();
                is_taken = is_display;
                continue;
            }
            if sp.code || is_refused {
                let code_px = (px - 1.0).max(10.0);
                let wide = |text: &str| mono.measure(text, code_px).x + 10.0;
                let next = spans.get(at + 1).filter(|next| !next.code).map_or("", |next| next.text.as_str());
                let mark = &next[..next.find(|c: char| !c.is_ascii_punctuation()).unwrap_or(next.len())];
                let behind = if mark.is_empty() { 0.0 } else { 2.0 + font.measure(mark, px).x };
                let rows = wrap_inline_code(&sp.text, wide, limit - pen.x, limit - x0, behind);
                for (row, text) in rows.into_iter().enumerate() {
                    if row > 0 {
                        self.break_row(&mut pen);
                    }
                    if text.is_empty() {
                        continue;
                    }
                    let pill_w = wide(text.trim_end());
                    if let Some(c) = canvas.as_deref_mut() {
                        let pill = Rect::new(pen.x, pen.y + 1.0, pill_w, (line_h - 2.0).max(14.0));
                        c.rounded_rect(pill, 4.0, theme.field());
                        c.stroke_rect(pill, 4.0, 1.0, theme.line());
                        let ty = pill.y + (pill.height - mono.line_height(code_px)) * 0.5;
                        let ink = if is_refused { theme.wrong() } else { theme.ink() };
                        c.text(mono, text, Vec2::new(pen.x + 5.0, ty), code_px, ink);
                    }
                    pen.x += pill_w + 2.0;
                }
                continue;
            }
            let run_font = if sp.bold { &semibold } else { font };
            let ink = if sp.link.is_some() {
                theme.chosen_ink()
            } else {
                self.ink
            };
            for word in sp.text.split_inclusive(char::is_whitespace) {
                let ww = run_font.measure(word, px).x;
                let adv = if word.ends_with(' ') {
                    run_font.offset_of(word, word.len(), px)
                } else {
                    ww
                };
                if pen.x > x0 && pen.x + ww > limit {
                    self.break_row(&mut pen);
                }
                if let Some(c) = canvas.as_deref_mut() {
                    let ty = pen.y + (line_h - run_font.line_height(px)) * 0.5;
                    c.text(run_font, word, Vec2::new(pen.x, ty), px, ink);
                    if sp.link.is_some() {
                        c.fill_rect(
                            Rect::new(pen.x, ty + run_font.line_height(px) - 2.0, ww, 1.0),
                            ink.with_alpha(0.6),
                        );
                    }
                }
                pen.x += adv;
            }
        }
        pen.y + line_h + self.more(pen.row).y - y0
    }
}

/// Interactive Markdown widget backed by [`MarkdownDoc`] with clickable `Copy` buttons on code blocks.
#[derive(Clone, Debug, Default)]
pub struct MarkdownView {
    doc: MarkdownDoc,
    padding: Insets,
    copy_hits: std::cell::RefCell<Vec<(Rect, String)>>,
}

impl MarkdownView {
    #[must_use]
    pub fn new(markdown: &str) -> Self {
        Self {
            doc: MarkdownDoc::parse(markdown),
            padding: Insets::all(12.0),
            copy_hits: std::cell::RefCell::new(Vec::new()),
        }
    }

    pub fn set_markdown(&mut self, markdown: &str) {
        self.doc = MarkdownDoc::parse(markdown);
    }

    #[must_use]
    pub fn doc(&self) -> &MarkdownDoc {
        &self.doc
    }

    #[must_use]
    pub fn with_padding(mut self, padding: Insets) -> Self {
        self.padding = padding;
        self
    }
}

impl Widget for MarkdownView {
    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        let w = (available.x - self.padding.left - self.padding.right).max(40.0);
        let size = self.doc.measure(w, font, &Font::mono());
        Vec2::new(
            size.x + self.padding.left + self.padding.right,
            size.y + self.padding.top + self.padding.bottom,
        )
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let inner = ctx.bounds.inset(self.padding);
        let mut hits = self.copy_hits.borrow_mut();
        self.doc.layout_and_paint(
            Some(ctx.canvas),
            inner,
            ctx.font,
            &Font::mono(),
            ctx.theme,
            Some(&mut hits),
        );
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if let InputEvent::Pointer(p) = &event.event {
            if p.phase == Phase::Down && p.button == MouseButton::Left {
                let hits = self.copy_hits.borrow();
                for (rect, code) in hits.iter() {
                    if rect.contains(p.position) {
                        ctx.copy_text(code.clone());
                        ctx.emit(Action::Submitted(code.clone()));
                        ctx.consume();
                        return;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rich_text_paint_at_zero_and_tiny_heights_never_panics() {
        let text = (0..40)
            .map(|i| format!("Line {i} with enough text to overflow a tiny box"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut rich = RichText::from_markup(&text);
        rich.scroll_y = 10.0;
        let font = Font::ui();
        let theme = Theme::dark();
        for height in [0.0, 2.0, 14.0, 18.0, 22.0, 120.0] {
            let mut canvas = horizon_graphics::Canvas::new();
            let bounds = Rect::new(0.0, 0.0, 320.0, height);
            let mut paint = Paint {
                canvas: &mut canvas,
                font: &font,
                theme: &theme,
                bounds,
                viewport: bounds,
                scale: 1.0,
                focused: false,
                hovered: false,
                pressed: false,
                enabled: true,
            };
            rich.paint(&mut paint);
        }
    }
}

#[cfg(test)]
mod card_tests {
    use super::*;

    fn text_of(input: &str) -> String {
        parse_md_inline(input)
            .iter()
            .map(|s| s.text.as_str())
            .collect()
    }

    #[test]
    fn a_lone_star_and_an_escaped_one_stay_text() {
        assert_eq!(text_of("const char *size"), "const char *size");
        assert_eq!(text_of("a * b * c"), "a * b * c");
        assert_eq!(text_of(r"\*ptr\_t and \# one"), "*ptr_t and # one");
        assert_eq!(text_of("an *important* word"), "an important word");
    }

    #[test]
    fn code_is_colored_by_the_language_behind_the_fence() {
        let colored = |fence: &str| {
            let text = RichText::from_markdown(&format!("{fence}\nonce {{ this.open(); }}"));
            text.runs.iter().any(|run| run.syntax.is_some())
        };
        assert_eq!(["```hidl", "```hor", "```hidl,ignore", "``` rs", "```", "```unknown"].map(colored), [true, true, true, true, false, false]);
    }

    #[test]
    fn long_code_wraps_in_a_card() {
        assert_eq!(
            wrap_code("int area(int width, int height);", 16),
            ["int area(int ", "width, int ", "height);"]
        );
        assert_eq!(wrap_code("ab\n\ncd", 16), ["ab", "", "cd"]);
    }

    #[test]
    fn long_inline_code_wraps_and_keeps_its_full_stop() {
        // Every letter is one wide.
        let wrap = |code: &'static str, first: usize, room: usize, behind: usize| {
            let wide = |text: &str| text.chars().count() as f32;
            wrap_inline_code(code, wide, first as f32, room as f32, behind as f32)
        };
        assert_eq!(wrap("lo", 5, 20, 1), ["lo"]);
        assert_eq!(wrap("a longer one", 5, 20, 1), ["", "a longer one"], "whole on the next row");
        assert_eq!(wrap("lo", 2, 20, 1), ["", "lo"], "with its full stop");
        assert_eq!(
            wrap("tween(me.at, to: place, time: 300ms)", 14, 20, 1),
            ["tween(me.at, ", "to: place, time: ", "300ms)"]
        );
        assert_eq!(wrap("tween(me.at, to: place, time: 300ms)", 4, 20, 1)[0], "");
        assert_eq!(wrap("averylongword", 5, 5, 0), ["avery", "longw", "ord"]);
        assert_eq!(wrap("averylongword", 3, 5, 0), ["", "avery", "longw", "ord"]);
        for room in 0..30 {
            for first in 0..=room {
                let code = "é tween(me.at, to: place)  time";
                assert_eq!(wrap(code, first, room, 1).concat(), code, "{first} of {room}");
            }
        }
        // No row of a real one is wider than its card.
        let doc = MarkdownDoc::parse("Moves it, as in `tween(me.at, to: place, time: 300ms, ease: out_back)`. It begins at once.");
        let (font, mono, theme) = (Font::ui(), Font::mono(), Theme::dark());
        let row = line_of(text::NAME);
        let rows = |width: f32| (doc.measure_card(width, &font, &mono, &theme) / row).round();
        assert!(rows(2_000.0) == 1.0 && rows(400.0) > 1.0, "{} {}", rows(2_000.0), rows(400.0));
    }

    #[test]
    fn a_card_colors_code_as_the_editor_does_also_in_broken_lines() {
        let doc = MarkdownDoc::parse("Opens it.\n\n```hor,ignore\nentity Door {\n    on change open { }\n}\nlet door = Door { };\n```");
        let Some(MarkdownBlock::CodeBlock { language, code }) = doc.blocks.last() else { panic!("{:?}", doc.blocks) };
        let words = |columns: usize| {
            let rows = wrap_code(code, columns);
            let colors = row_colors(language, code, &rows);
            assert_eq!(rows.len(), colors.len());
            let words = rows.iter().zip(colors).flat_map(|(row, colors)| {
                colors.into_iter().map(|(from, to, kind)| (row[from..to].trim().to_owned(), kind)).collect::<Vec<_>>()
            });
            words.filter(|(word, _)| !word.is_empty()).collect::<Vec<_>>()
        };
        let whole = words(200);
        let editor = Highlighter::new(horizon_syntax::Language::Hidl).highlight(code);
        let in_editor = code.lines().enumerate().flat_map(|(at, line)| {
            editor.line(at).unwrap_or_default().iter().map(|span| (line[span.start..span.end()].trim().to_owned(), span.kind)).collect::<Vec<_>>()
        });
        assert_eq!(whole, in_editor.filter(|(word, _)| !word.is_empty()).collect::<Vec<_>>());
        assert!(whole.iter().any(|(word, _)| word == "entity") && whole.iter().any(|(word, _)| word == "on change"), "{whole:?}");
        assert_eq!(words(14), whole, "a broken line keeps its colours");
        assert!(row_colors("", "a\n\nb", &["a", "", "b"]).iter().all(Vec::is_empty));
        assert_eq!(row_colors("hidl", "let a = 1;\n\nlet b = a;", &["let a = 1;", "", "let b = a;"]).len(), 3);
    }

    #[test]
    fn a_hover_renders_without_markers_and_without_a_copy_button() {
        let doc = MarkdownDoc::parse(
            "### function `area`\n\nprovided by `\"area.h\"`\n\n---\n```cpp\nint area(int side);\n```\n- `int side`",
        );
        assert!(matches!(
            doc.blocks[0],
            MarkdownBlock::Heading { level: 3, .. }
        ));
        assert!(doc.blocks.contains(&MarkdownBlock::Rule));
        let (font, mono, theme) = (Font::ui(), Font::mono(), Theme::dark());
        let card = doc.measure_card(400.0, &font, &mono, &theme);
        let full = doc.measure(400.0, &font, &mono).y;
        assert!(card < full, "{card} {full}");
    }
}
