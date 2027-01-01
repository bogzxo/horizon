//! How far it is to the nearest window pane in a face of a light probe. The passes of the opaque image leave glass out, so a
//! probe in the street saw into the rooms and gave them its light.

use super::*;
use crate::at_once::{array_at_once, join};
use crate::capture::both_sides;

/// Metres. A smaller piece of a mesh is a bottle or a drinking glass, and a probe looks past those.
pub const LEAST: f32 = 0.25;

/// The pipelines, which stay when a world without glass lets go of everything else.
#[derive(Clone)]
pub struct Stages {
    layouts: [Vec<horizon_gpu::BindGroupLayout>; 3],
    args: horizon_gpu::ComputePipeline,
    list: horizon_gpu::ComputePipeline,
    draw: horizon_gpu::RenderPipeline,
}

pub struct Panes {
    stages: Stages,
    /// The clusters, and the arguments of the list and of the draw.
    buffers: [horizon_gpu::Buffer; 3],
    visibility: horizon_gpu::TextureView,
    pub depth: horizon_gpu::TextureView,
    no_layer: horizon_gpu::TextureView,
    /// With the generations of the scene and of the face.
    groups: Option<([u64; 2], [horizon_gpu::BindGroup; 5])>,
}

/// What stands for the depth of a world without glass, a single texel.
pub fn no_depth(gpu: &Gpu) -> horizon_gpu::TextureView {
    make_texture(gpu, "no glass", [1; 2], [1; 2], DEPTH_FORMAT, horizon_gpu::TextureUsages::empty()).create_view(&Default::default())
}

impl Stages {
    pub fn new(gpu: &Gpu) -> Self {
        let layouts = [ARGS_STAGE, LIST_STAGE, DRAW_STAGE].map(|stage| PASSES[stage].bind_group_layouts(&gpu.device));
        let module = |pass: &PassDesc, source: String| {
            let source = horizon_gpu::ShaderSource::Wgsl(source.into());
            gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor { label: Some(pass.entry), source })
        };
        let compute = |stage: usize| {
            let pass = &PASSES[stage];
            gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
                label: Some(pass.entry),
                layout: Some(&pass.pipeline_layout(&gpu.device, &layouts[stage])),
                module: &module(pass, pass.source().to_string()),
                entry_point: Some(pass.entry),
                compilation_options: Default::default(),
                cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
            })
        };
        let pass = &PASSES[DRAW_STAGE];
        const ALL: &str = "const LEAST = 0.0;";
        let source = both_sides(&pass.source());
        debug_assert_eq!(source.matches(ALL).count(), 1);
        let source = source.replace(ALL, &format!("const LEAST = {LEAST:?};"));
        let layout = pass.pipeline_layout(&gpu.device, &layouts[2]);
        let draw = || crate::raster::vertex::pipeline(gpu, pass, &layout, &module(pass, source), Default::default());
        let ([args, list], draw) = join(|| array_at_once(|at| compute([ARGS_STAGE, LIST_STAGE][at])), draw);
        Self { layouts, args, list, draw }
    }
}

impl Panes {
    pub fn is_needed(world: &RenderWorld3D) -> bool {
        world.materials.iter().any(is_glass)
    }

