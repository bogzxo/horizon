//! A step only looks at what has changed. That it leaves nothing out is seen beside a second world that everything is
//! done to as well, and whose physics looks at all of it in every step.

use std::cell::RefCell;
use std::rc::Rc;

use glam::{Quat, Vec3};
use horizon_scene::{Component, EntityId, SnapshotCodecs, Spatial, World, WorldSnapshot};

use crate::pose::{Pose3D, world_pose};
use crate::solver::Kind;
use crate::*;

const DT: f32 = 1.0 / 60.0;

/// xorshift64*
#[derive(Clone, Copy)]
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as usize % end
    }
    /// Once in so many times.
    fn once_in(&mut self, times: usize) -> bool {
        self.below(times) == 0
    }
    fn place(&mut self) -> Vec3 {
        Vec3::new(self.below(9) as f32, self.below(5) as f32, self.below(9) as f32) - Vec3::new(4.0, 0.0, 4.0)
    }
}

struct Side {
    world: World,
    codecs: SnapshotCodecs,
    kept: Option<WorldSnapshot>,
    everything: bool,
    visited: usize,
}

fn codec<T: Component + serde::Serialize + serde::de::DeserializeOwned>(codecs: &mut SnapshotCodecs, tag: &str) {
    let encode = |value: &T| bincode::serialize(value).map_err(|e| e.to_string());
    codecs.component(tag, encode, |bytes| bincode::deserialize(bytes).map_err(|e| e.to_string())).unwrap();
}

fn key(number: usize) -> ShapeKey {
    ShapeKey([number as u8; 32])
}

fn shape(number: usize) -> ShapeData {
    let half_extent = Vec3::new(0.5 + number as f32 * 0.1, 0.5, 0.5);
    ShapeData::Pieces(vec![ShapePiece::Box { center: Vec3::ZERO, rotation: Quat::IDENTITY, half_extent }])
}

impl Side {
    fn new(everything: bool) -> Self {
        let mut codecs = SnapshotCodecs::default();
        codec::<Collider3D>(&mut codecs, "collider");
        codec::<BlockCollider3D>(&mut codecs, "block");
        codec::<RigidBody3D>(&mut codecs, "body");
        codec::<CharacterBody3D>(&mut codecs, "character");
        codec::<SpringArm3D>(&mut codecs, "arm");
        codec::<Joint3D>(&mut codecs, "joint");
        // Every shape there will be, so that a snapshot can always be read.
        let mut shapes = ShapeRegistry::default();
        (0..4).for_each(|i| shapes.insert(key(i), shape(i)));
        let shapes = Rc::new(RefCell::new(shapes));
        codecs
            .resource_into::<Physics3D>(
                "physics",
                |physics, out| {
                    physics.encode(out);
                    Ok(())
                },
                move |bytes| {
                    let mut physics = Physics3D::new();
                    physics.decode(bytes, &shapes.borrow()).map_err(|e| e.to_string())?;
                    Ok(physics)
                },
            )
            .unwrap();
        let mut world = World::new();
        world.resources.insert(Physics3D::new());
        Self { world, codecs, kept: None, everything, visited: 0 }
    }

    fn physics(&mut self) -> &mut Physics3D {
        self.world.resources.get_mut().expect("it is put in at the start")
    }

    fn tick(&mut self) {
        // Nobody asks for a step when nothing physical is left. Then nobody takes away what was there, too.
        for step in [|world: &mut World| world.fixed_update(DT), |world: &mut World| Physics3D::tick(world, 0.0)] {
            let everything = self.everything;
            let state = self.physics().state_mut();
            state.reading.visited = 0;
            if everything {
                state.look_at_everything();
            }
            step(&mut self.world);
            self.visited += self.physics().state().reading.visited;
        }
    }

    fn alive(&self) -> Vec<EntityId> {
        self.world.iter().map(|(id, _)| id).collect()
    }

