//! Regression sources for the material texture of the 2D lighting: the highlights of shiny
//! pixels and the receiver of the ambient occlusion. C# references:
//!
//! * `Horizon/shaders/renderer2d/deferred.slang` `fsMain` (`shine = material.r * uSpecularIntensity`,
//!   the receiver `green <= 0.5 ? aoWithSprites : aoWithoutSprites`, `extra = highlights + glow`),
//! * `Horizon/shaders/lighting/direct.slang` `directLight` (the highlight of every light),
//! * `Horizon/shaders/lighting/light_cells.slang` (shine read at the middle of the cell),
//! * `Horizon/shaders/spritebatch/sprites.slang` `fsMain` (a sprite that blocks light writes
//!   `max(coverage, 0.4)` into the green, a flat pixel `0.4`) and `common/gbuffer.slang`
//!   (`writeFlat`, `OCCLUSION_SCALE`),
//! * `DeferredRenderer2D.cs` (`Shininess` 24, `SpecularIntensity` 1, `max(.., 1)` and `max(.., 0)`).
//!
//! The first half is arithmetic on the CPU reference, no adapter. The `#[ignore]` half lights
//! real pictures on a real adapter and reads the pixels back:
//!
//! ```text
//! cargo test -p horizon-lighting --test material_reference -- --ignored --nocapture
//! ```
//!
//! Nothing here has been executed. Tolerances (3 of 255) are estimates for half float cells.
#![cfg(not(target_arch = "wasm32"))]

use glam::{Vec2, Vec3};
use horizon_core::Rect;
use horizon_graphics::{Canvas, Color, GraphicsDevice, RenderTarget, Renderer2D};
use horizon_lighting::{
    AmbientOcclusion2D, Light2D, LightCellsOptions, LightCellsStatus, Lighting2D, MATERIAL_CLEAR,
    MATERIAL_FORMAT, OPEN_GREEN, RECEIVER_THRESHOLD, RendererLight2D, SpecularOptions,
    is_sprite_receiver, specular_highlight, sprite_green,
};

// ---------------------------------------------------------------------------------------------
// The contract, no adapter
// ---------------------------------------------------------------------------------------------

#[test]
fn the_material_is_linear_rgba8_cleared_to_not_shiny_and_open() {
    // gbuffer.slang writeFlat: material = (0, packOcclusion(1) = 0.4, emissive 0, coverage 1)
    assert_eq!(MATERIAL_CLEAR, [0.0, 0.4, 0.0, 1.0]);
    assert_eq!(OPEN_GREEN, 0.4);
    assert_eq!(RECEIVER_THRESHOLD, 0.5);
    assert_eq!(horizon_lighting::MATERIAL_CLEAR_COLOR.g, 0.4);
}

#[test]
fn the_format_constant_is_rgba8_unorm() {
    assert_eq!(format!("{:?}", MATERIAL_FORMAT), "Rgba8Unorm");
}

#[test]
fn a_caster_writes_its_coverage_but_never_less_than_open() {
    // sprites.slang: output.material.g = SHADOW_FLAG ? max(result.a, packOcclusion(1.0)) : packOcclusion(1.0)
    assert_eq!(sprite_green(1.0, true), 1.0);
    assert_eq!(sprite_green(0.7, true), 0.7);
    assert_eq!(sprite_green(0.1, true), 0.4);
    assert_eq!(sprite_green(1.0, false), 0.4);
    // deferred.slang: green <= 0.5 is a floor, above a sprite that blocks light.
    assert!(is_sprite_receiver(sprite_green(1.0, true)));
    assert!(!is_sprite_receiver(sprite_green(0.1, true)));
    assert!(!is_sprite_receiver(sprite_green(1.0, false)));
    assert!(!is_sprite_receiver(0.5));
    assert!(is_sprite_receiver(0.51));
}

