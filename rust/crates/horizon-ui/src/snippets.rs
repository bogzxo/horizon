use std::collections::HashMap;
use std::path::Path;

use horizon_text::{TextDocument, TextEdit, TextPosition};
use unicode_segmentation::UnicodeSegmentation;

const SAMPLE_CHARS: usize = 8;

/// Context supplied when expanding an LSP snippet so built-in variables such as
/// `$TM_FILENAME` and `$CLIPBOARD` resolve without external editor state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnippetContext {
    pub file_path: Option<String>,
    pub line_number: Option<usize>,
    pub clipboard: Option<String>,
    /// Optional calendar date `(year, month, day)` for `$CURRENT_YEAR` / `$CURRENT_MONTH` / `$CURRENT_DATE`.
    pub date: Option<(i32, u32, u32)>,
}

impl SnippetContext {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_file_path(mut self, path: impl Into<String>) -> Self {
        self.file_path = Some(path.into());
        self
    }

    pub fn with_line_number(mut self, line_number: usize) -> Self {
        self.line_number = Some(line_number);
        self
    }

    pub fn with_clipboard(mut self, clipboard: impl Into<String>) -> Self {
        self.clipboard = Some(clipboard.into());
        self
    }

    pub fn with_date(mut self, year: i32, month: u32, day: u32) -> Self {
        self.date = Some((year, month, day));
        self
    }
}

/// A live occurrence of a snippet tabstop inside a [`TextDocument`], stored as UTF-8 byte offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnippetOccurrence {
    pub start_offset: usize,
    pub length: usize,
    order: usize,
}

impl SnippetOccurrence {
    pub const fn end_offset(&self) -> usize {
        self.start_offset + self.length
    }

    pub fn position_range(&self, doc: &TextDocument) -> (TextPosition, TextPosition) {
        (
            position_of(doc, self.start_offset),
            position_of(doc, self.end_offset()),
        )
    }
}

/// One tabstop (`index` `1..N`, or `0` for the final `$0` stop) and all its mirrored occurrences.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetTabstop {
    pub index: u32,
    pub occurrences: Vec<SnippetOccurrence>,
    pub choices: Option<Vec<String>>,
}

/// Result of parsing an LSP `InsertTextFormat.Snippet` template prior to document insertion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedSnippet {
    pub text: String,
    pub tabstops: Vec<SnippetTabstop>,
}

/// Visual highlight descriptor for an occurrence of the active tabstop in `CodeEditor`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnippetHighlight {
    pub start: TextPosition,
    pub end: TextPosition,
    pub is_primary: bool,
    pub is_empty: bool,
}

#[derive(Clone, Debug)]
struct RawOccurrence {
    tab_index: u32,
    start_offset: usize,
    length: usize,
    default_text: Option<String>,
    choices: Option<Vec<String>>,
    order: usize,
}

#[derive(Clone, Debug, Default)]
struct CanonicalDefaults {
    default_text: Option<String>,
    choices: Option<Vec<String>>,
}

/// Zero-reflection parser and live editing session for LSP `InsertTextFormat.Snippet` templates.
///
/// Supports `$0`, `$1`, `${1:placeholder}` (including nested/interpolated tabstops),
/// mirrored tabstops, choice lists (`${1|a,b|}`), escaped `\$` / `\}` / `\\`,
/// multiline auto-indentation, built-in variables (`$TM_FILENAME`, `$TM_FILENAME_BASE`,
/// `$TM_FILEPATH`, `$TM_LINE_NUMBER`, `$TM_LINE_INDEX`, `$CLIPBOARD`, `$CURRENT_YEAR`,
/// `$CURRENT_YEAR_SHORT`, `$CURRENT_MONTH`, `$CURRENT_DATE`), Tab / Shift+Tab navigation,
/// choice cycling, and UTF-8 / grapheme-safe [`TextDocument`] synchronization.
#[derive(Clone, Debug)]
pub struct SnippetSession {
    tabstops: Vec<SnippetTabstop>,
    active_index: usize,
    active_occurrence_index: usize,
    active: bool,
    syncing: bool,
    prev_doc_len: usize,
    prev_caret_offset: usize,
    prev_prefix: String,
    prev_suffix: String,
}

