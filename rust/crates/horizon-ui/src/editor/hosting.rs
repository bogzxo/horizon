//! What a host (Hex) needs of the editor beyond typing in it, matching the C# `CodeEditor`:
//! pointer hit-testing and a hover anchored where the pointer rests, scroll accessors and the
//! lines in sight, edits that come from outside, completions narrowed while typing, the
//! decorations after the end of a line (`InlineHints`, `LineNote`), behind a line
//! (`LineHighlights`) and behind a piece of one (`RangeHighlights`), and folding by level or from
//! a language server (`FoldAll`, `CanFold`, `SetNativeFoldingRanges`).

use horizon_syntax::FoldKind;

use super::*;
use crate::Theme;
use crate::editor_services::{CompletionItem, HoverInfo, TextRange};
use horizon_text::TextEdit;
use horizon_tooling::DiagnosticSeverity;

/// A few words after the end of a line, in a pill, such as the value a variable came to while a
/// debugger is paused (C# `UICodeHint`). Also the shape of the note on the caret's line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineHint {
    pub line: usize,
    pub text: String,
}

/// Runs of lines with a colour behind them right across, under the selection: the lines of a
/// diff, an execution heat map (C# `UICodeLineHighlight`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineHighlight {
    pub line: usize,
    pub count: usize,
    pub color: Color,
    /// With an ink for the numbers of its lines the color goes on behind them.
    pub number: Option<Color>,
}

/// A piece of a line with a colour behind it: the words of a diff that changed (C#
/// `UICodeRangeHighlight`). `column` and `length` are UTF-8 bytes of the line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RangeHighlight {
    pub line: usize,
    pub column: usize,
    pub length: usize,
    pub color: Color,
}

/// A range of lines a language server says folds (C# `UICodeFoldingRange`). `start` stays visible.
/// `kind` is the server's, `"comment"`, `"imports"` or `"region"`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoldingRange {
    pub start: usize,
    pub end: usize,
    pub kind: Option<String>,
}

#[derive(Clone, Debug)]
struct HoverAnchor {
    pos: TextPosition,
    version: u64,
    contents: String,
}

#[derive(Clone, Debug)]
struct NativeFolds {
    ranges: Vec<FoldingRange>,
    complete: bool,
}

/// The completions the host supplied, kept so typing on narrows them here instead of closing the
/// list until the host answers again.
#[derive(Clone, Debug)]
struct Narrowing {
    items: Vec<CompletionItem>,
    edits: Vec<Vec<horizon_tooling::lsp_features::TextEdit>>,
    start: TextPosition,
    /// The end of what is replaced, and where the caret was when it was.
    end: TextPosition,
    asked: TextPosition,
    /// `None` until the list is up.
    stamp: Option<(u64, TextPosition, TextPosition)>,
}

#[derive(Default)]
pub(super) struct Hosting {
    hover_anchor: Option<HoverAnchor>,
    pending_scroll_fraction: std::cell::Cell<Option<f32>>,
    inline_hints: Vec<InlineHint>,
    line_note: Option<InlineHint>,
    line_highlights: Vec<LineHighlight>,
    /// The runs of lines are in order and none meets another one.
    highlights_in_order: bool,
    range_highlights: Vec<RangeHighlight>,
    native_folds: Option<NativeFolds>,
    pub(super) native_rev: u64,
    narrowing: Option<Narrowing>,
}

const HINT_GAP: f32 = 6.0;
const NOTE_INK: f32 = 0.55;
const PROBLEM_INK: f32 = 0.9;
/// A message with less room than this after a line isn't started.
const LEAST_PROBLEM: f32 = 80.0;

fn floor_boundary(text: &str, column: usize) -> usize {
    let mut column = column.min(text.len());
    while column > 0 && !text.is_char_boundary(column) {
        column -= 1;
    }
    column
}

fn one_line(text: String) -> String {
    if text.contains(['\n', '\r']) {
        text.replace("\r\n", " ").replace(['\n', '\r'], " ")
    } else {
        text
    }
}

/// More rows than anybody scrolls through. What is left out comes back as more is typed.
const MOST_ROWS: usize = 300;

/// The items that go with what was typed, the best first. With nothing typed yet what was taken lately comes
/// first and the rest stays as the host ranked it.
fn ranked(items: &[CompletionItem], typed: &str) -> Vec<usize> {
    let score = |item: &CompletionItem| {
        let name = item.filter.as_deref().unwrap_or(&item.label);
        crate::fuzzy::fuzzy_score(name, typed).map(|score| score + item.boost)
    };
    let scores = items.iter().enumerate();
    let mut scores: Vec<(i64, usize)> = scores
        .filter_map(|(i, item)| Some((-score(item)?, i)))
        .collect();
    scores.sort_unstable();
    scores.truncate(MOST_ROWS);
    scores.into_iter().map(|(_, i)| i).collect()
}

impl CodeEditor {
    pub(super) fn painted(&self) -> Option<(Rect, Font)> {
        self.cache.borrow().painted_view.clone()
    }

    /// How many rows the whole text takes in this room, long lines wrapped if they are.
    pub fn rows_in(&self, bounds: Rect, font: &Font) -> usize {
        self.total_visual_rows(bounds, &self.editor_font(font))
    }

    /// Redraw and forget what was laid out, for a change the document's version does not say.
    pub(super) fn invalidate_view(&mut self) {
        let cache = self.cache.get_mut();
        cache.wrap_version = u64::MAX;
        cache.folds_version = u64::MAX;
        cache.max_width_version = u64::MAX;
        cache.width_key = None;
        cache.painted_versions = Some((u64::MAX, u64::MAX));
        self.annotations.request_redraw();
    }

    // ---- Hit-testing and hover -------------------------------------------------------------

