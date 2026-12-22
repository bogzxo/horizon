//! The renderer's frame, step by step, the way show3d drives it, so that the buffers behind the counts can be
//! read. Unlike show3d it gives the renderer a mesh only once, as a game does, so that a still scene draws no
//! shadow pages again.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bytemuck::Pod;
use glam::{Affine3A, Mat4, Quat, Vec2, Vec3};
use horizon::assets3d::{CookService, CookState, CookTicket, CookedMesh, MeshSource, TextureSet};
use horizon::core::threading::WorkScheduler;
use horizon::graphics::GraphicsDevice;
use horizon::render3d::frame::{FRAME, FrameContext, Passes};
use horizon::render3d::nanite::CookOptions;
use horizon::render3d::nanite::gpu::*;
use horizon::render3d::nanite::mesh3d::import::ImportedMaterial;
use horizon::render3d::resources::{Capacity, Gpu, MAX_LIGHTS, SceneResources, ViewResources};
use horizon::render3d::view::{ViewInputs, gpu_view};
use horizon::render3d::{
    Camera, GiMode, InlineJobs, MeshHandle, PageJobs, Projection3D, RenderWorld3D, Settings3D, View3D,
};

use crate::Outcome;
use crate::world::World;

pub struct Options {
    pub vulkan: bool,
    pub size: [u32; 2],
    pub probes: bool,
}

/// What one frame of the path gave.
#[derive(Default)]
pub struct Frame {
    pub triangles: u32,
    pub clusters_tested: u32,
    pub clusters_drawn: u32,
    pub clusters_software: u32,
    /// The bits of `C_OVERFLOW`: 1 nodes, 2 clusters, 4 visible clusters.
    pub overflow: u32,
    /// The fullest node list, cluster list and visible list, as shares of their room.
    pub full: [f32; 3],
    pub pages_resident: u32,
    pub pages_missing: u32,
    pub shadow_resident: usize,
    /// Pages with a place in the shadow table that had none in the frame before. A page that is drawn again
    /// in place is not seen, so this is a lower bound of the pages drawn.
    pub shadow_new: usize,
    /// Milliseconds of each step of `FRAME`, if timestamps were asked for and the backend has them.
    pub ms: Option<Vec<f64>>,
}

struct Timing {
    queries: wgpu::QuerySet,
    answer: wgpu::Buffer,
}

pub struct Stage {
    pub backend: String,
    pub device_name: String,
    pub source_triangles: u64,
    pub shape_triangles: u64,
    pub texture_bytes: usize,
    world: RenderWorld3D,
    device: GraphicsDevice,
    gpu: Gpu,
    scene: SceneResources,
    targets: ViewResources,
    passes: Passes,
    jobs: Arc<dyn PageJobs>,
    timing: Option<Timing>,
    settings: Settings3D,
    size: [u32; 2],
    frame: u32,
    /// Frames since the camera jumped.
    age: u32,
    jitter: Vec2,
    table: Vec<u32>,
}

fn finished(service: &CookService, name: &str, ticket: CookTicket) -> Outcome<CookedMesh> {
    loop {
        match service.state(ticket) {
            Some(CookState::Ready(mesh)) => return Ok(mesh),
            Some(CookState::Failed(failure)) => return Err(format!("{name}: {failure}").into()),
            Some(_) => std::thread::sleep(Duration::from_millis(10)),
            None => return Err(format!("{name} got lost").into()),
        }
    }
}

