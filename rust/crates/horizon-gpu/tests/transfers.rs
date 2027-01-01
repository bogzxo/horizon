#![cfg(not(target_arch = "wasm32"))]

use horizon_gpu::*;
use std::sync::mpsc;

fn open() -> (Device, Queue) {
    open_with(Features::empty())
}

fn open_with(optional_features: Features) -> (Device, Queue) {
    let wanted = std::env::var("WGPU_BACKEND").unwrap_or_default();
    let mut desc = InstanceDescriptor::new_without_display_handle().with_env();
    if wanted.is_empty() {
        desc.backends = if cfg!(windows) { Backends::DX12 } else { Backends::PRIMARY };
    }
    let instance = Instance::new(desc);
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let info = adapter.get_info();
    eprintln!("Horizon native adapter {:?} {}", info.backend, info.name);
    if !wanted.is_empty() {
        assert_eq!(format!("{:?}", info.backend).to_lowercase(), wanted);
    }
    let required_features = if adapter.features().contains(optional_features) {
        optional_features
    } else {
        eprintln!("This adapter cannot record encoder timestamps. Testing dispatch dependencies without timestamps.");
        Features::empty()
    };
    pollster::block_on(adapter.request_device(&DeviceDescriptor { required_features, ..Default::default() })).unwrap()
}

fn buffer(device: &Device, size: u64, read: bool) -> Buffer {
    device.create_buffer(&BufferDescriptor {
        label: Some("transfer test"),
        size,
        mapped_at_creation: false,
        usage: BufferUsages::COPY_DST | if read { BufferUsages::MAP_READ } else { BufferUsages::COPY_SRC },
    })
}

fn read(device: &Device, buffer: &Buffer) -> Vec<u8> {
    let (send, recv) = mpsc::channel();
    let nested = device.clone();
    buffer.map_async(MapMode::Read, .., move |result| {
        nested.poll(PollType::Poll).unwrap();
        send.send(result).unwrap();
    });
    device.poll(PollType::wait_indefinitely()).unwrap();
    recv.recv().unwrap().unwrap();
    let answer = buffer.get_mapped_range(..).unwrap().to_vec();
    buffer.unmap();
    answer
}

#[test]
#[ignore = "native GPU"]
fn uploads_are_ordered_before_copies_and_live_to_the_fence() {
    let (device, queue) = open();
    let dst = buffer(&device, 64, true);
    for i in 0..48u8 {
        let source = buffer(&device, 64, false);
        let mut unused = device.create_command_encoder(&Default::default());
        unused.clear_buffer(&source, 0, None);
        drop(unused);
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&source, 0, &dst, 0, 64);
        queue.write_buffer(&source, 4, &[i; 24]);
        queue.write_buffer(&source, 12, &[i + 1; 8]);
        queue.submit([encoder.finish()]).unwrap();
        drop(source);
        let mut want = vec![0; 64];
        want[4..28].fill(i);
        want[12..20].fill(i + 1);
        assert_eq!(read(&device, &dst), want);
    }
    let stats = queue.stats();
    assert_eq!(stats.submissions, 48);
    assert_eq!(stats.completed, stats.submissions);
    assert_eq!(stats.upload_pages, 1);
    assert_eq!(stats.encoders, 1);
}

