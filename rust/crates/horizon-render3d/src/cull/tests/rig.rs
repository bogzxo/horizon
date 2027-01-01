//! A device, a scene in GPU memory, and a frame made of the real culling steps with a plain raster between.

use std::collections::HashMap;
use std::sync::Arc;

use bytemuck::Pod;
use glam::{Affine3A, Mat4, Vec2, Vec3, Vec4};
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::rig::BodyZones;
use horizon_nanite::page::is_root;
use horizon_nanite::{MeshAsset, NaniteMesh, bvh_levels, gpu_mesh, rooms};
use horizon_gpu::ShaderStages;

use super::super::Cull;
use super::shapes::{detail_of, reference_cut};
use crate::frame::{ArgsStep, FRAME, FrameContext, Occlusion, Step};
use crate::pass::*;
use crate::raster::hardware::{Hardware, rig::Scene as Lists};
use crate::raster::merge::Merge;
use crate::raster::software::Software;
use crate::resources::*;
use crate::shaders::{COMMON, compose};
use crate::view::{self, ViewInputs};
use crate::stream::Stream;
use crate::{Caps3D, HardwareRaster, MeshHandle, PageJobs, RenderWorld3D, SoftwareRaster, View3D};

pub struct Device {
    pub name: String,
    pub gpu: Gpu,
}

/// The adapters every GPU test runs on: Vulkan, DX12 with FXC, and DX12 with DXC when `HORIZON_DXC` names a
/// `dxcompiler.dll`. On macOS it is Metal alone. `HORIZON_GPU_TEST_ONLY` picks one of them by its name, and
/// `HORIZON_RASTER_TEST_BACKEND`, which other tests know too, those of `Vulkan` or `DX12`. They have the limits of core
/// WebGPU. `extra` features are taken where they exist.
pub fn devices(extra: horizon_gpu::Features) -> Vec<Device> {
    assert_eq!(std::env::var("HORIZON_GPU_TEST").as_deref(), Ok("1"), "set HORIZON_GPU_TEST=1");
    let mut wanted = if cfg!(target_os = "macos") {
        vec![("Metal", horizon_gpu::Backends::METAL, horizon_gpu::Dx12Compiler::Fxc)]
    } else {
        vec![
            ("Vulkan", horizon_gpu::Backends::VULKAN, horizon_gpu::Dx12Compiler::Fxc),
            ("DX12 with FXC", horizon_gpu::Backends::DX12, horizon_gpu::Dx12Compiler::Fxc),
        ]
    };
    if let Ok(dxc_path) = std::env::var("HORIZON_DXC") {
        wanted.push(("DX12 with DXC", horizon_gpu::Backends::DX12, horizon_gpu::Dx12Compiler::DynamicDxc { dxc_path }));
    }
    if let Ok(backend) = std::env::var("HORIZON_RASTER_TEST_BACKEND") {
        wanted.retain(|(name, ..)| name.starts_with(&backend));
        assert!(!wanted.is_empty(), "there is no {backend:?}");
    }
    if let Ok(only) = std::env::var("HORIZON_GPU_TEST_ONLY") {
        wanted.retain(|(name, ..)| *name == only);
        assert!(!wanted.is_empty(), "there is no {only:?}");
    }
    wanted
        .into_iter()
        .map(|(name, backends, compiler)| {
            let mut description = horizon_gpu::InstanceDescriptor::new_without_display_handle();
            description.backends = backends;
            description.backend_options.dx12.shader_compiler = compiler;
            let instance = horizon_gpu::Instance::new(description);
            let options = horizon_gpu::RequestAdapterOptions {
                power_preference: horizon_gpu::PowerPreference::HighPerformance,
                ..Default::default()
            };
            let adapter = pollster::block_on(instance.request_adapter(&options)).expect(name);
            let info = adapter.get_info();
            let (device, queue) = pollster::block_on(adapter.request_device(&horizon_gpu::DeviceDescriptor {
                label: Some(name),
                required_features: adapter.features() & extra,
                required_limits: horizon_gpu::Limits::default(),
                ..Default::default()
            }))
            .expect(name);
            println!("{name}: {} ({:?})", info.name, info.backend);
            Device { name: name.into(), gpu: Gpu { device, queue, caps: Caps3D::default(), inputs: Default::default(), start: Default::default() } }
        })
        .collect()
}

/// Waits until the GPU has done everything it was given. One that hangs fails the test, which would otherwise wait
/// for ever and keep others from the GPU.
pub fn wait_for(device: &horizon_gpu::Device) {
    let limit = std::time::Duration::from_secs(60);
    let done = device.poll(horizon_gpu::PollType::Wait { submission_index: None, timeout: Some(limit) });
    done.unwrap_or_else(|e| panic!("the GPU has not done its work within {limit:?}: {e}"));
}

