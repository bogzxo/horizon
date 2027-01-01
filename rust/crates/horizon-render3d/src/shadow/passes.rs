//! The passes of the shadow pages as data, their pipelines, and which buffer goes to which binding.

use horizon_nanite::gpu::{GpuCullParams, GpuView};
use horizon_gpu::{BindGroupLayoutEntry, BindingResource, ShaderStages};

use super::{PageView, Shadows};
use crate::at_once::at_once;
use crate::material::textures::Maps;
use crate::pass::*;
use crate::raster::geometry_bindings;
use crate::raster::hardware::{MASKED_MAPS, MASKED_MATERIALS, depth_state};
use crate::inputs::Input;
use crate::resources::{Gpu, SceneResources, ViewResources};
use crate::shaders::{COMMON, CULL, DETAIL, GEOMETRY, GUSTS, RASTER, RESOLVE, SHADOW, TYPES, WIND};

const C: ShaderStages = ShaderStages::COMPUTE;
const V: ShaderStages = ShaderStages::VERTEX;
const VF: ShaderStages = ShaderStages::VERTEX_FRAGMENT;

const VIEWS: &str = include_str!("views.wgsl");
const STORE: &str = include_str!("store.wgsl");
const PAGES: &[&str] = &[COMMON, VIEWS, STORE, include_str!("pages.wgsl")];
const CASTERS: &[&str] = &[COMMON, VIEWS, STORE, include_str!("casters.wgsl")];
const GROUPED: &[&str] = &[COMMON, VIEWS, STORE, include_str!("groups.wgsl")];
const HIDES: &[&str] = &[COMMON, VIEWS, STORE, include_str!("hides.wgsl")];
const SWAYS: &[&str] = &[COMMON, GEOMETRY, VIEWS, STORE, include_str!("sways.wgsl")];
/// The culling shader with the views of the lights where the camera would be.
const CULLING: &[&str] = &[COMMON, VIEWS, include_str!("lights.wgsl"), DETAIL, CULL, STORE, include_str!("instances.wgsl")];
const DRAWING: &[&str] = &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, DETAIL, RASTER, RESOLVE, VIEWS, STORE, include_str!("draw.wgsl")];

const fn page_views(stages: ShaderStages) -> BindGroupLayoutEntry {
    uniform::<[PageView; super::VIEWS]>(0, stages)
}
const fn shadows(stages: ShaderStages) -> BindGroupLayoutEntry {
    uniform::<Shadows>(1, stages)
}
const fn draw_mask(stages: ShaderStages) -> BindGroupLayoutEntry {
    uniform::<[u32; super::DRAW_WORDS as usize]>(3, stages)
}
const PLAIN: &[BindGroupLayoutEntry] = &[page_views(C), shadows(C)];
const CULL_VIEW: &[BindGroupLayoutEntry] =
    &[page_views(C), shadows(C), uniform_offset::<GpuCullParams>(2, C), draw_mask(C)];
const DRAW_VIEW: &[BindGroupLayoutEntry] = &[page_views(V), shadows(VF), uniform_offset::<[u32; 4]>(2, V)];

// Bindings of store.wgsl.
const STATE: BindGroupLayoutEntry = storage_mut(16, C);
const MASKS: BindGroupLayoutEntry = storage_mut(17, C);
const SLOTS: BindGroupLayoutEntry = storage_mut(18, C);
const ORDERS: BindGroupLayoutEntry = storage_mut(19, C);
const TABLE: BindGroupLayoutEntry = storage_mut(20, C);
const PAIRS: BindGroupLayoutEntry = storage_mut(21, C);
const BOXES: BindGroupLayoutEntry = storage_mut(22, C);
const CASTER_LIST: BindGroupLayoutEntry = storage_mut(23, C);
const ARGS: BindGroupLayoutEntry = storage_mut(24, C);
const GROUPS: BindGroupLayoutEntry = storage_mut(25, C);
const MOVES: BindGroupLayoutEntry = storage_mut(26, C);
const FIELDS: BindGroupLayoutEntry = storage_mut(27, C);

