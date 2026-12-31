//! Things that break in the water, in the wind and in the rain, and figures that run into them.

use glam::Vec3;
use horizon_blockout3d::pieces::Pattern;
use horizon_nature::{Happenings, SurfaceType, Water3D, Weather, What};
use horizon_scene::{EntityId, Spatial, Transform3D, World};

use crate::pieces_tests::cut_box;
use crate::*;

const DT: f32 = 1.0 / 60.0;

fn put(world: &mut World, name: &str, at: Vec3) -> EntityId {
    let id = world.spawn(name);
    world.set_spatial(id, Spatial::D3(Transform3D::at(at)));
    id
}

fn still(world: &mut World, name: &str, at: Vec3, size: Vec3) -> EntityId {
    let id = put(world, name, at);
    world.add(id, Collider3D { size, ..Default::default() });
    id
}

/// A box that stands still and breaks as things of this kind do.
fn breakable(world: &mut World, at: Vec3, size: Vec3, kind: SurfaceType, toughness: f32) -> EntityId {
    let id = still(world, "Breakable", at, size);
    let pattern = match kind {
        SurfaceType::Wood => Pattern::Splinters,
        SurfaceType::Glass | SurfaceType::Ice => Pattern::Shards,
        _ => Pattern::Lumps,
    };
    let key = ShapeKey([id.index() as u8 + 1; 32]);
    let physics = world.resources.get_or_default::<Physics3D>();
    physics.shapes_mut().insert(key, cut_box(size, Vec3::ONE, 24, pattern));
    let facts = kind.facts();
    let setup = Breakable3DSetup { pieces: key, toughness, density: facts.density, friction: facts.friction, restitution: 0.05, span: 0.0, stays: 0.0, anchored: vec![] };
    physics.set_breakable(id, &setup);
    id
}

fn physics(world: &mut World) -> &mut Physics3D {
    world.resources.get_mut::<Physics3D>().expect("there are colliders")
}

fn go_on(world: &mut World, seconds: f32) {
    (0..(seconds / DT).round() as u32).for_each(|_| world.fixed_update(DT));
}

/// The middles of all parts that are bodies, and how heavy each is.
fn parts(world: &mut World, id: EntityId) -> Vec<(Vec3, f32)> {
    let state = &mut **physics(world).state.as_mut().expect("no step is under way");
    let (breakables, sim) = (&mut state.breakables, &state.sim);
    let bodies = breakables.get_mut(&id).expect("it can break").sails().map(|(_, body, ..)| &sim.bodies[body]);
    bodies.map(|body| (convert::vec3(body.center_of_mass()), body.mass())).collect()
}

/// Every part counts by its weight.
fn middle(parts: &[(Vec3, f32)]) -> Vec3 {
    let sum = parts.iter().fold((Vec3::ZERO, 0.0), |(at, all), (place, mass)| (at + *place * *mass, all + mass));
    sum.0 / sum.1
}

/// A pool 4 m deep with its surface at zero and a floor below it.
fn pool() -> World {
    let mut world = World::new();
    let lake = put(&mut world, "Pool", Vec3::ZERO);
    world.add(lake, Water3D { size: Vec3::new(30.0, 4.0, 30.0), ..Default::default() });
    still(&mut world, "Floor", Vec3::NEG_Y * 4.5, Vec3::new(30.0, 1.0, 30.0));
    world
}

/// A hollow chest of either kind floats while it is whole. In pieces it goes by what it is made of.
#[test]
fn boards_float_and_stones_sink() {
    for (kind, floats) in [(SurfaceType::Wood, true), (SurfaceType::Ice, true), (SurfaceType::Stone, false), (SurfaceType::Glass, false)] {
        let mut world = pool();
        let id = breakable(&mut world, Vec3::Y * 0.5, Vec3::ONE, kind, 800.0);
        world.add(id, RigidBody3D { mass: Some(kind.facts().density * 0.1), ..Default::default() });
        go_on(&mut world, 6.0);
        let whole = world.entity(id).unwrap().transform3d().unwrap().position;
        assert!(whole.y > -0.5 && !physics(&mut world).is_broken(id), "{kind:?} at {whole}");
        physics(&mut world).shatter(id, None, None);
        go_on(&mut world, 20.0);
        let all = parts(&mut world, id);
        assert!(all.len() > 5, "{kind:?}: {}", all.len());
        for (place, mass) in all {
            assert!(if floats { place.y > -0.6 } else { place.y < -3.0 }, "{kind:?}: {mass} kg at {place}");
        }
    }
}

