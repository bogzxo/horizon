//! Regression sources for the pixel-art light cells, against the C# `LightCells.cs`,
//! `light_cells.slang`, `DeferredRenderer2D.ShouldBuildLightCells` and the
//! `ambientOcclusionPair` of `direct.slang`.
//!
//! The first half is arithmetic on the public planning and CPU reference code, no adapter. The
//! `#[ignore]` half lights real pictures on a real adapter and reads the pixels back, run with
//! `cargo test -p horizon-lighting --test light_cells_reference -- --ignored --nocapture`.
//! The mapping of each case to its C# counterpart is in `docs/coverage/lighting.md`.
#![cfg(not(target_arch = "wasm32"))]

use glam::{Vec2, Vec3};
use horizon_core::Rect;
use horizon_graphics::{Canvas, Color, GraphicsDevice, RenderTarget, Renderer2D};
use horizon_lighting::{
    AmbientOcclusion2D, Light2D, LightCellGrid, LightCellsOptions, LightCellsStatus, Lighting2D,
    Occluder2D, OcclusionField2D, RendererLight2D, should_build_light_cells,
};

// ---------------------------------------------------------------------------------------------
// Arithmetic, no adapter
// ---------------------------------------------------------------------------------------------

#[test]
fn cells_are_built_for_pixel_art_lights_or_ao() {
    // Pass6GraphicsAndLightingTests.Deferred_renderer_builds_light_cells_for_pixel_art_lights_or_ao
    for (pixel, off, lights, ao, expected) in [
        (1.0, false, 3, false, true),
        (1.0, false, 0, true, true),
        (1.0, false, 0, false, false),
        (0.0, false, 3, true, false),
        (1.0, true, 3, true, false),
    ] {
        assert_eq!(
            should_build_light_cells(pixel, off, lights, ao),
            expected,
            "{pixel} {off} {lights} {ao}"
        );
    }
    assert!(!should_build_light_cells(-1.0, false, 3, true));
}

#[test]
fn ao_parameters_clamp_like_light_cells_cs() {
    // Pass6GraphicsAndLightingTests.Light_cells_ao_params_clamp_and_gate_on_enabled_and_strength
    let base = AmbientOcclusion2D::default();
    assert!(!base.clamped().enabled);
    let zero = AmbientOcclusion2D {
        enabled: true,
        strength: 0.0,
        ..base
    };
    assert!(!zero.clamped().enabled);
    let clamped = AmbientOcclusion2D {
        enabled: true,
        radius: 0.1,
        strength: 2.5,
        samples: 64,
        ..base
    }
    .clamped();
    assert_eq!(
        (
            clamped.enabled,
            clamped.samples,
            clamped.radius,
            clamped.strength
        ),
        (true, 32, 1.0, 1.0)
    );
    let low = AmbientOcclusion2D {
        enabled: true,
        radius: 24.0,
        strength: 0.5,
        samples: 0,
        ..base
    }
    .clamped();
    assert_eq!((low.samples, low.radius, low.strength), (1, 24.0, 0.5));
}

#[test]
fn grid_follows_light_cells_build() {
    let view = Rect::new(10.5, -3.2, 64.0, 36.0);
    let grid = LightCellGrid::for_view(view, 4.0).unwrap();
    assert_eq!((grid.origin, grid.count), (Vec2::new(4.0, -8.0), [19, 12]));
    // The cell a point of the view is in is always inside the grid, whatever the camera does.
    for step in 0..50 {
        let x = -20.0 + step as f32 * 1.73;
        let y = 12.0 - step as f32 * 0.91;
        let view = Rect::new(x, y, 64.0, 36.0);
        let grid = LightCellGrid::for_view(view, 4.0).unwrap();
        for corner in [
            Vec2::new(x, y),
            Vec2::new(x + 64.0, y),
            Vec2::new(x, y + 36.0),
            Vec2::new(x + 64.0, y + 36.0),
        ] {
            let [cx, cy] = grid.cell_of(corner);
            assert!(cx >= 0 && cy >= 0 && cx < grid.count[0] as i32 && cy < grid.count[1] as i32);
        }
    }
}

fn wall(x: f32, y: f32, w: f32, h: f32) -> Occluder2D {
    Occluder2D::new(Rect::new(x, y, w, h))
}

