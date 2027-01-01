//! A loading screen waits for geometry that is on its way, however slow the disk is, and not for geometry that can't come. Run with
//! `HORIZON_GPU_TEST=1 cargo test -p horizon --features nanite --lib scene3d::tests::waits -- --ignored`.

use std::io;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::gpu::boulder;
use super::*;
use crate::assets3d::CookTicket;
use crate::graphics::GraphicsDevice;
use crate::render3d::Stats3D;
use crate::render3d::nanite::{Coarsest, NaniteMesh, PageSource, PlantSway};
use crate::scene3d::link::{Scenes3D, SceneRenderer3D};
use crate::scene3d::meshes::{MeshLibrary3D, MeshState3D};

/// What the disk does that the stones lie on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Disk {
    Quick,
    /// It has to start turning. Three seconds long it brings nothing, much longer than a loading screen waits for what can't come, and then
    /// everything.
    Slow,
    /// Only the coarsest level of a stone can be read.
    Damaged,
}

/// A stone with pages of its own, like every other.
struct Stone {
    mesh: Arc<NaniteMesh>,
    disk: Disk,
    /// When the first page was asked for.
    asked: Arc<OnceLock<Instant>>,
}

/// Seconds until the slow disk turns.
const TURNS_AFTER: f32 = 3.0;

impl PageSource for Stone {
    fn read_page(&self, page: u32, into: &mut [u8]) -> io::Result<()> {
        match self.disk {
            Disk::Quick => {}
            Disk::Slow => {
                let turns = *self.asked.get_or_init(Instant::now) + Duration::from_secs_f32(TURNS_AFTER);
                std::thread::sleep(turns.saturating_duration_since(Instant::now()));
            }
            Disk::Damaged => return Err(io::ErrorKind::InvalidData.into()),
        }
        self.mesh.read_page(page, into)
    }
}

impl MeshAsset for Stone {
    fn header(&self) -> &HMeshHeader {
        self.mesh.header()
    }
    fn clusters(&self) -> &[GpuClusterHeader] {
        self.mesh.clusters()
    }
    fn bvh(&self) -> &[GpuBvhNode] {
        self.mesh.bvh()
    }
    fn pages(&self) -> &[HMeshPage] {
        self.mesh.pages()
    }
    fn page_parents(&self) -> &[u32] {
        self.mesh.page_parents()
    }
    fn coarsest(&self) -> Option<Coarsest<'_>> {
        self.mesh.coarsest()
    }
}

/// Every file is another stone.
struct Stones(Vec<ReadyMesh3D>, Box<dyn Fn() -> ReadyMesh3D + Send>);

impl MeshLibrary3D for Stones {
    fn request(&mut self, _: MeshSource, _: Option<PlantSway>) -> CookTicket {
        self.0.push(self.1());
        CookTicket(self.0.len() as u64)
    }
    fn replace(&mut self, _: CookTicket, _: MeshSource, _: Keep) -> bool {
        false
    }
    fn is_replacing(&self, _: CookTicket) -> bool {
        false
    }
    fn state(&self, ticket: CookTicket) -> MeshState3D {
        MeshState3D::Ready(self.0[ticket.0 as usize - 1].clone())
    }
    fn version(&self) -> u64 {
        0
    }
    fn release(&mut self, _: CookTicket) {}
}

/// What a scene had when its loading screen went.
#[derive(Debug)]
struct Shown {
    seconds: f32,
    resident: u32,
    missing: u32,
    goes_without: bool,
    /// Seconds from the first frame with as many pages as there were in the end.
    after_the_last: f32,
    /// Pixels of error, and the most that there were behind the cover.
    error: f32,
    most_error: f32,
}

/// The error that the stones are asked for with.
const ERROR: f32 = 0.04;

