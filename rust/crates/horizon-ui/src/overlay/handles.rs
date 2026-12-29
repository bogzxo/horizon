//! What a tool lets the pointer pull at.

use std::borrow::Cow;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::Draw2D;

use super::{NEAR, away_from_line, is_inside};
use crate::accessibility::{AccessNode, Role};
use crate::look::line;
use crate::{Cursor, Theme};

/// How wide a line is, and how wide under the pointer.
const WIDE: [f32; 2] = [line::MARK, 4.0];
/// How much of what is behind it an area covers, and how much under the pointer.
const COVERS: [f32; 2] = [0.45, 0.85];
/// How much larger a knob gets under the pointer.
const GROWS: f32 = 1.4;
/// The tip of an arrow, from its end forwards and backwards, and to each side.
const ARROW: [f32; 3] = [8.0, 5.0, 5.0];
/// The radius of the dot at the end of a line.
const DOT: f32 = 5.0;
/// An arrow shorter than this points at whoever looks, and has no length to pull it by.
const SHORT: f32 = 12.0;

/// What a line ends in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tip {
    #[default]
    Nothing,
    /// For what moves.
    Arrow,
    /// For what gets larger.
    Dot,
}

/// The shape of a small handle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Knob {
    /// A corner or a side.
    #[default]
    Square,
    /// A point of a line.
    Round,
    /// Something between two sides, such as the width of a path.
    Diamond,
    /// The point that something turns about.
    Cross,
}

/// Where a handle is in the window, and what it looks like there.
#[derive(Clone, Debug, PartialEq)]
pub enum HandleForm {
    Line { points: Vec<Vec2>, tip: Tip },
    /// An area without dents.
    Area(Vec<Vec2>),
    /// `size` is from its middle to its side.
    Knob { at: Vec2, knob: Knob, size: f32 },
}

impl HandleForm {
    /// Whether it is so short that nobody could pull at it.
    fn is_short(&self) -> bool {
        match self {
            Self::Line { points, .. } => match points.as_slice() {
                [] | [_] => true,
                [from, to] => from.distance(*to) < SHORT,
                _ => false,
            },
            Self::Area(corners) => corners.len() < 3,
            Self::Knob { .. } => false,
        }
    }

    fn points(&self) -> &[Vec2] {
        match self {
            Self::Line { points, .. } | Self::Area(points) => points,
            Self::Knob { at, .. } => std::slice::from_ref(at),
        }
    }

    /// The rectangle around it.
    fn bounds(&self) -> Rect {
        let points = self.points();
        let low = points.iter().copied().reduce(Vec2::min).unwrap_or_default();
        let high = points.iter().copied().reduce(Vec2::max).unwrap_or_default();
        Rect::from_corners(low, high).expand(if let Self::Knob { size, .. } = self { *size } else { WIDE[1] * 0.5 })
    }
}

/// One thing to pull at. `id` is what the program knows it by.
#[derive(Clone, Debug, PartialEq)]
pub struct Handle<Id> {
    pub id: Id,
    /// What a screen reader calls it, such as "Move along X".
    pub name: Cow<'static, str>,
    pub form: HandleForm,
    pub ink: Color,
    /// What the pointer looks like over it.
    pub cursor: Cursor,
}

impl<Id> Handle<Id> {
    /// The rectangle around it in the window.
    #[must_use]
    pub fn bounds(&self) -> Rect {
        self.form.bounds()
    }
}

/// The handles that are there at the moment, those on top last.
///
/// A program makes them anew from what is chosen and from where it looks, which costs little, since there are a few of them.
#[derive(Clone, Debug)]
pub struct Handles<Id> {
    list: Vec<Handle<Id>>,
}

impl<Id> Default for Handles<Id> {
    fn default() -> Self {
        Self { list: Vec::new() }
    }
}

impl<Id: Copy + PartialEq> Handles<Id> {
    pub fn clear(&mut self) {
        self.list.clear();
    }

    /// Adds one over the others. An arrow that points at whoever looks is left out.
    pub fn push(&mut self, handle: Handle<Id>) {
        if !handle.form.is_short() {
            self.list.push(handle);
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Handle<Id>> {
        self.list.iter()
    }

    #[must_use]
    pub fn get(&self, id: Id) -> Option<&Handle<Id>> {
        self.list.iter().find(|handle| handle.id == id)
    }

    /// The one under a point of the window. Areas and knobs come before lines, which often begin at the same place.
    #[must_use]
    pub fn at(&self, point: Vec2) -> Option<&Handle<Id>> {
        let is_on = |handle: &&Handle<Id>| match &handle.form {
            HandleForm::Line { .. } => false,
            HandleForm::Area(corners) => {
                let middle = corners.iter().sum::<Vec2>() / corners.len() as f32;
                is_inside(corners, point) || middle.distance(point) < NEAR
            }
            HandleForm::Knob { at, size, .. } => at.distance(point) < size.max(NEAR),
        };
        self.list.iter().rev().find(is_on).or_else(|| {
            let away = |handle: &Handle<Id>| {
                let HandleForm::Line { points, .. } = &handle.form else { return f32::MAX };
                points.windows(2).map(|pair| away_from_line(point, pair[0], pair[1])).fold(f32::MAX, f32::min)
            };
            let near = self.list.iter().map(|handle| (away(handle), handle)).filter(|(away, _)| *away < NEAR);
            near.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, handle)| handle)
        })
    }

