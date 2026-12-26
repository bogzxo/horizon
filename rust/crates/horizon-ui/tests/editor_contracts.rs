//! Regression sources from Horizon.Tests/UI.
use horizon_syntax::{SemanticIndex, SemanticSpan, SyntaxKind, TextMateHighlighter};
use horizon_text::{FindOptions, TextDocument as Doc, TextEdit, TextPosition as P, TextSelection};
use horizon_tooling::{
    LspPosition, LspRange, PositionEncodingKind, lsp_features::TextEdit as LspEdit,
};
use horizon_ui::{
    editor::{CodeEditor, ModalDialect, ModalMode},
    editor_services::{CompletionItem, EditorServices, TextRange, apply_lsp_edits},
    multibuffer::{MultibufferExcerpt, UiMultibuffer, shared_document},
};
fn edit(start: P, end: P, text: &str) -> TextEdit {
    TextEdit {
        start,
        end,
        text: text.to_owned(),
    }
}
fn keys(e: &mut CodeEditor, keys: &str) {
    for c in keys.chars() {
        e.type_character(c);
    }
}
fn p(col: usize) -> P {
    P::new(0, col)
}

#[test]
fn native_edits_move_all_selections_as_a_single_undo() {
    let mut doc = Doc::from_text("first\nold();\nlast");
    doc.select(P::new(1, 0), P::new(1, 3));
    doc.set_extra_carets([TextSelection::new(P::new(2, 4), P::new(2, 0))]);
    assert!(doc.apply_edits(&[
        edit(P::new(1, 0), P::new(1, 3), "renamed"),
        edit(p(0), p(0), "using Tools;\r\n\r\n")
    ]));
    assert_eq!(doc.selected_text(), "renamed");
    assert_eq!(doc.caret(), P::new(3, 7));
    assert_eq!(doc.extra_carets()[0].caret, P::new(4, 4));
    doc.undo();
    assert_eq!(doc.selected_text(), "old");
    assert_eq!(doc.extra_carets()[0].caret, P::new(2, 4));
    doc.redo();
    assert_eq!(doc.selected_text(), "renamed");
}
#[test]
fn grapheme_grouped_delete() {
    let mut d =
        Doc::from_text("a\u{301}\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}\u{200d}\u{1f466}z");
    d.move_to_start(false);
    d.move_horizontally(1, false);
    assert_eq!(d.caret(), p(3));
    d.begin_undo_group();
    d.delete();
    d.backspace();
    d.end_undo_group();
    assert_eq!(d.text(), "z");
    d.undo();
    assert_eq!(
        d.text(),
        "a\u{301}\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}\u{200d}\u{1f466}z"
    );
}
#[test]
fn select_all_occurrences_past_previous_cutoff() {
    let mut d = Doc::from_text(&"k ".repeat(10003));
    d.select(p(0), p(1));
    assert!(d.select_all_occurrences());
    assert_eq!(d.caret_count(), 10003);
}
#[test]
fn invalid_utf16_range_cannot_partially_apply() {
    let mut d = Doc::from_text("a\u{1f600}b");
    let at = |n| LspPosition::new(0, n);
    let bad = LspEdit::new(LspRange::new(at(1), at(2)), "x");
    assert!(!apply_lsp_edits(
        &mut d,
        &[LspEdit::new(LspRange::new(at(0), at(0)), "before"), bad],
        PositionEncodingKind::Utf16
    ));
    assert_eq!(d.text(), "a\u{1f600}b");
    assert!(!d.can_undo());
}
#[test]
fn stale_and_overlapping_completion_edits_are_rejected() {
    let mut d = Doc::from_text("abc");
    d.move_to_start(false);
    let mut s = EditorServices::new();
    let item = CompletionItem {
        label: "new".into(),
        ..Default::default()
    };
    let stamp = s.begin_completion_request(&d);
    d.move_to(p(1), false);
    assert!(!s.complete_request(&d, stamp, vec![item.clone()]));
    s.set_completions(vec![item]);
    s.set_completion_replace_range(Some(TextRange::new(p(0), p(2))));
    s.set_completion_additional_edits(vec![vec![edit(p(1), p(3), "wrong")]]);
    assert!(!s.accept_completion_at(&mut d, 0));
    assert_eq!(d.text(), "abc");
    assert!(!d.can_undo());
}
#[test]
fn completion_snippet_and_import_share_undo() {
    let mut e = CodeEditor::new("fn\nfo");
    e.document_mut().move_to_end(false);
    e.services_mut().set_completions(vec![CompletionItem {
        label: "foo".into(),
        insert_text: Some("foo(${1:x})$0".into()),
        ..Default::default()
    }]);
    e.services_mut()
        .set_completion_additional_edits(vec![vec![edit(p(0), p(0), "use foo;\n")]]);
    assert!(e.accept_completion_at(0));
    assert!(e.has_active_snippet());
    assert_eq!(e.document().selected_text(), "x");
    e.document_mut().undo();
    assert_eq!(e.document().text(), "fn\nfo");
}
#[test]
fn prediction_tracks_pairs_partial_words_and_external_lines() {
    let mut e = CodeEditor::new("Call");
    e.document_mut().move_to_end(false);
    assert!(e.set_prediction(vec![edit(p(4), p(4), "([42]);")], None));
    keys(&mut e, "([");
    assert_eq!(e.document().text(), "Call([])");
    assert!(e.accept_prediction());
    assert_eq!(e.document().text(), "Call([42]);");
    e.document_mut().undo();
    assert_eq!(e.document().text(), "Call([])");
    e.set_text("var a = ");
    e.document_mut().move_to_end(false);
    assert!(e.set_prediction(vec![edit(p(8), p(8), "new Thing\nnext")], None));
    assert_eq!(e.prediction_rows(0), 1);
    assert!(e.apply_shared_edits(&[edit(p(0), p(0), "prefix\n")]));
    assert_eq!(e.prediction_rows(1), 1);
    assert!(e.accept_prediction_word());
    assert_eq!(e.prediction_text(), Some(" Thing\nnext"));
    assert!(e.accept_prediction());
    assert_eq!(e.document().text(), "prefix\nvar a = new Thing\nnext");
}
#[test]
fn prediction_diff_is_one_undo_and_respects_final_position() {
    let mut e = CodeEditor::new("abc def");
    assert!(e.set_prediction(
        vec![edit(p(4), p(7), "world"), edit(p(0), p(3), "hello")],
        Some(p(5))
    ));
    assert!(e.accept_prediction());
    assert_eq!(e.document().text(), "hello world");
    assert_eq!(e.caret_position(), p(5));
    e.document_mut().undo();
    assert_eq!(e.document().text(), "abc def");
}

