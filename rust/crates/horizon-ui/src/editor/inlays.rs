//! Inlays belong to the text that a language service saw. Keep only hinted
//! lines, so an unrelated edit or undo need not discard the service response.
use super::*;
use crate::editor_services::InlayHint;

#[derive(Clone, Debug)]
pub(crate) struct InlaySource {
    version: u64,
    resolved: u64,
    lines: Vec<HintLine>,
    // A raw &mut TextDocument borrow ends without a callback. A shared read
    // can project the hints once, and the next mutable borrow promotes them.
    pending: std::cell::OnceCell<Projection>,
}

#[derive(Clone, Debug, Default)]
struct Projection {
    hints: Vec<InlayHint>,
    shifted: Vec<(usize, String, Vec<InlayHint>)>,
}

impl InlaySource {
    pub(crate) fn projected(&self) -> Option<&[InlayHint]> {
        self.pending.get().map(|p| p.hints.as_slice())
    }
}

#[derive(Clone, Debug)]
struct HintLine {
    text: String,
    original: Vec<InlayHint>,
    // Keep the most recent projection as well as the service baseline. Two
    // successive edits on opposite sides must not swallow the untouched middle.
    shifted: Option<(String, Vec<InlayHint>)>,
}

fn snap(text: &str, col: usize) -> usize {
    if col >= text.len() || text.is_ascii() {
        return col.min(text.len());
    }
    text.grapheme_indices(true)
        .map(|(i, _)| i)
        .take_while(|i| *i <= col)
        .last()
        .unwrap_or(0)
}

impl CodeEditor {
    pub(super) fn prepare_inlays(&mut self) {
        self.sync_inlays();
        let svc = &mut self.services;
        if !svc.inlays.is_empty() {
            self.doc.begin_splice_tracking();
        }
        if svc.inlays.is_empty() || svc.inlay_source.is_some() {
            return;
        }
        let version = self.doc.version();
        let mut lines = Vec::new();
        svc.inlays
            .retain(|h| h.position.line < self.doc.line_count());
        for group in svc
            .inlays
            .chunk_by_mut(|a, b| a.position.line == b.position.line)
        {
            let text = self.doc.line_at(group[0].position.line);
            for h in group.iter_mut() {
                h.position.column = snap(text, h.position.column);
            }
            lines.push(HintLine {
                text: text.to_owned(),
                original: group.to_vec(),
                shifted: None,
            });
        }
        svc.inlay_source = Some(InlaySource {
            version,
            resolved: version,
            lines,
            pending: Default::default(),
        });
    }

    pub(super) fn sync_inlays(&mut self) {
        let svc = &mut self.services;
        let Some(source) = svc.inlay_source.as_mut() else {
            return;
        };
        if source.resolved == self.doc.version() {
            return;
        }
        if !source.unaffected(&self.doc) {
            let projection = source
                .pending
                .take()
                .unwrap_or_else(|| source.project(&self.doc));
            svc.inlays = projection.hints;
            for line in &mut source.lines {
                line.shifted = None;
            }
            for (index, text, hints) in projection.shifted {
                source.lines[index].shifted = Some((text, hints));
            }
        }
        source.resolved = self.doc.version();
    }
}

impl InlaySource {
    // Single-line edits elsewhere need neither hint copies nor a scan of the file.
    fn unaffected(&self, doc: &TextDocument) -> bool {
        if self.resolved.wrapping_add(1) != doc.version() {
            return false;
        }
        let Some(edit) = doc.recent_edit() else {
            return false;
        };
        if edit.old_end_line != edit.new_end_line
            || !doc
                .line_changes_since(self.version)
                .is_some_and(|mut changes| changes.next().is_none())
        {
            return false;
        }
        let index = self
            .lines
            .partition_point(|l| l.original[0].position.line < edit.start_line);
        self.lines
            .get(index)
            .is_none_or(|l| l.original[0].position.line > edit.old_end_line)
    }

    pub(super) fn resolve(&self, doc: &TextDocument) {
        if self.resolved != doc.version() && self.pending.get().is_none() && !self.unaffected(doc) {
            self.pending.get_or_init(|| self.project(doc));
        }
    }

