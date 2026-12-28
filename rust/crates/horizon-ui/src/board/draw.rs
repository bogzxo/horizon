//! How a [`Board`] is drawn.

use std::f32::consts::FRAC_PI_2;

use glam::{Affine2, Vec2};
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};

use super::hands::{Drag, PartDrag};
use super::shape::{self, tenths};
use super::{APART, Board, BoardGround, BoardPart, RULER, Sight};
use crate::look::{corner, line, parts, space, text};
use crate::theme::{Elevation, Theme};
use crate::{Paint, Widget};

/// The side of the squares at the corners of a chosen part.
const HANDLE: f32 = 8.0;
/// The words of a part without a text of its own, in units of the board.
const WORDS: f32 = 14.0;
/// How large they are drawn at least and at the most.
const READS: [f32; 2] = [7.0, 40.0];
/// The room that the kind of a part needs to be written into it.
const KIND: Vec2 = Vec2::new(50.0, 18.0);
/// The side of a square behind what can be seen through, in units of the board, and in pixels at least and at the most.
const SQUARE: f32 = 16.0;
const SQUARES: [f32; 2] = [6.0, 48.0];
/// Lines of a grid that are closer than this are left out.
const HAZE: f32 = 6.0;
/// How strong something is that only hints at itself.
const WEAK: f32 = 0.4;
const FAINT: f32 = 0.35;

impl Board {
    pub(super) fn draw(&self, ctx: &mut Paint<'_>) {
        let (bounds, t) = (ctx.bounds, ctx.theme);
        self.is_at(bounds);
        let sight = self.sight(bounds);
        let room = Self::room(bounds);
        let page = Rect::from_min_size(Vec2::ZERO, self.page.size);
        ctx.canvas.fill_rect(bounds, t.background);
        let font = ctx.font;
        ctx.canvas.clipped(room, |canvas| {
            self.draw_ground(canvas, t, sight.on_screen(page), room, sight.zoom);
            let strength = if self.page.rests.is_empty() { 1.0 } else { WEAK };
            canvas.with_opacity(strength, |canvas| {
                if let Some(drawn) = &self.page.drawn {
                    let matrix = Affine2::from_scale_angle_translation(Vec2::splat(sight.zoom), 0.0, sight.origin);
                    canvas.clipped(sight.on_screen(page), |canvas| {
                        canvas.transformed(matrix, |canvas| drawn.borrow_mut().draw(canvas, ctx.scale));
                    });
                } else {
                    for part in &self.page.parts {
                        self.draw_part(canvas, font, part, sight);
                    }
                }
            });
            canvas.stroke_rect(sight.on_screen(page), 0.0, line::THIN, t.line());
            self.draw_grid(canvas, t, room, sight);
            self.draw_chosen(canvas, font, t, room, sight);
        });
        self.draw_rulers(ctx, room, sight);
        self.draw_zooms(ctx);
        if ctx.focus_visible() {
            parts::ring(ctx.canvas, t, room.expand(-line::MARK), 0.0);
        }
    }

    fn draw_ground(&self, canvas: &mut Canvas, t: &Theme, page: Rect, room: Rect, zoom: f32) {
        let gray = |value: f32| Color::rgb(value, value, value);
        match self.page.ground {
            BoardGround::Dark => canvas.fill_rect(page, gray(0.1)),
            BoardGround::Light => canvas.fill_rect(page, gray(0.96)),
            BoardGround::Checker => {
                let [one, other] = if t.is_dark() { [0.17, 0.23] } else { [0.81, 0.66] }.map(gray);
                canvas.fill_rect(page, one);
                let side = (SQUARE * zoom).clamp(SQUARES[0], SQUARES[1]);
                let Some(seen) = page.intersection(room) else {
                    return;
                };
                // Only those in sight, since a board that is drawn large has very many.
                let [first, last] = [seen.min(), seen.max()].map(|point| (point - page.min()) / side);
                canvas.clipped(seen, |canvas| {
                    for row in first.y as i32..=last.y as i32 {
                        for column in (first.x as i32..=last.x as i32).filter(|column| (column + row) % 2 != 0) {
                            let at = page.min() + Vec2::new(column as f32, row as f32) * side;
                            canvas.fill_rect(Rect::from_min_size(at, Vec2::splat(side)), other);
                        }
                    }
                });
            }
        }
    }