#[test]
fn pieces_that_fall_into_the_water_splash() {
    let mut world = pool();
    let id = breakable(&mut world, Vec3::Y * 3.0, Vec3::new(2.0, 0.4, 2.0), SurfaceType::Stone, 1500.0);
    go_on(&mut world, 0.1);
    let mut seen = 0;
    world.resources.get::<Happenings>().expect("water listens").since(&mut seen).for_each(drop);
    physics(&mut world).shatter(id, None, None);
    go_on(&mut world, 2.0);
    let all = world.resources.get::<Happenings>().unwrap();
    let splashes: Vec<_> = all.since(&mut seen).filter(|one| one.what == What::Splash).collect();
    assert!(splashes.len() > 5, "{} splashes", splashes.len());
    assert!(splashes.iter().all(|one| one.by == Some(id) && one.place.y.abs() < 0.2 && one.strength.is_finite()));
}

/// The rest of a crate that was afloat isn't thrown up by what carried all of it.
#[test]
fn what_is_left_of_a_crate_stays_in_the_water() {
    let mut world = pool();
    let id = breakable(&mut world, Vec3::Y * 0.5, Vec3::ONE, SurfaceType::Wood, 1200.0);
    world.add(id, RigidBody3D { mass: Some(60.0), ..Default::default() });
    go_on(&mut world, 6.0);
    physics(&mut world).shatter(id, None, None);
    for _ in 0..120 {
        world.fixed_update(DT);
        let highest = parts(&mut world, id).iter().map(|(place, _)| place.y).fold(f32::MIN, f32::max);
        assert!(highest < 1.2, "a board is {highest} m high");
    }
}

/// Behind it a crate lies in the lee, and nothing but the wind can take it far.
#[test]
fn the_wind_comes_through_a_wall_that_broke() {
    let mut world = World::new();
    let sky = world.spawn("Sky");
    world.add(sky, Weather { wind: 1.0, ..Default::default() });
    still(&mut world, "Floor", Vec3::NEG_Y * 0.5, Vec3::new(200.0, 1.0, 200.0));
    let wall = breakable(&mut world, Vec3::new(-1.5, 1.5, 0.0), Vec3::new(0.2, 3.0, 8.0), SurfaceType::Glass, 800.0);
    let id = still(&mut world, "Crate", Vec3::Y * 0.5, Vec3::ONE);
    world.add(id, RigidBody3D { mass: Some(10.0), ..Default::default() });
    go_on(&mut world, 5.0);
    let before = place(&world, id);
    assert!(before.x.abs() < 0.05 && !physics(&mut world).is_broken(wall), "{before}");
    physics(&mut world).shatter(wall, None, None);
    go_on(&mut world, 5.0);
    assert!(place(&world, id).x > 5.0, "{}", place(&world, id));
}

#[test]
fn a_gale_takes_boards_along_and_leaves_stones() {
    let gone = |kind: SurfaceType, thick: f32, wind: f32| {
        let mut world = World::new();
        still(&mut world, "Floor", Vec3::NEG_Y * 0.5, Vec3::new(200.0, 1.0, 200.0));
        let sky = world.spawn("Sky");
        world.add(sky, Weather { wind, ..Default::default() });
        // Its broad side is across the wind.
        let id = breakable(&mut world, Vec3::Y, Vec3::new(thick, 2.0, 3.0), kind, 1000.0);
        go_on(&mut world, 0.1);
        physics(&mut world).shatter(id, None, None);
        go_on(&mut world, 5.0);
        middle(&parts(&mut world, id)).x
    };
    let (calm, boards, stones) = (gone(SurfaceType::Wood, 0.03, 0.0), gone(SurfaceType::Wood, 0.03, 1.0), gone(SurfaceType::Stone, 0.5, 1.0));
    assert!(calm.abs() < 0.5, "{calm}");
    assert!(boards > 3.0, "{boards}");
    assert!(stones < 1.0, "{stones}");
}

