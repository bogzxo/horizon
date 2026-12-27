use crate::scratch::Scratch;
use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::Font;
use horizon_input::Key;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::hash::Hash;

/// Modifier state used by keyboard interaction models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SelectionMode {
    #[default]
    Single,
    Multiple,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortDirection {
    #[default]
    None,
    Asc,
    Desc,
}

impl SortDirection {
    pub fn toggle(self) -> Self {
        match self {
            Self::None | Self::Desc => Self::Asc,
            Self::Asc => Self::Desc,
        }
    }

    pub fn is_active(self) -> bool {
        !matches!(self, Self::None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VirtualRange {
    pub start: usize,
    pub end: usize,
    /// Pixel offset of `start` from the content origin.
    pub offset_y: f32,
}

impl VirtualRange {
    pub const fn empty() -> Self {
        Self {
            start: 0,
            end: 0,
            offset_y: 0.0,
        }
    }

    pub fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    pub fn is_empty(&self) -> bool {
        self.start >= self.end
    }
}

/// Computes the visible row range for a virtualized list.
///
/// `scroll_y` is clamped to the valid content range. `overscan` adds extra
/// rows on both sides to reduce pop-in during scrolling.
pub fn visible_range(
    item_count: usize,
    row_height: f32,
    viewport_height: f32,
    scroll_y: f32,
    overscan: usize,
) -> VirtualRange {
    if item_count == 0 || row_height <= 0.0 || viewport_height <= 0.0 {
        return VirtualRange::empty();
    }
    let total_height = item_count as f32 * row_height;
    let max_scroll = (total_height - viewport_height).max(0.0);
    let scroll_y = scroll_y.clamp(0.0, max_scroll);
    let start = ((scroll_y / row_height).floor() as usize).min(item_count.saturating_sub(1));
    let visible = ((viewport_height / row_height).ceil() as usize).saturating_add(1);
    let start = start.saturating_sub(overscan);
    let end = (start + visible + overscan * 2).min(item_count);
    VirtualRange {
        start,
        end,
        offset_y: start as f32 * row_height,
    }
}

/// Clamps scroll position so `index` is visible.
pub fn scroll_to_reveal(index: usize, row_height: f32, viewport_height: f32, scroll_y: f32) -> f32 {
    if row_height <= 0.0 || viewport_height <= 0.0 {
        return 0.0;
    }
    let item_top = index as f32 * row_height;
    let item_bottom = item_top + row_height;
    let mut scroll_y = scroll_y.max(0.0);
    if item_top < scroll_y {
        scroll_y = item_top;
    } else if item_bottom > scroll_y + viewport_height {
        scroll_y = item_bottom - viewport_height;
    }
    scroll_y.max(0.0)
}

fn normalize_selection(selected: &mut Vec<usize>) {
    selected.sort_unstable();
    selected.dedup();
}

fn toggle_selection(selected: &mut Vec<usize>, index: usize) {
    if let Some(pos) = selected.iter().position(|&i| i == index) {
        selected.remove(pos);
    } else {
        selected.push(index);
        normalize_selection(selected);
    }
}

/// Outcome from a list-like keyboard interaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListOutcome {
    None,
    SelectionChanged,
    Activated(usize),
}

const LIST_WHEEL_ROWS: f32 = 3.0;
const LIST_SCROLL_RATE: f32 = 22.0;

/// A virtualized, filterable single/multi-select list model.
#[derive(Debug, Clone)]
pub struct ListBox<T> {
    pub text_size: f32,
    items: Vec<T>,
    visible: Vec<usize>,
    selected: Vec<usize>,
    anchor: Option<usize>,
    cursor: Option<usize>,
    selection_mode: SelectionMode,
    filter: String,
    row_height: f32,
    /// Whether the row height was set, rather than the theme's.
    row_height_set: bool,
    /// How tall a row is as the theme says, kept apart from a row height that was set.
    theme_row_height: f32,
    viewport_height: f32,
    scroll_y: f32,
    /// Target top row (row units, may be fractional for precise scroll).
    top_row: f32,
    /// Displayed top row (row units), eased toward `top_row`.
    shown_row: f32,
    overscan: usize,
    /// Whether odd rows receive an alternating background tint (off by default, matching C# `ListBox`).
    alternating_rows: bool,
}

impl<T> Default for ListBox<T> {
    fn default() -> Self {
        Self {
            text_size: 13.0,
            items: Vec::new(),
            visible: Vec::new(),
            selected: Vec::new(),
            anchor: None,
            cursor: None,
            selection_mode: SelectionMode::Single,
            filter: String::new(),
            row_height: 24.0,
            row_height_set: false,
            theme_row_height: 24.0,
            viewport_height: 200.0,
            scroll_y: 0.0,
            top_row: 0.0,
            shown_row: 0.0,
            overscan: 1,
            alternating_rows: false,
        }
    }
}

impl<T> ListBox<T> {
    pub fn new(items: Vec<T>) -> Self {
        let visible = (0..items.len()).collect();
        let cursor = if items.is_empty() { None } else { Some(0) };
        Self {
            items,
            visible,
            cursor,
            ..Self::default()
        }
    }

    pub fn items(&self) -> &[T] {
        &self.items
    }

    pub fn items_mut(&mut self) -> &mut [T] {
        &mut self.items
    }

    pub fn alternating_rows(&self) -> bool {
        self.alternating_rows
    }

    pub fn set_alternating_rows(&mut self, alternating: bool) {
        self.alternating_rows = alternating;
    }

    pub fn with_alternating_rows(mut self, alternating: bool) -> Self {
        self.alternating_rows = alternating;
        self
    }

    pub fn set_items(&mut self, items: Vec<T>) {
        self.items = items;
        self.clear_filter();
        self.selected.clear();
        self.cursor = if self.visible.is_empty() {
            None
        } else {
            Some(0)
        };
        self.anchor = self.cursor;
        self.scroll_y = 0.0;
    }

    pub fn push_item(&mut self, item: T) {
        let index = self.items.len();
        self.items.push(item);
        if self.filter.is_empty() {
            self.visible.push(index);
            if self.cursor.is_none() {
                self.cursor = Some(0);
                self.anchor = Some(0);
            }
        }
    }

    pub fn selection_mode(&self) -> SelectionMode {
        self.selection_mode
    }

    pub fn set_selection_mode(&mut self, mode: SelectionMode) {
        self.selection_mode = mode;
        if mode == SelectionMode::Single {
            if let Some(first) = self.selected.first().copied() {
                self.selected.clear();
                self.selected.push(first);
            }
        }
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// Filters items using a case-insensitive substring match against the key
    /// returned by `key_fn`.
    pub fn set_filter(&mut self, query: impl Into<String>, key_fn: impl Fn(&T) -> &str) {
        self.filter = query.into();
        let needle = self.filter.to_lowercase();
        self.visible = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                if needle.is_empty() || key_fn(item).to_lowercase().contains(&needle) {
                    Some(i)
                } else {
                    None
                }
            })
            .collect();
        self.reconcile_cursor();
    }

    /// Filters items with an arbitrary predicate.
    pub fn refilter_with(&mut self, mut predicate: impl FnMut(&T) -> bool) {
        self.visible = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| if predicate(item) { Some(i) } else { None })
            .collect();
        self.reconcile_cursor();
    }

    pub fn clear_filter(&mut self) {
        self.filter.clear();
        self.visible = (0..self.items.len()).collect();
        self.reconcile_cursor();
    }

    fn reconcile_cursor(&mut self) {
        let old_cursor_item = self.cursor.and_then(|c| self.visible_item(c));
        self.selected.retain(|i| *i < self.items.len());
        if self.visible.is_empty() {
            self.cursor = None;
            self.anchor = None;
            self.scroll_y = 0.0;
            return;
        }
        let new_cursor = old_cursor_item
            .and_then(|item| self.visible.iter().position(|&i| i == item))
            .unwrap_or_else(|| self.cursor.unwrap_or(0).min(self.visible.len() - 1));
        self.cursor = Some(new_cursor);
        self.anchor = Some(new_cursor);
        self.ensure_cursor_visible();
    }

    pub fn visible_indices(&self) -> &[usize] {
        &self.visible
    }

    pub fn visible_len(&self) -> usize {
        self.visible.len()
    }

    pub fn visible_item(&self, visible_row: usize) -> Option<usize> {
        self.visible.get(visible_row).copied()
    }

    pub fn selected_indices(&self) -> &[usize] {
        &self.selected
    }

    pub fn is_selected(&self, item_index: usize) -> bool {
        self.selected.binary_search(&item_index).is_ok()
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }

    pub fn select_only(&mut self, item_index: usize) {
        if item_index < self.items.len() {
            self.selected.clear();
            self.selected.push(item_index);
            if let Some(row) = self.visible.iter().position(|&i| i == item_index) {
                self.cursor = Some(row);
                self.anchor = Some(row);
                self.ensure_cursor_visible();
            }
        }
    }

    pub fn select_visible_row(&mut self, visible_row: usize, modifiers: Modifiers) {
        let Some(item_index) = self.visible_item(visible_row) else {
            return;
        };
        match self.selection_mode {
            SelectionMode::Single => {
                self.selected.clear();
                self.selected.push(item_index);
                self.anchor = Some(visible_row);
            }
            SelectionMode::Multiple => {
                if modifiers.shift {
                    let anchor = self.anchor.unwrap_or(visible_row);
                    let (start, end) = if anchor <= visible_row {
                        (anchor, visible_row)
                    } else {
                        (visible_row, anchor)
                    };
                    self.selected = self.visible[start..=end].to_vec();
                    normalize_selection(&mut self.selected);
                } else if modifiers.ctrl {
                    toggle_selection(&mut self.selected, item_index);
                    self.anchor = Some(visible_row);
                } else {
                    self.selected.clear();
                    self.selected.push(item_index);
                    self.anchor = Some(visible_row);
                }
            }
        }
        self.cursor = Some(visible_row);
        self.ensure_cursor_visible();
    }

    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    pub fn current_item(&self) -> Option<usize> {
        self.cursor.and_then(|c| self.visible_item(c))
    }

    pub fn row_height(&self) -> f32 {
        self.row_height
    }

    /// Sets how tall a row is, whatever the theme says.
    pub fn set_row_height(&mut self, row_height: f32) {
        self.row_height = row_height.max(1.0);
        self.row_height_set = true;
        self.sync_scroll_y();
        self.ensure_cursor_visible();
    }

    /// Lets the theme say how tall a row is again, after [`set_row_height`](Self::set_row_height).
    pub fn set_row_height_auto(&mut self) {
        self.row_height_set = false;
        self.row_height = self.theme_row_height;
        self.sync_scroll_y();
        self.ensure_cursor_visible();
    }

    /// Whether the row height was set, rather than the theme's.
    pub fn has_row_height(&self) -> bool {
        self.row_height_set
    }

    /// Takes how tall the theme says a row is. A row height that was set stays; saying it again changes nothing.
    pub fn apply_theme_row_height(&mut self, row_height: f32) {
        self.theme_row_height = if row_height.is_finite() && row_height >= 1.0 {
            row_height
        } else {
            24.0
        };
        if !self.row_height_set {
            self.row_height = self.theme_row_height;
            self.sync_scroll_y();
            self.ensure_cursor_visible();
        }
    }

    pub fn viewport_height(&self) -> f32 {
        self.viewport_height
    }

    pub fn set_viewport_height(&mut self, viewport_height: f32) {
        let next = viewport_height.max(0.0);
        if (self.viewport_height - next).abs() < 0.001 {
            return;
        }
        self.viewport_height = next;
        self.clamp_scroll_rows();
    }

    pub fn scroll_y(&self) -> f32 {
        self.scroll_y
    }

    pub fn top_row(&self) -> f32 {
        self.top_row
    }

    pub fn shown_row(&self) -> f32 {
        self.shown_row
    }

    pub fn max_top_row(&self) -> f32 {
        let rows_per_view = self.viewport_height / self.row_height.max(1.0);
        (self.visible_len() as f32 - rows_per_view).max(0.0)
    }

    fn sync_scroll_y(&mut self) {
        self.scroll_y = self.shown_row * self.row_height.max(1.0);
    }

    fn clamp_scroll_rows(&mut self) {
        let max = self.max_top_row();
        self.top_row = self.top_row.clamp(0.0, max);
        self.shown_row = self.shown_row.clamp(0.0, max);
        self.sync_scroll_y();
    }

    /// Discrete wheel/notch scrolling: 3 rows per notch, independent of row height and display scale.
    pub fn scroll_discrete_notches(&mut self, notches: f32) {
        if self.visible_len() == 0 || notches == 0.0 {
            return;
        }
        let rows = (notches.abs() * LIST_WHEEL_ROWS).round().max(1.0);
        let delta = rows * notches.signum();
        let next = (self.top_row - delta).clamp(0.0, self.max_top_row());
        self.top_row = next;
        self.shown_row = next;
        self.sync_scroll_y();
    }

    /// Precise/trackpad scrolling in pixel units (fractional rows).
    pub fn scroll_precise_pixels(&mut self, delta_pixels: f32) {
        if self.visible_len() == 0 || self.row_height <= 0.0 {
            return;
        }
        let delta_rows = delta_pixels / self.row_height.max(1.0);
        let next = (self.shown_row + delta_rows).clamp(0.0, self.max_top_row());
        self.top_row = next;
        self.shown_row = next;
        self.sync_scroll_y();
    }

