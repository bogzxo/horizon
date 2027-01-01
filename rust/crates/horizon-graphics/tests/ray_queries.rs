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
