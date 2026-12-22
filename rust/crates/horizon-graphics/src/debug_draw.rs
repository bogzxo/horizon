//! Immediate-mode transient 2D debug geometry buffer with TTL lifetime,
//! depth layering, transforms, clipping, and opacity, ported from C#
//! `Horizon.Rendering.Primitives.DebugDraw2D` (separate from `PhysicsDebugDraw2D`).

use crate::shapes::{ShapeKind, ShapeList};
use crate::{BlendMode, Canvas, Color, Rect};
use glam::{Affine2, Vec2};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug)]
enum DebugKind {
    Line,
    Arrow,
    Box,
    Circle,
    Cross,
    Arc { start_angle: f32, end_angle: f32 },
    Ellipse,
}

#[derive(Clone, Debug)]
struct DebugEntry {
    kind: DebugKind,
    a: Vec2,
    b: Vec2,
    rotation: f32,
    thickness: f32,
    color: Color,
    filled: bool,
    depth: f32,
    remaining: f32,
}

/// Optional rendering scope applied when flushing a [`DebugDraw2D`] buffer into [`Canvas`].
#[derive(Clone, Copy, Debug)]
pub struct DebugLayer2D {
    pub transform: Affine2,
    pub clip: Option<Rect>,
    pub blend: BlendMode,
    pub opacity: f32,
}

impl Default for DebugLayer2D {
    fn default() -> Self {
        Self {
            transform: Affine2::IDENTITY,
            clip: None,
            blend: BlendMode::Alpha,
            opacity: 1.0,
        }
    }
}

/// Immediate-mode 2D debug drawing buffer supporting lines, rays, arrows,
/// boxes, rects, circles, arcs, ellipses, crosses, and polygons with optional
/// transient lifetimes (`duration` in seconds) and depth layering.
#[derive(Debug, Default)]
pub struct DebugDraw2D {
    entries: Vec<DebugEntry>,
    pub layer: DebugLayer2D,
}

static SHARED: OnceLock<Mutex<DebugDraw2D>> = OnceLock::new();

impl DebugDraw2D {
    pub fn new() -> Self {
        Self::default()
    }

