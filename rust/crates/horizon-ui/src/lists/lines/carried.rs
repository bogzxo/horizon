//! What is dragged over a list: the words at the pointer, and the line where it would land.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::Modifiers;

use super::LineList;
use crate::look::{corner, line, parts, space, text};
use crate::Paint;

/// How near the upper or the lower edge the lines begin to go past.
const EDGE: f32 = space::EDGE;
/// How much of the height of a line at its upper and its lower edge is for what goes beside it.
const QUARTER: f32 = 0.25;
/// How much of the accent lies on the line where something would land, and on a whole list.
const LANDS: f32 = 0.18;
const LANDS_ALL: f32 = 0.05;

/// Where something that is dragged over a list would land.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Landing {
    Line(usize),
    /// Between two lines, above this one and as far in as it is.
    Above(usize),
    /// Between two lines, below this one and as far in as it is.
    Below(usize),
    /// In what all of the list is about, such as a folder that has no line of its own.
    All,
}

/// Which part of a line the pointer is over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    /// The upper quarter, for what goes before the line.
    Above,
    #[default]
    On,
    /// The lower quarter, for what goes behind it.
    Below,
}

/// Where something that is dragged is over a list, and the keys that are held with it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Over {
    /// `None` below the last line.
    pub line: Option<usize>,
    pub side: Side,
    pub keys: Modifiers,
}

impl Over {
    /// Whether the key for a copy is held.
    #[must_use]
    pub fn copies(self) -> bool {
        self.keys.primary()
    }
}

/// What goes with the pointer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Carried {
    pub at: Vec2,
    pub says: String,
    pub lands: Option<Landing>,
}

impl LineList {
    /// Shows what goes with the pointer. No line is under the pointer meanwhile.
    pub(crate) fn carry(&mut self, carried: Option<Carried>) {
        if carried.is_some() {
            self.pointer = None;
        }
        self.carried = carried;
    }

    /// Marks where something from elsewhere would land, such as files that another program holds over the window.
    pub const fn set_landing(&mut self, landing: Option<Landing>) {
        self.landing = landing;
    }

    /// Where a point is over the list, `None` beside it.
    #[must_use]
    pub fn over(&self, bounds: Rect, point: Vec2, keys: Modifiers) -> Option<Over> {
        if !bounds.contains(point) {
            return None;
        }
        let line = self.at(bounds, point);
        let side = line.map_or(Side::On, |at| {
            let down = (point.y - self.place(bounds, at).y) / self.high;
            match down {
                down if down < QUARTER => Side::Above,
                down if down > 1.0 - QUARTER => Side::Below,
                _ => Side::On,
            }
        });
        Some(Over { line, side, keys })
    }

    /// Where the line is drawn that says something lands between two lines.
    fn between(&self, bounds: Rect, at: usize, is_below: bool) -> Rect {
        let place = self.place(bounds, at);
        let x = self.line(at).from(place);
        let y = if is_below { place.bottom() } else { place.y };
        let lowest = (bounds.bottom() - line::MARK).max(bounds.y);
        let y = (y - line::MARK * 0.5).clamp(bounds.y, lowest);
        Rect::new(x, y, (place.right() - x).max(0.0), line::MARK)
    }

    /// The line that could be dragged away from a point. Its icons and what is typed into it are pressed for something else.
    pub(crate) fn line_to_carry(&self, bounds: Rect, point: Vec2) -> Option<usize> {
        let is_typed = self
            .typed_place(bounds)
            .is_some_and(|place| place.contains(point));
        let is_free = !is_typed && self.tool_at(bounds, point).is_none();
        self.at(bounds, point).filter(|_| is_free)
    }

    /// Lets so many lines go past when something is held at the upper or the lower edge. True when there were some.
    pub(crate) fn scroll_at_edge(&mut self, bounds: Rect, point: Vec2, lines: f32) -> bool {
        self.fit(bounds);
        let by = if !bounds.contains(point) {
            return false;
        } else if point.y < bounds.y + EDGE {
            -lines
        } else if point.y > bounds.bottom() - EDGE {
            lines
        } else {
            return false;
        };
        let most = self.max_scroll(bounds.height);
        let scroll = (self.scroll_y + by * self.high).clamp(0.0, most);
        if scroll == self.scroll_y {
            return false;
        }
        self.scroll_ease.stop();
        self.scroll_y = scroll;
        true
    }

