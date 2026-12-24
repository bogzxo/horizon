//! Distance functions of the block shapes, for the GI cascades.
//!
//! Every shape is the union of convex pieces, each exact inside and outside, so the distance outside the
//! block is exact. The pieces overlap instead of meeting, so inside a block the value is a lower bound
//! that is never zero away from the surface. It is exact there too for a shape of one piece.
//!
//! Spheres, capsules, and cylinders with more than [`CORNERED`] sides are taken as perfectly round. Their
//! meshes lie inside that by up to `radius · (1 - cos(π / sides))` around and once more from pole to pole.
//!
//! Boxes, capsules and round cylinders give what parry's point projection gives, and a test holds them to
//! it. Parry has no ellipsoid and no oval cylinder, and its polyhedron is made of corners where a
//! [`DistancePiece::Convex`] is made of planes, so those are worked out here.

use glam::{DVec3, Quat, Vec3, Vec4};

use crate::collider::CORNERED;
use crate::shape::{self, Arch, Flight, SHAFT};
use crate::{BlockDistance, BlockShape, BlockSpec, DistancePiece};

pub(crate) fn distance(spec: &BlockSpec) -> BlockDistance {
    if shape::check(spec).is_err() {
        return BlockDistance::default();
    }
    BlockDistance { solid: solid(spec), holes: Vec::new() }
}

fn cuboid(low: DVec3, high: DVec3) -> DistancePiece {
    DistancePiece::Box {
        center: ((low + high) * 0.5).as_vec3(),
        rotation: Quat::IDENTITY,
        half_extent: ((high - low) * 0.5).as_vec3(),
    }
}

/// The plane with this normal through a point.
fn plane(normal: DVec3, point: DVec3) -> Vec4 {
    let normal = normal.normalize();
    normal.extend(normal.dot(point)).as_vec4()
}

fn box_planes(half: DVec3) -> Vec<Vec4> {
    DVec3::AXES.iter().flat_map(|axis| [plane(*axis, half), plane(-*axis, -half)]).collect()
}

fn prism(sides: u16, radius_x: f64, radius_z: f64, low: f64, high: f64) -> DistancePiece {
    let circle = shape::circle(sides);
    let at = |i: usize| DVec3::new(circle[i].x * radius_x, 0.0, circle[i].y * radius_z);
    let mut planes = vec![plane(DVec3::Y, DVec3::Y * high), plane(DVec3::NEG_Y, DVec3::Y * low)];
    planes.extend((0..sides as usize).map(|i| plane((at(i + 1) - at(i)).cross(DVec3::Y), at(i))));
    DistancePiece::Convex { planes }
}

