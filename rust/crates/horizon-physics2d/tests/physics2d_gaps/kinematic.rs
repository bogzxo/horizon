//! Moving kinematic platforms: the riders they carry and the bodies they push, and where sensors
//! stop. The C# world only carries riders (`PhysicsWorld.IsStandingOnBody`, which looks 1.5 units
//! below), it has no sideways push, so the sweep tests here guard the Rust extension and have no
//! C# original. Each test says what it guards.
//!
//! Boxes are 10 by 10 with their corner at the body position. Steps are 1/60 s, so a platform
//! speed of 60 moves one unit a step.

use glam::Vec2;
use horizon_physics2d::{
    BodyHandle, BodyKind, ColliderShape, CollisionFilter, ContactPhase, PhysicsWorld,
};

use crate::common::*;

const STEP: f32 = 1.0 / 60.0;
const BOX: f32 = 10.0;

fn no_gravity() -> PhysicsWorld {
    world_with_gravity(Vec2::ZERO)
}

fn platform(
    world: &mut PhysicsWorld,
    at: Vec2,
    size: Vec2,
    velocity: Vec2,
    one_way: bool,
) -> BodyHandle {
    let body = create(world, BodyKind::Kinematic, at);
    if one_way {
        one_way_rect(world, body, Vec2::ZERO, size);
    } else {
        rect(world, body, Vec2::ZERO, size);
    }
    set_velocity(world, body, velocity);
    body
}

fn crate_at(world: &mut PhysicsWorld, at: Vec2) -> BodyHandle {
    let body = create(world, BodyKind::Dynamic, at);
    rect(world, body, Vec2::ZERO, Vec2::splat(BOX));
    body
}

fn scenery_wall(world: &mut PhysicsWorld, at: Vec2) -> BodyHandle {
    let body = create(world, BodyKind::Static, at);
    rect(world, body, Vec2::new(0.0, -50.0), Vec2::new(10.0, 100.0));
    body
}

fn overlaps_scenery(world: &PhysicsWorld, body: BodyHandle) -> bool {
    world.overlaps_static(
        &ColliderShape::rectangle(Vec2::ZERO, Vec2::splat(BOX)),
        position(world, body),
    )
}

/// Guards the side push: a wall that moves into a resting box takes it along and the box is left
/// touching the wall, not inside it and not a step ahead of it.
#[test]
fn a_platform_moving_sideways_pushes_a_box_and_keeps_it_touching() {
    let mut world = no_gravity();
    let wall = platform(
        &mut world,
        Vec2::ZERO,
        Vec2::new(10.0, 40.0),
        Vec2::new(60.0, 0.0),
        false,
    );
    let body = crate_at(&mut world, Vec2::new(12.0, 10.0));
    for tick in 0..20 {
        world.step(STEP);
        let wall_right = position(&world, wall).x + 10.0;
        let gap = position(&world, body).x - wall_right;
        if tick >= 3 {
            assert!(
                (-0.05..=0.5).contains(&gap),
                "tick {tick}: gap between wall and box is {gap}"
            );
        }
    }
    assert_in_range(position(&world, body).y, 9.99, 10.01, "box stays level");
}

/// Guards the sweep: a thin wall that moves further in one step than the box is wide used to be
/// invisible to the push, as it touched the box neither where it began nor where it ended.
#[test]
fn a_platform_faster_than_the_box_is_wide_still_pushes_it() {
    let mut world = no_gravity();
    // 60 units in one step, 2 units thick.
    platform(
        &mut world,
        Vec2::ZERO,
        Vec2::new(2.0, 40.0),
        Vec2::new(3600.0, 0.0),
        false,
    );
    let body = crate_at(&mut world, Vec2::new(20.0, 10.0));
    world.step(STEP);
    // The wall ends at 60..62, and the box is carried from where it was reached, 18 units into
    // the move, so it ends right ahead of the wall.
    assert_in_range(
        position(&world, body).x,
        61.9,
        62.5,
        "box ahead of the wall",
    );
}

/// A leftward sweep must put the box's right face on the moving wall's
/// left face, including at negative coordinates and across a full-box step.
#[test]
fn a_thin_wall_sweeps_left_through_negative_coordinates() {
    let mut world = no_gravity();
    let wall = platform(
        &mut world,
        Vec2::new(-2.0, 0.0),
        Vec2::new(2.0, 40.0),
        Vec2::new(-3600.0, 0.0),
        false,
    );
    let body = crate_at(&mut world, Vec2::new(-30.0, 10.0));
    world.step(STEP);
    let gap = position(&world, wall).x - (position(&world, body).x + BOX);
    assert_in_range(gap, -0.1, 0.5, "gap on the left face");
    assert_in_range(position(&world, body).y, 9.99, 10.01, "box stays level");
}

