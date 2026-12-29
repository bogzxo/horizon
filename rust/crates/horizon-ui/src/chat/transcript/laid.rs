//! The entries of a chat as they are laid out for a width. Only what comes in sight is broken into lines. All others are about as
//! high as they will be until then, so a long chat opens as fast as a short one.

use std::collections::HashSet;

use horizon_graphics::Font;

use super::blocks::Fonts;
use super::question::{ChatQuestion, Laid as LaidQuestion};
use super::{ChatEntry, LINE, Lines, OWN_SHARE, lay_out};
use crate::look::{height, space, text};

/// About how wide a letter is, as a share of its height.
const LETTER: f32 = 0.5;

/// A place in a chat: so far below the top of an entry. The entry behind the last one is what stands at the end, such as a question.
/// Those that are higher up are smaller.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub(super) struct Place {
    pub(super) entry: usize,
    pub(super) down: f32,
}

impl Place {
    /// The beginning, with the room above the first entry.
    pub(super) const TOP: Self = Self { entry: 0, down: -space::EDGE };
}

#[derive(Default)]
struct Row {
    lines: Option<Lines>,
    /// More was said since the lines were made.
    has_grown: bool,
    high: f32,
}

pub(super) struct Laid {
    pub(super) wide: f32,
    pub(super) fonts: Fonts,
    rows: Vec<Row>,
    /// How far below the beginning each entry is, and what stands at the end.
    tops: Vec<f64>,
    /// How many of them are right. The others follow from the heights once they are needed.
    right: usize,
    pub(super) questions: Vec<LaidQuestion>,
    /// How often an entry was broken into lines.
    pub(super) laid_out: usize,
}

fn is_step(entries: &[ChatEntry], at: usize) -> bool {
    matches!(entries.get(at), Some(ChatEntry::Step(_)))
}

/// About how high an entry gets, from how long it is.
fn guess(entry: &ChatEntry, wide: f32) -> f32 {
    let rows = |said: &str, px: f32, wide: f32| {
        let breaks = said.bytes().filter(|byte| *byte == b'\n').count();
        let full = said.len() as f32 * px * LETTER / wide;
        (full + breaks as f32 * 0.5).ceil().max(1.0) * LINE
    };
    match entry {
        ChatEntry::Own { says, .. } => rows(says, text::NAME, wide * OWN_SHARE) + space::GAP * 2.0,
        ChatEntry::Answer(says) => rows(says, text::NAME, wide),
        ChatEntry::Notice(says) => rows(says, text::SIDE, wide),
        ChatEntry::Trouble { says, .. } => rows(says, text::NAME, wide) + space::GAP * 3.0 + height::BUTTON,
        ChatEntry::Step(_) => super::super::step::ROW,
    }
}

impl Laid {
    pub(super) fn new(font: &Font, wide: f32) -> Self {
        Self { wide, fonts: Fonts::of(font), rows: Vec::new(), tops: Vec::new(), right: 0, questions: Vec::new(), laid_out: 0 }
    }

    /// Has a row for each entry and lines for each question.
    pub(super) fn follow(&mut self, entries: &[ChatEntry], questions: &[ChatQuestion]) {
        if self.rows.len() != entries.len() {
            self.rows.truncate(entries.len());
            let first = self.rows.len();
            // The room behind the last one depends on what follows it.
            self.right = self.right.min(first);
            self.rows.extend(entries[first..].iter().map(|entry| Row { high: guess(entry, self.wide), ..Row::default() }));
        }
        if self.questions.len() != questions.len() {
            self.questions = questions.iter().map(|question| LaidQuestion::new(question, &self.fonts, self.wide)).collect();
        }
    }

    /// An entry is another one now, or the same with more at its end.
    pub(super) fn changed(&mut self, at: usize, has_grown: bool) {
        // The room before it depends on what it is.
        self.right = self.right.min(at);
        if let Some(row) = self.rows.get_mut(at) {
            row.has_grown |= has_grown;
            if !has_grown {
                (row.lines, row.has_grown) = (None, false);
            }
        }
    }

    pub(super) fn lines(&self, at: usize) -> Option<&Lines> {
        self.rows.get(at)?.lines.as_ref()
    }

