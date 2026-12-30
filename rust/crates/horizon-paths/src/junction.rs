use std::ops::Range;

use glam::{Vec2, Vec3, Vec3Swizzles};
use horizon_mesh3d::{MaterialSlot, TriMesh};
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::single::SingleFloatOverlay;
use serde::{Deserialize, Serialize};

use crate::{PathError, RoadEdge, SKIRT_DEPTH};

#[derive(Clone, Debug, PartialEq)]
pub struct Mouth {
    pub road: usize,
    pub distance: f32,
    pub half_width: f32,
    pub tangent: Vec2,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Crossing {
    pub at: Vec2,
    pub mouths: [Mouth; 2],
}

impl Crossing {
    pub fn angle(&self) -> f32 {
        self.mouths[0]
            .tangent
            .dot(self.mouths[1].tangent)
            .abs()
            .min(1.0)
            .acos()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JunctionShape {
    /// Exterior followed by holes. All contours omit the duplicate closing point.
    pub contours: Vec<Vec<Vec3>>,
    /// Cross-sections where the ordinary road strips connect to this patch.
    pub openings: Vec<[Vec3; 2]>,
}

/// Detect road crossings and road endpoints that terminate within the width of another road.
pub fn crossings(roads: &[Vec<RoadEdge>]) -> Vec<Crossing> {
    let mut crossings = Vec::new();
    let bounds: Vec<_> = roads
        .iter()
        .map(|edges| {
            edges
                .iter()
                .flat_map(|edge| [edge.left.xz(), edge.right.xz()])
                .fold(
                    (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY)),
                    |(min, max), point| (min.min(point), max.max(point)),
                )
        })
        .collect();
    for (a, left) in roads.iter().enumerate() {
        for (b, right) in roads.iter().enumerate().skip(a + 1) {
            if left.len() < 2
                || right.len() < 2
                || !bounds[a].0.cmple(bounds[b].1).all()
                || !bounds[b].0.cmple(bounds[a].1).all()
            {
                continue;
            }
            let mut pair = Vec::new();
            for ab in left.windows(2) {
                let (p, u) = ray(ab);
                for cd in right.windows(2) {
                    let (q, v) = ray(cd);
                    let det = u.perp_dot(v);
                    if det.abs() <= 1e-6 {
                        continue;
                    }
                    let delta = q - p;
                    let t = delta.perp_dot(v) / det;
                    let s = delta.perp_dot(u) / det;
                    if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&s) {
                        add_crossing(
                            &mut pair,
                            Crossing {
                                at: p + t * u,
                                mouths: [mouth(a, ab, t), mouth(b, cd, s)],
                            },
                        );
                    }
                }
            }
            for (a, from, b, onto) in [(a, left, b, right), (b, right, a, left)] {
                for (segment, t) in [(&from[..2], 0.0), (&from[from.len() - 2..], 1.0)] {
                    let point = middle(segment[t as usize]).xz();
                    let nearest = onto
                        .windows(2)
                        .filter_map(|other| {
                            let (q, v) = ray(other);
                            let v2 = v.length_squared();
                            if v2 <= 1e-8 {
                                return None;
                            }
                            let s = ((point - q).dot(v) / v2).clamp(0.0, 1.0);
                            let at = q + s * v;
                            Some((point.distance_squared(at), at, mouth(b, other, s)))
                        })
                        .min_by(|left, right| left.0.total_cmp(&right.0));
                    if let Some((gap, at, other)) = nearest
                        && gap < other.half_width * other.half_width
                    {
                        add_crossing(
                            &mut pair,
                            Crossing {
                                at,
                                mouths: [mouth(a, segment, t), other],
                            },
                        );
                    }
                }
            }
            crossings.extend(pair);
        }
    }
    crossings
}

fn add_crossing(crossings: &mut Vec<Crossing>, crossing: Crossing) {
    if crossing
        .mouths
        .iter()
        .any(|mouth| mouth.tangent == Vec2::ZERO)
    {
        return;
    }
    let reach = crossing.mouths[0]
        .half_width
        .min(crossing.mouths[1].half_width)
        .max(0.05);
    if crossings
        .iter()
        .all(|old| old.at.distance_squared(crossing.at) > reach * reach)
    {
        crossings.push(crossing);
    }
}

fn middle(edge: RoadEdge) -> Vec3 {
    (edge.left + edge.right) * 0.5
}

fn ray(segment: &[RoadEdge]) -> (Vec2, Vec2) {
    let at = middle(segment[0]).xz();
    (at, middle(segment[1]).xz() - at)
}

fn mouth(road: usize, segment: &[RoadEdge], t: f32) -> Mouth {
    let [a, b] = [segment[0], segment[1]];
    let width = |edge: RoadEdge| (edge.right - edge.left).length() * 0.5;
    Mouth {
        road,
        distance: a.distance + (b.distance - a.distance) * t,
        half_width: width(a) + (width(b) - width(a)) * t,
        tangent: ray(segment).1.normalize_or_zero(),
    }
}

pub fn edge_at(edges: &[RoadEdge], distance: f32) -> RoadEdge {
    let next = edges
        .partition_point(|edge| edge.distance < distance)
        .clamp(1, edges.len() - 1);
    edges[next - 1].between(edges[next], distance)
}

/// Make the union of the two trimmed road surfaces and preserve their open cross-sections.
pub fn junction(
    crossing: &Crossing,
    roads: &[Vec<RoadEdge>],
    radius: f32,
) -> Option<([Range<f32>; 2], Vec<JunctionShape>)> {
    let angle = crossing.angle();
    if angle < 20.0_f32.to_radians() || !radius.is_finite() {
        return None;
    }
    let radius = radius.clamp(0.0, 10.0);
    let ranges = [0, 1].map(|index| {
        let own = &crossing.mouths[index];
        let other = &crossing.mouths[1 - index];
        let length = roads[own.road].last().unwrap().distance;
        let reach = (other.half_width / angle.sin() + radius + 0.05).min(32.0);
        (own.distance - reach).max(0.0)..(own.distance + reach).min(length)
    });
    let edges = [0, 1].map(|index| {
        let road = &roads[crossing.mouths[index].road];
        let range = &ranges[index];
        let intervals = road.partition_point(|edge| edge.distance <= range.start)
            ..road.partition_point(|edge| edge.distance < range.end);
        std::iter::once(edge_at(road, range.start))
            .chain(road[intervals].iter().copied())
            .chain(std::iter::once(edge_at(road, range.end)))
            .collect::<Vec<_>>()
    });
    let local = |at: Vec3| (at.xz() - crossing.at).to_array();
    let outline = edges.each_ref().map(|road| {
        road.iter()
            .map(|edge| local(edge.left))
            .chain(road.iter().rev().map(|edge| local(edge.right)))
            .collect::<Vec<_>>()
    });
    let union = outline[0].overlay(&outline[1], OverlayRule::Union, FillRule::EvenOdd);
    if union.len() != 1 {
        return None;
    }
    let mut openings = Vec::new();
    for (index, road) in edges.iter().enumerate() {
        let whole = &roads[crossing.mouths[index].road];
        let length = whole.last().unwrap().distance;
        for edge in [road.first().unwrap(), road.last().unwrap()] {
            if edge.distance > 0.0 && edge.distance < length {
                openings.push([edge.left, edge.right]);
            }
        }
    }
    let grade = |at: Vec2| {
        // Restore the exact seam vertices after the Boolean operation.
        if let Some(&point) = openings
            .iter()
            .flatten()
            .find(|point| point.xz().distance_squared(at) < 1e-6)
        {
            return point;
        }
        let height = edges
            .iter()
            .flat_map(|edges| edges.windows(2))
            .filter_map(|segment| {
                let (p, u) = ray(segment);
                let t = ((at - p).dot(u) / u.length_squared()).clamp(0.0, 1.0);
                let center = middle(segment[0]).lerp(middle(segment[1]), t);
                t.is_finite()
                    .then_some((center.xz().distance_squared(at), center.y))
            })
            .min_by(|left, right| left.0.total_cmp(&right.0))
            .map_or(0.0, |(_, height)| height);
        Vec3::new(at.x, height, at.y)
    };
    let shapes = union
        .into_iter()
        .map(|shape| {
            let contours = shape
                .into_iter()
                .map(|contour| {
                    let points: Vec<_> = contour
                        .into_iter()
                        .map(|p| Vec2::from_array(p) + crossing.at)
                        .collect();
                    fillet(&points, radius, &openings)
                        .into_iter()
                        .map(grade)
                        .collect()
                })
                .collect();
            JunctionShape {
                contours,
                openings: openings.clone(),
            }
        })
        .collect();
    Some((ranges, shapes))
}

fn fillet(points: &[Vec2], radius: f32, openings: &[[Vec3; 2]]) -> Vec<Vec2> {
    if radius <= 0.0 || points.len() < 3 {
        return points.to_vec();
    }
    let area: f32 = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(a, b)| a.perp_dot(*b))
        .sum();
    let mut result = Vec::new();
    for (index, &point) in points.iter().enumerate() {
        let into = point - points[(index + points.len() - 1) % points.len()];
        let out = points[(index + 1) % points.len()] - point;
        let mouth = openings
            .iter()
            .flatten()
            .any(|p| p.xz().distance_squared(point) < 1e-6);
        if into.perp_dot(out) * area >= -1e-6 || mouth {
            result.push(point);
            continue;
        }
        let reach = radius.min(0.45 * into.length().min(out.length()));
        let start = point - into.normalize() * reach;
        let end = point + out.normalize() * reach;
        for sample in 0..=4 {
            let t = sample as f32 / 4.0;
            result.push(start.lerp(point, t).lerp(point.lerp(end, t), t));
        }
    }
    result
}

