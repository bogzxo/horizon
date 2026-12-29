//! Lines that are part of the text but not of what is shown: the marks between the cells of a notebook, say.
//!
//! Who shows the text says which lines those are. The caret steps over them, a selection ends in front of them, and no
//! edit takes one out or writes into it. The lines between two hidden runs are a stretch, and an edit that goes over
//! several stretches changes each of them for itself and leaves at least one line of it.

use crate::{TextDocument, TextEdit, TextPosition};
use std::ops::Range;

impl TextDocument {
    /// Hides these lines and shows all others. The runs move with the text when lines come in or go. Text written over the
    /// whole document shows everything again.
    pub fn set_hidden_lines(&mut self, runs: impl IntoIterator<Item = Range<usize>>) {
        let count = self.lines.len();
        let mut given: Vec<Range<usize>> = runs
            .into_iter()
            .map(|run| run.start..run.end.min(count))
            .collect();
        given.retain(|run| !run.is_empty());
        given.sort_unstable_by_key(|run| run.start);
        let mut hidden: Vec<Range<usize>> = Vec::with_capacity(given.len());
        for run in given {
            match hidden.last_mut() {
                Some(last) if run.start <= last.end => last.end = last.end.max(run.end),
                _ => hidden.push(run),
            }
        }
        if hidden == self.hidden {
            return;
        }
        self.hidden = hidden;
        (self.caret, self.anchor) = self.snap_selection(self.caret, self.anchor);
        for at in 0..self.extra_carets.len() {
            let extra = &self.extra_carets[at];
            let (caret, anchor) = self.snap_selection(extra.caret, extra.anchor);
            (self.extra_carets[at].caret, self.extra_carets[at].anchor) = (caret, anchor);
        }
    }

    /// The hidden lines in the order of the text. Two runs never touch.
    pub fn hidden_lines(&self) -> &[Range<usize>] {
        &self.hidden
    }

    /// The run of hidden lines that `line` is in.
    pub fn hidden_run(&self, line: usize) -> Option<Range<usize>> {
        let run = self
            .hidden
            .get(self.hidden.partition_point(|run| run.end <= line))?;
        run.contains(&line).then(|| run.clone())
    }

    pub fn is_line_hidden(&self, line: usize) -> bool {
        self.hidden_run(line).is_some()
    }

    /// The shown lines around a line up to the next hidden ones on both sides. Empty for a hidden line.
    pub fn stretch_of(&self, line: usize) -> Range<usize> {
        let next = self.hidden.partition_point(|run| run.end <= line);
        let start = next
            .checked_sub(1)
            .map_or(0, |before| self.hidden[before].end);
        let end = self
            .hidden
            .get(next)
            .map_or(self.lines.len(), |run| run.start);
        start..end.max(start)
    }

    /// Every stretch in the order of the text.
    pub(crate) fn stretches(&self) -> Vec<Range<usize>> {
        let mut all = Vec::with_capacity(self.hidden.len() + 1);
        let mut start = 0;
        for run in &self.hidden {
            all.push(start..run.start);
            start = run.end;
        }
        all.push(start..self.lines.len());
        all.retain(|stretch| !stretch.is_empty());
        all
    }

    /// `at`, or from a hidden line the nearest shown place behind it, the one in front of it with `forward` off. Where
    /// there is none on that side it is the one on the other.
    pub(crate) fn shown(&self, at: TextPosition, forward: bool) -> TextPosition {
        let Some(run) = self.hidden_run(at.line) else {
            return at;
        };
        let before = run
            .start
            .checked_sub(1)
            .map(|line| TextPosition::new(line, self.lines[line].len()));
        let behind = (run.end < self.lines.len()).then(|| TextPosition::new(run.end, 0));
        let nearest = if forward {
            behind.or(before)
        } else {
            before.or(behind)
        };
        nearest.unwrap_or(at)
    }