fn solid(spec: &BlockSpec) -> Vec<DistancePiece> {
    let size = spec.size;
    let half = size.as_dvec3() * 0.5;
    match &spec.shape {
        BlockShape::Wedge => {
            // The slope takes the place of the top and of the face at +Z.
            let planes = vec![
                plane(DVec3::new(0.0, half.z, half.y), DVec3::ZERO),
                plane(DVec3::NEG_Y, -half),
                plane(DVec3::NEG_Z, -half),
                plane(DVec3::X, half),
                plane(DVec3::NEG_X, -half),
            ];
            vec![DistancePiece::Convex { planes }]
        }
        BlockShape::Sphere { .. } => vec![DistancePiece::Ellipsoid { center: Vec3::ZERO, radii: size * 0.5 }],
        BlockShape::Cylinder { sides } => vec![if *sides > CORNERED {
            DistancePiece::Cylinder {
                center: Vec3::ZERO,
                half_height: size.y * 0.5,
                radius_x: size.x * 0.5,
                radius_z: size.z * 0.5,
            }
        } else {
            prism(*sides, half.x, half.z, -half.y, half.y)
        }],
        BlockShape::Capsule { .. } => {
            let across = size.x.min(size.z);
            if size.x == size.z && size.y >= across {
                let radius = across * 0.5;
                return vec![DistancePiece::Capsule {
                    center: Vec3::ZERO,
                    half_height: size.y * 0.5 - radius,
                    radius,
                }];
            }
            let radii = Vec3::new(size.x, across.min(size.y), size.z) * 0.5;
            let half_height = size.y * 0.5 - radii.y;
            if half_height <= 0.0 {
                return vec![DistancePiece::Ellipsoid { center: Vec3::ZERO, radii }];
            }
            vec![
                DistancePiece::Cylinder { center: Vec3::ZERO, half_height, radius_x: radii.x, radius_z: radii.z },
                DistancePiece::Ellipsoid { center: Vec3::Y * half_height, radii },
                DistancePiece::Ellipsoid { center: Vec3::NEG_Y * half_height, radii },
            ]
        }
        BlockShape::LinearStairs { .. } => {
            let flight = Flight::new(spec);
            let boxed = |(from, to, low, high)| cuboid(flight.point(to, false, low), flight.point(from, true, high));
            flight.boxes().into_iter().map(boxed).collect()
        }
        BlockShape::CurvedStairs { .. } => curved_stairs(&Flight::new(spec)),
        BlockShape::Archway { .. } => {
            // A box without a convex hole is, for each side of the hole, the part of the box beyond it.
            let arch = Arch::new(spec);
            let beyond = |normal: DVec3, point: DVec3| {
                let mut planes = box_planes(half);
                planes.push(plane(normal, point));
                DistancePiece::Convex { planes }
            };
            let mut out: Vec<_> = arch
                .curve
                .windows(2)
                .map(|pair| {
                    let along = pair[1] - pair[0];
                    beyond(DVec3::new(along.y, -along.x, 0.0), pair[0].extend(0.0))
                })
                .collect();
            out.push(beyond(DVec3::X, DVec3::X * -arch.reach));
            out.push(beyond(DVec3::NEG_X, DVec3::X * arch.reach));
            out
        }
        BlockShape::Pillar { sides, base, capital } => {
            let radius = half.x.min(half.z) * SHAFT as f64;
            let mut out = Vec::new();
            for (low, high) in [(-half.y, *base as f64 - half.y), (half.y - *capital as f64, half.y)] {
                if high > low {
                    out.push(cuboid(DVec3::new(-half.x, low, -half.z), DVec3::new(half.x, high, half.z)));
                }
            }
            out.push(if *sides > CORNERED {
                DistancePiece::Cylinder {
                    center: Vec3::ZERO,
                    half_height: size.y * 0.5,
                    radius_x: radius as f32,
                    radius_z: radius as f32,
                }
            } else {
                prism(*sides, radius, radius, -half.y, half.y)
            });
            out
        }
        _ => {
            let carved = shape::carved(spec).expect("every other shape is carved");
            carved.boxes().into_iter().map(|(low, high)| cuboid(low, high)).collect()
        }
    }
}

/// Each segment, and over each line between two of them a piece that reaches into both.
fn curved_stairs(flight: &Flight) -> Vec<DistancePiece> {
    let count = flight.len();
    let at = |line: usize, right: bool| flight.point(line, right, 0.0);
    let chord = |right: bool| (at(1, right) - at(0, right)).length();
    let outer = chord(true) > chord(false);
    // Between the lines `from` and `to`, under the lower of their steps and over the higher underside.
    let ends = |from: usize, to: usize| {
        vec![
            plane(DVec3::Y, DVec3::Y * flight.top(from)),
            plane(DVec3::NEG_Y, DVec3::Y * flight.bottom(to - 1)),
            plane(-flight.forward(from), at(from, outer)),
            plane(flight.forward(to), at(to, outer)),
        ]
    };
    let wall = |i: usize, right: bool| {
        let along = at(i + 1, right) - at(i, right);
        plane(if right { along.cross(DVec3::Y) } else { DVec3::Y.cross(along) }, at(i, right))
    };
    let mut out = Vec::new();
    for i in 0..count {
        let mut planes = ends(i, i + 1);
        planes.extend([wall(i, false), wall(i, true)]);
        out.push(DistancePiece::Convex { planes });
        if i + 1 < count {
            let mut planes = ends(i, i + 2);
            planes.extend([wall(i, outer), wall(i + 1, outer)]);
            // The inner wall bends away from its tangent, so all beyond that is inside the block.
            planes.push(plane(at(i + 1, !outer) - at(i + 1, outer), at(i + 1, !outer)));
            out.push(DistancePiece::Convex { planes });
        }
    }
    out
}

pub(crate) fn evaluate(distance: &BlockDistance, point: Vec3) -> f32 {
    let point = point.as_dvec3();
    let nearest = |pieces: &[DistancePiece]| pieces.iter().map(|p| piece(p, point)).fold(f64::INFINITY, f64::min);
    nearest(&distance.solid).max(-nearest(&distance.holes)) as f32
}