    /// One thing that somebody could do between two ticks.
    fn change(&mut self, mut random: Random) {
        let random = &mut random;
        let alive = self.alive();
        if alive.len() < 15 || (alive.len() < 60 && random.once_in(4)) {
            let id = self.world.spawn(["door", "crate", "tree"][random.below(3)]);
            if random.once_in(2) && !alive.is_empty() {
                self.world.set_parent(id, Some(alive[random.below(alive.len())])).unwrap();
            }
            if !random.once_in(8) {
                // Like a folder, which makes no difference to where the things in it are.
                let place = if random.once_in(3) { Vec3::ZERO } else { random.place() };
                self.world.set_spatial(id, Spatial::D3(Pose3D::position(place)));
                self.equip(id, random);
            }
            return;
        }
        let [id, other] = [(); 2].map(|_| alive[random.below(alive.len())]);
        let parts: Vec<_> = self.world.entity(id).unwrap().component_ids().collect();
        let part = parts.get(random.below(parts.len().max(1))).copied();
        let world = &mut self.world;
        match random.below(26) {
            0..=6 => {
                if let Some(pose) = world.entity_mut(id).unwrap().transform3d_mut() {
                    match random.below(4) {
                        0 => pose.rotation = Quat::from_rotation_y(random.below(4) as f32),
                        1 => pose.scale = Vec3::new(1.0, random.below(3) as f32, [1.0, 2.0][random.below(2)]),
                        _ => pose.position = random.place(),
                    }
                }
            }
            7 | 8 => drop(world.set_parent(id, Some(other).filter(|_| random.below(3) > 0))),
            9 => drop(world.reorder_child(id, random.below(3))),
            10 => drop(world.set_entity_enabled(id, random.below(3) > 0)),
            // Without anybody being told.
            11 => world.entity_mut(id).unwrap().enabled ^= true,
            12 if random.once_in(3) => drop(world.destroy(id)),
            13 | 14 => {
                let Some(part) = part else { return };
                let on = !world.is_enabled(part).unwrap();
                world.set_enabled(part, on);
            }
            15 => drop(part.map(|part| world.remove(part))),
            16 => drop(part.map(|part| world.move_component(part, other))),
            17 => {
                if let Some(old) = world.get_mut::<Collider3D>(id) {
                    old.enabled ^= true;
                }
            }
            18 => {
                let new = collider(random);
                if let Some(old) = world.get_mut::<Collider3D>(id) {
                    *old = new;
                }
            }
            19 => {
                if let Some(old) = world.get_mut::<RigidBody3D>(id) {
                    old.kind = [BodyKind3D::Dynamic, BodyKind3D::Kinematic][random.below(2)];
                    old.velocity = Vec3::Y * random.below(5) as f32;
                }
            }
            20 => {
                if let Some(old) = world.get_mut::<CharacterBody3D>(id) {
                    old.velocity = random.place();
                }
            }
            21 => {
                let flat = [Spatial::D2(Default::default()), Spatial::None][random.below(2)];
                let pose = Spatial::D3(Pose3D::position(random.place()));
                world.set_spatial(id, if random.once_in(3) { flat } else { pose });
            }
            22 => world.entity_mut(id).unwrap().name = ["door", "crate", "tree"][random.below(3)].into(),
            _ => self.equip(id, random),
        }
    }

    fn equip(&mut self, id: EntityId, random: &mut Random) {
        let world = &mut self.world;
        match random.below(14) {
            0..=4 => drop(world.add(id, collider(random))),
            5 | 6 => drop(world.add(id, BlockCollider3D { geometry: key(random.below(4)), layer: 1 })),
            7..=9 => {
                let kind = [BodyKind3D::Dynamic, BodyKind3D::Kinematic][random.below(2)];
                world.add(id, RigidBody3D { kind, ..Default::default() });
                world.add(id, collider(random));
            }
            10 => {
                world.add(id, CharacterBody3D::default());
                world.add(id, Collider3D { shape: ColliderShape3D::Capsule, radius: 0.3, ..Default::default() });
            }
            11 => drop(world.add(id, SpringArm3D { length: random.below(4) as f32, ..Default::default() })),
            _ => {
                world.add(id, RigidBody3D::default());
                let to = ["", "door", "nobody"][random.below(3)].into();
                world.add(id, Joint3D { to, ..Default::default() });
            }
        }
    }

