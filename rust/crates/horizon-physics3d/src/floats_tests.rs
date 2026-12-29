//! Pools with things in them.

use std::cell::RefCell;
use std::f32::consts::{FRAC_PI_4, PI};
use std::rc::Rc;

use glam::{Quat, Vec3};
use horizon_nature::{Happening, Happenings, Path3D, River3D, SurfaceType, Water3D, Waters, Weather, WeatherNow, What};
use horizon_scene::{Component, EntityId, SnapshotCodecs, Spatial, Transform3D, World};

use crate::*;

const DT: f32 = 1.0 / 60.0;

fn put(world: &mut World, name: &str, at: Vec3) -> EntityId {
    let id = world.spawn(name);
    world.set_spatial(id, Spatial::D3(Transform3D::at(at)));
    id
}

fn block(size: Vec3) -> Collider3D {
    Collider3D { size, ..Default::default() }
}

/// A pool 4 m deep with its surface at zero and a stone floor below it.
fn pool(size: f32, wind: f32) -> World {
    let mut world = World::new();
    let lake = put(&mut world, "Pool", Vec3::ZERO);
    world.add(lake, Water3D { size: Vec3::new(size, 4.0, size), ..Default::default() });
    let floor = put(&mut world, "Floor", Vec3::NEG_Y * 4.5);
    world.add(floor, block(Vec3::new(size, 1.0, size)));
    if wind > 0.0 {
        let sky = world.spawn("Sky");
        world.add(sky, Weather { wind, ..Default::default() });
    }
    world
}

fn volume(shape: &Collider3D) -> f32 {
    let round = PI * shape.radius * shape.radius;
    match shape.shape {
        ColliderShape3D::Box => shape.size.x * shape.size.y * shape.size.z,
        ColliderShape3D::Sphere => round * shape.radius * 4.0 / 3.0,
        ColliderShape3D::Cylinder => round * shape.height,
        _ => round * (shape.height - 2.0 * shape.radius) + round * shape.radius * 4.0 / 3.0,
    }
}

/// Something that weighs so many kilograms for each cubic metre.
fn thing(world: &mut World, at: Vec3, shape: Collider3D, density: f32) -> EntityId {
    let id = put(world, "Thing", at);
    // The wind has its own tests.
    world.add(id, RigidBody3D { mass: Some(volume(&shape) * density), wind: 0.0, ..Default::default() });
    world.add(id, shape);
    id
}

fn pose(world: &World, id: EntityId) -> Transform3D {
    *world.entity(id).and_then(|entity| entity.transform3d()).expect("a pose")
}

fn height(world: &World, id: EntityId) -> f32 {
    pose(world, id).position.y
}

/// Metres a second of the farthest corner, or a little more.
fn speed(world: &World, id: EntityId) -> f32 {
    let body = world.get::<RigidBody3D>(id).expect("a body");
    body.velocity.length() + body.angular_velocity.length()
}

fn go_on(world: &mut World, seconds: f32) {
    for _ in 0..(seconds / DT).round() as u32 {
        world.fixed_update(DT);
    }
}

/// What has happened since the last time that the same `seen` was given.
fn splashes(world: &World, seen: &mut u64) -> Vec<Happening> {
    let all = world.resources.get::<Happenings>().expect("water listens");
    all.since(seen).copied().filter(|one| one.what == What::Splash).collect()
}

fn sleeps(world: &World, id: EntityId) -> bool {
    world.resources.get::<Physics3D>().unwrap().state().resting.contains(&id)
}

fn touches(world: &World) -> Vec<WaterTouch3D> {
    world.resources.get::<Physics3D>().unwrap().water_touches().to_vec()
}

/// Goes on for so many ticks and gathers what the water told.
fn listen(world: &mut World, ticks: u32) -> Vec<WaterTouch3D> {
    let mut all = Vec::new();
    for _ in 0..ticks {
        world.fixed_update(DT);
        all.extend(touches(world));
    }
    all
}

#[test]
fn a_box_lies_as_deep_as_it_is_heavy() {
    let mut world = pool(100.0, 0.0);
    let size = Vec3::new(1.0, 0.4, 1.0);
    let boxes: Vec<_> = (1..10)
        .map(|part| {
            let density = part as f32 * 100.0;
            (density, thing(&mut world, Vec3::new(part as f32 * 4.0 - 20.0, 1.0, 0.0), block(size), density))
        })
        .collect();
    go_on(&mut world, 10.0);
    for (density, id) in &boxes {
        assert!(speed(&world, *id) < 1.0e-3, "{density}: {} m/s after 10 s", speed(&world, *id));
        let deep = (size.y * 0.5 - height(&world, *id)) / size.y;
        assert!((deep - density / 1000.0).abs() < 0.02, "{density} lies {deep} deep");
    }
    for tick in 0..3600 {
        world.fixed_update(DT);
        for (density, id) in &boxes {
            assert!(speed(&world, *id) < 1.0e-3, "{density}: {} m/s in tick {tick}", speed(&world, *id));
        }
    }
    assert!(boxes.iter().all(|(_, id)| sleeps(&world, *id)));
}

