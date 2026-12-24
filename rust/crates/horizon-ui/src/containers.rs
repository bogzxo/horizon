use crate::motion::ScrollEase;
use crate::{Action, Appearance, EventCtx, Paint, Ui, Widget, WidgetId};
use glam::Vec2;
use horizon_core::{Insets, Rect};
use horizon_graphics::{Font, TextOptions};
use horizon_input::{
    Event, InputEvent, Key, MouseButton, Phase, PointerKind, ScrollPhase, ScrollUnit,
};
use horizon_layout::{Direction, Layout, Style, VirtualLayout, VirtualStack};

mod virtual_stack;
pub use virtual_stack::{VirtualStackSource, VirtualStackWidget};

fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}
fn point_in(rect: Rect, p: Vec2) -> bool {
    rect.contains(p)
}
fn px(v: f32) -> f32 {
    if v.is_finite() { v.max(0.0) } else { 0.0 }
}
fn draw_focus(canvas: &mut horizon_graphics::Canvas, rect: Rect, color: horizon_core::Color) {
    canvas.stroke_rect(rect, 0.0, 1.5, color.with_alpha(0.85));
}

// Divider/TabPanel/Collapsible are owned by panels.rs (canonical). This file focuses on
// Splitter, VirtualStackView, and layout/group helpers.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitAxis {
    Horizontal,
    Vertical,
}

