//! What programs write coloured by rules: the shipped ones, a plugin's, and the colouring of the rows on screen laid
//! over plain cells only. These are the C# `TerminalOutputTests` and what they leave to the view of the C# terminal.

use horizon_terminal::output_rules::{
    code_letter, output_ink, OutputColouring, OutputColour, OutputHighlighter, OutputInk, OutputRule, DIM_MIX, UNDERLINE,
};
use horizon_terminal::{Attributes, CellStyle, Terminal, TerminalColor};

fn codes(line: &str, highlighter: &OutputHighlighter) -> String {
    highlighter.colour_text(line).into_iter().map(code_letter).collect()
}

fn under(line: &str, word: &str, highlighter: &OutputHighlighter) -> String {
    let at = line.find(word).expect("the word is in the line");
    let from = line[..at].chars().count();
    codes(line, highlighter).chars().skip(from).take(word.chars().count()).collect()
}

fn shipped() -> OutputHighlighter {
    OutputHighlighter::new()
}

#[test]
fn errors_warnings_and_what_went_well_have_their_colours() {
    let h = shipped();
    assert_eq!(under("build Error in 3 files", "Error", &h), "rrrrr");
    assert_eq!(under("warning: unused", "warning", &h), "yyyyyyy");
    assert_eq!(under("tests passed", "passed", &h), "gggggg");
    assert_eq!(under("build Error in 3 files", "3", &h), "m");
    assert_eq!(under("took 120ms", "120ms", &h), "mmmmm");
}

#[test]
fn a_diff_is_coloured_by_the_line() {
    let h = shipped();
    assert_eq!(codes("+ added!", &h), "gggggggg");
    assert_eq!(codes("- gone!!", &h), "rrrrrrrr");
    assert_eq!(&codes("--- ", &h)[..4], "....");
    assert_eq!(under("@@ -1,2 +1,3 @@ fn", "@@ -1,2 +1,3 @@", &h), "ccccccccccccccc");
}

#[test]
fn a_file_header_of_a_diff_is_not_an_added_or_removed_line() {
    let h = shipped();
    assert!(!codes("+++ b/src/lib.rs", &h).starts_with('g'));
    assert!(!codes("--- a/src/lib.rs", &h).starts_with('r'));
}

#[test]
fn paths_and_urls_are_underlined_and_a_stack_frame_is_dim() {
    let h = shipped();
    let line = r"   at Thing.Do() in C:\src\Thing.cs:42";
    assert_eq!(under(line, "at", &h), "dd");
    assert_eq!(under(line, r"C:\src\Thing.cs:42", &h), "CCCCCCCCCCCCCCCCCC");
    assert_eq!(under("see https://dusk.dev/x now", "https://dusk.dev/x", &h), "BBBBBBBBBBBBBBBBBB");
}