    /// Direct pan by pixel delta (finger/drag), fractional rows.
    pub fn scroll_pan_pixels(&mut self, delta_pixels: f32) {
        if self.visible_len() == 0 || self.row_height <= 0.0 {
            return;
        }
        let max = self.max_top_row();
        let next = (self.shown_row + delta_pixels / self.row_height.max(1.0)).clamp(0.0, max);
        self.top_row = next;
        self.shown_row = next;
        self.sync_scroll_y();
    }

    /// Scrollbar thumb drag: row-aligned target (C# parity).
    pub fn scroll_to_bar_position(&mut self, ratio: f32) {
        let max = self.max_top_row();
        let target = (ratio.clamp(0.0, 1.0) * max).round().clamp(0.0, max);
        self.top_row = target;
        self.shown_row = target;
        self.sync_scroll_y();
    }

    /// Advances eased scroll animation. Returns true while still moving.
    pub fn tick_scroll(&mut self, dt: f32, reduced_motion: bool) -> bool {
        let max = self.max_top_row();
        self.top_row = self.top_row.clamp(0.0, max);
        if reduced_motion || dt <= 0.0 {
            self.shown_row = self.top_row;
            self.sync_scroll_y();
            return false;
        }
        let diff = self.top_row - self.shown_row;
        if diff.abs() < 0.01 {
            self.shown_row = self.top_row;
            self.sync_scroll_y();
            return false;
        }
        self.shown_row += diff * (1.0 - (-LIST_SCROLL_RATE * dt).exp());
        if (self.top_row - self.shown_row).abs() < 0.01 {
            self.shown_row = self.top_row;
        }
        self.sync_scroll_y();
        (self.top_row - self.shown_row).abs() >= 0.01
    }

    pub fn set_scroll_y(&mut self, scroll_y: f32) {
        let max_scroll = self.max_scroll();
        let clamped = scroll_y.clamp(0.0, max_scroll);
        self.scroll_y = clamped;
        self.shown_row = clamped / self.row_height.max(1.0);
        self.top_row = self.shown_row;
    }

    pub fn max_scroll(&self) -> f32 {
        (self.visible_len() as f32 * self.row_height - self.viewport_height).max(0.0)
    }

    pub fn content_height(&self) -> f32 {
        self.visible_len() as f32 * self.row_height
    }

    pub fn set_scroll_from_bar(&mut self, mouse_y: f32, track_top: f32, track_h: f32) {
        let content = self.content_height();
        let max_scroll = self.max_scroll();
        if max_scroll <= 0.0 || track_h <= 0.0 {
            self.scroll_y = 0.0;
            self.top_row = 0.0;
            self.shown_row = 0.0;
            return;
        }
        let safe_track = track_h.max(0.0);
        let thumb_h = (self.viewport_height / content * safe_track)
            .clamp(18.0_f32.min(safe_track), safe_track);
        let usable = (track_h - thumb_h).max(1.0);
        let rel = ((mouse_y - track_top) - thumb_h * 0.5) / usable;
        self.scroll_to_bar_position(rel.clamp(0.0, 1.0));
    }

    pub fn overscan(&self) -> usize {
        self.overscan
    }

    pub fn set_overscan(&mut self, overscan: usize) {
        self.overscan = overscan;
    }

    pub fn virtual_range(&self) -> VirtualRange {
        visible_range(
            self.visible_len(),
            self.row_height,
            self.viewport_height,
            self.scroll_y,
            self.overscan,
        )
    }

    pub fn ensure_cursor_visible(&mut self) {
        if let Some(cursor) = self.cursor {
            let rows_per_view = (self.viewport_height / self.row_height.max(1.0))
                .floor()
                .max(1.0);
            let cursor = cursor as f32;
            let mut changed = false;
            if cursor < self.top_row {
                self.top_row = cursor;
                changed = true;
            } else if cursor >= self.top_row + rows_per_view {
                self.top_row = cursor - rows_per_view + 1.0;
                changed = true;
            }
            self.clamp_scroll_rows();
            if changed {
                // Reveal immediately so keyboard/selection visibility is consistent.
                self.shown_row = self.top_row;
                self.sync_scroll_y();
            }
        }
    }

    fn move_cursor(&mut self, target: usize, modifiers: Modifiers) -> ListOutcome {
        if self.visible.is_empty() {
            return ListOutcome::None;
        }
        let target = target.min(self.visible.len() - 1);
        let previous = self.cursor;
        self.cursor = Some(target);
        match self.selection_mode {
            SelectionMode::Single => {
                let item = self.visible[target];
                self.selected.clear();
                self.selected.push(item);
                self.anchor = Some(target);
            }
            SelectionMode::Multiple => {
                if modifiers.shift {
                    let anchor = self.anchor.unwrap_or(target);
                    select_range_visible(&self.visible, &mut self.selected, anchor, target);
                } else if !modifiers.ctrl {
                    let item = self.visible[target];
                    self.selected.clear();
                    self.selected.push(item);
                    self.anchor = Some(target);
                }
                // ctrl-move without shift moves cursor but preserves selection/anchor
            }
        }
        self.ensure_cursor_visible();
        if previous != self.cursor {
            ListOutcome::SelectionChanged
        } else {
            ListOutcome::None
        }
    }

    /// Handles keyboard navigation/activation. Returns the outcome.
    pub fn handle_key(&mut self, key: Key, modifiers: Modifiers) -> ListOutcome {
        if self.visible.is_empty() {
            return match key {
                Key::Escape => {
                    self.clear_selection();
                    ListOutcome::SelectionChanged
                }
                _ => ListOutcome::None,
            };
        }
        let cursor = self.cursor.unwrap_or(0);
        let page = ((self.viewport_height / self.row_height).floor() as usize).max(1);
        match key {
            Key::Up => self.move_cursor(cursor.saturating_sub(1), modifiers),
            Key::Down => self.move_cursor(cursor.saturating_add(1), modifiers),
            Key::Home => self.move_cursor(0, modifiers),
            Key::End => self.move_cursor(self.visible.len() - 1, modifiers),
            Key::PageUp => self.move_cursor(cursor.saturating_sub(page), modifiers),
            Key::PageDown => self.move_cursor(cursor.saturating_add(page), modifiers),
            Key::Enter => self
                .current_item()
                .map(ListOutcome::Activated)
                .unwrap_or(ListOutcome::None),
            Key::Space => {
                if self.selection_mode == SelectionMode::Multiple {
                    if let Some(item) = self.current_item() {
                        toggle_selection(&mut self.selected, item);
                        if let Some(c) = self.cursor {
                            self.anchor = Some(c);
                        }
                        return ListOutcome::SelectionChanged;
                    }
                }
                self.current_item()
                    .map(ListOutcome::Activated)
                    .unwrap_or(ListOutcome::None)
            }
            Key::A if modifiers.ctrl && self.selection_mode == SelectionMode::Multiple => {
                self.selected = self.visible.clone();
                normalize_selection(&mut self.selected);
                ListOutcome::SelectionChanged
            }
            Key::Escape => {
                if !self.selected.is_empty() {
                    self.clear_selection();
                    ListOutcome::SelectionChanged
                } else {
                    ListOutcome::None
                }
            }
            _ => ListOutcome::None,
        }
    }
}

fn select_range_visible(
    visible: &[usize],
    selected: &mut Vec<usize>,
    anchor: usize,
    target: usize,
) {
    let (start, end) = if anchor <= target {
        (anchor, target)
    } else {
        (target, anchor)
    };
    *selected = visible[start..=end].to_vec();
    normalize_selection(selected);
}

/// How a column's text sits in its cells.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

impl Align {
    /// The share of the room left over beside the text that goes before it.
    pub fn factor(self) -> f32 {
        match self {
            Self::Left => 0.0,
            Self::Center => 0.5,
            Self::Right => 1.0,
        }
    }
}

/// How the cells of a column are compared when it is sorted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SortKind {
    /// By number when both cells read as one (`$1,200`, `45%`, `3.5M`), by text otherwise.
    #[default]
    Auto,
    /// As text, ignoring case, with runs of digits compared by their value (`item 2` before `item 10`).
    Text,
    /// As numbers. A cell that doesn't read as one comes before the ones that do.
    Number,
}

/// What one cell looks different in. Anything left `None` is the table's own.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CellStyle {
    /// The color of the cell's text.
    pub color: Option<Color>,
    /// A color filled in behind the cell, under the text.
    pub background: Option<Color>,
}

impl CellStyle {
    pub fn colored(color: Color) -> Self {
        Self {
            color: Some(color),
            background: None,
        }
    }

    pub fn on(background: Color) -> Self {
        Self {
            color: None,
            background: Some(background),
        }
    }

    pub fn with_color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    pub fn with_background(mut self, background: Color) -> Self {
        self.background = Some(background);
        self
    }
}

/// Column definition for [`Table`].
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub id: String,
    pub title: String,
    /// The width the column has, or the width it starts from when it also has a `flex`.
    pub width: f32,
    pub min_width: f32,
    pub max_width: f32,
    pub resizable: bool,
    pub sortable: bool,
    pub sort_direction: SortDirection,
    /// How the text of the header and the cells sits in the column.
    pub align: Align,
    /// The share of the room the columns don't take that this one takes (or gives back, when they take more than
    /// there is), from its `width`. `0.0` keeps the column at its width.
    pub flex: f32,
    /// How the cells of the column are compared by [`cell_ordering`] when it is sorted.
    pub sort_kind: SortKind,
}

impl Column {
    pub fn new(id: impl Into<String>, title: impl Into<String>, width: f32) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            width: width.max(1.0),
            min_width: 24.0,
            max_width: f32::MAX,
            resizable: true,
            sortable: true,
            sort_direction: SortDirection::None,
            align: Align::Left,
            flex: 0.0,
            sort_kind: SortKind::Auto,
        }
    }

    pub fn with_align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// Makes the column share the room left over, by this weight.
    pub fn with_flex(mut self, flex: f32) -> Self {
        self.flex = if flex.is_finite() { flex.max(0.0) } else { 0.0 };
        self
    }

    pub fn with_sort_kind(mut self, kind: SortKind) -> Self {
        self.sort_kind = kind;
        self
    }

    pub fn with_min_width(mut self, min_width: f32) -> Self {
        self.min_width = min_width.max(1.0);
        self.width = self.width.max(self.min_width);
        self
    }

    pub fn with_max_width(mut self, max_width: f32) -> Self {
        self.max_width = max_width.max(self.min_width);
        self.width = self.width.min(self.max_width);
        self
    }

    pub fn with_resizable(mut self, resizable: bool) -> Self {
        self.resizable = resizable;
        self
    }

    pub fn with_sortable(mut self, sortable: bool) -> Self {
        self.sortable = sortable;
        self
    }

    pub fn clamp_width(&self, width: f32) -> f32 {
        width.clamp(self.min_width, self.max_width)
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = self.clamp_width(width);
    }
}

/// Sort state for a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortState {
    pub column: usize,
    pub direction: SortDirection,
}

/// Outcome from table keyboard interaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableOutcome {
    None,
    SelectionChanged,
    Activated(usize),
    SortChanged(SortState),
}

/// A virtualized, sortable, filterable table model.
#[derive(Debug, Clone)]
pub struct Table<T> {
    columns: Vec<Column>,
    rows: Vec<T>,
    visible: Vec<usize>,
    /// Every row, in the order the table is sorted in. The rows in sight are the ones of it the filter lets through.
    order: Vec<usize>,
    /// Whether the filter lets each row through.
    included: Vec<bool>,
    selected: Vec<usize>,
    anchor: Option<usize>,
    cursor: Option<usize>,
    selection_mode: SelectionMode,
    filter: String,
    row_height: f32,
    /// Whether the row height was set rather than followed from the text scale.
    row_height_set: bool,
    /// The scale of the text, `0.0` for the default.
    text_scale: f32,
    /// Whether the first column stays at the left edge while the rest scroll sideways.
    freeze_first: bool,
    /// What the theme says a row is tall before the text scale, and how much bigger than the default its text is.
    /// Kept apart from `text_scale`, so a theme that changes again replaces them rather than adding to them.
    theme_row_height: f32,
    theme_text: f32,
    viewport_height: f32,
    scroll_y: f32,
    viewport_width: f32,
    scroll_x: f32,
    overscan: usize,
    sort: Option<SortState>,
}

/// How tall a row is when nothing says, at the default text scale.
pub const DEFAULT_ROW_HEIGHT: f32 = 28.0;

impl<T> Default for Table<T> {
    fn default() -> Self {
        Self {
            columns: Vec::new(),
            rows: Vec::new(),
            visible: Vec::new(),
            order: Vec::new(),
            included: Vec::new(),
            selected: Vec::new(),
            anchor: None,
            cursor: None,
            selection_mode: SelectionMode::Single,
            filter: String::new(),
            row_height: DEFAULT_ROW_HEIGHT,
            row_height_set: false,
            text_scale: 0.0,
            freeze_first: true,
            theme_row_height: DEFAULT_ROW_HEIGHT,
            theme_text: 1.0,
            viewport_height: 240.0,
            scroll_y: 0.0,
            viewport_width: 0.0,
            scroll_x: 0.0,
            overscan: 1,
            sort: None,
        }
    }
}

