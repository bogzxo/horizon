//! Joining vertices at the same place, and normals for meshes that come without.

use std::collections::HashMap;

use glam::Vec3;

use crate::TriMesh;

/// Faces that meet at less than this angle share a normal when a mesh has none: 45 degrees.
const CREASE_COSINE: f32 = std::f32::consts::FRAC_1_SQRT_2;
/// Different normals at one place. Past that a face takes the nearest one, so a vertex with a million
/// faces does not take a million times a million steps.
const MAX_NORMALS: usize = 64;

/// Which welded vertex each vertex of a mesh became.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Weld {
    /// One entry a vertex of the mesh, in `0..count`.
    pub welded: Vec<u32>,
    pub count: u32,
}

/// Welds by position alone, bit for bit, so a UV or normal seam is no border. Welded vertices are numbered
/// in the order in which the mesh first uses them. 0 and -0 are the same place.
pub fn weld_positions(mesh: &TriMesh) -> Weld {
    let mut places = HashMap::with_capacity(mesh.positions.len());
    let welded = mesh
        .positions
        .iter()
        .map(|p| {
            let next = places.len() as u32;
            *places.entry(p.to_array().map(|v| (v + 0.0).to_bits())).or_insert(next)
        })
        .collect();
    Weld { welded, count: places.len() as u32 }
}

/// Fills `normals` where a mesh has none: all of them if there isn't one a vertex, and otherwise those that
/// are zero or not a number. Faces that meet at less than 45 degrees look smooth. Where they meet at more
/// the vertex is split.
///
/// The mesh has to be valid otherwise.
pub fn fill_normals(mesh: &mut TriMesh) {
    fill(mesh, CREASE_COSINE);
}

/// Like [`fill_normals`], but every face looks flat, which is what glTF asks for.
pub fn fill_flat_normals(mesh: &mut TriMesh) {
    fill(mesh, 0.9999);
}

struct Shared {
    /// Normal of the face that started it. Later faces are compared with this one.
    first: Vec3,
    sum: Vec3,
}

fn fill(mesh: &mut TriMesh, crease_cosine: f32) {
    if mesh.normals.len() != mesh.positions.len() {
        mesh.normals.clear();
        mesh.normals.resize(mesh.positions.len(), Vec3::ZERO);
    }
    let missing: Vec<bool> = mesh.normals.iter().map(|n| n.try_normalize().is_none()).collect();
    if !missing.contains(&true) {
        return;
    }
    let weld = weld_positions(mesh);

    // The normals around each welded vertex, and which of them each corner uses.
    let mut around: Vec<Vec<Shared>> = Vec::new();
    around.resize_with(weld.count as usize, Vec::new);
    let mut corners: Vec<[u8; 3]> = Vec::with_capacity(mesh.indices.len());
    for face in &mesh.indices {
        let [a, b, c] = face.map(|v| mesh.positions[v as usize]);
        let normal = (b - a).cross(c - a).normalize_or_zero();
        let angles = [(b - a, c - a), (c - b, a - b), (a - c, b - c)].map(|(u, v)| angle(u, v));
        corners.push(std::array::from_fn(|corner| {
            let vertex = face[corner] as usize;
            // A face without an area looks nowhere, and one with its own normals needs none.
            if normal == Vec3::ZERO {
                return 0;
            }
            let shared = &mut around[weld.welded[vertex] as usize];
            let weighted = normal * angles[corner];
            let at = shared.iter().position(|s| s.first.dot(normal) >= crease_cosine).or_else(|| {
                let nearest = |(_, a): &(usize, &Shared), (_, b): &(usize, &Shared)| {
                    a.first.dot(normal).total_cmp(&b.first.dot(normal))
                };
                (shared.len() >= MAX_NORMALS).then(|| shared.iter().enumerate().max_by(nearest).map_or(0, |(i, _)| i))
            });
            match at {
                Some(at) => {
                    shared[at].sum += weighted;
                    at as u8
                }
                None => {
                    shared.push(Shared { first: normal, sum: weighted });
                    shared.len() as u8 - 1
                }
            }
        }));
    }

    // The first normal a vertex needs is its own. Each further one makes a copy of it.
    let mut copies: HashMap<(u32, u8), u32> = HashMap::new();
    let mut used: Vec<Option<u8>> = vec![None; mesh.positions.len()];
    for (triangle, choice) in corners.iter().enumerate() {
        for corner in 0..3 {
            let vertex = mesh.indices[triangle][corner];
            if !missing[vertex as usize] {
                continue;
            }
            let wanted = choice[corner];
            let shared = around[weld.welded[vertex as usize] as usize].get(usize::from(wanted));
            let normal = shared.map_or(Vec3::Y, |s| s.sum.try_normalize().unwrap_or(s.first));
            match used[vertex as usize] {
                Some(own) if own != wanted => {
                    let next = mesh.positions.len() as u32;
                    let copy = *copies.entry((vertex, wanted)).or_insert(next);
                    if copy == next {
                        for target in &mut mesh.morphs {
                            if let Some(delta) = target.delta(vertex) {
                                target.vertices.push((copy, delta));
                            }
                        }
                        mesh.positions.push(mesh.positions[vertex as usize]);
                        mesh.uvs.push(mesh.uvs[vertex as usize]);
                        mesh.normals.push(normal);
                        if let Some(colors) = &mut mesh.colors {
                            colors.push(colors[vertex as usize]);
                        }
                        if let Some(own) = mesh.influences.get(vertex as usize).copied() {
                            mesh.influences.push(own);
                        }
                    }
                    mesh.indices[triangle][corner] = copy;
                }
                own => {
                    if own.is_none() {
                        used[vertex as usize] = Some(wanted);
                        mesh.normals[vertex as usize] = normal;
                    }
                }
            }
        }
    }
    // Vertices no face uses.
    for (vertex, _) in used.iter().enumerate().filter(|(v, used)| used.is_none() && missing[*v]) {
        mesh.normals[vertex] = Vec3::Y;
    }
}

