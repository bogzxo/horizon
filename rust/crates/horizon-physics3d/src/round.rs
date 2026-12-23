//! Boxes, balls and upright capsules, and how an upright capsule reaches them.
//!
//! A character is an upright capsule, and nearly all it meets are other characters and boxes. Seen from the middle of
//! the character, each of them is a box with round edges: the character's height makes the box taller, and its radius
//! makes the edges round. The way to such a box is a few quadratic equations, where the search that works for all
//! shapes takes twenty times as long and is off by a little.

use glam::DVec3;
use rapier3d::math::{Pose, Vector};
use rapier3d::parry::query::{Contact, ShapeCastHit, ShapeCastStatus};
use rapier3d::parry::shape::{Capsule, Shape};

/// How far from upright counts as upright.
const UPRIGHT: f32 = 1.0e-5;
/// Nearer than this the direction between two things says nothing.
const TOO_NEAR: f64 = 1.0e-5;

#[derive(Clone, Copy)]
pub struct Round {
    middle: DVec3,
    /// Its own directions in the world.
    axes: [DVec3; 3],
    half: DVec3,
    radius: f64,
    /// By how much a character's height makes it bigger along each axis.
    tall: DVec3,
}

fn wide(v: Vector) -> DVec3 {
    DVec3::new(v.x.into(), v.y.into(), v.z.into())
}

fn narrow(v: DVec3) -> Vector {
    Vector::new(v.x as f32, v.y as f32, v.z as f32)
}

impl Round {
    /// `None` for every other shape, and for one that leans.
    pub fn new(at: &Pose, shape: &dyn Shape) -> Option<Self> {
        let (middle, half, radius) = if let Some(cuboid) = shape.as_cuboid() {
            (Vector::ZERO, cuboid.half_extents, 0.0)
        } else if let Some(capsule) = shape.as_capsule() {
            let (a, b) = (capsule.segment.a, capsule.segment.b);
            let half = (b - a) * 0.5;
            if half.x != 0.0 || half.z != 0.0 {
                return None;
            }
            ((a + b) * 0.5, half.abs(), capsule.radius)
        } else {
            (Vector::ZERO, Vector::ZERO, shape.as_ball()?.radius)
        };
        let up = (at.rotation.inverse() * Vector::Y).abs();
        // A ball has no direction. A capsule has to stand, and a box may lie on any side.
        let ball = half == Vector::ZERO;
        let upright = [up.x, up.y, up.z].iter().filter(|part| **part < UPRIGHT).count() == 2;
        if !ball && !upright {
            return None;
        }
        let axes = [Vector::X, Vector::Y, Vector::Z];
        let (axes, tall) = if ball { (axes, Vector::Y) } else { (axes.map(|axis| at.rotation * axis), up.round()) };
        Some(Self {
            middle: wide(*at * middle),
            axes: axes.map(wide),
            half: wide(half),
            radius: radius.into(),
            tall: wide(tall),
        })
    }

    fn inside(&self, way: DVec3) -> DVec3 {
        DVec3::new(self.axes[0].dot(way), self.axes[1].dot(way), self.axes[2].dot(way))
    }

    fn outside(&self, way: DVec3) -> DVec3 {
        self.axes[0] * way.x + self.axes[1] * way.y + self.axes[2] * way.z
    }

    fn half_for(&self, capsule: &Capsule) -> DVec3 {
        self.half + self.tall * f64::from(capsule.segment.b.y.abs())
    }

    /// The first point on the way of at most `reach` at which `capsule` is only `gap` away. `way` has the length 1.
    /// `Err` when the two are so deep in each other that it takes another way to find out.
    pub fn cast(
        &self,
        capsule: &Capsule,
        (from, way): (Vector, Vector),
        reach: f32,
        gap: f32,
    ) -> Result<Option<ShapeCastHit>, ()> {
        let half = self.half_for(capsule);
        let round = self.radius + f64::from(capsule.radius) + f64::from(gap);
        let start = self.inside(wide(from) - self.middle);
        let way = self.inside(wide(way));
        let off = start - start.clamp(-half, half);
        let (time, off) = if off.length_squared() <= round * round {
            if off.length_squared() < TOO_NEAR * TOO_NEAR {
                return Err(());
            }
            if off.dot(way) >= 0.0 {
                return Ok(None);
            }
            (0.0, off)
        } else {
            let Some(time) = first(start, way, half, round, reach.into()) else {
                return Ok(None);
            };
            let there = start + way * time;
            (time, there - there.clamp(-half, half))
        };
        let normal = off.normalize();
        let there = start + way * time;
        // The nearest point of the box itself, as low or high as the character is there.
        let bare = there.clamp(-self.half, self.half);
        let touching = self.middle + self.outside(bare + normal * self.radius);
        let normal = narrow(self.outside(normal));
        let own = capsule.segment.b.y.abs();
        let end = Vector::new(0.0, (touching.y as f32 - from.y).clamp(-own, own), 0.0);
        Ok(Some(ShapeCastHit {
            time_of_impact: time as f32,
            witness1: narrow(touching),
            witness2: end - normal * capsule.radius,
            normal1: normal,
            normal2: -normal,
            subshape1: 0,
            subshape2: 0,
            status: if time > 0.0 {
                ShapeCastStatus::Converged
            } else {
                ShapeCastStatus::PenetratingOrWithinTargetDist
            },
        }))
    }

