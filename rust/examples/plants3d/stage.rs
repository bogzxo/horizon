//! A scene drawn as a game draws it: entities in a world, the extractor and the engine's renderer. Nothing of the
//! frame is done here, so what this measures is what a game gets. After each frame it waits for the GPU and reads
//! the counters behind it.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytemuck::Pod;
use glam::{Affine3A, Quat, Vec3};
use horizon::assets3d::{CookService, CookState, CookTicket, MeshSource};
use horizon::components3d::*;
use horizon::core::Color;
use horizon::core::threading::WorkScheduler;
use horizon::graphics::GraphicsDevice;
use horizon::nature::Weather;
use horizon::render3d::frame::FRAME;
use horizon::render3d::grass::BLADES;
use horizon::render3d::nanite::CookOptions;
use horizon::render3d::nanite::gpu::*;
use horizon::render3d::resources::MAX_LIGHTS;
use horizon::render3d::{Camera, GpuLayer, Projection3D, Settings3D};
use horizon::scene::{EntityId, Spatial, Transform3D, World as Entities};
use horizon::scene3d::{Extractor3D, Meshes3D, SceneRenderer3D, ViewRequest3D};

use crate::Outcome;
use crate::world::World;

pub struct Options {
    pub vulkan: bool,
    pub size: [u32; 2],
    pub probes: Option<bool>,
    /// `low`, `balanced`, `high` or `cinematic`, with all it says, or `sharp` for the defaults with room for a large scene and no budget.
    pub preset: String,
    /// Draws the parts of a model near by instead of the whole.
    pub parts: bool,
    /// `Settings3D::sw_max_px`.
    pub software: Option<f32>,
    /// Strength of the wind, 0 for none.
    pub wind: f32,
    /// The plants are cooked so that the wind can bend them.
    pub sways: bool,
}

