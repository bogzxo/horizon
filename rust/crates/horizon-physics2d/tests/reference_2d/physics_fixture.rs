//! C#: `Horizon.Tests/Physics/PhysicsFixtureTests.cs`
//!
//! C# asks fixtures directly (`fixture.TestIntersection(other, thisBody, otherBody)`). The Rust shapes have no
//! public pairwise test, so each side is asked the way the world asks it: the other shape sits on a static body
//! at its place and the first one is the probe of an overlap query.
use glam::Vec2;
use horizon_physics2d::{BodyKind, ColliderRole, ColliderShape, PhysicsWorld};

use crate::common::*;

/// A world with `shape` on a static body at `at`.
fn lone(shape: ColliderShape, at: Vec2) -> (PhysicsWorld, horizon_physics2d::BodyHandle) {
    let mut world = PhysicsWorld::new();
    let body = create(&mut world, BodyKind::Static, at);
    world
        .add_collider(body, shape, ColliderRole::Solid, "", false)
        .expect("body exists");
    (world, body)
}

/// `circle.TestIntersection(box, circleBody, boxBody)` and `box.TestIntersection(circle, boxBody, circleBody)`
fn box_and_circle_agree(box_x: f32, box_y: f32, circle_x: f32, circle_y: f32, touching: bool) {
    // new RectanglePhysicsFixture(Vector2.Zero, new Vector2(20, 20)), new CirclePhysicsFixture(5, new Vector2(30, 0))
    let (box_min, box_size) = (Vec2::ZERO, Vec2::new(20.0, 20.0));
    let (circle_center, circle_radius) = (Vec2::new(30.0, 0.0), 5.0);
    let (box_body, circle_body) = (Vec2::new(box_x, box_y), Vec2::new(circle_x, circle_y));

    // The circle asks, the box is in the world
    let (world, solid_box) = lone(ColliderShape::rectangle(box_min, box_size), box_body);
    let found = world.overlap_circle(circle_body + circle_center, circle_radius, ALL_LAYERS, true);
    assert_eq!(
        touching,
        found.contains(&solid_box),
        "circle asking the box ({box_x}, {box_y}) ({circle_x}, {circle_y})"
    );

    // The box asks, the circle is in the world
    let (world, solid_circle) = lone(
        ColliderShape::circle(circle_center, circle_radius),
        circle_body,
    );
    let found = world.overlap_box(
        box_body + box_min + box_size * 0.5,
        box_size,
        ALL_LAYERS,
        true,
    );
    assert_eq!(
        touching,
        found.contains(&solid_circle),
        "box asking the circle ({box_x}, {box_y}) ({circle_x}, {circle_y})"
    );
}

// A box and a circle on two bodies that stand apart, neither fixture sat in the middle of its body (with both in
// the middle the mistake cancels itself out, which is how it hid). Whoever asks, the answer has to be the same,
// and for years it was not. The box measured the circle from where its own body stood.

/// C#: `PhysicsFixtureTests.A_box_and_a_circle_agree_on_whether_they_touch` (0, 0, -12, 10, true): the circle
/// ends up inside of the box
#[test]
fn a_box_and_a_circle_agree_on_whether_they_touch_circle_inside_box() {
    box_and_circle_agree(0.0, 0.0, -12.0, 10.0, true);
}

/// C#: `PhysicsFixtureTests.A_box_and_a_circle_agree_on_whether_they_touch` (0, 0, 25, -5, false): nowhere
/// near, the bodies swapped had them touching
#[test]
fn a_box_and_a_circle_agree_on_whether_they_touch_nowhere_near() {
    box_and_circle_agree(0.0, 0.0, 25.0, -5.0, false);
}

/// C#: `PhysicsFixtureTests.A_box_and_a_circle_agree_on_whether_they_touch` (100, 200, 94, 210, true): just
/// into the right edge, a long way from the origin
#[test]
fn a_box_and_a_circle_agree_on_whether_they_touch_far_from_the_origin() {
    box_and_circle_agree(100.0, 200.0, 94.0, 210.0, true);
}

/// C#: `PhysicsFixtureTests.A_box_and_a_circle_agree_on_whether_they_touch` (100, 200, 100, 200, false): both
/// bodies on one spot and the circle out to the side
#[test]
fn a_box_and_a_circle_agree_on_whether_they_touch_bodies_on_one_spot() {
    box_and_circle_agree(100.0, 200.0, 100.0, 200.0, false);
}

/// C#: `PhysicsFixtureTests.A_box_and_a_circle_agree_on_whether_they_touch` (-300, 50, 500, 500, false)
#[test]
fn a_box_and_a_circle_agree_on_whether_they_touch_far_apart() {
    box_and_circle_agree(-300.0, 50.0, 500.0, 500.0, false);
}

/// C#: `PhysicsFixtureTests.Two_boxes_only_touch_when_their_bodies_bring_them_together`
#[test]
fn two_boxes_only_touch_when_their_bodies_bring_them_together() {
    let size = Vec2::new(16.0, 16.0);
    let touch = |a: Vec2, b: Vec2| {
        let (world, solid) = lone(ColliderShape::rectangle(Vec2::ZERO, size), b);
        let from_a = world
            .overlap_box(a + size * 0.5, size, ALL_LAYERS, true)
            .contains(&solid);
        let (world, solid) = lone(ColliderShape::rectangle(Vec2::ZERO, size), a);
        let from_b = world
            .overlap_box(b + size * 0.5, size, ALL_LAYERS, true)
            .contains(&solid);
        (from_a, from_b)
    };

    assert_eq!(
        (true, true),
        touch(Vec2::new(40.0, 40.0), Vec2::new(50.0, 45.0))
    );
    assert_eq!(
        (false, false),
        touch(Vec2::new(40.0, 40.0), Vec2::new(60.0, 40.0))
    );
}

/// C#: `PhysicsFixtureTests.Nothing_runs_into_an_outline_but_particles`
///
/// The outline side of the C# pair (`outline.TestIntersection(box, ..)`) needs a pairwise shape test the
/// crate does not expose; the box asking the outline is covered by the world, and the extents are as C# says.
#[test]
fn nothing_runs_into_an_outline_but_particles() {
    let outline = ColliderShape::outline(vec![
        Vec2::new(-5.0, 0.0),
        Vec2::new(5.0, 0.0),
        Vec2::new(5.0, 0.0),
        Vec2::new(0.0, 8.0),
    ]);
    let (world, solid) = lone(outline.clone(), Vec2::ZERO);

    // new RectanglePhysicsFixture(new Vector2(-10, -10), new Vector2(20, 20)) at the same spot
    let found = world.overlap_box(Vec2::ZERO, Vec2::new(20.0, 20.0), ALL_LAYERS, true);
    assert!(!found.contains(&solid), "a box ran into an outline");

    let (min, max) = outline.local_bounds().expect("an outline has extents");
    assert_eq!(Vec2::new(-5.0, 0.0), min);
    assert_eq!(Vec2::new(5.0, 8.0), max);
}
