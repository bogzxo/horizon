#![cfg(not(target_arch = "wasm32"))]

use horizon_gpu::*;

fn open() -> (Device, Queue) {
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle().with_env());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    eprintln!("Testing video on {} {:?}", adapter.get_info().name, adapter.get_info().backend);
    pollster::block_on(adapter.request_device(&DeviceDescriptor::default())).unwrap()
}

#[test]
#[ignore = "native GPU, optional Streamline runtime"]
fn query_real_provider_and_mark_a_frame() {
    let (device, _queue) = open();
    let services = device.video_support();
    eprintln!("GPU services {services:?}");
    if cfg!(horizon_streamline)
        && std::env::var_os("HORIZON_STREAMLINE").is_some_and(|v| !v.is_empty())
        && device.adapter_info().backend == Backend::Dx12
        && device.adapter_info().name.contains("RTX 3060")
    {
        services.dlss.unwrap();
        services.reflex.unwrap();
        assert!(services.frame_generation.is_err());
    }
    for mode in
        [DlssMode::Dlaa, DlssMode::Quality, DlssMode::Balanced, DlssMode::Performance, DlssMode::UltraPerformance]
    {
        let size = device.dlss_input_size(mode, [1920, 1080]);
        if let Err(why) = services.dlss {
            assert_eq!(size, Err(why));
            continue;
        }
        let [w, h] = size.unwrap();
        eprintln!("{mode:?} {w}x{h}");
        assert!(w > 0 && h > 0 && w <= 1920 && h <= 1080);
        if mode == DlssMode::Dlaa {
            assert_eq!([w, h], [1920, 1080]);
        } else {
            assert!(w < 1920 && h < 1080);
        }
    }
    if services.reflex.is_ok() {
        use LatencyMarker::*;
        device.set_reflex(ReflexMode::On, 0).unwrap();
        for marker in [Sleep, SimulationStart, SimulationEnd, SubmitStart, SubmitEnd, PresentStart, PresentEnd] {
            device.latency_marker(1, marker).unwrap();
        }
        device.set_reflex(ReflexMode::Off, 0).unwrap();
    }
    if let Err(why) = services.frame_generation {
        assert_eq!(device.generation_state(0), Err(why));
    }
}

fn camera() -> ReconstructionCamera {
    let x = 9. / 16.;
    let identity = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [0., 0., 0., 1.]];
    ReconstructionCamera {
        view_to_clip: [[x, 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 0., -1.], [0., 0., 0.1, 0.]],
        clip_to_view: [[1. / x, 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 0., 10.], [0., 0., -1., 0.]],
        clip_to_previous: identity,
        previous_to_clip: identity,
        jitter_pixels: [0.; 2],
        motion_scale: [1.; 2],
        position: [0.; 3],
        right: [1., 0., 0.],
        up: [0., 1., 0.],
        forward: [0., 0., -1.],
        near: 0.1,
        far: 10000.,
        vertical_fov: std::f32::consts::FRAC_PI_2,
        aspect: 1. / x,
        reset: 1,
        orthographic: 0,
    }
}

#[test]
#[ignore = "native NVIDIA DLSS integration"]
fn dlss_reconstructs_a_two_color_hdr_frame() {
    use TextureFormat::*;
    use TextureUsages as U;
    let (device, queue) = open();
    if let Err(why) = device.video_support().dlss {
        eprintln!("DLSS unavailable: {why}");
        assert!(
            !cfg!(horizon_streamline)
                || std::env::var_os("HORIZON_STREAMLINE").is_none()
                || device.adapter_info().backend != Backend::Dx12
                || !device.adapter_info().name.contains("RTX 3060")
        );
        return;
    }
    let mode = DlssMode::Quality;
    let output_size = [1920, 1080];
    let [w, h] = device.dlss_input_size(mode, output_size).unwrap();
    let make = |[width, height]:[u32;2], format, usage| {
        device.create_texture(&TextureDescriptor {
            label: Some("DLSS proof"),
            size: Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };
    let source = U::COPY_DST | U::TEXTURE_BINDING;
    let color = make([w, h], Rgba16Float, source);
    let depth = make([w, h], R32Float, source);
    let motion = make([w, h], Rg16Float, source);
    let output = make(output_size, Rgba16Float, U::STORAGE_BINDING | U::COPY_SRC | U::TEXTURE_BINDING);
    let upload = |t: &Texture, bytes: &[u8], stride: u32| {
        queue.write_texture(
            t.as_image_copy(),
            bytes,
            TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(h) },
            t.size(),
        )
    };
    let mut pixels = vec![[0u16; 4]; (w * h) as usize];
    for (i, px) in pixels.iter_mut().enumerate() {
        px[usize::from((i as u32 % w) >= w / 2)] = 0x3c00;
        px[3] = 0x3c00;
    }
    upload(&color, bytemuck::cast_slice(&pixels), w * 8);
    upload(&depth, bytemuck::cast_slice(&vec![0.25f32; (w * h) as usize]), w * 4);
    upload(&motion, &vec![0; (w * h * 4) as usize], w * 4);
    let readback = device.create_buffer(&BufferDescriptor {
        label: Some("DLSS output"),
        size: 1920 * 8,
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    for frame in 1..=3 {
        let mut encoder = device.create_command_encoder(&Default::default());
        let fallback = device.create_command_encoder(&Default::default()).finish();
        let request = DlssFrame {
            frame,
            view: 0,
            mode,
            camera: ReconstructionCamera { reset: (frame == 1).into(), ..camera() },
            color: &color,
            depth: &depth,
            motion: &motion,
            output: &output,
            for_generation: false,
        };
        let status = encoder.dlss(request, fallback).unwrap();
        assert_eq!(status.result(), None);
        encoder.copy_texture_to_buffer(
            TexelCopyTextureInfo { origin: Origin3d { x: 0, y: 540, z: 0 }, ..output.as_image_copy() },
            TexelCopyBufferInfo {
                buffer: &readback,
                layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(1920 * 8), rows_per_image: Some(1) },
            },
            Extent3d { width: 1920, height: 1, depth_or_array_layers: 1 },
        );
        queue.submit([encoder.finish()]).unwrap();
        assert_eq!(status.result(), Some(Ok(())));
        let (tx, rx) = std::sync::mpsc::channel();
        readback.map_async(MapMode::Read, .., move |r| tx.send(r).unwrap());
        device.poll(PollType::wait_indefinitely()).unwrap();
        rx.recv().unwrap().unwrap();
        let bytes = readback.get_mapped_range(..).unwrap().to_vec();
        readback.unmap();
        let px: &[[u16; 4]] = bytemuck::cast_slice(&bytes);
        let correct = px
            .iter()
            .enumerate()
            .filter(|(i, v)| {
                let k = usize::from(*i >= 960);
                (0x3800..=0x4000).contains(&v[k]) && v[1 - k] & 0x7fff < 0x3000
            })
            .count();
        eprintln!(
            "DLSS {w}x{h} to 1920x1080, frame {frame}: {correct}/1920 red or green, samples {:x?} {:x?}",
            px[400], px[1520]
        );
        assert!(correct > 1880);
    }
}
