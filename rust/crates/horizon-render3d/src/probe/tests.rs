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

/// Where the mirror image of a post ends on a dull floor, the light changes over some pixels and not from one to the next, or the bumps
/// of wood would give it teeth. A polished floor keeps the sharp line.
#[test]
#[ignore = "needs a GPU"]
fn a_dull_floor_has_no_sharp_mirror_images() {
    Rig::each(module_path!(), "a_dull_floor_has_no_sharp_mirror_images", |rig| {
        let steps = [0.0, 0.27].map(|roughness| {
            let camera = looking(Vec3::new(0.0, 1.5, 6.0), Vec3::new(0.0, 0.5, 0.0));
            let settings = Settings3D { gtao: false, bloom: false, taa: false, ..Default::default() };
            let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, cut: false, settings, ..Default::default() });
            stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ..Zeroable::zeroed() };
            let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
            let red = GpuMaterial { base_color: [0.8, 0.0, 0.0, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
            let floor = GpuMaterial { base_color: [1.0; 4], metallic: 1.0, roughness, ..Default::default() };
            stage.place(cube, Vec3::new(0.0, -0.1, 0.0), Quat::IDENTITY, Vec3::new(20.0, 0.2, 12.0), floor);
            stage.place(cube, Vec3::new(0.0, 0.5, 0.0), Quat::IDENTITY, Vec3::new(0.5, 1.0, 0.5), red);
            stage.settle(&rig);
            let shot = stage.shoot(&rig);
            // Close below the foot of the post, where even a dull floor mirrors it sharply.
            let matrix = crate::view::view_projection(&camera, 1.6, glam::Vec2::ZERO);
            let clip = matrix * (Vec3::new(0.0, -0.08, 0.25) - camera.position).extend(1.0);
            let row = ((1.0 - clip.y / clip.w) * 200.0) as usize * 640;
            let row = &shot.hdr[row..row + 640];
            let most = row.iter().map(|light| light.x).fold(0.0, f32::max);
            let step = row.windows(2).map(|pair| (pair[0].x - pair[1].x).abs()).fold(0.0, f32::max);
            println!("{}, roughness {roughness}: {most} at most, {step} from one pixel to the next", rig.name);
            assert!(most > 0.3);
            step / most
        });
        assert!(steps[0] > 0.8 && steps[1] < 0.5, "{steps:?}");
    });
}

/// Above the mirror image of a post the rays of a dull floor find nothing but the sky, so its upper end was a line. It fades out over some
/// pixels, and the floor doesn't mirror less of the post for it.
#[test]
#[ignore = "needs a GPU"]
fn a_mirror_image_on_a_dull_floor_ends_softly() {
    Rig::each(module_path!(), "a_mirror_image_on_a_dull_floor_ends_softly", |rig| {
        let [sharp, soft, wet, wet_soft] = [("soft_reflections=0", 0.3), ("soft_reflections=1", 0.3), ("soft_reflections=0", 0.2), ("soft_reflections=1", 0.2)].map(|(way, dull)| {
            crate::trial::set(way).unwrap();
            let camera = looking(Vec3::new(0.0, 1.5, 6.0), Vec3::new(0.0, 0.5, 0.0));
            let settings = Settings3D { gtao: false, bloom: false, taa: false, ..Default::default() };
            let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, cut: false, settings, ..Default::default() });
            stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ..Zeroable::zeroed() };
            let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
            let red = GpuMaterial { base_color: [0.8, 0.0, 0.0, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
            let floor = GpuMaterial { base_color: [1.0; 4], metallic: 1.0, roughness: dull, ..Default::default() };
            stage.place(cube, Vec3::new(0.0, -0.1, 0.0), Quat::IDENTITY, Vec3::new(20.0, 0.2, 12.0), floor);
            stage.place(cube, Vec3::new(0.0, 0.5, 0.0), Quat::IDENTITY, Vec3::new(0.5, 1.0, 0.5), red);
            stage.settle(&rig);
            let shot = stage.shoot(&rig);
            // Down over the floor through the middle of the post, from its foot to far past the end of its mirror image.
            let matrix = crate::view::view_projection(&camera, 1.6, glam::Vec2::ZERO);
            let row = |y: f32| {
                let clip = matrix * (Vec3::new(0.0, y, 0.25) - camera.position).extend(1.0);
                ((1.0 - clip.y / clip.w) * 200.0) as usize
            };
            let column: Vec<f32> = (row(-0.1)..row(-1.4)).map(|y| shot.hdr[y * 640 + 320].x).collect();
            let step = column.windows(2).map(|pair| (pair[0] - pair[1]).abs()).fold(0.0, f32::max);
            [step, column.iter().sum::<f32>()]
        });
        crate::trial::set("").unwrap();
        println!("{}: from one pixel to the next at most {} with sharp edges and {} with soft ones, of all light {} and {}", rig.name, sharp[0], soft[0], sharp[1], soft[1]);
        assert!(soft[0] < 0.6 * sharp[0], "the edge is still a line");
        assert_eq!(wet, wet_soft, "what is as smooth as wet stone mirrors something else");
        assert!((soft[1] / sharp[1] - 1.0).abs() < 0.05, "the floor mirrors another amount of light");
    });
}

