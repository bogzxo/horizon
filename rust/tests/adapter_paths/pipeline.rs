//! The pipeline's own post and transition shaders, reached through `Pipeline2D`: the fade and grade
//! passes, the exposure compute and draw passes, the four screen transitions, and FXAA as the
//! pipeline's scaler.

use super::support::*;
use horizon::graphics::effects::{PostContext, PostEffect};
use horizon::graphics::{Canvas, Color, GraphicsDevice, Rect, RenderTarget};
use horizon::pipeline2d::{
    ColorGradePass2D, ExposureEffect, ExposureParams, FadePass2D, FrameInput2D, Pipeline2D,
    RenderPipeline, TransitionSpec2D,
};

fn pipeline(gpu: &GraphicsDevice) -> Pipeline2D {
    let mut p = Pipeline2D::new(gpu, RenderTarget::FORMAT);
    p.config_mut().pipeline = RenderPipeline::Fancy;
    p.config_mut().scaler_mode = None;
    p
}

fn flat(w: f32, h: f32, color: Color) -> Canvas {
    let mut c = Canvas::new();
    c.fill_rect(Rect::new(0., 0., w, h), color);
    c
}

fn frame(gpu: &GraphicsDevice, p: &mut Pipeline2D, w: u32, h: u32, world: &Canvas) -> Vec<u8> {
    let target = gpu.target(w, h).unwrap();
    p.render_target(
        &target,
        1.0,
        FrameInput2D::new(world)
            .with_clear(Some(Color::BLACK))
            .with_timing(0.016, 0.0),
    )
    .unwrap();
    read(gpu, &target)
}

