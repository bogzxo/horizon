//! Instance, node and cluster culling, indirect arguments and the HZB (plan sections 5.2 to 5.4).
//!
//! The first pass draws what last frame's HZB does not hide. It is allowed to be wrong: what it rejects
//! goes into lists that the second pass tests again, against the depth the first one drew in this frame.
//! So a last HZB that is missing, stale or from another camera costs time and never a pixel.
//!
//! While the camera stands still and only TAA moves the picture, the HZB that both passes test against also keeps the
//! farthest depth of the last frames, so that a cluster is in the list of every frame or of none. What is left
//! behind the frame is the HZB of its own depth, as always.
//!
//! The lists have fixed sizes. When one is full, what doesn't fit is dropped and a bit in the `C_OVERFLOW`
//! counter says so. Counters keep counting past the end, so they tell how much room was needed.

use horizon_graphics::own_shader;
use horizon_nanite::MAX_BVH_LEVELS;
use horizon_nanite::gpu::{C_NODES_P1, C_NODES_P2, C_OCCLUDED_INSTANCES, GpuCullParams, GpuFrameArgs, GpuView};
use wgpu::{BindGroupLayoutEntry, BindingResource, ShaderStages, StorageTextureAccess};

use crate::at_once::at_once;
use crate::capture::{both_sides, view_slots};
use crate::cull::left_out::LeftOut;
use crate::frame::{ArgsStep, FrameContext, Occlusion};
use crate::late::Late;
use crate::pass::*;
use crate::resources::{Gpu, HZB_FORMAT, SceneResources, Target, ViewResources, storage_buffer, uniform_buffer};
use crate::shaders::{ARGS, COMMON, CULL, DETAIL, HZB};
use crate::view::{JITTER_FRAMES, is_jittered};
use crate::{DebugView, HardwareRaster, View3D};

pub mod left_out;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod tests;

const C: ShaderStages = ShaderStages::COMPUTE;
/// What `cull.wgsl` culls for here. The shadow pages put another file in its place.
const CAMERA: &str = include_str!("camera.wgsl");
/// The view, the HZB and the pass being recorded.
const VIEW: &[BindGroupLayoutEntry] = &[uniform::<GpuView>(0, C), texture_load(1, C), uniform_offset::<GpuCullParams>(2, C)];

/// A level of the HZB to write.
const fn level(binding: u32) -> BindGroupLayoutEntry {
    storage_texture(binding, C, StorageTextureAccess::WriteOnly, HZB_FORMAT)
}
/// Levels that one dispatch makes, which is as many textures as every device can write to at once.
const LEVELS_AT_ONCE: usize = 4;

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_instance_cull",
        also: &[],
        // The second pass is dispatched by `GpuFrameArgs::occluded_instances`.
        kind: PassKind::Compute,
        max_storage: 6,
        shader: &[COMMON, CAMERA, crate::shaders::GUSTS, DETAIL, CULL],
        groups: &[VIEW, &[storage(0, C), storage(1, C), storage(2, C)], &[storage_mut(0, C), storage_mut(2, C), storage_mut(3, C)]],
    },
    PassDesc {
        entry: "cs_node_cull",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 7,
        shader: &[COMMON, CAMERA, crate::shaders::GUSTS, DETAIL, CULL],
        groups: &[
            VIEW,
            &[storage(0, C), storage(1, C), storage(2, C)],
            &[storage_mut(0, C), storage_mut(1, C), storage_mut(2, C), storage_mut(3, C)],
        ],
    },
    PassDesc {
        entry: "cs_cluster_cull",
        also: &["cs_crown_order"],
        kind: PassKind::IndirectCompute,
        max_storage: 8,
        shader: &[COMMON, CAMERA, crate::shaders::GUSTS, DETAIL, CULL],
        groups: &[
            VIEW,
            &[storage(0, C), storage(3, C), storage_mut(4, C)],
            &[storage_mut(1, C), storage_mut(2, C), storage_mut(4, C), storage_mut(5, C), storage_mut(6, C)],
        ],
    },
    PassDesc {
        entry: "cs_make_args",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 3,
        shader: &[COMMON, ARGS],
        groups: &[&[uniform_offset::<[u32; 4]>(0, C), storage_mut(1, C), storage_mut(2, C), storage_mut(3, C)]],
    },
    PassDesc {
        entry: "cs_hzb_first",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 0,
        shader: &[COMMON, HZB],
        groups: &[&[texture_depth(0, C), level(2), level(3), level(4), level(5)]],
    },
    PassDesc {
        entry: "cs_hzb_next",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 0,
        shader: &[COMMON, HZB],
        groups: &[&[texture_load(1, C), level(2), level(3), level(4), level(5)]],
    },
    PassDesc {
        entry: "cs_hzb_still",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 1,
        shader: &[COMMON, HZB],
        groups: &[&[
            texture_depth(0, C),
            level(2),
            level(3),
            level(4),
            level(5),
            storage_mut(6, C),
            uniform_offset::<[u32; 4]>(7, C),
        ]],
    },
    PassDesc {
        entry: "cs_winners",
        also: &["cs_known", "cs_grove_age", "cs_exposed"],
        kind: PassKind::Compute,
        max_storage: 6,
        shader: &[COMMON, include_str!("winners.wgsl")],
        groups: &[
            &[texture_uint(0, C), texture_depth(1, C), uniform::<GpuView>(2, C), storage_mut(3, C)],
            &[storage(0, C), storage_mut(1, C), storage(2, C), storage(3, C), storage(4, C)],
        ],
    },
];

