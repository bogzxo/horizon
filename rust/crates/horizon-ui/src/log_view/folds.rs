//! Which rows of a long output show.

use std::ops::Range;

/// An output with more rows than this is folded in the middle.
pub const FOLDS_ABOVE: usize = 200;
/// How many rows are left above and below the fold.
pub const LEFT_AROUND: usize = 40;
/// How many rows show while the program runs, the last ones.
pub const WHILE_RUNNING: usize = 12;

/// Whether an output folds, and how it is now.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Folding {
    pub folds: bool,
    pub is_running: bool,
    pub is_open: bool,
}

/// Which rows show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Shown {
    count: usize,
    /// The rows that fold, none if everything shows.
    pub folded: Range<usize>,
    pub is_open: bool,
}

impl Folding {
    /// `count` is how many rows there are.
    pub fn of(self, count: usize) -> Shown {
        let folded = if !self.folds {
            0..0
        } else if self.is_running {
            0..count.saturating_sub(WHILE_RUNNING)
        } else if count > FOLDS_ABOVE {
            LEFT_AROUND..count - LEFT_AROUND
        } else {
            0..0
        };
        Shown { count, folded, is_open: self.is_open }
    }

    /// What the line at the fold says.
    pub fn label(self, folded: usize) -> String {
        let lines = if folded == 1 { "line" } else { "lines" };
        let count = grouped(folded);
        match (self.is_open, self.is_running) {
            (true, _) => format!("Fold {count} {lines}"),
            (false, true) => format!("{count} {lines} above"),
            (false, false) => format!("{count} more {lines}"),
        }
    }
}

impl Shown {
    /// How many there are to draw, with the one that says how many are folded.
    pub fn len(&self) -> usize {
        match self.folded.len() {
            0 => self.count,
            _ if self.is_open => self.count + 1,
            folded => self.count - folded + 1,
        }
    }

    /// The row at a place, or `None` for the line that says how many are folded.
    pub fn row(&self, at: usize) -> Option<usize> {
        if self.folded.is_empty() || at < self.folded.start {
            Some(at)
        } else if at == self.folded.start {
            None
        } else if self.is_open {
            Some(at - 1)
        } else {
            Some(at - 1 + self.folded.len())
        }
    }

    /// Whether the line at the fold is at a place.
    pub fn is_fold(&self, at: usize) -> bool {
        at < self.len() && self.row(at).is_none()
    }
}

/// A number with commas between its thousands.
fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut said = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at) % 3 == 0 {
            said.push(',');
        }
        said.push(digit);
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOLDS: Folding = Folding { folds: true, is_running: false, is_open: false };

    #[test]
    fn a_long_output_folds_in_the_middle_and_opens() {
        assert_eq!(FOLDS.of(FOLDS_ABOVE).len(), FOLDS_ABOVE);
        let count = FOLDS_ABOVE + 1;
        let shown = FOLDS.of(count);
        assert_eq!(shown.len(), LEFT_AROUND * 2 + 1);
        let rows: Vec<_> = (0..shown.len()).map(|at| shown.row(at)).collect();
        assert_eq!(rows[LEFT_AROUND - 1..=LEFT_AROUND + 1], [Some(39), None, Some(161)]);
        assert_eq!(rows.last(), Some(&Some(FOLDS_ABOVE)));
        assert!(shown.is_fold(LEFT_AROUND) && !shown.is_fold(LEFT_AROUND + 1));

        let shown = Folding { is_open: true, ..FOLDS }.of(count);
        assert_eq!(shown.len(), count + 1);
        let rows: Vec<_> = (0..shown.len()).filter_map(|at| shown.row(at)).collect();
        assert_eq!(rows, (0..count).collect::<Vec<_>>());
        assert_eq!(Folding::default().of(count).len(), count);
    }

    #[test]
    fn a_running_program_shows_its_last_rows() {
        let runs = Folding { is_running: true, ..FOLDS };
        assert_eq!(runs.of(43).len(), WHILE_RUNNING + 1);
        assert_eq!(runs.of(43).row(1), Some(31));
        assert_eq!(runs.of(0).len(), 0);
        assert_eq!(runs.label(31), "31 lines above");
        assert_eq!(FOLDS.label(1), "1 more line");
        assert_eq!(Folding { is_open: true, ..FOLDS }.label(1_234_567), "Fold 1,234,567 lines");
    }
}
