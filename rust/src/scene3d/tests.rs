//! The acceptance tests of the seam. Those that need no GPU draw with a stand-in that keeps the rules of
//! `Render3D::prepare`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use glam::{Quat, Vec3};

use super::extract::{Extractor3D, Faces, ViewRequest3D};
use super::link::{FakeRenderer, WorldFrame3D};
use super::materials::block_material;
use super::meshes::{Meshes3D, ReadyMesh3D};
use super::{GAME_LAYER, Pipeline3D, StartWithRenderer3D, instance_of, material_of};
use crate::assets3d::{AssetPath, Keep, MeshSource};
use crate::components3d::*;
use crate::core::Color;
use crate::render3d::nanite::gpu::*;
use crate::render3d::grass::gives;
use crate::render3d::nanite::mesh3d::import::ImportedMaterial;
use crate::render3d::nanite::mesh3d::primitives;
use crate::render3d::nanite::{CookOptions, MeshAsset, SerialJobs, cook, fixtures};
use crate::render3d::{Camera, MeshHandle, Pick3D, Settings3D};
use crate::scene::{EntityId, World};
use crate::{EngineConfig, Frame, GameEngine, Scene, SceneContext};

#[cfg(windows)]
mod ahead;
#[cfg(not(target_arch = "wasm32"))]
mod cooked;
#[cfg(windows)]
mod gpu;
mod bones;
mod clothes;
mod hair;
mod breaking;
mod land;
#[cfg(not(target_arch = "wasm32"))]
mod landscape;
mod one_world;
mod quiet;
mod shelf;
#[cfg(windows)]
mod waits;
use shelf::{Shelf, place, ready};

/// A world, its extraction and a camera at (0, 0, 10).
struct Stage {
    world: World,
    extractor: Extractor3D,
    shelf: Arc<Mutex<Shelf>>,
    camera: EntityId,
}

impl Stage {
    fn new() -> Self {
        let shelf = Arc::new(Mutex::new(Shelf::default()));
        let mut extractor = Extractor3D::default();
        extractor.set_library(Some(&Meshes3D::shared(shelf.clone())));
        let mut world = World::new();
        let camera = place(&mut world, Vec3::Z * 10.0);
        world.add(camera, Camera3D::default());
        Self { world, extractor, shelf, camera }
    }

    fn mesh(&mut self, at: Vec3) -> EntityId {
        let id = place(&mut self.world, at);
        self.world.add(id, Mesh3D { asset: AssetPath::new("sheet.glb"), ..Default::default() });
        id
    }

    fn move_to(&mut self, id: EntityId, at: Vec3) {
        self.world.entity_mut(id).unwrap().transform3d_mut().unwrap().position = at;
    }

    fn frame(&mut self) -> WorldFrame3D {
        self.frame_at(1.0)
    }
    fn frame_at(&mut self, alpha: f32) -> WorldFrame3D {
        self.extractor.extract(&self.world, alpha, &[ViewRequest3D::default()])
    }
}

/// The picture hears from physics what is under a roof, and at once when a roof is gone.
#[test]
fn it_stays_dry_under_a_roof() {
    use crate::nature::Weather;
    use crate::physics3d::{BodyKind3D, Collider3D, RigidBody3D};
    let mut stage = Stage::new();
    let block = |world: &mut World, at: Vec3, size: Vec3| {
        let id = place(world, at);
        world.add(id, Collider3D { size, ..Default::default() });
        id
    };
    block(&mut stage.world, Vec3::NEG_Y * 0.5, Vec3::new(200.0, 1.0, 200.0));
    let roof = block(&mut stage.world, Vec3::Y * 3.0, Vec3::new(6.0, 0.2, 6.0));
    let lift = block(&mut stage.world, Vec3::new(12.0, 4.0, 0.0), Vec3::new(4.0, 0.2, 4.0));
    stage.world.add(lift, RigidBody3D { kind: BodyKind3D::Kinematic, ..Default::default() });
    stage.world.fixed_update(1.0 / 60.0);
    assert!(stage.frame().weather.is_none(), "a scene without weather has none");
    let sky = stage.world.spawn("Sky");
    stage.world.add(sky, Weather { clouds: 1.0, ..Default::default() });
    stage.world.fixed_update(1.0 / 60.0);
    assert!(stage.frame().weather.as_ref().unwrap().cover.is_none(), "nobody asks for roofs before it rains");
    stage.world.get_mut::<Weather>(sky).unwrap().rain = 1.0;
    let open = |stage: &mut Stage, place: Vec3| {
        stage.world.fixed_update(1.0 / 60.0);
        stage.frame().weather.as_ref().unwrap().cover.as_ref().unwrap().open(place)
    };
    // Until all of the map is known.
    for _ in 0..300 {
        open(&mut stage, Vec3::ZERO);
    }
    let at = [Vec3::ZERO, Vec3::Y * 3.1, Vec3::X * 12.0, Vec3::X * -8.0].map(|place| open(&mut stage, place));
    assert_eq!(at, [0.0, 1.0, 1.0, 1.0], "under the roof, on it, under a lift and in the open");
    stage.world.destroy(roof);
    // Its cells are more than the rays of one frame.
    let after = [(); 3].map(|_| open(&mut stage, Vec3::ZERO));
    assert_eq!(after[2], 1.0, "the roof is still there");
}

/// Rain that falls on a lake stays on its surface. The bed below gets no film of water, no puddles and no rings of drops, and the
/// map follows a lake that rises, moves or goes.
#[test]
fn rain_does_not_reach_the_bed_of_a_lake() {
    use crate::nature::{Water3D, Weather};
    use crate::physics3d::Collider3D;
    let mut stage = Stage::new();
    let ground = place(&mut stage.world, Vec3::NEG_Y * 3.5);
    stage.world.add(ground, Collider3D { size: Vec3::new(200.0, 1.0, 200.0), ..Default::default() });
    // A jetty that lies over the water, so that whoever is higher counts.
    let jetty = place(&mut stage.world, Vec3::new(0.0, 1.0, 6.0));
    stage.world.add(jetty, Collider3D { size: Vec3::new(4.0, 0.2, 3.0), ..Default::default() });
    let lake = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(lake, Water3D { size: Vec3::new(16.0, 3.0, 16.0), ..Default::default() });
    let sky = stage.world.spawn("Sky");
    stage.world.add(sky, Weather { clouds: 1.0, rain: 1.0, ..Default::default() });
    let open = |stage: &mut Stage, frames: usize, places: [Vec3; 5]| {
        for _ in 0..frames {
            stage.world.fixed_update(1.0 / 60.0);
            stage.frame();
        }
        let frame = stage.frame();
        let cover = frame.weather.as_ref().unwrap().cover.clone().unwrap();
        places.map(|place| cover.open(place))
    };
    let bed = Vec3::NEG_Y * 3.0;
    let places = [bed, Vec3::ZERO, Vec3::X * 12.0 + bed, Vec3::Z * 6.0, Vec3::new(0.0, 1.1, 6.0)];
    // Until all of the map is known.
    let first = open(&mut stage, 400, places);
    assert_eq!(first, [0.0, 1.0, 1.0, 0.0, 1.0], "the bed, the surface, the ground beside it, under the jetty and on it");
    // It rises by less at once than anybody would ask again for, and in the end by a metre.
    for _ in 0..100 {
        let at = stage.world.entity(lake).unwrap().transform3d().unwrap().position;
        stage.move_to(lake, at + Vec3::Y * 0.01);
        open(&mut stage, 1, places);
    }
    let risen = open(&mut stage, 60, places);
    assert_eq!(risen, [0.0, 0.0, 1.0, 0.0, 1.0], "what was the surface is below it now");
    stage.move_to(lake, Vec3::X * 16.0);
    let moved = open(&mut stage, 60, places);
    assert_eq!(moved, [1.0, 1.0, 0.0, 0.0, 1.0], "the lake lies elsewhere");
    stage.world.destroy(lake);
    let gone = open(&mut stage, 60, places);
    assert_eq!(gone, [1.0, 1.0, 1.0, 0.0, 1.0], "nothing is left of it");
}

fn x_of(rows: [[f32; 4]; 3]) -> f32 {
    rows[0][3]
}

fn instance(frame: &WorldFrame3D, id: EntityId) -> (usize, GpuInstance) {
    let shown = |i: &(usize, &GpuInstance)| i.1.flags & INSTANCE_VISIBLE != 0 && i.1.entity == id.index() as u32;
    let (at, instance) = frame.instances.iter().enumerate().find(shown).expect("the entity is drawn");
    (at, *instance)
}

/// Programs that measure and show models without a scene take [`material_of`] and [`instance_of`], and what they draw has to be what a
/// game draws.
#[test]
fn a_model_without_a_scene_is_drawn_as_in_one() {
    let leaf = ImportedMaterial { two_sided: true, alpha_cutout: 0.5, translucency: 0.6, share: 0.8, ..Default::default() };
    let looks = [
        ("stone", ImportedMaterial { base_color: glam::Vec4::new(0.2, 0.3, 0.4, 1.0), roughness: 0.7, metallic: 0.1, ..Default::default() }),
        ("varnish", ImportedMaterial { clearcoat: 1.0, clearcoat_roughness: 0.1, ..Default::default() }),
        ("a leaf", leaf.clone()),
        ("a varnished leaf", ImportedMaterial { clearcoat: 1.0, ..leaf.clone() }),
        ("a net at a window", ImportedMaterial { share: 0.02, ..leaf.clone() }),
        ("needles", ImportedMaterial { alpha_cutout: 0.0, ..leaf }),
        ("a full glass", ImportedMaterial { opacity: 0.2, filled: 1.0, ior: 1.33, ..Default::default() }),
        ("a pane", ImportedMaterial { opacity: 0.2, two_sided: true, ..Default::default() }),
        ("a lit sign", ImportedMaterial { unlit: true, emissive: Vec3::ONE, emissive_strength: 3.0, ..Default::default() }),
    ];
    let mut seen = HashSet::new();
    for (name, look) in looks {
        for wind in [WindKind3D::None, WindKind3D::Bush, WindKind3D::Tree] {
            for (outlined, scale) in [(false, Vec3::ONE), (true, Vec3::new(-2.0, 1.0, 3.0))] {
                let shown = Mesh3D { asset: AssetPath::new("sheet.glb"), wind, ..Default::default() };
                let options = CookOptions { plant: shown.plant(), ..Default::default() };
                let mesh = cook(&primitives::cuboid(Vec3::new(1.0, 3.0, 1.0)), &options, &SerialJobs).unwrap();
                assert_eq!(mesh.header().flags & CLUSTER_SWAYS != 0, wind != WindKind3D::None);
                let mesh = ReadyMesh3D { outlined: [outlined].into(), materials: [Some(look.clone())].into(), slots: ["all".to_string()].into(), ..ready(Arc::new(mesh)) };
                let mut stage = Stage::new();
                stage.shelf.lock().unwrap().files.insert(0, mesh.clone());
                let id = place(&mut stage.world, Vec3::new(3.0, 1.0, -7.0));
                stage.world.add(id, shown);
                let transform = stage.world.entity_mut(id).unwrap().transform3d_mut().unwrap();
                (transform.scale, transform.rotation) = (scale, Quat::from_rotation_y(0.7));
                let frame = stage.frame();
                let (_, drawn) = instance(&frame, id);

                let own = [material_of(&look)];
                let rows = glam::Mat3A::from_cols_array_2d(&drawn.world.map(|[x, y, z, _]| [x, y, z]));
                let at = glam::Affine3A { matrix3: rows.transpose(), translation: Vec3::from(drawn.world.map(|row| row[3])).into() };
                let alone = instance_of(&mesh, &own, wind, at);
                let (mesh, material_base, entity) = (drawn.mesh, drawn.material_base, drawn.entity);
                assert_eq!(GpuInstance { mesh, material_base, entity, ..alone }, drawn, "{name}, {wind:?}, outlined {outlined}");
                assert_eq!(own[0], frame.materials[frame.instance_materials[material_base as usize] as usize], "{name}");
                seen.insert(drawn.flags & (INSTANCE_NO_HOLES | INSTANCE_LEAVES | INSTANCE_GLASS | INSTANCE_MIRRORED | INSTANCE_SLOW));
            }
        }
    }
    let all = seen.iter().fold(0, |all, flags| all | flags);
    assert_eq!(all, INSTANCE_NO_HOLES | INSTANCE_LEAVES | INSTANCE_GLASS | INSTANCE_MIRRORED | INSTANCE_SLOW, "the looks are too much alike");
}