    /// How deep `capsule` is in it, if it is. `Err` as in [`Self::cast`].
    pub fn contact(&self, capsule: &Capsule, from: Vector) -> Result<Option<Contact>, ()> {
        let half = self.half_for(capsule);
        let start = self.inside(wide(from) - self.middle);
        let off = start - start.clamp(-half, half);
        let away = off.length();
        let dist = away - self.radius - f64::from(capsule.radius);
        if dist > 0.0 {
            return Ok(None);
        }
        if away < TOO_NEAR {
            return Err(());
        }
        let normal = off / away;
        let bare = start.clamp(-self.half, self.half);
        let point = narrow(self.middle + self.outside(bare + normal * self.radius));
        let normal = narrow(self.outside(normal));
        let dist = dist as f32;
        Ok(Some(Contact {
            point1: point + normal * dist,
            point2: point,
            normal1: -normal,
            normal2: normal,
            dist,
            subshape1: 0,
            subshape2: 0,
        }))
    }
}

/// When a point that starts outside a box with round edges enters it.
///
/// The planes of the box's sides part the way into at most seven pieces. On each of them the nearest side, edge or
/// corner stays the same, and the square of the distance to it is a parabola.
fn first(start: DVec3, way: DVec3, half: DVec3, round: f64, reach: f64) -> Option<f64> {
    let (start, way, half) = (start.to_array(), way.to_array(), half.to_array());
    let (mut enter, mut leave) = (0.0f64, reach);
    for i in 0..3 {
        let wide = half[i] + round;
        if way[i] == 0.0 {
            if start[i].abs() > wide {
                return None;
            }
            continue;
        }
        let (a, b) = ((-wide - start[i]) / way[i], (wide - start[i]) / way[i]);
        enter = enter.max(a.min(b));
        leave = leave.min(a.max(b));
    }
    let mut from = enter;
    while from <= leave {
        let mut to = leave;
        let (mut a, mut b, mut c) = (0.0, 0.0, -round * round);
        for i in 0..3 {
            // Seen along the way, the box's sides are at `-half` and `half` on this axis.
            let (at, speed) = if way[i] < 0.0 { (-start[i], -way[i]) } else { (start[i], way[i]) };
            let side = if speed == 0.0 {
                if at.abs() <= half[i] {
                    continue;
                }
                half[i].copysign(at)
            } else {
                let (near, far) = ((-half[i] - at) / speed, (half[i] - at) / speed);
                if from < near {
                    to = to.min(near);
                    -half[i]
                } else if from < far {
                    to = to.min(far);
                    continue;
                } else {
                    half[i]
                }
            };
            let off = at - side;
            a += speed * speed;
            b += off * speed;
            c += off * off;
        }
        let root = b * b - a * c;
        if a > 0.0 && root >= 0.0 {
            let root = root.sqrt();
            // What rounding makes of the ends of a piece must not open a gap between two of them.
            let hit = ((-b - root) / a).max(from);
            if hit <= to && hit <= (root - b) / a {
                return Some(hit);
            }
        } else if a == 0.0 && c <= 0.0 {
            return Some(from);
        }
        if to <= from {
            // Two sides in the same place. The next piece starts right behind them.
            from = from.next_up();
        } else {
            from = to;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use rapier3d::parry::query;
    use rapier3d::parry::shape::{Ball, Cuboid};

    /// The distance between a point and a capsule or a box, in the world and without any of the above.
    fn distance(at: &Pose, shape: &dyn Shape, capsule: &Capsule, from: DVec3) -> f64 {
        let turn = at.rotation;
        let turn = glam::DQuat::from_xyzw(turn.x.into(), turn.y.into(), turn.z.into(), turn.w.into()).normalize();
        let (half, round) = match (shape.as_cuboid(), shape.as_capsule(), shape.as_ball()) {
            (Some(cuboid), ..) => (wide(cuboid.half_extents), 0.0),
            (_, Some(capsule), _) => (wide(capsule.segment.b.abs()), capsule.radius),
            (.., Some(ball)) => (DVec3::ZERO, ball.radius),
            _ => unreachable!(),
        };
        let own = f64::from(capsule.segment.b.y);
        let to = |height: f64| {
            let point = turn.inverse() * (from + DVec3::Y * height - wide(at.translation));
            point.distance(point.clamp(-half, half))
        };
        // The distance along the character's middle line has one valley.
        let (mut low, mut high) = (-own, own);
        for _ in 0..60 {
            let (a, b) = (low + (high - low) / 3.0, high - (high - low) / 3.0);
            if to(a) <= to(b) { high = b } else { low = a }
        }
        to(low) - f64::from(round) - f64::from(capsule.radius)
    }

    /// The same from parry. Its search is off by up to three millimetres between round shapes, so it is asked for the
    /// distance between their cores, which it finds exactly.
    fn parry(at: &Pose, shape: &dyn Shape, capsule: &Capsule, from: Vector) -> f32 {
        let from = Pose::from_translation(from);
        let (core, round): (&dyn Shape, f32) = match (shape.as_capsule(), shape.as_ball()) {
            (Some(other), _) => (&other.segment, other.radius),
            (_, Some(ball)) => (&Ball::new(0.0), ball.radius),
            _ => (shape, 0.0),
        };
        query::distance(at, core, &from, &capsule.segment).unwrap().distance - round - capsule.radius
    }

    #[test]
    fn a_sweep_stops_where_the_distance_says() {
        let mut seed = 7u64;
        let mut random = |from: f32, to: f32| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            from + (to - from) * ((seed >> 40) as f32 / (1u64 << 24) as f32)
        };
        let capsule = Capsule::new_y(0.6, 0.28);
        let gap = 0.02;
        let (mut hits, mut misses) = (0, 0);
        for round in 0..12_000 {
            let half = Vector::new(random(0.1, 2.0), random(0.1, 2.0), random(0.1, 2.0));
            let shape: Box<dyn Shape> = match round % 3 {
                0 => Box::new(Cuboid::new(half)),
                1 => Box::new(Capsule::new_y(half.x, half.y)),
                _ => Box::new(Ball::new(half.x)),
            };
            let turned = Vector::new(0.0, random(-3.0, 3.0), 0.0);
            let mut at = Pose::new(Vector::new(random(-1.0, 1.0), random(-1.0, 1.0), random(-1.0, 1.0)), turned);
            if round % 2 == 0 && round % 3 == 0 {
                at.rotation = at.rotation * Pose::rotation(Vector::X * std::f32::consts::FRAC_PI_2).rotation;
            }
            let from = Vector::new(random(-4.0, 4.0), random(-4.0, 4.0), random(-4.0, 4.0));
            let mut way = Vector::new(random(-3.0, 3.0), random(-3.0, 3.0), random(-3.0, 3.0)) - from;
            // Along the axes too, where a piece of the way never ends.
            match round % 7 {
                0 => way = Vector::X,
                1 => way = -Vector::Y,
                2 => way.y = 0.0,
                _ => {}
            }
            let way = way.normalize();
            let far = |time: f64| distance(&at, &*shape, &capsule, wide(from) + wide(way) * time) - f64::from(gap);
            let made = Round::new(&at, &*shape).expect("it stands upright");
            let begin = far(0.0);
            let contact = made.contact(&capsule, from);
            if let Ok(contact) = contact {
                let depth = begin + f64::from(gap);
                assert!(
                    contact.map_or(depth > -1e-5, |c| (f64::from(c.dist) - depth).abs() < 1e-5),
                    "{round}: {depth}"
                );
            }
            let Ok(hit) = made.cast(&capsule, (from, way), 8.0, gap) else {
                assert!(begin < -0.29, "{round}: {begin}");
                continue;
            };
            match hit {
                Some(hit) if hit.time_of_impact > 0.0 => {
                    let time = f64::from(hit.time_of_impact);
                    assert!(far(time).abs() < 1e-5, "{round}: {} away at {time}", far(time));
                    assert!((0..40).all(|part| far(time * f64::from(part) / 40.0) > -1e-5), "{round}: too late");
                    // Along the normal the distance grows as fast as one can go.
                    let there = wide(from) + wide(way) * time + wide(hit.normal1) * 0.01;
                    let grown = distance(&at, &*shape, &capsule, there) - f64::from(gap);
                    assert!((grown - 0.01).abs() < 2e-5, "{round}: {grown}");
                    let parry = parry(&at, &*shape, &capsule, from + way * hit.time_of_impact);
                    assert!((parry - gap).abs() < 2e-5, "{round}: parry says {parry}");
                    hits += 1;
                }
                Some(hit) => assert!(begin < 1e-5 && far(1e-3) < begin + 2e-6, "{round}: {hit:?}"),
                None if begin <= 0.0 => assert!(far(1e-3) >= begin - 2e-6, "{round}: goes deeper"),
                None => {
                    assert!((0..=100).all(|part| far(f64::from(part) * 0.08) > -1e-5), "{round}: missed");
                    let parry = |part: i32| parry(&at, &*shape, &capsule, from + way * (part as f32 * 0.32));
                    assert!((0..=25).all(|part| parry(part) > gap - 2e-5), "{round}: parry says it hits");
                    misses += 1;
                }
            }
        }
        assert!(hits > 2_000 && misses > 2_000, "{hits} hits and {misses} misses");
    }

    #[test]
    fn what_leans_is_left_to_rapier() {
        let leaning = Pose::rotation(Vector::X * 0.01);
        assert!(Round::new(&leaning, &Cuboid::new(Vector::ONE)).is_none());
        assert!(Round::new(&leaning, &Capsule::new_y(0.5, 0.3)).is_none());
        assert!(Round::new(&leaning, &Ball::new(0.5)).is_some());
        assert!(Round::new(&Pose::IDENTITY, &Capsule::new_x(0.5, 0.3)).is_none());
    }
}