impl SnippetSession {
    /// Parses an LSP snippet template into expanded text and ordered tabstops
    /// without mutating any document.
    pub fn parse(
        snippet: &str,
        context: Option<&SnippetContext>,
        line_indent: &str,
    ) -> ParsedSnippet {
        let normalized = snippet.replace("\r\n", "\n").replace('\r', "\n");
        let bytes = normalized.as_bytes();
        let mut output = String::with_capacity(normalized.len());
        let mut raw = Vec::new();
        let mut pos = 0usize;
        let mut order = 0usize;

        parse_segment(
            bytes,
            &normalized,
            &mut pos,
            false,
            &mut output,
            &mut raw,
            &mut order,
            context,
            line_indent,
        );

        // Collect canonical placeholder/choice defaults per tabstop index.
        let mut defaults_by_index: HashMap<u32, CanonicalDefaults> = HashMap::new();
        for entry in &raw {
            let slot = defaults_by_index.entry(entry.tab_index).or_default();
            if slot.default_text.is_none() && entry.default_text.is_some() {
                slot.default_text = entry.default_text.clone();
            }
            if slot.choices.is_none() && entry.choices.is_some() {
                slot.choices = entry.choices.clone();
            }
        }

        // Propagate canonical placeholder/choice defaults to empty mirrored occurrences (e.g. "$1 ${1:name}").
        for i in 0..raw.len() {
            let needs_fill = raw[i].default_text.is_none();
            if !needs_fill {
                continue;
            }
            let tab_index = raw[i].tab_index;
            let Some(canonical) = defaults_by_index.get(&tab_index) else {
                continue;
            };
            let Some(fill) = canonical.default_text.as_deref() else {
                continue;
            };
            if fill.is_empty() {
                continue;
            }
            let start = raw[i].start_offset;
            let occ_order = raw[i].order;
            let delta = fill.len();
            output.insert_str(start, fill);

            raw[i].length = delta;
            raw[i].default_text = Some(fill.to_owned());
            raw[i].choices = canonical.choices.clone();

            for (j, other) in raw.iter_mut().enumerate() {
                if j == i {
                    continue;
                }
                if other.start_offset > start
                    || (other.start_offset == start && other.order > occ_order)
                {
                    other.start_offset += delta;
                }
            }
        }

        let mut has_zero = false;
        let mut grouped: HashMap<u32, (Vec<SnippetOccurrence>, Option<Vec<String>>)> =
            HashMap::new();
        for entry in raw {
            if entry.tab_index == 0 {
                has_zero = true;
            }
            let choices = defaults_by_index
                .get(&entry.tab_index)
                .and_then(|d| d.choices.clone());
            let bucket = grouped
                .entry(entry.tab_index)
                .or_insert_with(|| (Vec::new(), choices));
            bucket.0.push(SnippetOccurrence {
                start_offset: entry.start_offset,
                length: entry.length,
                order: entry.order,
            });
        }

        if !has_zero {
            grouped.insert(
                0,
                (
                    vec![SnippetOccurrence {
                        start_offset: output.len(),
                        length: 0,
                        order,
                    }],
                    None,
                ),
            );
        }

        let mut keys: Vec<u32> = grouped.keys().copied().collect();
        keys.sort_by(|&a, &b| match (a, b) {
            (x, y) if x == y => std::cmp::Ordering::Equal,
            (0, _) => std::cmp::Ordering::Greater,
            (_, 0) => std::cmp::Ordering::Less,
            (x, y) => x.cmp(&y),
        });

        let tabstops = keys
            .into_iter()
            .filter_map(|idx| {
                grouped.remove(&idx).map(|(occs, choices)| SnippetTabstop {
                    index: idx,
                    occurrences: occs,
                    choices,
                })
            })
            .collect();

        ParsedSnippet {
            text: output,
            tabstops,
        }
    }

    /// Expands `snippet` at `doc`'s current selection/caret, preserving line indentation,
    /// and returns a session focused on the first non-zero tabstop (if any).
    pub fn start(doc: &mut TextDocument, snippet: &str, context: Option<&SnippetContext>) -> Self {
        doc.collapse_carets();
        let insert_pos = doc.selection_start();
        let line_text = doc.line_at(insert_pos.line);
        let limit = insert_pos.column.min(line_text.len());
        let leading = line_text[..limit]
            .bytes()
            .take_while(|b| *b == b' ' || *b == b'\t')
            .count();
        let line_indent = &line_text[..leading];

        let mut effective = context.cloned().unwrap_or_default();
        if effective.line_number.is_none() {
            effective.line_number = Some(insert_pos.line + 1);
        }

        let parsed = Self::parse(snippet, Some(&effective), line_indent);
        let base_offset = offset_of(doc, insert_pos);
        doc.insert(&parsed.text);

        let tabstops: Vec<SnippetTabstop> = parsed
            .tabstops
            .into_iter()
            .map(|stop| SnippetTabstop {
                index: stop.index,
                choices: stop.choices,
                occurrences: stop
                    .occurrences
                    .into_iter()
                    .map(|occ| SnippetOccurrence {
                        start_offset: base_offset + occ.start_offset,
                        length: occ.length,
                        order: occ.order,
                    })
                    .collect(),
            })
            .collect();

        let mut session = Self {
            tabstops,
            active_index: 0,
            active_occurrence_index: 0,
            active: false,
            syncing: false,
            prev_doc_len: doc_byte_len(doc),
            prev_caret_offset: offset_of(doc, doc.caret()),
            prev_prefix: String::new(),
            prev_suffix: String::new(),
        };

        if let Some(first) = session.tabstops.first() {
            if first.index != 0 {
                session.active = true;
                session.focus_tabstop(doc, 0);
            } else if let Some(&occ) = first.occurrences.first() {
                select_occurrence(doc, occ);
                session.active = false;
            }
        }

        session
    }

