//! Lines that still have to be read again because of a change above them, when not all of them are read at once.

use std::ops::Range;

/// Where the reading goes on, in the order of the text. From such a line on, what is known goes with an older state of the
/// lines above it. It holds together in itself up to the next one.
#[derive(Clone, Debug, Default)]
pub(crate) struct Behind(Vec<usize>);

impl Behind {
    pub(crate) fn first(&self) -> Option<usize> {
        self.0.first().copied()
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }

    pub(crate) fn add(&mut self, line: usize) {
        if let Err(at) = self.0.binary_search(&line) {
            self.0.insert(at, line);
        }
    }

    /// The lines `start..old_end` are `start..new_end` now. The first one stands for those that are gone.
    pub(crate) fn follow(&mut self, start: usize, old_end: usize, new_end: usize) {
        for line in &mut self.0 {
            if *line >= old_end {
                *line = *line - old_end + new_end;
            } else if *line > start {
                *line = start;
            }
        }
        self.0.dedup();
    }

    /// These lines were read. If they left something `open` that wasn't before, the reading goes on behind them.
    pub(crate) fn was_read(&mut self, lines: Range<usize>, open: bool) {
        self.0.retain(|line| !lines.contains(line));
        if open {
            self.add(lines.end);
        }
    }
}