    /// The position nearest a point in the editor's own coordinates (C# `PositionAt`), `None` for
    /// a point outside the code (the gutter, the minimap, off the editor) or before the first
    /// paint. Past the end of a line it is the end of that line, below the last it is the end of
    /// the text.
    pub fn text_position_at(&self, point: Vec2) -> Option<TextPosition> {
        let (bounds, font) = self.painted()?;
        if !bounds.contains(point) || point.x < self.text_origin_x(bounds, &font) {
            return None;
        }
        if minimap_rect(bounds, self.minimap).is_some_and(|map| map.contains(point)) {
            return None;
        }
        Some(self.hit_position(bounds, &font, point).0)
    }

    /// Where `position` is on the screen as painted last, as tall as its row. `None` when it is
    /// folded away or out of view.
    pub fn place_of(&self, position: TextPosition) -> Option<Rect> {
        let (bounds, font) = self.painted()?;
        let foot = self.position_screen_pos(bounds, &font, position)?;
        let height = self.effective_line_height(&font);
        let middle = Vec2::new(foot.x, foot.y - height * 0.5);
        bounds
            .contains(middle)
            .then(|| Rect::new(foot.x, foot.y - height, 1.0, height))
    }

    /// Like [`text_position_at`](Self::text_position_at), but `None` unless the point is over the
    /// code itself, not past the end of a line, not under the last line, not on a row that only
    /// the editor drew (a lens above, a block). What a pointer that dwells is asked about.
    pub fn text_position_over(&self, point: Vec2) -> Option<TextPosition> {
        let pos = self.text_position_at(point)?;
        let (bounds, font) = self.painted()?;
        let at = self.position_screen_pos(bounds, &font, pos)?;
        let row_h = self.effective_line_height(&font);
        if point.y < at.y - row_h || point.y > at.y {
            return None;
        }
        if pos.column >= self.doc.line_at(pos.line).len() && point.x > at.x + 1.0 {
            return None;
        }
        Some(pos)
    }

    /// The word at a position, as the byte range of its line, for a hover to say what it is about.
    pub fn word_range_at(&self, pos: TextPosition) -> Option<TextRange> {
        if pos.line >= self.doc.line_count() {
            return None;
        }
        let text = self.doc.line_at(pos.line);
        let at = floor_boundary(text, pos.column);
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let start = text[..at]
            .char_indices()
            .rev()
            .take_while(|&(_, c)| word(c))
            .last()
            .map_or(at, |(i, _)| i);
        let end = text[at..]
            .char_indices()
            .find(|&(_, c)| !word(c))
            .map_or(text.len(), |(i, _)| at + i);
        (end > start).then(|| {
            TextRange::new(
                TextPosition::new(pos.line, start),
                TextPosition::new(pos.line, end),
            )
        })
    }

    /// Where a word of one line is on screen, as last painted; `None` before that.
    #[must_use]
    pub fn word_bounds(&self, range: TextRange) -> Option<Rect> {
        let (bounds, font) = self.painted()?;
        let start = self.position_screen_pos(bounds, &font, range.start)?;
        let end = self.position_screen_pos(bounds, &font, range.end)?;
        let row_h = self.effective_line_height(&font);
        Some(Rect::new(
            start.x,
            start.y - row_h,
            (end.x - start.x).max(0.0),
            row_h,
        ))
    }

    /// Say something about a name where the pointer rests: the box comes up under `pos`, not the
    /// caret. It stays until the text changes, `clear_hover`, a caret-anchored `set_hover`, another
    /// popup or Escape.
    pub fn set_hover_at(&mut self, info: HoverInfo, pos: TextPosition) {
        let last = self.doc.line_count().saturating_sub(1);
        let pos = if pos.line > last {
            TextPosition::new(last, self.doc.line_at(last).len())
        } else {
            TextPosition::new(
                pos.line,
                floor_boundary(self.doc.line_at(pos.line), pos.column),
            )
        };
        self.hosting.hover_anchor = Some(HoverAnchor {
            pos,
            version: self.doc.version(),
            contents: info.contents.clone(),
        });
        self.services.set_hover(Some(info));
        self.annotations.request_redraw();
    }

    /// Say something under the caret (or take the hover down with `None`).
    pub fn set_hover(&mut self, info: Option<HoverInfo>) {
        self.hosting.hover_anchor = None;
        self.services.set_hover(info);
        self.annotations.request_redraw();
    }

    pub fn clear_hover(&mut self) {
        self.set_hover(None);
    }

    /// Where the hover set with `set_hover_at` is anchored while it is up.
    pub fn hover_anchor(&self) -> Option<TextPosition> {
        let anchor = self.hosting.hover_anchor.as_ref()?;
        (anchor.version == self.doc.version()
            && self
                .services
                .hover()
                .is_some_and(|hover| hover.contents == anchor.contents))
        .then_some(anchor.pos)
    }

    /// Where the popup over the code hangs from: the pointer's word for a hover set with
    /// `set_hover_at`, the caret for everything else.
    pub(super) fn popup_anchor(&self, bounds: Rect, font: &Font) -> Option<Vec2> {
        if self.services.completions().is_empty()
            && self.services.signature_help().is_none()
            && self.services.code_actions().is_empty()
            && let Some(pos) = self.hover_anchor()
            && let Some(at) = self.position_screen_pos(bounds, font, pos)
        {
            return Some(at);
        }
        self.caret_screen_pos(bounds, font)
    }

    // ---- Scrolling -------------------------------------------------------------------------

    /// How far the code is scrolled, right and down, in logical pixels.
    pub fn scroll_offset(&self) -> Vec2 {
        self.scroll.get()
    }

    /// The most `scroll_offset` goes to, zero until the code has been painted once.
    pub fn max_scroll_offset(&self) -> Vec2 {
        self.painted()
            .map_or(Vec2::ZERO, |(bounds, font)| self.max_scroll(bounds, &font))
    }