    /// `at`, or the nearest place to it in the stretch of `line`.
    pub(crate) fn near(&self, at: TextPosition, line: usize) -> TextPosition {
        if self.hidden.is_empty() {
            return at;
        }
        let room = self.stretch_of(line);
        if room.is_empty() {
            // Nothing is shown at all, so nothing can be selected or deleted either.
            TextPosition::new(line, 0)
        } else if room.contains(&at.line) {
            at
        } else if at.line < room.start {
            TextPosition::new(room.start, 0)
        } else {
            TextPosition::new(room.end - 1, self.lines[room.end - 1].len())
        }
    }

    /// Where the key that goes one letter on, or back, gets from the caret without leaving the stretch.
    pub(crate) fn beside_caret(&self, direction: i32) -> TextPosition {
        self.near(self.step(self.caret, direction), self.caret.line)
    }

    /// Both ends of a selection in the stretch where it began.
    pub(crate) fn in_one_stretch(
        &self,
        caret: TextPosition,
        anchor: TextPosition,
    ) -> (TextPosition, TextPosition) {
        if self.hidden.is_empty() {
            return (caret, anchor);
        }
        let last = self.lines.len() - 1;
        let from = TextPosition::new(anchor.line.min(last), anchor.column);
        let from = self.shown(from, caret >= anchor);
        if caret == anchor {
            (from, from)
        } else {
            (self.near(caret, from.line), from)
        }
    }

    /// Whether one of the lines from `first` to `last` is hidden.
    pub(crate) fn hides_between(&self, first: usize, last: usize) -> bool {
        let next = self.hidden.partition_point(|run| run.end <= first);
        self.hidden.get(next).is_some_and(|run| run.start <= last)
    }

    /// The shown line that is `by` lines from the shown line `line`, `None` past the first one or the last one.
    pub(crate) fn shown_line(&self, line: usize, by: i32) -> Option<usize> {
        let mut line = line;
        let mut left = by.unsigned_abs() as usize;
        loop {
            let room = self.stretch_of(line);
            if by < 0 {
                let here = line.checked_sub(room.start)?;
                if left <= here {
                    return Some(line - left);
                }
                left -= here + 1;
                line = self
                    .hidden_run(room.start.checked_sub(1)?)?
                    .start
                    .checked_sub(1)?;
            } else {
                let here = room.end.checked_sub(line + 1)?;
                if left <= here {
                    return Some(line + left);
                }
                left -= here + 1;
                line = self.hidden_run(room.end)?.end;
                if line >= self.lines.len() {
                    return None;
                }
            }
        }
    }

    /// Lets the runs follow `new` lines that take the place of `old` ones. A run that was written over is shown until
    /// somebody hides it again.
    pub(crate) fn shift_hidden(&mut self, start: usize, old: usize, new: usize) {
        if old == new {
            return;
        }
        self.hidden.retain_mut(|run| {
            if run.start >= start + old {
                *run = run.start + new - old..run.end + new - old;
                return true;
            }
            run.end <= start
        });
    }

