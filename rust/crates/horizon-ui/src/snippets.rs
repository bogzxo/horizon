//! Snippets, the templates of VS Code and of language servers, and the places in them that are filled in one after the other.

use std::collections::HashMap;

use horizon_text::{TextDocument, TextEdit, TextPosition, TextSelection};
use unicode_segmentation::UnicodeSegmentation;

mod parse;
mod transform;
mod variables;
use parse::{Parsed, Parser};
use transform::Transform;
use variables::Place;
pub use variables::{SnippetContext, SnippetTime};

const SAMPLE_CHARS: usize = 8;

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

/// Visual highlight descriptor for an occurrence of the active tabstop in `CodeEditor`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnippetHighlight {
    pub start: TextPosition,
    pub end: TextPosition,
    pub is_primary: bool,
    pub is_empty: bool,
}

/// A snippet that was written and whose places are being filled in.
///
/// A snippet has `$0`, `$1`, `${1:placeholder}` with others inside it, the same place several times, lists to choose from
/// (`${1|a,b|}`), the variables of VS Code with a default (`${TM_SELECTED_TEXT:$1}`), and transforms of both
/// (`${1/(.*)/${1:/upcase}/}`). `\$`, `\}` and `\\` stand for the sign itself.
///
/// With several carets it is written at each of them. The keyboard goes to the places of one, the same places of the others
/// take over what is typed, and in the end there is a caret at each again.
#[derive(Clone, Debug)]
pub struct SnippetSession {
    tabstops: Vec<SnippetTabstop>,
    /// What the places write that repeat another one in a changed form, by the order of the place.
    transforms: HashMap<usize, Transform>,
    /// The order of the first place at each caret.
    copies: Vec<usize>,
    active_index: usize,
    active_occurrence_index: usize,
    active: bool,
    syncing: bool,
    prev_doc_len: usize,
    prev_caret_offset: usize,
    prev_text: String,
    prev_selected: bool,
    prev_prefix: String,
    prev_suffix: String,
}

/// What a snippet replaces at one caret.
struct Target {
    start: TextPosition,
    end: TextPosition,
    caret: TextPosition,
    /// What it can put something around.
    selected: String,
    /// The caret that the keyboard goes on from.
    is_main: bool,
}

impl SnippetSession {
    /// Expands `snippet` at each selection or caret of `doc`, preserving line indentation,
    /// and returns a session focused on the first non-zero tabstop (if any). `$TM_SELECTED_TEXT` in it is what was selected.
    pub fn start(doc: &mut TextDocument, snippet: &str, context: &SnippetContext) -> Self {
        let around = snippet.contains("TM_SELECTED_TEXT");
        let every = doc.selections();
        let last = every.len() - 1;
        let target = |(index, at): (usize, &TextSelection)| {
            let (mut start, mut end, mut caret) = (at.start(), at.end(), at.caret);
            if around {
                (start, end) = without_indentation(doc, start, end);
                caret = end;
            }
            let selected = doc.text_between(start, end);
            Target { start, end, caret, selected, is_main: index == last }
        };
        let targets = every.iter().enumerate().map(target).collect();
        Self::expand(doc, snippet, context, targets)
    }