#[test]
fn specular_options_clamp_like_the_deferred_renderer_and_default_to_it() {
    // DeferredRenderer2D: Shininess = 24, SpecularIntensity = 1; the shader gets max(.., 1) and max(.., 0).
    let default = SpecularOptions::default();
    assert_eq!((default.shininess, default.intensity), (24.0, 1.0));
    let low = SpecularOptions {
        shininess: 0.2,
        intensity: -3.0,
    }
    .clamped();
    assert_eq!((low.shininess, low.intensity), (1.0, 0.0));
    let nan = SpecularOptions {
        shininess: f32::NAN,
        intensity: f32::INFINITY,
    }
    .clamped();
    assert_eq!((nan.shininess, nan.intensity), (24.0, 1.0));
    // shine = material.r * uSpecularIntensity
    let doubled = SpecularOptions {
        shininess: 24.0,
        intensity: 2.0,
    };
    assert_eq!(doubled.shine(0.25), 0.5);
    assert_eq!(low.shine(1.0), 0.0);
}

// ---------------------------------------------------------------------------------------------
// The highlight, CPU reference of directLight
// ---------------------------------------------------------------------------------------------

fn lamp(position: Vec2, height: f32) -> Light2D {
    Light2D::point(position, Vec3::new(1.0, 0.8, 0.6), 40.0, 1.0).with_height(height)
}

#[test]
fn a_light_straight_over_a_flat_pixel_gives_its_colour_times_reach_and_shine() {
    let mut scene = Lighting2D::new(Vec3::ZERO);
    scene.add_light(lamp(Vec2::new(32.0, 32.0), 8.0));
    // On the spot: toLight = 0, direction = (0, 0, 1), halfway = (0, 0, 1), the whole of it.
    let h = scene.highlights_reference(
        Vec2::new(32.0, 32.0),
        Vec3::Z,
        1.0,
        SpecularOptions::default(),
    );
    let colour = Vec3::new(1.0, 0.8, 0.6);
    assert!(h.abs_diff_eq(colour, 1e-4), "{h:?}");
    // Half as shiny, half as bright.
    let half = scene.highlights_reference(
        Vec2::new(32.0, 32.0),
        Vec3::Z,
        0.5,
        SpecularOptions::default(),
    );
    assert!(half.abs_diff_eq(colour * 0.5, 1e-4));
    // The intensity setting multiplies the shine, a zero one has no highlights at all.
    let none = SpecularOptions {
        intensity: 0.0,
        ..SpecularOptions::default()
    };
    assert_eq!(
        scene.highlights_reference(Vec2::new(32.0, 32.0), Vec3::Z, 1.0, none),
        Vec3::ZERO
    );
}

#[test]
fn a_pixel_that_is_not_shiny_has_none_and_a_pixel_out_of_reach_has_none() {
    let mut scene = Lighting2D::new(Vec3::ZERO);
    scene.add_light(lamp(Vec2::new(32.0, 32.0), 8.0));
    assert_eq!(
        scene.highlights_reference(
            Vec2::new(32.0, 32.0),
            Vec3::Z,
            0.0,
            SpecularOptions::default()
        ),
        Vec3::ZERO
    );
    assert_eq!(
        scene.highlights_reference(
            Vec2::new(200.0, 32.0),
            Vec3::Z,
            1.0,
            SpecularOptions::default()
        ),
        Vec3::ZERO
    );
}

