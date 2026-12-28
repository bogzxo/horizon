//! What becomes of a part while it is moved or sized: its edges, the lines it keeps to and the distances beside it.
//!
//! All of it is in the units of the board, with y going down.

use glam::Vec2;
use horizon_core::Rect;

/// How near an edge the pointer has hold of it, in pixels of the screen: inside of the part and outside.
const INSIDE: f32 = 7.0;
const OUTSIDE: f32 = 5.0;
/// The smallest a part becomes.
pub(super) const LEAST: f32 = 1.0;

/// The edges that a drag has hold of. None is the part as a whole.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Grip {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

impl Grip {
    pub const WHOLE: Self = Self {
        left: false,
        right: false,
        top: false,
        bottom: false,
    };

    pub const fn is_whole(self) -> bool {
        !self.is_wide() && !self.is_high()
    }

    /// Whether the width changes with it.
    pub const fn is_wide(self) -> bool {
        self.left || self.right
    }

    /// Whether the height does.
    pub const fn is_high(self) -> bool {
        self.top || self.bottom
    }

    pub const fn is_corner(self) -> bool {
        self.is_wide() && self.is_high()
    }

    /// Whether it pulls along the line from the upper left to the lower right.
    pub const fn falls(self) -> bool {
        (self.left && self.top) || (self.right && self.bottom)
    }
}

/// The edges of `area` that a point has hold of, both on the screen. Two of them are a corner.
pub(super) fn grip_at(area: Rect, point: Vec2) -> Grip {
    if !area.expand(OUTSIDE).contains(point) {
        return Grip::WHOLE;
    }
    // One that is too small for two edges is moved and not sized from its other half.
    let first = |value: f32, start: f32, long: f32| {
        value <= start + INSIDE && !(long < INSIDE * 2.0 && value > start + long * 0.5)
    };
    let left = first(point.x, area.x, area.width);
    let top = first(point.y, area.y, area.height);
    Grip {
        left,
        top,
        right: !left && point.x >= area.right() - INSIDE,
        bottom: !top && point.y >= area.bottom() - INSIDE,
    }
}

/// The keys that change what a drag does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Keys {
    /// Shift: along one axis, or in the same proportions.
    pub keeps: bool,
    /// Alt: from the middle.
    pub from_middle: bool,
    /// Ctrl: nothing snaps.
    pub is_free: bool,
}

/// What `start` becomes when `grip` is pulled by `by`.
pub(super) fn sized(start: Rect, grip: Grip, by: Vec2, keys: Keys) -> Rect {
    if grip.is_whole() {
        return start.translate(by);
    }
    let twice = if keys.from_middle { 2.0 } else { 1.0 };
    let pulled = |long: f32, by: f32, first: bool, last: bool| match (first, last) {
        (true, _) => long - by * twice,
        (_, true) => long + by * twice,
        _ => long,
    };
    let mut width = pulled(start.width, by.x, grip.left, grip.right).max(LEAST);
    let mut height = pulled(start.height, by.y, grip.top, grip.bottom).max(LEAST);
    if keys.keeps && start.width > 0.0 && start.height > 0.0 {
        let shape = start.width / start.height;
        let [wider, higher] = [width / start.width, height / start.height].map(|share| (share - 1.0).abs());
        // At a corner the side that was pulled further says how large it is.
        if if grip.is_corner() { wider >= higher } else { grip.is_wide() } {
            height = (width / shape).max(LEAST);
        } else {
            width = (height * shape).max(LEAST);
        }
    }
    around(start, grip, Vec2::new(width, height), keys.from_middle)
}

/// A part of `size` whose edges stay where they are at `start`, except for the pulled ones.
fn around(start: Rect, grip: Grip, size: Vec2, from_middle: bool) -> Rect {
    let place = |at: f32, long: f32, now: f32, first: bool, last: bool| match (first, last) {
        _ if from_middle => at + (long - now) * 0.5,
        (true, _) => at + long - now,
        (_, true) => at,
        // Only the other side was pulled, and this one goes along with it.
        _ => at + (long - now) * 0.5,
    };
    let x = place(start.x, start.width, size.x, grip.left, grip.right);
    let y = place(start.y, start.height, size.y, grip.top, grip.bottom);
    Rect::new(x, y, size.x, size.y)
}

/// A number on tenths, so that nobody reads 318.39996 for where the pointer happened to be.
#[must_use]
pub fn tenths(value: f32) -> f32 {
    // Without the addition it could be the zero below zero.
    (value * 10.0).round() / 10.0 + 0.0
}

pub(super) fn on_tenths(area: Rect) -> Rect {
    Rect::new(tenths(area.x), tenths(area.y), tenths(area.width), tenths(area.height))
}

/// How far a part goes when its step has to be a whole number of `grid`. `free` says which axes a line has hold of already.
pub(super) fn step_on_grid(by: Vec2, grid: f32, is_held: [bool; 2]) -> Vec2 {
    let on = |value: f32, is_held: bool| if is_held { value } else { (value / grid).round() * grid };
    Vec2::new(on(by.x, is_held[0]), on(by.y, is_held[1]))
}

