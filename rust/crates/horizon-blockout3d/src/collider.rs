//! Colliders of the block shapes: primitives where one fits, else convex pieces.
//!
//! The boxes of walls and rooms are the largest that fit, so they overlap at the corners. A body that
//! slides along a wall then never meets the end of a box in the middle of it.

use glam::{DVec2, DVec3, Quat, Vec3};

use crate::shape::{self, Arch, Flight, SHAFT};
use crate::{BlockCollider, BlockShape, BlockSpec, ColliderPiece};

/// A round block with at most this many sides has corners that can be felt, and keeps them.
pub(crate) const CORNERED: u16 = 16;
/// The hull of a sphere that is no ball. More points cost time and change nothing that can be felt.
const HULL_SIDES: u16 = 20;

pub(crate) fn collider(spec: &BlockSpec) -> BlockCollider {
    if shape::check(spec).is_err() {
        return BlockCollider::default();
    }
    BlockCollider { pieces: pieces(spec) }
}

fn cuboid(low: DVec3, high: DVec3) -> ColliderPiece {
    ColliderPiece::Box {
        center: ((low + high) * 0.5).as_vec3(),
        rotation: Quat::IDENTITY,
        half_extent: ((high - low) * 0.5).as_vec3(),
    }
}

/// The corners of the mesh `shape` has in this size.
fn hull(shape: BlockShape, size: Vec3) -> ColliderPiece {
    let mut points: Vec<Vec3> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for p in (BlockSpec { shape, size }).mesh().positions {
        if seen.insert(p.to_array().map(f32::to_bits)) {
            points.push(p);
        }
    }
    ColliderPiece::Convex { points }
}

/// An upright prism with an oval or cornered outline.
fn prism(sides: u16, radius: DVec2, low: f64, high: f64) -> ColliderPiece {
    let circle = shape::circle(sides);
    let points = circle[..sides as usize]
        .iter()
        .flat_map(|p| [low, high].map(|y| DVec3::new(p.x * radius.x, y, p.y * radius.y).as_vec3()))
        .collect();
    ColliderPiece::Convex { points }
}