/// Guards the sweep in the other direction and the diagonal: the first contact decides, not the
/// end of the move.
#[test]
fn a_fast_platform_moving_down_pushes_a_box_below_it() {
    let mut world = no_gravity();
    platform(
        &mut world,
        Vec2::new(0.0, 100.0),
        Vec2::new(40.0, 2.0),
        Vec2::new(0.0, -3600.0),
        false,
    );
    let body = crate_at(&mut world, Vec2::new(10.0, 60.0));
    world.step(STEP);
    // The platform ends at y 40..42. Its underside (y 100) reaches the top of the box (y 70)
    // after 30 of 60 units, so the box is pushed the remaining 30 down, to 30, and sits under it.
    assert_in_range(
        position(&world, body).y,
        29.9,
        30.2,
        "box under the platform",
    );
}

/// Guards the obstruction limit: a box between a moving wall and scenery is not pushed into the
/// scenery, on any step.
#[test]
fn a_pushed_box_never_ends_inside_scenery() {
    let mut world = no_gravity();
    scenery_wall(&mut world, Vec2::new(40.0, 0.0));
    platform(
        &mut world,
        Vec2::ZERO,
        Vec2::new(10.0, 40.0),
        Vec2::new(600.0, 0.0),
        false,
    );
    let body = crate_at(&mut world, Vec2::new(12.0, 10.0));
    set_character_contacts(&mut world, body, true);
    // A box bounces off scenery at the default restitution of 0.3 (as in C#, `Restitution = 0.3f`),
    // and with no gravity and no drag the bounce carries it away for good. The box is to stay
    // against the scenery, so it does not bounce.
    set_restitution(&mut world, body, 0.0);
    for tick in 0..60 {
        world.step(STEP);
        assert!(
            !overlaps_scenery(&world, body),
            "tick {tick}: the box is inside the scenery at {}",
            position(&world, body)
        );
    }
    assert_in_range(
        position(&world, body).x,
        29.0,
        30.01,
        "box against the scenery",
    );
}

/// Guards the obstruction limit for a thin piece of scenery a big push would step over.
#[test]
fn a_pushed_box_is_not_carried_through_thin_scenery() {
    let mut world = no_gravity();
    let thin = create(&mut world, BodyKind::Static, Vec2::new(60.0, 0.0));
    rect(
        &mut world,
        thin,
        Vec2::new(0.0, -50.0),
        Vec2::new(1.0, 100.0),
    );
    platform(
        &mut world,
        Vec2::ZERO,
        Vec2::new(2.0, 40.0),
        Vec2::new(6000.0, 0.0),
        false,
    );
    let body = crate_at(&mut world, Vec2::new(20.0, 10.0));
    world.step(STEP);
    assert!(
        position(&world, body).x <= 50.01,
        "the box passed the scenery, it is at {}",
        position(&world, body)
    );
    assert!(!overlaps_scenery(&world, body));
}

/// Guards that a one way platform never pushes a box from the side, only a solid one does.
#[test]
fn a_one_way_platform_does_not_push_from_the_side() {
    let mut world = no_gravity();
    platform(
        &mut world,
        Vec2::ZERO,
        Vec2::new(10.0, 40.0),
        Vec2::new(60.0, 0.0),
        true,
    );
    let body = crate_at(&mut world, Vec2::new(12.0, 10.0));
    step(&mut world, 20, STEP);
    assert_places(12.0, position(&world, body).x, 2, "box is not pushed");
}

fn one_way_ride(velocity_y: f32, ignore_one_way: bool) -> (PhysicsWorld, BodyHandle, BodyHandle) {
    let mut world = world_with_gravity(Vec2::new(0.0, -600.0));
    let deck = create(&mut world, BodyKind::Kinematic, Vec2::ZERO);
    one_way_rect(
        &mut world,
        deck,
        Vec2::new(0.0, -10.0),
        Vec2::new(200.0, 10.0),
    );
    set_velocity(&mut world, deck, Vec2::new(60.0, 0.0));
    let body = crate_at(&mut world, Vec2::new(10.0, 0.2));
    set_velocity(&mut world, body, Vec2::new(0.0, velocity_y));
    set_ignore_one_way(&mut world, body, ignore_one_way);
    (world, deck, body)
}

