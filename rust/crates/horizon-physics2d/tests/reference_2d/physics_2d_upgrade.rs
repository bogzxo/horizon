//! C#: `Horizon.Tests/Physics2DUpgradeTests.cs`
use glam::Vec2;
use horizon_physics2d::{
    BodyHandle, BodyKind, ColliderShape, CollisionFilter, ContactPhase, DistanceJoint2D, Joint,
    PhysicsWorld,
};

use crate::common::*;

const DT60: f32 = 1.0 / 60.0;

/// Counts of the contact events one body saw in one step: (collision, trigger) per phase.
#[derive(Default, Debug, PartialEq, Eq)]
struct Seen {
    collision_enter: i32,
    collision_stay: i32,
    collision_exit: i32,
    trigger_enter: i32,
    trigger_stay: i32,
    trigger_exit: i32,
}

impl Seen {
    /// What the C# `CollisionEnter` / `TriggerEnter` ... events of `body` would have fired for the step just run.
    fn take(&mut self, world: &PhysicsWorld, body: BodyHandle) {
        for event in world.contact_events().iter().filter(|e| e.body == body) {
            let slot = match (event.contact.is_trigger, event.phase) {
                (false, ContactPhase::Enter) => &mut self.collision_enter,
                (false, ContactPhase::Stay) => &mut self.collision_stay,
                (false, ContactPhase::Exit) => &mut self.collision_exit,
                (true, ContactPhase::Enter) => &mut self.trigger_enter,
                (true, ContactPhase::Stay) => &mut self.trigger_stay,
                (true, ContactPhase::Exit) => &mut self.trigger_exit,
            };
            *slot += 1;
        }
    }
}

/// C#: `Physics2DUpgradeTests.Kinematic_platform_moves_and_carries_resting_dynamic_body`
#[test]
fn kinematic_platform_moves_and_carries_resting_dynamic_body() {
    let mut world = world_with_gravity(Vec2::new(0.0, -100.0));

    let platform = create(&mut world, BodyKind::Kinematic, Vec2::new(0.0, 0.0));
    rect(
        &mut world,
        platform,
        Vec2::new(-50.0, -10.0),
        Vec2::new(100.0, 10.0),
    );
    set_velocity(&mut world, platform, Vec2::new(60.0, 0.0));

    let player = create(&mut world, BodyKind::Dynamic, Vec2::new(0.0, 0.5));
    set_character_contacts(&mut world, player, true);
    set_restitution(&mut world, player, 0.0);
    rect(
        &mut world,
        player,
        Vec2::new(-8.0, 0.0),
        Vec2::new(16.0, 32.0),
    );

    // Let player settle onto platform, then advance 0.5s (30 ticks)
    step(&mut world, 30, DT60);

    assert_in_range(position(&world, platform).x, 29.0, 31.0, "platform x");
    // Player riding on top should have been carried along X with the platform
    let at = position(&world, player);
    assert!(
        at.x > 20.0,
        "Expected player to be carried by kinematic platform, got X={}",
        at.x
    );
    assert!(
        at.y >= -1.0,
        "Expected player to stay above platform, got Y={}",
        at.y
    );
}

/// C#: `Physics2DUpgradeTests.CollisionLayer_and_CollisionMask_filter_collisions`
#[test]
fn collision_layer_and_collision_mask_filter_collisions() {
    let mut world = world_with_gravity(Vec2::ZERO);

    const LAYER_PLAYER: u32 = 1 << 1;
    const LAYER_GHOST_WALL: u32 = 1 << 2;

    let wall = create(&mut world, BodyKind::Static, Vec2::new(20.0, 0.0));
    world
        .body_mut(wall)
        .expect("body exists")
        .set_filter(CollisionFilter {
            layer: LAYER_GHOST_WALL,
            ..CollisionFilter::default()
        });
    rect(
        &mut world,
        wall,
        Vec2::new(0.0, -50.0),
        Vec2::new(10.0, 100.0),
    );

    let player = create(&mut world, BodyKind::Dynamic, Vec2::new(0.0, 0.0));
    world
        .body_mut(player)
        .expect("body exists")
        .set_filter(CollisionFilter {
            layer: LAYER_PLAYER,
            mask: !LAYER_GHOST_WALL, // ignore ghost wall
            ..CollisionFilter::default()
        });
    rect(
        &mut world,
        player,
        Vec2::new(-5.0, -5.0),
        Vec2::new(10.0, 10.0),
    );
    set_velocity(&mut world, player, Vec2::new(200.0, 0.0));

    step(&mut world, 15, DT60);

    // Should have passed cleanly through the ghost wall
    let x = position(&world, player).x;
    assert!(
        x > 35.0,
        "Expected player to pass through masked layer, got X={x}"
    );
}

