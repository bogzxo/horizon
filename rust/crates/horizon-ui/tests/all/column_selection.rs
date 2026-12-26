//! The same columns of many lines, selected with the mouse and with the keys. Columns are those that are seen, so each `=` of the text
//! here is in one, although tabs and short words stand before them.
use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, Modifiers, MouseButton, Phase, Pointer};
use horizon_text::TextPosition;
use horizon_ui::{EventCtx, Widget, editor::CodeEditor};

const TEXT: &str = "one\t\t= 1\nthree\t= 2\nx\nsevens\t= 3 and more";
const BOUNDS: Rect = Rect::new(0., 0., 700., 400.);
const BOX: Modifiers = Modifiers { shift: true, alt: true, control: false, super_key: false };
const NONE: Modifiers = Modifiers { shift: false, alt: false, control: false, super_key: false };

struct Rig {
    editor: CodeEditor,
    font: Font,
    time: f64,
}

impl Rig {
    fn new() -> Self {
        let mut editor = CodeEditor::new(TEXT);
        editor.set_tab_size(4);
        editor.set_minimap(false);
        Self { editor, font: Font::mono(), time: 0. }
    }

    /// The middle of the row of a line, where a column is seen to begin.
    fn at(&self, line: usize, column: usize) -> Vec2 {
        let place = |line, column| {
            let at = TextPosition::new(line, column);
            self.editor.position_screen_pos(BOUNDS, &self.font, at).expect("a line that is seen")
        };
        let (start, next, below) = (place(0, 0), place(0, 1), place(1, 0));
        let row = below.y - start.y;
        Vec2::new(start.x + (next.x - start.x) * column as f32, place(line, 0).y - row / 2.)
    }

    fn event(&mut self, event: InputEvent, mouse: Vec2, modifiers: Modifiers) {
        self.time += 1.;
        let mut ctx = EventCtx::new(BOUNDS, BOUNDS, true, false, false, true, self.font.clone());
        self.editor.event(&mut ctx, &Event { time: self.time, mouse, modifiers, event });
    }

    fn drag(&mut self, from: Vec2, to: Vec2, modifiers: Modifiers) {
        for (phase, at) in [(Phase::Down, from), (Phase::Move, to), (Phase::Up, to)] {
            self.event(InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)), at, modifiers);
        }
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.event(InputEvent::key(key, true), Vec2::ZERO, modifiers);
    }

    fn selected(&self) -> String {
        self.editor.document().selected_text_of_every()
    }
}

#[test]
fn a_drag_with_shift_and_alt_selects_the_columns_from_the_caret_on() {
    let mut rig = Rig::new();
    let (from, to) = (rig.at(0, 8), rig.at(3, 9));
    rig.drag(from, from, NONE);
    assert_eq!(rig.editor.document().caret(), TextPosition::new(0, 5));
    rig.drag(rig.at(1, 10), to, BOX);
    assert_eq!(rig.selected(), "=\n=\n=", "the line that ends before them is left out");
    // The next one starts where the box did.
    rig.drag(rig.at(1, 9), rig.at(1, 9), BOX);
    assert_eq!(rig.selected(), "=\n=");
}

#[test]
fn in_the_mode_for_it_every_drag_selects_columns() {
    let mut rig = Rig::new();
    let (from, to) = (rig.at(0, 8), rig.at(3, 9));
    rig.drag(from, to, NONE);
    assert!(rig.selected().starts_with("= 1\nthree"), "{}", rig.selected());
    rig.editor.set_column_selection(true);
    rig.drag(from, to, NONE);
    assert_eq!(rig.selected(), "=\n=\n=");
    // A box can start in the empty room after a line.
    rig.drag(rig.at(2, 8), to, NONE);
    assert_eq!(rig.selected(), "=");
    rig.drag(rig.at(3, 14), rig.at(0, 8), NONE);
    assert_eq!(rig.selected(), "= 1\n= 2\n= 3 an", "in the order of the text, also when dragged up");
}

#[test]
fn columns_are_selected_with_the_keys_alone() {
    let keys = Modifiers { control: cfg!(not(target_os = "macos")), super_key: cfg!(target_os = "macos"), ..BOX };
    let shift = Modifiers { shift: true, ..NONE };
    for (is_mode, held) in [(false, keys), (true, shift), (true, keys)] {
        let mut rig = Rig::new();
        rig.editor.set_column_selection(is_mode);
        rig.editor.document_mut().move_to(TextPosition::new(0, 5), false);
        for key in [Key::Right, Key::Down, Key::Down, Key::Down] {
            rig.key(key, held);
        }
        assert_eq!(rig.selected(), "=\n=\n=", "{is_mode}");
        rig.key(Key::PageUp, held);
        assert_eq!(rig.selected(), "=", "{is_mode}");
        rig.key(Key::PageDown, held);
        rig.event(InputEvent::Text(":".into()), Vec2::ZERO, NONE);
        assert_eq!(rig.editor.document().text(), TEXT.replace('=', ":"), "{is_mode}");
    }
    // Without the mode, Shift and an arrow key select text as ever.
    let mut rig = Rig::new();
    rig.key(Key::Down, shift);
    assert_eq!(rig.selected(), "one\t\t= 1\n");
}