/// Guards the ride on a one way platform: a box standing on it goes along.
#[test]
fn a_box_standing_on_a_one_way_platform_is_carried() {
    let (mut world, _deck, body) = one_way_ride(0.0, false);
    step(&mut world, 30, STEP);
    assert_in_range(position(&world, body).x, 39.0, 41.0, "box rides the deck");
    assert_in_range(position(&world, body).y, -1.0, 1.0, "box stays on the deck");
}

/// Guards the ride on a one way platform: a box that is rising through it is not carried, the
/// same rule landing on one follows (C#: `PhysicsWorld.LandsOn`).
#[test]
fn a_box_jumping_up_through_a_one_way_platform_is_not_carried() {
    let (mut world, _deck, body) = one_way_ride(200.0, false);
    world.step(STEP);
    assert_places(10.0, position(&world, body).x, 2, "box is not carried");
}

/// Guards the ride on a one way platform: a box that drops through on purpose is not carried.
#[test]
fn a_box_dropping_through_a_one_way_platform_is_not_carried() {
    let (mut world, _deck, body) = one_way_ride(0.0, true);
    world.step(STEP);
    assert_places(10.0, position(&world, body).x, 2, "box is not carried");
}

/// Guards the ride on a solid platform: it carries a box standing on it, with the box held
/// against it by gravity.
#[test]
fn a_box_standing_on_a_solid_platform_is_carried() {
    let mut world = world_with_gravity(Vec2::new(0.0, -600.0));
    platform(
        &mut world,
        Vec2::new(0.0, -10.0),
        Vec2::new(200.0, 10.0),
        Vec2::new(60.0, 0.0),
        false,
    );
    let body = crate_at(&mut world, Vec2::new(10.0, 0.2));
    step(&mut world, 30, STEP);
    assert_in_range(position(&world, body).x, 39.0, 41.0, "box rides");
}

/// Guards the exact-flush rider. C#: `PhysicsWorld.IsStandingOnBody` wants no overlap where the body
/// is and an overlap 1.5 units below, and two rectangles that only touch do not overlap
/// (`RectanglePhysicsFixture.TestIntersection` compares strictly), so a box sitting exactly on the
/// platform is carried. Placed flush, with `character_contacts` so it stays flush while it rides.
#[test]
fn a_box_placed_exactly_flush_on_a_platform_is_carried() {
    let mut world = world_with_gravity(Vec2::new(0.0, -600.0));
    platform(
        &mut world,
        Vec2::new(0.0, -10.0),
        Vec2::new(200.0, 10.0),
        Vec2::new(60.0, 0.0),
        false,
    );
    let body = crate_at(&mut world, Vec2::new(10.0, 0.0));
    set_character_contacts(&mut world, body, true);
    world.step(STEP);
    assert_places(
        11.0,
        position(&world, body).x,
        3,
        "carried on the first step",
    );
    step(&mut world, 29, STEP);
    assert_in_range(position(&world, body).x, 39.9, 40.1, "box rides flush");
    assert_in_range(
        position(&world, body).y,
        -0.01,
        0.5,
        "box stays on the platform",
    );
}

/// Same for a one way deck, which is what characters stand on.
#[test]
fn a_box_placed_exactly_flush_on_a_one_way_platform_is_carried() {
    let mut world = world_with_gravity(Vec2::new(0.0, -600.0));
    let deck = create(&mut world, BodyKind::Kinematic, Vec2::ZERO);
    one_way_rect(
        &mut world,
        deck,
        Vec2::new(0.0, -10.0),
        Vec2::new(200.0, 10.0),
    );
    set_velocity(&mut world, deck, Vec2::new(60.0, 0.0));
    let body = crate_at(&mut world, Vec2::new(10.0, 0.0));
    set_character_contacts(&mut world, body, true);
    world.step(STEP);
    assert_places(
        11.0,
        position(&world, body).x,
        3,
        "carried on the first step",
    );
}

/// Parity, not a goal: a circle that only touches counts as overlapping the platform in C# (the
/// circle against rectangle test is `<=`), so it is not "standing" by the C# rule and is not
/// carried until it has a gap. The Rust test is the same, and this keeps it so.
#[test]
fn a_circle_exactly_flush_on_a_platform_is_not_carried_as_in_csharp() {
    let mut world = world_with_gravity(Vec2::new(0.0, -600.0));
    platform(
        &mut world,
        Vec2::new(0.0, -10.0),
        Vec2::new(200.0, 10.0),
        Vec2::new(60.0, 0.0),
        false,
    );
    let ball = create(&mut world, BodyKind::Dynamic, Vec2::new(10.0, 0.0));
    circle(&mut world, ball, Vec2::new(5.0, 5.0), 5.0, "");
    set_velocity(&mut world, ball, Vec2::ZERO);
    // One tick only: the first tick is the flush one, before gravity has opened a gap.
    world.step(STEP);
    assert_places(
        10.0,
        position(&world, ball).x,
        3,
        "the flush circle is not carried",
    );
}

