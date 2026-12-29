//! What is different between two texts: the lines, the words in them, and the rows it takes to keep both texts level.

use std::ops::Range;

use super::text::{DiffHunk, diff_lines, diff_words, lines_of};
use crate::editor::BlankRows;

/// A change of more lines, or of more words, is another text rather than another way to say the same. Its words aren't compared.
const MOST_LINES: usize = 400;
const MOST_WORDS: usize = 20_000;
/// The lines that stay around a change when the rest is folded, and how many have to go for a fold to be worth its row.
const AROUND: usize = 10;
const LEAST_FOLDED: usize = 4;

/// A piece of a line that is different, in UTF-8 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WordMark {
    pub line: usize,
    pub column: usize,
    pub length: usize,
}

/// Lines that are the same in both texts and can be folded away. The line at `old` and `new` stays, and the `lines` after it go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Same {
    pub old: usize,
    pub new: usize,
    pub lines: usize,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Compared {
    pub hunks: Vec<DiffHunk>,
    /// How many lines each text has, none for an empty one.
    old_lines: usize,
    new_lines: usize,
    pub old_words: Vec<WordMark>,
    pub new_words: Vec<WordMark>,
}

impl Compared {
    /// `ignore_space` takes lines for the same that only have other whitespace at their start or end.
    pub fn new(before: &str, after: &str, ignore_space: bool) -> Self {
        let (old, new) = (lines_of(before), lines_of(after));
        let hunks = if ignore_space {
            let old: Vec<&str> = old.iter().map(|line| line.trim()).collect();
            let new: Vec<&str> = new.iter().map(|line| line.trim()).collect();
            diff_lines(&old, &new)
        } else {
            diff_lines(&old, &new)
        };
        let mut compared = Self {
            old_lines: old.len(),
            new_lines: new.len(),
            ..Self::default()
        };
        for hunk in &hunks {
            let (olds, news) = (hunk.old(), hunk.new());
            if let Some((was, is)) = words(&old[olds.clone()], &new[news.clone()], ignore_space) {
                let at = |start: usize| {
                    move |mark: WordMark| WordMark {
                        line: mark.line + start,
                        ..mark
                    }
                };
                compared
                    .old_words
                    .extend(was.into_iter().map(at(olds.start)));
                compared
                    .new_words
                    .extend(is.into_iter().map(at(news.start)));
            }
        }
        compared.hunks = hunks;
        compared
    }

    /// The rows without a line that each text needs, so that what is the same stands side by side.
    pub fn blanks(&self) -> [Vec<BlankRows>; 2] {
        let mut blanks = [Vec::new(), Vec::new()];
        for hunk in &self.hunks {
            // An empty text has a line too, only that nothing is in it.
            let old = if self.old_lines == 0 {
                1
            } else {
                hunk.old_count
            };
            let new = if self.new_lines == 0 {
                1
            } else {
                hunk.new_count
            };
            let (side, end, rows) = if old < new {
                (0, hunk.old_start + old, new - old)
            } else {
                (1, hunk.new_start + new, old - new)
            };
            if rows > 0 {
                blanks[side].push(BlankRows {
                    line: end.saturating_sub(1),
                    above: end == 0,
                    rows,
                });
            }
        }
        blanks
    }

    /// The stretches between the changes that are long enough to fold.
    pub fn same(&self) -> Vec<Same> {
        let mut found = Vec::new();
        if self.hunks.is_empty() {
            return found;
        }
        let (mut old, mut new) = (0, 0);
        let end = DiffHunk {
            old_start: self.old_lines,
            old_count: 0,
            new_start: self.new_lines,
            new_count: 0,
        };
        for (at, hunk) in self.hunks.iter().chain([&end]).enumerate() {
            let before = if at == 0 { 1 } else { AROUND };
            let after = if at == self.hunks.len() { 0 } else { AROUND };
            let lines = (hunk.new_start - new).saturating_sub(before + after);
            if lines >= LEAST_FOLDED {
                found.push(Same {
                    old: old + before - 1,
                    new: new + before - 1,
                    lines,
                });
            }
            (old, new) = (
                hunk.old_start + hunk.old_count,
                hunk.new_start + hunk.new_count,
            );
        }
        found
    }

