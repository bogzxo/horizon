use glam::{Vec2, Vec3, Vec3Swizzles};
use horizon_mesh3d::{MaterialSlot, TriMesh};
use horizon_nature::Cut;
use serde::{Deserialize, Serialize};

use crate::{PathError, TRIANGLE_LIMIT};

pub const SURFACE_RISE: f32 = 0.03;
pub const SKIRT_DEPTH: f32 = 0.30;

/// The upper left and right edges of the road at one station.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoadEdge {
    pub left: Vec3,
    pub right: Vec3,
    pub normal: Vec3,
    pub distance: f32,
}

impl RoadEdge {
    /// Cut the road at a section boundary while preserving its surface position and UV.
    pub fn between(self, next: Self, distance: f32) -> Self {
        let part = (distance - self.distance) / (next.distance - self.distance);
        Self {
            left: self.left.lerp(next.left, part),
            right: self.right.lerp(next.right, part),
            normal: self.normal.lerp(next.normal, part).normalize_or_zero(),
            distance,
        }
    }
}

/// Find the edges of the whole road before cutting it into sections.
pub fn road_edges(cuts: &[Cut]) -> Result<Vec<RoadEdge>, PathError> {
    let last = cuts
        .len()
        .checked_sub(1)
        .filter(|last| *last > 0)
        .ok_or(PathError::InvalidPath)?;
    let closed = last > 2 && cuts[0].at.distance_squared(cuts[last].at) <= 1e-10;
    let mut distance = 0.0;
    let mut edges = Vec::with_capacity(cuts.len());
    for (index, cut) in cuts.iter().enumerate() {
        let before = if closed && index == 0 {
            last - 1
        } else {
            index.saturating_sub(1)
        };
        let after = if closed && index == last {
            1
        } else {
            (index + 1).min(last)
        };
        let into = cut.at - cuts[before].at;
        let out = cuts[after].at - cut.at;
        let along = cut.along.try_normalize().ok_or(PathError::InvalidPath)?;
        let segment = out
            .xz()
            .try_normalize()
            .or_else(|| into.xz().try_normalize())
            .ok_or(PathError::InvalidPath)?;
        let right = Vec3::new(-along.y, 0.0, along.x);
        let tangent = (into + out).try_normalize().ok_or(PathError::InvalidPath)?;
        let normal = right
            .cross(tangent)
            .try_normalize()
            .ok_or(PathError::InvalidPath)?;
        let offset = right * (cut.half / along.dot(segment).abs().max(0.5));
        let center = cut.at + Vec3::Y * SURFACE_RISE;
        distance += cut.at.distance(cuts[index.saturating_sub(1)].at);
        if !distance.is_finite() || !offset.is_finite() || cut.half <= 0.0 {
            return Err(PathError::InvalidPath);
        }
        edges.push(RoadEdge {
            left: center - offset,
            right: center + offset,
            normal,
            distance,
        });
    }
    Ok(edges)
}

/// Make a strip with downward skirts on both sides. UV U spans the width, and UV V
/// measures distance along the road in units of `surface_length`.
pub fn road_strip(edges: &[RoadEdge], surface_length: f32) -> Result<TriMesh, PathError> {
    if !surface_length.is_finite() || surface_length <= 0.0 {
        return Err(PathError::InvalidSurfaceLength);
    }
    if edges.len() < 2
        || edges.iter().any(|edge| {
            !edge.left.is_finite()
                || !edge.right.is_finite()
                || !edge.normal.is_finite()
                || !(edge.distance / surface_length).is_finite()
        })
        || edges
            .windows(2)
            .any(|pair| pair[0].distance >= pair[1].distance)
    {
        return Err(PathError::InvalidPath);
    }
    let triangles = (edges.len() - 1).saturating_mul(6);
    if triangles > TRIANGLE_LIMIT {
        return Err(PathError::TriangleLimit);
    }
    let mut mesh = TriMesh {
        indices: Vec::with_capacity(triangles),
        triangle_slots: vec![0; triangles],
        slots: vec![MaterialSlot::opaque("Surface")],
        ..TriMesh::default()
    };
    let drop = Vec3::Y * SKIRT_DEPTH;
    for edge in edges {
        let RoadEdge {
            left,
            right,
            normal,
            distance,
        } = *edge;
        let outward = (right - left).with_y(0.0).normalize_or_zero();
        let v = distance / surface_length;
        mesh.positions
            .extend([left, right, left, left - drop, right, right - drop]);
        mesh.normals
            .extend([normal, normal, -outward, -outward, outward, outward]);
        mesh.uvs.extend([
            Vec2::new(0.0, v),
            Vec2::new(1.0, v),
            Vec2::new(0.0, v),
            Vec2::new(0.0, v),
            Vec2::new(1.0, v),
            Vec2::new(1.0, v),
        ]);
    }
    for index in 0..(edges.len() - 1) as u32 {
        let at = index * 6;
        let next = at + 6;
        mesh.indices.extend([
            [at, at + 1, next],
            [at + 1, next + 1, next],
            [at + 2, next + 2, at + 3],
            [at + 3, next + 2, next + 3],
            [at + 4, at + 5, next + 4],
            [at + 5, next + 5, next + 4],
        ]);
    }
    Ok(mesh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_has_a_raised_surface_and_downward_skirts() {
        let cuts = [
            Cut {
                at: Vec3::ZERO,
                along: Vec2::X,
                half: 1.0,
                gone: 0.0,
            },
            Cut {
                at: Vec3::X * 8.0,
                along: Vec2::X,
                half: 2.0,
                gone: 8.0,
            },
        ];
        let edges = road_edges(&cuts).unwrap();
        let middle = edges[0].between(edges[1], 4.0);
        let a = road_strip(&[edges[0], middle], 2.0).unwrap();
        let b = road_strip(&[middle, edges[1]], 2.0).unwrap();
        assert_eq!(&a.positions[6..], &b.positions[..6]);
        assert_eq!(&a.uvs[6..], &b.uvs[..6]);
        assert_eq!(a.positions[0], Vec3::new(0.0, SURFACE_RISE, -1.0));
        assert_eq!(
            a.positions[3],
            Vec3::new(0.0, SURFACE_RISE - SKIRT_DEPTH, -1.0)
        );
        assert_eq!(b.uvs[7], Vec2::new(1.0, 4.0));
        for mesh in [a, b] {
            mesh.validate().unwrap();
            for [a, b, c] in mesh.indices {
                let [a, b, c] = [a as usize, b as usize, c as usize];
                let outward = (mesh.positions[b] - mesh.positions[a])
                    .cross(mesh.positions[c] - mesh.positions[a]);
                assert!(outward.dot(mesh.normals[a]) > 0.0);
            }
        }
    }
}
