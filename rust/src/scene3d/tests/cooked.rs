//! With the real cook service: files in a project folder, cooked on workers while frames go by.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use super::*;
use crate::assets3d::CookService;
use crate::core::threading::WorkScheduler;
use crate::nature::Weather;
use crate::physics3d::{Collider3D, ColliderShape3D, Filter, Physics3D, RigidBody3D};
use crate::scene::Entity;

pub(super) struct Project(pub(super) PathBuf);

impl Project {
    /// A square at a height of 1, painted by its own material, and two pictures.
    pub(super) fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let name = format!("horizon-scene3d-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        let project = Self(std::env::temp_dir().join(name));
        std::fs::create_dir_all(&project.0).unwrap();
        let floor = "mtllib floor.mtl\nv -5 1 -5\nv 5 1 -5\nv 5 1 5\nv -5 1 5\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\n\
                     usemtl paint\nf 1/1 4/4 3/3\nf 1/1 3/3 2/2\n";
        project.write("floor.obj", floor);
        project.write("floor.mtl", "newmtl paint\nKd 1 1 1\nmap_Kd paint.png\n");
        for (name, red) in [("paint.png", 200), ("other.png", 90)] {
            let rgba = [red, 10, 10, 255].repeat(16);
            crate::Capture { width: 4, height: 4, rgba }.save_png(project.0.join(name)).unwrap();
        }
        project
    }
    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap();
    }
    pub(super) fn library(&self) -> Meshes3D {
        Meshes3D::new(CookService::new(&self.0, WorkScheduler::new(3)))
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(60), "{what} takes too long");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Someone with strands of hair, and nothing else that asks for files before the first step of the game.
struct Portrait;