impl JunctionShape {
    pub fn is_opening(&self, a: Vec3, b: Vec3) -> bool {
        self.openings.iter().any(|[left, right]| {
            let on = |point: Vec3| {
                let delta = (*right - *left).xz();
                let along = (point - *left).xz();
                let t = along.dot(delta) / delta.length_squared();
                (-0.001..=1.001).contains(&t) && (delta * t).distance_squared(along) < 1e-6
            };
            on(a) && on(b)
        })
    }
}

pub fn junction_mesh(shapes: &[JunctionShape], repeat: f32) -> Result<TriMesh, PathError> {
    if !(repeat > 0.0 && repeat.is_finite()) {
        return Err(PathError::InvalidSurfaceLength);
    }
    let mut mesh = TriMesh {
        slots: vec![MaterialSlot::opaque("Surface")],
        ..TriMesh::default()
    };
    let mut earcut = earcut::Earcut::new();
    for shape in shapes {
        let base = mesh.positions.len() as u32;
        let mut holes = Vec::new();
        let mut flat = Vec::new();
        for (index, contour) in shape.contours.iter().enumerate() {
            if index > 0 {
                holes.push(flat.len() as u32);
            }
            flat.extend(contour.iter().map(|point| point.xz().to_array()));
            mesh.positions.extend(contour);
            mesh.uvs
                .extend(contour.iter().map(|point| point.xz() / repeat));
            mesh.normals.resize(mesh.positions.len(), Vec3::Y);
        }
        let mut triangles = Vec::<u32>::new();
        earcut.earcut(flat, &holes, &mut triangles);
        for &[a, b, c] in triangles.as_chunks::<3>().0 {
            let [a, b, c] = [a + base, b + base, c + base];
            let p = |index: u32| mesh.positions[index as usize];
            let up = (p(b) - p(a)).cross(p(c) - p(a)).y;
            mesh.indices
                .push(if up < 0.0 { [a, c, b] } else { [a, b, c] });
        }
        for (number, contour) in shape.contours.iter().enumerate() {
            let area: f32 = contour
                .iter()
                .zip(contour.iter().cycle().skip(1))
                .map(|(a, b)| a.xz().perp_dot(b.xz()))
                .sum();
            for (&a, &b) in contour.iter().zip(contour.iter().cycle().skip(1)) {
                if shape.is_opening(a, b) {
                    continue;
                }
                let mut outward = Vec3::Y.cross(b - a).normalize_or_zero();
                if (area < 0.0) != (number > 0) {
                    outward = -outward;
                }
                let base = mesh.positions.len() as u32;
                let floor = Vec3::Y * SKIRT_DEPTH;
                mesh.positions.extend([a, b, a - floor, b - floor]);
                mesh.uvs
                    .extend([a, b, a, b].map(|point| point.xz() / repeat));
                mesh.normals.extend([outward; 4]);
                let [a, b, c, d] = [base, base + 1, base + 2, base + 3];
                mesh.indices.extend(if (area < 0.0) != (number > 0) {
                    [[a, c, b], [c, d, b]]
                } else {
                    [[a, b, c], [c, b, d]]
                });
            }
        }
    }
    mesh.triangle_slots.resize(mesh.indices.len(), 0);
    mesh.validate()?;
    Ok(mesh)
}

