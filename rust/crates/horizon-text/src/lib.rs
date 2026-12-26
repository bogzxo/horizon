//! Pure text document/editing core for Horizon UI.
//!
//! Ports core editor document behavior from Horizon.UI `UITextDocument`.

use regex::RegexBuilder;
use std::cmp::Ordering;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

mod carets;
mod continuing;
mod lines;
mod tags;
mod typing;
pub use continuing::Continues;
pub use lines::LetterCase;
pub use tags::LinkedTag;
pub use typing::{PairRules, keep_case};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextPosition {
    pub line: usize,
    pub column: usize, // UTF-8 byte offset, char boundary
}
impl TextPosition {
    pub const fn new(line: usize, column: usize) -> Self {
        Self { line, column }
    }
}
impl Ord for TextPosition {
    fn cmp(&self, other: &Self) -> Ordering {
        self.line
            .cmp(&other.line)
            .then(self.column.cmp(&other.column))
    }
}
impl PartialOrd for TextPosition {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FindOptions {
    pub match_case: bool,
    pub whole_word: bool,
    pub regex: bool,
    /// What is put in is written in capitals, small letters or with a capital first like what it replaces.
    pub keep_case: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextMatch {
    pub line: usize,
    pub column: usize,
    pub length: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextSelection {
    pub caret: TextPosition,
    pub anchor: TextPosition,
}
impl TextSelection {
    pub const fn new(caret: TextPosition, anchor: TextPosition) -> Self {
        Self { caret, anchor }
    }
    pub fn start(self) -> TextPosition {
        if self.caret < self.anchor {
            self.caret
        } else {
            self.anchor
        }
    }
    pub fn end(self) -> TextPosition {
        if self.caret < self.anchor {
            self.anchor
        } else {
            self.caret
        }
    }
    pub fn is_empty(self) -> bool {
        self.caret == self.anchor
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub start: TextPosition,
    pub end: TextPosition,
    pub text: String,
}

/// A replacement in document coordinates immediately before and after one
/// splice. Positions stick to the following text, including across newlines.
#[derive(Clone, Copy, Debug)]
pub struct TextSplice {
    pub start: TextPosition,
    pub old_end: TextPosition,
    pub new_end: TextPosition,
}
impl TextSplice {
    /// A position inside removed text loses its anchor.
    pub fn map(self, position: TextPosition) -> Option<TextPosition> {
        if position < self.start {
            return Some(position);
        }
        if position < self.old_end {
            return None;
        }
        let column = if position.line == self.old_end.line {
            self.new_end.column + (position.column - self.old_end.column)
        } else {
            position.column
        };
        Some(TextPosition::new(
            self.new_end.line + (position.line - self.old_end.line),
            column,
        ))
    }
}

/// Line-range invalidation for incremental consumers (syntax/layout).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EditRange {
    pub start_line: usize,
    pub old_end_line: usize,
    pub new_end_line: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoldRange {
    pub start_line: usize,
    pub end_line: usize,
    pub collapsed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditKind {
    Other,
    Typing,
    Deleting,
}

#[derive(Clone, Debug)]
struct LineDelta {
    start_line: usize,
    new_count: usize,
    old_lines: Vec<String>,
}

#[derive(Clone, Debug)]
struct Snapshot {
    step_id: u64,
    deltas: Vec<LineDelta>,
    caret: TextPosition,
    anchor: TextPosition,
    extra_carets: Vec<TextSelection>,
}

const MAX_UNDO: usize = 300;

/// Tells one document from every other of this program. A copy is another document, it goes its own way from there.
#[derive(Debug)]
struct Identity(u64);

impl Identity {
    fn next() -> Self {
        static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self(LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

impl Clone for Identity {
    fn clone(&self) -> Self {
        Self::next()
    }
}

/// One state of the text of one document, see [`TextDocument::stamp`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextStamp {
    document: u64,
    version: u64,
    lines: usize,
}

impl TextStamp {
    /// How many lines the text had.
    pub fn line_count(self) -> usize {
        self.lines
    }
}

#[derive(Clone, Debug)]
pub struct TextDocument {
    identity: Identity,
    lines: Vec<String>,
    caret: TextPosition,
    anchor: TextPosition,
    preferred_column: usize,
    extra_carets: Vec<TextSelection>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_kind: EditKind,
    group_depth: usize,
    group_recorded: bool,
    batching: bool,
    suppress_undo_recording: bool,
    version: u64,
    indent: String,
    line_comment: String,
    block_comment: (String, String),
    close_pairs: bool,
    pair_rules: PairRules,
    continues: Continues,
    line_ending: LineEnding,
    find_error: Option<String>,
    folds: Vec<FoldRange>,
    last_edit: Option<EditRange>,
    // Per-document structural changes for independent excerpt consumers. No source text is retained.
    line_changes: std::collections::VecDeque<(u64, usize, isize)>,
    changes_floor: u64,
    /// For every late version the first line it changed and how many lines after the change stayed as they were.
    changed_lines: std::collections::VecDeque<(u64, usize, usize)>,
    splices: Option<(u64, Vec<TextSplice>)>,
    recent_edit: Option<EditRange>,
    dirty_from_line: Option<usize>,
    dirty_tracker: Option<(usize, usize, usize)>, // (min_start, min_tail, initial_lines)
    pending_edit: Option<(usize, usize, usize)>,  // (min_start, min_tail, initial_lines)
    box_from: BoxCorner,
    box_to: BoxCorner,
    /// The caret and how many others there are, while they are those of the box.
    box_made: Option<(TextPosition, usize)>,
}

/// A corner of a box that is selected. Its column is the one that is seen, so tabs and wide letters count as what they
/// take, and it can lie to the right of where a line ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BoxCorner {
    pub line: usize,
    pub column: usize,
}

/// The column after `letter`, which is seen at `column`.
fn after(column: usize, letter: &str, tab_size: usize) -> usize {
    match letter {
        "\t" => column + tab_size - column % tab_size,
        _ => column + letter.width().clamp(1, 2),
    }
}

/// How many columns `text` takes from the start of a line.
fn columns_of(text: &str, tab_size: usize) -> usize {
    if text.bytes().all(|byte| byte.is_ascii() && byte != b'\t') {
        return text.len();
    }
    text.graphemes(true).fold(0, |column, letter| after(column, letter, tab_size))
}

impl Default for TextDocument {
    fn default() -> Self {
        Self::new()
    }
}

fn normalize_line_endings(text: &str) -> (String, Option<LineEnding>) {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut ending = None;
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                    ending = Some(LineEnding::CrLf);
                } else if ending.is_none() {
                    ending = Some(LineEnding::Lf);
                }
                out.push('\n');
            }
            '\n' => {
                if ending.is_none() {
                    ending = Some(LineEnding::Lf);
                }
                out.push('\n');
            }
            _ => out.push(ch),
        }
    }
    (out, ending)
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WordPart {
    Space,
    Word,
    Punctuation,
    Symbol,
}

fn word_part_at(line: &str, col: usize) -> WordPart {
    let Some(ch) = line[col..].chars().next() else {
        return WordPart::Space;
    };
    if ch.is_whitespace() {
        return WordPart::Space;
    }
    if is_word_char(ch) {
        return WordPart::Word;
    }
    if ch.is_ascii_punctuation() {
        return WordPart::Punctuation;
    }
    // unicode: treat letters/digits as word, symbols as symbol
    if ch.is_alphabetic() || ch.is_numeric() {
        return WordPart::Word;
    }
    WordPart::Symbol
}

/// Whether a part of a name begins at `at`, which isn't the beginning of the line: `Two` in `oneTwo` and in `one_Two`,
/// and `Server` in `HTTPServer`.
fn begins_part(line: &str, at: usize) -> bool {
    let mut after = line[at..].chars();
    let (Some(before), Some(first)) = (line[..at].chars().next_back(), after.next()) else {
        return false;
    };
    let small_next = after.next().is_some_and(char::is_lowercase);
    before == '_' && first != '_' && is_word_char(first)
        || first.is_uppercase() && (before.is_lowercase() || before.is_numeric() || before.is_uppercase() && small_next)
}

fn prev_grapheme_boundary(line: &str, col: usize) -> usize {
    if col == 0 {
        return 0;
    }
    let mut prev = 0usize;
    for (idx, _) in line.grapheme_indices(true) {
        if idx >= col {
            return prev;
        }
        prev = idx;
    }
    prev
}
fn next_grapheme_boundary(line: &str, col: usize) -> usize {
    if col >= line.len() {
        return line.len();
    }
    for (idx, g) in line.grapheme_indices(true) {
        if idx == col {
            return idx + g.len();
        }
        if idx > col {
            return idx;
        }
    }
    line.len()
}
fn is_grapheme_boundary(line: &str, col: usize) -> bool {
    if col == 0 || col >= line.len() {
        return true;
    }
    line.grapheme_indices(true).any(|(i, _)| i == col)
}
fn clamp_to_char_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}
fn leading_whitespace_len(line: &str) -> usize {
    line.chars()
        .take_while(|c| c.is_whitespace())
        .map(|c| c.len_utf8())
        .sum()
}
fn is_only_char_after_whitespace(line: &str, character: char) -> bool {
    let ws = leading_whitespace_len(line);
    let rest = &line[ws..];
    let mut chars = rest.chars();
    chars.next() == Some(character) && chars.next().is_none()
}
fn previous_non_space(line: &str, column: usize) -> char {
    let col = clamp_to_char_boundary(line, column);
    line[..col]
        .chars()
        .rev()
        .find(|c| !c.is_whitespace())
        .unwrap_or('\0')
}
fn pair_for(ch: char) -> Option<char> {
    match ch {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '"' => Some('"'),
        _ => None,
    }
}

/// Where a caret goes that stands inside of `old` while `new` is written over it, both as offsets into them, and
/// whether the text around it is gone. What the two begin and end with alike is taken as not changed.
fn map_inside(old: &str, new: &str, offset: usize) -> (usize, bool) {
    let same = |pairs: &mut dyn Iterator<Item = (char, char)>| -> usize {
        pairs
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum()
    };
    let head = same(&mut old.chars().zip(new.chars()));
    if offset <= head {
        return (offset, false);
    }
    let tail = same(&mut old[head..].chars().rev().zip(new[head..].chars().rev()));
    if offset >= old.len() - tail {
        return (new.len() - (old.len() - offset), false);
    }
    // The same line and column in what is new.
    let before = &old[head..offset];
    let changed = &new[head..new.len() - tail];
    let lines = before.matches('\n').count();
    let mut line_start = 0;
    for _ in 0..lines {
        match changed[line_start..].find('\n') {
            Some(end) => line_start += end + 1,
            None => return (head + changed.len(), true),
        }
    }
    let column = before.len() - before.rfind('\n').map_or(0, |at| at + 1);
    let line = changed[line_start..].split('\n').next().unwrap_or("");
    let mut column = column.min(line.len());
    while !line.is_char_boundary(column) {
        column -= 1;
    }
    (head + line_start + column, true)
}

/// The first line of a change and how many lines behind it stay, for `old` lines at `start` of `count` that `new`
/// lines take the place of. A range from its first line to its last can't say that there is none, so where whole
/// lines come or go the line below them belongs to it, or the one above at the end of the text.
fn with_a_line(start: usize, old: usize, new: usize, count: usize) -> (usize, usize) {
    let below = count.saturating_sub(start + old);
    if old > 0 && new > 0 {
        (start, below)
    } else if below > 0 {
        (start, below - 1)
    } else {
        (start.saturating_sub(1), 0)
    }
}

impl TextDocument {
    pub fn new() -> Self {
        Self {
            identity: Identity::next(),
            lines: vec![String::new()],
            caret: TextPosition::default(),
            anchor: TextPosition::default(),
            preferred_column: 0,
            extra_carets: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            last_kind: EditKind::Other,
            group_depth: 0,
            group_recorded: false,
            batching: false,
            suppress_undo_recording: false,
            version: 0,
            indent: "    ".to_owned(),
            line_comment: "//".to_owned(),
            block_comment: ("/*".to_owned(), "*/".to_owned()),
            close_pairs: true,
            pair_rules: PairRules::default(),
            continues: Continues::default(),
            line_ending: LineEnding::Lf,
            find_error: None,
            folds: Vec::new(),
            last_edit: None,
            line_changes: Default::default(),
            changed_lines: std::collections::VecDeque::new(),
            changes_floor: 0,
            splices: None,
            recent_edit: None,
            dirty_from_line: None,
            dirty_tracker: None,
            pending_edit: None,
            box_from: BoxCorner::default(),
            box_to: BoxCorner::default(),
            box_made: None,
        }
    }
    pub fn from_text(text: &str) -> Self {
        let mut d = Self::new();
        d.set_text_of(text);
        d
    }
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }
    pub fn set_text(&mut self, text: String) {
        self.set_text_of(&text);
    }
    fn set_text_of(&mut self, text: &str) {
        let normalized = if text.contains('\r') {
            let (norm, ending) = normalize_line_endings(text);
            if let Some(e) = ending {
                self.line_ending = e;
            }
            std::borrow::Cow::Owned(norm)
        } else {
            if text.contains('\n') {
                self.line_ending = LineEnding::Lf;
            }
            std::borrow::Cow::Borrowed(text)
        };
        self.lines.clear();
        self.lines
            .extend(normalized.split('\n').map(ToOwned::to_owned));
        self.caret = TextPosition::default();
        self.anchor = TextPosition::default();
        self.preferred_column = 0;
        self.extra_carets.clear();
        self.group_depth = 0;
        self.group_recorded = false;
        self.undo.clear();
        self.redo.clear();
        self.last_kind = EditKind::Other;
        self.find_error = None;
        self.folds.clear();
        self.last_edit = None;
        self.line_changes.clear();
        self.changed_lines.clear();
        self.splices = None;
        self.changes_floor = self.version.wrapping_add(1);
        self.recent_edit = None;
        self.dirty_from_line = None;
        self.dirty_tracker = None;
        self.pending_edit = None;
        self.box_made = None;
        self.version = self.version.wrapping_add(1);
    }
    /// Writes `text` over the whole document as one step that can be undone. The caret stays where it was as far as
    /// the new text goes, with nothing selected.
    pub fn replace(&mut self, text: &str) {
        self.record(EditKind::Other);
        let old_count = self.lines.len();
        let (normalized, ending) = normalize_line_endings(text);
        if let Some(e) = ending {
            self.line_ending = e;
        }
        let mut new_lines = Vec::new();
        if normalized.is_empty() {
            new_lines.push(String::new());
        } else {
            new_lines.extend(normalized.split('\n').map(|s| s.to_owned()));
        }
        let new_count = new_lines.len();
        self.note_mutation(0, old_count, new_count);
        self.record_range(0, old_count, new_count);
        self.lines = new_lines;
        self.folds.clear();
        // What was selected is gone. Kept, a selection would lie over other text, up to all of it, and the next letter
        // typed would take its place.
        self.caret = self.clamp(self.caret);
        self.anchor = self.caret;
        self.extra_carets.clear();
        self.last_kind = EditKind::Other;
        self.touch();
    }
    pub fn text_equals(&self, text: &str) -> bool {
        let mut expected_len = self.lines.len().saturating_sub(1);
        for line in &self.lines {
            expected_len += line.len();
        }
        if expected_len != text.len() {
            return false;
        }
        let bytes = text.as_bytes();
        let mut at = 0usize;
        for (i, line) in self.lines.iter().enumerate() {
            let lb = line.as_bytes();
            if &bytes[at..at + lb.len()] != lb {
                return false;
            }
            at += lb.len();
            if i + 1 < self.lines.len() {
                if bytes.get(at) != Some(&b'\n') {
                    return false;
                }
                at += 1;
            }
        }
        true
    }
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }
    pub fn line_at(&self, line: usize) -> &str {
        &self.lines[line]
    }
    pub fn lines(&self) -> &[String] {
        &self.lines
    }
    pub fn copy_lines(&self) -> Vec<String> {
        self.lines.clone()
    }
    pub fn version(&self) -> u64 {
        self.version
    }
    /// The same as long as this document has the same text, and never the same as another document's. What was worked
    /// out from the text can be kept by it.
    pub fn text_key(&self) -> (u64, u64) {
        (self.identity.0, self.version)
    }
    pub fn caret(&self) -> TextPosition {
        self.caret
    }
    pub fn anchor(&self) -> TextPosition {
        self.anchor
    }
    pub fn selection(&self) -> TextSelection {
        TextSelection::new(self.caret, self.anchor)
    }
    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }
    pub fn selection_start(&self) -> TextPosition {
        self.selection().start()
    }
    pub fn selection_end(&self) -> TextPosition {
        self.selection().end()
    }
    pub fn extra_carets(&self) -> &[TextSelection] {
        &self.extra_carets
    }
    pub fn has_extra_carets(&self) -> bool {
        !self.extra_carets.is_empty()
    }
    pub fn caret_count(&self) -> usize {
        self.extra_carets.len() + 1
    }
    pub fn indent(&self) -> &str {
        &self.indent
    }
    pub fn set_indent(&mut self, indent: impl Into<String>) {
        self.indent = indent.into();
    }
    pub fn line_comment(&self) -> &str {
        &self.line_comment
    }
    pub fn set_line_comment(&mut self, c: impl Into<String>) {
        self.line_comment = c.into();
    }
    pub fn block_comment(&self) -> (&str, &str) {
        (&self.block_comment.0, &self.block_comment.1)
    }
    pub fn set_block_comment(&mut self, start: impl Into<String>, end: impl Into<String>) {
        self.block_comment = (start.into(), end.into());
    }
    pub fn close_pairs(&self) -> bool {
        self.close_pairs
    }
    pub fn set_close_pairs(&mut self, v: bool) {
        self.close_pairs = v;
    }
    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }
    pub fn set_line_ending(&mut self, e: LineEnding) {
        self.line_ending = e;
    }
    pub fn find_error(&self) -> Option<&str> {
        self.find_error.as_deref()
    }
    /// Identity of the next history step in this document. Stable across undo/redo.
    pub fn history_step(&self, redo: bool) -> Option<u64> {
        if redo {
            self.redo.last()
        } else {
            self.undo.last()
        }
        .map(|s| s.step_id)
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn folds(&self) -> &[FoldRange] {
        &self.folds
    }
    /// The last individual mutation, independent of a highlighter's dirty range.
    pub fn recent_edit(&self) -> Option<EditRange> {
        self.recent_edit
    }
    pub fn last_edit(&self) -> Option<EditRange> {
        self.last_edit
    }
    pub fn dirty_from_line(&self) -> Option<usize> {
        self.dirty_from_line
    }
    pub fn clear_dirty(&mut self) {
        self.dirty_from_line = None;
        self.dirty_tracker = None; /* keep last_edit for consumers if needed */
    }
    pub fn byte_len(&self) -> usize {
        let sum: usize = self.lines.iter().map(String::len).sum();
        sum + self.lines.len().saturating_sub(1)
    }
    pub fn offset_of(&self, pos: TextPosition) -> usize {
        let pos = self.clamp(pos);
        let mut total = 0usize;
        for line in 0..pos.line {
            total += self.lines[line].len() + 1;
        }
        total + pos.column
    }
    pub fn position_of(&self, byte_offset: usize) -> TextPosition {
        let mut remaining = byte_offset;
        for (idx, line) in self.lines.iter().enumerate() {
            if remaining <= line.len() {
                return self.clamp(TextPosition::new(idx, remaining));
            }
            if idx + 1 < self.lines.len() {
                remaining -= line.len() + 1;
            } else {
                return TextPosition::new(idx, line.len());
            }
        }
        self.end_position()
    }
    pub fn selections(&self) -> Vec<TextSelection> {
        let mut v = self.extra_carets.clone();
        v.push(TextSelection::new(self.caret, self.anchor));
        v
    }
    pub fn set_caret(&mut self, caret: TextPosition, anchor: TextPosition) {
        let saved_extras = if self.batching {
            Vec::new()
        } else {
            self.extra_carets.clone()
        };
        self.move_to(caret, false);
        self.anchor = self.snap_grapheme(anchor, anchor > self.caret);
        if !self.batching {
            self.extra_carets = saved_extras;
        }
    }
    pub fn set_extra_carets(&mut self, selections: impl IntoIterator<Item = TextSelection>) {
        self.extra_carets.clear();
        for s in selections {
            let (c, a) = self.snap_selection(s.caret, s.anchor);
            self.extra_carets.push(TextSelection::new(c, a));
        }
    }
    pub fn apply_text_edit(&mut self, edit: &TextEdit) {
        if edit.end < edit.start
            || self.clamp(edit.start) != edit.start
            || self.clamp(edit.end) != edit.end
        {
            return;
        }
        self.record(EditKind::Other);
        let start = self.clamp(edit.start);
        let end = self.clamp(edit.end);
        self.delete_raw(start, end);
        let new_end = self.insert_raw(start, &edit.text);
        let snapped = self.snap_grapheme(new_end, true);
        self.caret = snapped;
        self.anchor = snapped;
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.touch();
    }
    pub fn can_apply_edits(&self, edits: &[TextEdit]) -> bool {
        self.prepare_edits(edits).is_some()
    }
    pub fn apply_edits(&mut self, edits: &[TextEdit]) -> bool {
        if edits.is_empty() {
            return true;
        }
        let Some(prepared) = self.prepare_edits(edits) else {
            return false;
        };
        // Sorted edit endpoints share a single line index, even for a file-wide replace.
        let mut starts = Vec::new();
        if prepared.len() > 1 || !self.extra_carets.is_empty() {
            let mut n = 0;
            for line in &self.lines {
                starts.push(n);
                n += line.len() + 1;
            }
        }
        let offset = |p: TextPosition| {
            if starts.is_empty() {
                self.offset_of(p)
            } else {
                starts[p.line] + p.column
            }
        };
        let mut extras: Vec<_> = self
            .extra_carets
            .iter()
            .map(|s| (offset(s.caret), offset(s.anchor)))
            .collect();
        let mut caret_off = offset(self.caret);
        let mut anchor_off = offset(self.anchor);
        for edit in prepared.iter().rev() {
            let start = offset(edit.start);
            let end = offset(edit.end);
            let len = edit.text.len();
            let mut old = None;
            let mut map = |at: usize| {
                if at >= end {
                    (at + len - (end - start), false)
                } else if at > start {
                    let old = old.get_or_insert_with(|| self.text_between(edit.start, edit.end));
                    let (at, gone) = map_inside(old, &edit.text, at - start);
                    (start + at, gone)
                } else {
                    (at, false)
                }
            };
            for (c, a) in std::iter::once((&mut caret_off, &mut anchor_off))
                .chain(extras.iter_mut().map(|(c, a)| (c, a)))
            {
                let selecting = c != a;
                let (caret, caret_gone) = map(*c);
                let (anchor, anchor_gone) = map(*a);
                *c = caret;
                // A selection that begins or ends in text that is gone would grow over what is new, up to all of it.
                *a = if selecting && (caret_gone || anchor_gone) {
                    caret
                } else {
                    anchor
                };
            }
        }
        self.record(EditKind::Other);
        for edit in prepared.iter().rev() {
            self.delete_raw(edit.start, edit.end);
            let _ = self.insert_raw(edit.start, &edit.text);
        }
        self.extra_carets = extras
            .into_iter()
            .map(|(c, a)| {
                let (c, a) = self.snap_selection(self.position_of(c), self.position_of(a));
                TextSelection::new(c, a)
            })
            .collect();
        let new_caret = self.position_of(caret_off);
        let new_anchor = self.position_of(anchor_off);
        (self.caret, self.anchor) = self.snap_selection(new_caret, new_anchor);
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.touch();
        true
    }
    fn prepare_edits(&self, edits: &[TextEdit]) -> Option<Vec<TextEdit>> {
        let mut sorted: Vec<TextEdit> = edits
            .iter()
            .map(|e| {
                let (text, _) = normalize_line_endings(&e.text);
                TextEdit {
                    start: e.start,
                    end: e.end,
                    text,
                }
            })
            .collect();
        sorted.sort_by(|a, b| a.start.cmp(&b.start).then(a.end.cmp(&b.end)));
        for (i, edit) in sorted.iter().enumerate() {
            if self.clamp(edit.start) != edit.start
                || self.clamp(edit.end) != edit.end
                || edit.end < edit.start
            {
                return None;
            }
            if i > 0 {
                let prev = &sorted[i - 1];
                if prev.end > edit.start || (prev.start == edit.start && prev.end == edit.end) {
                    return None;
                }
            }
        }
        Some(sorted)
    }

    fn touch(&mut self) {
        (self.caret, self.anchor) = self.snap_selection(self.caret, self.anchor);
        if self.batching {
            return;
        }
        for i in 0..self.extra_carets.len() {
            let s = self.extra_carets[i];
            let (c, a) = self.snap_selection(s.caret, s.anchor);
            self.extra_carets[i] = TextSelection::new(c, a);
        }
        self.version = self.version.wrapping_add(1);
        if let Some((min_start, min_tail, initial_lines)) = self.pending_edit.take() {
            let old_end = initial_lines.saturating_sub(1 + min_tail).max(min_start);
            let new_end = self.lines.len().saturating_sub(1 + min_tail).max(min_start);
            self.note_edit(min_start, old_end, new_end);
        }
    }
    /// Ordered (line after which the edit took place, signed line count) since a document
    /// version. None means the text was replaced or the bounded history has expired.
    pub fn line_changes_since(
        &self,
        version: u64,
    ) -> Option<impl Iterator<Item = (usize, isize)> + '_> {
        if version < self.changes_floor || version > self.version {
            return None;
        }
        Some(
            self.line_changes
                .iter()
                .filter(move |(v, _, _)| *v > version && *v <= self.version)
                .map(|&(_, at, delta)| (at, delta)),
        )
    }
    fn record_line_change(&mut self, revision: u64, at: usize, delta: isize) {
        if delta == 0 {
            return;
        }
        if self.line_changes.len() == 256
            && let Some((expired, _, _)) = self.line_changes.pop_front()
        {
            self.changes_floor = expired;
        }
        self.line_changes.push_back((revision, at, delta));
    }
    /// The first line that changed since `version` and how many lines at the end did not. `None` when the record
    /// does not go back that far.
    fn changed_since(&self, version: u64) -> Option<(usize, usize)> {
        let steps = usize::try_from(self.version.checked_sub(version)?).ok()?;
        let from = self.changed_lines.len().checked_sub(steps)?;
        let mut range = (usize::MAX, usize::MAX);
        for (step, &(of, start, after)) in self.changed_lines.range(from..).enumerate() {
            if of != version + step as u64 + 1 {
                return None;
            }
            range = (range.0.min(start), range.1.min(after));
        }
        Some(range)
    }
    /// The lines that are not as they were at `version`, when there were `line_count`. `None` when the record does
    /// not go back that far.
    pub fn lines_changed_since(&self, version: u64, line_count: usize) -> Option<EditRange> {
        let (start_line, after) = self.changed_since(version)?;
        if start_line == usize::MAX {
            return Some(EditRange::default());
        }
        let last = |lines: usize| {
            lines
                .checked_sub(after + 1)
                .filter(|&last| last >= start_line)
        };
        Some(EditRange {
            start_line,
            old_end_line: last(line_count)?,
            new_end_line: last(self.lines.len())?,
        })
    }
    /// What this text is now, to ask later what changed since.
    pub fn stamp(&self) -> TextStamp {
        TextStamp { document: self.identity.0, version: self.version, lines: self.lines.len() }
    }
    /// The first line that changed since `stamp`, how many lines there were in its place, and those that are there
    /// now. `None` for the stamp of another document, and when the record doesn't go back that far.
    pub fn lines_since(&self, stamp: TextStamp) -> Option<(usize, usize, &[String])> {
        if stamp.document != self.identity.0 {
            return None;
        }
        if stamp.version == self.version {
            return Some((0, 0, &[]));
        }
        let edit = self.lines_changed_since(stamp.version, stamp.lines)?;
        let now = self.lines.get(edit.start_line..=edit.new_end_line)?;
        Some((edit.start_line, edit.old_end_line - edit.start_line + 1, now))
    }
    /// Makes this text the one of `other`, of which it was a copy at `version`. Carets, selections and folds stay
    /// with the text they were at. Nothing is kept to undo it. `other` has the history.
    pub fn follow(&mut self, other: &Self, version: u64) {
        let most = self.lines.len().min(other.lines.len());
        let known = other
            .changed_since(version)
            .filter(|&(start, after)| start < most && after < most - start);
        let (start, after) = known.unwrap_or_else(|| {
            let same = |(a, b): &(&String, &String)| a == b;
            let start = self.lines.iter().zip(&other.lines).take_while(same).count();
            let start = start.min(most - 1);
            let ends = self.lines.iter().rev().zip(other.lines.iter().rev());
            (start, ends.take(most - 1 - start).take_while(same).count())
        });
        let old_last = self.lines.len() - 1 - after;
        let new_last = other.lines.len() - 1 - after;
        // Only what differs between the first and the last changed line, so a caret beside it stays.
        let (old, new) = (&self.lines[start], &other.lines[start]);
        let letters = old.char_indices().zip(new.chars());
        let from = letters
            .take_while(|((_, a), b)| a == b)
            .last()
            .map_or(0, |((at, a), _)| at + a.len_utf8());
        let (old, new) = (&self.lines[old_last], &other.lines[new_last]);
        let old_room = old.len() - if old_last == start { from } else { 0 };
        let new_room = new.len() - if new_last == start { from } else { 0 };
        let mut same = 0;
        for (a, b) in old.chars().rev().zip(new.chars().rev()) {
            let next = same + a.len_utf8();
            if a != b || next > old_room.min(new_room) {
                break;
            }
            same = next;
        }
        let begin = TextPosition::new(start, from);
        let edit = TextEdit {
            start: begin,
            end: TextPosition::new(old_last, old.len() - same),
            text: other.text_between(begin, TextPosition::new(new_last, new.len() - same)),
        };
        if (edit.start != edit.end || !edit.text.is_empty())
            && !self.apply_edits(std::slice::from_ref(&edit))
        {
            // The change begins or ends inside a letter of several signs: whole lines have no such places.
            let whole = TextEdit {
                start: TextPosition::new(start, 0),
                end: TextPosition::new(old_last, self.lines[old_last].len()),
                text: other.text_between(
                    TextPosition::new(start, 0),
                    TextPosition::new(new_last, other.lines[new_last].len()),
                ),
            };
            self.apply_edits(std::slice::from_ref(&whole));
        }
        self.undo.clear();
        self.redo.clear();
    }
    /// Exchanges what belongs to a view of the text and not to the text: carets, selections and folds. For two
    /// documents with the same text.
    pub fn swap_view(&mut self, other: &mut Self) {
        use std::mem::swap;
        swap(&mut self.caret, &mut other.caret);
        swap(&mut self.anchor, &mut other.anchor);
        swap(&mut self.preferred_column, &mut other.preferred_column);
        swap(&mut self.extra_carets, &mut other.extra_carets);
        swap(&mut self.folds, &mut other.folds);
        for document in [self, other] {
            document.box_made = None;
            document.last_kind = EditKind::Other;
            (document.caret, document.anchor) =
                document.snap_selection(document.caret, document.anchor);
        }
    }
    /// Start a bounded, text-free record of insertions and deletions for a
    /// consumer borrowing this document mutably. No storage until requested.
    pub fn begin_splice_tracking(&mut self) {
        let (version, changes) = self.splices.get_or_insert_with(Default::default);
        *version = self.version;
        changes.clear();
    }
    /// Returns None for a history restore, bulk line rewrite, expired record,
    /// or a different observation point. Callers can fall back to line diffs.
    pub fn splices_since(&self, version: u64) -> Option<&[TextSplice]> {
        let (base, changes) = self.splices.as_ref()?;
        (*base == version).then_some(changes)
    }
    fn note_splice(&mut self, start: TextPosition, old_end: TextPosition, new_end: TextPosition) {
        if let Some((_, changes)) = &mut self.splices {
            if changes.len() < 256 {
                changes.push(TextSplice {
                    start,
                    old_end,
                    new_end,
                });
            } else {
                self.splices = None;
            }
        }
        self.note_lines(
            start.line,
            old_end.line - start.line + 1,
            new_end.line - start.line + 1,
        );
    }
    fn note_mutation(&mut self, start_line: usize, old_count: usize, new_count: usize) {
        self.splices = None;
        self.note_lines(start_line, old_count, new_count);
    }
    fn note_lines(&mut self, start_line: usize, old_count: usize, new_count: usize) {
        self.record_line_change(
            self.version.wrapping_add(1),
            (start_line + old_count.min(new_count)).saturating_sub(1),
            new_count as isize - old_count as isize,
        );
        let cur_len = self.lines.len();
        let (first, tail) = with_a_line(start_line, old_count, new_count, cur_len);
        self.pending_edit = Some(match self.pending_edit {
            Some((ms, mt, init)) => (ms.min(first), mt.min(tail), init),
            None => (first, tail, cur_len),
        });
    }
    fn note_edit(&mut self, start_line: usize, old_end_line: usize, new_end_line: usize) {
        let e = EditRange {
            start_line,
            old_end_line,
            new_end_line,
        };
        self.recent_edit = Some(e);
        if self.changed_lines.len() == 256 {
            self.changed_lines.pop_front();
        }
        let after = self.lines.len().saturating_sub(1 + new_end_line);
        self.changed_lines
            .push_back((self.version, start_line, after));
        let delta = new_end_line as isize - old_end_line as isize;
        if delta != 0 {
            self.folds.retain_mut(|f| {
                if f.start_line > start_line && f.start_line < old_end_line {
                    return false;
                }
                if f.start_line >= old_end_line {
                    f.start_line = f.start_line.saturating_add_signed(delta);
                }
                if f.end_line >= old_end_line {
                    f.end_line = f.end_line.saturating_add_signed(delta);
                } else if f.end_line > start_line {
                    f.end_line = new_end_line;
                }
                f.start_line < f.end_line && f.end_line < self.lines.len()
            });
        }
        if self.dirty_from_line.is_none() {
            self.last_edit = Some(e);
            self.dirty_tracker = Some((
                start_line,
                self.lines.len().saturating_sub(1 + new_end_line),
                old_end_line + 1 + self.lines.len().saturating_sub(1 + new_end_line),
            ));
        } else {
            let prev = self.last_edit.unwrap_or(e);
            let (ms, mt, init) = match self.dirty_tracker {
                Some((ms, mt, init)) => {
                    let cur_tail = self.lines.len().saturating_sub(1 + new_end_line);
                    (ms.min(start_line), mt.min(cur_tail), init)
                }
                None => (
                    prev.start_line.min(start_line),
                    self.lines.len().saturating_sub(1 + new_end_line),
                    prev.old_end_line.max(old_end_line) + 1,
                ),
            };
            self.dirty_tracker = Some((ms, mt, init));
            self.last_edit = Some(EditRange {
                start_line: ms,
                old_end_line: init.saturating_sub(1 + mt).max(ms),
                new_end_line: self.lines.len().saturating_sub(1 + mt).max(ms),
            });
        }
        self.dirty_from_line = Some(match self.dirty_from_line {
            Some(d) => d.min(start_line),
            None => start_line,
        });
    }
    fn end_position(&self) -> TextPosition {
        let last = self.lines.len() - 1;
        TextPosition::new(last, self.lines[last].len())
    }

    pub fn clamp(&self, p: TextPosition) -> TextPosition {
        let line = p.line.min(self.lines.len() - 1);
        let col = clamp_to_char_boundary(&self.lines[line], p.column.min(self.lines[line].len()));
        TextPosition::new(line, col)
    }
    fn snap_grapheme(&self, p: TextPosition, forward: bool) -> TextPosition {
        // A selection endpoint may fall inside a UTF-8 scalar. Preserve its
        // direction before snapping the enclosing grapheme.
        let line = &self.lines[p.line.min(self.lines.len() - 1)];
        let mut p = TextPosition::new(p.line.min(self.lines.len() - 1), p.column.min(line.len()));
        if forward {
            while !line.is_char_boundary(p.column) {
                p.column += 1;
            }
        } else {
            p.column = clamp_to_char_boundary(line, p.column);
        }
        if p.column == 0 || p.column >= line.len() || line.is_ascii() {
            return p;
        }
        if is_grapheme_boundary(line, p.column) {
            return p;
        }
        let mut prev = 0usize;
        for (idx, _) in line.grapheme_indices(true) {
            if idx == p.column {
                return p;
            }
            if idx > p.column {
                return TextPosition::new(p.line, if forward { idx } else { prev });
            }
            prev = idx;
        }
        TextPosition::new(p.line, if forward { line.len() } else { prev })
    }
    fn snap_selection(
        &self,
        caret: TextPosition,
        anchor: TextPosition,
    ) -> (TextPosition, TextPosition) {
        (
            self.snap_grapheme(caret, caret > anchor),
            self.snap_grapheme(anchor, anchor > caret),
        )
    }
    pub fn grapheme_column(&self, p: TextPosition) -> usize {
        let p = self.snap_grapheme(p, false);
        let line = &self.lines[p.line];
        if line.is_ascii() {
            return p.column;
        }
        line[..p.column].graphemes(true).count()
    }
    fn offset_of_grapheme_column(&self, line: usize, column: usize) -> usize {
        let s = &self.lines[line];
        if s.is_ascii() {
            return s.len().min(column);
        }
        for (count, (idx, _)) in s.grapheme_indices(true).enumerate() {
            if count == column {
                return idx;
            }
        }
        s.len()
    }
    pub fn adjacent(&self, pos: TextPosition, dir: i32) -> TextPosition {
        self.step(self.snap_grapheme(pos, false), dir)
    }
    pub fn word_boundary(&self, pos: TextPosition, dir: i32) -> TextPosition {
        self.word_from(pos, dir)
    }
    fn step(&self, origin: TextPosition, direction: i32) -> TextPosition {
        if direction < 0 {
            if origin.column > 0 {
                return TextPosition::new(
                    origin.line,
                    prev_grapheme_boundary(&self.lines[origin.line], origin.column),
                );
            }
            if origin.line > 0 {
                return TextPosition::new(origin.line - 1, self.lines[origin.line - 1].len());
            }
            return origin;
        }
        let line = &self.lines[origin.line];
        if origin.column < line.len() {
            return TextPosition::new(origin.line, next_grapheme_boundary(line, origin.column));
        }
        if origin.line + 1 < self.lines.len() {
            return TextPosition::new(origin.line + 1, 0);
        }
        origin
    }
    fn word_from(&self, from: TextPosition, direction: i32) -> TextPosition {
        let from = self.snap_grapheme(from, false);
        if direction < 0 && from.column == 0 {
            return self.step(from, -1);
        }
        let line = &self.lines[from.line];
        if direction > 0 && from.column == line.len() {
            return self.step(from, 1);
        }
        let mut col = from.column;
        if direction < 0 {
            while col > 0 {
                let p = prev_grapheme_boundary(line, col);
                if word_part_at(line, p) != WordPart::Space {
                    break;
                }
                col = p;
            }
            if col > 0 {
                let p = prev_grapheme_boundary(line, col);
                let part = word_part_at(line, p);
                col = p;
                while part != WordPart::Symbol && col > 0 {
                    let p2 = prev_grapheme_boundary(line, col);
                    if word_part_at(line, p2) != part {
                        break;
                    }
                    col = p2;
                }
            }
        } else {
            if col < line.len() {
                let part = word_part_at(line, col);
                if part != WordPart::Space {
                    col = next_grapheme_boundary(line, col);
                    while part != WordPart::Symbol && col < line.len() {
                        if word_part_at(line, col) != part {
                            break;
                        }
                        col = next_grapheme_boundary(line, col);
                    }
                }
            }
            while col < line.len() && word_part_at(line, col) == WordPart::Space {
                col = next_grapheme_boundary(line, col);
            }
        }
        TextPosition::new(from.line, col)
    }
    /// Where [`word_from`](Self::word_from) leads, or the nearest beginning of a part of a name before that, as in
    /// `oneTwo`, `HTTPServer` or `one_two`.
    fn word_part_from(&self, from: TextPosition, direction: i32) -> TextPosition {
        let from = self.snap_grapheme(from, false);
        let to = self.word_from(from, direction);
        if to.line != from.line {
            return to;
        }
        let line = &self.lines[from.line];
        let (low, high) = (from.column.min(to.column), from.column.max(to.column));
        let mut parts = line[low..high].char_indices().map(|(at, _)| low + at).filter(|at| *at > low && begins_part(line, *at));
        let stop = if direction < 0 { parts.next_back() } else { parts.next() };
        TextPosition::new(from.line, stop.unwrap_or(to.column))
    }
    fn run_at(&self, at: TextPosition) -> (usize, usize) {
        let at = self.snap_grapheme(at, false);
        let line = &self.lines[at.line];
        if line.is_empty() {
            return (0, 0);
        }
        let mut start = if at.column >= line.len() {
            prev_grapheme_boundary(line, line.len())
        } else {
            at.column
        };
        let mut end = next_grapheme_boundary(line, start);
        let part = word_part_at(line, start);
        if part == WordPart::Symbol {
            return (start, end);
        }
        while start > 0 {
            let p = prev_grapheme_boundary(line, start);
            if word_part_at(line, p) != part {
                break;
            }
            start = p;
        }
        while end < line.len() {
            if word_part_at(line, end) != part {
                break;
            }
            end = next_grapheme_boundary(line, end);
        }
        (start, end)
    }

    pub fn move_to(&mut self, position: TextPosition, selecting: bool) {
        if !self.batching {
            self.extra_carets.clear();
        }
        self.caret = self.snap_grapheme(position, false);
        if !selecting {
            self.anchor = self.caret;
        }
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
    }
    pub fn select(&mut self, from: TextPosition, to: TextPosition) {
        if !self.batching {
            self.extra_carets.clear();
        }
        (self.caret, self.anchor) = self.snap_selection(to, from);
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
    }
    pub fn select_all(&mut self) {
        let end = self.end_position();
        self.select(TextPosition::default(), end);
    }
    pub fn collapse_carets(&mut self) {
        self.extra_carets.clear();
    }

    pub fn move_horizontally(&mut self, direction: i32, selecting: bool) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.move_at_every(|d| d.move_horizontally(direction, selecting));
            return;
        }
        if !selecting && self.has_selection() {
            let target = if direction < 0 {
                self.selection_start()
            } else {
                self.selection_end()
            };
            self.move_to(target, false);
            return;
        }
        let next = self.step(self.caret, direction);
        self.move_to(next, selecting);
    }
    pub fn move_vertically(&mut self, by: i32, selecting: bool) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.move_at_every(|d| d.move_vertically(by, selecting));
            return;
        }
        if !self.batching {
            self.extra_carets.clear();
        }
        let keep = self.preferred_column;
        let line_i = self.caret.line as i64 + by as i64;
        let to = if line_i < 0 {
            TextPosition::default()
        } else if (line_i as usize) >= self.lines.len() {
            self.end_position()
        } else {
            let line = line_i as usize;
            TextPosition::new(line, self.offset_of_grapheme_column(line, keep))
        };
        self.caret = to;
        if !selecting {
            self.anchor = self.caret;
        }
        self.preferred_column = if line_i < 0 || (line_i as usize) >= self.lines.len() {
            self.grapheme_column(self.caret)
        } else {
            keep
        };
        self.last_kind = EditKind::Other;
    }
    pub fn move_word(&mut self, direction: i32, selecting: bool) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.move_at_every(|d| d.move_word(direction, selecting));
            return;
        }
        let next = self.word_from(self.caret, direction);
        self.move_to(next, selecting);
    }
    /// As [`move_word`](Self::move_word), with a stop at each part of a name.
    pub fn move_word_part(&mut self, direction: i32, selecting: bool) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.move_at_every(|d| d.move_word_part(direction, selecting));
            return;
        }
        let next = self.word_part_from(self.caret, direction);
        self.move_to(next, selecting);
    }
    /// The end of the word after `from`, where macOS stops. [`Self::move_word`] stops where the next begins.
    fn word_end_from(&self, from: TextPosition) -> TextPosition {
        let from = self.snap_grapheme(from, false);
        let line = &self.lines[from.line];
        let blank = line[from.column..].len() - line[from.column..].trim_start().len();
        let word = TextPosition::new(from.line, from.column + blank);
        if word.column == line.len() {
            return if blank > 0 { word } else { self.step(from, 1) };
        }
        let next = self.word_from(word, 1);
        let end = if next.line == from.line {
            next.column
        } else {
            line.len()
        };
        let end = word.column + line[word.column..end].trim_end().len();
        TextPosition::new(from.line, end)
    }
    /// To the end of the word after every caret.
    pub fn move_word_end(&mut self, selecting: bool) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.move_at_every(|d| d.move_word_end(selecting));
            return;
        }
        let end = self.word_end_from(self.caret);
        self.move_to(end, selecting);
    }
    pub fn move_home(&mut self, selecting: bool) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.move_at_every(|d| d.move_home(selecting));
            return;
        }
        let line = &self.lines[self.caret.line];
        let first = leading_whitespace_len(line);
        let col = if self.caret.column == first { 0 } else { first };
        self.move_to(TextPosition::new(self.caret.line, col), selecting);
    }
    pub fn move_end(&mut self, selecting: bool) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.move_at_every(|d| d.move_end(selecting));
            return;
        }
        let col = self.lines[self.caret.line].len();
        self.move_to(TextPosition::new(self.caret.line, col), selecting);
    }
    pub fn move_to_start(&mut self, selecting: bool) {
        self.move_to(TextPosition::default(), selecting);
    }
    pub fn move_to_end(&mut self, selecting: bool) {
        let end = self.end_position();
        self.move_to(end, selecting);
    }

    pub fn select_word_at(&mut self, at: TextPosition) {
        let at = self.snap_grapheme(at, false);
        let (s, e) = self.run_at(at);
        self.select(TextPosition::new(at.line, s), TextPosition::new(at.line, e));
    }
    pub fn select_words_to(&mut self, from: TextPosition, to: TextPosition, at: TextPosition) {
        let at = self.snap_grapheme(at, false);
        let (s, e) = self.run_at(at);
        let ws = TextPosition::new(at.line, s);
        let we = TextPosition::new(at.line, e);
        if at < from {
            self.select(to, ws);
        } else if we > to {
            self.select(from, we);
        } else {
            self.select(from, to);
        }
    }
    pub fn word_at(&self, at: TextPosition) -> (usize, usize) {
        let at = self.snap_grapheme(at, false);
        let line = &self.lines[at.line];
        let mut s = at.column;
        let mut e = at.column;
        while s > 0 {
            let p = prev_grapheme_boundary(line, s);
            if word_part_at(line, p) != WordPart::Word {
                break;
            }
            s = p;
        }
        while e < line.len() {
            if word_part_at(line, e) != WordPart::Word {
                break;
            }
            e = next_grapheme_boundary(line, e);
        }
        (s, e)
    }
    pub fn word_before_caret(&self) -> &str {
        let line = &self.lines[self.caret.line];
        let mut s = self.caret.column;
        while s > 0 {
            let p = prev_grapheme_boundary(line, s);
            if word_part_at(line, p) != WordPart::Word {
                break;
            }
            s = p;
        }
        &line[s..self.caret.column]
    }

    // --- undo/record ---
    /// Group consecutive changes into one reversible action, including nested groups.
    /// Empty groups leave redo history untouched.
    pub fn begin_undo_group(&mut self) {
        if self.group_depth == 0 {
            self.last_kind = EditKind::Other;
            self.group_recorded = false;
        }
        self.group_depth += 1;
    }
    /// Like [`begin_undo_group`](Self::begin_undo_group), but the changes belong to the step that was made last, as the
    /// next part of a drag that writes a value again and again. A new step where there is none, or right after an undo.
    pub fn continue_undo_group(&mut self) {
        self.begin_undo_group();
        self.group_recorded |= !self.undo.is_empty() && self.redo.is_empty();
    }
    pub fn end_undo_group(&mut self) {
        self.group_depth = self.group_depth.saturating_sub(1);
        if self.group_depth == 0 {
            self.group_recorded = false;
            self.last_kind = EditKind::Other;
        }
    }
    /// Begins a step of undo, unless the change belongs to the last one. Returns whether it did.
    fn record(&mut self, kind: EditKind) -> bool {
        if self.batching || self.group_recorded {
            return false;
        }
        if kind != EditKind::Other && kind == self.last_kind && !self.undo.is_empty() {
            return false;
        }
        self.group_recorded = self.group_depth > 0;
        self.undo.push(Snapshot {
            step_id: self.version,
            deltas: Vec::new(),
            caret: self.caret,
            anchor: self.anchor,
            extra_carets: self.extra_carets.clone(),
        });
        if self.undo.len() > MAX_UNDO {
            let drop = self.undo.len() - MAX_UNDO;
            self.undo.drain(0..drop);
        }
        self.redo.clear();
        self.last_kind = kind;
        true
    }

    fn record_single_line(&mut self, line: usize) {
        if self.suppress_undo_recording {
            return;
        }
        let Some(top) = self.undo.last_mut() else {
            return;
        };
        if let Some(last) = top.deltas.last() {
            if last.start_line == line && last.new_count == 1 && last.old_lines.len() == 1 {
                return;
            }
        }
        top.deltas.push(LineDelta {
            start_line: line,
            new_count: 1,
            old_lines: vec![self.lines[line].clone()],
        });
    }

    fn record_range(&mut self, start_line: usize, old_count: usize, new_count: usize) {
        if self.suppress_undo_recording {
            return;
        }
        let Some(top) = self.undo.last_mut() else {
            return;
        };
        let old_lines = if old_count == 0 {
            Vec::new()
        } else {
            self.lines[start_line..start_line + old_count].to_vec()
        };
        top.deltas.push(LineDelta {
            start_line,
            new_count,
            old_lines,
        });
    }

    fn apply_deltas_reverse(
        lines: &mut Vec<String>,
        deltas: &[LineDelta],
        mut inverse: Option<&mut Vec<LineDelta>>,
    ) -> (EditRange, usize) {
        if deltas.is_empty() {
            let end = lines.len().saturating_sub(1);
            let all = EditRange {
                start_line: 0,
                old_end_line: end,
                new_end_line: end,
            };
            return (all, end);
        }
        let initial_len = lines.len();
        let mut min_start = usize::MAX;
        let mut min_tail = usize::MAX;
        // The same without the line beside whole lines that come or go.
        let mut bare_start = usize::MAX;
        let mut bare_tail = usize::MAX;

        for delta in deltas.iter().rev() {
            let start = delta.start_line;
            let new_count = delta.new_count;
            let old_lines = &delta.old_lines;

            let cur_len = lines.len();
            let (first, tail) = with_a_line(start, new_count, old_lines.len(), cur_len);
            min_start = min_start.min(first);
            min_tail = min_tail.min(tail);
            bare_start = bare_start.min(start);
            bare_tail = bare_tail.min(cur_len.saturating_sub(start + new_count));

            if let Some(inv) = inverse.as_deref_mut() {
                let current = if new_count == 0 {
                    Vec::new()
                } else {
                    lines[start..start + new_count].to_vec()
                };
                inv.push(LineDelta {
                    start_line: start,
                    new_count: old_lines.len(),
                    old_lines: current,
                });
            }

            if new_count == old_lines.len() {
                for (k, line) in old_lines.iter().enumerate() {
                    lines[start + k] = line.clone();
                }
            } else if new_count == 1 && old_lines.is_empty() {
                lines.remove(start);
            } else if new_count == 0 && old_lines.len() == 1 {
                lines.insert(start, old_lines[0].clone());
            } else {
                lines.splice(start..start + new_count, old_lines.iter().cloned());
            }
        }

        let old_end = initial_len.saturating_sub(1 + min_tail).max(min_start);
        let new_end = lines.len().saturating_sub(1 + min_tail).max(min_start);
        let range = EditRange {
            start_line: min_start,
            old_end_line: old_end,
            new_end_line: new_end,
        };
        let after = initial_len.min(lines.len()).saturating_sub(bare_tail).max(bare_start);
        (range, after.saturating_sub(1))
    }

    pub fn undo(&mut self) {
        self.group_recorded = false;
        let Some(step) = self.undo.pop() else {
            return;
        };
        let mut inverse_deltas = Vec::with_capacity(step.deltas.len());
        let (range, after) =
            Self::apply_deltas_reverse(&mut self.lines, &step.deltas, Some(&mut inverse_deltas));
        let redo = Snapshot {
            step_id: step.step_id,
            deltas: inverse_deltas,
            caret: self.caret,
            anchor: self.anchor,
            extra_carets: std::mem::take(&mut self.extra_carets),
        };
        (self.caret, self.anchor) = self.snap_selection(step.caret, step.anchor);
        self.extra_carets = step
            .extra_carets
            .into_iter()
            .map(|s| {
                let (c, a) = self.snap_selection(s.caret, s.anchor);
                TextSelection::new(c, a)
            })
            .collect();
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.redo.push(redo);
        self.pending_edit = None;
        self.version = self.version.wrapping_add(1);
        self.splices = None;
        self.record_line_change(
            self.version,
            after,
            range.new_end_line as isize - range.old_end_line as isize,
        );
        self.note_edit(range.start_line, range.old_end_line, range.new_end_line);
    }
    pub fn redo(&mut self) {
        self.group_recorded = false;
        let Some(step) = self.redo.pop() else {
            return;
        };
        let mut inverse_deltas = Vec::with_capacity(step.deltas.len());
        let (range, after) =
            Self::apply_deltas_reverse(&mut self.lines, &step.deltas, Some(&mut inverse_deltas));
        let undo = Snapshot {
            step_id: step.step_id,
            deltas: inverse_deltas,
            caret: self.caret,
            anchor: self.anchor,
            extra_carets: std::mem::take(&mut self.extra_carets),
        };
        (self.caret, self.anchor) = self.snap_selection(step.caret, step.anchor);
        self.extra_carets = step
            .extra_carets
            .into_iter()
            .map(|s| {
                let (c, a) = self.snap_selection(s.caret, s.anchor);
                TextSelection::new(c, a)
            })
            .collect();
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.undo.push(undo);
        self.pending_edit = None;
        self.version = self.version.wrapping_add(1);
        self.splices = None;
        self.record_line_change(
            self.version,
            after,
            range.new_end_line as isize - range.old_end_line as isize,
        );
        self.note_edit(range.start_line, range.old_end_line, range.new_end_line);
    }

    fn delete_selection_raw(&mut self) -> bool {
        if !self.has_selection() {
            return false;
        }
        let start = self.selection_start();
        let end = self.selection_end();
        self.delete_raw(start, end);
        self.caret = start;
        self.anchor = start;
        true
    }
    fn delete_raw(&mut self, start: TextPosition, end: TextPosition) {
        if start == end {
            return;
        }
        let (mut start, mut end) = (self.clamp(start), self.clamp(end));
        if start > end {
            std::mem::swap(&mut start, &mut end);
        }
        if start.line == end.line {
            self.note_splice(start, end, start);
            self.record_single_line(start.line);
            self.lines[start.line].replace_range(start.column..end.column, "");
        } else {
            let old_count = end.line - start.line + 1;
            self.note_splice(start, end, start);
            self.record_range(start.line, old_count, 1);
            let tail = self.lines[end.line][end.column..].to_owned();
            self.lines[start.line].replace_range(start.column.., &tail);
            self.lines.drain((start.line + 1)..=end.line);
        }
    }
    fn insert_raw(&mut self, at: TextPosition, text: &str) -> TextPosition {
        let at = self.clamp(at);
        let (normalized, _) = normalize_line_endings(text);
        if normalized.is_empty() {
            return at;
        }
        let parts: Vec<&str> = normalized.split('\n').collect();
        if parts.len() == 1 {
            self.note_splice(
                at,
                at,
                TextPosition::new(at.line, at.column + parts[0].len()),
            );
            self.record_single_line(at.line);
            self.lines[at.line].insert_str(at.column, parts[0]);
            return TextPosition::new(at.line, at.column + parts[0].len());
        }
        let new_count = parts.len();
        self.note_splice(
            at,
            at,
            TextPosition::new(at.line + new_count - 1, parts[new_count - 1].len()),
        );
        self.record_range(at.line, 1, new_count);
        let tail = self.lines[at.line][at.column..].to_owned();
        self.lines[at.line].replace_range(at.column.., parts[0]);
        let mut added = Vec::with_capacity(new_count - 1);
        for (i, part) in parts.iter().enumerate().skip(1) {
            let mut s = (*part).to_owned();
            if i == parts.len() - 1 {
                s.push_str(&tail);
            }
            added.push(s);
        }
        self.lines.splice(at.line + 1..at.line + 1, added);
        let last_line = at.line + parts.len() - 1;
        let last_col = parts.last().unwrap().len();
        TextPosition::new(last_line, last_col)
    }
    fn insert_char_raw(&mut self, at: TextPosition, ch: char) -> TextPosition {
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        self.insert_raw(at, s)
    }

    pub fn insert(&mut self, text: &str) {
        if self.insert_at_every_caret(text) {
            return;
        }
        self.record(EditKind::Other);
        self.delete_selection_raw();
        let end = self.insert_raw(self.caret, text);
        let end = self.snap_grapheme(end, true);
        self.caret = end;
        self.anchor = end;
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.touch();
    }

    pub fn type_char(&mut self, character: char) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.type_at_every(character);
            return;
        }
        if character == '\n' {
            self.new_line();
            return;
        }
        let line = &self.lines[self.caret.line];
        let next = line[self.caret.column..].chars().next();
        // step over closing pair
        if self.close_pairs && !self.has_selection() {
            if let Some(nc) = next {
                if (matches!(character, ')' | ']' | '}') || self.is_quote(character))
                    && nc == character
                {
                    self.move_to(self.step(self.caret, 1), false);
                    self.last_kind = EditKind::Typing;
                    return;
                }
            }
        }
        // auto-close pairs
        if self.close_pairs {
            let wraps = self.has_selection();
            let quoted = self.is_quote(character);
            let closing = match wraps {
                true => self.wraps_with(character),
                false if quoted => Some(character),
                false => pair_for(character),
            };
            if let Some(closing) = closing {
                let count = match self.quote_typed(character) {
                    _ if wraps || !quoted => 1,
                    typing::Quote::Closed(count) => count,
                    typing::Quote::Alone => 0,
                };
                if wraps || count > 0 && !next.is_some_and(is_word_char) {
                    self.record(EditKind::Other);
                    if wraps {
                        let start = self.selection_start();
                        let end = self.selection_end();
                        let _ = self.insert_char_raw(end, closing);
                        let _ = self.insert_char_raw(start, character);
                        let inner_start =
                            TextPosition::new(start.line, start.column + character.len_utf8());
                        // Only the line of the first sign got longer.
                        let longer = if start.line == end.line { character.len_utf8() } else { 0 };
                        let inner_end = TextPosition::new(end.line, end.column + longer);
                        self.select(inner_start, inner_end);
                    } else {
                        let mut pair = String::from(character);
                        pair.extend(std::iter::repeat_n(closing, count));
                        let _ = self.insert_raw(self.caret, &pair);
                        self.caret = TextPosition::new(
                            self.caret.line,
                            self.caret.column + character.len_utf8(),
                        );
                        self.anchor = self.caret;
                    }
                    self.preferred_column = self.grapheme_column(self.caret);
                    self.last_kind = EditKind::Typing;
                    self.touch();
                    return;
                }
            }
        }
        self.record(EditKind::Typing);
        self.delete_selection_raw();
        let after = self.insert_char_raw(self.caret, character);
        let after = self.snap_grapheme(after, true);
        self.caret = after;
        self.anchor = after;
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Typing;
        if (character == '}' || character == ']' || character == ')')
            && is_only_char_after_whitespace(&self.lines[self.caret.line], character)
        {
            self.outdent_current_line_for_close();
        }
        self.touch();
    }
    fn outdent_current_line_for_close(&mut self) {
        let line_idx = self.caret.line;
        let line = &self.lines[line_idx];
        let indent_len = self.indent.len();
        if indent_len == 0 {
            return;
        }
        let mut take = 0usize;
        while take < indent_len && take < line.len() && line.as_bytes()[take] == b' ' {
            take += 1;
        }
        if take == 0 && line.starts_with('\t') {
            take = 1;
        }
        if take == 0 {
            return;
        }
        self.note_mutation(line_idx, 1, 1);
        self.record_single_line(line_idx);
        self.lines[line_idx].replace_range(0..take, "");
        let new_col = self.caret.column.saturating_sub(take);
        self.caret = TextPosition::new(line_idx, new_col);
        self.anchor = self.caret;
    }

    pub fn new_line(&mut self) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.new_line_at_every();
            return;
        }
        self.record(EditKind::Other);
        self.delete_selection_raw();
        if let Some(how) = self.goes_on() {
            self.go_on(&how);
            return;
        }
        let line = self.lines[self.caret.line].clone();
        let indent_len = leading_whitespace_len(&line).min(self.caret.column);
        let mut indent = line[..indent_len].to_owned();
        if line.is_empty() {
            // Nothing says how far in this line is, so the text above it does.
            let above = self.lines[..self.caret.line]
                .iter()
                .rfind(|above| !above.trim().is_empty());
            if let Some(above) = above {
                indent = above[..leading_whitespace_len(above)].to_owned();
                if above.trim_end().ends_with(['{', '[', '(']) {
                    indent.push_str(&self.indent);
                }
            }
        }
        let before = previous_non_space(&line, self.caret.column);
        let after = line[self.caret.column..].chars().next().unwrap_or('\0');
        let opens = before == '{' || before == '[' || before == '(';
        if opens && (after == '}' || after == ']' || after == ')') {
            let inner = format!("\n{}{}", indent, self.indent);
            let inside_pos = self.insert_raw(self.caret, &inner);
            let closing = format!("\n{}", indent);
            let _ = self.insert_raw(inside_pos, &closing);
            self.caret = self.snap_grapheme(inside_pos, true);
            self.anchor = self.caret;
        } else {
            let mut end_of_spaces = self.caret.column;
            while end_of_spaces < line.len() {
                let ch = line[end_of_spaces..].chars().next().unwrap();
                if !ch.is_whitespace() {
                    break;
                }
                end_of_spaces += ch.len_utf8();
            }
            let trailing = end_of_spaces - self.caret.column;
            let extra = if opens { self.indent.as_str() } else { "" };
            let insertion = format!("\n{}{}", indent, extra);
            let inserted = self.insert_raw(self.caret, &insertion);
            if trailing > 0 {
                let li = inserted.line;
                let col = inserted.column;
                let re = clamp_to_char_boundary(
                    &self.lines[li],
                    (col + trailing).min(self.lines[li].len()),
                );
                if re > col {
                    self.note_mutation(li, 1, 1);
                    self.record_single_line(li);
                    self.lines[li].replace_range(col..re, "");
                }
            }
            self.caret = self.snap_grapheme(inserted, true);
            self.anchor = self.caret;
        }
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.touch();
    }

    /// Whether the caret stands where the text ends in the direction of `to`. A key that deletes does nothing there, and
    /// makes no step to undo either, which would end what can be redone.
    fn has_nothing_to_delete(&self, to: TextPosition) -> bool {
        to == self.caret && !self.has_selection()
    }

    pub fn backspace(&mut self) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.backspace_at_every();
            return;
        }
        if self.has_nothing_to_delete(self.step(self.caret, -1)) {
            return;
        }
        self.record(EditKind::Deleting);
        if !self.delete_selection_raw() {
            let line = self.lines[self.caret.line].clone();
            let column = self.caret.column;
            if column > 0 && column < line.len() {
                let prev_ch = line[..column].chars().last().unwrap();
                let next_ch = line[column..].chars().next().unwrap();
                let closing = if self.is_quote(prev_ch) { Some(prev_ch) } else { pair_for(prev_ch) };
                if let Some(closing) = closing {
                    let prev_start = column - prev_ch.len_utf8();
                    let next_end = column + next_ch.len_utf8();
                    if closing == next_ch {
                        self.delete_raw(
                            TextPosition::new(self.caret.line, prev_start),
                            TextPosition::new(self.caret.line, next_end),
                        );
                        self.caret = TextPosition::new(self.caret.line, prev_start);
                        self.anchor = self.caret;
                        self.preferred_column = self.grapheme_column(self.caret);
                        self.last_kind = EditKind::Deleting;
                        self.touch();
                        return;
                    }
                }
            }
            if column > 0 && line[..column].chars().all(|c| c == ' ') {
                let indent_len = self.indent.len().max(1);
                let to = ((column.saturating_sub(1)) / indent_len) * indent_len;
                self.delete_raw(TextPosition::new(self.caret.line, to), self.caret);
                self.caret = TextPosition::new(self.caret.line, to);
                self.anchor = self.caret;
            } else {
                let from = self.step(self.caret, -1);
                self.delete_raw(from, self.caret);
                self.caret = from;
                self.anchor = from;
            }
        }
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Deleting;
        self.touch();
    }

    pub fn delete(&mut self) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.delete_at_every();
            return;
        }
        if self.has_nothing_to_delete(self.step(self.caret, 1)) {
            return;
        }
        self.record(EditKind::Deleting);
        if !self.delete_selection_raw() {
            let to = self.step(self.caret, 1);
            self.delete_raw(self.caret, to);
        }
        self.anchor = self.caret;
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Deleting;
        self.touch();
    }

    pub fn delete_word(&mut self, direction: i32) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.edit_at_every(EditKind::Deleting, |d| d.delete_word(direction));
            return;
        }
        self.delete_word_to(self.word_from(self.caret, direction));
    }
    pub fn delete_word_part(&mut self, direction: i32) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.edit_at_every(EditKind::Deleting, |d| d.delete_word_part(direction));
            return;
        }
        self.delete_word_to(self.word_part_from(self.caret, direction));
    }
    /// Deletes to the end of the word after every caret.
    pub fn delete_word_end(&mut self) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.edit_at_every(EditKind::Deleting, |d| d.delete_word_end());
            return;
        }
        self.delete_word_to(self.word_end_from(self.caret));
    }
    fn delete_word_to(&mut self, target: TextPosition) {
        if self.has_nothing_to_delete(target) {
            return;
        }
        self.record(EditKind::Deleting);
        if !self.delete_selection_raw() {
            let (from, to) = if target < self.caret {
                (target, self.caret)
            } else {
                (self.caret, target)
            };
            self.delete_raw(from, to);
            self.caret = from;
            self.anchor = from;
        }
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Deleting;
        self.touch();
    }
    /// Deletes from every caret to the start of its line, or to its end when `forward`. A caret that is
    /// there already takes the line break, a selection only itself.
    pub fn delete_to_line_edge(&mut self, forward: bool) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.edit_at_every(EditKind::Deleting, |d| d.delete_to_line_edge(forward));
            return;
        }
        let line = self.caret.line;
        let edge = TextPosition::new(line, if forward { self.lines[line].len() } else { 0 });
        let target = if edge == self.caret { self.step(self.caret, if forward { 1 } else { -1 }) } else { edge };
        if self.has_nothing_to_delete(target) {
            return;
        }
        self.record(EditKind::Other);
        if !self.delete_selection_raw() {
            let (from, to) = (target.min(self.caret), target.max(self.caret));
            self.delete_raw(from, to);
            self.caret = from;
            self.anchor = from;
        }
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.touch();
    }
    pub fn kill_to_line_end(&mut self) -> String {
        let line_len = self.lines[self.caret.line].len();
        let to = if self.caret.column < line_len {
            TextPosition::new(self.caret.line, line_len)
        } else {
            self.step(self.caret, 1)
        };
        let killed = self.text_between(self.caret, to);
        if !killed.is_empty() {
            self.record(EditKind::Other);
            self.delete_raw(self.caret, to);
            self.anchor = self.caret;
            self.preferred_column = self.grapheme_column(self.caret);
            self.last_kind = EditKind::Other;
            self.touch();
        }
        killed
    }
    /// Swaps the letters on both sides of every caret.
    pub fn transpose(&mut self) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.edit_at_every(EditKind::Other, Self::transpose);
            return;
        }
        let line_idx = self.caret.line;
        let line = &self.lines[line_idx];
        let col = self.caret.column;
        if col == 0 || line.graphemes(true).count() < 2 {
            return;
        }
        let target_col = if col == line.len() {
            prev_grapheme_boundary(line, col)
        } else {
            col
        };
        let prev_start = prev_grapheme_boundary(line, target_col);
        let next_end = next_grapheme_boundary(line, target_col);
        if prev_start >= target_col || target_col >= next_end {
            return;
        }
        let first = line[prev_start..target_col].to_owned();
        let second = line[target_col..next_end].to_owned();
        self.record(EditKind::Other);
        self.note_mutation(line_idx, 1, 1);
        self.record_single_line(line_idx);
        self.lines[line_idx].replace_range(prev_start..next_end, &format!("{second}{first}"));
        let new_col = prev_start + second.len() + first.len();
        self.caret = TextPosition::new(line_idx, new_col);
        self.anchor = self.caret;
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.touch();
    }
    pub fn open_line(&mut self) {
        self.record(EditKind::Other);
        let at = self.caret;
        let _ = self.insert_raw(at, "\n");
        self.caret = at;
        self.anchor = at;
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.touch();
    }
    /// A new line under the one of every caret, as deep as it, with the caret in it. The line itself stays.
    pub fn new_line_below(&mut self) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.edit_at_every(EditKind::Other, |d| d.new_line_below());
            return;
        }
        self.record(EditKind::Other);
        let line = self.caret.line;
        self.caret = TextPosition::new(line, self.lines[line].len());
        self.anchor = self.caret;
        self.new_line();
    }

    /// A new line over the one of every caret, as deep as it, with the caret in it.
    pub fn new_line_above(&mut self) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.edit_at_every(EditKind::Other, |d| d.new_line_above());
            return;
        }
        self.record(EditKind::Other);
        let line = self.caret.line;
        let deep = leading_whitespace_len(&self.lines[line]);
        let text = format!("{}\n", &self.lines[line][..deep]);
        let _ = self.insert_raw(TextPosition::new(line, 0), &text);
        self.caret = TextPosition::new(line, deep);
        self.anchor = self.caret;
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.touch();
    }

    /// The whole lines of every caret, each with its end.
    pub fn text_of_caret_lines(&self) -> String {
        let mut out = String::new();
        for (first, last) in self.caret_lines() {
            for line in &self.lines[first..=last] {
                out.push_str(line);
                out.push('\n');
            }
        }
        out
    }

    pub fn selected_text(&self) -> String {
        self.text_between(self.selection_start(), self.selection_end())
    }
    pub fn selected_length(&self) -> usize {
        let from = self.selection_start();
        let to = self.selection_end();
        if from.line == to.line {
            return to.column.saturating_sub(from.column);
        }
        let mut len = self.lines[from.line].len().saturating_sub(from.column) + to.column + 1;
        for line in (from.line + 1)..to.line {
            len += self.lines[line].len() + 1;
        }
        len
    }
    pub fn text_between(&self, from: TextPosition, to: TextPosition) -> String {
        if from.line == to.line {
            return self.lines[from.line][from.column.min(self.lines[from.line].len())
                ..to.column.min(self.lines[from.line].len())]
                .to_owned();
        }
        let mut out = String::new();
        let f = self.clamp(from);
        let t = self.clamp(to);
        out.push_str(&self.lines[f.line][f.column..]);
        for line in (f.line + 1)..t.line {
            out.push('\n');
            out.push_str(&self.lines[line]);
        }
        out.push('\n');
        out.push_str(&self.lines[t.line][..t.column]);
        out
    }

    fn selected_line_range(&self) -> (usize, usize, bool) {
        if !self.has_selection() {
            return (self.caret.line, self.caret.line, false);
        }
        let s = self.selection_start();
        let e = self.selection_end();
        let line_sel = s.line != e.line;
        let end_line = if line_sel && e.column == 0 {
            e.line - 1
        } else {
            e.line
        };
        (s.line, end_line.max(s.line), line_sel)
    }

    pub fn indent_lines(&mut self) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.edit_at_every(EditKind::Other, |d| d.indent_lines());
            return;
        }
        self.indent_or_fill(self.is_behind_list_sign());
    }

    /// Moves the lines of every caret and selection in, wherever in the line the caret is.
    pub fn indent_whole_lines(&mut self) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.edit_at_every(EditKind::Other, |d| d.indent_or_fill(true));
            return;
        }
        self.indent_or_fill(true);
    }

    fn indent_or_fill(&mut self, whole: bool) {
        let (start, end, line_sel) = self.selected_line_range();
        if line_sel || whole {
            self.record(EditKind::Other);
            let count = end - start + 1;
            self.note_mutation(start, count, count);
            self.record_range(start, count, count);
            let indent = self.indent.clone();
            for line in start..=end {
                if !self.lines[line].is_empty() {
                    self.lines[line].insert_str(0, &indent);
                }
            }
            let shift = indent.len();
            if self.caret.line >= start
                && self.caret.line <= end
                && !self.lines[self.caret.line].is_empty()
            {
                self.caret.column += shift;
            }
            if self.anchor.line >= start
                && self.anchor.line <= end
                && !self.lines[self.anchor.line].is_empty()
            {
                self.anchor.column += shift;
            }
            self.caret = self.clamp(self.caret);
            self.anchor = self.clamp(self.anchor);
            self.preferred_column = self.grapheme_column(self.caret);
            self.last_kind = EditKind::Other;
            self.touch();
        } else {
            self.record(EditKind::Typing);
            self.delete_selection_raw();
            let col = self.grapheme_column(self.caret);
            let indent_size = self.indent.chars().count().max(1);
            let spaces = indent_size - (col % indent_size);
            let insert = " ".repeat(spaces);
            let endp = self.insert_raw(self.caret, &insert);
            self.caret = endp;
            self.anchor = endp;
            self.preferred_column = self.grapheme_column(self.caret);
            self.last_kind = EditKind::Typing;
            self.touch();
        }
    }

    pub fn outdent(&mut self) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.edit_at_every(EditKind::Other, |d| d.outdent());
            return;
        }
        let (start, end, _line_sel) = self.selected_line_range();
        let indent_len = self.indent.len();
        if indent_len == 0 {
            return;
        }
        let mut any = false;
        for line in start..=end {
            let s = &self.lines[line];
            if s.starts_with(&self.indent) || s.starts_with(' ') || s.starts_with('\t') {
                any = true;
                break;
            }
        }
        if !any {
            return;
        }
        self.record(EditKind::Other);
        let count = end - start + 1;
        self.note_mutation(start, count, count);
        self.record_range(start, count, count);
        let mut caret_taken = 0usize;
        let mut anchor_taken = 0usize;
        for line in start..=end {
            let text = &self.lines[line];
            let mut take = 0usize;
            while take < indent_len && take < text.len() && text.as_bytes()[take] == b' ' {
                take += 1;
            }
            if take == 0 && text.starts_with('\t') {
                take = 1;
            }
            if take > 0 {
                self.lines[line].replace_range(0..take, "");
                if line == self.caret.line {
                    caret_taken = take;
                }
                if line == self.anchor.line {
                    anchor_taken = take;
                }
            }
        }
        self.caret.column = self.caret.column.saturating_sub(caret_taken);
        self.anchor.column = self.anchor.column.saturating_sub(anchor_taken);
        self.caret = self.clamp(self.caret);
        self.anchor = self.clamp(self.anchor);
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.touch();
    }

    pub fn duplicate(&mut self) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.edit_at_every(EditKind::Other, |d| d.duplicate());
            return;
        }
        let (start, end, line_sel) = self.selected_line_range();
        if line_sel || !self.has_selection() {
            self.record(EditKind::Other);
            let block: Vec<String> = (start..=end).map(|i| self.lines[i].clone()).collect();
            let shift = block.len();
            let insert_at = end + 1;
            self.note_mutation(insert_at, 0, shift);
            self.record_range(insert_at, 0, shift);
            self.lines.splice(insert_at..insert_at, block);
            if self.caret.line >= insert_at {
                self.caret.line += shift;
            }
            if self.anchor.line >= insert_at {
                self.anchor.line += shift;
            }
            if !self.has_selection() {
                self.caret.line = start + shift;
                self.anchor = self.caret;
            }
            self.preferred_column = self.grapheme_column(self.caret);
            self.last_kind = EditKind::Other;
            self.touch();
        } else {
            self.record(EditKind::Other);
            let sel = self.selected_text();
            let pos = self.selection_end();
            let endp = self.insert_raw(pos, &sel);
            self.caret = endp;
            self.anchor = pos;
            self.preferred_column = self.grapheme_column(self.caret);
            self.last_kind = EditKind::Other;
            self.touch();
        }
    }

    pub fn copy_lines_dir(&mut self, direction: i32) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.edit_at_every(EditKind::Other, |d| d.copy_lines_dir(direction));
            return;
        }
        self.record(EditKind::Other);
        let (first, last, _) = self.selected_line_range();
        let count = last - first + 1;
        let block: Vec<String> = (first..=last).map(|i| self.lines[i].clone()).collect();
        let insert_at = last + 1;
        self.note_mutation(insert_at, 0, count);
        self.record_range(insert_at, 0, count);
        self.lines.splice(insert_at..insert_at, block);
        if direction > 0 {
            self.caret.line += count;
            self.anchor.line += count;
        }
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.touch();
    }

    pub fn expand_line_selection(&mut self) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.move_at_every(|d| d.expand_line_selection());
            return;
        }
        let start = self.selection_start();
        let end = self.selection_end();
        let mut next = end.line + 1;
        if self.has_selection() && end.column == 0 && end.line > start.line && start.column != 0 {
            next = end.line;
        }
        let to = if next < self.lines.len() {
            TextPosition::new(next, 0)
        } else {
            self.end_position()
        };
        self.select(TextPosition::new(start.line, 0), to);
    }

    /// The first and last line of every run of lines that a caret or a selection is on.
    fn caret_lines(&self) -> Vec<(usize, usize)> {
        let mut runs: Vec<(usize, usize)> = self
            .selections()
            .iter()
            .map(|at| {
                let (start, end) = (at.caret.min(at.anchor), at.caret.max(at.anchor));
                // A selection that ends in front of a line does not mean that line.
                let over = end.line > start.line && end.column == 0;
                (start.line, end.line - usize::from(over))
            })
            .collect();
        runs.sort_unstable();
        runs.dedup_by(|next, run| {
            let together = next.0 <= run.1 + 1;
            if together {
                run.1 = run.1.max(next.1);
            }
            together
        });
        runs
    }

    /// Takes out the lines of every caret. The caret stays at its column in the line that comes up.
    pub fn delete_lines(&mut self) {
        let runs = self.caret_lines();
        let end = |line: usize| TextPosition::new(line, self.lines[line].len());
        let edits: Vec<TextEdit> = runs
            .iter()
            .map(|&(first, last)| {
                let (start, end) = if last + 1 < self.lines.len() {
                    (TextPosition::new(first, 0), TextPosition::new(last + 1, 0))
                } else if first > 0 {
                    (end(first - 1), end(last))
                } else {
                    (TextPosition::new(0, 0), end(last))
                };
                TextEdit {
                    start,
                    end,
                    text: String::new(),
                }
            })
            .collect();
        let (column, one) = (self.caret.column, runs.len() == 1);
        if self.apply_edits(&edits) && one {
            self.extra_carets.clear();
            let line = runs[0].0.min(self.lines.len() - 1);
            let at = self.clamp(TextPosition::new(line, column.min(self.lines[line].len())));
            self.move_to(at, false);
        }
    }

    /// Makes one line of the lines of every selection, or of a caret's line and the next one, with one
    /// space where they meet.
    pub fn join_lines(&mut self) {
        let mut edits: Vec<TextEdit> = Vec::new();
        let mut next_free = 0;
        for (first, last) in self.caret_lines() {
            let last = last.max(first + 1).min(self.lines.len() - 1);
            if first >= last || first < next_free {
                continue;
            }
            next_free = last + 1;
            let start = self.lines[first].trim_end().len();
            let mut text = String::new();
            for line in &self.lines[first + 1..=last] {
                let said = line.trim();
                if !said.is_empty() {
                    if start + text.len() > 0 {
                        text.push(' ');
                    }
                    text.push_str(said);
                }
            }
            edits.push(TextEdit {
                start: TextPosition::new(first, start),
                end: TextPosition::new(last, self.lines[last].len()),
                text,
            });
        }
        let one = (edits.len() == 1 && self.extra_carets.is_empty()).then(|| edits[0].start);
        if !edits.is_empty()
            && self.apply_edits(&edits)
            && let Some(at) = one
        {
            self.move_to(at, false);
        }
    }

    pub fn move_lines(&mut self, direction: i32) {
        let dir = direction.signum();
        if dir == 0 {
            return;
        }
        self.extra_carets.clear();
        let (start, end, _) = self.selected_line_range();
        if (dir < 0 && start == 0) || (dir > 0 && end + 1 >= self.lines.len()) {
            return;
        }
        self.record(EditKind::Other);
        let span = end - start + 2;
        if dir < 0 {
            self.note_mutation(start - 1, span, span);
            self.record_range(start - 1, span, span);
            let line = self.lines.remove(start - 1);
            self.lines.insert(end, line);
            self.caret.line -= 1;
            self.anchor.line -= 1;
        } else {
            self.note_mutation(start, span, span);
            self.record_range(start, span, span);
            let line = self.lines.remove(end + 1);
            self.lines.insert(start, line);
            self.caret.line += 1;
            self.anchor.line += 1;
        }
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.touch();
    }

    pub fn toggle_comment(&mut self) {
        self.comment_lines(None);
    }
    pub fn comment_selection(&mut self) {
        self.comment_lines(Some(true));
    }
    pub fn uncomment_selection(&mut self) {
        self.comment_lines(Some(false));
    }
    pub fn toggle_block_comment(&mut self) {
        let (open, close) = (self.block_comment.0.clone(), self.block_comment.1.clone());
        if open.is_empty() || close.is_empty() {
            self.toggle_comment();
            return;
        }
        if !self.extra_carets.is_empty() && !self.batching {
            self.edit_at_every(EditKind::Other, |d| d.toggle_block_comment());
            return;
        }
        self.record(EditKind::Other);
        if self.has_selection() {
            let start = self.selection_start();
            let end = self.selection_end();
            let selected = self.text_between(start, end);
            let before = &self.lines[start.line][..start.column];
            let after = &self.lines[end.line][end.column..];
            if selected.len() >= open.len() + close.len()
                && selected.starts_with(&open)
                && selected.ends_with(&close)
            {
                self.unwrap_block_comment(start, end, &open, &close);
            } else if before.trim_end().ends_with(&open) && after.trim_start().starts_with(&close) {
                let open_at = before.trim_end().len() - open.len();
                let after_ws = after.len() - after.trim_start().len();
                let close_end = end.column + after_ws + close.len();
                self.unwrap_block_comment(
                    TextPosition::new(start.line, open_at),
                    TextPosition::new(end.line, close_end),
                    &open,
                    &close,
                );
            } else {
                self.wrap_block_comment(start, end, &open, &close);
            }
        } else {
            let line_idx = self.caret.line;
            let text = &self.lines[line_idx];
            let open_at = text[..self.caret.column].rfind(&open);
            let close_at = open_at.and_then(|oa| {
                let search_from = self.caret.column.max(oa + open.len());
                let ca = text[search_from..]
                    .find(&close)
                    .map(|rel| search_from + rel)?;
                let first_close = text[oa + open.len()..]
                    .find(&close)
                    .map(|rel| oa + open.len() + rel);
                if first_close == Some(ca) {
                    Some(ca)
                } else {
                    None
                }
            });
            if let (Some(oa), Some(ca)) = (open_at, close_at) {
                self.unwrap_block_comment(
                    TextPosition::new(line_idx, oa),
                    TextPosition::new(line_idx, ca + close.len()),
                    &open,
                    &close,
                );
            } else {
                let at = self.caret.column;
                let inserted = format!("{open}  {close}");
                self.note_mutation(line_idx, 1, 1);
                self.record_single_line(line_idx);
                self.lines[line_idx].insert_str(at, &inserted);
                self.caret = TextPosition::new(line_idx, at + open.len() + 1);
                self.anchor = self.caret;
            }
        }
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.touch();
    }
    fn wrap_block_comment(
        &mut self,
        start: TextPosition,
        end: TextPosition,
        open: &str,
        close: &str,
    ) {
        let close_str = format!(" {close}");
        let open_str = format!("{open} ");
        self.insert_on_line(end.line, end.column, &close_str, false);
        self.insert_on_line(start.line, start.column, &open_str, true);
    }
    fn unwrap_block_comment(
        &mut self,
        start: TextPosition,
        end: TextPosition,
        open: &str,
        close: &str,
    ) {
        let mut from = end.column.saturating_sub(close.len());
        if from > 0
            && self.lines[end.line].as_bytes()[from - 1] == b' '
            && (end.line != start.line || from - 1 >= start.column + open.len())
        {
            from -= 1;
        }
        self.remove_on_line(end.line, from, end.column.saturating_sub(from));

        let mut length = open.len();
        let top = &self.lines[start.line];
        if start.column + length < top.len() && top.as_bytes()[start.column + length] == b' ' {
            length += 1;
        }
        let length = length.min(top.len().saturating_sub(start.column));
        self.remove_on_line(start.line, start.column, length);
    }
    fn insert_on_line(&mut self, line: usize, column: usize, text: &str, pushes_at: bool) {
        self.note_mutation(line, 1, 1);
        self.record_single_line(line);
        self.lines[line].insert_str(column, text);
        let push = |p: TextPosition| -> TextPosition {
            if p.line == line && (p.column > column || (pushes_at && p.column == column)) {
                TextPosition::new(p.line, p.column + text.len())
            } else {
                p
            }
        };
        self.caret = push(self.caret);
        self.anchor = push(self.anchor);
    }
    fn remove_on_line(&mut self, line: usize, column: usize, length: usize) {
        if length == 0 {
            return;
        }
        self.note_mutation(line, 1, 1);
        self.record_single_line(line);
        self.lines[line].replace_range(column..column + length, "");
        let pull = |p: TextPosition| -> TextPosition {
            if p.line == line && p.column > column {
                TextPosition::new(p.line, column.max(p.column.saturating_sub(length)))
            } else {
                p
            }
        };
        self.caret = pull(self.caret);
        self.anchor = pull(self.anchor);
    }
    fn block_lines_wrapped(&self) -> Option<bool> {
        let (mut first, mut last, _) = self.selected_line_range();
        while first < last && self.lines[first].trim().is_empty() {
            first += 1;
        }
        while last > first && self.lines[last].trim().is_empty() {
            last -= 1;
        }
        if self.lines[first].trim().is_empty() {
            return None;
        }
        let (open, close) = (&self.block_comment.0, &self.block_comment.1);
        let top = &self.lines[first];
        let bottom = &self.lines[last];
        let start_col = leading_whitespace_len(top);
        let end_col = bottom.trim_end().len();
        Some(
            top[start_col..].starts_with(open.as_str())
                && bottom[..end_col].ends_with(close.as_str())
                && (first != last || end_col.saturating_sub(start_col) >= open.len() + close.len()),
        )
    }
    fn toggle_lines_as_block(&mut self) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.edit_at_every(EditKind::Other, |d| d.toggle_lines_as_block());
            return;
        }
        let (mut first, mut last, _) = self.selected_line_range();
        while first < last && self.lines[first].trim().is_empty() {
            first += 1;
        }
        while last > first && self.lines[last].trim().is_empty() {
            last -= 1;
        }
        if self.lines[first].trim().is_empty() {
            return;
        }
        self.record(EditKind::Other);
        let (open, close) = (self.block_comment.0.clone(), self.block_comment.1.clone());
        let start_col = leading_whitespace_len(&self.lines[first]);
        let end_col = self.lines[last].trim_end().len();
        let start = TextPosition::new(first, start_col);
        let end = TextPosition::new(last, end_col);
        let wrapped = self.lines[first][start_col..].starts_with(&open)
            && self.lines[last][..end_col].ends_with(&close)
            && (first != last || end_col.saturating_sub(start_col) >= open.len() + close.len());
        if wrapped {
            self.unwrap_block_comment(start, end, &open, &close);
        } else {
            self.wrap_block_comment(start, end, &open, &close);
        }
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.touch();
    }
    fn comment_lines(&mut self, force: Option<bool>) {
        if self.line_comment.is_empty() {
            if !self.block_comment.0.is_empty()
                && !self.block_comment.1.is_empty()
                && force != self.block_lines_wrapped()
            {
                self.toggle_lines_as_block();
            }
            return;
        }
        if !self.extra_carets.is_empty() && !self.batching {
            self.edit_at_every(EditKind::Other, |d| d.comment_lines(force));
            return;
        }
        let (start, end, _) = self.selected_line_range();
        let comment = self.line_comment.clone();
        let mut all_commented = true;
        let mut min_indent = usize::MAX;
        for i in start..=end {
            let text = &self.lines[i];
            if text.trim().is_empty() {
                continue;
            }
            let ws = leading_whitespace_len(text);
            min_indent = min_indent.min(ws);
            if !text[ws..].starts_with(&comment) {
                all_commented = false;
            }
        }
        if min_indent == usize::MAX {
            return;
        }
        let taking = force.map(|commenting| !commenting).unwrap_or(all_commented);
        self.record(EditKind::Other);
        let count = end - start + 1;
        self.note_mutation(start, count, count);
        self.record_range(start, count, count);
        let mark = format!("{comment} ");
        let mut caret_shift: isize = 0;
        let mut anchor_shift: isize = 0;
        for i in start..=end {
            let text = &self.lines[i];
            if text.trim().is_empty() {
                continue;
            }
            let ws = leading_whitespace_len(text);
            if taking && !text[ws..].starts_with(&comment) {
                continue;
            }
            let shift: isize = if taking {
                let len = if text[ws..].starts_with(&mark) {
                    mark.len()
                } else {
                    comment.len()
                };
                self.lines[i].replace_range(ws..ws + len, "");
                -(len as isize)
            } else {
                self.lines[i].insert_str(min_indent, &mark);
                mark.len() as isize
            };
            if i == self.caret.line {
                caret_shift = shift;
            }
            if i == self.anchor.line {
                anchor_shift = shift;
            }
        }
        self.caret.column = (self.caret.column as isize + caret_shift).max(0) as usize;
        self.anchor.column = (self.anchor.column as isize + anchor_shift).max(0) as usize;
        self.caret = self.clamp(self.caret);
        self.anchor = self.clamp(self.anchor);
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.touch();
    } // --- find/replace ---
    fn compile_find_regex(query: &str, options: FindOptions) -> Result<regex::Regex, String> {
        let pattern = if options.regex {
            query.to_owned()
        } else {
            regex::escape(query)
        };
        let mut b = RegexBuilder::new(&pattern);
        b.case_insensitive(!options.match_case);
        b.multi_line(false);
        b.build().map_err(|e| e.to_string())
    }

    fn is_word_char_for_find(ch: char) -> bool {
        ch.is_alphanumeric() || ch == '_'
    }

    fn is_whole_word_match(line: &str, start: usize, end: usize) -> bool {
        if start >= end {
            return true;
        }
        let Some(first) = line[start..end].chars().next() else {
            return true;
        };
        let Some(last) = line[start..end].chars().next_back() else {
            return true;
        };
        let left_ok = if !Self::is_word_char_for_find(first) {
            true
        } else {
            line[..start]
                .chars()
                .next_back()
                .is_none_or(|c| !Self::is_word_char_for_find(c))
        };
        let right_ok = if !Self::is_word_char_for_find(last) {
            true
        } else {
            line[end..]
                .chars()
                .next()
                .is_none_or(|c| !Self::is_word_char_for_find(c))
        };
        left_ok && right_ok
    }

    fn make_regex(&mut self, query: &str, options: FindOptions) -> Option<regex::Regex> {
        self.find_error = None;
        match Self::compile_find_regex(query, options) {
            Ok(r) => Some(r),
            Err(e) => {
                self.find_error = Some(e);
                None
            }
        }
    }

    pub fn compile_find(&self, query: &str, options: FindOptions) -> Result<regex::Regex, String> {
        Self::compile_find_regex(query, options)
    }

    pub fn regex_match_ranges_in_lines(
        &self,
        re: &regex::Regex,
        whole_word: bool,
        start_line: usize,
        end_line_excl: usize,
        out: &mut Vec<(TextPosition, TextPosition)>,
    ) {
        let last = end_line_excl.min(self.lines.len());
        for line_idx in start_line.min(last)..last {
            let line = &self.lines[line_idx];
            for m in re.find_iter(line) {
                if !whole_word || Self::is_whole_word_match(line, m.start(), m.end()) {
                    out.push((
                        TextPosition::new(line_idx, m.start()),
                        TextPosition::new(line_idx, m.end()),
                    ));
                }
            }
        }
    }

    pub fn find_next_range_compiled(
        &self,
        re: &regex::Regex,
        whole_word: bool,
        from: TextPosition,
    ) -> Option<(TextPosition, TextPosition)> {
        if self.lines.is_empty() {
            return None;
        }
        let start_line = from.line.min(self.lines.len() - 1);
        for line_idx in start_line..self.lines.len() {
            let line = &self.lines[line_idx];
            let min_col = if line_idx == from.line {
                clamp_to_char_boundary(line, from.column.min(line.len()))
            } else {
                0
            };
            for m in re.find_iter(line) {
                if m.start() >= min_col
                    && (!whole_word || Self::is_whole_word_match(line, m.start(), m.end()))
                {
                    return Some((
                        TextPosition::new(line_idx, m.start()),
                        TextPosition::new(line_idx, m.end()),
                    ));
                }
            }
        }
        None
    }

    pub fn find_next_range(
        &self,
        query: &str,
        options: FindOptions,
        from: TextPosition,
    ) -> Option<(TextPosition, TextPosition)> {
        let re = Self::compile_find_regex(query, options).ok()?;
        self.find_next_range_compiled(&re, options.whole_word, from)
    }

    pub fn find(&mut self, query: &str, options: FindOptions, forward: bool) -> bool {
        let start = if forward {
            self.selection_end()
        } else {
            self.selection_start()
        };
        self.find_from(query, options, start, forward)
    }

    pub fn find_from(
        &mut self,
        query: &str,
        options: FindOptions,
        from: TextPosition,
        forward: bool,
    ) -> bool {
        let Some(re) = self.make_regex(query, options) else {
            return false;
        };
        if let Some((s, e)) = self.search(&re, options.whole_word, from, forward) {
            self.select(s, e);
            return true;
        }
        let wrap_from = if forward {
            TextPosition::default()
        } else {
            self.end_position()
        };
        if let Some((s, e)) = self.search(&re, options.whole_word, wrap_from, forward) {
            self.select(s, e);
            return true;
        }
        false
    }

    fn search(
        &self,
        re: &regex::Regex,
        whole_word: bool,
        from: TextPosition,
        forward: bool,
    ) -> Option<(TextPosition, TextPosition)> {
        if self.lines.is_empty() {
            return None;
        }
        let from_line = from.line.min(self.lines.len() - 1);
        if forward {
            for line_idx in from_line..self.lines.len() {
                let line = &self.lines[line_idx];
                let min_col = if line_idx == from.line {
                    clamp_to_char_boundary(line, from.column.min(line.len()))
                } else {
                    0
                };
                for m in re.find_iter(line) {
                    if m.start() >= min_col
                        && (!whole_word || Self::is_whole_word_match(line, m.start(), m.end()))
                    {
                        return Some((
                            TextPosition::new(line_idx, m.start()),
                            TextPosition::new(line_idx, m.end()),
                        ));
                    }
                }
            }
            for line_idx in 0..=from_line {
                let line = &self.lines[line_idx];
                let max_col = if line_idx == from.line {
                    clamp_to_char_boundary(line, from.column.min(line.len()))
                } else {
                    line.len()
                };
                for m in re.find_iter(line) {
                    if m.start() < max_col
                        && m.end() <= max_col
                        && (!whole_word || Self::is_whole_word_match(line, m.start(), m.end()))
                    {
                        return Some((
                            TextPosition::new(line_idx, m.start()),
                            TextPosition::new(line_idx, m.end()),
                        ));
                    }
                }
            }
            None
        } else {
            for line_idx in (0..=from_line).rev() {
                let line = &self.lines[line_idx];
                let max_col = if line_idx == from.line {
                    clamp_to_char_boundary(line, from.column.min(line.len()))
                } else {
                    line.len()
                };
                let mut last = None;
                for m in re.find_iter(line) {
                    if m.end() <= max_col
                        && (!whole_word || Self::is_whole_word_match(line, m.start(), m.end()))
                    {
                        last = Some((m.start(), m.end()));
                    }
                }
                if let Some((s, e)) = last {
                    return Some((
                        TextPosition::new(line_idx, s),
                        TextPosition::new(line_idx, e),
                    ));
                }
            }
            for line_idx in (from_line..self.lines.len()).rev() {
                let line = &self.lines[line_idx];
                let min_col = if line_idx == from.line {
                    clamp_to_char_boundary(line, from.column.min(line.len()))
                } else {
                    0
                };
                let mut last = None;
                for m in re.find_iter(line) {
                    if m.start() >= min_col
                        && (!whole_word || Self::is_whole_word_match(line, m.start(), m.end()))
                    {
                        last = Some((m.start(), m.end()));
                    }
                }
                if let Some((s, e)) = last {
                    return Some((
                        TextPosition::new(line_idx, s),
                        TextPosition::new(line_idx, e),
                    ));
                }
            }
            None
        }
    }

    pub fn find_all(&mut self, query: &str, options: FindOptions) -> Vec<TextMatch> {
        let mut out = Vec::new();
        let Some(re) = self.make_regex(query, options) else {
            return out;
        };
        for (line_idx, line) in self.lines.iter().enumerate() {
            for m in re.find_iter(line) {
                if !options.whole_word || Self::is_whole_word_match(line, m.start(), m.end()) {
                    out.push(TextMatch {
                        line: line_idx,
                        column: m.start(),
                        length: m.end() - m.start(),
                    });
                }
            }
        }
        out
    }

    pub fn replacement_edits(
        &mut self,
        query: &str,
        with: &str,
        options: FindOptions,
        scope: Option<(TextPosition, TextPosition)>,
    ) -> Vec<TextEdit> {
        let mut edits = Vec::new();
        let Some(re) = self.make_regex(query, options) else {
            return edits;
        };
        let (lo, hi) = scope.unwrap_or((TextPosition::default(), self.end_position()));
        for i in lo.line..=hi.line.min(self.line_count() - 1) {
            let line = self.line_at(i);
            for caps in re.captures_iter(line) {
                let m = caps.get(0).unwrap();
                let start = TextPosition::new(i, m.start());
                let end = TextPosition::new(i, m.end());
                if start < lo
                    || end > hi
                    || (options.whole_word && !Self::is_whole_word_match(line, m.start(), m.end()))
                {
                    continue;
                }
                let text = if options.regex {
                    let mut dst = String::new();
                    caps.expand(with, &mut dst);
                    dst
                } else {
                    with.to_owned()
                };
                let text = if options.keep_case { keep_case(m.as_str(), &text) } else { text };
                edits.push(TextEdit { start, end, text });
            }
        }
        edits
    }
    pub fn replace_all(&mut self, query: &str, with: &str, options: FindOptions) -> usize {
        let edits = self.replacement_edits(query, with, options, None);
        if self.apply_edits(&edits) {
            edits.len()
        } else {
            0
        }
    }

    pub fn replace_next(&mut self, query: &str, with: &str, options: FindOptions) -> bool {
        let Some(re) = self.make_regex(query, options) else {
            return false;
        };
        if self.has_selection() && self.selection_start().line == self.selection_end().line {
            let start = self.selection_start();
            let end = self.selection_end();
            let line = &self.lines[start.line];
            let matched = re
                .captures_iter(line)
                .find(|caps| {
                    let m = caps.get(0).unwrap();
                    m.start() == start.column
                        && m.end() == end.column
                        && (!options.whole_word
                            || Self::is_whole_word_match(line, m.start(), m.end()))
                })
                .map(|caps| {
                    let text = if options.regex {
                        let mut dst = String::new();
                        caps.expand(with, &mut dst);
                        dst
                    } else {
                        with.to_owned()
                    };
                    if options.keep_case { keep_case(&caps[0], &text) } else { text }
                });
            if let Some(replacement) = matched {
                self.record(EditKind::Other);
                self.delete_raw(start, end);
                let new_end = self.insert_raw(start, &replacement);
                self.caret = new_end;
                self.anchor = new_end;
                self.preferred_column = self.grapheme_column(self.caret);
                self.last_kind = EditKind::Other;
                self.touch();
                let _ = self.find(query, options, true);
                return true;
            }
        }
        let _ = self.find(query, options, true);
        false
    } // --- multicaret ---
    fn all_carets_with_primary(&self) -> Vec<(TextSelection, bool)> {
        let mut all = Vec::with_capacity(self.extra_carets.len() + 1);
        all.push((TextSelection::new(self.caret, self.anchor), true));
        for &s in &self.extra_carets {
            all.push((s, false));
        }
        all
    }
    /// Replace a viewport's selections in one operation, merging collisions after wrapping.
    pub fn set_selections(
        &mut self,
        primary: TextSelection,
        others: impl IntoIterator<Item = TextSelection>,
    ) {
        let mut carets: Vec<_> = others.into_iter().map(|s| (s, false)).collect();
        carets.push((primary, true));
        self.set_carets_preserving_primary(carets);
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
    }
    fn set_carets_preserving_primary(&mut self, mut carets: Vec<(TextSelection, bool)>) {
        if carets.is_empty() {
            return;
        }
        carets.sort_by(|a, b| {
            a.0.start()
                .cmp(&b.0.start())
                .then(a.0.end().cmp(&b.0.end()))
        });
        let mut merged: Vec<(TextSelection, bool)> = Vec::with_capacity(carets.len());
        for (asked, is_primary) in carets {
            let (c, a) = self.snap_selection(asked.caret, asked.anchor);
            let sel = TextSelection::new(c, a);
            if let Some((last, was_primary)) = merged.last_mut() {
                let touching = sel.start() < last.end()
                    || sel.start() == last.start()
                    || (sel.start() == last.end() && (sel.is_empty() || last.is_empty()));
                if touching {
                    let end = if sel.end() > last.end() {
                        sel.end()
                    } else {
                        last.end()
                    };
                    let joined = if last.caret >= last.anchor {
                        TextSelection::new(end, last.start())
                    } else {
                        TextSelection::new(last.start(), end)
                    };
                    if !(last.is_empty() && sel.is_empty()) {
                        *last = joined;
                    }
                    *was_primary |= is_primary;
                    continue;
                }
            }
            merged.push((sel, is_primary));
        }

        self.extra_carets.clear();
        let mut primary_set = false;
        let last_idx = merged.len().saturating_sub(1);
        for (idx, (sel, is_primary)) in merged.into_iter().enumerate() {
            if (is_primary && !primary_set) || (!primary_set && idx == last_idx) {
                self.caret = sel.caret;
                self.anchor = sel.anchor;
                primary_set = true;
            } else {
                self.extra_carets.push(sel);
            }
        }
    }

    fn offset_from_prefix(
        &self,
        at: TextPosition,
        prefix: &[usize],
        valid_prefix_lines: usize,
    ) -> usize {
        let at = self.clamp(at);
        if at.line <= valid_prefix_lines {
            return prefix[at.line] + at.column;
        }
        let mut offset = prefix[valid_prefix_lines];
        for line in valid_prefix_lines..at.line {
            offset += self.lines[line].len() + 1;
        }
        offset + at.column
    }
    fn position_from_starts(&self, offset: usize, starts: &[usize]) -> TextPosition {
        if offset == 0 || starts.is_empty() {
            return TextPosition::default();
        }
        let line = match starts.binary_search(&offset) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        }
        .min(self.lines.len() - 1);
        let col = offset
            .saturating_sub(starts[line])
            .min(self.lines[line].len());
        TextPosition::new(line, clamp_to_char_boundary(&self.lines[line], col))
    }

    fn edit_at_every(&mut self, kind: EditKind, mut f: impl FnMut(&mut TextDocument)) {
        let (last_kind, redo) = (self.last_kind, std::mem::take(&mut self.redo));
        let is_new = self.record(kind);
        let mut all = self.all_carets_with_primary();
        all.sort_by(|a, b| {
            b.0.start()
                .cmp(&a.0.start())
                .then(b.0.end().cmp(&a.0.end()))
        });

        let mut prefix = Vec::with_capacity(self.lines.len() + 1);
        prefix.push(0usize);
        for line in &self.lines {
            prefix.push(prefix.last().unwrap() + line.len() + 1);
        }
        let mut valid_prefix_lines = self.lines.len();

        let mut done: Vec<(isize, isize, bool)> = Vec::with_capacity(all.len());
        let mut cumulative_delta: isize = 0;
        self.batching = true;
        for (sel, is_primary) in all {
            (self.caret, self.anchor) = self.snap_selection(sel.caret, sel.anchor);
            self.preferred_column = self.grapheme_column(self.caret);

            let prev_line_count = self.lines.len();
            let lo = self.caret.line.min(self.anchor.line).saturating_sub(1);
            let base_line = lo.min(valid_prefix_lines);
            let hi_before = self
                .caret
                .line
                .max(self.anchor.line)
                .saturating_add(1)
                .min(prev_line_count - 1);

            let mut sum_before = 0usize;
            for i in base_line..=hi_before {
                sum_before += self.lines[i].len() + 1;
            }

            f(self);

            let line_diff = self.lines.len() as isize - prev_line_count as isize;
            let hi_after = ((hi_before as isize + line_diff).max(base_line as isize) as usize)
                .min(self.lines.len() - 1);
            let mut sum_after = 0usize;
            for i in base_line..=hi_after {
                sum_after += self.lines[i].len() + 1;
            }

            cumulative_delta += sum_after as isize - sum_before as isize;
            valid_prefix_lines = base_line;

            let caret_off =
                self.offset_from_prefix(self.caret, &prefix, valid_prefix_lines) as isize;
            let anchor_off =
                self.offset_from_prefix(self.anchor, &prefix, valid_prefix_lines) as isize;
            done.push((
                caret_off - cumulative_delta,
                anchor_off - cumulative_delta,
                is_primary,
            ));
        }
        self.batching = false;

        let mut final_starts = Vec::with_capacity(self.lines.len());
        let mut running = 0usize;
        for line in &self.lines {
            final_starts.push(running);
            running += line.len() + 1;
        }

        let placed: Vec<(TextSelection, bool)> = done
            .into_iter()
            .map(|(c, a, is_primary)| {
                let cp = self
                    .position_from_starts((c + cumulative_delta).max(0) as usize, &final_starts);
                let ap = self
                    .position_from_starts((a + cumulative_delta).max(0) as usize, &final_starts);
                (TextSelection::new(cp, ap), is_primary)
            })
            .collect();

        self.set_carets_preserving_primary(placed);
        self.preferred_column = self.grapheme_column(self.caret);
        if self.pending_edit.is_none() {
            // None of them found anything to change, so there is nothing to undo either.
            if is_new {
                self.undo.pop();
                self.group_recorded = false;
            }
            self.redo = redo;
            self.last_kind = last_kind;
            return;
        }
        self.last_kind = kind;
        self.touch();
    }

    fn move_at_every(&mut self, mut f: impl FnMut(&mut TextDocument)) {
        let keep = self.preferred_column;
        let mut primary_keeps = keep;
        let all = self.all_carets_with_primary();
        let mut moved: Vec<(TextSelection, bool)> = Vec::with_capacity(all.len());
        self.batching = true;
        for (sel, is_primary) in all {
            self.caret = sel.caret;
            self.anchor = sel.anchor;
            self.preferred_column = if is_primary {
                keep
            } else {
                self.grapheme_column(sel.caret)
            };
            f(self);
            if is_primary {
                primary_keeps = self.preferred_column;
            }
            moved.push((TextSelection::new(self.caret, self.anchor), is_primary));
        }
        self.batching = false;
        self.set_carets_preserving_primary(moved);
        self.preferred_column = primary_keeps;
        self.last_kind = EditKind::Other;
    }

    fn type_at_every(&mut self, ch: char) {
        self.edit_at_every(EditKind::Typing, |d| d.type_char(ch));
    }
    fn backspace_at_every(&mut self) {
        self.edit_at_every(EditKind::Deleting, |d| d.backspace());
    }
    fn delete_at_every(&mut self) {
        self.edit_at_every(EditKind::Deleting, |d| d.delete());
    }
    fn new_line_at_every(&mut self) {
        self.edit_at_every(EditKind::Other, |d| d.new_line());
    }

    fn insert_at_every_caret(&mut self, text: &str) -> bool {
        if self.extra_carets.is_empty() || self.batching {
            return false;
        }
        let (normalized, _) = normalize_line_endings(text);
        let bytes = normalized.as_bytes();
        let strip_single_trailing =
            bytes.len() > 1 && bytes[bytes.len() - 1] == b'\n' && bytes[bytes.len() - 2] != b'\n';
        let candidate = if strip_single_trailing {
            &normalized[..normalized.len() - 1]
        } else {
            &normalized
        };
        let pieces: Vec<&str> = candidate.split('\n').collect();
        if pieces.len() == self.extra_carets.len() + 1 {
            let mut next = pieces.len();
            self.edit_at_every(EditKind::Other, |d| {
                next = next.saturating_sub(1);
                d.insert(pieces[next]);
            });
            return true;
        }
        self.edit_at_every(EditKind::Other, |d| d.insert(&normalized));
        true
    }

    fn is_caret_at(&self, start: TextPosition) -> bool {
        if self.selection_start() == start {
            return true;
        }
        self.extra_carets.iter().any(|s| s.start() == start)
    }

    pub fn add_caret(&mut self, at: TextPosition) {
        let at = self.snap_grapheme(at, false);
        if let Some(idx) = self
            .extra_carets
            .iter()
            .position(|s| s.is_empty() && s.caret == at)
        {
            self.extra_carets.remove(idx);
            return;
        }
        if !self.has_selection() && self.caret == at {
            if let Some(last) = self.extra_carets.pop() {
                self.caret = last.caret;
                self.anchor = last.anchor;
                self.preferred_column = self.grapheme_column(self.caret);
            }
            return;
        }
        self.extra_carets
            .push(TextSelection::new(self.caret, self.anchor));
        self.caret = at;
        self.anchor = at;
        self.preferred_column = self.grapheme_column(at);
    }

    pub fn add_caret_vertically(&mut self, direction: i32) {
        let mut edge = self.caret;
        for s in &self.extra_carets {
            if if direction < 0 {
                s.caret.line < edge.line
            } else {
                s.caret.line > edge.line
            } {
                edge = s.caret;
            }
        }
        let target_line = edge.line as isize + direction as isize;
        if target_line < 0 || (target_line as usize) >= self.lines.len() {
            return;
        }
        let line = target_line as usize;
        self.extra_carets
            .push(TextSelection::new(self.caret, self.anchor));
        let col = self.offset_of_grapheme_column(line, self.preferred_column);
        let pos = TextPosition::new(line, col);
        self.caret = pos;
        self.anchor = pos;
    }

    pub fn add_next_occurrence(&mut self) -> bool {
        if !self.has_selection() {
            let (s, e) = self.word_at(self.caret);
            let (s, e) = if s < e {
                (s, e)
            } else {
                self.run_at(self.caret)
            };
            if s == e {
                return false;
            }
            self.select(
                TextPosition::new(self.caret.line, s),
                TextPosition::new(self.caret.line, e),
            );
            return true;
        }
        if self.selection_start().line != self.selection_end().line {
            return false;
        }
        let needle = self.selected_text();
        if needle.is_empty() {
            return false;
        }
        let mut search_from = self.selection_end();
        for s in &self.extra_carets {
            if s.end() > search_from {
                search_from = s.end();
            }
        }
        for step in 0..=self.lines.len() {
            let line_idx = (search_from.line + step) % self.lines.len();
            let line = &self.lines[line_idx];
            let mut from_col = if step == 0 {
                search_from.column.min(line.len())
            } else {
                0
            };
            from_col = clamp_to_char_boundary(line, from_col);
            while let Some(rel) = line[from_col..].find(&needle) {
                let s = from_col + rel;
                let e = s + needle.len();
                let sp = TextPosition::new(line_idx, s);
                let ep = TextPosition::new(line_idx, e);
                if self.snap_grapheme(sp, false) == sp
                    && self.snap_grapheme(ep, false) == ep
                    && !self.is_caret_at(sp)
                {
                    self.extra_carets
                        .push(TextSelection::new(self.caret, self.anchor));
                    self.anchor = sp;
                    self.caret = ep;
                    self.preferred_column = self.grapheme_column(self.caret);
                    return true;
                }
                from_col = next_grapheme_boundary(line, s);
                if from_col > line.len() {
                    break;
                }
            }
        }
        false
    }

    pub fn select_all_occurrences(&mut self) -> bool {
        let (query, whole_word, here) = if !self.has_selection() {
            let (s, e) = self.word_at(self.caret);
            if e <= s {
                return false;
            }
            (
                self.lines[self.caret.line][s..e].to_owned(),
                true,
                TextPosition::new(self.caret.line, s),
            )
        } else {
            if self.selection_start().line != self.selection_end().line {
                return false;
            }
            let q = self.selected_text();
            if q.is_empty() {
                return false;
            }
            (q, false, self.selection_start())
        };

        let mut found: Vec<(TextSelection, bool)> = Vec::new();
        for (line_idx, text) in self.lines.iter().enumerate() {
            let mut at = 0usize;
            while let Some(rel) = text[at..].find(&query) {
                let start_col = at + rel;
                let end_col = start_col + query.len();
                if whole_word {
                    let prev_word =
                        start_col > 0 && text[..start_col].chars().last().is_some_and(is_word_char);
                    let next_word = end_col < text.len()
                        && text[end_col..].chars().next().is_some_and(is_word_char);
                    if prev_word || next_word {
                        at = start_col + query.len().max(1);
                        continue;
                    }
                }
                let start = TextPosition::new(line_idx, start_col);
                let end = TextPosition::new(line_idx, end_col);
                found.push((TextSelection::new(end, start), start == here));
                at = end_col;
            }
        }
        if found.is_empty() {
            return false;
        }
        if !found.iter().any(|(_, p)| *p) {
            found[0].1 = true;
        }
        self.set_carets_preserving_primary(found);
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        true
    }

    pub fn carets_at_line_ends(&mut self) {
        let (start, end, _line_sel) = self.selected_line_range();
        let mut sels = Vec::new();
        for line in start..=end {
            let col = self.lines[line].len();
            let p = TextPosition::new(line, col);
            sels.push(TextSelection::new(p, p));
        }
        if sels.is_empty() {
            return;
        }
        let primary = sels.pop().unwrap();
        self.caret = primary.caret;
        self.anchor = primary.anchor;
        self.extra_carets = sels;
        self.preferred_column = self.grapheme_column(self.caret);
    }

    /// Where `at` is seen.
    pub fn corner_of(&self, at: TextPosition, tab_size: usize) -> BoxCorner {
        let at = self.snap_grapheme(at, false);
        BoxCorner { line: at.line, column: columns_of(&self.lines[at.line][..at.column], tab_size.max(1)) }
    }

    /// The place in the text that is seen nearest to a corner.
    fn at_corner(&self, corner: BoxCorner, tab_size: usize) -> TextPosition {
        let line = &self.lines[corner.line];
        let mut column = 0;
        for (at, letter) in line.grapheme_indices(true) {
            let next = after(column, letter, tab_size);
            if next > corner.column {
                let is_nearer = corner.column - column > next - corner.column;
                return TextPosition::new(corner.line, at + if is_nearer { letter.len() } else { 0 });
            }
            column = next;
        }
        TextPosition::new(corner.line, line.len())
    }

    /// Selects the same columns in every line from `from` to `to`, with a caret on the side of `to`. A line that ends
    /// before the box is left out, unless all of them do.
    pub fn select_box(&mut self, from: BoxCorner, to: BoxCorner, tab_size: usize) {
        let (tab_size, last) = (tab_size.max(1), self.lines.len() - 1);
        let from = BoxCorner { line: from.line.min(last), ..from };
        let to = BoxCorner { line: to.line.min(last), ..to };
        let left = from.column.min(to.column);
        let lines = from.line.min(to.line)..=from.line.max(to.line);
        let reach = |line: &usize| left == 0 || columns_of(&self.lines[*line], tab_size) >= left;
        let mut all: Vec<_> = lines.clone().filter(reach).collect();
        if all.is_empty() {
            all.extend(lines);
        }
        if to.line < from.line {
            all.reverse();
        }
        let row = |line| {
            let (caret, anchor) = (self.at_corner(BoxCorner { line, ..to }, tab_size), self.at_corner(BoxCorner { line, ..from }, tab_size));
            TextSelection::new(caret, anchor)
        };
        let mut all: Vec<_> = all.into_iter().map(row).collect();
        let Some(main) = all.pop() else { return };
        (self.caret, self.anchor, self.extra_carets) = (main.caret, main.anchor, all);
        self.preferred_column = self.grapheme_column(self.caret);
        (self.box_from, self.box_to) = (from, to);
        self.box_made = Some((self.caret, self.extra_carets.len()));
    }

    /// The box that is selected, from where it started to where the carets are. What is selected otherwise counts as the
    /// box between its two ends.
    pub fn selected_box(&self, tab_size: usize) -> (BoxCorner, BoxCorner) {
        if self.box_made == Some((self.caret, self.extra_carets.len())) {
            return (self.box_from, self.box_to);
        }
        (self.corner_of(self.anchor, tab_size), self.corner_of(self.caret, tab_size))
    }

    /// Makes the box higher by `down` lines and wider by `across` columns, on the side where the carets are.
    pub fn extend_box(&mut self, down: isize, across: isize, tab_size: usize) {
        let tab_size = tab_size.max(1);
        let (from, to) = self.selected_box(tab_size);
        let line = to.line.saturating_add_signed(down).min(self.lines.len() - 1);
        let mut column = to.column;
        if across != 0 {
            // No further than the longest line of the box goes.
            let lines = &self.lines[from.line.min(line)..=from.line.max(line)];
            let longest = lines.iter().map(|text| columns_of(text, tab_size)).max().unwrap_or(0);
            column = column.saturating_add_signed(across).min(longest.max(from.column));
        }
        self.select_box(from, BoxCorner { line, column }, tab_size);
    }

    pub fn selected_text_of_every(&self) -> String {
        if self.extra_carets.is_empty() {
            return self.selected_text();
        }
        let mut all = self.selections();
        all.sort_by(|a, b| a.start().cmp(&b.start()).then(a.end().cmp(&b.end())));
        let mut out = String::new();
        for sel in all {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&self.text_between(sel.start(), sel.end()));
        }
        out
    }

    // --- code folding (core model) ---
    pub fn fold(&mut self, range: FoldRange) {
        if !self
            .folds
            .iter()
            .any(|f| f.start_line == range.start_line && f.end_line == range.end_line)
        {
            self.folds.push(FoldRange {
                collapsed: true,
                ..range
            });
        } else if let Some(f) = self
            .folds
            .iter_mut()
            .find(|f| f.start_line == range.start_line && f.end_line == range.end_line)
        {
            f.collapsed = true;
        }
    }
    pub fn unfold(&mut self, start_line: usize) {
        if let Some(f) = self.folds.iter_mut().find(|f| f.start_line == start_line) {
            f.collapsed = false;
        }
    }
    pub fn toggle_fold(&mut self, start_line: usize) {
        if let Some(f) = self.folds.iter_mut().find(|f| f.start_line == start_line) {
            f.collapsed = !f.collapsed;
        }
    }
    pub fn collapsed_folds(&self) -> impl Iterator<Item = &FoldRange> {
        self.folds.iter().filter(|f| f.collapsed)
    }

    pub fn line_ending_text(&self) -> &'static str {
        match self.line_ending {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
        }
    }
    pub fn text_with_line_endings(&self) -> String {
        let le = self.line_ending_text();
        if le == "\n" {
            return self.text();
        }
        self.lines.join(le)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str, line: usize, column: usize) -> TextDocument {
        let mut d = TextDocument::new();
        d.set_text(text.to_owned());
        d.move_to(TextPosition::new(line, column), false);
        d
    }
    #[test]
    fn the_parts_of_a_name_are_stops() {
        let line = "let oneTwo_three = HTTPServer2D__x;";
        // With a `|` at every stop.
        let stops = |direction: i32| {
            let mut d = doc(line, 0, if direction < 0 { line.len() } else { 0 });
            let mut found = vec![d.caret().column];
            loop {
                d.move_word_part(direction, false);
                if found.last() == Some(&d.caret().column) {
                    break;
                }
                found.push(d.caret().column);
            }
            found.sort_unstable();
            let mut marked = line.to_owned();
            for at in found.into_iter().rev() {
                marked.insert(at, '|');
            }
            marked
        };
        assert_eq!(stops(1), "|let |one|Two_|three |= |HTTP|Server2|D__|x|;|");
        assert_eq!(stops(-1), stops(1));
        let mut d = doc(line, 0, 10);
        d.delete_word_part(-1);
        assert_eq!(d.lines()[0], "let one_three = HTTPServer2D__x;");
        d.move_word_part(1, true);
        assert_eq!(d.selected_text(), "_");
    }

    #[test]
    fn the_end_of_a_word_and_the_edge_of_a_line() {
        let mut d = doc("one  two.x\nnext", 0, 0);
        let mut stops = Vec::new();
        for _ in 0..6 {
            d.move_word_end(false);
            stops.push((d.caret().line, d.caret().column));
        }
        assert_eq!(stops, [(0, 3), (0, 8), (0, 9), (0, 10), (1, 0), (1, 4)]);

        let mut d = doc("one  two.x\nnext", 0, 3);
        d.delete_word_end();
        assert_eq!(d.text(), "one.x\nnext");
        d.undo();
        assert_eq!(d.text(), "one  two.x\nnext");
        d.delete_to_line_edge(true);
        assert_eq!(d.text(), "one\nnext");
        d.delete_to_line_edge(true);
        assert_eq!(d.text(), "onenext");
        d.delete_to_line_edge(false);
        assert_eq!(d.text(), "next");
        d.undo();
        d.undo();
        assert_eq!(d.text(), "one\nnext");
    }

    fn at(line: usize, column: usize) -> TextPosition {
        TextPosition::new(line, column)
    }

    /// One edit from the first letter to the last, as many formatters send it.
    fn write_over(d: &mut TextDocument, text: &str) {
        let last = d.line_count() - 1;
        let end = at(last, d.line_at(last).len());
        let start = at(0, 0);
        let text = text.to_owned();
        assert!(d.apply_edits(&[TextEdit { start, end, text }]));
    }

    #[test]
    fn a_changed_text_has_another_key() {
        type Change = fn(&mut TextDocument);
        let changes: [Change; 27] = [
            |d| d.type_char('x'),
            |d| d.type_char('('),
            |d| d.type_char(')'),
            |d| d.type_char('\t'),
            |d| d.insert("two\nlines"),
            |d| d.new_line(),
            |d| d.backspace(),
            |d| d.delete(),
            |d| d.delete_word(1),
            |d| d.delete_word(-1),
            |d| d.delete_word_end(),
            |d| d.delete_to_line_edge(true),
            |d| d.transpose(),
            |d| d.open_line(),
            |d| d.new_line_below(),
            |d| d.new_line_above(),
            |d| d.indent_lines(),
            |d| d.outdent(),
            |d| d.duplicate(),
            |d| d.copy_lines_dir(1),
            |d| d.delete_lines(),
            |d| d.join_lines(),
            |d| d.move_lines(-1),
            |d| d.toggle_comment(),
            |d| d.toggle_block_comment(),
            |d| d.undo(),
            |d| d.redo(),
        ];
        let mut seen = std::collections::HashMap::new();
        for carets in [1, 3] {
            let mut d = TextDocument::from_text("fn a() {\n    b(1);\n    c(2);\n}\nlast line");
            let mut state = 7usize;
            for step in 0..4000 {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345) % (1 << 31);
                if step % 5 == 0 {
                    let to = at(state % 7, state / 7 % 9);
                    d.move_to(d.clamp(to), state % 3 == 0);
                    d.set_extra_carets(Vec::new());
                    for _ in 1..carets {
                        d.add_caret_vertically(1);
                    }
                }
                if d.line_count() > 60 {
                    d.set_text("again\nand again".to_owned());
                }
                changes[state / 64 % changes.len()](&mut d);
                let text = d.text();
                let known = seen.entry(d.text_key()).or_insert_with(|| text.clone());
                assert_eq!(*known, text, "step {step} with {carets} carets");
            }
        }
        let d = TextDocument::from_text("one");
        assert_ne!(d.text_key(), d.clone().text_key());
    }

    #[test]
    fn a_text_written_over_leaves_nothing_selected() {
        let mut d = doc("one\ntwo\nthree", 1, 2);
        d.select_all();
        d.replace("four\nfive");
        assert!(!d.has_selection());
        d.type_char('x');
        assert_eq!(d.text().replacen('x', "", 1), "four\nfive");
    }

    #[test]
    fn a_selection_does_not_grow_when_the_text_is_formatted_in_one_edit() {
        let (old, new) = ("fn a( ) {\nb( ) ;\n}\n", "fn a() {\n    b();\n}\n");
        let selected = |from: TextPosition, to: TextPosition| {
            let mut d = TextDocument::from_text(old);
            d.select(from, to);
            write_over(&mut d, new);
            assert_eq!(d.text(), new);
            (d.selected_text(), d.caret())
        };
        // On text that stays it stays, at the start and at the end.
        assert_eq!(selected(at(0, 0), at(0, 2)), ("fn".into(), at(0, 2)));
        assert_eq!(selected(at(2, 1), at(2, 0)), ("}".into(), at(2, 0)));
        // From the start into what is written anew it would have become the whole text.
        assert_eq!(selected(at(0, 0), at(1, 1)), (String::new(), at(1, 1)));
        assert_eq!(selected(at(1, 1), at(0, 0)), (String::new(), at(0, 0)));
        // Everything selected by hand is still everything.
        assert_eq!(selected(at(0, 0), at(3, 0)).0, new);
    }

    #[test]
    fn a_caret_keeps_its_line_when_the_text_is_written_over_in_one_edit() {
        let mut d = doc("a( )\nb( )\nc( )\nd( )", 2, 1);
        d.set_extra_carets([TextSelection::new(at(1, 4), at(1, 4))]);
        write_over(&mut d, "a()\nb()\nc()\nd()");
        assert_eq!((d.caret(), d.has_selection()), (at(2, 1), false));
        assert_eq!(d.extra_carets()[0].caret, at(1, 3));
        // Fewer lines than there were, and letters of several bytes.
        let mut d = doc("a\nb\nc\nd", 2, 1);
        write_over(&mut d, "äöü");
        assert_eq!(d.caret(), at(0, 6));
        let mut d = doc("x--y", 0, 2);
        write_over(&mut d, "xäöy");
        assert_eq!(d.caret(), at(0, 1));
    }

    fn type_text(d: &mut TextDocument, text: &str) {
        for ch in text.chars() {
            d.type_char(ch);
        }
    }

    #[test]
    fn lines_are_taken_out_and_put_together() {
        let text = "one\n    two\nthree\nfour";
        let after = |select: &[(usize, usize, usize, usize)], change: fn(&mut TextDocument)| {
            let mut doc = TextDocument::from_text(text);
            let mut carets =
                select
                    .iter()
                    .map(|&(line, column, to_line, to_column)| TextSelection {
                        anchor: TextPosition::new(line, column),
                        caret: TextPosition::new(to_line, to_column),
                    });
            let first = carets.next().unwrap();
            doc.set_caret(first.caret, first.anchor);
            doc.set_extra_carets(carets);
            change(&mut doc);
            let (changed, caret) = (doc.text(), doc.caret());
            doc.undo();
            assert_eq!(doc.text(), text, "one undo takes all of it back");
            (changed, (caret.line, caret.column))
        };
        let delete = |select: &[_]| after(select, TextDocument::delete_lines);
        assert_eq!(delete(&[(1, 5, 1, 5)]), ("one\nthree\nfour".into(), (1, 5)));
        // Up to the start of a line does not take that line.
        assert_eq!(delete(&[(0, 1, 2, 0)]), ("three\nfour".into(), (0, 0)));
        assert_eq!(delete(&[(3, 2, 3, 2)]).0, "one\n    two\nthree");
        assert_eq!(delete(&[(0, 0, 3, 4)]), (String::new(), (0, 0)));
        assert_eq!(delete(&[(0, 0, 0, 0), (2, 1, 2, 1)]).0, "    two\nfour");
        assert_eq!(delete(&[(0, 0, 0, 0), (3, 1, 3, 1)]).0, "    two\nthree");
        let join = |select: &[_]| after(select, TextDocument::join_lines);
        assert_eq!(
            join(&[(0, 1, 0, 1)]),
            ("one two\nthree\nfour".into(), (0, 3))
        );
        assert_eq!(join(&[(0, 1, 3, 1)]).0, "one two three four");
        assert_eq!(join(&[(3, 1, 3, 1)]), (text.into(), (3, 1)));
        let mut doc = TextDocument::from_text("a;  \n\n   \n  b");
        doc.set_caret(TextPosition::new(3, 1), TextPosition::new(0, 0));
        doc.join_lines();
        assert_eq!(doc.text(), "a; b");
    }

    #[test]
    fn enter_in_an_empty_line_goes_on_as_deep_as_the_text_above() {
        let mut doc = TextDocument::from_text("func a() {\n    b();\n\n}\n\n");
        let enter_at = |doc: &mut TextDocument, line| {
            doc.move_to(TextPosition::new(line, 0), false);
            doc.new_line();
            (doc.caret().line, doc.caret().column)
        };
        assert_eq!(enter_at(&mut doc, 2), (3, 4));
        // The empty line stays as it was, and one undo takes the new one away.
        assert_eq!(doc.text(), "func a() {\n    b();\n\n    \n}\n\n");
        doc.undo();
        assert_eq!(doc.text(), "func a() {\n    b();\n\n}\n\n");
        assert_eq!(enter_at(&mut doc, 4), (5, 0));
        let mut doc = TextDocument::from_text("func a() {\n\n}\n");
        assert_eq!(enter_at(&mut doc, 1), (2, 4));
        let mut doc = TextDocument::from_text("");
        assert_eq!(enter_at(&mut doc, 0), (1, 0));
    }

    #[test]
    fn typing_goes_in_at_the_caret_and_over_a_selection() {
        let mut d = doc("let x = 1;", 0, 4);
        type_text(&mut d, "yy");
        assert_eq!(d.text(), "let yyx = 1;");
        d.select(TextPosition::new(0, 4), TextPosition::new(0, 7));
        type_text(&mut d, "z");
        assert_eq!(d.text(), "let z = 1;");
        assert_eq!(d.caret(), TextPosition::new(0, 5));
    }

    #[test]
    fn enter_keeps_the_indentation_and_goes_in_after_a_bracket() {
        let mut d = doc("    let a = {}", 0, 13);
        d.new_line();
        assert_eq!(d.text(), "    let a = {\n        \n    }");
        assert_eq!(d.caret(), TextPosition::new(1, 8));

        let mut d = doc("    let b = 2;", 0, 14);
        d.new_line();
        assert_eq!(d.text(), "    let b = 2;\n    ");
    }

    #[test]
    fn brackets_and_quotes_close_themselves_and_are_stepped_over() {
        let mut d = doc("", 0, 0);
        type_text(&mut d, "f(");
        assert_eq!(d.text(), "f()");
        type_text(&mut d, "1)");
        assert_eq!(d.text(), "f(1)");
        assert_eq!(d.caret().column, 4);

        let mut d = doc("", 0, 0);
        type_text(&mut d, "\"hi\"");
        assert_eq!(d.text(), "\"hi\"");

        let mut d = doc("", 0, 0);
        type_text(&mut d, "[");
        d.backspace();
        assert_eq!(d.text(), "");
    }

    #[test]
    fn a_closing_bracket_on_a_line_of_its_own_goes_back_out() {
        let mut d = doc("{\n        ", 1, 8);
        d.set_close_pairs(false);
        d.type_char('}');
        assert_eq!(d.text(), "{\n    }");
    }

    #[test]
    fn tab_indents_the_lines_of_a_selection_and_shift_tab_takes_them_out() {
        let mut d = doc("a\nb\nc", 0, 0);
        d.select(TextPosition::new(0, 0), TextPosition::new(1, 1));
        d.indent_lines();
        assert_eq!(d.text(), "    a\n    b\nc");
        d.outdent();
        assert_eq!(d.text(), "a\nb\nc");

        let mut d = doc("ab", 0, 1);
        d.indent_lines();
        assert_eq!(d.text(), "a   b");
    }

    #[test]
    fn backspace_in_the_indentation_takes_a_level() {
        let mut d = doc("        x", 0, 8);
        d.backspace();
        assert_eq!(d.text(), "    x");
    }

    #[test]
    fn comments_go_on_and_come_off_again() {
        let mut d = doc("    a();\n    b();", 0, 0);
        d.select(TextPosition::new(0, 0), TextPosition::new(1, 3));
        d.toggle_comment();
        assert_eq!(d.text(), "    // a();\n    // b();");
        d.toggle_comment();
        assert_eq!(d.text(), "    a();\n    b();");
    }

    #[test]
    fn up_and_down_keep_to_the_column_they_started_from() {
        let mut d = doc("long line here\nab\nanother long one", 0, 10);
        d.move_vertically(1, false);
        assert_eq!(d.caret(), TextPosition::new(1, 2));
        d.move_vertically(1, false);
        assert_eq!(d.caret(), TextPosition::new(2, 10));
    }

    #[test]
    fn home_goes_to_the_first_thing_on_the_line_and_then_to_the_start() {
        let mut d = doc("    let x;", 0, 8);
        d.move_home(false);
        assert_eq!(d.caret().column, 4);
        d.move_home(false);
        assert_eq!(d.caret().column, 0);
    }

    #[test]
    fn a_run_of_typing_undoes_as_one_step_and_redoes() {
        let mut d = doc("x", 0, 0);
        d.move_to_end(false);
        type_text(&mut d, "abc");
        d.new_line();
        type_text(&mut d, "de");
        assert_eq!(d.text(), "xabc\nde");
        d.undo();
        assert_eq!(d.text(), "xabc\n");
        d.undo();
        assert_eq!(d.text(), "xabc");
        d.undo();
        assert_eq!(d.text(), "x");
        assert!(!d.can_undo());
        d.redo();
        assert_eq!(d.text(), "xabc");
    }

    #[test]
    fn pasting_lines_puts_the_caret_after_them() {
        let mut d = doc("ab", 0, 1);
        d.insert("1\r\n2\n3");
        assert_eq!(d.text(), "a1\n2\n3b");
        assert_eq!(d.caret(), TextPosition::new(2, 1));
        assert_eq!(
            d.text_between(TextPosition::new(0, 1), TextPosition::new(1, 1)),
            "1\n2"
        );
    }

    #[test]
    fn find_goes_round_and_replace_all_is_one_step() {
        let mut d = doc("foo bar\nbar foo", 0, 0);
        assert!(d.find("foo", FindOptions::default(), true));
        assert_eq!(d.selection_start(), TextPosition::new(0, 0));
        assert!(d.find("foo", FindOptions::default(), true));
        assert_eq!(d.selection_start(), TextPosition::new(1, 4));
        assert!(d.find("foo", FindOptions::default(), true));
        assert_eq!(d.selection_start(), TextPosition::new(0, 0));
        assert!(!d.find("nope", FindOptions::default(), true));

        assert_eq!(d.replace_all("bar", "baz", FindOptions::default()), 2);
        assert_eq!(d.text(), "foo baz\nbaz foo");
        d.undo();
        assert_eq!(d.text(), "foo bar\nbar foo");
    }

    #[test]
    fn find_with_options_minds_the_case_whole_words_and_regexes() {
        let mut d = doc("Jab jab jabber\nJAB", 0, 0);
        let found = d.find_all("jab", FindOptions::default());
        assert_eq!(found.len(), 4);

        let found = d.find_all(
            "jab",
            FindOptions {
                match_case: true,
                whole_word: false,
                regex: false,
                ..Default::default()
            },
        );
        assert_eq!(
            found,
            vec![
                TextMatch {
                    line: 0,
                    column: 4,
                    length: 3
                },
                TextMatch {
                    line: 0,
                    column: 8,
                    length: 3
                }
            ]
        );

        let found = d.find_all(
            "jab",
            FindOptions {
                match_case: false,
                whole_word: true,
                regex: false,
                ..Default::default()
            },
        );
        assert_eq!(found.len(), 3);
        assert!(!found.contains(&TextMatch {
            line: 0,
            column: 8,
            length: 3
        }));

        let found = d.find_all(
            r"jab\w*",
            FindOptions {
                match_case: false,
                whole_word: false,
                regex: true,
                ..Default::default()
            },
        );
        assert!(found.contains(&TextMatch {
            line: 0,
            column: 8,
            length: 6
        }));

        let found = d.find_all(
            "(",
            FindOptions {
                match_case: false,
                whole_word: false,
                regex: true,
                ..Default::default()
            },
        );
        assert!(found.is_empty());
        assert!(d.find_error().is_some());
    }

    #[test]
    fn replace_next_swaps_the_selected_match_and_goes_on() {
        let mut d = doc("hit: 1, hit: 2", 0, 0);
        let options = FindOptions {
            match_case: false,
            whole_word: false,
            regex: true,
            ..Default::default()
        };
        assert!(!d.replace_next(r"hit: (\d)", "damage: $1", options));
        assert_eq!(d.selected_text(), "hit: 1");
        assert!(d.replace_next(r"hit: (\d)", "damage: $1", options));
        assert_eq!(d.text(), "damage: 1, hit: 2");
        assert_eq!(d.selected_text(), "hit: 2");
        d.undo();
        assert_eq!(d.text(), "hit: 1, hit: 2");
        assert_eq!(d.replace_all(r"hit: (\d)", "damage: $1", options), 2);
        assert_eq!(d.text(), "damage: 1, damage: 2");
    }

    /// Backspace at the start of a file ended what could be redone.
    #[test]
    fn a_key_that_deletes_nothing_is_no_step() {
        let keys: [(&str, fn(&mut TextDocument)); 6] = [
            ("backspace", TextDocument::backspace),
            ("the word before", |text| text.delete_word(-1)),
            ("to the start of the line", |text| text.delete_to_line_edge(false)),
            ("delete", TextDocument::delete),
            ("the word after", |text| text.delete_word(1)),
            ("to the end of the line", |text| drop(text.kill_to_line_end())),
        ];
        for (at, (name, key)) in keys.into_iter().enumerate() {
            let mut text = TextDocument::from_text("one\ntwo");
            text.type_char('x');
            text.undo();
            let edge = if at < 3 { TextPosition::new(0, 0) } else { TextPosition::new(1, 3) };
            text.move_to(edge, false);
            let version = text.version();
            key(&mut text);
            assert_eq!((text.text().as_str(), text.version()), ("one\ntwo", version), "{name}");
            assert!(!text.can_undo() && text.can_redo(), "{name}");
            // What is selected goes there too.
            text.move_to(TextPosition::new(0, 3), false);
            text.move_to(edge, true);
            if at != 5 {
                key(&mut text);
                assert_eq!(text.text(), if at < 3 { "\ntwo" } else { "one" }, "{name}");
            }
        }
    }

    #[test]
    fn typing_goes_in_at_every_caret_and_one_undo_takes_it_all_back() {
        let mut d = doc("jab: 5,\nkick: 7,\nsweep: 9,", 0, 3);
        d.add_caret(TextPosition::new(1, 4));
        d.add_caret(TextPosition::new(2, 5));
        assert_eq!(d.caret_count(), 3);
        type_text(&mut d, "_x");
        assert_eq!(d.text(), "jab_x: 5,\nkick_x: 7,\nsweep_x: 9,");
        assert_eq!(d.caret_count(), 3);
        d.backspace();
        assert_eq!(d.text(), "jab_: 5,\nkick_: 7,\nsweep_: 9,");
        d.undo();
        d.undo();
        assert_eq!(d.text(), "jab: 5,\nkick: 7,\nsweep: 9,");
        assert_eq!(d.caret_count(), 3);
    }

    #[test]
    fn carets_on_one_line_each_edit_their_own_place() {
        let mut d = doc("a b c", 0, 1);
        d.add_caret(TextPosition::new(0, 3));
        d.add_caret(TextPosition::new(0, 5));
        type_text(&mut d, "!");
        assert_eq!(d.text(), "a! b! c!");
        d.backspace();
        d.backspace();
        assert_eq!(d.text(), "  ");
    }

    #[test]
    fn control_d_takes_the_word_then_every_next_place_of_it() {
        let mut d = doc("let speed = speed + speedy;", 0, 6);
        assert!(d.add_next_occurrence());
        assert_eq!(d.selected_text(), "speed");
        assert!(d.add_next_occurrence());
        assert!(d.add_next_occurrence());
        assert_eq!(d.caret_count(), 3);
        type_text(&mut d, "pace");
        assert_eq!(d.text(), "let pace = pace + pacey;");
    }

    #[test]
    fn carets_that_run_into_each_other_are_one() {
        let mut d = doc("first line", 0, 3);
        d.add_caret(TextPosition::new(0, 7));
        d.move_home(false);
        assert!(!d.has_extra_carets());
        assert_eq!(d.caret(), TextPosition::new(0, 0));
    }

    #[test]
    fn a_selection_split_into_line_ends_and_a_column_each_type_on_every_line() {
        let mut d = doc("a\nbb\nccc", 0, 0);
        d.select(TextPosition::new(0, 0), TextPosition::new(2, 1));
        d.carets_at_line_ends();
        assert_eq!(d.caret_count(), 3);
        type_text(&mut d, ";");
        assert_eq!(d.text(), "a;\nbb;\nccc;");

        d.select_box(BoxCorner { line: 0, column: 0 }, BoxCorner { line: 2, column: 1 }, 4);
        type_text(&mut d, "#");
        assert_eq!(d.text(), "#;\n#b;\n#cc;");
    }

    #[test]
    fn pasting_as_many_lines_as_there_are_carets_hands_out_a_line_each() {
        let mut d = doc("x = ;\ny = ;", 0, 4);
        d.add_caret(TextPosition::new(1, 4));
        d.insert("1\n2\n");
        assert_eq!(d.text(), "x = 1;\ny = 2;");
        d.insert("0");
        assert_eq!(d.text(), "x = 10;\ny = 20;");
    }

    #[test]
    fn lines_move_and_duplicate() {
        let mut d = doc("one\ntwo\nthree", 1, 0);
        d.move_lines(-1);
        assert_eq!(d.text(), "two\none\nthree");
        assert_eq!(d.caret().line, 0);
        d.duplicate();
        assert_eq!(d.text(), "two\ntwo\none\nthree");
    }

    #[test]
    fn words_are_stepped_over_and_selected() {
        let mut d = doc("let text_scale = 0.3;", 0, 0);
        d.move_word(1, false);
        assert_eq!(d.caret().column, 4);
        d.move_word(1, false);
        assert_eq!(d.caret().column, 15);
        d.select_word_at(TextPosition::new(0, 7));
        assert_eq!(d.selected_text(), "text_scale");
    }

    #[test]
    fn dragging_after_a_double_click_takes_whole_words_either_way() {
        let mut d = doc("let quick brown fox = jumps;", 0, 0);
        d.select_word_at(TextPosition::new(0, 11));
        let (from, to) = (d.anchor(), d.caret());
        assert_eq!(d.selected_text(), "brown");
        d.select_words_to(from, to, TextPosition::new(0, 17));
        assert_eq!(d.selected_text(), "brown fox");
        d.select_words_to(from, to, TextPosition::new(0, 5));
        assert_eq!(d.selected_text(), "quick brown");
        d.select_words_to(from, to, TextPosition::new(0, 12));
        assert_eq!(d.selected_text(), "brown");
    }

    #[test]
    fn the_selected_length_is_the_selected_texts_length() {
        let cases = [
            (0, 1, 0, 4),
            (0, 2, 1, 3),
            (0, 0, 2, 5),
            (1, 0, 1, 0),
            (2, 5, 0, 1),
        ];
        for (fl, fc, tl, tc) in cases {
            let mut d = TextDocument::from_text("one two\nthree\nfour five");
            d.select(TextPosition::new(fl, fc), TextPosition::new(tl, tc));
            assert_eq!(d.selected_text().len(), d.selected_length());
        }
    }

    // --- required extra coverage: Unicode, undo, search ---

    #[test]
    fn unicode_grapheme_movement_and_editing() {
        let mut d = TextDocument::from_text("a😀b");
        d.move_to(TextPosition::new(0, 0), false);
        d.move_horizontally(1, false); // after 'a'
        assert_eq!(d.caret().column, 1);
        d.move_horizontally(1, false); // after emoji grapheme
        assert_eq!(d.caret().column, 5); // 😀 is 4 bytes
        d.move_horizontally(1, false); // after b
        assert_eq!(d.caret().column, 6);
        d.backspace(); // delete b
        assert_eq!(d.text(), "a😀");
        d.backspace(); // delete emoji
        assert_eq!(d.text(), "a");
    }

    #[test]
    fn unicode_combining_mark_moves_as_grapheme() {
        // e + combining acute = 1 grapheme
        let mut d = TextDocument::from_text("e\u{301}x");
        d.move_to(TextPosition::new(0, 0), false);
        d.move_horizontally(1, false);
        assert_eq!(d.caret().column, 3); // 'e' (1) + combining acute (2) = 3 bytes
        d.move_horizontally(1, false);
        assert_eq!(d.caret().column, 4);
    }

    #[test]
    fn undo_redo_restores_selection_and_multicaret() {
        let mut d = TextDocument::from_text("hello world");
        d.select(TextPosition::new(0, 0), TextPosition::new(0, 5));
        d.type_char('X');
        assert_eq!(d.text(), "X world");
        d.undo();
        assert_eq!(d.text(), "hello world");
        assert_eq!(d.selection_start(), TextPosition::new(0, 0));
        assert_eq!(d.selection_end(), TextPosition::new(0, 5));
        d.redo();
        assert_eq!(d.text(), "X world");
    }

    #[test]
    fn search_replace_regex_and_case() {
        let mut d = TextDocument::from_text("Foo foo FOO");
        let m = d.find_all(
            "foo",
            FindOptions {
                match_case: false,
                whole_word: false,
                regex: false,
                ..Default::default()
            },
        );
        assert_eq!(m.len(), 3);
        let m = d.find_all(
            "foo",
            FindOptions {
                match_case: true,
                whole_word: false,
                regex: false,
                ..Default::default()
            },
        );
        assert_eq!(m.len(), 1);
        let replaced = d.replace_all(
            "foo",
            "bar",
            FindOptions {
                match_case: true,
                whole_word: false,
                regex: false,
                ..Default::default()
            },
        );
        assert_eq!(replaced, 1);
        assert_eq!(d.text(), "Foo bar FOO");
    }

    #[test]
    fn line_endings_normalized_and_roundtrippable() {
        let mut d = TextDocument::from_text("a\r\nb\rc\n");
        assert_eq!(d.text(), "a\nb\nc\n");
        assert_eq!(d.line_ending(), LineEnding::CrLf);
        d.set_line_ending(LineEnding::CrLf);
        assert_eq!(d.text_with_line_endings(), "a\r\nb\r\nc\r\n");
    }
}
