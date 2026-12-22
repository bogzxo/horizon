//! Port of `Horizon.Testing/Host/UnsupportedScene.cs`: what an example that cannot run on this platform shows
//! instead of itself, its name and why, in words. Esc or the strip get you out like from any other example. It is
//! here so a missing example is seen to be missing and never just is not in the list.

use horizon::prelude::*;
use horizon_graphics::Font;

use super::GalleryScene;

pub struct UnsupportedScene {
    name: &'static str,
    why: String,
}

impl UnsupportedScene {
    pub fn new(name: &'static str, why: impl Into<String>) -> Self {
        Self {
            name,
            why: why.into(),
        }
    }
}

impl GalleryScene for UnsupportedScene {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, _dt: f32, _ui_cache: bool) {
        ctx.request_redraw();
    }

    fn render_ui(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame, _ui_cache: bool) {
        let font = Font::ui();
        let card = Rect::new(
            ctx.viewport.x + ctx.viewport.width * 0.5 - 480.0,
            ctx.viewport.y + ctx.viewport.height * 0.5 - 110.0,
            960.0,
            220.0,
        );
        let canvas = &mut frame.ui_canvas;
        canvas.rounded_rect(card, 12.0, Color::rgba(0.09, 0.105, 0.14, 1.0));
        canvas.stroke_rect(card, 12.0, 1.0, Color::rgba(0.36, 0.56, 0.88, 0.85));
        let at = Vec2::new(card.x + 32.0, card.y + 28.0);
        let _ = canvas.text(
            &font,
            &format!("{} can't run here", self.name),
            at,
            26.0,
            Color::rgba(0.42, 0.68, 1.0, 1.0),
        );
        let _ = canvas.text(
            &font,
            &self.why,
            at + Vec2::new(0.0, 48.0),
            16.0,
            Color::WHITE,
        );
        let _ = canvas.text(
            &font,
            "Esc or Menu for the list, Page Up and Page Down for the examples either side.",
            at + Vec2::new(0.0, 150.0),
            13.0,
            Color::rgba(0.62, 0.68, 0.78, 1.0),
        );
    }
}