/// Two-pane splitter with pointer drag + keyboard resize.
#[derive(Clone, Debug)]
pub struct Splitter {
    pub axis: SplitAxis,
    pub ratio: f32,
    pub min_first: f32,
    pub min_second: f32,
    pub handle_thickness: f32,
    dragging: bool,
}
impl Splitter {
    pub fn new(axis: SplitAxis, ratio: f32) -> Self {
        Self {
            axis,
            ratio: clamp01(ratio),
            min_first: 40.0,
            min_second: 40.0,
            handle_thickness: 6.0,
            dragging: false,
        }
    }
    pub fn horizontal(ratio: f32) -> Self {
        Self::new(SplitAxis::Horizontal, ratio)
    }
    pub fn vertical(ratio: f32) -> Self {
        Self::new(SplitAxis::Vertical, ratio)
    }
    pub fn ratio(&self) -> f32 {
        self.ratio
    }
    pub fn set_ratio(&mut self, ratio: f32, total: f32) {
        let total = px(total);
        let handle = self.handle_thickness.max(1.0);
        let avail = (total - handle).max(0.0);
        if avail <= 0.0 {
            self.ratio = 0.5;
            return;
        }
        let min_first = self.min_first.min(avail);
        let min_second = self.min_second.min(avail - min_first).max(0.0);
        let min_r = (min_first / avail).clamp(0.0, 1.0);
        let max_r = 1.0 - (min_second / avail).clamp(0.0, 1.0);
        self.ratio = if min_r <= max_r {
            ratio.clamp(min_r, max_r)
        } else {
            0.5
        };
    }
    fn total_for_bounds(&self, bounds: Rect) -> f32 {
        match self.axis {
            SplitAxis::Horizontal => bounds.width,
            SplitAxis::Vertical => bounds.height,
        }
    }
    pub fn handle_rect(&self, bounds: Rect) -> Rect {
        let total = self.total_for_bounds(bounds);
        let handle = self.handle_thickness.max(1.0);
        let avail = (total - handle).max(0.0);
        let first = avail * self.ratio;
        match self.axis {
            SplitAxis::Horizontal => Rect::new(bounds.x + first, bounds.y, handle, bounds.height),
            SplitAxis::Vertical => Rect::new(bounds.x, bounds.y + first, bounds.width, handle),
        }
    }
    pub fn first_rect(&self, bounds: Rect) -> Rect {
        let h = self.handle_rect(bounds);
        match self.axis {
            SplitAxis::Horizontal => {
                Rect::new(bounds.x, bounds.y, (h.x - bounds.x).max(0.0), bounds.height)
            }
            SplitAxis::Vertical => {
                Rect::new(bounds.x, bounds.y, bounds.width, (h.y - bounds.y).max(0.0))
            }
        }
    }
    pub fn second_rect(&self, bounds: Rect) -> Rect {
        let h = self.handle_rect(bounds);
        match self.axis {
            SplitAxis::Horizontal => Rect::new(
                h.right(),
                bounds.y,
                (bounds.right() - h.right()).max(0.0),
                bounds.height,
            ),
            SplitAxis::Vertical => Rect::new(
                bounds.x,
                h.bottom(),
                bounds.width,
                (bounds.bottom() - h.bottom()).max(0.0),
            ),
        }
    }
    fn ratio_from_point(&self, bounds: Rect, point: Vec2) -> f32 {
        let total = self.total_for_bounds(bounds);
        let handle = self.handle_thickness.max(1.0);
        let avail = (total - handle).max(1.0);
        let pos = match self.axis {
            SplitAxis::Horizontal => point.x - bounds.x - handle * 0.5,
            SplitAxis::Vertical => point.y - bounds.y - handle * 0.5,
        };
        (pos / avail).clamp(0.0, 1.0)
    }
}
impl Widget for Splitter {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(px(available.x).max(100.0), px(available.y).max(40.0))
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        let h = self.handle_rect(ctx.bounds);
        let color = if self.dragging || ctx.pressed {
            ctx.theme.accent.with_alpha(0.9)
        } else if ctx.hovered {
            ctx.theme.text.with_alpha(0.35)
        } else {
            ctx.theme.border.with_alpha(0.9)
        };
        ctx.canvas.fill_rect(h, color);
        if ctx.focus_visible() {
            draw_focus(ctx.canvas, h, ctx.theme.accent);
        }
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::Pointer(p)
                if p.kind == PointerKind::Mouse && p.button == MouseButton::Left =>
            {
                match p.phase {
                    Phase::Down
                        if point_in(self.handle_rect(ctx.bounds).expand(2.0), p.position) =>
                    {
                        self.dragging = true;
                        self.set_ratio(
                            self.ratio_from_point(ctx.bounds, p.position),
                            self.total_for_bounds(ctx.bounds),
                        );
                        ctx.focus();
                        ctx.capture();
                        ctx.emit(Action::Changed);
                        ctx.consume();
                        ctx.redraw();
                    }
                    Phase::Move if self.dragging || ctx.pressed => {
                        let before = self.ratio;
                        self.set_ratio(
                            self.ratio_from_point(ctx.bounds, p.position),
                            self.total_for_bounds(ctx.bounds),
                        );
                        if (before - self.ratio).abs() > 0.0001 {
                            ctx.emit(Action::Changed);
                        }
                        ctx.consume();
                        ctx.redraw();
                    }
                    Phase::Up | Phase::Cancel => {
                        if self.dragging {
                            self.dragging = false;
                            ctx.release();
                            ctx.consume();
                            ctx.redraw();
                        }
                    }
                    _ => {}
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                let delta = match (self.axis, *key) {
                    (SplitAxis::Horizontal, Key::Left) | (SplitAxis::Vertical, Key::Up) => -0.02,
                    (SplitAxis::Horizontal, Key::Right) | (SplitAxis::Vertical, Key::Down) => 0.02,
                    _ => 0.0,
                };
                if delta != 0.0 {
                    let before = self.ratio;
                    self.set_ratio(self.ratio + delta, self.total_for_bounds(ctx.bounds));
                    if (before - self.ratio).abs() > 0.0001 {
                        ctx.emit(Action::Changed);
                        ctx.consume();
                        ctx.redraw();
                    }
                }
            }
            _ => {}
        }
    }
    fn focusable(&self) -> bool {
        true
    }
}

fn content_rect(bounds: Rect, padding: Insets) -> Rect {
    let left = px(padding.left);
    let top = px(padding.top);
    let right = px(padding.right);
    let bottom = px(padding.bottom);
    Rect::new(
        bounds.x + left,
        bounds.y + top,
        (bounds.width - left - right).max(0.0),
        (bounds.height - top - bottom).max(0.0),
    )
}

