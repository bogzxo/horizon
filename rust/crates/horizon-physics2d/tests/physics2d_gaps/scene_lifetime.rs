//! Scene objects that are switched off, and what is under one that is. A body follows the object
//! it belongs to: out of the simulation while the object, or anything above it, is switched off,
//! back where it was when it is switched on, gone when the component is. The physics world is
//! still stepped once a tick however many objects there are.
//! C#: `Entity.Enabled` and the `Enabled` of `PhysicsBodyComponent2D`, which the world never
//! looked at.

use std::cell::Cell;
use std::rc::Rc;

use glam::Vec2;
use horizon_physics2d::{BodyKind, PhysicsStep2D, PhysicsWorld2D, RigidBody2D};
use horizon_scene::{EntityId, World as SceneWorld};

const DT: f32 = 1.0 / 60.0;

fn mover(scene: &mut SceneWorld, name: &str) -> EntityId {
    let id = scene.spawn(name);
    scene.add(
        id,
        RigidBody2D::new(BodyKind::Dynamic).with_gravity_scale(0.0),
    );
    id
}

fn body_of(scene: &SceneWorld, id: EntityId) -> horizon_physics2d::BodyHandle {
    scene.get::<RigidBody2D>(id).unwrap().body.unwrap()
}

fn go(scene: &mut SceneWorld, id: EntityId, speed: f32) {
    let body = body_of(scene, id);
    scene
        .resources
        .get_mut::<PhysicsWorld2D>()
        .unwrap()
        .world
        .body_mut(body)
        .unwrap()
        .set_velocity(Vec2::X * speed);
}

fn enabled(scene: &SceneWorld, id: EntityId) -> bool {
    let body = body_of(scene, id);
    scene
        .resources
        .get::<PhysicsWorld2D>()
        .unwrap()
        .world
        .is_body_enabled(body)
}

fn x_of(scene: &SceneWorld, id: EntityId) -> f32 {
    scene.transform(id).unwrap().position.x
}

/// A switched off object stands where it was, and goes on from there when it is switched on. The
/// object next to it moves one step a tick all along, so the world was stepped once and not twice
/// or not at all.
#[test]
fn a_switched_off_object_stands_still_and_resumes_while_the_world_goes_on() {
    let mut scene = SceneWorld::new();
    let off = mover(&mut scene, "off");
    let on = mover(&mut scene, "on");
    scene.initialize_all();
    go(&mut scene, off, 60.0);
    go(&mut scene, on, 60.0);

    scene.fixed_update(DT);
    assert!((x_of(&scene, off) - 1.0).abs() < 1e-4);

    assert!(scene.set_entity_enabled(off, false));
    assert!(!enabled(&scene, off));
    assert!(enabled(&scene, on));
    for _ in 0..3 {
        scene.fixed_update(DT);
    }
    assert!((x_of(&scene, off) - 1.0).abs() < 1e-4, "it did not move");
    assert!(
        (x_of(&scene, on) - 4.0).abs() < 1e-3,
        "the other went on, once a tick"
    );

    assert!(scene.set_entity_enabled(off, true));
    assert!(enabled(&scene, off));
    scene.fixed_update(DT);
    assert!(
        (x_of(&scene, off) - 2.0).abs() < 1e-3,
        "from where it stood"
    );
}

/// Everything under an object that is switched off is off with it, and on again when it is.
#[test]
fn a_switched_off_parent_takes_the_bodies_of_its_children_with_it() {
    let mut scene = SceneWorld::new();
    let parent = scene.spawn("parent");
    let child = scene.spawn_child(parent, "child").unwrap();
    let grandchild = scene.spawn_child(child, "grandchild").unwrap();
    for id in [child, grandchild] {
        scene.add(
            id,
            RigidBody2D::new(BodyKind::Dynamic).with_gravity_scale(0.0),
        );
    }
    scene.initialize_all();

    scene.set_entity_enabled(parent, false);
    assert!(!enabled(&scene, child));
    assert!(!enabled(&scene, grandchild));

    scene.set_entity_enabled(parent, true);
    assert!(enabled(&scene, child));
    assert!(enabled(&scene, grandchild));

    // A child that is off by itself stays off when the parent comes back
    scene.set_entity_enabled(child, false);
    scene.set_entity_enabled(parent, false);
    scene.set_entity_enabled(parent, true);
    assert!(!enabled(&scene, child));
    assert!(!enabled(&scene, grandchild));
}

