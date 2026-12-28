//! Retained 2D drawing. A [`DrawList`] records the calls of a drawing surface, not the
//! quads they produce, so one recording can be replayed any number of times into a
//! [`Canvas`] or into another list under a different transform, clip, blend mode, tint,
//! opacity or pixel density. Culling, batching and glyph lookup happen again at replay,
//! so nothing recorded goes stale when the glyph atlas replaces a page.
//!
//! [`Draw2D`] is the drawing vocabulary both [`Canvas`] and [`DrawList`] speak, write
//! painting code against it to be able to paint directly or to record.

use crate::font::{Font, TextLayout, TextOptions};
use crate::{BlendMode, Canvas, Color, GpuLayer, Image, Insets, Rect};
use glam::{Affine2, Vec2};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    mem::size_of,
    ops::Range,
    sync::Arc,
};

/// A number that tells images apart for as long as any handle of the image is alive, the
/// same for every clone of it. For keys of things that were drawn with an image.
pub fn image_identity(image: &Image) -> usize {
    image.key()
}

/// The drawing operations shared by [`Canvas`] and [`DrawList`]. Coordinates are in the
/// current transform's space. Scopes restore what they changed when their callback returns.
pub trait Draw2D {
    fn transformed(&mut self, matrix: Affine2, draw: impl FnOnce(&mut Self));
    fn blended(&mut self, mode: BlendMode, draw: impl FnOnce(&mut Self));
    /// Nothing is drawn, and the callback is not called, when the clip comes out empty.
    fn clipped(&mut self, rect: Rect, draw: impl FnOnce(&mut Self));
    /// Clip paint to a rounded rectangle. Custom targets without stencil support fall back
    /// to the rectangular bounds. As with Canvas::masked, use this in paint, not mask geometry.
    fn rounded_clip(&mut self, rect: Rect, _radius: f32, draw: impl FnOnce(&mut Self))
    where
        Self: Sized,
    {
        self.clipped(rect, draw)
    }

    fn rounded_rect(&mut self, rect: Rect, radius: f32, color: Color);
    fn fill_rect(&mut self, rect: Rect, color: Color) {
        self.rounded_rect(rect, 0., color)
    }
    fn stroke_rect(&mut self, rect: Rect, radius: f32, thickness: f32, color: Color);
    fn gradient(&mut self, rect: Rect, radius: f32, start: Color, end: Color, horizontal: bool);
    fn shadow(&mut self, rect: Rect, radius: f32, blur: f32, color: Color);
    fn circle(&mut self, center: Vec2, radius: f32, color: Color);
    /// The outline of a circle, half of the line on each side of it.
    fn stroke_circle(&mut self, center: Vec2, radius: f32, width: f32, color: Color) {
        const SEGMENTS: usize = 64;
        if radius > 0. && width > 0. {
            let step = std::f32::consts::TAU / SEGMENTS as f32;
            let points: [Vec2; SEGMENTS] = std::array::from_fn(|i| center + Vec2::from_angle(i as f32 * step) * radius);
            self.stroke_polyline(&points, width, color, true);
        }
    }
    fn line(&mut self, from: Vec2, to: Vec2, width: f32, color: Color);
    fn polyline(&mut self, points: &[Vec2], width: f32, color: Color) {
        self.stroke_polyline(points, width, color, false)
    }
    fn stroke_polyline(&mut self, points: &[Vec2], width: f32, color: Color, closed: bool);
    fn image(&mut self, image: &Image, rect: Rect, tint: Color);
    /// A picture that was rendered on the GPU, see [`Canvas::gpu_layer`]. Custom targets that have no
    /// place for one leave it out.
    fn gpu_layer(&mut self, _layer: GpuLayer, _rect: Rect) {}
    fn sprite(&mut self, image: &Image, source: Rect, rect: Rect, tint: Color);
    fn nine_slice(&mut self, image: &Image, source: Rect, rect: Rect, border: Insets, tint: Color);
    fn fill_triangle(&mut self, a: Vec2, b: Vec2, c: Vec2, color: Color);
    #[allow(clippy::too_many_arguments)]
    fn fill_triangle_gradient(
        &mut self,
        a: Vec2,
        ca: Color,
        b: Vec2,
        cb: Color,
        c: Vec2,
        cc: Color,
    );
    fn fill_polygon(&mut self, points: &[Vec2], color: Color);
    fn fill_convex_polygon(&mut self, points: &[Vec2], color: Color);
    fn fill_sector(&mut self, center: Vec2, radius: f32, start: f32, end: f32, color: Color);
    fn fill_wedge(&mut self, center: Vec2, radius: f32, start: f32, end: f32, color: Color) {
        self.fill_sector(center, radius, start, end, color)
    }