impl Scene for Portrait {
    fn on_shown(&mut self, ctx: &mut SceneContext<'_>) {
        let camera = place(ctx.world, Vec3::Z * 10.0);
        ctx.world.add(camera, Camera3D::default());
        let figure = place(ctx.world, Vec3::ZERO);
        ctx.world.add(figure, Mesh3D { asset: AssetPath::new("floor.obj"), ..Default::default() });
        ctx.world.add(figure, Hair3D { groom: AssetPath::new("figure.groom"), ..Default::default() });
    }
    fn draw(&mut self, _: &mut SceneContext<'_>, _: &mut Frame) {}
}

/// A film draws its first moment again and again until nothing is missing, and only then the time goes on. The groom was asked for with the
/// first step of the physics, so the film began with the hair cards, and a short one never had anything else. A game was held for ten
/// seconds behind its loading screen, as a held game makes no step.
#[test]
fn a_film_and_a_game_begin_with_the_strands_of_their_figures() {
    let project = Project::new();
    std::fs::write(project.0.join("figure.groom"), hair::groom("hair", &["Head"]).write()).unwrap();
    let seen = [true, false].map(|is_film| {
        let mut engine = GameEngine::new(EngineConfig::default());
        engine.resources.insert(project.library());
        engine.resources.insert(StartWithRenderer3D::default());
        engine.resize([800, 600], 1.0);
        engine.start(Portrait);
        let mut renderer = FakeRenderer::default();
        let mut held = 0.0;
        engine.tick(1.0 / 60.0);
        until("the loading screen", || {
            if let Some(world) = &engine.frame().world3d {
                renderer.draw(world);
                world.link.drew(false);
            }
            if !engine.resources.contains::<StartWithRenderer3D>() {
                return true;
            }
            if is_film {
                engine.tick_still();
            } else {
                engine.tick(1.0 / 60.0);
                held += 1.0 / 60.0;
            }
            false
        });
        let files = engine.scenes.world().unwrap().resources.get::<LookFiles3D>();
        (files.is_some_and(|files| files.groom(&AssetPath::new("figure.groom")).is_some()), held)
    });
    let [(in_film, _), (in_game, held)] = seen;
    // Reading the files takes a few seconds on a busy disk. Without the strands the game was held for ten.
    assert!(in_film && in_game && held < 9.0, "strands at the start of a film: {in_film}, of a game: {in_game}, which was held for {held:.1} seconds");
}

/// A script puts someone into the scene in the middle of a film. Each frame of a film is drawn again as long as a groom is still to come.
#[test]
fn a_figure_that_comes_later_has_its_groom_before_the_next_moment() {
    let project = Project::new();
    std::fs::write(project.0.join("figure.groom"), hair::groom("hair", &["Head"]).write()).unwrap();
    let worker = WorkScheduler::new(1);
    let mut engine = GameEngine::new(EngineConfig::default());
    engine.resources.insert(Meshes3D::new(CookService::new(&project.0, Arc::clone(&worker)).never_more()));
    engine.resize([800, 600], 1.0);
    engine.start(Yard);
    engine.tick(1.0 / 60.0);
    assert_eq!(engine.seen_3d().unwrap().grooms_to_load(), 0);
    let (entered, ready) = std::sync::mpsc::channel();
    let (release, held) = std::sync::mpsc::channel::<()>();
    worker.start("hold-groom", "Hold the groom reader", move |_| {
        let _ = entered.send(());
        let _ = held.recv();
        Ok(())
    }, None, false);
    ready.recv_timeout(Duration::from_secs(10)).expect("waiting for the groom reader to be held");
    let world = engine.scenes.world_mut().unwrap();
    let figure = place(world, Vec3::ZERO);
    let path = AssetPath::new("figure.groom");
    world.add(figure, Mesh3D { asset: AssetPath::new("floor.obj"), ..Default::default() });
    world.add(figure, Hair3D { groom: path.clone(), ..Default::default() });
    let is_there = |engine: &GameEngine| engine.scenes.world().unwrap().resources.get::<LookFiles3D>().is_some_and(|files| files.groom(&path).is_some());
    engine.tick_still();
    assert!(!is_there(&engine), "the groom reader is still held");
    assert_eq!(engine.seen_3d().unwrap().grooms_to_load(), 1, "the film must wait for the groom");
    drop(release);
    until("the groom", || {
        engine.tick_still();
        let to_load = engine.seen_3d().unwrap().grooms_to_load();
        assert_eq!(to_load == 0, is_there(&engine), "{to_load} grooms are still to come");
        to_load == 0
    });
}

struct Yard;

impl Scene for Yard {
    fn on_shown(&mut self, ctx: &mut SceneContext<'_>) {
        let camera = place(ctx.world, Vec3::Z * 10.0);
        ctx.world.add(camera, Camera3D::default());
        let floor = place(ctx.world, Vec3::ZERO);
        ctx.world.add(floor, Mesh3D { asset: AssetPath::new("floor.obj"), ..Default::default() });
        ctx.world.add(floor, Collider3D { shape: ColliderShape3D::Mesh, ..Default::default() });
    }
    fn draw(&mut self, _: &mut SceneContext<'_>, _: &mut Frame) {}
}

#[test]
fn a_cooked_mesh_collides_in_the_engine_loop() {
    let project = Project::new();
    let mut engine = GameEngine::new(EngineConfig::default());
    engine.resources.insert(project.library());
    engine.resize([800, 600], 1.0);
    engine.start(Yard);
    until("the floor", || {
        engine.tick(1.0 / 60.0);
        let physics = engine.scenes.world().unwrap().resources.get::<Physics3D>();
        physics.is_some_and(|p| p.raycast(Vec3::new(1.0, 5.0, 0.5), Vec3::NEG_Y, 10.0, Filter::default()).is_some())
    });
    let world = engine.scenes.world_mut().unwrap();
    let ball = place(world, Vec3::new(1.0, 3.0, 0.5));
    world.add(ball, RigidBody3D::default());
    world.add(ball, Collider3D { shape: ColliderShape3D::Sphere, radius: 0.5, ..Default::default() });
    for _ in 0..180 {
        engine.tick(1.0 / 60.0);
    }
    let height = engine.scenes.world().unwrap().entity(ball).unwrap().transform3d().unwrap().position.y;
    assert!((height - 1.5).abs() < 0.02, "the ball lies on the floor: {height}");
}

/// What a test of the scripts or a run without a window may have: a floor and something that breaks, and no camera.
struct Cellar;

impl Scene for Cellar {
    fn on_shown(&mut self, ctx: &mut SceneContext<'_>) {
        let floor = place(ctx.world, Vec3::ZERO);
        ctx.world.add(floor, Mesh3D { asset: AssetPath::new("floor.obj"), ..Default::default() });
        ctx.world.add(floor, Collider3D { shape: ColliderShape3D::Mesh, ..Default::default() });
        let wall = place(ctx.world, Vec3::Y * 2.0);
        ctx.world.add(wall, PrototypeBlock3D { size: Vec3::new(3.0, 2.0, 0.3), ..Default::default() });
        ctx.world.add(wall, Breakable3D::default());
        let ball = place(ctx.world, Vec3::new(4.0, 1.6, 4.0));
        ctx.world.add(ball, RigidBody3D::default());
        ctx.world.add(ball, Collider3D { shape: ColliderShape3D::Sphere, radius: 0.5, ..Default::default() });
    }
    fn draw(&mut self, _: &mut SceneContext<'_>, _: &mut Frame) {}
}

#[test]
fn a_scene_without_a_camera_has_its_models_and_pieces_before_the_first_tick() {
    let project = Project::new();
    let mut engine = GameEngine::new(EngineConfig::default());
    engine.resources.insert(project.library());
    engine.resize([800, 600], 1.0);
    engine.start(Cellar);
    engine.scenes.paused = true;
    engine.tick(0.0);
    until("the floor and the wall", || !engine.loads_models());
    engine.scenes.paused = false;
    let world = engine.scenes.world_mut().unwrap();
    let find = |world: &World, is: fn(&Entity) -> bool| world.iter().find(|(_, entity)| is(entity)).unwrap().0;
    let wall = find(world, |entity| entity.components::<Breakable3D>().next().is_some());
    let ball = find(world, |entity| entity.components::<RigidBody3D>().next().is_some());
    world.resources.get_mut::<Physics3D>().unwrap().shatter(wall, None, None);
    for _ in 0..60 {
        engine.tick(1.0 / 60.0);
    }
    let world = engine.scenes.world().unwrap();
    assert!(world.resources.get::<Physics3D>().unwrap().is_broken(wall), "it was cut in time");
    let height = world.entity(ball).unwrap().transform3d().unwrap().position.y;
    assert!((height - 1.5).abs() < 0.02, "the ball lies on the floor: {height}");
}

#[test]
fn a_dragged_door_is_cut_step_by_step_and_only_its_last_place_is_kept() {
    let project = Project::new();
    let cached = || {
        let files = std::fs::read_dir(project.0.join(crate::assets3d::CACHE_DIRECTORY)).into_iter().flatten().flatten();
        files.filter(|file| file.path().extension().is_some_and(|kind| kind == "hmesh")).count()
    };
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&project.library()));
    let (wall, door) = wall_with_door(&mut stage.world);
    let mut renderer = FakeRenderer::default();
    let mut draw = |stage: &mut Stage| {
        let frame = stage.frame();
        let shown = frame.instances.iter().filter(|i| i.flags & INSTANCE_VISIBLE != 0).count();
        renderer.draw(&frame);
        (shown, frame.meshes.len())
    };
    until("the wall", || draw(&mut stage).0 == 1);
    assert_eq!(cached(), 1);
    let (mut steps, mut at) = (0, 0.0);
    until("three steps of the drag", || {
        at += 0.001;
        stage.move_to(door, Vec3::new(at, -0.5, 0.0));
        let (shown, sent) = draw(&mut stage);
        assert_eq!(shown, 1, "the wall never blinks");
        steps += sent;
        steps >= 3
    });
    assert_eq!(cached(), 1, "a drag doesn't fill the disk");
    until("the end of the drag", || {
        draw(&mut stage);
        cached() == 2 && !stage.extractor.is_loading()
    });
    instance(&stage.frame(), wall);
}

#[test]
fn textures_are_drawn_once_the_renderer_has_them_and_survive_a_lost_device() {
    let project = Project::new();
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&project.library()));
    let floor = stage.mesh(Vec3::ZERO);
    stage.world.get_mut::<Mesh3D>(floor).unwrap().asset = AssetPath::new("floor.obj");
    let mut renderer = FakeRenderer::default();
    // The map of the floor. No frame may name a texture that the renderer doesn't have.
    let map = |stage: &mut Stage, renderer: &mut FakeRenderer| {
        let frame = stage.frame();
        renderer.draw(&frame);
        let instance = frame.instances[0];
        if instance.flags & INSTANCE_VISIBLE == 0 {
            return 0;
        }
        let material = frame.materials[frame.instance_materials[instance.material_base as usize] as usize];
        let map = material.base_color_map as u16;
        assert!(map == 0 || renderer.meshes.is_empty() || renderer.textures.contains_key(&map), "{map:#x}");
        map
    };
    until("the model's own texture", || map(&mut stage, &mut renderer) != 0);
    let own = map(&mut stage, &mut renderer);
    assert!(!stage.extractor.is_loading());
    assert!(stage.frame().textures.is_empty(), "a texture is sent once");
    let red = |renderer: &FakeRenderer, map: u16| {
        let texture = &renderer.textures[&map];
        (texture.size, texture.mips[0][0])
    };
    assert_eq!(red(&renderer, own), (512, 200));

    // A component names another picture.
    let paint = Material3D { maps: MaterialMaps3D { base_color: AssetPath::new("other.png"), ..Default::default() }, ..Default::default() };
    let component = stage.world.add(floor, paint).unwrap();
    // It may get the place that the other one gave back.
    until("the named texture", || {
        let map = map(&mut stage, &mut renderer);
        map != 0 && red(&renderer, map) == (512, 90)
    });
    let other = map(&mut stage, &mut renderer);

    drop(renderer);
    let mut renderer = FakeRenderer::default();
    until("the texture on the new device", || {
        map(&mut stage, &mut renderer) != 0 && !renderer.meshes.is_empty() && !stage.extractor.is_loading()
    });
    assert_eq!((map(&mut stage, &mut renderer), red(&renderer, other)), (other, (512, 90)));

    // One that isn't there is no texture, and nothing waits for it.
    stage.world.get_mut::<Material3D>(floor).unwrap().maps.base_color = AssetPath::new("missing.png");
    until("the missing texture", || map(&mut stage, &mut renderer) == 0 && !stage.extractor.is_loading());
    stage.world.remove(component);
    until("the model's own texture again", || map(&mut stage, &mut renderer) != 0);
}

