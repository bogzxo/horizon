//! A small 3D scene on the renderer alone, the same in a browser and on the PC.
//!
//! `web/build.ps1 web3d` cooks the meshes, builds the page and puts both into one folder. On the PC
//! `cargo run --features nanite --example web3d -- picture <folder of meshes> <picture.png>` draws what the page shows
//! first, on a device with nothing that a browser lacks, so the two pictures can be laid side by side.
//!
//! `?scene=glass,fog,grass` adds these to the scene, and `evening` puts out the sun and lights a lamp, with light probes
//! and a box of reflections. On the PC the same words are the last argument.
//!
//! `?scene=scenes/Hall.scene.hor` shows a scene of a project instead, see [`scene`]. On the PC `web3d make <project>` writes
//! a small one, `web3d pack <project> <folder>` cooks it for the page, whose folder is `game` beside the meshes, and
//! `web3d scene <project> <scene> <picture.png>` draws it. With the feature `scripting`, `web3d steps <project> <scene>` runs
//! its scripts and physics without a picture and says where everything is afterwards, as the page does in `data-settled`.

use std::sync::Arc;

use glam::{Quat, Vec2, Vec3, vec3};
use horizon::content::{FetchSource, ReadAll};
use horizon::graphics::GraphicsDevice;
use horizon::render3d::glass::instance_flags;
use horizon::render3d::grass::GrassField;
use horizon::render3d::nanite::gpu::*;
use horizon::render3d::nanite::page::{ByteRange, StreamedMesh};
use horizon::render3d::view::instance_rows;
use horizon::render3d::{
    Camera, Caps3D, GiMode, GpuLayer, GpuLayers, InlineJobs, LightProbeVolume, MeshHandle,
    Projection3D, ReflectionProbe, Render3D, RenderWorld3D, Settings3D, View3D,
};
use horizon_gpu::util::TextureBlitter;

#[path = "web3d/scene.rs"]
mod scene;

type Failure = Box<dyn std::error::Error>;

/// What a page or a picture shows.
trait Shown {
    fn gpu(&self) -> &GraphicsDevice;
    /// Draws the scene from `turn` radians round it.
    fn draw(&mut self, onto: &horizon_gpu::TextureView, extent: [u32; 2], turn: f32);
    fn is_settled(&self) -> bool;
    /// For whoever reads the log.
    fn report(&self) -> String;
}

const MESHES: [&str; 4] = ["ground", "box", "ball", "pillar"];
/// Frames until the history of antialiasing and the shadows have settled.
const SETTLED: u32 = 64;
/// Frames that light probes get at most to finish.
const LATEST: u32 = 600;

/// A file that came whole.
struct Whole(Vec<u8>);

impl ByteRange for Whole {
    fn size(&self) -> u64 {
        self.0.len() as u64
    }
    fn read_at(&self, at: u64, into: &mut [u8]) -> std::io::Result<()> {
        let from = usize::try_from(at)
            .ok()
            .and_then(|at| self.0.get(at..)?.get(..into.len()));
        into.copy_from_slice(from.ok_or(std::io::ErrorKind::UnexpectedEof)?);
        Ok(())
    }
}

struct Stage {
    gpu: GraphicsDevice,
    render: Render3D,
    layers: GpuLayers,
    world: RenderWorld3D,
    blitter: TextureBlitter,
    frame: u32,
    ev: f32,
}

impl Stage {
    async fn new(
        gpu: GraphicsDevice,
        caps: Caps3D,
        onto: horizon_gpu::TextureFormat,
        files: &FetchSource,
        parts: &str,
    ) -> Result<Self, Failure> {
        let mut world = RenderWorld3D {
            epoch: 1,
            environment: environment(parts),
            ..Default::default()
        };
        for (number, name) in MESHES.iter().enumerate() {
            let path = format!("{name}.hmesh");
            files.fetch(&path).await?;
            let mesh = StreamedMesh::new(Box::new(Whole(files.source().read_bytes(&path)?)))?;
            world
                .meshes
                .push((MeshHandle(number as u32), Arc::new(mesh)));
        }
        furnish(&mut world);
        add(&mut world, parts);
        let render = Render3D::new(&gpu, caps, Arc::new(InlineJobs));
        let blitter = TextureBlitter::new(&gpu.device, onto);
        Ok(Self {
            gpu,
            render,
            layers: GpuLayers::default(),
            world,
            blitter,
            frame: 0,
            ev: if has(parts, "evening") { 4.5 } else { 14.0 },
        })
    }
}

