//! Revision-bound edits. A single insertion at the caret uses the service ghost renderer.
use super::*;
use crate::editor_services::InlineCompletion;
use horizon_text::TextEdit;
#[derive(Debug)]
pub(super) struct Prediction {
    pub(super) rows: std::collections::BTreeMap<usize, Vec<(usize, usize)>>,
    edits: Vec<TextEdit>,
    after: Option<TextPosition>,
    version: u64,
    ghost: bool,
    closers: String,
}
impl CodeEditor {
    fn preview_rows(
        edits: &[TextEdit],
        ghost: bool,
    ) -> std::collections::BTreeMap<usize, Vec<(usize, usize)>> {
        let mut rows = std::collections::BTreeMap::<usize, Vec<_>>::new();
        for (i, e) in edits.iter().enumerate() {
            if !e.text.contains('\n') {
                continue;
            }
            let before =
                !ghost && e.start == e.end && e.start.column == 0 && e.text.ends_with('\n');
            let target = rows.entry(e.end.line).or_default();
            if !ghost && (before || e.start != e.end || !e.text.starts_with('\n')) {
                target.push((i, 0));
            }
            for (offset, _) in e.text.match_indices('\n') {
                if !before || offset + 1 < e.text.len() {
                    target.push((i, offset + 1));
                }
            }
        }
        for entries in rows.values_mut() {
            entries.sort_by_key(|(i, _)| !Self::before_source(&edits[*i], ghost));
        }
        rows
    }
    fn before_source(e: &TextEdit, ghost: bool) -> bool {
        !ghost && e.start == e.end && e.start.column == 0 && e.text.ends_with('\n')
    }
    pub(super) fn predicted_above(&self, line: usize) -> usize {
        if self.prediction_rows(line) == 0 {
            return 0;
        }
        let p = self.prediction.as_ref().unwrap();
        p.rows[&line]
            .iter()
            .take_while(|(i, _)| Self::before_source(&p.edits[*i], p.ghost))
            .count()
    }
    pub(super) fn inline_diffs(
        &self,
        line: usize,
        start: usize,
        end: usize,
    ) -> impl Iterator<Item = &TextEdit> {
        let show = !self.prediction_marked()
            && self.services.completions().is_empty()
            && self.prediction_text().is_none();
        let last = self.doc.line_at(line).len() == end;
        self.prediction_edits()
            .filter(|_| show)
            .unwrap_or_default()
            .iter()
            .filter(move |e| {
                e.end.line == line
                    && e.end.column >= start
                    && (e.end.column < end || e.end.column == end && last)
                    && !e.text.is_empty()
                    && !e.text.contains('\n')
            })
    }
    // A server may send a whole-file replacement around unchanged suggestions.
    // Narrow each edit to its changed graphemes and keep unambiguous, unchanged
    // predicted spans as anchors between remote changes.
    fn shared_changes(&self, edits: &[TextEdit]) -> Option<Vec<TextEdit>> {
        if !self.doc.can_apply_edits(edits) {
            return None;
        }
        let mut out = Vec::new();
        let pending = self.prediction_edits().unwrap_or_default();
        for e in edits {
            let old = self.doc.text_between(e.start, e.end);
            let new = e.text.replace("\r\n", "\n").replace('\r', "\n");
            if old == new {
                continue;
            }
            let base = self.doc.offset_of(e.start);
            let mut a = 0;
            let mut b = 0;
            let mut piece = |from: usize, to: usize, replacement: &str| {
                let source = &old[from..to];
                if source == replacement {
                    return;
                }
                let same = |x: &str, y: &str| x == y;
                let prefix = source
                    .graphemes(true)
                    .zip(replacement.graphemes(true))
                    .take_while(|(x, y)| same(x, y))
                    .map(|(x, _)| x.len())
                    .sum::<usize>();
                let suffix = source[prefix..]
                    .graphemes(true)
                    .rev()
                    .zip(replacement[prefix..].graphemes(true).rev())
                    .take_while(|(x, y)| same(x, y))
                    .map(|(x, _)| x.len())
                    .sum::<usize>();
                out.push(TextEdit {
                    start: self.doc.position_of(base + from + prefix),
                    end: self.doc.position_of(base + to - suffix),
                    text: replacement[prefix..replacement.len() - suffix].into(),
                });
            };
            for p in pending
                .iter()
                .filter(|p| p.start >= e.start && p.end <= e.end && p.start < p.end)
            {
                let start = self.doc.offset_of(p.start) - base;
                let end = self.doc.offset_of(p.end) - base;
                let target = &old[start..end];
                if let Some(next) = new.find(target)
                    && next >= b
                    && new.rfind(target) == Some(next)
                    && old.find(target) == Some(start)
                    && old.rfind(target) == Some(start)
                {
                    piece(a, start, &new[b..next]);
                    a = end;
                    b = next + target.len();
                }
            }
            piece(a, old.len(), &new[b..]);
        }
        Some(out)
    }
    /// Rebase against the actual changed spans, cancelling on conflicting writes.

