//! A frame only looks at what has changed. That it leaves nothing out is seen beside a second extraction of the same world,
//! which looks at everything in every frame.

use std::collections::BTreeMap;

use bytemuck::Zeroable;

use super::*;
use crate::render3d::nanite::MeshAsset;
use crate::scene::{SnapshotCodecs, Spatial, Transform3D, WorldSnapshot};

/// xorshift64*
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
}

/// Has a library and a renderer of its own, so that nothing of the other one helps it.
struct Side {
    extractor: Extractor3D,
    shelf: Arc<Mutex<Shelf>>,
    renderer: FakeRenderer,
    /// Every mesh that was ever sent, by its handle.
    meshes: BTreeMap<u32, Arc<dyn MeshAsset>>,
    held: Option<WorldFrame3D>,
    /// Of the frame before.
    instances: Vec<GpuInstance>,
}

impl Side {
    fn new() -> Self {
        let shelf = Arc::new(Mutex::new(Shelf { tree: true, ..Default::default() }));
        let mut extractor = Extractor3D::default();
        extractor.set_library(Some(&Meshes3D::shared(shelf.clone())));
        extractor.share_parts(true);
        let renderer = FakeRenderer::default();
        Self { extractor, shelf, renderer, meshes: BTreeMap::new(), held: None, instances: vec![] }
    }

    /// Everything that can be seen of a frame, without the places that things have in lists. By entity, so that a
    /// difference has a name.
    fn look(&mut self, world: &World, frame: &WorldFrame3D) -> BTreeMap<String, Vec<String>> {
        self.meshes.extend(frame.meshes.iter().map(|(handle, mesh)| (handle.0, mesh.clone())));
        let mut seen: BTreeMap<String, Vec<String>> = BTreeMap::new();
        // Not compared with the other side, where the same thing may have moved to another place in a list.
        let before = self.instances.iter().copied().chain(std::iter::repeat(GpuInstance::zeroed()));
        let is_marked = |(now, old): (&GpuInstance, GpuInstance)| GpuInstance { user: now.user, ..old } == *now;
        assert!(!frame.only_marks || frame.instances.iter().zip(before).all(is_marked));
        self.instances.clone_from(&frame.instances);
        for instance in frame.instances.iter().filter(|i| i.flags & INSTANCE_VISIBLE != 0) {
            let header = self.meshes[&instance.mesh].header();
            let first = instance.material_base as usize;
            let runs = &frame.instance_materials[first..first + (header.material_slot_count as usize).max(1)];
            let materials: Vec<_> = runs.iter().map(|at| frame.materials[*at as usize]).collect();
            // A part says there which place the whole has.
            let user = if instance.flags & (INSTANCE_PART | INSTANCE_WHOLE) == INSTANCE_PART { 0 } else { instance.user };
            let pose = (instance.world, instance.prev_world, instance.max_scale);
            let look =
                (instance.flags, instance.tint, user, header.bounds_min, header.bounds_max, header.cluster_count);
            let run = instance.pose as usize;
            let run = if run == 0 { 0..0 } else { run..run + 2 + frame.instances[run].user as usize };
            let bones: Vec<_> = frame.instances[run].iter().map(|bone| (bone.world, bone.prev_world)).collect();
            seen.entry(format!("entity {}", instance.entity))
                .or_default()
                .push(format!("{pose:?} {look:?} {materials:?} {bones:?}"));
        }
        seen.values_mut().for_each(|parts| parts.sort_unstable());
        let views: Vec<_> = frame.views.iter().map(|view| (view.camera, view.previous, view.cut)).collect();
        let bounds: Vec<_> = world.iter().map(|(id, _)| self.extractor.bounds(id)).collect();
        let shelf = self.shelf.lock().unwrap();
        // In whichever order the walk came by them.
        let mut cut: Vec<_> = shelf.replaced.iter().map(|keep| format!("{keep:?}")).collect();
        cut.sort_unstable();
        for (name, what) in [
            ("lights", format!("{:?}", frame.lights)),
            ("probes", format!("{:?} {:?}", frame.probes, frame.light_probes)),
            ("surroundings", format!("{:?}", frame.environment)),
            ("views", format!("{views:?} {:?}", self.extractor.active_camera(world))),
            ("grass", format!("{:?}", self.extractor.grass())),
            ("bounds", format!("{bounds:?}")),
            ("meshes that somebody holds", format!("{}", shelf.tickets.iter().flatten().count())),
            ("blocks that were cut again", format!("{cut:?}")),
        ] {
            seen.insert(name.into(), vec![what]);
        }
        seen
    }
}