fn angle(u: Vec3, v: Vec3) -> f32 {
    let cosine = u.normalize_or_zero().dot(v.normalize_or_zero());
    cosine.clamp(-1.0, 1.0).acos()
}

#[cfg(test)]
mod tests {
    use glam::Vec2;

    use super::*;
    use crate::MaterialSlot;

    fn mesh(positions: Vec<Vec3>, indices: Vec<[u32; 3]>) -> TriMesh {
        TriMesh {
            uvs: vec![Vec2::ZERO; positions.len()],
            triangle_slots: vec![0; indices.len()],
            slots: vec![MaterialSlot::opaque("Default")],
            positions,
            indices,
            ..Default::default()
        }
    }

    /// Eight shared corners.
    fn cube() -> TriMesh {
        let positions = (0..8).map(|i| Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32)).collect();
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        mesh(positions, quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect())
    }

    #[test]
    fn welding_joins_equal_places_only() {
        let mesh = mesh(
            vec![Vec3::X, Vec3::ZERO, Vec3::X, Vec3::splat(-0.0), Vec3::new(1.0 + f32::EPSILON, 0.0, 0.0)],
            vec![],
        );
        assert_eq!(weld_positions(&mesh), Weld { welded: vec![0, 1, 0, 1, 2], count: 3 });
    }

    #[test]
    fn a_cube_gets_hard_edges() {
        let mut mesh = cube();
        fill_normals(&mut mesh);
        mesh.validate().unwrap();
        assert_eq!((mesh.positions.len(), weld_positions(&mesh).count), (24, 8));
        for face in &mesh.indices {
            let [a, b, c] = face.map(|v| mesh.positions[v as usize]);
            for vertex in face {
                assert!(mesh.normals[*vertex as usize].dot((b - a).cross(c - a).normalize()) > 0.9999);
            }
        }
    }

    #[test]
    fn shallow_edges_are_smooth_unless_the_mesh_is_flat() {
        // A roof with a slope of 20 degrees on both sides.
        let up = 20f32.to_radians().tan();
        let positions = vec![
            Vec3::ZERO,
            Vec3::Z,
            Vec3::new(1.0, up, 0.0),
            Vec3::new(1.0, up, 1.0),
            Vec3::X * 2.0,
            Vec3::new(2.0, 0.0, 1.0),
        ];
        let roof = mesh(positions, vec![[0, 1, 3], [0, 3, 2], [2, 3, 5], [2, 5, 4]]);
        let mut smooth = roof.clone();
        fill_normals(&mut smooth);
        assert_eq!(smooth.positions.len(), 6);
        assert!(smooth.normals[2].dot(Vec3::Y) > 0.99, "{}", smooth.normals[2]);
        let mut flat = roof.clone();
        fill_flat_normals(&mut flat);
        flat.validate().unwrap();
        assert_eq!(flat.positions.len(), 8);

        // Normals that are there stay as they are.
        let mut partly = roof;
        partly.normals = vec![Vec3::X; 6];
        partly.normals[0] = Vec3::ZERO;
        fill_normals(&mut partly);
        assert_eq!(partly.normals[1..], [Vec3::X; 5]);
        assert!(partly.normals[0].y > 0.9);
    }

    #[test]
    fn faces_without_an_area_and_vertices_without_a_face_get_some_normal() {
        let mut mesh = mesh(vec![Vec3::ZERO, Vec3::X, Vec3::X * 2.0, Vec3::Z], vec![[0, 1, 2], [1, 1, 1]]);
        fill_normals(&mut mesh);
        assert!(mesh.normals.iter().all(|n| n.is_normalized()));
    }

    #[test]
    fn a_vertex_with_very_many_faces_takes_no_time() {
        // A cone so steep and fine that every face has its own direction.
        let count = 200_000u32;
        let ring = (0..count).map(|i| {
            let (z, x) = (i as f32 / count as f32 * std::f32::consts::TAU).sin_cos();
            Vec3::new(x, -1.0, z)
        });
        let positions = std::iter::once(Vec3::ZERO).chain(ring).collect();
        let mut mesh = mesh(positions, (0..count).map(|i| [0, 1 + (i + 1) % count, 1 + i]).collect());
        fill_flat_normals(&mut mesh);
        mesh.validate().unwrap();
    }
}
