//! The marks behind the symbol the caret is on wherever else it is used, and behind the other places of the text
//! that is selected.
use super::shaped::Row;
use super::CodeEditor;
use crate::Theme;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Color};
use horizon_text::TextPosition;

/// A longer selection is a piece of code, and nobody looks for the same one again by selecting it.
const LONGEST_SELECTION: usize = 200;

/// A place where a symbol is used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SymbolMark {
    pub start: TextPosition,
    pub end: TextPosition,
    /// Something is written to it there.
    pub writes: bool,
}

#[derive(Default)]
pub(super) struct Marks {
    symbol: Option<Symbol>,
}

struct Symbol {
    version: u64,
    /// The word the caret was on.
    word: (TextPosition, TextPosition),
    /// In order. `None` marks the word itself wherever it is written.
    places: Option<Vec<SymbolMark>>,
}

/// The marks of the line that is painted. One that is wrapped has many rows and is searched once for all of them.
#[derive(Default)]
pub(super) struct LineMarks {
    line: Option<usize>,
    selection: Vec<(usize, usize)>,
    symbol: Vec<(usize, usize, bool)>,
}

impl LineMarks {
    fn go_to(&mut self, editor: &CodeEditor, line: usize) {
        if self.line != Some(line) {
            let (selection, symbol) = (editor.selection_marks_on(line), editor.symbol_marks_on(line));
            *self = Self { line: Some(line), selection, symbol };
        }
    }
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// Where `needle` is in a line, as a word of its own if `whole`.
fn finds<'a>(line: &'a str, needle: &'a str, whole: bool) -> impl Iterator<Item = (usize, usize)> + 'a {
    line.match_indices(needle).map(|(at, found)| (at, at + found.len())).filter(move |&(from, to)| {
        !whole || !line[..from].ends_with(is_word) && !line[to..].starts_with(is_word)
    })
}

impl CodeEditor {
    /// The word that a lone caret is on. Numbers are none.
    pub fn word_at_caret(&self) -> Option<(TextPosition, TextPosition)> {
        if self.doc.has_selection() || self.doc.has_extra_carets() {
            return None;
        }
        let caret = self.doc.caret();
        let (start, end) = self.doc.word_at(caret);
        let word = &self.doc.line_at(caret.line)[start..end];
        let named = word.chars().next().is_some_and(|ch| !ch.is_numeric());
        named.then(|| (TextPosition::new(caret.line, start), TextPosition::new(caret.line, end)))
    }

    /// Whether the marks are for the word the caret is on now.
    pub fn symbol_is_marked(&self) -> bool {
        self.shown_symbol().is_some()
    }

    fn shown_symbol(&self) -> Option<&Symbol> {
        let symbol = self.marks.symbol.as_ref()?;
        (symbol.version == self.doc.version() && self.word_at_caret() == Some(symbol.word)).then_some(symbol)
    }

    /// Every place the symbol at the caret is used at, if a language server has said so.
    pub(super) fn symbol_places(&self) -> &[SymbolMark] {
        self.shown_symbol().and_then(|symbol| symbol.places.as_deref()).unwrap_or_default()
    }

    /// Marks the places a language server says the symbol at the caret is used at, or with `None` every place its
    /// word is written at. The marks go as soon as the caret leaves the word.
    pub fn mark_symbol(&mut self, places: Option<Vec<SymbolMark>>) {
        let places = places.map(|mut places| {
            places.sort_by_key(|mark| (mark.start, mark.end));
            places
        });
        let version = self.doc.version();
        self.marks.symbol = self.word_at_caret().map(|word| Symbol { version, word, places });
        self.annotations.request_redraw();
    }

    pub fn clear_symbol_marks(&mut self) {
        if self.marks.symbol.take().is_some() {
            self.annotations.request_redraw();
        }
    }