#[test]
fn what_is_round_lies_as_deep_as_it_is_heavy() {
    let mut world = pool(100.0, 0.0);
    let ball = Collider3D { shape: ColliderShape3D::Sphere, radius: 0.5, ..Default::default() };
    // Low and wide, so that it stands.
    let barrel = Collider3D { shape: ColliderShape3D::Cylinder, radius: 0.6, height: 0.4, ..Default::default() };
    for (at, density) in [200.0, 500.0, 800.0].into_iter().enumerate() {
        let x = at as f32 * 5.0 - 5.0;
        let ball = thing(&mut world, Vec3::new(x, 0.5, 0.0), ball.clone(), density);
        let barrel = thing(&mut world, Vec3::new(x, 0.5, 10.0), barrel.clone(), density);
        go_on(&mut world, 12.0);
        // What is below the surface weighs as much as all of the ball.
        let deep = 0.5 - height(&world, ball);
        let below = PI * deep * deep * (1.5 - deep) / 3.0;
        let share = below / (4.0 / 3.0 * PI * 0.125);
        assert!((share - density / 1000.0).abs() < 0.02, "a ball of {density} has {share} of it below");
        let deep = (0.2 - height(&world, barrel)) / 0.4;
        assert!((deep - density / 1000.0).abs() < 0.02, "a barrel of {density} lies {deep} deep");
        assert!(speed(&world, ball).max(speed(&world, barrel)) < 1.0e-3);
    }
}

#[test]
fn what_is_heavier_than_water_sinks() {
    let mut world = pool(60.0, 0.0);
    let boxes: Vec<_> = [1010.0, 1100.0, 1800.0, 7800.0]
        .into_iter()
        .enumerate()
        .map(|(at, density)| (density, thing(&mut world, Vec3::new(at as f32 * 3.0, 0.5, 0.0), block(Vec3::splat(0.5)), density)))
        .collect();
    go_on(&mut world, 0.6);
    let fell = Vec3::NEG_Y * 0.5 * 9.81 * 0.36;
    assert!(height(&world, boxes[3].1) > 0.5 + fell.y, "it falls slower in water than in air");
    go_on(&mut world, 60.0);
    for (density, id) in boxes {
        assert!((height(&world, id) + 3.75).abs() < 0.02, "{density} is at {}", height(&world, id));
        assert!(sleeps(&world, id), "{density} lies on the ground");
    }
}

