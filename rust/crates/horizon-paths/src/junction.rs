use std::ops::Range;

use glam::{Vec2, Vec3, Vec3Swizzles};
use horizon_mesh3d::{MaterialSlot, TriMesh};
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::overlay::FloatOverlay;

mod round;
mod scan;
pub use scan::crossings;
use serde::{Deserialize, Serialize};

use crate::{PathError, RoadEdge, SKIRT_DEPTH};

#[derive(Clone, Debug, PartialEq)]
pub struct Mouth {
    pub road: usize,
    pub distance: f32,
    pub half_width: f32,
    pub tangent: Vec2,
    // Keep the position on the authored segment if grading changes its length.
    pub segment: usize,
    pub fraction: f32,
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
    /// Tangent points for each contour. A sharp corner has two equal points.
    #[serde(skip)]
    pub corners: Vec<Vec<[Vec3; 2]>>,
}

fn middle(edge: RoadEdge) -> Vec3 {
    (edge.left + edge.right) * 0.5
}

fn ray(segment: &[RoadEdge]) -> (Vec2, Vec2) {
    let at = middle(segment[0]).xz();
    (at, middle(segment[1]).xz() - at)
}

fn closed(edges: &[RoadEdge]) -> bool {
    edges.len() > 3 && middle(edges[0]).distance_squared(middle(edges[edges.len() - 1])) < 1e-6
}

pub fn edge_at(edges: &[RoadEdge], distance: f32) -> RoadEdge {
    let next = edges
        .partition_point(|edge| edge.distance < distance)
        .clamp(1, edges.len() - 1);
    edges[next - 1].between(edges[next], distance)
}

/// The combined mouths at a junction, indexed by road. A road may have two ranges if its seam
/// runs through the junction. The widest road provides the material and the corner radius.
#[derive(Clone, Debug)]
pub struct JunctionPlan {
    pub at: Vec2,
    pub winner: usize,
    pub radius: f32,
    pub ranges: Vec<(usize, Range<f32>)>,
    width: f32,
}

impl JunctionPlan {
    fn one(crossing: &Crossing, roads: &[Vec<RoadEdge>], radii: &[f32]) -> Option<Self> {
        let angle = crossing.angle();
        if angle < 20.0_f32.to_radians() {
            return None;
        }
        let [a, b] = &crossing.mouths;
        let wide = if a.half_width >= b.half_width { a } else { b };
        let radius = radii
            .get(wide.road)
            .copied()
            .filter(|radius| radius.is_finite())
            .unwrap_or(0.0)
            .clamp(0.0, 10.0);
        let mut ranges = Vec::with_capacity(4);
        for (own, other) in [(a, b), (b, a)] {
            let road = &roads[own.road];
            let length = road.last()?.distance;
            let crossing = (other.half_width + own.half_width * angle.cos()) / angle.sin();
            let tangent = radius / (angle * 0.5).tan();
            let reach = (crossing + tangent + 0.05).min(32.0);
            let (low, high) = (own.distance - reach, own.distance + reach);
            ranges.push((own.road, low.max(0.0)..high.min(length)));
            if closed(road) {
                if low < 0.0 {
                    ranges.push((own.road, (length + low).max(0.0)..length));
                }
                if high > length {
                    ranges.push((own.road, 0.0..(high - length).min(length)));
                }
            }
        }
        Some(Self {
            at: crossing.at,
            winner: wide.road,
            radius,
            ranges,
            width: wide.half_width,
        })
    }

