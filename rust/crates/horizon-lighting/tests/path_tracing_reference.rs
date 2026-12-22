//! Path traced lighting and physically based surfaces on a real adapter:
//!
//! cargo test -p horizon-lighting --test path_tracing_reference -- --ignored --nocapture

use glam::{Vec2, Vec3};
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Filter, GraphicsDevice, Image, RenderTarget, Renderer2D};
use horizon_graphics::{SurfaceFactors, ToneMap};
use horizon_lighting::{
    Light2D, Lighting2D, LightingMode, PathTracing2D, RendererLight2D, SurfaceMaps,
};

const SIDE: u32 = 128;

fn view() -> Rect {
    Rect::new(0.0, 0.0, SIDE as f32, SIDE as f32)
}

/// Everything a canvas says about its surfaces, drawn as the 2D pipeline draws it.
struct Stage {
    gpu: GraphicsDevice,
    lights: RendererLight2D,
    draw: Renderer2D,
}

impl Stage {
    async fn new() -> Self {
        let gpu = GraphicsDevice::headless().await.unwrap();
        Self {
            lights: RendererLight2D::new_for_target(&gpu.device),
            draw: Renderer2D::offscreen(&gpu),
            gpu,
        }
    }

    fn target(&mut self, canvas: &Canvas, clear: Color) -> RenderTarget {
        let target = self.gpu.target(SIDE, SIDE).unwrap();
        self.draw.render(&target, canvas, Some(clear)).unwrap();
        target
    }

    /// The last of so many frames.
    async fn light(&mut self, canvas: &Canvas, lighting: &Lighting2D, frames: u32) -> Vec<u8> {
        let scene = self.target(canvas, Color::WHITE);
        let mut pass = Canvas::new();
        let flat = Color::rgba(128. / 255., 128. / 255., 128. / 255., 1.);
        let surface = canvas.surface_pass(true, &mut pass).then(|| self.target(&pass, flat));
        let plain = Color::rgba(0., 0.4, 0., 1.);
        let material = canvas
            .material_pass(true, false, &mut pass)
            .then(|| self.target(&pass, plain));
        let pbr = canvas.pbr_pass(&mut pass).then(|| self.target(&pass, Canvas::PBR_CLEAR));
        let emissive = canvas.emissive_pass(&mut pass).then(|| self.target(&pass, Color::BLACK));
        let output = self.gpu.target(SIDE, SIDE).unwrap();
        let mut lighting = lighting.clone();
        for frame in 0..frames {
            lighting.time = 1.0 + frame as f32 / 60.0;
            self.lights.render_surfaces(
                &self.gpu.device,
                &self.gpu.queue,
                scene.view(),
                output.view(),
                &lighting,
                view(),
                SIDE,
                SIDE,
                true,
                SurfaceMaps {
                    surface: surface.as_ref().map(RenderTarget::view),
                    geometry: None,
                    material: material.as_ref().map(RenderTarget::view),
                    pbr: pbr.as_ref().map(RenderTarget::view),
                    emissive: emissive.as_ref().map(RenderTarget::view),
                },
            );
        }
        output.read_rgba(&self.gpu).await.unwrap()
    }
}

/// The mean of a square of pixels of the picture, y down.
fn mean(pixels: &[u8], x: u32, y: u32) -> Vec3 {
    let mut sum = Vec3::ZERO;
    for j in y - 2..y + 2 {
        for i in x - 2..x + 2 {
            let at = ((j * SIDE + i) * 4) as usize;
            let texel = &pixels[at..at + 3];
            sum += Vec3::new(texel[0] as f32, texel[1] as f32, texel[2] as f32);
        }
    }
    sum / (16.0 * 255.0)
}

fn dark(mode: LightingMode) -> Lighting2D {
    Lighting2D {
        ambient: Vec3::ZERO,
        mode,
        ..Lighting2D::default()
    }
}