    /// What a world doesn't know of.
    fn change_from_outside(&mut self, mut random: Random) {
        match random.below(6) {
            // A shape is cooked, or its file is gone.
            0..=2 => {
                let number = random.below(4);
                self.physics().shapes_mut().insert(key(number), shape(number));
            }
            3 => drop(self.physics().shapes_mut().remove(key(random.below(4)))),
            4 => match self.kept.take() {
                Some(kept) => self.world.restore(&kept, &self.codecs).unwrap(),
                None => self.kept = Some(self.world.snapshot(&self.codecs).unwrap()),
            },
            // The scene stays and physics begins anew, as after a reload.
            _ => drop(self.world.resources.insert(Physics3D::new())),
        }
    }

    /// Everything that the next step depends on, without the number of the world.
    fn digest(&mut self) -> Vec<u8> {
        let mut bytes = Vec::new();
        self.physics().encode(&mut bytes);
        bytes.split_off(24)
    }

    /// Asks the world itself what physics should have.
    fn check(&mut self, step: usize) {
        let physics = self.world.resources.get::<Physics3D>().unwrap();
        let state = physics.state();
        let kind = |id: EntityId| {
            let entity = self.world.entity(id)?;
            let mut on = entity.component_infos().filter(|c| c.enabled).filter_map(|c| {
                let body = self.world.component::<RigidBody3D>(c.id).map(|body| match body.kind {
                    BodyKind3D::Dynamic => Kind::Dynamic,
                    BodyKind3D::Kinematic => Kind::Kinematic,
                });
                let walks = self.world.component::<CharacterBody3D>(c.id).map(|_| Kind::Character);
                let still = self.world.component::<Collider3D>(c.id).is_some()
                    || self.world.component::<BlockCollider3D>(c.id).is_some()
                    || self.world.component::<SpringArm3D>(c.id).is_some();
                walks.or(body).or(still.then_some(Kind::Static))
            });
            let first = on.next()?;
            // The first body counts, and a character before any.
            let all: Vec<_> = std::iter::once(first).chain(on).collect();
            let kind = all.iter().find(|kind| **kind == Kind::Character);
            let kind = kind.or(all.iter().find(|kind| **kind != Kind::Static)).unwrap_or(&Kind::Static);
            Some(*kind).filter(|_| self.world.hierarchy_enabled(id) && world_pose(&self.world, id).is_some())
        };
        let wanted: Vec<_> = self.world.iter().filter_map(|(id, _)| Some((id, kind(id)?))).collect();
        let found: Vec<_> = state.records.iter().map(|(id, record)| (*id, record.kind)).collect();
        let sorted = |mut list: Vec<(EntityId, Kind)>| {
            list.sort_unstable_by_key(|(id, _)| *id);
            list
        };
        assert_eq!(sorted(wanted), found, "step {step}");
        for (id, record) in &state.records {
            let pose = world_pose(&self.world, *id).unwrap();
            let mut above = self.world.parent_of(*id).flatten();
            let mut carried = false;
            while let Some(parent) = above {
                carried |= kind(parent).is_some_and(|kind| kind != Kind::Static);
                above = self.world.parent_of(parent).flatten();
            }
            assert_eq!(record.carried, carried, "step {step}: whether {id:?} goes along with something");
            if record.kind != Kind::Static {
                continue;
            }
            // What goes along with a body has been written back since, a little rounded.
            let far = if carried { 1e-2 * (1.0 + pose.position.abs().max_element()) } else { 0.0 };
            let place = record.place.position;
            assert!(
                place.abs_diff_eq(pose.position, far),
                "step {step}: {id:?} is at {place}, not at {}",
                pose.position
            );
            for collider in &record.colliders {
                let Some(handle) = collider.handle else { continue };
                let at = convert::vec3(state.sim.colliders[handle].translation());
                let offset = if let solver::Source::Collider(c) = &collider.source { c.offset } else { Vec3::ZERO };
                let wanted = pose.position + pose.rotation * (offset * pose.scale);
                assert!(
                    at.abs_diff_eq(wanted, 1e-3 + far),
                    "step {step}: the collider of {id:?} is at {at}, not at {wanted}"
                );
            }
        }
    }
}