const fn compute(
    entry: &'static str,
    max_storage: u32,
    shader: &'static [&'static str],
    groups: &'static [&'static [BindGroupLayoutEntry]],
) -> PassDesc {
    PassDesc { entry, also: &[], kind: PassKind::Compute, max_storage, shader, groups }
}
const fn indirect(
    entry: &'static str,
    max_storage: u32,
    shader: &'static [&'static str],
    groups: &'static [&'static [BindGroupLayoutEntry]],
) -> PassDesc {
    PassDesc { kind: PassKind::IndirectCompute, ..compute(entry, max_storage, shader, groups) }
}
const fn draw(
    entry: &'static str,
    also: &'static [&'static str],
    groups: &'static [&'static [BindGroupLayoutEntry]],
) -> PassDesc {
    PassDesc { kind: PassKind::IndirectDraw, also, ..compute(entry, 8, DRAWING, groups) }
}

/// The clusters in pages of plants, and the fields made from them.
const LEANING: &[&[BindGroupLayoutEntry]] = &[
    PLAIN,
    &[storage(0, C), storage(1, C), storage(2, C), storage(3, C), storage(4, C)],
    &[],
    &[SLOTS, PAIRS, FIELDS],
];

/// That of geometry.wgsl, then the pairs and the slots.
const PAIR_GEOMETRY: &[BindGroupLayoutEntry] = &geometry_bindings(V, V);
const TILES: &[BindGroupLayoutEntry] = &[storage(6, V), storage(7, V)];
const TILES_FROM: &[BindGroupLayoutEntry] = &[storage(6, V), storage(7, V), texture_depth(8, ShaderStages::FRAGMENT)];

const MARKING: &[&str] = &[COMMON, TYPES, SHADOW, VIEWS, STORE, include_str!("mark.wgsl")];
const fn marking(entry: &'static str) -> PassDesc {
    const GROUPS: &[&[BindGroupLayoutEntry]] = &[
        &[page_views(C), shadows(C), uniform::<GpuView>(2, C)],
        &[texture_depth(0, C)],
        &[],
        &[storage(0, C), storage(1, C), super::uniform_views(C), MASKS],
    ];
    compute(entry, 3, MARKING, GROUPS)
}