#[test]
fn the_highlight_is_where_the_surface_faces_halfway_to_the_light() {
    // A light to the right of the pixel and a bit up: the highlight is brightest where the normal
    // leans to the right, and a flat pixel gets less of it than one that leans into it.
    let mut scene = Lighting2D::new(Vec3::ZERO);
    scene.add_light(lamp(Vec2::new(40.0, 32.0), 8.0));
    let at = Vec2::new(32.0, 32.0);
    let options = SpecularOptions::default();
    let flat = scene.highlights_reference(at, Vec3::Z, 1.0, options).x;
    let direction = Vec3::new(8.0, 0.0, 8.0).normalize();
    let halfway = (direction + Vec3::Z).normalize();
    let leaning = scene.highlights_reference(at, halfway, 1.0, options).x;
    let away = scene
        .highlights_reference(at, Vec3::new(-0.6, 0.0, 0.8), 1.0, options)
        .x;
    assert!(leaning > flat, "{leaning} {flat}");
    assert!(flat > away, "{flat} {away}");
    assert!(away.abs() < 1e-3, "turned away it has nothing, {away}");
    // Straight at the halfway vector the pow is 1 and the highlight is the reach of the light.
    let reach = scene
        .highlights_reference(
            at,
            halfway,
            1.0,
            SpecularOptions {
                shininess: 1.0,
                intensity: 1.0,
            },
        )
        .x;
    // The reach is the C# one, direct.slang `lightReach`: `(1 - d^2 / r^2)^2` for a pixel 8 away of
    // a radius of 40, (1 - 0.04)^2 = 0.9216 (the old linear curve gave 0.64), read on the red
    // channel of a lamp whose red is 1.
    assert!((reach - 0.9216).abs() < 1e-4, "{reach} against 0.9216");
}

#[test]
fn a_higher_shininess_is_a_tighter_spot() {
    let mut scene = Lighting2D::new(Vec3::ZERO);
    scene.add_light(lamp(Vec2::new(32.0, 32.0), 8.0));
    // Off the centre the normal no longer faces halfway.
    let at = Vec2::new(32.0, 32.0);
    let tilted = Vec3::new(0.3, 0.0, 0.95).normalize();
    let soft = scene
        .highlights_reference(
            at,
            tilted,
            1.0,
            SpecularOptions {
                shininess: 4.0,
                intensity: 1.0,
            },
        )
        .x;
    let tight = scene
        .highlights_reference(
            at,
            tilted,
            1.0,
            SpecularOptions {
                shininess: 64.0,
                intensity: 1.0,
            },
        )
        .x;
    assert!(soft > tight, "{soft} {tight}");
}

#[test]
fn the_highlight_is_not_taken_by_the_ambient_occlusion_or_the_surface() {
    // directLight puts highlights into `extra`, which the deferred pass adds after the albedo is
    // multiplied, and the ambient occlusion only scales `light`. So turning it on changes nothing.
    let mut scene = Lighting2D::new(Vec3::splat(0.3));
    scene.add_light(lamp(Vec2::new(32.0, 32.0), 8.0));
    scene.add_occluder(Rect::new(36.0, 20.0, 4.0, 24.0));
    let plain = scene.highlights_reference(
        Vec2::new(30.0, 32.0),
        Vec3::Z,
        1.0,
        SpecularOptions::default(),
    );
    scene.ambient_occlusion = AmbientOcclusion2D {
        enabled: true,
        radius: 16.0,
        strength: 1.0,
        samples: 8,
        direct_strength: 1.0,
    };
    let occluded = scene.highlights_reference(
        Vec2::new(30.0, 32.0),
        Vec3::Z,
        1.0,
        SpecularOptions::default(),
    );
    assert_eq!(plain, occluded);
}

#[test]
fn a_wall_between_the_pixel_and_the_light_takes_the_highlight_like_the_light() {
    let mut scene = Lighting2D::new(Vec3::ZERO);
    scene.add_light(lamp(Vec2::new(40.0, 32.0), 0.0));
    let at = Vec2::new(30.0, 32.0);
    let open = scene.highlights_reference(
        at,
        Vec3::Z,
        1.0,
        SpecularOptions {
            shininess: 1.0,
            intensity: 1.0,
        },
    );
    scene.add_occluder(Rect::new(34.0, 16.0, 2.0, 32.0));
    let blocked = scene.highlights_reference(
        at,
        Vec3::Z,
        1.0,
        SpecularOptions {
            shininess: 1.0,
            intensity: 1.0,
        },
    );
    assert!(open.x > 0.0);
    assert!(blocked.x < open.x * 0.05, "{blocked:?} {open:?}");
}

