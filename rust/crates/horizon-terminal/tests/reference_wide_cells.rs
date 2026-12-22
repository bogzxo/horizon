use horizon_terminal::{Terminal, TerminalColor};

fn assert_no_orphaned_wide_cells(term: &Terminal) {
    for y in 0..term.rows() {
        let row = &term.grid()[y];
        for x in 0..row.cells.len() {
            let cell = &row.cells[x];
            let wide = cell.is_wide();
            let cont = cell.is_continuation();
            assert!(
                !(wide && cont),
                "cell ({x},{y}) cannot be both wide and continuation"
            );
            if wide {
                assert!(
                    x + 1 < row.cells.len(),
                    "orphaned wide at right edge ({x},{y})"
                );
                assert!(
                    row.cells[x + 1].is_continuation(),
                    "wide at ({x},{y}) missing continuation"
                );
            }
            if cont {
                assert!(x > 0, "orphaned continuation at left edge ({x},{y})");
                assert!(
                    row.cells[x - 1].is_wide(),
                    "continuation at ({x},{y}) missing wide lead"
                );
            }
        }
    }
    // also check scrollback rows for structural integrity
    for (i, row) in term.scrollback().iter().enumerate() {
        for x in 0..row.cells.len() {
            let cell = &row.cells[x];
            let wide = cell.is_wide();
            let cont = cell.is_continuation();
            assert!(
                !(wide && cont),
                "scrollback row {i} cell ({x}) both wide+continuation"
            );
            if wide {
                assert!(
                    x + 1 < row.cells.len(),
                    "scrollback row {i} orphaned wide at right edge ({x})"
                );
                assert!(
                    row.cells[x + 1].is_continuation(),
                    "scrollback row {i} wide missing continuation ({x})"
                );
            }
            if cont {
                assert!(
                    x > 0,
                    "scrollback row {i} orphaned continuation at left edge"
                );
                assert!(
                    row.cells[x - 1].is_wide(),
                    "scrollback row {i} continuation missing wide lead ({x})"
                );
            }
        }
    }
}

#[test]
fn erase_in_line_clears_orphaned_wide_halves() {
    // EL 0 starting on continuation half of '中' (cols 1..2 in "a中b")
    let mut term = Terminal::new(8, 2);
    term.feed_str("a中b");
    term.feed_str("\u{1b}[1;3H\u{1b}[0K"); // row 1 col 3 (1-based) = continuation half
    assert_no_orphaned_wide_cells(&term);
    assert_eq!(term.cell(0, 0).unwrap().ch, 'a');
    assert_eq!(term.cell(1, 0).unwrap().ch, ' ');
    assert_eq!(term.cell(2, 0).unwrap().ch, ' ');

    // EL 1 ending on wide half of '中'
    let mut term = Terminal::new(8, 2);
    term.feed_str("a中b");
    term.feed_str("\u{1b}[1;2H\u{1b}[1K"); // col 2 = wide half
    assert_no_orphaned_wide_cells(&term);
    assert_eq!(term.cell(2, 0).unwrap().ch, ' ');
    assert_eq!(term.cell(3, 0).unwrap().ch, 'b');
}

#[test]
fn erase_chars_insert_delete_clear_orphaned_halves() {
    // ECH splits both boundaries: "中中" then erase 2 at col 1 (1-based col 2)
    let mut term = Terminal::new(8, 2);
    term.feed_str("中中");
    term.feed_str("\u{1b}[1;2H\u{1b}[2X");
    assert_no_orphaned_wide_cells(&term);
    for x in 0..4 {
        assert_eq!(term.cell(x, 0).unwrap().ch, ' ', "col {x} should be erased");
    }

    // ICH at continuation half splits wide char and drops orphan at right edge
    let mut term = Terminal::new(5, 2);
    term.feed_str("a中中"); // a(0) 中(1,2) 中(3,4)
    term.feed_str("\u{1b}[1;3H\u{1b}[1@"); // insert at col 3 = continuation half
    assert_no_orphaned_wide_cells(&term);
    assert_eq!(term.cell(0, 0).unwrap().ch, 'a');
    assert_eq!(term.cell(1, 0).unwrap().ch, ' ');
    assert_eq!(term.cell(4, 0).unwrap().ch, ' ');

    // DCH deletes across wide boundaries
    let mut term = Terminal::new(6, 2);
    term.feed_str("中中x"); // 中(0,1) 中(2,3) x(4)
    term.feed_str("\u{1b}[1;2H\u{1b}[2P"); // delete 2 at col 2 (wide half boundary)
    assert_no_orphaned_wide_cells(&term);
    assert_eq!(term.cell(0, 0).unwrap().ch, ' ');
    assert_eq!(term.cell(1, 0).unwrap().ch, ' ');
    assert_eq!(term.cell(2, 0).unwrap().ch, 'x');
}

#[test]
fn overwrite_and_insert_mode_do_not_leave_orphans() {
    // Overwrite at continuation half / right edge wrap
    let mut term = Terminal::new(4, 2);
    term.feed_str("ab中"); // a b 中(2,3)
    term.feed_str("\u{1b}[1;4H你"); // cursor on continuation half, write wide char
    assert_no_orphaned_wide_cells(&term);
    // should have wrapped cleanly
    let text = term.text();
    assert!(text.contains('你'), "wide char should be present: {text:?}");
    assert!(
        !term.cell(2, 0).unwrap().is_continuation(),
        "replaced continuation should not remain orphaned"
    );

    // Insert mode at continuation half
    let mut term = Terminal::new(5, 2);
    term.feed_str("a中b");
    term.feed_str("\u{1b}[4h"); // insert mode
    term.feed_str("\u{1b}[1;3HZ"); // insert at continuation half
    assert_no_orphaned_wide_cells(&term);
    assert_eq!(term.cell(1, 0).unwrap().ch, ' ');
    assert_eq!(term.cell(2, 0).unwrap().ch, 'Z');
}