impl<T> Table<T> {
    pub fn new(columns: Vec<Column>, rows: Vec<T>) -> Self {
        let visible: Vec<usize> = (0..rows.len()).collect();
        let cursor = if rows.is_empty() { None } else { Some(0) };
        Self {
            columns,
            order: visible.clone(),
            included: vec![true; rows.len()],
            visible,
            rows,
            cursor,
            ..Self::default()
        }
    }

    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    pub fn columns_mut(&mut self) -> &mut [Column] {
        &mut self.columns
    }

    pub fn column(&self, index: usize) -> Option<&Column> {
        self.columns.get(index)
    }

    pub fn column_mut(&mut self, index: usize) -> Option<&mut Column> {
        self.columns.get_mut(index)
    }

    pub fn set_column_width(&mut self, index: usize, width: f32) -> bool {
        if let Some(col) = self.columns.get_mut(index) {
            if col.resizable {
                col.set_width(width);
                return true;
            }
        }
        false
    }

    pub fn resize_column(&mut self, index: usize, delta: f32) -> bool {
        if let Some(col) = self.columns.get_mut(index) {
            if col.resizable {
                let width = col.width + delta;
                col.set_width(width);
                return true;
            }
        }
        false
    }

    /// Moves a column from `from` to `to`. Returns false if indices are invalid.
    pub fn move_column(&mut self, from: usize, to: usize) -> bool {
        if from >= self.columns.len() || to >= self.columns.len() {
            return false;
        }
        if from == to {
            return true;
        }
        let col = self.columns.remove(from);
        self.columns.insert(to, col);
        // Keep sort state pointing at the same column id is not possible here since
        // sort stores an index; update the index to follow the moved column.
        if let Some(sort) = self.sort.as_mut() {
            if sort.column == from {
                sort.column = to;
            } else if from < sort.column && to >= sort.column {
                sort.column -= 1;
            } else if from > sort.column && to <= sort.column {
                sort.column += 1;
            }
        }
        true
    }

    pub fn total_column_width(&self) -> f32 {
        self.columns.iter().map(|c| c.width).sum()
    }

    pub fn rows(&self) -> &[T] {
        &self.rows
    }

    pub fn rows_mut(&mut self) -> &mut [T] {
        &mut self.rows
    }

    pub fn set_rows(&mut self, rows: Vec<T>) {
        self.rows = rows;
        self.order = (0..self.rows.len()).collect();
        self.included = vec![true; self.rows.len()];
        self.clear_filter();
        self.selected.clear();
        self.cursor = if self.visible.is_empty() {
            None
        } else {
            Some(0)
        };
        self.anchor = self.cursor;
        self.scroll_y = 0.0;
        self.sort = None;
        for col in &mut self.columns {
            col.sort_direction = SortDirection::None;
        }
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn visible_indices(&self) -> &[usize] {
        &self.visible
    }

    pub fn visible_len(&self) -> usize {
        self.visible.len()
    }

    pub fn visible_row(&self, visible_row: usize) -> Option<usize> {
        self.visible.get(visible_row).copied()
    }

    pub fn visible_row_value(&self, visible_row: usize) -> Option<&T> {
        self.visible_row(visible_row).and_then(|i| self.rows.get(i))
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn set_filter(&mut self, query: impl Into<String>, key_fn: impl Fn(&T) -> &str) {
        self.filter = query.into();
        let needle = self.filter.to_lowercase();
        self.included = self
            .rows
            .iter()
            .map(|row| needle.is_empty() || key_fn(row).to_lowercase().contains(&needle))
            .collect();
        self.rebuild_visible();
        self.reconcile_cursor();
    }

    pub fn refilter_with(&mut self, mut predicate: impl FnMut(&T) -> bool) {
        self.included = self.rows.iter().map(&mut predicate).collect();
        self.rebuild_visible();
        self.reconcile_cursor();
    }

    pub fn clear_filter(&mut self) {
        self.filter.clear();
        self.included = vec![true; self.rows.len()];
        self.rebuild_visible();
        self.reconcile_cursor();
    }

    /// The rows the filter lets through, in the order the table is sorted in. Sorting and filtering are
    /// independent: a table filtered after it was sorted stays sorted.
    fn rebuild_visible(&mut self) {
        let included = &self.included;
        self.visible = self
            .order
            .iter()
            .copied()
            .filter(|&row| included.get(row).copied().unwrap_or(true))
            .collect();
    }

    fn reconcile_cursor(&mut self) {
        let old_cursor_item = self.cursor.and_then(|c| self.visible_row(c));
        self.selected.retain(|i| *i < self.rows.len());
        if self.visible.is_empty() {
            self.cursor = None;
            self.anchor = None;
            self.scroll_y = 0.0;
            return;
        }
        let new_cursor = old_cursor_item
            .and_then(|item| self.visible.iter().position(|&i| i == item))
            .unwrap_or_else(|| self.cursor.unwrap_or(0).min(self.visible.len() - 1));
        self.cursor = Some(new_cursor);
        self.anchor = Some(new_cursor);
        self.ensure_cursor_visible();
    }

    pub fn sort_state(&self) -> Option<SortState> {
        self.sort
    }

    /// Sorts visible rows by the given column. The comparator compares two rows.
    /// Direction is toggled when sorting the same active column unless
    /// `direction` is provided explicitly.
    pub fn sort_by(
        &mut self,
        column: usize,
        direction: Option<SortDirection>,
        mut cmp: impl FnMut(&T, &T) -> Ordering,
    ) -> bool {
        let Some(col) = self.columns.get(column) else {
            return false;
        };
        if !col.sortable {
            return false;
        }
        let direction = direction.unwrap_or_else(|| {
            if self.sort.map(|s| s.column) == Some(column) {
                self.sort.unwrap().direction.toggle()
            } else {
                SortDirection::Asc
            }
        });
        for (i, c) in self.columns.iter_mut().enumerate() {
            c.sort_direction = if i == column {
                direction
            } else {
                SortDirection::None
            };
        }
        self.sort = Some(SortState { column, direction });
        let old_cursor_item = self.cursor.and_then(|c| self.visible_row(c));
        match direction {
            SortDirection::None => {
                self.order.sort_unstable();
            }
            SortDirection::Asc => {
                self.order
                    .sort_by(|&a, &b| cmp(&self.rows[a], &self.rows[b]));
            }
            SortDirection::Desc => {
                self.order
                    .sort_by(|&a, &b| cmp(&self.rows[b], &self.rows[a]));
            }
        }
        self.rebuild_visible();
        if let Some(item) = old_cursor_item {
            self.cursor = self.visible.iter().position(|&i| i == item);
            self.anchor = self.cursor;
        }
        self.ensure_cursor_visible();
        true
    }

    pub fn clear_sort(&mut self) {
        self.sort = None;
        for c in &mut self.columns {
            c.sort_direction = SortDirection::None;
        }
        let old_cursor_item = self.cursor.and_then(|c| self.visible_row(c));
        self.order.sort_unstable();
        self.rebuild_visible();
        if let Some(item) = old_cursor_item {
            self.cursor = self.visible.iter().position(|&i| i == item);
            self.anchor = self.cursor;
        }
        self.ensure_cursor_visible();
    }

    pub fn selection_mode(&self) -> SelectionMode {
        self.selection_mode
    }

    pub fn set_selection_mode(&mut self, mode: SelectionMode) {
        self.selection_mode = mode;
        if mode == SelectionMode::Single {
            if let Some(first) = self.selected.first().copied() {
                self.selected.clear();
                self.selected.push(first);
            }
        }
    }

    pub fn selected_indices(&self) -> &[usize] {
        &self.selected
    }

    pub fn is_selected(&self, row_index: usize) -> bool {
        self.selected.binary_search(&row_index).is_ok()
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }

    pub fn select_only(&mut self, row_index: usize) {
        if row_index < self.rows.len() {
            self.selected.clear();
            self.selected.push(row_index);
            if let Some(row) = self.visible.iter().position(|&i| i == row_index) {
                self.cursor = Some(row);
                self.anchor = Some(row);
                self.ensure_cursor_visible();
            }
        }
    }

    pub fn select_visible_row(&mut self, visible_row: usize, modifiers: Modifiers) {
        let Some(row_index) = self.visible_row(visible_row) else {
            return;
        };
        match self.selection_mode {
            SelectionMode::Single => {
                self.selected.clear();
                self.selected.push(row_index);
                self.anchor = Some(visible_row);
            }
            SelectionMode::Multiple => {
                if modifiers.shift {
                    let anchor = self.anchor.unwrap_or(visible_row);
                    select_range_visible(&self.visible, &mut self.selected, anchor, visible_row);
                } else if modifiers.ctrl {
                    toggle_selection(&mut self.selected, row_index);
                    self.anchor = Some(visible_row);
                } else {
                    self.selected.clear();
                    self.selected.push(row_index);
                    self.anchor = Some(visible_row);
                }
            }
        }
        self.cursor = Some(visible_row);
        self.ensure_cursor_visible();
    }

    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    pub fn current_row(&self) -> Option<usize> {
        self.cursor.and_then(|c| self.visible_row(c))
    }

    pub fn row_height(&self) -> f32 {
        self.row_height
    }

    /// Sets how tall a row is, whatever the text scale. A table that is not told keeps the height of its text
    /// (see [`set_text_scale`](Self::set_text_scale)).
    pub fn set_row_height(&mut self, row_height: f32) {
        self.row_height = if row_height.is_finite() {
            row_height.max(1.0)
        } else {
            DEFAULT_ROW_HEIGHT
        };
        self.row_height_set = true;
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll());
    }

    /// Lets the row height follow the text scale again, after [`set_row_height`](Self::set_row_height).
    pub fn set_row_height_auto(&mut self) {
        self.row_height_set = false;
        self.row_height = (self.theme_row_height * self.scale_of_text())
            .round()
            .max(1.0);
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll());
    }

    /// Whether the row height was set, rather than following the text scale.
    pub fn has_row_height(&self) -> bool {
        self.row_height_set
    }

    /// The scale of the text, `0.0` for the default (1).
    pub fn text_scale(&self) -> f32 {
        self.text_scale
    }

    /// The scale the text is drawn at: what was set, 1 for none.
    pub fn scale_of_text(&self) -> f32 {
        if self.text_scale > 0.0 {
            self.text_scale
        } else {
            1.0
        }
    }

    /// The scale the text is drawn at: the text scale that was set times how much bigger than the default the theme
    /// says text is.
    pub fn text_factor(&self) -> f32 {
        self.scale_of_text() * self.theme_text
    }

    /// How tall a row is before the text scale, as the theme says.
    pub fn theme_row_height(&self) -> f32 {
        self.theme_row_height
    }

    /// Takes what the theme says: the height of a row before the text scale and the size of text over the default.
    /// What was set (`set_row_height`, `set_text_scale`) is kept apart and applies over it, so saying it again, or
    /// saying something else, never compounds. A row height that was set stays.
    pub fn apply_theme(&mut self, row_height: f32, text_ratio: f32) {
        self.theme_row_height = if row_height.is_finite() && row_height >= 1.0 {
            row_height
        } else {
            DEFAULT_ROW_HEIGHT
        };
        self.theme_text = if text_ratio.is_finite() && text_ratio > 0.0 {
            text_ratio
        } else {
            1.0
        };
        if !self.row_height_set {
            self.set_row_height_auto();
        }
    }

