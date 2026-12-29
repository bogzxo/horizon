//! Lines that stand for those after them: the heads of excerpts, when one text has pieces of several files.
//!
//! The text has a line of its own for each head, so that it can be split again. The editor shows the name of the file there, and
//! beside the lines after it the numbers that they have in their file.
use std::cell::Ref;

use super::*;
use crate::Theme;
use crate::look::{files, icon, space, text};

/// The head of an excerpt.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineHead {
    /// The whole line as it stands in the text. Where somebody changed it the text is shown, so that nothing they wrote is hidden.
    pub line: String,
    /// The file.
    pub name: String,
    /// Where it lies, quiet behind the name.
    pub folder: String,
    /// At the right end, such as "lines 4 to 12".
    pub note: String,
    /// The number of the line after the head.
    pub first: u32,
}

#[derive(Clone, Default)]
pub(super) struct Heads {
    /// What the line of every head begins with.
    mark: String,
    heads: Vec<LineHead>,
    found: RefCell<Found>,
    pressed: Option<usize>,
}

/// The lines that begin with the mark, with which head each of them is, for one text.
#[derive(Clone, Default)]
struct Found {
    text: Option<(u64, u64)>,
    lines: Vec<(usize, Option<usize>)>,
}

impl CodeEditor {
    /// The heads in the order of the text. `mark` is what their lines begin with. The empty line before a head and the one at the
    /// end of the text belong to no file and have no number.
    pub fn set_line_heads(&mut self, mark: &str, heads: Vec<LineHead>) {
        if self.heads.mark == mark && self.heads.heads == heads {
            return;
        }
        self.heads = Heads { mark: mark.to_owned(), heads, ..Heads::default() };
        self.gutter.ask_redraw();
    }

    #[must_use]
    pub fn line_heads(&self) -> &[LineHead] {
        &self.heads.heads
    }

    #[must_use]
    pub const fn has_head_press(&self) -> bool {
        self.heads.pressed.is_some()
    }

    /// The head whose name was pressed since the last call.
    pub fn take_head_press(&mut self) -> Option<usize> {
        self.heads.pressed.take()
    }

