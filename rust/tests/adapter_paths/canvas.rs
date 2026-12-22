//! The nine `canvas.wgsl` fragment entry points no other test draws: `fs_premult`, `mesh_fs`,
//! `mesh_fs_premult`, `mesh_fs_multiply`, `mesh_fs_mask`, `fs_fade_premult`, `fs_fade_multiply`,
//! `mesh_fs_fade` and `mesh_fs_fade_multiply`.
//!
//! The oracles are the blend equations of `blend_state` in `renderer.rs` (straight alpha, premultiplied
//! alpha, and `src * dst + dst * (1 - srcA)` for multiply), and the vertical fade ramp of the C#
//! `Canvas.WithVerticalFade`: coverage at a pixel centre `y` in a scope of height `H` is
//! `min(sat(y / top), sat((H - y) / bottom))`.

use super::support::*;
use horizon::graphics::{BlendMode, Canvas, Color, Filter, Image, Rect};

const BLUE: Color = Color {
    r: 0.0,
    g: 0.0,
    b: 1.0,
    a: 1.0,
};

fn solid(w: u32, rgba: [u8; 4]) -> Image {
    Image::from_rgba(w, 1, rgba.repeat(w as usize), Filter::Nearest).unwrap()
}

/// Fade ramp of `with_vertical_fade(bounds of height h, top, bottom)` at the centre of row `y`.
fn ramp(y: usize, h: f32, top: f32, bottom: f32) -> f32 {
    let c = y as f32 + 0.5;
    let t = if top > 0.0 {
        (c / top).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let b = if bottom > 0.0 {
        ((h - c) / bottom).clamp(0.0, 1.0)
    } else {
        1.0
    };
    t.min(b)
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn fs_premult_quads_blend_premultiplied_and_fade_their_edges_as_a_whole() {
    let gpu = gpu();
    let (w, h) = (24usize, 8usize);
    // A texel that is already multiplied by its alpha (128 of 255)
    let texel = Image::from_rgba(1, 1, vec![128, 0, 0, 128], Filter::Nearest).unwrap();
    let mut canvas = Canvas::new();
    canvas.blended(BlendMode::Premultiplied, |c| {
        c.fill_rect(Rect::new(0., 0., 8., 8.), Color::rgba(0.5, 0., 0., 0.5));
        c.image(&texel, Rect::new(8., 0., 8., 8.), Color::WHITE);
        c.rounded_rect(
            Rect::new(16., 0., 8., 8.),
            4.,
            Color::rgba(0.5, 0., 0., 0.5),
        );
    });
    let px = draw(&gpu, w as u32, h as u32, &canvas, Some(BLUE));
    assert_drawn("premult", &px, [0, 0, 255, 255], 100);

    // src + dst * (1 - srcA) over blue
    near("quad", at(&px, w, 4, 4), [127.5, 0., 127.5, 255.], 2.);
    near("texel", at(&px, w, 12, 4), [128., 0., 127., 255.], 2.);
    near(
        "round centre",
        at(&px, w, 20, 4),
        [127.5, 0., 127.5, 255.],
        2.,
    );
    near(
        "round corner is untouched",
        at(&px, w, 16, 0),
        [0., 0., 255., 255.],
        2.,
    );

    // Coverage scales the whole premultiplied colour, so the edge fades toward the background
    // instead of brightening: red grows exactly as blue shrinks, wherever the circle's edge falls.
    let mut edge = 0;
    for y in 0..h {
        for x in 16..w {
            let p = at(&px, w, x, y);
            let (r, b) = (p[0] as i32, p[2] as i32);
            assert!(
                (r - (255 - b)).abs() <= 3,
                "({x},{y}) premultiplied edge {p:?}: red {r} must equal 255 - blue {b}"
            );
            assert!(
                r <= 129 && b >= 126,
                "({x},{y}) {p:?} is brighter than the interior"
            );
            if (8..=120).contains(&r) {
                edge += 1;
            }
        }
    }
    assert!(
        edge >= 4,
        "no anti-aliased edge pixel in the rounded rect, only {edge}"
    );
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn mesh_fs_draws_vertex_colours_texels_and_tints_with_straight_alpha() {
    let gpu = gpu();
    let (w, h) = (24usize, 8usize);
    let texture =
        Image::from_rgba(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 255], Filter::Nearest).unwrap();
    let mut canvas = Canvas::new();
    let (v, i) = quad(
        Rect::new(0., 0., 8., 8.),
        [0.; 4],
        Color::rgba(1., 0., 0., 0.5),
    );
    canvas.fill_triangles(&v, &i, Color::WHITE);
    let (v, i) = quad(Rect::new(8., 0., 8., 8.), [0., 0., 1., 1.], Color::WHITE);
    canvas.fill_textured_triangles(&texture, &v, &i, Color::rgba(0.5, 1., 1., 1.));
    // Red at the left corners to blue at the right ones, interpolated across the quad
    let red = Color::rgba(1., 0., 0., 1.);
    let blue = Color::rgba(0., 0., 1., 1.);
    let (v, i) = quad4(Rect::new(16., 0., 8., 8.), [0.; 4], [red, blue, blue, red]);
    canvas.fill_triangles(&v, &i, Color::WHITE);
    let px = draw(&gpu, w as u32, h as u32, &canvas, Some(BLUE));
    assert_drawn("mesh", &px, [0, 0, 255, 255], 100);

    near(
        "vertex colour with alpha",
        at(&px, w, 4, 4),
        [127.5, 0., 127.5, 255.],
        2.,
    );
    near(
        "texel red times tint",
        at(&px, w, 9, 4),
        [127.5, 0., 0., 255.],
        2.,
    );
    near(
        "texel green times tint",
        at(&px, w, 14, 4),
        [0., 255., 0., 255.],
        2.,
    );
    for x in 16..24 {
        let t = (x as f32 + 0.5 - 16.0) / 8.0;
        near(
            &format!("gradient x={x}"),
            at(&px, w, x, 3),
            [255. * (1. - t), 0., 255. * t, 255.],
            3.,
        );
    }
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn mesh_fs_premult_multiplies_texels_by_tints_without_a_second_alpha() {
    let gpu = gpu();
    let (w, h) = (24usize, 8usize);
    let texture = solid(1, [255, 0, 0, 255]);
    let mut canvas = Canvas::new();
    canvas.blended(BlendMode::Premultiplied, |c| {
        let (v, i) = quad(
            Rect::new(0., 0., 8., 8.),
            [0.; 4],
            Color::rgba(0.5, 0., 0., 0.5),
        );
        c.fill_triangles(&v, &i, Color::WHITE);
        let (v, i) = quad(Rect::new(8., 0., 8., 8.), [0., 0., 1., 1.], Color::WHITE);
        c.fill_textured_triangles(&texture, &v, &i, Color::rgba(0.5, 0., 0., 0.5));
        let (v, i) = quad(Rect::new(16., 0., 8., 8.), [0., 0., 1., 1.], Color::WHITE);
        c.fill_textured_triangles(&texture, &v, &i, Color::rgba(1., 0., 0., 0.));
    });
    let px = draw(&gpu, w as u32, h as u32, &canvas, Some(BLUE));
    assert_drawn("mesh premult", &px, [0, 0, 255, 255], 100);
    near(
        "vertex colour",
        at(&px, w, 4, 4),
        [127.5, 0., 127.5, 255.],
        2.,
    );
    near(
        "texel times tint",
        at(&px, w, 12, 4),
        [127.5, 0., 127.5, 255.],
        2.,
    );
    // Premultiplied with zero alpha is purely additive (src + dst * 1): red is added, blue kept
    near(
        "zero alpha tint only adds",
        at(&px, w, 20, 4),
        [255., 0., 255., 255.],
        2.,
    );
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn mesh_fs_multiply_matches_the_quad_multiply_pipeline() {
    let gpu = gpu();
    let (w, h) = (24usize, 8usize);
    let bg = rgba8(240, 120, 60, 255);
    let paint = Color::rgba(0.5, 1., 0., 0.5);
    let texture = solid(1, [128, 255, 0, 255]);
    let mut canvas = Canvas::new();
    canvas.fill_rect(Rect::new(0., 0., 24., 8.), bg);
    canvas.blended(BlendMode::Multiply, |c| {
        c.fill_rect(Rect::new(0., 0., 8., 8.), paint);
        let (v, i) = quad(Rect::new(8., 0., 8., 8.), [0.; 4], paint);
        c.fill_triangles(&v, &i, Color::WHITE);
        let (v, i) = quad(Rect::new(16., 0., 8., 8.), [0., 0., 1., 1.], Color::WHITE);
        c.fill_textured_triangles(&texture, &v, &i, Color::WHITE);
    });
    let px = draw(&gpu, w as u32, h as u32, &canvas, Some(Color::BLACK));
    assert_drawn("multiply", &px, [0, 0, 0, 255], 100);

    // dst * (1 - a + a * rgb)
    let want = [
        240. * (0.5 + 0.5 * 0.5),
        120. * (0.5 + 0.5 * 1.0),
        60. * (0.5 + 0.0),
        255.,
    ];
    near("quad", at(&px, w, 4, 4), want, 2.);
    near("mesh vertex colour", at(&px, w, 12, 4), want, 2.);
    // An opaque texel multiplies each channel by itself
    near(
        "mesh texel",
        at(&px, w, 20, 4),
        [240. * 128. / 255., 120., 0., 255.],
        2.,
    );
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn mesh_fs_mask_discards_transparent_texels_from_the_stencil() {
    let gpu = gpu();
    let (w, h) = (16usize, 4usize);
    // Left texel clear, right texel opaque: the mask covers the right half only
    let mask =
        Image::from_rgba(2, 1, vec![0, 0, 0, 0, 255, 255, 255, 255], Filter::Nearest).unwrap();
    let mut canvas = Canvas::new();
    canvas.masked(
        |m| {
            let (v, i) = quad(Rect::new(0., 0., 16., 4.), [0., 0., 1., 1.], Color::WHITE);
            m.fill_textured_triangles(&mask, &v, &i, Color::WHITE);
        },
        |c| c.fill_rect(Rect::new(0., 0., 16., 4.), Color::RED),
    );
    let px = draw(&gpu, w as u32, h as u32, &canvas, Some(Color::BLACK));
    assert_drawn("mesh mask", &px, [0, 0, 0, 255], 20);
    for y in 0..h {
        for x in 0..w {
            let want = if x >= 8 {
                [255., 0., 0., 255.]
            } else {
                [0., 0., 0., 255.]
            };
            near(&format!("({x},{y})"), at(&px, w, x, y), want, 1.);
        }
    }
}

const FADE_TOP: f32 = 4.0;
const FADE_BOTTOM: f32 = 2.0;

fn faded(f: impl FnOnce(&mut Canvas)) -> Canvas {
    let mut canvas = Canvas::new();
    canvas.with_vertical_fade(Rect::new(0., 0., 16., 10.), FADE_TOP, FADE_BOTTOM, f);
    canvas
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn fs_fade_premult_scales_the_whole_premultiplied_colour_by_the_ramp() {
    let gpu = gpu();
    let (w, h) = (16usize, 10usize);
    let white = Image::solid(Color::WHITE);
    let canvas = faded(|c| {
        c.blended(BlendMode::Premultiplied, |c| {
            c.fill_rect(Rect::new(0., 0., 8., 10.), Color::WHITE);
            c.image(&white, Rect::new(8., 0., 8., 10.), Color::WHITE);
        });
    });
    let px = draw(&gpu, w as u32, h as u32, &canvas, Some(BLUE));
    assert_drawn("fade premult", &px, [0, 0, 255, 255], 100);
    for y in 0..h {
        let cov = ramp(y, 10., FADE_TOP, FADE_BOTTOM);
        // src * cov + dst * (1 - cov): white over blue
        for x in [2, 6, 10, 14] {
            near(
                &format!("({x},{y}) cov {cov}"),
                at(&px, w, x, y),
                [255. * cov, 255. * cov, 255., 255.],
                2.,
            );
        }
    }
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn fs_fade_multiply_darkens_the_destination_by_the_ramp() {
    let gpu = gpu();
    let (w, h) = (16usize, 10usize);
    let bg = rgba8(240, 120, 60, 255);
    let mut canvas = Canvas::new();
    canvas.fill_rect(Rect::new(0., 0., 16., 10.), bg);
    canvas.append(&faded(|c| {
        c.blended(BlendMode::Multiply, |c| {
            c.fill_rect(Rect::new(0., 0., 8., 10.), Color::BLACK);
            c.fill_rect(Rect::new(8., 0., 8., 10.), Color::rgba(0.5, 0.5, 0.5, 1.));
        });
    }));
    let px = draw(&gpu, w as u32, h as u32, &canvas, Some(Color::BLACK));
    assert_drawn("fade multiply", &px, [0, 0, 0, 255], 100);
    for y in 0..h {
        let cov = ramp(y, 10., FADE_TOP, FADE_BOTTOM);
        // dst * (1 - cov * (1 - rgb))
        for (x, rgb) in [(3, 0.0f32), (12, 0.5)] {
            let k = 1.0 - cov * (1.0 - rgb);
            near(
                &format!("({x},{y}) cov {cov}"),
                at(&px, w, x, y),
                [240. * k, 120. * k, 60. * k, 255.],
                2.,
            );
        }
    }
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn mesh_fs_fade_scales_straight_alpha_meshes_by_the_ramp() {
    let gpu = gpu();
    let (w, h) = (16usize, 10usize);
    let white = Image::solid(Color::WHITE);
    let canvas = faded(|c| {
        let (v, i) = quad(Rect::new(0., 0., 8., 10.), [0.; 4], Color::WHITE);
        c.fill_triangles(&v, &i, Color::WHITE);
        let (v, i) = quad(Rect::new(8., 0., 8., 10.), [0., 0., 1., 1.], Color::WHITE);
        c.fill_textured_triangles(&white, &v, &i, Color::RED);
    });
    let px = draw(&gpu, w as u32, h as u32, &canvas, Some(Color::BLACK));
    assert_drawn("mesh fade", &px, [0, 0, 0, 255], 100);
    for y in 0..h {
        let cov = ramp(y, 10., FADE_TOP, FADE_BOTTOM);
        near(
            &format!("vertex colour y={y}"),
            at(&px, w, 3, y),
            [255. * cov, 255. * cov, 255. * cov, 255.],
            2.,
        );
        near(
            &format!("textured y={y}"),
            at(&px, w, 12, y),
            [255. * cov, 0., 0., 255.],
            2.,
        );
    }
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn mesh_fs_fade_multiply_darkens_the_destination_by_the_ramp() {
    let gpu = gpu();
    let (w, h) = (16usize, 10usize);
    let bg = rgba8(240, 120, 60, 255);
    let mut canvas = Canvas::new();
    canvas.fill_rect(Rect::new(0., 0., 16., 10.), bg);
    canvas.append(&faded(|c| {
        c.blended(BlendMode::Multiply, |c| {
            let (v, i) = quad(Rect::new(0., 0., 8., 10.), [0.; 4], Color::BLACK);
            c.fill_triangles(&v, &i, Color::WHITE);
            let (v, i) = quad(
                Rect::new(8., 0., 8., 10.),
                [0.; 4],
                Color::rgba(0.5, 0.5, 0.5, 1.),
            );
            c.fill_triangles(&v, &i, Color::WHITE);
        });
    }));
    let px = draw(&gpu, w as u32, h as u32, &canvas, Some(Color::BLACK));
    assert_drawn("mesh fade multiply", &px, [0, 0, 0, 255], 100);
    for y in 0..h {
        let cov = ramp(y, 10., FADE_TOP, FADE_BOTTOM);
        for (x, rgb) in [(3, 0.0f32), (12, 0.5)] {
            let k = 1.0 - cov * (1.0 - rgb);
            near(
                &format!("({x},{y}) cov {cov}"),
                at(&px, w, x, y),
                [240. * k, 120. * k, 60. * k, 255.],
                2.,
            );
        }
    }
}
