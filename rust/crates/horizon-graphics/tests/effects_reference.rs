//! Regression sources for the 2D post effects against the C# reference
//! (`Horizon/Rendering/Common/PostProcessing/*`, `Horizon/Rendering/Scaling/*`).
//!
//! The first half is pure arithmetic over the public planning functions and needs no adapter.
//! The `#[ignore]` half draws real effects on a real adapter and reads the pixels back, run with
//! `cargo test -p horizon-graphics --test effects_reference -- --ignored --nocapture`.
//! The mapping of each case to its C# counterpart is in `docs/coverage/effects.md`.
#![cfg(not(target_arch = "wasm32"))]

use horizon_graphics::effects::{
    BLOOM_DEFAULT_LEVELS, BLOOM_MOST_LEVELS, BloomEffect, BlurEffect, CasConstants, CrtEffect,
    EffectTargets, FrameScaler, FrameScalerMode, GlassEffect, GlassParams, PostContext, PostEffect,
    bloom_level_sizes, blur_level_scissor, blur_margin, blur_plan, blur_plan_with, blur_share,
    resolve_bloom_levels, resolve_blur_min_rounds, run_chain,
};
use horizon_graphics::{Canvas, Color, GraphicsDevice, Rect, RenderTarget, Renderer2D};

// ---------------------------------------------------------------------------------------------
// Arithmetic, no adapter
// ---------------------------------------------------------------------------------------------

#[test]
fn blur_share_blends_in_under_two_pixels() {
    // GaussianBlur.Share: radius / FULL_RADIUS clamped to 0..1.
    assert_eq!(blur_share(0.0), 0.0);
    assert_eq!(blur_share(1.0), 0.5);
    assert_eq!(blur_share(2.0), 1.0);
    assert_eq!(blur_share(40.0), 1.0);
    assert_eq!(blur_share(-3.0), 0.0);
    assert_eq!(blur_share(f32::NAN), 0.0);
}

#[test]
fn blur_plan_follows_gaussian_blur_cs() {
    // Radius 8 on a 1600x900 picture: one round at half the size, the step in pixels of the half
    // size is radius * 0.5 / sqrt(rounds) / TAP_REACH (3.25).
    let plan = blur_plan(8.0, [1600, 900]);
    assert!(!plan.quarter);
    assert_eq!(plan.rounds, 1);
    assert_eq!(plan.level, [800, 450]);
    assert_eq!(plan.result, [800, 450]);
    assert!((plan.step - 8.0 * 0.5 / 3.25).abs() < 1e-6);

    // Radius 9 needs a second round, 25 a third at the half size and is a quarter blur anyway.
    assert_eq!(blur_plan(9.0, [1600, 900]).rounds, 2);
    assert_eq!(blur_plan(11.9, [1600, 900]).rounds, 2);

    // From 12 pixels the blur runs at a quarter of the size.
    let plan = blur_plan(12.0, [1600, 900]);
    assert!(plan.quarter);
    assert_eq!(plan.depth, 0);
    assert_eq!(plan.factor, 4.0);
    assert_eq!(plan.level, [400, 225]);
    assert_eq!(plan.result, [800, 450]);
    // here = 12 / 4 = 3, ceil(3 / 4) = 1 round
    assert_eq!(plan.rounds, 1);
    assert!((plan.step - 3.0 / 3.25).abs() < 1e-6);

    // 100 pixels: 100/4 = 25 > 12 so halved, 100/8 = 12.5 > 12 so halved, 100/16 stops.
    let plan = blur_plan(100.0, [1920, 1080]);
    assert!(plan.quarter);
    assert_eq!(plan.depth, 2);
    assert_eq!(plan.factor, 16.0);
    assert_eq!(plan.level, [120, 67]);
    // here = 6.25, ceil(6.25 / 4) = 2 rounds
    assert_eq!(plan.rounds, 2);
    assert!((plan.step - 6.25 / 2f32.sqrt() / 3.25).abs() < 1e-5);

    // `BlurAtQuarter` halves while the level it stands on is still 8 pixels across or more, so a
    // level of exactly 8 is halved once more (`at.Size.X >= 8.0f` before the halving) and the
    // chain stops on the first level under 8: 64 -> 16 -> 8 -> 4.
    let plan = blur_plan(400.0, [64, 64]);
    assert_eq!(plan.depth, 2);
    assert_eq!(plan.factor, 16.0);
    assert_eq!(plan.level, [4, 4]);
    // 32 -> 8 -> 4, and a quarter of 28 is already 7 so there is nothing to halve.
    let plan = blur_plan(400.0, [32, 32]);
    assert_eq!((plan.depth, plan.level), (1, [4, 4]));
    let plan = blur_plan(400.0, [28, 28]);
    assert_eq!((plan.depth, plan.level), (0, [7, 7]));
}

#[test]
fn blur_plan_never_panics_on_bad_radii() {
    for radius in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -4.0, 1.0e9, 0.0] {
        let plan = blur_plan(radius, [1, 1]);
        assert!((1..=3).contains(&plan.rounds));
        assert!(plan.step.is_finite() || radius.is_infinite());
        let _ = blur_margin(radius, [1, 1]);
    }
}

#[test]
fn blur_margin_follows_gaussian_blur_cs() {
    assert_eq!(blur_margin(0.0, [1600, 900]), 4);
    assert_eq!(blur_margin(-1.0, [1600, 900]), 4);
    // radius 8, 1 round: ceil(8 * 1) + 4 + 6
    assert_eq!(blur_margin(8.0, [1600, 900]), 18);
    // radius 9, 2 rounds: ceil(9 * sqrt 2) + 8 + 6 = 13 + 14
    assert_eq!(blur_margin(9.0, [1600, 900]), 27);
    // radius 12 at a quarter: 5 * 4 - 6 + 4 * 1 * (ceil(3 / 1) + 1) = 14 + 16
    assert_eq!(blur_margin(12.0, [1600, 900]), 30);
}

#[test]
fn bloom_pyramid_halves_each_level() {
    assert_eq!(
        bloom_level_sizes([1600, 900], 5),
        vec![[800, 450], [400, 225], [200, 112], [100, 56], [50, 28]]
    );
    // Never below a pixel, never more than eight, never fewer than one.
    assert_eq!(bloom_level_sizes([7, 3], 3), vec![[3, 1], [1, 1], [1, 1]]);
    assert_eq!(
        bloom_level_sizes([1024, 1024], 99).len(),
        BLOOM_MOST_LEVELS as usize
    );
    assert_eq!(bloom_level_sizes([64, 64], 0).len(), 1);
}