#[test]
fn the_free_function_is_the_one_the_scene_uses() {
    let h = specular_highlight(Vec3::ONE, 0.5, 1.0, 24.0, Vec3::Z, Vec2::ZERO, 4.0);
    assert!((h.x - 0.5).abs() < 1e-5);
}

// ---------------------------------------------------------------------------------------------
// The receiver, CPU reference
// ---------------------------------------------------------------------------------------------

fn sprite_scene() -> Lighting2D {
    let mut scene = Lighting2D::new(Vec3::splat(0.5));
    scene.lighting_pixel_size = 1.0;
    scene.ambient_occlusion = AmbientOcclusion2D {
        enabled: true,
        radius: 16.0,
        strength: 1.0,
        samples: 16,
        direct_strength: 0.0,
    };
    scene.add_sprite_occluder(Rect::new(8.0, 24.0, 16.0, 16.0), 0.6, 0.0);
    scene
}

#[test]
fn the_material_green_decides_the_receiver_and_without_one_the_occluders_do() {
    let scene = sprite_scene();
    let inside = Vec2::new(16.0, 32.0);
    let outside = Vec2::new(40.0, 32.0);
    // No material: told from the occluders, as before.
    assert!(scene.receiver_is_sprite_with_material(inside, None));
    assert!(!scene.receiver_is_sprite_with_material(outside, None));
    // A material says what the pixel is, whatever the occluders think.
    assert!(!scene.receiver_is_sprite_with_material(inside, Some(0.4)));
    assert!(scene.receiver_is_sprite_with_material(outside, Some(0.9)));
    assert!(!scene.receiver_is_sprite_with_material(outside, Some(0.5)));
}

#[test]
fn a_floor_is_hemmed_in_by_sprites_and_a_sprite_receiver_is_not() {
    // deferred.slang: green <= 0.5 ? cellAoWithSprites : cellAoWithoutSprites
    let scene = sprite_scene();
    let beside = Vec2::new(26.0, 32.0);
    let (with, without) = scene.ambient_occlusion_pair_reference(beside, 1.0);
    assert!(with + 0.05 < without, "{with} {without}");
    assert_eq!(
        scene.ambient_occlusion_for_receiver(beside, 1.0, Some(0.4)),
        with
    );
    assert_eq!(
        scene.ambient_occlusion_for_receiver(beside, 1.0, Some(0.9)),
        without
    );
    // Without a material that point is not inside a sprite, so it is a floor.
    assert_eq!(
        scene.ambient_occlusion_for_receiver(beside, 1.0, None),
        with
    );
    // Inside the sprite it is the other way round when nothing is said.
    let inside = Vec2::new(16.0, 32.0);
    let (_, inside_without) = scene.ambient_occlusion_pair_reference(inside, 1.0);
    assert_eq!(
        scene.ambient_occlusion_for_receiver(inside, 1.0, None),
        inside_without
    );
}

// ---------------------------------------------------------------------------------------------
// Real lighting on a real adapter. GPU opt-in names, run with --ignored:
//
//   no_material_renders_as_render_with_surface_did
//   a_material_that_is_not_shiny_changes_nothing
//   shiny_pixels_get_the_highlights_the_cpu_reference_says
//   light_cells_and_per_fragment_agree_on_highlights
//   shininess_option_tightens_the_highlight_on_screen
//   the_receiver_comes_from_the_material_green
// ---------------------------------------------------------------------------------------------

fn solid_target(gpu: &GraphicsDevice, width: u32, height: u32, color: Color) -> RenderTarget {
    let mut renderer = Renderer2D::offscreen(gpu);
    let target = gpu.target(width, height).unwrap();
    renderer
        .render(&target, &Canvas::new(), Some(color))
        .unwrap();
    target
}

