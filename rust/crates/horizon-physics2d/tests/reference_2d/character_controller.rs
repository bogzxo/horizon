//! C#: `Horizon.Tests/Physics/CharacterControllerTests.cs`
use std::cell::Cell;
use std::rc::Rc;

use glam::Vec2;
use horizon_physics2d::{BodyKind, CharacterController2D, PhysicsWorld};

use crate::common::*;

const STEP: f32 = 1.0 / 120.0;
const GRAVITY: f32 = 620.0;

/// A floor from -500 to 500 with its top at 0, a wall on its right hand end, and somebody stood in the middle of it.
fn street(height: f32) -> (PhysicsWorld, CharacterController2D) {
    let mut world = world_with_gravity(Vec2::new(0.0, -GRAVITY));

    let ground = create(&mut world, BodyKind::Static, Vec2::ZERO);
    rect(
        &mut world,
        ground,
        Vec2::new(-500.0, -50.0),
        Vec2::new(1000.0, 50.0),
    );
    rect(
        &mut world,
        ground,
        Vec2::new(200.0, 0.0),
        Vec2::new(50.0, 200.0),
    );

    let hero = CharacterController2D::new(
        &mut world,
        Vec2::new(0.0, height),
        Vec2::new(10.0, 10.0),
        false,
    );
    (world, hero)
}

fn tick(world: &mut PhysicsWorld, hero: &mut CharacterController2D, ticks: usize) {
    for _ in 0..ticks {
        hero.update(world, STEP);
        world.step(STEP);
    }
}

fn hero_position(world: &PhysicsWorld, hero: &CharacterController2D) -> Vec2 {
    position(world, hero.body)
}

fn hero_velocity(world: &PhysicsWorld, hero: &CharacterController2D) -> Vec2 {
    velocity(world, hero.body)
}

/// C#: `CharacterControllerTests.A_key_is_a_push_and_not_a_speed`
#[test]
fn a_key_is_a_push_and_not_a_speed() {
    let (mut world, mut hero) = street(0.0);
    tick(&mut world, &mut hero, 10);
    assert!(hero.grounded);

    // Held, they are nowhere near flat out a tick later, and flat out a while after that
    hero.move_input = Vec2::new(1.0, 0.0);
    tick(&mut world, &mut hero, 1);
    assert_in_range(
        hero_velocity(&world, &hero).x,
        1.0,
        hero.max_speed * 0.2,
        "a tick after the key went down",
    );

    tick(&mut world, &mut hero, 60);
    assert_places(
        hero.max_speed,
        hero_velocity(&world, &hero).x,
        1,
        "flat out",
    );

    // Let go, they are still moving a tick later, and stood still a while after that
    hero.move_input = Vec2::ZERO;
    tick(&mut world, &mut hero, 1);
    assert_in_range(
        hero_velocity(&world, &hero).x,
        hero.max_speed * 0.7,
        hero.max_speed,
        "a tick after letting go",
    );

    tick(&mut world, &mut hero, 60);
    assert_places(0.0, hero_velocity(&world, &hero).x, 2, "stood still");
}

/// C#: `CharacterControllerTests.Turning_round_is_quicker_than_stopping_and_starting`
#[test]
fn turning_round_is_quicker_than_stopping_and_starting() {
    let (mut world, mut hero) = street(0.0);
    hero.move_input = Vec2::new(1.0, 0.0);
    tick(&mut world, &mut hero, 80);

    hero.move_input = Vec2::new(-1.0, 0.0);
    let mut ticks = 0;
    while hero_velocity(&world, &hero).x > -hero.max_speed + 0.5 && ticks < 1000 {
        tick(&mut world, &mut hero, 1);
        ticks += 1;
    }

    let plain = (hero.max_speed / hero.deceleration + hero.max_speed / hero.acceleration) / STEP;
    assert!(
        (ticks as f32) < plain,
        "turning round took {ticks} ticks, stopping and starting would take {plain:.0}"
    );
    assert_eq!(Vec2::new(-1.0, 0.0), hero.facing);
}

/// C#: `CharacterControllerTests.A_jump_goes_as_high_as_its_speed_says_and_lands_flush`
#[test]
fn a_jump_goes_as_high_as_its_speed_says_and_lands_flush() {
    let (mut world, mut hero) = street(0.0);
    tick(&mut world, &mut hero, 10);

    let jumps = Rc::new(Cell::new(0));
    let landings = Rc::new(Cell::new(0));
    let counted = Rc::clone(&jumps);
    hero.set_on_jumped(move || counted.set(counted.get() + 1));
    let counted = Rc::clone(&landings);
    hero.set_on_landed(move |_| counted.set(counted.get() + 1));

    hero.jump();
    let mut highest = 0.0f32;
    for _ in 0..240 {
        tick(&mut world, &mut hero, 1);
        highest = highest.max(hero_position(&world, &hero).y);
    }

    // Held all the way up, so it is the plain arc, the speed squared over twice the gravity
    let expected = hero.jump_speed * hero.jump_speed / (2.0 * GRAVITY);
    assert_in_range(
        highest,
        expected * 0.93,
        expected * 1.02,
        "height of the jump",
    );

    assert_eq!(1, jumps.get());
    assert_eq!(1, landings.get());
    assert!(hero.grounded);

    // On the floor, not hung a step of falling above it
    assert_in_range(
        hero_position(&world, &hero).y,
        0.0,
        0.06,
        "back on the floor",
    );
}