/// Sixty stones side by side, all of them in view, with an error so small that they need nearly all of their pages. With `few_stay` all but
/// six go once the memory has been too small for so long that everything is drawn much coarser.
fn show(device: &GraphicsDevice, mesh: &Arc<NaniteMesh>, room: u64, disk: Disk, mut few_stay: bool) -> Shown {
    let asked = Arc::new(OnceLock::new());
    let mesh = mesh.clone();
    let stone = move || ready(Arc::new(Stone { mesh: mesh.clone(), disk, asked: asked.clone() }));
    let library = Meshes3D::shared(Arc::new(Mutex::new(Stones(vec![], Box::new(stone)))));
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&library));
    stage.move_to(stage.camera, Vec3::new(0.0, 0.0, 13.0));
    let mut stones = vec![];
    for i in 0..60 {
        let id = stage.mesh(Vec3::new((i % 10) as f32 * 2.2 - 9.9, (i / 10) as f32 * 2.2 - 5.5, 0.0));
        stage.world.get_mut::<Mesh3D>(id).unwrap().asset = AssetPath::new(&format!("stone{i}.glb"));
        stones.push(id);
    }
    stage.extractor.cover(true);
    let settings = Settings3D { geometry_heap_bytes: room, threshold_px: ERROR, triangle_budget: 0, auto_exposure: false, ..Settings3D::default() };
    let view = ViewRequest3D { extent: [1280, 720], settings, ..Default::default() };
    let mut renderer = SceneRenderer3D::on(device);
    let started = Instant::now();
    let mut most = (0, started);
    let (mut stats, mut most_error) = (Stats3D::default(), 0.0f32);
    loop {
        let frame = stage.extractor.extract(&stage.world, 1.0, &[view.clone()]);
        let mut encoder = device.encoder("stones");
        renderer.draw(&mut encoder, &frame);
        device.submit(encoder);
        device.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
        let [resident, missing] = stage.extractor.pages();
        if resident > most.0 {
            most = (resident, Instant::now());
        }
        stage.extractor.read_stats(&mut stats);
        most_error = most_error.max(stats.error_px);
        if few_stay && stats.error_px > ERROR * 3.0 {
            stones.drain(6..).for_each(|id| _ = stage.world.destroy(id));
            few_stay = false;
        } else if !few_stay && stage.extractor.is_whole() {
            let [seconds, after_the_last] = [started, most.1].map(|since| since.elapsed().as_secs_f32());
            let goes_without = stage.extractor.goes_without_pages();
            return Shown { seconds, resident, missing, goes_without, after_the_last, error: stats.error_px, most_error };
        }
        assert!(started.elapsed() < Duration::from_secs(50), "{disk:?} with {room} bytes: it still waits with {resident} pages there and {missing} missing");
        std::thread::sleep(Duration::from_millis(4));
    }
}

#[test]
#[ignore = "needs a GPU"]
fn a_loading_screen_waits_for_a_slow_disk_but_not_for_a_full_memory() {
    let (device, _) = pollster::block_on(GraphicsDevice::request_3d(&GraphicsDevice::instance_3d(), None)).unwrap();
    let mesh = Arc::new(boulder());
    let [plenty, slow, full, damaged] = [(1 << 30, Disk::Quick), (1 << 30, Disk::Slow), (1, Disk::Quick), (1 << 30, Disk::Damaged)].map(|(room, disk)| {
        let shown = show(&device, &mesh, room, disk, false);
        println!("{disk:?} disk, room for {room} bytes: {shown:?}");
        shown
    });
    // Everything is there, and it is the same whatever the disk.
    assert!(plenty.missing == 0 && !plenty.goes_without && plenty.after_the_last < 1.0);
    assert!(plenty.resident > 300, "too few pages for the rest to say anything");
    assert!(slow.missing == 0 && !slow.goes_without && slow.seconds > TURNS_AFTER, "nobody sees half a scene");
    assert!(slow.resident * 100 >= plenty.resident * 99, "nobody sees half a scene");
    // The memory holds a part of it. Once it is full the stones get coarser until nothing is missing, or the screen ends before that.
    assert!(full.resident * 2 < plenty.resident && full.resident > 100 && full.error > plenty.error);
    assert!(full.goes_without || full.missing == 0, "it was shown while something could still come");
    assert!(full.after_the_last < 6.0, "nothing more could come for {} seconds", full.after_the_last);
    // The stones are there at their coarsest level.
    assert!(damaged.goes_without && damaged.missing > 0 && damaged.seconds < 6.0);
}

/// A scene goes on loading while the pipelines are compiled, and all of that came with the first frame of the window, which then stood still.
#[test]
#[ignore = "needs a GPU"]
fn what_has_loaded_while_the_renderer_is_made_is_taken_in_beside_the_window() {
    let (device, _) = pollster::block_on(GraphicsDevice::request_3d(&GraphicsDevice::instance_3d(), None)).unwrap();
    let (mesh, asked) = (Arc::new(boulder()), Arc::new(OnceLock::new()));
    let stone = move || ready(Arc::new(Stone { mesh: mesh.clone(), disk: Disk::Quick, asked: asked.clone() }));
    let library = Meshes3D::shared(Arc::new(Mutex::new(Stones(vec![], Box::new(stone)))));
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&library));
    stage.extractor.wait_for_renderer(true);
    stage.move_to(stage.camera, Vec3::new(0.0, 0.0, 13.0));
    let view = ViewRequest3D { extent: [1280, 720], ..Default::default() };
    let (mut scenes, mut epochs, started) = (Scenes3D::default(), vec![], Instant::now());
    let taken = loop {
        // One more with each frame, until there are sixty.
        let i = epochs.len();
        if i < 60 {
            let id = stage.mesh(Vec3::new((i % 10) as f32 * 2.2 - 9.9, (i / 10) as f32 * 2.2 - 5.5, 0.0));
            stage.world.get_mut::<Mesh3D>(id).unwrap().asset = AssetPath::new(&format!("stone{i}.glb"));
        }
        let frame = stage.extractor.extract(&stage.world, 1.0, &[view.clone()]);
        if scenes.get(&device, &frame).is_some() {
            break frame.link.taken();
        }
        epochs.push(frame.epoch);
        assert!(started.elapsed() < Duration::from_secs(120), "the renderer isn't there after two minutes");
        std::thread::sleep(Duration::from_millis(2));
    };
    println!("{} frames meanwhile, up to epoch {taken} was taken in", epochs.len());
    assert!(epochs.len() > 60, "it was there before the scene was, so this says nothing");
    assert!(taken >= epochs[59], "the window would have to take in what came after epoch {taken} of {}", epochs[59]);
}

