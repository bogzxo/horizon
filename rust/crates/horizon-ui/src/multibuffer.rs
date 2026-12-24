//! A multibuffer: live, editable slices (excerpts) of text documents stacked into one scrolling list of rows, with a
//! header over each excerpt and a gap row where lines of the same document are left out between two excerpts.
//! Port of `UIMultibuffer` and `MultibufferEditor` of Horizon.UI.
//!
//! An excerpt holds its document by handle (`SharedDocument`), so two excerpts of one file, or an excerpt and an
//! editor, see the same text. What is typed in a row is typed into the document under it with the document's own
//! editing (auto pair, indent, undo), and the other excerpts of that document follow the lines that came and went.
use std::cell::{Cell, Ref, RefCell};
use std::collections::HashSet;

use std::rc::Rc;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};
use horizon_syntax::{HighlightResult, Highlighter, Language};
use horizon_text::{EditRange, TextDocument, TextPosition};
use unicode_segmentation::UnicodeSegmentation;

use crate::commands::CaretReach;
use crate::{Action, EventCtx, Paint, Theme, Widget};

/// A text document more than one excerpt (or editor) works on.
pub type SharedDocument = Rc<RefCell<TextDocument>>;

/// A document made shareable.
pub fn shared_document(document: TextDocument) -> SharedDocument {
    Rc::new(RefCell::new(document))
}

/// The padding round the rows, the same on every side.
const PADDING: f32 = 4.0;
/// How wide the scroll bar is.
const BAR: f32 = 8.0;
/// How long a press may be from the one before it to count as the next of a double or triple click, in seconds.
const CLICK_SECONDS: f64 = 0.4;
/// A blink of the caret, in seconds.
const BLINK: f32 = 0.53;

fn byte_to_char_col(line: &str, byte_col: usize) -> usize {
    let b = floor_boundary(line, byte_col);
    line[..b].chars().count()
}

/// The nearest place at or before `byte` that a character begins at, or the end of the line.
fn floor_boundary(line: &str, byte: usize) -> usize {
    let mut b = byte.min(line.len());
    while !line.is_char_boundary(b) {
        b -= 1;
    }
    b
}

fn char_to_byte_col(line: &str, char_col: usize) -> usize {
    line.char_indices()
        .nth(char_col)
        .map_or(line.len(), |(b, _)| b)
}

fn grapheme_prev(line: &str, byte_col: usize) -> usize {
    let mut prev = 0usize;
    for (i, _) in line.grapheme_indices(true) {
        if i >= byte_col {
            return prev;
        }
        prev = i;
    }
    prev
}

fn grapheme_next(line: &str, byte_col: usize) -> usize {
    for (i, g) in line.grapheme_indices(true) {
        let next = i + g.len();
        if i == byte_col {
            return next;
        }
        if i > byte_col {
            return i;
        }
    }
    line.len()
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MultibufferRowKind {
    Header,
    Code,
    Gap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MultibufferRow {
    pub kind: MultibufferRowKind,
    pub excerpt_index: usize,
    /// The line in the excerpt's document; for a gap the first line left out.
    pub source_line: usize,
    pub gap_line_count: usize,
}

/// A live slice of a document projected into a multibuffer.
pub struct MultibufferExcerpt {
    document: SharedDocument,
    pub title: String,
    pub file_path: Option<String>,
    pub start_line: usize,
    pub end_line: usize,
    pub collapsed: bool,
    pub highlighted_line: Option<usize>,
    pub match_lines: HashSet<usize>,
    highlighter: Option<Highlighter>,
    /// The colours of the document's text, made when an excerpt is painted and the text changed since.
    highlight: RefCell<HighlightResult>,
    highlight_version: Cell<u64>,
}

impl MultibufferExcerpt {
    /// An excerpt of the lines `start_line` to `end_line` (both included, zero based) of a document that other
    /// excerpts may share.
    pub fn new(
        document: SharedDocument,
        title: impl Into<String>,
        file_path: Option<String>,
        start_line: usize,
        end_line: usize,
    ) -> Self {
        let max = document.borrow().line_count().saturating_sub(1);
        let start = start_line.min(max);
        let end = end_line.max(start).min(max);
        let highlighter = file_path
            .as_deref()
            .and_then(Language::from_path)
            .map(Highlighter::new);
        let excerpt = Self {
            document,
            title: title.into(),
            file_path,
            start_line: start,
            end_line: end,
            collapsed: false,
            highlighted_line: None,
            match_lines: HashSet::new(),
            highlighter,
            highlight: RefCell::new(HighlightResult::default()),
            highlight_version: Cell::new(u64::MAX),
        };
        excerpt.ensure_highlight();
        excerpt
    }

    /// An excerpt of a document nothing else shares.
    pub fn owned(
        document: TextDocument,
        title: impl Into<String>,
        file_path: Option<String>,
        start_line: usize,
        end_line: usize,
    ) -> Self {
        Self::new(
            shared_document(document),
            title,
            file_path,
            start_line,
            end_line,
        )
    }

    /// The document the excerpt shows a part of.
    pub fn document(&self) -> &SharedDocument {
        &self.document
    }

    pub fn line_count(&self) -> usize {
        if self.end_line >= self.start_line {
            self.end_line - self.start_line + 1
        } else {
            0
        }
    }

    /// The colours of the document's text brought up to date with what it says now. Nothing is done for an
    /// excerpt whose colours are current, and none are made for one that is never painted.
    fn ensure_highlight(&self) {
        let Ok(document) = self.document.try_borrow() else {
            return;
        };
        let version = document.version();
        if self.highlight_version.get() == version {
            return;
        }
        if let Some(highlighter) = &self.highlighter {
            *self.highlight.borrow_mut() = highlighter.highlight(&document.text());
        }
        self.highlight_version.set(version);
    }
}

/// How an excerpt follows the documents under it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SyncMode {
    /// A document changed somewhere else (another editor of it) moves the excerpts of it on the next
    /// [`UiMultibuffer::sync_if_needed`], which an editor calls every tick, and before every edit of the buffer.
    #[default]
    Automatic,
    /// The excerpts are left as they are, however the documents change, until [`UiMultibuffer::sync`] is called.
    /// For a caller that makes many edits to a document and wants the rows to change once.
    Manual,
}

/// How a search compares text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FindOptions {
    /// Capitals only match capitals. Without it `a` finds `A`.
    pub case_sensitive: bool,
    /// A match has no letter, digit or underscore either side of it.
    pub whole_word: bool,
}

/// One place a search found text: a row of code and the byte columns the text is between.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FindMatch {
    pub row: usize,
    pub start: usize,
    pub end: usize,
}

/// The places in a line `needle` is at, as byte columns of the line. Without `case_sensitive` the needle is
/// expected in lower case, and matches are found even where lower-casing the line changes its length.
fn line_matches(line: &str, needle: &str, options: FindOptions) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    if needle.is_empty() {
        return found;
    }
    let whole = |start: usize, end: usize| {
        !options.whole_word
            || (line[..start]
                .chars()
                .next_back()
                .is_none_or(|c| !is_word_char(c))
                && line[end..].chars().next().is_none_or(|c| !is_word_char(c)))
    };
    if options.case_sensitive || line.is_ascii() {
        let lowered;
        let hay = if options.case_sensitive {
            line
        } else {
            lowered = line.to_ascii_lowercase();
            &lowered
        };
        let mut from = 0;
        while let Some(at) = hay[from..].find(needle) {
            let start = from + at;
            let end = start + needle.len();
            if whole(start, end) {
                found.push((start, end));
            }
            from = end;
        }
        return found;
    }
    // Lower-casing can change the length of a line, so what is found is mapped back to the line it came from.
    let mut hay = String::with_capacity(line.len());
    let mut origin: Vec<usize> = Vec::with_capacity(line.len() + 1);
    for (at, ch) in line.char_indices() {
        for lower in ch.to_lowercase() {
            let before = hay.len();
            hay.push(lower);
            origin.extend(std::iter::repeat_n(at, hay.len() - before));
        }
    }
    origin.push(line.len());
    let mut from = 0;
    while let Some(at) = hay[from..].find(needle) {
        let start = from + at;
        let end = start + needle.len();
        let first = origin[start];
        let last = origin[end - 1];
        let last_len = line[last..].chars().next().map_or(1, char::len_utf8);
        let (first, last_end) = (first, last + last_len);
        if whole(first, last_end) {
            found.push((first, last_end));
        }
        from = end;
    }
    found
}

/// What one action did to more than one document, so it can be taken back (and done again) in one go.
struct UndoGroup {
    /// The documents, in the order the action reached them, with how many undo steps it made in each and the state
    /// of each (for an undo: after the action; for a redo: after it was taken back).
    documents: Vec<GroupDocument>,
}

struct GroupDocument {
    document: SharedDocument,
    steps: usize,
    state: u64,
}

impl UndoGroup {
    fn state_of(&self, document: &SharedDocument) -> Option<u64> {
        self.documents
            .iter()
            .find(|d| Rc::ptr_eq(&d.document, document))
            .map(|d| d.state)
    }

    /// Whether every document of the group is where the group left it.
    fn intact(&self, redo: bool) -> bool {
        self.documents
            .iter()
            .all(|d| d.document.borrow().history_step(redo) == Some(d.state))
    }
}

/// The group an action is making: the documents it edited and in how many steps.
#[derive(Default)]
struct OpenGroup {
    depth: usize,
    documents: Vec<(SharedDocument, usize)>,
}

/// The most groups kept to take back.
const MOST_GROUPS: usize = 128;

/// The rows of some excerpts, one after the other.
#[derive(Default)]
pub struct UiMultibuffer {
    excerpts: Vec<MultibufferExcerpt>,
    rows: Vec<MultibufferRow>,
    last_versions: Vec<u64>,
    /// How many lines each excerpt's document had when the excerpts were last brought up to date.
    last_lines: Vec<usize>,
    /// Counted up whenever the rows are made again, for whoever caches what they are laid out as.
    revision: u64,
    sync_mode: SyncMode,
    undo_groups: Vec<UndoGroup>,
    redo_groups: Vec<UndoGroup>,
    open_group: Option<OpenGroup>,
}

impl Drop for UiMultibuffer {
    fn drop(&mut self) {
        if let Some(g) = self.open_group.take() {
            for (d, _) in g.documents {
                if let Ok(mut doc) = d.try_borrow_mut() {
                    doc.end_undo_group();
                }
            }
        }
    }
}
impl UiMultibuffer {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn excerpts(&self) -> &[MultibufferExcerpt] {
        &self.excerpts
    }
    pub fn excerpts_mut(&mut self) -> &mut [MultibufferExcerpt] {
        &mut self.excerpts
    }
    pub fn rows(&self) -> &[MultibufferRow] {
        &self.rows
    }
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.excerpts.is_empty()
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn add_excerpt(&mut self, excerpt: MultibufferExcerpt) -> usize {
        let idx = self.excerpts.len();
        {
            let document = excerpt.document.borrow();
            self.last_versions.push(document.version());
            self.last_lines.push(document.line_count());
        }
        self.excerpts.push(excerpt);
        self.rebuild_rows();
        idx
    }
    pub fn clear(&mut self) {
        self.excerpts.clear();
        self.last_versions.clear();
        self.last_lines.clear();
        while self.open_group.is_some() {
            self.end_group();
        }
        self.undo_groups.clear();
        self.redo_groups.clear();
        self.rebuild_rows();
    }

    pub fn sync_mode(&self) -> SyncMode {
        self.sync_mode
    }

    pub fn set_sync_mode(&mut self, mode: SyncMode) {
        self.sync_mode = mode;
    }

    /// Whether a document under an excerpt changed since the excerpts were last brought up to date.
    pub fn is_stale(&self) -> bool {
        self.last_versions.len() != self.excerpts.len()
            || self
                .excerpts
                .iter()
                .zip(&self.last_versions)
                .any(|(e, v)| e.document.borrow().version() != *v)
    }