#[cfg(test)]
mod tests {
    use horizon_nature::Cut;

    use super::*;
    use crate::{SURFACE_RISE, road_edges};

    fn edges(from: Vec3, to: Vec3, half: f32) -> Vec<RoadEdge> {
        let along = (to - from).xz().normalize();
        road_edges(&[
            Cut {
                at: from,
                along,
                half,
                gone: 0.0,
            },
            Cut {
                at: to,
                along,
                half,
                gone: from.distance(to),
            },
        ])
        .unwrap()
    }

    #[test]
    fn a_t_junction_has_three_openings_and_a_single_patch() {
        let roads = [
            edges(-Vec3::X * 20.0, Vec3::X * 20.0, 3.0),
            edges(-Vec3::Z * 20.0, Vec3::new(0.0, 0.0, -1.5), 2.0),
        ];
        let found = crossings(&roads);
        assert_eq!(found.len(), 1);
        let (_, shapes) = junction(&found[0], &roads, 0.8).unwrap();
        assert_eq!(shapes.len(), 1);
        assert_eq!(shapes[0].openings.len(), 3);
        let mesh = junction_mesh(&shapes, 1.0).unwrap();
        mesh.validate().unwrap();
        for [a, b] in &shapes[0].openings {
            assert!(mesh.positions.contains(a) && mesh.positions.contains(b));
            assert_eq!(a.y, SURFACE_RISE);
            assert!(
                mesh.positions
                    .iter()
                    .filter(|p| p.xz().distance_squared(a.xz()) < 1e-8)
                    .all(|p| p.y == a.y)
            );
        }
    }

    #[test]
    fn a_shallow_crossing_keeps_its_two_strips() {
        let roads = [
            edges(-Vec3::X * 20.0, Vec3::X * 20.0, 3.0),
            edges(Vec3::new(-20.0, 0.0, -3.0), Vec3::new(20.0, 0.0, 3.0), 2.0),
        ];
        let found = crossings(&roads);
        assert!(found.iter().any(|crossing| crossing.at.length() < 1e-4));
        assert!(
            found
                .iter()
                .all(|crossing| junction(crossing, &roads, 0.8).is_none())
        );
    }
}
