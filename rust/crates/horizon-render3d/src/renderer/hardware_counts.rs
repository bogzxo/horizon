//! Optional single-frame first-pass census. Replay after submission so
//! the draw under test keeps its pipeline, attachments and early depth.
use super::*;

const WINDOW: u32 = 65535;
const TOTALS: u64 = 128 * 4;
const START: u64 = TOTALS + 65536 * 4;

fn read<const N: usize>(gpu: &Gpu, source: &horizon_gpu::Buffer, offset: u64) -> Option<[u32; N]> {
    let bytes = N as u64 * 4;
    let copy = Late::new(gpu, "hardware census", bytes);
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(source, offset, &copy.buffer, 0, bytes);
    gpu.queue.submit([encoder.finish()]);
    copy.state.store(Late::RECORDED, Ordering::Release);
    copy.map();
    gpu.device.poll(horizon_gpu::PollType::wait_indefinitely()).ok()?;
    copy.take(|data| std::array::from_fn(|i| bytemuck::pod_read_unaligned(&data[4*i..4*i+4])))?
}

/// The shader of the draw under test with what counts its pixels.
pub(super) fn source() -> String {
    crate::raster::vertex::PASSES[0].source() + include_str!("hardware_counts.wgsl")
}

pub(super) fn report(gpu: &Gpu, scene: &SceneResources, targets: &ViewResources, frame: u32) {
    use horizon_gpu::{BindingResource, BindGroupEntry, TextureFormat};
    let Some(lengths) = read::<2>(gpu, &scene.counters, u64::from(C_RASTER_P1) * 4) else { return };
    let capacity = lengths[0].max(lengths[1]).clamp(1, WINDOW);
    let tally = storage_buffer(gpu, "triangle samples", START + u64::from(capacity) * 124 * 16);
    let source = source();
    let device = &gpu.device;
    let module = device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
        label: Some("triangle samples"), source: horizon_gpu::ShaderSource::Wgsl(source.into()),
    });
    let format = TextureFormat::R8Unorm;
    let image = device.create_texture(&horizon_gpu::TextureDescriptor {
        label: Some("coverage"), format, usage: horizon_gpu::TextureUsages::RENDER_ATTACHMENT,
        size: targets.depth.texture.size(), mip_level_count: 1, sample_count: 1,
        dimension: horizon_gpu::TextureDimension::D2, view_formats: &[], texture_binding_view_dimension: None,
    }).create_view(&Default::default());
    let draw = device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
        label: Some("triangle coverage"), layout: None,
        vertex: horizon_gpu::VertexState { module: &module, entry_point: Some("sample_vs"),
            compilation_options: Default::default(), buffers: &[] },
        primitive: Default::default(), depth_stencil: None, multisample: Default::default(),
        fragment: Some(horizon_gpu::FragmentState { module: &module, entry_point: Some("sample_fs"),
            compilation_options: Default::default(), targets: &[Some(format.into())] }),
        multiview_mask: None, cache: None,
    });
    let reduce = device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
        label: Some("count triangles"), layout: None, module: &module, entry_point: Some("summarise"),
        compilation_options: Default::default(), cache: None,
    });
    let bind = |layout: horizon_gpu::BindGroupLayout, entries: &[BindGroupEntry<'_>]| {
        device.create_bind_group(&horizon_gpu::BindGroupDescriptor { label: Some("hardware counts"), layout: &layout, entries })
    };
    let mut geometry = geometry_entries(scene).to_vec();
    geometry.push(BindGroupEntry { binding: 5, resource: scene.raster_list.as_entire_binding() });
    geometry.push(BindGroupEntry { binding: 6, resource: scene.counters.as_entire_binding() });
    let materials = [
        BindGroupEntry { binding: 0, resource: scene.materials.as_entire_binding() },
        BindGroupEntry { binding: 1, resource: scene.instance_materials.as_entire_binding() },
    ];
    let vs = bind(draw.get_bind_group_layout(1), &geometry);
    let fs = bind(draw.get_bind_group_layout(2), &materials);
    let maps = scene.material_maps.bind_group(gpu, &draw.get_bind_group_layout(3));
    let triangles = bind(reduce.get_bind_group_layout(1), &geometry[..5]);
    let kinds = bind(reduce.get_bind_group_layout(2), &materials);
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.clear_buffer(&tally, 0, Some(TOTALS));
    for (bin, length) in [BIN_OPAQUE, BIN_MASKED].into_iter().zip(lengths) {
        for first in (0..length.min(VISIBLE_CAP)).step_by(WINDOW as usize) {
            let count = (length - first).min(WINDOW);
            let params = uniform_buffer(gpu, "triangle window", 16);
            let info = GpuRasterParams { bin, second_pass: 0, phase: first, pad: 0 };
            gpu.queue.write_buffer(&params, 0, bytemuck::bytes_of(&info));
            let entries = [
                BindGroupEntry { binding: 0, resource: targets.uniform.as_entire_binding() },
                BindGroupEntry { binding: 1, resource: params.as_entire_binding() },
                BindGroupEntry { binding: 2, resource: tally.as_entire_binding() },
                BindGroupEntry { binding: 3, resource: BindingResource::TextureView(&targets.depth.view) },
                BindGroupEntry { binding: 4, resource: BindingResource::TextureView(&targets.visibility.view) },
            ];
            let draw_view = bind(draw.get_bind_group_layout(0), &entries);
            let reduce_view = bind(reduce.get_bind_group_layout(0), &entries[..3]);
            encoder.clear_buffer(&tally, START, None);
            encoder.copy_buffer_to_buffer(&scene.raster_list, u64::from(bin * VISIBLE_CAP + first) * 4,
                &tally, TOTALS, u64::from(count) * 4);
            {
                let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                    label: Some("hardware coverage"),
                    color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                        view: &image, resolve_target: None, depth_slice: None,
                        ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::BLACK), store: horizon_gpu::StoreOp::Discard },
                    })], ..Default::default()
                });
                pass.set_pipeline(&draw);
                pass.set_bind_group(0, &draw_view, &[]);
                pass.set_bind_group(1, &vs, &[]);
                pass.set_bind_group(2, &fs, &[]);
                pass.set_bind_group(3, &maps, &[]);
                pass.draw(0..372, 0..count);
            }
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&reduce);
            pass.set_bind_group(0, &reduce_view, &[]);
            pass.set_bind_group(1, &triangles, &[]);
            pass.set_bind_group(2, &kinds, &[]);
            pass.dispatch_workgroups(count, 1, 1);
        }
    }
    gpu.queue.submit([encoder.finish()]);
    if let Some(rows) = read::<80>(gpu, &tally, 0) {
        eprintln!("HW1 frame={frame} lists={lengths:?} sent back reject empty hidden small union fragments cut won small_live outgoing incoming back_fragments masked behind_leaf");
        for (label, row) in ["leaves_near", "bark", "ground", "other", "leaves_far"].iter().zip(rows.chunks_exact(16)) {
            eprintln!("HW1 {label} {:?}", row);
        }
    }
}