pub const PASSES: &[PassDesc] = &[
    compute(
        "cs_casters",
        8,
        CASTERS,
        &[PLAIN, &[storage(0, C), storage(1, C), storage(2, C)], &[], &[STATE, BOXES, CASTER_LIST, GROUPS, MOVES]],
    ),
    compute("cs_groups", 5, GROUPED, &[PLAIN, &[], &[], &[STATE, BOXES, CASTER_LIST, GROUPS, MOVES]]),
    indirect("cs_touch", 3, CASTERS, &[PLAIN, &[], &[], &[STATE, MASKS, BOXES]]),
    marking("cs_mark"),
    compute("cs_above", 1, PAGES, &[PLAIN, &[], &[], &[MASKS]]),
    compute("cs_whole", 1, PAGES, &[PLAIN, &[], &[], &[MASKS]]),
    compute("cs_slots", 4, PAGES, &[PLAIN, &[], &[], &[STATE, MASKS, SLOTS, TABLE]]),
    compute("cs_ask", 2, PAGES, &[PLAIN, &[], &[], &[STATE, MASKS]]),
    compute("cs_plan", 1, PAGES, &[PLAIN, &[], &[], &[STATE]]),
    compute("cs_list_pages", 3, PAGES, &[PLAIN, &[], &[], &[STATE, MASKS, ORDERS]]),
    compute("cs_list_slots", 3, PAGES, &[PLAIN, &[], &[], &[STATE, SLOTS, ORDERS]]),
    compute("cs_assign", 5, PAGES, &[PLAIN, &[], &[], &[STATE, MASKS, SLOTS, ORDERS, TABLE]]),
    compute("cs_under", 3, PAGES, &[PLAIN, &[], &[], &[STATE, SLOTS, ORDERS]]),
    compute("cs_rank", 4, PAGES, &[PLAIN, &[], &[], &[STATE, MASKS, SLOTS, TABLE]]),
    compute("cs_collect", 5, PAGES, &[PLAIN, &[], &[], &[STATE, MASKS, SLOTS, ORDERS, TABLE]]),
    compute("cs_follow", 3, PAGES, &[PLAIN, &[], &[], &[STATE, TABLE]]),
    compute("cs_answers", 1, PAGES, &[PLAIN, &[], &[], &[TABLE]]),
    compute(
        "cs_sizes",
        6,
        &[COMMON, VIEWS, STORE, include_str!("args.wgsl")],
        &[
            &[page_views(C), shadows(C), uniform_offset::<[u32; 4]>(2, C)],
            &[],
            &[storage_mut(2, C)],
            &[STATE, ORDERS, ARGS, SLOTS, TABLE],
        ],
    ),
    indirect(
        "cs_shadow_groups",
        3,
        GROUPED,
        &[&[page_views(C), shadows(C), draw_mask(C)], &[], &[], &[STATE, ORDERS, GROUPS]],
    ),
    indirect(
        "cs_shadow_instances",
        8,
        CULLING,
        &[
            CULL_VIEW,
            &[storage(0, C), storage(1, C)],
            &[storage_mut(0, C), storage_mut(2, C), storage_mut(3, C)],
            &[STATE, ORDERS, MOVES],
        ],
    ),
    indirect(
        "cs_node_cull",
        7,
        CULLING,
        &[
            CULL_VIEW,
            &[storage(0, C), storage(1, C), storage(2, C)],
            &[storage_mut(0, C), storage_mut(1, C), storage_mut(2, C), storage_mut(3, C)],
        ],
    ),
    indirect(
        "cs_cluster_cull",
        8,
        CULLING,
        &[
            CULL_VIEW,
            &[storage(0, C), storage(3, C), storage_mut(4, C)],
            &[storage_mut(1, C), storage_mut(2, C), storage_mut(4, C), storage_mut(5, C), storage_mut(6, C)],
        ],
    ),
    indirect(
        "cs_expand",
        8,
        &[COMMON, GEOMETRY, VIEWS, STORE, include_str!("expand.wgsl")],
        &[
            &[page_views(C), shadows(C), draw_mask(C)],
            &[storage(0, C), storage(1, C), storage(2, C), storage(3, C), storage(4, C)],
            &[],
            &[STATE, TABLE, PAIRS],
        ],
    ),
    indirect(
        "cs_triangles",
        8,
        DRAWING,
        &[
            &[page_views(C), shadows(C)],
            &[storage(0, C), storage(1, C), storage(2, C), storage(3, C), storage(4, C), storage(6, C)],
            &[],
            &[STATE, PAIRS],
        ],
    ),
    compute("cs_sway_free", 5, SWAYS, &[PLAIN, &[], &[], &[STATE, MASKS, SLOTS, ORDERS, TABLE]]),
    compute("cs_sway_give", 4, SWAYS, &[PLAIN, &[], &[], &[STATE, SLOTS, ORDERS, TABLE]]),
    compute("cs_field_clear", 2, SWAYS, &[PLAIN, &[], &[], &[SLOTS, FIELDS]]),
    indirect("cs_field_tops", 8, SWAYS, LEANING),
    indirect("cs_field_sums", 8, SWAYS, LEANING),
    compute("cs_field_spread", 2, SWAYS, &[PLAIN, &[], &[], &[SLOTS, FIELDS]]),
    draw("vs_clear_under", &[], &[DRAW_VIEW, TILES]),
    draw("vs_fill", &["fs_tile"], &[DRAW_VIEW, TILES_FROM]),
    draw("vs_clear", &[], &[DRAW_VIEW, TILES]),
    draw("vs_over", &["fs_tile"], &[DRAW_VIEW, TILES_FROM]),
    draw("vs_clear_plants", &[], &[DRAW_VIEW, TILES]),
    draw("vs_page", &["fs_page"], &[DRAW_VIEW, PAIR_GEOMETRY]),
    draw("vs_page_masked", &["fs_page_masked"], &[DRAW_VIEW, PAIR_GEOMETRY, MASKED_MATERIALS, MASKED_MAPS]),
    draw("vs_page_one", &["fs_page"], &[DRAW_VIEW, PAIR_GEOMETRY]),
    draw("vs_page_one_masked", &["fs_page_masked"], &[DRAW_VIEW, PAIR_GEOMETRY, MASKED_MATERIALS, MASKED_MAPS]),
    draw("vs_page_cut", &["fs_page"], &[DRAW_VIEW, PAIR_GEOMETRY]),
    draw("vs_page_cut_masked", &["fs_page_masked"], &[DRAW_VIEW, PAIR_GEOMETRY, MASKED_MATERIALS, MASKED_MAPS]),
    draw("vs_page_inside", &[], &[DRAW_VIEW, PAIR_GEOMETRY]),
    compute("cs_sway_rank", 3, SWAYS, &[PLAIN, &[], &[], &[STATE, MASKS, SLOTS]]),
    compute("cs_sway_cut", 1, SWAYS, &[PLAIN, &[], &[], &[STATE]]),
    compute("cs_sway_want", 2, SWAYS, &[PLAIN, &[], &[], &[STATE, SLOTS]]),
    compute("cs_sway_push", 3, SWAYS, &[PLAIN, &[], &[], &[SLOTS, TABLE, FIELDS]]),
    marking("cs_mark_near"),
    indirect("cs_hides", 4, HIDES, &[PLAIN, &[texture_depth(8, C)], &[], &[STATE, SLOTS, ORDERS, TABLE]]),
];

