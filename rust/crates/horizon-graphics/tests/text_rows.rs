//! A row of text in several colours is drawn in two draws, and looks as if each piece had been drawn alone.
//! The second half draws on a real adapter, run with
//! `cargo test -p horizon-graphics --test text_rows -- --ignored`.
#![cfg(not(target_arch = "wasm32"))]

use glam::Vec2;
use horizon_graphics::{Canvas, Color, Font, Rect, TextSmoothing};

const INKS: [Color; 4] = [
    Color::rgb(0.95, 0.55, 0.25),
    Color::rgb(0.35, 0.75, 1.0),
    Color::rgb(0.9, 0.9, 0.92),
    Color::rgb(0.55, 0.85, 0.45),
];

/// Draws words after one another, each in another colour, `gap` apart.
fn words(canvas: &mut Canvas, font: &Font, at: Vec2, px: f32, gap: f32) {
    let density = canvas.text_density();
    let mut at = at;
    for (index, word) in "pub fn step_11(state: &mut State, W: f32) -> Result<f32, Error> { Ok(jfW) }"
        .split_inclusive([' ', '(', '<'])
        .enumerate()
    {
        let layout = font.layout(word, px);
        canvas.draw_text(font, &layout, at, px, density, INKS[index % INKS.len()]);
        at.x += layout.size.x + gap;
    }
}

fn canvas(density: f32) -> Canvas {
    Font::set_smoothing(TextSmoothing::Subpixel);
    let mut canvas = Canvas::new();
    canvas.set_pixel_scale(density);
    canvas
}

#[test]
fn a_row_of_many_colours_takes_two_draws() {
    let font = Font::mono();
    let mut alone = canvas(1.0);
    words(&mut alone, &font, Vec2::new(4., 4.), 14., 3.);
    let mut together = canvas(1.0);
    together.text_row(|canvas| words(canvas, &font, Vec2::new(4., 4.), 14., 3.));
    assert!(alone.batch_count() > 20, "{}", alone.batch_count());
    assert_eq!(together.batch_count(), 2);
    assert_eq!(together.quad_geometry().count(), alone.quad_geometry().count(), "every letter is still there");

    // The next text after a row is drawn on its own again, and a row in a row belongs to the outer one.
    words(&mut together, &font, Vec2::new(4., 40.), 14., 3.);
    assert_eq!(together.batch_count(), 2 + alone.batch_count());
    let mut nested = canvas(1.0);
    nested.text_row(|canvas| canvas.text_row(|canvas| words(canvas, &font, Vec2::new(4., 4.), 14., 3.)));
    assert_eq!(nested.batch_count(), 2);
}

#[test]
fn a_piece_that_reaches_into_the_one_before_is_drawn_after_it() {
    let font = Font::mono();
    let mut over = canvas(1.0);
    over.text_row(|canvas| {
        let density = canvas.text_density();
        let layout = font.layout("WW", 14.);
        for (index, ink) in INKS.iter().enumerate() {
            canvas.draw_text(&font, &layout, Vec2::new(4. + index as f32 * 5., 4.), 14., density, *ink);
        }
    });
    assert_eq!(over.batch_count(), 2 * INKS.len());
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn a_row_looks_like_its_pieces() {
    use horizon_graphics::{GraphicsDevice, Renderer2D};
    let gpu = pollster::block_on(GraphicsDevice::headless()).unwrap();
    let target = gpu.target(900, 260).unwrap();
    let mut renderer = Renderer2D::offscreen(&gpu);
    for (name, font) in [("mono", Font::mono()), ("inter", Font::inter())] {
        for density in [1.0, 1.25, 2.0] {
            // From pieces that lie over each other to pieces with room between them.
            for gap in [-6., -1.5, 0., 0.3, 2.] {
                let mut draw = |is_row: bool| {
                    let mut canvas = canvas(density);
                    canvas.fill_rect(Rect::new(0., 0., 900., 260.), Color::rgb(0.08, 0.09, 0.11));
                    for (line, px) in [11., 13., 14., 16.].into_iter().enumerate() {
                        let at = Vec2::new(4.3, 4.6 + line as f32 * 26.);
                        if is_row {
                            canvas.text_row(|canvas| words(canvas, &font, at, px, gap));
                        } else {
                            words(&mut canvas, &font, at, px, gap);
                        }
                    }
                    renderer.render(&target, &canvas, Some(Color::BLACK)).unwrap();
                    pollster::block_on(target.read_rgba(&gpu)).unwrap()
                };
                let (alone, together) = (draw(false), draw(true));
                let other = alone.iter().zip(&together).filter(|(a, b)| a != b).count();
                assert_eq!(other, 0, "{name}, density {density}, gap {gap}");
            }
        }
    }
}