/// Where [`PASSES`] holds each entry point.
const INSTANCES: usize = 0;
const NODES: usize = 1;
const CLUSTERS: usize = 2;
const MAKE_ARGS: usize = 3;
const HZB_FIRST: usize = 4;
const HZB_NEXT: usize = 5;
const HZB_STILL: usize = 6;
const WINNERS: usize = 7;

/// What `cs_hzb_still` does, as `hzb.wgsl` numbers it.
#[derive(Clone, Copy, PartialEq)]
enum StillStep {
    Before,
    Between,
    Begin,
    GoOn,
    Turn,
}
const STILL_STEPS: u32 = 5;

/// Regions of the work queue, as `cull.wgsl` numbers them. Levels alternate between 0 and 1.
const REGION_SEEDS: u32 = 2;
/// Bytes of one set of indirect arguments.
const ARGS_BYTES: u64 = 16;
const STEPS: u32 = 5;

/// A pipeline and the layouts it was made from.
struct Stage {
    pipeline: wgpu::ComputePipeline,
    layouts: Vec<wgpu::BindGroupLayout>,
}

impl Stage {
    fn new(gpu: &Gpu, pass: &PassDesc, module: &wgpu::ShaderModule) -> Self {
        Self::of(gpu, pass, pass.entry, module)
    }

    /// For a pass that has several entry points.
    fn of(gpu: &Gpu, pass: &PassDesc, entry: &str, module: &wgpu::ShaderModule) -> Self {
        let layouts = pass.bind_group_layouts(&gpu.device);
        let pipeline = gpu.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry),
            layout: Some(&pass.pipeline_layout(&gpu.device, &layouts)),
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        Self { pipeline, layouts }
    }

    fn bind(&self, gpu: &Gpu, group: usize, entries: &[(u32, BindingResource<'_>)]) -> wgpu::BindGroup {
        let entries: Vec<_> =
            entries.iter().map(|(binding, r)| wgpu::BindGroupEntry { binding: *binding, resource: r.clone() }).collect();
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("culling"),
            layout: &self.layouts[group],
            entries: &entries,
        })
    }
}

/// `cs_cluster_cull` for the faces of a cube.
fn for_faces(gpu: &Gpu) -> Stage {
    let source = wgpu::ShaderSource::Wgsl(both_sides(&PASSES[CLUSTERS].source()).into());
    let label = Some("cull.wgsl, both sides");
    let module = own_shader(&gpu.device, wgpu::ShaderModuleDescriptor { label, source });
    Stage::new(gpu, &PASSES[CLUSTERS], &module)
}

/// Bind groups that hold as long as `SceneResources::generation` does.
struct SceneGroups {
    generation: u64,
    instances: [wgpu::BindGroup; 2],
    /// The input, and the output of even and of odd levels.
    nodes: (wgpu::BindGroup, [wgpu::BindGroup; 2]),
    clusters: [wgpu::BindGroup; 2],
    winners: wgpu::BindGroup,
    args: wgpu::BindGroup,
}

/// Bind groups that hold as long as `ViewResources::generation` does.
struct ViewGroups {
    generation: u64,
    view: wgpu::BindGroup,
    /// One for every four levels of the HZB, with the workgroups for all of the first level and for what the screen
    /// covers of it.
    hzb: Vec<HzbStep>,
    /// Whether the texels beside the screen, which never change, are there.
    hzb_whole: bool,
    winners: wgpu::BindGroup,
    /// Made when the camera first stands still.
    still: Option<wgpu::BindGroup>,
    /// Frames that are remembered since the camera stands still.
    remembered: u32,
}

