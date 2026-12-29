//! The edge of a shape, as somebody sees it who draws one, and the discs of a brush.

use glam::{Vec2, Vec3};

use crate::place::{Cut, Shape, Side, is_drawn, size_of};

/// Points around a disc of an area.
const AROUND: usize = 48;
/// Metres to each side of an edge at which is asked whether there is one.
const BESIDE: f32 = 0.02;
/// A dab of the brush that is nearer to the last one than this share of its radius adds nothing.
const STEP: f32 = 0.3;

impl Shape {
    /// The lines around it, or beside a path. Each point is as high as the shape is there and not as the ground.
    #[must_use]
    pub fn outline(&self) -> Vec<Vec<Vec3>> {
        match self {
            Self::Area { discs, height } => edges(discs, *height),
            Self::Along { cuts, side, from_edge, distance } => {
                let line = |away: f32, sign: f32| {
                    let at = |cut: &Cut| {
                        let by = Vec2::new(cut.along.y, -cut.along.x) * (away + if *from_edge { cut.half } else { 0.0 }) * sign;
                        cut.at + Vec3::new(by.x, 0.0, by.y)
                    };
                    cuts.iter().map(at).collect::<Vec<_>>()
                };
                let sides: &[f32] = match side {
                    Side::Both => &[1.0, -1.0],
                    Side::Left => &[1.0],
                    Side::Right => &[-1.0],
                };
                sides.iter().flat_map(|sign| distance.map(|away| line(away, *sign))).filter(|line| line.len() > 1).collect()
            }
            Self::Around { center, distance } => {
                let ring = |away: f32| (0..=AROUND).map(|step| *center + turned(step) * away).collect();
                distance.iter().filter(|away| **away > 0.0).map(|away| ring(*away)).collect()
            }
            Self::Shore { lines, distance } => {
                let beside = |line: &Vec<Cut>, away: f32| {
                    let at = |cut: &Cut| cut.at + Vec3::new(cut.along.y, 0.0, -cut.along.x) * away;
                    line.iter().map(at).collect::<Vec<_>>()
                };
                let all = lines.iter().flat_map(|line| distance.map(|away| beside(line, away)));
                all.filter(|line| line.len() > 1).collect()
            }
        }
    }

    /// Square metres.
    #[must_use]
    pub fn size(&self) -> f32 {
        size_of(self)
    }

    /// The box around it, along x and z. `None` for one without any place.
    #[must_use]
    pub fn bounds(&self) -> Option<(Vec2, Vec2)> {
        let around = |at: Vec2, away: f32| (at - away, at + away);
        let join = |a: (Vec2, Vec2), b: (Vec2, Vec2)| (a.0.min(b.0), a.1.max(b.1));
        match self {
            Self::Area { discs, .. } => discs.iter().filter(|disc| disc.z > 0.0).map(|disc| around(disc.truncate(), disc.z)).reduce(join),
            Self::Along { cuts, distance, .. } => {
                cuts.iter().map(|cut| around(Vec2::new(cut.at.x, cut.at.z), cut.half + distance[1].max(0.0))).reduce(join)
            }
            Self::Around { center, distance } => Some(around(Vec2::new(center.x, center.z), distance[1].max(0.0))),
            Self::Shore { lines, distance } => {
                let away = distance[0].abs().max(distance[1].abs());
                lines.iter().flatten().map(|cut| around(Vec2::new(cut.at.x, cut.at.z), away)).reduce(join)
            }
        }
    }
}

fn turned(step: usize) -> Vec3 {
    let (sin, cos) = (step as f32 / AROUND as f32 * std::f32::consts::TAU).sin_cos();
    Vec3::new(cos, 0.0, sin)
}

/// The parts of each disc's rim where the area begins or ends.
fn edges(discs: &[Vec3], height: f32) -> Vec<Vec<Vec3>> {
    let mut lines: Vec<Vec<Vec3>> = Vec::new();
    for disc in discs {
        let mut open: Vec<Vec3> = Vec::new();
        for step in 0..=AROUND {
            let way = turned(step);
            let at = |away: f32| disc.truncate() + Vec2::new(way.x, way.z) * away;
            let radius = disc.z.abs();
            if is_drawn(discs, at(radius - BESIDE)) != is_drawn(discs, at(radius + BESIDE)) {
                open.push(Vec3::new(at(radius).x, height, at(radius).y));
            } else if open.len() > 1 {
                lines.push(std::mem::take(&mut open));
            } else {
                open.clear();
            }
        }
        if open.len() > 1 {
            lines.push(open);
        }
    }
    lines
}