#[test]
fn a_json_key_is_coloured() {
    assert_eq!(under(r#"  "name": "dusk","#, r#""name""#, &shipped()), "cccccc");
}

#[test]
fn a_plugins_rule_goes_over_the_shipped_ones() {
    let mut h = shipped();
    let version = h.version();
    h.add(OutputRule::new("ticket", r"\bDUSK-\d+\b", OutputColour::Yellow, true, false).unwrap());
    assert_ne!(version, h.version());
    assert_eq!(under("fixes DUSK-123 today", "DUSK-123", &h), "YYYYYYYY");
    assert_eq!(OutputColour::from_name("CYAN"), OutputColour::Cyan);
    assert_eq!(OutputColour::from_name("chartreuse"), OutputColour::None);
}

#[test]
fn a_rule_added_with_a_name_there_is_replaces_it_and_goes_last() {
    let mut h = shipped();
    let count = h.rules().len();
    h.add(OutputRule::new("error", r"\bBOOM\b", OutputColour::Magenta, false, false).unwrap());
    assert_eq!(h.rules().len(), count);
    assert_eq!(h.rules().last().map(|rule| rule.name.as_str()), Some("error"));
    // the shipped error rule is gone
    assert_eq!(under("an error and a BOOM", "error", &h), ".....");
    assert_eq!(under("an error and a BOOM", "BOOM", &h), "mmmm");
}

#[test]
fn a_later_rule_goes_over_an_earlier_one() {
    let h = shipped();
    // the number inside a timestamp, the path rule over what is in it
    assert_eq!(under("at 2026-12-20 15:10:24Z done", "2026-12-20 15:10:24Z", &h), "bbbbbbbbbbbbbbbbbbbb");
    // the word `error` is red even in a path's folder name, because the path rule goes after and is cyan underlined
    let line = "open ./error/log.txt now";
    assert_eq!(under(line, "./error/log.txt", &h), "CCCCCCCCCCCCCCC");
}

#[test]
fn the_names_a_plugin_uses_for_a_colour() {
    for (name, colour) in [
        ("red", OutputColour::Red),
        ("error", OutputColour::Red),
        ("green", OutputColour::Green),
        ("success", OutputColour::Green),
        ("yellow", OutputColour::Yellow),
        ("warning", OutputColour::Yellow),
        ("blue", OutputColour::Blue),
        ("link", OutputColour::Blue),
        ("magenta", OutputColour::Magenta),
        ("purple", OutputColour::Magenta),
        ("cyan", OutputColour::Cyan),
        ("dim", OutputColour::Dim),
    ] {
        assert_eq!(OutputColour::from_name(name), colour, "{name}");
    }
    let rule = OutputRule::new("x", "x", OutputColour::Cyan, true, false).unwrap();
    assert_eq!(rule.code(), OutputColour::Cyan as u8 | UNDERLINE);
}

#[test]
fn a_pattern_that_is_not_one_is_an_error_and_not_a_rule() {
    assert!(OutputRule::new("bad", "(", OutputColour::Red, false, false).is_err());
    assert!(OutputRule::new("bad", "[a-", OutputColour::Red, false, false).is_err());
}

#[test]
fn a_pattern_that_never_ends_colours_nothing_and_the_others_still_do() {
    let mut h = shipped();
    h.add(OutputRule::new("slow", r"(a*)*b", OutputColour::Red, false, false).unwrap());
    let line = format!("{} error", "a".repeat(80));
    assert_eq!(under(&line, "error", &h), "rrrrr");
}

#[test]
fn a_very_long_line_is_coloured_without_a_deep_stack() {
    let h = shipped();
    let line = format!("{} error", "word ".repeat(3000));
    let codes = h.colour_text(&line);
    assert_eq!(codes.len(), line.chars().count());
    assert_eq!(code_letter(*codes.last().unwrap()), 'r');
}

#[test]
fn an_empty_row_has_no_codes() {
    assert!(shipped().colour_text("").is_empty());
    let mut codes = [9u8; 4];
    shipped().colour(&[], &mut codes);
    assert_eq!(codes, [9, 9, 9, 9]);
}

#[test]
fn the_ink_of_a_cell_is_kept_where_the_program_said_a_colour() {
    let plain = CellStyle::default();
    let red_code = OutputColour::Red as u8;
    assert_eq!(output_ink(red_code, &plain), OutputInk::Ansi(1));
    assert_eq!(output_ink(OutputColour::Cyan as u8 | UNDERLINE, &plain), OutputInk::Ansi(6));
    assert_eq!(output_ink(OutputColour::Dim as u8, &plain), OutputInk::Dim);
    assert_eq!(output_ink(0, &plain), OutputInk::Keep);
    assert!((0.0..1.0).contains(&DIM_MIX));

    let coloured = CellStyle {
        foreground: TerminalColor::indexed(2),
        ..CellStyle::default()
    };
    assert_eq!(output_ink(red_code, &coloured), OutputInk::Keep);

    let inverse = CellStyle {
        attributes: Attributes::INVERSE,
        ..CellStyle::default()
    };
    assert_eq!(output_ink(red_code, &inverse), OutputInk::Keep);
}

fn feed(terminal: &mut Terminal, text: &str) {
    terminal.feed_str(text);
}

#[test]
fn a_view_colours_what_a_program_left_plain_and_nothing_on_the_alternate_screen() {
    let h = shipped();
    let mut terminal = Terminal::new(40, 6);
    let mut colouring = OutputColouring::new();
    feed(&mut terminal, "one error\r\n\u{1b}[32mtwo error\u{1b}[0m\r\n");
    colouring.update(&terminal, Some(&h), terminal.scrollback_len());
    assert_eq!(colouring.codes_text(0), "....rrrrr");
    // the codes are there for the second row as well, the paint leaves them off where the program said a colour
    assert_eq!(colouring.codes_text(1), "....rrrrr");
    let green = terminal.cell(4, 1).unwrap();
    assert_eq!(output_ink(colouring.code_at(terminal.scrollback_len() + 1, 4), &green.style), OutputInk::Keep);
    let plain = terminal.cell(4, 0).unwrap();
    assert_eq!(output_ink(colouring.code_at(terminal.scrollback_len(), 4), &plain.style), OutputInk::Ansi(1));

    feed(&mut terminal, "\u{1b}[?1049h");
    colouring.update(&terminal, Some(&h), terminal.scrollback_len());
    assert_eq!(colouring.codes_text(0), "");
    assert_eq!(colouring.code_at(0, 4), 0);

    feed(&mut terminal, "\u{1b}[?1049l");
    colouring.update(&terminal, Some(&h), terminal.scrollback_len());
    assert_eq!(colouring.codes_text(0), "....rrrrr");
}

#[test]
fn a_view_with_no_highlighter_colours_nothing() {
    let mut terminal = Terminal::new(20, 3);
    let mut colouring = OutputColouring::new();
    feed(&mut terminal, "an error\r\n");
    colouring.update(&terminal, None, terminal.scrollback_len());
    assert_eq!(colouring.codes_text(0), "");
}

#[test]
fn a_row_is_coloured_again_when_its_text_changes() {
    let h = shipped();
    let mut terminal = Terminal::new(30, 3);
    let mut colouring = OutputColouring::new();
    feed(&mut terminal, "all fine");
    colouring.update(&terminal, Some(&h), 0);
    assert_eq!(colouring.codes_text(0), "");
    feed(&mut terminal, "\rall failed");
    colouring.update(&terminal, Some(&h), 0);
    assert_eq!(colouring.codes_text(0), "....rrrrrr");
    feed(&mut terminal, "\r\u{1b}[2Kfine again");
    colouring.update(&terminal, Some(&h), 0);
    assert_eq!(colouring.codes_text(0), "");
}

#[test]
fn rows_are_coloured_again_when_the_rules_change() {
    let mut h = shipped();
    let mut terminal = Terminal::new(30, 3);
    let mut colouring = OutputColouring::new();
    feed(&mut terminal, "ticket DUSK-7");
    colouring.update(&terminal, Some(&h), 0);
    // the 7 is a number
    assert_eq!(colouring.codes_text(0), "............m");
    h.add(OutputRule::new("ticket", r"\bDUSK-\d+\b", OutputColour::Yellow, true, false).unwrap());
    colouring.update(&terminal, Some(&h), 0);
    assert_eq!(colouring.codes_text(0), ".......YYYYYY");
    assert!(h.remove("ticket"));
    assert!(!h.remove("ticket"));
    colouring.update(&terminal, Some(&h), 0);
    assert_eq!(colouring.codes_text(0), "............m");
}

#[test]
fn a_wide_letter_takes_two_cells_and_the_colours_stay_on_their_cells() {
    let h = shipped();
    let mut terminal = Terminal::new(30, 3);
    let mut colouring = OutputColouring::new();
    feed(&mut terminal, "日本 error");
    colouring.update(&terminal, Some(&h), 0);
    // two wide letters are four cells, a space, then the word
    assert_eq!(colouring.codes_text(0), ".....rrrrr");
}

#[test]
fn scrolled_rows_are_coloured_by_their_place_in_the_terminal() {
    let h = shipped();
    let mut terminal = Terminal::new(20, 3);
    let mut colouring = OutputColouring::new();
    for n in 0..6 {
        feed(&mut terminal, &format!("line {n} failed\r\n"));
    }
    assert!(terminal.scrollback_len() > 0);
    // looking at the top of the scrollback, the first row on screen is the terminal's first row
    colouring.update(&terminal, Some(&h), 0);
    assert_eq!(colouring.codes_text(0), ".....m.rrrrrr");
    assert_eq!(colouring.code_at(0, 7) & 0x0F, OutputColour::Red as u8);
    assert_eq!(colouring.code_at(terminal.total_rows() + 4, 0), 0);
}