/// What one frame of the path gave.
#[derive(Default)]
pub struct Frame {
    pub triangles: u32,
    /// Those of them that stand for cubes.
    pub triangles_of_cubes: u32,
    pub clusters_tested: u32,
    pub clusters_drawn: u32,
    pub clusters_software: u32,
    /// The bits of `C_OVERFLOW`: 1 nodes, 2 clusters, 4 visible clusters.
    pub overflow: u32,
    /// The fullest node list, cluster list and visible list, as shares of their room.
    pub full: [f32; 3],
    /// The pixel error it was drawn with, which a budget and full lists raise.
    pub error_px: f32,
    pub over_budget: bool,
    pub pages_resident: u32,
    pub pages_missing: u32,
    pub shadow_resident: usize,
    /// Pages with a place in the shadow table that had none in the frame before. A page that is drawn again
    /// in place is not seen, so this is a lower bound of the pages drawn.
    pub shadow_new: usize,
    /// Milliseconds of the processor for the walk over the world and for recording the frame.
    pub cpu_ms: [f64; 2],
    /// Milliseconds of each step of `FRAME`, if the backend has timestamps. Of a frame shortly before this one.
    pub ms: Option<Vec<f64>>,
    /// What some of the steps consist of, of the same frame as `ms`.
    pub parts: Vec<(&'static str, f32)>,
}

pub struct Stage {
    pub backend: String,
    pub device_name: String,
    pub settings_name: String,
    /// Whether the plants sway, and in what wind.
    pub plants: String,
    pub source_triangles: u64,
    pub shape_triangles: u64,
    device: GraphicsDevice,
    renderer: SceneRenderer3D,
    extractor: Extractor3D,
    entities: Entities,
    meshes: Meshes3D,
    /// Whether plants still have to grow on what is there.
    grows: bool,
    /// Of each item of the scene.
    items: Vec<EntityId>,
    surroundings: EntityId,
    settings: Settings3D,
    /// Before [`finer`](Self::finer).
    threshold_px: f32,
    probes: bool,
    wind: f32,
    /// `Environment3D::foliage_amount`.
    amount: f32,
    size: [u32; 2],
    camera: Camera,
    frames: u32,
    table: Vec<u32>,
}

/// What a plant bends like, by the name of its file.
fn bends(file: &str) -> WindKind3D {
    let has = |names: &[&str]| names.iter().any(|name| file.contains(name));
    match () {
        _ if has(&["grass", "celandine", "dandelion", "fern"]) => WindKind3D::Grass,
        _ if has(&["shrub", "searsia"]) => WindKind3D::Bush,
        _ if has(&["fir_sapling"]) => WindKind3D::Tree,
        _ => WindKind3D::None,
    }
}

fn spawn(entities: &mut Entities, name: &str, transform: Transform3D) -> EntityId {
    let id = entities.spawn(name);
    entities.set_spatial(id, Spatial::D3(transform));
    id
}

/// Turns -Z to a direction.
fn towards(way: Vec3) -> Quat {
    Quat::from_rotation_y((-way.x).atan2(-way.z)) * Quat::from_rotation_x(way.y.atan2(way.x.hypot(way.z)))
}

fn transform(place: Affine3A) -> Transform3D {
    let (scale, rotation, position) = place.to_scale_rotation_translation();
    Transform3D { position, rotation, scale }
}

/// A colour with its brightest channel at 1, and that channel.
fn parted(color: Vec3) -> (Color, f32) {
    let strongest = color.max_element();
    let color = color / strongest.max(1e-6);
    (Color::rgb(color.x, color.y, color.z).srgb(), strongest)
}

/// Triangles of a mesh before it was cooked, once it is.
fn cooked(service: &CookService, name: &str, ticket: CookTicket) -> Outcome<u64> {
    loop {
        match service.state(ticket) {
            Some(CookState::Ready(mesh)) => return Ok(mesh.mesh.header().source_triangles),
            Some(CookState::Failed(failure)) => return Err(format!("{name}: {failure}").into()),
            Some(_) => std::thread::sleep(Duration::from_millis(10)),
            None => return Err(format!("{name} got lost").into()),
        }
    }
}

fn settings(options: &Options) -> Outcome<(String, Settings3D)> {
    let name = options.preset.as_str();
    let settings = match name {
        "low" => Settings3D::low(),
        "balanced" => Settings3D::balanced(),
        "high" => Settings3D::high(),
        "cinematic" => Quality3D::Cinematic.settings().unwrap_or_default(),
        "sharp" => Settings3D { geometry_heap_bytes: 512 << 20, shadow_pool: [8192, 8192], ..Settings3D::default() },
        _ => return Err(format!("there is no preset {name}").into()),
    };
    Ok((format!("the preset {name}"), settings))
}

impl Stage {
    pub fn new(options: &Options, scene: &World) -> Outcome<Self> {
        let instance = if options.vulkan {
            GraphicsDevice::instance_3d_on(horizon_gpu::Backends::VULKAN)
        } else {
            GraphicsDevice::instance_3d()
        };
        let (device, _) = pollster::block_on(GraphicsDevice::request_3d(&instance, None))?;
        let info = device.adapter.get_info();

        let root: &Path = &scene.sources.first().ok_or("the scene has no meshes")?.root;
        if scene.sources.iter().any(|source| source.root != root) {
            return Err("a scene can have only one folder".into());
        }
        // Few threads: cooking the trees takes much memory, and others work on the same machine.
        let mut service = CookService::new(root, WorkScheduler::new(3));
        let mut wanted = vec![];
        for source in &scene.sources {
            // The same request as the engine's own, so nothing is cooked twice.
            let wind = if options.sways { bends(source.file.as_str()) } else { WindKind3D::None };
            let plant = Mesh3D { wind, ..Default::default() }.plant();
            let ticket = service.request(MeshSource::File(source.file.clone()), CookOptions { plant, ..CookOptions::default() });
            wanted.push((source.file.as_str(), ticket));
        }
        let triangles =
            wanted.into_iter().map(|(name, ticket)| cooked(&service, name, ticket)).collect::<Outcome<Vec<u64>>>()?;

        let mut entities = Entities::new();
        let mut items = Vec::with_capacity(scene.items.len());
        for item in &scene.items {
            let asset = scene.sources[item.source].file.clone();
            let id = spawn(&mut entities, "item", transform(item.place));
            let wind = if options.sways { bends(asset.as_str()) } else { WindKind3D::None };
            entities.add(
                id,
                Mesh3D {
                    asset,
                    wind,
                    cast_shadows: if item.casts_shadow { CastShadows3D::On } else { CastShadows3D::Off },
                    ..Default::default()
                },
            );
            items.push(id);
        }
        if let Some(growth) = &scene.growth {
            let ground = Collider3D { shape: ColliderShape3D::Mesh, ..Default::default() };
            entities.add(items[0], ground);
            let id = spawn(&mut entities, "plants", Transform3D::default());
            entities.add(id, growth.field.clone());
            for kind in &growth.kinds {
                let wind = if options.sways { bends(kind.asset.as_str()) } else { WindKind3D::None };
                entities.add(id, PlantKind3D { wind, ..kind.clone() });
            }
        }
        for lamp in &scene.lamps {
            let (color, intensity) = parted(lamp.color.into());
            let (range, source_radius, cast_shadows) = (lamp.range, lamp.source_radius, lamp.shadow != 0);
            let at = Transform3D::at(lamp.position.into());
            if lamp.kind == LIGHT_SPOT {
                let id = spawn(&mut entities, "lamp", Transform3D { rotation: towards(lamp.direction.into()), ..at });
                let [inner_angle, outer_angle] = [lamp.cos_inner, lamp.cos_outer].map(|cos| cos.acos().to_degrees());
                let light =
                    SpotLight3D { color, intensity, range, source_radius, inner_angle, outer_angle, cast_shadows };
                entities.add(id, light);
            } else {
                let id = spawn(&mut entities, "lamp", at);
                entities.add(id, OmniLight3D { color, intensity, range, source_radius, cast_shadows });
            }
        }
        let light = &scene.light;
        let [(up, flat), (aside, ahead)] = light.sun.map(|angle| angle.to_radians().sin_cos());
        let rotation = towards(-Vec3::new(flat * aside, up, flat * ahead));
        let sun = spawn(&mut entities, "sun", Transform3D { rotation, ..Default::default() });
        let shining =
            DirectionalLight3D { illuminance: light.sun_lux, cast_shadows: light.sun_shadows, ..Default::default() };
        entities.add(sun, shining);
        let surroundings = spawn(&mut entities, "surroundings", Transform3D::default());
        entities.add(surroundings, Environment3D::default());
        entities.add(surroundings, Weather::default());
        let probes = options.probes.unwrap_or(!scene.light_probes.is_empty());
        for volume in scene.light_probes.iter().filter(|_| probes) {
            let at = Transform3D { rotation: volume.rotation(), ..Transform3D::at(volume.at) };
            let id = spawn(&mut entities, "light probes", at);
            entities.add(id, volume.component());
        }
        for mirrored in &scene.boxes {
            let at = Transform3D { rotation: mirrored.rotation(), ..Transform3D::at(mirrored.at) };
            let id = spawn(&mut entities, "reflections", at);
            entities.add(id, mirrored.component());
        }

        let mut extractor = Extractor3D::default();
        let meshes = Meshes3D::shared(Arc::new(Mutex::new(service)));
        extractor.set_library(Some(&meshes));
        extractor.share_parts(options.parts);
        let mut renderer = SceneRenderer3D::on(&device);
        renderer.render_mut().time_steps(true);
        let (mut settings_name, mut settings) = settings(options)?;
        if options.software.is_some() {
            settings.sw_max_px = options.software;
            settings_name += &format!(", compute raster up to {} px", options.software.unwrap_or(0.0));
        }
        let bent = options.sways && scene.sources.iter().any(|source| bends(source.file.as_str()) != WindKind3D::None);
        let plants = format!("{}, wind {}", if bent { "plants that sway" } else { "stiff plants" }, options.wind);
        Ok(Self {
            backend: format!("{:?}", info.backend),
            device_name: info.name.clone(),
            settings_name,
            plants,
            source_triangles: scene.items.iter().map(|item| triangles[item.source]).sum(),
            shape_triangles: triangles.iter().sum(),
            device,
            renderer,
            extractor,
            entities,
            meshes,
            grows: scene.growth.is_some(),
            items,
            surroundings,
            threshold_px: settings.threshold_px,
            settings,
            probes,
            wind: options.wind,
            amount: 1.0,
            size: options.size,
            camera: Camera::default(),
            frames: 0,
            table: vec![],
        })
    }