fn piece(piece: &DistancePiece, p: DVec3) -> f64 {
    match piece {
        DistancePiece::Box { center, rotation, half_extent } => {
            let local = rotation.as_dquat().inverse() * (p - center.as_dvec3());
            let q = local.abs() - half_extent.as_dvec3();
            q.max(DVec3::ZERO).length() + q.max_element().min(0.0)
        }
        DistancePiece::Ellipsoid { center, radii } => {
            oval((p - center.as_dvec3()).to_array(), radii.as_dvec3().to_array())
        }
        DistancePiece::Cylinder { center, half_height, radius_x, radius_z } => {
            let q = p - center.as_dvec3();
            let around = oval([q.x, q.z], [*radius_x as f64, *radius_z as f64]);
            let above = q.y.abs() - *half_height as f64;
            around.max(0.0).hypot(above.max(0.0)) + around.max(above).min(0.0)
        }
        DistancePiece::Capsule { center, half_height, radius } => {
            let mut q = p - center.as_dvec3();
            q.y -= q.y.clamp(-*half_height as f64, *half_height as f64);
            q.length() - *radius as f64
        }
        DistancePiece::Convex { planes } => convex(planes, p),
    }
}

/// Exact distance to an ellipse or ellipsoid, after Eberly: the nearest point is
/// `rᵢ² pᵢ / (t + rᵢ²)` for the largest root `t` of a function that falls steadily.
fn oval<const N: usize>(p: [f64; N], r: [f64; N]) -> f64 {
    let smallest = r.iter().copied().fold(f64::INFINITY, f64::min);
    // Off the symmetry planes by less than anyone can see, which leaves no special cases.
    let p: [f64; N] = std::array::from_fn(|i| p[i].abs().max(r[i] * 1e-9));
    let start = (0..N).filter(|i| r[*i] == smallest).map(|i| p[i]).fold(0.0, f64::max);
    let mut t = smallest * (start - smallest);
    for _ in 0..80 {
        let (mut value, mut slope) = (-1.0, 0.0);
        for i in 0..N {
            let below = t + r[i] * r[i];
            let part = (r[i] * p[i] / below).powi(2);
            value += part;
            slope -= 2.0 * part / below;
        }
        // Newton's steps from the left never pass the root, because the function is convex.
        let step = value / slope;
        t -= step;
        if step.abs() <= 1e-14 * (smallest * smallest + t.abs()) {
            break;
        }
    }
    let away: f64 = (0..N).map(|i| (p[i] * t / (t + r[i] * r[i])).powi(2)).sum();
    away.sqrt().copysign(t)
}

/// Exact distance to the inside of the planes. Outside, the nearest point is found by adding the plane
/// that is violated most, one at a time, and keeping the at most three that hold it.
fn convex(planes: &[Vec4], p: DVec3) -> f64 {
    let read = |i: usize| (planes[i].truncate().as_dvec3(), planes[i].w as f64);
    let worst = |at: DVec3| {
        (0..planes.len())
            .map(|i| (i, read(i).0.dot(at) - read(i).1))
            .fold((0, f64::NEG_INFINITY), |a, b| if b.1 > a.1 { b } else { a })
    };
    let (mut next, mut over) = worst(p);
    if over <= 0.0 {
        return over;
    }
    let mut held: [usize; 4] = [0; 4];
    let mut count = 0;
    let mut nearest = p;
    for _ in 0..64 {
        held[count] = next;
        count += 1;
        let mut found = None;
        // Every group of up to three that contains the new plane.
        for mask in (1u32..1 << count).filter(|m| m >> (count - 1) & 1 == 1 && m.count_ones() <= 3) {
            let mut group = [0; 3];
            let mut n = 0;
            for (i, plane) in held[..count].iter().enumerate() {
                if mask >> i & 1 == 1 {
                    group[n] = *plane;
                    n += 1;
                }
            }
            let Some(at) = project(p, &group[..n], read) else { continue };
            let slack = 1e-9 * (1.0 + (at - p).length());
            if held[..count].iter().all(|i| read(*i).0.dot(at) - read(*i).1 <= slack) {
                found = Some((at, group, n));
                break;
            }
        }
        let Some((at, group, n)) = found else { break };
        nearest = at;
        held[..n].copy_from_slice(&group[..n]);
        count = n;
        (next, over) = worst(nearest);
        // The planes are stored in 32 bits, so three of them can disagree about a corner by this much.
        if over <= 1e-6 * (1.0 + nearest.abs().max_element()) {
            break;
        }
    }
    (nearest - p).length()
}

