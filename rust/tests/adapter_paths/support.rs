//! Shared helpers: the adapter gate, drawing, readback and tolerant pixel comparison.

use horizon::glam::Vec2;
use horizon::graphics::{
    Canvas, Color, GraphicsDevice, Rect, RenderTarget, Renderer2D, Vertex2D,
};

/// The environment variable every GPU case needs set to `1`.
pub const GATE: &str = "HORIZON_GPU_TEST";

/// Opt-in crash breadcrumbs: with `HORIZON_GPU_TRACE=1` every adapter request and readback prints a
/// numbered line to stderr (unbuffered), so a driver crash that kills the process still shows the last
/// stage reached: adapter/device creation, the test body, or the teardown after the last readback.
fn trace(stage: impl std::fmt::Display) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var("HORIZON_GPU_TRACE").as_deref() == Ok("1")) {
        let thread = std::thread::current();
        eprintln!("trace[{}] {stage}", thread.name().unwrap_or("?"));
    }
}

/// A real adapter, or a failed test. Never a silent skip.
///
/// Each case gets its own device by default. `HORIZON_GPU_SHARE=1` hands every case in the process one
/// shared device instead, which never gets torn down: the NVIDIA driver crashes (see
/// `docs/coverage/adapter-paths.md`) were seen only under repeated device creation and teardown.
pub fn gpu() -> GraphicsDevice {
    assert_eq!(
        std::env::var(GATE).as_deref(),
        Ok("1"),
        "this case needs a real adapter: set {GATE}=1 (a case that cannot draw must not pass)"
    );
    if std::env::var("HORIZON_GPU_SHARE").as_deref() == Ok("1") {
        static SHARED: std::sync::OnceLock<GraphicsDevice> = std::sync::OnceLock::new();
        return SHARED.get_or_init(open).clone();
    }
    open()
}

fn open() -> GraphicsDevice {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    trace(format_args!("gpu #{n}: requesting adapter and device"));
    let gpu = pollster::block_on(GraphicsDevice::headless())
        .unwrap_or_else(|e| panic!("no WebGPU adapter, so nothing was drawn: {e}"));
    let info = gpu.adapter.get_info();
    // Errors the device reports outside a scope would otherwise surface only as the default panic;
    // print them first with the case that caused them, then fail exactly as the default does.
    gpu.device
        .on_uncaptured_error(std::sync::Arc::new(|e: horizon_gpu::Error| {
            eprintln!("uncaptured wgpu error: {e}");
            panic!("uncaptured wgpu error: {e}");
        }));
    eprintln!(
        "adapter: {} on {:?} ({:?})",
        info.name, info.backend, info.device_type
    );
    trace(format_args!(
        "gpu #{n}: ready driver={:?} info={:?} vendor={:#x} device={:#x} features={:?}",
        info.driver,
        info.driver_info,
        info.vendor,
        info.device,
        gpu.device.features()
    ));
    if info.device_type == horizon_gpu::DeviceType::Cpu {
        assert_eq!(
            std::env::var("HORIZON_GPU_ALLOW_SOFTWARE").as_deref(),
            Ok("1"),
            "adapter {} is a software rasteriser, not hardware (HORIZON_GPU_ALLOW_SOFTWARE=1 allows it)",
            info.name
        );
    }
    gpu
}

/// Draws `canvas` with the canvas renderer into a fresh target and reads it back.
pub fn draw(
    gpu: &GraphicsDevice,
    w: u32,
    h: u32,
    canvas: &Canvas,
    clear: Option<Color>,
) -> Vec<u8> {
    let mut renderer = Renderer2D::offscreen(gpu);
    let target = gpu.target(w, h).unwrap();
    renderer.render(&target, canvas, clear).unwrap();
    read(gpu, &target)
}

pub fn read(gpu: &GraphicsDevice, target: &RenderTarget) -> Vec<u8> {
    trace("readback begin");
    let pixels = pollster::block_on(target.read_rgba(gpu)).unwrap();
    trace("readback done");
    pixels
}

/// A picture of flat rectangles over a clear colour, drawn by the real canvas renderer.
pub fn picture(
    gpu: &GraphicsDevice,
    w: u32,
    h: u32,
    clear: Color,
    rects: &[(Rect, Color)],
) -> RenderTarget {
    let mut renderer = Renderer2D::offscreen(gpu);
    let target = gpu.target(w, h).unwrap();
    let mut canvas = Canvas::new();
    for (rect, color) in rects {
        canvas.fill_rect(*rect, *color);
    }
    renderer.render(&target, &canvas, Some(clear)).unwrap();
    target
}

pub fn at(pixels: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
    let o = (y * width + x) * 4;
    [pixels[o], pixels[o + 1], pixels[o + 2], pixels[o + 3]]
}

/// Asserts `got` is within `tol` byte values of `want` on every channel. `want` is in 0..=255 and may
/// be fractional, because an oracle's result seldom lands on a whole byte.
pub fn near(label: &str, got: [u8; 4], want: [f32; 4], tol: f32) {
    let off = got
        .iter()
        .zip(want)
        .map(|(g, w)| (*g as f32 - w).abs())
        .fold(0.0f32, f32::max);
    assert!(
        off <= tol,
        "{label}: got {got:?}, expected {want:?} (+/-{tol}), off by {off:.2}"
    );
}

/// How many pixels differ from `reference` by more than `tol` on some channel.
pub fn count_differing(pixels: &[u8], reference: [u8; 4], tol: u8) -> usize {
    pixels
        .chunks_exact(4)
        .filter(|p| p.iter().zip(reference).any(|(a, b)| a.abs_diff(b) > tol))
        .count()
}

/// A guard against a blank readback: at least `min` pixels differ from `blank`.
pub fn assert_drawn(label: &str, pixels: &[u8], blank: [u8; 4], min: usize) {
    let n = count_differing(pixels, blank, 0);
    assert!(
        n >= min,
        "{label}: only {n} pixels differ from {blank:?}, expected at least {min}"
    );
}

/// A colour from bytes, so an oracle starts from exactly what the target stores.
pub fn rgba8(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::rgba(
        r as f32 / 255.0,
        g as f32 / 255.0,
        b as f32 / 255.0,
        a as f32 / 255.0,
    )
}

/// Two triangles covering `rect`, uvs spanning `uv` = `[u0, v0, u1, v1]`, one colour at every corner.
pub fn quad(rect: Rect, uv: [f32; 4], color: Color) -> ([Vertex2D; 4], [u32; 6]) {
    quad4(rect, uv, [color; 4])
}

/// As [`quad`] with a colour per corner: top-left, top-right, bottom-right, bottom-left.
pub fn quad4(rect: Rect, uv: [f32; 4], colors: [Color; 4]) -> ([Vertex2D; 4], [u32; 6]) {
    let (x0, y0, x1, y1) = (rect.x, rect.y, rect.right(), rect.bottom());
    (
        [
            Vertex2D::new(Vec2::new(x0, y0), Vec2::new(uv[0], uv[1]), colors[0]),
            Vertex2D::new(Vec2::new(x1, y0), Vec2::new(uv[2], uv[1]), colors[1]),
            Vertex2D::new(Vec2::new(x1, y1), Vec2::new(uv[2], uv[3]), colors[2]),
            Vertex2D::new(Vec2::new(x0, y1), Vec2::new(uv[0], uv[3]), colors[3]),
        ],
        [0, 1, 2, 0, 2, 3],
    )
}

pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c < 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}
