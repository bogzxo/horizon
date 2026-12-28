//! Where everything on the page stands, in a window of any size.

use glam::Vec2;
use horizon_core::Rect;

use crate::look::{card, height, space};

/// The column with what can be done, and the room between it and the cards, in a small and in a large window.
const COLUMN: f32 = 380.0;
const BETWEEN: [f32; 2] = [48.0, 96.0];
/// How wide the cards are at the least beside the column, and at the most.
const CARDS: [f32; 2] = [520.0, 1_000.0];
/// The width of everything in a window that is too narrow for both.
const ALONE: f32 = 560.0;
/// The heights of the large card and of the thumbnail of a small one, as shares of their widths and at the least.
const LARGE: (f32, f32) = (0.43, 190.0);
const SMALL: (f32, f32) = (0.52, 70.0);
/// From this width on three small cards stand beside each other, and below it two.
const THREE: f32 = 720.0;
/// A window that is less high has everything closer together.
const ROOMY: f32 = 760.0;
const BARS: f32 = 3.0;

/// How many there are of everything.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Counts {
    pub things: usize,
    pub has_steps: bool,
    pub more: usize,
    pub cards: usize,
}

/// The first steps: the head, a bar for each of them, and the next one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct StepsAt {
    pub head: Rect,
    pub bars: Rect,
    pub next: Rect,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Places {
    pub mark: Rect,
    pub name: Rect,
    pub version: Rect,
    pub things: Vec<Rect>,
    /// The thin lines between the parts of the column.
    pub rules: Vec<Rect>,
    pub steps: Option<StepsAt>,
    pub more: Vec<Rect>,
    /// The first one is the large card. There are fewer than asked for if there is no room beside the others.
    pub cards: Vec<Rect>,
    pub foot: Rect,
    /// How far it can be scrolled.
    pub overflow: f32,
}

/// Puts one thing below the other.
struct Column {
    x: f32,
    y: f32,
    width: f32,
}

impl Column {
    fn take(&mut self, high: f32) -> Rect {
        let area = Rect::new(self.x, self.y, self.width, high);
        self.y += high;
        area
    }
}

impl Places {
    pub(super) fn of(room: Rect, counts: Counts, scroll: f32) -> Self {
        let margin = space::APART;
        let inside = (room.width - margin * 2.0).max(0.0);
        let is_wide = inside >= COLUMN + BETWEEN[0] + CARDS[0];
        let is_close = room.height < ROOMY;
        let column = if is_wide { COLUMN } else { inside.min(ALONE) };

        let mut places = Self::default();
        let mut at = Column { x: 0.0, y: 0.0, width: column };
        places.add_column(&mut at, counts, is_close);
        let below = at.y;
        let (cards, whole) = if is_wide {
            let between = if inside >= COLUMN + BETWEEN[1] + CARDS[1] * 0.9 { BETWEEN[1] } else { BETWEEN[0] };
            let cards = (inside - COLUMN - between).min(CARDS[1]);
            at = Column { x: COLUMN + between, y: 0.0, width: cards };
            (room.height - margin * 2.0, COLUMN + between + cards)
        } else {
            at.y += margin;
            (f32::INFINITY, column)
        };
        places.add_cards(&mut at, counts.cards, cards);

        let whole = Vec2::new(whole, below.max(at.y));
        let free = (Vec2::new(room.width, room.height) - whole) * 0.5;
        places.overflow = (whole.y + margin * 2.0 - room.height).max(0.0);
        let by = room.min() + free.max(Vec2::splat(margin)) - Vec2::new(0.0, scroll.clamp(0.0, places.overflow));
        places.move_by(by.round());
        places
    }

    fn add_column(&mut self, at: &mut Column, counts: Counts, is_close: bool) {
        let either = |roomy: f32, close: f32| if is_close { close } else { roomy };
        let brand = at.take(either(92.0, 60.0));
        self.mark = Rect::new(brand.x, brand.y, brand.height, brand.height);
        let words = Rect::from_corners(Vec2::new(self.mark.right() + space::STEP, brand.y), brand.max());
        let version = height::CHIP;
        let name = either(54.0, 38.0);
        let top = words.center().y - (name + version) * 0.5;
        self.name = Rect::new(words.x, top, words.width, name);
        self.version = Rect::new(words.x, self.name.bottom(), words.width, version);
        at.y += either(40.0, space::STEP);

        let line = either(height::HEAD, height::BUTTON);
        self.things = (0..counts.things).map(|_| at.take(line)).collect();
        let mut rule = |at: &mut Column| {
            at.y += either(space::EDGE, space::INNER);
            self.rules.push(at.take(1.0));
            at.y += either(space::EDGE, space::INNER);
        };
        if counts.has_steps {
            rule(at);
            let head = at.take(height::CHIP);
            at.y += space::INNER;
            let bars = at.take(BARS);
            at.y += space::NEAR;
            self.steps = Some(StepsAt { head, bars, next: at.take(line) });
        }
        if counts.more > 0 {
            rule(at);
            self.more = (0..counts.more).map(|_| at.take(either(34.0, height::BUTTON))).collect();
        }
    }

