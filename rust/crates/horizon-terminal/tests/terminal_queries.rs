//! Terminal VT query/response, OSC 52 safety, line drawing/tabs/bell, and C1 terminator tests:
//! the C# `TerminalQueriesTests` and query/control cases of `TerminalScreenTests`.

use horizon_terminal::{ScreenColors, ScreenEvent, Terminal, vt_queries};

fn asked(term: &mut Terminal, question: &str) -> String {
    let _ = term.take_responses();
    term.feed_str(question);
    term.take_responses()
}

#[test]
fn private_and_ansi_modes_report_set_reset_or_unknown() {
    let mut term = Terminal::new(20, 5);
    assert_eq!(asked(&mut term, "\x1b[?2004$p"), "\x1b[?2004;2$y");
    term.feed_str("\x1b[?2004h");
    assert_eq!(asked(&mut term, "\x1b[?2004$p"), "\x1b[?2004;1$y");
    assert_eq!(asked(&mut term, "\x1b[?25$p"), "\x1b[?25;1$y");
    assert_eq!(asked(&mut term, "\x1b[?31337$p"), "\x1b[?31337;0$y");
    assert_eq!(asked(&mut term, "\x1b[4$p"), "\x1b[4;2$y");
    term.feed_str("\x1b[4h");
    assert_eq!(asked(&mut term, "\x1b[4$p"), "\x1b[4;1$y");
    assert_eq!(asked(&mut term, "\x1b[20$p"), "\x1b[20;2$y");
    assert_eq!(asked(&mut term, "\x1b[99$p"), "\x1b[99;0$y");
}

#[test]
fn synchronized_output_mode_2026_is_tracked_and_reported() {
    let mut term = Terminal::new(20, 5);
    assert!(!term.synchronized_output());
    term.feed_str("\x1b[?2026h");
    assert!(term.synchronized_output());
    assert_eq!(asked(&mut term, "\x1b[?2026$p"), "\x1b[?2026;1$y");
    term.feed_str("\x1b[?2026l");
    assert!(!term.synchronized_output());
    assert_eq!(asked(&mut term, "\x1b[?2026$p"), "\x1b[?2026;2$y");
}

#[test]
fn osc_color_queries_reply_with_screen_colors() {
    let mut colors = ScreenColors {
        foreground: [255, 255, 255],
        background: [255, 0, 128],
        cursor: [16, 32, 64],
        ..ScreenColors::default()
    };
    colors.ansi[1] = [0, 255, 0];

    let mut term = Terminal::new(20, 5);
    term.set_colors(colors);

    assert_eq!(asked(&mut term, "\x1b]11;?\x1b\\"), "\x1b]11;rgb:ffff/0000/8080\x1b\\");
    assert_eq!(asked(&mut term, "\x1b]10;?\x07"), "\x1b]10;rgb:ffff/ffff/ffff\x1b\\");
    assert_eq!(asked(&mut term, "\x1b]12;?\x1b\\"), "\x1b]12;rgb:1010/2020/4040\x1b\\");
    assert_eq!(asked(&mut term, "\x1b]4;1;?\x1b\\"), "\x1b]4;1;rgb:0000/ffff/0000\x1b\\");
    // Malformed extra segment must not match index 1
    assert_eq!(asked(&mut term, "\x1b]4;1;junk;?\x1b\\"), "");
    assert_eq!(asked(&mut term, "\x1b]4;999;?\x1b\\"), "");
}

#[test]
fn decrqss_answers_cursor_shape_sgr_margins_and_unknown() {
    let mut term = Terminal::new(20, 5);
    // Default cursor shape (0) reports 1
    assert_eq!(asked(&mut term, "\x1bP$q q\x1b\\"), "\x1bP1$r1 q\x1b\\");
    term.feed_str("\x1b[5 q");
    assert_eq!(asked(&mut term, "\x1bP$q q\x1b\\"), "\x1bP1$r5 q\x1b\\");
    assert_eq!(asked(&mut term, "\x1bP$qm\x1b\\"), "\x1bP1$r0m\x1b\\");
    assert_eq!(asked(&mut term, "\x1bP$qr\x1b\\"), "\x1bP1$r1;5r\x1b\\");
    // Custom scroll region
    term.feed_str("\x1b[2;4r");
    assert_eq!(asked(&mut term, "\x1bP$qr\x1b\\"), "\x1bP1$r2;4r\x1b\\");
    assert_eq!(asked(&mut term, "\x1bP$qz\x1b\\"), "\x1bP0$r\x1b\\");
    // C1 ST terminator (0x9C) works for DECRQSS
    let _ = term.take_responses();
    term.feed(b"\x1bP$q q\x9c");
    assert_eq!(term.take_responses(), "\x1bP1$r5 q\x1b\\");
}