    /// Breaks an entry into lines, if it isn't yet.
    pub(super) fn fill(&mut self, entries: &[ChatEntry], turned: &HashSet<usize>, at: usize) {
        let row = &mut self.rows[at];
        let has_grown = std::mem::take(&mut row.has_grown);
        match (&mut row.lines, &entries[at]) {
            (Some(Lines::Answer(said)), ChatEntry::Answer(text)) if has_grown => said.grow(&self.fonts, text, self.wide),
            (Some(_), _) if !has_grown => return,
            (lines, entry) => *lines = Some(lay_out(&self.fonts, entry, turned.contains(&at), self.wide)),
        }
        self.laid_out += 1;
        let high = row.lines.as_ref().map_or(0.0, |lines| lines.high(&entries[at]));
        if high != row.high {
            row.high = high;
            self.right = self.right.min(at + 1);
        }
    }

    pub(super) fn high(&self, at: usize) -> f32 {
        self.rows[at].high
    }

    /// How far it is from the top of an entry to that of the next one. Steps stand close together.
    pub(super) fn reach(&self, entries: &[ChatEntry], at: usize) -> f32 {
        self.rows[at].high + if is_step(entries, at) && is_step(entries, at + 1) { 0.0 } else { space::EDGE }
    }

    /// How far below the beginning a place is.
    pub(super) fn depth(&mut self, entries: &[ChatEntry], place: Place) -> f64 {
        self.tops.resize(self.rows.len() + 1, 0.0);
        if self.right == 0 {
            (self.tops[0], self.right) = (f64::from(space::EDGE), 1);
        }
        while self.right <= place.entry {
            self.tops[self.right] = self.tops[self.right - 1] + f64::from(self.reach(entries, self.right - 1));
            self.right += 1;
        }
        self.tops[place.entry] + f64::from(place.down)
    }

    /// The place that is so much further down or up. Everything on the way there is broken into lines, so nothing jumps.
    pub(super) fn walk(&mut self, entries: &[ChatEntry], turned: &HashSet<usize>, from: Place, by: f32) -> Place {
        let Place { mut entry, mut down } = from;
        entry = entry.min(entries.len());
        down += by;
        while down < 0.0 && entry > 0 {
            entry -= 1;
            self.fill(entries, turned, entry);
            down += self.reach(entries, entry);
        }
        while entry < entries.len() {
            self.fill(entries, turned, entry);
            let reach = self.reach(entries, entry);
            if down < reach {
                break;
            }
            down -= reach;
            entry += 1;
        }
        if entry == 0 {
            down = down.max(Place::TOP.down);
        }
        Place { entry, down }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(many: usize) -> Vec<ChatEntry> {
        let entry = |at: usize| match at % 4 {
            0 => ChatEntry::Own { says: format!("Question {at}"), above: String::new(), named: Vec::new() },
            1 | 2 => ChatEntry::Step(super::super::ChatStep { says: format!("Read {at}"), ..Default::default() }),
            _ => ChatEntry::Answer("A sentence that is long enough to need more than one row.\n\n".repeat(at % 7 + 1)),
        };
        (0..many).map(entry).collect()
    }

    fn laid(entries: &[ChatEntry]) -> Laid {
        let mut laid = Laid::new(&Font::ui(), 500.0);
        laid.follow(entries, &[]);
        laid
    }

    #[test]
    fn a_way_there_and_back_ends_where_it_began() {
        let (entries, turned) = (entries(400), HashSet::new());
        let mut laid = laid(&entries);
        let from = Place { entry: 200, down: 3.0 };
        for by in [-2000.0, -30.0, 14.0, 2500.0] {
            let there = laid.walk(&entries, &turned, from, by);
            assert_eq!(laid.depth(&entries, there) - laid.depth(&entries, from), f64::from(by), "{by}");
            assert_eq!(laid.walk(&entries, &turned, there, -by), from, "{by}");
        }
        assert!(laid.laid_out < 200, "only what was on the way: {}", laid.laid_out);
        assert_eq!(laid.walk(&entries, &turned, Place { entry: 1, down: 0.0 }, -9000.0), Place::TOP);
    }

    #[test]
    fn a_height_that_was_guessed_becomes_the_right_one() {
        let (entries, turned) = (entries(40), HashSet::new());
        let mut laid = laid(&entries);
        let end = Place { entry: 40, down: 0.0 };
        let guessed = laid.depth(&entries, end);
        (0..40).for_each(|at| laid.fill(&entries, &turned, at));
        let right = laid.depth(&entries, end);
        let sum: f64 = (0..40).map(|at| f64::from(laid.reach(&entries, at))).sum();
        assert!((right - sum - f64::from(space::EDGE)).abs() < 0.01);
        assert!(guessed > right * 0.5 && guessed < right * 2.0, "{guessed} for {right}");
    }
}