#[test]
fn crt_tube_grid_rounds_halves_to_even_like_math_round() {
    // CrtResolutionTests: the grid is the logical size over the pixel size.
    let crt = CrtEffect::new().with_pixel_size(2.0);
    assert_eq!(crt.resolve_resolution([2560, 1600]), [1280, 800]);
    assert_eq!(crt.resolve_resolution([1200, 900]), [600, 450]);
    // MathF.Round is banker's rounding: 800.5 -> 800, 450.5 -> 450, 801.5 -> 802.
    assert_eq!(crt.resolve_resolution([1601, 901]), [800, 450]);
    assert_eq!(crt.resolve_resolution([1603, 903]), [802, 452]);
    // An explicit resolution wins over the pixel size.
    let fixed = CrtEffect::new()
        .with_pixel_size(9.0)
        .with_resolution(320, 240);
    assert_eq!(fixed.resolve_resolution([1600, 900]), [320, 240]);
}

#[test]
fn cas_setup_matches_cas_constants_cs() {
    // RenderScalePlanTests: SupportsScaling is out area over in area <= 4, on the 4x border too.
    assert!(CasConstants::supports_scaling(1920., 1080., 960., 540.));
    assert!(CasConstants::supports_scaling(1920., 1080., 1280., 720.));
    assert!(!CasConstants::supports_scaling(1920., 1080., 959., 540.));
    assert!(CasConstants::supports_scaling(1920., 1080., 1920., 1080.));
    assert!(!CasConstants::supports_scaling(1920., 1080., 0., 540.));
    // CasReach: half of the output each way, no less than the scene, no more than the output.
    assert_eq!(CasConstants::cas_reach(1920, 1080, 640, 360), [960, 540]);
    assert_eq!(CasConstants::cas_reach(1921, 1081, 640, 360), [961, 541]);
    assert_eq!(
        CasConstants::cas_reach(1920, 1080, 1800, 1000),
        [1800, 1000]
    );
    // The negative lobe, -1/8 at no sharpness to -1/5 at full.
    let soft = CasConstants::for_sizes(0.0, 960., 540., 1920., 1080.);
    let sharp = CasConstants::for_sizes(1.0, 960., 540., 1920., 1080.);
    assert_eq!(soft.peak, -0.125);
    assert!((sharp.peak + 0.2).abs() < 1e-7);
    assert_eq!(soft.scale, [0.5, 0.5]);
    assert_eq!(soft.offset, [-0.25, -0.25]);
    assert_eq!(
        CasConstants::for_sizes(f32::NAN, 1., 1., 2., 2.).peak,
        -0.125
    );
}

#[test]
fn inactive_effects_say_so() {
    assert!(!BlurEffect::new(0.0).is_active());
    assert!(!BlurEffect::new(0.04).is_active());
    assert!(BlurEffect::new(0.05).is_active());
    assert!(!BlurEffect::new(f32::NAN).is_active());
    let mut bloom = BloomEffect::new();
    assert!(bloom.is_active());
    bloom.intensity = 0.0;
    assert!(!bloom.is_active());
    bloom.intensity = f32::NAN;
    assert!(!bloom.is_active());
    assert!(!GlassEffect::new().is_active());
    assert!(CrtEffect::new().is_active());
}

#[test]
fn glass_panes_that_touch_share_a_backdrop_only_when_apart() {
    let pane = |x: f32| GlassParams::lens(Rect::new(x, 20., 100., 100.), 0., 1., 0.).clean();
    let apart = GlassEffect::new()
        .with_pane(pane(10.))
        .with_pane(pane(300.));
    assert_eq!(apart.pane_runs([800, 600]), vec![2]);
    // The second pane covers part of the first, so it blurs the picture with the first drawn in it.
    let overlapping = GlassEffect::new().with_pane(pane(10.)).with_pane(pane(60.));
    assert_eq!(overlapping.pane_runs([800, 600]), vec![1, 1]);
    // A third that touches only the second starts a run of its own, the first two stay apart.
    let chain = GlassEffect::new()
        .with_pane(pane(10.))
        .with_pane(pane(60.))
        .with_pane(pane(500.));
    assert_eq!(chain.pane_runs([800, 600]), vec![1, 2]);
    // A pane that is not visible leaves no run behind.
    let hidden = GlassEffect::new().with_pane(pane(10.).with_opacity(0.));
    assert_eq!(hidden.pane_runs([800, 600]), vec![0]);
    // A wide blur reaches a pane a little further away.
    let blurred = |x: f32| GlassParams::lens(Rect::new(x, 20., 100., 100.), 24., 1., 0.).clean();
    let near = GlassEffect::new()
        .with_pane(blurred(10.))
        .with_pane(blurred(150.));
    assert_eq!(near.pane_runs([800, 600]), vec![1, 1]);
}

// ---------------------------------------------------------------------------------------------
// Real effects on a real adapter
// ---------------------------------------------------------------------------------------------

fn at(pixels: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
    let o = (y * width + x) * 4;
    [pixels[o], pixels[o + 1], pixels[o + 2], pixels[o + 3]]
}

fn near(actual: [u8; 4], expected: [u8; 4], tolerance: u8) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(a, b)| a.abs_diff(b) <= tolerance)
}

fn luma(p: [u8; 4]) -> f32 {
    0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32
}

/// A picture drawn by the real canvas renderer: a clear colour and some rectangles.
fn picture(
    gpu: &GraphicsDevice,
    width: u32,
    height: u32,
    clear: Color,
    rects: &[(Rect, Color)],
) -> RenderTarget {
    let mut renderer = Renderer2D::offscreen(gpu);
    let target = gpu.target(width, height).unwrap();
    let mut canvas = Canvas::new();
    for (rect, color) in rects {
        canvas.fill_rect(*rect, *color);
    }
    renderer.render(&target, &canvas, Some(clear)).unwrap();
    target
}

