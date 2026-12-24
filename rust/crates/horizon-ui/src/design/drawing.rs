use crate::widget::{Action, EventCtx, Paint, Widget};
use glam::{Vec2, vec2};
use horizon_core::{Color, Rect};
use horizon_graphics::{Font, Image};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, PointerKind};

/// Kind of pointer interaction emitted by [`DrawingPanel`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawingPointerKind {
    Down,
    Drag,
    Up,
    Move,
}

/// Pointer event reported in [`DrawingPanel`] drawing coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawingPointer {
    pub kind: DrawingPointerKind,
    pub at: Vec2,
    pub shift: bool,
    pub control: bool,
}

/// A retained primitive stored in [`DrawingPanel`].
#[derive(Clone, Debug)]
pub enum DrawingShape {
    Rect {
        min: Vec2,
        max: Vec2,
        color: Color,
    },
    Frame {
        min: Vec2,
        max: Vec2,
        thickness: f32,
        color: Color,
    },
    Line {
        from: Vec2,
        to: Vec2,
        thickness: f32,
        color: Color,
    },
    Text {
        text: String,
        at: Vec2,
        size: f32,
        color: Color,
    },
    Sprite {
        image: Image,
        source: Option<Rect>,
        min: Vec2,
        max: Vec2,
        tint: Color,
        mirrored: bool,
    },
}

/// Interactive pan/zoom 2D drawing surface widget matching C# `DrawingPanel`.
///
/// Drawing coordinates place `(0, 0)` at the panel center scaled by [`Self::zoom`]
/// and offset by [`Self::pan`]. Wheel zooms around the pointer; middle/right drag pans.
#[derive(Clone, Debug)]
pub struct DrawingPanel {
    pub zoom: f32,
    pub pan: Vec2,
    pub pannable: bool,
    pub background: Option<Color>,
    shapes: Vec<DrawingShape>,
    bounds: Rect,
    panning: bool,
    pan_from: Vec2,
    pan_start: Vec2,
    last_pointer: Vec2,
    pointer_down: bool,
    pending_pointers: Vec<DrawingPointer>,
    pending_keys: Vec<String>,
}

impl Default for DrawingPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl DrawingPanel {
    pub const MIN_ZOOM: f32 = 0.05;
    pub const MAX_ZOOM: f32 = 64.0;
    const WHEEL_STEP: f32 = 1.15;

    pub fn new() -> Self {
        Self {
            zoom: 1.0,
            pan: Vec2::ZERO,
            pannable: true,
            background: None,
            shapes: Vec::new(),
            bounds: Rect::ZERO,
            panning: false,
            pan_from: Vec2::ZERO,
            pan_start: Vec2::ZERO,
            last_pointer: Vec2::ZERO,
            pointer_down: false,
            pending_pointers: Vec::new(),
            pending_keys: Vec::new(),
        }
    }

    pub fn shape_count(&self) -> usize {
        self.shapes.len()
    }

    pub fn sprite_count(&self) -> usize {
        self.shapes
            .iter()
            .filter(|s| matches!(s, DrawingShape::Sprite { .. }))
            .count()
    }

    pub fn shapes(&self) -> &[DrawingShape] {
        &self.shapes
    }

    pub fn clear(&mut self) {
        self.shapes.clear();
    }

    pub fn rect(&mut self, min: Vec2, max: Vec2, color: Color) {
        self.shapes.push(DrawingShape::Rect { min, max, color });
    }

    pub fn frame(&mut self, min: Vec2, max: Vec2, thickness: f32, color: Color) {
        self.shapes.push(DrawingShape::Frame {
            min,
            max,
            thickness,
            color,
        });
    }

    pub fn line(&mut self, from: Vec2, to: Vec2, thickness: f32, color: Color) {
        self.shapes.push(DrawingShape::Line {
            from,
            to,
            thickness,
            color,
        });
    }

    pub fn text(&mut self, text: impl Into<String>, at: Vec2, size: f32, color: Color) {
        self.shapes.push(DrawingShape::Text {
            text: text.into(),
            at,
            size,
            color,
        });
    }

    pub fn image(&mut self, image: Image, min: Vec2, max: Vec2, tint: Color) {
        self.shapes.push(DrawingShape::Sprite {
            image,
            source: None,
            min,
            max,
            tint,
            mirrored: false,
        });
    }

