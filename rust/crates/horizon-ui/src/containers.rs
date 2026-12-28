use crate::look::{State, line, parts, space, text};
use crate::motion::ScrollEase;
use crate::{Action, Appearance, EventCtx, Paint, Ui, Widget, WidgetId};
use glam::Vec2;
use horizon_core::{Insets, Rect};
use horizon_graphics::{Font, TextOptions};
use horizon_input::{
    Event, InputEvent, Key, MouseButton, Phase, PointerKind, ScrollPhase, ScrollUnit,
};
use horizon_layout::{Direction, Layout, Style, VirtualLayout, VirtualStack};

mod splitter;
mod virtual_stack;
pub use splitter::{SplitAxis, Splitter};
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

/// The ground of a list and the line around it, in the accent while it has the keyboard.
fn list_ground(ctx: &mut Paint<'_>) {
    let ink = if ctx.focused {
        ctx.theme.accent
    } else {
        ctx.theme.line()
    };
    ctx.canvas.fill_rect(ctx.bounds, ctx.theme.panel());
    ctx.canvas.stroke_rect(ctx.bounds, 0.0, line::THIN, ink);
}

/// The scroll bar at the right of a list whose rows are `whole` high and scrolled by `offset`.
fn list_scroll(ctx: &mut Paint<'_>, content: Rect, whole: f32, offset: f32) {
    if whole <= content.height + 0.5 {
        return;
    }
    let track = Rect::new(
        ctx.bounds.right() - 7.0,
        content.y + space::HAIR,
        5.0,
        (content.height - space::TIGHT).max(0.0),
    );
    let least = 16.0_f32.min(track.height);
    let high = (content.height / whole * track.height).clamp(least, track.height);
    let share = offset / (whole - content.height).max(1.0);
    let y = track.y + share * (track.height - high);
    let thumb = Rect::new(track.x, y, track.width, high);
    parts::scroll(ctx.canvas, ctx.theme, thumb, State::Rest);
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
        list_ground(ctx);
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
                    parts::row(c, ctx.theme, row_rect, true, 0.0);
                }
                let _ = c.text_with(
                    ctx.font,
                    text,
                    Vec2::new(row_rect.x + 8.0, row_rect.y + 4.0),
                    text::NAME,
                    &wrap_opts,
                    ctx.theme.ink(),
                );
            }
        });
        list_scroll(ctx, content, layout.content_height, layout.offset);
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