    /// Scales the text of the header and the cells, `0.0` (or anything that is not a size) for the default. A
    /// row height that was not set follows it, so the rows keep room for their text.
    pub fn set_text_scale(&mut self, scale: f32) {
        self.text_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            0.0
        };
        if !self.row_height_set {
            self.set_row_height_auto();
        }
    }

    /// Whether the first column stays at the left edge as the rest scroll across.
    pub fn freeze_first(&self) -> bool {
        self.freeze_first
    }

    pub fn set_freeze_first(&mut self, freeze: bool) {
        self.freeze_first = freeze;
    }

    /// How wide the frozen column is in `widths`, 0 when the first column is not frozen.
    pub fn frozen_width(&self, widths: &[f32]) -> f32 {
        if self.freeze_first {
            widths.first().copied().unwrap_or(0.0)
        } else {
            0.0
        }
    }

    pub fn viewport_height(&self) -> f32 {
        self.viewport_height
    }

    /// Sets how tall the rows' area is. The view stays where it was scrolled to (only held to what can be
    /// scrolled to), a table resized under a reader doesn't jump back to its selected row.
    pub fn set_viewport_height(&mut self, viewport_height: f32) {
        let viewport_height = if viewport_height.is_finite() {
            viewport_height.max(0.0)
        } else {
            0.0
        };
        if (viewport_height - self.viewport_height).abs() > f32::EPSILON {
            self.viewport_height = viewport_height;
            self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll());
        }
    }

    /// How wide the area of the columns is.
    pub fn viewport_width(&self) -> f32 {
        self.viewport_width
    }

    pub fn set_viewport_width(&mut self, viewport_width: f32) {
        self.viewport_width = if viewport_width.is_finite() {
            viewport_width.max(0.0)
        } else {
            0.0
        };
        self.scroll_x = self.scroll_x.clamp(0.0, self.max_scroll_x());
    }

    /// How far the columns are scrolled sideways.
    pub fn scroll_x(&self) -> f32 {
        self.scroll_x
    }

    pub fn set_scroll_x(&mut self, scroll_x: f32) {
        self.scroll_x = if scroll_x.is_finite() {
            scroll_x.clamp(0.0, self.max_scroll_x())
        } else {
            0.0
        };
    }

    /// The farthest the columns can be scrolled sideways: what the widths of the columns come to past the room.
    /// Columns that flex take the room instead of scrolling, so a table with one has nothing to scroll sideways.
    pub fn max_scroll_x(&self) -> f32 {
        if self.columns.iter().any(|column| column.flex > 0.0) {
            return 0.0;
        }
        (self.total_column_width() - self.viewport_width).max(0.0)
    }

    /// The widths the columns take in `available`. Columns without a `flex` keep their width. The ones with
    /// share what the others leave (or give back what they take beyond it), in proportion to their flex and from
    /// their width, but never past their minimum and maximum width.
    pub fn resolved_widths(&self, available: f32) -> Vec<f32> {
        let mut widths: Vec<f32> = self.columns.iter().map(|c| c.width).collect();
        let weights: Vec<f32> = self.columns.iter().map(|c| c.flex.max(0.0)).collect();
        if weights.iter().all(|w| *w <= 0.0) || !available.is_finite() {
            return widths;
        }
        let mut open: Vec<usize> = (0..widths.len()).filter(|&i| weights[i] > 0.0).collect();
        let mut left = available - widths.iter().sum::<f32>();
        // A column held at its limit leaves what it couldn't take to the others.
        while left.abs() > 0.01 && !open.is_empty() {
            let total: f32 = open.iter().map(|&i| weights[i]).sum();
            if total <= 0.0 {
                break;
            }
            let mut moved = 0.0f32;
            let mut still = Vec::with_capacity(open.len());
            for &i in &open {
                let column = &self.columns[i];
                let want = widths[i] + left * weights[i] / total;
                let got = want.clamp(column.min_width, column.max_width);
                moved += got - widths[i];
                widths[i] = got;
                if (got - want).abs() <= 0.001 {
                    still.push(i);
                }
            }
            if moved.abs() <= 0.001 {
                break;
            }
            left -= moved;
            open = still;
        }
        widths
    }

    /// The columns in sight, as indices, for a table that is wider than its view.
    pub fn visible_columns(&self, widths: &[f32]) -> std::ops::Range<usize> {
        let left = self.scroll_x;
        let right = self.scroll_x + self.viewport_width;
        let mut start = widths.len();
        let mut end = 0usize;
        let mut at = 0.0f32;
        for (index, width) in widths.iter().enumerate() {
            if at + width > left && at < right {
                start = start.min(index);
                end = index + 1;
            }
            at += width;
        }
        if start >= end { 0..0 } else { start..end }
    }

    /// Replaces the rows with new ones the way a live table needs: the view stays where it was, the sort and what
    /// was selected stay. A row is the same row if `key` says so, so a row that moved (it sorts elsewhere now, or
    /// rows came in above it) stays selected and stays the current one. Anything the filter did is undone, and the
    /// order is the order of the new rows until the caller sorts them again by the sort this returns, if the table
    /// was sorted. `T` doesn't say how to compare itself, only the caller knows.
    pub fn replace_rows<K: Eq + Hash>(
        &mut self,
        rows: Vec<T>,
        key: impl Fn(&T) -> K,
    ) -> Option<SortState> {
        let selected: HashSet<K> = self
            .selected
            .iter()
            .filter_map(|&i| self.rows.get(i))
            .map(&key)
            .collect();
        let current = self
            .cursor
            .and_then(|c| self.visible_row(c))
            .and_then(|i| self.rows.get(i))
            .map(&key);
        let anchor = self
            .anchor
            .and_then(|c| self.visible_row(c))
            .and_then(|i| self.rows.get(i))
            .map(&key);

        self.rows = rows;
        self.order = (0..self.rows.len()).collect();
        self.included = vec![true; self.rows.len()];
        self.filter.clear();
        self.rebuild_visible();

        self.selected = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| selected.contains(&key(row)))
            .map(|(i, _)| i)
            .collect();
        if self.selection_mode == SelectionMode::Single {
            self.selected.truncate(1);
        }
        let find = |wanted: Option<K>| -> Option<usize> {
            let wanted = wanted?;
            self.visible
                .iter()
                .position(|&i| key(&self.rows[i]) == wanted)
        };
        let fallback = if self.visible.is_empty() {
            None
        } else {
            self.cursor.map(|c| c.min(self.visible.len() - 1))
        };
        self.cursor = find(current).or(fallback);
        self.anchor = find(anchor).or(self.cursor);
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll());
        self.sort
    }

    pub fn scroll_y(&self) -> f32 {
        self.scroll_y
    }

    pub fn set_scroll_y(&mut self, scroll_y: f32) {
        let max_scroll = self.max_scroll();
        self.scroll_y = scroll_y.clamp(0.0, max_scroll);
    }

    pub fn max_scroll(&self) -> f32 {
        (self.visible_len() as f32 * self.row_height - self.viewport_height).max(0.0)
    }

    pub fn content_height(&self) -> f32 {
        self.visible_len() as f32 * self.row_height
    }

    pub fn set_scroll_from_bar(&mut self, mouse_y: f32, track_top: f32, track_h: f32) {
        let content = self.content_height();
        let max_scroll = self.max_scroll();
        if max_scroll <= 0.0 || track_h <= 0.0 {
            self.scroll_y = 0.0;
            return;
        }
        let safe_track = track_h.max(0.0);
        let thumb_h = (self.viewport_height / content * safe_track)
            .clamp(18.0_f32.min(safe_track), safe_track);
        let usable = (track_h - thumb_h).max(1.0);
        let rel = ((mouse_y - track_top) - thumb_h * 0.5) / usable;
        self.scroll_y = (rel.clamp(0.0, 1.0) * max_scroll).clamp(0.0, max_scroll);
    }

    pub fn set_overscan(&mut self, overscan: usize) {
        self.overscan = overscan;
    }

    pub fn virtual_range(&self) -> VirtualRange {
        visible_range(
            self.visible_len(),
            self.row_height,
            self.viewport_height,
            self.scroll_y,
            self.overscan,
        )
    }

    pub fn ensure_cursor_visible(&mut self) {
        if let Some(cursor) = self.cursor {
            self.scroll_y =
                scroll_to_reveal(cursor, self.row_height, self.viewport_height, self.scroll_y);
            self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll());
        }
    }

    fn move_cursor(&mut self, target: usize, modifiers: Modifiers) -> TableOutcome {
        if self.visible.is_empty() {
            return TableOutcome::None;
        }
        let target = target.min(self.visible.len() - 1);
        let previous = self.cursor;
        self.cursor = Some(target);
        match self.selection_mode {
            SelectionMode::Single => {
                let item = self.visible[target];
                self.selected.clear();
                self.selected.push(item);
                self.anchor = Some(target);
            }
            SelectionMode::Multiple => {
                if modifiers.shift {
                    let anchor = self.anchor.unwrap_or(target);
                    select_range_visible(&self.visible, &mut self.selected, anchor, target);
                } else if !modifiers.ctrl {
                    let item = self.visible[target];
                    self.selected.clear();
                    self.selected.push(item);
                    self.anchor = Some(target);
                }
            }
        }
        self.ensure_cursor_visible();
        if previous != self.cursor {
            TableOutcome::SelectionChanged
        } else {
            TableOutcome::None
        }
    }

    pub fn handle_key(&mut self, key: Key, modifiers: Modifiers) -> TableOutcome {
        if self.visible.is_empty() {
            return match key {
                Key::Escape => {
                    self.clear_selection();
                    TableOutcome::SelectionChanged
                }
                _ => TableOutcome::None,
            };
        }
        let cursor = self.cursor.unwrap_or(0);
        let page = ((self.viewport_height / self.row_height).floor() as usize).max(1);
        match key {
            Key::Up => self.move_cursor(cursor.saturating_sub(1), modifiers),
            Key::Down => self.move_cursor(cursor.saturating_add(1), modifiers),
            Key::Home => self.move_cursor(0, modifiers),
            Key::End => self.move_cursor(self.visible.len() - 1, modifiers),
            Key::PageUp => self.move_cursor(cursor.saturating_sub(page), modifiers),
            Key::PageDown => self.move_cursor(cursor.saturating_add(page), modifiers),
            Key::Enter => self
                .current_row()
                .map(TableOutcome::Activated)
                .unwrap_or(TableOutcome::None),
            Key::Space => {
                if self.selection_mode == SelectionMode::Multiple {
                    if let Some(item) = self.current_row() {
                        toggle_selection(&mut self.selected, item);
                        if let Some(c) = self.cursor {
                            self.anchor = Some(c);
                        }
                        return TableOutcome::SelectionChanged;
                    }
                }
                self.current_row()
                    .map(TableOutcome::Activated)
                    .unwrap_or(TableOutcome::None)
            }
            Key::A if modifiers.ctrl && self.selection_mode == SelectionMode::Multiple => {
                self.selected = self.visible.clone();
                normalize_selection(&mut self.selected);
                TableOutcome::SelectionChanged
            }
            Key::Escape => {
                if !self.selected.is_empty() {
                    self.clear_selection();
                    TableOutcome::SelectionChanged
                } else {
                    TableOutcome::None
                }
            }
            _ => TableOutcome::None,
        }
    }
}

/// A tab entry for [`TabStrip`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabItem<T = String> {
    pub id: T,
    pub label: String,
    /// Optional icon name from the shared Codicon set (C# `StripTab.Icon`). Empty for none.
    pub icon: String,
    pub closable: bool,
    pub disabled: bool,
    /// The title is in italics, as that of a tab which the next file takes over.
    pub slanted: bool,
    /// What is in it isn't saved yet. Only a [`TabFace`](crate::lists::TabFace) shows it.
    pub unsaved: bool,
}

impl<T> TabItem<T> {
    pub fn new(id: T, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            icon: String::new(),
            closable: true,
            disabled: false,
            slanted: false,
            unsaved: false,
        }
    }

    pub fn with_unsaved(mut self, unsaved: bool) -> Self {
        self.unsaved = unsaved;
        self
    }

    pub fn with_slanted(mut self, slanted: bool) -> Self {
        self.slanted = slanted;
        self
    }

    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = icon.into();
        self
    }

    pub fn with_closable(mut self, closable: bool) -> Self {
        self.closable = closable;
        self
    }

    pub fn with_disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// Outcome from tab strip keyboard interaction or commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabOutcome {
    None,
    Activated(usize),
    Closed(usize),
    Reordered { from: usize, to: usize },
}

/// Model for a tab strip with reorder and close behavior.
#[derive(Debug, Clone)]
pub struct TabStrip<T = String> {
    pub(crate) drag: crate::panels::TabDrag,
    tabs: Vec<TabItem<T>>,
    active: Option<usize>,
    /// Multiplier on the default text size, 0 for the default.
    text_scale: f32,
    /// The most a tab is wide, its title cut short in the middle past that. 0 for as wide as its title.
    max_tab_width: f32,
    /// How far the row of tabs is scrolled left, in layout units.
    scroll_x: f32,
    /// How much bigger than the default the theme says text is; apart from `text_scale`, which applies over it.
    theme_text: f32,
    /// Whether an inactive tab that is cut off at an edge of the strip is left out, drawn and hit.
    hide_clipped: bool,
    /// Where the pointer is while a tab is being dragged, what the autoscroll at the edges follows.
    pub(crate) drag_pointer: Option<(f32, f32)>,
    /// The time the pointer has held a strip's edge, for the steps the autoscroll takes when motion is reduced.
    pub(crate) edge_clock: f32,
    /// The active tab, tab count and strip width the active tab was last brought into sight for.
    pub(crate) revealed: (Option<usize>, usize, f32),
    /// How far the tabs could scroll when last laid out; what the wheel asks about.
    pub(crate) scroll_room: f32,
    /// The tab whose close box the pointer is over, lit while it is.
    pub(crate) hovered_close: Option<usize>,
    /// The tab the pointer is over, for a face that shows more of it then.
    pub(crate) hovered: Option<usize>,
    /// How a tab looks, for a program that draws them itself.
    pub(crate) face: Option<crate::lists::TabFace>,
    /// Extra space reserved at the trailing (right) edge for toolbar controls so tabs never slide under them.
    trailing_inset: f32,
    /// Where the active tab's indicator is, in the row's own coordinates (apart from its scroll): the left end and
    /// the width, eased toward the active tab.
    pub(crate) indicator: Option<(f32, f32)>,
}

/// Persist identities independently of localized titles and current positions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabStripState<T = String> {
    pub order: Vec<T>,
    pub active: Option<T>,
}