/// Something on the card that a test wants to see.
pub enum Wanted<'a> {
    /// So many bytes, from the first number on.
    Buffer(&'a horizon_gpu::Buffer, u64, u64),
    /// One level, and the bytes of a texel.
    Texture(&'a horizon_gpu::Texture, u32, u32),
}

impl Gpu {
    /// Reads all of them and waits once. Each wait may last as long as a frame of whoever else uses the card.
    /// Textures come without the padding between their rows.
    pub fn read_all(&self, wanted: &[Wanted]) -> Vec<Vec<u8>> {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let copies: Vec<_> = wanted.iter().map(|wanted| self.copy(&mut encoder, wanted)).collect();
        self.queue.submit([encoder.finish()]);
        for (staging, ..) in &copies {
            staging.slice(..).map_async(horizon_gpu::MapMode::Read, |r| r.unwrap());
        }
        wait_for(&self.device);
        let bytes = |(staging, row, padded): (horizon_gpu::Buffer, usize, usize)| {
            let view = staging.slice(..).get_mapped_range().unwrap();
            // Row by row, as the tests aren't optimised and an image has millions of bytes.
            let mut bytes = Vec::with_capacity(view.len() / padded * row);
            view.chunks_exact(padded).for_each(|padded| bytes.extend_from_slice(&padded[..row]));
            bytes
        };
        copies.into_iter().map(bytes).collect()
    }

    /// A copy the CPU can read, the bytes of its rows, and those with their padding.
    fn copy(&self, encoder: &mut horizon_gpu::CommandEncoder, wanted: &Wanted) -> (horizon_gpu::Buffer, usize, usize) {
        let staging = |bytes: u64| {
            self.device.create_buffer(&horizon_gpu::BufferDescriptor {
                label: Some("read back"),
                size: bytes,
                usage: horizon_gpu::BufferUsages::MAP_READ | horizon_gpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        match *wanted {
            Wanted::Buffer(buffer, first, bytes) => {
                let staging = staging(bytes);
                encoder.copy_buffer_to_buffer(buffer, first, &staging, 0, bytes);
                (staging, bytes as usize, bytes as usize)
            }
            Wanted::Texture(texture, mip, texel) => {
                let [width, height] = [texture.width(), texture.height()].map(|v| (v >> mip).max(1));
                let row = (width * texel).next_multiple_of(256);
                let staging = staging(u64::from(row * height));
                encoder.copy_texture_to_buffer(
                    horizon_gpu::TexelCopyTextureInfo { mip_level: mip, ..texture.as_image_copy() },
                    horizon_gpu::TexelCopyBufferInfo {
                        buffer: &staging,
                        layout: horizon_gpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(row),
                            rows_per_image: None,
                        },
                    },
                    horizon_gpu::Extent3d { width, height, depth_or_array_layers: 1 },
                );
                (staging, (width * texel) as usize, row as usize)
            }
        }
    }

    /// `count` elements of a buffer, from element `first` on.
    pub fn read<T: Pod>(&self, buffer: &horizon_gpu::Buffer, first: u64, count: u64) -> Vec<T> {
        if count == 0 {
            return vec![];
        }
        let size = size_of::<T>() as u64;
        bytemuck::pod_collect_to_vec(&self.read_all(&[Wanted::Buffer(buffer, first * size, count * size)])[0])
    }

    /// One level of a texture.
    pub fn read_texture<T: Pod>(&self, texture: &horizon_gpu::Texture, mip: u32) -> Vec<T> {
        bytemuck::pod_collect_to_vec(&self.read_all(&[Wanted::Texture(texture, mip, size_of::<T>() as u32)])[0])
    }
}

const V: ShaderStages = ShaderStages::VERTEX;
const RASTER: PassDesc = PassDesc {
    entry: "vs",
    also: &["fs"],
    kind: PassKind::IndirectDraw,
    max_storage: 7,
    shader: &[COMMON, include_str!("raster.wgsl")],
    groups: &[
        &[uniform::<GpuView>(0, V), uniform_offset::<[u32; 4]>(1, V)],
        &[storage(0, V), storage(1, V), storage(2, V), storage(3, V), storage(4, V), storage(5, V), storage(6, V)],
    ],
};

struct Raster {
    /// Opaque and masked.
    pipelines: [horizon_gpu::RenderPipeline; 2],
    layouts: Vec<horizon_gpu::BindGroupLayout>,
    /// Bin and pass of the four draws.
    draws: horizon_gpu::Buffer,
}

impl Raster {
    fn new(gpu: &Gpu) -> Self {
        let layouts = RASTER.bind_group_layouts(&gpu.device);
        let layout = RASTER.pipeline_layout(&gpu.device, &layouts);
        let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some("test raster"),
            source: horizon_gpu::ShaderSource::Wgsl(compose(RASTER.shader).into()),
        });
        let pipelines = [Some(horizon_gpu::Face::Back), None].map(|cull_mode| {
            gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
                label: Some("test raster"),
                layout: Some(&layout),
                vertex: horizon_gpu::VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: horizon_gpu::PrimitiveState { cull_mode, ..Default::default() },
                depth_stencil: Some(horizon_gpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(horizon_gpu::CompareFunction::Greater),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(horizon_gpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(VISIBILITY_FORMAT.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        });
        let draws = uniform_buffer(gpu, "test draws", 1024);
        for (i, draw) in [[BIN_OPAQUE, 0], [BIN_MASKED, 0], [BIN_OPAQUE, 1], [BIN_MASKED, 1]].iter().enumerate() {
            gpu.queue.write_buffer(&draws, i as u64 * 256, bytemuck::cast_slice(draw));
        }
        Self { pipelines, layouts, draws }
    }

    fn groups(&self, gpu: &Gpu, scene: &SceneResources, targets: &ViewResources, lists: [&horizon_gpu::Buffer; 3]) -> [horizon_gpu::BindGroup; 2] {
        let draw = horizon_gpu::BufferBinding { buffer: &self.draws, offset: 0, size: horizon_gpu::BufferSize::new(16) };
        let view = [targets.uniform.as_entire_binding(), horizon_gpu::BindingResource::Buffer(draw)];
        let [visible, list, counters] = lists;
        let buffers = [&scene.instances, &scene.headers, &scene.page_table, &scene.geometry_heap, visible, list, counters];
        let group = |layout, resources: Vec<horizon_gpu::BindingResource<'_>>| {
            let entries: Vec<_> = (0..)
                .zip(resources)
                .map(|(binding, resource)| horizon_gpu::BindGroupEntry { binding, resource })
                .collect();
            gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor { label: None, layout, entries: &entries })
        };
        let buffers = buffers.iter().map(|b| b.as_entire_binding()).collect();
        [group(&self.layouts[0], view.into()), group(&self.layouts[1], buffers)]
    }
}

fn render_pass<'e>(encoder: &'e mut horizon_gpu::CommandEncoder, targets: &ViewResources, clear: bool) -> horizon_gpu::RenderPass<'e> {
    let color = if clear { horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT) } else { horizon_gpu::LoadOp::Load };
    let depth = if clear { horizon_gpu::LoadOp::Clear(0.0) } else { horizon_gpu::LoadOp::Load };
    encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
        label: Some("test raster"),
        color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
            view: &targets.visibility.view,
            depth_slice: None,
            resolve_target: None,
            ops: horizon_gpu::Operations { load: color, store: horizon_gpu::StoreOp::Store },
        })],
        depth_stencil_attachment: Some(horizon_gpu::RenderPassDepthStencilAttachment {
            view: &targets.depth.view,
            depth_ops: Some(horizon_gpu::Operations { load: depth, store: horizon_gpu::StoreOp::Store }),
            stencil_ops: None,
        }),
        ..Default::default()
    })
}