/// Grass that was strewn by chance.
#[test]
fn many_new_things_get_places_next_to_their_neighbours() {
    const COUNT: usize = 4096;
    let widths = [0.0, 1.0].map(|by_place| {
        crate::render3d::trial::BY_PLACE.set(by_place);
        let mut stage = Stage::new();
        for i in 0..COUNT {
            let [x, z] = [i * 7919 % COUNT, i * 104_729 % 4093].map(|v| v as f32 * 100.0 / COUNT as f32);
            stage.mesh(Vec3::new(x, 0.0, z));
        }
        let is_shown = |instance: &&GpuInstance| instance.flags & INSTANCE_VISIBLE != 0;
        let frame = (0..8).map(|_| stage.frame()).find(|frame| frame.instances.iter().filter(is_shown).count() == COUNT);
        crate::render3d::trial::BY_PLACE.set(0.0);
        let frame = frame.expect("all of them are drawn");
        let groups = frame.instances.chunks(64).map(|group| {
            let places = || group.iter().filter(is_shown).map(|i| Vec3::from(i.world.map(|row| row[3])));
            (places().fold(Vec3::MIN, Vec3::max) - places().fold(Vec3::MAX, Vec3::min)).max_element()
        });
        groups.sum::<f32>() / frame.instances.len().div_ceil(64) as f32
    });
    println!("groups are {widths:?} m wide");
    assert!(widths[0] > 80.0 && widths[1] < 30.0, "{widths:?}");
}

/// A street that is cooked already would stop the picture if one frame took in all of it.
#[test]
fn many_meshes_that_are_ready_at_once_come_over_several_frames() {
    let mut stage = Stage::new();
    stage.shelf.lock().unwrap().slow = true;
    for i in 0..300 {
        let id = place(&mut stage.world, Vec3::X * i as f32);
        stage.world.add(id, Mesh3D { asset: AssetPath::new(&format!("{i}.glb")), ..Default::default() });
    }
    let mut renderer = FakeRenderer::default();
    let mut new = |stage: &mut Stage| {
        let frame = stage.frame();
        renderer.draw(&frame);
        assert_eq!(renderer.instances, frame.instances);
        frame.instances.iter().filter(|instance| instance.flags & INSTANCE_VISIBLE != 0).count()
    };
    assert_eq!(new(&mut stage), 0);
    stage.shelf.lock().unwrap().slow = false;
    let mut before = 0;
    for frame in 0.. {
        let shown = new(&mut stage);
        assert!(shown > before && shown - before <= 128, "frame {frame} took in {}", shown - before);
        before = shown;
        if shown == 300 {
            assert!((2..10).contains(&frame), "{frame}");
            break;
        }
        assert!(stage.extractor.is_loading());
    }
    assert!(!stage.extractor.is_loading());
}

/// Its number says nothing about another library, and a mesh that comes later isn't told by a number either.
#[test]
fn another_library_is_asked_for_everything() {
    let mut stage = Stage::new();
    let things = [0.0, 1.0].map(|x| stage.mesh(Vec3::X * x));
    let sent = |frame: &WorldFrame3D| frame.meshes.iter().map(|(_, mesh)| Arc::as_ptr(mesh).cast::<u8>()).last();
    let old = sent(&stage.frame());
    assert!(old.is_some());

    let shelf = Arc::new(Mutex::new(Shelf { slow: true, ..Default::default() }));
    stage.extractor.set_library(Some(&Meshes3D::shared(shelf.clone())));
    // What is drawn stays until there is something better.
    let waiting = stage.frame();
    things.iter().for_each(|id| _ = instance(&waiting, *id));
    assert!(stage.extractor.is_loading());

    shelf.lock().unwrap().slow = false;
    // Somebody else who wants it in the same frame changes nothing.
    stage.mesh(Vec3::Y);
    let new = sent(&stage.frame());
    assert!(new.is_some() && new != old);
    assert!(!stage.extractor.is_loading());
}

/// So that the line round a selection doesn't need the whole scene to be drawn again.
#[test]
fn a_mark_is_told_apart_from_a_change() {
    let mut stage = Stage::new();
    let [one, other] = [Vec3::ZERO, Vec3::X].map(|at| stage.mesh(at));
    for _ in 0..3 {
        stage.frame();
    }
    let quiet = stage.frame();
    assert!(quiet.moved.is_empty());
    stage.extractor.mark([one]);
    let marked = stage.frame();
    assert!(!marked.moved.is_empty() && marked.only_marks);
    stage.extractor.mark([other]);
    stage.move_to(one, Vec3::Y);
    let moved = stage.frame();
    assert!(!moved.moved.is_empty() && !moved.only_marks);
}

/// 10,000 entities, a tenth of which move and all others stand still, over 100 frames.
#[test]
#[cfg_attr(not(feature = "allocation-counts"), ignore = "needs the feature allocation-counts")]
fn extraction_allocates_nothing_when_warm() {
    let mut stage = Stage::new();
    let things: Vec<_> = (0..10_000).map(|i| stage.mesh(Vec3::new((i % 100) as f32, 0.0, (i / 100) as f32))).collect();
    let block = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(block, PrototypeBlock3D::default());
    stage.world.add(block, Material3D::default());
    wall_with_door(&mut stage.world);
    let lamp = place(&mut stage.world, Vec3::Y);
    stage.world.add(lamp, OmniLight3D::default());
    let mut renderer = FakeRenderer::default();
    // As in the player with three threads: one frame is being drawn while the next is made.
    let mut in_flight = None;
    let (mut allocations, mut bytes, mut slowest, mut total) = (0, 0, 0.0f64, 0.0);
    for tick in 0..110 {
        for (i, id) in things.iter().enumerate().filter(|(i, _)| i % 10 == tick % 10) {
            stage.move_to(*id, Vec3::new((i % 100) as f32, tick as f32 * 0.01, (i / 100) as f32));
        }
        stage.world.capture_transforms();
        let mut frame = None;
        let started = std::time::Instant::now();
        let counts = crate::measure_thread_allocations(|| frame = Some(stage.frame_at(0.5)));
        let ms = started.elapsed().as_secs_f64() * 1e3;
        if tick >= 10 {
            let counts = counts.expect("the test runs with the feature allocation-counts");
            (allocations, bytes) = (allocations + counts.count, bytes + counts.bytes);
            (slowest, total) = (slowest.max(ms), total + ms);
        }
        if let Some(before) = std::mem::replace(&mut in_flight, frame) {
            renderer.draw(&before);
            assert_eq!(renderer.instances, before.instances);
        }
    }
    println!("10,000 entities: {:.3} ms a frame, {slowest:.3} at most", total / 100.0);
    assert_eq!((allocations, bytes), (0, 0));
    assert_eq!(renderer.instances.len(), 10_002);
}

/// The scene the plan gives extraction 0.3 ms for. Only a release build on an idle machine says something.
#[test]
#[ignore = "a measurement"]
fn time_of_2000_moving_entities() {
    let mut stage = Stage::new();
    let things: Vec<_> = (0..2000).map(|i| stage.mesh(Vec3::X * i as f32)).collect();
    let mut renderer = FakeRenderer::default();
    let mut times = vec![];
    for tick in 0..300 {
        for (i, id) in things.iter().enumerate() {
            stage.move_to(*id, Vec3::new(i as f32, tick as f32 * 0.01, 0.0));
        }
        stage.world.capture_transforms();
        let started = std::time::Instant::now();
        let frame = stage.frame_at(0.5);
        times.push(started.elapsed().as_secs_f64() * 1e3);
        renderer.draw(&frame);
    }
    times.sort_by(f64::total_cmp);
    println!("2,000 moving entities: {:.3} ms at best, median {:.3}, 95% {:.3}", times[0], times[150], times[285]);
}

#[test]
fn uploads_only_moved_instances() {
    let mut stage = Stage::new();
    let things: Vec<_> = (0..1000).map(|i| stage.mesh(Vec3::X * i as f32)).collect();
    let mut renderer = FakeRenderer::default();
    let mut draw = |stage: &mut Stage| {
        let frame = stage.frame();
        renderer.draw(&frame);
        assert_eq!(renderer.instances, frame.instances, "the renderer has what the scene has");
        (renderer.uploaded, frame.moved.clone())
    };
    assert_eq!(draw(&mut stage).0, 1000);
    assert_eq!(draw(&mut stage), (0, vec![]));

    for i in [3, 4, 5, 700] {
        stage.move_to(things[i], Vec3::new(i as f32, 1.0, 0.0));
    }
    assert_eq!(draw(&mut stage), (4, vec![3..6, 700..701]));
    // They have come to rest, and the renderer has to hear that their last pose is this one.
    assert_eq!(draw(&mut stage), (4, vec![3..6, 700..701]));
    assert_eq!(draw(&mut stage), (0, vec![]));

    // A turn of the camera moves no instance.
    stage.move_to(stage.camera, Vec3::Z * 20.0);
    assert_eq!(draw(&mut stage), (0, vec![]));

    // A frame that never arrives costs one whole upload and nothing else.
    stage.move_to(things[9], Vec3::Y);
    drop(stage.frame());
    assert_eq!(draw(&mut stage).0, 1000);
    draw(&mut stage);
    assert_eq!(draw(&mut stage), (0, vec![]));

    // More separate instances than are worth an upload each.
    for i in (0..1000).step_by(3) {
        stage.move_to(things[i], Vec3::new(i as f32, 2.0, 0.0));
    }
    let (uploaded, ranges) = draw(&mut stage);
    assert!(ranges.len() <= 256 && uploaded >= 334, "{} ranges", ranges.len());
}

/// The GPU test beside this one does the same with a real device.
#[test]
fn device_loss_restores_the_scene() {
    let mut stage = Stage::new();
    let sheet = stage.mesh(Vec3::ZERO);
    let block = place(&mut stage.world, Vec3::X);
    stage.world.add(block, PrototypeBlock3D::default());
    let mut renderer = FakeRenderer::default();
    for _ in 0..5 {
        renderer.draw(&stage.frame());
    }
    assert_eq!(stage.frame().meshes.len(), 0, "a mesh is sent once");
    let before = renderer.instances.clone();
    let handles: Vec<_> = renderer.meshes.keys().copied().collect();
    assert_eq!(handles.len(), 2);

    // This one is on its way when the device goes, and the first on the new one.
    let on_its_way = stage.frame();
    drop(renderer);
    let mut renderer = FakeRenderer::default();
    renderer.draw(&on_its_way);
    assert!(renderer.meshes.is_empty(), "it was made for a renderer that had them");
    renderer.draw(&stage.frame());
    assert_eq!(renderer.meshes.keys().copied().collect::<Vec<_>>(), handles);
    assert_eq!(renderer.instances, before);
    for id in [sheet, block] {
        let (_, instance) = instance(&stage.frame(), id);
        assert!(renderer.meshes.contains_key(&instance.mesh));
    }
    renderer.draw(&stage.frame());
    assert_eq!(stage.frame().meshes.len(), 0);
}

#[test]
fn previous_transform_is_last_rendered() {
    let mut stage = Stage::new();
    let id = stage.mesh(Vec3::ZERO);
    let mut renderer = FakeRenderer::default();
    let mut poses = vec![];
    // 60 ticks a second and frames in between, which see the entity on its way from one tick to the next.
    for tick in 0..4 {
        stage.move_to(id, Vec3::X * tick as f32 * 10.0);
        stage.move_to(stage.camera, Vec3::X * tick as f32);
        stage.world.capture_transforms();
        for alpha in [0.25, 0.75] {
            let frame = stage.frame_at(alpha);
            let (_, instance) = instance(&frame, id);
            let view = &frame.views[0];
            poses.push([
                x_of(instance.prev_world),
                x_of(instance.world),
                view.previous.position.x * 10.0,
                view.camera.position.x * 10.0,
            ]);
            assert_eq!(view.cut, poses.len() == 1);
            renderer.draw(&frame);
        }
    }
    let world: Vec<_> = poses.iter().map(|p| p[1]).collect();
    assert_eq!(world, [0.0, 0.0, 2.5, 7.5, 12.5, 17.5, 22.5, 27.5]);
    for (last, now) in poses.iter().zip(&poses[1..]) {
        assert_eq!((now[0], now[2]), (last[1], last[3]), "the pose before is that of the frame before");
    }

    // Two frames are made and thrown away. What is on the screen is still the last one that was drawn.
    for (alpha, drawn) in [(0.9, false), (0.95, false), (1.0, true)] {
        let frame = stage.frame_at(alpha);
        let (_, instance) = instance(&frame, id);
        assert_eq!((x_of(instance.prev_world), frame.views[0].previous.position.x), (27.5, 2.75));
        if drawn {
            renderer.draw(&frame);
        }
    }
    let (_, now) = instance(&stage.frame_at(1.0), id);
    assert_eq!((x_of(now.prev_world), x_of(now.world)), (30.0, 30.0));

    // After a cut nothing has moved.
    stage.move_to(id, Vec3::X * 500.0);
    stage.world.snap(id);
    stage.extractor.cut();
    let frame = stage.frame();
    let (_, now) = instance(&frame, id);
    assert_eq!((x_of(now.prev_world), x_of(now.world)), (500.0, 500.0));
    assert!(frame.views[0].cut);
    renderer.draw(&frame);
    assert!(!stage.frame().views[0].cut);
    // Nobody waits for a frame behind a cover, and the light of the probes has to be there when it comes off.
    let faces = stage.frame().views[0].settings.light_probe_faces;
    stage.extractor.cover(true);
    assert!(stage.frame().views[0].settings.light_probe_faces >= faces * 4 && faces > 0);
    stage.extractor.cover(false);
    assert_eq!(stage.frame().views[0].settings.light_probe_faces, faces);
    // Nor for one that is drawn until nothing is missing in it.
    stage.extractor.light_with(Faces::AtLeast(faces * 8));
    assert_eq!(stage.frame().views[0].settings.light_probe_faces, faces * 8);
    // One that is in a hurry leaves the light as it is, also behind a cover.
    stage.extractor.cover(true);
    stage.extractor.light_with(Faces::Just(0));
    assert_eq!(stage.frame().views[0].settings.light_probe_faces, 0);
    stage.extractor.cover(false);
    stage.extractor.light_with(Faces::Usual);
    assert_eq!(stage.frame().views[0].settings.light_probe_faces, faces);
}