    /// Adds to `out` what `edit` changes beside the hidden lines. `None` when it would take one of them out, write into it or
    /// write between two of them. An edit over whole cells, such as the one of a formatter, has to have the hidden lines in it.
    pub(crate) fn beside_hidden(&self, edit: TextEdit, out: &mut Vec<TextEdit>) -> Option<()> {
        let (first, last) = (edit.start.line, edit.end.line);
        if !self.hides_between(first, last) {
            out.push(edit);
            return Some(());
        }
        if edit.end < edit.start
            || self.clamp(edit.start) != edit.start
            || self.clamp(edit.end) != edit.end
        {
            return None;
        }
        let old = |line: usize| {
            let text = &self.lines[line];
            let from = if line == first { edit.start.column } else { 0 };
            let to = if line == last {
                edit.end.column
            } else {
                text.len()
            };
            &text[from..to]
        };
        let new: Vec<&str> = edit.text.split('\n').collect();
        let mut pieces = Vec::new();
        let (mut line, mut at) = (first, 0);
        let next = self.hidden.partition_point(|run| run.end <= first);
        for run in self.hidden[next..]
            .iter()
            .take_while(|run| run.start <= last)
        {
            let run = run.start.max(first)..run.end.min(last + 1);
            let kept: Vec<&str> = run.clone().map(old).collect();
            let found = if run.end > last && run.start > first {
                // Empty lines are often hidden at the end, and there can be others like them before.
                new.len()
                    .checked_sub(kept.len())
                    .filter(|found| *found >= at && new[*found..] == kept)?
            } else {
                at + new[at..]
                    .windows(kept.len())
                    .position(|lines| lines == kept)?
            };
            pieces.push((line..run.start, &new[at..found]));
            (line, at) = (run.end, found + kept.len());
        }
        pieces.push((line..last + 1, &new[at..]));
        for (lines, new) in pieces {
            let text = new.join("\n");
            if lines.is_empty() {
                if !text.trim().is_empty() {
                    out.push(self.beside_line(lines.start, &text)?);
                }
                continue;
            }
            let mut start = TextPosition::new(
                lines.start,
                if lines.start == first {
                    edit.start.column
                } else {
                    0
                },
            );
            let end = TextPosition::new(
                lines.end - 1,
                if lines.end > last {
                    edit.end.column
                } else {
                    self.lines[lines.end - 1].len()
                },
            );
            let above = lines
                .start
                .checked_sub(1)
                .filter(|above| !self.is_line_hidden(*above));
            if new.is_empty() && start.column == 0 {
                // Whole lines go. The line break goes with them where another line of the stretch is above.
                start = above.map_or(start, |above| {
                    TextPosition::new(above, self.lines[above].len())
                });
            }
            if (start != end || !text.is_empty()) && lines.map(old).ne(new.iter().copied()) {
                out.push(TextEdit { start, end, text });
            }
        }
        Some(())
    }