    /// Scroll to an offset without moving the caret. Before the first paint it is clamped when the
    /// view is known.
    pub fn set_scroll_offset(&mut self, offset: Vec2) {
        if !offset.x.is_finite() || !offset.y.is_finite() {
            return;
        }
        let mut target = offset.max(Vec2::ZERO);
        if let Some((bounds, font)) = self.painted() {
            target = target.min(self.max_scroll(bounds, &font));
        }
        if self.scroll.get() != target {
            if !self.scroll_dirty {
                self.previous_scroll.set(self.scroll.get());
            }
            self.scroll.set(target);
            self.scroll_dirty = true;
            self.cache.get_mut().lens_hits.clear();
            self.annotations.begin_paint();
        }
    }

    /// Where the row of a line begins on the screen, as painted last, also for one that is out of view. A line that is folded away
    /// has the row of the one it is folded under. `None` before the first paint.
    pub fn line_top(&self, line: usize) -> Option<f32> {
        let (bounds, font) = self.painted()?;
        let row = self.first_row_of_line(bounds, &font, line);
        Some(bounds.y - self.scroll.get().y + row as f32 * self.effective_line_height(&font))
    }

    /// How high a row of text is, as painted last.
    pub fn row_height(&self) -> Option<f32> {
        self.painted().map(|(_, font)| self.effective_line_height(&font))
    }

    /// Where the text begins beside the numbers of its lines, as it was painted last.
    pub fn text_left(&self) -> Option<f32> {
        let (bounds, font) = self.painted()?;
        Some(self.text_origin_x(bounds, &font))
    }

    /// How far down the code is, 0 at the top and 1 at the end of what scrolls.
    pub fn scroll_fraction(&self) -> f32 {
        let most = self.max_scroll_offset().y;
        if most <= 0. {
            0.
        } else {
            (self.scroll.get().y / most).clamp(0., 1.)
        }
    }

    /// Scroll to a fraction of the way down, for a preview that follows the code and the other way.
    /// Asked before the first paint it is done then.
    pub fn set_scroll_fraction(&mut self, fraction: f32) {
        if !fraction.is_finite() {
            return;
        }
        let fraction = fraction.clamp(0., 1.);
        if self.painted().is_some() {
            let most = self.max_scroll_offset().y;
            self.set_scroll_offset(Vec2::new(self.scroll.get().x, fraction * most));
        } else {
            self.hosting.pending_scroll_fraction.set(Some(fraction));
        }
    }

    /// The line at the top of the view, 0 before the first paint.
    pub fn first_visible_line(&self) -> usize {
        let Some((bounds, font)) = self.painted() else {
            return 0;
        };
        let row = (self.scroll.get().y / self.effective_line_height(&font))
            .floor()
            .max(0.) as usize;
        let (_, rows) = self.visible_rows_in_window(bounds, &font, row, 1);
        rows.first()
            .map_or_else(|| self.doc.line_count().saturating_sub(1), |row| row.line)
    }

    /// How many lines of the text are in the view, the one cut off at the bottom included, 0
    /// before the first paint. A line that wraps, or has its lens or a block with it, counts once.
    pub fn visible_line_count(&self) -> usize {
        let Some((bounds, font)) = self.painted() else {
            return 0;
        };
        let row_h = self.effective_line_height(&font);
        let first = (self.scroll.get().y / row_h).floor().max(0.) as usize;
        let count = (bounds.height / row_h).ceil() as usize + 1;
        let (_, rows) = self.visible_rows_in_window(bounds, &font, first, count);
        let mut lines = 0;
        let mut last = None;
        for row in rows
            .iter()
            .filter(|row| row.block.is_none() && row.preview.is_none() && !row.above_lens)
        {
            if last != Some(row.line) {
                lines += 1;
                last = Some(row.line);
            }
        }
        lines
    }

    /// Scroll so a line is at the top of the view. Needs the view, so nothing before the first paint.
    pub fn scroll_line_to_top(&mut self, line: usize) {
        let Some((bounds, font)) = self.painted() else {
            return;
        };
        let line = line.min(self.doc.line_count().saturating_sub(1));
        let row = self.first_row_of_line(bounds, &font, line);
        let y = row as f32 * self.effective_line_height(&font);
        self.set_scroll_offset(Vec2::new(self.scroll.get().x, y));
    }

    /// A fraction of the way down asked for before the first paint, taken by the paint.
    pub(super) fn take_pending_scroll_fraction(&self) -> Option<f32> {
        self.hosting.pending_scroll_fraction.take()
    }

    // ---- Edits from outside ----------------------------------------------------------------

    /// Replace a range of the text with another, from the host (a rename, a format, a file that
    /// changed on disk) and not the user: it is made also in a read-only editor. One edit, so one
    /// undo; the version counts up, what was laid out is forgotten and the editor is drawn again.
    /// False, and nothing done, when the range is not in the text.
    pub fn replace_range(&mut self, start: TextPosition, end: TextPosition, text: &str) -> bool {
        self.apply_external_edit(&TextEdit {
            start,
            end,
            text: text.to_owned(),
        })
    }

    /// One edit from the host, see [`replace_range`](Self::replace_range).
    pub fn apply_external_edit(&mut self, edit: &TextEdit) -> bool {
        self.apply_external_edits(std::slice::from_ref(edit))
    }

    /// Edits from the host made together, in the positions of the text before any of them.
    pub fn apply_external_edits(&mut self, edits: &[TextEdit]) -> bool {
        if edits.is_empty() || !self.doc.can_apply_edits(edits) {
            return false;
        }
        self.prepare_inlays();
        if !self.doc.apply_edits(edits) {
            return false;
        }
        self.refresh_prediction();
        self.services.cancel_stale(&self.doc);
        self.sync_snippet_after_edit();
        self.reconcile_folds();
        self.ensure_highlight();
        self.invalidate_view();
        true
    }