    /// Moves the caret to the next marked place, or to the one before, and round the whole text. Without marks the word
    /// at the caret is looked for. `false` when there is no other place.
    pub fn go_to_symbol_mark(&mut self, forward: bool) -> bool {
        if !self.symbol_is_marked() {
            self.mark_symbol(None);
        }
        let Some(symbol) = self.shown_symbol() else { return false };
        let (here, end) = symbol.word;
        let places: Vec<TextPosition> = match &symbol.places {
            Some(places) => places.iter().map(|mark| mark.start).collect(),
            None => {
                let word = &self.doc.line_at(here.line)[here.column..end.column];
                let on = |line| finds(self.doc.line_at(line), word, true).map(move |(from, _)| TextPosition::new(line, from));
                (0..self.doc.line_count()).flat_map(on).collect()
            }
        };
        let to = if forward {
            places.iter().find(|place| **place > here).or(places.first())
        } else {
            places.iter().rfind(|place| **place < here).or(places.last())
        };
        let Some(&to) = to.filter(|place| **place != here) else { return false };
        self.doc.move_to(to, false);
        // The marks are the same ones from here, so they stay.
        if let Some(word) = self.word_at_caret()
            && let Some(symbol) = &mut self.marks.symbol
        {
            symbol.word = word;
        }
        self.reveal_caret();
        true
    }

    /// The marked pieces of a line, each with whether it is written there.
    pub fn symbol_marks_on(&self, line: usize) -> Vec<(usize, usize, bool)> {
        let Some(symbol) = self.shown_symbol() else {
            return Vec::new();
        };
        let text = self.doc.line_at(line);
        let Some(places) = &symbol.places else {
            let (start, end) = symbol.word;
            let word = &self.doc.line_at(start.line)[start.column..end.column];
            return finds(text, word, true).map(|(from, to)| (from, to, false)).collect();
        };
        let first = places.partition_point(|mark| mark.end.line < line);
        places[first..]
            .iter()
            .take_while(|mark| mark.start.line <= line)
            .map(|mark| {
                let from = if mark.start.line == line { mark.start.column } else { 0 };
                let to = if mark.end.line == line { mark.end.column } else { text.len() };
                (from.min(text.len()), to.min(text.len()), mark.writes)
            })
            .collect()
    }

    /// The other places of a line that say the same as what is selected.
    pub fn selection_marks_on(&self, line: usize) -> Vec<(usize, usize)> {
        let (start, end) = (self.doc.selection_start(), self.doc.selection_end());
        if start.line != end.line || !(1..=LONGEST_SELECTION).contains(&(end.column - start.column)) {
            return Vec::new();
        }
        let said = &self.doc.line_at(start.line)[start.column..end.column];
        // One letter or a bracket is everywhere, and more than that is not what is looked for.
        if said.trim().is_empty() || said.chars().nth(1).is_none() {
            return Vec::new();
        }
        let selected = |from: TextPosition, to: TextPosition| {
            let more = self.doc.extra_carets().iter().any(|at| at.start() < to && at.end() > from);
            more || start < to && end > from
        };
        finds(self.doc.line_at(line), said, false)
            .filter(|&(from, to)| !selected(TextPosition::new(line, from), TextPosition::new(line, to)))
            .collect()
    }

