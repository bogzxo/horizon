//! A second look at the text of another editor, with its own caret, scroll and folds. One editor has the text and
//! its history, the other follows it.
use super::*;

/// What a second view last took over.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Followed {
    text: (u64, u64),
    semantics: u64,
    inlays: u64,
}

impl Followed {
    fn of(editor: &CodeEditor) -> Self {
        Self {
            text: editor.doc.text_key(),
            semantics: editor.services.semantic_tokens_version(),
            inlays: editor.services.inlay_version,
        }
    }
}

impl CodeEditor {
    fn has_marks_of(&self, other: &Self) -> bool {
        self.services.same_diagnostics(&other.services)
            && self.gutter.same_marks(&other.gutter)
            && self.execution_line == other.execution_line
            && self.lenses == other.lenses
    }

    /// Whether [`Self::follow`] has something to do. Cheap enough for every frame.
    pub fn is_behind(&self, other: &Self) -> bool {
        self.followed != Some(Followed::of(other)) || !self.has_marks_of(other)
    }

    /// Shows the text of `other` and what is marked in it. The caret, the selections, the folds and the view of this
    /// editor stay with the text they were at.
    pub fn follow(&mut self, other: &Self) {
        let now = Followed::of(other);
        let before = self.followed.replace(now);
        if before.is_none_or(|before| before.text != now.text) {
            // A version that was never reached: everything is compared.
            let since = before
                .filter(|before| before.text.0 == now.text.0)
                .map_or(u64::MAX, |before| before.text.1);
            let view = self.first_line_and_rest();
            self.document_mut().follow(&other.doc, since);
            self.ensure_highlight();
            if let Some((mut first, rest)) = view
                && let Some(changes) = other.doc.line_changes_since(since)
            {
                for (at, delta) in changes {
                    if at < first {
                        first = first.saturating_add_signed(delta).max(at);
                    }
                }
                self.show_first_line(first, rest);
            }
            self.find.invalidate_matches();
        }
        if before.is_none_or(|before| before.semantics != now.semantics) {
            self.services
                .set_semantic_tokens(other.services.semantic_tokens().to_vec());
        }
        if before.is_none_or(|before| before.inlays != now.inlays) {
            self.services.set_inlays(other.services.inlays().to_vec());
        }
        if !self.has_marks_of(other) {
            self.services.take_diagnostics_of(&other.services);
            self.gutter.take_marks_of(&other.gutter);
            self.execution_line = other.execution_line;
            self.lenses.clone_from(&other.lenses);
        }
    }

    /// The first line in view and how far the view is scrolled past its top.
    fn first_line_and_rest(&self) -> Option<(usize, f32)> {
        let (bounds, font) = self.painted()?;
        let first = self.first_visible_line();
        let top =
            self.first_row_of_line(bounds, &font, first) as f32 * self.effective_line_height(&font);
        (self.scroll.get().y > 0.0).then_some((first, self.scroll.get().y - top))
    }

    fn show_first_line(&mut self, first: usize, rest: f32) {
        let Some((bounds, font)) = self.painted() else {
            return;
        };
        let first = first.min(self.doc.line_count() - 1);
        let top =
            self.first_row_of_line(bounds, &font, first) as f32 * self.effective_line_height(&font);
        if (self.scroll.get().y - top - rest).abs() > 0.01 {
            self.set_scroll_offset(Vec2::new(self.scroll.get().x, top + rest));
        }
    }

    /// Exchanges what two editors with the same text show of it: carets, selections, folds and scroll. What was open
    /// at the caret closes.
    pub fn swap_view(&mut self, other: &mut Self) {
        self.doc.swap_view(&mut other.doc);
        std::mem::swap(&mut self.folded, &mut other.folded);
        std::mem::swap(&mut self.scroll, &mut other.scroll);
        std::mem::swap(&mut self.kept_place, &mut other.kept_place);
        std::mem::swap(&mut self.scroll_ease_y, &mut other.scroll_ease_y);
        for editor in [self, other] {
            editor.previous_scroll.set(editor.scroll.get());
            editor.reveal_pending = false;
            editor.revealed = None;
            editor.scroll_dirty = true;
            editor.external_folds_dirty = true;
            editor.snippet = None;
            editor.clear_prediction();
            editor.services.close_completions();
            editor.services.set_hover(None);
            editor.services.set_signature_help(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(line: usize, column: usize) -> TextPosition {
        TextPosition::new(line, column)
    }

    #[test]
    fn a_second_view_shows_what_is_written_in_the_first() {
        let text = "fn a() {\n    one();\n}\n\nfn b() {\n    two();\n}\n";
        let mut real = CodeEditor::new(text);
        let mut twin = CodeEditor::new(text);
        twin.follow(&real);
        assert!(!twin.is_behind(&real));
        twin.document_mut().move_to(place(5, 4), false);

        real.document_mut().move_to(place(0, 0), false);
        real.insert_text("// new\n");
        real.set_line_changes(vec![LineChange {
            line: 0,
            count: 1,
            kind: LineChangeKind::Added,
        }]);
        assert!(twin.is_behind(&real));
        twin.follow(&real);
        assert!(!twin.is_behind(&real));
        assert_eq!(twin.document().text(), real.document().text());
        assert_eq!(twin.caret_position(), place(6, 4));
        assert_eq!(twin.line_changes(), real.line_changes());
        for line in 0..real.document().line_count() {
            assert_eq!(twin.syntax_spans(line), real.syntax_spans(line));
        }

        real.document_mut().undo();
        twin.follow(&real);
        assert_eq!(twin.document().text(), text);
        assert_eq!(twin.caret_position(), place(5, 4));

        // Going over to the other view: it brings its caret, the history stays where it is.
        real.swap_view(&mut twin);
        assert_eq!(real.caret_position(), place(5, 4));
        assert_eq!(twin.caret_position(), place(0, 0));
        assert!(real.document().can_redo());
        assert!(!twin.is_behind(&real));
    }
}