    pub fn new(gpu: &Gpu, side: u32, stages: &Stages) -> Self {
        use horizon_gpu::{BufferUsages as B, TextureUsages as U};
        let arguments = |label| {
            let usage = B::STORAGE | B::INDIRECT;
            gpu.device.create_buffer(&horizon_gpu::BufferDescriptor { label: Some(label), size: 16, usage, mapped_at_creation: false })
        };
        // The depth is sampled by later passes. The visibility attachment
        // only satisfies the output signature of this raster pipeline.
        let visibility = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
            label: Some("pane visibility"),
            size: horizon_gpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: horizon_gpu::TextureDimension::D2,
            format: VISIBILITY_FORMAT, usage: horizon_gpu::transient_attachment_usage(), view_formats: &[],
            texture_binding_view_dimension: None,
        });
        Self {
            stages: stages.clone(),
            buffers: [
                storage_buffer(gpu, "pane clusters", u64::from(VISIBLE_CAP) * 4),
                arguments("pane list arguments"),
                arguments("pane draw arguments"),
            ],
            visibility: visibility.create_view(&Default::default()),
            depth: make_texture(gpu, "pane depth", [side; 2], [1; 2], DEPTH_FORMAT, U::RENDER_ATTACHMENT).create_view(&Default::default()),
            no_layer: no_depth(gpu),
            groups: None,
        }
    }

    /// Behind the passes of a face, which leave the clusters of the masked bin.
    pub fn record(&mut self, ctx: &mut FrameContext<'_>) {
        let made_for = [ctx.scene.generation(), ctx.targets.generation()];
        if self.groups.as_ref().is_none_or(|(old, _)| *old != made_for) {
            self.groups = Some((made_for, self.bind(ctx)));
        }
        let Some((_, [args, list, layer, geometry, materials])) = &self.groups else { return };
        let pass = ctx.encoder.compute("panes");
        pass.set_pipeline(&self.stages.args);
        pass.set_bind_group(0, args, &[]);
        pass.dispatch_workgroups(1, 1, 1);
        let pass = ctx.encoder.compute("panes");
        pass.set_pipeline(&self.stages.list);
        pass.set_bind_group(0, list, &[]);
        pass.dispatch_workgroups_indirect(&self.buffers[1], 0);
        let mut pass = ctx.encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
            label: Some("nearest pane"),
            color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                view: &self.visibility,
                depth_slice: None,
                resolve_target: None,
                ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT), store: horizon_gpu::StoreOp::Discard },
            })],
            depth_stencil_attachment: Some(horizon_gpu::RenderPassDepthStencilAttachment {
                view: &self.depth,
                depth_ops: Some(horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(0.0), store: horizon_gpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.stages.draw);
        for (number, group) in (0..).zip([layer, geometry, materials]) {
            pass.set_bind_group(number, group, &[]);
        }
        pass.draw_indirect(&self.buffers[2], 0);
    }

    /// See [`Capture::let_go`](crate::capture::Capture::let_go).
    pub fn let_go(&mut self, scene: &SceneResources) {
        self.groups.take_if(|(made_for, _)| made_for[0] != scene.generation());
    }

    fn bind(&self, ctx: &FrameContext<'_>) -> [horizon_gpu::BindGroup; 5] {
        use BindingResource::TextureView;
        let scene = &*ctx.scene;
        let [clusters, list_args, draw_args] = &self.buffers;
        let layouts = &self.stages.layouts;
        let group = |layout: &horizon_gpu::BindGroupLayout, list: &[(u32, &horizon_gpu::Buffer)]| {
            let entries: Vec<_> = list.iter().map(|(at, buffer)| (*at, buffer.as_entire_binding())).collect();
            bind(ctx.gpu, "panes", layout, &entries)
        };
        let layer = [
            (0, ctx.targets.uniform.as_entire_binding()),
            (1, TextureView(&ctx.targets.depth.view)),
            (2, TextureView(&self.no_layer)),
        ];
        [
            group(&layouts[0][0], &[(0, &scene.counters), (1, list_args), (2, draw_args)]),
            group(
                &layouts[1][0],
                &[
                    (0, &scene.counters),
                    (2, draw_args),
                    (3, &scene.instances),
                    (4, &scene.visible_clusters),
                    (5, &scene.raster_list),
                    (6, clusters),
                ],
            ),
            bind(ctx.gpu, "panes", &layouts[2][0], &layer),
            group(
                &layouts[2][1],
                &[
                    (0, &scene.instances),
                    (1, &scene.headers),
                    (2, &scene.page_table),
                    (3, &scene.geometry_heap),
                    (4, &scene.visible_clusters),
                ],
            ),
            group(&layouts[2][2], &[(0, &scene.materials), (1, &scene.instance_materials), (2, clusters)]),
        ]
    }
}
