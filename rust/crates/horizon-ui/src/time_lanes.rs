//! What happened at the same time, in lanes below each other: where the time of a frame goes, and which worker did what meanwhile.

use std::ops::Range;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, ScrollUnit};

use crate::accessibility::{AccessNode, Role};
use crate::look::{Ink, OFF, State, corner, height, line, parts, space, text};
use crate::motion::ScrollEase;
use crate::theme::Tone;
use crate::{Appearance, EventCtx, Paint, Theme, Widget};

/// The column with the names.
const NAMES: f32 = 120.0;
/// The scroll bar at the right.
const BAR: f32 = 10.0;

/// Something that took time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stretch {
    pub from: f32,
    pub long: f32,
    pub ink: Ink,
    pub says: String,
    /// All there is to know about it, for the tooltip.
    pub tip: String,
    /// How wide it is at least, so that it can be found. What comes after it in the lane gives way.
    pub least: f32,
    /// When the first lane began it, and when it waited for it.
    pub begun: Option<[f32; 2]>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lane {
    pub name: String,
    pub stretches: Vec<Stretch>,
    /// What it says as long as nothing is in it.
    pub empty: String,
}

impl Lane {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), ..Self::default() }
    }
}

/// A moment with a line through all lanes, such as when a frame has to be ready.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Limit {
    pub at: f32,
    pub says: String,
}

/// Lanes with stretches of time in them. All of them begin at 0 and end at the same moment.
#[derive(Clone, Debug, Default)]
pub struct TimeLanes {
    lanes: Vec<Lane>,
    limits: Vec<Limit>,
    /// The moment at the right end.
    whole: f32,
    /// How high one is.
    row: f32,
    scroll_y: f32,
    ease: ScrollEase,
}

impl TimeLanes {
    /// `whole` is how much time there is from the left to the right end.
    pub fn new(whole: f32) -> Self {
        Self { whole: whole.max(f32::EPSILON), row: height::CHIP, ease: ScrollEase::new(), ..Self::default() }
    }

    #[must_use]
    pub fn with_limits(mut self, limits: Vec<Limit>) -> Self {
        self.limits = limits;
        self
    }

    pub fn set_lanes(&mut self, lanes: Vec<Lane>) {
        self.lanes = lanes;
    }

    pub fn lanes(&self) -> &[Lane] {
        &self.lanes
    }

    fn head(&self) -> f32 {
        if self.limits.is_empty() { 0.0 } else { self.row }
    }

    fn most(&self, bounds: Rect) -> f32 {
        (self.head() + self.lanes.len() as f32 * self.row - bounds.height).max(0.0)
    }

    /// The part of `bounds` in which time goes by.
    fn track(bounds: Rect) -> Rect {
        Rect::new(bounds.x + NAMES, bounds.y, (bounds.width - NAMES - BAR).max(0.0), bounds.height)
    }

    fn x_of(&self, track: Rect, at: f32) -> f32 {
        track.x + track.width * (at / self.whole).clamp(0.0, 1.0)
    }

    fn lane(&self, bounds: Rect, at: usize) -> Rect {
        let track = Self::track(bounds);
        let y = bounds.y + self.head() + at as f32 * self.row - self.scroll_y;
        Rect::new(track.x, y + line::THIN, track.width, self.row - line::MARK)
    }

    /// Those that can be seen, also in part.
    fn seen(&self, bounds: Rect) -> Range<usize> {
        let from = ((self.scroll_y - self.head()) / self.row).max(0.0) as usize;
        let end = ((self.scroll_y + bounds.height - self.head()) / self.row).max(0.0).ceil() as usize;
        from.min(self.lanes.len())..end.min(self.lanes.len())
    }

    /// Where the stretches of a lane are. One gives way to the one before it, and one without any room left has none.
    fn places(&self, bounds: Rect, at: usize) -> Vec<Option<Rect>> {
        let (track, lane) = (Self::track(bounds), self.lane(bounds, at));
        let mut free = track.x;
        let place = |stretch: &Stretch| {
            let from = self.x_of(track, stretch.from).max(free);
            let wide = (track.width * stretch.long / self.whole).max(stretch.least).max(line::MARK);
            let wide = wide.min(track.right() - from);
            if wide < line::MARK {
                return None;
            }
            free = from + wide + line::MARK;
            Some(Rect::new(from, lane.y, wide, lane.height))
        };
        self.lanes[at].stretches.iter().map(place).collect()
    }

    fn at(&self, bounds: Rect, point: Vec2) -> Option<&Stretch> {
        if !bounds.contains(point) {
            return None;
        }
        self.seen(bounds).find_map(|at| {
            let places = self.places(bounds, at);
            let under = places.iter().position(|place| place.is_some_and(|place| place.contains(point)))?;
            self.lanes[at].stretches.get(under)
        })
    }

