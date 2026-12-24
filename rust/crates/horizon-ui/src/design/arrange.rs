use crate::widget::{Action, EventCtx, Paint, Widget};
use glam::{Vec2, vec2};
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font, Image};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, PointerKind};

/// Edges of a rectangle or widget that can be dragged to resize it.
///
/// Mirrors C# `UIResize` in `UIComponent.Resizing.cs` with top-left-down UI coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ResizeEdges(u8);

impl ResizeEdges {
    pub const NONE: Self = Self(0);
    pub const LEFT: Self = Self(1 << 0);
    pub const RIGHT: Self = Self(1 << 1);
    pub const TOP: Self = Self(1 << 2);
    pub const BOTTOM: Self = Self(1 << 3);
    pub const HORIZONTAL: Self = Self(Self::LEFT.0 | Self::RIGHT.0);
    pub const VERTICAL: Self = Self(Self::TOP.0 | Self::BOTTOM.0);
    pub const ALL: Self = Self(Self::HORIZONTAL.0 | Self::VERTICAL.0);

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & Self::ALL.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn has_left(self) -> bool {
        self.intersects(Self::LEFT)
    }

    pub const fn has_right(self) -> bool {
        self.intersects(Self::RIGHT)
    }

    pub const fn has_top(self) -> bool {
        self.intersects(Self::TOP)
    }

    pub const fn has_bottom(self) -> bool {
        self.intersects(Self::BOTTOM)
    }
}

impl std::ops::BitOr for ResizeEdges {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for ResizeEdges {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl std::ops::BitAnd for ResizeEdges {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}

impl std::ops::BitAndAssign for ResizeEdges {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}

/// Actions emitted by [`ArrangeOverlay`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ArrangeAction {
    Changed(Rect),
    Done(Rect),
    Reset,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArrangeButton {
    Done,
    Reset,
    Cancel,
}

#[derive(Clone, Copy, Debug, Default)]
struct BarLayout {
    bar: Rect,
    hint_pos: Vec2,
    done: Rect,
    reset: Rect,
    cancel: Rect,
}

const HANDLES: [(f32, f32, ResizeEdges); 8] = [
    (
        0.0,
        0.0,
        ResizeEdges(ResizeEdges::LEFT.0 | ResizeEdges::TOP.0),
    ),
    (0.5, 0.0, ResizeEdges::TOP),
    (
        1.0,
        0.0,
        ResizeEdges(ResizeEdges::RIGHT.0 | ResizeEdges::TOP.0),
    ),
    (0.0, 0.5, ResizeEdges::LEFT),
    (1.0, 0.5, ResizeEdges::RIGHT),
    (
        0.0,
        1.0,
        ResizeEdges(ResizeEdges::LEFT.0 | ResizeEdges::BOTTOM.0),
    ),
    (0.5, 1.0, ResizeEdges::BOTTOM),
    (
        1.0,
        1.0,
        ResizeEdges(ResizeEdges::RIGHT.0 | ResizeEdges::BOTTOM.0),
    ),
];

/// Interactive mode laid over a viewport for moving and sizing a rectangle by hand.
///
/// Mirrors C# `ArrangeOverlay` (`ArrangeOverlay.cs`, `.Dragging.cs`, `.Painting.cs`)
/// in logical top-left-down coordinates (`+Y` down).
#[derive(Clone, Debug)]
pub struct ArrangeOverlay {
    pub rect: Rect,
    pub room: Option<Rect>,
    pub picture: Option<Image>,
    pub picture_opacity: f32,
    pub veil: Color,
    pub hint: String,
    pub lock_aspect_by_default: bool,
    initial_rect: Rect,
    held: ResizeEdges,
    moving: bool,
    hovered: ResizeEdges,
    hovered_button: Option<ArrangeButton>,
    pressed_button: Option<ArrangeButton>,
    grabbed: Rect,
    grabbed_at: Vec2,
    pointer: Vec2,
    alt_down: bool,
    actions: Vec<ArrangeAction>,
}

impl ArrangeOverlay {
    pub const LEAST: f32 = 24.0;
    pub const REACH: f32 = 10.0;
    pub const WHEEL_STEP: f32 = 1.1;
    const HANDLE_SIZE: f32 = 10.0;
    const FRAME_THICKNESS: f32 = 2.0;
    const BAR_GAP: f32 = 12.0;