struct HzbStep {
    group: wgpu::BindGroup,
    whole: [u32; 2],
    screen: [u32; 2],
}

/// TAA moves the picture inside the pixel, and the camera hasn't moved since the last frame.
fn stands_still(view: &View3D) -> bool {
    is_jittered(view) && view.settings.occlusion_culling && !view.cut && view.camera == view.previous
}

pub struct Cull {
    /// In the order of [`PASSES`].
    stages: Vec<Stage>,
    known: Stage,
    crown_order: Option<Stage>,
    grove_age: Stage,
    exposed: Stage,
    /// `cs_cluster_cull` for the faces of a cube.
    both_sides: Late<Stage>,
    /// Made when somebody first wants to see what isn't drawn.
    left_out: Late<Box<LeftOut>>,
    /// Every [`GpuCullParams`] a frame needs, `stride` bytes apart. Written once.
    params: wgpu::Buffer,
    /// The same for each argument step, first for vertex pulling and then for mesh shaders.
    args_params: wgpu::Buffer,
    /// The same for each [`StillStep`].
    still_params: wgpu::Buffer,
    stride: u32,
    scene: Option<SceneGroups>,
    views: Vec<Option<ViewGroups>>,
}

/// The place of a dispatch in the parameter buffer.
fn instance_slot(pass: Occlusion) -> u32 {
    pass as u32
}
fn cluster_slot(pass: Occlusion) -> u32 {
    2 + pass as u32
}
fn node_slot(pass: Occlusion, level: u32) -> u32 {
    4 + pass as u32 * MAX_BVH_LEVELS + level
}

/// The counter of a level's nodes, which is also the place of its dispatch arguments.
fn node_counter(pass: Occlusion, level: u32) -> u32 {
    level + if pass == Occlusion::First { C_NODES_P1 } else { C_NODES_P2 }
}

fn cull_params() -> Vec<GpuCullParams> {
    use Occlusion::{First, Second};
    let instances = |pass, src_region| GpuCullParams {
        pass_index: pass as u32,
        src_region,
        src_count: node_counter(pass, 0),
        dst_count: C_OCCLUDED_INSTANCES,
    };
    let clusters = |pass| GpuCullParams { pass_index: pass as u32, src_region: 0, src_count: 0, dst_count: 0 };
    let mut all = vec![instances(First, 0), instances(Second, REGION_SEEDS), clusters(First), clusters(Second)];
    for pass in [First, Second] {
        for level in 0..MAX_BVH_LEVELS {
            all.push(GpuCullParams {
                pass_index: pass as u32,
                src_region: if pass == Second && level == 0 { REGION_SEEDS } else { level & 1 },
                src_count: node_counter(pass, level),
                dst_count: node_counter(pass, level + 1),
            });
        }
    }
    all
}

fn one_level(texture: &wgpu::Texture, mip: u32) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("HZB level"),
        base_mip_level: mip,
        mip_level_count: Some(1),
        ..Default::default()
    })
}

/// The levels of an HZB, and three that stand in for levels after the last one. Each binding needs a texture of its own.
fn hzb_levels(gpu: &Gpu, texture: &wgpu::Texture) -> (Vec<wgpu::TextureView>, [wgpu::TextureView; 3]) {
    let spare = Target::new(gpu, "no HZB level", [4, 4], 3, HZB_FORMAT, wgpu::TextureUsages::STORAGE_BINDING).texture;
    ((0..texture.mip_level_count()).map(|mip| one_level(texture, mip)).collect(), [0, 1, 2].map(|mip| one_level(&spare, mip)))
}

/// Fills a uniform buffer with values that are picked by a dynamic offset.
fn parameters<T: bytemuck::Pod>(gpu: &Gpu, label: &str, stride: u32, values: &[T]) -> wgpu::Buffer {
    let mut bytes = vec![0; values.len() * stride as usize];
    for (slot, value) in bytes.chunks_exact_mut(stride as usize).zip(values) {
        slot[..size_of::<T>()].copy_from_slice(bytemuck::bytes_of(value));
    }
    let buffer = uniform_buffer(gpu, label, bytes.len() as u64);
    gpu.queue.write_buffer(&buffer, 0, &bytes);
    buffer
}