/// An explicit stepper does not step twice for it either.
#[test]
fn switching_off_leaves_the_registered_step_once_per_tick() {
    let mut scene = SceneWorld::new();
    let stepper = scene.spawn("stepper");
    scene.add(stepper, PhysicsStep2D::default());
    let a = mover(&mut scene, "a");
    let b = mover(&mut scene, "b");
    scene.initialize_all();
    go(&mut scene, a, 60.0);
    go(&mut scene, b, 60.0);

    scene.set_entity_enabled(a, false);
    scene.set_entity_enabled(a, true);
    scene.fixed_update(DT);
    assert!((x_of(&scene, b) - 1.0).abs() < 1e-3);
    assert!((x_of(&scene, a) - 1.0).abs() < 1e-3);
}

/// What is switched off hears nothing, and what comes back hears of what it meets.
#[test]
fn a_switched_off_object_gets_no_contact_events_until_it_is_back() {
    let mut scene = SceneWorld::new();
    let entered = Rc::new(Cell::new(0));

    let wall = scene.spawn("wall");
    scene.add(
        wall,
        RigidBody2D::new(BodyKind::Static).with_rectangle(Vec2::new(10.0, 100.0)),
    );
    scene.entity_mut(wall).unwrap().transform_mut().position = Vec2::new(20.0, 0.0);

    let hits = Rc::clone(&entered);
    let walker = scene.spawn("walker");
    scene.add(
        walker,
        RigidBody2D::new(BodyKind::Dynamic)
            .with_gravity_scale(0.0)
            .with_rectangle(Vec2::new(10.0, 10.0))
            .with_on_collision_enter(move |_, _| hits.set(hits.get() + 1)),
    );
    let other = mover(&mut scene, "bystander");
    scene.initialize_all();

    scene.set_entity_enabled(walker, false);
    go(&mut scene, walker, 600.0);
    for _ in 0..30 {
        scene.fixed_update(DT);
    }
    assert_eq!(0, entered.get());
    assert!(x_of(&scene, walker) < 1.0, "it never left");

    // Back, it runs into the wall and hears of it
    scene.set_entity_enabled(walker, true);
    for _ in 0..5 {
        scene.fixed_update(DT);
    }
    assert!(entered.get() >= 1, "heard of the wall once it was back");
    let _ = other;
}

/// Taking the component of an object that is switched off takes its body out of the world.
#[test]
fn destroying_an_object_that_is_switched_off_removes_its_body() {
    let mut scene = SceneWorld::new();
    let id = mover(&mut scene, "gone");
    scene.initialize_all();
    let body = body_of(&scene, id);

    scene.set_entity_enabled(id, false);
    scene.destroy(id);
    assert!(
        scene
            .resources
            .get::<PhysicsWorld2D>()
            .unwrap()
            .world
            .body(body)
            .is_none()
    );
}

/// The `PhysicsWorld` the scene holds still answers for a disabled body by handle.
#[test]
fn the_world_can_be_asked_about_a_switched_off_body() {
    let mut scene = SceneWorld::new();
    let id = mover(&mut scene, "asked");
    scene.initialize_all();
    scene.set_entity_enabled(id, false);
    let physics: &PhysicsWorld2D = scene.resources.get().unwrap();
    let world: &horizon_physics2d::PhysicsWorld = &physics.world;
    assert!(!world.body(body_of(&scene, id)).unwrap().is_enabled());
}

/// Whoever asks the scene what has changed hears of the body that moves and of none that stands. With thousands of crates
/// at rest every reader would otherwise go over all of them in every tick.
#[test]
fn a_body_at_rest_is_no_change() {
    let mut scene = SceneWorld::new();
    let still = mover(&mut scene, "still");
    let moving = mover(&mut scene, "moving");
    scene.initialize_all();
    go(&mut scene, moving, 60.0);
    let mut seen = Default::default();
    for _ in 0..3 {
        scene.fixed_update(DT);
        scene.update(DT);
    }
    drop(scene.changes_since(&mut seen));
    scene.fixed_update(DT);
    scene.update(DT);
    let changed: Vec<_> = scene.changes_since(&mut seen).unwrap().collect();
    assert_eq!(changed, [moving.index()]);
    assert!((x_of(&scene, moving) - 4.0).abs() < 1e-3);

    // Somebody else puts it elsewhere, and its body takes it back.
    scene.entity_mut(still).unwrap().transform_mut().position.x = 5.0;
    scene.update(DT);
    assert_eq!(x_of(&scene, still), 0.0);
}
