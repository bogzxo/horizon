//! Whole scenes, with characters on real prototype blocks.

use std::collections::BTreeMap;

use glam::{Quat, Vec3, Vec4};
use horizon_blockout3d::{BlockShape, BlockSpec, ColliderPiece};
use horizon_nature::SurfaceType;
use horizon_scene::{EntityId, SnapshotError, Spatial, World};

use crate::pose::{Pose3D, set_world_pose, world_pose};
use crate::*;

const DT: f32 = 1.0 / 60.0;
const GRAVITY: Vec3 = Vec3::new(0.0, -9.81, 0.0);
const RADIUS: f32 = 0.3;
const HEIGHT: f32 = 1.8;

#[derive(Default)]
struct Scene {
    world: World,
    physics: Physics3D,
    keys: u8,
}

fn piece(piece: ColliderPiece) -> ShapePiece {
    match piece {
        ColliderPiece::Box { center, rotation, half_extent } => ShapePiece::Box { center, rotation, half_extent },
        ColliderPiece::Ball { center, radius } => ShapePiece::Ball { center, radius },
        ColliderPiece::Cylinder { center, half_height, radius } => ShapePiece::Cylinder { center, half_height, radius },
        ColliderPiece::Capsule { center, half_height, radius } => ShapePiece::Capsule { center, half_height, radius },
        ColliderPiece::Convex { points } => ShapePiece::Convex { points },
    }
}

fn at(position: Vec3) -> Pose3D {
    Pose3D { position, ..Default::default() }
}

fn capsule() -> Collider3D {
    Collider3D { shape: ColliderShape3D::Capsule, radius: RADIUS, height: HEIGHT, ..Default::default() }
}

impl Scene {
    fn key(&mut self, data: ShapeData) -> ShapeKey {
        self.keys += 1;
        let key = ShapeKey([self.keys; 32]);
        self.physics.shapes_mut().insert(key, data);
        key
    }

    fn entity(&mut self, name: &str, pose: Pose3D) -> EntityId {
        let id = self.world.spawn(name);
        self.world.set_spatial(id, Spatial::D3(pose));
        id
    }

    /// `pose` is in the world, not below the parent.
    fn child(&mut self, parent: EntityId, name: &str, pose: Pose3D) -> EntityId {
        let id = self.world.spawn_child(parent, name).expect("the parent is there");
        self.world.set_spatial(id, Spatial::D3(Pose3D::default()));
        assert!(set_world_pose(&mut self.world, id, pose));
        id
    }

    /// `position` is the middle of the block's bottom, or of the first step's front edge.
    fn block(&mut self, shape: BlockShape, size: Vec3, position: Vec3) -> EntityId {
        let spec = BlockSpec { shape, size };
        horizon_blockout3d::shape::check(&spec).expect("the block is legal");
        let pieces = spec.collider().pieces.into_iter().map(piece).collect();
        let geometry = self.key(ShapeData::Pieces(pieces));
        let stairs = matches!(spec.shape, BlockShape::LinearStairs { .. } | BlockShape::CurvedStairs { .. });
        let middle = if stairs { 0.0 } else { size.y * 0.5 };
        let id = self.entity("block", at(position + Vec3::Y * middle));
        self.world.add(id, BlockCollider3D { geometry, layer: 1 });
        id
    }

    /// Its top is at zero.
    fn ground(&mut self) -> EntityId {
        self.block(BlockShape::Box, Vec3::new(60.0, 1.0, 60.0), -Vec3::Y)
    }

    fn body(&mut self, pose: Pose3D, body: RigidBody3D, collider: Collider3D) -> EntityId {
        let id = self.entity("body", pose);
        self.world.add(id, body);
        self.world.add(id, collider);
        id
    }

    fn crate_at(&mut self, position: Vec3, mass: f32) -> EntityId {
        self.body(at(position), RigidBody3D { mass: Some(mass), ..Default::default() }, Collider3D::default())
    }

    /// A platform of `size` whose top middle is at `top`.
    fn platform(&mut self, size: Vec3, top: Vec3) -> EntityId {
        let body = RigidBody3D { kind: BodyKind3D::Kinematic, ..Default::default() };
        self.body(at(top - Vec3::Y * size.y * 0.5), body, Collider3D { size, ..Default::default() })
    }

    fn character(&mut self, feet: Vec3) -> EntityId {
        let id = self.entity("character", at(feet + Vec3::Y * HEIGHT * 0.5));
        self.world.add(id, CharacterBody3D::default());
        self.world.add(id, capsule());
        id
    }

    fn step(&mut self) {
        self.physics.sync(&self.world);
        self.physics.step(DT, GRAVITY);
        self.physics.write_back(&mut self.world);
    }

    /// What a player's script does: it walks on a floor, falls in the air, and moves on by one step.
    fn walk(&mut self, id: EntityId, wish: Vec3) -> CharacterState3D {
        self.steer(id, wish);
        self.step();
        self.state(id)
    }

    fn steer(&mut self, id: EntityId, wish: Vec3) {
        let on_floor = self.physics.character(id).is_some_and(|s| s.on_floor);
        let body = self.world.get_mut::<CharacterBody3D>(id).expect("a character");
        if on_floor {
            body.velocity = wish;
        } else {
            body.velocity += GRAVITY * DT;
        }
    }

    fn state(&self, id: EntityId) -> CharacterState3D {
        self.physics.character(id).expect("a character")
    }
    fn position(&self, id: EntityId) -> Vec3 {
        world_pose(&self.world, id).expect("a pose").position
    }
    fn feet(&self, id: EntityId) -> Vec3 {
        self.position(id) - Vec3::Y * HEIGHT * 0.5
    }
    fn velocity(&self, id: EntityId) -> Vec3 {
        self.world.get::<CharacterBody3D>(id).expect("a character").velocity
    }
    fn move_to(&mut self, id: EntityId, position: Vec3) {
        let pose = world_pose(&self.world, id).expect("a pose");
        set_world_pose(&mut self.world, id, Pose3D { position, ..pose });
    }

    fn digest(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        self.physics.encode(&mut bytes);
        bytes.split_off(24)
    }
}

fn wedge(angle: f32, run: f32) -> Vec3 {
    Vec3::new(4.0, angle.to_radians().tan() * run, run)
}

#[test]
fn stairs_17cm_climb_and_descend_without_leaving_floor() {
    for (speed, open) in [(1.5, false), (3.0, false), (5.0, false), (3.0, true)] {
        let mut scene = Scene::default();
        scene.ground();
        // Ten steps of 17 cm, 28 cm deep, and a landing behind them.
        let stairs = Vec3::new(2.0, 1.7, 2.8);
        scene.block(BlockShape::LinearStairs { steps: 10, open }, stairs, Vec3::ZERO);
        scene.block(BlockShape::Box, Vec3::new(4.0, 1.7, 6.0), Vec3::new(0.0, 0.0, -5.8));
        let id = scene.character(Vec3::new(0.0, 0.05, 2.0));
        for _ in 0..30 {
            scene.walk(id, Vec3::ZERO);
        }
        let mut last = scene.state(id).smooth_height;
        let mut fastest = 0.0_f32;
        for (way, z) in [(-1.0, -5.0), (1.0, 2.0)] {
            let mut ticks = 0;
            while (scene.position(id).z - z) * way < 0.0 {
                let before = scene.position(id);
                let state = scene.walk(id, Vec3::Z * way * speed);
                assert!(state.on_floor, "at {speed} m/s it left the floor at {}", scene.position(id));
                assert!(scene.position(id).y - before.y < 0.2);
                fastest = fastest.max((state.smooth_height - last).abs() / DT);
                last = state.smooth_height;
                ticks += 1;
                assert!(ticks < 1000, "at {speed} m/s it is stuck at {}", scene.position(id));
            }
            let height = scene.feet(id).y;
            let wanted = if way < 0.0 { 1.7 } else { 0.0 };
            assert!((height - wanted).abs() < 0.03, "its feet are at {height}");
            // It lost no more than a tenth of its speed on the way.
            let ideal = 7.0 / speed / DT;
            println!("{speed} m/s: {ticks} ticks, {ideal:.0} on the flat, camera at most {fastest:.2} m/s");
            assert!(ticks as f32 <= ideal * 1.1 + 2.0);
        }
        // A riser in one tick would be ten metres a second.
        assert!(fastest < speed * 1.7, "the camera moved at {fastest} m/s");
    }
}

#[test]
fn slope_46_walks_and_47_slides() {
    for (angle, walks) in [(46.0, true), (47.0, false)] {
        let mut scene = Scene::default();
        scene.ground();
        let size = wedge(angle, 6.0);
        scene.block(BlockShape::Wedge, size, Vec3::new(0.0, 0.0, -3.0));
        let id = scene.character(Vec3::new(0.0, 0.05, 1.0));
        let mut highest = 0.0_f32;
        for _ in 0..180 {
            let state = scene.walk(id, -Vec3::Z * 2.0);
            highest = highest.max(scene.feet(id).y);
            if walks && scene.feet(id).y > 0.3 {
                assert!(state.on_floor);
                assert!((state.floor_normal.y - f32::to_radians(angle).cos()).abs() < 1e-3);
            }
        }
        println!("{angle} degrees: walked up to {highest}");
        assert!(if walks { highest > 3.0 } else { highest < 0.3 }, "{angle} degrees: {highest}");

        // Put down in the middle of the slope.
        let id = scene.character(Vec3::new(1.0, size.y * 0.5 + 0.2, -3.0));
        for _ in 0..30 {
            scene.walk(id, Vec3::ZERO);
        }
        let from = scene.feet(id);
        for _ in 0..30 {
            assert_eq!(scene.walk(id, Vec3::ZERO).on_floor, walks);
        }
        let way = scene.feet(id) - from;
        println!("{angle} degrees: slid {way}");
        assert!(if walks { way.length() < 1e-3 } else { way.y < -0.5 && way.z > 0.4 }, "{way}");
    }
}

fn streamed_ground(scene: &mut Scene) -> (EntityId, impl Fn(i32) -> TerrainCollider3D + use<>) {
    let ground = scene.entity("streamed landscape", at(Vec3::ZERO));
    let geometry = scene.key(ShapeData::Pieces(vec![ShapePiece::Box {
        center: -Vec3::Y * 0.5,
        rotation: Quat::IDENTITY,
        half_extent: Vec3::new(64.0, 0.5, 64.0),
    }]));
    (ground, move |z| TerrainCollider3D {
        geometry,
        offset: Vec3::Z * (128.0 * z as f32),
        piece: glam::IVec2::new(0, z),
        layer: 1,
    })
}

#[test]
fn replacing_a_streamed_tile_is_not_a_platform_launch() {
    let mut scene = Scene::default();
    let (land, tile) = streamed_ground(&mut scene);
    let old = scene.world.add(land, tile(-1)).unwrap();
    scene.world.add(land, tile(0)).unwrap();
    scene.world.add(land, tile(1)).unwrap();
    let player = scene.character(Vec3::Y * 0.05);
    for _ in 0..30 {
        scene.walk(player, Vec3::ZERO);
    }
    assert!(scene.state(player).on_floor);
    let before = scene.feet(player);
    assert!(scene.world.remove(old));
    scene.world.add(land, tile(2)).unwrap();
    let state = scene.walk(player, Vec3::X * 3.0);
    let delta = scene.feet(player) - before;
    assert!(state.on_floor && state.platform_velocity.length() < 0.001, "{state:?}, displacement {delta:?}");
    assert!(delta.distance(Vec3::X * (3.0 * DT)) < 0.01, "{delta:?}");
}

#[test]
fn reusing_a_terrain_piece_number_does_not_carry_the_walker() {
    let mut scene = Scene::default();
    let (land, tile) = streamed_ground(&mut scene);
    let old = scene.world.add(land, tile(0)).unwrap();
    let player = scene.character(Vec3::Y * 0.05);
    for _ in 0..30 {
        scene.walk(player, Vec3::ZERO);
    }
    assert!(scene.state(player).on_floor);
    let before = scene.feet(player);
    // Obstacle batches are numbered independently of where they land.
    scene.world.component_mut::<TerrainCollider3D>(old).unwrap().offset += Vec3::Z * 128.0;
    scene.world.add(land, TerrainCollider3D { piece: glam::IVec2::X, ..tile(0) }).unwrap();
    let state = scene.walk(player, Vec3::ZERO);
    let delta = scene.feet(player) - before;
    assert!(state.on_floor && state.platform_velocity.length() < 0.001, "{state:?}, displacement {delta:?}");
    assert!(delta.length() < 0.01, "{delta:?}");
}

#[test]
fn platform_velocity_is_inherited_once() {
    let mut scene = Scene::default();
    let platform = scene.platform(Vec3::new(4.0, 0.5, 4.0), Vec3::ZERO);
    let id = scene.character(Vec3::Y * 0.05);
    let drive = |scene: &mut Scene, wish| {
        let to = scene.position(platform) + Vec3::X * 2.0 * DT;
        scene.move_to(platform, to);
        scene.walk(id, wish)
    };
    for _ in 0..30 {
        drive(&mut scene, Vec3::ZERO);
    }
    let offset = scene.position(id) - scene.position(platform);
    for _ in 0..60 {
        let state = drive(&mut scene, Vec3::ZERO);
        assert!(state.on_floor);
        assert!((state.platform_velocity - Vec3::X * 2.0).length() < 1e-3);
        // The script's velocity is its own.
        assert_eq!(scene.velocity(id), Vec3::ZERO);
    }
    let drift = scene.position(id) - scene.position(platform) - offset;
    assert!(drift.length() < 1e-3, "it drifted by {drift}");

    // A jump takes the velocity along, and takes it once.
    scene.world.get_mut::<CharacterBody3D>(id).unwrap().velocity = Vec3::Y * 4.0;
    scene.physics.leave_floor(id);
    let to = scene.position(platform) + Vec3::X * 2.0 * DT;
    scene.move_to(platform, to);
    scene.step();
    assert!(!scene.state(id).on_floor);
    let mut ticks = 0;
    loop {
        assert!((scene.velocity(id).x - 2.0).abs() < 1e-3, "{}", scene.velocity(id));
        let before = scene.position(id).x;
        let state = drive(&mut scene, Vec3::ZERO);
        if state.on_floor {
            break;
        }
        assert!((scene.position(id).x - before - 2.0 * DT).abs() < 1e-4);
        ticks += 1;
        assert!(ticks < 100);
    }
    assert!(ticks > 30);
    assert!(scene.velocity(id).length() < 1e-3, "after landing it is {}", scene.velocity(id));
    let drift = scene.position(id) - scene.position(platform) - offset;
    assert!(drift.length() < 0.05, "it landed {drift} beside its place");

    // Without inheritance the platform slides away under it.
    scene.world.get_mut::<CharacterBody3D>(id).unwrap().inherit_platform = false;
    let before = scene.position(id);
    for _ in 0..30 {
        drive(&mut scene, Vec3::ZERO);
    }
    assert!((scene.position(id) - before).length() < 1e-3);
}

#[test]
fn open_stairs_leave_room_for_the_flight_below() {
    for open in [true, false] {
        let mut scene = Scene::default();
        scene.ground();
        // Two storeys of 3 m, with one flight right above the other.
        let size = Vec3::new(2.0, 3.0, 5.4);
        for storey in 0..2 {
            scene.block(BlockShape::LinearStairs { steps: 18, open }, size, Vec3::Y * 3.0 * storey as f32);
        }
        scene.block(BlockShape::Box, Vec3::new(4.0, 0.3, 3.0), Vec3::new(0.0, 2.7, -6.9));
        let id = scene.character(Vec3::new(0.0, 0.05, 1.0));
        for _ in 0..400 {
            scene.walk(id, Vec3::Z * -3.0);
            if scene.position(id).z < -6.5 {
                break;
            }
        }
        let feet = scene.feet(id);
        assert_eq!(feet.z < -6.4 && (feet.y - 3.0).abs() < 0.03, open, "open {open} ended at {feet}");
    }
}

/// A bit of everything, and a script for it that depends on nothing but the tick.
struct Everything {
    scene: Scene,
    character: EntityId,
    platform: EntityId,
}

impl Everything {
    fn new() -> Self {
        Self::with_ramp(1.0)
    }

    /// The ramp has triangles, and at another scale than one they are shared.
    fn with_ramp(scale: f32) -> Self {
        let mut scene = Scene::default();
        scene.ground();
        scene.block(BlockShape::LinearStairs { steps: 10, open: false }, Vec3::new(2.0, 1.7, 2.8), Vec3::new(0.0, 0.0, -2.6));
        scene.block(BlockShape::Wedge, wedge(30.0, 4.0), Vec3::new(4.0, 0.0, -4.0));
        let mesh = ShapeData::Mesh {
            positions: [[-3.0, 0.0, -3.0], [3.0, 0.0, -3.0], [3.0, 0.8, 3.0], [-3.0, 0.8, 3.0]].into(),
            indices: [[0, 2, 1], [0, 3, 2]].into(),
        };
        let geometry = Some(scene.key(mesh));
        let ramp = scene.entity("ramp", Pose3D { scale: Vec3::splat(scale), ..at(Vec3::new(-6.0, 0.0, 0.0)) });
        scene.world.add(ramp, Collider3D { shape: ColliderShape3D::Mesh, geometry, ..Default::default() });
        for i in 0..12 {
            let place = Vec3::new(-6.0 + 0.3 * i as f32, 2.0 + 1.1 * i as f32, 0.2 * (i % 3) as f32);
            let shape = [ColliderShape3D::Box, ColliderShape3D::Sphere, ColliderShape3D::Capsule][i % 3];
            let collider = Collider3D { shape, radius: 0.4, height: 1.2, ..Default::default() };
            let body = RigidBody3D { restitution: 0.3, continuous: i == 4, ..Default::default() };
            scene.body(at(place), body, collider);
        }
        let platform = scene.platform(Vec3::new(3.0, 0.4, 3.0), Vec3::new(0.0, 0.3, 3.0));
        let sensor = scene.entity("sensor", at(Vec3::new(0.0, 1.0, 0.0)));
        scene.world.add(sensor, Collider3D { size: Vec3::splat(2.0), sensor: true, ..Default::default() });
        let character = scene.character(Vec3::new(0.0, 0.4, 3.0));
        let arm = scene.child(character, "arm", at(Vec3::new(0.0, 1.8, 3.0)));
        scene.world.add(arm, SpringArm3D::default());
        Self { scene, character, platform }
    }

