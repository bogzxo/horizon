//! What the world promises about rapier: exact rewinds, sleep and waking, layers, round shapes, and no memory
//! asked for by our part of a step.

use std::cell::Cell;

use glam::Vec2;

use crate::*;

const DT: f32 = 1.0 / 60.0;
const DOWN: Vec2 = Vec2::new(0.0, -620.0);

thread_local! {
    static RAPIER: Cell<u64> = const { Cell::new(0) };
}

/// Runs rapier's step and counts what it allocates, so that a test can leave it out.
pub(crate) fn in_rapier<T>(run: impl FnOnce() -> T) -> T {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut out = None;
        let count = allocation_counter::measure(|| out = Some(run())).count_total;
        RAPIER.set(RAPIER.get() + count);
        out.expect("it ran")
    }
    #[cfg(target_arch = "wasm32")]
    run()
}

fn world(gravity: Vec2) -> PhysicsWorld {
    let mut world = PhysicsWorld::new();
    world.set_gravity(gravity);
    world
}

fn put(world: &mut PhysicsWorld, kind: BodyKind, at: Vec2, shape: ColliderShape) -> BodyHandle {
    let body = world.create_body(kind, at);
    world.add_collider(body, shape, ColliderRole::Solid, "", false).expect("the body is there");
    body
}

fn boxed(size: Vec2) -> ColliderShape {
    ColliderShape::rectangle(Vec2::ZERO, size)
}

fn at(world: &PhysicsWorld, body: BodyHandle) -> Vec2 {
    world.body(body).expect("the body is there").position()
}

fn asleep(world: &PhysicsWorld, body: BodyHandle) -> bool {
    world.body(body).expect("the body is there").is_sleeping()
}

fn steps(world: &mut PhysicsWorld, ticks: usize) {
    for _ in 0..ticks {
        world.step(DT);
    }
}

/// Piles, balls, tiles, platforms that go every way, sensors, joints, and characters that run and jump.
struct Yard {
    world: PhysicsWorld,
    movers: Vec<BodyHandle>,
    heroes: Vec<BodyHandle>,
}

impl Yard {
    fn new() -> Self {
        let mut world = world(DOWN);
        world.set_bodies_push(true);
        for i in 0..60 {
            put(&mut world, BodyKind::Static, Vec2::new(i as f32 * 16.0, -16.0), boxed(Vec2::splat(16.0)));
        }
        for x in [-20.0, 960.0] {
            put(&mut world, BodyKind::Static, Vec2::new(x, -20.0), boxed(Vec2::new(20.0, 400.0)));
        }
        let slope = ColliderShape::slope(Vec2::ZERO, 60.0, 30.0, true);
        put(&mut world, BodyKind::Static, Vec2::new(500.0, 0.0), slope);
        let movers = (0..3)
            .map(|i| {
                let body = world.create_body(BodyKind::Kinematic, Vec2::new(200.0 + i as f32 * 250.0, 30.0));
                world.add_collider(body, boxed(Vec2::new(60.0, 6.0)), ColliderRole::Solid, "", i != 1).unwrap();
                body
            })
            .collect();
        for i in 0..40 {
            let spot = Vec2::new(60.0 + (i % 10) as f32 * 85.0, 2.0 + (i / 10) as f32 * 14.0);
            let shape = if i % 4 == 3 { ColliderShape::circle(Vec2::splat(5.0), 5.0) } else { boxed(Vec2::splat(10.0)) };
            let body = put(&mut world, BodyKind::Dynamic, spot, shape);
            world.body_mut(body).unwrap().set_continuous_collision(i % 7 == 0);
        }
        let (a, b) = (Vec2::new(400.0, 150.0), Vec2::new(420.0, 150.0));
        let a = put(&mut world, BodyKind::Dynamic, a, boxed(Vec2::splat(8.0)));
        let b = put(&mut world, BodyKind::Dynamic, b, boxed(Vec2::splat(8.0)));
        world.add_joint(Joint::Distance(DistanceJoint2D::new(a, Some(b), 20.0)));
        let heroes = (0..4)
            .map(|i| {
                let hero = put(
                    &mut world,
                    BodyKind::Dynamic,
                    Vec2::new(30.0 + i as f32 * 210.0, 60.0),
                    boxed(Vec2::new(10.0, 20.0)),
                );
                let feet = ColliderShape::rectangle(Vec2::new(1.0, -1.0), Vec2::new(8.0, 1.5));
                world.add_collider(hero, feet, ColliderRole::Sensor, "feet", false).unwrap();
                let body = world.body_mut(hero).unwrap();
                body.set_character_contacts(true);
                body.set_mass(1.0 + i as f32);
                hero
            })
            .collect();
        Self { world, movers, heroes }
    }

