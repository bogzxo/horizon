//! Values over time, with a scale, marks for what happened, and a hand to go to a moment with.

mod panel;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};
use horizon_syntax::SyntaxKind;

use crate::accessibility::{AccessNode, Role};
use crate::look::{FAINT, Ink, control, corner, line, parts, space, text};
use crate::theme::Tone;
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};
pub use panel::{TimeAsk, TimeFace, TimeModel, TimePanel, TimePin};

/// The scale below the graph, and how far apart its numbers are at least.
const SCALE: f32 = 20.0;
const APART: f32 = 84.0;
/// The graph with values in it, and without.
const HIGH: f32 = 88.0;
const LOW: f32 = 34.0;
/// How near the pointer has to be to a mark.
const REACH: f32 = 5.0;
/// The room above and below a line of values.
const ROOM: f32 = 9.0;

/// A value over time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimeLine {
    pub name: String,
    pub ink: Ink,
    /// Moments and values, the oldest first. `NaN` leaves a gap.
    pub points: Vec<(f64, f32)>,
}

impl TimeLine {
    /// The value that held at a moment. Nobody knows it after the last one.
    fn value_at(&self, at: f64) -> Option<f32> {
        if self.points.last()?.0 < at {
            return None;
        }
        let after = self.points.partition_point(|point| point.0 <= at);
        let (_, value) = *self.points.get(after.checked_sub(1)?)?;
        value.is_finite().then_some(value)
    }

    /// The lowest and the highest value, with some room where there is only one.
    fn range(&self) -> Option<[f32; 2]> {
        let values = self.points.iter().map(|point| point.1);
        let [low, high] = values
            .filter(|value| value.is_finite())
            .fold([f32::INFINITY, f32::NEG_INFINITY], |[low, high], value| {
                [low.min(value), high.max(value)]
            });
        match high - low {
            span if span > 0.0 => Some([low, high]),
            span if span == 0.0 => Some([low - 1.0, high + 1.0]),
            _ => None,
        }
    }
}

/// Something that happened.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimeMark {
    pub at: f64,
    pub ink: Ink,
    pub says: String,
    /// A line through the whole graph with its words beside it, for what changes everything after it. The others are points at
    /// the foot of the graph.
    pub is_line: bool,
}

/// Lines of values over the same time. The hand is where a program looks at the moment. Dragging it, or the arrow keys, says
/// [`Action::Changed`], and [`Self::at`] is the moment somebody wants to see.
#[derive(Clone, Debug)]
pub struct TimeGraph {
    from: f64,
    to: f64,
    at: f64,
    /// How many units of time are a second. With 0 the scale counts the units.
    per_second: f64,
    /// What a unit of time is called.
    unit: String,
    lines: Vec<TimeLine>,
    marks: Vec<TimeMark>,
    /// The moments there are. The hand goes to the last one before a place, or to any whole unit without them.
    stops: Vec<f64>,
    is_held: bool,
    pointer: Option<Vec2>,
}

impl TimeGraph {
    /// `unit` is what a unit of time is called, such as "tick", and `per_second` how many of them are a second, or 0.
    pub fn new(unit: impl Into<String>, per_second: f64) -> Self {
        Self {
            from: 0.0,
            to: 0.0,
            at: 0.0,
            per_second,
            unit: unit.into(),
            lines: Vec::new(),
            marks: Vec::new(),
            stops: Vec::new(),
            is_held: false,
            pointer: None,
        }
    }

    /// The oldest and the newest moment, and where the hand is. The hand stays with somebody who holds it.
    pub fn set_time(&mut self, from: f64, to: f64, at: f64) {
        self.from = from;
        self.to = to.max(from);
        if !self.is_held {
            self.at = at.clamp(self.from, self.to);
        }
    }

    pub fn set_unit(&mut self, unit: impl Into<String>, per_second: f64) {
        self.unit = unit.into();
        self.per_second = per_second;
    }

    pub fn set_lines(&mut self, lines: Vec<TimeLine>) {
        self.lines = lines;
    }

    pub fn set_marks(&mut self, marks: Vec<TimeMark>) {
        self.marks = marks;
    }

    pub fn set_stops(&mut self, stops: Vec<f64>) {
        self.stops = stops;
    }