    pub fn shapes(&self, roads: &[Vec<RoadEdge>]) -> Option<Vec<JunctionShape>> {
        let edges = self
            .ranges
            .iter()
            .map(|(index, range)| {
                let road = &roads[*index];
                let from = road.partition_point(|edge| edge.distance <= range.start);
                let to = road.partition_point(|edge| edge.distance < range.end);
                std::iter::once(edge_at(road, range.start))
                    .chain(road[from..to].iter().copied())
                    .chain(std::iter::once(edge_at(road, range.end)))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let local = |at: Vec3| (at.xz() - self.at).to_array();
        let outlines = edges
            .iter()
            .map(|road| {
                let mut outline = road
                    .iter()
                    .map(|edge| local(edge.left))
                    .chain(road.iter().rev().map(|edge| local(edge.right)))
                    .collect::<Vec<_>>();
                let signed = outline
                    .iter()
                    .zip(outline.iter().cycle().skip(1))
                    .map(|(&a, &b)| Vec2::from_array(a).perp_dot(Vec2::from_array(b)))
                    .sum::<f32>();
                if signed < 0.0 {
                    outline.reverse();
                }
                outline
            })
            .collect::<Vec<_>>();
        let union =
            FloatOverlay::with_subj(&outlines).overlay(OverlayRule::Subject, FillRule::NonZero);
        if union.is_empty() {
            return None;
        }
        // With a closed road the section at either end abuts the other piece of the junction.
        let mut openings = Vec::new();
        for ((index, _), part) in self.ranges.iter().zip(&edges) {
            let length = roads[*index].last()?.distance;
            for edge in [part.first()?, part.last()?] {
                if edge.distance > 0.0 && edge.distance < length {
                    openings.push([edge.left, edge.right]);
                }
            }
        }
        let mut heights = edges.iter().flatten().flat_map(|edge| [edge.left.y, edge.right.y]);
        let level = heights.next().filter(|level| heights.all(|height| height == *level));
        let grade = |at: Vec2| {
            // Restore the exact seam vertices after the Boolean operation.
            if let Some(&point) = openings
                .iter()
                .flatten()
                .find(|point| point.xz().distance_squared(at) < 1e-6)
            {
                return point;
            }
            if let Some(level) = level {
                return Vec3::new(at.x, level, at.y);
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
                let points = |contour: Vec<[f32; 2]>| contour.into_iter()
                    .map(|p| Vec2::from_array(p) + self.at).collect::<Vec<_>>();
                let mut shape = shape.into_iter().map(points).peekable();
                let winding = shape.peek().map_or(1.0, |outer| round::winding(outer));
                let (contours, corners) = shape.map(|points| {
                    let (points, ends) = round::fillet(&points, self.radius, &openings, winding);
                    (points.into_iter().map(grade).collect(), ends.into_iter().map(|ends| ends.map(grade)).collect())
                }).unzip();
                JunctionShape {
                    contours,
                    corners,
                    openings: openings.clone(),
                }
            })
            .collect();
        Some(shapes)
    }
}

/// Build one patch for each connected group of crossing mouths. Where ranges on the same road
/// overlap, the cut is made once and the two sets of outlines are added to the same polygon union.
pub fn junction_plans(
    crossings: &[Crossing],
    roads: &[Vec<RoadEdge>],
    radii: &[f32],
) -> Vec<JunctionPlan> {
    use std::collections::BTreeMap;

    let plans = crossings
        .iter()
        .filter_map(|crossing| JunctionPlan::one(crossing, roads, radii))
        .collect::<Vec<_>>();
    let mut groups: Vec<_> = (0..plans.len()).collect();
    let mut intervals = vec![Vec::new(); roads.len()];
    for (index, plan) in plans.iter().enumerate() {
        for (road, range) in &plan.ranges {
            intervals[*road].push((index, range));
        }
    }
    fn root(groups: &mut [usize], mut index: usize) -> usize {
        while groups[index] != index {
            groups[index] = groups[groups[index]];
            index = groups[index];
        }
        index
    }
    for row in &mut intervals {
        row.sort_unstable_by(|a, b| a.1.start.total_cmp(&b.1.start));
        let Some(&first) = row.first() else { continue };
        let (mut prior, mut end) = (first.0, first.1.end);
        for &(index, range) in &row[1..] {
            if range.start <= end + 1e-4 {
                let a = root(&mut groups, prior);
                let b = root(&mut groups, index);
                groups[b] = a;
                end = end.max(range.end);
            } else {
                prior = index;
                end = range.end;
            }
        }
    }
    let mut merged = BTreeMap::<usize, JunctionPlan>::new();
    for (index, plan) in plans.into_iter().enumerate() {
        merged
            .entry(root(&mut groups, index))
            .and_modify(|merged| {
                if plan.width > merged.width {
                    (merged.at, merged.winner, merged.radius, merged.width) =
                        (plan.at, plan.winner, plan.radius, plan.width);
                }
                merged.ranges.extend(plan.ranges.iter().cloned());
            })
            .or_insert(plan);
    }
    for plan in merged.values_mut() {
        plan.ranges
            .sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.start.total_cmp(&b.1.start)));
        let mut together: Vec<(usize, Range<f32>)> = Vec::new();
        for (road, range) in std::mem::take(&mut plan.ranges) {
            if let Some((last, current)) = together.last_mut()
                && *last == road
                && range.start <= current.end + 1e-4
            {
                current.end = current.end.max(range.end);
            } else if range.end > range.start + 1e-5 {
                together.push((road, range));
            }
        }
        plan.ranges = together;
    }
    merged.into_values().collect()
}