/// The mesh as the stream has it in its tables: the coarsest level is a page of its own behind the others.
fn with_shared_page(mesh: &NaniteMesh) -> NaniteMesh {
    let mut mesh = mesh.clone();
    let (start, mut words) = mesh.coarsest().map(|c| (c.start, c.words.to_vec())).expect("it lies in one page");
    let last = mesh.pages.len() as u32;
    for root in mesh.clusters.iter_mut().filter(|c| is_root(c)) {
        (root.page, root.data_offset) = (last, root.data_offset - start);
    }
    words.resize(PAGE_WORDS as usize, 0);
    mesh.page_data.extend(words);
    mesh.pages.push(HMeshPage { first_parent: 0, parent_count: 0, ..mesh.pages[0] });
    mesh
}

/// Which pages of a mesh are in memory.
pub type Residency<'a> = &'a dyn Fn(u32) -> bool;

pub struct Registered {
    pub mesh: NaniteMesh,
    pub gpu: GpuMesh,
    resident: Vec<bool>,
}

/// The size, the previous camera and the jitter of one view, as `Render3D` keeps them.
struct Kept {
    targets: ViewResources,
    camera: crate::Camera,
    jitter: Vec2,
}

pub struct Rig {
    pub name: String,
    pub gpu: Gpu,
    pub scene: SceneResources,
    pub cull: Cull,
    pub world: RenderWorld3D,
    pub meshes: Vec<Registered>,
    raster: Raster,
    /// The renderer's own raster. When it is there, frames are drawn with it and not with the plain one.
    pub real: Option<Hardware>,
    /// Both with `real` only. Without them nothing draws the software bin.
    pub real_software: Option<(Software, Merge, SoftwareRaster)>,
    /// With it, the meshes are streamed: every frame takes in what was read, and says what it would have liked.
    pub stream: Option<(Stream, Arc<dyn PageJobs>)>,
    /// With `stream` only: the page table of the last frame.
    pub slots: Vec<u32>,
    /// With `stream` only: the view of the last frame with its counters and its image, which were read together with the
    /// page table.
    seen: Option<(usize, Vec<u32>, Image)>,
    views: HashMap<usize, Kept>,
    reference: Option<ViewResources>,
    reference_lists: [horizon_gpu::Buffer; 3],
    generations: u64,
    pub frame: u32,
    levels: u32,
    pub software: f32,
    /// Without the jitter.
    pub steady: bool,
    /// The jitter starts again after this many frames.
    pub period: u32,
    pub hardware: HardwareRaster,
    /// Changes the uniform after `gpu_view` has made it.
    pub adjust: Option<fn(&mut GpuView)>,
    /// With timestamps: one before the first step and one after each.
    pub times: Option<horizon_gpu::QuerySet>,
}