fn collider(random: &mut Random) -> Collider3D {
    Collider3D {
        shape: [ColliderShape3D::Box, ColliderShape3D::Sphere, ColliderShape3D::Mesh, ColliderShape3D::Convex]
            [random.below(4)],
        geometry: Some(key(random.below(4))).filter(|_| !random.once_in(5)),
        offset: Vec3::X * random.below(2) as f32,
        sensor: random.once_in(6),
        enabled: !random.once_in(6),
        ..Default::default()
    }
}

#[test]
fn a_step_leaves_nothing_out_that_has_changed() {
    let steps = if cfg!(debug_assertions) { 1_000 } else { 6_000 };
    for seed in 1..=6 {
        let mut random = Random(0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(seed));
        let mut twins = [Side::new(false), Side::new(true)];
        for step in 0..steps {
            let version = twins.each_mut().map(|side| side.physics().ground_version());
            // Now and then nothing happens for a while.
            if step / 40 % 4 != 3 {
                for _ in 0..random.below(4) {
                    twins.iter_mut().for_each(|side| side.change(random));
                    random.below(2);
                }
                if random.once_in(6) {
                    twins.iter_mut().for_each(|side| side.change_from_outside(random));
                    random.below(2);
                }
            }
            twins.iter_mut().for_each(Side::tick);
            let mut at = 0;
            let ground = twins.each_mut().map(|side| {
                let changes = side.physics().ground_changes(version[at]);
                at += 1;
                changes.map(|boxes| boxes.map(|b| format!("{b:?}")).collect::<Vec<_>>())
            });
            assert_eq!(ground[0], ground[1], "seed {seed}, step {step}: where the ground has changed");
            let [quick, thorough] = twins.each_mut().map(|side| side.digest());
            assert!(quick == thorough, "seed {seed}, step {step}: the two are different");
            let problems = twins.each_mut().map(|side| {
                side.physics().take_problems().into_iter().map(|problem| problem.message).collect::<Vec<_>>()
            });
            assert_eq!(problems[0], problems[1], "seed {seed}, step {step}");
            twins[0].check(step);
        }
        let [quick, thorough] = twins.map(|side| side.visited);
        println!("{quick} visits in place of {thorough}");
        assert!(quick * 3 < thorough * 2, "{quick} visits in place of {thorough}");
    }
}

/// Counted and not timed, because a number is the same on every computer.
#[test]
fn what_stands_still_is_not_looked_at() {
    let mut world = World::new();
    let still = |world: &mut World, at: Vec3| {
        let id = world.spawn("tree");
        world.set_spatial(id, Spatial::D3(Pose3D::position(at)));
        world.add(id, Collider3D::default());
        id
    };
    let trees: Vec<_> = (0..5_000).map(|i| still(&mut world, Vec3::new(i as f32 * 3.0, 0.0, 9.0))).collect();
    let group = world.spawn("group");
    world.set_spatial(group, Spatial::D3(Pose3D::default()));
    for i in 0..100 {
        let id = still(&mut world, Vec3::new(i as f32 * 3.0, 0.0, 18.0));
        world.set_parent(id, Some(group)).unwrap();
    }
    let floor = still(&mut world, -Vec3::Y * 0.5);
    world.get_mut::<Collider3D>(floor).unwrap().size = Vec3::new(20.0, 1.0, 6.0);
    let walker = still(&mut world, Vec3::Y);
    world.add(walker, CharacterBody3D::default());
    let visits = |world: &mut World| {
        world.fixed_update(DT);
        world.resources.get::<Physics3D>().unwrap().state().reading.visited
    };
    assert_eq!(visits(&mut world), 5_103);
    // The components of the first tick were new.
    visits(&mut world);
    assert_eq!([(); 3].map(|_| visits(&mut world)), [1; 3], "nothing but the character");
    world.entity_mut(trees[7]).unwrap().transform3d_mut().unwrap().position.y = 1.0;
    assert_eq!([(); 2].map(|_| visits(&mut world)), [2, 1]);
    world.entity_mut(group).unwrap().transform3d_mut().unwrap().position.y = 1.0;
    assert_eq!([(); 2].map(|_| visits(&mut world)), [102, 1], "the group, what is in it, and the character");
}