    /// Draws them, `lit` stronger than the others: the one under the pointer, or the one that is pulled.
    pub fn paint<D: Draw2D>(&self, canvas: &mut D, t: &Theme, lit: Option<Id>) {
        for handle in &self.list {
            let is_lit = lit == Some(handle.id);
            let ink = handle.ink;
            match &handle.form {
                HandleForm::Area(corners) => {
                    canvas.fill_convex_polygon(corners, ink.with_alpha(ink.a * COVERS[usize::from(is_lit)]));
                }
                HandleForm::Line { points, tip } => {
                    canvas.stroke_polyline(points, WIDE[usize::from(is_lit)], ink, false);
                    if let [.., before, end] = points[..] {
                        paint_tip(canvas, *tip, before, end, ink);
                    }
                }
                HandleForm::Knob { at, knob, size } => {
                    let size = if is_lit { size * GROWS } else { *size };
                    paint_knob(canvas, t, *knob, *at, size, ink);
                }
            }
        }
    }

    /// What a screen reader says of them, and where they are.
    #[must_use]
    pub fn access(&self) -> Vec<AccessNode> {
        let node = |handle: &Handle<Id>| AccessNode::new(Role::Slider, handle.name.as_ref(), handle.bounds());
        self.list.iter().map(node).collect()
    }
}

fn paint_tip<D: Draw2D>(canvas: &mut D, tip: Tip, before: Vec2, end: Vec2, ink: Color) {
    match tip {
        Tip::Nothing => {}
        Tip::Dot => canvas.circle(end, DOT, ink),
        Tip::Arrow => {
            let [on, back, beside] = ARROW;
            let ahead = (end - before).normalize_or_zero();
            let (foot, side) = (end - ahead * back, ahead.perp() * beside);
            canvas.fill_convex_polygon(&[end + ahead * on, foot + side, foot - side], ink);
        }
    }
}

fn paint_knob<D: Draw2D>(canvas: &mut D, t: &Theme, knob: Knob, at: Vec2, size: f32, ink: Color) {
    // An edge in the color of the ground, so that it is seen on something of its own color too.
    let edge = t.surface.with_alpha(0.8);
    match knob {
        Knob::Square => {
            let area = Rect::from_center_size(at, Vec2::splat(size * 2.0));
            canvas.fill_rect(area.expand(line::THIN), edge);
            canvas.fill_rect(area, ink);
        }
        Knob::Round => {
            canvas.circle(at, size + line::THIN, edge);
            canvas.circle(at, size, ink);
        }
        Knob::Diamond => {
            for (size, ink) in [(size + line::MARK, edge), (size, ink)] {
                let corners = [(-size, 0.0), (0.0, -size), (size, 0.0), (0.0, size)].map(|(x, y)| at + Vec2::new(x, y));
                canvas.fill_convex_polygon(&corners, ink);
            }
        }
        Knob::Cross => {
            for side in [Vec2::X, Vec2::Y] {
                canvas.line(at - side * size, at + side * size, line::MARK, ink);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handle(id: u32, form: HandleForm) -> Handle<u32> {
        Handle { id, name: "Pull".into(), form, ink: Color::WHITE, cursor: Cursor::Grab }
    }

    fn arrow(to: Vec2) -> HandleForm {
        HandleForm::Line { points: vec![Vec2::ZERO, to], tip: Tip::Arrow }
    }

    #[test]
    fn a_knob_wins_over_the_arrow_that_begins_there() {
        let mut handles = Handles::default();
        handles.push(handle(1, HandleForm::Knob { at: Vec2::ZERO, knob: Knob::Square, size: 5.0 }));
        handles.push(handle(2, arrow(Vec2::new(80.0, 0.0))));
        assert_eq!(handles.at(Vec2::new(4.0, 3.0)).map(|handle| handle.id), Some(1));
        assert_eq!(handles.at(Vec2::new(40.0, 6.0)).map(|handle| handle.id), Some(2));
        assert!(handles.at(Vec2::new(40.0, 12.0)).is_none());
    }

    #[test]
    fn the_nearest_of_two_lines_is_meant_and_the_upper_one_of_two_areas() {
        let mut handles = Handles::default();
        handles.push(handle(1, arrow(Vec2::new(80.0, 0.0))));
        handles.push(handle(2, arrow(Vec2::new(80.0, 12.0))));
        assert_eq!(handles.at(Vec2::new(80.0, 4.0)).map(|handle| handle.id), Some(1));
        assert_eq!(handles.at(Vec2::new(80.0, 8.0)).map(|handle| handle.id), Some(2));
        let square = |at: f32| HandleForm::Area([(0.0, 0.0), (0.0, 30.0), (30.0, 30.0), (30.0, 0.0)].map(|(x, y)| Vec2::new(at + x, at + y)).to_vec());
        handles.push(handle(3, square(100.0)));
        handles.push(handle(4, square(110.0)));
        assert_eq!(handles.at(Vec2::new(125.0, 125.0)).map(|handle| handle.id), Some(4));
        assert_eq!(handles.at(Vec2::new(103.0, 103.0)).map(|handle| handle.id), Some(3));
    }

    #[test]
    fn an_arrow_that_points_at_whoever_looks_is_left_out() {
        let mut handles = Handles::default();
        handles.push(handle(1, arrow(Vec2::new(3.0, 2.0))));
        assert!(handles.is_empty());
    }

    #[test]
    fn a_screen_reader_hears_their_names() {
        let mut handles = Handles::default();
        handles.push(Handle { name: "Move along X".into(), ..handle(1, arrow(Vec2::new(80.0, 0.0))) });
        let [node] = &handles.access()[..] else { panic!("one handle") };
        assert_eq!((node.role, &*node.name), (Role::Slider, "Move along X"));
        assert!(node.bounds.contains(Vec2::new(40.0, 0.0)));
    }
}
