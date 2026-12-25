//! Copying, cutting and pasting. With nothing selected it is about the whole line.
use std::cell::RefCell;

use horizon_text::TextEdit;

use super::*;

thread_local! {
    /// What an editor copied last as whole lines. The clipboard itself doesn't say that they were.
    static LINES: RefCell<String> = const { RefCell::new(String::new()) };
}

impl CodeEditor {
    fn anything_selected(&self) -> bool {
        self.doc.selections().iter().any(|at| at.caret != at.anchor)
    }

    /// What copying takes: the selected text, or the lines of the carets when nothing is selected.
    pub fn text_to_copy(&self) -> String {
        let selected = self.anything_selected();
        let text = if selected {
            self.doc.selected_text_of_every()
        } else {
            self.doc.text_of_caret_lines()
        };
        LINES.with_borrow_mut(|lines| {
            lines.clear();
            if !selected {
                lines.push_str(&text);
            }
        });
        text
    }

    /// Takes out what [`CodeEditor::text_to_copy`] gives, and gives it.
    pub fn cut_text(&mut self) -> String {
        let text = self.text_to_copy();
        if self.anything_selected() {
            self.doc.insert("");
        } else {
            self.doc.delete_lines();
        }
        self.after_edit();
        text
    }

    /// Puts a copied text in. Whole lines go above the line of the caret, which stays where it is.
    pub fn paste_text(&mut self, text: &str) {
        let lines = LINES.with_borrow(|lines| {
            let mut copied = lines.lines();
            !lines.is_empty() && text.lines().all(|line| copied.next() == Some(line)) && {
                copied.next().is_none() && text.ends_with('\n')
            }
        });
        let at = self.doc.caret();
        if lines && !self.anything_selected() && !self.doc.has_extra_carets() {
            let start = TextPosition::new(at.line, 0);
            let edit = TextEdit {
                start,
                end: start,
                text: text.replace("\r\n", "\n"),
            };
            let count = text.lines().count();
            if self.doc.apply_edits(&[edit]) {
                let to = TextPosition::new(at.line + count, at.column);
                self.doc.move_to(to, false);
            }
        } else {
            let deep = self.doc.as_deep_as_the_caret(text);
            self.doc.insert(deep.as_deref().unwrap_or(text));
        }
        self.after_edit();
    }

    pub(super) fn after_edit(&mut self) {
        self.sync_snippet_after_edit();
        self.reconcile_folds();
    }
}