/// Under a roof it is dry until the roof is gone, and who looks at the ground hears of one place and not of a hundred.
#[test]
fn rain_falls_through_a_roof_that_broke() {
    let mut world = World::new();
    still(&mut world, "Floor", Vec3::NEG_Y * 0.5, Vec3::new(40.0, 1.0, 40.0));
    let size = Vec3::new(6.0, 0.2, 6.0);
    let roof = breakable(&mut world, Vec3::Y * 3.0, size, SurfaceType::Wood, 1200.0);
    go_on(&mut world, 0.1);
    assert!(!physics(&mut world).reaches(Vec3::ZERO));
    let version = physics(&mut world).ground_version();
    physics(&mut world).shatter(roof, None, None);
    world.fixed_update(DT);
    assert!(physics(&mut world).reaches(Vec3::ZERO), "what falls is no roof");
    let boxes: Vec<_> = physics(&mut world).ground_changes(version).expect("nothing is forgotten").collect();
    assert_eq!(boxes.len(), 1, "{boxes:?}");
    let (low, high) = boxes[0];
    assert!(low.abs_diff_eq(Vec3::Y * 3.0 - size * 0.5, 0.05) && high.abs_diff_eq(Vec3::Y * 3.0 + size * 0.5, 0.05), "{low} {high}");
    go_on(&mut world, 3.0);
    assert!(physics(&mut world).ground_changes(version).unwrap().count() < 4, "loose pieces are no ground");
}

/// A figure of 1.8 m. Its feet are at `at`.
fn figure(world: &mut World, at: Vec3) -> EntityId {
    let id = put(world, "Figure", at);
    let shape = ColliderShape3D::Capsule;
    world.add(id, Collider3D { shape, radius: 0.3, height: 1.8, offset: Vec3::Y * 0.9, ..Default::default() });
    world.add(id, CharacterBody3D::default());
    id
}

/// Goes this way for so long, as a script would have it: it asks for the same speed in each tick, and falls.
fn walk(world: &mut World, id: EntityId, way: Vec3, seconds: f32) {
    for _ in 0..(seconds / DT).round() as u32 {
        let on_floor = physics(world).character(id).is_some_and(|state| state.on_floor);
        let body = world.get_mut::<CharacterBody3D>(id).unwrap();
        let falls = if on_floor { 0.0 } else { body.velocity.y - 9.81 * DT };
        body.velocity = way.with_y(falls);
        world.fixed_update(DT);
    }
}

fn place(world: &World, id: EntityId) -> Vec3 {
    world.entity(id).unwrap().transform3d().unwrap().position
}

fn street() -> World {
    let mut world = World::new();
    still(&mut world, "Floor", Vec3::NEG_Y * 0.5, Vec3::new(60.0, 1.0, 60.0));
    world
}

#[test]
fn a_figure_runs_through_a_pane_and_not_through_a_wall() {
    for (kind, thick, toughness, breaks) in [(SurfaceType::Glass, 0.02, 200.0, true), (SurfaceType::Stone, 0.3, 1500.0, false)] {
        let mut world = street();
        let pane = breakable(&mut world, Vec3::Y * 1.25, Vec3::new(3.0, 2.5, thick), kind, toughness);
        let runner = figure(&mut world, Vec3::Z * 3.0);
        walk(&mut world, runner, Vec3::ZERO, 0.2);
        walk(&mut world, runner, Vec3::NEG_Z * 6.0, 1.5);
        assert_eq!(physics(&mut world).is_broken(pane), breaks, "{kind:?}");
        let z = place(&world, runner).z;
        assert!(if breaks { z < -1.0 } else { z > 0.3 }, "{kind:?}: it got to {z}");
        let farthest = parts(&mut world, pane).iter().map(|(place, _)| place.length()).fold(0.0, f32::max);
        assert!(farthest < 14.0, "a shard is {farthest} m away");
    }
}

