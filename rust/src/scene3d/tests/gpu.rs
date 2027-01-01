//! The whole way from a scene to the picture in a window, on DX12 and on Vulkan, each in a process of its
//! own. Run with `HORIZON_GPU_TEST=1 cargo test -p horizon --features nanite --lib scene3d -- --ignored`.
//! On macOS it runs on Metal, as the program `tests/scene3d_window.rs`, because an event loop is allowed on
//! the main thread only: `HORIZON_GPU_TEST=1 cargo test -p horizon --features window-test --test
//! scene3d_window -- --ignored`.
//! With `HORIZON_SCENE3D_PICTURES` set to a folder the pictures are kept there.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use glam::Vec2;
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
#[cfg(windows)]
use winit::platform::windows::EventLoopBuilderExtWindows;
use winit::window::{Window, WindowId};

use super::*;
use crate::blockout3d::shape::canonical_spec;
use crate::core::Rect;
use crate::render3d::PickAnswer;
use crate::render3d::memory::CardMemory;
use crate::render3d::nanite::{CookOptions, NaniteMesh, SerialJobs, cook};
use crate::{Capture, Presenter, RunError};

const SIZE: [u32; 2] = [1280, 720];
#[cfg(windows)]
const BACKEND: &str = "HORIZON_SCENE3D_TEST_BACKEND";
/// Where the 2D rectangle lies over the scene.
const LABEL: Rect = Rect { x: 40.0, y: 40.0, width: 160.0, height: 48.0 };

/// A sphere with waves on it, of about 130,000 triangles.
pub(super) fn boulder() -> NaniteMesh {
    let (rings, sides) = (256u32, 256u32);
    let mut mesh = canonical_spec(&PrototypeBlock3D::default().spec()).mesh();
    (mesh.colors, mesh.indices) = (None, vec![]);
    (mesh.positions, mesh.normals, mesh.uvs) = (vec![], vec![], vec![]);
    let point = |u: f32, v: f32| {
        let (turn, tilt) = (u * std::f32::consts::TAU, v * std::f32::consts::PI);
        let out = Vec3::new(tilt.sin() * turn.cos(), tilt.cos(), tilt.sin() * turn.sin());
        out * (1.0 + 0.06 * (out.x * 9.0).sin() * (out.y * 7.0).cos() * (out.z * 8.0).sin())
    };
    for ring in 0..=rings {
        for side in 0..=sides {
            // The seam and the poles are the same points, not nearly the same ones.
            let u = if ring == 0 || ring == rings { 0.0 } else { (side % sides) as f32 / sides as f32 };
            let at = point(u, ring as f32 / rings as f32);
            mesh.positions.push(at);
            mesh.normals.push(at.normalize());
            mesh.uvs.push(Vec2::new(side as f32 / sides as f32, ring as f32 / rings as f32));
        }
    }
    for ring in 0..rings {
        for side in 0..sides {
            let [a, b] = [ring, ring + 1].map(|ring| ring * (sides + 1) + side);
            if ring > 0 {
                mesh.indices.push([a, a + 1, b]);
            }
            if ring + 1 < rings {
                mesh.indices.push([a + 1, b + 1, b]);
            }
        }
    }
    mesh.triangle_slots = vec![0; mesh.indices.len()];
    mesh.slots.truncate(1);
    cook(&mesh, &CookOptions::default(), &SerialJobs).unwrap()
}

/// For pictures that are compared: nothing in them depends on the frames before but the noise of the shadows, which
/// goes by the number of the frame.
fn plain() -> Settings3D {
    Settings3D { taa: false, auto_exposure: false, ..Default::default() }
}

/// Blocks of every kind on a floor, a stone in the middle, and a label in 2D.
struct Gallery;

