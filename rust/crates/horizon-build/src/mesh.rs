use glam::{Vec2, Vec3};
use horizon_mesh3d::{MaterialSlot, TriMesh};

pub(crate) type Shape = Vec<Vec<[f32; 2]>>;
pub(crate) type Shapes = Vec<Shape>;

pub(crate) const OUTER: u8 = 0;
pub(crate) const INNER: u8 = 1;
pub(crate) const FLOOR: u8 = 2;
pub(crate) const ROOF: u8 = 3;

pub(crate) fn building_mesh() -> TriMesh {
    TriMesh {
        slots: ["Outer", "Inner", "Floor", "Roof"]
            .map(MaterialSlot::opaque)
            .to_vec(),
        ..TriMesh::default()
    }
}

pub(crate) fn append(mesh: &mut TriMesh, part: TriMesh) {
    let slots = part
        .slots
        .iter()
        .map(|slot| {
            mesh.slots
                .iter()
                .position(|current| current == slot)
                .unwrap_or_else(|| {
                    let index = mesh.slots.len();
                    mesh.slots.push(slot.clone());
                    index
                }) as u8
        })
        .collect::<Vec<_>>();
    let base = mesh.positions.len() as u32;
    mesh.positions.extend(part.positions);
    mesh.normals.extend(part.normals);
    mesh.uvs.extend(part.uvs);
    mesh.indices.extend(
        part.indices
            .into_iter()
            .map(|triangle| triangle.map(|i| i + base)),
    );
    mesh.triangle_slots.extend(
        part.triangle_slots
            .into_iter()
            .map(|slot| slots[usize::from(slot)]),
    );
}

/// Render vertices are separated at hard edges. The Boolean kernel welds them by position.
pub(crate) fn face(
    mesh: &mut TriMesh,
    points: &[Vec3],
    normal: Vec3,
    uv: impl Fn(Vec3) -> Vec2,
    triangles: impl IntoIterator<Item = [u32; 3]>,
    slot: u8,
) {
    let base = mesh.positions.len() as u32;
    for &point in points {
        mesh.positions.push(point);
        mesh.normals.push(normal);
        mesh.uvs.push(uv(point));
    }
    for mut triangle in triangles {
        let [a, b, c] = triangle.map(|i| points[i as usize]);
        if (b - a).cross(c - a).dot(normal) < 0.0 {
            triangle.swap(1, 2);
        }
        mesh.indices.push(triangle.map(|i| i + base));
        mesh.triangle_slots.push(slot);
    }
}

pub(crate) fn point(p: [f32; 2], height: f32) -> Vec3 {
    Vec3::new(p[0], height, p[1])
}

pub(crate) fn area(contour: &[[f32; 2]]) -> f32 {
    let origin = Vec2::from_array(contour[0]);
    edges(contour)
        .map(|(a, b)| (Vec2::from_array(*a) - origin).perp_dot(Vec2::from_array(*b) - origin))
        .sum::<f32>()
        * 0.5
}

pub(crate) fn edges<T>(contour: &[T]) -> impl Iterator<Item = (&T, &T)> {
    contour.iter().zip(contour.iter().cycle().skip(1))
}

pub(crate) fn inside(contour: &[[f32; 2]], point: Vec2) -> bool {
    edges(contour).fold(false, |inside, (&[x1, y1], &[x2, y2])| {
        inside
            ^ ((y1 > point.y) != (y2 > point.y)
                && point.x < (x2 - x1) * (point.y - y1) / (y2 - y1) + x1)
    })
}

pub(crate) fn extrude(
    mesh: &mut TriMesh,
    shapes: &Shapes,
    low: f32,
    high: f32,
    cap_slot: u8,
    side_slot: impl Fn(Vec2, bool) -> u8,
) {
    let uv = |p: Vec3| Vec2::new(p.x, p.z);
    let mut earcut = earcut::Earcut::new();
    let mut triangles = Vec::<u32>::new();
    for shape in shapes {
        let mut flat = Vec::new();
        let mut holes = Vec::new();
        for contour in shape {
            if !flat.is_empty() {
                holes.push(flat.len() as u32);
            }
            flat.extend_from_slice(contour);
        }
        triangles.clear();
        earcut.earcut(flat.iter().copied(), &holes, &mut triangles);
        for (y, normal) in [(low, -Vec3::Y), (high, Vec3::Y)] {
            let vertices = flat.iter().map(|p| point(*p, y)).collect::<Vec<_>>();
            face(
                mesh,
                &vertices,
                normal,
                uv,
                triangles.chunks_exact(3).map(|t| [t[0], t[1], t[2]]),
                cap_slot,
            );
        }
        let outer_positive = area(&shape[0]) > 0.0;
        for (index, contour) in shape.iter().enumerate() {
            let solid_on_left = (area(contour) > 0.0) == (index == 0);
            debug_assert_eq!(outer_positive, solid_on_left);
            for (&a, &b) in edges(contour) {
                let along = point(b, low) - point(a, low);
                let normal = along.cross(Vec3::Y).normalize_or_zero()
                    * if solid_on_left { -1.0 } else { 1.0 };
                let along = along.normalize_or_zero();
                let uv = |p: Vec3| Vec2::new(p.dot(along), p.y);
                let middle = (Vec2::from_array(a) + Vec2::from_array(b)) * 0.5;
                face(
                    mesh,
                    &[point(a, low), point(b, low), point(b, high), point(a, high)],
                    normal,
                    uv,
                    [[0, 1, 2], [0, 2, 3]],
                    side_slot(middle, index == 0),
                );
            }
        }
    }
}