/// A red post that stood in front of a green wall has gone to the other side. The last frame still shows it where the wall
/// can be seen now, and the floor must not mirror red there. It mirrors the rest of the wall, and the post in its new place.
#[test]
#[ignore = "needs a GPU"]
fn a_mirror_forgets_what_has_gone_from_in_front_of_things() {
    Rig::each(module_path!(), "a_mirror_forgets_what_has_gone_from_in_front_of_things", |rig| {
        for taa in [false, true] {
            let camera = looking(Vec3::new(0.0, 1.5, 6.0), Vec3::new(0.0, 0.5, 0.0));
            let settings = Settings3D { gtao: false, bloom: false, taa, ..Default::default() };
            let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, cut: false, settings, ..Default::default() });
            stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ..Zeroable::zeroed() };
            let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
            let unlit = |r: f32, g: f32| GpuMaterial { base_color: [r, g, 0.0, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
            let mirror = GpuMaterial { base_color: [1.0; 4], metallic: 1.0, roughness: 0.0, ..Default::default() };
            stage.place(cube, Vec3::new(0.0, -0.1, 0.0), Quat::IDENTITY, Vec3::new(20.0, 0.2, 12.0), mirror);
            stage.place(cube, Vec3::new(0.0, 2.0, -3.0), Quat::IDENTITY, Vec3::new(20.0, 4.0, 0.2), unlit(0.0, 0.8));
            let post = stage.world.instances.len();
            stage.place(cube, Vec3::new(-1.0, 0.5, 0.0), Quat::IDENTITY, Vec3::new(0.5, 1.0, 0.5), unlit(0.8, 0.0));
            stage.settle(&rig);
            stage.shoot(&rig);
            let instance = &mut stage.world.instances[post];
            instance.prev_world = instance.world;
            instance.world[0][3] += 2.0;
            stage.world.moved.push(post as u32..post as u32 + 1);
            stage.world.epoch += 1;
            let shot = stage.shoot(&rig);

            let matrix = crate::view::view_projection(&camera, 1.6, glam::Vec2::ZERO);
            let project = |p: Vec3| {
                let clip = matrix * (p - camera.position).extend(1.0);
                let at = clip.truncate() / clip.w;
                Vec3::new((at.x + 1.0) * 320.0, (1.0 - at.y) * 200.0, 0.0)
            };
            // Points of the wall that the post hid, by its front. What the floor mirrors of them lies as far below it.
            let (mut red, mut hidden, mut green, mut open) = (0, 0, 0, 0);
            for (x, y) in (0..200).flat_map(|x| (0..40).map(move |y| (-4.0 + 0.04 * x as f32, 0.1 + 0.05 * y as f32))) {
                let there = Vec3::new(x, y, -2.9);
                let through = camera.position + (there - camera.position) * ((6.0 - 0.25) / 8.9);
                // How far the line of sight stays from the sides of the post, in front of which it stood and stands.
                let beside = |post: f32| ((through.x - post).abs() - 0.25).max(through.y - 1.0);
                let floor = project(Vec3::new(x, -y, -2.9));
                let mirrored = camera.position + (Vec3::new(x, -y, -2.9) - camera.position) * ((6.0 - 0.25) / 8.9);
                if floor.x < 0.0 || floor.x >= 640.0 || floor.y >= 400.0 || ((mirrored.x - 1.0).abs() < 0.6 && mirrored.y > -1.2) {
                    continue;
                }
                let light = shot.hdr[floor.y as usize * 640 + floor.x as usize];
                if beside(-1.0) < -0.05 {
                    hidden += 1;
                    red += u32::from(light.x > 0.05);
                } else if beside(-1.0) > 0.3 && beside(1.0) > 0.3 {
                    open += 1;
                    green += u32::from(light.distance(Vec3::new(0.0, 0.8, 0.0)) < 0.05);
                }
            }
            println!("{}, TAA {taa}: {red} of {hidden} places mirror the post that has gone, {green} of {open} the wall beside it", rig.name);
            assert!(hidden > 50 && open > 500);
            assert!(red == 0 && green as f32 > 0.95 * open as f32, "{}", rig.name);
        }
    });
}

