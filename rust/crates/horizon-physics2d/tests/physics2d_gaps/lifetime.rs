//! Bodies and colliders that are removed, and bodies that are switched off and on again.
//! C#: `PhysicsWorld.RemoveBody`, the fixture lists of `PhysicsBodyComponent2D` and the
//! `Enabled` of a component. In C# a switched off body went on being simulated, here it is out of
//! the simulation until it is switched on.

use glam::Vec2;
use horizon_physics2d::{
    BodyKind, ContactPhase, DistanceJoint2D, Joint, PhysicsWorld, RadialTargets,
};

use crate::common::*;

const STEP: f32 = 1.0 / 60.0;

fn box_on_floor() -> (
    PhysicsWorld,
    horizon_physics2d::BodyHandle,
    horizon_physics2d::BodyHandle,
) {
    let mut world = world_with_gravity(Vec2::new(0.0, -600.0));
    let floor = create(&mut world, BodyKind::Static, Vec2::ZERO);
    rect(
        &mut world,
        floor,
        Vec2::new(-500.0, -50.0),
        Vec2::new(1000.0, 50.0),
    );
    let body = create(&mut world, BodyKind::Dynamic, Vec2::new(0.0, 0.5));
    rect(
        &mut world,
        body,
        Vec2::new(-5.0, 0.0),
        Vec2::new(10.0, 10.0),
    );
    step(&mut world, 20, STEP);
    (world, floor, body)
}

fn exits_for(world: &PhysicsWorld, body: horizon_physics2d::BodyHandle) -> usize {
    world
        .contact_events()
        .iter()
        .filter(|e| e.body == body && e.phase == ContactPhase::Exit && !e.contact.is_trigger)
        .count()
}

/// The one left standing is told the other is gone, on the next step.
#[test]
fn removing_a_body_ends_its_contacts_for_the_other_side() {
    let (mut world, floor, body) = box_on_floor();
    assert!(is_touching(
        &world,
        world.body(body).unwrap().colliders()[0]
    ));
    assert!(world.remove_body(floor));
    world.step(STEP);
    assert_eq!(1, exits_for(&world, body));
    // And it is told once
    world.step(STEP);
    assert_eq!(0, exits_for(&world, body));
}

/// A collider taken off a body no longer collides, and what it held up falls on.
#[test]
fn a_removed_collider_stops_colliding() {
    let mut world = world_with_gravity(Vec2::new(0.0, -600.0));
    let floor = create(&mut world, BodyKind::Static, Vec2::ZERO);
    let tile = rect(
        &mut world,
        floor,
        Vec2::new(-500.0, -50.0),
        Vec2::new(1000.0, 50.0),
    );
    let body = create(&mut world, BodyKind::Dynamic, Vec2::new(0.0, 0.5));
    rect(
        &mut world,
        body,
        Vec2::new(-5.0, 0.0),
        Vec2::new(10.0, 10.0),
    );
    step(&mut world, 30, STEP);
    assert_in_range(position(&world, body).y, -1.0, 1.0, "standing on it");

    assert!(world.remove_collider(tile));
    assert!(world.collider(tile).is_none());
    assert!(world.body(floor).unwrap().colliders().is_empty());
    assert!(!world.remove_collider(tile), "a collider goes once");
    step(&mut world, 30, STEP);
    assert!(
        position(&world, body).y < -20.0,
        "it fell through where the floor was"
    );
}

/// Out of the simulation: it stays where it was with the speed it had, and picks up from there.
#[test]
fn a_disabled_body_stands_still_and_carries_on_where_it_was() {
    let mut world = world_with_gravity(Vec2::new(0.0, -600.0));
    let body = create(&mut world, BodyKind::Dynamic, Vec2::new(0.0, 100.0));
    rect(
        &mut world,
        body,
        Vec2::new(-5.0, 0.0),
        Vec2::new(10.0, 10.0),
    );
    step(&mut world, 10, STEP);
    let (at, going) = (position(&world, body), velocity(&world, body));
    assert!(at.y < 100.0);

    assert!(world.set_body_enabled(body, false));
    assert!(!world.is_body_enabled(body));
    step(&mut world, 30, STEP);
    assert_eq!(at, position(&world, body));
    assert_eq!(going, velocity(&world, body));

    assert!(world.set_body_enabled(body, true));
    step(&mut world, 5, STEP);
    assert!(position(&world, body).y < at.y);
    assert!(velocity(&world, body).y < going.y);
}

/// A switched off wall is not in the way, and is again when it comes back.
#[test]
fn a_disabled_wall_lets_bodies_through_and_stops_them_again_when_enabled() {
    let mut world = world_with_gravity(Vec2::ZERO);
    let wall = create(&mut world, BodyKind::Static, Vec2::new(50.0, 0.0));
    rect(
        &mut world,
        wall,
        Vec2::new(-5.0, -50.0),
        Vec2::new(10.0, 100.0),
    );
    let walker = create(&mut world, BodyKind::Dynamic, Vec2::ZERO);
    set_restitution(&mut world, walker, 0.0);
    rect(
        &mut world,
        walker,
        Vec2::new(-5.0, -5.0),
        Vec2::new(10.0, 10.0),
    );
    set_velocity(&mut world, walker, Vec2::new(60.0, 0.0));

    step(&mut world, 30, STEP);
    assert!(position(&world, walker).x < 41.0, "stopped by the wall");

    world.set_body_enabled(wall, false);
    step(&mut world, 120, STEP);
    set_velocity(&mut world, walker, Vec2::new(60.0, 0.0));
    step(&mut world, 120, STEP);
    assert!(position(&world, walker).x > 80.0, "went through");

    // Back at the wall's side of it, the wall stops it again
    set_position(&mut world, walker, Vec2::ZERO);
    set_velocity(&mut world, walker, Vec2::new(60.0, 0.0));
    world.set_body_enabled(wall, true);
    step(&mut world, 60, STEP);
    assert!(position(&world, walker).x < 41.0);
}

