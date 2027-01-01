use std::sync::Arc;

use bytemuck::Zeroable;
use glam::Mat4;
use glam::IVec2;
use horizon_nanite::mesh3d::primitives;
use horizon_nature::{Hollow, RippleTile, Ripples};

use super::*;
use crate::cover::Cover;
use crate::light::tests::{Shot, Stage, looking};
use crate::particles::{Emitter, Look};
use crate::raster::hardware::rig::Rig;
use crate::{Camera, Settings3D, Weather3D};

const SIZE: [u32; 2] = [320, 200];

fn lake(size: Vec3, waves: Option<WaveTable>) -> Water {
    Water { size, waves: waves.map(Arc::new), ..Default::default() }
}

#[test]
fn a_river_can_arrive_after_its_lake_without_another_pipeline() {
    let mut world = RenderWorld3D::default();
    assert_eq!(Needs::at_load(&world, false), None);
    world.streams_water = true;
    let expected = Needs { rivers: true, plants: crate::trial::PLANT_SHADOWS.on() };
    assert_eq!(Needs::at_load(&world, false), Some(expected));
    world.waters.push(Water::default());
    assert_eq!(Needs::of(&world, false), expected);
    assert_eq!(Needs::of(&world, true), expected);
    world.clear();
    assert_eq!(Needs::at_load(&world, false), None);
    world.waters.push(Water::default());
    assert_eq!(Needs::at_load(&world, false), Some(Needs { rivers: false, plants: false }));
}

#[test]
fn rings_fit_together_and_cover_the_water() {
    for (size, eye) in [
        (Vec3::new(400.0, 9.0, 300.0), Vec3::new(13.37, 1.7, -4.2)),
        (Vec3::new(6.0, 2.0, 4.0), Vec3::new(0.3, 1.7, 5.0)),
        (Vec3::new(10_000.0, 50.0, 10_000.0), Vec3::new(-4_321.1, 300.0, 77.7)),
        (Vec3::new(400.0, 9.0, 300.0), Vec3::new(900.0, 40.0, 20.0)),
    ] {
        let mut all = vec![];
        rings(&lake(size, None), 0, eye, &mut all);
        assert!(!all.is_empty() && all.len() < 16, "{} rings", all.len());
        let square = |ring: &GpuRing| [Vec2::from(ring.corner), Vec2::from(ring.corner) + SQUARES * ring.side];
        let half = Vec2::new(size.x, size.z) * 0.5;
        for pair in all.windows(2) {
            let ([from, to], [outer_from, outer_to]) = (square(&pair[0]), square(&pair[1]));
            assert_eq!([Vec2::from(pair[1].hole_from), Vec2::from(pair[1].hole_to)], [from, to]);
            assert_eq!(pair[1].side, 2.0 * pair[0].side);
            // Its border lies on lines of the next one, and within it.
            for border in [from - outer_from, to - outer_from] {
                assert!((border / pair[1].side).fract().abs().max_element() < 1.0e-3, "{border} between lines");
            }
            assert!(from.cmpge(outer_from).all() && to.cmple(outer_to).all());
        }
        let [from, to] = square(all.last().unwrap());
        assert!(from.cmple(-half).all() && to.cmpge(half).all(), "{from} to {to} leaves some of {size} out");
        // A ring that isn't in the list has no water in it, so the first has a hole only where there is none.
        if all[0].hole_from[0] < f32::MAX {
            let [a, b] = [Vec2::from(all[0].hole_from), Vec2::from(all[0].hole_to)];
            assert!(a.cmpge(half).any() || b.cmple(-half).any(), "a hole at {a} to {b}");
        }
    }
}

#[test]
fn swell_does_not_fold_and_every_place_has_one_at_rest() {
    for (metres, highest) in [(24.0, 0.3), (24.0, 1.5), (60.0, 1.0), (6.0, 0.05)] {
        for seconds in [0.0, 1.3, 77.0] {
            let table = swell(metres, highest, seconds, 0.02);
            assert!(table.folds() < 0.7, "{metres} m with {highest} m changes by {} a metre", table.folds());
            assert!((0.5 * highest..1.6 * highest).contains(&table.highest), "{} for {highest}", table.highest);
            for i in 0..POINTS * POINTS {
                let rest = Vec2::new((i % POINTS) as f32, (i / POINTS) as f32) * metres / POINTS as f32;
                let by = table.now[i];
                let (q, height) = table.at_rest(rest + Vec2::new(by.x, by.z), 1.0);
                assert!(q.distance(rest) < 2.0e-3 * metres && (height - by.y).abs() < 2.0e-3 * metres, "point {i}: {q} for {rest}");
            }
        }
    }
}

#[test]
fn a_table_knows_its_slopes_and_what_is_lost_in_its_levels() {
    let (metres, height) = (16.0, 0.2);
    let k = std::f32::consts::TAU / metres * 2.0;
    let points: Box<[Vec3]> =
        (0..POINTS * POINTS).map(|i| Vec3::new(0.0, height * (k * (i % POINTS) as f32 * metres / POINTS as f32).sin(), 0.0)).collect();
    let table = WaveTable::new(1, metres, points.clone(), points);
    let baked = table::bake(&table, 0.5);
    for (i, [x, z, square, bend]) in baked.slopes[0].iter().enumerate() {
        let (sin, cos) = (k * (i % POINTS) as f32 * metres / POINTS as f32).sin_cos();
        assert!((x - height * k * cos).abs() < 2.0e-3 && z.abs() < 1.0e-6, "slope {x} {z} at {i}");
        assert!((square - x * x).abs() < 1.0e-5 && (bend + height * k * k * sin).abs() < 2.0e-3, "{square}, {bend} at {i}");
    }
    // At a single texel no slope is left, and all of it is roughness.
    let [x, z, square, _] = baked.slopes[LEVELS - 1][0];
    let mean = height * height * k * k * 0.5;
    assert!(x.abs() < 1.0e-5 && z.abs() < 1.0e-5 && (square / mean - 1.0).abs() < 0.02, "{square} for {mean}");
    assert!((table.slope / (mean * 0.5).sqrt() - 1.0).abs() < 0.02);
    assert_eq!(baked.moved.iter().map(Vec::len).collect::<Vec<_>>(), [4096, 1024, 256, 64, 16, 4, 1]);
}

/// Two views in a frame, each over a lake of its own. The second must not write its waves over those of the first.
#[test]
fn no_view_takes_the_waves_of_another() {
    let mut tables = Tables::default();
    for frame in 0..4 {
        let [first, second] = [(1, frame, 0), (2, frame, 0)];
        tables.begin();
        tables.keep(|held| held == first);
        let (at, is_new) = tables.place_of(first).unwrap();
        assert!(is_new, "waves of another tick");
        tables.keep(|held| held == second);
        let (other, _) = tables.place_of(second).unwrap();
        assert!(at != other, "both in {at}");
        assert_eq!((tables.place_of(first), tables.place_of(second)), (Some((at, false)), Some((other, false))));
    }
    // The first that a new frame needs doesn't push out what a later one still has.
    tables.begin();
    tables.keep(|held| held == (2, 3, 0));
    let (at, _) = tables.place_of((3, 4, 0)).unwrap();
    assert!(tables.place_of((2, 3, 0)).is_some_and(|(other, is_new)| other != at && !is_new));
    // More than there are places lie still, and the next frame has room again.
    tables.begin();
    let places: Vec<_> = (10..19).map(|waves| tables.place_of((waves, 0, 0))).collect();
    assert!(places[..WAVE_TABLES].iter().all(Option::is_some) && places[WAVE_TABLES].is_none());
    tables.begin();
    assert!(tables.place_of((18, 0, 0)).is_some());
}