impl Shown for Stage {
    fn gpu(&self) -> &GraphicsDevice {
        &self.gpu
    }

    fn draw(&mut self, onto: &horizon_gpu::TextureView, extent: [u32; 2], turn: f32) {
        let camera = camera(turn);
        let previous = self.world.views.first().map_or(camera, |view| view.camera);
        let settings = Settings3D {
            gi: GiMode::Probes,
            auto_exposure: false,
            exposure_ev100: self.ev,
            ..Default::default()
        };
        let cut = self.frame == 0;
        self.world.views = vec![View3D {
            layer: GpuLayer(0),
            extent,
            camera,
            previous,
            cut,
            seconds: Some(1.0 / 60.0),
            settings,
            ..Default::default()
        }];
        let mut encoder = self.gpu.encoder("web3d");
        self.render.prepare(&self.world);
        self.render
            .encode(&mut encoder, &self.world, &mut self.layers);
        if let Some(picture) = self.layers.get(GpuLayer(0)) {
            self.blitter
                .copy(&self.gpu.device, &mut encoder, picture, onto);
        }
        self.gpu.submit(encoder);
        self.world.meshes.clear();
        self.world.epoch += 1;
        self.frame += 1;
    }

    fn report(&self) -> String {
        format!("frame {}, {:?}", self.frame, self.render.stats())
    }

    fn is_settled(&self) -> bool {
        let stats = self.render.stats();
        let busy =
            stats.light_probes_left > 0 || stats.pages_missing > 0 || self.render.is_making();
        self.frame >= if busy { LATEST } else { SETTLED }
    }
}

fn has(parts: &str, part: &str) -> bool {
    parts.split(',').any(|it| it == part)
}

fn environment(parts: &str) -> GpuEnvironment {
    let evening = has(parts, "evening");
    let day = if evening { 2.0e-4 } else { 1.0 };
    let gi = if evening { GiMode::Probes } else { GiMode::Sky };
    let sun = vec3(-0.55, -0.62, -0.56).normalize();
    GpuEnvironment {
        sun_direction: sun.into(),
        sun_cos_radius: 0.265f32.to_radians().cos(),
        sun_color: [90_000.0, 86_000.0, 78_000.0].map(|lux| lux * day),
        sky_intensity: 1.0,
        gi_intensity: 1.0,
        gi_mode: gi as u32,
        flags: SKY_ATMOSPHERE | SUN_SHADOWS,
        tone_map: TONE_AGX,
        fog_color: [1.0; 3],
        fog_density: if has(parts, "fog") { 0.03 } else { 0.0 },
        fog_height: 0.0,
        fog_falloff: 0.25,
        fog_anisotropy: 0.5,
        ..Default::default()
    }
}

fn furnish(world: &mut RenderWorld3D) {
    let matt = |[r, g, b]: [f32; 3], metallic, roughness| GpuMaterial {
        base_color: [r, g, b, 1.0],
        metallic,
        roughness,
        ..Default::default()
    };
    let brass = matt([0.95, 0.78, 0.45], 1.0, 0.22);
    place(
        world,
        0,
        Vec3::ZERO,
        0.0,
        Vec3::ONE,
        matt([0.42, 0.44, 0.40], 0.0, 0.9),
    );
    place(
        world,
        1,
        vec3(-1.7, 0.6, -0.4),
        0.5,
        Vec3::splat(1.2),
        matt([0.62, 0.20, 0.12], 0.0, 0.6),
    );
    place(world, 2, vec3(0.2, 0.8, 0.0), 0.0, Vec3::splat(0.8), brass);
    place(
        world,
        2,
        vec3(1.35, 0.4, 1.1),
        0.0,
        Vec3::splat(0.4),
        matt([0.12, 0.30, 0.62], 0.0, 0.3),
    );
    for i in 0..7 {
        let around = i as f32 * std::f32::consts::TAU / 7.0;
        let at = vec3(around.cos() * 4.2, 1.5, around.sin() * 4.2);
        place(
            world,
            3,
            at,
            0.0,
            vec3(0.45, 3.0, 0.45),
            matt([0.75, 0.72, 0.66], 0.0, 0.75),
        );
    }
}