/// A single crossing, with the mouths in the same order as the roads in the crossing.
pub fn junction(
    crossing: &Crossing,
    roads: &[Vec<RoadEdge>],
    radius: f32,
) -> Option<([Range<f32>; 2], Vec<JunctionShape>)> {
    let plan = JunctionPlan::one(crossing, roads, &vec![radius; roads.len()])?;
    let [(_, a), (_, b)] = plan.ranges.as_slice() else {
        return None;
    };
    Some(([a.clone(), b.clone()], plan.shapes(roads)?))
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
        let shape = &shapes[0];
        let surface = mesh.positions.iter().zip(&mesh.normals)
            .filter_map(|(position, normal)| (*normal == Vec3::Y).then_some(position));
        for [left, right] in &shape.openings {
            assert!(mesh.indices.iter().any(|triangle| {
                let indexes = triangle.map(|index| index as usize);
                let points = indexes.map(|index| mesh.positions[index]);
                mesh.normals[indexes[0]] == Vec3::Y && points.contains(left) && points.contains(right)
            }), "the patch does not share the opening edge from {left:?} to {right:?}");
        }
        for corner in shape.openings.iter().flatten() {
            assert!((corner.y - SURFACE_RISE).abs() < 1e-6);
            for point in surface.clone().filter(|point| point.xz().distance_squared(corner.xz()) < 1e-8) {
                assert_eq!(point.y, corner.y, "surface step at {point:?}, opening corner {corner:?}");
            }
        }
        for triangle in &mesh.indices {
            let [a, b, c] = triangle.map(|index| index as usize);
            if mesh.normals[a] == Vec3::Y {
                continue;
            }
            for (from, to) in [(a, b), (b, c), (c, a)] {
                let (from, to) = (mesh.positions[from], mesh.positions[to]);
                if from.xz() != to.xz() {
                    assert!(!shape.is_opening(from, to), "skirt across an opening from {from:?} to {to:?}");
                }
            }
        }
    }

    #[test]
    fn a_sampled_45_degree_crossing_has_four_metre_corners() {
        let roads = [Vec2::X, Vec2::from_angle(45.0_f32.to_radians())].map(|along| {
            let cuts: Vec<_> = (-200..=200).map(|station| {
                let distance = station as f32 * 0.2;
                let at = along * distance;
                Cut { at: Vec3::new(at.x, 0.0, at.y), along, half: 2.0, gone: distance + 40.0 }
            }).collect();
            road_edges(&cuts).unwrap()
        });
        let crossing = crossings(&roads).into_iter().find(|crossing| crossing.at.length() < 0.001).unwrap();
        let (_, shapes) = junction(&crossing, &roads, 4.0).unwrap();
        let shape = &shapes[0];
        assert_eq!(shape.corners[0].len(), 4);
        let contour = &shape.contours[0];
        for [start, end] in &shape.corners[0] {
            let first = contour.iter().position(|point| point.distance(*start) < 0.002).unwrap();
            let last = contour.iter().position(|point| point.distance(*end) < 0.002).unwrap();
            let steps = (last + contour.len() - first) % contour.len();
            assert!(steps >= 4);
            let u = (contour[(first + steps / 2) % contour.len()] - *start).xz();
            let v = (*end - *start).xz();
            let radius = u.length() * v.length() * (u - v).length() / (2.0 * u.perp_dot(v).abs());
            assert!((radius - 4.0).abs() < 0.2, "the measured radius was {radius} m");
        }
        junction_mesh(&shapes, 1.0).unwrap().validate().unwrap();
    }

    #[test]
    fn three_roads_ending_together_have_one_patch() {
        let roads = [Vec3::X, Vec3::new(-0.5, 0.0, 0.866), Vec3::new(-0.5, 0.0, -0.866)]
            .map(|from| edges(from * 20.0, Vec3::ZERO, 2.0));
        let plans = junction_plans(&crossings(&roads), &roads, &[0.8; 3]);
        let [plan] = plans.as_slice() else { panic!("{plans:?}") };
        assert_eq!(plan.ranges.len(), 3);
        let shapes = plan.shapes(&roads).unwrap();
        assert_eq!(shapes.len(), 1);
        assert_eq!(shapes[0].openings.len(), 3);
        junction_mesh(&shapes, 1.0).unwrap().validate().unwrap();
    }

    #[test]
    fn a_triangle_has_a_rounded_island_with_two_or_four_metre_corners() {
        let p = [Vec3::ZERO, Vec3::X * 13.5, Vec3::new(6.75, 0.0, 11.691_343)];
        let roads: Vec<_> = (0..3)
            .map(|i| {
                let (a, b) = (p[i], p[(i + 1) % 3]);
                let along = (b - a).normalize();
                edges(a - along * 16.0, b + along * 16.0, 2.0)
            })
            .collect();
        for radius in [2.0, 4.0] {
            let plans = junction_plans(&crossings(&roads), &roads, &[radius; 3]);
            let [plan] = plans.as_slice() else {
                panic!("{plans:?}")
            };
            let shapes = plan.shapes(&roads).unwrap();
            assert_eq!(shapes[0].contours.len(), 2);
            assert_eq!(shapes[0].corners[1].len(), 3);
            assert!(
                shapes[0].corners[1]
                    .iter()
                    .all(|[a, b]| a.distance(*b) > 1.0)
            );
            junction_mesh(&shapes, 1.0).unwrap().validate().unwrap();
        }
    }

    #[test]
    fn an_end_to_end_continuation_matches_neither_junction_nor_shallow_crossing() {
        let roads = [edges(-Vec3::X * 20.0, Vec3::ZERO, 2.0), edges(Vec3::ZERO, Vec3::X * 20.0, 2.0)];
        assert!(crossings(&roads).is_empty());
    }

    #[test]
    fn a_junction_at_a_closed_seam_cuts_the_road_on_both_sides() {
        let path = horizon_nature::Path3D {
            points: vec![Vec3::ZERO, Vec3::X * 20.0, Vec3::new(20.0, 0.0, 20.0), Vec3::Z * 20.0],
            closed: true,
            corners: horizon_nature::PathCorners3D::Sharp,
            ..Default::default()
        };
        let ring = horizon_nature::Line::of(&path, glam::Affine3::IDENTITY).unwrap();
        let roads = [road_edges(ring.cuts()).unwrap(), edges(-Vec3::Z * 20.0, Vec3::ZERO, 2.0)];
        let plans = junction_plans(&crossings(&roads), &roads, &[0.8; 2]);
        let [plan] = plans.as_slice() else { panic!("{plans:?}") };
        let length = roads[0].last().unwrap().distance;
        assert!(plan.ranges.iter().any(|(road, range)| *road == 0 && range.start == 0.0 && range.end > 1.0));
        assert!(plan.ranges.iter().any(|(road, range)| *road == 0 && range.end == length && range.start < length - 1.0));
    }

    #[test]
    fn forty_kilometre_roads_find_four_hundred_crossings() {
        let mut roads = Vec::new();
        for along in [Vec2::X, Vec2::Y] {
            for offset in 1..=20 {
                let from = (Vec2::ONE - along) * (offset as f32 * 45.0);
                let cuts = (0..=500).map(|station| {
                    let gone = station as f32 * 2.0;
                    let at = from + along * gone;
                    Cut { at: Vec3::new(at.x, 0.0, -at.y), along: Vec2::new(along.x, -along.y), half: 2.0, gone }
                }).collect::<Vec<_>>();
                roads.push(road_edges(&cuts).unwrap());
            }
        }
        let began = std::time::Instant::now();
        let found = crossings(&roads);
        eprintln!("40 roads and {} crossings in {:.2} ms", found.len(), began.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(found.len(), 400);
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
