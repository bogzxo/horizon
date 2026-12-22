//! The GPU particle renderer (`PARTICLE_RENDER_WGSL`): instanced circles read straight from the
//! simulator's instance buffer, in every blend mode, and through the pipeline's registered sources.

use super::support::*;
use horizon::glam::{Affine2, Vec2};
use horizon::graphics::{BlendMode, Color, GraphicsDevice, RenderTarget};
use horizon::particles::{
    GpuParticleSimulator, ParticleBatchItem, ParticleRenderer2D, ParticleState, ParticleStyle,
};
use horizon::pipeline2d::{FrameInput2D, Pipeline2D, RenderPipeline};
use horizon::presentation::GpuParticles2D;
use std::sync::Arc;

/// Four particles on a 32 x 32 target, half-size 3 (a quad 6 across, a circle of radius 2.4 filled
/// and an anti-aliased rim out to 3): fresh red at (8, 8), half-way to death at (24, 8), dead at
/// (8, 24), fresh with a velocity the renderer must not move without a time offset at (24, 24).
fn simulator(gpu: &GraphicsDevice) -> Arc<GpuParticleSimulator> {
    let sim = GpuParticleSimulator::new(gpu.clone(), 8).unwrap();
    let state = |x, y, life, vx| ParticleState {
        position: Vec2::new(x, y),
        velocity: Vec2::new(vx, 0.0),
        life,
        rate: 1.0,
    };
    sim.upload_states(&[
        state(8., 8., 1.0, 0.0),
        state(24., 8., 0.5, 0.0),
        state(8., 24., 0.0, 0.0),
        state(24., 24., 1.0, 100.0),
    ])
    .unwrap();
    // No time passes: the instances are exactly the uploaded states
    sim.simulate(4, 0.0, 2.0, Vec2::ZERO).unwrap();
    Arc::new(sim)
}

fn style() -> ParticleStyle {
    ParticleStyle::default()
        .with_colors(Color::RED, Color::BLUE)
        .with_size(3.0)
}