#[test]
fn whoever_leans_on_a_pane_breaks_nothing() {
    let mut world = street();
    let pane = breakable(&mut world, Vec3::Y * 1.25, Vec3::new(3.0, 2.5, 0.02), SurfaceType::Glass, 200.0);
    let one = figure(&mut world, Vec3::Z * 0.36);
    walk(&mut world, one, Vec3::NEG_Z * 0.8, 1.0);
    // Now it wants to run, but it has no room for that.
    walk(&mut world, one, Vec3::NEG_Z * 6.0, 1.0);
    assert!(!physics(&mut world).is_broken(pane));
}

#[test]
fn a_figure_falls_through_a_floor_of_glass() {
    let mut world = street();
    let floor = breakable(&mut world, Vec3::Y * 3.0, Vec3::new(4.0, 0.03, 4.0), SurfaceType::Glass, 200.0);
    let one = figure(&mut world, Vec3::Y * 6.0);
    walk(&mut world, one, Vec3::ZERO, 2.0);
    let state = physics(&mut world);
    assert!(state.is_broken(floor));
    let y = place(&world, one).y;
    assert!(y < 0.5, "it stands at {y}");
}

/// Legs take a jump. Old boards don't bear a fall from the next storey.
#[test]
fn boards_bear_a_jump_and_old_ones_no_deep_fall() {
    for (height, strength, breaks) in [(1.0, 1.0, false), (1.0, 0.5, false), (3.6, 0.5, true)] {
        let mut world = street();
        let floor = breakable(&mut world, Vec3::Y * 3.0, Vec3::new(4.0, 0.1, 4.0), SurfaceType::Wood, 1200.0 * strength);
        let one = figure(&mut world, Vec3::Y * (3.05 + height));
        walk(&mut world, one, Vec3::ZERO, 1.5);
        assert_eq!(physics(&mut world).is_broken(floor), breaks, "{height} m onto boards of strength {strength}");
    }
}

/// A platform that a script moves goes through what stands in its way.
#[test]
fn a_platform_breaks_what_it_runs_into() {
    let mut world = street();
    let wall = breakable(&mut world, Vec3::Y, Vec3::new(3.0, 2.0, 0.2), SurfaceType::Brick, 800.0);
    let cart = still(&mut world, "Cart", Vec3::new(0.0, 1.0, 2.0), Vec3::ONE);
    world.add(cart, RigidBody3D { kind: BodyKind3D::Kinematic, ..Default::default() });
    for tick in 0..90 {
        world.entity_mut(cart).unwrap().transform3d_mut().unwrap().position.z = 2.0 - tick as f32 * DT * 4.0;
        world.fixed_update(DT);
    }
    assert!(physics(&mut world).is_broken(wall));
}

/// In a storm over a lake, with a figure that runs through it all, and once with a saved game in the middle.
#[test]
fn it_goes_the_same_way_every_time() {
    let run = |saved: bool| {
        let mut world = pool();
        let sky = world.spawn("Sky");
        world.add(sky, Weather { wind: 0.8, rain: 0.7, ..Default::default() });
        let pier = breakable(&mut world, Vec3::Y * 0.6, Vec3::new(8.0, 0.1, 2.0), SurfaceType::Wood, 1200.0);
        let one = figure(&mut world, Vec3::new(-3.0, 3.0, 0.0));
        walk(&mut world, one, Vec3::X * 4.0, 0.5);
        physics(&mut world).shatter(pier, Some(Vec3::Y * 0.6), Some(3000.0));
        walk(&mut world, one, Vec3::X * 4.0, 1.0);
        if saved {
            let mut bytes = Vec::new();
            physics(&mut world).encode(&mut bytes);
            let shapes = physics(&mut world).shapes().clone();
            physics(&mut world).decode(&bytes, &shapes).unwrap();
        }
        walk(&mut world, one, Vec3::X * 4.0, 4.0);
        let mut all = Vec::new();
        assert!(physics(&mut world).pieces(pier, &mut all));
        (all, place(&world, one))
    };
    let once = run(false);
    assert!(once == run(false), "two runs differ");
    assert!(once == run(true), "it goes on in another way after it was saved");
}
