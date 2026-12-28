//! Which lines of two texts are different, and both of them as one text.

use std::ops::Range;

use imara_diff::{Algorithm, Diff, InternedInput};

/// Lines that are different in two texts. Lines are counted from zero, and a count of zero means that they only are in the other text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffHunk {
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
}

impl DiffHunk {
    #[must_use]
    pub const fn is_added(self) -> bool {
        self.old_count == 0
    }

    #[must_use]
    pub const fn is_deleted(self) -> bool {
        self.new_count == 0
    }

    /// Its lines in the old text.
    #[must_use]
    pub const fn old(self) -> Range<usize> {
        self.old_start..self.old_start + self.old_count
    }

    /// Its lines in the new text.
    #[must_use]
    pub const fn new(self) -> Range<usize> {
        self.new_start..self.new_start + self.new_count
    }
}

/// The lines of a text without their ends. An empty text has one empty line, as in an editor.
#[must_use]
pub fn split_diff_lines(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

/// The lines of a text, none for an empty one.
pub(super) fn lines_of(text: &str) -> Vec<&str> {
    if text.is_empty() {
        Vec::new()
    } else {
        split_diff_lines(text)
    }
}

/// The lines that are different, in their order. They are the ones that `git diff` shows: it is the same algorithm, and where a
/// change could be a line further up or down it is where the indentation says that a block begins.
#[must_use]
pub fn diff_lines(before: &[&str], after: &[&str]) -> Vec<DiffHunk> {
    let input = input_of(before, after);
    let mut diff = Diff::compute(Algorithm::Myers, &input);
    diff.postprocess_lines(&input);
    hunks_of(&diff)
}

/// The words that are different, in their order.
pub(super) fn diff_words(before: &[&str], after: &[&str]) -> Vec<DiffHunk> {
    let input = input_of(before, after);
    let mut diff = Diff::compute(Algorithm::Myers, &input);
    diff.postprocess_no_heuristic(&input);
    hunks_of(&diff)
}

fn input_of<'a>(before: &[&'a str], after: &[&'a str]) -> InternedInput<&'a str> {
    let mut input = InternedInput::default();
    input.reserve(before.len() as u32, after.len() as u32);
    input.update_before(before.iter().copied());
    input.update_after(after.iter().copied());
    input
}

fn hunks_of(diff: &Diff) -> Vec<DiffHunk> {
    let hunks = diff.hunks().map(|hunk| DiffHunk {
        old_start: hunk.before.start as usize,
        old_count: hunk.before.len(),
        new_start: hunk.after.start as usize,
        new_count: hunk.after.len(),
    });
    hunks.collect()
}

/// Lines beside each other in a [`DiffText`] that all came or all went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffRun {
    pub line: usize,
    pub count: usize,
    pub added: bool,
}

/// Two texts as one: the new one, with the lines that went above those that came for them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffText {
    pub text: String,
    pub runs: Vec<DiffRun>,
    /// The line that each change begins at.
    pub changes: Vec<usize>,
    /// Where each line of the new text is.
    pub new_lines: Vec<usize>,
}

impl DiffText {
    #[must_use]
    pub fn of(before: &str, after: &str) -> Self {
        Self::with_hunks(
            before,
            after,
            &diff_lines(&lines_of(before), &lines_of(after)),
        )
    }

    /// The same from changes that are known already. What isn't in one of them is shown as it is in `after`.
    #[must_use]
    pub fn with_hunks(before: &str, after: &str, hunks: &[DiffHunk]) -> Self {
        let (old, new) = (lines_of(before), lines_of(after));
        let returns = after.contains("\r\n") || (after.is_empty() && before.contains("\r\n"));
        let mut lines = Vec::with_capacity(old.len() + new.len());
        let (mut runs, mut changes) = (Vec::new(), Vec::new());
        let mut new_lines = Vec::with_capacity(new.len());
        for hunk in hunks {
            for line in &new[new_lines.len()..hunk.new_start] {
                new_lines.push(lines.len());
                lines.push(*line);
            }
            changes.push(lines.len());
            if hunk.old_count > 0 {
                runs.push(DiffRun {
                    line: lines.len(),
                    count: hunk.old_count,
                    added: false,
                });
                lines.extend(&old[hunk.old()]);
            }
            if hunk.new_count > 0 {
                runs.push(DiffRun {
                    line: lines.len(),
                    count: hunk.new_count,
                    added: true,
                });
                new_lines.extend(lines.len()..lines.len() + hunk.new_count);
                lines.extend(&new[hunk.new()]);
            }
        }
        for line in &new[new_lines.len()..] {
            new_lines.push(lines.len());
            lines.push(*line);
        }
        Self {
            text: lines.join(if returns { "\r\n" } else { "\n" }),
            runs,
            changes,
            new_lines,
        }
    }