fn place(
    world: &mut RenderWorld3D,
    mesh: u32,
    position: Vec3,
    turn: f32,
    scale: Vec3,
    material: GpuMaterial,
) {
    let (rows, max_scale) = instance_rows(position, Quat::from_rotation_y(turn), scale);
    let slot = world.materials.len() as u32;
    world.materials.push(material);
    world.instance_materials.push(slot);
    world.instances.push(GpuInstance {
        world: rows,
        prev_world: rows,
        mesh,
        material_base: slot,
        flags: INSTANCE_VISIBLE | instance_flags([&material]),
        entity: slot + 1,
        max_scale,
        ..bytemuck::Zeroable::zeroed()
    });
}

/// What the words in the address ask for.
fn add(world: &mut RenderWorld3D, parts: &str) {
    if has(parts, "glass") {
        let glass = |color: [f32; 3], opacity| GpuMaterial {
            base_color: [color[0], color[1], color[2], 1.0],
            shader_class: CLASS_GLASS,
            opacity,
            roughness: 0.0,
            ..Default::default()
        };
        let pane = vec3(1.6, 1.4, 0.04);
        place(
            world,
            1,
            vec3(-1.2, 0.75, 1.7),
            0.0,
            pane,
            glass([0.75, 0.95, 0.85], 0.15),
        );
        place(
            world,
            2,
            vec3(0.75, 0.35, 2.3),
            0.0,
            Vec3::splat(0.35),
            glass([1.0; 3], 0.05),
        );
    }
    if has(parts, "grass") {
        let size = 33;
        let density = |x: u32, z: u32| {
            let from = Vec2::new(x as f32, z as f32) * 0.5 - 8.0;
            ((from.length() - 2.6) * 0.6).clamp(0.0, 1.0)
        };
        let samples =
            (0..size * size).map(|i| GrassField::sample(0.0, density(i % size, i / size)));
        world.grass.push(GrassField {
            origin: Vec2::splat(-8.0),
            spacing: 0.5,
            size: [size; 2],
            samples: samples.collect(),
            ..Default::default()
        });
    }
    if has(parts, "evening") {
        world.lights.push(GpuLight {
            position: [-0.4, 2.6, 1.4],
            range: 12.0,
            color: [260.0, 170.0, 90.0],
            kind: LIGHT_OMNI,
            source_radius: 0.05,
            flags: LIGHT_CASTS_SHADOWS,
            ..bytemuck::Zeroable::zeroed()
        });
        let half_extent = vec3(6.0, 2.2, 6.0);
        let middle = vec3(0.0, 2.0, 0.0);
        world.light_probes.push(LightProbeVolume {
            entity: 1000,
            position: middle,
            rotation: Quat::IDENTITY,
            half_extent,
            spacing: 2.0,
            blend: 1.0,
            priority: 0,
        });
        world.probes.push(ReflectionProbe {
            entity: 1001,
            position: middle,
            rotation: Quat::IDENTITY,
            half_extent,
            blend: 1.0,
            priority: 0,
            always: false,
        });
    }
}