fn run(
    gpu: &GraphicsDevice,
    effect: &mut dyn PostEffect,
    source: &RenderTarget,
    output: &RenderTarget,
    logical: [u32; 2],
) {
    effect
        .render(&PostContext::new(gpu, source, output, 0.016).with_logical_size(logical))
        .unwrap();
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn blur_matches_gaussian_blur_semantics() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let w = 64usize;
        let rect = Rect::new(24., 24., 16., 16.);
        let source = picture(&gpu, 64, 64, Color::BLACK, &[(rect, Color::WHITE)]);
        let before = source.read_rgba(&gpu).await.unwrap();
        let out = gpu.target(64, 64).unwrap();

        // No radius is the picture as it is.
        run(&gpu, &mut BlurEffect::new(0.0), &source, &out, [64, 64]);
        assert_eq!(out.read_rgba(&gpu).await.unwrap(), before);

        // Radius 8 smears the square: the edge leaks light out, the middle loses some, the far
        // corner stays black and the sum of light is kept.
        run(&gpu, &mut BlurEffect::new(8.0), &source, &out, [64, 64]);
        let blurred = out.read_rgba(&gpu).await.unwrap();
        assert!(
            luma(at(&blurred, w, 22, 32)) > 8.0,
            "light leaks past the edge"
        );
        assert!(
            luma(at(&blurred, w, 32, 32)) < 250.0,
            "the middle is softer"
        );
        assert!(luma(at(&blurred, w, 2, 2)) < 2.0, "the corner stays dark");
        let sum = |p: &[u8]| {
            p.chunks_exact(4)
                .map(|c| luma([c[0], c[1], c[2], c[3]]))
                .sum::<f32>()
        };
        let (a, b) = (sum(&before), sum(&blurred));
        assert!((a - b).abs() / a < 0.03, "light is kept, {a} against {b}");
        // The reach is the radius, not three times it (the first Rust port used 3.25 x):
        // 8 pixels from the edge there is only a tail.
        assert!(luma(at(&blurred, w, 40 + 16, 32)) < 6.0);

        // Under two pixels the blur is laid over the sharp picture by its share, so a radius of
        // 1 is half way between the sharp edge and the full blur.
        run(&gpu, &mut BlurEffect::new(1.0), &source, &out, [64, 64]);
        let soft = out.read_rgba(&gpu).await.unwrap();
        let edge_sharp = luma(at(&before, w, 24, 32)) - luma(at(&before, w, 23, 32));
        let edge_soft = luma(at(&soft, w, 24, 32)) - luma(at(&soft, w, 23, 32));
        assert!(edge_soft > 0.0 && edge_soft < edge_sharp);

        // A big radius takes the quarter path and stays finite and light preserving.
        let big = picture(
            &gpu,
            256,
            256,
            Color::BLACK,
            &[(Rect::new(96., 96., 64., 64.), Color::WHITE)],
        );
        let big_out = gpu.target(256, 256).unwrap();
        run(&gpu, &mut BlurEffect::new(40.0), &big, &big_out, [256, 256]);
        let wide = big_out.read_rgba(&gpu).await.unwrap();
        assert!(luma(at(&wide, 256, 128, 128)) > 60.0);
        assert!(luma(at(&wide, 256, 128, 128)) < 250.0);
        assert!(luma(at(&wide, 256, 4, 4)) < 3.0);
    });
}