    pub const fn at(&self) -> f64 {
        self.at
    }

    /// Whether somebody drags the hand.
    pub const fn is_held(&self) -> bool {
        self.is_held
    }

    /// How high it is with its scale.
    pub fn whole(&self) -> f32 {
        SCALE + if self.lines.is_empty() { LOW } else { HIGH }
    }

    fn plot(bounds: Rect) -> Rect {
        let height = (bounds.height - SCALE).max(0.0);
        Rect::new(bounds.x, bounds.y, bounds.width, height)
    }

    fn x_of(&self, plot: Rect, at: f64) -> f32 {
        let span = (self.to - self.from).max(f64::MIN_POSITIVE);
        plot.x + ((at - self.from) / span).clamp(0.0, 1.0) as f32 * plot.width
    }

    /// The moment at a place, one of the stops where there are any.
    fn moment(&self, plot: Rect, x: f32) -> f64 {
        let share = f64::from(((x - plot.x) / plot.width.max(1.0)).clamp(0.0, 1.0));
        let wanted = (self.from + share * (self.to - self.from)).round();
        let before = self.stops.partition_point(|&stop| stop <= wanted);
        match self.stops.get(before.saturating_sub(1)) {
            Some(&stop) => stop,
            None => wanted,
        }
        .clamp(self.from, self.to)
    }

    /// The moment before or after the one the hand is at.
    pub fn next(&self, is_later: bool) -> Option<f64> {
        let (at, stops) = (self.at, &self.stops);
        let next = match (stops.is_empty(), is_later) {
            (true, true) => Some(at + 1.0),
            (true, false) => Some(at - 1.0),
            (false, true) => stops
                .get(stops.partition_point(|&stop| stop <= at))
                .copied(),
            (false, false) => stops[..stops.partition_point(|&stop| stop < at)]
                .last()
                .copied(),
        };
        next.filter(|next| (self.from..=self.to).contains(next))
    }

    fn go_to(&mut self, ctx: &mut EventCtx, at: f64) {
        if at != self.at {
            self.at = at;
            ctx.emit(Action::Changed);
        }
        ctx.redraw();
    }

    /// How far the numbers of the scale are apart, in units of the scale.
    fn step(&self, width: f32) -> f64 {
        let span = (self.to - self.from) / self.per_unit();
        let least = span * f64::from(APART / width.max(1.0));
        let decade = 10.0_f64.powf(least.max(1e-6).log10().floor());
        let step = [1.0, 2.0, 5.0, 10.0].map(|step| step * decade);
        let step = step.into_iter().find(|&step| step >= least);
        // Nothing lies between two units.
        let finest = if self.per_second > 0.0 { 0.1 } else { 1.0 };
        step.unwrap_or(decade * 10.0).max(finest)
    }

    /// How many units of time are one of the scale.
    const fn per_unit(&self) -> f64 {
        if self.per_second > 0.0 {
            self.per_second
        } else {
            1.0
        }
    }

    fn mark_at(&self, plot: Rect, x: f32) -> Option<&TimeMark> {
        let far = |mark: &TimeMark| (self.x_of(plot, mark.at) - x).abs();
        let near = self.marks.iter().filter(|mark| far(mark) <= REACH);
        near.min_by(|a, b| far(a).total_cmp(&far(b)))
    }

    /// A moment as words, with the seconds from the beginning.
    fn said(&self, at: f64) -> String {
        if self.per_second > 0.0 {
            let seconds = (at - self.from) / self.per_second;
            format!("{} {at}, {seconds:.1} s", self.unit)
        } else {
            format!("{} {at}", self.unit)
        }
    }