    fn expand(doc: &mut TextDocument, snippet: &str, context: &SnippetContext, mut targets: Vec<Target>) -> Self {
        targets.sort_by_key(|target| (target.start, target.end));
        let parse = |(index, target): (usize, &Target)| {
            let place = Place::of(doc, target.caret, target.selected.clone(), index);
            let line_text = doc.line_at(target.start.line);
            let limit = target.start.column.min(line_text.len());
            let leading = line_text[..limit]
                .bytes()
                .take_while(|b| *b == b' ' || *b == b'\t')
                .count();
            let variables = |name: &str| variables::value_of(name, context, &place);
            Parser { snippet, variables: &variables, indent: &line_text[..leading], step: doc.indent() }.parse()
        };
        let texts: Vec<Parsed> = targets.iter().enumerate().map(parse).collect();
        let edits: Vec<TextEdit> = targets
            .iter()
            .zip(&texts)
            .map(|(target, parsed)| TextEdit { start: target.start, end: target.end, text: parsed.text.clone() })
            .collect();
        let starts = doc.replace_each(&edits);
        if starts.is_none() && targets.len() > 1 {
            // Carets that are so close that what they replace overlaps.
            targets.retain(|target| target.is_main);
            return Self::expand(doc, snippet, context, targets);
        }
        doc.collapse_carets();

        let main = targets.iter().position(|target| target.is_main).unwrap_or(0);
        let mut tabstops: Vec<SnippetTabstop> = Vec::new();
        let mut transforms = HashMap::new();
        let mut copies = Vec::with_capacity(targets.len());
        let mut order = 0;
        for (parsed, start) in texts.into_iter().zip(starts.unwrap_or_default()) {
            let first = order;
            copies.push(first);
            transforms.extend(parsed.transforms.into_iter().map(|(order, transform)| (first + order, transform)));
            for mut stop in parsed.tabstops {
                order += stop.occurrences.len();
                for place in &mut stop.occurrences {
                    place.start_offset += start;
                    place.order += first;
                }
                match tabstops.iter_mut().find(|known| known.index == stop.index) {
                    Some(known) => {
                        // The keyboard goes to the first of them.
                        let at = if copies.len() - 1 == main { 0 } else { known.occurrences.len() };
                        known.occurrences.splice(at..at, stop.occurrences);
                    }
                    None => tabstops.push(stop),
                }
            }
        }
        tabstops.sort_by_key(|stop| stop.index.checked_sub(1).unwrap_or(u32::MAX));

        let mut session = Self {
            tabstops,
            transforms,
            copies,
            active_index: 0,
            active_occurrence_index: 0,
            active: false,
            syncing: false,
            prev_doc_len: doc_byte_len(doc),
            prev_caret_offset: offset_of(doc, doc.caret()),
            prev_text: String::new(),
            prev_selected: false,
            prev_prefix: String::new(),
            prev_suffix: String::new(),
        };

        if let Some(first) = session.tabstops.first() {
            if first.index != 0 {
                session.active = true;
                session.focus_tabstop(doc, 0);
            } else {
                session.finish(doc, 0);
            }
        }

        session
    }