/// A view that stands still is drawn only as long as it says that something is to come. By then its textures have all of their detail,
/// and not only when somebody moves the camera.
#[test]
fn a_view_at_rest_goes_on_until_its_textures_are_sharp() {
    let project = Project::new();
    let rgba = [200, 10, 10, 255].repeat(2048 * 2048);
    crate::Capture { width: 2048, height: 2048, rgba }.save_png(project.0.join("paint.png")).unwrap();
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&project.library()));
    let floor = stage.mesh(Vec3::ZERO);
    stage.world.get_mut::<Mesh3D>(floor).unwrap().asset = AssetPath::new("floor.obj");
    stage.move_to(stage.camera, Vec3::Z * 6.0);
    let mut renderer = FakeRenderer::default();
    renderer.draw(&stage.frame());
    let mut frame = stage.frame();
    until("rest", || {
        renderer.draw(&frame);
        frame = stage.frame();
        !stage.extractor.is_settling()
    });
    let at = frame.instance_materials[frame.instances[0].material_base as usize];
    let map = frame.materials[at as usize].base_color_map as u16;
    renderer.draw(&frame);
    assert_eq!(renderer.textures.get(&map).map(|texture| texture.size), Some(2048));
}

#[test]
fn a_texture_in_another_size_moves_nothing() {
    let project = Project::new();
    let rgba = [200, 10, 10, 255].repeat(2048 * 2048);
    crate::Capture { width: 2048, height: 2048, rgba }.save_png(project.0.join("paint.png")).unwrap();
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&project.library()));
    let floor = stage.mesh(Vec3::ZERO);
    stage.world.get_mut::<Mesh3D>(floor).unwrap().asset = AssetPath::new("floor.obj");
    stage.move_to(stage.camera, Vec3::Z * 1000.0);
    let mut renderer = FakeRenderer::default();
    // Where the material is, how large its picture is, and whether the frame counts something as moved.
    let look = |stage: &mut Stage, renderer: &mut FakeRenderer| {
        let frame = stage.frame();
        renderer.draw(&frame);
        let base = frame.instances[0].material_base;
        let size = frame.instance_materials.get(base as usize).map_or(0, |at| {
            let map = frame.materials[*at as usize].base_color_map as u16;
            renderer.textures.get(&map).map_or(0, |texture| texture.size)
        });
        (base, size, !frame.moved.is_empty())
    };
    until("the first size", || look(&mut stage, &mut renderer).1 == 512 && !stage.extractor.is_loading());
    let (base, _, moved) = look(&mut stage, &mut renderer);
    assert!(!moved, "it has come to rest");
    let mut away = 1000.0;
    for wanted in [1024, 2048] {
        until("the next size", || {
            // Nearer until it is worth more texels, and then no further.
            if !stage.extractor.is_sharpening() && away > 6.0 {
                away *= 0.9;
                stage.move_to(stage.camera, Vec3::Z * away);
                // Put there and not on its way, or textures would come for the place where it seems to go.
                stage.extractor.cut();
            }
            // Of thousands with the same texture none is looked at. The camera is, when it has moved.
            let still = stage.extractor.is_sharpening();
            let (at, size, moved) = look(&mut stage, &mut renderer);
            assert!(!still || stage.extractor.visited() <= 1, "{} are looked at", stage.extractor.visited());
            assert!(!moved && at == base, "{size} at {away} m moves the floor to {at} from {base}");
            assert!(size <= wanted);
            size == wanted
        });
    }

    // What really changes still counts.
    stage.move_to(floor, Vec3::X);
    assert_eq!((look(&mut stage, &mut renderer).2, stage.frame().moved.is_empty()), (true, false));
    until("rest", || !look(&mut stage, &mut renderer).2);
    let paint = |red: f32, map: &str| Material3D {
        base_color: glam::Vec4::new(red, 1.0, 1.0, 1.0),
        maps: MaterialMaps3D { base_color: AssetPath::new(map), ..Default::default() },
        ..Default::default()
    };
    stage.world.add(floor, paint(1.0, "paint.png"));
    assert!(look(&mut stage, &mut renderer).2, "another material");
    until("rest", || !look(&mut stage, &mut renderer).2);
    stage.world.get_mut::<Material3D>(floor).unwrap().base_color.x = 0.5;
    assert!(look(&mut stage, &mut renderer).2, "another colour");
    until("rest", || !look(&mut stage, &mut renderer).2);
    stage.world.get_mut::<Material3D>(floor).unwrap().maps.base_color = AssetPath::new("other.png");
    until("another picture", || {
        let (_, size, moved) = look(&mut stage, &mut renderer);
        size == 512 && moved
    });
}

