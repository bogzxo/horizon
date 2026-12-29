//! Lines that come while somebody reads them, for a [`LogView`].

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{LogLine, LogView};
use crate::look::Icon;
use crate::theme::Tone;

/// So many lines that went on are remembered. A log that missed more than that is filled again.
const GROWN: usize = 32;

/// One line with what it means.
#[derive(Clone, Debug, PartialEq)]
pub struct Told {
    pub says: String,
    /// [`Tone::Warning`] and [`Tone::Danger`] have a sign before them and the ink of that.
    pub tone: Tone,
}

/// What a program says, line by line, with how serious it is. A model has it and adds to it, and [`LogView::show`] adds what is new
/// to what it shows.
#[derive(Clone, Debug)]
pub struct LogFeed {
    lines: VecDeque<Told>,
    /// The number of the first line, counted from the first one ever.
    first: u64,
    most: usize,
    only: Option<Tone>,
    /// Another one when the lines before are gone all at once, and each feed has its own.
    turn: u64,
    /// Counts what was added and what went on.
    beat: u64,
    /// The lines that went on after they were there, with the beat of that.
    grown: VecDeque<(u64, u64)>,
    /// All that went on after this beat are in `grown`.
    since: u64,
    /// The line that each stream is in the middle of.
    open: [Option<u64>; 2],
}

/// What a [`LogView`] has of a feed.
#[derive(Clone, Debug, Default)]
pub(super) struct Fed {
    turn: u64,
    beat: u64,
    next: u64,
    /// The numbers of the lines that it shows.
    numbers: VecDeque<u64>,
}

fn another_turn() -> u64 {
    static TURNS: AtomicU64 = AtomicU64::new(1);
    TURNS.fetch_add(1, Ordering::Relaxed)
}

impl LogFeed {
    /// Keeps the newest `most` lines.
    pub fn new(most: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            first: 0,
            most: most.max(1),
            only: None,
            turn: another_turn(),
            beat: 0,
            grown: VecDeque::new(),
            since: 0,
            open: [None; 2],
        }
    }

    pub fn lines(&self) -> impl DoubleEndedIterator<Item = &Told> + ExactSizeIterator {
        self.lines.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// How many of them mean this.
    pub fn count_of(&self, tone: Tone) -> usize {
        self.lines.iter().filter(|line| line.tone == tone).count()
    }

    pub fn push(&mut self, says: impl Into<String>, tone: Tone) {
        self.beat += 1;
        self.lines.push_back(Told { says: says.into(), tone });
        if self.lines.len() > self.most {
            self.lines.pop_front();
            self.first += 1;
        }
    }

    /// Adds to the line that one of two streams, such as the output and the errors of a program, is in the middle of, or begins one.
    /// `tone` says what a line means, which its end may change. With `ends` the next one begins another line.
    pub fn grow(&mut self, stream: usize, says: &str, ends: bool, tone: impl Fn(&str) -> Tone) {
        let stream = stream.min(1);
        let here = |number: u64| usize::try_from(number.checked_sub(self.first)?).ok();
        let open = self.open[stream].and_then(|number| Some((number, here(number)?)));
        if let Some((number, at)) = open
            && let Some(line) = self.lines.get_mut(at)
        {
            line.says.push_str(says);
            line.tone = tone(&line.says);
            self.beat += 1;
            self.grown.push_back((self.beat, number));
            if self.grown.len() > GROWN
                && let Some((beat, _)) = self.grown.pop_front()
            {
                self.since = beat;
            }
        } else {
            self.push(says, tone(says));
            self.open[stream] = Some(self.first + self.lines.len() as u64 - 1);
        }
        if ends {
            self.end(stream);
        }
    }

    /// The stream goes on with another line.
    pub fn end(&mut self, stream: usize) {
        self.open[stream.min(1)] = None;
    }

    /// Takes all lines away. A program that is in the middle of one goes on with a new one.
    pub fn clear(&mut self) {
        self.first += self.lines.len() as u64;
        self.lines.clear();
        self.open = [None; 2];
        self.turn = another_turn();
    }

    /// Which lines are shown, `None` for all of them.
    pub const fn only(&self) -> Option<Tone> {
        self.only
    }

    pub fn show_only(&mut self, only: Option<Tone>) {
        if std::mem::replace(&mut self.only, only) != only {
            self.turn = another_turn();
        }
    }

    fn passes(&self, line: &Told) -> bool {
        self.only.is_none_or(|tone| tone == line.tone)
    }

    fn line(&self, number: u64) -> Option<&Told> {
        self.lines.get(usize::try_from(number.checked_sub(self.first)?).ok()?)
    }
}

impl Told {
    fn shown(&self) -> LogLine {
        let line = LogLine::new(self.says.clone());
        match self.tone {
            Tone::Danger => line.in_ink(self.tone).with_sign(Icon::ERROR),
            Tone::Warning => line.in_ink(self.tone).with_sign(Icon::WARNING),
            _ => line,
        }
    }
}

