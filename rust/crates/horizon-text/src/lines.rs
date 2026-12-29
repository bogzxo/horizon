//! What is done to whole lines (sorting them, taking doubled ones out, the blanks at their ends and their
//! indentation) and to the letters of what is selected.
use super::*;

/// How the letters of the selected words are written anew.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LetterCase {
    Upper,
    Lower,
    Title,
    Snake,
    Camel,
    Pascal,
    Kebab,
}

impl LetterCase {
    pub fn of(self, text: &str) -> String {
        match self {
            Self::Upper => text.to_uppercase(),
            Self::Lower => text.to_lowercase(),
            Self::Title => {
                let mut inside = false;
                text.chars()
                    .flat_map(|ch| {
                        let first = is_word_char(ch) && !inside;
                        // The s of "it's" is no word of its own
                        inside = is_word_char(ch) || inside && ch == '\'';
                        if first { ch.to_uppercase().collect::<Vec<_>>() } else { ch.to_lowercase().collect() }
                    })
                    .collect()
            }
            Self::Snake | Self::Camel | Self::Pascal | Self::Kebab => {
                // The text between names stays, so a list of names is changed as one.
                let name = |ch: char| is_word_char(ch) || ch == '-';
                let mut out = String::with_capacity(text.len() + 8);
                let mut rest = text;
                while let Some(ch) = rest.chars().next() {
                    let named = name(ch);
                    let end = rest.find(|ch| name(ch) != named).unwrap_or(rest.len());
                    let (piece, after) = rest.split_at(end);
                    if named { out.push_str(&self.name(piece)) } else { out.push_str(piece) }
                    rest = after;
                }
                out
            }
        }
    }

    fn name(self, name: &str) -> String {
        let core = name.trim_start_matches(['_', '-']);
        let (before, core) = name.split_at(name.len() - core.len());
        let after = &core[core.trim_end_matches(['_', '-']).len()..];
        let mut out = before.to_owned();
        for (at, word) in words(core).into_iter().enumerate() {
            let low = word.to_lowercase();
            match self {
                Self::Snake | Self::Kebab => {
                    if at > 0 {
                        out.push(if self == Self::Snake { '_' } else { '-' });
                    }
                    out.push_str(&low);
                }
                Self::Camel if at == 0 => out.push_str(&low),
                _ => {
                    let mut letters = low.chars();
                    out.extend(letters.next().into_iter().flat_map(char::to_uppercase));
                    out.push_str(letters.as_str());
                }
            }
        }
        out + after
    }
}

/// The words that a name is made of, `HTTPServer_port` is `HTTP`, `Server` and `port`.
fn words(name: &str) -> Vec<&str> {
    let mut words = Vec::new();
    for part in name.split(['_', '-']).filter(|part| !part.is_empty()) {
        let letters: Vec<(usize, char)> = part.char_indices().collect();
        let mut start = 0;
        for at in 1..letters.len() {
            let (before, here) = (letters[at - 1].1, letters[at].1);
            let next_low = letters.get(at + 1).is_some_and(|(_, ch)| ch.is_lowercase());
            if here.is_uppercase() && (!before.is_uppercase() || next_low) {
                words.push(&part[start..letters[at].0]);
                start = letters[at].0;
            }
        }
        words.push(&part[start..]);
    }
    words
}

/// How many columns the blanks reach that a line begins with.
fn blank_width(blanks: &str, tab: usize) -> usize {
    blanks.chars().fold(0, |at, ch| if ch == '\t' { at + tab - at % tab } else { at + 1 })
}

impl TextDocument {
    /// The runs of lines that are selected, or all shown lines around the caret while nothing reaches over a line's end.
    fn chosen_lines(&self) -> Vec<(usize, usize)> {
        let over = self.selections().iter().any(|at| at.start().line != at.end().line);
        if over {
            return self.caret_lines();
        }
        // The empty line after the last line break isn't one of the lines.
        let lines = self.stretch_of(self.caret.line);
        let last = lines.end.saturating_sub(1).max(lines.start);
        let end = if last > lines.start && self.lines[last].is_empty() { last - 1 } else { last };
        vec![(lines.start, end)]
    }

    /// Writes other lines over the chosen ones, one step to take back. Whether anything came out different.
    fn change_chosen_lines(&mut self, change: impl Fn(&[String]) -> Vec<String>) -> bool {
        let (runs, selecting) = (self.chosen_lines(), self.has_selection());
        let edits: Vec<TextEdit> = runs
            .iter()
            .filter_map(|&(first, last)| {
                let new = change(&self.lines[first..=last]);
                (new != self.lines[first..=last]).then(|| TextEdit {
                    start: TextPosition::new(first, 0),
                    end: TextPosition::new(last, self.lines[last].len()),
                    text: new.join("\n"),
                })
            })
            .collect();
        if edits.is_empty() {
            return false;
        }
        let (caret, one) = (self.caret, runs.len() == 1);
        let (first, before) = (runs[0].0, self.lines.len());
        if !self.apply_edits(&edits) {
            return false;
        }
        if one && selecting {
            let last = runs[0].1 + self.lines.len() - before;
            self.select(TextPosition::new(first, 0), TextPosition::new(last, self.lines[last].len()));
        } else if one {
            self.move_to(caret, false);
        }
        true
    }