#[test]
fn an_instance_keeps_its_place_while_it_lives() {
    let mut stage = Stage::new();
    let things: Vec<_> = (0..8).map(|i| stage.mesh(Vec3::X * i as f32)).collect();
    let mut renderer = FakeRenderer::default();
    let first = stage.frame();
    renderer.draw(&first);
    let places: Vec<_> = things.iter().map(|id| instance(&first, *id).0).collect();
    drop(first);

    stage.world.destroy(things[2]);
    let frame = stage.frame();
    assert_eq!(frame.moved, [2..3]);
    assert_eq!(frame.instances[2], bytemuck::Zeroable::zeroed(), "nothing is drawn there");
    renderer.draw(&frame);
    drop(frame);

    // The new entity takes both the place in the world and the instance, and nobody's past.
    let new = stage.mesh(Vec3::X * 50.0);
    let frame = stage.frame();
    renderer.draw(&frame);
    let (at, instance_of_new) = instance(&frame, new);
    assert_eq!((at, x_of(instance_of_new.prev_world)), (2, 50.0));
    for (id, place) in things.iter().zip(&places).filter(|(id, _)| **id != things[2]) {
        assert_eq!(instance(&frame, *id).0, *place);
    }
    let pick = Pick3D { entity: new.index() as u32, instance: 2, position: Vec3::ZERO, normal: Vec3::Y, strand: None };
    assert_eq!(stage.extractor.entity_at(&pick), Some(new));
    assert_eq!(stage.extractor.entity_at(&Pick3D { instance: 3, ..pick }), None);
}

#[test]
fn several_shapes_on_one_entity_each_have_a_place() {
    let mut stage = Stage::new();
    let id = stage.mesh(Vec3::ZERO);
    let second = stage.world.add(id, Mesh3D { asset: AssetPath::new("b.glb"), ..Default::default() }).unwrap();
    let third = stage.world.add(id, PrototypeBlock3D::default()).unwrap();
    let drawn = |frame: &WorldFrame3D| frame.instances.iter().filter(|i| i.flags != 0).count();
    assert_eq!(drawn(&stage.frame()), 3);
    stage.world.remove(second);
    assert_eq!(drawn(&stage.frame()), 2);
    stage.world.remove(third);
    let frame = stage.frame();
    assert_eq!((drawn(&frame), instance(&frame, id).0), (1, 0));
}

#[test]
fn what_is_hidden_or_off_is_not_drawn() {
    let mut stage = Stage::new();
    let parent = place(&mut stage.world, Vec3::Y);
    let id = stage.mesh(Vec3::X);
    stage.world.set_parent(id, Some(parent)).unwrap();
    let shown = |stage: &mut Stage| stage.frame().instances[0].flags & INSTANCE_VISIBLE != 0;
    assert!(shown(&mut stage));
    stage.world.entity_mut(parent).unwrap().visible = false;
    assert!(!shown(&mut stage));
    stage.world.entity_mut(parent).unwrap().visible = true;
    stage.world.set_entity_enabled(parent, false);
    assert!(!shown(&mut stage));
    stage.world.set_entity_enabled(parent, true);
    assert!(shown(&mut stage));
    let component = stage.world.entity(id).unwrap().component_ids().next().unwrap();
    stage.world.set_enabled(component, false);
    assert!(!shown(&mut stage));
    stage.world.set_enabled(component, true);
    stage.world.get_mut::<Mesh3D>(id).unwrap().visible = false;
    assert!(!shown(&mut stage));
}

#[test]
fn shadow_only_and_hidden_flags_stay_consistent() {
    let mut stage = Stage::new();
    let id = stage.mesh(Vec3::new(0.0, 1.0, 0.0));
    // Its place among the instances stays, also when no camera sees it.
    let (at, _) = instance(&stage.frame(), id);
    let flags = |stage: &mut Stage| stage.frame().instances[at].flags;

    // Shadow-only casts shadows without being drawn in cameras, reflections, or probes.
    {
        let mesh = stage.world.get_mut::<Mesh3D>(id).unwrap();
        (mesh.visible, mesh.cast_shadows) = (true, CastShadows3D::Only);
    }
    let f = flags(&mut stage);
    assert_eq!(f & (INSTANCE_VISIBLE | INSTANCE_NO_SHADOW), INSTANCE_SHADOW_ONLY);
    assert!(instance_casts_shadow(f));
    assert_eq!(f & INSTANCE_VISIBLE, 0);

    // Hidden meshes always clear both bits, whatever `cast_shadows` is set to.
    for cast_shadows in [CastShadows3D::Off, CastShadows3D::On, CastShadows3D::Only] {
        let mesh = stage.world.get_mut::<Mesh3D>(id).unwrap();
        (mesh.visible, mesh.cast_shadows) = (false, cast_shadows);
        let f = flags(&mut stage);
        assert_eq!(f & (INSTANCE_VISIBLE | INSTANCE_NO_SHADOW), 0, "hidden ({cast_shadows:?})");
        assert!(!instance_casts_shadow(f), "hidden ({cast_shadows:?})");
    }
}

#[test]
fn an_instance_carries_what_its_component_says() {
    let mut stage = Stage::new();
    let id = stage.mesh(Vec3::new(1.0, 2.0, 3.0));
    {
        let pose = stage.world.entity_mut(id).unwrap().transform3d_mut().unwrap();
        (pose.scale, pose.rotation) = (Vec3::new(-2.0, 1.0, 3.0), Quat::from_rotation_y(0.5));
        let mesh = stage.world.get_mut::<Mesh3D>(id).unwrap();
        (mesh.cast_shadows, mesh.lod_bias, mesh.tint) = (CastShadows3D::Off, -1.0, Color::rgb8(255, 0, 0));
    }
    let (_, now) = instance(&stage.frame(), id);
    assert_eq!(now.flags, INSTANCE_VISIBLE | INSTANCE_MIRRORED | INSTANCE_NO_SHADOW);
    assert!((now.max_scale - 6.0).abs() < 1e-4, "three times the size and twice as fine: {}", now.max_scale);
    assert_eq!(now.tint, u32::from_le_bytes([255, 0, 0, 255]));
    let rows = crate::render3d::view::instance_rows(
        Vec3::new(1.0, 2.0, 3.0),
        Quat::from_rotation_y(0.5),
        Vec3::new(-2.0, 1.0, 3.0),
    );
    for (a, b) in now.world.iter().flatten().zip(rows.0.iter().flatten()) {
        assert!((a - b).abs() < 1e-6);
    }
    // White is no tint, and a coarser mesh keeps its size.
    let mesh = stage.world.get_mut::<Mesh3D>(id).unwrap();
    (mesh.lod_bias, mesh.tint) = (3.0, Color::WHITE);
    let (_, now) = instance(&stage.frame(), id);
    assert_eq!(now.tint, 0);
    assert!((now.max_scale - 3.0).abs() < 1e-4);
    assert_eq!(instance_coarser(now.flags), 8.0);
}

#[test]
fn a_block_shares_its_mesh_and_has_its_size_from_the_instance() {
    let mut stage = Stage::new();
    let block = |size: Vec3, material: &str| PrototypeBlock3D { size, material: material.into(), ..Default::default() };
    let wide = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(wide, block(Vec3::new(25.0, 1.0, 2.0), "slate"));
    let small = place(&mut stage.world, Vec3::X);
    stage.world.add(small, block(Vec3::splat(0.5), "blue"));
    let hole = place(&mut stage.world, Vec3::Y);
    stage.world.add(hole, PrototypeBlock3D { csg: BlockCsg3D::Subtract, ..Default::default() });
    let frame = stage.frame();
    let (a, b) = (instance(&frame, wide).1, instance(&frame, small).1);
    assert_eq!(a.mesh, b.mesh);
    assert_eq!((a.world[0][0], a.world[2][2], a.max_scale), (25.0, 2.0, 25.0));
    assert_eq!(frame.instances.iter().filter(|i| i.flags != 0).count(), 2);
    let color = |i: &GpuInstance| frame.materials[frame.instance_materials[i.material_base as usize] as usize].base_color;
    assert_eq!((color(&a), color(&b)), ([0.10, 0.11, 0.13, 1.0], [0.05, 0.20, 0.70, 1.0]));
}

/// Grass takes the colour of what it stands on, so it has to be told which material that is, also when it is another one.
#[test]
fn grass_is_told_what_it_stands_on() {
    let mut stage = Stage::new();
    let block = |size: Vec3, material: &str| PrototypeBlock3D { size, material: material.into(), ..Default::default() };
    let floor = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(floor, block(Vec3::new(20.0, 1.0, 20.0), "slate"));
    let step = place(&mut stage.world, Vec3::new(6.0, 0.5, 0.0));
    stage.world.add(step, block(Vec3::new(4.0, 1.0, 4.0), "blue"));
    let lawn = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(lawn, PlantField3D::default());
    let colors = |stage: &mut Stage| {
        for _ in 0..20 {
            Plants3D::find_ground(&mut stage.world);
            stage.frame();
            Plants3D::grow(&mut stage.world, stage.extractor.grass());
        }
        let frame = stage.frame();
        let field = &frame.grass[0];
        assert_eq!(field.under.len(), field.samples.len());
        [0.0, 6.0].map(|x| {
            let place = ((glam::Vec2::new(x, 0.0) - field.origin) / field.spacing).round().as_uvec2();
            let earth = field.earths[field.under[(place.y * field.size[0] + place.x) as usize] as usize];
            frame.materials[earth.material as usize].base_color
        })
    };
    let [slate, blue, orange] = ["slate", "blue", "orange"].map(|name| block_material(name).base_color);
    assert_eq!(colors(&mut stage), [slate, blue]);
    stage.world.get_mut::<PrototypeBlock3D>(step).unwrap().material = "orange".into();
    assert_eq!(colors(&mut stage), [slate, orange]);
    // A block isn't ground whose colour grass would have, unless somebody has set how much of it.
    let given = |stage: &mut Stage| stage.frame().grass[0].earths.iter().map(|earth| earth.gives).collect::<Vec<_>>();
    assert_eq!(given(&mut stage), [gives::NOTHING; 2]);
    stage.world.get_mut::<PlantField3D>(lawn).unwrap().ground_color = 0.5;
    colors(&mut stage);
    assert_eq!(given(&mut stage), [gives::ANY_COLOR; 2]);
}

#[test]
fn the_grid_of_a_block_goes_with_the_body_it_hangs_on() {
    let mut stage = Stage::new();
    let block = || PrototypeBlock3D { material: "slate".into(), ..Default::default() };
    let floor = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(floor, block());
    let lift = place(&mut stage.world, Vec3::X * 5.0);
    stage.world.add(lift, crate::physics3d::RigidBody3D::default());
    let cabin = place(&mut stage.world, Vec3::Y);
    stage.world.add(cabin, block());
    stage.world.set_parent(cabin, Some(lift)).unwrap();
    let frame = stage.frame();
    let own_grid = |id: EntityId| {
        let slot = instance(&frame, id).1.material_base as usize;
        frame.materials[frame.instance_materials[slot] as usize].flags & MATERIAL_OWN_GRID != 0
    };
    assert_eq!((own_grid(floor), own_grid(cabin)), (false, true));
}

/// A wall of 4 by 3 m with a door in it, both of them blocks.
fn wall_with_door(world: &mut World) -> (EntityId, EntityId) {
    let block = |size, csg, material: &str| PrototypeBlock3D { size, csg, material: material.into(), ..Default::default() };
    let wall = place(world, Vec3::new(0.0, 1.5, 0.0));
    world.add(wall, block(Vec3::new(4.0, 3.0, 0.25), BlockCsg3D::None, "slate"));
    let door = place(world, Vec3::new(0.0, -0.5, 0.0));
    world.add(door, block(Vec3::new(1.0, 2.0, 1.0), BlockCsg3D::Subtract, "orange"));
    world.set_parent(door, Some(wall)).unwrap();
    (wall, door)
}