    /// Replaces `[replace_start..replace_end]` and expands `snippet` there, returning an active session if tabstops exist.
    /// The other carets get it in the place of the same word.
    pub fn start_replacing(
        doc: &mut TextDocument,
        replace_start: TextPosition,
        replace_end: TextPosition,
        snippet: &str,
        context: &SnippetContext,
    ) -> Self {
        // That is the word the snippet was found by, and nothing that somebody selected.
        let target = |(start, end), is_main| Target { start, end, caret: end, selected: String::new(), is_main };
        let others = doc.same_at_other_carets(replace_start, replace_end);
        let mut targets: Vec<Target> = others.into_iter().map(|range| target(range, false)).collect();
        targets.push(target((replace_start, replace_end), true));
        Self::expand(doc, snippet, context, targets)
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
            self.finish(doc, next);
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
        self.prev_selected = doc.has_selection();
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

    /// Which of the carets a place belongs to.
    fn copy_of(&self, place: &SnippetOccurrence) -> usize {
        self.copies.partition_point(|first| *first <= place.order)
    }

    /// Ends it at the last place, with a caret wherever it was written.
    fn finish(&mut self, doc: &mut TextDocument, index: usize) {
        self.active = false;
        self.active_index = index;
        let mut ends: Vec<SnippetOccurrence> = Vec::new();
        for place in &self.tabstops[index].occurrences {
            if ends.iter().all(|end| self.copy_of(end) != self.copy_of(place)) {
                ends.push(*place);
            }
        }
        let Some((&main, others)) = ends.split_first() else { return };
        select_occurrence(doc, main);
        let others: Vec<TextSelection> = others
            .iter()
            .map(|place| {
                let (start, end) = place.position_range(doc);
                TextSelection::new(end, start)
            })
            .collect();
        doc.set_extra_carets(others);
    }

    fn focus_tabstop(&mut self, doc: &mut TextDocument, index: usize) {
        self.active_index = index;
        let places = self.tabstops.get(index).map_or(&[][..], |stop| &stop.occurrences[..]);
        // Not in one that repeats another in a changed form.
        self.active_occurrence_index = places.iter().position(|place| !self.transforms.contains_key(&place.order)).unwrap_or(0);
        let Some(&occ) = places.get(self.active_occurrence_index) else {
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

        let text_at = |place: &SnippetOccurrence| {
            let (from, to) = place.position_range(doc);
            doc.text_between(from, to)
        };
        // What it says at each caret now. It can be another text there, such as what was selected at that caret.
        let own = |text: String| {
            if self.prev_selected { new_text.to_owned() } else { changed_alike(&self.prev_text, new_text, &text) }
        };
        let mut says: HashMap<usize, String> = HashMap::from([(self.copy_of(&primary_occ), new_text.to_owned())]);
        for place in stop.occurrences.iter().filter(|place| !self.transforms.contains_key(&place.order)) {
            says.entry(self.copy_of(place)).or_insert_with(|| own(text_at(place)));
        }
        let mut mirrors: Vec<(usize, SnippetOccurrence, TextEdit)> = Vec::new();
        for (oi, &mirror) in stop.occurrences.iter().enumerate() {
            if oi == primary_index {
                continue;
            }
            let says = says.get(&self.copy_of(&mirror)).map_or(new_text, String::as_str);
            let text = self.transforms.get(&mirror.order).map_or_else(|| says.to_owned(), |transform| transform.apply(says));
            if text_at(&mirror) != text {
                let (start, end) = mirror.position_range(doc);
                mirrors.push((oi, mirror, TextEdit { start, end, text }));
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
        for (oi, mirror, edit) in mirrors {
            let old_end = mirror.end_offset();
            let mirror_delta = edit.text.len() as isize - mirror.length as isize;
            self.shift_occurrences_after((stop_index, oi), mirror_delta, Some(old_end));
            self.tabstops[stop_index].occurrences[oi].length = edit.text.len();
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
        self.prev_selected = doc.has_selection();
        let Some(&occ) = self.active_occurrence() else {
            self.prev_text.clear();
            self.prev_prefix.clear();
            self.prev_suffix.clear();
            return;
        };
        let (from, to) = occ.position_range(doc);
        self.prev_text = doc.text_between(from, to);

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

/// What `own` becomes when `before` was changed to `now` at another caret. What was added to that one or taken from its end is
/// added or taken here too, and any other change is made to be the same.
fn changed_alike(before: &str, now: &str, own: &str) -> String {
    if own == before {
        return now.to_owned();
    }
    if let Some(added) = now.strip_prefix(before) {
        return format!("{own}{added}");
    }
    if let Some(added) = now.strip_suffix(before) {
        return format!("{added}{own}");
    }
    let Some(taken) = before.strip_prefix(now) else { return now.to_owned() };
    let keeps = own.chars().count().saturating_sub(taken.chars().count());
    own.chars().take(keeps).collect()
}

/// Lines that were selected as a whole keep what stands before the first of them and the break after the last, so what is put around them is
/// in line with them.
fn without_indentation(doc: &TextDocument, mut start: TextPosition, mut end: TextPosition) -> (TextPosition, TextPosition) {
    let whole = (start, end);
    if end.line > start.line && end.column == 0 {
        end = TextPosition::new(end.line - 1, doc.line_at(end.line - 1).len());
    }
    let line = doc.line_at(start.line);
    let text = line.len() - line.trim_start().len();
    if text < line.len() {
        start.column = start.column.max(text);
    }
    if start < end { (start, end) } else { whole }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: usize, column: usize) -> TextPosition {
        TextPosition::new(line, column)
    }

    #[test]
    fn a_snippet_goes_around_the_lines_that_are_selected() {
        let mut doc = TextDocument::from_text("fn a() {\n    one();\n    two();\n}\n");
        doc.set_indent("    ");
        // As a press on the line numbers selects them.
        doc.select(at(1, 0), at(3, 0));
        let snippet = "if ${1:true} {\n\t$TM_SELECTED_TEXT\n}";
        let session = SnippetSession::start(&mut doc, snippet, &SnippetContext::default());
        assert_eq!(doc.text(), "fn a() {\n    if true {\n        one();\n        two();\n    }\n}\n");
        assert!(session.is_active());
        assert_eq!(doc.selected_text(), "true");
        doc.undo();
        assert_eq!(doc.text(), "fn a() {\n    one();\n    two();\n}\n");
    }

    #[test]
    fn a_place_in_another_form_follows_what_is_typed() {
        let mut doc = TextDocument::new();
        // The changed one comes first, and the keyboard still goes to the other.
        let snippet = "${1/(.*)/${1:/pascalcase}/}: ${1:name};";
        let mut session = SnippetSession::start(&mut doc, snippet, &SnippetContext::default());
        assert_eq!((doc.text().as_str(), doc.selected_text().as_str()), ("Name: name;", "name"));
        for (typed, expected) in [("b", "B: b;"), ("i", "Bi: bi;"), ("_", "Bi: bi_;"), ("g", "BiG: bi_g;")] {
            doc.insert(typed);
            session.on_document_changed(&mut doc);
            assert_eq!(doc.text(), expected);
        }
        assert!(session.next(&mut doc));
        assert_eq!(doc.caret(), at(0, 10));
    }

    #[test]
    fn a_snippet_is_written_at_every_caret() {
        let mut doc = TextDocument::from_text("a\n  b\n");
        doc.select(at(0, 0), at(0, 1));
        doc.set_extra_carets([TextSelection::new(at(1, 3), at(1, 2))]);
        let snippet = "$CURSOR_NUMBER(${1:$TM_SELECTED_TEXT}, ${2:x}, $1)$0;";
        let mut session = SnippetSession::start(&mut doc, snippet, &SnippetContext::default());
        assert_eq!(doc.text(), "1(a, x, a);\n  2(b, x, b);\n");
        assert_eq!(doc.selected_text(), "a");
        // Behind the text and not over it, so what the other one says stays.
        doc.move_to(at(0, 3), false);
        assert!(session.check_caret_bounds(&doc));
        for (typed, expected) in [("c", "1(ac, x, ac);\n  2(bc, x, bc);\n"), ("d", "1(acd, x, acd);\n  2(bcd, x, bcd);\n")] {
            doc.insert(typed);
            session.on_document_changed(&mut doc);
            assert_eq!(doc.text(), expected);
        }
        doc.backspace();
        session.on_document_changed(&mut doc);
        assert!(session.next(&mut doc));
        doc.insert("y");
        session.on_document_changed(&mut doc);
        assert_eq!(doc.text(), "1(ac, y, ac);\n  2(bc, y, bc);\n");
        assert!(session.next(&mut doc));
        assert!(!session.is_active());
        doc.insert("!");
        assert_eq!(doc.text(), "1(ac, y, ac)!;\n  2(bc, y, bc)!;\n");
    }

    /// Two texts that differ are the same after something was typed over one of them.
    #[test]
    fn what_is_typed_over_a_place_goes_to_every_caret() {
        let mut doc = TextDocument::from_text("name value");
        doc.select(at(0, 0), at(0, 4));
        doc.set_extra_carets([TextSelection::new(at(0, 10), at(0, 5))]);
        let mut session = SnippetSession::start(&mut doc, "<${1:$TM_SELECTED_TEXT}>", &SnippetContext::default());
        assert_eq!(doc.text(), "<name> <value>");
        doc.insert("n");
        session.on_document_changed(&mut doc);
        assert_eq!(doc.text(), "<n> <n>");
    }

    /// The word that finds a snippet is replaced by it, and it was never selected.
    #[test]
    fn a_suggestion_puts_nothing_around_its_own_word() {
        let mut doc = TextDocument::from_text("try");
        let snippet = "try { ${TM_SELECTED_TEXT:$1} }";
        SnippetSession::start_replacing(&mut doc, at(0, 0), at(0, 3), snippet, &SnippetContext::default());
        assert_eq!((doc.text().as_str(), doc.caret()), ("try {  }", at(0, 6)));
    }
}
