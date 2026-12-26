//! C#: `Horizon.Tests/Physics/OneWayPlatformTests.cs`
//!
//! A platform that is one way is landed on from above, jumped up through from below, walked through from the
//! side, and dropped through by a body that says it passes them.
use glam::Vec2;
use horizon_physics2d::{BodyHandle, BodyKind, ColliderHandle, PhysicsWorld};

use crate::common::*;

const STEP: f32 = 1.0 / 120.0;

/// A platform 100 wide and 8 tall with its top at 100, and the floor under it
const PLATFORM_TOP: f32 = 100.0;

struct Stage {
    world: PhysicsWorld,
    body: BodyHandle,
    feet: ColliderHandle,
}

fn stage(start: Vec2) -> Stage {
    let mut world = world_with_gravity(Vec2::new(0.0, -1000.0));

    let platform = create(&mut world, BodyKind::Static, Vec2::ZERO);
    one_way_rect(
        &mut world,
        platform,
        Vec2::new(0.0, PLATFORM_TOP - 8.0),
        Vec2::new(100.0, 8.0),
    );

    let floor = create(&mut world, BodyKind::Static, Vec2::ZERO);
    rect(
        &mut world,
        floor,
        Vec2::new(-100.0, -8.0),
        Vec2::new(300.0, 8.0),
    );

    let body = create(&mut world, BodyKind::Dynamic, start);
    set_character_contacts(&mut world, body, true);
    set_restitution(&mut world, body, 0.0);
    rect(&mut world, body, Vec2::ZERO, Vec2::new(10.0, 20.0));
    let feet = sensor_rect(
        &mut world,
        body,
        Vec2::new(1.0, -4.0),
        Vec2::new(8.0, 4.0),
        "feet",
    );

    Stage { world, body, feet }
}

/// C#: `OneWayPlatformTests.Falling_onto_it_lands_on_it`
#[test]
fn falling_onto_it_lands_on_it() {
    let Stage {
        mut world,
        body,
        feet,
    } = stage(Vec2::new(45.0, 150.0));

    step(&mut world, 120, STEP);

    assert_places(PLATFORM_TOP, position(&world, body).y, 1, "landed height");
    assert!(
        is_touching(&world, feet),
        "the feet should be on the platform"
    );
}

/// C#: `OneWayPlatformTests.Jumping_up_through_it_goes_through_and_comes_down_on_it`
#[test]
fn jumping_up_through_it_goes_through_and_comes_down_on_it() {
    let Stage {
        mut world,
        body,
        feet,
    } = stage(Vec2::new(45.0, 0.0));
    step(&mut world, 10, STEP);
    set_velocity(&mut world, body, Vec2::new(0.0, 600.0));

    // On the way up it passes the platform, and the feet don't count as on it going through
    let mut highest = 0.0f32;
    let mut touched_going_up = false;
    for _ in 0..60 {
        world.step(STEP);
        let p = position(&world, body);
        highest = highest.max(p.y);
        if velocity(&world, body).y > 0.0 && p.y > PLATFORM_TOP - 10.0 && is_touching(&world, feet)
        {
            touched_going_up = true;
        }
    }

    assert!(
        highest > PLATFORM_TOP + 20.0,
        "should have gone up through the platform, got to {highest}"
    );
    assert!(
        !touched_going_up,
        "the feet shouldn't touch a platform they go up through"
    );

    step(&mut world, 120, STEP);
    assert_places(PLATFORM_TOP, position(&world, body).y, 1, "came down on it");
}

/// C#: `OneWayPlatformTests.Walking_into_its_side_goes_through`
#[test]
fn walking_into_its_side_goes_through() {
    // Standing on the floor next to the platform at its height, which is 92 to 100, walking right into it
    let Stage {
        mut world, body, ..
    } = stage(Vec2::new(-30.0, 95.0));
    set_gravity_scale(&mut world, body, 0.0);

    for _ in 0..60 {
        set_velocity(&mut world, body, Vec2::new(200.0, 0.0));
        world.step(STEP);
    }

    let x = position(&world, body).x;
    assert!(
        x > 50.0,
        "should have walked through the side of the platform, at {x}"
    );
}

/// C#: `OneWayPlatformTests.A_body_that_passes_them_drops_through_to_the_floor`
#[test]
fn a_body_that_passes_them_drops_through_to_the_floor() {
    let Stage {
        mut world, body, ..
    } = stage(Vec2::new(45.0, PLATFORM_TOP));
    step(&mut world, 10, STEP);
    assert_places(PLATFORM_TOP, position(&world, body).y, 1, "standing on it");

    set_ignore_one_way(&mut world, body, true);
    step(&mut world, 20, STEP);
    set_ignore_one_way(&mut world, body, false);
    step(&mut world, 120, STEP);

    assert_places(0.0, position(&world, body).y, 1, "dropped to the floor");
}

/// C#: `OneWayPlatformTests.A_wall_still_stops_a_body_fitting_itself_but_a_platform_does_not`
#[test]
fn a_wall_still_stops_a_body_fitting_itself_but_a_platform_does_not() {
    let Stage { mut world, .. } = stage(Vec2::new(45.0, 95.0));
    step(&mut world, 1, STEP);

    // `new RectanglePhysicsFixture(Vector2.Zero, new Vector2(10.0f, 20.0f))`
    let (probe_min, probe_size) = (Vec2::ZERO, Vec2::new(10.0, 20.0));
    assert!(
        !overlaps_static(&world, Vec2::new(45.0, 95.0), probe_min, probe_size),
        "half inside a platform is not stuck"
    );
    assert!(
        overlaps_static(&world, Vec2::new(45.0, -5.0), probe_min, probe_size),
        "half inside the floor is"
    );
}