    pub fn sprite(
        &mut self,
        image: Image,
        source: Rect,
        min: Vec2,
        max: Vec2,
        tint: Color,
        mirrored: bool,
    ) {
        self.shapes.push(DrawingShape::Sprite {
            image,
            source: Some(source),
            min,
            max,
            tint,
            mirrored,
        });
    }

    /// Zooms and pans so `[min, max]` fits inside the last laid-out bounds with `margin`.
    pub fn fit(&mut self, min: Vec2, max: Vec2, margin: f32) {
        if self.bounds.is_empty() {
            return;
        }
        let span = (max - min).max(Vec2::ONE);
        let avail_w = (self.bounds.width - margin * 2.0).max(1.0);
        let avail_h = (self.bounds.height - margin * 2.0).max(1.0);
        self.zoom = (avail_w / span.x)
            .min(avail_h / span.y)
            .clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        self.pan = -(min + max) * 0.5 * self.zoom;
    }

    pub fn view_size(&self) -> Vec2 {
        self.bounds.size() / self.zoom.max(Self::MIN_ZOOM)
    }

    /// Converts a drawing-space point into logical screen/UI coordinates.
    pub fn to_screen(&self, at: Vec2) -> Vec2 {
        self.bounds.center() + self.pan + at * self.zoom.max(Self::MIN_ZOOM)
    }

    /// Converts a logical screen/UI point into drawing coordinates.
    pub fn from_screen(&self, at: Vec2) -> Vec2 {
        (at - self.bounds.center() - self.pan) / self.zoom.max(Self::MIN_ZOOM)
    }

    pub fn drain_pointers(&mut self) -> impl Iterator<Item = DrawingPointer> + '_ {
        self.pending_pointers.drain(..)
    }

    pub fn drain_keys(&mut self) -> impl Iterator<Item = String> + '_ {
        self.pending_keys.drain(..)
    }

    fn zoom_around(&mut self, pointer: Vec2, factor: f32) -> bool {
        if !factor.is_finite() || factor <= 0.0 {
            return false;
        }
        let under = self.from_screen(pointer);
        let next = (self.zoom * factor).clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        if (next - self.zoom).abs() <= f32::EPSILON {
            return false;
        }
        self.zoom = next;
        self.pan += pointer - self.to_screen(under);
        true
    }

    fn push_pointer(&mut self, kind: DrawingPointerKind, point: Vec2, event: &Event) {
        self.pending_pointers.push(DrawingPointer {
            kind,
            at: self.from_screen(point),
            shift: event.modifiers.shift,
            control: event.modifiers.primary(),
        });
    }

    fn key_label(key: Key) -> Option<&'static str> {
        match key {
            Key::Left => Some("left"),
            Key::Right => Some("right"),
            Key::Up => Some("up"),
            Key::Down => Some("down"),
            Key::Home => Some("home"),
            Key::End => Some("end"),
            Key::Delete => Some("delete"),
            Key::Backspace => Some("backspace"),
            Key::Enter | Key::KeypadEnter => Some("enter"),
            Key::Escape => Some("escape"),
            Key::PageUp => Some("page_up"),
            Key::PageDown => Some("page_down"),
            Key::Space => Some("space"),
            _ => None,
        }
    }
}

impl Widget for DrawingPanel {
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        vec2(400.0, 300.0)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let behind = self.background.unwrap_or(ctx.theme.surface);
        if behind.a > 0.0 {
            ctx.canvas.fill_rect(ctx.bounds, behind);
        }

        let zoom = self.zoom.max(Self::MIN_ZOOM);
        let center = ctx.bounds.center() + self.pan;
        let to_scr = |p: Vec2| center + p * zoom;