    pub fn toggle_collapse(&mut self, excerpt_index: usize) -> bool {
        if let Some(ex) = self.excerpts.get_mut(excerpt_index) {
            ex.collapsed = !ex.collapsed;
            self.rebuild_rows();
            true
        } else {
            false
        }
    }
    pub fn set_collapsed(&mut self, excerpt_index: usize, collapsed: bool) -> bool {
        if let Some(ex) = self.excerpts.get_mut(excerpt_index) {
            if ex.collapsed != collapsed {
                ex.collapsed = collapsed;
                self.rebuild_rows();
            }
            true
        } else {
            false
        }
    }
    /// More lines of the document shown above and below an excerpt, opened if it was collapsed.
    pub fn expand_context(
        &mut self,
        excerpt_index: usize,
        lines_above: usize,
        lines_below: usize,
    ) -> bool {
        let Some(ex) = self.excerpts.get_mut(excerpt_index) else {
            return false;
        };
        let max = ex.document.borrow().line_count().saturating_sub(1);
        ex.start_line = ex.start_line.saturating_sub(lines_above).min(max);
        ex.end_line = ex
            .end_line
            .saturating_add(lines_below)
            .min(max)
            .max(ex.start_line);
        ex.collapsed = false;
        self.rebuild_rows();
        true
    }
    /// Lines taken off each end of an excerpt, down to the one it is about (its highlighted line or the middle).
    pub fn contract_context(&mut self, excerpt_index: usize, lines_each_side: usize) -> bool {
        let Some(ex) = self.excerpts.get_mut(excerpt_index) else {
            return false;
        };
        if ex.start_line >= ex.end_line || lines_each_side == 0 {
            return false;
        }
        let anchor = ex
            .highlighted_line
            .filter(|l| *l >= ex.start_line && *l <= ex.end_line)
            .unwrap_or((ex.start_line + ex.end_line) / 2);
        let next_start = ex.start_line.saturating_add(lines_each_side).min(anchor);
        let next_end = ex.end_line.saturating_sub(lines_each_side).max(anchor);
        if next_start == ex.start_line && next_end == ex.end_line {
            return false;
        }
        ex.start_line = next_start;
        ex.end_line = next_end;
        self.rebuild_rows();
        true
    }

    /// The excerpt and the line of its document a row of code shows, `None` for a header or a gap.
    pub fn virtual_line_to_source(&self, virtual_line: usize) -> Option<(usize, usize)> {
        let row = self.rows.get(virtual_line)?;
        if row.kind != MultibufferRowKind::Code {
            return None;
        }
        Some((row.excerpt_index, row.source_line))
    }

    /// The document and the line of it a row of code shows.
    pub fn document_at(&self, virtual_line: usize) -> Option<(SharedDocument, usize)> {
        let (excerpt, line) = self.virtual_line_to_source(virtual_line)?;
        Some((self.excerpts[excerpt].document.clone(), line))
    }

    /// The row of code that shows a line of one excerpt.
    pub fn excerpt_source_to_virtual_line(
        &self,
        excerpt_index: usize,
        source_line: usize,
    ) -> Option<usize> {
        self.rows.iter().position(|r| {
            r.kind == MultibufferRowKind::Code
                && r.excerpt_index == excerpt_index
                && r.source_line == source_line
        })
    }

    /// The first row of code that shows a line of a document, `None` while the line is left out or collapsed.
    pub fn source_to_virtual_line(
        &self,
        document: &SharedDocument,
        source_line: usize,
    ) -> Option<usize> {
        self.rows.iter().position(|r| {
            r.kind == MultibufferRowKind::Code
                && r.source_line == source_line
                && Rc::ptr_eq(&self.excerpts[r.excerpt_index].document, document)
        })
    }

    pub fn excerpt(&self, index: usize) -> Option<&MultibufferExcerpt> {
        self.excerpts.get(index)
    }
    pub fn excerpt_mut(&mut self, index: usize) -> Option<&mut MultibufferExcerpt> {
        self.excerpts.get_mut(index)
    }

    pub fn rebuild_rows(&mut self) {
        self.revision += 1;
        self.rows.clear();
        for i in 0..self.excerpts.len() {
            let (start, end, collapsed, max) = {
                let ex = &self.excerpts[i];
                (
                    ex.start_line,
                    ex.end_line,
                    ex.collapsed,
                    ex.document.borrow().line_count().saturating_sub(1),
                )
            };
            // Lines of the same document left out between this and the one before it
            if i > 0 {
                let prev = &self.excerpts[i - 1];
                let cur = &self.excerpts[i];
                if Rc::ptr_eq(&prev.document, &cur.document)
                    && !prev.collapsed
                    && !cur.collapsed
                    && cur.start_line > prev.end_line + 1
                {
                    self.rows.push(MultibufferRow {
                        kind: MultibufferRowKind::Gap,
                        excerpt_index: i,
                        source_line: prev.end_line + 1,
                        gap_line_count: cur.start_line - prev.end_line - 1,
                    });
                }
            }
            self.rows.push(MultibufferRow {
                kind: MultibufferRowKind::Header,
                excerpt_index: i,
                source_line: start,
                gap_line_count: 0,
            });
            if collapsed {
                continue;
            }
            let start = start.min(max);
            let end = end.min(max).max(start);
            for line in start..=end {
                self.rows.push(MultibufferRow {
                    kind: MultibufferRowKind::Code,
                    excerpt_index: i,
                    source_line: line,
                    gap_line_count: 0,
                });
            }
        }
    }

    fn clamp_excerpts(&mut self) {
        for ex in &mut self.excerpts {
            let max = ex.document.borrow().line_count().saturating_sub(1);
            ex.start_line = ex.start_line.min(max);
            ex.end_line = ex.end_line.min(max).max(ex.start_line);
            if let Some(h) = ex.highlighted_line {
                ex.highlighted_line = Some(h.min(max));
            }
        }
    }

    /// Brought up to date after documents were edited by whoever called this: ranges clamped, rows made again.
    /// Excerpts are not moved by what was edited, see [`UiMultibuffer::sync`] for that.
    pub fn sync_after_edit(&mut self) {
        self.clamp_excerpts();
        self.refresh_versions();
        self.rebuild_rows();
    }

    /// Brought up to date with every change of the documents, however it was made: the excerpts of a document
    /// follow the lines that came and went in it, then are clamped to what is left and the rows made again. True
    /// when a document had changed. Done whatever the [`SyncMode`].
    pub fn sync(&mut self) -> bool {
        if self.last_versions.len() != self.excerpts.len()
            || self.last_lines.len() != self.excerpts.len()
        {
            self.refresh_versions();
            self.clamp_excerpts();
            self.rebuild_rows();
            return true;
        }
        let changed = self.follow_documents();
        if changed {
            self.sync_after_edit();
        }
        changed
    }

    /// Brought up to date if a document changed since, say from another editor, and the buffer is
    /// [`SyncMode::Automatic`]. True when something had.
    pub fn sync_if_needed(&mut self) -> bool {
        self.sync_mode == SyncMode::Automatic && self.sync()
    }

    /// Moves the excerpts of every document that changed since the last sync by the lines that came and went
    /// in it. True if any document changed.
    fn follow_documents(&mut self) -> bool {
        let mut changed = false;
        let mut seen: Vec<SharedDocument> = Vec::new();
        for i in 0..self.excerpts.len() {
            let document = self.excerpts[i].document.clone();
            if seen.iter().any(|d| Rc::ptr_eq(d, &document)) {
                continue;
            }
            let (version, lines, last_edit) = {
                let d = document.borrow();
                (d.version(), d.line_count(), d.last_edit())
            };
            let (was_version, was_lines) = (self.last_versions[i], self.last_lines[i]);
            seen.push(document.clone());
            if version == was_version {
                continue;
            }
            changed = true;
            // Net line count can be unchanged even though the excerpt moved. Replay each writer's
            // changes in document order, once for all excerpts sharing this buffer.
            let doc = document.borrow();
            if let Some(changes) = doc.line_changes_since(was_version) {
                for (at, delta) in changes {
                    self.shift_lines(&document, at, delta);
                }
                continue;
            }
            let delta = lines as isize - was_lines as isize;
            if delta != 0 {
                // A full replacement or a reader older than the journal has only the aggregate range.
                let at =
                    Self::shift_point(last_edit, delta, was_lines.min(lines).saturating_sub(1));
                self.shift_lines(&document, at, delta);
            }
        }
        changed
    }

    /// The line after which lines came or went, from the range a document says its last edit changed and how
    /// many lines it gained, or `fallback` when that range says something else.
    fn shift_point(last_edit: Option<EditRange>, delta: isize, fallback: usize) -> usize {
        match last_edit {
            Some(range) if range.new_end_line as isize - range.old_end_line as isize == delta => {
                if delta > 0 {
                    range.old_end_line
                } else {
                    range.new_end_line
                }
            }
            Some(range) => range.start_line,
            None => fallback,
        }
    }

    fn refresh_versions(&mut self) {
        self.last_versions.clear();
        self.last_lines.clear();
        for ex in &self.excerpts {
            let d = ex.document.borrow();
            self.last_versions.push(d.version());
            self.last_lines.push(d.line_count());
        }
    }

    /// The bookkeeping of excerpts of one document after it was edited here: its excerpts are known to be
    /// current, the others are left for [`UiMultibuffer::sync`].
    fn refresh_document(&mut self, document: &SharedDocument) {
        for (i, ex) in self.excerpts.iter().enumerate() {
            if Rc::ptr_eq(&ex.document, document) {
                let d = ex.document.borrow();
                if let Some(v) = self.last_versions.get_mut(i) {
                    *v = d.version();
                }
                if let Some(n) = self.last_lines.get_mut(i) {
                    *n = d.line_count();
                }
            }
        }
        self.clamp_excerpts();
        self.rebuild_rows();
    }

    // ----- editing ---------------------------------------------------------------------------------------------

    /// An edit of a document, with the other excerpts of it kept on the lines they were on. `at` is the line the
    /// edit happened at, used when the document doesn't say where its last edit was.
    ///
    /// Changes other editors made to the documents since are followed first (unless the buffer is
    /// [`SyncMode::Manual`]), so the edit finds the excerpts where the documents have them.
    pub fn edit<R>(
        &mut self,
        document: &SharedDocument,
        at: Option<usize>,
        edit: impl FnOnce(&mut TextDocument) -> R,
    ) -> R {
        if self.sync_mode == SyncMode::Automatic {
            self.sync();
        }
        let (version_before, lines_before, caret_before) = {
            let d = document.borrow();
            (d.version(), d.line_count(), d.caret().line)
        };
        let first = self
            .open_group
            .as_ref()
            .is_some_and(|g| !g.documents.iter().any(|(d, _)| Rc::ptr_eq(d, document)));
        if first {
            document.borrow_mut().begin_undo_group();
        }
        let result = edit(&mut document.borrow_mut());
        let (version_after, lines_after, caret_after, last_edit) = {
            let d = document.borrow();
            (d.version(), d.line_count(), d.caret().line, d.recent_edit())
        };
        if version_after != version_before {
            if first {
                self.note_step(document);
            }
            let delta = lines_after as isize - lines_before as isize;
            if delta != 0 {
                let hint = at.unwrap_or_else(|| caret_before.min(caret_after));
                let at = Self::shift_point(last_edit, delta, hint);
                self.shift_lines(document, at, delta);
            }
        }
        if first && version_after == version_before {
            document.borrow_mut().end_undo_group();
        }
        if version_after != version_before {
            self.refresh_document(document);
        }
        result
    }

    /// Notes that an action made an undo step in a document, for the group it is making if it is making one.
    fn note_step(&mut self, document: &SharedDocument) {
        let Some(group) = self.open_group.as_mut() else {
            return;
        };
        match group
            .documents
            .iter_mut()
            .find(|(d, _)| Rc::ptr_eq(d, document))
        {
            Some((_, steps)) => *steps += 1,
            None => group.documents.push((document.clone(), 1)),
        }
    }

    /// Starts an action that may edit several documents, so that it is taken back by one undo. Pairs with
    /// [`UiMultibuffer::end_group`]; groups within groups are one.
    pub fn begin_group(&mut self) {
        let group = self.open_group.get_or_insert_with(OpenGroup::default);
        group.depth += 1;
    }

    /// Ends the action [`UiMultibuffer::begin_group`] started. An action that edited more than one document is
    /// kept as a group for [`UiMultibuffer::undo_at`] and [`UiMultibuffer::redo_at`] to take back whole; one that
    /// edited one document is left to that document's own undo.
    pub fn end_group(&mut self) {
        let Some(group) = self.open_group.as_mut() else {
            return;
        };
        group.depth = group.depth.saturating_sub(1);
        if group.depth > 0 {
            return;
        }
        let Some(group) = self.open_group.take() else {
            return;
        };
        for (doc, _) in &group.documents {
            doc.borrow_mut().end_undo_group();
        }
        if group.documents.len() < 2 {
            return;
        }
        let documents = group
            .documents
            .into_iter()
            .map(|(document, steps)| {
                let state = document.borrow().history_step(false)?;
                Some(GroupDocument {
                    state,
                    document,
                    steps,
                })
            })
            .collect::<Option<Vec<_>>>();
        let Some(documents) = documents else { return };
        self.undo_groups.push(UndoGroup { documents });
        if self.undo_groups.len() > MOST_GROUPS {
            self.undo_groups.remove(0);
        }
        self.redo_groups.clear();
    }

