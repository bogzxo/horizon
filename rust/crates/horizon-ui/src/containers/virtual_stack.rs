use std::any::Any;
use std::collections::{HashMap, HashSet};

use glam::Vec2;
use horizon_core::{Insets, Rect};
use horizon_graphics::Font;
use horizon_input::{
    Event, InputEvent, Key, MouseButton, Phase, PointerKind, ScrollPhase, ScrollUnit,
};
use horizon_layout::{VirtualLayout, VirtualStack};

use crate::motion::ScrollEase;
use crate::{Action, Appearance, EventCtx, Paint, Theme, Widget};

/// Callback source for [`VirtualStackWidget`], mirroring C# `Horizon.UI.Components.VirtualStack`
/// (`Make`, `Bind`, `Recycle`, `KindOf`, `KeyOf`, `EstimateHeight`).
pub struct VirtualStackSource {
    /// Creates a row widget when a row enters sight and no pooled widget of its kind is available.
    pub make: Box<dyn FnMut(usize) -> Box<dyn Widget>>,
    /// Rebinds a pooled widget of the matching kind to a new row index.
    pub bind: Option<Box<dyn FnMut(usize, &mut dyn Widget)>>,
    /// Called before a realized widget leaves sight or is replaced/reset.
    pub recycle: Option<Box<dyn FnMut(usize, &mut dyn Widget)>>,
    /// Optional row kind for bounded widget pooling. `None` disables pooling.
    pub kind_of: Option<Box<dyn Fn(usize) -> u64>>,
    /// Optional stable row key so measured heights survive inserts and removals.
    pub key_of: Option<Box<dyn Fn(usize) -> u64>>,
    /// Optional height estimate for rows not yet measured at the current width.
    pub estimate_height: Option<Box<dyn Fn(usize, f32) -> f32>>,
}

impl VirtualStackSource {
    pub fn new(make: impl FnMut(usize) -> Box<dyn Widget> + 'static) -> Self {
        Self {
            make: Box::new(make),
            bind: None,
            recycle: None,
            kind_of: None,
            key_of: None,
            estimate_height: None,
        }
    }

    pub fn with_bind(mut self, bind: impl FnMut(usize, &mut dyn Widget) + 'static) -> Self {
        self.bind = Some(Box::new(bind));
        self
    }

    pub fn with_recycle(mut self, recycle: impl FnMut(usize, &mut dyn Widget) + 'static) -> Self {
        self.recycle = Some(Box::new(recycle));
        self
    }

    pub fn with_kind_of(mut self, kind_of: impl Fn(usize) -> u64 + 'static) -> Self {
        self.kind_of = Some(Box::new(kind_of));
        self
    }

    pub fn with_key_of(mut self, key_of: impl Fn(usize) -> u64 + 'static) -> Self {
        self.key_of = Some(Box::new(key_of));
        self
    }

    pub fn with_estimate_height(mut self, estimate: impl Fn(usize, f32) -> f32 + 'static) -> Self {
        self.estimate_height = Some(Box::new(estimate));
        self
    }
}

struct RealizedRow {
    widget: Box<dyn Widget>,
    /// Kind captured when this widget was created so recycling never crosses pools even after
    /// row indices shift or `kind_of` changes.
    kind: Option<u64>,
    bounds: Rect,
}