#[test]
fn cursor_status_attributes_and_kitty_queries_answer() {
    let mut term = Terminal::new(20, 6);
    term.feed_str("\x1b[2;5r\x1b[?6h\x1b[2;4H");
    assert_eq!(asked(&mut term, "\x1b[6n"), "\x1b[2;4R");
    assert_eq!(asked(&mut term, "\x1b[?6n"), "\x1b[?3;4R");
    assert_eq!(asked(&mut term, "\x1b[5n"), "\x1b[0n");
    assert_eq!(asked(&mut term, "\x1b[c"), "\x1b[?62;22c");
    assert_eq!(asked(&mut term, "\x1b[>c"), "\x1b[>1;10;0c");
    assert_eq!(asked(&mut term, "\x1b[>q"), "\x1bP>|Horizon 1.0\x1b\\");
    term.feed_str("\x1b[>3u");
    assert_eq!(asked(&mut term, "\x1b[?u"), "\x1b[?3u");
    term.feed_str("\x1b[<u");
    assert_eq!(asked(&mut term, "\x1b[?u"), "\x1b[?0u");
}

#[test]
fn osc52_emits_valid_writes_and_never_reads_or_replies() {
    let mut term = Terminal::new(20, 5);
    // "yanked line" in base64
    term.feed_str("\x1b]52;c;eWFua2VkIGxpbmU=\x07");
    let events = term.take_events();
    assert_eq!(events, [ScreenEvent::Clipboard("yanked line".to_owned())]);
    assert_eq!(term.take_responses(), "");

    // Read queries ("?" and trimmed " ? ") are never answered and emit nothing
    for query in ["\x1b]52;c;?\x07", "\x1b]52;c; ? \x1b\\", "\x1b]52;p;?\x07"] {
        term.feed_str(query);
        assert_eq!(term.take_responses(), "", "{query:?}");
        assert!(term.take_events().is_empty(), "{query:?}");
    }

    // Invalid base64, impossible length (mod 4 == 1), missing separator, invalid UTF-8
    for bad in [
        "\x1b]52;c;!!!\x07",
        "\x1b]52;c;a\x07",
        "\x1b]52;c\x07",
        "\x1b]52;c;//8=\x07",
    ] {
        term.feed_str(bad);
        assert!(term.take_events().is_empty(), "{bad:?}");
        assert_eq!(term.take_responses(), "", "{bad:?}");
    }

    // Direct helper check
    assert_eq!(vt_queries::parse_osc52_write("c;"), Some(String::new()));
    assert_eq!(vt_queries::parse_osc52_write("c;?"), None);
    assert_eq!(vt_queries::parse_osc52_write("c;aGVsbG8="), Some("hello".to_owned()));
}

#[test]
fn line_drawing_tabs_and_bell_work() {
    let mut term = Terminal::new(20, 2);
    term.feed_str("\x1b(0lqk\x1b(B\ta\x07");

    let row0 = &term.grid()[0];
    let box_chars: String = row0.cells[..3].iter().map(|c| c.ch).collect();
    assert_eq!(box_chars, "┌─┐");
    assert_eq!(term.cell(8, 0).unwrap().ch, 'a');
    assert_eq!(term.take_events(), [ScreenEvent::Bell]);

    // Shift-out to G1 line drawing and back
    term.feed_str("\x1b)0\x0eq\x0fq");
    assert_eq!(term.cell(9, 0).unwrap().ch, '─');
    assert_eq!(term.cell(10, 0).unwrap().ch, 'q');
}

#[test]
fn c1_st_regression_preserves_utf8_and_terminates_controls() {
    let mut term = Terminal::new(20, 3);
    // OSC 0 containing UTF-8 'Ü' (0xC3 0x9C) must not terminate early
    term.feed(b"\x1b]0;a\xc3\x9cb\x1b\\X");
    assert_eq!(term.title(), "aÜb");
    assert_eq!(term.cell(0, 0).unwrap().ch, 'X');

    // In-flight CSI aborted by C1 0x9C leaves parser back in Ground
    term.feed(b"\x1b[31\x9cY");
    assert_eq!(term.cell(1, 0).unwrap().ch, 'Y');
}
