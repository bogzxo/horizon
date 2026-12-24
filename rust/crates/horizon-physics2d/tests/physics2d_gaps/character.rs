//! The character's jump off a ledge, and taking it out of the world.
//! C#: `CharacterController2D.SteerFromTheSide` and `CharacterController2D.Leave`.

use glam::Vec2;
use horizon_physics2d::{BodyKind, CharacterController2D, PhysicsWorld};

use crate::common::*;

const STEP: f32 = 1.0 / 120.0;
const GRAVITY: f32 = 620.0;

/// A ledge from -500 to 50 with its top at 0, and somebody stood on it.
fn ledge() -> (PhysicsWorld, CharacterController2D) {
    let mut world = world_with_gravity(Vec2::new(0.0, -GRAVITY));
    let ground = create(&mut world, BodyKind::Static, Vec2::ZERO);
    rect(
        &mut world,
        ground,
        Vec2::new(-500.0, -50.0),
        Vec2::new(550.0, 50.0),
    );
    let hero = CharacterController2D::new(&mut world, Vec2::ZERO, Vec2::new(10.0, 10.0), false);
    (world, hero)
}

fn tick(world: &mut PhysicsWorld, hero: &mut CharacterController2D) {
    hero.update(world, STEP);
    world.step(STEP);
}

/// C#: the jump takes the speed it was given into the rest of the same tick (`velocity.Y =
/// JumpSpeed`), so a jump off the last of a ledge, while falling, is a whole one and does not get
/// the heavier gravity of falling on the tick it leaves.
#[test]
fn a_jump_just_off_a_ledge_is_not_pulled_down_as_a_fall() {
    let (mut world, mut hero) = ledge();
    for _ in 0..10 {
        tick(&mut world, &mut hero);
    }
    assert!(hero.grounded);

    // Walk off the end
    hero.move_input = Vec2::new(1.0, 0.0);
    let mut ticks = 0;
    while hero.grounded && ticks < 600 {
        tick(&mut world, &mut hero);
        ticks += 1;
    }
    assert!(!hero.grounded, "walked off the ledge");

    // A little way into the fall, still inside the coyote time
    for _ in 0..3 {
        tick(&mut world, &mut hero);
    }
    assert!(velocity(&world, hero.body).y < 0.0, "falling");

    hero.move_input = Vec2::ZERO;
    hero.jump();
    tick(&mut world, &mut hero);

    // Up at the jump speed less one tick of plain gravity, however fast they were falling
    let expected = hero.jump_speed - GRAVITY * STEP;
    assert_places(
        expected,
        velocity(&world, hero.body).y,
        1,
        "speed after the jump tick",
    );
}

/// Scenes and scripts can give any number.
#[test]
fn an_acceleration_below_zero_is_none() {
    let (mut world, mut hero) = ledge();
    (hero.acceleration, hero.deceleration) = (-900.0, -900.0);
    for wish in [1.0, 0.0, -1.0] {
        hero.move_input = Vec2::new(wish, 0.0);
        for _ in 0..10 {
            tick(&mut world, &mut hero);
        }
        assert_eq!(velocity(&world, hero.body).x, 0.0);
    }
}

/// C#: `Leave` takes the body out of the world.
#[test]
fn leaving_takes_the_body_out_of_the_world() {
    let (mut world, mut hero) = ledge();
    for _ in 0..10 {
        tick(&mut world, &mut hero);
    }
    let body = hero.body;
    assert!(hero.leave(&mut world));
    assert!(world.body(body).is_none());
    assert!(!hero.leave(&mut world), "once");
    // Nothing to steer, and nothing breaks
    hero.update(&mut world, STEP);
    world.step(STEP);
    assert_eq!(
        0,
        world
            .bodies()
            .filter(|b| b.kind() == BodyKind::Dynamic)
            .count()
    );
}

/// C#: `PhysicsCheck` ("a jump leaves the ground, peaks at about its height and lands again"), on its
/// own floor with its top at -300 and the gravity of 1200 it uses. A held jump rises as far as its
/// speed says, `JumpSpeed^2 / (2 * gravity)` (19.3 for 215), a little over with the step of 1/120 s
/// (the speed is spent in whole steps), and lands again, flush. The C# threshold is written
/// `-290 + 0.5 * JumpSpeed^2 / GRAVITY * 0.6`, which counts from -290, where the hero was put, and
/// not from the floor at -300 where it stands. From the floor the rise is 60% of the full one,
/// so the peak is above -300 + 11.6, and the C# check passes only because its `top` starts at 0.
#[test]
fn a_held_jump_from_the_floor_rises_as_far_as_its_speed_says_and_lands() {
    let mut world = world_with_gravity(Vec2::new(0.0, -1200.0));
    let ground = create(&mut world, BodyKind::Static, Vec2::ZERO);
    rect(
        &mut world,
        ground,
        Vec2::new(-800.0, -350.0),
        Vec2::new(1600.0, 50.0),
    );
    let mut hero = CharacterController2D::new(
        &mut world,
        Vec2::new(0.0, -290.0),
        Vec2::new(16.0, 24.0),
        false,
    );
    for _ in 0..120 {
        tick(&mut world, &mut hero);
    }
    assert!(hero.grounded);
    assert_in_range(
        position(&world, hero.body).y,
        -301.0,
        -299.0,
        "stands on the floor",
    );

    hero.holding_jump = true;
    hero.jump();
    let mut peak = f32::NEG_INFINITY;
    let mut jumped = false;
    for _ in 0..240 {
        tick(&mut world, &mut hero);
        peak = peak.max(position(&world, hero.body).y);
        jumped |= hero
            .events()
            .iter()
            .any(|e| matches!(e, horizon_physics2d::CharacterEvent2D::Jumped));
    }
    let rise = hero.jump_speed * hero.jump_speed / (2.0 * 1200.0);
    assert!(jumped);
    assert!(hero.grounded, "back on the ground");
    assert_in_range(position(&world, hero.body).y, -301.0, -299.0, "lands flush");
    assert_in_range(
        peak,
        -300.0 + rise * 0.6,
        -300.0 + rise + 2.0,
        "peak of a held jump",
    );
}
