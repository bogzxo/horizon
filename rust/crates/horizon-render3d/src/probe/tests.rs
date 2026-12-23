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

/// From a roughness of 0.2 on four pixels share a ray. The picture there is hardly another than just before it, also at the
/// edges of what stands on the floor.
#[test]
#[ignore = "needs a GPU"]
fn rough_floors_share_their_rays() {
    Rig::each(module_path!(), "rough_floors_share_their_rays", |rig| {
        let camera = looking(Vec3::new(0.0, 1.5, 6.0), Vec3::new(0.0, 0.5, 0.0));
        let settings = Settings3D { gtao: false, bloom: false, taa: false, ..Default::default() };
        let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, cut: false, settings, ..Default::default() });
        stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ..Zeroable::zeroed() };
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        let floor = GpuMaterial { base_color: [1.0; 4], metallic: 1.0, roughness: 0.19, ..Default::default() };
        let unlit = GpuMaterial { base_color: [0.8, 0.8, 0.8, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
        stage.place(cube, Vec3::new(0.0, -0.1, 0.0), Quat::IDENTITY, Vec3::new(20.0, 0.2, 12.0), floor);
        for x in -4..5 {
            stage.place(cube, Vec3::new(x as f32 * 0.6, 0.5, 0.0), Quat::from_rotation_y(0.4), Vec3::new(0.2, 1.0, 0.2), unlit);
        }
        stage.settle(&rig);
        let mut seen = |roughness: f32| {
            stage.world.materials[0].roughness = roughness;
            stage.shoot(&rig);
            crate::light::tests::texels(&rig, &stage.targets.reflections)
        };
        // Two steps between roughnesses, of which only the second one also shares.
        let [before, alone, shared] = [0.18, 0.19, 0.21].map(&mut seen);
        let off = |a: &[Vec3], b: &[Vec3]| {
            let mut all: Vec<_> = a.iter().zip(b).filter(|(a, b)| a.x + b.x > 0.0).map(|(a, b)| (a.x - b.x).abs()).collect();
            all.sort_by(f32::total_cmp);
            (all.len(), all.iter().sum::<f32>() / all.len() as f32, all[all.len() * 99 / 100])
        };
        let (own, both) = (off(&before, &alone), off(&alone, &shared));
        println!("{}: {} pixels mirror something, off by {:.4} and {:.4} for 99 of 100, alone {:.4} and {:.4}", rig.name, both.0, both.1, both.2, own.1, own.2);
        assert!(both.0 > 10_000 && both.1 < 0.02 && both.2 < 0.15);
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

/// A mirror ball stands beside the middle of a room whose walls have two colours each. With only a reflection probe, whose
/// picture was taken from the middle, it shows every wall where the ray meets it. A window in the box is the sky's.
#[test]
#[ignore = "needs a GPU"]
fn a_ball_mirrors_the_room_of_its_box() {
    const HALF: Vec3 = Vec3::new(3.0, 2.0, 4.0);
    const SPLIT: f32 = 0.6;
    // Of the wall across an axis, on its near or far side, below or above the split of the next axis.
    let color = |axis: usize, far: bool, above: bool| {
        let mut color = Vec3::splat(if above { 0.15 } else { 0.4 });
        color[axis] = if far { 0.9 } else { 0.6 };
        color
    };
    Rig::each(module_path!(), "a_ball_mirrors_the_room_of_its_box", |rig| {
        let (ball, radius) = (Vec3::new(1.2, -0.5, -1.5), 0.4);
        let camera = looking(Vec3::new(-0.6, 0.3, 0.8), ball);
        let settings = Settings3D { gtao: false, bloom: false, taa: false, reflections: false, ..Default::default() };
        let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, cut: false, settings, ..Default::default() });
        stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ..Zeroable::zeroed() };
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        for (axis, far, above) in (0..12).map(|i| (i / 4, i & 1 == 1, i & 2 == 2)) {
            let next = (axis + 1) % 3;
            let (mut lo, mut hi) = (-HALF - 0.2, HALF + 0.2);
            if far { lo[axis] = HALF[axis] } else { hi[axis] = -HALF[axis] }
            if above { lo[next] = SPLIT } else { hi[next] = SPLIT }
            let [r, g, b] = color(axis, far, above).into();
            let unlit = GpuMaterial { base_color: [r, g, b, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
            stage.place(cube, (lo + hi) * 0.5, Quat::IDENTITY, hi - lo, unlit);
        }
        let round = stage.cook(&primitives::sphere(radius, 256));
        let mirror = GpuMaterial { base_color: [1.0; 4], metallic: 1.0, roughness: 0.0, ..Default::default() };
        stage.place(round, ball, Quat::IDENTITY, Vec3::ONE, mirror);
        stage.settle(&rig);
        let dark = stage.shoot(&rig);

        // The box is turned, and so are its sides, so the room stays the same.
        let turn = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        stage.world.probes.push(crate::ReflectionProbe {
            entity: 1,
            position: Vec3::ZERO,
            rotation: turn,
            half_extent: Vec3::new(HALF.z, HALF.y, HALF.x),
            blend: 0.01,
            priority: 0,
            always: false,
        });
        for _ in 0..80 {
            stage.shoot(&rig);
        }
        assert_eq!(stage.passes.probe.left(), 0, "{}: the picture is still not there", rig.name);
        let shot = stage.shoot(&rig);

        let back = crate::view::view_projection(&camera, 1.6, glam::Vec2::ZERO).inverse();
        let first = |from: Vec3, way: Vec3, center: Vec3, radius: f32| {
            let (b, c) = ((from - center).dot(way), (from - center).length_squared() - radius * radius);
            (b * b > c).then(|| -b - (b * b - c).sqrt()).filter(|t| *t > 0.0)
        };
        let (mut seen, mut off, mut was) = (0, 0, 0.0f32);
        for (i, (light, before)) in shot.hdr.iter().zip(&dark.hdr).enumerate() {
            let ndc = Vec3::new((i % 640) as f32 + 0.5, (i / 640) as f32 + 0.5, 0.0) / Vec3::new(320.0, -200.0, 1.0) + Vec3::new(-1.0, 1.0, 0.5);
            let way = back.project_point3(ndc).normalize();
            let Some(far) = first(camera.position, way, ball, radius) else { continue };
            let p = camera.position + way * far;
            let n = (p - ball) / radius;
            if n.dot(-way) < 0.25 {
                continue;
            }
            let mirrored = way - n * 2.0 * way.dot(n);
            let walls = (HALF * mirrored.signum() - p) / mirrored;
            let hit = p + mirrored * walls.min_element();
            // The ball stands in the picture too, and its edge.
            if first(Vec3::ZERO, hit.normalize(), ball, radius * 1.15).is_some() {
                continue;
            }
            let axis = (0..3).find(|a| walls[*a] == walls.min_element()).unwrap();
            let want = color(axis, mirrored[axis] > 0.0, hit[(axis + 1) % 3] > SPLIT);
            seen += 1;
            off += u32::from(light.distance(want) > 0.05);
            was = was.max(before.max_element());
        }
        println!("{}: {off} of {seen} pixels show another wall, without the box at most {was:.3}", rig.name);
        assert!(seen > 4_000 && was < 0.01, "{}", rig.name);
        assert!((off as f32) < seen as f32 * 0.04, "{}: {off} of {seen} pixels", rig.name);
    });
}