    /// Replaces `[replace_start..replace_end]` and expands `snippet` there, returning an active session if tabstops exist.
    pub fn start_replacing(
        doc: &mut TextDocument,
        replace_start: TextPosition,
        replace_end: TextPosition,
        snippet: &str,
        context: Option<&SnippetContext>,
    ) -> Self {
        doc.select(replace_start, replace_end);
        Self::start(doc, snippet, context)
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn active_index(&self) -> usize {
        self.active_index
    }

    pub fn active_occurrence_index(&self) -> usize {
        self.active_occurrence_index
    }

    pub fn tabstops(&self) -> &[SnippetTabstop] {
        &self.tabstops
    }

    pub fn active_tabstop(&self) -> Option<&SnippetTabstop> {
        self.active
            .then(|| self.tabstops.get(self.active_index))
            .flatten()
    }

    pub fn active_occurrence(&self) -> Option<&SnippetOccurrence> {
        self.active_tabstop()
            .and_then(|s| s.occurrences.get(self.active_occurrence_index))
    }

    /// Advances to the next tabstop (`Tab`), exiting cleanly on `$0`.
    pub fn next(&mut self, doc: &mut TextDocument) -> bool {
        if !self.active {
            return false;
        }
        let next = self.active_index + 1;
        if next >= self.tabstops.len() {
            self.cancel();
            return true;
        }
        if self.tabstops[next].index == 0 {
            if let Some(&occ) = self.tabstops[next].occurrences.first() {
                select_occurrence(doc, occ);
            }
            self.active = false;
            self.active_index = next;
            return true;
        }
        self.focus_tabstop(doc, next);
        true
    }

    /// Moves to the previous tabstop (`Shift+Tab`), clamping at the first tabstop.
    pub fn previous(&mut self, doc: &mut TextDocument) -> bool {
        if !self.active {
            return false;
        }
        let prev = self.active_index.saturating_sub(1);
        self.focus_tabstop(doc, prev);
        true
    }

    /// Cycles through the active tabstop's choice list if one exists.
    pub fn cycle_choice(&mut self, doc: &mut TextDocument, delta: i32) -> bool {
        if !self.active {
            return false;
        }
        let Some((choices, occ)) = self.active_tabstop().and_then(|stop| {
            stop.choices.as_ref().and_then(|c| {
                Some((
                    c.clone(),
                    *stop.occurrences.get(self.active_occurrence_index)?,
                ))
            })
        }) else {
            return false;
        };
        if choices.is_empty() {
            return false;
        }

        let current = doc.text_between(
            position_of(doc, occ.start_offset),
            position_of(doc, occ.end_offset()),
        );
        let current_idx = choices.iter().position(|c| c == &current);
        let len = choices.len() as isize;
        let next_idx = match current_idx {
            None => 0,
            Some(i) => ((i as isize + delta as isize).rem_euclid(len)) as usize,
        };
        let chosen = choices[next_idx].clone();

        let active_ti = self.active_index;
        let active_oi = self.active_occurrence_index;

        self.syncing = true;
        let old_end = occ.end_offset();
        let d = chosen.len() as isize - occ.length as isize;
        doc.apply_text_edit(&TextEdit {
            start: position_of(doc, occ.start_offset),
            end: position_of(doc, old_end),
            text: chosen.clone(),
        });
        self.shift_occurrences_after((active_ti, active_oi), d, Some(old_end));
        self.tabstops[active_ti].occurrences[active_oi].length = chosen.len();
        self.sync_mirrors(doc, active_ti, active_oi, &chosen);
        if let Some(updated_occ) = self
            .tabstops
            .get(active_ti)
            .and_then(|s| s.occurrences.get(active_oi))
            .copied()
        {
            select_occurrence(doc, updated_occ);
        }
        self.syncing = false;

        self.capture_tracking_state(doc);
        true
    }

    /// Ends the snippet session without modifying document text.
    pub fn cancel(&mut self) {
        self.active = false;
    }

    /// Verifies the caret/selection remains inside the active placeholder; exits cleanly otherwise.
    pub fn check_caret_bounds(&mut self, doc: &TextDocument) -> bool {
        if !self.active || self.syncing {
            return self.active;
        }
        let Some(&occ) = self.active_occurrence() else {
            self.cancel();
            return false;
        };
        if doc.has_extra_carets() {
            self.cancel();
            return false;
        }
        let sel_start = offset_of(doc, doc.selection_start());
        let sel_end = offset_of(doc, doc.selection_end());
        if sel_start < occ.start_offset || sel_end > occ.end_offset() {
            self.cancel();
            return false;
        }
        self.prev_caret_offset = offset_of(doc, doc.caret());
        true
    }

    /// Reacts to a document edit, updating mirrored occurrences simultaneously or exiting if
    /// the edit occurred outside the active placeholder.
    pub fn on_document_changed(&mut self, doc: &mut TextDocument) {
        if !self.active || self.syncing {
            return;
        }
        if doc.has_extra_carets() {
            self.cancel();
            return;
        }
        let Some(&occ) = self.active_occurrence() else {
            self.cancel();
            return;
        };

        let new_doc_len = doc_byte_len(doc);
        let delta = new_doc_len as isize - self.prev_doc_len as isize;
        let old_start = occ.start_offset;
        let old_end = occ.end_offset();
        let new_len_signed = occ.length as isize + delta;

        let caret_offset = offset_of(doc, doc.caret());
        let sel_start = offset_of(doc, doc.selection_start());
        let sel_end = offset_of(doc, doc.selection_end());

        // Distinguish Delete at the right boundary from Backspace inside the placeholder.
        let deleted_past_end = delta < 0
            && self.prev_caret_offset == old_end
            && caret_offset == self.prev_caret_offset
            && !doc.has_selection();

        if new_len_signed < 0 || deleted_past_end {
            self.cancel();
            return;
        }
        let new_len = new_len_signed as usize;
        if sel_start < old_start || sel_end > old_start + new_len {
            self.cancel();
            return;
        }

        if !matches_sample_before(doc, old_start, &self.prev_prefix)
            || !matches_sample_after(doc, old_start + new_len, &self.prev_suffix)
        {
            self.cancel();
            return;
        }

        let new_text = doc.text_between(
            position_of(doc, old_start),
            position_of(doc, old_start + new_len),
        );

        let active_ti = self.active_index;
        let active_oi = self.active_occurrence_index;
        self.shift_occurrences_after((active_ti, active_oi), delta, Some(old_end));
        self.tabstops[active_ti].occurrences[active_oi].length = new_len;

        self.sync_mirrors(doc, active_ti, active_oi, &new_text);
        self.capture_tracking_state(doc);
    }

    /// Returns highlight descriptors for all occurrences of the active tabstop.
    pub fn highlights(&self, doc: &TextDocument) -> Vec<SnippetHighlight> {
        let Some(stop) = self.active_tabstop() else {
            return Vec::new();
        };
        stop.occurrences
            .iter()
            .enumerate()
            .map(|(i, occ)| {
                let (start, end) = occ.position_range(doc);
                SnippetHighlight {
                    start,
                    end,
                    is_primary: i == self.active_occurrence_index,
                    is_empty: occ.length == 0,
                }
            })
            .collect()
    }

    fn focus_tabstop(&mut self, doc: &mut TextDocument, index: usize) {
        self.active_index = index;
        self.active_occurrence_index = 0;
        let Some(&occ) = self.tabstops.get(index).and_then(|s| s.occurrences.first()) else {
            self.cancel();
            return;
        };
        select_occurrence(doc, occ);
        self.capture_tracking_state(doc);
    }

    fn sync_mirrors(
        &mut self,
        doc: &mut TextDocument,
        stop_index: usize,
        primary_index: usize,
        new_text: &str,
    ) {
        let Some(stop) = self.tabstops.get(stop_index) else {
            return;
        };
        if stop.occurrences.len() <= 1 {
            return;
        }

        let primary_occ = stop.occurrences[primary_index];
        let caret_off = offset_of(doc, doc.caret());
        let anchor_off = offset_of(doc, doc.anchor());
        let rel_caret = caret_off.saturating_sub(primary_occ.start_offset);
        let rel_anchor = anchor_off.saturating_sub(primary_occ.start_offset);

        let mut mirrors: Vec<(usize, SnippetOccurrence, TextEdit)> = Vec::new();
        for (oi, &mirror) in stop.occurrences.iter().enumerate() {
            if oi == primary_index {
                continue;
            }
            let from = position_of(doc, mirror.start_offset);
            let to = position_of(doc, mirror.end_offset());
            let existing = doc.text_between(from, to);
            if existing != new_text {
                mirrors.push((
                    oi,
                    mirror,
                    TextEdit {
                        start: from,
                        end: to,
                        text: new_text.to_owned(),
                    },
                ));
            }
        }

        if mirrors.is_empty() {
            return;
        }

        // Apply descending by offset so shifting later occurrences never invalidates earlier edits.
        mirrors.sort_by(|a, b| b.1.start_offset.cmp(&a.1.start_offset));
        let edits: Vec<TextEdit> = mirrors.iter().map(|(_, _, e)| e.clone()).collect();

        self.syncing = true;
        if !doc.apply_edits(&edits) {
            self.syncing = false;
            self.cancel();
            return;
        }
        for (oi, mirror, _) in mirrors {
            let old_end = mirror.end_offset();
            let mirror_delta = new_text.len() as isize - mirror.length as isize;
            self.shift_occurrences_after((stop_index, oi), mirror_delta, Some(old_end));
            self.tabstops[stop_index].occurrences[oi].length = new_text.len();
        }
        let updated_primary = self.tabstops[stop_index].occurrences[primary_index];
        let new_caret = position_of(
            doc,
            updated_primary.start_offset + rel_caret.min(updated_primary.length),
        );
        let new_anchor = position_of(
            doc,
            updated_primary.start_offset + rel_anchor.min(updated_primary.length),
        );
        doc.set_caret(new_caret, new_anchor);
        self.syncing = false;
    }

    fn shift_occurrences_after(
        &mut self,
        edited_key: (usize, usize),
        delta: isize,
        previous_end: Option<usize>,
    ) {
        if delta == 0 {
            return;
        }
        let edited = self.tabstops[edited_key.0].occurrences[edited_key.1];
        let old_end = previous_end.unwrap_or_else(|| edited.end_offset());
        let new_end = edited.start_offset + (edited.length as isize + delta).max(0) as usize;

        for (ti, stop) in self.tabstops.iter_mut().enumerate() {
            for (oi, other) in stop.occurrences.iter_mut().enumerate() {
                if (ti, oi) == edited_key {
                    continue;
                }
                // Nested occurrence inside edited placeholder: keep clamped inside outer range.
                if other.start_offset >= edited.start_offset
                    && other.end_offset() <= old_end
                    && other.order > edited.order
                {
                    let clamped_start = other.start_offset.clamp(edited.start_offset, new_end);
                    let shifted_end = (other.end_offset() as isize + delta).max(0) as usize;
                    let clamped_end = shifted_end.clamp(clamped_start, new_end);
                    other.start_offset = clamped_start;
                    other.length = clamped_end.saturating_sub(clamped_start);
                    continue;
                }

                if other.start_offset > edited.start_offset
                    || (other.start_offset == edited.start_offset && other.order > edited.order)
                {
                    other.start_offset = (other.start_offset as isize + delta).max(0) as usize;
                }
            }
        }
    }

    fn capture_tracking_state(&mut self, doc: &TextDocument) {
        self.prev_doc_len = doc_byte_len(doc);
        self.prev_caret_offset = offset_of(doc, doc.caret());
        let Some(&occ) = self.active_occurrence() else {
            self.prev_prefix.clear();
            self.prev_suffix.clear();
            return;
        };

        let prefix_window_start = sample_start_before(doc, occ.start_offset, SAMPLE_CHARS);
        self.prev_prefix = if occ.start_offset > prefix_window_start {
            doc.text_between(
                position_of(doc, prefix_window_start),
                position_of(doc, occ.start_offset),
            )
        } else {
            String::new()
        };

        let suffix_window_end =
            sample_end_after(doc, occ.end_offset(), self.prev_doc_len, SAMPLE_CHARS);
        self.prev_suffix = if suffix_window_end > occ.end_offset() {
            doc.text_between(
                position_of(doc, occ.end_offset()),
                position_of(doc, suffix_window_end),
            )
        } else {
            String::new()
        };
    }
}

/* TextDocument UTF-8 byte & grapheme mapping helpers */

/// Total UTF-8 byte length of `doc` (with `\n` line separators).
pub fn doc_byte_len(doc: &TextDocument) -> usize {
    doc.byte_len()
}

/// Converts a [`TextPosition`] `(line, UTF-8 byte column)` to a document-wide UTF-8 byte offset.
pub fn offset_of(doc: &TextDocument, pos: TextPosition) -> usize {
    doc.offset_of(pos)
}

/// Converts a document-wide UTF-8 byte offset to a char-boundary-aligned [`TextPosition`].
pub fn position_of(doc: &TextDocument, byte_offset: usize) -> TextPosition {
    doc.position_of(byte_offset)
}

/// Converts a grapheme column on `line` into a UTF-8 byte column.
pub fn byte_of_grapheme_column(line: &str, grapheme_col: usize) -> usize {
    if line.is_ascii() {
        return line.len().min(grapheme_col);
    }
    for (idx, (byte_idx, _)) in line.grapheme_indices(true).enumerate() {
        if idx == grapheme_col {
            return byte_idx;
        }
    }
    line.len()
}

/// Converts a UTF-8 byte column on `line` into a grapheme column.
pub fn grapheme_column_of_byte(line: &str, byte_col: usize) -> usize {
    let clamped = clamp_char_boundary(line, byte_col.min(line.len()));
    if line.is_ascii() {
        return clamped;
    }
    line[..clamped].graphemes(true).count()
}

/// Snaps a document-wide UTF-8 byte offset backward to the nearest grapheme cluster boundary.
pub fn snap_byte_to_grapheme(doc: &TextDocument, byte_offset: usize) -> usize {
    let pos = position_of(doc, byte_offset);
    let g = doc.grapheme_column(pos);
    let snapped_col = byte_of_grapheme_column(doc.line_at(pos.line), g);
    offset_of(doc, TextPosition::new(pos.line, snapped_col))
}

fn clamp_char_boundary(s: &str, mut byte_col: usize) -> usize {
    byte_col = byte_col.min(s.len());
    while byte_col > 0 && !s.is_char_boundary(byte_col) {
        byte_col -= 1;
    }
    byte_col
}

fn select_occurrence(doc: &mut TextDocument, occ: SnippetOccurrence) {
    let start = position_of(doc, occ.start_offset);
    let end = position_of(doc, occ.end_offset());
    if occ.length == 0 {
        doc.move_to(start, false);
    } else {
        doc.select(start, end);
    }
}

fn sample_start_before(doc: &TextDocument, end_offset: usize, max_graphemes: usize) -> usize {
    let mut cur = end_offset;
    let mut remaining = max_graphemes;
    while cur > 0 && remaining > 0 {
        let pos = position_of(doc, cur);
        if pos.column == 0 {
            if pos.line == 0 {
                break;
            }
            cur -= 1; // newline
            remaining -= 1;
            continue;
        }
        let line = doc.line_at(pos.line);
        let mut prev_idx = 0usize;
        for (idx, _) in line[..pos.column].grapheme_indices(true) {
            prev_idx = idx;
        }
        cur -= pos.column - prev_idx;
        remaining -= 1;
    }
    cur
}

fn sample_end_after(
    doc: &TextDocument,
    start_offset: usize,
    doc_len: usize,
    max_graphemes: usize,
) -> usize {
    let mut cur = start_offset;
    let mut remaining = max_graphemes;
    while cur < doc_len && remaining > 0 {
        let pos = position_of(doc, cur);
        let line = doc.line_at(pos.line);
        if pos.column >= line.len() {
            if pos.line + 1 >= doc.line_count() {
                break;
            }
            cur += 1; // newline
            remaining -= 1;
            continue;
        }
        let next_len = line[pos.column..]
            .graphemes(true)
            .next()
            .map_or(0, str::len);
        if next_len == 0 {
            break;
        }
        cur += next_len;
        remaining -= 1;
    }
    cur
}

fn matches_sample_before(doc: &TextDocument, offset: usize, expected: &str) -> bool {
    if expected.is_empty() {
        return true;
    }
    if offset < expected.len() {
        return false;
    }
    let actual = doc.text_between(
        position_of(doc, offset - expected.len()),
        position_of(doc, offset),
    );
    actual == expected
}

fn matches_sample_after(doc: &TextDocument, offset: usize, expected: &str) -> bool {
    if expected.is_empty() {
        return true;
    }
    let doc_len = doc_byte_len(doc);
    if offset + expected.len() > doc_len {
        return false;
    }
    let actual = doc.text_between(
        position_of(doc, offset),
        position_of(doc, offset + expected.len()),
    );
    actual == expected
}

/* LSP Snippet Parser */

#[allow(clippy::too_many_arguments)]
fn parse_segment(
    bytes: &[u8],
    src: &str,
    pos: &mut usize,
    stop_at_brace: bool,
    output: &mut String,
    raw: &mut Vec<RawOccurrence>,
    order: &mut usize,
    context: Option<&SnippetContext>,
    line_indent: &str,
) {
    while *pos < bytes.len() {
        let b = bytes[*pos];
        if stop_at_brace && b == b'}' {
            *pos += 1;
            return;
        }

        if b == b'\\' && *pos + 1 < bytes.len() {
            let esc = bytes[*pos + 1];
            if matches!(esc, b'$' | b'}' | b'\\') {
                output.push(esc as char);
                *pos += 2;
                continue;
            }
        }

        if b == b'$' {
            if *pos + 1 >= bytes.len() {
                output.push('$');
                *pos += 1;
                continue;
            }
            let next = bytes[*pos + 1];
            if next == b'{' {
                let saved = *pos;
                *pos += 2;
                if try_parse_braced(bytes, src, pos, output, raw, order, context, line_indent) {
                    continue;
                }
                *pos = saved + 2;
                output.push_str("${");
                continue;
            }
            if next.is_ascii_digit() {
                *pos += 1;
                let index = read_digits(bytes, pos);
                let cur_order = *order;
                *order += 1;
                raw.push(RawOccurrence {
                    tab_index: index,
                    start_offset: output.len(),
                    length: 0,
                    default_text: None,
                    choices: None,
                    order: cur_order,
                });
                continue;
            }
            if is_var_start(next) {
                *pos += 1;
                let var_name = read_ident(bytes, src, pos);
                if let Some(value) = resolve_variable(var_name, context) {
                    append_with_indent(output, &value, line_indent);
                } else {
                    output.push('$');
                    output.push_str(var_name);
                }
                continue;
            }
            output.push('$');
            *pos += 1;
            continue;
        }

        let ch = src[*pos..].chars().next().unwrap();
        append_char_with_indent(output, ch, line_indent);
        *pos += ch.len_utf8();
    }
}

#[allow(clippy::too_many_arguments)]
fn try_parse_braced(
    bytes: &[u8],
    src: &str,
    pos: &mut usize,
    output: &mut String,
    raw: &mut Vec<RawOccurrence>,
    order: &mut usize,
    context: Option<&SnippetContext>,
    line_indent: &str,
) -> bool {
    if *pos >= bytes.len() {
        return false;
    }

    if bytes[*pos].is_ascii_digit() {
        let index = read_digits(bytes, pos);
        if *pos >= bytes.len() {
            let cur_order = *order;
            *order += 1;
            raw.push(RawOccurrence {
                tab_index: index,
                start_offset: output.len(),
                length: 0,
                default_text: None,
                choices: None,
                order: cur_order,
            });
            return true;
        }

        let delim = bytes[*pos];
        if delim == b'}' {
            *pos += 1;
            let cur_order = *order;
            *order += 1;
            raw.push(RawOccurrence {
                tab_index: index,
                start_offset: output.len(),
                length: 0,
                default_text: None,
                choices: None,
                order: cur_order,
            });
            return true;
        }

        if delim == b':' {
            *pos += 1;
            let my_order = *order;
            *order += 1;
            let start = output.len();
            let slot = raw.len();
            raw.push(RawOccurrence {
                tab_index: index,
                start_offset: start,
                length: 0,
                default_text: None,
                choices: None,
                order: my_order,
            });
            parse_segment(
                bytes,
                src,
                pos,
                true,
                output,
                raw,
                order,
                context,
                line_indent,
            );
            let len = output.len() - start;
            let default_text = output[start..start + len].to_owned();
            raw[slot] = RawOccurrence {
                tab_index: index,
                start_offset: start,
                length: len,
                default_text: Some(default_text),
                choices: None,
                order: my_order,
            };
            return true;
        }

        if delim == b'|' {
            *pos += 1;
            let choices = parse_choices(bytes, src, pos);
            let first = choices.first().cloned().unwrap_or_default();
            let start = output.len();
            append_with_indent(output, &first, line_indent);
            let len = output.len() - start;
            let cur_order = *order;
            *order += 1;
            raw.push(RawOccurrence {
                tab_index: index,
                start_offset: start,
                length: len,
                default_text: Some(first),
                choices: Some(choices),
                order: cur_order,
            });
            return true;
        }

        return false;
    }

    if is_var_start(bytes[*pos]) {
        let var_name = read_ident(bytes, src, pos);
        let mut fallback: Option<String> = None;
        if *pos < bytes.len() && bytes[*pos] == b':' {
            *pos += 1;
            let mut fb = String::new();
            let mut dummy_raw = Vec::new();
            let mut dummy_order = 0usize;
            parse_segment(
                bytes,
                src,
                pos,
                true,
                &mut fb,
                &mut dummy_raw,
                &mut dummy_order,
                context,
                "",
            );
            fallback = Some(fb);
        } else if *pos < bytes.len() && bytes[*pos] == b'}' {
            *pos += 1;
        } else if *pos < bytes.len() {
            return false;
        }

        if let Some(resolved) = resolve_variable(var_name, context).filter(|s| !s.is_empty()) {
            append_with_indent(output, &resolved, line_indent);
        } else if let Some(fb) = fallback {
            append_with_indent(output, &fb, line_indent);
        }
        return true;
    }

    false
}

fn parse_choices(bytes: &[u8], src: &str, pos: &mut usize) -> Vec<String> {
    let mut choices = Vec::new();
    let mut current = String::new();
    while *pos < bytes.len() {
        let b = bytes[*pos];
        if b == b'\\' && *pos + 1 < bytes.len() {
            let esc = bytes[*pos + 1];
            if matches!(esc, b',' | b'|' | b'\\' | b'}' | b'$') {
                current.push(esc as char);
                *pos += 2;
                continue;
            }
        }
        if b == b',' {
            choices.push(std::mem::take(&mut current));
            *pos += 1;
            continue;
        }
        if b == b'|' {
            choices.push(std::mem::take(&mut current));
            *pos += 1;
            if *pos < bytes.len() && bytes[*pos] == b'}' {
                *pos += 1;
            }
            return choices;
        }
        let ch = src[*pos..].chars().next().unwrap();
        current.push(ch);
        *pos += ch.len_utf8();
    }
    if !current.is_empty() {
        choices.push(current);
    }
    choices
}

fn read_digits(bytes: &[u8], pos: &mut usize) -> u32 {
    let mut value = 0u32;
    while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
        value = value
            .saturating_mul(10)
            .saturating_add((bytes[*pos] - b'0') as u32);
        *pos += 1;
    }
    value
}

