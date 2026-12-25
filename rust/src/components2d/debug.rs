use std::cell::{Cell, RefCell};

use glam::{Affine2, Vec2};

use crate::core::{Color, Rect};
use crate::graphics::{Canvas, Font, TextOptions};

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

#[derive(Clone, Debug)]
enum Shape {
    Text {
        at: Vec2,
        text: String,
    },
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

#[derive(Clone, Debug)]
struct Entry {
    shape: Shape,
    style: DebugStyle,
    remaining: Remaining,
}

/// How long a shape is still to be seen.
#[derive(Clone, Copy, Debug)]
enum Remaining {
    /// Counted by pictures.
    Seconds(f32),
    /// Counted by [`DebugDraw2D::end_tick`].
    Ticks(u32),
}

/// Shapes to look at while debugging, in world coordinates, the port of `DebugDraw2D`.
///
/// It lives in `world.resources` after [`enable_debug_draw`](super::enable_debug_draw), and every
/// method takes `&self` so a component can queue a shape from `draw` as well as from `update`.
/// [`flush`](super::flush) paints the shapes over the world and ages them by the frame's time.
#[derive(Default)]
pub struct DebugDraw2D {
    entries: RefCell<Vec<Entry>>,
    /// For how many ticks the next shapes stay, 0 to go by the seconds of their style.
    ticks: Cell<u32>,
    hidden: Cell<bool>,
}

impl DebugDraw2D {
    fn add(&self, shape: Shape, style: DebugStyle) {
        let remaining = match self.ticks.get() {
            0 => Remaining::Seconds(style.duration),
            ticks => Remaining::Ticks(ticks),
        };
        self.entries.borrow_mut().push(Entry { shape, style, remaining });
    }

    /// Lets the shapes that `draw` adds stay for so many ticks, whatever the pictures do meanwhile, so that they are
    /// still there when a game is stopped.
    pub fn for_ticks(&self, ticks: u32, draw: impl FnOnce(&Self)) {
        let before = self.ticks.replace(ticks.max(1));
        draw(self);
        self.ticks.set(before);
    }

    /// Takes away the shapes that were to stay up to this tick. Whether any go on that count ticks.
    pub fn end_tick(&self) -> bool {
        let mut goes_on = false;
        self.entries.borrow_mut().retain_mut(|entry| {
            let Remaining::Ticks(ticks) = &mut entry.remaining else { return true };
            *ticks -= 1;
            goes_on |= *ticks > 0;
            *ticks > 0
        });
        goes_on
    }

    /// Takes away the shapes that count ticks, for a world that went to another tick.
    pub fn forget_ticks(&self) {
        self.entries.borrow_mut().retain(|entry| matches!(entry.remaining, Remaining::Seconds(_)));
    }

    /// Whether [`flush`](Self::flush) paints. Without it the shapes come and go as they do otherwise.
    pub fn set_shown(&self, shown: bool) {
        self.hidden.set(!shown);
    }

    pub fn is_shown(&self) -> bool {
        !self.hidden.get()
    }

    /// A line of text over a point, in the font of the engine.
    pub fn text(&self, at: Vec2, text: impl Into<String>, style: impl Into<DebugStyle>) {
        self.add(Shape::Text { at, text: text.into() }, style.into());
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

    /// Paints every shape and ages them by `dt`, dropping the ones that ran out. `y_up` says which way the world goes, for
    /// the text.
    pub fn flush(&self, canvas: &mut Canvas, dt: f32, y_up: bool) {
        let mut entries = self.entries.borrow_mut();
        if self.is_shown() {
            for entry in entries.iter() {
                paint(canvas, entry, y_up);
            }
        }
        entries.retain_mut(|entry| {
            let Remaining::Seconds(seconds) = &mut entry.remaining else { return true };
            *seconds -= dt.max(0.);
            *seconds > 0.0
        });
    }
}

const CIRCLE_SEGMENTS: usize = 32;

/// Of a text, in units of the world.
const TEXT_SIZE: f32 = 12.0;

fn paint(canvas: &mut Canvas, entry: &Entry, y_up: bool) {
    let DebugStyle {
        color,
        thickness,
        filled,
        ..
    } = entry.style;
    match entry.shape {
        Shape::Text { at, ref text } => {
            let font = Font::inter();
            let layout = font.layout_shared(text, TEXT_SIZE, &TextOptions::default());
            let upright = Affine2::from_translation(at) * Affine2::from_scale(Vec2::new(1.0, if y_up { -1.0 } else { 1.0 }));
            canvas.transformed(upright, |canvas| {
                let density = canvas.text_density();
                canvas.draw_text(&font, &layout, Vec2::new(-0.5, -1.0) * layout.size, TEXT_SIZE, density, color);
            });
        }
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
