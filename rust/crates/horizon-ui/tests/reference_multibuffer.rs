//! Reference tests of the multibuffer, ported from the C# `Horizon.Tests/UI/MultibufferTests.cs` (the class
//! `Horizon.Tests.MultibufferTests`) with its documents, its excerpts and its expected values.
//!
//! How the C# test is read here:
//! - A `UITextDocument` is a `SharedDocument` (`Rc<RefCell<TextDocument>>`), documents are the same document when
//!   they are the same handle (`Rc::ptr_eq`).
//! - `UIMultibuffer.Changed` is an event in C#. The Rust multibuffer is pulled: every edit through it makes the rows
//!   again and counts up `UiMultibuffer::revision`, and an edit made straight in a document (`doc.Undo()`) is
//!   followed by `sync_if_needed` (what an editor calls every tick, and before each of its own edits).
//! - Lines and columns are what the Rust types count, a column is a byte of the line and the lines of the fixtures
//!   are all ASCII, so a column is a character as in C#.
//! - `UIMultibuffer.DeleteRange` returns whether it did something in C#, `UiMultibuffer::delete_range` returns
//!   nothing. Where the C# test asserts that, this one asserts what the delete did.
//!
//! Nothing here opens a window, asks for a GPU or starts a process: the editor is given events by its own
//! `Widget::event`, the way the runtime gives them.
#[path = "reference_multibuffer/fixtures.rs"]
mod fixtures;

use fixtures::{BACKSPACE, buffer_of, doc, excerpt, line_of, press, shows, type_into};
use horizon_ui::multibuffer::{MultibufferEditor, MultibufferRowKind, UiMultibuffer};

/// `MultibufferTests.Multi_file_excerpt_projection_maps_virtual_and_source_lines`
#[test]
fn multi_file_excerpt_projection_maps_virtual_and_source_lines() {
    let doc_a = doc("a0\na1\na2\na3\na4");
    let doc_b = doc("b0\nb1\nb2");

    let mut buffer = UiMultibuffer::new();
    buffer.add_excerpt(excerpt(&doc_a, "a.cs", "src/a.cs", 1, 2));
    buffer.add_excerpt(excerpt(&doc_b, "b.cs", "src/b.cs", 0, 1));

    // Expected rows:
    // 0: Header(0) a.cs
    // 1: Code(0, src=1) "a1"
    // 2: Code(0, src=2) "a2"
    // 3: Header(1) b.cs
    // 4: Code(1, src=0) "b0"
    // 5: Code(1, src=1) "b1"
    assert_eq!(6, buffer.row_count());
    assert_eq!(MultibufferRowKind::Header, buffer.rows()[0].kind);
    assert_eq!(None, buffer.virtual_line_to_source(0));

    assert!(shows(&buffer, 1, &doc_a, 1));
    assert!(shows(&buffer, 2, &doc_a, 2));
    assert_eq!(MultibufferRowKind::Header, buffer.rows()[3].kind);
    assert!(shows(&buffer, 4, &doc_b, 0));
    assert!(shows(&buffer, 5, &doc_b, 1));

    assert_eq!(Some(1), buffer.source_to_virtual_line(&doc_a, 1));
    assert_eq!(Some(2), buffer.source_to_virtual_line(&doc_a, 2));
    // C# answers -1 for a line no row shows
    assert_eq!(None, buffer.source_to_virtual_line(&doc_a, 0));
    assert_eq!(Some(4), buffer.source_to_virtual_line(&doc_b, 0));
    assert_eq!(Some(5), buffer.source_to_virtual_line(&doc_b, 1));
}

/// `MultibufferTests.Bidirectional_edits_mutate_backing_documents_and_preserve_undo`
#[test]
fn bidirectional_edits_mutate_backing_documents_and_preserve_undo() {
    let doc_a = doc("let x = 1;\nlet y = 2;\nlet z = 3;");
    let doc_b = doc("fn foo() {}\nfn bar() {}");

    let mut buffer = buffer_of(&[
        (&doc_a, "a.hor", "a.hor", 0, 1),
        (&doc_b, "b.hor", "b.hor", 0, 1),
    ]);

    // `mb.Changed += () => changedCount++`: each edit through the buffer makes its rows again
    let revision_before = buffer.revision();

    assert!(buffer.insert_text(1, 8, "42 + "));
    assert_eq!("let x = 42 + 1;", line_of(&doc_a, 0));
    assert!(doc_a.borrow().can_undo());

    assert!(buffer.replace_line(5, "fn bar_updated() {}"));
    assert_eq!("fn bar_updated() {}", line_of(&doc_b, 1));
    assert!(doc_b.borrow().can_undo());

    buffer.delete_range(2, 4, 2, 6);
    assert_eq!("let = 2;", line_of(&doc_a, 1));
    assert!(buffer.revision() - revision_before >= 3);

    // Undo on backing document restores text, the multibuffer follows it
    doc_a.borrow_mut().undo();
    buffer.sync_if_needed();
    assert_eq!("let y = 2;", line_of(&doc_a, 1));
    doc_a.borrow_mut().undo();
    buffer.sync_if_needed();
    assert_eq!("let x = 1;", line_of(&doc_a, 0));
}

