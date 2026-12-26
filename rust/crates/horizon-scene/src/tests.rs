use super::*;
use glam::Vec3;
#[derive(Default)]
struct Recorder(Vec<String>);
struct Note(&'static str);
impl Component for Note {
    fn initialize(&mut self, c: &mut Context<'_>) {
        c.resources
            .get_or_default::<Recorder>()
            .0
            .push(format!("init {}", self.0));
    }
    fn update(&mut self, c: &mut Context<'_>, _: f32) {
        c.resources
            .get_or_default::<Recorder>()
            .0
            .push(self.0.into())
    }
    fn fixed_update(&mut self, c: &mut Context<'_>, _: f32) {
        c.resources
            .get_or_default::<Recorder>()
            .0
            .push(format!("physics {}", self.0))
    }
    fn removed(&mut self, _: EntityId, r: &mut Resources) {
        r.get_or_default::<Recorder>()
            .0
            .push(format!("removed {}", self.0))
    }
    fn message(&mut self, c: &mut Context<'_>, m: &dyn Any) {
        if let Some(text) = m.downcast_ref::<String>() {
            c.resources
                .get_or_default::<Recorder>()
                .0
                .push(text.clone());
        }
    }
    fn draw(&self, ctx: &mut DrawContext<'_>) {
        ctx.frame
            .downcast_mut::<Vec<Vec2>>()
            .unwrap()
            .push(ctx.transform.position)
    }
}
fn log(w: &World) -> &[String] {
    &w.resources.get::<Recorder>().unwrap().0
}
#[test]
fn disabled_ancestor_suppresses_descendants_but_initializes() {
    let mut w = World::new();
    let a = w.spawn("a");
    let b = w.spawn_child(a, "b").unwrap();
    w.add(a, Note("root"));
    w.add(b, Note("kid"));
    w.entity_mut(a).unwrap().enabled = false;
    w.update(1.);
    assert_eq!(log(&w), ["init root", "init kid"]);
    w.entity_mut(a).unwrap().enabled = true;
    w.update(1.);
    w.fixed_update(1.);
    assert_eq!(
        &log(&w)[2..],
        ["root", "kid", "physics root", "physics kid"]
    );
    w.send(b, &"hello".to_string());
    assert_eq!(log(&w).last().unwrap(), "hello");
    w.destroy(a);
    assert_eq!(&log(&w)[7..], ["removed kid", "removed root"]);
    assert!(w.is_empty())
}
#[test]
fn old_handles_cannot_reach_recycled_slots() {
    let mut w = World::new();
    let a = w.spawn("a");
    let handle = w.add(a, Note("a")).unwrap();
    assert!(w.destroy(a));
    let b = w.spawn("b");
    assert_eq!(a.index(), b.index());
    assert_ne!(a, b);
    assert!(!w.remove(handle));
    assert!(!w.destroy(a));
    assert!(w.add(a, Note("bad")).is_none());
    let other = w.add(b, Note("b")).unwrap();
    w.update(1.);
    assert_eq!(w.component::<Note>(other).unwrap().0, "b");
    assert_eq!(w.query::<Note>().count(), 1);
    assert_eq!(log(&w), ["removed a", "init b", "b"])
}
struct RemoveOther(Option<ComponentId>);
impl Component for RemoveOther {
    fn update(&mut self, c: &mut Context<'_>, _: f32) {
        c.commands.remove(self.0.unwrap());
        c.remove_self();
        c.commands.add(c.entity, Note("new"));
    }
}
#[test]
fn queued_additions_and_removals_preserve_order() {
    let mut w = World::new();
    let a = w.spawn("a");
    let first = w.add(a, RemoveOther(None)).unwrap();
    let second = w.add(a, Note("cancelled")).unwrap();
    w.add(a, Note("third"));
    w.component_mut::<RemoveOther>(first).unwrap().0 = Some(second);
    w.update(1.);
    assert_eq!(
        log(&w),
        ["init cancelled", "init third", "removed cancelled", "third"]
    );
    w.update(1.);
    assert_eq!(&log(&w)[4..], ["init new", "third", "new"]);
}
struct AddAtInit;
impl Component for AddAtInit {
    fn initialize(&mut self, c: &mut Context<'_>) {
        c.commands.add(c.entity, Note("created"))
    }
}
#[test]
fn nested_setup_finishes_before_first_update() {
    let mut w = World::new();
    let id = w.spawn("root");
    w.add(id, AddAtInit);
    w.update(0.);
    assert_eq!(log(&w), ["init created", "created"]);
}
#[test]
fn hierarchy_composes_world_poses_and_refuses_cycles() {
    let mut w = World::new();
    let a = w.spawn("a");
    let b = w.spawn_child(a, "b").unwrap();
    let c = w.spawn_child(b, "c").unwrap();
    assert_eq!(w.set_parent(a, Some(c)), Err(HierarchyError::Cycle));
    w.entity_mut(a).unwrap().transform_mut().scale = Vec2::new(2., 3.);
    w.entity_mut(b).unwrap().transform_mut().rotation = 90.;
    w.entity_mut(c).unwrap().transform_mut().position = Vec2::X;
    w.add(c, Note("child"));
    let mut draws = Vec::<Vec2>::new();
    w.draw(&mut draws);
    assert!(draws[0].distance(Vec2::Y * 2.) < 1e-4);
    assert_eq!(draws[0], w.transform(c).unwrap().position);

    w.set_world_position(c, Vec2::splat(10.));
    assert!(w.transform(c).unwrap().position.distance(Vec2::splat(10.)) < 1e-4);
    w.set_parent(c, None).unwrap();
    w.destroy(a);
    assert!(w.contains(c));
    assert_eq!(w.roots(), &[c]);
}

#[test]
fn world_ownership_and_effective_activity_survive_reparenting() {
    struct Probe;
    impl Component for Probe {
        fn active_changed(&mut self, _: EntityId, r: &mut Resources, on: bool) {
            r.get_or_default::<Vec<bool>>().push(on);
        }
        fn removed(&mut self, _: EntityId, r: &mut Resources) {
            assert_eq!(r.get::<Vec<bool>>().unwrap().last(), Some(&false));
        }
    }
    let mut world = World::new();
    let mut other = World::new();
    let id = world.spawn("child");
    let foreign = other.spawn("parent");
    assert!(!world.destroy(foreign));
    assert_eq!(
        world.set_parent(id, Some(foreign)),
        Err(HierarchyError::MissingEntity)
    );
    let parent = world.spawn("parent");
    let component = world.add(id, Probe).unwrap();
    world.initialize_all();
    world.set_entity_enabled(parent, false);
    world.set_parent(id, Some(parent)).unwrap();
    world.set_enabled(component, false);
    world.set_entity_enabled(parent, true);
    world.set_enabled(component, true);
    world.destroy(parent);
    assert_eq!(
        world.resources.get::<Vec<bool>>().unwrap(),
        &[false, true, false]
    );
}

#[test]
fn typed_queries_keep_component_order_and_allow_disjoint_mutation() {
    struct A(i32);
    struct B(i32);
    struct C(i32);
    impl Component for A {}
    impl Component for B {}
    impl Component for C {}

    let mut world = World::new();
    let id = world.spawn("matching");
    world.add(id, A(1));
    world.add(id, A(2));
    world.add(id, B(10));
    world.add(id, B(20));
    world.add(id, C(100));
    let other = world.spawn("partial");
    world.add(other, A(3));

    let pairs: Vec<_> = world.query2::<A, B>().map(|(id, a, b)| (id, a.0, b.0)).collect();
    assert_eq!(pairs, [(id, 1, 10), (id, 1, 20), (id, 2, 10), (id, 2, 20)]);
    let triples: Vec<_> = world.query3::<A, B, C>().map(|(_, a, b, c)| a.0 + b.0 + c.0).collect();
    assert_eq!(triples, [111, 121, 112, 122]);
    world.visit_pairs_mut::<A, B>(|_, a, b| a.0 += b.0);
    assert_eq!(world.query::<A>().map(|(_, a)| a.0).collect::<Vec<_>>(), [11, 12, 3]);
}

#[test]
fn nonspatial_parent_slot_round_trips_without_disrupting_descendant_poses() {
    let mut world = World::new();
    let root = world.spawn("root");
    let group = world.spawn_child(root, "group").unwrap();
    let child = world.spawn_child(group, "child").unwrap();
    world.transform_mut(root).unwrap().position = Vec2::new(10.0, 20.0);
    world.transform_mut(child).unwrap().position = Vec2::new(3.0, 5.0);
    assert!(world.set_spatial(group, Spatial::None));
    assert_eq!(world.world_position(child), Some(Vec2::new(13.0, 25.0)));

    let codecs = SnapshotCodecs::new();
    let snapshot = world.snapshot(&codecs).unwrap();
    world.transform_mut(group).unwrap().position = Vec2::splat(100.0);
    world.restore(&snapshot, &codecs).unwrap();
    assert_eq!(world.spatial(group), Some(Spatial::None));
    assert_eq!(world.world_position(child), Some(Vec2::new(13.0, 25.0)));
    assert_eq!(world.snapshot(&codecs).unwrap(), snapshot);
}

/// A 2D world with every kind of state a snapshot holds: sheared and turned parents, an entity with
/// no pose, one that ignores its parent, a freed slot, components on, off and not set up yet, a
/// resource, and poses captured before and after a tick.
fn world_2d_for_the_fixture() -> (World, SnapshotCodecs) {
    struct Spin(f32);
    impl Component for Spin {
        fn fixed_update(&mut self, ctx: &mut Context<'_>, dt: f32) {
            ctx.transform.rotation += self.0 * dt;
            ctx.transform.position.x += 0.1;
        }
    }
    struct Score(u32);
    let mut codecs = SnapshotCodecs::new();
    codecs
        .component::<Spin>(
            "test.spin",
            |spin| Ok(spin.0.to_le_bytes().to_vec()),
            |bytes| Ok(Spin(f32::from_le_bytes(bytes.try_into().map_err(|_| "length")?))),
        )
        .unwrap()
        .resource::<Score>(
            "test.score",
            |score| Ok(score.0.to_le_bytes().to_vec()),
            |bytes| Ok(Score(u32::from_le_bytes(bytes.try_into().map_err(|_| "length")?))),
        )
        .unwrap();

    let mut world = World::new();
    world.identity = WorldIdentity(0x2D);
    world.resources.insert(Score(1234));
    let root = world.spawn("root");
    let gone = world.spawn("gone");
    let group = world.spawn_child(root, "group").unwrap();
    let hand = world.spawn_child(group, "hand").unwrap();
    let free = world.spawn_child(hand, "free").unwrap();
    let hidden = world.spawn("hidden \u{e9}");
    *world.transform_mut(root).unwrap() = Transform2D {
        position: Vec2::new(10.5, -20.25),
        rotation: 33.0,
        scale: Vec2::new(2.0, 0.5),
        size: Vec2::new(64.0, 32.0),
        origin: horizon_core::Origin::BottomLeft,
        z_offset: 0.125,
        ..Transform2D::default()
    };
    world.set_spatial(group, Spatial::None);
    world.transform_mut(hand).unwrap().position = Vec2::new(3.0, 5.0);
    world.transform_mut(free).unwrap().inherit_parent = false;
    world.entity_mut(hand).unwrap().tags = vec!["weapon".into(), "sharp".into()];
    world.entity_mut(hidden).unwrap().visible = false;
    world.add(root, Spin(90.0));
    let off = world.add(hand, Spin(-45.0)).unwrap();
    world.add(hidden, Spin(7.5));
    world.capture_transforms();
    world.destroy(gone);
    world.fixed_update(1.0 / 60.0);
    world.capture_transforms();
    world.set_enabled(off, false);
    world.fixed_update(1.0 / 60.0);
    world.set_entity_enabled(hidden, false);
    // Added after the last pass, so it still waits to be set up.
    world.add(free, Spin(1.0));
    (world, codecs)
}

/// Recorded with release 14, in which an entity has several tags. It is only recorded again when the magic of the format changes,
/// with `HORIZON_WRITE_FIXTURES=1`.
const WORLD_2D: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/world2d_v2.bin");

fn recorded_2d() -> Vec<u8> {
    std::fs::read(WORLD_2D).expect("the recorded world")
}

#[test]
fn world_2d_snapshot_is_byte_identical() {
    let (world, codecs) = world_2d_for_the_fixture();
    let snapshot = world.snapshot(&codecs).unwrap();
    if std::env::var_os("HORIZON_WRITE_FIXTURES").is_some() {
        std::fs::write(WORLD_2D, snapshot.as_bytes()).unwrap();
    }
    assert!(snapshot.as_bytes() == recorded_2d());
}

/// The format of release 13, with one tag for an entity, is told apart and not misread.
#[test]
fn a_snapshot_of_the_format_before_is_refused() {
    let mut before = recorded_2d();
    before[..8].copy_from_slice(b"HZWSNAP1");
    let said = WorldSnapshot::from_bytes(before).err().expect("a refusal").to_string();
    assert!(said.contains("invalid snapshot magic"), "{said}");
}

#[test]
fn a_recorded_snapshot_still_reads() {
    let (made, codecs) = world_2d_for_the_fixture();
    let recorded = WorldSnapshot::from_bytes(recorded_2d()).unwrap();
    let mut world = World::new();
    world.identity = WorldIdentity(0x2D);
    world.restore(&recorded, &codecs).unwrap();
    assert_eq!(world.len(), made.len());
    for (id, entity) in made.iter() {
        assert_eq!(world.entity(id).unwrap().name, entity.name);
        assert_eq!(world.spatial(id), made.spatial(id));
        assert_eq!(world.transform(id), made.transform(id));
        assert_eq!(world.interpolated_transform(id, 0.25), made.interpolated_transform(id, 0.25));
    }
    // A restore leaves the order of the hierarchy to be worked out again, which the snapshot notes.
    world.prepare();
    assert!(world.snapshot(&codecs).unwrap() == recorded);
}

#[test]
fn a_2d_entity_takes_no_more_memory_than_before() {
    assert_eq!(size_of::<Transform2D>(), 40);
    assert_eq!(size_of::<Pose>(), 40);
    if size_of::<usize>() == 8 {
        assert_eq!((size_of::<Entity>(), size_of::<Slot>()), (208, 312));
    }
}

fn pose_3d(position: [f32; 3], euler: [f32; 3], scale: [f32; 3]) -> Transform3D {
    Transform3D {
        position: position.into(),
        rotation: Transform3D::rotation_from_euler(euler.into()),
        scale: scale.into(),
    }
}

fn spawn_3d(world: &mut World, parent: Option<EntityId>, name: &str, pose: Transform3D) -> EntityId {
    let id = world.spawn(name);
    world.set_parent(id, parent).unwrap();
    assert!(world.set_spatial(id, Spatial::D3(pose)));
    id
}

#[test]
fn parent_shear_survives_in_world_matrix() {
    let mut world = World::new();
    let parent = pose_3d([1.0, 2.0, 3.0], [0.0; 3], [4.0, 1.0, 1.0]);
    let child = pose_3d([1.0, 0.0, 0.0], [0.0, 45.0, 0.0], [1.0; 3]);
    let root = spawn_3d(&mut world, None, "root", parent);
    // Neither an entity with no pose nor a 2D one stands between a 3D child and its 3D ancestor.
    let group = world.spawn_child(root, "group").unwrap();
    world.set_spatial(group, Spatial::None);
    let flat = world.spawn_child(group, "flat").unwrap();
    world.transform_mut(flat).unwrap().position = Vec2::splat(50.0);
    let id = spawn_3d(&mut world, Some(flat), "child", child);

    let matrix = world.world_matrix(id).unwrap();
    assert_eq!(matrix, parent.matrix() * child.matrix());
    assert_eq!(world.resolved(id), Some(Resolved::D3(matrix)));
    assert_eq!(world.world_matrix(group), Some(parent.matrix()));
    assert!(matrix.translation.abs_diff_eq(Vec3::new(5.0, 2.0, 3.0), 1e-5));
    // Turned by 45 degrees and stretched along X, the child's X and Z axes are no longer square.
    let (x, z) = (matrix.matrix3.x_axis, matrix.matrix3.z_axis);
    let half = std::f32::consts::FRAC_1_SQRT_2;
    assert!(x.abs_diff_eq(Vec3::new(4.0 * half, 0.0, -half), 1e-5), "{x}");
    assert!((x.dot(z) - 7.5).abs() < 1e-4, "{}", x.dot(z));
    // No position, rotation and scale can say that, and nothing pretends one could.
    assert_eq!(Transform3D::from_matrix(matrix), None);
    let other = spawn_3d(&mut world, None, "other", Transform3D::default());
    assert!(!world.set_world_matrix(other, matrix));
    assert_eq!(world.spatial(other), Some(Spatial::D3(Transform3D::default())));
}

#[test]
fn d3_pose_round_trips() {
    let mut world = World::new();
    let root = spawn_3d(&mut world, None, "root", pose_3d([0.1, -0.0, 1e-20], [10.0, 200.0, -30.0], [1.0, 2.0, -3.0]));
    let flat = world.spawn_child(root, "flat").unwrap();
    let child = spawn_3d(&mut world, Some(flat), "child", Transform3D::at(Vec3::new(7.0, 8.0, 9.0)));
    world.capture_transforms();
    let codecs = SnapshotCodecs::new();
    let snapshot = world.snapshot(&codecs).unwrap();
    assert_eq!(&snapshot.as_bytes()[8..12], &2_u32.to_le_bytes());

    // The pose is 40 bytes: position, rotation as x, y, z, w, and scale.
    let Some(Spatial::D3(pose)) = world.spatial(root) else { panic!("not in 3D") };
    let bytes: Vec<u8> = [pose.position.to_array().as_slice(), &pose.rotation.to_array(), &pose.scale.to_array()]
        .concat()
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    assert_eq!(bytes.len(), 40);
    assert_eq!(snapshot.as_bytes().windows(40).filter(|window| **window == bytes).count(), 1);

    let before = [root, flat, child].map(|id| (world.spatial(id), world.world_matrix(id)));
    world.set_spatial(root, Spatial::D3(Transform3D::default()));
    world.set_spatial(child, Spatial::None);
    world.restore(&snapshot, &codecs).unwrap();
    assert_eq!([root, flat, child].map(|id| (world.spatial(id), world.world_matrix(id))), before);
    assert_eq!(world.snapshot(&codecs).unwrap(), snapshot);
    // What was captured before is no part of it: a frame shows the restored pose.
    assert_eq!(world.interpolated_matrix(child, 0.0), world.world_matrix(child));

    // Version 1 had no 3D, and version 3 is not known.
    for version in [1_u32, 3] {
        let mut other = snapshot.as_bytes().to_vec();
        other[8..12].copy_from_slice(&version.to_le_bytes());
        let refused = WorldSnapshot::from_bytes(other).and_then(|snapshot| world.restore(&snapshot, &codecs));
        assert!(matches!(refused, Err(SnapshotError::CorruptData(_))), "{refused:?}");
    }
    // Once the last 3D entity is gone the world is written as it always was.
    world.destroy(root);
    assert_eq!(&world.snapshot(&codecs).unwrap().as_bytes()[8..12], &1_u32.to_le_bytes());
}

#[test]
fn frames_blend_3d_poses_the_short_way() {
    let mut world = World::new();
    let arm = spawn_3d(&mut world, None, "arm", pose_3d([0.0; 3], [0.0, 170.0, 0.0], [1.0; 3]));
    let hand = spawn_3d(&mut world, Some(arm), "hand", Transform3D::at(-Vec3::Z));
    let at = |world: &World, alpha| world.interpolated_matrix(hand, alpha).unwrap().translation;
    let place = |yaw: f32| Transform3D::rotation_from_euler(Vec3::Y * yaw) * -Vec3::Z;
    world.capture_transforms();
    let pose = world.entity_mut(arm).unwrap().transform3d_mut().unwrap();
    pose.rotation = Transform3D::rotation_from_euler(Vec3::Y * -170.0);
    assert!(at(&world, 1.0).abs_diff_eq(place(170.0), 1e-5), "not captured yet");
    world.capture_transforms();
    // Over the back in 20 degrees, not round the front in 340, and on the arc all the way.
    for (alpha, yaw) in [(0.0, 170.0), (0.5, 180.0), (1.0, 190.0)] {
        assert!(at(&world, alpha).abs_diff_eq(place(yaw), 1e-5), "{alpha}: {}", at(&world, alpha));
    }
    assert_eq!(world.interpolated_matrix(hand, 1.0), world.world_matrix(hand));

    world.entity_mut(arm).unwrap().transform3d_mut().unwrap().position = Vec3::X * 100.0;
    assert!(world.snap(arm));
    world.capture_transforms();
    assert_eq!(world.interpolated_matrix(hand, 0.0), world.world_matrix(hand));
}

#[test]
fn a_component_moves_a_3d_entity_and_2d_code_leaves_it_alone() {
    struct Mover;
    impl Component for Mover {
        fn update(&mut self, ctx: &mut Context<'_>, _: f32) {
            // As a 2D component does. It must not turn the entity into a 2D one.
            ctx.transform.position = Vec2::splat(9.0);
            if let Some(pose) = &mut ctx.transform3d {
                pose.position.y += 1.0;
            }
            let matrix = ctx.world_matrix();
            ctx.resources.insert(matrix);
        }
    }
    let mut world = World::new();
    let root = spawn_3d(&mut world, None, "root", pose_3d([1.0, 0.0, 0.0], [0.0, 90.0, 0.0], [2.0; 3]));
    let id = spawn_3d(&mut world, Some(root), "id", Transform3D::at(Vec3::Z));
    world.add(id, Mover);
    world.update(0.1);
    assert_eq!(world.spatial(id), Some(Spatial::D3(Transform3D::at(Vec3::new(0.0, 1.0, 1.0)))));
    assert_eq!(world.resources.get::<Option<Affine3>>(), Some(&world.world_matrix(id)));

    world.transform_mut(id).unwrap().position = Vec2::ONE;
    assert_eq!(*world.transform_mut(id).unwrap(), Transform2D::default());
    assert_eq!(*world.entity(id).unwrap().transform(), Transform2D::default());
    assert!(!world.set_world_position(id, Vec2::ONE));
    assert_eq!(world.spatial(id), Some(Spatial::D3(Transform3D::at(Vec3::new(0.0, 1.0, 1.0)))));

    // A 2D entity has no 3D pose to give, and one with no pose gets one.
    let flat = world.spawn("flat");
    assert!(world.entity_mut(flat).unwrap().transform3d_mut().is_none());
    world.set_spatial(flat, Spatial::None);
    assert!(world.entity_mut(flat).unwrap().transform3d_mut().is_some());
}

#[test]
fn a_3d_entity_goes_to_a_place_in_the_world() {
    let mut world = World::new();
    let root = spawn_3d(&mut world, None, "root", pose_3d([5.0, 6.0, 7.0], [20.0, 30.0, 40.0], [2.0; 3]));
    let id = spawn_3d(&mut world, Some(root), "id", Transform3D::default());
    let wanted = pose_3d([-1.0, 2.0, -3.0], [-80.0, 10.0, 5.0], [1.0, 3.0, 0.5]).matrix();
    assert!(world.set_world_matrix(id, wanted));
    assert!(world.world_matrix(id).unwrap().abs_diff_eq(wanted, 1e-4));
    // Nothing under a flattened parent can be put anywhere.
    world.entity_mut(root).unwrap().transform3d_mut().unwrap().scale.y = 0.0;
    assert!(!world.set_world_matrix(id, wanted));
}

#[test]
fn euler_angles_are_pitch_yaw_roll() {
    let turn = |euler: [f32; 3], v: Vec3| Transform3D::rotation_from_euler(euler.into()) * v;
    // Looking down, looking left, and leaning left.
    assert!(turn([-90.0, 0.0, 0.0], -Vec3::Z).abs_diff_eq(-Vec3::Y, 1e-6));
    assert!(turn([0.0, 90.0, 0.0], -Vec3::Z).abs_diff_eq(-Vec3::X, 1e-6));
    assert!(turn([0.0, 0.0, 90.0], Vec3::X).abs_diff_eq(Vec3::Y, 1e-6));
    // Roll first, then pitch, then yaw, when seen from the world.
    assert!(turn([-90.0, 90.0, 0.0], Vec3::Y).abs_diff_eq(-Vec3::X, 1e-6));
    let euler = pose_3d([0.0; 3], [-38.0, 132.0, 12.0], [1.0; 3]).euler();
    assert!(euler.abs_diff_eq(Vec3::new(-38.0, 132.0, 12.0), 1e-4), "{euler}");
}

#[test]
fn a_world_says_which_entities_may_have_changed() {
    struct Moves(bool);
    impl Component for Moves {
        fn stays_as_it_is(&self) -> bool {
            !self.0
        }
        fn update(&mut self, ctx: &mut Context<'_>, _: f32) {
            ctx.transform.position.x += f32::from(u8::from(self.0));
        }
    }
    let mut world = World::new();
    let [still, moving, child] = ["still", "moving", "child"].map(|name| world.spawn(name));
    world.set_parent(child, Some(still)).unwrap();
    let part = world.add(still, Moves(false)).unwrap();
    world.add(moving, Moves(true)).unwrap();
    world.update(0.1);
    // Which of the three did it say changed while `act` ran?
    let mut during = |act: &mut dyn FnMut(&mut World)| {
        let before = [still, moving, child].map(|id| world.changed(id));
        act(&mut world);
        let after = [still, moving, child].map(|id| world.changed(id));
        std::array::from_fn::<_, 3, _>(|at| before[at] != after[at])
    };
    assert_eq!(during(&mut |_| {}), [false; 3]);
    assert_eq!(during(&mut |world| world.update(0.1)), [false, true, false]);
    // A capture only keeps where everything is, in 2D and in 3D.
    assert_eq!(during(&mut |world| world.capture_transforms()), [false; 3]);
    assert_eq!(during(&mut |world| assert!(world.set_spatial(child, Spatial::D3(Transform3D::default())))), [
        false, false, true
    ]);
    assert_eq!(during(&mut |world| (0..3).for_each(|_| world.capture_transforms())), [false; 3]);
    assert_eq!(during(&mut |world| world.entity_mut(child).unwrap().tags = vec!["new".into()]), [false, false, true]);
    assert_eq!(during(&mut |world| world.get_mut::<Moves>(still).unwrap().0 = false), [true, false, false]);
    assert_eq!(during(&mut |world| assert!(world.set_enabled(part, false))), [true, false, false]);
    // What is below is off as well.
    assert_eq!(during(&mut |world| assert!(world.set_entity_enabled(still, false))), [true, false, true]);
    assert_eq!(during(&mut |world| assert!(world.remove(part))), [true, false, false]);
    assert_eq!(during(&mut |world| assert!(world.destroy(moving))), [false, true, false]);
    assert_eq!(world.changed(moving), None);

    let codecs = SnapshotCodecs::default();
    let kept = world.snapshot(&codecs).unwrap();
    let before = world.changed(child);
    world.restore(&kept, &codecs).unwrap();
    assert_ne!(world.changed(child), before);
    assert_eq!(world.snapshot(&codecs).unwrap().as_bytes(), kept.as_bytes());
}

/// xorshift64*
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as usize % end
    }
}