/// One `T` of a buffer with dynamic offsets.
fn one<T>(buffer: &wgpu::Buffer) -> BindingResource<'_> {
    let size = wgpu::BufferSize::new(size_of::<T>() as u64);
    BindingResource::Buffer(wgpu::BufferBinding { buffer, offset: 0, size })
}

// One bit per 8x8 tile, padded to complete words at the right edge.
pub(crate) fn exposure_bytes([width, height]: [u32; 2]) -> u64 {
    u64::from(width.div_ceil(256)) * u64::from(height.div_ceil(8)) * 4
}

impl Cull {
    pub fn new(gpu: &Gpu) -> Self {
        let module = |label, pass: usize| {
            let source = wgpu::ShaderSource::Wgsl(PASSES[pass].source().into());
            own_shader(&gpu.device, wgpu::ShaderModuleDescriptor { label: Some(label), source })
        };
        let [cull, args, hzb] =
            [("cull.wgsl", INSTANCES), ("args.wgsl", MAKE_ARGS), ("hzb.wgsl", HZB_FIRST)].map(|(l, p)| module(l, p));
        let winners = module("winners.wgsl", WINNERS);
        let modules = [&cull, &cull, &cull, &args, &hzb, &hzb, &hzb, &winners];
        let stages = at_once(PASSES.len(), |at| Stage::new(gpu, &PASSES[at], modules[at]));

        let stride = gpu.device.limits().min_uniform_buffer_offset_alignment.max(ARGS_BYTES as u32);
        let steps: Vec<[u32; 4]> = (0..STEPS * 2).map(|i| [i % STEPS, i / STEPS, 0, 0]).collect();
        let still: Vec<[u32; 4]> = (0..STILL_STEPS).map(|i| [i, 0, 0, 0]).collect();
        Self {
            stages,
            crown_order: crate::trial::CROWN_ORDER.on().then(|| Stage::of(gpu, &PASSES[CLUSTERS], "cs_crown_order", &cull)),
            known: Stage::of(gpu, &PASSES[WINNERS], "cs_known", &winners),
            exposed: Stage::of(gpu, &PASSES[WINNERS], "cs_exposed", &winners),
            grove_age: Stage::of(gpu, &PASSES[WINNERS], "cs_grove_age", &winners),
            both_sides: Late::default(),
            left_out: Late::default(),
            params: parameters(gpu, "culling parameters", stride, &cull_params()),
            args_params: parameters(gpu, "argument steps", stride, &steps),
            still_params: parameters(gpu, "steps of a still camera", stride, &still),
            stride,
            scene: None,
            views: vec![],
        }
    }

    fn scene_groups(&self, gpu: &Gpu, scene: &SceneResources) -> SceneGroups {
        let bind = |stage: usize, group, buffers: &[(u32, &wgpu::Buffer)]| {
            let entries: Vec<_> = buffers.iter().map(|(at, b)| (*at, b.as_entire_binding())).collect();
            self.stages[stage].bind(gpu, group, &entries)
        };
        let s = scene;
        let nodes = |args| {
            bind(NODES, 2, &[(0, &s.work_queue), (1, &s.cluster_queue), (2, &s.counters), (3, &s.node_args[args])])
        };
        SceneGroups {
            generation: scene.generation(),
            instances: [
                bind(INSTANCES, 1, &[(0, &s.instances), (1, &s.meshes), (2, &s.bvh_nodes)]),
                bind(INSTANCES, 2, &[(0, &s.work_queue), (2, &s.counters), (3, &s.node_args[0])]),
            ],
            // A level writes the arguments of the next one, which are in the other buffer.
            nodes: (bind(NODES, 1, &[(0, &s.instances), (1, &s.meshes), (2, &s.bvh_nodes)]), [nodes(1), nodes(0)]),
            clusters: [
                bind(CLUSTERS, 1, &[(0, &s.instances), (3, &s.headers), (4, &s.page_table)]),
                bind(
                    CLUSTERS,
                    2,
                    &[
                        (1, &s.cluster_queue),
                        (2, &s.counters),
                        (4, &s.visible_clusters),
                        (5, &s.raster_list),
                        (6, &s.requests),
                    ],
                ),
            ],
            winners: bind(WINNERS, 1, &[
                (0, &s.visible_clusters), (1, &s.raster_list), (2, &s.instances), (3, &s.counters), (4, &s.headers),
            ]),
            args: self.stages[MAKE_ARGS].bind(
                gpu,
                0,
                &[
                    (0, one::<[u32; 4]>(&self.args_params)),
                    (1, s.counters.as_entire_binding()),
                    (2, s.frame_args.as_entire_binding()),
                    (3, s.node_args[0].as_entire_binding()),
                ],
            ),
        }
    }

