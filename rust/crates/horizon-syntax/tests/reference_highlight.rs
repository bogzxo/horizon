//! Reference behaviour tests for `horizon-syntax`, ported from the C# highlighter suites.
//!
//! C# sources (under `horizon/Horizon.Tests/`):
//! - `UI/ColouringAgainTests.cs` (`ReadAgain` has to come out as a whole `Read`)
//! - `UI/Pass4DocumentAndScriptingTests.cs` (`ReadAgain` clamping, untouched lines kept by reference)
//! - `UI/HidlHighlighterTests.cs` (HIDL tokens, brackets, text markup, directives, swatches, art, depth)
//! - `UI/TomlGrammarTests.cs`, `UI/DGrammarTests.cs` (the engine's own grammars)
//! - `UI/TextMateHighlighterTests.cs`, `UI/CodeLanguagesFilesTests.cs` (language lookup)
//! - `Scripting/SemanticTokensTests.cs` (semantic overlay on a grammar's spans)
//!
//! Positions are UTF-8 byte offsets here (UTF-16 in C#); every fixture below is ASCII so the numbers match.
//!
//! HIDL is coloured by `hidl_lex` (the port of C# `HidlHighlighter`), so the tests that tell a name being declared from
//! one being used, the kind after `compositor.` and templates with code in them assert the C# expectation. No
//! `CodeLineStart` type exists: depth is `LineState::bracket_depth`.

use std::sync::Arc;

use horizon_syntax::{
    HidlArt, HidlArtKind, Highlighter, Language, LanguageRegistry, LineState, PLAIN_TEXT,
    RuleStackState, SemanticOverlay, SyntaxKind, SyntaxSpan, TextEdit, TextMateHighlighter,
    extract_hidl_art, extract_hidl_swatches, extract_shader_swatches, without_backup_suffix,
};

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

/// C# `KindAt`: the kind of the span covering a column, `Name` when none does.
fn kind_at(spans: &[Vec<SyntaxSpan>], line: usize, column: usize) -> SyntaxKind {
    spans[line]
        .iter()
        .find(|s| s.start <= column && column < s.start + s.length)
        .map_or(SyntaxKind::Name, |s| s.kind)
}

fn kind_in(spans: &[SyntaxSpan], column: usize) -> SyntaxKind {
    spans
        .iter()
        .find(|s| s.start <= column && column < s.start + s.length)
        .map_or(SyntaxKind::Name, |s| s.kind)
}

fn hidl() -> Highlighter {
    Highlighter::new(Language::Hidl)
}

/// C# `Colours`: what every character of every line is coloured as. How a line is cut into spans doesn't show.
fn colours(spans: &[Vec<SyntaxSpan>], lines: &[String]) -> Vec<Vec<SyntaxKind>> {
    lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            let mut kinds = vec![SyntaxKind::Name; line.len()];
            for span in &spans[i] {
                for slot in kinds
                    .iter_mut()
                    .take(span.start + span.length)
                    .skip(span.start)
                {
                    *slot = span.kind;
                }
            }
            kinds
        })
        .collect()
}

fn depths(states: &[LineState], lines: usize) -> Vec<i32> {
    states.iter().take(lines).map(|s| s.bracket_depth).collect()
}

/// The line range an edit touched, the way the document reports it: common prefix and suffix of the lines.
fn edit_between(before: &[String], after: &[String]) -> TextEdit {
    let mut prefix = 0;
    while prefix < before.len() && prefix < after.len() && before[prefix] == after[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < before.len() - prefix.min(before.len())
        && suffix < after.len() - prefix.min(after.len())
        && before[before.len() - 1 - suffix] == after[after.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let start = prefix.min(after.len().saturating_sub(1));
    TextEdit {
        start_line: start,
        old_end_line: (before.len().saturating_sub(1 + suffix)).max(start),
        new_end_line: (after.len().saturating_sub(1 + suffix)).max(start),
    }
}

/// C# `SameAsWhole`: re-colour after `edit` and compare with a whole colouring of the edited text.
fn same_as_whole(highlighter: &Highlighter, text: &str, edit: impl FnOnce(&mut Vec<String>)) {
    let before: Vec<String> = text
        .replace("\r\n", "\n")
        .split('\n')
        .map(str::to_owned)
        .collect();
    let last = highlighter.highlight_lines(&before);

    let mut after = before.clone();
    edit(&mut after);
    let again =
        highlighter.highlight_lines_incremental(&after, &last, edit_between(&before, &after));
    let whole = highlighter.highlight_lines(&after);

    assert_eq!(again.lines.len(), whole.lines.len(), "line count");
    assert_eq!(
        colours(&whole.lines, &after),
        colours(&again.lines, &after),
        "colours"
    );
    assert_eq!(
        depths(&whole.states, after.len()),
        depths(&again.states, after.len()),
        "depth at the start of every line"
    );
    assert_eq!(whole.states.len(), again.states.len());
}

const CSHARP: &str = "using System;

namespace Big;

public sealed class Thing
{
    private readonly int[] numbers = [1, 2, 3];

    /// <summary>Adds up what it has.</summary>
    public int Sum(int times)
    {
        int total = 0;
        for (int i = 0; i < times; i++)
        {
            foreach (int number in numbers)
                total += number * i;
        }

        string said = \"a text { with brackets }\";
        return total; // the end of it
    }
}";

const HIDL: &str = "// a layout
let things = {
    thing_1: { name: \"thing 1\", size: 3, tags: [\"a\", \"b\"] },
    thing_2: { name: \"thing 2\", size: 4, tags: [\"c\"] },
};

func add(a, b) {
    let total = a + b;
    print(total);
    return total;
}

let colour = vec4(1.0, 0.5, 0.25, 1.0);";

fn languages() -> [(Highlighter, &'static str); 2] {
    [
        (Highlighter::for_extension(".cs").unwrap(), CSHARP),
        (Highlighter::for_extension(".hor").unwrap(), HIDL),
    ]
}

// ---------------------------------------------------------------------------------------------
// Colouring again after an edit (ColouringAgainTests)
// ---------------------------------------------------------------------------------------------

#[test]
fn a_line_typed_into() {
    for (highlighter, text) in languages() {
        same_as_whole(&highlighter, text, |lines| lines[7].push_str(" let x = 1"));
    }
}

#[test]
fn lines_added_and_taken_out() {
    for (highlighter, text) in languages() {
        same_as_whole(&highlighter, text, |lines| {
            lines.insert(3, "int added = 4;".to_owned());
            lines.insert(3, String::new());
        });
        same_as_whole(&highlighter, text, |lines| {
            lines.drain(2..5);
        });
        same_as_whole(&highlighter, text, |lines| {
            lines.push("let more = 5;".to_owned())
        });
        same_as_whole(&highlighter, text, |lines| {
            lines.pop();
        });
        same_as_whole(&highlighter, text, |lines| {
            lines.insert(0, "// first".to_owned())
        });
    }
}

#[test]
fn a_comment_opened_runs_on_and_closed_again_stops() {
    for (highlighter, text) in languages() {
        same_as_whole(&highlighter, text, |lines| lines[4].push_str(" /* open"));
        same_as_whole(&highlighter, text, |lines| {
            lines[4].push_str(" /* open");
            lines[6].push_str(" closed */");
        });
        same_as_whole(&highlighter, text, |lines| {
            lines[5].push_str(" \"a text not ended")
        });
    }
}

#[test]
fn a_bracket_changes_the_depth_of_everything_after() {
    for (highlighter, text) in languages() {
        same_as_whole(&highlighter, text, |lines| lines[6].push_str(" {"));
        same_as_whole(&highlighter, text, |lines| lines[6].push_str(" ( ["));
    }
}

#[test]
fn nothing_changed_and_everything_changed() {
    for (highlighter, text) in languages() {
        same_as_whole(&highlighter, text, |_| {});
        same_as_whole(&highlighter, text, |lines| {
            *lines = vec![
                "something else entirely".to_owned(),
                "and more {".to_owned(),
            ];
        });
        same_as_whole(&highlighter, text, |lines| *lines = vec![String::new()]);
    }
}

#[test]
fn a_name_made_a_parameter_further_up_is_coloured_as_one_further_down() {
    // HIDL's names take their kind from what's round them, which reaches over lines the grammar left as they were
    same_as_whole(&hidl(), HIDL, |lines| {
        lines[6] = "func add(a, b, print) {".to_owned()
    });
}

// ---------------------------------------------------------------------------------------------
// Rapid edits and untouched lines kept (Pass4DocumentAndScriptingTests)
// ---------------------------------------------------------------------------------------------

#[test]
fn incremental_reads_clamp_line_indices_on_rapid_deletions() {
    let highlighter = Highlighter::for_extension(".cs").unwrap();
    let before: Vec<String> = [
        "using System;",
        "namespace Sample;",
        "public sealed class Demo",
        "{",
        "    public int A => 1;",
        "    public int B => 2;",
        "    public int C => 3;",
        "    public int D => 4;",
        "    public int E => 5;",
        "}",
    ]
    .map(str::to_owned)
    .to_vec();
    let last = highlighter.highlight_lines(&before);

    // Rapid tail deletion: 10 lines -> 3 lines
    let tail: Vec<String> = before[..3].to_vec();
    let again = highlighter.highlight_lines_incremental(&tail, &last, edit_between(&before, &tail));
    assert_eq!(again.lines.len(), 3);
    assert_eq!(again.states.len(), 4);
    assert_eq!(again.lines[0], last.lines[0]);
    assert_eq!(again.lines[2], last.lines[2]);

    // Middle deletion
    let middle = vec![before[0].clone(), before[9].clone()];
    let again =
        highlighter.highlight_lines_incremental(&middle, &last, edit_between(&before, &middle));
    assert_eq!(again.lines.len(), 2);

    // A stale edit range beyond the new text must be clamped, not index out of bounds
    let stale = TextEdit {
        start_line: 50,
        old_end_line: 60,
        new_end_line: 70,
    };
    let again = highlighter.highlight_lines_incremental(&middle, &last, stale);
    assert_eq!(again.lines.len(), 2);

    // Down to nothing: one empty line
    let empty: Vec<String> = Vec::new();
    let again = highlighter.highlight_lines_incremental(
        &empty,
        &last,
        TextEdit {
            start_line: 0,
            old_end_line: 9,
            new_end_line: 0,
        },
    );
    assert_eq!(again.lines.len(), 1);
}

#[test]
fn hidl_incremental_preserves_untouched_lines_and_matches_the_whole_read() {
    let highlighter = hidl();
    let before: Vec<String> = [
        "#define layout",
        "let theme = { color: vec(0.2, 0.4, 0.8, 1.0) };",
        "let btn = compositor.button({ icon: \"save\", text: \"$(play) Run\" });",
        "func first(a, b) {",
        "    let sum = a + b;",
        "    return sum;",
        "}",
        "func middle(x) {",
        "    let value = x + 1;",
        "    return value;",
        "}",
        "let footer = compositor.label({ color: vec(0.9, 0.1, 0.1, 1.0), text: \"[icon:pad_a]\" });",
    ]
    .map(str::to_owned)
    .to_vec();
    let last = highlighter.highlight_shared_lines(&before);

    // A localized edit inside middle(): the prefix and suffix lines keep the exact same span slices.
    let mut after = before.clone();
    after[8] = "    let value = x + 42; let tint = vec(0.1, 0.8, 0.2, 1.0);".to_owned();
    let again =
        highlighter.highlight_shared_incremental(&after, &last, edit_between(&before, &after));
    let whole = highlighter.highlight_lines(&after);

    assert!(Arc::ptr_eq(&last.lines[0], &again.lines[0]));
    assert!(Arc::ptr_eq(&last.lines[1], &again.lines[1]));
    assert!(Arc::ptr_eq(&last.lines[2], &again.lines[2]));
    assert!(Arc::ptr_eq(
        last.lines.last().unwrap(),
        again.lines.last().unwrap()
    ));

    // Full parity with a whole read on spans and depth
    assert_eq!(again.lines.len(), whole.lines.len());
    for i in 0..whole.lines.len() {
        assert_eq!(
            whole.lines[i].as_slice(),
            again.lines[i].as_ref(),
            "line {i}"
        );
        assert_eq!(
            whole.states[i].bracket_depth, again.states[i].bracket_depth,
            "depth of line {i}"
        );
    }

    // Swatches and art are read from the text itself, so an edit changes them the way a whole read would.
    let joined_before = before.join("\n");
    let joined_after = after.join("\n");
    // Two colours are written before the edit, the `color:` of the theme and of the footer; the edit adds `tint`
    // (C# `ExtractSwatches` rules: a vec given to a colour name, or any vec of three or four parts in 0..1).
    assert_eq!(extract_hidl_swatches(&joined_before).len(), 2);
    assert_eq!(extract_hidl_swatches(&joined_after).len(), 3);
    // The art is `"save"` given to `icon`, `$(play)` and `[icon:pad_a]`, and the edit does not touch it.
    assert_eq!(extract_hidl_art(&joined_before).len(), 3);
    assert_eq!(
        extract_hidl_art(&joined_before),
        extract_hidl_art(&joined_after)
    );

    // Rapid tail deletion
    let shrunk: Vec<String> = before[..3].to_vec();
    let again =
        highlighter.highlight_shared_incremental(&shrunk, &last, edit_between(&before, &shrunk));
    assert_eq!(again.lines.len(), 3);
    assert!(Arc::ptr_eq(&last.lines[0], &again.lines[0]));
    // C# `Assert.Single(shrunkSwatches)` and `Assert.Equal(2, shrunkArt.Count)` for the first three lines
    assert_eq!(extract_hidl_swatches(&shrunk.join("\n")).len(), 1);
    assert_eq!(extract_hidl_art(&shrunk.join("\n")).len(), 2);
}

#[test]
fn an_edit_that_converges_stops_re_reading_and_shares_the_rest() {
    let highlighter = Highlighter::for_extension(".cs").unwrap();
    let before: Vec<String> = CSHARP.split('\n').map(str::to_owned).collect();
    let last = highlighter.highlight_shared_lines(&before);
    let mut after = before.clone();
    after[11].push_str(" // note");
    let again =
        highlighter.highlight_shared_incremental(&after, &last, edit_between(&before, &after));
    for i in 12..before.len() {
        assert!(
            Arc::ptr_eq(&last.lines[i], &again.lines[i]),
            "line {i} should be shared"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// HIDL tokens (HidlHighlighterTests)
// ---------------------------------------------------------------------------------------------

#[test]
fn a_name_being_made_is_told_from_one_being_used() {
    let spans = hidl().highlight("let speed = 3;\nprint(speed);").lines;
    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 0, 4), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 0, 12), SyntaxKind::Number);
    assert_eq!(kind_at(&spans, 1, 0), SyntaxKind::Builtin);
    assert_eq!(kind_at(&spans, 1, 6), SyntaxKind::Name);
}

#[test]
fn a_functions_parameters_are_declarations_and_its_body_is_not() {
    let spans = hidl().highlight("func add(a, b) { return a + b; }").lines;
    assert_eq!(kind_at(&spans, 0, 5), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 0, 9), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 0, 12), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 0, 17), SyntaxKind::Control);
    assert_eq!(kind_at(&spans, 0, 24), SyntaxKind::Name);
    assert_eq!(kind_at(&spans, 0, 26), SyntaxKind::Operator);
}

#[test]
fn an_arrows_parameters_and_the_names_a_let_takes_apart_are_declarations() {
    let code = "let f = (a, b = 2) => a + b;\nlet g = x => x;\nlet { left, right } = sides;";
    let spans = hidl().highlight(code).lines;
    assert_eq!(kind_at(&spans, 0, 9), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 0, 12), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 0, 16), SyntaxKind::Number);
    assert_eq!(kind_at(&spans, 0, 19), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 0, 22), SyntaxKind::Name);
    assert_eq!(kind_at(&spans, 1, 8), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 1, 10), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 1, 13), SyntaxKind::Name);
    assert_eq!(kind_at(&spans, 2, 6), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 2, 12), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 2, 22), SyntaxKind::Name);
}

