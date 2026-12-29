//! What a whole is made of, as a bar in several colors with a word for each part.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;

use crate::accessibility::{AccessNode, Role};
use crate::look::{control, height, parts, space, text};
use crate::theme::Tone;
use crate::{Paint, Widget};

/// How high the bar is, which is also the least that is seen of a part.
const BAR: f32 = control::POINT * 2.0;
/// The room of the words below it.
const WORDS: f32 = height::BUTTON;

/// A part of a [`ShareBar`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Share {
    pub value: f32,
    pub tone: Tone,
    /// What it is called, with how much it is, such as "12 passed".
    pub says: String,
}

impl Share {
    pub fn new(value: f32, tone: Tone, says: impl Into<String>) -> Self {
        Self {
            value,
            tone,
            says: says.into(),
        }
    }
}

/// A bar in several colors, such as how many tests passed and how many failed. Below it each part says what it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShareBar {
    pub shares: Vec<Share>,
    /// What the shares are of. What none of them has stays empty.
    pub whole: f32,
    /// At the right end below the bar, the first of these there is room for.
    pub notes: Vec<String>,
}

impl ShareBar {
    pub const HEIGHT: f32 = BAR + WORDS;

    /// Where each part of the bar is that has something, from the left.
    fn places(&self, bar: Rect) -> impl Iterator<Item = (&Share, Rect)> {
        let whole = self
            .shares
            .iter()
            .map(|share| share.value)
            .sum::<f32>()
            .max(self.whole);
        let mut x = bar.x;
        let live = self.shares.iter().filter(|share| share.value > 0.0);
        live.map(move |share| {
            // What there is little of is seen beside what there is much of.
            let wide = (bar.width * share.value / whole).max(bar.height);
            let gap = if x > bar.x { space::HAIR } else { 0.0 };
            let begin = (x + gap).min(bar.right());
            let place = Rect::new(begin, bar.y, (wide - gap).min(bar.right() - begin), bar.height);
            x += wide;
            (share, place)
        })
    }
}

impl Widget for ShareBar {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let live = self.shares.iter().filter(|share| share.value > 0.0);
        let says: Vec<_> = live.map(|share| share.says.as_str()).collect();
        let note = self.notes.first().map_or("", String::as_str);
        Some(AccessNode::new(Role::Label, says.join(", "), bounds).describing(note))
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x, Self::HEIGHT)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (t, font, bounds) = (ctx.theme, ctx.font, ctx.bounds);
        let bar = Rect::new(bounds.x, bounds.y, bounds.width, BAR);
        let line = Rect::new(bounds.x, bar.bottom(), bounds.width, WORDS);
        ctx.canvas.rounded_rect(bar, BAR * 0.5, t.filled());
        let mut end = line.x;
        for (share, place) in self.places(bar) {
            let ink = t.ink_of(share.tone);
            ctx.canvas.rounded_rect(place, BAR * 0.5, ink);
            if end > line.x {
                let between = Rect::new(end, line.y, line.right() - end, line.height);
                end = parts::word(ctx.canvas, font, between, ", ", text::NAME, t.quiet());
                end += space::TIGHT;
            }
            let room = Rect::new(end, line.y, (line.right() - end).max(0.0), line.height);
            end = parts::word(ctx.canvas, font, room, &share.says, text::NAME, ink);
        }
        let left = (line.right() - end - space::GAP).max(0.0);
        let room = Rect::new(end + space::GAP, line.y, left, line.height);
        let fits = |said: &&String| font.measure(said, text::SIDE).x <= room.width;
        if let Some(note) = self.notes.iter().find(fits) {
            parts::word_at_end(ctx.canvas, font, room, note, text::SIDE, t.quiet());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_few_that_failed_are_seen_among_thousands_that_passed() {
        let bar = ShareBar {
            shares: vec![
                Share::new(9_998.0, Tone::Success, "9998 passed"),
                Share::new(0.0, Tone::Warning, "0 slow"),
                Share::new(2.0, Tone::Danger, "2 failed"),
            ],
            whole: 20_000.0,
            ..ShareBar::default()
        };
        let area = Rect::new(10.0, 0.0, 300.0, BAR);
        let places: Vec<(&Share, Rect)> = bar.places(area).collect();
        assert_eq!(places.len(), 2, "nothing is said of what there is none of");
        assert!((places[0].1.width - 150.0).abs() < 0.1);
        assert!(places[1].1.width >= BAR - space::HAIR);
        assert!(places[0].1.right() < places[1].1.x);
    }

    #[test]
    fn it_stays_in_its_room() {
        let bar = ShareBar {
            shares: (0..20)
                .map(|_| Share::new(1.0, Tone::Success, "1"))
                .collect(),
            ..ShareBar::default()
        };
        let area = Rect::new(0.0, 0.0, 40.0, BAR);
        assert!(
            bar.places(area)
                .all(|(_, place)| place.right() <= 40.0 && place.width >= 0.0)
        );
    }
}
