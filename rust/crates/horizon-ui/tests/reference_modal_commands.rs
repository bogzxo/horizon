//! Supplementary C# ModalEditorTests / CodeCommentsTests parity references.
//! Scope: reference-only additions; no production changes.

use horizon_text::{TextDocument as Doc, TextPosition as P};

fn doc(text: &str, line: usize, column: usize) -> Doc {
    let mut d = Doc::from_text(text);
    d.move_to(P::new(line, column), false);
    d
}

// --- Comment parity (actual TextDocument API) ---

#[test]
fn line_comment_toggle_round_trip() {
    let mut d = doc("    a();\n    b();", 0, 0);
    d.select(P::new(0, 0), P::new(1, 3));
    d.toggle_comment();
    assert_eq!(d.text(), "    // a();\n    // b();");
    d.toggle_comment();
    assert_eq!(d.text(), "    a();\n    b();");
}

#[test]
fn comment_uncomment_selection_one_way() {
    let mut d = doc("// a();\nb();", 0, 0);
    d.select_all();
    d.comment_selection();
    assert_eq!(d.text(), "// // a();\n// b();");
    d.uncomment_selection();
    assert_eq!(d.text(), "// a();\nb();");
    d.uncomment_selection();
    assert_eq!(d.text(), "a();\nb();");
}

#[test]
fn block_comment_wraps_selection_and_unwraps() {
    let mut d = doc("int x = 1;", 0, 0);
    d.select(P::new(0, 4), P::new(0, 5));
    d.toggle_block_comment();
    assert_eq!(d.text(), "int /* x */ = 1;");
    assert_eq!(d.selected_text(), "x");
    d.toggle_block_comment();
    assert_eq!(d.text(), "int x = 1;");
    assert_eq!(d.selected_text(), "x");
}

#[test]
fn block_comment_empty_pair_inserts_and_removes() {
    let mut d = doc("f();", 0, 2);
    d.toggle_block_comment();
    assert_eq!(d.text(), "f(/*  */);");
    assert_eq!(d.caret(), P::new(0, 5));
    d.toggle_block_comment();
    assert_eq!(d.text(), "f();");
}

#[test]
fn select_all_occurrences_selects_word_matches() {
    let mut d = doc("hit hitter hit\nhit", 0, 12);
    assert!(d.select_all_occurrences());
    assert_eq!(d.caret_count(), 3);
    assert_eq!(d.selected_text(), "hit");
}

// --- Modal editor parity (uses editor_contracts-style API surface) ---

use horizon_ui::editor::{CodeEditor, ModalDialect, ModalMode};

fn keys(e: &mut CodeEditor, keys: &str) {
    for c in keys.chars() {
        e.type_character(c);
    }
}
fn p(line: usize, col: usize) -> P {
    P::new(line, col)
}

#[test]
fn vim_mode_transitions_and_insert_entry_variants() {
    let mut e = CodeEditor::new("  hello");
    e.set_modal_dialect(ModalDialect::Vim);
    assert_eq!(e.modal_mode(), ModalMode::Normal);

    e.document_mut().move_to(p(0, 2), false);
    keys(&mut e, "aX\u{1b}");
    assert_eq!(e.document().text(), "  hXello");

    keys(&mut e, "I>\u{1b}");
    assert_eq!(e.document().text(), "  >hXello");

    keys(&mut e, "A!\u{1b}");
    assert_eq!(e.document().text(), "  >hXello!");

    keys(&mut e, "obelow\u{1b}");
    assert_eq!(e.document().text(), "  >hXello!\n  below");

    keys(&mut e, "Oabove\u{1b}");
    assert_eq!(e.document().text(), "  >hXello!\n  above\n  below");
}

#[test]
fn vim_count_motions_find_and_bracket() {
    let mut e = CodeEditor::new("  one two three four\nline2\nline3\nline4\nfoo(bar, baz)");
    e.set_modal_dialect(ModalDialect::Vim);
    keys(&mut e, "3j");
    assert_eq!(e.caret_position().line, 3);
    keys(&mut e, "gg");
    assert_eq!(e.caret_position().line, 0);
    keys(&mut e, "^");
    assert_eq!(e.caret_position(), p(0, 2));
    keys(&mut e, "2w");
    assert_eq!(e.caret_position(), p(0, 10));
    keys(&mut e, "b");
    assert_eq!(e.caret_position(), p(0, 6));
    keys(&mut e, "e");
    assert_eq!(e.caret_position(), p(0, 8));
    keys(&mut e, "$");
    assert_eq!(e.caret_position(), p(0, 19));
    keys(&mut e, "0");
    assert_eq!(e.caret_position(), p(0, 0));
    keys(&mut e, "G");
    assert_eq!(e.caret_position().line, 4);
    keys(&mut e, "fa");
    assert_eq!(e.caret_position(), p(4, 5));
    keys(&mut e, ";");
    assert_eq!(e.caret_position(), p(4, 10));
    keys(&mut e, "0f(%");
    assert_eq!(e.caret_position(), p(4, 12));
    keys(&mut e, "%");
    assert_eq!(e.caret_position(), p(4, 3));
}