/// A material texture that says the same about every pixel, `[r, g, b, a]`.
fn uniform_material(gpu: &GraphicsDevice, red: f32, green: f32) -> RenderTarget {
    solid_target(gpu, 64, 64, Color::rgba(red, green, 0.0, 1.0))
}

fn view() -> Rect {
    Rect::new(0.0, 0.0, 64.0, 64.0)
}

fn px(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let o = ((y * 64 + x) * 4) as usize;
    [pixels[o], pixels[o + 1], pixels[o + 2], pixels[o + 3]]
}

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

fn close(a: &[u8], b: &[u8], tolerance: u8) -> Option<usize> {
    a.iter()
        .zip(b)
        .position(|(x, y)| x.abs_diff(*y) > tolerance)
}

async fn render(
    gpu: &GraphicsDevice,
    renderer: &RendererLight2D,
    scene: &RenderTarget,
    lighting: &Lighting2D,
    material: Option<&RenderTarget>,
) -> Vec<u8> {
    let [w, h] = scene.size();
    let output = gpu.target(w, h).unwrap();
    renderer.render_with_material(
        &gpu.device,
        &gpu.queue,
        scene.view(),
        output.view(),
        lighting,
        view(),
        w,
        h,
        true,
        None,
        None,
        material.map(|m| m.view()),
    );
    output.read_rgba(gpu).await.unwrap()
}

