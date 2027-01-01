#![cfg(not(target_arch = "wasm32"))]

use horizon_gpu as gpu;
use horizon_graphics::GraphicsDevice;

const PROBE: &str = r#"
    enable wgpu_ray_query;
    @group(0) @binding(0) var scene: acceleration_structure;
    @group(0) @binding(1) var<storage, read_write> out: array<vec4<u32>>;
    @compute @workgroup_size(4)
    fn main(@builtin(local_invocation_index) i: u32) {
        var q: ray_query;
        let origin = vec3<f32>(f32(i % 3u) * 4.0, 0.0, -2.0);
        let mask = select(1u, 2u, i == 3u);
        rayQueryInitialize(&q, scene, RayDesc(1u,mask,0.01,100.,origin,vec3<f32>(0.,0.,1.)));
        let pending = rayQueryProceed(&q);
        let hit = rayQueryGetCommittedIntersection(&q);
        out[i] = vec4<u32>(hit.kind, hit.instance_custom_data, bitcast<u32>(hit.t), u32(pending));
    }
"#;

#[test]
#[ignore = "requires a native ray query device"]
fn one_mesh_two_instances_and_a_refit_reach_the_shader() {
    let instance = GraphicsDevice::instance_3d();
    let (gpu, caps) = pollster::block_on(GraphicsDevice::request_3d(&instance, None)).unwrap();
    let device = &gpu.device;
    eprintln!("ray queries on {:?} {}", device.adapter_info().backend, device.adapter_info().name);
    assert!(caps.ray_queries);
    let triangle = [[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]];
    assert!(matches!(device.create_ray_mesh(&triangle, &[0, 1, 3]), Err(gpu::RayError::Geometry)));
    let mesh = device.create_ray_mesh(&triangle, &[0, 1, 2]).unwrap();
    let mut poses = [
        gpu::RayPose { id: 71, mask: 1, ..Default::default() },
        gpu::RayPose { id: 78, mask: 2, ..Default::default() },
    ];
    poses[1].transform[11] = 2.;
    let scene = device.create_ray_scene(&[mesh.clone(), mesh], &poses).unwrap();
    let shader = device.create_shader_module(gpu::ShaderModuleDescriptor {
        label: Some("traversal"),
        source: gpu::ShaderSource::Wgsl(PROBE.into()),
    });
    let program = device.create_compute_pipeline(&gpu::ComputePipelineDescriptor {
        label: Some("traversal"),
        layout: None,
        module: &shader,
        entry_point: None,
        compilation_options: Default::default(),
        cache: None,
    });
    let result = device.create_buffer(&gpu::BufferDescriptor {
        label: None,
        size: 64,
        usage: gpu::BufferUsages::STORAGE | gpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let group = device.create_bind_group(&gpu::BindGroupDescriptor {
        label: None,
        layout: &program.get_bind_group_layout(0),
        entries: &[
            gpu::BindGroupEntry { binding: 0, resource: scene.as_binding() },
            gpu::BindGroupEntry { binding: 1, resource: result.as_entire_binding() },
        ],
    });
    let trace = || {
        let mut encoder = gpu.encoder("trace");
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&program);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        gpu.queue.submit([encoder.finish()]).unwrap();
        let bytes = pollster::block_on(gpu.read_buffer(&result, 0, 64)).unwrap();
        let values = bytemuck::pod_collect_to_vec::<_, [u32; 4]>(&bytes);
        eprintln!("hits {values:?}");
        values
    };
    let hits = trace();
    assert_eq!(hits[0], [1, 71, 2f32.to_bits(), 0]);
    assert_eq!([hits[1][0], hits[2][0]], [0; 2]);
    assert_eq!(hits[3], [1, 78, 4f32.to_bits(), 0]);
    assert!(gpu.queue.update_ray_scene(&scene, &poses[..1]).is_err());
    poses[0].transform[3] = 4.;
    poses[0].transform[11] = 3.;
    gpu.queue.update_ray_scene(&scene, &poses).unwrap();
    drop(scene);
    let hits = trace();
    assert_eq!(hits[1], [1, 71, 5f32.to_bits(), 0]);
    assert_eq!([hits[0][0], hits[2][0]], [0; 2]);
    assert_eq!(hits[3], [1, 78, 4f32.to_bits(), 0]);
    let stats = gpu.queue.stats();
    assert_eq!((stats.ray_mesh_builds, stats.ray_scene_builds, stats.ray_scene_updates), (1, 1, 1));
}

#[test]
#[ignore = "requires a native ray query device, with or without the SHaRC SDK"]
fn rtxgi_resolves_and_reuses_an_emissive_surface() {
    use gpu::*;
    let instance = GraphicsDevice::instance_3d();
    let (gpu, _) = pollster::block_on(GraphicsDevice::request_3d(&instance, None)).unwrap();
    let d = &gpu.device;
    eprintln!("RTXGI on {:?} {}", d.adapter_info().backend, d.adapter_info().name);
    if !RTXGI_COMPILED {
        assert_eq!(d.rtxgi_support(), Err("Built without NVIDIA SHaRC"));
        assert!(d.create_rtxgi(None).is_err());
        return;
    }
    let kernels = d.create_rtxgi(None).unwrap();
    assert!(kernels.create_cache(d, 65537).is_err());
    let cache = kernels.create_cache(d, 65536).unwrap();
    assert_eq!(cache.size(), 40 * 65536);
    let mesh = d.create_ray_mesh(&[[-100., -100., 1.], [100., -100., 1.], [0., 100., 1.]], &[0, 1, 2]).unwrap();
    let scene = d.create_ray_scene(&[mesh], &[RayPose::default()]).unwrap();
    let upload = |usage, words: &[u32]| {
        let buffer = d.create_buffer(&BufferDescriptor {
            label: None,
            size: size_of_val(words) as u64,
            usage: usage | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue.write_buffer(&buffer, 0, bytemuck::cast_slice(words));
        buffer
    };
    let mut camera = [0f32; 80];
    camera[31] = 1.; // Every primary point at the origin.
    camera[76..].copy_from_slice(&[64., 64., 1. / 64., 1. / 64.]);
    let view = upload(BufferUsages::UNIFORM, bytemuck::cast_slice(&camera));
    let sky = upload(BufferUsages::UNIFORM, &[0; 48]);
    let hits = upload(BufferUsages::STORAGE, &[1, 0, 0, 0, 0, 0, 0]);
    let zero = upload(BufferUsages::STORAGE, &[0; 32]);
    let mut red = [0u32; 8 + 16 * 16];
    red[4] = 1f32.to_bits();
    let materials = upload(BufferUsages::STORAGE, &red);
    let image = |format, side, usage| {
        d.create_texture(&TextureDescriptor {
            label: None,
            size: Extent3d { width: side, height: side, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::TEXTURE_BINDING | usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&Default::default())
    };
    let depth = image(TextureFormat::Depth32Float, 64, TextureUsages::RENDER_ATTACHMENT);
    let normals = image(TextureFormat::R32Uint, 64, TextureUsages::COPY_DST);
    let black = image(TextureFormat::Rgba8Unorm, 64, TextureUsages::COPY_DST);
    for texture in [normals.texture(), black.texture()] {
        gpu.queue.write_texture(
            texture.as_image_copy(),
            &[0; 64 * 64 * 4],
            TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: None },
            texture.size(),
        );
    }
    let out = image(TextureFormat::Rgba16Float, 32, TextureUsages::STORAGE_BINDING | TextureUsages::COPY_SRC);
    let bindings = kernels.bind(
        d,
        &cache,
        RtxGiInputs {
            view: &view,
            sky: &sky,
            scene: &scene,
            depth: &depth,
            normals: &normals,
            sky_map: &black,
            hits: &hits,
            instances: &zero,
            slots: &zero,
            materials: &materials,
            lamps: &zero,
            samples: &out,
        },
    );
    let read = d.create_buffer(&BufferDescriptor {
        label: None,
        size: 8192,
        usage: BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let render = || {
        for phase in 0..4 {
            cache.prepare(
                &gpu.queue,
                RtxGiFrame {
                    to_sun: [0., 1., 0.],
                    reach: 100.,
                    phase,
                    lights: 0,
                    scale: 10.,
                    ambient: [0.; 3],
                    history: 8,
                },
            );
            let mut enc = gpu.encoder("RTXGI room");
            if phase == 0 {
                cache.clear(&mut enc);
                drop(enc.begin_render_pass(&RenderPassDescriptor {
                    depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                        view: &depth,
                        depth_ops: Some(Operations { load: LoadOp::Clear(1.), store: StoreOp::Store }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                }));
            }
            {
                let mut pass = enc.begin_compute_pass(&Default::default());
                kernels.update(&mut pass, &bindings);
                kernels.resolve(&mut pass, &bindings);
                kernels.query(&mut pass, &bindings);
            }
            enc.copy_texture_to_buffer(
                out.texture().as_image_copy(),
                TexelCopyBufferInfo {
                    buffer: &read,
                    layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: None },
                },
                out.texture().size(),
            );
            gpu.queue.submit([enc.finish()]).unwrap();
        }
        let bytes = pollster::block_on(gpu.read_buffer(&read, 0, 8192)).unwrap();
        let pixels = bytemuck::pod_collect_to_vec::<_, [u16; 4]>(&bytes);
        pixels
    };
    let check_light = |pixels: &[[u16; 4]]| {
        let cached = pixels.iter().filter(|p| p[3] == 0x4000).count();
        let red = pixels.iter().filter(|p| (0x4246..=0x424a).contains(&p[0]) && p[1] == 0 && p[2] == 0).count();
        eprintln!("1024 diffuse queries, {cached} reused radiance, {red} red, first {:?}", &pixels[..4]);
        assert!(cached > 32 && red > 1000);
    };
    check_light(&render());

    // The same triangle now has just one luminous texel. Test identical
    // geometry with UVs on the filament, then on the opaque housing.
    red[3] = 0x3c00_3c00; // (1,1) UV scale
    red[7] = 32; // map begins just after the two header vectors
    red[8 + 4 * 16 + 4] = 0xff00_00ff;
    gpu.queue.write_buffer(&materials, 0, bytemuck::cast_slice(&red));
    let set_uv = |uv: u32| {
        let record = [1, 0, 0, 2 << 8, uv, uv, uv];
        gpu.queue.write_buffer(&hits, 0, bytemuck::cast_slice(&record));
    };
    set_uv(0x3480_3480); // texel (4,4), away from the filtering boundary
    check_light(&render());
    set_uv(0x3800_3800); // texel (8,8)
    let dark = render();
    assert!(dark.iter().all(|p| p[..3] == [0, 0, 0]), "dark part of the fixture emits light");
}
