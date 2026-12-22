use bytemuck::Zeroable;
use glam::{Quat, Vec3};
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::primitives;

use super::*;
use crate::light::tests::{Stage, looking};
use crate::raster::hardware::rig::Rig;
use crate::{Settings3D, View3D};

const SIZE: [u32; 2] = [640, 400];

/// Grass grows on one half of a plain and not on the other, stands still in a still view, and is gone with its field.
#[test]
#[ignore = "needs a GPU"]
fn grass_grows_where_the_map_says() {
    Rig::each(module_path!(), "grass_grows_where_the_map_says", |rig| {
        let camera = looking(Vec3::new(0.0, 1.6, 0.0), Vec3::new(0.0, 0.0, -8.0));
        let settings = Settings3D { gtao: false, bloom: false, taa: false, ..Default::default() };
        let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, settings, ..Default::default() });
        stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ambient: [1.0; 3], ..Zeroable::zeroed() };
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        let grey = GpuMaterial { base_color: [0.5, 0.5, 0.5, 1.0], roughness: 1.0, ..Default::default() };
        stage.place(cube, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(200.0, 1.0, 200.0), grey);
        stage.settle(&rig);
        let bare = stage.shoot(&rig);
        // Two samples a metre. What is right of the middle stays bare, but for the slope between two samples.
        let samples = (0..200 * 200).map(|i| GrassField::sample(0.0, if i % 200 < 100 { 1.0 } else { 0.0 })).collect();
        let field = GrassField { origin: Vec2::splat(-50.0), spacing: 0.5, size: [200; 2], samples, ..Default::default() };
        stage.world.grass.push(field);
        let shots = [(); 2].map(|_| stage.shoot(&rig));
        assert!(shots[0].hdr == shots[1].hdr && shots[0].depth == shots[1].depth, "{}: it isn't the same twice", rig.name);
        let changed = |from: usize, to: usize| {
            // The lower half shows the ground up to about 5 m.
            let at = (SIZE[1] as usize / 2..SIZE[1] as usize).flat_map(|y| (from..to).map(move |x| y * SIZE[0] as usize + x));
            at.clone().filter(|i| bare.hdr[*i] != shots[0].hdr[*i]).count() as f32 / at.count() as f32
        };
        let (left, right) = (changed(0, 260), changed(400, 640));
        println!("{}: {:.1} % of the left and {:.1} % of the right are grass", rig.name, left * 100.0, right * 100.0);
        assert!(left > 0.6 && right < 0.01);
        let draws: Vec<u32> = stage.buffer(&rig, &stage.passes.grass.views[0][0].draws);
        println!("{}: bundles by detail {:?}", rig.name, [draws[1], draws[5], draws[9]]);
        assert!([1, 5, 9].iter().all(|i| draws[*i] > 0 && u64::from(draws[*i]) < ROOM));
        stage.world.grass.clear();
        assert!(stage.shoot(&rig).hdr == bare.hdr, "{}: something of it stays", rig.name);
    });
}