#[test]
fn a_default_is_a_use_and_the_names_after_it_are_still_parameters() {
    let code = "func box(at, size = vec(at, 2), colour) { }\nfor (key, value in things) { }\nfor (let item in list) { }";
    let spans = hidl().highlight(code).lines;
    assert_eq!(kind_at(&spans, 0, 9), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 0, 13), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 0, 24), SyntaxKind::Name);
    assert_eq!(kind_at(&spans, 0, 32), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 1, 5), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 1, 10), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 1, 19), SyntaxKind::Name);
    assert_eq!(kind_at(&spans, 2, 9), SyntaxKind::Declaration);
}

#[test]
fn the_kind_after_compositor_is_a_type_and_constants_are_constants() {
    let spans = hidl()
        .highlight("let b = compositor.button({ visible: true, tooltip: null });")
        .lines;
    assert_eq!(kind_at(&spans, 0, 8), SyntaxKind::Builtin);
    assert_eq!(kind_at(&spans, 0, 19), SyntaxKind::Type);
    assert_eq!(kind_at(&spans, 0, 28), SyntaxKind::Property);
    assert_eq!(kind_at(&spans, 0, 37), SyntaxKind::Constant);
    assert_eq!(kind_at(&spans, 0, 52), SyntaxKind::Constant);
}

#[test]
fn brackets_go_round_six_colours_by_how_deep_they_are() {
    let spans = hidl().highlight("f({ a: [(1)] })").lines;
    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Call);
    assert_eq!(kind_at(&spans, 0, 1), SyntaxKind::Bracket1);
    assert_eq!(kind_at(&spans, 0, 2), SyntaxKind::Bracket2);
    assert_eq!(kind_at(&spans, 0, 7), SyntaxKind::Bracket3);
    assert_eq!(kind_at(&spans, 0, 8), SyntaxKind::Bracket4);
    assert_eq!(kind_at(&spans, 0, 10), SyntaxKind::Bracket4);
    assert_eq!(kind_at(&spans, 0, 14), SyntaxKind::Bracket1);
}

#[test]
fn a_text_has_its_key_its_markup_and_its_escapes_picked_out() {
    let code = "let a = \"@main_menu.quit\";\nlet b = \"[b]bold[/b] $(save) line\\n\";";
    let spans = hidl().highlight(code).lines;
    assert_eq!(kind_at(&spans, 0, 8), SyntaxKind::Reference);
    assert_eq!(kind_at(&spans, 0, 10), SyntaxKind::Reference);
    assert_eq!(kind_at(&spans, 1, 8), SyntaxKind::Text);
    assert_eq!(kind_at(&spans, 1, 9), SyntaxKind::Markup);
    assert_eq!(kind_at(&spans, 1, 12), SyntaxKind::Text);
    assert_eq!(kind_at(&spans, 1, 22), SyntaxKind::Markup);
    assert_eq!(kind_at(&spans, 1, 34), SyntaxKind::Escape);
    assert_eq!(kind_at(&spans, 1, 35), SyntaxKind::Text);
    assert_eq!(kind_at(&spans, 1, 36), SyntaxKind::Punctuation);
}

#[test]
fn brackets_inside_a_text_are_markup_and_not_brackets() {
    let spans = hidl().highlight("let a = \"[icon:pad_a] (hi) [b]\";").lines;
    for span in spans[0].iter().filter(|s| s.start > 8 && s.start < 30) {
        assert!(
            matches!(span.kind, SyntaxKind::Markup | SyntaxKind::Text),
            "{span:?}"
        );
    }
}

#[test]
fn a_directive_is_its_word_and_the_name_it_defines() {
    let spans = hidl()
        .highlight("#define layout\n#if defined(layout) && !debug\n#endif")
        .lines;
    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Directive);
    assert_eq!(kind_at(&spans, 0, 8), SyntaxKind::Constant);
    assert_eq!(kind_at(&spans, 1, 0), SyntaxKind::Directive);
    assert_eq!(kind_at(&spans, 1, 12), SyntaxKind::Constant);
    assert_eq!(kind_at(&spans, 2, 1), SyntaxKind::Directive);
}

#[test]
fn a_template_is_a_text_with_code_inside_of_it() {
    let spans = hidl()
        .highlight("let t = `{count} left, {names.first ?? \"nobody\"}`;")
        .lines;
    assert_eq!(kind_at(&spans, 0, 8), SyntaxKind::Text);
    assert_eq!(kind_at(&spans, 0, 10), SyntaxKind::Name);
    assert_eq!(kind_at(&spans, 0, 18), SyntaxKind::Text);
    assert_eq!(kind_at(&spans, 0, 30), SyntaxKind::Property);
    assert_eq!(kind_at(&spans, 0, 36), SyntaxKind::Operator);
    assert_eq!(kind_at(&spans, 0, 40), SyntaxKind::Text);
}

#[test]
fn the_newer_operators_are_operators() {
    let spans = hidl()
        .highlight("let a = b ?? c?.d; a += 1; let e = { ...a };")
        .lines;
    assert_eq!(kind_at(&spans, 0, 10), SyntaxKind::Operator);
    assert_eq!(kind_at(&spans, 0, 14), SyntaxKind::Operator);
    assert_eq!(kind_at(&spans, 0, 16), SyntaxKind::Property);
    assert_eq!(kind_at(&spans, 0, 21), SyntaxKind::Operator);
    assert_eq!(kind_at(&spans, 0, 37), SyntaxKind::Operator);
    assert_eq!(kind_at(&spans, 0, 17), SyntaxKind::Punctuation);
}

#[test]
fn a_colour_written_in_the_code_has_a_swatch_and_another_vec_has_none() {
    let code =
        "let p = { color: vec(1, 0.5, 0, 0.8), pos: vec(10, 20), text_color: vec(0.2, 0.2, 0.2) };";
    let swatches = extract_hidl_swatches(code);
    assert_eq!(swatches.len(), 2);
    assert_eq!(swatches[0].color, [1.0, 0.5, 0.0, 0.8]);
    assert_eq!(swatches[0].column, 17);
    assert_eq!(swatches[0].length, "vec(1, 0.5, 0, 0.8)".len());
    assert_eq!(swatches[1].color[3], 1.0);
}

#[test]
fn any_vec_of_three_or_four_parts_between_0_and_1_is_a_colour_however_deep_it_is() {
    let code = "let theme = { syntax: { keyword: vec(0.949, 0.561, 0.710, 1) }, padding: vec(8, 8, 8, 8), half: vec(0.5, 1.5, 0.5) };\n\
                draw(vec(0.2, 0.3, 0.4), vec(0.5, 0.5));";
    let swatches = extract_hidl_swatches(code);
    assert_eq!(swatches.len(), 2);
    assert_eq!(
        (swatches[0].line, swatches[0].color),
        (0, [0.949, 0.561, 0.710, 1.0])
    );
    assert_eq!((swatches[1].line, swatches[1].column), (1, 5));
}

#[test]
fn a_vec_given_to_a_colour_preserves_hdr_rgb_and_clamps_negatives_and_alpha() {
    let swatches = extract_hidl_swatches(
        "let p = { tint: vec(2, 0.5, -1), emissive: vec(2.0, 0.8, 0.2, 1.0) };",
    );
    assert_eq!(swatches.len(), 2);
    assert_eq!(swatches[0].color, [2.0, 0.5, 0.0, 1.0]);
    assert_eq!(swatches[1].color, [2.0, 0.8, 0.2, 1.0]);
}

#[test]
fn unnamed_four_part_hdr_vec_with_unit_alpha_is_swatched_while_shader_float3_and_float4_are_extracted()
 {
    let swatches = extract_hidl_swatches("emit(vec(2.0, 0.8, 0.2, 1.0));");
    assert_eq!(swatches.len(), 1);
    assert_eq!(swatches[0].color, [2.0, 0.8, 0.2, 1.0]);

    let slang = "// float3(9.0, 9.0, 9.0) inside comment is ignored\n\
                 static const float3 HDR_GLOW = float3(2.4, 0.8, 0.2);\n\
                 static const float4 TINT = float4(0.25, 0.5, 1.0, 0.9);\n\
                 static const float4 POS = float4(10.0, 20.0, 30.0, 40.0);";
    let shader = extract_shader_swatches(slang);
    assert_eq!(shader.len(), 2);
    assert_eq!((shader[0].line, shader[0].color), (1, [2.4, 0.8, 0.2, 1.0]));
    assert_eq!(
        (shader[1].line, shader[1].color),
        (2, [0.25, 0.5, 1.0, 0.9])
    );
}

#[test]
fn art_named_in_the_code_is_found_on_its_line_and_other_texts_are_not() {
    let code = "let a = { text: \"$(play) go [icon:pad_a]\", icon: \"save\",\n\
                \x20   sprite: \"button\", file: \"art/hero.aseprite\", logo: \"logo.PNG\", title: \"hello [b]there[/b]\" };";
    let art = |line, column, length, kind, name: &str| HidlArt {
        line,
        column,
        length,
        kind,
        name: name.to_owned(),
        set: None,
    };
    assert_eq!(
        extract_hidl_art(code),
        vec![
            art(0, 17, 7, HidlArtKind::Symbol, "play"),
            art(0, 28, 12, HidlArtKind::Icon, "pad_a"),
            art(0, 50, 4, HidlArtKind::Symbol, "save"),
            art(1, 13, 6, HidlArtKind::Sprite, "button"),
            art(1, 29, 17, HidlArtKind::Picture, "art/hero.aseprite"),
            art(1, 56, 8, HidlArtKind::Picture, "logo.PNG"),
        ]
    );
}

#[test]
fn an_icon_after_a_set_of_icons_is_one_of_that_set() {
    let art = extract_hidl_art("let a = \"[icon:pad_a] or [icons:playstation][icon:pad_a]\";");
    assert_eq!(art.len(), 2);
    assert_eq!(art[0].set, None);
    assert_eq!(
        (art[1].name.as_str(), art[1].set.as_deref()),
        ("pad_a", Some("playstation"))
    );
}