    fn tick(&mut self, tick: u32) {
        let phase = tick % 240;
        let x = if phase < 120 { phase as f32 } else { 240.0 - phase as f32 } * 0.02;
        self.scene.move_to(self.platform, Vec3::new(x, 0.1, 3.0));
        let ways = [Vec3::ZERO, -Vec3::Z, Vec3::X, Vec3::Z, -Vec3::X, Vec3::new(-0.7, 0.0, -0.7)];
        self.scene.steer(self.character, ways[(tick / 100) as usize % ways.len()] * 3.0);
        if tick % 170 == 169 {
            self.scene.world.get_mut::<CharacterBody3D>(self.character).unwrap().velocity.y = 4.0;
            self.scene.physics.leave_floor(self.character);
        }
        self.scene.step();
    }
}

#[test]
fn restore_at_300_then_600_ticks_is_bit_identical() {
    restored_at_300(Everything::new());
}

/// Parry can't read a mesh that is shared, so a restore puts it back by itself. Nothing may wake up from that.
#[test]
fn a_restored_shared_mesh_changes_nothing() {
    restored_at_300(Everything::with_ramp(1.5));
}

fn restored_at_300(mut all: Everything) {
    (0..300).for_each(|tick| all.tick(tick));
    let mut saved = Vec::new();
    all.scene.physics.encode(&mut saved);
    println!("a snapshot has {} bytes", saved.len());
    let run = |all: &mut Everything| {
        let ticks = (300..900).map(|tick| {
            all.tick(tick);
            (all.scene.digest(), all.scene.position(all.character))
        });
        ticks.collect::<Vec<_>>()
    };
    let wanted = run(&mut all);
    assert_ne!(wanted[0].0, wanted[599].0);

    // Into physics that never saw the first 300 ticks.
    let mut fresh = Physics3D::new();
    fresh.decode(&saved, all.scene.physics.shapes()).expect("it decodes");
    let mut again = Vec::new();
    fresh.encode(&mut again);
    assert!(again == saved, "a restored state encodes to the same bytes");
    all.scene.physics = fresh;
    all.scene.physics.write_back(&mut all.scene.world);
    let platform = all.platform;
    all.scene.move_to(platform, Vec3::new(59.0 * 0.02, 0.1, 3.0));
    for (i, (wanted, found)) in wanted.iter().zip(run(&mut all)).enumerate() {
        assert_eq!(wanted.1, found.1, "tick {i}");
        assert!(wanted.0 == found.0, "the digests differ at tick {i} after the restore");
    }
}

#[test]
fn two_runs_have_equal_digests() {
    let mut runs = [Everything::new(), Everything::new()];
    for tick in 0..600 {
        let [a, b] = runs.each_mut().map(|run| {
            run.tick(tick);
            run.scene.digest()
        });
        assert!(a == b, "the digests differ at tick {tick}");
    }
}

#[test]
fn a_snapshot_has_no_triangles_and_names_what_is_missing() {
    let sizes = [2, 60].map(|n: u32| {
        let mut scene = Scene::default();
        let point = |i: u32| [(i % n) as f32, 0.0, (i / n) as f32];
        let quads = (0..n - 1).flat_map(|z| (0..n - 1).map(move |x| z * n + x));
        let mesh = ShapeData::Mesh {
            positions: (0..n * n).map(point).collect(),
            indices: quads.flat_map(|i| [[i, i + n, i + 1], [i + 1, i + n, i + n + 1]]).collect(),
        };
        let geometry = Some(scene.key(mesh));
        let id = scene.entity("mesh", Pose3D::default());
        scene.world.add(id, Collider3D { shape: ColliderShape3D::Mesh, geometry, ..Default::default() });
        scene.step();
        let mut bytes = Vec::new();
        scene.physics.encode(&mut bytes);

        let mut other = Scene::default();
        other.ground();
        other.step();
        let before = other.digest();
        let error = other.physics.decode(&bytes, &ShapeRegistry::default()).expect_err("the shape is missing");
        assert!(matches!(&error, SnapshotError::CodecDecode { message, .. } if message.contains("0101")), "{error:?}");
        for i in [0, 9, 17, 30, bytes.len() / 2, bytes.len() - 1] {
            let mut bad = bytes.clone();
            bad[i] ^= 0x10;
            let error = other.physics.decode(&bad, scene.physics.shapes()).expect_err("a byte is wrong");
            assert!(matches!(error, SnapshotError::CorruptData(_)), "{error:?}");
            assert!(other.physics.decode(&bytes[..i], scene.physics.shapes()).is_err());
        }
        let mut old = bytes.clone();
        old[7] -= 1;
        let error = other.physics.decode(&old, scene.physics.shapes()).expect_err("it has the number of the version before");
        assert!(matches!(&error, SnapshotError::CorruptData(why) if why.contains("different version")), "{error:?}");
        assert!(other.digest() == before, "a failed restore changes nothing");
        assert_eq!(other.physics.shapes().len(), 1);
        bytes.len()
    });
    assert_eq!(sizes[0], sizes[1]);
}

#[test]
fn a_step_is_climbed_up_to_its_limit() {
    for (height, climbs) in [(0.34, true), (0.4, false)] {
        for speed in [0.3, 2.0] {
            let mut scene = Scene::default();
            scene.ground();
            scene.block(BlockShape::Box, Vec3::new(2.0, height, 2.0), Vec3::new(0.0, 0.0, -1.4));
            let id = scene.character(Vec3::Y * 0.004);
            scene.walk(id, Vec3::ZERO);
            for _ in 0..(1.0 / speed / DT) as u32 {
                let state = scene.walk(id, -Vec3::Z * speed);
                assert!(state.on_floor, "{height} at {speed} m/s: {} {state:?}", scene.feet(id));
            }
            let feet = scene.feet(id);
            assert!((feet.y - if climbs { height } else { 0.0 }).abs() < 0.01, "{height} at {speed} m/s: {feet}");
        }
    }
}

#[test]
fn a_long_walk_between_walls_never_loses_the_floor() {
    let mut scene = Scene::default();
    scene.ground();
    for x in -2..=2 {
        for z in -2..=2 {
            // Walls, blocks too high to climb, steps and ramps, close enough to get stuck between.
            let place = Vec3::new(x as f32 * 1.7, 0.0, z as f32 * 1.7);
            let (shape, height) = match (x * 5 + z + 12) % 4 {
                0 => (BlockShape::Box, 3.0),
                1 => (BlockShape::Box, 0.4),
                2 => (BlockShape::Box, 0.2),
                // Not higher than it snaps down.
                _ => (BlockShape::Wedge, 0.24),
            };
            scene.block(shape, Vec3::new(1.0, height, 1.0), place);
        }
    }
    let id = scene.character(Vec3::new(0.85, 0.004, 0.85));
    scene.walk(id, Vec3::ZERO);
    let mut lost = 0;
    for tick in 0..6000 {
        // To another point every second, chosen by a simple sequence.
        let turn = (tick / 60) as f32 * 2.399;
        let target = Vec3::new(turn.cos(), 0.0, turn.sin()) * 3.5;
        let way = (target - scene.position(id)).with_y(0.0).normalize_or_zero();
        let before = scene.feet(id);
        let state = scene.walk(id, way * (0.5 + (tick / 60 % 5) as f32));
        lost += u32::from(!state.on_floor);
        let feet = scene.feet(id);
        assert!((-0.01..0.35).contains(&feet.y), "tick {tick}: {feet}");
        assert!((feet - before).with_y(0.0).length() < 4.6 * DT, "tick {tick}: it jumped from {before} to {feet}");
    }
    assert_eq!(lost, 0);
}

#[test]
fn curved_stairs_climb_and_descend() {
    let mut scene = Scene::default();
    scene.ground();
    // A quarter turn to the left around a pillar of one metre.
    let shape = BlockShape::CurvedStairs { steps: 12, angle: 90.0, inner_radius: 1.0, open: false };
    let spec = BlockSpec { shape, size: Vec3::new(2.0, 2.04, 1.0) };
    let id = scene.block(spec.shape.clone(), spec.size, Vec3::ZERO);
    // Where the treads are, from the shape itself.
    scene.step();
    let base = scene.position(id);
    let mut treads: Vec<(f32, Vec3)> = Vec::new();
    for x in -40..=40 {
        for z in -40..=40 {
            let from = base + Vec3::new(x as f32 * 0.1, 5.0, z as f32 * 0.1);
            let hit = scene.physics.raycast(from, -Vec3::Y, 10.0, Filter::default());
            if let Some(hit) = hit.filter(|hit| hit.entity == id) {
                treads.push(((hit.point.y / 0.17).round(), hit.point));
            }
        }
    }
    let middle = |step: usize| {
        let on: Vec<_> = treads.iter().filter(|t| t.0 == step as f32).map(|t| t.1).collect();
        assert!(!on.is_empty(), "there is no tread {step}");
        on.iter().sum::<Vec3>() / on.len() as f32
    };
    let mut way: Vec<Vec3> = (1..=12).map(middle).collect();
    let start = way[0] + (way[0] - way[1]).with_y(0.0).normalize() * 1.0;
    way.insert(0, start.with_y(0.0));
    let walker = scene.character(way[0] + Vec3::Y * 0.05);
    for _ in 0..20 {
        scene.walk(walker, Vec3::ZERO);
    }
    let back: Vec<Vec3> = way.iter().rev().copied().collect();
    for target in way.iter().chain(&back) {
        let mut ticks = 0;
        loop {
            let to = (*target - scene.feet(walker)).with_y(0.0);
            if to.length() < 0.06 {
                break;
            }
            let state = scene.walk(walker, to.normalize() * 2.5);
            assert!(state.on_floor, "it left the floor at {}", scene.feet(walker));
            ticks += 1;
            assert!(ticks < 200, "it is stuck at {} on the way to {target}", scene.feet(walker));
        }
        // The capsule may already rest on the next step.
        let above = scene.feet(walker).y - target.y;
        assert!((-0.03..0.2).contains(&above), "{above} above {target}");
    }
}

#[test]
fn ramps_keep_the_speed_along_the_ground() {
    let mut scene = Scene::default();
    scene.ground();
    let size = wedge(30.0, 8.0);
    scene.block(BlockShape::Wedge, size, Vec3::new(0.0, 0.0, -4.0));
    let id = scene.character(Vec3::new(0.0, 0.05, 1.0));
    for _ in 0..20 {
        scene.walk(id, Vec3::ZERO);
    }
    for (way, z) in [(-1.0, -6.0), (1.0, 1.0)] {
        while (scene.position(id).z - z) * way < 0.0 {
            let before = scene.position(id);
            assert!(scene.walk(id, Vec3::new(0.0, 0.0, way * 3.0)).on_floor, "at {}", scene.feet(id));
            let after = scene.position(id);
            if before.z < -1.0 && after.z < -1.0 {
                assert!(((after.z - before.z).abs() - 3.0 * DT).abs() < 2e-3, "{}", after - before);
            }
        }
    }
    // Across the slope it keeps its height.
    scene.move_to(id, Vec3::new(-1.0, size.y * 0.5 + 1.0, -4.0));
    for _ in 0..30 {
        scene.walk(id, Vec3::ZERO);
    }
    let from = scene.feet(id);
    for _ in 0..30 {
        assert!(scene.walk(id, Vec3::X * 3.0).on_floor);
    }
    let way = scene.feet(id) - from;
    assert!((way - Vec3::X * 1.5).length() < 0.02, "{way}");
}

#[test]
fn a_doorway_lets_through_what_fits() {
    // The capsule is 60 cm wide and keeps no distance beside its own skin.
    for (width, fits) in [(0.55, false), (0.64, true), (0.9, true)] {
        let mut scene = Scene::default();
        scene.ground();
        let shape = BlockShape::DoorwayWall { opening: Vec4::new(0.0, 0.0, width, 2.1) };
        scene.block(shape, Vec3::new(4.0, 3.0, 0.2), Vec3::ZERO);
        // Not quite in the middle, so that it has to slide in.
        let id = scene.character(Vec3::new(0.01, 0.05, 1.5));
        let mut wall = false;
        for _ in 0..90 {
            wall |= scene.walk(id, -Vec3::Z * 3.0).on_wall;
        }
        let z = scene.position(id).z;
        println!("a door of {width} m: it is at {z}");
        assert_eq!(z < -1.5, fits, "{width}");
        assert!(fits || wall && z > 0.0);
        assert!(scene.position(id).x.abs() < 0.05);
    }
    // Under a lintel lower than itself it can't go.
    let mut scene = Scene::default();
    scene.ground();
    let shape = BlockShape::DoorwayWall { opening: Vec4::new(0.0, 0.0, 1.5, 1.6) };
    scene.block(shape, Vec3::new(4.0, 3.0, 0.2), Vec3::ZERO);
    let id = scene.character(Vec3::new(0.0, 0.05, 1.5));
    for _ in 0..90 {
        assert!(scene.feet(id).y < 0.1);
        scene.walk(id, -Vec3::Z * 3.0);
    }
    assert!(scene.position(id).z > 0.0);
}

#[test]
fn a_platform_lifts_turns_and_pushes() {
    let mut scene = Scene::default();
    scene.ground();
    let platform = scene.platform(Vec3::new(4.0, 0.5, 4.0), Vec3::new(0.0, 0.5, 0.0));
    let id = scene.character(Vec3::new(1.0, 0.55, 0.0));
    for _ in 0..20 {
        scene.walk(id, Vec3::ZERO);
    }
    // Up and down.
    for way in [1.0, -1.0] {
        for _ in 0..60 {
            let to = scene.position(platform) + Vec3::Y * way * 2.0 * DT;
            scene.move_to(platform, to);
            assert!(scene.walk(id, Vec3::ZERO).on_floor);
            let gap = scene.feet(id).y - scene.position(platform).y - 0.25;
            assert!(gap.abs() < 0.03, "{gap} above the platform");
        }
    }
    // A quarter turn.
    for i in 1..=90 {
        let rotation = Quat::from_rotation_y((i as f32).to_radians());
        let position = scene.position(platform);
        set_world_pose(&mut scene.world, platform, Pose3D { position, rotation, scale: Vec3::ONE });
        assert!(scene.walk(id, Vec3::ZERO).on_floor);
    }
    let pose = world_pose(&scene.world, id).unwrap();
    assert!((pose.position.with_y(0.0) + Vec3::Z).length() < 0.02, "{}", pose.position);
    assert!((pose.rotation * Vec3::X + Vec3::Z).length() < 0.02, "it turns along");

    // A wall that comes along pushes it out of the way.
    let wall = scene.platform(Vec3::new(1.0, 3.0, 4.0), Vec3::new(-6.0, 3.0, 8.0));
    let id = scene.character(Vec3::new(-4.0, 0.05, 8.0));
    for _ in 0..60 {
        let to = scene.position(wall) + Vec3::X * 2.0 * DT;
        scene.move_to(wall, to);
        scene.walk(id, Vec3::ZERO);
    }
    let gap = scene.position(id).x - scene.position(wall).x - 0.5;
    assert!((RADIUS - 0.03..RADIUS + 0.05).contains(&gap), "{gap} from the wall");
}

#[test]
fn a_character_pushes_with_its_force_at_most() {
    let push = |mass: f32, force: f32| {
        let mut scene = Scene::default();
        scene.ground();
        // Above the ground, which would hold a heavy one with its friction.
        let body = RigidBody3D { mass: Some(mass), gravity_scale: 0.0, lock_rotation: true, ..Default::default() };
        let id = scene.body(at(Vec3::new(0.0, 0.6, -1.2)), body, Collider3D::default());
        let walker = scene.character(Vec3::Y * 0.05);
        scene.world.get_mut::<CharacterBody3D>(walker).unwrap().push_force = force;
        scene.steer(walker, Vec3::ZERO);
        for _ in 0..60 {
            scene.walk(walker, -Vec3::Z * 2.0);
        }
        -scene.world.get::<RigidBody3D>(id).unwrap().velocity.z
    };
    assert!(push(20.0, 0.0).abs() < 1e-6);
    let (light, heavy) = (push(5.0, 40.0), push(400.0, 40.0));
    println!("5 kg go {light} m/s and 400 kg {heavy} m/s");
    // Rapier hands over what is left of the way after the hit, so a light one goes about half as fast as
    // the character would.
    assert!(light > 0.9 && light < 2.1);
    // 40 N for one second on 400 kg are 0.1 m/s.
    assert!(heavy > 0.02 && heavy <= 0.1);
}

