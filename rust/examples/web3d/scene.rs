//! A scene of a project, loaded and drawn the way a finished game does it. In a browser its meshes and textures come over the
//! network, from the folder that `web3d pack` makes.

use std::sync::Arc;

use horizon::assets2d::{Assets2D, Registry, SceneAssets};
use horizon::assets3d::CookService;
use horizon::content::{ContentSource, ContentStore};
use horizon::core::threading::WorkScheduler;
use horizon::graphics::GraphicsDevice;
use horizon::render3d::GpuLayer;
use horizon::scene::World;
use horizon::scene3d::{Extractor3D, Meshes3D, SceneRenderer3D, ViewRequest3D};
use wgpu::util::TextureBlitter;

use super::{Failure, Shown};

/// What `web3d pack` makes in the folder it is given: the documents, a list of them, and the cooked files.
pub const FILES: &str = "files.txt";
pub const COOKED: &str = "cooked";
/// Frames that a picture waits at most, if something never comes.
const LATEST: u32 = 2_000;
/// Frames without anything on its way.
const QUIET: u32 = 64;

pub struct SceneStage {
    gpu: GraphicsDevice,
    renderer: SceneRenderer3D,
    extractor: Extractor3D,
    world: World,
    blitter: TextureBlitter,
    work: Arc<WorkScheduler>,
    frame: u32,
    quiet: u32,
}

impl SceneStage {
    pub fn new(
        gpu: GraphicsDevice,
        onto: wgpu::TextureFormat,
        documents: Arc<dyn ContentSource>,
        scene: &str,
        meshes: CookService,
    ) -> Result<Self, Failure> {
        let assets = Assets2D::new(Arc::new(ContentStore::new(documents)));
        let scope = SceneAssets::new(&assets, scene);
        let mut world = World::new();
        scope
            .scene_spec(scene)?
            .apply_with(&mut world, &Registry::standard(), Some(&scope));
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
        })
    }
}

impl Shown for SceneStage {
    fn gpu(&self) -> &GraphicsDevice {
        &self.gpu
    }

    /// The scene has a camera of its own, which stays where it is.
    fn draw(&mut self, onto: &wgpu::TextureView, extent: [u32; 2], _turn: f32) {
        // A game's engine does this before each frame. In a browser nothing runs beside the page.
        self.work.pump();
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
        let coming = self.extractor.is_loading()
            || self.extractor.is_sharpening()
            || self.renderer.render().stats().pages_missing > 0
            || self.renderer.wants_frame();
        self.quiet = if coming { 0 } else { self.quiet + 1 };
    }

    fn is_settled(&self) -> bool {
        self.quiet >= QUIET || self.frame >= LATEST
    }

    fn report(&self) -> String {
        format!(
            "frame {}, loading {}, sharpening {}, another frame {}, {:?}",
            self.frame,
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
    WorldEnvironment3D environment { sky: atmosphere, gi: sky, exposure: manual, exposure_ev100: 14, fog_density: 0.01 },
}
entity Sun {
    rotation: (-38, 32, 0),
    DirectionalLight3D light { illuminance: 90000 },
}
entity Eye {
    at: (0, 1.7, 7),
    rotation: (-6, 0, 0),
    Camera3D camera { fov: 55 },
}
entity Floor { at: (0, -0.5, 0), PrototypeBlock3D block { shape: box, size: (14, 1, 14) } }
entity Wall {
    at: (0, 1.5, -3),
    PrototypeBlock3D block { shape: box, size: (9, 3, 0.3), material: "orange" },
    entity Door { at: (1.8, -0.4, 0), PrototypeBlock3D block { size: (1.1, 2.2, 1), csg: subtract } },
}
entity Ball {
    at: (-1.3, 1, 0),
    NaniteMesh3D mesh { asset: "models/ball.obj" },
    Material3D look { base_color_map: "models/tiles.png", normal_map: "models/bumps.png", roughness: 0.35 },
}
entity Step { at: (1.9, 0.25, 0.6), PrototypeBlock3D block { shape: box, size: (1.6, 0.5, 1.2) } }
"#;

    /// Writes a small project to try this with.
    pub fn make(project: &Path) -> Result<(), Failure> {
        fs::create_dir_all(project.join("scenes"))?;
        fs::create_dir_all(project.join("models"))?;
        fs::write(project.join("scenes/Hall.scene.hor"), HALL)?;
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
        Ok(())
    }

    /// Cooks what the scenes and prefabs of a project show, and puts it into `folder` with them.
    pub fn pack(project: &Path, folder: &Path) -> Result<(), Failure> {
        let mut documents = vec![];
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
                } else if name.ends_with(".scene.hor") || name.ends_with(".prefab.hor") {
                    let place = path
                        .strip_prefix(project)?
                        .to_string_lossy()
                        .replace('\\', "/");
                    documents.push(place);
                }
            }
        }
        documents.sort();
        let mut service = CookService::new(project, WorkScheduler::new(4));
        let game = cook_game(&documents, &mut service, &mut |_, _| true).ok_or("it was stopped")?;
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
