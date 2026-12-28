//! Where the lines of a list come from.

use std::collections::HashMap;
use std::rc::Rc;

use super::ListLine;

/// So many lines are kept as they were made. A screen has fewer, so nothing that is in sight is made twice.
const MOST_MADE: usize = 512;

/// Where a [`LineList`](super::LineList) gets its lines from. It asks for those that are in sight, so there may be any number of
/// them, and each may take some time, such as the one for the colors of its code.
///
/// The list keeps what it was given until it gets another source, so a source is something that stays as it is.
pub trait LineSource {
    fn count(&self) -> usize;

    fn line(&self, at: usize) -> ListLine;

    /// Whether the line is the head of a part. A list whose heads stand apart asks this of every line, so it has to be quick.
    fn is_head(&self, at: usize) -> bool {
        self.line(at).is_head
    }

    /// Whether all lines have the usual height. If not, the list asks each of them, also the ones that aren't in sight.
    fn is_even(&self) -> bool {
        true
    }

    /// How high a line is in a list whose lines usually have the height `usual`.
    fn height(&self, at: usize, usual: f32) -> f32 {
        self.line(at).height(usual)
    }

    /// Whether these are the lines of a text, which stand as close to each other as in an editor.
    fn is_text(&self) -> bool {
        false
    }

    /// Which line it is, whatever stands above it by then. A list that gets other lines leaves the one that is read where it is,
    /// if its source knows that.
    fn id(&self, _at: usize) -> Option<u64> {
        None
    }

    /// The line that the one at `at` belongs to, where the left arrow key goes.
    fn parent(&self, at: usize) -> Option<usize> {
        let depth = self.line(at).depth;
        (0..at).rev().find(|&above| {
            let above = self.line(above);
            above.opens.is_some() && above.depth < depth
        })
    }
}

impl LineSource for Vec<ListLine> {
    fn count(&self) -> usize {
        self.len()
    }

    fn line(&self, at: usize) -> ListLine {
        self.get(at).cloned().unwrap_or_default()
    }

    fn is_head(&self, at: usize) -> bool {
        self.get(at).is_some_and(|line| line.is_head)
    }

    fn is_even(&self) -> bool {
        self.iter().all(|line| line.high.is_none() && line.second.is_none())
    }

    fn height(&self, at: usize, usual: f32) -> f32 {
        self.get(at).map_or(usual, |line| line.height(usual))
    }

    fn parent(&self, at: usize) -> Option<usize> {
        let depth = self.get(at)?.depth;
        self[..at]
            .iter()
            .rposition(|above| above.opens.is_some() && above.depth < depth)
    }
}

/// The lines of a source that were made already.
#[derive(Default)]
pub(super) struct Made(HashMap<usize, Rc<ListLine>>);

impl Made {
    pub(super) fn line(&mut self, source: &dyn LineSource, at: usize) -> Rc<ListLine> {
        if let Some(line) = self.0.get(&at) {
            return Rc::clone(line);
        }
        if self.0.len() >= MOST_MADE {
            self.0.clear();
        }
        let line = Rc::new(source.line(at));
        self.0.insert(at, Rc::clone(&line));
        line
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}