/// Queries and triggers do not see what is switched off.
#[test]
fn a_disabled_body_is_not_found_by_queries_or_triggers() {
    let mut world = world_with_gravity(Vec2::ZERO);
    let target = create(&mut world, BodyKind::Static, Vec2::new(30.0, 0.0));
    rect(
        &mut world,
        target,
        Vec2::new(-5.0, -5.0),
        Vec2::new(10.0, 10.0),
    );
    let sensor_body = create(&mut world, BodyKind::Dynamic, Vec2::new(30.0, 0.0));
    sensor_rect(
        &mut world,
        sensor_body,
        Vec2::new(-8.0, -8.0),
        Vec2::new(16.0, 16.0),
        "zone",
    );

    assert_eq!(
        vec![target],
        world.overlap_circle(Vec2::new(30.0, 0.0), 2.0, ALL_LAYERS, false)
    );
    assert!(
        world
            .raycast(Vec2::ZERO, Vec2::X, 100.0, ALL_LAYERS, false, None)
            .is_some()
    );

    world.set_body_enabled(target, false);
    assert!(
        world
            .overlap_circle(Vec2::new(30.0, 0.0), 2.0, ALL_LAYERS, false)
            .is_empty()
    );
    assert!(
        world
            .raycast(Vec2::ZERO, Vec2::X, 100.0, ALL_LAYERS, false, None)
            .is_none()
    );
    world.step(STEP);
    assert!(
        world.contact_events().iter().all(|e| !e.contact.is_trigger),
        "no trigger against what is off"
    );

    world.set_body_enabled(target, true);
    world.step(STEP);
    assert!(
        world
            .contact_events()
            .iter()
            .any(|e| e.contact.is_trigger && e.phase == ContactPhase::Enter),
        "and one as it comes back"
    );
}

/// What a body was touching ends the step after it is switched off, for the other side too.
#[test]
fn switching_a_body_off_ends_its_contacts_next_step() {
    let (mut world, floor, body) = box_on_floor();
    world.set_body_enabled(body, false);
    world.step(STEP);
    let told: Vec<_> = world
        .contact_events()
        .iter()
        .filter(|e| e.phase == ContactPhase::Exit && !e.contact.is_trigger)
        .map(|e| e.body)
        .collect();
    assert!(told.contains(&floor), "the floor is told the box left");

    // And what is touching when it comes back is entered anew
    world.set_body_enabled(body, true);
    world.step(STEP);
    assert!(
        world
            .contact_events()
            .iter()
            .any(|e| e.body == floor && e.phase == ContactPhase::Enter)
    );
}

/// A joint rests while a body it holds is off, and holds again after.
#[test]
fn a_joint_rests_while_one_of_its_bodies_is_disabled() {
    let mut world = world_with_gravity(Vec2::ZERO);
    let a = create(&mut world, BodyKind::Dynamic, Vec2::ZERO);
    let b = create(&mut world, BodyKind::Dynamic, Vec2::new(50.0, 0.0));
    world.add_joint(Joint::Distance(DistanceJoint2D::new(a, Some(b), 20.0)));

    world.set_body_enabled(b, false);
    step(&mut world, 10, STEP);
    assert_eq!(Vec2::ZERO, position(&world, a));
    assert_eq!(Vec2::new(50.0, 0.0), position(&world, b));

    world.set_body_enabled(b, true);
    step(&mut world, 10, STEP);
    let apart = (position(&world, b) - position(&world, a)).length();
    assert!(apart < 50.0, "pulled together again, {apart} apart");
}

/// A radial force leaves a switched off body alone.
#[test]
fn a_radial_force_does_not_push_a_disabled_body() {
    let mut world = world_with_gravity(Vec2::ZERO);
    let body = create(&mut world, BodyKind::Dynamic, Vec2::new(10.0, 0.0));
    rect(
        &mut world,
        body,
        Vec2::new(-5.0, -5.0),
        Vec2::new(10.0, 10.0),
    );
    world.set_body_enabled(body, false);
    world.apply_radial_force(Vec2::ZERO, 100.0, 5000.0, RadialTargets::Bodies, None);
    step(&mut world, 5, STEP);
    world.set_body_enabled(body, true);
    step(&mut world, 1, STEP);
    assert_places(0.0, velocity(&world, body).x, 3, "never pushed");
}

/// A handle that is gone, or went on to another body, answers false.
#[test]
fn enabling_what_is_not_there_is_false() {
    let (mut world, floor, _) = box_on_floor();
    world.remove_body(floor);
    assert!(!world.set_body_enabled(floor, false));
    assert!(!world.is_body_enabled(floor));
    let again = create(&mut world, BodyKind::Static, Vec2::ZERO);
    assert_ne!(floor, again, "the slot came back with another generation");
    assert!(world.is_body_enabled(again));
    assert!(!world.is_body_enabled(floor));
}