#[test]
fn vim_operators_registers_and_undo_redo() {
    let mut e = CodeEditor::new("alpha\nbeta\ngamma\ndelta");
    e.set_modal_dialect(ModalDialect::Vim);
    keys(&mut e, "yy");
    keys(&mut e, "p");
    assert_eq!(e.document().text(), "alpha\nalpha\nbeta\ngamma\ndelta");
    keys(&mut e, "u");
    assert_eq!(e.document().text(), "alpha\nbeta\ngamma\ndelta");
    // redo via ctrl-r is runtime/keymapped; keep this as document-level redo expectation in modal flow owner follow-up.
    e.document_mut().redo();
    assert_eq!(e.document().text(), "alpha\nalpha\nbeta\ngamma\ndelta");
    keys(&mut e, "gg2dd");
    assert_eq!(e.document().text(), "beta\ngamma\ndelta");
    keys(&mut e, "J");
    assert_eq!(e.document().text(), "beta gamma\ndelta");
    keys(&mut e, "0cwOMEGA\u{1b}");
    assert_eq!(e.document().text(), "OMEGA gamma\ndelta");
    keys(&mut e, "0rX");
    assert_eq!(e.document().text(), "XMEGA gamma\ndelta");
    keys(&mut e, "x");
    assert_eq!(e.document().text(), "MEGA gamma\ndelta");
    keys(&mut e, "$X");
    assert_eq!(e.document().text(), "MEGA gama\ndelta");
}

#[test]
fn vim_text_objects_diw_daw_quotes_and_blocks() {
    let mut e = CodeEditor::new("hello world");
    e.set_modal_dialect(ModalDialect::Vim);
    e.document_mut().move_to(p(0, 1), false);
    keys(&mut e, "diw");
    assert_eq!(e.document().text(), " world");

    let mut e = CodeEditor::new("hello world");
    e.set_modal_dialect(ModalDialect::Vim);
    e.document_mut().move_to(p(0, 1), false);
    keys(&mut e, "daw");
    assert_eq!(e.document().text(), "world");

    let mut e = CodeEditor::new("var s = \"secret value\";");
    e.set_modal_dialect(ModalDialect::Vim);
    e.document_mut().move_to(p(0, 11), false);
    keys(&mut e, "di\"");
    assert_eq!(e.document().text(), "var s = \"\";");

    let mut e = CodeEditor::new("fn() { body }");
    e.set_modal_dialect(ModalDialect::Vim);
    e.document_mut().move_to(p(0, 8), false);
    keys(&mut e, "di{");
    assert_eq!(e.document().text(), "fn() {}");
}

#[test]
fn vim_visual_modes_and_ex_substitute() {
    let mut e = CodeEditor::new("hello world\nsecond line");
    e.set_modal_dialect(ModalDialect::Vim);
    keys(&mut e, "vey");
    keys(&mut e, "G$p");
    assert_eq!(e.document().text(), "hello world\nsecond linehello");

    let mut e = CodeEditor::new("one\ntwo\nthree");
    e.set_modal_dialect(ModalDialect::Vim);
    keys(&mut e, "Vjd");
    assert_eq!(e.document().text(), "three");

    let mut e = CodeEditor::new("foo 1\nfoo 2\nbar foo 3");
    e.set_modal_dialect(ModalDialect::Vim);
    keys(&mut e, ":%s/foo/baz/g\n");
    assert_eq!(e.document().text(), "baz 1\nbaz 2\nbar baz 3");
}

#[test]
fn helix_motions_and_object_change() {
    let mut e = CodeEditor::new("alpha beta gamma\ndelta epsilon");
    e.set_modal_dialect(ModalDialect::Helix);
    keys(&mut e, "w");
    assert!(e.document().has_selection());
    assert_eq!(e.document().selected_text(), "alpha ");
    keys(&mut e, "d");
    assert_eq!(e.document().text(), "beta gamma\ndelta epsilon");
    assert!(!e.document().has_selection());

    let mut e = CodeEditor::new("call(one, two)");
    e.set_modal_dialect(ModalDialect::Helix);
    e.document_mut().move_to(p(0, 6), false);
    keys(&mut e, "miw");
    assert_eq!(e.document().selected_text(), "one");
    keys(&mut e, "ma(");
    assert_eq!(e.document().selected_text(), "(one, two)");
    keys(&mut e, "c()\u{1b}");
    assert_eq!(e.document().text(), "call()");
}
