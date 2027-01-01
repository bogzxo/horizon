//! A sparse world-space RTXGI cache per camera. The lookup result uses the
//! same irradiance and sky-visibility units as the probe provider.
use super::*;
use crate::{
    frame::FrameContext,
    inputs::Input,
    late::Late,
    resources::{HDR_FORMAT, Target, storage_buffer},
    sky::bind,
};
use horizon_gpu::{
    BindGroup, BindingResource::TextureView as Image, Buffer, ComputePipeline, RtxGi, RtxGiCache, RtxGiFrame,
    RtxGiInputs, RtxGiView, TextureFormat, TextureUsages, TextureView,
};

struct Programs {
    sharc: RtxGi,
    reconstruct: ComputePipeline,
    materials: ComputePipeline,
    filter: [ComputePipeline; 2],
}
impl Programs {
    fn make(gpu: &Gpu) -> Result<Self, &'static str> {
        let store = horizon_graphics::pipeline_store::of(&gpu.device);
        let sharc = gpu.device.create_rtxgi(store.cache()).map_err(|why| {
            horizon_core::log_warning!("Could not make RTXGI kernels: {why}");
            "RTXGI kernel creation failed"
        })?;
        let label = Some("RTXGI reconstruction");
        let source = crate::shaders::compose(&[
            crate::shaders::COMMON,
            include_str!("../sky/light.wgsl"),
            include_str!("reconstruct.wgsl"),
        ]);
        let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label,
            source: horizon_gpu::ShaderSource::Wgsl(source.into()),
        });
        let reconstruct = gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
            label,
            layout: None,
            module: &module,
            entry_point: Some("reconstruct"),
            compilation_options: Default::default(),
            cache: store.cache(),
        });
        if !reconstruct.is_valid() {
            return Err("RTXGI reconstruction shader unavailable");
        }
        use horizon_gpu::{BindGroupLayoutDescriptor, PipelineLayoutDescriptor, ShaderStages};
        const C: ShaderStages = ShaderStages::COMPUTE;
        let maps = gpu.device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label,
            entries: &crate::material::textures::map_bindings(C),
        });
        let buffers = gpu.device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label,
            entries: &[crate::pass::storage(0, C), crate::pass::storage_mut(1, C)],
        });
        let material_layout = gpu.device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label,
            bind_group_layouts: &[Some(&buffers), Some(&maps)],
            immediate_size: 0,
        });
        let program = |name, sources: &[&str], layout, constants: &[(&str, f64)]| {
            let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
                label: Some(name),
                source: horizon_gpu::ShaderSource::Wgsl(crate::shaders::compose(sources).into()),
            });
            gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
                label: Some(name),
                layout,
                module: &module,
                entry_point: None,
                compilation_options: horizon_gpu::PipelineCompilationOptions { constants, ..Default::default() },
                cache: store.cache(),
            })
        };
        let materials = program(
            "Ray material response",
            &[crate::shaders::COMMON, crate::shaders::TYPES, include_str!("materials.wgsl")],
            Some(&material_layout),
            &[],
        );
        let filter = [1., 2.]
            .map(|step| program("RTXGI diffuse filter", &[include_str!("filter.wgsl")], None, &[("STEP", step)]));
        if !materials.is_valid() || filter.iter().any(|p| !p.is_valid()) {
            return Err("RTXGI shading pipelines unavailable");
        }
        Ok(Self { sharc, reconstruct, materials, filter })
    }
}

struct HitTable {
    scene: RayScene,
    buffer: Buffer,
}

impl HitTable {
    fn new(gpu: &Gpu, scene: &RayScene, cache: &HashMap<Key, Entry>, meshes: &[RayMesh]) -> Option<Self> {
        // Store normals once per mesh. A tiny table indexed by TLAS order
        // selects them even when the original instance numbers are sparse.
        let mut data = vec![0u32; meshes.len().next_multiple_of(2)];
        let mut offsets = HashMap::with_capacity(cache.len());
        for entry in cache.values() {
            let State::Ready(mesh, attributes) = &entry.state else { continue };
            let words = attributes.faces.len() * 2 + attributes.uv.len() * 3;
            let end = data.len().checked_add(words.next_multiple_of(2))?;
            if (end as u64) * 4 > gpu.device.limits().max_storage_buffer_binding_size {
                return None;
            }
            offsets.insert(mesh, (data.len() / 2) as u32);
            data.extend_from_slice(bytemuck::cast_slice(&attributes.faces));
            data.extend_from_slice(bytemuck::cast_slice(&attributes.uv));
            data.resize(end, 0);
        }
        for (i, mesh) in meshes.iter().enumerate() {
            data[i] = *offsets.get(mesh)?;
        }
        let bytes = bytemuck::cast_slice(&data);
        let buffer = storage_buffer(gpu, "Ray hit attributes", bytes.len() as u64);
        gpu.queue.write_buffer(&buffer, 0, bytes);
        Some(Self { scene: scene.clone(), buffer })
    }
}