/// How many triangles of the first mesh that a frame sends lie across a point of the wall, seen from the front.
fn walls_at(shelf: &Mutex<Shelf>, wall: &World, id: EntityId, x: f32, y: f32) -> usize {
    let wanted = MeshSource::Cut(block_tree(wall, id).unwrap());
    assert!(shelf.lock().unwrap().tickets.iter().flatten().any(|source| *source == wanted), "it was asked for");
    let mesh = block_tree(wall, id).unwrap().mesh().unwrap();
    let covers = |corners: &[u32; 3]| {
        let [a, b, c] = corners.map(|i| mesh.positions[i as usize].truncate() - glam::Vec2::new(x, y));
        let sides = [a.perp_dot(b), b.perp_dot(c), c.perp_dot(a)];
        sides.iter().all(|s| *s > 0.0) || sides.iter().all(|s| *s < 0.0)
    };
    mesh.indices.iter().filter(|corners| covers(corners)).count()
}

#[test]
fn a_door_is_cut_out_of_its_wall() {
    let mut stage = Stage::new();
    let (wall, door) = wall_with_door(&mut stage.world);
    let frame = stage.frame();
    let shown = |frame: &WorldFrame3D| frame.instances.iter().filter(|i| i.flags != 0).count();
    assert_eq!(shown(&frame), 1, "the door is a hole and not a thing");
    let (_, one) = instance(&frame, wall);
    assert_eq!((one.world[0][0], one.max_scale), (1.0, 1.0), "the mesh has the real size");
    let shelf = stage.shelf.clone();
    assert_eq!(walls_at(&shelf, &stage.world, wall, 0.01, -0.52), 0, "one can look through the door");
    assert_eq!(walls_at(&shelf, &stage.world, wall, 1.51, -0.52), 2, "but not through the wall");
    // The faces the door leaves have its colour.
    let color = |slot: u32| frame.materials[frame.instance_materials[(one.material_base + slot) as usize] as usize].base_color;
    assert_eq!((color(0), color(1)), ([0.10, 0.11, 0.13, 1.0], block_material("orange").base_color));
    drop(frame);

    // Moving the wall takes the door along and cooks nothing.
    stage.move_to(wall, Vec3::new(9.0, 1.5, 0.0));
    assert_eq!(x_of(instance(&stage.frame(), wall).1.world), 9.0);
    assert!(stage.shelf.lock().unwrap().replaced.is_empty());

    // Without the wall's block the pillar stands by itself, and the door is a hole in nothing.
    let pillar = place(&mut stage.world, Vec3::X * 2.0);
    stage.world.add(pillar, PrototypeBlock3D { csg: BlockCsg3D::Union, ..Default::default() });
    stage.world.set_parent(pillar, Some(wall)).unwrap();
    assert_eq!(shown(&stage.frame()), 1);
    let block = stage.world.entity(wall).unwrap().component_infos().next().unwrap().id;
    stage.world.set_enabled(block, false);
    let frame = stage.frame();
    assert_eq!(shown(&frame), 1);
    instance(&frame, pillar);
    drop(frame);
    stage.world.set_enabled(block, true);
    stage.world.destroy(door);
    stage.world.destroy(pillar);
    let frame = stage.frame();
    assert_eq!((shown(&frame), instance(&frame, wall).1.world[0][0]), (1, 4.0), "a plain block again");
}

#[test]
fn a_wall_stays_while_its_door_is_dragged() {
    let mut stage = Stage::new();
    let (wall, door) = wall_with_door(&mut stage.world);
    let at = instance(&stage.frame(), wall).0;
    let mesh = |frame: &WorldFrame3D| {
        assert!(frame.instances[at].flags & INSTANCE_VISIBLE != 0, "it never blinks");
        frame.meshes.len()
    };
    let mut renderer = FakeRenderer::default();
    renderer.draw(&stage.frame());
    // The first step is asked for at once, and all others wait until it is there.
    stage.move_to(door, Vec3::new(0.5, -0.5, 0.0));
    renderer.draw(&stage.frame());
    stage.shelf.lock().unwrap().slow = true;
    for i in 0..5 {
        stage.move_to(door, Vec3::new(0.6 + i as f32 * 0.1, -0.5, 0.0));
        let frame = stage.frame();
        mesh(&frame);
        assert!(stage.extractor.is_loading());
        renderer.draw(&frame);
    }
    assert_eq!(stage.shelf.lock().unwrap().replaced, [Keep::Passing]);
    stage.shelf.lock().unwrap().slow = false;
    let mut sent = 0;
    for _ in 0..40 {
        let frame = stage.frame();
        sent += mesh(&frame);
        renderer.draw(&frame);
    }
    assert!(sent >= 1, "the renderer gets the new wall");
    let shelf = stage.shelf.lock().unwrap();
    assert_eq!(shelf.replaced, [Keep::Passing, Keep::Passing, Keep::Final], "where the drag ended is kept");
    assert!(shelf.tickets.contains(&Some(MeshSource::Cut(block_tree(&stage.world, wall).unwrap()))));
    drop(shelf);
    assert!(!stage.extractor.is_loading());
}

#[test]
fn a_material_component_replaces_the_slot_it_names() {
    let mut stage = Stage::new();
    let id = stage.mesh(Vec3::ZERO);
    let plain = stage.mesh(Vec3::X);
    let red = Material3D { slot: "right".into(), base_color: glam::Vec4::new(1.0, 0.0, 0.0, 1.0), ..Default::default() };
    let component = stage.world.add(id, red).unwrap();
    let colors = |frame: &WorldFrame3D, id| {
        let base = instance(frame, id).1.material_base as usize;
        [0, 1].map(|slot| frame.materials[frame.instance_materials[base + slot] as usize].base_color[1])
    };
    let frame = stage.frame();
    assert_eq!(colors(&frame, id), [1.0, 0.0]);
    assert_eq!(colors(&frame, plain), [1.0, 1.0]);
    drop(frame);
    stage.world.get_mut::<Material3D>(id).unwrap().slot = String::new();
    assert_eq!(colors(&stage.frame(), id), [0.0, 1.0]);
    stage.world.get_mut::<Material3D>(id).unwrap().alpha_cutout = 0.5;
    let masked = INSTANCE_FORCE_MASKED | INSTANCE_NO_CONE;
    assert_eq!(instance(&stage.frame(), id).1.flags & masked, masked);
    stage.world.set_enabled(component, false);
    assert_eq!(colors(&stage.frame(), id), [1.0, 1.0], "one that is switched off");
    stage.world.set_enabled(component, true);
    assert_eq!(colors(&stage.frame(), id), [0.0, 1.0]);
    stage.world.remove(component);
    let frame = stage.frame();
    assert_eq!(colors(&frame, id), [1.0, 1.0]);
    assert_eq!(instance(&frame, id).1.material_base, instance(&frame, plain).1.material_base);
}

/// Rain makes stone darker than metal, whoever says that it is one.
#[test]
fn a_material_knows_how_much_water_it_takes_in() {
    use crate::nature::SurfaceType::{self, Metal, Stone, Wood};
    use crate::physics3d::Collider3D;
    let mut stage = Stage::new();
    let wall = place(&mut stage.world, Vec3::Y);
    stage.world.add(wall, PrototypeBlock3D::default());
    let model = stage.mesh(Vec3::ZERO);
    let soaks = |stage: &mut Stage, id: EntityId, slot: usize| {
        let frame = stage.frame();
        let base = instance(&frame, id).1.material_base as usize;
        frame.materials[frame.instance_materials[base + slot] as usize].flags >> MATERIAL_SOAKS_SHIFT
    };
    let of = |made: SurfaceType| GpuMaterial::default().soaking(made.facts().soaks).flags >> MATERIAL_SOAKS_SHIFT;
    assert!(of(Stone) > of(Metal));
    assert_eq!([soaks(&mut stage, wall, 0), soaks(&mut stage, model, 0)], [0, 0], "nobody has said anything");
    let collider = stage.world.add(wall, Collider3D { surface: Stone, ..Default::default() }).unwrap();
    assert_eq!(soaks(&mut stage, wall, 0), of(Stone));
    stage.world.get_mut::<Collider3D>(wall).unwrap().surface = Metal;
    assert_eq!(soaks(&mut stage, wall, 0), of(Metal));
    stage.world.remove(collider);
    assert_eq!(soaks(&mut stage, wall, 0), 0);
    // Each material of a model for itself, and the collider for those that say nothing.
    stage.world.add(model, Collider3D { surface: Metal, ..Default::default() });
    stage.world.add(model, Material3D { slot: "right".into(), surface: Wood, ..Default::default() });
    assert_eq!([0, 1].map(|slot| soaks(&mut stage, model, slot)), [Metal, Wood].map(of));
}

#[test]
fn a_mesh_shows_when_it_is_ready_and_changes_in_place() {
    let mut stage = Stage::new();
    stage.shelf.lock().unwrap().slow = true;
    let id = stage.mesh(Vec3::ZERO);
    let mut renderer = FakeRenderer::default();
    let frame = stage.frame();
    assert!(stage.extractor.is_loading() && frame.meshes.is_empty());
    assert_eq!(frame.instances[0].flags, 0);
    renderer.draw(&frame);
    drop(frame);

    stage.shelf.lock().unwrap().slow = false;
    let frame = stage.frame();
    assert_eq!(frame.meshes.len(), 1);
    let (_, first) = instance(&frame, id);
    renderer.draw(&frame);
    drop(frame);

    // The file was edited, and the next cook has another mesh under the same handle.
    let old = renderer.meshes[&first.mesh].clone();
    {
        let mut shelf = stage.shelf.lock().unwrap();
        shelf.edition += 1;
        shelf.files.insert(1, ready(Arc::new(fixtures::three_levels())));
    }
    let frame = stage.frame();
    renderer.draw(&frame);
    assert_eq!(instance(&frame, id).1.mesh, first.mesh);
    assert!(!Arc::ptr_eq(&old, &renderer.meshes[&first.mesh]));
    drop(frame);

    // Another asset is another handle, and one that can't be had is not drawn and not asked for in vain.
    stage.world.get_mut::<Mesh3D>(id).unwrap().asset = AssetPath::new("missing.glb");
    assert_eq!(stage.frame().instances[0].flags, 0);
    assert!(!stage.extractor.is_loading());
    assert!(stage.shelf.lock().unwrap().tickets[0].is_none(), "nobody uses the first one any more");
    stage.world.get_mut::<Mesh3D>(id).unwrap().asset = AssetPath::new("sheet.glb");
    let frame = stage.frame();
    assert_eq!((instance(&frame, id).1.mesh, frame.meshes.len()), (first.mesh, 1));
}

#[test]
fn a_scene_that_comes_back_sends_its_meshes_again() {
    let (mut a, mut b) = (Stage::new(), Stage::new());
    a.mesh(Vec3::ZERO);
    b.mesh(Vec3::ZERO);
    let block = place(&mut b.world, Vec3::ZERO);
    b.world.add(block, PrototypeBlock3D::default());
    let mut renderer = FakeRenderer::default();
    let mut draw = |stage: &mut Stage| {
        renderer.draw(&stage.frame());
        renderer.meshes.len()
    };
    assert_eq!((draw(&mut a), draw(&mut a)), (1, 1));
    assert_eq!((draw(&mut b), draw(&mut b)), (2, 2));
    assert_eq!((draw(&mut a), draw(&mut a)), (1, 1));
}

#[test]
fn a_lamp_is_known_by_its_name() {
    let mut stage = Stage::new();
    let lamps: Vec<_> = (0..3)
        .map(|x| {
            let lamp = place(&mut stage.world, Vec3::X * x as f32);
            (lamp, stage.world.add(lamp, OmniLight3D::default()))
        })
        .collect();
    let names = stage.frame().light_ids.clone();
    assert_eq!((names.len(), names.iter().collect::<HashSet<_>>().len()), (3, 3));
    stage.world.entity_mut(lamps[0].0).unwrap().enabled = false;
    assert_eq!(stage.frame().light_ids, names[1..]);
    stage.world.entity_mut(lamps[0].0).unwrap().enabled = true;
    assert_eq!(stage.frame().light_ids, names);
}