/// Sixty stones in front of the place to which the first step puts the camera. In the file of the scene it looks the other way.
struct Turns(Option<EntityId>);

impl Scene for Turns {
    fn on_shown(&mut self, ctx: &mut SceneContext<'_>) {
        let camera = place(ctx.world, Vec3::new(0.0, 0.0, 53.0));
        ctx.world.add(camera, Camera3D::default());
        self.0 = Some(camera);
        for i in 0..60 {
            let id = place(ctx.world, Vec3::new((i % 10) as f32 * 2.2 - 9.9, (i / 10) as f32 * 2.2 - 5.5, 100.0));
            ctx.world.add(id, Mesh3D { asset: AssetPath::new(&format!("stone{i}.glb")), ..Default::default() });
        }
    }
    fn fixed_update(&mut self, ctx: &mut SceneContext<'_>, _: f32) {
        ctx.world.entity_mut(self.0.unwrap()).unwrap().transform3d_mut().unwrap().position = Vec3::new(0.0, 0.0, 113.0);
    }
    fn draw(&mut self, _: &mut SceneContext<'_>, _: &mut Frame) {}
}

/// Many scripts only put their camera into its place with the first step. The loading screen was over by then, and the geometry of what is
/// seen from there came before everybody's eyes.
#[test]
#[ignore = "needs a GPU"]
fn a_loading_screen_waits_for_what_the_first_step_of_the_game_shows() {
    let (device, _) = pollster::block_on(GraphicsDevice::request_3d(&GraphicsDevice::instance_3d(), None)).unwrap();
    let (mesh, asked) = (Arc::new(boulder()), Arc::new(OnceLock::new()));
    let stone = move || ready(Arc::new(Stone { mesh: mesh.clone(), disk: Disk::Quick, asked: asked.clone() }));
    let mut engine = GameEngine::new(EngineConfig::default());
    engine.resources.insert(Meshes3D::shared(Arc::new(Mutex::new(Stones(vec![], Box::new(stone))))));
    engine.resources.insert(StartWithRenderer3D::default());
    let settings = Settings3D { geometry_heap_bytes: 1 << 30, threshold_px: ERROR, triangle_budget: 0, auto_exposure: false, ..Settings3D::default() };
    engine.resources.insert(Pipeline3D { settings, ..Default::default() });
    engine.resize([1280, 720], 1.0);
    engine.start(Turns(None));
    let mut renderer = SceneRenderer3D::on(&device);
    let started = Instant::now();
    // The pages that were there, how many were missing and the error, for the last frame before the first step and the first that is seen.
    let (mut before, mut stats) = ([0; 2], Stats3D::default());
    let seen = loop {
        let frame = engine.tick(1.0 / 60.0).world3d.clone().unwrap();
        let mut encoder = device.encoder("stones");
        renderer.draw(&mut encoder, &frame);
        device.submit(encoder);
        device.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
        frame.link.read_stats(&mut stats);
        let pages = frame.link.pages();
        if !frame.views[0].covered {
            break pages;
        } else if engine.total_time == 0.0 {
            before = pages;
        }
        assert!(started.elapsed() < Duration::from_secs(50), "it still waits with {pages:?} pages there and missing");
        std::thread::sleep(Duration::from_millis(4));
    };
    println!("{before:?} pages before the first step, {seen:?} once it is seen, with an error of {} pixels", stats.error_px);
    assert!(before[0] * 2 < seen[0], "there is nothing to wait for after the first step, so this says nothing");
    assert!(seen[0] > 300 && seen[1] == 0 && stats.error_px < ERROR * 1.55);
}

/// While much of a scene comes at once the memory can be short for a moment, and everything is drawn coarser. Afterwards nothing is missing at
/// that level, but who saw the scene then would see plants made of cubes that shrink for a second or two.
#[test]
#[ignore = "needs a GPU"]
fn a_loading_screen_stays_until_the_scene_is_as_fine_as_it_gets() {
    let (device, _) = pollster::block_on(GraphicsDevice::request_3d(&GraphicsDevice::instance_3d(), None)).unwrap();
    let shown = show(&device, &Arc::new(boulder()), 1, Disk::Quick, true);
    println!("{shown:?}");
    assert!(shown.most_error > ERROR * 3.0 && shown.missing == 0);
    assert!(shown.error < ERROR * 1.55, "it is seen with an error of {} pixels in place of {ERROR}", shown.error);
}