pub(crate) struct Indirect {
    support: Option<Result<(), &'static str>>,
    programs: Late<Result<Programs, &'static str>>,
    hits: Option<HitTable>,
    views: Vec<Option<View>>,
}

impl Default for Indirect {
    fn default() -> Self {
        Self { support: None, programs: Late::beside(true), hits: None, views: Vec::new() }
    }
}

impl Indirect {
    pub(super) fn reason(&mut self, gpu: &Gpu) -> Option<&'static str> {
        let support = *self.support.get_or_insert_with(|| gpu.device.rtxgi_support());
        support.err().or_else(|| self.programs.made().and_then(|p| p.as_ref().err().copied()))
    }

    pub(super) fn release(&mut self) {
        self.hits = None;
        self.views.clear();
    }

    pub fn is_making(&self) -> bool {
        self.programs.is_making()
    }

    pub(super) fn prepare(
        &mut self,
        gpu: &Gpu,
        world: &RenderWorld3D,
        scene: &RayScene,
        cache: &HashMap<Key, Entry>,
        meshes: &[RayMesh],
        stats: &mut RayStats3D,
    ) {
        // During the initial stream the TLAS can change every frame. Avoid
        // re-uploading all attributes and clearing the cache for each batch.
        if stats.pending > 0 && self.hits.is_none() {
            stats.gi_fallback = Some("Waiting for ray geometry");
            return;
        }
        self.views.resize_with(world.views.len(), || None);
        for (slot, view) in self.views.iter_mut().zip(&world.views) {
            if !view.settings.rays.rtxgi || view.settings.rays.cache_entries() == 0 {
                *slot = None;
            }
        }
        if self.hits.as_ref().is_none_or(|h| h.scene != *scene) {
            self.hits = HitTable::new(gpu, scene, cache, meshes);
            if self.hits.is_none() {
                self.views.clear();
                stats.gi_fallback = Some("Ray hit table exceeds the device binding limit");
                return;
            }
        }
        stats.gi_bytes = self.hits.as_ref().unwrap().buffer.size();
        stats.gi_fallback = match self.programs.get(gpu, Programs::make) {
            None => Some("Preparing RTXGI pipelines"),
            Some(Err(why)) => Some(*why),
            Some(Ok(_)) => None,
        };
    }

    /// Keep probe bindings separate. Captures and participants such as fog
    /// must never sample the screen history of a different camera.
    pub fn images(&self, ctx: &FrameContext<'_>) -> Option<(&[TextureView; 2], usize)> {
        if ctx.targets.capture || !ctx.view.settings.rays.rtxgi {
            return None;
        }
        let v = self.views.get(ctx.view_index)?.as_ref()?;
        Some((&v.screen.light, v.screen.now))
    }

    fn record(&mut self, ctx: &mut FrameContext<'_>, stats: &mut RayStats3D) {
        let options = ctx.view.settings.rays;
        let entries = options.cache_entries();
        if ctx.targets.capture || !options.rtxgi || entries == 0 {
            return;
        }
        let (Some(hits), Some(Ok(programs))) = (&self.hits, self.programs.made()) else { return };
        let Some(slot) = self.views.get_mut(ctx.view_index) else { return };
        let key = [
            ctx.scene.generation(),
            ctx.targets.generation(),
            ctx.scene.sky.generation(),
            ctx.scene.material_maps.generation(),
        ];
        let new_cache = slot.as_ref().is_none_or(|v| v.cache.entries() != entries);
        let mut reset = new_cache || ctx.view.cut;
        let scale = if options.scene_scale.is_finite() { options.scene_scale.clamp(1., 1024.) } else { 32. };
        if new_cache {
            let cache = match programs.sharc.create_cache(&ctx.gpu.device, entries) {
                Ok(cache) => cache,
                Err(why) => {
                    *slot = None;
                    stats.gi_fallback = Some(why);
                    return;
                }
            };
            let screen = Screen::new(ctx, programs, &cache, hits);
            *slot = Some(View { cache, screen, key, scale });
            horizon_core::log_info!(
                "NVIDIA RTXGI SHaRC, {} cells, {} MiB, view {}",
                entries,
                u64::from(entries) * 40 / MIB,
                ctx.view_index
            );
        }
        let view = slot.as_mut().unwrap();
        if view.key != key || view.screen.scene != hits.scene {
            view.screen = Screen::new(ctx, programs, &view.cache, hits);
            view.key = key;
            reset = true;
        }
        if view.scale != scale {
            view.scale = scale;
            reset = true;
        }
        if reset {
            view.cache.clear(&mut ctx.encoder);
        }
        let env = ctx.seen_environment();
        view.cache.prepare(
            &ctx.gpu.queue,
            RtxGiFrame {
                to_sun: (-Vec3::from_array(env.sun_direction).normalize_or_zero()).into(),
                reach: options.reach(),
                phase: ctx.frame,
                lights: ctx.scene.lamps.now(ctx.world).len() as u32,
                scale,
                ambient: env.ambient,
                history: options.history,
            },
        );
        let screen = &mut view.screen;
        let materials = ctx.encoder.compute("RTXGI material response");
        materials.set_pipeline(&programs.materials);
        materials.set_bind_group(0, &screen.materials[0], &[]);
        materials.set_bind_group(1, &screen.materials[1], &[]);
        let count = ctx.world.materials.len() as u32;
        materials.dispatch_workgroups(count.min(32768), count.div_ceil(32768), 1);
        ctx.part("gi: RTXGI materials");
        let trace = &screen.trace;
        programs.sharc.update(ctx.encoder.compute("RTXGI update"), trace);
        ctx.part("gi: RTXGI update");
        programs.sharc.resolve(ctx.encoder.compute("RTXGI resolve"), trace);
        ctx.part("gi: RTXGI resolve");
        programs.sharc.query(ctx.encoder.compute("RTXGI query"), trace);
        ctx.part("gi: RTXGI query");
        screen.record(ctx, programs, reset);
        let [w, h] = ctx.targets.size.map(u64::from);
        let samples = w.div_ceil(2) * h.div_ceil(2);
        stats.rtxgi = true;
        stats.gi_queries += samples;
        stats.gi_bytes += view.cache.size() + w * h * 24 + samples * 16 + screen.response_bytes;
        stats.gi_entries = stats.gi_entries.saturating_add(entries);
    }
}