    /// Global shared debug buffer for convenient fire-and-forget 2D diagnostics.
    pub fn shared() -> &'static Mutex<DebugDraw2D> {
        SHARED.get_or_init(|| Mutex::new(DebugDraw2D::new()))
    }

    pub fn with_layer(mut self, layer: DebugLayer2D) -> Self {
        self.layer = layer;
        self
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn line(&mut self, from: Vec2, to: Vec2, color: Color, thickness: f32, duration: f32) {
        self.line_at_depth(from, to, color, thickness, 0.0, duration);
    }

    pub fn line_at_depth(
        &mut self,
        from: Vec2,
        to: Vec2,
        color: Color,
        thickness: f32,
        depth: f32,
        duration: f32,
    ) {
        self.entries.push(DebugEntry {
            kind: DebugKind::Line,
            a: from,
            b: to,
            rotation: 0.0,
            thickness,
            color,
            filled: false,
            depth: sanitize_depth(depth),
            remaining: duration.max(0.0),
        });
    }

    pub fn ray(
        &mut self,
        origin: Vec2,
        direction: Vec2,
        length: f32,
        color: Color,
        thickness: f32,
        duration: f32,
    ) {
        let dir = if direction.length_squared() > 1e-8 {
            direction.normalize()
        } else {
            Vec2::X
        };
        self.arrow(origin, origin + dir * length, color, thickness, duration);
    }

    pub fn arrow(&mut self, from: Vec2, to: Vec2, color: Color, thickness: f32, duration: f32) {
        self.entries.push(DebugEntry {
            kind: DebugKind::Arrow,
            a: from,
            b: to,
            rotation: 0.0,
            thickness,
            color,
            filled: false,
            depth: 0.0,
            remaining: duration.max(0.0),
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn box_shape(
        &mut self,
        center: Vec2,
        size: Vec2,
        color: Color,
        rotation_radians: f32,
        thickness: f32,
        filled: bool,
        duration: f32,
    ) {
        self.entries.push(DebugEntry {
            kind: DebugKind::Box,
            a: center,
            b: size,
            rotation: rotation_radians,
            thickness,
            color,
            filled,
            depth: 0.0,
            remaining: duration.max(0.0),
        });
    }

    pub fn rect(&mut self, rect: Rect, color: Color, thickness: f32, filled: bool, duration: f32) {
        self.box_shape(
            rect.center(),
            rect.size(),
            color,
            0.0,
            thickness,
            filled,
            duration,
        );
    }

    pub fn circle(
        &mut self,
        center: Vec2,
        radius: f32,
        color: Color,
        thickness: f32,
        filled: bool,
        duration: f32,
    ) {
        self.entries.push(DebugEntry {
            kind: DebugKind::Circle,
            a: center,
            b: Vec2::new(radius, 0.0),
            rotation: 0.0,
            thickness,
            color,
            filled,
            depth: 0.0,
            remaining: duration.max(0.0),
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn arc(
        &mut self,
        center: Vec2,
        radius: f32,
        start_angle: f32,
        end_angle: f32,
        color: Color,
        thickness: f32,
        duration: f32,
    ) {
        self.entries.push(DebugEntry {
            kind: DebugKind::Arc {
                start_angle,
                end_angle,
            },
            a: center,
            b: Vec2::new(radius, 0.0),
            rotation: 0.0,
            thickness,
            color,
            filled: false,
            depth: 0.0,
            remaining: duration.max(0.0),
        });
    }

    pub fn ellipse(
        &mut self,
        center: Vec2,
        radii: Vec2,
        color: Color,
        thickness: f32,
        duration: f32,
    ) {
        self.entries.push(DebugEntry {
            kind: DebugKind::Ellipse,
            a: center,
            b: radii,
            rotation: 0.0,
            thickness,
            color,
            filled: false,
            depth: 0.0,
            remaining: duration.max(0.0),
        });
    }

    pub fn cross(&mut self, center: Vec2, size: f32, color: Color, thickness: f32, duration: f32) {
        self.entries.push(DebugEntry {
            kind: DebugKind::Cross,
            a: center,
            b: Vec2::new(size, 0.0),
            rotation: 0.0,
            thickness,
            color,
            filled: false,
            depth: 0.0,
            remaining: duration.max(0.0),
        });
    }

    pub fn polygon(
        &mut self,
        vertices: &[Vec2],
        color: Color,
        closed: bool,
        thickness: f32,
        duration: f32,
    ) {
        if vertices.len() < 2 {
            return;
        }
        for pair in vertices.windows(2) {
            self.line(pair[0], pair[1], color, thickness, duration);
        }
        if closed && vertices.len() > 2 {
            self.line(
                vertices[vertices.len() - 1],
                vertices[0],
                color,
                thickness,
                duration,
            );
        }
    }

    /// Writes active primitives into a [`ShapeList`] (for shape interpolation / snapshot lists)
    /// and ages/expires entries by `dt` seconds.
    pub fn flush_to_shapes(&mut self, shapes: &mut ShapeList, dt: f32) {
        let opacity = self.layer.opacity.clamp(0.0, 1.0);
        if opacity > 0.0 {
            let mut order: Vec<usize> = (0..self.entries.len()).collect();
            order.sort_by(|&a, &b| {
                self.entries[a]
                    .depth
                    .total_cmp(&self.entries[b].depth)
                    .then_with(|| a.cmp(&b))
            });
            for idx in order {
                let e = &self.entries[idx];
                let col = scale_alpha(e.color, opacity);
                match e.kind {
                    DebugKind::Line => shapes.line_at_depth(e.a, e.b, e.thickness, col, e.depth),
                    DebugKind::Arrow => shapes.arrow(e.a, e.b, e.thickness, col, 14.0),
                    DebugKind::Box => {
                        if e.filled {
                            shapes.add_box(e.a, e.b, e.rotation, col, 0.0);
                        } else {
                            shapes.box_outline(e.a, e.b, e.rotation, e.thickness, col, 0.0);
                        }
                        if let Some(last) = shapes.as_mut_slice().last_mut() {
                            last.depth = e.depth;
                        }
                    }
                    DebugKind::Circle => {
                        if e.filled {
                            shapes.fill_circle(e.a, e.b.x, col);
                        } else {
                            shapes.circle_outline(e.a, e.b.x, e.thickness, col);
                        }
                        if let Some(last) = shapes.as_mut_slice().last_mut() {
                            last.depth = e.depth;
                        }
                    }
                    DebugKind::Cross => {
                        let half = e.b.x.abs() * 0.5;
                        shapes.line_at_depth(
                            Vec2::new(e.a.x - half, e.a.y),
                            Vec2::new(e.a.x + half, e.a.y),
                            e.thickness,
                            col,
                            e.depth,
                        );
                        shapes.line_at_depth(
                            Vec2::new(e.a.x, e.a.y - half),
                            Vec2::new(e.a.x, e.a.y + half),
                            e.thickness,
                            col,
                            e.depth,
                        );
                    }
                    DebugKind::Arc {
                        start_angle,
                        end_angle,
                    } => {
                        let pts = crate::shapes::arc_points(e.a, e.b.x, start_angle, end_angle, 24);
                        shapes.polyline(&pts, e.thickness, col, false);
                    }
                    DebugKind::Ellipse => {
                        let pts =
                            crate::shapes::ellipse_points(e.a, e.b, 0.0, std::f32::consts::TAU, 32);
                        shapes.polyline(&pts, e.thickness, col, true);
                    }
                }
            }
        }
        self.age_entries(dt);
    }

    /// Emits all active debug entries into `canvas`, honoring `layer` transform, clip, blend,
    /// opacity, and depth ordering, then ages/expires entries by `dt` seconds.
    pub fn flush(&mut self, canvas: &mut Canvas, dt: f32) {
        let opacity = self.layer.opacity.clamp(0.0, 1.0);
        if opacity > 0.0 && !self.entries.is_empty() {
            let mut order: Vec<usize> = (0..self.entries.len()).collect();
            order.sort_by(|&a, &b| {
                self.entries[a]
                    .depth
                    .total_cmp(&self.entries[b].depth)
                    .then_with(|| a.cmp(&b))
            });
            let entries = &self.entries;
            let emit = |c: &mut Canvas| {
                c.blended(self.layer.blend, |bc| {
                    bc.transformed(self.layer.transform, |tc| {
                        for &idx in &order {
                            draw_entry(tc, &entries[idx], opacity);
                        }
                    });
                });
            };
            if let Some(clip) = self.layer.clip {
                canvas.clipped(clip, emit);
            } else {
                emit(canvas);
            }
        }
        self.age_entries(dt);
    }

    fn age_entries(&mut self, dt: f32) {
        let step = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        self.entries.retain_mut(|e| {
            e.remaining -= step;
            e.remaining > 0.0
        });
    }
}

fn draw_entry(canvas: &mut Canvas, entry: &DebugEntry, opacity: f32) {
    let color = scale_alpha(entry.color, opacity);
    if color.a <= 0.0 {
        return;
    }
    match entry.kind {
        DebugKind::Line => canvas.line(entry.a, entry.b, entry.thickness, color),
        DebugKind::Arrow => canvas.arrow(entry.a, entry.b, entry.thickness, color, 14.0),
        DebugKind::Box => {
            let shape = crate::shapes::ShapeInstance {
                center: entry.a,
                size: entry.b * 0.5,
                rotation: entry.rotation,
                thickness: if entry.filled {
                    0.0
                } else {
                    entry.thickness.max(0.0001)
                },
                rounding: 0.0,
                depth: entry.depth,
                color,
                kind: ShapeKind::Rectangle,
            };
            shape.draw(canvas);
        }
        DebugKind::Circle => {
            if entry.filled {
                canvas.circle(entry.a, entry.b.x, color);
            } else {
                canvas.stroke_circle(entry.a, entry.b.x, entry.thickness, color);
            }
        }
        DebugKind::Cross => canvas.cross(entry.a, entry.b.x, entry.thickness, color),
        DebugKind::Arc {
            start_angle,
            end_angle,
        } => {
            canvas.stroke_arc(
                entry.a,
                entry.b.x,
                start_angle,
                end_angle,
                entry.thickness,
                color,
            );
        }
        DebugKind::Ellipse => {
            canvas.stroke_ellipse(entry.a, entry.b, entry.thickness, color);
        }
    }
}

fn scale_alpha(color: Color, opacity: f32) -> Color {
    Color::rgba(color.r, color.g, color.b, color.a * opacity.clamp(0.0, 1.0))
}

fn sanitize_depth(depth: f32) -> f32 {
    if depth.is_finite() { depth } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_debug_entries_expire_by_ttl() {
        let mut dbg = DebugDraw2D::new();
        dbg.line(Vec2::ZERO, Vec2::new(20.0, 0.0), Color::WHITE, 2.0, 0.0);
        dbg.circle(Vec2::new(5.0, 5.0), 8.0, Color::RED, 1.5, false, 0.5);

        let mut canvas = Canvas::new();
        dbg.flush(&mut canvas, 0.25);
        assert_eq!(dbg.len(), 1);
        assert!(!canvas.is_empty());

        canvas.clear();
        dbg.flush(&mut canvas, 0.30);
        assert_eq!(dbg.len(), 0);
    }

    #[test]
    fn flush_to_shapes_populates_shape_list() {
        let mut dbg = DebugDraw2D::new();
        dbg.ray(Vec2::ZERO, Vec2::X, 20.0, Color::GREEN, 2.0, 0.0);
        dbg.cross(Vec2::new(10.0, 10.0), 8.0, Color::YELLOW, 1.0, 0.0);
        let mut shapes = ShapeList::new();
        dbg.flush_to_shapes(&mut shapes, 0.0);
        assert_eq!(shapes.len(), 4);
        assert_eq!(dbg.len(), 0);
    }
}
