//! Two panes with a line between them that is dragged to give one of them more room.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use super::{clamp01, px};
use crate::look::parts;
use crate::widget::Cursor;
use crate::{Action, EventCtx, Paint, Widget};

/// How far apart in seconds two presses are at the most to put the line back into the middle.
const DOUBLE: f64 = 0.35;
/// How narrow the place to take the line is at the least.
const GRIP: f32 = 5.0;
/// The share an arrow key moves the line by.
const STEP: f32 = 0.02;

/// Which way two panes lie.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SplitAxis {
    /// Beside each other.
    #[default]
    Horizontal,
    /// Above each other.
    Vertical,
}

impl SplitAxis {
    /// The pointer over the line between the panes.
    pub const fn cursor(self) -> Cursor {
        match self {
            Self::Horizontal => Cursor::ResizeHorizontal,
            Self::Vertical => Cursor::ResizeVertical,
        }
    }
}

/// Two panes with a line between them that is dragged, moved with the arrow keys and put back into the middle with a double
/// click.
///
/// It lies over both panes and only takes the pointer on the line. Whoever has the panes places them by
/// [`Self::first_rect`] and [`Self::second_rect`], and does so again when [`Action::Changed`] comes. Pressing the line leaves
/// the keyboard where it is.
#[derive(Clone, Debug)]
pub struct Splitter {
    pub axis: SplitAxis,
    /// The share of the room the first pane has.
    pub ratio: f32,
    /// How long the first pane is at the least. When there isn't enough room for both, they share it evenly.
    pub min_first: f32,
    /// How long the second pane is at the least.
    pub min_second: f32,
    /// How far the panes are apart.
    pub gap: f32,
    /// How near to the middle the line stays in it while it is dragged.
    pub snap: f32,
    /// How far from the middle of the line it was taken, while it is dragged.
    held: Option<f32>,
    pressed_at: Option<f64>,
}

impl Default for Splitter {
    fn default() -> Self {
        Self::horizontal(0.5)
    }
}

impl Splitter {
    /// How far apart two panes usually are.
    pub const GAP: f32 = 5.0;

    pub fn new(axis: SplitAxis, ratio: f32) -> Self {
        Self {
            axis,
            ratio: clamp01(ratio),
            min_first: 40.0,
            min_second: 40.0,
            gap: Self::GAP,
            snap: 0.0,
            held: None,
            pressed_at: None,
        }
    }

    /// Two panes beside each other.
    pub fn horizontal(ratio: f32) -> Self {
        Self::new(SplitAxis::Horizontal, ratio)
    }

    /// Two panes above each other.
    pub fn vertical(ratio: f32) -> Self {
        Self::new(SplitAxis::Vertical, ratio)
    }

    /// With how long each pane is at the least.
    #[must_use]
    pub const fn with_least(mut self, first: f32, second: f32) -> Self {
        self.min_first = first;
        self.min_second = second;
        self
    }

    /// With how near to the middle the line stays in it.
    #[must_use]
    pub const fn with_snap(mut self, snap: f32) -> Self {
        self.snap = snap;
        self
    }

    pub const fn is_dragged(&self) -> bool {
        self.held.is_some()
    }

    /// How long both panes are together.
    fn room(&self, bounds: Rect) -> f32 {
        let whole = match self.axis {
            SplitAxis::Horizontal => bounds.width,
            SplitAxis::Vertical => bounds.height,
        };
        (px(whole) - px(self.gap)).max(0.0)
    }

    /// How long the first pane is, in whole units.
    fn first(&self, bounds: Rect) -> f32 {
        let room = self.room(bounds);
        let (first, second) = (px(self.min_first), px(self.min_second));
        if room <= first + second {
            return (room * 0.5).round();
        }
        (room * clamp01(self.ratio))
            .round()
            .clamp(first, room - second)
    }

    /// The gap between the panes.
    pub fn handle_rect(&self, bounds: Rect) -> Rect {
        let (at, gap) = (self.first(bounds), px(self.gap));
        match self.axis {
            SplitAxis::Horizontal => Rect::new(bounds.x + at, bounds.y, gap, bounds.height),
            SplitAxis::Vertical => Rect::new(bounds.x, bounds.y + at, bounds.width, gap),
        }
    }

    /// The place of the pane at the left or above.
    pub fn first_rect(&self, bounds: Rect) -> Rect {
        let long = self.first(bounds);
        match self.axis {
            SplitAxis::Horizontal => Rect::new(bounds.x, bounds.y, long, bounds.height),
            SplitAxis::Vertical => Rect::new(bounds.x, bounds.y, bounds.width, long),
        }
    }

    /// The place of the pane at the right or below.
    pub fn second_rect(&self, bounds: Rect) -> Rect {
        let line = self.handle_rect(bounds);
        match self.axis {
            SplitAxis::Horizontal => Rect::new(
                line.right(),
                bounds.y,
                (bounds.right() - line.right()).max(0.0),
                bounds.height,
            ),
            SplitAxis::Vertical => Rect::new(
                bounds.x,
                line.bottom(),
                bounds.width,
                (bounds.bottom() - line.bottom()).max(0.0),
            ),
        }
    }