#[test]
fn erase_in_display_clears_orphaned_wide_halves() {
    let mut term = Terminal::new(8, 2);
    term.feed_str("a中b\r\ncd");
    term.feed_str("\u{1b}[1;3H\u{1b}[0J"); // ED 0 from continuation half
    assert_no_orphaned_wide_cells(&term);
    assert_eq!(term.text(), "a\n");

    let mut term = Terminal::new(8, 2);
    term.feed_str("ab\r\nc中d");
    term.feed_str("\u{1b}[2;2H\u{1b}[1J"); // ED 1 ending on wide half row 2 col 2
    assert_no_orphaned_wide_cells(&term);
    assert_eq!(term.cell(2, 1).unwrap().ch, ' ');
    assert_eq!(term.cell(3, 1).unwrap().ch, 'd');
}

#[test]
fn resize_shrink_reflows_and_preserves_cursor_row() {
    // C# Resize_shrink_preserves_cursor_row_when_non_blank_lines_exist_below
    let mut term = Terminal::new(10, 5);
    term.feed_str("line0\r\nline1\r\nline2\r\nline3\r\nline4");
    term.feed_str("\u{1b}[4;3H"); // row 4 col 3 (1-based) -> (2,3)
    assert_eq!((term.cursor_x(), term.cursor_y()), (2, 3));

    term.resize(10, 3);
    assert_eq!(term.scrollback_len(), 2);
    assert_eq!(term.text(), "line2\nline3\nline4");
    assert_eq!((term.cursor_x(), term.cursor_y()), (2, 1));
    assert_no_orphaned_wide_cells(&term);
}

#[test]
fn resize_shrink_clamps_cursor_when_scrolled_above_grid() {
    let mut term = Terminal::new(10, 5);
    term.feed_str("line0\r\nline1\r\nline2\r\nline3\r\nline4");
    term.feed_str("\u{1b}[1;4H"); // row 1 col 4 -> (3,0)
    assert_eq!((term.cursor_x(), term.cursor_y()), (3, 0));

    term.resize(10, 2);
    assert_eq!(term.scrollback_len(), 3);
    assert_eq!(term.text(), "line3\nline4");
    assert_eq!(term.cursor_y(), 0);
    assert!(term.cursor_y() < term.rows());
    assert_no_orphaned_wide_cells(&term);
}

#[test]
fn resize_width_change_reflows_wide_chars_without_orphans() {
    let mut term = Terminal::new(5, 3);
    term.feed_str("A中B中C"); // A, 中(wide), B, 中(wide), C = 7 cells visual -> wraps
    assert_no_orphaned_wide_cells(&term);
    term.resize(4, 3);
    assert_no_orphaned_wide_cells(&term);
    // content should remain present after reflow
    let all = term.all_text();
    assert!(all.contains('A'));
    assert!(all.contains('中'));
    assert!(all.contains('C'));
    // resizing back should also be safe
    term.resize(8, 3);
    assert_no_orphaned_wide_cells(&term);
    assert!(term.text().contains('A'));
}

#[test]
fn alt_screen_resize_clamps_cursor_and_preserves_saved_main() {
    let mut term = Terminal::new(10, 5);
    term.feed_str("a\r\nb\r\nc\r\nd\r\ne\u{1b}[4;3H"); // main cursor at row 4 col 3 -> (2,3)
    term.feed_str("\u{1b}[?1049h\u{1b}[5;9H中"); // enter alt, move to bottom-right-ish, print wide
    assert!(term.alternate_screen());
    term.resize(5, 3);
    assert!(term.alternate_screen());
    assert!(term.cursor_x() < term.cols());
    assert!(term.cursor_y() < term.rows());
    assert_no_orphaned_wide_cells(&term);

    term.feed_str("\u{1b}[?1049l");
    assert!(!term.alternate_screen());
    assert_eq!((term.cursor_x(), term.cursor_y()), (2, 1));
    assert_eq!(term.text(), "c\nd\ne");
}

#[test]
#[test]
fn alt_screen_keeps_main_scrollback_and_restores_attrs_cursor() {
    let mut term = Terminal::new(10, 3);
    term.feed_str("l1\r\nl2\r\nl3\r\nl4"); // l1 scrolls into scrollback; grid shows l2,l3,l4
    let sb_before = term.scrollback_len();
    assert_eq!(sb_before, 1);
    assert_eq!(term.text(), "l2\nl3\nl4");
    term.feed_str("\u{1b}[2;2H"); // cursor (1,1)
    term.feed_str("\u{1b}[31m"); // red fg
    let style_before = term.style();
    assert_eq!(style_before.foreground, TerminalColor::indexed(1));

    term.feed_str("\u{1b}[?1049h");
    assert!(term.alternate_screen());
    assert_eq!(term.text(), "\n\n"); // alt screen starts clear (3 empty rows)
    // mutate alt screen
    term.feed_str("\u{1b}[32mX");
    assert_eq!(term.cell(0, 0).unwrap().ch, 'X');
    assert_eq!(
        term.cell(0, 0).unwrap().style.foreground,
        TerminalColor::indexed(2)
    );

    term.feed_str("\u{1b}[?1049l");
    assert!(!term.alternate_screen());
    assert_eq!(term.scrollback_len(), sb_before);
    assert_eq!(term.text(), "l2\nl3\nl4");
    assert_eq!((term.cursor_x(), term.cursor_y()), (1, 1));
    assert_eq!(term.style().foreground, TerminalColor::indexed(1));
    // main content unchanged
    assert_eq!(term.cell(0, 0).unwrap().ch, 'l');
}