    fn found_heads(&self) -> Ref<'_, [(usize, Option<usize>)]> {
        let text = Some(self.doc.text_key());
        if self.heads.found.borrow().text != text {
            let mut lines = Vec::with_capacity(self.heads.heads.len());
            for line in 0..self.doc.line_count() {
                let said = self.doc.line_at(line);
                if said.starts_with(&self.heads.mark) {
                    let head = self.heads.heads.get(lines.len()).is_some_and(|head| head.line == said);
                    lines.push((line, head.then_some(lines.len())));
                }
            }
            self.heads.found.replace(Found { text, lines });
        }
        Ref::map(self.heads.found.borrow(), |found| found.lines.as_slice())
    }

    pub(super) const fn has_heads(&self) -> bool {
        !self.heads.heads.is_empty()
    }

    /// Which head a line is.
    pub(super) fn head_at(&self, line: usize) -> Option<usize> {
        if !self.has_heads() {
            return None;
        }
        let found = self.found_heads();
        found.binary_search_by_key(&line, |&(at, _)| at).ok().and_then(|at| found[at].1)
    }

    /// The line of the head that a line is under. None for a head itself.
    pub(super) fn head_above(&self, line: usize) -> Option<usize> {
        if !self.has_heads() {
            return None;
        }
        let found = self.found_heads();
        let at = found.partition_point(|&(at, _)| at < line);
        let is_head = found.get(at).is_some_and(|&(next, _)| next == line);
        found[..at].last().filter(|(_, head)| head.is_some() && !is_head).map(|&(at, _)| at)
    }

    /// The number beside a line: its own one, or the one it has in the file it is from.
    pub(super) fn number_of(&self, line: usize) -> Option<usize> {
        if !self.has_heads() {
            return Some(line + 1);
        }
        let at = self.head_above(line)?;
        let head = &self.heads.heads[self.head_at(at)?];
        let found = self.found_heads();
        let is_between = line + 1 == self.doc.line_count() || found.binary_search_by_key(&(line + 1), |&(at, _)| at).is_ok();
        (!is_between).then(|| head.first as usize + line - at - 1)
    }

    /// The largest number beside a line.
    pub(super) fn biggest_number(&self) -> usize {
        if !self.has_heads() {
            return self.doc.line_count().max(1);
        }
        let found = self.found_heads();
        let ends = found.iter().skip(1).map(|&(at, _)| at).chain([self.doc.line_count()]);
        // The line of the head itself has no number.
        let last = found.iter().zip(ends).filter_map(|(&(at, head), end)| Some(self.heads.heads[head?].first as usize + (end - at).saturating_sub(2)));
        last.max().unwrap_or(1)
    }

    /// Where the name of a head stands, with its icon.
    fn head_name_place(&self, head: &LineHead, row: Rect, text_x: f32) -> Rect {
        let wide = icon::USUAL + space::INNER + parts::bold().measure(&head.name, self.font_px).x;
        Rect::new(text_x, row.y, wide.min((row.right() - text_x).max(0.0)), row.height)
    }

    /// Shows a head in the row of its line. `text_x` is where the text of the editor begins.
    pub(super) fn paint_line_head(&self, canvas: &mut Canvas, theme: &Theme, row: Rect, text_x: f32, head: usize) {
        let head = &self.heads.heads[head];
        let small = self.font_px * text::SMALL / text::NAME;
        canvas.fill_rect(row, theme.panel());
        parts::rule(canvas, theme, row.x, row.y, row.width);
        let name = self.head_name_place(head, row, text_x);
        files::sign(canvas, theme, Rect::new(name.x, row.y, icon::USUAL, row.height), &head.name, false);
        let at = name.x + icon::USUAL + space::INNER;
        let end = parts::word(canvas, parts::bold(), Rect::new(at, row.y, name.right() - at, row.height), &head.name, self.font_px, theme.ink());
        let from = end + space::GAP;
        let rest = Rect::new(from, row.y, (row.right() - space::EDGE - from).max(0.0), row.height);
        let font = Font::ui();
        let folder = font.measure(&head.folder, small).x;
        // The folder says more than the lines, which the numbers beside them say as well.
        let left = if folder + space::APART + font.measure(&head.note, small).x <= rest.width {
            parts::word_at_end(canvas, &font, rest, &head.note, small, theme.quiet())
        } else {
            rest.right()
        };
        let folder = Rect::new(rest.x, rest.y, (left - rest.x).max(0.0), rest.height);
        parts::word(canvas, &font, folder, &head.folder, small, theme.quiet());
    }

    /// The head whose name is at a point.
    pub(super) fn head_name_at(&self, bounds: Rect, font: &Font, point: Vec2) -> Option<usize> {
        if !self.has_heads() || !bounds.contains(point) {
            return None;
        }
        let h = self.effective_line_height(font);
        let in_view = ((point.y - bounds.y) / h).floor();
        let (line, y) = if let Some(&line) = self.headers_on_top(bounds, font).get(in_view as usize) {
            (line, bounds.y + in_view * h)
        } else {
            let scroll = self.scroll.get().y;
            let row = ((point.y - bounds.y + scroll) / h).floor();
            let (_, rows) = self.visible_rows_in_window(bounds, font, row.max(0.0) as usize, 1);
            let shown = rows.first().filter(|row| row.block.is_none() && row.preview.is_none() && !row.above_lens)?;
            (shown.line, bounds.y + row * h - scroll)
        };
        let head = self.head_at(line)?;
        let row = Rect::new(bounds.x, y, bounds.width, h);
        let name = self.head_name_place(&self.heads.heads[head], row, self.text_origin_x(bounds, font));
        name.contains(point).then_some(head)
    }

    /// A press on the name of a head, which is for whoever knows the file.
    pub(super) fn press_head(&mut self, bounds: Rect, font: &Font, point: Vec2) -> bool {
        self.heads.pressed = self.head_name_at(bounds, font, point);
        self.heads.pressed.is_some()
    }
}

#[cfg(test)]
mod tests {
    use horizon_input::{Modifiers, Pointer};

    use super::*;

    const VIEW: Rect = Rect::new(0.0, 0.0, 700.0, 200.0);