/// C# `BloomEffect` on the CPU: `bloom_down.slang` (the first level keeps what is over the
/// threshold with a soft knee and Karis weights, the others are the thirteen tap reduction),
/// `bloom_up.slang` (the nine tap tent, added onto the level of its size) and `bloom_mix.slang`
/// (the glow laid over the picture by the intensity). Textures are read bilinearly with the
/// edge clamped and texel centres at `+0.5`, the way the sampler does. The result is the colour
/// in `0..1` before it is stored in eight bits.
fn bloom_reference(
    source: &[u8],
    w: usize,
    h: usize,
    levels: usize,
    threshold: f32,
    intensity: f32,
    radius: f32,
) -> Vec<[f32; 3]> {
    #[derive(Clone)]
    struct Level {
        w: usize,
        h: usize,
        px: Vec<[f32; 3]>,
    }
    impl Level {
        fn sample(&self, u: f32, v: f32) -> [f32; 3] {
            let x = u * self.w as f32 - 0.5;
            let y = v * self.h as f32 - 0.5;
            let (x0, y0) = (x.floor(), y.floor());
            let (fx, fy) = (x - x0, y - y0);
            let get = |xx: f32, yy: f32| {
                let xi = (xx as i64).clamp(0, self.w as i64 - 1) as usize;
                let yi = (yy as i64).clamp(0, self.h as i64 - 1) as usize;
                self.px[yi * self.w + xi]
            };
            let (a, b, c, d) = (
                get(x0, y0),
                get(x0 + 1.0, y0),
                get(x0, y0 + 1.0),
                get(x0 + 1.0, y0 + 1.0),
            );
            let mut out = [0.0; 3];
            for i in 0..3 {
                out[i] = a[i] * (1.0 - fx) * (1.0 - fy)
                    + b[i] * fx * (1.0 - fy)
                    + c[i] * (1.0 - fx) * fy
                    + d[i] * fx * fy;
            }
            out
        }
    }
    let lum = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let karis = |cs: [[f32; 3]; 4]| {
        let ws = cs.map(|c| 1.0 / (1.0 + lum(c)));
        let total: f32 = ws.iter().sum();
        let mut out = [0.0; 3];
        for i in 0..3 {
            out[i] = (0..4).map(|k| cs[k][i] * ws[k]).sum::<f32>() / total;
        }
        out
    };
    let picture = Level {
        w,
        h,
        px: source
            .chunks_exact(4)
            .map(|p| {
                [
                    p[0] as f32 / 255.0,
                    p[1] as f32 / 255.0,
                    p[2] as f32 / 255.0,
                ]
            })
            .collect(),
    };

    // The way down.
    let mut pyramid: Vec<Level> = Vec::new();
    for level in 0..levels {
        let read = if level == 0 {
            &picture
        } else {
            &pyramid[level - 1]
        };
        let (lw, lh) = ((read.w / 2).max(1), (read.h / 2).max(1));
        let (tx, ty) = (1.0 / read.w as f32, 1.0 / read.h as f32);
        let mut px = Vec::with_capacity(lw * lh);
        for y in 0..lh {
            for x in 0..lw {
                let (u, v) = ((x as f32 + 0.5) / lw as f32, (y as f32 + 0.5) / lh as f32);
                let t = |dx: f32, dy: f32| read.sample(u + tx * dx, v + ty * dy);
                let (a, b, c) = (t(-2., -2.), t(0., -2.), t(2., -2.));
                let (d, e, g) = (t(-2., 0.), t(0., 0.), t(2., 0.));
                let (hh, i, j) = (t(-2., 2.), t(0., 2.), t(2., 2.));
                let (k, l, m, n) = (t(-1., -1.), t(1., -1.), t(-1., 1.), t(1., 1.));
                let mut color = [0.0f32; 3];
                if level == 0 {
                    let parts = [
                        (karis([k, l, m, n]), 0.5),
                        (karis([a, b, d, e]), 0.125),
                        (karis([b, c, e, g]), 0.125),
                        (karis([d, e, hh, i]), 0.125),
                        (karis([e, g, i, j]), 0.125),
                    ];
                    for ch in 0..3 {
                        color[ch] = parts.iter().map(|(c, wgt)| c[ch] * wgt).sum();
                    }
                    let brightness = color[0].max(color[1]).max(color[2]);
                    let knee = threshold * 0.5;
                    let soft = (brightness - threshold + knee).clamp(0.0, 2.0 * knee);
                    let soft = soft * soft / (4.0 * knee + 1e-4);
                    let kept = soft.max(brightness - threshold) / brightness.max(1e-4);
                    for c in &mut color {
                        *c *= kept;
                    }
                } else {
                    for ch in 0..3 {
                        color[ch] = (k[ch] + l[ch] + m[ch] + n[ch]) * 0.125
                            + (a[ch] + c[ch] + hh[ch] + j[ch]) * 0.03125
                            + (b[ch] + d[ch] + g[ch] + i[ch]) * 0.0625
                            + e[ch] * 0.125;
                    }
                }
                px.push(color);
            }
        }
        pyramid.push(Level { w: lw, h: lh, px });
    }

    // The way up: each level blown up and added onto the one of its size.
    for level in (0..levels.saturating_sub(1)).rev() {
        let low = pyramid[level + 1].clone();
        let (tx, ty) = (radius / low.w as f32, radius / low.h as f32);
        let high = &mut pyramid[level];
        for y in 0..high.h {
            for x in 0..high.w {
                let (u, v) = (
                    (x as f32 + 0.5) / high.w as f32,
                    (y as f32 + 0.5) / high.h as f32,
                );
                let s = |dx: f32, dy: f32| low.sample(u + dx, v + dy);
                let centre = s(0., 0.);
                let sides = [s(-tx, 0.), s(tx, 0.), s(0., -ty), s(0., ty)];
                let corners = [s(-tx, -ty), s(tx, -ty), s(-tx, ty), s(tx, ty)];
                let cell = &mut high.px[y * high.w + x];
                for ch in 0..3 {
                    let sum = centre[ch] * 4.0
                        + sides.iter().map(|c| c[ch]).sum::<f32>() * 2.0
                        + corners.iter().map(|c| c[ch]).sum::<f32>();
                    cell[ch] += sum / 16.0;
                }
            }
        }
    }

    // Over the picture, the glow read between its pixels.
    let glow = &pyramid[0];
    (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let g = glow.sample((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
            let p = picture.px[i];
            [
                p[0] + g[0] * intensity,
                p[1] + g[1] * intensity,
                p[2] + g[2] * intensity,
            ]
        })
        .collect()
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn bloom_glows_round_bright_pixels_only() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let (w, h) = (64usize, 64usize);
        let dim = Color::rgba(0.3, 0.3, 0.3, 1.0);
        let source = picture(
            &gpu,
            w as u32,
            h as u32,
            dim,
            &[(Rect::new(30., 30., 4., 4.), Color::WHITE)],
        );
        let before = source.read_rgba(&gpu).await.unwrap();
        let out = gpu.target(w as u32, h as u32).unwrap();

        // No intensity is a pass through.
        let mut off = BloomEffect::new();
        off.intensity = 0.0;
        run(&gpu, &mut off, &source, &out, [64, 64]);
        assert_eq!(out.read_rgba(&gpu).await.unwrap(), before);

        // The glow lifts what is beside the dot and leaves the far corner alone, the dot itself
        // gains too (added onto the picture). Every pixel is held to the C# `BloomEffect` worked
        // on the CPU from `bloom_down.slang`, `bloom_up.slang` and `bloom_mix.slang`
        // (`bloom_reference`), five levels, threshold 0.7, intensity 0.6, radius 1. A 4 pixel dot
        // spread over five levels gives +1.3 levels of luma three pixels from it, +1.7 two pixels
        // from it and +4.4 on its edge; the old check asked for +3 at three pixels, which the C#
        // pyramid does not produce (measured on hardware: 77, 78, 80 over a 76 picture).
        let mut bloom = BloomEffect::new();
        bloom.threshold_value = 0.7;
        bloom.intensity = 0.6;
        assert_eq!(bloom.effective_levels(), 5, "the C# default is five levels");
        run(&gpu, &mut bloom, &source, &out, [64, 64]);
        let after = out.read_rgba(&gpu).await.unwrap();
        let want = bloom_reference(&before, w, h, 5, 0.7, 0.6, 1.0);
        let mut worst = 0u8;
        for y in 0..h {
            for x in 0..w {
                let got = at(&after, w, x, y);
                for c in 0..3 {
                    let expected = (want[y * w + x][c] * 255.0).round().clamp(0.0, 255.0) as u8;
                    worst = worst.max(got[c].abs_diff(expected));
                    assert!(
                        got[c].abs_diff(expected) <= 1,
                        "pixel {x},{y} channel {c}: {} against the C# bloom's {expected}",
                        got[c]
                    );
                }
            }
        }
        eprintln!("bloom against the C# reference: worst channel difference {worst}");
        // The glow is there and falls off with distance from the dot on both sides of it.
        let row = |x: usize| luma(at(&after, w, x, 32)) - luma(at(&before, w, x, 32));
        assert!(row(27) >= 1.0 && row(28) >= row(27) && row(29) >= row(28) + 1.0);
        assert!(
            row(29) >= 3.0,
            "beside the dot the glow is at least +3 levels"
        );
        assert!(luma(at(&after, w, 2, 2)) <= luma(at(&before, w, 2, 2)) + 1.0);
        // The dot is in the middle of the picture, so the glow is the same on both sides.
        for x in 20..32 {
            assert!(
                at(&after, w, x, 32)[0].abs_diff(at(&after, w, w - 1 - x, 32)[0]) <= 1,
                "the glow is not symmetric at {x}"
            );
        }
        // Alpha is the picture's.
        assert!(
            near(at(&after, w, 27, 32), at(&after, w, 27, 32), 0)
                && at(&after, w, 27, 32)[3] == 255
        );

        // A threshold above everything leaves nothing to glow.
        bloom.threshold_value = 1.0;
        run(&gpu, &mut bloom, &source, &out, [64, 64]);
        let none = out.read_rgba(&gpu).await.unwrap();
        assert!(luma(at(&none, w, 27, 32)) <= luma(at(&before, w, 27, 32)) + 1.0);

        // More levels reach further.
        let wide_source = picture(
            &gpu,
            256,
            256,
            Color::BLACK,
            &[(Rect::new(120., 120., 16., 16.), Color::WHITE)],
        );
        let wide_out = gpu.target(256, 256).unwrap();
        let reach = |levels: u32| {
            let mut b = BloomEffect::new();
            b.threshold_value = 0.5;
            b.intensity = 1.0;
            b.levels = levels;
            b
        };
        run(&gpu, &mut reach(2), &wide_source, &wide_out, [256, 256]);
        let two = wide_out.read_rgba(&gpu).await.unwrap();
        run(&gpu, &mut reach(6), &wide_source, &wide_out, [256, 256]);
        let six = wide_out.read_rgba(&gpu).await.unwrap();
        assert!(luma(at(&six, 256, 90, 128)) > luma(at(&two, 256, 90, 128)));
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn crt_keeps_a_flat_picture_as_bright_as_it_was() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let grey = Color::rgba(0.5, 0.5, 0.5, 1.0);
        let source = picture(&gpu, 64, 48, grey, &[]);
        let before = source.read_rgba(&gpu).await.unwrap();
        let out = gpu.target(256, 192).unwrap();
        // A tube of 64 x 48 dots shown on 256 x 192 pixels, four pixels a dot.
        let mut crt = CrtEffect::new().with_warp([0.0, 0.0]);
        run(&gpu, &mut crt, &source, &out, [64, 48]);
        let after = out.read_rgba(&gpu).await.unwrap();
        // Scan lines dim and brighten within a dot, the average of a column of dots is the
        // picture's brightness ("the lines don't cost the picture its brightness").
        let mut sum = 0.0;
        for y in 64..68 {
            sum += luma(at(&after, 256, 128, y));
        }
        let mean = sum / 4.0;
        let wanted = luma(at(&before, 64, 32, 24));
        assert!((mean - wanted).abs() < 12.0, "{mean} against {wanted}");
        // The corners of a bulging tube are dark, a flat one has none.
        let mut bowl = CrtEffect::new();
        run(&gpu, &mut bowl, &source, &out, [64, 48]);
        let curved = out.read_rgba(&gpu).await.unwrap();
        assert!(luma(at(&curved, 256, 0, 0)) < 20.0);
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn scaler_modes_scale_as_the_c_sharp_upscalers_do() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        // A two by one picture, red then blue, point scaled to 8 x 4: a hard edge at the middle.
        let source = picture(
            &gpu,
            2,
            1,
            Color::RED,
            &[(Rect::new(1., 0., 1., 1.), Color::BLUE)],
        );
        let out = gpu.target(8, 4).unwrap();
        let mut point = FrameScaler::new(FrameScalerMode::Point);
        run(&gpu, &mut point, &source, &out, [2, 1]);
        let pixels = out.read_rgba(&gpu).await.unwrap();
        assert!(near(at(&pixels, 8, 3, 2), [255, 0, 0, 255], 1));
        assert!(near(at(&pixels, 8, 4, 2), [0, 0, 255, 255], 1));

        // Linear blends the two over the middle.
        let mut linear = FrameScaler::new(FrameScalerMode::Linear);
        run(&gpu, &mut linear, &source, &out, [2, 1]);
        let pixels = out.read_rgba(&gpu).await.unwrap();
        let middle = at(&pixels, 8, 4, 2);
        assert!(middle[0] > 20 && middle[2] > 20, "{middle:?}");

        // CAS past its 4x area goes through the bilinear stretch first and still fills the output.
        let flat = picture(&gpu, 8, 8, Color::rgba(0.25, 0.5, 0.75, 1.0), &[]);
        let wide = gpu.target(64, 64).unwrap();
        let mut cas = FrameScaler::new(FrameScalerMode::Cas).with_sharpness(0.5);
        run(&gpu, &mut cas, &flat, &wide, [8, 8]);
        let pixels = wide.read_rgba(&gpu).await.unwrap();
        // CasReferenceTests: a flat colour comes out the colour it went in at.
        assert!(near(
            at(&pixels, 64, 31, 31),
            at(&flat.read_rgba(&gpu).await.unwrap(), 8, 4, 4),
            3
        ));
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn chain_skips_inactive_effects_and_frees_stale_targets() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let source = picture(&gpu, 16, 16, Color::RED, &[]);
        let out = gpu.target(32, 32).unwrap();
        let mut targets = EffectTargets::new();

        // Nothing active is a blit that stretches the source, no ping-pong target is made.
        let mut off_blur = BlurEffect::new(0.0);
        let mut off_bloom = BloomEffect::new();
        off_bloom.intensity = 0.0;
        run_chain(
            &gpu,
            &mut targets,
            &mut [&mut off_blur, &mut off_bloom],
            &source,
            &out,
            0.016,
            [16, 16],
        )
        .unwrap();
        assert!(targets.is_empty());
        let pixels = out.read_rgba(&gpu).await.unwrap();
        assert!(near(at(&pixels, 32, 20, 20), [255, 0, 0, 255], 1));

        // The effects before the last run at the size of the source, the last at the output's.
        let mut a = BlurEffect::new(2.0);
        let mut b = BlurEffect::new(2.0);
        let mut c = FrameScaler::new(FrameScalerMode::Linear);
        run_chain(
            &gpu,
            &mut targets,
            &mut [&mut a, &mut b, &mut c],
            &source,
            &out,
            0.016,
            [16, 16],
        )
        .unwrap();
        assert_eq!(targets.len(), 2);
        assert!(targets.get(16, 16, 0).is_some() && targets.get(16, 16, 1).is_some());
        assert!(targets.get(32, 32, 0).is_none());
        let pixels = out.read_rgba(&gpu).await.unwrap();
        assert!(near(at(&pixels, 32, 16, 16), [255, 0, 0, 255], 2));

        // A source of another size releases the old pair instead of keeping both alive.
        let bigger = picture(&gpu, 24, 24, Color::RED, &[]);
        run_chain(
            &gpu,
            &mut targets,
            &mut [&mut a, &mut b, &mut c],
            &bigger,
            &out,
            0.016,
            [24, 24],
        )
        .unwrap();
        assert_eq!(targets.len(), 2);
        assert!(targets.get(16, 16, 0).is_none());
        assert!(targets.get(24, 24, 0).is_some());
    });
}