fn ember(canvas: &mut Canvas, rect: Rect) {
    let white = Image::solid(Color::WHITE);
    let red = Image::solid(Color::rgb(1.0, 0.2, 0.0));
    let map = white.pbr_surface(None, None, Some(&red)).unwrap();
    let factors = SurfaceFactors {
        emissive: 4.0,
        ..SurfaceFactors::default()
    };
    canvas.pbr_surface(map.as_ref(), factors, 0.0, false, |c| {
        c.image(&white, rect, Color::WHITE)
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn what_glows_lights_what_is_around_it_and_a_wall_keeps_it_out() {
    pollster::block_on(async {
        let mut stage = Stage::new().await;
        let mut canvas = Canvas::new();
        ember(&mut canvas, Rect::new(56., 56., 16., 16.));

        // Without tracing an ember shows but lights nothing.
        let direct = stage.light(&canvas, &dark(LightingMode::Direct), 1).await;
        assert!(mean(&direct, 64, 64).x > 0.9);
        assert_eq!(mean(&direct, 88, 64), Vec3::ZERO);

        let mut lighting = dark(LightingMode::PathTraced);
        let lit = stage.light(&canvas, &lighting, 30).await;
        let (near, far) = (mean(&lit, 82, 64), mean(&lit, 112, 64));
        println!("near {near} far {far}");
        assert!(near.x > 0.15 && near.x > far.x * 1.5 && far.x > 0.02);
        assert!(near.x > near.y * 3.0, "the light has the ember's colour: {near}");
        // The same on every side of it.
        for (x, y) in [(46, 64), (64, 46), (64, 82)] {
            let side = mean(&lit, x, y);
            assert!((side.x - near.x).abs() < 0.05, "{side} {near}");
        }

        // The picture is y down and the world y up, the wall is to the right either way.
        lighting.add_occluder(Rect::new(92., 0., 6., 128.));
        let walled = stage.light(&canvas, &lighting, 30).await;
        let behind = mean(&walled, 112, 64);
        println!("behind the wall {behind}");
        assert!(behind.x < far.x * 0.25);
        assert!(mean(&walled, 82, 64).x > near.x * 0.9);
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn the_light_of_a_lamp_comes_off_a_red_wall_as_often_as_it_is_told_to() {
    pollster::block_on(async {
        let mut stage = Stage::new().await;
        let mut canvas = Canvas::new();
        canvas.fill_rect(view(), Color::WHITE);
        canvas.fill_rect(Rect::new(96., 0., 32., 128.), Color::rgb(1., 0.05, 0.05));
        let mut lighting = dark(LightingMode::PathTraced);
        lighting.add_occluder(Rect::new(96., 0., 32., 128.));
        lighting.add_occluder(Rect::new(0., 0., 16., 128.));
        lighting.add_light(Light2D {
            position: Vec2::new(80., 64.),
            radius: 40.,
            intensity: 2.0,
            ..Light2D::default()
        });
        let mut seen = Vec::new();
        for bounces in [0, 1, 16] {
            lighting.path_tracing = PathTracing2D {
                bounces,
                ..PathTracing2D::default()
            };
            // Off to the side, where the lamp itself does not reach.
            let picture = stage.light(&canvas, &lighting, 60).await;
            seen.push(mean(&picture, 28, 64));
        }
        println!("bounces 0, 1, 16: {seen:?}");
        assert!(seen[0].max_element() < 0.004);
        assert!(seen[1].x > 0.02 && seen[1].x > seen[1].y * 3.0);
        assert!(seen[2].x > seen[1].x);
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn the_light_is_steady_once_it_has_settled() {
    pollster::block_on(async {
        let mut stage = Stage::new().await;
        let mut canvas = Canvas::new();
        ember(&mut canvas, Rect::new(60., 60., 8., 8.));
        let mut lighting = dark(LightingMode::PathTraced);
        lighting.path_tracing.accumulation = 0.25;
        stage.light(&canvas, &lighting, 60).await;
        let one = stage.light(&canvas, &lighting, 60).await;
        let other = stage.light(&canvas, &lighting, 61).await;
        let worst = one.iter().zip(&other).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        println!("worst change between frames {worst}/255");
        assert!(worst <= 8, "{worst}");
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn metal_shines_chalk_does_not_and_the_maps_say_where() {
    pollster::block_on(async {
        let mut stage = Stage::new().await;
        let gold = Color::rgb(0.8, 0.6, 0.2);
        let plate = Image::solid(Color::WHITE);
        let mut lighting = dark(LightingMode::Direct);
        lighting.add_light(Light2D {
            position: Vec2::new(64., 64.),
            radius: 120.,
            intensity: 0.5,
            ..Light2D::default()
        });
        let mut shown = Vec::new();
        for (roughness, metallic) in [(1.0, 0.0), (0.35, 0.0), (0.35, 1.0)] {
            let factors = SurfaceFactors {
                roughness,
                metallic,
                ..SurfaceFactors::default()
            };
            let mut canvas = Canvas::new();
            canvas.pbr_surface(None, factors, 0., false, |c| c.image(&plate, view(), gold));
            shown.push(stage.light(&canvas, &lighting, 1).await);
        }
        let under = |i: usize| mean(&shown[i], 64, 64);
        let aside = |i: usize| mean(&shown[i], 64, 14);
        println!("under {} {} {}", under(0), under(1), under(2));
        println!("aside {} {} {}", aside(0), aside(1), aside(2));
        // Chalk is lit exactly as a surface nobody said anything about.
        let mut plain = Canvas::new();
        plain.image(&plate, view(), gold);
        assert_eq!(stage.light(&plain, &lighting, 1).await, shown[0]);
        assert!(under(1).x > under(0).x + 0.02);
        assert!(under(2).x > under(1).x + 0.1);
        // Away from the highlight metal is darker than paint.
        assert!(aside(2).x < aside(0).x);

        // An occlusion, roughness, metalness map whose left half is chalk.
        let halves = Image::from_rgba(
            2,
            1,
            vec![255, 255, 0, 255, 255, 60, 255, 255],
            Filter::Nearest,
        )
        .unwrap();
        let map = plate.pbr_surface(None, Some(&halves), None).unwrap();
        let ones = SurfaceFactors {
            metallic: 1.0,
            ..SurfaceFactors::default()
        };
        let mut canvas = Canvas::new();
        canvas.pbr_surface(map.as_ref(), ones, 0., false, |c| c.image(&plate, view(), gold));
        let split = stage.light(&canvas, &lighting, 1).await;
        let (left, right) = (mean(&split, 58, 64), mean(&split, 70, 64));
        println!("left {left} right {right}");
        assert!(right.x > left.x + 0.1);
        // Without surface maps nothing of it shows, which is the pipeline's to leave out.
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn exposure_and_curve_match_the_cpu() {
    pollster::block_on(async {
        let mut stage = Stage::new().await;
        let mut canvas = Canvas::new();
        canvas.fill_rect(view(), Color::rgb(0.8, 0.5, 0.2));
        for tone_map in ToneMap::ALL {
            let lighting = Lighting2D {
                ambient: Vec3::splat(1.2),
                exposure: 1.5,
                tone_map,
                ..Lighting2D::default()
            };
            let shown = mean(&stage.light(&canvas, &lighting, 1).await, 64, 64);
            let lit = Vec3::new(0.8, 0.5, 0.2) * 1.8;
            let expected = match tone_map {
                ToneMap::None => horizon_lighting::roll_off(lit, 1.0),
                curve => curve.apply(lit),
            };
            println!("{tone_map:?} {shown} {expected}");
            assert!(shown.abs_diff_eq(expected, 0.01));
        }
    });
}