#[test]
fn a_body_weighs_what_its_size_and_material_make_it() {
    let mut scene = Scene::default();
    let mut add = |body: RigidBody3D, made_of: SurfaceType, size: Vec3| {
        let away = Vec3::X * 10.0 * scene.world.iter().count() as f32;
        scene.body(at(away), body, Collider3D { size, surface: made_of, ..Default::default() })
    };
    let (usual, small) = (RigidBody3D::default(), Vec3::splat(0.5));
    let unknown = add(usual.clone(), SurfaceType::Auto, Vec3::ONE);
    let hollow = add(RigidBody3D { hollow: 0.85, ..usual.clone() }, SurfaceType::Wood, Vec3::ONE);
    let stone = add(usual.clone(), SurfaceType::Stone, small);
    let own = add(RigidBody3D { mass: Some(3.0), hollow: 0.5, ..usual }, SurfaceType::Stone, small);
    scene.step();
    let weight = |scene: &Scene, id| scene.physics.weight(id).unwrap();
    for (id, expected) in [(unknown, 600.0), (hollow, 90.0), (stone, 312.5), (own, 3.0)] {
        assert!((weight(&scene, id) - expected).abs() < expected * 1e-3, "{} and not {expected}", weight(&scene, id));
    }
    // It goes back to its own weight, and grows with its size.
    scene.world.get_mut::<RigidBody3D>(own).unwrap().mass = None;
    scene.world.entity_mut(hollow).unwrap().transform3d_mut().unwrap().scale = Vec3::splat(2.0);
    scene.step();
    assert!((weight(&scene, own) - 156.25).abs() < 0.2 && (weight(&scene, hollow) - 720.0).abs() < 1.0);
}

/// With the force it usually has.
#[test]
fn a_character_gets_a_wooden_crate_going_and_sends_no_ball_flying() {
    let pushed = |body: RigidBody3D, collider: Collider3D, height: f32| {
        let mut scene = Scene::default();
        scene.ground();
        let id = scene.body(at(Vec3::new(0.0, height, -1.2)), body, collider);
        let walker = scene.character(Vec3::Y * 0.05);
        scene.steer(walker, Vec3::ZERO);
        let mut fastest = 0f32;
        for _ in 0..120 {
            scene.walk(walker, -Vec3::Z * 2.0);
            fastest = fastest.max(scene.world.get::<RigidBody3D>(id).unwrap().velocity.length());
        }
        (-scene.position(id).z - 1.2, fastest)
    };
    let wood = Collider3D { surface: SurfaceType::Wood, ..Default::default() };
    let (way, fastest) = pushed(RigidBody3D { hollow: 0.85, ..Default::default() }, wood, 0.5);
    println!("the crate goes {way} m, {fastest} m/s at most");
    assert!(way > 0.3 && fastest < 2.5);
    let ball = Collider3D { shape: ColliderShape3D::Sphere, radius: 0.2, ..Default::default() };
    let (way, fastest) = pushed(RigidBody3D { mass: Some(0.4), ..Default::default() }, ball, 0.2);
    println!("the ball goes {way} m, {fastest} m/s at most");
    assert!(way > 0.3 && fastest < 4.0);
}

#[test]
fn a_ceiling_stops_a_jump_and_a_crouch_fits_below() {
    let mut scene = Scene::default();
    scene.ground();
    scene.block(BlockShape::Box, Vec3::new(4.0, 0.5, 2.0), Vec3::new(0.0, 1.2, -3.0));
    scene.block(BlockShape::Box, Vec3::new(4.0, 0.5, 2.0), Vec3::new(0.0, 2.0, 3.0));
    let id = scene.character(Vec3::new(0.0, 0.05, 3.0));
    for _ in 0..20 {
        scene.walk(id, Vec3::ZERO);
    }
    scene.world.get_mut::<CharacterBody3D>(id).unwrap().velocity = Vec3::Y * 5.0;
    scene.physics.leave_floor(id);
    scene.step();
    let mut hit = false;
    for _ in 0..40 {
        let state = scene.walk(id, Vec3::ZERO);
        hit |= state.on_ceiling;
        assert!(scene.feet(id).y < 0.2);
    }
    assert!(hit && scene.state(id).on_floor);

    // It walks into the low block, crouches, and goes under.
    scene.move_to(id, Vec3::new(0.0, 0.92, 0.0));
    for _ in 0..60 {
        scene.walk(id, -Vec3::Z * 2.0);
    }
    assert!(scene.position(id).z > -1.75);
    let low = Collider3D { height: 1.0, offset: -Vec3::Y * 0.4, ..capsule() };
    *scene.world.get_mut::<Collider3D>(id).unwrap() = low;
    for _ in 0..60 {
        assert!(scene.walk(id, -Vec3::Z * 2.0).on_floor);
    }
    assert!(scene.position(id).z < -3.0);
}

#[test]
fn an_edge_is_left_and_a_wall_is_followed() {
    let mut scene = Scene::default();
    scene.ground();
    scene.block(BlockShape::Box, Vec3::new(2.0, 1.0, 2.0), Vec3::ZERO);
    let id = scene.character(Vec3::Y * 1.05);
    let mut air = 0;
    for _ in 0..90 {
        air += u32::from(!scene.walk(id, Vec3::X * 3.0).on_floor);
    }
    assert!((15..40).contains(&air), "{air} ticks in the air");
    assert!(scene.feet(id).y < 0.03);

    // Diagonally into a wall it keeps the speed along it.
    scene.block(BlockShape::Box, Vec3::new(20.0, 3.0, 1.0), Vec3::new(0.0, 0.0, -5.0));
    let id = scene.character(Vec3::new(4.0, 0.05, -4.0));
    for _ in 0..30 {
        scene.walk(id, Vec3::new(2.0, 0.0, -2.0));
    }
    let before = scene.position(id);
    let state = scene.walk(id, Vec3::new(2.0, 0.0, -2.0));
    assert!(state.on_wall && state.on_floor);
    let way = scene.position(id) - before;
    assert!((way.x - 2.0 * DT).abs() < 1e-3 && way.z.abs() < 1e-3, "{way}");
    assert!((scene.velocity(id) - Vec3::X * 2.0).length() < 1e-2, "{}", scene.velocity(id));
}

#[test]
fn a_spring_arm_shortens_at_once_and_returns_slowly() {
    let mut scene = Scene::default();
    scene.ground();
    let wall = scene.platform(Vec3::new(4.0, 4.0, 0.2), Vec3::new(20.0, 4.0, 2.1));
    let id = scene.character(Vec3::Y * 0.05);
    let arm = scene.child(id, "arm", at(Vec3::Y * 1.6));
    scene.world.add(arm, SpringArm3D { radius: 0.2, return_speed: 6.0, ..Default::default() });
    scene.step();
    // The capsule that carries it is no obstacle.
    assert_eq!(scene.physics.arm_length(arm), Some(4.0));
    scene.move_to(wall, Vec3::new(0.0, 2.0, 2.1));
    scene.step();
    scene.step();
    let length = scene.physics.arm_length(arm).unwrap();
    assert!((length - 1.8).abs() < 0.01, "{length}");
    scene.move_to(wall, Vec3::new(20.0, 2.0, 2.1));
    scene.step();
    for i in 1..10 {
        scene.step();
        let now = scene.physics.arm_length(arm).unwrap();
        assert!(now > length && now <= length + 6.0 * DT * (i + 1) as f32 + 1e-3);
    }
    assert_eq!(scene.physics.arm_length(id), None);
}

#[test]
fn a_running_camera_eases_in_before_crossing_the_edge_of_a_wall() {
    let mut scene = Scene::default();
    scene.ground();
    // The player is clear of the wall. The camera arm crosses its side.
    scene.platform(Vec3::new(5.0, 4.0, 0.2), Vec3::new(2.5, 2.0, 2.1));
    let id = scene.character(Vec3::new(-3.0, 0.05, 0.));
    let arm = scene.child(id, "arm", at(Vec3::new(-3.0, 1.6, 0.)));
    scene.world.add(arm, SpringArm3D { radius: 0.2, return_speed: 8.0, ..Default::default() });
    scene.step();
    let mut last = scene.physics.arm_length(arm).unwrap();
    assert_eq!(last, 4.0);
    let mut largest = 0.0_f32;
    for _ in 0..50 {
        scene.walk(id, Vec3::X * 6.);
        let now = scene.physics.arm_length(arm).unwrap();
        largest = largest.max(last - now);
        if scene.position(id).x >= 0. { assert!(now <= 1.81, "camera crossed wall"); }
        last = now;
    }
    assert!((last - 1.8).abs() < 0.01, "{last}");
    assert!(largest <= 0.25, "camera jumped {largest} m in one tick");
}

#[test]
fn queries_respect_layers_sensors_and_exclude() {
    let mut scene = Scene::default();
    let add = |scene: &mut Scene, x: f32, layer: u32, sensor: bool| {
        let id = scene.entity("box", at(Vec3::X * x));
        scene.world.add(id, Collider3D { layer, sensor, ..Default::default() });
        id
    };
    let sensor = add(&mut scene, 2.0, 1, true);
    let first = add(&mut scene, 4.0, 1, false);
    let second = add(&mut scene, 6.0, 2, false);
    let child = scene.child(first, "child", at(Vec3::X * 5.0));
    scene.world.add(child, Collider3D::default());
    // A collider can be found before the first step.
    scene.physics.sync(&scene.world);
    let cast = |filter| scene.physics.raycast(Vec3::ZERO, Vec3::X * 5.0, 100.0, filter);
    let all = Filter::default();
    let hit = cast(all).unwrap();
    assert_eq!((hit.entity, hit.normal), (first, -Vec3::X));
    assert!((hit.distance - 3.5).abs() < 1e-5 && (hit.point - Vec3::X * 3.5).length() < 1e-5);
    assert_eq!(cast(Filter { sensors: true, ..all }).unwrap().entity, sensor);
    assert_eq!(cast(Filter { mask: 2, ..all }).unwrap().entity, second);
    assert_eq!(cast(Filter { exclude: Some(first), ..all }).unwrap().entity, second);
    assert_eq!(cast(Filter { mask: 4, ..all }), None);
    assert_eq!(scene.physics.raycast(Vec3::ZERO, Vec3::X, 3.4, all), None);
    assert_eq!(scene.physics.raycast(Vec3::ZERO, Vec3::ZERO, 3.4, all), None);
    let hit = scene.physics.spherecast(Vec3::ZERO, Vec3::X, 100.0, 0.25, all).unwrap();
    assert!((hit.distance - 3.25).abs() < 1e-3 && (hit.normal + Vec3::X).length() < 1e-3);
    let hit = scene.physics.capsulecast(Vec3::new(4.0, 5.0, 0.0), -Vec3::Y, 100.0, 0.3, 1.8, all).unwrap();
    assert!((hit.distance - 3.6).abs() < 1e-3 && hit.entity == first);
    let mut found = vec![sensor];
    scene.physics.overlap(Vec3::X * 4.6, 3.0, all, &mut found);
    assert_eq!(found, [sensor, first, second, child]);

    // Switched off, moved and removed ones.
    scene.world.get_mut::<Collider3D>(first).unwrap().enabled = false;
    scene.world.destroy(child);
    scene.move_to(second, Vec3::X * 9.0);
    scene.physics.sync(&scene.world);
    let hit = scene.physics.raycast(Vec3::ZERO, Vec3::X, 100.0, all).unwrap();
    assert_eq!((hit.entity, hit.distance), (second, 8.5));
}