#[test]
fn every_line_knows_how_deep_it_starts_and_a_comment_that_runs_into_it() {
    let code = "let a = {\n    b: [1,\n        2] /* over\n two */\n};";
    let whole = hidl().highlight(code);
    assert_eq!(depths(&whole.states, 5), vec![0, 1, 2, 1, 1]);
    assert_eq!(kind_at(&whole.lines, 3, 1), SyntaxKind::Comment);

    // The line inside the comment coloured on its own from where it starts is still a comment: the state says so
    let alone = hidl().highlight_line(" two */", &whole.states[3]);
    assert_eq!(alone.spans.len(), 1);
    assert_eq!(alone.spans[0].kind, SyntaxKind::Comment);
}

#[test]
fn a_line_on_its_own_comes_out_as_it_does_in_the_whole() {
    let code = "let a = {\n    b: [1, 2]\n};";
    let whole = hidl().highlight(code);
    let alone = hidl().highlight_line("    b: [1, 2]", &whole.states[1]);
    assert_eq!(whole.lines[1], alone.spans);
    assert_eq!(kind_in(&alone.spans, 7), SyntaxKind::Bracket2);
}

// ---------------------------------------------------------------------------------------------
// The engine's own grammars (TomlGrammarTests, DGrammarTests)
// ---------------------------------------------------------------------------------------------

fn read_with_grammar(
    registry: &LanguageRegistry,
    path: &str,
    code: &str,
) -> (TextMateHighlighter, Vec<Vec<SyntaxSpan>>) {
    let mut highlighter = registry
        .textmate_for_file(path, None)
        .unwrap_or_else(|| panic!("no TextMate grammar for {path}"));
    let spans = highlighter.read(code).iter().map(|s| s.to_vec()).collect();
    // None of the fixtures may run a line out of its step budget
    assert!(
        highlighter.truncated_lines().is_empty(),
        "{path}: lines {:?} were cut short",
        highlighter.truncated_lines()
    );
    (highlighter, spans)
}

#[test]
fn toml_files_are_known_by_their_extension_and_their_id() {
    let registry = LanguageRegistry::new();
    assert_eq!(registry.detect("Cargo.toml", None), Some(Language::Toml));
    let highlighter = registry
        .textmate_for_file("Cargo.toml", None)
        .expect("toml grammar");
    assert_eq!(highlighter.scope_name(), "source.toml");
    assert_eq!(Language::Toml.name(), "TOML");
    assert_eq!(Language::from_language_id("toml"), Some(Language::Toml));
    assert_eq!(Language::Toml.id(), "toml");
}

#[test]
fn toml_is_coloured() {
    let code = "# a comment\n\
                [package]\n\
                name = \"demo\" # after\n\
                \"quoted key\".part = 1979-05-27\n\
                text = \"\"\"\n\
                still the text\n\
                \"\"\"\n\
                list = [1, 2.5e3, true]\n";
    let (_, spans) = read_with_grammar(&LanguageRegistry::new(), "demo.toml", code);

    assert_eq!(kind_at(&spans, 0, 4), SyntaxKind::Comment);
    assert_eq!(kind_at(&spans, 1, 3), SyntaxKind::Type);
    assert_eq!(kind_at(&spans, 2, 0), SyntaxKind::Property);
    assert_eq!(kind_at(&spans, 2, 8), SyntaxKind::Text);
    assert_eq!(kind_at(&spans, 2, 16), SyntaxKind::Comment);
    assert_eq!(kind_at(&spans, 3, 3), SyntaxKind::Property);
    assert_eq!(kind_at(&spans, 3, 15), SyntaxKind::Property);
    assert_eq!(kind_at(&spans, 3, 23), SyntaxKind::Constant);

    // The string over three lines is a string all the way down
    assert_eq!(kind_at(&spans, 5, 2), SyntaxKind::Text);
    assert_eq!(kind_at(&spans, 6, 0), SyntaxKind::Text);

    assert_eq!(kind_at(&spans, 7, 8), SyntaxKind::Number);
    assert_eq!(kind_at(&spans, 7, 11), SyntaxKind::Number);
    assert_eq!(kind_at(&spans, 7, 18), SyntaxKind::Constant);
}

#[test]
fn d_files_are_known_by_both_their_extensions() {
    let registry = LanguageRegistry::new();
    assert_eq!(registry.detect("app.d", None), Some(Language::D));
    assert_eq!(registry.detect("std/stdio.di", None), Some(Language::D));
    assert_eq!(
        registry
            .textmate_for_file("app.d", None)
            .unwrap()
            .scope_name(),
        "source.d"
    );
    assert_eq!(Language::D.name(), "D");
}

#[test]
fn d_is_coloured() {
    let code = "module demo.app;\n\
                import std.stdio;\n\
                /+ nested /+ comment +/ still +/\n\
                @safe struct Point { int x = 0x1F; }\n\
                void main() {\n\
                \x20   writeln(r\"raw\\n\", 'c');\n\
                \x20   static if (true) {}\n\
                }\n";
    let (_, spans) = read_with_grammar(&LanguageRegistry::new(), "app.d", code);

    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 0, 7), SyntaxKind::Type);
    assert_eq!(kind_at(&spans, 1, 0), SyntaxKind::Keyword);

    // Still a comment after the one inside it is over, D's comments of that kind nest
    assert_eq!(kind_at(&spans, 2, 25), SyntaxKind::Comment);

    assert_eq!(kind_at(&spans, 3, 0), SyntaxKind::Property);
    assert_eq!(kind_at(&spans, 3, 6), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 3, 13), SyntaxKind::Type);
    assert_eq!(kind_at(&spans, 3, 21), SyntaxKind::Type);
    assert_eq!(kind_at(&spans, 3, 29), SyntaxKind::Number);

    assert_eq!(kind_at(&spans, 4, 0), SyntaxKind::Type);
    assert_eq!(kind_at(&spans, 4, 5), SyntaxKind::Call);

    assert_eq!(kind_at(&spans, 5, 4), SyntaxKind::Call);
    assert_eq!(kind_at(&spans, 5, 15), SyntaxKind::Text);
    assert_eq!(kind_at(&spans, 5, 23), SyntaxKind::Text);

    assert_eq!(kind_at(&spans, 6, 4), SyntaxKind::Directive);
    assert_eq!(kind_at(&spans, 6, 15), SyntaxKind::Constant);
}

#[test]
fn the_text_mate_highlighter_is_incremental_and_shares_untouched_lines() {
    let registry = LanguageRegistry::new();
    let mut highlighter = registry.textmate_for_file("a.toml", None).unwrap();
    let before = ["[a]", "x = 1", "y = \"\"\"", "text", "\"\"\"", "z = 3"];
    let first: Vec<Arc<[SyntaxSpan]>> = highlighter.read_lines(&before).to_vec();
    assert_eq!(highlighter.last_lexed_line_count(), before.len());

    // Change a line before the string; the multi-line string state converges, later lines are not re-lexed.
    let after = ["[a]", "x = 10", "y = \"\"\"", "text", "\"\"\"", "z = 3"];
    let again: Vec<Arc<[SyntaxSpan]>> = highlighter.read_incremental(&after, 2, 1).to_vec();
    assert!(Arc::ptr_eq(&first[0], &again[0]));
    assert!(highlighter.last_lexed_line_count() < before.len());
    assert!(Arc::ptr_eq(&first[5], &again[5]));

    // The same version read again does no work at all.
    let _ = highlighter.read_incremental(&after, 2, usize::MAX).to_vec();
    assert_eq!(highlighter.last_lexed_line_count(), 0);
}

// ---------------------------------------------------------------------------------------------
// Language lookup (TextMateHighlighterTests, CodeLanguagesFilesTests)
// ---------------------------------------------------------------------------------------------

#[test]
fn a_file_nothing_has_a_grammar_for_is_plain_text() {
    let registry = LanguageRegistry::new();
    assert_eq!(registry.detect("notes.txt", None), None);
    assert_eq!(registry.detect("x.nothing-at-all", None), None);
    assert_eq!(registry.detect("", None), None);
    assert_eq!(Language::from_extension(".nothing-at-all"), None);
    assert_eq!(Language::from_extension(""), None);
}

#[test]
fn the_languages_hex_opens_are_known_by_their_extension() {
    let registry = LanguageRegistry::new();
    assert_eq!(Language::Hidl.name(), "HIDL");
    assert_eq!(registry.detect("layout.hor", None), Some(Language::Hidl));
    assert_eq!(registry.detect("moves.jab", None), Some(Language::Hidl));
    assert_eq!(
        registry.detect("game.hex-workspace", None),
        Some(Language::Hidl)
    );
    assert_eq!(
        registry
            .textmate_for_file("Thing.cs", None)
            .unwrap()
            .scope_name(),
        "source.cs"
    );
    assert_eq!(
        registry
            .textmate_for_file("make.py", None)
            .unwrap()
            .scope_name(),
        "source.python"
    );
    assert_eq!(
        registry
            .textmate_for_file("data.json", None)
            .unwrap()
            .scope_name(),
        "source.json"
    );
    assert_eq!(
        registry.detect("sprites.slang", None),
        Some(Language::Slang)
    );
    assert_eq!(registry.detect("README.md", None), Some(Language::Markdown));
    // Extension matching is case-insensitive
    assert_eq!(registry.detect("A.cs", None), registry.detect("B.CS", None));
}

#[test]
fn a_backup_is_the_language_of_the_file_it_was_a_copy_of() {
    let registry = LanguageRegistry::new();
    assert_eq!(registry.detect("a.cs.orig", None), Some(Language::CSharp));
    assert_eq!(registry.detect("a.cs.bak", None), Some(Language::CSharp));
    assert_eq!(registry.detect("a.py~", None), Some(Language::Python));
    assert_eq!(
        registry.detect("x.ts.orig.bak", None),
        Some(Language::TypeScript)
    );
    assert_eq!(registry.detect("lib.rs.~1~", None), Some(Language::Rust));
    assert_eq!(registry.detect("menu.hor.orig", None), Some(Language::Hidl));
    assert_eq!(
        registry.detect("some/folder/Thing.cs.orig", None),
        Some(Language::CSharp)
    );
}

#[test]
fn suffixes_come_off_every_one_and_only_from_the_end() {
    assert_eq!(without_backup_suffix("x.ts.orig.bak"), "x.ts");
    assert_eq!(without_backup_suffix("m.go.REMOTE_1234"), "m.go");
    assert_eq!(without_backup_suffix("a.py~"), "a.py");
    assert_eq!(without_backup_suffix("lib.rs.~12~"), "lib.rs");
    assert_eq!(without_backup_suffix("notes.txt"), "notes.txt");
    assert_eq!(without_backup_suffix("orig.cs"), "orig.cs");
    assert_eq!(without_backup_suffix("dir/Foo.cs.orig"), "dir/Foo.cs");
    assert_eq!(without_backup_suffix("a.REMOTE_x"), "a.REMOTE_x");

    // Nothing but a suffix is left as it is, there'd be no name
    assert_eq!(without_backup_suffix(".bak"), ".bak");
    assert_eq!(without_backup_suffix("dir/.orig"), "dir/.orig");
    assert_eq!(without_backup_suffix("x.rej"), "x.rej");
}

#[test]
fn files_known_by_their_name_have_their_language() {
    let registry = LanguageRegistry::new();
    assert_eq!(registry.detect("Hex.csproj", None), Some(Language::Xml));
    assert_eq!(
        registry.detect("Directory.Build.props", None),
        Some(Language::Xml)
    );
    assert_eq!(registry.detect("notes.txt", None), None);
    // A suffix that's a language of its own still is when there's nothing under it
    assert_eq!(registry.detect("change.rej", None), Some(Language::Diff));
    assert_eq!(registry.detect("x.cs.rej", None), Some(Language::Diff));
    assert_eq!(registry.detect("fix.patch", None), Some(Language::Diff));
}

#[test]
fn a_shebang_says_what_a_file_with_no_extension_is() {
    let registry = LanguageRegistry::new();
    assert_eq!(
        registry.detect("build", Some("#!/usr/bin/env bash")),
        Some(Language::Shell)
    );
    assert_eq!(
        registry.detect("tool", Some("#!/usr/bin/python3")),
        Some(Language::Python)
    );
    assert_eq!(
        registry.detect("serve", Some("#!/usr/bin/env -S node --no-warnings")),
        Some(Language::JavaScript)
    );
    assert_eq!(registry.detect("tool", Some("just text")), None);
    assert_eq!(registry.detect("notes.txt", Some("#!/bin/bash")), None);
}

#[test]
fn languages_are_found_by_id_or_alias_and_say_their_id() {
    assert_eq!(Language::from_language_id("hidl"), Some(Language::Hidl));
    assert_eq!(Language::from_language_id("csharp"), Some(Language::CSharp));
    assert_eq!(Language::from_language_id("C#"), Some(Language::CSharp));
    assert_eq!(Language::from_language_id(PLAIN_TEXT), None);
    assert_eq!(Language::from_language_id("no-such-language"), None);

    assert_eq!(Language::CSharp.id(), "csharp");
    assert_eq!(Language::Python.id(), "python");
    assert_eq!(Language::Hidl.id(), "hidl");
    assert_eq!(Language::D.id(), "d");
}

