//! Deterministic physics, slots and pump order. The C# world is stepped by `UpdatePhysics` and its fixtures are
//! plain objects; the Rust world hands out generational handles, and the scene glue collects the events of every
//! step of a frame. These facts check what the C# tests above rely on without saying so, with C# expected values
//! (`Physics2DUpgradeTests`, `OneWayPlatformTests`) kept in the scenes they are built from.
use glam::Vec2;
#[cfg(feature = "scene")]
use horizon_physics2d::PhysicsWorld2D;
use horizon_physics2d::{BodyKind, ColliderRole, ColliderShape, ContactPhase, PhysicsWorld};

use crate::common::*;

/// A busy scene: a floor, a one way platform, a kinematic carrier, a sensor and a few boxes dropped on them.
fn busy_scene() -> (PhysicsWorld, Vec<horizon_physics2d::BodyHandle>) {
    let mut world = world_with_gravity(Vec2::new(0.0, -600.0));

    let floor = create(&mut world, BodyKind::Static, Vec2::ZERO);
    rect(
        &mut world,
        floor,
        Vec2::new(-300.0, -20.0),
        Vec2::new(600.0, 20.0),
    );
    let platform = create(&mut world, BodyKind::Static, Vec2::ZERO);
    one_way_rect(
        &mut world,
        platform,
        Vec2::new(-40.0, 52.0),
        Vec2::new(100.0, 8.0),
    );

    let carrier = create(&mut world, BodyKind::Kinematic, Vec2::new(-200.0, 0.0));
    rect(
        &mut world,
        carrier,
        Vec2::new(-30.0, -10.0),
        Vec2::new(60.0, 10.0),
    );
    set_velocity(&mut world, carrier, Vec2::new(40.0, 0.0));

    let mut dynamic = Vec::new();
    for i in 0..8 {
        let body = create(
            &mut world,
            BodyKind::Dynamic,
            Vec2::new(-150.0 + i as f32 * 37.0, 80.0 + i as f32 * 15.0),
        );
        set_restitution(&mut world, body, 0.25);
        set_character_contacts(&mut world, body, i % 2 == 0);
        rect(
            &mut world,
            body,
            Vec2::new(-6.0, 0.0),
            Vec2::new(12.0, 12.0),
        );
        sensor_rect(
            &mut world,
            body,
            Vec2::new(-5.0, -3.0),
            Vec2::new(10.0, 3.0),
            "feet",
        );
        set_velocity(&mut world, body, Vec2::new(i as f32 * 5.0 - 15.0, 0.0));
        dynamic.push(body);
    }
    (world, dynamic)
}

fn snapshot(world: &PhysicsWorld, bodies: &[horizon_physics2d::BodyHandle]) -> Vec<[u32; 4]> {
    bodies
        .iter()
        .map(|&b| {
            let (p, v) = (position(world, b), velocity(world, b));
            [p.x.to_bits(), p.y.to_bits(), v.x.to_bits(), v.y.to_bits()]
        })
        .collect()
}

/// Two worlds built and stepped the same way end up bit for bit the same on every tick, events included.
#[test]
fn the_same_scene_stepped_twice_gives_the_same_bits_every_tick() {
    let (mut one, bodies_one) = busy_scene();
    let (mut two, bodies_two) = busy_scene();

    for tick in 0..300 {
        one.step(1.0 / 120.0);
        two.step(1.0 / 120.0);
        assert_eq!(
            snapshot(&one, &bodies_one),
            snapshot(&two, &bodies_two),
            "diverged on tick {tick}"
        );

        let events = |world: &PhysicsWorld| -> Vec<(ContactPhase, u32, bool)> {
            world
                .contact_events()
                .iter()
                .map(|e| (e.phase, e.body.index(), e.contact.is_trigger))
                .collect()
        };
        let (mut a, mut b) = (events(&one), events(&two));
        // The contacts are kept in the order they were recorded, so the events come out in the same
        // order too, and not only as the same set
        assert_eq!(a, b, "event order diverged on tick {tick}");
        a.sort_by_key(|e| (e.1, e.0 as u8, e.2));
        b.sort_by_key(|e| (e.1, e.0 as u8, e.2));
        assert_eq!(a, b, "events diverged on tick {tick}");
    }
}