/// Costs nothing while it sleeps, and is back when something falls on it, when it is pushed and when a script moves it.
#[test]
fn a_body_that_sleeps_is_not_looked_at() {
    let mut world = World::new();
    let put = |world: &mut World, name: &str, at: Vec3, body: bool| {
        let id = world.spawn(name);
        world.set_spatial(id, Spatial::D3(Pose3D::position(at)));
        world.add(id, Collider3D::default());
        if body {
            world.add(id, RigidBody3D::default());
        }
        id
    };
    let floor = put(&mut world, "floor", -Vec3::Y * 0.5, false);
    world.get_mut::<Collider3D>(floor).unwrap().size = Vec3::new(400.0, 1.0, 9.0);
    let group = world.spawn("group");
    world.set_spatial(group, Spatial::D3(Pose3D::position(Vec3::new(0.3, 0.1, -0.7))));
    let crates: Vec<_> = (0..60).map(|i| put(&mut world, "crate", Vec3::new(i as f32 * 3.0 - 90.0, 0.6, 0.0), true)).collect();
    for id in &crates[30..] {
        world.set_parent(*id, Some(group)).unwrap();
    }
    let visits = |world: &mut World| {
        world.fixed_update(DT);
        world.resources.get::<Physics3D>().unwrap().state().reading.visited
    };
    let settles = |world: &mut World| (0..600).any(|_| visits(world) == 0);
    let height = |world: &World, id: EntityId| world_pose(world, id).unwrap().position.y;
    assert!(settles(&mut world), "all of them sleep");
    assert!((height(&world, crates[3]) - 0.5).abs() < 0.02);

    let above = world_pose(&world, crates[7]).unwrap().position + Vec3::new(0.4, 3.0, 0.0);
    let falls = put(&mut world, "crate", above, true);
    assert!((0..60).any(|_| visits(&mut world) == 2), "it wakes the one it falls on and no other");
    assert!(settles(&mut world) && height(&world, falls) < 1.6);

    for id in [crates[11], crates[41]] {
        let physics = world.resources.get_mut::<Physics3D>().unwrap();
        let weight = physics.weight(id).unwrap();
        physics.push(id, Vec3::Y * 5.0 * weight, None);
        let before = height(&world, id);
        (0..6).for_each(|_| _ = visits(&mut world));
        assert!(height(&world, id) > before + 0.1, "it flies, and the world has seen it");
        assert!(settles(&mut world));
    }

    world.entity_mut(crates[20]).unwrap().transform3d_mut().unwrap().position.y = 4.0;
    (0..200).for_each(|_| _ = visits(&mut world));
    assert!((height(&world, crates[20]) - 0.5).abs() < 0.02, "it fell from where it was put");
}

/// The random run hardly ever comes by here.
#[test]
fn what_is_deep_down_knows_that_it_hangs_on_something_else_though_it_stays_where_it_is() {
    let mut world = World::new();
    let ids = ["one", "other", "folder", "shelf", "tree"].map(|name| {
        let id = world.spawn(name);
        world.set_spatial(id, Spatial::D3(Pose3D::default()));
        id
    });
    let [one, other, folder, shelf, tree] = ids;
    world.add(tree, Collider3D::default());
    for (child, parent) in [(folder, one), (shelf, folder), (tree, shelf)] {
        world.set_parent(child, Some(parent)).unwrap();
    }
    let above = |world: &mut World| {
        world.fixed_update(DT);
        world.resources.get::<Physics3D>().unwrap().state().records[&tree].ancestors.clone()
    };
    // The components of the first tick were new.
    assert_eq!([(); 2].map(|_| above(&mut world))[1], [shelf, folder, one]);
    world.set_parent(folder, Some(other)).unwrap();
    assert_eq!(above(&mut world), [shelf, folder, other]);
}