fn px(v: f32) -> f32 {
    if v.is_finite() { v.max(0.0) } else { 0.0 }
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

fn width_bucket(width: f32) -> i32 {
    if !width.is_finite() || width <= 0.0 {
        0
    } else {
        (width / 8.0).floor() as i32
    }
}

fn default_estimate(est: f32, source: &VirtualStackSource, index: usize, width: f32) -> f32 {
    if let Some(f) = &source.estimate_height {
        px(f(index, width))
    } else {
        px(est)
    }
}

/// Arbitrary reusable rich-row virtual stack widget (Rust counterpart of C# `VirtualStack`).
///
/// Hosts realized `Box<dyn Widget>` children only for rows in sight plus one viewport buffer on
/// either side. Per-frame scroll and paint work scale with the realized window (`O(visible)` plus
/// `O(log N)` prefix lookup), never with the full item count.
pub struct VirtualStackWidget {
    /// Gap between visible (non-zero-height) rows.
    pub spacing: f32,
    /// Inner padding around the clipped viewport.
    pub padding: Insets,
    /// Default row height before measurement when `estimate_height` is unset.
    pub estimate: f32,
    /// Maximum pooled widgets kept per kind (C# `MostKept`, default 16).
    pub most_kept: usize,
    /// Optional row selected via keyboard navigation.
    pub selected: Option<usize>,

    source: VirtualStackSource,
    inner: VirtualStack,
    realized: HashMap<usize, RealizedRow>,
    kept: HashMap<u64, Vec<Box<dyn Widget>>>,
    realized_range: Option<(usize, usize)>,
    needs_measure: HashSet<usize>,
    last_bucket: Option<i32>,
    last_content: Rect,
    last_theme: Option<Theme>,
    last_scale: Option<(f32, f32)>,

    scroll_ease: ScrollEase,
    drag_y: Option<f32>,
    focused_row: Option<usize>,
    hovered_row: Option<usize>,
    pressed_row: Option<usize>,
    captured_row: Option<usize>,
}

impl VirtualStackWidget {
    pub const DEFAULT_MOST_KEPT: usize = 16;
    pub const DEFAULT_ESTIMATE: f32 = 32.0;

    pub fn new(item_count: usize, source: VirtualStackSource) -> Self {
        let mut inner = VirtualStack::new();
        inner.set_item_count(item_count);
        let mut widget = Self {
            spacing: 0.0,
            padding: Insets::ZERO,
            estimate: Self::DEFAULT_ESTIMATE,
            most_kept: Self::DEFAULT_MOST_KEPT,
            selected: None,
            source,
            inner,
            realized: HashMap::new(),
            kept: HashMap::new(),
            realized_range: None,
            needs_measure: HashSet::new(),
            last_bucket: None,
            last_content: Rect::ZERO,
            last_theme: None,
            last_scale: None,
            scroll_ease: ScrollEase::new(),
            drag_y: None,
            focused_row: None,
            hovered_row: None,
            pressed_row: None,
            captured_row: None,
        };
        widget.sync_keys_if_provided();
        widget
    }

    pub fn item_count(&self) -> usize {
        self.inner.item_count()
    }

    pub fn set_item_count(&mut self, count: usize) {
        self.inner.set_item_count(count);
        if self.selected.is_some_and(|s| s >= count) {
            self.selected = None;
        }
        let going: Vec<usize> = self
            .realized
            .keys()
            .copied()
            .filter(|&i| i >= count)
            .collect();
        for index in going {
            self.release_row(index, true);
        }
        if count == 0 {
            self.realized_range = None;
        }
        self.needs_measure.retain(|&i| i < count);
        self.sync_keys_if_provided();
    }

    pub fn most_heights(&self) -> usize {
        self.inner.most_heights()
    }

    pub fn set_most_heights(&mut self, most: usize) {
        self.inner.set_most_heights(most);
    }

    pub fn measured_count(&self) -> usize {
        self.inner.measured_count()
    }

    /// Inclusive realized row range `[first, last]`, or `None` when empty.
    pub fn realized_range(&self) -> Option<(usize, usize)> {
        self.realized_range
    }

    /// Number of currently realized row widgets.
    pub fn realized_count(&self) -> usize {
        self.realized.len()
    }

    /// Number of pooled widgets currently retained for `kind`.
    pub fn pooled_count(&self, kind: u64) -> usize {
        self.kept.get(&kind).map_or(0, Vec::len)
    }

    /// Total number of pooled widgets across all kinds.
    pub fn total_pooled_count(&self) -> usize {
        self.kept.values().map(Vec::len).sum()
    }

    /// Realized widget for `index`, if currently in sight.
    pub fn widget_of(&self, index: usize) -> Option<&dyn Widget> {
        self.realized.get(&index).map(|r| r.widget.as_ref())
    }

    /// Mutable realized widget for `index`, if currently in sight.
    pub fn widget_of_mut(&mut self, index: usize) -> Option<&mut dyn Widget> {
        self.realized.get_mut(&index).map(|r| r.widget.as_mut())
    }

    /// Downcast reference to a realized row widget of type `T`.
    pub fn row_as<T: Any>(&self, index: usize) -> Option<&T> {
        let w = self.realized.get(&index)?.widget.as_ref();
        (w as &dyn Any).downcast_ref::<T>()
    }

    /// Downcast mutable reference to a realized row widget of type `T`.
    pub fn row_as_mut<T: Any>(&mut self, index: usize) -> Option<&mut T> {
        let w = self.realized.get_mut(&index)?.widget.as_mut();
        (w as &mut dyn Any).downcast_mut::<T>()
    }

    pub fn focused_row(&self) -> Option<usize> {
        self.focused_row
    }

    pub fn hovered_row(&self) -> Option<usize> {
        self.hovered_row
    }

    pub fn pressed_row(&self) -> Option<usize> {
        self.pressed_row
    }

    pub fn top_of(&self, index: usize) -> f32 {
        self.inner.top_of(index)
    }

    pub fn content_height(&self) -> f32 {
        self.inner.content_height()
    }

    pub fn scroll_offset(&self) -> f32 {
        self.inner.scroll_offset() + self.scroll_ease.over.stretch
    }

    pub fn scroll_goal(&self) -> Option<f32> {
        self.scroll_ease.goal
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

    pub fn set_scroll_offset(&mut self, y: f32) {
        self.inner.set_scroll_offset(y);
        self.scroll_ease.stop();
    }

    pub fn pan_by(&mut self, delta: f32) -> bool {
        let moved = self.inner.pan_by(delta);
        if moved {
            self.scroll_ease.stop();
        }
        moved
    }

    /// Target-top reveal: aligns `index`'s top with the viewport top (deferred until layout if unlaid).
    pub fn scroll_to(&mut self, index: usize) {
        if index >= self.inner.item_count() {
            return;
        }
        self.scroll_ease.stop();
        self.inner.scroll_to(index);
        self.selected = Some(index);
        if self.last_content.width > 0.0
            && self.last_content.height > 0.0
            && self.inner.content_height() > 0.0
        {
            let _ = self.sync_layout(self.last_content.height, self.last_content.width);
        }
    }

    /// Minimal reveal: scrolls only as far as needed to show `index` (deferred until layout if unlaid).
    pub fn reveal(&mut self, index: usize) {
        if index >= self.inner.item_count() {
            return;
        }
        self.scroll_ease.stop();
        self.inner.ensure_visible(index);
        self.selected = Some(index);
        if self.last_content.width > 0.0
            && self.last_content.height > 0.0
            && self.inner.content_height() > 0.0
        {
            let _ = self.sync_layout(self.last_content.height, self.last_content.width);
        }
    }

    pub fn ensure_visible(&mut self, index: usize) {
        self.reveal(index);
    }

    /// Invalidates row `index`'s cached height so it is remeasured on the next layout pass.
    pub fn item_grew(&mut self, index: usize) {
        self.inner.item_grew(index);
        if self.realized.contains_key(&index) {
            self.needs_measure.insert(index);
        }
    }

    /// Inserts `count` rows at `index`, keeping realized widgets, child focus/hover/capture,
    /// anchors, and pending reveals aligned with their original rows.
    pub fn insert_items(&mut self, index: usize, count: usize) {
        if count == 0 {
            return;
        }
        let index = index.min(self.inner.item_count());
        let mut shifted = HashMap::with_capacity(self.realized.len());
        for (k, v) in self.realized.drain() {
            shifted.insert(if k >= index { k + count } else { k }, v);
        }
        self.realized = shifted;
        self.needs_measure = self
            .needs_measure
            .drain()
            .map(|k| if k >= index { k + count } else { k })
            .collect();
        self.realized_range = None;
        shift_opt_insert(&mut self.selected, index, count);
        shift_opt_insert(&mut self.focused_row, index, count);
        shift_opt_insert(&mut self.hovered_row, index, count);
        shift_opt_insert(&mut self.pressed_row, index, count);
        shift_opt_insert(&mut self.captured_row, index, count);
        self.inner.insert_items(index, count);
        self.sync_keys_if_provided();
    }

    /// Removes up to `count` rows starting at `index`, recycling removed widgets and keeping
    /// surviving widgets and child state aligned with their rows.
    pub fn remove_items(&mut self, index: usize, count: usize) {
        let total = self.inner.item_count();
        if count == 0 || index >= total {
            return;
        }
        let end = index.saturating_add(count).min(total);
        let removed = end - index;
        let gone: Vec<usize> = self
            .realized
            .keys()
            .copied()
            .filter(|&k| k >= index && k < end)
            .collect();
        for k in gone {
            self.release_row(k, true);
        }
        let mut shifted = HashMap::with_capacity(self.realized.len());
        for (k, v) in self.realized.drain() {
            shifted.insert(if k >= end { k - removed } else { k }, v);
        }
        self.realized = shifted;
        self.needs_measure = self
            .needs_measure
            .drain()
            .filter_map(|k| {
                if k >= end {
                    Some(k - removed)
                } else if k >= index {
                    None
                } else {
                    Some(k)
                }
            })
            .collect();
        self.realized_range = None;
        shift_opt_remove(&mut self.selected, index, end, removed);
        shift_opt_remove(&mut self.focused_row, index, end, removed);
        shift_opt_remove(&mut self.hovered_row, index, end, removed);
        shift_opt_remove(&mut self.pressed_row, index, end, removed);
        shift_opt_remove(&mut self.captured_row, index, end, removed);
        self.inner.remove_items(index, removed);
        self.sync_keys_if_provided();
    }

    /// Recycles one row's realized widget so the next layout re-makes or re-binds it (C# `Refresh`).
    pub fn refresh(&mut self, index: usize) {
        if self.realized.contains_key(&index) {
            self.release_row(index, true);
        }
        self.inner.item_grew(index);
        self.needs_measure.remove(&index);
        self.realized_range = None;
    }

    /// Recycles every realized widget into its kind pool while keeping cached heights by key (C# `Rebind`).
    pub fn rebind(&mut self) {
        self.release_all(true);
        self.realized_range = None;
        self.needs_measure.clear();
        self.inner.set_item_count(self.inner.item_count());
    }

    /// Recycles every realized widget, drops all pooled widgets so no stale handlers remain,
    /// clears heights, offset, anchors, pending reveals, easing, and child focus/hover/press/capture (C# `Reset`).
    pub fn reset(&mut self) {
        self.release_all(false);
        self.kept.clear();
        self.realized_range = None;
        self.needs_measure.clear();
        self.last_bucket = None;
        self.scroll_ease.stop();
        self.drag_y = None;
        self.selected = None;
        self.focused_row = None;
        self.hovered_row = None;
        self.pressed_row = None;
        self.captured_row = None;
        self.inner.reset();
        self.sync_keys_if_provided();
    }

    /// Replaces the row callback source, resetting all realized and pooled widgets so zero stale
    /// handlers survive across replacement.
    pub fn set_source(&mut self, item_count: usize, source: VirtualStackSource) {
        self.release_all(false);
        self.kept.clear();
        self.source = source;
        self.realized_range = None;
        self.needs_measure.clear();
        self.last_bucket = None;
        self.scroll_ease.stop();
        self.drag_y = None;
        self.selected = None;
        self.focused_row = None;
        self.hovered_row = None;
        self.pressed_row = None;
        self.captured_row = None;
        self.inner.reset();
        self.inner.set_item_count(item_count);
        self.sync_keys_if_provided();
    }

    /// Explicitly refreshes cached keys when the caller changes row identities.
    pub fn set_keys(&mut self, keys: impl IntoIterator<Item = u64>) {
        self.inner.set_keys(keys);
    }

    pub fn clear_keys(&mut self) {
        self.inner.clear_keys();
    }

    fn sync_keys_if_provided(&mut self) {
        if let Some(key_of) = &self.source.key_of {
            let count = self.inner.item_count();
            let keys: Vec<u64> = (0..count).map(|i| key_of(i)).collect();
            self.inner.set_keys(keys);
        }
    }

    fn release_row(&mut self, index: usize, keep_in_pool: bool) {
        let Some(mut row) = self.realized.remove(&index) else {
            return;
        };
        if self.focused_row == Some(index) {
            self.focused_row = None;
        }
        if self.hovered_row == Some(index) {
            self.hovered_row = None;
        }
        if self.pressed_row == Some(index) {
            self.pressed_row = None;
        }
        if self.captured_row == Some(index) {
            self.captured_row = None;
        }
        if let Some(recycle) = self.source.recycle.as_mut() {
            recycle(index, row.widget.as_mut());
        }
        if keep_in_pool && self.source.bind.is_some() && self.most_kept > 0 {
            if let Some(kind) = row.kind {
                let pool = self.kept.entry(kind).or_default();
                if pool.len() < self.most_kept {
                    pool.push(row.widget);
                }
            }
        }
    }

    fn release_all(&mut self, keep_in_pool: bool) {
        let indices: Vec<usize> = self.realized.keys().copied().collect();
        for index in indices {
            self.release_row(index, keep_in_pool);
        }
        self.realized_range = None;
    }

    fn take_or_make(&mut self, index: usize) -> RealizedRow {
        let kind = self.source.kind_of.as_ref().map(|f| f(index));
        let mut widget = None;
        if let (Some(k), Some(bind)) = (kind, self.source.bind.as_mut()) {
            if let Some(pool) = self.kept.get_mut(&k) {
                if let Some(mut pooled) = pool.pop() {
                    bind(index, pooled.as_mut());
                    widget = Some(pooled);
                }
            }
        }
        let mut widget = widget.unwrap_or_else(|| (self.source.make)(index));
        if let Some(theme) = &self.last_theme {
            widget.theme_changed(theme);
        }
        if let Some((ui_scale, display_scale)) = self.last_scale {
            widget.scale_changed(ui_scale, display_scale);
        }
        RealizedRow {
            widget,
            kind,
            bounds: Rect::ZERO,
        }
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
        let vh = viewport_h.max(0.0);
        let w = width.max(0.0);
        let est = self.estimate;
        let source = &self.source;
        let layout = self
            .inner
            .layout(vh, w, |i, row_w| default_estimate(est, source, i, row_w));
        self.apply_anchor_shift();
        let max = self.inner.max_offset(vh);
        self.scroll_ease.clamp(max);
        layout
    }

    /// Ensures rows in `[offset - sight, offset + 2 * sight]` are realized and measured
    /// (up to 2 passes like C# `VirtualStack.Arrange`), updating every realized row's bounds.
    pub fn layout_rows(&mut self, font: &Font, bounds: Rect) {
        let content = content_rect(bounds, self.padding);
        self.last_content = content;
        if content.width <= 0.0 || content.height <= 0.0 {
            if !self.realized.is_empty() {
                self.release_all(true);
            }
            self.realized_range = None;
            return;
        }
        let width = content.width;
        let sight = content.height;
        let bucket = width_bucket(width);
        let bucket_changed = self.last_bucket != Some(bucket);
        if bucket_changed {
            self.last_bucket = Some(bucket);
        }

        let mut layout = self.sync_layout(sight, width);
        for _ in 0..2 {
            let count = self.inner.item_count();
            if count == 0 {
                if !self.realized.is_empty() {
                    self.release_all(true);
                }
                self.realized_range = None;
                break;
            }
            let first = layout.visible.first().map(|r| r.index).unwrap_or(0);
            let last = layout.visible.last().map(|r| r.index).unwrap_or(first);

            let needs_realize_sync = self.realized_range != Some((first, last))
                || self.realized.len() != last - first + 1;
            if needs_realize_sync {
                let going: Vec<usize> = self
                    .realized
                    .keys()
                    .copied()
                    .filter(|&idx| idx < first || idx > last || idx >= count)
                    .collect();
                for idx in going {
                    self.release_row(idx, true);
                }
                for idx in first..=last {
                    if !self.realized.contains_key(&idx) {
                        let row = self.take_or_make(idx);
                        self.realized.insert(idx, row);
                        self.needs_measure.insert(idx);
                    }
                }
                self.realized_range = Some((first, last));
            }

            let mut moved = false;
            for idx in first..=last {
                let should_measure = bucket_changed
                    || self.needs_measure.contains(&idx)
                    || !self.inner.has_measured_height(idx, width);
                if !should_measure {
                    continue;
                }
                if let Some(row) = self.realized.get_mut(&idx) {
                    let _ = row.widget.prepare_measure(font);
                    let measured = row.widget.measure(font, Vec2::new(width, f32::INFINITY));
                    let h = if measured.y.is_finite() {
                        measured.y.max(0.0)
                    } else {
                        0.0
                    };
                    moved |= self.inner.report_height(idx, width, h);
                }
                self.needs_measure.remove(&idx);
            }

            if !moved {
                break;
            }
            layout = self.sync_layout(sight, width);
        }

        // Update positioned rects for all realized rows using final offset and tops.
        let offset = layout.offset;
        for item in &layout.visible {
            if let Some(row) = self.realized.get_mut(&item.index) {
                row.bounds =
                    Rect::new(content.x, content.y + item.top - offset, width, item.height);
            }
        }
    }

    fn pick_row(&self, content: Rect, font: &Font, point: Vec2) -> Option<usize> {
        if !content.contains(point) {
            return None;
        }
        let stretch = self.scroll_ease.over.stretch;
        let mut best: Option<usize> = None;
        for (&idx, row) in &self.realized {
            let shifted = Rect::new(
                row.bounds.x,
                row.bounds.y - stretch,
                row.bounds.width,
                row.bounds.height,
            );
            if shifted.height <= 0.0 || !shifted.contains(point) {
                continue;
            }
            if !row.widget.hit_test_visible() {
                continue;
            }
            if !row.widget.contains_hit_point(shifted, font, point) {
                continue;
            }
            best = Some(match best {
                Some(prev) => prev.max(idx),
                None => idx,
            });
        }
        best
    }

    fn apply_child_ctx(&mut self, row: usize, child_ctx: &mut EventCtx, parent: &mut EventCtx) {
        for action in child_ctx.take_actions() {
            parent.emit(action);
        }
        if child_ctx.wants_focus() {
            self.focused_row = Some(row);
            parent.focus();
        } else if child_ctx.wants_blur() && self.focused_row == Some(row) {
            self.focused_row = None;
        }
        match child_ctx.capture_request() {
            Some(true) => {
                self.captured_row = Some(row);
                parent.capture();
            }
            Some(false) if self.captured_row == Some(row) => {
                self.captured_row = None;
                parent.release();
            }
            _ => {}
        }
        if child_ctx.needs_relayout() {
            self.needs_measure.insert(row);
            self.inner.item_grew(row);
            parent.redraw();
        } else if child_ctx.needs_redraw() {
            parent.redraw();
        }
        if child_ctx.smooth_requested() {
            parent.request_smooth();
        }
        if let Some(after) = child_ctx.redraw_after_seconds() {
            parent.redraw_after(after);
        }
        if let Some(text) = child_ctx.take_clipboard() {
            parent.copy_text(text);
        }
        if let Some(area) = child_ctx.take_ime_area() {
            parent.set_ime_area(area);
        }
    }

    fn focusable_realized_rows(&self) -> Vec<usize> {
        let clip = self.last_content;
        let has_clip = clip.width > 0.0 && clip.height > 0.0;
        let mut rows: Vec<usize> = self
            .realized
            .iter()
            .filter_map(|(&idx, r)| {
                if !r.widget.focusable() {
                    return None;
                }
                if has_clip && r.bounds.height > 0.0 && !r.bounds.intersects(clip) {
                    return None;
                }
                Some(idx)
            })
            .collect();
        rows.sort_unstable();
        rows
    }

    fn dispatch_to_row(
        &mut self,
        row_idx: usize,
        content: Rect,
        ctx: &mut EventCtx,
        event: &Event,
    ) -> bool {
        let Some(row) = self.realized.get_mut(&row_idx) else {
            return false;
        };
        let stretch = self.scroll_ease.over.stretch;
        let bounds = Rect::new(
            row.bounds.x,
            row.bounds.y - stretch,
            row.bounds.width,
            row.bounds.height,
        );
        let mut child_ctx = EventCtx::new(
            bounds,
            content,
            ctx.focused && self.focused_row == Some(row_idx),
            self.hovered_row == Some(row_idx),
            self.pressed_row == Some(row_idx),
            ctx.enabled,
            ctx.font.clone(),
        );
        row.widget.event(&mut child_ctx, event);
        let consumed = child_ctx.consumed();
        self.apply_child_ctx(row_idx, &mut child_ctx, ctx);
        consumed
    }
}

fn shift_opt_insert(slot: &mut Option<usize>, index: usize, count: usize) {
    if let Some(val) = slot.as_mut() {
        if *val >= index {
            *val += count;
        }
    }
}

fn shift_opt_remove(slot: &mut Option<usize>, index: usize, end: usize, removed: usize) {
    *slot = match *slot {
        Some(val) if val >= end => Some(val - removed),
        Some(val) if val >= index => None,
        other => other,
    };
}

impl Widget for VirtualStackWidget {
    fn accepts_scroll(&self) -> bool {
        true
    }

    fn focusable(&self) -> bool {
        true
    }

    fn wants_tab(&self) -> bool {
        self.focused_row.is_some() || self.realized.values().any(|r| r.widget.focusable())
    }

    fn focus_entered(&mut self, reverse: bool) {
        let rows = self.focusable_realized_rows();
        self.focused_row = if reverse {
            rows.last().copied()
        } else {
            rows.first().copied()
        };
    }

    fn cancel_pending_scroll(&mut self) {
        self.inner.cancel_pending_reveal();
    }

    fn clips_children(&self) -> bool {
        true
    }

    fn child_insets(&self) -> Insets {
        self.padding
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.last_theme = Some(theme.clone());
        for row in self.realized.values_mut() {
            row.widget.theme_changed(theme);
        }
    }

    fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        self.last_scale = Some((ui_scale, display_scale));
        for row in self.realized.values_mut() {
            row.widget.scale_changed(ui_scale, display_scale);
        }
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(px(available.x).max(120.0), px(available.y).max(80.0))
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

        let est = self.estimate;
        let source = &self.source;
        let window = self
            .inner
            .visible_window(content.height, content.width, |i, w| {
                default_estimate(est, source, i, w)
            });
        let stretch = self.scroll_ease.over.stretch;

        ctx.canvas.clipped(content, |c| {
            for item in &window.visible {
                let Some(row) = self.realized.get(&item.index) else {
                    continue;
                };
                if item.height <= 0.0 {
                    continue;
                }
                let y = content.y + item.top - window.offset - stretch;
                if y + item.height < content.y || y > content.bottom() {
                    continue;
                }
                let row_rect = Rect::new(content.x, y, content.width, item.height);
                if Some(item.index) == self.selected && self.focused_row.is_none() {
                    c.fill_rect(row_rect, ctx.theme.selection);
                }
                let mut child_paint = Paint {
                    canvas: c,
                    font: ctx.font,
                    theme: ctx.theme,
                    bounds: row_rect,
                    viewport: content,
                    scale: ctx.scale,
                    focused: ctx.focused && self.focused_row == Some(item.index),
                    hovered: self.hovered_row == Some(item.index),
                    pressed: self.pressed_row == Some(item.index),
                    enabled: ctx.enabled,
                };
                row.widget.paint(&mut child_paint);
            }
        });

        let content_h = window.content_height;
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
            let thumb_y = track.y + ((window.offset / max_scroll) * (track.height - thumb_h));
            ctx.canvas.rounded_rect(
                Rect::new(track.x, thumb_y, track.width, thumb_h),
                2.0,
                ctx.theme.muted.with_alpha(0.6),
            );
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let content = content_rect(ctx.bounds, self.padding);
        if ctx.bounds.width <= 0.0 || ctx.bounds.height <= 0.0 {
            return;
        }
        if matches!(&event.event, InputEvent::Scroll(s) if (ctx.hovered || ctx.focused) && s.unit != ScrollUnit::Pixels)
        {
            // Cancel any pending reveal before layout consumes it on this wheel event.
            self.inner.cancel_pending_reveal();
        }
        self.layout_rows(&ctx.font, ctx.bounds);

        match &event.event {
            InputEvent::Pointer(p)
                if p.kind == PointerKind::Mouse && p.button == MouseButton::Left =>
            {
                if let Some(captured) = self.captured_row {
                    if self.realized.contains_key(&captured) {
                        let _ = self.dispatch_to_row(captured, content, ctx, event);
                        if matches!(p.phase, Phase::Up | Phase::Cancel) {
                            self.pressed_row = None;
                        }
                        return;
                    }
                    self.captured_row = None;
                }

                match p.phase {
                    Phase::Down => {
                        if let Some(hit) = self.pick_row(content, &ctx.font, p.position) {
                            self.pressed_row = Some(hit);
                            let consumed = self.dispatch_to_row(hit, content, ctx, event);
                            if consumed {
                                self.drag_y = None;
                                self.scroll_ease.stop();
                                self.selected = Some(hit);
                                ctx.consume();
                                ctx.redraw();
                                return;
                            }
                            self.selected = Some(hit);
                            ctx.emit(Action::Selected(hit));
                        }
                        if content.contains(p.position) {
                            self.drag_y = Some(p.position.y);
                            self.scroll_ease.stop();
                            self.focused_row = None;
                            ctx.focus();
                            ctx.capture();
                            ctx.consume();
                            ctx.redraw();
                        }
                    }
                    Phase::Move => {
                        if let Some(last) = self.drag_y {
                            let dy = p.position.y - last;
                            self.drag_y = Some(p.position.y);
                            let vh = content.height.max(1.0);
                            let max = self.inner.max_offset(vh);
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
                            return;
                        }
                        let next_hover = self.pick_row(content, &ctx.font, p.position);
                        if next_hover != self.hovered_row {
                            let prev = self.hovered_row;
                            self.hovered_row = next_hover;
                            if let Some(prev_idx) = prev {
                                let _ = self.dispatch_to_row(prev_idx, content, ctx, event);
                            }
                            ctx.redraw();
                        }
                        if let Some(row_idx) = next_hover {
                            let _ = self.dispatch_to_row(row_idx, content, ctx, event);
                        }
                    }
                    Phase::Up | Phase::Cancel => {
                        if self.drag_y.take().is_some() {
                            self.pressed_row = None;
                            ctx.release();
                            ctx.consume();
                            ctx.redraw_after(1.0 / 60.0);
                            return;
                        }
                        if let Some(pressed) = self.pressed_row.take() {
                            let _ = self.dispatch_to_row(pressed, content, ctx, event);
                            ctx.redraw();
                        }
                    }
                }
            }
            InputEvent::Scroll(s) => {
                if !ctx.hovered && !ctx.focused {
                    return;
                }
                if content.width <= 0.0 || content.height <= 0.0 {
                    return;
                }
                let vh = content.height.max(1.0);
                let delta = if s.unit == ScrollUnit::Lines {
                    s.delta * (3.0 * self.estimate)
                } else {
                    s.pixels(content.size())
                };
                let max = self.inner.max_offset(vh);
                let before = self.inner.scroll_offset();
                let mut position = before;
                if s.unit == ScrollUnit::Pixels {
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
                    let moved = position.clamp(0.0, max) - before;
                    if moved == 0.0 {
                        self.inner.cancel_pending_reveal();
                    } else {
                        self.inner.pan_by(moved);
                    }
                } else {
                    // Immediate cancellation of any pending reveal when the user turns the wheel.
                    self.inner.cancel_pending_reveal();
                    self.scroll_ease.wheel(position, -delta.y, max);
                    ctx.request_smooth();
                }
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Focus(false) => {
                if let Some(focused) = self.focused_row.take() {
                    if self.realized.contains_key(&focused) {
                        let _ = self.dispatch_to_row(focused, content, ctx, event);
                    }
                }
                self.hovered_row = None;
                self.pressed_row = None;
                ctx.redraw();
            }
            InputEvent::Key { .. }
            | InputEvent::Text(_)
            | InputEvent::Composition { .. }
            | InputEvent::Paste(_)
                if ctx.focused =>
            {
                let plain_tab = matches!(
                    &event.event,
                    InputEvent::Key {
                        key: Key::Tab,
                        down: true,
                        ..
                    }
                ) && !event.modifiers.primary()
                    && !event.modifiers.alt;
                if let Some(focused) = self.focused_row {
                    if self.realized.contains_key(&focused) {
                        let child_wants_tab = !plain_tab
                            || self
                                .realized
                                .get(&focused)
                                .is_some_and(|r| r.widget.wants_tab());
                        if child_wants_tab {
                            let consumed = self.dispatch_to_row(focused, content, ctx, event);
                            if consumed {
                                ctx.consume();
                                return;
                            }
                        }
                    } else {
                        self.focused_row = None;
                    }
                }
                if plain_tab {
                    let rows = self.focusable_realized_rows();
                    let next = match (self.focused_row, event.modifiers.shift) {
                        (None, false) => rows.first().copied(),
                        (None, true) => rows.last().copied(),
                        (Some(cur), false) => rows.iter().copied().find(|&i| i > cur),
                        (Some(cur), true) => rows.iter().copied().rev().find(|&i| i < cur),
                    };
                    if let Some(prev) = self.focused_row {
                        if Some(prev) != next && self.realized.contains_key(&prev) {
                            let loss = Event {
                                time: event.time,
                                event: InputEvent::Focus(false),
                                modifiers: event.modifiers,
                                mouse: event.mouse,
                            };
                            let _ = self.dispatch_to_row(prev, content, ctx, &loss);
                        }
                    }
                    self.focused_row = next;
                    if let Some(row_idx) = next {
                        let gain = Event {
                            time: event.time,
                            event: InputEvent::Focus(true),
                            modifiers: event.modifiers,
                            mouse: event.mouse,
                        };
                        let _ = self.dispatch_to_row(row_idx, content, ctx, &gain);
                        ctx.consume();
                        ctx.redraw();
                    } else {
                        ctx.redraw();
                    }
                    return;
                }
                if let InputEvent::Key {
                    key, down: true, ..
                } = &event.event
                {
                    let count = self.inner.item_count();
                    if count == 0 {
                        return;
                    }
                    let cur = self.selected.unwrap_or(0).min(count - 1);
                    let next = match key {
                        Key::Down => Some((cur + 1).min(count - 1)),
                        Key::Up => Some(cur.saturating_sub(1)),
                        Key::Home => Some(0usize),
                        Key::End => Some(count - 1),
                        Key::PageDown => Some((cur + 10).min(count - 1)),
                        Key::PageUp => Some(cur.saturating_sub(10)),
                        _ => None,
                    };
                    if let Some(n) = next {
                        self.reveal(n);
                        ctx.emit(Action::Selected(n));
                        ctx.consume();
                        ctx.redraw();
                    }
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if ctx.bounds.width <= 0.0 || ctx.bounds.height <= 0.0 {
            return;
        }
        let content = content_rect(ctx.bounds, self.padding);
        self.layout_rows(&ctx.font, ctx.bounds);

        // Tick only realized rows (O(visible), never O(item_count)).
        let stretch = self.scroll_ease.over.stretch;
        let indices: Vec<usize> = self.realized.keys().copied().collect();
        for idx in indices {
            let Some(child_ctx_opt) = self.realized.get_mut(&idx).map(|row| {
                let bounds = Rect::new(
                    row.bounds.x,
                    row.bounds.y - stretch,
                    row.bounds.width,
                    row.bounds.height,
                );
                let mut child_ctx = EventCtx::new(
                    bounds,
                    content,
                    ctx.focused && self.focused_row == Some(idx),
                    self.hovered_row == Some(idx),
                    self.pressed_row == Some(idx),
                    ctx.enabled,
                    ctx.font.clone(),
                );
                row.widget.tick(&mut child_ctx, dt);
                child_ctx
            }) else {
                continue;
            };
            let mut child_ctx = child_ctx_opt;
            self.apply_child_ctx(idx, &mut child_ctx, ctx);
        }

        if content.height <= 0.0 {
            return;
        }

        let before = self.inner.scroll_offset();
        let max = self.inner.max_offset(content.height.max(1.0));
        let speed = Appearance::motion_speed();
        let next = self.scroll_ease.step(before, dt, speed).clamp(0.0, max);
        let moved_scroll = (next - before).abs() > 0.001;
        if moved_scroll {
            self.inner.pan_by(next - before);
            self.layout_rows(&ctx.font, ctx.bounds);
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
}