    /// What the game does in a tick follows from its number alone.
    fn tick(world: &mut PhysicsWorld, movers: &[BodyHandle], heroes: &[BodyHandle], tick: usize) {
        let way = if (tick / 80).is_multiple_of(2) { 1.0 } else { -1.0 };
        for (i, &body) in movers.iter().enumerate() {
            let speed = [Vec2::new(50.0, 0.0), Vec2::new(0.0, 40.0), Vec2::new(30.0, 25.0)][i] * way;
            world.body_mut(body).unwrap().set_velocity(speed);
        }
        for (i, &hero) in heroes.iter().enumerate() {
            let body = world.body_mut(hero).unwrap();
            let run = if ((tick + i * 31) / 100).is_multiple_of(2) { 90.0 } else { -90.0 };
            let up = if (tick + i * 17).is_multiple_of(70) { 215.0 } else { body.velocity().y };
            body.set_velocity(Vec2::new(run, up));
            body.set_ignore_one_way((tick + i * 40) % 160 < 10);
        }
        if tick == 330 {
            let blast = Vec2::new(480.0, 0.0);
            world.apply_radial_impulse(blast, 120.0, 150.0, RadialTargets::Bodies, None);
        }
        world.step(DT);
    }
}

/// All there is to see from outside, bit by bit.
fn seen(world: &PhysicsWorld) -> (Vec<[u32; 4]>, String) {
    let bodies = world.bodies().map(|b| {
        let (p, v) = (b.position(), b.velocity());
        [p.x.to_bits(), p.y.to_bits(), v.x.to_bits(), v.y.to_bits()]
    });
    (bodies.collect(), format!("{:?}", world.contact_events()))
}

#[cfg(feature = "scene")]
fn copied(world: &PhysicsWorld) -> (PhysicsWorld, Vec<u8>) {
    let mut bytes = vec![];
    crate::kept::encode(world, world, &mut bytes).expect("it can be written");
    let plain = horizon_scene::encode_snapshot_state(world).expect("it can be written");
    let wrong = bytes.iter().zip(&plain).position(|(a, b)| a != b);
    assert!(bytes == plain, "what is kept is out of date at {wrong:?} of {} in step {}", plain.len(), world.sim.steps);
    let mut copy: PhysicsWorld = horizon_scene::decode_snapshot_state(&bytes).expect("it can be read");
    copy.restore_caches();
    (copy, bytes)
}

#[cfg(feature = "scene")]
#[test]
fn a_rewound_world_does_the_same_again_to_the_bit() {
    let Yard { mut world, movers, heroes } = Yard::new();
    let mut kept: Vec<(usize, PhysicsWorld)> = vec![];
    let (mut slept, mut stirred) = (0, false);
    for tick in 0..600 {
        if tick % 60 == 7 {
            kept.push((tick, copied(&world).0));
        }
        Yard::tick(&mut world, &movers, &heroes, tick);
        let now = seen(&world);
        for (from, copy) in &mut kept {
            Yard::tick(copy, &movers, &heroes, tick);
            let again = seen(copy);
            assert!(now.0 == again.0, "bodies after tick {tick}, gone back to at {from}");
            assert!(now.1 == again.1, "events after tick {tick}, gone back to at {from}");
        }
        kept.retain(|(from, _)| tick < from + 200);
        let sleeping = world.bodies().filter(|b| b.is_sleeping()).count();
        stirred |= sleeping < slept;
        slept = sleeping;
    }
    assert!(stirred, "nothing slept and woke, so this says little");
}