#[test]
fn a_view_in_a_volume_has_its_fog_and_its_colors() {
    let mut stage = Stage::new();
    let sky = place(&mut stage.world, Vec3::ZERO);
    let mut scene = Environment3D::default();
    (scene.fog.density, scene.sky.intensity) = (0.01, 0.5);
    stage.world.add(sky, scene);
    let cellar = place(&mut stage.world, Vec3::X * 100.0);
    stage.world.add(cellar, EnvironmentVolume3D { preset: AssetPath::new("cellar.environment.hor"), blend: 2.0, ..Default::default() });
    let frame = stage.frame();
    assert_eq!(frame.environment.fog_density, 0.01, "one without a shape counts nowhere");
    let number = |name: &str, value| (name.to_owned(), crate::hidl::Value::Number(value));
    let fields = vec![number("fog.density", 0.3), number("exposure.bias", 1.5), number("bloom.intensity", 0.9), number("grading.saturation", 0.2)];
    let presets = EnvironmentPresets3D::new([(AssetPath::new("cellar.environment.hor"), FieldSet3D { fields })]);
    stage.world.resources.insert(presets);
    stage.world.add(cellar, crate::physics3d::Collider3D { size: Vec3::splat(6.0), sensor: true, ..Default::default() });
    let seen = |stage: &mut Stage| {
        let frame = stage.frame();
        let settings = &frame.views[0].settings;
        (frame.environment.fog_density, frame.environment.exposure_bias, settings.bloom_intensity, settings.look.saturation, frame.environment.sky_intensity)
    };
    assert_eq!(seen(&mut stage), (0.01, 0.0, 0.3, 1.0, 0.5), "far away from it the scene is as it is");
    let camera = stage.camera;
    stage.move_to(camera, Vec3::X * 100.0);
    assert_eq!(seen(&mut stage), (0.3, 1.5, 0.9, 0.2, 0.5));
}

#[test]
fn fog_of_a_place_and_its_shafts_come_along() {
    let mut stage = Stage::new();
    let sky = place(&mut stage.world, Vec3::ZERO);
    let mut scene = Environment3D::default();
    scene.fog.shafts = 0.4;
    stage.world.add(sky, scene);
    assert_eq!(stage.frame().fog_shafts, Some(0.4));
    let pond = place(&mut stage.world, Vec3::new(3.0, 1.0, -2.0));
    stage.world.entity_mut(pond).unwrap().transform3d_mut().unwrap().scale = Vec3::new(2.0, 1.0, 0.5);
    let mist = FogVolume3D { shape: FogShape3D::Sphere, size: Vec3::new(4.0, 2.0, 6.0), density: 0.3, edge_fade: 0.5, ..Default::default() };
    stage.world.add(pond, mist);
    let seen = stage.frame().fog_volumes.clone();
    let [fog] = &seen[..] else { panic!("{seen:?}") };
    assert_eq!((fog.shape, fog.position), (crate::render3d::FogShape3D::Sphere, Vec3::new(3.0, 1.0, -2.0)));
    assert!((fog.size - Vec3::new(8.0, 2.0, 3.0)).length() < 1e-5, "{fog:?}");
    assert_eq!((fog.density, fog.edge_fade, fog.color), (0.3, 0.5, Vec3::ONE));
    // It goes on being there while nothing changes, and follows what a script writes.
    assert_eq!(stage.frame().fog_volumes, seen);
    stage.world.get_mut::<FogVolume3D>(pond).unwrap().density = 0.1;
    assert_eq!(stage.frame().fog_volumes[0].density, 0.1);
    stage.world.destroy(pond);
    assert_eq!(stage.frame().fog_volumes, []);
}

#[test]
fn lights_and_surroundings_come_along() {
    let mut stage = Stage::new();
    let sun = place(&mut stage.world, Vec3::ZERO);
    stage.world.entity_mut(sun).unwrap().transform3d_mut().unwrap().rotation = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
    stage.world.add(sun, DirectionalLight3D { illuminance: 1000.0, ..Default::default() });
    let spot = place(&mut stage.world, Vec3::Y * 3.0);
    stage.world.add(spot, SpotLight3D { color: Color::rgb8(255, 0, 0), ..Default::default() });
    let around = place(&mut stage.world, Vec3::ZERO);
    let white = Color::WHITE;
    let mut sky = Environment3D::default();
    (sky.sky.mode, sky.sky.color, sky.gi.ambient_color, sky.bloom.intensity) = (Sky3D::Color, white, white, 0.0);
    stage.world.add(around, sky);
    stage.world.add(around, ReflectionProbe3D::default());
    stage.world.add(around, LightProbeVolume3D { size: Vec3::new(6.0, 3.0, 4.0), ..Default::default() });
    let frame = stage.frame();
    let e = &frame.environment;
    assert!((Vec3::from(e.sun_direction) - Vec3::NEG_Y).length() < 1e-6, "it shines down");
    assert_eq!((e.sun_color, e.probe_count, e.tone_map), ([1000.0; 3], 1, TONE_ACES));
    // A white surface under nothing else sends back what arrives, 10,000 lux.
    assert!((e.ambient[0] * std::f32::consts::PI - 10_000.0).abs() < 0.1);
    assert_eq!(e.flags, SKY_COLOR | SUN_SHADOWS | 0xff_ffff << SKY_COLOR_SHIFT);
    assert_eq!((frame.lights.len(), frame.lights[0].kind, frame.lights[0].color), (1, LIGHT_SPOT, [800.0, 0.0, 0.0]));
    assert_eq!((frame.lights[0].position, frame.lights[0].shadow), ([0.0, 3.0, 0.0], 0));
    stage.world.get_mut::<SpotLight3D>(spot).unwrap().cast_shadows = true;
    assert_eq!(stage.frame().lights[0].shadow, LIGHT_CASTS_SHADOWS);
    assert!(!frame.views[0].settings.bloom);
    assert_eq!(frame.probes[0].half_extent, Vec3::splat(5.0));
    // Half of its size, and what it fades over outside of that.
    assert_eq!((frame.light_probes.len(), frame.light_probes[0].half_extent), (1, Vec3::new(3.5, 2.0, 2.5)));
    // Night. The moon shines in its place, and has no shadows of its own.
    stage.world.get_mut::<DirectionalLight3D>(sun).unwrap().illuminance = 0.0;
    assert_eq!(stage.frame().environment.flags & SUN_SHADOWS, 0, "what doesn't shine casts no shadows");
    let moon = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(moon, DirectionalLight3D { illuminance: 0.2, cast_shadows: false, ..Default::default() });
    let e = &stage.frame().environment;
    assert_eq!((e.sun_color, e.flags & SUN_SHADOWS), ([0.2; 3], 0));
}

#[test]
fn the_time_of_day_puts_sun_moon_and_stars_into_the_sky() {
    let mut stage = Stage::new();
    // Its own sun doesn't count as soon as the scene has a time.
    let sun = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(sun, DirectionalLight3D { illuminance: 1000.0, cast_shadows: false, ..Default::default() });
    let sky = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(sky, Environment3D::default());
    let e = stage.frame().environment;
    assert_eq!((e.sun_color, e.flags, e.stars), ([1000.0; 3], SKY_ATMOSPHERE, [0.0; 4]));

    let mut at = |hours: f32| {
        stage.world.get_mut::<Environment3D>(sky).unwrap().time_of_day = Some(hours);
        stage.frame().environment
    };
    let noon = at(12.0);
    assert_eq!((noon.sun_color, noon.flags), ([90_000.0; 3], SKY_ATMOSPHERE | SUN_SHADOWS));
    assert!(noon.sun_direction[1] < -0.8 && noon.sun_direction[2] < -0.5, "it stands high in the south, {:?}", noon.sun_direction);
    let midnight = at(0.0);
    assert_eq!(midnight.flags, SKY_ATMOSPHERE | SUN_SHADOWS | SUN_IS_MOON);
    assert!((1.0..5.0).contains(&midnight.sun_color[2]) && midnight.sun_direction[1] < -0.5, "{midnight:?}");
    assert!(Quat::from_array(midnight.stars).is_normalized() && midnight.stars != at(3.0).stars);
}

#[test]
fn a_view_has_the_look_of_the_scene_and_the_lens_of_its_own_camera() {
    let mut stage = Stage::new();
    let sky = place(&mut stage.world, Vec3::ZERO);
    let mut look = Environment3D::default();
    (look.grading.saturation, look.grading.tonemap, look.exposure.histogram_clip) = (0.5, ToneMap3D::Reinhard, 0.1);
    stage.world.add(sky, look);
    *stage.world.get_mut::<Camera3D>(stage.camera).unwrap() =
        Camera3D { aperture: Some(2.0), focal_length: Some(50.0), vignette: 0.15, ..Default::default() };
    let editor = Camera { position: Vec3::Y, rotation: Quat::IDENTITY, projection: crate::render3d::Projection3D::Perspective { fov: 60.0 }, near: 0.1 };
    let views = [ViewRequest3D::default(), ViewRequest3D { camera: Some(editor), ..Default::default() }];
    let frame = stage.extractor.extract(&stage.world, 1.0, &views);
    assert_eq!(frame.environment.tone_map, TONE_REINHARD);
    let [game, editor] = &frame.views[..] else { panic!("two views, not {}", frame.views.len()) };
    assert_eq!([game, editor].map(|view| (view.settings.look.saturation, view.settings.exposure_ignored)), [(0.5, 0.1); 2]);
    assert_eq!((game.settings.lens.aperture, game.settings.lens.vignette), (2.0, 0.15));
    assert_eq!(editor.settings.lens, crate::render3d::Lens3D::default(), "an editor looks through no lens");
}

/// From one camera to the next without a jump, and with one when somebody cuts.
#[test]
fn a_view_that_goes_over_to_another_camera_is_no_cut() {
    use crate::components3d::{CameraFade3D, SeenView3D};
    let mut stage = Stage::new();
    let door = place(&mut stage.world, Vec3::new(4.0, 0.0, 10.0));
    let look = Camera3D { active: false, vignette: 0.5, fov: 40.0, ..Default::default() };
    stage.world.add(door, look);
    stage.frame();
    stage.frame();
    let activate = |stage: &mut Stage, id: EntityId| {
        for camera in [stage.camera, door] {
            stage.world.get_mut::<Camera3D>(camera).unwrap().active = camera == id;
        }
    };
    let fade = |stage: &mut Stage, share: [f32; 2]| {
        let view = SeenView3D::of(&stage.world, stage.camera, 1.0).unwrap();
        stage.world.resources.insert(CameraFade3D { from: Some(stage.camera), view, to: door, share });
    };
    activate(&mut stage, door);
    fade(&mut stage, [0.0, 0.5]);
    // Whoever draws a frame holds it for a while. One that is dropped at once counts as never shown, and the next goes on from the one
    // before it.
    let mut held = vec![];
    let mut view = |frame: WorldFrame3D| {
        let view = &frame.views[0];
        let seen = (view.cut, view.camera.position.x, view.previous.position.x, view.settings.lens.vignette);
        held.clear();
        held.push(frame);
        seen
    };
    assert_eq!(view(stage.frame_at(0.5)), (false, 1.0, 0.0, 0.125));
    fade(&mut stage, [0.5, 1.0]);
    assert_eq!(view(stage.frame_at(0.875)), (false, 3.75, 1.0, 0.46875));
    assert_eq!(view(stage.frame()), (false, 4.0, 3.75, 0.5));
    stage.world.resources.remove::<CameraFade3D>();
    assert!(!view(stage.frame()).0, "its end is where it was already");
    let hero = stage.camera;
    activate(&mut stage, hero);
    assert_eq!(view(stage.frame()), (true, 0.0, 0.0, 0.0), "without a fade it is a cut");
    activate(&mut stage, door);
    fade(&mut stage, [0.0, 0.5]);
    assert!(!view(stage.frame()).0);
    stage.world.resources.remove::<CameraFade3D>();
    assert_eq!(view(stage.frame()), (true, 4.0, 4.0, 0.5), "and so is the end of one that is stopped halfway");
}

#[test]
fn views_of_the_caller_and_of_the_scene_mix() {
    let mut stage = Stage::new();
    stage.mesh(Vec3::ZERO);
    let own = Camera { position: Vec3::X, ..Default::default() };
    let views = [ViewRequest3D { camera: Some(own), ..Default::default() }, ViewRequest3D::default()];
    let frame = stage.extractor.extract(&stage.world, 1.0, &views);
    assert_eq!([frame.views[0].camera.position, frame.views[1].camera.position], [Vec3::X, Vec3::Z * 10.0]);
    stage.world.get_mut::<Camera3D>(stage.camera).unwrap().active = false;
    let frame = stage.extractor.extract(&stage.world, 1.0, &views);
    assert_eq!(frame.views.len(), 1, "the scene has no camera");
    assert_eq!(frame.meshes[0].0, MeshHandle(0));
}

#[test]
fn a_camera_below_a_spring_arm_stands_behind_it() {
    let mut stage = Stage::new();
    let pivot = place(&mut stage.world, Vec3::Y);
    stage.world.entity_mut(pivot).unwrap().transform3d_mut().unwrap().rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    stage.world.add(pivot, SpringArm3D { length: 3.0, ..Default::default() });
    stage.world.set_parent(stage.camera, Some(pivot)).unwrap();
    let camera = stage.world.entity_mut(stage.camera).unwrap().transform3d_mut().unwrap();
    (camera.position, camera.rotation) = (Vec3::ZERO, Quat::IDENTITY);
    let at = stage.frame().views[0].camera.position;
    assert!((at - Vec3::new(3.0, 1.0, 0.0)).length() < 1e-4, "{at}");
}