    /// Where a line of one text is in the other, `None` for one in a change. `right` when it is one of the new text.
    pub fn beside(&self, line: usize, right: bool) -> Option<usize> {
        // An empty text has no line, but the editor shows one.
        let lines = if right {
            self.new_lines
        } else {
            self.old_lines
        };
        if line >= lines {
            return None;
        }
        let of = |hunk: &DiffHunk| {
            if right {
                (hunk.new(), hunk.old())
            } else {
                (hunk.old(), hunk.new())
            }
        };
        let before = self.hunks.partition_point(|hunk| of(hunk).0.end <= line);
        if self
            .hunks
            .get(before)
            .is_some_and(|hunk| of(hunk).0.contains(&line))
        {
            return None;
        }
        let (here, there) = before.checked_sub(1).map_or((0, 0), |at| {
            let (here, there) = of(&self.hunks[at]);
            (here.end, there.end)
        });
        Some(there + line - here)
    }

    /// Whether the lines from `from` to `to` are the same in both texts.
    pub fn is_same(&self, from: usize, to: usize, right: bool) -> bool {
        let of = |hunk: &DiffHunk| if right { hunk.new() } else { hunk.old() };
        let next = self.hunks.partition_point(|hunk| of(hunk).end <= from);
        self.hunks.get(next).is_none_or(|hunk| of(hunk).start > to)
    }
}

/// `into` with its lines `at` taken out and the lines `lines` of `from` in their place. Every line of `into` that stays keeps its
/// end, whatever the others have.
pub(super) fn with_lines(into: &str, at: Range<usize>, from: &str, lines: Range<usize>) -> String {
    let usual = if into.is_empty() { from } else { into }.contains("\r\n");
    let own = lines_of(into);
    let last = own.len().saturating_sub(1);
    let ends = into
        .split('\n')
        .enumerate()
        .map(|(line, text)| text.ends_with('\r') || (line == last && usual));
    let own: Vec<(&str, bool)> = own.into_iter().zip(ends).collect();
    let others = lines_of(from);
    let mut out: Vec<(&str, bool)> = Vec::with_capacity(own.len() + lines.len());
    out.extend(&own[..at.start.min(own.len())]);
    out.extend(
        others
            .get(lines)
            .unwrap_or_default()
            .iter()
            .map(|&line| (line, usual)),
    );
    out.extend(own.get(at.end..).unwrap_or_default());
    let mut text = String::with_capacity(into.len() + from.len());
    for (nth, (line, returns)) in out.iter().enumerate() {
        text.push_str(line);
        if nth + 1 < out.len() {
            text.push_str(if *returns { "\r\n" } else { "\n" });
        }
    }
    text
}

struct Word<'a> {
    text: &'a str,
    line: usize,
    column: usize,
}

/// Letters and digits that belong together, a number with its point, whitespace that belongs together, and every other sign by
/// itself.
fn split<'a>(lines: &[&'a str]) -> Vec<Word<'a>> {
    let kind = |ch: char| match ch {
        ch if ch.is_alphanumeric() || ch == '_' => 1,
        ch if ch.is_whitespace() => 2,
        _ => 0,
    };
    let mut words = Vec::new();
    for (line, &text) in lines.iter().enumerate() {
        let mut from = 0;
        let mut last = 0;
        for (at, ch) in text.char_indices() {
            // The point in a number belongs to it.
            let is_digit = |ch: char| ch.is_ascii_digit();
            let is_point = ch == '.'
                && text[from..at].starts_with(is_digit)
                && text[at + 1..].starts_with(is_digit);
            let now = if is_point { 1 } else { kind(ch) };
            if at > from && (now == 0 || now != last) {
                words.push(Word {
                    text: &text[from..at],
                    line,
                    column: from,
                });
                from = at;
            }
            last = now;
        }
        if from < text.len() {
            words.push(Word {
                text: &text[from..],
                line,
                column: from,
            });
        }
        words.push(Word {
            text: "\n",
            line,
            column: text.len(),
        });
    }
    words
}

/// The words that are different in two versions of the same lines. `None` when they aren't the same ones any more.
pub fn changed_words(old: &[&str], new: &[&str]) -> Option<(Vec<WordMark>, Vec<WordMark>)> {
    words(old, new, false)
}