/// Decision, with a test: gravity is a direction in C# (`MaxFallSpeed`, the character controller)
/// and a rider is whatever gravity holds against the platform. The probe followed straight down
/// only, so with gravity pulling sideways a box held against a moving wall was left behind.
#[test]
fn gravity_pulling_sideways_carries_a_box_riding_a_wall() {
    let mut world = world_with_gravity(Vec2::new(600.0, 0.0));
    platform(
        &mut world,
        Vec2::new(20.0, -50.0),
        Vec2::new(10.0, 200.0),
        Vec2::new(0.0, 60.0),
        false,
    );
    let body = crate_at(&mut world, Vec2::new(9.5, 0.0));
    step(&mut world, 40, STEP);
    assert!(
        position(&world, body).y > 30.0,
        "the box was left behind at {}",
        position(&world, body)
    );
}

/// Same decision, gravity pulling up: a box hanging against the underside of a moving ceiling.
#[test]
fn gravity_pulling_up_carries_a_box_riding_a_ceiling() {
    let mut world = world_with_gravity(Vec2::new(0.0, 600.0));
    platform(
        &mut world,
        Vec2::new(0.0, 20.0),
        Vec2::new(200.0, 10.0),
        Vec2::new(60.0, 0.0),
        false,
    );
    let body = crate_at(&mut world, Vec2::new(50.0, 9.5));
    step(&mut world, 30, STEP);
    assert!(
        position(&world, body).x > 70.0,
        "the box was left behind at {}",
        position(&world, body)
    );
}

/// With no gravity there is no side to rest on, and the C# behaviour stays: below counts.
#[test]
fn without_gravity_a_box_just_above_a_platform_is_still_carried() {
    let mut world = no_gravity();
    platform(
        &mut world,
        Vec2::new(0.0, -10.0),
        Vec2::new(200.0, 10.0),
        Vec2::new(60.0, 0.0),
        false,
    );
    let body = crate_at(&mut world, Vec2::new(50.0, 0.5));
    step(&mut world, 30, STEP);
    assert_in_range(position(&world, body).x, 79.0, 81.0, "box rides");
}

/// A body's own gravity scale counts: a box that gravity does not pull does not look down.
#[test]
fn a_box_with_a_flipped_gravity_scale_rides_the_ceiling_not_the_floor() {
    let mut world = world_with_gravity(Vec2::new(0.0, -600.0));
    platform(
        &mut world,
        Vec2::new(0.0, 20.0),
        Vec2::new(200.0, 10.0),
        Vec2::new(60.0, 0.0),
        false,
    );
    let body = crate_at(&mut world, Vec2::new(50.0, 9.5));
    set_gravity_scale(&mut world, body, -1.0);
    step(&mut world, 30, STEP);
    assert!(
        position(&world, body).x > 70.0,
        "box at {}",
        position(&world, body)
    );
}

/// Guards disabled bodies: a switched off platform does not move and does not push, a switched on
/// one does again.
#[test]
fn a_disabled_platform_neither_moves_nor_pushes() {
    let mut world = no_gravity();
    let wall = platform(
        &mut world,
        Vec2::ZERO,
        Vec2::new(10.0, 40.0),
        Vec2::new(60.0, 0.0),
        false,
    );
    let body = crate_at(&mut world, Vec2::new(12.0, 10.0));
    assert!(world.set_body_enabled(wall, false));
    step(&mut world, 20, STEP);
    assert_places(0.0, position(&world, wall).x, 3, "wall stays");
    assert_places(12.0, position(&world, body).x, 3, "box stays");

    assert!(world.set_body_enabled(wall, true));
    step(&mut world, 20, STEP);
    assert!(position(&world, wall).x > 15.0, "wall moves again");
    assert!(position(&world, body).x > 20.0, "box is pushed again");
}

/// Guards disabled bodies: a switched off box is not pushed or carried while it is off.
#[test]
fn a_disabled_box_is_neither_pushed_nor_carried() {
    let mut world = world_with_gravity(Vec2::new(0.0, -600.0));
    platform(
        &mut world,
        Vec2::new(0.0, -10.0),
        Vec2::new(200.0, 10.0),
        Vec2::new(60.0, 0.0),
        false,
    );
    let body = crate_at(&mut world, Vec2::new(10.0, 0.2));
    assert!(world.set_body_enabled(body, false));
    step(&mut world, 30, STEP);
    assert_eq!(Vec2::new(10.0, 0.2), position(&world, body));
}

