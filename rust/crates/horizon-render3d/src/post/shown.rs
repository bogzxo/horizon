//! Materials that no light falls on, see shown.wgsl. They look the same by day and at night, and as their brightness follows the
//! exposure, they don't count for it. A world without any has no pass and no pipeline for them.

use horizon_nanite::gpu::{CLASS_UNLIT, CLASSES, GpuMaterial, MATERIAL_SHOWN};
use horizon_gpu::{BindGroup, BindingResource};

use super::passes::*;
use super::{Post, Stage, draw_stage, stride};
use crate::RenderWorld3D;
use crate::frame::FrameContext;
use crate::resources::{Gpu, HDR_FORMAT};
use crate::sky::bind;

pub(super) fn is_wanted(world: &RenderWorld3D) -> bool {
    let is_shown = |m: &GpuMaterial| m.shader_class & (CLASSES - 1) == CLASS_UNLIT && m.flags & MATERIAL_SHOWN != 0;
    world.materials.iter().any(is_shown)
}

pub(super) struct Shown {
    /// Counts how bright everything else is.
    count: Stage,
    layout: horizon_gpu::BindGroupLayout,
    draw: horizon_gpu::RenderPipeline,
}

impl Shown {
    pub fn new(gpu: &Gpu) -> Self {
        let add = horizon_gpu::BlendComponent { src_factor: horizon_gpu::BlendFactor::One, dst_factor: horizon_gpu::BlendFactor::One, operation: horizon_gpu::BlendOperation::Add };
        let target = horizon_gpu::ColorTargetState {
            format: HDR_FORMAT,
            blend: Some(horizon_gpu::BlendState { color: add, alpha: add }),
            write_mask: horizon_gpu::ColorWrites::COLOR,
        };
        let (layout, draw) = draw_stage(gpu, &PASSES[SHOWN], target);
        Self { count: Stage::new(gpu, &PASSES[COUNT_LIT], true), layout, draw }
    }
}

/// Of one view.
pub(super) struct ShownGroups {
    count: BindGroup,
    draw: BindGroup,
}

impl Post {
    /// Adds their light to that of the lit surfaces, before there is fog over it.
    pub fn shown(&mut self, ctx: &mut FrameContext<'_>) {
        if !is_wanted(ctx.world) || !self.ready_to_show(ctx) {
            return;
        }
        let view = &self.views[ctx.view_index];
        // The exposure of the last frame is as good as this one's, unless the picture is a new one. Then what is there without the
        // fog has to do for a frame.
        if !ctx.view.settings.auto_exposure {
            let Some((_, _, groups)) = self.ready(ctx) else { return };
            self.run(ctx.encoder.compute("exposure"), ADAPT, &groups.adapt, [1, 1]);
        } else if view.cuts || view.measured.is_none() {
            self.measure_lit(ctx);
        }
        let (Some(shown), Some(groups)) = (self.shown.made(), &self.views[ctx.view_index].shown) else { return };
        let mut pass = ctx.encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
            label: Some("unlit colours"),
            color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                view: &ctx.targets.hdr.view,
                depth_slice: None,
                resolve_target: None,
                ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Load, store: horizon_gpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&shown.draw);
        pass.set_bind_group(0, &groups.draw, &[]);
        pass.draw(0..3, 0..1);
    }

    /// The exposure of a picture with such materials. It has to be found before glass takes the place of what says where they are.
    pub fn exposure_without_shown(&mut self, ctx: &mut FrameContext<'_>) {
        if ctx.view.settings.auto_exposure && is_wanted(ctx.world) && self.ready_to_show(ctx) && self.measure_lit(ctx) {
            self.views[ctx.view_index].measured = Some(ctx.frame);
        }
    }

    fn measure_lit(&self, ctx: &mut FrameContext<'_>) -> bool {
        let (Some(shown), Some((view, _, groups))) = (self.shown.made(), self.ready(ctx)) else { return false };
        let Some(own) = &view.shown else { return false };
        let [width, height] = ctx.targets.size;
        let stride = stride(width.min(height));
        let pass = ctx.encoder.compute("exposure");
        shown.count.run(pass, &own.count, [width.div_ceil(stride), height.div_ceil(stride)]);
        self.run(pass, ADAPT, &groups.adapt, [1, 1]);
        true
    }

    /// Whether the pipelines are there. The groups of the view are then too.
    fn ready_to_show(&mut self, ctx: &mut FrameContext<'_>) -> bool {
        self.prepare(ctx);
        let Some(shown) = self.shown.get(ctx.gpu, |gpu| Box::new(Shown::new(gpu))) else { return false };
        let view = &mut self.views[ctx.view_index];
        if view.shown.is_none() {
            use BindingResource::TextureView as Texture;
            let targets = &*ctx.targets;
            let (inputs, counted) = (view.inputs.binding(), view.counted.as_entire_binding());
            let [params, depth] = [Texture(&targets.gb_params.view), Texture(&targets.depth.view)];
            let count = [(0, inputs.clone()), (1, counted.clone()), (2, Texture(&targets.hdr.view)), (3, params.clone()), (4, depth.clone())];
            let draw = [(0, inputs), (1, counted), (2, Texture(&targets.gb_color.view)), (3, params), (4, depth)];
            view.shown = Some(ShownGroups {
                count: bind(ctx.gpu, "exposure without unlit colours", &shown.count.layout, &count),
                draw: bind(ctx.gpu, "unlit colours", &shown.layout, &draw),
            });
        }
        true
    }
}