impl<T: Clone + Eq> TabStrip<T> {
    pub fn save_state(&self) -> TabStripState<T> {
        TabStripState {
            order: self.tabs.iter().map(|t| t.id.clone()).collect(),
            active: self.active_tab().map(|t| t.id.clone()),
        }
    }
    /// Append newly available tabs. Reject ambiguous or missing identities before changing anything.
    pub fn restore_state(&mut self, state: &TabStripState<T>) -> bool {
        if self.drag.active()
            || self
                .tabs
                .iter()
                .enumerate()
                .any(|(i, t)| self.tabs[..i].iter().any(|v| v.id == t.id))
            || state.order.iter().enumerate().any(|(i, id)| {
                state.order[..i].contains(id) || !self.tabs.iter().any(|t| t.id == *id)
            })
            || state
                .active
                .as_ref()
                .is_some_and(|id| !self.tabs.iter().any(|t| t.id == *id && !t.disabled))
        {
            return false;
        }
        for (to, id) in state.order.iter().enumerate() {
            let from = self.tabs.iter().position(|t| t.id == *id).unwrap();
            self.move_tab(from, to);
        }
        self.active = state
            .active
            .as_ref()
            .and_then(|id| self.tabs.iter().position(|t| t.id == *id))
            .or_else(|| self.tabs.iter().position(|t| !t.disabled));
        self.drag = Default::default();
        true
    }
}

impl<T> Default for TabStrip<T> {
    fn default() -> Self {
        Self {
            drag: Default::default(),
            tabs: Vec::new(),
            active: None,
            text_scale: 0.0,
            max_tab_width: 0.0,
            scroll_x: 0.0,
            theme_text: 1.0,
            hide_clipped: false,
            drag_pointer: None,
            edge_clock: 0.0,
            revealed: (None, 0, 0.0),
            scroll_room: 0.0,
            hovered_close: None,
            hovered: None,
            face: None,
            trailing_inset: 0.0,
            indicator: None,
        }
    }
}

impl<T> TabStrip<T> {
    pub fn new(tabs: Vec<TabItem<T>>) -> Self {
        let active = tabs.iter().position(|t| !t.disabled);
        Self {
            tabs,
            active,
            drag: Default::default(),
            text_scale: 0.0,
            max_tab_width: 0.0,
            scroll_x: 0.0,
            theme_text: 1.0,
            hide_clipped: false,
            drag_pointer: None,
            edge_clock: 0.0,
            revealed: (None, 0, 0.0),
            scroll_room: 0.0,
            hovered_close: None,
            hovered: None,
            face: None,
            trailing_inset: 0.0,
            indicator: None,
        }
    }

    /// Multiplier on the default text size; 0 is the default.
    pub fn text_scale(&self) -> f32 {
        self.text_scale
    }

    /// The multiplier that is applied: 1 for the default.
    pub fn scale_of_text(&self) -> f32 {
        if self.text_scale > 0.0 {
            self.text_scale
        } else {
            1.0
        }
    }

    /// Sets the text scale. Zero, negative and non-finite values restore the default.
    pub fn set_text_scale(&mut self, scale: f32) {
        self.text_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            0.0
        };
    }

    pub fn with_text_scale(mut self, scale: f32) -> Self {
        self.set_text_scale(scale);
        self
    }

    /// The scale the text is drawn at: the text scale that was set times the theme's.
    pub fn text_factor(&self) -> f32 {
        self.scale_of_text() * self.theme_text
    }

    /// Whether inactive tabs that are only partly in sight at the strip's edges are left out, drawn and hit.
    pub fn hide_clipped_tabs(&self) -> bool {
        self.hide_clipped
    }

    pub fn set_hide_clipped_tabs(&mut self, hide: bool) {
        self.hide_clipped = hide;
    }

    pub fn with_hide_clipped_tabs(mut self, hide: bool) -> Self {
        self.hide_clipped = hide;
        self
    }

    /// Takes the theme's size of text over the default. Saying it again never compounds.
    pub fn apply_theme(&mut self, text_ratio: f32) {
        self.theme_text = if text_ratio.is_finite() && text_ratio > 0.0 {
            text_ratio
        } else {
            1.0
        };
    }

    /// Lets the program draw the tabs.
    pub fn set_face(&mut self, face: crate::lists::TabFace) {
        self.face = Some(face);
    }

    pub fn trailing_inset(&self) -> f32 {
        self.trailing_inset
    }

    pub fn set_trailing_inset(&mut self, inset: f32) {
        self.trailing_inset = if inset.is_finite() && inset > 0.0 {
            inset
        } else {
            0.0
        };
    }

    pub fn with_trailing_inset(mut self, inset: f32) -> Self {
        self.set_trailing_inset(inset);
        self
    }

    /// The most a tab is wide, 0 for as wide as its title.
    pub fn max_tab_width(&self) -> f32 {
        self.max_tab_width
    }

    /// Sets the widest a tab gets; a longer title is cut short in the middle so its start and end still show.
    /// Zero, negative and non-finite values lift the limit.
    pub fn set_max_tab_width(&mut self, width: f32) {
        self.max_tab_width = if width.is_finite() && width > 0.0 {
            width
        } else {
            0.0
        };
    }

    pub fn with_max_tab_width(mut self, width: f32) -> Self {
        self.set_max_tab_width(width);
        self
    }

    /// How far the tabs are scrolled along when they don't fit, as last set. The widget keeps it inside
    /// what the strip's width and the tabs allow.
    pub fn scroll_x(&self) -> f32 {
        self.scroll_x
    }

    pub fn set_scroll_x(&mut self, scroll: f32) {
        self.scroll_x = if scroll.is_finite() {
            scroll.max(0.0)
        } else {
            0.0
        };
    }

    pub fn tabs(&self) -> &[TabItem<T>] {
        &self.tabs
    }

    pub fn tabs_mut(&mut self) -> &mut [TabItem<T>] {
        &mut self.tabs
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn active(&self) -> Option<usize> {
        self.active
    }

    pub fn active_tab(&self) -> Option<&TabItem<T>> {
        self.active.and_then(|i| self.tabs.get(i))
    }

    pub fn set_active(&mut self, index: usize) -> bool {
        if let Some(tab) = self.tabs.get(index) {
            if !tab.disabled {
                self.active = Some(index);
                return true;
            }
        }
        false
    }

    pub fn activate_next(&mut self) -> Option<usize> {
        self.activate_relative(true)
    }

    pub fn activate_prev(&mut self) -> Option<usize> {
        self.activate_relative(false)
    }

    fn activate_relative(&mut self, forward: bool) -> Option<usize> {
        if self.tabs.is_empty() {
            self.active = None;
            return None;
        }
        let len = self.tabs.len();
        let start = self.active.unwrap_or(0);
        for step in 1..=len {
            let idx = if forward {
                (start + step) % len
            } else {
                (start + len - (step % len)) % len
            };
            if !self.tabs[idx].disabled {
                self.active = Some(idx);
                return self.active;
            }
        }
        None
    }

    pub fn activate_first(&mut self) -> Option<usize> {
        let idx = self.tabs.iter().position(|t| !t.disabled);
        if let Some(i) = idx {
            self.active = Some(i);
        }
        idx
    }

    pub fn activate_last(&mut self) -> Option<usize> {
        let idx = self.tabs.iter().rposition(|t| !t.disabled);
        if let Some(i) = idx {
            self.active = Some(i);
        }
        idx
    }

    /// Reorders a tab. `to` is the destination index in the list after removal.
    pub fn move_tab(&mut self, from: usize, to: usize) -> bool {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            return false;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = self.active.map(|active| {
            if active == from {
                to
            } else if from < active && to >= active {
                active - 1
            } else if from > active && to <= active {
                active + 1
            } else {
                active
            }
        });
        true
    }

    /// Closes a tab if it exists and is closable. Returns the closed tab.
    pub fn close_tab(&mut self, index: usize) -> Option<TabItem<T>> {
        let closable = self.tabs.get(index).map(|t| t.closable).unwrap_or(false);
        if !closable {
            return None;
        }
        let removed = self.tabs.remove(index);
        self.active = match self.active {
            None => None,
            Some(active) if index < active => Some(active - 1),
            Some(active) if index > active => Some(active),
            Some(_) => {
                // Closed the active tab: prefer same index, then previous.
                if self.tabs.is_empty() {
                    None
                } else {
                    let next = index.min(self.tabs.len() - 1);
                    Some(next)
                }
            }
        };
        if let Some(active) = self.active {
            if self.tabs.get(active).map(|t| t.disabled).unwrap_or(false) {
                // Try to find a non-disabled neighbor.
                let right = (active..self.tabs.len()).find(|&i| !self.tabs[i].disabled);
                let left = (0..active).rev().find(|&i| !self.tabs[i].disabled);
                self.active = right.or(left);
            }
        }
        Some(removed)
    }

    pub fn close_active(&mut self) -> Option<TabItem<T>> {
        self.active.and_then(|i| self.close_tab(i))
    }

    pub fn handle_key(&mut self, key: Key, modifiers: Modifiers) -> TabOutcome {
        match key {
            Key::Left if modifiers.ctrl && modifiers.shift => {
                if let Some(from) = self.active {
                    let to = if from == 0 {
                        self.tabs.len() - 1
                    } else {
                        from - 1
                    };
                    if self.move_tab(from, to) {
                        return TabOutcome::Reordered { from, to };
                    }
                }
                TabOutcome::None
            }
            Key::Right if modifiers.ctrl && modifiers.shift => {
                if let Some(from) = self.active {
                    let to = (from + 1) % self.tabs.len().max(1);
                    if self.move_tab(from, to) {
                        return TabOutcome::Reordered { from, to };
                    }
                }
                TabOutcome::None
            }
            Key::Left => self
                .activate_prev()
                .map(TabOutcome::Activated)
                .unwrap_or(TabOutcome::None),
            Key::Right => self
                .activate_next()
                .map(TabOutcome::Activated)
                .unwrap_or(TabOutcome::None),
            Key::Home => self
                .activate_first()
                .map(TabOutcome::Activated)
                .unwrap_or(TabOutcome::None),
            Key::End => self
                .activate_last()
                .map(TabOutcome::Activated)
                .unwrap_or(TabOutcome::None),
            Key::Delete | Key::W if key == Key::Delete || modifiers.ctrl => {
                if let Some(index) = self.active {
                    if self.close_tab(index).is_some() {
                        return TabOutcome::Closed(index);
                    }
                }
                TabOutcome::None
            }
            Key::Enter => self
                .active
                .map(TabOutcome::Activated)
                .unwrap_or(TabOutcome::None),
            _ => TabOutcome::None,
        }
    }
}

/// Outcome from dropdown keyboard interaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropdownOutcome {
    None,
    Opened,
    Closed,
    HighlightChanged,
    SelectionChanged(usize),
    FilterChanged,
}

/// A filterable dropdown/select model.
#[derive(Debug, Clone)]
pub struct Dropdown<T> {
    pub text_size: f32,
    max_rows: usize,
    first: usize,
    items: Vec<T>,
    visible: Vec<usize>,
    selected: Option<usize>,
    highlighted: Option<usize>,
    open: bool,
    filter: String,
    pub(crate) swipe: horizon_input::SwipeSteps,
}

impl<T> Default for Dropdown<T> {
    fn default() -> Self {
        Self {
            text_size: 13.0,
            max_rows: 8,
            first: 0,
            items: Vec::new(),
            visible: Vec::new(),
            selected: None,
            highlighted: None,
            open: false,
            filter: String::new(),
            swipe: horizon_input::SwipeSteps::default(),
        }
    }
}

impl<T> Dropdown<T> {
    pub fn max_rows(&self) -> usize {
        self.max_rows
    }
    pub fn set_max_rows(&mut self, rows: usize) {
        self.max_rows = rows.max(1);
        self.reveal_highlight();
    }
    /// Index in the filtered list, independent of the hovered row.
    pub fn first_visible(&self) -> usize {
        self.first
            .min(self.visible_len().saturating_sub(self.max_rows))
    }
    pub(crate) fn scroll_rows(&mut self, rows: isize) {
        self.first = self
            .first_visible()
            .saturating_add_signed(rows)
            .min(self.visible_len().saturating_sub(self.max_rows));
    }
    pub(crate) fn reveal_highlight(&mut self) {
        let i = self.highlighted.unwrap_or(0);
        self.first = self
            .first_visible()
            .min(i)
            .max(i.saturating_sub(self.max_rows - 1));
    }

    pub fn new(items: Vec<T>) -> Self {
        let visible = (0..items.len()).collect();
        Self {
            items,
            visible,
            ..Self::default()
        }
    }

    pub fn items(&self) -> &[T] {
        &self.items
    }

    pub fn set_items(&mut self, items: Vec<T>) {
        self.items = items;
        self.selected = None;
        self.filter.clear();
        self.visible = (0..self.items.len()).collect();
        self.highlighted = if self.visible.is_empty() {
            None
        } else {
            Some(0)
        };
        self.open = false;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self) {
        if self.open {
            return;
        }
        self.open = true;
        self.sync_highlight_to_selection();
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open();
        }
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn selected_item(&self) -> Option<&T> {
        self.selected.and_then(|i| self.items.get(i))
    }

    pub fn set_selected(&mut self, index: usize) -> bool {
        if index >= self.items.len() {
            return false;
        }
        self.selected = Some(index);
        self.sync_highlight_to_selection();
        true
    }