/// The order bodies were made in is the order they are stepped in: a body made first and one made second, set
/// up the same, fall the same way whichever comes first.
#[test]
fn bodies_far_apart_do_not_depend_on_the_order_they_were_made_in() {
    let build = |reverse: bool| {
        let mut world = world_with_gravity(Vec2::new(0.0, -300.0));
        let floor = create(&mut world, BodyKind::Static, Vec2::ZERO);
        rect(
            &mut world,
            floor,
            Vec2::new(-500.0, -10.0),
            Vec2::new(1000.0, 10.0),
        );
        let mut at = [Vec2::new(-200.0, 40.0), Vec2::new(200.0, 70.0)];
        if reverse {
            at.reverse();
        }
        let handles: Vec<_> = at
            .iter()
            .map(|&p| {
                let body = create(&mut world, BodyKind::Dynamic, p);
                rect(
                    &mut world,
                    body,
                    Vec2::new(-5.0, 0.0),
                    Vec2::new(10.0, 10.0),
                );
                (p, body)
            })
            .collect();
        step(&mut world, 120, 1.0 / 120.0);
        let mut settled: Vec<(u32, u32)> = handles
            .iter()
            .map(|&(p, body)| (p.x.to_bits(), position(&world, body).y.to_bits()))
            .collect();
        settled.sort();
        settled
    };

    assert_eq!(build(false), build(true));
}

/// Slots: a removed body's handle is dead for good, and the slot it left is reused by a new body without the old
/// handle ever reaching it. Its colliders go with it.
#[test]
fn a_removed_handle_stays_dead_when_its_slot_is_reused() {
    let mut world = PhysicsWorld::new();
    let first = create(&mut world, BodyKind::Dynamic, Vec2::new(1.0, 2.0));
    let first_collider = rect(&mut world, first, Vec2::ZERO, Vec2::new(4.0, 4.0));

    assert!(world.remove_body(first));
    assert!(!world.remove_body(first), "removed twice");
    assert!(world.body(first).is_none());
    assert!(world.collider(first_collider).is_none());

    let second = create(&mut world, BodyKind::Dynamic, Vec2::new(9.0, 9.0));
    assert!(world.body(second).is_some());
    assert!(
        world.body(first).is_none(),
        "the old handle reached the body that took its slot"
    );
    assert!(world.body_mut(first).is_none());
    assert!(
        world
            .add_collider(
                first,
                ColliderShape::rectangle(Vec2::ZERO, Vec2::ONE),
                ColliderRole::Solid,
                "",
                false
            )
            .is_none(),
        "a collider was added to a dead handle"
    );
    assert_eq!(1, world.bodies().count());
}

/// Pump order: several fixed steps in one frame lose no transition. The enter of the first step and the exit of
/// a later one both reach the frame, in the order the steps ran. `PhysicsWorld2D` is the scene glue, so this is
/// the one case here that needs the `scene` feature.
#[cfg(feature = "scene")]
#[test]
fn the_events_of_every_step_of_a_frame_arrive_in_step_order() {
    let mut physics = PhysicsWorld2D::new();
    physics.world.set_gravity(Vec2::ZERO);

    let wall = create(&mut physics.world, BodyKind::Static, Vec2::new(20.0, 0.0));
    rect(
        &mut physics.world,
        wall,
        Vec2::new(0.0, -20.0),
        Vec2::new(10.0, 40.0),
    );
    let mover = create(&mut physics.world, BodyKind::Dynamic, Vec2::new(10.0, 0.0));
    set_restitution(&mut physics.world, mover, 0.0);
    rect(
        &mut physics.world,
        mover,
        Vec2::new(-5.0, -5.0),
        Vec2::new(10.0, 10.0),
    );

    set_velocity(&mut physics.world, mover, Vec2::new(600.0, 0.0));
    physics.step(1.0 / 60.0);
    set_velocity(&mut physics.world, mover, Vec2::new(-600.0, 0.0));
    physics.step(1.0 / 60.0);

    let phases: Vec<ContactPhase> = physics
        .events()
        .iter()
        .filter(|e| e.body == mover && !e.contact.is_trigger)
        .map(|e| e.phase)
        .collect();
    assert_eq!(vec![ContactPhase::Enter, ContactPhase::Exit], phases);
}