/// Boxes on a corner, a raft, a lying barrel, a boat of two parts, and a log.
#[test]
fn everything_comes_to_rest_without_trembling() {
    let mut world = pool(100.0, 0.0);
    let on_a_corner = Quat::from_rotation_x(FRAC_PI_4) * Quat::from_rotation_z(0.6);
    let round = |radius, height| Collider3D { shape: ColliderShape3D::Cylinder, radius, height, ..Default::default() };
    let shapes = [
        (block(Vec3::ONE), on_a_corner),
        (block(Vec3::new(1.0, 0.5, 0.7)), on_a_corner),
        (block(Vec3::new(4.0, 0.3, 3.0)), Quat::from_rotation_z(0.3)),
        (round(0.3, 0.9), Quat::from_rotation_x(1.2)),
        (round(0.15, 4.0), Quat::from_rotation_z(1.4)),
        (Collider3D { shape: ColliderShape3D::Capsule, radius: 0.2, height: 1.4, ..Default::default() }, on_a_corner),
        (Collider3D { shape: ColliderShape3D::Sphere, radius: 0.3, ..Default::default() }, on_a_corner),
    ];
    let mut ids = Vec::new();
    for (row, density) in [150.0, 550.0, 900.0].into_iter().enumerate() {
        for (at, (shape, turn)) in shapes.iter().enumerate() {
            let place = Vec3::new(at as f32 * 7.0 - 21.0, 2.0, row as f32 * 8.0 - 8.0);
            let id = thing(&mut world, place, shape.clone(), density);
            world.set_spatial(id, Spatial::D3(Transform3D { position: place, rotation: *turn, ..Default::default() }));
            ids.push((density, at, id));
        }
    }
    // They fall two metres onto a corner, and rock for longer than what is laid down. The waves of all of them meet for a while.
    go_on(&mut world, 30.0);
    let before: Vec<_> = ids.iter().map(|(.., id)| pose(&world, *id)).collect();
    let mut fastest = vec![0.0f32; ids.len()];
    for _ in 0..1200 {
        world.fixed_update(DT);
        for (most, (.., id)) in fastest.iter_mut().zip(&ids) {
            *most = most.max(speed(&world, *id));
        }
    }
    let mut wrong = Vec::new();
    for (((density, at, id), before), fastest) in ids.iter().zip(before).zip(fastest) {
        let gone = pose(&world, *id).position.distance(before.position);
        if fastest > 0.02 || gone > 0.02 || !sleeps(&world, *id) {
            wrong.push(format!("shape {at} of {density}: {fastest} m/s, {gone} m, sleeps {}", sleeps(&world, *id)));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn thirty_steps_a_second_give_the_same_depth() {
    let run = |dt: f32| {
        let mut world = pool(40.0, 0.0);
        let ids = [90.0, 420.0, 870.0].map(|density| {
            thing(&mut world, Vec3::new(density * 0.02 - 8.0, 1.0, 0.0), block(Vec3::new(1.0, 0.3, 1.0)), density)
        });
        (0..(15.0 / dt).round() as u32).for_each(|_| world.fixed_update(dt));
        ids.map(|id| height(&world, id))
    };
    for (fast, slow) in run(1.0 / 60.0).into_iter().zip(run(1.0 / 30.0)) {
        assert!((fast - slow).abs() < 0.003, "{fast} and {slow}");
    }
}

/// What falls from high up, what is as thin as paper and what is full of air all stay on the water.
#[test]
fn nothing_is_thrown_out() {
    let ball = |radius| Collider3D { shape: ColliderShape3D::Sphere, radius, ..Default::default() };
    let mut world = pool(100.0, 0.0);
    let things = [
        ("a box from 50 m", block(Vec3::ONE), 500.0, 50.0),
        ("a plank from 50 m", block(Vec3::new(3.0, 0.05, 0.3)), 500.0, 50.0),
        ("a sheet of 1 mm", block(Vec3::new(1.0, 0.001, 1.0)), 500.0, 1.0),
        ("a sheet from 50 m", block(Vec3::new(1.0, 0.001, 1.0)), 100.0, 50.0),
        ("a ball of air", ball(0.2), 5.0, 1.0),
        ("a ball of air let go 3 m down", ball(0.2), 5.0, -3.0),
        ("a sheet of foam let go 3 m down", block(Vec3::new(1.0, 0.02, 1.0)), 30.0, -3.0),
        ("a crumb", block(Vec3::splat(0.005)), 300.0, 0.1),
    ];
    let ids: Vec<_> = things
        .iter()
        .enumerate()
        .map(|(at, (_, shape, density, from))| thing(&mut world, Vec3::new(at as f32 * 6.0 - 24.0, *from, 0.0), shape.clone(), *density))
        .collect();
    let mut deep = vec![false; ids.len()];
    let mut most = vec![f32::MIN; ids.len()];
    for tick in 0..1800 {
        world.fixed_update(DT);
        let told = touches(&world);
        for (at, id) in ids.iter().enumerate() {
            let (place, name) = (pose(&world, *id).position, things[at].0);
            assert!(place.is_finite(), "{name} is at {place} in tick {tick}");
            deep[at] |= told.iter().any(|touch| touch.entity == *id && touch.began);
            if deep[at] {
                most[at] = most[at].max(place.y);
            }
        }
    }
    for (at, id) in ids.iter().enumerate() {
        let name = things[at].0;
        assert!(deep[at], "{name} never got wet");
        // A ball that is let go at the ground of a pool does jump.
        assert!(most[at] < 1.0, "{name} was {} m above the water after that", most[at]);
        assert!(height(&world, *id).abs() < 0.6 && speed(&world, *id) < 0.05, "{name}: {} m, {} m/s", height(&world, *id), speed(&world, *id));
    }
}

#[test]
fn what_has_no_size_or_no_weight_makes_no_nonsense() {
    let mut world = pool(40.0, 0.4);
    let dry = put(&mut world, "Dry", Vec3::Y);
    world.add(dry, Water3D { size: Vec3::new(10.0, 0.0, 10.0), ..Default::default() });
    let ids = [
        thing(&mut world, Vec3::ZERO, block(Vec3::ZERO), 500.0),
        thing(&mut world, Vec3::X * 2.0, block(Vec3::new(1.0, 0.0, 1.0)), 500.0),
        thing(&mut world, Vec3::X * 4.0, block(Vec3::ONE), 0.0),
        thing(&mut world, Vec3::X * 6.0, block(Vec3::ONE), 500.0),
        thing(&mut world, Vec3::X * 8.0, Collider3D { shape: ColliderShape3D::Sphere, radius: 0.0, ..Default::default() }, 500.0),
        thing(&mut world, Vec3::X * 10.0, Collider3D { shape: ColliderShape3D::Capsule, radius: 0.3, height: 0.0, ..Default::default() }, 500.0),
    ];
    world.entity_mut(ids[3]).unwrap().transform3d_mut().unwrap().scale = Vec3::ZERO;
    for _ in 0..600 {
        world.fixed_update(DT);
        for (at, id) in ids.iter().enumerate() {
            let pose = pose(&world, *id);
            assert!(pose.position.is_finite() && pose.rotation.is_finite() && speed(&world, *id).is_finite(), "number {at}: {pose:?}");
        }
    }
}

/// Without a mass the weight comes from what it is made of and how hollow it is.
#[test]
fn wood_floats_and_stone_does_not() {
    let mut world = pool(40.0, 0.0);
    let of = |world: &mut World, x: f32, made_of: SurfaceType, hollow: f32| {
        let id = put(world, "Thing", Vec3::new(x, 0.5, 0.0));
        world.add(id, RigidBody3D { hollow, ..Default::default() });
        world.add(id, Collider3D { surface: made_of, ..block(Vec3::new(1.0, 0.4, 1.0)) });
        id
    };
    let (wood, stone) = (of(&mut world, 0.0, SurfaceType::Wood, 0.0), of(&mut world, 4.0, SurfaceType::Stone, 0.0));
    let ship = of(&mut world, 8.0, SurfaceType::Metal, 0.95);
    go_on(&mut world, 12.0);
    assert!(height(&world, wood).abs() < 0.2 && height(&world, ship).abs() < 0.2 && height(&world, stone) < -3.7);
}

fn stand(world: &mut World, feet: Vec3) -> EntityId {
    let id = put(world, "Figure", feet + Vec3::Y * 0.9);
    world.add(id, CharacterBody3D::default());
    world.add(id, Collider3D { shape: ColliderShape3D::Capsule, radius: 0.3, height: 1.8, ..Default::default() });
    id
}

/// What a script does with somebody who walks.
fn walk(world: &mut World, id: EntityId, way: Vec3) {
    let on_floor = world.resources.get::<Physics3D>().and_then(|physics| physics.character(id)).is_some_and(|now| now.on_floor);
    if let Some(body) = world.get_mut::<CharacterBody3D>(id) {
        let falls = if on_floor { 0.0 } else { body.velocity.y - 9.81 * DT };
        body.velocity = Vec3::new(way.x, falls, way.z);
    }
    world.fixed_update(DT);
}

#[test]
fn a_raft_carries_the_figure() {
    let mut world = pool(60.0, 0.0);
    let size = Vec3::new(4.0, 0.4, 3.0);
    let raft = thing(&mut world, Vec3::ZERO, block(size), 500.0);
    go_on(&mut world, 10.0);
    let empty = height(&world, raft);
    let figure = stand(&mut world, Vec3::Y * (empty + 0.25));
    (0..900).for_each(|_| walk(&mut world, figure, Vec3::ZERO));
    let feet = height(&world, figure) - 0.9;
    let top = height(&world, raft) + 0.2;
    assert!((feet - top).abs() < 0.04, "the feet are at {feet}, the raft at {top}");
    // 80 kg on 12 square metres.
    let sinks = empty - height(&world, raft);
    assert!((sinks - 80.0 / 12_000.0).abs() < 0.0015, "it sinks by {sinks} m");
    assert!(speed(&world, raft) < 1.0e-3, "{} m/s", speed(&world, raft));
    // To one end of it, which goes down.
    (0..90).for_each(|_| walk(&mut world, figure, Vec3::X));
    (0..600).for_each(|_| walk(&mut world, figure, Vec3::ZERO));
    let leans = -(pose(&world, raft).rotation * Vec3::X).y;
    // What turns it is the weight of the figure so far from the middle, and what holds it is that its surface at the water is
    // wider than it is high: 3 m times 4 m to the third, by 12.
    let out = pose(&world, figure).position.x - pose(&world, raft).position.x;
    let wanted = 80.0 * out / (1000.0 * 16.0);
    assert!(out > 1.0 && (leans / wanted - 1.0).abs() < 0.25, "it leans by {leans} and not {wanted}, with the figure {out} m out");
    assert!(height(&world, figure) - 0.9 > 0.05, "the figure is still on it");
    // And off it, and the raft lies as it did.
    (0..120).for_each(|_| walk(&mut world, figure, Vec3::X * 2.0));
    go_on(&mut world, 15.0);
    assert!((height(&world, raft) - empty).abs() < 0.002 && height(&world, figure) < -2.0);
}

#[test]
fn a_stack_on_a_raft_stays_there() {
    let mut world = pool(60.0, 0.0);
    let raft = thing(&mut world, Vec3::ZERO, block(Vec3::new(4.0, 0.5, 4.0)), 400.0);
    let boxes = [0.6, 1.2, 1.8].map(|y| thing(&mut world, Vec3::Y * y, block(Vec3::splat(0.6)), 500.0));
    go_on(&mut world, 20.0);
    let at = pose(&world, raft).position;
    for (number, id) in boxes.iter().enumerate() {
        let own = pose(&world, *id).position - at;
        let high = 0.25 + 0.3 + 0.6 * number as f32;
        assert!((own - Vec3::Y * high).length() < 0.05, "box {number} is at {own}");
    }
    let whole = 400.0 * 8.0 + 3.0 * 0.216 * 500.0;
    let deep = 0.25 - at.y;
    assert!((deep - whole / 16_000.0).abs() < 0.01, "{deep} m deep");
}

#[test]
fn what_comes_in_and_goes_out_is_told_once_each() {
    let mut world = pool(60.0, 0.0);
    let id = thing(&mut world, Vec3::new(2.0, 3.0, 1.0), block(Vec3::new(1.0, 0.4, 1.0)), 500.0);
    let all = listen(&mut world, 900);
    assert_eq!(all.len(), 1, "{all:?}");
    let lake = world.resources.get::<Waters>().unwrap().basins()[0].entity;
    let fell = (2.0f32 * 9.81 * 2.8).sqrt();
    assert!(all[0].began && (all[0].entity, all[0].water) == (id, lake));
    assert!((all[0].speed - fell).abs() < 0.3, "{} m/s instead of {fell}", all[0].speed);
    assert!(all[0].point.y.abs() < 1.0e-3 && (all[0].point - Vec3::new(2.0, 0.0, 1.0)).length() < 1.0, "{}", all[0].point);
    let splash = splashes(&world, &mut 0)[0];
    assert!(splash.on == Some(lake) && splash.by == Some(id) && splash.strength > 100.0 && splash.size > 0.2, "{splash:?}");

    // A script takes it out, and puts it back.
    let lift = |world: &mut World, y: f32| {
        world.entity_mut(id).unwrap().transform3d_mut().unwrap().position = Vec3::new(2.0, y, 1.0);
        world.get_mut::<RigidBody3D>(id).unwrap().velocity = Vec3::ZERO;
    };
    lift(&mut world, 3.0);
    let all = listen(&mut world, 5);
    assert!(all.len() == 1 && !all[0].began, "{all:?}");
    lift(&mut world, -1.0);
    let all = listen(&mut world, 600);
    assert!(all.len() == 1 && all[0].began, "{all:?}");

    // The lake is switched off below it while it sleeps there.
    assert!(sleeps(&world, id));
    world.entity_mut(lake).unwrap().enabled = false;
    let all = listen(&mut world, 120);
    assert!(all.len() == 1 && !all[0].began && all[0].water == lake, "{all:?}");
    assert!(height(&world, id) < -3.0, "nothing carries it any more");
    world.entity_mut(lake).unwrap().enabled = true;
    let all = listen(&mut world, 900);
    assert!(all.len() == 1 && all[0].began && height(&world, id).abs() < 0.2, "{all:?}");
}

/// Something that is dragged through the water leaves rings behind it, about eight in a second, and one that lies there none.
#[test]
fn what_goes_through_the_water_makes_rings() {
    let mut world = pool(60.0, 0.0);
    let id = thing(&mut world, Vec3::ZERO, block(Vec3::new(2.0, 0.5, 1.0)), 500.0);
    go_on(&mut world, 10.0);
    let mut seen = 0;
    splashes(&world, &mut seen);
    let mut count = |world: &mut World, speed: f32| {
        for _ in 0..60 {
            if speed > 0.0 {
                world.get_mut::<RigidBody3D>(id).unwrap().velocity = Vec3::X * speed;
            }
            world.fixed_update(DT);
        }
        splashes(world, &mut seen)
    };
    assert!(count(&mut world, 0.0).is_empty());
    let rings = count(&mut world, 2.0);
    assert!((6..=9).contains(&rings.len()), "{}", rings.len());
    // They lie on the surface, which goes up and down by the waves that the ones before them made.
    assert!(rings.iter().all(|ring| ring.place.y.abs() < 0.1 && ring.strength < 200.0), "{rings:?}");
}

#[test]
fn a_figure_that_walks_in_and_out_is_told_so() {
    let mut world = pool(20.0, 0.0);
    // A pier beside the water, and a step in it that is 40 cm deep.
    let pier = put(&mut world, "Pier", Vec3::new(-15.0, -1.95, 0.0));
    world.add(pier, block(Vec3::new(10.0, 4.0, 10.0)));
    let step = put(&mut world, "Step", Vec3::new(-5.0, -2.2, 0.0));
    world.add(step, block(Vec3::new(10.0, 4.0, 10.0)));
    let figure = stand(&mut world, Vec3::new(-12.0, 0.06, 0.0));
    let mut all = Vec::new();
    for way in [0.0, 2.0, 0.0, -2.0, 0.0] {
        for _ in 0..180 {
            walk(&mut world, figure, Vec3::X * way);
            all.extend(touches(&world));
        }
    }
    let told: Vec<_> = all.iter().map(|touch| (touch.entity, touch.began)).collect();
    assert_eq!(told, [(figure, true), (figure, false)], "{all:?}");
}

/// Fifteen limbs are for the engine's tests. Here three do.
fn limbs(at: Vec3) -> Ragdoll3DSetup {
    let part = |number: u8| RagdollPart3D {
        parent: number.checked_sub(1),
        position: at + Vec3::Y * (1.5 - 0.5 * f32::from(number)),
        rotation: Quat::IDENTITY,
        velocity: Vec3::X * 0.5,
        spin: Vec3::ZERO,
        weight: 1.0,
        ends: [Vec3::ZERO, Vec3::NEG_Y * 0.45],
        radius: 0.05,
        rest: Quat::IDENTITY,
        bend: Bend3D::Ball { along: Vec3::NEG_Y, front: Vec3::NEG_Z, swing: 0.6, side: 0.6, twist: 0.3 },
        apart: 0,
    };
    let parts = (0..3).map(part).collect();
    let (tone, settle_time, brace, arms, damping) = (0.0, 0.0, 0.0, [None; 2], 2.0);
    let (legs, pair, carrier) = ([None; 2], None, None);
    let (mass, friction, layer, mask) = (70.0, 0.6, 1, ALL_LAYERS);
    Ragdoll3DSetup { parts, mass, friction, settle_strength: tone, settle_time, brace_strength: brace, arms, buckle_strength: 0.0, legs, damping, layer, mask, pair, carrier }
}

#[test]
fn somebody_limp_floats_and_lies_still() {
    let mut world = pool(40.0, 0.0);
    let figure = put(&mut world, "Figure", Vec3::Y);
    // Somebody has to ask for steps.
    thing(&mut world, Vec3::X * 10.0, block(Vec3::ONE), 500.0);
    world.resources.get_or_default::<Physics3D>().set_ragdoll(figure, &limbs(Vec3::Y));
    let (mut all, mut parts) = (Vec::new(), Vec::new());
    // It goes in feet first and comes up again. All of it is one straight line, so nothing makes it fall over to any side, and its
    // limbs of half a metre hang below each other in the end.
    for second in 1..=60 {
        all.extend(listen(&mut world, (1.0 / DT).round() as u32));
        let physics = world.resources.get::<Physics3D>().unwrap();
        parts.clear();
        assert!(physics.ragdoll(figure, &mut parts));
        let heights: Vec<_> = parts.iter().map(|part| part.position.y).collect();
        println!("after {second} s the limbs are at {heights:.2?}, still {}", physics.ragdoll_rests(figure));
    }
    let own: Vec<_> = all.iter().filter(|touch| touch.entity == figure).collect();
    assert!(own.len() == 1 && own[0].began, "{own:?}");
    let physics = world.resources.get::<Physics3D>().unwrap();
    let heights: Vec<_> = parts.iter().map(|part| part.position.y).collect();
    // Flesh is nearly as heavy as water, so what hangs down may stay there. But somebody is up at the surface.
    assert!(heights.iter().all(|y| (-1.1..0.2).contains(y)) && heights.iter().any(|y| *y > -0.15), "the limbs are at {heights:?}");
    assert!(physics.ragdoll_rests(figure));
}

#[test]
fn what_floats_goes_with_the_waves() {
    let mut world = pool(200.0, 0.7);
    let buoy = Collider3D { shape: ColliderShape3D::Sphere, radius: 0.25, ..Default::default() };
    let ids = [
        thing(&mut world, Vec3::new(3.0, 0.2, 5.0), buoy, 400.0),
        thing(&mut world, Vec3::new(-9.0, 0.2, 5.0), block(Vec3::new(0.6, 0.3, 0.6)), 500.0),
        thing(&mut world, Vec3::new(-20.0, 0.2, -8.0), block(Vec3::new(6.0, 0.4, 3.0)), 500.0),
    ];
    go_on(&mut world, 10.0);
    let (mut farthest, mut low, mut high) = ([0.0f32; 3], f32::MAX, f32::MIN);
    for _ in 0..1200 {
        world.fixed_update(DT);
        let waters = world.resources.get::<Waters>().unwrap();
        for (far, id) in farthest.iter_mut().zip(ids) {
            let place = pose(&world, id).position;
            let surface = waters.surface(place).expect("it is over the water");
            *far = far.max((place.y - surface).abs());
            (low, high) = (low.min(surface), high.max(surface));
        }
        assert!(ids.iter().all(|id| !sleeps(&world, *id)));
    }
    assert!(high - low > 0.1, "there are waves, from {low} to {high}");
    assert!(farthest[0] < 0.2 && farthest[1] < 0.15 && farthest[2] < 0.35, "{farthest:?}");
    // They come to rest when the wind does.
    let sky = world.query::<Weather>().map(|(id, _)| id).next().unwrap();
    world.get_mut::<Weather>(sky).unwrap().wind = 0.0;
    go_on(&mut world, 150.0);
    let waters = world.resources.get::<Waters>().unwrap();
    assert!(waters.table(&waters.basins()[0]).is_none(), "the water is still again");
    assert!(ids.iter().all(|id| sleeps(&world, *id)));
}

/// It goes 60 m along x and a metre down on that, without a lake at its end.
fn river() -> World {
    let mut world = World::new();
    let river = put(&mut world, "River", Vec3::ZERO);
    let points = vec![Vec3::ZERO, Vec3::new(60.0, -1.0, 0.0)];
    world.add(river, Path3D { points, width: 8.0, ..Default::default() });
    world.add(river, River3D { depth: 2.0, speed: 1.5, ..Default::default() });
    world
}

#[test]
fn a_river_takes_along_what_floats() {
    let mut world = river();
    let size = Vec3::new(1.0, 0.4, 1.0);
    let id = thing(&mut world, Vec3::new(5.0, 0.2, 0.0), block(size), 500.0);
    go_on(&mut world, 10.0);
    let mut ticks = 0;
    while pose(&world, id).position.x < 50.0 {
        world.fixed_update(DT);
        ticks += 1;
        assert!(ticks < 3600, "it is only at {} after a minute", pose(&world, id).position);
        assert!(!sleeps(&world, id), "it fell asleep at {}", pose(&world, id).position);
        let at = pose(&world, id).position;
        let deep = (size.y * 0.5 - (at.y + at.x / 60.0)) / size.y;
        assert!((deep - 0.5).abs() < 0.03, "it lies {deep} deep at {at}");
        assert!(at.z.abs() < 0.5, "it is still in the middle: {at}");
    }
    let velocity = world.get::<RigidBody3D>(id).unwrap().velocity;
    assert!((velocity.x - 1.5).abs() < 0.15, "it goes with {velocity} and the water with 1.5");
}

/// What lies in a cave below a river, or beside it, has nothing to do with its water.
#[test]
fn below_and_beside_a_river_it_is_dry() {
    let mut world = river();
    for (name, middle) in [("Cave", Vec3::new(30.0, -8.0, 0.0)), ("Bank", Vec3::new(30.0, -1.5, 12.0))] {
        let floor = put(&mut world, name, middle);
        world.add(floor, block(Vec3::new(10.0, 1.0, 10.0)));
    }
    let ids = [Vec3::new(30.0, -6.9, 0.0), Vec3::new(30.0, -0.4, 12.0)].map(|at| thing(&mut world, at, block(Vec3::ONE), 300.0));
    assert!(listen(&mut world, 600).is_empty());
    for (id, y) in ids.into_iter().zip([-7.0, -0.5]) {
        assert!(sleeps(&world, id) && (height(&world, id) - y).abs() < 0.02, "it is at {}", pose(&world, id).position);
    }
}

#[test]
fn what_leaves_a_river_goes_on_in_the_lake() {
    let mut world = World::new();
    let river = put(&mut world, "River", Vec3::ZERO);
    world.add(river, Path3D { points: vec![Vec3::new(-40.0, 0.4, 0.0), Vec3::ZERO], width: 8.0, ..Default::default() });
    world.add(river, River3D { depth: 2.0, speed: 1.5, ..Default::default() });
    let lake = put(&mut world, "Lake", Vec3::new(20.0, 0.0, 0.0));
    world.add(lake, Water3D { size: Vec3::new(40.0, 4.0, 40.0), ..Default::default() });
    let id = thing(&mut world, Vec3::new(-6.0, 0.05, 0.0), block(Vec3::new(1.0, 0.4, 1.0)), 500.0);
    // The river comes to rest at its mouth, so it needs a push.
    world.get_mut::<RigidBody3D>(id).unwrap().velocity = Vec3::X * 4.0;
    let mut last = height(&world, id);
    let mut told = Vec::new();
    for tick in 0..1200 {
        world.fixed_update(DT);
        told.extend(touches(&world));
        let now = height(&world, id);
        assert!((now - last).abs() < 0.03, "tick {tick}: it went from {last} to {now}");
        last = now;
    }
    let at = pose(&world, id).position;
    assert!(at.x > 1.0 && at.y.abs() < 0.03, "it is at {at}");
    let told: Vec<_> = told.iter().map(|touch| (touch.water, touch.began)).collect();
    assert_eq!(told, [(river, true), (river, false), (lake, true)]);
}

fn codec<T: Component + serde::Serialize + serde::de::DeserializeOwned>(codecs: &mut SnapshotCodecs, tag: &str) {
    let encode = |value: &T| bincode::serialize(value).map_err(|e| e.to_string());
    codecs.component(tag, encode, |bytes| bincode::deserialize(bytes).map_err(|e| e.to_string())).unwrap();
}

fn codecs() -> SnapshotCodecs {
    let mut codecs = SnapshotCodecs::default();
    codec::<Collider3D>(&mut codecs, "collider");
    codec::<RigidBody3D>(&mut codecs, "body");
    codec::<Water3D>(&mut codecs, "water");
    codec::<Weather>(&mut codecs, "weather");
    let read = |e: bincode::Error| e.to_string();
    codecs
        .resource::<Waters>("waters", move |value| bincode::serialize(value).map_err(read), move |bytes| bincode::deserialize(bytes).map_err(read))
        .unwrap();
    codecs
        .resource::<WeatherNow>("now", move |value| bincode::serialize(value).map_err(read), move |bytes| bincode::deserialize(bytes).map_err(read))
        .unwrap();
    let shapes = Rc::new(RefCell::new(ShapeRegistry::default()));
    let write = |physics: &Physics3D, out: &mut Vec<u8>| {
        physics.encode(out);
        Ok(())
    };
    codecs
        .resource_into::<Physics3D>("physics", write, move |bytes| {
            let mut physics = Physics3D::new();
            physics.decode(bytes, &shapes.borrow()).map_err(|e| e.to_string())?;
            Ok(physics)
        })
        .unwrap();
    horizon_nature::leave_alone(&mut codecs);
    codecs
}

/// The state of the physics to the last bit, without the number of the world.
fn digest(world: &World) -> Vec<u8> {
    let mut bytes = Vec::new();
    world.resources.get::<Physics3D>().unwrap().encode(&mut bytes);
    bytes.split_off(24)
}

/// In still water and in waves, with things that sleep, that fall in later and that lie on the ground.
#[test]
fn two_runs_and_one_that_goes_back_are_the_same() {
    let start = |wind: f32| {
        let mut world = pool(60.0, wind);
        for at in 0..12 {
            let place = Vec3::new((at % 4) as f32 * 1.5, 0.5 + at as f32 * 1.7, (at / 4) as f32 * 1.4);
            let shape = match at % 4 {
                0 => block(Vec3::new(1.0, 0.5, 0.8)),
                1 => Collider3D { shape: ColliderShape3D::Sphere, radius: 0.4, ..Default::default() },
                2 => Collider3D { shape: ColliderShape3D::Cylinder, radius: 0.3, height: 0.9, ..Default::default() },
                _ => Collider3D { shape: ColliderShape3D::Capsule, radius: 0.3, height: 1.2, ..Default::default() },
            };
            thing(&mut world, place, shape, 300.0 + at as f32 * 80.0);
        }
        world
    };
    for wind in [0.0, 0.8] {
        let (mut one, mut other) = (start(wind), start(wind));
        let codecs = codecs();
        go_on(&mut one, 4.0);
        go_on(&mut other, 4.0);
        assert!(digest(&one) == digest(&other), "two runs differ after 4 s, wind {wind}");
        let there = one.snapshot(&codecs).unwrap();
        for back in 0..2 {
            for tick in 0..900 {
                one.fixed_update(DT);
                if back == 0 {
                    other.fixed_update(DT);
                }
                if tick % 60 == 59 && back == 0 {
                    assert!(digest(&one) == digest(&other), "they differ in tick {tick}, wind {wind}");
                }
            }
            assert!(digest(&one) == digest(&other), "wind {wind}, gone back {back} times");
            if back == 0 {
                one.restore(&there, &codecs).unwrap();
            }
        }
    }
}

/// A water that is somewhere else changes no bit of what lies on land.
#[test]
fn on_land_everything_is_as_without_water() {
    let run = |water: bool| {
        let mut world = World::new();
        let floor = put(&mut world, "Floor", Vec3::NEG_Y * 0.5);
        world.add(floor, block(Vec3::new(50.0, 1.0, 50.0)));
        if water {
            let lake = put(&mut world, "Lake", Vec3::new(200.0, 1.0, 0.0));
            world.add(lake, Water3D { size: Vec3::new(40.0, 5.0, 40.0), ..Default::default() });
        }
        let ids: Vec<_> = (0..6).map(|at| thing(&mut world, Vec3::new(0.3 * at as f32, 1.0 + at as f32, 0.0), block(Vec3::ONE), 500.0)).collect();
        go_on(&mut world, 5.0);
        ids.iter().map(|id| pose(&world, *id).position.to_array().map(f32::to_bits)).collect::<Vec<_>>()
    };
    assert_eq!(run(false), run(true));
}

/// What a step costs with so many things in the water.
/// `cargo test --release -p horizon-physics3d -- --ignored --nocapture what_floating_costs`.
#[test]
#[ignore = "a measurement"]
fn what_floating_costs() {
    for (name, wind) in [("still", 0.0), ("waves", 0.7)] {
        for count in [1, 100, 500] {
            for wet in [true, false] {
                let mut world = pool(200.0, wind);
                if !wet {
                    let lake = world.query::<Water3D>().map(|(id, _)| id).next().unwrap();
                    world.entity_mut(lake).unwrap().enabled = false;
                }
                for at in 0..count {
                    let place = Vec3::new((at % 25) as f32 * 4.0 - 50.0, 0.0, (at / 25) as f32 * 4.0 - 40.0);
                    thing(&mut world, place, block(Vec3::new(1.0, 0.5, 0.7)), 500.0);
                }
                let mut times: Vec<f64> = (0..240)
                    .map(|_| {
                        let from = std::time::Instant::now();
                        world.fixed_update(DT);
                        from.elapsed().as_secs_f64() * 1e6
                    })
                    .skip(5)
                    .collect();
                times.sort_by(f64::total_cmp);
                let what = if wet { name } else { "falling, no water" };
                println!("{count:4} bodies, {what}: {:.1} us in the middle, {:.1} us at most", times[times.len() / 2], times[times.len() - 1]);
            }
        }
    }
}