// Where `PASSES` holds each of them.
pub const FIND_CASTERS: usize = 0;
pub const GROUP_BOXES: usize = 1;
pub const TOUCH: usize = 2;
pub const MARK: usize = 3;
pub const ABOVE: usize = 4;
pub const WHOLE: usize = 5;
pub const SLOT_STATES: usize = 6;
pub const ASK: usize = 7;
pub const PLAN: usize = 8;
pub const LIST_PAGES: usize = 9;
pub const LIST_SLOTS: usize = 10;
pub const ASSIGN: usize = 11;
pub const UNDER: usize = 12;
pub const RANK: usize = 13;
pub const COLLECT: usize = 14;
pub const FOLLOW: usize = 15;
pub const ANSWERS: usize = 16;
pub const SIZES: usize = 17;
pub const GROUPS_SEEN: usize = 18;
pub const INSTANCES: usize = 19;
pub const NODES: usize = 20;
pub const CLUSTERS: usize = 21;
pub const EXPAND: usize = 22;
pub const TRIANGLES: usize = 23;
/// Places for plants, and how far the wind moves what is in them.
pub const SWAY_FREE: usize = 24;
pub const SWAY_GIVE: usize = 25;
pub const FIELD_CLEAR: usize = 26;
pub const FIELD_TOPS: usize = 27;
pub const FIELD_SUMS: usize = 28;
pub const FIELD_SPREAD: usize = 29;
/// Under the movers: pages set back to nothing, and pages copied from the atlas.
pub const CLEAR_UNDER: usize = 30;
pub const FILL: usize = 31;
/// In the atlas: pages set back to nothing, and pages copied from under the movers.
pub const CLEAR: usize = 32;
pub const OVER: usize = 33;
/// The same as the first of these for the places of plants.
pub const CLEAR_PLANTS: usize = 34;
/// Whole clusters, then triangles of clusters that reach far, then triangles that are cut. Of each the opaque ones
/// and the masked ones. For both atlases.
pub const DRAWS: usize = 35;
/// Whole opaque clusters that lie inside their page.
pub const DRAW_INSIDE: usize = 41;
/// Who gets a place for its plants, see `plant_key` in sways.wgsl.
pub const SWAY_RANK: usize = PASSES.len() - 6;
pub const SWAY_CUT: usize = PASSES.len() - 5;
pub const SWAY_WANT: usize = PASSES.len() - 4;
/// How far the wind of the frame moves the plants.
pub const SWAY_PUSH: usize = PASSES.len() - 3;
pub const MARK_NEAR: usize = PASSES.len() - 2;
/// How far the pages that were drawn let light through.
pub const HIDE: usize = PASSES.len() - 1;