/// Draws its world itself, blended between ticks, and something in 2D over it.
struct Hall {
    in_3d: bool,
}

impl Scene for Hall {
    fn on_shown(&mut self, ctx: &mut SceneContext<'_>) {
        if self.in_3d {
            let camera = place(ctx.world, Vec3::Z);
            ctx.world.add(camera, Camera3D::default());
            let sheet = place(ctx.world, Vec3::ZERO);
            ctx.world.add(sheet, Mesh3D { asset: AssetPath::new("sheet.glb"), ..Default::default() });
        }
    }
    fn draw(&mut self, _: &mut SceneContext<'_>, frame: &mut Frame) {
        frame.canvas.fill_rect(crate::core::Rect::new(1.0, 2.0, 3.0, 4.0), Color::WHITE);
    }
}

fn engine_with(scene: Hall) -> GameEngine {
    let mut engine = GameEngine::new(EngineConfig::default());
    engine.resources.insert(Meshes3D::shared(Arc::new(Mutex::new(Shelf::default()))));
    engine.resize([800, 600], 2.0);
    engine.start(scene);
    engine
}

/// The batches of a canvas in order, with the layer after a batch that shows one.
fn batches(canvas: &crate::graphics::Canvas) -> Vec<String> {
    let records = crate::graphics::Canvas::render_snapshots([canvas]).remove(0);
    let first = |record: String| record.split(' ').next().unwrap().to_string();
    records.into_iter().map(first).filter(|word| word == "batch" || word.starts_with("GpuLayer")).collect()
}

#[test]
fn the_engine_puts_the_scene_under_everything_and_a_held_frame_keeps_it() {
    let mut engine = engine_with(Hall { in_3d: true });
    let settings = Settings3D { threshold_px: 3.0, ..Default::default() };
    engine.resources.insert(Pipeline3D { settings, ..Default::default() });
    let frame = engine.tick(1.0 / 60.0);
    let world = frame.world3d.as_ref().expect("the scene has a camera");
    assert_eq!((world.views.len(), world.views[0].extent, world.views[0].layer), (1, [800, 600], GAME_LAYER));
    assert_eq!(world.views[0].settings.threshold_px, 3.0);
    assert_eq!(batches(&frame.canvas), ["batch", "GpuLayer(0)", "batch"]);
    let held = frame.hold();
    let epoch = held.world3d.as_ref().unwrap().epoch;
    for _ in 0..5 {
        engine.tick(1.0 / 60.0);
    }
    assert_eq!(held.world3d.as_ref().unwrap().epoch, epoch);
    assert_eq!(engine.frame().world3d.as_ref().unwrap().epoch, epoch + 5);
    // Without a call the camera only cuts once.
    assert!(!engine.frame().world3d.as_ref().unwrap().views[0].cut);
    engine.scenes.commands.cut_3d();
    assert!(engine.tick(0.0).world3d.as_ref().unwrap().views[0].cut);
}

#[test]
fn a_scene_without_a_3d_camera_draws_as_it_always_did() {
    let mut engine = engine_with(Hall { in_3d: false });
    let frame = engine.tick(1.0 / 60.0);
    assert!(frame.world3d.is_none());
    assert_eq!(batches(&frame.canvas), ["batch"]);
}

/// A tree of one trunk and seven equal twigs has nine places in the list: its own, which is for far away, and one for
/// each part. They come with their meshes and go with the entity.
#[test]
fn a_tree_is_drawn_in_parts_near_by() {
    let mut stage = Stage::new();
    stage.shelf.lock().unwrap().tree = true;
    stage.extractor.share_parts(true);
    let id = stage.mesh(Vec3::X * 3.0);
    // What the twigs grow on asks for their meshes in one frame and has them in the next.
    stage.frame();
    let frame = stage.frame();
    let shown = |frame: &WorldFrame3D, kind: u32| -> Vec<(usize, GpuInstance)> {
        let of = |i: &GpuInstance| i.flags & INSTANCE_VISIBLE != 0 && i.flags & (INSTANCE_WHOLE | INSTANCE_PART) == kind;
        frame.instances.iter().copied().enumerate().filter(|(_, i)| of(i)).collect()
    };
    let (whole, parts) = (shown(&frame, INSTANCE_WHOLE), shown(&frame, INSTANCE_PART));
    assert_eq!((whole.len(), parts.len()), (1, 8));
    assert!(parts.iter().all(|(_, part)| part.user as usize == whole[0].0 && part.entity == whole[0].1.entity));
    let mut places: Vec<f32> = parts.iter().map(|(_, part)| x_of(part.world)).collect();
    places.sort_by(f32::total_cmp);
    assert_eq!(places, [3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0]);
    let hit = |at: usize| Pick3D { entity: id.index() as u32, instance: at as u32, position: Vec3::ZERO, normal: Vec3::Y, strand: None };
    assert_eq!(stage.extractor.entity_at(&hit(parts[5].0)), Some(id));
    drop(frame);

    stage.move_to(id, Vec3::X * 13.0);
    let frame = stage.frame();
    assert!(shown(&frame, INSTANCE_PART).iter().all(|(_, part)| x_of(part.world) >= 13.0));
    drop(frame);

    stage.world.destroy(id);
    let frame = stage.frame();
    assert!(frame.instances.iter().all(|i| i.flags & INSTANCE_VISIBLE == 0));
}

/// In a scene that is larger than the memory of the card every picture lacks something. Whoever opens a menu above it or closes
/// one sees no loading picture, and the game is not held.
#[test]
fn a_menu_above_a_scene_in_3d_does_not_hold_the_game() {
    use crate::SceneBelow;
    let mut engine = engine_with(Hall { in_3d: true });
    engine.resources.insert(StartWithRenderer3D::default());
    let mut renderer = FakeRenderer::default();
    // Whether the game goes on. The first frame makes the change of the scene.
    let mut goes_on = |engine: &mut GameEngine, seconds: f32| {
        let mut before = 0.0;
        for _ in 0..4 {
            before = engine.total_time;
            if let Some(world) = &engine.tick(seconds).world3d {
                renderer.draw(world);
                world.link.drew(true);
            }
        }
        engine.total_time > before
    };
    let frame = 1.0 / 60.0;
    assert!(!goes_on(&mut engine, frame));
    assert!(goes_on(&mut engine, StartWithRenderer3D::LONGEST));

    for below in [SceneBelow::Drawn, SceneBelow::Running, SceneBelow::Suspended] {
        engine.scenes.commands.push(Hall { in_3d: false }, below);
        assert!(goes_on(&mut engine, frame), "a menu opens, {below:?}");
        engine.scenes.commands.pop();
        assert!(goes_on(&mut engine, frame), "it closes, {below:?}");
        assert!(!engine.resources.contains::<StartWithRenderer3D>());
    }

    // Another scene in 3D has to be waited for, and after it the first one, which the renderer has let go of.
    engine.scenes.commands.push(Hall { in_3d: true }, SceneBelow::Suspended);
    assert!(!goes_on(&mut engine, frame));
    assert!(goes_on(&mut engine, StartWithRenderer3D::LONGEST));
    engine.scenes.commands.pop();
    assert!(!goes_on(&mut engine, frame));
    assert!(goes_on(&mut engine, StartWithRenderer3D::LONGEST));

    // One that still loads is waited for again when a text that covered it is gone.
    engine.scenes.commands.replace(Hall { in_3d: true }, None);
    assert!(!goes_on(&mut engine, frame));
    engine.scenes.commands.push(Hall { in_3d: false }, SceneBelow::Suspended);
    assert!(goes_on(&mut engine, frame));
    engine.scenes.commands.pop();
    assert!(!goes_on(&mut engine, frame));
}

/// A graphics card that is busy with something else can take ten seconds for one frame. The scene stays covered, as nothing could come
/// in that time, and for the light of the probes it stays as long as the renderer says.
#[test]
fn one_frame_that_takes_ten_seconds_does_not_show_half_a_scene() {
    let start = || {
        let mut engine = engine_with(Hall { in_3d: true });
        engine.resources.insert(StartWithRenderer3D::default());
        (engine, FakeRenderer::default())
    };
    // Whether the game is still held after a frame that took so long and lacked something, only light or more.
    let holds = |(engine, renderer): &mut (GameEngine, FakeRenderer), seconds: f32, only_light: bool| {
        if let Some(world) = &engine.tick(seconds).world3d {
            renderer.draw(world);
            world.link.drew(true);
            world.link.lacks_only_light(only_light);
        }
        engine.resources.contains::<StartWithRenderer3D>()
    };
    let mut game = start();
    assert!(holds(&mut game, 0.1, false) && (0..4).all(|_| holds(&mut game, 12.0, false)));
    assert!((0..8).any(|_| !holds(&mut game, 0.9, false)), "but not for ever");
    let mut game = start();
    assert!(holds(&mut game, 0.1, true) && (0..25).all(|_| holds(&mut game, 1.5, true)), "the renderer has its own limit for the light");
}

/// A camera that its script puts into its place with the first step, as many scripts do, and that goes on from there.
struct Walk {
    camera: Option<EntityId>,
    steps: Arc<Mutex<u32>>,
}

/// Where the camera is after so many steps. In the file of the scene it is somewhere else.
fn walked(steps: u32) -> Vec3 {
    if steps == 0 { Vec3::Z } else { Vec3::new(35.0 + steps as f32 * 0.01, 0.0, 1.0) }
}