    /// Where a part is drawn: with the drag that takes it along.
    fn shown(&self, part: &BoardPart) -> Rect {
        let Some(Drag::Part(drag)) = &self.drag else {
            return part.area;
        };
        if !drag.is_on {
            part.area
        } else if part.id == drag.held {
            drag.now
        } else if self.goes_along(part, &drag.ids) {
            part.area.translate(drag.now.min() - drag.start.min())
        } else {
            part.area
        }
    }

    /// A part as what it says about itself.
    fn draw_part(&self, canvas: &mut Canvas, font: &Font, part: &BoardPart, sight: Sight) {
        let area = sight.on_screen(self.shown(part));
        if part.is_hidden || self.around(part).any(|part| part.is_hidden) || area.width < 0.5 || area.height < 0.5 {
            return;
        }
        // The page has a ground of its own, so the ink on it is that of the page and not that of the theme.
        let is_light = self.page.ground == BoardGround::Light;
        let ink = if is_light { Color::BLACK } else { Color::WHITE };
        let strength = if part.is_faint { FAINT } else { 1.0 };
        let radius = corner::FIELD.min(area.width * 0.5).min(area.height * 0.5);
        let fill = part.fill.unwrap_or_else(|| ink.with_alpha(0.04));
        canvas.rounded_rect(area, radius, fill.with_alpha(fill.a * strength));
        let edge = part.outline.unwrap_or_else(|| ink.with_alpha(0.22));
        canvas.stroke_rect(area, radius, line::THIN, edge.with_alpha(edge.a * strength));
        if let Some(picture) = &part.picture {
            let size = picture.size();
            let size = size * (area.size() / size.max(Vec2::ONE)).min_element();
            canvas.image(picture, Rect::from_center_size(area.center(), size), Color::WHITE.with_alpha(strength));
        }
        canvas.clipped(area, |canvas| {
            if !part.text.is_empty() {
                let px = (WORDS * sight.zoom).clamp(READS[0], READS[1]);
                parts::word_in_middle(canvas, font, area, &part.text, px, ink.with_alpha(0.9 * strength));
            } else if area.width > KIND.x && area.height > KIND.y && part.picture.is_none() {
                let at = Rect::new(area.x + space::NEAR, area.y, area.width - space::NEAR, KIND.y);
                parts::word(canvas, font, at, &part.kind, text::SMALL, ink.with_alpha(0.55 * strength));
            }
        });
    }

    /// The grid, while something is dragged over it.
    fn draw_grid(&self, canvas: &mut Canvas, t: &Theme, room: Rect, sight: Sight) {
        let Some(step) = self.page.grid.map(|grid| grid * sight.zoom).filter(|step| *step >= HAZE) else {
            return;
        };
        if !matches!(&self.drag, Some(Drag::Part(drag)) if drag.is_on) {
            return;
        }
        let ink = t.ink().with_alpha(0.08);
        let first = |at: f32, origin: f32| origin + ((at - origin) / step).ceil() * step;
        let mut x = first(room.x, sight.origin.x);
        while x < room.right() {
            canvas.fill_rect(Rect::new(x.round(), room.y, line::THIN, room.height), ink);
            x += step;
        }
        let mut y = first(room.y, sight.origin.y);
        while y < room.bottom() {
            canvas.fill_rect(Rect::new(room.x, y.round(), room.width, line::THIN), ink);
            y += step;
        }
    }