    /// Sets the camera, its light and the ball to a time of the path.
    fn go(&mut self, scene: &World, time: f32) {
        self.extractor.set_time(time.into());
        self.look(scene, scene.eye(time));
        let Some((at, place)) = scene.ball_at(time) else { return };
        if let Some(ball) = self.entities.entity_mut(self.items[at])
            && let Some(there) = ball.transform3d_mut()
        {
            *there = transform(place);
        }
    }

    /// Sets the camera, and the light as it is there.
    fn look(&mut self, scene: &World, (from, to): (Vec3, Vec3)) {
        let projection = Projection3D::Perspective { fov: scene.fov };
        self.camera = Camera { position: from, rotation: towards(to - from), projection, near: 0.05 };
        let mut fill = scene.fill(from);
        if self.probes && !scene.light_probes.is_empty() {
            // They know what walls send back and how much of the sky reaches each place.
            (fill.ambient, fill.sky) = (Vec3::ZERO, 1.0);
        }
        let (ambient, strongest) = parted(fill.ambient);
        if let Some(weather) = self.entities.get_mut::<Weather>(self.surroundings) {
            weather.wind = self.wind;
        }
        if let Some(environment) = self.entities.get_mut::<Environment3D>(self.surroundings) {
            *environment = Environment3D {
                gi: EnvironmentGi3D {
                    mode: if self.probes { Gi3D::Probes } else { Gi3D::Sky },
                    intensity: fill.sky,
                    ambient_color: ambient,
                    // The scene has what comes from each direction, and the component what arrives on a surface.
                    ambient_intensity: strongest * std::f32::consts::PI,
                },
                grading: EnvironmentGrading3D {
                    white_temperature: scene.light.white,
                    tonemap: ToneMap3D::Agx,
                    ..Default::default()
                },
                exposure: EnvironmentExposure3D { mode: Exposure3D::Manual, ev100: fill.ev, ..Default::default() },
                foliage_amount: self.amount,
                ..Default::default()
            };
        }
    }