    pub(super) fn paint_marks(
        &self,
        canvas: &mut Canvas,
        line: usize,
        (row_start, row_end): (usize, usize),
        row: &Row,
        (y, row_h): (f32, f32),
        theme: &Theme,
        marks: &mut LineMarks,
    ) {
        marks.go_to(self, line);
        let mut mark = |from: usize, to: usize, color: Color| {
            let (from, to) = (from.max(row_start), to.min(row_end));
            if from < to {
                for (x, width) in row.boxes(from, to) {
                    canvas.rounded_rect(Rect::new(x, y + 1.0, width, (row_h - 2.0).max(2.0)), 3.0, color);
                }
            }
        };
        // Both are in the order of their starts.
        for &(from, to) in marks.selection.iter().take_while(|(from, _)| *from < row_end) {
            mark(from, to, theme.selection.with_alpha(theme.selection.a * 0.55));
        }
        for &(from, to, writes) in marks.symbol.iter().take_while(|(from, ..)| *from < row_end) {
            let color = if writes { theme.accent.with_alpha(0.26) } else { theme.ink().with_alpha(0.11) };
            mark(from, to, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: usize, column: usize) -> TextPosition {
        TextPosition::new(line, column)
    }

    #[test]
    fn the_word_at_the_caret_is_marked_until_the_caret_leaves_it() {
        let mut editor = CodeEditor::new("let max = 1;\nmax + maximum + max");
        editor.document_mut().move_to(at(0, 5), false);
        assert!(editor.symbol_marks_on(1).is_empty(), "nobody asked yet");
        editor.mark_symbol(None);
        assert_eq!(editor.symbol_marks_on(1), [(0, 3, false), (16, 19, false)]);
        editor.document_mut().move_to(at(0, 7), false);
        assert_eq!(editor.symbol_marks_on(1).len(), 2, "still the same word");
        editor.document_mut().move_to(at(0, 1), false);
        assert!(editor.symbol_marks_on(1).is_empty());
        editor.document_mut().move_to(at(0, 5), false);
        editor.mark_symbol(None);
        editor.document_mut().insert("i");
        assert!(editor.symbol_marks_on(1).is_empty(), "the text is another");
    }

    #[test]
    fn the_places_of_a_server_come_before_the_word() {
        let mut editor = CodeEditor::new("let max = 1;\nmax + self.max\nmax = 2");
        editor.document_mut().move_to(at(0, 4), false);
        let mark = |line, from, to, writes| SymbolMark { start: at(line, from), end: at(line, to), writes };
        editor.mark_symbol(Some(vec![mark(2, 0, 3, true), mark(1, 0, 3, false), mark(0, 4, 7, true)]));
        assert!(editor.symbol_is_marked());
        assert_eq!(editor.symbol_marks_on(0), [(4, 7, true)]);
        assert_eq!(editor.symbol_marks_on(1), [(0, 3, false)]);
        assert_eq!(editor.symbol_marks_on(2), [(0, 3, true)]);
    }

    #[test]
    fn the_caret_goes_from_one_marked_place_to_the_next_and_round_the_text() {
        let mut editor = CodeEditor::new("let max = 1;\nmaximum + max\nmax");
        editor.document_mut().move_to(at(0, 5), false);
        let mut next = |forward| (editor.go_to_symbol_mark(forward), editor.document().caret());
        assert_eq!(next(true), (true, at(1, 10)));
        assert_eq!(next(true), (true, at(2, 0)));
        assert_eq!(next(true), (true, at(0, 4)));
        assert_eq!(next(false), (true, at(2, 0)));
        assert_eq!(editor.symbol_marks_on(1), [(10, 13, false)], "the marks stay");

        let mark = |line, from, to| SymbolMark { start: at(line, from), end: at(line, to), writes: false };
        editor.mark_symbol(Some(vec![mark(2, 0, 3), mark(0, 4, 7)]));
        assert!(editor.go_to_symbol_mark(true));
        assert_eq!(editor.document().caret(), at(0, 4), "only the places that the server named");
        editor.document_mut().move_to(at(1, 8), false);
        assert!(!editor.go_to_symbol_mark(true), "no word is there");
    }

    /// A file in one line has as many rows as the view, and each search of it takes time.
    #[test]
    fn a_wrapped_line_is_searched_once_for_all_its_rows() {
        let mut editor = CodeEditor::new("one two one\ntwo one");
        editor.document_mut().select(at(0, 0), at(0, 3));
        let mut marks = LineMarks::default();
        marks.go_to(&editor, 0);
        assert_eq!(marks.selection, [(8, 11)]);
        marks.selection.push((20, 23));
        marks.go_to(&editor, 0);
        assert_eq!(marks.selection.len(), 2, "the next row of the same line");
        marks.go_to(&editor, 1);
        assert_eq!(marks.selection, [(4, 7)]);
    }

    #[test]
    fn what_is_selected_is_marked_where_it_is_said_again() {
        let mut editor = CodeEditor::new("a.go() + b.go()\n.go .go");
        editor.document_mut().select(at(0, 1), at(0, 4));
        assert_eq!(editor.selection_marks_on(0), [(10, 13)]);
        assert_eq!(editor.selection_marks_on(1), [(0, 3), (4, 7)]);
        editor.document_mut().select(at(0, 1), at(0, 2));
        assert!(editor.selection_marks_on(1).is_empty(), "one letter is everywhere");
    }
}
