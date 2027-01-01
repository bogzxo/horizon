//! A project drawn by the engine's renderer, with everything it leaves behind read back.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytemuck::Pod;
use glam::{Affine3A, Vec2, Vec3};
use horizon::assets3d::{AssetPath, CookService, CookState, CookTicket, CookedMesh, MeshSource, TextureSet};
use horizon::components3d::WindKind3D;
use horizon::core::threading::WorkScheduler;
use horizon::graphics::GraphicsDevice;
use horizon::render3d::frame::Step;
use horizon::render3d::glass::instance_flags;
use horizon::render3d::grass::GrassField;
use horizon::render3d::memory::CardMemory;
use horizon::render3d::nanite::{CookOptions, PlantKind};
use horizon::render3d::nanite::gpu::*;
use horizon::render3d::nanite::mesh3d::import::ImportedMaterial;
use horizon::render3d::resources::{SceneResources, ViewResources};
use horizon::render3d::view::jitter;
use horizon::render3d::wind::Wind;
use horizon::render3d::{
    GpuLayers, HeldStill, InlineJobs, LightCount, LightStore, MeshHandle, Render3D, RenderWorld3D, SoftwareRaster, Stats3D, TexturePart, View3D,
};
use horizon::scene3d::{ReadyMesh3D, instance_of, material_of};

use crate::Outcome;
use crate::rain::Rain;
use crate::scene::{Light, Model, Place, Show};
use crate::still::Parts;
use crate::walk::{Fill, Room};
use crate::waters::Lake;