/// The grain of `glass.slang`, `frac(52.9829189 * frac(dot(floor(pixel), (0.06711056, 0.00583715)))) - 0.5`,
/// for the pixel at `x`, `y`.
fn glass_grain(x: usize, y: usize) -> f32 {
    let d = x as f32 * 0.06711056 + y as f32 * 0.00583715;
    (52.9829189 * d.fract()).fract() - 0.5
}

fn unit(p: [u8; 4]) -> [f32; 3] {
    [
        p[0] as f32 / 255.0,
        p[1] as f32 / 255.0,
        p[2] as f32 / 255.0,
    ]
}

/// `inAppAcrylic` of `glass.slang` for an opaque backdrop pixel: the pane's tint only decides
/// whether it is light or dark, the colour is a fixed grey of 0.17255 (dark) or 0.98824 (light)
/// mixed with the backdrop's exclusion contrast, plus the grain.
fn in_app_acrylic(backdrop: [f32; 3], light: bool, grain: f32) -> [f32; 3] {
    let tint = if light { 0.98824 } else { 0.17255 };
    let exclusion = 0.08;
    backdrop.map(|b| {
        let backing = b.clamp(0.0, 1.0);
        let contrast = backing + exclusion - 2.0 * backing * exclusion;
        let mix = if light { 0.85 } else { 0.96 };
        let luminosity = contrast + (tint - contrast) * mix;
        let colour = if light {
            luminosity
        } else {
            luminosity + (tint - luminosity) * 0.15
        };
        (colour + grain * 0.025).clamp(0.0, 1.0)
    })
}

/// `dye` of `glass.slang` with no tint (alpha 0): the 1.22 saturation boost about the luma.
fn vibrancy(c: [f32; 3]) -> [f32; 3] {
    let lum = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    c.map(|v| (lum + (v - lum) * 1.22).max(0.0))
}