    /// The frames of what is chosen and of what is under the pointer, and what a drag says.
    fn draw_chosen(&self, canvas: &mut Canvas, font: &Font, t: &Theme, room: Rect, sight: Sight) {
        let over = self.over.as_deref().filter(|_| self.drag.is_none());
        if let Some(part) = over.and_then(|over| self.part(over)).filter(|part| !self.page.chosen.contains(&part.id)) {
            canvas.stroke_rect(sight.on_screen(part.area), 0.0, line::THIN, t.accent.with_alpha(0.6));
        }
        for part in self.page.chosen.iter().filter_map(|id| self.part(id)).filter(|part| !part.is_hidden) {
            let area = sight.on_screen(self.shown(part));
            canvas.stroke_rect(area.expand(line::CARET), 0.0, line::CARET, t.accent);
        }
        if let Some(part) = self.single() {
            let area = sight.on_screen(self.shown(part));
            for corner in [area.min(), Vec2::new(area.right(), area.y), Vec2::new(area.x, area.bottom()), area.max()] {
                let handle = Rect::from_center_size(corner, Vec2::splat(HANDLE));
                canvas.fill_rect(handle, Color::WHITE);
                canvas.stroke_rect(handle, 0.0, line::CARET, t.accent);
            }
            if self.keys.from_middle && self.drag.is_none() {
                self.draw_distances(canvas, font, t, part, sight);
            }
        }
        match &self.drag {
            Some(Drag::Around { from, to, is_on: true, .. }) => {
                let area = sight.on_screen(Rect::from_corners(*from, *to));
                canvas.fill_rect(area, t.chosen());
                canvas.stroke_rect(area, 0.0, line::THIN, t.accent);
            }
            Some(Drag::Part(drag)) if drag.is_on => Self::draw_drag(canvas, font, t, drag, room, sight),
            _ => {}
        }
    }

    /// The lines that hold a part, and how large it is or how far it went.
    fn draw_drag(canvas: &mut Canvas, font: &Font, t: &Theme, drag: &PartDrag, room: Rect, sight: Sight) {
        for guide in &drag.guides {
            let point = |along: f32| {
                let at = if guide.axis == 0 { Vec2::new(guide.at, along) } else { Vec2::new(along, guide.at) };
                sight.origin + at * sight.zoom
            };
            let [from, to] = guide.span.map(point);
            canvas.line(from, to, line::THIN, t.axis(guide.axis));
        }
        let says = if drag.grip.is_whole() {
            let by = drag.now.min() - drag.start.min();
            // Up is up, whatever the numbers in the code go.
            [(by.x, "right", "left"), (by.y, "down", "up")]
                .into_iter()
                .filter(|(by, ..)| *by != 0.0)
                .map(|(by, on, back)| format!("{} {}", tenths(by.abs()), if by > 0.0 { on } else { back }))
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            format!("{} × {}", tenths(drag.now.width), tenths(drag.now.height))
        };
        if !says.is_empty() {
            let area = sight.on_screen(drag.now);
            let below = Vec2::new(area.center().x, area.bottom() + space::GAP * 1.5);
            draw_note(canvas, font, t, below, &says, room);
        }
    }

    /// How far it is from the chosen part to what is beside it, while Alt is held.
    fn draw_distances(&self, canvas: &mut Canvas, font: &Font, t: &Theme, part: &BoardPart, sight: Sight) {
        let (around, beside) = self.neighbors(part, &[]);
        for distance in shape::distances(part.area, &beside, around) {
            let [from, to] = [distance.from, distance.to].map(|point| sight.origin + point * sight.zoom);
            let axis = usize::from(from.x != to.x);
            canvas.line(from, to, line::THIN, t.axis(1 - axis));
            let anywhere = Rect::from_center_size(from.midpoint(to), Vec2::splat(f32::MAX));
            draw_note(canvas, font, t, from.midpoint(to), &tenths(distance.long()).to_string(), anywhere);
        }
    }