pub struct Stage {
    pub name: &'static str,
    pub world: RenderWorld3D,
    /// What `world.waters` is made from.
    waters: Vec<Lake>,
    device: GraphicsDevice,
    render: Render3D,
    layers: GpuLayers,
    /// At full strength, each with whether it may cast shadows and the light it belongs to.
    lamps: Vec<(GpuLight, bool, Option<String>)>,
    room: Option<Room>,
    /// With `wet=`.
    rain: Option<Rain>,
    /// The show has a list of boxes with light probes.
    probes: bool,
    /// For each instance, the light it belongs to.
    only_in: Vec<Option<String>>,
    /// For each instance, whether it carries `INSTANCE_NO_SHADOW` when shown.
    no_shadow: Vec<bool>,
    frame: u32,
    /// Frames since the camera jumped.
    still: u32,
    /// Moves the picture, in NDC, while it isn't drawn as in a window.
    jitter: Vec2,
    /// Draws as the renderer does for a window, instead of the way that is easiest to compare.
    window: Option<Parts>,
    /// The frame that the noise is made from, while it stands still.
    noise: Option<u32>,
    /// Triangles of each mesh before it was cooked.
    triangles: Vec<u64>,
    /// The middle and the radius of each mesh.
    bounds: Vec<(Vec3, f32)>,
    /// Of each mesh, as the show and its file call it.
    names: Vec<String>,
    /// What the rasters of the last frame had to draw.
    kept_list: Option<horizon_gpu::Buffer>,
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

/// A model's material as a game has it. `before` is how it was here until 25 December 2026, when leaves were surfaces like any other
/// and no glass was full.
fn material(from: &ImportedMaterial, map: impl Fn(Option<usize>) -> u32, before: bool) -> GpuMaterial {
    let mut to = GpuMaterial {
        base_color_map: map(from.base_color_map),
        normal_map: map(from.normal_map),
        orm_map: map(from.orm_map),
        emissive_map: map(from.emissive_map),
        ..material_of(from)
    };
    if before {
        to.reserved = GpuMaterial::default().reserved;
        if to.shader_class == CLASS_FOLIAGE {
            to.shader_class = if from.clearcoat > 0.0 { CLASS_CLEARCOAT } else { CLASS_STANDARD };
        }
    }
    to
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
    /// Where the light of the project's probes is kept.
    light: Option<Arc<dyn LightStore>>,
}

impl Kitchen {
    pub fn new(project: &Path, show: &Show) -> Outcome<Self> {
        let work = WorkScheduler::new(6);
        let mut service = CookService::new(project, work.clone());
        // The same as in the viewer, so that both find what the other has cooked.
        let mut wanted = vec![];
        for (model, Model { file, parts, plant, .. }) in show.models.iter().enumerate() {
            let options = CookOptions { plant: plant.map(Into::into), ..CookOptions::default() };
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
        Ok(Self { work, parts, light: service.light() })
    }
}

fn bounds(header: &HMeshHeader) -> (Vec3, f32) {
    let [low, high] = [header.bounds_min, header.bounds_max].map(Vec3::from);
    ((low + high) * 0.5, (high - low).length() * 0.5)
}

/// How many textures the renderer gets at once.
const TEXTURES_AT_ONCE: usize = 4;

impl Stage {
    /// With `anew` the light probes begin from nothing, and what is found stays out of the project. With `before` models are drawn as they
    /// were here until 25 December 2026.
    pub fn new(vulkan: bool, project: &Path, show: &Show, anew: bool, before: bool) -> Outcome<Self> {
        let instance = if vulkan {
            GraphicsDevice::instance_3d_on(horizon_gpu::Backends::VULKAN)
        } else {
            GraphicsDevice::instance_3d()
        };
        let (device, caps) = pollster::block_on(GraphicsDevice::request_3d(&instance, None))?;
        let info = device.adapter.get_info();
        println!("{} on {:?}, {caps:?}", info.name, info.backend);

        let Kitchen { work, parts, light } = Kitchen::new(project, show)?;
        let mut set = TextureSet::new(work, device.device.limits().max_texture_array_layers).with_bc7(caps.bc);
        let mut world = RenderWorld3D::default();
        world.light_probes.extend(show.room.as_ref().and_then(Room::light_probes));
        world.light_probes.extend((2..).zip(&show.light_probes).map(|(entity, volume)| volume.drawn(entity)));
        world.probes = show.boxes.iter().zip(1..).map(|(one, entity)| one.drawn(entity)).collect();
        for (number, Part { cooked: mesh, .. }) in parts.iter().enumerate() {
            for texture in mesh.textures.iter() {
                set.acquire(texture)?;
            }
            world.meshes.push((MeshHandle(number as u32), mesh.mesh.clone()));
        }

        // Handles are known when a texture has arrived.
        let mut texture_bytes = 0;
        loop {
            let loading = set.is_loading();
            let first = world.textures.len();
            set.collect(&mut world.textures);
            let bytes = |part: &TexturePart| part.texture.levels(part.rows.clone()).map(|(.., bytes)| bytes.len()).sum::<usize>();
            texture_bytes += world.textures[first..].iter().map(bytes).sum::<usize>();
            if !loading {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let [x, z, strength] = show.wind;
        world.wind = Wind { direction: Vec2::new(x, z), strength, ..Wind::default() };
        for land in &show.grass {
            let words = std::fs::read(project.join(&land.file)).map_err(|e| format!("{}: {e}", land.file))?;
            world.grass.push(GrassField {
                origin: land.origin,
                spacing: land.spacing,
                size: land.size,
                samples: words.as_chunks::<4>().0.iter().map(|word| u32::from_le_bytes(*word)).collect(),
                low: land.low,
                range: land.range,
                leaves: land.leaves,
                ..GrassField::default()
            });
        }
        let mut only_in = vec![];
        let mut no_shadow = vec![];
        for (number, Part { cooked: mesh, places: inside, model, .. }) in parts.iter().enumerate() {
            let model = &show.models[*model];
            let base = world.instance_materials.len() as u32;
            for slot in mesh.materials.iter() {
                let map = |map: Option<usize>| {
                    let texture = map.and_then(|map| mesh.textures.get(map));
                    texture.map_or(0, |texture| u32::from(set.handle(texture.id)))
                };
                world.instance_materials.push(world.materials.len() as u32);
                world.materials.push(slot.as_ref().map_or_else(GpuMaterial::default, |slot| material(slot, map, before)));
            }
            let ready = ReadyMesh3D::from(mesh.clone());
            let wind = match model.plant {
                None => WindKind3D::None,
                Some(PlantKind::Grass) => WindKind3D::Grass,
                Some(PlantKind::Bush) => WindKind3D::Bush,
                Some(PlantKind::Tree) => WindKind3D::Tree,
            };
            let places = if model.places.is_empty() { &[Place::ORIGIN][..] } else { &model.places };
            for place in places.iter().flat_map(|outer| inside.iter().map(|inner| outer.transform() * *inner)) {
                only_in.push(model.light.clone());
                no_shadow.push(model.backdrop);
                let own = &world.materials[world.materials.len() - mesh.materials.len()..];
                let mut now = instance_of(&ready, own, wind, place);
                if before {
                    now.flags &= INSTANCE_VISIBLE | INSTANCE_SWAYS | (1 << (INSTANCE_TURN_SHIFT + 6)) - (1 << INSTANCE_PHASE_SHIFT);
                    now.flags |= instance_flags(own);
                    let axes = [place.matrix3.x_axis, place.matrix3.y_axis, place.matrix3.z_axis];
                    now.tint = 0;
                    now.max_scale = axes.iter().fold(0.0, |most, axis| axis.length().max(most));
                }
                now.flags |= if model.backdrop { INSTANCE_NO_SHADOW } else { 0 };
                (now.mesh, now.material_base) = (number as u32, base);
                world.instances.push(now);
            }
        }
        for texture in parts.iter().flat_map(|part| part.cooked.textures.iter()) {
            if let Some(failure) = set.failure(texture.id) {
                return Err(failure.to_string().into());
            }
        }
        world.waters = show.waters.iter().map(|lake| lake.drawn(0.0)).collect();
        world.epoch = 1;
        let mut render = Render3D::new(&device, caps, Arc::new(InlineJobs));
        render.keep_light(light.filter(|_| !anew));

        Ok(Self {
            name: match info.backend {
                horizon_gpu::Backend::Vulkan => "Vulkan",
                horizon_gpu::Backend::Metal => "Metal",
                _ => "DX12",
            },
            lamps: show.lamps.iter().map(|lamp| (lamp.gpu(), lamp.shadows, lamp.light.clone())).collect(),
            room: show.room.clone(),
            waters: show.waters.clone(),
            rain: None,
            probes: !show.light_probes.is_empty(),
            render,
            layers: GpuLayers::default(),
            frame: 0,
            still: 0,
            jitter: Vec2::ZERO,
            window: None,
            noise: None,
            kept_list: None,
            triangles: world.meshes.iter().map(|(_, mesh)| mesh.header().source_triangles).collect(),
            bounds: world.meshes.iter().map(|(_, mesh)| bounds(mesh.header())).collect(),
            names: parts.into_iter().map(|part| part.name).collect(),
            texture_bytes,
            only_in,
            no_shadow,
            world,
            device,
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
        self.still = 0;
        self.jitter = Vec2::ZERO;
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
        // The camera stands still from here on, wherever it was before.
        self.world.views = vec![View3D { cut: true, previous: view.camera, ..view }];
        for ((instance, only_in), &backdrop) in self.world.instances.iter_mut().zip(&self.only_in).zip(&self.no_shadow) {
            let there = only_in.as_ref().is_none_or(|name| *name == light.name);
            let bits = if there { INSTANCE_VISIBLE | if backdrop { INSTANCE_NO_SHADOW } else { 0 } } else { 0 };
            instance.flags = instance.flags & !(INSTANCE_VISIBLE | INSTANCE_NO_SHADOW) | bits;
        }
        // As if frames had been left out, so that every instance is looked at again.
        self.world.epoch += 2;
        fill
    }

    pub fn fill(&self, eye: Vec3, light: &Light) -> Fill {
        let fill = light.fill(self.room.as_ref(), eye);
        // They know what walls send back and how much of the sky reaches each place. All of them would be drawn again if this
        // changed with the place of the eye, so only the EV does.
        if self.probes { Fill { ambient: Vec3::ZERO, sky: 1.0, ..fill } } else { fill }
    }

    fn surround(&mut self, view: &View3D, light: &Light) -> Fill {
        let fill = self.fill(view.camera.position, light);
        self.world.environment = light.environment(fill);
        self.world.weather = self.rain.as_mut().map(|rain| rain.around(view.camera.position));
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

    /// From now on everything under the open sky is so wet, has so much in its puddles and so much rain, for cameras around `middle`.
    pub fn rain(&mut self, wet: [f32; 3], middle: Vec2) -> Outcome<()> {
        self.rain = Some(Rain::new(self, wet, middle)?);
        Ok(())
    }

    /// The depth of a view in which only some instances are, once none of their pages is missing. After it comes a
    /// [`look`](Self::look), which brings the others back.
    pub fn depth_of(&mut self, view: View3D, is_there: impl Fn(&GpuInstance) -> bool) -> Outcome<Vec<f32>> {
        // Probes would be drawn in a light that no view has.
        let probes = (std::mem::take(&mut self.world.light_probes), std::mem::take(&mut self.world.probes));
        let grass = std::mem::take(&mut self.world.grass);
        self.world.views = vec![view];
        for (instance, &backdrop) in self.world.instances.iter_mut().zip(&self.no_shadow) {
            let there = is_there(instance);
            let bits = if there { INSTANCE_VISIBLE | if backdrop { INSTANCE_NO_SHADOW } else { 0 } } else { 0 };
            instance.flags = instance.flags & !(INSTANCE_VISIBLE | INSTANCE_NO_SHADOW) | bits;
        }
        self.world.epoch += 2;
        (self.still, self.jitter) = (0, Vec2::ZERO);
        let mut quiet = 0;
        while quiet < 8 {
            if self.still > 2_000 {
                return Err("shapes are still missing in the view from above".into());
            }
            self.frame_ms()?;
            quiet = if self.stats().pages_missing == 0 { quiet + 1 } else { 0 };
        }
        let encoder = self.record();
        let depth = self.read(encoder, &self.targets()?.depth.texture)?;
        (self.world.light_probes, self.world.probes) = probes;
        self.world.grass = grass;
        Ok(depth)
    }

    /// Draws a frame and waits for it. Milliseconds, with what the processor does for it.
    pub fn frame_ms(&mut self) -> Outcome<f64> {
        Ok(self.frame_parts()?[0])
    }

    /// The same, then only what the processor does until the card has the frame, of that the recording together with the closing
    /// of the commands, and the recording alone.
    pub fn frame_parts(&mut self) -> Outcome<[f64; 4]> {
        let start = Instant::now();
        let encoder = self.record();
        let recorded = start.elapsed();
        let commands = encoder.finish();
        let closed = start.elapsed();
        self.device.queue.submit([commands]);
        let handed_over = start.elapsed();
        self.device.device.poll(horizon_gpu::PollType::wait_indefinitely())?;
        Ok([start.elapsed(), handed_over, closed, recorded].map(|time| time.as_secs_f64() * 1e3))
    }

    /// Milliseconds from one frame to the next as a game has them: each is recorded and handed over while the card still draws the
    /// one before. So the longer of the two, processor or card, sets the pace.
    pub fn frames_in_a_row(&mut self, frames: usize) -> Outcome<Vec<f64>> {
        let mut before = None;
        let mut ends = Vec::with_capacity(frames + 1);
        for _ in 0..=frames {
            let encoder = self.record();
            let this = self.device.queue.submit([encoder.finish()]);
            if let Some(before) = std::mem::replace(&mut before, this) {
                self.device.device.poll(horizon_gpu::PollType::Wait { submission_index: Some(before), timeout: None })?;
            }
            ends.push(Instant::now());
        }
        self.device.device.poll(horizon_gpu::PollType::wait_indefinitely())?;
        Ok(ends.windows(2).map(|pair| (pair[1] - pair[0]).as_secs_f64() * 1e3).collect())
    }

    /// The middle and the slowest of 60 frames of a still camera.
    pub fn still_ms(&mut self) -> Outcome<[f64; 2]> {
        let mut times = (0..80).map(|_| self.frame_ms()).collect::<Outcome<Vec<_>>>()?.split_off(20);
        times.sort_by(f64::total_cmp);
        Ok([times[times.len() / 2], times[times.len() - 1]])
    }

    pub fn drawn(&self) -> Outcome<Drawn> {
        let counters: Vec<u32> = self.buffer(&self.scene()?.counters, 0, u64::from(COUNTER_WORDS) * 4)?;
        let stats = self.stats();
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
        let table: Vec<u32> = self.buffer(&self.scene()?.shadow_table, 0, self.scene()?.shadow_table.size())?;
        // Behind the pages come the first views of the lights.
        let pages = table.len().saturating_sub(horizon::render3d::resources::MAX_LIGHTS as usize);
        Ok(table[..pages].iter().filter(|slot| **slot != 0).count())
    }

    fn scene(&self) -> Outcome<&SceneResources> {
        Ok(self.render.scene().ok_or("nothing was drawn")?)
    }

    fn targets(&self) -> Outcome<&ViewResources> {
        Ok(self.render.targets(0).ok_or("nothing was drawn")?)
    }

    fn stats(&self) -> &Stats3D {
        self.render.stats()
    }

    fn record(&mut self) -> horizon_gpu::CommandEncoder {
        self.frame += 1;
        self.still += 1;
        // Without the antialiasing the renderer has no jitter of its own, and with one the picture shows what the
        // antialiasing has to even out.
        let view = &self.world.views[0];
        let jitter = match self.window {
            None => Some(self.jitter),
            Some(parts) if !parts.jitter => Some(Vec2::ZERO),
            Some(_) if view.settings.taa => None,
            Some(_) => Some(jitter(self.still, view.extent)),
        };
        if self.window.is_some() {
            self.world.wind.time += 1.0 / 60.0;
        }
        for (water, lake) in self.world.waters.iter_mut().zip(self.waters.iter()).filter(|(_, lake)| lake.moves()) {
            *water = lake.drawn(self.world.wind.time as f32);
        }
        // As in a game, also for a single picture. Far plants are made of bricks, which nothing else can draw.
        let software = self.window.is_none_or(|parts| parts.software);
        self.render.hold_still(HeldStill { jitter, noise: self.noise });
        self.world.views[0].settings.software_raster = (!software).then_some(SoftwareRaster::Off);
        self.hand_over_textures();
        self.render.prepare(&self.world);
        let mut encoder = self.device.encoder("show");
        self.layers.clear();
        self.render.encode(&mut encoder, &self.world, &mut self.layers);
        self.world.views[0].cut = false;
        // Each mesh and texture is named once, as the engine does it.
        self.world.meshes.clear();
        self.world.textures.clear();
        encoder
    }

    /// Gives all textures but the last few to the renderer, a few at a time. Whatever goes to the card in one piece needs as
    /// much memory again on its way, which the program never gives back.
    fn hand_over_textures(&mut self) {
        while self.world.textures.len() > TEXTURES_AT_ONCE {
            let later = self.world.textures.split_off(TEXTURES_AT_ONCE);
            self.render.prepare(&self.world);
            self.device.queue.submit([]);
            _ = self.device.device.poll(horizon_gpu::PollType::wait_indefinitely());
            self.world.meshes.clear();
            self.world.textures = later;
        }
    }

    /// All light probes, those that are still to be drawn, and the faces that the last frame drew.
    pub fn light_probes(&self) -> [u32; 3] {
        let stats = self.stats();
        [stats.light_probes, stats.light_probes_left, stats.light_probe_faces]
    }

    /// Draws frames until no page is missing and all shadows are drawn. However many light probes there are, it goes on as long
    /// as they get any further. Their light is kept in the project, so the next start has it or goes on from there.
    pub fn settle(&mut self) -> Outcome<()> {
        /// How long nothing may get any further, and how often the probes that are left are told.
        const PATIENCE: Duration = Duration::from_secs(60);
        const TOLD: Duration = Duration::from_secs(15);
        /// Milliseconds of a frame between which the probes get as many faces as before. A card stops work that takes seconds.
        const FRAME: [f64; 2] = [200.0, 500.0];
        /// How often there may be more to do than before.
        const CHANGES: u32 = 8;
        let (mut quiet, mut changes) = (0, 0);
        // A window gives light probes little of each frame, and nobody watches here.
        let mut faces = 96;
        let own = std::mem::replace(&mut self.world.views[0].settings.light_probe_faces, faces);
        let mut least = ((u32::MAX, u32::MAX, true), Instant::now());
        let mut told = Instant::now();
        let done = loop {
            let time = self.frame_ms()?;
            let stats = self.stats();
            let missing = (stats.light_probe_steps, stats.pages_missing, stats.shadows_waiting);
            let done = stats.light_probes_left == 0 && missing.1 == 0 && !missing.2 && !self.render.has_unwritten_light();
            quiet = if done { quiet + 1 } else { 0 };
            if self.still > 8 && quiet > 4 {
                break Ok(());
            }
            let changed = missing.0 > least.0.0 && changes < CHANGES;
            changes += u32::from(changed);
            if missing < least.0 || done || changed {
                least = (missing, Instant::now());
            } else if least.1.elapsed() > PATIENCE {
                break Err(format!("pages, light probes or shadows don't get any further: {stats:?}").into());
            }
            if told.elapsed() > TOLD {
                told = Instant::now();
                let share = self.render.light_progress().0 * 100.0;
                println!("  {share:.0} % of the light, {} of {} probes are left", stats.light_probes_left, stats.light_probes);
            }
            if stats.light_probes_left > 0 {
                faces = match time {
                    time if time < FRAME[0] => (faces * 2).min(384),
                    time if time > FRAME[1] => (faces / 2).max(24),
                    _ => faces,
                };
                self.world.views[0].settings.light_probe_faces = faces;
            }
        };
        self.world.views[0].settings.light_probe_faces = own;
        if done.is_err() {
            self.render.write_light(&self.world);
        }
        done
    }

    /// From now on frames are drawn as in a window, without the parts that are left out.
    pub fn like_a_window(&mut self, parts: Option<Parts>) {
        self.window = parts;
        self.noise = parts.filter(|parts| !parts.noise).map(|_| self.frame);
    }

    /// Moves some instances, as a game does before a frame. Those that moved in the frame before have to be named too.
    pub fn shift(&mut self, numbers: &[usize], way: Vec3) {
        self.world.moved.clear();
        for number in numbers {
            let instance = &mut self.world.instances[*number];
            instance.prev_world = instance.world;
            (0..3).for_each(|row| instance.world[row][3] += way[row]);
            self.world.moved.push(*number as u32..*number as u32 + 1);
        }
        self.world.epoch += 1;
    }

    /// The lamps with a shadow that are nearest to a place, by their numbers, at most `count` and no farther away than `near`.
    pub fn lamps_near(&self, place: Vec3, near: f32, count: usize) -> Vec<usize> {
        let lights = self.world.lights.iter().enumerate().filter(|(_, light)| light.shadow != 0);
        let mut lamps: Vec<_> = lights.map(|(at, light)| (Vec3::from(light.position).distance(place), at)).collect();
        lamps.retain(|(way, _)| *way < near);
        lamps.sort_by(|a, b| a.0.total_cmp(&b.0));
        lamps.into_iter().take(count).map(|(_, at)| at).collect()
    }

    /// Moves some lamps, until the next [`Self::look`]. What they hang on stays where it is.
    pub fn shift_lamps(&mut self, numbers: &[usize], way: Vec3) {
        for number in numbers {
            let light = &mut self.world.lights[*number];
            light.position = (Vec3::from(light.position) + way).to_array();
        }
    }

    /// The next frame as the window shows it.
    pub fn shown(&mut self) -> Outcome<Vec<[u8; 4]>> {
        if self.kept_list.is_none() {
            let kept = self.device.device.create_buffer(&horizon_gpu::BufferDescriptor {
                label: Some("list of the rasters"),
                size: self.scene()?.raster_list.size(),
                usage: horizon_gpu::BufferUsages::COPY_SRC | horizon_gpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.kept_list = Some(kept.clone());
            // The shadow pages use the list of the rasters for themselves later in the frame.
            self.render.before_steps(Some(Box::new(move |step, encoder, scene| {
                if step == Step::ShadowPages {
                    encoder.copy_buffer_to_buffer(&scene.raster_list, 0, &kept, 0, kept.size());
                }
            })));
        }
        let encoder = self.record();
        let texels: Vec<u32> = self.read(encoder, &self.targets()?.layer.texture)?;
        let byte = |texel: u32, shift: u32| (((texel >> shift & 1023) * 255 + 511) / 1023) as u8;
        Ok(texels.iter().map(|t| [byte(*t, 0), byte(*t, 10), byte(*t, 20), 255]).collect())
    }

    /// How many pixels each pixel of the last frame has moved since the frame before.
    pub fn motion(&self) -> Outcome<Vec<Vec2>> {
        let targets = self.targets()?;
        let size = Vec2::from(targets.size.map(|size| size as f32));
        let texels: Vec<u32> = self.read(self.device.encoder("read back"), &targets.motion.texture)?;
        Ok(texels.iter().map(|t| Vec2::new(half(t & 0xffff), half(t >> 16)) * size).collect())
    }

    /// The clusters of the last frame by instance and number, with what drew them.
    pub fn list(&self) -> Outcome<BTreeMap<(u32, u32), Bin>> {
        let kept = self.kept_list.as_ref().ok_or("no frame was shown")?;
        let counters: Vec<u32> = self.buffer(&self.scene()?.counters, 0, u64::from(COUNTER_WORDS) * 4)?;
        let size = size_of::<GpuVisibleCluster>() as u64;
        let count = u64::from(counters[C_VISIBLE as usize].clamp(1, VISIBLE_CAP));
        let visible: Vec<GpuVisibleCluster> = self.buffer(&self.scene()?.visible_clusters, 0, count * size)?;
        let mut list = BTreeMap::new();
        for (number, bin) in [(BIN_OPAQUE, Bin::Opaque), (BIN_MASKED, Bin::Masked), (BIN_SOFTWARE, Bin::Software)] {
            let count = u64::from(counters[(C_RASTER + number) as usize].min(VISIBLE_CAP));
            if count == 0 {
                continue;
            }
            let from = u64::from(number * VISIBLE_CAP) * 4;
            let places: Vec<u32> = self.buffer(kept, from, count * 4)?;
            let named = |at: &u32| visible.get(*at as usize).map(|v| ((v.instance, v.cluster), bin));
            list.extend(places.iter().filter_map(named));
        }
        Ok(list)
    }

    pub fn name_of(&self, instance: u32) -> &str {
        &self.names[self.world.instances[instance as usize].mesh as usize]
    }

    pub fn bounds_of(&self, mesh: u32) -> (Vec3, f32) {
        self.bounds[mesh as usize]
    }

    /// Whether shadows may still get finer or appear.
    pub fn shadows_waiting(&self) -> bool {
        self.stats().shadows_waiting
    }

    /// Has each pass on the GPU timed from now on, or no more.
    pub fn time_steps(&mut self, on: bool) {
        self.render.time_steps(on);
    }

    /// Milliseconds of each pass and of the pieces of some of them, as they were some frames ago.
    pub fn pass_times(&self) -> impl Iterator<Item = &(&'static str, f32)> {
        self.stats().gpu_ms.iter().chain(&self.stats().gpu_parts)
    }

    /// What culling counted some frames ago, with a name for each.
    pub fn culled(&self) -> [(&'static str, u32); 8] {
        self.stats().culled()
    }

    /// How much work the light of a pixel was, a line for each thing that is counted. Empty without `light_counts`.
    pub fn light_counts(&self) -> String {
        let line = |count: &LightCount| format!("  {}: {:.2} in the mean, 95 % up to {}, {} at most\n", count.name, count.mean, count.nearly_all, count.most);
        self.stats().light_counts.iter().map(line).collect()
    }

    /// Changes when a page of a shadow map gets another place or loses it.
    pub fn shadow_table_print(&self) -> Outcome<u32> {
        let table: Vec<u32> = self.buffer(&self.scene()?.shadow_table, 0, self.scene()?.shadow_table.size())?;
        Ok(table.iter().fold(0x811c_9dc5, |print, word| (print ^ word).wrapping_mul(0x0100_0193)))
    }

    /// The light of a frame in cd/m², with the picture moved by `jitter` pixels.
    pub fn shoot(&mut self, jitter: [f32; 2]) -> Outcome<Vec<Vec3>> {
        let [width, height] = self.targets()?.size.map(|size| size as f32);
        self.jitter = Vec2::from(jitter) * 2.0 / Vec2::new(width, height);
        let encoder = self.record();
        let texels: Vec<[u32; 2]> = self.read(encoder, &self.targets()?.hdr.texture)?;
        self.jitter = Vec2::ZERO;
        Ok(texels.into_iter().map(|[a, b]| Vec3::new(half(a & 0xffff), half(a >> 16), half(b & 0xffff))).collect())
    }

    /// A colour for each cluster, darker where it turns away from the eye.
    pub fn clusters(&mut self) -> Outcome<Clusters> {
        let encoder = self.record();
        self.device.submit(encoder);
        let empty = || self.device.encoder("read back");
        let ids: Vec<[u32; 2]> = self.read(empty(), &self.targets()?.visibility.texture)?;
        let normals: Vec<u32> = self.read(empty(), &self.targets()?.gb_normal.texture)?;
        let drawn = self.drawn()?;
        let visible = drawn.clusters;
        let size = size_of::<GpuVisibleCluster>() as u64;
        let list: Vec<GpuVisibleCluster> =
            self.buffer(&self.scene()?.visible_clusters, 0, u64::from(visible.max(1)) * size)?;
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

    /// Lets the wind and the places within a pixel begin anew, so that pictures so many frames later can be compared.
    pub fn start_over(&mut self) {
        self.still = 0;
        self.world.wind.time = 0.0;
    }

    /// Milliseconds of so many frames in a row, and then of each step on the GPU in as many more. The timestamps cost a
    /// little, so the frames come without them.
    pub fn frames_and_steps(&mut self, frames: usize) -> Outcome<Times> {
        // The first ones only raise the GPU's clock, and the numbers of a step are some frames old.
        const FIRST: usize = 30;
        let parts = (0..frames + FIRST).map(|_| self.frame_parts()).collect::<Outcome<Vec<_>>>()?.split_off(FIRST);
        self.render.time_steps(true);
        let mut steps: Vec<(&'static str, Vec<f32>)> = vec![];
        let mut timed = vec![];
        for frame in 0..frames + FIRST {
            timed.push(self.frame_ms()?);
            for &(step, ms) in self.pass_times().filter(|_| frame >= FIRST) {
                match steps.iter_mut().find(|(name, _)| *name == step) {
                    Some((_, times)) => times.push(ms),
                    None => steps.push((step, vec![ms])),
                }
            }
        }
        self.render.time_steps(false);
        let in_a_row = self.frames_in_a_row(frames + FIRST)?.split_off(FIRST);
        let part = |at: usize| parts.iter().map(|frame| frame[at]).collect();
        Ok(Times { in_a_row, whole: part(0), processor: part(1), closed: part(2), recording: part(3), timed: timed.split_off(FIRST), steps })
    }

    /// GPU time of each step, the lower quartile of 40 frames.
    pub fn times(&mut self) -> Outcome<String> {
        const RUNS: usize = 40;
        self.render.time_steps(true);
        let mut times: Vec<(&'static str, Vec<f32>)> = vec![];
        for run in 0..RUNS * 3 / 2 {
            self.frame_ms()?;
            let now = &self.stats().gpu_ms;
            times.resize_with(now.len(), Default::default);
            // The first ones only raise the GPU's clock.
            for (sum, (step, ms)) in times.iter_mut().zip(now).filter(|_| run >= RUNS / 2) {
                sum.0 = step;
                sum.1.push(*ms);
            }
        }
        self.render.time_steps(false);
        if times.is_empty() {
            return Ok("this device has no timestamps".into());
        }
        let quartile = |(step, mut times): (&'static str, Vec<f32>)| {
            times.sort_by(f32::total_cmp);
            (step, times[times.len() / 4])
        };
        let quartiles: Vec<_> = times.into_iter().map(quartile).collect();
        if quartiles.iter().all(|(_, ms)| *ms == 0.0) {
            // Metal leaves out a pass with nothing in it.
            return Ok("the timestamps of this device stay 0".into());
        }
        let shown = quartiles.iter().filter(|(_, ms)| *ms > 0.004);
        let shown: Vec<_> = shown.map(|(step, ms)| format!("{step} {ms:.3}")).collect();
        Ok(format!("{:.2} ms on the GPU: {}", quartiles.iter().map(|(_, ms)| ms).sum::<f32>(), shown.join(", ")))
    }

    /// What the card holds, by owner.
    pub fn memory(&self) -> String {
        const MB: f64 = 1e6;
        let heap = self.render.scene().map_or(0, |scene| scene.capacity.heap_pages);
        let heap = f64::from(heap) * PAGE_BYTES as f64 / MB;
        let used = f64::from(self.stats().pages_resident) * PAGE_BYTES as f64 / MB;
        let textures = self.texture_bytes as f64 / MB;
        let all = CardMemory::of(&self.device.device).map_or("Card memory: unknown\n".into(), |all| all.to_string());
        format!(
            "{all}Geometry {used:.0} MB of a heap of {heap:.0} MB. Textures {textures:.0} MB, all of them as large as their files, \
             where a game keeps to the limit of its preset."
        )
    }

    fn buffer<T: Pod>(&self, buffer: &horizon_gpu::Buffer, from: u64, bytes: u64) -> Outcome<Vec<T>> {
        let bytes = pollster::block_on(self.device.read_buffer(buffer, from, bytes))?;
        Ok(bytemuck::pod_collect_to_vec(&bytes))
    }

    /// Submits, and gives the first level of a texture without the padding of its rows.
    fn read<T: Pod>(&self, mut encoder: horizon_gpu::CommandEncoder, texture: &horizon_gpu::Texture) -> Outcome<Vec<T>> {
        let (width, height) = (texture.width(), texture.height());
        let used = width as usize * size_of::<T>();
        let row = (used as u32).next_multiple_of(horizon_gpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = self.device.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("read back"),
            size: u64::from(row) * u64::from(height),
            usage: horizon_gpu::BufferUsages::COPY_SRC | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            horizon_gpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None },
            },
            horizon_gpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.device.submit(encoder);
        let bytes: Vec<u8> = self.buffer(&staging, 0, staging.size())?;
        Ok(bytes.chunks_exact(row as usize).flat_map(|r| bytemuck::pod_collect_to_vec::<u8, T>(&r[..used])).collect())
    }
}

/// Milliseconds of each of some frames.
pub struct Times {
    /// Of other frames than the rest, see [`Stage::frames_in_a_row`].
    pub in_a_row: Vec<f64>,
    /// From the start to the end of the frame, with nothing else on the card.
    pub whole: Vec<f64>,
    pub processor: Vec<f64>,
    /// The part of `processor` until the commands are closed.
    pub closed: Vec<f64>,
    /// The part of that in which they are recorded.
    pub recording: Vec<f64>,
    /// Of other frames than those above, from the start to the end of each while its steps are timed.
    pub timed: Vec<f64>,
    /// Of the same frames as `timed`, but a few places later, as the numbers of a step take some frames to come. See `is_piece` too.
    pub steps: Vec<(&'static str, Vec<f32>)>,
}

/// Whether a name in `pass_times` is one of a piece, whose time is in that of its pass as well.
pub fn is_piece(name: &str) -> bool {
    name.contains(':')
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
