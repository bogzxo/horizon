//! Direct CodeEditor event contracts ported from Horizon.Tests/UI.
use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, Modifiers};
use horizon_text::{TextEdit, TextPosition as P, TextSelection};
use horizon_ui::{
    EventCtx, Widget,
    editor::{CodeEditor, ModalDialect, ModalMode},
    editor_services::CompletionItem,
};
use std::{cell::Cell, rc::Rc};
fn pos(c: usize) -> P {
    P::new(0, c)
}
fn edit(a: usize, b: usize, t: &str) -> TextEdit {
    TextEdit {
        start: pos(a),
        end: pos(b),
        text: t.into(),
    }
}
fn ctx(enabled: bool) -> EventCtx {
    let b = Rect::new(0., 0., 560., 200.);
    EventCtx::new(b, b, true, false, false, enabled, Font::mono())
}
fn event(e: &mut CodeEditor, i: InputEvent, m: &str) {
    e.event(
        &mut ctx(true),
        &Event {
            time: 0.,
            mouse: Vec2::ZERO,
            event: i,
            modifiers: Modifiers {
                shift: m.contains('s'),
                alt: m.contains('a'),
                control: m.contains('c') && !cfg!(target_os = "macos"),
                super_key: m.contains('c') && cfg!(target_os = "macos"),
            },
        },
    )
}
fn key(e: &mut CodeEditor, k: Key, m: &str) {
    event(e, InputEvent::key(k, true), m)
}
fn text(e: &mut CodeEditor, t: &str) {
    event(e, InputEvent::Text(t.into()), "")
}
fn item() -> CompletionItem {
    CompletionItem {
        label: "value".into(),
        ..Default::default()
    }
}
fn at(t: &str, c: usize) -> CodeEditor {
    let mut e = CodeEditor::new(t);
    e.document_mut().move_to(pos(c), false);
    e
}
#[test]
fn native_replacement_and_import_selection() {
    for (src, a, b, insert, sel, extra, want) in [
        (
            "box.ca + other",
            4,
            6,
            "call(arg)",
            5..8,
            vec![],
            "box.call(arg) + other",
        ),
        (
            "ca + other",
            0,
            2,
            "call(\r\narg)",
            7..10,
            vec![edit(0, 0, "import\n")],
            "import\ncall(\narg) + other",
        ),
    ] {
        let mut e = at(src, b);
        assert!(e.apply_completion_edit(e.document().version(), edit(a, b, insert), extra, sel));
        assert_eq!(e.document().text(), want);
        assert_eq!(e.document().selected_text(), "arg");
        key(&mut e, Key::Z, "c");
        assert_eq!(e.document().text(), src);
    }
}
#[test]
fn utf16_selection_rejects_split_surrogate_crlf_and_stale_version() {
    let mut e = at("ca", 2);
    let v = e.document().version();
    let main = edit(0, 2, "\u{1f600}\r\narg");
    for sel in [1..2, 2..3, 4..8] {
        assert!(!e.apply_completion_edit(v, main.clone(), vec![edit(0, 0, "use\n")], sel));
        assert_eq!(e.document().text(), "ca");
    }
    assert!(e.apply_completion_edit(v, main.clone(), vec![], 4..7));
    assert_eq!(e.document().selected_text(), "arg");
    key(&mut e, Key::Z, "c");
    assert_eq!(e.document().text(), "ca");
    assert!(!e.apply_completion_edit(v, main, vec![], 4..7));
}
#[test]
fn retired_provider_closes_without_accepting() {
    let mut e = at("va", 2);
    let current = Rc::new(Cell::new(true));
    let flag = current.clone();
    e.set_completion_available(Some(Box::new(move || flag.get())));
    let request = e.begin_completion_request();
    assert!(e.complete_request(request, vec![item()]));
    assert!(e.services().visible_popup());
    current.set(false);
    assert!(!e.accept_completion_at(0));
    assert!(!e.services().visible_popup());
    assert_eq!(e.document().text(), "va");
}
#[test]
fn secondary_caret_changes_retire_pending_and_visible_results() {
    for ready in [false, true] {
        let mut e = at("va\nva", 2);
        let id = e.begin_completion_request();
        if ready {
            assert!(e.complete_request(id, vec![item()]));
        }
        e.document_mut()
            .set_extra_carets([TextSelection::new(P::new(1, 2), P::new(1, 2))]);
        if ready {
            assert!(!e.accept_completion_at(0))
        } else {
            assert!(!e.complete_request(id, vec![item()]))
        }
        assert_eq!(e.document().text(), "va\nva");
        assert!(!e.services().visible_popup());
    }
}
#[test]
fn completion_list_keeps_tab() {
    let mut e = at("va", 2);
    assert!(e.set_prediction(vec![edit(2, 2, "r x = 1;")], None));
    let request = e.begin_completion_request();
    assert!(e.complete_request(request, vec![item()]));
    assert!(e.services().visible_popup());
    assert!(e.prediction_edits().is_some());
    key(&mut e, Key::Tab, "");
    assert_eq!(e.document().text(), "value");
    assert!(e.prediction_edits().is_none());
}
#[test]
fn ctrl_right_takes_one_word_and_finishes_once() {
    // Words are Option on macOS and Control elsewhere.
    let by_words = if cfg!(target_os = "macos") { "a" } else { "c" };
    let mut e = at("var a = ", 8);
    let taken = Rc::new(Cell::new(None));
    let result = taken.clone();
    e.on_prediction_ended = Some(Box::new(move |v| assert_eq!(result.replace(Some(v)), None)));
    assert!(e.set_prediction(vec![edit(8, 8, "new Thing")], None));
    key(&mut e, Key::Right, by_words);
    assert_eq!(e.document().text(), "var a = new");
    assert_eq!(e.prediction_text(), Some(" Thing"));
    assert_eq!(taken.get(), None);
    key(&mut e, Key::Right, by_words);
    assert_eq!(e.document().text(), "var a = new Thing");
    assert!(e.prediction_edits().is_none());
    assert_eq!(taken.get(), Some(true));
}
#[test]
fn distant_prediction_first_reveals_then_accepts() {
    let mut e = CodeEditor::new(
        (0..200)
            .map(|i| format!("Call({i});"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    e.document_mut().move_to_start(false);
    assert!(e.set_prediction(
        vec![TextEdit {
            start: P::new(150, 0),
            end: P::new(150, 4),
            text: "Invoke".into()
        }],
        None
    ));
    key(&mut e, Key::Tab, "");
    assert_eq!(e.caret_position().line, 150);
    assert!(e.prediction_edits().is_some());
    assert_eq!(e.document().line_at(150), "Call(150);");
    key(&mut e, Key::Tab, "");
    assert!(e.prediction_edits().is_none());
    assert_eq!(e.document().line_at(150), "Invoke(150);");
}
#[test]
fn live_snippet_mirrors_and_navigates() {
    let mut e = at("    ", 4);
    e.insert_snippet("for (int ${1:i} = 0; $1 < ${2:n}; $1++)\n{\n    $0\n}");
    assert!(e.has_active_snippet());
    assert_eq!(e.document().selected_text(), "i");
    text(&mut e, "kx");
    assert_eq!(
        e.document().text(),
        "    for (int kx = 0; kx < n; kx++)\n    {\n        \n    }"
    );
    key(&mut e, Key::Backspace, "");
    assert_eq!(
        e.document().text(),
        "    for (int k = 0; k < n; k++)\n    {\n        \n    }"
    );
    key(&mut e, Key::Tab, "");
    assert_eq!(e.document().selected_text(), "n");
    text(&mut e, "count");
    assert_eq!(
        e.document().text(),
        "    for (int k = 0; k < count; k++)\n    {\n        \n    }"
    );
    key(&mut e, Key::Tab, "s");
    assert_eq!(e.document().selected_text(), "k");
    key(&mut e, Key::Tab, "");
    assert_eq!(e.document().selected_text(), "count");
    key(&mut e, Key::Tab, "");
    assert!(!e.has_active_snippet());
    assert!(e.snippet_session().is_none());
    assert_eq!(e.caret_position(), P::new(2, 8));
}
#[test]
fn choice_placeholder_cycles_and_mirrors() {
    let mut e = CodeEditor::new("");
    e.insert_snippet("${1|public,private,internal|} int $1_val;");
    assert!(e.has_active_snippet());
    assert_eq!(e.document().text(), "public int public_val;");
    for word in ["private", "internal"] {
        key(&mut e, Key::Down, "a");
        assert_eq!(e.document().text(), format!("{word} int {word}_val;"));
    }
}
#[test]
fn helix_regex_split_edits_native_carets() {
    let mut e = at("item_a = 1;\nitem_b = 2;\nother = 3;", 0);
    e.set_modal_dialect(ModalDialect::Helix);
    text(&mut e, "xxsitem_[a-z]");
    key(&mut e, Key::Enter, "");
    assert_eq!(e.document().caret_count(), 2);
    assert_eq!(e.document().selected_text(), "item_a");
    let other = e.document().extra_carets()[0];
    assert_eq!(
        e.document().text_between(other.start(), other.end()),
        "item_b"
    );
    text(&mut e, "cval");
    key(&mut e, Key::Escape, "");
    assert_eq!(e.document().text(), "val = 1;\nval = 2;\nother = 3;");
    text(&mut e, ",");
    assert_eq!(e.document().caret_count(), 1);
}
#[test]
fn off_and_vim_modes() {
    let mut e = at("hello", 5);
    assert_eq!(e.modal_dialect(), ModalDialect::Off);
    assert!(!e.modal_uses_block_caret());
    assert_eq!(e.modal_status(), "");
    text(&mut e, "!");
    assert_eq!(e.document().text(), "hello!");
    e.set_text("hello\nworld");
    e.set_modal_dialect(ModalDialect::Vim);
    assert_eq!(e.modal_status(), "NORMAL");
    assert!(e.modal_uses_block_caret());
    text(&mut e, "i");
    assert_eq!(e.modal_mode(), ModalMode::Insert);
    assert!(!e.modal_uses_block_caret());
    assert_eq!(e.modal_status(), "INSERT");
    text(&mut e, "hey ");
    key(&mut e, Key::Escape, "");
    assert_eq!(e.modal_mode(), ModalMode::Normal);
    assert_eq!(e.document().text(), "hey hello\nworld");
    text(&mut e, "v");
    assert_eq!(e.modal_mode(), ModalMode::Visual);
    assert!(e.modal_uses_block_caret());
    key(&mut e, Key::Escape, "");
    assert_eq!(e.modal_mode(), ModalMode::Normal);
    text(&mut e, "V");
    assert_eq!(e.modal_mode(), ModalMode::VisualLine);
    assert!(e.modal_uses_block_caret());
    key(&mut e, Key::Escape, "");
    text(&mut e, "0R");
    assert_eq!(e.modal_mode(), ModalMode::Replace);
    assert!(!e.modal_uses_block_caret());
    text(&mut e, "XYZ");
    key(&mut e, Key::Escape, "");
    assert_eq!(e.modal_mode(), ModalMode::Normal);
    assert!(e.document().text().starts_with("XYZ"));
}
#[test]
fn line_selection_and_word_occurrences() {
    let mut e = at("one\ntwo\nthree", 1);
    for expected in ["one\n", "one\ntwo\n", "one\ntwo\nthree"] {
        key(&mut e, Key::L, "c");
        assert_eq!(e.document().selected_text(), expected);
    }
    let mut e = at("hit hitter hit\nhit", 12);
    key(&mut e, Key::L, "cs");
    assert_eq!(e.document().caret_count(), 3);
    assert_eq!(e.document().anchor(), pos(11));
    assert_eq!(e.document().selected_text_of_every(), "hit\nhit\nhit");
    e.set_text("hit hitter");
    e.document_mut().select(pos(0), pos(3));
    key(&mut e, Key::L, "cs");
    assert_eq!(e.document().caret_count(), 2);
}
#[test]
fn copy_lines_and_undo() {
    let mut e = CodeEditor::new("a\nb\nc");
    e.document_mut().move_to(P::new(1, 1), false);
    key(&mut e, Key::Down, "as");
    assert_eq!(e.document().text(), "a\nb\nb\nc");
    assert_eq!(e.caret_position(), P::new(2, 1));
    key(&mut e, Key::Up, "as");
    assert_eq!(e.document().text(), "a\nb\nb\nb\nc");
    assert_eq!(e.caret_position(), P::new(2, 1));
    e.set_text("a\nb\nc");
    e.document_mut().select(pos(0), P::new(1, 1));
    key(&mut e, Key::Down, "as");
    assert_eq!(e.document().text(), "a\nb\na\nb\nc");
    assert_eq!(e.caret_position(), P::new(3, 1));
    key(&mut e, Key::Z, "c");
    assert_eq!(e.document().text(), "a\nb\nc");
}
#[test]
fn composition_is_atomic_and_disabled_input_is_ignored() {
    let mut e = at("a\nb", 1);
    let id = e.begin_completion_request();
    event(
        &mut e,
        InputEvent::Composition {
            text: "e\u{301}".into(),
            cursor: Some(1..2),
        },
        "",
    );
    assert!(!e.complete_request(id, vec![item()]));
    key(&mut e, Key::Enter, "");
    assert_eq!(e.document().text(), "a\nb");
    text(&mut e, "\u{1f600}\u{65e5}");
    assert_eq!(e.document().text(), "a\u{1f600}\u{65e5}\nb");
    key(&mut e, Key::Z, "c");
    assert_eq!(e.document().text(), "a\nb");
    e.event(
        &mut ctx(false),
        &Event {
            time: 0.,
            event: InputEvent::Text("bad".into()),
            mouse: Vec2::ZERO,
            modifiers: Modifiers::default(),
        },
    );
    assert_eq!(e.document().text(), "a\nb");
}
#[test]
fn folds_shift_with_line_edits_and_reveal_caret() {
    let mut e = at("a\nb\nblock: {\n    x: 1\n    y: 2\n}\nafter\n", 0);
    e.toggle_fold_at(2);
    let folds = |e: &CodeEditor| {
        e.document()
            .collapsed_folds()
            .map(|f| (f.start_line, f.end_line))
            .collect::<Vec<_>>()
    };
    assert_eq!(folds(&e), [(2, 5)]);
    event(&mut e, InputEvent::Paste("head1\nhead2\n".into()), "");
    assert_eq!(folds(&e), [(4, 7)]);
    e.document_mut().select(pos(0), P::new(1, 0));
    key(&mut e, Key::Backspace, "");
    assert_eq!(folds(&e), [(3, 6)]);
    e.document_mut().move_to(P::new(4, 0), false);
    e.tick(&mut ctx(true), 0.016);
    assert!(folds(&e).is_empty());
}

#[test]
fn focused_snippet_consumes_tab_until_exit_then_focus_traverses() {
    use horizon_input::InputState;
    use horizon_ui::{Ui, controls::Button};
    let mut ui = Ui::new();
    let mut e = CodeEditor::new("");
    e.set_tab_moves_focus(true);
    e.insert_snippet("${1:one} ${2:two}$0");
    let id = ui.add(e);
    let other = ui.add(Button::new("Next"));
    let mut input = InputState::default();
    let screen = Rect::new(0., 0., 800., 600.);
    ui.update(&input, screen, 0.016);
    ui.set_focus(Some(id));
    for expected in [id, id, other] {
        for down in [true, false] {
            input.end_frame();
            input.push(InputEvent::key(Key::Tab, down));
            ui.update(&input, screen, 0.016);
        }
        assert_eq!(ui.focused(), Some(expected));
    }
}
#[test]
fn copy_at_every_caret() {
    let mut e = at("a\nb\nc", 0);
    key(&mut e, Key::Down, "ca");
    key(&mut e, Key::Down, "ca");
    key(&mut e, Key::Down, "as");
    assert_eq!(e.document().text(), "a\na\nb\nb\nc\nc");
    assert_eq!(e.document().caret_count(), 3);
}
#[test]
fn block_comment_round_trip() {
    let mut e = at("int x = 1;", 4);
    e.set_language(horizon_syntax::Language::CSharp);
    e.document_mut().select(pos(4), pos(5));
    for expected in ["int /* x */ = 1;", "int x = 1;"] {
        key(&mut e, Key::A, "as");
        assert_eq!(e.document().text(), expected);
        assert_eq!(e.document().selected_text(), "x");
    }
    e.set_text("f();");
    e.document_mut().move_to(pos(2), false);
    key(&mut e, Key::A, "as");
    assert_eq!(e.document().text(), "f(/*  */);");
    assert_eq!(e.caret_position(), pos(5));
    key(&mut e, Key::A, "as");
    assert_eq!(e.document().text(), "f();");
    e.set_text("x = 1");
    e.set_language(horizon_syntax::Language::Python);
    key(&mut e, Key::A, "as");
    assert_eq!(e.document().text(), "# x = 1");
}

#[test]
fn popup_clamps_to_module_and_accepts_outside_the_editor() {
    use horizon_input::{InputState, MouseButton};
    use horizon_layout::Style;
    use horizon_ui::Ui;
    for width in [800., 124.] {
        let mut ui = Ui::new();
        let source = "prefix_very_long_word";
        let mut e = at(source, source.len());
        e.set_minimap(false);
        let id = ui.add(e);
        ui.set_style(
            id,
            Style {
                size: Vec2::new(220., 160.),
                anchor: horizon_core::Origin::TopRight,
                ..Default::default()
            },
        );
        let screen = Rect::new(0., 0., width, 600.);
        let mut input = InputState::default();
        ui.update(&input, screen, 0.016);
        ui.set_focus(Some(id));
        let label = "prefix_very_long_word_completion_identifier_name";
        let e = ui.get_mut::<CodeEditor>(id).unwrap();
        let req = e.begin_completion_request();
        assert!(e.complete_request(
            req,
            vec![CompletionItem {
                label: label.into(),
                detail: Some("long detail text".into()),
                ..Default::default()
            }]
        ));
        ui.update(&input, screen, 0.016);
        let b = ui.bounds(id).unwrap();
        let popup = ui
            .get::<CodeEditor>(id)
            .unwrap()
            .completion_bounds(b, screen, &ui.font)
            .unwrap();
        assert!(
            popup.width > 0. && popup.x >= 5.99 && popup.right() <= width - 5.99,
            "{popup:?}"
        );
        let point = Vec2::new(popup.x + 8., popup.y + 10.);
        if width > 500. {
            assert!(!b.contains(point));
        }
        assert_eq!(ui.hit_test(point), Some(id));
        input.push(InputEvent::mouse(MouseButton::Left, true, point));
        ui.update(&input, screen, 0.016);
        assert_eq!(ui.get::<CodeEditor>(id).unwrap().document().text(), label);
    }
}
#[test]
fn snippet_exits_on_escape_and_navigation() {
    let mut e = CodeEditor::new("");
    e.insert_snippet("fn ${1:name}(${2:arg}) $0");
    assert!(e.has_active_snippet());
    assert_eq!(e.document().selected_text(), "name");
    key(&mut e, Key::Escape, "");
    assert!(!e.has_active_snippet());
    assert_eq!(e.document().text(), "fn name(arg) ");
    e.set_text("");
    e.insert_snippet("let ${1:x} = 1;");
    assert!(e.has_active_snippet());
    key(&mut e, Key::End, "");
    assert!(!e.has_active_snippet());
}
#[test]
fn nested_pairs_keep_one_closer() {
    let mut e = at("Call", 4);
    assert!(e.set_prediction(vec![edit(4, 4, "([42]);")], None));
    text(&mut e, "([");
    assert_eq!(e.document().text(), "Call([])");
    assert!(e.prediction_text().is_some());
    assert!(e.accept_prediction());
    assert_eq!(e.document().text(), "Call([42]);");
    key(&mut e, Key::Z, "c");
    assert_eq!(e.document().text(), "Call([])");
}