fn ao_scene(occluders: Vec<Occluder2D>) -> Lighting2D {
    Lighting2D {
        occluders,
        ambient_occlusion: AmbientOcclusion2D {
            enabled: true,
            radius: 16.0,
            strength: 0.85,
            samples: 8,
            direct_strength: 0.4,
        },
        lighting_pixel_size: 1.0,
        ..Lighting2D::default()
    }
}

#[test]
fn reference_ao_is_open_where_nothing_is_near_and_off_when_disabled() {
    let scene = ao_scene(vec![wall(10.0, -100.0, 100.0, 200.0)]);
    // Far from the wall, the margin is two texels and the radius sixteen.
    assert_eq!(
        scene.ambient_occlusion_pair_reference(Vec2::new(-100.0, 0.0), 1.0),
        (1.0, 1.0)
    );
    // No occluders, no ambient occlusion.
    let empty = ao_scene(Vec::new());
    assert_eq!(
        empty.ambient_occlusion_pair_reference(Vec2::ZERO, 1.0),
        (1.0, 1.0)
    );
    // Disabled or no strength is open everywhere.
    let mut off = scene.clone();
    off.ambient_occlusion.enabled = false;
    assert_eq!(
        off.ambient_occlusion_pair_reference(Vec2::new(8.0, 0.0), 1.0),
        (1.0, 1.0)
    );
    let mut none = scene.clone();
    none.ambient_occlusion.strength = 0.0;
    assert_eq!(
        none.ambient_occlusion_pair_reference(Vec2::new(8.0, 0.0), 1.0),
        (1.0, 1.0)
    );
}

#[test]
fn reference_ao_darkens_towards_a_wall_and_walls_are_the_same_with_and_without_sprites() {
    let scene = ao_scene(vec![wall(10.0, -100.0, 100.0, 200.0)]);
    let near = scene.ambient_occlusion_pair_reference(Vec2::new(8.0, 0.0), 1.0);
    let nearer = scene.ambient_occlusion_pair_reference(Vec2::new(9.0, 0.0), 1.0);
    let farther = scene.ambient_occlusion_pair_reference(Vec2::new(0.0, 0.0), 1.0);
    // No sprites in the scene, so it is the same number whichever the receiver is.
    for (with, without) in [near, nearer, farther] {
        assert_eq!(with, without);
        assert!(with <= 1.0 && with >= 1.0 - 0.85);
    }
    assert!(near.0 < 1.0);
    assert!(nearer.0 < near.0);
    assert!(farther.0 > near.0);
}

#[test]
fn reference_ao_tells_sprites_from_walls() {
    // A translucent occluder is a sprite: it hems in the floor round it, but the AO a pixel of
    // the sprite itself takes does not count it.
    let scene = ao_scene(vec![Occluder2D::sprite(
        Rect::new(0.0, 0.0, 8.0, 8.0),
        0.6,
        0.0,
    )]);
    let beside = Vec2::new(10.0, 4.0);
    let (with, without) = scene.ambient_occlusion_pair_reference(beside, 1.0);
    assert_eq!(without, 1.0, "walls are not near and there are none");
    assert!(with < 1.0, "the sprite hems in what is beside it");
    assert!(scene.receiver_is_sprite(Vec2::new(4.0, 4.0)));
    assert!(!scene.receiver_is_sprite(beside));
    // A solid occluder is a wall and counts for both.
    let solid = ao_scene(vec![wall(0.0, 0.0, 8.0, 8.0)]);
    let (with, without) = solid.ambient_occlusion_pair_reference(beside, 1.0);
    assert_eq!(with, without);
    assert!(with < 1.0);
}