    pub(super) fn paint_carried(&self, ctx: &mut Paint<'_>) {
        let (t, bounds) = (ctx.theme, ctx.bounds);
        let carried = self.carried.as_ref();
        let lands = carried.map_or(self.landing, |carried| carried.lands);
        ctx.canvas.clipped(bounds, |canvas| {
            if let Some(lands) = lands {
                let (area, strength) = match lands {
                    Landing::Line(at) => (self.place(bounds, at), LANDS),
                    Landing::Above(at) | Landing::Below(at) => {
                        let is_below = matches!(lands, Landing::Below(_));
                        (self.between(bounds, at, is_below), 1.0)
                    }
                    Landing::All => {
                        let wide = (bounds.width - space::NEAR * 2.0).max(0.0);
                        let x = bounds.x + space::NEAR;
                        (Rect::new(x, bounds.y, wide, bounds.height), LANDS_ALL)
                    }
                };
                let radius = t.radius(corner::FIELD);
                canvas.rounded_rect(area, radius, t.accent.with_alpha(strength));
                canvas.stroke_rect(area, radius, line::THIN, t.ring());
            }
            if let Some(carried) = carried {
                parts::held_words(canvas, t, bounds, carried.at, self.high, &carried.says);
            }
        });
    }

    /// What is wrong with what somebody types, below its line and over the one there.
    pub(super) fn paint_wrong(&self, ctx: &mut Paint<'_>, field: Rect) {
        let Some(says) = &self.wrong else { return };
        let (t, font) = (ctx.theme, Font::ui());
        let below = field.bottom() + line::MARK;
        let is_below = below + field.height <= ctx.bounds.bottom();
        let y = if is_below {
            below
        } else {
            field.y - line::MARK - field.height
        };
        let plate = Rect::new(field.x, y, field.width, field.height);
        parts::plate(ctx.canvas, t, plate);
        let x = plate.x + space::NEAR;
        let wide = (plate.width - space::NEAR * 2.0).max(0.0);
        let room = Rect::new(x, plate.y, wide, plate.height);
        parts::word(ctx.canvas, &font, room, says, text::SIDE, t.wrong());
    }
}

#[cfg(test)]
mod tests {
    use super::super::ListLine;
    use super::*;

    const BOUNDS: Rect = Rect::new(0.0, 0.0, 200.0, 100.0);

    fn list(many: usize) -> LineList {
        let line = |at: usize| ListLine {
            name: at.to_string(),
            ..ListLine::default()
        };
        let mut list = LineList::new("");
        list.set_lines((0..many).map(line).collect());
        list
    }

    #[test]
    fn the_edges_of_a_line_are_for_what_goes_beside_it() {
        let list = list(3);
        let high = list.high;
        let over = |y: f32| list.over(BOUNDS, Vec2::new(50.0, y), Modifiers::default());
        let sides = [0.1, 0.5, 0.9].map(|share| over(high * (1.0 + share)));
        let wanted = [Side::Above, Side::On, Side::Below];
        assert_eq!(sides.map(|over| over.map(|over| (over.line, over.side))), wanted.map(|side| Some((Some(1), side))));
        assert_eq!(over(98.0).map(|over| over.line), Some(None), "below the last line");
        assert_eq!(over(101.0), None, "beside the list");
    }

    #[test]
    fn a_line_between_two_others_begins_where_their_names_do() {
        let mut list = list(2);
        let deep = ListLine { depth: 1, ..ListLine::default() };
        list.set_lines(vec![ListLine::default(), deep]);
        let (upper, lower) = (list.between(BOUNDS, 0, true), list.between(BOUNDS, 1, false));
        assert_eq!(upper.y, lower.y, "the same gap");
        assert_eq!(lower.x - upper.x, space::STEP);
        assert!(list.between(BOUNDS, 0, false).y >= BOUNDS.y);
    }

    #[test]
    fn lines_go_past_at_the_edges_and_stop_at_the_ends() {
        let mut list = list(20);
        let (top, bottom) = (Vec2::new(50.0, 2.0), Vec2::new(50.0, 98.0));
        assert!(!list.scroll_at_edge(BOUNDS, top, 1.0), "it is at its top");
        assert!(!list.scroll_at_edge(BOUNDS, BOUNDS.center(), 1.0));
        assert!(list.scroll_at_edge(BOUNDS, bottom, 1.0));
        assert_eq!(list.scroll_y, list.high);
        assert!(list.scroll_at_edge(BOUNDS, bottom, 100.0));
        assert!(!list.scroll_at_edge(BOUNDS, bottom, 1.0));
        assert!(list.scroll_at_edge(BOUNDS, top, 100.0));
        assert_eq!(list.scroll_y, 0.0);
    }
}
