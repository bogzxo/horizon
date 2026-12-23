//! The renderer's frame, step by step, so that each can be timed and its results read back.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytemuck::Pod;
use glam::{Affine3A, Mat4, Vec2, Vec3};
use horizon::assets3d::{AssetPath, CookService, CookState, CookTicket, CookedMesh, MeshSource, TextureSet};
use horizon::core::threading::WorkScheduler;
use horizon::graphics::GraphicsDevice;
use horizon::render3d::frame::{FRAME, FrameContext, Passes, Step};
use horizon::render3d::glass::instance_flags;
use horizon::render3d::grass::GrassField;
use horizon::render3d::nanite::CookOptions;
use horizon::render3d::nanite::gpu::*;
use horizon::render3d::nanite::mesh3d::import::ImportedMaterial;
use horizon::render3d::resources::{Capacity, Gpu, SceneResources, ViewResources};
use horizon::render3d::view::{ViewInputs, gpu_view, jitter};
use horizon::render3d::{InlineJobs, MeshHandle, PageJobs, RenderWorld3D, SoftwareRaster, View3D};

use crate::Outcome;
use crate::scene::{Light, Model, Place, Show};
use crate::still::Parts;
use crate::walk::{Fill, Room};

pub struct Stage {
    pub name: &'static str,
    pub world: RenderWorld3D,
    device: GraphicsDevice,
    gpu: Gpu,
    scene: SceneResources,
    targets: ViewResources,
    passes: Passes,
    jobs: Arc<dyn PageJobs>,
    /// At full strength, each with whether it may cast shadows and the light it belongs to.
    lamps: Vec<(GpuLight, bool, Option<String>)>,
    room: Option<Room>,
    /// For each instance, the light it belongs to.
    only_in: Vec<Option<String>>,
    frame: u32,
    /// Frames since the camera moved.
    still: u32,
    jitter: Vec2,
    previous_jitter: Vec2,
    /// Draws as the renderer does for a window, instead of the way that is easiest to compare.
    window: Option<Parts>,
    /// The frame that the noise is made from, while it stands still.
    noise: Option<u32>,
    /// Triangles of each mesh before it was cooked.
    triangles: Vec<u64>,
    /// Of each mesh, as the show and its file call it.
    names: Vec<String>,
    /// What the rasters of the last frame had to draw.
    kept_list: wgpu::Buffer,
    texture_bytes: usize,
}

/// The raster that draws a cluster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bin {
    Opaque,
    Masked,
    Software,
}

pub struct Clusters {
    pub picture: Vec<[u8; 4]>,
    pub drawn: Drawn,
}

/// What the last frame drew.
#[derive(Clone, Copy, Debug, Default)]
pub struct Drawn {
    pub clusters: u32,
    pub triangles: u32,
    pub pages: u32,
    pub missing: u32,
    /// 1 for nodes, 2 for clusters and 4 for visible clusters that had no room in their list.
    pub overflow: u32,
}

fn finished(service: &CookService, file: &AssetPath, ticket: CookTicket) -> Outcome<CookedMesh> {
    loop {
        match service.state(ticket) {
            Some(CookState::Ready(mesh)) => return Ok(mesh),
            Some(CookState::Failed(failure)) => return Err(format!("{}: {failure}", file.as_str()).into()),
            Some(_) => std::thread::sleep(Duration::from_millis(10)),
            None => return Err(format!("{} got lost", file.as_str()).into()),
        }
    }
}

/// What slot 2A's extraction makes of a model's material.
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

/// One mesh of a model, or all of it, and where that lies inside the model.
pub struct Part {
    pub cooked: CookedMesh,
    name: String,
    places: Vec<Affine3A>,
    /// Its place in the list of the show's models.
    model: usize,
}

/// The models of a project, ready to draw.
pub struct Kitchen {
    work: Arc<WorkScheduler>,
    pub parts: Vec<Part>,
}

