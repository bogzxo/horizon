//! Run with cargo test -p horizon-graphics --test gpu -- --ignored --nocapture
#![cfg(not(target_arch = "wasm32"))]

use glam::Vec2;
use horizon_graphics::*;

fn pixel(bytes: &[u8], width: usize, x: usize, y: usize, expected: [u8; 4]) {
    let offset = (y * width + x) * 4;
    let actual = &bytes[offset..offset + 4];
    assert!(
        actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1),
        "at {x},{y} got {actual:?}, expected {expected:?}"
    );
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn canvas_pixels_and_resource_lifetime() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let info = gpu.adapter.get_info();
        println!("{} on {:?}", info.name, info.backend);
        assert_eq!(
            gpu.device.features(),
            horizon_gpu::Features::CORE_FEATURES_AND_LIMITS
        );
        let mut renderer = Renderer2D::offscreen(&gpu);
        assert!(gpu.target(0, 12).is_err());
        let target = gpu.target(17, 16).unwrap();
        let mut c = Canvas::new();
        c.fill_rect(Rect::new(1., 1., 11., 11.), Color::RED);
        let img =
            Image::from_rgba(2, 1, [0, 0, 255, 128, 0, 255, 0, 255], Filter::Nearest).unwrap();
        c.clipped(Rect::new(6., 4., 4., 8.), |c| {
            c.image(&img, Rect::new(3., 3., 12., 12.), Color::WHITE);
        });
        let stats = renderer.render(&target, &c, Some(Color::BLACK)).unwrap();
        assert_eq!(stats.draw_calls, 2);
        let pixels = target.read_rgba(&gpu).await.unwrap();
        assert_eq!(pixels.len(), 17 * 16 * 4);
        for (x, y, expected) in [
            (0, 0, [0, 0, 0, 255]),
            (4, 1, [255, 0, 0, 255]),
            (7, 6, [127, 0, 128, 255]),
            (9, 6, [0, 255, 0, 255]),
            (10, 6, [255, 0, 0, 255]),
            (4, 14, [0, 0, 0, 255]),
        ] {
            pixel(&pixels, 17, x, y, expected);
        }
        let repeated = renderer.render(&target, &c, Some(Color::BLACK)).unwrap();
        assert_eq!(repeated.upload_bytes + 12, stats.upload_bytes);
        img.update(1, 0, 1, 1, &[42, 31, 29, 255]).unwrap();
        renderer.render(&target, &c, Some(Color::BLACK)).unwrap();
        pixel(
            &target.read_rgba(&gpu).await.unwrap(),
            17,
            9,
            6,
            [42, 31, 29, 255],
        );
        c.clear();
        c.rounded_rect(Rect::new(1., 1., 14., 14.), 4., Color::RED);
        c.line(Vec2::new(0., 15.5), Vec2::new(17., 15.5), 1., Color::BLUE);
        renderer.render(&target, &c, Some(Color::BLACK)).unwrap();
        let pixels = target.read_rgba(&gpu).await.unwrap();
        pixel(&pixels, 17, 1, 1, [0, 0, 0, 255]);
        pixel(&pixels, 17, 8, 2, [255, 0, 0, 255]);
        pixel(&pixels, 17, 8, 8, [255, 0, 0, 255]);
        pixel(&pixels, 17, 16, 15, [0, 0, 255, 255]);
        c.clear();
        renderer.render(&target, &c, None).unwrap();
        assert_eq!(target.read_rgba(&gpu).await.unwrap(), pixels);
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn vertical_fade_pixels_cover_retained_quads_and_meshes() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let mut renderer = Renderer2D::offscreen(&gpu);
        let target = gpu.target(16, 10).unwrap();
        let mut layer = Canvas::new();
        let rect = Rect::new(0., 0., 16., 10.);
        let image = Image::solid(Color::WHITE);
        layer.with_vertical_fade(rect, 4., 2., |c| {
            c.fill_rect(Rect::new(0., 0., 4., 10.), Color::WHITE);
            c.image(&image, Rect::new(4., 0., 4., 10.), Color::WHITE);
            c.blended(BlendMode::Premultiplied, |c| {
                for x in [8., 12.] {
                    let v = [[x, 0.], [x + 4., 0.], [x + 4., 10.], [x, 10.]].map(|p| Vertex2D {
                        position: p,
                        ..Default::default()
                    });
                    let indices = [0, 1, 2, 0, 2, 3];
                    if x == 8. {
                        c.fill_triangles(&v, &indices, Color::WHITE);
                    } else {
                        c.fill_textured_triangles(&image, &v, &indices, Color::WHITE);
                    }
                }
            });
        });
        let mut frame = Canvas::new();
        frame.masked(
            |c| c.fill_rect(rect, Color::WHITE),
            |c| {
                c.with_opacity(0.5, |c| c.append(&layer));
            },
        );
        frame.fill_rect(Rect::new(0., 0., 1., 1.), Color::RED);
        renderer
            .render(&target, &frame, Some(Color::BLACK))
            .unwrap();
        let pixels = target.read_rgba(&gpu).await.unwrap();
        for x in [2, 6, 10, 14] {
            for (y, v) in [(0, 16), (3, 112), (4, 128), (9, 32)] {
                pixel(&pixels, 16, x, y, [v, v, v, 255]);
            }
        }
        pixel(&pixels, 16, 0, 0, [255, 0, 0, 255]);
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn deferred_receiver_and_specular_follow_visible_coverage() {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.unwrap();
        let mut renderer = Renderer2D::offscreen(&gpu);
        let target = gpu.target(8, 4).unwrap();
        let mut c = Canvas::new();
        let art = Image::solid(Color::WHITE);
        let map = art
            .surface_map_with_specular(None, None, 1., &Image::solid(Color::RED))
            .unwrap();
        c.surface(Some(&map), 0., |c| {
            c.image(&art, Rect::new(0., 0., 8., 4.), Color::WHITE)
        });
        let sprite = Image::from_rgba(
            2,
            1,
            vec![255, 255, 255, 0, 255, 255, 255, 255],
            Filter::Nearest,
        )
        .unwrap();
        c.sprite_surface(None, 0., true, |c| {
            c.image(&sprite, Rect::new(0., 0., 8., 4.), Color::WHITE)
        });
        c.fill_triangle(
            Vec2::new(4., 0.),
            Vec2::new(8., 0.),
            Vec2::new(8., 4.),
            Color::WHITE,
        );
        let material = c.material_canvas_for(true, true).unwrap();
        renderer
            .render(&target, &material, Some(Color::rgba(0., 0.4, 0., 1.)))
            .unwrap();
        let pixels = target.read_rgba(&gpu).await.unwrap();
        pixel(&pixels, 8, 1, 1, [255, 102, 0, 255]);
        pixel(&pixels, 8, 4, 2, [0, 255, 0, 255]);
        pixel(&pixels, 8, 7, 1, [0, 102, 0, 255]);
    });
}