impl Scene for Gallery {
    fn on_shown(&mut self, ctx: &mut SceneContext<'_>) {
        let world = &mut *ctx.world;
        let camera = place(world, Vec3::new(0.0, 4.6, 11.5));
        world.entity_mut(camera).unwrap().transform3d_mut().unwrap().rotation = Quat::from_rotation_x(-0.32);
        world.add(camera, Camera3D::default());
        let sun = place(world, Vec3::ZERO);
        world.entity_mut(sun).unwrap().transform3d_mut().unwrap().rotation =
            Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.9);
        world.add(sun, DirectionalLight3D::default());
        let sky = place(world, Vec3::ZERO);
        world.add(sky, Environment3D::default());
        let mut block = |shape, at: Vec3, size: Vec3, material: &str| {
            let id = place(world, at);
            world.add(id, PrototypeBlock3D { shape, size, material: material.into(), ..Default::default() });
            id
        };
        use BlockKind3D::*;
        let floor = block(Box, Vec3::new(0.0, -0.25, 0.0), Vec3::new(18.0, 0.5, 14.0), "slate");
        block(Box, Vec3::new(-5.5, 0.75, 1.5), Vec3::splat(1.5), "orange");
        block(Sphere, Vec3::new(5.3, 0.9, 1.8), Vec3::splat(1.8), "blue");
        block(Cylinder, Vec3::new(3.0, 1.0, -2.5), Vec3::new(1.4, 2.0, 1.4), "red");
        block(LinearStairs, Vec3::new(-3.2, 0.0, -2.8), Vec3::new(2.0, 2.0, 3.0), "putty");
        block(Pillar, Vec3::new(6.6, 1.75, -2.5), Vec3::new(1.0, 3.5, 1.0), "putty");
        block(Wedge, Vec3::new(-6.8, 0.6, -2.0), Vec3::new(1.6, 1.2, 2.4), "blue");
        let wall = block(Box, Vec3::new(0.0, 2.5, -6.3), Vec3::new(10.0, 5.0, 0.3), "slate");
        let window = block(Box, Vec3::new(0.0, 1.2, 0.0), Vec3::new(2.0, 1.6, 1.0), "orange");
        world.get_mut::<PrototypeBlock3D>(window).unwrap().csg = BlockCsg3D::Subtract;
        world.set_parent(window, Some(wall)).unwrap();
        world.entity_mut(wall).unwrap().name = "wall".into();
        world.entity_mut(floor).unwrap().name = "floor".into();
        let stone = place(world, Vec3::new(0.0, 1.45, 1.0));
        world.entity_mut(stone).unwrap().name = "stone".into();
        world.entity_mut(stone).unwrap().transform3d_mut().unwrap().scale = Vec3::splat(1.45);
        world.add(stone, Mesh3D { asset: AssetPath::new("stone.glb"), ..Default::default() });
        world.add(stone, Material3D { base_color: glam::Vec4::new(0.72, 0.75, 0.62, 1.0), ..Default::default() });
    }

    fn draw(&mut self, _: &mut SceneContext<'_>, frame: &mut Frame) {
        frame.canvas.fill_rect(LABEL, Color::rgb8(250, 200, 0));
    }
}

struct Show {
    backend: String,
    pictures: Option<PathBuf>,
    done: bool,
}

impl Show {
    fn run(&mut self, window: Arc<Window>) {
        let mut engine = GameEngine::new(EngineConfig::default());
        let mut shelf = Shelf::default();
        shelf.files.insert(0, ready(Arc::new(boulder())));
        engine.resources.insert(Meshes3D::shared(Arc::new(Mutex::new(shelf))));
        engine.resources.insert(Pipeline3D { settings: plain(), ..Default::default() });
        engine.start(Gallery);

        let mut presenter = self.presenter(&window);
        engine.resize(presenter.size(), 1.0);
        let first = settle(&mut engine, &mut presenter);
        self.keep(&first, "lit");
        self.check(&first);
        self.compare(&mut engine, &mut presenter);
        self.finished(&mut engine, &mut presenter);
        self.pick(&mut engine, &mut presenter);
        self.presets(&mut engine, &mut presenter);
        self.time(&mut engine, &mut presenter);

        // Everything on the device is gone, and with a new one the picture is the same. Nobody asks the device here how it
        // is, so the frame finds out from a surface that gives no picture.
        presenter.gpu.device.destroy();
        let lost = presenter.present(engine.tick(0.0));
        assert!(matches!(lost, Err(RunError::DeviceLost(_))), "{lost:?}");
        drop(presenter);
        engine.resources.insert(Pipeline3D { settings: plain(), ..Default::default() });
        let mut presenter = self.presenter(&window);
        let second = settle(&mut engine, &mut presenter);
        let differ = differences(&first, &second);
        println!("{differ} pixels differ after the device was lost");
        assert_eq!(differ, 0);

        let settings = Pipeline3D { debug: crate::render3d::DebugView::Clusters, ..Default::default() };
        engine.resources.insert(settings);
        let clusters = settle(&mut engine, &mut presenter);
        self.keep(&clusters, "clusters");
        assert!(clusters.rgba != second.rgba);

        // What a scene can show of the renderer's work.
        engine.resources.insert(Pipeline3D { time_steps: true, ..Default::default() });
        engine.resources.insert(crate::render3d::Stats3D::default());
        for _ in 0..10 {
            engine.tick(0.0);
            presenter.present_engine(&mut engine, &mut vec![]).unwrap();
        }
        let stats = engine.resources.get::<crate::render3d::Stats3D>().unwrap();
        assert!(stats.triangles > 1000 && !stats.gpu_ms.is_empty(), "{stats:?}");

        // An editor that is left alone draws nothing, also after its scene has lost its camera.
        engine.resources.insert(Pipeline3D::default());
        engine.tick(0.0);
        presenter.present_engine(&mut engine, &mut vec![]).unwrap();
        assert!(engine.scenes.commands.next_frame.is_some(), "pages may still arrive");
        let camera = engine.scenes.world().unwrap().query::<Camera3D>().next().unwrap().0;
        engine.scenes.world_mut().unwrap().destroy(camera);
        engine.tick(0.0);
        engine.scenes.commands.next_frame = None;
        presenter.present_engine(&mut engine, &mut vec![]).unwrap();
        assert!(engine.frame().world3d.is_none() && engine.scenes.commands.next_frame.is_none());
        self.done = true;
    }

    fn presenter(&self, window: &Arc<Window>) -> Presenter {
        let presenter = pollster::block_on(Presenter::new(window.clone(), false)).unwrap();
        let info = presenter.gpu.adapter.get_info();
        println!("{:?} on {}", info.backend, info.name);
        assert_eq!(info.backend.to_str(), self.backend);
        presenter
    }