    pub fn clear_selection(&mut self) {
        self.selected = None;
        self.highlighted = if self.visible.is_empty() {
            None
        } else {
            Some(0)
        };
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn set_filter(&mut self, query: impl Into<String>, key_fn: impl Fn(&T) -> &str) {
        self.filter = query.into();
        let needle = self.filter.to_lowercase();
        self.visible = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                if needle.is_empty() || key_fn(item).to_lowercase().contains(&needle) {
                    Some(i)
                } else {
                    None
                }
            })
            .collect();
        self.sync_highlight_to_selection();
    }

    pub fn refilter_with(&mut self, mut predicate: impl FnMut(&T) -> bool) {
        self.visible = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| if predicate(item) { Some(i) } else { None })
            .collect();
        self.sync_highlight_to_selection();
    }

    pub fn clear_filter(&mut self) {
        self.filter.clear();
        self.visible = (0..self.items.len()).collect();
        self.sync_highlight_to_selection();
    }

    pub fn push_filter_char(&mut self, ch: char, key_fn: impl Fn(&T) -> &str) {
        self.filter.push(ch);
        let filter = self.filter.clone();
        self.set_filter(filter, key_fn);
    }

    pub fn pop_filter_char(&mut self, key_fn: impl Fn(&T) -> &str) -> bool {
        if self.filter.pop().is_none() {
            return false;
        }
        let filter = self.filter.clone();
        self.set_filter(filter, key_fn);
        true
    }

    pub fn visible_indices(&self) -> &[usize] {
        &self.visible
    }

    pub fn visible_len(&self) -> usize {
        self.visible.len()
    }

    pub fn highlighted(&self) -> Option<usize> {
        self.highlighted
    }

    pub fn highlighted_item(&self) -> Option<usize> {
        self.highlighted.and_then(|i| self.visible.get(i).copied())
    }

    pub fn set_highlighted_visible(&mut self, visible_row: usize) -> bool {
        if visible_row < self.visible.len() {
            self.highlighted = Some(visible_row);
            return true;
        }
        false
    }

    fn sync_highlight_to_selection(&mut self) {
        self.sync_highlight();
        self.reveal_highlight();
    }
    fn sync_highlight(&mut self) {
        if self.visible.is_empty() {
            self.highlighted = None;
            return;
        }
        if let Some(sel) = self.selected {
            if let Some(pos) = self.visible.iter().position(|&i| i == sel) {
                self.highlighted = Some(pos);
                return;
            }
        }
        self.highlighted = Some(self.highlighted.unwrap_or(0).min(self.visible.len() - 1));
    }

    /// Whether an open list keeps a key although it changes nothing, as an arrow does at its last entry. The arrows would
    /// else go on to what lies behind the list.
    pub(crate) fn keeps(&self, key: Key) -> bool {
        self.open && matches!(key, Key::Up | Key::Down | Key::Left | Key::Right | Key::Home | Key::End)
    }

    fn move_highlight(&mut self, delta: i32) -> DropdownOutcome {
        if self.visible.is_empty() {
            self.highlighted = None;
            return DropdownOutcome::None;
        }
        let len = self.visible.len() as i32;
        let current = self.highlighted.unwrap_or(0) as i32;
        let next = (current + delta).clamp(0, len - 1) as usize;
        if self.highlighted == Some(next) {
            return DropdownOutcome::None;
        }
        self.highlighted = Some(next);
        DropdownOutcome::HighlightChanged
    }

    fn commit_highlight(&mut self) -> DropdownOutcome {
        let Some(item) = self.highlighted_item() else {
            self.open = false;
            return DropdownOutcome::Closed;
        };
        let changed = self.selected != Some(item);
        self.selected = Some(item);
        self.open = false;
        if changed {
            DropdownOutcome::SelectionChanged(item)
        } else {
            DropdownOutcome::Closed
        }
    }

    pub fn handle_key(&mut self, key: Key, _modifiers: Modifiers) -> DropdownOutcome {
        match key {
            Key::Escape => {
                if self.open {
                    self.open = false;
                    DropdownOutcome::Closed
                } else {
                    DropdownOutcome::None
                }
            }
            Key::Enter => {
                if self.open {
                    self.commit_highlight()
                } else {
                    self.open();
                    DropdownOutcome::Opened
                }
            }
            Key::Space => {
                if self.open {
                    self.commit_highlight()
                } else {
                    self.open();
                    DropdownOutcome::Opened
                }
            }
            Key::Down => {
                if !self.open {
                    self.open();
                    self.sync_highlight_to_selection();
                    return DropdownOutcome::Opened;
                }
                self.move_highlight(1)
            }
            Key::Up => {
                if !self.open {
                    self.open();
                    self.sync_highlight_to_selection();
                    return DropdownOutcome::Opened;
                }
                self.move_highlight(-1)
            }
            Key::Home => {
                if !self.open {
                    return DropdownOutcome::None;
                }
                if self.visible.is_empty() {
                    return DropdownOutcome::None;
                }
                if self.highlighted == Some(0) {
                    return DropdownOutcome::None;
                }
                self.highlighted = Some(0);
                DropdownOutcome::HighlightChanged
            }
            Key::End => {
                if !self.open {
                    return DropdownOutcome::None;
                }
                if self.visible.is_empty() {
                    return DropdownOutcome::None;
                }
                let last = self.visible.len() - 1;
                if self.highlighted == Some(last) {
                    return DropdownOutcome::None;
                }
                self.highlighted = Some(last);
                DropdownOutcome::HighlightChanged
            }
            Key::Tab => {
                if self.open {
                    self.open = false;
                    DropdownOutcome::Closed
                } else {
                    DropdownOutcome::None
                }
            }
            _ => DropdownOutcome::None,
        }
    }
}

/// Compares two cells of a table as their column's [`SortKind`] says.
pub fn cell_ordering(a: &str, b: &str, kind: SortKind) -> Ordering {
    match kind {
        SortKind::Text => natural_ordering(a, b),
        SortKind::Number => match (parse_cell_number(a), parse_cell_number(b)) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            (None, Some(_)) => Ordering::Less,
            (Some(_), None) => Ordering::Greater,
            (None, None) => natural_ordering(a, b),
        },
        SortKind::Auto => match (parse_cell_number(a), parse_cell_number(b)) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            _ => natural_ordering(a, b),
        },
    }
}

/// Reads a cell as a number: `1,200`, `$3.5M`, `45%`, `(12)` for minus twelve, `-7k`. The suffixes `k`, `m` and
/// `b` are thousands, millions and billions; a percent sign is left out, as the number's order is the same.
pub fn parse_cell_number(cell: &str) -> Option<f64> {
    let text = cell.trim();
    let (text, bracketed) = match text.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        Some(inner) => (inner.trim(), true),
        None => (text, false),
    };
    let mut chars = text.chars().peekable();
    let mut negative = bracketed;
    if let Some(&sign) = chars.peek() {
        if sign == '-' || sign == '\u{2212}' {
            negative = !negative;
            chars.next();
        } else if sign == '+' {
            chars.next();
        }
    }
    while chars
        .peek()
        .is_some_and(|c| matches!(c, '$' | '\u{20ac}' | '\u{a3}' | '\u{a5}'))
    {
        chars.next();
    }
    let mut digits = String::new();
    let mut seen_digit = false;
    while let Some(&c) = chars.peek() {
        match c {
            '0'..='9' => {
                seen_digit = true;
                digits.push(c);
            }
            '.' if !digits.contains('.') => digits.push(c),
            ',' | '_' if seen_digit => {}
            _ => break,
        }
        chars.next();
    }
    if !seen_digit {
        return None;
    }
    let mut value: f64 = digits.parse().ok()?;
    let rest: String = chars.collect();
    let rest = rest.trim();
    let scale = match rest.to_ascii_lowercase().as_str() {
        "" | "%" => 1.0,
        "k" | "k%" => 1e3,
        "m" | "mm" | "m%" => 1e6,
        "b" | "bn" | "b%" => 1e9,
        _ => return None,
    };
    value *= scale;
    Some(if negative { -value } else { value })
}

