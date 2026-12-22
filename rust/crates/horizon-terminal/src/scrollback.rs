//! The rows that scrolled off the top of the main screen.
//!
//! A row on the screen is a list of cells, some fifty bytes each, which a history of ten thousand rows can't
//! afford. Here a row is its text, the runs of cells that look the same and the combining marks, and is made into
//! cells again when it is read.

use crate::{Cell, CellStyle, Row};
use std::collections::VecDeque;
use std::ops::Index;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

/// How many rows may stay made into cells for callers that borrow them, before the next one that scrolls off
/// drops them all.
const MOST_OPEN: usize = 256;

#[derive(Clone, Debug)]
struct PackedRow {
    /// The character of every cell up to the last that isn't a space.
    text: Box<str>,
    /// How many cells in a row have a style, in order.
    runs: Box<[(u32, CellStyle)]>,
    /// The combining marks, with the cell they are on.
    marks: Box<[(u32, Box<str>)]>,
    generation: u64,
    wrapped: bool,
}

impl PackedRow {
    fn new(row: &Row) -> Self {
        let used = row
            .cells
            .iter()
            .rposition(|cell| cell.ch != ' ')
            .map_or(0, |last| last + 1);
        let text: String = row.cells[..used].iter().map(|cell| cell.ch).collect();
        let runs = row.cells.chunk_by(|a, b| a.style == b.style);
        let mut packed = Vec::with_capacity(runs.clone().count());
        packed.extend(runs.map(|run| (run.len() as u32, run[0].style)));
        Self {
            text: text.into_boxed_str(),
            runs: packed.into_boxed_slice(),
            marks: row
                .cells
                .iter()
                .enumerate()
                .filter(|(_, cell)| !cell.combining.is_empty())
                .map(|(i, cell)| (i as u32, cell.combining.as_str().into()))
                .collect(),
            generation: row.generation,
            wrapped: row.wrapped,
        }
    }

    /// Make `row` the row this was made from, reusing its storage.
    fn read(&self, row: &mut Row) {
        let cells = &mut row.cells;
        cells.truncate(self.runs.iter().map(|(length, _)| *length as usize).sum());
        let mut text = self.text.chars();
        let mut at = 0;
        for (length, style) in &self.runs {
            for _ in 0..*length {
                let ch = text.next().unwrap_or(' ');
                if let Some(cell) = cells.get_mut(at) {
                    cell.ch = ch;
                    cell.style = *style;
                    cell.combining.clear();
                } else {
                    cells.push(Cell {
                        ch,
                        style: *style,
                        combining: String::new(),
                    });
                }
                at += 1;
            }
        }
        for (cell, marks) in &self.marks {
            cells[*cell as usize].combining.push_str(marks);
        }
        row.wrapped = self.wrapped;
        row.generation = self.generation;
    }
}

#[derive(Debug)]
struct Kept {
    row: PackedRow,
    open: OnceLock<Box<Row>>,
}

/// The rows above the screen, the oldest first.
///
/// Borrowing a [`Row`] out of it makes the row's cells, which stay until more rows scroll off. What reads many
/// rows uses [`crate::Terminal::view_row`], which keeps nothing.
#[derive(Debug, Default)]
pub struct Scrollback {
    rows: VecDeque<Kept>,
    open: AtomicUsize,
}