    // ---- Completions that narrow while typing ----------------------------------------------

    /// Hand over the completions, or refreshed ones for the word being typed, and keep them up:
    /// every letter typed after this narrows them here (see [`crate::fuzzy`]) and the list is never
    /// closed and opened again in between, until the caret leaves the word, the list is empty or the
    /// host hands over others. Those that don't go with what is typed already are left out. `replace`
    /// is where an accepted one goes, the word before the caret when `None`; `additional_edits` is
    /// indexed like `items`.
    pub fn update_completions(
        &mut self,
        items: Vec<CompletionItem>,
        replace: Option<TextRange>,
        additional_edits: Vec<Vec<horizon_tooling::lsp_features::TextEdit>>,
    ) {
        if items.is_empty() || !self.provider_current() {
            self.hosting.narrowing = None;
            self.services.close_completions();
            return;
        }
        let caret = self.doc.caret();
        let start = replace.map_or_else(
            || {
                let typed = self.doc.word_before_caret().len();
                TextPosition::new(caret.line, caret.column.saturating_sub(typed))
            },
            |range| range.start,
        );
        self.request_carets = None;
        self.hosting.narrowing = Some(Narrowing {
            items,
            edits: additional_edits,
            start,
            end: replace.map_or(caret, |range| range.end),
            asked: caret,
            stamp: None,
        });
        self.narrow_completions();
    }

    /// What was learned about the item with this [`CompletionItem::id`] since the list was handed over: Markdown
    /// for the card, and edits elsewhere that go in with it.
    pub fn document_completion(
        &mut self,
        id: usize,
        documentation: &str,
        edits: Vec<horizon_tooling::lsp_features::TextEdit>,
    ) {
        if let Some(narrowing) = &mut self.hosting.narrowing
            && let Some(at) = narrowing.items.iter().position(|item| item.id == id)
        {
            narrowing.items[at].documentation = Some(documentation.to_owned());
            if !edits.is_empty() {
                narrowing.edits.resize_with(narrowing.items.len(), Vec::new);
                narrowing.edits[at].clone_from(&edits);
            }
        }
        if self.services.document_completion(id, documentation, edits) {
            self.annotations.request_redraw();
        }
    }

    /// Writes edits above the caret that belong to what was just written. They are undone with it.
    pub fn apply_import(
        &mut self,
        edits: &[horizon_tooling::lsp_features::TextEdit],
        encoding: horizon_tooling::PositionEncodingKind,
    ) -> bool {
        let applied = crate::editor_services::apply_lsp_edits(&mut self.doc, edits, encoding);
        if applied {
            self.reconcile_folds();
            self.ensure_highlight();
            self.annotations.request_redraw();
        }
        applied
    }

    /// Whether completions handed to `update_completions` are being narrowed as typing goes on.
    pub fn completions_narrowing(&self) -> bool {
        self.hosting.narrowing.is_some() && !self.services.completions().is_empty()
    }

    /// Keep the completions up for what was typed since they were last narrowed. Before anything
    /// else sees the text change, or the list would be closed for being stale.
    pub(super) fn narrow_completions(&mut self) {
        let Some(narrowing) = self.hosting.narrowing.as_ref() else {
            return;
        };
        let caret = self.doc.caret();
        let stamp = (self.doc.version(), caret, self.doc.anchor());
        let fresh = narrowing.stamp.is_none();
        if narrowing.stamp == Some(stamp) && !self.services.completions().is_empty() {
            return;
        }
        let start = narrowing.start;
        // Further carets write the same, so the list goes by the one that was set last.
        let typed = ((fresh || !self.services.completions().is_empty())
            && !self.doc.has_selection()
            && caret.line == start.line
            && caret.column >= start.column)
            .then(|| self.doc.line_at(caret.line).get(start.column..caret.column))
            .flatten()
            // What the host takes for the word can have other characters in it, but those typed since are letters.
            .filter(|typed| {
                let since = typed.get(narrowing.asked.column.saturating_sub(start.column)..);
                since
                    .unwrap_or(typed)
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_')
            })
            .map(str::to_owned);
        let Some(typed) = typed else {
            // Left the word: nothing is narrowed and the list is closed the way it always was.
            self.hosting.narrowing = None;
            return;
        };
        let narrowing = self.hosting.narrowing.as_ref().expect("checked above");
        let ranked = ranked(&narrowing.items, &typed);
        let items: Vec<CompletionItem> =
            ranked.iter().map(|&i| narrowing.items[i].clone()).collect();
        let edits: Vec<Vec<horizon_tooling::lsp_features::TextEdit>> = if narrowing.edits.is_empty()
        {
            Vec::new()
        } else {
            ranked
                .iter()
                .map(|&i| narrowing.edits.get(i).cloned().unwrap_or_default())
                .collect()
        };
        if items.is_empty() {
            self.hosting.narrowing = None;
            self.services.close_completions();
            return;
        }
        // The end is behind the caret for a host that replaces the rest of the word, and goes along with it.
        let behind = narrowing.end.column.saturating_sub(narrowing.asked.column);
        let range = TextRange::new(start, TextPosition::new(caret.line, caret.column + behind));
        self.services
            .set_completions_with_lsp_edits(&self.doc, items, Some(range), edits);
        self.services.mark_typed(&typed);
        if let Some(narrowing) = self.hosting.narrowing.as_mut() {
            narrowing.stamp = Some(stamp);
        }
    }

    // ---- Decorations -----------------------------------------------------------------------

    /// A few words after the end of some lines in a pill, faint (the value a variable came to
    /// while the debugger is paused). Empty for none. More than one on a line go side by side.
    pub fn set_inline_hints(&mut self, hints: Vec<InlineHint>) {
        let mut hints: Vec<InlineHint> = hints
            .into_iter()
            .filter(|hint| !hint.text.is_empty())
            .map(|hint| InlineHint {
                line: hint.line,
                text: one_line(hint.text),
            })
            .collect();
        hints.sort_by_key(|hint| hint.line);
        self.hosting.inline_hints = hints;
        self.annotations.request_redraw();
    }