/// A pair the filters ignore stays ignored: no carry and no push.
#[test]
fn a_box_that_ignores_the_platform_layer_is_neither_pushed_nor_carried() {
    const LAYER_PLATFORM: u32 = 1 << 2;
    let mut world = no_gravity();
    let wall = platform(
        &mut world,
        Vec2::ZERO,
        Vec2::new(10.0, 40.0),
        Vec2::new(60.0, 0.0),
        false,
    );
    world
        .body_mut(wall)
        .expect("body exists")
        .set_filter(CollisionFilter {
            layer: LAYER_PLATFORM,
            ..CollisionFilter::default()
        });
    let body = crate_at(&mut world, Vec2::new(12.0, 10.0));
    world
        .body_mut(body)
        .expect("body exists")
        .set_filter(CollisionFilter {
            mask: !LAYER_PLATFORM,
            ..CollisionFilter::default()
        });
    step(&mut world, 20, STEP);
    assert_places(12.0, position(&world, body).x, 3, "box is not pushed");
}

fn trigger_enters(world: &PhysicsWorld) -> usize {
    world
        .contact_events()
        .iter()
        .filter(|e| e.contact.is_trigger && e.phase == ContactPhase::Enter)
        .count()
}

/// The limit that is kept, with its control: a sensor on a dynamic body fires against solid
/// scenery. C#: `Physics2DUpgradeTests.Collision_and_Trigger_Enter_Stay_Exit_events_fire_accurately`.
#[test]
fn a_sensor_on_a_moving_body_fires_against_a_solid_wall() {
    let mut world = no_gravity();
    scenery_wall(&mut world, Vec2::new(30.0, 0.0));
    // The sensor reaches 38 units from the body, into the wall that starts at 30.
    let body = crate_at(&mut world, Vec2::new(0.0, 0.0));
    sensor_rect(
        &mut world,
        body,
        Vec2::new(-2.0, -2.0),
        Vec2::new(40.0, BOX + 4.0),
        "sensor",
    );
    set_velocity(&mut world, body, Vec2::new(600.0, 0.0));
    let mut entered = 0;
    for _ in 0..6 {
        world.step(STEP);
        entered += trigger_enters(&world);
    }
    assert!(entered > 0, "the sensor of the moving body never fired");
}

/// Decision: a sensor on a static body is not a trigger zone. In C# only the sensor colliders of
/// a dynamic body are tested (`PhysicsWorld.UpdatePhysics`), and nothing in the engine, the
/// tests or Fighter2D puts one on a static body, so it is a limit of the C# contract and not a
/// bug. The box passes through, as the sensor is not solid, and nothing fires.
#[test]
fn a_sensor_on_a_static_body_never_fires() {
    let mut world = no_gravity();
    let zone = create(&mut world, BodyKind::Static, Vec2::new(30.0, 0.0));
    sensor_rect(
        &mut world,
        zone,
        Vec2::new(0.0, -50.0),
        Vec2::new(10.0, 100.0),
        "zone",
    );
    let body = crate_at(&mut world, Vec2::ZERO);
    set_velocity(&mut world, body, Vec2::new(600.0, 0.0));
    for _ in 0..8 {
        world.step(STEP);
        assert_eq!(0, trigger_enters(&world));
    }
    assert!(
        position(&world, body).x > 40.0,
        "the box was stopped by a sensor"
    );
}

/// Same decision for a kinematic body, a platform with a sensor on it, moving or not.
#[test]
fn a_sensor_on_a_kinematic_body_never_fires() {
    let mut world = no_gravity();
    let zone = create(&mut world, BodyKind::Kinematic, Vec2::new(30.0, 0.0));
    sensor_rect(
        &mut world,
        zone,
        Vec2::new(0.0, -50.0),
        Vec2::new(10.0, 100.0),
        "zone",
    );
    set_velocity(&mut world, zone, Vec2::new(0.0, 30.0));
    let body = crate_at(&mut world, Vec2::ZERO);
    set_velocity(&mut world, body, Vec2::new(600.0, 0.0));
    for _ in 0..8 {
        world.step(STEP);
        assert_eq!(0, trigger_enters(&world));
    }
    assert!(
        position(&world, body).x > 40.0,
        "the box was stopped by a sensor"
    );
}