/// Under a grey sky of 1, over a ground without light of its own that sends out `ground`.
fn stage(rig: &Rig, camera: Camera, ground: f32, down: f32) -> Stage {
    let settings = Settings3D { bloom: false, reflections: false, gtao: false, ..Default::default() };
    let mut stage = Stage::new(rig, View3D { extent: SIZE, camera, previous: camera, settings, ..Default::default() });
    stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ambient: [1.0; 3], ..Zeroable::zeroed() };
    let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
    let material = GpuMaterial { base_color: [ground, ground, ground, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
    stage.place(cube, Vec3::new(0.0, -down - 0.5, 0.0), Quat::IDENTITY, Vec3::new(300.0, 1.0, 300.0), material);
    stage
}

/// The place that a pixel of the last frame shows at `depth`.
fn place(stage: &Stage, pixel: usize, depth: f32) -> Vec3 {
    let view = crate::view::gpu_view(&stage.world.views[0], &crate::view::ViewInputs { size: SIZE, ..Default::default() });
    let [x, y] = [pixel % SIZE[0] as usize, pixel / SIZE[0] as usize].map(|v| v as f32 + 0.5);
    let ndc = Vec3::new(x / SIZE[0] as f32 * 2.0 - 1.0, 1.0 - y / SIZE[1] as f32 * 2.0, depth);
    let to_world = Mat4::from_cols_array_2d(&view.inv_view_proj);
    to_world.project_point3(ndc) + stage.world.views[0].camera.position
}

/// The depth of the surface alone.
fn surface(rig: &Rig, stage: &Stage) -> Vec<f32> {
    let (_, depth) = stage.passes.water.nearest(0).expect("no water was drawn");
    let encoder = rig.device.encoder("read back");
    let words = rig.read(encoder, &[(depth.texture(), horizon_gpu::TextureAspect::DepthOnly, 1)]).remove(0);
    words.into_iter().map(f32::from_bits).collect()
}

#[test]
fn waves_fade_before_losing_a_layer() {
    for distance in [3.0, 8.0, 15.0, 24.0] {
        let from = wave_blend(distance, Some(distance + 2.0), 0);
        let near = wave_blend(distance, Some(distance + 0.1), 0);
        assert!(from > near && near > 0.0);
        assert_eq!(wave_blend(distance, Some(distance), 0), 0.0);
        assert_eq!(wave_blend(distance, Some(distance - 0.1), NO_WAVES), 0.0);
        assert_eq!(wave_blend(distance, None, 0), 1.0);
    }
}

#[test]
#[ignore = "needs a GPU"]
fn sixty_four_surfaces_in_one_view() {
    Rig::each(module_path!(), "sixty_four_surfaces_in_one_view", |rig| {
        let eye = Vec3::new(0.0, 44.0, 0.1);
        let mut scene = stage(&rig, looking(eye, Vec3::ZERO), 0.5, 1.0);
        for i in 0..64 {
            let p = Vec3::new((i % 8) as f32 - 3.5, 0.0, (i / 8) as f32 - 3.5) * 3.0;
            scene.world.waters.push(Water { position: p, ..lake(Vec3::new(2.5, 1.0, 2.5), None) });
        }
        scene.settle(&rig);
        scene.shoot(&rig);
        let stats = scene.passes.water.stats;
        assert_eq!((stats.visible, stats.omitted), (64, 0));
        let mut seen = [false; 64];
        for (i, z) in surface(&rig, &scene).into_iter().enumerate() {
            if z <= 0.0 {
                continue;
            }
            let hit = place(&scene, i, z);
            let x = (hit.x / 3.0 + 4.0).floor() as usize;
            let y = (hit.z / 3.0 + 4.0).floor() as usize;
            if x < 8 && y < 8 {
                seen[y * 8 + x] = true;
            }
        }
        assert!(seen.into_iter().all(|b| b));
    });
}

/// A world without water makes none of it, and one whose water is out of view gives the same picture to the bit.
#[test]
#[ignore = "needs a GPU"]
fn a_world_without_water_pays_nothing_for_it() {
    Rig::each(module_path!(), "a_world_without_water_pays_nothing_for_it", |rig| {
        let camera = looking(Vec3::new(0.0, 3.0, 6.0), Vec3::ZERO);
        let mut shots = vec![];
        for with in [false, true] {
            let mut stage = stage(&rig, camera, 0.5, 1.0);
            if with {
                let away = Vec3::new(0.0, 0.0, 90.0);
                stage.world.waters.push(Water { position: away, ..lake(Vec3::new(20.0, 1.0, 20.0), None) });
            }
            stage.settle(&rig);
            assert!(stage.passes.water.is_made() == with, "{}: made without any water", rig.name);
            shots.push(stage.shoot(&rig).hdr);
        }
        assert!(shots[0] == shots[1], "{}: water out of view changes the picture", rig.name);
    });
}

/// Calm water shows the ground with what the way takes from it, and mirrors the sky by the law of Fresnel.
#[test]
#[ignore = "needs a GPU"]
fn calm_water_shows_the_ground_and_mirrors_the_sky() {
    Rig::each(module_path!(), "calm_water_shows_the_ground_and_mirrors_the_sky", |rig| {
        for (eye, what) in
            [(Vec3::new(0.0, 6.0, 0.3), "from above"), (Vec3::new(0.0, 2.0, 7.0), "aslant"), (Vec3::new(0.0, 0.5, 8.0), "along it")]
        {
            let (ground, down) = (4.0, 0.6);
            let mut stage = stage(&rig, looking(eye, Vec3::ZERO), ground, down);
            let water = Water { foam: 0.0, ..lake(Vec3::new(200.0, 0.6, 200.0), None) };
            let gpu = gpu_water(&water, eye, NO_WAVES);
            stage.world.waters.push(water);
            stage.settle(&rig);
            let shot: Shot = stage.shoot(&rig);
            let depth = surface(&rig, &stage);
            let pixel = (SIZE[1] / 2 * SIZE[0] + SIZE[0] / 2) as usize;
            let p = place(&stage, pixel, depth[pixel]);
            assert!(p.y.abs() < 5.0e-3, "{}, {what}: the surface at {p}", rig.name);
            let cos = (eye - p).normalize().y;
            let bent = (1.0 - (1.0 - cos * cos) / (1.333 * 1.333)).sqrt();
            let mirrors = {
                let (s, t) = ((cos - 1.333 * bent) / (cos + 1.333 * bent), (1.333 * cos - bent) / (1.333 * cos + bent));
                (s * s + t * t) * 0.5
            };
            let taken = Vec3::from(gpu.taken);
            let way = down / bent;
            let passes = (-taken * (way + down)).map(f32::exp);
            // Light from everywhere that falls on it is as bright as the sky, so what deep water sends back by itself is its colour,
            // and shallow water less of it.
            let own = Vec3::from(gpu.color) * (Vec3::ONE - (-taken * way * 2.0).map(f32::exp)).powf(2.0);
            let want = (passes * ground + own) * (1.0 - mirrors) + mirrors;
            let is = shot.hdr[pixel];
            println!("{}, {what}: {is:.3}, expected {want:.3}, mirrors {mirrors:.3}", rig.name);
            // The engine's Fresnel is Schlick's, which is off by up to 0.04 where one looks along the surface.
            let limit = 0.03 * want + (want - 1.0).abs() * 0.05;
            assert!((is - want).abs().cmple(limit + 0.01).all(), "{}, {what}", rig.name);
        }
    });
}

/// The surface that is drawn is the one that whatever floats on it asks for.
#[test]
#[ignore = "needs a GPU"]
fn the_surface_is_where_the_table_has_it() {
    Rig::each(module_path!(), "the_surface_is_where_the_table_has_it", |rig| {
        let eye = Vec3::new(3.0, 4.0, 9.0);
        let mut stage = stage(&rig, looking(eye, Vec3::new(3.0, 0.0, 0.0)), 0.2, 5.0);
        let table = swell(24.0, 0.4, 3.7, 0.02);
        let (share, turn) = (0.3, 0.7);
        stage.world.waters.push(Water { share, turn, ..lake(Vec3::new(120.0, 5.0, 90.0), Some(table.clone())) });
        stage.settle(&rig);
        stage.shoot(&rig);
        let depth = surface(&rig, &stage);
        let (mut near, mut most, mut count, mut heights) = (0.0f32, 0.0f32, 0, [f32::MAX, f32::MIN]);
        for (pixel, depth) in depth.iter().enumerate().filter(|(_, depth)| **depth > 0.0) {
            let p = place(&stage, pixel, *depth);
            if p.distance(eye) > 12.0 {
                continue;
            }
            let local = into_water(turn, p);
            let (_, height) = table.at_rest(Vec2::new(local.x, local.z), share);
            let off = (local.y - height).abs();
            most = most.max(off);
            if p.distance(eye) < 7.0 {
                near = near.max(off);
            }
            heights = [heights[0].min(height), heights[1].max(height)];
            count += 1;
        }
        println!("{}: {count} pixels from {heights:?}, off by {near:.4} m at most within 7 m and {most:.4} m within 12 m", rig.name);
        assert!(count > 5_000 && heights[1] - heights[0] > 0.2, "{}: too little to see", rig.name);
        // A triangle leaves out what the table bends within it. Near the eye a square is 0.25 m wide at rest, and by calculation the
        // mesh of these waves is off by 1.0 cm there. From 8 m on it is 0.5 m wide, and off by 3.3 cm.
        assert!(near > 0.0 && near < 0.012 && most < 0.035, "{}: off by {near} m close by and {most} m further away", rig.name);
    });
}

/// From below the ground gets darker with the way through the water, and from above it no pixel is in it.
#[test]
#[ignore = "needs a GPU"]
fn an_eye_in_the_water_sees_through_it() {
    Rig::each(module_path!(), "an_eye_in_the_water_sees_through_it", |rig| {
        let (ground, depth) = (4.0, 3.0);
        for (height, inside) in [(-1.0, true), (0.2, false)] {
            let eye = Vec3::new(0.0, height, 0.0);
            let mut stage = stage(&rig, looking(eye, Vec3::new(0.0, -depth, -2.0)), ground, depth);
            let water = Water { foam: 0.0, ..lake(Vec3::new(40.0, depth, 40.0), None) };
            assert!(may_be_in(&water, Vec3::new(0.0, -1.0, 19.0), 0.05) && !may_be_in(&water, Vec3::new(0.0, -1.0, 21.0), 0.05));
            let gpu = gpu_water(&water, eye, NO_WAVES);
            stage.world.waters.push(water);
            stage.settle(&rig);
            let shot = stage.shoot(&rig);
            let pixel = (SIZE[1] / 2 * SIZE[0] + SIZE[0] / 2) as usize;
            let p = place(&stage, pixel, shot.depth[pixel]);
            let taken = Vec3::from(gpu.taken);
            let left = |way: f32| (-taken * way).map(f32::exp);
            let is = shot.hdr[pixel];
            let way = p.distance(eye);
            let want = left(depth) * ground * left(way) + Vec3::from(gpu.color) * left(-height) * (Vec3::ONE - left(way));
            println!("{}, eye at {height} m: {is:.3}, below the surface {want:.3} is expected", rig.name);
            let agrees = (is - want).abs().cmple(0.03 * want + 0.01).all();
            assert!(agrees == inside, "{}", rig.name);
        }
    });
}

/// A ring that the tick has made is seen where it is, goes out at about the speed of real ones, and is gone later.
#[test]
#[ignore = "needs a GPU"]
fn a_ring_runs_over_a_pool_and_goes_out() {
    Rig::each(module_path!(), "a_ring_runs_over_a_pool_and_goes_out", |rig| {
        let mut stage = stage(&rig, looking(Vec3::new(0.0, 7.0, 4.0), Vec3::ZERO), 0.2, 2.0);
        // A sky that is the same everywhere shows no slope, but the ground seen through it moves, and so does what it mirrors.
        let post = stage.cook(&primitives::cuboid(Vec3::ONE));
        for x in -8..=8 {
            let white = GpuMaterial { base_color: [2.0, 2.0, 2.0, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
            stage.place(post, Vec3::new(x as f32 * 0.6, -1.99, 0.0), Quat::IDENTITY, Vec3::new(0.3, 0.1, 12.0), white);
        }
        let size = Vec3::new(8.0, 2.0, 6.0);
        stage.world.waters.push(Water { foam: 0.0, clear: 50.0, ..lake(size, None) });
        stage.settle(&rig);
        let calm = stage.shoot(&rig);
        let depth = surface(&rig, &stage);
        let water: Vec<_> = depth
            .iter()
            .enumerate()
            .filter(|(_, depth)| **depth > 0.0)
            .map(|(pixel, depth)| (pixel, place(&stage, pixel, *depth)))
            .collect();
        let (mut ripples, id) = (Ripples::default(), horizon_scene::World::new().spawn("Pool"));
        let deep = |_, place: Vec2| (place.abs().cmple(Vec2::new(4.0, 3.0)).all()).then_some(2.0);
        let mut go_on = |seconds: f64, hollows: Vec<Hollow>| {
            ripples.go_on(seconds, deep);
            hollows.iter().for_each(|hollow| ripples.press(id, hollow, deep));
            stage.world.epoch += 1;
            stage.world.seconds = seconds;
            let patch = |tile: &RippleTile| Patch { at: IVec2::new(tile.key.x, tile.key.z), heights: tile.off_rest().collect() };
            stage.world.ripples = ripples.tiles().iter().map(patch).collect();
            let shot = stage.shoot(&rig);
            // The furthest that anything differs, and the most by which it does.
            water.iter().fold((0.0f32, 0.0f32), |(far, most), (pixel, p)| {
                let differs = (shot.hdr[*pixel] - calm.hdr[*pixel]).abs().max_element();
                (if differs > 0.01 { far.max(p.length()) } else { far }, most.max(differs))
            })
        };
        assert!(go_on(1.0, vec![]).1 < 0.005, "{}: it moves by itself", rig.name);
        go_on(1.02, vec![Hollow { place: Vec2::ZERO, size: 0.4, depth: 0.15 }]);
        let mut reach = vec![];
        for frame in 1..=60 {
            let (far, most) = go_on(1.02 + f64::from(frame) / 60.0, vec![]);
            if frame % 15 == 0 {
                println!("{}: after {:.2} s it reaches {far:.2} m, {most:.3} at most", rig.name, f64::from(frame) / 60.0);
                reach.push(far);
            }
        }
        // What falls in presses the surface down as far as three times its size. From there a ring goes on by 1.7 m in a second, and a
        // cell of 0.25 m or two may lean beside it. After that it meets the walls.
        let end = |seconds: f32| 3.0 * 0.4 + 1.72 * seconds + 2.0 * 0.25;
        assert!(reach[0] > 0.2 && reach.windows(2).all(|two| two[1] > two[0]), "{}: {reach:?}", rig.name);
        assert!((1..).zip(&reach).all(|(quarter, far)| *far < end(quarter as f32 * 0.25)), "{}: {reach:?} is too far", rig.name);
        let fast = (reach[3] - reach[0]) / 0.75;
        assert!((1.2..1.9).contains(&fast), "{}: {fast} m a second", rig.name);
        for frame in 61..=1800 {
            go_on(1.02 + f64::from(frame) / 60.0, vec![]);
        }
        assert!(go_on(32.0, vec![]).1 < 0.005, "{}: it never ends", rig.name);
    });
}

/// Rain moves the surface from moment to moment, more of it the harder it rains, and leaves the picture as bright as it was. Below
/// a roof the surface stays calm.
#[test]
#[ignore = "needs a GPU"]
fn rain_makes_rings_on_a_lake() {
    Rig::each(module_path!(), "rain_makes_rings_on_a_lake", |rig| {
        let mut stage = stage(&rig, looking(Vec3::new(0.0, 2.0, 1.5), Vec3::ZERO), 0.2, 2.0);
        // What lies below has stripes, so that a surface that leans shows another place of them.
        let post = stage.cook(&primitives::cuboid(Vec3::ONE));
        for x in -12..=12 {
            let white = GpuMaterial { base_color: [2.0, 2.0, 2.0, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
            stage.place(post, Vec3::new(x as f32 * 0.3, -1.99, 0.0), Quat::IDENTITY, Vec3::new(0.15, 0.1, 12.0), white);
        }
        stage.world.waters.push(Water { foam: 0.0, clear: 50.0, ..lake(Vec3::new(40.0, 2.0, 40.0), None) });
        // One over all that lies to the right of the middle.
        let mut roof = Cover::default();
        roof.follow(Vec2::ZERO);
        while let Some(cell) = roof.next_cell() {
            roof.tell(cell, (cell.place().x > 0.0).then_some(3.0));
        }
        let roof = Arc::new(roof);
        let mut cover = None;
        let mut shoot = |rain: f32, seconds: f64, cover: &Option<Arc<Cover>>| {
            stage.world.weather = Some(Weather3D { rain, seconds, cover: cover.clone(), ..Default::default() });
            stage.settle(&rig);
            stage.shoot(&rig).hdr
        };
        let calm = shoot(0.0, 1.0, &cover);
        let others = |hdr: &[Vec3]| hdr.iter().zip(&calm).filter(|(a, b)| (**a - **b).abs().max_element() > 0.02).count();
        assert_eq!(others(&shoot(0.0, 7.0, &cover)), 0, "{}: it moves without rain", rig.name);
        let mean = |hdr: &[Vec3]| hdr.iter().sum::<Vec3>() / hdr.len() as f32;
        let (light, heavy, later) = (shoot(0.25, 7.0, &cover), shoot(1.0, 7.0, &cover), shoot(1.0, 7.3, &cover));
        let counts = [&light, &heavy, &later].map(|hdr| others(hdr));
        println!("{}: {counts:?} pixels changed, mean {:.3} in the rain and {:.3} without", rig.name, mean(&heavy), mean(&calm));
        assert!(counts[0] > 300 && counts[1] > 2 * counts[0] && heavy != later, "{}: {counts:?}", rig.name);
        assert!((mean(&heavy) - mean(&calm)).abs().cmple(0.05 * mean(&calm)).all(), "{}: rain changes the brightness", rig.name);
        cover = Some(roof);
        let half = shoot(1.0, 7.0, &cover);
        // Half a metre around the edge is something between.
        let [left, right] = [0..SIZE[0] * 2 / 5, SIZE[0] * 3 / 5..SIZE[0]].map(|columns| {
            let differs = |(pixel, (a, b)): &(usize, (&Vec3, &Vec3))| {
                columns.contains(&(*pixel as u32 % SIZE[0])) && (**a - **b).abs().max_element() > 0.02
            };
            half.iter().zip(&calm).enumerate().filter(differs).count()
        });
        println!("{}: {left} pixels changed in the open and {right} below the roof", rig.name);
        assert!(left > 300 && right == 0, "{}", rig.name);
    });
}

/// Something that stands in the water is before it above the surface, and seen through it below. Water that throws no shadow and
/// is not opaque leaves the depth of the picture alone.
#[test]
#[ignore = "needs a GPU"]
fn a_post_stands_in_the_water() {
    Rig::each(module_path!(), "a_post_stands_in_the_water", |rig| {
        let shots = [false, true].map(|with| {
            let mut stage = stage(&rig, looking(Vec3::new(0.0, 2.0, 7.0), Vec3::ZERO), 0.2, 2.0);
            let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
            let red = GpuMaterial { base_color: [3.0, 0.1, 0.1, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
            stage.place(cube, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(1.0, 3.0, 1.0), red);
            if with {
                // Water that one sees 5 m into would take nearly all of the red on the 4 m down and back.
                stage.world.waters.push(Water { foam: 0.0, clear: 50.0, ..lake(Vec3::new(60.0, 2.0, 60.0), None) });
            }
            stage.settle(&rig);
            stage.shoot(&rig)
        });
        assert!(shots[0].depth == shots[1].depth, "{}: the water is in the depth", rig.name);
        let column = |shot: &Shot, y: f32| shot.hdr[(((1.0 - y) * 0.5 * SIZE[1] as f32) as u32 * SIZE[0] + SIZE[0] / 2) as usize];
        let [dry, wet] = &shots;
        assert_eq!(column(dry, 0.15), column(wet, 0.15), "{}: water before the part above it", rig.name);
        let under = column(wet, -0.15);
        println!("{}: {:.3} below the surface, {:.3} without water", rig.name, under, column(dry, -0.15));
        assert!(under.x > 2.0 * under.y && under.x < 0.9 * column(dry, -0.15).x, "{}: {under} isn't the post through water", rig.name);
    });
}

/// Foam lies where the water is shallow, and calm water only washes over what lies less than 2 cm below it. A post in deep water has none on it, though one sees the part just below the surface, and
/// there is none behind the top of a wall either, where the way through the water ends before the wall on the screen.
#[test]
#[ignore = "needs a GPU"]
fn foam_lies_over_shallow_ground_and_not_on_a_post() {
    Rig::each(module_path!(), "foam_lies_over_shallow_ground_and_not_on_a_post", |rig| {
        let mut depth = vec![];
        let [plain, foamy] = [0.0, 1.0].map(|foam| {
            let mut stage = stage(&rig, looking(Vec3::new(1.0, 2.0, 7.0), Vec3::new(1.0, 0.0, 0.0)), 0.2, 2.0);
            let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
            let dark = GpuMaterial { base_color: [0.1, 0.1, 0.1, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
            stage.place(cube, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(1.0, 3.0, 1.0), dark);
            stage.place(cube, Vec3::new(2.5, -0.505, 0.0), Quat::IDENTITY, Vec3::new(1.5, 1.0, 1.5), dark);
            stage.place(cube, Vec3::new(-2.6, -1.2, 0.0), Quat::IDENTITY, Vec3::new(3.0, 3.0, 0.4), dark);
            stage.world.waters.push(Water { foam, clear: 50.0, ..lake(Vec3::new(60.0, 2.0, 60.0), None) });
            stage.settle(&rig);
            let shot = stage.shoot(&rig);
            depth = shot.depth.iter().enumerate().map(|(pixel, depth)| place(&stage, pixel, depth.max(1.0e-9))).collect();
            shot
        });
        let (mut on_post, mut over_ground, mut behind, mut counts) = (0.0f32, f32::MAX, 0.0f32, [0; 3]);
        for (pixel, p) in depth.iter().enumerate() {
            let whiter = (foamy.hdr[pixel] - plain.hdr[pixel]).min_element();
            if p.x.abs() < 0.4 && (p.z - 0.5).abs() < 0.01 && (-0.3..-0.1).contains(&p.y) {
                (on_post, counts[0]) = (on_post.max(whiter), counts[0] + 1);
            } else if (p.x - 2.5).abs() < 0.5 && p.z.abs() < 0.5 && (p.y + 0.005).abs() < 0.002 {
                (over_ground, counts[1]) = (over_ground.min(whiter), counts[1] + 1);
            } else if p.x < 1.0 && p.z < -5.0 {
                (behind, counts[2]) = (behind.max(whiter), counts[2] + 1);
            }
        }
        println!(
            "{}: foam adds {on_post:.3} at most on the post, {over_ground:.3} at least over 5 mm and {behind:.3} at most behind them, {counts:?} pixels",
            rig.name
        );
        assert!(counts.iter().all(|count| *count > 30), "{}: too little to see, {counts:?}", rig.name);
        // It adds 0.14. It was 0.215 while `FOAM_WHITE` was 0.7, which is brighter than foam is.
        assert!(over_ground > 0.12, "{}: no foam over shallow ground", rig.name);
        assert!(on_post < 0.02, "{}: the post is white", rig.name);
        assert!(behind < 0.02, "{}: foam over deep water", rig.name);
    });
}

/// Only the sun grid has this stand. No screen ray can see it. Recolouring
/// its leaves must change the reflection, clearing the grid must restore the sky.
#[test]
#[ignore = "needs a GPU"]
fn a_lake_reflects_a_stand_outside_the_depth_image() {
    Rig::each(module_path!(), "a_lake_reflects_a_stand_outside_the_depth_image", |rig| {
        let old = crate::trial::DISTANT_SUN.get();
        crate::trial::DISTANT_SUN.set(1.0);
        let mut stage = stage(&rig, looking(Vec3::new(0.0, 1.0, 8.0), Vec3::ZERO), 0.2, 2.0);
        let settings = &mut stage.world.views[0].settings;
        settings.landscape_light = crate::LandscapeLight::Quality;
        settings.vegetation = Some(crate::vegetation::Vegetation::for_foliage(1.0));
        stage.world.environment.flags |= horizon_nanite::gpu::SUN_SHADOWS;
        stage.world.waters.push(Water { foam: 0.0, ..lake(Vec3::new(60.0, 2.0, 60.0), None) });
        let mut map = Arc::new(crate::shadow::SunGround::default());
        let pixel = (SIZE[1] / 2 * SIZE[0] + SIZE[0] / 2) as usize;
        let [sky, red, green, cleared] = [None, Some([190, 20, 10, 255]), Some([20, 190, 10, 255]), None].map(|rgb| {
            let rows = rgb.map_or_else(Vec::new, |rgba| vec![(24.0, u32::from_le_bytes(rgba)); 16]);
            map.write_surface(glam::IVec2::new(-2, -5), 4, &rows);
            stage.world.sun_ground = Some(map.clone());
            stage.settle(&rig);
            stage.shoot(&rig).hdr[pixel]
        });
        crate::trial::DISTANT_SUN.set(old);
        println!("quality water, sky {sky}, red {red}, green {green}, clear {cleared}");
        assert!(red.x > green.x + 0.05 && green.y > red.y + 0.05);
        assert!((cleared - sky).abs().max_element() < 0.02);
    });
}

/// Calm water shows what stands behind it a second time, upside down, as bright as Fresnel's law has it.
#[test]
#[ignore = "needs a GPU"]
fn calm_water_mirrors_a_wall_behind_it() {
    Rig::each(module_path!(), "calm_water_mirrors_a_wall_behind_it", |rig| {
        let [without, with] = [false, true].map(|with| {
            let mut stage = stage(&rig, looking(Vec3::new(0.0, 1.0, 8.0), Vec3::ZERO), 0.2, 2.0);
            stage.world.views[0].settings.reflections = true;
            let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
            if with {
                let red = GpuMaterial { base_color: [5.0, 1.0, 1.0, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
                stage.place(cube, Vec3::new(0.0, 1.55, -3.0), Quat::IDENTITY, Vec3::new(4.0, 3.0, 0.2), red);
            }
            stage.world.waters.push(Water { foam: 0.0, ..lake(Vec3::new(60.0, 2.0, 60.0), None) });
            stage.settle(&rig);
            stage.shoot(&rig).hdr[(SIZE[1] / 2 * SIZE[0] + SIZE[0] / 2) as usize]
        });
        // The way up from the middle of the screen meets the wall 0.36 m above the water, and the sky it hides is 1.
        let cos = 1.0f32 / 65.0f32.sqrt();
        let bent = (1.0 - (1.0 - cos * cos) / (1.333 * 1.333)).sqrt();
        let (s, t) = ((cos - 1.333 * bent) / (cos + 1.333 * bent), (1.333 * cos - bent) / (1.333 * cos + bent));
        let mirrors = (s * s + t * t) * 0.5;
        let more = with - without;
        println!("{}: the wall adds {more:.3} to {without:.3}, expected {:.3} of red", rig.name, mirrors * 4.0);
        // The engine's Fresnel is Schlick's, which is off by up to 0.04 where one looks along the surface.
        assert!((more.x - mirrors * 4.0).abs() < 4.0 * 0.05 && more.y.abs() < 0.03, "{}: {more}", rig.name);
    });
}

/// Waves gather the light of the sun on the ground in some places and take it from others. As much of it arrives as without them.
#[test]
#[ignore = "needs a GPU"]
fn waves_draw_patterns_of_sunlight_on_the_ground() {
    Rig::each(module_path!(), "waves_draw_patterns_of_sunlight_on_the_ground", |rig| {
        let [calm, moved] = [None, Some(swell(6.0, 0.05, 3.7, 0.02))].map(|waves| {
            let mut stage = stage(&rig, looking(Vec3::new(0.0, 5.0, 0.5), Vec3::ZERO), 1.0, 1.0);
            // So low that its mirror image isn't in view.
            stage.world.environment.sun_direction = Vec3::new(0.8, -0.6, 0.0).to_array();
            stage.world.environment.sun_color = [20.0; 3];
            stage.world.waters.push(Water { foam: 0.0, clear: 50.0, color: Vec3::ZERO, ..lake(Vec3::new(60.0, 1.0, 60.0), waves) });
            stage.settle(&rig);
            stage.shoot(&rig).hdr
        });
        let mut shares: Vec<f32> = calm.iter().zip(&moved).map(|(calm, moved)| moved.y / calm.y).collect();
        shares.sort_by(f32::total_cmp);
        let mean = shares.iter().sum::<f32>() / shares.len() as f32;
        let [dark, bright] = [0.05, 0.95].map(|part| shares[(part * shares.len() as f32) as usize]);
        println!("{}: {mean:.3} of the light on the mean, {dark:.3} in dark places and {bright:.3} in bright ones", rig.name);
        assert!((0.9..1.15).contains(&mean), "{}: the waves make {mean} of the light", rig.name);
        assert!(dark < 0.93 && bright > 1.07, "{}: no pattern, from {dark} to {bright}", rig.name);
    });
}

/// What stands before the water hides a part of the ground that one would see beside it, as the water bends the light. No outline
/// of it may be in the water because of that.
#[test]
#[ignore = "needs a GPU"]
fn nothing_before_the_water_leaves_its_outline_in_it() {
    Rig::each(module_path!(), "nothing_before_the_water_leaves_its_outline_in_it", |rig| {
        let [free, hidden] = [false, true].map(|with| {
            let mut stage = stage(&rig, looking(Vec3::new(0.0, 2.0, 7.0), Vec3::ZERO), 4.0, 2.0);
            let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
            if with {
                let red = GpuMaterial { base_color: [3.0, 0.1, 0.1, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
                stage.place(cube, Vec3::new(0.0, 0.9, 4.0), Quat::IDENTITY, Vec3::new(1.0, 1.0, 0.2), red);
            }
            stage.world.waters.push(Water { foam: 0.0, clear: 5.0, ..lake(Vec3::new(200.0, 2.0, 200.0), None) });
            stage.settle(&rig);
            stage.shoot(&rig)
        });
        let [wide, high] = SIZE.map(|side| side as usize);
        let is_before = |x: usize, y: usize| hidden.depth[y * wide + x] != free.depth[y * wide + x];
        let (mut most, mut count) = (0.0f32, 0);
        for x in 0..wide {
            let Some(top) = (0..high).find(|y| is_before(x, *y)) else { continue };
            for y in top.saturating_sub(40)..top.saturating_sub(1) {
                let [is, want] = [&hidden, &free].map(|shot| shot.hdr[y * wide + x]);
                most = most.max(((is - want).abs() / want.max(Vec3::splat(0.05))).max_element());
                count += 1;
            }
        }
        println!("{}: {count} pixels above it are off by {:.1} % at most", rig.name, most * 100.0);
        assert!(count > 1_000, "{}: too little to see, {count} pixels", rig.name);
        assert!(most < 0.05, "{}: the water above it is off by {:.1} %", rig.name, most * 100.0);
    });
}

/// A post in shallow water hides the shelf behind it, and what one sees there instead is deep. The water behind the post shows the shelf all the
/// same, as far as it goes beside the post.
#[test]
#[ignore = "needs a GPU"]
fn a_post_before_a_deep_place_leaves_no_gap_in_the_shallow_one() {
    Rig::each(module_path!(), "a_post_before_a_deep_place_leaves_no_gap_in_the_shallow_one", |rig| {
        let [free, hidden] = [false, true].map(|with| {
            let mut stage = stage(&rig, looking(Vec3::new(0.0, 2.6, 9.5), Vec3::new(0.0, 0.0, 3.0)), 0.5, 3.0);
            let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
            let light = GpuMaterial { base_color: [4.0, 4.0, 4.0, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
            stage.place(cube, Vec3::new(0.0, -1.7, 3.0), Quat::IDENTITY, Vec3::new(100.0, 2.6, 8.0), light);
            if with {
                let red = GpuMaterial { base_color: [3.0, 0.1, 0.1, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
                stage.place(cube, Vec3::new(0.0, 0.1, 3.0), Quat::IDENTITY, Vec3::new(1.0, 1.0, 0.6), red);
            }
            stage.world.waters.push(Water { foam: 0.0, clear: 20.0, ..lake(Vec3::new(200.0, 3.0, 200.0), None) });
            stage.settle(&rig);
            stage.shoot(&rig)
        });
        let [wide, high] = SIZE.map(|side| side as usize);
        let is_before = |x: usize, y: usize| hidden.depth[y * wide + x] != free.depth[y * wide + x];
        let (mut wrong, mut count) = (0, 0);
        for x in 0..wide {
            let Some(top) = (0..high).find(|y| is_before(x, *y)) else { continue };
            for y in top.saturating_sub(40)..top.saturating_sub(1) {
                let [is, want] = [&hidden, &free].map(|shot| shot.hdr[y * wide + x].y);
                wrong += usize::from((is - want).abs() > 0.1 * want);
                count += 1;
            }
        }
        println!("{}: {wrong} of {count} pixels above the post show something else", rig.name);
        assert!(count > 500, "{}: too little to see, {count} pixels", rig.name);
        // The edge of the shelf may lie a pixel beside where it is.
        assert!(wrong * 20 < count, "{}: {wrong} of {count} pixels above the post show something else", rig.name);
    });
}

/// A red block close below the surface is seen where the bent way of the light meets it and in no other place, also not above its far edge,
/// where it hides the ground that one would see there.
#[test]
#[ignore = "needs a GPU"]
fn a_block_below_the_water_is_seen_once() {
    Rig::each(module_path!(), "a_block_below_the_water_is_seen_once", |rig| {
        let eye = Vec3::new(0.6, 3.0, 5.0);
        let mut stage = stage(&rig, looking(eye, Vec3::new(0.0, 0.0, 0.4)), 0.5, 2.0);
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        let red = GpuMaterial { base_color: [3.0, 0.1, 0.1, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
        let (middle, half) = (Vec3::new(0.0, -0.35, 0.0), Vec3::new(1.3, 0.3, 0.9));
        stage.place(cube, middle, Quat::IDENTITY, half * 2.0, red);
        stage.world.waters.push(Water { foam: 0.0, clear: 50.0, ..lake(Vec3::new(60.0, 2.0, 60.0), None) });
        stage.settle(&rig);
        let surface = surface(&rig, &stage);
        let shot = stage.shoot(&rig);
        let is_red = |pixel: usize| shot.hdr[pixel].x > 1.0;
        let meets = |pixel: usize| {
            let p = place(&stage, pixel, surface[pixel].max(1.0e-9));
            let down = (p - eye).normalize();
            let side = Vec3::new(down.x, 0.0, down.z) / 1.333;
            let way = side - Vec3::Y * (1.0 - side.length_squared()).sqrt();
            let [one, other] = [-1.0, 1.0].map(|end| (middle + half * end - p) / way);
            one.min(other).max_element() < one.max(other).min_element()
        };
        let [wide, high] = SIZE.map(|side| side as usize);
        let (mut wrong, mut count) = ([0; 2], [0; 2]);
        for y in 3..high - 3 {
            for x in 3..wide - 3 {
                let pixel = y * wide + x;
                let want = meets(pixel);
                // At the edge itself a pixel may show either.
                if [pixel - 3, pixel + 3, pixel - 3 * wide, pixel + 3 * wide].iter().any(|beside| meets(*beside) != want) {
                    continue;
                }
                count[usize::from(want)] += 1;
                wrong[usize::from(want)] += usize::from(is_red(pixel) != want);
            }
        }
        println!("{}: of {count:?} pixels beside and on the block {wrong:?} show the other", rig.name);
        assert!(count.iter().all(|count| *count > 1_000), "{}: too little to see, {count:?}", rig.name);
        assert!(wrong[0] * 1000 < count[0] && wrong[1] * 200 < count[1], "{}: {wrong:?} of {count:?} pixels are wrong", rig.name);
    });
}

fn smoke(height: f32, time: f64) -> Emitter {
    Emitter {
        id: 1,
        place: glam::Affine3::from_translation(Vec3::new(0.0, height, 0.0)),
        time,
        born: time * 40.0,
        since: time as f32,
        rate: 40.0,
        lifetime: 3.0,
        speed: 0.2,
        look: Look::Smoke,
        start_size: 0.4,
        end_size: 0.6,
        softness: 0.0,
        ..Default::default()
    }
}

/// Smoke before the water covers it, and smoke below the surface doesn't.
#[test]
#[ignore = "needs a GPU"]
fn smoke_before_the_water_lies_over_it() {
    Rig::each(module_path!(), "smoke_before_the_water_lies_over_it", |rig| {
        let shoot = |height: Option<f32>| {
            let mut stage = stage(&rig, looking(Vec3::new(0.0, 2.0, 7.0), Vec3::ZERO), 0.2, 3.0);
            stage.world.waters.push(Water { clear: 0.5, foam: 0.0, ..lake(Vec3::new(60.0, 3.0, 60.0), None) });
            stage.settle(&rig);
            for frame in 0..60 {
                let time = f64::from(frame) / 60.0;
                stage.world.emitters = height.into_iter().map(|height| smoke(height, time)).collect();
                stage.shoot(&rig);
            }
            stage.shoot(&rig).hdr
        };
        let none = shoot(None);
        let changed = |hdr: &[Vec3]| hdr.iter().zip(&none).filter(|(a, b)| (**a - **b).abs().max_element() > 0.05).count();
        let [above, below] = [0.8, -2.0].map(|height| changed(&shoot(Some(height))));
        println!("{}: smoke above changes {above} pixels, below {below}", rig.name);
        // After a second it is about half a metre wide and 0.7 m high, and a pixel is 5 cm wide there.
        assert!(above > 140 && below * 20 < above, "{}", rig.name);
    });
}

/// A cut every metre along x from `from` on, 4 m wide, which goes down by `slope` at each.
fn stream(from: f32, cuts: usize, speed: f32, slope: impl Fn(f32) -> f32) -> Water {
    let (mut level, mut fallen) = (0.0, 0.0_f32);
    let cut = |number: usize| {
        let x = from + number as f32;
        let slope = slope(x);
        fallen = (fallen + (-slope - 0.07).max(0.0)) * 0.8;
        level += if number > 0 { slope } else { 0.0 };
        Stretch {
            middle: Vec3::new(x, level, 0.0),
            half: 2.0,
            along: Vec2::X,
            speed,
            slope,
            gone: number as f32,
            own: 1.0,
            fallen,
            turbulence: 1.0,
            wet: 1.0,
            ..Default::default()
        }
    };
    let mut river: Vec<Stretch> = (0..cuts).map(cut).collect();
    horizon_nature::share_out(&mut river);
    let lowest = river[cuts - 1].middle.y;
    let size = Vec3::new(cuts as f32 - 1.0, 1.0 - lowest, 4.0);
    Water { position: Vec3::new(from + size.x * 0.5, 0.0, 0.0), size, river: Some(river.into()), ..Default::default() }
}

/// A river lies between its banks, as high as its cuts say, also where it goes down.
#[test]
#[ignore = "needs a GPU"]
fn a_river_lies_where_its_cuts_are() {
    Rig::each(module_path!(), "a_river_lies_where_its_cuts_are", |rig| {
        let eye = Vec3::new(0.0, 9.0, 7.0);
        let mut stage = stage(&rig, looking(eye, Vec3::new(0.0, -1.0, 0.0)), 0.2, 3.0);
        stage.world.waters.push(stream(-5.0, 11, 1.0, |_| -0.05));
        stage.settle(&rig);
        let depth = surface(&rig, &stage);
        let (mut on, mut wanted, mut most) = (0, 0, 0.0_f32);
        for (pixel, depth) in depth.iter().enumerate() {
            // Where the pixel meets the plane that the river lies in.
            let way = place(&stage, pixel, 0.01) - eye;
            let there = eye - way * ((eye.y + 0.05 * (eye.x + 5.0)) / (way.y + 0.05 * way.x));
            wanted += i32::from(way.y < 0.0 && there.x.abs() < 5.0 && there.z.abs() < 2.0);
            let below = place(&stage, pixel, depth.max(1.0e-9));
            if *depth > 0.0 {
                assert!(below.x.abs() < 5.02 && below.z.abs() < 2.02, "{}: water at {below}", rig.name);
                most = most.max((below.y + 0.05 * (below.x + 5.0)).abs());
                on += 1;
            }
        }
        println!("{}: {on} pixels of {wanted}, {most:.4} m off at most", rig.name);
        assert!((on - wanted).abs() < wanted / 50 && most < 0.01, "{}: {on} pixels of {wanted}, {most} m off", rig.name);
    });
}

/// Its surface goes along while the time does, and only then. Where it goes down steeply it is white, and it isn't where it is calm.
#[test]
#[ignore = "needs a GPU"]
fn a_river_flows_and_is_white_where_it_is_steep() {
    Rig::each(module_path!(), "a_river_flows_and_is_white_where_it_is_steep", |rig| {
        let mut stage = stage(&rig, looking(Vec3::new(0.0, 11.0, 6.0), Vec3::new(0.0, -0.5, 0.0)), 0.1, 3.0);
        stage.world.waters.push(stream(-6.0, 13, 1.2, |x| if x > 0.5 && x < 3.5 { -0.5 } else { 0.0 }));
        stage.settle(&rig);
        // The noise of the mirrored sky is another one in each frame, so only frames with the same number can be compared.
        let mut at = |seconds: f64| {
            stage.world.seconds = seconds;
            stage.frame = 63;
            stage.shoot(&rig).hdr
        };
        let [first, again, later] = [at(5.0), at(5.0), at(5.4)];
        let depth = surface(&rig, &stage);
        let light = |shot: &[Vec3], from: f32, to: f32| {
            let there = |pixel: &usize| {
                depth[*pixel] > 0.0
                    && (from..to).contains(&place(&stage, *pixel, depth[*pixel]).x)
                    && place(&stage, *pixel, depth[*pixel]).z.abs() < 1.2
            };
            let all: Vec<_> = (0..depth.len()).filter(there).map(|pixel| shot[pixel].y).collect();
            all.iter().sum::<f32>() / all.len() as f32
        };
        let moved = first.iter().zip(&later).filter(|(a, b)| (**a - **b).abs().max_element() > 0.01).count();
        let (calm, steep) = (light(&first, -5.0, -1.0), light(&first, 1.5, 3.0));
        println!("{}: {moved} pixels changed, {calm:.3} where it is calm and {steep:.3} where it is steep", rig.name);
        assert!(first == again, "{}: the same moment looks different", rig.name);
        // Calm water under a sky that is grey all over looks the same everywhere, so it is the foam that is seen to move.
        assert!(moved > 500, "{}: it stands still", rig.name);
        assert!(steep > 1.5 * calm, "{}: no foam where it goes down", rig.name);
    });
}

/// The ripples count to 1024 and begin anew, after 27 minutes. The bands of the current went on from another place then.
#[test]
#[ignore = "needs a GPU"]
fn a_river_does_not_jump_when_its_clock_begins_anew() {
    Rig::each(module_path!(), "a_river_does_not_jump_when_its_clock_begins_anew", |rig| {
        for high in [11.0, 25.0, 60.0] {
            let mut stage = stage(&rig, looking(Vec3::new(0.0, high, 0.5 * high), Vec3::ZERO), 0.1, 3.0);
            let mut water = stream(-60.0, 120, 2.0, |_| -0.01);
            water.river = water.river.map(|river| river.iter().map(|cut| Stretch { half: 20.0, ..*cut }).collect());
            water.size.z = 40.0;
            stage.world.waters.push(water);
            stage.settle(&rig);
            let mut at = |seconds: f64| {
                stage.world.seconds = seconds;
                stage.frame = 63;
                stage.shoot(&rig).hdr
            };
            let mut step = |seconds: f64| {
                let [before, after] = [at(seconds - 0.01), at(seconds + 0.01)];
                before.iter().zip(&after).map(|(a, b)| (*a - *b).abs().max_element()).sum::<f32>() / before.len() as f32
            };
            // Just before and after, nearly the same ripples go on by themselves.
            let [before, anew, after] = [1638.3, 1638.4, 1638.5].map(&mut step);
            let usual = before.max(after);
            println!("{}: from {high} m steps of {before:.5}, {anew:.5} and {after:.5} around the new beginning", rig.name);
            assert!(usual > 0.0, "{}: it stands still", rig.name);
            assert!(anew < 1.5 * usual, "{}: the river jumps, {anew} and not {usual}", rig.name);
        }
    });
}

/// The two sizes of streaks on lakes go round on rings of cells, which are as long in the shader as here.
#[test]
fn streaks_on_lakes_go_round_in_whole_cells() {
    let shader = include_str!("land.wgsl");
    let [one, two] = super::STREAKS_LONG;
    assert!(shader.contains(&format!("const STREAKS_LONG = vec2<f32>({one:.1}, {two:.1});")));
    assert!(shader.contains(&format!("const STREAKS_AROUND = {:.1};", super::STREAKS_AROUND)));
}

/// The wilder a river is the more of it is white. The sum of the usual one is printed, so that shaders in `HORIZON_TRIAL_SHADERS` can be
/// compared with those of the program.
#[test]
#[ignore = "needs a GPU"]
fn a_wild_river_is_white_and_a_smooth_one_is_not() {
    Rig::each(module_path!(), "a_wild_river_is_white_and_a_smooth_one_is_not", |rig| {
        let shots = [0.0, 1.0, 3.0].map(|turbulence| {
            let mut stage = stage(&rig, looking(Vec3::new(0.0, 11.0, 6.0), Vec3::new(0.0, -0.5, 0.0)), 0.1, 3.0);
            let mut water = stream(-6.0, 13, 1.2, |x| if x > 0.5 && x < 3.5 { -0.25 } else { -0.02 });
            water.river = water.river.map(|river| river.iter().map(|cut| Stretch { turbulence, ..*cut }).collect());
            stage.world.waters.push(water);
            stage.settle(&rig);
            stage.world.seconds = 5.0;
            stage.frame = 63;
            let (hdr, depth) = (stage.shoot(&rig).hdr, surface(&rig, &stage));
            let mut all: Vec<_> = hdr.iter().zip(&depth).filter(|(_, depth)| **depth > 0.0).map(|(light, _)| light.y).collect();
            let sum = all.iter().fold(0_u64, |sum, light| sum.wrapping_mul(31).wrapping_add(u64::from(light.to_bits())));
            all.sort_by(f32::total_cmp);
            let usual = all[all.len() / 4];
            (all.iter().filter(|light| **light > 1.5 * usual).count() as f32 / all.len() as f32, sum)
        });
        let [(smooth, _), (usual, sum), (wild, _)] = shots;
        println!("{}: {smooth:.3}, {usual:.3} and {wild:.3} of it are white, and the sum of the usual one is {sum:016x}", rig.name);
        assert!(smooth < 0.01 && usual > smooth + 0.02 && wild > 1.3 * usual, "{}: {smooth} {usual} {wild}", rig.name);
    });
}

/// Over ground that lies just below, as at a bank, fast water is white here and there, and calm water isn't.
#[test]
#[ignore = "needs a GPU"]
fn a_calm_river_has_no_foam_at_its_bank() {
    Rig::each(module_path!(), "a_calm_river_has_no_foam_at_its_bank", |rig| {
        let shots = [0.3, 3.0].map(|speed| {
            let mut stage = stage(&rig, looking(Vec3::new(0.0, 9.0, 5.0), Vec3::ZERO), 0.05, 0.008);
            stage.world.waters.push(stream(-5.0, 11, speed, |_| 0.0));
            stage.settle(&rig);
            let (hdr, depth) = (stage.shoot(&rig).hdr, surface(&rig, &stage));
            let mut all: Vec<_> = hdr.iter().zip(&depth).filter(|(_, depth)| **depth > 0.0).map(|(light, _)| light.y).collect();
            all.sort_by(f32::total_cmp);
            [all[all.len() / 2], all[all.len() * 95 / 100]]
        });
        let [[calm, calm_top], [_, fast_top]] = shots;
        println!("{}: calm {calm:.3} and {calm_top:.3} at most, fast {fast_top:.3} at most", rig.name);
        assert!(calm_top < 1.3 * calm, "{}: foam on calm water", rig.name);
        assert!(fast_top > 2.0 * calm, "{}: no foam on fast water", rig.name);
    });
}

/// Where a river has become the lake that it flows into, nobody sees where it ends.
#[test]
#[ignore = "needs a GPU"]
fn a_river_ends_in_a_lake_without_an_edge() {
    Rig::each(module_path!(), "a_river_ends_in_a_lake_without_an_edge", |rig| {
        let calm =
            || Water { position: Vec3::new(8.0, 0.0, 0.0), color: Vec3::new(0.02, 0.05, 0.2), ..lake(Vec3::new(20.0, 2.0, 30.0), None) };
        let shots = [false, true].map(|with| {
            let mut stage = stage(&rig, looking(Vec3::new(4.0, 7.0, 7.0), Vec3::new(3.0, 0.0, 0.0)), 0.3, 2.0);
            stage.world.waters.push(calm());
            if with {
                let mut river = stream(-9.0, 14, 1.0, |_| 0.0);
                let cuts = river.river.as_deref().unwrap().iter();
                // Its last three metres.
                let cuts = cuts.map(|cut| Stretch {
                    own: ((4.0 - cut.middle.x) / 3.0).clamp(0.0, 1.0),
                    middle: cut.middle + Vec3::Y * 0.001,
                    ..*cut
                });
                river.river = Some(cuts.collect());
                stage.world.waters.push(river);
            }
            stage.settle(&rig);
            stage.frame = 63;
            (stage.shoot(&rig).hdr, surface(&rig, &stage))
        });
        let [(plain, depth), (both, _)] = &shots;
        let stage = stage(&rig, looking(Vec3::new(4.0, 7.0, 7.0), Vec3::new(3.0, 0.0, 0.0)), 0.3, 2.0);
        let (mut end, mut start) = (0.0_f32, 0.0_f32);
        for pixel in (0..plain.len()).filter(|pixel| depth[*pixel] > 0.0) {
            let at = place(&stage, pixel, depth[pixel]);
            let other = (both[pixel] - plain[pixel]).abs().max_element();
            if at.z.abs() < 1.8 && (3.85..4.0).contains(&at.x) {
                end = end.max(other);
            } else if at.z.abs() < 1.5 && (-1.5..0.0).contains(&at.x) {
                start = start.max(other);
            }
        }
        println!("{}: {end:.4} off at its end, {start:.4} where it flows", rig.name);
        assert!(end < 0.03, "{}: an edge at the end of the river", rig.name);
        assert!(start > 0.03, "{}: the river isn't there", rig.name);
    });
}

/// The water of a fall is torn into strands, which are longer along its way than across, and it is no brighter than foam can be.
#[test]
#[ignore = "needs a GPU"]
fn a_fall_is_torn_into_strands() {
    Rig::each(module_path!(), "a_fall_is_torn_into_strands", |rig| {
        let mut stage = stage(&rig, looking(Vec3::new(8.0, -1.5, 0.0), Vec3::new(2.0, -2.5, 0.0)), 0.05, 7.0);
        stage.world.waters.push(stream(-6.0, 12, 1.5, |x| if x > 0.5 && x < 3.5 { -1.5 } else { 0.0 }));
        stage.settle(&rig);
        let mut at = |seconds: f64| {
            stage.world.seconds = seconds;
            stage.frame = 63;
            stage.shoot(&rig).hdr
        };
        let [first, again, later] = [at(5.0), at(5.0), at(5.2)];
        let depth = surface(&rig, &stage);
        let on_it = |pixel: usize| {
            let there = place(&stage, pixel, depth[pixel].max(1.0e-9));
            depth[pixel] > 0.0 && (1.4..2.8).contains(&there.x) && there.z.abs() < 1.4
        };
        let wide = SIZE[0] as usize;
        let all: Vec<_> = (0..depth.len() - wide).filter(|pixel| on_it(*pixel) && on_it(pixel + 1) && on_it(pixel + wide)).collect();
        let mean = |of: &dyn Fn(usize) -> f32| all.iter().map(|pixel| of(*pixel)).sum::<f32>() / all.len() as f32;
        let light = mean(&|pixel| first[pixel].y);
        let across = mean(&|pixel| (first[pixel].y - first[pixel + 1].y).abs());
        let along = mean(&|pixel| (first[pixel].y - first[pixel + wide].y).abs());
        let moved = mean(&|pixel| (first[pixel].y - later[pixel].y).abs());
        println!(
            "{}: {} pixels, light {light:.3}, changes by {across:.4} across, {along:.4} along and {moved:.4} in 0.2 s",
            rig.name,
            all.len()
        );
        assert!(all.len() > 2_000, "{}: too little to see", rig.name);
        assert!(first == again, "{}: the same moment looks different", rig.name);
        assert!((0.15..0.6).contains(&light), "{}: it is as bright as paint or not white at all", rig.name);
        assert!(across > 1.4 * along, "{}: no strands", rig.name);
        assert!(moved > along, "{}: it stands still", rig.name);
    });
}

/// White water spreads the light of the sun, so a fall has no black gaps between its bumps when the sun stands beside it.
#[test]
#[ignore = "needs a GPU"]
fn a_fall_is_lit_evenly_by_a_sun_beside_it() {
    Rig::each(module_path!(), "a_fall_is_lit_evenly_by_a_sun_beside_it", |rig| {
        let mut stage = stage(&rig, looking(Vec3::new(8.0, -1.5, 0.0), Vec3::new(2.0, -2.5, 0.0)), 0.05, 7.0);
        stage.world.waters.push(stream(-6.0, 12, 1.5, |x| if x > 0.5 && x < 3.5 { -1.5 } else { 0.0 }));
        // Nearly along the sheet, so its bumps turn towards the sun and away from it.
        stage.world.environment.sun_direction = Vec3::new(0.2, -0.5, -0.84).normalize().to_array();
        stage.settle(&rig);
        stage.world.seconds = 5.0;
        let [dark, lit] = [0.0, 5.0].map(|sun| {
            stage.world.environment.sun_color = [sun; 3];
            stage.settle(&rig);
            stage.frame = 63;
            stage.shoot(&rig).hdr
        });
        let depth = surface(&rig, &stage);
        let there = |pixel: usize| place(&stage, pixel, depth[pixel].max(1.0e-9));
        let on_it = |pixel: &usize| depth[*pixel] > 0.0 && (1.4..2.8).contains(&there(*pixel).x) && there(*pixel).z.abs() < 1.4;
        // What is white, by the light that is the same from everywhere.
        let mut all: Vec<_> = (0..depth.len()).filter(on_it).collect();
        all.sort_by(|a, b| dark[*b].y.total_cmp(&dark[*a].y));
        all.truncate(all.len() / 3);
        let mut sun: Vec<_> = all.iter().map(|pixel| (lit[*pixel].y - dark[*pixel].y) / dark[*pixel].y).collect();
        sun.sort_by(f32::total_cmp);
        let [least, middle, most] = [10, 50, 90].map(|share| sun[sun.len() * share / 100]);
        println!(
            "{}: {} white pixels, the sun adds {least:.3}, {middle:.3} and {most:.3} of the light from everywhere",
            rig.name,
            sun.len()
        );
        assert!(sun.len() > 700, "{}: too little to see", rig.name);
        // It is 3.2 times as much. When only the front of a bump got light it was 14 times.
        assert!(most < 5.0 * least, "{}: blotches", rig.name);
    });
}

/// The ground right beside a river is darker, and some way off it is as it was. Rain makes all of it dark by itself.
#[test]
#[ignore = "needs a GPU"]
fn the_ground_beside_a_river_is_wet() {
    Rig::each(module_path!(), "the_ground_beside_a_river_is_wet", |rig| {
        let shoot = |river: bool, wetness: f32| {
            let mut stage = stage(&rig, looking(Vec3::new(0.0, 8.0, 5.0), Vec3::ZERO), 0.5, 0.05);
            stage.world.weather = (wetness > 0.0).then(|| Weather3D { wetness, ..Default::default() });
            let mut waters = vec![stream(-5.0, 11, 1.0, |_| 0.0)];
            if !river {
                // One that nobody sees.
                waters[0].position.y = -50.0;
                let deep = |cut: &Stretch| Stretch { middle: cut.middle - Vec3::Y * 50.0, ..*cut };
                waters[0].river = waters[0].river.take().map(|river| river.iter().map(deep).collect());
            }
            stage.world.waters = waters;
            stage.settle(&rig);
            let hdr = stage.shoot(&rig).hdr;
            // What the ground at each pixel is, as a plane.
            let eye = Vec3::new(0.0, 8.0, 5.0);
            let ground = |pixel: usize| {
                let way = place(&stage, pixel, 0.01) - eye;
                eye - way * ((eye.y + 0.05) / way.y)
            };
            let light = |from: f32, to: f32| {
                let there = |pixel: &usize| ground(*pixel).x.abs() < 4.0 && (from..to).contains(&ground(*pixel).z.abs());
                let all: Vec<_> = (0..hdr.len()).filter(there).map(|pixel| hdr[pixel].y).collect();
                assert!(all.len() > 60, "{}: {} pixels from {from} to {to}", rig.name, all.len());
                all.iter().sum::<f32>() / all.len() as f32
            };
            [light(2.06, 2.14), light(3.2, 4.0)]
        };
        let [dry, wet, rain] = [shoot(false, 0.0), shoot(true, 0.0), shoot(true, 1.0)];
        println!("{}: {dry:?} without a river, {wet:?} with it, {rain:?} in the rain", rig.name);
        assert!(wet[0] < 0.8 * dry[0], "{}: the bank is dry", rig.name);
        assert!((wet[1] / dry[1] - 1.0).abs() < 0.02, "{}: the meadow is wet", rig.name);
        assert!((rain[0] / rain[1] - 1.0).abs() < 0.05, "{}: wet twice", rig.name);
    });
}