    /// Paint shaped text from its top left. Returns the logical layout size.
    fn text(&mut self, font: &Font, text: &str, at: Vec2, px: f32, color: Color) -> Vec2 {
        self.text_with(font, text, at, px, &TextOptions::default(), color)
    }
    fn text_with(
        &mut self,
        font: &Font,
        text: &str,
        at: Vec2,
        px: f32,
        options: &TextOptions,
        color: Color,
    ) -> Vec2 {
        let layout = font.layout_shared(text, px, options);
        self.draw_shared_text(font, &layout, at, px, 1., color);
        layout.size
    }
    fn draw_text(
        &mut self,
        font: &Font,
        layout: &TextLayout,
        at: Vec2,
        px: f32,
        density: f32,
        color: Color,
    );
    /// Like [`Draw2D::draw_text`] for a layout that is already shared, a recording keeps it
    /// without copying.
    fn draw_shared_text(
        &mut self,
        font: &Font,
        layout: &Arc<TextLayout>,
        at: Vec2,
        px: f32,
        density: f32,
        color: Color,
    ) {
        self.draw_text(font, layout, at, px, density, color)
    }
    /// Fill the boxes of a selected byte range of a layout drawn at a position.
    fn draw_selection(&mut self, layout: &TextLayout, range: Range<usize>, at: Vec2, color: Color) {
        for r in layout.selection_rects(range) {
            self.fill_rect(Rect::new(r.x + at.x, r.y + at.y, r.width, r.height), color);
        }
    }

    /// A soft round pool of light: `color` out to `solid` from the center, then fading, eased
    /// so there is no line where it starts, to nothing `fade` further out. Only the alpha
    /// changes, so a pool over a dark field stays the color it is. It is a mesh of eight rings
    /// of triangles, so its cost does not depend on how big it is.
    fn soft_disc(&mut self, center: Vec2, solid: f32, fade: f32, color: Color) {
        const RINGS: usize = 8;
        const MOST_SEGMENTS: usize = 96;
        let solid = if solid.is_finite() { solid.max(0.) } else { 0. };
        if !(fade.is_finite() && fade > 0. && color.a > 0. && center.is_finite()) {
            return;
        }
        let outer = solid + fade;
        let segments = ((outer.sqrt() * 3.).ceil() as usize).clamp(24, MOST_SEGMENTS);
        let mut unit = [Vec2::ZERO; MOST_SEGMENTS + 1];
        for (i, u) in unit.iter_mut().enumerate().take(segments + 1) {
            let angle = std::f32::consts::TAU * i as f32 / segments as f32;
            *u = Vec2::new(angle.cos(), angle.sin());
        }
        let radius = |k: usize| solid + fade * k as f32 / RINGS as f32;
        let tint = |k: usize| {
            let t = 1. - k as f32 / RINGS as f32;
            color.with_alpha(color.a * t * t * (3. - 2. * t))
        };
        // The middle, flat up to the solid radius or fading from the very center.
        let first = if solid > 0. { 0 } else { 1 };
        for i in 0..segments {
            let (a, b) = (
                center + unit[i] * radius(first),
                center + unit[i + 1] * radius(first),
            );
            if solid > 0. {
                self.fill_triangle(center, a, b, color);
            } else {
                self.fill_triangle_gradient(center, tint(0), a, tint(1), b, tint(1));
            }
        }
        for k in first..RINGS {
            let (near, far) = (radius(k), radius(k + 1));
            let (c0, c1) = (tint(k), tint(k + 1));
            for i in 0..segments {
                let (a0, a1) = (center + unit[i] * near, center + unit[i + 1] * near);
                let (b0, b1) = (center + unit[i] * far, center + unit[i + 1] * far);
                self.fill_triangle_gradient(a0, c0, b0, c1, a1, c0);
                self.fill_triangle_gradient(a1, c0, b0, c1, b1, c1);
            }
        }
    }

    /// A circular outline of a thickness, its middle line on `radius`, the way a ripple is
    /// drawn.
    fn ring(&mut self, center: Vec2, radius: f32, thickness: f32, color: Color) {
        if !(radius > 0. && thickness > 0.) {
            return;
        }
        let rect = Rect::from_min_size(center - Vec2::splat(radius), Vec2::splat(radius * 2.));
        self.stroke_rect(rect, radius, thickness, color);
    }
}