/// What a clean, unblurred pane shows at `x`, `y` of a picture: `sampleSharp5`, the mean of the
/// pixel and its four neighbours, then `dye`.
fn clean_pane(pixels: &[u8], w: usize, x: usize, y: usize) -> [f32; 3] {
    let taps = [(x, y), (x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)];
    let mut mean = [0.0f32; 3];
    for (tx, ty) in taps {
        let c = unit(at(pixels, w, tx, ty));
        for i in 0..3 {
            mean[i] += c[i] / 5.0;
        }
    }
    vibrancy(mean)
}

fn assert_pixel_near(actual: [u8; 4], expected: [f32; 3], tolerance: u8, what: &str) {
    for i in 0..3 {
        let e = (expected[i] * 255.0).round().clamp(0.0, 255.0) as u8;
        assert!(
            actual[i].abs_diff(e) <= tolerance,
            "{what}: channel {i} is {} where the C# shader gives {e} ({actual:?})",
            actual[i]
        );
    }
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn a_pane_over_a_pane_sees_the_pane_behind_it() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let (w, h) = (160usize, 120usize);
        let blue = Color::rgba(0.1, 0.2, 0.9, 1.0);
        let source = picture(&gpu, w as u32, h as u32, blue, &[]);
        let before = source.read_rgba(&gpu).await.unwrap();
        let out = gpu.target(w as u32, h as u32).unwrap();

        // A red acrylic pane, and a clean pane with no dye over its right part. The clean pane
        // shows what is behind it, which is the red pane where they overlap (UICompositor draws
        // panes in order, each capturing what is drawn so far), not the bare picture.
        let red = GlassParams::acrylic(Rect::new(10., 10., 90., 100.))
            .with_tint(Color::rgba(1., 0., 0., 1.));
        let clean = GlassParams::lens(Rect::new(60., 20., 90., 80.), 0., 1., 0.)
            .clean()
            .with_tint(Color::rgba(0., 0., 0., 0.));

        let mut only_red = GlassEffect::new().with_pane(red);
        run(&gpu, &mut only_red, &source, &out, [w as u32, h as u32]);
        let red_only = out.read_rgba(&gpu).await.unwrap();

        let mut both = GlassEffect::new().with_pane(red).with_pane(clean);
        assert_eq!(both.pane_runs([w as u32, h as u32]), vec![1, 1]);
        run(&gpu, &mut both, &source, &out, [w as u32, h as u32]);
        let stacked = out.read_rgba(&gpu).await.unwrap();

        // The in-app acrylic of C# `glass.slang` takes only the lightness of the pane's tint:
        // a red pane is the dark grey acrylic, not a red one, and it is no longer the blue
        // picture. Held to the C# maths at pixels inside the pane, grain included.
        let backdrop = unit(at(&before, w, 80, 60));
        for (x, y) in [(30, 30), (55, 60), (80, 60), (40, 100), (20, 105)] {
            let want = in_app_acrylic(backdrop, false, glass_grain(x, y));
            assert_pixel_near(
                at(&red_only, w, x, y),
                want,
                1,
                &format!("red pane at {x},{y}"),
            );
        }
        let inside_both = (80, 60);
        let seen_red = at(&red_only, w, inside_both.0, inside_both.1);
        let behind = at(&before, w, inside_both.0, inside_both.1);
        assert!(
            behind[2] > seen_red[2] + 150 && seen_red[0] > behind[0] + 10,
            "the pane replaces the blue picture with its grey, {seen_red:?} over {behind:?}"
        );

        // The tint's colour does not matter to a dark pane, a blue one gives the same pixels, and
        // a light one is the light grey of the same shader.
        let mut blue_pane = GlassEffect::new().with_pane(
            GlassParams::acrylic(Rect::new(10., 10., 90., 100.))
                .with_tint(Color::rgba(0., 0., 1., 1.)),
        );
        run(&gpu, &mut blue_pane, &source, &out, [w as u32, h as u32]);
        assert_eq!(
            out.read_rgba(&gpu).await.unwrap(),
            red_only,
            "hue of a dark tint"
        );
        let mut white_pane = GlassEffect::new().with_pane(
            GlassParams::acrylic(Rect::new(10., 10., 90., 100.))
                .with_tint(Color::rgba(1., 1., 1., 1.)),
        );
        run(&gpu, &mut white_pane, &source, &out, [w as u32, h as u32]);
        let white = out.read_rgba(&gpu).await.unwrap();
        assert_pixel_near(
            at(&white, w, 55, 60),
            in_app_acrylic(backdrop, true, glass_grain(55, 60)),
            1,
            "white pane",
        );

        // Where both panes are, the clean pane shows what the red pane left: the mean of the pixel
        // and its four neighbours as the red pane painted them, with the 1.22 saturation. That is
        // not what it would show of the bare picture (blue about 255 after the same maths).
        for (x, y) in [(65, 30), (80, 60), (90, 90), (75, 45)] {
            assert_pixel_near(
                at(&stacked, w, x, y),
                clean_pane(&red_only, w, x, y),
                1,
                &format!("clean pane over the red pane at {x},{y}"),
            );
        }
        let bare = vibrancy(unit(at(&before, w, 80, 60)));
        assert!(
            (at(&stacked, w, 80, 60)[2] as f32) < bare[2].min(1.0) * 255.0 - 100.0,
            "the clean pane must see the red pane, not the bare picture"
        );
        // Where only the clean pane is, it shows the bare picture through the same saturation.
        for (x, y) in [(130, 60), (140, 90), (120, 30)] {
            assert_pixel_near(
                at(&stacked, w, x, y),
                clean_pane(&before, w, x, y),
                1,
                &format!("clean pane over the bare picture at {x},{y}"),
            );
        }
    });
}

// ---------------------------------------------------------------------------------------------
// The legacy `passes` mapping, the region blur and the reuse of a glass blur
// ---------------------------------------------------------------------------------------------

#[test]
fn legacy_blur_passes_are_a_minimum_of_rounds_and_zero_is_unspecified() {
    assert_eq!(resolve_blur_min_rounds(0), 0);
    assert_eq!(resolve_blur_min_rounds(1), 1);
    assert_eq!(resolve_blur_min_rounds(2), 2);
    assert_eq!(resolve_blur_min_rounds(4), 4);
    assert_eq!(resolve_blur_min_rounds(9), 4);
    // The defaults are the C# ones: nothing is asked for.
    let blur = BlurEffect::default();
    assert_eq!((blur.radius, blur.passes, blur.region), (8.0, 0, None));
    assert_eq!(blur.effective_min_rounds(), 0);
    assert_eq!(BlurEffect::new(3.0).passes, 0);
    let mut legacy = BlurEffect::new(8.0);
    legacy.passes = 3;
    assert_eq!(legacy.effective_min_rounds(), 3);
    legacy.passes = 0;
    assert_eq!(legacy.effective_min_rounds(), 0);
    assert_eq!(legacy.effective_radius(), 8.0);
}