struct Twins {
    world: World,
    /// The second one looks at everything.
    sides: [Side; 2],
    codecs: SnapshotCodecs,
    kept: Option<WorldSnapshot>,
    visited: [usize; 2],
}

impl Twins {
    fn new() -> Self {
        let mut codecs = SnapshotCodecs::default();
        register_snapshot_codecs(&mut codecs).unwrap();
        Self { world: World::new(), sides: [Side::new(), Side::new()], codecs, kept: None, visited: [0; 2] }
    }

    fn frame(&mut self, alpha: f32, is_drawn: bool, stays: bool, step: usize) {
        let [quick, thorough] = &mut self.sides;
        thorough.extractor.look_at_everything();
        let seen = [quick, thorough].map(|side| {
            let frame = side.extractor.extract(&self.world, alpha, &[ViewRequest3D::default()]);
            let seen = side.look(&self.world, &frame);
            if is_drawn {
                side.renderer.draw(&frame);
                assert_eq!(
                    side.renderer.instances, frame.instances,
                    "step {step}: the renderer has what the scene has"
                );
            }
            side.held = Some(frame).filter(|_| stays);
            seen
        });
        for (visited, side) in self.visited.iter_mut().zip(&self.sides) {
            *visited += side.extractor.visited();
        }
        for name in seen[0].keys().chain(seen[1].keys()) {
            assert_eq!(seen[0].get(name), seen[1].get(name), "step {step}: {name}");
        }
    }

    fn spawn(&mut self, random: &mut Random) -> EntityId {
        let id = self.world.spawn("thing");
        if random.once_in(8) {
            return id;
        }
        self.world.set_spatial(id, Spatial::D3(Transform3D::at(Vec3::X * random.below(9) as f32)));
        self.equip(id, random);
        id
    }

    fn equip(&mut self, id: EntityId, random: &mut Random) {
        let world = &mut self.world;
        match random.below(12) {
            0..=3 => drop(world.add(id, mesh(random))),
            4..=6 => drop(world.add(id, block(random))),
            7 => drop(world.add(id, OmniLight3D { range: random.below(5) as f32, ..Default::default() })),
            8 => drop(world.add(id, DirectionalLight3D { illuminance: random.below(5) as f32, ..Default::default() })),
            9 => drop(world.add(id, ReflectionProbe3D::default())),
            10 => drop(world.add(id, Environment3D { fog: EnvironmentFog3D { density: random.below(5) as f32, ..Default::default() }, ..Default::default() })),
            _ => drop(world.add(id, Camera3D { active: random.once_in(2), ..Default::default() })),
        }
    }

