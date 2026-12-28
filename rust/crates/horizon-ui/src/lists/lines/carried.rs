//! What is dragged over a list: the words at the pointer, and the line where it would land.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;

use super::LineList;
use crate::look::{corner, line, parts, space, text};
use crate::Paint;

/// How near the upper or the lower edge the lines begin to go past.
const EDGE: f32 = space::EDGE;
/// How much of the accent lies on the line where something would land, and on a whole list.
const LANDS: f32 = 0.18;
const LANDS_ALL: f32 = 0.05;

/// Where something that is dragged over a list would land.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Landing {
    Line(usize),
    /// Between two lines, above or below this one and as deep as it.
    Before(usize),
    After(usize),
    /// In what all of the list is about, such as a folder that has no line of its own.
    All,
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

    /// The line that could be dragged away from a point. Its icons and what is typed into it are pressed for something else.
    pub(crate) fn line_to_carry(&self, bounds: Rect, point: Vec2) -> Option<usize> {
        let is_typed = self
            .typed_place(bounds)
            .is_some_and(|place| place.contains(point));
        let is_free = !is_typed && self.tool_at(bounds, point).is_none();
        self.at(bounds, point).filter(|_| is_free)
    }

    /// How far down in a line a point is, from 0 at its upper edge to 1 at its lower one.
    pub(crate) fn share_of(&self, bounds: Rect, at: usize, point: Vec2) -> f32 {
        let place = self.place(bounds, at);
        ((point.y - place.y) / place.height.max(1.0)).clamp(0.0, 1.0)
    }

    /// The line between two lines where something would land.
    fn between(&self, bounds: Rect, at: usize, is_below: bool) -> Rect {
        let place = self.place(bounds, at);
        let y = if is_below { place.bottom() } else { place.y };
        let x = self.line(at).from(place);
        Rect::new(x, y - line::MARK * 0.5, (place.right() - x).max(0.0), line::MARK)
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
            let filled = match lands {
                Some(Landing::Line(at)) => Some((self.place(bounds, at), LANDS)),
                Some(Landing::All) => {
                    let wide = (bounds.width - space::NEAR * 2.0).max(0.0);
                    let x = bounds.x + space::NEAR;
                    Some((Rect::new(x, bounds.y, wide, bounds.height), LANDS_ALL))
                }
                Some(Landing::Before(at)) => {
                    canvas.fill_rect(self.between(bounds, at, false), t.ring());
                    None
                }
                Some(Landing::After(at)) => {
                    canvas.fill_rect(self.between(bounds, at, true), t.ring());
                    None
                }
                None => None,
            };
            if let Some((area, strength)) = filled {
                let radius = t.radius(corner::FIELD);
                canvas.rounded_rect(area, radius, t.accent.with_alpha(strength));
                canvas.stroke_rect(area, radius, line::THIN, t.ring());
            }
            if let Some(carried) = carried {
                let font = Font::ui();
                let wide = font.measure(&carried.says, text::NAME).x + space::NEAR * 2.0;
                let x = (carried.at.x + space::EDGE).min(bounds.right() - wide);
                let y = carried.at.y + space::GAP;
                let chip = Rect::new(x.max(bounds.x), y, wide, self.high);
                parts::plate(canvas, t, chip);
                parts::word_in_middle(canvas, &font, chip, &carried.says, text::NAME, t.ink());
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

    #[test]
    fn between_two_lines_is_a_line_as_deep_as_the_one_it_is_beside() {
        let mut list = list(3);
        let deep = ListLine { depth: 2, ..ListLine::default() };
        list.set_lines(vec![ListLine::default(), deep]);
        let [first, second] = [0, 1].map(|at| list.place(BOUNDS, at));
        assert_eq!(list.share_of(BOUNDS, 0, first.center()), 0.5);
        assert_eq!(list.share_of(BOUNDS, 0, second.center()), 1.0);
        let [above, below] = [false, true].map(|is_below| list.between(BOUNDS, 1, is_below));
        assert_eq!((above.center().y, below.center().y), (second.y, second.bottom()));
        assert!(above.x > list.between(BOUNDS, 0, true).x);
    }
}
