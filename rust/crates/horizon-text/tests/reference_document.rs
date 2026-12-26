//! Reference behaviour tests for `TextDocument`, ported from the C# `UITextDocument` suites.
//!
//! C# sources (under `horizon/Horizon.Tests/UI/`):
//! - `UITextDocumentTests.cs` (line edits, undo/redo, find/replace, multi-caret, words, line moves)
//! - `UITextGraphemeTests.cs` (grapheme clusters: movement, delete/backspace, word selection, box select)
//! - `Pass4DocumentAndScriptingTests.cs` (multi-caret undo/redo, multi-caret paste, 220-caret edits)
//!
//! Column differences: C# columns count UTF-16 code units, `TextPosition::column` is a UTF-8 byte offset, so
//! cluster widths are byte counts here (🙂 4, 👍🏽 8, 👨‍👩‍👧 18, 🇬🇧 8, e + U+0301 3).
//!
//! Known API gaps (the Rust document has no equivalent, so no test pretends otherwise):
//! - `UITextDocument.LinesReordered` / `LinesShifted` events: only the pull model (`last_edit`,
//!   `dirty_from_line`) exists; the tests below check what the pull model reports for the same edits.
//! - `UITextDocument.ApplyExternal(text, map, remap)`: use `apply_edits`; remapping callbacks do not exist.
//! - Soft wrap is not a document concern in Rust; see `horizon-ui/tests/reference_editor.rs`.

use horizon_text::{
    BoxCorner, EditRange, FindOptions, FoldRange, LineEnding, TextDocument, TextEdit, TextMatch, TextPosition,
    TextSelection,
};

fn pos(line: usize, column: usize) -> TextPosition {
    TextPosition::new(line, column)
}

fn corner(line: usize, column: usize) -> BoxCorner {
    BoxCorner { line, column }
}

/// C# `Doc(text, line, column)`.
fn doc(text: &str, line: usize, column: usize) -> TextDocument {
    let mut d = TextDocument::new();
    d.set_text(text.to_owned());
    d.move_to(pos(line, column), false);
    d
}

/// C# `Type(doc, text)`.
fn type_text(d: &mut TextDocument, text: &str) {
    for c in text.chars() {
        d.type_char(c);
    }
}

fn opts() -> FindOptions {
    FindOptions::default()
}

// ---------------------------------------------------------------------------------------------
// Line edits (UITextDocumentTests)
// ---------------------------------------------------------------------------------------------

#[test]
fn typing_goes_in_at_the_caret_and_over_a_selection() {
    let mut d = doc("let x = 1;", 0, 4);
    type_text(&mut d, "yy");
    assert_eq!(d.text(), "let yyx = 1;");

    d.select(pos(0, 4), pos(0, 7));
    type_text(&mut d, "z");
    assert_eq!(d.text(), "let z = 1;");
    assert_eq!(d.caret(), pos(0, 5));
}

#[test]
fn enter_keeps_the_indentation_and_goes_in_after_a_bracket() {
    let mut d = doc("    let a = {}", 0, 13);
    d.new_line();
    assert_eq!(d.text(), "    let a = {\n        \n    }");
    assert_eq!(d.caret(), pos(1, 8));

    let mut d = doc("    let b = 2;", 0, 14);
    d.new_line();
    assert_eq!(d.text(), "    let b = 2;\n    ");
}

#[test]
fn brackets_and_quotes_close_themselves_and_are_stepped_over() {
    let mut d = doc("", 0, 0);
    type_text(&mut d, "f(");
    assert_eq!(d.text(), "f()");
    type_text(&mut d, "1)");
    assert_eq!(d.text(), "f(1)");
    assert_eq!(d.caret().column, 4);

    let mut d = doc("", 0, 0);
    type_text(&mut d, "\"hi\"");
    assert_eq!(d.text(), "\"hi\"");

    // Backspace in an empty pair takes both
    let mut d = doc("", 0, 0);
    type_text(&mut d, "[");
    d.backspace();
    assert_eq!(d.text(), "");
}

#[test]
fn a_closing_bracket_on_a_line_of_its_own_goes_back_out() {
    let mut d = doc("{\n        ", 1, 8);
    d.set_close_pairs(false);
    d.type_char('}');
    assert_eq!(d.text(), "{\n    }");
}

#[test]
fn tab_indents_the_lines_of_a_selection_and_shift_tab_takes_them_out() {
    let mut d = doc("a\nb\nc", 0, 0);
    d.select(pos(0, 0), pos(1, 1));
    d.indent_lines();
    assert_eq!(d.text(), "    a\n    b\nc");

    d.outdent();
    assert_eq!(d.text(), "a\nb\nc");

    // Without a selection over lines it is spaces to the next stop
    let mut d = doc("ab", 0, 1);
    d.indent_lines();
    assert_eq!(d.text(), "a   b");
}

#[test]
fn backspace_in_the_indentation_takes_a_level() {
    let mut d = doc("        x", 0, 8);
    d.backspace();
    assert_eq!(d.text(), "    x");
}

#[test]
fn comments_go_on_and_come_off_again() {
    let mut d = doc("    a();\n    b();", 0, 0);
    d.select(pos(0, 0), pos(1, 3));
    d.toggle_comment();
    assert_eq!(d.text(), "    // a();\n    // b();");

    d.toggle_comment();
    assert_eq!(d.text(), "    a();\n    b();");
}

#[test]
fn up_and_down_keep_to_the_column_they_started_from() {
    let mut d = doc("long line here\nab\nanother long one", 0, 10);
    d.move_vertically(1, false);
    assert_eq!(d.caret(), pos(1, 2));
    d.move_vertically(1, false);
    assert_eq!(d.caret(), pos(2, 10));
}

#[test]
fn home_goes_to_the_first_thing_on_the_line_and_then_to_the_start() {
    let mut d = doc("    let x;", 0, 8);
    d.move_home(false);
    assert_eq!(d.caret().column, 4);
    d.move_home(false);
    assert_eq!(d.caret().column, 0);
}

