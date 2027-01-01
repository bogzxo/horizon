//! Runs with `HORIZON_GPU_TEST=1 cargo test -p horizon-render3d -- --ignored`.
#![cfg(not(target_arch = "wasm32"))]

use std::sync::Arc;

use horizon_graphics::GraphicsDevice;
use horizon_render3d::frame::pass_table;
use horizon_render3d::nanite::fixtures;
use horizon_render3d::{Caps3D, GpuLayer, GpuLayers, InlineJobs, MeshHandle, Render3D, RenderWorld3D, View3D};

/// Core WebGPU limits and no optional feature: the shared buffers, the targets, every layout a baseline
/// device can make, and a whole frame in two views, with a resize in between. On DX12 the shaders are compiled with DXC, which comes with
/// every program for Windows. FXC isn't supported.
#[test]
#[ignore = "needs a GPU"]
fn an_empty_frame_is_valid_on_a_baseline_device() {
    if std::env::var("HORIZON_GPU_TEST").as_deref() != Ok("1") {
        panic!("set HORIZON_GPU_TEST=1");
    }
    let device = pollster::block_on(GraphicsDevice::request(&GraphicsDevice::instance_3d(), None)).unwrap();
    device.can_draw_3d().unwrap();
    let scope = device.device.push_error_scope(horizon_gpu::ErrorFilter::Validation);

    let optional = horizon_gpu::ShaderStages::TASK | horizon_gpu::ShaderStages::MESH;
    for pass in pass_table() {
        let bindings = || pass.groups.iter().flat_map(|g| g.iter());
        let int64_image = |ty| matches!(ty, horizon_gpu::BindingType::StorageTexture { format: horizon_gpu::TextureFormat::R64Uint, .. });
        if bindings().any(|e| e.visibility.intersects(optional) || int64_image(e.ty)) {
            continue;
        }
        let layouts = pass.bind_group_layouts(&device.device);
        pass.pipeline_layout(&device.device, &layouts);
    }

    let mut render = Render3D::new(&device, Caps3D::default(), Arc::new(InlineJobs));
    let mut world = RenderWorld3D::default();
    world.meshes.push((MeshHandle(0), Arc::new(fixtures::three_levels())));
    for extent in [[640, 360], [641, 359]] {
        world.views = (0..2).map(|i| View3D { layer: GpuLayer(i), extent, ..Default::default() }).collect();
        let mut layers = GpuLayers::default();
        let mut encoder = device.device.create_command_encoder(&Default::default());
        render.prepare(&world);
        render.encode(&mut encoder, &world, &mut layers);
        device.queue.submit([encoder.finish()]);
        for i in 0..2 {
            let size = layers.get(GpuLayer(i)).unwrap().texture().size();
            assert_eq!([size.width, size.height], extent);
        }
    }
    device.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
    let error = pollster::block_on(scope.pop());
    assert!(error.is_none(), "{error:?}");
}
