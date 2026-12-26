//! C#: `Horizon.Tests/Core/Pass12HidlTileMapPhysicsTests.cs` (sparse static resets) and the 2D facts of
//! `Horizon.Tests/Physics/Pass1PhysicsImprovementsTests.cs` (seam contacts, perpendicular velocity, active
//! contacts, static grid refresh).
use glam::Vec2;
use horizon_physics2d::{BodyKind, ColliderShape, PhysicsWorld};

use crate::common::*;

const STEP_120: f32 = 1.0 / 120.0;

/// C#: `Pass12HidlTileMapPhysicsTests.PhysicsWorld_clears_touched_static_fixtures_sparsely_after_contact_ends`
#[test]
fn physics_world_clears_touched_static_fixtures_sparsely_after_contact_ends() {
    let mut world = world_with_gravity(Vec2::new(0.0, -600.0));
    let ground = create(&mut world, BodyKind::Static, Vec2::ZERO);
    let tiles: Vec<_> = (0..64)
        .map(|i| {
            rect(
                &mut world,
                ground,
                Vec2::new(i as f32 * 40.0, -20.0),
                Vec2::new(30.0, 20.0),
            )
        })
        .collect();

    let mover = create(&mut world, BodyKind::Dynamic, Vec2::new(15.0, 5.0));
    rect(
        &mut world,
        mover,
        Vec2::new(-5.0, -5.0),
        Vec2::new(10.0, 10.0),
    );

    let mut touched_floor = false;
    let mut i = 0;
    while i < 60 && !touched_floor {
        world.step(1.0 / 60.0);
        touched_floor = is_touching(&world, tiles[0]);
        i += 1;
    }

    assert!(touched_floor);
    assert!(
        !world
            .collider(tiles[0])
            .expect("collider exists")
            .active_contacts()
            .is_empty()
    );
    assert!(!is_touching(&world, tiles[63]));

    set_position(&mut world, mover, Vec2::new(15.0, 500.0));
    set_velocity(&mut world, mover, Vec2::ZERO);
    world.step(1.0 / 60.0);

    assert!(!is_touching(&world, tiles[0]));
    assert!(
        world
            .collider(tiles[0])
            .expect("collider exists")
            .active_contacts()
            .is_empty()
    );
}

/// C#: `Pass1PhysicsImprovementsTests.Multi_tile_seam_contact_bounces_only_once`
#[test]
fn multi_tile_seam_contact_bounces_only_once() {
    let mut world = world_with_gravity(Vec2::new(0.0, -1000.0));
    let ground = create(&mut world, BodyKind::Static, Vec2::ZERO);
    rect(
        &mut world,
        ground,
        Vec2::new(-100.0, -20.0),
        Vec2::new(100.0, 20.0),
    );
    rect(
        &mut world,
        ground,
        Vec2::new(0.0, -20.0),
        Vec2::new(100.0, 20.0),
    );

    // Two fixtures straddling the seam at X = 0 so both tiles are contacted in the same tick
    let body = create(&mut world, BodyKind::Dynamic, Vec2::new(0.0, 1.0));
    set_restitution(&mut world, body, 0.6);
    set_character_contacts(&mut world, body, true);
    rect(
        &mut world,
        body,
        Vec2::new(-12.0, 0.0),
        Vec2::new(10.0, 10.0),
    );
    rect(&mut world, body, Vec2::new(2.0, 0.0), Vec2::new(10.0, 10.0));
    set_velocity(&mut world, body, Vec2::new(0.0, -300.0));

    world.step(STEP_120);

    let vy = velocity(&world, body).y;
    assert!(
        vy > 100.0,
        "Expected single upward bounce, got Velocity.Y={vy}"
    );
}

/// C#: `Pass1PhysicsImprovementsTests.Non_pushing_dynamic_collision_preserves_perpendicular_velocity`. Along the
/// line they meet on, two bodies as heavy as each other share their speed, where C# turned it round (-50 and 50).
#[test]
fn non_pushing_dynamic_collision_preserves_perpendicular_velocity() {
    let mut world = PhysicsWorld::new();
    world.set_bodies_push(false);

    let mover_x = create(&mut world, BodyKind::Dynamic, Vec2::ZERO);
    set_restitution(&mut world, mover_x, 0.5);
    rect(
        &mut world,
        mover_x,
        Vec2::new(-5.0, -5.0),
        Vec2::new(10.0, 10.0),
    );
    set_velocity(&mut world, mover_x, Vec2::new(100.0, 0.0));

    let target_x = create(&mut world, BodyKind::Dynamic, Vec2::new(10.5, 0.0));
    rect(
        &mut world,
        target_x,
        Vec2::new(-5.0, -5.0),
        Vec2::new(10.0, 10.0),
    );
    set_velocity(&mut world, target_x, Vec2::new(0.0, 75.0));

    world.step(STEP_120);

    assert_places(35.0, velocity(&world, mover_x).x, 3, "mover x");
    assert_places(65.0, velocity(&world, target_x).x, 3, "target x");
    assert_places(75.0, velocity(&world, target_x).y, 3, "target y");

    // Now test vertical Y collision preserving perpendicular X velocity
    let mut world_y = PhysicsWorld::new();
    world_y.set_bodies_push(false);

    let mover_y = create(&mut world_y, BodyKind::Dynamic, Vec2::ZERO);
    set_restitution(&mut world_y, mover_y, 0.5);
    rect(
        &mut world_y,
        mover_y,
        Vec2::new(-5.0, -5.0),
        Vec2::new(10.0, 10.0),
    );
    set_velocity(&mut world_y, mover_y, Vec2::new(0.0, 100.0));

    let target_y = create(&mut world_y, BodyKind::Dynamic, Vec2::new(0.0, 10.5));
    rect(
        &mut world_y,
        target_y,
        Vec2::new(-5.0, -5.0),
        Vec2::new(10.0, 10.0),
    );
    set_velocity(&mut world_y, target_y, Vec2::new(-42.0, 0.0));

    world_y.step(STEP_120);

    assert_places(35.0, velocity(&world_y, mover_y).y, 3, "mover y");
    assert_places(65.0, velocity(&world_y, target_y).y, 3, "target y");
    assert_places(-42.0, velocity(&world_y, target_y).x, 3, "target x");
}