    /// One thing that somebody could do between two frames.
    fn change(&mut self, random: &mut Random) {
        let alive: Vec<_> = self.world.iter().map(|(id, _)| id).collect();
        if alive.len() < 12 || (alive.len() < 40 && random.once_in(5)) {
            let id = self.spawn(random);
            if random.once_in(2) && !alive.is_empty() {
                self.world.set_parent(id, Some(alive[random.below(alive.len())])).unwrap();
            }
            return;
        }
        let [id, other] = [(); 2].map(|_| alive[random.below(alive.len())]);
        let parts: Vec<_> = self.world.entity(id).unwrap().component_ids().collect();
        let part = parts.get(random.below(parts.len().max(1))).copied();
        let world = &mut self.world;
        match random.below(27) {
            0..=4 => {
                if let Some(pose) = world.entity_mut(id).unwrap().transform3d_mut() {
                    match random.below(4) {
                        0 => pose.rotation = Quat::from_rotation_y(random.below(4) as f32),
                        1 => pose.scale = Vec3::new(1.0, random.below(3) as f32 - 1.0, 2.0),
                        _ => pose.position = Vec3::new(random.below(5) as f32, random.below(5) as f32, 0.0),
                    }
                }
            }
            5 => drop(world.snap(id)),
            6 | 7 => drop(world.set_parent(id, Some(other).filter(|_| random.below(3) > 0))),
            8 => drop(world.reorder_child(id, random.below(3))),
            9 => world.entity_mut(id).unwrap().visible ^= true,
            10 => drop(world.set_entity_enabled(id, random.below(3) > 0)),
            // Without anybody being told.
            11 => world.entity_mut(id).unwrap().enabled ^= true,
            12 if random.once_in(3) => drop(world.destroy(id)),
            13 => {
                let Some(part) = part else { return };
                let on = !world.is_enabled(part).unwrap();
                world.set_enabled(part, on);
            }
            14 => drop(part.map(|part| world.remove(part))),
            15 => drop(part.map(|part| world.move_component(part, other))),
            // Another one of the same kind in its place, which is what an editor does.
            16 => {
                if let Some(old) = world.get::<Mesh3D>(id).cloned() {
                    world.remove(part.unwrap());
                    world.add(id, old);
                }
            }
            17 => {
                let new = mesh(random);
                if let Some(old) = world.get_mut::<Mesh3D>(id) {
                    *old = new;
                }
            }
            18 | 19 => {
                let new = block(random);
                if let Some(old) = world.get_mut::<PrototypeBlock3D>(id) {
                    *old = new;
                }
            }
            20 => {
                let slot = ["", "left", "right"][random.below(3)].into();
                let map = AssetPath::new(["", "bark.png"][random.below(2)]);
                let roughness = random.below(3) as f32 * 0.5;
                world.add(id, Material3D { slot, roughness, maps: MaterialMaps3D { base_color: map, ..Default::default() }, ..Default::default() });
            }
            21 => {
                if let Some(old) = world.get_mut::<Material3D>(id) {
                    old.metallic = random.below(3) as f32 * 0.5;
                }
            }
            22 => {
                if let Some(old) = world.get_mut::<Camera3D>(id) {
                    old.active ^= true;
                }
            }
            23 => drop(world.add(id, Animator3D::new(["reach", "swim"][random.below(2)]))),
            24 => {
                if let Some(old) = world.get_mut::<Animator3D>(id) {
                    match random.below(4) {
                        0 => old.stop(),
                        1 => old.play("reach", random.below(3) as f32 * 0.1),
                        2 => old.set_time(random.below(4) as f32),
                        _ => old.looping ^= true,
                    }
                }
            }
            _ => self.equip(id, random),
        }
    }

    /// What a world doesn't know of.
    fn change_from_outside(&mut self, random: &mut Random) {
        let alive: Vec<_> = self.world.iter().map(|(id, _)| id).collect();
        let what = random.below(8);
        let some: Vec<_> =
            (0..random.below(4)).filter_map(|_| alive.get(random.below(alive.len().max(1))).copied()).collect();
        for side in &mut self.sides {
            let mut shelf = side.shelf.lock().unwrap();
            match what {
                0 | 1 => shelf.slow ^= true,
                2 => {
                    shelf.edition += 1;
                    let edition = shelf.edition;
                    let mut mesh = fixtures::three_levels();
                    mesh.rig = Some(some.len()).filter(|bones| *bones > 0).map(|bones| Arc::new(bones::rig(bones)));
                    shelf.files.insert(edition, ready(Arc::new(mesh)));
                }
                _ => {}
            }
            drop(shelf);
            match what {
                3 | 4 => side.extractor.mark(some.iter().copied()),
                5 => side.extractor.cut(),
                6 => side.extractor.share_parts(some.len() < 3),
                7 if some.len() == 3 => {
                    // A library that has nothing yet.
                    side.shelf = Arc::new(Mutex::new(Shelf { tree: true, ..Default::default() }));
                    side.extractor.set_library(Some(&Meshes3D::shared(side.shelf.clone())));
                }
                _ => {}
            }
        }
        if what == 7 && some.len() < 2 {
            match self.kept.take() {
                Some(kept) => self.world.restore(&kept, &self.codecs).unwrap(),
                None => self.kept = Some(self.world.snapshot(&self.codecs).unwrap()),
            }
        }
    }
}

