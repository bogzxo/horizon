//! Our shapes as rapier's, and the few questions about two shapes that rapier's step doesn't answer.

use glam::Vec2;
use rapier2d::math::{Pose, Vector};
use rapier2d::parry::bounding_volume::Aabb;
use rapier2d::parry::query::{self, ShapeCastOptions};
use rapier2d::parry::shape::{Shape, SharedShape};

use crate::shape::ColliderShape;

/// A convex piece of a collider, and where it lies from the body.
#[derive(Clone)]
pub struct Part {
    pub offset: Vec2,
    pub shape: SharedShape,
}

/// A piece in the world.
#[derive(Clone, Copy)]
pub struct Placed<'a> {
    pub at: Vec2,
    pub shape: &'a dyn Shape,
}

pub fn vector(v: Vec2) -> Vector {
    Vector::new(v.x, v.y)
}

pub fn vec2(v: Vector) -> Vec2 {
    Vec2::new(v.x, v.y)
}

impl Part {
    pub fn placed(&self, body: Vec2) -> Placed<'_> {
        Placed { at: body + self.offset, shape: &*self.shape }
    }
}

impl Placed<'_> {
    pub fn pose(&self) -> Pose {
        Pose::from_translation(vector(self.at))
    }
    pub fn moved(self, by: Vec2) -> Self {
        Self { at: self.at + by, ..self }
    }
    pub fn aabb(&self) -> Aabb {
        self.shape.compute_aabb(&self.pose())
    }
    /// Shapes with a round outline touch when they are exactly as far apart as they are wide. Two flat ones
    /// that only share a side don't, so that a box may stand right against another.
    fn round(&self) -> bool {
        self.shape.as_ball().is_some() || self.shape.as_capsule().is_some() || self.shape.as_segment().is_some()
    }

    pub fn overlaps(&self, other: &Placed) -> bool {
        if let (Some(a), Some(b)) = (self.shape.as_cuboid(), other.shape.as_cuboid()) {
            let far = (self.at - other.at).abs();
            let wide = vec2(a.half_extents) + vec2(b.half_extents);
            return far.cmplt(wide).all();
        }
        if self.round() || other.round() {
            return query::intersection_test(&self.pose(), self.shape, &other.pose(), other.shape)
                .is_ok_and(|hit| hit.intersecting);
        }
        self.depth(other).is_some_and(|(depth, _)| depth > HAIR)
    }

    /// How deep the two are in each other, and the way out for the other one. `None` when they are apart.
    pub fn depth(&self, other: &Placed) -> Option<(f32, Vec2)> {
        let contact = query::contact(&self.pose(), self.shape, &other.pose(), other.shape, 0.0).ok()??;
        (contact.dist <= 0.0).then(|| (-contact.dist, vec2(contact.normal1)))
    }

    /// How far this one gets along `way`, a direction, before it meets the other. `None` when it doesn't within
    /// `length`. In the other one already, it gets nowhere if it would go deeper, and is free to go elsewhere.
    pub fn meets(&self, way: Vec2, length: f32, other: &Placed) -> Option<f32> {
        if let (Some(a), Some(b)) = (self.shape.as_cuboid(), other.shape.as_cuboid()) {
            return boxes_meet(way, length, other.at - self.at, vec2(a.half_extents) + vec2(b.half_extents));
        }
        if let Some((_, out)) = self.depth(other) {
            return (out.dot(way) > ALONG).then_some(0.0);
        }
        let options = ShapeCastOptions { max_time_of_impact: length, ..Default::default() };
        let still = Vector::ZERO;
        query::cast_shapes(&self.pose(), vector(way), self.shape, &other.pose(), still, other.shape, options)
            .ok()?
            .filter(|hit| vec2(hit.normal1).dot(way) > ALONG)
            .map(|hit| hit.time_of_impact)
    }
}

/// [`Placed::meets`] for two boxes, whose middles are `away` from each other and that touch when they are `wide`
/// apart. Floors and walls are rows of boxes. A box that slides along one must not get caught on the next, so
/// sides that only touch, or share no more than a hair, don't meet.
fn boxes_meet(way: Vec2, length: f32, away: Vec2, wide: Vec2) -> Option<f32> {
    let (mut enter, mut leave) = (f32::MIN, f32::MAX);
    for axis in 0..2 {
        if way[axis] == 0.0 {
            if away[axis].abs() >= wide[axis] - HAIR {
                return None;
            }
            continue;
        }
        let side = wide[axis] * way[axis].signum();
        enter = enter.max((away[axis] - side) / way[axis]);
        leave = leave.min((away[axis] + side) / way[axis]);
    }
    if enter >= leave || leave <= 0.0 || enter > length {
        return None;
    }
    if enter >= 0.0 {
        return Some(enter);
    }
    // In each other already. The way out is the shortest one.
    let deep = wide - away.abs();
    let axis = usize::from(deep.y < deep.x);
    (way[axis] * away[axis] > 0.0).then_some(0.0)
}

/// A move this little into a surface goes along it.
const ALONG: f32 = 0.01;
const HAIR: f32 = 1.0e-3;

/// The space that is left between a body that stops flush and what stops it: a few steps of an `f32` that
/// far from the origin.
pub fn gap(at: Vec2) -> f32 {
    (at.abs().max_element() * 4.0 * f32::EPSILON).max(0.002)
}

/// The convex pieces of a shape. An outline, which only particles and rays meet, gets the box around it.
pub fn parts(shape: &ColliderShape, out: &mut Vec<Part>) {
    let mut add = |offset, shape| out.push(Part { offset, shape });
    if !shape.local_bounds().is_some_and(|(min, max)| min.is_finite() && max.is_finite()) {
        return;
    }
    let cuboid = |min: Vec2, max: Vec2| {
        let half = ((max - min) * 0.5).abs();
        ((min + max) * 0.5, SharedShape::cuboid(half.x, half.y))
    };
    match shape {
        ColliderShape::Rectangle { min, max } => {
            let (at, shape) = cuboid(*min, *max);
            add(at, shape);
        }
        ColliderShape::Circle { center, radius } => add(*center, SharedShape::ball(*radius)),
        ColliderShape::Capsule { a, b, radius } => {
            add(Vec2::ZERO, SharedShape::capsule(vector(*a), vector(*b), *radius));
        }
        ColliderShape::Polygon { vertices, .. } => {
            let points: Vec<_> = vertices.iter().copied().map(vector).collect();
            if let Some(hull) = SharedShape::convex_hull(&points) {
                add(Vec2::ZERO, hull);
            }
        }
        ColliderShape::Edge { vertices, closed, half_thickness } => {
            let count = if *closed { vertices.len() } else { vertices.len().saturating_sub(1) };
            for i in 0..count {
                let (a, b) = (vector(vertices[i]), vector(vertices[(i + 1) % vertices.len()]));
                add(Vec2::ZERO, if *half_thickness > 0.0 {
                    SharedShape::capsule(a, b, *half_thickness)
                } else {
                    SharedShape::segment(a, b)
                });
            }
        }
        ColliderShape::Outline { .. } => {
            if let Some((min, max)) = shape.local_bounds() {
                let (at, shape) = cuboid(min, max);
                add(at, shape);
            }
        }
    }
}
