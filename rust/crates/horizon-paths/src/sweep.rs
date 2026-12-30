use std::f32::consts::TAU;

use glam::{Vec2, Vec3};
use horizon_mesh3d::{MaterialSlot, TriMesh};
use serde::{Deserialize, Serialize};

use crate::{Frame, PathError, TRIANGLE_LIMIT};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tube {
    pub radius: f32,
    pub sides: u32,
    /// Start and end caps. Leave both off at a section boundary.
    pub caps: [bool; 2],
}

/// Sweep a circular section along frames. UV V is the distance from the start in meters.
pub fn sweep(frames: &[Frame], tube: Tube) -> Result<TriMesh, PathError> {
    let Tube {
        radius,
        sides,
        caps,
    } = tube;
    if !radius.is_finite() || radius <= 0.0 || !(3..=32).contains(&sides) {
        return Err(PathError::InvalidTube);
    }
    if frames.len() < 2
        || frames.iter().any(|f| {
            !f.center.is_finite()
                || !f.distance.is_finite()
                || !f.right.is_finite()
                || !f.tangent.is_finite()
        })
        || frames
            .windows(2)
            .any(|pair| pair[0].distance >= pair[1].distance)
    {
        return Err(PathError::InvalidPath);
    }
    let rings = frames.len() - 1;
    let caps_count = caps.into_iter().filter(|cap| *cap).count();
    let triangles = (rings * 2 + caps_count).saturating_mul(sides as usize);
    if triangles > TRIANGLE_LIMIT {
        return Err(PathError::TriangleLimit);
    }
    let mut mesh = TriMesh {
        indices: Vec::with_capacity(triangles),
        triangle_slots: vec![0; triangles],
        slots: vec![MaterialSlot::opaque("Surface")],
        ..TriMesh::default()
    };
    let stride = sides + 1;
    let profile: Vec<_> = (0..sides)
        .map(|side| {
            let (sin, cos) = (TAU * side as f32 / sides as f32).sin_cos();
            Vec2::new(cos, sin)
        })
        .chain(std::iter::once(Vec2::X))
        .collect();
    for frame in frames {
        let up = frame.up();
        for (side, &point) in profile.iter().enumerate() {
            let radial = frame.right * point.x + up * point.y;
            vertex(
                &mut mesh,
                frame.center + radial * radius,
                radial,
                Vec2::new(side as f32 / sides as f32, frame.distance),
            );
        }
    }
    for ring in 0..rings as u32 {
        for side in 0..sides {
            let a = ring * stride + side;
            let b = a + 1;
            let c = a + stride;
            let d = c + 1;
            mesh.indices.extend([[a, c, b], [b, c, d]]);
        }
    }
    for (index, enabled) in caps.into_iter().enumerate() {
        if enabled {
            let ring = [0, rings][index];
            cap(
                &mut mesh,
                frames[ring],
                ring as u32 * stride,
                &profile[..sides as usize],
                index == 1,
            );
        }
    }
    Ok(mesh)
}

fn vertex(mesh: &mut TriMesh, position: Vec3, normal: Vec3, uv: Vec2) {
    mesh.positions.push(position);
    mesh.normals.push(normal);
    mesh.uvs.push(uv);
}

fn cap(mesh: &mut TriMesh, frame: Frame, ring: u32, profile: &[Vec2], end: bool) {
    let normal = if end { frame.tangent } else { -frame.tangent };
    let center = mesh.positions.len() as u32;
    vertex(mesh, frame.center, normal, Vec2::splat(0.5));
    let base = center + 1;
    let sides = profile.len() as u32;
    for (side, &point) in (0..sides).zip(profile) {
        let position = mesh.positions[(ring + side) as usize];
        vertex(mesh, position, normal, point * 0.5 + Vec2::splat(0.5));
        let a = base + side;
        let b = base + (side + 1) % sides;
        mesh.indices
            .push(if end { [center, b, a] } else { [center, a, b] });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Frames;

    #[test]
    fn sweep_has_outward_faces_and_matching_section_rings() {
        let frames =
            Frames::new(&[Vec3::ZERO, Vec3::X * 70.0], crate::FrameMode::Transport).unwrap();
        let tube = Tube {
            radius: 0.2,
            sides: 8,
            caps: [true, false],
        };
        let first = sweep(&frames.section(0.0, 64.0).unwrap(), tube).unwrap();
        let last = sweep(
            &frames.section(64.0, 70.0).unwrap(),
            Tube {
                caps: [false, true],
                ..tube
            },
        )
        .unwrap();
        assert_eq!(&first.positions[9..18], &last.positions[..9]);
        assert_eq!(&first.uvs[9..18], &last.uvs[..9]);
        assert_eq!(first.indices.len(), 24);
        assert_eq!(last.indices.len(), 24);
        for mesh in [first, last] {
            mesh.validate().unwrap();
            for &[a, b, c] in &mesh.indices {
                let [a, b, c] = [a as usize, b as usize, c as usize];
                let outward = (mesh.positions[b] - mesh.positions[a])
                    .cross(mesh.positions[c] - mesh.positions[a]);
                assert!(outward.dot(mesh.normals[a] + mesh.normals[b] + mesh.normals[c]) > 0.0);
            }
        }
    }
}