    fn keep(&self, picture: &Capture, name: &str) {
        if let Some(folder) = &self.pictures {
            let path = folder.join(format!("first_frame_{}_{name}.png", self.backend));
            picture.save_png(&path).unwrap();
            println!("{}", path.display());
        }
    }

    fn check(&self, picture: &Capture) {
        let at = |x: u32, y: u32| {
            let i = ((y * picture.width + x) * 4) as usize;
            [picture.rgba[i], picture.rgba[i + 1], picture.rgba[i + 2]]
        };
        assert_eq!([picture.width, picture.height], SIZE);
        // The 2D canvas lies over the scene, and the scene begins where the canvas is empty.
        assert_eq!(at(60, 60), [250, 200, 0]);
        let sky = at(640, 10);
        assert!(sky[2] > sky[0], "the sky is blue: {sky:?}");
        let [r, g, b] = at(640, 400);
        assert!(r > 60 && g > 60 && b < g, "the stone is a pale green: {:?}", [r, g, b]);
        // No holes: below the horizon everything is floor or stands on it.
        let floor = at(640, 640);
        assert!(u32::from(floor[2]) * 2 < u32::from(floor[0]) * 3, "the floor is nearly grey: {floor:?}");
    }

    /// Every way to draw shows the same things, and none of them has holes in it. For this the sun throws no shadows,
    /// and the rest of the light is white, so that colours are those of the materials also where the sun isn't.
    fn compare(&self, engine: &mut GameEngine, presenter: &mut Presenter) {
        use crate::render3d::{HardwareRaster::*, SoftwareRaster};
        let stock = plain();
        let ways = [
            ("stock", stock.clone()),
            ("mesh", Settings3D { software_raster: Some(SoftwareRaster::Off), ..stock.clone() }),
            ("pulled", Settings3D {
                hardware_raster: Some(VertexPulling),
                software_raster: Some(SoftwareRaster::Off),
                ..stock.clone()
            }),
            ("finest", Settings3D { threshold_px: 0.01, ..stock.clone() }),
            ("coarse", Settings3D { threshold_px: 16.0, ..stock }),
        ];
        let world = engine.scenes.world_mut().unwrap();
        let sun = world.query::<DirectionalLight3D>().next().unwrap().0;
        let sky = world.query::<Environment3D>().next().unwrap().0;
        world.get_mut::<DirectionalLight3D>(sun).unwrap().cast_shadows = false;
        *world.get_mut::<Environment3D>(sky).unwrap() =
            Environment3D { gi: EnvironmentGi3D { mode: Gi3D::Off, ambient_color: Color::WHITE, ..Default::default() }, ..Default::default() };
        let first = settle(engine, presenter);
        let mut holes = vec![];
        for (name, settings) in ways {
            engine.resources.insert(Pipeline3D { settings, ..Default::default() });
            let picture = settle(engine, presenter);
            // Inside the outline of the stone everything is stone, which is more green than blue.
            let open = |(x, y): &(u32, u32)| {
                let at = ((y * picture.width + x) * 4) as usize;
                picture.rgba[at + 2] >= picture.rgba[at + 1]
            };
            let inside = (0..720).flat_map(|y| (0..1280).map(move |x| (x, y)));
            let inside = inside.filter(|(x, y)| (*x as f32 - 641.0).hypot(*y as f32 - 344.0) < 58.0);
            let open = inside.filter(open).count();
            let differ = differences(&first, &picture);
            println!("{name}: {open} pixels of the stone are open, {differ} differ from the first picture");
            holes.push(open);
        }
        let world = engine.scenes.world_mut().unwrap();
        world.get_mut::<DirectionalLight3D>(sun).unwrap().cast_shadows = true;
        *world.get_mut::<Environment3D>(sky).unwrap() = Environment3D::default();
        assert!(holes.iter().all(|open| *open == 0), "{holes:?}");
    }