    /// The edit that puts whole lines in front of `line`, on the side of the hidden lines where there is a shown one.
    fn beside_line(&self, line: usize, text: &str) -> Option<TextEdit> {
        let above = line
            .checked_sub(1)
            .filter(|above| !self.is_line_hidden(*above));
        // In front of everything goes to the first line that is seen.
        let below = if line == 0 {
            self.hidden_run(0).map_or(0, |run| run.end)
        } else {
            line
        };
        let (at, text) = if below < self.lines.len() && !self.is_line_hidden(below) {
            (TextPosition::new(below, 0), format!("{text}\n"))
        } else {
            let above = above?;
            (
                TextPosition::new(above, self.lines[above].len()),
                format!("\n{text}"),
            )
        };
        Some(TextEdit {
            start: at,
            end: at,
            text,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FindOptions, FoldRange};

    fn at(line: usize, column: usize) -> TextPosition {
        TextPosition::new(line, column)
    }

    /// Two cells of code with a heading between them.
    fn page() -> TextDocument {
        let mut page = TextDocument::from_text(
            "# %% a\nimport os\nx = 1\n\n# %% [markdown] b\n# # x\n\n# %% c\nprint(x)\n\n",
        );
        page.set_hidden_lines([0..1, 3..8, 9..11]);
        page
    }

    fn lines(page: &TextDocument) -> Vec<&str> {
        page.stretches()
            .into_iter()
            .flatten()
            .map(|line| page.line_at(line))
            .collect()
    }

    /// What may never happen, whatever is typed.
    fn check(page: &TextDocument) {
        let marks: Vec<_> = page
            .lines()
            .iter()
            .filter(|line| line.starts_with("# %%"))
            .collect();
        assert_eq!(
            marks,
            ["# %% a", "# %% [markdown] b", "# %% c"],
            "{}",
            page.text()
        );
        assert!(
            page.text()
                .contains("\n\n# %% [markdown] b\n# # x\n\n# %% c\n"),
            "{}",
            page.text()
        );
        assert_eq!(page.stretches().len(), 2, "{:?}", page.hidden_lines());
        assert!(
            !page.is_line_hidden(page.caret().line) && !page.is_line_hidden(page.anchor().line)
        );
        assert_eq!(
            page.line_at(page.stretch_of(page.caret().line).start - 1)
                .get(..4),
            Some("# %%")
        );
    }

    #[test]
    fn the_caret_steps_over_hidden_lines() {
        let mut page = page();
        assert_eq!(page.caret(), at(1, 0));
        page.move_to(at(2, 5), false);
        page.move_horizontally(1, false);
        assert_eq!(page.caret(), at(8, 0));
        page.move_horizontally(-1, false);
        assert_eq!(page.caret(), at(2, 5));
        page.move_to(at(2, 3), false);
        page.move_vertically(1, false);
        assert_eq!(page.caret(), at(8, 3));
        page.move_vertically(-2, false);
        assert_eq!(page.caret(), at(1, 3));
        page.move_vertically(-1, false);
        assert_eq!(page.caret(), at(1, 0));
        page.move_to_end(false);
        assert_eq!(page.caret(), at(8, 8));
        page.move_to_start(false);
        assert_eq!(page.caret(), at(1, 0));
        page.move_to(at(5, 2), false);
        assert_eq!(page.caret(), at(8, 0));
    }

    #[test]
    fn a_selection_stays_in_the_stretch_where_it_began() {
        let mut page = page();
        page.select(at(2, 1), at(8, 3));
        assert_eq!((page.anchor(), page.caret()), (at(2, 1), at(2, 5)));
        page.select(at(8, 3), at(0, 0));
        assert_eq!((page.anchor(), page.caret()), (at(8, 3), at(8, 0)));
        page.move_to(at(1, 2), false);
        page.move_vertically(5, true);
        assert_eq!(page.selected_text(), "port os\nx = 1");
        page.select_all();
        assert_eq!(page.selected_text(), "import os\nx = 1");
        page.insert("y");
        check(&page);
        assert_eq!(lines(&page), ["y", "print(x)"]);
    }

    #[test]
    fn no_key_takes_a_hidden_line_out() {
        type Key = fn(&mut TextDocument);
        let keys: [Key; 14] = [
            TextDocument::backspace,
            TextDocument::delete,
            |page| page.delete_word(-1),
            |page| page.delete_word(1),
            |page| page.delete_to_line_edge(true),
            |page| page.delete_to_line_edge(false),
            |page| {
                page.kill_to_line_end();
            },
            TextDocument::delete_lines,
            TextDocument::join_lines,
            |page| page.move_lines(1),
            |page| page.move_lines(-1),
            TextDocument::duplicate,
            TextDocument::new_line,
            |page| {
                page.sort_lines(true);
            },
        ];
        for (which, key) in keys.iter().enumerate() {
            for start in [at(1, 0), at(1, 9), at(2, 0), at(2, 5), at(8, 0), at(8, 8)] {
                let mut page = page();
                page.move_to(start, false);
                for _ in 0..4 {
                    key(&mut page);
                    check(&page);
                }
                let after = page.text();
                for _ in 0..4 {
                    page.undo();
                }
                check(&page);
                assert_eq!(page.text(), self::page().text(), "key {which} at {start:?}");
                for _ in 0..4 {
                    page.redo();
                }
                check(&page);
                assert_eq!(page.text(), after);
            }
        }
    }

    #[test]
    fn a_line_goes_out_and_the_last_one_only_gets_empty() {
        let mut page = page();
        page.move_to(at(2, 1), false);
        page.delete_lines();
        assert_eq!(lines(&page), ["import os", "print(x)"]);
        page.delete_lines();
        check(&page);
        assert_eq!(lines(&page), ["", "print(x)"]);
    }

    #[test]
    fn carets_in_several_stretches_type_in_each_of_them() {
        let mut page = page();
        page.move_to(at(2, 0), false);
        assert!(page.select_all_occurrences());
        page.insert("many");
        check(&page);
        assert_eq!(lines(&page), ["import os", "many = 1", "print(many)"]);
        page.add_caret_vertically(1);
        assert!(!page.is_line_hidden(page.caret().line));
    }

    #[test]
    fn a_search_and_a_replacement_leave_hidden_lines_out() {
        let mut page = page();
        assert_eq!(page.find_all("x", FindOptions::default()).len(), 2);
        assert_eq!(
            page.find_all(
                r"\n",
                FindOptions {
                    regex: true,
                    ..Default::default()
                }
            )
            .len(),
            1
        );
        assert_eq!(page.replace_all("x", "y", FindOptions::default()), 2);
        check(&page);
        assert_eq!(lines(&page), ["import os", "y = 1", "print(y)"]);
    }

    #[test]
    fn an_edit_over_everything_is_made_in_each_stretch() {
        let mut page = page();
        page.move_to(at(8, 2), false);
        let all = |text: &str| TextEdit {
            start: at(0, 0),
            end: at(10, 0),
            text: text.into(),
        };
        let text = "# %% a\nimport os\n\nx = 2\n\n# %% [markdown] b\n# # x\n\n# %% c\nprint(x)\n\n";
        assert!(page.apply_edits(&[all(text)]));
        check(&page);
        assert_eq!(page.text(), text);
        assert_eq!(page.caret(), at(9, 2));
        assert!(!page.apply_edits(&[all("print(x)\n")]));
        assert_eq!(page.text(), text);
        page.undo();
        assert_eq!(lines(&page), ["import os", "x = 1", "print(x)"]);
    }

    #[test]
    fn an_edit_beside_hidden_lines_goes_to_the_shown_ones() {
        let mut page = page();
        let put = |line, column, text: &str| TextEdit {
            start: at(line, column),
            end: at(line, column),
            text: text.into(),
        };
        assert!(page.apply_edits(&[put(0, 0, "import re\n")]));
        assert_eq!(
            lines(&page),
            ["import re", "import os", "x = 1", "print(x)"]
        );
        assert!(page.apply_edits(&[put(8, 6, "\nimport io")]));
        assert_eq!(
            lines(&page),
            ["import re", "import os", "x = 1", "import io", "print(x)"]
        );
        assert!(
            !page.apply_edits(&[put(5, 0, "print()\n")]),
            "between two hidden lines"
        );
        assert!(page.apply_edits(&[TextEdit {
            start: at(3, 0),
            end: at(4, 0),
            text: String::new()
        }]));
        check(&page);
        assert_eq!(
            lines(&page),
            ["import re", "import os", "import io", "print(x)"]
        );
    }

    #[test]
    fn hidden_lines_move_with_the_text_and_folds_stay() {
        let mut page = page();
        page.fold(FoldRange {
            start_line: 1,
            end_line: 2,
            collapsed: true,
        });
        page.move_to(at(8, 8), false);
        page.insert("\nprint(2)\nprint(3)");
        assert_eq!(page.hidden_lines(), [0..1, 3..8, 11..13]);
        assert_eq!(page.collapsed_folds().count(), 1);
        page.undo();
        assert_eq!(page.hidden_lines(), [0..1, 3..8, 9..11]);
        page.replace("all of it");
        assert!(page.hidden_lines().is_empty());
    }

    #[test]
    fn a_text_with_nothing_to_show_takes_nothing_in() {
        let mut page = TextDocument::from_text("# %% [markdown] a\n# text\n");
        page.set_hidden_lines([0..1, 1..9]);
        assert_eq!(page.hidden_lines(), [0..3]);
        page.type_char('x');
        page.new_line();
        page.delete();
        page.delete_lines();
        page.move_vertically(1, true);
        page.select_all();
        page.insert("y");
        assert_eq!(page.text(), "# %% [markdown] a\n# text\n");
    }
}