#[test]
fn painted_ground_shows_at_once_and_goes_over_to_its_file() {
    use crate::components3d::{Terrain3D, TerrainLayer3D, GroundMasks3D, GroundPaint, GroundPart3D};
    use crate::render3d::nanite::gpu::CLASS_GROUND;
    let project = Project::new();
    let library = project.library();
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&library));
    let floor = stage.mesh(Vec3::ZERO);
    stage.world.get_mut::<Mesh3D>(floor).unwrap().asset = AssetPath::new("floor.obj");
    let path = AssetPath::new("mask.png");
    stage.world.add(floor, Terrain3D { mask: path.clone(), size: glam::Vec2::splat(10.0), ..Default::default() });
    stage.world.add(floor, TerrainLayer3D { base_color_map: AssetPath::new("other.png"), ..Default::default() });
    stage.world.add(floor, TerrainLayer3D { paint: GroundPart3D::Green, ..Default::default() });
    let mut renderer = FakeRenderer::default();
    // The handle of the mask, the pixel in its middle and one at a side, and whether something counts as moved.
    let look = |stage: &mut Stage, renderer: &mut FakeRenderer| {
        let frame = stage.frame();
        renderer.draw(&frame);
        let instance = frame.instances[0];
        if instance.flags & INSTANCE_VISIBLE == 0 {
            return (0, [0; 3], [0; 3], true);
        }
        let ground = frame.materials[frame.instance_materials[instance.material_base as usize] as usize];
        assert_eq!(ground.shader_class, CLASS_GROUND);
        assert!(ground.reserved[0] >= 0.0 && ground.reserved[1] < 0.0 && ground.reserved[2] >= 0.0);
        let map = ground.base_color_map as u16;
        let pixel = |x: usize| {
            let Some(texture) = renderer.textures.get(&map) else { return [0; 3] };
            let at = (texture.size as usize / 2 * texture.size as usize + x * texture.size as usize / 8) * 4;
            [0, 1, 2].map(|channel| texture.mips[0][at + channel])
        };
        (map, pixel(4), pixel(1), !frame.moved.is_empty())
    };
    until("the floor", || look(&mut stage, &mut renderer).0 == 0 && !stage.extractor.is_loading());

    // The file isn't there yet, and what is painted shows all the same.
    let mut paint = GroundPaint::new([512, 512], glam::Vec2::splat(10.0));
    paint.dab(glam::Vec2::ZERO, 1.0, GroundPart3D::Green, 1.0, 1.0);
    let (green, black) = ([0, 254, 0], [0; 3]);
    stage.world.resources.get_or_default::<GroundMasks3D>().paint(&path, &paint, None);
    until("the painted mask", || look(&mut stage, &mut renderer).0 != 0);
    let (map, middle, side, _) = look(&mut stage, &mut renderer);
    assert!(middle[1] >= green[1] && side == black, "{middle:?} {side:?}");
    until("rest", || !look(&mut stage, &mut renderer).3);
    let stroke = paint.dab(glam::Vec2::new(-3.75, 0.0), 0.5, GroundPart3D::Red, 1.0, 1.0);
    stage.world.resources.get_or_default::<GroundMasks3D>().paint(&path, &paint, stroke);
    let (now, middle, side, moved) = look(&mut stage, &mut renderer);
    assert!(now == map && !moved && middle[1] >= green[1] && side[0] >= 254, "{middle:?} {side:?}");

    // Until the file is ready the painted one stays, and nothing else is seen in between.
    std::fs::write(project.0.join("mask.png"), paint.png()).unwrap();
    stage.world.resources.get_or_default::<GroundMasks3D>().let_go(&path);
    until("the file", || {
        let (now, middle, side, _) = look(&mut stage, &mut renderer);
        assert!(middle[1] >= green[1] && side[0] >= 254, "{now} {middle:?} {side:?}");
        now != map
    });
    // Another stroke, and the file changes as a watcher would say it.
    let stroke = paint.dab(glam::Vec2::new(-3.75, 0.0), 0.5, GroundPart3D::Base, 1.0, 1.0);
    stage.world.resources.get_or_default::<GroundMasks3D>().paint(&path, &paint, stroke);
    let (painted, _, side, _) = look(&mut stage, &mut renderer);
    let (painted, side) = if side == black { (painted, side) } else { let next = look(&mut stage, &mut renderer); (next.0, next.2) };
    assert_eq!(side, black);
    std::fs::write(project.0.join("mask.png"), paint.png()).unwrap();
    stage.world.resources.get_or_default::<GroundMasks3D>().let_go(&path);
    until("the new file", || {
        let (now, middle, side, _) = look(&mut stage, &mut renderer);
        assert!(middle[1] >= green[1] && side == black, "the old file shows: {now} {middle:?} {side:?}");
        now != painted
    });
}