    /// The numbers of its lines in the old text and in the new one, counted from one. Zero where a line isn't in that text.
    #[must_use]
    pub fn numbers(&self) -> (Vec<u32>, Vec<u32>) {
        let gone: usize = self
            .runs
            .iter()
            .filter(|run| !run.added)
            .map(|run| run.count)
            .sum();
        let count = self.new_lines.len() + gone;
        let (mut old, mut new) = (Vec::with_capacity(count), Vec::with_capacity(count));
        let (mut old_at, mut new_at) = (0, 0);
        let mut runs = self.runs.iter().peekable();
        for line in 0..count {
            while runs.next_if(|run| run.line + run.count <= line).is_some() {}
            let run = runs.peek().filter(|run| run.line <= line);
            let (is_old, is_new) = run.map_or((true, true), |run| (!run.added, run.added));
            old_at += u32::from(is_old);
            new_at += u32::from(is_new);
            old.push(if is_old { old_at } else { 0 });
            new.push(if is_new { new_at } else { 0 });
        }
        (old, new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hunks(before: &str, after: &str) -> Vec<[usize; 4]> {
        let found = diff_lines(&lines_of(before), &lines_of(after)).into_iter();
        found
            .map(|hunk| {
                [
                    hunk.old_start,
                    hunk.old_count,
                    hunk.new_start,
                    hunk.new_count,
                ]
            })
            .collect()
    }

    #[test]
    fn lines_that_changed_came_and_went_are_found() {
        assert!(hunks("a\nb\nc\n", "a\nb\nc\n").is_empty());
        assert_eq!(hunks("a\nb\nc\n", "a\nB\nc\n"), [[1, 1, 1, 1]]);
        assert_eq!(hunks("a\nc\n", "a\nb\nc\n"), [[1, 0, 1, 1]]);
        assert_eq!(hunks("a\nb\nc\n", "a\nc\n"), [[1, 1, 1, 0]]);
        assert_eq!(hunks("", "a\nb"), [[0, 0, 0, 2]]);
        assert_eq!(
            hunks("a\r\nb\r\n", "a\nb\n"),
            Vec::<[usize; 4]>::new(),
            "the ends of lines don't count"
        );
    }

    #[test]
    fn a_new_function_is_shown_from_its_first_line_to_its_last() {
        let one = "fn one() {\n    1\n}\n";
        let two = "\nfn two() {\n    1\n}\n";
        // Without a look at the indentation it could as well be from the bracket of the first one on.
        assert_eq!(hunks(one, &format!("{one}{two}")), [[3, 0, 3, 4]]);
    }

    #[test]
    fn a_text_that_was_written_anew_is_compared_in_a_moment() {
        let lines = |word: &str| {
            (0..40_000)
                .map(|line| format!("{word} {line}"))
                .collect::<Vec<_>>()
        };
        let (old, mut new) = (lines("old"), lines("new"));
        new[20_000].clone_from(&old[20_000]);
        let [old, new] =
            [&old, &new].map(|lines| lines.iter().map(String::as_str).collect::<Vec<_>>());
        let begun = std::time::Instant::now();
        assert_eq!(
            diff_lines(&old, &new).len(),
            2,
            "above the line that stayed, and below it"
        );
        assert!(begun.elapsed().as_secs() < 2, "{:?}", begun.elapsed());
    }

    #[test]
    fn both_texts_are_one_with_the_numbers_of_each() {
        let both = DiffText::of("a\nb\nc\nd\n", "a\nB\nBB\nc\n");
        assert_eq!(both.text, "a\nb\nB\nBB\nc\nd\n");
        assert_eq!(both.changes, [1, 5]);
        assert_eq!(both.new_lines, [0, 2, 3, 4, 6]);
        assert_eq!(
            both.numbers(),
            (vec![1, 2, 0, 0, 3, 4, 5], vec![1, 0, 2, 3, 4, 0, 5])
        );
        let new = DiffText::of("", "a\r\nb");
        assert_eq!(
            (new.text.as_str(), new.numbers()),
            ("a\r\nb", (vec![0, 0], vec![1, 2]))
        );
    }
}