impl Draw2D for Canvas {
    fn transformed(&mut self, matrix: Affine2, draw: impl FnOnce(&mut Self)) {
        Canvas::transformed(self, matrix, draw)
    }
    fn blended(&mut self, mode: BlendMode, draw: impl FnOnce(&mut Self)) {
        Canvas::blended(self, mode, draw)
    }
    fn clipped(&mut self, rect: Rect, draw: impl FnOnce(&mut Self)) {
        Canvas::clipped(self, rect, draw)
    }
    fn rounded_clip(&mut self, rect: Rect, radius: f32, draw: impl FnOnce(&mut Self)) {
        if rect.is_empty() {
            return;
        }
        if radius > 0.0 {
            self.masked(|mask| mask.rounded_rect(rect, radius, Color::WHITE), draw)
        } else {
            self.clipped(rect, draw)
        }
    }
    fn rounded_rect(&mut self, rect: Rect, radius: f32, color: Color) {
        Canvas::rounded_rect(self, rect, radius, color)
    }
    fn stroke_rect(&mut self, rect: Rect, radius: f32, thickness: f32, color: Color) {
        Canvas::stroke_rect(self, rect, radius, thickness, color)
    }
    fn gradient(&mut self, rect: Rect, radius: f32, start: Color, end: Color, horizontal: bool) {
        Canvas::gradient(self, rect, radius, start, end, horizontal)
    }
    fn shadow(&mut self, rect: Rect, radius: f32, blur: f32, color: Color) {
        Canvas::shadow(self, rect, radius, blur, color)
    }
    fn circle(&mut self, center: Vec2, radius: f32, color: Color) {
        Canvas::circle(self, center, radius, color)
    }
    fn stroke_circle(&mut self, center: Vec2, radius: f32, width: f32, color: Color) {
        Canvas::stroke_circle(self, center, radius, width, color)
    }
    fn line(&mut self, from: Vec2, to: Vec2, width: f32, color: Color) {
        Canvas::line(self, from, to, width, color)
    }
    fn stroke_polyline(&mut self, points: &[Vec2], width: f32, color: Color, closed: bool) {
        Canvas::stroke_polyline(self, points, width, color, closed)
    }
    fn image(&mut self, image: &Image, rect: Rect, tint: Color) {
        Canvas::image(self, image, rect, tint)
    }
    fn gpu_layer(&mut self, layer: GpuLayer, rect: Rect) {
        Canvas::gpu_layer(self, layer, rect)
    }
    fn sprite(&mut self, image: &Image, source: Rect, rect: Rect, tint: Color) {
        Canvas::sprite(self, image, source, rect, tint)
    }
    fn nine_slice(&mut self, image: &Image, source: Rect, rect: Rect, border: Insets, tint: Color) {
        Canvas::nine_slice(self, image, source, rect, border, tint)
    }
    fn fill_triangle(&mut self, a: Vec2, b: Vec2, c: Vec2, color: Color) {
        Canvas::fill_triangle(self, a, b, c, color)
    }
    fn fill_triangle_gradient(
        &mut self,
        a: Vec2,
        ca: Color,
        b: Vec2,
        cb: Color,
        c: Vec2,
        cc: Color,
    ) {
        Canvas::fill_triangle_gradient(self, a, ca, b, cb, c, cc)
    }
    fn fill_polygon(&mut self, points: &[Vec2], color: Color) {
        Canvas::fill_polygon(self, points, color)
    }
    fn fill_convex_polygon(&mut self, points: &[Vec2], color: Color) {
        Canvas::fill_convex_polygon(self, points, color)
    }
    fn fill_sector(&mut self, center: Vec2, radius: f32, start: f32, end: f32, color: Color) {
        Canvas::fill_sector(self, center, radius, start, end, color)
    }
    fn text(&mut self, font: &Font, text: &str, at: Vec2, px: f32, color: Color) -> Vec2 {
        Canvas::text(self, font, text, at, px, color)
    }
    fn text_with(
        &mut self,
        font: &Font,
        text: &str,
        at: Vec2,
        px: f32,
        options: &TextOptions,
        color: Color,
    ) -> Vec2 {
        Canvas::text_with(self, font, text, at, px, options, color)
    }
    fn draw_text(
        &mut self,
        font: &Font,
        layout: &TextLayout,
        at: Vec2,
        px: f32,
        density: f32,
        color: Color,
    ) {
        Canvas::draw_text(self, font, layout, at, px, density, color)
    }
}

impl Canvas {
    /// Paint a recorded list here, see [`DrawList::replay`].
    pub fn replay(&mut self, list: &DrawList, replay: &Replay) {
        list.replay(self, replay);
    }
    /// Append a baked list at its original coordinates, ignoring the current transform.
    /// A vertical fade scope also intersects its visible clip with the baked clips.
    /// Outside that scope the baked clips are used as recorded. See [`DrawList::bake`].
    pub fn append_baked(&mut self, baked: &Baked) {
        self.append(&baked.0);
    }
}

/// A list already turned into the quads and meshes it draws at the root of a canvas, with
/// no transform, clip or tint. Appending it is a copy, much cheaper than a replay, but it
/// can only be drawn where it was baked. It holds the glyph atlas pages it uses, so keep it
/// only while it is used.
#[derive(Clone, Debug)]
pub struct Baked(Canvas);
impl Baked {
    /// Memory held, in bytes.
    pub fn byte_size(&self) -> usize {
        use crate::canvas::{Batch, MeshVertex, Quad};
        self.0.quads.capacity() * size_of::<Quad>()
            + self.0.mesh_vertices.capacity() * size_of::<MeshVertex>()
            + self.0.batches.capacity() * size_of::<Batch>()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// How a recording is played back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Replay {
    /// Applied outside everything recorded, a translation to move the list.
    pub transform: Affine2,
    /// Multiplies every color.
    pub tint: Color,
    /// Multiplies the alpha of every color, and all of a color that is recorded to be blended
    /// premultiplied. Primitives that overlap blend one by one, as they do when drawn directly.
    pub opacity: f32,
    /// Replaces the pixel density text was recorded at.
    pub density: Option<f32>,
}
impl Default for Replay {
    fn default() -> Self {
        Self {
            transform: Affine2::IDENTITY,
            tint: Color::WHITE,
            opacity: 1.,
            density: None,
        }
    }
}
impl Replay {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn translated(offset: Vec2) -> Self {
        Self::default().transform(Affine2::from_translation(offset))
    }
    pub fn transform(mut self, transform: Affine2) -> Self {
        self.transform = transform;
        self
    }
    pub fn tint(mut self, tint: Color) -> Self {
        self.tint = tint;
        self
    }
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }
    pub fn density(mut self, density: f32) -> Self {
        self.density = Some(density);
        self
    }
}