    pub fn new(rect: Rect) -> Self {
        Self {
            rect,
            room: None,
            picture: None,
            picture_opacity: 0.7,
            veil: Color::rgba(0.0, 0.0, 0.0, 0.5),
            hint: "Drag to move it, its handles size it, the wheel scales it. Alt frees its shape."
                .into(),
            lock_aspect_by_default: true,
            initial_rect: rect,
            held: ResizeEdges::NONE,
            moving: false,
            hovered: ResizeEdges::NONE,
            hovered_button: None,
            pressed_button: None,
            grabbed: rect,
            grabbed_at: Vec2::ZERO,
            pointer: Vec2::ZERO,
            alt_down: false,
            actions: Vec::new(),
        }
    }

    pub fn with_room(mut self, room: Rect) -> Self {
        self.room = Some(room);
        self
    }

    pub fn with_picture(mut self, picture: Image, opacity: f32) -> Self {
        self.picture = Some(picture);
        self.picture_opacity = opacity.clamp(0.0, 1.0);
        self
    }

    pub fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
    }

    pub fn reset_initial(&mut self, rect: Rect) {
        self.initial_rect = rect;
        self.rect = rect;
    }

    pub fn held(&self) -> ResizeEdges {
        self.held
    }

    pub fn is_moving(&self) -> bool {
        self.moving
    }

    pub fn hovered(&self) -> ResizeEdges {
        self.hovered
    }

    pub fn drain_actions(&mut self) -> impl Iterator<Item = ArrangeAction> + '_ {
        self.actions.drain(..)
    }

    /// Returns which handle of [`Self::rect`] lies at `point`.
    pub fn handle_at(&self, point: Vec2) -> ResizeEdges {
        Self::handle_at_rect(self.rect, point, Self::REACH)
    }

    /// Returns which handle of `rect` lies at `point` within `reach` logical pixels.
    pub fn handle_at_rect(rect: Rect, point: Vec2, reach: f32) -> ResizeEdges {
        if rect.is_empty() {
            return ResizeEdges::NONE;
        }
        let across = reach.min(rect.width / 3.0);
        let down = reach.min(rect.height / 3.0);
        let in_x = point.x >= rect.left() - reach && point.x <= rect.right() + reach;
        let in_y = point.y >= rect.top() - reach && point.y <= rect.bottom() + reach;
        if !in_x || !in_y {
            return ResizeEdges::NONE;
        }

        let mut on = ResizeEdges::NONE;
        if point.x >= rect.left() - reach && point.x <= rect.left() + across {
            on |= ResizeEdges::LEFT;
        } else if point.x <= rect.right() + reach && point.x >= rect.right() - across {
            on |= ResizeEdges::RIGHT;
        }

        if point.y >= rect.top() - reach && point.y <= rect.top() + down {
            on |= ResizeEdges::TOP;
        } else if point.y <= rect.bottom() + reach && point.y >= rect.bottom() - down {
            on |= ResizeEdges::BOTTOM;
        }

        if (on == ResizeEdges::LEFT || on == ResizeEdges::RIGHT)
            && (point.y - rect.center().y).abs() > reach * 1.5
        {
            return ResizeEdges::NONE;
        }
        if (on == ResizeEdges::TOP || on == ResizeEdges::BOTTOM)
            && (point.x - rect.center().x).abs() > reach * 1.5
        {
            return ResizeEdges::NONE;
        }
        on
    }

    /// Resizes `from` by pulling `edges` by `by`, clamping to `LEAST` and optionally preserving aspect ratio.
    pub fn resized(from: Rect, edges: ResizeEdges, by: Vec2, keep_shape: bool) -> Rect {
        Self::resized_with_min(from, edges, by, keep_shape, Self::LEAST)
    }

