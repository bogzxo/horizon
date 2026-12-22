use horizon_terminal::Terminal;

fn feed_chunks(term: &mut Terminal, bytes: &[u8], split_every: usize) {
    if split_every == 0 {
        term.feed(bytes);
        return;
    }
    for chunk in bytes.chunks(split_every) {
        term.feed(chunk);
    }
}

fn cell_chars(term: &Terminal, row: usize, cols: usize) -> Vec<char> {
    (0..cols)
        .map(|x| term.cell(x, row).map(|c| c.ch).unwrap_or(' '))
        .collect()
}

#[test]
fn malformed_utf8_overlong_surrogate_and_out_of_range_emit_replacement_without_overlong_ascii() {
    // C# Pass5TerminalTests.VtParser_rejects_overlong_surrogate_and_out_of_range_utf8_and_reprocesses_interrupting_bytes
    let mut t = Terminal::new(16, 2);
    // Overlong 2-byte '/' (0xC0 0xAF), overlong 3-byte (0xE0 0x80 0xAF), overlong 4-byte (0xF0 0x80 0x80 0xAF)
    t.feed(&[0xC0, 0xAF, 0xE0, 0x80, 0xAF, 0xF0, 0x80, 0x80, 0xAF]);
    let chars = cell_chars(&t, 0, 3);
    assert_eq!(chars, vec!['\u{FFFD}', '\u{FFFD}', '\u{FFFD}']);
    assert!(!t.text().contains('/'));

    // UTF-16 surrogate U+D800 (0xED 0xA0 0x80) and > U+10FFFF (0xF4 0x90 0x80 0x80)
    let mut t = Terminal::new(16, 2);
    t.feed(&[0xED, 0xA0, 0x80, 0xF4, 0x90, 0x80, 0x80]);
    let chars = cell_chars(&t, 0, 2);
    assert_eq!(chars, vec!['\u{FFFD}', '\u{FFFD}']);
}

#[test]
fn malformed_utf8_truncated_sequence_is_reprocessed_and_split_across_chunks() {
    // C# same reference case: truncated 3-byte sequence interrupted by ASCII 'A' and then ESC [31m 'B'
    let bytes = [0xE2, 0x82, b'A', 0xE2, 0x1B, b'[', b'3', b'1', b'm', b'B'];
    for split in 1..=bytes.len() {
        let mut t = Terminal::new(8, 2);
        feed_chunks(&mut t, &bytes, split);
        let chars = cell_chars(&t, 0, 4);
        assert_eq!(
            chars,
            vec!['\u{FFFD}', 'A', '\u{FFFD}', 'B'],
            "split={split}"
        );
        assert_eq!(
            t.cell(3, 0).unwrap().style.foreground,
            horizon_terminal::TerminalColor::indexed(1),
            "CSI after interrupted UTF-8 must still be parsed (split={split})"
        );
    }
}

#[test]
fn utf8_boundary_scalars_are_accepted() {
    // C# same reference case: U+0800, U+D7FF, U+10FFFF
    let mut t = Terminal::new(8, 2);
    t.feed(&[0xE0, 0xA0, 0x80, 0xED, 0x9F, 0xBF, 0xF4, 0x8F, 0xBF, 0xBF]);
    assert_eq!(t.cell(0, 0).unwrap().ch, '\u{0800}');
    assert_eq!(t.cell(1, 0).unwrap().ch, '\u{D7FF}');
    assert_eq!(t.cell(2, 0).unwrap().ch, '\u{10FFFF}');
}

#[test]
fn osc_7bit_and_c1_st_terminators_work_across_arbitrary_chunks() {
    // C# Pass5TerminalTests.VtParser_handles_7bit_and_C1_string_terminators_across_chunks_for_OSC_DCS_and_SOS_PM_APC
    // OSC with UTF-8 'Ü' (0xC3 0x9C in UTF-8 bytes, contains 0x9C) must NOT terminate early; ended by split 7-bit ESC \
    let bytes = [0x1B, b']', b'0', b';', 0xC3, 0x9C, 0x1B, b'\\', b'A'];
    for split in 1..=bytes.len() {
        let mut t = Terminal::new(8, 2);
        feed_chunks(&mut t, &bytes, split);
        assert_eq!(t.title(), "Ü", "split={split}");
        assert_eq!(
            t.cell(0, 0).unwrap().ch,
            'A',
            "print after OSC ST (split={split})"
        );
    }

    // OSC ended by C1 ST (0x9C) across chunk boundary
    let bytes = [0x1B, b']', b'2', b';', b'o', b'k', 0x9C, b'B'];
    for split in 1..=bytes.len() {
        let mut t = Terminal::new(8, 2);
        feed_chunks(&mut t, &bytes, split);
        assert_eq!(t.title(), "ok", "split={split}");
        assert_eq!(t.cell(0, 0).unwrap().ch, 'B', "split={split}");
    }
}

#[test]
fn dcs_sos_pm_apc_7bit_and_c1_st_terminators_work_across_arbitrary_chunks() {
    // DCS ended by split 7-bit ESC \ (must not emit spurious escape / must print next char)
    let bytes = [0x1B, b'P', b'$', b'q', b'r', 0x1B, b'\\', b'C'];
    for split in 1..=bytes.len() {
        let mut t = Terminal::new(8, 2);
        feed_chunks(&mut t, &bytes, split);
        assert_eq!(t.cell(0, 0).unwrap().ch, 'C', "split={split}");
        assert_eq!(
            t.text().trim_end(),
            "C",
            "no spurious chars (split={split})"
        );
    }

    // DCS ended by C1 ST (0x9C) - generic DCS body, not Sixel/DECRQSS specific.
    let bytes = [0x1B, b'P', b'!', b'p', b'x', b'y', 0x9C, b'D'];
    for split in 1..=bytes.len() {
        let mut t = Terminal::new(8, 2);
        feed_chunks(&mut t, &bytes, split);
        assert_eq!(t.cell(0, 0).unwrap().ch, 'D', "split={split}");
        assert_eq!(
            t.text().trim_end(),
            "D",
            "no spurious chars (split={split})"
        );
    }

    // SOS (ESC X), PM (ESC ^), APC (ESC _) ended by split ESC \ and C1 0x9C
    let bytes = [
        0x1B, b'_', b'i', b'g', b'n', b'o', b'r', b'e', 0x1B, b'\\', b'E', 0x1B, b'^', b'p', b'm',
        0x9C, b'F', 0x1B, b'X', b's', b'o', b's', 0x1B, b'\\', b'G',
    ];
    for split in 1..=bytes.len() {
        let mut t = Terminal::new(8, 2);
        feed_chunks(&mut t, &bytes, split);
        assert_eq!(cell_chars(&t, 0, 3), vec!['E', 'F', 'G'], "split={split}");
    }
}