        ctx.canvas.clipped(ctx.bounds, |canvas| {
            for shape in &self.shapes {
                match shape {
                    DrawingShape::Rect { min, max, color } => {
                        let a = to_scr(*min);
                        let b = to_scr(*max);
                        canvas.fill_rect(Rect::from_corners(a, b), *color);
                    }
                    DrawingShape::Frame {
                        min,
                        max,
                        thickness,
                        color,
                    } => {
                        let a = to_scr(*min);
                        let b = to_scr(*max);
                        canvas.stroke_rect(Rect::from_corners(a, b), 0.0, *thickness, *color);
                    }
                    DrawingShape::Line {
                        from,
                        to,
                        thickness,
                        color,
                    } => {
                        canvas.line(to_scr(*from), to_scr(*to), (*thickness).max(0.5), *color);
                    }
                    DrawingShape::Text {
                        text,
                        at,
                        size,
                        color,
                    } => {
                        let px = if *size > 0.0 { *size } else { 14.0 };
                        let layout = ctx.font.layout(text, px);
                        canvas.draw_text(ctx.font, &layout, to_scr(*at), px, ctx.scale, *color);
                    }
                    DrawingShape::Sprite {
                        image,
                        source,
                        min,
                        max,
                        tint,
                        mirrored,
                    } => {
                        let a = to_scr(*min);
                        let b = to_scr(*max);
                        let dst = Rect::from_corners(a, b);
                        let mut src = source.unwrap_or_else(|| {
                            let sz = image.size();
                            Rect::new(0.0, 0.0, sz.x, sz.y)
                        });
                        if *mirrored {
                            src = Rect::new(src.right(), src.top(), -src.width, src.height);
                        }
                        canvas.sprite(image, src, dst, *tint);
                    }
                }
            }
        });
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.bounds = ctx.bounds;

        match &event.event {
            InputEvent::Pointer(p) if p.kind == PointerKind::Mouse => {
                self.last_pointer = p.position;
                match p.phase {
                    Phase::Down => {
                        ctx.focus();
                        if self.pannable
                            && (p.button == MouseButton::Middle || p.button == MouseButton::Right)
                        {
                            self.panning = true;
                            self.pan_from = p.position;
                            self.pan_start = self.pan;
                            ctx.capture();
                            ctx.consume();
                            ctx.redraw();
                        } else if p.button == MouseButton::Left {
                            self.pointer_down = true;
                            self.push_pointer(DrawingPointerKind::Down, p.position, event);
                            ctx.capture();
                            ctx.emit(Action::Pressed);
                            ctx.consume();
                            ctx.redraw();
                        }
                    }
                    Phase::Move => {
                        if self.panning {
                            self.pan = self.pan_start + (p.position - self.pan_from);
                            ctx.consume();
                            ctx.redraw();
                        } else if self.pointer_down {
                            self.push_pointer(DrawingPointerKind::Drag, p.position, event);
                            ctx.emit(Action::Changed);
                            ctx.consume();
                            ctx.redraw();
                        } else if ctx.hovered && ctx.bounds.contains(p.position) {
                            self.push_pointer(DrawingPointerKind::Move, p.position, event);
                        }
                    }
                    Phase::Up => {
                        if self.panning
                            && (p.button == MouseButton::Middle || p.button == MouseButton::Right)
                        {
                            self.panning = false;
                            ctx.release();
                            ctx.consume();
                            ctx.redraw();
                        } else if self.pointer_down && p.button == MouseButton::Left {
                            self.pointer_down = false;
                            self.push_pointer(DrawingPointerKind::Up, p.position, event);
                            ctx.release();
                            ctx.emit(Action::Changed);
                            ctx.consume();
                            ctx.redraw();
                        }
                    }
                    Phase::Cancel => {
                        self.panning = false;
                        self.pointer_down = false;
                        ctx.release();
                    }
                }
            }
            InputEvent::Scroll(scroll) if self.pannable => {
                let notches = scroll.pixels(ctx.bounds.size()).y / horizon_input::NOTCH_POINTS;
                if !scroll.glides() && self.zoom_around(event.mouse, Self::WHEEL_STEP.powf(notches)) {
                    ctx.emit(Action::Changed);
                    ctx.consume();
                    ctx.redraw();
                }
            }
            InputEvent::Magnify(delta) if self.pannable => {
                if self.zoom_around(event.mouse, (1.0 + *delta).max(0.1)) {
                    ctx.emit(Action::Changed);
                    ctx.consume();
                    ctx.redraw();
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                if let Some(label) = Self::key_label(*key) {
                    self.pending_keys.push(label.to_owned());
                    ctx.emit(Action::Command(*key as u64));
                    ctx.consume();
                }
            }
            InputEvent::Text(text) if ctx.focused => {
                let filtered: String = text.chars().filter(|c| !c.is_control()).collect();
                if !filtered.is_empty() {
                    self.pending_keys.push(filtered.clone());
                    ctx.emit(Action::Custom(filtered));
                    ctx.consume();
                }
            }
            _ => {}
        }
    }
}