/// Variable-row text virtual stack widget with reveal/hit testing, true `font.wrap` measurement,
/// spacing/padding, overscroll, and spring scroll ease.
///
/// Uses canonical `horizon_layout::VirtualStack` as the single height/layout cache. For arbitrary
/// reusable child widgets (`make`/`bind`/`recycle`/`kind_of`/`refresh`/`rebind`), use
/// [`VirtualStackWidget`].
///
/// Layout performance: per-frame scroll and paint scale with the visible window plus one viewport
/// buffer on either side (`O(visible)` + `O(log N)` prefix lookup), never with `rows.len()`.
#[derive(Clone, Debug)]
pub struct VirtualStackView {
    pub rows: Vec<String>,
    pub row_height_estimate: f32,
    pub spacing: f32,
    pub padding: Insets,
    pub selected: Option<usize>,
    inner: VirtualStack,
    viewport_h: f32,
    width: f32,
    scroll_ease: ScrollEase,
    drag_y: Option<f32>,
}
impl VirtualStackView {
    pub fn new(rows: Vec<String>) -> Self {
        let mut inner = VirtualStack::new();
        inner.set_item_count(rows.len());
        Self {
            rows,
            row_height_estimate: 24.0,
            spacing: 0.0,
            padding: Insets::ZERO,
            selected: None,
            inner,
            viewport_h: 0.0,
            width: 0.0,
            scroll_ease: ScrollEase::new(),
            drag_y: None,
        }
    }
    /// Replaces all rows, clearing cached heights, scroll offset, anchor, pending reveal,
    /// easing state, and selection. Preserves `stick_to_end` and `row_height_estimate`.
    pub fn set_rows(&mut self, rows: Vec<String>) {
        self.rows = rows;
        self.inner.reset();
        self.inner.set_item_count(self.rows.len());
        self.scroll_ease.stop();
        self.drag_y = None;
        self.selected = None;
    }
    /// Clears all rows and resets cached heights, scroll offset, anchor, pending reveal,
    /// easing state, and selection.
    pub fn reset(&mut self) {
        self.rows.clear();
        self.inner.reset();
        self.inner.set_item_count(0);
        self.scroll_ease.stop();
        self.drag_y = None;
        self.selected = None;
    }
    /// Inserts rows at `index`, keeping measured heights and anchors aligned with existing rows.
    pub fn insert_rows(&mut self, index: usize, rows: impl IntoIterator<Item = String>) {
        let index = index.min(self.rows.len());
        let added: Vec<String> = rows.into_iter().collect();
        let count = added.len();
        if count == 0 {
            return;
        }
        self.rows.splice(index..index, added);
        self.inner.insert_items(index, count);
        if let Some(sel) = self.selected {
            if sel >= index {
                self.selected = Some(sel + count);
            }
        }
    }
    /// Removes up to `count` rows starting at `index`, keeping measured heights and anchors aligned.
    pub fn remove_rows(&mut self, index: usize, count: usize) {
        if count == 0 || index >= self.rows.len() {
            return;
        }
        let end = index.saturating_add(count).min(self.rows.len());
        let removed = end - index;
        self.rows.drain(index..end);
        self.inner.remove_items(index, removed);
        if let Some(sel) = self.selected {
            if sel >= end {
                self.selected = Some(sel - removed);
            } else if sel >= index {
                self.selected = None;
            }
        }
    }
    /// Replaces a single row's text and invalidates only that row's cached height.
    pub fn replace_row(&mut self, index: usize, text: String) {
        if index >= self.rows.len() {
            return;
        }
        self.rows[index] = text;
        self.inner.item_grew(index);
    }
    /// Assigns stable row keys so measured heights survive inserts and removals by identity.
    pub fn set_keys(&mut self, keys: impl IntoIterator<Item = u64>) {
        self.inner.set_keys(keys);
    }
    /// Reverts to keying cached row heights by index.
    pub fn clear_keys(&mut self) {
        self.inner.clear_keys();
    }
    pub fn stick_to_end(&self) -> bool {
        self.inner.stick_to_end()
    }
    pub fn set_stick_to_end(&mut self, on: bool) {
        self.inner.set_stick_to_end(on);
    }
    pub fn scroll_to_end(&mut self) {
        self.scroll_ease.stop();
        self.inner.scroll_to_end();
    }
    pub fn anchor_to(&mut self, index: usize) {
        self.inner.anchor_to(index);
    }
    pub fn unanchor(&mut self) {
        self.inner.unanchor();
    }
    pub fn scroll_offset(&self) -> f32 {
        self.inner.scroll_offset() + self.scroll_ease.over.stretch
    }
    /// Current spring easing target, if a wheel scroll is in flight.
    pub fn scroll_goal(&self) -> Option<f32> {
        self.scroll_ease.goal
    }
    pub fn content_height(&self) -> f32 {
        self.inner.content_height()
    }
    pub fn measured_count(&self) -> usize {
        self.inner.measured_count()
    }
    pub fn set_scroll_offset(&mut self, y: f32) {
        self.inner.set_scroll_offset(y);
        self.scroll_ease.stop();
    }
    /// Target-top reveal: places `index` at the top of the view (deferred until first layout if unlaid).
    pub fn scroll_to(&mut self, index: usize) {
        if index >= self.rows.len() {
            return;
        }
        self.scroll_ease.stop();
        self.inner.scroll_to(index);
        self.selected = Some(index);
        if self.viewport_h > 0.0 && self.width > 0.0 && self.inner.content_height() > 0.0 {
            let _ = self.sync_layout(self.viewport_h, self.width);
        }
    }
    /// Minimal reveal: scrolls only as far as needed to bring `index` into view (deferred until first layout if unlaid).
    /// Rows taller than the viewport align their top to the top of the view.
    pub fn reveal(&mut self, index: usize) {
        if index >= self.rows.len() {
            return;
        }
        self.scroll_ease.stop();
        self.inner.ensure_visible(index);
        self.selected = Some(index);
        if self.viewport_h > 0.0 && self.width > 0.0 && self.inner.content_height() > 0.0 {
            let _ = self.sync_layout(self.viewport_h, self.width);
        }
    }
    pub fn hit_test_row(&mut self, bounds: Rect, point: Vec2) -> Option<usize> {
        let content = content_rect(bounds, self.padding);
        if !point_in(content, point) || self.rows.is_empty() {
            return None;
        }
        let layout = self.sync_layout(content.height.max(1.0), content.width.max(1.0));
        let local_y = point.y - content.y + layout.offset + self.scroll_ease.over.stretch;
        for row in &layout.visible {
            if local_y >= row.top && local_y < row.top + row.height {
                return Some(row.index);
            }
        }
        None
    }
    fn ensure_visible(&mut self, index: usize) {
        self.reveal(index);
    }
    fn apply_anchor_shift(&mut self) {
        let shift = self.inner.take_anchor_shift();
        if shift != 0.0 {
            if let Some(goal) = self.scroll_ease.goal.as_mut() {
                *goal = (*goal + shift).max(0.0);
            }
        }
    }
    fn sync_layout(&mut self, viewport_h: f32, width: f32) -> VirtualLayout {
        self.inner.set_spacing(px(self.spacing));
        let est = self.row_height_estimate.max(1.0);
        let vh = viewport_h.max(1.0);
        let w = width.max(1.0);
        let layout = self.inner.layout(vh, w, |_, _| est);
        self.apply_anchor_shift();
        let max = self.inner.max_offset(vh);
        self.scroll_ease.clamp(max);
        layout
    }
    fn wrap_width(width: f32) -> f32 {
        (width - 18.0).max(20.0)
    }
    fn measure_row_height(&self, index: usize, font: &Font, width: f32) -> f32 {
        let text = self.rows.get(index).map(String::as_str).unwrap_or("");
        let options = TextOptions {
            max_width: Some(Self::wrap_width(width)),
            ..TextOptions::default()
        };
        let measured_h = font.layout_shared(text, 14.0, &options).size.y;
        (measured_h + 8.0).max(self.row_height_estimate.max(1.0))
    }
    fn measure_visible_incremental(
        &mut self,
        font: &Font,
        viewport_h: f32,
        width: f32,
    ) -> VirtualLayout {
        let vh = viewport_h.max(1.0);
        let w = width.max(1.0);
        let mut layout = self.sync_layout(vh, w);
        // Up to 2 passes (like C# VirtualStack.Arrange) so newly entering rows converge after an anchor shift.
        for _ in 0..2 {
            let mut changed = false;
            for item in &layout.visible {
                if self.inner.has_measured_height(item.index, w) {
                    continue;
                }
                let h = self.measure_row_height(item.index, font, w);
                changed |= self.inner.report_height(item.index, w, h);
            }
            if !changed {
                break;
            }
            layout = self.sync_layout(vh, w);
        }
        layout
    }
}
impl Widget for VirtualStackView {
    fn accepts_scroll(&self) -> bool {
        true
    }
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(px(available.x).max(120.0), px(available.y).max(80.0))
    }
    fn clips_children(&self) -> bool {
        true
    }
    fn child_insets(&self) -> Insets {
        self.padding
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        let b = ctx.bounds;
        if b.width <= 0.0 || b.height <= 0.0 {
            return;
        }
        ctx.canvas.fill_rect(b, ctx.theme.field());
        ctx.canvas.stroke_rect(
            b,
            1.0,
            1.0,
            if ctx.focused {
                ctx.theme.accent
            } else {
                ctx.theme.border
            },
        );
        let content = content_rect(b, self.padding);
        if content.width <= 0.0 || content.height <= 0.0 {
            return;
        }
        let est = self.row_height_estimate.max(1.0);
        let layout = self
            .inner
            .visible_window(content.height, content.width, |_, _| est);
        let draw_offset = layout.offset + self.scroll_ease.over.stretch;
        let clip = Rect::new(
            content.x + 1.0,
            content.y + 1.0,
            (content.width - 2.0).max(0.0),
            (content.height - 2.0).max(0.0),
        );
        let wrap_opts = TextOptions {
            max_width: Some(Self::wrap_width(content.width)),
            ..TextOptions::default()
        };
        ctx.canvas.clipped(clip, |c| {
            for row in &layout.visible {
                let Some(text) = self.rows.get(row.index) else {
                    continue;
                };
                let y = content.y + row.top - draw_offset;
                let row_rect = Rect::new(
                    content.x + 1.0,
                    y,
                    (content.width - 2.0).max(0.0),
                    row.height,
                );
                if Some(row.index) == self.selected {
                    c.fill_rect(row_rect, ctx.theme.selection);
                }
                let _ = c.text_with(
                    ctx.font,
                    text,
                    Vec2::new(row_rect.x + 8.0, row_rect.y + 4.0),
                    14.0,
                    &wrap_opts,
                    ctx.theme.text,
                );
            }
        });
        let content_h = layout.content_height;
        if content_h > content.height + 0.5 {
            let track = Rect::new(
                b.right() - 7.0,
                content.y + 2.0,
                5.0,
                (content.height - 4.0).max(0.0),
            );
            ctx.canvas
                .rounded_rect(track, 2.0, ctx.theme.border.with_alpha(0.2));
            let max_scroll = (content_h - content.height).max(1.0);
            let thumb_h = (content.height / content_h * track.height).clamp(16.0_f32.min(track.height), track.height);
            let thumb_y = track.y + ((layout.offset / max_scroll) * (track.height - thumb_h));
            ctx.canvas.rounded_rect(
                Rect::new(track.x, thumb_y, track.width, thumb_h),
                2.0,
                ctx.theme.muted.with_alpha(0.6),
            );
        }
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let content = content_rect(ctx.bounds, self.padding);
        if content.width <= 0.0 || content.height <= 0.0 {
            return;
        }
        self.viewport_h = content.height;
        self.width = content.width;
        if matches!(&event.event, InputEvent::Scroll(s) if (ctx.hovered || ctx.focused) && s.unit != ScrollUnit::Pixels)
        {
            // Cancel any pending reveal before layout consumes it on this wheel event.
            self.inner.cancel_pending_reveal();
        }
        let _ = self.measure_visible_incremental(&ctx.font, content.height, content.width);
        match &event.event {
            InputEvent::Pointer(p)
                if p.kind == PointerKind::Mouse && p.button == MouseButton::Left =>
            {
                match p.phase {
                    Phase::Down if point_in(content, p.position) => {
                        self.drag_y = Some(p.position.y);
                        self.scroll_ease.stop();
                        if let Some(row) = self.hit_test_row(ctx.bounds, p.position) {
                            self.selected = Some(row);
                            ctx.emit(Action::Selected(row));
                        }
                        ctx.focus();
                        ctx.capture();
                        ctx.consume();
                        ctx.redraw();
                    }
                    Phase::Move if self.drag_y.is_some() => {
                        if let Some(last) = self.drag_y {
                            let dy = p.position.y - last;
                            self.drag_y = Some(p.position.y);
                            let vh = content.height.max(1.0);
                            let max = self.inner.max_offset(vh);
                            // A finger drag: the content follows it and stretches past either end.
                            let before = self.inner.scroll_offset();
                            let mut position = before;
                            self.scroll_ease.precise(
                                &mut position,
                                -dy,
                                max,
                                vh,
                                Appearance::motion_speed(),
                                true,
                                false,
                                1.0 / 60.0,
                                false,
                            );
                            let moved = position.clamp(0.0, max) - before;
                            self.inner.pan_by(moved);
                            ctx.consume();
                            ctx.redraw();
                        }
                    }
                    Phase::Up | Phase::Cancel => {
                        if self.drag_y.take().is_some() {
                            // Let go: the stretch springs back in `tick`
                            ctx.release();
                            ctx.consume();
                            ctx.redraw_after(1.0 / 60.0);
                        }
                    }
                    _ => {}
                }
            }
            InputEvent::Scroll(s) => {
                if !ctx.hovered && !ctx.focused {
                    return;
                }
                let vh = content.height.max(1.0);
                let delta = if s.unit == ScrollUnit::Lines {
                    s.delta * (3.0 * self.row_height_estimate)
                } else {
                    s.pixels(content.size())
                };
                let max = self.inner.max_offset(vh);
                let before = self.inner.scroll_offset();
                let mut position = before;
                if s.unit == ScrollUnit::Pixels {
                    // A trackpad moves by the pixel and stretches at the ends while the
                    // fingers are down or the momentum carries on
                    let held = s.phase == ScrollPhase::Touching;
                    let gliding = matches!(s.phase, ScrollPhase::Released | ScrollPhase::Momentum);
                    self.scroll_ease.precise(
                        &mut position,
                        -delta.y,
                        max,
                        vh,
                        Appearance::motion_speed(),
                        held,
                        gliding,
                        1.0 / 60.0,
                        false,
                    );
                    // C# `Precise` writes the offset field, not the `Offset` setter, so rows put in above
                    // while the wheel is going still move the view: pan, don't say where it is.
                    let moved = position.clamp(0.0, max) - before;
                    if moved == 0.0 {
                        self.inner.cancel_pending_reveal();
                    } else {
                        self.inner.pan_by(moved);
                    }
                } else {
                    // A wheel notch immediately cancels any pending reveal and eases to a goal on tick.
                    self.inner.cancel_pending_reveal();
                    self.scroll_ease.wheel(position, -delta.y, max);
                    ctx.request_smooth();
                }
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused && !self.rows.is_empty() => {
                let cur = self.selected.unwrap_or(0).min(self.rows.len() - 1);
                let next = match key {
                    Key::Down => Some((cur + 1).min(self.rows.len() - 1)),
                    Key::Up => Some(cur.saturating_sub(1)),
                    Key::Home => Some(0usize),
                    Key::End => Some(self.rows.len() - 1),
                    Key::PageDown => Some((cur + 10).min(self.rows.len() - 1)),
                    Key::PageUp => Some(cur.saturating_sub(10)),
                    _ => None,
                };
                if let Some(n) = next {
                    self.ensure_visible(n);
                    ctx.emit(Action::Selected(n));
                    ctx.consume();
                    ctx.redraw();
                }
            }
            _ => {}
        }
    }
    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let content = content_rect(ctx.bounds, self.padding);
        if content.width <= 0.0 || content.height <= 0.0 {
            return;
        }
        self.viewport_h = content.height;
        self.width = content.width;
        let _ = self.measure_visible_incremental(&ctx.font, content.height, content.width);
        let before = self.inner.scroll_offset();
        let max = self.inner.max_offset(content.height.max(1.0));
        let speed = Appearance::motion_speed();
        let next = self.scroll_ease.step(before, dt, speed).clamp(0.0, max);
        let moved_scroll = (next - before).abs() > 0.001;
        if moved_scroll {
            // C# `ease.Step` writes the offset field: the view moves by what the ease moved it, and
            // a row put in above the one at the top still moves it by as much.
            self.inner.pan_by(next - before);
            // Measure any rows that just scrolled into view and shift the easing goal if their heights differ.
            let _ = self.measure_visible_incremental(&ctx.font, content.height, content.width);
        }
        let held = self.drag_y.is_some();
        self.scroll_ease.over.step(dt, speed, held, false);
        let _ = self.scroll_ease.take_needs_frame();
        if moved_scroll {
            ctx.redraw();
        }
        if self.scroll_ease.needs_frame() {
            ctx.request_smooth();
        }
    }
    fn focusable(&self) -> bool {
        true
    }
    fn cancel_pending_scroll(&mut self) {
        self.inner.cancel_pending_reveal();
    }
}