/// A layer whose colors are still on their way isn't there yet, or it would be white until they come. One whose file is missing shows its
/// plain color as soon as that is known.
#[test]
fn a_layer_of_the_ground_is_never_white_while_its_colors_are_on_their_way() {
    use crate::components3d::{GroundPart3D, Terrain3D, TerrainLayer3D};
    let project = Project::new();
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&project.library()));
    let floor = stage.mesh(Vec3::ZERO);
    stage.world.get_mut::<Mesh3D>(floor).unwrap().asset = AssetPath::new("floor.obj");
    stage.world.add(floor, Terrain3D { size: glam::Vec2::splat(10.0), ..Default::default() });
    stage.world.add(floor, TerrainLayer3D::default());
    let mut renderer = FakeRenderer::default();
    // For the green and the blue layer the map of its colors, or nothing if the ground doesn't have the layer. Nothing at all before there is
    // a floor.
    let look = |stage: &mut Stage, renderer: &mut FakeRenderer| {
        let frame = stage.frame();
        renderer.draw(&frame);
        let instance = frame.instances[0];
        let material = |place: u32| frame.materials[place as usize];
        let ground = (instance.flags & INSTANCE_VISIBLE != 0).then(|| material(frame.instance_materials[instance.material_base as usize]))?;
        let layer = |place: f32| (place >= 0.0).then(|| material(place as u32).base_color_map);
        Some([layer(ground.reserved[2]), layer(ground.reserved[3])])
    };
    until("the floor", || look(&mut stage, &mut renderer) == Some([None, None]) && !stage.extractor.is_loading());
    let layer = |paint, map: &str| TerrainLayer3D { paint, base_color_map: AssetPath::new(map), ..Default::default() };
    stage.world.add(floor, layer(GroundPart3D::Green, "other.png"));
    stage.world.add(floor, layer(GroundPart3D::Blue, "nobody_has_it.png"));
    let mut waited = 0;
    until("both layers", || {
        let Some([green, blue]) = look(&mut stage, &mut renderer) else { return false };
        assert_ne!(green, Some(0), "it is white in frame {waited}");
        waited += 1;
        green.is_some() && blue == Some(0)
    });
    assert!(waited > 1, "the texture was there at once, so nothing was tested");
}

/// Somebody begins a new mask, and its file comes only when the scene is saved.
#[test]
fn a_mask_that_is_painted_is_not_missed_before_it_is_saved() {
    use crate::components3d::{GroundMasks3D, GroundPaint, GroundPart3D, Terrain3D, TerrainLayer3D};
    let project = Project::new();
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&project.library()));
    let floor = stage.mesh(Vec3::ZERO);
    stage.world.get_mut::<Mesh3D>(floor).unwrap().asset = AssetPath::new("floor.obj");
    let path = AssetPath::new("never_saved.png");
    stage.world.add(floor, Terrain3D { mask: path.clone(), size: glam::Vec2::splat(10.0), ..Default::default() });
    stage.world.add(floor, TerrainLayer3D::default());
    stage.world.add(floor, TerrainLayer3D { paint: GroundPart3D::Green, ..Default::default() });
    let mut paint = GroundPaint::new([512, 512], glam::Vec2::splat(10.0));
    paint.dab(glam::Vec2::ZERO, 1.0, GroundPart3D::Green, 1.0, 1.0);
    stage.world.resources.get_or_default::<GroundMasks3D>().paint(&path, &paint, None);
    let missed = || {
        let said = crate::core::logging::logger().buffer().snapshot();
        said.iter().filter(|record| record.message.contains("never_saved.png")).count()
    };
    let mut renderer = FakeRenderer::default();
    let mut look = || {
        let frame = stage.frame();
        renderer.draw(&frame);
        frame.instances[0].flags & INSTANCE_VISIBLE != 0 && !stage.extractor.is_loading()
    };
    until("the painted mask", &mut look);
    for _ in 0..3 {
        look();
    }
    assert_eq!(missed(), 0);
    // Nobody paints any more and there is still no file.
    stage.world.resources.get_or_default::<GroundMasks3D>().let_go(&path);
    until("a word about the file", || {
        renderer.draw(&stage.frame());
        missed() == 1
    });
}

#[test]
fn textures_come_in_the_format_that_the_device_reads() {
    use crate::render3d::TextureFormat3D::{self, Bc7, Rgba8};
    let project = Project::new();
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&project.library()));
    let floor = stage.mesh(Vec3::ZERO);
    stage.world.get_mut::<Mesh3D>(floor).unwrap().asset = AssetPath::new("floor.obj");
    // The second floor has its picture from a component.
    let named = stage.mesh(Vec3::X * 20.0);
    stage.world.get_mut::<Mesh3D>(named).unwrap().asset = AssetPath::new("floor.obj");
    stage.world.add(named, Material3D { maps: MaterialMaps3D { base_color: AssetPath::new("other.png"), ..Default::default() }, ..Default::default() });

    // Without a renderer nobody knows which format to load.
    let ready = |frame: &WorldFrame3D| frame.instances.iter().all(|i| i.flags & INSTANCE_VISIBLE != 0);
    until("the meshes", || ready(&stage.frame()));
    std::thread::sleep(Duration::from_millis(50));
    assert!(stage.frame().textures.is_empty() && stage.extractor.is_loading());

    // Each device is another one than that before it.
    let mut shows = |mut renderer: FakeRenderer, format: TextureFormat3D| {
        let mut maps = vec![];
        until("both textures", || {
            let frame = stage.frame();
            assert!(!ready(&frame) || frame.instances.len() == 2);
            // The first frame is made before the new device has said anything.
            if renderer.epoch != 0 {
                assert!(frame.textures.iter().all(|part| part.texture.format == format));
            }
            renderer.draw(&frame);
            let material = |i: &GpuInstance| frame.instance_materials[i.material_base as usize] as usize;
            maps = frame.instances.iter().map(|i| frame.materials[material(i)].base_color_map as u16).collect();
            !stage.extractor.is_loading() && maps.iter().all(|map| *map != 0)
        });
        assert_ne!(maps[0], maps[1]);
        for map in maps {
            let texture = &renderer.textures[&map];
            assert_eq!((texture.format, texture.size), (format, 512));
            let bytes = if format == Bc7 { 512 * 512 } else { 512 * 512 * 4 };
            assert_eq!(texture.mips[0].len(), bytes);
        }
    };
    shows(FakeRenderer::default(), Rgba8);
    shows(FakeRenderer::with_bc7(), Bc7);
    shows(FakeRenderer::with_bc7(), Bc7);
    shows(FakeRenderer::default(), Rgba8);
}

