//! Simple closed shapes, centred on the origin, with outward normals and one material slot.

use std::f32::consts::{PI, TAU};

use glam::{Vec2, Vec3};

use crate::{MaterialSlot, TriMesh};

fn empty() -> TriMesh {
    TriMesh { slots: vec![MaterialSlot::opaque("Default")], ..Default::default() }
}

impl TriMesh {
    fn vertex(&mut self, position: Vec3, normal: Vec3, uv: Vec2) -> u32 {
        self.positions.push(position);
        self.normals.push(normal);
        self.uvs.push(uv);
        self.positions.len() as u32 - 1
    }
    fn triangle(&mut self, corners: [u32; 3]) {
        self.indices.push(corners);
        self.triangle_slots.push(0);
    }
}

/// A box with flat faces and one UV square a face.
pub fn cuboid(size: Vec3) -> TriMesh {
    let mut mesh = empty();
    let half = size * 0.5;
    // The outward normal, and the directions in which U and V grow. Their cross product is the normal.
    for (normal, u) in [
        (Vec3::X, Vec3::NEG_Z),
        (Vec3::NEG_X, Vec3::Z),
        (Vec3::Y, Vec3::X),
        (Vec3::NEG_Y, Vec3::X),
        (Vec3::Z, Vec3::X),
        (Vec3::NEG_Z, Vec3::NEG_X),
    ] {
        let up = normal.cross(u);
        let [a, b, c, d] = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, y): (f32, f32)| {
            mesh.vertex((normal + u * x + up * y) * half, normal, Vec2::new(x + 1.0, 1.0 - y) * 0.5)
        });
        mesh.triangle([a, b, c]);
        mesh.triangle([a, c, d]);
    }
    mesh
}

/// Points of a circle in the XZ plane, the last one bit for bit the first.
fn circle(sides: u32) -> Vec<Vec3> {
    let point = |i: u32| {
        let (sin, cos) = ((i % sides) as f32 / sides as f32 * TAU).sin_cos();
        Vec3::new(sin, 0.0, cos)
    };
    (0..=sides).map(point).collect()
}

/// A sphere of `sides` segments around and half as many from pole to pole.
pub fn sphere(radius: f32, sides: u16) -> TriMesh {
    let mut mesh = empty();
    let sides = u32::from(sides.max(3));
    let rows = (sides / 2).max(2);
    let circle = circle(sides);
    for row in 0..=rows {
        let (ring, height) = match row {
            0 => (0.0, 1.0),
            row if row == rows => (0.0, -1.0),
            row => (row as f32 / rows as f32 * PI).sin_cos(),
        };
        for (i, around) in circle.iter().enumerate() {
            let normal = Vec3::new(around.x * ring, height, around.z * ring);
            // A pole has one vertex a segment, in the middle of it.
            let shift = if row == 0 || row == rows { 0.5 } else { 0.0 };
            let uv = Vec2::new((i as f32 + shift) / sides as f32, row as f32 / rows as f32);
            // `+ 0.0` makes the -0 of the poles a 0.
            mesh.vertex(normal * radius + 0.0, normal.normalize(), uv);
        }
    }
    for row in 0..rows {
        for i in 0..sides {
            let [a, b] = [row, row + 1].map(|r| r * (sides + 1) + i);
            if row > 0 {
                mesh.triangle([a, b, a + 1]);
            }
            if row + 1 < rows {
                mesh.triangle([a + 1, b, b + 1]);
            }
        }
    }
    mesh
}

