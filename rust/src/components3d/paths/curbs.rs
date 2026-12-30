//! Carry each road's side mesh through the junction only where that side meets another curb.
use glam::{Vec2, Vec3, Vec3Swizzles};
use horizon_paths::{JunctionPlan, JunctionShape, RoadEdge, edge_at};

use super::{PathMesh3D, RoadBuild};

const JOIN: f32 = 0.002;

pub(super) struct Run {
    pub side: f32,
    pub mesh: PathMesh3D,
    pub points: Vec<Vec3>,
}

#[derive(Clone, Copy)]
struct Approach<'a> {
    road: usize,
    side: f32,
    point: Vec3,
    outward: Vec3,
    meshes: &'a [&'a PathMesh3D],
}

impl<'a> Approach<'a> {
    fn on_side(self) -> impl Iterator<Item = (Self, &'a PathMesh3D)> {
        self.meshes
            .iter()
            .copied()
            .filter(move |mesh| mesh.sides().contains(&self.side))
            .map(move |mesh| (self, mesh))
    }
}

pub(super) fn route(
    junction: &JunctionPlan,
    edges: &[Vec<RoadEdge>],
    shapes: &[JunctionShape],
    meshes: &[Vec<&PathMesh3D>],
    plans: &mut [RoadBuild],
) {
    let mut approaches = Vec::new();
    for (road, range) in &junction.ranges {
        if meshes[*road].is_empty() {
            continue;
        }
        let length = edges[*road].last().unwrap().distance;
        for station in [range.start, range.end]
            .into_iter()
            .filter(|&at| at > 0.0 && at < length)
        {
            let end = edge_at(&edges[*road], station);
            let across = (end.right - end.left).normalize_or_zero();
            for (side, point) in [(-1.0, end.left), (1.0, end.right)] {
                approaches.push(Approach {
                    road: *road,
                    side,
                    point,
                    outward: across * side,
                    meshes: &meshes[*road],
                });
            }
        }
    }
    let mut add = |road: usize, run| plans[road].curbs.push(run);
    let mut borders = None;
    for shape in shapes {
        around(shape, &approaches, &mut add);
        if shape.contours.len() > 1 {
            let borders = borders.get_or_insert_with(|| island_borders(junction, edges));
            let sign = winding(&shape.contours[0]);
            for (outline, ends) in shape.contours.iter().zip(&shape.corners).skip(1) {
                island(outline, ends, sign, borders, meshes, &mut add);
            }
        }
    }
}

fn winding(outline: &[Vec3]) -> f32 {
    outline
        .iter()
        .zip(outline.iter().cycle().skip(1))
        .map(|(a, b)| a.xz().perp_dot(b.xz()))
        .sum::<f32>()
        .signum()
}

struct Border {
    road: usize,
    side: f32,
    from: Vec2,
    to: Vec2,
}

impl Border {
    fn distance(&self, point: Vec2) -> f32 {
        let direction = self.to - self.from;
        let t = ((point - self.from).dot(direction) / direction.length_squared().max(1e-8))
            .clamp(0.0, 1.0);
        point.distance_squared(self.from + direction * t)
    }
}

fn island_borders(junction: &JunctionPlan, roads: &[Vec<RoadEdge>]) -> Vec<Border> {
    let mut borders = Vec::new();
    for (road, range) in &junction.ranges {
        let edges = &roads[*road];
        let from = edges.partition_point(|edge| edge.distance <= range.start);
        let to = edges.partition_point(|edge| edge.distance < range.end);
        let sections = std::iter::once(edge_at(edges, range.start))
            .chain(edges[from..to].iter().copied())
            .chain(std::iter::once(edge_at(edges, range.end)));
        for (a, b) in sections.clone().zip(sections.skip(1)) {
            borders.push(Border {
                road: *road,
                side: -1.0,
                from: a.left.xz(),
                to: b.left.xz(),
            });
            borders.push(Border {
                road: *road,
                side: 1.0,
                from: a.right.xz(),
                to: b.right.xz(),
            });
        }
    }
    borders
}

