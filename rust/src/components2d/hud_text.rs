//! Centered Y-up HUD text. Sizes are Inter cap heights in logical pixels.
use glam::Vec2;
use horizon_graphics::{Canvas, Color, DistanceFieldFont, FieldKind, Font, Rect};
use horizon_scene::{CaptureContext, Captured, Component, DrawContext};
use std::{
    cell::RefCell,
    sync::{Arc, Mutex, Weak},
};

const CAP: f32 = 0.727;
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HudTextStyle {
    pub size: f32,
    pub bold: bool,
    pub tracking: f32,
}
impl HudTextStyle {
    pub const TITLE: Self = Self::new(16., false, 0.01);
    pub const DISPLAY: Self = Self::new(22., true, 0.);
    pub const BODY: Self = Self::new(10.5, false, 0.);
    pub const STRONG: Self = Self::new(11., false, 0.025);
    pub const LABEL: Self = Self::new(9., false, 0.085);
    pub const FIGURES: Self = Self::new(13., false, 0.);
    pub const fn new(size: f32, bold: bool, tracking: f32) -> Self {
        Self {
            size,
            bold,
            tracking,
        }
    }
    fn valid(self, baseline: Vec2) -> bool {
        self.size > 0.
            && (self.size / CAP).is_finite()
            && self.tracking.is_finite()
            && baseline.is_finite()
    }
    pub fn at(self, scale: f32) -> Self {
        Self {
            size: self.size * scale,
            ..self
        }
    }
}

#[derive(Clone)]
struct Glyph {
    src: Rect,
    at: Vec2,
    size: Vec2,
    color: Color,
    bias: f32,
    spread: f32,
}
/// An immutable frame of text that can be painted repeatedly between updates.
#[derive(Clone)]
pub struct HudTextSnapshot {
    font: Arc<DistanceFieldFont>,
    glyphs: Vec<Glyph>,
}
impl HudTextSnapshot {
    pub fn render(&self, canvas: &mut Canvas, viewport: Rect) {
        paint(&self.font, &self.glyphs, canvas, viewport)
    }
}
fn paint(font: &DistanceFieldFont, glyphs: &[Glyph], canvas: &mut Canvas, viewport: Rect) {
    let center = viewport.center();
    canvas.blended(horizon_graphics::BlendMode::Alpha, |canvas| {
        for g in glyphs {
            let rect = Rect::from_min_size(center + Vec2::new(g.at.x, -g.at.y), g.size);
            canvas.sdf_sprite_with_bias(
                font.raw_field_image(),
                g.src,
                rect,
                g.color,
                g.spread,
                font.kind() == FieldKind::Msdf,
                g.bias,
            );
        }
    });
}
pub struct HudTextLayer {
    font: Arc<DistanceFieldFont>,
    pending: RefCell<Vec<Glyph>>,
}
impl HudTextLayer {
    pub fn new(font: Arc<DistanceFieldFont>) -> Self {
        Self {
            font,
            pending: RefCell::new(Vec::with_capacity(1024)),
        }
    }
    /// Share Inter while at least one scene or snapshot is using its texture.
    pub fn inter() -> Result<Self, horizon_graphics::ImageError> {
        static CACHE: Mutex<Weak<DistanceFieldFont>> = Mutex::new(Weak::new());
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(font) = cache.upgrade() {
            return Ok(Self::new(font));
        }
        let font = Arc::new(Font::inter().hud_distance_field()?);
        *cache = Arc::downgrade(&font);
        Ok(Self::new(font))
    }
    #[cfg(feature = "assets")]
    pub fn load(scope: &crate::assets2d::SceneAssets, path: &str) -> Result<Self, String> {
        let font = scope.font(path).map_err(|e| e.to_string())?;
        Ok(Self::new(Arc::new(
            font.hud_distance_field().map_err(|e| e.to_string())?,
        )))
    }
    pub fn measure(&self, text: &str, style: HudTextStyle) -> f32 {
        self.run(text, Vec2::ZERO, style, None, 1.)
    }
    pub fn draw(
        &self,
        text: &str,
        baseline: Vec2,
        style: HudTextStyle,
        color: Color,
        shadow: bool,
    ) -> f32 {
        if color.a <= 0.003 {
            return self.measure(text, style);
        }
        if shadow {
            let drop = (style.size / 11.).max(1.);
            self.run(
                text,
                baseline + Vec2::new(drop * 0.7, -drop),
                HudTextStyle {
                    bold: true,
                    ..style
                },
                Some(Color::rgba(0., 0., 0., 0.6 * color.a)),
                0.6,
            );
        }
        self.run(text, baseline, style, Some(color), 1.)
    }
    pub fn draw_figures(
        &self,
        text: &str,
        baseline: Vec2,
        style: HudTextStyle,
        color: Color,
        shadow: bool,
    ) -> f32 {
        if !style.valid(baseline) {
            return 0.;
        }
        let digit = self.measure("0", style);
        let mut width = 0.;
        for (index, c) in text.chars().enumerate() {
            if index > 0 {
                width += style.tracking * style.size / CAP;
            }
            let mut buf = [0; 4];
            let one = c.encode_utf8(&mut buf);
            let own = self.measure(one, style);
            let step = if c.is_ascii_digit() { digit } else { own };
            self.draw(
                one,
                baseline + Vec2::X * (width + (step - own) * 0.5),
                style,
                color,
                shadow,
            );
            width += step;
        }
        width
    }
    fn run(
        &self,
        text: &str,
        baseline: Vec2,
        style: HudTextStyle,
        color: Option<Color>,
        slope: f32,
    ) -> f32 {
        if !style.valid(baseline) {
            return 0.;
        }
        let f = &self.font;
        let em = style.size / CAP;
        let unit = f.scale_for_pixel_size(em);
        let grow = if style.bold {
            f.spread * 0.2 * unit
        } else {
            0.
        };
        let mut chars = text.chars().peekable();
        let mut pen = 0.;
        let mut buffer = self.pending.borrow_mut();
        let left = baseline.x.round_ties_even();
        let top = (baseline.y + f.base * unit).round_ties_even();
        while let Some(c) = chars.next() {
            let glyph = f.glyphs.get(&c);
            if let (Some(g), Some(color)) = (glyph, color)
                && g.size.min_element() > 0.
            {
                buffer.push(Glyph {
                    src: Rect::from_min_size(g.position, g.texel_size),
                    at: Vec2::new(
                        left + pen + g.offset.x * unit + grow * 0.5,
                        top - g.offset.y * unit,
                    ),
                    size: g.size * unit,
                    color,
                    bias: if style.bold { 0.1 } else { 0. },
                    spread: f.spread * g.texel_size.x / g.size.x * slope,
                });
            }
            pen += glyph
                .or_else(|| f.glyphs.get(&'n'))
                .map_or(em * 0.5, |g| g.x_advance * unit)
                + grow;
            if let Some(&next) = chars.peek() {
                pen += f.kerning_between(c, next) * unit + style.tracking * em;
            }
        }
        pen
    }
    pub fn capture(&self) -> HudTextSnapshot {
        HudTextSnapshot {
            font: self.font.clone(),
            glyphs: std::mem::take(&mut *self.pending.borrow_mut()),
        }
    }
    pub fn render(&self, canvas: &mut Canvas, viewport: Rect) {
        let mut pending = self.pending.borrow_mut();
        paint(&self.font, &pending, canvas, viewport);
        pending.clear();
    }
}
impl Component for HudTextLayer {
    fn draw(&self, ctx: &mut DrawContext<'_>) {
        if let Some(frame) = ctx.frame.downcast_mut::<crate::Frame>() {
            self.render(&mut frame.ui_canvas, frame.viewport);
        }
    }