fn lamp_scene(pixel_size: f32) -> Lighting2D {
    let mut scene = Lighting2D::new(Vec3::splat(0.1));
    scene.lighting_pixel_size = pixel_size;
    scene.add_light(lamp(Vec2::new(24.0, 32.0), 12.0));
    scene
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn no_material_renders_as_render_with_surface_did() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let renderer = RendererLight2D::new_for_target(&gpu.device);
        let scene = solid_target(&gpu, 64, 64, Color::WHITE);
        for pixel_size in [0.0, 4.0] {
            let lighting = lamp_scene(pixel_size);
            let [w, h] = scene.size();
            let old = gpu.target(w, h).unwrap();
            renderer.render_with_surface(
                &gpu.device,
                &gpu.queue,
                scene.view(),
                old.view(),
                &lighting,
                view(),
                w,
                h,
                true,
                None,
                None,
            );
            let old = old.read_rgba(&gpu).await.unwrap();
            let new = render(&gpu, &renderer, &scene, &lighting, None).await;
            assert_eq!(old, new, "pixel size {pixel_size}");
        }
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn a_material_that_is_not_shiny_changes_nothing() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let renderer = RendererLight2D::new_for_target(&gpu.device);
        let scene = solid_target(&gpu, 64, 64, Color::WHITE);
        // The clear of the material: red 0, green open. No highlights, and a floor everywhere,
        // which for a scene without sprite occluders is what the occlusion field says too.
        let clear = uniform_material(&gpu, MATERIAL_CLEAR[0], MATERIAL_CLEAR[1]);
        for pixel_size in [0.0, 4.0] {
            let mut lighting = lamp_scene(pixel_size);
            lighting.add_occluder(Rect::new(34.0, 8.0, 4.0, 40.0));
            let without = render(&gpu, &renderer, &scene, &lighting, None).await;
            let with = render(&gpu, &renderer, &scene, &lighting, Some(&clear)).await;
            assert_eq!(close(&without, &with, 1), None, "pixel size {pixel_size}");
        }
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn shiny_pixels_get_the_highlights_the_cpu_reference_says() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let renderer = RendererLight2D::new_for_target(&gpu.device);
        let scene = solid_target(&gpu, 64, 64, Color::WHITE);
        let shiny = uniform_material(&gpu, 1.0, MATERIAL_CLEAR[1]);
        let lighting = lamp_scene(0.0);
        let pixels = render(&gpu, &renderer, &scene, &lighting, Some(&shiny)).await;
        let dull = render(&gpu, &renderer, &scene, &lighting, None).await;
        let options = renderer.specular_options();
        assert_eq!(options, SpecularOptions::default());
        let mut brighter = 0;
        for (x, y) in [(24u32, 32u32), (20, 32), (30, 28), (24, 40)] {
            let world = Vec2::new(x as f32 + 0.5, 64.0 - (y as f32 + 0.5));
            let (surface, glow) = lighting.sample_lit_and_glow(world);
            let highlights = lighting.highlights_reference(world, Vec3::Z, 1.0, options);
            let total = surface + glow + highlights;
            let got = px(&pixels, x, y);
            let expected = tone_rgb(total);
            for channel in 0..3 {
                assert!(
                    got[channel].abs_diff(expected[channel]) <= 3,
                    "{x},{y} channel {channel}: {} against {}",
                    got[channel],
                    expected[channel]
                );
            }
            if got[0] > px(&dull, x, y)[0] + 2 {
                brighter += 1;
            }
        }
        assert!(brighter >= 2, "the highlight shows near the lamp");
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn light_cells_and_per_fragment_agree_on_highlights() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let renderer = RendererLight2D::new_for_target(&gpu.device);
        let scene = solid_target(&gpu, 64, 64, Color::WHITE);
        let shiny = uniform_material(&gpu, 0.8, MATERIAL_CLEAR[1]);
        let lighting = lamp_scene(4.0);
        let built = render(&gpu, &renderer, &scene, &lighting, Some(&shiny)).await;
        assert!(matches!(
            renderer.light_cells_status(),
            LightCellsStatus::Built { .. }
        ));
        renderer.set_light_cells(LightCellsOptions {
            max_cells: 16,
            ..LightCellsOptions::default()
        });
        let fallback = render(&gpu, &renderer, &scene, &lighting, Some(&shiny)).await;
        assert!(matches!(
            renderer.light_cells_status(),
            LightCellsStatus::TooLarge { .. }
        ));
        assert_eq!(close(&built, &fallback, 3), None);
        // And the cell path really carries the highlight: the same scene on a dull material is darker.
        renderer.set_light_cells(LightCellsOptions::default());
        let dull = render(&gpu, &renderer, &scene, &lighting, None).await;
        assert!(px(&built, 24, 32)[0] > px(&dull, 24, 32)[0] + 2);
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn shininess_option_tightens_the_highlight_on_screen() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let renderer = RendererLight2D::new_for_target(&gpu.device);
        let scene = solid_target(&gpu, 64, 64, Color::WHITE);
        let shiny = uniform_material(&gpu, 1.0, MATERIAL_CLEAR[1]);
        let lighting = lamp_scene(0.0);
        let lit = |options| {
            renderer.set_specular(options);
            options
        };
        lit(SpecularOptions {
            shininess: 2.0,
            intensity: 1.0,
        });
        let soft = render(&gpu, &renderer, &scene, &lighting, Some(&shiny)).await;
        lit(SpecularOptions {
            shininess: 96.0,
            intensity: 1.0,
        });
        let tight = render(&gpu, &renderer, &scene, &lighting, Some(&shiny)).await;
        lit(SpecularOptions {
            shininess: 96.0,
            intensity: 0.0,
        });
        let off = render(&gpu, &renderer, &scene, &lighting, Some(&shiny)).await;
        let dull = render(&gpu, &renderer, &scene, &lighting, None).await;
        // Off the middle of the lamp the soft highlight is broader than the tight one.
        let sum = |pixels: &[u8]| {
            (0..64u32)
                .flat_map(|y| (0..64u32).map(move |x| (x, y)))
                .map(|(x, y)| px(pixels, x, y)[0] as u32)
                .sum::<u32>()
        };
        assert!(sum(&soft) > sum(&tight));
        // Intensity 0 is no highlights at all, the picture of a pixel that is not shiny.
        assert_eq!(close(&off, &dull, 1), None);
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn the_receiver_comes_from_the_material_green() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let renderer = RendererLight2D::new_for_target(&gpu.device);
        let scene = solid_target(&gpu, 64, 64, Color::WHITE);
        let lighting = sprite_scene();
        let floor = uniform_material(&gpu, 0.0, 0.4);
        let sprite = uniform_material(&gpu, 0.0, 0.9);
        let told = render(&gpu, &renderer, &scene, &lighting, None).await;
        let as_floor = render(&gpu, &renderer, &scene, &lighting, Some(&floor)).await;
        let as_sprite = render(&gpu, &renderer, &scene, &lighting, Some(&sprite)).await;
        assert!(matches!(
            renderer.light_cells_status(),
            LightCellsStatus::Built { .. }
        ));
        // (x, y) on screen, the world is the other way up. Beside the sprite, and inside it.
        for (x, y, green) in [
            (26u32, 32u32, None),
            (26, 32, Some(0.4)),
            (26, 32, Some(0.9)),
            (16, 32, None),
            (16, 32, Some(0.4)),
            (16, 32, Some(0.9)),
        ] {
            let world = Vec2::new(x as f32 + 0.5, 64.0 - (y as f32 + 0.5));
            let want = tone(0.5 * lighting.ambient_occlusion_for_receiver(world, 1.0, green));
            let got = match green {
                None => px(&told, x, y)[0],
                Some(g) if g < 0.5 => px(&as_floor, x, y)[0],
                Some(_) => px(&as_sprite, x, y)[0],
            };
            assert!(
                got.abs_diff(want) <= 3,
                "{x},{y} {green:?}: {got} against {want}"
            );
        }
        // The material and the occluders disagree where the picture is, and the material wins.
        assert!(px(&as_floor, 26, 32)[0] + 8 < px(&as_sprite, 26, 32)[0]);
    });
}