/// The size on the grid, while the edges that aren't pulled stay.
pub(super) fn size_on_grid(start: Rect, now: Rect, grip: Grip, grid: f32, from_middle: bool, is_held: [bool; 2]) -> Rect {
    let on = |value: f32, is_pulled: bool| {
        if is_pulled { (value / grid).round().max(1.0) * grid } else { value }
    };
    let size = Vec2::new(
        on(now.width, grip.is_wide() && !is_held[0]),
        on(now.height, grip.is_high() && !is_held[1]),
    );
    if size == now.size() {
        return now;
    }
    around(start, grip, size, from_middle)
}

/// A line that a part keeps to while it is dragged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Guide {
    /// 0 for a line from top to bottom, 1 for one from left to right.
    pub axis: usize,
    /// Its x, or its y.
    pub at: f32,
    /// Where it begins and ends.
    pub span: [f32; 2],
}

/// The lines of a rectangle along an axis: its edges and its middle.
fn lines(area: Rect, axis: usize) -> [f32; 3] {
    let (at, long) = if axis == 0 { (area.x, area.width) } else { (area.y, area.height) };
    [at, at + long * 0.5, at + long]
}

/// Moves `now` to the nearest lines of what is beside it and of what it is in, where they are within `near`.
///
/// A part that is moved keeps to them with its edges and its middle, one that is sized with the edges that are pulled.
pub(super) fn to_lines(now: Rect, grip: Grip, around: Option<Rect>, beside: &[Rect], near: f32) -> (Rect, Vec<Guide>, [bool; 2]) {
    let mut to = now;
    let mut guides = Vec::new();
    let mut is_held = [false; 2];
    let others = around.into_iter().map(|area| (area, true));
    let others = others.chain(beside.iter().filter(|area| !area.is_empty()).map(|area| (*area, false)));
    let others: Vec<_> = others.collect();
    for axis in 0..2 {
        let (first, last) = if axis == 0 { (grip.left, grip.right) } else { (grip.top, grip.bottom) };
        let mine: &[usize] = match (grip.is_whole(), first, last) {
            (true, ..) => &[0, 1, 2],
            (_, true, _) => &[0],
            (_, _, true) => &[2],
            _ => continue,
        };
        let own = lines(now, axis);
        let mut best: Option<(f32, f32, Rect)> = None;
        for (other, is_around) in &others {
            for (which, line) in lines(*other, axis).into_iter().enumerate() {
                // An edge that is pulled across the middle of all that is around it isn't meant for it.
                if *is_around && which == 1 && !grip.is_whole() {
                    continue;
                }
                for &mine in mine {
                    let by = line - own[mine];
                    if by.abs() <= near && best.is_none_or(|(best, ..)| by.abs() < best.abs()) {
                        best = Some((by, line, *other));
                    }
                }
            }
        }
        let Some((by, at, other)) = best else {
            continue;
        };
        is_held[axis] = true;
        match (axis, grip.is_whole(), first) {
            (0, true, _) => to.x += by,
            (0, _, true) => (to.x, to.width) = (to.x + by, (to.width - by).max(LEAST)),
            (0, ..) => to.width = (to.width + by).max(LEAST),
            (_, true, _) => to.y += by,
            (_, _, true) => (to.y, to.height) = (to.y + by, (to.height - by).max(LEAST)),
            _ => to.height = (to.height + by).max(LEAST),
        }
        let [mine, theirs] = [to, other].map(|area| lines(area, 1 - axis));
        guides.push(Guide {
            axis,
            at,
            span: [mine[0].min(theirs[0]), mine[2].max(theirs[2])],
        });
    }
    (to, guides, is_held)
}

/// The room between a part and what is next to it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Distance {
    pub from: Vec2,
    pub to: Vec2,
}

impl Distance {
    pub fn long(self) -> f32 {
        self.from.distance(self.to)
    }
}