    pub fn resized_with_min(
        from: Rect,
        edges: ResizeEdges,
        by: Vec2,
        keep_shape: bool,
        min_size: f32,
    ) -> Rect {
        let min_size = min_size.max(1.0);
        let mut left = from.left();
        let mut right = from.right();
        let mut top = from.top();
        let mut bottom = from.bottom();

        if edges.has_left() {
            left = (left + by.x).min(right - min_size);
        }
        if edges.has_right() {
            right = (right + by.x).max(left + min_size);
        }
        if edges.has_top() {
            top = (top + by.y).min(bottom - min_size);
        }
        if edges.has_bottom() {
            bottom = (bottom + by.y).max(top + min_size);
        }

        if !keep_shape || from.width <= 0.0 || from.height <= 0.0 {
            return Rect::from_corners(vec2(left, top), vec2(right, bottom));
        }

        let shape = from.width / from.height;
        let mut width = (right - left).max(min_size);
        let mut height = (bottom - top).max(min_size);
        let across = edges.intersects(ResizeEdges::HORIZONTAL);
        let up_down = edges.intersects(ResizeEdges::VERTICAL);

        if across && up_down {
            if width / from.width >= height / from.height {
                height = width / shape;
            } else {
                width = height * shape;
            }
        } else if across {
            height = width / shape;
        } else if up_down {
            width = height * shape;
        }

        if width < min_size || height < min_size {
            let up = (min_size / width).max(min_size / height);
            width *= up;
            height *= up;
        }

        (left, right) = spread(
            from.left(),
            from.right(),
            width,
            edges.has_left(),
            edges.has_right(),
        );
        (top, bottom) = spread(
            from.top(),
            from.bottom(),
            height,
            edges.has_top(),
            edges.has_bottom(),
        );

        Rect::from_corners(vec2(left, top), vec2(right, bottom))
    }

    pub fn nudge(&mut self, by: Vec2) -> bool {
        if self.rect.is_empty() || by == Vec2::ZERO {
            return false;
        }
        self.change(self.rect.translate(by));
        true
    }

    pub fn scale_around(&mut self, pivot: Vec2, wheel_delta: f32) -> bool {
        if self.rect.is_empty() || !wheel_delta.is_finite() || wheel_delta.abs() <= f32::EPSILON {
            return false;
        }
        let factor = Self::WHEEL_STEP.powf(wheel_delta);
        if (self.rect.width.min(self.rect.height) * factor) < Self::LEAST {
            return false;
        }
        let min = pivot + (self.rect.min() - pivot) * factor;
        let max = pivot + (self.rect.max() - pivot) * factor;
        self.change(Rect::from_corners(min, max));
        true
    }

    fn change(&mut self, rect: Rect) {
        self.rect = rect;
        self.actions.push(ArrangeAction::Changed(rect));
    }

    fn bar_layout(&self, font: &Font, container: Rect) -> BarLayout {
        let room = self.room.unwrap_or(container);
        let hint_sz = font.measure(&self.hint, 13.0);
        let done_sz = font.measure("Done", 13.0) + vec2(20.0, 10.0);
        let reset_sz = font.measure("Reset", 13.0) + vec2(20.0, 10.0);
        let cancel_sz = font.measure("Cancel", 13.0) + vec2(20.0, 10.0);

        let btn_h = done_sz.y.max(26.0);
        let gap = 6.0;
        let pad_left = 12.0;
        let pad_right = 6.0;
        let pad_y = 6.0;
        let total_w =
            pad_left + hint_sz.x + gap * 4.0 + done_sz.x + reset_sz.x + cancel_sz.x + pad_right;
        let total_h = btn_h.max(hint_sz.y) + pad_y * 2.0;

        let max_w = (container.width - 16.0).max(200.0);
        let bar_w = total_w.min(max_w);
        let bar_x = (room.center().x - bar_w * 0.5).clamp(
            container.left() + 8.0,
            (container.right() - bar_w - 8.0).max(container.left() + 8.0),
        );
        let bar_y = (room.top() + Self::BAR_GAP).clamp(
            container.top() + 8.0,
            (container.bottom() - total_h - 8.0).max(container.top() + 8.0),
        );
        let bar = Rect::new(bar_x, bar_y, bar_w, total_h);

        let btn_y = bar.top() + (bar.height - btn_h) * 0.5;
        let mut rx = bar.right() - pad_right;
        rx -= cancel_sz.x;
        let cancel = Rect::new(rx, btn_y, cancel_sz.x, btn_h);
        rx -= gap + reset_sz.x;
        let reset = Rect::new(rx, btn_y, reset_sz.x, btn_h);
        rx -= gap + done_sz.x;
        let done = Rect::new(rx, btn_y, done_sz.x, btn_h);

        let hint_pos = vec2(bar.left() + pad_left, bar.center().y - hint_sz.y * 0.5);
        BarLayout {
            bar,
            hint_pos,
            done,
            reset,
            cancel,
        }
    }