fn island(
    outline: &[Vec3],
    ends: &[[Vec3; 2]],
    winding: f32,
    borders: &[Border],
    meshes: &[Vec<&PathMesh3D>],
    add: &mut impl FnMut(usize, Run),
) {
    let len = outline.len();
    let index = |point: Vec3| {
        outline
            .iter()
            .position(|at| at.distance_squared(point) < JOIN * JOIN)
    };
    let mut arcs: Vec<_> = ends
        .iter()
        .filter_map(|&[a, b]| Some((index(a)?, index(b)?)))
        .collect();
    arcs.sort_unstable();
    // A smooth island may have no marked corners. Its boundary still belongs to road sides.
    if arcs.is_empty() {
        arcs.extend((0..len).map(|index| (index, index)));
    }
    let arc_length = |from, to| (to + len - from) % len;
    let normal = |index| {
        let back = outline[(index + len - 1) % len];
        let next = outline[(index + 1) % len];
        Vec3::Y.cross(next - back).normalize_or_zero() * winding
    };
    let approach = |border: &Border, index: usize| Approach {
        road: border.road,
        side: border.side,
        point: outline[index],
        outward: normal(index),
        meshes: &meshes[border.road],
    };
    let mut sides = Vec::new();
    for (&(_, from), &(to, _)) in arcs.iter().zip(arcs.iter().cycle().skip(1)) {
        let steps = arc_length(from, to);
        // Use the middle of the longest edge between tangencies, clear of nearby intersecting strips.
        let edge = (0..steps.max(1))
            .map(|i| [outline[(from + i) % len], outline[(from + i + 1) % len]])
            .max_by(|[a, b], [c, d]| a.distance_squared(*b).total_cmp(&c.distance_squared(*d)))
            .unwrap();
        let point = ((edge[0] + edge[1]) * 0.5).xz();
        let Some(border) = borders
            .iter()
            .min_by(|a, b| a.distance(point).total_cmp(&b.distance(point)))
        else {
            return;
        };
        sides.push((from, to, border));
    }
    let Some(&(first, _, border)) = sides.first() else {
        return;
    };
    let first_approach = approach(border, first);
    let common: Vec<_> = first_approach
        .on_side()
        .filter(|(_, mesh)| {
            sides.iter().all(|&(from, _, border)| {
                approach(border, from)
                    .on_side()
                    .any(|(_, other)| same_mesh(mesh, other))
            })
        })
        .collect();
    // Keep a uniform curb in one closed span so bending shares the frame at the closing seam.
    for (owner, mesh) in &common {
        let points: Vec<_> = (0..=len + 2)
            .map(|i| outline[(i + len - 1) % len])
            .collect();
        Corner {
            outline: &points,
            bends: &[],
            winding,
        }
        .add(add, *owner, mesh, 1, len + 1, None);
    }
    let without_common =
        |mesh: &PathMesh3D| !common.iter().any(|(_, other)| same_mesh(mesh, other));
    for (i, &(from, to, side)) in sides.iter().enumerate() {
        let count = arc_length(from, to);
        let station = |i| outline[(i + from + len - 1) % len];
        let points: Vec<_> = (0..=count + 2).map(station).collect();
        let section = Corner {
            outline: &points,
            bends: &[],
            winding,
        };
        let owner = approach(side, from);
        for (_, mesh) in owner.on_side().filter(|(_, mesh)| without_common(mesh)) {
            section.add(add, owner, mesh, 1, count + 1, None);
        }
        let (next_from, _, next_side) = sides[(i + 1) % sides.len()];
        let arc_points: Vec<_> = (0..=arc_length(to, next_from))
            .map(|j| outline[(to + j) % len])
            .collect();
        let next = approach(next_side, next_from);
        let owner = approach(side, to);
        let before: Vec<_> = owner
            .on_side()
            .filter(|(_, mesh)| without_common(mesh))
            .collect();
        let after: Vec<_> = next
            .on_side()
            .filter(|(_, mesh)| without_common(mesh))
            .collect();
        let corner = Corner {
            outline: &arc_points,
            bends: &[],
            winding,
        };
        // The straight sections already reach the tangencies, so an unpaired curb stops there.
        corner.join(before, after, add);
    }
}