    fn scroll_by(&mut self, ctx: &mut EventCtx, by: f32) {
        let to = (self.scroll_y + by).clamp(0.0, self.most(ctx.bounds));
        if to != self.scroll_y {
            self.ease.stop();
            self.scroll_y = to;
            ctx.redraw();
        }
        ctx.consume();
    }

    fn thumb(&self, bounds: Rect) -> Option<Rect> {
        let most = self.most(bounds);
        (most > 0.0).then(|| {
            let high = (bounds.height * bounds.height / (bounds.height + most)).max(18.0).min(bounds.height);
            let y = bounds.y + (self.scroll_y / most).min(1.0) * (bounds.height - high);
            Rect::new(bounds.right() - space::NEAR, y, space::NEAR, high)
        })
    }
}

/// From the place in the first lane that began something to it, and from its end to where it was waited for.
fn wires(canvas: &mut Canvas, place: Rect, first: f32, [begun, waited]: [f32; 2], ink: Color) {
    let y = place.center().y;
    let soft = ink.with_alpha(OFF);
    canvas.line(Vec2::new(begun, first), Vec2::new(begun, y), line::THIN, soft);
    canvas.line(Vec2::new(begun, y), Vec2::new(place.x, y), line::THIN, soft);
    canvas.circle(Vec2::new(begun, first), line::MARK, ink);
    canvas.line(Vec2::new(place.right(), y), Vec2::new(waited, y), line::THIN, soft);
    canvas.line(Vec2::new(waited, y), Vec2::new(waited, first), line::THIN, soft);
    for side in [-space::TIGHT, space::TIGHT] {
        canvas.line(Vec2::new(waited + side, first + space::TIGHT), Vec2::new(waited, first), line::THIN, ink);
    }
}

impl Widget for TimeLanes {
    fn theme_changed(&mut self, theme: &Theme) {
        self.row = theme.rows().field;
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x, self.head() + self.lanes.len() as f32 * self.row)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (t, font, bounds) = (ctx.theme, ctx.font, ctx.bounds);
        let track = Self::track(bounds);
        ctx.canvas.clipped(bounds, |canvas| {
            let seen = self.seen(bounds);
            for at in seen.clone() {
                let place = self.lane(bounds, at);
                let name = Rect::new(bounds.x, place.y, NAMES - space::INNER, place.height);
                parts::word(canvas, font, name, &self.lanes[at].name, text::SIDE, t.quiet());
                canvas.rounded_rect(place, t.radius(corner::FIELD), t.field());
            }
            let first = self.lane(bounds, 0);
            for limit in &self.limits {
                let x = self.x_of(track, limit.at);
                let down = Rect::new(x, first.y, line::THIN, (bounds.bottom() - first.y).max(0.0));
                canvas.fill_rect(down, t.quiet().with_alpha(OFF));
                let words = Rect::new(x, first.y - self.row, (track.right() - x).max(0.0), self.row);
                parts::word(canvas, font, words, &limit.says, text::SMALL, t.quiet());
            }
            for at in seen {
                let lane = &self.lanes[at];
                if lane.stretches.is_empty() && !lane.empty.is_empty() {
                    let place = self.lane(bounds, at);
                    let words = Rect::new(place.x + space::INNER, place.y, (place.width - space::INNER).max(0.0), place.height);
                    parts::word(canvas, font, words, &lane.empty, text::SMALL, t.quiet());
                }
                for (stretch, place) in lane.stretches.iter().zip(self.places(bounds, at)) {
                    let Some(place) = place else { continue };
                    let ink = t.ink_by(stretch.ink);
                    if let Some(begun) = stretch.begun {
                        wires(canvas, place, first.bottom(), begun.map(|at| self.x_of(track, at)), ink);
                    }
                    parts::stretch(canvas, font, t, place, ink, &stretch.says);
                }
            }
        });
        if ctx.focus_visible() {
            parts::ring(ctx.canvas, t, bounds, 0.0);
        }
        if let Some(thumb) = self.thumb(bounds) {
            parts::scroll(ctx.canvas, t, thumb, State::Rest);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::Scroll(scroll) if ctx.bounds.contains(event.mouse) => {
                let (most, delta) = (self.most(ctx.bounds), scroll.pixels(ctx.bounds.size()).y);
                if most <= 0.0 {
                    return;
                }
                if scroll.unit == ScrollUnit::Lines && Appearance::motion_speed() > 0.0 {
                    self.ease.wheel(self.scroll_y, -delta, most);
                    ctx.consume();
                    ctx.redraw();
                } else {
                    self.scroll_by(ctx, -delta);
                }
            }
            InputEvent::Key { key, down: true, .. } if ctx.focused => match key {
                Key::Up => self.scroll_by(ctx, -self.row),
                Key::Down => self.scroll_by(ctx, self.row),
                Key::PageUp => self.scroll_by(ctx, -ctx.bounds.height),
                Key::PageDown => self.scroll_by(ctx, ctx.bounds.height),
                Key::Home => self.scroll_by(ctx, f32::MIN),
                Key::End => self.scroll_by(ctx, f32::MAX),
                _ => {}
            },
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let most = self.most(ctx.bounds);
        self.ease.clamp(most);
        let _ = self.ease.take_needs_frame();
        let to = self.ease.step(self.scroll_y.min(most), dt, Appearance::motion_speed()).clamp(0.0, most);
        if to != self.scroll_y {
            self.scroll_y = to;
            ctx.redraw();
        }
        if self.ease.needs_frame() {
            ctx.request_smooth();
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let stretch = self.at(bounds, point)?;
        let says = if stretch.tip.is_empty() { &stretch.says } else { &stretch.tip };
        Some(says.clone()).filter(|says| !says.is_empty())
    }

    /// Each lane with what is in it.
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let lanes = self.lanes.iter().enumerate().map(|(at, lane)| {
            let says: Vec<&str> = lane.stretches.iter().map(|stretch| stretch.says.as_str()).collect();
            let says = if says.is_empty() { lane.empty.clone() } else { says.join(", ") };
            AccessNode::new(Role::Row, &lane.name, self.lane(bounds, at)).describing(says)
        });
        Some(AccessNode::new(Role::Table, "", bounds).with_children(lanes))
    }
}