impl LogView {
    /// Shows what a feed has. Only what is new since the last time is worked on.
    pub fn show(&mut self, feed: &LogFeed) {
        if self.fed.turn == feed.turn && self.fed.beat == feed.beat {
            return;
        }
        if self.fed.turn != feed.turn || self.fed.beat < feed.since || !self.goes_on(feed) {
            self.clear();
            self.fed = Fed { turn: feed.turn, next: feed.first, ..Fed::default() };
        }
        let gone = self.fed.numbers.iter().take_while(|number| **number < feed.first).count();
        if gone > 0 {
            self.forget(gone);
            self.fed.numbers.drain(..gone);
        }
        let from = self.fed.next.max(feed.first);
        for (number, line) in (from..).zip(feed.lines.iter().skip((from - feed.first) as usize)) {
            if feed.passes(line) {
                self.push(line.shown());
                self.fed.numbers.push_back(number);
            }
        }
        (self.fed.beat, self.fed.next) = (feed.beat, feed.first + feed.lines.len() as u64);
    }

    /// Brings the lines that went on up to date. `false` when one of them is shown now and wasn't before, or the other way round.
    fn goes_on(&mut self, feed: &LogFeed) -> bool {
        let (known, next) = (self.fed.beat, self.fed.next);
        let grown = feed.grown.iter().filter(|(beat, number)| *beat > known && *number < next);
        for (_, number) in grown {
            let Some(line) = feed.line(*number) else { continue };
            match (self.fed.numbers.binary_search(number), feed.passes(line)) {
                (Ok(at), true) => self.change(at, line.shown()),
                (Err(_), false) => {}
                _ => return false,
            }
        }
        true
    }

    /// Puts another line in the place of one.
    fn change(&mut self, at: usize, line: LogLine) {
        let rows = self.broken(&line.says);
        let Some(kept) = self.lines.get_mut(at) else { return };
        self.changes += 1;
        let before = kept.many();
        (kept.line, kept.rows) = (line, rows);
        let after = kept.many();
        if before != after {
            for later in self.lines.iter_mut().skip(at + 1) {
                later.top = later.top + after as u64 - before as u64;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(says: &str) -> Tone {
        if says.contains("error") { Tone::Danger } else { Tone::Neutral }
    }

    fn says(view: &LogView) -> Vec<&str> {
        view.lines().map(|line| line.says.as_str()).collect()
    }

    #[test]
    fn a_log_takes_only_what_is_new_in_a_feed() {
        let (mut feed, mut view) = (LogFeed::new(4), LogView::new("Nothing").with_signs());
        for line in ["one", "two", "three"] {
            feed.push(line, Tone::Neutral);
        }
        view.show(&feed);
        assert_eq!(says(&view), ["one", "two", "three"]);
        feed.grow(0, "half", false, tone);
        view.show(&feed);
        // Another stream comes between, and the first line is gone by then.
        feed.push("five", Tone::Warning);
        feed.grow(0, " and its end", true, tone);
        view.show(&feed);
        assert_eq!(says(&view), ["two", "three", "half and its end", "five"]);
        feed.grow(0, "another", true, tone);
        view.show(&feed);
        assert_eq!(says(&view), ["three", "half and its end", "five", "another"]);
        assert_eq!((view.first, view.fed.numbers.len()), (2, 4), "it wasn't filled again");
    }

    #[test]
    fn a_log_shows_the_lines_of_one_kind() {
        let (mut feed, mut view) = (LogFeed::new(100), LogView::new("Nothing").with_signs());
        for line in ["one", "an error", "two"] {
            feed.push(line, tone(line));
        }
        feed.show_only(Some(Tone::Danger));
        view.show(&feed);
        assert_eq!(says(&view), ["an error"]);
        assert_eq!(feed.count_of(Tone::Danger), 1);
        // A line that turns into an error is one from then on.
        feed.grow(1, "it is ", false, tone);
        view.show(&feed);
        assert_eq!(says(&view), ["an error"]);
        feed.grow(1, "an error too", false, tone);
        view.show(&feed);
        assert_eq!(says(&view), ["an error", "it is an error too"]);
        feed.clear();
        view.show(&feed);
        assert!(view.is_empty());
        feed.grow(1, "a new error", true, tone);
        view.show(&feed);
        assert_eq!(says(&view), ["a new error"], "the line that was cleared doesn't go on");
        feed.show_only(None);
        feed.push("and more", Tone::Neutral);
        view.show(&feed);
        assert_eq!(says(&view), ["a new error", "and more"]);
    }

    #[test]
    fn a_log_that_looked_away_for_long_is_filled_again() {
        let (mut feed, mut view) = (LogFeed::new(100), LogView::new("Nothing"));
        feed.grow(0, "0", false, tone);
        view.show(&feed);
        for at in 1..200 {
            feed.grow(0, &format!(" {at}"), false, tone);
        }
        view.show(&feed);
        assert_eq!(view.len(), 1);
        assert!(says(&view)[0].ends_with(" 199"));
    }
}
