//! A card that floats over a view and stays open while somebody works in what is below it.

use glam::Vec2;
use horizon_core::{Insets, Rect};
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, MouseButton, Phase};

use crate::accessibility::{AccessNode, Role};
use crate::look::{Face, Icon, State, Variant, corner, height, parts, space, text};
use crate::theme::Elevation;
use crate::{Action, Cursor, EventCtx, Paint, Widget};

/// The edge round the content, which makes the card larger, and how far beside it that still does.
const EDGE: f32 = space::TIGHT;
/// So near to the end of an edge both are held.
const CORNER: f32 = 16.0;
/// The room for the note below the content.
const NOTE_H: f32 = height::STATUS;

/// Something small beside what somebody works on, such as the preview of a scene over its text. It has a title, a button that closes
/// it, and its content is its child. It belongs into the upper right corner of a view, so the edges at the left and below make it larger,
/// or into the [lower](Self::sits_below) one, where the edge above does.
///
/// The host places it. It reports [`CLOSED`](Self::CLOSED) and [`SIZED`](Self::SIZED), and [`wanted`](Self::wanted) is the size that
/// somebody gave it.
#[derive(Clone, Debug, Default)]
pub struct FloatingCard {
    pub title: String,
    /// One line below the content about what is seen there. None without a text.
    pub note: String,
    /// The smallest and the largest size that its edges give it.
    pub between: [Vec2; 2],
    /// It is in the lower right corner.
    pub sits_below: bool,
    wanted: Option<Vec2>,
    is_over_close: bool,
    is_close_down: bool,
    held: Option<Held>,
}

/// The edges that are dragged.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Held {
    /// The one at the left, and the one below or above.
    edges: [bool; 2],
    /// Where they were taken, and how large the card was.
    from: Vec2,
    size: Vec2,
}

impl FloatingCard {
    /// Somebody closed it.
    pub const CLOSED: &'static str = "card.closed";
    /// Somebody made it larger or smaller and let go.
    pub const SIZED: &'static str = "card.sized";
    /// How much larger it is than its content while it has no note.
    pub const AROUND: Vec2 = Vec2::new(EDGE * 2.0, height::STRIP + EDGE);

    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            between: [Vec2::new(200.0, 150.0), Vec2::INFINITY],
            ..Self::default()
        }
    }

    #[must_use]
    pub const fn sized_between(mut self, least: Vec2, most: Vec2) -> Self {
        self.between = [least, most];
        self
    }

    /// How large somebody made it, `None` as long as nobody did.
    #[must_use]
    pub const fn wanted(&self) -> Option<Vec2> {
        self.wanted
    }

    /// Gives it the size that somebody chose earlier.
    pub const fn set_wanted(&mut self, size: Option<Vec2>) {
        self.wanted = size;
    }

    /// Whether an edge is being dragged.
    #[must_use]
    pub const fn is_held(&self) -> bool {
        self.held.is_some()
    }

    /// Where a card of `size` belongs that is about something small at `about`: at its right, where a line of a text ends, or at its
    /// left if there is more room and not enough at the right. It is inside of `room` as a whole as long as that is large enough.
    #[must_use]
    pub fn beside(about: Rect, size: Vec2, room: Rect) -> Rect {
        let at_right = room.right() - about.right();
        let goes_left = at_right < size.x + space::GAP && about.x - room.x > at_right;
        let x = if goes_left { about.x - space::GAP - size.x } else { about.right() + space::GAP };
        let last = room.max() - size;
        let at = Vec2::new(x, about.y - height::STRIP).min(last).max(room.min());
        Rect::from_min_size(at.round(), size)
    }

    const fn note_high(&self) -> f32 {
        if self.note.is_empty() { 0.0 } else { NOTE_H }
    }

    /// Where the button that closes it is.
    #[must_use]
    pub fn close_place(bounds: Rect) -> Rect {
        let edge = (height::STRIP - height::BUTTON) * 0.5;
        Rect::new(
            bounds.right() - edge - height::BUTTON,
            bounds.y + edge,
            height::BUTTON,
            height::BUTTON,
        )
    }

    /// Which of the two edges are at `point`, the one at the left and the one below or above.
    fn edges_at(&self, bounds: Rect, point: Vec2) -> Option<[bool; 2]> {
        // One that has only one size.
        if self.between[0] == self.between[1] {
            return None;
        }
        let top = if self.sits_below { bounds.y - EDGE } else { bounds.y };
        let around = Rect::new(bounds.x - EDGE, top, bounds.width + EDGE, bounds.height + EDGE);
        let near = |far: f32| {
            let is_near = if self.sits_below { point.y < bounds.y + far } else { point.y > bounds.bottom() - far };
            [point.x < bounds.x + far, is_near]
        };
        let at = near(EDGE);
        if !around.contains(point) || at == [false; 2] {
            return None;
        }
        Some(if near(CORNER) == [true; 2] { [true; 2] } else { at })
    }

    const fn arrows(&self, [left, other]: [bool; 2]) -> Cursor {
        match (left, other) {
            (true, false) => Cursor::ResizeHorizontal,
            (false, _) => Cursor::ResizeVertical,
            (true, true) if self.sits_below => Cursor::ResizeNwSe,
            (true, true) => Cursor::ResizeNeSw,
        }
    }

    fn note_place(&self, bounds: Rect) -> Rect {
        let high = self.note_high();
        Rect::new(
            bounds.x + space::EDGE,
            bounds.bottom() - high,
            (bounds.width - space::EDGE * 2.0).max(0.0),
            high,
        )
    }
}