    /// The numbers along both sides, those at the left turned.
    fn draw_rulers(&self, ctx: &mut Paint<'_>, room: Rect, sight: Sight) {
        let (bounds, t) = (ctx.bounds, ctx.theme);
        let along = Rect::new(room.x, bounds.y, room.width, RULER);
        let down = Rect::new(bounds.x, room.y, RULER, room.height);
        for area in [along, down, Rect::new(bounds.x, bounds.y, RULER, RULER)] {
            ctx.canvas.fill_rect(area, t.bar());
        }
        let step = step_of(sight.zoom);
        let font = ctx.font;
        ctx.canvas.clipped(along, |canvas| {
            for (value, x) in marks(step, sight.origin.x, sight.zoom, [along.x, along.right()]) {
                canvas.fill_rect(Rect::new(x, along.y + space::TIGHT, line::THIN, RULER), t.line());
                let said = Rect::new(x + space::NEAR, along.y, APART, RULER);
                parts::word(canvas, font, said, &value, text::SMALL, t.quiet());
            }
        });
        ctx.canvas.clipped(down, |canvas| {
            for (value, y) in marks(step, sight.origin.y, sight.zoom, [down.y, down.bottom()]) {
                canvas.fill_rect(Rect::new(down.x + space::TIGHT, y, RULER, line::THIN), t.line());
                // Turned to the right, so that they go down as the numbers do.
                let turned = Affine2::from_angle_translation(FRAC_PI_2, Vec2::new(down.right(), y));
                canvas.transformed(turned, |canvas| {
                    let said = Rect::new(space::NEAR, 0.0, APART, RULER);
                    parts::word(canvas, font, said, &value, text::SMALL, t.quiet());
                });
            }
        });
        ctx.canvas.fill_rect(Rect::new(bounds.x, room.y - line::THIN, bounds.width, line::THIN), t.line());
        ctx.canvas.fill_rect(Rect::new(room.x - line::THIN, bounds.y, line::THIN, bounds.height), t.line());
    }

    fn draw_zooms(&self, ctx: &mut Paint<'_>) {
        let bounds = ctx.bounds;
        let Some(area) = self.zoom_area(bounds, ctx.font) else {
            return;
        };
        ctx.bounds = area;
        self.zooms.borrow().paint(ctx);
        ctx.bounds = bounds;
    }
}

/// Words on a small plate around a point, within `room`.
fn draw_note(canvas: &mut Canvas, font: &Font, t: &Theme, around: Vec2, says: &str, room: Rect) {
    let size = Vec2::new(font.measure(says, text::SMALL).x.ceil() + space::INNER * 2.0, 20.0);
    let last = (room.max() - size).max(room.min());
    let at = (around - size * 0.5).clamp(room.min(), last).round();
    let area = Rect::from_min_size(at, size);
    parts::lifted(canvas, t, area, t.radius(corner::FIELD), t.popup(), Elevation::E1);
    parts::word_in_middle(canvas, font, area, says, text::SMALL, t.ink());
}

/// How far apart the numbers of a ruler are, in units of the board.
pub(super) fn step_of(zoom: f32) -> f32 {
    let least = APART / zoom;
    let ten = 10f32.powf(least.log10().floor());
    let steps = [1.0, 2.0, 4.0, 5.0, 10.0].map(|step| step * ten);
    // A tenth of a unit is nothing that somebody places a part by.
    steps.into_iter().find(|step| *step >= least).unwrap_or(ten * 10.0).max(1.0)
}

/// The numbers of a ruler between two places on the screen, and where they are.
fn marks(step: f32, origin: f32, zoom: f32, span: [f32; 2]) -> impl Iterator<Item = (String, f32)> {
    // From the last number before the ruler, whose digits may reach into it.
    let first = ((span[0] - origin) / (step * zoom)).floor() as i64;
    let numbers = (first..).map(move |count| count as f32 * step);
    let numbers = numbers.map(move |value| (value, (origin + value * zoom).round()));
    let shown = numbers.take_while(move |(_, at)| *at < span[1]);
    shown.map(|(value, at)| (value.to_string(), at))
}
