//! What is meant for one caret written at every caret.

use crate::{TextDocument, TextEdit, TextPosition, TextSelection, normalize_line_endings};

impl TextDocument {
    /// The ranges at the further carets that are to them what `start` to `end` is to the caret. That is as much before and
    /// behind a caret, but only where it is the same text, and with it what is selected there.
    pub fn same_at_other_carets(&self, start: TextPosition, end: TextPosition) -> Vec<(TextPosition, TextPosition)> {
        let caret = self.caret();
        let around = start.line == caret.line && end.line == caret.line && start <= caret && caret <= end;
        let line = self.line_at(caret.line);
        let (before, behind) =
            if around { (&line[start.column..caret.column], &line[caret.column..end.column]) } else { ("", "") };
        let of = |at: &TextSelection| {
            let (mut from, mut to) = (at.start(), at.end());
            if self.line_at(from.line)[..from.column].ends_with(before) {
                from.column -= before.len();
            }
            if self.line_at(to.line)[to.column..].starts_with(behind) {
                to.column += behind.len();
            }
            (from, to)
        };
        self.extra_carets().iter().map(of).collect()
    }

    /// Makes all `edits` in one step. They have to be in the order of the text. The offsets at which the new texts begin come
    /// back, or `None` when nothing was changed because two of them overlap.
    pub fn replace_each(&mut self, edits: &[TextEdit]) -> Option<Vec<usize>> {
        let mut edits = edits.to_vec();
        let mut starts = Vec::with_capacity(edits.len());
        let mut ahead = 0isize;
        for edit in &mut edits {
            edit.text = normalize_line_endings(&edit.text).0;
            let (start, end) = (self.offset_of(edit.start), self.offset_of(edit.end));
            starts.push(start.checked_add_signed(ahead)?);
            ahead += edit.text.len() as isize - end as isize + start as isize;
        }
        self.apply_edits(&edits).then_some(starts)
    }

    /// Writes `text` in the place of `start` to `end`, and at the further carets in the place of what
    /// [is the same there](Self::same_at_other_carets). Each caret goes behind its text.
    pub fn replace_at_every_caret(&mut self, start: TextPosition, end: TextPosition, text: &str) -> bool {
        let mut places = vec![(start, end)];
        places.extend(self.same_at_other_carets(start, end));
        // The one of the caret is known by where it begins.
        places.sort();
        let edits = |places: &[(TextPosition, TextPosition)]| -> Vec<TextEdit> {
            places.iter().map(|&(start, end)| TextEdit { start, end, text: text.to_owned() }).collect()
        };
        let mut starts = self.replace_each(&edits(&places));
        if starts.is_none() {
            // Carets that are so close that what they replace overlaps.
            places = vec![(start, end)];
            starts = self.replace_each(&edits(&places));
        }
        let Some(starts) = starts else { return false };
        let length = normalize_line_endings(text).0.len();
        let behind: Vec<TextPosition> = starts.iter().map(|at| self.position_of(at + length)).collect();
        let main = places.iter().position(|place| *place == (start, end)).unwrap_or(0);
        self.move_to(behind[main], false);
        let others = behind.iter().enumerate().filter(|(at, _)| *at != main);
        self.set_extra_carets(others.map(|(_, at)| TextSelection::new(*at, *at)));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: usize, column: usize) -> TextPosition {
        TextPosition::new(line, column)
    }

    fn with_carets(text: &str, caret: TextPosition, others: &[TextPosition]) -> TextDocument {
        let mut doc = TextDocument::from_text(text);
        doc.move_to(caret, false);
        doc.set_extra_carets(others.iter().map(|at| TextSelection::new(*at, *at)));
        doc
    }

    #[test]
    fn a_word_is_replaced_at_every_caret_that_has_it() {
        let mut doc = with_carets("pr;\nx pr\nno\n", at(1, 4), &[at(0, 2), at(2, 1)]);
        assert!(doc.replace_at_every_caret(at(1, 2), at(1, 4), "print"));
        // Where the word isn't there, it is only written.
        assert_eq!(doc.text(), "print;\nx print\nnprinto\n");
        assert_eq!(doc.caret(), at(1, 7));
        doc.insert("!");
        assert_eq!(doc.text(), "print!;\nx print!\nnprint!o\n");
        doc.undo();
        doc.undo();
        assert_eq!(doc.text(), "pr;\nx pr\nno\n");
    }

    #[test]
    fn what_is_behind_the_caret_goes_too_where_it_is_the_same() {
        let mut doc = with_carets("prin prin prix", at(0, 2), &[at(0, 7), at(0, 12)]);
        assert!(doc.replace_at_every_caret(at(0, 0), at(0, 4), "a\r\nb"));
        assert_eq!(doc.text(), "a\nb a\nb a\nbix");
        assert_eq!((doc.caret(), doc.extra_carets().len()), (at(1, 1), 2));
    }

    #[test]
    fn carets_whose_words_overlap_leave_it_to_one() {
        let mut doc = with_carets("aaa", at(0, 3), &[at(0, 2)]);
        assert!(doc.replace_at_every_caret(at(0, 1), at(0, 3), "b"));
        assert_eq!((doc.text().as_str(), doc.has_extra_carets()), ("ab", false));
    }
}