/// The room from each side of `area` to the nearest part, or to the edge of what it is in. A side that touches has none.
pub(super) fn distances(area: Rect, beside: &[Rect], around: Rect) -> Vec<Distance> {
    const TOUCHES: f32 = 0.01;
    let level = |other: &&Rect| other.y < area.bottom() && other.bottom() > area.y;
    let above = |other: &&Rect| other.x < area.right() && other.right() > area.x;
    let nearest = |found: &mut dyn Iterator<Item = f32>, edge: f32, is_before: bool| {
        found.fold(edge, if is_before { f32::max } else { f32::min })
    };
    let left = beside.iter().filter(level).map(|other| other.right());
    let left = nearest(&mut left.filter(|x| *x <= area.x + TOUCHES), around.x, true);
    let right = beside.iter().filter(level).map(|other| other.x);
    let right = nearest(&mut right.filter(|x| *x >= area.right() - TOUCHES), around.right(), false);
    let top = beside.iter().filter(above).map(|other| other.bottom());
    let top = nearest(&mut top.filter(|y| *y <= area.y + TOUCHES), around.y, true);
    let bottom = beside.iter().filter(above).map(|other| other.y);
    let bottom = nearest(&mut bottom.filter(|y| *y >= area.bottom() - TOUCHES), around.bottom(), false);
    let middle = area.center();
    let all = [
        (Vec2::new(left, middle.y), Vec2::new(area.x, middle.y)),
        (Vec2::new(area.right(), middle.y), Vec2::new(right, middle.y)),
        (Vec2::new(middle.x, top), Vec2::new(middle.x, area.y)),
        (Vec2::new(middle.x, area.bottom()), Vec2::new(middle.x, bottom)),
    ];
    let all = all.into_iter().map(|(from, to)| Distance { from, to });
    all.filter(|distance| distance.long() >= 0.5).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RIGHT: Grip = Grip { right: true, ..Grip::WHOLE };
    const UPPER_LEFT: Grip = Grip { left: true, top: true, ..Grip::WHOLE };

    #[test]
    fn a_corner_has_hold_of_two_edges() {
        let area = Rect::new(100.0, 100.0, 200.0, 100.0);
        assert_eq!(grip_at(area, Vec2::new(101.0, 101.0)), UPPER_LEFT);
        assert_eq!(grip_at(area, Vec2::new(302.0, 150.0)), RIGHT);
        assert_eq!(grip_at(area, Vec2::new(200.0, 150.0)), Grip::WHOLE);
        assert_eq!(grip_at(area, Vec2::new(10.0, 10.0)), Grip::WHOLE);
    }

    #[test]
    fn the_edge_across_stays_where_it_is() {
        let start = Rect::new(10.0, 10.0, 100.0, 50.0);
        let keys = Keys::default();
        assert_eq!(sized(start, RIGHT, Vec2::new(20.0, 99.0), keys), Rect::new(10.0, 10.0, 120.0, 50.0));
        assert_eq!(sized(start, UPPER_LEFT, Vec2::new(-10.0, -10.0), keys), Rect::new(0.0, 0.0, 110.0, 60.0));
        assert_eq!(sized(start, RIGHT, Vec2::new(-500.0, 0.0), keys).width, LEAST);
    }

    #[test]
    fn alt_pulls_from_the_middle_and_shift_keeps_the_proportions() {
        let start = Rect::new(0.0, 0.0, 100.0, 50.0);
        let from_middle = Keys { from_middle: true, ..Keys::default() };
        assert_eq!(sized(start, RIGHT, Vec2::new(10.0, 0.0), from_middle), Rect::new(-10.0, 0.0, 120.0, 50.0));
        let keeps = Keys { keeps: true, ..Keys::default() };
        assert_eq!(sized(start, RIGHT, Vec2::new(100.0, 0.0), keeps), Rect::new(0.0, -25.0, 200.0, 100.0));
    }

    #[test]
    fn a_part_keeps_to_the_lines_beside_it() {
        let beside = [Rect::new(200.0, 0.0, 100.0, 50.0)];
        let (to, guides, is_held) = to_lines(Rect::new(0.0, 0.0, 198.5, 50.0), RIGHT, None, &beside, 3.0);
        assert_eq!((to.width, guides.len(), is_held), (200.0, 1, [true, false]));
        let (to, ..) = to_lines(Rect::new(0.0, 0.0, 99.0, 50.0), RIGHT, None, &beside, 3.0);
        assert_eq!(to.width, 99.0);
    }

    #[test]
    fn a_part_that_is_moved_finds_the_middle_of_what_it_is_in() {
        let around = Rect::new(0.0, 0.0, 400.0, 300.0);
        let (to, ..) = to_lines(Rect::new(148.0, 90.0, 100.0, 50.0), Grip::WHOLE, Some(around), &[], 3.0);
        assert_eq!(to.min(), Vec2::new(150.0, 90.0));
    }

    #[test]
    fn a_line_goes_before_the_grid() {
        assert_eq!(step_on_grid(Vec2::new(11.0, 11.0), 8.0, [true, false]), Vec2::new(11.0, 8.0));
        let start = Rect::new(4.0, 0.0, 100.0, 50.0);
        let now = Rect::new(4.0, 0.0, 109.0, 50.0);
        assert_eq!(size_on_grid(start, now, RIGHT, 8.0, false, [false; 2]).width, 112.0);
        assert_eq!(size_on_grid(start, now, RIGHT, 8.0, false, [true, false]), now);
    }

    #[test]
    fn the_distances_end_at_the_nearest_part() {
        let around = Rect::new(0.0, 0.0, 400.0, 300.0);
        let area = Rect::new(100.0, 100.0, 50.0, 50.0);
        let beside = [Rect::new(200.0, 110.0, 20.0, 20.0), Rect::new(0.0, 0.0, 20.0, 20.0)];
        let long: Vec<f32> = distances(area, &beside, around).into_iter().map(Distance::long).collect();
        assert_eq!(long, [100.0, 50.0, 100.0, 150.0]);
    }

    #[test]
    fn numbers_are_on_tenths() {
        assert_eq!(tenths(318.399_96), 318.4);
        assert!(tenths(-0.01).is_sign_positive());
    }
}