    /// How many metres in front of the camera the surface of each pixel is, from a cut to a place, and the size of the picture.
    /// Endless for the sky. With an `amount` of 0 there are only the plants that are the same in every quality.
    pub fn depths(&mut self, scene: &World, eye: (Vec3, Vec3), amount: f32) -> Outcome<([u32; 2], Vec<f32>)> {
        self.amount = amount;
        self.look(scene, eye);
        self.extractor.cut();
        self.table.clear();
        self.settle()?;
        self.amount = 1.0;
        let depth = self.renderer.render().targets(0).ok_or("nothing was drawn")?.depth.texture.clone();
        let near = self.camera.near;
        let (size, texels) = self.texels(&depth, horizon_gpu::TextureAspect::DepthOnly)?;
        Ok((size, texels.into_iter().map(|texel| near / f32::from_bits(texel)).collect()))
    }

    /// So many frames from where the camera stands, one every 60th of a second, so that the wind goes on. The first ones after a cut
    /// have more to do and don't count.
    pub fn linger(&mut self, frames: u32) -> Outcome<Vec<Frame>> {
        const BEFORE: u32 = 30;
        let mut found = vec![];
        for number in 0..BEFORE + frames {
            self.extractor.set_time(f64::from(number) / 60.0);
            let cpu_ms = self.draw()?;
            if number >= BEFORE {
                found.push(self.counted(cpu_ms)?);
            }
        }
        self.extractor.set_time(0.0);
        Ok(found)
    }

    /// How many plants with a model stand around the camera, and how many blades of grass and low leaves are in the picture at most.
    pub fn plants(&self) -> Outcome<(usize, u32)> {
        let mut blades = 0;
        for draws in self.renderer.render().grass_draws(0) {
            let draws: Vec<u32> = self.buffer(draws, 0, draws.size())?;
            blades += draws.chunks(5).map(|draw| draw[1] * BLADES).sum::<u32>();
        }
        Ok((self.extractor.plants_around(), blades))
    }

    /// Where the surface of a pixel is that is so far in front of the camera.
    pub fn place(&self, [width, height]: [u32; 2], pixel: usize, depth: f32) -> Vec3 {
        let Projection3D::Perspective { fov } = self.camera.projection else { panic!("only perspective") };
        let (x, y) = (pixel as u32 % width, pixel as u32 / width);
        let across = (fov.to_radians() * 0.5).tan() * 2.0 / height as f32;
        let right = (x as f32 + 0.5 - 0.5 * width as f32) * across;
        let up = (0.5 * height as f32 - y as f32 - 0.5) * across;
        self.camera.position + self.camera.rotation * (Vec3::new(right, up, -1.0) * depth)
    }

    /// Sets the camera to a time of the path as a cut.
    pub fn jump(&mut self, scene: &World, time: f32) {
        self.go(scene, time);
        self.extractor.cut();
        self.table.clear();
    }

    /// Makes the allowed error so many times smaller than the settings say.
    pub fn finer(&mut self, times: f32) {
        self.settings.threshold_px = self.threshold_px / times;
    }