    fn excerpts() -> CodeEditor {
        let mut code = CodeEditor::new("# a\none\ntwo\n\n# b\nthree\n");
        let head = |line: &str, name: &str, first| LineHead {
            line: line.to_owned(),
            name: name.to_owned(),
            folder: "src".to_owned(),
            note: "lines".to_owned(),
            first,
        };
        code.set_line_heads("# ", vec![head("# a", "a.rs", 40), head("# b", "b.rs", 7)]);
        code
    }

    fn numbers(code: &CodeEditor) -> Vec<Option<usize>> {
        (0..code.document().line_count()).map(|line| code.number_of(line)).collect()
    }

    fn painted(code: &CodeEditor) -> Canvas {
        let mut canvas = Canvas::new();
        code.paint(&mut Paint {
            canvas: &mut canvas,
            font: &Font::mono(),
            theme: &Theme::dark(),
            bounds: VIEW,
            viewport: VIEW,
            scale: 1.0,
            focused: true,
            hovered: false,
            pressed: false,
            enabled: true,
        });
        canvas
    }

    #[test]
    fn lines_have_the_numbers_of_their_files() {
        let mut code = excerpts();
        assert_eq!(numbers(&code), [None, Some(40), Some(41), None, None, Some(7), None]);
        assert_eq!(code.biggest_number(), 42, "with the blank line");
        code.document_mut().move_to(TextPosition::new(1, 3), false);
        code.insert_text("\nand");
        assert_eq!(numbers(&code), [None, Some(40), Some(41), Some(42), None, None, Some(7), None]);
        assert_eq!((code.head_above(6), code.head_above(5), code.sticky_lines(6)), (Some(5), None, vec![5]));
    }

    /// Somebody who changes the line of a head sees what they wrote, not the name over it.
    #[test]
    fn a_changed_head_is_text_again() {
        let mut code = excerpts();
        assert_eq!((code.head_at(0), code.head_at(1), code.head_at(4)), (Some(0), None, Some(1)));
        code.document_mut().move_to(TextPosition::new(0, 3), false);
        code.insert_text("bc");
        assert_eq!((code.head_at(0), code.head_at(4)), (None, Some(1)));
        assert_eq!(numbers(&code), [None, None, None, None, None, Some(7), None]);
        code.set_line_heads("", Vec::new());
        assert_eq!(numbers(&code)[..3], [Some(1), Some(2), Some(3)]);
    }

    #[test]
    fn a_press_on_the_name_asks_for_the_file_and_one_beside_it_does_not() {
        let mut code = excerpts();
        painted(&code);
        let font = Font::mono();
        let (x, h) = (code.text_origin_x(VIEW, &font), code.effective_line_height(&font));
        let press = |code: &mut CodeEditor, at: Vec2, modifiers: Modifiers| {
            let event = InputEvent::Pointer(Pointer::mouse(Phase::Down, at, MouseButton::Left));
            let mut ctx = EventCtx::new(VIEW, VIEW, true, true, false, true, Font::mono());
            code.event(&mut ctx, &Event { time: 1.0, event, modifiers, mouse: at });
            code.take_head_press()
        };
        let name = Vec2::new(x + 30.0, h * 4.5);
        assert_eq!(press(&mut code, name, Modifiers::default()), Some(1));
        assert_eq!(press(&mut code, name, Modifiers { shift: true, ..Modifiers::default() }), None);
        assert_eq!(press(&mut code, Vec2::new(500.0, h * 4.5), Modifiers::default()), None);
        assert_eq!(press(&mut code, Vec2::new(x + 30.0, h * 1.5), Modifiers::default()), None);
        assert_eq!(code.cursor(VIEW, name), Some(Cursor::Pointer));
    }

    #[test]
    fn a_head_is_drawn_from_edge_to_edge_in_place_of_its_line() {
        let wide = |code: &CodeEditor| painted(code).quad_geometry().filter(|(_, quad)| quad.width > 600.0 && quad.height > 10.0 && quad.height < 60.0).count();
        let mut code = excerpts();
        code.set_minimap(false);
        let with = wide(&code);
        code.set_line_heads("", Vec::new());
        assert_eq!(with - wide(&code), 1, "the second head, and the first one in place of the band of the caret's line");
    }
}
