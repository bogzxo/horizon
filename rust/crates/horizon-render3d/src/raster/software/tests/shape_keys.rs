//! A cooked shape key must place the same vertices in hardware and software raster.

use super::*;
use bytemuck::Zeroable;
use horizon_nanite::mesh3d::morph::{Delta, Target};
use horizon_nanite::mesh3d::{MaterialSlot, TriMesh};
use horizon_nanite::{CookOptions, SerialJobs, cook};

fn square(shift: f32, keys: bool) -> NaniteMesh {
    let positions = [
        Vec3::new(-0.5, -0.5, 0.0), Vec3::new(0.5, -0.5, 0.0),
        Vec3::new(0.5, 0.5, 0.0), Vec3::new(-0.5, 0.5, 0.0),
    ].map(|vertex| vertex + Vec3::X * shift);
    let target = |name: &str, shift| Target {
        name: name.into(),
        weight: 0.0,
        vertices: (0..4).map(|vertex| (vertex, Delta { position: Vec3::X * shift, ..Delta::default() })).collect(),
    };
    let mesh = TriMesh {
        positions: positions.to_vec(),
        normals: vec![Vec3::Z; 4],
        uvs: vec![glam::Vec2::ZERO; 4],
        indices: vec![[0, 1, 2], [0, 2, 3]],
        triangle_slots: vec![0; 2],
        slots: vec![MaterialSlot::opaque("Tile")],
        morphs: if keys { vec![target("Right", 0.125), target("Left", -0.125)] } else { vec![] },
        ..TriMesh::default()
    };
    cook(&mesh, &CookOptions { packed: true, ..Default::default() }, &SerialJobs).unwrap()
}

fn scene(mesh: &NaniteMesh, weights: Option<[f32; 2]>) -> Scene {
    let mut scene = Scene::of(mesh);
    let id = scene.place(Vec3::NEG_Z * 2.0, Quat::IDENTITY, Vec3::ONE);
    if let Some(weights) = weights {
        let head = scene.instances.len() as u32;
        scene.instances[id as usize].pose = head;
        let active = u32::from(weights != [0.0; 2]);
        scene.instances.push(GpuInstance {
            mesh: 2, pose: head + 1, tint: active | (active << 1), ..GpuInstance::zeroed()
        });
        let rows = [[weights[0], weights[1], 0.0, 0.0], [0.0; 4], [0.0; 4]];
        scene.instances.push(GpuInstance { world: rows, prev_world: rows, ..GpuInstance::zeroed() });
    }
    scene.show(BIN_OPAQUE, id, 0);
    scene.first[BIN_OPAQUE as usize] = 1;
    scene
}

#[test]
#[ignore = "uses the GPU"]
fn sparse_weights_match_the_base_and_the_displaced_vertices_in_both_rasters() {
    let ordinary = square(0.0, false);
    let shaped = square(0.0, true);
    let displaced = square(0.375, false);
    Bench::each("shape_keys::sparse_weights_match_the_base_and_the_displaced_vertices_in_both_rasters", |mut bench| {
        let view = View3D { extent: [320, 180], ..Default::default() };
        for software in [SoftwareRaster::Off, SoftwareRaster::S32] {
            let mut draw = |mesh, weights| {
                let lists = Lists::hardware(scene(mesh, weights));
                let lists = if software == SoftwareRaster::Off { lists } else { lists.pick(|_, _| true) };
                let mut loaded = bench.load(&lists, HardwareRaster::VertexPulling);
                bench.draw(&mut loaded, &view, software)
            };
            let base = draw(&ordinary, None);
            let zero = draw(&shaped, Some([0.0, 0.0]));
            let moved = draw(&shaped, Some([2.0, -1.0]));
            let baked = draw(&displaced, None);
            assert!(base.covered() > 100);
            assert_eq!(zero.difference(&base), 0, "{software:?}: zero weights");
            assert_eq!(moved.difference(&baked), 0, "{software:?}: animated weights");
            assert!(moved.difference(&base) > 100);
        }
    });
}