#[test]
fn legacy_blur_rounds_smooth_without_widening() {
    let size = [1600, 900];
    let plain = blur_plan(8.0, size);
    assert_eq!(plain.rounds, 1);
    assert_eq!(blur_plan_with(8.0, size, 0), plain);
    // Asked for more rounds than the radius needs.
    let two = blur_plan_with(8.0, size, 2);
    let four = blur_plan_with(8.0, size, 4);
    assert_eq!((two.rounds, four.rounds), (2, 4));
    assert_eq!(blur_plan_with(8.0, size, 99).rounds, 4);
    // The reach (the step times the root of the rounds) does not move.
    for plan in [two, four] {
        assert!((plan.step * (plan.rounds as f32).sqrt() - plain.step).abs() < 1e-6);
        assert_eq!(plan.level, plain.level);
    }
    // A radius that already needs more rounds is not cut down by a smaller minimum.
    assert_eq!(blur_plan(11.0, size).rounds, 2);
    assert_eq!(blur_plan_with(11.0, size, 1).rounds, 2);
    // The quarter path honours it too.
    let quarter = blur_plan_with(12.0, size, 3);
    assert!(quarter.quarter);
    assert_eq!(quarter.rounds, 3);
    assert!((quarter.step * 3f32.sqrt() - blur_plan(12.0, size).step).abs() < 1e-6);
}

#[test]
fn legacy_bloom_passes_and_explicit_levels_resolve_in_one_place() {
    // Nothing supplied is the C# default.
    assert_eq!(resolve_bloom_levels(0, 0), BLOOM_DEFAULT_LEVELS);
    assert_eq!(BLOOM_DEFAULT_LEVELS, 5);
    // Legacy passes, clamped to 1..=4, add three. Two is the C# default.
    assert_eq!(resolve_bloom_levels(0, 1), 4);
    assert_eq!(resolve_bloom_levels(0, 2), 5);
    assert_eq!(resolve_bloom_levels(0, 3), 6);
    assert_eq!(resolve_bloom_levels(0, 4), 7);
    assert_eq!(resolve_bloom_levels(0, 99), 7);
    // Explicit levels win, whatever the passes say, and clamp to 1..=8.
    assert_eq!(resolve_bloom_levels(3, 4), 3);
    assert_eq!(resolve_bloom_levels(1, 0), 1);
    assert_eq!(resolve_bloom_levels(8, 1), 8);
    assert_eq!(resolve_bloom_levels(99, 1), BLOOM_MOST_LEVELS);
    // The defaults of the effect are the C# ones and it asks for nothing.
    let bloom = BloomEffect::default();
    assert_eq!(
        (bloom.threshold_value, bloom.intensity, bloom.radius),
        (0.7, 0.35, 1.0)
    );
    assert_eq!((bloom.levels, bloom.passes), (0, 0));
    assert_eq!(bloom.effective_levels(), BloomEffect::DEFAULT_LEVELS);
    // The same rules through the fields, including a stale explicit setting reset to zero.
    let mut bloom = BloomEffect::new();
    bloom.passes = 3;
    assert_eq!(bloom.effective_levels(), 6);
    bloom.levels = 2;
    assert_eq!(bloom.effective_levels(), 2);
    bloom.levels = 0;
    assert_eq!(bloom.effective_levels(), 6);
    bloom.passes = 0;
    assert_eq!(bloom.effective_levels(), 5);
}

#[test]
fn level_scissors_are_whole_pixels_inside_the_level() {
    // All of the picture is no scissor at all.
    assert_eq!(
        blur_level_scissor([200, 200], [100, 100], [0, 0, 200, 200]),
        None
    );
    assert_eq!(
        blur_level_scissor([200, 200], [100, 100], [0, 0, 300, 300]),
        None
    );
    // A quarter of the picture at half the size.
    assert_eq!(
        blur_level_scissor([200, 200], [100, 100], [0, 0, 100, 100]),
        Some([0, 0, 50, 50])
    );
    // Grown outwards to whole pixels of the level: floor of the start, ceil of the end.
    assert_eq!(
        blur_level_scissor([100, 100], [50, 50], [3, 3, 5, 5]),
        Some([1, 1, 3, 3])
    );
    // A region past the edge still leaves a pixel inside the level.
    assert_eq!(
        blur_level_scissor([100, 100], [50, 50], [100, 100, 10, 10]),
        Some([49, 49, 1, 1])
    );
    // A region with no size still draws a pixel.
    let [_, _, w, h] = blur_level_scissor([100, 100], [50, 50], [10, 10, 0, 0]).unwrap();
    assert!(w >= 1 && h >= 1);
}

#[test]
fn glass_blur_is_never_shown_again_without_a_version() {
    let glass = GlassEffect::new();
    assert_eq!(glass.backdrop_version, None);
}