fn material(from: &ImportedMaterial, map: impl Fn(Option<usize>) -> u32) -> GpuMaterial {
    GpuMaterial {
        base_color: from.base_color.into(),
        emissive: (from.emissive * from.emissive_strength).into(),
        alpha_cutoff: from.alpha_cutout,
        metallic: from.metallic,
        roughness: from.roughness,
        normal_scale: from.normal_strength,
        occlusion: from.occlusion,
        clearcoat: from.clearcoat,
        clearcoat_roughness: from.clearcoat_roughness,
        uv_scale: from.uv_scale.into(),
        base_color_map: map(from.base_color_map),
        normal_map: map(from.normal_map),
        orm_map: map(from.orm_map),
        emissive_map: map(from.emissive_map),
        shader_class: match from {
            _ if from.unlit => CLASS_UNLIT,
            _ if from.opacity < 1.0 => CLASS_GLASS,
            _ if from.clearcoat > 0.0 => CLASS_CLEARCOAT,
            _ => CLASS_STANDARD,
        },
        flags: if from.two_sided { MATERIAL_TWO_SIDED } else { 0 },
        opacity: from.opacity,
        ior: from.ior,
        ..GpuMaterial::default()
    }
}

/// The rows of a transform as an instance has them, and its largest scale.
fn rows(place: Affine3A) -> ([[f32; 4]; 3], f32) {
    let m = Mat4::from(place);
    let axes = [place.matrix3.x_axis, place.matrix3.y_axis, place.matrix3.z_axis];
    ([0, 1, 2].map(|row| m.row(row).into()), axes.iter().fold(0.0, |most, axis| axis.length().max(most)))
}

/// The cooked meshes of every source of a world.
fn cook(world: &World) -> Outcome<(Arc<WorkScheduler>, Vec<CookedMesh>)> {
    // Few threads: cooking the trees takes much memory, and others work on the same machine.
    let work = WorkScheduler::new(3);
    let mut services: HashMap<PathBuf, CookService> = HashMap::new();
    // Nobody walks on these copies and the renderer's sky light has no use for distance fields.
    let options = CookOptions { collision_error: 0.1, sdf_resolution: 0, ..CookOptions::default() };
    let mut wanted = vec![];
    for source in &world.sources {
        let service = services
            .entry(source.root.clone())
            .or_insert_with(|| CookService::new(&source.root, work.clone()));
        wanted.push((&source.root, source.file.as_str(), service.request(MeshSource::File(source.file.clone()), options.clone())));
    }
    let meshes = wanted
        .into_iter()
        .map(|(root, name, ticket)| finished(&services[root], name, ticket))
        .collect::<Outcome<Vec<_>>>()?;
    Ok((work, meshes))
}