/// A snapshot of a snapshot is the same, and so is one of the two worlds after they went on.
#[cfg(feature = "scene")]
#[test]
fn a_snapshot_holds_all_there_is() {
    let Yard { mut world, movers, heroes } = Yard::new();
    (0..100).for_each(|tick| Yard::tick(&mut world, &movers, &heroes, tick));
    let (mut copy, bytes) = copied(&world);
    assert!(copied(&copy).1 == bytes, "written again");
    for tick in 100..160 {
        Yard::tick(&mut world, &movers, &heroes, tick);
        Yard::tick(&mut copy, &movers, &heroes, tick);
    }
    assert!(copied(&copy).1 == copied(&world).1, "60 ticks on");
}

/// A pile on a crate on a floor, which has gone to sleep.
fn pile() -> (PhysicsWorld, BodyHandle, Vec<BodyHandle>) {
    let mut world = world(DOWN);
    let floor = put(&mut world, BodyKind::Static, Vec2::new(-50.0, -10.0), boxed(Vec2::new(100.0, 10.0)));
    let crates: Vec<_> = (0..4)
        .map(|i| put(&mut world, BodyKind::Dynamic, Vec2::new(0.0, i as f32 * 11.0), boxed(Vec2::splat(10.0))))
        .collect();
    steps(&mut world, 240);
    for (i, body) in crates.iter().enumerate() {
        let y = at(&world, *body).y;
        assert!((y - i as f32 * 10.0).abs() < 0.2, "crate {i} stands at {y}");
        assert!(asleep(&world, *body), "crate {i} is awake");
    }
    (world, floor, crates)
}

/// A heap of crates and balls comes to rest and sleeps, and its contacts go on without a break from then on.
#[test]
fn a_heap_comes_to_rest() {
    let mut world = world(DOWN);
    put(&mut world, BodyKind::Static, Vec2::new(-100.0, -10.0), boxed(Vec2::new(200.0, 10.0)));
    for x in [-110.0, 100.0] {
        put(&mut world, BodyKind::Static, Vec2::new(x, -10.0), boxed(Vec2::new(10.0, 400.0)));
    }
    for i in 0..100usize {
        let spot = Vec2::new((i * 37 % 180) as f32 - 90.0, 5.0 + i as f32 * 3.0);
        let size = 5.0 + (i * 13 % 7) as f32;
        let shape =
            if i % 3 == 0 { ColliderShape::circle(Vec2::splat(4.0), size * 0.5) } else { boxed(Vec2::splat(size)) };
        put(&mut world, BodyKind::Dynamic, spot, shape);
    }
    for second in 1..=12 {
        let mut enters = 0;
        for _ in 0..60 {
            world.step(DT);
            enters += world.contact_events().iter().filter(|e| e.phase != ContactPhase::Stay).count();
        }
        let awake = world.bodies().filter(|b| b.kind() == BodyKind::Dynamic && !b.is_sleeping()).count();
        println!("second {second}: {awake} awake, {enters} contacts begun or ended");
        if awake == 0 && enters == 0 {
            return;
        }
    }
    panic!("it is still moving");
}

#[test]
fn a_pile_wakes_when_its_floor_goes() {
    type Change = fn(&mut PhysicsWorld, BodyHandle);
    let changes: [(&str, Change); 4] = [
        ("removed", |world, floor| assert!(world.remove_body(floor))),
        ("switched off", |world, floor| assert!(world.set_body_enabled(floor, false))),
        ("moved away", |world, floor| world.body_mut(floor).unwrap().set_position(Vec2::new(500.0, -10.0))),
        ("on another layer", |world, floor| {
            let filter = CollisionFilter { layer: 2, mask: 0, ..world.body(floor).unwrap().filter() };
            world.body_mut(floor).unwrap().set_filter(filter);
        }),
    ];
    for (what, change) in changes {
        let (mut world, floor, crates) = pile();
        change(&mut world, floor);
        steps(&mut world, 30);
        for body in crates {
            assert!(at(&world, body).y < -10.0, "the floor is {what}, and a crate is at {}", at(&world, body));
        }
    }
}

