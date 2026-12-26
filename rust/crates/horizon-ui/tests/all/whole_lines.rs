//! Copying and cutting with nothing selected is about the whole line, and never empties the clipboard.
use horizon_core::Rect;
use horizon_input::{InputEvent, InputState, Key, Modifiers};
use horizon_text::TextPosition;
use horizon_ui::{Ui, WidgetId, controls::TextBox, editor::CodeEditor};

const SCREEN: Rect = Rect::new(0., 0., 1000., 700.);
const TEXT: &str = "one\n    two\nthree";

struct Bench {
    ui: Ui,
    input: InputState,
    id: WidgetId,
}

impl Bench {
    fn new(line: usize, column: usize) -> Self {
        let mut editor = CodeEditor::new(TEXT);
        editor.set_minimap(false);
        let to = TextPosition::new(line, column);
        editor.document_mut().move_to(to, false);
        let mut ui = Ui::new();
        let id = ui.add(editor);
        let mut bench = Self {
            ui,
            input: InputState::default(),
            id,
        };
        bench.frame();
        bench.ui.set_focus(Some(id));
        bench
    }

    fn code(&mut self) -> &mut CodeEditor {
        self.ui.get_mut(self.id).expect("the editor")
    }

    fn frame(&mut self) {
        self.ui.update(&self.input, SCREEN, 0.016);
        self.input.end_frame();
    }

    /// Presses a key with Control, or Command on a Mac.
    fn key(&mut self, key: Key, alt: bool) {
        self.input.push(InputEvent::Modifiers(Modifiers {
            control: cfg!(not(target_os = "macos")),
            super_key: cfg!(target_os = "macos"),
            alt,
            ..Modifiers::default()
        }));
        self.input.push(InputEvent::key(key, true));
        self.input.push(InputEvent::key(key, false));
        self.input.push(InputEvent::Modifiers(Modifiers::default()));
        self.frame();
    }

    fn paste(&mut self) {
        let text = self.copied();
        self.input.push(InputEvent::Paste(text));
        self.frame();
    }

    fn copied(&self) -> String {
        self.ui.clipboard_text().unwrap_or_default().to_owned()
    }

    fn state(&mut self) -> (String, TextPosition) {
        let doc = self.code().document();
        (doc.text(), doc.caret())
    }
}

#[test]
fn a_line_is_copied_and_goes_over_the_line_of_the_caret() {
    let mut bench = Bench::new(1, 6);
    bench.key(Key::C, false);
    assert_eq!(bench.copied(), "    two\n");
    assert_eq!(bench.state(), (TEXT.to_owned(), TextPosition::new(1, 6)));
    bench
        .code()
        .document_mut()
        .move_to(TextPosition::new(2, 3), false);
    bench.paste();
    let (text, caret) = bench.state();
    assert_eq!(text, "one\n    two\n    two\nthree");
    assert_eq!(caret, TextPosition::new(3, 3));
    bench.key(Key::Z, false);
    assert_eq!(bench.state().0, TEXT);

    // Something else that was copied goes in where the caret is, and so does a line over a selection.
    bench.input.push(InputEvent::Paste("2\n".to_owned()));
    bench.frame();
    assert_eq!(bench.state().0, "one\n    two\nthr2\nee");
}

#[test]
fn a_line_is_cut_whole_also_the_last_one() {
    let mut bench = Bench::new(2, 1);
    bench.key(Key::X, false);
    assert_eq!(bench.copied(), "three\n");
    assert_eq!(bench.state().0, "one\n    two");
    bench.key(Key::Z, false);
    assert_eq!(bench.state().0, TEXT);
    // With a second modifier it is another shortcut.
    bench.key(Key::X, true);
    assert_eq!(bench.state().0, TEXT);

    let doc = bench.code().document_mut();
    doc.move_to(TextPosition::new(0, 0), false);
    doc.move_to(TextPosition::new(0, 2), true);
    bench.key(Key::X, false);
    assert_eq!(bench.copied(), "on");
    assert_eq!(bench.state().0, "e\n    two\nthree");
    bench.paste();
    assert_eq!(bench.state().0, TEXT);
}

#[test]
fn a_box_with_nothing_selected_leaves_the_clipboard() {
    let mut bench = Bench::new(0, 0);
    bench.key(Key::C, false);
    let input = bench.ui.add(TextBox::new("a name"));
    bench.frame();
    bench.ui.set_focus(Some(input));
    for key in [Key::C, Key::X] {
        bench.key(key, false);
        assert_eq!(bench.copied(), "one\n");
    }
    bench.ui.set_focus(Some(bench.id));
    bench.code().open_find(true);
    bench.frame();
    for key in [Key::C, Key::X] {
        bench.key(key, false);
        assert_eq!(bench.copied(), "one\n");
    }
    assert_eq!(bench.state().0, TEXT);
}

#[test]
fn new_lines_leave_the_line_whole() {
    let mut bench = Bench::new(1, 6);
    bench.key(Key::Enter, false);
    let under = (
        "one\n    two\n    \nthree".to_owned(),
        TextPosition::new(2, 4),
    );
    assert_eq!(bench.state(), under);
    bench.key(Key::Z, false);
    assert_eq!(bench.state().0, TEXT);
    let doc = bench.code().document_mut();
    doc.move_to(TextPosition::new(1, 6), false);
    doc.new_line_above();
    let over = (
        "one\n    \n    two\nthree".to_owned(),
        TextPosition::new(1, 4),
    );
    assert_eq!(bench.state(), over);
    bench.key(Key::Z, false);
    assert_eq!(bench.state().0, TEXT);
}