#[test]
fn pasting_lines_puts_the_caret_after_them() {
    let mut d = doc("ab", 0, 1);
    d.insert("1\r\n2\n3");
    assert_eq!(d.text(), "a1\n2\n3b");
    assert_eq!(d.caret(), pos(2, 1));
    assert_eq!(d.text_between(pos(0, 1), pos(1, 1)), "1\n2");
}

#[test]
fn lines_move_and_duplicate() {
    let mut d = doc("one\ntwo\nthree", 1, 0);
    d.move_lines(-1);
    assert_eq!(d.text(), "two\none\nthree");
    assert_eq!(d.caret().line, 0);

    d.duplicate();
    assert_eq!(d.text(), "two\ntwo\none\nthree");
}

#[test]
fn words_are_stepped_over_and_selected() {
    let mut d = doc("let text_scale = 0.3;", 0, 0);
    d.move_word(1, false);
    assert_eq!(d.caret().column, 4);
    d.move_word(1, false);
    assert_eq!(d.caret().column, 15);

    d.select_word_at(pos(0, 7));
    assert_eq!(d.selected_text(), "text_scale");
}

#[test]
fn dragging_after_a_double_click_takes_whole_words_either_way() {
    let mut d = doc("let quick brown fox = jumps;", 0, 0);
    d.select_word_at(pos(0, 11));
    let (from, to) = (d.anchor(), d.caret());
    assert_eq!(d.selected_text(), "brown");

    d.select_words_to(from, to, pos(0, 17));
    assert_eq!(d.selected_text(), "brown fox");

    d.select_words_to(from, to, pos(0, 5));
    assert_eq!(d.selected_text(), "quick brown");

    d.select_words_to(from, to, pos(0, 12));
    assert_eq!(d.selected_text(), "brown");
}