/// A cylinder along Y with flat caps.
pub fn cylinder(radius: f32, height: f32, sides: u16) -> TriMesh {
    let mut mesh = empty();
    let sides = u32::from(sides.max(3));
    let circle = circle(sides);
    let half = Vec3::Y * height * 0.5;
    for (i, around) in circle.iter().enumerate() {
        let u = i as f32 / sides as f32;
        mesh.vertex(*around * radius + half, *around, Vec2::new(u, 0.0));
        mesh.vertex(*around * radius - half, *around, Vec2::new(u, 1.0));
    }
    for i in 0..sides {
        let [a, b, c, d] = [0, 1, 2, 3].map(|k| i * 2 + k);
        mesh.triangle([a, b, c]);
        mesh.triangle([c, b, d]);
    }
    for (side, normal) in [(half, Vec3::Y), (-half, Vec3::NEG_Y)] {
        let center = mesh.vertex(side, normal, Vec2::splat(0.5));
        for around in &circle[..sides as usize] {
            let uv = Vec2::new(around.x, around.z * normal.y) * 0.5 + 0.5;
            mesh.vertex(*around * radius + side, normal, uv);
        }
        for i in 0..sides {
            let [a, b] = [i, (i + 1) % sides].map(|k| center + 1 + k);
            mesh.triangle(if normal.y > 0.0 { [center, a, b] } else { [center, b, a] });
        }
    }
    mesh
}

/// A flat square grid facing up, `cells` quads a side.
pub fn plane(size: f32, cells: u16) -> TriMesh {
    let mut mesh = empty();
    let cells = u32::from(cells.max(1));
    for z in 0..=cells {
        for x in 0..=cells {
            let uv = Vec2::new(x as f32, z as f32) / cells as f32;
            mesh.vertex(Vec3::new(uv.x - 0.5, 0.0, uv.y - 0.5) * size, Vec3::Y, uv);
        }
    }
    for z in 0..cells {
        for x in 0..cells {
            let a = z * (cells + 1) + x;
            let below = a + cells + 1;
            mesh.triangle([a, below, below + 1]);
            mesh.triangle([a, below + 1, a + 1]);
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::weld::weld_positions;

    fn volume(mesh: &TriMesh) -> f32 {
        let corner = |v: u32| mesh.positions[v as usize];
        mesh.indices.iter().map(|[a, b, c]| corner(*a).dot(corner(*b).cross(corner(*c))) / 6.0).sum()
    }

    #[test]
    fn solids_are_closed_and_face_outward() {
        for (name, mesh, expected) in [
            ("cuboid", cuboid(Vec3::new(1.0, 2.0, 3.0)), 6.0),
            ("sphere", sphere(1.0, 64), 4.0 / 3.0 * PI),
            ("cylinder", cylinder(0.5, 2.0, 64), 0.5 * PI),
            ("smallest sphere", sphere(1.0, 0), 0.87),
        ] {
            mesh.validate().unwrap();
            let weld = weld_positions(&mesh);
            let mut edges: HashMap<(u32, u32), i32> = HashMap::new();
            for face in &mesh.indices {
                let v = face.map(|v| weld.welded[v as usize]);
                (0..3).for_each(|i| *edges.entry((v[i], v[(i + 1) % 3])).or_default() += 1);
                let [a, b, c] = face.map(|v| mesh.positions[v as usize]);
                let normal = (b - a).cross(c - a);
                assert!(face.iter().all(|v| mesh.normals[*v as usize].dot(normal) > 0.0), "{name}");
            }
            // Each edge once in each direction: closed, and every face the same way round.
            assert!(edges.iter().all(|((a, b), uses)| *uses == 1 && edges.get(&(*b, *a)) == Some(&1)), "{name}");
            assert!((volume(&mesh) / expected - 1.0).abs() < 0.02, "{name}: {}", volume(&mesh));
            assert!(mesh.normals.iter().all(|n| n.is_normalized()), "{name}");
        }
    }

    #[test]
    fn a_plane_faces_up() {
        let mesh = plane(4.0, 3);
        mesh.validate().unwrap();
        assert_eq!((mesh.positions.len(), mesh.indices.len()), (16, 18));
        assert_eq!(mesh.bounds(), Some((Vec3::new(-2.0, 0.0, -2.0), Vec3::new(2.0, 0.0, 2.0))));
        for face in &mesh.indices {
            let [a, b, c] = face.map(|v| mesh.positions[v as usize]);
            assert!((b - a).cross(c - a).y > 0.0);
        }
    }
}