/// What walks looks for its way on them, so each has to be there once, turned outwards and in the same order.
#[test]
fn the_ground_is_given_as_triangles() {
    let mut scene = Scene::default();
    let ground = scene.ground();
    let mut still = Vec::new();
    for (n, shape) in
        [ColliderShape3D::Box, ColliderShape3D::Sphere, ColliderShape3D::Capsule, ColliderShape3D::Cylinder].into_iter().enumerate()
    {
        let turned = Pose3D { rotation: Quat::from_rotation_z(0.3), ..at(Vec3::new(n as f32 * 4.0, 3.0, 0.0)) };
        let id = scene.entity("still", turned);
        scene.world.add(id, Collider3D { shape, ..Default::default() });
        still.push(id);
    }
    // Two triangles far from each other in one mesh.
    let positions = [[0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [20.0, 0.0, 0.0], [20.0, 0.0, 1.0], [21.0, 0.0, 0.0]];
    let geometry = scene.key(ShapeData::Mesh { positions: positions.into(), indices: [[0, 1, 2], [3, 4, 5]].into() });
    let mesh = scene.entity("mesh", at(Vec3::new(-20.0, 2.0, 0.0)));
    scene.world.add(mesh, BlockCollider3D { geometry, layer: 1 });
    scene.crate_at(Vec3::new(0.0, 6.0, 0.0), 1.0);
    scene.character(Vec3::new(4.0, 6.0, 0.0));
    let sensor = scene.entity("sensor", at(Vec3::new(0.0, 6.0, 4.0)));
    scene.world.add(sensor, Collider3D { sensor: true, ..Default::default() });
    let other = scene.entity("another layer", at(Vec3::new(0.0, 6.0, 8.0)));
    scene.world.add(other, Collider3D { layer: 2, ..Default::default() });
    scene.physics.sync(&scene.world);

    let all = |physics: &Physics3D, low: Vec3, high: Vec3| {
        let mut found: Vec<(EntityId, [Vec3; 3])> = Vec::new();
        physics.ground_triangles(low, high, GroundWanted { mask: 1, ..Default::default() }, |entity, corners| found.push((entity, corners)));
        found
    };
    let everything = all(&scene.physics, Vec3::splat(-50.0), Vec3::splat(50.0));
    let mut whose: Vec<_> = everything.iter().map(|(entity, _)| *entity).collect();
    whose.dedup();
    let mut expected = [&[ground, mesh], &still[..]].concat();
    expected.sort_unstable();
    assert_eq!(whose, expected);
    for id in still {
        let middle = scene.position(id);
        let (mut volume, mut count) = (0.0, 0);
        for (_, [a, b, c]) in everything.iter().filter(|(entity, _)| *entity == id) {
            let outwards = (*b - *a).cross(*c - *a).dot((*a + *b + *c) / 3.0 - middle);
            assert!(outwards > 0.0, "{id:?} has a triangle turned inwards");
            volume += (*a - middle).dot((*b - middle).cross(*c - middle)) / 6.0;
            count += 1;
        }
        assert!(volume > 0.3 && count >= 12, "{id:?} has a volume of {volume} in {count} triangles");
    }

    // Only what is near, and of the mesh only one of its triangles.
    let near = all(&scene.physics, Vec3::new(-20.5, 1.5, -0.5), Vec3::new(-18.5, 2.5, 1.5));
    assert_eq!(near.len(), 1);
    assert_eq!(near[0].0, mesh);
    assert!(near[0].1.iter().all(|corner| (corner.y - 2.0).abs() < 1e-5 && corner.x < -18.5));

    // The same in a world that was put back.
    let mut bytes = Vec::new();
    scene.physics.encode(&mut bytes);
    for _ in 0..10 {
        scene.step();
    }
    assert_eq!(all(&scene.physics, Vec3::splat(-50.0), Vec3::splat(50.0)), everything);
    let mut fresh = Physics3D::new();
    fresh.decode(&bytes, scene.physics.shapes()).expect("it decodes");
    assert_eq!(all(&fresh, Vec3::splat(-50.0), Vec3::splat(50.0)), everything);
}

#[test]
fn a_solid_can_be_had_with_layers_inside() {
    let mut scene = Scene::default();
    let tall = scene.entity("tall", at(Vec3::Y * 2.0));
    scene.world.add(tall, Collider3D { size: Vec3::new(2.0, 4.0, 3.0), ..Default::default() });
    scene.physics.sync(&scene.world);
    let mut levels: BTreeMap<i32, f32> = BTreeMap::new();
    let wanted = GroundWanted { spacing: 1.0, ..Default::default() };
    scene.physics.ground_triangles(Vec3::splat(-9.0), Vec3::splat(9.0), wanted, |_, [a, b, c]| {
        let up = (b - a).cross(c - a) * 0.5;
        if a.y == b.y && b.y == c.y {
            *levels.entry((a.y * 100.0).round() as i32).or_default() += up.y;
        }
    });
    let levels: Vec<_> = levels.into_iter().map(|(level, up)| (level, (up * 100.0).round() as i32)).collect();
    assert_eq!(levels, [(0, -600), (100, -600), (200, -600), (300, -600), (400, 600)]);
}

#[test]
fn ground_that_changed_after_the_last_tick_is_known_after_going_back() {
    let mut scene = Scene::default();
    scene.ground();
    let wall = scene.entity("wall", at(Vec3::new(3.0, 1.0, 0.0)));
    scene.world.add(wall, Collider3D::default());
    scene.step();
    let mut seen = Some(scene.physics.walk_seen());
    let before = seen;
    let count = |boxes: Option<Vec<(Vec3, Vec3)>>| boxes.map(|boxes| boxes.len());
    assert_eq!(count(scene.physics.walk_changes(&mut seen)), Some(0));

    // It goes between two ticks, and there the snapshot is taken.
    scene.world.destroy(wall);
    scene.physics.sync(&scene.world);
    assert_eq!(count(scene.physics.walk_changes(&mut seen)), Some(1));
    assert_eq!(count(scene.physics.walk_changes(&mut seen)), Some(0));
    let mut bytes = Vec::new();
    scene.physics.encode(&mut bytes);
    let mut again = Physics3D::new();
    again.decode(&bytes, scene.physics.shapes()).expect("it decodes");
    assert_eq!(count(again.walk_changes(&mut before.clone())), None, "it is another world");
    let mut seen = None;
    let changed = count(again.walk_changes(&mut seen));
    // `Scene::step` has no tick of a world, so everything since the beginning is still to be told.
    assert_eq!(changed, Some(3));
    assert_eq!(count(again.walk_changes(&mut seen)), Some(0));
}

#[test]
fn a_body_at_rest_is_in_the_way_until_somebody_moves_it() {
    let mut scene = Scene::default();
    let ground = scene.ground();
    let body = scene.crate_at(Vec3::new(0.0, 0.5, 0.0), 1.0);
    let platform = scene.entity("platform", at(Vec3::new(5.0, 1.0, 0.0)));
    scene.world.add(platform, Collider3D::default());
    scene.world.add(platform, RigidBody3D { kind: BodyKind3D::Kinematic, ..Default::default() });
    let whose = |physics: &Physics3D, lying: bool| {
        let mut whose = Vec::new();
        let wanted = GroundWanted { lying, ..Default::default() };
        physics.ground_triangles(Vec3::splat(-9.0), Vec3::splat(9.0), wanted, |entity, _| whose.push(entity));
        whose.dedup();
        whose
    };
    let mut seen = None;
    for _ in 0..600 {
        scene.step();
    }
    assert!(!scene.physics.walk_changes(&mut seen).expect("all of it is known").is_empty());
    assert_eq!(whose(&scene.physics, false), [ground]);
    assert_eq!(whose(&scene.physics, true), [ground, body, platform]);
    scene.step();
    assert_eq!(scene.physics.walk_changes(&mut seen), Some(Vec::new()), "nothing happens");

    // The platform goes up, and somebody kicks the crate.
    scene.world.entity_mut(platform).unwrap().transform3d_mut().unwrap().position.y = 1.2;
    scene.physics.push(body, Vec3::X * 20.0, None);
    scene.step();
    assert_eq!(scene.physics.walk_changes(&mut seen).map(|boxes| boxes.len()), Some(2));
    assert_eq!(whose(&scene.physics, true), [ground]);
    for _ in 0..40 {
        scene.step();
    }
    assert!(whose(&scene.physics, true).contains(&platform));
}

#[test]
fn contacts_begin_and_end_once() {
    let mut scene = Scene::default();
    let ground = scene.ground();
    let sensor = scene.entity("sensor", at(Vec3::new(0.0, 1.0, -3.0)));
    scene.world.add(sensor, Collider3D { size: Vec3::splat(1.0), sensor: true, ..Default::default() });
    let body = scene.crate_at(Vec3::new(5.0, 1.0, 0.0), 1.0);
    let walker = scene.character(Vec3::Y * 0.05);
    let mut log = Vec::new();
    for _ in 0..180 {
        scene.walk(walker, -Vec3::Z * 3.0);
        log.extend_from_slice(scene.physics.contacts());
    }
    let of = |log: &[Contact3D], a: EntityId, b: EntityId| {
        log.iter().filter(|c| (c.a, c.b) == (a.min(b), a.max(b))).copied().collect::<Vec<_>>()
    };
    let touch = of(&log, ground, body);
    assert_eq!(touch.len(), 1, "{touch:?}");
    assert!(touch[0].phase == ContactPhase3D::Began && !touch[0].sensor);
    assert!((touch[0].normal - Vec3::Y).length() < 1e-3 && touch[0].point.y.abs() < 0.05, "{touch:?}");
    let walk = of(&log, ground, walker);
    assert_eq!(walk.len(), 1, "{walk:?}");
    assert!((walk[0].normal - Vec3::Y).length() < 1e-3);
    let pass = of(&log, sensor, walker);
    assert_eq!(pass.iter().map(|c| c.phase).collect::<Vec<_>>(), [ContactPhase3D::Began, ContactPhase3D::Ended]);
    assert!(pass.iter().all(|c| c.sensor));

    // What is destroyed ends its contacts.
    scene.world.destroy(body);
    scene.step();
    let end = of(scene.physics.contacts(), ground, body);
    assert!(end.len() == 1 && end[0].phase == ContactPhase3D::Ended, "{end:?}");

    // So does a character that falls limp, loses its collider or is gone, and each of them says so in the next step.
    let phases = |scene: &Scene, id| of(scene.physics.contacts(), ground, id).iter().map(|c| c.phase).collect::<Vec<_>>();
    let settle = |scene: &mut Scene| {
        for _ in 0..30 {
            scene.walk(walker, Vec3::ZERO);
        }
    };
    settle(&mut scene);
    let figure = scene.child(walker, "figure", at(Vec3::ZERO));
    let feet = scene.feet(walker);
    scene.physics.set_ragdoll(figure, &pole(Some(walker), feet));
    scene.walk(walker, Vec3::ZERO);
    assert_eq!(phases(&scene, walker), [ContactPhase3D::Ended]);
    scene.physics.remove_ragdoll(figure);
    settle(&mut scene);
    let collider = scene.world.get_mut::<Collider3D>(walker).unwrap();
    collider.enabled = false;
    scene.walk(walker, Vec3::ZERO);
    assert_eq!(phases(&scene, walker), [ContactPhase3D::Ended]);
    assert!(!scene.state(walker).on_floor);
    scene.world.get_mut::<Collider3D>(walker).unwrap().enabled = true;
    scene.move_to(walker, Vec3::Y * (HEIGHT * 0.5 + 0.05));
    settle(&mut scene);
    assert!(scene.state(walker).on_floor);
    scene.world.destroy(walker);
    // Asked for between two steps, as an editor does it.
    scene.physics.sync(&scene.world);
    scene.step();
    assert_eq!(phases(&scene, walker), [ContactPhase3D::Ended]);
}

/// A thousandth of a radian and a millimetre in each tick, far from the middle of the world.
#[test]
fn what_a_script_turns_and_moves_slowly_gets_there() {
    let mut scene = Scene::default();
    let still = RigidBody3D { gravity_scale: 0.0, ..Default::default() };
    let body = scene.body(at(Vec3::X * 900.0), still.clone(), Collider3D::default());
    let cart = scene.entity("cart", Pose3D { scale: Vec3::splat(0.7), ..at(Vec3::X * 20.0) });
    let child = scene.child(cart, "child", at(Vec3::Y * 3.0));
    scene.world.add(child, still);
    scene.world.add(child, Collider3D::default());
    let ground = scene.ground();
    let walker = scene.character(Vec3::ZERO);
    for _ in 0..200 {
        for id in [body, child, walker] {
            let pose = scene.world.entity_mut(id).unwrap().transform3d_mut().unwrap();
            pose.rotation = (Quat::from_rotation_y(0.001) * pose.rotation).normalize();
        }
        scene.world.entity_mut(body).unwrap().transform3d_mut().unwrap().position.x += 0.001;
        scene.step();
    }
    for id in [body, child, walker] {
        let turned = world_pose(&scene.world, id).unwrap().rotation.to_scaled_axis().y;
        assert!((turned - 0.2).abs() < 0.002, "it has turned by {turned}");
    }
    assert!((scene.position(body).x - 900.2).abs() < 0.02, "{}", scene.position(body));
    assert!(scene.state(walker).on_floor && scene.world.contains(ground));
}

/// What it notices others with has layers of its own, and may come first in the list.
#[test]
fn a_character_walks_in_its_solid_collider_and_not_in_a_sensor_before_it() {
    let mut scene = Scene::default();
    scene.ground();
    let id = scene.entity("character", at(Vec3::Y * HEIGHT * 0.5));
    scene.world.add(id, CharacterBody3D::default());
    let reach = Collider3D { shape: ColliderShape3D::Sphere, radius: 2.0, sensor: true, layer: 4, mask: 4, ..Default::default() };
    scene.world.add(id, reach);
    scene.world.add(id, capsule());
    for _ in 0..60 {
        scene.walk(id, Vec3::X * 3.0);
    }
    assert!(scene.state(id).on_floor && scene.feet(id).y.abs() < 0.02, "it is at {}", scene.feet(id));
    // Both are where it is, for whoever asks before the next step.
    let state = scene.physics.state();
    for collider in &state.records[&id].colliders {
        let at = convert::vec3(state.sim.colliders[collider.handle.unwrap()].translation());
        assert!(at.abs_diff_eq(scene.position(id), 1e-4), "{at}");
    }
}

/// As a script does it that lets somebody vanish.
#[test]
fn a_character_may_shrink_to_nothing_and_grow_again() {
    let mut scene = Scene::default();
    scene.ground();
    let id = scene.character(Vec3::ZERO);
    let sizes = [1.0, 0.5, 0.01, 0.004, 0.002, 1e-4, 1e-9, 0.0, 1e-9, 1e-4, 0.002, 0.004, 0.01, 0.5, 1.0];
    for size in sizes {
        let place = Pose3D { scale: Vec3::splat(size), ..at(scene.position(id)) };
        scene.world.set_spatial(id, Spatial::D3(place));
        scene.walk(id, Vec3::X);
        assert!(scene.position(id).is_finite(), "{size}");
    }
}

#[test]
fn something_that_grows_leaves_no_shapes_behind() {
    let mut scene = Scene::default();
    scene.ground();
    let block = scene.block(BlockShape::Box, Vec3::ONE, Vec3::X * 3.0);
    let built = |scene: &Scene| scene.physics.state().built.len();
    scene.step();
    let before = built(&scene);
    for _ in 0..50 {
        scene.world.entity_mut(block).unwrap().transform3d_mut().unwrap().scale *= 1.01;
        scene.step();
    }
    assert_eq!(built(&scene), before);
}

#[test]
fn bodies_fall_rest_and_take_pushes() {
    let mut scene = Scene::default();
    scene.ground();
    let body = scene.crate_at(Vec3::Y * 2.0, 4.0);
    // An impulse before the first step finds the mass.
    scene.physics.sync(&scene.world);
    scene.physics.push(body, Vec3::X * 8.0, None);
    scene.step();
    let velocity = scene.world.get::<RigidBody3D>(body).unwrap().velocity;
    assert!((velocity.x - 2.0).abs() < 1e-3, "{velocity}");
    for _ in 0..240 {
        scene.step();
    }
    assert!((scene.position(body).y - 0.5).abs() < 0.01, "{}", scene.position(body));
    // One without a collider, and one that a script stops.
    let bare = scene.entity("bare", at(Vec3::Y * 50.0));
    scene.world.add(bare, RigidBody3D::default());
    for _ in 0..60 {
        scene.step();
    }
    assert!((scene.position(bare).y - 45.0).abs() < 0.2, "{}", scene.position(bare));
    scene.world.get_mut::<RigidBody3D>(bare).unwrap().velocity = Vec3::ZERO;
    let before = scene.position(bare).y;
    scene.step();
    assert!(before - scene.position(bare).y < 0.01);
    // A shape that comes late.
    let key = ShapeKey([9; 32]);
    let late = scene.entity("late", at(Vec3::Y * 80.0));
    scene.world.add(late, Collider3D { shape: ColliderShape3D::Convex, geometry: Some(key), ..Default::default() });
    let ray = |scene: &Scene| scene.physics.raycast(Vec3::Y * 90.0, -Vec3::Y, 15.0, Filter::default());
    scene.step();
    assert_eq!(ray(&scene), None);
    let cube = ShapePiece::Box { center: Vec3::ZERO, rotation: Quat::IDENTITY, half_extent: Vec3::ONE };
    scene.physics.shapes_mut().insert(key, ShapeData::Pieces(vec![cube]));
    scene.step();
    assert_eq!(ray(&scene).map(|hit| hit.entity), Some(late));
}

#[test]
fn ice_is_slippery_whichever_of_the_two_it_is() {
    // How fast a crate that set off with 4 m/s still is after a second.
    let after = |crate_has: f32, floor_has: Option<f32>, later: Option<f32>| {
        let mut scene = Scene::default();
        let floor = scene.entity("floor", at(Vec3::Y * -0.5));
        scene.world.add(floor, Collider3D { size: Vec3::new(60.0, 1.0, 60.0), ..Default::default() });
        if let Some(friction) = floor_has {
            scene.world.add(floor, RigidBody3D { kind: BodyKind3D::Kinematic, friction: Some(friction), ..Default::default() });
        }
        let body = RigidBody3D { velocity: Vec3::X * 4.0, friction: Some(crate_has), lock_rotation: true, ..Default::default() };
        let sent = scene.body(at(Vec3::Y * 0.5), body, Collider3D::default());
        scene.step();
        if let Some(friction) = later {
            scene.world.get_mut::<RigidBody3D>(floor).unwrap().friction = Some(friction);
        }
        for _ in 0..60 {
            scene.step();
        }
        scene.world.get::<RigidBody3D>(sent).unwrap().velocity.x
    };
    assert!(after(0.5, None, None).abs() < 0.1);
    assert!(after(0.5, Some(0.5), None).abs() < 0.1);
    assert!(after(0.0, None, None) > 3.9, "a crate of ice");
    assert!(after(0.5, Some(0.0), None) > 3.9, "a floor of ice");
    assert!(after(0.5, Some(0.5), Some(0.0)) > 3.5, "a floor that freezes");
    assert!(after(0.5, Some(0.0), Some(0.5)).abs() < 0.1, "a floor that thaws");
}

#[test]
fn a_body_that_sleeps_stays_when_the_body_it_hangs_on_sets_off() {
    let mut scene = Scene::default();
    scene.ground();
    let parent = scene.crate_at(Vec3::Y * 0.5, 1.0);
    let child = scene.child(parent, "child", at(Vec3::new(4.0, 0.5, 0.0)));
    scene.world.add(child, RigidBody3D::default());
    scene.world.add(child, Collider3D::default());
    let sleeps = |scene: &Scene, id| {
        let state = scene.physics.state();
        state.sim.bodies[state.records[&id].body.unwrap()].is_sleeping()
    };
    for _ in 0..600 {
        scene.step();
    }
    assert!(sleeps(&scene, parent) && sleeps(&scene, child));
    let pose = |scene: &Scene, id| world_pose(&scene.world, id).unwrap().position;
    let (from, before) = (pose(&scene, parent), pose(&scene, child));
    scene.physics.push(parent, Vec3::Y * 6.0, None);
    for tick in 0..30 {
        scene.step();
        assert!(pose(&scene, child).distance(before) < 1e-3, "it goes along in tick {tick}");
        assert!(sleeps(&scene, child), "it wakes in tick {tick}");
    }
    assert!(pose(&scene, parent).y > from.y + 0.5);
}

#[test]
fn a_body_below_a_moving_parent_keeps_its_collider_and_falls_asleep() {
    let mut scene = Scene::default();
    scene.ground();
    let turn = |angle: f32| Quat::from_euler(glam::EulerRot::YXZ, angle, 0.3, 0.2);
    let cart =
        |angle: f32| Pose3D { position: Vec3::new(angle, 2.0, 1.0), rotation: turn(angle), scale: Vec3::splat(0.7) };
    let parent = scene.entity("cart", cart(0.0));
    let size = Vec3::new(0.9, 1.1, 1.3);
    let start = Pose3D { position: Vec3::Y * 2.0, rotation: Quat::IDENTITY, scale: size };
    let body = scene.child(parent, "crate", start);
    scene.world.add(body, RigidBody3D::default());
    scene.world.add(body, Collider3D::default());
    scene.step();
    let shape = |scene: &Scene| {
        let handle = scene.physics.state().records[&body].colliders[0].handle.unwrap();
        scene.physics.state().sim.colliders[handle].shared_shape().clone()
    };
    let first = shape(&scene);
    for i in 1..600 {
        // Whatever carries it in the hierarchy, physics alone says where a dynamic body is.
        let pose = world_pose(&scene.world, body).unwrap();
        set_world_pose(&mut scene.world, parent, cart(i as f32 * 0.01));
        set_world_pose(&mut scene.world, body, pose);
        scene.step();
        assert!(std::sync::Arc::ptr_eq(&first.0, &shape(&scene).0), "step {i} made the collider again");
    }
    let end = world_pose(&scene.world, body).unwrap();
    assert!(end.position.abs_diff_eq(Vec3::Y * size.y * 0.5, 0.01), "{end:?}");
    assert!(end.scale.abs_diff_eq(size, 1e-4), "{end:?}");
    let handle = scene.physics.state().records[&body].body.unwrap();
    assert!(scene.physics.state().sim.bodies[handle].is_sleeping());

    // A real change of scale still counts.
    set_world_pose(&mut scene.world, body, Pose3D { scale: size * 2.0, ..end });
    scene.step();
    assert!(!std::sync::Arc::ptr_eq(&first.0, &shape(&scene).0));
}

#[test]
fn a_component_gives_its_entity_a_3d_pose() {
    fn placed(add: impl Fn(&mut World, EntityId)) -> bool {
        let mut world = World::new();
        let id = world.spawn("thing");
        add(&mut world, id);
        world.initialize_all();
        world.entity(id).unwrap().transform3d() == Some(&Pose3D::default())
    }
    assert!(placed(|w, id| assert!(w.add(id, RigidBody3D::default()).is_some())));
    assert!(placed(|w, id| assert!(w.add(id, CharacterBody3D::default()).is_some())));
    assert!(placed(|w, id| assert!(w.add(id, Collider3D::default()).is_some())));
    assert!(placed(|w, id| assert!(w.add(id, SpringArm3D::default()).is_some())));
    assert!(placed(|w, id| assert!(w.add(id, BlockCollider3D { geometry: ShapeKey::default(), layer: 1 }).is_some())));
    // One it has already stays.
    let mut scene = Scene::default();
    let id = scene.entity("thing", at(Vec3::X));
    scene.world.add(id, Collider3D::default());
    scene.world.initialize_all();
    assert_eq!(scene.position(id), Vec3::X);
}

#[test]
fn the_world_steps_physics_by_itself() {
    let mut scene = Scene::default();
    let id = scene.crate_at(Vec3::Y * 10.0, 1.0);
    let floor = scene.entity("floor", at(Vec3::ZERO));
    let collider = scene.world.add(floor, Collider3D::default()).unwrap();
    for _ in 0..30 {
        scene.world.fixed_update(DT);
    }
    // One step a tick, however many components ask for it.
    let fallen = 10.0 - scene.position(id).y;
    let expected = 0.5 * 9.81 * 0.5 * 0.5;
    assert!((fallen / expected - 1.0).abs() < 0.02, "{fallen} instead of {expected}");
    let hits = |scene: &Scene| {
        let physics = scene.world.resources.get::<Physics3D>().unwrap();
        physics.raycast(Vec3::Y * 3.0, -Vec3::Y, 10.0, Filter::default()).map(|hit| hit.entity)
    };
    assert_eq!(hits(&scene), Some(floor));

    // Gone at once, even as the last component there is.
    scene.world.destroy(id);
    scene.world.set_enabled(collider, false);
    assert_eq!(hits(&scene), None);
    scene.world.set_enabled(collider, true);
    scene.world.fixed_update(DT);
    assert_eq!(hits(&scene), Some(floor));
    scene.world.remove(collider);
    assert_eq!(hits(&scene), None);
}

#[test]
fn a_body_below_an_unevenly_scaled_parent_is_reported_by_name() {
    let mut scene = Scene::default();
    let cart = scene.entity("Cart", Pose3D { scale: Vec3::new(1.0, 3.0, 1.0), ..Default::default() });
    let shelf = scene.child(cart, "Shelf", at(Vec3::Y * 20.0));
    scene.world.entity_mut(shelf).unwrap().transform3d_mut().unwrap().scale = Vec3::ONE;
    let id = scene.child(shelf, "Crate", at(Vec3::Y * 20.0));
    scene.world.add(id, RigidBody3D { angular_velocity: Vec3::Z, ..Default::default() });
    scene.world.add(id, Collider3D::default());
    let fine = scene.child(cart, "Wall", at(Vec3::X * 5.0));
    scene.world.add(fine, Collider3D::default());
    let free = scene.crate_at(Vec3::X * 9.0, 1.0);
    scene.world.add(free, Collider3D::default());
    for _ in 0..60 {
        scene.step();
    }
    let problems = scene.physics.take_problems();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].entity, id);
    let message = &problems[0].message;
    assert!(message.contains("body 'Crate'") && message.contains("child of 'Cart'"), "{message}");

    // What the message is about: it should have fallen by five metres.
    assert!(scene.position(id).y > 19.9);

    // An even parent is no problem, and a new uneven one is a new problem.
    set_world_pose(&mut scene.world, cart, Pose3D::default());
    scene.step();
    assert_eq!(scene.physics.problems(), []);
    set_world_pose(&mut scene.world, cart, Pose3D { scale: Vec3::new(2.0, 1.0, 1.0), ..Default::default() });
    scene.step();
    assert_eq!(scene.physics.problems().len(), 1);
}

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static RAPIER: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Adds what rapier allocates in `run` to [`RAPIER`].
#[cfg(not(target_arch = "wasm32"))]
pub fn counted<T>(run: impl FnOnce() -> T) -> T {
    let mut out = None;
    let count = allocation_counter::measure(|| out = Some(run())).count_total;
    RAPIER.set(RAPIER.get() + count);
    out.expect("it ran")
}