#[test]
fn reference_ao_treats_a_wall_face_as_open_and_a_corner_as_not() {
    // The point is inside the floor just under its top face. A flat face is wide open, the half of
    // the directions it looks towards meet nothing (the rays start just outside of it).
    let floor = wall(-100.0, -100.0, 200.0, 100.0);
    let flat = ao_scene(vec![floor]);
    let (with, without) = flat.ambient_occlusion_pair_reference(Vec2::new(0.0, -0.25), 1.0);
    assert!(
        (with - 1.0).abs() < 1e-4 && (without - 1.0).abs() < 1e-4,
        "{with} {without}"
    );
    // The corner where the floor meets a wall is not.
    // The wall stands two units from the point. The march of `ambientOcclusionPair` is four steps
    // of at least half a texel and a ray along the floor has the floor itself at half a texel, so
    // a wall five units away (as this once had it) is out of reach of every ray, as in C#.
    let corner = ao_scene(vec![floor, wall(7.0, 0.0, 100.0, 100.0)]);
    let (cornered, _) = corner.ambient_occlusion_pair_reference(Vec2::new(5.0, -0.25), 1.0);
    assert!(cornered < 0.999, "{cornered}");
    // Far from the corner it is flat again.
    let (far, _) = corner.ambient_occlusion_pair_reference(Vec2::new(-60.0, -0.25), 1.0);
    assert!((far - 1.0).abs() < 1e-4);
    // Deep inside a wall (further than the radius) is left alone.
    let (deep, _) = flat.ambient_occlusion_pair_reference(Vec2::new(0.0, -40.0), 1.0);
    assert_eq!(deep, 1.0);
}

#[test]
fn reference_ao_takes_more_samples_to_smooth_not_to_darken() {
    let mut scene = ao_scene(vec![wall(10.0, -100.0, 100.0, 200.0)]);
    let ao_at = |scene: &mut Lighting2D, samples: u32| {
        scene.ambient_occlusion.samples = samples;
        scene
            .ambient_occlusion_pair_reference(Vec2::new(7.0, 0.0), 1.0)
            .0
    };
    // Per sample count, the number the C# `ambientOcclusionPair` march gives for this geometry
    // (wall at x = 10, point 3 away at (7, 0), radius 16, strength 0.85, texel 1): worked out
    // from the C# source independently of the Rust reference, not a range around it. Four rays
    // are a coarse quadrature of the circle and miss most of the wall (0.69244803); eight, the
    // C# default, is smooth (0.83448986); sixteen and thirty-two stay within a few percent of
    // it (0.83128743, 0.79730608) instead of darkening towards 0.15. Each sample count is
    // asserted against its own fixed target to 2e-4, which is tighter than any change of the
    // step, radius or sampling could hide behind.
    let targets = [
        (4u32, 0.69244803f32),
        (8, 0.83448986),
        (16, 0.83128743),
        (32, 0.79730608),
    ];
    let mut got = [0.0f32; 4];
    for (slot, &(samples, want)) in got.iter_mut().zip(&targets) {
        let ao = ao_at(&mut scene, samples);
        assert!(
            (ao - want).abs() < 2e-4,
            "{samples} samples: {ao} against the C# {want}"
        );
        *slot = ao;
    }
    // The relations between the C# targets, spelled out so the sampling story is asserted too:
    // the coarse four is much darker than the smooth eight, sixteen is within 0.01 of eight and
    // thirty-two within 0.05, and every value is a valid occlusion factor the strength bounds.
    assert!(got[0] + 0.1 < got[1], "4 {} against 8 {}", got[0], got[1]);
    assert!(
        (got[1] - got[2]).abs() < 0.01,
        "8 {} against 16 {}",
        got[1],
        got[2]
    );
    assert!(
        got[3] <= got[2] + 1e-3,
        "32 {} against 16 {}",
        got[3],
        got[2]
    );
    assert!(got[3] >= 1.0 - 0.85 && got[1] <= 1.0, "{got:?}");
}

/// The C# numbers for this geometry, one per sample count: the pair function of
/// `AmbientOcclusion2D` (at most 4 march steps of at least half a texel, a wall face ends the
/// march) at a point 3 from a wall, radius 16, strength 0.85. They were taken from the C# arithmetic
/// of the same march and are 0.692448, 0.8344898, 0.83128744 and 0.7973061 for 4, 8, 16 and 32
/// samples. The error allowed is 2e-4: they are f32 results of a deterministic march with square
/// roots and an exponential-free blend, and the quoted values have 6 or 7 digits, so the two can
/// differ in the last digits and nothing more. A change of the step, the radius or the sampling
/// moves them by 1e-2 or more.
#[test]
fn reference_ao_matches_the_c_sharp_values_for_4_8_16_and_32_samples() {
    let mut scene = ao_scene(vec![wall(10.0, -100.0, 100.0, 200.0)]);
    for (samples, c_sharp) in [
        (4, 0.692448f32),
        (8, 0.8344898),
        (16, 0.83128744),
        (32, 0.7973061),
    ] {
        scene.ambient_occlusion.samples = samples;
        let ao = scene
            .ambient_occlusion_pair_reference(Vec2::new(7.0, 0.0), 1.0)
            .0;
        assert!(
            (ao - c_sharp).abs() < 2e-4,
            "{samples} samples: {ao} against the C# {c_sharp}"
        );
    }
}