    /// Takes back the last action on a document. When that was one that edited several documents (a delete across
    /// excerpts of different files) and they are all as it left them, it is taken back in all of them, together.
    /// Otherwise the document's own last step is. True if anything was taken back.
    pub fn undo_at(&mut self, document: &SharedDocument) -> bool {
        let Some(state) = document.borrow().history_step(false) else {
            return false;
        };
        let found = self
            .undo_groups
            .iter()
            .rposition(|g| g.state_of(document) == Some(state));
        if let Some(index) = found
            && self.undo_groups[index].intact(false)
        {
            let group = self.undo_groups.remove(index);
            for part in group.documents.iter().rev() {
                for _ in 0..part.steps {
                    self.edit(&part.document, None, |d| d.undo());
                }
            }
            let documents = group
                .documents
                .into_iter()
                .map(|part| GroupDocument {
                    state: part.state,
                    document: part.document,
                    steps: part.steps,
                })
                .collect();
            self.redo_groups.push(UndoGroup { documents });
            if self.redo_groups.len() > MOST_GROUPS {
                self.redo_groups.remove(0);
            }
            return true;
        }
        if !document.borrow().can_undo() {
            return false;
        }
        self.edit(document, None, |d| d.undo());
        true
    }

    /// Does again what [`UiMultibuffer::undo_at`] took back, all of a group or one step of one document.
    pub fn redo_at(&mut self, document: &SharedDocument) -> bool {
        let Some(state) = document.borrow().history_step(true) else {
            return false;
        };
        let found = self
            .redo_groups
            .iter()
            .rposition(|g| g.state_of(document) == Some(state));
        if let Some(index) = found
            && self.redo_groups[index].intact(true)
        {
            let group = self.redo_groups.remove(index);
            for part in &group.documents {
                for _ in 0..part.steps {
                    self.edit(&part.document, None, |d| d.redo());
                }
            }
            let documents = group
                .documents
                .into_iter()
                .map(|part| GroupDocument {
                    state: part.state,
                    document: part.document,
                    steps: part.steps,
                })
                .collect();
            self.undo_groups.push(UndoGroup { documents });
            if self.undo_groups.len() > MOST_GROUPS {
                self.undo_groups.remove(0);
            }
            return true;
        }
        if !document.borrow().can_redo() {
            return false;
        }
        self.edit(document, None, |d| d.redo());
        true
    }

    /// The excerpts of a document moved for `delta` lines that came (more than none) or went (fewer) after line `at`.
    fn shift_lines(&mut self, document: &SharedDocument, at: usize, delta: isize) {
        if delta == 0 {
            return;
        }
        let k = delta.unsigned_abs();
        // Where a line goes: lines that went are not any more, the lines after them come up to meet at `at`
        let removed = |l: usize| {
            if l <= at {
                l
            } else if l <= at + k {
                at
            } else {
                l - k
            }
        };
        for ex in self
            .excerpts
            .iter_mut()
            .filter(|e| Rc::ptr_eq(&e.document, document))
        {
            if delta > 0 {
                // New lines at `at` belong to an excerpt that has `at` in it or ends at it
                if ex.start_line > at {
                    ex.start_line += k;
                    ex.end_line += k;
                } else if ex.end_line >= at {
                    ex.end_line += k;
                }
                ex.highlighted_line = ex.highlighted_line.map(|l| if l > at { l + k } else { l });
                ex.match_lines = ex
                    .match_lines
                    .iter()
                    .map(|l| if *l > at { l + k } else { *l })
                    .collect();
            } else {
                ex.start_line = removed(ex.start_line);
                ex.end_line = removed(ex.end_line).max(ex.start_line);
                ex.highlighted_line = ex.highlighted_line.map(removed);
                ex.match_lines = ex.match_lines.iter().map(|l| removed(*l)).collect();
            }
        }
    }

    /// Text put in the document under a row at a byte column, what a paste does.
    pub fn insert_text(&mut self, virtual_line: usize, column: usize, text: &str) -> bool {
        let Some((document, line)) = self.document_at(virtual_line) else {
            return false;
        };
        let column = floor_boundary(document.borrow().line_at(line), column);
        self.edit(&document, None, |d| {
            d.move_to(TextPosition::new(line, column), false);
            d.insert(text);
        });
        true
    }

    /// A character typed at a byte column with the document's typing rules (auto pair, undo that groups).
    pub fn type_char(&mut self, virtual_line: usize, column: usize, character: char) -> bool {
        let Some((document, line)) = self.document_at(virtual_line) else {
            return false;
        };
        let column = floor_boundary(document.borrow().line_at(line), column);
        self.edit(&document, None, |d| {
            d.move_to(TextPosition::new(line, column), false);
            d.type_char(character);
        });
        true
    }

    /// Text deleted from one place in the rows to another. A range that crosses excerpts deletes what each has of it,
    /// no line of one excerpt is joined to a line of another. One undo step for each document.
    pub fn delete_range(
        &mut self,
        from_line: usize,
        from_column: usize,
        to_line: usize,
        to_column: usize,
    ) {
        if self.rows.is_empty() {
            return;
        }
        let ((from_line, from_column), (to_line, to_column)) =
            if (from_line, from_column) <= (to_line, to_column) {
                ((from_line, from_column), (to_line, to_column))
            } else {
                ((to_line, to_column), (from_line, from_column))
            };
        let last = to_line.min(self.rows.len() - 1);
        // The ranges of each excerpt: the lines it has in the range joined into one range of its document
        let mut ranges: Vec<(usize, TextPosition, TextPosition)> = Vec::new();
        for v in from_line..=last {
            let Some((excerpt, line)) = self.virtual_line_to_source(v) else {
                continue;
            };
            let text_len = self.excerpts[excerpt].document.borrow().line_at(line).len();
            let c0 = if v == from_line {
                from_column.min(text_len)
            } else {
                0
            };
            let c1 = if v == to_line {
                to_column.min(text_len)
            } else {
                text_len
            };
            match ranges.last_mut() {
                Some((e, _, end)) if *e == excerpt && end.line + 1 == line => {
                    *end = TextPosition::new(line, c1);
                }
                _ => ranges.push((
                    excerpt,
                    TextPosition::new(line, c0),
                    TextPosition::new(line, c1),
                )),
            }
        }
        // Later places of a document first, so the places of the ones before aren't moved by them
        ranges.sort_by(|a, b| {
            let (pa, pb) = (
                Rc::as_ptr(&self.excerpts[a.0].document) as usize,
                Rc::as_ptr(&self.excerpts[b.0].document) as usize,
            );
            pb.cmp(&pa).then(b.1.cmp(&a.1))
        });
        ranges.dedup_by(|a, b| {
            Rc::ptr_eq(&self.excerpts[a.0].document, &self.excerpts[b.0].document)
                && a.1 == b.1
                && a.2 == b.2
        });
        self.begin_group();
        for (excerpt, a, b) in ranges {
            if a == b {
                continue;
            }
            let document = self.excerpts[excerpt].document.clone();
            // A range of a document that earlier deletes of it have shortened is kept in what is left
            let (a, b) = {
                let d = document.borrow();
                (d.clamp(a), d.clamp(b))
            };
            if a == b {
                continue;
            }
            self.edit(&document, Some(a.line), |d| {
                d.move_to(a, false);
                d.move_to(b, true);
                d.delete();
            });
        }
        self.end_group();
    }

    /// A whole row of code replaced by text, one undo step.
    pub fn replace_line(&mut self, virtual_line: usize, text: &str) -> bool {
        let Some((document, line)) = self.document_at(virtual_line) else {
            return false;
        };
        let end = document.borrow().line_at(line).len();
        self.edit(&document, Some(line), |d| {
            d.move_to(TextPosition::new(line, 0), false);
            d.move_to(TextPosition::new(line, end), true);
            d.insert(text);
        });
        true
    }

    /// The first place after a row and a byte column whose line has `query` in it, wrapping round, as (row, column).
    pub fn find_next(
        &self,
        query: &str,
        from_virtual: usize,
        from_col: usize,
    ) -> Option<(usize, usize)> {
        if query.is_empty() {
            return None;
        }
        let q = query.to_lowercase();
        let code: Vec<usize> = (0..self.rows.len())
            .filter(|v| self.rows[*v].kind == MultibufferRowKind::Code)
            .collect();
        if code.is_empty() {
            return None;
        }
        let start = code.iter().position(|v| *v >= from_virtual).unwrap_or(0);
        // Every row from the one the caret is on round to it again, the last time only before the caret
        for n in 0..=code.len() {
            let v = code[(start + n) % code.len()];
            let on_caret_row = v == from_virtual;
            if n == code.len() && !on_caret_row {
                break;
            }
            let row = self.rows[v];
            let document = self.excerpts[row.excerpt_index].document.borrow();
            let line = document.line_at(row.source_line);
            let hay = line.to_lowercase();
            // Lowercasing can change the length of a line, its columns are then not the line's
            if hay.len() != line.len() {
                continue;
            }
            let found = if n == 0 && on_caret_row {
                // A match at the caret is the one found, the next is wanted
                let from = floor_boundary(&hay, from_col);
                match hay.get(from..).and_then(|s| s.find(&q)) {
                    Some(0) => {
                        let after = grapheme_next(&hay, from);
                        hay.get(after..).and_then(|s| s.find(&q)).map(|p| after + p)
                    }
                    Some(p) => Some(from + p),
                    None => None,
                }
            } else if n == code.len() {
                hay.find(&q).filter(|p| *p < from_col)
            } else {
                hay.find(&q)
            };
            if let Some(column) = found {
                return Some((v, column));
            }
        }
        None
    }

    /// Every place `query` is at in the rows of code, in the order of the rows.
    pub fn find_all(&self, query: &str, options: FindOptions) -> Vec<FindMatch> {
        if query.is_empty() {
            return Vec::new();
        }
        let needle = if options.case_sensitive {
            query.to_owned()
        } else {
            query.to_lowercase()
        };
        let mut found = Vec::new();
        for (row_index, row) in self.rows.iter().enumerate() {
            if row.kind != MultibufferRowKind::Code {
                continue;
            }
            let document = self.excerpts[row.excerpt_index].document.borrow();
            let line = document.line_at(row.source_line);
            for (start, end) in line_matches(line, &needle, options) {
                found.push(FindMatch {
                    row: row_index,
                    start,
                    end,
                });
            }
        }
        found
    }