    fn view_groups(&self, gpu: &Gpu, targets: &ViewResources) -> ViewGroups {
        let texture = &targets.hzb.texture;
        let (levels, spare) = hzb_levels(gpu, texture);
        let hzb = levels.chunks(LEVELS_AT_ONCE).enumerate().map(|(step, made)| {
            let mip = step * LEVELS_AT_ONCE;
            let input = match mip.checked_sub(1) {
                None => (0, BindingResource::TextureView(&targets.depth.view)),
                Some(last) => (1, BindingResource::TextureView(&levels[last])),
            };
            let outputs = (2..).zip(made.iter().chain(&spare).take(LEVELS_AT_ONCE));
            let outputs = outputs.map(|(binding, level)| (binding, BindingResource::TextureView(level)));
            let entries: Vec<_> = std::iter::once(input).chain(outputs).collect();
            HzbStep {
                group: self.stages[if mip == 0 { HZB_FIRST } else { HZB_NEXT }].bind(gpu, 0, &entries),
                whole: [texture.width(), texture.height()].map(|v| (v >> mip).max(1).div_ceil(8)),
                screen: targets.size.map(|v| v.div_ceil(2 << mip).div_ceil(8)),
            }
        });
        let pixels = if crate::trial::BRICK_GUARD.on() && !targets.capture {
            u64::from(targets.size[0]) * u64::from(targets.size[1])
        } else { 1 };
        let previous = storage_buffer(gpu, "previous camera depths", pixels * 4);
        ViewGroups {
            generation: targets.generation(),
            // The three culling stages describe this group alike, so it serves them all.
            view: self.stages[INSTANCES].bind(
                gpu,
                0,
                &[
                    (0, targets.frozen.as_ref().map_or(&targets.uniform, |frozen| &frozen.uniform).as_entire_binding()),
                    (1, BindingResource::TextureView(&targets.frozen.as_ref().map_or(&targets.hzb, |frozen| &frozen.hzb).view)),
                    (2, one::<GpuCullParams>(&self.params)),
                ],
            ),
            hzb: hzb.collect(),
            hzb_whole: false,
            winners: self.stages[WINNERS].bind(gpu, 0, &[
                (0, BindingResource::TextureView(&targets.visibility.view)),
                (1, BindingResource::TextureView(&targets.depth.view)),
                (2, targets.uniform.as_entire_binding()),
                (3, previous.as_entire_binding()),
            ]),
            still: None,
            remembered: 0,
        }
    }

    /// Makes the bind groups again if a buffer or texture behind them was replaced.
    fn refresh(&mut self, ctx: &FrameContext<'_>) {
        if self.scene.as_ref().is_none_or(|s| s.generation != ctx.scene.generation()) {
            self.scene = Some(self.scene_groups(ctx.gpu, ctx.scene));
        }
        // Views that are gone must not keep their textures alive.
        self.views.truncate(view_slots(ctx));
        if self.views.len() <= ctx.view_index {
            self.views.resize_with(ctx.view_index + 1, || None);
        }
        if self.views[ctx.view_index].as_ref().is_none_or(|v| v.generation != ctx.targets.generation()) {
            self.views[ctx.view_index] = Some(self.view_groups(ctx.gpu, ctx.targets));
        }
    }

