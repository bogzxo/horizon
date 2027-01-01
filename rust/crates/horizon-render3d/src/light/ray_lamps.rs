//! Swap only the local-light visibility estimator. The froxel masks,
//! tile sharing and reconstruction are the same as for atlas shadows.
use super::*;
use horizon_gpu::{BindGroup, BindGroupLayout, ComputePipeline, RayScene};

const TRACED: PassDesc = PassDesc {
    shader: &[
        "enable wgpu_ray_query;\n",
        COMMON,
        TYPES,
        SHADOW,
        FROXEL_GRID,
        ARRIVING,
        COUNTED,
        SHADOW_BITS,
        include_str!("tile_reach.wgsl"),
        HIDDEN,
        CLOUDS,
        TILE_BITS,
        include_str!("ray_lamps.wgsl"),
    ],
    ..PASSES[BITS]
};

pub(super) struct Lamps {
    pipeline: ComputePipeline,
    layout: BindGroupLayout,
    bound: Option<(RayScene, BindGroup)>,
}

impl Lamps {
    pub(super) fn new(gpu: &Gpu, mut layouts: Vec<BindGroupLayout>) -> Self {
        let label = Some("Ray-traced local shadows");
        // The standard mask pass leaves group 2 free.
        let layout = gpu.device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
            label,
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: C,
                ty: horizon_gpu::BindingType::AccelerationStructure { vertex_return: false },
                count: None,
            }],
        });
        layouts[2] = layout.clone();
        let pipeline = gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
            label,
            layout: Some(&TRACED.pipeline_layout(&gpu.device, &layouts)),
            module: &own_shader(&gpu.device, TRACED.module()),
            entry_point: Some(TRACED.entry),
            compilation_options: horizon_gpu::PipelineCompilationOptions {
                constants: WITH_PLANTS,
                zero_initialize_workgroup_memory: false,
            },
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        Self { layout, pipeline, bound: None }
    }

    pub(super) fn get<'a>(
        late: &'a mut Late<Self>,
        gpu: &Gpu,
        layouts: &[BindGroupLayout],
        scene: Option<&RayScene>,
        wanted: bool,
    ) -> Option<(&'a ComputePipeline, &'a BindGroup)> {
        // Drop the previous acceleration structure even if the last view is
        // no longer tracing. Never hold a discarded scene across levels.
        if let Some(p) = late.made_mut()
            && p.bound.as_ref().is_some_and(|(old, _)| Some(old) != scene)
        {
            p.bound = None;
        }
        let scene = scene.filter(|_| wanted)?;
        if late.made().is_none() {
            let layouts = layouts.to_vec();
            late.get(gpu, move |gpu| Self::new(gpu, layouts))?;
        }
        let p = late.made_mut()?;
        if !p.pipeline.is_valid() {
            return None;
        }
        let (_, group) = p.bound.get_or_insert_with(|| {
            let group = bind(gpu, "Lamp occluders", &p.layout, &[(0, scene.as_binding())]);
            (scene.clone(), group)
        });
        Some((&p.pipeline, group))
    }
}

#[test]
fn traced_visibility_validates() {
    let source = TRACED.source();
    let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
}
