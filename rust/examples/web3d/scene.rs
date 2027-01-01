//! A scene of a project, loaded and drawn the way a finished game does it. In a browser its meshes and textures come over the
//! network, from the folder that `web3d pack` makes.
//!
//! With the feature `scripting` a project's scripts run too, with physics, and the scene stands still after [`TICKS`]. A page
//! and the PC take the same steps, so [`report`](Shown::report) has to say the same on both.

use std::sync::Arc;

use horizon::assets2d::{Assets2D, Registry, SceneAssets};
use horizon::assets3d::CookService;
use horizon::content::{ContentSource, ContentStore};
use horizon::core::threading::WorkScheduler;
use horizon::graphics::GraphicsDevice;
use horizon::render3d::GpuLayer;
use horizon::scene::World;
use horizon::scene3d::{Extractor3D, Meshes3D, SceneRenderer3D, ViewRequest3D};
use horizon_gpu::util::TextureBlitter;

use super::{Failure, Shown};

/// What `web3d pack` makes in the folder it is given: the documents, a list of them, and the cooked files.
pub const FILES: &str = "files.txt";
pub const COOKED: &str = "cooked";
/// Frames that a picture waits at most, if something never comes.
const LATEST: u32 = 2_000;
/// Frames without anything on its way.
const QUIET: u32 = 64;
/// Steps of a sixtieth of a second that a scene with scripts goes on for.
#[cfg(feature = "scripting")]
const TICKS: u64 = 300;
/// Of them in one frame. A page on a software adapter draws about one frame a second.
#[cfg(feature = "scripting")]
const AT_ONCE: u32 = 6;

pub struct SceneStage {
    gpu: GraphicsDevice,
    renderer: SceneRenderer3D,
    extractor: Extractor3D,
    world: World,
    blitter: TextureBlitter,
    work: Arc<WorkScheduler>,
    frame: u32,
    quiet: u32,
    /// Images of the room around a light probe that were drawn. None if the game came with finished light.
    probe_faces: u32,
    #[cfg(feature = "scripting")]
    game: Option<play::Game>,
}

#[cfg(feature = "scripting")]
pub mod play {
    use std::io;
    use std::sync::Arc;

    use horizon::assets2d::{SceneAssets, SceneSpec};
    use horizon::content::{ContentSource, ReadAll};
    use horizon::gameplay::{
        GameplayHost, ProjectFiles, ScriptProject, TickInput, set_scene_gravity,
    };
    use horizon::scene::World;

    use super::{Failure, TICKS};

    struct Files(Arc<dyn ContentSource>);

    impl ProjectFiles for Files {
        fn list(&self) -> Vec<String> {
            let names = self.0.enumerate_files("", "*.hor", true);
            // A disk of Windows says it with the other stroke.
            let mut names: Vec<_> = names.iter().map(|name| name.replace('\\', "/")).collect();
            names.sort();
            names
        }
        fn read(&self, path: &str) -> io::Result<Vec<u8>> {
            self.0.read_bytes(path)
        }
    }

    pub struct Game(GameplayHost);

    impl Game {
        /// Nothing for a project without scripts.
        pub fn new(
            files: Arc<dyn ContentSource>,
            assets: &SceneAssets,
        ) -> Result<Option<Self>, Failure> {
            let project = ScriptProject::scan(&Files(files));
            if project.scripts.is_empty() {
                return Ok(None);
            }
            Ok(Some(Self(GameplayHost::for_project(
                project,
                Some(assets.clone()),
            )?)))
        }

        pub fn fill(&self, world: &mut World, spec: &SceneSpec, assets: &SceneAssets) {
            world.resources.insert(assets.clone());
            let report = spec.apply_with(world, self.0.registry(), Some(assets));
            if !report.is_clean() {
                say(&format!("{report:?}"));
            }
            set_scene_gravity(world, spec);
            world.initialize_all();
        }

        pub fn step(&mut self, world: &mut World) {
            if self.0.fault().is_none() && !self.is_over() {
                if let Err(fault) = self.0.step(world, 1.0 / 60.0, &TickInput::default()) {
                    say(&format!("a script failed: {fault}"));
                }
            }
        }

        pub fn is_over(&self) -> bool {
            self.0.tick() >= TICKS || self.0.fault().is_some()
        }