#[test]
fn field_split_keeps_walls_and_sprites_apart_and_the_shadow_field_as_it_was() {
    let viewport = Rect::new(0.0, 0.0, 64.0, 64.0);
    let occluders = [
        wall(40.0, 0.0, 24.0, 64.0),
        Occluder2D::sprite(Rect::new(8.0, 24.0, 16.0, 16.0), 0.6, 0.0),
    ];
    let mut plain = OcclusionField2D::new(8.0);
    plain.rebuild_with_mask(viewport, &occluders, None, 512);
    assert!(plain.wall_sdf.is_empty() && plain.sprite_sdf.is_empty());
    let mut split = OcclusionField2D::new(8.0);
    split.rebuild_with_split(viewport, &occluders, None, 512);
    assert_eq!(split.sdf, plain.sdf, "the field shadows march is the same");
    assert_eq!(split.data, plain.data);
    assert_eq!(split.wall_sdf.len(), split.sdf.len());
    assert_eq!(split.sprite_sdf.len(), split.sdf.len());
    // The nearer of the two is the field shadows march (it is clamped to the same range).
    for i in 0..split.sdf.len() {
        let nearer = split.wall_sdf[i].min(split.sprite_sdf[i]);
        assert!(
            (nearer - split.sdf[i]).abs() < 1e-3,
            "{i}: {nearer} against {}",
            split.sdf[i]
        );
    }
    // Over the wall only the wall field is blocked, over the sprite only the sprite field.
    let cell = |x: f32, y: f32| {
        let cx = (x / 8.0) as usize;
        let cy = (y / 8.0) as usize;
        cy * split.width as usize + cx
    };
    let in_wall = cell(52.0, 28.0);
    let in_sprite = cell(16.0, 32.0);
    assert!(split.wall_sdf[in_wall] < 0.0 && split.sprite_sdf[in_wall] > 0.0);
    assert!(split.sprite_sdf[in_sprite] < 0.0 && split.wall_sdf[in_sprite] > 0.0);
}

#[test]
fn an_occluder_covers_the_cells_it_overlaps_and_not_the_one_after_its_edge() {
    // A cell is [i, i + 1) at a cell size of 1. A sprite from 8 to 24 across and from 24 to 40
    // up covers cells 8 to 23 and rows 24 to 39. It used to cover one more on the high side, a
    // strip of sprite the ambient occlusion then had beside every sprite the GPU lit (the
    // receiver test saw the floor 2.5 away as 1.5 away).
    let viewport = Rect::new(0.0, 0.0, 64.0, 64.0);
    let sprite = Occluder2D::sprite(Rect::new(8.0, 24.0, 16.0, 16.0), 0.6, 0.0);
    let mut field = OcclusionField2D::new(1.0);
    field.rebuild_with_split(viewport, &[sprite], None, 512);
    assert_eq!((field.width, field.height), (64, 64));
    let covered = |x: usize, y: usize| field.data[y * 64 + x] < 128;
    for (x, y, want) in [
        (7, 30, false),
        (8, 30, true),
        (23, 30, true),
        (24, 30, false),
        (16, 23, false),
        (16, 24, true),
        (16, 39, true),
        (16, 40, false),
    ] {
        assert_eq!(covered(x, y), want, "cell {x},{y}");
        assert_eq!(field.sprite_flags[y * 64 + x] != 0, want, "flag {x},{y}");
    }
    // And one that ends part way into a cell takes that cell: 8 to 24.5 covers cells 8 to 24.
    let wider = Occluder2D::sprite(Rect::new(8.0, 24.0, 16.5, 16.0), 0.6, 0.0);
    field.rebuild_with_split(viewport, &[wider], None, 512);
    assert!(field.data[30 * 64 + 24] < 128 && field.data[30 * 64 + 25] >= 128);
}