    /// Puts the selected lines in order, or all of them while none are selected.
    pub fn sort_lines(&mut self, backward: bool) -> bool {
        self.change_chosen_lines(|lines| {
            let mut lines = lines.to_vec();
            // As people read them, and what differs in its case only always the same way round.
            lines.sort_by_cached_key(|line| (line.to_lowercase(), line.clone()));
            if backward {
                lines.reverse();
            }
            lines
        })
    }

    /// Keeps the first of the lines that are alike.
    pub fn remove_double_lines(&mut self) -> bool {
        self.change_chosen_lines(|lines| {
            let mut seen = std::collections::HashSet::new();
            lines.iter().filter(|line| seen.insert(line.as_str())).cloned().collect()
        })
    }

    /// Turns the order of the lines around.
    pub fn reverse_lines(&mut self) -> bool {
        self.change_chosen_lines(|lines| lines.iter().rev().cloned().collect())
    }

    /// Takes the blanks out that lines end with.
    pub fn trim_line_ends(&mut self) -> bool {
        let edits: Vec<TextEdit> = self
            .chosen_lines()
            .iter()
            .flat_map(|&(first, last)| first..=last)
            .filter_map(|line| {
                let text = &self.lines[line];
                // Only what an editor puts there. A no-break space was meant.
                let kept = text.trim_end_matches([' ', '\t']).len();
                (kept < text.len()).then(|| TextEdit {
                    start: TextPosition::new(line, kept),
                    end: TextPosition::new(line, text.len()),
                    text: String::new(),
                })
            })
            .collect();
        !edits.is_empty() && self.apply_edits(&edits)
    }