    fn paint_scale(&self, canvas: &mut Canvas, font: &Font, t: &Theme, plot: Rect) {
        let per_unit = self.per_unit();
        // Seconds are counted from the beginning, units by their own numbers.
        let begins = if self.per_second > 0.0 {
            self.from
        } else {
            0.0
        };
        let step = self.step(plot.width);
        let first = ((self.from - begins) / per_unit / step).ceil();
        let mut free = f32::NEG_INFINITY;
        for count in 0..512 {
            let number = (first + f64::from(count)) * step;
            let at = begins + number * per_unit;
            if at > self.to {
                break;
            }
            let x = self.x_of(plot, at).round();
            canvas.fill_rect(
                Rect::new(x, plot.y, line::THIN, plot.height),
                t.faint_line(),
            );
            let said = match (self.per_second > 0.0, step < 1.0) {
                (true, true) => format!("{number:.1} s"),
                (true, false) => format!("{number:.0} s"),
                _ => format!("{number:.0}"),
            };
            let wide = font.measure(&said, text::SMALL).x;
            // The first and the last one stay inside.
            let from = (x - wide * 0.5).clamp(plot.x, (plot.right() - wide).max(plot.x));
            if from > free {
                let place = Rect::new(from, plot.bottom(), wide + 1.0, SCALE);
                parts::word(canvas, font, place, &said, text::SMALL, t.quiet());
                free = from + wide + space::INNER;
            }
        }
    }

    /// The places of a line's values, in parts between its gaps. Of many values in one pixel only the ones that are seen.
    fn shape(&self, plot: Rect, line: &TimeLine) -> Vec<Vec<Vec2>> {
        let Some([low, high]) = line.range() else {
            return Vec::new();
        };
        let room = (plot.height - ROOM * 2.0).max(1.0);
        let place = |&(at, value): &(f64, f32)| {
            let y = plot.bottom() - ROOM - (value - low) / (high - low) * room;
            Vec2::new(self.x_of(plot, at), y)
        };
        let mut parts: Vec<Vec<Vec2>> = vec![Vec::new()];
        for point in &line.points {
            if !point.1.is_finite() {
                parts.push(Vec::new());
                continue;
            }
            let Some(part) = parts.last_mut() else {
                continue;
            };
            let here = place(point);
            // Of what falls into the same half pixel, one way up and one way down is enough.
            if let [.., before, last] = part.as_mut_slice()
                && here.x - before.x < 0.5
                && (here.y - last.y).signum() == (last.y - before.y).signum()
            {
                *last = here;
            } else {
                part.push(here);
            }
        }
        parts
    }

    fn paint_marks(&self, canvas: &mut Canvas, font: &Font, t: &Theme, plot: Rect) {
        let mut taken = f32::NEG_INFINITY;
        for mark in &self.marks {
            let (x, ink) = (self.x_of(plot, mark.at).round(), t.ink_by(mark.ink));
            if !mark.is_line {
                canvas.circle(
                    Vec2::new(x, plot.bottom() - control::POINT * 2.0),
                    control::POINT,
                    ink,
                );
                continue;
            }
            let thick = Rect::new(x - line::MARK * 0.5, plot.y, line::MARK, plot.height);
            canvas.fill_rect(thick, ink);
            let from = x + space::NEAR;
            let wide = font.measure(&mark.says, text::SMALL).x;
            if from > taken && from + wide <= plot.right() {
                let place = Rect::new(from, plot.y + line::MARK, wide + 1.0, SCALE);
                parts::word(canvas, font, place, &mark.says, text::SMALL, ink);
                taken = from + wide + space::INNER;
            }
        }
    }

    fn paint_hand(&self, canvas: &mut Canvas, font: &Font, t: &Theme, plot: Rect) {
        let is_back = self.at < self.to;
        let ink = if is_back { t.held() } else { t.quiet() };
        let x = self.x_of(plot, self.at).round();
        let hand = Rect::new(
            x - line::MARK * 0.5,
            plot.y - line::MARK,
            line::MARK,
            plot.height + line::MARK * 2.0,
        );
        canvas.fill_rect(hand, ink);
        let Some(first) = self.lines.first() else {
            canvas.circle(
                Vec2::new(x, plot.center().y),
                control::POINT + line::THIN,
                ink,
            );
            return;
        };
        let (Some([low, high]), Some(value)) = (first.range(), first.value_at(self.at)) else {
            return;
        };
        let room = (plot.height - ROOM * 2.0).max(1.0);
        let y = plot.bottom() - ROOM - (value - low) / (high - low) * room;
        canvas.circle(Vec2::new(x, y), control::POINT + line::THIN, ink);
        let said = short(value);
        let wide = font.measure(&said, text::SMALL).x;
        let right = x + space::GAP;
        let from = if right + wide <= plot.right() {
            right
        } else {
            x - space::GAP - wide
        };
        let top = (y - SCALE * 0.5).clamp(plot.y, (plot.bottom() - SCALE).max(plot.y));
        let place = Rect::new(from, top, wide + 1.0, SCALE);
        parts::word(canvas, font, place, &said, text::SMALL, ink);
    }
}