/// `MultibufferTests.Line_insertions_and_deletions_shift_subsequent_excerpts_and_virtual_lines`
#[test]
fn line_insertions_and_deletions_shift_subsequent_excerpts_and_virtual_lines() {
    let document = doc("L0\nL1\nL2\nL3\nL4\nL5\nL6\nL7\nL8\nL9");
    let mut buffer = buffer_of(&[
        (&document, "first", "f.hor", 1, 2),
        (&document, "second", "f.hor", 6, 7),
    ]);

    // Initial rows:
    // 0: Header(0) [1..2]
    // 1: Code(0, 1)
    // 2: Code(0, 2)
    // 3: Gap(1, gap=3) [3,4,5]
    // 4: Header(1) [6..7]
    // 5: Code(1, 6)
    // 6: Code(1, 7)
    assert_eq!(7, buffer.row_count());
    assert_eq!(MultibufferRowKind::Gap, buffer.rows()[3].kind);
    assert_eq!(3, buffer.rows()[3].gap_line_count);
    assert_eq!(Some(5), buffer.source_to_virtual_line(&document, 6));

    // Insert 2 new lines inside the first excerpt (at virtual line 1, col 2)
    assert!(buffer.insert_text(1, 2, "\nNEW_A\nNEW_B"));

    // First excerpt expands from [1..2] to [1..4]; second shifts from [6..7] to [8..9]
    assert_eq!(1, buffer.excerpts()[0].start_line);
    assert_eq!(4, buffer.excerpts()[0].end_line);
    assert_eq!(8, buffer.excerpts()[1].start_line);
    assert_eq!(9, buffer.excerpts()[1].end_line);
    assert_eq!(Some(7), buffer.source_to_virtual_line(&document, 8));
    assert_eq!("L6", line_of(&document, 8));

    // Undo restores both excerpts' ranges and virtual lines
    document.borrow_mut().undo();
    buffer.sync_if_needed();
    assert_eq!(1, buffer.excerpts()[0].start_line);
    assert_eq!(2, buffer.excerpts()[0].end_line);
    assert_eq!(6, buffer.excerpts()[1].start_line);
    assert_eq!(7, buffer.excerpts()[1].end_line);
    assert_eq!(Some(5), buffer.source_to_virtual_line(&document, 6));
}

/// `MultibufferTests.Cross_excerpt_delete_does_not_delete_hidden_gap_lines`
#[test]
fn cross_excerpt_delete_does_not_delete_hidden_gap_lines() {
    let document = doc("0\n1\n2\n3\n4\n5\n6");
    let mut buffer = buffer_of(&[
        (&document, "top", "t.txt", 0, 1),
        (&document, "bottom", "t.txt", 5, 6),
    ]);

    // Delete from virtual line 1 col 0 ("0") across gap to virtual line 5 col 1 ("5")
    let top = buffer
        .source_to_virtual_line(&document, 0)
        .expect("the first excerpt shows line 0");
    let bottom = buffer
        .source_to_virtual_line(&document, 5)
        .expect("the second excerpt shows line 5");
    buffer.delete_range(top, 0, bottom, 1);

    // Hidden lines "2", "3", "4" must still be intact in doc (shifted up by 1 after excerpt 0 collapsed 2 lines -> 1)!
    let text = document.borrow().text();
    assert!(text.contains('2'));
    assert!(text.contains('3'));
    assert!(text.contains('4'));
    assert_eq!("2", line_of(&document, 1));
    assert_eq!("3", line_of(&document, 2));
    assert_eq!("4", line_of(&document, 3));
}

/// `MultibufferTests.Collapse_expand_and_expand_context_update_rows_correctly`
#[test]
fn collapse_expand_and_expand_context_update_rows_correctly() {
    let document = doc("0\n1\n2\n3\n4\n5\n6\n7");
    let mut buffer = UiMultibuffer::new();
    let index = buffer.add_excerpt(excerpt(&document, "slice", "s.txt", 3, 4));

    assert_eq!(3, buffer.row_count()); // Header + 2 code lines
    assert!(buffer.toggle_collapse(index));
    assert!(buffer.excerpts()[index].collapsed);
    assert_eq!(1, buffer.row_count()); // Header only
    assert_eq!(None, buffer.source_to_virtual_line(&document, 3));

    assert!(buffer.toggle_collapse(index));
    assert!(!buffer.excerpts()[index].collapsed);
    assert_eq!(3, buffer.row_count());
    assert_eq!(Some(1), buffer.source_to_virtual_line(&document, 3));

    // Expand context by 2 lines above and 3 lines below (clamped to [1..7])
    assert!(buffer.expand_context(index, 2, 3));
    assert_eq!(1, buffer.excerpts()[index].start_line);
    assert_eq!(7, buffer.excerpts()[index].end_line);
    assert_eq!(8, buffer.row_count()); // Header + 7 code lines

    // Contract context back inward
    assert!(buffer.contract_context(index, 2));
    assert_eq!(3, buffer.excerpts()[index].start_line);
    assert_eq!(5, buffer.excerpts()[index].end_line);
}

/// `MultibufferTests.Multibuffer_editor_propagates_typing_to_backing_document`
#[test]
fn multibuffer_editor_propagates_typing_to_backing_document() {
    let document = doc("alpha\nbeta");
    let mut editor = MultibufferEditor::new();
    editor.add_excerpt(excerpt(&document, "test.txt", "test.txt", 0, 1));

    assert!(editor.go_to_source(&document, 1, 4));
    assert_eq!(2, editor.caret_virtual_line());
    assert_eq!(4, editor.caret_column());

    type_into(&mut editor, '!');
    assert_eq!("beta!", line_of(&document, 1));
    assert_eq!(5, editor.caret_column());

    press(&mut editor, BACKSPACE);
    assert_eq!("beta", line_of(&document, 1));
    assert_eq!(4, editor.caret_column());
}