#[test]
fn associations_go_over_the_extension_the_most_specific_first() {
    let mut registry = LanguageRegistry::new();
    let own = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(g, l)| ((*g).to_owned(), (*l).to_owned()))
            .collect()
    };

    registry.set_associations(own(&[("*.weird", "json")]));
    assert_eq!(registry.detect("a.weird", None), Some(Language::Json));
    assert_eq!(registry.detect("a.weird.bak", None), Some(Language::Json));

    registry.set_associations(own(&[
        ("**/strange/*", "python"),
        ("*.weird", "json"),
        ("special.weird", "csharp"),
        ("*.{odd,queer}", "rust"),
    ]));
    assert_eq!(
        registry.detect("x/special.weird", None),
        Some(Language::CSharp)
    );
    assert_eq!(
        registry.detect("x/strange/other.weird", None),
        Some(Language::Json)
    );
    assert_eq!(
        registry.detect("x/strange/other.cs", None),
        Some(Language::Python)
    );
    assert_eq!(registry.detect("a.odd", None), Some(Language::Rust));
    assert_eq!(registry.detect("a.QUEER", None), Some(Language::Rust));
    assert_eq!(registry.detect("a.cs", None), Some(Language::CSharp));

    registry.set_associations(own(&[("*.cs", PLAIN_TEXT)]));
    assert_eq!(registry.detect("plain.cs", None), None);

    registry.set_associations(own(&[]));
    assert_eq!(registry.detect("a.weird", None), None);
    assert_eq!(registry.detect("plain.cs", None), Some(Language::CSharp));
}

#[test]
fn a_language_set_by_hand_goes_over_everything_and_clearing_it_detects_again() {
    let mut registry = LanguageRegistry::new();
    let path = "override-test/Thing.cs";
    let was = registry.version();

    registry.set_override(path, Some(PLAIN_TEXT));
    assert_eq!(registry.detect(path, None), None);
    assert_eq!(registry.scope_for_file(path, None), None);
    // the key is the path with no regard to case, which is how C# asks `ForFile` with the path upper cased
    assert_eq!(
        registry.scope_for_file(&path.to_ascii_uppercase(), None),
        None
    );
    assert_eq!(registry.detect(&path.to_ascii_uppercase(), None), None);
    assert!(registry.version() > was);
    assert_eq!(registry.override_of(path), Some(PLAIN_TEXT));

    // `Detect` is what Auto Detect would pick, the file being plain text by hand changes nothing about it
    assert_eq!(
        registry
            .scope_for_file_without_override(path, None)
            .as_deref(),
        Some("source.cs")
    );
    assert_eq!(
        registry
            .language_for_file_without_override(path, None)
            .map(|language| language.id),
        Some("csharp".to_string())
    );

    let before_python = registry.version();
    registry.set_override(path, Some("python"));
    assert!(registry.version() > before_python);
    assert_eq!(registry.detect(path, None), Some(Language::Python));
    assert_eq!(
        registry.scope_for_file(path, None).as_deref(),
        Some("source.python")
    );
    assert_eq!(registry.override_of(path), Some("python"));
    // detected on its own again, the override doesn't reach it
    assert_eq!(
        registry
            .scope_for_file_without_override(path, None)
            .as_deref(),
        Some("source.cs")
    );

    // Another file of the same name elsewhere is its own
    let elsewhere = "elsewhere/Thing.cs";
    assert_eq!(
        registry.scope_for_file(elsewhere, None).as_deref(),
        Some("source.cs")
    );
    assert_eq!(registry.override_of(elsewhere), None);

    let before_clear = registry.version();
    registry.set_override(path, None);
    assert!(registry.version() > before_clear);
    assert_eq!(registry.detect(path, None), Some(Language::CSharp));
    assert_eq!(
        registry.scope_for_file(path, None).as_deref(),
        Some("source.cs")
    );
    assert_eq!(registry.override_of(path), None);
}

#[test]
fn an_override_is_found_and_taken_away_whatever_the_case_or_the_slashes_of_the_path() {
    let mut registry = LanguageRegistry::new();

    registry.set_override("Work/Repo/Thing.cs", Some("python"));
    for spelling in [
        "work/repo/thing.cs",
        "WORK/REPO/THING.CS",
        "Work\\Repo\\Thing.cs",
    ] {
        assert_eq!(registry.override_of(spelling), Some("python"), "{spelling}");
        assert_eq!(
            registry.scope_for_file(spelling, None).as_deref(),
            Some("source.python"),
            "{spelling}"
        );
    }

    // taken away by another spelling of the same path, and the file is worked out again
    registry.set_override("WORK\\REPO\\THING.CS", None);
    assert_eq!(registry.override_of("Work/Repo/Thing.cs"), None);
    assert_eq!(
        registry
            .scope_for_file("Work/Repo/Thing.cs", None)
            .as_deref(),
        Some("source.cs")
    );

    // taking away what isn't set is no error and nothing is set
    registry.set_override("Work/Repo/Thing.cs", None);
    assert_eq!(registry.override_of("Work/Repo/Thing.cs"), None);
}

#[test]
fn a_file_of_the_same_name_in_two_folders_has_its_own_override_and_one_can_go_without_the_other() {
    let mut registry = LanguageRegistry::new();
    registry.set_override("one/Thing.cs", Some(PLAIN_TEXT));
    registry.set_override("two/Thing.cs", Some("python"));

    assert_eq!(registry.scope_for_file("one/Thing.cs", None), None);
    assert_eq!(
        registry.scope_for_file("two/Thing.cs", None).as_deref(),
        Some("source.python")
    );
    assert_eq!(
        registry.scope_for_file("three/Thing.cs", None).as_deref(),
        Some("source.cs")
    );

    registry.set_override("one/Thing.cs", None);
    assert_eq!(
        registry.scope_for_file("one/Thing.cs", None).as_deref(),
        Some("source.cs")
    );
    assert_eq!(registry.override_of("two/Thing.cs"), Some("python"));
}

#[test]
fn plain_text_by_hand_is_not_the_same_as_nothing_set_and_detection_without_it_sees_through_either()
{
    let mut registry = LanguageRegistry::new();
    let path = "src/lib.rs";
    assert_eq!(registry.override_of(path), None);
    assert_eq!(
        registry.scope_for_file(path, None),
        registry.scope_for_file_without_override(path, None)
    );

    registry.set_override(path, Some(PLAIN_TEXT));
    assert_eq!(registry.override_of(path), Some(PLAIN_TEXT));
    assert_eq!(registry.scope_for_file(path, None), None);
    assert!(
        registry
            .scope_for_file_without_override(path, None)
            .is_some()
    );
    // an empty path is no file whatever is set
    assert_eq!(registry.scope_for_file_without_override("", None), None);
}

// ---------------------------------------------------------------------------------------------
// Semantic overlay (SemanticTokensTests)
// ---------------------------------------------------------------------------------------------

#[test]
fn a_semantic_name_goes_onto_the_name_it_is_on_and_strings_comments_and_numbers_are_kept() {
    // `var total = 12; // 12 here`
    let under = [
        SyntaxSpan::new(0, 3, SyntaxKind::Keyword),
        SyntaxSpan::new(4, 5, SyntaxKind::Name),
        SyntaxSpan::new(12, 2, SyntaxKind::Number),
        SyntaxSpan::new(17, 10, SyntaxKind::Comment),
    ];
    let over = [
        SyntaxSpan::new(4, 5, SyntaxKind::Local),
        SyntaxSpan::new(12, 2, SyntaxKind::Local),
        SyntaxSpan::new(20, 2, SyntaxKind::Local),
    ];
    let mut into = Vec::new();
    SemanticOverlay::overlay(&under, &over, &mut into);

    assert_eq!(kind_in(&into, 0), SyntaxKind::Keyword);
    assert_eq!(kind_in(&into, 6), SyntaxKind::Local);
    assert_eq!(
        kind_in(&into, 12),
        SyntaxKind::Number,
        "a number is not renamed"
    );
    assert_eq!(
        kind_in(&into, 20),
        SyntaxKind::Comment,
        "a comment is not renamed"
    );
    assert!(SemanticOverlay::keeps(SyntaxKind::Text));
    assert!(!SemanticOverlay::keeps(SyntaxKind::Name));
}

#[test]
fn a_semantic_name_cuts_a_wider_span_in_two() {
    let under = [SyntaxSpan::new(0, 10, SyntaxKind::Name)];
    let over = [SyntaxSpan::new(3, 4, SyntaxKind::Method)];
    let mut into = Vec::new();
    SemanticOverlay::overlay(&under, &over, &mut into);
    assert_eq!(
        into,
        vec![
            SyntaxSpan::new(0, 3, SyntaxKind::Name),
            SyntaxSpan::new(3, 4, SyntaxKind::Method),
            SyntaxSpan::new(7, 3, SyntaxKind::Name),
        ]
    );
}

// ---------------------------------------------------------------------------------------------
// Grammar-backed languages (TextMateHighlighterTests, CodeLanguagesFilesTests)
//
// C# colours every language but HIDL with VS Code's grammars through TextMateSharp; the registry packages the same
// grammars (see `grammars/NOTICE.md`). The fixtures below are the C# ones, then one for each further language the
// registry resolves, written from the scope names of the grammar and `SyntaxScopes`.
// ---------------------------------------------------------------------------------------------

/// C# `Read(extension, code)`: the spans of every line of `code` read by the grammar of an extension.
fn read_ext(extension: &str, code: &str) -> Vec<Vec<SyntaxSpan>> {
    read_with_grammar(
        &LanguageRegistry::new(),
        &format!("sample{extension}"),
        code,
    )
    .1
}

/// C# `ScopeOf`: the scope name of the grammar a path resolves to.
fn scope_of(registry: &LanguageRegistry, path: &str) -> Option<String> {
    registry.scope_for_file(path, None)
}

#[test]
fn c_sharp_is_coloured() {
    let spans = read_ext(
        ".cs",
        "using System;\n\nnamespace Demo;\n\n// a comment\npublic class Thing\n{\n    public int Count { get; set; } = 3;\n    private string name = \"hello\";\n}\n",
    );

    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 2, 10), SyntaxKind::Type);
    assert_eq!(kind_at(&spans, 4, 3), SyntaxKind::Comment);
    assert_eq!(kind_at(&spans, 5, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 5, 13), SyntaxKind::Type);
    assert_eq!(kind_at(&spans, 6, 0), SyntaxKind::Bracket1);
    assert_eq!(kind_at(&spans, 7, 11), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 7, 15), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 7, 37), SyntaxKind::Number);
    assert_eq!(kind_at(&spans, 8, 27), SyntaxKind::Text);
}

#[test]
fn python_is_coloured() {
    let spans = read_ext(
        ".py",
        "import os\n\ndef greet(name):\n    # say hello\n    print(len(name), 42)\n    return f\"hi {name}\"\n",
    );

    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Control);
    assert_eq!(kind_at(&spans, 2, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 2, 4), SyntaxKind::Call);
    assert_eq!(kind_at(&spans, 2, 10), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 3, 4), SyntaxKind::Comment);
    assert_eq!(kind_at(&spans, 4, 4), SyntaxKind::Builtin);
    assert_eq!(kind_at(&spans, 4, 10), SyntaxKind::Builtin);
    assert_eq!(kind_at(&spans, 4, 21), SyntaxKind::Number);
    assert_eq!(kind_at(&spans, 5, 4), SyntaxKind::Control);
    assert_eq!(kind_at(&spans, 5, 13), SyntaxKind::Text);
}

#[test]
fn json_is_coloured() {
    let spans = read_ext(
        ".json",
        "{\n    \"name\": \"hex\",\n    \"count\": 3,\n    \"on\": true\n}\n",
    );

    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Bracket1);
    assert_eq!(kind_at(&spans, 1, 5), SyntaxKind::Property);
    assert_eq!(kind_at(&spans, 1, 13), SyntaxKind::Text);
    assert_eq!(kind_at(&spans, 2, 13), SyntaxKind::Number);
    assert_eq!(kind_at(&spans, 3, 10), SyntaxKind::Constant);
}

#[test]
fn a_slang_shader_is_coloured_as_hlsl() {
    let spans = read_ext(
        ".slang",
        "#include <common/camera.slang>\n\nstruct Vertex { float4 position : SV_Position; };\n\n// the vertex stage\nVertex vsMain(uint id : SV_VertexID) { return (Vertex)0; }\n",
    );

    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Directive);
    assert_eq!(kind_at(&spans, 2, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 2, 16), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 4, 0), SyntaxKind::Comment);
    assert_eq!(kind_at(&spans, 5, 39), SyntaxKind::Control);
}

#[test]
fn c_sharp_control_keywords_are_apart_from_the_other_keywords() {
    let spans = read_ext(".cs", "if (ready)\n    return 1;\nint x = 2;\n");

    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Control);
    assert_eq!(kind_at(&spans, 1, 4), SyntaxKind::Control);
    assert_eq!(kind_at(&spans, 2, 0), SyntaxKind::Keyword);
}