    /// A compute pass for one stage.
    fn begin<'e>(&self, ctx: &'e mut FrameContext<'_>, stage: usize) -> &'e mut wgpu::ComputePass<'static> {
        let pass = ctx.encoder.compute(PASSES[stage].entry);
        pass.set_pipeline(&self.stages[stage].pipeline);
        pass
    }

    fn groups(&self, view_index: usize) -> (&SceneGroups, &ViewGroups) {
        let made = "refresh has made them";
        (self.scene.as_ref().expect(made), self.views[view_index].as_ref().expect(made))
    }

    /// Clears the counters and restores the arguments. Has to run before the other steps of a view.
    pub fn reset(&mut self, ctx: &mut FrameContext<'_>) {
        self.refresh(ctx);
        let scene = &*ctx.scene;
        ctx.encoder.clear_buffer(&scene.counters, 0, None);
        ctx.encoder.clear_buffer(&scene.frame_args, 0, None);
        for args in &scene.node_args {
            ctx.encoder.copy_buffer_to_buffer(&scene.args_template, 0, args, 0, args.size());
        }
    }

    pub fn instances(&mut self, ctx: &mut FrameContext<'_>, pass: Occlusion) {
        self.refresh(ctx);
        let remembered = self.groups(ctx.view_index).1.remembered;
        if pass == Occlusion::First && remembered > 0 && stands_still(ctx.view) {
            self.pyramid(ctx, Some(StillStep::Before));
        }
        let (scene, view) = self.groups(ctx.view_index);
        let count = ctx.scene.instances_of(ctx.world);
        let frame_args = ctx.scene.frame_args.clone();
        let compute = self.begin(ctx, INSTANCES);
        compute.set_bind_group(0, &view.view, &[instance_slot(pass) * self.stride]);
        compute.set_bind_group(1, &scene.instances[0], &[]);
        compute.set_bind_group(2, &scene.instances[1], &[]);
        match pass {
            Occlusion::First => compute.dispatch_workgroups(count.div_ceil(64), 1, 1),
            Occlusion::Second => {
                let at = std::mem::offset_of!(GpuFrameArgs, occluded_instances) as u64;
                compute.dispatch_workgroups_indirect(&frame_args, at);
            }
        }
    }

    pub fn nodes(&mut self, ctx: &mut FrameContext<'_>, pass: Occlusion) {
        self.refresh(ctx);
        let (scene, view) = self.groups(ctx.view_index);
        // Each dispatch does two.
        let levels = ctx.bvh_levels.min(MAX_BVH_LEVELS).div_ceil(2);
        let node_args = ctx.scene.node_args.clone();
        let compute = self.begin(ctx, NODES);
        compute.set_bind_group(1, &scene.nodes.0, &[]);
        for level in 0..levels {
            let odd = level as usize & 1;
            compute.set_bind_group(0, &view.view, &[node_slot(pass, level) * self.stride]);
            compute.set_bind_group(2, &scene.nodes.1[odd], &[]);
            let at = u64::from(node_counter(pass, level)) * ARGS_BYTES;
            compute.dispatch_workgroups_indirect(&node_args[odd], at);
        }
    }

    pub fn make_args(&mut self, ctx: &mut FrameContext<'_>, step: ArgsStep) {
        self.refresh(ctx);
        let (scene, _) = self.groups(ctx.view_index);
        let mesh_shaders = u32::from(ctx.hardware == HardwareRaster::MeshShaders);
        let compute = self.begin(ctx, MAKE_ARGS);
        compute.set_bind_group(0, &scene.args, &[(step as u32 + mesh_shaders * STEPS) * self.stride]);
        compute.dispatch_workgroups(1, 1, 1);
    }

    /// The pipeline for the faces of a cube, ahead of the first of them if the scene begins with some.
    pub fn make_captures(&mut self, gpu: &Gpu, needed: bool) {
        self.both_sides.prepare(needed, || for_faces(gpu));
        self.left_out.prepare(false, || Box::new(LeftOut::new(gpu)));
    }

    /// Whether the faces of a cube can be drawn. If not, what they need is made beside the picture.
    pub fn draws_faces(&mut self, gpu: &Gpu) -> bool {
        self.both_sides.get(gpu, for_faces).is_some()
    }

    pub fn is_making(&self) -> bool {
        self.both_sides.is_making() || self.left_out.is_making()
    }

    /// Finds out what this view leaves out, if somebody wants to see it or to know how much it is.
    pub fn ask_why(&mut self, ctx: &mut FrameContext<'_>) {
        if ctx.targets.capture {
            return;
        }
        if ctx.view.debug != DebugView::Culling && !ctx.view.count_culling {
            if let (0, Some(left_out)) = (ctx.view_index, self.left_out.made_mut()) {
                left_out.forget();
            }
            return;
        }
        self.refresh(ctx);
        let Some(left_out) = self.left_out.get(ctx.gpu, |gpu| Box::new(LeftOut::new(gpu))) else { return };
        let view = self.views[ctx.view_index].as_ref().expect("refresh has made them");
        left_out.record(ctx, &view.view, self.stride);
    }

    /// The lists of the last view that [`ask_why`](Self::ask_why) was called for.
    pub fn left_out(&self) -> Option<&LeftOut> {
        self.left_out.made().map(|left_out| &**left_out)
    }

    pub fn clusters(&mut self, ctx: &mut FrameContext<'_>, pass: Occlusion) {
        self.refresh(ctx);
        if ctx.targets.capture && !self.draws_faces(ctx.gpu) {
            return;
        }
        let (scene, view) = self.groups(ctx.view_index);
        let frame_args = ctx.scene.frame_args.clone();
        let both_sides = self.both_sides.made().filter(|_| ctx.targets.capture);
        let compute = self.begin(ctx, CLUSTERS);
        if let Some(stage) = both_sides {
            compute.set_pipeline(&stage.pipeline);
        }
        compute.set_bind_group(0, &view.view, &[cluster_slot(pass) * self.stride]);
        compute.set_bind_group(1, &scene.clusters[0], &[]);
        compute.set_bind_group(2, &scene.clusters[1], &[]);
        compute.dispatch_workgroups_indirect(&frame_args, pass as u64 * ARGS_BYTES);
        if pass == Occlusion::First && both_sides.is_none()
            && let Some(stage) = &self.crown_order
        {
            compute.set_pipeline(&stage.pipeline);
            compute.dispatch_workgroups_indirect(&frame_args, 0);
        }
    }

    /// The first pass builds it for the second one, and the second one for the next frame.
    pub fn hzb(&mut self, ctx: &mut FrameContext<'_>, pass: Occlusion) {
        self.refresh(ctx);
        // Re-test against current depth only. Keeping gaps from earlier
        // jitter positions would expose parts hidden by this first pass.
        let history = ctx.view.settings.vegetation.is_some() && ctx.view.settings.occlusion_culling
            && (crate::trial::PLANT_HISTORY.on() || crate::trial::GROVE_FIRST.on()) && !ctx.targets.capture && ctx.targets.frozen.is_none();
        let still = stands_still(ctx.view) && !history;
        let remembered = self.groups(ctx.view_index).1.remembered;
        let step = match (pass, remembered) {
            _ if !still => None,
            (Occlusion::First, 0) => None,
            (Occlusion::First, _) => Some(StillStep::Between),
            (Occlusion::Second, 0) => Some(StillStep::Begin),
            (Occlusion::Second, n) if n % JITTER_FRAMES == 0 => Some(StillStep::Turn),
            (Occlusion::Second, _) => Some(StillStep::GoOn),
        };
        if step == Some(StillStep::Begin) && self.groups(ctx.view_index).1.still.is_none() {
            let group = self.still_group(ctx.gpu, ctx.targets);
            self.views[ctx.view_index].as_mut().expect("refresh has made them").still = Some(group);
        }
        self.pyramid(ctx, step);
        if history && pass == Occlusion::First && crate::trial::BRICK_GUARD.on()
            && ctx.world.views.len() == 1 && !ctx.view.freeze_culling
            && crate::trial::GROVE_FIRST.on() && crate::trial::GROVE_COMPACT.on()
            && crate::trial::GROVE_PERIOD.get() >= 2.0
            && (crate::trial::BRICK_DEPTH.on() || crate::trial::BRICK_EARLY.on())
        {
            use horizon_nanite::gpu::{CLUSTER_CAP, VISIBLE_CAP};
            let bytes = exposure_bytes(ctx.targets.size);
            let masks = if crate::raster::software::checking(ctx.world) { CLUSTER_CAP } else { 0 };
            let end = ctx.scene.raster_list.size() - 4 * u64::from(17 * VISIBLE_CAP + 4 + masks);
            ctx.encoder.clear_buffer(&ctx.scene.raster_list, end - bytes, Some(bytes));
            let (scene, view) = self.groups(ctx.view_index);
            let [x, y] = ctx.targets.size.map(|n| n.div_ceil(8));
            let compute = ctx.encoder.compute("exposed tree tiles");
            compute.set_pipeline(&self.exposed.pipeline);
            compute.set_bind_group(0, &view.winners, &[]);
            compute.set_bind_group(1, &scene.winners, &[]);
            compute.dispatch_workgroups(x, y, 1);
        }
        if history && pass == Occlusion::Second {
            use horizon_nanite::gpu::VISIBLE_CAP;
            // The clear touches only the prediction bits after the three lists.
            let offset = u64::from(VISIBLE_CAP) * 3 * 4;
            ctx.encoder.clear_buffer(&ctx.scene.raster_list, offset, Some(u64::from(VISIBLE_CAP) / 8 * 4));
            let (scene, view) = self.groups(ctx.view_index);
            let [x, y] = ctx.targets.size.map(|n| n.div_ceil(8));
            let records = u64::from(horizon_nanite::gpu::BRICK_RECORDS) * 4;
            if ctx.scene.raster_list.size() > records {
                ctx.encoder.clear_buffer(&ctx.scene.raster_list, records, Some(u64::from(VISIBLE_CAP) * 16));
                if crate::trial::BRICK_RETRY.on() || crate::trial::GROVE_PERIOD.on() {
                    let compute = ctx.encoder.compute("seen brick clusters");
                    compute.set_pipeline(&self.known.pipeline);
                    compute.set_bind_group(0, &view.winners, &[]);
                    compute.set_bind_group(1, &scene.winners, &[]);
                    compute.dispatch_workgroups(VISIBLE_CAP.div_ceil(64), 1, 1);
                }
            }
            {
                let compute = self.begin(ctx, WINNERS);
                compute.set_bind_group(0, &view.winners, &[]);
                compute.set_bind_group(1, &scene.winners, &[]);
                compute.dispatch_workgroups(x, y, 1);
            }
            if crate::trial::GROVE_PERIOD.on() && ctx.scene.raster_list.size() >= records + u64::from(VISIBLE_CAP) * 32 {
                let compute = ctx.encoder.compute("consecutive grove losses");
                compute.set_pipeline(&self.grove_age.pipeline);
                compute.set_bind_group(0, &view.winners, &[]);
                compute.set_bind_group(1, &scene.winners, &[]);
                compute.dispatch_workgroups((4 * VISIBLE_CAP).div_ceil(64), 1, 1);
            }
        }
        if pass == Occlusion::Second {
            let view = self.views[ctx.view_index].as_mut().expect("refresh has made them");
            // Counts on from a whole round, so that it never ends.
            view.remembered = if still { remembered % JITTER_FRAMES + 1 } else { 0 };
        }
    }

    /// What `cs_hzb_still` needs, with a new buffer for the depth it remembers.
    fn still_group(&self, gpu: &Gpu, targets: &ViewResources) -> wgpu::BindGroup {
        let texture = &targets.hzb.texture;
        let texels = u64::from(texture.width()) * u64::from(texture.height());
        let remembered = storage_buffer(gpu, "depth of a still camera", texels * size_of::<[f32; 2]>() as u64);
        let (levels, spare) = hzb_levels(gpu, texture);
        let outputs = (2..).zip(levels.iter().chain(&spare).take(LEVELS_AT_ONCE));
        let outputs = outputs.map(|(binding, level)| (binding, BindingResource::TextureView(level)));
        let entries = [
            (0, BindingResource::TextureView(&targets.depth.view)),
            (6, remembered.as_entire_binding()),
            (7, one::<[u32; 4]>(&self.still_params)),
        ];
        let entries: Vec<_> = entries.into_iter().chain(outputs).collect();
        self.stages[HZB_STILL].bind(gpu, 0, &entries)
    }

    pub(crate) fn after_hardware(&mut self, ctx: &mut FrameContext<'_>) {
        if ctx.view.settings.vegetation.is_some() && ctx.view.settings.occlusion_culling
            && crate::trial::BRICK_FRONT.on() && crate::trial::BRICK_DEPTH.on()
            && !ctx.targets.capture && ctx.targets.frozen.is_none()
        {
            self.refresh(ctx);
            self.pyramid(ctx, None);
        }
    }

    /// Every level of the HZB, the first one from the depth or by a step of the still camera.
    fn pyramid(&mut self, ctx: &mut FrameContext<'_>, still: Option<StillStep>) {
        let (_, view) = self.groups(ctx.view_index);
        let compute = self.begin(ctx, if still.is_some() { HZB_STILL } else { HZB_FIRST });
        for (at, step) in view.hzb.iter().enumerate() {
            if at == 1 {
                compute.set_pipeline(&self.stages[HZB_NEXT].pipeline);
            }
            match (at, still) {
                (0, Some(what)) => compute.set_bind_group(0, view.still.as_ref(), &[what as u32 * self.stride]),
                _ => compute.set_bind_group(0, &step.group, &[]),
            }
            let [width, height] = if view.hzb_whole { step.screen } else { step.whole };
            compute.dispatch_workgroups(width, height, 1);
        }
        if let Some(Some(view)) = self.views.get_mut(ctx.view_index) {
            view.hzb_whole = true;
        }
    }
}