impl Scrollback {
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    #[must_use]
    pub fn get(&self, index: usize) -> Option<&Row> {
        self.rows.get(index).map(|kept| self.open(kept))
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Row> + ExactSizeIterator {
        self.rows.iter().map(|kept| self.open(kept))
    }

    fn open<'a>(&'a self, kept: &'a Kept) -> &'a Row {
        kept.open.get_or_init(|| {
            self.open.fetch_add(1, Ordering::Relaxed);
            let mut row = Box::new(Row::new(0, CellStyle::default()));
            kept.row.read(&mut row);
            row
        })
    }

    /// Whether the line goes on in the next row.
    pub(crate) fn wrapped(&self, index: usize) -> Option<bool> {
        self.rows.get(index).map(|kept| kept.row.wrapped)
    }

    /// Copy a row into `row`. False when there is none.
    pub(crate) fn read(&self, index: usize, row: &mut Row) -> bool {
        self.rows
            .get(index)
            .map(|kept| kept.row.read(row))
            .is_some()
    }

    pub(crate) fn push(&mut self, row: &Row) {
        if *self.open.get_mut() > MOST_OPEN {
            *self.open.get_mut() = 0;
            for kept in &mut self.rows {
                kept.open.take();
            }
        }
        self.rows.push_back(Kept {
            row: PackedRow::new(row),
            open: OnceLock::new(),
        });
    }

    pub(crate) fn drop_first(&mut self) {
        self.rows.pop_front();
    }

    /// Move the oldest row into `row`. False when there is none.
    pub(crate) fn take_first(&mut self, row: &mut Row) -> bool {
        self.rows
            .pop_front()
            .map(|kept| kept.row.read(row))
            .is_some()
    }

    pub(crate) fn clear(&mut self) {
        self.rows.clear();
        *self.open.get_mut() = 0;
    }
}

impl Index<usize> for Scrollback {
    type Output = Row;

    fn index(&self, index: usize) -> &Row {
        self.open(&self.rows[index])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Attributes, Terminal, TerminalColor, UnderlineStyle};

    fn same(row: &Row) {
        let packed = PackedRow::new(row);
        for start in [0, 3, 200] {
            let mut read = Row::new(start, CellStyle::default());
            for cell in &mut read.cells {
                cell.ch = 'z';
                cell.combining.push('\u{301}');
            }
            packed.read(&mut read);
            assert_eq!(&read, row);
            assert_eq!(read.generation(), row.generation());
        }
    }

    #[test]
    fn a_packed_row_reads_as_the_row_it_was() {
        let plain = CellStyle::default();
        let loud = CellStyle {
            foreground: TerminalColor::rgb(1, 2, 3),
            background: TerminalColor::indexed(4),
            underline_color: TerminalColor::indexed(9),
            attributes: Attributes::BOLD.union(Attributes::INVERSE),
            underline: UnderlineStyle::Curly,
            link: 7,
        };
        same(&Row::new(0, plain));
        same(&Row::new(80, plain));
        same(&Row::new(80, loud));
        let mut row = Row::new(12, plain);
        row.fill(4, 9, loud);
        row.cells[2].ch = '\u{1F600}';
        row.cells[2].style.attributes = Attributes::WIDE;
        row.cells[3].style.attributes = Attributes::CONTINUATION;
        row.cells[5].ch = 'e';
        row.cells[5].combining.push('\u{301}');
        // A mark on a space at the end, and a character that isn't printed.
        row.cells[11].combining.push_str("\u{302}\u{303}");
        row.cells[7].ch = '\0';
        row.wrapped = true;
        row.touch();
        same(&row);
    }

    #[test]
    fn rows_that_scroll_off_are_the_ones_that_were_on_the_screen() {
        let mut term = Terminal::new(20, 3);
        let mut seen: Vec<Row> = Vec::new();
        for i in 0..400 {
            let line = format!("\x1b[3{}mline {i} \u{65e5}e\u{301}\x1b[48;5;{}m  \x1b[K", i % 8, i % 256);
            term.feed_str(&line);
            seen.push(term.grid()[term.cursor_y()].clone());
            term.feed_str("\x1b[0m\r\n");
        }
        assert_eq!(term.scrollback_len(), 398);
        let mut scratch = Row::new(0, CellStyle::default());
        for (i, row) in seen[..398].iter().enumerate() {
            assert_eq!(term.view_row(i, &mut scratch).unwrap(), row);
            assert_eq!(&term.scrollback()[i], row);
            assert_eq!(term.row_at(i).unwrap(), row);
            assert_eq!(term.row_wrapped(i), Some(row.wrapped));
        }
        assert!(term.scrollback().iter().eq(&seen[..398]));
        assert_eq!(term.scrollback().open.load(Ordering::Relaxed), 398);
        term.feed_str("one more\r\n");
        assert_eq!(term.scrollback().open.load(Ordering::Relaxed), 0);
        assert!(term.scrollback().rows.iter().all(|kept| kept.open.get().is_none()));
        assert_eq!(&term.scrollback()[0], &seen[0]);
    }
}