/// A number with as many places behind the point as are worth reading.
fn short(value: f32) -> String {
    let places = match value.abs() {
        size if size >= 100.0 => 0,
        size if size >= 10.0 => 1,
        _ => 2,
    };
    let said = format!("{value:.places$}");
    if said.contains('.') {
        said.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        said
    }
}

impl Widget for TimeGraph {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let mark = self.marks.iter().find(|mark| mark.at == self.at);
        let mark = mark.map(|mark| mark.says.clone());
        let values = self.lines.iter().filter_map(|line| {
            let value = line.value_at(self.at)?;
            Some(format!("{} {}", line.name, short(value)))
        });
        let says: Vec<_> = mark.into_iter().chain(values).collect();
        Some(
            AccessNode::new(Role::Slider, "Time", bounds)
                .with_value(self.said(self.at))
                .describing(says.join(", "))
                .disabled(self.to <= self.from),
        )
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x, self.whole())
    }

    fn focusable(&self) -> bool {
        self.to > self.from
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let is_there = self.to > self.from && Self::plot(bounds).contains(point);
        is_there.then_some(Cursor::Pointer)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let plot = Self::plot(bounds);
        if self.is_held || self.to <= self.from || !plot.contains(point) {
            return None;
        }
        let mark = self.mark_at(plot, point.x);
        let at = mark.map_or_else(|| self.moment(plot, point.x), |mark| mark.at);
        let mut said = self.said(at);
        if let Some(mark) = mark.filter(|mark| !mark.says.is_empty()) {
            said = format!("{}\n{said}", mark.says);
        }
        for line in &self.lines {
            if let Some(value) = line.value_at(at) {
                said = format!("{said}\n{} {}", line.name, short(value));
            }
        }
        Some(said)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let plot = Self::plot(ctx.bounds);
        if plot.is_empty() {
            return;
        }
        let (font, t) = (ctx.font, ctx.theme);
        let canvas = &mut *ctx.canvas;
        canvas.rounded_rect(plot, t.radius(corner::FIELD), t.field());
        if self.to <= self.from {
            return;
        }
        self.paint_scale(canvas, font, t, plot);
        let hand = self.x_of(plot, self.at);
        let before = Rect::new(plot.x, plot.y, hand - plot.x, plot.height);
        let after = Rect::new(hand, plot.y, plot.right() - hand, plot.height);
        for line in &self.lines {
            let ink = t.ink_by(line.ink);
            for part in self.shape(plot, line) {
                // What comes after the moment that is looked at is fainter.
                for (side, share) in [(before, 1.0), (after, FAINT)] {
                    canvas.clipped(side, |canvas| {
                        let ink = ink.with_alpha(ink.a * share);
                        canvas.polyline(&part, line::CARET, ink);
                    });
                }
            }
        }
        self.paint_marks(canvas, font, t, plot);
        self.paint_hand(canvas, font, t, plot);
        if ctx.focus_visible() {
            parts::ring(ctx.canvas, ctx.theme, plot, corner::FIELD);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let plot = Self::plot(ctx.bounds);
        if self.to <= self.from {
            return;
        }
        match &event.event {
            InputEvent::MouseMotion(point) => {
                if self.is_held {
                    let at = self.moment(plot, point.x);
                    self.go_to(ctx, at);
                    ctx.consume();
                }
                self.pointer = Some(*point);
            }
            InputEvent::Pointer(pointer) if pointer.button == MouseButton::Left => {
                match pointer.phase {
                    Phase::Down if ctx.bounds.contains(pointer.position) => {
                        self.is_held = true;
                        ctx.capture();
                        let at = self.moment(plot, pointer.position.x);
                        self.go_to(ctx, at);
                    }
                    Phase::Up | Phase::Cancel if self.is_held => {
                        self.is_held = false;
                        ctx.release();
                        ctx.redraw();
                    }
                    _ => return,
                }
                ctx.consume();
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                let second = self.per_unit().max(1.0);
                let far = |by: f64| Some((self.at + by).clamp(self.from, self.to));
                let at = match key {
                    Key::Left => self.next(false),
                    Key::Right => self.next(true),
                    Key::PageUp => far(-second),
                    Key::PageDown => far(second),
                    Key::Home => Some(self.from),
                    Key::End => Some(self.to),
                    _ => return,
                };
                if let Some(at) = at {
                    self.go_to(ctx, at);
                }
                ctx.consume();
            }
            _ => {}
        }
    }
}