/// C#: `Pass1PhysicsImprovementsTests.ActiveContacts_are_symmetric_and_clear_when_separated`
#[test]
fn active_contacts_are_symmetric_and_clear_when_separated() {
    let mut world = PhysicsWorld::new();

    let wall = create(&mut world, BodyKind::Static, Vec2::new(20.0, 0.0));
    let wall_fixture = rect(
        &mut world,
        wall,
        Vec2::new(-5.0, -20.0),
        Vec2::new(10.0, 40.0),
    );

    let a = create(&mut world, BodyKind::Dynamic, Vec2::new(9.5, 0.0));
    let a_fixture = rect(&mut world, a, Vec2::new(-5.0, -5.0), Vec2::new(10.0, 10.0));
    set_velocity(&mut world, a, Vec2::new(120.0, 0.0));

    let b = create(&mut world, BodyKind::Dynamic, Vec2::new(-10.5, 0.0));
    let b_fixture = rect(&mut world, b, Vec2::new(-5.0, -5.0), Vec2::new(10.0, 10.0));
    set_velocity(&mut world, b, Vec2::new(0.0, 0.0));

    let active = |world: &PhysicsWorld, of| {
        world
            .collider(of)
            .expect("collider exists")
            .active_contacts()
            .to_vec()
    };

    // A hits static wall
    world.step(STEP_120);
    assert!(active(&world, a_fixture).contains(&wall_fixture));
    assert!(active(&world, wall_fixture).contains(&a_fixture));

    // Move A away from wall and into B
    set_position(&mut world, a, Vec2::new(0.0, 0.0));
    set_velocity(&mut world, a, Vec2::new(-120.0, 0.0));
    world.step(STEP_120);

    assert!(!is_touching(&world, wall_fixture));
    assert!(active(&world, wall_fixture).is_empty());
    assert!(active(&world, a_fixture).contains(&b_fixture));
    assert!(active(&world, b_fixture).contains(&a_fixture));
}

/// C#: `Pass1PhysicsImprovementsTests.Static_grid_refresh_detects_moved_resized_and_swapped_static_fixtures`
#[test]
fn static_grid_refresh_detects_moved_resized_and_swapped_static_fixtures() {
    let mut world = PhysicsWorld::new();

    let wall = create(&mut world, BodyKind::Static, Vec2::ZERO);
    let wall_fixture = rect(&mut world, wall, Vec2::new(0.0, 0.0), Vec2::new(10.0, 10.0));

    // new RectanglePhysicsFixture(new Vector2(-2, -2), new Vector2(4, 4))
    let (probe_min, probe_size) = (Vec2::new(-2.0, -2.0), Vec2::new(4.0, 4.0));
    let overlaps =
        |world: &PhysicsWorld, at: Vec2| overlaps_static(world, at, probe_min, probe_size);

    world.step(STEP_120);
    assert!(overlaps(&world, Vec2::new(5.0, 5.0)));
    assert!(!overlaps(&world, Vec2::new(105.0, 5.0)));

    // 1. Move static body
    set_position(&mut world, wall, Vec2::new(100.0, 0.0));
    world.step(STEP_120);
    assert!(!overlaps(&world, Vec2::new(5.0, 5.0)));
    assert!(overlaps(&world, Vec2::new(105.0, 5.0)));

    // 2. Resize static fixture in place
    *world
        .collider_mut(wall_fixture)
        .expect("collider exists")
        .shape_mut() = ColliderShape::rectangle(Vec2::new(0.0, 0.0), Vec2::new(50.0, 10.0));
    world.step(STEP_120);
    assert!(overlaps(&world, Vec2::new(145.0, 5.0)));

    // 3. Swap static body (same total fixture count = 1)
    assert!(world.remove_body(wall));
    let replacement = create(&mut world, BodyKind::Static, Vec2::new(-200.0, 0.0));
    rect(
        &mut world,
        replacement,
        Vec2::new(0.0, 0.0),
        Vec2::new(10.0, 10.0),
    );
    world.step(STEP_120);

    assert!(!overlaps(&world, Vec2::new(145.0, 5.0)));
    assert!(overlaps(&world, Vec2::new(-195.0, 5.0)));
}