fn around(shape: &JunctionShape, approaches: &[Approach<'_>], mut add: impl FnMut(usize, Run)) {
    let Some(outline) = shape.contours.first() else {
        return;
    };
    let count = outline.len();
    let Some(first) = (0..count).find(|&i| shape.is_opening(outline[i], outline[(i + 1) % count]))
    else {
        return;
    };
    let sign = winding(outline);
    let at = |i: usize| outline[(first + i) % count];
    let approach = |point: Vec3| {
        approaches
            .iter()
            .copied()
            .find(|end| end.point.distance_squared(point) < JOIN * JOIN)
    };
    let mut start = 1;
    for step in 1..=count {
        if !shape.is_opening(at(step), at(step + 1)) {
            continue;
        }
        if step > start {
            let (before, after) = (approach(at(start)), approach(at(step)));
            if before.is_some() || after.is_some() {
                let outline: Vec<_> = (start..=step).map(at).collect();
                let corner = Corner {
                    outline: &outline,
                    bends: shape.corners.first().map_or(&[], Vec::as_slice),
                    winding: sign,
                };
                corner.route(before, after, &mut add);
            }
        }
        start = step + 1;
    }
}

struct Corner<'a> {
    outline: &'a [Vec3],
    bends: &'a [[Vec3; 2]],
    winding: f32,
}

impl Corner<'_> {
    fn route(
        &self,
        before: Option<Approach<'_>>,
        after: Option<Approach<'_>>,
        add: &mut impl FnMut(usize, Run),
    ) {
        self.join(
            before.into_iter().flat_map(Approach::on_side),
            after.into_iter().flat_map(Approach::on_side).collect(),
            add,
        );
    }

    fn join<'a>(
        &self,
        before: impl IntoIterator<Item = (Approach<'a>, &'a PathMesh3D)>,
        mut after: Vec<(Approach<'a>, &'a PathMesh3D)>,
        add: &mut impl FnMut(usize, Run),
    ) {
        for (end, mesh) in before {
            if let Some(index) = after.iter().position(|(_, next)| same_mesh(mesh, next)) {
                let (other, _) = after.remove(index);
                self.add(add, end, mesh, 0, self.outline.len() - 1, Some(other));
            } else if let Some(index) = after.iter().position(|(_, next)| next.fit == mesh.fit) {
                // Different models meet at a shared station. Each keeps its materials and collider.
                let (other, next) = after.remove(index);
                let middle = self.outline.len() / 2;
                self.add(add, end, mesh, 0, middle, None);
                self.add(add, other, next, middle, self.outline.len() - 1, None);
            } else {
                self.add(add, end, mesh, 0, self.tangent(true), None);
            }
        }
        for (end, mesh) in after {
            self.add(
                add,
                end,
                mesh,
                self.tangent(false),
                self.outline.len() - 1,
                None,
            );
        }
    }

    fn tangent(&self, before: bool) -> usize {
        let last = self.outline.len() - 1;
        if before {
            (0..=last)
                .find(|&index| self.is_tangent(index, 0))
                .unwrap_or(0)
        } else {
            (0..=last)
                .rev()
                .find(|&index| self.is_tangent(index, 1))
                .unwrap_or(last)
        }
    }

    fn is_tangent(&self, index: usize, end: usize) -> bool {
        let at = self.outline[index];
        self.bends
            .iter()
            .any(|ends| ends[end].distance_squared(at) < JOIN * JOIN)
    }

    fn add(
        &self,
        add: &mut impl FnMut(usize, Run),
        owner: Approach<'_>,
        mesh: &PathMesh3D,
        first: usize,
        last: usize,
        other: Option<Approach<'_>>,
    ) {
        if last <= first {
            return;
        }
        let endpoint = |point: Vec3| {
            [Some(owner), other]
                .into_iter()
                .flatten()
                .find(|approach| approach.point.distance_squared(point) < JOIN * JOIN)
                .map(|approach| approach.outward)
        };
        let mut points: Vec<_> = (first..=last)
            .map(|i| {
                let at = self.outline[i];
                let before = self.outline[i.saturating_sub(1)];
                let after = self.outline[(i + 1).min(self.outline.len() - 1)];
                let outward = endpoint(at).unwrap_or_else(|| {
                    Vec3::Y.cross(after - before).normalize_or_zero() * self.winding
                });
                at + outward * mesh.edge_distance + Vec3::Y * mesh.ground_offset
            })
            .collect();
        // Both sides show the outward face of the model, including when the road runs backwards.
        if (self.winding > 0.0) != (owner.side < 0.0) {
            points.reverse();
        }
        add(
            owner.road,
            Run {
                side: owner.side,
                mesh: mesh.clone(),
                points,
            },
        );
    }
}

