//! Marks characters that nobody sees or that look like another one, and writes what they seem to be in their place.
use std::ops::Range;

use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_syntax::{SyntaxSpan, UnusualCharacter, unusual_characters};
use horizon_text::{TextEdit, TextPosition};

use super::CodeEditor;
use super::shaped::Row;
use crate::Theme;
use crate::editor_services::TextRange;

/// The width of the mark of a character without one of its own.
const NARROW: f32 = 3.0;

impl CodeEditor {
    /// Whether characters that nobody sees or that look like another one are marked.
    pub fn unicode_highlight(&self) -> bool {
        self.unicode_highlight
    }

    pub fn set_unicode_highlight(&mut self, enabled: bool) {
        self.unicode_highlight = enabled;
    }

    /// The marked characters in a range within one line.
    pub fn unusual_in(&self, range: TextRange) -> Vec<UnusualCharacter> {
        if !self.unicode_highlight || range.start.line >= self.doc.line_count() {
            return Vec::new();
        }
        let line = range.start.line;
        let text = self.doc.line_at(line);
        let to = if range.end.line == line { range.end.column.min(text.len()) } else { text.len() };
        unusual_characters(text, range.start.column..to, self.line_spans(line), self.language)
    }

    /// The marked character that `at` touches. Most of them are in no word that a hover could be about.
    pub fn unusual_at(&self, at: TextPosition) -> Option<TextRange> {
        let text = (at.line < self.doc.line_count()).then(|| self.doc.line_at(at.line))?;
        let (before, after) = text.split_at_checked(at.column)?;
        let from = before.chars().next_back().map_or(at.column, |before| at.column - before.len_utf8());
        let to = after.chars().next().map_or(at.column, |after| at.column + after.len_utf8());
        let around = TextRange::new(TextPosition::new(at.line, from), TextPosition::new(at.line, to));
        // What is right of the pointer is what it is on, if both sides are marked.
        let found = self.unusual_in(around).pop()?;
        Some(TextRange::new(TextPosition::new(at.line, found.start), TextPosition::new(at.line, found.end())))
    }

    /// Writes what the marked characters look like in their place and takes the invisible ones out, in one step to undo. In
    /// the given range, or in what is selected, or in the whole text. Says how many there were.
    pub fn replace_unusual(&mut self, only: Option<TextRange>) -> usize {
        if self.read_only {
            return 0;
        }
        let selected = self.doc.selections();
        let ranges: Vec<(TextPosition, TextPosition)> = match only {
            Some(range) => vec![(range.start, range.end)],
            None if self.doc.has_selection() => selected.iter().map(|at| (at.start(), at.end())).collect(),
            None => {
                let last = self.doc.line_count() - 1;
                self.ensure_highlight_through(last);
                vec![(TextPosition::default(), TextPosition::new(last, self.doc.line_at(last).len()))]
            }
        };
        let mut edits = Vec::new();
        for (start, end) in ranges {
            for line in start.line..=end.line {
                let from = if line == start.line { start.column } else { 0 };
                let to = if line == end.line { end.column } else { self.doc.line_at(line).len() };
                let found = self.unusual_in(TextRange::new(TextPosition::new(line, from), TextPosition::new(line, to)));
                edits.extend(found.iter().map(|found| TextEdit {
                    start: TextPosition::new(line, found.start),
                    end: TextPosition::new(line, found.end()),
                    text: found.replacement().map(String::from).unwrap_or_default(),
                }));
            }
        }
        if edits.is_empty() || !self.doc.apply_edits(&edits) {
            return 0;
        }
        self.after_edit();
        edits.len()
    }

    pub(super) fn paint_unusual(
        &self,
        canvas: &mut Canvas,
        text: &str,
        seen: Range<usize>,
        spans: &[SyntaxSpan],
        row: &Row,
        (y, row_h): (f32, f32),
        theme: &Theme,
    ) {
        let color = theme.warning();
        for found in unusual_characters(text, seen, spans, self.language) {
            let mut boxes = row.boxes(found.start, found.end()).filter(|(_, width)| *width >= NARROW).peekable();
            if boxes.peek().is_none() {
                let at = Rect::new(row.x(found.start) - NARROW * 0.5, y + 1.0, NARROW, row_h - 2.0);
                canvas.fill_rect(at, color.with_alpha(0.9));
            }
            for (x, width) in boxes {
                let at = Rect::new(x, y + 1.0, width, row_h - 2.0);
                canvas.fill_rect(at, color.with_alpha(0.18));
                canvas.stroke_rect(at, 2.0, 1.0, color.with_alpha(0.85));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Widget;
    use horizon_core::Rect;
    use horizon_graphics::Font;
    use horizon_syntax::Language;

    fn editor(text: &str) -> CodeEditor {
        let mut editor = CodeEditor::new(text);
        editor.set_language(Language::Rust);
        editor.set_unicode_highlight(true);
        editor
    }

    fn at(line: usize, column: usize) -> TextPosition {
        TextPosition::new(line, column)
    }

    // The а is a Cyrillic one, and behind the b of the second line stands a space without width.
    const TEXT: &str = "let wаrd = 1;\nlet b\u{200b} = 2;\n// Привет\n";

    #[test]
    fn what_looks_like_something_else_is_replaced_and_what_nobody_sees_goes_in_one_step() {
        let mut editor = editor(TEXT);
        assert_eq!(editor.replace_unusual(None), 2);
        assert_eq!(editor.document().text(), "let ward = 1;\nlet b = 2;\n// Привет\n");
        assert_eq!(editor.replace_unusual(None), 0);
        editor.document_mut().undo();
        assert_eq!(editor.document().text(), TEXT);

        // Only what is selected.
        editor.document_mut().set_caret(at(1, 9), at(1, 0));
        assert_eq!(editor.replace_unusual(None), 1);
        assert_eq!(editor.document().text(), TEXT.replace('\u{200b}', ""));

        editor.read_only = true;
        assert_eq!(editor.replace_unusual(None), 0);
    }

    #[test]
    fn a_character_without_width_is_found_from_both_sides() {
        let editor = editor(TEXT);
        let mark = Some(TextRange::new(at(1, 5), at(1, 8)));
        assert_eq!((editor.unusual_at(at(1, 5)), editor.unusual_at(at(1, 8))), (mark, mark));
        assert_eq!(editor.unusual_at(at(1, 4)), None);
        assert_eq!(editor.unusual_at(at(9, 0)), None);
    }

    #[test]
    fn the_marks_are_painted_and_can_be_turned_off() {
        let shapes = |editor: &CodeEditor| {
            let mut canvas = Canvas::new();
            let bounds = Rect::new(0.0, 0.0, 600.0, 300.0);
            editor.paint(&mut crate::Paint {
                canvas: &mut canvas,
                font: &Font::mono(),
                theme: &Theme::dark(),
                bounds,
                viewport: bounds,
                scale: 1.0,
                focused: false,
                hovered: false,
                pressed: false,
                enabled: true,
            });
            canvas.quad_geometry().count()
        };
        let mut editor = editor(TEXT);
        let marked = shapes(&editor);
        editor.set_unicode_highlight(false);
        assert!(editor.unusual_at(at(1, 5)).is_none());
        let plain = shapes(&editor);
        assert!(marked >= plain + 3, "a frame with its ground and a bar, {marked} and {plain} shapes");
    }
}