impl Kitchen {
    pub fn new(project: &Path, show: &Show) -> Outcome<Self> {
        let work = WorkScheduler::new(6);
        let mut service = CookService::new(project, work.clone());
        // The same as in the viewer, so that both find what the other has cooked.
        let options = CookOptions::default();
        let mut wanted = vec![];
        for (model, Model { file, parts, .. }) in show.models.iter().enumerate() {
            let file = AssetPath::new(file);
            if !*parts {
                let ticket = service.request(MeshSource::File(file.clone()), options.clone());
                wanted.push((model, file, ticket, vec![Affine3A::IDENTITY]));
                continue;
            }
            let outline = service.outline(&file)?;
            let mut places: Vec<Vec<Affine3A>> = vec![vec![]; outline.parts.len()];
            let mut whole: Vec<Affine3A> = vec![];
            for node in &outline.nodes {
                let place = node.parent.map_or(Affine3A::IDENTITY, |parent| whole[parent]) * node.transform;
                whole.push(place);
                if let Some(mesh) = node.mesh {
                    places[mesh].push(place);
                }
            }
            for (name, places) in outline.parts.iter().zip(places).filter(|(_, places)| !places.is_empty()) {
                let file = file.with_part(name);
                let ticket = service.request(MeshSource::File(file.clone()), options.clone());
                wanted.push((model, file, ticket, places));
            }
        }
        let mut parts = vec![];
        for (model, file, ticket, places) in wanted {
            let cooked = finished(&service, &file, ticket)?;
            cooked.warnings.iter().for_each(|warning| println!("{}: {warning}", file.as_str()));
            parts.push(Part { cooked, name: file.as_str().to_string(), places, model });
        }
        println!("{:?}", service.stats());
        Ok(Self { work, parts })
    }
}

/// The rows of a transform as an instance has them, and its largest scale.
fn rows(place: Affine3A) -> ([[f32; 4]; 3], f32) {
    let m = Mat4::from(place);
    let axes = [place.matrix3.x_axis, place.matrix3.y_axis, place.matrix3.z_axis];
    ([0, 1, 2].map(|row| m.row(row).into()), axes.iter().fold(0.0, |most, axis| axis.length().max(most)))
}