#[test]
fn the_selected_length_is_the_selected_texts_length() {
    // C# theory `TheSelectedLengthIsTheSelectedTextsLength` rows.
    let rows = [
        (0, 1, 0, 4),
        (0, 2, 1, 3),
        (0, 0, 2, 5),
        (1, 0, 1, 0),
        (2, 5, 0, 1),
    ];
    for (fl, fc, tl, tc) in rows {
        let mut d = TextDocument::from_text("one two\nthree\nfour five");
        d.select(pos(fl, fc), pos(tl, tc));
        assert_eq!(
            d.selected_length(),
            d.selected_text().len(),
            "{fl},{fc} -> {tl},{tc}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Delta undo (UITextDocumentTests + Pass4DocumentAndScriptingTests)
// ---------------------------------------------------------------------------------------------

#[test]
fn a_run_of_typing_undoes_as_one_step_and_redoes() {
    let mut d = doc("x", 0, 0);
    d.move_to_end(false);
    type_text(&mut d, "abc");
    d.new_line();
    type_text(&mut d, "de");

    assert_eq!(d.text(), "xabc\nde");
    d.undo();
    assert_eq!(d.text(), "xabc\n");
    d.undo();
    assert_eq!(d.text(), "xabc");
    d.undo();
    assert_eq!(d.text(), "x");
    assert!(!d.can_undo());

    d.redo();
    assert_eq!(d.text(), "xabc");
}

/// C# `Selected_line_reordering_reports_the_inverse_range_on_undo`: the document cannot raise
/// `LinesReordered`, so the same edit is checked through the text and the pull-model edit range.
#[test]
fn selected_line_reordering_undoes_and_redoes_exactly() {
    let mut d = doc("first\nsecond\nthird\nlast", 0, 0);
    d.select(pos(0, 0), pos(2, 0));
    d.move_lines(1);
    assert_eq!(d.text(), "third\nfirst\nsecond\nlast");
    let moved = d.last_edit().expect("move reports an edit range");
    assert_eq!(moved.start_line, 0);
    assert_eq!(
        moved.old_end_line, moved.new_end_line,
        "a reorder keeps the line count"
    );

    d.clear_dirty();
    d.undo();
    assert_eq!(d.text(), "first\nsecond\nthird\nlast");
    assert_eq!(d.dirty_from_line(), Some(0));
    let undone = d.last_edit().expect("undo reports an edit range");
    assert_eq!(undone.old_end_line, undone.new_end_line);

    d.redo();
    assert_eq!(d.text(), "third\nfirst\nsecond\nlast");
    d.move_lines(-1);
    assert_eq!(d.text(), "first\nsecond\nthird\nlast");

    // Moving past the ends, and by zero, changes nothing and records nothing new.
    let version = d.version();
    d.move_lines(-1);
    d.move_lines(0);
    assert_eq!(d.text(), "first\nsecond\nthird\nlast");
    assert_eq!(d.version(), version);
}

/// C# `Undo_and_redo_replay_all_line_shifts_of_a_bracket_newline`: a line below the edit moves from 1 to 3 and
/// back. The pull model has to describe the same shift: lines grow by two below `start_line`.
#[test]
fn undo_and_redo_replay_all_line_shifts_of_a_bracket_newline() {
    let mut d = doc("{}\nafter", 0, 1);
    assert_eq!(d.line_at(1), "after");
    d.new_line();
    assert_eq!(d.line_count(), 4);
    assert_eq!(d.line_at(3), "after");
    let made = d.last_edit().unwrap();
    assert_eq!(made.start_line, 0);
    assert_eq!(made.new_end_line - made.old_end_line, 2);

    d.clear_dirty();
    d.undo();
    assert_eq!(d.text(), "{}\nafter");
    assert_eq!(d.line_at(1), "after");
    let undone = d.last_edit().unwrap();
    assert_eq!(undone.start_line, 0);
    assert_eq!(undone.old_end_line - undone.new_end_line, 2);

    d.redo();
    assert_eq!(d.line_count(), 4);
    assert_eq!(d.line_at(3), "after");
}

#[test]
fn undo_after_a_multi_line_replace_restores_every_line_and_the_selection() {
    let mut d = doc("a\nb\nc\nd", 0, 0);
    d.select(pos(1, 0), pos(2, 1));
    d.insert("X\nY\nZ");
    assert_eq!(d.text(), "a\nX\nY\nZ\nd");
    d.undo();
    assert_eq!(d.text(), "a\nb\nc\nd");
    assert_eq!(d.selection_start(), pos(1, 0));
    assert_eq!(d.selection_end(), pos(2, 1));
    d.redo();
    assert_eq!(d.text(), "a\nX\nY\nZ\nd");
}

#[test]
fn undo_with_nothing_to_undo_keeps_the_extra_carets() {
    let mut d = doc("alpha = 1;\nbeta = 2;\ngamma = 3;", 0, 5);
    d.add_caret(pos(1, 4));
    d.add_caret(pos(2, 5));
    assert_eq!(d.caret_count(), 3);
    d.undo();
    assert_eq!(d.caret_count(), 3);
}

#[test]
fn multi_cursor_undo_and_redo_save_and_restore_extra_carets_and_selections() {
    let mut d = doc("alpha = 1;\nbeta = 2;\ngamma = 3;", 0, 5);
    d.add_caret(pos(1, 4));
    d.add_caret(pos(2, 5));

    let primary_before = d.caret();
    let extras_before: Vec<TextSelection> = d.extra_carets().to_vec();

    type_text(&mut d, "_v2");
    assert_eq!(d.text(), "alpha_v2 = 1;\nbeta_v2 = 2;\ngamma_v2 = 3;");
    assert_eq!(d.caret_count(), 3);
    let primary_after = d.caret();
    let extras_after: Vec<TextSelection> = d.extra_carets().to_vec();

    d.undo();
    assert_eq!(d.text(), "alpha = 1;\nbeta = 2;\ngamma = 3;");
    assert_eq!(d.caret_count(), 3);
    assert_eq!(d.caret(), primary_before);
    assert_eq!(d.extra_carets(), extras_before.as_slice());

    d.redo();
    assert_eq!(d.text(), "alpha_v2 = 1;\nbeta_v2 = 2;\ngamma_v2 = 3;");
    assert_eq!(d.caret(), primary_after);
    assert_eq!(d.extra_carets(), extras_after.as_slice());

    // Non-empty multi-caret selections also survive undo/redo
    d.select(pos(0, 0), pos(0, 5));
    d.set_extra_carets([
        TextSelection::new(pos(1, 4), pos(1, 0)),
        TextSelection::new(pos(2, 5), pos(2, 0)),
    ]);
    d.insert("x");
    assert_eq!(d.text(), "x_v2 = 1;\nx_v2 = 2;\nx_v2 = 3;");

    d.undo();
    assert_eq!(d.text(), "alpha_v2 = 1;\nbeta_v2 = 2;\ngamma_v2 = 3;");
    assert_eq!(d.caret_count(), 3);
    assert_eq!(d.caret(), pos(0, 5));
    assert_eq!(d.anchor(), pos(0, 0));
    assert_eq!(
        d.extra_carets()[0],
        TextSelection::new(pos(1, 4), pos(1, 0))
    );
    assert_eq!(
        d.extra_carets()[1],
        TextSelection::new(pos(2, 5), pos(2, 0))
    );
}

// ---------------------------------------------------------------------------------------------
// Multi-caret (UITextDocumentTests + Pass4DocumentAndScriptingTests)
// ---------------------------------------------------------------------------------------------

#[test]
fn typing_goes_in_at_every_caret_and_one_undo_takes_it_all_back() {
    let mut d = doc("jab: 5,\nkick: 7,\nsweep: 9,", 0, 3);
    d.add_caret(pos(1, 4));
    d.add_caret(pos(2, 5));
    assert_eq!(d.caret_count(), 3);

    type_text(&mut d, "_x");
    assert_eq!(d.text(), "jab_x: 5,\nkick_x: 7,\nsweep_x: 9,");
    assert_eq!(d.caret_count(), 3);

    d.backspace();
    assert_eq!(d.text(), "jab_: 5,\nkick_: 7,\nsweep_: 9,");

    d.undo();
    d.undo();
    assert_eq!(d.text(), "jab: 5,\nkick: 7,\nsweep: 9,");
    assert_eq!(d.caret_count(), 3);
}

#[test]
fn carets_on_one_line_each_edit_their_own_place() {
    let mut d = doc("a b c", 0, 1);
    d.add_caret(pos(0, 3));
    d.add_caret(pos(0, 5));
    type_text(&mut d, "!");
    assert_eq!(d.text(), "a! b! c!");
    d.backspace();
    d.backspace();
    assert_eq!(d.text(), "  ");
}

#[test]
fn control_d_takes_the_word_then_every_next_place_of_it() {
    let mut d = doc("let speed = speed + speedy;", 0, 6);
    assert!(d.add_next_occurrence());
    assert_eq!(d.selected_text(), "speed");
    assert!(d.add_next_occurrence());
    assert!(d.add_next_occurrence());
    assert_eq!(d.caret_count(), 3);

    type_text(&mut d, "pace");
    assert_eq!(d.text(), "let pace = pace + pacey;");
}

#[test]
fn carets_that_run_into_each_other_are_one() {
    let mut d = doc("first line", 0, 3);
    d.add_caret(pos(0, 7));
    d.move_home(false);
    assert!(!d.has_extra_carets());
    assert_eq!(d.caret(), pos(0, 0));
}

#[test]
fn a_selection_split_into_line_ends_and_a_column_each_type_on_every_line() {
    let mut d = doc("a\nbb\nccc", 0, 0);
    d.select(pos(0, 0), pos(2, 1));
    d.carets_at_line_ends();
    assert_eq!(d.caret_count(), 3);
    type_text(&mut d, ";");
    assert_eq!(d.text(), "a;\nbb;\nccc;");

    d.select_box(corner(0, 0), corner(2, 1), 4);
    type_text(&mut d, "#");
    assert_eq!(d.text(), "#;\n#b;\n#cc;");
}

#[test]
fn pasting_as_many_lines_as_there_are_carets_hands_out_a_line_each() {
    let mut d = doc("x = ;\ny = ;", 0, 4);
    d.add_caret(pos(1, 4));
    d.insert("1\n2\n");
    assert_eq!(d.text(), "x = 1;\ny = 2;");

    d.insert("0");
    assert_eq!(d.text(), "x = 10;\ny = 20;");
}

#[test]
fn multi_caret_paste_preserves_intentional_trailing_newlines() {
    // Standard whole-line copy (single trailing newline) still distributes one line per caret
    let mut whole = doc("x = ;\ny = ;", 0, 4);
    whole.add_caret(pos(1, 4));
    whole.insert("1\n2\n");
    assert_eq!(whole.text(), "x = 1;\ny = 2;");

    // Multiple intentional trailing newlines must NOT be stripped to match caret count
    let mut trailing = doc("a\nb", 0, 1);
    trailing.add_caret(pos(1, 1));
    trailing.insert("1\n2\n\n");
    assert_eq!(trailing.text(), "a1\n2\n\n\nb1\n2\n\n");

    // Pure newline snippets must NOT be stripped to empty insertions
    let mut pure = doc("a\nb", 0, 1);
    pure.add_caret(pos(1, 1));
    pure.insert("\n\n");
    assert_eq!(pure.text(), "a\n\n\nb\n\n");

    // Single line with trailing newline pasted across two carets keeps the newline at each caret
    let mut single = doc("a\nb", 0, 1);
    single.add_caret(pos(1, 1));
    single.insert("!\n");
    assert_eq!(single.text(), "a!\n\nb!\n");
}

#[test]
fn edit_at_every_caret_handles_over_200_carets_accurately_across_edits() {
    const LINES: usize = 240;
    let initial: Vec<String> = (0..LINES).map(|i| format!("item_{i:03} = val;")).collect();
    let mut d = TextDocument::from_text(&initial.join("\n"));
    d.move_to(pos(0, 8), false);
    d.set_extra_carets((1..220).map(|i| TextSelection::new(pos(i, 8), pos(i, 8))));
    assert_eq!(d.caret_count(), 220);

    type_text(&mut d, "_ok");
    for i in 0..220 {
        assert_eq!(d.line_at(i), format!("item_{i:03}_ok = val;"));
    }
    for i in 220..LINES {
        assert_eq!(d.line_at(i), format!("item_{i:03} = val;"));
    }
    assert_eq!(d.caret_count(), 220);
    assert_eq!(d.caret(), pos(0, 11));

    d.backspace();
    d.backspace();
    d.backspace();
    for i in 0..220 {
        assert_eq!(d.line_at(i), format!("item_{i:03} = val;"));
    }

    d.new_line();
    assert_eq!(d.line_count(), LINES + 220);
    assert_eq!(d.caret_count(), 220);

    d.undo();
    assert_eq!(d.line_count(), LINES);
    assert_eq!(d.caret_count(), 220);
}

// ---------------------------------------------------------------------------------------------
// Find and replace (UITextDocumentTests)
// ---------------------------------------------------------------------------------------------

#[test]
fn find_goes_round_and_replace_all_is_one_step() {
    let mut d = doc("foo bar\nbar foo", 0, 0);
    assert!(d.find("foo", opts(), true));
    assert_eq!(d.selection_start(), pos(0, 0));
    assert!(d.find("foo", opts(), true));
    assert_eq!(d.selection_start(), pos(1, 4));
    assert!(d.find("foo", opts(), true));
    assert_eq!(d.selection_start(), pos(0, 0));
    assert!(!d.find("nope", opts(), true));

    assert_eq!(d.replace_all("bar", "baz", opts()), 2);
    assert_eq!(d.text(), "foo baz\nbaz foo");
    d.undo();
    assert_eq!(d.text(), "foo bar\nbar foo");
}

#[test]
fn find_with_options_minds_the_case_whole_words_and_regexes() {
    let mut d = doc("Jab jab jabber\nJAB", 0, 0);

    let found = d.find_all("jab", opts());
    assert_eq!(found.len(), 4);

    let found = d.find_all(
        "jab",
        FindOptions {
            match_case: true,
            ..opts()
        },
    );
    assert_eq!(
        found,
        vec![
            TextMatch {
                line: 0,
                column: 4,
                length: 3
            },
            TextMatch {
                line: 0,
                column: 8,
                length: 3
            },
        ]
    );

    let found = d.find_all(
        "jab",
        FindOptions {
            whole_word: true,
            ..opts()
        },
    );
    assert_eq!(found.len(), 3);
    assert!(!found.contains(&TextMatch {
        line: 0,
        column: 8,
        length: 3
    }));

    // A regex's matches are as long as they come out, and a bad one finds nothing and says why
    let found = d.find_all(
        r"jab\w*",
        FindOptions {
            regex: true,
            ..opts()
        },
    );
    assert!(found.contains(&TextMatch {
        line: 0,
        column: 8,
        length: 6
    }));
    let found = d.find_all(
        "(",
        FindOptions {
            regex: true,
            ..opts()
        },
    );
    assert!(found.is_empty());
    assert!(d.find_error().is_some());
}

#[test]
fn find_from_a_place_grows_the_match_rather_than_hopping_on() {
    let mut d = doc("jump jab jabber", 0, 0);
    let from = pos(0, 0);
    assert!(d.find_from("j", opts(), from, true));
    assert_eq!(d.selection_start(), pos(0, 0));
    assert!(d.find_from("ja", opts(), from, true));
    assert_eq!(d.selection_start(), pos(0, 5));
    assert!(d.find_from("jabb", opts(), from, true));
    assert_eq!(d.selection_start(), pos(0, 9));
}

#[test]
fn replace_next_swaps_the_selected_match_and_goes_on() {
    let mut d = doc("hit: 1, hit: 2", 0, 0);
    let options = FindOptions {
        regex: true,
        ..opts()
    };

    // Nothing selected that matches, it only finds the first
    assert!(!d.replace_next(r"hit: (\d)", "damage: $1", options));
    assert_eq!(d.selected_text(), "hit: 1");

    assert!(d.replace_next(r"hit: (\d)", "damage: $1", options));
    assert_eq!(d.text(), "damage: 1, hit: 2");
    assert_eq!(d.selected_text(), "hit: 2");

    d.undo();
    assert_eq!(d.text(), "hit: 1, hit: 2");
    assert_eq!(d.replace_all(r"hit: (\d)", "damage: $1", options), 2);
    assert_eq!(d.text(), "damage: 1, damage: 2");
}

#[test]
fn find_backwards_wraps_and_whole_word_skips_longer_words() {
    let mut d = doc("one two\ntwo twofold", 0, 0);
    d.move_to_end(false);
    assert!(d.find("two", opts(), false));
    assert_eq!(d.selection_start(), pos(1, 4));
    assert!(d.find(
        "two",
        FindOptions {
            whole_word: true,
            ..opts()
        },
        false
    ));
    assert_eq!(d.selection_start(), pos(1, 0));
    assert!(d.find(
        "two",
        FindOptions {
            whole_word: true,
            ..opts()
        },
        false
    ));
    assert_eq!(d.selection_start(), pos(0, 4));
    // Behind the first word it wraps to the last whole-word match.
    assert!(d.find(
        "two",
        FindOptions {
            whole_word: true,
            ..opts()
        },
        false
    ));
    assert_eq!(d.selection_start(), pos(1, 0));
}

// ---------------------------------------------------------------------------------------------
// Multibyte and grapheme clusters (UITextGraphemeTests); `units` is UTF-8 bytes
// ---------------------------------------------------------------------------------------------

const CLUSTERS: [(&str, usize); 5] = [
    ("🙂", 4),
    ("👍🏽", 8),
    ("👨\u{200d}👩\u{200d}👧", 18),
    ("🇬🇧", 8),
    ("e\u{301}", 3),
];

#[test]
fn left_right_and_shift_stop_only_at_cluster_boundaries() {
    for (cluster, units) in CLUSTERS {
        let mut d = TextDocument::from_text(&format!("a{cluster} z"));
        d.move_to(pos(0, 1), false);
        d.move_horizontally(1, true);
        assert_eq!(d.selected_text(), cluster);
        assert_eq!(d.caret(), pos(0, 1 + units), "{cluster:?}");
        assert_eq!(d.grapheme_column(d.caret()), 2, "{cluster:?}");

        d.move_horizontally(-1, true);
        assert!(!d.has_selection());
        assert_eq!(d.caret(), pos(0, 1));

        // A position inside the cluster snaps back to its start.
        d.move_to(pos(0, units), false);
        assert_eq!(d.caret(), pos(0, 1), "{cluster:?}");
        d.move_horizontally(1, false);
        d.move_horizontally(-1, false);
        assert_eq!(d.caret(), pos(0, 1));
    }
}

#[test]
fn delete_and_backspace_remove_whole_clusters_and_undo_restores_them() {
    for (cluster, units) in CLUSTERS {
        let original = format!("a{cluster}z");
        let mut d = TextDocument::from_text(&original);
        d.move_to(pos(0, 1), false);
        d.delete();
        assert_eq!(d.text(), "az", "{cluster:?}");
        assert_eq!(d.caret(), pos(0, 1));
        d.undo();
        assert_eq!(d.text(), original);

        d.move_to(pos(0, 1 + units), false);
        d.backspace();
        assert_eq!(d.text(), "az", "{cluster:?}");
        assert_eq!(d.caret(), pos(0, 1));
        d.undo();
        assert_eq!(d.text(), original);
        assert_eq!(d.caret(), pos(0, 1 + units));
    }
}

#[test]
fn word_selection_expands_to_the_whole_cluster() {
    for (cluster, units) in CLUSTERS {
        let mut d = TextDocument::from_text(&format!("a {cluster} z"));
        // Inside the cluster (cluster starts at byte 2).
        d.select_word_at(pos(0, 2 + units / 2));
        assert_eq!(d.selected_text(), cluster, "{cluster:?}");
        assert_eq!(d.selection_start(), pos(0, 2));
        assert_eq!(d.selection_end(), pos(0, 2 + units));
    }
}

#[test]
fn combining_marks_are_part_of_the_word_and_adjacent_emoji_select_individually() {
    let mut d = TextDocument::from_text("cafe\u{301} 🙂👍🏽");
    d.select_word_at(pos(0, 4));
    assert_eq!(d.selected_text(), "cafe\u{301}");
    // Byte 9 is inside the 🙂 (bytes 7..11).
    d.select_word_at(pos(0, 9));
    assert_eq!(d.selected_text(), "🙂");
}

#[test]
fn joining_lines_snaps_carets_after_clusters_change() {
    // "🇬" + "🇧" are two regional indicators that become one flag when the line break goes.
    let mut d = TextDocument::from_text("🇬\n🇧z");
    d.move_to(pos(1, 0), false);
    d.backspace();
    assert_eq!(d.text(), "🇬🇧z");
    assert_eq!(d.caret(), TextPosition::default());
}

#[test]
fn an_edit_that_forms_a_cluster_around_the_caret_snaps_it_to_the_cluster_start() {
    // Port of the second half of C# `Joining_lines_and_external_edits_snap_carets_after_clusters_change`
    // through `apply_edits` (there is no `ApplyExternal`).
    let mut d = TextDocument::from_text("ez");
    d.move_to(pos(0, 1), false);
    assert!(d.apply_edits(&[TextEdit {
        start: pos(0, 1),
        end: pos(0, 1),
        text: "\u{301}".to_owned()
    }]));
    assert_eq!(d.text(), "e\u{301}z");
    let caret = d.caret();
    assert!(
        caret == pos(0, 0) || caret == pos(0, 3),
        "caret must land on a cluster edge, got {caret:?}"
    );
}

#[test]
fn vertical_moves_and_box_selections_preserve_valid_carets() {
    let mut d = TextDocument::from_text("abz\na👍🏽z");
    d.move_to(pos(0, 2), false);
    d.move_vertically(1, false);
    // Two graphemes in: 'a' (1 byte) and 👍🏽 (8 bytes).
    assert_eq!(d.caret(), pos(1, 9));
    d.select_box(corner(0, 1), corner(1, 3), 4);
    assert_eq!(d.selected_text(), "👍🏽");
    assert_eq!(d.extra_carets().len(), 1);
    d.backspace();
    assert_eq!(d.text(), "a\naz");
}

#[test]
fn a_box_takes_the_columns_that_are_seen() {
    // With tabs of four, every `=` is seen at the ninth column, and each is at another byte.
    let mut d = TextDocument::from_text("name\t= 1\ngrößen\t= 2\nx\t\t= 3\n漢字漢\t= 4");
    d.select_box(corner(0, 8), corner(3, 9), 4);
    assert_eq!(d.selected_text_of_every(), "=\n=\n=\n=");
    type_text(&mut d, ":");
    assert_eq!(d.text(), "name\t: 1\ngrößen\t: 2\nx\t\t: 3\n漢字漢\t: 4");
}

#[test]
fn a_line_that_ends_before_the_box_is_left_out_of_it() {
    let mut d = TextDocument::from_text("longer\nno\nlonger");
    d.select_box(corner(0, 4), corner(2, 9), 4);
    assert_eq!((d.caret_count(), d.caret()), (2, pos(2, 6)));
    d.backspace();
    assert_eq!(d.text(), "long\nno\nlong");
    // Where no line reaches the box, each has a caret at its end.
    d.select_box(corner(0, 9), corner(2, 9), 4);
    type_text(&mut d, ";");
    assert_eq!(d.text(), "long;\nno;\nlong;");
}

#[test]
fn a_box_grows_with_the_keys_and_keeps_its_column_over_short_lines() {
    let mut d = doc("abcdef\n\nabcdef\nabcdef", 0, 2);
    d.extend_box(0, 2, 4);
    assert_eq!(d.selected_text(), "cd");
    d.extend_box(1, 0, 4);
    d.extend_box(1, 0, 4);
    assert_eq!((d.caret_count(), d.caret()), (2, pos(2, 4)), "the empty line has none");
    d.extend_box(0, -1, 4);
    assert_eq!(d.selected_text_of_every(), "c\nc");
    d.extend_box(-2, 0, 4);
    assert_eq!((d.caret_count(), d.selected_text().as_str()), (1, "c"));
    // It goes no further than the longest line, so the way back starts at once.
    d.extend_box(0, 40, 4);
    d.extend_box(0, -1, 4);
    assert_eq!(d.selected_text(), "cde");
    // After another move the box starts anew.
    d.move_to(pos(3, 1), false);
    d.extend_box(-1, 1, 4);
    assert_eq!(d.selected_text_of_every(), "b\nb");
}

#[test]
fn byte_offsets_round_trip_through_multibyte_text() {
    let d = TextDocument::from_text("é🙂\nx");
    assert_eq!(d.byte_len(), "é🙂\nx".len());
    assert_eq!(d.offset_of(pos(0, 2)), 2);
    assert_eq!(d.offset_of(pos(1, 0)), 7);
    assert_eq!(d.position_of(7), pos(1, 0));
    assert_eq!(d.position_of(6), pos(0, 6));
    // A column in the middle of 🙂 clamps back to a char boundary.
    assert_eq!(d.clamp(pos(0, 4)), pos(0, 2));
}

// ---------------------------------------------------------------------------------------------
// Edits, folds and line endings
// ---------------------------------------------------------------------------------------------

#[test]
fn batched_text_edits_apply_together_reject_overlap_and_undo_as_one() {
    let mut d = TextDocument::from_text("let a = 1;\nlet b = 2;");
    let edits = [
        TextEdit {
            start: pos(0, 4),
            end: pos(0, 5),
            text: "alpha".to_owned(),
        },
        TextEdit {
            start: pos(1, 4),
            end: pos(1, 5),
            text: "beta".to_owned(),
        },
    ];
    assert!(d.can_apply_edits(&edits));
    assert!(d.apply_edits(&edits));
    assert_eq!(d.text(), "let alpha = 1;\nlet beta = 2;");
    d.undo();
    assert_eq!(d.text(), "let a = 1;\nlet b = 2;");

    let overlap = [
        TextEdit {
            start: pos(0, 0),
            end: pos(0, 6),
            text: "x".to_owned(),
        },
        TextEdit {
            start: pos(0, 4),
            end: pos(0, 8),
            text: "y".to_owned(),
        },
    ];
    assert!(!d.can_apply_edits(&overlap));
    assert!(!d.apply_edits(&overlap));
    assert_eq!(d.text(), "let a = 1;\nlet b = 2;");
}

#[test]
fn edit_ranges_describe_the_lines_a_consumer_has_to_redo() {
    let mut d = TextDocument::from_text("a\nb\nc\nd");
    d.clear_dirty();
    d.move_to(pos(2, 1), false);
    d.type_char('!');
    assert_eq!(d.dirty_from_line(), Some(2));
    assert_eq!(
        d.last_edit(),
        Some(EditRange {
            start_line: 2,
            old_end_line: 2,
            new_end_line: 2
        })
    );

    d.clear_dirty();
    d.move_to(pos(0, 1), false);
    d.new_line();
    let made = d.last_edit().unwrap();
    assert_eq!(made.start_line, 0);
    assert_eq!(made.new_end_line, made.old_end_line + 1);
    assert_eq!(d.dirty_from_line(), Some(0));
}

#[test]
fn folds_collapse_toggle_and_reset_with_new_text() {
    let mut d = TextDocument::from_text("fn a() {\n  x\n}\nfn b() {\n  y\n}");
    assert!(d.folds().is_empty());
    d.fold(FoldRange {
        start_line: 0,
        end_line: 2,
        collapsed: false,
    });
    d.fold(FoldRange {
        start_line: 3,
        end_line: 5,
        collapsed: false,
    });
    assert_eq!(d.collapsed_folds().count(), 2);

    d.unfold(0);
    assert_eq!(
        d.collapsed_folds()
            .map(|f| f.start_line)
            .collect::<Vec<_>>(),
        vec![3]
    );
    d.toggle_fold(0);
    assert_eq!(d.collapsed_folds().count(), 2);
    // Folding the same range twice stays one fold.
    d.fold(FoldRange {
        start_line: 0,
        end_line: 2,
        collapsed: false,
    });
    assert_eq!(d.folds().len(), 2);

    d.set_text("fresh".to_owned());
    assert!(d.folds().is_empty());
}

#[test]
fn line_endings_are_normalised_and_written_back_as_they_came() {
    let mut d = TextDocument::from_text("a\r\nb\rc\n");
    assert_eq!(d.text(), "a\nb\nc\n");
    assert_eq!(d.line_ending(), LineEnding::CrLf);
    d.set_line_ending(LineEnding::CrLf);
    assert_eq!(d.text_with_line_endings(), "a\r\nb\r\nc\r\n");
    assert_eq!(d.line_ending_text(), "\r\n");
    assert!(d.text_equals("a\nb\nc\n"));
    assert!(!d.text_equals("a\nb\nc"));
}

#[test]
fn a_copy_follows_the_text_and_keeps_its_own_place() {
    let text = (0..40)
        .map(|line| format!("line {line} of the text"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut real = doc(&text, 10, 4);
    let mut copy = real.clone();
    let mut at = real.version();
    let mut follow = |copy: &mut TextDocument, real: &TextDocument| {
        copy.follow(real, at);
        at = real.version();
        assert_eq!(copy.text(), real.text());
        assert!(!copy.can_undo() && !copy.can_redo());
    };

    copy.set_caret(pos(20, 8), pos(20, 5));
    copy.fold(FoldRange {
        start_line: 30,
        end_line: 33,
        collapsed: true,
    });
    type_text(&mut real, "new");
    real.new_line();
    follow(&mut copy, &real);
    assert_eq!((copy.caret(), copy.anchor()), (pos(21, 8), pos(21, 5)));
    assert_eq!(copy.folds()[0].start_line, 31);

    // On the line that is written on, what stands before the change stays and what comes after moves.
    real.move_to(pos(21, 3), false);
    type_text(&mut real, "ab");
    follow(&mut copy, &real);
    assert_eq!(copy.caret(), pos(21, 10));
    real.move_to(pos(21, 20), false);
    type_text(&mut real, "ab");
    follow(&mut copy, &real);
    assert_eq!(copy.caret(), pos(21, 10));

    for _ in 0..3 {
        real.undo();
    }
    follow(&mut copy, &real);
    real.redo();
    follow(&mut copy, &real);

    // More at once than is remembered, and a text that is another one altogether.
    for _ in 0..300 {
        real.new_line();
        real.type_char('x');
    }
    follow(&mut copy, &real);
    real.set_text("\u{1f44d}\u{1f3fd} short".to_owned());
    follow(&mut copy, &real);
    real.set_text("\u{1f44d} short".to_owned());
    follow(&mut copy, &real);
    real.set_text(String::new());
    follow(&mut copy, &real);
}

#[test]
fn a_copy_follows_whatever_is_done_to_the_text() {
    let mut seed = 7_u64;
    let mut next = move |below: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % below
    };
    let mut real = doc("a\nb\u{e4}\nccc\n\nlast one", 0, 0);
    let mut copy = real.clone();
    let mut at = real.version();
    for _ in 0..4000 {
        for _ in 0..next(4) {
            let from = pos(next(real.line_count()), next(12));
            let to = pos(next(real.line_count()), next(12));
            match next(11) {
                0 => real.new_line(),
                1 => real.backspace(),
                2 => real.undo(),
                3 => real.redo(),
                4 => real.insert("one\n\u{e4}\u{1f44d}two"),
                5 => real.select(from, to),
                6 => real.move_lines(1),
                7 => real.duplicate(),
                8 => real.add_caret(from),
                9 if real.line_count() > 30 => real.delete_lines(),
                _ => real.type_char(['a', '\u{308}', '\u{1f3fd}', '('][next(4)]),
            }
        }
        let place = pos(next(copy.line_count()), next(12));
        copy.move_to(place, false);
        copy.follow(&real, at);
        at = real.version();
        assert_eq!(copy.text(), real.text());
        let caret = copy.caret();
        assert_eq!(copy.clamp(caret), caret);
    }
}

#[test]
fn views_of_the_same_text_change_places() {
    let mut a = doc("one\ntwo\nthree", 0, 1);
    let mut b = a.clone();
    b.set_caret(pos(2, 4), pos(1, 0));
    a.swap_view(&mut b);
    assert_eq!((a.caret(), a.anchor()), (pos(2, 4), pos(1, 0)));
    assert_eq!(b.caret(), pos(0, 1));
}

/// What a text says about its change from `old`, at version `since`: the lines outside of the range are as they were,
/// and a place that is followed line by line ends up at the same text.
fn assert_told(d: &TextDocument, old: &[String], since: u64, what: &str) {
    let new = d.lines();
    let all = d.lines_changed_since(since, old.len());
    let last = d.recent_edit().filter(|_| d.version() == since + 1);
    assert!(all.is_some() || d.version() == since, "{what}: nothing is said");
    for edit in all.into_iter().chain(last).filter(|_| d.version() != since) {
        let EditRange { start_line, old_end_line, new_end_line } = edit;
        assert!(start_line <= old_end_line && start_line <= new_end_line, "{what}: {edit:?}");
        assert!(old_end_line < old.len() && new_end_line < new.len(), "{what}: {edit:?}");
        assert_eq!(old[..start_line], new[..start_line], "{what}: {edit:?} above");
        assert_eq!(old[old_end_line + 1..], new[new_end_line + 1..], "{what}: {edit:?} below");
        for line in (0..start_line).chain(old_end_line + 1..old.len()) {
            let mut place = line;
            for (after, by) in d.line_changes_since(since).expect("a short history") {
                if place > after {
                    place = place.saturating_add_signed(by).max(after);
                }
            }
            assert_eq!(new.get(place), Some(&old[line]), "{what}: line {line} is followed to {place}");
        }
    }
}

/// Lines that were copied whole told the editor of one line too few, so every line below them kept the colours of
/// its neighbour.
#[test]
fn every_command_tells_which_lines_it_changed() {
    type Command = (&'static str, fn(&mut TextDocument));
    let commands: [Command; 29] = [
        ("duplicate", |d| d.duplicate()),
        ("copy down", |d| d.copy_lines_dir(1)),
        ("copy up", |d| d.copy_lines_dir(-1)),
        ("move down", |d| d.move_lines(1)),
        ("move up", |d| d.move_lines(-1)),
        ("delete lines", |d| d.delete_lines()),
        ("join", |d| d.join_lines()),
        ("new line", |d| d.new_line()),
        ("line above", |d| d.new_line_above()),
        ("line below", |d| d.new_line_below()),
        ("open line", |d| d.open_line()),
        ("comment", |d| d.toggle_comment()),
        ("block comment", |d| d.toggle_block_comment()),
        ("indent", |d| d.indent_lines()),
        ("indent whole", |d| d.indent_whole_lines()),
        ("outdent", |d| d.outdent()),
        ("transpose", |d| d.transpose()),
        ("kill", |d| {
            d.kill_to_line_end();
        }),
        ("delete to the start", |d| d.delete_to_line_edge(false)),
        ("backspace", |d| d.backspace()),
        ("delete", |d| d.delete()),
        ("delete word", |d| d.delete_word(1)),
        ("insert", |d| d.insert("x\ny\n")),
        ("type", |d| d.type_char('(')),
        ("sort", |d| {
            d.sort_lines(false);
        }),
        ("double lines", |d| {
            d.remove_double_lines();
        }),
        ("reverse", |d| {
            d.reverse_lines();
        }),
        ("trim", |d| {
            d.trim_line_ends();
        }),
        ("copy and move", |d| {
            d.copy_lines_dir(1);
            d.move_lines(1);
        }),
    ];
    let text = "fn a() {\n    one(1);  \n    two(2);\n    two(2);\n}\n\nlast";
    let selections = [
        (pos(0, 0), pos(0, 0)),
        (pos(1, 6), pos(1, 6)),
        (pos(3, 11), pos(3, 11)),
        (pos(6, 4), pos(6, 4)),
        (pos(1, 4), pos(1, 7)),
        (pos(1, 0), pos(3, 0)),
        (pos(3, 3), pos(1, 2)),
        (pos(4, 1), pos(6, 4)),
        (pos(0, 0), pos(6, 4)),
    ];
    for (name, command) in commands {
        for (caret, anchor) in selections {
            for more in [false, true] {
                let what = format!("{name} at {caret:?} {anchor:?} {more}");
                let mut d = doc(text, 0, 0);
                d.set_caret(caret, anchor);
                if more {
                    d.add_caret(pos(5, 0));
                }
                d.clear_dirty();
                let first = d.lines().to_vec();
                for step in ["", ", undone", ", done again"] {
                    let (old, since) = (d.lines().to_vec(), d.version());
                    match step {
                        "" => command(&mut d),
                        ", undone" => d.undo(),
                        _ => d.redo(),
                    }
                    assert_told(&d, &old, since, &format!("{what}{step}"));
                    if d.dirty_from_line().is_some() {
                        let edit = d.last_edit().expect("an edit");
                        let (old, new) = (&first, d.lines());
                        assert_eq!(old[..edit.start_line], new[..edit.start_line], "{what}{step}, all of it above");
                        assert_eq!(old[edit.old_end_line + 1..], new[edit.new_end_line + 1..], "{what}{step}, all of it below");
                    }
                }
            }
        }
    }
}

#[test]
fn a_command_that_changes_nothing_at_any_caret_is_no_step_of_undo() {
    let mut d = doc("one\ntwo\nthree", 0, 3);
    d.type_char('!');
    d.undo();
    d.set_caret(pos(0, 0), pos(0, 0));
    d.add_caret(pos(1, 0));
    let version = d.version();
    d.outdent();
    assert_eq!((d.version(), d.extra_carets().len()), (version, 1));
    // What was undone before can still be done again.
    d.redo();
    assert_eq!(d.text(), "one!\ntwo\nthree");
    d.undo();
    assert_eq!(d.text(), "one\ntwo\nthree");
}

#[test]
fn a_closed_fold_below_a_copied_line_stays_around_its_lines() {
    let mut d = doc("a\nb\nfn c() {\n    d\n}\ne", 1, 0);
    let fold = |start_line| FoldRange { start_line, end_line: start_line + 2, collapsed: true };
    d.fold(fold(2));
    d.copy_lines_dir(1);
    assert_eq!(d.folds(), [fold(3)]);
    d.undo();
    assert_eq!(d.folds(), [fold(2)]);
    d.redo();
    assert_eq!(d.folds(), [fold(3)]);
}