impl Scene for Walk {
    fn on_shown(&mut self, ctx: &mut SceneContext<'_>) {
        let camera = place(ctx.world, walked(0));
        ctx.world.add(camera, Camera3D::default());
        self.camera = Some(camera);
    }
    fn fixed_update(&mut self, ctx: &mut SceneContext<'_>, _: f32) {
        let mut steps = self.steps.lock().unwrap();
        *steps += 1;
        ctx.world.entity_mut(self.camera.unwrap()).unwrap().transform3d_mut().unwrap().position = walked(*steps);
    }
    fn draw(&mut self, _: &mut SceneContext<'_>, _: &mut Frame) {}
    fn interpolates(&self) -> bool {
        true
    }
}

/// The loading picture waited for what is seen from the place that the camera has in the file of the scene. The script put it somewhere
/// else as soon as the cover was gone, and everybody saw how the plants there came.
#[test]
fn a_game_makes_its_first_step_behind_the_loading_picture() {
    let start = |waits: bool| {
        let steps = Arc::new(Mutex::new(0));
        let mut engine = GameEngine::new(EngineConfig::default());
        if waits {
            engine.resources.insert(StartWithRenderer3D::default());
        }
        engine.resize([800, 600], 1.0);
        engine.start(Walk { camera: None, steps: steps.clone() });
        (engine, steps)
    };
    for frame in [1.0 / 144.0, 1.0 / 60.0, 0.0333] {
        let ((mut engine, steps), mut renderer) = (start(true), FakeRenderer::default());
        // Where the camera is in the next picture, whether that is covered, and whether the camera moved in it.
        let mut picture = |engine: &mut GameEngine, lacks: bool| {
            let world = engine.tick(frame).world3d.as_ref().unwrap();
            renderer.draw(world);
            world.link.drew(lacks);
            let view = &world.views[0];
            (view.camera.position, view.covered, view.is_sudden())
        };
        for _ in 0..20 {
            assert_eq!(picture(&mut engine, true).0, walked(0));
        }
        let first = (0..20).map(|_| picture(&mut engine, false)).find(|(at, ..)| *at != walked(0));
        assert_eq!(first, Some((walked(1), true, true)), "the camera is in its place, and nobody has seen it anywhere else");
        // What is seen from there takes its time, and the game stands still for so long.
        for _ in 0..100 {
            assert_eq!(picture(&mut engine, true), (walked(1), true, false));
        }
        assert_eq!(*steps.lock().unwrap(), 1);
        let left = (0..20).map(|_| picture(&mut engine, false)).position(|(_, covered, _)| !covered);
        assert_eq!(left, Some(8), "it is seen after eight whole pictures");

        // From here on it is as far in every frame as a game that waited for nothing.
        let (mut other, others) = start(false);
        other.tick(frame);
        for i in 0..50 {
            let at = |engine: &mut GameEngine| engine.tick(frame).world3d.as_ref().unwrap().views[0].camera.position;
            let [seen, meant] = [at(&mut engine), at(&mut other)];
            assert_eq!(*steps.lock().unwrap(), (*others.lock().unwrap()).max(1), "frame {i} of {frame} s");
            // Until the step that was made ahead is over, the clock stands at its end.
            assert!((engine.total_time - other.total_time.max(1.0 / 60.0)).abs() < 1e-5, "frame {i} of {frame} s");
            // The other one slides to its place in the first steps. This one may be off by what a float rounds.
            assert!(seen.x > walked(1).x - 1e-3 && (i < 5 || seen.distance(meant) < 1e-3), "frame {i} of {frame} s: {seen} and {meant}");
        }
    }

    // A game that starts with a menu that holds it stays held.
    let ((mut engine, steps), mut renderer) = (start(true), FakeRenderer::default());
    engine.scenes.paused = true;
    for _ in 0..40 {
        let world = engine.tick(1.0 / 60.0).world3d.as_ref().unwrap();
        renderer.draw(world);
        world.link.drew(false);
    }
    assert!(*steps.lock().unwrap() == 0 && !engine.resources.contains::<StartWithRenderer3D>());
}

/// What begins in the first step mustn't be over when the cover goes.
#[cfg(feature = "audio")]
#[test]
fn a_sound_of_the_first_step_is_heard_once_the_loading_picture_is_gone() {
    use horizon_audio::{AudioBus, AudioMixer, Sound, SoundHandle};
    use crate::input::{InputEvent, Key};
    const RATE: u32 = 48_000;
    /// The voices of a song that begins with the scene and of a word that is said in the first step, and whether a key was held and had
    /// just gone down in each step.
    #[derive(Default)]
    struct Heard {
        voices: Vec<SoundHandle>,
        keys: Vec<[bool; 2]>,
    }
    struct Speaks(Arc<Mutex<Heard>>);
    impl Speaks {
        fn say(&self, ctx: &SceneContext<'_>, level: f32) {
            let mixer = ctx.resources.get::<Arc<AudioMixer>>().unwrap();
            let sound = Sound::from_levels(&vec![level; RATE as usize], RATE, "word").unwrap();
            self.0.lock().unwrap().voices.push(mixer.play(Some(&sound), AudioBus::Effects, 1.0, 1.0, 0.0, level == 0.5));
        }
    }
    impl Scene for Speaks {
        fn on_shown(&mut self, ctx: &mut SceneContext<'_>) {
            let camera = place(ctx.world, Vec3::Z);
            ctx.world.add(camera, Camera3D::default());
            self.say(ctx, 0.5);
        }
        fn fixed_update(&mut self, ctx: &mut SceneContext<'_>, _: f32) {
            if self.0.lock().unwrap().keys.is_empty() {
                self.say(ctx, 0.25);
            }
            self.0.lock().unwrap().keys.push([ctx.input.down(Key::Space), ctx.input.pressed(Key::Space)]);
        }
        fn draw(&mut self, _: &mut SceneContext<'_>, _: &mut Frame) {}
    }
    let (mixer, heard) = (Arc::new(AudioMixer::new(RATE)), Arc::new(Mutex::new(Heard::default())));
    let mut engine = GameEngine::new(EngineConfig::default());
    engine.resources.insert(mixer.clone());
    engine.resources.insert(StartWithRenderer3D::default());
    engine.resize([800, 600], 1.0);
    engine.start(Speaks(heard.clone()));
    engine.push_input(InputEvent::Focus(true));
    let mut renderer = FakeRenderer::default();
    let seconds = 1.0 / 60.0;
    // One frame with somebody who hammers on the space bar, and the loudest sample of its sound.
    let mut frame = |engine: &mut GameEngine, lacks: bool| {
        for down in [false, true] {
            engine.push_input(InputEvent::key(Key::Space, down));
        }
        let world = engine.tick(seconds).world3d.as_ref().unwrap();
        renderer.draw(world);
        world.link.drew(lacks);
        let covered = world.views[0].covered;
        (covered, mixer.render_frames((RATE as f32 * seconds) as usize).into_iter().fold(0.0, f32::max))
    };
    // The song plays behind the cover as always.
    while heard.lock().unwrap().keys.is_empty() {
        let (covered, level) = frame(&mut engine, false);
        assert!(covered && (level - 0.5).abs() < 0.01, "{level}");
    }
    // The first step was made with nothing pressed. Two seconds go by, twice as long as the word is.
    let word = heard.lock().unwrap().voices[1];
    for _ in 0..120 {
        let (covered, level) = frame(&mut engine, true);
        assert!(covered && (level - 0.5).abs() < 0.01, "{level}");
    }
    assert!(heard.lock().unwrap().keys == [[false; 2]] && mixer.position(word) == Some(0.0));
    let level = (0..20).map(|_| frame(&mut engine, false)).find(|(covered, _)| !covered).unwrap().1;
    assert!((level - 0.75).abs() < 0.01, "the word begins with the first frame that is seen, and it is {level}");
    let said = mixer.position(word).unwrap();
    assert!((said - f64::from(seconds)).abs() < 0.01, "{said} s of it have been heard");
    (0..3).for_each(|_| _ = frame(&mut engine, false));
    assert_eq!(heard.lock().unwrap().keys[1], [true; 2], "from then on the game hears the keys");
}

/// A cutscene that begins with the game, as its script says.
#[cfg(feature = "scripting")]
#[test]
fn a_cutscene_of_the_first_step_begins_once_the_loading_picture_is_gone() {
    use crate::assets2d::{Assets2D, SceneAssets};
    use crate::content::{ContentStore, MemorySource};
    use crate::gameplay::{GameplayHost, ScriptProject, ScriptSource, TickInput};
    use crate::input::{InputEvent, Key};
    const SCRIPT: &str = r#"behaviour Opening {
    var way: float = 0.0;
    on ready { this.begin(); }
    async func begin() { await cutscene.play(this.flight(), skip: jump, letterbox: true); }
    async func flight() {
        await scene.Far.camera.show(fade: 500ms);
        await 2s;
    }
}"#;
    const SCENE: &str = "scene 3d
entity Script { Opening opening {} }
entity Near { position: (0, 2, 10), Camera3D camera {} }
entity Far { position: (40, 4, 0), Camera3D camera { active: false } }";
    struct Plays(GameplayHost, SceneAssets);
    impl Scene for Plays {
        fn on_shown(&mut self, ctx: &mut SceneContext<'_>) {
            let spec = self.1.scene_spec("scenes/Main.scene.hor").unwrap();
            ctx.world.resources.insert(self.1.clone());
            assert!(spec.apply_with(ctx.world, self.0.registry(), Some(&self.1)).is_clean());
        }
        fn fixed_update(&mut self, ctx: &mut SceneContext<'_>, step: f32) {
            let jump = Key::Space;
            let input = TickInput::default().with("jump", 0.0, ctx.input.down(jump), ctx.input.pressed(jump));
            self.0.step(ctx.world, step, &input).unwrap_or_else(|fault| panic!("{fault}"));
            assert_eq!(self.0.take_output(), "");
        }
        fn draw(&mut self, _: &mut SceneContext<'_>, _: &mut Frame) {}
        fn interpolates(&self) -> bool {
            true
        }
    }
    let start = |waits: bool| {
        let files = [("scenes/Main.scene.hor".to_string(), SCENE.as_bytes().to_vec())];
        let source = MemorySource::from_entries(files.into_iter().collect::<std::collections::BTreeMap<_, _>>()).unwrap();
        let assets = SceneAssets::new(&Assets2D::new(Arc::new(ContentStore::new(Arc::new(source)))), "scenes/Main.scene.hor");
        let scripts = vec![ScriptSource::new("scripts/Opening.hor", SCRIPT)];
        let host = GameplayHost::for_project(ScriptProject { scripts, is_3d: true, ..Default::default() }, Some(assets.clone())).unwrap();
        let mut engine = GameEngine::new(EngineConfig::default());
        if waits {
            engine.resources.insert(StartWithRenderer3D::default());
        }
        engine.resize([800, 600], 1.0);
        engine.start(Plays(host, assets));
        engine
    };
    // How far the bars have come in, and where the image is seen from.
    let seen = |engine: &mut GameEngine| {
        let at = engine.tick(1.0 / 60.0).world3d.as_ref().unwrap().views[0].camera.position;
        let bars = engine.scenes.world().unwrap().resources.get::<horizon_camera::Letterbox>().map(|bars| bars.share);
        (bars, at)
    };
    let (mut engine, mut renderer) = (start(true), FakeRenderer::default());
    let mut covered = 0;
    loop {
        // Somebody who wants to be through with the loading picture skips nothing that they haven't seen.
        for down in [false, true, false] {
            engine.push_input(InputEvent::key(Key::Space, down));
        }
        let world = engine.tick(1.0 / 60.0).world3d.clone().unwrap();
        renderer.draw(&world);
        // For two seconds something is missing after the first step.
        let stepped = engine.total_time > 0.0;
        world.link.drew(stepped && covered < 140);
        if !world.views[0].covered {
            break;
        }
        covered += 1;
        assert!(covered < 200);
    }
    assert!(covered > 140, "the cover was gone after {covered} frames, so this says nothing");
    // The first frame that was seen is that of the first step. From there on it is as in a game that waited for nothing.
    let mut other = start(false);
    assert_eq!(engine.scenes.world().unwrap().resources.get::<horizon_camera::Letterbox>().map(|bars| bars.share), seen(&mut other).0);
    for i in 0..60 {
        let [(bars, at), (meant, there)] = [seen(&mut engine), seen(&mut other)];
        assert!(bars == meant && at.distance(there) < 1e-3, "frame {i}: {bars:?} and {meant:?}, seen from {at} and {there}");
    }
    // The bars come some steps after the script asked, so only the end shows that the cutscene played.
    let (bars, at) = seen(&mut engine);
    assert!(bars == Some([1.0, 1.0]) && at.distance(Vec3::new(40.0, 4.0, 0.0)) < 0.5, "{bars:?}, seen from {at}");
}

/// A floor with grass on it.
struct Lawn;

impl Scene for Lawn {
    fn on_shown(&mut self, ctx: &mut SceneContext<'_>) {
        let camera = place(ctx.world, Vec3::new(0.0, 1.0, 5.0));
        ctx.world.add(camera, Camera3D::default());
        let floor = place(ctx.world, Vec3::ZERO);
        ctx.world.add(floor, PrototypeBlock3D { size: Vec3::new(8.0, 1.0, 8.0), ..Default::default() });
        let grass = place(ctx.world, Vec3::ZERO);
        ctx.world.add(grass, PlantField3D { size: Vec3::splat(100.0), spacing: 0.25, ..Default::default() });
    }
    fn draw(&mut self, _: &mut SceneContext<'_>, _: &mut Frame) {}
}

#[test]
fn grass_has_grown_before_a_game_that_starts_with_its_renderer_goes_on() {
    let mut engine = GameEngine::new(EngineConfig::default());
    engine.resources.insert(Meshes3D::shared(Arc::new(Mutex::new(Shelf::default()))));
    engine.resources.insert(StartWithRenderer3D::default());
    engine.resize([800, 600], 1.0);
    engine.start(Lawn);
    let mut had_grass = |_| {
        let frame = engine.tick(1.0 / 60.0);
        let world = frame.world3d.as_ref().unwrap();
        let grown = !world.grass.is_empty();
        // However often the picture without grass was drawn, it doesn't count as whole.
        assert!(!world.link.is_whole());
        world.link.drew(false);
        grown
    };
    assert!((0..60).position(&mut had_grass).is_some_and(|frames| frames > 10));
    assert_eq!(engine.total_time, 0.0);
}

/// A film says how long each of its frames is, while meshes and shaders take as long as they take. Hundreds of frames a second were
/// a minute of film after a few seconds, and the film began without half of its scene.
#[test]
fn a_film_waits_for_its_scene_in_real_time() {
    let options = crate::CaptureOptions { frame_time: Some(0.25), ..Default::default() };
    let mut engine = engine_with(Hall { in_3d: true }).with_capture(options);
    engine.resources.insert(StartWithRenderer3D::default());
    for _ in 0..300 {
        engine.tick(0.01);
    }
    assert!(engine.resources.contains::<StartWithRenderer3D>(), "three seconds have gone by");
    engine.tick(StartWithRenderer3D::LONGEST);
    assert!(!engine.resources.contains::<StartWithRenderer3D>());
    assert_eq!(engine.total_time, 0.25, "from then on each frame is as long as it says");
}

/// The loading screen covers a scene that isn't whole, fades out over its first whole frame and is gone then.
#[test]
fn a_loading_screen_is_there_until_the_scene_is_whole() {
    use crate::loading::LoadingExt;
    let start = |options: crate::CaptureOptions| {
        let mut engine = engine_with(Hall { in_3d: true }).with_capture(options);
        engine.resources.insert(StartWithRenderer3D::default());
        (engine, FakeRenderer::default())
    };
    // How much lies over the scene, and whether it is still waited for.
    let picture = |(engine, renderer): &mut (GameEngine, FakeRenderer), lacks: bool| {
        let frame = engine.tick(0.05);
        let world = frame.world3d.as_ref().unwrap();
        renderer.draw(world);
        world.link.drew(lacks);
        let over = frame.ui_canvas.len();
        (over, engine.resources.contains::<StartWithRenderer3D>())
    };
    let mut game = start(crate::CaptureOptions::default());
    let ground = picture(&mut game, true);
    assert!(ground.1 && ground.0 > 0, "nobody sees half a scene");
    let (most, _) = (0..20).map(|_| picture(&mut game, true)).max().unwrap();
    assert!(most > 10, "the mark, the texts and the line: {most}");
    let whole = (0..40).map(|_| picture(&mut game, false)).find(|(_, waits)| !waits).unwrap();
    assert!(whole.0 > 10, "it is still there over the first whole frame");
    let over: Vec<_> = (0..5).map(|_| picture(&mut game, false).0).collect();
    assert!(over[0] > 10 && over[4] == 0, "and gone after 0.15 s: {over:?}");

    // Each frame of a film counts.
    let mut film = start(crate::CaptureOptions { frame_time: Some(0.05), ..Default::default() });
    (0..20).for_each(|_| _ = picture(&mut film, true));
    let whole = (0..40).map(|_| picture(&mut film, false)).find(|(_, waits)| !waits).unwrap();
    assert_eq!(whole.0, 0);

    // Who wants none has only the color of the window over the scene.
    let mut plain = start(crate::CaptureOptions::default());
    plain.0.loading().configure_screen(|screen| screen.enabled = false);
    assert!((0..20).all(|_| picture(&mut plain, true) == (1, true)));
}

#[test]
fn a_game_that_starts_with_its_renderer_is_held_until_the_time_is_up_without_one() {
    let mut engine = engine_with(Hall { in_3d: true });
    engine.resources.insert(StartWithRenderer3D::default());
    for _ in 0..3 {
        // It is held at its first moment, and there is a picture to load for.
        let frame = engine.tick(1.0 / 60.0);
        assert!(frame.world3d.as_ref().unwrap().views[0].covered);
        assert_eq!(engine.total_time, 0.0);
    }
    assert!(!engine.scenes.paused);
    let frame = engine.tick(StartWithRenderer3D::LONGEST);
    assert!(!frame.world3d.as_ref().unwrap().views[0].covered);
    assert!(engine.total_time > 0.0);
    assert!(!engine.resources.contains::<StartWithRenderer3D>());

    // The scene after it is held as well, and stays covered as long.
    let before = engine.total_time;
    engine.scenes.commands.replace(Hall { in_3d: true }, Some(crate::SceneTransition::fade(0.1)));
    for _ in 0..10 {
        engine.tick(1.0 / 60.0);
    }
    let covered = engine.total_time;
    assert!(covered > before && covered < before + 0.15);
    for _ in 0..30 {
        engine.tick(1.0 / 60.0);
    }
    assert!(engine.scenes.is_transitioning() && engine.total_time == covered);
    // After a second the loading picture is there in place of the cover, and the game is still held.
    for _ in 0..40 {
        engine.tick(1.0 / 60.0);
    }
    assert!(!engine.scenes.is_transitioning() && engine.total_time == covered);
    assert!(engine.resources.contains::<StartWithRenderer3D>());
    engine.tick(StartWithRenderer3D::LONGEST);
    for _ in 0..10 {
        engine.tick(1.0 / 60.0);
    }
    assert!(!engine.scenes.is_transitioning() && engine.total_time > covered);

    // With a picture it goes on once nothing is lacking in it, or some seconds after the last thing was loaded.
    let mut start = StartWithRenderer3D::default();
    let (some, none) = ((3, 5), (0, 0));
    assert!(start.waits(false, some, 0, false, false, 10.0) && start.waits(true, some, 0, false, false, 25.0));
    assert!(start.waits(true, none, 7, false, false, 4.0) && start.waits(true, none, 7, false, false, 9.0));
    assert!(!start.clone().waits(true, none, 7, true, false, 0.1) && !start.clone().waits(true, none, 7, false, false, 4.0));
    // More pages of geometry are a reason to wait on, but not those that only take the place of others.
    assert!(!start.clone().waits(true, none, 6, false, false, 4.0) && start.waits(true, none, 8, false, false, 4.0));
    assert!(start.waits(true, none, 7, false, false, 9.0) && !start.waits(true, none, 8, false, false, 4.0));

    // However slow a computer is, it is waited for as long as something still arrives.
    let mut slow = StartWithRenderer3D::default();
    assert!((1..10).rev().all(|left| slow.waits(true, (left, 5), 0, false, false, StartWithRenderer3D::LONGEST - 1.0)));
    assert!(slow.waits(true, (1, 5), 0, false, false, StartWithRenderer3D::LONGEST - 1.0));
    assert!(!slow.waits(true, (1, 5), 0, false, false, 2.0));
    // While a worker is busy, no news is no reason to start without a large tree. One that hangs doesn't hold the game for ever,
    // and neither does a computer that can't draw.
    let mut cooks = StartWithRenderer3D::default();
    assert!((0..14).all(|_| cooks.waits(true, (1, 0), 0, false, true, StartWithRenderer3D::LONGEST)));
    assert!(!cooks.clone().waits(true, (1, 0), 0, false, false, 1.0) && !cooks.clone().waits(false, (1, 0), 0, false, true, 1.0));
    assert!(!cooks.waits(true, (1, 0), 0, false, true, 3.0 * StartWithRenderer3D::LONGEST));

    // Nothing is said about cooking before a model takes longer than reading a cooked one does. From then on it stays.
    let mut told = StartWithRenderer3D::default();
    let mut cooks = |left| {
        told.waits(true, left, 0, false, true, 2.5);
        told.cooks()
    };
    assert_eq!([(3, 0), (3, 0), (3, 0), (1, 0), (0, 4)].map(&mut cooks), [false, false, true, true, true]);

    let mut flat = engine_with(Hall { in_3d: false });
    flat.resources.insert(StartWithRenderer3D::default());
    flat.tick(1.0 / 60.0);
    assert!(flat.total_time > 0.0);
}

struct GrownHouse {
    asset: &'static str,
    climbs: bool,
}

impl Scene for GrownHouse {
    fn on_shown(&mut self, ctx: &mut SceneContext<'_>) {
        let camera = place(ctx.world, Vec3::new(0.0, 1.5, 6.0));
        ctx.world.add(camera, Camera3D::default());
        let house = place(ctx.world, Vec3::ZERO);
        ctx.world.add(house, Mesh3D { asset: AssetPath::new(self.asset), ..Default::default() });
        ctx.world.add(
            house,
            Growth3D {
                amount: 0.9,
                max_height: 0.0,
                damp_side: 0.0,
                patch_size: 0.0,
                climbs: self.climbs,
                plants: if self.climbs { vec!["ivy.glb".into()] } else { vec![] },
                plant_density: 1.0,
                ..Default::default()
            },
        );
    }
    fn draw(&mut self, _: &mut SceneContext<'_>, _: &mut Frame) {}
}

fn house_collision() -> crate::render3d::nanite::CollisionMesh {
    let side = |z: f32| [[-2.0, 0.0, z], [2.0, 0.0, z], [2.0, 3.0, z], [-2.0, 3.0, z]];
    let positions: Vec<[f32; 3]> = side(0.2).into_iter().chain(side(-0.2)).collect();
    let indices = vec![[0, 1, 2], [0, 2, 3], [4, 6, 5], [4, 7, 6]];
    crate::render3d::nanite::CollisionMesh { positions: positions.into(), indices: indices.into(), ..Default::default() }
}

#[test]
fn start_waits_for_surface_growth_before_showing_the_scene() {
    let shelf = Arc::new(Mutex::new(Shelf { slow: true, ..Default::default() }));
    shelf.lock().unwrap().collisions.insert(AssetPath::new("house.glb"), house_collision());
    let mut engine = GameEngine::new(EngineConfig::default());
    engine.resources.insert(Meshes3D::shared(shelf.clone()));
    engine.resources.insert(StartWithRenderer3D::default());
    engine.start(GrownHouse { asset: "house.glb", climbs: true });
    let mut renderer = FakeRenderer::default();

    // While the house model is still loading, startup stays held and growth awaits its model.
    for _ in 0..12 {
        let frame = engine.tick(1.0 / 60.0);
        let world = frame.world3d.as_ref().unwrap();
        renderer.draw(world);
        world.link.drew(false);
        assert!(engine.resources.contains::<StartWithRenderer3D>(), "must hold while growth waits for its model");
        assert_eq!(engine.total_time, 0.0);
    }
    assert!(engine.scenes.world().unwrap().resources.get::<Growths3D>().unwrap().awaits_models());

    // Once the model arrives, startup keeps waiting until cover and climbing plants are extracted into the first uncovered frame.
    shelf.lock().unwrap().slow = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut first_uncovered_growth = None;
    while engine.resources.contains::<StartWithRenderer3D>() {
        assert!(std::time::Instant::now() < deadline, "startup with growth never finished");
        let frame = engine.tick(1.0 / 60.0);
        let world = frame.world3d.as_ref().unwrap();
        renderer.draw(world);
        world.link.drew(false);
        if !world.views[0].covered && first_uncovered_growth.is_none() {
            first_uncovered_growth = Some(world.growths.iter().any(|set| set.kinds.iter().any(|kind| !kind.cover.is_empty())));
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(first_uncovered_growth, Some(true), "first uncovered frame alone must already contain growth cover");
    let growths = engine.scenes.world().unwrap().resources.get::<Growths3D>().unwrap();
    assert!(!growths.awaits_models() && !growths.is_growing());
}

#[test]
fn start_does_not_hang_on_a_missing_growth_model_and_logs_its_name() {
    let shelf = Arc::new(Mutex::new(Shelf::default()));
    let mut engine = GameEngine::new(EngineConfig::default());
    engine.resources.insert(Meshes3D::shared(shelf));
    engine.resources.insert(StartWithRenderer3D::default());
    engine.start(GrownHouse { asset: "missing.glb", climbs: false });
    let mut renderer = FakeRenderer::default();

    let mut ticks = 0;
    while engine.resources.contains::<StartWithRenderer3D>() && ticks < 40 {
        let frame = engine.tick(1.0 / 60.0);
        let world = frame.world3d.as_ref().unwrap();
        renderer.draw(world);
        world.link.drew(false);
        ticks += 1;
    }
    assert!(!engine.resources.contains::<StartWithRenderer3D>(), "missing model held startup for {ticks} ticks");
    assert!(ticks < 40, "missing model took too many ticks ({ticks})");
    let growths = engine.scenes.world().unwrap().resources.get::<Growths3D>().unwrap();
    assert!(!growths.awaits_models());
    let growth_id = engine
        .scenes
        .world()
        .unwrap()
        .query::<Growth3D>()
        .next()
        .and_then(|(id, _)| {
            engine
                .scenes
                .world()
                .unwrap()
                .entity(id)?
                .component_infos()
                .find(|info| engine.scenes.world().unwrap().component::<Growth3D>(info.id).is_some())
                .map(|info| info.id)
        })
        .unwrap();
    assert!(matches!(growths.status(growth_id), GrowthStatus::ModelFailed(_)), "got {:?}", growths.status(growth_id));
    let logged = crate::core::logging::logger()
        .buffer()
        .snapshot()
        .into_iter()
        .any(|record| record.message.contains("missing.glb"));
    assert!(logged, "missing growth model name must be logged");
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
#[test]
fn single_frame_render_waits_for_and_contains_growth() {
    let shelf = Arc::new(Mutex::new(Shelf::default()));
    shelf.lock().unwrap().collisions.insert(AssetPath::new("house.glb"), house_collision());
    let mut engine = GameEngine::new(EngineConfig::default());
    engine.resources.insert(Meshes3D::shared(shelf));
    engine.start(GrownHouse { asset: "house.glb", climbs: false });
    let mut renderer = FakeRenderer::default();

    // First tick starts the frame just as GameEngine::render does (no StartWithRenderer3D).
    let frame = engine.tick(1.0 / 60.0);
    let world = frame.world3d.as_ref().unwrap();
    renderer.draw(world);
    world.link.drew(false);

    // Repeat tick_still until neither preparing_3d nor is_whole lacks anything.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut final_has_growth = false;
    loop {
        assert!(std::time::Instant::now() < deadline, "single-frame render never settled");
        let (preparing, _) = engine.preparing_3d();
        let whole = engine.seen_3d().is_some_and(|scene| scene.is_whole());
        if preparing == 0 && whole {
            break;
        }
        let frame = engine.tick_still();
        let world = frame.world3d.as_ref().unwrap();
        renderer.draw(world);
        world.link.drew(false);
        final_has_growth = world.growths.iter().any(|set| set.kinds.iter().any(|kind| !kind.cover.is_empty()));
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(final_has_growth, "settled single-frame render must contain growth cover");
}