    pub fn inline_hints(&self) -> &[InlineHint] {
        &self.hosting.inline_hints
    }

    /// A note about the line the caret is on, fainter than a hint and after it, only while the
    /// caret is on that line (who last changed it, git blame). `None` for none.
    pub fn set_line_note(&mut self, note: Option<InlineHint>) {
        self.hosting.line_note = note.map(|note| InlineHint {
            line: note.line,
            text: one_line(note.text),
        });
        self.annotations.request_redraw();
    }

    pub fn line_note(&self) -> Option<&InlineHint> {
        self.hosting.line_note.as_ref()
    }

    /// Runs of lines with a colour behind them, under the selection. Where runs meet the last one
    /// is the colour. Empty for none.
    pub fn set_line_highlights(&mut self, highlights: Vec<LineHighlight>) {
        self.hosting.highlights_in_order =
            highlights.is_sorted_by(|one, next| one.line.saturating_add(one.count) <= next.line);
        self.hosting.line_highlights = highlights;
        self.annotations.request_redraw();
    }

    pub fn line_highlights(&self) -> &[LineHighlight] {
        &self.hosting.line_highlights
    }

    /// Pieces of lines with a colour behind them (the words of a diff). Empty for none.
    pub fn set_range_highlights(&mut self, mut highlights: Vec<RangeHighlight>) {
        highlights.sort_by_key(|highlight| highlight.line);
        self.hosting.range_highlights = highlights;
        self.annotations.request_redraw();
    }

    pub fn range_highlights(&self) -> &[RangeHighlight] {
        &self.hosting.range_highlights
    }

    pub(super) fn line_highlight(&self, line: usize) -> Option<&LineHighlight> {
        let runs = &self.hosting.line_highlights;
        let has = |run: &&LineHighlight| run.line <= line && line - run.line < run.count;
        if self.hosting.highlights_in_order {
            runs[..runs.partition_point(|run| run.line <= line)].last().filter(has)
        } else {
            runs.iter().rev().find(has)
        }
    }

    pub(super) fn paint_range_highlights(
        &self,
        canvas: &mut Canvas,
        line: usize,
        row_start: usize,
        row_end: usize,
        row: &super::shaped::Row,
        y: f32,
        row_h: f32,
    ) {
        let list = &self.hosting.range_highlights;
        if list.is_empty() {
            return;
        }
        let text = self.doc.line_at(line);
        let first = list.partition_point(|range| range.line < line);
        for range in list[first..].iter().take_while(|range| range.line == line) {
            if range.length == 0 {
                continue;
            }
            let from = floor_boundary(text, range.column).max(row_start);
            let to = floor_boundary(text, range.column.saturating_add(range.length)).min(row_end);
            if to <= from {
                continue;
            }
            for (x, width) in row.boxes(from, to) {
                canvas.fill_rect(Rect::new(x, y, width, row_h), range.color);
            }
        }
    }

    fn hint_run(&self, line: usize) -> &[InlineHint] {
        let hints = &self.hosting.inline_hints;
        let first = hints.partition_point(|hint| hint.line < line);
        let count = hints[first..]
            .iter()
            .take_while(|hint| hint.line == line)
            .count();
        &hints[first..first + count]
    }

    fn hint_px(&self) -> f32 {
        (self.font_px * 0.85).max(8.0)
    }

    /// How far the hints of a line push what follows them (agent hints, jump markers).
    pub(super) fn inline_hint_width(&self, font: &Font, line: usize) -> f32 {
        let px = self.hint_px();
        self.hint_run(line)
            .iter()
            .map(|hint| font.measure(&hint.text, px).x + HINT_GAP)
            .sum()
    }

    /// The hints of a line after the end of its text, on its last row. Returns where what follows
    /// them can start.
    pub(super) fn paint_inline_hints(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        theme: &Theme,
        line: usize,
        mut x: f32,
        y: f32,
        row_h: f32,
    ) -> f32 {
        let px = self.hint_px();
        for hint in self.hint_run(line) {
            let width = font.measure(&hint.text, px).x;
            canvas.text(
                font,
                &hint.text,
                Vec2::new(x, y + (row_h - font.line_height(px)) * 0.5),
                px,
                theme.quiet(),
            );
            x += width + HINT_GAP;
        }
        x
    }

    /// What is wrong with a line, after its text and cut where the view ends. Returns whether it was
    /// painted.
    pub(super) fn paint_problem(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        theme: &Theme,
        line: usize,
        x: f32,
        right: f32,
        y: f32,
        row_h: f32,
    ) -> bool {
        if !self.problem_text {
            return false;
        }
        let Some((severity, message)) = self.services.problem_of(line) else {
            return false;
        };
        let text = message.lines().next().unwrap_or_default().trim_end();
        let px = self.hint_px();
        let x = x + 2.0 * HINT_GAP;
        let room = right - x - HINT_GAP;
        if text.is_empty() || room < LEAST_PROBLEM {
            return false;
        }
        let ink = match severity {
            DiagnosticSeverity::Error => theme.danger,
            _ => theme.warning(),
        }
        .with_alpha(PROBLEM_INK);
        let at = Vec2::new(x, y + (row_h - font.line_height(px)) * 0.5);
        if font.measure(text, px).x <= room {
            canvas.text(font, text, at, px, ink);
            if line == self.doc.caret().line && text.len() == message.trim_end().len() {
                self.services.told_in_line(line);
            }
        } else {
            let more = "\u{2026}";
            let kept = room - font.measure(more, px).x;
            let cut = floor_boundary(text, font.index_at_x(text, kept, px));
            let head = text[..cut].trim_end();
            canvas.text(font, head, at, px, ink);
            let end = Vec2::new(x + font.measure(head, px).x, at.y);
            canvas.text(font, more, end, px, ink);
        }
        true
    }