/// C#: `CharacterControllerTests.Letting_go_early_is_a_short_hop`
#[test]
fn letting_go_early_is_a_short_hop() {
    let (mut world, mut hero) = street(0.0);
    tick(&mut world, &mut hero, 10);

    hero.jump();
    hero.holding_jump = false;

    let mut highest = 0.0f32;
    for _ in 0..240 {
        tick(&mut world, &mut hero, 1);
        highest = highest.max(hero_position(&world, &hero).y);
    }

    let full = hero.jump_speed * hero.jump_speed / (2.0 * GRAVITY);
    assert_in_range(highest, full * 0.25, full * 0.6, "height of the hop");
}

/// C#: `CharacterControllerTests.There_is_no_jumping_off_thin_air_but_there_is_just_after_the_ledge`
#[test]
fn there_is_no_jumping_off_thin_air_but_there_is_just_after_the_ledge() {
    // In the air from the start, well above the floor
    let (mut world, mut hero) = street(100.0);
    tick(&mut world, &mut hero, 30);
    assert!(!hero.grounded);

    hero.jump();
    tick(&mut world, &mut hero, 2);
    assert!(hero_velocity(&world, &hero).y < 0.0, "jumped off nothing");

    // Landed, then knocked off the ground, a jump within the grace still counts
    tick(&mut world, &mut hero, 240);
    assert!(hero.grounded);

    let up = hero_position(&world, &hero) + Vec2::new(0.0, 3.0);
    hero.teleport(&mut world, up);
    tick(&mut world, &mut hero, 3);
    assert!(!hero.grounded);

    hero.jump();
    tick(&mut world, &mut hero, 2);
    assert!(
        hero_velocity(&world, &hero).y > hero.jump_speed * 0.8,
        "the grace after the ledge did not count"
    );
}

/// C#: `CharacterControllerTests.A_press_just_before_landing_is_a_jump_on_landing`
#[test]
fn a_press_just_before_landing_is_a_jump_on_landing() {
    let (mut world, mut hero) = street(20.0);

    let jumps = Rc::new(Cell::new(0));
    let counted = Rc::clone(&jumps);
    hero.set_on_jumped(move || counted.set(counted.get() + 1));

    // Pressed every tick of the fall would be cheating, so once, a few ticks before the floor
    let mut pressed = false;
    let mut i = 0;
    while i < 240 && jumps.get() == 0 {
        if !pressed && hero_position(&world, &hero).y < 3.0 && hero_velocity(&world, &hero).y < 0.0
        {
            hero.jump();
            pressed = true;
        }

        tick(&mut world, &mut hero, 1);
        i += 1;
    }

    assert!(pressed);
    assert_eq!(1, jumps.get());
}

/// C#: `CharacterControllerTests.A_wall_stops_them_and_they_stand_right_up_against_it`
#[test]
fn a_wall_stops_them_and_they_stand_right_up_against_it() {
    let (mut world, mut hero) = street(0.0);
    hero.move_input = Vec2::new(1.0, 0.0);
    tick(&mut world, &mut hero, 600);

    // The wall starts at 200 and they are 10 wide around their middle
    assert_in_range(
        hero_position(&world, &hero).x,
        194.9,
        195.0,
        "against the wall",
    );
    assert_in_range(
        hero_velocity(&world, &hero).x,
        -0.01,
        hero.acceleration * STEP + 0.01,
        "speed against the wall",
    );
}

/// C#: `CharacterControllerTests.Seen_from_above_they_go_where_they_are_pointed_and_no_faster_on_the_slant`
#[test]
fn seen_from_above_they_go_where_they_are_pointed_and_no_faster_on_the_slant() {
    let mut world = PhysicsWorld::new();
    let mut hero = CharacterController2D::new(&mut world, Vec2::ZERO, Vec2::new(10.0, 10.0), true);

    hero.move_input = Vec2::new(1.0, 1.0);
    tick(&mut world, &mut hero, 1);
    assert_in_range(
        hero_velocity(&world, &hero).length(),
        1.0,
        hero.max_speed * 0.2,
        "a tick after the key went down",
    );

    tick(&mut world, &mut hero, 120);
    let v = hero_velocity(&world, &hero);
    assert_places(hero.max_speed, v.length(), 1, "flat out");
    assert_places(v.x, v.y, 2, "no faster on the slant");

    hero.move_input = Vec2::ZERO;
    tick(&mut world, &mut hero, 120);
    assert_places(0.0, hero_velocity(&world, &hero).length(), 2, "stood still");
    let p = hero_position(&world, &hero);
    assert!(p.x > 50.0 && p.y > 50.0);
}