/// The same mesh and the same textures are used by the next scene, so neither is read or sent again, whatever happens to
/// the first scene. The other texture of the first one makes room for one that only the second has.
#[test]
fn the_next_scene_goes_on_with_what_is_on_the_card() {
    let project = Project::new();
    let library = project.library();
    let scene = |maps: &[&str]| {
        let mut stage = Stage::new();
        stage.extractor.set_library(Some(&library));
        for (at, map) in maps.iter().enumerate() {
            let floor = stage.mesh(Vec3::X * 20.0 * at as f32);
            stage.world.get_mut::<Mesh3D>(floor).unwrap().asset = AssetPath::new("floor.obj");
            stage.world.add(floor, Material3D { maps: MaterialMaps3D { base_color: AssetPath::new(*map), ..Default::default() }, ..Default::default() });
        }
        stage
    };
    let mut renderer = FakeRenderer::with_bc7();
    let mut sent = 0;
    // Draws until everything is there, and gives the red of each texture as the card has it.
    let mut show = |stage: &mut Stage, sent: &mut usize| {
        let mut maps = vec![];
        until("the scene", || {
            let frame = stage.frame();
            *sent += frame.textures.len();
            renderer.draw(&frame);
            // What isn't there yet has no materials either.
            if frame.instances.iter().any(|i| i.flags & INSTANCE_VISIBLE == 0) {
                return false;
            }
            let material = |i: &GpuInstance| frame.instance_materials[i.material_base as usize] as usize;
            maps = frame.instances.iter().map(|i| frame.materials[material(i)].base_color_map as u16).collect();
            !stage.extractor.is_loading() && maps.iter().all(|map| *map != 0)
        });
        let looks = maps.iter().map(|map| renderer.textures[map].mips.last().unwrap().clone()).collect::<Vec<_>>();
        (looks, renderer.meshes.values().next().unwrap().clone())
    };
    let mut first = scene(&["paint.png", "other.png"]);
    let (looks, mesh) = show(&mut first, &mut sent);
    assert!(sent >= 2 && looks[0] != looks[1]);

    // The first one is still there, but another one is shown, which has them the other way round.
    let mut second = scene(&["other.png", "paint.png"]);
    sent = 0;
    let (now, same) = show(&mut second, &mut sent);
    assert_eq!((now, sent), (vec![looks[1].clone(), looks[0].clone()], 0));
    assert!(Arc::ptr_eq(&mesh, &same));
    // Back again, and then one that begins after all others have gone.
    assert_eq!(show(&mut first, &mut sent).0, looks);
    assert_eq!(sent, 0);
    drop((first, second));
    let mut third = scene(&["other.png"]);
    let (now, same) = show(&mut third, &mut sent);
    assert_eq!((now, sent), (vec![looks[1].clone()], 0));
    assert!(Arc::ptr_eq(&mesh, &same), "the library still had it");
}

#[test]
fn a_model_gets_its_wind_without_a_gap() {
    let project = Project::new();
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&project.library()));
    let floor = stage.mesh(Vec3::ZERO);
    let mut renderer = FakeRenderer::default();
    let mut wind = |stage: &mut Stage, kind: WindKind3D, sway: f32| {
        let mesh = stage.world.get_mut::<Mesh3D>(floor).unwrap();
        (mesh.asset, mesh.wind, mesh.sway) = (AssetPath::new("floor.obj"), kind, sway);
        let mut shown = false;
        until("the mesh for this wind", || {
            let frame = stage.frame();
            let flags = frame.instances[0].flags;
            renderer.draw(&frame);
            let now = flags & INSTANCE_VISIBLE != 0;
            assert!(now || !shown && kind == WindKind3D::None, "it never blinks");
            shown = now;
            now && !stage.extractor.is_loading()
        });
        let frame = stage.frame();
        let sways = frame.instances[0].flags & INSTANCE_SWAYS != 0;
        assert_eq!((frame.wind.blows(), stage.extractor.sways()), (sways, sways), "only what sways keeps an editor awake");
        (frame.instances[0].mesh, sways)
    };
    let sky = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(sky, Weather { wind: 0.5, ..Default::default() });
    let still = wind(&mut stage, WindKind3D::None, 1.0);
    let grass = wind(&mut stage, WindKind3D::Grass, 1.0);
    let tree = wind(&mut stage, WindKind3D::Tree, 1.0);
    let far = wind(&mut stage, WindKind3D::Tree, 2.0);
    assert_eq!([still.1, grass.1, tree.1, far.1], [false, true, true, true]);
    assert!(still.0 != grass.0 && grass.0 != tree.0 && tree.0 != far.0);
    assert_eq!(wind(&mut stage, WindKind3D::Tree, 0.0), still, "not moved at all is the still mesh");
    assert_eq!(wind(&mut stage, WindKind3D::None, 1.0), still);
    wind(&mut stage, WindKind3D::Tree, 1.0);
    stage.world.destroy(floor);
    stage.frame();
    assert!(!stage.extractor.sways(), "nothing is left to move");
}

/// The list of instances never gets shorter, and what is behind its end isn't drawn.
#[test]
fn a_jump_from_one_field_to_another_makes_the_list_no_longer() {
    let project = Project::new();
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&project.library()));
    for x in [0.0, 1000.0] {
        let ground = place(&mut stage.world, Vec3::new(x, -0.5, 0.0));
        stage.world.add(ground, PrototypeBlock3D { size: Vec3::new(50.0, 1.0, 50.0), ..Default::default() });
        let field = place(&mut stage.world, Vec3::X * x);
        stage.world.add(field, PlantField3D { size: Vec3::new(40.0, 4.0, 40.0), ..Default::default() });
        stage.world.add(field, PlantKind3D { asset: AssetPath::new("floor.obj"), scale: 0.02, draw_distance: 40.0, ..Default::default() });
    }
    // Textures only come once there is a renderer that says what it reads.
    let mut renderer = FakeRenderer::default();
    let mut seen_at = |x: f32| {
        stage.move_to(stage.camera, Vec3::X * x);
        let ask = [ViewRequest3D::default()];
        let mut frame = stage.extractor.extract(&stage.world, 1.0, &ask);
        until("the plants", || {
            Plants3D::find_ground(&mut stage.world);
            let anew = Plants3D::grow(&mut stage.world, stage.extractor.grass());
            frame = stage.extractor.extract(&stage.world, 1.0, &ask);
            renderer.draw(&frame);
            !anew && !stage.extractor.is_loading() && !stage.world.resources.get::<Plants3D>().unwrap().is_growing()
        });
        let plants = frame.instances.iter().filter(|instance| instance.flags & INSTANCE_VISIBLE != 0 && instance.flags & INSTANCE_WHOLE != 0);
        (plants.count(), frame.instances.len())
    };
    let first = seen_at(0.0);
    let other = seen_at(1000.0);
    assert!(first.0 > 300 && other.0 > 300, "{first:?}, {other:?}");
    // Whichever of the two comes first in the walk, one of these jumps goes to it.
    let ways = [seen_at(0.0), seen_at(1000.0), seen_at(0.0)];
    assert!(ways.iter().all(|way| way.1 == other.1), "{first:?}, {other:?}, {ways:?}");
    assert_eq!(ways[0].0, first.0);
}

