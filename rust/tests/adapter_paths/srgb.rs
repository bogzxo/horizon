//! The sRGB branches of the 2D shaders: `encode` in `canvas.wgsl` and `linear_rgb` in the particle
//! shader. A swapchain is usually `Bgra8UnormSrgb` and `Pipeline2D` hands its format to both
//! renderers, so these are the paths a window runs; `RenderTarget` is fixed to `Rgba8Unorm`, so the
//! cases here own an `Rgba8UnormSrgb` texture and read it back themselves.
//!
//! An sRGB target encodes what the shader writes and blends in linear light, so the stored byte of
//! an opaque colour is the colour itself (the shader linearises, the hardware encodes again). Without
//! the shader branch the hardware would encode an already-nominal value and brighten it:
//! 0.5 would be stored as 188 instead of 128.

use super::support::*;
use horizon::glam::{Affine2, Vec2};
use horizon::graphics::{
    BlendMode, Canvas, Color, GraphicsDevice, Rect, Renderer2D, horizon_gpu::TextureFormat,
};
use horizon::particles::{
    GpuParticleSimulator, ParticleBatchItem, ParticleRenderer2D, ParticleState, ParticleStyle,
};
use std::sync::Arc;

const FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;

fn target(gpu: &GraphicsDevice, w: u32, h: u32) -> (horizon_gpu::Texture, horizon_gpu::TextureView) {
    let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
        label: Some("adapter_paths srgb target"),
        size: horizon_gpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: horizon_gpu::TextureDimension::D2,
        format: FORMAT,
        usage: horizon_gpu::TextureUsages::RENDER_ATTACHMENT | horizon_gpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

/// The stored bytes (sRGB encoded), rows in top-left order.
fn read_stored(gpu: &GraphicsDevice, texture: &horizon_gpu::Texture) -> Vec<u8> {
    let (w, h) = (texture.width(), texture.height());
    let aligned = (w * 4).next_multiple_of(horizon_gpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let staging = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
        label: Some("adapter_paths srgb readback"),
        size: u64::from(aligned) * u64::from(h),
        usage: horizon_gpu::BufferUsages::COPY_DST | horizon_gpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.encoder("adapter_paths srgb readback");
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        horizon_gpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: horizon_gpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(aligned),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    let submission = gpu.submit(encoder);
    let (tx, rx) = std::sync::mpsc::channel();
    staging
        .slice(..)
        .map_async(horizon_gpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
    gpu.device
        .poll(horizon_gpu::PollType::Wait {
            submission_index: submission,
            timeout: Some(std::time::Duration::from_secs(15)),
        })
        .unwrap();
    rx.recv().unwrap().unwrap();
    let bytes = staging.slice(..).get_mapped_range().unwrap();
    let mut pixels = Vec::new();
    for row in bytes.chunks_exact(aligned as usize) {
        pixels.extend_from_slice(&row[..(w * 4) as usize]);
    }
    drop(bytes);
    staging.unmap();
    pixels
}

fn encoded(linear: f32) -> f32 {
    linear_to_srgb(linear) * 255.
}

fn draw_canvas(gpu: &GraphicsDevice, canvas: &Canvas) -> Vec<u8> {
    let (texture, view) = target(gpu, 16, 4);
    let mut renderer = Renderer2D::new(gpu, FORMAT);
    renderer
        .draw(&view, [16, 4], 1., canvas, Some(Color::BLACK))
        .unwrap();
    read_stored(gpu, &texture)
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn canvas_straight_colours_are_linearised_for_an_srgb_target() {
    let gpu = gpu();
    let mut canvas = Canvas::new();
    canvas.fill_rect(Rect::new(0., 0., 8., 4.), Color::rgba(0.5, 0.5, 0.5, 1.));
    canvas.fill_rect(Rect::new(8., 0., 8., 4.), Color::rgba(0.5, 0.5, 0.5, 0.5));
    let px = draw_canvas(&gpu, &canvas);
    assert_drawn("srgb straight", &px, [0, 0, 0, 255], 40);
    // Opaque: linearised by the shader, encoded by the hardware, so the byte is the colour
    near(
        "opaque grey",
        at(&px, 16, 4, 2),
        [128., 128., 128., 255.],
        1.,
    );
    // Half alpha over black blends in linear light, then encodes
    let half = encoded(srgb_to_linear(0.5) * 0.5);
    near(
        "half-alpha grey",
        at(&px, 16, 12, 2),
        [half, half, half, 255.],
        1.,
    );
    assert!(
        (half - 92.).abs() < 1.5,
        "oracle drifted: {half} (expected about 92 = encode(0.5 linear-lit 0.214 * 0.5))"
    );
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn canvas_premultiplied_colours_are_unpremultiplied_before_linearising() {
    let gpu = gpu();
    let mut canvas = Canvas::new();
    // Already multiplied: straight grey 0.5 at alpha 0.5
    canvas.blended(BlendMode::Premultiplied, |c| {
        c.fill_rect(
            Rect::new(0., 0., 8., 4.),
            Color::rgba(0.25, 0.25, 0.25, 0.5),
        );
        c.fill_rect(Rect::new(8., 0., 8., 4.), Color::rgba(0.5, 0.5, 0.5, 1.));
    });
    let px = draw_canvas(&gpu, &canvas);
    assert_drawn("srgb premult", &px, [0, 0, 0, 255], 40);
    // The shader divides by alpha, linearises, multiplies again: linear 0.214 * 0.5 over black
    let half = encoded(srgb_to_linear(0.5) * 0.5);
    near(
        "premultiplied half",
        at(&px, 16, 4, 2),
        [half, half, half, 255.],
        1.,
    );
    near(
        "premultiplied opaque",
        at(&px, 16, 12, 2),
        [128., 128., 128., 255.],
        1.,
    );
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn particles_linearise_their_colours_for_an_srgb_target() {
    let gpu = gpu();
    let sim = GpuParticleSimulator::new(gpu.clone(), 4).unwrap();
    sim.upload_states(&[ParticleState {
        position: Vec2::new(8., 8.),
        velocity: Vec2::ZERO,
        life: 1.0,
        rate: 1.0,
    }])
    .unwrap();
    sim.simulate(1, 0.0, 2.0, Vec2::ZERO).unwrap();
    let sim = Arc::new(sim);
    let grey = Color::rgba(0.5, 0.5, 0.5, 1.);
    let style = ParticleStyle::default()
        .with_colors(grey, grey)
        .with_size(3.0);
    let (texture, view) = target(&gpu, 16, 16);
    let mut renderer = ParticleRenderer2D::new(&gpu, FORMAT);
    let item = ParticleBatchItem {
        simulator: &sim,
        count: 1,
        style: &style,
        transform: Affine2::IDENTITY,
        blend: BlendMode::Alpha,
        clip: None,
    };
    renderer
        .render_batch(&gpu, &view, [16, 16], 1.0, &[item], Some(Color::BLACK))
        .unwrap();
    let px = read_stored(&gpu, &texture);
    assert_drawn("srgb particle", &px, [0, 0, 0, 255], 4);
    // A fresh opaque grey particle: the stored byte is the colour, not the brightened 188
    near(
        "particle grey",
        at(&px, 16, 7, 7),
        [128., 128., 128., 255.],
        1.,
    );
}