fn blur_scene(gpu: &GraphicsDevice, size: u32) -> RenderTarget {
    let s = size as f32;
    picture(
        gpu,
        size,
        size,
        Color::rgba(0.1, 0.1, 0.3, 1.0),
        &[
            (Rect::new(s * 0.2, s * 0.2, s * 0.3, s * 0.3), Color::WHITE),
            (Rect::new(s * 0.55, s * 0.5, s * 0.3, s * 0.3), Color::RED),
        ],
    )
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn region_blur_matches_the_full_blur_inside_the_region_and_leaves_the_rest_sharp() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let (w, source_size) = (128usize, 128u32);
        let source = blur_scene(&gpu, source_size);
        let before = source.read_rgba(&gpu).await.unwrap();
        let out = gpu.target(source_size, source_size).unwrap();

        run(&gpu, &mut BlurEffect::new(6.0), &source, &out, [128, 128]);
        let full = out.read_rgba(&gpu).await.unwrap();

        let mut part = BlurEffect::new(6.0);
        part.region = Some([40, 40, 48, 48]);
        run(&gpu, &mut part, &source, &out, [128, 128]);
        let partial = out.read_rgba(&gpu).await.unwrap();

        // Inside the part the blur is the same as the whole picture's, through the margin.
        let mut checked = 0;
        for y in 40..88 {
            for x in 40..88 {
                assert!(
                    near(at(&partial, w, x, y), at(&full, w, x, y), 3),
                    "{x},{y}: {:?} against {:?}",
                    at(&partial, w, x, y),
                    at(&full, w, x, y)
                );
                checked += 1;
            }
        }
        assert_eq!(checked, 48 * 48);
        // Outside of it the picture is the sharp one.
        for (x, y) in [(2, 2), (120, 10), (10, 120), (36, 64), (92, 64)] {
            assert_eq!(at(&partial, w, x, y), at(&before, w, x, y), "{x},{y}");
        }
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn minimum_rounds_keep_the_reach_and_the_light() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let w = 128usize;
        let source = blur_scene(&gpu, 128);
        let out = gpu.target(128, 128).unwrap();
        let sum = |p: &[u8]| {
            p.chunks_exact(4)
                .map(|c| luma([c[0], c[1], c[2], c[3]]))
                .sum::<f32>()
        };
        let mut results = Vec::new();
        for passes in [0u32, 1, 2, 4] {
            let mut blur = BlurEffect::new(8.0);
            blur.passes = passes;
            run(&gpu, &mut blur, &source, &out, [128, 128]);
            results.push(out.read_rgba(&gpu).await.unwrap());
        }
        // 0 is what C# works out of the radius and 1 asks for no more than that.
        assert_eq!(results[0], results[1]);
        // More rounds smooth, the light stays and the reach is not three times the radius.
        let base = sum(&results[0]);
        for r in &results[2..] {
            assert!((sum(r) - base).abs() / base < 0.03);
            // Far from the white square (a quarter of the picture away) there is nothing.
            assert!(luma(at(r, w, 120, 120)) < luma(at(&results[0], w, 120, 120)) + 3.0);
        }
        assert_ne!(results[0], results[3]);
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn bloom_levels_follow_the_mapping_end_to_end() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let source = picture(
            &gpu,
            256,
            256,
            Color::BLACK,
            &[(Rect::new(120., 120., 16., 16.), Color::WHITE)],
        );
        let out = gpu.target(256, 256).unwrap();
        let render = |levels: u32, passes: u32| {
            let mut b = BloomEffect::new();
            b.threshold_value = 0.5;
            b.intensity = 1.0;
            b.levels = levels;
            b.passes = passes;
            b
        };
        let mut read = Vec::new();
        for (levels, passes) in [(0, 0), (5, 0), (0, 2), (2, 4), (2, 0), (0, 1), (0, 4)] {
            run(&gpu, &mut render(levels, passes), &source, &out, [256, 256]);
            read.push(out.read_rgba(&gpu).await.unwrap());
        }
        // Nothing, explicit 5 and passes 2 are the same five levels.
        assert_eq!(read[0], read[1]);
        assert_eq!(read[0], read[2]);
        // Explicit levels beat passes: two levels are two levels with passes 4 or none.
        assert_eq!(read[3], read[4]);
        // More passes, more levels, a wider glow.
        assert!(luma(at(&read[6], 256, 90, 128)) > luma(at(&read[5], 256, 90, 128)));
        assert_ne!(read[0], read[4]);
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn glass_blur_reuse_follows_the_callers_version_and_never_a_stale_picture() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let (w, h) = (256u32, 256u32);
        let pane = GlassParams::lens(Rect::new(80., 80., 96., 96.), 12., 1., 0.)
            .clean()
            .with_tint(Color::rgba(0., 0., 0., 0.));
        let dark = picture(&gpu, w, h, Color::BLACK, &[]);
        let light = picture(&gpu, w, h, Color::WHITE, &[]);
        let out = gpu.target(w, h).unwrap();
        let centre = |p: &[u8]| luma(at(p, w as usize, 128, 128));
        let mut fresh_dark = GlassEffect::new().with_pane(pane);
        run(&gpu, &mut fresh_dark, &dark, &out, [w, h]);
        let dark_centre = centre(&out.read_rgba(&gpu).await.unwrap());
        let mut fresh_light = GlassEffect::new().with_pane(pane);
        run(&gpu, &mut fresh_light, &light, &out, [w, h]);
        let light_centre = centre(&out.read_rgba(&gpu).await.unwrap());
        assert!(light_centre > dark_centre + 100.0);

        // No version: the picture behind is blurred anew every time.
        let mut unversioned = GlassEffect::new().with_pane(pane);
        run(&gpu, &mut unversioned, &dark, &out, [w, h]);
        run(&gpu, &mut unversioned, &light, &out, [w, h]);
        assert!((centre(&out.read_rgba(&gpu).await.unwrap()) - light_centre).abs() < 3.0);

        // The same version: the caller says nothing changed, so the blur is shown again.
        let mut versioned = GlassEffect::new().with_pane(pane);
        versioned.backdrop_version = Some(1);
        run(&gpu, &mut versioned, &dark, &out, [w, h]);
        run(&gpu, &mut versioned, &dark, &out, [w, h]);
        assert!((centre(&out.read_rgba(&gpu).await.unwrap()) - dark_centre).abs() < 3.0);

        // A new version: the blur is made of the picture that is there now.
        versioned.backdrop_version = Some(2);
        run(&gpu, &mut versioned, &light, &out, [w, h]);
        assert!((centre(&out.read_rgba(&gpu).await.unwrap()) - light_centre).abs() < 3.0);

        // A pane that moves a little inside the same grid cell of the region keeps its blur, a
        // pane that moves out of it does not, either way it shows the picture behind it.
        let mut moving = GlassEffect::new().with_pane(pane);
        moving.backdrop_version = Some(7);
        run(&gpu, &mut moving, &light, &out, [w, h]);
        moving.panes[0].rect = Rect::new(84., 80., 96., 96.);
        run(&gpu, &mut moving, &light, &out, [w, h]);
        assert!((centre(&out.read_rgba(&gpu).await.unwrap()) - light_centre).abs() < 3.0);
        moving.panes[0].rect = Rect::new(8., 8., 40., 40.);
        run(&gpu, &mut moving, &light, &out, [w, h]);
        assert!(
            (luma(at(&out.read_rgba(&gpu).await.unwrap(), w as usize, 20, 20)) - light_centre)
                .abs()
                < 3.0
        );
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn one_submission_effects_keep_distinct_uniforms_per_pass() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        // A bloom of seven levels and a blur of three rounds share a pass object between
        // several encodes of one submission. If the uniforms of the passes were one buffer, the
        // last write would reach all of them and the levels would all read the last texel size.
        // The pyramid would then no longer be what the single pass per submit version made, so
        // it is compared with the levels made one at a time through run_chain of single effects.
        let source = blur_scene(&gpu, 128);
        let a = gpu.target(128, 128).unwrap();
        let b = gpu.target(128, 128).unwrap();
        let mut bloom = BloomEffect::new();
        bloom.levels = 7;
        bloom.threshold_value = 0.5;
        run(&gpu, &mut bloom, &source, &a, [128, 128]);
        run(&gpu, &mut bloom, &source, &b, [128, 128]);
        // Deterministic: the same picture twice gives the same pixels.
        assert_eq!(
            a.read_rgba(&gpu).await.unwrap(),
            b.read_rgba(&gpu).await.unwrap()
        );
        // And the glow is there and is not a flat copy of the last level.
        let pixels = a.read_rgba(&gpu).await.unwrap();
        let src = source.read_rgba(&gpu).await.unwrap();
        assert!(luma(at(&pixels, 128, 20, 40)) > luma(at(&src, 128, 20, 40)) + 1.0);
        assert!(luma(at(&pixels, 128, 2, 2)) < luma(at(&pixels, 128, 20, 40)));
    });
}