    /// The cards in what is left of `high`. The large one gets less high first, then the thumbnails of the small ones.
    fn add_cards(&mut self, at: &mut Column, count: usize, high: f32) {
        if count == 0 {
            return;
        }
        let gap = space::STEP;
        let beside = if at.width >= THREE { 3 } else { 2 };
        let small = beside.min(count - 1);
        let wide = (at.width - gap * (beside as f32 - 1.0)) / beside as f32;
        let foot = space::GAP + height::CHIP;
        let rest = |picture: f32| if small == 0 { foot } else { gap + picture + card::CAPTION + foot };
        let picture = (wide * SMALL.0).round();
        let picture = picture.min((high - LARGE.1 - rest(0.0)).max(SMALL.1));
        let large = (at.width * LARGE.0).round().min((high - rest(picture)).max(LARGE.1));
        self.cards.push(at.take(large));
        if small > 0 {
            at.y += gap;
            let row = at.take(picture + card::CAPTION);
            let one = |nth: usize| Rect::new(row.x + nth as f32 * (wide + gap), row.y, wide, row.height);
            self.cards.extend((0..small).map(one));
        }
        at.y += space::GAP;
        self.foot = at.take(height::CHIP);
    }

    fn move_by(&mut self, by: Vec2) {
        let one = [&mut self.mark, &mut self.name, &mut self.version, &mut self.foot];
        let steps = self.steps.iter_mut().flat_map(|steps| [&mut steps.head, &mut steps.bars, &mut steps.next]);
        let many = [&mut self.things, &mut self.rules, &mut self.more, &mut self.cards];
        for area in one.into_iter().chain(steps).chain(many.into_iter().flatten()) {
            *area = area.translate(by);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Counts = Counts { things: 5, has_steps: true, more: 3, cards: 4 };

    /// Everything that can be pressed or read.
    fn areas(places: &Places) -> Vec<Rect> {
        let steps = places.steps.iter().flat_map(|steps| [steps.head, steps.bars, steps.next]);
        let brand = [places.mark, places.name, places.version, places.foot];
        brand.into_iter().chain(steps).chain([&places.things, &places.more, &places.cards].into_iter().flatten().copied()).collect()
    }

    #[test]
    fn nothing_lies_over_anything_else_in_any_window() {
        for width in [320.0, 500.0, 760.0, 1000.0, 1100.0, 1532.0, 1920.0, 3840.0] {
            for height in [300.0, 480.0, 640.0, 820.0, 1000.0, 2000.0] {
                let room = Rect::new(48.0, 44.0, width, height);
                let places = Places::of(room, ALL, 0.0);
                let areas = areas(&places);
                for (at, area) in areas.iter().enumerate() {
                    assert!(area.x >= room.x && area.right() <= room.right() + 0.5, "{area:?} in {room:?}");
                    assert!(area.y >= room.y && area.width > 0.0 && area.height > 0.0, "{area:?} in {room:?}");
                    for other in &areas[at + 1..] {
                        let is_apart = area.intersection(*other).is_none_or(|shared| shared.width.min(shared.height) <= 0.5);
                        assert!(is_apart, "{area:?} and {other:?} in {room:?}");
                    }
                }
                // Scrolled to its end all of it was on show once.
                let end = Places::of(room, ALL, f32::MAX);
                assert!(self::areas(&end).iter().all(|area| area.bottom() <= room.bottom()), "{room:?}");
            }
        }
    }

    #[test]
    fn a_full_window_looks_like_the_sheet_and_scrolls_nothing() {
        let places = Places::of(Rect::new(0.0, 44.0, 1920.0, 1010.0), ALL, 0.0);
        assert_eq!(places.overflow, 0.0);
        assert_eq!(places.cards.len(), 4);
        assert_eq!((places.cards[0].width, places.cards[0].height), (1000.0, 430.0));
        assert_eq!(places.things[0].width, 380.0);
        assert_eq!(places.cards[0].x - places.things[0].right(), 96.0);
        // Both begin at the same height.
        assert_eq!(places.cards[0].y, places.mark.y);
        // A panel below it leaves half of the height. The cards get smaller before anything has to be scrolled.
        let less = Places::of(Rect::new(0.0, 44.0, 1920.0, 620.0), ALL, 0.0);
        assert_eq!(less.overflow, 0.0);
        assert!(less.cards[0].height < 430.0 && less.cards.len() == 4);
    }

    #[test]
    fn a_new_profile_has_neither_steps_nor_cards_and_still_a_place_for_the_rest() {
        let few = Counts { things: 5, has_steps: false, more: 2, cards: 0 };
        let places = Places::of(Rect::new(0.0, 0.0, 1200.0, 800.0), few, 0.0);
        assert!(places.steps.is_none() && places.cards.is_empty());
        assert_eq!((places.rules.len(), places.more.len()), (1, 2));
    }
}