#[test]
fn markdown_is_coloured() {
    let spans = read_ext(
        ".md",
        "# Title\n\nSome *words* and `code` with a [link](https://x.y).\n\n- item\n",
    );

    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 0, 3), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 2, 6), SyntaxKind::Property);
    assert_eq!(kind_at(&spans, 2, 18), SyntaxKind::Text);
    assert_eq!(kind_at(&spans, 4, 0), SyntaxKind::Operator);
}

#[test]
fn xml_comments_are_coloured_between_their_marks() {
    // The packaged XML grammar names the marks and not what is between them; the registry mends it as C# does.
    let spans = read_ext(
        ".xml",
        "<root>\n  <!-- one line -->\n  <!--\n    over lines\n  -->\n</root>\n",
    );

    assert_eq!(kind_at(&spans, 1, 7), SyntaxKind::Comment);
    assert_eq!(kind_at(&spans, 3, 6), SyntaxKind::Comment);
    assert_eq!(kind_at(&spans, 5, 3), SyntaxKind::Keyword);
}

#[test]
fn a_block_comment_carries_over_the_lines_and_a_line_inside_it_is_read_alone_from_its_start() {
    let registry = LanguageRegistry::new();
    let code = "int a; /* over\nthe lines\n*/ int b;";
    let (highlighter, spans) = read_with_grammar(&registry, "a.cs", code);

    assert_eq!(kind_at(&spans, 1, 0), SyntaxKind::Comment);
    assert_eq!(kind_at(&spans, 2, 0), SyntaxKind::Comment);
    assert_eq!(kind_at(&spans, 2, 3), SyntaxKind::Keyword);

    let (_, first) = highlighter.tokenize_line("int a; /* over", &RuleStackState::default());
    assert!(!RuleStackState::default().is_inside_rule());
    assert!(first.is_inside_rule());

    let (alone, _) = highlighter.tokenize_line("the lines", &first);
    assert_eq!(alone.len(), 1);
    assert_eq!(alone[0].kind, SyntaxKind::Comment);
}

#[test]
fn c_block_comments_open_and_close_in_the_state() {
    let registry = LanguageRegistry::new();
    let highlighter = registry.textmate_for_file("a.c", None).expect("C grammar");
    let (_, open) = highlighter.tokenize_line("/* start", &RuleStackState::default());
    let (_, closed) = highlighter.tokenize_line("end */", &open);
    assert!(open.is_inside_rule());
    assert!(!closed.is_inside_rule());
}

#[test]
fn scopes_map_onto_kinds_by_their_deepest_prefix() {
    use horizon_syntax::SyntaxScopes;
    let kind = SyntaxScopes::kind_of;
    assert_eq!(
        kind(&["source.cs", "comment.block.cs", "storage.type.class.jsdoc"]),
        SyntaxKind::Comment
    );
    assert_eq!(
        kind(&[
            "source.cs",
            "string.quoted.double.cs",
            "constant.character.escape.cs"
        ]),
        SyntaxKind::Escape
    );
    assert_eq!(
        kind(&[
            "source.cs",
            "string.quoted.double.cs",
            "punctuation.definition.string.begin.cs"
        ]),
        SyntaxKind::Text
    );
    assert_eq!(
        kind(&[
            "source.python",
            "meta.function-call.python",
            "meta.function-call.generic.python"
        ]),
        SyntaxKind::Call
    );
    assert_eq!(
        kind(&[
            "source.python",
            "meta.function-call.python",
            "meta.function-call.arguments.python"
        ]),
        SyntaxKind::Name
    );
    assert_eq!(
        kind(&[
            "source.c",
            "meta.preprocessor.include.c",
            "keyword.control.directive.include.c"
        ]),
        SyntaxKind::Directive
    );
    assert_eq!(
        kind(&[
            "source.c",
            "meta.preprocessor.macro.c",
            "entity.name.function.preprocessor.c"
        ]),
        SyntaxKind::Constant
    );
    assert_eq!(
        kind(&[
            "source.json",
            "meta.structure.dictionary.json",
            "string.json",
            "support.type.property-name.json"
        ]),
        SyntaxKind::Property
    );
    assert_eq!(
        kind(&[
            "text.html.markdown",
            "meta.link.inline.markdown",
            "string.other.link.title.markdown"
        ]),
        SyntaxKind::Reference
    );
    assert_eq!(kind(&["source.cs"]), SyntaxKind::Name);
    assert_eq!(
        kind(&["source.cs", "meta.something.nobody.maps"]),
        SyntaxKind::Name
    );
}

#[test]
fn brackets_count_outside_of_texts_and_comments_only() {
    use horizon_syntax::SyntaxScopes;
    assert!(SyntaxScopes::holds_brackets(&[
        "source.cs",
        "meta.block.cs"
    ]));
    assert!(!SyntaxScopes::holds_brackets(&[
        "source.cs",
        "string.quoted.double.cs"
    ]));
    assert!(!SyntaxScopes::holds_brackets(&[
        "source.cs",
        "comment.line.double-slash.cs"
    ]));
    assert!(!SyntaxScopes::holds_brackets(&[
        "text.html.markdown",
        "markup.underline.link.markdown"
    ]));
}

// --- the further languages of the reference's grammar packages ---

#[test]
fn rust_is_coloured() {
    let spans = read_ext(
        ".rs",
        "fn main() {\n    // note\n    let x = 42;\n    println!(\"hi {}\", x);\n}\n",
    );

    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 0, 3), SyntaxKind::Call);
    assert_eq!(kind_at(&spans, 1, 6), SyntaxKind::Comment);
    assert_eq!(kind_at(&spans, 2, 4), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 2, 12), SyntaxKind::Number);
    assert_eq!(kind_at(&spans, 3, 4), SyntaxKind::Call);
    assert_eq!(kind_at(&spans, 3, 13), SyntaxKind::Text);
}

#[test]
fn rust_block_comments_nest() {
    let spans = read_ext(".rs", "/* outer /* inner */ still outer */ fn f() {}\n");
    assert_eq!(kind_at(&spans, 0, 25), SyntaxKind::Comment);
    assert_eq!(kind_at(&spans, 0, 37), SyntaxKind::Keyword);
}

#[test]
fn javascript_is_coloured() {
    let spans = read_ext(
        ".js",
        "const total = 42; // note\nfunction add(a, b) { return a + b; }\n",
    );

    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 0, 14), SyntaxKind::Number);
    assert_eq!(kind_at(&spans, 0, 20), SyntaxKind::Comment);
    assert_eq!(kind_at(&spans, 1, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 1, 9), SyntaxKind::Call);
    assert_eq!(kind_at(&spans, 1, 21), SyntaxKind::Control);
}

#[test]
fn typescript_is_coloured() {
    let spans = read_ext(
        ".ts",
        "interface Point { x: number }\nlet p: Point = { x: 1 };\n",
    );

    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 0, 10), SyntaxKind::Type);
    assert_eq!(kind_at(&spans, 0, 21), SyntaxKind::Type);
    assert_eq!(kind_at(&spans, 1, 0), SyntaxKind::Keyword);
}

#[test]
fn css_is_coloured() {
    let spans = read_ext(".css", ".card {\n  color: red; /* c */\n}\n");

    assert_eq!(kind_at(&spans, 0, 1), SyntaxKind::Property);
    assert_eq!(kind_at(&spans, 1, 2), SyntaxKind::Property);
    assert_eq!(kind_at(&spans, 1, 9), SyntaxKind::Constant);
    assert_eq!(kind_at(&spans, 1, 15), SyntaxKind::Comment);
}

#[test]
fn html_colours_the_styles_and_scripts_inside_it_with_their_own_grammars() {
    let spans = read_ext(
        ".html",
        "<div class=\"a\">hi</div>\n<style>\n.x { color: red; }\n</style>\n<script>\nconst n = 1;\n</script>\n",
    );

    assert_eq!(kind_at(&spans, 0, 1), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 0, 5), SyntaxKind::Property);
    assert_eq!(kind_at(&spans, 0, 12), SyntaxKind::Text);
    // CSS and JavaScript come in through the includes of the HTML grammar
    assert_eq!(kind_at(&spans, 2, 5), SyntaxKind::Property);
    assert_eq!(kind_at(&spans, 5, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 5, 10), SyntaxKind::Number);
}

#[test]
fn a_fenced_block_in_markdown_is_coloured_by_the_grammar_of_its_language() {
    let spans = read_ext(".md", "```rust\nfn main() {}\n```\n");
    assert_eq!(kind_at(&spans, 1, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 1, 3), SyntaxKind::Call);
}

/// HIDL with words that are only words of it where they stand, and a function over several lines.
const HIDL_IN_MARKDOWN: &str = "entity Door {
    var speed: float = 2.5; // meters per second
    on change open { play(\"creak\"); }

    func open(
        by: Player,
        force: float,
    ): bool requires by.has_key ensures this.is_open {
        once { this.count += 1; }
        when this.count > 3 { return false; }
        return $\"{by.name} opens\" != \"\";
    }
}
layout for App";

#[test]
fn a_block_of_hidl_in_markdown_is_coloured_as_a_script_is() {
    let script = read_ext(".hor", HIDL_IN_MARKDOWN);
    let many = script.len();
    for (open, close) in [("```hidl", "```"), ("~~~~ hor", "~~~~"), ("```hidl,ignore", "```"), ("```HIDL", "")] {
        let text = format!("# Doors\n\nThey `open`:\n{open}\n{HIDL_IN_MARKDOWN}\n{close}\nand close.\n");
        assert_eq!(read_ext(".md", &text)[4..4 + many], script[..], "{open}");
        let builtin = Highlighter::new(Language::Markdown).with_fence_delegation(true);
        assert_eq!(builtin.highlight(&text).lines[4..4 + many], Highlighter::new(Language::Hidl).highlight(HIDL_IN_MARKDOWN).lines[..], "{open}");
        let lines: Vec<&str> = text.split('\n').collect();
        assert_eq!(builtin.highlight_shared_lines(&lines).lines[4].to_vec(), builtin.highlight(&text).lines[4], "{open}");
    }
    let words = read_ext(".md", "~~~\n```hidl\nonce { }\n```\n~~~\n```hidl\nlet a = 1;\n```\nlet a = 1;\n");
    let plain = read_ext(".md", "~~~\n```text\nonce { }\n```\n~~~\n```hidl\nlet a = 1;\n```\nlet a = 1;\n");
    assert_eq!((words[2].clone(), words[8].clone()), (plain[2].clone(), plain[8].clone()), "a block in a block and the text behind one");
    assert_eq!(kind_at(&words, 6, 0), kind_at(&read_ext(".hor", "let a = 1;"), 0, 0));
}

#[test]
fn an_edit_in_a_block_of_hidl_is_read_as_a_whole_read_is_and_reads_only_that_line() {
    let text = |line: &str| format!("Text\n```hidl\n{}\n```\nmore\n```hidl\nlet b = 2;\n```", HIDL_IN_MARKDOWN.replace("        by: Player,", line));
    let (before, after) = (text("        by: Player,"), text("        by: Playe,"));
    let (before, after): (Vec<&str>, Vec<&str>) = (before.split('\n').collect(), after.split('\n').collect());
    for (from, to, dirty) in [(&before, &after, 7), (&after, &before, 7)] {
        assert_incremental_equals_whole("a.md", from, to, dirty);
        let mut fast = registry_highlighter("a.md");
        fast.read_window(from, 1, from.len());
        let lexed = fast.read_edit_fast(to, 2, TextEdit { start_line: dirty, old_end_line: dirty, new_end_line: dirty }, usize::MAX);
        assert_eq!(lexed, 1);
        let mut whole = registry_highlighter("a.md");
        let whole = whole.read_lines(to);
        assert!((0..to.len()).all(|line| fast.span_at(line) == &whole[line][..]));
        let builtin = Highlighter::new(Language::Markdown).with_fence_delegation(true);
        let edit = TextEdit { start_line: dirty, old_end_line: dirty, new_end_line: dirty };
        assert_eq!(builtin.highlight_lines_incremental(to, &builtin.highlight_lines(from), edit), builtin.highlight_lines(to));
    }
    // Another language of the block, and a block that ends sooner.
    let changed = |at: usize, line: &'static str| {
        let mut lines = before.clone();
        lines[at] = line;
        lines
    };
    assert_incremental_equals_whole("a.md", &before, &changed(1, "```rust"), 1);
    assert_incremental_equals_whole("a.md", &changed(1, "```rust"), &before, 1);
    assert_incremental_equals_whole("a.md", &before, &changed(5, "```"), 5);
}

#[test]
fn shell_is_coloured() {
    let spans = read_ext(".sh", "#!/bin/bash\nif [ -f x ]; then\n  echo \"hi\"\nfi\n");

    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Comment);
    assert_eq!(kind_at(&spans, 1, 0), SyntaxKind::Control);
    assert_eq!(kind_at(&spans, 2, 2), SyntaxKind::Builtin);
    assert_eq!(kind_at(&spans, 2, 7), SyntaxKind::Text);
    assert_eq!(kind_at(&spans, 3, 0), SyntaxKind::Control);
}