/// The nearest point to `p` on all of these planes, or `None` if one of them would have to pull.
fn project(p: DVec3, group: &[usize], read: impl Fn(usize) -> (DVec3, f64)) -> Option<DVec3> {
    let n = group.len();
    let mut rows = [[0.0; 4]; 3];
    for (i, a) in group.iter().enumerate() {
        let (normal, offset) = read(*a);
        for (j, b) in group.iter().enumerate() {
            rows[i][j] = normal.dot(read(*b).0);
        }
        rows[i][3] = normal.dot(p) - offset;
    }
    for i in 0..n {
        let pivot = (i..n).max_by(|a, b| rows[*a][i].abs().total_cmp(&rows[*b][i].abs()))?;
        rows.swap(i, pivot);
        if rows[i][i].abs() < 1e-10 {
            return None;
        }
        for j in (0..n).filter(|j| *j != i) {
            let by = rows[j][i] / rows[i][i];
            for k in 0..4 {
                rows[j][k] -= by * rows[i][k];
            }
        }
    }
    let mut at = p;
    for (i, plane) in group.iter().enumerate() {
        let push = rows[i][3] / rows[i][i];
        if push < -1e-12 {
            return None;
        }
        at -= read(*plane).0 * push;
    }
    Some(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::tests::{Random, random_spec, spec};
    use crate::{RoomOpening, RoomSide};
    use horizon_mesh3d::TriMesh;

    fn to_triangle(p: DVec3, [a, b, c]: [DVec3; 3]) -> f64 {
        let normal = (b - a).cross(c - a);
        let over = [(a, b), (b, c), (c, a)].iter().all(|(u, v)| (*v - *u).cross(p - *u).dot(normal) >= 0.0);
        if over {
            return (p - a).dot(normal.normalize()).abs();
        }
        let edge = |u: DVec3, v: DVec3| {
            let t = ((p - u).dot(v - u) / (v - u).length_squared()).clamp(0.0, 1.0);
            (p - u - (v - u) * t).length()
        };
        edge(a, b).min(edge(b, c)).min(edge(c, a))
    }

    /// The true distance: over every triangle, and negative where the mesh winds around the point.
    fn to_mesh(mesh: &TriMesh, p: DVec3) -> f64 {
        let (mut nearest, mut turn) = (f64::INFINITY, 0.0);
        for corners in &mesh.indices {
            let t = corners.map(|c| mesh.positions[c as usize].as_dvec3());
            nearest = nearest.min(to_triangle(p, t));
            let [a, b, c] = t.map(|v| v - p);
            let (x, y, z) = (a.length(), b.length(), c.length());
            turn += 2.0 * a.dot(b.cross(c)).atan2(x * y * z + a.dot(b) * z + b.dot(c) * x + c.dot(a) * y);
        }
        if turn > 2.0 * std::f64::consts::PI { -nearest } else { nearest }
    }

    /// Two of each of the 13 shapes, at the sizes of a level. Round ones have enough sides for their
    /// facets to stay within the centimetre.
    fn samples() -> Vec<BlockSpec> {
        let hole = |side, x, y, w, h| RoomOpening { side, opening: Vec4::new(x, y, w, h) };
        vec![
            spec(BlockShape::Box, [1.0, 1.0, 1.0]),
            spec(BlockShape::Box, [4.0, 0.3, 2.0]),
            spec(BlockShape::Sphere { sides: 48 }, [1.0, 1.0, 1.0]),
            spec(BlockShape::Sphere { sides: 48 }, [0.5, 1.5, 1.0]),
            spec(BlockShape::Cylinder { sides: 32 }, [1.0, 2.0, 0.6]),
            spec(BlockShape::Cylinder { sides: 6 }, [2.0, 1.0, 2.0]),
            spec(BlockShape::Capsule { sides: 32 }, [0.7, 1.8, 0.7]),
            spec(BlockShape::Capsule { sides: 32 }, [0.44, 0.7, 0.28]),
            spec(BlockShape::Wedge, [2.0, 1.0, 3.0]),
            spec(BlockShape::Wedge, [1.0, 3.0, 0.5]),
            spec(BlockShape::LinearStairs { steps: 12, open: false }, [2.0, 2.04, 3.6]),
            spec(BlockShape::LinearStairs { steps: 1, open: false }, [1.0, 0.17, 0.3]),
            spec(BlockShape::LinearStairs { steps: 12, open: true }, [2.0, 2.04, 3.6]),
            spec(BlockShape::CurvedStairs { steps: 12, angle: 120.0, inner_radius: 0.8, open: true }, [1.5, 2.04, 0.0]),
            spec(BlockShape::CurvedStairs { steps: 12, angle: 120.0, inner_radius: 0.8, open: false }, [1.5, 2.04, 0.0]),
            spec(BlockShape::CurvedStairs { steps: 3, angle: -300.0, inner_radius: 0.3, open: false }, [1.0, 0.9, 0.0]),
            spec(BlockShape::Archway { thickness: 0.4, sides: 16 }, [3.0, 3.0, 0.6]),
            spec(BlockShape::Archway { thickness: 0.3, sides: 9 }, [4.0, 1.5, 1.0]),
            spec(BlockShape::DoorwayWall { opening: Vec4::new(0.5, 0.0, 1.0, 2.1) }, [4.0, 3.0, 0.3]),
            spec(BlockShape::DoorwayWall { opening: Vec4::new(1.0, 0.0, 2.0, 3.0) }, [4.0, 3.0, 0.3]),
            spec(BlockShape::WindowWall { opening: Vec4::new(-0.5, 1.0, 1.5, 1.0) }, [4.0, 3.0, 0.3]),
            spec(BlockShape::WindowWall { opening: Vec4::new(0.0, 0.5, 1.0, 2.0) }, [2.0, 2.6, 0.2]),
            spec(BlockShape::HollowRoom { thickness: 0.3, openings: vec![] }, [3.0, 3.0, 4.0]),
            spec(
                BlockShape::HollowRoom {
                    thickness: 0.2,
                    openings: vec![
                        hole(RoomSide::Front, 0.0, 0.0, 1.0, 2.1),
                        hole(RoomSide::Front, 1.2, 1.0, 0.6, 0.6),
                        hole(RoomSide::Left, 0.5, 0.8, 1.0, 1.0),
                        hole(RoomSide::Ceiling, 0.0, 1.0, 1.0, 1.0),
                    ],
                },
                [4.0, 3.0, 4.0],
            ),
            spec(BlockShape::Corridor { thickness: 0.2 }, [2.0, 2.5, 4.0]),
            spec(BlockShape::Corridor { thickness: 0.5 }, [2.0, 2.5, 1.0]),
            spec(BlockShape::Pillar { sides: 32, base: 0.3, capital: 0.2 }, [1.0, 3.0, 1.0]),
            spec(BlockShape::Pillar { sides: 6, base: 0.0, capital: 0.2 }, [1.0, 2.0, 1.4]),
        ]
    }

    #[test]
    fn distance_agrees_with_mesh() {
        let mut random = Random(5);
        let samples = samples();
        let (mut points, mut deep) = (0, 0);
        let (mut worst, mut worst_deep) = (0.0f64, 0.0f64);
        let each = 10_000 / samples.len() + 1;
        for spec in &samples {
            let (mesh, distance) = (spec.mesh(), spec.distance());
            let (low, high) = mesh.bounds().unwrap();
            let mut counted = 0;
            while counted < each {
                let near_surface = random.unit() < 0.5;
                let p = if near_surface {
                    let i = (random.unit() * mesh.indices.len() as f32) as usize;
                    let [a, b, c] = mesh.indices[i].map(|c| mesh.positions[c as usize]);
                    let (mut u, mut v) = (random.unit(), random.unit());
                    if u + v > 1.0 {
                        (u, v) = (1.0 - u, 1.0 - v);
                    }
                    let normal = (b - a).cross(c - a).normalize();
                    a + (b - a) * u + (c - a) * v + normal * random.from(-0.02, 0.05)
                } else {
                    let margin = Vec3::splat(0.75);
                    let at = Vec3::new(random.unit(), random.unit(), random.unit());
                    low - margin + (high - low + margin * 2.0) * at
                };
                let (real, given) = (to_mesh(&mesh, p.as_dvec3()), distance.at(p) as f64);
                // Outside, and up to 2 cm under the surface, the two agree. Deeper inside a block of many
                // pieces the function may only be nearer to the surface than the truth, and never outside.
                if real < -0.02 {
                    deep += 1;
                    assert!(given < 0.0, "{spec:?} at {p}: {given} but really {real}");
                    assert!(given >= real - 0.01, "{spec:?} at {p}: {given} but really {real}");
                    worst_deep = worst_deep.max(given - real);
                    continue;
                }
                worst = worst.max((given - real).abs());
                assert!((given - real).abs() <= 0.01, "{spec:?} at {p}: {given} but really {real}");
                counted += 1;
            }
            points += counted;
        }
        assert!(points >= 10_000);
        println!("{points} points, at most {:.2} mm off", worst * 1000.0);
        println!("{deep} deeper points, at most {:.0} mm nearer to the surface", worst_deep * 1000.0);
    }

    #[test]
    fn inside_is_negative_everywhere_in_any_block() {
        // Where two pieces only met, the value inside would be zero.
        let mut random = Random(21);
        for i in 0..260 {
            let spec = random_spec(i % 13, &mut random);
            let (mesh, distance) = (spec.mesh(), spec.distance());
            let (low, high) = mesh.bounds().unwrap_or_else(|| panic!("{spec:?}: {:?}", shape::check(&spec)));
            let round = matches!(i % 13, 1..=3 | 12);
            for _ in 0..12 {
                let at = Vec3::new(random.unit(), random.unit(), random.unit());
                let p = low + (high - low) * at;
                let (real, given) = (to_mesh(&mesh, p.as_dvec3()), distance.at(p) as f64);
                let slack = 1e-4 + 1e-5 * (high - low).max_element() as f64;
                if real < -slack {
                    assert!(given < 0.0, "{spec:?} at {p}: {given} but really {real}");
                } else if real > slack && !round {
                    assert!((given - real).abs() < slack, "{spec:?} at {p}: {given} but really {real}");
                }
            }
        }
    }

    #[test]
    fn oval_and_convex_distances_are_exact() {
        assert!((oval([3.0, 0.0, 0.0], [1.0, 1.0, 1.0]) - 2.0).abs() < 1e-7);
        assert!((oval([0.0, 0.0, 0.0], [3.0, 1.0, 2.0]) + 1.0).abs() < 1e-7);
        assert!((oval([4.0, 0.0], [3.0, 1.0]) - 1.0).abs() < 1e-7);
        // Beside a corner, an edge and a face, and inside.
        let cube = box_planes(DVec3::ONE);
        assert!((convex(&cube, DVec3::splat(2.0)) - 3f64.sqrt()).abs() < 1e-6);
        assert!((convex(&cube, DVec3::new(2.0, 2.0, 0.3)) - 2f64.sqrt()).abs() < 1e-6);
        assert!((convex(&cube, DVec3::new(0.2, -3.0, 0.3)) - 2.0).abs() < 1e-6);
        assert!((convex(&cube, DVec3::new(0.2, 0.9, 0.3)) + 0.1).abs() < 1e-6);
    }

    #[test]
    fn boxes_capsules_and_round_cylinders_equal_parry() {
        use rapier3d::math::{Pose, Rotation, Vector};
        use rapier3d::parry::shape::{Capsule, Cuboid, Cylinder, Shape};

        let mut random = Random(17);
        for i in 0..3000 {
            let half = Vec3::new(random.from(0.05, 3.0), random.from(0.05, 3.0), random.from(0.05, 3.0));
            let center = Vec3::new(random.from(-2.0, 2.0), random.from(-2.0, 2.0), random.from(-2.0, 2.0));
            let turn = Quat::from_euler(glam::EulerRot::YXZ, random.from(-3.0, 3.0), random.from(-1.5, 1.5), 0.4);
            let (half_height, radius) = (half.y, half.x);
            let (piece, shape, rotation): (_, Box<dyn Shape>, _) = match i % 3 {
                0 => (
                    DistancePiece::Box { center, rotation: turn, half_extent: half },
                    Box::new(Cuboid::new(Vector::from_array(half.to_array()))),
                    turn,
                ),
                1 => (
                    DistancePiece::Capsule { center, half_height, radius },
                    Box::new(Capsule::new_y(half_height, radius)),
                    Quat::IDENTITY,
                ),
                _ => (
                    DistancePiece::Cylinder { center, half_height, radius_x: radius, radius_z: radius },
                    Box::new(Cylinder::new(half_height, radius)),
                    Quat::IDENTITY,
                ),
            };
            let pose = Pose::from_parts(
                Vector::from_array(center.to_array()),
                Rotation::from_array(rotation.to_array()),
            );
            let reach = half.max_element() * 2.0;
            let p = center + Vec3::from_array([0; 3].map(|_| random.from(-reach, reach)));
            let point = Vector::from_array(p.to_array());
            let found = shape.project_point(&pose, point, false);
            let theirs = (found.point - point).length() * if found.is_inside { -1.0 } else { 1.0 };
            let ours = BlockDistance { solid: vec![piece.clone()], holes: vec![] }.at(p);
            assert!((ours - theirs).abs() < 1e-5 * (1.0 + reach), "{piece:?} at {p}: {ours}, parry {theirs}");
        }
    }
}