struct Thing(usize);
impl Component for Thing {
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

#[test]
fn the_list_of_changes_has_everything_that_is_different() {
    /// What a frame could show of a slot by itself.
    fn look(world: &World, slot: usize) -> String {
        let Some((id, entity)) = world.entity_in(slot) else { return "nobody".into() };
        // Its own pose is what is left of its matrix without that of its parent.
        let pose = [0.0, 0.3, 1.0].map(|alpha| match &entity.spatial {
            Pose::D3(pose) => Some(pose.at(alpha)),
            _ => None,
        });
        let things: Vec<_> = entity.component_infos().map(|info| (info.id, world.component::<Thing>(info.id).unwrap().0)).collect();
        let on = (entity.enabled, entity.visible, entity.parent(), entity.children());
        format!("{id:?} {pose:?} {things:?} {on:?} {:?}", entity.component_infos().map(|info| info.enabled).collect::<Vec<_>>())
    }

    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let mut world = World::new();
    let codecs = SnapshotCodecs::default();
    let empty = world.snapshot(&codecs).unwrap();
    let (mut often, mut seldom) = (SeenChanges::default(), SeenChanges::default());
    assert!(world.changes_since(&mut often).is_none(), "who comes for the first time knows nothing");
    assert!(world.changes_since(&mut seldom).is_none());
    let mut frames: Vec<Vec<String>> = vec![vec![]; 2];
    let mut alive: Vec<EntityId> = vec![];
    let (mut listed, mut unknown) = (0, 0);
    for step in 0..4_000 {
        for _ in 0..random.below(4) {
            if alive.is_empty() || (alive.len() < 60 && random.below(4) == 0) {
                let id = world.spawn("thing");
                if random.below(4) > 0 {
                    world.set_spatial(id, Spatial::D3(Transform3D::default()));
                }
                alive.push(id);
            }
            let id = alive[random.below(alive.len())];
            let other = alive[random.below(alive.len())];
            let part = world.entity(id).unwrap().component_ids().next();
            match (random.below(12), part) {
                (0..=3, _) => {
                    if let Some(pose) = world.entity_mut(id).unwrap().transform3d_mut() {
                        pose.position.x = random.below(3) as f32;
                    }
                }
                (4, _) => drop(world.set_parent(id, Some(other).filter(|_| random.0 % 4 > 0))),
                (5, _) => drop(world.reorder_child(id, random.below(3))),
                (6, _) => drop(world.snap(id)),
                (7, _) => drop(world.set_entity_enabled(id, random.0 % 3 > 0)),
                (8, _) => world.entity_mut(id).unwrap().visible ^= true,
                (9, None) => drop(world.add(id, Thing(step))),
                (9, Some(part)) => drop(world.set_enabled(part, random.0 % 2 == 0)),
                (10, Some(part)) => drop(world.remove(part)),
                (11, _) if random.0 % 3 == 0 => {
                    world.destroy(id);
                    alive.retain(|id| world.contains(*id));
                }
                (_, _) => {
                    if let Some(thing) = world.get_mut::<Thing>(id) {
                        thing.0 = step;
                    }
                }
            }
        }
        if random.below(2) == 0 {
            world.fixed_update(0.1);
            world.capture_transforms();
        }
        if step == 2_000 {
            world.restore(&empty, &codecs).unwrap();
            alive.clear();
        }
        let readers = [(0, &mut often), (1, &mut seldom)];
        for (at, seen) in readers.into_iter().take(if step % 50 == 0 { 2 } else { 1 }) {
            let now: Vec<_> = (0..world.slots.len()).map(|slot| look(&world, slot)).collect();
            let before = std::mem::replace(&mut frames[at], now);
            let Some(changes) = world.changes_since(seen) else {
                unknown += usize::from(at == 0);
                continue;
            };
            let changes: Vec<_> = changes.collect();
            let mut once = changes.clone();
            once.sort_unstable();
            once.dedup();
            assert_eq!(once.len(), changes.len(), "each of them once");
            for (slot, now) in frames[at].iter().enumerate() {
                assert!(before.get(slot) == Some(now) || changes.contains(&slot), "step {step}: {now}");
            }
            listed += changes.len();
        }
    }
    assert_eq!(unknown, 1, "only a snapshot takes the list from who reads it in every step");
    assert!(listed > 4_000);
}

#[test]
fn who_stands_still_is_not_in_the_list() {
    let mut world = World::new();
    let ids: Vec<_> = (0..1_000)
        .map(|_| {
            let id = world.spawn("tree");
            world.set_spatial(id, Spatial::D3(Transform3D::default()));
            world.add(id, Thing(0));
            id
        })
        .collect();
    let mut seen = SeenChanges::default();
    let mut tick = |world: &mut World| -> Option<Vec<usize>> {
        world.fixed_update(0.1);
        world.capture_transforms();
        world.update(0.1);
        world.changes_since(&mut seen).map(Iterator::collect)
    };
    assert_eq!(tick(&mut world), None);
    assert_eq!(tick(&mut world), Some(vec![]));
    world.entity_mut(ids[7]).unwrap().transform3d_mut().unwrap().position.x = 1.0;
    assert_eq!(tick(&mut world), Some(vec![7]));
    assert!(world.is_between_poses(ids[7]) && !world.is_between_poses(ids[8]));
    // It has arrived, and frames stop blending.
    assert_eq!(tick(&mut world), Some(vec![7]));
    assert!(!world.is_between_poses(ids[7]));
    assert_eq!(tick(&mut world), Some(vec![]));
}

/// Run it in release, on a quiet PC:
/// `cargo test --release -p horizon-scene --lib what_the_passes_cost -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn what_the_passes_cost() {
    struct Still;
    impl Component for Still {
        fn stays_as_it_is(&self) -> bool {
            true
        }
    }
    struct Moves;
    impl Component for Moves {
        fn fixed_update(&mut self, ctx: &mut Context<'_>, dt: f32) {
            match ctx.transform3d.as_deref_mut() {
                Some(pose) => pose.position.x += dt,
                None => ctx.transform.position.x += dt,
            }
        }
    }
    /// Has something to do in every pass.
    struct Busy(f32);
    impl Component for Busy {
        fn update(&mut self, _: &mut Context<'_>, dt: f32) {
            self.0 += dt;
        }
        fn fixed_update(&mut self, ctx: &mut Context<'_>, dt: f32) {
            Moves.fixed_update(ctx, dt);
        }
        fn draw(&self, ctx: &mut DrawContext<'_>) {
            std::hint::black_box(ctx.transform);
        }
    }
    for (kind, spatial) in
        [("2D", Spatial::D2(Transform2D::default())), ("3D", Spatial::D3(Transform3D::default()))]
    {
        for (moving, busy) in [(0, false), (1000, false), (100_000, false), (100_000, true)] {
            let mut world = World::new();
            let mut group = None;
            for i in 0..100_000 {
                let id = world.spawn("thing");
                world.set_spatial(id, spatial);
                if i % 10 == 0 {
                    group = Some(id);
                } else {
                    world.set_parent(id, group).unwrap();
                }
                world.add(id, Still).unwrap();
                if busy {
                    world.add(id, Busy(0.0)).unwrap();
                } else if i < moving {
                    world.add(id, Moves).unwrap();
                }
            }
            type Pass = fn(&mut World);
            let passes: [(&str, Pass); 4] = [
                ("update", |world| world.update(0.01)),
                ("fixed_update", |world| world.fixed_update(0.01)),
                ("capture", World::capture_transforms),
                ("draw", |world| world.draw_interpolated(&mut (), 0.5)),
            ];
            let mut times = [(); 4].map(|_| vec![]);
            for _ in 0..40 {
                for ((_, pass), times) in passes.iter().zip(&mut times) {
                    let start = std::time::Instant::now();
                    pass(&mut world);
                    times.push(start.elapsed().as_secs_f64() * 1e3);
                }
            }
            print!("{kind}, {moving:6} of 100000 move{}:", if busy { " and work" } else { "" });
            for ((name, _), mut times) in passes.iter().zip(times) {
                times.sort_by(f64::total_cmp);
                print!("  {name} {:.2} ms", times[times.len() / 2]);
            }
            println!();
        }
    }
}