/// The words of a change that are different in each of its sides. `None` when so little is left of the old lines that they aren't
/// the same ones any more.
fn words(old: &[&str], new: &[&str], ignore_space: bool) -> Option<(Vec<WordMark>, Vec<WordMark>)> {
    if old.is_empty() || new.is_empty() || old.len() + new.len() > MOST_LINES {
        return None;
    }
    // A single line of a packed file can have as many words as a book.
    if old.iter().chain(new).map(|line| line.len()).sum::<usize>() > MOST_WORDS * 8 {
        return None;
    }
    let (was, is) = (split(old), split(new));
    if was.len() + is.len() > MOST_WORDS {
        return None;
    }
    let was_texts: Vec<&str> = was.iter().map(|word| word.text).collect();
    let is_texts: Vec<&str> = is.iter().map(|word| word.text).collect();
    let hunks = diff_words(&was_texts, &is_texts);
    let weight = |words: &[Word<'_>]| {
        words
            .iter()
            .map(|word| word.text.trim().len())
            .sum::<usize>()
    };
    let gone: usize = hunks.iter().map(|hunk| weight(&was[hunk.old()])).sum();
    let kept = weight(&was) - gone;
    if kept * 4 < weight(&was).max(weight(&is)) {
        return None;
    }
    let marks = |words: &[Word<'_>], lines: &[&str], of: fn(DiffHunk) -> Range<usize>| {
        let mut marks: Vec<WordMark> = Vec::new();
        let changed = hunks
            .iter()
            .flat_map(|hunk| &words[of(*hunk)])
            .filter(|word| word.text != "\n");
        for word in changed {
            let end = word.column + word.text.len();
            let line = lines[word.line];
            // Whitespace between two of them belongs to both.
            let joins = marks.last_mut().filter(|mark| {
                mark.line == word.line
                    && line[mark.column + mark.length..word.column]
                        .trim()
                        .is_empty()
            });
            match joins {
                Some(mark) => mark.length = end - mark.column,
                None => marks.push(WordMark {
                    line: word.line,
                    column: word.column,
                    length: word.text.len(),
                }),
            }
        }
        marks.retain_mut(|mark| {
            let text = &lines[mark.line][mark.column..mark.column + mark.length];
            if text.trim().is_empty() {
                return !ignore_space;
            }
            mark.column += text.len() - text.trim_start().len();
            mark.length = text.trim().len();
            // A line that is new as a whole has the colour of the line, and needs no other.
            mark.length < lines[mark.line].trim().len()
        });
        marks
    };
    Some((
        marks(&was, old, DiffHunk::old),
        marks(&is, new, DiffHunk::new),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked<'a>(text: &'a str, marks: &[WordMark]) -> Vec<(usize, &'a str)> {
        let lines = lines_of(text);
        marks
            .iter()
            .map(|mark| {
                (
                    mark.line,
                    &lines[mark.line][mark.column..mark.column + mark.length],
                )
            })
            .collect()
    }

    #[test]
    fn the_words_that_changed_are_marked_and_not_the_whole_line() {
        let before = "fn size() -> u32 {\n    let width = 40;\n    width * 2\n}\n";
        let after =
            "fn size() -> u64 {\n    let gr\u{f6}\u{df}e = 40;\n    gr\u{f6}\u{df}e * 2\n}\n";
        let compared = Compared::new(before, after, false);
        assert_eq!(
            marked(before, &compared.old_words),
            [(0, "u32"), (1, "width"), (2, "width")]
        );
        assert_eq!(
            marked(after, &compared.new_words),
            [(0, "u64"), (1, "gr\u{f6}\u{df}e"), (2, "gr\u{f6}\u{df}e")]
        );
        // Two words that changed one after the other are one mark.
        let compared = Compared::new(
            "the red house is here\n",
            "the big blue house is here\n",
            false,
        );
        assert_eq!(
            marked("the big blue house is here\n", &compared.new_words),
            [(0, "big blue")]
        );
        // A number is one word, with its point.
        let compared = Compared::new("wind(0.5, 1..3);\n", "wind(0.75, 1..4);\n", false);
        assert_eq!(
            marked("wind(0.75, 1..4);\n", &compared.new_words),
            [(0, "0.75"), (0, "4")]
        );
        // Nothing is left of the line but a bracket.
        let compared = Compared::new(
            "start(engine);\n",
            "somebody.else(entirely, here);\n",
            false,
        );
        assert!(compared.new_words.is_empty() && compared.old_words.is_empty());
    }

    #[test]
    fn both_texts_get_as_many_rows() {
        for (before, after) in [
            ("a\nb\nc\nd\n", "a\nx\ny\nz\nc\n"),
            ("a\nb\n", "new\na\nb\n"),
            ("gone\na\nb\n", "a\nb\n"),
            ("", "a\nb\nc\n"),
            ("a\nb\nc\n", ""),
            ("a", "a\nb\n"),
            ("a\n\nb\n\nc\n", "b\nc\nd\ne"),
        ] {
            let compared = Compared::new(before, after, false);
            let rows = |text: &str, blanks: &[BlankRows]| {
                text.split('\n').count() + blanks.iter().map(|blank| blank.rows).sum::<usize>()
            };
            let [old, new] = compared.blanks();
            assert_eq!(
                rows(before, &old),
                rows(after, &new),
                "{before:?} {after:?}"
            );
            // Lines that are the same are on the same row.
            let row = |line: usize, blanks: &[BlankRows]| {
                let over = |blank: &&BlankRows| {
                    if blank.above {
                        blank.line <= line
                    } else {
                        blank.line < line
                    }
                };
                line + blanks
                    .iter()
                    .filter(over)
                    .map(|blank| blank.rows)
                    .sum::<usize>()
            };
            for line in 0..lines_of(after).len() {
                if let Some(beside) = compared.beside(line, true) {
                    assert_eq!(lines_of(before)[beside], lines_of(after)[line]);
                    assert_eq!(
                        row(beside, &old),
                        row(line, &new),
                        "line {line} of {after:?} beside {before:?}"
                    );
                    assert_eq!(compared.beside(beside, false), Some(line));
                }
            }
        }
    }

    #[test]
    fn whitespace_at_the_ends_of_a_line_is_ignored_when_asked_for() {
        let (before, after) = (
            "if a {\nb();\nc(1);\n}\n",
            "if a {\n    b(); \n    c(2);\n}\n",
        );
        assert_eq!(Compared::new(before, after, false).hunks.len(), 1);
        let compared = Compared::new(before, after, true);
        assert_eq!(
            compared.hunks,
            [DiffHunk {
                old_start: 2,
                old_count: 1,
                new_start: 2,
                new_count: 1
            }]
        );
        assert_eq!(marked(after, &compared.new_words), [(2, "2")]);
    }

    #[test]
    fn long_stretches_without_a_change_can_be_folded() {
        let text = |changed: &[usize]| {
            (0..60)
                .map(|line| {
                    if changed.contains(&line) {
                        "changed\n".to_owned()
                    } else {
                        format!("{line}\n")
                    }
                })
                .collect::<String>()
        };
        let compared = Compared::new(&text(&[]), &text(&[20, 24, 50]), false);
        // Ten lines stay around each change, as many as the panel of Git shows. So lines 2 to 10 and 36 to 40 are folded, and
        // after the last change there are no more than ten.
        assert_eq!(
            compared.same(),
            [
                Same {
                    old: 0,
                    new: 0,
                    lines: 9
                },
                Same {
                    old: 34,
                    new: 34,
                    lines: 5
                }
            ]
        );
        assert!(Compared::new("a\n", "a\n", false).same().is_empty());
        assert!(compared.is_same(28, 46, true) && !compared.is_same(18, 22, true));
    }

    #[test]
    fn a_change_is_put_into_the_other_text() {
        let (before, after) = ("a\r\nb\r\nc\r\n", "a\nx\ny\nc\nd\n");
        let compared = Compared::new(before, after, false);
        let [first, second] = compared.hunks[..] else {
            panic!("{:?}", compared.hunks)
        };
        assert_eq!(
            with_lines(before, first.old(), after, first.new()),
            "a\r\nx\r\ny\r\nc\r\n"
        );
        assert_eq!(
            with_lines(before, second.old(), after, second.new()),
            "a\r\nb\r\nc\r\nd\r\n"
        );
        assert_eq!(
            with_lines(after, first.new(), before, first.old()),
            "a\nb\nc\nd\n"
        );
        let all = Compared::new("", after, false).hunks[0];
        assert_eq!(with_lines("", all.old(), after, all.new()), after);
        assert_eq!(with_lines(after, all.new(), "", all.old()), "");
        // Lines that nobody touched keep the ends they have.
        let mixed = "a\r\nb\nc\r\n";
        let changed = Compared::new(mixed, "a\nB\nc\n", false).hunks[0];
        assert_eq!(
            with_lines(mixed, changed.old(), "a\nB\nc\n", changed.new()),
            "a\r\nB\r\nc\r\n"
        );
        assert_eq!(with_lines(mixed, 0..0, "x", 0..1), "x\r\na\r\nb\nc\r\n");
    }
}
