//! Selected text pulled to another place with the mouse. With Ctrl held where it is let go a copy lands there.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_text::TextPosition;

use super::CodeEditor;
use super::shaped::Row;
use crate::Theme;

/// How far the pointer goes before a press on selected text is a pull and no longer a click.
const PULL_FROM: f32 = 5.0;

#[derive(Clone, Copy, Debug)]
pub(super) struct TextDrag {
    pressed: Vec2,
    at: TextPosition,
    /// Where the text would land. `None` while it is still a click.
    lands: Option<TextPosition>,
    /// The text it was taken hold of in. In another one the places mean something else.
    version: u64,
}

impl CodeEditor {
    /// Takes hold of the selected text when the press at `at` is on it. While every drag selects columns, one that begins
    /// there does as well.
    pub(super) fn hold_text(&mut self, at: TextPosition, pressed: Vec2) -> bool {
        let (start, end) = (self.doc.selection_start(), self.doc.selection_end());
        let on_it = start < end && at >= start && at < end;
        if self.read_only || self.column_selection || self.doc.has_extra_carets() || !on_it {
            return false;
        }
        self.text_drag = Some(TextDrag { pressed, at, lands: None, version: self.doc.version() });
        true
    }

    /// The pointer went on to `to` with text in it. `false` when it holds none.
    pub(super) fn pull_text(&mut self, to: TextPosition, point: Vec2) -> bool {
        let Some(drag) = &mut self.text_drag else {
            return false;
        };
        if drag.version != self.doc.version() {
            drag.lands = None;
        } else if drag.lands.is_some() || (point - drag.pressed).length() >= PULL_FROM {
            drag.lands = Some(to);
        }
        true
    }

    /// The button was let go. A press that never moved puts the caret there, as any other does, and is answered with
    /// `true`. When the text was changed meanwhile, by an agent for example, nothing happens.
    pub(super) fn drop_text(&mut self, copy: bool) -> bool {
        let Some(drag) = self.text_drag.take().filter(|drag| drag.version == self.doc.version()) else {
            return false;
        };
        match drag.lands {
            None => self.doc.move_to(drag.at, false),
            Some(to) => {
                if self.doc.move_selected_text(to, copy) {
                    self.after_edit();
                }
            }
        }
        drag.lands.is_none()
    }

    pub(super) fn is_pulling_text(&self) -> bool {
        self.text_drag.is_some_and(|drag| drag.lands.is_some())
    }

    /// The line where the text would land.
    pub(super) fn paint_text_drag(
        &self,
        canvas: &mut Canvas,
        line: usize,
        (start, end, last): (usize, usize, bool),
        row: &Row,
        (y, row_h): (f32, f32),
        theme: &Theme,
    ) {
        let Some(to) = self.text_drag.and_then(|drag| drag.lands).filter(|to| to.line == line) else {
            return;
        };
        if to.column >= start && (to.column < end || last && to.column == end) {
            let x = row.x_at(to.column, self.affinity(to));
            canvas.fill_rect(Rect::new(x - 1.0, y, 2.0, row_h), theme.ink().with_alpha(0.8));
        }
    }
}

#[cfg(test)]
mod tests {
    use horizon_graphics::Font;
    use horizon_input::{Event, InputEvent, Modifiers, MouseButton, Phase, Pointer};

    use super::*;
    use crate::{EventCtx, Widget};

    fn at(line: usize, column: usize) -> TextPosition {
        TextPosition::new(line, column)
    }

    fn holding() -> CodeEditor {
        let mut editor = CodeEditor::new("one two\nthree");
        editor.document_mut().select(at(0, 0), at(0, 4));
        assert!(!editor.hold_text(at(0, 4), Vec2::ZERO), "behind the selection");
        assert!(editor.hold_text(at(0, 1), Vec2::ZERO));
        editor
    }

    #[test]
    fn selected_text_lands_where_it_is_let_go() {
        let mut editor = holding();
        assert!(editor.pull_text(at(1, 5), Vec2::new(40.0, 20.0)));
        assert!(editor.is_pulling_text());
        editor.drop_text(false);
        assert_eq!(editor.document().text(), "two\nthreeone ");
        let mut editor = holding();
        editor.pull_text(at(1, 0), Vec2::new(0.0, 20.0));
        editor.drop_text(true);
        assert_eq!(editor.document().text(), "one two\none three");
    }

    #[test]
    fn text_that_changed_meanwhile_is_let_go() {
        let mut editor = holding();
        editor.pull_text(at(1, 5), Vec2::new(40.0, 20.0));
        let line = horizon_text::TextEdit { start: at(0, 0), end: at(0, 0), text: "new\n".to_owned() };
        assert!(editor.document_mut().apply_edits(&[line]));
        assert!(editor.pull_text(at(1, 2), Vec2::new(40.0, 20.0)), "nothing is chosen instead");
        assert!(!editor.is_pulling_text());
        assert!(!editor.drop_text(false));
        assert_eq!(editor.document().text(), "new\none two\nthree");
    }

    #[test]
    fn a_drag_that_is_cancelled_is_over() {
        let bounds = Rect::new(0.0, 0.0, 800.0, 400.0);
        let mut ctx = EventCtx::new(bounds, bounds, true, false, false, true, Font::mono());
        let mut send = |editor: &mut CodeEditor, phase, at| {
            let event = InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left));
            editor.event(&mut ctx, &Event { time: 0.0, event, modifiers: Modifiers::default(), mouse: at });
        };
        for carried in [true, false] {
            let mut editor = CodeEditor::new("a row of words\n".repeat(10));
            let text = editor.document().text();
            if carried {
                editor.document_mut().select_all();
            }
            let from = Vec2::new(150.0, 100.0);
            send(&mut editor, Phase::Down, from);
            assert_eq!(editor.text_drag.is_some(), carried);
            send(&mut editor, Phase::Move, from + Vec2::new(0.0, 40.0));
            let chosen = (editor.document().anchor(), editor.document().caret());
            send(&mut editor, Phase::Cancel, from + Vec2::new(0.0, 40.0));
            send(&mut editor, Phase::Move, from + Vec2::new(0.0, 80.0));
            send(&mut editor, Phase::Up, from + Vec2::new(0.0, 80.0));
            assert_eq!((editor.document().anchor(), editor.document().caret()), chosen, "carried {carried}");
            assert_eq!(editor.document().text(), text);
        }
    }

    #[test]
    fn a_click_on_the_selection_puts_the_caret_there() {
        let mut editor = holding();
        editor.pull_text(at(0, 1), Vec2::new(2.0, 1.0));
        editor.drop_text(false);
        assert_eq!(editor.document().text(), "one two\nthree");
        assert!(!editor.document().has_selection());
        assert_eq!(editor.caret_position(), at(0, 1));
    }
}
