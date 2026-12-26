//! What was searched for and written in its place before. Every box that searches shares it, so what was looked for in one file
//! is there in the next one.

use std::cell::{Cell, RefCell};

use horizon_text::FindOptions;

/// The texts of one kind of box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recalled {
    Searches,
    Replacements,
}

thread_local! {
    /// The newest is the last one.
    static TEXTS: RefCell<[Vec<String>; 2]> = const { RefCell::new([Vec::new(), Vec::new()]) };
    /// How the last search went, whole words only or by a regular expression.
    static OPTIONS: Cell<FindOptions> = Cell::new(FindOptions::default());
}

/// Notes a search and how it went, so that the next one goes on with it, in whichever file that is.
pub fn searched(text: &str, options: FindOptions) {
    if !text.is_empty() {
        Recalled::Searches.note(text);
        OPTIONS.set(options);
    }
}

/// How the last search went.
pub fn last_options() -> FindOptions {
    OPTIONS.get()
}

impl Recalled {
    const MOST: usize = 50;

    fn with<R>(self, look: impl FnOnce(&mut Vec<String>) -> R) -> R {
        TEXTS.with_borrow_mut(|texts| look(&mut texts[self as usize]))
    }

    /// Notes what was searched for, or written in its place, as the newest.
    pub fn note(self, text: &str) {
        self.with(|texts| {
            if text.is_empty() || texts.last().is_some_and(|last| last == text) {
                return;
            }
            texts.retain(|known| known != text);
            texts.push(text.to_owned());
            let over = texts.len().saturating_sub(Self::MOST);
            texts.drain(..over);
        });
    }

    /// All of them, the newest last.
    pub fn all(self) -> Vec<String> {
        self.with(|texts| texts.clone())
    }

    /// What was kept from another time.
    pub fn restore(self, mut kept: Vec<String>) {
        kept.retain(|text| !text.is_empty());
        let over = kept.len().saturating_sub(Self::MOST);
        kept.drain(..over);
        self.with(|texts| *texts = kept);
    }
}

/// How far back a box has gone.
#[derive(Clone, Debug, Default)]
pub struct Recall {
    /// Counted from the newest one.
    at: Option<usize>,
    /// What was in the box before, which comes back after the newest one.
    typed: String,
    shown: String,
}

impl Recall {
    /// What the box shows after `now`, an older text or a newer one. `None` when there is no other.
    pub fn step(&mut self, texts: Recalled, now: &str, older: bool) -> Option<String> {
        // Whoever has written something begins with the newest one again.
        if self.at.is_none() || self.shown != now {
            *self = Self { at: None, typed: now.to_owned(), shown: now.to_owned() };
        }
        let (at, text) = texts.with(|texts| {
            let back = |at: usize| Some(texts[texts.len().checked_sub(at + 1)?].clone());
            if older {
                let next = self.at.map_or(0, |at| at + 1);
                // The one that is there already says nothing new.
                let next = if back(next).as_deref() == Some(now) { next + 1 } else { next };
                return Some((Some(next), back(next)?));
            }
            match self.at? {
                0 => Some((None, self.typed.clone())),
                at => Some((Some(at - 1), back(at - 1)?)),
            }
        })?;
        self.at = at;
        self.shown.clone_from(&text);
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_goes_back_to_what_was_searched_for_and_returns() {
        let searches = Recalled::Searches;
        searches.restore(Vec::new());
        let mut recall = Recall::default();
        assert_eq!(recall.step(searches, "new", true), None, "nothing was searched for");
        for text in ["one", "two", "one", "", "three", "three"] {
            searches.note(text);
        }
        assert_eq!(searches.all(), ["two", "one", "three"]);

        let mut shown = "new".to_owned();
        let mut go = |shown: &mut String, older| match recall.step(searches, shown, older) {
            Some(text) => *shown = text,
            None => shown.push('!'),
        };
        for (older, now) in [(true, "three"), (true, "one"), (true, "two"), (false, "one"), (false, "three"), (false, "new")] {
            go(&mut shown, older);
            assert_eq!(shown, now);
        }
        // There is nothing newer than what was typed.
        go(&mut shown, false);
        assert_eq!(shown, "new!");
        // Something new was written, so it begins with the newest one again.
        for (older, now) in [(true, "three"), (true, "one")] {
            go(&mut shown, older);
            assert_eq!(shown, now);
        }
        shown = "one more".to_owned();
        go(&mut shown, true);
        assert_eq!(shown, "three");

        // What is in the box isn't offered again.
        assert_eq!(Recall::default().step(searches, "three", true).as_deref(), Some("one"));
        assert_eq!(Recalled::Replacements.all(), Vec::<String>::new());
    }

    #[test]
    fn only_the_newest_ones_are_kept() {
        let many: Vec<String> = (0..80).map(|number| number.to_string()).collect();
        Recalled::Replacements.restore(many);
        Recalled::Replacements.note("last");
        let kept = Recalled::Replacements.all();
        assert_eq!((kept.len(), kept[0].as_str(), kept[49].as_str()), (50, "31", "last"));
    }
}