        /// Where everything is that has a name, in a hundredth of a millimetre.
        pub fn report(&self, world: &World) -> String {
            let mut places: Vec<_> = world
                .iter()
                .filter_map(|(id, _)| {
                    let at = world.world_matrix(id)?.translation;
                    Some(format!("{} {at:.5}", self.0.scene_path(id)?))
                })
                .collect();
            places.sort();
            format!("tick {}, {}", self.0.tick(), places.join(", "))
        }
    }

    /// All steps of a scene without a picture, to lay beside what a page reports.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn steps(files: Arc<dyn ContentSource>, scene: &str) -> Result<String, Failure> {
        use horizon::assets2d::Assets2D;
        use horizon::content::ContentStore;
        let assets = Assets2D::new(Arc::new(ContentStore::new(files.clone())));
        let scope = SceneAssets::new(&assets, scene);
        let mut world = World::new();
        let mut game = Game::new(files, &scope)?.ok_or("the project has no scripts")?;
        let spec = scope.scene_spec(scene)?;
        game.fill(&mut world, &spec, &scope);
        while !game.is_over() {
            game.step(&mut world);
        }
        Ok(game.report(&world))
    }

    fn say(what: &str) {
        #[cfg(target_arch = "wasm32")]
        web_sys::console::error_1(&what.into());
        #[cfg(not(target_arch = "wasm32"))]
        eprintln!("{what}");
    }
}

impl SceneStage {
    pub fn new(
        gpu: GraphicsDevice,
        onto: horizon_gpu::TextureFormat,
        documents: Arc<dyn ContentSource>,
        scene: &str,
        meshes: CookService,
    ) -> Result<Self, Failure> {
        let assets = Assets2D::new(Arc::new(ContentStore::new(documents.clone())));
        let scope = SceneAssets::new(&assets, scene);
        let mut world = World::new();
        let spec = scope.scene_spec(scene)?;
        #[cfg(feature = "scripting")]
        let game = play::Game::new(documents, &scope)?;
        #[cfg(feature = "scripting")]
        if let Some(game) = &game {
            game.fill(&mut world, &spec, &scope);
        }
        if world.iter().next().is_none() {
            spec.apply_with(&mut world, &Registry::standard(), Some(&scope));
        }
        let work = meshes.work().clone();
        let mut extractor = Extractor3D::default();
        extractor.set_library(Some(&Meshes3D::new(meshes)));
        Ok(Self {
            renderer: SceneRenderer3D::on(&gpu),
            blitter: TextureBlitter::new(&gpu.device, onto),
            gpu,
            extractor,
            world,
            work,
            frame: 0,
            quiet: 0,
            probe_faces: 0,
            #[cfg(feature = "scripting")]
            game,
        })
    }
}

impl Shown for SceneStage {
    fn gpu(&self) -> &GraphicsDevice {
        &self.gpu
    }

    /// The scene has a camera of its own, which stays where it is.
    fn draw(&mut self, onto: &horizon_gpu::TextureView, extent: [u32; 2], _turn: f32) {
        // A game's engine does this before each frame. In a browser nothing runs beside the page.
        self.work.pump();
        #[cfg(feature = "scripting")]
        if let Some(game) = &mut self.game {
            (0..AT_ONCE).for_each(|_| game.step(&mut self.world));
        }
        let view = ViewRequest3D {
            extent,
            ..Default::default()
        };
        let frame = self.extractor.extract(&self.world, 1.0, &[view]);
        let mut encoder = self.gpu.encoder("web3d scene");
        self.renderer.draw(&mut encoder, &frame);
        if let Some(picture) = self.renderer.layers().get(GpuLayer::default()) {
            self.blitter
                .copy(&self.gpu.device, &mut encoder, picture, onto);
        }
        self.gpu.submit(encoder);
        self.frame += 1;
        self.probe_faces += self.renderer.render().stats().light_probe_faces;
        #[cfg(feature = "scripting")]
        let moves = self.game.as_ref().is_some_and(|game| !game.is_over());
        #[cfg(not(feature = "scripting"))]
        let moves = false;
        let coming = moves
            || self.extractor.is_loading()
            || self.extractor.is_sharpening()
            || self.renderer.render().stats().pages_missing > 0
            || self.renderer.wants_frame();
        self.quiet = if coming { 0 } else { self.quiet + 1 };
    }

    fn is_settled(&self) -> bool {
        self.quiet >= QUIET || self.frame >= LATEST
    }