    /// Keeps the text queued for the next draw without taking it, so the live draw still
    /// paints it. A held frame paints it again, into the UI canvas of the frame it is drawn
    /// into, as often as it is drawn.
    fn capture(&self, _: &CaptureContext<'_>) -> Option<Captured> {
        let glyphs = self.pending.borrow().clone();
        if glyphs.is_empty() {
            return None;
        }
        let held = HudTextSnapshot {
            font: self.font.clone(),
            glyphs,
        };
        Some(Captured::new(move |ctx| {
            if let Some(frame) = ctx.frame.downcast_mut::<crate::Frame>() {
                held.render(&mut frame.ui_canvas, frame.viewport);
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_figures_capture_and_one_shot_flush() {
        let layer = HudTextLayer::inter().unwrap();
        let style = HudTextStyle::FIGURES;
        let label = HudTextStyle::LABEL;
        assert_eq!(
            layer.measure("AV", label.at(2.)),
            2. * layer.measure("AV", label)
        );
        assert_eq!(layer.measure("AV", label.at(0.)), 0.);
        assert_eq!(
            layer.draw_figures(
                "11",
                Vec2::ZERO,
                HudTextStyle {
                    tracking: f32::NAN,
                    ..style
                },
                Color::WHITE,
                false
            ),
            0.
        );
        assert!(layer.capture().glyphs.is_empty());
        let figures = |text| layer.draw_figures(text, Vec2::ZERO, style, Color::WHITE, false);
        assert_eq!(figures("11:11"), figures("88:88"));
        let snapshot = layer.capture();
        let mut canvas = Canvas::new();
        let viewport = Rect::new(0., 0., 800., 600.);
        layer.render(&mut canvas, viewport);
        assert!(canvas.is_empty());
        snapshot.render(&mut canvas, viewport);
        assert_eq!(canvas.len(), 10);
        assert_eq!(canvas.batch_count(), 1);
        let width = layer.draw("Title", Vec2::ZERO, HudTextStyle::TITLE, Color::WHITE, true);
        assert_eq!(width, layer.measure("Title", HudTextStyle::TITLE));
        layer.render(&mut canvas, viewport);
        layer.render(&mut canvas, viewport);
        assert_eq!(canvas.len(), 20);
    }
}