/// A mirror stands at a flat angle in front of a green wall and goes sideways. Beside its far edge it mirrors the part of the
/// wall that it hid itself a frame ago, and has to show green there as well, or things lose their sheen on one side while
/// they or the camera move.
#[test]
#[ignore = "needs a GPU"]
fn a_moving_mirror_keeps_the_wall_beside_its_edge() {
    Rig::each(module_path!(), "a_moving_mirror_keeps_the_wall_beside_its_edge", |rig| {
        // To the right it uncovers what it mirrors, to the left it doesn't.
        for step in [0.3, 0.15, -0.15] {
            let camera = looking(Vec3::new(0.0, 1.0, 6.0), Vec3::new(0.0, 1.0, 0.0));
            let settings = Settings3D { gtao: false, bloom: false, taa: false, ..Default::default() };
            let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, cut: false, settings, ..Default::default() });
            stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ..Zeroable::zeroed() };
            let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
            let wall = GpuMaterial { base_color: [0.0, 0.8, 0.0, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
            let mirror = GpuMaterial { base_color: [1.0; 4], metallic: 1.0, roughness: 0.0, ..Default::default() };
            stage.place(cube, Vec3::new(0.0, 1.0, 0.0), Quat::IDENTITY, Vec3::new(20.0, 12.0, 0.2), wall);
            let plate = stage.world.instances.len();
            stage.place(cube, Vec3::new(0.6, 1.0, 2.5), Quat::IDENTITY, Vec3::new(0.02, 2.0, 3.6), mirror);
            stage.settle(&rig);
            stage.shoot(&rig);
            let mut go = |by: f32| {
                let instance = &mut stage.world.instances[plate];
                instance.prev_world = instance.world;
                instance.world[0][3] += by;
                stage.world.moved = vec![plate as u32..plate as u32 + 1];
                stage.world.epoch += 1;
                stage.shoot(&rig)
            };
            let moving = go(step);
            go(0.0);
            let still = go(0.0);
            let back = crate::view::view_projection(&camera, 1.6, glam::Vec2::ZERO).inverse();
            let (mut green, mut lost) = (0, 0);
            for (i, (moving, still)) in moving.hdr.iter().zip(&still.hdr).enumerate() {
                let ndc = Vec3::new((i % 640) as f32 + 0.5, (i / 640) as f32 + 0.5, 0.0) / Vec3::new(320.0, -200.0, 1.0) + Vec3::new(-1.0, 1.0, 0.5);
                let way = back.project_point3(ndc).normalize();
                // Where the pixel looks at the side of the mirror that faces the middle, without those on its edges.
                let at = camera.position + way * ((0.59 + step) / way.x);
                if way.x > 0.0 && (0.75..4.25).contains(&at.z) && (at.y - 1.0).abs() < 0.95 && still.y > 0.3 {
                    green += 1;
                    lost += u32::from(moving.y < 0.5 * still.y);
                }
            }
            println!("{}, {step} m: {lost} of {green} pixels of the mirror lost the wall", rig.name);
            assert!(green > 300, "{}: {green}", rig.name);
            assert!((lost as f32) < 0.03 * green as f32, "{}, {step} m: {lost} of {green}", rig.name);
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