fn same_mesh(a: &PathMesh3D, b: &PathMesh3D) -> bool {
    a.model == b.model
        && a.fit == b.fit
        && a.spacing == b.spacing
        && a.edge_distance == b.edge_distance
        && a.ground_offset == b.ground_offset
        && a.follow_slope == b.follow_slope
        && a.collision == b.collision
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components3d::{AssetPath, PathSide3D};

    #[test]
    fn each_curb_corner_joins_only_the_sides_that_have_curbs() {
        let at = |x, z| Vec3::new(x, 0.0, z);
        let outline = vec![
            at(-5.0, -1.0),
            at(-5.0, 1.0),
            at(-2.0, 1.0),
            at(0.0, 2.0),
            at(1.0, 4.0),
            at(1.0, 7.0),
            at(-1.0, 7.0),
            at(-2.0, 5.0),
            at(-6.0, 2.0),
        ];
        let shape = JunctionShape {
            openings: vec![[outline[0], outline[1]], [outline[5], outline[6]]],
            corners: vec![vec![[outline[2], outline[4]]]],
            contours: vec![outline.clone()],
        };
        let curb = PathMesh3D {
            model: AssetPath::new("curb.obj"),
            side: PathSide3D::Left,
            edge_distance: 0.0,
            ..Default::default()
        };
        let curb_other = PathMesh3D {
            side: PathSide3D::Right,
            ..curb.clone()
        };
        let before = Approach {
            road: 0,
            side: -1.0,
            point: outline[1],
            outward: Vec3::Z,
            meshes: &[&curb],
        };
        let after = Approach {
            road: 1,
            side: 1.0,
            point: outline[5],
            outward: Vec3::X,
            meshes: &[&curb_other],
        };
        let wrong_side = Approach {
            side: -1.0,
            ..after
        };
        let capture = |ends: &[Approach<'_>]| {
            let mut made = Vec::new();
            around(&shape, ends, |road, run| made.push((road, run.points)));
            made
        };
        let joined = capture(&[before, after]);
        assert_eq!(joined.len(), 1);
        let points = &joined[0].1;
        assert_eq!(points.len(), 5);
        assert!(points.contains(&outline[1]) && points.contains(&outline[5]));
        assert!(points.contains(&outline[3]));
        for curb_missing in [[before, wrong_side].as_slice(), [before].as_slice()] {
            let stopped = capture(curb_missing);
            assert_eq!(stopped.len(), 1);
            assert_eq!(stopped[0].0, 0);
            assert!(stopped[0].1.contains(&outline[2]));
            assert!(!stopped[0].1.contains(&outline[3]));
        }
        let end_only = capture(&[after]);
        assert_eq!(end_only.len(), 1);
        assert_eq!(end_only[0].0, 1);
        assert!(end_only[0].1.contains(&outline[4]));
        assert!(!end_only[0].1.contains(&outline[3]));
        assert!(capture(&[]).is_empty());
    }
}