#[test]
fn field_split_follows_a_mask_with_the_chamfer_field() {
    use horizon_lighting::OcclusionMask2D;
    let viewport = Rect::new(0.0, 0.0, 32.0, 32.0);
    let mask = OcclusionMask2D::from_grid(viewport, 4, 4, |x, y| x == 3 && y == 1);
    let mut field = OcclusionField2D::new(8.0);
    field.rebuild_with_split(viewport, &[], Some(&mask), 512);
    // A mask is all walls.
    let blocked = field.width as usize + 3;
    assert!(field.wall_sdf[blocked] < 0.0);
    assert!(
        field
            .sprite_sdf
            .iter()
            .all(|d| *d >= field.sdf_range - 1e-3)
    );
}

// ---------------------------------------------------------------------------------------------
// Real lighting on a real adapter
// ---------------------------------------------------------------------------------------------

fn solid_scene(gpu: &GraphicsDevice, width: u32, height: u32, color: Color) -> RenderTarget {
    let mut renderer = Renderer2D::offscreen(gpu);
    let target = gpu.target(width, height).unwrap();
    renderer
        .render(&target, &Canvas::new(), Some(color))
        .unwrap();
    target
}

async fn lit(
    gpu: &GraphicsDevice,
    renderer: &RendererLight2D,
    scene: &RenderTarget,
    lighting: &Lighting2D,
    viewport: Rect,
) -> Vec<u8> {
    let [w, h] = scene.size();
    let output = gpu.target(w, h).unwrap();
    renderer.render_targets(gpu, scene, &output, lighting, viewport);
    output.read_rgba(gpu).await.unwrap()
}

fn px(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let o = ((y * width + x) * 4) as usize;
    [pixels[o], pixels[o + 1], pixels[o + 2], pixels[o + 3]]
}

fn close(a: &[u8], b: &[u8], tolerance: u8) -> Option<usize> {
    a.iter()
        .zip(b)
        .position(|(x, y)| x.abs_diff(*y) > tolerance)
}

/// What the lit pass does to a grey as bright as `lit`, see `tone_rgb`.
fn tone(lit: f32) -> u8 {
    tone_rgb(glam::Vec3::splat(lit))[0]
}

