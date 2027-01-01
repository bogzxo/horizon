//! Test the actual swap chain while keeping both windows invisible.
#![cfg(windows)]

use horizon_gpu::*;
use std::sync::Arc;
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop},
    platform::windows::EventLoopBuilderExtWindows,
    window::{Window, WindowId},
};

struct Windows {
    frames: u32,
}

impl ApplicationHandler for Windows {
    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}

    fn resumed(&mut self, events: &ActiveEventLoop) {
        let instance = Instance::new(InstanceDescriptor::new_without_display_handle().with_env());
        let new_surface = || {
            let attrs =
                Window::default_attributes().with_title("Horizon video test").with_visible(false).with_active(false);
            let window = Arc::new(events.create_window(attrs).unwrap());
            instance.create_surface(window).unwrap()
        };
        let (main, other) = (new_surface(), new_surface());
        let adapter = pollster::block_on(
            instance.request_adapter(&RequestAdapterOptions { compatible_surface: Some(&main), ..Default::default() }),
        )
        .unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        let services = device.video_support();
        eprintln!("Native presentation {:?} {services:?}", device.adapter_info().backend);
        for (which, surface) in [&main, &other, &main].into_iter().enumerate() {
            let mut config = surface.get_default_config(&adapter, 960, 540).unwrap();
            if which == 2 {
                config.width = 1280;
                config.height = 720;
            }
            surface.configure(&device, &config);
            eprintln!("Surface {which}, proxy {}", surface.has_generation_proxy());
            assert_eq!(
                surface.has_generation_proxy(),
                which != 1 && services.dlss.is_ok() && device.adapter_info().backend == Backend::Dx12
            );
            for _ in 0..3 {
                let frame = match surface.get_current_texture() {
                    CurrentSurfaceTexture::Success(t) | CurrentSurfaceTexture::Suboptimal(t) => t,
                    other => panic!("acquire {other:?}"),
                };
                let view = frame.texture.create_view(&Default::default());
                let mut commands = device.create_command_encoder(&Default::default());
                let pass = commands.begin_render_pass(&RenderPassDescriptor {
                    label: Some("presentation check"),
                    color_attachments: &[Some(RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations { load: LoadOp::Clear(Color::BLACK), store: StoreOp::Store },
                    })],
                    ..Default::default()
                });
                drop(pass);
                queue.submit([commands.finish()]).unwrap();
                queue.present(frame);
                self.frames += 1;
            }
        }
        device.poll(PollType::wait_indefinitely()).unwrap();
        events.exit();
    }
}

#[test]
#[ignore = "Windows GPU and two hidden HWNDs"]
fn the_primary_presentation_hook_survives_resize_and_leaves_other_windows_alone() {
    let mut test = Windows { frames: 0 };
    EventLoop::builder().with_any_thread(true).build().unwrap().run_app(&mut test).unwrap();
    assert_eq!(test.frames, 9);
}
