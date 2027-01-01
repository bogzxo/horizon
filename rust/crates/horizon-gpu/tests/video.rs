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
    for size in [[0, 1], [1, 0], [u32::MAX, 1]] {
        assert_eq!(device.create_frame_warp(size).err(), Some(VideoError::InvalidInput));
    }
    if let Err(reason) = services.frame_warp {
        assert_eq!(device.create_frame_warp([1280, 720]).err(), Some(reason));
    } else {
        // Allocation has no effect on the current swap chain.
        let _warp = device.create_frame_warp([1280, 720]).unwrap();
        let _other = device.create_frame_warp([1920, 1080]).unwrap();
    }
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
        let rr = device.dlss_rr_input_size(mode, [1920, 1080]);
        if let Err(why) = services.ray_reconstruction {
            assert_eq!(rr, Err(why));
        } else {
            let [w, h] = rr.unwrap();
            assert!(w > 0 && h > 0 && w <= 1920 && h <= 1080);
            eprintln!("Ray Reconstruction {mode:?} {w}x{h}");
        }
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
        let base = camera();
        let mut previous = CameraPose { world_to_view: base.clip_to_previous, view_to_clip: base.view_to_clip };
        let mut predictions = 0;
        let yaw = |i: u32| match i {
            0..=6 => 0.,
            7..=9 => (i - 6) as f32 * 0.04,
            _ => (12. - i as f32) * 0.04,
        };
        for id in 1..=14 {
            for marker in [Sleep, SimulationStart, DeltaCalculation, ControllerInputSample] {
                device.latency_marker(id, marker).unwrap();
            }
            let mut pose = previous;
            let (s, c) = yaw(id).sin_cos();
            pose.world_to_view = [[c, 0., -s, 0.], [0., 1., 0., 0.], [s, 0., c, 0.], [0., 0., 0., 1.]];
            if id <= 6 {
                pose.world_to_view[3][0] = 0.01 * (id - 1) as f32;
            }
            if let Err(why) = services.reflex_camera {
                assert_eq!(device.predicted_camera(id, 0), Err(why));
            } else {
                let mut broken = pose;
                broken.world_to_view[0][0] = f32::NAN;
                assert_eq!(device.set_reflex_camera(id, 0, &broken, &previous), Err(VideoError::InvalidInput));
                device.set_reflex_camera(id, 0, &pose, &previous).unwrap();
                if let Some(p) = device.predicted_camera(id, 0).unwrap() {
                    assert!(p.is_valid());
                    if id <= 6 {
                        assert!((p.world_to_view[3][0] - id as f32 * 0.01).abs() < 0.0001, "{p:?}");
                    } else {
                        let angle = yaw(id) * 2. - yaw(id - 1);
                        assert!((p.world_to_view[2][0] - angle.sin()).abs() < 0.001, "expected yaw {angle}, got {p:?}");
                    }
                    eprintln!(
                        "Reflex frame {id} predicted view x={} projection x={}",
                        p.world_to_view[3][0], p.view_to_clip[0][0]
                    );
                    predictions += 1;
                }
            }
            previous = pose;
            for marker in [SimulationEnd, SubmitStart, SubmitEnd, PresentStart, PresentEnd] {
                device.latency_marker(id, marker).unwrap();
            }
        }
        if services.reflex_camera.is_ok() {
            assert!(predictions > 0, "camera prediction never became ready");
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
    reconstruct(false, None);
}

#[test]
#[ignore = "native NVIDIA DLSS Ray Reconstruction integration"]
fn ray_reconstruction_accepts_materials_normals_and_hit_distance() {
    reconstruct(true, None);
}

#[test]
#[ignore = "native MetalFX integration and capability fallback"]
fn metalfx_scales_an_hdr_scene_on_the_open_device() {
    for mode in [MetalFxMode::Spatial, MetalFxMode::Temporal, MetalFxMode::Denoised] {
        reconstruct(mode == MetalFxMode::Denoised, Some(mode));
    }
}