    fn button_at(layout: &BarLayout, point: Vec2) -> Option<ArrangeButton> {
        if layout.done.contains(point) {
            Some(ArrangeButton::Done)
        } else if layout.reset.contains(point) {
            Some(ArrangeButton::Reset)
        } else if layout.cancel.contains(point) {
            Some(ArrangeButton::Cancel)
        } else {
            None
        }
    }

    fn paint_veil(&self, canvas: &mut Canvas, all: Rect, hole: Rect) {
        if hole.is_empty() {
            canvas.fill_rect(all, self.veil);
            return;
        }
        // Top, bottom, left, right strips around the arranged rectangle.
        canvas.fill_rect(
            Rect::from_corners(all.min(), vec2(all.right(), hole.top())),
            self.veil,
        );
        canvas.fill_rect(
            Rect::from_corners(vec2(all.left(), hole.bottom()), all.max()),
            self.veil,
        );
        canvas.fill_rect(
            Rect::from_corners(
                vec2(all.left(), hole.top()),
                vec2(hole.left(), hole.bottom()),
            ),
            self.veil,
        );
        canvas.fill_rect(
            Rect::from_corners(
                vec2(hole.right(), hole.top()),
                vec2(all.right(), hole.bottom()),
            ),
            self.veil,
        );
    }

    fn paint_bar(&self, ctx: &mut Paint<'_>, layout: &BarLayout) {
        let shadow_color = Color::rgba(0.0, 0.0, 0.0, 0.38);
        ctx.canvas.shadow(layout.bar, 12.0, 10.0, shadow_color);
        ctx.canvas
            .rounded_rect(layout.bar, 12.0, ctx.theme.elevated);
        ctx.canvas
            .stroke_rect(layout.bar, 12.0, 1.0, ctx.theme.border);

        let hint_clip = Rect::from_corners(
            vec2(layout.bar.left() + 8.0, layout.bar.top()),
            vec2(
                (layout.done.left() - 8.0).max(layout.bar.left() + 8.0),
                layout.bar.bottom(),
            ),
        );
        ctx.canvas.clipped(hint_clip, |canvas| {
            let text_layout = ctx.font.layout(&self.hint, 13.0);
            canvas.draw_text(
                ctx.font,
                &text_layout,
                layout.hint_pos,
                13.0,
                ctx.scale,
                ctx.theme.muted,
            );
        });

        let paint_btn = |canvas: &mut Canvas,
                         rect: Rect,
                         label: &str,
                         primary: bool,
                         hovered: bool,
                         pressed: bool| {
            let bg = if primary {
                if pressed {
                    ctx.theme.accent.lerp(Color::BLACK, 0.16)
                } else if hovered {
                    ctx.theme.accent.lerp(Color::WHITE, 0.12)
                } else {
                    ctx.theme.accent
                }
            } else if pressed {
                ctx.theme.selection
            } else if hovered {
                ctx.theme.hover
            } else {
                ctx.theme.surface
            };
            let fg = if primary {
                ctx.theme.on_accent
            } else {
                ctx.theme.text
            };
            canvas.rounded_rect(rect, 7.0, bg);
            if !primary {
                canvas.stroke_rect(rect, 7.0, 1.0, ctx.theme.border);
            }
            let tl = ctx.font.layout(label, 13.0);
            let pos = rect.center() - tl.size * 0.5;
            canvas.draw_text(ctx.font, &tl, pos, 13.0, ctx.scale, fg);
        };

        paint_btn(
            ctx.canvas,
            layout.done,
            "Done",
            true,
            self.hovered_button == Some(ArrangeButton::Done),
            self.pressed_button == Some(ArrangeButton::Done),
        );
        paint_btn(
            ctx.canvas,
            layout.reset,
            "Reset",
            false,
            self.hovered_button == Some(ArrangeButton::Reset),
            self.pressed_button == Some(ArrangeButton::Reset),
        );
        paint_btn(
            ctx.canvas,
            layout.cancel,
            "Cancel",
            false,
            self.hovered_button == Some(ArrangeButton::Cancel),
            self.pressed_button == Some(ArrangeButton::Cancel),
        );
    }
}