/// How the operations of one scope are played back.
#[derive(Clone, Copy)]
struct Paint<'a> {
    replay: &'a Replay,
    premultiplied: bool,
}
impl Paint<'_> {
    fn paints(&self, c: Color) -> Color {
        let Replay { tint, opacity, .. } = *self.replay;
        if tint == Color::WHITE && opacity == 1. {
            return c;
        }
        // A premultiplied color has its alpha in it, so what fades fades as a whole.
        let alpha = tint.a * opacity;
        let whole = if self.premultiplied { alpha } else { 1. };
        Color::rgba(
            c.r * tint.r * whole,
            c.g * tint.g * whole,
            c.b * tint.b * whole,
            c.a * alpha,
        )
    }
}

#[derive(Clone, Copy, Debug)]
enum Scope {
    Transform(Affine2),
    Clip(Rect),
    RoundedClip(Rect, f32),
    Blend(BlendMode),
}

#[derive(Clone)]
enum Op {
    /// The operations after it up to `end` run inside the scope.
    Scope {
        scope: Scope,
        end: u32,
    },
    Rounded {
        rect: Rect,
        radius: f32,
        color: Color,
    },
    Stroke {
        rect: Rect,
        radius: f32,
        thickness: f32,
        color: Color,
    },
    Gradient {
        rect: Rect,
        radius: f32,
        start: Color,
        end: Color,
        horizontal: bool,
    },
    Shadow {
        rect: Rect,
        radius: f32,
        blur: f32,
        color: Color,
    },
    Circle {
        center: Vec2,
        radius: f32,
        color: Color,
    },
    StrokeCircle {
        center: Vec2,
        radius: f32,
        width: f32,
        color: Color,
    },
    Line {
        from: Vec2,
        to: Vec2,
        width: f32,
        color: Color,
    },
    Polyline {
        points: Range<u32>,
        width: f32,
        color: Color,
        closed: bool,
    },
    Image {
        image: Image,
        rect: Rect,
        tint: Color,
    },
    Sprite {
        image: Image,
        source: Rect,
        rect: Rect,
        tint: Color,
    },
    NineSlice {
        image: Image,
        source: Rect,
        rect: Rect,
        border: Insets,
        tint: Color,
    },
    Triangle {
        a: Vec2,
        b: Vec2,
        c: Vec2,
        color: Color,
    },
    TriangleGradient {
        a: Vec2,
        ca: Color,
        b: Vec2,
        cb: Color,
        c: Vec2,
        cc: Color,
    },
    Polygon {
        points: Range<u32>,
        color: Color,
    },
    ConvexPolygon {
        points: Range<u32>,
        color: Color,
    },
    Sector {
        center: Vec2,
        radius: f32,
        start: f32,
        end: f32,
        color: Color,
    },
    Text {
        font: Font,
        layout: Arc<TextLayout>,
        at: Vec2,
        px: f32,
        density: f32,
        color: Color,
    },
    GpuLayer {
        layer: GpuLayer,
        rect: Rect,
    },
}

/// A recorded sequence of drawing calls. Cloning copies the calls, images, fonts and text
/// layouts are shared.
#[derive(Clone, Default)]
pub struct DrawList {
    ops: Vec<Op>,
    points: Vec<Vec2>,
}

impl std::fmt::Debug for DrawList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DrawList")
            .field("ops", &self.ops.len())
            .field("points", &self.points.len())
            .finish()
    }
}