    /// Writes the indentation of every line with tabs or with spaces, and indents that way from now on.
    pub fn indent_with(&mut self, tabs: bool, size: usize) -> bool {
        let size = size.max(1);
        self.indent = if tabs { "\t".to_owned() } else { " ".repeat(size) };
        let edits: Vec<TextEdit> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(line, _)| !self.is_line_hidden(*line))
            .filter_map(|(line, text)| {
                let blanks = &text[..text.len() - text.trim_start_matches([' ', '\t']).len()];
                let width = blank_width(blanks, size);
                let new = if tabs {
                    "\t".repeat(width / size) + &" ".repeat(width % size)
                } else {
                    " ".repeat(width)
                };
                (new != blanks).then(|| TextEdit {
                    start: TextPosition::new(line, 0),
                    end: TextPosition::new(line, blanks.len()),
                    text: new,
                })
            })
            .collect();
        !edits.is_empty() && self.apply_edits(&edits)
    }

    /// Writes every selection in another case, or the word at a caret that selects nothing.
    pub fn change_case(&mut self, case: LetterCase) {
        if !self.extra_carets.is_empty() && !self.batching {
            self.edit_at_every(EditKind::Other, |d| d.change_case(case));
            return;
        }
        let selecting = self.has_selection();
        let kept = self.caret;
        if !selecting {
            let (start, end) = self.word_at(self.caret);
            self.anchor = TextPosition::new(self.caret.line, start);
            self.caret = TextPosition::new(self.caret.line, end);
        }
        let (start, end) = (self.selection_start(), self.selection_end());
        let old = self.text_between(start, end);
        let new = case.of(&old);
        if new == old {
            if !selecting {
                (self.caret, self.anchor) = (kept, kept);
            }
            return;
        }
        self.record(EditKind::Other);
        self.delete_raw(start, end);
        let end = self.insert_raw(start, &new);
        (self.anchor, self.caret) = if selecting { (start, end) } else { (end, end) };
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.touch();
    }

    /// Lets go of the occurrence that was added last and adds the one after it instead.
    pub fn skip_occurrence(&mut self) -> bool {
        if !self.has_selection() {
            return self.add_next_occurrence();
        }
        let last = TextSelection::new(self.caret, self.anchor);
        if !self.add_next_occurrence() {
            return false;
        }
        self.extra_carets.retain(|at| *at != last);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: usize, column: usize) -> TextPosition {
        TextPosition::new(line, column)
    }

    #[test]
    fn the_selected_lines_are_sorted_and_the_others_stay() {
        let mut doc = TextDocument::from_text("first\npear\nApple\nbanana\nlast");
        doc.select(at(1, 2), at(3, 1));
        assert!(doc.sort_lines(false));
        assert_eq!(doc.text(), "first\nApple\nbanana\npear\nlast");
        assert_eq!(doc.selected_text(), "Apple\nbanana\npear");
        assert!(!doc.sort_lines(false), "nothing to do is no step to take back");
        assert!(doc.sort_lines(true));
        assert_eq!(doc.text(), "first\npear\nbanana\nApple\nlast");
        doc.undo();
        doc.undo();
        assert_eq!(doc.text(), "first\npear\nApple\nbanana\nlast");
    }

    #[test]
    fn with_nothing_selected_all_lines_are_meant_and_the_last_line_break_stays() {
        let mut doc = TextDocument::from_text("b\na\nb\n");
        assert!(doc.remove_double_lines());
        assert_eq!(doc.text(), "b\na\n");
        assert!(doc.sort_lines(false));
        assert_eq!(doc.text(), "a\nb\n");
        assert!(doc.reverse_lines());
        assert_eq!(doc.text(), "b\na\n");
    }

    #[test]
    fn doubled_lines_go_and_what_is_left_is_selected() {
        let mut doc = TextDocument::from_text("x\na\na\nb\na\ny");
        doc.select(at(1, 0), at(4, 1));
        assert!(doc.remove_double_lines());
        assert_eq!(doc.text(), "x\na\nb\ny");
        assert_eq!(doc.selected_text(), "a\nb");
    }

    #[test]
    fn blanks_at_line_ends_go() {
        let mut doc = TextDocument::from_text("a  \n\t\n  b\t \nc");
        doc.move_to(at(2, 3), false);
        assert!(doc.trim_line_ends());
        assert_eq!(doc.text(), "a\n\n  b\nc");
        assert_eq!(doc.caret(), at(2, 3));
        assert!(!doc.trim_line_ends());
        assert!(!TextDocument::from_text("a\u{a0}").trim_line_ends());
    }

    #[test]
    fn indentation_goes_from_spaces_to_tabs_and_back() {
        let mut doc = TextDocument::from_text("a\n    b\n      c\n\td = 1\t2");
        assert!(doc.indent_with(true, 4));
        assert_eq!(doc.text(), "a\n\tb\n\t  c\n\td = 1\t2");
        assert_eq!(doc.indent(), "\t");
        assert!(doc.indent_with(false, 2));
        assert_eq!(doc.text(), "a\n  b\n    c\n  d = 1\t2");
        assert_eq!(doc.indent(), "  ");
    }

    #[test]
    fn letters_are_written_in_every_case() {
        let say = |case: LetterCase, text: &str| case.of(text);
        assert_eq!(say(LetterCase::Upper, "straße 1"), "STRASSE 1");
        assert_eq!(say(LetterCase::Title, "it's a big world"), "It's A Big World");
        assert_eq!(say(LetterCase::Snake, "HTTPServer, portNumber"), "http_server, port_number");
        assert_eq!(say(LetterCase::Camel, "_max_line-count"), "_maxLineCount");
        assert_eq!(say(LetterCase::Pascal, "max_line_count_"), "MaxLineCount_");
        assert_eq!(say(LetterCase::Kebab, "MaxLineCount"), "max-line-count");
    }

    #[test]
    fn the_case_changes_at_every_caret_and_the_selections_stay() {
        let mut doc = TextDocument::from_text("maxLines maxLines");
        doc.select(at(0, 0), at(0, 8));
        doc.add_next_occurrence();
        doc.change_case(LetterCase::Snake);
        assert_eq!(doc.text(), "max_lines max_lines");
        assert_eq!(doc.selected_text_of_every(), "max_lines\nmax_lines");
        doc.undo();
        assert_eq!(doc.text(), "maxLines maxLines");

        let mut doc = TextDocument::from_text("one two");
        doc.move_to(at(0, 5), false);
        doc.change_case(LetterCase::Upper);
        assert_eq!(doc.text(), "one TWO");
        assert!(!doc.has_selection());
        doc.move_to(at(0, 1), false);
        doc.change_case(LetterCase::Lower);
        assert_eq!(doc.caret(), at(0, 1), "a word that stays as it is keeps its caret");
    }

    #[test]
    fn letters_are_swapped_at_every_caret() {
        let mut doc = TextDocument::from_text("tow\ntow\nx");
        doc.select(at(0, 1), at(0, 2));
        assert!(doc.add_next_occurrence());
        let ends: Vec<TextPosition> = doc.selections().iter().map(|s| s.end()).collect();
        assert_eq!(ends.len(), 2);
        doc.transpose();
        assert_eq!(doc.text(), "two\ntwo\nx");
        doc.undo();
        assert_eq!(doc.text(), "tow\ntow\nx", "one step takes both back");
    }

    #[test]
    fn an_occurrence_is_skipped() {
        let mut doc = TextDocument::from_text("a1 a2 a3 a4");
        doc.select(at(0, 0), at(0, 1));
        assert!(doc.add_next_occurrence());
        assert!(doc.skip_occurrence());
        let mut starts: Vec<usize> = doc.selections().iter().map(|s| s.start().column).collect();
        starts.sort_unstable();
        assert_eq!(starts, [0, 6]);
    }
}