fn camera(turn: f32) -> Camera {
    let (from, to) = (
        Quat::from_rotation_y(turn) * vec3(1.6, 2.3, 7.4),
        vec3(0.0, 0.8, 0.0),
    );
    let d = to - from;
    let rotation = Quat::from_rotation_y((-d.x).atan2(-d.z))
        * Quat::from_rotation_x(d.y.atan2(d.x.hypot(d.z)));
    Camera {
        position: from,
        rotation,
        projection: Projection3D::Perspective { fov: 45.0 },
        near: 0.05,
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {
    std::panic::set_hook(Box::new(|panic| {
        web_sys::console::error_1(&panic.to_string().into())
    }));
    wasm_bindgen_futures::spawn_local(async {
        if let Err(error) = browser::run().await {
            web_sys::console::error_1(&format!("web3d failed: {error}").into());
        }
    });
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::scene::SceneStage;
    use super::*;
    use horizon::assets3d::CookService;
    use horizon::core::threading::WorkScheduler;
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;

    /// Holds still until the picture has settled, says so in `data-settled`, and then goes round the scene. With
    /// `?check=still` it stops there.
    pub async fn run() -> Result<(), Failure> {
        let window = web_sys::window().ok_or("no window")?;
        let canvas = window
            .document()
            .and_then(|d| d.get_element_by_id("horizon-canvas"))
            .ok_or("no canvas")?;
        let canvas: web_sys::HtmlCanvasElement = canvas.dyn_into().map_err(|_| "not a canvas")?;
        let say = |key: &str, value: String| drop(canvas.set_attribute(key, &value));

        let instance = GraphicsDevice::instance_3d();
        let surface = instance.create_surface(horizon_gpu::SurfaceTarget::Canvas(canvas.clone()))?;
        let (gpu, caps) = GraphicsDevice::request_3d(&instance, Some(&surface)).await?;
        gpu.device.on_uncaptured_error(Arc::new(|error| {
            web_sys::console::error_1(&error.to_string().into())
        }));
        say("data-caps", format!("{caps:?}"));

        let offered = surface.get_capabilities(&gpu.adapter);
        // The picture is in sRGB already.
        let format = offered
            .formats
            .iter()
            .copied()
            .find(|format| *format == format.remove_srgb_suffix())
            .ok_or("no format")?;
        let files = FetchSource::new(canvas.get_attribute("data-assets").unwrap_or_default());
        let parts = canvas.get_attribute("data-scene").unwrap_or_default();
        let mut stage: Box<dyn Shown> = if parts.ends_with(".scene.hor") {
            let game = format!("{}/game", files.base().trim_end_matches('/'));
            let documents = FetchSource::new(&*game);
            let report = documents.fetch_manifest(scene::FILES).await?;
            if let Some((path, why)) = report.failed.first() {
                return Err(format!("{path}: {why}").into());
            }
            let cooked = format!("{game}/{}", scene::COOKED);
            let meshes = CookService::of_page(cooked, WorkScheduler::new(1)).await?;
            let documents = Arc::new(documents.source());
            Box::new(SceneStage::new(gpu, format, documents, &parts, meshes)?)
        } else {
            Box::new(Stage::new(gpu, caps, format, &files, &parts).await?)
        };
        let still = canvas.get_attribute("data-check").as_deref() == Some("still");

        let mut size = [0; 2];
        let mut turn = 0.0;
        let mut settled = false;
        let mut frames = 0;
        loop {
            let ratio = window.device_pixel_ratio();
            let wanted = [canvas.client_width(), canvas.client_height()]
                .map(|side| ((f64::from(side) * ratio) as u32).max(1));
            if wanted != size {
                size = wanted;
                (canvas.width(), canvas.height());
                let config = surface
                    .get_default_config(&stage.gpu().adapter, size[0], size[1])
                    .ok_or("no surface")?;
                surface.configure(
                    &stage.gpu().device,
                    &horizon_gpu::SurfaceConfiguration {
                        format,
                        view_formats: vec![],
                        ..config
                    },
                );
            }
            match surface.get_current_texture() {
                horizon_gpu::CurrentSurfaceTexture::Success(frame)
                | horizon_gpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                    stage.draw(&frame.texture.create_view(&Default::default()), size, turn);
                    stage.gpu().queue.present(frame);
                }
                other => return Err(format!("no picture to draw into: {other:?}").into()),
            }
            frames += 1;
            say("data-frame", frames.to_string());
            if frames % 16 == 0 {
                say("data-now", stage.report());
            }
            if !settled && stage.is_settled() {
                settled = true;
                say("data-settled", stage.report());
                if still {
                    return Ok(());
                }
            }
            if settled {
                turn += 0.003;
            }
            next_frame(&window).await.map_err(|_| "no next frame")?;
        }
    }

    async fn next_frame(window: &web_sys::Window) -> Result<(), JsValue> {
        let mut asked = Ok(0);
        let next =
            js_sys::Promise::new(&mut |done, _| asked = window.request_animation_frame(&done));
        asked?;
        JsFuture::from(next).await.map(drop)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), Failure> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match &args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["meshes", folder] => native::cook(folder.as_ref()),
        ["picture", folder, picture, parts @ ..] if parts.len() < 2 => {
            let parts = parts.first().copied().unwrap_or_default();
            pollster::block_on(native::picture(folder, picture.as_ref(), parts))
        }
        ["make", project] => scene::native::make(project.as_ref()),
        ["pack", project, folder] => scene::native::pack(project.as_ref(), folder.as_ref()),
        #[cfg(feature = "scripting")]
        ["steps", project, name] => {
            let files = Arc::new(horizon::content::DiskSource::with_root(project));
            println!("{}", scene::play::steps(files, name)?);
            Ok(())
        }
        ["scene", project, name, picture] => {
            pollster::block_on(native::scene(project, name, picture.as_ref()))
        }
        _ => Err("web3d make <project>, web3d pack <project> <folder>, web3d scene <project> <scene> <picture.png>, web3d meshes <folder>, or web3d picture <folder of meshes> <picture.png> [glass,fog,grass,evening]".into()),
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::scene::SceneStage;
    use super::*;
    use horizon::graphics::RenderTarget;
    use horizon::render3d::nanite::mesh3d::primitives;
    use std::path::Path;

    pub fn cook(folder: &Path) -> Result<(), Failure> {
        std::fs::create_dir_all(folder)?;
        let jobs = horizon::core::threading::WorkScheduler::new(4);
        for name in MESHES {
            let mesh = match name {
                "ground" => primitives::plane(24.0, 24),
                "box" => primitives::cuboid(Vec3::ONE),
                "ball" => primitives::sphere(1.0, 256),
                _ => primitives::cylinder(0.5, 1.0, 96),
            };
            let cooked = horizon::render3d::nanite::cook(&mesh, &Default::default(), &jobs)?;
            let mut bytes = vec![];
            cooked.write(&mut bytes)?;
            std::fs::write(folder.join(format!("{name}.hmesh")), bytes)?;
        }
        Ok(())
    }

    const SIZE: [u32; 2] = [1280, 720];

    /// With nothing that a browser lacks. `bc` is for textures in blocks, which browsers on a PC have.
    async fn device(bc: bool) -> Result<(GraphicsDevice, Caps3D), Failure> {
        let instance = GraphicsDevice::instance_3d();
        let wanted = Caps3D {
            bc,
            ..Default::default()
        };
        Ok(GraphicsDevice::request_3d_with(&instance, None, wanted).await?)
    }

    pub async fn picture(folder: &str, picture: &Path, parts: &str) -> Result<(), Failure> {
        let (gpu, caps) = device(false).await?;
        let target = gpu.target(SIZE[0], SIZE[1])?;
        let files = FetchSource::new(folder);
        let stage = Stage::new(gpu, caps, target.format(), &files, parts).await?;
        save(stage, &target, picture).await
    }

    pub async fn scene(project: &str, name: &str, picture: &Path) -> Result<(), Failure> {
        let (gpu, _) = device(true).await?;
        let target = gpu.target(SIZE[0], SIZE[1])?;
        let documents = Arc::new(horizon::content::DiskSource::with_root(project));
        let work = horizon::core::threading::WorkScheduler::new(4);
        let meshes = horizon::assets3d::CookService::new(project, work);
        let stage = SceneStage::new(gpu, target.format(), documents, name, meshes)?;
        save(stage, &target, picture).await
    }

    async fn save(
        mut stage: impl Shown,
        target: &RenderTarget,
        picture: &Path,
    ) -> Result<(), Failure> {
        while !stage.is_settled() {
            stage.draw(target.view(), SIZE, 0.0);
            let device = &stage.gpu().device;
            device.poll(horizon_gpu::PollType::wait_indefinitely())?;
        }
        println!("{}", stage.report());
        let pixels = target.read_rgba(stage.gpu()).await?;
        image::save_buffer(picture, &pixels, SIZE[0], SIZE[1], image::ColorType::Rgba8)?;
        Ok(())
    }
}