    /// Draws one frame and waits for it. Milliseconds of the processor for the walk and the recording.
    fn draw(&mut self) -> Outcome<[f64; 2]> {
        let start = Instant::now();
        let view = ViewRequest3D {
            extent: self.size,
            camera: Some(self.camera),
            settings: self.settings.clone(),
            ..Default::default()
        };
        let frame = self.extractor.extract(&self.entities, 1.0, &[view]);
        let walked = start.elapsed();
        let mut encoder = self.device.encoder("plants");
        self.renderer.draw(&mut encoder, &frame);
        let recorded = start.elapsed();
        self.device.submit(encoder);
        self.device.device.poll(horizon_gpu::PollType::wait_indefinitely())?;
        self.frames += 1;
        self.grow();
        Ok([walked, recorded - walked].map(|time| time.as_secs_f64() * 1e3))
    }

    /// Lets the plants grow by a frame, as a game does after each.
    fn grow(&mut self) {
        if !self.grows && self.extractor.grass().is_empty() {
            return;
        }
        let ground = !self.grows || self.meshes.prepare_collisions(&self.entities, false) == 0;
        if self.grows && ground {
            self.meshes.provide_collisions(&mut self.entities);
            Plants3D::find_ground(&mut self.entities);
        }
        let anew = Plants3D::grow(&mut self.entities, self.extractor.grass());
        let grown = self.entities.resources.get::<Plants3D>();
        self.grows = !ground || anew || self.extractor.grass().is_empty() || grown.is_none_or(Plants3D::is_growing);
    }