/// Something pushed gets going and slows whoever pushed it.
fn pushed_crate(mass: f32, together: f32) {
    let mut world = PhysicsWorld::new();
    world.set_bodies_push(true);

    let pusher = create(&mut world, BodyKind::Dynamic, Vec2::ZERO);
    set_restitution(&mut world, pusher, 0.0);
    rect(
        &mut world,
        pusher,
        Vec2::new(-5.0, -5.0),
        Vec2::new(10.0, 10.0),
    );
    set_velocity(&mut world, pusher, Vec2::new(100.0, 7.0));

    let crate_body = create(&mut world, BodyKind::Dynamic, Vec2::new(11.0, 0.0));
    world
        .body_mut(crate_body)
        .expect("body exists")
        .set_mass(mass);
    set_restitution(&mut world, crate_body, 0.0);
    rect(
        &mut world,
        crate_body,
        Vec2::new(-5.0, -5.0),
        Vec2::new(10.0, 10.0),
    );

    step(&mut world, 4, STEP);

    // What the two had between them is what they still have, and it went the way of the push only
    assert_places(together, velocity(&world, crate_body).x, 2, "crate speed");
    assert_places(together, velocity(&world, pusher).x, 2, "pusher speed");
    assert_places(0.0, velocity(&world, crate_body).y, 3, "crate sideways");
    assert_places(7.0, velocity(&world, pusher).y, 3, "pusher sideways");
    assert!(position(&world, crate_body).x > 11.0);
}

/// C#: `CharacterControllerTests.Something_pushed_gets_going_and_slows_whoever_pushed_it` (1, 50): as heavy as
/// whoever pushes it, they go on together at half the speed
#[test]
fn something_pushed_gets_going_and_slows_whoever_pushed_it_as_heavy() {
    pushed_crate(1.0, 50.0);
}

/// C#: `CharacterControllerTests.Something_pushed_gets_going_and_slows_whoever_pushed_it` (3, 25): three times
/// as heavy, a quarter
#[test]
fn something_pushed_gets_going_and_slows_whoever_pushed_it_three_times_as_heavy() {
    pushed_crate(3.0, 25.0);
}

/// Two bodies that rapier moves share what they had between them. The hand-written solver turned both speeds
/// round instead, whatever they weighed (C#:
/// `CharacterControllerTests.Without_being_asked_two_bodies_meet_the_way_they_always_did`).
#[test]
fn without_being_asked_two_bodies_share_their_speed_by_weight() {
    let mut world = PhysicsWorld::new();

    let one = create(&mut world, BodyKind::Dynamic, Vec2::ZERO);
    set_restitution(&mut world, one, 0.5);
    rect(
        &mut world,
        one,
        Vec2::new(-5.0, -5.0),
        Vec2::new(10.0, 10.0),
    );
    set_velocity(&mut world, one, Vec2::new(100.0, 0.0));

    let other = create(&mut world, BodyKind::Dynamic, Vec2::new(10.5, 0.0));
    rect(
        &mut world,
        other,
        Vec2::new(-5.0, -5.0),
        Vec2::new(10.0, 10.0),
    );

    world.step(STEP);

    // As heavy as each other, 100 between them, and 30 of 100 left of the speed they met with, as the less
    // bouncy one of the two decides (0.5 and 0.3)
    assert_places(35.0, velocity(&world, one).x, 3, "the first, slowed");
    assert_places(65.0, velocity(&world, other).x, 3, "the other, sent off");
}

/// A body that rapier moves comes down on the floor. The hand-written solver stopped it a step above (C#:
/// `CharacterControllerTests.A_body_that_does_not_stop_flush_is_left_where_it_was`).
#[test]
fn a_body_that_does_not_stop_flush_lands_on_the_floor_as_well() {
    let mut world = world_with_gravity(Vec2::new(0.0, -GRAVITY));
    let ground = create(&mut world, BodyKind::Static, Vec2::ZERO);
    rect(
        &mut world,
        ground,
        Vec2::new(-50.0, -50.0),
        Vec2::new(100.0, 50.0),
    );

    let crate_body = create(&mut world, BodyKind::Dynamic, Vec2::new(0.0, 100.0));
    set_restitution(&mut world, crate_body, 0.0);
    rect(
        &mut world,
        crate_body,
        Vec2::new(-5.0, 0.0),
        Vec2::new(10.0, 10.0),
    );

    for _ in 0..120 {
        world.step(STEP);
        assert!(position(&world, crate_body).y > -0.1, "it sank into the floor");
    }

    assert_in_range(position(&world, crate_body).y, -0.02, 0.02, "on the floor");
    assert_in_range(velocity(&world, crate_body).y, -0.01, 0.01, "at rest");
}