pub enum Pipeline {
    Compute(horizon_gpu::ComputePipeline),
    Draw(horizon_gpu::RenderPipeline),
}

pub struct Stage {
    pub pipeline: Pipeline,
    layouts: Vec<horizon_gpu::BindGroupLayout>,
}

/// The pipelines, in the order of [`PASSES`].
pub fn stages(gpu: &Gpu) -> Vec<Stage> {
    let mut modules: Vec<(*const [&str], horizon_gpu::ShaderModule)> = vec![];
    let of_pass: Vec<_> = PASSES
        .iter()
        .map(|desc| {
            let known = modules.iter().position(|(shader, _)| std::ptr::eq(*shader, desc.shader));
            known.unwrap_or_else(|| {
                let source = horizon_gpu::ShaderSource::Wgsl(desc.source().into());
                let module = horizon_gpu::ShaderModuleDescriptor { label: Some(desc.entry), source };
                modules.push((desc.shader, crate::trial::our_module(&gpu.device, module)));
                modules.len() - 1
            })
        })
        .collect();
    // Pointers don't go to other threads.
    let modules: Vec<_> = modules.into_iter().map(|(_, module)| module).collect();
    at_once(PASSES.len(), |at| stage(gpu, &PASSES[at], &modules[of_pass[at]]))
}

fn stage(gpu: &Gpu, desc: &PassDesc, module: &horizon_gpu::ShaderModule) -> Stage {
    let layouts = desc.bind_group_layouts(&gpu.device);
    let layout = desc.pipeline_layout(&gpu.device, &layouts);
    let options = horizon_gpu::PipelineCompilationOptions::default;
    let pipeline = if desc.kind == PassKind::IndirectDraw {
        let mut depth = depth_state();
        // What sets pages back or copies them takes the place of whatever is there.
        if desc.also.first().map_or(desc.entry != "vs_page_inside", |entry| *entry == "fs_tile") {
            depth.depth_compare = Some(horizon_gpu::CompareFunction::Always);
        }
        Pipeline::Draw(gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
            label: Some(desc.entry),
            layout: Some(&layout),
            vertex: horizon_gpu::VertexState {
                module,
                entry_point: Some(desc.entry),
                compilation_options: options(),
                buffers: &[],
            },
            // Backs count too: a wall that is open behind still keeps the light out.
            primitive: Default::default(),
            depth_stencil: Some(depth),
            multisample: Default::default(),
            fragment: desc.also.first().map(|entry| horizon_gpu::FragmentState {
                module,
                entry_point: Some(entry),
                compilation_options: options(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        }))
    } else {
        Pipeline::Compute(gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
            label: Some(desc.entry),
            layout: Some(&layout),
            module,
            entry_point: Some(desc.entry),
            compilation_options: options(),
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        }))
    };
    Stage { pipeline, layouts }
}

/// Everything a binding can stand for.
pub struct Resources<'a> {
    pub scene: &'a SceneResources,
    pub targets: &'a ViewResources,
    pub pool: &'a super::Pool,
    pub(super) page_views: &'a Input,
    pub(super) shadows: &'a Input,
    pub cull_params: &'a horizon_gpu::Buffer,
    pub sizes: &'a horizon_gpu::Buffer,
    pub first_pairs: &'a horizon_gpu::Buffer,
}