#[test]
fn yaml_is_coloured() {
    let spans = read_ext(".yaml", "name: hex\ncount: 3\n# note\n");

    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 0, 6), SyntaxKind::Text);
    assert_eq!(kind_at(&spans, 1, 7), SyntaxKind::Number);
    assert_eq!(kind_at(&spans, 2, 0), SyntaxKind::Comment);
}

#[test]
fn diff_marks_the_lines_that_went_and_the_lines_that_came() {
    let spans = read_ext(
        ".diff",
        "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n context\n",
    );

    // The grammar names the mark of a line `punctuation.definition.deleted.diff` or `.inserted.diff` and the rest of
    // the line `markup.deleted.diff` or `markup.inserted.diff`, so the mark is punctuation and the text is coloured
    // as a deleted (Number) or an inserted (Text) line.
    assert_eq!(kind_at(&spans, 3, 0), SyntaxKind::Punctuation);
    assert_eq!(kind_at(&spans, 3, 1), SyntaxKind::Number);
    assert_eq!(kind_at(&spans, 4, 0), SyntaxKind::Punctuation);
    assert_eq!(kind_at(&spans, 4, 1), SyntaxKind::Text);
}

#[test]
fn ini_is_coloured() {
    let spans = read_ext(".ini", "[core]\nname = hex\n# top\n");

    assert_eq!(kind_at(&spans, 0, 1), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 1, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 2, 0), SyntaxKind::Comment);
}

#[test]
fn a_language_the_closed_set_has_no_variant_for_is_still_coloured() {
    // Go is a grammar in the packages but not a member of `Language`: detect says nothing, the registry still resolves it
    let registry = LanguageRegistry::new();
    assert_eq!(registry.detect("main.go", None), None);
    assert_eq!(scope_of(&registry, "main.go").as_deref(), Some("source.go"));

    let spans = read_ext(".go", "package main\nfunc main() {}\n");
    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 1, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 1, 5), SyntaxKind::Call);
}

#[test]
fn every_language_the_reference_lists_is_coloured_with_its_own_grammar() {
    let registry = LanguageRegistry::new();
    for (path, scope) in [
        ("a.cs", "source.cs"),
        ("a.rs", "source.rust"),
        ("a.py", "source.python"),
        ("a.js", "source.js"),
        ("a.jsx", "source.js.jsx"),
        ("a.ts", "source.ts"),
        ("a.tsx", "source.tsx"),
        ("a.json", "source.json"),
        ("a.jsonc", "source.json.comments"),
        ("a.md", "text.html.markdown"),
        ("a.xml", "text.xml"),
        ("a.xsl", "text.xml.xsl"),
        ("a.css", "source.css"),
        ("a.scss", "source.css.scss"),
        ("a.less", "source.css.less"),
        ("a.html", "text.html.derivative"),
        ("a.sh", "source.shell"),
        ("a.ini", "source.ini"),
        ("a.yml", "source.yaml"),
        ("a.diff", "source.diff"),
        ("a.c", "source.c"),
        ("a.cpp", "source.cpp"),
        ("a.go", "source.go"),
        ("a.java", "source.java"),
        ("a.rb", "source.ruby"),
        ("a.php", "source.php"),
        ("a.lua", "source.lua"),
        ("a.sql", "source.sql"),
        ("a.swift", "source.swift"),
        ("a.hlsl", "source.hlsl"),
        ("a.slang", "source.hlsl"),
        ("a.toml", "source.toml"),
        ("a.d", "source.d"),
        ("a.hor", "source.hidl"),
        ("a.ps1", "source.powershell"),
        ("a.bat", "source.batchfile"),
        ("a.fs", "source.fsharp"),
        ("a.vb", "source.asp.vb.net"),
        ("a.dart", "source.dart"),
        ("a.r", "source.r"),
        ("a.pl", "source.perl"),
        ("a.tex", "text.tex.latex"),
        ("a.shader", "source.shaderlab"),
        ("a.cshtml", "text.html.cshtml"),
    ] {
        assert_eq!(scope_of(&registry, path).as_deref(), Some(scope), "{path}");
        assert!(
            registry.textmate_for_file(path, None).is_some(),
            "no highlighter for {path}"
        );
    }
}

#[test]
fn a_long_line_is_read_in_pieces_to_its_end_and_the_next_line_goes_on_from_it() {
    // An agent's chat saved as JSON: one long line of strings with commas and escaped quotes in them
    let long: String = format!(
        "[{}]",
        (0..700)
            .map(|i| format!(
                "{{\"kind\":\"Tool\",\"seconds\":{i}.5,\"text\":\"a, b and \\\"c\\\", {i}\",\"stopped\":false}}"
            ))
            .collect::<Vec<_>>()
            .join(",")
    );
    let code = format!("{long}\n{{\"next\": 2}}\n");
    let registry = LanguageRegistry::new();
    let (highlighter, spans) = read_with_grammar(&registry, "chat.json", &code);

    assert!(highlighter.truncated_lines().is_empty());
    let last_number = long.rfind("699.5").unwrap();
    assert_eq!(kind_at(&spans, 0, last_number), SyntaxKind::Number);
    let first_false = long.find("false").unwrap();
    let last_false = long.rfind("false").unwrap();
    assert_eq!(
        kind_at(&spans, 0, first_false),
        kind_at(&spans, 0, last_false)
    );
    let first_text = long.find("a, b").unwrap();
    let last_text = long.rfind("a, b").unwrap();
    assert_eq!(
        kind_at(&spans, 0, first_text),
        kind_at(&spans, 0, last_text)
    );
    assert_eq!(kind_at(&spans, 1, 9), SyntaxKind::Number);
}

// --- reading again after an edit has to come out as reading the whole ---

fn registry_highlighter(path: &str) -> TextMateHighlighter {
    LanguageRegistry::new()
        .textmate_for_file(path, None)
        .unwrap_or_else(|| panic!("no TextMate grammar for {path}"))
}

/// Reads `before`, then `after` incrementally from `dirty`, and checks it came out as a fresh read of `after`.
fn assert_incremental_equals_whole(path: &str, before: &[&str], after: &[&str], dirty: usize) {
    let mut incremental = registry_highlighter(path);
    let _ = incremental.read_lines(before);
    let again: Vec<Vec<SyntaxSpan>> = incremental
        .read_incremental(after, 2, dirty)
        .iter()
        .map(|s| s.to_vec())
        .collect();

    let mut fresh = registry_highlighter(path);
    let whole: Vec<Vec<SyntaxSpan>> = fresh.read_lines(after).iter().map(|s| s.to_vec()).collect();
    assert_eq!(again, whole, "{path}: incremental differs from whole");
}

#[test]
fn opening_a_block_comment_colours_the_lines_below_it_as_a_whole_read_does() {
    assert_incremental_equals_whole(
        "a.cs",
        &["int a;", "int b;", "int c;", "int d;"],
        &["int a; /*", "int b;", "int c;", "int d;"],
        0,
    );
}

#[test]
fn closing_a_block_comment_gives_the_lines_below_it_back_their_colours() {
    assert_incremental_equals_whole(
        "a.cs",
        &["int a; /*", "int b;", "*/ int c;", "int d;"],
        &["int a; /**/", "int b;", "*/ int c;", "int d;"],
        0,
    );
}

#[test]
fn an_edit_in_a_python_triple_quoted_string_is_read_as_a_whole_read_is() {
    assert_incremental_equals_whole(
        "a.py",
        &["x = 1", "s = \"\"\"", "text", "\"\"\"", "y = 2"],
        &["x = 1", "s = \"\"", "text", "\"\"\"", "y = 2"],
        1,
    );
}

#[test]
fn an_edit_in_an_embedded_script_is_read_as_a_whole_read_is() {
    assert_incremental_equals_whole(
        "a.html",
        &["<script>", "const a = 1;", "</script>", "<p>x</p>"],
        &["<script>", "const a = `", "</script>", "<p>x</p>"],
        1,
    );
}

#[test]
fn an_edit_in_a_markdown_fence_is_read_as_a_whole_read_is() {
    assert_incremental_equals_whole(
        "a.md",
        &["text", "```rust", "fn a() {}", "```", "more"],
        &["text", "``rust", "fn a() {}", "```", "more"],
        1,
    );
}

#[test]
fn an_incremental_read_stops_where_the_states_come_together_again() {
    let mut highlighter = registry_highlighter("a.rs");
    let before = [
        "fn a() {}",
        "fn b() {}",
        "/* c */",
        "fn d() {}",
        "fn e() {}",
    ];
    let first: Vec<Arc<[SyntaxSpan]>> = highlighter.read_lines(&before).to_vec();
    assert_eq!(highlighter.last_lexed_line_count(), before.len());

    let after = [
        "fn a2() {}",
        "fn b() {}",
        "/* c */",
        "fn d() {}",
        "fn e() {}",
    ];
    let again: Vec<Arc<[SyntaxSpan]>> = highlighter.read_incremental(&after, 2, 0).to_vec();
    assert!(highlighter.last_lexed_line_count() < before.len());
    assert!(Arc::ptr_eq(&first[4], &again[4]));
}

// --- the registry: ids, scopes, names, interpreters ---

#[test]
fn a_backup_of_any_packaged_language_is_that_language() {
    let registry = LanguageRegistry::new();
    let scope = |path: &str| scope_of(&registry, path);
    assert_eq!(scope("a.cs.orig").as_deref(), Some("source.cs"));
    assert_eq!(scope("a.cs.bak").as_deref(), Some("source.cs"));
    assert_eq!(scope("a.py~").as_deref(), Some("source.python"));
    assert_eq!(scope("x.ts.orig.bak").as_deref(), Some("source.ts"));
    assert_eq!(scope("m.go.REMOTE_1234").as_deref(), Some("source.go"));
    assert_eq!(scope("m.go.LOCAL").as_deref(), Some("source.go"));
    assert_eq!(scope("lib.rs.~1~").as_deref(), Some("source.rust"));
    assert_eq!(scope("menu.hor.orig").as_deref(), Some("source.hidl"));
    assert_eq!(
        scope("some/folder/Thing.cs.orig").as_deref(),
        Some("source.cs")
    );
}

#[test]
fn files_known_by_their_name_have_a_grammar() {
    let registry = LanguageRegistry::new();
    let scope = |path: &str| scope_of(&registry, path);
    assert_eq!(scope("Dockerfile").as_deref(), Some("source.dockerfile"));
    assert_eq!(scope("Dockerfile.orig"), scope("Dockerfile"));
    assert_eq!(scope("Makefile").as_deref(), Some("source.makefile"));
    assert_eq!(
        scope("build/GNUmakefile").as_deref(),
        Some("source.makefile")
    );
    assert_eq!(scope("Jenkinsfile").as_deref(), Some("source.groovy"));
    assert_eq!(scope("Gemfile").as_deref(), Some("source.ruby"));
    assert_eq!(scope("Hex.csproj").as_deref(), Some("text.xml"));
    assert_eq!(scope("Directory.Build.props").as_deref(), Some("text.xml"));
    assert_eq!(scope(".gitignore").as_deref(), Some("source.ignore"));
    assert_eq!(scope(".editorconfig").as_deref(), Some("source.ini"));
    assert_eq!(scope(".bashrc").as_deref(), Some("source.shell"));
    assert!(scope(".env.local").is_some());
    assert!(scope("notes.txt").is_none());
    assert_eq!(
        scope("change.rej"),
        registry.language_for_extension(".rej").map(|l| l.scope)
    );
}

#[test]
fn a_language_with_no_grammar_gets_the_nearest_one() {
    let registry = LanguageRegistry::new();
    let html = registry.language_for_id("html").map(|l| l.scope);
    assert_eq!(scope_of(&registry, "App.svelte"), html);
    assert_eq!(scope_of(&registry, "App.vue"), html);
    let diff = registry.language_for_id("diff").map(|l| l.scope);
    assert_eq!(scope_of(&registry, "x.rej"), diff);
    assert_eq!(scope_of(&registry, "x.cs.rej"), diff);
    assert_eq!(scope_of(&registry, "fix.patch"), diff);
    // Terraform has no grammar in the packages and no nearest one: plain text, with or without a backup suffix
    assert_eq!(
        scope_of(&registry, "main.tf"),
        scope_of(&registry, "main.tf.bak")
    );
}