impl Widget for FloatingCard {
    fn measure(&self, _: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn child_insets(&self) -> Insets {
        Insets::new(EDGE, height::STRIP, EDGE, self.note_high().max(EDGE))
    }

    fn hit_outset(&self) -> f32 {
        EDGE
    }

    fn clips_children(&self) -> bool {
        true
    }

    /// The code below it keeps the keyboard.
    fn leaves_focus(&self) -> bool {
        true
    }

    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let close = AccessNode::new(Role::Button, format!("Close {}", self.title), Self::close_place(bounds));
        Some(
            AccessNode::new(Role::Group, self.title.as_str(), bounds)
                .describing(self.note.as_str())
                .with_children([close]),
        )
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (bounds, t) = (ctx.bounds, ctx.theme);
        let round = t.popup_radius(corner::FLOAT);
        parts::lifted(ctx.canvas, t, bounds, round, t.popup(), Elevation::E3);
        let close = Self::close_place(bounds);
        let title = Rect::new(
            bounds.x + space::EDGE,
            bounds.y,
            (close.x - space::INNER - bounds.x - space::EDGE).max(0.0),
            height::STRIP,
        );
        parts::word(ctx.canvas, parts::bold(), title, &self.title, text::NAME, t.ink());
        let state = match (self.is_close_down, self.is_over_close) {
            (true, true) => State::Pressed,
            (true, false) => State::Rest,
            (false, is_over) => State::over(is_over && ctx.hovered),
        };
        parts::button(ctx.canvas, ctx.font, t, close, Face::icon(Icon::CLOSE), Variant::Ghost, state);
        if !self.note.is_empty() {
            let place = self.note_place(bounds);
            parts::word(ctx.canvas, ctx.font, place, &self.note, text::SMALL, t.quiet());
        }
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let edges = self.held.map(|held| held.edges).or_else(|| self.edges_at(bounds, point));
        if let Some(edges) = edges {
            return Some(self.arrows(edges));
        }
        Self::close_place(bounds).contains(point).then_some(Cursor::Pointer)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        if Self::close_place(bounds).contains(point) {
            return Some("Close".to_owned());
        }
        // A note that has no room is read here.
        (self.note_place(bounds).contains(point)).then(|| self.note.clone())
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let InputEvent::Pointer(pointer) = &event.event else {
            return;
        };
        let at = pointer.position;
        let is_over = Self::close_place(ctx.bounds).contains(at);
        match pointer.phase {
            Phase::Down => {
                if pointer.button == MouseButton::Left && is_over {
                    (self.is_close_down, self.is_over_close) = (true, true);
                    ctx.capture();
                } else if pointer.button == MouseButton::Left
                    && let Some(edges) = self.edges_at(ctx.bounds, at)
                {
                    self.held = Some(Held { edges, from: at, size: ctx.bounds.size() });
                    ctx.capture();
                }
                // What is below the card isn't meant.
                ctx.consume();
                ctx.redraw();
            }
            Phase::Move => {
                if let Some(Held { edges, from, size }) = self.held {
                    let [least, most] = self.between;
                    let high = if self.sits_below { from.y - at.y } else { at.y - from.y };
                    let by = Vec2::new(from.x - at.x, high) * Vec2::from(edges.map(|is| f32::from(u8::from(is))));
                    self.wanted = Some((size + by).round().clamp(least, most.max(least)));
                    ctx.consume();
                    ctx.redraw();
                } else if is_over != self.is_over_close {
                    self.is_over_close = is_over;
                    ctx.redraw();
                }
            }
            Phase::Up | Phase::Cancel => {
                let was_down = std::mem::take(&mut self.is_close_down);
                let was_held = self.held.take().is_some();
                if !was_down && !was_held {
                    return;
                }
                ctx.release();
                if was_held {
                    ctx.emit(Action::Custom(Self::SIZED.into()));
                } else if is_over && pointer.phase == Phase::Up {
                    ctx.emit(Action::Custom(Self::CLOSED.into()));
                }
                ctx.consume();
                ctx.redraw();
            }
        }
    }
}
