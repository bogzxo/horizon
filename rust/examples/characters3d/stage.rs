use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use glam::{Quat, Vec3};
use horizon::assets3d::{AssetPath, CookService, CookState, MeshSource};
use horizon::components3d::*;
use horizon::core::threading::WorkScheduler;
use horizon::graphics::GraphicsDevice;
use horizon::render3d::nanite::CookOptions;
use horizon::render3d::nanite::gpu::{NONE, PAGE_BYTES};
use horizon::render3d::nanite::mesh3d::rig::Influence;
use horizon::render3d::nanite::payload::ClusterReader;
use horizon::render3d::{Camera, GpuLayer, Projection3D, Settings3D};
use horizon::scene::{EntityId, Spatial, Transform3D, World};
use horizon::scene3d::{Extractor3D, Meshes3D, SceneRenderer3D, ViewRequest3D};

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

const TICK: f32 = 1.0 / 60.0;

struct Options {
    scale: f32,
    height: f32,
    speeds: [f32; 2],
    size: [u32; 2],
    seconds: f32,
    vulkan: bool,
    /// The model looks along -z.
    turned: bool,
}

struct Stage {
    device: GraphicsDevice,
    renderer: SceneRenderer3D,
    extractor: Extractor3D,
    world: World,
    actor: EntityId,
    camera: Camera,
    size: [u32; 2],
}

fn spawn(world: &mut World, name: &str, transform: Transform3D) -> EntityId {
    let id = world.spawn(name);
    world.set_spatial(id, Spatial::D3(transform));
    id
}

fn towards(way: Vec3) -> Quat {
    Quat::from_rotation_y((-way.x).atan2(-way.z)) * Quat::from_rotation_x(way.y.atan2(way.x.hypot(way.z)))
}

impl Options {
    fn actor(&self, at: Vec3) -> Transform3D {
        let rotation = Quat::from_rotation_y(if self.turned { std::f32::consts::PI } else { 0.0 });
        Transform3D { scale: Vec3::splat(self.scale), rotation, ..Transform3D::at(at) }
    }
}

pub fn run() -> Outcome<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [project, model, pictures, what, rest @ ..] = &args[..] else {
        return Err("characters3d <project folder> <model> <folder for the pictures> <what> [name=value]".into());
    };
    let mut options = Options {
        scale: 1.0,
        height: 1.8,
        speeds: [2.0, 5.0],
        size: [1280, 720],
        seconds: 8.0,
        vulkan: false,
        turned: false,
    };
    for arg in rest {
        let two =
            |text: &str, by: char| text.split_once(by).map(|(a, b)| (a.to_owned(), b.to_owned())).ok_or("two values");
        match arg.split_once('=') {
            None if arg == "vulkan" => options.vulkan = true,
            None if arg == "turned" => options.turned = true,
            Some(("scale", scale)) => options.scale = scale.parse()?,
            Some(("height", height)) => options.height = height.parse()?,
            Some(("seconds", seconds)) => options.seconds = seconds.parse()?,
            Some(("speeds", speeds)) => {
                let (walk, run) = two(speeds, ',')?;
                options.speeds = [walk.parse()?, run.parse()?];
            }
            Some(("size", size)) => {
                let (width, height) = two(size, 'x')?;
                options.size = [width.parse()?, height.parse()?];
            }
            _ => return Err(format!("what is {arg}?").into()),
        }
    }
    let pictures = Path::new(pictures);
    std::fs::create_dir_all(pictures)?;
    let model = AssetPath::new(model);
    if let Some(moment) = what.strip_prefix("points=") {
        let (clip, time) = moment.split_once(',').ok_or("points=<clip>,<seconds>")?;
        return points(Path::new(project), &model, clip, time.parse()?, &pictures.join(format!("{clip}_{time}.txt")));
    }
    let mut stage = Stage::new(project, &model, &options)?;
    if let Some(clips) = what.strip_prefix("film=") {
        let (walk, run) = clips.split_once(',').ok_or("film=<clip>,<clip>")?;
        return stage.film(pictures, [walk, run], &options);
    }
    if let Some(clips) = what.strip_prefix("clips=") {
        return stage.clips(pictures, clips, &options);
    }
    let fade = what.strip_prefix("fade=").and_then(|clips| clips.split_once(','));
    let (from, to) = fade.ok_or_else(|| format!("what is {what}?"))?;
    stage.fade(pictures, from, to, &options)
}