fn mesh(random: &mut Random) -> Mesh3D {
    let asset = AssetPath::new(["sheet.glb", "tree.glb", "missing.glb", ""][random.below(4).min(random.below(4))]);
    Mesh3D {
        asset,
        cast_shadows: [CastShadows3D::On, CastShadows3D::Off, CastShadows3D::Only][random.below(3)],
        lod_bias: random.below(3) as f32 - 1.0,
        ..Default::default()
    }
}

fn block(random: &mut Random) -> PrototypeBlock3D {
    PrototypeBlock3D {
        size: Vec3::new(1.0 + random.below(3) as f32, 1.0, 1.0),
        csg: [BlockCsg3D::None, BlockCsg3D::Union, BlockCsg3D::Subtract][random.below(3)],
        material: ["slate", "orange"][random.below(2)].into(),
        ..Default::default()
    }
}

#[test]
fn a_frame_leaves_nothing_out_that_has_changed() {
    let steps = if cfg!(debug_assertions) { 1_500 } else { 6_000 };
    for seed in 1..=4 {
        let mut random = Random(0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(seed));
        let mut twins = Twins::new();
        for step in 0..steps {
            // Now and then nothing happens for a while, until all has come to rest.
            if step / 40 % 4 != 3 {
                for _ in 0..random.below(4) {
                    twins.change(&mut random);
                }
                if random.once_in(6) {
                    twins.change_from_outside(&mut random);
                }
            }
            // A game has several frames for a tick, and an editor has no ticks.
            if step % 1_000 < 700 && random.once_in(2) {
                twins.world.fixed_update(0.1);
                twins.world.capture_transforms();
            }
            let alpha = [0.0, 0.25, 0.5, 1.0][random.below(4)];
            twins.frame(alpha, !random.once_in(5), random.once_in(5), step);
        }
        let [quick, thorough] = twins.visited;
        println!("{quick} visits in place of {thorough}");
        assert!(quick * 2 < thorough, "{quick} visits in place of {thorough}");
    }
}

/// Counted and not timed, because a number is the same on every computer.
#[test]
fn what_stands_still_is_not_looked_at() {
    let mut stage = Stage::new();
    let groups: Vec<_> = (0..100).map(|i| place(&mut stage.world, Vec3::Y * i as f32)).collect();
    let things: Vec<_> = (0..100_000)
        .map(|i| {
            let id = stage.mesh(Vec3::X * i as f32);
            stage.world.set_parent(id, Some(groups[i % 100])).unwrap();
            id
        })
        .collect();
    let lamp = place(&mut stage.world, Vec3::Y);
    stage.world.add(lamp, OmniLight3D::default());
    let mut renderer = FakeRenderer::default();
    let mut frame = |stage: &mut Stage, alpha| {
        renderer.draw(&stage.frame_at(alpha));
        stage.extractor.visited()
    };
    stage.world.capture_transforms();
    assert_eq!(frame(&mut stage, 0.5), 100_102);
    for _ in 0..3 {
        stage.world.fixed_update(0.1);
        stage.world.capture_transforms();
        assert_eq!([0.2, 0.7].map(|alpha| frame(&mut stage, alpha)), [0, 0]);
    }

    stage.move_to(things[5], Vec3::ZERO);
    stage.world.capture_transforms();
    // On its way, there, and then the renderer has to hear that it has stopped.
    assert_eq!([0.2, 0.7].map(|alpha| frame(&mut stage, alpha)), [1, 1]);
    stage.world.capture_transforms();
    assert_eq!([0.2, 0.7, 0.9].map(|alpha| frame(&mut stage, alpha)), [1, 1, 0]);

    // With a group go the thousand in it.
    stage.move_to(groups[7], Vec3::ZERO);
    stage.world.capture_transforms();
    assert_eq!([0.2, 0.7].map(|alpha| frame(&mut stage, alpha)), [1_001, 1_001]);
    stage.world.capture_transforms();
    assert_eq!([0.2, 0.7, 0.9].map(|alpha| frame(&mut stage, alpha)), [1_001, 1_000, 0]);

    // An editor has no ticks.
    stage.extractor.mark([things[9]]);
    assert_eq!([1.0, 1.0].map(|alpha| frame(&mut stage, alpha)), [1, 0]);
}