/// C#: `Physics2DUpgradeTests.Raycast_and_Overlap_queries_hit_rectangle_circle_polygon_capsule_and_edge`
#[test]
fn raycast_and_overlap_queries_hit_rectangle_circle_polygon_capsule_and_edge() {
    let mut world = PhysicsWorld::new();

    let box_body = create(&mut world, BodyKind::Static, Vec2::new(50.0, 0.0));
    rect_tagged(
        &mut world,
        box_body,
        Vec2::new(-10.0, -10.0),
        Vec2::new(20.0, 20.0),
        "box",
    );

    let circle_body = create(&mut world, BodyKind::Static, Vec2::new(100.0, 0.0));
    circle(&mut world, circle_body, Vec2::ZERO, 10.0, "circle");

    let slope = create(&mut world, BodyKind::Static, Vec2::new(150.0, -10.0));
    world
        .add_collider(
            slope,
            ColliderShape::slope(Vec2::ZERO, 20.0, 20.0, true),
            horizon_physics2d::ColliderRole::Solid,
            "slope",
            false,
        )
        .expect("body exists");

    let capsule = create(&mut world, BodyKind::Static, Vec2::new(200.0, 0.0));
    world
        .add_collider(
            capsule,
            ColliderShape::capsule_vertical(Vec2::ZERO, 12.0, 30.0),
            horizon_physics2d::ColliderRole::Solid,
            "capsule",
            false,
        )
        .expect("body exists");

    let edge = create(&mut world, BodyKind::Static, Vec2::new(240.0, 0.0));
    world
        .add_collider(
            edge,
            ColliderShape::edge(
                vec![Vec2::new(0.0, -20.0), Vec2::new(0.0, 20.0)],
                false,
                1.0,
            ),
            horizon_physics2d::ColliderRole::Solid,
            "edge",
            false,
        )
        .expect("body exists");

    let nearest = world
        .raycast(Vec2::ZERO, Vec2::X, 300.0, ALL_LAYERS, false, None)
        .expect("the ray hits something");
    assert_eq!(box_body, nearest.body);
    assert_places(40.0, nearest.distance, 1, "nearest distance");
    assert_places(-1.0, nearest.normal.x, 2, "nearest normal");

    let all = world.raycast_all(Vec2::ZERO, Vec2::X, 300.0, ALL_LAYERS, false, None);
    assert_eq!(5, all.len());
    let tags: Vec<String> = all.iter().map(|hit| tag_of(&world, hit.collider)).collect();
    assert_eq!(vec!["box", "circle", "slope", "capsule", "edge"], tags);

    assert!(
        world
            .overlap_point(Vec2::new(50.0, 0.0), ALL_LAYERS, false)
            .contains(&box_body)
    );
    assert!(
        world
            .overlap_circle(Vec2::new(95.0, 0.0), 8.0, ALL_LAYERS, false)
            .contains(&circle_body)
    );
    assert!(
        world
            .overlap_box(
                Vec2::new(200.0, 0.0),
                Vec2::new(10.0, 10.0),
                ALL_LAYERS,
                false
            )
            .contains(&capsule)
    );
}

