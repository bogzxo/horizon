//! FXAA (`fxaa.wgsl`) and the tint and vignette effect (`tint_vignette.wgsl`), run through the public
//! `PostEffect` interface on real render targets.

use super::support::*;
use horizon::graphics::effects::{
    FrameScaler, FrameScalerMode, PostContext, PostEffect, TintVignetteEffect, TintVignetteParams,
};
use horizon::graphics::{Color, GraphicsDevice, Rect, RenderTarget};

fn run(
    gpu: &GraphicsDevice,
    effect: &mut dyn PostEffect,
    source: &RenderTarget,
    out: &RenderTarget,
) {
    effect
        .render(&PostContext::new(gpu, source, out, 0.016))
        .unwrap();
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn fxaa_leaves_flat_pictures_alone_and_softens_a_hard_edge_symmetrically() {
    let gpu = gpu();
    let n = 16usize;

    // Flat colour: contrast under the threshold returns the centre texel untouched.
    let flat = picture(&gpu, 16, 16, Color::rgba(0.25, 0.5, 0.75, 1.0), &[]);
    let out = gpu.target(16, 16).unwrap();
    run(
        &gpu,
        &mut FrameScaler::new(FrameScalerMode::Fxaa),
        &flat,
        &out,
    );
    let (before, after) = (read(&gpu, &flat), read(&gpu, &out));
    assert_drawn("flat", &after, [0, 0, 0, 0], n * n);
    assert_eq!(before, after, "FXAA changed a flat picture");

    // A vertical black/white edge at x = 8. The edge sits on a texel boundary, so the shader finds
    // no end to the edge (span 0) and moves each side toward the other by `0.5 * subpixel^2` of a
    // texel, with subpixel = smoothstep(|avg - luma| / contrast), avg the 3x3 weighted mean (1/3 on
    // both sides of this edge).
    let edge = picture(
        &gpu,
        16,
        16,
        Color::BLACK,
        &[(Rect::new(8., 0., 8., 16.), Color::WHITE)],
    );
    run(
        &gpu,
        &mut FrameScaler::new(FrameScalerMode::Fxaa),
        &edge,
        &out,
    );
    let after = read(&gpu, &out);
    let shift = 0.5 * smoothstep(0.0, 1.0, 1.0 / 3.0).powi(2);
    for y in 0..16 {
        near(
            "black side of the edge",
            at(&after, n, 7, y),
            [255. * shift, 255. * shift, 255. * shift, 255.],
            3.,
        );
        near(
            "white side of the edge",
            at(&after, n, 8, y),
            [
                255. * (1. - shift),
                255. * (1. - shift),
                255. * (1. - shift),
                255.,
            ],
            3.,
        );
        for x in [0, 3, 6] {
            near(
                "far black is untouched",
                at(&after, n, x, y),
                [0., 0., 0., 255.],
                0.,
            );
        }
        for x in [9, 12, 15] {
            near(
                "far white is untouched",
                at(&after, n, x, y),
                [255., 255., 255., 255.],
                0.,
            );
        }
    }
    // The two sides trade the same amount of light
    let sum = |p: &[u8]| p.chunks_exact(4).map(|c| c[0] as f32).sum::<f32>();
    let (a, b) = (sum(&read(&gpu, &edge)), sum(&after));
    assert!((a - b).abs() / a < 0.005, "light changed: {a} -> {b}");

    // The same edge turned on its side (a horizontal one) goes through the other branch of the
    // shader (`across_y`) and must come out as the transpose.
    let flat_top = picture(
        &gpu,
        16,
        16,
        Color::BLACK,
        &[(Rect::new(0., 8., 16., 8.), Color::WHITE)],
    );
    run(
        &gpu,
        &mut FrameScaler::new(FrameScalerMode::Fxaa),
        &flat_top,
        &out,
    );
    let turned = read(&gpu, &out);
    for y in 0..16 {
        for x in 0..16 {
            let a = at(&after, n, y, x);
            let b = at(&turned, n, x, y);
            near(&format!("transpose ({x},{y})"), b, a.map(f32::from), 1.);
        }
    }
}

fn tinted(gpu: &GraphicsDevice, source: &RenderTarget, params: TintVignetteParams) -> Vec<u8> {
    let out = gpu.target(source.size()[0], source.size()[1]).unwrap();
    run(gpu, &mut TintVignetteEffect::new(params), source, &out);
    read(gpu, &out)
}

/// The shader's colour path for one pixel: tint (linear, weighted by tint alpha), saturation,
/// brightness, vignette toward its colour, then the overlay, back to sRGB.
fn grade(src: [f32; 3], params: &TintVignetteParams, uv: [f32; 2], size: [f32; 2]) -> [f32; 3] {
    let lin = src.map(srgb_to_linear);
    let tint = params.tint.linear();
    let mut c = [0.0; 3];
    for i in 0..3 {
        let t = [tint.r, tint.g, tint.b][i];
        c[i] = lin[i] + (lin[i] * t - lin[i]) * tint.a.clamp(0., 1.);
    }
    let luma = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    for v in &mut c {
        *v = (luma + (*v - luma) * params.saturation.max(0.)) * params.brightness.max(0.);
    }
    let aspect = (size[0] / size[1]).max(1e-4);
    let round = params.vignette_roundness.clamp(0., 1.);
    let scale = [
        1.0 + (aspect.max(1.0) - 1.0) * round,
        1.0 + ((1.0 / aspect).max(1.0) - 1.0) * round,
    ];
    let dx = (uv[0] - params.vignette_center[0]) * 2.0 * scale[0];
    let dy = (uv[1] - params.vignette_center[1]) * 2.0 * scale[1];
    let dist = (dx * dx + dy * dy).sqrt();
    let inner = params.vignette_radius.max(0.);
    let vig = smoothstep(inner, inner + params.vignette_softness.max(1e-4), dist)
        * params.vignette_intensity.clamp(0., 1.);
    let vc = params.vignette_color.linear();
    let w = vig * vc.a.clamp(0., 1.);
    for (i, v) in [vc.r, vc.g, vc.b].into_iter().enumerate() {
        c[i] += (v - c[i]) * w;
    }
    let ov = params.overlay.linear();
    let a = ov.a.clamp(0., 1.);
    if a > 0.0 {
        // The source is opaque here, so out_a is 1
        for (i, v) in [ov.r, ov.g, ov.b].into_iter().enumerate() {
            c[i] = v * a + c[i] * (1.0 - a);
        }
    }
    c.map(|v| 255.0 * linear_to_srgb(v))
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn tint_saturation_brightness_and_overlay_work_in_linear_light() {
    let gpu = gpu();
    let source = picture(
        &gpu,
        8,
        8,
        rgba8(128, 128, 128, 255),
        &[(Rect::new(4., 0., 4., 8.), rgba8(255, 0, 0, 255))],
    );
    let sg = 128. / 255.;
    let cases: [(&str, TintVignetteParams); 5] = [
        ("identity", TintVignetteParams::identity()),
        (
            "tint",
            TintVignetteParams::identity().with_tint(Color::rgba(1., 0.5, 0.25, 1.)),
        ),
        (
            "half tint weight",
            TintVignetteParams::identity().with_tint(Color::rgba(1., 0.5, 0.25, 0.5)),
        ),
        (
            "desaturate and dim",
            TintVignetteParams::identity()
                .with_saturation(0.0)
                .with_brightness(0.5),
        ),
        (
            "overlay wash",
            TintVignetteParams::identity().with_overlay(Color::rgba(0., 0., 1., 0.5)),
        ),
    ];
    for (label, params) in cases {
        let px = tinted(&gpu, &source, params);
        assert_drawn(label, &px, [0, 0, 0, 0], 64);
        for (x, y, src) in [(1, 4, [sg; 3]), (6, 4, [1., 0., 0.])] {
            let uv = [(x as f32 + 0.5) / 8., (y as f32 + 0.5) / 8.];
            let want = grade(src, &params, uv, [8., 8.]);
            near(
                &format!("{label} ({x},{y})"),
                at(&px, 8, x, y),
                [want[0], want[1], want[2], 255.],
                2.,
            );
        }
    }
    // Identity must not move a byte
    assert_eq!(
        tinted(&gpu, &source, TintVignetteParams::identity()),
        read(&gpu, &source)
    );
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn vignette_darkens_from_the_radius_out_and_follows_roundness_and_centre() {
    let gpu = gpu();
    let white = |w, h| picture(&gpu, w, h, Color::WHITE, &[]);
    let base = TintVignetteParams::identity()
        .with_vignette_intensity(1.0)
        .with_vignette_radius(0.5)
        .with_vignette_softness(0.5);

    // A square picture: every pixel against the formula, and a mirror-symmetric result
    let square = white(32, 32);
    let px = tinted(&gpu, &square, base);
    for y in 0..32usize {
        for x in 0..32usize {
            let uv = [(x as f32 + 0.5) / 32., (y as f32 + 0.5) / 32.];
            let want = grade([1.; 3], &base, uv, [32., 32.]);
            near(
                &format!("({x},{y})"),
                at(&px, 32, x, y),
                [want[0], want[1], want[2], 255.],
                3.,
            );
            near(
                "mirror",
                at(&px, 32, 31 - x, y),
                at(&px, 32, x, y).map(f32::from),
                2.,
            );
        }
    }
    assert!(at(&px, 32, 16, 16)[0] >= 253, "the middle is lit");
    assert!(at(&px, 32, 0, 0)[0] <= 2, "the corner is fully darkened");
    assert!(
        at(&px, 32, 16, 4)[0] < at(&px, 32, 16, 12)[0],
        "darker toward the edge"
    );

    // A 2:1 picture: roundness 1 keeps the vignette a circle (the far left and right go dark
    // sooner than the top and bottom), roundness 0 an oval that follows the picture.
    let wide = white(64, 32);
    for roundness in [0.0f32, 1.0] {
        let params = base.with_vignette_roundness(roundness);
        let px = tinted(&gpu, &wide, params);
        for (x, y) in [(2, 16), (32, 2), (60, 16), (10, 8), (48, 24)] {
            let uv = [(x as f32 + 0.5) / 64., (y as f32 + 0.5) / 32.];
            let want = grade([1.; 3], &params, uv, [64., 32.]);
            near(
                &format!("roundness {roundness} ({x},{y})"),
                at(&px, 64, x, y),
                [want[0], want[1], want[2], 255.],
                3.,
            );
        }
    }

    // Moving the centre moves the lit area
    let moved = base.with_vignette_center([0.25, 0.5]);
    let px = tinted(&gpu, &square, moved);
    assert!(at(&px, 32, 8, 16)[0] >= 253, "lit around the new centre");
    assert!(
        at(&px, 32, 31, 16)[0] <= at(&px, 32, 0, 16)[0],
        "the far side from the centre is darker"
    );
}