/// A terrain can have its field and the plants beside its layers. The blades have the color of the ground there, also once the
/// models of the plants are ready, which come after it.
#[test]
fn blades_do_not_take_the_color_of_the_plants_beside_them() {
    let project = Project::new();
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&project.library()));
    let ground = place(&mut stage.world, Vec3::new(0.0, -0.5, 0.0));
    let block = PrototypeBlock3D { size: Vec3::new(50.0, 1.0, 50.0), material: "slate".into(), ..Default::default() };
    stage.world.add(ground, block);
    stage.world.add(ground, PlantField3D { size: Vec3::new(20.0, 4.0, 20.0), ..Default::default() });
    let kind = PlantKind3D { asset: AssetPath::new("floor.obj"), scale: 0.02, draw_distance: 40.0, ..Default::default() };
    stage.world.add(ground, kind);
    let mut renderer = FakeRenderer::default();
    let mut frame = stage.frame();
    until("the plants", || {
        Plants3D::find_ground(&mut stage.world);
        let anew = Plants3D::grow(&mut stage.world, stage.extractor.grass());
        frame = stage.frame();
        renderer.draw(&frame);
        !anew && !stage.extractor.is_loading() && !stage.world.resources.get::<Plants3D>().unwrap().is_growing()
    });
    let plants = frame.instances.iter().filter(|instance| instance.flags & INSTANCE_WHOLE != 0);
    assert!(plants.count() > 100);
    let below: Vec<_> = frame.grass[0].earths.iter().map(|earth| frame.materials[earth.material as usize].base_color).collect();
    assert_eq!(below, [block_material("slate").base_color]);
}

/// Kinds of plants are one component and many instances. Fewer stand there in a lower quality, none where the camera is far away, and
/// never more around it than the renderer has room for.
#[test]
fn plants_of_a_field_are_there_around_the_camera() {
    let project = Project::new();
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&project.library()));
    let ground = place(&mut stage.world, Vec3::new(0.0, -0.5, 0.0));
    stage.world.add(ground, PrototypeBlock3D { size: Vec3::new(100.0, 1.0, 100.0), ..Default::default() });
    let field = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(field, PlantField3D { size: Vec3::new(80.0, 4.0, 80.0), ..Default::default() });
    let plant = PlantKind3D { asset: AssetPath::new("floor.obj"), scale: 0.02, draw_distance: 20.0, ..Default::default() };
    stage.world.add(field, plant.clone());
    // Textures only come once there is a renderer that says what it reads.
    let mut renderer = FakeRenderer::default();
    let mut shown = |stage: &mut Stage, foliage: f32| {
        let settings = Settings3D { foliage, ..Default::default() };
        let ask = [ViewRequest3D { settings, ..ViewRequest3D::default() }];
        let mut frame = stage.extractor.extract(&stage.world, 1.0, &ask);
        until("the plants", || {
            Plants3D::find_ground(&mut stage.world);
            let anew = Plants3D::grow(&mut stage.world, stage.extractor.grass());
            frame = stage.extractor.extract(&stage.world, 1.0, &ask);
            renderer.draw(&frame);
            !anew && !stage.extractor.is_loading() && !stage.world.resources.get::<Plants3D>().unwrap().is_growing()
        });
        let plants = frame.instances.iter().filter(|instance| instance.flags & INSTANCE_VISIBLE != 0 && instance.flags & INSTANCE_PART != 0 && instance.flags & INSTANCE_WHOLE != 0);
        plants.map(|plant| (plant.world.map(|row| row[3].to_bits()), f32::from_bits(plant.user))).collect::<Vec<_>>()
    };
    let all = shown(&mut stage, 1.0);
    assert!(all.len() > 500, "{}", all.len());
    // The last ones to come end first.
    assert!(all.iter().all(|(_, reach)| (13.9..20.1).contains(reach)));
    let few = shown(&mut stage, 0.35);
    let part = few.len() as f32 / all.len() as f32;
    assert!((0.3..0.4).contains(&part) && few.iter().all(|(at, _)| all.iter().any(|(other, _)| at == other)), "{part}");
    assert_eq!(shown(&mut stage, 0.0).len(), 0);
    // Nobody far away sees them, and they come back.
    stage.move_to(stage.camera, Vec3::new(0.0, 0.0, 300.0));
    assert_eq!(shown(&mut stage, 1.0).len(), 0);
    stage.move_to(stage.camera, Vec3::Z * 10.0);
    let mut back = shown(&mut stage, 1.0);
    let mut before = all.clone();
    back.sort_unstable_by_key(|plant| plant.0);
    before.sort_unstable_by_key(|plant| plant.0);
    assert_eq!(back, before);

    // However dense another field is, far away it takes no room from this one.
    let other = place(&mut stage.world, Vec3::X * 1000.0);
    stage.world.add(other, PrototypeBlock3D { size: Vec3::new(50.0, 1.0, 50.0), ..Default::default() });
    let dense = place(&mut stage.world, Vec3::new(1000.0, 0.5, 0.0));
    stage.world.add(dense, PlantField3D { size: Vec3::new(40.0, 4.0, 40.0), ..Default::default() });
    stage.world.add(dense, PlantKind3D { spacing: 0.1, weight: 1.0, draw_distance: 200.0, ..plant.clone() });
    back = shown(&mut stage, 1.0);
    back.sort_unstable_by_key(|plant| plant.0);
    assert_eq!(back, before);
    stage.world.destroy(dense);

    // A view without perspective, as the editor has it from above, stands a kilometre away and sees them all the same.
    let above = |height: f32| Camera {
        position: Vec3::Y * 1000.0,
        rotation: Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
        projection: crate::render3d::Projection3D::Orthographic { height },
        near: 0.03,
    };
    let mut seen = |height: f32| {
        let ask = [ViewRequest3D { camera: Some(above(height)), ..ViewRequest3D::default() }];
        let frame = stage.extractor.extract(&stage.world, 1.0, &ask);
        frame.instances.iter().filter(|instance| instance.flags & INSTANCE_WHOLE != 0 && instance.flags & INSTANCE_VISIBLE != 0).count()
    };
    assert!(seen(12.0) > 100, "{}", seen(12.0));
    assert_eq!(seen(80.0), 0, "from as far as that nobody sees them");

    // A hundred on a square metre up to 40 m away are far too many.
    *stage.world.get_mut::<PlantKind3D>(field).unwrap() = PlantKind3D { spacing: 0.1, weight: 1.0, draw_distance: 40.0, ..plant.clone() };
    stage.move_to(stage.camera, Vec3::ZERO);
    let around = |plants: &[([u32; 3], f32)]| plants.iter().filter(|(at, reach)| Vec3::from(at.map(f32::from_bits)).length() < *reach).count();
    let crowd = shown(&mut stage, 2.0);
    let near = around(&crowd);
    assert!((100_000..QUEUE_CAP as usize * 6 / 10).contains(&near), "{near} of {}", crowd.len());

    // Bushes that hide somebody stand there from everywhere, in every quality.
    *stage.world.get_mut::<PlantKind3D>(field).unwrap() = PlantKind3D { scales_with_quality: false, spacing: 2.0, ..plant };
    stage.move_to(stage.camera, Vec3::new(0.0, 0.0, 300.0));
    let bushes = shown(&mut stage, 0.35);
    assert!(bushes.len() > 500 && bushes == shown(&mut stage, 2.0), "{}", bushes.len());
    stage.world.destroy(field);
    assert_eq!(shown_without(&mut stage), 0);
}