impl From<Tone> for Ink {
    fn from(tone: Tone) -> Self {
        Self::Tone(tone)
    }
}

impl From<SyntaxKind> for Ink {
    fn from(kind: SyntaxKind) -> Self {
        Self::Code(kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph() -> TimeGraph {
        let mut graph = TimeGraph::new("tick", 60.0);
        graph.set_time(0.0, 600.0, 412.0);
        graph.set_lines(vec![TimeLine {
            name: "vy".into(),
            ink: SyntaxKind::Property.into(),
            points: vec![(0.0, 0.0), (112.0, 7.27), (151.0, 0.0), (412.0, 7.0)],
        }]);
        graph
    }

    #[test]
    fn the_scale_counts_seconds() {
        let graph = graph();
        assert_eq!(graph.step(1500.0), 1.0, "10 s in 1500 px");
        assert_eq!(graph.step(300.0), 5.0);
        let mut steps = TimeGraph::new("step", 0.0);
        steps.set_time(0.0, 6.0, 0.0);
        assert_eq!(steps.step(1500.0), 1.0, "there is no half step");
    }

    #[test]
    fn a_value_holds_until_the_next_one() {
        let graph = graph();
        let value = |at| graph.lines[0].value_at(at);
        assert_eq!(
            [
                value(-1.0),
                value(111.0),
                value(112.0),
                value(300.0),
                value(500.0)
            ],
            [None, Some(0.0), Some(7.27), Some(0.0), None]
        );
        assert_eq!(
            [7.27, 48.0, 1234.5, -0.5].map(short),
            ["7.27", "48", "1234", "-0.5"]
        );
    }

    #[test]
    fn the_hand_only_goes_where_there_is_something() {
        let mut graph = graph();
        assert_eq!(
            (graph.next(false), graph.next(true)),
            (Some(411.0), Some(413.0))
        );
        graph.set_stops(vec![0.0, 200.0, 400.0, 600.0]);
        assert_eq!(
            (graph.next(false), graph.next(true)),
            (Some(400.0), Some(600.0))
        );
        let plot = Rect::new(0.0, 0.0, 600.0, 80.0);
        assert_eq!(
            [0.0, 399.0, 401.0, 900.0].map(|x| graph.moment(plot, x)),
            [0.0, 200.0, 400.0, 600.0]
        );
        graph.set_time(0.0, 600.0, 600.0);
        assert_eq!(graph.next(true), None);
    }

    #[test]
    fn the_hand_is_dragged_and_stays_with_who_holds_it() {
        use crate::Ui;
        use horizon_input::InputState;
        use horizon_layout::{Fill, Style};
        let bounds = Rect::new(0.0, 0.0, 600.0, 108.0);
        let mut ui = Ui::new();
        let id = ui.add(graph());
        ui.set_style(
            id,
            Style {
                fill: Fill::Both,
                ..Style::default()
            },
        );
        let mut input = InputState::default();
        let mut push = |ui: &mut Ui, event| {
            input.push(event);
            ui.update(&input, bounds, 0.016);
            input.end_frame();
            ui.drain_actions().count()
        };
        let at = |x: f32| Vec2::new(x, 40.0);
        push(&mut ui, InputEvent::moved(at(100.0)));
        assert_eq!(
            push(
                &mut ui,
                InputEvent::mouse(MouseButton::Left, true, at(100.0))
            ),
            1
        );
        push(&mut ui, InputEvent::moved(at(200.0)));
        let graph = ui.get_mut::<TimeGraph>(id).expect("the graph");
        assert!(graph.is_held());
        graph.set_time(0.0, 600.0, 599.0);
        assert_eq!(graph.at(), 200.0);
        push(
            &mut ui,
            InputEvent::mouse(MouseButton::Left, false, at(200.0)),
        );
        assert!(!ui.get::<TimeGraph>(id).expect("the graph").is_held());
    }
}