impl<'a> Resources<'a> {
    /// `odd` is for the levels of nodes, which write the arguments of the next one into the other buffer.
    fn of(&self, stage: usize, group: usize, binding: u32, odd: bool) -> BindingResource<'a> {
        let (scene, pool) = (self.scene, self.pool);
        let culls = matches!(stage, INSTANCES | NODES | CLUSTERS);
        let buffer = match (group, binding) {
            (0, 0) => return self.page_views.binding(),
            (0, 1) => return self.shadows.binding(),
            (0, 2) if stage == MARK || stage == MARK_NEAR => &self.targets.uniform,
            (0, 2) => {
                let buffer = if culls {
                    self.cull_params
                } else if stage == SIZES {
                    self.sizes
                } else {
                    self.first_pairs
                };
                let size = horizon_gpu::BufferSize::new(size_of::<[u32; 4]>() as u64);
                return BindingResource::Buffer(horizon_gpu::BufferBinding { buffer, offset: 0, size });
            }
            (0, 3) => &pool.draw_mask,
            (1, 0) if stage == MARK || stage == MARK_NEAR => return BindingResource::TextureView(&self.targets.depth.view),
            (1, 0) => &scene.instances,
            (1, 1) if culls || stage == FIND_CASTERS => &scene.meshes,
            (1, 2) if culls || stage == FIND_CASTERS => &scene.bvh_nodes,
            (1, 3) if culls => &scene.headers,
            (1, 4) if culls => &scene.page_table,
            // geometry.wgsl, and what draw.wgsl adds.
            (1, 1) => &scene.headers,
            (1, 2) => &scene.page_table,
            (1, 3) => &scene.geometry_heap,
            (1, 4) => &pool.visible_clusters,
            (1, 5) => &pool.pairs,
            (1, 6) => &pool.slots,
            (1, 7) => &pool.orders,
            (1, 8) => return BindingResource::TextureView(if stage == FILL || stage == HIDE { &pool.atlas } else { &pool.under }),
            (2, 0) if culls => &scene.work_queue,
            (2, 1) if culls => &scene.cluster_queue,
            (2, 2) => &pool.counters,
            (2, 3) => &scene.node_args[usize::from(stage == NODES && !odd)],
            (2, 4) => &pool.visible_clusters,
            (2, 5) => &pool.raster_list,
            (2, 6) => &scene.requests,
            (2, 0) => &scene.materials,
            (2, 1) => &scene.instance_materials,
            (3, 0 | 3) => &scene.shadow_views,
            (3, 1) => &scene.shadow_table,
            (3, 16) => &pool.state,
            (3, 17) => &pool.masks,
            (3, 18) => &pool.slots,
            (3, 19) => &pool.orders,
            (3, 20) => &scene.shadow_table,
            (3, 21) => &pool.pairs,
            (3, 22) => &pool.boxes,
            (3, 23) => &pool.casters,
            (3, 24) => &pool.args,
            (3, 25) => &pool.groups,
            (3, 26) => &pool.moves,
            (3, 27) => &pool.fields,
            other => unreachable!("{} has no {other:?}", PASSES[stage].entry),
        };
        buffer.as_entire_binding()
    }
}

/// The groups of every stage, and those of the odd levels of nodes at the end.
pub fn bind_groups(gpu: &Gpu, stages: &[Stage], resources: &Resources<'_>, maps: &Maps) -> Vec<Vec<horizon_gpu::BindGroup>> {
    let one = |number: usize, odd: bool| {
        let groups = PASSES[number].groups.iter().zip(&stages[number].layouts).enumerate();
        let made = groups.map(|(group, (entries, layout))| {
            if group == 3 && matches!(PASSES[number].kind, PassKind::IndirectDraw) {
                return maps.bind_group(gpu, layout);
            }
            let entries: Vec<_> = entries
                .iter()
                .map(|e| horizon_gpu::BindGroupEntry {
                    binding: e.binding,
                    resource: resources.of(number, group, e.binding, odd),
                })
                .collect();
            gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
                label: Some(PASSES[number].entry),
                layout,
                entries: &entries,
            })
        });
        made.collect()
    };
    (0..stages.len()).map(|number| one(number, false)).chain([one(NODES, true)]).collect()
}
