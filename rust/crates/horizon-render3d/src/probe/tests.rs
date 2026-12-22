use bytemuck::Zeroable;
use glam::{Quat, Vec3};
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::primitives;

use crate::light::tests::{Stage, looking};
use crate::raster::hardware::rig::Rig;
use crate::resources::ViewResources;
use crate::{Settings3D, View3D};

const SIZE: [u32; 2] = [640, 400];

/// A red and a green post stand on a mirror under a dark sky. The floor shows each of them upside down in its own place,
/// and nothing where the ray leaves the screen or meets only the sky.
#[test]
#[ignore = "needs a GPU"]
fn a_floor_mirrors_what_stands_on_it() {
    Rig::each(module_path!(), "a_floor_mirrors_what_stands_on_it", |rig| {
        for taa in [false, true] {
            let camera = looking(Vec3::new(0.0, 1.5, 6.0), Vec3::new(0.0, 0.5, 0.0));
            let settings = Settings3D { gtao: false, bloom: false, taa, ..Default::default() };
            let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, cut: false, settings, ..Default::default() });
            stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ..Zeroable::zeroed() };
            let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
            let unlit = |r: f32, g: f32| GpuMaterial { base_color: [r, g, 0.0, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
            let mirror = GpuMaterial { base_color: [1.0; 4], metallic: 1.0, roughness: 0.0, ..Default::default() };
            stage.place(cube, Vec3::new(0.0, -0.1, 0.0), Quat::IDENTITY, Vec3::new(20.0, 0.2, 12.0), mirror);
            stage.place(cube, Vec3::new(-1.0, 0.5, 0.0), Quat::IDENTITY, Vec3::new(0.5, 1.0, 0.5), unlit(0.8, 0.0));
            stage.place(cube, Vec3::new(1.0, 0.5, 0.0), Quat::IDENTITY, Vec3::new(0.5, 1.0, 0.5), unlit(0.0, 0.8));
            stage.settle(&rig);
            let shot = stage.shoot(&rig);
            let project = |p: Vec3| {
                let clip = crate::view::view_projection(&camera, 1.6, glam::Vec2::ZERO) * (p - camera.position).extend(1.0);
                let at = clip.truncate() / clip.w;
                [((at.x + 1.0) * 320.0) as usize, ((1.0 - at.y) * 200.0) as usize]
            };
            // The mirror image of a point on the front of a post is as far below the floor.
            let seen = |p: Vec3| {
                let [x, y] = project(p);
                shot.hdr[y * 640 + x]
            };
            let (red, green) = (seen(Vec3::new(-1.0, -0.5, 0.25)), seen(Vec3::new(1.0, -0.5, 0.25)));
            let (between, above) = (seen(Vec3::new(0.0, -0.5, 0.25)), seen(Vec3::new(-1.0, -1.3, 0.25)));
            println!("{}, TAA {taa}: red {red:.3}, green {green:.3}, between {between:.3}, above {above:.3}", rig.name);
            assert!(red.distance(Vec3::new(0.8, 0.0, 0.0)) < 0.03 && green.distance(Vec3::new(0.0, 0.8, 0.0)) < 0.03);
            assert!(between.max_element() < 0.01 && above.max_element() < 0.01);
        }
    });
}

/// Without reflections the image is that of the sky alone, and no memory is held for them.
#[test]
#[ignore = "needs a GPU"]
fn reflections_can_be_switched_off() {
    Rig::each(module_path!(), "reflections_can_be_switched_off", |rig| {
        let camera = looking(Vec3::new(0.0, 1.5, 6.0), Vec3::ZERO);
        let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, cut: false, ..Default::default() });
        stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ..Zeroable::zeroed() };
        stage.settle(&rig);
        let width = |targets: &ViewResources| (targets.reflections.texture().width(), targets.nearest.texture().width());
        assert!(width(&stage.targets).0 == SIZE[0] && width(&stage.targets).1 > 1);
        stage.world.views[0].settings.reflections = false;
        stage.shoot(&rig);
        assert_eq!(width(&stage.targets), (1, 1));
    });
}