    /// With everything a scene gets by itself the picture shows the same things. It comes to rest, and then
    /// a program that only draws when something happens draws nothing more. At night a lamp lights the floor.
    fn finished(&self, engine: &mut GameEngine, presenter: &mut Presenter) {
        engine.resources.insert(Pipeline3D::default());
        let picture = settle(engine, presenter);
        self.keep(&picture, "finished");
        self.check(&picture);
        // Another light is something new, so it all starts again.
        let sun = engine.scenes.world().unwrap().query::<DirectionalLight3D>().next().unwrap().0;
        engine.scenes.world_mut().unwrap().get_mut::<DirectionalLight3D>(sun).unwrap().illuminance *= 0.5;
        let (seconds, frames) = idle(engine, presenter);
        println!("nothing more to draw {seconds:.1} s and {frames} frames after the sun changed");
        assert!(seconds > 4.0 && frames > 48, "it must get used to the light first");

        let world = engine.scenes.world_mut().unwrap();
        let day = std::mem::take(&mut world.get_mut::<DirectionalLight3D>(sun).unwrap().illuminance) * 2.0;
        let lamp = place(world, Vec3::new(-3.5, 3.5, 4.0));
        let color = Color::rgb(1.0, 0.72, 0.42);
        world.add(lamp, OmniLight3D { color, intensity: 300.0, range: 40.0, cast_shadows: true, ..Default::default() });
        let sky = world.query::<Environment3D>().next().unwrap().0;
        *world.get_mut::<Environment3D>(sky).unwrap() =
            Environment3D { exposure: EnvironmentExposure3D { mode: Exposure3D::Manual, ev100: 1.5, ..Default::default() }, ..Default::default() };
        let picture = settle(engine, presenter);
        self.keep(&picture, "lamp");
        let [near, shade] = [[544, 375], [734, 375]].map(|[x, y]: [usize; 2]| {
            let at = (y * SIZE[0] as usize + x) * 4;
            [0, 1, 2].map(|i| u32::from(picture.rgba[at + i]))
        });
        println!("the floor by the lamp is {near:?}, and {shade:?} behind the stone");
        assert!(near[0] > near[2] && near[0] > 4 * shade[0], "the lamp is warm and the stone casts a shadow");
        let world = engine.scenes.world_mut().unwrap();
        world.destroy(lamp);
        *world.get_mut::<Environment3D>(sky).unwrap() = Environment3D::default();
        world.get_mut::<DirectionalLight3D>(sun).unwrap().illuminance = day;
    }

    fn pick(&self, engine: &mut GameEngine, presenter: &mut Presenter) {
        // The sky is seen above the wall and through its window.
        let seen = [
            ([640, 380], Some("stone")),
            ([640, 560], Some("floor")),
            ([740, 188], Some("wall")),
            ([640, 218], None),
            ([640, 5], None),
        ];
        for (pixel, name) in seen {
            let ticket = presenter.render3d().unwrap().pick(0, pixel);
            let deadline = Instant::now() + Duration::from_secs(20);
            let answer = loop {
                assert!(Instant::now() < deadline, "no answer to the pick");
                presenter.present(engine.tick(0.0)).unwrap();
                match presenter.render3d().unwrap().picked(ticket) {
                    PickAnswer::Pending => {}
                    PickAnswer::Nothing => break None,
                    PickAnswer::Hit(hit) => break Some(hit),
                }
            };
            println!("{pixel:?}: {answer:?}");
            let entity = answer.and_then(|hit| engine.entity_at(&hit));
            let world = engine.scenes.world().unwrap();
            assert_eq!(entity.map(|id| world.entity(id).unwrap().name.to_string()), name.map(String::from));
            if name == Some("floor") {
                let hit = answer.unwrap();
                assert!(hit.position.y.abs() < 1e-3 && (hit.normal - Vec3::Y).length() < 1e-3, "{hit:?}");
            }
        }
    }