#[test]
fn a_sleeping_crate_moves_when_it_is_told_to() {
    let (mut world, _, crates) = pile();
    let top = crates[3];
    world.body_mut(top).unwrap().set_velocity(Vec2::new(60.0, 0.0));
    steps(&mut world, 10);
    assert!(at(&world, top).x > 3.0, "it is at {}", at(&world, top));
}

#[test]
fn only_layers_that_both_ask_for_meet() {
    for (layer, mask, group, falls) in [(1, 1, 0, false), (1, 2, 0, true), (2, 1, 0, true), (1, 1, 5, true)] {
        for flush in [false, true] {
            let mut world = world(DOWN);
            let floor = put(&mut world, BodyKind::Static, Vec2::ZERO, boxed(Vec2::new(100.0, 10.0)));
            world.body_mut(floor).unwrap().set_filter(CollisionFilter { layer: 1, mask: 1, group });
            let body = put(&mut world, BodyKind::Dynamic, Vec2::new(20.0, 12.0), boxed(Vec2::splat(10.0)));
            let record = world.body_mut(body).unwrap();
            record.set_filter(CollisionFilter { layer, mask, group });
            record.set_character_contacts(flush);
            steps(&mut world, 60);
            let fell = at(&world, body).y < 0.0;
            assert_eq!(fell, falls, "layer {layer}, mask {mask}, group {group}, flush {flush}");
        }
    }
}

/// Two characters without pushing: the one that would end in the other stays where it was, hands on what its
/// restitution leaves, and goes on along the other axis.
#[test]
fn a_character_that_meets_another_stays_where_it_was() {
    let mut world = world(Vec2::ZERO);
    let [one, other] = [0.0, 11.0].map(|x| {
        let body = put(&mut world, BodyKind::Dynamic, Vec2::new(x, 0.0), boxed(Vec2::splat(10.0)));
        let record = world.body_mut(body).unwrap();
        record.set_character_contacts(true);
        record.set_material(BodyMaterial { restitution: 0.5, ..record.material() });
        body
    });
    world.body_mut(one).unwrap().set_velocity(Vec2::new(120.0, 60.0));
    world.step(DT);
    assert_eq!(at(&world, one), Vec2::new(0.0, 1.0));
    assert_eq!(world.body(one).unwrap().velocity(), Vec2::new(-60.0, 60.0));
    assert_eq!(at(&world, other), Vec2::new(12.0, 0.0));
    let met = world.contact_events().iter().filter(|e| e.phase == ContactPhase::Enter).count();
    assert_eq!(met, 2);
}

/// A ball that hangs over an edge rolls off where a box stays.
#[test]
fn a_ball_is_round() {
    for flush in [false, true] {
        let mut world = world(DOWN);
        put(&mut world, BodyKind::Static, Vec2::new(-50.0, -10.0), boxed(Vec2::new(50.0, 10.0)));
        let ball = ColliderShape::circle(Vec2::ZERO, 5.0);
        let ball = put(&mut world, BodyKind::Dynamic, Vec2::new(4.0, 6.0), ball);
        world.body_mut(ball).unwrap().set_character_contacts(flush);
        steps(&mut world, 1);
        // Its lowest point hangs over nothing, and it goes under the edge before it touches it.
        let mut lowest = f32::MAX;
        for _ in 0..30 {
            world.step(DT);
            lowest = lowest.min(at(&world, ball).y);
        }
        assert!(lowest < 4.0, "flush {flush}: it is held at {lowest}");
    }
}