/// What a flat colour comes out as, per channel in bytes.
fn bytes(c: [f32; 3]) -> [f32; 4] {
    [c[0] * 255., c[1] * 255., c[2] * 255., 255.]
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn fade_pass_mixes_the_picture_toward_its_colour_by_opacity() {
    let gpu = gpu();
    let base = [204. / 255., 102. / 255., 51. / 255.];
    let world = flat(16., 16., Color::rgba(base[0], base[1], base[2], 1.));
    for opacity in [0.25f32, 1.0] {
        let mut p = pipeline(&gpu);
        p.post_mut()
            .add(FadePass2D::new(Color::rgba(0., 0., 1., 1.), opacity));
        let px = frame(&gpu, &mut p, 16, 16, &world);
        assert_drawn("fade", &px, [0, 0, 0, 255], 200);
        // mix(base, colour, opacity * colour.a)
        let want = [
            base[0] * (1. - opacity),
            base[1] * (1. - opacity),
            base[2] * (1. - opacity) + opacity,
        ];
        for (x, y) in [(0, 0), (8, 8), (15, 15)] {
            near(
                &format!("opacity {opacity} ({x},{y})"),
                at(&px, 16, x, y),
                bytes(want),
                2.,
            );
        }
    }
    // Opacity 0 switches the pass off: the picture is untouched
    let mut p = pipeline(&gpu);
    p.post_mut()
        .add(FadePass2D::new(Color::rgba(0., 0., 1., 1.), 0.0));
    let px = frame(&gpu, &mut p, 16, 16, &world);
    near("pass off", at(&px, 16, 8, 8), bytes(base), 1.);
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn grade_pass_applies_exposure_contrast_saturation_and_vignette() {
    let gpu = gpu();
    let (w, h) = (32usize, 32usize);
    let src = [153. / 255., 77. / 255., 26. / 255.];
    let world = flat(32., 32., Color::rgba(src[0], src[1], src[2], 1.));
    let mut grade = ColorGradePass2D::default();
    grade.exposure = 1.2;
    grade.contrast = 0.8;
    grade.saturation = 0.5;
    grade.vignette = 0.6;
    let mut p = pipeline(&gpu);
    p.post_mut().add(grade);
    let px = frame(&gpu, &mut p, w as u32, h as u32, &world);
    assert_drawn("grade", &px, [0, 0, 0, 255], 500);
    let mut darker_corner = 0;
    for y in 0..h {
        for x in 0..w {
            let uv = [(x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32];
            let mut c = src.map(|v| v * 1.2);
            c = c.map(|v| (v - 0.5) * 0.8 + 0.5);
            let luma = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            c = c.map(|v| luma + (v - luma) * 0.5);
            let d =
                (((uv[0] - 0.5).powi(2) + (uv[1] - 0.5).powi(2)).sqrt()) * std::f32::consts::SQRT_2;
            let vig = 1.0 - 0.6 * smoothstep(0.35, 1.0, d);
            let want = bytes(c.map(|v| (v * vig).clamp(0., 1.)));
            near(&format!("({x},{y})"), at(&px, w, x, y), want, 2.);
            if x < 2 && y < 2 {
                darker_corner += 1;
            }
        }
    }
    assert!(
        at(&px, w, 0, 0)[0] < at(&px, w, 16, 16)[0],
        "the corner is darker than the middle"
    );
    assert_eq!(darker_corner, 4);
}

fn exposed(gpu: &GraphicsDevice, params: ExposureParams, src: [u8; 3]) -> [u8; 4] {
    let world = flat(64., 64., rgba8(src[0], src[1], src[2], 255));
    let mut p = pipeline(gpu);
    p.post_mut().add(ExposureEffect::new(params));
    let px = frame(gpu, &mut p, 64, 64, &world);
    at(&px, 64, 32, 32)
}

/// The draw shader for one colour: `adapted` is the multiplier the measure pass settled on.
fn expose(c: [f32; 3], p: &ExposureParams, adapted: f32) -> [f32; 4] {
    let mut c = c.map(|v| v * p.exposure * adapted);
    let peak = p.max_peak;
    let knee = p.knee.clamp(0., 1.) * peak;
    let brightest = c[0].max(c[1]).max(c[2]);
    if p.knee < 1.0 && brightest > knee {
        let head = (peak - knee).max(0.001);
        let rolled = knee + head * (1.0 - (-(brightest - knee) / head).exp());
        c = c.map(|v| v * rolled / brightest);
    }
    let dark = ((adapted - 1.0) / (p.most_adapted - 1.0).max(1e-3)).clamp(0., 1.);
    let gamma = p.gamma * (1.0 + (p.dark_gamma - 1.0) * dark);
    bytes(c.map(|v| v.max(0.).powf(1.0 / gamma.max(0.05))))
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn exposure_draw_pass_applies_exposure_knee_and_gamma() {
    let gpu = gpu();
    let src = [153u8, 77, 26];
    let linear = src.map(|v| v as f32 / 255.);
    let cases: [(&str, ExposureParams); 4] = [
        ("exposure", ExposureParams::identity().with_exposure(0.5)),
        ("gamma", ExposureParams::identity().with_gamma(2.0)),
        (
            "knee",
            ExposureParams::identity()
                .with_exposure(2.0)
                .with_knee(0.8)
                .with_max_peak(1.0),
        ),
        (
            "dark gamma stays off without adaptation",
            ExposureParams::identity()
                .with_exposure(0.9)
                .with_dark_gamma(1.8),
        ),
    ];
    for (label, mut params) in cases {
        params.enabled = true;
        let got = exposed(&gpu, params, src);
        let want = expose(linear, &params, 1.0);
        near(label, got, want, 2.);
        assert!(got[0] > 0, "{label}: the picture is not blank");
    }
    // A rolled-off highlight never passes the peak
    let params = ExposureParams {
        enabled: true,
        ..ExposureParams::identity()
    }
    .with_exposure(8.0)
    .with_knee(0.5);
    let got = exposed(&gpu, params, [200, 200, 200]);
    near(
        "rolled highlight",
        got,
        expose([200. / 255.; 3], &params, 1.0),
        2.,
    );
    assert!(
        got[0] >= 250,
        "a bright highlight rolls toward the peak, not past or far under it: {got:?}"
    );
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn exposure_measure_pass_adapts_flat_pictures_toward_the_key() {
    let gpu = gpu();
    // A flat grey's weighted log-average luminance is the grey itself, so the compute pass settles
    // on `clamp((key / grey)^strength, least, most)` and the draw pass lands the picture on the key.
    let key = 0.35f32;
    for grey in [0.2f32, 0.5, 0.8] {
        let params = ExposureParams::identity()
            .with_adaptation(1.0)
            .with_key(key)
            .with_bounds(0.1, 4.0)
            .with_knee(1.0);
        let src = (grey * 255.0).round() as u8;
        let source = picture(&gpu, 64, 64, rgba8(src, src, src, 255), &[]);
        let out = gpu.target(64, 64).unwrap();
        let mut effect = ExposureEffect::new(ExposureParams {
            enabled: true,
            ..params
        });
        effect
            .render(&PostContext::new(&gpu, &source, &out, 0.016))
            .unwrap();
        let px = read(&gpu, &out);
        let g = src as f32 / 255.0;
        let desired = (key / g).clamp(0.1, 4.0);
        near(
            &format!("grey {grey}"),
            at(&px, 64, 32, 32),
            bytes([g * desired; 3]),
            3.,
        );
        // The middle of every picture lands on the key, 0.35 * 255 = 89
        near(
            &format!("grey {grey} lands on the key"),
            at(&px, 64, 10, 50),
            [89., 89., 89., 255.],
            4.,
        );
    }
    // Bounds clamp the adaptation: a very dark picture is only lifted by `most`
    let params = ExposureParams::identity()
        .with_adaptation(1.0)
        .with_key(key)
        .with_bounds(0.5, 1.6)
        .with_knee(1.0);
    let source = picture(&gpu, 64, 64, rgba8(13, 13, 13, 255), &[]);
    let out = gpu.target(64, 64).unwrap();
    ExposureEffect::new(ExposureParams {
        enabled: true,
        ..params
    })
    .render(&PostContext::new(&gpu, &source, &out, 0.016))
    .unwrap();
    let px = read(&gpu, &out);
    near(
        "clamped to most",
        at(&px, 64, 32, 32),
        bytes([13. / 255. * 1.6; 3]),
        2.,
    );
}

fn with_transition(
    gpu: &GraphicsDevice,
    spec: TransitionSpec2D,
    cover: f32,
    arriving: bool,
    world: &Canvas,
    size: u32,
) -> Vec<u8> {
    let mut p = pipeline(gpu);
    p.transitions_mut().set_manual(spec, cover, arriving);
    frame(gpu, &mut p, size, size, world)
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn fade_transition_mixes_toward_its_colour_by_the_cover() {
    let gpu = gpu();
    let base = [0.2f32, 0.4, 0.6];
    let world = flat(16., 16., Color::rgba(base[0], base[1], base[2], 1.));
    let red = Color::rgba(1., 0., 0., 1.);
    for cover in [0.0f32, 0.4, 1.0] {
        let px = with_transition(
            &gpu,
            TransitionSpec2D::fade(red, 0.2, 0.3),
            cover,
            false,
            &world,
            16,
        );
        let want = [
            base[0] + (1. - base[0]) * cover,
            base[1] * (1. - cover),
            base[2] * (1. - cover),
        ];
        near(
            &format!("cover {cover}"),
            at(&px, 16, 8, 8),
            bytes(want),
            2.,
        );
    }
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn crossfade_transition_mixes_the_outgoing_picture_in_by_the_cover() {
    let gpu = gpu();
    let mut p = pipeline(&gpu);
    let spec = TransitionSpec2D::crossfade(0.3);
    // Covering to full cover grabs the picture that goes away
    p.transitions_mut().set_manual(spec, 1.0, false);
    let first = frame(&gpu, &mut p, 16, 16, &flat(16., 16., Color::RED));
    near(
        "covered frame is the old scene",
        at(&first, 16, 8, 8),
        [255., 0., 0., 255.],
        1.,
    );
    // Arriving at a quarter cover: three quarters new, a quarter old
    p.transitions_mut().set_manual(spec, 0.25, true);
    let second = frame(
        &gpu,
        &mut p,
        16,
        16,
        &flat(16., 16., Color::rgba(0., 0., 1., 1.)),
    );
    assert_drawn("crossfade", &second, [0, 0, 0, 255], 200);
    near(
        "quarter of the old scene",
        at(&second, 16, 8, 8),
        [63.75, 0., 191.25, 255.],
        2.,
    );
    p.transitions_mut().set_manual(spec, 0.75, true);
    let third = frame(
        &gpu,
        &mut p,
        16,
        16,
        &flat(16., 16., Color::rgba(0., 0., 1., 1.)),
    );
    near(
        "three quarters of the old scene",
        at(&third, 16, 8, 8),
        [191.25, 0., 63.75, 255.],
        2.,
    );
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn blur_transition_smears_light_without_losing_it() {
    let gpu = gpu();
    let size = 64usize;
    let mut world = flat(64., 64., Color::BLACK);
    world.fill_rect(Rect::new(24., 24., 16., 16.), Color::WHITE);
    let sharp = with_transition(
        &gpu,
        TransitionSpec2D::blur(8.0, 0.25, 0.35),
        0.0,
        false,
        &world,
        64,
    );
    let blurred = with_transition(
        &gpu,
        TransitionSpec2D::blur(8.0, 0.25, 0.35),
        1.0,
        false,
        &world,
        64,
    );
    assert_drawn("blur", &blurred, [0, 0, 0, 255], 200);
    let r = |p: &[u8], x, y| at(p, size, x, y)[0] as f32;
    assert!(r(&blurred, 22, 32) > 8.0, "light leaks past the edge");
    assert!(r(&blurred, 32, 32) < 250.0, "the middle is softer");
    assert!(r(&blurred, 2, 2) < 2.0, "the far corner stays dark");
    assert_eq!(r(&sharp, 22, 32), 0.0, "no cover is the sharp picture");
    let sum = |p: &[u8]| p.chunks_exact(4).map(|c| c[0] as f32).sum::<f32>();
    let (a, b) = (sum(&sharp), sum(&blurred));
    assert!((a - b).abs() / a < 0.03, "light is kept, {a} against {b}");
    // Less cover is a smaller radius, so less leaks
    let lighter = with_transition(
        &gpu,
        TransitionSpec2D::blur(8.0, 0.25, 0.35),
        0.4,
        true,
        &world,
        64,
    );
    assert!(
        r(&lighter, 20, 32) < r(&blurred, 20, 32),
        "a smaller radius leaks less"
    );
    assert!(r(&lighter, 22, 32) > 0.0, "but it still smears");
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn rot_transition_eats_the_picture_in_a_front_that_only_grows() {
    let gpu = gpu();
    let size = 64usize;
    let base = [51u8, 102, 153, 255];
    let world = flat(64., 64., rgba8(51, 102, 153, 255));
    let rot = Color::rgba(0.5, 0.1, 0.1, 1.0);
    let edge = Color::rgba(1.0, 1.0, 0.0, 1.0);
    let spec = TransitionSpec2D::rot(rot, edge, 3.0);
    let changed = |px: &[u8]| {
        px.chunks_exact(4)
            .filter(|p| p.iter().zip(base).any(|(a, b)| a.abs_diff(b) > 2))
            .count()
    };
    let total = size * size;
    let counts: Vec<usize> = [0.0f32, 0.25, 0.5, 0.75, 1.0]
        .iter()
        .map(|&cover| changed(&with_transition(&gpu, spec, cover, false, &world, 64)))
        .collect();
    eprintln!("rot: changed pixels by cover 0 .25 .5 .75 1 = {counts:?} of {total}");
    assert_eq!(counts[0], 0, "no cover leaves the picture alone");
    assert!(
        counts.windows(2).all(|w| w[0] <= w[1]),
        "the front never recedes: {counts:?}"
    );
    assert!(
        counts[2] > 0 && counts[2] < total,
        "half cover is a patchwork: {counts:?}"
    );
    assert!(counts[1] < counts[3], "{counts:?}");
    assert_eq!(counts[4], total, "full cover eats everything");
    // Full cover is the rot colour (packed to bytes), edge to edge
    let full = with_transition(&gpu, spec, 1.0, false, &world, 64);
    for (x, y) in [(0, 0), (31, 31), (63, 63), (5, 58)] {
        near(
            "rot colour",
            at(&full, size, x, y),
            [128., 26., 26., 255.],
            1.,
        );
    }
    // The same cover and seed give the same picture; another seed gives another
    let again = with_transition(&gpu, spec, 0.5, false, &world, 64);
    assert_eq!(again, with_transition(&gpu, spec, 0.5, false, &world, 64));
    let other = with_transition(
        &gpu,
        TransitionSpec2D::rot(rot, edge, 11.0),
        0.5,
        false,
        &world,
        64,
    );
    assert_ne!(again, other, "the seed changes the blotches");
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn pipeline_fxaa_softens_a_hard_edge_the_way_the_scaler_does() {
    let gpu = gpu();
    let n = 16usize;
    let mut world = flat(16., 16., Color::BLACK);
    world.fill_rect(Rect::new(8., 0., 8., 16.), Color::WHITE);
    let shift = 0.5 * smoothstep(0.0, 1.0, 1.0 / 3.0).powi(2);
    for (label, fxaa, mode) in [
        (
            "scaler mode",
            false,
            Some(horizon::graphics::effects::FrameScalerMode::Fxaa),
        ),
        ("fxaa flag", true, None),
    ] {
        let mut p = pipeline(&gpu);
        p.config_mut().fxaa = fxaa;
        p.config_mut().scaler_mode = mode;
        let px = frame(&gpu, &mut p, 16, 16, &world);
        assert_drawn(label, &px, [0, 0, 0, 255], 60);
        for y in [0, 7, 15] {
            near(
                &format!("{label}: black side"),
                at(&px, n, 7, y),
                [255. * shift, 255. * shift, 255. * shift, 255.],
                3.,
            );
            near(
                &format!("{label}: white side"),
                at(&px, n, 8, y),
                [
                    255. * (1. - shift),
                    255. * (1. - shift),
                    255. * (1. - shift),
                    255.,
                ],
                3.,
            );
            near(
                &format!("{label}: far black"),
                at(&px, n, 2, y),
                [0., 0., 0., 255.],
                0.,
            );
            near(
                &format!("{label}: far white"),
                at(&px, n, 13, y),
                [255., 255., 255., 255.],
                0.,
            );
        }
    }
}
