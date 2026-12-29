//! The way to where one is, as words that can be pressed.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use crate::look::{Icon, OFF, corner, height, icon, parts, space, text};
use crate::theme::{Theme, Tone};
use crate::{Action, Cursor, EventCtx, Paint, Widget};

const ELLIPSIS: &str = "...";

/// One word of a way that is drawn with [`paint_crumbs`].
#[derive(Clone, Copy, Debug)]
pub struct Crumb {
    /// Which part of the way it is, nothing for the ellipsis that stands for those there is no room for.
    pub index: Option<usize>,
    pub place: Rect,
}

/// Where the parts of a way are in `room`. Where not all fit, those at the front are given up, and the last one is cut
/// short if it has to be.
pub fn crumbs<T: AsRef<str>>(font: &Font, px: f32, parts: &[T], room: Rect) -> Vec<Crumb> {
    let wide = |text: &str| (font.measure(text, px).x + space::TIGHT * 2.0).ceil();
    let widths: Vec<f32> = parts.iter().map(|part| wide(part.as_ref())).collect();
    let mut first = 0;
    let mut left: f32 = widths.iter().map(|wide| wide + icon::ARROW).sum::<f32>() - icon::ARROW;
    while left > room.width && first + 1 < widths.len() {
        left -= widths[first] + icon::ARROW;
        if first == 0 {
            left += wide(ELLIPSIS) + icon::ARROW;
        }
        first += 1;
    }
    let shown = (first..widths.len()).map(|at| (Some(at), widths[at]));
    let mut x = room.x;
    (first > 0)
        .then(|| (None, wide(ELLIPSIS)))
        .into_iter()
        .chain(shown)
        .map(|(index, wide)| {
            let from = x.min(room.right());
            x = from + wide + icon::ARROW;
            let place = Rect::new(from, room.y, wide.min(room.right() - from), room.height);
            Crumb { index, place }
        })
        .collect()
}

/// Paints the words at their places with an arrow between two. The last one is where one is.
pub fn paint_crumbs<T: AsRef<str>>(
    canvas: &mut Canvas,
    font: &Font,
    t: &Theme,
    px: f32,
    parts: &[T],
    shown: &[Crumb],
    over: Option<usize>,
) {
    for (at, Crumb { index, place }) in shown.iter().enumerate() {
        let is_over = index.is_some() && *index == over;
        if is_over {
            let area = place.inset(horizon_core::Insets::symmetric(
                0.0,
                ((place.height - height::CHIP) * 0.5).max(0.0),
            ));
            canvas.rounded_rect(area, t.radius(corner::FIELD), t.filled());
        }
        let is_last = index.is_some_and(|index| index + 1 == parts.len());
        let ink = if is_over || is_last {
            t.ink()
        } else {
            t.quiet()
        };
        let said = index.map_or(ELLIPSIS, |index| parts[index].as_ref());
        let room = Rect::new(
            place.x + space::TIGHT,
            place.y,
            (place.width - space::TIGHT).max(0.0),
            place.height,
        );
        parts::word(canvas, font, room, said, px, ink);
        if at + 1 < shown.len() {
            let between = Rect::new(place.right(), place.y, icon::ARROW, place.height);
            parts::sign(canvas, between, Icon::RIGHT, icon::ARROW, t.quiet());
        }
    }
}

/// The way to where one is, such as the folders of a file, as a row of words. The last one is the strongest. Where they
/// don't fit, an ellipsis stands for the first ones. A press on one says [`Action::Selected`] with its number, and with the
/// keyboard the arrow keys and Enter do.
#[derive(Clone, Debug, Default)]
pub struct Breadcrumbs {
    parts: Vec<String>,
    says: String,
    tone: Tone,
    /// How large the text is as a multiple of the default, 0 for the default.
    pub text_scale: f32,
    /// Whether it stands on a ground of its own with room at its ends, as a row over a text does.
    pub is_bar: bool,
    at: Option<usize>,
    hover: Option<usize>,
    pressed: Option<usize>,
}

