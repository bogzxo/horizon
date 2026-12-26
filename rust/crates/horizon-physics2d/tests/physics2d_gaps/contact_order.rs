//! Events go out in the order the contacts were recorded, on every run.
//! C#: `PhysicsWorld.DispatchContactLifecycleEvents` walks a `Dictionary`, which enumerates in
//! insertion order. The Rust world once kept them in a `HashMap`, whose order changes from one
//! world to the next.

use glam::Vec2;
use horizon_physics2d::{BodyHandle, BodyKind, ContactPhase, PhysicsWorld};

use crate::common::*;

const STEP: f32 = 1.0 / 60.0;

/// A floor and `count` boxes that land on it on the same step, made in this order.
fn landing(count: usize) -> (PhysicsWorld, BodyHandle, Vec<BodyHandle>) {
    let mut world = world_with_gravity(Vec2::new(0.0, -600.0));
    let floor = create(&mut world, BodyKind::Static, Vec2::ZERO);
    rect(
        &mut world,
        floor,
        Vec2::new(-500.0, -50.0),
        Vec2::new(1000.0, 50.0),
    );
    let mut boxes = Vec::new();
    for i in 0..count {
        let at = Vec2::new(i as f32 * 40.0 - 100.0, 0.5);
        let body = create(&mut world, BodyKind::Dynamic, at);
        rect(
            &mut world,
            body,
            Vec2::new(-5.0, 0.0),
            Vec2::new(10.0, 10.0),
        );
        boxes.push(body);
    }
    (world, floor, boxes)
}

fn events_of_first_contact(count: usize) -> Vec<(u32, ContactPhase, bool)> {
    let (mut world, _, _) = landing(count);
    for _ in 0..3 {
        world.step(STEP);
        if !world.contact_events().is_empty() {
            return world
                .contact_events()
                .iter()
                .map(|e| (e.body.index(), e.phase, e.contact.is_trigger))
                .collect();
        }
    }
    panic!("nothing landed");
}

/// Two worlds built the same way give the same events in the same order.
#[test]
fn the_same_scene_gives_the_same_events_in_the_same_order() {
    let first = events_of_first_contact(12);
    for _ in 0..8 {
        assert_eq!(first, events_of_first_contact(12));
    }
}

/// Every pair is told to the first body and then the second, bodies in the order they are
/// stepped: the floor is told of each box straight after the box is told of the floor.
#[test]
fn a_pair_is_reported_to_both_bodies_in_the_order_it_was_recorded() {
    let (mut world, floor, boxes) = landing(5);
    let mut seen = Vec::new();
    for _ in 0..3 {
        world.step(STEP);
        if !world.contact_events().is_empty() {
            seen = world.contact_events().iter().map(|e| e.body).collect();
            break;
        }
    }
    let mut expected = Vec::new();
    for body in &boxes {
        expected.push(*body);
        expected.push(floor);
    }
    assert_eq!(expected, seen);
}

/// What stopped touching is reported after what began or went on touching, oldest first.
#[test]
fn exits_follow_the_enters_and_stays_of_the_step() {
    let (mut world, _, boxes) = landing(3);
    // A box that does not stop flush stays a little above the floor, drops back onto it a step
    // later and is in contact only every other step (as in C#), which would make the others
    // exit as well. Flush boxes rest on the floor and are in contact on every step.
    for &body in &boxes {
        set_character_contacts(&mut world, body, true);
    }
    for _ in 0..3 {
        world.step(STEP);
        if !world.contact_events().is_empty() {
            break;
        }
    }
    // Throw the first box up and let the other two sit on
    set_velocity(&mut world, boxes[0], Vec2::new(0.0, 400.0));
    world.step(STEP);
    let phases: Vec<(u32, ContactPhase)> = world
        .contact_events()
        .iter()
        .map(|e| (e.body.index(), e.phase))
        .collect();
    let first_exit = phases
        .iter()
        .position(|(_, p)| *p == ContactPhase::Exit)
        .expect("the box that left has an exit");
    assert!(
        phases[..first_exit]
            .iter()
            .all(|(_, p)| *p != ContactPhase::Exit)
    );
    assert!(
        phases[first_exit..]
            .iter()
            .all(|(_, p)| *p == ContactPhase::Exit)
    );
    // And the others went on touching, they are told so before
    assert!(
        phases[..first_exit]
            .iter()
            .any(|(_, p)| *p == ContactPhase::Stay)
    );
}
