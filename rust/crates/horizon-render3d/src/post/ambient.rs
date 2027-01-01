//! Ambient visibility of the opaque ray scene. Both estimators write the
//! same bent normal and occluded fraction, so they share all the history,
//! edge-aware filtering and lighting code.
use super::*;
use crate::{
    rays::RayWorld,
    shaders::{COMMON, GTAO},
};
use horizon_gpu::{BindGroup, BindGroupLayout, ComputePipeline, RayScene, ShaderStages};

fn source() -> String {
    crate::shaders::compose(&[
        "enable wgpu_ray_query;\n",
        COMMON,
        include_str!("state.wgsl"),
        GTAO,
        include_str!("ambient.wgsl"),
    ])
}

pub(super) struct Ambient {
    pipeline: ComputePipeline,
    layout: BindGroupLayout,
    bound: Option<(RayScene, BindGroup)>,
}

impl Ambient {
    pub(super) fn new(gpu: &Gpu, screen: BindGroupLayout) -> Self {
        let label = Some("Ray-traced ambient occlusion");
        let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label,
            source: horizon_gpu::ShaderSource::Wgsl(source().into()),
        });
        let layout = gpu.device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
            label,
            entries: &[horizon_gpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::COMPUTE,
                ty: horizon_gpu::BindingType::AccelerationStructure { vertex_return: false },
                count: None,
            }],
        });
        let pipeline = gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
            label,
            layout: Some(&PASSES[OCCLUSION].pipeline_layout(&gpu.device, &[screen, layout.clone()])),
            module: &module,
            entry_point: Some("trace_ambient"),
            compilation_options: Default::default(),
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        Self { pipeline, layout, bound: None }
    }

    pub(super) fn dispatch(&self, pass: &mut horizon_gpu::ComputePass<'_>, first: &BindGroup, [w, h]: [u32; 2]) {
        let (_, scene) = self.bound.as_ref().expect("prepared the ray scene");
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, first, &[]);
        pass.set_bind_group(1, scene, &[]);
        pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
    }
}

impl Post {
    pub(super) fn ambient_ready(&mut self, ctx: &FrameContext<'_>, world: &mut RayWorld) -> bool {
        if world.scene.is_none() || !ctx.world.views.iter().any(|v| v.settings.gtao && v.settings.rays.occlusion) {
            if let Some(p) = self.ambient.made_mut() {
                p.bound = None;
            }
            return false;
        }
        if !ctx.view.settings.gtao || !ctx.view.settings.rays.occlusion || ctx.targets.capture {
            return false;
        }
        let Some(scene) = &world.scene else { return false };
        let layout = self.stages[OCCLUSION].layout.clone();
        let Some(p) = self.ambient.get(ctx.gpu, move |gpu| Ambient::new(gpu, layout)) else {
            return false;
        };
        if !p.pipeline.is_valid() {
            world.stats.status = crate::RayStatus3D::Limited;
            return false;
        }
        if p.bound.as_ref().is_none_or(|(old, _)| old != scene) {
            let group = bind(ctx.gpu, "Ambient occluders", &p.layout, &[(0, scene.as_binding())]);
            p.bound = Some((scene.clone(), group));
        }
        true
    }
}

#[test]
fn ambient_shader_validates() {
    let s = source();
    let module = naga::front::wgsl::parse_str(&s).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&s)));
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .unwrap();
}