/// What a step of the physics costs for each of 32 characters that stand, walk on flat ground, or walk against walls and
/// over steps. `cargo test --release -p horizon-physics3d -- --ignored --nocapture what_a_character_costs`.
#[test]
#[ignore = "a measurement"]
fn what_a_character_costs() {
    const WALKERS: usize = 32;
    for (name, speed, pieces) in [("stands", 0.0, 0), ("on flat ground", 3.0, 0), ("walls and steps", 3.0, 200)] {
        let mut scene = Scene::default();
        scene.ground();
        for i in 0..pieces {
            let size = if i % 2 == 0 { Vec3::new(1.0, 0.17, 1.0) } else { Vec3::new(0.2, 2.5, 1.5) };
            scene.block(
                BlockShape::Box,
                size,
                Vec3::new((i % 20) as f32 * 2.0 - 20.0, 0.0, (i / 20) as f32 * 2.5 - 10.0),
            );
        }
        let place = |i: usize| Vec3::new((i % 8) as f32 * 4.0 - 14.2, 0.2, (i / 8) as f32 * 4.0 - 6.2);
        let walkers: Vec<_> = (0..WALKERS).map(|i| scene.character(place(i))).collect();
        let (mut times, mut alone) = (Vec::new(), Vec::new());
        for tick in 0..1200 {
            let turn = tick as f32 * DT * 2.0;
            for id in &walkers {
                scene.steer(*id, Vec3::new(turn.cos(), 0.0, turn.sin()) * speed);
            }
            scene.physics.sync(&scene.world);
            let started = std::time::Instant::now();
            scene.physics.step(DT, GRAVITY);
            times.push(started.elapsed().as_secs_f64() * 1e6 / WALKERS as f64);
            // Once more by themselves, without the rest of the step.
            let started = std::time::Instant::now();
            for id in &walkers {
                scene.physics.state_mut().step_character(*id, DT);
            }
            alone.push(started.elapsed().as_secs_f64() * 1e6 / WALKERS as f64);
            scene.physics.write_back(&mut scene.world);
        }
        let [all, alone] = [times, alone].map(|mut times| {
            times.drain(..60);
            times.sort_by(f64::total_cmp);
            [times[times.len() / 2], times[times.len() * 99 / 100]]
        });
        println!(
            "{name:16}: {:5.2} us of the step, {:5.2} us by itself (worst in a hundred {:5.2})",
            all[0], alone[0], alone[1]
        );
    }
}

/// Characters as games have them, each with a mannequin of seven blocks and a camera on an arm, on a course with a step,
/// a wall, stairs, a ramp, a moving platform and a crate. All of them get the same input at the same time.
struct Crowd {
    scene: Scene,
    walkers: Vec<EntityId>,
    platform: EntityId,
    barrel: EntityId,
}

impl Crowd {
    fn new(count: usize, apart: f32, mannequins: bool) -> Self {
        let mut scene = Scene::default();
        scene.block(BlockShape::Box, Vec3::new(160.0, 1.0, 160.0), -Vec3::Y);
        scene.block(BlockShape::Box, Vec3::new(6.0, 0.3, 6.0), Vec3::new(0.0, 0.0, -5.0));
        scene.block(BlockShape::Box, Vec3::new(6.0, 4.0, 1.0), Vec3::new(0.0, 0.0, -6.5));
        scene.block(BlockShape::LinearStairs { steps: 10, open: false }, Vec3::new(4.0, 1.7, 2.8), Vec3::new(-6.0, 0.0, -2.6));
        scene.block(BlockShape::Wedge, wedge(30.0, 4.0), Vec3::new(7.0, 0.0, -4.0));
        let platform = scene.platform(Vec3::new(3.0, 0.2, 3.0), Vec3::new(3.0, 0.1, 3.0));
        let barrel = scene.crate_at(Vec3::new(1.0, 0.5, 0.0), 10.0);
        let parts = [
            (BlockShape::Capsule { sides: 24 }, Vec3::new(0.44, 0.7, 0.28), Vec3::new(0.0, 1.1, 0.0)),
            (BlockShape::Sphere { sides: 24 }, Vec3::new(0.26, 0.3, 0.26), Vec3::new(0.0, 1.62, 0.0)),
            (BlockShape::Box, Vec3::new(0.2, 0.07, 0.08), Vec3::new(0.0, 1.64, -0.11)),
            (BlockShape::Capsule { sides: 24 }, Vec3::new(0.13, 0.66, 0.13), Vec3::new(-0.3, 1.12, 0.0)),
            (BlockShape::Capsule { sides: 24 }, Vec3::new(0.13, 0.66, 0.13), Vec3::new(0.3, 1.12, 0.0)),
            (BlockShape::Capsule { sides: 24 }, Vec3::new(0.17, 0.84, 0.17), Vec3::new(-0.12, 0.42, 0.0)),
            (BlockShape::Capsule { sides: 24 }, Vec3::new(0.17, 0.84, 0.17), Vec3::new(0.12, 0.42, 0.0)),
        ];
        let parts = parts.map(|(shape, size, place)| {
            let pieces = BlockSpec { shape, size }.collider().pieces.into_iter().map(piece).collect();
            (scene.key(ShapeData::Pieces(pieces)), place)
        });
        let side = (count as f32).sqrt().ceil() as usize;
        let mut walkers = Vec::new();
        for i in 0..count {
            let feet = Vec3::new((i % side) as f32 * apart - 5.0, 0.05, (i / side) as f32 * apart + 1.0);
            let id = scene.character(feet);
            if mannequins {
                let mannequin = scene.child(id, "mannequin", at(feet));
                for (geometry, place) in parts {
                    let part = scene.child(mannequin, "part", at(feet + place));
                    scene.world.add(part, BlockCollider3D { geometry, layer: 1 });
                }
            }
            let arm = scene.child(id, "arm", at(feet + Vec3::Y * 1.65));
            scene.world.add(arm, SpringArm3D::default());
            walkers.push(id);
        }
        Self { scene, walkers, platform, barrel }
    }

    /// What the scripts do before the step.
    fn steer(&mut self, tick: u32) {
        let phase = (tick % 240) as f32;
        self.scene.move_to(self.platform, Vec3::new(3.0 + phase.min(240.0 - phase) * 0.02, 0.0, 3.0));
        // Against the wall, where they jam, and back again after a while.
        let turn = ((tick / 40) as f32 * 0.4).sin() * 0.15;
        let way = Vec3::new(turn.sin(), 0.0, -turn.cos()) * if tick % 240 < 20 { 0.0 } else { 4.5 };
        for id in self.walkers.clone() {
            self.scene.steer(id, if tick % 600 < 440 { way } else { -way });
            if tick % 240 == 100 {
                self.scene.world.get_mut::<CharacterBody3D>(id).unwrap().velocity.y = 6.0;
                self.scene.physics.leave_floor(id);
            }
        }
    }
}

/// What a tick of the physics costs with a hundred characters, crowded and far from each other, and with one.
#[test]
#[ignore = "a measurement"]
fn what_a_crowd_costs() {
    let crowds =
        [("one", 1, 1.0, true), ("a hundred, 6 m apart", 100, 6.0, true), ("a hundred, 1 m apart", 100, 1.0, true)];
    let bare = [
        ("one without blocks", 1, 1.0, false),
        ("6 m, without blocks", 100, 6.0, false),
        ("1 m, without blocks", 100, 1.0, false),
    ];
    for (name, count, apart, mannequins) in crowds.into_iter().chain(bare) {
        if std::env::var("CROWD").is_ok_and(|only| only != name) {
            continue;
        }
        let mut crowd = Crowd::new(count, apart, mannequins);
        let mut times = Vec::new();
        for tick in 0..std::env::var("TICKS").map_or(1200, |ticks| ticks.parse().unwrap()) {
            crowd.steer(tick);
            let Scene { world, physics, .. } = &mut crowd.scene;
            let mut marks = [std::time::Instant::now(); 4];
            physics.state.as_mut().unwrap().sync(world, &physics.shapes, None);
            marks[1] = std::time::Instant::now();
            physics.step(DT, GRAVITY);
            marks[2] = std::time::Instant::now();
            physics.write_back(world);
            marks[3] = std::time::Instant::now();
            let part = |i: usize| (marks[i + 1] - marks[i]).as_secs_f64() * 1e6;
            times.push([part(0) + part(1) + part(2), part(0), part(1), part(2)]);
        }
        times.drain(..20);
        let mean = times.iter().map(|t| t[0]).sum::<f64>() / times.len() as f64;
        let mut middle = |at: usize, part: usize| {
            times.sort_by(|a, b| a[at].total_cmp(&b[at]));
            times[times.len() * part / 100][at]
        };
        println!(
            "{name:21}: {:7.1} us per tick, mean {mean:7.1}, worst of a hundred {:7.1}, reading the world {:6.1}, step {:7.1}, writing {:5.1}",
            middle(0, 50),
            middle(0, 99),
            middle(1, 50),
            middle(2, 50),
            middle(3, 50)
        );
    }
}

thread_local! {
    pub static COMPARE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How many sweeps found the same as rapier, something else that is equally near, went on where rapier stops too
    /// early, and stopped where rapier goes too far. Along somebody's side a hair makes a long way.
    pub static CASTS: std::cell::RefCell<[usize; 4]> = const { std::cell::RefCell::new([0; 4]) };
}

/// Every sweep of a crowd finds what rapier finds in the whole world. And it doesn't matter whether the queries are
/// told where things are before the step, or learn it from the step, as in a game.
#[test]
fn a_crowd_finds_what_rapier_finds() {
    COMPARE.set(true);
    for (name, count, apart, mannequins) in
        [("crowded", 36, 1.0, true), ("apart", 16, 2.5, true), ("bare", 25, 0.8, false)]
    {
        let mut worlds = [(); 2].map(|_| {
            let mut crowd = Crowd::new(count, apart, mannequins);
            // Rapier solves the contacts of a body in the order it has found them, and that differs.
            crowd.scene.world.destroy(crowd.barrel);
            crowd
        });
        for tick in 0..600 {
            for crowd in &mut worlds {
                crowd.steer(tick);
            }
            let [told, in_game] = &mut worlds;
            told.scene.step();
            let Scene { world, physics, .. } = &mut in_game.scene;
            physics.state.as_mut().unwrap().sync(world, &physics.shapes, None);
            physics.step(DT, GRAVITY);
            physics.write_back(world);
            for (a, b) in told.walkers.iter().zip(&in_game.walkers) {
                assert!(told.scene.position(*a) == in_game.scene.position(*b), "{name} {tick}");
            }
        }
    }
    let [same, equal, early, late] = CASTS.take();
    println!("{same} the same, {equal} equally near, rapier too early in {early} and too late in {late}");
    assert!(same + equal > 100_000);
}

/// One or two on their own over everything a course has, along the paths they took with rapier's controller. After
/// they have run into something, the rounding makes a few millimetres.
/// `PATHS=file cargo test ... the_paths_of_walkers` writes them down.
#[test]
fn the_paths_of_walkers() {
    use std::fmt::Write;
    // Where they start and where they want to go.
    let walks: [(&str, &[[f32; 4]]); 10] = [
        ("stairs", &[[-6.0, 1.0, 0.0, -1.0]]),
        ("stairs at a slant", &[[-7.5, 1.0, 0.4, -1.0]]),
        ("slope", &[[7.0, 1.0, 0.0, -1.0]]),
        ("slope at a slant", &[[6.0, 0.5, 0.35, -1.0]]),
        ("wall", &[[0.3, 1.0, 0.0, -1.0]]),
        ("along the wall", &[[-2.0, 0.0, 0.6, -1.0]]),
        ("platform", &[[3.0, 3.0, 0.0, 0.0]]),
        ("over the platform", &[[0.5, 3.4, 1.0, -0.1]]),
        ("crate", &[[1.1, 2.0, 0.0, -1.0]]),
        ("two of them", &[[-3.0, 9.0, 1.0, 0.02], [3.0, 9.1, -1.0, 0.0]]),
    ];
    let mut out = String::new();
    for (name, starts) in walks {
        let mut crowd = Crowd::new(0, 1.0, false);
        let ids: Vec<_> = starts.iter().map(|s| crowd.scene.character(Vec3::new(s[0], 0.3, s[1]))).collect();
        for tick in 0..480 {
            crowd.steer(tick);
            for (id, [.., x, z]) in ids.iter().zip(starts) {
                // There, and back again.
                let way = Vec3::new(*x, 0.0, *z).normalize_or_zero() * if tick < 300 { 4.5 } else { -4.5 };
                crowd.scene.steer(*id, way);
                if tick % 160 == 150 {
                    crowd.scene.world.get_mut::<CharacterBody3D>(*id).unwrap().velocity.y = 6.0;
                    crowd.scene.physics.leave_floor(*id);
                }
            }
            crowd.scene.step();
            for id in ids.iter().filter(|_| tick % 8 == 7) {
                let at = crowd.scene.position(*id);
                let _ = writeln!(out, "{name}|{tick}|{:.4}|{:.4}|{:.4}", at.x, at.y, at.z);
            }
        }
    }
    if let Ok(file) = std::env::var("PATHS") {
        std::fs::write(file, &out).unwrap();
        return;
    }
    let numbers = |line: &str| line.split('|').skip(2).map(|n| n.parse::<f32>().unwrap()).collect::<Vec<_>>();
    let before = include_str!("../tests/walkers.txt");
    assert_eq!(before.lines().count(), out.lines().count());
    for (before, now) in before.lines().zip(out.lines()) {
        let far = numbers(before).iter().zip(numbers(now)).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(far < 0.01, "{before} and now {now}");
    }
}

/// Prints what a tick allocates, and holds this crate's part of it to nothing.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_warm_tick_allocates_nothing_of_its_own() {
    use allocation_counter::measure;
    let mut scene = Scene::default();
    scene.ground();
    for i in 0..1000 {
        scene.crate_at(Vec3::new((i % 40) as f32 * 1.3 - 26.0, 0.5, (i / 40) as f32 * 1.3 - 26.0), 1.0);
    }
    // They walk round in circles, clear of the crates.
    let walkers: Vec<_> = (0..10).map(|i| scene.character(Vec3::new(i as f32 * 4.0 - 20.0, 0.05, 18.0))).collect();
    let steer = |scene: &mut Scene, tick: u32| {
        let turn = tick as f32 * DT * 2.0;
        for id in &walkers {
            scene.steer(*id, Vec3::new(turn.cos(), 0.0, turn.sin()) * 2.0);
        }
    };
    for tick in 0..240 {
        steer(&mut scene, tick);
        scene.step();
    }
    let mut most = [0; 5];
    for tick in 240..360 {
        steer(&mut scene, tick);
        let Scene { world, physics, .. } = &mut scene;
        let sync = measure(|| physics.sync(world)).count_total;
        RAPIER.set(0);
        let step = measure(|| physics.step(DT, GRAVITY)).count_total;
        let rapier = RAPIER.get();
        let back = measure(|| physics.write_back(world)).count_total;
        for (most, now) in most.iter_mut().zip([sync, step - rapier, back, rapier, step]) {
            *most = now.max(*most);
        }
    }
    let [sync, own, back, rapier, step] = most;
    println!("sync {sync}, own part of the step {own}, write back {back}, rapier {rapier}, whole step {step}");
    assert_eq!(most[..3], [0; 3]);

    // The same when the world does it all by itself.
    let Scene { mut world, physics, .. } = scene;
    world.resources.insert(physics);
    for tick in 0..60 {
        RAPIER.set(0);
        let all = measure(|| world.fixed_update(DT)).count_total;
        // The first ones set up the components.
        assert!(tick < 5 || all == RAPIER.get(), "{all} in a tick, {} of them rapier's", RAPIER.get());
    }
}