#[test]
fn vim_repeat_marks_objects_and_ex() {
    let mut e = CodeEditor::new("foo bar baz");
    e.set_modal_dialect(ModalDialect::Vim);
    keys(&mut e, "cwQUX\u{1b}w.");
    assert_eq!(e.document().text(), "QUX QUX baz");
    assert_eq!(e.modal_mode(), ModalMode::Normal);
    e.set_text("call(arg1, arg2)");
    e.document_mut().move_to(p(7), false);
    keys(&mut e, "di(");
    assert_eq!(e.document().text(), "call()");
    e.set_text("  zero\n    one\n  two");
    e.document_mut().move_to(P::new(1, 6), false);
    keys(&mut e, "magg'a");
    assert_eq!(e.caret_position(), P::new(1, 4));
    keys(&mut e, "gg\x60a");
    assert_eq!(e.caret_position(), P::new(1, 6));
    keys(&mut e, ":wq\n");
    assert_eq!(e.take_modal_commands(), [":wq"]);
}
#[test]
fn helix_regex_selections_edit_together() {
    let mut e = CodeEditor::new("item_a = 1;\nitem_b = 2;\nother = 3;");
    e.set_modal_dialect(ModalDialect::Helix);
    keys(&mut e, "xxsitem_[a-z]\n");
    assert_eq!(e.document().caret_count(), 2);
    keys(&mut e, "cval\u{1b}");
    assert_eq!(e.document().text(), "val = 1;\nval = 2;\nother = 3;");
    e.document_mut().undo();
    assert_eq!(e.document().text(), "item_a = 1;\nitem_b = 2;\nother = 3;");
}
#[test]
fn replace_is_scoped_and_read_only_is_respected() {
    let mut e = CodeEditor::new("a a a");
    e.document_mut().select(p(2), p(3));
    e.set_find_query("a", "long", FindOptions::default(), true);
    assert_eq!(e.replace_all(), 1);
    assert_eq!(e.document().text(), "a long a");
    e.read_only = true;
    e.insert_snippet("foo");
    e.insert_text("x");
    assert_eq!(e.replace_all(), 0);
    assert_eq!(e.document().text(), "a long a");
}
#[test]
fn folding_and_soft_wrap_follow_display_rows() {
    let mut e = CodeEditor::new("fn sample() {\n    call();\n}\nafter");
    let bounds = horizon_core::Rect::new(0., 0., 400., 200.);
    let font = horizon_graphics::Font::mono();
    e.toggle_fold_at(0);
    e.move_visual_rows(bounds, &font, 1, false);
    assert_eq!(e.caret_position().line, 3);
    e.set_text("wide long line ".repeat(100));
    e.document_mut().move_to_start(false);
    e.set_word_wrap(true);
    e.move_visual_rows(bounds, &font, 1, false);
    assert_eq!(e.caret_position().line, 0);
    assert!(e.caret_position().column > 0);
}
#[test]
fn textmate_restarts_multiline_and_semantics_reject_stale_lines() {
    let mut tm=TextMateHighlighter::from_json(r#"{"scopeName":"source.sample","patterns":[{"name":"comment.block","begin":"BEGIN","end":"END"}]}"#).unwrap();
    tm.read_lines(&["BEGIN", "name", "END"]);
    let next = tm.read_incremental(&["", "name", "END"], 2, 0);
    assert!(!next[1].iter().any(|s| s.kind == SyntaxKind::Comment));
    let mut index = SemanticIndex::new();
    index.set_spans(
        1,
        &[
            SemanticSpan::new(0, 0, 2, SyntaxKind::Type),
            SemanticSpan::new(0, 1, 1, SyntaxKind::Name),
        ],
        |_| "\u{e9}",
    );
    assert_eq!(index.line_spans(0, "\u{e9}").len(), 1);
    assert!(index.line_spans(0, "aa").is_empty());
}
#[test]
fn grouped_multibuffer_edits_preserve_earlier_history() {
    let a = shared_document(Doc::from_text("a"));
    let b = shared_document(Doc::from_text("b"));
    let mut m = UiMultibuffer::new();
    for d in [&a, &b] {
        m.add_excerpt(MultibufferExcerpt::new(d.clone(), "source", None, 0, 0));
    }
    m.edit(&a, None, |d| {
        d.move_to_end(false);
        d.type_char('0');
    });
    m.begin_group();
    for c in ['1', '2'] {
        m.edit(&a, None, |d| d.type_char(c));
    }
    m.edit(&b, None, |d| {
        d.move_to_end(false);
        d.type_char('3');
    });
    m.end_group();
    assert!(m.undo_at(&a));
    assert_eq!(a.borrow().text(), "a0");
    assert_eq!(b.borrow().text(), "b");
    assert!(m.redo_at(&b));
    assert_eq!(a.borrow().text(), "a012");
    assert_eq!(b.borrow().text(), "b3");
}

#[test]
fn context_tracks_shared_document_and_saturates_expansion() {
    let d = shared_document(Doc::from_text("first\nsecond\nthird\nfourth"));
    let mut m = UiMultibuffer::new();
    m.add_excerpt(MultibufferExcerpt::new(d.clone(), "second", None, 1, 1));
    m.add_excerpt(MultibufferExcerpt::new(d.clone(), "fourth", None, 3, 3));
    m.edit(&d, None, |doc| {
        doc.apply_text_edit(&edit(p(0), p(0), "lead\n"))
    });
    assert_eq!(m.excerpt(0).unwrap().start_line, 2);
    assert_eq!(m.excerpt(1).unwrap().start_line, 4);
    assert!(m.expand_context(0, usize::MAX, usize::MAX));
    assert_eq!(m.excerpt(0).unwrap().end_line, 4);
    assert!(m.contract_context(0, usize::MAX));
    assert_eq!(m.excerpt(0).unwrap().line_count(), 1);
}
#[test]
fn editor_rejects_late_completion_and_older_selection() {
    let mut e = CodeEditor::new("prefix");
    let first = e.begin_completion_request();
    let next = e.begin_completion_request();
    assert!(!e.complete_request(first, vec![CompletionItem::default()]));
    assert!(e.complete_request(next, vec![CompletionItem::default()]));
    e.document_mut().move_to_end(false);
    assert!(!e.accept_completion_at(0));
    assert_eq!(e.document().text(), "prefix");
}

// CodeEditorCompletionSelectionTests and CodeEditorPredictionTests.
#[test]
fn completion_item_range_wins_and_is_reset_on_replacement() {
    let mut doc = Doc::from_text("abc.foo");
    doc.move_to_end(false);
    let mut svc = EditorServices::new();
    let item = CompletionItem {
        label: "result".into(),
        ..Default::default()
    };
    svc.set_completions(vec![item.clone(), item.clone()]);
    svc.set_completion_replace_ranges(vec![None, Some(TextRange::new(p(0), p(7)))]);
    assert!(svc.accept_completion_at(&mut doc, 1));
    assert_eq!(doc.text(), "result");
    doc.undo();
    svc.set_completions(vec![item.clone(), item]);
    assert!(svc.accept_completion_at(&mut doc, 1));
    assert_eq!(doc.text(), "abc.result");
}

#[test]
fn remote_change_moves_prediction_and_callbacks_end_once() {
    use std::{cell::RefCell, rc::Rc};
    let mut editor = CodeEditor::new("a old");
    let events = Rc::new(RefCell::new(Vec::new()));
    let ended = events.clone();
    editor.on_prediction_ended = Some(Box::new(move |taken| ended.borrow_mut().push(Some(taken))));
    let typed = events.clone();
    editor.on_prediction_typed_through = Some(Box::new(move || typed.borrow_mut().push(None)));
    editor.set_prediction_subtle(true);
    assert!(editor.set_prediction(vec![edit(p(2), p(5), "new")], Some(p(5))));
    assert_eq!(editor.prediction_rows(0), 0);
    editor.set_prediction_peeking(true);
    assert_eq!(editor.prediction_rows(0), 0); // Inline replacement.
    assert!(editor.apply_shared_edits(&[edit(p(0), p(0), "head\n")]));
    assert_eq!(editor.prediction_edits().unwrap()[0].start, P::new(1, 2));
    assert!(editor.accept_prediction());
    assert_eq!(editor.document().text(), "head\na new");
    let caret = P::new(1, 5);
    assert_eq!(editor.caret_position(), caret);
    assert!(editor.set_prediction(vec![edit(caret, caret, "xy")], None));
    editor.type_character('x');
    editor.type_character('y');
    assert!(editor.set_prediction(vec![edit(P::new(1, 2), P::new(1, 5), "")], None));
    assert_eq!(editor.prediction_rows(1), 0);
    assert!(editor.apply_shared_edits(&[edit(P::new(1, 3), P::new(1, 4), "z")]));
    editor.clear_prediction();
    assert_eq!(
        *events.borrow(),
        [Some(true), None, Some(true), Some(false)]
    );
}

#[test]
fn identical_text_from_another_undo_step_does_not_rejoin_a_group() {
    let a = shared_document(Doc::from_text("a"));
    let b = shared_document(Doc::from_text("b"));
    let mut m = UiMultibuffer::new();
    m.begin_group();
    for doc in [&a, &b] {
        m.edit(doc, None, |d| {
            d.move_to_end(false);
            d.insert("1");
        });
    }
    m.end_group();
    a.borrow_mut().insert("z");
    a.borrow_mut().backspace();
    assert_eq!(a.borrow().text(), "a1");
    assert!(m.undo_at(&a));
    assert_eq!(a.borrow().text(), "a1z");
    assert_eq!(b.borrow().text(), "b1");
    assert!(m.undo_at(&a));
    assert!(m.undo_at(&b));
    assert_eq!(a.borrow().text(), "a");
    assert_eq!(b.borrow().text(), "b");
}

#[test]
fn shaped_positions_cover_wrapped_carets_inlays_and_long_unicode_lines() {
    use horizon_ui::editor_services::InlayHint;
    let font = horizon_graphics::Font::cascadia_mono();
    let bounds = horizon_core::Rect::new(10., 15., 300., 230.);
    let mut e = CodeEditor::new("abc => def");
    assert!(!e.ligatures());
    e.set_ligatures(true);
    let before = e.position_screen_pos(bounds, &font, p(6)).unwrap();
    let hint = InlayHint {
        position: p(3),
        label: "label".into(),
        padding_left: true,
        padding_right: true,
    };
    e.services_mut().set_inlays(vec![hint.clone(), hint]);
    let mut after = e.position_screen_pos(bounds, &font, p(6)).unwrap();
    assert!(after.x > before.x);
    after.y -= 2.;
    assert_eq!(e.point_to_position(bounds, &font, after), p(6));
    e.services_mut().set_inlays(Vec::new());
    let text = "e\u{301} ".repeat(1500);
    e.set_text(text.clone());
    let mut end = e.position_screen_pos(bounds, &font, p(text.len())).unwrap();
    end.y -= 2.;
    assert_eq!(e.point_to_position(bounds, &font, end), p(text.len()));
    e.document_mut().move_to_start(false);
    e.set_word_wrap(true);
    e.add_caret_visual(bounds, &font, 1);
    assert_eq!(e.document().caret_count(), 2);
    e.move_visual_rows(bounds, &font, 1, true);
    assert!(
        e.selections()
            .iter()
            .all(|s| s.caret.line == 0 && s.caret.column > s.anchor.column)
    );
}

#[test]
fn suggested_lines_before_the_first_line_are_not_a_ghost() {
    let mut e = CodeEditor::new("code");
    let bounds = horizon_core::Rect::new(0., 0., 400., 200.);
    let font = horizon_graphics::Font::mono();
    let before = e.caret_screen_pos(bounds, &font).unwrap();
    assert!(e.set_prediction(vec![edit(p(0), p(0), "first\nsecond\n")], None));
    assert!(e.prediction_text().is_none());
    assert_eq!(e.prediction_rows(0), 2);
    assert!(e.caret_screen_pos(bounds, &font).unwrap().y > before.y);
    assert!(!e.set_prediction(vec![edit(p(99), p(99), "invalid")], None));
    assert!(e.accept_prediction());
    assert_eq!(e.document().text(), "first\nsecond\ncode");
}

// CodeEditorPerfTests scope lookup fixture, without timing or background pumps.
#[test]
fn sticky_headers_follow_the_enclosing_block() {
    let mut lines = vec![String::from("outer: {")];
    for i in 0..30 {
        lines.push(format!("    block_{i}: {{"));
        for j in 0..6 {
            lines.push(format!("        item_{j}: {}", i * 10 + j));
        }
        lines.push("    }".into());
    }
    lines.push("}".into());
    let mut e = CodeEditor::new(lines.join("\n"));
    assert_eq!(e.sticky_lines(124), [0, 121]);
    assert_eq!(e.sticky_lines(204), [0, 201]);
    e.set_text("class App\n{\n    void Run()\n    {\n        call();\n    }\n}".to_owned());
    assert_eq!(e.sticky_lines(4), [0, 2]);
    e.sticky_scroll = false;
    assert!(e.sticky_lines(4).is_empty());
}

#[test]
fn supplied_grammar_and_editor_font_features_remain_inspectable() {
    let mut e = CodeEditor::new("BEGIN words END");
    e.set_textmate_grammar_json(r#"{"scopeName":"source.custom","patterns":[{"name":"comment.block","begin":"BEGIN","end":"END"}]}"#).unwrap();
    assert!(e.set_textmate_grammar_json("{").is_err());
    assert_eq!(
        e.textmate_highlighter().unwrap().scope_name(),
        "source.custom"
    );
    assert!(
        e.syntax_spans(0)
            .iter()
            .any(|s| s.kind == SyntaxKind::Comment)
    );
    let mut features = horizon_graphics::FontFeatures::plain();
    features.custom.push((*b"ss01", 1));
    e.set_font_features(features.clone());
    assert_eq!(e.font_features(), &features);
}

#[test]
fn registry_follows_associations_interpreters_and_plain_text_without_a_text_edit() {
    let mut editor = CodeEditor::new("#!/usr/bin/env ruby\nputs 1");
    editor.set_file_path("tool");
    assert_eq!(
        editor.textmate_highlighter().unwrap().scope_name(),
        "source.ruby"
    );
    editor
        .document_mut()
        .replace("#!/usr/bin/env python3\nprint(1)");
    editor.syntax_spans(1);
    assert_eq!(
        editor.textmate_highlighter().unwrap().scope_name(),
        "source.python"
    );
    editor
        .registry_mut()
        .set_override("tool", Some("plaintext"));
    assert!(editor.syntax_spans(1).is_empty());
    editor.registry_mut().set_override("tool", None);
    editor
        .registry_mut()
        .set_associations([("tool".into(), "go".into())]);
    editor.syntax_spans(0);
    assert_eq!(
        editor.textmate_highlighter().unwrap().scope_name(),
        "source.go"
    );
    assert!(!editor.set_language_id("missing-language"));
    assert_eq!(
        editor.textmate_highlighter().unwrap().scope_name(),
        "source.go"
    );
}

#[test]
fn editor_registry_resolves_embedded_languages_and_replaced_includes() {
    let mut editor = CodeEditor::new("<script>\nconst n = 1;\n</script>");
    editor.set_file_path("view.html");
    assert!(
        editor
            .syntax_spans(1)
            .iter()
            .any(|s| s.start == 10 && s.kind == SyntaxKind::Number)
    );
    editor.set_text("```rust\nfn main() {}\n```");
    assert!(editor.set_language_id("markdown"));
    assert!(
        editor
            .syntax_spans(1)
            .iter()
            .any(|s| s.start == 0 && s.kind == SyntaxKind::Keyword)
    );

    editor.set_text("hello");
    editor
        .registry_mut()
        .register_tmlanguage_json(
            r#"{"scopeName":"source.child","patterns":[{"name":"comment.line","match":"hello"}]}"#,
        )
        .unwrap();
    editor
        .set_textmate_grammar_json(
            r#"{"scopeName":"source.host","patterns":[{"include":"source.child"}]}"#,
        )
        .unwrap();
    assert_eq!(editor.syntax_spans(0)[0].kind, SyntaxKind::Comment);
    editor.registry_mut().register_tmlanguage_json(r#"{"scopeName":"source.child","patterns":[{"name":"keyword.control","match":"hello"}]}"#).unwrap();
    assert_ne!(editor.syntax_spans(0)[0].kind, SyntaxKind::Comment);
    editor.set_textmate_highlighter(None);
    editor.registry_mut().set_override("view.html", Some("go"));
    editor.syntax_spans(0);
    assert!(!editor.is_using_textmate());
}

#[test]
fn debug_execution_line_is_independent_of_selection_and_breakpoints() {
    let mut editor = CodeEditor::new("one\ntwo");
    editor.services_mut().toggle_breakpoint(1);
    let caret = editor.document().caret();
    editor.set_execution_line(Some(1));
    assert_eq!(editor.execution_line(), Some(1));
    assert_eq!(editor.document().caret(), caret);
    editor.set_execution_line(None);
    assert_eq!(editor.services().breakpoints()[0].line, 1);
    assert_eq!(editor.execution_line(), None);
    editor.set_execution_line(Some(0));
    editor.set_text("another file");
    assert_eq!(editor.execution_line(), None);
}

mod reveal_and_middle_click {
    use super::*;
    use glam::Vec2;
    use horizon_core::Rect;
    use horizon_input::{InputEvent, InputState, Key, MouseButton, Phase, Pointer};
    use horizon_ui::{Ui, WidgetId};

    const VIEW: Rect = Rect::new(0., 0., 600., 400.);

    fn mounted(lines: usize) -> (Ui, WidgetId) {
        let mut ui = Ui::new();
        let id = ui.add(CodeEditor::new("let x = 1;\n".repeat(lines)));
        ui.style_mut(id).unwrap().size = VIEW.size();
        ui.update(&InputState::default(), VIEW, 0.016);
        (ui, id)
    }

    fn jump(ui: &mut Ui, id: WidgetId, line: usize) {
        let editor = ui.get_mut::<CodeEditor>(id).unwrap();
        editor.document_mut().move_to(P::new(line, 0), false);
        editor.reveal_caret();
    }

    fn caret_y(ui: &Ui, id: WidgetId, view: Rect) -> f32 {
        let editor = ui.get::<CodeEditor>(id).unwrap();
        editor.caret_screen_pos(view, &editor_font(editor)).unwrap().y
    }

    fn editor_font(_: &CodeEditor) -> horizon_graphics::Font {
        horizon_graphics::Font::mono()
    }

    #[test]
    fn a_jump_scrolls_on_the_next_frame_without_a_key() {
        let (mut ui, id) = mounted(9000);
        jump(&mut ui, id, 4999);
        ui.update(&InputState::default(), VIEW, 0.016);
        let y = caret_y(&ui, id, VIEW);
        assert!((100.0..300.0).contains(&y), "centred, at {y}");

        // A line already in view leaves the scroll where it is.
        let scroll = |ui: &Ui| ui.get::<CodeEditor>(id).unwrap().scroll_offset();
        let before = scroll(&ui);
        jump(&mut ui, id, 5001);
        ui.update(&InputState::default(), VIEW, 0.016);
        assert_eq!(scroll(&ui), before);

        // A panel that opens right after a jump leaves the line in view, and one that opens after the
        // user scrolled does not move the view.
        let low = Rect::new(0., 0., 600., 120.);
        ui.style_mut(id).unwrap().size = low.size();
        ui.update(&InputState::default(), low, 0.016);
        ui.update(&InputState::default(), low, 0.016);
        let y = caret_y(&ui, id, low);
        assert!((0.0..120.0).contains(&y), "still in view, at {y}");
        ui.get_mut::<CodeEditor>(id)
            .unwrap()
            .set_scroll_offset(Vec2::ZERO);
        ui.update(&InputState::default(), low, 0.016);
        ui.style_mut(id).unwrap().size = VIEW.size();
        ui.update(&InputState::default(), VIEW, 0.016);
        ui.update(&InputState::default(), VIEW, 0.016);
        assert_eq!(scroll(&ui), Vec2::ZERO);
    }

    #[test]
    fn a_line_shown_by_a_jump_stays_in_view_when_code_lenses_come_in_above_it() {
        let (mut ui, id) = mounted(9000);
        // The last line that is whole in the view, so the view stays where it is.
        let row = caret_y_of(&mut ui, id, 1) - caret_y_of(&mut ui, id, 0);
        let last = (VIEW.height / row) as usize - 1;
        jump(&mut ui, id, last);
        ui.update(&InputState::default(), VIEW, 0.016);
        assert_eq!(ui.get::<CodeEditor>(id).unwrap().scroll_offset(), Vec2::ZERO);

        let lens = |line| horizon_ui::editor::CodeLensItem { line, title: "1 reference".into(), above: true, command: String::new() };
        ui.get_mut::<CodeEditor>(id).unwrap().set_lenses(vec![lens(2), lens(5)]);
        ui.update(&InputState::default(), VIEW, 0.016);
        let y = caret_y(&ui, id, VIEW);
        assert!((100.0..300.0).contains(&y), "in the middle, at {y}");

        // Whoever scrolled away meanwhile isn't brought back.
        ui.get_mut::<CodeEditor>(id).unwrap().set_scroll_offset(Vec2::ZERO);
        ui.get_mut::<CodeEditor>(id).unwrap().set_lenses(vec![lens(2)]);
        ui.update(&InputState::default(), VIEW, 0.016);
        assert_eq!(ui.get::<CodeEditor>(id).unwrap().scroll_offset(), Vec2::ZERO);
    }

    #[test]
    fn a_line_shown_by_a_jump_stays_where_it_is_when_code_lenses_come_in_above_it_and_go() {
        let (mut ui, id) = mounted(9000);
        jump(&mut ui, id, 4999);
        let frame = |ui: &mut Ui| {
            ui.update(&InputState::default(), VIEW, 0.016);
            ui.draw(&mut horizon_graphics::Canvas::new(), 1.0);
        };
        frame(&mut ui);
        let y = caret_y(&ui, id, VIEW);
        let lens = |line| horizon_ui::editor::CodeLensItem { line, title: "1 reference".into(), above: true, command: String::new() };
        for lines in [vec![4997, 4999, 5002], vec![4999], vec![4990, 4995], vec![]] {
            ui.get_mut::<CodeEditor>(id).unwrap().set_lenses(lines.iter().copied().map(lens).collect());
            frame(&mut ui);
            let now = caret_y(&ui, id, VIEW);
            assert!((now - y).abs() < 0.5, "from {y} to {now} with lenses above {lines:?}");
        }
    }

    #[test]
    fn the_line_a_program_stopped_at_goes_to_the_middle_and_steps_leave_the_text_where_it_is() {
        let (mut ui, id) = mounted(9000);
        let mut stop = |line: usize| {
            let editor = ui.get_mut::<CodeEditor>(id).unwrap();
            editor.document_mut().move_to(P::new(line, 0), false);
            // Opening the file at the line asks for it too, before or after.
            editor.reveal_caret();
            editor.reveal_caret_in_the_middle();
            editor.reveal_caret();
            ui.update(&InputState::default(), VIEW, 0.016);
            (caret_y(&ui, id, VIEW), ui.get::<CodeEditor>(id).unwrap().scroll_offset())
        };
        let row = stop(1).0 - stop(0).0;
        // In view, but at its lower edge.
        let low = (VIEW.height / row) as usize - 2;
        let (y, first) = stop(low);
        assert!((150.0..250.0).contains(&y), "in the middle, at {y}");
        for next in [low + 1, low + 2, low + 1] {
            assert_eq!(stop(next).1, first, "a step to line {next}");
        }
        let (y, _) = stop(low + 12);
        assert!((150.0..250.0).contains(&y), "in the middle again, at {y}");
    }

    fn caret_y_of(ui: &mut Ui, id: WidgetId, line: usize) -> f32 {
        ui.get_mut::<CodeEditor>(id).unwrap().document_mut().move_to(P::new(line, 0), false);
        caret_y(ui, id, VIEW)
    }

    #[test]
    fn a_jump_under_a_list_shows_the_place_beneath_it() {
        let (mut ui, id) = mounted(9000);
        let mut jump = |line: usize, covered: f32| {
            let editor = ui.get_mut::<CodeEditor>(id).unwrap();
            editor.document_mut().move_to(P::new(line, 0), false);
            editor.reveal_caret_below(covered);
            ui.update(&InputState::default(), VIEW, 0.016);
            (caret_y(&ui, id, VIEW), {
                ui.get::<CodeEditor>(id).unwrap().scroll_offset()
            })
        };
        let (y, before) = jump(5000, 300.);
        assert!((300.0..400.0).contains(&y), "beneath the list, at {y}");
        // A place that can be read already stays, and one behind the list comes out.
        assert_eq!(jump(5001, 300.).1, before);
        let (y, _) = jump(4990, 300.);
        assert!((300.0..400.0).contains(&y), "beneath the list, at {y}");
        // Without a list it can stay where it is, and a list over everything still leaves some lines.
        let before = jump(4985, 0.).1;
        assert_eq!(jump(4986, 0.).1, before);
        let (y, _) = jump(200, 4000.);
        assert!((300.0..400.0).contains(&y), "still in view, at {y}");
    }

    #[test]
    fn a_jump_before_the_editor_is_mounted_is_not_lost() {
        let mut editor = CodeEditor::new("let x = 1;\n".repeat(9000));
        editor.document_mut().move_to(P::new(4999, 0), false);
        editor.reveal_caret();
        let mut ui = Ui::new();
        let id = ui.add(editor);
        ui.style_mut(id).unwrap().size = VIEW.size();
        ui.update(&InputState::default(), VIEW, 0.016);
        ui.update(&InputState::default(), VIEW, 0.016);
        assert!((100.0..300.0).contains(&caret_y(&ui, id, VIEW)));
    }

    fn middle(ui: &mut Ui, phase: Phase, at: Vec2, time: f64) {
        let mut input = InputState::default();
        input.mouse = at;
        input.push_at(
            time,
            InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Middle)),
        );
        ui.update(&input, VIEW, 1. / 60.);
    }

    #[test]
    fn a_middle_click_scrolls_the_editor_until_a_click_or_escape() {
        let (mut ui, id) = mounted(9000);
        let scroll = |ui: &Ui| ui.get::<CodeEditor>(id).unwrap().scroll_offset().y;
        let caret = ui.get::<CodeEditor>(id).unwrap().document().caret();
        for escape in [true, false] {
            let at = VIEW.center();
            let below = at + Vec2::Y * 120.;
            let start = scroll(&ui);
            middle(&mut ui, Phase::Down, at, 1.);
            middle(&mut ui, Phase::Up, at, 1.05);
            middle(&mut ui, Phase::Move, below, 1.1);
            let mut still = InputState::default();
            still.mouse = below;
            for _ in 0..30 {
                ui.update(&still, VIEW, 1. / 60.);
            }
            let moved = scroll(&ui);
            assert!(moved > start + 20., "{start} to {moved}");

            if escape {
                let mut input = InputState::default();
                input.push(InputEvent::key(Key::Escape, true));
                ui.update(&input, VIEW, 1. / 60.);
            } else {
                middle(&mut ui, Phase::Down, below, 3.);
                middle(&mut ui, Phase::Up, below, 3.05);
            }
            let stopped = scroll(&ui);
            for _ in 0..30 {
                ui.update(&still, VIEW, 1. / 60.);
            }
            assert_eq!(scroll(&ui), stopped);
        }
        assert_eq!(ui.get::<CodeEditor>(id).unwrap().document().caret(), caret);
    }
}

/// Where a language has tags, whoever types, pastes or cuts in the name of one changes the other, unless that is off.
#[test]
fn a_tag_is_renamed_together_with_the_one_that_belongs_to_it() {
    let open = |path: &str, text: &str, column: usize| {
        let mut editor = CodeEditor::new(text);
        editor.set_file_path(path);
        editor.document_mut().move_to(p(column), false);
        editor
    };
    let mut editor = open("view.html", "<b>one</b>", 2);
    keys(&mut editor, "ig");
    assert_eq!(editor.document().text(), "<big>one</big>");
    editor.document_mut().select(p(1), p(4));
    assert_eq!(editor.cut_text(), "big");
    assert_eq!(editor.document().text(), "<>one</>");
    editor.paste_text("em");
    assert_eq!(editor.document().text(), "<em>one</em>");
    keys(&mut editor, " id");
    assert_eq!(editor.document().text(), "<em id>one</em>", "an attribute belongs to one of them");

    for (path, wanted) in [("list.tsx", "<ulx>a</ulx>"), ("list.xml", "<ulx>a</ulx>"), ("list.rs", "<ulx>a</ul>")] {
        let mut editor = open(path, "<ul>a</ul>", 3);
        keys(&mut editor, "x");
        assert_eq!(editor.document().text(), wanted, "{path}");
    }
    let mut editor = open("view.html", "<b>one</b>", 2);
    editor.set_linked_editing(false);
    keys(&mut editor, "x");
    assert_eq!(editor.document().text(), "<bx>one</b>");
}
