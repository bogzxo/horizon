//! What a host keeps of the settings page between one page and the next.
//!
//! The C# page keeps which parts are folded down the left in a static, so it outlives the page and is shared by every
//! page of the process. Here nothing is global: the host makes a [`SettingsState`] for its session (or one per window,
//! when windows should fold on their own) and hands a clone of it to each page it makes with
//! [`SettingsPage::use_state`](super::SettingsPage::use_state). Pages with the same state see each other's folding the
//! next time they lay out, and a page made again after the window closed opens as the last one was left. A page given
//! no state keeps its folding to itself, as before.

use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

#[derive(Debug, Default)]
struct Folding {
    /// Counts the changes, so a page finds out cheaply whether the state moved since it looked.
    version: u64,
    parts: BTreeSet<String>,
    sections: BTreeSet<String>,
    advanced: BTreeSet<String>,
    /// Whether the first page with a part of its own has been made: it folds the other parts, the sections of all of
    /// them ran off the bottom. After that the folding is whoever's.
    first_open_done: bool,
}

/// The folding of the settings pages that share it: the parts folded down the left, the sections folded away and the
/// sections with their advanced settings open. Cloning gives another handle to the same state.
#[derive(Clone, Debug, Default)]
pub struct SettingsState {
    inner: Rc<RefCell<Folding>>,
}

/// What a page copies from the state, and what it hands back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Snapshot {
    pub parts: BTreeSet<String>,
    pub sections: BTreeSet<String>,
    pub advanced: BTreeSet<String>,
}

impl SettingsState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every part open and every section unfolded again, and the next page with a part of its own folding the others,
    /// the way a run starts (`SettingsPage.ForgetFolding`).
    pub fn forget(&self) {
        let mut inner = self.inner.borrow_mut();
        let version = inner.version + 1;
        *inner = Folding {
            version,
            ..Folding::default()
        };
    }

    /// Whether a part is folded down the left.
    pub fn is_part_collapsed(&self, part: &str) -> bool {
        self.inner.borrow().parts.contains(part)
    }

    /// The parts folded, in name order.
    pub fn collapsed_parts(&self) -> Vec<String> {
        self.inner.borrow().parts.iter().cloned().collect()
    }

    /// The sections folded away, in name order.
    pub fn folded_sections(&self) -> Vec<String> {
        self.inner.borrow().sections.iter().cloned().collect()
    }

    /// The sections that show their advanced settings, in name order.
    pub fn advanced_sections(&self) -> Vec<String> {
        self.inner.borrow().advanced.iter().cloned().collect()
    }

    /// Folds a part from outside any page, for a host that restores what it saved last time.
    pub fn set_part_collapsed(&self, part: &str, collapsed: bool) {
        let mut inner = self.inner.borrow_mut();
        let changed = if collapsed {
            inner.parts.insert(part.to_owned())
        } else {
            inner.parts.remove(part)
        };
        if changed {
            inner.version += 1;
        }
        // What a host sets is what it wants, no page folds the others over it
        inner.first_open_done = true;
    }

    pub(super) fn version(&self) -> u64 {
        self.inner.borrow().version
    }

    pub(super) fn snapshot(&self) -> Snapshot {
        let inner = self.inner.borrow();
        Snapshot {
            parts: inner.parts.clone(),
            sections: inner.sections.clone(),
            advanced: inner.advanced.clone(),
        }
    }

    /// What a page has now, put in the state when it differs. Returns the version after, which the page has seen.
    pub(super) fn store(&self, now: Snapshot) -> u64 {
        let mut inner = self.inner.borrow_mut();
        if inner.parts != now.parts
            || inner.sections != now.sections
            || inner.advanced != now.advanced
        {
            inner.parts = now.parts;
            inner.sections = now.sections;
            inner.advanced = now.advanced;
            inner.version += 1;
        }
        inner.version
    }

    /// The first page with a part of its own folds the other parts, once for the state. Returns whether it did.
    pub(super) fn first_open(&self, home: &str, parts: &[String]) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner.first_open_done || parts.len() < 2 {
            return false;
        }
        inner.first_open_done = true;
        for part in parts {
            if part != home {
                inner.parts.insert(part.clone());
            }
        }
        inner.version += 1;
        true
    }
}