/// A plank of two metres whose hinge is at its left end.
fn door(scene: &mut Scene, joint: Joint3D) -> EntityId {
    let body = RigidBody3D { mass: Some(5.0), ..Default::default() };
    let plank = Collider3D { size: Vec3::new(2.0, 0.2, 1.0), ..Default::default() };
    let id = scene.body(at(Vec3::new(1.0, 5.0, 0.0)), body, plank);
    scene.world.add(id, Joint3D { anchor: Vec3::NEG_X, axis: Vec3::NEG_Z, ..joint });
    id
}

#[test]
fn a_hinge_holds_one_end_and_stops_at_its_limit() {
    let mut scene = Scene::default();
    let id = door(&mut scene, Joint3D { limited: true, min: 0.0, max: 45.0, ..Default::default() });
    let mut lowest = f32::MAX;
    for _ in 0..240 {
        scene.step();
        let pose = world_pose(&scene.world, id).unwrap();
        let end = pose.position + pose.rotation * Vec3::NEG_X;
        assert!(end.distance(Vec3::new(0.0, 5.0, 0.0)) < 0.05, "the hinge is at {end}");
        lowest = lowest.min(pose.position.y);
    }
    // 45 degrees down.
    assert!((lowest - (5.0 - 0.5_f32.sqrt())).abs() < 0.1, "it came down to {lowest}");
    // Without the joint it falls.
    let joint = scene.world.entity(id).unwrap().component_infos().find(|c| c.type_id == std::any::TypeId::of::<Joint3D>());
    let joint = joint.unwrap().id;
    scene.world.remove(joint);
    for _ in 0..60 {
        scene.step();
    }
    assert!(scene.position(id).y < 1.0);
    assert_eq!(scene.physics.state().sim.bodies.iter().count(), 1, "what stood for the world is gone as well");
}

#[test]
fn a_motor_moves_a_slider_as_far_as_it_goes() {
    let mut scene = Scene::default();
    let id = scene.crate_at(Vec3::new(0.0, 3.0, 0.0), 10.0);
    let lift = Joint3D {
        kind: JointKind3D::Slider,
        limited: true,
        min: 0.0,
        max: 2.0,
        motor_speed: 1.0,
        motor_force: 1000.0,
        ..Default::default()
    };
    scene.world.add(id, lift);
    for _ in 0..60 {
        scene.step();
    }
    let half_way = scene.position(id).y;
    assert!((half_way - 4.0).abs() < 0.15, "a metre a second, and it is at {half_way}");
    for _ in 0..120 {
        scene.step();
    }
    assert!((scene.position(id).y - 5.0).abs() < 0.05, "{}", scene.position(id));
    // The other way round, from a script.
    scene.world.get_mut::<Joint3D>(id).unwrap().motor_speed = -1.0;
    for _ in 0..180 {
        scene.step();
    }
    assert!((scene.position(id).y - 3.0).abs() < 0.05, "{}", scene.position(id));
}

#[test]
fn a_chain_of_balls_hangs_together_and_goes_on_after_a_snapshot() {
    let mut scene = Scene::default();
    let mut links = vec![];
    for i in 0..4 {
        let ball = Collider3D { shape: ColliderShape3D::Sphere, radius: 0.1, ..Default::default() };
        let id = scene.body(at(Vec3::new(i as f32 * 0.5 + 0.5, 5.0, 0.0)), RigidBody3D::default(), ball);
        scene.world.entity_mut(id).unwrap().name = format!("Link{i}");
        let to = if i == 0 { String::new() } else { format!("Link{}", i - 1) };
        scene.world.add(id, Joint3D { kind: JointKind3D::Ball, to, anchor: Vec3::NEG_X * 0.5, ..Default::default() });
        links.push(id);
    }
    for _ in 0..30 {
        scene.step();
    }
    let mut bytes = Vec::new();
    scene.physics.encode(&mut bytes);
    let run = |scene: &mut Scene| {
        for _ in 0..60 {
            scene.step();
        }
        links.iter().map(|id| scene.position(*id)).collect::<Vec<_>>()
    };
    let first = run(&mut scene);
    for pair in first.windows(2) {
        assert!((pair[0].distance(pair[1]) - 0.5).abs() < 0.05, "{first:?}");
    }
    assert!(first[3].distance(Vec3::new(2.0, 5.0, 0.0)) > 0.4, "it has swung to {}", first[3]);
    let shapes = scene.physics.shapes().clone();
    scene.physics.decode(&bytes, &shapes).unwrap();
    scene.physics.write_back(&mut scene.world);
    assert_eq!(run(&mut scene), first);

    // One in the middle goes, and the rest of the chain falls.
    scene.world.destroy(links[1]);
    for _ in 0..60 {
        scene.step();
    }
    assert!(scene.position(links[3]).y < first[3].y - 2.0);
    assert!(scene.physics.take_problems().iter().any(|problem| problem.message.contains("Link1")));
}

#[test]
fn a_figure_that_only_trembles_lies_still() {
    let mut scene = Scene::default();
    scene.ground();
    let figure = scene.entity("figure", at(Vec3::ZERO));
    scene.physics.set_ragdoll(figure, &pole(None, Vec3::ZERO));
    for tick in 0..60 {
        scene.step();
        assert!(!scene.physics.ragdoll_rests(figure), "it falls in tick {tick}");
    }
    for _ in 0..240 {
        scene.step();
    }
    let mut parts = vec![];
    scene.physics.ragdoll(figure, &mut parts);
    let is_last = |body: &rapier3d::dynamics::RigidBody| {
        body.is_dynamic() && crate::convert::vec3(body.translation()).distance(parts[2].position) < 0.02
    };
    let last = scene.physics.state().sim.bodies.iter().find(|(_, body)| is_last(body)).unwrap().0;
    // One part is pushed to and fro, by less than a centimetre, but fast.
    for tick in 0..60 {
        let way = if tick % 2 == 0 { Vec3::X } else { Vec3::NEG_X };
        scene.physics.state_mut().sim.bodies[last].set_linvel(crate::convert::vector(way * 0.4), true);
        scene.step();
    }
    assert!(scene.physics.ragdoll_rests(figure));
}

/// Pushes one part of a figure that lies still, or all of them, at so many metres a second for so many ticks, and says for how
/// many of them it still counts as lying still.
fn nudged(parts: usize, speed: f32, ticks: usize) -> usize {
    let mut scene = Scene::default();
    scene.ground();
    let figure = scene.entity("figure", at(Vec3::ZERO));
    // Each part has the same mass, and the last one is a third of all of it.
    scene.physics.set_ragdoll(figure, &pole(None, Vec3::ZERO));
    for _ in 0..300 {
        scene.step();
    }
    assert!(scene.physics.ragdoll_rests(figure));
    let bodies: Vec<_> = scene.physics.state().ragdolls[&figure].bodies().map(|(body, _)| body).collect();
    let mut rests = 0;
    for _ in 0..ticks {
        for body in &bodies[bodies.len() - parts..] {
            scene.physics.state_mut().sim.bodies[*body].set_linvel(crate::convert::vector(Vec3::Z * speed), true);
        }
        scene.step();
        rests += usize::from(scene.physics.ragdoll_rests(figure));
    }
    rests
}

#[test]
fn a_hand_that_still_slides_keeps_nobody_down_and_a_shove_does() {
    // Three centimetres are more than it may go while it settles, and less than wakes one that lies still.
    assert_eq!(nudged(3, 0.3, 6), 6);
    assert_eq!(nudged(1, 0.3, 12), 12);
    // Half a metre in a quarter of a second does.
    assert!(nudged(3, 2.0, 15) < 6);
}

/// A fox and a robot, recorded in the engine at 60 ticks a second. Both land, hardly move for a third of a second and
/// roll over once more then. The file has the number of parts and of ticks, the mass of each part, and for each tick where
/// the parts are, in tenths of a millimetre, and how they are turned.
#[test]
fn nobody_lies_still_while_they_begin_to_roll_over() {
    let falls: [(&str, &[u8]); 2] = [("fox", include_bytes!("falls/fox_rolls_on.bin")), ("robot", include_bytes!("falls/robot_rolls_on.bin"))];
    for (name, bytes) in falls {
        let (count, ticks) = (usize::from(bytes[0]), usize::from(u16::from_le_bytes([bytes[1], bytes[2]])));
        let (masses, places) = bytes[3..].split_at(count * 4);
        let masses: Vec<f32> = masses.chunks_exact(4).map(|bytes| f32::from_le_bytes(bytes.try_into().unwrap())).collect();
        let numbers: Vec<f32> = places.chunks_exact(2).map(|two| f32::from(i16::from_le_bytes([two[0], two[1]]))).collect();
        let place = |n: &[f32]| (Vec3::new(n[0], n[1], n[2]) * 1.0e-4, Quat::from_xyzw(n[3], n[4], n[5], n[6]).normalize());
        let ticks: Vec<Vec<(f32, (Vec3, Quat))>> =
            numbers.chunks_exact(7 * count).take(ticks).map(|tick| masses.iter().copied().zip(tick.chunks_exact(7).map(place)).collect()).collect();
        let whole: f32 = masses.iter().sum();
        let middle = |tick: &[(f32, (Vec3, Quat))]| tick.iter().map(|(mass, (at, _))| *at * *mass).sum::<Vec3>() / whole;
        let mut rest = crate::ragdoll::Rest::default();
        let mut lies = None;
        for (number, two) in ticks.windows(2).enumerate() {
            rest.watch(two[1].iter().copied(), (middle(&two[1]) - middle(&two[0])) / DT, DT);
            match lies {
                None if rest.is_there() => lies = Some(number + 1),
                Some(from) => assert!(rest.is_there(), "the {name} lies still in tick {from} and falls again in tick {number}"),
                None => {}
            }
        }
        let lies = lies.unwrap_or_else(|| panic!("the {name} never lies still"));
        let goes_on = middle(ticks.last().unwrap()).distance(middle(&ticks[lies]));
        println!("the {name} lies still in tick {lies} of {} and goes on by {goes_on} m", ticks.len());
        assert!(goes_on < 0.04, "the {name} still goes {goes_on} m");
    }
}

#[test]
fn somebody_who_has_not_toppled_yet_does_not_lie_still() {
    let mut scene = Scene::default();
    scene.ground();
    let figure = scene.entity("figure", at(Vec3::ZERO));
    // It stands on its end and leans by half a degree, so it takes its time until it goes over.
    let mut setup = pole(None, Vec3::ZERO);
    let lean = Quat::from_rotation_z(-0.5_f32.to_radians());
    for part in &mut setup.parts {
        (part.position, part.rotation, part.velocity) = (lean * part.position, lean, Vec3::ZERO);
    }
    scene.physics.set_ragdoll(figure, &setup);
    let mut parts = vec![];
    for tick in 0..300 {
        scene.step();
        scene.physics.ragdoll(figure, &mut parts);
        assert!(!scene.physics.ragdoll_rests(figure) || parts[0].position.y < 0.5, "in tick {tick} it stands and counts as lying");
    }
    assert!(parts[0].position.y < 0.2 && scene.physics.ragdoll_rests(figure), "it hangs in the air at {}", parts[0].position.y);
}

#[test]
fn a_limp_figure_rides_along_on_a_slow_platform() {
    let mut scene = Scene::default();
    let platform = scene.platform(Vec3::new(8.0, 0.4, 8.0), Vec3::ZERO);
    let figure = scene.entity("figure", at(Vec3::ZERO));
    scene.physics.set_ragdoll(figure, &pole(None, Vec3::ZERO));
    for _ in 0..300 {
        scene.step();
    }
    let place = |scene: &Scene| {
        let mut parts = vec![];
        scene.physics.ragdoll(figure, &mut parts);
        parts[1].position - world_pose(&scene.world, platform).unwrap().position
    };
    assert!(scene.physics.ragdoll_rests(figure));
    let before = place(&scene);
    for _ in 0..600 {
        scene.world.entity_mut(platform).unwrap().transform3d_mut().unwrap().position.x += 0.4 * DT;
        scene.step();
    }
    let gone = place(&scene).distance(before);
    assert!(gone < 0.1, "the platform went 4 m, and it stayed {gone} m behind");
}

#[test]
fn a_platform_goes_as_evenly_while_somebody_falls() {
    let ride = |falls: bool| {
        let mut scene = Scene::default();
        scene.ground();
        let platform = scene.platform(Vec3::new(4.0, 0.4, 4.0), Vec3::new(10.0, 2.0, 0.0));
        let load = scene.body(at(Vec3::new(10.0, 2.51, 0.0)), RigidBody3D::default(), Collider3D::default());
        for _ in 0..60 {
            scene.step();
        }
        if falls {
            let figure = scene.entity("figure", at(Vec3::ZERO));
            scene.physics.set_ragdoll(figure, &pole(None, Vec3::ZERO));
        }
        let from = scene.position(load) - scene.position(platform);
        for tick in 0..60 {
            let place = scene.world.entity_mut(platform).unwrap().transform3d_mut().unwrap();
            place.position.x += DT;
            place.rotation = Quat::from_rotation_y(0.5 * DT) * place.rotation;
            scene.step();
            let guided = scene.physics.state().sim.bodies.iter().find(|(_, body)| body.is_kinematic()).unwrap().1;
            let (speed, spin) = (convert::vec3(guided.linvel()), convert::vec3(guided.angvel()));
            assert!(speed.distance(Vec3::X) < 0.01 && spin.distance(Vec3::Y * 0.5) < 0.01, "in tick {tick} at {speed} and {spin}");
            assert!((convert::vec3(guided.translation()) - scene.position(platform)).length() < 1.0e-5);
        }
        (scene.position(load) - scene.position(platform)).distance(from)
    };
    let [alone, beside] = [false, true].map(ride);
    println!("the crate stays behind by {alone} m, and by {beside} m while somebody falls");
    assert!((alone - beside).abs() < 0.03, "{alone} m alone, {beside} m while somebody falls");
}

#[test]
fn what_slides_past_beside_a_limp_figure_leaves_it_alone() {
    for way in [Vec3::X * 0.4, Vec3::X * 3.0, Vec3::Y * 0.4] {
        let mut scene = Scene::default();
        scene.ground();
        let figure = scene.entity("figure", at(Vec3::ZERO));
        // Smooth, so that nothing but the brake can take it along.
        scene.physics.set_ragdoll(figure, &Ragdoll3DSetup { friction: 0.0, ..pole(None, Vec3::ZERO) });
        for _ in 0..300 {
            scene.step();
        }
        let place = |scene: &Scene| {
            let mut parts = vec![];
            scene.physics.ragdoll(figure, &mut parts);
            parts[1].position
        };
        assert!(scene.physics.ragdoll_rests(figure));
        // It lies along X, between two walls that just touch it and slide past, or go up as a lift does.
        let before = place(&scene);
        let walls = [-1.0, 1.0].map(|side| {
            let top = Vec3::new(before.x, 6.0, before.z + side * (0.05 + 0.25 + 0.001));
            scene.platform(Vec3::new(80.0, 14.0, 0.5), top)
        });
        for _ in 0..300 {
            for wall in walls {
                scene.world.entity_mut(wall).unwrap().transform3d_mut().unwrap().position += way * DT;
            }
            scene.step();
        }
        let gone = place(&scene).distance(before);
        assert!(gone < 0.1, "walls at {way} m/s took it along by {gone} m");
        assert!(scene.physics.ragdoll_rests(figure), "beside walls at {way} m/s it never lies still");
    }
}

#[test]
fn a_limp_figure_stays_on_a_raft() {
    let mut scene = Scene::default();
    let raft = RigidBody3D { mass: Some(4000.0), gravity_scale: 0.0, lock_rotation: true, ..Default::default() };
    let size = Vec3::new(8.0, 0.4, 8.0);
    let raft = scene.body(at(Vec3::NEG_Y * 0.2), raft, Collider3D { size, ..Default::default() });
    let figure = scene.entity("figure", at(Vec3::ZERO));
    scene.physics.set_ragdoll(figure, &pole(None, Vec3::ZERO));
    // Water would carry it. Here nothing does, so it keeps its height by itself.
    let drift = |scene: &mut Scene, ticks: usize, speed: f32| {
        for _ in 0..ticks {
            for (_, body) in scene.physics.state_mut().sim.bodies.iter_mut().filter(|(_, body)| body.mass() > 1000.0) {
                body.set_linvel(crate::convert::vector(Vec3::X * speed), true);
            }
            scene.step();
        }
    };
    drift(&mut scene, 300, 0.0);
    let place = |scene: &Scene| {
        let mut parts = vec![];
        scene.physics.ragdoll(figure, &mut parts);
        parts[1].position - world_pose(&scene.world, raft).unwrap().position
    };
    let before = place(&scene);
    drift(&mut scene, 600, 0.3);
    let gone = place(&scene).distance(before);
    assert!(gone < 0.3, "the raft went 3 m, and it stayed {gone} m behind");
}