    fn project(&self, doc: &TextDocument) -> Projection {
        let mut projection = Projection::default();
        let Some(changes) = doc.line_changes_since(self.version) else {
            return projection;
        };
        let changes: Vec<_> = changes.collect();
        for (index, hints) in self.lines.iter().enumerate() {
            let mut first = hints.original[0].position.line;
            let mut last = first;
            for &(at, delta) in &changes {
                // A split can leave the prefix on one line and the suffix on another.
                if first > at {
                    first = first.saturating_add_signed(delta).max(at);
                }
                if last > at || (last == at && delta > 0) {
                    last = last.saturating_add_signed(delta).max(at);
                }
            }
            if last >= doc.line_count() {
                continue;
            }
            let head = doc.line_at(first);
            let tail = doc.line_at(last);
            if first == last && head == hints.text {
                projection
                    .hints
                    .extend(hints.original.iter().cloned().map(|mut hint| {
                        hint.position.line = first;
                        hint
                    }));
                continue;
            }
            let (old, group) = match &hints.shifted {
                Some((text, hints)) if first == last => (text, hints),
                _ => (&hints.text, &hints.original),
            };
            let start = projection.hints.len();
            // A service batch or a single raw borrow can edit both sides
            // of a hint. A prefix/suffix diff alone would lose that island.
            let precise = doc
                .splices_since(self.resolved)
                .filter(|_| self.resolved == self.version || (changes.is_empty() && first == last));
            let prefix = old
                .chars()
                .zip(head.chars())
                .take_while(|(a, b)| a == b)
                .map(|(c, _)| c.len_utf8())
                .sum::<usize>();
            let rest = if first == last { &tail[prefix..] } else { tail };
            let suffix = old[prefix..]
                .chars()
                .rev()
                .zip(rest.chars().rev())
                .take_while(|(a, b)| a == b)
                .map(|(c, _)| c.len_utf8())
                .sum::<usize>();
            for hint in group {
                let col = hint.position.column;
                let position = if let Some(edits) = precise {
                    let Some(mut p) = edits.iter().try_fold(hint.position, |p, edit| edit.map(p))
                    else {
                        continue;
                    };
                    p.column = snap(doc.line_at(p.line), p.column);
                    p
                } else if col < prefix {
                    TextPosition::new(first, snap(head, col))
                } else if col >= old.len() - suffix {
                    TextPosition::new(last, snap(tail, tail.len() - (old.len() - col)))
                } else {
                    continue;
                };
                projection.hints.push(InlayHint {
                    position,
                    ..hint.clone()
                });
            }
            if first == last {
                projection.shifted.push((
                    index,
                    head.to_owned(),
                    projection.hints[start..].to_vec(),
                ));
            }
        }
        if !changes.is_empty() {
            projection.hints.sort_by_key(|h| h.position);
        }
        projection
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_text::TextPosition as P;

    fn with_hints(text: &str, columns: &[usize]) -> CodeEditor {
        let mut e = CodeEditor::new(text);
        e.services_mut().set_inlays(
            columns
                .iter()
                .map(|&column| InlayHint {
                    position: P::new(0, column),
                    label: format!("h{column}"),
                    ..Default::default()
                })
                .collect(),
        );
        e
    }

    fn positions(e: &CodeEditor) -> Vec<P> {
        e.services().inlays().iter().map(|h| h.position).collect()
    }

    #[test]
    fn raw_borrow_preserves_inlays_between_disjoint_multibyte_edits() {
        let mut e = with_hints("abXXcd", &[2, 4]);
        let doc: &mut TextDocument = e.document_mut();
        doc.move_to(P::new(0, 0), false);
        doc.insert("\u{5e9}");
        doc.move_to_end(false);
        doc.insert("\u{1f600}");
        assert_eq!(positions(&e), [P::new(0, 4), P::new(0, 6)]);
        assert!(std::ptr::eq(e.services().inlays(), e.services().inlays()));
        e.document_mut().undo();
        assert_eq!(positions(&e), [P::new(0, 4), P::new(0, 6)]);
        e.document_mut().undo();
        assert_eq!(positions(&e), [P::new(0, 2), P::new(0, 4)]);
    }

    #[test]
    fn split_and_undo_keep_inlay_byte_anchors() {
        let mut e = with_hints("abc\u{1f600} tail", &[1, 3, 8]);
        e.document_mut().move_to(P::new(0, 3), false);
        e.insert_text("\n\u{5e9}");
        assert_eq!(positions(&e), [P::new(0, 1), P::new(1, 2), P::new(1, 7)]);
        e.document_mut().undo();
        assert_eq!(positions(&e), [P::new(0, 1), P::new(0, 3), P::new(0, 8)]);
    }

    #[test]
    fn deleted_hints_return_on_undo_and_whole_document_reset_drops_them() {
        let mut e = with_hints("grow(1, 2, 3)\n", &[5, 8, 11]);
        e.document_mut().select(P::new(0, 6), P::new(0, 10));
        e.document_mut().backspace();
        assert_eq!(positions(&e), [P::new(0, 5), P::new(0, 7)]);
        e.document_mut().undo();
        assert_eq!(positions(&e), [P::new(0, 5), P::new(0, 8), P::new(0, 11)]);
        e.document_mut().set_text("unrelated".to_string());
        assert!(positions(&e).is_empty());
    }

    #[test]
    fn grapheme_interior_hints_snap_before_projection() {
        let mut e = with_hints("a\u{308}z", &[1, 3]);
        e.insert_text("\u{1f600}");
        assert_eq!(positions(&e), [P::new(0, 4), P::new(0, 7)]);
    }
}