/// What the lit pass makes of the colour `lit` (scene times light plus glow), worked out here from
/// the C# `rollOff` in `deferred.slang` with a peak of 1 and not by the crate's own `roll_off`, so
/// the GPU is checked against an independent copy of the formula: nothing changes up to a knee of
/// 0.8, above it the brightest channel follows `0.8 + 0.2 (1 - exp(-(b - 0.8) / 0.2))` and the
/// other channels keep their ratio to it. The three channels have to be worked out together.
fn tone_rgb(lit: glam::Vec3) -> [u8; 3] {
    let c = [lit.x as f64, lit.y as f64, lit.z as f64];
    let brightest = c.iter().cloned().fold(f64::MIN, f64::max);
    let scale = if brightest <= 0.8 {
        1.0
    } else {
        (0.8 + 0.2 * (1.0 - (-(brightest - 0.8) / 0.2).exp())) / brightest
    };
    c.map(|v| ((v * scale).clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn lamp_scene(pixel_size: f32) -> Lighting2D {
    let mut scene = Lighting2D::new(Vec3::splat(0.1));
    scene.lighting_pixel_size = pixel_size;
    scene.add_light(Light2D::point(
        Vec2::new(24.0, 32.0),
        Vec3::new(1.0, 0.9, 0.7),
        48.0,
        1.2,
    ));
    scene.add_occluder(Rect::new(34.0, 8.0, 4.0, 40.0));
    scene
}

fn view() -> Rect {
    Rect::new(0.0, 0.0, 64.0, 64.0)
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn pixel_size_zero_is_the_per_fragment_path_the_cpu_reference_describes() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let renderer = RendererLight2D::new_for_target(&gpu.device);
        let scene = solid_scene(&gpu, 64, 64, Color::WHITE);
        // A lamp with no shadows to compare with the CPU evaluation of the same scene.
        let mut lighting = Lighting2D::new(Vec3::splat(0.2));
        lighting.add_light(
            Light2D::point(Vec2::new(32.0, 32.0), Vec3::new(1.0, 0.8, 0.6), 40.0, 1.0)
                .with_height(0.0),
        );
        let pixels = lit(&gpu, &renderer, &scene, &lighting, view()).await;
        assert_eq!(
            renderer.light_cells_status(),
            LightCellsStatus::NotRequested
        );
        for (x, y) in [(32u32, 32u32), (20, 32), (32, 50), (5, 5)] {
            // y_up: the world is the other way up from the screen
            let world = Vec2::new(x as f32 + 0.5, 64.0 - (y as f32 + 0.5));
            let want = lighting.sample_lit_and_glow(world).0;
            let got = px(&pixels, 64, x, y);
            let expected = tone_rgb(want);
            for channel in 0..3 {
                assert!(
                    got[channel].abs_diff(expected[channel]) <= 3,
                    "{x},{y} channel {channel}: {} against {}",
                    got[channel],
                    expected[channel]
                );
            }
        }
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn light_cells_light_the_same_as_the_per_fragment_quantised_path() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let renderer = RendererLight2D::new_for_target(&gpu.device);
        let scene = solid_scene(&gpu, 64, 64, Color::WHITE);
        let lighting = lamp_scene(4.0);

        let cells = lit(&gpu, &renderer, &scene, &lighting, view()).await;
        match renderer.light_cells_status() {
            LightCellsStatus::Built { count, .. } => assert_eq!(count, [19, 19]),
            other => panic!("{other:?}"),
        }
        renderer.set_light_cells(LightCellsOptions {
            enabled: false,
            ..LightCellsOptions::default()
        });
        let per_fragment = lit(&gpu, &renderer, &scene, &lighting, view()).await;
        assert_eq!(renderer.light_cells_status(), LightCellsStatus::Disabled);
        // The same lights from the same places, the cells keep them in half floats.
        assert_eq!(close(&cells, &per_fragment, 3), None);
        // And something was lit and something was shadowed by the wall.
        assert!(px(&cells, 64, 20, 32)[0] > px(&cells, 64, 3, 3)[0] + 40);
        assert!(px(&cells, 64, 44, 32)[0] < px(&cells, 64, 28, 32)[0]);
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn every_pixel_of_a_cell_is_lit_alike_and_the_grid_stays_on_the_world() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let renderer = RendererLight2D::new_for_target(&gpu.device);
        let scene = solid_scene(&gpu, 64, 64, Color::WHITE);
        let lighting = lamp_scene(4.0);
        let pixels = lit(&gpu, &renderer, &scene, &lighting, view()).await;
        for by in 0..16 {
            for bx in 0..16 {
                let first = px(&pixels, 64, bx * 4, by * 4);
                for dy in 0..4 {
                    for dx in 0..4 {
                        assert_eq!(
                            px(&pixels, 64, bx * 4 + dx, by * 4 + dy),
                            first,
                            "{bx},{by}"
                        );
                    }
                }
            }
        }
        // The camera moves a whole cell: the picture moves the same on the screen, nothing is
        // lit again anew in between (C#: the grid's origin is a whole number of cells).
        let moved = Rect::new(4.0, 0.0, 64.0, 64.0);
        let shifted = lit(&gpu, &renderer, &scene, &lighting, moved).await;
        for y in 0..64 {
            for x in 0..60 {
                assert!(
                    px(&shifted, 64, x, y)
                        .iter()
                        .zip(px(&pixels, 64, x + 4, y))
                        .all(|(a, b)| a.abs_diff(b) <= 2),
                    "{x},{y}"
                );
            }
        }
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn cells_survive_resizing_and_are_rebuilt_to_the_same_picture() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let renderer = RendererLight2D::new_for_target(&gpu.device);
        let lighting = lamp_scene(2.0);
        let small = solid_scene(&gpu, 64, 64, Color::WHITE);
        let first = lit(&gpu, &renderer, &small, &lighting, view()).await;
        let capacity_small = match renderer.light_cells_status() {
            LightCellsStatus::Built { capacity, .. } => capacity,
            other => panic!("{other:?}"),
        };
        // A bigger window: the textures grow at once.
        let big = solid_scene(&gpu, 128, 128, Color::WHITE);
        lit(
            &gpu,
            &renderer,
            &big,
            &lighting,
            Rect::new(0.0, 0.0, 128.0, 128.0),
        )
        .await;
        let capacity_big = match renderer.light_cells_status() {
            LightCellsStatus::Built { capacity, .. } => capacity,
            other => panic!("{other:?}"),
        };
        assert!(capacity_big[0] > capacity_small[0] && capacity_big[1] > capacity_small[1]);
        // Back to the small one: the textures stay as they are, only what is needed is worked
        // out, and the picture is the one it was before.
        let again = lit(&gpu, &renderer, &small, &lighting, view()).await;
        match renderer.light_cells_status() {
            LightCellsStatus::Built {
                capacity, count, ..
            } => {
                assert_eq!(capacity, capacity_big);
                assert_eq!(count, [35, 35]);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(close(&first, &again, 0), None);
        // Released, the next frame makes them again and the picture is still the same.
        renderer.release_light_cells();
        let rebuilt = lit(&gpu, &renderer, &small, &lighting, view()).await;
        assert_eq!(close(&first, &rebuilt, 0), None);
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn ao_is_what_the_c_sharp_pair_says_for_walls_sprites_and_their_receivers() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let renderer = RendererLight2D::new_for_target(&gpu.device);
        let scene = solid_scene(&gpu, 64, 64, Color::WHITE);
        let mut lighting = Lighting2D::new(Vec3::splat(0.6));
        lighting.lighting_pixel_size = 1.0;
        lighting.ambient_occlusion = AmbientOcclusion2D {
            enabled: true,
            radius: 16.0,
            strength: 1.0,
            samples: 16,
            direct_strength: 0.0,
        };
        lighting.add_occluder(Rect::new(40.0, 0.0, 24.0, 64.0));
        lighting.add_sprite_occluder(Rect::new(8.0, 24.0, 16.0, 16.0), 0.6, 0.0);
        let pixels = lit(&gpu, &renderer, &scene, &lighting, view()).await;
        // No lights, so the cells were built for the occlusion alone (C# ShouldBuildLightCells).
        assert!(matches!(
            renderer.light_cells_status(),
            LightCellsStatus::Built { .. }
        ));

        let open = px(&pixels, 64, 2, 60)[0];
        // The ambient is 0.6 and not 0.5: 0.5 x 255 is the tie 127.5, which the hardware and
        // `f32::round` break differently (WebGPU only promises 0.6 ULP of the conversion), where
        // 0.6 x 255 = 153 has no tie and can be compared exactly.
        assert_eq!(open, tone(0.6), "open floor takes all the ambient");
        assert_eq!(tone(0.6), 153);
        // The floor beside the wall and beside the sprite is hemmed in.
        assert!(px(&pixels, 64, 38, 10)[0] + 8 < open, "beside the wall");
        assert!(px(&pixels, 64, 26, 32)[0] + 8 < open, "beside the sprite");
        // A pixel of the sprite is not hemmed in by sprites, the wall is out of its reach.
        assert!(
            px(&pixels, 64, 16, 32)[0].abs_diff(open) <= 2,
            "in the sprite"
        );
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn cells_fall_back_to_the_same_look_when_the_grid_is_too_big_and_say_so() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let renderer = RendererLight2D::new_for_target(&gpu.device);
        let scene = solid_scene(&gpu, 64, 64, Color::WHITE);
        let mut lighting = lamp_scene(4.0);
        lighting.ambient_occlusion = AmbientOcclusion2D {
            enabled: true,
            ..AmbientOcclusion2D::default()
        };
        let built = lit(&gpu, &renderer, &scene, &lighting, view()).await;
        assert!(matches!(
            renderer.light_cells_status(),
            LightCellsStatus::Built { .. }
        ));
        renderer.set_light_cells(LightCellsOptions {
            max_cells: 16,
            ..LightCellsOptions::default()
        });
        let fallback = lit(&gpu, &renderer, &scene, &lighting, view()).await;
        assert_eq!(
            renderer.light_cells_status(),
            LightCellsStatus::TooLarge { across: 19, up: 19 }
        );
        // Same quantised lights and the same ambient occlusion, cell by cell or fragment by
        // fragment.
        assert_eq!(close(&built, &fallback, 3), None);
        // Nothing to light and nothing to occlude is not asked for.
        renderer.set_light_cells(LightCellsOptions::default());
        let mut dark = Lighting2D::new(Vec3::splat(0.3));
        dark.lighting_pixel_size = 4.0;
        lit(&gpu, &renderer, &scene, &dark, view()).await;
        assert_eq!(
            renderer.light_cells_status(),
            LightCellsStatus::NotRequested
        );
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn normals_of_the_surface_are_read_at_the_cell() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let renderer = RendererLight2D::new_for_target(&gpu.device);
        let scene = solid_scene(&gpu, 64, 64, Color::WHITE);
        // A surface map that tilts every normal towards +X (screen right), grey 128 is none.
        let tilted = solid_scene(&gpu, 64, 64, Color::rgba(1.0, 0.5, 0.5, 1.0));
        let mut lighting = Lighting2D::new(Vec3::splat(0.05));
        lighting.lighting_pixel_size = 2.0;
        lighting.add_light(
            Light2D::point(Vec2::new(8.0, 32.0), Vec3::ONE, 60.0, 1.0).with_height(16.0),
        );
        let [w, h] = scene.size();
        let flat_out = gpu.target(w, h).unwrap();
        let tilted_out = gpu.target(w, h).unwrap();
        renderer.render_with_surface(
            &gpu.device,
            &gpu.queue,
            scene.view(),
            flat_out.view(),
            &lighting,
            view(),
            w,
            h,
            true,
            None,
            None,
        );
        renderer.render_with_surface(
            &gpu.device,
            &gpu.queue,
            scene.view(),
            tilted_out.view(),
            &lighting,
            view(),
            w,
            h,
            true,
            Some(tilted.view()),
            None,
        );
        let flat = flat_out.read_rgba(&gpu).await.unwrap();
        let normal = tilted_out.read_rgba(&gpu).await.unwrap();
        // The light is on the left, a surface turned right faces away from it.
        assert!(px(&normal, 64, 30, 32)[0] < px(&flat, 64, 30, 32)[0]);
        assert!(matches!(
            renderer.light_cells_status(),
            LightCellsStatus::Built { .. }
        ));
    });
}

/// The curve the tests above use as their oracle, against numbers worked out by hand from C#
/// `rollOff(color, 1)`, so the helper and the crate's own `roll_off` are both held to the formula.
#[test]
fn the_roll_off_is_the_c_sharp_one_in_fixed_numbers() {
    // Up to the knee of 0.8 nothing changes: 0.5 -> 127.5 -> 128 and 0.8 -> 204.
    assert_eq!(tone(0.8), 204);
    // At 1.0: 0.8 + 0.2 (1 - e^-1) = 0.92642411 -> 236.
    assert_eq!(tone(1.0), 236);
    // At 2.0: 0.8 + 0.2 (1 - e^-6) = 0.99950425 -> 254.87 -> 255.
    assert_eq!(tone(2.0), 255);
    // At 0.9: 0.8 + 0.2 (1 - e^-0.5) = 0.87869387 -> 224.07 -> 224.
    assert_eq!(tone(0.9), 224);
    // Hue is kept: (1.0, 0.5, 0.25) -> x 0.92642411 = (236.25, 118.1, 59.06).
    assert_eq!(tone_rgb(glam::Vec3::new(1.0, 0.5, 0.25)), [236, 118, 59]);
    // The crate agrees with the hand numbers (same formula, here from `roll_off` itself).
    for (lit, want) in [
        (glam::Vec3::splat(0.8), 0.8f32),
        (glam::Vec3::splat(1.0), 0.92642411),
        (glam::Vec3::splat(0.9), 0.87869387),
    ] {
        let rolled = horizon_lighting::roll_off(lit, 1.0);
        assert!((rolled.x - want).abs() < 1e-5, "{rolled:?} against {want}");
    }
}