    /// Gives the first pane a share of the room, as far as both keep what they need at the least. Says whether anything
    /// changed.
    pub fn set_ratio(&mut self, ratio: f32, bounds: Rect) -> bool {
        let room = self.room(bounds);
        let (first, second) = (px(self.min_first), px(self.min_second));
        if room <= first + second || !ratio.is_finite() {
            return false;
        }
        let was = self.ratio;
        self.ratio = ratio.clamp(first / room, 1.0 - second / room);
        (was - self.ratio).abs() > 0.0001
    }

    /// Where a point is along both panes.
    fn along(&self, bounds: Rect, point: Vec2) -> f32 {
        match self.axis {
            SplitAxis::Horizontal => point.x - bounds.x,
            SplitAxis::Vertical => point.y - bounds.y,
        }
    }

    /// Where the line can be taken, which is a little more than it when the gap is narrow.
    fn grip(&self, bounds: Rect) -> Rect {
        let line = self.handle_rect(bounds);
        let more = ((GRIP - px(self.gap)) * 0.5).max(0.0);
        match self.axis {
            SplitAxis::Horizontal => {
                Rect::new(line.x - more, line.y, line.width + more * 2.0, line.height)
            }
            SplitAxis::Vertical => {
                Rect::new(line.x, line.y - more, line.width, line.height + more * 2.0)
            }
        }
    }

    fn drag_to(&mut self, ctx: &mut EventCtx, point: Vec2) {
        let Some(held) = self.held else { return };
        let room = self.room(ctx.bounds);
        let first = self.along(ctx.bounds, point) - held - px(self.gap) * 0.5;
        let near = (first - room * 0.5).abs() < self.snap;
        let ratio = if near { 0.5 } else { first / room.max(1.0) };
        if self.set_ratio(ratio, ctx.bounds) {
            ctx.emit(Action::Changed);
            ctx.redraw();
        }
    }

    fn let_go(&mut self, ctx: &mut EventCtx) {
        self.held = None;
        ctx.release();
        ctx.redraw();
    }
}

impl Widget for Splitter {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(px(available.x).max(100.0), px(available.y).max(40.0))
    }

    /// The panes below it get everything that isn't on the line.
    fn contains_hit_point(&self, bounds: Rect, _font: &Font, point: Vec2) -> bool {
        self.is_dragged() || self.grip(bounds).contains(point)
    }

    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        Some(self.axis.cursor())
    }

    fn leaves_focus(&self) -> bool {
        true
    }

    fn focusable(&self) -> bool {
        true
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let line = self.handle_rect(ctx.bounds);
        let is_lit = self.is_dragged() || ctx.hovered || ctx.pressed;
        parts::split_line(ctx.canvas, ctx.theme, line, self.axis, is_lit);
        if ctx.focus_visible() {
            parts::ring(ctx.canvas, ctx.theme, line, 0.0);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::Pointer(pointer) => match pointer.phase {
                Phase::Down
                    if pointer.button == MouseButton::Left
                        && self.grip(ctx.bounds).contains(pointer.position) =>
                {
                    let is_double = self
                        .pressed_at
                        .is_some_and(|before| event.time - before < DOUBLE);
                    self.pressed_at = Some(event.time);
                    if is_double {
                        if self.set_ratio(0.5, ctx.bounds) {
                            ctx.emit(Action::Changed);
                        }
                    } else {
                        let middle = self.handle_rect(ctx.bounds).center();
                        self.held = Some(
                            self.along(ctx.bounds, pointer.position)
                                - self.along(ctx.bounds, middle),
                        );
                        ctx.capture();
                    }
                    ctx.consume();
                    ctx.redraw();
                }
                Phase::Move if self.is_dragged() => {
                    self.drag_to(ctx, pointer.position);
                    ctx.consume();
                }
                Phase::Up if self.is_dragged() => {
                    self.drag_to(ctx, pointer.position);
                    self.let_go(ctx);
                    ctx.consume();
                }
                Phase::Cancel if self.is_dragged() => {
                    self.let_go(ctx);
                    ctx.consume();
                }
                _ => {}
            },
            InputEvent::Focus(false) if self.is_dragged() => self.let_go(ctx),
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                let by = match (self.axis, *key) {
                    (SplitAxis::Horizontal, Key::Left) | (SplitAxis::Vertical, Key::Up) => -STEP,
                    (SplitAxis::Horizontal, Key::Right) | (SplitAxis::Vertical, Key::Down) => STEP,
                    _ => return,
                };
                if self.set_ratio(self.ratio + by, ctx.bounds) {
                    ctx.emit(Action::Changed);
                    ctx.redraw();
                }
                ctx.consume();
            }
            _ => {}
        }
    }
}