    /// The text of a document line, borrowed.
    fn line_of(&self, excerpt: usize, line: usize) -> Ref<'_, str> {
        Ref::map(self.excerpts[excerpt].document.borrow(), |d| {
            d.line_at(line)
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CaretPos {
    virtual_line: usize,
    column: usize,
}

/// What a header of an excerpt does when it is pressed.
enum HeaderHit {
    Nothing,
    Handled,
    Open(usize),
}

/// The sizes of rows at a font.
#[derive(Clone, Copy)]
struct Metrics {
    px: f32,
    line: f32,
    header: f32,
    gap: f32,
    gutter: f32,
}

/// Where each row begins, kept until the rows or the sizes change.
struct RowLayout {
    key: (u64, u32, u32, u32),
    tops: Vec<f32>,
    total: f32,
}

/// A search open over the editor.
struct FindState {
    query: String,
    options: FindOptions,
    matches: Vec<FindMatch>,
    /// The revision of the rows the matches were found in.
    revision: u64,
    /// Whether what is typed goes to the query rather than to the text.
    focused: bool,
}

/// The parts of the find bar.
struct FindLayout {
    bar: Rect,
    field: Rect,
    case: Rect,
    word: Rect,
    previous: Rect,
    next: Rect,
    close: Rect,
}

/// An editor over a multibuffer: the caret and the selection run over the rows, what is typed goes into the
/// documents under them.
pub struct MultibufferEditor {
    buffer: UiMultibuffer,
    caret: CaretPos,
    anchor: Option<CaretPos>,
    preferred_col: usize,
    scroll: Vec2,
    font_px: f32,
    dragging: bool,
    blink: f32,
    caret_visible: bool,
    last_click_time: f64,
    last_click_pos: Vec2,
    click_count: u32,
    reveal: bool,
    layout: RefCell<Option<RowLayout>>,
    find: Option<FindState>,
    /// Where on the thumb of the scroll bar it is held, while it is.
    bar_drag: Option<f32>,
    /// Where the pointer was last seen while it is held, for scrolling on while it is outside.
    pointer: Vec2,
    /// Set by a key that scrolled and wants the scroll left where it put it.
    free_scroll: bool,
    /// Whether edits are blocked while moving, selecting and collapsing still work.
    pub read_only: bool,
    /// Whether the real line number of each row is painted in the gutter.
    pub line_numbers: bool,
    /// How many lines the `+` and `-` of an excerpt's header add and take off.
    pub context_expand_step: usize,
    /// Told when "open" of an excerpt's header is pressed, besides the `Action::Custom("open:<path>")` it emits.
    pub on_open_source: Option<Box<dyn FnMut(&MultibufferExcerpt)>>,
    /// Told when Ctrl+Enter is pressed, true for taken.
    pub on_control_enter: Option<Box<dyn FnMut() -> bool>>,
    /// Told when Escape is pressed with no selection to clear, true for taken.
    pub on_close_requested: Option<Box<dyn FnMut() -> bool>>,
}

impl Default for MultibufferEditor {
    fn default() -> Self {
        Self::new()
    }
}

impl MultibufferEditor {
    pub fn new() -> Self {
        Self {
            buffer: UiMultibuffer::new(),
            caret: CaretPos::default(),
            anchor: None,
            preferred_col: 0,
            scroll: Vec2::ZERO,
            font_px: 14.0,
            dragging: false,
            blink: 0.0,
            caret_visible: true,
            last_click_time: -1.0,
            last_click_pos: Vec2::splat(-9999.0),
            click_count: 0,
            reveal: false,
            layout: RefCell::new(None),
            find: None,
            bar_drag: None,
            pointer: Vec2::ZERO,
            free_scroll: false,
            read_only: false,
            line_numbers: true,
            context_expand_step: 5,
            on_open_source: None,
            on_control_enter: None,
            on_close_requested: None,
        }
    }
    pub fn multibuffer(&self) -> &UiMultibuffer {
        &self.buffer
    }
    pub fn multibuffer_mut(&mut self) -> &mut UiMultibuffer {
        &mut self.buffer
    }
    pub fn add_excerpt(&mut self, excerpt: MultibufferExcerpt) -> usize {
        let idx = self.buffer.add_excerpt(excerpt);
        self.normalize_caret();
        idx
    }
    pub fn clear(&mut self) {
        self.buffer.clear();
        self.caret = CaretPos::default();
        self.anchor = None;
        self.scroll = Vec2::ZERO;
    }

    /// The row of the caret.
    pub fn caret_virtual_line(&self) -> usize {
        self.caret.virtual_line
    }
    /// The byte column of the caret in its line.
    pub fn caret_column(&self) -> usize {
        self.caret.column
    }
    pub fn has_selection(&self) -> bool {
        self.selection_range().is_some()
    }
    pub fn scroll_y(&self) -> f32 {
        self.scroll.y
    }
    pub fn set_scroll_y(&mut self, y: f32) {
        self.scroll.y = y.max(0.0);
    }
    /// The size of the code, in logical pixels.
    pub fn text_size(&self) -> f32 {
        self.font_px
    }
    pub fn set_text_size(&mut self, px: f32) {
        self.font_px = px.clamp(6.0, 96.0);
    }

    /// The caret moved to a row (the nearest row of code if it is not one), shown.
    pub fn go_to_virtual_line(&mut self, virtual_line: usize, column: usize) {
        if self.buffer.row_count() == 0 {
            self.caret = CaretPos::default();
            self.anchor = None;
            return;
        }
        let row = virtual_line.min(self.buffer.row_count() - 1);
        let Some(target) = self.nearest_code_row(row) else {
            self.caret = CaretPos {
                virtual_line: row,
                column: 0,
            };
            self.anchor = None;
            return;
        };
        let length = self
            .buffer
            .virtual_line_to_source(target)
            .map_or(0, |(e, l)| self.buffer.line_of(e, l).len());
        self.caret = CaretPos {
            virtual_line: target,
            column: column.min(length),
        };
        self.anchor = None;
        self.reveal = true;
        self.blink = 0.0;
        self.caret_visible = true;
    }

    /// The caret moved to the row that shows a line of a document. False while no row does.
    pub fn go_to_source(
        &mut self,
        document: &SharedDocument,
        source_line: usize,
        column: usize,
    ) -> bool {
        match self.buffer.source_to_virtual_line(document, source_line) {
            Some(row) => {
                self.go_to_virtual_line(row, column);
                true
            }
            None => false,
        }
    }

    // ----- find ------------------------------------------------------------------------------------------------

    /// Opens the find bar, with `query` in it, or the selected text (one line of it), or what was searched last.
    /// What is typed goes to the bar until it is closed or Tab or a click goes back to the text.
    pub fn open_find(&mut self, query: Option<&str>) {
        let selected = self.selected_text();
        let query = match query {
            Some(query) => query.to_owned(),
            None if !selected.is_empty() && !selected.contains('\n') => selected,
            None => self
                .find
                .as_ref()
                .map(|f| f.query.clone())
                .unwrap_or_default(),
        };
        let options = self.find.as_ref().map(|f| f.options).unwrap_or_default();
        self.find = Some(FindState {
            query,
            options,
            matches: Vec::new(),
            revision: u64::MAX,
            focused: true,
        });
        self.refind();
        self.step_find(true, true);
    }

    /// Closes the find bar and takes the highlights of the matches away.
    pub fn close_find(&mut self) {
        self.find = None;
    }

    pub fn is_find_open(&self) -> bool {
        self.find.is_some()
    }

    /// What the find bar searches for.
    pub fn find_query(&self) -> Option<&str> {
        self.find.as_ref().map(|f| f.query.as_str())
    }

    /// Searches for something else, and goes to the first match from the caret.
    pub fn set_find_query(&mut self, query: &str) {
        if self.find.is_none() {
            self.open_find(Some(query));
            return;
        }
        if let Some(find) = self.find.as_mut() {
            find.query = query.to_owned();
        }
        self.refind();
        self.step_find(true, true);
    }

    pub fn find_options(&self) -> FindOptions {
        self.find.as_ref().map(|f| f.options).unwrap_or_default()
    }

    pub fn set_find_options(&mut self, options: FindOptions) {
        if let Some(find) = self.find.as_mut() {
            find.options = options;
        }
        self.refind();
        self.step_find(true, true);
    }

    /// How many matches the open search has.
    pub fn find_match_count(&self) -> usize {
        self.find.as_ref().map_or(0, |f| f.matches.len())
    }

    /// Which match is selected, counted from zero: the one the selection is exactly over.
    pub fn find_current(&self) -> Option<usize> {
        let find = self.find.as_ref()?;
        let (from, to) = self.selection_range()?;
        let at = find
            .matches
            .binary_search_by_key(&(from.virtual_line, from.column), |m| (m.row, m.start))
            .ok()?;
        let hit = find.matches[at];
        (hit.row == to.virtual_line && hit.end == to.column).then_some(at)
    }

    /// Selects the next match after the caret, round to the first after the last. False if there is none.
    pub fn find_next_match(&mut self) -> bool {
        self.step_find(true, false)
    }

    /// Selects the match before the caret, round to the last. False if there is none.
    pub fn find_previous_match(&mut self) -> bool {
        self.step_find(false, false)
    }

    /// The matches found again, if the rows changed since they were.
    fn refind(&mut self) {
        let revision = self.buffer.revision();
        let Some(find) = self.find.as_mut() else {
            return;
        };
        find.matches = self.buffer.find_all(&find.query, find.options);
        find.revision = revision;
    }

    /// Selects a match: the next from the caret (or the one at the caret, when `include_caret`), or the
    /// previous. Rows that changed since the matches were found are searched again first.
    fn step_find(&mut self, forward: bool, include_caret: bool) -> bool {
        if self
            .find
            .as_ref()
            .is_some_and(|f| f.revision != self.buffer.revision())
        {
            self.refind();
        }
        let selection = self.selection_range();
        let caret = (self.caret.virtual_line, self.caret.column);
        let Some(find) = self.find.as_mut() else {
            return false;
        };
        let count = find.matches.len();
        if count == 0 {
            return false;
        }
        let start_of = |m: &FindMatch| (m.row, m.start);
        let index = if forward {
            let at = match selection {
                Some((from, _)) if !include_caret => find
                    .matches
                    .partition_point(|m| start_of(m) <= (from.virtual_line, from.column)),
                _ => find.matches.partition_point(|m| start_of(m) < caret),
            };
            if at >= count { 0 } else { at }
        } else {
            let origin = selection.map_or(caret, |(from, _)| (from.virtual_line, from.column));
            let at = find.matches.partition_point(|m| start_of(m) < origin);
            if at == 0 { count - 1 } else { at - 1 }
        };
        let found = find.matches[index];
        self.anchor = Some(CaretPos {
            virtual_line: found.row,
            column: found.start,
        });
        self.caret = CaretPos {
            virtual_line: found.row,
            column: found.end,
        };
        self.remember_column();
        self.reveal = true;
        true
    }

    /// The parts of the find bar, in the corner of the rows.
    fn find_layout(m: &Metrics, content: Rect) -> FindLayout {
        let width = (content.width - BAR - 16.0).clamp(0.0, 420.0);
        let height = (m.line * 1.5).round().max(26.0);
        let bar = Rect::new(
            content.right() - BAR - 8.0 - width,
            content.y + 6.0,
            width,
            height,
        );
        let side = height - 8.0;
        let y = bar.y + 4.0;
        let close = Rect::new(bar.right() - 4.0 - side, y, side, side);
        let next = Rect::new(close.x - 2.0 - side, y, side, side);
        let previous = Rect::new(next.x - 2.0 - side, y, side, side);
        let word = Rect::new(previous.x - 8.0 - side, y, side, side);
        let case = Rect::new(word.x - 2.0 - side, y, side, side);
        let field = Rect::new(
            bar.x + 4.0,
            y,
            (case.x - 6.0 - (bar.x + 4.0)).max(0.0),
            side,
        );
        FindLayout {
            bar,
            field,
            case,
            word,
            previous,
            next,
            close,
        }
    }

    /// A press on the find bar. True if the bar took it.
    fn press_find(&mut self, ctx: &mut EventCtx, position: Vec2) -> bool {
        let Some(find) = self.find.as_ref() else {
            return false;
        };
        let m = self.metrics(&ctx.font);
        let layout = Self::find_layout(&m, Self::content_rect(ctx.bounds));
        if !layout.bar.contains(position) {
            // A press in the text goes back to the text
            if let Some(find) = self.find.as_mut() {
                find.focused = false;
            }
            return false;
        }
        let mut options = find.options;
        if layout.close.contains(position) {
            self.close_find();
        } else if layout.next.contains(position) {
            self.step_find(true, false);
        } else if layout.previous.contains(position) {
            self.step_find(false, false);
        } else if layout.case.contains(position) {
            options.case_sensitive = !options.case_sensitive;
            self.set_find_options(options);
        } else if layout.word.contains(position) {
            options.whole_word = !options.whole_word;
            self.set_find_options(options);
        } else if let Some(find) = self.find.as_mut() {
            find.focused = true;
        }
        ctx.focus();
        ctx.consume();
        ctx.redraw();
        true
    }

    /// A key while the find bar has the keyboard. True if the bar took it.
    fn find_key(&mut self, key: Key, event: &Event) -> bool {
        if !self.find.as_ref().is_some_and(|f| f.focused) {
            return false;
        }
        let mods = event.modifiers;
        if mods.primary() && !matches!(key, Key::F | Key::Backspace) {
            // Shortcuts of the text (copy, undo) are not the bar's
            return false;
        }
        match key {
            Key::Escape => self.close_find(),
            Key::Enter | Key::F3 => {
                self.step_find(!mods.shift, false);
            }
            Key::Down => {
                self.step_find(true, false);
            }
            Key::Up => {
                self.step_find(false, false);
            }
            Key::F => {}
            Key::Tab => {
                if let Some(find) = self.find.as_mut() {
                    find.focused = false;
                }
            }
            Key::Backspace => {
                if let Some(find) = self.find.as_mut() {
                    if mods.primary() {
                        find.query.clear();
                    } else {
                        find.query.pop();
                    }
                }
                self.refind();
                self.step_find(true, true);
            }
            Key::C if mods.alt => {
                let mut options = self.find_options();
                options.case_sensitive = !options.case_sensitive;
                self.set_find_options(options);
            }
            Key::W if mods.alt => {
                let mut options = self.find_options();
                options.whole_word = !options.whole_word;
                self.set_find_options(options);
            }
            _ => {}
        }
        true
    }

    /// Text typed or pasted while the find bar has the keyboard. True if the bar took it.
    fn find_text(&mut self, text: &str) -> bool {
        let Some(find) = self.find.as_mut().filter(|f| f.focused) else {
            return false;
        };
        let line = text.lines().next().unwrap_or("");
        let line: String = line.chars().filter(|c| !c.is_control()).collect();
        if line.is_empty() {
            return true;
        }
        find.query.push_str(&line);
        self.refind();
        self.step_find(true, true);
        true
    }

    // ----- the scroll bar ----------------------------------------------------------------------------------------

    /// The track of the scroll bar and the thumb on it. `None` while everything fits.
    fn bar_geometry(&self, m: &Metrics, bounds: Rect, content: Rect) -> Option<(Rect, Rect)> {
        let total = self.content_height(m);
        if total <= content.height + 0.5 {
            return None;
        }
        let track = Rect::new(
            bounds.right() - BAR - 2.0,
            content.y,
            BAR - 2.0,
            content.height,
        );
        let thumb = (content.height / total * track.height).clamp(24.0_f32.min(track.height), track.height);
        let travel = (total - content.height).max(1.0);
        let scroll = self.scroll.y.clamp(0.0, travel);
        let y = track.y + (scroll / travel) * (track.height - thumb);
        Some((track, Rect::new(track.x, y, track.width, thumb)))
    }

    /// Scrolls so the thumb is at a pointer height, held `grab` pixels from its top.
    fn drag_bar(&mut self, ctx: &EventCtx, pointer_y: f32, grab: f32) {
        let m = self.metrics(&ctx.font);
        let content = Self::content_rect(ctx.bounds);
        let Some((track, thumb)) = self.bar_geometry(&m, ctx.bounds, content) else {
            return;
        };
        let travel = (self.content_height(&m) - content.height).max(0.0);
        let room = (track.height - thumb.height).max(1.0);
        let along = ((pointer_y - grab - track.y) / room).clamp(0.0, 1.0);
        self.scroll.y = along * travel;
    }

    // ----- sizes -----------------------------------------------------------------------------------------------

    fn metrics(&self, font: &Font) -> Metrics {
        let px = self.font_px;
        let line = font.line_height(px).max(1.0);
        let digits = self
            .buffer
            .excerpts()
            .iter()
            .map(|e| e.end_line + 1)
            .max()
            .unwrap_or(1)
            .to_string()
            .len()
            .max(2);
        let gutter = if self.line_numbers {
            font.measure(&"0".repeat(digits), px).x + 28.0
        } else {
            10.0
        };
        Metrics {
            px,
            line,
            header: (line * 1.45).round().max(26.0),
            gap: (line * 1.15).round().max(18.0),
            gutter,
        }
    }

    fn row_height(m: &Metrics, kind: MultibufferRowKind) -> f32 {
        match kind {
            MultibufferRowKind::Header => m.header,
            MultibufferRowKind::Gap => m.gap,
            MultibufferRowKind::Code => m.line,
        }
    }

    /// Where every row begins, made again only when the rows or the sizes changed.
    fn ensure_layout(&self, m: &Metrics) {
        let key = (
            self.buffer.revision(),
            m.line.to_bits(),
            m.header.to_bits(),
            m.gap.to_bits(),
        );
        if self.layout.borrow().as_ref().is_some_and(|l| l.key == key) {
            return;
        }
        let mut tops = Vec::with_capacity(self.buffer.row_count());
        let mut y = 0.0;
        for row in self.buffer.rows() {
            tops.push(y);
            y += Self::row_height(m, row.kind);
        }
        *self.layout.borrow_mut() = Some(RowLayout {
            key,
            tops,
            total: y,
        });
    }

    fn content_height(&self, m: &Metrics) -> f32 {
        self.ensure_layout(m);
        self.layout.borrow().as_ref().map_or(0.0, |l| l.total)
    }

    fn row_top(&self, m: &Metrics, index: usize) -> f32 {
        self.ensure_layout(m);
        let layout = self.layout.borrow();
        layout
            .as_ref()
            .map_or(0.0, |l| l.tops.get(index).copied().unwrap_or(l.total))
    }

    /// The row at a height from the top of the rows, the last for below them.
    fn row_at_y(&self, m: &Metrics, y: f32) -> usize {
        self.ensure_layout(m);
        let layout = self.layout.borrow();
        let Some(layout) = layout.as_ref() else {
            return 0;
        };
        layout.tops.partition_point(|t| *t <= y).saturating_sub(1)
    }

    /// The area the rows and the gutter are in.
    fn content_rect(bounds: Rect) -> Rect {
        Rect::new(
            bounds.x + PADDING,
            bounds.y + PADDING,
            (bounds.width - 2.0 * PADDING).max(0.0),
            (bounds.height - 2.0 * PADDING).max(0.0),
        )
    }

    fn mono_advance(&self, font: &Font) -> f32 {
        let w = font.measure("M", self.font_px).x;
        if w > 0.0 { w } else { self.font_px * 0.6 }
    }

    /// How far the text can be scrolled sideways, by the longest line.
    fn max_scroll_x(&self, m: &Metrics, font: &Font, content: Rect) -> f32 {
        let adv = self.mono_advance(font);
        let mut widest = 0usize;
        for ex in self.buffer.excerpts() {
            let d = ex.document.borrow();
            let last = ex.end_line.min(d.line_count().saturating_sub(1));
            for line in ex.start_line..=last {
                widest = widest.max(d.line_at(line).chars().count());
            }
        }
        (widest as f32 * adv + 40.0 - (content.width - m.gutter).max(20.0)).max(0.0)
    }

    fn max_scroll_y(&self, m: &Metrics, content: Rect) -> f32 {
        (self.content_height(m) - content.height).max(0.0)
    }

    fn clamp_scroll(&mut self, m: &Metrics, font: &Font, bounds: Rect) {
        let content = Self::content_rect(bounds);
        self.scroll.y = self.scroll.y.clamp(0.0, self.max_scroll_y(m, content));
        self.scroll.x = self
            .scroll
            .x
            .clamp(0.0, self.max_scroll_x(m, font, content));
    }

    // ----- the caret -------------------------------------------------------------------------------------------

    /// The x of a byte column in a line, from the left of the text.
    fn x_of(font: &Font, px: f32, line: &str, column: usize) -> f32 {
        let b = floor_boundary(line, column);
        if b == 0 {
            0.0
        } else {
            font.measure(&line[..b], px).x
        }
    }

    /// The byte column of a line a pointer at x (from the left of the text) is nearest.
    fn column_at(font: &Font, px: f32, line: &str, x: f32) -> usize {
        if x <= 0.0 {
            return 0;
        }
        let mut best = (0usize, x);
        for (start, g) in line.grapheme_indices(true) {
            for edge in [start, start + g.len()] {
                let distance = (Self::x_of(font, px, line, edge) - x).abs();
                if distance < best.1 {
                    best = (edge, distance);
                }
            }
        }
        best.0
    }

    fn normalize_caret(&mut self) {
        if self.buffer.row_count() == 0 {
            self.caret = CaretPos::default();
            self.anchor = None;
            return;
        }
        if self.caret.virtual_line >= self.buffer.row_count() {
            self.caret.virtual_line = self.buffer.row_count() - 1;
        }
        let on_code = self
            .buffer
            .rows()
            .get(self.caret.virtual_line)
            .is_some_and(|r| r.kind == MultibufferRowKind::Code);
        if !on_code {
            match self.nearest_code_row(self.caret.virtual_line) {
                Some(v) => self.caret.virtual_line = v,
                None => {
                    self.caret.column = 0;
                    self.anchor = None;
                    return;
                }
            }
        }
        self.clamp_caret_column();
        if let Some(anchor) = self.anchor
            && anchor.virtual_line >= self.buffer.row_count()
        {
            self.anchor = None;
        }
    }

    fn clamp_caret_column(&mut self) {
        match self.buffer.virtual_line_to_source(self.caret.virtual_line) {
            Some((e, l)) => {
                let line = self.buffer.line_of(e, l);
                let column = floor_boundary(&line, self.caret.column);
                drop(line);
                self.caret.column = column;
            }
            None => self.caret.column = 0,
        }
    }

    fn nearest_code_row(&self, from: usize) -> Option<usize> {
        let count = self.buffer.row_count();
        if count == 0 {
            return None;
        }
        let from = from.min(count - 1);
        if self.buffer.rows()[from].kind == MultibufferRowKind::Code {
            return Some(from);
        }
        (1..count).find_map(|d| {
            let after = from + d;
            if after < count && self.buffer.rows()[after].kind == MultibufferRowKind::Code {
                return Some(after);
            }
            (d <= from && self.buffer.rows()[from - d].kind == MultibufferRowKind::Code)
                .then(|| from - d)
        })
    }

    fn prev_code_row(&self, from: usize) -> Option<usize> {
        (0..from)
            .rev()
            .find(|i| self.buffer.rows()[*i].kind == MultibufferRowKind::Code)
    }
    fn next_code_row(&self, from: usize) -> Option<usize> {
        ((from + 1)..self.buffer.row_count())
            .find(|i| self.buffer.rows()[*i].kind == MultibufferRowKind::Code)
    }

    fn current_source(&self) -> Option<(usize, usize)> {
        self.buffer.virtual_line_to_source(self.caret.virtual_line)
    }

    /// The text of the line the caret is on.
    fn current_line(&self) -> String {
        self.current_source()
            .map(|(e, l)| self.buffer.line_of(e, l).to_owned())
            .unwrap_or_default()
    }

    fn line_len(&self, virtual_line: usize) -> usize {
        self.buffer
            .virtual_line_to_source(virtual_line)
            .map_or(0, |(e, l)| self.buffer.line_of(e, l).len())
    }

    fn remember_column(&mut self) {
        self.preferred_col = byte_to_char_col(&self.current_line(), self.caret.column);
    }

    /// The caret put where the document that was edited has its own, the row it is shown on now.
    fn sync_caret_from_document(
        &mut self,
        document: &SharedDocument,
        fallback_line: Option<usize>,
    ) {
        let caret = document.borrow().caret();
        let row = self
            .buffer
            .source_to_virtual_line(document, caret.line)
            .or_else(|| {
                fallback_line.and_then(|l| self.buffer.source_to_virtual_line(document, l))
            });
        if let Some(row) = row {
            self.caret.virtual_line = row;
            self.caret.column = caret.column;
            self.clamp_caret_column();
        }
        self.anchor = None;
        self.normalize_caret();
        self.remember_column();
    }

    fn selection_range(&self) -> Option<(CaretPos, CaretPos)> {
        let a = self.anchor?;
        let b = self.caret;
        if a == b {
            return None;
        }
        Some(
            if (a.virtual_line, a.column) <= (b.virtual_line, b.column) {
                (a, b)
            } else {
                (b, a)
            },
        )
    }

    fn selected_text(&self) -> String {
        let Some((start, end)) = self.selection_range() else {
            return String::new();
        };
        let mut out = String::new();
        let last = end
            .virtual_line
            .min(self.buffer.row_count().saturating_sub(1));
        for v in start.virtual_line..=last {
            let Some((e, l)) = self.buffer.virtual_line_to_source(v) else {
                continue;
            };
            let line = self.buffer.line_of(e, l);
            let c0 = if v == start.virtual_line {
                floor_boundary(&line, start.column)
            } else {
                0
            };
            let c1 = if v == end.virtual_line {
                floor_boundary(&line, end.column)
            } else {
                line.len()
            };
            if c0 < c1 {
                out.push_str(&line[c0..c1]);
            }
            if v != end.virtual_line {
                out.push('\n');
            }
        }
        out
    }

    // ----- editing ---------------------------------------------------------------------------------------------

    fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection_range() else {
            return false;
        };
        self.buffer.delete_range(
            start.virtual_line,
            start.column,
            end.virtual_line,
            end.column,
        );
        self.anchor = None;
        let target = self.nearest_code_row(
            start
                .virtual_line
                .min(self.buffer.row_count().saturating_sub(1)),
        );
        if let Some(row) = target {
            self.caret.virtual_line = row;
            self.caret.column = start.column;
        }
        self.normalize_caret();
        self.remember_column();
        true
    }

    /// The document under the caret and its line, the caret put in the line.
    fn caret_document(&self) -> Option<(usize, SharedDocument, usize, usize)> {
        let (excerpt, line) = self.current_source()?;
        let document = self.buffer.excerpts()[excerpt].document.clone();
        let column = floor_boundary(document.borrow().line_at(line), self.caret.column);
        Some((excerpt, document, line, column))
    }

    /// An edit of the document under the caret, started with the caret put where the editor's is.
    fn edit_at_caret(&mut self, edit: impl FnOnce(&mut TextDocument)) {
        let Some((_, document, line, column)) = self.caret_document() else {
            return;
        };
        self.buffer.edit(&document, None, |d| {
            d.move_to(TextPosition::new(line, column), false);
            edit(d);
        });
        self.sync_caret_from_document(&document, Some(line));
    }

    fn insert_text(&mut self, text: &str) {
        if self.read_only || text.is_empty() {
            return;
        }
        self.delete_selection();
        let Some((_, document, line, column)) = self.caret_document() else {
            return;
        };
        self.buffer
            .insert_text(self.caret.virtual_line, column, text);
        self.sync_caret_from_document(&document, Some(line));
    }

    /// An action that may edit more than one document (a selection across excerpts replaced by typing), taken back by
    /// one undo.
    fn grouped(&mut self, action: impl FnOnce(&mut Self)) {
        self.buffer.begin_group();
        action(self);
        self.buffer.end_group();
    }

    /// Characters typed: one at a time with the document's typing rules, new lines and tabs as the document does them.
    fn type_text(&mut self, text: &str) {
        self.grouped(|editor| editor.type_text_inner(text));
    }

    fn type_text_inner(&mut self, text: &str) {
        if self.read_only {
            return;
        }
        self.delete_selection();
        let mut chars = text.chars();
        let single = chars.next().is_some() && chars.next().is_none();
        if !single {
            let text = text.replace("\r\n", "\n").replace('\r', "\n");
            self.insert_text(&text);
            return;
        }
        let Some(ch) = text.chars().next() else {
            return;
        };
        match ch {
            // Enter and Tab come as keys, the text of them is not typed again
            _ if ch.is_control() => {}
            _ => {
                let Some((_, document, line, column)) = self.caret_document() else {
                    return;
                };
                self.buffer.type_char(self.caret.virtual_line, column, ch);
                self.sync_caret_from_document(&document, Some(line));
            }
        }
    }

    fn new_line(&mut self) {
        if self.read_only {
            return;
        }
        self.grouped(|editor| {
            editor.delete_selection();
            editor.edit_at_caret(|d| d.new_line());
        });
    }

    fn indent(&mut self) {
        if self.read_only {
            return;
        }
        self.grouped(|editor| {
            editor.delete_selection();
            editor.edit_at_caret(|d| d.indent_lines());
        });
    }

    fn outdent(&mut self) {
        if self.read_only {
            return;
        }
        self.edit_at_caret(|d| d.outdent());
    }

    fn toggle_comment(&mut self) {
        if self.read_only {
            return;
        }
        self.edit_at_caret(|d| d.toggle_comment());
    }

    /// Whether the caret is where a delete in that direction would reach out of its excerpt.
    fn at_excerpt_edge(&self, direction: i32) -> bool {
        let Some((excerpt, line)) = self.current_source() else {
            return true;
        };
        let ex = &self.buffer.excerpts()[excerpt];
        if direction < 0 {
            self.caret.column == 0 && line <= ex.start_line
        } else {
            self.caret.column >= self.buffer.line_of(excerpt, line).len() && line >= ex.end_line
        }
    }

    fn backspace(&mut self) {
        if self.read_only || self.delete_selection() || self.at_excerpt_edge(-1) {
            return;
        }
        self.edit_at_caret(|d| d.backspace());
    }

    fn delete_forward(&mut self) {
        if self.read_only || self.delete_selection() || self.at_excerpt_edge(1) {
            return;
        }
        self.edit_at_caret(|d| d.delete());
    }

    fn delete_to_line_edge(&mut self, forward: bool) {
        if self.read_only
            || self.delete_selection()
            || self.at_excerpt_edge(if forward { 1 } else { -1 })
        {
            return;
        }
        self.edit_at_caret(|d| d.delete_to_line_edge(forward));
    }

    fn delete_word(&mut self, direction: i32) {
        if self.read_only || self.delete_selection() || self.at_excerpt_edge(direction) {
            return;
        }
        self.edit_at_caret(|d| d.delete_word(direction));
    }

    fn undo(&mut self) {
        if self.read_only {
            return;
        }
        let Some((_, document, line, _)) = self.caret_document() else {
            return;
        };
        self.buffer.undo_at(&document);
        self.sync_caret_from_document(&document, Some(line));
    }

    fn redo(&mut self) {
        if self.read_only {
            return;
        }
        let Some((_, document, line, _)) = self.caret_document() else {
            return;
        };
        self.buffer.redo_at(&document);
        self.sync_caret_from_document(&document, Some(line));
    }

    // ----- moving ----------------------------------------------------------------------------------------------

    fn start_selecting(&mut self, selecting: bool) {
        if selecting {
            self.anchor.get_or_insert(self.caret);
        } else {
            self.anchor = None;
        }
    }

    fn move_horizontally(&mut self, direction: i32, selecting: bool) {
        if self.buffer.row_count() == 0 {
            return;
        }
        if !selecting && let Some((start, end)) = self.selection_range() {
            self.caret = if direction < 0 { start } else { end };
            self.anchor = None;
            self.remember_column();
            return;
        }
        self.start_selecting(selecting);
        let line = self.current_line();
        if direction < 0 {
            if self.caret.column > 0 {
                self.caret.column = grapheme_prev(&line, self.caret.column);
            } else if let Some(prev) = self.prev_code_row(self.caret.virtual_line) {
                self.caret.virtual_line = prev;
                self.caret.column = self.line_len(prev);
            }
        } else if self.caret.column < line.len() {
            self.caret.column = grapheme_next(&line, self.caret.column);
        } else if let Some(next) = self.next_code_row(self.caret.virtual_line) {
            self.caret.virtual_line = next;
            self.caret.column = 0;
        }
        self.remember_column();
    }

    fn move_vertically(&mut self, delta: i32, selecting: bool) {
        if self.buffer.row_count() == 0 || delta == 0 {
            return;
        }
        self.start_selecting(selecting);
        let mut target = self.caret.virtual_line;
        for _ in 0..delta.unsigned_abs() {
            let next = if delta < 0 {
                self.prev_code_row(target)
            } else {
                self.next_code_row(target)
            };
            match next {
                Some(row) => target = row,
                None => break,
            }
        }
        if target == self.caret.virtual_line {
            // Up from the first line goes to its start, down from the last to its end, as in an editor
            self.caret.column = if delta < 0 { 0 } else { self.line_len(target) };
            self.remember_column();
            return;
        }
        self.caret.virtual_line = target;
        let line = self.current_line();
        self.caret.column = char_to_byte_col(&line, self.preferred_col.min(line.chars().count()));
    }

    fn move_word(&mut self, direction: i32, selecting: bool) {
        self.start_selecting(selecting);
        let line = self.current_line();
        let mut col = floor_boundary(&line, self.caret.column);
        if direction < 0 {
            if col == 0 {
                self.move_horizontally(-1, selecting);
                return;
            }
            while let Some(c) = line[..col]
                .chars()
                .next_back()
                .filter(|c| c.is_whitespace())
            {
                col -= c.len_utf8();
            }
            while let Some(c) = line[..col].chars().next_back().filter(|c| is_word_char(*c)) {
                col -= c.len_utf8();
            }
        } else {
            if col >= line.len() {
                self.move_horizontally(1, selecting);
                return;
            }
            while let Some(c) = line[col..].chars().next().filter(|c| is_word_char(*c)) {
                col += c.len_utf8();
            }
            while let Some(c) = line[col..].chars().next().filter(|c| c.is_whitespace()) {
                col += c.len_utf8();
            }
        }
        self.caret.column = col;
        self.remember_column();
    }

    fn move_home(&mut self, selecting: bool) {
        self.start_selecting(selecting);
        // The first press goes to where the text starts, the next to the start of the line
        let line = self.current_line();
        let indent = line.len() - line.trim_start().len();
        self.caret.column = if self.caret.column != indent && indent < line.len() {
            indent
        } else {
            0
        };
        self.remember_column();
    }

    fn move_end(&mut self, selecting: bool) {
        self.start_selecting(selecting);
        self.caret.column = self.current_line().len();
        self.remember_column();
    }

    fn move_to_boundary(&mut self, start: bool, selecting: bool) {
        self.start_selecting(selecting);
        let row = if start {
            (0..self.buffer.row_count())
                .find(|i| self.buffer.rows()[*i].kind == MultibufferRowKind::Code)
        } else {
            (0..self.buffer.row_count())
                .rev()
                .find(|i| self.buffer.rows()[*i].kind == MultibufferRowKind::Code)
        };
        if let Some(row) = row {
            self.caret.virtual_line = row;
            self.caret.column = if start { 0 } else { self.line_len(row) };
            self.remember_column();
        }
    }

    fn select_all(&mut self) {
        let first = (0..self.buffer.row_count())
            .find(|i| self.buffer.rows()[*i].kind == MultibufferRowKind::Code);
        let last = (0..self.buffer.row_count())
            .rev()
            .find(|i| self.buffer.rows()[*i].kind == MultibufferRowKind::Code);
        if let (Some(first), Some(last)) = (first, last) {
            self.anchor = Some(CaretPos {
                virtual_line: first,
                column: 0,
            });
            self.caret = CaretPos {
                virtual_line: last,
                column: self.line_len(last),
            };
        }
    }

    /// The scroll moved just far enough to have the caret in sight.
    fn ensure_caret_visible(&mut self, bounds: Rect, font: &Font) {
        let m = self.metrics(font);
        let content = Self::content_rect(bounds);
        let top = self.row_top(&m, self.caret.virtual_line);
        let bottom = top + m.line;
        if top < self.scroll.y {
            self.scroll.y = top;
        }
        if bottom > self.scroll.y + content.height {
            self.scroll.y = bottom - content.height;
        }
        let caret_x = Self::x_of(font, m.px, &self.current_line(), self.caret.column);
        let room = (content.width - m.gutter).max(20.0);
        if caret_x < self.scroll.x + 4.0 {
            self.scroll.x = (caret_x - 4.0).max(0.0);
        }
        if caret_x > self.scroll.x + room - 20.0 {
            self.scroll.x = caret_x - room + 20.0;
        }
        self.clamp_scroll(&m, font, bounds);
    }

    // ----- the pointer -----------------------------------------------------------------------------------------

    /// The row and the column a point is at; the nearest row of code for one on a header or a gap.
    fn point_to_caret(&self, bounds: Rect, font: &Font, point: Vec2) -> CaretPos {
        let m = self.metrics(font);
        let content = Self::content_rect(bounds);
        if self.buffer.row_count() == 0 {
            return CaretPos::default();
        }
        let row = self.row_at_y(&m, (point.y - content.y + self.scroll.y).max(0.0));
        let row = self.nearest_code_row(row).unwrap_or(row);
        let mut column = 0;
        if let Some((e, l)) = self.buffer.virtual_line_to_source(row) {
            let x = point.x - (content.x + m.gutter) + self.scroll.x;
            column = Self::column_at(font, m.px, &self.buffer.line_of(e, l), x);
        }
        CaretPos {
            virtual_line: row,
            column,
        }
    }

    /// The rectangles of the buttons of a header: fewer lines, more lines, open.
    fn header_buttons(m: &Metrics, content: Rect, top: f32) -> [Rect; 3] {
        let right = content.x + content.width - 8.0;
        let (w, h) = (22.0, 18.0);
        let y = top + (m.header - h) * 0.5;
        [
            Rect::new(right - w * 3.0 - 8.0, y, w, h),
            Rect::new(right - w * 2.0 - 4.0, y, w, h),
            Rect::new(right - w, y, w, h),
        ]
    }

    fn header_hit(&mut self, bounds: Rect, font: &Font, point: Vec2) -> HeaderHit {
        let m = self.metrics(font);
        let content = Self::content_rect(bounds);
        let row = self.row_at_y(&m, (point.y - content.y + self.scroll.y).max(0.0));
        let Some(info) = self.buffer.rows().get(row).copied() else {
            return HeaderHit::Nothing;
        };
        if info.kind != MultibufferRowKind::Header {
            return HeaderHit::Nothing;
        }
        let top = content.y + self.row_top(&m, row) - self.scroll.y;
        let [minus, plus, open] = Self::header_buttons(&m, content, top);
        let step = self.context_expand_step.max(1);
        if minus.contains(point) {
            self.buffer.contract_context(info.excerpt_index, step);
        } else if plus.contains(point) {
            self.buffer.expand_context(info.excerpt_index, step, step);
        } else if open.contains(point) {
            return HeaderHit::Open(info.excerpt_index);
        } else {
            self.buffer.toggle_collapse(info.excerpt_index);
        }
        self.normalize_caret();
        HeaderHit::Handled
    }

    fn press(&mut self, ctx: &mut EventCtx, event: &Event, position: Vec2) {
        let bounds = ctx.bounds;
        ctx.focus();
        ctx.capture();
        self.dragging = true;
        match self.header_hit(bounds, &ctx.font, position) {
            HeaderHit::Open(index) => {
                self.dragging = false;
                ctx.release();
                if let Some(path) = self.buffer.excerpts()[index].file_path.clone() {
                    ctx.emit(Action::Custom(format!("open:{path}")));
                }
                if let Some(open) = self.on_open_source.as_mut() {
                    open(&self.buffer.excerpts()[index]);
                }
            }
            HeaderHit::Handled => {
                self.dragging = false;
                ctx.release();
            }
            HeaderHit::Nothing => self.place_caret(event, position, bounds, &ctx.font),
        }
        self.caret_visible = true;
        self.blink = 0.0;
        self.ensure_caret_visible(bounds, &ctx.font);
        ctx.consume();
        ctx.redraw();
    }

    /// A press in the code: the caret there, a double click picks the word and a triple the line.
    fn place_caret(&mut self, event: &Event, position: Vec2, bounds: Rect, font: &Font) {
        let at = self.point_to_caret(bounds, font, position);
        let close = (position - self.last_click_pos).length() < 6.0
            && (0.0..CLICK_SECONDS).contains(&(event.time - self.last_click_time));
        self.click_count = if close { self.click_count % 3 + 1 } else { 1 };
        self.last_click_time = event.time;
        self.last_click_pos = position;
        let before = self.caret;
        self.caret = at;
        if event.modifiers.shift {
            self.anchor.get_or_insert(before);
        } else {
            self.anchor = None;
        }
        if !event.modifiers.shift
            && self.click_count > 1
            && let Some((e, l)) = self.current_source()
        {
            let line = self.buffer.line_of(e, l).to_owned();
            let (from, to) = if self.click_count == 2 {
                let mut s = floor_boundary(&line, self.caret.column);
                let mut e = s;
                while let Some(c) = line[..s].chars().next_back().filter(|c| is_word_char(*c)) {
                    s -= c.len_utf8();
                }
                while let Some(c) = line[e..].chars().next().filter(|c| is_word_char(*c)) {
                    e += c.len_utf8();
                }
                (s, e)
            } else {
                (0, line.len())
            };
            self.anchor = Some(CaretPos {
                virtual_line: self.caret.virtual_line,
                column: from,
            });
            self.caret.column = to;
        }
        self.remember_column();
    }

    fn page_lines(&self, bounds: Rect, font: &Font) -> i32 {
        let m = self.metrics(font);
        ((Self::content_rect(bounds).height / m.line).floor() as i32).max(1)
    }

    fn key(&mut self, ctx: &mut EventCtx, key: Key, event: &Event) -> bool {
        let mods = event.modifiers;
        let selecting = mods.shift;
        let primary = mods.primary();
        let reach = CaretReach::of(key, mods);
        let bounds = ctx.bounds;
        match key {
            Key::Escape => {
                if self.find.is_some() {
                    self.close_find();
                } else if self.has_selection() {
                    self.anchor = None;
                } else if let Some(close) = self.on_close_requested.as_mut() {
                    if !close() {
                        return false;
                    }
                } else {
                    return false;
                }
            }
            Key::F if primary => self.open_find(None),
            Key::F3 => {
                if self.find.is_none() {
                    self.open_find(None);
                } else {
                    self.step_find(!selecting, false);
                }
            }
            Key::Up if reach == CaretReach::Text => self.move_to_boundary(true, selecting),
            Key::Down if reach == CaretReach::Text => self.move_to_boundary(false, selecting),
            // Scrolls without taking the caret along
            Key::Up if primary => {
                let m = self.metrics(&ctx.font);
                self.scroll.y -= m.line;
                self.clamp_scroll(&m, &ctx.font, bounds);
                self.free_scroll = true;
            }
            Key::Down if primary => {
                let m = self.metrics(&ctx.font);
                self.scroll.y += m.line;
                self.clamp_scroll(&m, &ctx.font, bounds);
                self.free_scroll = true;
            }
            Key::Left if reach == CaretReach::Word => self.move_word(-1, selecting),
            Key::Right if reach == CaretReach::Word => self.move_word(1, selecting),
            Key::Left if reach == CaretReach::Line => self.move_home(selecting),
            Key::Right if reach == CaretReach::Line => self.move_end(selecting),
            Key::Left => self.move_horizontally(-1, selecting),
            Key::Right => self.move_horizontally(1, selecting),
            Key::Up => self.move_vertically(-1, selecting),
            Key::Down => self.move_vertically(1, selecting),
            Key::PageUp => {
                let n = self.page_lines(bounds, &ctx.font);
                self.move_vertically(-n, selecting);
            }
            Key::PageDown => {
                let n = self.page_lines(bounds, &ctx.font);
                self.move_vertically(n, selecting);
            }
            Key::Home if primary => self.move_to_boundary(true, selecting),
            Key::End if primary => self.move_to_boundary(false, selecting),
            Key::Home => self.move_home(selecting),
            Key::End => self.move_end(selecting),
            Key::A if primary => self.select_all(),
            Key::C if primary => {
                let text = self.selected_text();
                if !text.is_empty() {
                    ctx.copy_text(text);
                }
            }
            // Pasting arrives as its own event
            Key::V if primary => {}
            Key::X if primary && !self.read_only => {
                let text = self.selected_text();
                if !text.is_empty() {
                    ctx.copy_text(text);
                    self.delete_selection();
                }
            }
            Key::Z if primary && mods.shift => self.redo(),
            Key::Y if primary => self.redo(),
            Key::Z if primary => self.undo(),
            Key::Slash if primary => self.toggle_comment(),
            Key::Backspace if reach == CaretReach::Word => self.delete_word(-1),
            Key::Delete if reach == CaretReach::Word => self.delete_word(1),
            Key::Backspace if reach == CaretReach::Line => self.delete_to_line_edge(false),
            Key::Delete if reach == CaretReach::Line => self.delete_to_line_edge(true),
            Key::Backspace => self.backspace(),
            Key::Delete => self.delete_forward(),
            Key::Enter if primary => {
                let taken = self.on_control_enter.as_mut().is_some_and(|f| f());
                if !taken {
                    self.new_line();
                }
            }
            Key::Enter => self.new_line(),
            Key::Tab if mods.shift => self.outdent(),
            Key::Tab => self.indent(),
            _ => return false,
        }
        self.normalize_caret();
        true
    }
}

impl Widget for MultibufferEditor {
    /// The editor always scrolls its own excerpts, vertically and (with Shift) sideways.
    fn accepts_scroll(&self) -> bool {
        true
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        let m = self.metrics(font);
        let wanted = self.content_height(&m) + 2.0 * PADDING;
        Vec2::new(available.x.max(240.0), wanted.clamp(120.0, 440.0))
    }

    fn focusable(&self) -> bool {
        true
    }

    /// Tab indents (and Shift+Tab outdents) in text that can be edited, so it is not the key that moves on.
    fn wants_tab(&self) -> bool {
        !self.read_only
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        // A document changed somewhere else: the rows follow it
        if self.buffer.sync_if_needed() {
            self.normalize_caret();
            ctx.redraw();
        }
        if self
            .find
            .as_ref()
            .is_some_and(|f| f.revision != self.buffer.revision())
        {
            self.refind();
            ctx.redraw();
        }
        // A selection dragged out of the rows keeps scrolling the way it was dragged
        if self.dragging && self.bar_drag.is_none() && dt > 0.0 {
            let content = Self::content_rect(ctx.bounds);
            let past = |value: f32, low: f32, high: f32| {
                if value < low {
                    value - low
                } else if value > high {
                    value - high
                } else {
                    0.0
                }
            };
            let outside = Vec2::new(
                past(self.pointer.x, content.x, content.right()),
                past(self.pointer.y, content.y, content.bottom()),
            );
            if outside != Vec2::ZERO {
                let m = self.metrics(&ctx.font);
                // Faster the farther out, but not past what can be followed
                self.scroll += outside.clamp(Vec2::splat(-160.0), Vec2::splat(160.0)) * 8.0 * dt;
                self.clamp_scroll(&m, &ctx.font, ctx.bounds);
                let at = self.point_to_caret(ctx.bounds, &ctx.font, self.pointer);
                self.anchor.get_or_insert(self.caret);
                self.caret = at;
                self.remember_column();
                ctx.redraw();
            }
        }
        if self.reveal {
            self.reveal = false;
            self.ensure_caret_visible(ctx.bounds, &ctx.font);
            ctx.redraw();
        }
        if ctx.focused {
            self.blink += dt;
            if self.blink >= BLINK {
                self.blink = 0.0;
                self.caret_visible = !self.caret_visible;
                ctx.redraw();
            }
            ctx.redraw_after(BLINK - self.blink);
        } else if !self.caret_visible {
            self.caret_visible = true;
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let bounds = ctx.bounds;
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let position = pointer.position;
                match pointer.phase {
                    Phase::Down if pointer.button == MouseButton::Left => {
                        if bounds.contains(position) {
                            self.pointer = position;
                            let m = self.metrics(&ctx.font);
                            let content = Self::content_rect(bounds);
                            if self.press_find(ctx, position) {
                                return;
                            }
                            if let Some((track, thumb)) = self.bar_geometry(&m, bounds, content) {
                                let grab = Rect::new(
                                    track.x - 4.0,
                                    track.y,
                                    track.width + 6.0,
                                    track.height,
                                );
                                if grab.contains(position) {
                                    // Held where it is grabbed on the thumb, in the middle of it when grabbed beside it
                                    let held = if thumb.contains(position) {
                                        position.y - thumb.y
                                    } else {
                                        thumb.height * 0.5
                                    };
                                    self.bar_drag = Some(held);
                                    self.drag_bar(ctx, position.y, held);
                                    ctx.focus();
                                    ctx.capture();
                                    ctx.consume();
                                    ctx.redraw();
                                    return;
                                }
                            }
                            self.press(ctx, event, position);
                        }
                    }
                    Phase::Move if self.bar_drag.is_some() => {
                        let held = self.bar_drag.unwrap_or(0.0);
                        self.drag_bar(ctx, position.y, held);
                        ctx.consume();
                        ctx.redraw();
                    }
                    Phase::Up | Phase::Cancel if self.bar_drag.is_some() => {
                        self.bar_drag = None;
                        ctx.release();
                        ctx.consume();
                        ctx.redraw();
                    }
                    Phase::Move if self.dragging => {
                        self.pointer = position;
                        let at = self.point_to_caret(bounds, &ctx.font, position);
                        self.anchor.get_or_insert(self.caret);
                        self.caret = at;
                        self.remember_column();
                        self.ensure_caret_visible(bounds, &ctx.font);
                        ctx.consume();
                        ctx.redraw();
                    }
                    Phase::Up | Phase::Cancel if self.dragging => {
                        self.dragging = false;
                        ctx.release();
                        ctx.consume();
                        ctx.redraw();
                    }
                    _ => {}
                }
            }
            InputEvent::Scroll(scroll) => {
                if !bounds.contains(event.mouse) && !ctx.hovered {
                    return;
                }
                let m = self.metrics(&ctx.font);
                let mut delta = scroll.pixels(Vec2::new(bounds.width, bounds.height));
                // Shift turns a wheel that only goes up and down sideways
                if event.modifiers.shift && delta.x == 0.0 {
                    delta = Vec2::new(delta.y, 0.0);
                }
                self.scroll -= delta;
                self.clamp_scroll(&m, &ctx.font, bounds);
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                if self.find_key(*key, event) {
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                self.free_scroll = false;
                if self.key(ctx, *key, event) {
                    if !self.free_scroll {
                        self.ensure_caret_visible(bounds, &ctx.font);
                    }
                    self.caret_visible = true;
                    self.blink = 0.0;
                    ctx.consume();
                    ctx.redraw();
                }
            }
            InputEvent::Text(text) if ctx.focused && self.find_text(text) => {
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Paste(text) if ctx.focused && self.find_text(text) => {
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Text(text) if ctx.focused && !self.read_only => {
                if text.is_empty() {
                    return;
                }
                self.type_text(text);
                self.normalize_caret();
                self.ensure_caret_visible(bounds, &ctx.font);
                self.caret_visible = true;
                self.blink = 0.0;
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Paste(text) if ctx.focused && !self.read_only => {
                let text = text.replace("\r\n", "\n").replace('\r', "\n");
                self.grouped(|editor| {
                    editor.delete_selection();
                    editor.insert_text(&text);
                });
                self.normalize_caret();
                self.ensure_caret_visible(bounds, &ctx.font);
                self.caret_visible = true;
                self.blink = 0.0;
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Focus(false) if self.dragging || self.bar_drag.is_some() => {
                self.dragging = false;
                self.bar_drag = None;
                ctx.release();
            }
            _ => {}
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let bounds = ctx.bounds;
        let theme = ctx.theme;
        let font = ctx.font;
        let focused = ctx.focused;
        let m = self.metrics(font);
        let content = Self::content_rect(bounds);
        ctx.canvas.rounded_rect(bounds, 4.0, theme.surface);
        ctx.canvas.stroke_rect(bounds, 4.0, 1.0, theme.border);
        if content.width <= 0.0 || content.height <= 0.0 {
            return;
        }
        if self.buffer.row_count() == 0 {
            let message = "No excerpts to display.";
            let size = font.measure(message, m.px);
            ctx.canvas.text(
                font,
                message,
                Vec2::new(
                    content.x + (content.width - size.x) * 0.5,
                    content.y + (content.height - size.y) * 0.5,
                ),
                m.px,
                theme.muted,
            );
            return;
        }
        self.ensure_layout(&m);
        let total = self.content_height(&m);
        let scroll_y = self.scroll.y.clamp(0.0, (total - content.height).max(0.0));
        let scroll_x = self.scroll.x.max(0.0);
        let selection = self.selection_range();
        let current_found = self.find_current();
        // Only the rows in sight are painted
        let first = self.row_at_y(&m, scroll_y);
        let rows = self.buffer.rows();

        ctx.canvas.clipped(content, |canvas| {
            for (index, row) in rows.iter().enumerate().skip(first) {
                let top = content.y + self.row_top(&m, index) - scroll_y;
                if top > content.y + content.height {
                    break;
                }
                let h = Self::row_height(&m, row.kind);
                let rect = Rect::new(content.x, top, content.width, h);
                let ex = &self.buffer.excerpts()[row.excerpt_index];
                match row.kind {
                    MultibufferRowKind::Header => {
                        self.paint_header(canvas, font, theme, &m, content, rect, ex);
                    }
                    MultibufferRowKind::Gap => {
                        canvas.fill_rect(rect, theme.elevated.with_alpha(0.45));
                        canvas.fill_rect(
                            Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
                            theme.border.with_alpha(0.4),
                        );
                        let text = format!("⋯ {} hidden lines", row.gap_line_count);
                        canvas.text(
                            font,
                            &text,
                            Vec2::new(content.x + m.gutter + 8.0, rect.y + (h - m.line) * 0.5),
                            m.px * 0.9,
                            theme.muted,
                        );
                    }
                    MultibufferRowKind::Code => {
                        ex.ensure_highlight();
                        let line = self.buffer.line_of(row.excerpt_index, row.source_line);
                        let (found, found_from) = match &self.find {
                            Some(find) => {
                                let low = find.matches.partition_point(|f| f.row < index);
                                let high = find.matches.partition_point(|f| f.row <= index);
                                (&find.matches[low..high], low)
                            }
                            None => (&[][..], 0),
                        };
                        let current = current_found.and_then(|c| c.checked_sub(found_from));
                        self.paint_code(
                            canvas, font, theme, &m, content, rect, index, *row, ex, &line,
                            selection, scroll_x, focused, found, current,
                        );
                    }
                }
            }
        });

        // The scroll bar
        if let Some((track, thumb)) = self.bar_geometry(&m, bounds, content) {
            let held = self.bar_drag.is_some();
            ctx.canvas.rounded_rect(
                track,
                track.width * 0.5,
                theme.border.with_alpha(if held { 0.35 } else { 0.18 }),
            );
            ctx.canvas.rounded_rect(
                thumb,
                track.width * 0.5,
                theme.muted.with_alpha(if held { 0.8 } else { 0.5 }),
            );
        }
        if let Some(find) = &self.find {
            let current = self.find_current();
            self.paint_find(ctx.canvas, font, theme, &m, content, find, current, focused);
        }
    }
}

impl MultibufferEditor {
    #[allow(clippy::too_many_arguments)]
    fn paint_header(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        theme: &Theme,
        m: &Metrics,
        content: Rect,
        rect: Rect,
        ex: &MultibufferExcerpt,
    ) {
        canvas.fill_rect(rect, theme.elevated.with_alpha(0.98));
        canvas.fill_rect(
            Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
            theme.border.with_alpha(0.8),
        );
        let marker = if ex.collapsed { "▸" } else { "▾" };
        let title = match &ex.file_path {
            Some(path) => format!("{marker} {}  —  {path}", ex.title),
            None => format!("{marker} {}", ex.title),
        };
        let lines = if ex.collapsed {
            String::new()
        } else {
            format!("  ({} lines)", ex.line_count())
        };
        let buttons = Self::header_buttons(m, content, rect.y);
        let room = Rect::new(
            rect.x,
            rect.y,
            (buttons[0].x - rect.x - 8.0).max(0.0),
            rect.height,
        );
        canvas.clipped(room, |canvas| {
            canvas.text(
                font,
                &format!("{title}{lines}"),
                Vec2::new(rect.x + 8.0, rect.y + (rect.height - m.line) * 0.5),
                m.px,
                theme.text,
            );
        });
        for (r, label) in buttons.iter().zip(["-", "+", "↗"]) {
            canvas.rounded_rect(*r, 3.0, theme.accent.with_alpha(0.22));
            canvas.stroke_rect(*r, 3.0, 1.0, theme.border.with_alpha(0.8));
            let w = font.measure(label, m.px * 0.9).x;
            canvas.text(
                font,
                label,
                Vec2::new(
                    r.x + (r.width - w) * 0.5,
                    r.y + (r.height - m.line * 0.9) * 0.5,
                ),
                m.px * 0.9,
                theme.text,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_code(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        theme: &Theme,
        m: &Metrics,
        content: Rect,
        rect: Rect,
        index: usize,
        row: MultibufferRow,
        ex: &MultibufferExcerpt,
        line: &str,
        selection: Option<(CaretPos, CaretPos)>,
        scroll_x: f32,
        focused: bool,
        found: &[FindMatch],
        current_found: Option<usize>,
    ) {
        let ink = theme.syntax_ink(theme.surface);
        let text_x = content.x + m.gutter - scroll_x;
        let y = rect.y + (rect.height - m.line) * 0.5;
        let code_area = Rect::new(
            content.x + m.gutter,
            rect.y,
            (content.width - m.gutter).max(0.0),
            rect.height,
        );
        // The line the excerpt is about and the lines a search found
        if ex.highlighted_line == Some(row.source_line) || ex.match_lines.contains(&row.source_line)
        {
            canvas.fill_rect(code_area, theme.accent.with_alpha(0.14));
        }
        // What a search found
        if !found.is_empty() {
            canvas.clipped(code_area, |canvas| {
                for (n, hit) in found.iter().enumerate() {
                    let x0 = text_x + Self::x_of(font, m.px, line, hit.start);
                    let x1 = text_x + Self::x_of(font, m.px, line, hit.end);
                    let alpha = if current_found == Some(n) { 0.55 } else { 0.28 };
                    canvas.fill_rect(
                        Rect::new(
                            x0,
                            rect.y + 1.0,
                            (x1 - x0).max(2.0),
                            (rect.height - 2.0).max(1.0),
                        ),
                        theme.accent.with_alpha(alpha),
                    );
                }
            });
        }
        // The selection
        if let Some((s, e)) = selection
            && index >= s.virtual_line
            && index <= e.virtual_line
        {
            let c0 = if index == s.virtual_line {
                floor_boundary(line, s.column)
            } else {
                0
            };
            let c1 = if index == e.virtual_line {
                floor_boundary(line, e.column)
            } else {
                line.len()
            };
            let end_of_line = index != e.virtual_line;
            if c0 != c1 || end_of_line {
                let x0 = text_x + Self::x_of(font, m.px, line, c0);
                let mut x1 = text_x + Self::x_of(font, m.px, line, c1);
                // A selection that carries on to the next line shows a little past the end of this one
                if end_of_line {
                    x1 += m.px * 0.4;
                }
                canvas.clipped(code_area, |canvas| {
                    canvas.fill_rect(
                        Rect::new(x0, rect.y, (x1 - x0).max(2.0), rect.height),
                        theme.selection,
                    );
                });
            }
        }
        // The text, in the colours of its syntax where the excerpt has any
        canvas.clipped(code_area, |canvas| {
            let highlight = ex.highlight.borrow();
            let spans = ex
                .highlighter
                .as_ref()
                .and_then(|_| highlight.lines.get(row.source_line));
            match spans {
                Some(spans) => {
                    let mut last = 0usize;
                    for span in spans {
                        let start = floor_boundary(line, span.start);
                        let end = floor_boundary(line, span.end());
                        if start > last {
                            self.paint_segment(
                                canvas, font, m, line, last, start, text_x, y, theme.text,
                            );
                        }
                        if end > start {
                            self.paint_segment(
                                canvas,
                                font,
                                m,
                                line,
                                start,
                                end,
                                text_x,
                                y,
                                ink.color(span.kind),
                            );
                        }
                        last = last.max(end);
                    }
                    if last < line.len() {
                        self.paint_segment(
                            canvas,
                            font,
                            m,
                            line,
                            last,
                            line.len(),
                            text_x,
                            y,
                            theme.text,
                        );
                    }
                }
                None => {
                    canvas.text(font, line, Vec2::new(text_x, y), m.px, theme.text);
                }
            }
            // The caret
            if focused && self.caret_visible && index == self.caret.virtual_line {
                let x = text_x + Self::x_of(font, m.px, line, self.caret.column);
                canvas.fill_rect(
                    Rect::new(x, rect.y + 1.0, 1.5, (rect.height - 2.0).max(1.0)),
                    theme.accent,
                );
            }
        });
        // The gutter over what scrolled under it
        let gutter = Rect::new(content.x, rect.y, m.gutter, rect.height);
        canvas.fill_rect(gutter, theme.elevated.with_alpha(0.7));
        if self.line_numbers {
            let number = (row.source_line + 1).to_string();
            let w = font.measure(&number, m.px).x;
            canvas.text(
                font,
                &number,
                Vec2::new(gutter.right() - 10.0 - w, y),
                m.px,
                if index == self.caret.virtual_line {
                    theme.text
                } else {
                    theme.line_number()
                },
            );
        }
    }

    /// The find bar: the query, how many matches there are, the buttons.
    #[allow(clippy::too_many_arguments)]
    fn paint_find(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        theme: &Theme,
        m: &Metrics,
        content: Rect,
        find: &FindState,
        current: Option<usize>,
        focused: bool,
    ) {
        let layout = Self::find_layout(m, content);
        if layout.bar.width < 80.0 {
            return;
        }
        canvas.shadow(layout.bar, 4.0, 10.0, Color::BLACK.with_alpha(0.3));
        canvas.rounded_rect(layout.bar, 4.0, theme.elevated);
        canvas.stroke_rect(
            layout.bar,
            4.0,
            1.0,
            if find.focused && focused {
                theme.accent
            } else {
                theme.border
            },
        );
        let px = m.px * 0.95;
        let text_y = |r: Rect| r.y + (r.height - m.line * 0.95).max(0.0) * 0.5;
        // The count of matches, then the query in what room is left
        let count = if find.query.is_empty() {
            String::new()
        } else if find.matches.is_empty() {
            "No results".to_owned()
        } else {
            format!("{}/{}", current.map_or(0, |c| c + 1), find.matches.len())
        };
        let count_w = font.measure(&count, px * 0.9).x;
        let query_room = Rect::new(
            layout.field.x,
            layout.field.y,
            (layout.field.width - count_w - 10.0).max(0.0),
            layout.field.height,
        );
        canvas.clipped(query_room, |canvas| {
            if find.query.is_empty() {
                canvas.text(
                    font,
                    "Find",
                    Vec2::new(query_room.x + 4.0, text_y(query_room)),
                    px,
                    theme.muted,
                );
            } else {
                let width = font.measure(&find.query, px).x;
                // The end of the query stays in sight
                let x = query_room.x + 4.0 - (width + 8.0 - query_room.width).max(0.0);
                canvas.text(
                    font,
                    &find.query,
                    Vec2::new(x, text_y(query_room)),
                    px,
                    theme.text,
                );
                if find.focused && focused && self.caret_visible {
                    canvas.fill_rect(
                        Rect::new(
                            x + width + 1.0,
                            query_room.y + 2.0,
                            1.5,
                            query_room.height - 4.0,
                        ),
                        theme.accent,
                    );
                }
            }
        });
        canvas.text(
            font,
            &count,
            Vec2::new(layout.field.right() - count_w - 2.0, text_y(layout.field)),
            px * 0.9,
            if find.matches.is_empty() && !find.query.is_empty() {
                theme.danger
            } else {
                theme.muted
            },
        );
        for (rect, label, on) in [
            (layout.case, "Aa", find.options.case_sensitive),
            (layout.word, "W", find.options.whole_word),
        ] {
            if on {
                canvas.rounded_rect(rect, 3.0, theme.accent.with_alpha(0.35));
            }
            let w = font.measure(label, px * 0.85).x;
            canvas.text(
                font,
                label,
                Vec2::new(rect.x + (rect.width - w) * 0.5, text_y(rect)),
                px * 0.85,
                theme.text,
            );
        }
        let ink = theme.text;
        let (up, down) = (layout.previous.center(), layout.next.center());
        canvas.fill_triangle(
            Vec2::new(up.x - 4.0, up.y + 2.0),
            Vec2::new(up.x + 4.0, up.y + 2.0),
            Vec2::new(up.x, up.y - 3.0),
            ink,
        );
        canvas.fill_triangle(
            Vec2::new(down.x - 4.0, down.y - 2.0),
            Vec2::new(down.x + 4.0, down.y - 2.0),
            Vec2::new(down.x, down.y + 3.0),
            ink,
        );
        let c = layout.close.center();
        canvas.line(
            Vec2::new(c.x - 3.5, c.y - 3.5),
            Vec2::new(c.x + 3.5, c.y + 3.5),
            1.4,
            ink,
        );
        canvas.line(
            Vec2::new(c.x - 3.5, c.y + 3.5),
            Vec2::new(c.x + 3.5, c.y - 3.5),
            1.4,
            ink,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_segment(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        m: &Metrics,
        line: &str,
        from: usize,
        to: usize,
        text_x: f32,
        y: f32,
        color: Color,
    ) {
        if from >= to {
            return;
        }
        let x = text_x + Self::x_of(font, m.px, line, from);
        canvas.text(font, &line[from..to], Vec2::new(x, y), m.px, color);
    }
}