impl Stage {
    pub fn new(options: &Options, scene_of: &World) -> Outcome<Self> {
        let instance = if options.vulkan {
            let mut description = wgpu::InstanceDescriptor::new_without_display_handle();
            description.backends = wgpu::Backends::VULKAN;
            wgpu::Instance::new(description)
        } else {
            GraphicsDevice::instance_3d()
        };
        let (device, caps) = pollster::block_on(GraphicsDevice::request_3d(&instance, None))?;
        let info = device.adapter.get_info();
        let gpu = Gpu { device: device.device.clone(), queue: device.queue.clone(), caps };

        let (work, meshes) = cook(scene_of)?;
        let mut set = TextureSet::new(work, device.device.limits().max_texture_array_layers).with_bc7(caps.bc);
        let mut world = RenderWorld3D::default();
        for (number, mesh) in meshes.iter().enumerate() {
            for texture in mesh.textures.iter() {
                set.acquire(texture)?;
            }
            world.meshes.push((MeshHandle(number as u32), mesh.mesh.clone()));
        }

        let settings = Settings3D {
            gi: if options.probes { GiMode::Probes } else { GiMode::Sky },
            geometry_heap_bytes: 512 << 20,
            shadow_pool: if scene_of.lamps.is_empty() { [4096, 4096] } else { [8192, 8192] },
            auto_exposure: false,
            white_temperature: scene_of.light.white,
            ..Settings3D::default()
        };
        // Only what a preset says about geometry, for comparing the presets with one another.
        let preset = match std::env::var("HORIZON_PRESET").as_deref() {
            Ok("low") => Settings3D::low(),
            Ok("balanced") => Settings3D::balanced(),
            Ok("high") => Settings3D::high(),
            _ => Settings3D::default(),
        };
        let settings =
            Settings3D { threshold_px: preset.threshold_px, detail_distance: preset.detail_distance, ..settings };
        let mut capacity = Capacity::new(&settings, &caps);
        capacity.instances = capacity.instances.max(scene_of.items.len() as u32);
        let mut scene = SceneResources::new(&gpu, capacity);
        let mut passes = Passes::new(&gpu);
        let mut texture_bytes = 0;
        loop {
            let loading = set.is_loading();
            let mut textures = vec![];
            set.collect(&mut textures);
            texture_bytes += textures.iter().flat_map(|(_, t)| &t.mips).map(Vec::len).sum::<usize>();
            if let Some(error) = passes.material.upload(&gpu, &mut scene, &textures).into_iter().next() {
                return Err(error.into());
            }
            gpu.queue.submit([]);
            gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
            if !loading {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        for texture in meshes.iter().flat_map(|mesh| mesh.textures.iter()) {
            if let Some(failure) = set.failure(texture.id) {
                return Err(failure.to_string().into());
            }
        }

        // One run of materials for each mesh, which all its instances share.
        let mut bases = vec![];
        for mesh in &meshes {
            bases.push(world.instance_materials.len() as u32);
            for slot in mesh.materials.iter() {
                let map = |map: Option<usize>| {
                    let texture = map.and_then(|map| mesh.textures.get(map));
                    texture.map_or(0, |texture| u32::from(set.handle(texture.id)))
                };
                world.instance_materials.push(world.materials.len() as u32);
                world.materials.push(slot.as_ref().map_or_else(GpuMaterial::default, |slot| material(slot, map)));
            }
        }
        if world.materials.len() > capacity.materials as usize {
            return Err(format!("{} materials, room for {}", world.materials.len(), capacity.materials).into());
        }
        let triangles = |mesh: &CookedMesh| mesh.mesh.header().source_triangles;
        let shape_triangles = meshes.iter().map(triangles).sum();
        let source_triangles = scene_of.items.iter().map(|item| triangles(&meshes[item.source])).sum();
        for item in &scene_of.items {
            let (rows, max_scale) = rows(item.place);
            world.instances.push(GpuInstance {
                world: rows,
                prev_world: rows,
                mesh: item.source as u32,
                material_base: bases[item.source],
                flags: INSTANCE_VISIBLE | if item.casts_shadow { 0 } else { INSTANCE_NO_SHADOW },
                max_scale,
                prev_max_scale: max_scale,
                ..bytemuck::Zeroable::zeroed()
            });
        }
        world.lights = scene_of.lamps.clone();
        world.epoch = 1;
        let write = |buffer: &wgpu::Buffer, bytes: &[u8]| gpu.queue.write_buffer(buffer, 0, bytes);
        write(&scene.instances, bytemuck::cast_slice(&world.instances));
        write(&scene.instance_materials, bytemuck::cast_slice(&world.instance_materials));
        write(&scene.materials, bytemuck::cast_slice(&world.materials));

        let timing = gpu.caps.timestamps.then(|| {
            let count = FRAME.len() as u32 + 1;
            let description = wgpu::QuerySetDescriptor { label: None, ty: wgpu::QueryType::Timestamp, count };
            Timing {
                queries: gpu.device.create_query_set(&description),
                answer: gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("timestamps"),
                    size: u64::from(count) * 8,
                    usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                }),
            }
        });
        Ok(Self {
            backend: format!("{:?}", info.backend),
            device_name: info.name.clone(),
            source_triangles,
            shape_triangles,
            texture_bytes,
            targets: ViewResources::new(&gpu, options.size, 1 << 32),
            jobs: Arc::new(InlineJobs),
            timing,
            settings,
            size: options.size,
            frame: 0,
            age: 0,
            jitter: Vec2::ZERO,
            table: vec![],
            world,
            device,
            gpu,
            scene,
            passes,
        })
    }