impl DrawList {
    pub fn new() -> Self {
        Self::default()
    }
    /// Record whatever a callback draws.
    pub fn record(draw: impl FnOnce(&mut DrawList)) -> Self {
        let mut list = Self::new();
        draw(&mut list);
        list
    }
    /// Forget the recording but keep the memory, to record again.
    pub fn clear(&mut self) {
        self.ops.clear();
        self.points.clear();
    }
    /// How many operations were recorded, a scope counts as one with what is inside it.
    pub fn len(&self) -> usize {
        self.ops.len()
    }
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }
    /// The images the recording draws, one entry per use. A widget that swaps an image for
    /// another should record again, see `PaintContext::image` in horizon-ui.
    pub fn images(&self) -> impl Iterator<Item = &Image> {
        self.ops.iter().filter_map(|op| match op {
            Op::Image { image, .. } | Op::Sprite { image, .. } | Op::NineSlice { image, .. } => {
                Some(image)
            }
            _ => None,
        })
    }
    /// Memory this list holds, in bytes, not counting the images, fonts and layouts it shares.
    pub fn byte_size(&self) -> usize {
        self.ops.capacity() * size_of::<Op>() + self.points.capacity() * size_of::<Vec2>()
    }
    /// Give back memory held beyond what the recording uses, if it is more than a limit.
    pub fn shrink_to_budget(&mut self, bytes: usize) {
        if self.byte_size() > bytes {
            self.ops.shrink_to_fit();
            self.points.shrink_to_fit();
        }
    }

    fn push(&mut self, op: Op) {
        self.ops.push(op);
    }
    fn pool(&mut self, points: &[Vec2]) -> Range<u32> {
        let start = self.points.len() as u32;
        self.points.extend_from_slice(points);
        start..self.points.len() as u32
    }
    fn scope(&mut self, scope: Scope, draw: impl FnOnce(&mut Self)) {
        let at = self.ops.len();
        self.ops.push(Op::Scope { scope, end: 0 });
        draw(self);
        if self.ops.len() == at + 1 {
            // Nothing was drawn inside, there is nothing to replay.
            self.ops.pop();
            return;
        }
        let end = self.ops.len() as u32;
        if let Op::Scope { end: e, .. } = &mut self.ops[at] {
            *e = end;
        }
    }

    /// Paint the list into a canvas or another list. What is replayed goes through the
    /// target's own drawing calls, so the target's current transform, clip and blend mode
    /// apply and primitives outside the clip are dropped there.
    pub fn replay<D: Draw2D>(&self, target: &mut D, replay: &Replay) {
        let paint = Paint { replay, premultiplied: false };
        if replay.transform == Affine2::IDENTITY {
            self.run(target, paint, 0..self.ops.len());
        } else {
            target.transformed(replay.transform, |t| self.run(t, paint, 0..self.ops.len()));
        }
    }

    /// Turn the list into what it draws at the root of a canvas, see [`Baked`].
    pub fn bake(&self) -> Baked {
        let mut canvas = Canvas::new();
        self.replay(&mut canvas, &Replay::default());
        Baked(canvas)
    }

    fn run<D: Draw2D>(&self, t: &mut D, r: Paint<'_>, range: Range<usize>) {
        let mut i = range.start;
        while i < range.end {
            if let Op::Scope { scope, end } = &self.ops[i] {
                let end = (*end as usize).clamp(i + 1, range.end);
                let body = i + 1..end;
                match *scope {
                    Scope::Transform(m) => t.transformed(m, |t| self.run(t, r, body)),
                    Scope::RoundedClip(rect, radius) => {
                        t.rounded_clip(rect, radius, |t| self.run(t, r, body))
                    }
                    Scope::Clip(rect) => t.clipped(rect, |t| self.run(t, r, body)),
                    Scope::Blend(mode) => {
                        let r = Paint { premultiplied: mode == BlendMode::Premultiplied, ..r };
                        t.blended(mode, |t| self.run(t, r, body))
                    }
                }
                i = end;
                continue;
            }
            self.draw_op(t, r, &self.ops[i]);
            i += 1;
        }
    }

    fn draw_op<D: Draw2D>(&self, t: &mut D, r: Paint<'_>, op: &Op) {
        match op {
            Op::Scope { .. } => {}
            Op::Rounded {
                rect,
                radius,
                color,
            } => t.rounded_rect(*rect, *radius, r.paints(*color)),
            Op::Stroke {
                rect,
                radius,
                thickness,
                color,
            } => t.stroke_rect(*rect, *radius, *thickness, r.paints(*color)),
            Op::Gradient {
                rect,
                radius,
                start,
                end,
                horizontal,
            } => t.gradient(
                *rect,
                *radius,
                r.paints(*start),
                r.paints(*end),
                *horizontal,
            ),
            Op::Shadow {
                rect,
                radius,
                blur,
                color,
            } => t.shadow(*rect, *radius, *blur, r.paints(*color)),
            Op::Circle {
                center,
                radius,
                color,
            } => t.circle(*center, *radius, r.paints(*color)),
            Op::StrokeCircle {
                center,
                radius,
                width,
                color,
            } => t.stroke_circle(*center, *radius, *width, r.paints(*color)),
            Op::Line {
                from,
                to,
                width,
                color,
            } => t.line(*from, *to, *width, r.paints(*color)),
            Op::Polyline {
                points,
                width,
                color,
                closed,
            } => t.stroke_polyline(self.span(points), *width, r.paints(*color), *closed),
            Op::Image { image, rect, tint } => t.image(image, *rect, r.paints(*tint)),
            Op::Sprite {
                image,
                source,
                rect,
                tint,
            } => t.sprite(image, *source, *rect, r.paints(*tint)),
            Op::NineSlice {
                image,
                source,
                rect,
                border,
                tint,
            } => t.nine_slice(image, *source, *rect, *border, r.paints(*tint)),
            Op::Triangle { a, b, c, color } => t.fill_triangle(*a, *b, *c, r.paints(*color)),
            Op::TriangleGradient {
                a,
                ca,
                b,
                cb,
                c,
                cc,
            } => t.fill_triangle_gradient(*a, r.paints(*ca), *b, r.paints(*cb), *c, r.paints(*cc)),
            Op::Polygon { points, color } => t.fill_polygon(self.span(points), r.paints(*color)),
            Op::ConvexPolygon { points, color } => {
                t.fill_convex_polygon(self.span(points), r.paints(*color))
            }
            Op::Sector {
                center,
                radius,
                start,
                end,
                color,
            } => t.fill_sector(*center, *radius, *start, *end, r.paints(*color)),
            Op::Text {
                font,
                layout,
                at,
                px,
                density,
                color,
            } => t.draw_shared_text(
                font,
                layout,
                *at,
                *px,
                r.replay.density.unwrap_or(*density),
                r.paints(*color),
            ),
            // It is never blended, so a tint and an opacity do not apply.
            Op::GpuLayer { layer, rect } => t.gpu_layer(*layer, *rect),
        }
    }
    fn span(&self, range: &Range<u32>) -> &[Vec2] {
        &self.points[range.start as usize..range.end as usize]
    }

    /// A number that is the same for two lists that draw the same things.
    pub fn fingerprint(&self) -> u64 {
        let mut h = DefaultHasher::new();
        for op in &self.ops {
            self.hash_op(op, &mut h);
        }
        h.finish()
    }
    /// The index of the first operation that differs from another list's, if any, for
    /// finding a revision that leaves something out.
    pub fn first_difference(&self, other: &DrawList) -> Option<usize> {
        let n = self.ops.len().min(other.ops.len());
        for i in 0..n {
            let (mut a, mut b) = (DefaultHasher::new(), DefaultHasher::new());
            self.hash_op(&self.ops[i], &mut a);
            other.hash_op(&other.ops[i], &mut b);
            if a.finish() != b.finish() {
                return Some(i);
            }
        }
        (self.ops.len() != other.ops.len()).then_some(n)
    }

    fn hash_op(&self, op: &Op, h: &mut DefaultHasher) {
        fn f(h: &mut DefaultHasher, values: &[f32]) {
            for v in values {
                v.to_bits().hash(h);
            }
        }
        fn rect(h: &mut DefaultHasher, r: &Rect) {
            f(h, &[r.x, r.y, r.width, r.height]);
        }
        fn color(h: &mut DefaultHasher, c: &Color) {
            f(h, &[c.r, c.g, c.b, c.a]);
        }
        fn v2(h: &mut DefaultHasher, v: &Vec2) {
            f(h, &[v.x, v.y]);
        }
        std::mem::discriminant(op).hash(h);
        match op {
            Op::Scope { scope, end } => {
                end.hash(h);
                match scope {
                    Scope::Transform(m) => f(h, &m.to_cols_array()),
                    Scope::RoundedClip(r, radius) => {
                        rect(h, r);
                        f(h, &[*radius]);
                    }
                    Scope::Clip(r) => rect(h, r),
                    Scope::Blend(b) => b.hash(h),
                }
            }
            Op::Rounded {
                rect: r,
                radius,
                color: c,
            } => {
                rect(h, r);
                f(h, &[*radius]);
                color(h, c);
            }
            Op::Stroke {
                rect: r,
                radius,
                thickness,
                color: c,
            } => {
                rect(h, r);
                f(h, &[*radius, *thickness]);
                color(h, c);
            }
            Op::Gradient {
                rect: r,
                radius,
                start,
                end,
                horizontal,
            } => {
                rect(h, r);
                f(h, &[*radius]);
                color(h, start);
                color(h, end);
                horizontal.hash(h);
            }
            Op::Shadow {
                rect: r,
                radius,
                blur,
                color: c,
            } => {
                rect(h, r);
                f(h, &[*radius, *blur]);
                color(h, c);
            }
            Op::Circle {
                center,
                radius,
                color: c,
            } => {
                v2(h, center);
                f(h, &[*radius]);
                color(h, c);
            }
            Op::StrokeCircle {
                center,
                radius,
                width,
                color: c,
            } => {
                v2(h, center);
                f(h, &[*radius, *width]);
                color(h, c);
            }
            Op::Line {
                from,
                to,
                width,
                color: c,
            } => {
                v2(h, from);
                v2(h, to);
                f(h, &[*width]);
                color(h, c);
            }
            Op::Polyline {
                points,
                width,
                color: c,
                closed,
            } => {
                self.span(points).iter().for_each(|p| v2(h, p));
                f(h, &[*width]);
                color(h, c);
                closed.hash(h);
            }
            Op::Image {
                image,
                rect: r,
                tint,
            } => {
                image.key().hash(h);
                rect(h, r);
                color(h, tint);
            }
            Op::Sprite {
                image,
                source,
                rect: r,
                tint,
            } => {
                image.key().hash(h);
                rect(h, source);
                rect(h, r);
                color(h, tint);
            }
            Op::NineSlice {
                image,
                source,
                rect: r,
                border,
                tint,
            } => {
                image.key().hash(h);
                rect(h, source);
                rect(h, r);
                f(h, &[border.left, border.top, border.right, border.bottom]);
                color(h, tint);
            }
            Op::Triangle {
                a,
                b,
                c,
                color: col,
            } => {
                [a, b, c].into_iter().for_each(|p| v2(h, p));
                color(h, col);
            }
            Op::TriangleGradient {
                a,
                ca,
                b,
                cb,
                c,
                cc,
            } => {
                [a, b, c].into_iter().for_each(|p| v2(h, p));
                [ca, cb, cc].into_iter().for_each(|c| color(h, c));
            }
            Op::Polygon { points, color: c } | Op::ConvexPolygon { points, color: c } => {
                self.span(points).iter().for_each(|p| v2(h, p));
                color(h, c);
            }
            Op::Sector {
                center,
                radius,
                start,
                end,
                color: c,
            } => {
                v2(h, center);
                f(h, &[*radius, *start, *end]);
                color(h, c);
            }
            Op::Text {
                font,
                layout,
                at,
                px,
                density,
                color: c,
            } => {
                font.id().hash(h);
                v2(h, at);
                f(h, &[*px, *density, layout.size.x, layout.size.y]);
                color(h, c);
                layout.glyphs.len().hash(h);
                for g in &layout.glyphs {
                    (g.index, g.font, g.cluster).hash(h);
                    v2(h, &g.baseline);
                }
            }
            Op::GpuLayer { layer, rect: r } => {
                layer.hash(h);
                rect(h, r);
            }
        }
    }
}

