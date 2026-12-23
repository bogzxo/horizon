//! The boxes of the find bar are lines of text like any other, and what is typed there stays there.
use horizon_core::Rect;
use horizon_input::{InputEvent, InputState, Key, Modifiers};
use horizon_ui::{Ui, WidgetId, editor::CodeEditor};

const SCREEN: Rect = Rect::new(0., 0., 1000., 700.);
const TEXT: &str = "one two\nthree two\n";

struct Bench {
    ui: Ui,
    input: InputState,
    id: WidgetId,
}

impl Bench {
    fn new() -> Self {
        let mut editor = CodeEditor::new(TEXT);
        editor.set_minimap(false);
        let mut ui = Ui::new();
        let id = ui.add(editor);
        let mut bench = Self {
            ui,
            input: InputState::default(),
            id,
        };
        bench.frame();
        bench.ui.set_focus(Some(id));
        bench.editor().open_find(true);
        bench.frame();
        bench
    }

    fn editor(&mut self) -> &mut CodeEditor {
        self.ui.get_mut(self.id).expect("the editor")
    }

    fn frame(&mut self) {
        self.ui.update(&self.input, SCREEN, 0.016);
        self.input.end_frame();
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.input.push(InputEvent::Modifiers(modifiers));
        self.input.push(InputEvent::key(key, true));
        self.input.push(InputEvent::key(key, false));
        self.input.push(InputEvent::Modifiers(Modifiers::default()));
        self.frame();
    }

    fn typed(&mut self, text: &str) {
        self.input.push(InputEvent::Text(text.into()));
        self.frame();
    }

    fn texts(&mut self) -> (String, String) {
        let (find, replace) = self.editor().find_texts();
        (find.to_owned(), replace.to_owned())
    }
}

fn shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..Modifiers::default()
    }
}

/// Control, or Command on a Mac.
fn primary() -> Modifiers {
    Modifiers {
        control: cfg!(not(target_os = "macos")),
        super_key: cfg!(target_os = "macos"),
        ..Modifiers::default()
    }
}

#[test]
fn the_box_is_edited_like_any_line_of_text() {
    let mut bench = Bench::new();
    let none = Modifiers::default();
    bench.typed("two");
    bench.key(Key::Home, none);
    bench.key(Key::Delete, none);
    bench.typed("t");
    assert_eq!(bench.texts().0, "two");
    bench.key(Key::Right, shift());
    bench.typed("o");
    assert_eq!(bench.texts().0, "too");
    bench.key(Key::A, primary());
    bench.key(Key::C, primary());
    assert_eq!(bench.ui.clipboard_text(), Some("too"));
    bench.key(Key::X, primary());
    assert_eq!(bench.texts().0, "");
    // What is found first is selected, and the box to replace with is the next one.
    bench.typed("two");
    assert_eq!(bench.editor().document().selected_text(), "two");
    bench.key(Key::Tab, none);
    bench.typed("2");
    assert_eq!(bench.texts(), ("two".to_owned(), "2".to_owned()));
}

#[test]
fn no_key_in_the_box_changes_the_text_behind_it() {
    let mut bench = Bench::new();
    bench.typed("two");
    let shifted = Modifiers {
        shift: true,
        ..primary()
    };
    let keys = Key::ALL.iter().copied().filter(|key| {
        !key.is_modifier() && !matches!(key, Key::Enter | Key::KeypadEnter | Key::Escape)
    });
    for key in keys {
        for modifiers in [Modifiers::default(), shift(), primary(), shifted] {
            bench.key(key, modifiers);
            let text = bench.editor().document().text();
            assert_eq!(text, TEXT, "{key:?} with {modifiers:?}");
            assert!(bench.editor().is_find_open(), "{key:?} with {modifiers:?}");
        }
    }
}

#[test]
fn opening_it_again_selects_what_was_looked_for() {
    let mut bench = Bench::new();
    bench.typed("two");
    bench.key(Key::Escape, Modifiers::default());
    assert!(!bench.editor().is_find_open());
    bench
        .editor()
        .document_mut()
        .move_to(Default::default(), false);
    bench.editor().open_find(false);
    bench.typed("three");
    assert_eq!(bench.texts().0, "three");
}

#[test]
fn what_is_found_out_of_sight_comes_to_the_middle() {
    let mut bench = Bench::new();
    let text: String = (0..400).map(|i| format!("line {i}\n")).collect();
    bench.editor().document_mut().set_text(text);
    bench.typed("line 200");
    let font = bench.ui.font.clone();
    let height = bench.editor().effective_line_height(&font);
    let middle = |bench: &mut Bench, line: f32| {
        (line + 0.5) * height - bench.editor().scroll_pixels() - SCREEN.height / 2.0
    };
    assert!(middle(&mut bench, 200.0).abs() < height);
    // The next one is close by, and the view stays where it is.
    let before = bench.editor().scroll_pixels();
    bench.key(Key::A, primary());
    bench.typed("line 203");
    assert_eq!(bench.editor().scroll_pixels(), before);
}