#[test]
fn a_foot_on_something_that_slides_leaves_a_figure_on_the_ground() {
    let mut scene = Scene::default();
    scene.ground();
    // The pole falls along X, with its upper end on a thin board. That is heavy, or the pole would hold it, and it is pulled
    // out lengthwise, or the pole would roll.
    let size = Vec3::new(2.2, 0.02, 1.0);
    let board = RigidBody3D { mass: Some(4000.0), gravity_scale: 0.0, lock_rotation: true, ..Default::default() };
    let board = scene.body(at(Vec3::new(2.0, 0.01, 0.0)), board, Collider3D { size, ..Default::default() });
    let figure = scene.entity("figure", at(Vec3::ZERO));
    scene.physics.set_ragdoll(figure, &pole(None, Vec3::ZERO));
    for _ in 0..300 {
        scene.step();
    }
    let from = scene.position(board);
    for _ in 0..150 {
        for (_, body) in scene.physics.state_mut().sim.bodies.iter_mut().filter(|(_, body)| body.mass() > 1000.0) {
            body.set_linvel(crate::convert::vector(Vec3::X * 0.2), true);
        }
        scene.step();
    }
    assert!(scene.position(board).x - from.x > 0.4, "the board only went to {}", scene.position(board));
    let mut parts = vec![];
    scene.physics.ragdoll(figure, &mut parts);
    assert!(parts.iter().any(|part| part.position.y < 0.06), "a part is on the ground: {parts:?}");
    assert!(scene.physics.state().ragdolls[&figure].is_braked());
}

#[test]
fn a_fall_goes_on_the_same_after_a_snapshot() {
    let mut scene = Scene::default();
    scene.ground();
    let figure = scene.entity("figure", at(Vec3::ZERO));
    let mut setup = Ragdoll3DSetup { settle_strength: 0.5, settle_time: 0.5, ..pole(None, Vec3::Y * 0.3) };
    // The knee is bent too far, and not quite about its axis.
    let above = &setup.parts[1];
    let hangs = above.position + above.rotation * Vec3::NEG_Y * 0.5;
    setup.parts[2].position = hangs;
    setup.parts[2].rotation = Quat::from_rotation_z(1.6) * Quat::from_rotation_x(0.3);
    scene.physics.set_ragdoll(figure, &setup);
    for _ in 0..10 {
        scene.step();
    }
    let mut bytes = Vec::new();
    scene.physics.encode(&mut bytes);
    let run = |scene: &mut Scene| {
        let tick = |_| {
            scene.step();
            scene.digest()
        };
        (0..120).map(tick).collect::<Vec<_>>()
    };
    let first = run(&mut scene);
    let shapes = scene.physics.shapes().clone();
    scene.physics.decode(&bytes, &shapes).unwrap();
    scene.physics.write_back(&mut scene.world);
    for (tick, (one, other)) in first.iter().zip(run(&mut scene)).enumerate() {
        assert!(*one == other, "the digests differ at tick {tick} after the restore");
    }
}

/// A game can be saved in the tick in which somebody falls or gets up, between two steps of physics.
#[test]
fn a_fall_that_only_begins_or_ends_goes_on_the_same_after_a_snapshot() {
    // The second one gets up again before the step in which it would have fallen.
    for (lies, gets_up) in [(0, false), (0, true), (1, true), (40, true), (400, true)] {
        let mut scene = Scene::default();
        scene.ground();
        let figure = scene.entity("figure", at(Vec3::ZERO));
        // It falls onto the figure, and then they lie on each other.
        scene.crate_at(Vec3::Y * 3.0, 20.0);
        scene.step();
        scene.physics.set_ragdoll(figure, &Ragdoll3DSetup { settle_strength: 0.5, settle_time: 0.5, ..pole(None, Vec3::Y * 0.3) });
        (0..lies).for_each(|_| scene.step());
        if gets_up {
            scene.physics.remove_ragdoll(figure);
        }
        let mut bytes = Vec::new();
        scene.physics.encode(&mut bytes);
        let run = |scene: &mut Scene| (0..60).map(|_| (scene.step(), scene.digest()).1).collect::<Vec<_>>();
        let first = run(&mut scene);
        let shapes = scene.physics.shapes().clone();
        scene.physics.decode(&bytes, &shapes).unwrap();
        scene.physics.write_back(&mut scene.world);
        for (tick, (one, other)) in first.iter().zip(run(&mut scene)).enumerate() {
            assert!(*one == other, "after {lies} steps, up {gets_up}, the digests differ at tick {tick} after the restore");
        }
    }
}

#[test]
fn a_figure_that_rocks_on_the_ground_comes_to_rest() {
    let mut scene = Scene::default();
    scene.ground();
    let figure = scene.entity("figure", at(Vec3::ZERO));
    scene.physics.set_ragdoll(figure, &Ragdoll3DSetup { friction: 0.0, ..pole(None, Vec3::ZERO) });
    for _ in 0..300 {
        scene.step();
    }
    let bodies: Vec<_> = scene.physics.state().sim.bodies.iter().filter(|(_, body)| body.is_dynamic()).map(|(id, _)| id).collect();
    assert_eq!(bodies.len(), 3);
    // Something in it goes on pushing all of it to and fro once in 1.4 seconds, by some centimetres. The ground hardly holds it, and it doesn't roll.
    for id in &bodies {
        let body = &mut scene.physics.state_mut().sim.bodies[*id];
        body.set_gravity_scale(0.1, true);
        body.lock_rotations(true, true);
    }
    let mut run = |ticks: std::ops::Range<i32>| {
        let mut rested = 0;
        for tick in ticks {
            let push = (tick as f32 / 60.0 / 1.4 * std::f32::consts::TAU).cos() * 1.2 / 60.0;
            for id in &bodies {
                let body = &mut scene.physics.state_mut().sim.bodies[*id];
                let speed = crate::convert::vec3(body.linvel()) + Vec3::Z * push;
                body.set_linvel(crate::convert::vector(speed), true);
            }
            scene.step();
            rested += i32::from(scene.physics.ragdoll_rests(figure));
        }
        rested
    };
    run(0..180);
    assert_eq!(run(180..420), 240, "it lies still all the time");
    // What gets a real push isn't braked any more.
    let at = |scene: &Scene| crate::convert::vec3(scene.physics.state().sim.bodies[bodies[0]].translation());
    let before = at(&scene);
    scene.physics.push_ragdoll(figure, Vec3::X * 60.0, None);
    for _ in 0..30 {
        scene.step();
    }
    let gone = at(&scene).x - before.x;
    assert!(gone > 0.8 && !scene.physics.ragdoll_rests(figure), "pushed at 2 m/s it went {gone} m in half a second");
}

/// A pole of three parts that stands on one end, a metre and a half high.
fn pole(carrier: Option<EntityId>, feet: Vec3) -> Ragdoll3DSetup {
    let part = |number: u8| RagdollPart3D {
        parent: number.checked_sub(1),
        position: feet + Vec3::Y * (1.5 - 0.5 * f32::from(number)),
        rotation: Quat::IDENTITY,
        velocity: Vec3::X * 0.5,
        spin: Vec3::ZERO,
        weight: 1.0,
        ends: [Vec3::ZERO, Vec3::NEG_Y * 0.45],
        radius: 0.05,
        rest: Quat::IDENTITY,
        bend: match number {
            2 => Bend3D::Hinge { axis: Vec3::Z, from: 0.0, to: 1.0 },
            _ => Bend3D::Ball { along: Vec3::NEG_Y, front: Vec3::NEG_Z, swing: 0.6, side: 0.6, twist: 0.3 },
        },
        apart: 0,
    };
    let (parts, mask) = ((0..3).map(part).collect(), ALL_LAYERS);
    let (tone, settle_time, damping) = (0.0, 0.0, 2.0);
    let (brace, arms, legs) = (0.0, [None; 2], [None; 2]);
    let (pair, mass, friction, layer) = (None, 30.0, 0.6, 1);
    Ragdoll3DSetup { parts, pair, mass, friction, settle_strength: tone, settle_time, brace_strength: brace, arms, buckle_strength: 0.0, legs, damping, layer, mask, carrier }
}

/// Goes on for so many ticks and says by how much the energy of somebody limp grew at most, above the least that there has
/// been, and when. It is how high they are and how fast, as metres of height, seen from where they were a tick ago. What the
/// solver only moves has no speed for it, but everybody sees it.
fn gains(scene: &mut Scene, figure: EntityId, ticks: usize) -> (f32, usize) {
    let places = |scene: &Scene| -> Vec<(Vec3, Quat)> {
        let bodies = scene.physics.state().ragdoll_bodies(figure);
        bodies.map(|body| (convert::vec3(body.center_of_mass()), convert::quat(*body.rotation()))).collect()
    };
    scene.step();
    let (mut last, mut least, mut most) = (places(scene), f32::MAX, (0.0, 0));
    for tick in 1..ticks {
        scene.step();
        let now = places(scene);
        let (mut all, mut whole) = (0.0, 0.0);
        for (body, (now, last)) in scene.physics.state().ragdoll_bodies(figure).zip(now.iter().zip(&last)) {
            let inertia = &body.mass_properties().local_mprops;
            let (speed, turn) = ((now.0 - last.0) / DT, now.1 * last.1.inverse());
            let spin = if turn.w < 0.0 { -turn } else { turn }.to_scaled_axis() / DT;
            let spin = (now.1 * convert::quat(inertia.principal_inertia_local_frame)).inverse() * spin;
            let turning = convert::vec3(inertia.principal_inertia()).dot(spin * spin);
            let height = (now.0.y + last.0.y) * 0.5;
            all += (body.mass() * speed.length_squared() + turning) * 0.5 / -GRAVITY.y + body.mass() * height;
            whole += body.mass();
        }
        let energy = all / whole;
        least = least.min(energy);
        if energy - least > most.0 {
            most = (energy - least, tick);
        }
        last = now;
    }
    most
}

#[test]
fn a_pair_of_legs_stays_together_and_closes_gently() {
    // Two legs on hips that fall freely, so nothing but their joints holds them. Each may lean by 1.4 radians.
    let legs = |pair: Option<([u8; 2], f32)>, wide: f32, spin: f32| {
        let mut scene = Scene::default();
        let figure = scene.entity("figure", at(Vec3::ZERO));
        let hips = Vec3::Y * 40.0;
        let leg = |number: u8, side: f32| RagdollPart3D {
            parent: Some(0),
            position: hips + Vec3::X * 0.1 * side,
            rotation: Quat::from_rotation_z(wide * 0.5 * side),
            velocity: Vec3::ZERO,
            spin: Vec3::Z * spin * side,
            bend: Bend3D::Ball { along: Vec3::NEG_Y, front: Vec3::NEG_Z, swing: 1.4, side: 1.4, twist: 0.3 },
            apart: 7,
            ..pole(None, Vec3::ZERO).parts[usize::from(number)].clone()
        };
        let ends = [Vec3::X * -0.1, Vec3::X * 0.1];
        let first = RagdollPart3D { position: hips, velocity: Vec3::ZERO, ends, apart: 7, ..pole(None, Vec3::ZERO).parts[0].clone() };
        let setup = Ragdoll3DSetup { parts: vec![first, leg(1, -1.0), leg(2, 1.0)], pair, damping: 0.0, ..pole(None, Vec3::ZERO) };
        scene.physics.set_ragdoll(figure, &setup);
        let mut places = vec![];
        let (mut widest, mut fastest, mut last) = (0.0_f32, 0.0_f32, wide);
        for _ in 0..90 {
            scene.step();
            scene.physics.ragdoll(figure, &mut places);
            let now = (places[1].rotation * Vec3::Y).angle_between(places[2].rotation * Vec3::Y);
            (widest, fastest) = (widest.max(now), fastest.max((now - last).abs() / DT));
            last = now;
        }
        (widest, fastest, last)
    };
    let (alone, ..) = legs(None, 0.2, 5.0);
    let (held, ..) = legs(Some(([1, 2], 0.8)), 0.2, 5.0);
    println!("legs that swing go apart by {alone} radians, as a pair by {held}");
    assert!(alone > 1.4 && held < 0.95, "{alone} and {held} radians");
    let (_, speed, end) = legs(Some(([1, 2], 0.8)), 1.6, 0.0);
    println!("legs too far apart close at {speed} radians a second at most and end at {end}");
    assert!(speed < 3.0 && end < 0.9, "{speed} radians a second, {end} radians at the end");
}

#[test]
fn a_doll_that_lands_gains_nothing_from_it() {
    // It begins in the air and lands on the end of its lowest part, which isn't the heaviest.
    let doll = |push: Option<Vec3>| {
        let mut scene = Scene::default();
        scene.ground();
        let figure = scene.entity("doll", at(Vec3::ZERO));
        let part = |(number, weight): (usize, f32)| RagdollPart3D {
            position: Vec3::Y * 0.5 * (number + 1) as f32,
            velocity: Vec3::ZERO,
            weight,
            ends: [Vec3::ZERO, Vec3::Y * if number == 2 { 0.42 } else { 0.5 }],
            radius: 0.08,
            bend: if number == 2 {
                Bend3D::Ball { along: Vec3::Y, front: Vec3::NEG_Z, swing: 0.87, side: 0.7, twist: 0.87 }
            } else {
                Bend3D::Ball { along: Vec3::Y, front: Vec3::NEG_Z, swing: 0.61, side: 0.44, twist: 0.44 }
            },
            apart: 7,
            ..pole(None, Vec3::ZERO).parts[number]
        };
        let parts = [14.0, 34.0, 6.0].into_iter().enumerate().map(part).collect();
        let setup = Ragdoll3DSetup { parts, mass: 70.0, settle_strength: 0.25, settle_time: 0.5, damping: 8.0, ..pole(None, Vec3::ZERO) };
        scene.physics.set_ragdoll(figure, &setup);
        scene.physics.push_ragdoll(figure, Vec3::Z * 40.0, push);
        gains(&mut scene, figure, 300)
    };
    for push in [None, Some(Vec3::Y * 0.6)] {
        let (gain, tick) = doll(push);
        println!("pushed at {push:?} it gains {gain} m in tick {tick}");
        assert!(gain < 0.03, "pushed at {push:?} it gains {gain} m in tick {tick}");
    }
}

/// The figures in `tests/falls.txt`, right when each of them begins to fall. The new one has 17 parts and the old one 13, and
/// most of them are falls in which something went wrong once.
fn falls() -> Vec<(&'static str, f32, Vec<RagdollPart3D>)> {
    let mut lines = include_str!("../tests/falls.txt").lines();
    let mut falls = vec![];
    while let Some(line) = lines.next() {
        let [name, push, parts] = line.split('|').collect::<Vec<_>>().try_into().unwrap();
        let part = |line: &str| {
            let (parent, rest) = line.split_once(' ').unwrap();
            let (apart, rest) = rest.split_once(' ').unwrap();
            let numbers: Vec<f32> = rest.split(' ').map(|n| n.parse().unwrap()).collect();
            let point = |at: usize| Vec3::from_slice(&numbers[at..]);
            let turn = |at: usize| Quat::from_slice(&numbers[at..]).normalize();
            let bend = if numbers.len() == 30 {
                Bend3D::Hinge { axis: point(25), from: numbers[28], to: numbers[29] }
            } else {
                Bend3D::Ball { along: point(25), front: point(28), swing: numbers[31], side: numbers[32], twist: numbers[33] }
            };
            let (parent, apart) = (parent.parse().ok(), u32::from_str_radix(apart, 16).unwrap());
            RagdollPart3D {
                parent,
                position: point(0),
                rotation: turn(3),
                velocity: point(7),
                spin: point(10),
                weight: numbers[13],
                ends: [point(14), point(17)],
                radius: numbers[20],
                rest: turn(21),
                bend,
                apart,
            }
        };
        falls.push((name, push.parse().unwrap(), lines.by_ref().take(parts.parse().unwrap()).map(part).collect()));
    }
    falls
}

/// By how many degrees a part is bent further than its joint allows.
fn bent_too_far(part: &RagdollPart3D, parent: Quat, own: Quat) -> f32 {
    let turn = (parent * part.rest).inverse() * own;
    let past = match part.bend {
        Bend3D::Hinge { axis, from, to } => {
            let turn = if turn.w < 0.0 { -turn } else { turn };
            let about = 2.0 * Vec3::new(turn.x, turn.y, turn.z).dot(axis.normalize()).atan2(turn.w);
            (from.min(to) - about).max(about - to.max(from))
        }
        // The narrower angle for sure, and the wider one at the most.
        Bend3D::Ball { along, swing, side, .. } => (turn * along).angle_between(along) - swing.max(side),
    };
    past.to_degrees()
}

/// The old figure falling from where it stands, so far up. It ends up sitting on its own feet, and went on creeping without end once.
fn creeper(scene: &mut Scene, up: f32) -> EntityId {
    let (_, _, mut parts) = falls().into_iter().find(|(name, ..)| *name == "old stand 0.1404").unwrap();
    parts.iter_mut().for_each(|part| part.position.y += up);
    let figure = scene.entity("figure", at(Vec3::ZERO));
    let setup = Ragdoll3DSetup { parts, mass: 60.0, settle_strength: 0.25, settle_time: 0.5, damping: 8.0, ..pole(None, Vec3::ZERO) };
    scene.physics.set_ragdoll(figure, &setup);
    figure
}

fn sleeps(scene: &Scene, figure: EntityId) -> bool {
    scene.physics.state().ragdoll_bodies(figure).all(|body| body.is_sleeping())
}

fn middle(scene: &Scene, figure: EntityId) -> Vec3 {
    convert::vec3(scene.physics.state().ragdoll_bodies(figure).next().unwrap().center_of_mass())
}

