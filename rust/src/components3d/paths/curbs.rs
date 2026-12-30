//! Carry each road's side mesh through the junction only where that side meets another curb.
use glam::{Vec3, Vec3Swizzles};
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
    for shape in shapes {
        around(shape, &approaches, |road, run| plans[road].curbs.push(run));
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
    let signed: f32 = outline
        .iter()
        .zip(outline.iter().cycle().skip(1))
        .map(|(a, b)| a.xz().perp_dot(b.xz()))
        .sum();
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
                    bends: &shape.corner_ends,
                    winding: signed.signum(),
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
        let before = before.into_iter().flat_map(Approach::on_side);
        let mut after: Vec<_> = after.into_iter().flat_map(Approach::on_side).collect();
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
            corner_ends: vec![[outline[2], outline[4]]],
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
