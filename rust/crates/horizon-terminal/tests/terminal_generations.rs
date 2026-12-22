//! Row generation tracking and screen mutation invariants:
//! `Pass5TerminalTests::Row_generation_increments_only_on_mutated_rows` plus
//! alternate screen, scroll region, erase/pending-wrap, wide orphan, and resize coverage.

use horizon_terminal::{CellStyle, Row, Terminal};

fn assert_no_orphaned_wide_cells(term: &Terminal) {
    for (y, row) in term.grid().iter().enumerate() {
        for (x, cell) in row.cells.iter().enumerate() {
            assert!(
                !(cell.is_wide() && cell.is_continuation()),
                "cell ({x},{y}) both wide and continuation"
            );
            if cell.is_wide() {
                assert!(x + 1 < row.cells.len(), "orphaned wide at right edge ({x},{y})");
                assert!(row.cells[x + 1].is_continuation(), "wide missing continuation ({x},{y})");
            }
            if cell.is_continuation() {
                assert!(x > 0, "orphaned continuation at left edge (0,{y})");
                assert!(row.cells[x - 1].is_wide(), "continuation missing wide ({x},{y})");
            }
        }
    }
}

#[test]
fn row_generation_increments_only_on_mutated_rows() {
    let mut term = Terminal::new(10, 3);
    let g0 = term.grid()[0].generation();
    let g1 = term.grid()[1].generation();
    let g2 = term.grid()[2].generation();

    term.feed_str("hello");
    assert!(term.grid()[0].generation() > g0);
    assert_eq!(term.grid()[1].generation(), g1);
    assert_eq!(term.grid()[2].generation(), g2);

    // Combining mark mutates only its target row
    let g0 = term.grid()[0].generation();
    term.feed_str("\u{0301}");
    assert!(term.grid()[0].generation() > g0);
    assert_eq!(term.grid()[1].generation(), g1);
    assert_eq!(term.grid()[2].generation(), g2);

    // Cursor movement / queries mutate no rows
    let g0 = term.grid()[0].generation();
    term.feed_str("\x1b[2;3H\x1b[6n");
    assert_eq!(term.grid()[0].generation(), g0);
    assert_eq!(term.grid()[1].generation(), g1);
    assert_eq!(term.grid()[2].generation(), g2);
}

fn gens(term: &Terminal) -> Vec<u64> {
    term.grid().iter().map(Row::generation).collect()
}

#[test]
fn erase_insert_delete_and_decaln_update_only_affected_rows() {
    let mut term = Terminal::new(10, 4);
    term.feed_str("a\r\nb\r\nc\r\nd");

    let before = gens(&term);
    term.feed_str("\x1b[2;1H\x1b[K");
    let after = gens(&term);
    assert_eq!(after[0], before[0]);
    assert!(after[1] > before[1]);
    assert_eq!(after[2], before[2]);
    assert_eq!(after[3], before[3]);

    // ICH/DCH on row 3 (index 2)
    let before = gens(&term);
    term.feed_str("\x1b[3;1H\x1b[2@\x1b[1P");
    let after = gens(&term);
    assert_eq!(after[0], before[0]);
    assert_eq!(after[1], before[1]);
    assert!(after[2] > before[2]);
    assert_eq!(after[3], before[3]);

    // ED 0 from row 3 touches rows 2 and 3 only
    let before = gens(&term);
    term.feed_str("\x1b[3;1H\x1b[0J");
    let after = gens(&term);
    assert_eq!(after[0], before[0]);
    assert_eq!(after[1], before[1]);
    assert!(after[2] > before[2]);
    assert!(after[3] > before[3]);

    // DECALN touches every row
    let before = gens(&term);
    term.feed_str("\x1b#8");
    let after = gens(&term);
    for y in 0..4 {
        assert!(after[y] > before[y], "row {y} unchanged by DECALN");
    }
}

#[test]
fn erase_in_line_preserves_pending_wrap() {
    // Matches C# TerminalScreen.EraseInLine: EL 0 erases from cursor_x (col 4, 'e')
    // but leaves pending_wrap intact so 'X' still wraps to row 1 col 0.
    let mut term = Terminal::new(5, 2);
    term.feed_str("abcde\x1b[KX");
    assert_eq!(term.text(), "abcd\nX");
    assert!(term.grid()[0].wrapped);
    assert_eq!((term.cursor_x(), term.cursor_y()), (1, 1));
}

#[test]
fn scroll_region_and_alternate_screen_preserve_outside_row_generations() {
    let mut term = Terminal::new(8, 4);
    term.feed_str("top\r\nr1\r\nr2\r\nbot");
    let g_top = term.grid()[0].generation();
    let g_bot = term.grid()[3].generation();

    term.feed_str("\x1b[2;3r\x1b[3;1H\n");
    assert_eq!(term.text(), "top\nr2\n\nbot");
    assert_eq!(term.grid()[0].generation(), g_top);
    assert_eq!(term.grid()[3].generation(), g_bot);

    // Alternate screen switch leaves main screen rows intact
    let main_gens: Vec<u64> = term.grid().iter().map(Row::generation).collect();
    term.feed_str("\x1b[?1049h\x1b[Halt text\x1b[?1049l");
    assert!(!term.alternate_screen());
    assert_eq!(
        term.grid().iter().map(Row::generation).collect::<Vec<_>>(),
        main_gens
    );
}

#[test]
fn row_equality_compares_content_not_generation_and_fill_noop_skips_touch() {
    let a = Row::new(5, CellStyle::default());
    let mut b = Row::new(5, CellStyle::default());
    assert_eq!(a, b);
    b.fill(3, 3, CellStyle::default());
    assert_eq!(b.generation(), 0);
    b.fill(1, 3, CellStyle::default());
    assert_eq!(b.generation(), 1);
    assert_eq!(a, b);
}

#[test]
fn alt_screen_resize_touches_only_changed_rows_and_clears_wide_orphans() {
    let mut term = Terminal::new(6, 3);
    term.feed_str("\x1b[?1049h\x1b[1;1Hab\x1b[2;5H中");
    let g0 = term.grid()[0].generation();
    let g1 = term.grid()[1].generation();
    let g2 = term.grid()[2].generation();

    // Shrink height only: same width, no wide split
    term.resize(6, 2);
    assert_eq!(term.grid()[0].generation(), g0);
    assert_eq!(term.grid()[1].generation(), g1);
    assert_no_orphaned_wide_cells(&term);
    let _ = g2;

    // Shrink width from 6 to 5: cuts '中' at col 4, must clear orphan and touch row 1
    term.resize(5, 2);
    assert_no_orphaned_wide_cells(&term);
    assert!(term.grid()[1].generation() > g1);
}