    fn report(&self) -> String {
        #[cfg(feature = "scripting")]
        let game = self.game.as_ref().map(|game| game.report(&self.world));
        #[cfg(not(feature = "scripting"))]
        let game = None::<String>;
        format!(
            "{} frame {}, probe faces {}, loading {}, sharpening {}, another frame {}, {:?}",
            game.unwrap_or_default(),
            self.frame,
            self.probe_faces,
            self.extractor.is_loading(),
            self.extractor.is_sharpening(),
            self.renderer.wants_frame(),
            self.renderer.render().stats()
        )
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub mod native {
    use std::fs;
    use std::path::Path;

    use horizon::assets3d::CookService;
    use horizon::core::threading::WorkScheduler;
    use horizon::render3d::nanite::mesh3d::primitives;
    use horizon::scene3d::cook_game;

    use super::super::Failure;
    use super::{COOKED, FILES};

    /// A hall with a hole cut into its wall, and a ball with 160,000 triangles and two textures.
    const HALL: &str = r#"scene 3d

entity World {
    Environment3D environment { sky: { mode: atmosphere }, gi: { mode: sky }, fog: { density: 0.01 }, exposure: { mode: manual, ev100: 14 } },
}
entity Sun {
    rotation: (-38, 32, 0),
    DirectionalLight3D light { illuminance: 90000 },
}
entity Eye {
    position: (0, 1.7, 7),
    rotation: (-6, 0, 0),
    Camera3D camera { fov: 55deg },
}
entity Floor { position: (0, -0.5, 0), PrototypeBlock3D block { shape: box, size: (14, 1, 14) } }
entity Wall {
    position: (0, 1.5, -3),
    PrototypeBlock3D block { shape: box, size: (9, 3, 0.3), material: "orange" },
    entity Door { position: (1.8, -0.4, 0), PrototypeBlock3D block { size: (1.1, 2.2, 1), csg: subtract } },
}
entity Ball {
    position: (-1.3, 1, 0),
    Mesh3D mesh { asset: "models/ball.obj" },
    Material3D look { maps: { base_color: "models/tiles.png", normal: "models/bumps.png" }, roughness: 0.35 },
}
entity Step { position: (1.9, 0.25, 0.6), PrototypeBlock3D block { shape: box, size: (1.6, 0.5, 1.2) } }
"#;

    /// A room with a window and a lamp, whose light goes from wall to wall. Everything is turned, because a browser has another
    /// sine and has to find the finished light all the same.
    const ROOM: &str = r#"scene 3d

entity World {
    Environment3D environment { sky: { mode: atmosphere }, gi: { mode: probes }, exposure: { mode: manual, ev100: 9 } },
}
entity Sun {
    rotation: (-33.7, 152.3, 0),
    DirectionalLight3D light { illuminance: 90000 },
}
entity House {
    rotation: (0, 17.3, 0),
    entity Eye { position: (1.7, 1.5, 1.6), rotation: (-8, 43, 0), Camera3D camera { fov: 70deg } },
    entity Floor { position: (0, -0.1, 0), PrototypeBlock3D block { shape: box, size: (5.4, 0.2, 4.4) } },
    entity Ceiling { position: (0, 2.7, 0), PrototypeBlock3D block { shape: box, size: (5.4, 0.2, 4.4) } },
    entity Left { position: (-2.6, 1.3, 0), PrototypeBlock3D block { shape: box, size: (0.2, 2.6, 4), material: "orange" } },
    entity Right { position: (2.6, 1.3, 0), PrototypeBlock3D block { shape: box, size: (0.2, 2.6, 4) } },
    entity Front { position: (0, 1.3, 2.1), PrototypeBlock3D block { shape: box, size: (5.4, 2.6, 0.2) } },
    entity Back {
        position: (0, 1.3, -2.1),
        PrototypeBlock3D block { shape: box, size: (5.4, 2.6, 0.2) },
        entity Window { position: (0.6, 0.2, 0), PrototypeBlock3D block { size: (1.6, 1.2, 1), csg: subtract } },
    },
    entity Box { position: (-1.2, 0.4, -0.7), rotation: (0, 28.4, 0), PrototypeBlock3D block { shape: box, size: (0.8, 0.8, 0.8) } },
    entity Lamp { position: (-1.6, 2, 1.1), OmniLight3D light { range: 8, intensity: 300 } },
    entity Probes { position: (0, 1.3, 0), LightProbeVolume3D probes { size: (5, 2.6, 4) } },
}
"#;

    /// Ground with four layers under a low sun: earth, tiles, pebbles with a height and bumps, and one that is only a colour. The
    /// second piece shares the mask of the first and is turned.
    const FIELD: &str = r#"scene 3d

entity World {
    Environment3D environment { sky: { mode: atmosphere }, gi: { mode: sky }, exposure: { mode: manual, ev100: 13 } },
}
entity Sun {
    rotation: (-24, 40, 0),
    DirectionalLight3D light { illuminance: 60000 },
}
entity Eye {
    position: (0, 2.2, 8.5),
    rotation: (-16, 0, 0),
    Camera3D camera { fov: 60deg },
}
entity Near {
    position: (0, -0.5, 2),
    PrototypeBlock3D block { shape: box, size: (16, 1, 12) },
    Terrain3D ground { mask: "models/paths.png", size: (16, 24), center: (0, -6), sharpness: 0.8 },
    TerrainLayer3D earth { base_color: 0xa08c76, roughness: 0.95 },
    TerrainLayer3D tiles { paint: red, base_color_map: "models/tiles.png", normal_map: "models/bumps.png", tile_size: 3, scatter: false, variation: 0.2 },
    TerrainLayer3D pebbles { paint: green, base_color_map: "models/pebbles.png", height_map: "models/pebbles.png", tile_size: 1.5 },
    TerrainLayer3D moss { paint: blue, base_color: 0x6f9550 },
}
entity Far {
    position: (0, -0.5, -10),
    rotation: (0, 180, 0),
    PrototypeBlock3D block { shape: box, size: (16, 1, 12) },
    Terrain3D ground { mask: "models/paths.png", size: (16, 24), center: (0, -6) },
    TerrainLayer3D pebbles { base_color_map: "models/pebbles.png", height_map: "models/pebbles.png", tile_size: 1.5 },
    TerrainLayer3D tiles { paint: red, base_color_map: "models/tiles.png", tile_size: 3, scatter: false },
}
entity Ball {
    position: (-2.2, 1, 1),
    Mesh3D mesh { asset: "models/ball.obj" },
    Material3D look { base_color: 0xe8e8ea, roughness: 0.15, metallic: 1 },
}
"#;

    /// Three rooms in a row behind each other, each with probes of its own: a coarse volume round all of them, one in the middle
    /// that is turned with its room and counts more, and a small dense one at the end. Light comes in at both ends only.
    const HOUSE: &str = r#"scene 3d

entity World {
    Environment3D environment { sky: { mode: atmosphere }, gi: { mode: probes }, exposure: { mode: manual, ev100: 8 } },
}
entity Sun {
    rotation: (-41.3, 163.7, 0),
    DirectionalLight3D light { illuminance: 90000 },
}
entity Eye { position: (0.9, 1.6, 5.4), rotation: (-5, 6, 0), Camera3D camera { fov: 68deg } }
entity Floor { position: (0, -0.1, 0), PrototypeBlock3D block { shape: box, size: (5.4, 0.2, 13.4) } }
entity Ceiling { position: (0, 2.7, 0), PrototypeBlock3D block { shape: box, size: (5.4, 0.2, 13.4) } }
entity Left { position: (-2.6, 1.3, 0), PrototypeBlock3D block { shape: box, size: (0.2, 2.6, 13), material: "orange" } }
entity Right { position: (2.6, 1.3, 0), PrototypeBlock3D block { shape: box, size: (0.2, 2.6, 13) } }
entity Front { position: (0, 1.3, 6.6), PrototypeBlock3D block { shape: box, size: (5.4, 2.6, 0.2) } }
entity Back {
    position: (0, 1.3, -6.6),
    PrototypeBlock3D block { shape: box, size: (5.4, 2.6, 0.2) },
    entity Window { position: (0.4, 0.2, 0), PrototypeBlock3D block { size: (2.4, 1.4, 1), csg: subtract } },
}
entity First {
    position: (0, 1.3, 2.2),
    PrototypeBlock3D block { shape: box, size: (5, 2.6, 0.2) },
    entity Door { position: (-0.6, -0.3, 0), PrototypeBlock3D block { size: (1.4, 2, 1), csg: subtract } },
}
entity Second {
    position: (0, 1.3, -2.2),
    PrototypeBlock3D block { shape: box, size: (5, 2.6, 0.2) },
    entity Door { position: (0.4, -0.3, 0), PrototypeBlock3D block { size: (1.4, 2, 1), csg: subtract } },
}
entity Lamp { position: (1.7, 2.1, 4.8), OmniLight3D light { range: 7, intensity: 220 } }
entity All { position: (0, 1.3, 0), LightProbeVolume3D probes { size: (5.4, 2.6, 13.4), spacing: 2 } }
entity Middle { position: (0, 1.3, 0), rotation: (0, 21.7, 0), LightProbeVolume3D probes { size: (3.4, 2.5, 3.2), spacing: 0.8, priority: 1 } }
entity Last { position: (0, 1.3, -4.4), LightProbeVolume3D probes { size: (5, 2.5, 4), spacing: 0.7, blend: 0.3, priority: 2 } }
"#;

    /// Six crates and a ball that fall into a yard, where a beam turns that a script moves. It also pushes the ball.
    const YARD: &str = r#"scene 3d

entity World {
    Environment3D environment { sky: { mode: atmosphere }, gi: { mode: sky }, exposure: { mode: manual, ev100: 14 } },
}
entity Sun {
    rotation: (-38, 32, 0),
    DirectionalLight3D light { illuminance: 90000 },
}
entity Eye {
    position: (0, 4, 9),
    rotation: (-20, 0, 0),
    Camera3D camera { fov: 55deg },
}
entity Floor { position: (0, -0.5, 0), PrototypeBlock3D block { shape: box, size: (14, 1, 14) } }
entity Beam { position: (0, 0.4, 0), Beam beam {}, PrototypeBlock3D block { size: (5, 0.4, 0.4), material: "orange" } }
entity Ball { position: (2.5, 3, 1), RigidBody3D body { mass: 2 }, Collider3D hull { shape: sphere, radius: 0.5 }, PrototypeBlock3D block { shape: sphere, size: (1, 1, 1), material: "orange" } }
entity A { position: (-2, 2, 0.1), RigidBody3D body {}, PrototypeBlock3D block { size: (0.8, 0.8, 0.8) } }
entity B { position: (-1.9, 3.2, 0), RigidBody3D body {}, PrototypeBlock3D block { size: (0.8, 0.8, 0.8) } }
entity C { position: (-2.1, 4.4, 0.2), RigidBody3D body {}, PrototypeBlock3D block { size: (0.8, 0.8, 0.8) } }
entity D { position: (1.8, 2, -1.5), RigidBody3D body {}, PrototypeBlock3D block { size: (0.8, 0.8, 0.8) } }
entity E { position: (1.9, 3.2, -1.4), RigidBody3D body {}, PrototypeBlock3D block { size: (0.8, 0.8, 0.8) } }
entity F { position: (1.7, 4.4, -1.6), RigidBody3D body {}, PrototypeBlock3D block { size: (0.8, 0.8, 0.8) } }
"#;
    const BEAM: &str = r#"behaviour Beam {
    var ticks: int = 0;
    on fixed_tick(dt) {
        this.ticks += 1;
        me.transform.rotation = vec3(0.0, this.ticks * 1.5, 0.0);
        if (this.ticks == 90) scene.Ball.body.apply_impulse(vec3(-6.0, 6.0, -2.0));
    }
}
"#;

    /// Writes a small project to try this with.
    pub fn make(project: &Path) -> Result<(), Failure> {
        fs::create_dir_all(project.join("scenes"))?;
        fs::create_dir_all(project.join("models"))?;
        fs::write(project.join("scenes/Hall.scene.hor"), HALL)?;
        fs::write(project.join("scenes/Room.scene.hor"), ROOM)?;
        fs::write(project.join("scenes/Field.scene.hor"), FIELD)?;
        fs::write(project.join("scenes/House.scene.hor"), HOUSE)?;
        fs::create_dir_all(project.join("scripts"))?;
        fs::write(project.join("scenes/Yard.scene.hor"), YARD)?;
        fs::write(project.join("scripts/Beam.hor"), BEAM)?;
        let ball = primitives::sphere(1.0, 400);
        let mut text = String::new();
        use std::fmt::Write;
        for ((p, n), uv) in ball.positions.iter().zip(&ball.normals).zip(&ball.uvs) {
            writeln!(
                text,
                "v {} {} {}\nvn {} {} {}\nvt {} {}",
                p.x,
                p.y,
                p.z,
                n.x,
                n.y,
                n.z,
                uv.x,
                1.0 - uv.y
            )?;
        }
        for [a, b, c] in ball.indices.iter().map(|t| t.map(|i| i + 1)) {
            writeln!(text, "f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}")?;
        }
        fs::write(project.join("models/ball.obj"), text)?;
        let picture = |name: &str, texel: &dyn Fn(u32, u32) -> [u8; 3]| {
            let image = image::RgbImage::from_fn(1024, 1024, |x, y| image::Rgb(texel(x, y)));
            image.save(project.join("models").join(name))
        };
        let near_a_joint = |x: u32, y: u32| x % 128 < 6 || y % 128 < 6;
        picture(
            "tiles.png",
            &|x, y| match (near_a_joint(x, y), (x / 128 + y / 128) % 2) {
                (true, _) => [60, 58, 55],
                (_, 0) => [190, 70, 45],
                _ => [225, 205, 170],
            },
        )?;
        picture("bumps.png", &|x, y| {
            let slope = |at: u32| match at % 128 {
                0..6 => 70,
                6..12 => 186,
                _ => 128,
            };
            [slope(x), slope(y), 235]
        })?;
        // Round stones that lie in a grid, each a bit off its place, white on top.
        picture("pebbles.png", &|x, y| {
            let from = |at: u32, other: u32| (at % 64) as f32 - 32.0 - ((other / 64 * 37 + 11) % 13) as f32 + 6.0;
            let height = 1.0 - from(x, y).hypot(from(y, x)) / 30.0;
            [(60.0 + 170.0 * height.clamp(0.0, 1.0).sqrt()) as u8; 3]
        })?;
        // A path that winds down the middle, pebbles beside it and moss in the corners.
        picture("paths.png", &|x, y| {
            let (across, along) = (x as f32 / 1024.0 - 0.5, y as f32 / 1024.0);
            let off = (across - 0.12 * (along * 9.0).sin()).abs();
            let level = |from: f32, to: f32| (((off - from) / (to - from)).clamp(0.0, 1.0) * 255.0) as u8;
            let (path, side) = (255 - level(0.07, 0.09), level(0.16, 0.24));
            [path, level(0.07, 0.09).saturating_sub(side), if along > 0.75 { side } else { 0 }]
        })?;
        Ok(())
    }

    /// Cooks what the scenes and prefabs of a project show, and puts it into `folder` with them.
    pub fn pack(project: &Path, folder: &Path) -> Result<(), Failure> {
        let mut documents = vec![];
        let mut scripts = vec![];
        let mut folders = vec![project.to_owned()];
        while let Some(from) = folders.pop() {
            for entry in fs::read_dir(from)? {
                let path = entry?.path();
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                if path.is_dir() && !name.starts_with('.') {
                    folders.push(path);
                } else if name.ends_with(".hor") {
                    let place = path
                        .strip_prefix(project)?
                        .to_string_lossy()
                        .replace('\\', "/");
                    let shows = name.ends_with(".scene.hor") || name.ends_with(".prefab.hor");
                    if shows { &mut documents } else { &mut scripts }.push(place);
                }
            }
        }
        documents.sort();
        let mut service = CookService::new(project, WorkScheduler::new(4));
        let game = cook_game(&documents, &mut service, &mut |_, _| true).ok_or("stopped")?;
        if !game.problems.is_empty() {
            return Err(game.problems.join("\n").into());
        }
        let cooked = folder.join(COOKED);
        fs::create_dir_all(&cooked)?;
        // All cooked files lie beside each other, and their names are made from what is in them.
        let name = |place: &str| place.rsplit('/').next().unwrap_or_default().to_owned();
        for (place, file) in &game.files {
            fs::copy(file, cooked.join(name(place)))?;
        }
        fs::write(cooked.join(name(&game.index.0)), &game.index.1)?;
        documents.append(&mut scripts);
        for document in &documents {
            let to = folder.join(document);
            fs::create_dir_all(to.parent().ok_or("no folder")?)?;
            fs::copy(project.join(document), to)?;
        }
        fs::write(folder.join(FILES), documents.join("\n"))?;
        let bytes: u64 = game
            .files
            .values()
            .filter_map(|file| Some(fs::metadata(file).ok()?.len()))
            .sum();
        println!(
            "{} documents and {} cooked files with {} KiB",
            documents.len(),
            game.files.len(),
            bytes >> 10
        );
        Ok(())
    }
}