fn pieces(spec: &BlockSpec) -> Vec<ColliderPiece> {
    let size = spec.size;
    let half = size.as_dvec3() * 0.5;
    let equal = |a: f32, b: f32| (a - b).abs() < 0.0005;
    let round = equal(size.x, size.z);
    match &spec.shape {
        BlockShape::Wedge => vec![hull(BlockShape::Wedge, size)],
        BlockShape::Sphere { sides } => {
            if round && equal(size.x, size.y) {
                vec![ColliderPiece::Ball { center: Vec3::ZERO, radius: size.x * 0.5 }]
            } else {
                vec![hull(BlockShape::Sphere { sides: (*sides).min(HULL_SIDES) }, size)]
            }
        }
        BlockShape::Cylinder { sides } => {
            if round && *sides > CORNERED {
                vec![ColliderPiece::Cylinder { center: Vec3::ZERO, half_height: size.y * 0.5, radius: size.x * 0.5 }]
            } else {
                vec![prism((*sides).min(2 * HULL_SIDES), DVec2::new(half.x, half.z), -half.y, half.y)]
            }
        }
        BlockShape::Capsule { sides } => {
            if round && size.y >= size.x {
                let radius = size.x * 0.5;
                vec![ColliderPiece::Capsule { center: Vec3::ZERO, half_height: size.y * 0.5 - radius, radius }]
            } else {
                vec![hull(BlockShape::Capsule { sides: (*sides).min(HULL_SIDES) }, size)]
            }
        }
        BlockShape::LinearStairs { .. } | BlockShape::CurvedStairs { .. } => {
            let flight = Flight::new(spec);
            (0..flight.len())
                .map(|i| {
                    let top = flight.top(i);
                    if flight.is_straight() {
                        // Back to the end of the stairs, so that no step ends under the next one.
                        let (a, b) = (flight.point(flight.len(), false, 0.0), flight.point(i, true, top));
                        return cuboid(a, b);
                    }
                    let points = [i, i + 1]
                        .into_iter()
                        .flat_map(|line| [false, true].map(|right| (line, right)))
                        .flat_map(|(line, right)| [0.0, top].map(|y| flight.point(line, right, y).as_vec3()))
                        .collect();
                    ColliderPiece::Convex { points }
                })
                .collect()
        }
        BlockShape::Archway { .. } => {
            let arch = Arch::new(spec);
            let h = arch.half;
            let mut out = vec![
                cuboid(-h, DVec3::new(-arch.reach, h.y, h.z)),
                cuboid(DVec3::new(arch.reach, -h.y, -h.z), h),
            ];
            // Beside the springing a segment can be too narrow to make a hull. The leg stands right there.
            let wide = |pair: &&[DVec2]| pair[1].x - pair[0].x > 0.001;
            out.extend(arch.curve.windows(2).filter(wide).map(|pair| {
                let points = [pair[0], pair[1], DVec2::new(pair[1].x, h.y), DVec2::new(pair[0].x, h.y)]
                    .into_iter()
                    .flat_map(|p| [-h.z, h.z].map(|z| p.extend(z).as_vec3()))
                    .collect();
                ColliderPiece::Convex { points }
            }));
            out
        }
        BlockShape::Pillar { sides, base, capital } => {
            let radius = half.x.min(half.z) * SHAFT as f64;
            let mut out = Vec::new();
            for (low, high) in [(0.0, *base as f64), (size.y as f64 - *capital as f64, size.y as f64)] {
                if high > low {
                    out.push(cuboid(DVec3::new(-half.x, low, -half.z), DVec3::new(half.x, high, half.z)));
                }
            }
            out.push(if *sides > CORNERED {
                ColliderPiece::Cylinder {
                    center: Vec3::Y * size.y * 0.5,
                    half_height: size.y * 0.5,
                    radius: radius as f32,
                }
            } else {
                prism(*sides, DVec2::splat(radius), 0.0, size.y as f64)
            });
            out
        }
        _ => {
            let carved = shape::carved(spec).expect("every other shape is carved");
            carved.boxes().into_iter().map(|(low, high)| cuboid(low, high)).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::tests::{Random, random_spec, spec};
    use glam::Vec4;

    fn count(shape: BlockShape, size: [f32; 3]) -> usize {
        spec(shape, size).collider().pieces.len()
    }

    #[test]
    fn colliders_use_the_pieces_of_the_table() {
        let one = |shape, size| spec(shape, size).collider().pieces.remove(0);
        assert!(matches!(one(BlockShape::Box, [2.0, 1.0, 1.0]), ColliderPiece::Box { .. }));
        assert!(matches!(one(BlockShape::Wedge, [2.0, 1.0, 1.0]), ColliderPiece::Convex { points } if points.len() == 6));
        assert!(matches!(one(BlockShape::Sphere { sides: 32 }, [2.0; 3]), ColliderPiece::Ball { radius: 1.0, .. }));
        assert!(matches!(one(BlockShape::Sphere { sides: 32 }, [2.0, 1.0, 1.0]), ColliderPiece::Convex { .. }));
        assert!(matches!(one(BlockShape::Cylinder { sides: 32 }, [2.0; 3]), ColliderPiece::Cylinder { .. }));
        assert!(matches!(one(BlockShape::Cylinder { sides: 6 }, [2.0; 3]), ColliderPiece::Convex { .. }));
        let capsule = one(BlockShape::Capsule { sides: 32 }, [1.0, 3.0, 1.0]);
        assert_eq!(capsule, ColliderPiece::Capsule { center: Vec3::ZERO, half_height: 1.0, radius: 0.5 });
        assert_eq!(count(BlockShape::LinearStairs { steps: 12 }, [2.0, 2.0, 3.0]), 12);
        let turn = |angle| BlockShape::CurvedStairs { steps: 12, angle, inner_radius: 1.0 };
        assert_eq!(count(turn(90.0), [2.0, 2.0, 0.0]), 12);
        assert_eq!(count(turn(-90.0), [2.0, 2.0, 0.0]), 12);
        let opening = |y| Vec4::new(0.0, y, 1.0, 2.0);
        assert_eq!(count(BlockShape::DoorwayWall { opening: opening(0.0) }, [3.0, 3.0, 0.2]), 3);
        assert_eq!(count(BlockShape::WindowWall { opening: opening(0.5) }, [3.0, 3.0, 0.2]), 4);
        assert_eq!(count(BlockShape::HollowRoom { thickness: 0.2, openings: vec![] }, [3.0; 3]), 6);
        assert_eq!(count(BlockShape::Corridor { thickness: 0.2 }, [3.0; 3]), 4);
        assert_eq!(count(BlockShape::Pillar { sides: 32, base: 0.2, capital: 0.2 }, [1.0, 3.0, 1.0]), 3);
    }

    #[test]
    fn colliders_fill_the_bounds_of_their_mesh() {
        let mut random = Random(13);
        for i in 0..260 {
            let spec = random_spec(i % 13, &mut random);
            let (low, high) = spec.mesh().bounds().unwrap();
            let (mut a, mut b) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
            let mut grow = |p: Vec3| (a, b) = (a.min(p), b.max(p));
            for piece in spec.collider().pieces {
                let (center, reach) = match piece {
                    ColliderPiece::Convex { points } => {
                        assert!(points.len() >= 5);
                        points.into_iter().for_each(&mut grow);
                        continue;
                    }
                    ColliderPiece::Box { center, half_extent, .. } => (center, half_extent),
                    ColliderPiece::Ball { center, radius } => (center, Vec3::splat(radius)),
                    ColliderPiece::Cylinder { center, half_height, radius } => {
                        (center, Vec3::new(radius, half_height, radius))
                    }
                    ColliderPiece::Capsule { center, half_height, radius } => {
                        (center, Vec3::new(radius, half_height + radius, radius))
                    }
                };
                assert!(reach.min_element() > 0.0, "{spec:?}");
                grow(center - reach);
                grow(center + reach);
            }
            // Round shapes have fewer corners in the collider than in the mesh, or none at all.
            let slack = if matches!(i % 13, 1..=3 | 12) { 0.3 } else { 1e-4 } * (high - low).max_element();
            assert!(a.abs_diff_eq(low, slack) && b.abs_diff_eq(high, slack), "{spec:?}: {a} {b}, not {low} {high}");
        }
    }
}