#[test]
fn an_interpreter_says_what_a_file_with_no_extension_is() {
    let registry = LanguageRegistry::new();
    let by_line = |name: &str, line: &str| registry.scope_for_file(name, Some(line));
    assert_eq!(
        by_line("build", "#!/usr/bin/env bash").as_deref(),
        Some("source.shell")
    );
    assert_eq!(
        by_line("run", "#!/bin/zsh").as_deref(),
        Some("source.shell")
    );
    assert_eq!(
        by_line("tool", "#!/usr/bin/python3").as_deref(),
        Some("source.python")
    );
    assert_eq!(
        by_line("tool", "#!/usr/bin/env python3.11").as_deref(),
        Some("source.python")
    );
    assert_eq!(
        by_line("serve", "#!/usr/bin/env -S node --no-warnings").as_deref(),
        Some("source.js")
    );
    assert_eq!(
        by_line("serve", "#!/usr/bin/env deno").as_deref(),
        Some("source.ts")
    );
    assert_eq!(
        by_line("rake", "#!/usr/bin/env ruby").as_deref(),
        Some("source.ruby")
    );
    assert_eq!(
        by_line("scan", "#!/usr/bin/perl -w").as_deref(),
        Some("source.perl")
    );
    assert_eq!(
        by_line("page", "#!/usr/bin/php").as_deref(),
        Some("source.php")
    );
    assert_eq!(
        by_line("mod", "#!/usr/bin/env lua").as_deref(),
        Some("source.lua")
    );
    assert_eq!(
        by_line("run", "#!/usr/bin/env pwsh").as_deref(),
        Some("source.powershell")
    );
    assert_eq!(
        by_line("fit", "#!/usr/bin/env Rscript").as_deref(),
        Some("source.r")
    );
    assert_eq!(by_line("tool", "just text"), None);
    assert_eq!(by_line("tool", "#!/usr/bin/unknown-thing"), None);
    assert_eq!(by_line("notes.txt", "#!/bin/bash"), None);
}

#[test]
fn languages_are_found_by_id_or_alias_and_name_their_scope() {
    let registry = LanguageRegistry::new();
    let id = |key: &str| registry.language_for_id(key).map(|l| l.id);
    assert_eq!(id("hidl").as_deref(), Some("hidl"));
    assert_eq!(id("csharp").as_deref(), Some("csharp"));
    assert_eq!(id("C#").as_deref(), Some("csharp"));
    assert_eq!(id("CSharp").as_deref(), Some("csharp"));
    assert_eq!(id("rust").as_deref(), Some("rust"));
    assert_eq!(id(PLAIN_TEXT), None);
    assert_eq!(id("no-such-language"), None);
    assert_eq!(
        registry.language_for_id("csharp"),
        registry.language_for_file("a.cs", None)
    );

    let of_scope = |scope: &str| registry.language_id_of_scope(scope);
    assert_eq!(of_scope("source.cs").as_deref(), Some("csharp"));
    assert_eq!(of_scope("source.python").as_deref(), Some("python"));
    assert_eq!(of_scope("source.hidl").as_deref(), Some("hidl"));
    assert_eq!(of_scope("source.d").as_deref(), Some("d"));
    assert_eq!(of_scope("source.toml").as_deref(), Some("toml"));
    assert_eq!(of_scope("source.yaml").as_deref(), Some("yaml"));
    assert_eq!(of_scope("source.nothing"), None);
}

#[test]
fn the_languages_are_listed_by_name_with_the_ones_horizon_adds() {
    let registry = LanguageRegistry::new();
    let languages = registry.languages();
    let names: Vec<String> = languages
        .iter()
        .map(|l| l.name.to_ascii_lowercase())
        .collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted);

    for id in [
        "csharp", "rust", "python", "json", "markdown", "xml", "css", "d", "slang", "toml",
    ] {
        assert!(languages.iter().any(|l| l.id == id), "missing {id}");
    }
    assert!(languages.iter().all(|l| registry.has_grammar(&l.scope)));
    let extensions = registry.known_extensions();
    for ext in [".cs", ".rs", ".py", ".toml", ".hor", ".slang", ".csproj"] {
        assert!(extensions.iter().any(|e| e == ext), "missing {ext}");
    }
}

#[test]
fn the_extensions_of_the_closed_set_that_no_package_lists_still_resolve() {
    let registry = LanguageRegistry::new();
    assert_eq!(registry.detect("a.fish", None), Some(Language::Shell));
    assert_eq!(registry.detect("a.mts", None), Some(Language::TypeScript));
    assert_eq!(registry.detect("a.usf", None), Some(Language::Slang));
    assert_eq!(registry.detect("a.wgsl", None), Some(Language::Wgsl));
    // WGSL has no grammar among the packages, so only the lexer colours it
    assert!(registry.textmate_for_file("a.wgsl", None).is_none());
}

#[test]
fn a_registered_grammar_and_extension_win_over_the_packaged_ones() {
    let mut registry = LanguageRegistry::new();
    let before = registry.version();
    let json = r#"{
        "scopeName": "source.demo",
        "fileTypes": ["demo"],
        "patterns": [{ "match": "\\bgo\\b", "name": "keyword.control.demo" }]
    }"#;
    assert_eq!(
        registry.register_tmlanguage_json(json).unwrap(),
        "source.demo"
    );
    assert!(registry.version() > before);
    assert!(registry.has_grammar("source.demo"));
    assert_eq!(
        scope_of(&registry, "a.demo").as_deref(),
        Some("source.demo")
    );

    let mut highlighter = registry.textmate_for_file("a.demo", None).unwrap();
    let spans = highlighter.read("go on");
    assert_eq!(spans[0][0].kind, SyntaxKind::Control);

    registry.register_extension(".rsx", "source.rust");
    assert_eq!(
        scope_of(&registry, "view.rsx").as_deref(),
        Some("source.rust")
    );
    assert!(registry.registered_grammar("source.rust").is_some());
    assert!(registry.registered_grammar("source.nothing").is_none());
}

#[test]
fn a_grammar_that_includes_another_finds_it_through_the_registry_and_a_lone_one_does_not() {
    let registry = LanguageRegistry::new();
    let mut with = registry.textmate_for_scope("text.html.markdown").unwrap();
    let mut without = TextMateHighlighter::new(
        (*registry.registered_grammar("text.html.markdown").unwrap()).clone(),
    );
    let code = "```rust\nfn main() {}\n```\n";
    let a: Vec<Vec<SyntaxSpan>> = with.read(code).iter().map(|s| s.to_vec()).collect();
    let b: Vec<Vec<SyntaxSpan>> = without.read(code).iter().map(|s| s.to_vec()).collect();
    assert_eq!(kind_at(&a, 1, 0), SyntaxKind::Keyword);
    assert_ne!(kind_at(&b, 1, 0), SyntaxKind::Keyword);
}

// --- every packaged grammar loads, and what the regex engine cannot do is said out loud ---

#[test]
fn every_packaged_grammar_parses_and_builds() {
    let registry = LanguageRegistry::new();
    let scopes = registry.grammar_scopes();
    assert!(scopes.len() >= 70, "only {} grammars", scopes.len());
    for scope in scopes {
        let grammar = registry
            .registered_grammar(&scope)
            .unwrap_or_else(|| panic!("{scope} does not parse"));
        assert_eq!(grammar.scope_name, scope);
        assert!(
            registry.textmate_for_scope(&scope).is_some(),
            "{scope} has no highlighter"
        );
    }
}

#[test]
fn the_patterns_of_the_reference_languages_all_compile() {
    let registry = LanguageRegistry::new();
    for scope in [
        "source.cs",
        "source.rust",
        "source.python",
        "source.js",
        "source.ts",
        "source.tsx",
        "source.json",
        "source.json.comments",
        "text.html.markdown",
        "text.xml",
        "source.css",
        "source.css.scss",
        "text.html.derivative",
        "source.shell",
        "source.yaml",
        "source.hlsl",
        "source.d",
        "source.toml",
        "source.hidl",
    ] {
        let highlighter = registry.textmate_for_scope(scope).unwrap();
        assert!(highlighter.pattern_count() > 0, "{scope}");
        let refused = highlighter.check_patterns();
        assert!(
            refused.is_empty(),
            "{scope}: {} patterns refused, the first {:?}",
            refused.len(),
            refused.first()
        );
    }
}

#[test]
fn a_pattern_the_engine_cannot_run_is_reported_and_the_rest_of_the_grammar_still_works() {
    // A conditional is the one Oniguruma construct the engine refuses to compile
    let grammar = r#"{
        "scopeName": "source.refused",
        "patterns": [
            { "match": "(a)?(?(1)b|c)", "name": "keyword.refused" },
            { "match": "\\bword\\b", "name": "constant.numeric.refused" }
        ]
    }"#;
    let mut highlighter = TextMateHighlighter::from_json(grammar).unwrap();
    let spans: Vec<Vec<SyntaxSpan>> = highlighter
        .read("word")
        .iter()
        .map(|s| s.to_vec())
        .collect();
    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Number);

    let refused = highlighter.check_patterns();
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].pattern, "(a)?(?(1)b|c)");
    assert!(!refused[0].reason.is_empty());
    assert_eq!(highlighter.unsupported_patterns(), refused);
}

/// An override is read back case-insensitively, is independent per full path (same-named files in different
/// directories do not collide), and raw detection stays independent. Plain text disables highlighting;
/// removing the override restores detection.
#[test]
fn override_is_case_insensitive_independent_and_plain_text_beats_detection() {
    let mut registry = LanguageRegistry::new();
    let dir_a = "C:/work/alpha/main.cs";
    let dir_b = "C:/work/beta/main.cs";

    // Case-insensitive read/write: set with one casing/slash form, read with another.
    registry.set_override("C:\\Work\\Alpha\\MAIN.CS", Some("python"));
    assert_eq!(registry.override_of(dir_a), Some("python"));
    assert_eq!(
        registry.override_of("c:/work/alpha/main.cs"),
        Some("python")
    );
    assert_eq!(
        scope_of(&registry, "c:/WORK/alpha/main.cs").as_deref(),
        Some("source.python")
    );
    assert_eq!(
        registry.detect("c:/WORK/alpha/main.cs", None),
        Some(Language::Python)
    );

    // Same-named files in separate directories are independent.
    assert_eq!(registry.override_of(dir_b), None);
    assert_eq!(scope_of(&registry, dir_b).as_deref(), Some("source.cs"));
    registry.set_override(dir_b, Some("toml"));
    assert_eq!(registry.override_of(dir_a), Some("python"));
    assert_eq!(registry.override_of(dir_b), Some("toml"));
    assert_eq!(scope_of(&registry, dir_a).as_deref(), Some("source.python"));
    assert_eq!(scope_of(&registry, dir_b).as_deref(), Some("source.toml"));

    // Raw detection is independent of overrides.
    assert_eq!(
        registry
            .language_for_file_without_override(dir_a, None)
            .unwrap()
            .id,
        "csharp"
    );
    assert_eq!(
        registry
            .scope_for_file_without_override(dir_a, None)
            .as_deref(),
        Some("source.cs")
    );
    assert_eq!(
        registry
            .language_for_file_without_override(dir_b, None)
            .unwrap()
            .id,
        "csharp"
    );

    // Explicit plain text disables highlighting, but detect-without-override still reports the raw language.
    registry.set_override(dir_a, Some(PLAIN_TEXT));
    assert_eq!(registry.override_of(dir_a), Some(PLAIN_TEXT));
    assert_eq!(registry.language_for_file(dir_a, None), None);
    assert_eq!(scope_of(&registry, dir_a), None);
    assert_eq!(
        registry
            .language_for_file_without_override(dir_a, None)
            .unwrap()
            .id,
        "csharp"
    );
    assert_eq!(
        registry
            .scope_for_file_without_override(dir_a, None)
            .as_deref(),
        Some("source.cs")
    );

    // Removal restores normal detection.
    registry.set_override(dir_a, None);
    assert_eq!(registry.override_of(dir_a), None);
    assert_eq!(scope_of(&registry, dir_a).as_deref(), Some("source.cs"));
    assert_eq!(registry.detect(dir_a, None), Some(Language::CSharp));

    // Case-insensitive removal.
    registry.set_override("C:/WORK/BETA/MAIN.CS", None);
    assert_eq!(registry.override_of(dir_b), None);
    assert_eq!(scope_of(&registry, dir_b).as_deref(), Some("source.cs"));
}

#[test]
fn hidl_overlay_handles_template_braces_in_strings_comments_and_nested_templates() {
    let code = [
        "let s = `a {x + \"{\"} b`;",
        "let c = `a { /* { */ x } b`;",
        "let n = `a {`inner {y}`}`;",
        "let after = 1;",
        "let ui = compositor.button({ label: \"let hidden = 1;\", tip: \"@menu.ok\" });",
    ]
    .join("\n");
    let spans = hidl()
        .highlight_lines(&code.lines().map(str::to_owned).collect::<Vec<_>>())
        .lines;

    assert_eq!(kind_at(&spans, 3, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 3, 4), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 3, 12), SyntaxKind::Number);
    assert_eq!(kind_at(&spans, 4, 9), SyntaxKind::Builtin);
    assert_eq!(kind_at(&spans, 4, 20), SyntaxKind::Type);
    // String literal contents containing keywords must never be overwritten by overlay.
    let hidden_col = code.lines().nth(4).unwrap().find("let hidden").unwrap();
    assert_eq!(kind_at(&spans, 4, hidden_col), SyntaxKind::Text);
    let ref_col = code.lines().nth(4).unwrap().find("@menu.ok").unwrap();
    assert_eq!(kind_at(&spans, 4, ref_col), SyntaxKind::Reference);
}