/// C#: `Physics2DUpgradeTests.Collision_and_Trigger_Enter_Stay_Exit_events_fire_accurately`
#[test]
fn collision_and_trigger_enter_stay_exit_events_fire_accurately() {
    let mut world = world_with_gravity(Vec2::ZERO);

    let wall = create(&mut world, BodyKind::Static, Vec2::new(20.0, 0.0));
    rect(
        &mut world,
        wall,
        Vec2::new(0.0, -20.0),
        Vec2::new(10.0, 40.0),
    );

    let mover = create(&mut world, BodyKind::Dynamic, Vec2::new(10.0, 0.0));
    set_restitution(&mut world, mover, 0.0);
    rect(
        &mut world,
        mover,
        Vec2::new(-5.0, -5.0),
        Vec2::new(10.0, 10.0),
    );
    sensor_rect(
        &mut world,
        mover,
        Vec2::new(-8.0, -5.0),
        Vec2::new(20.0, 10.0),
        "sensor",
    );

    let mut seen = Seen::default();

    // Push into wall for 2 steps -> Enter then Stay
    set_velocity(&mut world, mover, Vec2::new(600.0, 0.0));
    world.step(DT60);
    seen.take(&world, mover);
    set_velocity(&mut world, mover, Vec2::new(600.0, 0.0));
    world.step(DT60);
    seen.take(&world, mover);

    assert_eq!(1, seen.collision_enter);
    assert_eq!(1, seen.collision_stay);
    assert_eq!(1, seen.trigger_enter);
    assert_eq!(1, seen.trigger_stay);

    // Move away -> Exit
    set_velocity(&mut world, mover, Vec2::new(-600.0, 0.0));
    world.step(DT60);
    seen.take(&world, mover);
    assert_eq!(1, seen.collision_exit);
    assert_eq!(1, seen.trigger_exit);
}

/// C#: `Physics2DUpgradeTests.ContinuousCollision_prevents_fast_projectile_tunneling_through_thin_wall`
#[test]
fn continuous_collision_prevents_fast_projectile_tunneling_through_thin_wall() {
    let mut world = world_with_gravity(Vec2::ZERO);

    let thin_wall = create(&mut world, BodyKind::Static, Vec2::new(40.0, 0.0));
    rect(
        &mut world,
        thin_wall,
        Vec2::new(0.0, -50.0),
        Vec2::new(4.0, 100.0),
    );

    let bullet = create(&mut world, BodyKind::Dynamic, Vec2::new(0.0, 0.0));
    world
        .body_mut(bullet)
        .expect("body exists")
        .set_continuous_collision(true);
    set_restitution(&mut world, bullet, 0.0);
    circle(&mut world, bullet, Vec2::ZERO, 3.0, "");
    // Move 80 units in a single step, easily skips a 4-unit wall without CCD!
    set_velocity(&mut world, bullet, Vec2::new(80.0 * 60.0, 0.0));

    world.step(DT60);

    let x = position(&world, bullet).x;
    assert!(x <= 40.0, "CCD bullet tunneled through wall to X={x}");
}

/// C#: `Physics2DUpgradeTests.Friction_and_Joints2D_behave_as_expected`
#[test]
fn friction_and_joints_2d_behave_as_expected() {
    let mut world = world_with_gravity(Vec2::new(0.0, -100.0));

    let floor = create(&mut world, BodyKind::Static, Vec2::new(0.0, 0.0));
    set_friction(&mut world, floor, 0.8);
    rect(
        &mut world,
        floor,
        Vec2::new(-200.0, -10.0),
        Vec2::new(400.0, 10.0),
    );

    let crate_body = create(&mut world, BodyKind::Dynamic, Vec2::new(0.0, 1.0));
    set_friction(&mut world, crate_body, 0.8);
    set_restitution(&mut world, crate_body, 0.0);
    set_character_contacts(&mut world, crate_body, true);
    rect(
        &mut world,
        crate_body,
        Vec2::new(-5.0, 0.0),
        Vec2::new(10.0, 10.0),
    );
    set_velocity(&mut world, crate_body, Vec2::new(100.0, 0.0));

    step(&mut world, 30, DT60);

    let vx = velocity(&world, crate_body).x;
    assert!(vx < 25.0, "Expected friction to slow crate, got Vx={vx}");

    // Distance joint pins bob at radius 20 from anchor
    let bob = create(&mut world, BodyKind::Dynamic, Vec2::new(30.0, 50.0));
    circle(&mut world, bob, Vec2::ZERO, 4.0, "");
    let mut joint = DistanceJoint2D::new(bob, None, 20.0);
    joint.anchor_b = Vec2::new(0.0, 50.0);
    world.add_joint(Joint::Distance(joint));

    world.step(DT60);
    assert_places(
        20.0,
        position(&world, bob).distance(Vec2::new(0.0, 50.0)),
        1,
        "bob on its rope",
    );
}