/// Minimal container widget used by layout helpers.
#[derive(Clone, Copy, Debug, Default)]
pub struct Group;
impl Widget for Group {
    fn hit_test_visible(&self) -> bool {
        false
    }
    /// A group is as big as what is in it (C# `Group`, `Panel.Measure`), so it asks for nothing of its
    /// own: the layout takes the size from its children, plus the padding. Asking for the whole of
    /// `available` made a group in an auto sized grid cell as big as the screen, over its neighbours.
    /// A group that should fill its parent says so with `Fill`, as `group()` does.
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        Vec2::ZERO
    }
    fn paint(&self, _ctx: &mut Paint<'_>) {}
}

/// Helpers that instantiate controls/containers via Ui and horizon_layout Style.
pub fn group(ui: &mut Ui) -> WidgetId {
    let id = ui.add(Group);
    let mut style = Style::default();
    style.layout = Layout::Overlay;
    style.fill = horizon_layout::Fill::Both;
    ui.set_style(id, style);
    id
}
pub fn vstack(ui: &mut Ui, spacing: f32) -> WidgetId {
    let id = ui.add(Group);
    let mut style = Style::default();
    style.layout = Layout::Stack {
        direction: Direction::Vertical,
        spacing,
        stretch: true,
    };
    style.fill = horizon_layout::Fill::Horizontal;
    ui.set_style(id, style);
    id
}
pub fn hstack(ui: &mut Ui, spacing: f32) -> WidgetId {
    let id = ui.add(Group);
    let mut style = Style::default();
    style.layout = Layout::Stack {
        direction: Direction::Horizontal,
        spacing,
        stretch: true,
    };
    style.fill = horizon_layout::Fill::Vertical;
    ui.set_style(id, style);
    id
}
pub fn grid_container(ui: &mut Ui, columns: usize, spacing: f32) -> WidgetId {
    let id = ui.add(Group);
    let mut style = Style::default();
    style.layout = Layout::Grid {
        columns: columns.max(1),
        spacing,
    };
    ui.set_style(id, style);
    id
}
