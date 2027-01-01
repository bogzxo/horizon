//! A device, a scene in GPU memory, and a frame of the real passes up to the shadow pages.

use std::f32::consts::FRAC_PI_4;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Quat, Vec2, Vec3};
use horizon_nanite::format::parents_of;
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::TriMesh;
use horizon_nanite::{NaniteMesh, bvh_levels, gpu_mesh, rooms};
use horizon_gpu::{BindGroupLayoutEntry, ShaderStages};

use super::super::*;
use crate::cull::Cull;
use crate::frame::{FRAME, Step};
use crate::raster::hardware::Hardware;
use crate::resources::{Capacity, ViewResources};
use crate::shaders::{COMMON, SHADOW, TYPES};
use crate::view::{self, ViewInputs, instance_rows};
use crate::{Caps3D, HardwareRaster, Settings3D, SoftwareRaster};

pub const BACKENDS: &[&str] = if cfg!(target_os = "macos") { &["Metal"] } else { &["Vulkan", "DX12 with DXC"] };
const ONLY: &str = "HORIZON_GPU_TEST_ONLY";

/// Runs a test on every backend, each in a process of its own. DX12 takes the compiler that comes with every program for Windows, which
/// `HORIZON_DXC` names. FXC isn't supported, and in one of these tests it needs more than six minutes and 10 GB of memory.
/// `HORIZON_GPU_TEST_ONLY` picks a backend by its name, and `HORIZON_RASTER_TEST_BACKEND`, which other tests know too, those of `Vulkan`,
/// `DX12` or `Metal`.
pub fn each(test: &str, run: impl FnOnce(&'static str, Gpu)) {
    assert_eq!(std::env::var("HORIZON_GPU_TEST").as_deref(), Ok("1"), "set HORIZON_GPU_TEST=1");
    if std::env::var(ONLY).is_ok_and(|only| only.starts_with("DX12")) {
        crate::trial::begins_on(horizon_gpu::Backend::Dx12);
    }
    crate::trial::look();
    if let Ok(only) = std::env::var(ONLY) {
        let name = BACKENDS.iter().find(|b| **b == only).unwrap_or_else(|| panic!("there is no {only:?}"));
        return run(name, device(name));
    }
    let family = std::env::var("HORIZON_RASTER_TEST_BACKEND").unwrap_or_default();
    let mut backends: Vec<_> = BACKENDS.iter().filter(|b| cfg!(windows) || !b.starts_with("DX12")).collect();
    backends.retain(|b| b.starts_with(&family));
    assert!(!backends.is_empty(), "there is no {family:?}");
    let mut failed = vec![];
    for backend in backends {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([&format!("shadow::tests::{test}"), "--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .env(ONLY, backend)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        println!("{text}{}", String::from_utf8_lossy(&output.stderr));
        if !output.status.success() || !text.contains("1 passed") {
            failed.push(backend);
        }
    }
    assert!(failed.is_empty(), "{test} failed on {failed:?}");
}

pub fn device(name: &str) -> Gpu {
    let mut description = horizon_gpu::InstanceDescriptor::new_without_display_handle();
    description.backends = match name {
        "Vulkan" => horizon_gpu::Backends::VULKAN,
        "Metal" => horizon_gpu::Backends::METAL,
        _ => horizon_gpu::Backends::DX12,
    };
    if name.ends_with("DXC") {
        let path = std::path::PathBuf::from(std::env::var_os("HORIZON_DXC").expect("HORIZON_DXC names a dxcompiler.dll"));
        let path = if path.is_dir() { path.join("dxcompiler.dll") } else { path };
        let dxc_path = path.into_os_string().into_string().expect("a UTF-8 path to DXC");
        description.backend_options.dx12.shader_compiler = horizon_gpu::Dx12Compiler::DynamicDxc { dxc_path };
    }
    let instance = horizon_gpu::Instance::new(description);
    let options = horizon_gpu::RequestAdapterOptions { power_preference: horizon_gpu::PowerPreference::HighPerformance, ..Default::default() };
    let adapter = pollster::block_on(instance.request_adapter(&options)).expect(name);
    let info = adapter.get_info();
    // The limits of core WebGPU, and timestamps for the test that measures.
    let (device, queue) = pollster::block_on(adapter.request_device(&horizon_gpu::DeviceDescriptor {
        label: Some(name),
        required_features: adapter.features()
            & (horizon_gpu::Features::TIMESTAMP_QUERY | horizon_gpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS),
        required_limits: horizon_gpu::Limits::default(),
        ..Default::default()
    }))
    .expect(name);
    println!("{name}: {} ({:?})", info.name, info.backend);
    Gpu { device, queue, caps: Caps3D::default(), inputs: Default::default(), start: Default::default() }
}

pub fn read<T: Pod>(gpu: &Gpu, buffer: &horizon_gpu::Buffer, first: u64, count: u64) -> Vec<T> {
    let size = size_of::<T>() as u64;
    let staging = staging(gpu, count * size);
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(buffer, first * size, &staging, 0, count * size);
    gpu.queue.submit([encoder.finish()]);
    mapped(gpu, &staging)
}
fn staging(gpu: &Gpu, size: u64) -> horizon_gpu::Buffer {
    let usage = horizon_gpu::BufferUsages::MAP_READ | horizon_gpu::BufferUsages::COPY_DST;
    gpu.device.create_buffer(&horizon_gpu::BufferDescriptor { label: Some("read back"), size, usage, mapped_at_creation: false })
}
fn mapped<T: Pod>(gpu: &Gpu, staging: &horizon_gpu::Buffer) -> Vec<T> {
    staging.slice(..).map_async(horizon_gpu::MapMode::Read, |r| r.unwrap());
    gpu.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
    bytemuck::pod_collect_to_vec(&staging.slice(..).get_mapped_range().unwrap()[..])
}

const C: ShaderStages = ShaderStages::COMPUTE;
const PROBE_SHADER: &[&str] = &[COMMON, TYPES, SHADOW, include_str!("probe.wgsl")];
const SAMPLED: &[BindGroupLayoutEntry] = &sample_bindings(C);
const PROBE: PassDesc = PassDesc {
    entry: "cs_probe",
    also: &[],
    kind: PassKind::Compute,
    max_storage: 4,
    shader: PROBE_SHADER,
    groups: &[&[uniform::<[u32; 8]>(0, C), storage(1, C), storage_mut(2, C)], &[], &[], SAMPLED],
};
const PICTURE: PassDesc = PassDesc {
    entry: "cs_picture",
    groups: &[
        &[uniform::<[u32; 8]>(0, C)],
        &[uniform::<GpuView>(0, C), texture_depth(1, C), storage(2, C), storage_mut(3, C)],
        &[],
        SAMPLED,
    ],
    ..PROBE
};

/// A point to ask about. `light` is the number of a local light, or `NONE` for the sun.
#[derive(Clone, Copy, Debug)]
pub struct Receiver {
    pub position: Vec3,
    pub normal: Vec3,
    pub light: u32,
}

/// A wanted page and what the atlas holds for it.
#[derive(Clone, PartialEq)]
pub struct Page {
    pub number: u32,
    pub texels: Vec<f32>,
}

/// As in store.wgsl.
const O_DRAWN: u64 = 8192;
pub const S_PAIRS: usize = 284;
/// Pairs in lists of their own, see `short_pairs` and `inside_pairs` in trial.rs.
pub const S_ALONE: [usize; 3] = [655, 772, 773];
const S_UNDER_PAIRS: usize = 644;

pub struct Rig {
    pub name: &'static str,
    pub gpu: Gpu,
    pub scene: SceneResources,
    pub world: RenderWorld3D,
    /// Recorded after the views of the world, all of them in one place of a camera, as the faces of a probe are.
    pub faces: Vec<crate::View3D>,
    pub shadow: Shadow,
    /// Every frame begins with lamps asked for pages this many levels coarser, whatever the frames before it came to.
    pub lamps_coarser: Option<f32>,
    cull: Cull,
    raster: Hardware,
    targets: Vec<ViewResources>,
    pub frame: u32,
    /// Moves the image within a pixel, in eight steps, as TAA wants it.
    pub jitter: bool,
    levels: u32,
    /// Every page of geometry is in memory when this is `None`, and otherwise those it says yes to.
    page_base: Vec<u32>,
    records: Vec<GpuMesh>,
    /// How many meshes came to be drawn after the start.
    arrived: u32,
    generations: u64,
    /// Work beside the shadow pages while they are measured. With so little to do the GPU would lower its clock,
    /// which it doesn't in a game.
    busy: Option<(horizon_gpu::ComputePipeline, horizon_gpu::BindGroup)>,
}

pub fn cook(mesh: &TriMesh) -> NaniteMesh {
    horizon_nanite::cook(mesh, &Default::default(), &horizon_core::threading::WorkScheduler::new(4)).unwrap()
}

pub fn instance(mesh: u32, position: Vec3, rotation: Quat, scale: Vec3) -> GpuInstance {
    let (world, max_scale) = instance_rows(position, rotation, scale);
    let mirrored = scale.x * scale.y * scale.z < 0.0;
    let flags = INSTANCE_VISIBLE | if mirrored { INSTANCE_MIRRORED } else { 0 };
    GpuInstance { world, prev_world: world, mesh, flags, max_scale, pose: 0, ..Zeroable::zeroed() }
}

impl Rig {
    pub fn new(name: &'static str, gpu: Gpu, meshes: &[NaniteMesh], world: RenderWorld3D) -> Self {
        Self::with_bounds(name, gpu, meshes, world, false)
    }

    pub fn with_bounds(name: &'static str, gpu: Gpu, meshes: &[NaniteMesh], world: RenderWorld3D, packed: bool) -> Self {
        let total = |count: fn(&NaniteMesh) -> usize| meshes.iter().map(count).sum::<usize>().max(1) as u32;
        let capacity = Capacity {
            instances: (world.instances.len() as u32).max(1) + 8,
            meshes: meshes.len() as u32,
            headers: total(|m| m.clusters.len() + m.rig.as_ref().map_or(0, |rig| rooms::headers_of(&rig.rooms))),
            // The last one is for meshes that aren't there.
            bvh_nodes: total(|m| m.bvh.len() + 1) + 1 + if packed { total(|m| m.bvh.len() + 1) } else { 0 },
            heap_pages: total(|m| m.pages.len()),
            virtual_pages: total(|m| m.pages.len()),
            instance_materials: 8,
            materials: 8,
        };
        let mut scene = SceneResources::new(&gpu, capacity);
        // The probes here do.
        scene.finds_plants = true;
        let (mut clusters, mut nodes, mut records, mut heap, mut page_base) = (vec![], vec![], vec![], vec![], vec![]);
        let mut pages = 0;
        for mesh in meshes {
            let mut headers = std::borrow::Cow::Borrowed(mesh.clusters.as_slice());
            let moving = packed && mesh.header.flags & CLUSTER_SWAYS != 0;
            if moving {
                crate::stream::plant_bounds(mesh, headers.to_mut(), &mut nodes);
            }
            let parts = crate::stream::parts::of(mesh.header.flags, &mesh.clusters);
            nodes.extend(parts);
            let mut record = gpu_mesh(&mesh.header, clusters.len() as u32, nodes.len() as u32);
            if moving { record.flags |= 1 << 15; }
            if parts.is_some() { record.flags |= crate::stream::parts::PRESENT; }
            records.push(record);
            let of_all = |c: &GpuClusterHeader| GpuClusterHeader {
                page: c.page + pages,
                child_page: if c.child_page == NONE { NONE } else { c.child_page + pages },
                ..*c
            };
            let mut own: Vec<_> = headers.iter().map(of_all).collect();
            if let Some(rig) = &mesh.rig {
                rooms::append(&mut own, clusters.len() as u32, &rig.rooms);
            }
            clusters.extend(own);
            nodes.extend_from_slice(&mesh.bvh);
            heap.extend_from_slice(&mesh.page_data);
            page_base.push(pages);
            pages += mesh.pages.len() as u32;
        }
        nodes.push(GpuBvhNode { children: [GpuBvhChild { child: NONE, ..Zeroable::zeroed() }; 8] });
        let write = |buffer, bytes: &[u8]| gpu.queue.write_buffer(buffer, 0, bytes);
        write(&scene.headers, bytemuck::cast_slice(&clusters));
        write(&scene.bvh_nodes, bytemuck::cast_slice(&nodes));
        write(&scene.meshes, bytemuck::cast_slice(&records));
        write(&scene.page_table, bytemuck::cast_slice(&(0..pages).map(|p| p * PAGE_WORDS).collect::<Vec<_>>()));
        write(&scene.geometry_heap, bytemuck::cast_slice(&heap));
        write(&scene.materials, bytemuck::cast_slice(&[GpuMaterial { alpha_cutoff: 0.0, ..Default::default() }; 8]));
        Self {
            name,
            scene,
            world,
            faces: vec![],
            shadow: Shadow::new(&gpu),
            lamps_coarser: None,
            cull: Cull::new(&gpu),
            raster: Hardware::new(&gpu),
            targets: vec![],
            frame: 0,
            jitter: false,
            levels: meshes.iter().map(|m| bvh_levels(&m.bvh)).max().unwrap_or(1),
            page_base,
            records,
            arrived: 0,
            generations: 0,
            busy: None,
            gpu,
        }
    }

    /// Takes pages of a mesh's geometry out of memory, or puts them back.
    pub fn stream(&self, mesh: usize, pages: u32, resident: impl Fn(u32) -> bool) {
        let base = self.page_base[mesh];
        let slots: Vec<_> = (0..pages).map(|p| if resident(p) { (base + p) * PAGE_WORDS } else { NONE }).collect();
        self.gpu.queue.write_buffer(&self.scene.page_table, u64::from(base) * 4, bytemuck::cast_slice(&slots));
    }

    /// Pages of geometry that the last camera and its shadows asked for.
    pub fn asked(&self) -> Vec<u32> {
        let count: Vec<u32> = read(&self.gpu, &self.scene.counters, C_REQUESTS.into(), 1);
        let asked: Vec<[u32; 2]> = read(&self.gpu, &self.scene.requests, 0, count[0].clamp(1, REQUEST_CAP).into());
        asked.iter().take(count[0] as usize).map(|[page, _]| *page).collect()
    }

    /// Puts the pages of a mesh that the last frame asked for into memory, and before them those they depend on. `there` says
    /// which ones are. Returns how many came.
    pub fn bring(&self, mesh: usize, cooked: &NaniteMesh, there: &mut [bool]) -> usize {
        let base = self.page_base[mesh];
        let before = there.iter().filter(|t| **t).count();
        let mut next: Vec<u32> = self.asked().into_iter().filter_map(|page| page.checked_sub(base)).collect();
        while let Some(page) = next.pop() {
            if there.get(page as usize) == Some(&false) {
                there[page as usize] = true;
                next.extend(&cooked.page_parents[parents_of(&cooked.pages[page as usize])]);
            }
        }
        self.stream(mesh, there.len() as u32, |page| there[page as usize]);
        there.iter().filter(|t| **t).count() - before
    }

    /// Stamps every page of a mesh with the last frame, as a camera does that has asked for all of them in it.
    pub fn stamp(&self, mesh: usize, pages: u32) {
        let at = u64::from(self.scene.capacity.virtual_pages + self.page_base[mesh]) * 4;
        self.gpu.queue.write_buffer(&self.scene.page_table, at, bytemuck::cast_slice(&vec![self.frame; pages as usize]));
    }

    /// Leaves a mesh out, as one is whose first pages are still on their way.
    pub fn take_mesh(&self, mesh: usize) {
        self.write_record(mesh, GpuMesh { bvh_base: self.scene.capacity.bvh_nodes - 1, ..Zeroable::zeroed() });
    }

    /// The mesh is there from the next frame on. The world says nothing about it.
    pub fn give_mesh(&mut self, mesh: usize) {
        self.write_record(mesh, self.records[mesh]);
        self.arrived += 1;
    }

    fn write_record(&self, mesh: usize, record: GpuMesh) {
        let at = (mesh * size_of::<GpuMesh>()) as u64;
        self.gpu.queue.write_buffer(&self.scene.meshes, at, bytemuck::bytes_of(&record));
    }

    /// Makes room for more instances than the rig was made with, as a world that grows does.
    pub fn reserve(&mut self, instances: u32) {
        self.scene.capacity.instances = instances;
        let bytes = u64::from(instances) * size_of::<GpuInstance>() as u64;
        self.scene.instances = crate::resources::storage_buffer(&self.gpu, "instances", bytes);
        self.scene.changed();
    }

    /// Forgets every shadow, as if the game had just started.
    pub fn start_again(&mut self) {
        self.shadow = Shadow::new(&self.gpu);
    }

    /// One frame of all views of the world. `moved` of the world is emptied, as the simulation does.
    pub fn draw(&mut self) {
        self.frame += 1;
        self.gpu.queue.write_buffer(&self.scene.instances, 0, bytemuck::cast_slice(&self.world.instances));
        if let (Some(levels), Some(kit)) = (self.lamps_coarser, &self.shadow.kit) {
            self.gpu.queue.write_buffer(&kit.pool.state, S_COARSER * 4, bytemuck::bytes_of(&levels));
        }
        if !self.world.light_ids.is_empty() {
            self.scene.lamps.follow(&self.world);
        }
        self.gpu.queue.write_buffer(&self.scene.lights, 0, bytemuck::cast_slice(self.scene.lamps.now(&self.world)));
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let own = self.world.views.len();
        self.targets.truncate(own + self.faces.len());
        for (index, view) in self.world.views.iter().chain(&self.faces).enumerate() {
            let size = view::render_size(view);
            if self.targets.get(index).is_none_or(|t| t.size != size) {
                self.generations += 1 << 32;
                self.targets.truncate(index);
                self.targets.push(ViewResources::new(&self.gpu, size, self.generations));
            }
            let targets = &mut self.targets[index];
            let step = |by: u32| ((self.frame * by % 8) as f32 - 3.5) / 8.0;
            let jitter = Vec2::new(step(3) / size[0] as f32, step(5) / size[1] as f32) * 2.0;
            let inputs = ViewInputs {
                jitter: if self.jitter { jitter } else { Vec2::ZERO },
                frame: self.frame,
                instance_count: self.world.instances.len() as u32,
                page_capacity: self.scene.capacity.virtual_pages,
                size,
                ..Default::default()
            };
            let uniform = view::gpu_view(view, &inputs);
            self.gpu.queue.write_buffer(&targets.uniform, 0, bytemuck::bytes_of(&uniform));
            let mut ctx = FrameContext {
                gpu: &self.gpu,
                encoder: crate::frame::Commands::new(&self.gpu, &mut encoder),
                scene: &mut self.scene,
                targets,
                world: &self.world,
                view,
                view_index: index.min(own),
                frame: self.frame,
                bvh_levels: self.levels,
                hardware: HardwareRaster::VertexPulling,
                software: SoftwareRaster::Off,
            };
            for step in FRAME.iter().skip(1) {
                match *step {
                    Step::Tracks => {}
                    Step::ResetArguments => self.cull.reset(&mut ctx),
                    Step::InstanceCull(pass) => self.cull.instances(&mut ctx, pass),
                    Step::NodeCull(pass) => self.cull.nodes(&mut ctx, pass),
                    Step::MakeArgs(step) => self.cull.make_args(&mut ctx, step),
                    Step::ClusterCull(pass) => self.cull.clusters(&mut ctx, pass),
                    Step::Hzb(pass) => self.cull.hzb(&mut ctx, pass),
                    Step::HardwareRaster(pass) => self.raster.record(&mut ctx, pass),
                    Step::SoftwareRaster(_) | Step::MergeSoftware(_) => {}
                    Step::ShadowPages => {
                        self.shadow.record(&mut ctx, self.arrived, 0);
                        break;
                    }
                    other => panic!("{other:?} comes after the shadow pages"),
                }
            }
        }
        if let Some((pipeline, group)) = &self.busy {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(1024, 1, 1);
        }
        self.gpu.queue.submit([encoder.finish()]);
        self.world.moved.clear();
    }

    pub fn pool(&self) -> &Pool {
        &self.shadow.kit.as_ref().expect("something throws shadows").pool
    }
    pub fn state(&self) -> Vec<u32> {
        read(&self.gpu, &self.pool().state, 0, STATE_WORDS)
    }
    /// Pages drawn by the last camera of the last frame. Its lists had room for everything.
    pub fn drawn(&self) -> u32 {
        let state = self.state();
        assert_eq!(state[1], 0, "{}: a list was full", self.name);
        state[3]
    }
    /// How the last camera drew its pages: whole, over what is still, with that drawn first, and with that copied first.
    pub fn ways(&self) -> [u32; 4] {
        let entries: Vec<u32> = read(&self.gpu, &self.pool().orders, O_DRAWN, u64::from(self.drawn()).max(1));
        let mut ways = [0; 4];
        entries.iter().take(self.drawn() as usize).for_each(|entry| ways[(entry >> 12) as usize] += 1);
        ways
    }
    /// Pairs of a cluster and a page that the last camera drew.
    pub fn pairs(&self) -> u32 {
        let state = self.state();
        let usual: u32 = [S_PAIRS, S_UNDER_PAIRS].iter().map(|at| state[*at..at + 4].iter().sum::<u32>()).sum();
        usual + S_ALONE.map(|at| state[at]).iter().sum::<u32>()
    }
    /// What the last camera's pages took of the work limit: `WORK_PAGE` for each and `WORK_FAR` for a pair that reaches far.
    pub fn work(&self) -> u32 {
        let state = self.state();
        let weights = [1, 1, 3, 3];
        let pairs = |at: &usize| state[*at..at + 4].iter().zip(weights).map(|(count, weight)| count * weight).sum::<u32>();
        [S_PAIRS, S_UNDER_PAIRS].iter().map(pairs).sum::<u32>() + S_ALONE.map(|at| state[at]).iter().sum::<u32>() + 4 * self.drawn()
    }
    /// Takes the time of this many frames from now on, with one camera.
    pub fn measure(&mut self, frames: u32) {
        let desc = horizon_gpu::QuerySetDescriptor { label: None, ty: horizon_gpu::QueryType::Timestamp, count: frames * MARKS };
        self.shadow.times = Some((self.gpu.device.create_query_set(&desc), 0));
        let device = &self.gpu.device;
        self.busy.get_or_insert_with(|| {
            let source = "@group(0) @binding(0) var<storage, read_write> out: array<f32>;
                @compute @workgroup_size(64) fn busy(@builtin(global_invocation_id) id: vec3<u32>) {
                    var x = f32(id.x);
                    for (var i = 0u; i < 20000u; i++) { x = fract(x * 1.37 + 0.11); }
                    out[id.x] = x;
                }";
            let module = device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
                label: None,
                source: horizon_gpu::ShaderSource::Wgsl(source.into()),
            });
            let pipeline = device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
                label: Some("busy"),
                layout: None,
                module: &module,
                entry_point: None,
                compilation_options: Default::default(),
                cache: None,
            });
            let out = storage_buffer(&self.gpu, "busy", 65_536 * 4);
            let entries = [BindGroupEntry { binding: 0, resource: out.as_entire_binding() }];
            let layout = &pipeline.get_bind_group_layout(0);
            let group = device.create_bind_group(&horizon_gpu::BindGroupDescriptor { label: None, layout, entries: &entries });
            (pipeline, group)
        });
    }
    /// Milliseconds each of these frames took: all of it, finding the pages, finding the clusters, and drawing.
    pub fn times(&self) -> Vec<[f32; 4]> {
        let (set, count) = self.shadow.times.as_ref().unwrap();
        let usage = horizon_gpu::BufferUsages::QUERY_RESOLVE | horizon_gpu::BufferUsages::COPY_SRC;
        let desc = horizon_gpu::BufferDescriptor { label: Some("times"), size: u64::from(*count) * 8, usage, mapped_at_creation: false };
        let output = self.gpu.device.create_buffer(&desc);
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        encoder.resolve_query_set(set, 0..*count, &output, 0);
        self.gpu.queue.submit([encoder.finish()]);
        let marks: Vec<u64> = read(&self.gpu, &output, 0, u64::from(*count));
        let period = self.gpu.queue.get_timestamp_period() * 1e-6;
        let between = |m: &[u64], a: usize, b: usize| m[b].saturating_sub(m[a]) as f32 * period;
        marks.chunks(MARKS as usize).map(|m| [between(m, 0, 3), between(m, 0, 1), between(m, 1, 2), between(m, 2, 3)]).collect()
    }
    /// The number a page has when every level of the sun is in its own table. Levels change tables when the sun moves.
    pub fn by_level(&self, page: u32) -> u32 {
        let (camera, table) = (page / CAMERA_PAGES, page % CAMERA_PAGES / LEVEL_PAGES);
        let Some(clip) = self.shadow.cameras.get(camera as usize).filter(|_| page < LOCAL_PAGES).map(|c| &c.clip) else {
            return page;
        };
        let level = (0..SUN_VIEWS).find(|level| clip.view(*level).table == table as usize).unwrap();
        camera * CAMERA_PAGES + level as u32 * LEVEL_PAGES + page % LEVEL_PAGES
    }

    /// The virtual pages the last camera has drawn.
    pub fn drawn_pages(&self) -> Vec<u32> {
        let words: Vec<u32> = read(&self.gpu, &self.pool().masks, M_DRAWN, MASK_WORDS.into());
        let bits = |(word, bits): (usize, &u32)| {
            let bits = *bits;
            (0..32).filter(move |b| bits >> b & 1 == 1).map(move |b| word as u32 * 32 + b)
        };
        words.iter().enumerate().flat_map(bits).map(|page| self.by_level(page)).collect()
    }

    /// Whether a page belongs to the spare table of the sun, and that has frames left before anybody reads it.
    fn is_unread(&self, page: u32) -> bool {
        page < LOCAL_PAGES
            && self.by_level(page) % CAMERA_PAGES / LEVEL_PAGES == SPARE as u32
            && self.shadow.cameras[(page / CAMERA_PAGES) as usize].clip.turn().is_some_and(|(_, left)| left > 1)
    }

    /// How many pages of the sun the last camera wanted and could not read in the last frame. Every one of them has a
    /// coarser page that answers wherever it is asked, or this fails.
    pub fn hidden(&self) -> usize {
        let pool = self.pool();
        let slots: Vec<[u32; 4]> = read(&self.gpu, &pool.slots, 0, pool.slot_count().into());
        let table: Vec<u32> = read(&self.gpu, &self.scene.shadow_table, 0, VIRTUAL_PAGES.into());
        let camera = self.world.views.len() as u32 - 1;
        let clip = &self.shadow.cameras[camera as usize].clip;
        let mut hidden = 0;
        for [page, used, ..] in slots {
            if page == 0 || used != self.shadow.clock || (page - 1) / CAMERA_PAGES != camera || page > LOCAL_PAGES {
                continue;
            }
            if table[page as usize - 1] != 0 || self.is_unread(page - 1) {
                continue;
            }
            hidden += 1;
            let level = (self.by_level(page - 1) % CAMERA_PAGES / LEVEL_PAGES) as usize;
            let (wrap, side) = (clip.view(level).wrap, PAGES as u32);
            let place = (page - 1) % LEVEL_PAGES;
            let at = [(place % side).wrapping_sub(wrap[0]) % side, (place / side).wrapping_sub(wrap[1]) % side];
            let answers = answers(clip, &table[(camera * CAMERA_PAGES) as usize..], level, at.map(|v| v as i32));
            assert!(answers, "{}: nothing answers for page {at:?} of level {level}", self.name);
        }
        hidden
    }

    /// Says which level of the sun answers around a point the last camera sees, the coarsest of those the filter may read.
    /// `first` is the level a pixel there asks for. Fails when none answers.
    pub fn levels_that_answer(&self) -> impl Fn(Vec3, usize) -> usize {
        let table: Vec<u32> = read(&self.gpu, &self.scene.shadow_table, 0, VIRTUAL_PAGES.into());
        let camera = self.world.views.len() - 1;
        let clip = self.shadow.cameras[camera].clip.clone();
        let table = table[camera * CAMERA_PAGES as usize..][..CAMERA_PAGES as usize].to_vec();
        let sun = Vec3::from(self.world.environment.sun_direction).normalize();
        let side = sun.any_orthonormal_vector();
        // Around the way to the sun, as pages lie. A missing page may reach in with a corner only. One that comes as near as half
        // the reach covers more than an eighth of the ring.
        let ring: [Vec3; 8] = std::array::from_fn(|step| Quat::from_axis_angle(sun, step as f32 * FRAC_PI_4) * side);
        move |position, first| {
            let has_page = |level: usize, position: Vec3| {
                let view = clip.view(level);
                let at = view.view_proj * (position.as_dvec3() - view.origin).as_vec3().extend(1.0);
                let page = [at.x, -at.y].map(|v| ((v * 0.5 + 0.5) * PAGES as f32).floor());
                if page.iter().any(|v| *v < 0.0 || *v >= PAGES as f32) {
                    return false;
                }
                let [x, y] = [0, 1].map(|side| (page[side] as u32 + view.wrap[side]) % PAGES as u32);
                table[view.table * LEVEL_PAGES as usize + (y * PAGES as u32 + x) as usize] != 0
            };
            // The point is moved off its surface by one and a half texels, and the filter is as wide.
            let around = |level: usize| {
                let reach = 2.0 * 3.0 * clip.view(level).texel as f32;
                [Vec3::ZERO].into_iter().chain(ring).map(move |way| position + way * reach)
            };
            for place in around(first) {
                assert!((first..LEVELS).any(|level| has_page(level, place)), "no level answers at {place}");
            }
            // Those are texels of the level that is read, so each level is read a little elsewhere. Beside the edge of a page one
            // level may lack what is on this side and the next one what is on the other, and then neither of them answers. Only a
            // level that has all of it surely does.
            let sure = |level: &usize| around(*level).all(|place| has_page(*level, place));
            (first..LEVELS).find(sure).unwrap_or(LEVELS - 1)
        }
    }

    /// The first view of a lamp's shadow that pixels read, and where the lamp was for it.
    pub fn lamp_on_show(&self, light: usize) -> (u32, Vec3) {
        let first: u32 = read(&self.gpu, &self.scene.shadow_table, u64::from(VIRTUAL_PAGES) + light as u64, 1)[0];
        let mut views = self.shadow.locals.all().filter(|(number, ..)| *number == light);
        let held = views.find(|(_, held, _)| SUN_VIEWS as u32 + held.first == first);
        (first, held.unwrap_or_else(|| panic!("{}: view {first} isn't one of light {light}", self.name)).1.position())
    }

    /// What the atlas holds for every page that was wanted in the last frame.
    pub fn pages(&self) -> Vec<Page> {
        self.depth_pages(false)
    }

    pub fn depth_pages(&self, plants: bool) -> Vec<Page> {
        let pool = self.pool();
        let places = if plants { super::plant_places(self) } else { vec![] };
        let slots: Vec<[u32; 4]> = read(&self.gpu, &pool.slots, 0, pool.slot_count().into());
        let table: Vec<u32> = read(&self.gpu, &self.scene.shadow_table, 0, VIRTUAL_PAGES.into());
        let texture = pool.atlas.texture();
        let row = texture.width() * 4;
        let staging = staging(&self.gpu, u64::from(row * texture.height()));
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            horizon_gpu::TexelCopyTextureInfo { aspect: horizon_gpu::TextureAspect::DepthOnly, ..texture.as_image_copy() },
            horizon_gpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None },
            },
            texture.size(),
        );
        self.gpu.queue.submit([encoder.finish()]);
        let atlas: Vec<f32> = mapped(&self.gpu, &staging);
        let mut pages = vec![];
        for (slot, [page, used, ..]) in slots.into_iter().enumerate() {
            if page == 0 || used != self.shadow.clock {
                continue;
            }
            // A level that is being drawn for the next sun may lack pages until its last frame, and nobody reads it before.
            if table[page as usize - 1] == 0 && self.is_unread(page - 1) {
                continue;
            }
            assert_eq!(table[page as usize - 1], slot as u32 + 1, "{}: page {} is wanted and hidden", self.name, page - 1);
            let slot = if plants {
                let Some(&(_, place)) = places.iter().find(|&&(owner, _)| owner == slot as u32) else { continue };
                place - 1
            } else {
                slot as u32
            };
            let corner = [slot % pool.size[0], slot / pool.size[0]].map(|v| (v * PAGE_TEXELS) as usize);
            let rows = (0..PAGE_TEXELS as usize).flat_map(|y| {
                let at = (corner[1] + y) * texture.width() as usize + corner[0];
                atlas[at..at + PAGE_TEXELS as usize].iter().copied()
            });
            pages.push(Page { number: self.by_level(page - 1), texels: rows.collect() });
        }
        pages.sort_unstable_by_key(|p| p.number);
        pages
    }

    fn sampled(&self, layout: &horizon_gpu::BindGroupLayout) -> horizon_gpu::BindGroup {
        let entries = sample_entries(&self.scene);
        self.gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor { label: None, layout, entries: &entries })
    }
    fn run(&self, desc: &PassDesc, groups: [Vec<BindingResource<'_>>; 2], bindings: [&[u32]; 2], size: [u32; 2]) {
        let device = &self.gpu.device;
        let layouts = desc.bind_group_layouts(device);
        let module = device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some(desc.entry),
            source: horizon_gpu::ShaderSource::Wgsl(desc.source().into()),
        });
        let pipeline = device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
            label: Some(desc.entry),
            layout: Some(&desc.pipeline_layout(device, &layouts)),
            module: &module,
            entry_point: Some(desc.entry),
            compilation_options: horizon_gpu::PipelineCompilationOptions { constants: WITH_PLANTS, ..Default::default() },
            cache: None,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        for (number, (group, bindings)) in groups.into_iter().zip(bindings).enumerate() {
            let entries: Vec<_> =
                bindings.iter().zip(group).map(|(binding, resource)| BindGroupEntry { binding: *binding, resource }).collect();
            let layout = &layouts[number];
            let group = device.create_bind_group(&horizon_gpu::BindGroupDescriptor { label: None, layout, entries: &entries });
            pass.set_bind_group(number as u32, &group, &[]);
        }
        let nothing = device.create_bind_group(&horizon_gpu::BindGroupDescriptor { label: None, layout: &layouts[2], entries: &[] });
        pass.set_bind_group(2, &nothing, &[]);
        pass.set_bind_group(3, &self.sampled(&layouts[3]), &[]);
        pass.dispatch_workgroups(size[0], size[1], 1);
        drop(pass);
        self.gpu.queue.submit([encoder.finish()]);
    }

    fn sun_uniform(&self, size: [u32; 2]) -> horizon_gpu::Buffer {
        let sun = &self.world.environment;
        let [x, y, z] = sun.sun_direction.map(f32::to_bits);
        let words = [x, y, z, sun.sun_cos_radius.to_bits(), self.world.lights.len() as u32, size[0], size[1], self.frame];
        let buffer = uniform_buffer(&self.gpu, "sun", 32);
        self.gpu.queue.write_buffer(&buffer, 0, bytemuck::cast_slice(&words));
        buffer
    }

    /// What `shadow.wgsl` says about each point: one read, and the filter. The last camera asks.
    pub fn ask(&self, receivers: &[Receiver]) -> Vec<[f32; 2]> {
        self.ask_wide(receivers, 0.0)
    }
    /// The same with lamps of this radius.
    pub fn ask_wide(&self, receivers: &[Receiver], source_radius: f32) -> Vec<[f32; 2]> {
        let camera = self.world.views.last().unwrap().camera.position;
        let words = |r: &Receiver| {
            let [px, py, pz] = (r.position - camera).to_array().map(f32::to_bits);
            let [nx, ny, nz] = r.normal.to_array().map(f32::to_bits);
            [px, py, pz, r.light, nx, ny, nz, source_radius.to_bits()]
        };
        let input: Vec<[u32; 8]> = receivers.iter().map(words).collect();
        let questions = storage_buffer(&self.gpu, "receivers", size_of_val(&input[..]) as u64);
        self.gpu.queue.write_buffer(&questions, 0, bytemuck::cast_slice(&input));
        let answers = storage_buffer(&self.gpu, "answers", receivers.len() as u64 * 8);
        let sun = self.sun_uniform([0; 2]);
        let groups = [vec![sun.as_entire_binding(), questions.as_entire_binding(), answers.as_entire_binding()], vec![]];
        self.run(&PROBE, groups, [&[0, 1, 2], &[]], [256, (receivers.len() as u32).div_ceil(64 * 256)]);
        read(&self.gpu, &answers, 0, receivers.len() as u64)
    }

    /// The last view with lights and shadows, as RGBA bytes.
    pub fn picture(&self) -> ([u32; 2], Vec<u8>) {
        let targets = self.targets.last().unwrap();
        let [width, height] = targets.size;
        let picture = storage_buffer(&self.gpu, "picture", u64::from(width * height) * 4);
        let sun = self.sun_uniform(targets.size);
        let view = vec![
            targets.uniform.as_entire_binding(),
            BindingResource::TextureView(&targets.depth.view),
            self.scene.lights.as_entire_binding(),
            picture.as_entire_binding(),
        ];
        let size = [width.div_ceil(8), height.div_ceil(8)];
        self.run(&PICTURE, [vec![sun.as_entire_binding()], view], [&[0], &[0, 1, 2, 3]], size);
        (targets.size, read(&self.gpu, &picture, 0, u64::from(width * height) * 4))
    }

    pub fn world_of(rows: &[[f32; 4]; 3]) -> Mat4 {
        Mat4::from_cols_array_2d(&[rows[0], rows[1], rows[2], [0.0, 0.0, 0.0, 1.0]]).transpose()
    }
}