#[test]
fn whoever_lies_still_on_the_ground_sleeps_until_something_comes() {
    let mut scene = Scene::default();
    scene.ground();
    let figure = creeper(&mut scene, 0.0);
    let ends = |scene: &Scene| -> Vec<Vec3> {
        scene.physics.state().ragdoll_bodies(figure).map(|body| convert::vec3(body.center_of_mass())).collect()
    };
    let (mut places, mut slept) = (vec![], None);
    for tick in 0..600 {
        scene.step();
        places.push(ends(&scene));
        if sleeps(&scene, figure) {
            slept = Some(tick);
            break;
        }
    }
    let slept = slept.expect("it never sleeps");
    // It doesn't stop all of a sudden. Parts still settle then, by less than a pixel in each picture.
    let gone = places[slept - 60].iter().zip(&places[slept]).map(|(was, is)| was.distance(*is)).fold(0.0, f32::max);
    println!("asleep in tick {slept}, in the second before a part went {gone} m at most");
    assert!(gone < 0.06, "{gone} m in the second before it sleeps");
    (0..120).for_each(|_| scene.step());
    assert!(sleeps(&scene, figure) && scene.physics.ragdoll_rests(figure));
    assert_eq!(ends(&scene), places[slept], "asleep it stays where it is");

    // A heavy crate slides into it.
    let lay = middle(&scene, figure);
    let body = RigidBody3D { mass: Some(80.0), velocity: Vec3::X * -4.0, friction: Some(0.1), ..Default::default() };
    scene.body(at(Vec3::new(lay.x + 2.0, 0.51, lay.z)), body, Collider3D::default());
    let mut woke = None;
    for tick in 0..120 {
        scene.step();
        if woke.is_none() && !sleeps(&scene, figure) {
            woke = Some(tick);
        }
    }
    let gone = middle(&scene, figure).distance(lay);
    println!("a crate wakes it in tick {woke:?} and takes it along by {gone} m");
    assert!(woke.is_some() && gone > 0.2, "woken in {woke:?}, it went {gone} m");
}

#[test]
fn nobody_sleeps_on_a_lift_that_goes() {
    let mut scene = Scene::default();
    let lift = scene.platform(Vec3::new(20.0, 0.4, 20.0), Vec3::ZERO);
    let figure = creeper(&mut scene, 0.0);
    let go = |scene: &mut Scene, ticks: usize, speed: f32| {
        let mut slept = false;
        for _ in 0..ticks {
            scene.world.entity_mut(lift).unwrap().transform3d_mut().unwrap().position.y += speed * DT;
            scene.step();
            slept |= sleeps(scene, figure);
        }
        slept
    };
    assert!(!go(&mut scene, 480, 0.1), "it sleeps on a lift that goes up slowly");
    assert!(go(&mut scene, 480, 0.0), "it doesn't sleep on a lift that stands");
    let up = |scene: &Scene| middle(scene, figure).y - world_pose(&scene.world, lift).unwrap().position.y;
    for speed in [0.5, -0.5] {
        let before = up(&scene);
        go(&mut scene, 5, speed);
        assert!(!sleeps(&scene, figure), "it sleeps on when the lift goes at {speed} m/s");
        go(&mut scene, 235, speed);
        assert!((up(&scene) - before).abs() < 0.1, "the lift goes at {speed} m/s without it");
        go(&mut scene, 480, 0.0);
    }
}

#[test]
fn nobody_sleeps_on_a_slope_too_steep_to_lie_on() {
    let mut scene = Scene::default();
    let steep = Quat::from_rotation_x(45.0_f32.to_radians());
    let slope = scene.entity("slope", Pose3D { position: steep * Vec3::NEG_Y * 0.5, rotation: steep, ..Default::default() });
    scene.world.add(slope, Collider3D { size: Vec3::new(40.0, 1.0, 120.0), ..Default::default() });
    let figure = creeper(&mut scene, 0.3);
    let mut last = middle(&scene, figure);
    for second in 0..6 {
        for _ in 0..60 {
            scene.step();
            assert!(!sleeps(&scene, figure), "it sleeps in second {second}");
        }
        let now = middle(&scene, figure);
        println!("second {second}: {} m", now.distance(last));
        assert!(now.distance(last) > 0.5, "in second {second} it slides {} m", now.distance(last));
        last = now;
    }
}

#[test]
fn whoever_falls_gains_nothing_from_it_and_no_limb_stays_bent_too_far() {
    let fall = |name: &str, push: f32, parts: Vec<RagdollPart3D>| {
        let mut scene = Scene::default();
        match name.split(' ').nth(1).unwrap() {
            "stairs" => {
                for step in 0..12 {
                    let down = Vec3::new(0.0, -0.17, -0.28) * step as f32;
                    scene.block(BlockShape::Box, Vec3::new(3.0, 0.2, 0.28), down - Vec3::Y * 0.2);
                }
                scene.block(BlockShape::Box, Vec3::new(20.0, 1.0, 20.0), Vec3::new(0.0, -3.04, -10.0));
                scene.block(BlockShape::Box, Vec3::new(3.0, 0.2, 6.0), Vec3::new(0.0, -0.2, 3.14));
            }
            "ride" => {
                scene.platform(Vec3::new(20.0, 0.4, 20.0), Vec3::ZERO);
            }
            _ => {
                scene.ground();
            }
        }
        if name.contains("wall") {
            scene.block(BlockShape::Box, Vec3::new(4.0, 3.0, 0.3), Vec3::NEG_Z * 0.6);
        }
        let figure = scene.entity("figure", at(Vec3::ZERO));
        let setup = Ragdoll3DSetup { parts, mass: 60.0, settle_strength: 0.25, settle_time: 0.5, damping: 8.0, ..pole(None, Vec3::ZERO) };
        scene.physics.set_ragdoll(figure, &setup);
        if push > 0.0 {
            scene.physics.push_ragdoll(figure, Vec3::NEG_Z * push, Some(Vec3::new(0.0, 1.3, 0.2)));
        }
        let (gain, tick) = gains(&mut scene, figure, 420);
        let mut places = vec![];
        scene.physics.ragdoll(figure, &mut places);
        let bent = |(part, place): (&RagdollPart3D, &PartPlace3D)| {
            part.parent.map_or(0.0, |parent| bent_too_far(part, places[usize::from(parent)].rotation, place.rotation))
        };
        let bent = setup.parts.iter().zip(&places).map(bent).fold(0.0, f32::max);
        let rests = scene.physics.ragdoll_rests(figure);
        println!("{name}, pushed by {push}: gains {gain} m in tick {tick}, bent {bent} degrees too far, lies still {rests}");
        gain < 0.1 && bent < 10.0 && rests
    };
    let wrong: Vec<_> = std::thread::scope(|scope| {
        let begin = |(name, push, parts)| (name, scope.spawn(move || fall(name, push, parts)));
        let all: Vec<_> = falls().into_iter().map(begin).collect();
        all.into_iter().filter_map(|(name, fall)| (!fall.join().unwrap()).then_some(name)).collect()
    });
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn a_limp_figure_falls_hangs_together_and_takes_its_character_along() {
    let mut scene = Scene::default();
    scene.ground();
    let hero = scene.character(Vec3::ZERO);
    let figure = scene.child(hero, "figure", at(Vec3::ZERO));
    for _ in 0..10 {
        scene.walk(hero, Vec3::ZERO);
    }
    scene.physics.set_ragdoll(figure, &pole(Some(hero), Vec3::ZERO));
    let mut bytes = Vec::new();
    scene.physics.encode(&mut bytes);
    let run = |scene: &mut Scene, ticks: usize| {
        for _ in 0..ticks {
            scene.walk(hero, Vec3::X * 5.0);
        }
        let mut parts = vec![];
        assert!(scene.physics.ragdoll(figure, &mut parts));
        parts
    };
    let first = run(&mut scene, 300);
    for (number, pair) in first.windows(2).enumerate() {
        let end = pair[0].position + pair[0].rotation * Vec3::NEG_Y * 0.5;
        assert!(end.distance(pair[1].position) < 0.02, "part {number} is torn off");
    }
    assert!(first.iter().all(|part| part.position.y > 0.0 && part.position.y < 0.2), "{first:?}");
    assert!(scene.physics.ragdoll_rests(figure));
    // Whatever its script wants, the character is where its figure is, on the ground.
    let feet = scene.feet(hero);
    let top = first[0].position;
    assert!(Vec3::new(feet.x - top.x, feet.y, feet.z - top.z).length() < 0.05, "{feet} below {top}");
    // Nobody runs into the character, and who shoots at the figure hits it.
    let from = top + Vec3::Y * 3.0;
    let hit = scene.physics.raycast(from, Vec3::NEG_Y, 5.0, Filter::default()).unwrap();
    assert_eq!(hit.entity, figure);
    let own = scene.physics.raycast(from, Vec3::NEG_Y, 5.0, Filter { exclude: Some(hero), ..Default::default() }).unwrap();
    assert!(own.entity != figure && own.entity != hero, "a character is not in its own way");

    // The same from a snapshot.
    let shapes = scene.physics.shapes().clone();
    scene.physics.decode(&bytes, &shapes).unwrap();
    scene.physics.write_back(&mut scene.world);
    assert_eq!(run(&mut scene, 300), first);

    scene.physics.push_ragdoll(figure, Vec3::Y * 90.0, None);
    assert!(run(&mut scene, 10)[0].position.y > 0.3, "a push throws it up");
    run(&mut scene, 200);
    scene.physics.remove_ragdoll(figure);
    assert!(!scene.physics.ragdoll(figure, &mut vec![]));
    let before = scene.position(hero);
    for _ in 0..60 {
        scene.walk(hero, Vec3::X * 5.0);
    }
    assert!(scene.position(hero).x > before.x + 3.0, "it walks again");
}

#[test]
fn a_limb_bends_further_to_the_front_than_to_the_sides() {
    // The leg hangs down, and what it hangs on is too heavy to turn along.
    for (way, most) in [(Vec3::X, 0.8), (Vec3::NEG_X, 0.8), (Vec3::Z, 0.3), (Vec3::NEG_Z, 0.3)] {
        let mut scene = Scene::default();
        scene.ground();
        let figure = scene.entity("figure", at(Vec3::ZERO));
        let mut setup = Ragdoll3DSetup { damping: 0.0, ..pole(None, Vec3::Y * 40.0) };
        setup.parts.truncate(2);
        for part in &mut setup.parts {
            part.velocity = Vec3::ZERO;
            part.bend = Bend3D::Ball { along: Vec3::NEG_Y, front: Vec3::NEG_Z, swing: 0.8, side: 0.3, twist: 0.4 };
        }
        setup.parts[0].weight = 50.0;
        setup.parts[1].spin = way * 8.0;
        scene.physics.set_ragdoll(figure, &setup);
        let (mut far, mut parts) = (0.0_f32, vec![]);
        for _ in 0..40 {
            scene.step();
            assert!(scene.physics.ragdoll(figure, &mut parts));
            far = far.max((parts[0].rotation * Vec3::Y).angle_between(parts[1].rotation * Vec3::Y));
        }
        assert!((most * 0.9..most + 0.12).contains(&far), "{far} about {way}, and the limit is {most}");
    }
}

/// The fastest that a part is, by how far it goes within a tick.
fn fastest(scene: &mut Scene, figure: EntityId, ticks: usize) -> f32 {
    let (mut before, mut now, mut most) = (vec![], vec![], 0.0_f32);
    scene.physics.ragdoll(figure, &mut before);
    for _ in 0..ticks {
        scene.step();
        assert!(scene.physics.ragdoll(figure, &mut now));
        for (a, b) in before.iter().zip(&now) {
            most = most.max(a.position.distance(b.position) / DT);
        }
        std::mem::swap(&mut before, &mut now);
    }
    most
}

#[test]
fn a_limb_that_is_bent_too_far_goes_back_slowly() {
    // As clips have them: far past the limit, and a knee that isn't quite on its axis.
    let too_far = Quat::from_rotation_x(1.6) * Quat::from_rotation_z(0.3);
    for number in [1, 2] {
        let mut scene = Scene::default();
        scene.ground();
        let figure = scene.entity("figure", at(Vec3::ZERO));
        let mut setup = pole(None, Vec3::Y * 40.0);
        for part in &mut setup.parts {
            part.velocity = Vec3::ZERO;
        }
        for at in number..3 {
            let above = &setup.parts[at - 1];
            let hangs = above.position + above.rotation * Vec3::NEG_Y * 0.5;
            setup.parts[at].position = hangs;
            setup.parts[at].rotation = too_far;
        }
        scene.physics.set_ragdoll(figure, &setup);
        // A free fall of half a second is 4.9 m/s, and the limb gets back by its two radians within a second.
        let most = fastest(&mut scene, figure, 30);
        assert!(most < 7.0, "part {number} throws the figure about at {most} m/s");
        fastest(&mut scene, figure, 60);
        let mut parts = vec![];
        scene.physics.ragdoll(figure, &mut parts);
        let turn = parts[number - 1].rotation.inverse() * parts[number].rotation;
        let bent = turn.to_scaled_axis();
        let (along, across) = (bent.z, Vec3::new(bent.x, 0.0, 0.0).length());
        match number {
            2 => assert!(across < 0.2 && along > -0.15 && along < 1.15, "the knee is still bent by {bent}"),
            _ => assert!(bent.length() < 1.1, "the limb is still bent by {bent}"),
        }
    }
}

#[test]
fn a_push_takes_all_of_a_figure_along() {
    let mut scene = Scene::default();
    scene.ground();
    let figure = scene.entity("figure", at(Vec3::ZERO));
    scene.physics.set_ragdoll(figure, &pole(None, Vec3::ZERO));
    // 2 m/s for all of it, at its upper end.
    scene.physics.push_ragdoll(figure, Vec3::X * 60.0, Some(Vec3::Y * 1.4));
    let bodies = &scene.physics.state().sim.bodies;
    let speeds: Vec<_> = bodies.iter().filter(|(_, body)| body.is_dynamic()).map(|(_, body)| (body.linvel().x, body.mass())).collect();
    let (whole, mass) = speeds.iter().fold((0.0, 0.0), |(whole, mass), (speed, own)| (whole + speed * own, mass + own));
    assert!((whole - 60.0 - 0.5 * mass).abs() < 0.01, "it gets {whole} of the push");
    let most = speeds.iter().map(|(speed, _)| *speed).fold(0.0, f32::max);
    let least = speeds.iter().map(|(speed, _)| *speed).fold(f32::MAX, f32::min);
    assert!(least > 1.0 && most > least * 1.2 && most < 5.0, "{least} to {most} m/s");
}

#[test]
fn muscles_hold_the_pose_and_give_way() {
    let bent = |tone: f32, ticks: usize| {
        let mut scene = Scene::default();
        scene.ground();
        let figure = scene.entity("figure", at(Vec3::ZERO));
        let mut setup = Ragdoll3DSetup { settle_strength: tone, settle_time: 0.5, ..pole(None, Vec3::ZERO) };
        // The upper end goes and the lower one stays, so it buckles.
        for (part, speed) in setup.parts.iter_mut().zip([1.5, 0.5, 0.0]) {
            part.velocity = Vec3::X * speed;
        }
        scene.physics.set_ragdoll(figure, &setup);
        fastest(&mut scene, figure, ticks);
        let mut parts = vec![];
        scene.physics.ragdoll(figure, &mut parts);
        parts.windows(2).map(|pair| pair[0].rotation.angle_between(pair[1].rotation)).sum::<f32>()
    };
    let (tense, loose) = (bent(1.0, 12), bent(0.0, 12));
    assert!(tense < loose * 0.5, "tense {tense}, loose {loose}");
}

/// A cliff at forty scales, with something on each. All of them have the same triangles, before a restore and after it.
#[test]
fn a_mesh_at_many_scales_is_there_once() {
    let mut scene = Scene::default();
    let hill = horizon_mesh3d::primitives::cylinder(1.0, 2.0, 96);
    let geometry = scene.key(ShapeData::Mesh {
        positions: hill.positions.iter().map(|p| p.to_array()).collect(),
        indices: hill.indices.clone().into(),
    });
    let scales: Vec<f32> = (0..40).map(|i| 0.5 + 0.05 * i as f32).collect();
    let mut crates = vec![];
    for (i, scale) in scales.iter().enumerate() {
        let place = Vec3::new(8.0 * i as f32, 0.0, 0.0);
        let id = scene.entity("hill", Pose3D { scale: Vec3::splat(*scale), ..at(place) });
        scene.world.add(id, Collider3D { shape: ColliderShape3D::Mesh, geometry: Some(geometry), ..Default::default() });
        crates.push(scene.crate_at(place + Vec3::Y * (scale + 0.6), 20.0));
    }
    let shared = |physics: &Physics3D| {
        let colliders = &physics.state().sim.colliders;
        let meshes: Vec<_> = colliders.iter().filter_map(|(_, c)| c.shape().as_shape::<crate::scaled::Scaled>()).collect();
        let first = std::sync::Arc::as_ptr(meshes[0].parts().0);
        assert!(meshes.iter().all(|mesh| std::sync::Arc::as_ptr(mesh.parts().0) == first));
        meshes.len()
    };
    (0..90).for_each(|_| scene.step());
    // One of them has the scale one, and its shape is the mesh itself.
    assert_eq!(shared(&scene.physics), 39);
    for (id, scale) in crates.iter().zip(&scales) {
        let height = scene.position(*id).y;
        assert!((height - scale - 0.5).abs() < 0.05, "the crate on the hill of {scale} is at {height}");
    }
    let mut saved = Vec::new();
    scene.physics.encode(&mut saved);
    let mut fresh = Physics3D::new();
    fresh.decode(&saved, scene.physics.shapes()).expect("it decodes");
    assert_eq!(shared(&fresh), 39);
}