    /// A player goes through all presets in a menu, and through all of them again. Each draws the scene with everything a
    /// preset can change in it, and the second time it looks as it did the first time.
    fn presets(&self, engine: &mut GameEngine, presenter: &mut Presenter) {
        let world = engine.scenes.world_mut().unwrap();
        let sky = world.query::<Environment3D>().next().unwrap().0;
        let before = world.get::<Environment3D>(sky).unwrap().clone();
        *world.get_mut::<Environment3D>(sky).unwrap() = Environment3D {
            exposure: EnvironmentExposure3D { mode: Exposure3D::Manual, ev100: 14.0, ..Default::default() },
            fog: EnvironmentFog3D { density: 0.01, height: 2.0, ..Default::default() },
            ..Default::default()
        };
        let block = |world: &mut World, shape, at: Vec3, size: Vec3, material: &str| {
            let id = place(world, at);
            world.add(id, PrototypeBlock3D { shape, size, material: material.into(), ..Default::default() });
            id
        };
        let ball = block(world, BlockKind3D::Sphere, Vec3::new(-2.4, 0.7, 3.4), Vec3::splat(1.4), "putty");
        world.add(ball, Material3D { metallic: 1.0, roughness: 0.08, ..Default::default() });
        let panes = [3.4, 3.8, 4.2].map(|z| {
            block(world, BlockKind3D::Box, Vec3::new(2.6, 1.0, z), Vec3::new(1.4, 2.0, 0.05), "glass")
        });
        let lamp = place(world, Vec3::new(-0.8, 1.2, 4.0));
        world.add(lamp, OmniLight3D { intensity: 4000.0, range: 6.0, cast_shadows: true, ..Default::default() });
        let probes = place(world, Vec3::new(0.0, 1.6, 0.0));
        world.add(probes, LightProbeVolume3D { size: Vec3::new(12.0, 3.0, 10.0), spacing: 3.0, ..Default::default() });
        let lawn = place(world, Vec3::new(5.0, 0.5, 4.5));
        world.add(lawn, PlantField3D { size: Vec3::new(5.0, 2.0, 3.0), ..Default::default() });

        use Quality3D::*;
        let presets = [Performance, Balanced, Quality, Cinematic];
        let mut choose = |quality| {
            let mut darkness = vec![brightness(&frame(engine, presenter, 0.0))];
            engine.resources.insert(Pipeline3D { settings: plain(), quality, ..Default::default() });
            darkness.extend((0..40).map(|_| brightness(&frame(engine, presenter, 1.0 / 60.0))));
            let picture = settle(engine, presenter);
            // Nothing is dark for a moment, because something that a preset turns on isn't there yet.
            let ends = darkness[0].min(brightness(&picture));
            let darkest = darkness.iter().copied().fold(f64::MAX, f64::min);
            println!("{quality:?}: the darkest frame has {darkest:.1}, both ends at least {ends:.1}, {darkness:.0?}");
            assert!(darkest > ends * 0.95, "{quality:?} is dark for a moment");
            let stats = presenter.render3d().unwrap().stats();
            assert_eq!((stats.overflow, stats.pages_missing), (0, 0), "{quality:?}");
            // Settled frames gave back what the preset before had. DX12 and Vulkan both say what they hold.
            let memory = CardMemory::of(&presenter.gpu.device).unwrap();
            (picture, memory)
        };
        let first = presets.map(&mut choose);
        // The other way round, so that each comes after another one than before.
        let mut again = [Cinematic, Quality, Balanced, Performance].map(&mut choose);
        again.reverse();
        for (quality, ((_, first), (_, again))) in presets.iter().zip(first.iter().zip(&again)) {
            let [used, more] = [first, again].map(|memory| memory.used() >> 20);
            println!("{quality:?}: {used} MiB of {} in use, the second time {more} of {}", first.reserved >> 20, again.reserved >> 20);
            assert!(more <= used + 24, "{quality:?} leaves memory behind\n{first}\n{again}");
        }
        assert!(again[0].1.used() < again[3].1.used(), "less quality takes less memory");
        let [first, again] = [first, again].map(|all| all.map(|(picture, _)| picture));
        for ((quality, first), again) in presets.iter().zip(&first).zip(&again) {
            self.keep(first, &format!("{quality:?}").to_lowercase());
            let changed = far_apart(first, again);
            println!("{quality:?}: {changed} pixels are another colour the second time");
            assert!(changed < 200, "{quality:?}: {changed}");
        }
        for (at, pair) in first.windows(2).enumerate().take(2) {
            let changed = far_apart(&pair[0], &pair[1]);
            println!("{:?} and {:?}: {changed} pixels", presets[at], presets[at + 1]);
            assert!(changed > 200, "{:?} looks like the next one", presets[at]);
        }

        let world = engine.scenes.world_mut().unwrap();
        for id in panes.into_iter().chain([ball, lamp, probes, lawn]) {
            world.destroy(id);
        }
        *world.get_mut::<Environment3D>(sky).unwrap() = before;
        engine.resources.insert(Pipeline3D { settings: plain(), ..Default::default() });
        settle(engine, presenter);
    }

    /// Prints how long a frame takes with nothing moving.
    fn time(&self, engine: &mut GameEngine, presenter: &mut Presenter) {
        presenter.render3d().unwrap().time_steps(true);
        let started = Instant::now();
        for _ in 0..60 {
            presenter.present(engine.tick(1.0 / 60.0)).unwrap();
        }
        let ms = started.elapsed().as_secs_f64() * 1e3 / 60.0;
        let render = presenter.render3d().unwrap();
        let stats = render.stats().clone();
        render.time_steps(false);
        println!("{ms:.2} ms a frame, of which the GPU {:.3}", stats.gpu_ms.iter().map(|step| step.1).sum::<f32>());
        println!("{stats:?}");
        assert!(stats.triangles > 1000 && stats.overflow == 0 && stats.pages_missing == 0);
        assert!(!stats.gpu_ms.is_empty());
    }
}

/// Draws for as long as the engine asks for it, and says for how many seconds and frames that was.
fn idle(engine: &mut GameEngine, presenter: &mut Presenter) -> (f32, u32) {
    let (started, mut frames) = (Instant::now(), 0);
    loop {
        engine.tick(0.0);
        engine.scenes.commands.next_frame = None;
        frames += u32::from(presenter.present_engine(engine, &mut vec![]).unwrap());
        if engine.scenes.commands.next_frame.is_none() {
            return (started.elapsed().as_secs_f32(), frames);
        }
        assert!(started.elapsed() < Duration::from_secs(20), "it never comes to rest");
    }
}

/// How many pixels of two pictures differ. Names them if they are few.
fn differences(a: &Capture, b: &Capture) -> usize {
    let pixels = a.rgba.chunks(4).zip(b.rgba.chunks(4)).enumerate().filter(|(_, (a, b))| a != b);
    let differ = pixels.clone().count();
    if differ < 20 {
        for (i, (a, b)) in pixels {
            println!("  at {}, {}: {a:?} and {b:?}", i % SIZE[0] as usize, i / SIZE[0] as usize);
        }
    }
    differ
}

/// How many pixels of two pictures have clearly another colour. The noise of the shadows is less than that.
fn far_apart(a: &Capture, b: &Capture) -> usize {
    let pixels = a.rgba.chunks(4).zip(b.rgba.chunks(4));
    pixels.filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 24)).count()
}