impl Widget for ArrangeOverlay {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available.max(Vec2::ZERO)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let all = ctx.bounds;
        let rect = self.rect;
        let hole = rect.intersection(all).unwrap_or(Rect::ZERO);
        self.paint_veil(ctx.canvas, all, hole);

        if !rect.is_empty() {
            if let Some(picture) = &self.picture
                && self.picture_opacity > 0.0
            {
                let clip = self.room.unwrap_or(all);
                ctx.canvas.clipped(clip, |canvas| {
                    canvas.image(
                        picture,
                        rect,
                        Color::rgba(1.0, 1.0, 1.0, self.picture_opacity),
                    );
                });
            }

            let accent = ctx.theme.accent.with_alpha(1.0);
            ctx.canvas.stroke_rect(
                rect.expand(1.0),
                0.0,
                Self::FRAME_THICKNESS + 2.0,
                Color::rgba(0.0, 0.0, 0.0, 0.5),
            );
            ctx.canvas
                .stroke_rect(rect, 0.0, Self::FRAME_THICKNESS, accent);

            for (hx, hy, edges) in HANDLES {
                let center = rect.min() + rect.size() * vec2(hx, hy);
                let handle = Rect::from_min_size(
                    center - Vec2::splat(Self::HANDLE_SIZE * 0.5),
                    Vec2::splat(Self::HANDLE_SIZE),
                );
                let lit = self.hovered == edges || self.held == edges;
                ctx.canvas
                    .rounded_rect(handle.expand(1.0), 3.0, Color::rgba(0.0, 0.0, 0.0, 0.55));
                ctx.canvas
                    .rounded_rect(handle, 2.0, if lit { accent } else { Color::WHITE });
                ctx.canvas.stroke_rect(handle, 2.0, 1.5, accent);
            }
        }

        let bar = self.bar_layout(ctx.font, all);
        self.paint_bar(ctx, &bar);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.alt_down = event.modifiers.alt;
        let bar = self.bar_layout(&ctx.font, ctx.bounds);