impl Draw2D for DrawList {
    fn gpu_layer(&mut self, layer: GpuLayer, rect: Rect) {
        if !rect.is_empty() {
            self.push(Op::GpuLayer { layer, rect });
        }
    }
    fn transformed(&mut self, matrix: Affine2, draw: impl FnOnce(&mut Self)) {
        self.scope(Scope::Transform(matrix), draw)
    }
    fn blended(&mut self, mode: BlendMode, draw: impl FnOnce(&mut Self)) {
        self.scope(Scope::Blend(mode), draw)
    }
    fn clipped(&mut self, rect: Rect, draw: impl FnOnce(&mut Self)) {
        if !rect.is_empty() {
            self.scope(Scope::Clip(rect), draw)
        }
    }
    fn rounded_clip(&mut self, rect: Rect, radius: f32, draw: impl FnOnce(&mut Self)) {
        if rect.is_empty() {
            return;
        }
        if radius > 0.0 {
            self.scope(Scope::RoundedClip(rect, radius), draw)
        } else {
            self.clipped(rect, draw)
        }
    }
    fn rounded_rect(&mut self, rect: Rect, radius: f32, color: Color) {
        if !rect.is_empty() {
            self.push(Op::Rounded {
                rect,
                radius,
                color,
            });
        }
    }
    fn stroke_rect(&mut self, rect: Rect, radius: f32, thickness: f32, color: Color) {
        if thickness > 0. && !rect.is_empty() {
            self.push(Op::Stroke {
                rect,
                radius,
                thickness,
                color,
            });
        }
    }
    fn gradient(&mut self, rect: Rect, radius: f32, start: Color, end: Color, horizontal: bool) {
        if !rect.is_empty() {
            self.push(Op::Gradient {
                rect,
                radius,
                start,
                end,
                horizontal,
            });
        }
    }
    fn shadow(&mut self, rect: Rect, radius: f32, blur: f32, color: Color) {
        if blur > 0. {
            self.push(Op::Shadow {
                rect,
                radius,
                blur,
                color,
            });
        }
    }
    fn circle(&mut self, center: Vec2, radius: f32, color: Color) {
        if radius > 0. {
            self.push(Op::Circle {
                center,
                radius,
                color,
            });
        }
    }
    fn stroke_circle(&mut self, center: Vec2, radius: f32, width: f32, color: Color) {
        if radius > 0. && width > 0. {
            self.push(Op::StrokeCircle {
                center,
                radius,
                width,
                color,
            });
        }
    }
    fn line(&mut self, from: Vec2, to: Vec2, width: f32, color: Color) {
        if width > 0. && (to - from).length_squared() > f32::EPSILON {
            self.push(Op::Line {
                from,
                to,
                width,
                color,
            });
        }
    }
    fn stroke_polyline(&mut self, points: &[Vec2], width: f32, color: Color, closed: bool) {
        if points.len() >= 2 && width > 0. {
            let points = self.pool(points);
            self.push(Op::Polyline {
                points,
                width,
                color,
                closed,
            });
        }
    }
    fn image(&mut self, image: &Image, rect: Rect, tint: Color) {
        if !rect.is_empty() {
            self.push(Op::Image {
                image: image.clone(),
                rect,
                tint,
            });
        }
    }
    fn sprite(&mut self, image: &Image, source: Rect, rect: Rect, tint: Color) {
        if !rect.is_empty() {
            self.push(Op::Sprite {
                image: image.clone(),
                source,
                rect,
                tint,
            });
        }
    }
    fn nine_slice(&mut self, image: &Image, source: Rect, rect: Rect, border: Insets, tint: Color) {
        if !rect.is_empty() && !source.is_empty() {
            self.push(Op::NineSlice {
                image: image.clone(),
                source,
                rect,
                border,
                tint,
            });
        }
    }
    fn fill_triangle(&mut self, a: Vec2, b: Vec2, c: Vec2, color: Color) {
        self.push(Op::Triangle { a, b, c, color });
    }
    fn fill_triangle_gradient(
        &mut self,
        a: Vec2,
        ca: Color,
        b: Vec2,
        cb: Color,
        c: Vec2,
        cc: Color,
    ) {
        self.push(Op::TriangleGradient {
            a,
            ca,
            b,
            cb,
            c,
            cc,
        });
    }
    fn fill_polygon(&mut self, points: &[Vec2], color: Color) {
        if points.len() >= 3 {
            let points = self.pool(points);
            self.push(Op::Polygon { points, color });
        }
    }
    fn fill_convex_polygon(&mut self, points: &[Vec2], color: Color) {
        if points.len() >= 3 {
            let points = self.pool(points);
            self.push(Op::ConvexPolygon { points, color });
        }
    }
    fn fill_sector(&mut self, center: Vec2, radius: f32, start: f32, end: f32, color: Color) {
        if radius > 0. && radius.is_finite() {
            self.push(Op::Sector {
                center,
                radius,
                start,
                end,
                color,
            });
        }
    }
    fn draw_text(
        &mut self,
        font: &Font,
        layout: &TextLayout,
        at: Vec2,
        px: f32,
        density: f32,
        color: Color,
    ) {
        if !layout.glyphs.is_empty() {
            self.draw_shared_text(font, &Arc::new(layout.clone()), at, px, density, color);
        }
    }
    fn draw_shared_text(
        &mut self,
        font: &Font,
        layout: &Arc<TextLayout>,
        at: Vec2,
        px: f32,
        density: f32,
        color: Color,
    ) {
        if !layout.glyphs.is_empty() {
            self.push(Op::Text {
                font: font.clone(),
                layout: layout.clone(),
                at,
                px,
                density,
                color,
            });
        }
    }
}