/// A crate comes up through a one way platform and lands on it.
#[test]
fn a_crate_thrown_up_lands_on_a_one_way_platform() {
    let mut world = world(DOWN);
    let deck = world.create_body(BodyKind::Static, Vec2::new(-50.0, 20.0));
    world.add_collider(deck, boxed(Vec2::new(100.0, 5.0)), ColliderRole::Solid, "", true).unwrap();
    let body = put(&mut world, BodyKind::Dynamic, Vec2::ZERO, boxed(Vec2::splat(10.0)));
    world.body_mut(body).unwrap().set_velocity(Vec2::new(0.0, 230.0));
    steps(&mut world, 120);
    let y = at(&world, body).y;
    assert!((y - 25.0).abs() < 0.1, "it is at {y}");
    world.body_mut(body).unwrap().set_ignore_one_way(true);
    steps(&mut world, 30);
    assert!(at(&world, body).y < 15.0, "it was let through and is at {}", at(&world, body));
}

/// Prints what a step allocates, and holds this crate's part of it to nothing.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_warm_step_allocates_nothing_of_its_own() {
    let Yard { mut world, movers, heroes } = Yard::new();
    (0..640).for_each(|tick| Yard::tick(&mut world, &movers, &heroes, tick));
    // The list of what a collider touches gets room when it is first needed.
    let room = |world: &PhysicsWorld| -> usize {
        world.colliders.iter().filter_map(|s| s.value.as_ref()).map(|c| c.active_contacts.capacity()).sum()
    };
    let (mut ours, mut rapiers, mut grew) = (0, 0, 0);
    for tick in 640..960 {
        RAPIER.set(0);
        let before = room(&world);
        let all = allocation_counter::measure(|| Yard::tick(&mut world, &movers, &heroes, tick)).count_total;
        rapiers = rapiers.max(RAPIER.get());
        if room(&world) == before {
            ours = ours.max(all - RAPIER.get());
        } else {
            grew += 1;
        }
    }
    println!("allocations in a warm step: {ours} of ours, {rapiers} of rapier's, {grew} of 320 steps with a first touch");
    assert_eq!(ours, 0);
    assert!(grew < 10);
}

/// The large scene of `tests/feel.rs`: tiles in floors with gaps, platforms, crates and characters.
#[cfg(feature = "scene")]
fn town() -> Yard {
    let mut world = world(DOWN);
    for i in 0..2000 {
        let (x, row) = (i % 200, i / 200);
        if x % 23 != 22 {
            put(&mut world, BodyKind::Static, Vec2::new(x as f32 * 16.0, row as f32 * -96.0 - 16.0), boxed(Vec2::splat(16.0)));
        }
    }
    let place = |i: usize, of: usize| Vec2::new((i as f32 + 0.5) / of as f32 * 3200.0, (i % 10) as f32 * -96.0);
    let movers = (0..40)
        .map(|i| {
            let body = world.create_body(BodyKind::Kinematic, place(i, 40) + Vec2::new(0.0, 30.0));
            world.add_collider(body, boxed(Vec2::new(48.0, 8.0)), ColliderRole::Solid, "", true).unwrap();
            body
        })
        .collect();
    for i in 0..400 {
        let shape = if i % 3 == 0 { ColliderShape::circle(Vec2::splat(5.0), 5.0) } else { boxed(Vec2::splat(10.0)) };
        put(&mut world, BodyKind::Dynamic, place(i, 400) + Vec2::new(0.0, 45.0), shape);
    }
    let heroes = (0..50)
        .map(|i| {
            let body = put(&mut world, BodyKind::Dynamic, place(i, 50) + Vec2::new(3.0, 20.0), boxed(Vec2::new(12.0, 20.0)));
            world.body_mut(body).unwrap().set_character_contacts(true);
            body
        })
        .collect();
    Yard { world, movers, heroes }
}