/// The mean of all pixels, from 0 to 255.
fn brightness(picture: &Capture) -> f64 {
    let sum: u64 = picture.rgba.chunks(4).map(|p| p[..3].iter().map(|c| u64::from(*c)).sum::<u64>()).sum();
    sum as f64 / (picture.rgba.len() / 4 * 3) as f64
}

/// Draws one frame and gives it back.
fn frame(engine: &mut GameEngine, presenter: &mut Presenter, seconds: f32) -> Capture {
    let (send, receive) = mpsc::channel();
    let shown = presenter.present_with_readback(engine.tick(seconds), move |picture| send.send(picture).unwrap());
    assert!(shown.unwrap());
    presenter.finish_captures();
    receive.recv_timeout(Duration::from_secs(10)).unwrap().unwrap()
}

/// Frames that are drawn at least, which is more than the scene needs.
const FRAMES: u32 = 100;

/// Draws until the scene has all it asked for, and gives back the last frame. On a new presenter that is always
/// the one with the same number.
fn settle(engine: &mut GameEngine, presenter: &mut Presenter) -> Capture {
    settle_for(engine, presenter, FRAMES, 30)
}

fn settle_for(engine: &mut GameEngine, presenter: &mut Presenter, min_frames: u32, min_still: u32) -> Capture {
    let deadline = Instant::now() + Duration::from_secs(60);
    let (mut frames, mut still, mut resident) = (0, 0, 0);
    // What the shaders ask for is known a few frames later, and it comes a few frames after that.
    while still < min_still || frames < min_frames {
        assert!(Instant::now() < deadline, "the scene never came to rest");
        let shown = presenter.present(engine.tick(1.0 / 60.0)).unwrap();
        frames += u32::from(shown);
        let stats = presenter.render3d().unwrap().stats();
        let quiet = shown && stats.pages_missing == 0 && stats.pages_resident == resident;
        (still, resident) = (if quiet { still + 1 } else { 0 }, stats.pages_resident);
    }
    println!("at rest after {frames} frames");
    frame(engine, presenter, 0.0)
}

impl ApplicationHandler for Show {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        let attributes = Window::default_attributes()
            .with_title("Horizon 3D test")
            .with_visible(false)
            .with_active(false)
            .with_inner_size(PhysicalSize::new(SIZE[0], SIZE[1]));
        self.run(Arc::new(events.create_window(attributes).unwrap()));
        events.exit();
    }
    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}