impl Breadcrumbs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_parts(parts: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let mut crumbs = Self::new();
        crumbs.set(parts);
        crumbs
    }

    /// On a ground of its own, in the size of what stands beside the thing one works on.
    #[must_use]
    pub fn bar(mut self) -> Self {
        self.is_bar = true;
        self.text_scale = text::SIDE / text::NAME;
        self
    }

    /// Replaces the way.
    pub fn set(&mut self, parts: impl IntoIterator<Item = impl Into<String>>) {
        self.parts = parts.into_iter().map(Into::into).collect();
        self.at = None;
        self.hover = None;
        self.pressed = None;
    }

    pub fn parts(&self) -> &[String] {
        &self.parts
    }

    /// Says something at the right end of the row, as far as the words leave room for it.
    pub fn say(&mut self, says: impl Into<String>, tone: Tone) {
        self.says = says.into();
        self.tone = tone;
    }

    /// What it says at its right end.
    pub fn says(&self) -> (&str, Tone) {
        (&self.says, self.tone)
    }

    /// Whether the arrow keys have no word left to go to on this side, so that a bar of several parts goes on in the next.
    #[must_use]
    pub fn is_at_end(&self, forward: bool) -> bool {
        let last = self.parts.len().saturating_sub(1);
        let at = self.at.unwrap_or(last);
        if forward { at >= last } else { at == 0 }
    }

    /// The arrow keys begin at this side of the way.
    pub fn go_to_end(&mut self, last: bool) {
        self.at = if last { self.parts.len().checked_sub(1) } else { (!self.parts.is_empty()).then_some(0) };
    }

    fn px(&self) -> f32 {
        text::NAME
            * if self.text_scale > 0.0 {
                self.text_scale
            } else {
                1.0
            }
    }

    /// The room of the words. In a bar the first one begins at its edge, with its ground out to the left.
    fn room(&self, bounds: Rect) -> Rect {
        let edge = if self.is_bar {
            space::EDGE - space::TIGHT
        } else {
            0.0
        };
        Rect::new(
            bounds.x + edge,
            bounds.y,
            (bounds.width - edge * 2.0).max(0.0),
            bounds.height,
        )
    }

    fn pieces(&self, font: &Font, bounds: Rect) -> Vec<Crumb> {
        crumbs(font, self.px(), &self.parts, self.room(bounds))
    }

    fn part_at(&self, font: &Font, bounds: Rect, at: Vec2) -> Option<usize> {
        self.pieces(font, bounds)
            .iter()
            .find(|piece| piece.place.contains(at))?
            .index
    }
}

impl Widget for Breadcrumbs {
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let all = crumbs(
            font,
            self.px(),
            &self.parts,
            Rect::new(0.0, 0.0, f32::MAX, 0.0),
        );
        let ends = if self.is_bar {
            (space::EDGE - space::TIGHT) * 2.0
        } else {
            0.0
        };
        let wide = all.last().map_or(0.0, |last| last.place.right()) + ends;
        Vec2::new(
            wide,
            (font.line_height(self.px()) + space::TIGHT)
                .ceil()
                .max(height::CHIP + space::NEAR),
        )
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (bounds, t) = (ctx.bounds, ctx.theme);
        if bounds.is_empty() {
            return;
        }
        if self.is_bar {
            ctx.canvas.fill_rect(bounds, t.window());
        }
        let shown = self.pieces(ctx.font, bounds);
        let has_keys = ctx.focus_visible();
        let over = if has_keys {
            self.at
        } else {
            self.hover.filter(|_| ctx.hovered && ctx.enabled)
        };
        let (font, px) = (ctx.font, self.px());
        ctx.canvas
            .with_opacity(if ctx.enabled { 1.0 } else { OFF }, |canvas| {
                paint_crumbs(canvas, font, t, px, &self.parts, &shown, over);
                let room = self.room(bounds);
                let from = shown
                    .last()
                    .map_or(room.x, |last| last.place.right() + space::GAP);
                let end = Rect::new(from, room.y, (room.right() - from).max(0.0), room.height);
                if !self.says.is_empty() && font.measure(&self.says, px).x <= end.width {
                    parts::word_at_end(canvas, font, end, &self.says, px, t.ink_of(self.tone));
                }
            });
        if has_keys
            && let Some(piece) = shown
                .iter()
                .find(|piece| piece.index.is_some() && piece.index == self.at)
        {
            parts::ring(ctx.canvas, t, piece.place, corner::FIELD);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let over = self.part_at(&ctx.font, ctx.bounds, pointer.position);
                if self.hover != over {
                    self.hover = over;
                    ctx.redraw();
                }
                match pointer.phase {
                    Phase::Down if pointer.button == MouseButton::Left && over.is_some() => {
                        self.pressed = over;
                        ctx.capture();
                    }
                    Phase::Up | Phase::Cancel if self.pressed.is_some() => {
                        let pressed = self.pressed.take();
                        ctx.release();
                        if pointer.phase == Phase::Up
                            && pressed == over
                            && let Some(index) = pressed
                        {
                            ctx.emit(Action::Selected(index));
                        }
                    }
                    _ => return,
                }
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused && !self.parts.is_empty() => {
                let last = self.parts.len() - 1;
                let at = self.at.unwrap_or(last).min(last);
                match key {
                    Key::Left => self.at = Some(at.saturating_sub(1)),
                    Key::Right => self.at = Some((at + 1).min(last)),
                    Key::Home => self.at = Some(0),
                    Key::End => self.at = Some(last),
                    Key::Enter | Key::KeypadEnter | Key::Space => ctx.emit(Action::Selected(at)),
                    _ => return,
                }
                ctx.consume();
                ctx.redraw();
            }
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        !self.parts.is_empty()
    }

    /// With the keyboard it begins at where one is.
    fn focus_entered(&mut self, _reverse: bool) {
        self.at = self.parts.len().checked_sub(1);
    }

    /// A press goes somewhere, and the keyboard goes there with it.
    fn leaves_focus(&self) -> bool {
        true
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        (self.hover.is_some() && bounds.contains(point)).then_some(Cursor::Pointer)
    }
}
