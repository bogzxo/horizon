use glam::{Affine2, Vec2};

use crate::core::Color;
use crate::graphics::{BlendMode, Font, TextOptions};
use crate::graphics::TextLayout;
use crate::scene::{CaptureContext, Captured, Component, DrawContext};
use std::sync::Arc;

use super::{Render2D, frame_info, render_settings, sort_key, submit_paint};

/// Draws a block of text at its entity, the Rust side of `Text2DComponent`.
///
/// The text is anchored by the `origin` of the entity's transform, the centre by default, so it
/// is centred on the entity unless the origin says otherwise. Alignment inside the block is
/// the `align` of [`options`](Self::options), and a `max_width` there wraps it.
///
/// `size` is the height of the font in world units, the same units the entity's scale
/// multiplies. The layout is cached by the font, so text that does not change is laid out once.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Text2D {
    pub text: String,
    pub font: Font,
    /// Font size in world units.
    pub size: f32,
    pub color: Color,
    pub options: TextOptions,
    /// Sorting layer, lower draws first. Only has an effect in sorted drawing.
    pub layer: i32,
    pub order: i32,
    pub y_sort: bool,
    pub blend: BlendMode,
    /// Shifts the text along the entity's own axes. +Y is up in a Y up world.
    pub offset: Vec2,
    pub visible: bool,
}

impl Text2D {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            font: Font::inter(),
            size: 16.0,
            color: Color::WHITE,
            options: TextOptions::default(),
            layer: 0,
            order: 0,
            y_sort: false,
            blend: BlendMode::Alpha,
            offset: Vec2::ZERO,
            visible: true,
        }
    }

    pub fn font(mut self, font: Font) -> Self {
        self.font = font;
        self
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    pub fn options(mut self, options: TextOptions) -> Self {
        self.options = options;
        self
    }

    pub fn layer(mut self, layer: i32) -> Self {
        self.layer = layer;
        self
    }

    pub fn order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    pub fn y_sorted(mut self) -> Self {
        self.y_sort = true;
        self
    }

    pub fn offset(mut self, offset: Vec2) -> Self {
        self.offset = offset;
        self
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
    }
}

/// Text laid out and ready to paint at a pose, what [`Text2D`] draws and what it keeps for a
/// held frame. The layout is shared, not copied.
#[derive(Clone)]
struct Shaped {
    layout: Arc<TextLayout>,
    font: Font,
    size: f32,
    color: Color,
    blend: BlendMode,
    offset: Vec2,
    layer: i32,
    order: i32,
    y_sort: bool,
}

impl Text2D {
    fn shaped(&self) -> Option<Shaped> {
        if !self.visible || self.text.is_empty() || self.color.a <= 0.0 {
            return None;
        }
        let layout = self
            .font
            .layout_shared(&self.text, self.size, &self.options);
        if layout.glyphs.is_empty() {
            return None;
        }
        Some(Shaped {
            layout,
            font: self.font.clone(),
            size: self.size,
            color: self.color,
            blend: self.blend,
            offset: self.offset,
            layer: self.layer,
            order: self.order,
            y_sort: self.y_sort,
        })
    }
}

impl Component for Text2D {
    fn draw(&self, ctx: &mut DrawContext<'_>) {
        if let Some(shaped) = self.shaped() {
            shaped.paint(ctx, render_settings(ctx));
        }
    }

    /// Keeps the laid out text, with the layout of the world, for a held frame.
    fn capture(&self, ctx: &CaptureContext<'_>) -> Option<Captured> {
        let shaped = self.shaped()?;
        let render = ctx.resources.get::<Render2D>().copied().unwrap_or_default();
        Some(Captured::new(move |ctx| shaped.paint(ctx, render)))
    }
}

impl Shaped {
    fn paint(&self, ctx: &mut DrawContext<'_>, render: Render2D) {
        let layout = Arc::clone(&self.layout);
        let info = frame_info(&*ctx.frame);
        let transform = ctx.transform;

        let mut matrix = transform.affine() * Affine2::from_translation(self.offset);
        if render.y_up {
            matrix *= Affine2::from_scale(Vec2::new(1.0, -1.0));
        }
        let at = -transform.origin.factor() * layout.size;
        // Glyphs are rasterized for the pixels they end up covering, so the density follows
        // the screen and how much the entity scales the text. The camera's zoom is not known here.
        let scale = transform.scale.abs().max_element();
        let density = info.scale_factor * render.text_density.max(0.0) * scale;

        let key = sort_key(self.layer, self.order, self.y_sort, &transform, render);
        let font = self.font.clone();
        let (size, color, blend) = (self.size, self.color, self.blend);
        submit_paint(ctx, key, move |canvas| {
            canvas.blended(blend, |canvas| {
                canvas.transformed(matrix, |canvas| {
                    canvas.draw_text(&font, &layout, at, size, density, color);
                })
            });
        });
    }
}