/// Scenery that is moved, changed, switched off, taken away and put back, with a snapshot before and after every step.
#[cfg(feature = "scene")]
#[test]
fn what_a_snapshot_keeps_of_the_scenery_is_never_out_of_date() {
    let Yard { mut world, movers, heroes } = Yard::new();
    let tiles: Vec<_> = world.bodies().filter(|b| b.kind() == BodyKind::Static).map(|b| b.handle()).collect();
    let part = |world: &PhysicsWorld, body| world.body(body).unwrap().colliders()[0];
    let mut most = 0;
    for tick in 0..500 {
        let tile = tiles[20 + tick / 10 % 30];
        match tick % 110 {
            10 => world.body_mut(tile).unwrap().set_position(Vec2::new(300.0, -12.0)),
            20 => assert!(world.set_body_enabled(tile, false)),
            30 => assert!(world.set_body_enabled(tiles[21 + (tick / 10 - 2) % 29], true)),
            40 => {
                let filter = CollisionFilter { layer: 2, mask: 6, ..Default::default() };
                world.body_mut(tile).unwrap().set_filter(filter);
            }
            50 => {
                let part = part(&world, tiles[3]);
                *world.collider_mut(part).unwrap().shape_mut() = ColliderShape::circle(Vec2::splat(8.0), 9.0);
            }
            60 => {
                let more = boxed(Vec2::new(4.0, 30.0));
                let more = world.add_collider(tiles[4], more, ColliderRole::Solid, "more", false).unwrap();
                world.step(DT);
                copied(&world);
                assert!(world.remove_collider(more));
            }
            70 => {
                // What moves takes the place of what stood, and the other way round.
                let old = put(&mut world, BodyKind::Static, Vec2::new(100.0, 90.0), boxed(Vec2::splat(9.0)));
                (0..4).for_each(|_| world.step(DT));
                copied(&world);
                assert!(world.remove_body(old));
                let new = put(&mut world, BodyKind::Dynamic, Vec2::new(100.0, 90.0), boxed(Vec2::splat(9.0)));
                assert_eq!(new.index, old.index);
                for _ in 0..4 {
                    world.step(DT);
                    copied(&world);
                }
                assert!(world.remove_body(new));
                put(&mut world, BodyKind::Static, Vec2::new(100.0, 90.0), boxed(Vec2::splat(9.0)));
            }
            80 => world.set_gravity(DOWN * if tick % 220 < 110 { 0.9 } else { 1.0 }),
            100 => world = copied(&world).0,
            _ => {}
        }
        copied(&world);
        Yard::tick(&mut world, &movers, &heroes, tick);
        copied(&world);
        let lists = [&world.kept_bodies, &world.kept_colliders, &world.sim.kept_bodies, &world.sim.kept_colliders];
        most = most.max(lists.map(|list| list.count()).into_iter().min().unwrap());
    }
    assert!(most > 30, "only {most} of {} tiles were kept, so this says little", tiles.len());
}

/// What the snapshot of a step costs while the large scene is played, and what reading it back does.
#[cfg(feature = "scene")]
#[test]
#[ignore = "measures"]
fn snapshot_cost() {
    use std::time::Instant;
    let Yard { mut world, movers, .. } = town();
    let (mut bytes, mut news) = (vec![], vec![]);
    let (mut writes, mut plain, mut reads, mut size) = (vec![], vec![], vec![], 0);
    for tick in 0..400 {
        for &body in &movers {
            world.body_mut(body).unwrap().set_velocity(Vec2::new(if tick / 80 % 2 == 0 { 40.0 } else { -40.0 }, 0.0));
        }
        world.step(DT);
        let began = Instant::now();
        bytes.clear();
        crate::kept::encode(&world, &world, &mut bytes).unwrap();
        writes.push(began.elapsed());
        let began = Instant::now();
        let mut fresh = vec![];
        crate::kept::encode(&world, &world, &mut fresh).unwrap();
        news.push(began.elapsed());
        if tick % 10 == 0 {
            let began = Instant::now();
            assert!(horizon_scene::encode_snapshot_state(&world).as_ref() == Ok(&bytes));
            plain.push(began.elapsed());
            let began = Instant::now();
            drop(horizon_scene::decode_snapshot_state::<PhysicsWorld>(&bytes).unwrap());
            reads.push(began.elapsed());
        }
        size = bytes.len();
    }
    let [write, new, plain, read] = [writes, news, plain, reads].map(|mut all| {
        all.sort();
        format!("{:?} (at most {:?})", all[all.len() / 2], all[all.len() - 1])
    });
    println!("{size} bytes, written in {write}, into new memory in {new}, without what is kept in {plain}, read in {read}");
}