#[test]
#[ignore = "native GPU"]
fn odd_rows_partial_volume_and_array_uploads_respect_both_strides() {
    let (device, queue) = open();
    for dimension in [TextureDimension::D3, TextureDimension::D2] {
        // Reuse the same allocation class. Unwritten regions must be zero
        // even when the previous allocation contained a complete upload.
        for initial in [101, 0] {
            let size = Extent3d { width: 37, height: 10, depth_or_array_layers: 5 };
            let image = device.create_texture(&TextureDescriptor {
                label: Some("partial write"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension,
                format: TextureFormat::R8Unorm,
                usage: TextureUsages::COPY_SRC | TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            if initial != 0 {
                queue.write_texture(
                    image.as_image_copy(),
                    &vec![initial; 37 * 10 * 5],
                    TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(37), rows_per_image: Some(10) },
                    size,
                );
                queue.submit([]).unwrap();
            }
            let region = Extent3d { width: 13, height: 6, depth_or_array_layers: 3 };
            let pixels = (0..600).map(|n| (n % 251) as u8).collect::<Vec<_>>();
            queue.write_texture(
                TexelCopyTextureInfo { origin: Origin3d { x: 8, y: 2, z: 1 }, ..image.as_image_copy() },
                &pixels,
                TexelCopyBufferLayout { offset: 7, bytes_per_row: Some(19), rows_per_image: Some(9) },
                region,
            );
            let readback = buffer(&device, 256 * 10 * 5, true);
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                image.as_image_copy(),
                TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: Some(10) },
                },
                size,
            );
            queue.submit([encoder.finish()]).unwrap();
            drop(image);
            let bytes = read(&device, &readback);
            for z in 0..5 {
                for y in 0..10 {
                    for x in 0..37 {
                        let expected = if (1..4).contains(&z) && (2..8).contains(&y) && (8..21).contains(&x) {
                            pixels[7 + (z - 1) * 9 * 19 + (y - 2) * 19 + x - 8]
                        } else {
                            initial
                        };
                        assert_eq!(bytes[(10 * z + y) * 256 + x], expected, "{dimension:?} {x} {y} {z}");
                    }
                }
            }
        }
    }
}

#[test]
#[ignore = "native GPU, encoder timestamps when supported"]
fn dependent_dispatches_rebind_only_the_changed_offsets_and_resolve_sparse_timers() {
    let (device, queue) = open_with(Features::TIMESTAMP_QUERY | Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
    let shader = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("offset test"),
        source: ShaderSource::Wgsl(
            r#"
            @group(0) @binding(0) var<uniform> addend: u32;
            @group(0) @binding(1) var<storage,read_write> result: u32;
            @compute @workgroup_size(1) fn main() { result = 3u * result + addend; }
        "#
            .into(),
        ),
    });
    let mut entries = [BindGroupLayoutEntry {
        binding: 0,
        visibility: ShaderStages::COMPUTE,
        count: None,
        ty: BindingType::Buffer {
            ty: BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: BufferSize::new(4),
        },
    }; 2];
    entries[1].binding = 1;
    entries[1].ty = BindingType::Buffer {
        ty: BufferBindingType::Storage { read_only: false },
        has_dynamic_offset: false,
        min_binding_size: None,
    };
    let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor { label: None, entries: &entries });
    let signature = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        bind_group_layouts: &[Some(&layout)],
        ..Default::default()
    });
    let pipeline = device.create_compute_pipeline(&ComputePipelineDescriptor {
        label: None,
        layout: Some(&signature),
        module: &shader,
        entry_point: None,
        compilation_options: Default::default(),
        cache: None,
    });
    let table = device.create_buffer(&BufferDescriptor {
        label: None,
        size: 512,
        usage: BufferUsages::COPY_DST | BufferUsages::UNIFORM,
        mapped_at_creation: false,
    });
    queue.write_buffer(&table, 0, &2u32.to_le_bytes());
    queue.write_buffer(&table, 256, &5u32.to_le_bytes());
    let result = device.create_buffer(&BufferDescriptor {
        label: None,
        size: 4,
        usage: BufferUsages::COPY_SRC | BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let group = device.create_bind_group(&BindGroupDescriptor {
        label: None,
        layout: &layout,
        entries: &[
            BindGroupEntry { binding: 1, resource: result.as_entire_binding() },
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::Buffer(BufferBinding {
                    buffer: &table,
                    offset: 0,
                    size: BufferSize::new(4),
                }),
            },
        ],
    });
    let set = device
        .features()
        .contains(Features::TIMESTAMP_QUERY_INSIDE_ENCODERS)
        .then(|| device.create_query_set(&QuerySetDescriptor { label: None, ty: QueryType::Timestamp, count: 5 }));

    let answer = buffer(&device, 44, true);
    let mut enc = device.create_command_encoder(&Default::default());
    if let Some(set) = &set {
        enc.write_timestamp(set, 0);
    }
    {
        let mut pass = enc
            .begin_compute_pass(&ComputePassDescriptor {
                label: Some("dependencies"),
                timestamp_writes: set.as_ref().map(|set| ComputePassTimestampWrites {
                    query_set: set,
                    beginning_of_pass_write_index: Some(1),
                    end_of_pass_write_index: Some(3),
                }),
            })
            .forget_lifetime();
        pass.set_bind_group(0, &group, &[0]);
        pass.set_pipeline(&pipeline);
        pass.dispatch_workgroups(1, 1, 1);
        pass.set_bind_group(0, &group, &[256]);
        pass.dispatch_workgroups(1, 1, 1);
        pass.dispatch_workgroups(1, 1, 1);
    }
    if let Some(set) = &set {
        let timestamps = device.create_buffer(&BufferDescriptor {
            label: None,
            size: 40,
            usage: BufferUsages::COPY_SRC | BufferUsages::QUERY_RESOLVE,
            mapped_at_creation: false,
        });
        enc.write_timestamp(set, 4);
        enc.resolve_query_set(set, 0..5, &timestamps, 0);
        enc.copy_buffer_to_buffer(&timestamps, 0, &answer, 0, 40);
    }
    enc.copy_buffer_to_buffer(&result, 0, &answer, 40, 4);
    queue.submit([enc.finish()]).unwrap();
    let bytes = read(&device, &answer);
    assert_eq!(&bytes[40..], &38u32.to_le_bytes());
    if set.is_none() {
        return;
    }
    let times = bytes[..40].chunks_exact(8).map(|s| u64::from_le_bytes(s.try_into().unwrap())).collect::<Vec<_>>();
    assert_eq!(times[2], 0);
    assert!(times[0] > 0 && times[4] >= times[0] && times[3] >= times[1] && times[1] > 0, "{times:?}");
}