/// Text order that ignores case and puts runs of digits by their value, so `row 2` comes before `row 10`.
pub fn natural_ordering(a: &str, b: &str) -> Ordering {
    let mut left = a.chars().peekable();
    let mut right = b.chars().peekable();
    loop {
        match (left.peek().copied(), right.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut run_x = String::new();
                while let Some(c) = left.next_if(|c| c.is_ascii_digit()) {
                    run_x.push(c);
                }
                let mut run_y = String::new();
                while let Some(c) = right.next_if(|c| c.is_ascii_digit()) {
                    run_y.push(c);
                }
                let (run_x, run_y) = (run_x.trim_start_matches('0'), run_y.trim_start_matches('0'));
                let order = run_x.len().cmp(&run_y.len()).then_with(|| run_x.cmp(run_y));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                left.next();
                right.next();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_range_computes_visible_window() {
        let range = visible_range(100, 20.0, 60.0, 0.0, 1);
        assert_eq!(range.start, 0);
        assert_eq!(range.end, 6); // ceil(60/20)=3 visible rows + 1 lookahead + 2*overscan
        assert_eq!(range.offset_y, 0.0);

        let range = visible_range(100, 20.0, 60.0, 45.0, 1);
        // scroll 45 / 20 = 2.25 -> start 2, minus overscan = 1
        assert_eq!(range.start, 1);
        assert!(range.end > range.start);
        assert_eq!(range.offset_y, 20.0);
    }

    #[test]
    fn virtual_range_clamps_scroll_and_handles_empty() {
        assert!(visible_range(0, 20.0, 100.0, 0.0, 0).is_empty());
        let range = visible_range(5, 10.0, 100.0, 999.0, 0);
        assert_eq!(range.start, 0);
        assert_eq!(range.end, 5);
    }

    #[test]
    fn scroll_to_reveal_moves_only_when_needed() {
        assert_eq!(scroll_to_reveal(0, 20.0, 60.0, 40.0), 0.0);
        assert_eq!(scroll_to_reveal(5, 20.0, 60.0, 0.0), 60.0);
        assert_eq!(scroll_to_reveal(2, 20.0, 60.0, 30.0), 30.0);
    }

    #[test]
    fn listbox_filter_and_selection() {
        let mut list = ListBox::new(vec!["Alpha", "Beta", "Gamma", "Delta"]);
        list.set_filter("al", |s| s);
        assert_eq!(list.visible_indices(), &[0]); // Alpha
        list.clear_filter();

        list.set_filter("mm", |s| s);
        assert_eq!(list.visible_indices(), &[2]); // Gamma

        list.clear_filter();
        list.set_filter("ta", |s| s);
        assert_eq!(list.visible_indices(), &[1, 3]); // Beta, Delta

        list.select_visible_row(1, Modifiers::default());
        assert_eq!(list.selected_indices(), &[3]);
        assert_eq!(list.current_item(), Some(3));

        list.clear_filter();
        assert_eq!(list.visible_len(), 4);
        // selection is preserved
        assert_eq!(list.selected_indices(), &[3]);
    }

    #[test]
    fn listbox_multi_select_shift_and_ctrl() {
        let mut list = ListBox::new(vec!["A", "B", "C", "D"]);
        list.set_selection_mode(SelectionMode::Multiple);
        list.select_visible_row(1, Modifiers::default());
        list.select_visible_row(
            3,
            Modifiers {
                shift: true,
                ..Default::default()
            },
        );
        assert_eq!(list.selected_indices(), &[1, 2, 3]);

        list.select_visible_row(
            0,
            Modifiers {
                ctrl: true,
                ..Default::default()
            },
        );
        assert_eq!(list.selected_indices(), &[0, 1, 2, 3]);
        list.select_visible_row(
            2,
            Modifiers {
                ctrl: true,
                ..Default::default()
            },
        );
        assert_eq!(list.selected_indices(), &[0, 1, 3]);
    }

    #[test]
    fn listbox_keyboard_navigation_and_activation() {
        let mut list = ListBox::new(vec!["A", "B", "C"]);
        list.set_row_height(10.0);
        list.set_viewport_height(10.0);
        assert_eq!(
            list.handle_key(Key::Down, Modifiers::default()),
            ListOutcome::SelectionChanged
        );
        assert_eq!(list.current_item(), Some(1));
        assert_eq!(list.scroll_y(), 10.0);

        assert_eq!(
            list.handle_key(Key::End, Modifiers::default()),
            ListOutcome::SelectionChanged
        );
        assert_eq!(list.current_item(), Some(2));

        assert_eq!(
            list.handle_key(Key::Home, Modifiers::default()),
            ListOutcome::SelectionChanged
        );
        assert_eq!(list.current_item(), Some(0));

        assert_eq!(
            list.handle_key(Key::Enter, Modifiers::default()),
            ListOutcome::Activated(0)
        );
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Row {
        name: &'static str,
        age: u32,
    }

    fn sample_table() -> Table<Row> {
        Table::new(
            vec![
                Column::new("name", "Name", 120.0),
                Column::new("age", "Age", 60.0),
            ],
            vec![
                Row {
                    name: "Charlie",
                    age: 30,
                },
                Row {
                    name: "Alice",
                    age: 40,
                },
                Row {
                    name: "Bob",
                    age: 20,
                },
            ],
        )
    }

    #[test]
    fn table_sorting_toggles_and_sorts_visible_rows() {
        let mut table = sample_table();
        let changed = table.sort_by(0, None, |a, b| a.name.cmp(b.name));
        assert!(changed);
        assert_eq!(
            table.sort_state(),
            Some(SortState {
                column: 0,
                direction: SortDirection::Asc
            })
        );
        let names: Vec<_> = table
            .visible_indices()
            .iter()
            .map(|&i| table.rows()[i].name)
            .collect();
        assert_eq!(names, vec!["Alice", "Bob", "Charlie"]);

        table.sort_by(0, None, |a, b| a.name.cmp(b.name));
        assert_eq!(table.columns()[0].sort_direction, SortDirection::Desc);
        let names: Vec<_> = table
            .visible_indices()
            .iter()
            .map(|&i| table.rows()[i].name)
            .collect();
        assert_eq!(names, vec!["Charlie", "Bob", "Alice"]);

        table.sort_by(1, Some(SortDirection::Asc), |a, b| a.age.cmp(&b.age));
        let ages: Vec<_> = table
            .visible_indices()
            .iter()
            .map(|&i| table.rows()[i].age)
            .collect();
        assert_eq!(ages, vec![20, 30, 40]);
        assert_eq!(table.columns()[0].sort_direction, SortDirection::None);
        assert_eq!(table.columns()[1].sort_direction, SortDirection::Asc);
    }

    #[test]
    fn table_column_width_resize_and_move() {
        let mut table = sample_table();
        assert!(table.resize_column(0, 30.0));
        assert_eq!(table.columns()[0].width, 150.0);

        assert!(table.set_column_width(0, 5.0));
        assert_eq!(table.columns()[0].width, 24.0); // min clamp

        table.columns_mut()[1].max_width = 80.0;
        assert!(table.resize_column(1, 100.0));
        assert_eq!(table.columns()[1].width, 80.0);

        // sort by column 1 then move it to front; sort state should follow.
        table.sort_by(1, Some(SortDirection::Asc), |a, b| a.age.cmp(&b.age));
        assert!(table.move_column(1, 0));
        assert_eq!(table.columns()[0].id, "age");
        assert_eq!(
            table.sort_state(),
            Some(SortState {
                column: 0,
                direction: SortDirection::Asc
            })
        );
    }

    #[test]
    fn table_filter_selection_and_keyboard() {
        let mut table = sample_table();
        table.set_row_height(10.0);
        table.set_viewport_height(20.0);
        table.set_filter("a", |row| row.name);
        // Charlie, Alice (original indices 0,1) - Bob filtered out
        let names: Vec<_> = table
            .visible_indices()
            .iter()
            .map(|&i| table.rows()[i].name)
            .collect();
        assert_eq!(names, vec!["Charlie", "Alice"]);

        assert_eq!(
            table.handle_key(Key::Down, Modifiers::default()),
            TableOutcome::SelectionChanged
        );
        assert_eq!(table.current_row(), Some(1)); // Alice (original index 1)

        table.set_selection_mode(SelectionMode::Multiple);
        // Down already selected Alice in multi mode; Space toggles it off.
        assert_eq!(
            table.handle_key(Key::Space, Modifiers::default()),
            TableOutcome::SelectionChanged
        );
        assert!(!table.is_selected(1));
        // Space again toggles it back on.
        assert_eq!(
            table.handle_key(Key::Space, Modifiers::default()),
            TableOutcome::SelectionChanged
        );
        assert!(table.is_selected(1));

        assert_eq!(
            table.handle_key(Key::Enter, Modifiers::default()),
            TableOutcome::Activated(1)
        );
    }

    #[test]
    fn tabstrip_reorder_close_and_keyboard() {
        let mut tabs = TabStrip::new(vec![
            TabItem::new("a", "A"),
            TabItem::new("b", "B"),
            TabItem::new("c", "C"),
        ]);
        assert_eq!(tabs.active(), Some(0));

        assert!(tabs.move_tab(0, 2));
        assert_eq!(tabs.tabs()[2].id, "a");
        assert_eq!(tabs.active(), Some(2)); // active followed moved tab

        assert_eq!(
            tabs.handle_key(Key::Left, Modifiers::default()),
            TabOutcome::Activated(1)
        );
        assert_eq!(tabs.active(), Some(1));

        // ctrl+shift+right reorders active tab
        let out = tabs.handle_key(
            Key::Right,
            Modifiers {
                ctrl: true,
                shift: true,
                ..Default::default()
            },
        );
        assert_eq!(out, TabOutcome::Reordered { from: 1, to: 2 });
        assert_eq!(tabs.tabs()[1].id, "a");
        assert_eq!(tabs.active(), Some(2));

        // close active (currently "c" at index 2)
        let closed = tabs.close_active().unwrap();
        assert_eq!(closed.id, "c");
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs.active(), Some(1));
    }

    #[test]
    fn tabstrip_close_non_closable_and_disabled_navigation() {
        let mut tabs = TabStrip::new(vec![
            TabItem::new("a", "A").with_closable(false),
            TabItem::new("b", "B").with_disabled(true),
            TabItem::new("c", "C"),
        ]);
        assert_eq!(tabs.active(), Some(0));
        assert!(tabs.close_tab(0).is_none());
        assert_eq!(tabs.len(), 3);

        assert_eq!(
            tabs.handle_key(Key::Right, Modifiers::default()),
            TabOutcome::Activated(2)
        );
        assert_eq!(
            tabs.handle_key(Key::Right, Modifiers::default()),
            TabOutcome::Activated(0)
        );
    }

    #[test]
    fn dropdown_open_filter_select_and_keyboard() {
        let mut dd = Dropdown::new(vec!["Apple", "Banana", "Cherry", "Apricot"]);
        assert!(!dd.is_open());

        assert_eq!(
            dd.handle_key(Key::Down, Modifiers::default()),
            DropdownOutcome::Opened
        );
        assert!(dd.is_open());
        assert_eq!(dd.highlighted_item(), Some(0));

        dd.set_filter("ap", |s| s);
        assert_eq!(dd.visible_indices(), &[0, 3]); // Apple, Apricot
        assert_eq!(dd.highlighted_item(), Some(0));

        assert_eq!(
            dd.handle_key(Key::Down, Modifiers::default()),
            DropdownOutcome::HighlightChanged
        );
        assert_eq!(dd.highlighted_item(), Some(3));

        assert_eq!(
            dd.handle_key(Key::Enter, Modifiers::default()),
            DropdownOutcome::SelectionChanged(3)
        );
        assert!(!dd.is_open());
        assert_eq!(dd.selected(), Some(3));
        assert_eq!(dd.selected_item(), Some(&"Apricot"));

        // Escape closes without changing selection
        dd.open();
        dd.handle_key(Key::Down, Modifiers::default());
        assert_eq!(
            dd.handle_key(Key::Escape, Modifiers::default()),
            DropdownOutcome::Closed
        );
        assert_eq!(dd.selected(), Some(3));
    }

    #[test]
    fn dropdown_filter_char_editing() {
        let mut dd = Dropdown::new(vec!["One", "Two", "Three"]);
        dd.push_filter_char('t', |s| s);
        dd.push_filter_char('h', |s| s);
        assert_eq!(dd.filter(), "th");
        assert_eq!(dd.visible_indices(), &[2]);
        assert!(dd.pop_filter_char(|s| s));
        assert_eq!(dd.filter(), "t");
        assert_eq!(dd.visible_indices(), &[1, 2]); // Two, Three
    }
}

/// One segment inside a [`SegmentedControl`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SegmentedItem {
    pub label: String,
    pub icon: String,
    pub tooltip: String,
}

impl SegmentedItem {
    #[must_use]
    pub fn label(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: String::new(),
            tooltip: String::new(),
        }
    }

    #[must_use]
    pub fn icon(icon: impl Into<String>, tooltip: impl Into<String>) -> Self {
        Self {
            label: String::new(),
            icon: icon.into(),
            tooltip: tooltip.into(),
        }
    }

    #[must_use]
    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = icon.into();
        self
    }

    #[must_use]
    pub fn with_tooltip(mut self, tooltip: impl Into<String>) -> Self {
        self.tooltip = tooltip.into();
        self
    }
}

/// `30px` segmented tab/toggle control with a `sunken()` track (`radius 8`, `2px` inset) and a
/// `raised()` `Elevation::E1` thumb gliding via `MotionTokens::spring_snappy()`.
#[derive(Clone, Debug)]
pub struct SegmentedControl {
    items: Vec<SegmentedItem>,
    selected: usize,
    compact: bool,
    hovered: Option<usize>,
    thumb_spring: horizon_tween::UISpring,
    font_px: f32,
}

impl SegmentedControl {
    pub const HEIGHT: f32 = crate::theme::ThemeMetrics::CONTROL_H;
    const TRACK_RADIUS: f32 = 8.0;
    const THUMB_RADIUS: f32 = 6.0;
    const INSET: f32 = 2.0;

    #[must_use]
    pub fn new(items: Vec<SegmentedItem>) -> Self {
        Self {
            items,
            selected: 0,
            compact: false,
            hovered: None,
            thumb_spring: horizon_tween::UISpring::new(0.0),
            font_px: 12.5,
        }
    }

    /// Creates a label-only segmented control from string slices.
    #[must_use]
    pub fn from_labels<S: Into<String>>(labels: impl IntoIterator<Item = S>) -> Self {
        Self::new(labels.into_iter().map(SegmentedItem::label).collect())
    }

    /// Icon-only compact mode (`30px` square-ish cells, tooltips shown on hover).
    #[must_use]
    pub fn with_compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    #[must_use]
    pub fn with_selected(mut self, index: usize) -> Self {
        self.set_selected(index);
        self.thumb_spring.snap(self.selected as f32);
        self
    }

    #[must_use]
    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn set_selected(&mut self, index: usize) {
        if self.items.is_empty() {
            self.selected = 0;
            return;
        }
        self.selected = index.min(self.items.len() - 1);
        self.thumb_spring.set_target(self.selected as f32);
    }

    #[must_use]
    pub fn items(&self) -> &[SegmentedItem] {
        &self.items
    }

    fn cell_widths(&self, font: &Font) -> impl Iterator<Item = f32> {
        self.items
            .iter()
            .map(|item| {
                if self.compact || (item.label.is_empty() && !item.icon.is_empty()) {
                    28.0
                } else {
                    let icon_w = if item.icon.is_empty() { 0.0 } else { 18.0 };
                    let text_w = if item.label.is_empty() {
                        0.0
                    } else {
                        font.measure(&item.label, self.font_px).x
                    };
                    (icon_w + text_w + 20.0).max(36.0)
                }
            })
    }

    fn cell_rects(&self, bounds: Rect, font: &Font) -> Scratch<Rect> {
        if self.items.is_empty() {
            return Scratch::new();
        }
        let inner = Rect::new(
            bounds.x + Self::INSET,
            bounds.y + Self::INSET,
            (bounds.width - Self::INSET * 2.0).max(0.0),
            (bounds.height - Self::INSET * 2.0).max(0.0),
        );
        let total: f32 = self.cell_widths(font).sum();
        let scale = if total > inner.width && total > 0.0 {
            inner.width / total
        } else {
            1.0
        };
        let mut x = inner.x;
        let equal = total <= 0.0;
        let eq_w = inner.width / self.items.len() as f32;
        self.cell_widths(font)
            .map(|w| {
                let cw = if equal { eq_w } else { w * scale };
                let r = Rect::new(x, inner.y, cw, inner.height);
                x += cw;
                r
            })
            .collect()
    }
}

impl crate::Widget for SegmentedControl {
    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<crate::Cursor> {
        Some(crate::Cursor::Pointer)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn tooltip(&self) -> Option<&str> {
        let i = self.hovered?;
        let item = self.items.get(i)?;
        if !item.tooltip.is_empty() {
            Some(item.tooltip.as_str())
        } else if self.compact && !item.label.is_empty() {
            Some(item.label.as_str())
        } else {
            None
        }
    }

    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let total: f32 = self.cell_widths(font).sum();
        Vec2::new(total + Self::INSET * 2.0, Self::HEIGHT)
    }

    fn tick(&mut self, ctx: &mut crate::EventCtx, dt: f32) {
        let target = self.selected as f32;
        let speed = crate::Appearance::motion_speed();
        if speed <= 0.0 {
            self.thumb_spring.snap(target);
            return;
        }
        self.thumb_spring.set_target(target);
        let snappy = crate::motion::MotionTokens::spring_snappy();
        if self.thumb_spring.step_with(
            dt,
            snappy.response,
            snappy.damping_ratio,
            speed,
            horizon_tween::UISpring::POSITION_EPSILON,
        ) {
            ctx.redraw();
        }
    }

