//! A line that somebody walks along.

use glam::Vec3;
use serde::{Deserialize, Serialize};

/// Metres between two points that are the same one.
const SAME: f32 = 0.01;
/// Metres above or below the line that don't count, because it may lie on the ground or hang over it.
const OVER: f32 = 1.5;
/// Metres to the end of the line at which somebody turns back, and at which they are there.
const TURNS: f32 = 0.3;
const ENDS: f32 = 0.12;
/// Metres of the line that are looked through for its next place on the ground.
const FARTHEST: f32 = 128.0;

/// A place on a line: the number of a piece, and which part of it lies behind, from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct At {
    piece: u32,
    part: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Line {
    points: Vec<Vec3>,
    closed: bool,
    repeat: bool,
    /// From the last point to the first.
    back: bool,
    /// How far they are. `None` before the first step.
    at: Option<At>,
    /// Where they come back to the line, when something is in the way.
    around: Option<(Vec3, At)>,
    /// So many metres further along the line than usual, because it can't be reached before.
    further: f32,
}

/// Where to go along a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Target {
    pub place: Vec3,
    /// How many metres somebody is beside the line.
    pub beside: f32,
    /// Metres to the end, when it is near.
    pub left: Option<f32>,
}

impl Line {
    pub fn new(mut points: Vec<Vec3>, closed: bool, repeat: bool) -> Self {
        points.retain(|point| point.is_finite());
        points.dedup_by(|next, point| next.distance(*point) < SAME);
        if closed && points.len() > 1 && points[0].distance(points[points.len() - 1]) < SAME {
            points.pop();
        }
        let closed = closed && points.len() > 2;
        Self { points, closed, repeat, back: false, at: None, around: None, further: 0.0 }
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    pub fn repeats(&self) -> bool {
        self.repeat
    }

    /// The point that comes next.
    pub fn next(&self) -> Option<Vec3> {
        let next = self.at.map_or(0, |at| at.piece as usize + 1);
        (!self.is_empty()).then(|| self.point(next.min(self.pieces())))
    }

    fn pieces(&self) -> usize {
        if self.closed { self.points.len() } else { self.points.len().saturating_sub(1) }
    }

    /// The points in the order of the walk. After the last one of a closed line comes the first again.
    fn point(&self, number: usize) -> Vec3 {
        let count = self.points.len();
        let number = number % count;
        self.points[if self.back { count - 1 - number } else { number }]
    }

    fn piece(&self, number: usize) -> [Vec3; 2] {
        [self.point(number), self.point(number + 1)]
    }

    fn place(&self, at: At) -> Vec3 {
        let [from, to] = self.piece(at.piece as usize);
        if self.pieces() == 0 { from } else { from.lerp(to, at.part) }
    }

    /// The nearest place on some pieces, the first of several, each from a part of it on.
    fn nearest(&self, feet: Vec3, pieces: impl Iterator<Item = (usize, f32)>) -> Option<At> {
        let mut best: Option<(f32, At)> = None;
        for (number, least) in pieces {
            let [from, to] = self.piece(number);
            let way = to - from;
            let part = ((feet - from).dot(way) / way.length_squared()).clamp(least, 1.0);
            let away = (from + way * part).distance_squared(feet);
            if best.is_none_or(|(nearest, _)| away < nearest) {
                best = Some((away, At { piece: number as u32, part }));
            }
        }
        best.map(|(_, at)| at)
    }

    /// The pieces from a place on, as far as they begin before so many metres are over. A closed line that repeats goes on
    /// after its end.
    fn from(&self, at: At, metres: f32) -> impl Iterator<Item = (usize, f32)> + '_ {
        let count = self.pieces();
        let most = if self.closed && self.repeat { count * 2 } else { count };
        let mut gone = 0.0;
        (at.piece as usize..most).map_while(move |number| {
            if gone > metres {
                return None;
            }
            let least = if number == at.piece as usize { at.part } else { 0.0 };
            let [from, to] = self.piece(number);
            gone += from.distance(to) * (1.0 - least);
            Some((number, least))
        })
    }

    /// The place so many metres further along, or the end, and the metres that are left to it then.
    fn ahead(&self, at: At, metres: f32) -> (At, Option<f32>) {
        let (mut left, mut last) = (metres, at);
        for (number, least) in self.from(at, metres) {
            let [from, to] = self.piece(number);
            let long = from.distance(to);
            let rest = long * (1.0 - least);
            if rest >= left {
                return (At { piece: number as u32, part: least + left / long }, None);
            }
            left -= rest;
            last = At { piece: number as u32, part: 1.0 };
        }
        (last, Some(metres - left))
    }