/// Runs `lost_device_returns_to_the_same_image` on `backend` through the real `Host` recovery path.
fn run_lost_device(backend: &str) {
    let started = Instant::now();
    let mut config = EngineConfig::default();
    config.window.title = "Horizon 3D lost-device test".into();
    config.window.size = SIZE;
    config.window.visible = false;
    config.window.vsync = false;
    let mut engine = GameEngine::new(config);
    let mut shelf = Shelf::default();
    shelf.files.insert(0, ready(Arc::new(boulder())));
    engine.resources.insert(Meshes3D::shared(Arc::new(Mutex::new(shelf))));
    engine.resources.insert(Pipeline3D { settings: plain(), ..Default::default() });
    engine.resources.insert(crate::render3d::Stats3D::default());

    let mut events = crate::Events::new().unwrap();
    let mut opened = engine.open(&events, Gallery);

    let wait_settled = |opened: &mut crate::Opened<Gallery>, events: &mut crate::Events, device_not: Option<u64>| -> u64 {
        let deadline = Instant::now() + Duration::from_secs(25);
        let (mut frames, mut still, mut resident) = (0u32, 0u32, 0u32);
        let mut device_id = 0u64;
        while still < 20 || frames < 40 {
            assert!(Instant::now() < deadline, "the scene never settled (frames={frames}, still={still})");
            assert!(opened.pump(events, Duration::from_millis(5)).unwrap(), "window closed early");
            let current = opened.engine().resources.get::<crate::SurfaceStatus>().map(|s| s.device_id);
            let Some(id) = current.filter(|id| Some(*id) != device_not) else {
                continue;
            };
            if device_id == 0 {
                assert_eq!(opened.backend(), Some(backend));
                device_id = id;
            }
            frames += 1;
            let stats = opened.engine().resources.get::<crate::render3d::Stats3D>().cloned().unwrap_or_default();
            let quiet = stats.triangles > 0 && stats.pages_missing == 0 && stats.pages_resident == resident;
            (still, resident) = (if quiet { still + 1 } else { 0 }, stats.pages_resident);
        }
        device_id
    };

    let capture = |opened: &mut crate::Opened<Gallery>, events: &mut crate::Events| -> Capture {
        let (send, receive) = mpsc::channel();
        opened.capture_next(move |picture| {
            let _ = send.send(picture);
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(Instant::now() < deadline, "capture never arrived");
            assert!(opened.pump(events, Duration::from_millis(5)).unwrap(), "window closed during capture");
            opened.finish_captures();
            if let Ok(result) = receive.try_recv() {
                return result.unwrap();
            }
        }
    };

    let first_device = wait_settled(&mut opened, &mut events, None);
    let first = capture(&mut opened, &mut events);
    assert_eq!(opened.validation_errors(), 0, "validation errors before device loss");

    // Lose the device on purpose while the game is running and let Host::recover rebuild it.
    opened.lose_device();
    let second_device = wait_settled(&mut opened, &mut events, Some(first_device));
    assert_ne!(first_device, second_device, "device_id did not advance after recovery");
    let second = capture(&mut opened, &mut events);

    assert_eq!(opened.validation_errors(), 0, "validation errors after device recovery");
    assert!(
        opened.engine().resources.get::<crate::refused::RefusedFrames>().is_none(),
        "frames were refused after device recovery"
    );
    assert_eq!([first.width, first.height], [second.width, second.height]);
    assert!(first.width > 0 && first.height > 0);
    let differ = differences(&first, &second);
    let apart = far_apart(&first, &second);
    println!(
        "{backend}: lost_device_returns_to_the_same_image in {:.2}s ({}x{}, {differ} pixels differ, {apart} far apart)",
        started.elapsed().as_secs_f32(),
        first.width,
        first.height
    );
    assert!(apart < 200, "{backend}: {apart} pixels differ by >24 after recovery");
    assert!(started.elapsed() < Duration::from_secs(60), "exceeded 60 s");
}

/// Runs `minimise_and_resize_100_times` on `backend`: 100 size changes plus 10 minimises to 0x0,
/// checking final image, zero validation errors, and stable GPU memory vs after the first 10.
struct ResizeShow {
    backend: String,
    done: bool,
}

impl ResizeShow {
    fn run(&mut self, window: Arc<Window>) {
        let started = Instant::now();
        let mut engine = GameEngine::new(EngineConfig::default());
        let mut shelf = Shelf::default();
        shelf.files.insert(0, ready(Arc::new(boulder())));
        engine.resources.insert(Meshes3D::shared(Arc::new(Mutex::new(shelf))));
        engine.resources.insert(Pipeline3D {
            settings: Settings3D { auto_exposure: false, ..Default::default() },
            ..Default::default()
        });
        engine.start(Gallery);

        // Add fog, glass, lamp and grass so all view-sized targets resize together.
        {
            let world = engine.scenes.world_mut().unwrap();
            let sky = world.query::<Environment3D>().next().unwrap().0;
            world.get_mut::<Environment3D>(sky).unwrap().fog = EnvironmentFog3D {
                density: 0.01,
                height: 2.0,
                ..Default::default()
            };
            let pane = place(world, Vec3::new(2.6, 1.0, 3.6));
            world.add(
                pane,
                PrototypeBlock3D {
                    shape: BlockKind3D::Box,
                    size: Vec3::new(1.4, 2.0, 0.05),
                    material: "glass".into(),
                    ..Default::default()
                },
            );
            let lamp = place(world, Vec3::new(-0.8, 1.2, 4.0));
            world.add(lamp, OmniLight3D { intensity: 2500.0, range: 6.0, cast_shadows: true, ..Default::default() });
            let lawn = place(world, Vec3::new(5.0, 0.5, 4.5));
            world.add(lawn, PlantField3D { size: Vec3::new(5.0, 2.0, 3.0), ..Default::default() });
        }

        let mut presenter = pollster::block_on(Presenter::new(window.clone(), false)).unwrap();
        let info = presenter.gpu.adapter.get_info();
        println!("minimise_and_resize_100_times: {:?} on {}", info.backend, info.name);
        assert_eq!(info.backend.to_str(), self.backend);

        engine.resize(presenter.size(), 1.0);
        let before = settle_for(&mut engine, &mut presenter, 40, 20);
        let check = Show { backend: self.backend.clone(), pictures: None, done: false };
        check.check(&before);

        // 10 diverse sizes (including odd, small, large, portrait/landscape) and monitor scale factors,
        // ending at SIZE and scale 1.0 on step 10 and 100.
        let sizes: [([u32; 2], f32); 10] = [
            ([640, 360], 1.0),
            ([1920, 1080], 1.5),
            ([801, 603], 1.25),
            ([320, 240], 2.0),
            ([1600, 900], 1.25),
            ([1024, 768], 1.0),
            ([513, 385], 1.5),
            ([960, 540], 2.0),
            ([1440, 900], 1.25),
            (SIZE, 1.0),
        ];

        let mut mem_after_10: Option<CardMemory> = None;
        for step in 1..=100usize {
            if step % 10 == 0 {
                // Minimise to 0x0 and ensure presenting skips cleanly with no validation error.
                presenter.resize([0, 0]);
                engine.resize([0, 0], 1.0);
                engine.tick(1.0 / 60.0);
                let shown = presenter.present_engine(&mut engine, &mut vec![]).unwrap();
                assert!(!shown, "minimised frame should not present (step {step})");
            }
            let (size, scale) = sizes[(step - 1) % sizes.len()];
            let _ = window.request_inner_size(PhysicalSize::new(size[0], size[1]));
            presenter.resize(size);
            engine.resize(size, scale);
            engine.tick(1.0 / 60.0);
            let shown = presenter.present_engine(&mut engine, &mut vec![]).unwrap();
            assert!(shown, "resized frame did not present at {size:?} (step {step})");

            if step == 10 {
                // Present one more frame at SIZE and flush GPU before taking the baseline memory snapshot.
                engine.tick(1.0 / 60.0);
                presenter.present_engine(&mut engine, &mut vec![]).unwrap();
                crate::graphics::poll(&presenter.gpu.device, horizon_gpu::PollType::wait_indefinitely());
                mem_after_10 = CardMemory::of(&presenter.gpu.device);
            }
        }

        let after = settle_for(&mut engine, &mut presenter, 40, 20);
        crate::graphics::poll(&presenter.gpu.device, horizon_gpu::PollType::wait_indefinitely());
        let mem_after_100 = CardMemory::of(&presenter.gpu.device).unwrap();
        let mem_after_10 = mem_after_10.unwrap();

        assert_eq!(presenter.validation_errors(), 0, "validation errors during 100 resizes");
        assert!(
            engine.resources.get::<crate::refused::RefusedFrames>().is_none(),
            "frames were refused during 100 resizes"
        );
        check.check(&after);
        let apart = far_apart(&before, &after);
        let [used_10, used_100] = [mem_after_10.used() >> 20, mem_after_100.used() >> 20];
        println!(
            "{}: minimise_and_resize_100_times in {:.2}s: {apart} pixels far apart; memory after 10 = {used_10} MiB (reserved {} MiB), after 100 = {used_100} MiB (reserved {} MiB)",
            self.backend,
            started.elapsed().as_secs_f32(),
            mem_after_10.reserved >> 20,
            mem_after_100.reserved >> 20
        );
        assert!(apart < 200, "{}: image drifted after 100 resizes ({apart} pixels far apart)", self.backend);
        assert!(
            mem_after_100.used() <= mem_after_10.used() + (16 << 20),
            "{}: memory grew across 100 resizes\nafter 10:\n{mem_after_10}\nafter 100:\n{mem_after_100}",
            self.backend
        );
        assert!(started.elapsed() < Duration::from_secs(60), "exceeded 60 s");
        self.done = true;
    }
}

impl ApplicationHandler for ResizeShow {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        let attributes = Window::default_attributes()
            .with_title("Horizon 3D resize test")
            .with_visible(false)
            .with_active(false)
            .with_inner_size(PhysicalSize::new(SIZE[0], SIZE[1]));
        self.run(Arc::new(events.create_window(attributes).unwrap()));
        events.exit();
    }
    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}