    /// Draws frames of a still camera until everything is loaded, the history has filled and the budget has found its
    /// error. It ends on a multiple of 64, so that whatever a pass does by the number of its frame is the same every
    /// time.
    pub fn settle(&mut self) -> Outcome<()> {
        // A large scene loads for longer than it takes to settle, so frames count from when it is there.
        let (mut quiet, mut error, mut loaded) = (0, 0.0, 0);
        loop {
            self.draw()?;
            let loading = self.extractor.is_loading() || self.grows;
            let stats = self.renderer.render().stats();
            // The budget follows the triangles for good, by less and less.
            let steady = (stats.error_px / error - 1.0f32).abs() < 0.01;
            error = stats.error_px;
            // In a forest that sways there are always shadows left to draw, and those that matter most come first.
            let shaded = !stats.shadows_waiting || loaded >= 400;
            let complete = stats.pages_missing == 0 && stats.light_probes_left == 0 && shaded;
            let done = !loading && complete && steady;
            quiet = if done { quiet + 1 } else { 0 };
            if quiet >= 48 && self.frames.is_multiple_of(64) {
                break;
            }
            if loading {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            loaded += 1;
            if loaded >= 2000 {
                let waits = [stats.pages_missing > 0, stats.light_probes_left > 0, stats.shadows_waiting, !steady];
                println!("  not settled after {loaded} frames, pages, probes, shadows, error {waits:?}: {stats:?}");
                break;
            }
        }
        Ok(())
    }

    /// The next frame at a place of the path, while the time of the wind is another one.
    pub fn pass(&mut self, scene: &World, place: f32, time: f32) -> Outcome<()> {
        self.go(scene, place);
        self.extractor.set_time(time.into());
        self.draw()?;
        Ok(())
    }

    /// The next frame of the path, with what it gave.
    pub fn step(&mut self, scene: &World, time: f32) -> Outcome<Frame> {
        self.go(scene, time);
        let cpu_ms = self.draw()?;
        self.counted(cpu_ms)
    }

    /// What the last frame gave.
    pub fn counted(&mut self, cpu_ms: [f64; 2]) -> Outcome<Frame> {
        let (counters, table) = {
            let scene = self.renderer.render().scene().ok_or("nothing was drawn")?;
            let counters: Vec<u32> = self.buffer(&scene.counters, 0, u64::from(COUNTER_WORDS) * 4)?;
            // Behind the pages come the first views of the lights.
            let pages = (scene.shadow_table.size() / 4).saturating_sub(u64::from(MAX_LIGHTS));
            let table: Vec<u32> = self.buffer(&scene.shadow_table, 0, pages * 4)?;
            (counters, table)
        };
        let at = |slot: u32| counters[slot as usize];
        let share = |slot: u32, room: u32| at(slot) as f32 / room as f32;
        let nodes = (C_NODES_P1..C_OCCLUDED_INSTANCES).map(|level| share(level, QUEUE_CAP)).fold(0.0, f32::max);
        let clusters = share(C_CLUSTERS, CLUSTER_CAP).max(share(C_CLUSTERS + 1, CLUSTER_CAP));
        let new = table.iter().zip(&self.table).filter(|(now, before)| **now != 0 && **before == 0).count();
        let stats = self.renderer.render().stats();
        let ms: Vec<f64> = stats.gpu_ms.iter().map(|(_, ms)| f64::from(*ms)).collect();
        let frame = Frame {
            triangles: at(C_TRIANGLES),
            triangles_of_cubes: at(C_CUBES),
            clusters_tested: at(C_CLUSTERS) + at(C_CLUSTERS + 1),
            clusters_drawn: at(C_VISIBLE),
            clusters_software: at(C_RASTER + BIN_SOFTWARE),
            overflow: at(C_OVERFLOW),
            full: [nodes, clusters, share(C_VISIBLE, VISIBLE_CAP)],
            error_px: stats.error_px,
            over_budget: stats.over_budget,
            pages_resident: stats.pages_resident,
            pages_missing: stats.pages_missing,
            shadow_resident: table.iter().filter(|slot| **slot != 0).count(),
            shadow_new: new,
            cpu_ms,
            ms: (ms.len() == FRAME.len()).then_some(ms),
            parts: stats.gpu_parts.clone(),
        };
        self.table = table;
        Ok(frame)
    }

    /// The finished picture of the last frame, as RGBA bytes, and its size, which a preset can make smaller.
    pub fn picture(&mut self) -> Outcome<([u32; 2], Vec<u8>)> {
        let layer = self.renderer.layers().get(GpuLayer::default()).ok_or("nothing was drawn")?.texture().clone();
        let (size, texels) = self.texels(&layer, horizon_gpu::TextureAspect::All)?;
        // The layer has 10 bits a colour.
        let rgba = |word: u32| {
            let byte = |shift: u32| (((word >> shift & 1023) * 255 + 511) / 1023) as u8;
            [byte(0), byte(10), byte(20), 255]
        };
        Ok((size, texels.into_iter().flat_map(rgba).collect()))
    }

    /// Reads a texture of 4 bytes a pixel back.
    fn texels(&self, layer: &horizon_gpu::Texture, aspect: horizon_gpu::TextureAspect) -> Outcome<([u32; 2], Vec<u32>)> {
        let (width, height) = (layer.width(), layer.height());
        let row = (width * 4).next_multiple_of(horizon_gpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = self.device.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("read back"),
            size: u64::from(row) * u64::from(height),
            usage: horizon_gpu::BufferUsages::COPY_SRC | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.encoder("read back");
        let layout = horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None };
        let to = horizon_gpu::TexelCopyBufferInfo { buffer: &staging, layout };
        let from = horizon_gpu::TexelCopyTextureInfo { aspect, ..layer.as_image_copy() };
        encoder.copy_texture_to_buffer(from, to, horizon_gpu::Extent3d { width, height, depth_or_array_layers: 1 });
        self.device.submit(encoder);
        let words: Vec<u32> = self.buffer(&staging, 0, staging.size())?;
        let rows = words.chunks_exact(row as usize / 4).flat_map(|row| &row[..width as usize]);
        Ok(([width, height], rows.copied().collect()))
    }

    /// Lines about memory. What a backend does not tell is said to be not measured.
    pub fn memory(&self) -> Vec<String> {
        const MB: f64 = 1e6;
        let resident = f64::from(self.renderer.render().stats().pages_resident) * PAGE_BYTES as f64;
        let heap = self.renderer.render().scene().map_or(0, |scene| scene.capacity.heap_pages);
        let heap = f64::from(heap) * PAGE_BYTES as f64;
        let instances = self.items.len() * size_of::<GpuInstance>();
        let atlas = self.settings.shadow_pool;
        let allocator = self.device.device.generate_allocator_report().map_or("not measured".into(), |report| {
            format!(
                "{:.0} MB in use of {:.0} MB taken",
                report.total_allocated_bytes as f64 / MB,
                report.total_reserved_bytes as f64 / MB
            )
        });
        vec![
            format!("GPU memory by the allocator: {allocator}"),
            format!("geometry pages: {:.0} MB of a heap of {:.0} MB", resident / MB, heap / MB),
            format!("instances: {:.1} MB", instances as f64 / MB),
            format!("shadow atlas: {}x{} texels", atlas[0], atlas[1]),
        ]
    }

    fn buffer<T: Pod>(&self, buffer: &horizon_gpu::Buffer, from: u64, bytes: u64) -> Outcome<Vec<T>> {
        let bytes = pollster::block_on(self.device.read_buffer(buffer, from, bytes))?;
        Ok(bytemuck::pod_collect_to_vec(&bytes))
    }
}