/// How serious it is that a frame took this long, in milliseconds.
#[must_use]
pub fn tone_of_frame(ms: f32, budget: f32) -> Option<Tone> {
    match ms {
        ms if ms <= budget + 0.5 => None,
        ms if ms <= budget * 2.0 => Some(Tone::Warning),
        _ => Some(Tone::Danger),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUNDS: Rect = Rect::new(10.0, 20.0, 1000.0, 120.0);

    fn stretch(from: f32, long: f32, least: f32) -> Stretch {
        Stretch { from, long, least, says: format!("{long} ms"), ..Stretch::default() }
    }

    fn lanes(many: usize) -> TimeLanes {
        let mut lanes = TimeLanes::new(25.0).with_limits(vec![Limit { at: 16.7, says: "60 FPS".into() }]);
        let lane = |at| Lane { stretches: vec![stretch(1.0, 0.01, 24.0), stretch(1.1, 5.0, 0.0), stretch(24.99, 9.0, 0.0)], ..Lane::new(format!("Worker {at}")) };
        lanes.set_lanes((0..many).map(lane).collect());
        lanes
    }

    #[test]
    fn a_short_stretch_can_be_found_and_the_next_one_gives_way() {
        let lanes = lanes(1);
        let track = TimeLanes::track(BOUNDS);
        let places = lanes.places(BOUNDS, 0);
        let [Some(short), Some(long), last] = places[..] else { panic!("{places:?}") };
        assert_eq!(short.width, 24.0);
        assert_eq!(long.x, short.right() + line::MARK, "they don't lie on each other");
        assert_eq!(long.width, track.width / 5.0);
        assert!(last.is_none_or(|last| last.right() <= track.right()), "nothing goes past the end");
        assert_eq!(lanes.at(BOUNDS, short.center()).map(|stretch| stretch.long), Some(0.01));
        assert_eq!(lanes.tooltip_at(BOUNDS, long.center()).as_deref(), Some("5 ms"));
    }

    #[test]
    fn only_the_lanes_in_sight_are_worked_on() {
        let mut lanes = lanes(1000);
        assert!(lanes.seen(BOUNDS).len() <= (BOUNDS.height / lanes.row) as usize + 1);
        lanes.scroll_y = lanes.most(BOUNDS);
        let seen = lanes.seen(BOUNDS);
        assert_eq!(seen.end, 1000);
        assert!(seen.len() <= (BOUNDS.height / lanes.row) as usize + 2);
        assert!((lanes.lane(BOUNDS, 999).bottom() - BOUNDS.bottom()).abs() <= line::MARK);
    }

    #[test]
    fn a_frame_that_took_too_long_says_so() {
        assert_eq!([10.0, 17.0, 30.0, 40.0].map(|ms| tone_of_frame(ms, 16.7)), [None, None, Some(Tone::Warning), Some(Tone::Danger)]);
    }
}