fn is_var_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_var_part(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn read_ident<'a>(bytes: &[u8], src: &'a str, pos: &mut usize) -> &'a str {
    let start = *pos;
    while *pos < bytes.len() && is_var_part(bytes[*pos]) {
        *pos += 1;
    }
    &src[start..*pos]
}

fn resolve_variable(name: &str, context: Option<&SnippetContext>) -> Option<String> {
    let (year, month, day) = context.and_then(|c| c.date).unwrap_or((1970, 1, 1));
    match name {
        "TM_FILENAME" => Some(
            context
                .and_then(|c| c.file_path.as_deref())
                .and_then(|p| Path::new(p).file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        ),
        "TM_FILENAME_BASE" => Some(
            context
                .and_then(|c| c.file_path.as_deref())
                .and_then(|p| Path::new(p).file_stem())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        ),
        "TM_FILEPATH" => Some(
            context
                .and_then(|c| c.file_path.clone())
                .unwrap_or_default(),
        ),
        "TM_LINE_NUMBER" => Some(context.and_then(|c| c.line_number).unwrap_or(1).to_string()),
        "TM_LINE_INDEX" => Some(
            context
                .and_then(|c| c.line_number)
                .unwrap_or(1)
                .saturating_sub(1)
                .to_string(),
        ),
        "CLIPBOARD" => Some(
            context
                .and_then(|c| c.clipboard.clone())
                .unwrap_or_default(),
        ),
        "CURRENT_YEAR" => Some(format!("{year:04}")),
        "CURRENT_YEAR_SHORT" => Some(format!("{:02}", year.rem_euclid(100))),
        "CURRENT_MONTH" => Some(format!("{month:02}")),
        "CURRENT_DATE" => Some(format!("{day:02}")),
        _ => None,
    }
}

fn append_with_indent(output: &mut String, text: &str, line_indent: &str) {
    if line_indent.is_empty() || !text.contains('\n') {
        output.push_str(text);
        return;
    }
    for ch in text.chars() {
        append_char_with_indent(output, ch, line_indent);
    }
}

fn append_char_with_indent(output: &mut String, ch: char, line_indent: &str) {
    output.push(ch);
    if ch == '\n' && !line_indent.is_empty() {
        output.push_str(line_indent);
    }
}