    fn view(&self, from: Vec3, to: Vec3, fov: f32, ev: f32) -> View3D {
        let d = to - from;
        let rotation =
            Quat::from_rotation_y((-d.x).atan2(-d.z)) * Quat::from_rotation_x(d.y.atan2(d.x.hypot(d.z)));
        let camera = Camera { position: from, rotation, projection: Projection3D::Perspective { fov }, near: 0.05 };
        let settings = Settings3D { exposure_ev100: ev, ..self.settings };
        View3D { extent: self.size, camera, previous: camera, cut: false, settings, ..View3D::default() }
    }

    fn surround(&mut self, scene: &World, from: Vec3) -> f32 {
        let fill = scene.fill(from);
        let light = &scene.light;
        let [height, turn] = light.sun.map(|angle| angle.to_radians().sin_cos());
        self.world.environment = GpuEnvironment {
            sun_direction: [-height.1 * turn.0, -height.0, -height.1 * turn.1],
            sun_cos_radius: 0.265f32.to_radians().cos(),
            sun_color: [light.sun_lux; 3],
            sky_intensity: 1.0,
            ambient: fill.ambient.into(),
            gi_intensity: fill.sky,
            gi_mode: self.settings.gi as u32,
            flags: SKY_ATMOSPHERE | if light.sun_shadows { SUN_SHADOWS } else { 0 },
            tone_map: TONE_AGX,
            ..Default::default()
        };
        fill.ev
    }

    /// Moves the ball to where it is at a time.
    fn roll(&mut self, scene: &World, time: f32) {
        let Some((at, place)) = scene.ball_at(time) else { return };
        let (rows, _) = rows(place);
        let instance = &mut self.world.instances[at];
        let moved = instance.world != rows;
        let still = instance.prev_world == instance.world;
        if !moved && still {
            return;
        }
        instance.prev_world = instance.world;
        instance.world = rows;
        let offset = (at * size_of::<GpuInstance>()) as u64;
        self.gpu.queue.write_buffer(&self.scene.instances, offset, bytemuck::bytes_of(instance));
        self.world.epoch += 1;
        self.world.moved = vec![at as u32..at as u32 + 1];
    }

    /// Sets the camera to a time of the path as a cut: history starts anew and every shadow page is drawn again.
    pub fn jump(&mut self, scene: &World, time: f32) {
        self.targets = ViewResources::new(&self.gpu, self.size, u64::from(self.frame + 2) << 32);
        self.age = 0;
        let (from, to) = scene.eye(time);
        let ev = self.surround(scene, from);
        self.world.views = vec![self.view(from, to, scene.fov, ev)];
        self.roll(scene, time);
        self.roll(scene, time);
        self.world.epoch += 2;
        self.world.moved.clear();
        self.table.clear();
    }

