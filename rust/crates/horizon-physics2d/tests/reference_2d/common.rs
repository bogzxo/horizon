//! Stand-ins for the C# `PhysicsBodyComponent2D` / fixture conveniences.
#![allow(dead_code)]

use glam::Vec2;
use horizon_physics2d::{
    BodyHandle, BodyKind, BodyMaterial, ColliderHandle, ColliderRole, ColliderShape, PhysicsWorld,
};

/// All layers, as the C# queries default to.
pub const ALL_LAYERS: u32 = u32::MAX;

pub fn world_with_gravity(gravity: Vec2) -> PhysicsWorld {
    let mut world = PhysicsWorld::new();
    world.set_gravity(gravity);
    world
}

/// xUnit `Assert.Equal(expected, actual, precision)` for floats: equal once both are rounded to `decimals` places.
pub fn assert_places(expected: f32, actual: f32, decimals: i32, what: &str) {
    let scale = 10f64.powi(decimals);
    let round = |v: f32| (f64::from(v) * scale).round() / scale;
    assert!(
        round(expected) == round(actual),
        "{what}: expected {expected}, got {actual} (to {decimals} places)"
    );
}

/// xUnit `Assert.InRange(actual, low, high)`.
pub fn assert_in_range(actual: f32, low: f32, high: f32, what: &str) {
    assert!(
        (low..=high).contains(&actual),
        "{what}: {actual} is not in {low}..={high}"
    );
}

pub fn position(world: &PhysicsWorld, body: BodyHandle) -> Vec2 {
    world.body(body).expect("body exists").position()
}

pub fn velocity(world: &PhysicsWorld, body: BodyHandle) -> Vec2 {
    world.body(body).expect("body exists").velocity()
}

pub fn set_velocity(world: &mut PhysicsWorld, body: BodyHandle, velocity: Vec2) {
    world
        .body_mut(body)
        .expect("body exists")
        .set_velocity(velocity);
}

pub fn set_position(world: &mut PhysicsWorld, body: BodyHandle, position: Vec2) {
    world
        .body_mut(body)
        .expect("body exists")
        .set_position(position);
}

pub fn set_restitution(world: &mut PhysicsWorld, body: BodyHandle, restitution: f32) {
    let b = world.body_mut(body).expect("body exists");
    let material = BodyMaterial {
        restitution,
        ..b.material()
    };
    b.set_material(material);
}

pub fn set_friction(world: &mut PhysicsWorld, body: BodyHandle, friction: f32) {
    let b = world.body_mut(body).expect("body exists");
    let material = BodyMaterial {
        friction,
        ..b.material()
    };
    b.set_material(material);
}

pub fn set_character_contacts(world: &mut PhysicsWorld, body: BodyHandle, value: bool) {
    world
        .body_mut(body)
        .expect("body exists")
        .set_character_contacts(value);
}

pub fn set_gravity_scale(world: &mut PhysicsWorld, body: BodyHandle, scale: f32) {
    world
        .body_mut(body)
        .expect("body exists")
        .set_gravity_scale(scale);
}

pub fn set_ignore_one_way(world: &mut PhysicsWorld, body: BodyHandle, value: bool) {
    world
        .body_mut(body)
        .expect("body exists")
        .set_ignore_one_way(value);
}

/// `CreateRectangularFixture(position, size)`: a solid rectangle.
pub fn rect(
    world: &mut PhysicsWorld,
    body: BodyHandle,
    position: Vec2,
    size: Vec2,
) -> ColliderHandle {
    world
        .add_collider(
            body,
            ColliderShape::rectangle(position, size),
            ColliderRole::Solid,
            "",
            false,
        )
        .expect("body exists")
}

/// `CreateRectangularFixture(position, size, tag: ...)`.
pub fn rect_tagged(
    world: &mut PhysicsWorld,
    body: BodyHandle,
    position: Vec2,
    size: Vec2,
    tag: &str,
) -> ColliderHandle {
    world
        .add_collider(
            body,
            ColliderShape::rectangle(position, size),
            ColliderRole::Solid,
            tag,
            false,
        )
        .expect("body exists")
}

/// `CreateRectangularFixture(position, size, oneWay: true)`.
pub fn one_way_rect(
    world: &mut PhysicsWorld,
    body: BodyHandle,
    position: Vec2,
    size: Vec2,
) -> ColliderHandle {
    world
        .add_collider(
            body,
            ColliderShape::rectangle(position, size),
            ColliderRole::Solid,
            "",
            true,
        )
        .expect("body exists")
}

/// `CreateRectangularFixture(position, size, kinematic: true, tag: ...)`: the C# kinematic fixture is a
/// trigger, which is the sensor role here.
pub fn sensor_rect(
    world: &mut PhysicsWorld,
    body: BodyHandle,
    position: Vec2,
    size: Vec2,
    tag: &str,
) -> ColliderHandle {
    world
        .add_collider(
            body,
            ColliderShape::rectangle(position, size),
            ColliderRole::Sensor,
            tag,
            false,
        )
        .expect("body exists")
}

/// `CreateCircleFixture(center, radius, tag: ...)`.
pub fn circle(
    world: &mut PhysicsWorld,
    body: BodyHandle,
    center: Vec2,
    radius: f32,
    tag: &str,
) -> ColliderHandle {
    world
        .add_collider(
            body,
            ColliderShape::circle(center, radius),
            ColliderRole::Solid,
            tag,
            false,
        )
        .expect("body exists")
}

pub fn create(world: &mut PhysicsWorld, kind: BodyKind, at: Vec2) -> BodyHandle {
    world.create_body(kind, at)
}

/// Runs `ticks` fixed steps (`UpdatePhysics(step)` in C#).
pub fn step(world: &mut PhysicsWorld, ticks: usize, dt: f32) {
    for _ in 0..ticks {
        world.step(dt);
    }
}

pub fn is_touching(world: &PhysicsWorld, collider: ColliderHandle) -> bool {
    world
        .collider(collider)
        .expect("collider exists")
        .is_touching()
}

pub fn tag_of(world: &PhysicsWorld, collider: ColliderHandle) -> String {
    world
        .collider(collider)
        .expect("collider exists")
        .tag()
        .to_owned()
}

/// What C# `world.OverlapsStatic(probe, at)` asks: does a rectangle fixture (`min`, `size` in its body's space),
/// on a body standing at `at`, overlap a solid static fixture that is not one way? The Rust world has no such
/// query, so this is the box overlap query narrowed to the static bodies that have a solid collider that is not
/// one way.
pub fn overlaps_static(world: &PhysicsWorld, at: Vec2, min: Vec2, size: Vec2) -> bool {
    world
        .overlap_box(at + min + size * 0.5, size, ALL_LAYERS, false)
        .into_iter()
        .filter_map(|handle| world.body(handle))
        .filter(|body| body.kind() == BodyKind::Static)
        .any(|body| {
            body.colliders().iter().any(|&handle| {
                world
                    .collider(handle)
                    .is_some_and(|c| c.role() == ColliderRole::Solid && !c.is_one_way())
            })
        })
}