/// GPU opt-in: `dark_colours_are_not_compressed_and_bright_ones_keep_their_hue`.
/// C# `rollOff` leaves a colour as it is up to 80% of the peak and rolls the brightest channel
/// off towards it over that, scaling the whole colour so the hue stays. The old Rust curve
/// `c / (1 + 0.18 c)` bent every channel by itself.
#[test]
#[ignore = "requires a WebGPU adapter"]
fn dark_colours_are_not_compressed_and_bright_ones_keep_their_hue() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let renderer = RendererLight2D::new_for_target(&gpu.device);
        let grey = solid_target(&gpu, 64, 64, Color::rgba(0.5, 0.5, 0.5, 1.0));
        let white = solid_target(&gpu, 64, 64, Color::WHITE);
        // No lights: the colour is the scene times the ambient, 0.5 x (0.2, 0.3, 0.1).
        let dim = Lighting2D::new(Vec3::new(0.2, 0.3, 0.1));
        let pixels = render(&gpu, &renderer, &grey, &dim, None).await;
        let got = px(&pixels, 32, 32);
        let want = [0.1f32, 0.15, 0.05].map(|v| (v * 255.0).round() as u8);
        for c in 0..3 {
            assert!(got[c].abs_diff(want[c]) <= 1, "{got:?} against {want:?}");
        }
        // Far over the peak: the brightest channel is at the peak and the others follow its ratios.
        let blazing = Lighting2D::new(Vec3::new(4.0, 2.0, 1.0));
        let pixels = render(&gpu, &renderer, &white, &blazing, None).await;
        let got = px(&pixels, 32, 32);
        // By hand from C# rollOff: the brightest channel 4 becomes 0.8 + 0.2 (1 - e^-16) = 1.0
        // (to 1e-7), and the others keep their ratio to it, 1 : 0.5 : 0.25. The half is 127.4999
        // of 255, the quarter 63.75.
        let want = [255u8, 127, 64];
        for c in 0..3 {
            assert!(got[c].abs_diff(want[c]) <= 1, "{got:?} against {want:?}");
        }
        assert!(got[0] >= 254 && got[1].abs_diff(128) <= 2 && got[2].abs_diff(64) <= 2);
        // The alpha of the scene is kept.
        assert_eq!(got[3], 255);
    });
}