fn render(
    gpu: &GraphicsDevice,
    sim: &GpuParticleSimulator,
    blend: BlendMode,
    clear: Color,
    transform: Affine2,
) -> Vec<u8> {
    let target = gpu.target(32, 32).unwrap();
    let mut renderer = ParticleRenderer2D::new(gpu, RenderTarget::FORMAT);
    let style = style();
    let item = ParticleBatchItem {
        simulator: sim,
        count: 4,
        style: &style,
        transform,
        blend,
        clip: None,
    };
    let drawn = renderer
        .render_batch(gpu, target.view(), target.size(), 1.0, &[item], Some(clear))
        .unwrap();
    assert_eq!(drawn, 1, "the batch drew one source");
    read(gpu, &target)
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn particles_draw_circles_at_their_instances_with_life_blended_colour() {
    let gpu = gpu();
    let sim = simulator(&gpu);
    let px = render(
        &gpu,
        &sim,
        BlendMode::Alpha,
        Color::TRANSPARENT,
        Affine2::IDENTITY,
    );
    assert_drawn("particles", &px, [0, 0, 0, 0], 40);

    // Fresh: the start colour, opaque. The pixel centres next to (8, 8) are inside the radius.
    for (x, y) in [(7, 7), (8, 7), (7, 8), (8, 8)] {
        near(
            "fresh particle",
            at(&px, 32, x, y),
            [255., 0., 0., 255.],
            1.,
        );
    }
    // Half-way: the colour is the mean of start and end, the alpha is the life (alpha blend into
    // nothing keeps the straight colour, scaled by the alpha it is drawn with).
    for (x, y) in [(23, 7), (24, 8)] {
        near(
            "half-dead particle",
            at(&px, 32, x, y),
            [64., 0., 64., 128.],
            3.,
        );
    }
    // The quad's corner is outside the circle, so the corner pixel stays clear; so does the dead one
    near("quad corner stays clear", at(&px, 32, 5, 5), [0.; 4], 0.);
    near(
        "dead particle is not drawn",
        at(&px, 32, 8, 24),
        [0.; 4],
        0.,
    );
    near("empty space", at(&px, 32, 16, 16), [0.; 4], 0.);
    // The fourth is drawn where it was, a velocity does not move it at time offset 0
    near(
        "moving particle stays",
        at(&px, 32, 24, 24),
        [255., 0., 0., 255.],
        1.,
    );
    near(
        "nothing at its destination",
        at(&px, 32, 30, 24),
        [0.; 4],
        0.,
    );

    // The circle: filled inside 0.8 of the half-extent, a smooth rim, nothing past 1.0
    let alpha_at = |dx: f32| {
        // along the row through the centre of (8,8): pixel x covers [x, x + 1)
        let x = (8.0 + dx - 0.5).floor() as usize;
        at(&px, 32, x, 7)[3]
    };
    assert_eq!(alpha_at(2.0), 255, "inside the radius");
    assert!(
        alpha_at(2.7) > 0 && alpha_at(2.7) < 255,
        "rim is smooth: {}",
        alpha_at(2.7)
    );
    assert_eq!(alpha_at(3.6), 0, "outside the quad");
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn particle_blend_modes_follow_their_blend_equations() {
    let gpu = gpu();
    let sim = simulator(&gpu);
    let blue = Color::rgba(0., 0., 1., 1.);
    let alpha = render(&gpu, &sim, BlendMode::Alpha, blue, Affine2::IDENTITY);
    let premult = render(
        &gpu,
        &sim,
        BlendMode::Premultiplied,
        blue,
        Affine2::IDENTITY,
    );
    let additive = render(&gpu, &sim, BlendMode::Additive, blue, Affine2::IDENTITY);
    let multiply = render(&gpu, &sim, BlendMode::Multiply, blue, Affine2::IDENTITY);
    let replace = render(&gpu, &sim, BlendMode::Replace, blue, Affine2::IDENTITY);
    for (label, px) in [
        ("alpha", &alpha),
        ("premult", &premult),
        ("add", &additive),
        ("mul", &multiply),
        ("replace", &replace),
    ] {
        assert_drawn(label, px, [0, 0, 255, 255], 40);
        near(
            &format!("{label} untouched background"),
            at(px, 32, 16, 16),
            [0., 0., 255., 255.],
            0.,
        );
    }
    // Fresh red (alpha 1) over blue
    near(
        "alpha fresh",
        at(&alpha, 32, 8, 8),
        [255., 0., 0., 255.],
        1.,
    );
    near(
        "premult fresh",
        at(&premult, 32, 8, 8),
        [255., 0., 0., 255.],
        1.,
    );
    near(
        "replace fresh",
        at(&replace, 32, 8, 8),
        [255., 0., 0., 255.],
        1.,
    );
    // Half-dead (rgb 0.5, 0, 0.5 at alpha 0.5): straight and premultiplied blending agree
    near(
        "alpha half",
        at(&alpha, 32, 24, 8),
        [64., 0., 191., 255.],
        3.,
    );
    near(
        "premult half",
        at(&premult, 32, 24, 8),
        [64., 0., 191., 255.],
        3.,
    );
    // Additive: src.rgb * src.a + dst, clamped
    near(
        "add fresh",
        at(&additive, 32, 8, 8),
        [255., 0., 255., 255.],
        1.,
    );
    near(
        "add half",
        at(&additive, 32, 24, 8),
        [64., 0., 255., 255.],
        3.,
    );
    // Multiply premultiplies the particle's colour, as the canvas multiply shader does with straight
    // alpha: dst * (1 - a + a * rgb). Fresh red over blue kills the blue; half-dead (rgb 0.5, 0, 0.5
    // at alpha 0.5) leaves 1 - 0.5 + 0.5 * 0.5 = 0.75 of it.
    near("mul fresh", at(&multiply, 32, 8, 8), [0., 0., 0., 255.], 1.);
    near(
        "mul half",
        at(&multiply, 32, 24, 8),
        [0., 0., 191.25, 255.],
        3.,
    );
    // Replace writes the particle's own alpha straight into the target (no blending)
    near(
        "replace half",
        at(&replace, 32, 24, 8),
        [128., 0., 128., 128.],
        3.,
    );
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn particle_transform_scales_and_moves_the_instances() {
    let gpu = gpu();
    let sim = simulator(&gpu);
    // x' = 0.5 x + 4, y' = 0.5 y: the first particle lands at (8, 4)
    let transform =
        Affine2::from_scale_angle_translation(Vec2::splat(0.5), 0.0, Vec2::new(4.0, 0.0));
    let px = render(&gpu, &sim, BlendMode::Alpha, Color::TRANSPARENT, transform);
    // Half-size 3 scaled by 0.5 is a 1.5 radius: the filled core (radius 1.2) holds the four pixel
    // centres around the particle's own point, 0.71 away, and the rim pixels sit at 1.58, outside.
    // Three live particles of four core pixels each: exactly 12 differ from the clear colour.
    assert_eq!(
        count_differing(&px, [0, 0, 0, 0], 0),
        12,
        "core pixels drawn"
    );
    near(
        "moved particle",
        at(&px, 32, 7, 3),
        [255., 0., 0., 255.],
        1.,
    );
    near("old place is empty", at(&px, 32, 7, 7), [0.; 4], 0.);
    // The half-dead one lands at (16, 4), the fast fresh one at (16, 12), the dead one's (8, 12) stays empty
    near(
        "half-dead moved",
        at(&px, 32, 15, 3),
        [64., 0., 64., 128.],
        3.,
    );
    near(
        "fresh second moved",
        at(&px, 32, 15, 11),
        [255., 0., 0., 255.],
        1.,
    );
    near("dead stays dead", at(&px, 32, 7, 11), [0.; 4], 0.);
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn pipeline_draws_registered_gpu_particle_sources_over_the_world() {
    let gpu = gpu();
    let sim = simulator(&gpu);
    let mut pipeline = Pipeline2D::new(&gpu, RenderTarget::FORMAT);
    pipeline.config_mut().pipeline = RenderPipeline::Fancy;
    pipeline.config_mut().scaler_mode = None;
    let id = pipeline.register_particle_source(GpuParticles2D::new(sim, 4, style()));
    assert_eq!(pipeline.particle_source_count(), 1);

    let mut world = horizon::graphics::Canvas::new();
    world.fill_rect(
        horizon::graphics::Rect::new(0., 0., 32., 32.),
        Color::rgba(0., 0., 1., 1.),
    );
    let target = gpu.target(32, 32).unwrap();
    pipeline
        .render_target(
            &target,
            1.0,
            FrameInput2D::new(&world).with_clear(Some(Color::BLACK)),
        )
        .unwrap();
    let px = read(&gpu, &target);
    assert_drawn("pipeline particles", &px, [0, 0, 255, 255], 40);
    near(
        "fresh particle over the world",
        at(&px, 32, 8, 8),
        [255., 0., 0., 255.],
        1.,
    );
    near(
        "half-dead over the world",
        at(&px, 32, 24, 8),
        [64., 0., 191., 255.],
        3.,
    );
    near(
        "world elsewhere",
        at(&px, 32, 16, 16),
        [0., 0., 255., 255.],
        1.,
    );

    assert!(pipeline.unregister_particle_source(id));
    pipeline
        .render_target(
            &target,
            1.0,
            FrameInput2D::new(&world).with_clear(Some(Color::BLACK)),
        )
        .unwrap();
    let after = read(&gpu, &target);
    near(
        "particle gone after unregister",
        at(&after, 32, 8, 8),
        [0., 0., 255., 255.],
        1.,
    );
}