fn shown_without(stage: &mut Stage) -> usize {
    stage.frame().instances.iter().filter(|instance| instance.flags & INSTANCE_WHOLE != 0 && instance.flags & INSTANCE_VISIBLE != 0).count()
}

/// A trunk of 3 metres with a branch to the right, both flat and seen from the front.
fn flat_tree() -> String {
    let mut text = String::new();
    let mut strip = |count: usize, at: &dyn Fn(f32) -> [Vec3; 2]| {
        for i in 0..=count {
            for Vec3 { x, y, z } in at(i as f32 / count as f32) {
                text += &format!("v {x} {y} {z}\n");
            }
        }
        for _ in 0..count {
            text += "f -4 -3 -1 -2\n";
        }
    };
    // A face counts back from the last corner, so each piece of a strip comes with its own four.
    for i in 0..24 {
        strip(1, &|t| [-0.2, 0.2].map(|x| Vec3::new(x, (i as f32 + t) / 8.0, 0.0)));
        strip(1, &|t| [2.7, 2.5].map(|y| Vec3::new(0.2 + (i as f32 + t) / 16.0, y, 0.0)));
    }
    text
}

#[test]
#[ignore = "needs a GPU"]
fn a_tree_moves_in_the_wind_of_its_scene() {
    use crate::graphics::GraphicsDevice;
    use crate::render3d::{GpuLayer, HeldStill};
    use crate::scene3d::link::SceneRenderer3D;

    let project = Project::new();
    project.write("tree.obj", &flat_tree());
    let (device, _) = pollster::block_on(GraphicsDevice::request_3d(&GraphicsDevice::instance_3d(), None)).unwrap();
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&project.library()));
    stage.move_to(stage.camera, Vec3::new(0.0, 1.5, 6.0));
    let tree = stage.mesh(Vec3::ZERO);
    stage.world.get_mut::<Mesh3D>(tree).unwrap().asset = AssetPath::new("tree.obj");
    let sun = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(sun, DirectionalLight3D { cast_shadows: false, ..Default::default() });
    let sky = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(sky, Environment3D::default());
    stage.world.add(sky, Weather::default());

    let mut renderer = SceneRenderer3D::on(&device);
    renderer.render_mut().hold_still(HeldStill { jitter: Some(glam::Vec2::ZERO), noise: Some(0) });
    let mut picture = |stage: &mut Stage, seconds: f64| {
        stage.extractor.set_time(seconds);
        let settings = Settings3D { taa: false, auto_exposure: false, ..Default::default() };
        let view = ViewRequest3D { extent: [640, 480], settings, ..Default::default() };
        let mut calm = 0;
        until("a picture with everything in it", || {
            let frame = stage.extractor.extract(&stage.world, 1.0, &[view.clone()]);
            let mut encoder = device.encoder("wind");
            renderer.draw(&mut encoder, &frame);
            device.submit(encoder);
            device.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
            let busy = stage.extractor.is_loading() || renderer.render().stats().pages_missing > 0;
            calm = if busy { 0 } else { calm + 1 };
            calm > 8
        });
        let layer = renderer.layers().get(GpuLayer::default()).unwrap().texture().clone();
        let layout = horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(640 * 4), rows_per_image: None };
        let staging = device.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: None,
            size: 640 * 480 * 4,
            usage: horizon_gpu::BufferUsages::COPY_DST | horizon_gpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.encoder("read back");
        let to = horizon_gpu::TexelCopyBufferInfo { buffer: &staging, layout };
        encoder.copy_texture_to_buffer(layer.as_image_copy(), to, layer.size());
        device.submit(encoder);
        staging.slice(..).map_async(horizon_gpu::MapMode::Read, |mapped| mapped.unwrap());
        device.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
        staging.slice(..).get_mapped_range().unwrap().to_vec()
    };
    let mut moved = |stage: &mut Stage, wind: WindKind3D, strength: f32| {
        stage.world.get_mut::<Mesh3D>(tree).unwrap().wind = wind;
        stage.world.get_mut::<Weather>(sky).unwrap().wind = strength;
        let [first, second] = [1.0, 2.3].map(|seconds| picture(stage, seconds));
        assert!(first.as_chunks::<4>().0.iter().any(|pixel| *pixel != first[..4]), "something is drawn");
        first.as_chunks::<4>().0.iter().zip(second.as_chunks::<4>().0).filter(|(a, b)| a != b).count()
    };
    assert_eq!(moved(&mut stage, WindKind3D::None, 1.0), 0, "no plant");
    let tree = moved(&mut stage, WindKind3D::Tree, 1.0);
    println!("{tree} pixels change in a storm");
    assert!(tree > 200, "only {tree} pixels change");
    assert_eq!(moved(&mut stage, WindKind3D::Tree, 0.0), 0, "no wind");
}