/// Draws with a round brush into an area, or takes away what is there. Discs that nobody sees any more go, so that an area stays as
/// short as it can be. Whether it is another area now.
pub fn dab(discs: &mut Vec<Vec3>, at: Vec2, radius: f32, erases: bool) -> bool {
    let radius = radius.max(0.01);
    if discs.iter().rev().take_while(|disc| (disc.z < 0.0) == erases).any(|disc| disc.z.abs() >= radius && disc.truncate().distance(at) < radius * STEP) {
        return false;
    }
    let is_below = |disc: &Vec3| disc.truncate().distance(at) + disc.z.abs() <= radius;
    let meets = |disc: &Vec3| disc.truncate().distance(at) < radius + disc.z.abs();
    if erases && !discs.iter().any(|disc| disc.z > 0.0 && meets(disc)) {
        return false;
    }
    discs.retain(|disc| !is_below(disc));
    if !erases || discs.iter().any(|disc| disc.z > 0.0 && meets(disc)) {
        discs.push(at.extend(if erases { -radius } else { radius }));
    }
    if discs.iter().all(|disc| disc.z < 0.0) {
        discs.clear();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_brush_draws_an_area_and_takes_it_away() {
        let mut discs = vec![];
        assert!(!dab(&mut discs, Vec2::ZERO, 2.0, true), "there is nothing to take away");
        assert!(dab(&mut discs, Vec2::ZERO, 2.0, false));
        assert!(!dab(&mut discs, Vec2::new(0.1, 0.0), 2.0, false), "it is drawn there already");
        assert!(dab(&mut discs, Vec2::new(3.0, 0.0), 2.0, false));
        assert_eq!(discs.len(), 2);
        // A large one has both below it.
        assert!(dab(&mut discs, Vec2::new(1.5, 0.0), 8.0, false));
        assert_eq!(discs, [Vec3::new(1.5, 0.0, 8.0)]);
        assert!(dab(&mut discs, Vec2::new(1.5, 0.0), 3.0, true));
        assert_eq!(discs.len(), 2, "a hole");
        let area = Shape::Area { discs: discs.clone(), height: 0.0 }.size();
        assert!((area - std::f32::consts::PI * (64.0 - 9.0)).abs() < 3.0, "{area}");
        assert!(dab(&mut discs, Vec2::new(1.5, 0.0), 9.0, true));
        assert!(discs.is_empty(), "{discs:?}");
    }

    #[test]
    fn the_outline_leaves_out_what_is_inside() {
        let discs = vec![Vec3::new(0.0, 0.0, 5.0), Vec3::new(5.0, 0.0, 5.0)];
        let shape = Shape::Area { discs: discs.clone(), height: 2.0 };
        let lines = shape.outline();
        assert!(!lines.is_empty());
        for at in lines.iter().flatten() {
            let flat = Vec2::new(at.x, at.z);
            let nearest = discs.iter().map(|disc| flat.distance(disc.truncate())).fold(f32::MAX, f32::min);
            assert!((nearest - 5.0).abs() < 0.05 && at.y == 2.0, "{at}");
        }
        assert_eq!(shape.bounds(), Some((Vec2::new(-5.0, -5.0), Vec2::new(10.0, 5.0))));
        assert_eq!(Shape::Area { discs: vec![], height: 0.0 }.bounds(), None);
    }

    #[test]
    fn a_band_beside_a_path_has_a_line_at_each_end() {
        let cut = |x: f32| Cut { at: Vec3::new(x, 1.0, 0.0), along: Vec2::X, half: 2.0, gone: x };
        let shape = |side, from_edge| Shape::Along { cuts: vec![cut(0.0), cut(10.0)], side, from_edge, distance: [1.0, 4.0] };
        let lines = shape(Side::Left, true).outline();
        // Whoever goes to the right on a map has the left above, where z is smaller.
        assert_eq!(lines, [vec![Vec3::new(0.0, 1.0, -3.0), Vec3::new(10.0, 1.0, -3.0)], vec![Vec3::new(0.0, 1.0, -6.0), Vec3::new(10.0, 1.0, -6.0)]]);
        assert_eq!(shape(Side::Both, true).outline().len(), 4);
        assert_eq!(shape(Side::Right, false).outline()[1][0].z, 4.0);
        let ring = Shape::Around { center: Vec3::ZERO, distance: [0.0, 3.0] }.outline();
        assert_eq!(ring.len(), 1);
        assert!(ring[0].iter().all(|at| (at.length() - 3.0).abs() < 1e-4));
    }
}