pub fn looking(from: Vec3, to: Vec3, extent: [u32; 2], shadow_pool: [u32; 2]) -> View3D {
    let rotation = Quat::from_mat4(&glam::camera::rh::view::look_at_mat4(from, to, Vec3::Y)).conjugate();
    let camera = Camera { position: from, rotation, ..Default::default() };
    let settings = Settings3D { shadow_pool, ..Default::default() };
    View3D { extent, camera, previous: camera, settings, ..Default::default() }
}

/// Whether a page of the sun or coarser ones are there for all of it. It goes up the levels as `cs_above` does.
fn answers(clip: &SunClip, table: &[u32], level: usize, at: [i32; 2]) -> bool {
    let view = clip.view(level);
    let [x, y] = [0, 1].map(|side| (at[side] as u32 + view.wrap[side]) % PAGES as u32);
    if table[view.table * LEVEL_PAGES as usize + (y * PAGES as u32 + x) as usize] != 0 {
        return true;
    }
    if level + 1 == LEVELS {
        return false;
    }
    let reach = i32::from(view.turned);
    let above = [0, 1].map(|side| (at[side] + view.inside[side] - reach) >> 1..=(at[side] + view.inside[side] + reach) >> 1);
    let inside = 0..PAGES;
    let [columns, rows] = above;
    rows.filter(|row| inside.contains(row)).all(|row| {
        columns.clone().filter(|column| inside.contains(column)).all(|column| answers(clip, table, level + 1, [column, row]))
    })
}
