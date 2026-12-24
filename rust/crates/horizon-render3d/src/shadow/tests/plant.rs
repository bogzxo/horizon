//! A tree in the wind, and rays against the tree as the wind has bent it.

use glam::{Quat, Vec2, Vec3};
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::{TriMesh, primitives};
use horizon_nanite::payload::ClusterReader;
use horizon_nanite::{CookOptions, NaniteMesh, PlantKind};

use super::rig::Rig;
use super::yard::Random;
use crate::wind::{Table, tests::steps};

/// A trunk of 6 m with twenty branches and leaves on them, all of it without holes.
pub fn tree() -> NaniteMesh {
    let mut random = Random(11);
    let slots = primitives::cuboid(Vec3::ONE).slots;
    let mut mesh = TriMesh { slots, ..Default::default() };
    let rod = |mesh: &mut TriMesh, from: Vec3, to: Vec3, radius: [f32; 2], rings: u32| {
        let turn = Quat::from_rotation_arc(Vec3::Y, (to - from).normalize());
        let first = mesh.positions.len() as u32;
        for ring in 0..=rings {
            let part = ring as f32 / rings as f32;
            for side in 0..10 {
                let (sine, cosine) = (side as f32 * std::f32::consts::TAU / 10.0).sin_cos();
                let out = turn * Vec3::new(cosine, 0.0, sine);
                mesh.positions.push(from.lerp(to, part) + out * (radius[0] + (radius[1] - radius[0]) * part));
                mesh.normals.push(out);
                mesh.uvs.push(Vec2::new(side as f32 / 10.0, part));
            }
        }
        for at in 0..rings * 10 {
            let [a, b] = [at, at / 10 * 10 + (at + 1) % 10].map(|v| first + v);
            mesh.indices.extend([[a, a + 10, b], [b, a + 10, b + 10]]);
        }
    };
    rod(&mut mesh, Vec3::ZERO, Vec3::Y * 6.0, [0.16, 0.04], 24);
    let mut leaves = vec![];
    for branch in 0..20 {
        let height = 1.8 + 4.0 * branch as f32 / 20.0;
        let (sine, cosine) = (branch as f32 * 2.399_963).sin_cos();
        let from = Vec3::Y * height;
        let to = from + Vec3::new(cosine, 0.4, sine) * (2.3 - height * 0.25);
        rod(&mut mesh, from, to, [0.04, 0.012], 8);
        for _ in 0..24 {
            let mut near = || random.between(-0.25, 0.25);
            leaves.push(from.lerp(to, 0.75 + near()) + Vec3::new(near(), near(), near()));
        }
    }
    for at in leaves {
        let turn = random.rotation();
        let [u, v] = [turn * Vec3::X * 0.07, turn * Vec3::Z * 0.11];
        let first = mesh.positions.len() as u32;
        mesh.positions.extend([at - u - v, at + u - v, at + u + v, at - u + v]);
        mesh.normals.extend([turn * Vec3::Y; 4]);
        mesh.uvs.extend([Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y]);
        mesh.indices.extend([[first, first + 1, first + 2], [first, first + 2, first + 3]]);
    }
    mesh.triangle_slots = vec![0; mesh.indices.len()];
    let options = CookOptions { plant: Some(PlantKind::Tree.into()), ..Default::default() };
    horizon_nanite::cook(&mesh, &options, &horizon_core::threading::WorkScheduler::new(4)).unwrap()
}

/// The finest triangles of a mesh, bent by a wind, or upright without one.
pub fn triangles(mesh: &NaniteMesh, instance: &GpuInstance, wind: Option<&Table>) -> Vec<[Vec3; 3]> {
    let world = Rig::world_of(&instance.world);
    let mut found = vec![];
    for number in mesh.cut_ortho(1e6, &|_| true) {
        let (header, words) = (&mesh.clusters[number as usize], mesh.cluster_words(number));
        let cluster = ClusterReader::new(words, header).unwrap();
        let [x, y, z, step] = [0, 1, 2, 3].map(|word| f32::from_bits(words[word]));
        let power = header.layout_bits >> SWAY_SHIFT & 31;
        let place = |vertex: u8| {
            let vertex = usize::from(vertex);
            let moved = wind.map_or([0; 3], |table| steps(cluster.sway(vertex).unwrap(), instance.flags, power, table));
            let grid = Vec3::from_array(std::array::from_fn(|axis| (cluster.grid(vertex)[axis] as i32 + moved[axis]) as f32));
            world.transform_point3(Vec3::new(x, y, z) + grid * step)
        };
        found.extend((0..cluster.triangle_count()).map(|t| cluster.triangle(t).vertices.map(place)));
    }
    found
}

/// Whether any of the triangles lies between a point and what `way` leads to.
pub fn blocked(triangles: &[[Vec3; 3]], from: Vec3, way: Vec3) -> bool {
    triangles.iter().any(|[a, b, c]| {
        let (u, v, to) = (*b - *a, *c - *a, from - *a);
        let p = way.cross(v);
        let size = u.dot(p);
        if size.abs() < 1e-12 {
            return false;
        }
        let q = to.cross(u);
        let [x, y, t] = [to.dot(p), way.dot(q), v.dot(q)].map(|part| part / size);
        x >= 0.0 && y >= 0.0 && x + y <= 1.0 && t > 0.0 && t < 1.0
    })
}