    fn paint(&self, ctx: &mut crate::Paint<'_>) {
        let theme = ctx.theme;
        ctx.canvas
            .rounded_rect(ctx.bounds, Self::TRACK_RADIUS, theme.sunken());
        ctx.canvas
            .stroke_rect(ctx.bounds, Self::TRACK_RADIUS, 1.0, theme.hairline());

        let rects = self.cell_rects(ctx.bounds, ctx.font);
        if rects.is_empty() {
            return;
        }
        // Interpolate the thumb rect smoothly between adjacent cells.
        let pos = self
            .thumb_spring
            .value()
            .clamp(0.0, (rects.len() - 1) as f32);
        let i0 = (pos.floor() as usize).min(rects.len() - 1);
        let i1 = (i0 + 1).min(rects.len() - 1);
        let frac = pos - i0 as f32;
        let (r0, r1) = (rects[i0], rects[i1]);
        let thumb = Rect::new(
            r0.x + (r1.x - r0.x) * frac,
            r0.y,
            r0.width + (r1.width - r0.width) * frac,
            r0.height,
        );
        crate::theme::paint_elevation(
            ctx.canvas,
            thumb,
            Self::THUMB_RADIUS,
            theme.raised(),
            crate::theme::Elevation::E1,
            theme,
        );

        let semibold = ctx.font.semibold();
        for (i, (item, r)) in self.items.iter().zip(rects.iter()).enumerate() {
            let active = i == self.selected;
            let hovered = self.hovered == Some(i) && !active;
            if hovered {
                ctx.canvas
                    .rounded_rect(*r, Self::THUMB_RADIUS, theme.hover);
            }
            let ink = if active {
                theme.text
            } else if hovered {
                theme.text
            } else {
                theme.text_dim()
            };
            let show_label = !self.compact && !item.label.is_empty();
            let icon_ch = if !item.icon.is_empty() {
                crate::display::codicon_char(&item.icon)
            } else {
                None
            };
            let text_w = if show_label {
                let f = if active { &semibold } else { ctx.font };
                f.measure(&item.label, self.font_px).x
            } else {
                0.0
            };
            let icon_w = if icon_ch.is_some() { 14.0 } else { 0.0 };
            let gap = if icon_ch.is_some() && show_label {
                5.0
            } else {
                0.0
            };
            let mut x = r.center().x - (icon_w + gap + text_w) * 0.5;
            if let Some(ch) = icon_ch {
                let ir = Rect::new(x.round(), (r.center().y - 7.0).round(), 14.0, 14.0);
                crate::display::draw_codicon(ctx.canvas, ch, ir, ink, ctx.scale);
                x += icon_w + gap;
            }
            if show_label {
                let f = if active { &semibold } else { ctx.font };
                let ty = r.y + (r.height - f.line_height(self.font_px)) * 0.5;
                ctx.canvas
                    .text(f, &item.label, Vec2::new(x, ty), self.font_px, ink);
            }
        }
    }

    fn event(&mut self, ctx: &mut crate::EventCtx, event: &horizon_input::Event) {
        use horizon_input::{InputEvent, Key, MouseButton, Phase};
        let rects = self.cell_rects(ctx.bounds, &ctx.font);
        match &event.event {
            InputEvent::Pointer(p) if p.phase == Phase::Move => {
                let hit = rects.iter().position(|r| r.contains(p.position));
                if hit != self.hovered {
                    self.hovered = hit;
                    ctx.redraw();
                }
            }
            InputEvent::Pointer(p)
                if p.phase == Phase::Down
                    && p.button == MouseButton::Left
                    && ctx.bounds.contains(p.position) =>
            {
                if let Some(hit) = rects.iter().position(|r| r.contains(p.position)) {
                    ctx.focus();
                    if hit != self.selected {
                        self.set_selected(hit);
                        ctx.emit(crate::Action::Changed);
                    }
                    ctx.consume();
                    ctx.redraw();
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if !self.items.is_empty() => {
                let prev = self.selected;
                match key {
                    Key::Left => self.set_selected(self.selected.saturating_sub(1)),
                    Key::Right => {
                        self.set_selected((self.selected + 1).min(self.items.len() - 1));
                    }
                    Key::Home => self.set_selected(0),
                    Key::End => self.set_selected(self.items.len() - 1),
                    _ => return,
                }
                if self.selected != prev {
                    ctx.emit(crate::Action::Changed);
                    ctx.consume();
                    ctx.redraw();
                }
            }
            _ => {}
        }
    }
}

/// `30px` select dropdown widget (`sunken()` shell, `hairline_strong()` border, `chevron-down`
/// Codicon) opening an `Elevation::E2` popup with `32px` rows and a Codicon checkmark on the active item.
#[derive(Clone, Debug)]
pub struct Select {
    model: Dropdown<String>,
    hovered_row: Option<usize>,
    placeholder: String,
    open_age: f32,
}

impl Select {
    pub const HEIGHT: f32 = crate::theme::ThemeMetrics::CONTROL_H;
    const ROW_H: f32 = crate::theme::ThemeMetrics::MENU_ROW_H;
    const PAD: f32 = 6.0;

    #[must_use]
    pub fn new(items: Vec<String>) -> Self {
        let mut model = Dropdown::new(items);
        if !model.items().is_empty() {
            model.set_selected(0);
        }
        Self {
            model,
            hovered_row: None,
            placeholder: "Select...".to_owned(),
            open_age: crate::motion::MotionTokens::DEFAULT.fast,
        }
    }

    #[must_use]
    pub fn with_placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }

    #[must_use]
    pub fn with_selected(mut self, index: usize) -> Self {
        self.model.set_selected(index);
        self
    }

    #[must_use]
    pub fn selected(&self) -> Option<usize> {
        self.model.selected()
    }

    #[must_use]
    pub fn selected_label(&self) -> Option<&str> {
        self.model.selected_item().map(String::as_str)
    }

    pub fn set_selected(&mut self, index: usize) -> bool {
        self.model.set_selected(index)
    }

    pub fn set_items(&mut self, items: Vec<String>) {
        self.model.set_items(items);
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.model.is_open()
    }

    fn popup_rect(&self, bounds: Rect, viewport: Rect) -> Rect {
        let count = self.model.items().len().min(8).max(1);
        let h = count as f32 * Self::ROW_H + Self::PAD * 2.0;
        let w = bounds.width.max(160.0);
        let mut y = bounds.bottom() + 4.0;
        if y + h > viewport.bottom() - 8.0 && bounds.y - 4.0 - h >= viewport.y + 8.0 {
            y = bounds.y - 4.0 - h;
        }
        let x = bounds
            .x
            .min(viewport.right() - 8.0 - w)
            .max(viewport.x + 8.0);
        Rect::new(x, y, w, h.min((viewport.height - 16.0).max(Self::ROW_H)))
    }
}

impl crate::Widget for Select {
    fn opens_with_arrows(&self) -> bool {
        !self.model.is_open()
    }
    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<crate::Cursor> {
        Some(crate::Cursor::Pointer)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let widest = self
            .model
            .items()
            .iter()
            .map(|s| font.measure(s, 13.0).x)
            .fold(font.measure(&self.placeholder, 13.0).x, f32::max);
        Vec2::new((widest + 46.0).max(120.0), Self::HEIGHT)
    }

    fn tick(&mut self, ctx: &mut crate::EventCtx, dt: f32) {
        if self.model.is_open() && self.open_age < crate::motion::MotionTokens::DEFAULT.fast {
            self.open_age =
                (self.open_age + dt.max(0.0)).min(crate::motion::MotionTokens::DEFAULT.fast);
            ctx.redraw();
        }
    }

    fn paint(&self, ctx: &mut crate::Paint<'_>) {
        let theme = ctx.theme;
        let b = ctx.bounds;
        let radius = crate::theme::ThemeMetrics::RADIUS_SM;
        ctx.canvas.rounded_rect(b, radius, theme.sunken());
        let border = if self.model.is_open() || ctx.focus_visible() {
            theme.accent
        } else {
            theme.hairline_strong()
        };
        ctx.canvas.stroke_rect(b, radius, 1.0, border);
        let label = self
            .selected_label()
            .unwrap_or(self.placeholder.as_str());
        let ink = if self.selected_label().is_some() {
            theme.text
        } else {
            theme.text_dim()
        };
        let px = 13.0;
        let ty = b.y + (b.height - ctx.font.line_height(px)) * 0.5;
        ctx.canvas
            .text(ctx.font, label, Vec2::new(b.x + 10.0, ty), px, ink);
        if let Some(ch) = crate::display::codicon_char("chevron-down") {
            let ir = Rect::new(b.right() - 22.0, (b.center().y - 7.0).round(), 14.0, 14.0);
            crate::display::draw_codicon(ctx.canvas, ch, ir, theme.text_dim(), ctx.scale);
        }
    }

    fn overlay_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        self.model
            .is_open()
            .then(|| self.popup_rect(bounds, viewport).expand(crate::theme::Elevation::E2.outset()))
    }

    fn overlay_hit_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        self.model
            .is_open()
            .then(|| self.popup_rect(bounds, viewport))
    }

    fn paint_overlay(&self, ctx: &mut crate::Paint<'_>) {
        if !self.model.is_open() {
            return;
        }
        let theme = ctx.theme;
        let popup = self.popup_rect(ctx.bounds, ctx.viewport);
        let dur = crate::motion::MotionTokens::DEFAULT.fast.max(0.001);
        let e = if crate::Appearance::motion_speed() <= 0.0 {
            1.0
        } else {
            crate::motion::ease_enter((self.open_age / dur).clamp(0.0, 1.0))
        };
        let scale = 0.96 + 0.04 * e;
        let mid = popup.center();
        let xform = glam::Affine2::from_scale_angle_translation(
            Vec2::splat(scale),
            0.0,
            mid * (1.0 - scale),
        );
        ctx.canvas.transformed(xform, |canvas| {
            canvas.with_opacity(e, |canvas| {
                crate::theme::paint_elevation(
                    canvas,
                    popup,
                    crate::theme::ThemeMetrics::RADIUS_LG,
                    theme.floating(),
                    crate::theme::Elevation::E2,
                    theme,
                );
                let px = 13.0;
                for (i, item) in self.model.items().iter().enumerate() {
                    let y = popup.y + Self::PAD + i as f32 * Self::ROW_H;
                    if y + Self::ROW_H > popup.bottom() {
                        break;
                    }
                    let row = Rect::new(
                        popup.x + Self::PAD,
                        y,
                        (popup.width - Self::PAD * 2.0).max(0.0),
                        Self::ROW_H,
                    );
                    let active = self.model.selected() == Some(i);
                    let hovered = self.hovered_row == Some(i);
                    if hovered || active {
                        canvas.rounded_rect(
                            row,
                            6.0,
                            if hovered { theme.hover } else { theme.accent_tint() },
                        );
                    }
                    if active {
                        if let Some(ch) = crate::display::codicon_char("check") {
                            let ir = Rect::new(row.x + 8.0, (row.center().y - 7.0).round(), 14.0, 14.0);
                            crate::display::draw_codicon(canvas, ch, ir, theme.accent_text(), ctx.scale);
                        }
                    }
                    let ty = row.y + (row.height - ctx.font.line_height(px)) * 0.5;
                    canvas.text(ctx.font, item, Vec2::new(row.x + 28.0, ty), px, theme.text);
                }
            });
        });
    }

    fn event(&mut self, ctx: &mut crate::EventCtx, event: &horizon_input::Event) {
        use horizon_input::{InputEvent, Key, MouseButton, Phase};
        match &event.event {
            InputEvent::Pointer(p) if p.phase == Phase::Move && self.model.is_open() => {
                let popup = self.popup_rect(ctx.bounds, ctx.viewport);
                let hit = if popup.contains(p.position) {
                    let idx = ((p.position.y - popup.y - Self::PAD) / Self::ROW_H).floor() as isize;
                    (idx >= 0 && (idx as usize) < self.model.items().len()).then_some(idx as usize)
                } else {
                    None
                };
                if hit != self.hovered_row {
                    self.hovered_row = hit;
                    ctx.redraw();
                }
            }
            InputEvent::Pointer(p)
                if p.phase == Phase::Down && p.button == MouseButton::Left =>
            {
                if self.model.is_open() {
                    let popup = self.popup_rect(ctx.bounds, ctx.viewport);
                    if popup.contains(p.position) {
                        let idx = ((p.position.y - popup.y - Self::PAD) / Self::ROW_H).floor() as isize;
                        if idx >= 0 && (idx as usize) < self.model.items().len() {
                            let changed = self.model.selected() != Some(idx as usize);
                            self.model.set_selected(idx as usize);
                            self.model.close();
                            if changed {
                                ctx.emit(crate::Action::Changed);
                            }
                        }
                        ctx.consume();
                        ctx.redraw();
                        return;
                    }
                    self.model.close();
                    ctx.consume();
                    ctx.redraw();
                } else if ctx.bounds.contains(p.position) {
                    ctx.focus();
                    self.model.open();
                    self.open_age = if crate::Appearance::motion_speed() <= 0.0 {
                        crate::motion::MotionTokens::DEFAULT.fast
                    } else {
                        0.0
                    };
                    self.hovered_row = self.model.selected();
                    ctx.consume();
                    ctx.redraw();
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } => {
                match self.model.handle_key(*key, Modifiers::default()) {
                    DropdownOutcome::SelectionChanged(_) => {
                        ctx.emit(crate::Action::Changed);
                        ctx.consume();
                        ctx.redraw();
                    }
                    DropdownOutcome::Opened => {
                        self.open_age = if crate::Appearance::motion_speed() <= 0.0 {
                            crate::motion::MotionTokens::DEFAULT.fast
                        } else {
                            0.0
                        };
                        ctx.consume();
                        ctx.redraw();
                    }
                    DropdownOutcome::Closed
                    | DropdownOutcome::HighlightChanged
                    | DropdownOutcome::FilterChanged => {
                        ctx.consume();
                        ctx.redraw();
                    }
                    DropdownOutcome::None if *key == Key::Escape && self.model.is_open() => {
                        self.model.close();
                        ctx.consume();
                        ctx.redraw();
                    }
                    DropdownOutcome::None if self.model.keeps(*key) => ctx.consume(),
                    DropdownOutcome::None => {}
                }
            }
            _ => {}
        }
    }
}
