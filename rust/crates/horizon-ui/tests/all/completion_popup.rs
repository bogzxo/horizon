//! What the keys and the mouse do with the list of completions.
use glam::Vec2;
use horizon_core::Rect;
use horizon_input::{InputEvent, InputState, Key, MouseButton};
use horizon_text::{TextPosition, TextSelection};
use horizon_ui::{
    Ui, Widget, WidgetId,
    editor::CodeEditor,
    editor_services::{CompletionItem, SignatureHelp},
};

const SCREEN: Rect = Rect::new(0., 0., 1000., 700.);

struct Bench {
    ui: Ui,
    input: InputState,
    id: WidgetId,
}

impl Bench {
    /// An editor with the caret at `|`, and the list up.
    fn new(text: &str, items: Vec<CompletionItem>) -> Self {
        let before = text.split('|').next().expect("a caret");
        let line = before.matches('\n').count();
        let column = before.len() - before.rfind('\n').map_or(0, |at| at + 1);
        let mut editor = CodeEditor::new(&text.replacen('|', "", 1));
        editor.set_minimap(false);
        editor
            .document_mut()
            .move_to(TextPosition::new(line, column), false);
        let mut ui = Ui::new();
        let id = ui.add(editor);
        let mut bench = Self {
            ui,
            input: InputState::default(),
            id,
        };
        bench.frame();
        bench.ui.set_focus(Some(id));
        let editor = bench.editor();
        let request = editor.begin_completion_request();
        assert!(editor.complete_request(request, items));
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

    fn send(&mut self, event: InputEvent) {
        self.input.push(event);
        self.frame();
    }

    fn key(&mut self, key: Key) {
        self.send(InputEvent::key(key, true));
        self.send(InputEvent::key(key, false));
    }

    fn typed(&mut self, text: &str) {
        self.send(InputEvent::Text(text.into()));
    }

    fn chosen(&mut self) -> String {
        let chosen = self.editor().services().chosen_completion();
        chosen.map_or(String::new(), |item| item.label.clone())
    }

    fn list(&mut self) -> Rect {
        let bounds = self.ui.bounds(self.id).expect("on screen");
        let editor = self.ui.get::<CodeEditor>(self.id).expect("the editor");
        let list = editor.completion_bounds(bounds, SCREEN, &self.ui.font);
        list.expect("the list is up")
    }

    /// Under the caret's line, where the list hangs from.
    fn caret(&mut self) -> Vec2 {
        let bounds = self.ui.bounds(self.id).expect("on screen");
        let editor = self.ui.get::<CodeEditor>(self.id).expect("the editor");
        let at = editor.caret_screen_pos(bounds, &self.ui.font);
        at.expect("the caret is on screen")
    }

    fn text(&mut self) -> String {
        self.editor().document().text()
    }
}

fn items(names: &[&str]) -> Vec<CompletionItem> {
    let item = |name: &&str| CompletionItem {
        label: (*name).into(),
        ..Default::default()
    };
    names.iter().map(item).collect()
}

fn call(name: &str) -> CompletionItem {
    CompletionItem {
        label: name.into(),
        snippet: Some(format!("{name}($0)")),
        commit: "(".into(),
        ..Default::default()
    }
}

#[test]
fn the_arrows_go_round_and_enter_takes() {
    let mut bench = Bench::new("|", items(&["one", "two", "three"]));
    assert_eq!(bench.chosen(), "one");
    bench.key(Key::Up);
    assert_eq!(bench.chosen(), "three");
    bench.key(Key::Down);
    bench.key(Key::Down);
    assert_eq!(bench.chosen(), "two");
    bench.key(Key::Enter);
    assert_eq!(bench.text(), "two");
    assert_eq!(
        bench.editor().services_mut().take_accepted().unwrap().label,
        "two"
    );
}

#[test]
fn a_page_goes_as_far_as_the_list_shows() {
    let names: Vec<String> = (0..25).map(|n| format!("item{n:02}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut bench = Bench::new("|", items(&names));
    bench.key(Key::PageDown);
    assert_eq!(bench.chosen(), "item10");
    bench.key(Key::PageDown);
    bench.key(Key::PageDown);
    assert_eq!(bench.chosen(), "item24");
    bench.key(Key::PageUp);
    assert_eq!(bench.chosen(), "item14");
}

#[test]
fn enter_inserts_and_tab_replaces_the_rest_of_the_word() {
    for (key, want) in [(Key::Enter, "value = valued"), (Key::Tab, "value = value")] {
        let mut bench = Bench::new("value = |d", items(&["value"]));
        bench.key(key);
        assert_eq!(bench.text(), want);
    }
}

#[test]
fn escape_leaves_the_text_alone() {
    let mut bench = Bench::new("on|", items(&["one"]));
    bench.key(Key::Escape);
    assert!(!bench.editor().services().visible_popup());
    assert_eq!(bench.text(), "on");
}

#[test]
fn a_call_gets_its_brackets_once() {
    let mut bench = Bench::new("|", vec![call("clamp")]);
    bench.key(Key::Enter);
    assert_eq!(bench.text(), "clamp()");
    assert_eq!(bench.editor().caret_position(), TextPosition::new(0, 6));

    let mut bench = Bench::new("|(1)", vec![call("clamp")]);
    bench.key(Key::Enter);
    assert_eq!(bench.text(), "clamp(1)");
}

#[test]
fn a_press_takes_a_row_and_one_beside_the_list_closes_it() {
    let mut bench = Bench::new("|", items(&["one", "two", "three"]));
    let list = bench.list();
    let third = Vec2::new(list.x + 40., list.y + 5. + 24. * 2.5);
    bench.send(InputEvent::mouse(MouseButton::Left, true, third));
    assert_eq!(bench.text(), "three");

    let mut bench = Bench::new("|", items(&["one", "two", "three"]));
    let list = bench.list();
    let beside = Vec2::new(list.right() + 60., list.bottom() + 60.);
    bench.send(InputEvent::mouse(MouseButton::Left, true, beside));
    assert!(!bench.editor().services().visible_popup());
    assert_eq!(bench.text(), "");
}

#[test]
fn a_character_that_ends_the_name_takes_the_item_first() {
    let mut bench = Bench::new("|", vec![call("clamp")]);
    // The list the host hands over is narrowed by what is typed.
    bench
        .editor()
        .update_completions(vec![call("clamp")], None, Vec::new());
    bench.typed("c");
    bench.typed("(");
    assert!(bench.text().starts_with("clamp("), "{}", bench.text());
    assert!(!bench.text().contains("(("), "{}", bench.text());
}

#[test]
fn the_parameters_of_a_call_stay_beside_the_list_and_after_it() {
    let help = SignatureHelp {
        label: "clamp(value: float, low: float)".to_owned(),
        parameters: vec!["value: float".to_owned(), "low: float".to_owned()],
        active_parameter: Some(0),
        ..SignatureHelp::default()
    };
    let above = "\n".repeat(9);
    let mut bench = Bench::new(
        &format!("{above}clamp(pos|)"),
        items(&["position", "possible"]),
    );
    // Whichever comes first, neither puts the other away.
    bench.editor().services_mut().set_signature_help(Some(help));
    assert_eq!(bench.chosen(), "position");
    // What is painted over the text is cut off outside of this.
    let bounds = bench.ui.bounds(bench.id).expect("on screen");
    let shown = Widget::overlay_bounds(bench.editor(), bounds, SCREEN);
    assert!(shown.expect("the list").y < bench.list().y - 60.0);
    bench.key(Key::Down);
    assert_eq!(bench.chosen(), "possible");
    bench.key(Key::Escape);
    assert!(bench.editor().services().completions().is_empty());
    assert!(bench.editor().services().visible_popup());
    bench
        .editor()
        .services_mut()
        .set_completions(items(&["position"]));
    assert!(bench.editor().services().signature_help().is_some());
    bench.key(Key::Enter);
    assert_eq!(bench.text(), format!("{above}clamp(position)"));
    assert!(bench.editor().services().visible_popup());
    bench.key(Key::Escape);
    assert!(!bench.editor().services().visible_popup());
}

#[test]
fn near_the_bottom_the_list_gets_shorter_before_it_goes_over_the_line() {
    let many: Vec<_> = (0..20).map(|n| format!("name{n}")).collect();
    let many: Vec<_> = many.iter().map(String::as_str).collect();
    let mut last = f32::INFINITY;
    let (mut shorter, mut over) = (0, 0);
    for above in 10..28 {
        let mut bench = Bench::new(&format!("{}na|", "\n".repeat(above)), items(&many));
        let caret = bench.caret();
        let list = bench.list();
        assert!(list.y >= 0.0 && list.bottom() <= SCREEN.bottom());
        if list.y >= caret.y - 1.0 {
            assert_eq!(over, 0, "it stays over the line from there on");
            assert!(list.height <= last);
            shorter += usize::from(list.height < last);
            last = list.height;
        } else {
            assert!(list.height > last, "over the line it has its full height");
            over += 1;
        }
    }
    assert!(shorter > 2 && over > 0, "{shorter} shorter, {over} over");
}

/// The list stays up while several carets type, and what is taken from it goes to each of them.
#[test]
fn a_suggestion_is_written_at_every_caret() {
    for (item, written, more) in [(items(&["print"]), "print;\nprint;\n", "print!;\nprint!;\n"), (vec![call("print")], "print();\nprint();\n", "print(!);\nprint(!);\n")] {
        let mut bench = Bench::new("p|;\np;\n", items(&["other"]));
        bench.key(Key::Escape);
        let other = TextPosition::new(1, 1);
        let editor = bench.editor();
        editor.document_mut().set_extra_carets([TextSelection::new(other, other)]);
        editor.update_completions(item, None, Vec::new());
        bench.frame();
        assert_eq!(bench.chosen(), "print");
        bench.typed("r");
        assert_eq!((bench.text().as_str(), bench.chosen().as_str()), ("pr;\npr;\n", "print"));
        bench.key(Key::Enter);
        assert_eq!(bench.text(), written);
        bench.typed("!");
        assert_eq!(bench.text(), more);
    }
}
