//! RenderScaleCheck.GpuParity on the presentation adapter. No window resize or
//! surface format conversion is involved in these small RGBA8 comparisons.
use super::spatial_reference::{fsr1, gsr1};
use crate::cas_reference::{Math, Plane, cas};
use horizon::{
    graphics::{
        Canvas, GraphicsDevice, GraphicsError, Renderer2D,
        effects::{FrameScaler, FrameScalerMode},
    },
    prelude::{Color, Rect},
};
use std::sync::mpsc::{self, Receiver};

type Observations = Vec<(String, bool)>;

pub(super) type Pending = Receiver<Result<Observations, GraphicsError>>;
pub(super) fn start(gpu: GraphicsDevice) -> Pending {
    let (tx, rx) = mpsc::channel();
    let task = async move {
        let _ = tx.send(measure(&gpu).await);
    };
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_futures::spawn_local(task);
    #[cfg(not(target_arch = "wasm32"))]
    pollster::block_on(task);
    rx
}

// System.Random(1234) uses the seeded subtractive generator. Draw the two
// noisy channels only outside the solid edge and flat patch, as in Pattern.
fn pattern(w: usize, h: usize) -> Vec<u8> {
    let mut state = [0i32; 56];
    let mut last = 161803398 - 1234;
    state[55] = last;
    let mut next = 1;
    for i in 1..55 {
        state[(21 * i) % 55] = next;
        (last, next) = (next, (last - next).rem_euclid(i32::MAX));
    }
    for _ in 0..4 {
        for i in 1..56 {
            state[i] = (state[i] - state[1 + (i + 30) % 55]).rem_euclid(i32::MAX);
        }
    }
    let mut at = 0;
    let mut random = || {
        at = 1 + at % 55;
        state[at] = (state[at] - state[1 + (at + 20) % 55]).rem_euclid(i32::MAX);
        (state[at] as f64 / i32::MAX as f64 * 256.) as u8
    };
    let mut data = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let [r, g] = if x < w / 3 {
                [230, 20]
            } else if y < h / 3 {
                [40, 40]
            } else {
                [random(), random()]
            };
            data.extend_from_slice(&[r, g, if (x + y) % 2 == 0 { 255 } else { 0 }, 255]);
        }
    }
    data
}

async fn measure(gpu: &GraphicsDevice) -> Result<Observations, GraphicsError> {
    use FrameScalerMode::*;
    let mut results = Vec::new();
    let mut renderer = Renderer2D::offscreen(gpu);
    for (w, h, ow, oh, setting) in [
        (16, 12, 32, 24, 0.),
        (16, 12, 32, 24, 1.),
        (12, 9, 16, 12, 0.5),
        (15, 10, 16, 12, 0.),
        (20, 12, 24, 15, 0.25),
        (18, 9, 40, 20, 0.),
        (18, 9, 40, 20, 0.5),
        (18, 9, 40, 20, 1.),
    ]
    .into_iter()
    .map(|(w, h, ow, oh, s)| (w, h, ow, oh, Some(s)))
    .chain([(18, 9, 40, 20, None), (16, 12, 32, 24, None)])
    {
        let sharp = setting.unwrap_or(0.);
        let label = format!(
            "{w}x{h} -> {ow}x{oh} sharpness {sharp}{}",
            if setting.is_none() { " (default)" } else { "" }
        );
        let bytes = pattern(w, h);
        let src = Plane::from_rgba8(w, h, &bytes);
        let input = gpu.target(w as u32, h as u32)?;
        let output = gpu.target(ow as u32, oh as u32)?;
        let mut canvas = Canvas::new();
        for (i, p) in bytes.chunks_exact(4).enumerate() {
            canvas.fill_rect(
                Rect::new((i % w) as f32, (i / w) as f32, 1., 1.),
                Color::rgb8(p[0], p[1], p[2]),
            );
        }
        renderer.render(&input, &canvas, Some(Color::BLACK))?;
        results.push((
            format!("source pattern exact {label}"),
            input.read_rgba(gpu).await? == bytes,
        ));
        let modes: &[_] = match w {
            18 => &[Gsr1, Linear],
            20 => &[Fsr1, Gsr1],
            _ => &[Cas, Point, Fsr1, Gsr1],
        };
        let mut direct = Vec::new();
        for &mode in modes {
            let mut scaler = FrameScaler::new(mode);
            if let Some(value) = setting {
                scaler = scaler.with_sharpness(value);
            } else {
                results.push((
                    format!("{mode:?} default sharpness {}", scaler.sharpness),
                    scaler.sharpness == 0.,
                ));
            }
            scaler.render_scaled(gpu, &input, &output)?;
            let actual = output.read_rgba(gpu).await?;
            let expected = match mode {
                Cas => cas(&src, ow, oh, sharp, Math::Header),
                Point => Plane::from_fn(ow, oh, |x, y| {
                    src.pixel(((2 * x + 1) * w) / (2 * ow), ((2 * y + 1) * h) / (2 * oh))
                }),
                Fsr1 => fsr1(&src, ow, oh, sharp),
                Gsr1 => gsr1(&src, ow, oh, sharp),
                Fxaa => unreachable!("FXAA is not a spatial scaler"),
                Linear => {
                    let correction = actual
                        .iter()
                        .zip(&direct)
                        .enumerate()
                        .filter(|(i, _)| i % 4 != 3)
                        .map(|(_, (&a, &b))| a.abs_diff(b))
                        .max();
                    results.push((
                        format!("GSR1 vs linear correction {correction:?}/255 {label}"),
                        direct.len() == actual.len() && correction.is_some_and(|d| d <= 25),
                    ));
                    continue;
                }
            };
            let mut worst = 0;
            let mut near = 0;
            let mut pixels = 0;
            for (a, b) in actual.chunks_exact(4).zip(expected.rgba.chunks_exact(4)) {
                let mut error = 0;
                for (&got, &want) in a.iter().zip(b) {
                    let distance =
                        got.abs_diff((want.clamp(0., 1.) * 255.).round_ties_even() as u8);
                    error = error.max(distance);
                    near += usize::from(distance <= 3);
                }
                worst = worst.max(error);
                pixels += usize::from(error <= 3);
            }
            let ok = actual.len() == ow * oh * 4
                && expected.rgba.iter().all(|x| x.is_finite())
                && match mode {
                    Cas => worst <= 2,
                    Point => worst == 0,
                    Fsr1 => worst <= 3,
                    Gsr1 => pixels * 100 >= 98 * ow * oh,
                    Linear | Fxaa => unreachable!(),
                };
            results.push((format!("{mode:?} {label} worst {worst}/255, {pixels}/{} pixels and {near}/{} channels within 3",ow*oh,actual.len()),ok));
            if mode == Gsr1 && w == 18 {
                direct = actual;
            }
        }
    }
    Ok(results)
}