#[test]
#[ignore = "native GPU"]
fn invalid_source_is_reported_without_poisoning_the_next_pipeline() {
    let (device, queue) = open();
    let scope = device.push_error_scope(ErrorFilter::Validation);
    let shader = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("broken"),
        source: ShaderSource::Wgsl("invalid shader".into()),
    });
    let message = pollster::block_on(scope.pop()).unwrap().to_string();
    assert!(message.contains("broken"));
    assert!(!pollster::block_on(shader.get_compilation_info()).messages.is_empty());
    let format = TextureFormat::Rgba8Unorm;
    let make = || {
        device.create_texture(&TextureDescriptor {
            label: None,
            size: Extent3d { width: 8, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::TEXTURE_BINDING
                | TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::COPY_SRC
                | TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };
    let (src, dst) = (make(), make());
    let want: Vec<_> = (0..32u8).map(|i| i * 7).collect();
    queue.write_texture(src.as_image_copy(), &want, Default::default(), src.size());
    let answer = buffer(&device, 32, true);
    let mut enc = device.create_command_encoder(&Default::default());
    util::TextureBlitter::new(&device, format).copy(
        &device,
        &mut enc,
        &src.create_view(&Default::default()),
        &dst.create_view(&Default::default()),
    );
    enc.copy_texture_to_buffer(
        dst.as_image_copy(),
        TexelCopyBufferInfo { buffer: &answer, layout: Default::default() },
        dst.size(),
    );
    drop((src, dst));
    queue.submit([enc.finish()]).unwrap();
    assert_eq!(read(&device, &answer), want);
}

#[test]
#[ignore = "native GPU"]
fn an_unused_group_survives_pipeline_switches_in_the_same_pass() {
    let (device, queue) = open();
    let shader = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("sparse groups"),
        source: ShaderSource::Wgsl(
            r#"
            @group(0) @binding(0) var<storage, read_write> result: u32;
            @group(2) @binding(0) var<uniform> addend: u32;
            @compute @workgroup_size(1) fn add() { result += addend; }
            @compute @workgroup_size(1) fn double() { result *= 2u; }
            @compute @workgroup_size(1) fn skip() {}
        "#
            .into(),
        ),
    });
    let pipeline = |name, layout| {
        device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: None,
            layout,
            module: &shader,
            entry_point: Some(name),
            compilation_options: Default::default(),
            cache: None,
        })
    };
    let add = pipeline("add", None);
    let first = add.get_bind_group_layout(0);
    let third = add.get_bind_group_layout(2);
    let empty = device.create_bind_group_layout(&BindGroupLayoutDescriptor { label: None, entries: &[] });
    let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        bind_group_layouts: &[Some(&first), Some(&empty), Some(&empty)],
        ..Default::default()
    });
    let double = pipeline("double", Some(&layout));
    let skip = pipeline("skip", Some(&layout));
    let make = |layout: &BindGroupLayout, usage| {
        let buf = device.create_buffer(&BufferDescriptor { label: None, size: 4, mapped_at_creation: false, usage });
        let group = device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout,
            entries: &[BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }],
        });
        (buf, group)
    };
    let (result, out) = make(&first, BufferUsages::STORAGE | BufferUsages::COPY_SRC);
    let (input, uniform) = make(&third, BufferUsages::UNIFORM | BufferUsages::COPY_DST);
    queue.write_buffer(&input, 0, &11u32.to_le_bytes());
    let mut enc = device.create_command_encoder(&Default::default());
    {
        let mut pass = enc.begin_compute_pass(&Default::default());
        // The signature has a storage table but this entry reads nothing.
        pass.set_pipeline(&skip);
        pass.dispatch_workgroups(1, 1, 1);
        pass.set_bind_group(0, &out, &[]);
        pass.set_bind_group(2, &uniform, &[]);
        for program in [&add, &double, &add] {
            pass.set_pipeline(program);
            pass.dispatch_workgroups(1, 1, 1);
        }
    }
    let answer = buffer(&device, 4, true);
    enc.copy_buffer_to_buffer(&result, 0, &answer, 0, 4);
    queue.submit([enc.finish()]).unwrap();
    assert_eq!(read(&device, &answer), 33u32.to_le_bytes());
}

