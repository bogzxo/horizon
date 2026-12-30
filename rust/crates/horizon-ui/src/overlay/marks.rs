//! What a drag shows: the frame that chooses, the lines that hold, a few words, and the spot where something would stand.

use std::collections::BTreeSet;

use glam::{Quat, Vec2, Vec3, vec2};
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};

use super::Sight;
use crate::Paint;
use crate::look::{corner, line, parts, space, text};
use crate::theme::{Elevation, Theme};

/// How high a note is.
const NOTE: f32 = 24.0;
/// How far below and beside the pointer it stands, so that the arrow doesn't cover it.
const BESIDE: Vec2 = Vec2::new(14.0, 14.0);
/// The radius of a spot in logical pixels, and how many points its ring has.
const SPOT: f32 = 26.0;
const ROUND: usize = 48;
const CELL_EDGE: f32 = 1.5;

/// The frame that chooses all it goes over.
pub fn frame(canvas: &mut Canvas, t: &Theme, area: Rect) {
    canvas.fill_rect(area, t.accent.with_alpha(0.12));
    canvas.stroke_rect(area, 0.0, line::THIN, t.accent);
}

/// Fills a region made of square screen cells and outlines its exposed edges within the view.
pub fn paint_cells(ctx: &mut Paint<'_>, view: Rect, region: &BTreeSet<(i32, i32)>, size: f32, fill: Color, edge: Color) {
    cells(ctx.canvas, view, region, size, fill, edge);
}

fn cells(canvas: &mut Canvas, view: Rect, cells: &BTreeSet<(i32, i32)>, size: f32, fill: Color, edge: Color) {
    const SIDES: [((i32, i32), Vec2, Vec2); 4] = [
        ((-1, 0), Vec2::ZERO, Vec2::Y),
        ((1, 0), Vec2::X, Vec2::ONE),
        ((0, -1), Vec2::ZERO, Vec2::X),
        ((0, 1), Vec2::Y, Vec2::ONE),
    ];

    canvas.clipped(view, |canvas| {
        for &(x, y) in cells {
            let at = vec2(x as f32, y as f32) * size;
            canvas.fill_rect(Rect::from_min_size(at, Vec2::splat(size)), fill);
            for ((dx, dy), from, to) in SIDES {
                if !cells.contains(&(x + dx, y + dy)) {
                    canvas.line(at + from * size, at + to * size, CELL_EDGE, edge);
                }
            }
        }
    });
}

#[cfg(test)]
#[test]
fn touching_cells_share_an_unmarked_edge() {
    let mut drawn = Canvas::new();
    let view = Rect::new(0.0, 0.0, 20.0, 20.0);
    let region = BTreeSet::from([(0, 0), (1, 0)]);
    cells(&mut drawn, view, &region, 6.0, Color::WHITE, Color::BLACK);

    let mut expected = Canvas::new();
    expected.clipped(view, |canvas| {
        let edges = |canvas: &mut Canvas, lines: [((f32, f32), (f32, f32)); 3]| {
            for ((x0, y0), (x1, y1)) in lines {
                canvas.line(vec2(x0, y0), vec2(x1, y1), CELL_EDGE, Color::BLACK);
            }
        };
        canvas.fill_rect(Rect::new(0.0, 0.0, 6.0, 6.0), Color::WHITE);
        edges(canvas, [((0.0, 0.0), (0.0, 6.0)), ((0.0, 0.0), (6.0, 0.0)), ((0.0, 6.0), (6.0, 6.0))]);
        canvas.fill_rect(Rect::new(6.0, 0.0, 6.0, 6.0), Color::WHITE);
        edges(canvas, [((12.0, 0.0), (12.0, 6.0)), ((6.0, 0.0), (12.0, 0.0)), ((6.0, 6.0), (12.0, 6.0))]);
    });
    assert!(drawn.draws_the_same(&expected));
}

/// The line across `axis` that holds what is pulled, between two points of the window.
pub fn guide(canvas: &mut Canvas, t: &Theme, axis: usize, from: Vec2, to: Vec2) {
    canvas.line(from, to, line::THIN, t.axis(axis));
}

/// Some words on a plate around a point, within `room`.
pub fn note(canvas: &mut Canvas, font: &Font, t: &Theme, around: Vec2, says: &str, room: Rect) {
    let size = note_size(font, says);
    paint_note(canvas, font, t, around - size * 0.5, size, says, room);
}

/// Some words beside the pointer, within `room`. On the other side of it where there is no space.
pub fn note_beside(canvas: &mut Canvas, font: &Font, t: &Theme, pointer: Vec2, says: &str, room: Rect) {
    let size = note_size(font, says);
    let mut at = pointer + BESIDE;
    if at.x + size.x > room.right() {
        at.x = pointer.x - BESIDE.x - size.x;
    }
    if at.y + size.y > room.bottom() {
        at.y = pointer.y - BESIDE.y - size.y;
    }
    paint_note(canvas, font, t, at, size, says, room);
}

fn note_size(font: &Font, says: &str) -> Vec2 {
    Vec2::new(font.measure(says, text::SMALL).x.ceil() + space::INNER * 2.0, NOTE)
}

fn paint_note(canvas: &mut Canvas, font: &Font, t: &Theme, at: Vec2, size: Vec2, says: &str, room: Rect) {
    if says.is_empty() {
        return;
    }
    let last = (room.max() - size).max(room.min());
    let area = Rect::from_min_size(at.clamp(room.min(), last).round(), size);
    parts::lifted(canvas, t, area, t.radius(corner::FIELD), t.popup(), Elevation::E1);
    parts::word_in_middle(canvas, font, area, says, text::SMALL, t.ink());
}

/// Where something that is held over the scene would stand: a ring on the surface, and which way is up for it.
pub fn spot(canvas: &mut Canvas, t: &Theme, sight: &impl Sight, at: Vec3, turn: Quat) {
    let reach = sight.per_pixel(at) * SPOT;
    let on = |step: usize| {
        let (sin, cos) = (step as f32 * std::f32::consts::TAU / ROUND as f32).sin_cos();
        sight.on_screen(at + turn * Vec3::new(cos, 0.0, sin) * reach)
    };
    if let Some(ring) = (0..ROUND).map(on).collect::<Option<Vec<_>>>() {
        canvas.fill_convex_polygon(&ring, t.accent.with_alpha(0.25));
        canvas.stroke_polyline(&ring, line::MARK, t.accent, true);
    }
    if let (Some(from), Some(to)) = (sight.on_screen(at), sight.on_screen(at + turn * Vec3::Y * reach * 1.5)) {
        canvas.line(from, to, line::MARK, t.accent);
        canvas.circle(from, 3.0, t.accent);
    }
}
