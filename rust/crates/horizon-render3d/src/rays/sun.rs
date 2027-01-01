use super::*;
use crate::{frame::FrameContext, inputs::Input, resources::Target, sky::bind};
use horizon_gpu::{BindingResource::TextureView, ComputePipeline};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SunTrace {
    to_sun: [f32; 3],
    reach: f32,
    radius: f32,
    phase: u32,
    bend: u32,
    padding: u32,
}

pub(crate) struct RaySun {
    pub scene: RayScene,
    pub visibility: Target,
    input: Input,
    group: horizon_gpu::BindGroup,
}

fn make(gpu: &Gpu) -> ComputePipeline {
    let source =
        crate::shaders::compose(&["enable wgpu_ray_query;\n", crate::shaders::COMMON, include_str!("sun.wgsl")]);
    let label = Some("Native ray sun shadows");
    let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
        label,
        source: horizon_gpu::ShaderSource::Wgsl(source.into()),
    });
    gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
        label,
        layout: None,
        module: &module,
        entry_point: Some("trace_sun"),
        compilation_options: Default::default(),
        cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
    })
}

impl RayWorld {
    pub fn sun_scene(&self, ctx: &FrameContext<'_>) -> Option<&RayScene> {
        if ctx.targets.capture
            || !ctx.view.settings.rays.sun_shadows
            || !self.stats.sun_shadows
            || ctx.environment().flags & SUN_SHADOWS == 0
            || !ctx.seen_environment().sun_color.iter().any(|&v| v > 0.)
            || self.sun.as_ref().is_some_and(|program| !program.is_valid())
            || Vec3::from_array(ctx.seen_environment().sun_direction).try_normalize().is_none()
        {
            return None;
        }
        self.scene.as_ref()
    }

    pub fn prepare_sun(&mut self, ctx: &FrameContext<'_>) {
        if self.sun.is_none() && self.sun_scene(ctx).is_some() {
            self.sun = Some(make(ctx.gpu));
        }
        if self.sun.as_ref().is_some_and(|program| !program.is_valid()) {
            self.stats.sun_shadows = false;
            self.stats.status = RayStatus3D::Limited;
        }
    }
}

impl RaySun {
    pub fn new(
        ctx: &FrameContext<'_>,
        scene: &RayScene,
        program: &ComputePipeline,
        bend: Option<&horizon_gpu::TextureView>,
    ) -> Self {
        let gpu = ctx.gpu;
        let visibility = Target::new(
            gpu,
            "Traced sun",
            ctx.targets.size,
            1,
            horizon_gpu::TextureFormat::R32Float,
            horizon_gpu::TextureUsages::STORAGE_BINDING,
        );
        let input = Input::of::<SunTrace>(gpu);
        let group = bind(
            gpu,
            "Traced sun",
            &program.get_bind_group_layout(0),
            &[
                (0, ctx.targets.uniform.as_entire_binding()),
                (1, input.binding()),
                (2, scene.as_binding()),
                (3, TextureView(&ctx.targets.depth.view)),
                (4, TextureView(&ctx.targets.gb_normal.view)),
                (5, TextureView(bend.unwrap_or(&ctx.targets.gb_params.view))),
                (6, TextureView(&visibility.view)),
                (7, TextureView(&ctx.targets.gb_params.view)),
            ],
        );
        Self { scene: scene.clone(), visibility, input, group }
    }
    pub fn record(&self, ctx: &mut FrameContext<'_>, pipeline: &ComputePipeline, bend: bool) {
        let sun = ctx.seen_environment();
        let radius = if ctx.view.settings.taa { (1. - sun.sun_cos_radius.powi(2)).max(0.).sqrt() } else { 0. };
        let params = SunTrace {
            to_sun: (-Vec3::from_array(sun.sun_direction).normalize()).into(),
            reach: ctx.view.settings.rays.reach(),
            radius,
            phase: ctx.frame % 64,
            bend: bend.into(),
            padding: 0,
        };
        ctx.give(&self.input, bytemuck::bytes_of(&params));
        let pass = ctx.encoder.compute("Traced sun");
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        let [w, h] = ctx.targets.size;
        pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
        ctx.part("ray sun shadows");
    }
}