    /// Goes on along the line and gives the place so many metres ahead. `None` when they are at its end.
    pub fn go_on(&mut self, feet: Vec3, metres: f32) -> Option<Target> {
        if self.is_empty() {
            return None;
        }
        // Once more after turning back.
        for _ in 0..2 {
            let at = match self.at {
                Some(at) => self.nearest(feet, self.from(at, metres * 2.0)).unwrap_or(at),
                None => self.nearest(feet, (0..self.pieces()).map(|number| (number, 0.0))).unwrap_or_default(),
            };
            let at = if self.pieces() > 0 { At { piece: at.piece % self.pieces() as u32, ..at } } else { at };
            self.at = Some(at);
            let (next, left) = self.ahead(at, metres);
            let place = self.place(next);
            let away = place - feet;
            let to_end = away.with_y(0.0).length();
            if left.is_some_and(|left| left <= TURNS) && to_end <= if self.repeat { TURNS } else { ENDS } {
                if !self.repeat || self.pieces() == 0 {
                    return None;
                }
                (self.back, self.at) = (!self.back, Some(At::default()));
                self.is_on();
                continue;
            }
            let beside = self.place(at) - feet;
            let beside = beside.with_y((beside.y.abs() - OVER).max(0.0)).length();
            return Some(Target { place, beside, left: left.map(|_| to_end) });
        }
        None
    }

    /// Where to come back to the line.
    pub fn detour(&mut self, metres: f32) -> Vec3 {
        if let Some((place, _)) = self.around {
            return place;
        }
        let (at, _) = self.ahead(self.at.unwrap_or_default(), metres + self.further);
        let place = self.place(at);
        self.around = Some((place, at));
        place
    }

    /// They walk along it again.
    pub fn is_on(&mut self) {
        (self.around, self.further) = (None, 0.0);
    }

    /// They have come back to it.
    pub fn is_back(&mut self) {
        if let Some((_, At { piece, part })) = self.around {
            self.at = Some(At { piece: piece % self.pieces().max(1) as u32, part });
        }
        self.is_on();
    }

    /// Takes a place further along, because nothing leads to the last one. `false` when there is none.
    pub fn look_further(&mut self) -> bool {
        self.around = None;
        let (_, end) = self.ahead(self.at.unwrap_or_default(), self.further);
        if end.is_some() && self.further > 0.0 || self.further >= FARTHEST {
            self.further = 0.0;
            return false;
        }
        self.further = (self.further * 2.0).max(1.0);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square() -> Vec<Vec3> {
        [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]].map(|[x, z]| Vec3::new(x, 0.0, z)).to_vec()
    }

    /// Walks it with steps of 10 cm and gives the corners that it came by and whether it came to an end.
    fn walk(line: &mut Line, mut feet: Vec3, metres: f32) -> (Vec<usize>, bool) {
        let mut corners = Vec::new();
        for _ in 0..(metres * 10.0) as usize {
            let Some(target) = line.go_on(feet, 1.0) else { return (corners, true) };
            feet += (target.place - feet).clamp_length_max(0.1);
            if let Some(at) = square().iter().position(|corner| corner.distance(feet) < 0.8)
                && corners.last() != Some(&at)
            {
                corners.push(at);
            }
        }
        (corners, false)
    }

    #[test]
    fn a_line_is_walked_once_to_and_fro_and_round_and_round() {
        let feet = Vec3::new(4.0, 0.0, 1.0);
        assert_eq!(walk(&mut Line::new(square(), false, false), feet, 100.0), (vec![1, 2, 3], true));
        assert_eq!(walk(&mut Line::new(square(), true, false), feet, 100.0), (vec![1, 2, 3, 0], true));
        let (corners, ended) = walk(&mut Line::new(square(), false, true), feet, 88.0);
        assert!(!ended && corners.starts_with(&[1, 2, 3, 2, 1, 0, 1]), "{corners:?}");
        let (corners, ended) = walk(&mut Line::new(square(), true, true), feet, 88.0);
        assert!(!ended && corners.starts_with(&[1, 2, 3, 0, 1, 2, 3, 0]), "{corners:?}");
    }

    #[test]
    fn a_line_with_nothing_to_it_ends() {
        assert!(Line::new(vec![Vec3::NAN], true, true).is_empty());
        let mut one = Line::new(vec![Vec3::ONE, Vec3::ONE], true, true);
        assert_eq!(one.go_on(Vec3::ZERO, 1.0).map(|target| target.place), Some(Vec3::ONE));
        assert_eq!(one.go_on(Vec3::ONE, 1.0), None);
        assert!(!(0..20).all(|_| one.look_further()));
    }

    #[test]
    fn it_comes_back_to_the_line_further_on() {
        let mut line = Line::new(square(), false, false);
        line.go_on(Vec3::ZERO, 1.0).expect("it goes on");
        assert_eq!(line.detour(1.0), Vec3::X);
        assert!(line.look_further() && line.look_further());
        assert_eq!(line.detour(1.0), Vec3::X * 3.0);
        line.is_back();
        assert_eq!(line.go_on(Vec3::X * 3.0, 1.0).map(|target| target.place), Some(Vec3::X * 4.0));
        assert_eq!(line.next(), Some(Vec3::X * 10.0));
        assert!(!(0..20).all(|_| line.look_further()), "the line has an end");
    }
}