#[cfg(test)]
mod opacity_tests {
    use super::*;
    use crate::{ShapeInstance, ShapeList};

    #[test]
    fn the_outline_of_a_circle_is_round_at_every_size_it_is_replayed_in() {
        fn draw<D: Draw2D>(target: &mut D) {
            target.transformed(Affine2::from_scale(Vec2::splat(8.)), |t| {
                t.stroke_circle(Vec2::splat(30.), 20., 2., Color::WHITE);
            });
        }
        let (mut plain, mut replayed) = (Canvas::new(), Canvas::new());
        draw(&mut plain);
        DrawList::record(draw).replay(&mut replayed, &Replay::default());
        assert!(plain.len() > 8);
        assert_eq!(plain.len(), replayed.len());
    }

    #[test]
    fn a_premultiplied_color_fades_as_a_whole() {
        let rect = Rect::new(0., 0., 40., 20.);
        let list = DrawList::record(|d| {
            d.fill_rect(rect, Color::WHITE);
            d.blended(BlendMode::Premultiplied, |d| {
                d.fill_rect(rect, Color::WHITE);
                d.blended(BlendMode::Alpha, |d| d.fill_rect(rect, Color::WHITE));
            });
        });
        let replay = Replay::default().opacity(0.5).tint(Color::rgba(1., 0.5, 1., 1.));
        let half = Color::rgba(1., 0.5, 1., 0.5);
        let expected = DrawList::record(|d| {
            d.fill_rect(rect, half);
            d.blended(BlendMode::Premultiplied, |d| {
                d.fill_rect(rect, Color::rgba(0.5, 0.25, 0.5, 0.5));
                d.blended(BlendMode::Alpha, |d| d.fill_rect(rect, half));
            });
        });
        let mut replayed = DrawList::new();
        list.replay(&mut replayed, &replay);
        assert_eq!(replayed.first_difference(&expected), None);

        let faded = |blend: BlendMode| {
            let mut shapes = ShapeList::new();
            shapes.add(ShapeInstance::disc(Vec2::ZERO, 5., Color::WHITE, 0.));
            (shapes.blend, shapes.opacity) = (blend, 0.5);
            let mut canvas = Canvas::new();
            shapes.draw(&mut canvas);
            Canvas::render_snapshots([&canvas]).concat().join("\n")
        };
        assert!(faded(BlendMode::Alpha).contains("start: [1.0, 1.0, 1.0, 0.5]"));
        assert!(faded(BlendMode::Premultiplied).contains("start: [0.5, 0.5, 0.5, 0.5]"));
    }
}

#[cfg(test)]
mod rounded_clip_tests {
    use super::*;

    #[test]
    fn radius_is_retained_and_replay_restores_the_outer_target() {
        let rect = Rect::new(0., 0., 40., 20.);
        fn record(rect: Rect, radius: f32) -> DrawList {
            let mut list = DrawList::new();
            list.rounded_clip(rect, radius, |d| d.fill_rect(rect, Color::WHITE));
            list.fill_rect(rect, Color::WHITE);
            list
        }
        let list = record(rect, 5.);
        assert_ne!(list.fingerprint(), record(rect, 8.).fingerprint());
        let mut recorded = DrawList::new();
        list.replay(&mut recorded, &Replay::default());
        assert_eq!(recorded.fingerprint(), list.fingerprint());
        let mut canvas = Canvas::new();
        canvas.append_baked(&recorded.bake());
        // Stencil write, clipped fill and the unmasked fill cannot batch together.
        assert_eq!(canvas.batch_count(), 3);
    }
}