    /// The note of the caret's line, when the caret is on it. Returns whether it was painted.
    pub(super) fn paint_line_note(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        theme: &Theme,
        line: usize,
        x: f32,
        y: f32,
        row_h: f32,
    ) -> bool {
        let Some(note) = self.hosting.line_note.as_ref() else {
            return false;
        };
        if note.line != line || self.doc.caret().line != line || self.prediction.is_some() {
            return false;
        }
        let px = self.hint_px();
        canvas.text(
            font,
            &note.text,
            Vec2::new(x, y + (row_h - font.line_height(px)) * 0.5),
            px,
            theme.quiet().with_alpha(NOTE_INK),
        );
        true
    }

    // ---- Folding ---------------------------------------------------------------------------

    /// The ranges a language server said fold, `None` when it has said none.
    pub fn native_folding_ranges(&self) -> Option<&[FoldingRange]> {
        self.hosting
            .native_folds
            .as_ref()
            .map(|folds| folds.ranges.as_slice())
    }

    /// Fold by a language server's ranges, instead of the brackets and the indent (or besides them
    /// with `supplement`, the server only has the symbols). `None` goes back to the editor's own.
    /// Ranges that are empty or past the end of the text are left out.
    pub fn set_native_folding_ranges(
        &mut self,
        ranges: Option<Vec<FoldingRange>>,
        supplement: bool,
    ) {
        self.hosting.native_folds = ranges.map(|ranges| NativeFolds {
            ranges: ranges
                .into_iter()
                .filter(|range| range.end > range.start)
                .collect(),
            complete: !supplement,
        });
        self.hosting.native_rev = self.hosting.native_rev.wrapping_add(1);
        self.annotations.request_redraw();
    }

    /// The folds the editor finds, with the server's ranges put in for them or beside them.
    pub(super) fn merge_native_folds(&self, found: Vec<FoldRange>) -> Vec<FoldRange> {
        let Some(native) = self.hosting.native_folds.as_ref() else {
            return found;
        };
        let lines = self.doc.line_count();
        let kind_of = |kind: &Option<String>| match kind.as_deref() {
            Some("comment") => FoldKind::Comment,
            Some("region") => FoldKind::Region,
            Some("imports") => FoldKind::Imports,
            _ => FoldKind::Braces,
        };
        let theirs = native
            .ranges
            .iter()
            .filter(|range| range.end < lines)
            .map(|range| FoldRange {
                start: range.start,
                end: range.end,
                kind: kind_of(&range.kind),
            });
        let mut ranges = if native.complete { Vec::new() } else { found };
        ranges.extend(theirs);
        ranges.sort_by_key(|fold| (fold.start, fold.end));
        ranges.dedup_by_key(|fold| (fold.start, fold.end));
        ranges
    }

    /// Puts the caret at the partner of the bracket it touches, on the same side of it. `false`
    /// where it touches none.
    pub fn go_to_bracket(&mut self) -> bool {
        let Some((here, there)) = compute_bracket_pair(&self.doc, |line| self.line_spans(line), usize::MAX)
        else {
            return false;
        };
        let behind = usize::from(self.doc.caret().column > here.column);
        self.doc
            .move_to(TextPosition::new(there.line, there.column + behind), false);
        self.reveal_caret();
        true
    }

    /// Without it nothing folds by a key or the pointer, and there are no chevrons. What the host folds with
    /// [`fold_lines`](Self::fold_lines) still does, and it has to show it itself, as with [`set_blank_rows`](Self::set_blank_rows).
    pub fn set_folding(&mut self, enabled: bool) {
        if self.folding != enabled {
            self.folding = enabled;
            self.hosting.native_rev += 1;
            self.annotations.request_redraw();
        }
    }

    /// Whether a line starts a range that folds (the chevron in the gutter is there for it).
    pub fn can_fold(&self, line: usize) -> bool {
        if line >= self.doc.line_count() {
            return false;
        }
        self.ensure_syntax_folds();
        self.is_collapsed_start(line) || self.cache.borrow().fold_from(line).is_some()
    }

    /// Whether a line is folded, its range closed up after it.
    pub fn is_folded(&self, line: usize) -> bool {
        self.is_collapsed_start(line)
    }

    /// The lines that are folded, the ones that stay visible.
    pub fn folded_lines(&self) -> Vec<usize> {
        self.folded.iter().map(|&(start, _)| start).collect()
    }

    /// Fold every range as deep as a level and deeper: 1 folds everything there is, 2 leaves the
    /// outermost open (the keys of a file's top object, folded each). The caret goes to the end of
    /// the line that stays when it was in what folded.
    pub fn fold_all(&mut self, level: usize) {
        self.close_ranges(|at, _, _| at >= level);
    }

    /// Fold the ranges of just this level, 1 for the outermost. The one the caret is in stays open.
    pub fn fold_level(&mut self, level: usize) {
        let caret = self.doc.caret().line;
        self.close_ranges(|at, start, end| at == level && !(start..=end).contains(&caret));
    }

    /// Fold every range of a kind, such as the comments of more than one line or what is between `#region` and
    /// `#endregion`.
    pub fn fold_kind(&mut self, kind: FoldKind) {
        let ranges = self.ranges_of_kind(kind);
        self.fold_lines(&ranges);
    }

    /// Open every range of a kind.
    pub fn unfold_kind(&mut self, kind: FoldKind) {
        let starts: Vec<usize> = self.ranges_of_kind(kind).into_iter().map(|(start, _)| start).collect();
        self.unfold_lines(&starts);
    }

