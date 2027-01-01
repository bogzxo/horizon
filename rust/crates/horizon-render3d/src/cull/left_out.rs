//! What culling leaves out of a view and why, for [`DebugView::Culling`](crate::DebugView::Culling) and for
//! [`View3D::count_culling`]. It goes through the scene once more with pipelines and lists of its own, after everything is drawn, so
//! the passes of culling itself do nothing for it.

use std::sync::atomic::Ordering;

use horizon_nanite::gpu::{C_CLUSTERS, C_VISIBLE};

use super::*;
use crate::api::{Culled3D, CullingCounts, ShadowCulling};
use crate::renderer::Late as Answer;
use crate::resources::args_buffer;

/// The most clusters that are drawn of those left out. The limit of the list is a matter of time: each is drawn by vertex pulling.
pub const MOST: u32 = 131_072;
/// Where the arguments of the draw are in [`LeftOut::args`].
pub const DRAW_AT: u64 = ARGS_BYTES;

/// Words of the counters: where those of left_out.wgsl start, how many there are, and the one that stays from frame to frame.
const C_WHY: u32 = 48;
const REASONS: u32 = 5;
const C_THIN: u32 = 58;
const COUNTERS: u32 = 64;
/// What is read back: both sets of reasons, and then these words of the shadows' counters.
const OF_SHADOWS: [u32; 3] = [C_NODES_P1, C_CLUSTERS + 1, C_VISIBLE];
const ANSWER: u64 = (2 * REASONS as u64 + OF_SHADOWS.len() as u64) * 4;

const SHADER: &[&str] = &[COMMON, CAMERA, crate::shaders::GUSTS, DETAIL, CULL, include_str!("left_out.wgsl")];
const SCENE: &[BindGroupLayoutEntry] = &[storage(0, C), storage(3, C), storage_mut(4, C)];

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_left_out",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 7,
        shader: SHADER,
        groups: &[VIEW, SCENE, &[storage_mut(1, C), storage_mut(2, C), storage_mut(4, C), storage_mut(5, C)]],
    },
    PassDesc {
        entry: "cs_left_out_args",
        also: &["cs_left_out_draw"],
        kind: PassKind::Compute,
        max_storage: 5,
        shader: SHADER,
        groups: &[VIEW, SCENE, &[storage_mut(2, C), storage_mut(7, C)]],
    },
];

/// The shader that leaves nothing out and says why it would.
fn that_asks_why(source: &str) -> String {
    const ONE: &str = "const LEFT_OUT = false;";
    debug_assert_eq!(source.matches(ONE).count(), 1);
    source.replace(ONE, "const LEFT_OUT = true;")
}

pub struct LeftOut {
    instances: Stage,
    nodes: Stage,
    args_of_clusters: Stage,
    clusters: Stage,
    args_of_draw: Stage,
    counters: horizon_gpu::Buffer,
    node_args: [horizon_gpu::Buffer; 2],
    /// Of the dispatch over the clusters, and at [`DRAW_AT`] of the draw.
    pub args: horizon_gpu::Buffer,
    /// The clusters that were left out, and why each was, as `cull.wgsl` numbers it.
    pub listed: horizon_gpu::Buffer,
    pub reasons: horizon_gpu::Buffer,
    /// What was counted, on its way.
    answers: [Answer; 4],
    counted: Option<Culled3D>,
}