#[test]
#[ignore = "native GPU"]
fn tile_only_targets_can_be_cleared_and_discarded_in_consecutive_passes() {
    let (device, queue) = open();
    let make = |format| {
        device
            .create_texture(&TextureDescriptor {
                label: Some("tile attachment"),
                size: Extent3d { width: 127, height: 67, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: transient_attachment_usage(),
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&Default::default())
    };
    let stencil = make(TextureFormat::Stencil8);
    let color = make(TextureFormat::Rg32Uint);
    let mut encoder = device.create_command_encoder(&Default::default());
    for value in [3, 0] {
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("clear tile attachments"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &color,
                depth_slice: None,
                resolve_target: None,
                ops: Operations { load: LoadOp::Clear(Color::BLACK), store: StoreOp::Discard },
            })],
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &stencil,
                depth_ops: None,
                stencil_ops: Some(Operations { load: LoadOp::Clear(value), store: StoreOp::Discard }),
            }),
            ..Default::default()
        });
        assert_eq!(pass.set_shading_rate(ShadingRate::Quad), device.shading_rates().is_some());
        // Ending the pass must reset an active rate even without a draw.
    }
    queue.submit([encoder.finish()]);
    device.poll(PollType::wait_indefinitely()).unwrap();
}

#[test]
#[ignore = "native GPU"]
fn a_depth_layer_read_before_its_first_render_is_clear() {
    let (device, queue) = open();
    let size = Extent3d { width: 64, height: 4, depth_or_array_layers: 2 };
    let image = device.create_texture(&TextureDescriptor {
        label: Some("unused depth"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Depth32Float,
        usage: TextureUsages::COPY_SRC | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let readback = buffer(&device, 256 * 4 * 2, true);
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        TexelCopyTextureInfo { aspect: TextureAspect::DepthOnly, ..image.as_image_copy() },
        TexelCopyBufferInfo {
            buffer: &readback,
            layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: Some(4) },
        },
        size,
    );
    queue.submit([encoder.finish()]).unwrap();
    assert_eq!(read(&device, &readback), vec![0; 2048]);
}