        match &event.event {
            InputEvent::Modifiers(m) => {
                self.alt_down = m.alt;
            }
            InputEvent::Pointer(p) if p.kind == PointerKind::Mouse => {
                self.pointer = p.position;
                match p.phase {
                    Phase::Move => {
                        self.hovered_button = Self::button_at(&bar, p.position);
                        if !self.moving && self.held.is_empty() && self.pressed_button.is_none() {
                            self.hovered = if self.hovered_button.is_some() {
                                ResizeEdges::NONE
                            } else {
                                self.handle_at(p.position)
                            };
                        } else if self.moving {
                            let by = p.position - self.grabbed_at;
                            self.change(self.grabbed.translate(by));
                            ctx.emit(Action::Changed);
                            ctx.redraw();
                        } else if !self.held.is_empty() {
                            let by = p.position - self.grabbed_at;
                            let keep = self.lock_aspect_by_default && !self.alt_down;
                            self.change(Self::resized(self.grabbed, self.held, by, keep));
                            ctx.emit(Action::Changed);
                            ctx.redraw();
                        }
                    }
                    Phase::Down if p.button == MouseButton::Left => {
                        ctx.focus();
                        ctx.capture();
                        ctx.consume();
                        if let Some(btn) = Self::button_at(&bar, p.position) {
                            self.pressed_button = Some(btn);
                            ctx.redraw();
                            return;
                        }
                        self.grabbed = self.rect;
                        self.grabbed_at = p.position;
                        self.held = self.handle_at(p.position);
                        self.moving = self.held.is_empty() && self.rect.contains(p.position);
                        self.hovered = self.held;
                        ctx.redraw();
                    }
                    Phase::Up => {
                        ctx.release();
                        ctx.consume();
                        if let Some(pressed) = self.pressed_button.take() {
                            if Self::button_at(&bar, p.position) == Some(pressed) {
                                match pressed {
                                    ArrangeButton::Done => {
                                        self.actions.push(ArrangeAction::Done(self.rect));
                                        ctx.emit(Action::Pressed);
                                        ctx.emit(Action::Custom("arrange:done".into()));
                                    }
                                    ArrangeButton::Reset => {
                                        self.rect = self.initial_rect;
                                        self.actions.push(ArrangeAction::Reset);
                                        ctx.emit(Action::Custom("arrange:reset".into()));
                                    }
                                    ArrangeButton::Cancel => {
                                        self.rect = self.initial_rect;
                                        self.actions.push(ArrangeAction::Cancelled);
                                        ctx.emit(Action::Custom("arrange:cancel".into()));
                                    }
                                }
                            }
                            ctx.redraw();
                            return;
                        }
                        self.held = ResizeEdges::NONE;
                        self.moving = false;
                        self.hovered = self.handle_at(p.position);
                        ctx.redraw();
                    }
                    Phase::Cancel => {
                        ctx.release();
                        self.pressed_button = None;
                        self.held = ResizeEdges::NONE;
                        self.moving = false;
                        ctx.redraw();
                    }
                    _ => {}
                }
            }
            InputEvent::Scroll(scroll) => {
                let notches = scroll.pixels(ctx.bounds.size()).y / horizon_input::NOTCH_POINTS;
                if !scroll.glides() && self.scale_around(event.mouse, notches) {
                    ctx.emit(Action::Changed);
                    ctx.consume();
                    ctx.redraw();
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } => {
                let step = if event.modifiers.shift { 10.0 } else { 1.0 };
                match key {
                    Key::Escape => {
                        self.rect = self.initial_rect;
                        self.actions.push(ArrangeAction::Cancelled);
                        ctx.emit(Action::Custom("arrange:cancel".into()));
                        ctx.consume();
                        ctx.redraw();
                    }
                    Key::Enter | Key::KeypadEnter => {
                        self.actions.push(ArrangeAction::Done(self.rect));
                        ctx.emit(Action::Custom("arrange:done".into()));
                        ctx.consume();
                        ctx.redraw();
                    }
                    Key::Left => {
                        if self.nudge(vec2(-step, 0.0)) {
                            ctx.emit(Action::Changed);
                            ctx.consume();
                            ctx.redraw();
                        }
                    }
                    Key::Right => {
                        if self.nudge(vec2(step, 0.0)) {
                            ctx.emit(Action::Changed);
                            ctx.consume();
                            ctx.redraw();
                        }
                    }
                    Key::Up => {
                        if self.nudge(vec2(0.0, -step)) {
                            ctx.emit(Action::Changed);
                            ctx.consume();
                            ctx.redraw();
                        }
                    }
                    Key::Down => {
                        if self.nudge(vec2(0.0, step)) {
                            ctx.emit(Action::Changed);
                            ctx.consume();
                            ctx.redraw();
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn spread(
    was_low: f32,
    was_high: f32,
    length: f32,
    pulled_low: bool,
    pulled_high: bool,
) -> (f32, f32) {
    if pulled_low {
        (was_high - length, was_high)
    } else if pulled_high {
        (was_low, was_low + length)
    } else {
        let mid = (was_low + was_high) * 0.5;
        (mid - length * 0.5, mid + length * 0.5)
    }
}