impl LeftOut {
    pub(super) fn new(gpu: &Gpu) -> Self {
        let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some("left_out.wgsl"),
            source: horizon_gpu::ShaderSource::Wgsl(that_asks_why(&PASSES[0].source()).into()),
        });
        let [own, args] = [&PASSES[0], &PASSES[1]];
        let entries = [
            (&super::PASSES[INSTANCES], super::PASSES[INSTANCES].entry),
            (&super::PASSES[NODES], super::PASSES[NODES].entry),
            (args, args.entry),
            (own, own.entry),
            (args, args.also[0]),
        ];
        let stages = at_once(entries.len(), |at| Stage::of(gpu, entries[at].0, entries[at].1, &module));
        let Ok([instances, nodes, args_of_clusters, clusters, args_of_draw]) = <[Stage; 5]>::try_from(stages) else {
            unreachable!("there are five entries")
        };
        let answer = |_| Answer::new(gpu, "what culling counted", ANSWER);
        Self {
            instances,
            nodes,
            args_of_clusters,
            clusters,
            args_of_draw,
            counters: storage_buffer(gpu, "counters of what is left out", u64::from(COUNTERS) * 4),
            node_args: ["even", "odd"].map(|_| args_buffer(gpu, "node args of what is left out", u64::from(crate::resources::NODE_ARGS) * ARGS_BYTES)),
            args: args_buffer(gpu, "args of what is left out", 2 * ARGS_BYTES),
            listed: storage_buffer(gpu, "clusters left out", u64::from(MOST) * 8),
            reasons: storage_buffer(gpu, "why clusters are left out", u64::from(MOST) * 4),
            answers: [0; 4].map(answer),
            counted: None,
        }
    }

    /// Of a frame two or three frames ago.
    pub fn counted(&self) -> Option<Culled3D> {
        self.counted
    }

    /// What was counted when nobody counts any more is of no use to anybody.
    pub(super) fn forget(&mut self) {
        self.counted = None;
    }

    /// Takes in what the frames before counted. It has to be before the first view of a frame records anything of its own.
    fn receive(&mut self) {
        let read = |bytes: &[u8]| {
            let words: Vec<u32> = bytemuck::pod_collect_to_vec(bytes);
            let of = |from: usize| CullingCounts {
                drawn: words[from],
                outside: words[from + 1],
                occluded: words[from + 2],
                backfacing: words[from + 3],
                too_small: words[from + 4],
            };
            let last = 2 * REASONS as usize;
            let shadows = ShadowCulling { objects_drawn: words[last], clusters_tested: words[last + 1], clusters_drawn: words[last + 2] };
            Culled3D { objects: of(0), clusters: of(REASONS as usize), shadows }
        };
        for answer in &self.answers {
            answer.map();
            if let Some(counted) = answer.take(read) {
                self.counted = counted.or(self.counted);
            }
        }
    }

    /// `view` is the group that culling itself has for this view, with the frozen camera if there is one. The HZB is that of the depth
    /// that was drawn, and the queues of the scene are free by now.
    pub(super) fn record(&mut self, ctx: &mut FrameContext<'_>, view: &horizon_gpu::BindGroup, stride: u32) {
        let (gpu, scene) = (ctx.gpu, &*ctx.scene);
        if ctx.view_index == 0 {
            self.receive();
        }
        let bind = |stage: &Stage, group, buffers: &[(u32, &horizon_gpu::Buffer)]| {
            let entries: Vec<_> = buffers.iter().map(|(at, b)| (*at, b.as_entire_binding())).collect();
            stage.bind(gpu, group, &entries)
        };
        let of_instances = [
            bind(&self.instances, 1, &[(0, &scene.instances), (1, &scene.meshes), (2, &scene.bvh_nodes)]),
            bind(&self.instances, 2, &[(0, &scene.work_queue), (2, &self.counters), (3, &self.node_args[0])]),
        ];
        let of_nodes = bind(&self.nodes, 1, &[(0, &scene.instances), (1, &scene.meshes), (2, &scene.bvh_nodes)]);
        // A level writes the arguments of the next one, which are in the other buffer.
        let levels = [1, 0].map(|args: usize| {
            bind(&self.nodes, 2, &[(0, &scene.work_queue), (1, &scene.cluster_queue), (2, &self.counters), (3, &self.node_args[args])])
        });
        let of_clusters = [
            bind(&self.clusters, 1, &[(0, &scene.instances), (3, &scene.headers), (4, &scene.page_table)]),
            bind(&self.clusters, 2, &[(1, &scene.cluster_queue), (2, &self.counters), (4, &self.listed), (5, &self.reasons)]),
        ];
        let of_args = bind(&self.args_of_draw, 2, &[(2, &self.counters), (7, &self.args)]);

        ctx.encoder.clear_buffer(&self.counters, 0, Some(u64::from(C_THIN) * 4));
        for args in &self.node_args {
            ctx.encoder.copy_buffer_to_buffer(&scene.args_template, 0, args, 0, args.size());
        }
        let count = scene.instances_of(ctx.world);
        let depth = ctx.bvh_levels.min(MAX_BVH_LEVELS).div_ceil(2);
        let first = Occlusion::First;
        let compute = ctx.encoder.compute("what is left out");
        compute.set_pipeline(&self.instances.pipeline);
        compute.set_bind_group(0, view, &[instance_slot(first) * stride]);
        compute.set_bind_group(1, &of_instances[0], &[]);
        compute.set_bind_group(2, &of_instances[1], &[]);
        compute.dispatch_workgroups(count.div_ceil(64), 1, 1);
        compute.set_pipeline(&self.nodes.pipeline);
        compute.set_bind_group(1, &of_nodes, &[]);
        for level in 0..depth {
            let odd = level as usize & 1;
            compute.set_bind_group(0, view, &[node_slot(first, level) * stride]);
            compute.set_bind_group(2, &levels[odd], &[]);
            compute.dispatch_workgroups_indirect(&self.node_args[odd], u64::from(node_counter(first, level)) * ARGS_BYTES);
        }
        compute.set_bind_group(0, view, &[cluster_slot(first) * stride]);
        compute.set_bind_group(1, &of_clusters[0], &[]);
        for (stage, group) in [(&self.args_of_clusters, &of_args), (&self.clusters, &of_clusters[1]), (&self.args_of_draw, &of_args)] {
            compute.set_pipeline(&stage.pipeline);
            compute.set_bind_group(2, group, &[]);
            if std::ptr::eq(stage, &self.clusters) {
                compute.dispatch_workgroups_indirect(&self.args, 0);
            } else {
                compute.dispatch_workgroups(1, 1, 1);
            }
        }
        if ctx.view_index == 0
            && let Some(answer) = self.answers.iter().find(|answer| answer.state() == Answer::FREE)
        {
            let reasons = u64::from(2 * REASONS) * 4;
            ctx.encoder.copy_buffer_to_buffer(&self.counters, u64::from(C_WHY) * 4, &answer.buffer, 0, reasons);
            match &scene.shadow_news.counters {
                Some(counters) => (0..).zip(OF_SHADOWS).for_each(|(at, word): (u64, u32)| {
                    ctx.encoder.copy_buffer_to_buffer(counters, u64::from(word) * 4, &answer.buffer, reasons + at * 4, 4);
                }),
                None => ctx.encoder.clear_buffer(&answer.buffer, reasons, None),
            }
            answer.state.store(Answer::RECORDED, Ordering::Release);
        }
    }
}