#[test]
fn hidl_overlay_skips_inline_comments_without_erasing_declarations_or_types() {
    let code = [
        "let /* note */ speed = 3;",
        "let ui = compositor. /* kind */ button({ /* k */ label /* c */ : true });",
        "let ref_str = \"compositor.button\";",
    ]
    .join("\n");
    let spans = hidl()
        .highlight_lines(&code.lines().map(str::to_owned).collect::<Vec<_>>())
        .lines;

    assert_eq!(kind_at(&spans, 0, 15), SyntaxKind::Declaration);
    assert_eq!(kind_at(&spans, 1, 9), SyntaxKind::Builtin);
    assert_eq!(kind_at(&spans, 1, 32), SyntaxKind::Type);
    assert_eq!(kind_at(&spans, 1, 49), SyntaxKind::Property);
    assert_eq!(kind_at(&spans, 2, 15), SyntaxKind::Text);
}

#[test]
fn lua_is_coloured() {
    let code = "-- note\nlocal function greet(name)\n    return \"hi\", 42, true\nend\nlocal multi = [[\nline two\n]]\n";
    let spans = read_ext(".lua", code);

    assert_eq!(kind_at(&spans, 0, 3), SyntaxKind::Comment);
    assert_eq!(kind_at(&spans, 1, 0), SyntaxKind::Keyword);
    // Packaged VS Code Lua grammar scopes `function` as `keyword.control.lua`.
    assert_eq!(kind_at(&spans, 1, 6), SyntaxKind::Control);
    assert_eq!(kind_at(&spans, 1, 15), SyntaxKind::Call);
    assert_eq!(kind_at(&spans, 2, 4), SyntaxKind::Control);
    assert_eq!(kind_at(&spans, 2, 12), SyntaxKind::Text);
    assert_eq!(kind_at(&spans, 2, 17), SyntaxKind::Number);
    assert_eq!(kind_at(&spans, 2, 21), SyntaxKind::Constant);
    assert_eq!(kind_at(&spans, 3, 0), SyntaxKind::Control);
    assert_eq!(kind_at(&spans, 5, 2), SyntaxKind::Text);
}

#[test]
fn powershell_is_coloured() {
    let code = "# note\nfunction Get-ItemInfo {\n    param([string]$Name)\n    if ($true) { return 42, \"ok\" }\n}\n";
    let spans = read_ext(".ps1", code);

    assert_eq!(kind_at(&spans, 0, 2), SyntaxKind::Comment);
    assert_eq!(kind_at(&spans, 1, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&spans, 1, 9), SyntaxKind::Call);
    assert_eq!(kind_at(&spans, 3, 4), SyntaxKind::Control);
    assert_eq!(kind_at(&spans, 3, 17), SyntaxKind::Control);
    assert_eq!(kind_at(&spans, 3, 24), SyntaxKind::Number);
    assert_eq!(kind_at(&spans, 3, 29), SyntaxKind::Text);
}

fn assert_valid_spans(spans: &[SyntaxSpan], line_len: usize) {
    let mut prev_end = 0;
    for span in spans {
        assert!(
            span.start >= prev_end,
            "span at {} overlaps previous end {prev_end}",
            span.start
        );
        assert!(span.length > 0, "span at {} has zero length", span.start);
        assert!(
            span.start + span.length <= line_len,
            "span {}..{} exceeds line length {line_len}",
            span.start,
            span.start + span.length
        );
        prev_end = span.start + span.length;
    }
}

#[test]
fn long_json_line_with_utf8_emoji_at_piece_boundaries_reads_progressively_and_incrementally() {
    let mut original = String::with_capacity(55_000);
    original.push_str("{\"items\":[");
    let mut entry = 0usize;
    while original.len() < 50_000 {
        if entry > 0 {
            original.push(',');
        }
        original.push_str(&format!("{{\"k\":{entry},\"v\":\""));
        let next_boundary = ((original.len() / horizon_syntax::textmate::LONG_LINE_PIECE_BYTES)
            + 1)
            * horizon_syntax::textmate::LONG_LINE_PIECE_BYTES;
        if let Some(pad) = next_boundary.checked_sub(original.len() + 1)
            && pad < 2500
        {
            original.extend(std::iter::repeat_n('a', pad));
        }
        original.push_str("😀🚀😀tail\"}");
        entry += 1;
    }
    original.push_str("]}");
    assert!(original.len() > 50_000);

    let registry = LanguageRegistry::new();
    let mut tm = registry
        .textmate_for_file("big.json", None)
        .expect("json grammar");
    let full = tm.read_lines(&[original.as_str()])[0].clone();
    assert!(tm.truncated_lines().is_empty());
    assert!(!full.is_empty());
    assert_valid_spans(&full, original.len());

    // Progressive read stops at or before budget without splitting multi-byte UTF-8.
    let root = RuleStackState::root(tm.scope_name());
    let (partial, _state, consumed) = tm.read_up_to(&original, &root, 12_000, 6_000);
    assert!(consumed > 0 && consumed <= 6_000);
    assert!(original.is_char_boundary(consumed));
    assert_valid_spans(&partial, consumed);

    // Incremental edit in the middle stays valid and untruncted.
    let mut edit_at = original.len() / 2;
    while !original.is_char_boundary(edit_at) {
        edit_at -= 1;
    }
    let mut edited = original.clone();
    edited.insert_str(edit_at, "EDITED_😀_VALUE");
    let updated = tm.read_incremental(&[edited.as_str()], 2, 0)[0].clone();
    assert!(tm.truncated_lines().is_empty());
    assert_valid_spans(&updated, edited.len());
}

#[test]
fn invalid_grammar_registration_fails_cleanly_without_replacing_existing_grammar() {
    let mut registry = LanguageRegistry::new();
    let valid = r#"{
        "name": "CustomOk",
        "scopeName": "source.customok",
        "fileTypes": ["cok"],
        "patterns": [{ "name": "keyword.custom", "match": "\\bhello\\b" }]
    }"#;
    assert_eq!(
        registry.register_tmlanguage_json(valid).unwrap(),
        "source.customok"
    );
    let version = registry.version();

    assert!(registry.register_tmlanguage_json("{unclosed").is_err());
    assert!(
        registry
            .register_tmlanguage_json(r#"{"name":"no-scope"}"#)
            .is_err()
    );
    assert_eq!(registry.version(), version);
    assert!(registry.has_grammar("source.customok"));
    assert_eq!(
        scope_of(&registry, "sample.cok").as_deref(),
        Some("source.customok")
    );
    let (_, spans) = read_with_grammar(&registry, "sample.cok", "hello world\n");
    assert_eq!(kind_at(&spans, 0, 0), SyntaxKind::Keyword);
}

#[test]
fn a_part_that_was_read_elsewhere_counts_until_the_text_changes() {
    let mut lines: Vec<String> = "fn a() {\n    /* one\n two */ let b = \"c\";\n}\n"
        .repeat(500)
        .lines()
        .map(str::to_owned)
        .collect();
    let mut grammar = LanguageRegistry::new()
        .textmate_for_scope("source.rust")
        .expect("Rust");
    let mut whole = grammar.clone();
    whole.read_window(&lines, 1, lines.len());

    // The second line leaves a comment open, which the part has to begin with.
    grammar.read_window(&lines, 1, 2);
    let part = grammar.next_part(&lines, 700).expect("more lines").read();
    assert_eq!(grammar.take_part(part), Some(2..702));
    while let Some(part) = grammar.next_part(&lines, 700) {
        assert!(grammar.take_part(part.read()).is_some());
    }
    assert_eq!(grammar.lexed_line_count(), lines.len());
    for line in 0..lines.len() {
        assert_eq!(grammar.span_at(line), whole.span_at(line), "line {line}");
    }

    grammar.read_window(&lines, 1, 100);
    let part = grammar.next_part(&lines, 700).expect("more lines").read();
    lines[300] = "let changed = 1;".to_owned();
    let edit = TextEdit {
        start_line: 300,
        old_end_line: 300,
        new_end_line: 300,
    };
    grammar.read_edit_fast(&lines, 2, edit, usize::MAX);
    assert_eq!(grammar.take_part(part), None);
    assert_eq!(grammar.lexed_line_count(), 100);
}

/// A `/*` changes the colours of every line below it. Read a part at a time, with more edits in between, they end as those of
/// the whole text.
#[test]
fn colours_read_a_part_at_a_time_end_as_those_of_the_whole_text() {
    let texts = [
        ("source.rust", ["fn a(b: u8) {", "    /* one", " two */ let b = \"c\";", "}", "", "let d = r#\"", "\"#;", "// e"]),
        ("source.hidl", ["fn a(b) {", "    /* one", " two */ let b = \"c\";", "}", "", "let { d, e } = f(b);", "for g in d { a(g); }", "// h"]),
    ];
    let mut seed = 7_u64;
    let mut random = |below: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % below
    };
    for (scope, pieces) in texts {
        let mut grammar = LanguageRegistry::new().textmate_for_scope(scope).expect(scope);
        let mut whole = grammar.clone();
        let mut lines: Vec<&str> = (0..200).map(|_| pieces[random(pieces.len())]).collect();
        grammar.read_window(&lines, 0, lines.len());
        let (mut left, mut compared) = (0, 0);
        for step in 1..600 {
            let start_line = random(lines.len());
            let old_end_line = (start_line + random(3)).min(lines.len() - 1);
            let new: Vec<_> = (0..1 + random(3)).map(|_| pieces[random(pieces.len())]).collect();
            let edit = TextEdit { start_line, old_end_line, new_end_line: start_line + new.len() - 1 };
            lines.splice(start_line..=old_end_line, new);
            grammar.read_edit_fast(&lines, step, edit, start_line + random(20));
            left += usize::from(grammar.first_behind().is_some());
            if random(3) == 0 {
                grammar.read_behind(&lines, 1 + random(10));
            }
            if random(4) != 0 {
                continue;
            }
            while grammar.read_behind(&lines, 1 + random(30)).is_some() {}
            whole.read_window(&lines, step, lines.len());
            assert_eq!(grammar.lexed_line_count(), lines.len());
            for line in 0..lines.len() {
                assert_eq!(grammar.span_at(line), whole.span_at(line), "{scope}, line {line} after step {step}");
            }
            compared += 1;
        }
        assert!(left > 50 && compared > 50, "{scope} {left} {compared}");
    }
}

#[test]
fn a_key_that_opens_a_comment_reads_as_many_lines_in_a_text_of_any_length() {
    for scope in ["source.rust", "source.hidl"] {
        for count in [1_000, 20_000] {
            let mut lines = vec!["let a = 1;"; count];
            let mut grammar = LanguageRegistry::new().textmate_for_scope(scope).expect(scope);
            grammar.read_window(&lines, 1, count);
            let edit = TextEdit { start_line: 100, old_end_line: 100, new_end_line: 100 };
            lines[100] = "let ab = 1;";
            assert_eq!(grammar.read_edit_fast(&lines, 2, edit, 160), 1, "{scope}");
            lines[100] = "/* let a = 1;";
            assert_eq!(grammar.read_edit_fast(&lines, 3, edit, 160), 60, "{scope}");
            assert_eq!(grammar.read_behind(&lines, 50), Some(160..210), "{scope}");
            // Closed again, only what was read as a comment is read once more, and one line that says so.
            lines[100] = "let a = 1;";
            let mut read = grammar.read_edit_fast(&lines, 4, edit, 160);
            while let Some(lines) = grammar.read_behind(&lines, 50) {
                read += lines.len();
            }
            assert!(read <= 111, "{scope} {read}");
        }
    }
}

/// Characters of two, three and four bytes stand anywhere in a line, also right behind an operator, in the middle of a word and where a
/// text or a comment never ends. The bytes of some of them look like white space of their own.
#[test]
fn a_character_of_several_bytes_breaks_no_line() {
    use Language::*;
    let languages = [
        Hidl, Rust, CSharp, Wgsl, Slang, Markdown, Json, Toml, Python, JavaScript, TypeScript, D, Xml, Html, Css, Shell, Ini, Diff,
    ];
    let lines = [
        "let a1 = b.c(1.5e3, 'x') == \"t{d}e\" /* f */; // g",
        "# include <a> #b @c $d `e ${f} g`",
        "<a b=\"c\" d='e'>&f;</a><!-- g --> <![CDATA[h]]>",
        "```rust ~~~ - [ ] **a** _b_ `c` [d](e) 1. f",
        "@@ -1,2 +3,4 @@ a",
        "a: \"b\" [c] 0x1F #fff 2px !d %e r#\"f\"# $\"{g}\"",
    ];
    for language in languages {
        let highlighter = Highlighter::new(language).with_fence_delegation(true);
        for line in lines {
            for (at, _) in line.char_indices().chain([(line.len(), ' ')]) {
                for odd in ["\u{e0}", "\u{c5}", "\u{a0}", "\u{2026}", "\u{2192}", "\u{ff08}", "\u{1f600}"] {
                    let whole = format!("{}{odd}{}", &line[..at], &line[at..]);
                    let cut = format!("{}{odd}", &line[..at]);
                    let read = highlighter.highlight(&format!("{whole}\n{cut}\n{whole}"));
                    for (text, spans) in [&whole, &cut, &whole].into_iter().zip(&read.lines) {
                        let whole_characters = spans.iter().all(|span| text.get(span.start..span.start + span.length).is_some());
                        assert!(whole_characters, "{language:?} {text:?} {spans:?}");
                    }
                }
            }
        }
    }
}
