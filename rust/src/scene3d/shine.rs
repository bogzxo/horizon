//! Finishes the light of a project's 3D scenes without a window, so that nobody who plays the finished game waits for it.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::extract::{Extractor3D, ViewRequest3D};
use super::link::SceneRenderer3D;
use super::meshes::Meshes3D;
use super::pack::{each_document, files_of_light, is_prefab};
use crate::assets3d::CookService;
use crate::assets3d::light::LightCache;
use crate::assets3d::packed::PackedLight;
use crate::components3d::Quality3D;
use crate::graphics::GraphicsDevice;
use crate::render3d::gi::{is_finished, light_names};
use crate::render3d::{Camera, GiMode, KeptLight, LightProbeVolume, LightStore, Settings3D};
use crate::scene::World;

/// The light of the scenes of a game.
#[derive(Debug, Default)]
pub struct FinishedLight {
    /// Files with light, and what the game's list says about each. Unfinished light is among them, because the game goes on
    /// with it. [`CookedGame::take_light`](super::CookedGame::take_light) puts them into the game.
    pub(super) found: Vec<(PackedLight, PathBuf)>,
    /// The scenes whose light isn't finished, and why. In these the first players see it come.
    pub unlit: Vec<(String, String)>,
}

/// How far [`finish_light`] is.
#[derive(Clone, Copy, Debug)]
pub struct LightProgress<'a> {
    pub scene: &'a str,
    /// Which scene with light probes it is, from 0, and how many there are.
    pub number: usize,
    pub scenes: usize,
    /// How far this scene is, from 0 to 1. It stays 0 while its models load.
    pub share: f32,
    /// How long this scene still takes, once that can be guessed.
    pub left: Option<Duration>,
}

/// Faces of probes in a frame. Nobody watches, and more at once would only make a frame longer.
const FACES: u32 = 384;
/// Nothing in the picture is looked at. It is there because a frame has one.
const EXTENT: [u32; 2] = [64, 64];
/// How long nothing may get any further.
const PATIENCE: Duration = Duration::from_secs(60);
/// How often there may be more to do than before.
const CHANGES: u32 = 200;
/// Frames in which nothing changes, after which the light is what it stays. More than the renderer waits to tell a lamp from
/// a flame.
const QUIET: u32 = 60;