fn reconstruct(rays: bool, metal: Option<MetalFxMode>) {
    use TextureFormat::*;
    use TextureUsages as U;
    let (device, queue) = open();
    let services = device.video_support();
    if let Some(mode) = metal {
        let support = device.metal_fx_support();
        eprintln!("MetalFX capability {mode:?} on this GPU {support:?}");
        assert_eq!(device.create_metal_fx(mode, [0, 720], [1920, 1080]).err(), Some(VideoError::InvalidInput));
        if !support.has(mode) {
            assert_eq!(
                device.create_metal_fx(mode, [1280, 720], [1920, 1080]).err(),
                Some(VideoError::MetalFxUnavailable)
            );
            return;
        }
    } else if let Err(why) = if rays { services.ray_reconstruction } else { services.dlss } {
        eprintln!("DLSS unavailable: {why}");
        assert!(
            rays && !std::env::var_os("HORIZON_STREAMLINE")
                .is_some_and(|p| std::path::PathBuf::from(p).join("sl.dlss_d.dll").exists())
                || !cfg!(horizon_streamline)
                || std::env::var_os("HORIZON_STREAMLINE").is_none()
                || device.adapter_info().backend != Backend::Dx12
                || !device.adapter_info().name.contains("RTX 3060")
        );
        return;
    }
    let mode = DlssMode::Quality;
    let output_size = [1920, 1080];
    let [w, h] = if metal.is_some() {
        [1280, 720]
    } else if rays {
        device.dlss_rr_input_size(mode, output_size).unwrap()
    } else {
        device.dlss_input_size(mode, output_size).unwrap()
    };
    let scaler = metal.map(|kind| device.create_metal_fx(kind, [w, h], output_size).unwrap());
    let make = |[width, height]: [u32; 2], format, usage| {
        device.create_texture(&TextureDescriptor {
            label: Some("Reconstruction proof"),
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
    let output =
        make(output_size, Rgba16Float, U::STORAGE_BINDING | U::COPY_SRC | U::TEXTURE_BINDING | U::RENDER_ATTACHMENT);
    let upload = |t: &Texture, bytes: &[u8], stride: u32| {
        queue.write_texture(
            t.as_image_copy(),
            bytes,
            TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(h) },
            t.size(),
        )
    };
    let paired = scaler.as_ref().and_then(|s| {
        let fx = device.create_metal_fx_interpolator(s, Rgba16Float);
        if metal == Some(MetalFxMode::Spatial) {
            assert_eq!(fx.err(), Some(VideoError::InvalidInput));
            return None;
        }
        if !device.metal_fx_support().interpolation {
            assert_eq!(fx.err(), Some(VideoError::MetalFxUnavailable));
            return None;
        }
        let previous = make(output_size, Rgba16Float, U::COPY_DST | U::TEXTURE_BINDING);
        let midpoint = make(output_size, Rgba16Float, U::STORAGE_BINDING | U::TEXTURE_BINDING | U::COPY_SRC);
        let motion = MetalFxMotion {
            scaler: s.clone(),
            depth: depth.clone(),
            motion: motion.clone(),
            near: 0.05,
            vertical_degrees: 60.,
            jitter_pixels: [0., 0.],
            reset: false,
        };
        Some((fx.unwrap(), previous, midpoint, motion))
    });
    let mut pixels = vec![[0u16; 4]; (w * h) as usize];
    for (i, px) in pixels.iter_mut().enumerate() {
        px[usize::from((i as u32 % w) >= w / 2)] = 0x3c00;
        px[3] = 0x3c00;
    }
    upload(&color, bytemuck::cast_slice(&pixels), w * 8);
    upload(&depth, bytemuck::cast_slice(&vec![0.25f32; (w * h) as usize]), w * 4);
    upload(&motion, &vec![0; (w * h * 4) as usize], w * 4);
    let roughness = (metal == Some(MetalFxMode::Denoised)).then(|| {
        let t = make([w, h], R16Float, source);
        upload(&t, bytemuck::cast_slice(&vec![0x3800u16; (w * h) as usize]), w * 2);
        t
    });
    let guides = rays.then(|| {
        let diffuse = make([w, h], Rgba16Float, source);
        let specular = make([w, h], Rgba16Float, source);
        let normal = make([w, h], Rgba16Float, source);
        let distance = make([w, h], R32Float, source);
        upload(&diffuse, bytemuck::cast_slice(&pixels), w * 8);
        pixels.fill([0x291f, 0x291f, 0x291f, 0x3c00]);
        upload(&specular, bytemuck::cast_slice(&pixels), w * 8);
        pixels.fill([0, 0, 0x3c00, 0x3800]);
        upload(&normal, bytemuck::cast_slice(&pixels), w * 8);
        upload(&distance, bytemuck::cast_slice(&vec![2.0f32; (w * h) as usize]), w * 4);
        [diffuse, specular, normal, distance]
    });
    let readback = device.create_buffer(&BufferDescriptor {
        label: Some("Reconstruction output"),
        size: 1920 * 8,
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    for frame in 1..=3 {
        let mut encoder = device.create_command_encoder(&Default::default());
        let fallback = device.create_command_encoder(&Default::default()).finish();
        let request = || DlssFrame {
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
        let status = if let Some(s) = &scaler {
            let temporal = (metal != Some(MetalFxMode::Spatial)).then(|| MetalFxTemporal {
                depth: &depth,
                motion: &motion,
                jitter_pixels: [0., 0.],
                reset: frame == 1,
                denoise: guides.as_ref().map(|[diffuse, specular, normal, distance]| {
                    (
                        RayGuides {
                            diffuse_albedo: diffuse,
                            specular_albedo: specular,
                            normal_roughness: normal,
                            specular_hit_distance: distance,
                        },
                        roughness.as_ref().unwrap(),
                    )
                }),
            });
            let empty = device.create_command_encoder(&Default::default()).finish();
            assert_eq!(
                encoder
                    .metal_fx(s, MetalFxFrame { color: &output, output: &output, temporal: None }, empty)
                    .unwrap_err(),
                VideoError::InvalidInput
            );
            encoder.metal_fx(s, MetalFxFrame { color: &color, output: &output, temporal }, fallback)
        } else if let Some([diffuse, specular, normal, distance]) = &guides {
            let packet = |hit| RayGuides {
                diffuse_albedo: diffuse,
                specular_albedo: specular,
                normal_roughness: normal,
                specular_hit_distance: hit,
            };
            let empty = device.create_command_encoder(&Default::default()).finish();
            assert_eq!(
                encoder.dlss_ray_reconstruction(request(), packet(&depth), RayModel::Automatic, empty).unwrap_err(),
                VideoError::InvalidInput
            );
            encoder.dlss_ray_reconstruction(request(), packet(distance), RayModel::F, fallback)
        } else {
            encoder.dlss_with_model(request(), DlssModel::K, fallback)
        }
        .unwrap();
        assert_eq!(status.result(), None);
        let mut pair_receipt = None;
        let mut selected = &output;
        if let Some((fx, previous, mid, motion)) = &paired {
            if frame > 1 {
                let invalid = encoder.interpolate_metal_fx(fx, motion, previous, &output, &output, 0.02, true);
                assert_eq!(invalid.err(), Some(VideoError::InvalidInput));
                let status = encoder.interpolate_metal_fx(fx, motion, previous, &output, mid, 0.02, frame == 2);
                pair_receipt = Some(status.unwrap());
                selected = mid;
            }
            encoder.copy_texture_to_texture(output.as_image_copy(), previous.as_image_copy(), output.size());
        }
        encoder.copy_texture_to_buffer(
            TexelCopyTextureInfo { origin: Origin3d { x: 0, y: 540, z: 0 }, ..selected.as_image_copy() },
            TexelCopyBufferInfo {
                buffer: &readback,
                layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(1920 * 8), rows_per_image: Some(1) },
            },
            Extent3d { width: 1920, height: 1, depth_or_array_layers: 1 },
        );
        queue.submit([encoder.finish()]).unwrap();
        assert_eq!(status.result(), Some(Ok(())));
        if let Some(r) = pair_receipt {
            assert_eq!(r.result(), Some(Ok(())));
            eprintln!("Checking interpolation between frames {} and {frame}", frame - 1);
        }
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
            "{} {w}x{h} to 1920x1080, frame {frame}: {correct}/1920 red or green, samples {:x?} {:x?}",
            metal.map_or_else(|| "DLSS".to_string(), |m| format!("MetalFX {m:?}")),
            px[400],
            px[1520]
        );
        assert!(correct > 1880);
    }
}

#[test]
#[ignore = "real NIS and Dynamic Vibrance with pixel readback"]
fn local_enhancements_write_the_requested_scene() {
    use TextureFormat::*;
    use TextureUsages as U;
    let (device, queue) = open();
    let caps = device.video_support();
    if caps.image_scaling.is_err() && caps.dynamic_vibrance.is_err() {
        return;
    }
    let make = |width, height, format| {
        device.create_texture(&TextureDescriptor {
            label: Some("Enhancement proof"),
            size: Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: U::STORAGE_BINDING | U::TEXTURE_BINDING | U::COPY_DST | U::COPY_SRC | U::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };
    let write = |t: &Texture, bytes: &[u8], stride| {
        queue.write_texture(
            t.as_image_copy(),
            bytes,
            TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(t.height()) },
            t.size(),
        )
    };
    let source = make(640, 360, Rgba16Float);
    let result = make(1280, 720, Rgba16Float);
    let read = |mut enc: CommandEncoder, scene: &Texture, stride: u32, receipt: Evaluation| {
        let b = device.create_buffer(&BufferDescriptor {
            label: Some("read back enhanced pixels"),
            size: stride.into(),
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        enc.copy_texture_to_buffer(
            TexelCopyTextureInfo { origin: Origin3d { x: 0, y: 359, z: 0 }, ..scene.as_image_copy() },
            TexelCopyBufferInfo {
                buffer: &b,
                layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(1) },
            },
            Extent3d { width: scene.width(), height: 1, depth_or_array_layers: 1 },
        );
        queue.submit([enc.finish()]).unwrap();
        assert_eq!(receipt.result(), Some(Ok(())));
        let (tx, rx) = std::sync::mpsc::channel();
        b.map_async(MapMode::Read, .., move |r| tx.send(r).unwrap());
        device.poll(PollType::wait_indefinitely()).unwrap();
        rx.recv().unwrap().unwrap();
        let bytes = b.get_mapped_range(..).unwrap().to_vec();
        b.unmap();
        bytes
    };
    let mut pixels = vec![[0u16; 4]; 640 * 360];
    for (i, p) in pixels.iter_mut().enumerate() {
        p[usize::from(i % 640 >= 320)] = 0x3c00;
        p[3] = 0x3c00;
    }
    write(&source, bytemuck::cast_slice(&pixels), 640 * 8);
    if caps.image_scaling.is_ok() {
        let mut enc = device.create_command_encoder(&Default::default());
        let scale = |sharpness| NisFrame { view: 0, frame: 1, input: &source, output: &result, sharpness };
        let blank = || device.create_command_encoder(&Default::default()).finish();
        assert_eq!(enc.nvidia_image_scaling(scale(f32::NAN), blank()).unwrap_err(), VideoError::InvalidInput);
        let receipt = enc.nvidia_image_scaling(scale(0.4), blank()).unwrap();
        let bytes = read(enc, &result, 1280 * 8, receipt);
        let line: &[[u16; 4]] = bytemuck::cast_slice(&bytes);
        let count = line
            .iter()
            .enumerate()
            .filter(|(i, v)| {
                let k = usize::from(*i >= 640);
                (0x3800..=0x4000).contains(&v[k]) && v[1 - k] & 0x7fff < 0x3000
            })
            .count();
        eprintln!("NIS center line: {count}/1280 correct colors");
        assert!(count > 1250);
    }
    if caps.dynamic_vibrance.is_ok() {
        let t = make(1280, 720, Rgb10a2Unorm);
        let sample = |i: usize| (3u32 << 30) | (270u32 << 20) | (400u32 << 10) | (440 + (i % 1280) as u32 / 4);
        let image: Vec<u32> = (0..1280 * 720).map(sample).collect();
        write(&t, bytemuck::cast_slice(&image), 1280 * 4);
        let mut enc = device.create_command_encoder(&Default::default());
        let adjust =
            |intensity| DynamicVibranceFrame { view: 0, frame: 2, scene: &t, intensity, saturation_boost: 0.5 };
        assert_eq!(enc.dynamic_vibrance(adjust(1.1)).unwrap_err(), VideoError::InvalidInput);
        let receipt = enc.dynamic_vibrance(adjust(0.6)).unwrap();
        let bytes = read(enc, &t, 1280 * 4, receipt);
        let line: &[u32] = bytemuck::cast_slice(&bytes);
        let changed = line.iter().enumerate().filter(|(i, p)| **p & 0x3fffffff != sample(*i) & 0x3fffffff).count();
        eprintln!("Dynamic Vibrance changed {changed} samples. Centre {:08x} to {:08x}", sample(640), line[640]);
        assert!(changed > 640);
        assert!((line[640] & 1023) > ((line[640] >> 20) & 1023));
    }
}