/// Where the card would put every vertex of the finest level, from what is cooked.
fn points(project: &Path, model: &AssetPath, clip: &str, time: f32, file: &Path) -> Outcome<()> {
    let mut service = CookService::new(project, WorkScheduler::new(4));
    let ticket = service.request(MeshSource::File(model.clone()), CookOptions::default());
    let mesh = loop {
        match service.update(ticket) {
            Some(CookState::Ready(mesh)) => break mesh.mesh,
            Some(CookState::Failed(why)) => return Err(why.to_string().into()),
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    let rig = mesh.rig().ok_or("it has no bones")?;
    let (mut pose, mut other) = (vec![], vec![]);
    let mut animator = Animator3D::default();
    (animator.clip, animator.looping) = (clip.into(), false);
    animator.set_time(time);
    animator.pose(rig, 1.0, &mut pose, &mut other);
    let bones = rig.bones_of(&rig.joints_of(&pose));
    let (low, high) = rig.bounds_of(&bones);
    println!("{} joints, {} bones, {} clips, box {low} to {high}", rig.joints.len(), bones.len(), rig.clips.len());
    let mut out = std::io::BufWriter::new(std::fs::File::create(file)?);
    let mut words = vec![0u32; PAGE_BYTES / 4];
    let (mut count, mut outside) = (0, 0);
    for cluster in mesh.clusters().iter().filter(|cluster| cluster.child_page == NONE) {
        mesh.read_page(cluster.page, bytemuck::cast_slice_mut(&mut words))?;
        let reader = ClusterReader::new(&words[cluster.data_offset as usize..], cluster).ok_or("a broken cluster")?;
        for vertex in 0..reader.vertex_count() {
            let Influence { bones: names, weights } = reader.influence(vertex).ok_or("a vertex without bones")?;
            let rest = reader.position(vertex);
            let at: Vec3 = (0..4)
                .map(|i| bones[usize::from(names[i])].transform_point3(rest) * (f32::from(weights[i]) / 255.0))
                .sum();
            outside += u32::from(at.cmplt(low - 1e-3).any() || at.cmpgt(high + 1e-3).any());
            count += 1;
            writeln!(out, "{} {} {}", at.x, at.y, at.z)?;
        }
    }
    println!("{count} vertices, {outside} outside of the box");
    Ok(())
}

impl Stage {
    fn new(project: &str, model: &AssetPath, options: &Options) -> Outcome<Self> {
        let mut instance = wgpu::InstanceDescriptor::new_without_display_handle();
        instance.backends = if options.vulkan { wgpu::Backends::VULKAN } else { wgpu::Backends::DX12 };
        let instance = if options.vulkan { wgpu::Instance::new(instance) } else { GraphicsDevice::instance_3d() };
        let (device, caps) = pollster::block_on(GraphicsDevice::request_3d(&instance, None))?;
        let info = device.adapter.get_info();
        println!("{} on {:?}, {caps:?}", info.name, info.backend);

        let mut world = World::new();
        let turned = |way: Vec3| Transform3D { rotation: towards(way.normalize()), ..Default::default() };
        let sun = spawn(&mut world, "sun", turned(Vec3::new(-0.55, -1.0, -0.35)));
        world.add(sun, DirectionalLight3D::default());
        let sky = spawn(&mut world, "sky", Transform3D::default());
        world.add(sky, WorldEnvironment3D::default());
        let block = |world: &mut World, at: Vec3, size: Vec3, material: &str| {
            let id = spawn(world, "block", Transform3D::at(at));
            world.add(id, PrototypeBlock3D { size, material: material.into(), ..Default::default() });
        };
        block(&mut world, Vec3::new(0.0, -0.25, 10.0), Vec3::new(40.0, 0.5, 80.0), "slate");
        for (number, material) in (0..14).zip(["orange", "putty", "blue"].into_iter().cycle()) {
            let height = 0.5 + 0.35 * (number % 3) as f32;
            let side = if number % 2 == 0 { -3.4 } else { 3.6 };
            block(
                &mut world,
                Vec3::new(side, height * 0.5, number as f32 * 2.6 - 6.0),
                Vec3::new(0.8, height, 0.8),
                material,
            );
        }
        let actor = spawn(&mut world, "actor", options.actor(Vec3::ZERO));
        world.add(actor, NaniteMesh3D { asset: model.clone(), ..Default::default() });
        world.add(actor, Animator3D::default());

        let service = CookService::new(PathBuf::from(project), WorkScheduler::new(4));
        let mut extractor = Extractor3D::default();
        extractor.set_library(Some(&Meshes3D::shared(Arc::new(Mutex::new(service)))));
        let renderer = SceneRenderer3D::on(&device);
        let camera = Camera::default();
        let mut stage = Self { device, renderer, extractor, world, actor, camera, size: options.size };
        stage.look(Vec3::ZERO, options.height);
        Ok(stage)
    }

    /// From the front, at an angle.
    fn look(&mut self, actor: Vec3, height: f32) {
        let to = actor + Vec3::Y * height * 0.5;
        let from = to + Vec3::new(0.62, 0.3, 1.0).normalize() * height * 2.3;
        let projection = Projection3D::Perspective { fov: 45.0 };
        self.camera = Camera { position: from, rotation: towards(to - from), projection, near: 0.05 };
    }

    fn animator(&mut self) -> &mut Animator3D {
        self.world.get_mut::<Animator3D>(self.actor).expect("the actor has one")
    }

    fn frame(&mut self) -> Outcome<()> {
        let settings = Settings3D { shadow_pool: [8192, 8192], ..Default::default() };
        let view = ViewRequest3D { extent: self.size, camera: Some(self.camera), settings, ..Default::default() };
        let frame = self.extractor.extract(&self.world, 1.0, &[view]);
        let mut encoder = self.device.encoder("picture");
        self.renderer.draw(&mut encoder, &frame);
        self.device.submit(encoder);
        self.device.device.poll(wgpu::PollType::wait_indefinitely())?;
        Ok(())
    }

    /// Draws the same moment until everything is loaded and the picture is smooth.
    fn settle(&mut self, frames: u32) -> Outcome<()> {
        let (start, mut quiet) = (Instant::now(), 0);
        while quiet < frames {
            self.frame()?;
            let stats = self.renderer.render().stats();
            let busy = self.extractor.is_loading() || stats.pages_missing > 0 || !self.extractor.was_drawn();
            quiet = if busy { 0 } else { quiet + 1 };
            if start.elapsed() > Duration::from_secs(60) {
                return Err(format!("still loading after a minute, {} pages missing", stats.pages_missing).into());
            }
            if self.extractor.is_loading() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let stats = self.renderer.render().stats();
        println!("{} triangles, {} pages, overflow {}", stats.triangles, stats.pages_resident, stats.overflow);
        Ok(())
    }

    fn film(&mut self, pictures: &Path, clips: [&str; 2], options: &Options) -> Outcome<()> {
        self.animator().play(clips[0], 0.0);
        self.world.fixed_update(TICK);
        self.settle(60)?;
        let fades_at = options.seconds * 0.55;
        let fade = 0.5;
        let mut at = Vec3::ZERO;
        let frames = (options.seconds * 30.0) as u32;
        for frame in 0..frames {
            if frame == (fades_at * 30.0) as u32 {
                self.animator().play(clips[1], fade);
            }
            for tick in 0..2 {
                let running = (frame as f32 / 30.0 + tick as f32 * TICK - fades_at) / fade;
                let running = running.clamp(0.0, 1.0);
                let [walk, run] = options.speeds;
                at.z += (walk + (run - walk) * running * running * (3.0 - 2.0 * running)) * TICK;
                self.world.fixed_update(TICK);
                self.world.set_spatial(self.actor, Spatial::D3(options.actor(at)));
            }
            self.look(at, options.height);
            self.frame()?;
            self.save(&pictures.join(format!("film_{frame:04}.png")))?;
        }
        println!("{frames} frames, {} m", at.z);
        Ok(())
    }

    fn clips(&mut self, pictures: &Path, clips: &str, options: &Options) -> Outcome<()> {
        self.look(Vec3::ZERO, options.height);
        for clip in clips.split(',') {
            for moment in 0..6 {
                self.animator().play(clip, 0.0);
                self.animator().set_time(moment as f32 * 0.17);
                self.settle(24)?;
                self.save(&pictures.join(format!("{clip}_{moment}.png")))?;
            }
        }
        Ok(())
    }

    fn fade(&mut self, pictures: &Path, from: &str, to: &str, options: &Options) -> Outcome<()> {
        self.look(Vec3::ZERO, options.height);
        self.animator().play(from, 0.0);
        self.settle(24)?;
        self.animator().play(to, 0.5);
        for moment in 0..8 {
            (0..5).for_each(|_| self.world.fixed_update(TICK));
            self.frame()?;
            self.save(&pictures.join(format!("fade_{moment}.png")))?;
        }
        Ok(())
    }

    fn save(&mut self, path: &Path) -> Outcome<()> {
        let layer = self.renderer.layers().get(GpuLayer::default()).ok_or("nothing was drawn")?.texture().clone();
        let [width, height] = self.size;
        let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = self.device.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("picture"),
            size: u64::from(row * height),
            usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.encoder("read back");
        let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None };
        encoder.copy_texture_to_buffer(
            layer.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &staging, layout },
            layer.size(),
        );
        self.device.submit(encoder);
        let bytes = pollster::block_on(self.device.read_buffer(&staging, 0, staging.size()))?;
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for line in bytes.chunks_exact(row as usize) {
            for texel in line[..width as usize * 4].as_chunks::<4>().0 {
                let word = u32::from_le_bytes(*texel);
                rgb.extend([0, 10, 20].map(|bit| ((word >> bit & 1023) / 4) as u8));
            }
        }
        image::save_buffer(path, &rgb, width, height, image::ExtendedColorType::Rgb8)?;
        Ok(())
    }
}