/// Finds the light of every scene with light probes among `documents`, which are places in the project of `service`, and
/// writes it where a game finds it. What is finished already takes no longer than its scene takes to load. One file is for all
/// qualities and all kinds of graphics cards.
///
/// `progress` hears how far it is several times a second and stops everything with `false`. Then the scenes that are
/// left are among the `unlit`. Call it on a thread that may take its time, after [`cook_game`](super::cook_game).
pub fn finish_light(
    documents: &[String],
    service: CookService,
    progress: &mut dyn FnMut(LightProgress<'_>) -> bool,
) -> FinishedLight {
    finish_on(&|| card(&GraphicsDevice::instance_3d()), documents, service, progress)
}

/// The same on the cards that `card` gives.
fn finish_on(
    card: &dyn Fn() -> Result<GraphicsDevice, String>,
    documents: &[String],
    service: CookService,
    progress: &mut dyn FnMut(LightProgress<'_>) -> bool,
) -> FinishedLight {
    let root = service.root().to_owned();
    let cache = LightCache::new(&root);
    let (mut light, mut scenes) = (FinishedLight::default(), vec![]);
    let documents: Vec<_> = documents.iter().filter(|path| !is_prefab(path)).cloned().collect();
    each_document(&root, &documents, |path, world| {
        // One that can't be read is among the problems of the models.
        let Ok(world) = world else { return };
        let shown = Extractor3D::default().extract(&world, 1.0, &[]);
        if !shown.light_probes.is_empty() && shown.environment.gi_mode >= GiMode::Probes as u32 {
            let around = shown.light_probes.clone();
            scenes.push((path.to_owned(), world, around));
        }
    });
    if scenes.is_empty() {
        return light;
    }
    let meshes = Meshes3D::new(service);
    let mut device = card();
    let (count, mut stopped) = (scenes.len(), false);
    for (number, (scene, mut world, volumes)) in scenes.into_iter().enumerate() {
        let done = match &device {
            _ if stopped => Err("stopped".into()),
            Err(why) => Err(why.clone()),
            Ok(device) => {
                let mut hears = |share, left| {
                    stopped = !progress(LightProgress { scene: &scene, number, scenes: count, share, left });
                    !stopped
                };
                finish(device, &meshes, &mut world, &volumes, &cache, &mut hears)
            }
        };
        let names = light_names(&Extractor3D::default().extract(&world, 1.0, &[]), &cache);
        light.found.extend(files_of_light(&root, &names));
        if let Err(why) = done {
            light.unlit.push((scene, why));
            // Whatever it was, the next scene gets a device that is whole.
            if !stopped && device.is_ok() {
                device = card();
            }
        }
    }
    light
}

fn card(instance: &wgpu::Instance) -> Result<GraphicsDevice, String> {
    let found = pollster::block_on(GraphicsDevice::request_3d(instance, None));
    let (device, _) = found.map_err(|why| format!("there is no graphics card for it: {why}"))?;
    let info = device.adapter.get_info();
    if info.device_type == wgpu::DeviceType::Cpu {
        // It would take days.
        return Err(format!("no graphics card for light baking, only {}", info.name));
    }
    Ok(device)
}

fn finish(
    device: &GraphicsDevice,
    meshes: &Meshes3D,
    world: &mut World,
    volumes: &[LightProbeVolume],
    cache: &LightCache,
    hears: &mut dyn FnMut(f32, Option<Duration>) -> bool,
) -> Result<(), String> {
    let (mut extractor, mut renderer) = (Extractor3D::default(), SceneRenderer3D::on(device));
    extractor.set_library(Some(meshes));
    let view = ViewRequest3D {
        extent: EXTENT,
        camera: Some(Camera { position: volumes[0].position, ..Default::default() }),
        settings: Settings3D { light_probe_faces: FACES, ..Settings3D::default() },
        // The scene may ask for a quality without probes, and the light is for the others.
        quality: Quality3D::Balanced,
        ..Default::default()
    };
    let (mut quiet, mut loaded, mut said, mut more) = (0, None, None, 0);
    // The least that was missing, and since when.
    let mut least = ((true, u32::MAX, u32::MAX), Instant::now());
    while quiet < QUIET || renderer.is_reading() {
        let frame = extractor.extract(world, 1.0, std::slice::from_ref(&view));
        let mut encoder = device.encoder("light");
        renderer.draw(&mut encoder, &frame);
        device.submit(encoder);
        device.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|why| format!("the graphics card stopped: {why}"))?;
        let stats = renderer.render().stats();
        let (share, kept) = renderer.render().light_progress();
        if extractor.waits_for_heights() {
            meshes.provide_collisions(world);
        }
        let loading = extractor.is_loading();
        quiet = if loading || stats.pages_missing > 0 || !kept { 0 } else { quiet + 1 };
        // Pages come and go while probes are drawn, so they count only when no probe gets any further.
        let missing = (loading, stats.light_probe_steps, stats.pages_missing);
        // There is more to do than before when something has changed, but that must not happen again and again.
        let changed = missing.1 > least.0.1 && more < CHANGES;
        more += u32::from(changed && !loading);
        if missing < least.0 || loading || quiet > 0 || changed {
            least = (missing, Instant::now());
        }
        if least.1.elapsed() > PATIENCE {
            return Err(format!("light baking stalled with {} probes remaining", stats.light_probes_left));
        }
        let start = *loaded.get_or_insert_with(Instant::now);
        if loading {
            loaded = None;
            std::thread::sleep(Duration::from_millis(5));
        }
        if said.is_none_or(|said: Instant| said.elapsed() > Duration::from_millis(200)) {
            said = Some(Instant::now());
            let left = (share > 0.02 && !loading).then(|| start.elapsed().mul_f32((1.0 - share) / share));
            if !hears(if loading { 0.0 } else { share }, left) {
                return Err("stopped".into());
            }
        }
    }
    let names = light_names(&extractor.extract(world, 1.0, &[]), cache);
    let written = names.iter().all(|[light, _]| matches!(cache.load(light), KeptLight::There(file) if is_finished(&file)));
    if written { Ok(()) } else { Err("can't write the baked light to the project cache".into()) }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use super::super::meshes::{MeshLibrary3D, MeshState3D};
    use super::*;
    use crate::assets3d::{CACHE_DIRECTORY, CookTicket, Keep, MeshSource};
    use crate::components3d::OmniLight3D;
    use crate::core::threading::WorkScheduler;
    use crate::render3d::nanite::PlantSway;

    /// A room with a door, a flame in it and a lamp outside. The quality is one without light probes.
    const ROOM: &str = r#"scene 3d
entity Room {
  entity Floor { position: (0, -0.5, 0), PrototypeBlock3D block { shape: box, size: (9, 1, 9) } },
  entity Roof { position: (0, 3.5, 0), PrototypeBlock3D block { shape: box, size: (9, 1, 9) } },
  entity Left { position: (-4, 1.5, 0), PrototypeBlock3D block { shape: box, size: (1, 3, 9) } },
  entity Right { position: (4, 1.5, 0), PrototypeBlock3D block { shape: box, size: (1, 3, 9) } },
  entity Back { position: (0, 1.5, -4), PrototypeBlock3D block { shape: box, size: (9, 3, 1) } },
  entity Flame { position: (1, 1.5, 1), OmniLight3D light { intensity: 200, range: 9 } },
  entity Lamp { position: (0, 2, 7), OmniLight3D light { intensity: 300, range: 6 } },
  entity Sky { Environment3D world { quality: performance } },
  entity Light { position: (0, 1.5, 0), LightProbeVolume3D probes { size: (7, 3, 8), spacing: 1.5 } }
}
"#;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("horizon-shine-{}-{name}", std::process::id()));
            std::fs::create_dir_all(root.join(CACHE_DIRECTORY)).unwrap();
            Self(root)
        }

        fn with_scenes(name: &str) -> (Self, Vec<String>) {
            let folder = Self::new(name);
            let dark = "scene 3d\nentity Floor { PrototypeBlock3D block { shape: box, size: (9, 1, 9) } }\n";
            for (path, text) in [("Room.scene.hor", ROOM), ("Dark.scene.hor", dark)] {
                std::fs::write(folder.0.join(path), text).unwrap();
            }
            (folder, vec!["Room.scene.hor".into(), "Dark.scene.hor".into()])
        }

        fn service(&self) -> CookService {
            CookService::new(&self.0, WorkScheduler::new(2))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn without_a_graphics_card_it_says_which_scenes_have_no_light() {
        let (folder, scenes) = Folder::with_scenes("none");
        let none = || Err("there is no graphics card".to_owned());
        let light = finish_on(&none, &scenes, folder.service(), &mut |_| true);
        assert!(light.found.is_empty());
        assert_eq!(light.unlit, [("Room.scene.hor".to_owned(), "there is no graphics card".to_owned())]);
    }

    fn vulkan() -> wgpu::Instance {
        GraphicsDevice::instance_3d_on(if cfg!(target_os = "macos") { wgpu::Backends::METAL } else { wgpu::Backends::VULKAN })
    }

    /// Faces of light probes that a game draws in so many frames, in which its flame flickers and sways.
    fn faces_of_a_game(folder: &Folder, instance: &wgpu::Instance, frames: u32) -> u32 {
        let device = card(instance).unwrap();
        let (mut extractor, mut renderer) = (Extractor3D::default(), SceneRenderer3D::on(&device));
        extractor.set_library(Some(&Meshes3D::new(folder.service())));
        let mut world = World::new();
        each_document(&folder.0, &["Room.scene.hor".into()], |_, read| world = read.unwrap());
        let flame = world.find("Flame").unwrap();
        let camera = Some(Camera { position: glam::Vec3::Y, ..Default::default() });
        let view = ViewRequest3D { extent: [320, 180], camera, quality: Quality3D::Balanced, ..Default::default() };
        let (mut faces, mut drawn, start) = (0, 0, Instant::now());
        while drawn < frames {
            assert!(start.elapsed() < Duration::from_secs(120));
            let phase = drawn as f32 * 0.7 + 1.0;
            world.get_mut::<OmniLight3D>(flame).unwrap().intensity = 200.0 * (1.0 + 0.2 * phase.sin());
            let frame = extractor.extract(&world, 1.0, std::slice::from_ref(&view));
            let mut encoder = device.encoder("a game");
            renderer.draw(&mut encoder, &frame);
            device.submit(encoder);
            device.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            faces += renderer.render().stats().light_probe_faces;
            drawn += u32::from(!extractor.is_loading());
        }
        faces
    }

    /// What was cooked, but the third mesh that was asked for only comes once it may, or turns out to be broken then.
    struct Late {
        cooked: CookService,
        asked: Vec<CookTicket>,
        comes: Arc<AtomicBool>,
        is_broken: bool,
    }

    impl MeshLibrary3D for Late {
        fn request(&mut self, source: MeshSource, plant: Option<PlantSway>) -> CookTicket {
            let ticket = MeshLibrary3D::request(&mut self.cooked, source, plant);
            self.asked.push(ticket);
            ticket
        }
        fn replace(&mut self, ticket: CookTicket, source: MeshSource, keep: Keep) -> bool {
            MeshLibrary3D::replace(&mut self.cooked, ticket, source, keep)
        }
        fn is_replacing(&self, ticket: CookTicket) -> bool {
            MeshLibrary3D::is_replacing(&self.cooked, ticket)
        }
        fn state(&self, ticket: CookTicket) -> MeshState3D {
            match (self.asked.get(2) == Some(&ticket), self.comes.load(Ordering::Relaxed)) {
                (true, false) => MeshState3D::Waiting,
                (true, true) if self.is_broken => MeshState3D::Failed("broken".into()),
                _ => MeshLibrary3D::state(&self.cooked, ticket),
            }
        }
        fn version(&self) -> u64 {
            MeshLibrary3D::version(&self.cooked) + u64::from(self.comes.load(Ordering::Relaxed))
        }
        fn release(&mut self, ticket: CookTicket) {
            MeshLibrary3D::release(&mut self.cooked, ticket);
        }
        fn light(&self) -> Option<Arc<dyn LightStore>> {
            MeshLibrary3D::light(&self.cooked)
        }
    }

    /// On a slow disk one wall may come long after the others. The finished light was drawn again as if it had gone, and whoever played
    /// saw that light once the loading screen was over.
    #[test]
    #[ignore = "needs a GPU"]
    fn a_wall_that_comes_late_leaves_the_finished_light_as_it_is() {
        let kinds = [("DX12", GraphicsDevice::instance_3d()), ("Vulkan", vulkan())];
        for ((kind, instance), is_broken) in kinds.iter().flat_map(|kind| [(kind, false), (kind, true)]) {
            let (project, scenes) = Folder::with_scenes("late");
            let light = finish_on(&|| card(instance), &scenes, project.service(), &mut |_| true);
            assert_eq!(light.unlit, vec![]);
            let (device, comes) = (card(instance).unwrap(), Arc::new(AtomicBool::new(false)));
            let (mut extractor, mut renderer) = (Extractor3D::default(), SceneRenderer3D::on(&device));
            let late = Late { cooked: project.service(), asked: vec![], comes: comes.clone(), is_broken };
            extractor.set_library(Some(&Meshes3D::shared(Arc::new(Mutex::new(late)))));
            let mut world = World::new();
            each_document(&project.0, &["Room.scene.hor".into()], |_, read| world = read.unwrap());
            let camera = Some(Camera { position: glam::Vec3::Y, ..Default::default() });
            let view = ViewRequest3D { extent: [320, 180], camera, quality: Quality3D::Balanced, ..Default::default() };
            let mut faces = |world: &World, frames: u32, waits: usize| {
                let (mut faces, mut drawn, start) = (0, 0, Instant::now());
                while drawn < frames {
                    assert!(start.elapsed() < Duration::from_secs(60), "{:?} is left to load", extractor.left_to_load());
                    let frame = extractor.extract(world, 1.0, std::slice::from_ref(&view));
                    let mut encoder = device.encoder("a slow disk");
                    renderer.draw(&mut encoder, &frame);
                    device.submit(encoder);
                    device.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                    faces += renderer.render().stats().light_probe_faces;
                    drawn += u32::from(extractor.left_to_load().0 == waits);
                }
                (faces, renderer.render().stats().light_probes)
            };
            let without = faces(&world, 60, 1);
            comes.store(true, Ordering::Relaxed);
            let whole = faces(&world, 150, 0);
            println!("{kind}, broken {is_broken}: faces and probes without the wall {without:?}, and then {whole:?}");
            assert!(without.1 > 0, "there are no probes, so this tells nothing");
            assert_eq!(without.0, 0, "{kind}");
            // Nobody waits for a mesh that can't come, and then the light is what it is without the wall.
            assert_eq!(whole.0 > 0, is_broken, "{kind}: {} faces", whole.0);
            // What goes from the whole scene is seen by the probes as before.
            let wall = world.find("Left").unwrap();
            world.destroy(wall);
            assert!(faces(&world, 150, 0).0 > 0, "{kind}: no probe saw that a wall went");
        }
    }

    /// A view that only draws when something changes, as an editor's.
    struct Still {
        device: GraphicsDevice,
        extractor: Extractor3D,
        renderer: SceneRenderer3D,
        view: ViewRequest3D,
        world: World,
    }

    impl Still {
        /// Draws one frame and gives the faces of light probes in it.
        fn draw(&mut self) -> u32 {
            let frame = self.extractor.extract(&self.world, 1.0, std::slice::from_ref(&self.view));
            assert!(frame.views.iter().all(|view| view.settings.taa == self.view.settings.taa && !view.settings.auto_exposure));
            let mut encoder = self.device.encoder("an editor");
            self.renderer.draw(&mut encoder, &frame);
            self.device.submit(encoder);
            self.device.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            self.renderer.render().stats().light_probe_faces
        }

        /// Draws for as long as the view asks for it. Gives the frames since all of it was loaded, and the faces in them.
        fn come_to_rest(&mut self, after: &str) -> (u32, u32) {
            let (mut frames, mut faces, start) = (0, 0, Instant::now());
            loop {
                faces += self.draw();
                if self.extractor.is_loading() {
                    frames = 0;
                    std::thread::sleep(Duration::from_millis(5));
                } else if !self.renderer.wants_frame() {
                    break;
                }
                frames += 1;
                let left = self.renderer.render().stats().light_probes_left;
                assert!(frames < MOST && start.elapsed() < Duration::from_secs(120), "it never rests {after}, {left} probes are left");
            }
            assert!(!self.renderer.render().is_easing(), "it stopped while light still came in {after}");
            // A window that is drawn for another reason doesn't wake it.
            for _ in 0..60 {
                assert_eq!((self.draw(), self.renderer.wants_frame()), (0, false), "something wakes it {after}");
            }
            // And it didn't stop too early: with every frame drawn there is nothing left to do either.
            self.extractor.rest_when_still(false);
            let more: u32 = (0..60).map(|_| self.draw()).sum();
            self.extractor.rest_when_still(true);
            assert_eq!((more, self.renderer.wants_frame()), (0, false), "it stopped before its light was there {after}");
            (frames, faces)
        }
    }

    /// Frames after which a view of the room must have come to rest, whatever happened in it.
    const MOST: u32 = 4000;

    /// An editor whose view never stops would keep the card busy for as long as it is open, and one that stops too early shows light that
    /// is half on its way. Both are looked at in a still scene, after a board at a wall was deleted, and after a cart moved for longer than
    /// the probes follow it.
    #[test]
    #[ignore = "needs a GPU"]
    fn a_view_rests_as_soon_as_its_light_is_there() {
        assert_eq!(std::env::var("HORIZON_GPU_TEST").as_deref(), Ok("1"), "set HORIZON_GPU_TEST=1");
        let things = "  entity Board { position: (-3.2, 1, 0), PrototypeBlock3D block { shape: box, size: (0.2, 2, 1.4) } },\n  \
            entity Cart { position: (1, 0.5, -2), PrototypeBlock3D block { shape: box, size: (0.8, 0.8, 0.8) } },\n  entity Flame";
        let room = ROOM.replace("  entity Flame", things).replace("quality: performance", "");
        for (kind, instance) in [("DX12", GraphicsDevice::instance_3d()), ("Vulkan", vulkan())] {
            for taa in [true, false] {
                let folder = Folder::new("still");
                std::fs::write(folder.0.join("Still.scene.hor"), &room).unwrap();
                let device = card(&instance).unwrap();
                let mut extractor = Extractor3D::default();
                extractor.set_library(Some(&Meshes3D::new(folder.service())));
                extractor.rest_when_still(true);
                let mut world = World::new();
                each_document(&folder.0, &["Still.scene.hor".into()], |_, read| world = read.unwrap());
                let (board, cart) = (world.find("Board").unwrap(), world.find("Cart").unwrap());
                let view = ViewRequest3D {
                    extent: [320, 180],
                    camera: Some(Camera { position: glam::Vec3::Y, ..Default::default() }),
                    settings: Settings3D { gi: GiMode::Probes, taa, auto_exposure: false, light_probe_faces: FACES, ..Default::default() },
                    ..Default::default()
                };
                let mut still = Still { renderer: SceneRenderer3D::on(&device), device, extractor, view, world };
                let first = still.come_to_rest("at the start");
                assert!(first.1 > 0, "no probe was drawn, so this tells nothing");
                still.world.destroy(board);
                let deleted = still.come_to_rest("after something was deleted");
                assert!(deleted.1 > 0, "no probe saw that the board went");
                for step in 0..150u8 {
                    let place = still.world.entity_mut(cart).unwrap();
                    place.transform3d_mut().unwrap().position.z = -2.0 + f32::from(step) * 0.01;
                    still.draw();
                }
                let moved = still.come_to_rest("after something moved for long");
                println!("{kind}, antialiasing {taa}: frames and faces until it rests {first:?}, {deleted:?} after a deletion, {moved:?} after a cart");
            }
        }
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn a_game_has_its_light_from_the_start() {
        assert_eq!(std::env::var("HORIZON_GPU_TEST").as_deref(), Ok("1"), "set HORIZON_GPU_TEST=1");
        let kinds = [("DX12", GraphicsDevice::instance_3d()), ("Vulkan", vulkan())];
        for (made, other) in [(0, 1), (1, 0)] {
            let (project, scenes) = Folder::with_scenes(kinds[made].0);
            let on = || card(&kinds[made].1);
            // Whoever stops it at once has a game without finished light, and hears of it.
            let light = finish_on(&on, &scenes, project.service(), &mut |_| false);
            assert_eq!(light.unlit, [("Room.scene.hor".to_owned(), "stopped".to_owned())]);

            let (mut shares, start) = (vec![], Instant::now());
            let light = finish_on(&on, &scenes, project.service(), &mut |at| {
                assert_eq!((at.scene, at.number, at.scenes), ("Room.scene.hor", 0, 1));
                shares.push(at.share);
                true
            });
            assert_eq!((light.found.len(), light.unlit), (2, vec![]));
            let first = start.elapsed();
            assert!(shares.iter().any(|share| (0.05..0.95).contains(share)), "{shares:?}");
            let again = finish_on(&on, &scenes, project.service(), &mut |_| true);
            assert_eq!(again.found, light.found);
            println!("{}: {first:.1?}, and {:.1?} for the second time", kinds[made].0, start.elapsed() - first);

            // The computer of a player has the scene and what the publisher found.
            let (player, _) = Folder::with_scenes("player");
            let place = |light: &PackedLight| Path::new(CACHE_DIRECTORY).join(&light.file);
            for (about, file) in &light.found {
                std::fs::copy(file, player.0.join(place(about))).unwrap();
            }
            for number in [made, other] {
                let faces = faces_of_a_game(&player, &kinds[number].1, 150);
                assert_eq!(faces, 0, "{} with light from {}", kinds[number].0, kinds[made].0);
            }
            // Without the list of the lamps the flame would hide the light.
            let (blind, _) = Folder::with_scenes("blind");
            let largest = light.found.iter().max_by_key(|(about, _)| about.size).unwrap();
            std::fs::copy(&largest.1, blind.0.join(place(&largest.0))).unwrap();
            assert!(faces_of_a_game(&blind, &kinds[made].1, 60) > 0);
        }
    }
}