    fn ranges_of_kind(&self, kind: FoldKind) -> Vec<(usize, usize)> {
        self.ensure_syntax_folds();
        let cache = self.cache.borrow();
        let folds = cache.syntax_folds.iter().filter(|fold| fold.kind == kind && fold.end > fold.start);
        folds.map(|fold| (fold.start, fold.end)).collect()
    }

    /// Fold the innermost range around the caret and all that is in it.
    pub fn fold_at_caret_and_inside(&mut self) {
        let Some((from, to)) = self.range_around_caret() else {
            return;
        };
        self.close_ranges(|_, start, end| start >= from && end <= to);
    }

    /// Open the innermost range around the caret and all that is folded in it.
    pub fn unfold_at_caret_and_inside(&mut self) {
        let Some((from, to)) = self.range_around_caret() else {
            return;
        };
        let inside = |start: usize, end: usize| start >= from && end <= to;
        for &(start, _) in self.folded.iter().filter(|&&(start, end)| inside(start, end)) {
            self.doc.unfold(start);
        }
        self.folded.retain(|&(start, end)| !inside(start, end));
        self.annotations.request_redraw();
    }

    /// Fold everything that isn't around the caret or in the range that it is in.
    pub fn fold_all_but_here(&mut self) {
        let here = self.range_around_caret();
        self.close_ranges(|_, start, end| here.is_none_or(|(from, to)| end < from || start > to));
    }

    /// Open everything that isn't around the caret or in the range that it is in.
    pub fn unfold_all_but_here(&mut self) {
        let here = self.range_around_caret();
        let away = |&(start, end): &(usize, usize)| here.is_none_or(|(from, to)| end < from || start > to);
        let starts: Vec<usize> = self.folded.iter().filter(|fold| away(fold)).map(|&(start, _)| start).collect();
        self.unfold_lines(&starts);
    }

    /// Puts the caret on the line where the range around it begins, and from there on the one that this lies in. `false`
    /// where there is none.
    pub fn go_to_parent_fold(&mut self) -> bool {
        self.ensure_syntax_folds();
        let caret = self.doc.caret().line;
        let parent = {
            let cache = self.cache.borrow();
            let around = cache.syntax_folds.iter().filter(|fold| fold.start < caret && caret <= fold.end);
            around.map(|fold| fold.start).max()
        };
        let Some(line) = parent else {
            return false;
        };
        let text = self.doc.line_at(line);
        let column = text.len() - text.trim_start().len();
        self.doc.move_to(TextPosition::new(line, column), false);
        self.reveal_caret();
        true
    }

    /// Opens what is folded under each of these lines.
    pub fn unfold_lines(&mut self, starts: &[usize]) {
        for &start in starts {
            self.doc.unfold(start);
        }
        self.folded.retain(|(start, _)| !starts.contains(start));
        self.annotations.request_redraw();
    }

    /// The innermost range that can be folded and has the caret in it, open or not.
    fn range_around_caret(&self) -> Option<(usize, usize)> {
        self.ensure_syntax_folds();
        let caret = self.doc.caret().line;
        let cache = self.cache.borrow();
        let around = (cache.syntax_folds.iter())
            .filter(|fold| fold.end > fold.start && fold.start <= caret && caret <= fold.end);
        let start = around.min_by_key(|fold| fold.end - fold.start)?.start;
        cache.fold_from(start).map(|fold| (start, fold.end))
    }

    /// Folds the ranges `which` picks by how deep they lie, 1 for the outermost, and by their first and last line.
    fn close_ranges(&mut self, which: impl Fn(usize, usize, usize) -> bool) {
        self.ensure_syntax_folds();
        let folds: Vec<(usize, usize)> = self
            .cache
            .borrow()
            .syntax_folds
            .iter()
            .filter(|fold| fold.end > fold.start)
            .map(|fold| (fold.start, fold.end))
            .collect();
        let mut ends: Vec<usize> = Vec::new();
        let mut last = None;
        let mut targets = Vec::new();
        for (start, end) in folds {
            if last == Some(start) {
                continue;
            }
            last = Some(start);
            while ends.last().is_some_and(|&open| open < start) {
                ends.pop();
            }
            if which(ends.len() + 1, start, end) {
                targets.push((start, end));
            }
            ends.push(end);
        }
        self.fold_lines(&targets);
    }

