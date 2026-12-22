use std::cell::RefCell;

use glam::{Affine2, Vec2};

use crate::core::{Color, Rect};
use crate::graphics::Canvas;

/// How a debug shape looks and how long it lives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DebugStyle {
    pub color: Color,
    pub thickness: f32,
    pub filled: bool,
    /// Seconds the shape stays. Zero shows it for the one frame that follows.
    pub duration: f32,
}

impl DebugStyle {
    pub const fn new(color: Color) -> Self {
        Self {
            color,
            thickness: 1.5,
            filled: false,
            duration: 0.0,
        }
    }

    pub const fn thickness(mut self, thickness: f32) -> Self {
        self.thickness = thickness;
        self
    }

    pub const fn filled(mut self) -> Self {
        self.filled = true;
        self
    }

    pub const fn duration(mut self, seconds: f32) -> Self {
        self.duration = seconds;
        self
    }
}

impl From<Color> for DebugStyle {
    fn from(color: Color) -> Self {
        Self::new(color)
    }
}

#[derive(Clone, Copy, Debug)]
enum Shape {
    Line {
        from: Vec2,
        to: Vec2,
    },
    Arrow {
        from: Vec2,
        to: Vec2,
    },
    Box {
        center: Vec2,
        size: Vec2,
        rotation: f32,
    },
    Circle {
        center: Vec2,
        radius: f32,
    },
    Cross {
        center: Vec2,
        size: f32,
    },
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    shape: Shape,
    style: DebugStyle,
    remaining: f32,
}

/// Shapes to look at while debugging, in world coordinates, the port of `DebugDraw2D`.
///
/// It lives in `world.resources` after [`enable_debug_draw`](super::enable_debug_draw), and every
/// method takes `&self` so a component can queue a shape from `draw` as well as from `update`.
/// [`flush`](super::flush) paints the shapes over the world and ages them by the frame's time.
#[derive(Default)]
pub struct DebugDraw2D {
    entries: RefCell<Vec<Entry>>,
}

impl DebugDraw2D {
    fn add(&self, shape: Shape, style: DebugStyle) {
        self.entries.borrow_mut().push(Entry {
            shape,
            style,
            remaining: style.duration,
        });
    }

    pub fn len(&self) -> usize {
        self.entries.borrow().len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.borrow().is_empty()
    }

    pub fn clear(&self) {
        self.entries.borrow_mut().clear();
    }

    pub fn line(&self, from: Vec2, to: Vec2, style: impl Into<DebugStyle>) {
        self.add(Shape::Line { from, to }, style.into());
    }

    pub fn arrow(&self, from: Vec2, to: Vec2, style: impl Into<DebugStyle>) {
        self.add(Shape::Arrow { from, to }, style.into());
    }

    /// An arrow `length` long from `origin` along `direction`.
    pub fn ray(&self, origin: Vec2, direction: Vec2, length: f32, style: impl Into<DebugStyle>) {
        let direction = if direction.length_squared() > 1e-8 {
            direction.normalize()
        } else {
            Vec2::X
        };
        self.arrow(origin, origin + direction * length, style);
    }

    /// A box turned by `rotation` radians about its centre.
    pub fn rect(&self, center: Vec2, size: Vec2, rotation: f32, style: impl Into<DebugStyle>) {
        self.add(
            Shape::Box {
                center,
                size,
                rotation,
            },
            style.into(),
        );
    }

    pub fn circle(&self, center: Vec2, radius: f32, style: impl Into<DebugStyle>) {
        self.add(Shape::Circle { center, radius }, style.into());
    }

    pub fn cross(&self, center: Vec2, size: f32, style: impl Into<DebugStyle>) {
        self.add(Shape::Cross { center, size }, style.into());
    }

    /// Lines between the vertices, closed back to the first when `closed`.
    pub fn polygon(&self, vertices: &[Vec2], closed: bool, style: impl Into<DebugStyle>) {
        if vertices.len() < 2 {
            return;
        }
        let style = style.into();
        for pair in vertices.windows(2) {
            self.add(
                Shape::Line {
                    from: pair[0],
                    to: pair[1],
                },
                style,
            );
        }
        if closed && vertices.len() > 2 {
            self.add(
                Shape::Line {
                    from: vertices[vertices.len() - 1],
                    to: vertices[0],
                },
                style,
            );
        }
    }

    /// Paints every shape and ages them by `dt`, dropping the ones that ran out.
    pub fn flush(&self, canvas: &mut Canvas, dt: f32) {
        let mut entries = self.entries.borrow_mut();
        for entry in entries.iter() {
            paint(canvas, entry);
        }
        entries.retain_mut(|entry| {
            entry.remaining -= dt.max(0.);
            entry.remaining > 0.0
        });
    }
}

const CIRCLE_SEGMENTS: usize = 32;

fn paint(canvas: &mut Canvas, entry: &Entry) {
    let DebugStyle {
        color,
        thickness,
        filled,
        ..
    } = entry.style;
    match entry.shape {
        Shape::Line { from, to } => canvas.line(from, to, thickness, color),
        Shape::Arrow { from, to } => {
            canvas.line(from, to, thickness, color);
            let along = to - from;
            let length = along.length();
            if let Some(direction) = along.try_normalize() {
                let head = (length * 0.25).min(thickness * 8.0 + 4.0);
                let side = direction.perp() * head * 0.5;
                let base = to - direction * head;
                canvas.line(to, base + side, thickness, color);
                canvas.line(to, base - side, thickness, color);
            }
        }
        Shape::Box {
            center,
            size,
            rotation,
        } => {
            let local = Rect::from_min_size(-size * 0.5, size);
            canvas.transformed(
                Affine2::from_angle_translation(rotation, center),
                |canvas| {
                    if filled {
                        canvas.fill_rect(local, color);
                    } else {
                        canvas.stroke_rect(local, 0.0, thickness, color);
                    }
                },
            );
        }
        Shape::Circle { center, radius } => {
            if filled {
                canvas.circle(center, radius, color);
            } else {
                let points: [Vec2; CIRCLE_SEGMENTS] = std::array::from_fn(|i| {
                    let angle = i as f32 / CIRCLE_SEGMENTS as f32 * std::f32::consts::TAU;
                    center + Vec2::from_angle(angle) * radius
                });
                canvas.stroke_polyline(&points, thickness, color, true);
            }
        }
        Shape::Cross { center, size } => {
            let half = size * 0.5;
            canvas.line(
                center - Vec2::X * half,
                center + Vec2::X * half,
                thickness,
                color,
            );
            canvas.line(
                center - Vec2::Y * half,
                center + Vec2::Y * half,
                thickness,
                color,
            );
        }
    }
}