impl Stage {
    pub fn new(vulkan: bool, project: &Path, show: &Show) -> Outcome<Self> {
        let instance = if vulkan {
            let mut description = wgpu::InstanceDescriptor::new_without_display_handle();
            description.backends = wgpu::Backends::VULKAN;
            wgpu::Instance::new(description)
        } else {
            GraphicsDevice::instance_3d()
        };
        let (device, caps) = pollster::block_on(GraphicsDevice::request_3d(&instance, None))?;
        let info = device.adapter.get_info();
        println!("{} on {:?}, {caps:?}", info.name, info.backend);
        let gpu = Gpu { device: device.device.clone(), queue: device.queue.clone(), caps };

        let Kitchen { work, parts } = Kitchen::new(project, show)?;
        let mut set = TextureSet::new(work, device.device.limits().max_texture_array_layers).with_bc7(caps.bc);
        let mut world = RenderWorld3D::default();
        world.light_probes.extend(show.room.as_ref().and_then(Room::light_probes));
        world.probes = show.boxes.iter().zip(1..).map(|(one, entity)| one.probe(entity)).collect();
        for (number, Part { cooked: mesh, .. }) in parts.iter().enumerate() {
            for texture in mesh.textures.iter() {
                set.acquire(texture)?;
            }
            world.meshes.push((MeshHandle(number as u32), mesh.mesh.clone()));
        }

        // Handles are known when a texture has arrived.
        let first = show.cameras.first().ok_or("show.json has no camera")?.view([64, 64]);
        let mut scene = SceneResources::new(&gpu, Capacity::new(&first.settings, &caps));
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
            // Gives back what the uploads were staged in.
            gpu.queue.submit([]);
            gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
            if !loading {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        for land in &show.grass {
            let words = std::fs::read(project.join(&land.file)).map_err(|e| format!("{}: {e}", land.file))?;
            world.grass.push(GrassField {
                origin: land.origin,
                spacing: land.spacing,
                size: land.size,
                samples: words.as_chunks::<4>().0.iter().map(|word| u32::from_le_bytes(*word)).collect(),
                low: land.low,
                range: land.range,
                ..GrassField::default()
            });
        }
        let mut only_in = vec![];
        for (number, Part { cooked: mesh, places: inside, model, .. }) in parts.iter().enumerate() {
            let model = &show.models[*model];
            let base = world.instance_materials.len() as u32;
            for slot in mesh.materials.iter() {
                let map = |map: Option<usize>| {
                    let texture = map.and_then(|map| mesh.textures.get(map));
                    texture.map_or(0, |texture| u32::from(set.handle(texture.id)))
                };
                world.instance_materials.push(world.materials.len() as u32);
                world.materials.push(slot.as_ref().map_or_else(GpuMaterial::default, |slot| material(slot, map)));
            }
            let places = if model.places.is_empty() { &[Place::ORIGIN][..] } else { &model.places };
            for place in places.iter().flat_map(|outer| inside.iter().map(|inner| outer.transform() * *inner)) {
                only_in.push(model.light.clone());
                let own = &world.materials[world.materials.len() - mesh.materials.len()..];
                let glass = instance_flags(own);
                let (rows, max_scale) = rows(place);
                world.instances.push(GpuInstance {
                    world: rows,
                    prev_world: rows,
                    mesh: number as u32,
                    material_base: base,
                    flags: INSTANCE_VISIBLE | if model.backdrop { INSTANCE_NO_SHADOW } else { 0 } | glass,
                    max_scale,
                    prev_max_scale: max_scale,
                    ..bytemuck::Zeroable::zeroed()
                });
            }
        }
        for texture in parts.iter().flat_map(|part| part.cooked.textures.iter()) {
            if let Some(failure) = set.failure(texture.id) {
                return Err(failure.to_string().into());
            }
        }
        let write = |buffer: &wgpu::Buffer, bytes: &[u8]| gpu.queue.write_buffer(buffer, 0, bytes);
        write(&scene.instances, bytemuck::cast_slice(&world.instances));
        write(&scene.instance_materials, bytemuck::cast_slice(&world.instance_materials));
        write(&scene.materials, bytemuck::cast_slice(&world.materials));

        Ok(Self {
            name: match info.backend {
                wgpu::Backend::Vulkan => "Vulkan",
                wgpu::Backend::Metal => "Metal",
                _ => "DX12",
            },
            lamps: show.lamps.iter().map(|lamp| (lamp.gpu(), lamp.shadows, lamp.light.clone())).collect(),
            room: show.room.clone(),
            targets: ViewResources::new(&gpu, [64, 64], 1 << 32),
            jobs: Arc::new(InlineJobs),
            frame: 0,
            still: 0,
            jitter: Vec2::ZERO,
            previous_jitter: Vec2::ZERO,
            window: None,
            noise: None,
            kept_list: gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("list of the rasters"),
                size: scene.raster_list.size(),
                usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            triangles: world.meshes.iter().map(|(_, mesh)| mesh.header().source_triangles).collect(),
            names: parts.into_iter().map(|part| part.name).collect(),
            texture_bytes,
            only_in,
            world,
            device,
            gpu,
            scene,
            passes,
        })
    }

    pub fn source_triangles(&self) -> u64 {
        self.visible().map(|instance| self.triangles[instance.mesh as usize]).sum()
    }

    pub fn visible(&self) -> impl Iterator<Item = &GpuInstance> {
        self.world.instances.iter().filter(|instance| instance.flags & INSTANCE_VISIBLE != 0)
    }

    /// Triangles of each mesh, counted once.
    pub fn shape_triangles(&self) -> u64 {
        self.triangles.iter().sum()
    }

    pub fn mesh_count(&self) -> usize {
        self.triangles.len()
    }

    /// Turns to a camera and lets the scene start anew. The answer is the fill light there.
    pub fn look(&mut self, view: View3D, light: &Light) -> Fill {
        self.targets = ViewResources::new(&self.gpu, view.extent, u64::from(self.frame + 2) << 32);
        self.still = 0;
        (self.jitter, self.previous_jitter) = (Vec2::ZERO, Vec2::ZERO);
        let lit = |lamp: &&(GpuLight, bool, Option<String>)| {
            light.lamps > 0.0 && lamp.2.as_ref().is_none_or(|name| *name == light.name)
        };
        let dimmed = |(lamp, shadows, _): &(GpuLight, bool, Option<String>)| GpuLight {
            color: lamp.color.map(|c| c * light.lamps),
            shadow: (light.lamp_shadows && *shadows).into(),
            ..*lamp
        };
        self.world.lights = self.lamps.iter().filter(lit).map(dimmed).collect();
        let fill = self.surround(&view, light);
        self.world.views = vec![View3D { cut: true, ..view }];
        for (instance, only_in) in self.world.instances.iter_mut().zip(&self.only_in) {
            let there = only_in.as_ref().is_none_or(|name| *name == light.name);
            instance.flags = instance.flags & !INSTANCE_VISIBLE | if there { INSTANCE_VISIBLE } else { 0 };
        }
        self.gpu.queue.write_buffer(&self.scene.instances, 0, bytemuck::cast_slice(&self.world.instances));
        // As if frames had been left out, so that every instance is looked at again.
        self.world.epoch += 2;
        fill
    }

    pub fn fill(&self, eye: Vec3, light: &Light) -> Fill {
        light.fill(self.room.as_ref(), eye)
    }

    fn surround(&mut self, view: &View3D, light: &Light) -> Fill {
        let fill = self.fill(view.camera.position, light);
        self.world.environment = light.environment(fill);
        fill
    }

    /// Moves the camera by a step, as in a game, and draws. The answer has the milliseconds from the first call to
    /// the end of the work on the GPU.
    pub fn step(&mut self, view: View3D, light: &Light) -> Outcome<(Fill, f64)> {
        let fill = self.go(view, light);
        Ok((fill, self.frame_ms()?))
    }

    /// Where the next frame is seen from, a step from where the last one was.
    pub fn go(&mut self, view: View3D, light: &Light) -> Fill {
        let previous = self.world.views[0].camera;
        let fill = self.surround(&view, light);
        self.world.views = vec![View3D { previous, ..view }];
        fill
    }

    /// Draws a frame and waits for it. Milliseconds, with what the processor does for it.
    fn frame_ms(&mut self) -> Outcome<f64> {
        let start = Instant::now();
        let encoder = self.record(|_, _| ());
        self.device.submit(encoder);
        self.gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
        Ok(start.elapsed().as_secs_f64() * 1e3)
    }

    /// The middle and the slowest of 60 frames of a still camera.
    pub fn still_ms(&mut self) -> Outcome<[f64; 2]> {
        let mut times = (0..80).map(|_| self.frame_ms()).collect::<Outcome<Vec<_>>>()?.split_off(20);
        times.sort_by(f64::total_cmp);
        Ok([times[times.len() / 2], times[times.len() - 1]])
    }

    pub fn drawn(&self) -> Outcome<Drawn> {
        let counters: Vec<u32> = self.buffer(&self.scene.counters, 0, u64::from(COUNTER_WORDS) * 4)?;
        let stats = self.passes.stream.stats();
        Ok(Drawn {
            clusters: counters[C_VISIBLE as usize],
            triangles: counters[C_TRIANGLES as usize],
            overflow: counters[C_OVERFLOW as usize],
            pages: stats.pages_resident,
            missing: stats.pages_missing,
        })
    }

    /// Pages of shadow maps that have a place in the atlas.
    pub fn shadow_pages(&self) -> Outcome<usize> {
        let table: Vec<u32> = self.buffer(&self.scene.shadow_table, 0, self.scene.shadow_table.size())?;
        // Behind the pages come the first views of the lights.
        let pages = table.len().saturating_sub(horizon::render3d::resources::MAX_LIGHTS as usize);
        Ok(table[..pages].iter().filter(|slot| **slot != 0).count())
    }

    /// Records a frame, and calls `around` before the first step and after each.
    fn record(&mut self, mut around: impl FnMut(usize, &mut wgpu::CommandEncoder)) -> wgpu::CommandEncoder {
        let gpu = &self.gpu;
        self.passes.stream.prepare(gpu, &mut self.scene, &self.world, &self.jobs);
        self.frame += 1;
        self.still += 1;
        let world = &self.world;
        let view = &world.views[0];
        let near_camera =
            |l: &GpuLight| GpuLight { position: (Vec3::from(l.position) - view.camera.position).into(), ..*l };
        let lights: Vec<_> = world.lights.iter().map(near_camera).collect();
        let (hardware, software, sw_max_px) = match self.window {
            Some(parts) if parts.software => {
                let choice = self.passes.raster.software.choose(&view.settings, view.extent);
                (choice.hardware, choice.software, choice.sw_max_px)
            }
            _ => (gpu.caps.raster().0, SoftwareRaster::Off, 0.0),
        };
        if let Some(parts) = self.window {
            self.previous_jitter = self.jitter;
            // Without the antialiasing the jitter goes on, which shows what the antialiasing has to even out.
            self.jitter = if parts.jitter { jitter(self.still, view.extent) } else { Vec2::ZERO };
        } else {
            self.previous_jitter = self.jitter;
        }
        let inputs = ViewInputs {
            frame: self.noise.unwrap_or(self.frame),
            instance_count: world.instances.len() as u32,
            page_capacity: self.scene.capacity.virtual_pages,
            size: view.extent,
            jitter: self.jitter,
            previous_jitter: self.previous_jitter,
            hzb_valid: self.still > 1,
            sw_max_px,
        };
        let write = |buffer: &wgpu::Buffer, bytes: &[u8]| gpu.queue.write_buffer(buffer, 0, bytes);
        write(&self.scene.lights, bytemuck::cast_slice(&lights));
        write(&self.scene.environment, bytemuck::bytes_of(&world.environment));
        horizon::render3d::gi::draw_probes(&mut self.passes, gpu, &mut self.scene, world, self.frame);
        horizon::render3d::probe::draw_boxes(&mut self.passes, gpu, &mut self.scene, world, self.frame);
        write(&self.targets.uniform, bytemuck::bytes_of(&gpu_view(view, &inputs)));
        let mut encoder = self.device.encoder("show");
        around(0, &mut encoder);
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
                hardware,
                software,
            };
            self.passes.step(*step, &mut ctx);
            around(number + 1, &mut encoder);
        }
        self.world.views[0].cut = false;
        // Each mesh is named once, as the engine does it.
        self.world.meshes.clear();
        encoder
    }

    /// Draws frames until no page is missing.
    pub fn settle(&mut self) -> Outcome<()> {
        let mut quiet = 0;
        // A window gives light probes little of each frame, and nobody watches here.
        let faces = std::mem::replace(&mut self.world.views[0].settings.light_probe_faces, 96);
        for _ in 0..1000 {
            let encoder = self.record(|_, _| ());
            self.device.submit(encoder);
            self.gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
            let left = self.passes.gi.counts()[1];
            let boxes = self.passes.probe.left();
            quiet = if self.passes.stream.stats().pages_missing == 0 && left == 0 && boxes == 0 { quiet + 1 } else { 0 };
            if self.still > 8 && quiet > 4 {
                self.world.views[0].settings.light_probe_faces = faces;
                return Ok(());
            }
        }
        let left = self.passes.gi.counts()[1];
        Err(format!("pages or {left} light probes are still missing: {:?}", self.passes.stream.stats()).into())
    }

    /// From now on frames are drawn as in a window, without the parts that are left out.
    pub fn like_a_window(&mut self, parts: Option<Parts>) {
        self.window = parts;
        self.noise = parts.filter(|parts| !parts.noise).map(|_| self.frame);
    }

    /// The next frame as the window shows it.
    pub fn shown(&mut self) -> Outcome<Vec<[u8; 4]>> {
        // The shadow pages use the list of the rasters for themselves later in the frame.
        let (list, kept) = (self.scene.raster_list.clone(), self.kept_list.clone());
        let encoder = self.record(|number, encoder| {
            if FRAME.get(number) == Some(&Step::ShadowPages) {
                encoder.copy_buffer_to_buffer(&list, 0, &kept, 0, list.size());
            }
        });
        let texels: Vec<u32> = self.read(encoder, &self.targets.layer.texture)?;
        let byte = |texel: u32, shift: u32| (((texel >> shift & 1023) * 255 + 511) / 1023) as u8;
        Ok(texels.iter().map(|t| [byte(*t, 0), byte(*t, 10), byte(*t, 20), 255]).collect())
    }

    /// The clusters of the last frame by instance and number, with what drew them.
    pub fn list(&self) -> Outcome<BTreeMap<(u32, u32), Bin>> {
        let counters: Vec<u32> = self.buffer(&self.scene.counters, 0, u64::from(COUNTER_WORDS) * 4)?;
        let size = size_of::<GpuVisibleCluster>() as u64;
        let count = u64::from(counters[C_VISIBLE as usize].clamp(1, VISIBLE_CAP));
        let visible: Vec<GpuVisibleCluster> = self.buffer(&self.scene.visible_clusters, 0, count * size)?;
        let mut list = BTreeMap::new();
        for (number, bin) in [(BIN_OPAQUE, Bin::Opaque), (BIN_MASKED, Bin::Masked), (BIN_SOFTWARE, Bin::Software)] {
            let count = u64::from(counters[(C_RASTER + number) as usize].min(VISIBLE_CAP));
            if count == 0 {
                continue;
            }
            let from = u64::from(number * VISIBLE_CAP) * 4;
            let places: Vec<u32> = self.buffer(&self.kept_list, from, count * 4)?;
            let named = |at: &u32| visible.get(*at as usize).map(|v| ((v.instance, v.cluster), bin));
            list.extend(places.iter().filter_map(named));
        }
        Ok(list)
    }

    pub fn name_of(&self, instance: u32) -> &str {
        &self.names[self.world.instances[instance as usize].mesh as usize]
    }

    /// Changes when a page of a shadow map gets another place or loses it.
    pub fn shadow_table_print(&self) -> Outcome<u32> {
        let table: Vec<u32> = self.buffer(&self.scene.shadow_table, 0, self.scene.shadow_table.size())?;
        Ok(table.iter().fold(0x811c_9dc5, |print, word| (print ^ word).wrapping_mul(0x0100_0193)))
    }

    /// The light of a frame in cd/m², with the picture moved by `jitter` pixels.
    pub fn shoot(&mut self, jitter: [f32; 2]) -> Outcome<Vec<Vec3>> {
        let [width, height] = self.targets.size.map(|size| size as f32);
        self.jitter = Vec2::from(jitter) * 2.0 / Vec2::new(width, height);
        let encoder = self.record(|_, _| ());
        let texels: Vec<[u32; 2]> = self.read(encoder, &self.targets.hdr.texture)?;
        self.jitter = Vec2::ZERO;
        Ok(texels.into_iter().map(|[a, b]| Vec3::new(half(a & 0xffff), half(a >> 16), half(b & 0xffff))).collect())
    }

    /// A colour for each cluster, darker where it turns away from the eye.
    pub fn clusters(&mut self) -> Outcome<Clusters> {
        let encoder = self.record(|_, _| ());
        self.device.submit(encoder);
        let empty = || self.device.encoder("read back");
        let ids: Vec<[u32; 2]> = self.read(empty(), &self.targets.visibility.texture)?;
        let normals: Vec<u32> = self.read(empty(), &self.targets.gb_normal.texture)?;
        let drawn = self.drawn()?;
        let visible = drawn.clusters;
        let size = size_of::<GpuVisibleCluster>() as u64;
        let list: Vec<GpuVisibleCluster> =
            self.buffer(&self.scene.visible_clusters, 0, u64::from(visible.max(1)) * size)?;
        let eye = self.world.views[0].camera.rotation * Vec3::Z;
        let pixel = |([cluster, _], normal): (&[u32; 2], &u32)| {
            let Some(shown) = cluster.checked_sub(1).and_then(|at| list.get(at as usize)) else {
                return [16, 18, 22, 255];
            };
            let name = (shown.cluster ^ shown.instance.wrapping_mul(0x9e37_79b9)).wrapping_mul(0x85eb_ca6b);
            let name = (name ^ name >> 13).wrapping_mul(0xc2b2_ae35);
            let facing = 0.45 + 0.55 * unpacked(*normal).dot(eye).abs();
            let channel = |shift: u32| ((70 + (name >> shift & 0xff) * 185 / 255) as f32 * facing) as u8;
            [channel(8), channel(16), channel(24), 255]
        };
        Ok(Clusters { picture: ids.iter().zip(&normals).map(pixel).collect(), drawn })
    }

    /// GPU time of each step, the lower quartile of 40 frames.
    pub fn times(&mut self) -> Outcome<String> {
        const RUNS: usize = 40;
        if !self.gpu.caps.timestamps {
            return Ok("this device has no timestamps".into());
        }
        let count = FRAME.len() as u32 + 1;
        let description = wgpu::QuerySetDescriptor { label: None, ty: wgpu::QueryType::Timestamp, count };
        let queries = self.gpu.device.create_query_set(&description);
        let answer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("timestamps"),
            size: u64::from(count) * 8,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let mut times = vec![vec![]; FRAME.len()];
        for run in 0..RUNS * 3 / 2 {
            // A compute pass with nothing in it writes the time at which the work before it is done.
            let mut encoder = self.record(|number, encoder| {
                encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: None,
                    timestamp_writes: Some(wgpu::ComputePassTimestampWrites {
                        query_set: &queries,
                        beginning_of_pass_write_index: Some(number as u32),
                        end_of_pass_write_index: None,
                    }),
                });
            });
            encoder.resolve_query_set(&queries, 0..count, &answer, 0);
            self.device.submit(encoder);
            let ticks: Vec<u64> = self.buffer(&answer, 0, answer.size())?;
            // The first ones only raise the GPU's clock.
            if run >= RUNS / 2 {
                let period = f64::from(self.gpu.queue.get_timestamp_period()) / 1e6;
                for (times, pair) in times.iter_mut().zip(ticks.windows(2)) {
                    times.push(pair[1].saturating_sub(pair[0]) as f64 * period);
                }
            }
        }
        let quartiles: Vec<f64> = times
            .into_iter()
            .map(|mut times| {
                times.sort_by(f64::total_cmp);
                times[times.len() / 4]
            })
            .collect();
        if quartiles.iter().all(|ms| *ms == 0.0) {
            // Metal leaves out a pass with nothing in it.
            return Ok("the timestamps of this device stay 0".into());
        }
        let shown = FRAME.iter().zip(&quartiles).filter(|(_, ms)| **ms > 0.004);
        let shown: Vec<_> = shown.map(|(step, ms)| format!("{} {ms:.3}", step.name())).collect();
        Ok(format!("{:.2} ms on the GPU: {}", quartiles.iter().sum::<f64>(), shown.join(", ")))
    }

    pub fn memory(&self) -> String {
        const MB: f64 = 1e6;
        let heap = f64::from(self.scene.capacity.heap_pages) * PAGE_BYTES as f64 / MB;
        let used = f64::from(self.passes.stream.stats().pages_resident) * PAGE_BYTES as f64 / MB;
        let textures = self.texture_bytes as f64 / MB;
        let all = self.gpu.device.generate_allocator_report().map_or("unknown".into(), |report| {
            format!(
                "{:.0} MB in use of {:.0} MB taken",
                report.total_allocated_bytes as f64 / MB,
                report.total_reserved_bytes as f64 / MB
            )
        });
        format!("GPU memory: {all}. Geometry {used:.0} MB of a heap of {heap:.0} MB, textures {textures:.0} MB.")
    }

    fn buffer<T: Pod>(&self, buffer: &wgpu::Buffer, from: u64, bytes: u64) -> Outcome<Vec<T>> {
        let bytes = pollster::block_on(self.device.read_buffer(buffer, from, bytes))?;
        Ok(bytemuck::pod_collect_to_vec(&bytes))
    }

    /// Submits, and gives the first level of a texture without the padding of its rows.
    fn read<T: Pod>(&self, mut encoder: wgpu::CommandEncoder, texture: &wgpu::Texture) -> Outcome<Vec<T>> {
        let (width, height) = (texture.width(), texture.height());
        let used = width as usize * size_of::<T>();
        let row = (used as u32).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("read back"),
            size: u64::from(row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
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
        Ok(bytes.chunks_exact(row as usize).flat_map(|r| bytemuck::pod_collect_to_vec::<u8, T>(&r[..used])).collect())
    }
}

/// An octahedral normal as the G-buffer has it.
fn unpacked(packed: u32) -> Vec3 {
    let part = |bits: u32| (f32::from(bits as u16 as i16) / 32767.0).max(-1.0);
    let (x, y) = (part(packed), part(packed >> 16));
    let z = 1.0 - x.abs() - y.abs();
    let under = (-z).max(0.0);
    let away = |v: f32| if v >= 0.0 { v - under } else { v + under };
    Vec3::new(away(x), away(y), z).normalize_or_zero()
}

/// IEEE half to single.
fn half(bits: u32) -> f32 {
    let (sign, exponent, fraction) = (bits >> 15 & 1, bits >> 10 & 31, (bits & 1023) as f32);
    let size =
        if exponent == 0 { fraction * 2f32.powi(-24) } else { (1024.0 + fraction) * 2f32.powi(exponent as i32 - 25) };
    if sign == 1 { -size } else { size }
}