    /// Folds lines whatever they are, such as those that a comparison has nothing to say about. The first one of each range stays, and
    /// the caret goes to its end when it was in what folded.
    pub fn fold_lines(&mut self, ranges: &[(usize, usize)]) {
        if ranges.is_empty() {
            return;
        }
        for &(start, end) in ranges {
            self.collapse_range(start, end);
        }
        let caret = self.doc.caret();
        let hiding = self
            .folded
            .iter()
            .filter(|&&(start, end)| caret.line > start && caret.line <= end)
            .map(|&(start, _)| start)
            .min();
        if let Some(start) = hiding {
            self.doc.move_to(
                TextPosition::new(start, self.doc.line_at(start).len()),
                false,
            );
        }
        self.annotations.request_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_prefers_the_start_then_within_then_letters_in_order() {
        let item = |label: &str, boost| CompletionItem {
            label: label.into(),
            boost,
            ..CompletionItem::default()
        };
        let items = [
            item("eprintln", 0),
            item("Println", 0),
            item("push", 0),
            item("println", 0),
            item("apron", 30),
        ];
        assert_eq!(ranked(&items, "pri"), [3, 1, 0]);
        assert_eq!(ranked(&items, "pus"), [2]);
        assert!(ranked(&items, "xyz").is_empty());
        // Nothing typed yet, so what was taken lately and then the host's order.
        assert_eq!(ranked(&items, ""), [4, 0, 1, 2, 3]);
    }

    #[test]
    fn the_caret_goes_to_the_other_bracket_and_back_on_the_same_side() {
        let mut editor = CodeEditor::new("fn a() {\n    b(1);\n}\n");
        let at = |line, column| TextPosition::new(line, column);
        // In front of the opening one, then behind it.
        editor.document_mut().move_to(at(0, 7), false);
        assert!(editor.go_to_bracket());
        assert_eq!(editor.document().caret(), at(2, 0));
        assert!(editor.go_to_bracket());
        assert_eq!(editor.document().caret(), at(0, 7));
        editor.document_mut().move_to(at(0, 8), false);
        assert!(editor.go_to_bracket());
        assert_eq!(editor.document().caret(), at(2, 1));
        // None touched, nothing moves.
        editor.document_mut().move_to(at(0, 1), false);
        assert!(!editor.go_to_bracket());
        assert_eq!(editor.document().caret(), at(0, 1));
    }

    #[test]
    fn a_block_that_is_over_does_not_stay_at_the_top() {
        // outer 0..=9 with one 1..=3 and two 5..=8 in it.
        let text = "outer {\n  one {\n    a\n  }\n\n  two {\n    b\n    c\n  }\n}\n";
        let editor = CodeEditor::new(text);
        let at_the_top = |first: usize| editor.sticky_above(first..11);
        assert!(at_the_top(0).is_empty());
        // Two headers would cover the rows 2 and 3, and what is below them is no longer in the first block.
        assert_eq!(at_the_top(2), [0]);
        assert_eq!(at_the_top(3), [0]);
        assert_eq!(at_the_top(5), [0, 5]);
        assert_eq!(at_the_top(7), [0]);
        assert!(at_the_top(9).is_empty());
    }

    #[test]
    fn hints_are_one_line() {
        assert_eq!(one_line("a\r\nb\nc".to_owned()), "a b c");
        assert_eq!(one_line("plain".to_owned()), "plain");
    }

    #[test]
    fn boundary_floors_inside_a_character() {
        assert_eq!(floor_boundary("aé", 2), 1);
        assert_eq!(floor_boundary("aé", 99), 3);
    }

    #[test]
    fn external_edit_counts_the_version_up() {
        let mut editor = CodeEditor::new("one\ntwo\n");
        let before = editor.document().version();
        assert!(editor.replace_range(TextPosition::new(0, 0), TextPosition::new(0, 3), "1"));
        assert!(editor.document().version() > before);
        assert_eq!(editor.document().line_at(0), "1");
        assert!(!editor.replace_range(TextPosition::new(9, 0), TextPosition::new(9, 1), "x"));
    }

    #[test]
    fn external_edit_is_made_in_a_read_only_editor() {
        let mut editor = CodeEditor::new("abc");
        editor.read_only = true;
        assert!(editor.replace_range(TextPosition::new(0, 1), TextPosition::new(0, 2), "XY"));
        assert_eq!(editor.document().line_at(0), "aXYc");
    }

    #[test]
    fn scroll_fraction_before_paint_is_kept_for_the_paint() {
        let mut editor = CodeEditor::new("a\nb\nc");
        assert_eq!(editor.first_visible_line(), 0);
        assert_eq!(editor.visible_line_count(), 0);
        editor.set_scroll_fraction(0.5);
        assert_eq!(editor.take_pending_scroll_fraction(), Some(0.5));
        assert_eq!(editor.scroll_fraction(), 0.);
    }

    #[test]
    fn highlights_cover_their_lines() {
        let mut editor = CodeEditor::new("a\nb\nc");
        let color = Color::rgba(1., 0., 0., 0.2);
        editor.set_line_highlights(vec![LineHighlight {
            line: 1,
            count: 2,
            color,
            number: None,
        }]);
        let is_marked = |editor: &CodeEditor| [0, 1, 2].map(|line| editor.line_highlight(line).is_some());
        assert_eq!(is_marked(&editor), [false, true, true]);
        editor.set_line_highlights(Vec::new());
        assert_eq!(is_marked(&editor), [false; 3]);
    }

    #[test]
    fn hover_at_is_forgotten_when_the_text_changes() {
        let mut editor = CodeEditor::new("hello world");
        editor.set_hover_at(
            HoverInfo {
                contents: "x".into(),
                ..HoverInfo::default()
            },
            TextPosition::new(0, 6),
        );
        assert_eq!(editor.hover_anchor(), Some(TextPosition::new(0, 6)));
        editor.replace_range(TextPosition::new(0, 0), TextPosition::new(0, 1), "J");
        assert_eq!(editor.hover_anchor(), None);
        editor.set_hover(None);
        assert!(editor.services().hover().is_none());
    }

    #[test]
    fn word_range_covers_the_word() {
        let editor = CodeEditor::new("let foo_bar = 1;");
        let range = editor.word_range_at(TextPosition::new(0, 6)).unwrap();
        assert_eq!(range.start.column, 4);
        assert_eq!(range.end.column, 11);
        assert!(editor.word_range_at(TextPosition::new(0, 12)).is_none());
    }

    #[test]
    fn narrowing_keeps_the_list_while_typing() {
        let mut editor = CodeEditor::new("pr");
        editor
            .document_mut()
            .move_to(TextPosition::new(0, 2), false);
        let item = |label: &str| CompletionItem {
            label: label.into(),
            ..Default::default()
        };
        editor.update_completions(
            vec![item("print"), item("println"), item("push")],
            None,
            Vec::new(),
        );
        // What doesn't go with the word was offered for an earlier one.
        assert_eq!(editor.services().completions().len(), 2);
        editor.insert_text("i");
        editor.narrow_completions();
        let labels: Vec<_> = editor
            .services()
            .completions()
            .iter()
            .map(|item| item.label.as_str())
            .collect();
        assert_eq!(labels, ["print", "println"]);
        editor.insert_text("z");
        editor.narrow_completions();
        assert!(editor.services().completions().is_empty());
    }
}
