//! What is said about a line: the message after its text, and the card over it.
use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_input::{InputEvent, InputState, MouseButton, Phase, Pointer, Scroll};
use horizon_text::TextPosition;
use horizon_tooling::{Diagnostic, DiagnosticSeverity, LspPosition, LspRange};
use horizon_ui::{Ui, WidgetId, editor::CodeEditor, editor_services::HoverInfo};

const SCREEN: Rect = Rect::new(0., 0., 1000., 700.);

struct Bench {
    ui: Ui,
    input: InputState,
    id: WidgetId,
}

impl Bench {
    fn new(text: &str) -> Self {
        let mut editor = CodeEditor::new(text);
        editor.set_minimap(false);
        editor.problem_text = true;
        let mut ui = Ui::new();
        let id = ui.add(editor);
        let mut bench = Self {
            ui,
            input: InputState::default(),
            id,
        };
        bench.frame();
        bench.ui.set_focus(Some(id));
        bench.frame();
        bench
    }

    fn editor(&mut self) -> &mut CodeEditor {
        self.ui.get_mut(self.id).expect("the editor")
    }

    fn frame(&mut self) {
        self.ui.update(&self.input, SCREEN, 0.016);
        self.input.end_frame();
        self.ui.draw(&mut Canvas::new(), 1.);
    }

    fn wrong(&mut self, line: u32, message: &str) {
        let doc = self.editor().document().clone();
        let problem = Diagnostic {
            range: LspRange::new(LspPosition::new(line, 0), LspPosition::new(line, 1)),
            severity: Some(DiagnosticSeverity::Error),
            message: message.into(),
            ..Diagnostic::default()
        };
        let services = self.editor().services_mut();
        services.set_diagnostics_from_lsp(&doc, &[problem]);
        self.frame();
    }

    fn told(&mut self) -> Option<usize> {
        self.editor().services().told_line()
    }

    fn hover(&mut self, line: usize, contents: &str) -> Rect {
        let info = HoverInfo {
            range: None,
            contents: contents.into(),
            action: String::new(),
        };
        self.editor().set_hover_at(info, TextPosition::new(line, 0));
        self.frame();
        let card = self.editor().services().hover_card();
        card.expect("the card is up")
    }
}

#[test]
fn a_message_stands_in_its_line_when_the_line_is_written() {
    let mut bench = Bench::new("one\ntwo\n");
    bench.wrong(0, "nothing is called one");
    assert_eq!(bench.told(), Some(0));

    // While the line is written it says nothing, and it does once the caret was elsewhere.
    bench.input.push(InputEvent::Text("s".into()));
    bench.frame();
    bench.wrong(0, "nothing is called sone");
    assert_eq!(bench.told(), None);
    for line in [1, 0] {
        let to = TextPosition::new(line, 0);
        bench.editor().document_mut().move_to(to, false);
        bench.frame();
    }
    assert_eq!(bench.told(), Some(0));

    // A message that is cut or goes on for more lines still needs its card.
    bench.wrong(0, &"far too long ".repeat(40));
    assert_eq!(bench.told(), None);
    bench.wrong(0, "one thing\nand another");
    assert_eq!(bench.told(), None);
}

#[test]
fn the_card_is_over_the_line_and_under_it_at_the_top() {
    let mut bench = Bench::new(&"word\n".repeat(30));
    let row = |bench: &mut Bench, line| {
        let (from, to) = (TextPosition::new(line, 0), TextPosition::new(line, 4));
        let range = horizon_ui::editor_services::TextRange::new(from, to);
        bench.editor().word_bounds(range).expect("on screen")
    };
    let card = bench.hover(20, "A word.");
    let line = row(&mut bench, 20);
    assert!(card.bottom() <= line.y, "{card:?} {line:?}");
    assert!(card.width < 200.0, "no wider than what it says, {card:?}");
    let card = bench.hover(0, "A word.");
    let line = row(&mut bench, 0);
    assert!(card.y >= line.bottom(), "{card:?} {line:?}");
}

#[test]
fn the_wheel_over_the_card_leaves_the_code() {
    let mut bench = Bench::new(&"word\n".repeat(200));
    let card = bench.hover(20, &"A paragraph.\n\n".repeat(60));
    let wheel = |bench: &mut Bench, at: Vec2| {
        bench.input.push(InputEvent::Pointer(Pointer::mouse(
            Phase::Move,
            at,
            MouseButton::Left,
        )));
        bench.frame();
        bench
            .input
            .push(InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, -3.0))));
        for _ in 0..30 {
            bench.frame();
        }
        bench.editor().scroll_offset().y
    };
    assert_eq!(wheel(&mut bench, card.center()), 0.0);
    let beside = Vec2::new(card.right() + 60.0, card.center().y);
    assert!(wheel(&mut bench, beside) > 0.0);
}