struct View {
    cache: RtxGiCache,
    screen: Screen,
    key: [u64; 4],
    scale: f32,
}

impl RayWorld {
    pub fn record_indirect(&mut self, ctx: &mut FrameContext<'_>) {
        self.indirect.record(ctx, &mut self.stats);
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
struct Params {
    phase: u32,
    history: u32,
    reach: f32,
    max_frames: u32,
    room: [f32; 3],
    use_probes: u32,
}

struct Screen {
    scene: RayScene,
    trace: RtxGiView,
    params: Input,
    groups: [[BindGroup; 2]; 2],
    materials: [BindGroup; 2],
    response_bytes: u64,
    filters: [BindGroup; 2],
    light: [TextureView; 2],
    now: usize,
    last: Option<u32>,
}

impl Screen {
    fn new(ctx: &FrameContext<'_>, programs: &Programs, cache: &RtxGiCache, hits: &HitTable) -> Self {
        let (gpu, t, s) = (ctx.gpu, &*ctx.targets, &*ctx.scene);
        let image =
            |label, extent, format| Target::new(gpu, label, extent, 1, format, TextureUsages::STORAGE_BINDING).view;
        let samples = image("RTXGI samples", t.size.map(|x| x.div_ceil(2)), HDR_FORMAT);
        let filtered = image("RTXGI diffuse filter", t.size.map(|x| x.div_ceil(2)), HDR_FORMAT);
        // The response header is always present. Under a binding limit, excess
        // materials still provide their mean instead of indexing a missing tile.
        let capacity = s.materials.size() / size_of::<GpuMaterial>() as u64;
        let response_bytes =
            (capacity * 32 + (capacity * 1024).min(8 * MIB)).min(gpu.device.limits().max_storage_buffer_binding_size);
        let response = storage_buffer(gpu, "Diffuse response", response_bytes);
        let materials = [
            bind(
                gpu,
                "Ray material response",
                &programs.materials.get_bind_group_layout(0),
                &[(0, s.materials.as_entire_binding()), (1, response.as_entire_binding())],
            ),
            s.material_maps.bind_group(gpu, &programs.materials.get_bind_group_layout(1)),
        ];
        let trace = programs.sharc.bind(
            &gpu.device,
            cache,
            RtxGiInputs {
                view: &t.uniform,
                sky: &s.sky.light,
                scene: &hits.scene,
                depth: &t.depth.view,
                normals: &t.gb_normal.view,
                sky_map: &s.sky.sky_map,
                hits: &hits.buffer,
                instances: &s.instances,
                slots: &s.instance_materials,
                materials: &response,
                lamps: &s.lights,
                samples: &samples,
            },
        );
        let params = Input::of::<Params>(gpu);
        let buffers = [&samples, &filtered];
        let filters = [0, 1].map(|i| {
            bind(
                gpu,
                "Diffuse filter",
                &programs.filter[i].get_bind_group_layout(0),
                &[
                    (0, params.binding()),
                    (1, Image(&t.depth.view)),
                    (2, Image(&t.gb_normal.view)),
                    (3, Image(buffers[i])),
                    (4, Image(buffers[1 - i])),
                ],
            )
        });
        let light = [0, 1].map(|_| image("RTXGI incident light", t.size, HDR_FORMAT));
        let surface = [0, 1].map(|_| image("RTXGI depth and normal", t.size, TextureFormat::R32Uint));
        let layout = programs.reconstruct.get_bind_group_layout(0);
        let groups = [0, 1].map(|i| {
            [0, 1].map(|probe| {
                bind(
                    gpu,
                    "RTXGI history",
                    &layout,
                    &[
                        (0, t.uniform.as_entire_binding()),
                        (1, params.binding()),
                        (2, s.sky.light.as_entire_binding()),
                        (3, Image(&t.depth.view)),
                        (4, Image(&t.gb_normal.view)),
                        (5, Image(&t.motion.view)),
                        (6, Image(&samples)),
                        (7, Image(&light[1 - i])),
                        (8, Image(&surface[1 - i])),
                        (9, Image(&t.indirect[probe])),
                        (10, Image(&light[i])),
                        (11, Image(&surface[i])),
                    ],
                )
            })
        });
        Self {
            scene: hits.scene.clone(),
            trace,
            params,
            groups,
            light,
            materials,
            response_bytes,
            filters,
            now: 0,
            last: None,
        }
    }

    fn record(&mut self, ctx: &mut FrameContext<'_>, p: &Programs, reset: bool) {
        let current = ctx.targets.indirect_now;
        let options = ctx.view.settings.rays;
        let env = ctx.seen_environment();
        let probes = env.gi_mode.min(ctx.view.settings.gi as u32) >= crate::GiMode::Probes as u32
            && ctx.targets.indirect[current].texture().width() > 1;
        let history = !reset && self.last == Some(ctx.frame.wrapping_sub(1));
        let params = Params {
            phase: ctx.frame,
            history: history.into(),
            reach: options.reach(),
            max_frames: options.history.clamp(1, 64),
            room: env.ambient,
            use_probes: probes.into(),
        };
        ctx.give(&self.params, bytemuck::bytes_of(&params));
        self.last = Some(ctx.frame);
        self.now = 1 - self.now;
        let [width, height] = ctx.targets.size;
        let pass = ctx.encoder.compute("RTXGI diffuse filter");
        for i in 0..2 {
            pass.set_pipeline(&p.filter[i]);
            pass.set_bind_group(0, &self.filters[i], &[]);
            pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
        }
        ctx.part("gi: RTXGI filter");
        let pass = ctx.encoder.compute("RTXGI reconstruction");
        pass.set_pipeline(&p.reconstruct);
        pass.set_bind_group(0, &self.groups[self.now][current], &[]);
        let [w, h] = ctx.targets.size;
        pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
        ctx.part("gi: RTXGI reconstruction");
    }
}
