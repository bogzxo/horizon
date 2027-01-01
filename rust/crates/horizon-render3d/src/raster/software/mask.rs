//! Depth rejection owns the writable list. Only the dispatch counters
//! are interlocked. The later draw reads the list through a separate SRV.
use super::*;

pub(super) const PASS: PassDesc = PassDesc {
    entry: "cs_brick_mask", also: &[], kind: PassKind::IndirectCompute, max_storage: 8,
    shader: &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, SHAPE, MASK],
    groups: &[VIEW, &MASK_GEOMETRY, &[storage_mut(0, C)]],
};

pub(super) struct Mask {
    pub pipeline: horizon_gpu::ComputePipeline,
    pub geometry: horizon_gpu::BindGroupLayout,
    pub counters: horizon_gpu::Buffer,
    pub group: horizon_gpu::BindGroup,
}

impl Mask {
    pub fn new(gpu: &Gpu) -> Self {
        let layouts = PASS.bind_group_layouts(&gpu.device);
        let layout = PASS.pipeline_layout(&gpu.device, &layouts);
        let module = own_shader(&gpu.device, PASS.module());
        let pipeline = gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
            label: Some(PASS.entry),
            layout: Some(&layout),
            module: &module,
            entry_point: Some(PASS.entry),
            compilation_options: Default::default(),
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        let counters = crate::resources::args_buffer(gpu, "packed dispatch and counts", 32);
        let group = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some("packed dispatch and count"),
            layout: &layouts[2],
            entries: &[horizon_gpu::BindGroupEntry { binding: 0, resource: counters.as_entire_binding() }],
        });
        Self { pipeline, geometry: layouts[1].clone(), counters, group }
    }
}