/// Depth bits and ids.
#[derive(Clone)]
pub struct Image {
    pub size: [u32; 2],
    pub depth: Vec<u32>,
    pub ids: Vec<[u32; 2]>,
}

impl Image {
    fn wanted(targets: &ViewResources) -> [Wanted<'_>; 2] {
        [Wanted::Texture(&targets.depth.texture, 0, 4), Wanted::Texture(&targets.visibility.texture, 0, 8)]
    }

    fn read(size: [u32; 2], bytes: &[Vec<u8>]) -> Self {
        let [depth, ids] = bytes else { panic!("depth and ids") };
        Self { size, depth: bytemuck::pod_collect_to_vec(depth), ids: bytemuck::pod_collect_to_vec(ids) }
    }

    /// Whether both have the same numbers in every pixel. Compares bytes, and so all at once.
    pub fn is_same(&self, other: &Self) -> bool {
        self.has_depth_of(other) && bytemuck::cast_slice::<_, u8>(&self.ids) == bytemuck::cast_slice::<_, u8>(&other.ids)
    }

    pub fn has_depth_of(&self, other: &Self) -> bool {
        bytemuck::cast_slice::<_, u8>(&self.depth) == bytemuck::cast_slice::<_, u8>(&other.depth)
    }
}

impl Rig {
    pub fn new(device: Device, meshes: Vec<(NaniteMesh, Residency<'_>)>, instances: Vec<GpuInstance>) -> Self {
        let Device { name, gpu } = device;
        let total = |count: fn(&NaniteMesh) -> usize| meshes.iter().map(|m| count(&m.0)).sum::<usize>().max(1) as u32;
        let capacity = Capacity {
            instances: (instances.len() as u32).max(1),
            meshes: meshes.len() as u32,
            headers: total(|m| m.clusters.len() + m.rig.as_ref().map_or(0, |rig| rooms::headers_of(&rig.rooms))),
            bvh_nodes: total(|m| m.bvh.len()),
            heap_pages: total(|m| m.pages.len()),
            virtual_pages: total(|m| m.pages.len()),
            instance_materials: 1,
            materials: 1,
        };
        let scene = SceneResources::new(&gpu, capacity);
        let (mut clusters, mut nodes, mut records) = (vec![], vec![], vec![]);
        let (mut slots, mut heap) = (vec![], vec![]);
        let mut levels = 0;
        let mut registered = vec![];
        for (mesh, resident) in meshes {
            let record = gpu_mesh(&mesh.header, clusters.len() as u32, nodes.len() as u32);
            let page_base = slots.len() as u32;
            let mut own: Vec<_> = mesh
                .clusters
                .iter()
                .map(|c| GpuClusterHeader {
                    page: c.page + page_base,
                    child_page: if c.child_page == NONE { NONE } else { c.child_page + page_base },
                    ..*c
                })
                .collect();
            if let Some(rig) = &mesh.rig {
                rooms::append(&mut own, clusters.len() as u32, &rig.rooms);
            }
            clusters.extend(own);
            nodes.extend_from_slice(&mesh.bvh);
            let resident: Vec<_> = (0..mesh.pages.len() as u32).map(resident).collect();
            slots.extend((page_base..).zip(&resident).map(|(slot, r)| if *r { slot * PAGE_WORDS } else { NONE }));
            heap.extend_from_slice(&mesh.page_data);
            levels = levels.max(bvh_levels(&mesh.bvh));
            records.push(record);
            registered.push(Registered { mesh, gpu: record, resident });
        }
        let write = |buffer, bytes: &[u8]| gpu.queue.write_buffer(buffer, 0, bytes);
        write(&scene.headers, bytemuck::cast_slice(&clusters));
        write(&scene.bvh_nodes, bytemuck::cast_slice(&nodes));
        write(&scene.meshes, bytemuck::cast_slice(&records));
        write(&scene.page_table, bytemuck::cast_slice(&slots));
        write(&scene.geometry_heap, bytemuck::cast_slice(&heap));
        let list = |label, bytes| storage_buffer(&gpu, label, bytes);
        Self {
            cull: Cull::new(&gpu),
            raster: Raster::new(&gpu),
            real: None,
            real_software: None,
            stream: None,
            slots: vec![],
            seen: None,
            reference_lists: [
                list("reference clusters", u64::from(VISIBLE_CAP) * 8),
                list("reference list", u64::from(VISIBLE_CAP) * 12),
                list("reference counters", 256),
            ],
            name,
            gpu,
            scene,
            world: RenderWorld3D { instances, ..Default::default() },
            meshes: registered,
            views: HashMap::new(),
            reference: None,
            generations: 0,
            frame: 0,
            levels,
            software: 0.0,
            hardware: HardwareRaster::VertexPulling,
            steady: false,
            period: u32::MAX,
            adjust: None,
            times: None,
        }
    }

    /// Nothing is in memory at first, and the renderer's own streaming brings the pages. The meshes in `Self::meshes`
    /// have one page more, see [`with_shared_page`].
    pub fn streaming(device: Device, meshes: &[NaniteMesh], instances: Vec<GpuInstance>, heap_pages: u32, jobs: Arc<dyn PageJobs>) -> Self {
        let absent: Residency<'_> = &|_| false;
        let mut rig = Self::new(device, meshes.iter().map(|mesh| (with_shared_page(mesh), absent)).collect(), instances);
        rig.scene = SceneResources::new(&rig.gpu, Capacity { heap_pages, ..rig.scene.capacity });
        rig.world.meshes = (0..).zip(meshes).map(|(i, mesh)| (MeshHandle(i), Arc::new(mesh.clone()) as _)).collect();
        let mut stream = Stream::new(&rig.gpu);
        // The heap keeps the size the test asks for.
        stream.reserve = 0;
        rig.stream = Some((stream, jobs));
        rig
    }

    /// Reads what the stream has put into the buffers, so that the reference draws the same pages, and with it all that
    /// there is to see of the frame.
    fn follow_stream(&mut self, index: usize) {
        let targets = &self.views[&index].targets;
        let [depth, ids] = Image::wanted(targets);
        let pages = u64::from(self.scene.capacity.virtual_pages) * 4;
        let meshes = (self.meshes.len() * size_of::<GpuMesh>()) as u64;
        let read = self.gpu.read_all(&[
            Wanted::Buffer(&self.scene.page_table, 0, pages),
            Wanted::Buffer(&self.scene.meshes, 0, meshes),
            Wanted::Buffer(&self.scene.counters, 0, u64::from(COUNTER_WORDS) * 4),
            depth,
            ids,
        ]);
        let image = Image::read(targets.size, &read[3..]);
        self.slots = bytemuck::pod_collect_to_vec(&read[0]);
        let records: Vec<GpuMesh> = bytemuck::pod_collect_to_vec(&read[1]);
        self.seen = Some((index, bytemuck::pod_collect_to_vec(&read[2]), image));
        let mut slots = self.slots.iter();
        for (mesh, record) in self.meshes.iter_mut().zip(records) {
            mesh.gpu = record;
            // Node 0 belongs to no mesh, so a record that names it hasn't been written yet.
            let shown = record.bvh_base != 0;
            mesh.resident.iter_mut().zip(&mut slots).for_each(|(resident, slot)| *resident = shown && *slot != NONE);
        }
    }

    /// Makes room for more instances than the rig was made with.
    pub fn reserve(&mut self, instances: u32) {
        self.scene.capacity.instances = instances;
        self.scene.instances =
            storage_buffer(&self.gpu, "instances", u64::from(instances) * size_of::<GpuInstance>() as u64);
        self.scene.changed();
    }

    fn next_generation(&mut self) -> u64 {
        self.generations += 1 << 32;
        self.generations
    }

    /// Culls and draws one view as a frame would, and leaves its image in the view's targets. The last
    /// camera and last transforms are filled in here. A new size starts without an HZB, as in `Render3D`.
    pub fn draw(&mut self, index: usize, mut view: View3D) -> GpuView {
        self.seen = None;
        let size = view::render_size(&view);
        let kept = self.views.get(&index).is_some_and(|k| k.targets.size == size);
        if !kept {
            let generation = self.next_generation();
            let targets = ViewResources::new(&self.gpu, size, generation);
            let (camera, jitter) = self.views.get(&index).map_or((view.camera, Vec2::ZERO), |k| (k.camera, k.jitter));
            self.views.insert(index, Kept { targets, camera, jitter });
        }
        if let Some((stream, jobs)) = &mut self.stream {
            stream.prepare(&self.gpu, &mut self.scene, &self.world, jobs);
            self.world.meshes.clear();
            self.levels = stream.bvh_levels();
        }
        let state = self.views.get_mut(&index).unwrap();
        self.frame += 1;
        // A different place inside the pixel in every frame, like the one for TAA.
        let offset = |base: f32| ((self.frame % self.period) as f32 * base).fract() - 0.5;
        let jitter = Vec2::new(offset(0.754_877_7) * 2.0 / size[0] as f32, offset(0.569_840_3) * 2.0 / size[1] as f32);
        let jitter = if self.steady { Vec2::ZERO } else { jitter };
        view.previous = state.camera;
        let inputs = ViewInputs {
            frame: self.frame,
            instance_count: self.world.instances.len() as u32,
            page_capacity: self.scene.capacity.virtual_pages,
            size,
            jitter,
            previous_jitter: state.jitter,
            hzb_valid: kept,
            sw_max_px: self.software,
        };
        let mut uniform = view::gpu_view(&view, &inputs);
        // The renderer adds this one, and plants close by are drawn finer for it.
        uniform.weather.reserved[2] = uniform.lod_scale * view.settings.threshold_px / crate::renderer::near_limit(uniform.detail[1]);
        if let Some(adjust) = self.adjust {
            adjust(&mut uniform);
        }
        (state.camera, state.jitter) = (view.camera, jitter);
        self.gpu.queue.write_buffer(&state.targets.uniform, 0, bytemuck::bytes_of(&uniform));
        self.gpu.queue.write_buffer(&self.scene.instances, 0, bytemuck::cast_slice(&self.world.instances));
        if self.world.views.len() <= index {
            self.world.views.resize(index + 1, view.clone());
        }

        let lists = [&self.scene.visible_clusters, &self.scene.raster_list, &self.scene.counters];
        let [view_group, scene_group] = self.raster.groups(&self.gpu, &self.scene, &state.targets, lists);
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        if let Some(times) = &self.times {
            encoder.write_timestamp(times, 0);
        }
        let streams = self.stream.is_some();
        let steps = FRAME.iter().take_while(|step| **step != Step::ShadowPages).chain(&[Step::ReadBack]);
        let steps = steps.filter(|step| streams || !matches!(step, Step::StreamUpload | Step::ReadBack));
        for (at, step) in (1u32..).zip(steps) {
            let mut ctx = FrameContext {
                gpu: &self.gpu,
                encoder: crate::frame::Commands::new(&self.gpu, &mut encoder),
                scene: &mut self.scene,
                targets: &mut state.targets,
                world: &self.world,
                view: &view,
                view_index: index,
                frame: self.frame,
                bvh_levels: self.levels,
                hardware: self.hardware,
                software: self.real_software.as_ref().map_or(SoftwareRaster::Off, |(.., tier)| *tier),
            };
            match *step {
                Step::StreamUpload => self.stream.as_mut().unwrap().0.upload(&mut ctx),
                Step::ReadBack => self.stream.as_mut().unwrap().0.read_back(&mut ctx),
                Step::Tracks => {}
                Step::ResetArguments => self.cull.reset(&mut ctx),
                Step::InstanceCull(pass) => self.cull.instances(&mut ctx, pass),
                Step::NodeCull(pass) => self.cull.nodes(&mut ctx, pass),
                Step::MakeArgs(step) => self.cull.make_args(&mut ctx, step),
                Step::ClusterCull(pass) => self.cull.clusters(&mut ctx, pass),
                Step::Hzb(pass) => self.cull.hzb(&mut ctx, pass),
                Step::HardwareRaster(pass) if self.real.is_some() => self.real.as_mut().unwrap().record(&mut ctx, pass),
                Step::HardwareRaster(pass) => {
                    let first = pass == Occlusion::First;
                    let mut render = render_pass(&mut ctx.encoder, ctx.targets, first);
                    if self.hardware == HardwareRaster::VertexPulling {
                        for bin in 0..2 {
                            let draw = pass as u32 * 2 + bin;
                            render.set_pipeline(&self.raster.pipelines[bin as usize]);
                            render.set_bind_group(0, &view_group, &[draw * 256]);
                            render.set_bind_group(1, &scene_group, &[]);
                            render.draw_indirect(&ctx.scene.frame_args, 64 + u64::from(draw) * 16);
                        }
                    }
                }
                Step::SoftwareRaster(pass) => {
                    if let Some((software, ..)) = &mut self.real_software {
                        software.record(&mut ctx, pass);
                    }
                }
                Step::MergeSoftware(pass) => {
                    if let Some((software, merge, _)) = &mut self.real_software {
                        merge.record(&mut ctx, pass, software);
                    }
                }
                other => panic!("{other:?} is not a step of culling"),
            }
            drop(ctx);
            if let Some(times) = &self.times {
                encoder.write_timestamp(times, at);
            }
        }
        self.gpu.queue.submit([encoder.finish()]);
        if streams {
            self.follow_stream(index);
        }
        uniform
    }

    /// The simulation goes on: what was drawn becomes the last transform. Call it after all views.
    pub fn end_frame(&mut self) {
        for i in &mut self.world.instances {
            i.prev_world = i.world;
        }
    }

    pub fn targets(&self, index: usize) -> &ViewResources {
        &self.views[&index].targets
    }

    fn image_of(&self, targets: &ViewResources) -> Image {
        Image::read(targets.size, &self.gpu.read_all(&Image::wanted(targets)))
    }

    pub fn image(&self, index: usize) -> Image {
        match &self.seen {
            Some((view, _, image)) if *view == index => image.clone(),
            _ => self.image_of(self.targets(index)),
        }
    }

    /// The clusters the reference draws for one instance, by their global numbers.
    pub fn expected(&self, uniform: &GpuView, instance: &GpuInstance) -> Vec<u32> {
        let Registered { mesh, gpu, resident } = &self.meshes[instance.mesh as usize];
        let camera = local_point(instance, uniform.camera_pos.into());
        let ortho = uniform.flags & VIEW_ORTHO != 0;
        assert!(!ortho || uniform.lod_scale > 1e6, "the reference has no orthographic error, so ask for the leaves");
        let near = uniform.near / instance.max_scale;
        if instance.pose != 0 {
            // Errors that grow with the bones, and the distance of the whole or that of the bones of a group. It is taken in the
            // world, because the space of a mesh that is squashed has other distances.
            let head = self.world.instances[instance.pose as usize];
            let [[x, y, z, radius], [.., stretch], [cover_low, cover_middle, _, cover_high]] = head.world;
            let middle = Vec4::new(x, y, z, 1.0);
            let middle = Vec3::from(instance.world.map(|row| Vec4::from(row).dot(middle)));
            let away = middle.distance(uniform.camera_pos.into()) / instance.max_scale;
            let of_all = (away - radius).max(near);
            let [scale, falloff] = detail_of(uniform, instance);
            let to_world = |rows: [[f32; 4]; 3]| Mat4::from_cols_array_2d(&[rows[0], rows[1], rows[2], [0.0, 0.0, 0.0, 1.0]]).transpose();
            let bones: Vec<_> = self.world.instances[instance.pose as usize + 1..][..=head.user as usize]
                .iter()
                .map(|bone| Affine3A::from_mat4(to_world(bone.world)))
                .collect();
            let table = mesh.rig.as_ref().filter(|_| !ortho && crate::trial::POSE_ROOMS.get() >= 2.0).map_or(&[][..], |rig| &rig.rooms);
            let world = to_world(instance.world);
            let refined = |cluster: u32, list: rooms::List, error: f32| {
                let away = rooms::distance(table, cluster as usize, list, &bones, world, uniform.camera_pos.into());
                let nearest = of_all.max(away / instance.max_scale);
                error * scale * stretch > nearest * (nearest * falloff).max(1.0)
            };
            let covered = BodyZones::from_words([cover_low, cover_middle, cover_high]);
            let rooms = mesh.rig.as_ref().map_or(&[][..], |rig| &rig.rooms);
            // The cooked mesh has no `CLUSTER_ROOMS`. Only the copy that is uploaded gets it, for each cluster with bones.
            let is_covered = |cluster: u32| {
                let has_bones = mesh.clusters[cluster as usize].layout_bits & CLUSTER_BONES != 0;
                let zones = rooms::zones_of(rooms, cluster as usize);
                has_bones && !zones.is_empty() && zones.are_in(covered)
            };
            let cut = mesh.cut_by(&refined, &|page| resident[page as usize]);
            return cut.into_iter().filter(|c| !is_covered(*c)).map(|c| c + gpu.cluster_base).collect();
        }
        let cut = reference_cut(mesh, camera, near, detail_of(uniform, instance), &|page| resident[page as usize]);
        cut.into_iter().map(|c| c + gpu.cluster_base).collect()
    }

    /// Makes targets for images that are compared with a view's.
    fn prepare_reference(&mut self, uniform: &GpuView) {
        let size = [uniform.viewport[0] as u32, uniform.viewport[1] as u32];
        if self.reference.as_ref().is_none_or(|r| r.size != size) {
            let generation = self.next_generation();
            self.reference = Some(ViewResources::new(&self.gpu, size, generation));
        }
        let targets = self.reference.as_ref().unwrap();
        self.gpu.queue.write_buffer(&targets.uniform, 0, bytemuck::bytes_of(uniform));
    }

    /// The CPU's cut of every instance with no culling of any kind, and the entries of the two bins.
    pub fn reference_clusters(&self, uniform: &GpuView) -> (Vec<GpuVisibleCluster>, [Vec<u32>; 2]) {
        let mut clusters = vec![];
        let mut bins = [vec![], vec![]];
        for (at, instance) in (0u32..).zip(&self.world.instances) {
            if instance.flags & INSTANCE_VISIBLE == 0 {
                continue;
            }
            let base = self.meshes[instance.mesh as usize].gpu.cluster_base;
            for cluster in self.expected(uniform, instance) {
                let header = &self.meshes[instance.mesh as usize].mesh.clusters[(cluster - base) as usize];
                let masked = header.layout_bits & CLUSTER_MASKED != 0 || instance.flags & INSTANCE_FORCE_MASKED != 0;
                bins[usize::from(masked)].push(clusters.len() as u32);
                clusters.push(GpuVisibleCluster { instance: at, cluster });
            }
        }
        (clusters, bins)
    }

    /// Draws lists the CPU has filled with the renderer's own raster, both passes. They take the place of
    /// those culling has made, until the next frame.
    pub fn draw_lists(&mut self, uniform: &GpuView, lists: &Lists) -> Image {
        self.seen = None;
        self.prepare_reference(uniform);
        let queue = &self.gpu.queue;
        let args = lists.frame_args(self.hardware);
        queue.write_buffer(&self.scene.visible_clusters, 0, bytemuck::cast_slice(&lists.visible));
        for (bin, entries) in (0u64..).zip(&lists.lists) {
            queue.write_buffer(&self.scene.raster_list, bin * u64::from(VISIBLE_CAP) * 4, bytemuck::cast_slice(entries));
        }
        queue.write_buffer(&self.scene.counters, 0, bytemuck::cast_slice(&lists.counters()));
        queue.write_buffer(&self.scene.frame_args, 0, bytemuck::bytes_of(&args));
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let targets = self.reference.as_mut().unwrap();
        for pass in [Occlusion::First, Occlusion::Second] {
            let mut ctx = FrameContext {
                gpu: &self.gpu,
                encoder: crate::frame::Commands::new(&self.gpu, &mut encoder),
                scene: &mut self.scene,
                targets,
                world: &self.world,
                view: &View3D::default(),
                // Bind groups are kept by view, and this is none of the world's.
                view_index: self.world.views.len(),
                frame: self.frame,
                bvh_levels: self.levels,
                hardware: self.hardware,
                software: SoftwareRaster::Off,
            };
            self.real.as_mut().expect("the renderer's own raster").record(&mut ctx, pass);
        }
        self.gpu.queue.submit([encoder.finish()]);
        self.image_of(self.reference.as_ref().unwrap())
    }

    /// Draws [`reference_clusters`](Self::reference_clusters) with the plain raster.
    pub fn reference(&mut self, uniform: &GpuView) -> Image {
        let (clusters, bins) = self.reference_clusters(uniform);
        self.prepare_reference(uniform);
        let targets = self.reference.as_ref().unwrap();
        let queue = &self.gpu.queue;
        let [visible, list, counters] = &self.reference_lists;
        queue.write_buffer(visible, 0, bytemuck::cast_slice(&clusters));
        for (bin, entries) in (0u64..).zip(&bins) {
            queue.write_buffer(list, bin * u64::from(VISIBLE_CAP) * 4, bytemuck::cast_slice(entries));
        }
        let [view_group, scene_group] = self.raster.groups(&self.gpu, &self.scene, targets, [visible, list, counters]);
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let mut render = render_pass(&mut encoder, targets, true);
        for (bin, entries) in bins.iter().enumerate() {
            render.set_pipeline(&self.raster.pipelines[bin]);
            render.set_bind_group(0, &view_group, &[bin as u32 * 256]);
            render.set_bind_group(1, &scene_group, &[]);
            render.draw(0..MAX_TRIANGLES * 3, 0..entries.len() as u32);
        }
        drop(render);
        self.gpu.queue.submit([encoder.finish()]);
        self.image_of(targets)
    }

    /// The arguments that the shader makes in one step from these counters, after a first view was drawn.
    pub fn args_from(&mut self, counters: &[u32], step: ArgsStep) -> GpuFrameArgs {
        self.seen = None;
        self.gpu.queue.write_buffer(&self.scene.counters, 0, bytemuck::cast_slice(counters));
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let mut ctx = FrameContext {
            gpu: &self.gpu,
            encoder: crate::frame::Commands::new(&self.gpu, &mut encoder),
            scene: &mut self.scene,
            targets: &mut self.views.get_mut(&0).expect("a view was drawn").targets,
            world: &self.world,
            view: &View3D::default(),
            view_index: 0,
            frame: self.frame,
            bvh_levels: self.levels,
            hardware: self.hardware,
            software: SoftwareRaster::Off,
        };
        self.cull.make_args(&mut ctx, step);
        drop(ctx);
        self.gpu.queue.submit([encoder.finish()]);
        self.gpu.read(&self.scene.frame_args, 0, 1)[0]
    }

    pub fn counters(&self) -> Vec<u32> {
        if let Some((_, counters, _)) = &self.seen {
            return counters.clone();
        }
        self.gpu.read(&self.scene.counters, 0, u64::from(COUNTER_WORDS))
    }

    /// Everything both passes put into the visible list.
    pub fn visible(&self) -> Vec<GpuVisibleCluster> {
        let count = self.counters()[C_VISIBLE as usize].min(VISIBLE_CAP);
        self.gpu.read(&self.scene.visible_clusters, 0, u64::from(count))
    }

    /// Draws a view, compares it with the reference and returns the counters. Every pixel must have the
    /// same depth bits. Where two surfaces have the very same depth, either may win, and the number of
    /// such pixels is returned as well.
    pub fn check(&mut self, index: usize, view: View3D, what: &str) -> (Vec<u32>, usize) {
        let uniform = self.draw(index, view);
        self.compare(index, &uniform, what)
    }

    /// The same for a view that is drawn already.
    pub fn compare(&mut self, index: usize, uniform: &GpuView, what: &str) -> (Vec<u32>, usize) {
        let counters = self.counters();
        assert_eq!(counters[C_OVERFLOW as usize], 0, "{}, {what}", self.name);
        let drawn = self.image(index);
        let expected = self.reference(uniform);
        let differ = (0..drawn.depth.len()).filter(|i| drawn.depth[*i] != expected.depth[*i]);
        if let Some(at) = differ.clone().next() {
            let place = [at as u32 % drawn.size[0], at as u32 / drawn.size[0]];
            let [is, should] = [&drawn, &expected].map(|i| (f32::from_bits(i.depth[at]), i.ids[at]));
            panic!(
                "{}, {what}: {} pixels of {:?} differ, the first at {place:?} is {is:?} and should be {should:?}",
                self.name,
                differ.count(),
                drawn.size,
            );
        }
        let ties = drawn.ids.iter().zip(&expected.ids).filter(|(a, b)| a != b).count();
        (counters, ties)
    }
}

/// A point of the world in the space of an instance's mesh.
pub fn local_point(instance: &GpuInstance, point: Vec3) -> Vec3 {
    let [x, y, z] = instance.world;
    let world = Mat4::from_cols_array_2d(&[x, y, z, [0.0, 0.0, 0.0, 1.0]]).transpose();
    world.as_dmat4().inverse().transform_point3(point.as_dvec3()).as_vec3()
}