    /// Records and submits one frame, and waits for it.
    fn draw(&mut self, timed: bool) -> Outcome<Option<Vec<f64>>> {
        let gpu = &self.gpu;
        self.passes.stream.prepare(gpu, &mut self.scene, &self.world, &self.jobs);
        // A mesh is given once. Given again it would count as new, and every shadow page would be drawn again.
        self.world.meshes.clear();
        self.frame += 1;
        let world = &self.world;
        let view = &world.views[0];
        let near_camera =
            |l: &GpuLight| GpuLight { position: (Vec3::from(l.position) - view.camera.position).into(), ..*l };
        let lights: Vec<_> = world.lights.iter().take(MAX_LIGHTS as usize).map(near_camera).collect();
        let choice = self.passes.raster.software.choose(&view.settings, self.size);
        let jitter = jitter(self.age, self.size);
        let inputs = ViewInputs {
            frame: self.frame,
            instance_count: world.instances.len() as u32,
            page_capacity: self.scene.capacity.virtual_pages,
            size: self.size,
            jitter,
            previous_jitter: if self.age == 0 { jitter } else { self.jitter },
            hzb_valid: self.age > 0,
            sw_max_px: choice.sw_max_px,
        };
        let write = |buffer: &wgpu::Buffer, bytes: &[u8]| gpu.queue.write_buffer(buffer, 0, bytes);
        if !lights.is_empty() {
            write(&self.scene.lights, bytemuck::cast_slice(&lights));
        }
        write(&self.scene.environment, bytemuck::bytes_of(&world.environment));
        write(&self.targets.uniform, bytemuck::bytes_of(&gpu_view(view, &inputs)));
        let mut encoder = self.device.encoder("plants");
        let timing = self.timing.as_ref().filter(|_| timed);
        // A compute pass with nothing in it writes the time at which the work before it is done. Metal writes
        // nothing for it.
        let mark = |encoder: &mut wgpu::CommandEncoder, at: usize| {
            if let Some(timing) = timing {
                encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: None,
                    timestamp_writes: Some(wgpu::ComputePassTimestampWrites {
                        query_set: &timing.queries,
                        beginning_of_pass_write_index: Some(at as u32),
                        end_of_pass_write_index: None,
                    }),
                });
            }
        };
        mark(&mut encoder, 0);
        for (number, step) in FRAME.iter().enumerate() {
            let mut ctx = FrameContext {
                gpu,
                encoder: &mut encoder,
                scene: &mut self.scene,
                targets: &mut self.targets,
                world,
                view,
                view_index: 0,
                frame: self.frame,
                bvh_levels: self.passes.stream.bvh_levels(),
                hardware: choice.hardware,
                software: choice.software,
            };
            self.passes.step(*step, &mut ctx);
            mark(&mut encoder, number + 1);
        }
        if let Some(timing) = timing {
            encoder.resolve_query_set(&timing.queries, 0..FRAME.len() as u32 + 1, &timing.answer, 0);
        }
        self.device.submit(encoder);
        self.gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
        self.jitter = jitter;
        self.age += 1;
        self.world.moved.clear();
        let Some(timing) = timing else { return Ok(None) };
        let ticks: Vec<u64> = self.buffer(&timing.answer, 0, timing.answer.size())?;
        if ticks.iter().all(|tick| *tick == ticks[0]) {
            return Ok(None);
        }
        let period = f64::from(self.gpu.queue.get_timestamp_period()) / 1e6;
        Ok(Some(ticks.windows(2).map(|pair| pair[1].saturating_sub(pair[0]) as f64 * period).collect()))
    }

    /// Draws frames of a still camera until no page is missing and the history has filled. It ends on a
    /// multiple of 64, so that whatever a pass does by the number of its frame is the same every time.
    pub fn settle(&mut self) -> Outcome<()> {
        let mut quiet = 0;
        for _ in 0..600 {
            self.draw(false)?;
            quiet = if self.passes.stream.stats().pages_missing == 0 { quiet + 1 } else { 0 };
            if self.age >= 32 && quiet > 8 && self.frame % 64 == 0 {
                return Ok(());
            }
        }
        println!("  pages are still missing after 600 frames: {:?}", self.passes.stream.stats());
        Ok(())
    }

    /// The next frame of the path, with what it gave.
    pub fn step(&mut self, scene: &World, time: f32) -> Outcome<Frame> {
        let previous = self.world.views[0].camera;
        let (from, to) = scene.eye(time);
        let ev = self.surround(scene, from);
        let view = self.view(from, to, scene.fov, ev);
        self.world.views = vec![View3D { previous, ..view }];
        self.roll(scene, time);
        let ms = self.draw(true)?;
        let counters: Vec<u32> = self.buffer(&self.scene.counters, 0, u64::from(COUNTER_WORDS) * 4)?;
        let at = |slot: u32| counters[slot as usize];
        let share = |slot: u32, room: u32| at(slot) as f32 / room as f32;
        let nodes = (C_NODES_P1..C_OCCLUDED_INSTANCES).map(|level| share(level, QUEUE_CAP)).fold(0.0, f32::max);
        let clusters = share(C_CLUSTERS, CLUSTER_CAP).max(share(C_CLUSTERS + 1, CLUSTER_CAP));
        let table: Vec<u32> = self.buffer(&self.scene.shadow_table, 0, self.scene.shadow_table.size())?;
        // Behind the pages come the first views of the lights.
        let table = table[..table.len().saturating_sub(MAX_LIGHTS as usize)].to_vec();
        let new = if self.table.is_empty() {
            0
        } else {
            table.iter().zip(&self.table).filter(|(now, before)| **now != 0 && **before == 0).count()
        };
        let frame = Frame {
            triangles: at(C_TRIANGLES),
            clusters_tested: at(C_CLUSTERS) + at(C_CLUSTERS + 1),
            clusters_drawn: at(C_VISIBLE),
            clusters_software: at(C_RASTER + BIN_SOFTWARE),
            overflow: at(C_OVERFLOW),
            full: [nodes, clusters, share(C_VISIBLE, VISIBLE_CAP)],
            pages_resident: self.passes.stream.stats().pages_resident,
            pages_missing: self.passes.stream.stats().pages_missing,
            shadow_resident: table.iter().filter(|slot| **slot != 0).count(),
            shadow_new: new,
            ms,
        };
        self.table = table;
        Ok(frame)
    }

    /// The finished picture of the last frame, as RGBA bytes.
    pub fn picture(&mut self) -> Outcome<Vec<u8>> {
        let texture = &self.targets.layer.texture;
        let (width, height) = (texture.width(), texture.height());
        let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("read back"),
            size: u64::from(row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.encoder("read back");
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.device.submit(encoder);
        let bytes: Vec<u8> = self.buffer(&staging, 0, staging.size())?;
        // The layer has 10 bits a colour.
        let pixels = bytes.chunks_exact(row as usize).flat_map(|r| r[..width as usize * 4].chunks_exact(4));
        Ok(pixels
            .flat_map(|p| {
                let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                let byte = |shift: u32| (((v >> shift & 1023) * 255 + 511) / 1023) as u8;
                [byte(0), byte(10), byte(20), 255]
            })
            .collect())
    }

    /// Lines about memory. What a backend does not tell is said to be not measured.
    pub fn memory(&self) -> Vec<String> {
        const MB: f64 = 1e6;
        let resident = f64::from(self.passes.stream.stats().pages_resident) * PAGE_BYTES as f64;
        let heap = f64::from(self.scene.capacity.heap_pages) * PAGE_BYTES as f64;
        let instances = self.world.instances.len() * size_of::<GpuInstance>();
        let atlas = self.settings.shadow_pool;
        let allocator = self.gpu.device.generate_allocator_report().map_or("not measured".into(), |report| {
            format!(
                "{:.0} MB in use of {:.0} MB taken",
                report.total_allocated_bytes as f64 / MB,
                report.total_reserved_bytes as f64 / MB
            )
        });
        vec![
            format!("GPU memory by the allocator: {allocator}"),
            format!("geometry pages: {:.0} MB of a heap of {:.0} MB", resident / MB, heap / MB),
            format!("textures: {:.0} MB", self.texture_bytes as f64 / MB),
            format!("instances: {:.1} MB", instances as f64 / MB),
            format!("shadow atlas: {}x{} texels", atlas[0], atlas[1]),
        ]
    }

    fn buffer<T: Pod>(&self, buffer: &wgpu::Buffer, from: u64, bytes: u64) -> Outcome<Vec<T>> {
        let bytes = pollster::block_on(self.device.read_buffer(buffer, from, bytes))?;
        Ok(bytemuck::pod_collect_to_vec(&bytes))
    }
}

/// Eight points of the Halton sequence with bases 2 and 3, up to half a pixel each way, in NDC.
fn jitter(frame: u32, [width, height]: [u32; 2]) -> Vec2 {
    let radical = |mut i: u32, base: u32| {
        let (mut value, mut digit) = (0.0, 1.0);
        while i > 0 {
            digit /= base as f32;
            value += digit * (i % base) as f32;
            i /= base;
        }
        value
    };
    let point = frame % 8 + 1;
    (Vec2::new(radical(point, 2), radical(point, 3)) - 0.5) * 2.0 / Vec2::new(width as f32, height as f32)
}
