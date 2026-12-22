//! C#: `Horizon.Tests/Physics/BodyGravityTests.cs`
use glam::Vec2;
use horizon_physics2d::{BodyHandle, BodyKind, PhysicsWorld};

use crate::common::*;

const STEP: f32 = 1.0 / 120.0;
const GRAVITY: f32 = 1000.0;

fn sky() -> (PhysicsWorld, BodyHandle) {
    let mut world = world_with_gravity(Vec2::new(0.0, -GRAVITY));
    let body = create(&mut world, BodyKind::Dynamic, Vec2::ZERO);
    rect(&mut world, body, Vec2::ZERO, Vec2::new(10.0, 10.0));
    (world, body)
}

/// C#: `BodyGravityTests.Half_the_gravity_falls_half_as_far`
#[test]
fn half_the_gravity_falls_half_as_far() {
    let (mut world, whole) = sky();
    let half = create(&mut world, BodyKind::Dynamic, Vec2::new(100.0, 0.0));
    rect(&mut world, half, Vec2::ZERO, Vec2::new(10.0, 10.0));
    set_gravity_scale(&mut world, half, 0.5);

    step(&mut world, 60, STEP);

    assert_places(
        position(&world, whole).y * 0.5,
        position(&world, half).y,
        2,
        "half position",
    );
    assert_places(
        velocity(&world, whole).y * 0.5,
        velocity(&world, half).y,
        2,
        "half velocity",
    );
}

/// C#: `BodyGravityTests.A_fall_tops_out_at_its_limit_and_a_throw_slows_to_it`
#[test]
fn a_fall_tops_out_at_its_limit_and_a_throw_slows_to_it() {
    let (mut world, body) = sky();
    world
        .body_mut(body)
        .expect("body exists")
        .set_max_fall_speed(300.0);

    step(&mut world, 120, STEP);
    assert_places(-300.0, velocity(&world, body).y, 2, "terminal velocity");

    // Thrown down quicker than that, it's straight back to the limit, and sideways is left alone
    set_velocity(&mut world, body, Vec2::new(50.0, -900.0));
    step(&mut world, 1, STEP);
    assert_places(-300.0, velocity(&world, body).y, 2, "thrown down");
    assert_places(50.0, velocity(&world, body).x, 2, "sideways untouched");

    // Going up isn't falling, nothing is taken off that
    set_velocity(&mut world, body, Vec2::new(0.0, 900.0));
    step(&mut world, 1, STEP);
    assert_places(
        900.0 - GRAVITY * STEP,
        velocity(&world, body).y,
        2,
        "going up",
    );
}