    pub fn apply_shared_edits(&mut self, edits: &[TextEdit]) -> bool {
        self.prepare_inlays();
        if edits.is_empty() {
            return true;
        }
        let narrowed;
        let edits = if self.prediction_edits().is_some() {
            let Some(changes) = self.shared_changes(edits) else {
                return false;
            };
            if changes.is_empty() {
                return true;
            }
            narrowed = changes;
            if self.doc.can_apply_edits(&narrowed) {
                &narrowed[..]
            } else {
                edits
            }
        } else {
            edits
        };
        let keep = self.prediction_edits().is_some_and(|pending| {
            pending.iter().all(|p| {
                edits.iter().all(|e| {
                    (e.end <= p.start && e.start < p.start)
                        || (e.start == p.start && e.start == e.end && p.start != p.end)
                        || e.start > p.end
                        || (e.start == p.end && p.start != p.end)
                })
            })
        });
        if !self.doc.apply_edits(edits) {
            return false;
        }
        if keep && let Some(p) = self.prediction.as_mut() {
            // Work backwards so all source coordinates remain valid until used.
            let mut changes: Vec<_> = edits.iter().collect();
            changes.sort_by_key(|e| std::cmp::Reverse((e.start, e.end)));
            for e in changes {
                let text = e.text.replace("\r\n", "\n").replace('\r', "\n");
                let lines = text.matches('\n').count();
                let tail = text.rsplit('\n').next().unwrap().len();
                let map = |pos: &mut TextPosition| {
                    if *pos < e.start {
                        return;
                    }
                    let end_col = if lines == 0 {
                        e.start.column + tail
                    } else {
                        tail
                    };
                    if pos.line <= e.end.line {
                        pos.column = end_col + pos.column.saturating_sub(e.end.column);
                        pos.line = e.start.line + lines;
                    } else {
                        pos.line = pos.line - e.end.line + e.start.line + lines;
                    }
                };
                for pending in &mut p.edits {
                    if pending.start >= e.end {
                        map(&mut pending.start);
                        map(&mut pending.end);
                    }
                }
                if let Some(at) = &mut p.after {
                    map(at);
                }
            }
            p.version = self.doc.version();
            p.rows = Self::preview_rows(&p.edits, p.ghost);
            if !self.doc.can_apply_edits(&p.edits) {
                self.clear_prediction();
            }
            self.refresh_prediction();
        } else {
            self.clear_prediction();
        }
        self.sync_snippet_after_edit();
        self.services.cancel_stale(&self.doc);
        self.reconcile_folds();
        self.ensure_highlight();
        true
    }
    pub fn set_prediction(
        &mut self,
        mut edits: Vec<TextEdit>,
        after: Option<TextPosition>,
    ) -> bool {
        if self.read_only || edits.is_empty() || !self.doc.can_apply_edits(&edits) {
            return false;
        }
        if self.prediction.take().is_some_and(|p| p.ghost) {
            self.services.set_inline_completion(None);
        }
        edits.sort_by_key(|e| (e.start, e.end));
        for e in &mut edits {
            e.text = e.text.replace("\r\n", "\n").replace('\r', "\n");
        }
        let ghost = edits.len() == 1
            && edits[0].start == self.doc.caret()
            && edits[0].start == edits[0].end
            && !self.doc.has_selection()
            && (!edits[0].text.contains('\n')
                || self.doc.line_at(edits[0].start.line)[edits[0].start.column..]
                    .trim()
                    .is_empty());
        if ghost && !self.prediction_marked() {
            self.services.set_inline_completion(Some(InlineCompletion {
                text: edits[0].text.clone(),
                range: None,
            }));
        }
        self.prediction = Some(Prediction {
            rows: Self::preview_rows(&edits, ghost),
            edits,
            after,
            version: self.doc.version(),
            ghost,
            closers: String::new(),
        });
        true
    }
    pub fn clear_prediction(&mut self) {
        if let Some(p) = self.prediction.take() {
            if p.ghost {
                self.services.set_inline_completion(None);
            }
            if let Some(cb) = &mut self.on_prediction_ended {
                cb(false);
            }
        }
    }
    pub(super) fn prediction_marked(&self) -> bool {
        self.prediction_subtle && !self.prediction_peeking
    }
    pub fn set_prediction_subtle(&mut self, subtle: bool) {
        self.prediction_subtle = subtle;
        self.update_ghost();
    }
    pub fn set_prediction_peeking(&mut self, peek: bool) {
        self.prediction_peeking = peek;
        self.update_ghost();
    }
    fn update_ghost(&mut self) {
        if let Some(text) = self.prediction_text() {
            let item = (!self.prediction_marked()).then(|| InlineCompletion {
                text: text.to_owned(),
                range: None,
            });
            self.services.set_inline_completion(item);
        }
    }
    pub fn prediction_edits(&self) -> Option<&[TextEdit]> {
        self.prediction
            .as_ref()
            .filter(|p| {
                !self.read_only
                    && p.version == self.doc.version()
                    && (!p.ghost
                        || (p.edits[0].start == self.doc.caret() && !self.doc.has_selection()))
            })
            .map(|p| p.edits.as_slice())
    }
    pub fn prediction_text(&self) -> Option<&str> {
        let edits = self.prediction_edits()?;
        self.prediction
            .as_ref()?
            .ghost
            .then(|| edits[0].text.as_str())
    }
    pub(super) fn refresh_prediction(&mut self) {
        if self.prediction.is_some() && self.prediction_edits().is_none() {
            self.clear_prediction();
        }
    }
    pub fn type_character(&mut self, ch: char) {
        self.prepare_inlays();
        if self.read_only {
            return;
        }
        if self.modal_input(ch) {
            self.sync_inlays();
            return;
        }
        self.refresh_prediction();
        let matches = self.prediction_text().is_some_and(|s| s.starts_with(ch));
        let before = self.doc.caret();
        let version = self.doc.version();
        self.edit_linked(|doc| doc.type_char(ch));
        if ch == '>' && let Some((script, html)) = self.has_tags() {
            self.doc.close_tag(script, html);
        }
        self.sync_inlays();
        if matches && let Some(mut p) = self.prediction.take() {
            let at = self.doc.caret();
            let e = &mut p.edits[0];
            e.text.drain(..ch.len_utf8());
            if self.doc.version() == version && p.closers.starts_with(ch) {
                p.closers.drain(..ch.len_utf8());
            } else if self.doc.close_pairs()
                && before.line == at.line
                && let Some(close) = match ch {
                    '(' => Some(')'),
                    '[' => Some(']'),
                    '{' => Some('}'),
                    '\'' | '"' | '`' => Some(ch),
                    _ => None,
                }
                && self.doc.line_at(at.line)[at.column..].starts_with(close)
            {
                p.closers.insert(0, close);
            }
            e.start = at;
            e.end = at;
            p.version = self.doc.version();
            if e.text.is_empty() {
                self.services.set_inline_completion(None);
                if let Some(cb) = &mut self.on_prediction_ended {
                    cb(true);
                }
            } else {
                p.rows = Self::preview_rows(&p.edits, true);
                self.prediction = Some(p);
                self.update_ghost();
                if let Some(cb) = &mut self.on_prediction_typed_through {
                    cb();
                }
            }
        } else {
            self.clear_prediction();
        }
    }
    pub fn accept_prediction(&mut self) -> bool {
        self.prepare_inlays();
        self.refresh_prediction();
        let Some(mut p) = self.prediction.take() else {
            return false;
        };
        if p.ghost {
            self.services.set_inline_completion(None);
            let e = &mut p.edits[0];
            if !p.closers.is_empty()
                && e.text.contains(&p.closers)
                && self.doc.line_at(e.end.line)[e.end.column..].starts_with(&p.closers)
            {
                e.end.column += p.closers.len();
            }
        }
        let last = p.edits.last().unwrap();
        let mut target = self.doc.offset_of(last.start) + last.text.len();
        for e in &p.edits[..p.edits.len() - 1] {
            target =
                target + e.text.len() - (self.doc.offset_of(e.end) - self.doc.offset_of(e.start));
        }
        if !self.doc.apply_edits(&p.edits) {
            return false;
        }
        self.doc.move_to(
            p.after.unwrap_or_else(|| self.doc.position_of(target)),
            false,
        );
        self.reconcile_folds();
        self.ensure_highlight();
        if let Some(cb) = &mut self.on_prediction_ended {
            cb(true);
        }
        true
    }
    fn take_prefix(&mut self, n: usize) -> bool {
        self.prepare_inlays();
        let Some(s) = self.prediction_text() else {
            return false;
        };
        if n >= s.len() {
            return self.accept_prediction();
        }
        let prefix = s[..n].to_owned();
        self.doc.insert(&prefix);
        self.sync_inlays();
        let at = self.doc.caret();
        let p = self.prediction.as_mut().unwrap();
        p.version = self.doc.version();
        let e = &mut p.edits[0];
        e.start = at;
        e.end = at;
        e.text.drain(..n);
        p.rows = Self::preview_rows(&p.edits, true);
        self.update_ghost();
        true
    }
    pub fn accept_prediction_word(&mut self) -> bool {
        let Some(s) = self.prediction_text() else {
            return false;
        };
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let trimmed = s.trim_start();
        let class = trimmed.chars().next().is_some_and(word);
        let end = trimmed
            .grapheme_indices(true)
            .find(|(_, g)| {
                g.chars()
                    .next()
                    .is_some_and(|c| c.is_whitespace() || word(c) != class)
            })
            .map_or(trimmed.len(), |(i, _)| i);
        self.take_prefix(s.len() - trimmed.len() + end)
    }
    pub fn accept_prediction_line(&mut self) -> bool {
        let Some(s) = self.prediction_text() else {
            return false;
        };
        self.take_prefix(s.find('\n').map_or(s.len(), |i| i + 1))
    }
}