/// Called on the main thread by `tests/scene3d_window.rs`.
#[cfg(target_os = "macos")]
pub fn run() {
    let pictures = std::env::var_os("HORIZON_SCENE3D_PICTURES").map(PathBuf::from);
    let mut show = Show { backend: "metal".into(), pictures, done: false };
    EventLoop::new().unwrap().run_app(&mut show).unwrap();
    assert!(show.done);
    run_lost_device("metal");
    let mut resize = ResizeShow { backend: "metal".into(), done: false };
    EventLoop::new().unwrap().run_app(&mut resize).unwrap();
    assert!(resize.done);
}

#[cfg(windows)]
fn run_on_backends(test_name: &str, run_one: fn(String)) {
    assert_eq!(std::env::var("HORIZON_GPU_TEST").as_deref(), Ok("1"), "set HORIZON_GPU_TEST=1");
    if let Ok(backend) = std::env::var(BACKEND) {
        run_one(backend);
        return;
    }
    let path = format!("{}::{}", module_path!().split_once("::").unwrap().1, test_name);
    let only = std::env::var("HORIZON_GPU_TEST_ONLY").ok();
    let backends: Vec<&str> = match only.as_deref() {
        Some(one) => vec![one],
        None => vec!["dx12", "vulkan"],
    };
    let mut failed = vec![];
    for backend in backends {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([&path, "--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .env(BACKEND, backend)
            .env("WGPU_BACKEND", backend)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        println!("{text}{}", String::from_utf8_lossy(&output.stderr));
        if !output.status.success() || !text.contains("1 passed") {
            failed.push(backend);
        }
    }
    assert!(failed.is_empty(), "failed on {failed:?}");
}

#[cfg(windows)]
#[test]
#[ignore = "needs a GPU and a desktop"]
fn a_scene_is_drawn_in_a_window_and_again_on_a_new_device() {
    run_on_backends("a_scene_is_drawn_in_a_window_and_again_on_a_new_device", |backend| {
        let pictures = std::env::var_os("HORIZON_SCENE3D_PICTURES").map(PathBuf::from);
        let mut show = Show { backend, pictures, done: false };
        EventLoop::builder().with_any_thread(true).build().unwrap().run_app(&mut show).unwrap();
        assert!(show.done);
    });
}

#[cfg(windows)]
#[test]
#[ignore = "needs a GPU and a desktop"]
fn lost_device_returns_to_the_same_image() {
    run_on_backends("lost_device_returns_to_the_same_image", |backend| {
        run_lost_device(&backend);
    });
}

#[cfg(windows)]
#[test]
#[ignore = "needs a GPU and a desktop"]
fn minimise_and_resize_100_times() {
    run_on_backends("minimise_and_resize_100_times", |backend| {
        let mut resize = ResizeShow { backend, done: false };
        EventLoop::builder().with_any_thread(true).build().unwrap().run_app(&mut resize).unwrap();
        assert!(resize.done);
    });
}
