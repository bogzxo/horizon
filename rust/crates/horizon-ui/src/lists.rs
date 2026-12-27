use crate::choices::{
    CellStyle, Dropdown, DropdownOutcome, ListBox, ListOutcome, Modifiers, SortDirection,
    TabOutcome, TabStrip, Table, TableOutcome, cell_ordering,
};
use crate::theme::TextRole;
use crate::{Action, Appearance, EventCtx, Paint, Widget};
use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, ScrollUnit};
use std::cell::Cell;
use std::rc::Rc;

const ROW_H: f32 = 24.0;
const HEADER_H: f32 = 28.0;
const PAD_X: f32 = 8.0;

// Table.cs keeps the authored cell literal and leaves half the padding clear at each edge.
fn table_text_clip(cell: Rect) -> Rect {
    Rect::new(
        cell.x + PAD_X * 0.5,
        cell.y,
        (cell.width - PAD_X).max(0.),
        cell.height,
    )
}
const SCROLLBAR_W: f32 = 6.0;
/// The room a frozen first column leaves for the columns that scroll, or it isn't frozen.
const FROZEN_MIN_ROOM: f32 = 60.0;
/// The rows a dropdown's popup shows at most, and how tall each is.
const POPUP_ROW_H: f32 = 24.0;

pub type StringListBox = ListBox<String>;
pub type StringTable = Table<Vec<String>>;
pub type StringTabStrip = TabStrip<String>;
pub type StringDropdown = Dropdown<String>;

pub fn list_box_strings(items: impl IntoIterator<Item = impl Into<String>>) -> StringListBox {
    ListBox::new(items.into_iter().map(Into::into).collect())
}

pub fn dropdown_strings(items: impl IntoIterator<Item = impl Into<String>>) -> StringDropdown {
    Dropdown::new(items.into_iter().map(Into::into).collect())
}

fn draw_scrollbar(paint: &mut Paint<'_>, area: Rect, content_h: f32, scroll_y: f32) {
    if content_h <= area.height + 0.5 || area.height <= 0.0 {
        return;
    }
    let track = Rect::new(
        area.right() - SCROLLBAR_W - 2.0,
        area.y + 2.0,
        SCROLLBAR_W,
        (area.height - 4.0).max(0.0),
    );
    paint
        .canvas
        .rounded_rect(track, 3.0, paint.theme.border.with_alpha(0.15));
    let max_scroll = (content_h - area.height).max(1.0);
    let thumb_h = (area.height / content_h * track.height).clamp(18.0_f32.min(track.height), track.height);
    let thumb_y = track.y + (scroll_y / max_scroll) * (track.height - thumb_h);
    let thumb = Rect::new(track.x, thumb_y, track.width, thumb_h);
    paint
        .canvas
        .rounded_rect(thumb, 3.0, paint.theme.muted.with_alpha(0.55));
}

fn point_in(rect: Rect, p: Vec2) -> bool {
    rect.contains(p)
}

fn mods_from_event(event: &Event) -> Modifiers {
    Modifiers {
        ctrl: event.modifiers.control || event.modifiers.super_key,
        shift: event.modifiers.shift,
        alt: event.modifiers.alt,
    }
}

impl<T: AsRef<str> + 'static> ListBox<T> {
    fn row_label(&self, item_index: usize) -> &str {
        self.items()
            .get(item_index)
            .map(AsRef::as_ref)
            .unwrap_or("")
    }

    fn ensure_visible_layout(&mut self, bounds: Rect) {
        if self.row_height() <= 0.0 {
            self.set_row_height(ROW_H);
        }
        self.set_viewport_height(bounds.height.max(0.0));
    }

    fn hit_row(&self, bounds: Rect, mouse: Vec2) -> Option<usize> {
        if !point_in(bounds, mouse) {
            return None;
        }
        let local_y = mouse.y - bounds.y + self.scroll_y();
        if local_y < 0.0 {
            return None;
        }
        let row = (local_y / self.row_height()).floor() as usize;
        if row < self.visible_len() {
            Some(row)
        } else {
            None
        }
    }
}

impl<T: AsRef<str> + 'static> Widget for ListBox<T> {
    fn theme_changed(&mut self, theme: &crate::Theme) {
        let ratio = theme.text_ratio(13.0, TextRole::Body);
        self.apply_theme_row_height(theme.row_height(ROW_H * ratio));
    }

    /// Wheel scrolling has something to move: more rows than the viewport shows.
    fn accepts_scroll(&self) -> bool {
        self.max_scroll() > 0.0
    }
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        let h = (self.visible_len() as f32 * self.row_height()).clamp(ROW_H, 320.0);
        Vec2::new(available.x.max(120.0), h)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let b = ctx.bounds;
        ctx.canvas.fill_rect(b, ctx.theme.field());
        ctx.canvas.stroke_rect(
            b,
            2.0,
            1.0,
            if ctx.focused {
                ctx.theme.accent
            } else {
                ctx.theme.border
            },
        );

        let row_h = self.row_height().max(1.0);
        let range = crate::choices::visible_range(
            self.visible_len(),
            row_h,
            b.height.max(0.0),
            self.scroll_y(),
            self.overscan(),
        );
        let clip = Rect::new(
            b.x + 1.0,
            b.y + 1.0,
            (b.width - 2.0).max(0.0),
            (b.height - 2.0).max(0.0),
        );
        ctx.canvas.clipped(clip, |c| {
            for row in range.start..range.end {
                let Some(item_index) = self.visible_item(row) else {
                    continue;
                };
                let y = b.y + row as f32 * row_h - self.scroll_y();
                let row_rect = Rect::new(b.x + 1.0, y, (b.width - 2.0).max(0.0), row_h);
                let selected = self.is_selected(item_index);
                if selected {
                    c.fill_rect(row_rect, ctx.theme.selection);
                } else if self.alternating_rows() && row % 2 == 1 {
                    c.fill_rect(
                        row_rect,
                        ctx.theme.hover.with_alpha(ctx.theme.hover.a * 0.35),
                    );
                }
                // A `@key` item is shown as the locale has it; the item itself, and what is emitted of it, stays the key
                let label = crate::controls::shown(
                    self.items()
                        .get(item_index)
                        .map(AsRef::as_ref)
                        .unwrap_or(""),
                );
                let label: &str = &label;
                let size = ctx.font.measure(label, self.text_size);
                let ty = y + ((row_h - size.y).max(0.0) * 0.5);
                c.clipped(row_rect, |cc| {
                    cc.text(
                        ctx.font,
                        label,
                        Vec2::new(b.x + PAD_X, ty),
                        self.text_size,
                        ctx.theme.text,
                    );
                });
            }
        });
        draw_scrollbar(ctx, b, self.visible_len() as f32 * row_h, self.scroll_y());
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.ensure_visible_layout(ctx.bounds);
        match &event.event {
            InputEvent::Pointer(p) => {
                let b = ctx.bounds;
                match p.phase {
                    Phase::Down => {
                        // A middle press is left to the runtime, which starts autoscroll on it.
                        if p.button == MouseButton::Middle || !point_in(b, p.position) {
                            return;
                        }
                        ctx.focus();
                        let content_h = self.visible_len() as f32 * self.row_height().max(1.0);
                        if scrollbar_hit(b, content_h, p.position) {
                            let track = scrollbar_track(b);
                            self.set_scroll_from_bar(p.position.y, track.y, track.height);
                            ctx.capture();
                            ctx.consume();
                            ctx.redraw();
                            return;
                        }
                        if let Some(row) = self.hit_row(b, p.position) {
                            self.select_visible_row(row, mods_from_event(event));
                            ctx.emit(Action::Selected(self.current_item().unwrap_or(row)));
                            ctx.redraw();
                        }
                        ctx.consume();
                    }
                    Phase::Move => {
                        if ctx.pressed {
                            let content_h = self.visible_len() as f32 * self.row_height().max(1.0);
                            if content_h > b.height + 0.5
                                && p.position.x >= b.right() - SCROLLBAR_W - 6.0
                            {
                                let track = scrollbar_track(b);
                                self.set_scroll_from_bar(p.position.y, track.y, track.height);
                                ctx.consume();
                                ctx.redraw();
                            }
                        }
                    }
                    Phase::Up | Phase::Cancel => {
                        ctx.release();
                    }
                }
            }
            InputEvent::Scroll(s) => {
                if !ctx.hovered && !ctx.focused && !ctx.bounds.contains(event.mouse) {
                    return;
                }
                match s.unit {
                    ScrollUnit::Lines => {
                        let notches = if s.delta.y != 0.0 {
                            s.delta.y
                        } else {
                            s.delta.x
                        };
                        self.scroll_discrete_notches(notches);
                    }
                    ScrollUnit::Pixels => {
                        // Input reports finger motion. The model takes viewport travel. What the fingers do sideways
                        // moves no list up or down, that is for the tilt of a wheel.
                        if s.delta.y != 0.0 {
                            self.scroll_precise_pixels(-s.delta.y);
                        } else if s.delta.x != 0.0 {
                            return;
                        }
                    }
                    ScrollUnit::Pages => {
                        let page = (self.viewport_height() / self.row_height().max(1.0)).max(1.0);
                        let notches = if s.delta.y != 0.0 {
                            s.delta.y
                        } else {
                            s.delta.x
                        };
                        self.scroll_discrete_notches(notches * page / 3.0);
                    }
                }
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key, down: true, ..
            } => {
                if !ctx.focused {
                    return;
                }
                if *key == Key::Escape && !self.filter().is_empty() {
                    self.clear_filter();
                    ctx.emit(Action::Changed);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if *key == Key::Backspace && !self.filter().is_empty() {
                    let mut f = self.filter().to_owned();
                    f.pop();
                    self.set_filter(f, |item: &T| item.as_ref());
                    ctx.emit(Action::Changed);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                let outcome = self.handle_key(*key, mods_from_event(event));
                match outcome {
                    ListOutcome::SelectionChanged => {
                        if let Some(i) = self.current_item() {
                            ctx.emit(Action::Selected(i));
                        } else {
                            ctx.emit(Action::Changed);
                        }
                        ctx.consume();
                        ctx.redraw();
                    }
                    ListOutcome::Activated(i) => {
                        let label = self.row_label(i).to_owned();
                        ctx.emit(Action::Submitted(label));
                        ctx.consume();
                        ctx.redraw();
                    }
                    ListOutcome::None => {}
                }
            }
            InputEvent::Text(text) => {
                if !ctx.focused || text.is_empty() {
                    return;
                }
                // simple filter input for string-like lists
                if text.chars().any(|c| c.is_control()) {
                    return;
                }
                let mut f = self.filter().to_owned();
                f.push_str(text);
                self.set_filter(f, |item: &T| item.as_ref());
                ctx.emit(Action::Changed);
                ctx.consume();
                ctx.redraw();
            }
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.tick_scroll(dt, false) {
            ctx.redraw_after(0.016);
            ctx.redraw();
        }
    }

    fn focusable(&self) -> bool {
        true
    }
}

/// Says how a cell of a [`TableView`] looks different from the rest, from the cells of its row and its column.
#[derive(Clone)]
pub struct CellStyler(Rc<dyn Fn(&[String], usize) -> CellStyle>);

impl CellStyler {
    pub fn new(style: impl Fn(&[String], usize) -> CellStyle + 'static) -> Self {
        Self(Rc::new(style))
    }

    pub fn style(&self, row: &[String], column: usize) -> CellStyle {
        (self.0)(row, column)
    }
}

impl std::fmt::Debug for CellStyler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CellStyler")
    }
}

/// Which of the table's scrollbars is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BarDrag {
    Vertical,
    Horizontal,
}

const HSCROLL_H: f32 = 6.0;
const KEY_SCROLL_X: f32 = 48.0;

#[derive(Debug, Clone, Copy)]
struct PendingFitColumns {
    min: f32,
    max: f32,
}

#[derive(Debug, Clone)]
pub struct TableView {
    pub table: Table<Vec<String>>,
    resizing: Option<(usize, f32, f32)>,
    filter_text: String,
    cell_style: Option<CellStyler>,
    key_column: usize,
    drag: Option<BarDrag>,
    pending_fit: Cell<Option<PendingFitColumns>>,
    last_fit_scale: Cell<f32>,
}

impl TableView {
    pub fn new(table: Table<Vec<String>>) -> Self {
        Self {
            table,
            resizing: None,
            filter_text: String::new(),
            cell_style: None,
            key_column: 0,
            drag: None,
            pending_fit: Cell::new(None),
            last_fit_scale: Cell::new(0.0),
        }
    }

    /// Fit columns to content. Deferred until font/measure is available.
    pub fn fit_columns(&mut self, min: f32, max: f32) {
        self.pending_fit.set(Some(PendingFitColumns { min, max }));
        self.last_fit_scale.set(0.0);
    }

    fn apply_fit_columns_mut(&mut self, font: &Font, text_size: f32) -> bool {
        let Some(fit) = self.pending_fit.get() else {
            return false;
        };
        let scale = if text_size > 0.0 { text_size } else { 13.0 };
        for c in 0..self.table.columns().len() {
            let title = self.table.columns()[c].title.clone();
            let mut widest = font.measure(&title, scale).x + 24.0;
            let rows = self.table.rows().len().min(400);
            for r in 0..rows {
                if let Some(text) = self.table.rows()[r].get(c) {
                    if !text.is_empty() {
                        widest = widest.max(font.measure(text, scale).x + 16.0);
                    }
                }
            }
            let width = widest.ceil().clamp(fit.min, fit.max);
            if let Some(col) = self.table.column_mut(c) {
                col.width = width;
            }
        }
        self.last_fit_scale.set(scale);
        self.pending_fit.set(None);
        true
    }

    pub fn from_rows(columns: Vec<(&str, f32)>, rows: Vec<Vec<String>>) -> Self {
        let cols = columns
            .into_iter()
            .map(|(name, w)| crate::choices::Column::new(name.to_lowercase(), name, w))
            .collect();
        Self::new(Table::new(cols, rows))
    }

    /// Gives the cells their own look (a color for a stage, red for a loss) from their row and column.
    pub fn with_cell_style(
        mut self,
        style: impl Fn(&[String], usize) -> CellStyle + 'static,
    ) -> Self {
        self.cell_style = Some(CellStyler::new(style));
        self
    }

    pub fn set_cell_style(&mut self, style: Option<CellStyler>) {
        self.cell_style = style;
    }

    /// Scales the text of the header and the cells (see [`Table::set_text_scale`]); `0.0` for the default.
    pub fn with_text_scale(mut self, scale: f32) -> Self {
        self.table.set_text_scale(scale);
        self
    }

    pub fn set_text_scale(&mut self, scale: f32) {
        self.table.set_text_scale(scale);
    }

    pub fn text_scale(&self) -> f32 {
        self.table.text_scale()
    }

    /// Keeps the first column at the left edge while the rest scroll sideways. The C# table does by default, a
    /// table made here does not until it is asked to.
    pub fn with_freeze_first(mut self, freeze: bool) -> Self {
        self.table.set_freeze_first(freeze);
        self
    }

    pub fn set_freeze_first(&mut self, freeze: bool) {
        self.table.set_freeze_first(freeze);
    }

    pub fn freeze_first(&self) -> bool {
        self.table.freeze_first()
    }

    /// How tall the header is: a row of the default height at the text scale.
    pub fn header_height(&self) -> f32 {
        (HEADER_H * self.table.theme_row_height() / crate::choices::DEFAULT_ROW_HEIGHT
            * self.table.scale_of_text())
        .round()
        .max(1.0)
    }

    /// The column whose cell says which row is which when the rows are replaced (see [`TableView::replace_rows`]).
    pub fn with_key_column(mut self, column: usize) -> Self {
        self.key_column = column;
        self
    }

    /// Replaces the rows of a live table without losing the reader's place: the scroll position stays, so do the
    /// sort and the filter typed so far, and the selected and the current row stay by the cell of the key column.
    pub fn replace_rows(&mut self, rows: Vec<Vec<String>>) {
        let key_column = self.key_column;
        let sort = self
            .table
            .replace_rows(rows, |row| row.get(key_column).cloned().unwrap_or_default());
        if !self.filter_text.is_empty() {
            self.apply_text_filter();
        }
        if let Some(state) = sort {
            self.sort_column(state.column, Some(state.direction));
        }
    }

    /// Sorts by a column's cells as the column's [`SortKind`](crate::choices::SortKind) says. With no direction
    /// the column's sort goes the other way, or ascending when it wasn't sorted by.
    pub fn sort_column(&mut self, column: usize, direction: Option<SortDirection>) -> bool {
        let kind = self
            .table
            .column(column)
            .map(|c| c.sort_kind)
            .unwrap_or_default();
        self.table.sort_by(column, direction, |a, b| {
            let left = a.get(column).map(String::as_str).unwrap_or("");
            let right = b.get(column).map(String::as_str).unwrap_or("");
            cell_ordering(left, right, kind)
        })
    }

    fn apply_text_filter(&mut self) {
        let needle = self.filter_text.to_lowercase();
        if needle.is_empty() {
            self.table.clear_filter();
        } else {
            self.table.refilter_with(|row: &Vec<String>| {
                row.iter().any(|c| c.to_lowercase().contains(&needle))
            });
        }
    }

    fn header_rect(&self, bounds: Rect) -> Rect {
        Rect::new(
            bounds.x,
            bounds.y,
            bounds.width,
            self.header_height().min(bounds.height),
        )
    }

    fn body_rect(&self, bounds: Rect) -> Rect {
        let hh = self.header_height().min(bounds.height);
        Rect::new(
            bounds.x,
            bounds.y + hh,
            bounds.width,
            (bounds.height - hh).max(0.0),
        )
    }

    /// The widths of the columns in the table's bounds.
    fn widths(&self, bounds: Rect) -> Vec<f32> {
        self.table.resolved_widths(bounds.width)
    }

    /// Where each column is on screen: its left edge, with the table scrolled sideways, and its width. The first
    /// column stays at the left edge when it is frozen, whatever the scroll.
    fn column_spans(&self, bounds: Rect) -> Vec<(f32, f32)> {
        let widths = self.widths(bounds);
        let freeze = self.table.freeze_first()
            && widths
                .first()
                .is_some_and(|w| w + FROZEN_MIN_ROOM <= bounds.width);
        let scroll = self.table.scroll_x();
        let mut x = bounds.x;
        widths
            .into_iter()
            .enumerate()
            .map(|(index, width)| {
                let left = if index == 0 && freeze { x } else { x - scroll };
                x += width;
                (left, width)
            })
            .collect()
    }

    /// Whether the first column is frozen in a table `bounds` wide with these column spans: it is asked to be, and
    /// it leaves room to scroll the rest in. A frozen column as wide as the table would take the others out of reach.
    fn is_frozen(&self, spans: &[(f32, f32)], bounds: Rect) -> bool {
        self.table.freeze_first()
            && spans
                .first()
                .is_some_and(|&(_, w)| w + FROZEN_MIN_ROOM <= bounds.width)
    }

    /// The columns that are on screen, those that scroll first and the frozen one after them, which is drawn over
    /// what scrolls past it. A table costs what its view does, not what its columns come to.
    fn columns_in_sight(&self, bounds: Rect, spans: &[(f32, f32)]) -> Vec<usize> {
        let freeze = self.is_frozen(spans, bounds);
        let room = self.scrolling_room(bounds, spans);
        let mut out: Vec<usize> = (usize::from(freeze)..spans.len())
            .filter(|&i| spans[i].0 + spans[i].1 > room.x && spans[i].0 < room.right())
            .collect();
        if freeze && !spans.is_empty() {
            out.push(0);
        }
        out
    }

    /// The part of the table that scrolls sideways: all of it, or what is right of the frozen column.
    fn scrolling_room(&self, bounds: Rect, spans: &[(f32, f32)]) -> Rect {
        let frozen = if self.is_frozen(spans, bounds) {
            spans
                .first()
                .map_or(0.0, |&(_, width)| width)
                .min(bounds.width)
        } else {
            0.0
        };
        Rect::new(
            bounds.x + frozen,
            bounds.y,
            (bounds.width - frozen).max(0.0),
            bounds.height,
        )
    }

    fn column_at(&self, bounds: Rect, x: f32) -> Option<usize> {
        let spans = self.column_spans(bounds);
        let freeze = self.is_frozen(&spans, bounds);
        // The frozen column is over whatever scrolled under it.
        if freeze {
            if let Some(&(left, width)) = spans.first() {
                if x >= left && x < left + width {
                    return Some(0);
                }
            }
        }
        let first = usize::from(freeze);
        let room = self.scrolling_room(bounds, &spans);
        if x < room.x && first == 1 {
            return None;
        }
        (first..spans.len()).find(|&i| x >= spans[i].0 && x < spans[i].0 + spans[i].1)
    }

    fn resize_edge_at(&self, bounds: Rect, mouse: Vec2) -> Option<usize> {
        if mouse.y < bounds.y || mouse.y >= self.header_rect(bounds).bottom() {
            return None;
        }
        let spans = self.column_spans(bounds);
        let room = self.scrolling_room(bounds, &spans);
        let freeze = self.is_frozen(&spans, bounds);
        // The right-hand column wins where two edges are as near, so a narrow column can still be widened.
        spans
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, (left, width))| {
                let edge = left + width;
                let resizable = self.table.column(i).is_some_and(|c| c.resizable);
                // An edge that has scrolled under the frozen column is out of reach.
                let reachable = if freeze && i > 0 {
                    edge >= room.x
                } else {
                    edge >= bounds.x
                };
                (resizable && (mouse.x - edge).abs() <= 4.0 && reachable && edge <= bounds.right())
                    .then_some(i)
            })
    }

    fn row_at(&self, bounds: Rect, mouse: Vec2) -> Option<usize> {
        let body = self.body_rect(bounds);
        if !point_in(body, mouse) {
            return None;
        }
        let local_y = mouse.y - body.y + self.table.scroll_y();
        if local_y < 0.0 {
            return None;
        }
        let row = (local_y / self.table.row_height().max(1.0)).floor() as usize;
        if row < self.table.visible_len() {
            Some(row)
        } else {
            None
        }
    }

    /// Maps a mouse position to the source row index using actual body/scroll geometry.
    /// Rejects header, outside, blank tail, and vertical/horizontal scrollbar regions.
    pub fn source_row_at(&self, bounds: Rect, mouse: Vec2) -> Option<usize> {
        let header = self.header_rect(bounds);
        if point_in(header, mouse) {
            return None;
        }
        let body = self.body_rect(bounds);
        if !point_in(body, mouse) {
            return None;
        }
        let content_h = self.table.visible_len() as f32 * self.table.row_height().max(1.0);
        if scrollbar_hit(body, content_h, mouse) {
            return None;
        }
        if let Some(track) = self.hscroll_track(bounds) {
            if point_in(track, mouse) {
                return None;
            }
        }
        self.row_at(bounds, mouse)
            .and_then(|v| self.table.visible_row(v))
    }

    /// Tells the table how big its view is. The table only knows what the widget was last told, and the widget
    /// may have been laid out again since.
    fn sync_viewport(&mut self, bounds: Rect) {
        let body = self.body_rect(bounds);
        self.table.set_viewport_height(body.height);
        self.table.set_viewport_width(bounds.width);
    }

    /// The track of the sideways scrollbar, along the foot of the rows.
    fn hscroll_track(&self, bounds: Rect) -> Option<Rect> {
        if self.table.max_scroll_x() <= 0.5 {
            return None;
        }
        let body = self.body_rect(bounds);
        Some(Rect::new(
            body.x + 2.0,
            body.bottom() - HSCROLL_H - 2.0,
            (body.width - SCROLLBAR_W - 6.0).max(0.0),
            HSCROLL_H,
        ))
    }

    fn hscroll_thumb(&self, track: Rect) -> Rect {
        let total = self.table.total_column_width().max(1.0);
        let thumb_w = (track.width * self.table.viewport_width() / total)
            .clamp(18.0, track.width.max(18.0))
            .min(track.width);
        let max = self.table.max_scroll_x().max(1.0);
        let x = track.x + (self.table.scroll_x() / max) * (track.width - thumb_w);
        Rect::new(x, track.y, thumb_w, track.height)
    }

    fn set_scroll_x_from_bar(&mut self, track: Rect, mouse_x: f32) {
        let thumb = self.hscroll_thumb(track);
        let usable = (track.width - thumb.width).max(1.0);
        let rel = ((mouse_x - track.x) - thumb.width * 0.5) / usable;
        self.table
            .set_scroll_x(rel.clamp(0.0, 1.0) * self.table.max_scroll_x());
    }

    fn cell_style_of(&self, row: &[String], column: usize) -> CellStyle {
        self.cell_style
            .as_ref()
            .map(|style| style.style(row, column))
            .unwrap_or_default()
    }
}

impl Widget for TableView {
    fn prepare_measure(&mut self, font: &Font) -> bool {
        let text_size = 13.0 * self.table.text_factor();
        self.apply_fit_columns_mut(font, text_size)
    }

    /// Rows are as tall as the theme says (or as its text is), and the text as big as it says; what the table was
    /// set to (`set_row_height`, `set_text_scale`) is kept apart and applies over that.
    fn theme_changed(&mut self, theme: &crate::Theme) {
        let ratio = theme.text_ratio(13.0, TextRole::Body);
        self.table.apply_theme(
            theme.row_height(crate::choices::DEFAULT_ROW_HEIGHT * ratio),
            ratio,
        );
    }

    /// Wheel scrolling has something to move, down the rows or sideways across the columns.
    fn accepts_scroll(&self) -> bool {
        self.table.max_scroll() > 0.0 || self.table.max_scroll_x() > 0.0
    }
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        let w = self.table.total_column_width().max(120.0);
        let least = self.table.row_height().max(ROW_H);
        let h = self.header_height()
            + (self.table.visible_len() as f32 * self.table.row_height())
                .max(least)
                .min(least.max(320.0));
        Vec2::new(w.min(available.x.max(w)), h)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let b = ctx.bounds;
        ctx.canvas.fill_rect(b, ctx.theme.field());
        ctx.canvas.stroke_rect(
            b,
            2.0,
            1.0,
            if ctx.focused {
                ctx.theme.accent
            } else {
                ctx.theme.border
            },
        );

        let scale = self.table.text_factor();
        let (header_px, cell_px) = (13.0 * scale, 13.0 * scale);
        let header = self.header_rect(b);
        let body = self.body_rect(b);
        let row_h = self.table.row_height().max(1.0);
        let content_h = self.table.visible_len() as f32 * row_h;
        // What the table was last told may be older than the bounds it is drawn in.
        let scroll_y = self
            .table
            .scroll_y()
            .clamp(0.0, (content_h - body.height).max(0.0));
        let spans = self.column_spans(b);
        let freeze = self.is_frozen(&spans, b);
        let sight = self.columns_in_sight(b, &spans);
        // What scrolls sideways is cut off at the frozen column, which is over it.
        let room = self.scrolling_room(b, &spans);
        let frozen_width = if freeze { spans[0].1.min(b.width) } else { 0.0 };
        let scrolled_sideways = self.table.scroll_x() > 0.5;

        ctx.canvas.fill_rect(header, ctx.theme.surface);
        let paint_header = |c: &mut horizon_graphics::Canvas, i: usize| {
            let col = &self.table.columns()[i];
            let (left, width) = spans[i];
            let rect = Rect::new(left, header.y, width, header.height);
            let sorted = col.sort_direction != SortDirection::None;
            let size = ctx.font.measure(&col.title, header_px);
            let room = (width - PAD_X * 2.0).max(0.0);
            let tx = rect.x + PAD_X + col.align.factor() * (room - size.x).max(0.0);
            let ty = rect.y + (rect.height - size.y) * 0.5;
            c.clipped(table_text_clip(rect), |cc| {
                cc.text(
                    ctx.font,
                    &col.title,
                    Vec2::new(tx.round_ties_even(), ty.round_ties_even()),
                    header_px,
                    ctx.theme.text,
                );
            });
            if sorted {
                let center = Vec2::new(rect.right() - PAD_X - 4.0, rect.y + rect.height * 0.5);
                let (a, b2, c2) = if col.sort_direction == SortDirection::Asc {
                    (
                        Vec2::new(center.x - 4.0, center.y + 2.0),
                        Vec2::new(center.x + 4.0, center.y + 2.0),
                        Vec2::new(center.x, center.y - 3.0),
                    )
                } else {
                    (
                        Vec2::new(center.x - 4.0, center.y - 2.0),
                        Vec2::new(center.x + 4.0, center.y - 2.0),
                        Vec2::new(center.x, center.y + 3.0),
                    )
                };
                c.fill_triangle(a, b2, c2, ctx.theme.accent);
            }
            c.fill_rect(
                Rect::new(rect.right() - 1.0, header.y, 1.0, header.height),
                ctx.theme.border,
            );
        };
        // The scrolling columns first and the frozen one last, over them, in a clip of its own.
        let header_room = Rect::new(room.x, header.y, room.width, header.height);
        ctx.canvas.clipped(header_room, |c| {
            for &i in sight.iter().filter(|&&i| !(freeze && i == 0)) {
                paint_header(c, i);
            }
        });
        if freeze {
            let frozen_header = Rect::new(b.x, header.y, frozen_width, header.height);
            ctx.canvas.clipped(frozen_header, |c| {
                c.fill_rect(frozen_header, ctx.theme.surface);
                paint_header(c, 0);
            });
        }

        // The frozen column's strip under the rows, so the selection and the stripes tint it as they do the rest.
        if freeze && frozen_width > 0.0 {
            ctx.canvas.fill_rect(
                Rect::new(body.x, body.y, frozen_width, body.height),
                ctx.theme.surface,
            );
        }
        let range = crate::choices::visible_range(
            self.table.visible_len(),
            row_h,
            body.height,
            scroll_y,
            1,
        );
        let body_room = Rect::new(room.x, body.y, room.width, body.height);
        let frozen_body = Rect::new(body.x, body.y, frozen_width, body.height);
        ctx.canvas.clipped(body, |c| {
            // The row washes go across the whole row, the frozen column's too.
            for row in range.start..range.end {
                let Some(row_index) = self.table.visible_row(row) else {
                    continue;
                };
                let y = body.y + row as f32 * row_h - scroll_y;
                let row_rect = Rect::new(body.x, y, body.width, row_h);
                if self.table.is_selected(row_index) {
                    c.fill_rect(row_rect, ctx.theme.selection);
                } else if row % 2 == 1 {
                    c.fill_rect(row_rect, ctx.theme.hover.with_alpha(0.04));
                }
            }
            let paint_cells = |c: &mut horizon_graphics::Canvas, clip: Rect, frozen: bool| {
                c.clipped(clip, |c| {
                    for row in range.start..range.end {
                        let Some(row_index) = self.table.visible_row(row) else {
                            continue;
                        };
                        let y = body.y + row as f32 * row_h - scroll_y;
                        let row_data: &[String] = self
                            .table
                            .rows()
                            .get(row_index)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        for &ci in &sight {
                            if (ci == 0 && freeze) != frozen {
                                continue;
                            }
                            let col = &self.table.columns()[ci];
                            let (left, width) = spans[ci];
                            let cell = Rect::new(left, y, width, row_h);
                            let value = row_data.get(ci).map(String::as_str).unwrap_or("");
                            let style = self.cell_style_of(row_data, ci);
                            if let Some(background) = style.background {
                                c.fill_rect(cell, background);
                            }
                            let color = style.color.unwrap_or(ctx.theme.text);
                            c.clipped(table_text_clip(cell), |cc| {
                                let size = ctx.font.measure(value, cell_px);
                                let room = (width - PAD_X * 2.0).max(0.0);
                                let tx =
                                    cell.x + PAD_X + col.align.factor() * (room - size.x).max(0.0);
                                let ty = y + (row_h - size.y) * 0.5;
                                cc.text(
                                    ctx.font,
                                    value,
                                    Vec2::new(tx.round_ties_even(), ty.round_ties_even()),
                                    cell_px,
                                    color,
                                );
                            });
                        }
                    }
                });
            };
            paint_cells(c, body_room, false);
            if freeze {
                paint_cells(c, frozen_body, true);
                // A line where the rest scrolls under the frozen column, once it does.
                if scrolled_sideways {
                    c.fill_rect(
                        Rect::new(body.x + frozen_width - 1.0, body.y, 1.0, body.height),
                        ctx.theme.border,
                    );
                }
            }
        });
        draw_scrollbar(ctx, body, content_h, scroll_y);
        if let Some(track) = self.hscroll_track(b) {
            ctx.canvas
                .rounded_rect(track, 3.0, ctx.theme.border.with_alpha(0.15));
            let thumb = self.hscroll_thumb(track);
            ctx.canvas
                .rounded_rect(thumb, 3.0, ctx.theme.muted.with_alpha(0.55));
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, _dt: f32) {
        self.sync_viewport(ctx.bounds);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.apply_fit_columns_mut(&ctx.font, self.table.row_height() * 0.52);
        self.sync_viewport(ctx.bounds);
        match &event.event {
            InputEvent::Pointer(p) => {
                let header = self.header_rect(ctx.bounds);
                match p.phase {
                    // A middle press is left to the runtime, which starts autoscroll on it.
                    Phase::Down if p.button == MouseButton::Middle => {}
                    Phase::Down if point_in(ctx.bounds, p.position) => {
                        ctx.focus();
                        if let Some(col) = self.resize_edge_at(ctx.bounds, p.position) {
                            let start_w = self
                                .table
                                .columns()
                                .get(col)
                                .map(|c| c.width)
                                .unwrap_or(60.0);
                            // The width a flexing column was drawn at is the one a drag starts from.
                            let drawn =
                                self.widths(ctx.bounds).get(col).copied().unwrap_or(start_w);
                            if let Some(column) = self.table.column_mut(col) {
                                column.width = column.clamp_width(drawn);
                            }
                            self.resizing = Some((col, p.position.x, drawn));
                            ctx.capture();
                            ctx.consume();
                            return;
                        }
                        if point_in(header, p.position) {
                            if let Some(col) = self.column_at(ctx.bounds, p.position.x) {
                                if self.sort_column(col, None) {
                                    ctx.emit(Action::Changed);
                                }
                                ctx.consume();
                                ctx.redraw();
                            }
                            return;
                        }
                        let body = self.body_rect(ctx.bounds);
                        let content_h =
                            self.table.visible_len() as f32 * self.table.row_height().max(1.0);
                        if scrollbar_hit(body, content_h, p.position) {
                            let track = scrollbar_track(body);
                            self.table
                                .set_scroll_from_bar(p.position.y, track.y, track.height);
                            self.drag = Some(BarDrag::Vertical);
                            ctx.capture();
                            ctx.consume();
                            ctx.redraw();
                            return;
                        }
                        if let Some(track) = self.hscroll_track(ctx.bounds) {
                            let grab =
                                Rect::new(track.x, track.y - 4.0, track.width, track.height + 6.0);
                            if point_in(grab, p.position) {
                                self.set_scroll_x_from_bar(track, p.position.x);
                                self.drag = Some(BarDrag::Horizontal);
                                ctx.capture();
                                ctx.consume();
                                ctx.redraw();
                                return;
                            }
                        }
                        if let Some(row) = self.row_at(ctx.bounds, p.position) {
                            self.table.select_visible_row(row, mods_from_event(event));
                            if let Some(i) = self.table.current_row() {
                                ctx.emit(Action::Selected(i));
                            }
                            ctx.consume();
                            ctx.redraw();
                        }
                    }
                    Phase::Move => {
                        if let Some((col, start_x, start_w)) = self.resizing {
                            let delta = p.position.x - start_x;
                            self.table.set_column_width(col, start_w + delta);
                            ctx.consume();
                            ctx.redraw();
                            return;
                        }
                        match self.drag {
                            Some(BarDrag::Vertical) => {
                                let track = scrollbar_track(self.body_rect(ctx.bounds));
                                self.table
                                    .set_scroll_from_bar(p.position.y, track.y, track.height);
                                ctx.consume();
                                ctx.redraw();
                            }
                            Some(BarDrag::Horizontal) => {
                                if let Some(track) = self.hscroll_track(ctx.bounds) {
                                    self.set_scroll_x_from_bar(track, p.position.x);
                                }
                                ctx.consume();
                                ctx.redraw();
                            }
                            None => {}
                        }
                    }
                    Phase::Up | Phase::Cancel => {
                        if self.resizing.take().is_some() || self.drag.take().is_some() {
                            ctx.release();
                            ctx.consume();
                            ctx.redraw();
                        }
                    }
                    _ => {}
                }
            }
            InputEvent::Scroll(s) => {
                if !ctx.hovered && !ctx.focused && !ctx.bounds.contains(event.mouse) {
                    return;
                }
                let delta = s.pixels(Vec2::new(ctx.bounds.width, ctx.bounds.height));
                let sideways = if event.modifiers.shift && delta.x == 0.0 {
                    delta.y
                } else {
                    delta.x
                };
                let down = if event.modifiers.shift { 0.0 } else { delta.y };
                let before = (self.table.scroll_y(), self.table.scroll_x());
                if down != 0.0 {
                    self.table.set_scroll_y(self.table.scroll_y() - down);
                }
                if sideways != 0.0 {
                    self.table.set_scroll_x(self.table.scroll_x() - sideways);
                }
                // A table at the end of its scroll leaves the wheel to whatever it is in.
                if before != (self.table.scroll_y(), self.table.scroll_x()) {
                    ctx.consume();
                    ctx.redraw();
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } => {
                if !ctx.focused {
                    return;
                }
                if *key == Key::Escape && !self.filter_text.is_empty() {
                    self.filter_text.clear();
                    self.table.clear_filter();
                    ctx.emit(Action::Changed);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if *key == Key::Backspace && !self.filter_text.is_empty() {
                    self.filter_text.pop();
                    self.apply_text_filter();
                    ctx.emit(Action::Changed);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if matches!(key, Key::Left | Key::Right) && self.table.max_scroll_x() > 0.0 {
                    let step = if *key == Key::Left {
                        -KEY_SCROLL_X
                    } else {
                        KEY_SCROLL_X
                    };
                    self.table.set_scroll_x(self.table.scroll_x() + step);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                let out = self.table.handle_key(*key, mods_from_event(event));
                match out {
                    TableOutcome::SelectionChanged => {
                        if let Some(i) = self.table.current_row() {
                            ctx.emit(Action::Selected(i));
                        }
                        ctx.consume();
                        ctx.redraw();
                    }
                    TableOutcome::Activated(i) => {
                        let row = self
                            .table
                            .rows()
                            .get(i)
                            .cloned()
                            .unwrap_or_default()
                            .join("\t");
                        ctx.emit(Action::Submitted(row));
                        ctx.consume();
                        ctx.redraw();
                    }
                    TableOutcome::SortChanged(_) => {
                        ctx.emit(Action::Changed);
                        ctx.consume();
                        ctx.redraw();
                    }
                    TableOutcome::None => {}
                }
            }
            InputEvent::Text(text) => {
                if !ctx.focused || text.is_empty() || text.chars().any(|c| c.is_control()) {
                    return;
                }
                self.filter_text.push_str(text);
                self.apply_text_filter();
                ctx.emit(Action::Changed);
                ctx.consume();
                ctx.redraw();
            }
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        true
    }
}

const TAB_H: f32 = 32.0;
const TAB_GAP: f32 = 2.0;
const TAB_TEXT: f32 = 13.0;
const TAB_MIN_W: f32 = 72.0;
/// Padding either side of a tab's content.
const TAB_PAD_X: f32 = 12.0;
/// Gap between a tab's icon and its title.
const TAB_ICON_GAP: f32 = 8.0;
/// The box that closes a tab, and the margin kept right of it.
const TAB_CLOSE_BOX: f32 = 20.0;
const TAB_CLOSE_MARGIN: f32 = 6.0;
/// The room a tab keeps past its title for the x that closes it: an 8px gap, the box and its margin.
const TAB_CLOSE_ROOM: f32 = 8.0 + TAB_CLOSE_BOX + TAB_CLOSE_MARGIN;
const TAB_CUT: &str = "...";
/// How near an edge of the strip a dragged tab has to be for the strip to scroll, before the text scale.
const TAB_EDGE_ZONE: f32 = 28.0;
/// How fast the strip scrolls with the dragged tab at its very edge, in units a second.
const TAB_EDGE_SPEED: f32 = 600.0;
/// With motion reduced the strip steps instead: this far, this often, and no faster.
const TAB_EDGE_STEP: f32 = 48.0;
const TAB_EDGE_PERIOD: f32 = 0.25;

/// How the tabs of a strip look that a program draws itself. The strip keeps the rest: where they are, which one is pressed,
/// closed or dragged, and how far they are scrolled along.
#[derive(Clone, Copy, Debug)]
pub struct TabFace {
    pub height: f32,
    /// How far a tab is from the next one.
    pub gap: f32,
    /// How wide a tab is with all it says. Its area isn't known yet and empty.
    pub width: fn(&Font, &TabShown<'_>) -> f32,
    /// Where in its area a tab is closed.
    pub close: fn(Rect) -> Rect,
    pub paint: fn(&mut Canvas, &Font, &crate::Theme, &TabShown<'_>),
}

/// A tab as it is now, for a [`TabFace`].
#[derive(Clone, Copy, Debug)]
pub struct TabShown<'a> {
    pub area: Rect,
    pub label: &'a str,
    /// What the program wrote into the tab as its icon.
    pub icon: &'a str,
    pub is_active: bool,
    pub is_closable: bool,
    pub is_disabled: bool,
    pub is_slanted: bool,
    pub is_unsaved: bool,
    pub is_hovered: bool,
    /// The pointer is where it is closed.
    pub is_close_hovered: bool,
}

/// How wide a tab is: its title, the padding and the room for its x, no narrower than `TAB_MIN_W` and no wider than
/// `max` when that is positive. A limit never goes under what the padding and the x need.
fn vec2_of(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

fn tab_icon_room(font: &Font, icon: &str, scale: f32) -> f32 {
    if !icon.is_empty() && crate::display::codicon_char(icon).is_some() {
        font.line_height(TAB_TEXT * scale).round() + TAB_ICON_GAP * scale
    } else {
        0.0
    }
}

fn tab_item_width<T>(font: &Font, tab: &crate::choices::TabItem<T>, scale: f32, max: f32) -> f32 {
    let text_w = font.measure(&tab.label, TAB_TEXT * scale).x;
    let icon_room = tab_icon_room(font, &tab.icon, scale);
    let right = if tab.closable {
        TAB_CLOSE_ROOM * scale
    } else {
        TAB_PAD_X * scale
    };
    let chrome = TAB_PAD_X * scale + icon_room + right;
    let natural = (text_w + chrome).max(TAB_MIN_W * scale);
    if max > 0.0 {
        natural.min(max.max(chrome))
    } else {
        natural
    }
}

/// A title cut short in the middle with dots, so the start of it and the end of it (the extension) still show,
/// to fit `room`. A title that fits is returned as it is.
pub fn middle_cut<'a>(font: &Font, label: &'a str, size: f32, room: f32) -> std::borrow::Cow<'a, str> {
    if font.measure(label, size).x <= room {
        return std::borrow::Cow::Borrowed(label);
    }
    let chars: Vec<char> = label.chars().collect();
    let build = |keep: usize| -> String {
        let head = keep.div_ceil(2);
        let tail = keep / 2;
        let mut out: String = chars[..head].iter().collect();
        out.push_str(TAB_CUT);
        out.extend(chars[chars.len() - tail..].iter());
        out
    };
    // The most characters that fit: wider with every one kept, so a bisection finds it.
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if font.measure(&build(mid), size).x <= room {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    std::borrow::Cow::Owned(build(lo))
}

impl<T: AsRef<str> + 'static> TabStrip<T> {
    pub fn take_tab_events(&mut self) -> Vec<crate::panels::TabEvent> {
        std::mem::take(&mut self.drag.events)
    }

    /// A tab as it is now, for the face.
    fn shown(&self, index: usize, area: Rect) -> TabShown<'_> {
        let tab = &self.tabs()[index];
        TabShown {
            area,
            label: &tab.label,
            icon: &tab.icon,
            is_active: self.active() == Some(index),
            is_closable: tab.closable,
            is_disabled: tab.disabled,
            is_slanted: tab.slanted,
            is_unsaved: tab.unsaved,
            is_hovered: self.hovered == Some(index),
            is_close_hovered: self.hovered_close == Some(index),
        }
    }

    fn width_of(&self, font: &Font, index: usize) -> f32 {
        let most = self.max_tab_width();
        match self.face {
            Some(face) => {
                let wide = (face.width)(font, &self.shown(index, Rect::ZERO));
                if most > 0.0 { wide.min(most) } else { wide }
            }
            None => tab_item_width(font, &self.tabs()[index], self.text_factor(), most),
        }
    }

    fn gap(&self) -> f32 {
        self.face.map_or(TAB_GAP, |face| face.gap)
    }

    /// How tall a tab is: the default, grown or shrunk with the text scale, or what the face says.
    pub fn tab_height(&self) -> f32 {
        if let Some(face) = self.face {
            return face.height;
        }
        (TAB_H * self.text_factor()).round().max(1.0)
    }

    /// Where a tab is, scrolled along. Partly or wholly out of sight past the ends of a strip that is too short.
    pub fn tab_bounds(&self, font: &Font, bounds: Rect, index: usize) -> Rect {
        self.tab_rects(bounds, font)
            .get(index)
            .copied()
            .unwrap_or(Rect::ZERO)
    }

    /// How far the tabs can be scrolled along in a strip `bounds` wide: 0 while they fit.
    pub fn max_scroll(&self, font: &Font, bounds: Rect) -> f32 {
        self.tab_layout(bounds, font).1
    }

    /// Which tab is at a point, if any, for a context menu. Tabs scrolled out of the strip are never hit.
    pub fn tab_at(&self, font: &Font, bounds: Rect, point: Vec2) -> Option<usize> {
        let clip = Rect::new(
            bounds.x,
            bounds.y,
            (bounds.width - self.trailing_inset()).max(0.0),
            bounds.height,
        );
        if !point_in(clip, point) {
            return None;
        }
        self.tab_rects(bounds, font)
            .iter()
            .enumerate()
            .position(|(i, r)| point_in(*r, point) && !self.hidden_at_edge(i, *r, clip))
    }

    /// Whether a tab is left out: clipped tabs are hidden, and the open one is never.
    fn hidden_at_edge(&self, index: usize, rect: Rect, bounds: Rect) -> bool {
        self.hide_clipped_tabs()
            && self.active() != Some(index)
            && (rect.x < bounds.x - 0.5 || rect.right() > bounds.right() + 0.5)
    }

    /// Moves the tab dragged and the strip along with the pointer: the strip scrolls while the pointer is within
    /// reach of an edge, and whatever slot the tab is over then counts. Motion that is reduced steps instead.
    fn autoscroll(&mut self, ctx: &mut EventCtx, dt: f32) {
        let Some((px, py)) = self.drag_pointer else {
            return;
        };
        let bounds = ctx.bounds;
        let max_scroll = self.max_scroll(&ctx.font, bounds);
        let zone = (TAB_EDGE_ZONE * self.text_factor()).min(bounds.width * 0.25);
        let depth = if zone <= 0.0 {
            0.0
        } else if px < bounds.x + zone {
            -((bounds.x + zone - px) / zone).min(1.0)
        } else if px > bounds.right() - zone {
            ((px - (bounds.right() - zone)) / zone).min(1.0)
        } else {
            0.0
        };
        if depth == 0.0 || max_scroll <= 0.0 {
            self.edge_clock = 0.0;
            return;
        }
        let speed = Appearance::motion_speed();
        let delta = if speed > 0.0 {
            depth * TAB_EDGE_SPEED * dt * speed.min(4.0)
        } else {
            self.edge_clock += dt;
            if self.edge_clock < TAB_EDGE_PERIOD {
                return;
            }
            self.edge_clock = 0.0;
            TAB_EDGE_STEP * depth.signum()
        };
        let before = self.scroll_x().clamp(0.0, max_scroll);
        self.set_scroll_x((before + delta).clamp(0.0, max_scroll));
        if self.scroll_x() == before {
            return;
        }
        ctx.redraw();
        // The slots moved under a pointer that didn't: let the drag see where the tab is over now.
        let at = vec2_of(px, py);
        let synthetic = Event {
            time: 0.0,
            event: InputEvent::moved(at),
            modifiers: Default::default(),
            mouse: at,
        };
        self.drive_drag(ctx, &synthetic);
    }

    /// Hands an event to the drag of a tab, and moves the tab it says. Whether the drag took it.
    fn drive_drag(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        if !self.drag.active() {
            return false;
        }
        let slots = self.tab_rects(ctx.bounds, &ctx.font);
        let click = self.drag.click_candidate();
        match self.drag.track_strip(event, &slots, ctx) {
            Some((from, to)) => {
                self.move_tab(from, to);
                true
            }
            None => {
                if let InputEvent::Pointer(p) = &event.event
                    && p.phase == Phase::Up
                    && let Some(index) = click
                    && slots.get(index).is_some_and(|r| point_in(*r, p.position))
                    && self.set_active(index)
                {
                    ctx.emit(Action::Selected(index));
                    ctx.consume();
                    ctx.redraw();
                    return true;
                }
                false
            }
        }
    }

    /// The tab rectangles scrolled along, and the most the strip can scroll. Measures each title once.
    fn tab_layout(&self, bounds: Rect, font: &Font) -> (Vec<Rect>, f32) {
        let gap = self.gap();
        let avail_w = (bounds.width - self.trailing_inset()).max(0.0);
        let height = bounds.height.min(self.tab_height());
        let widths: Vec<f32> = (0..self.len())
            .map(|index| self.width_of(font, index))
            .map(|w| {
                if self.hide_clipped_tabs() && avail_w > 0.0 {
                    w.min(avail_w)
                } else {
                    w
                }
            })
            .collect();
        let content = widths.iter().sum::<f32>() + gap * widths.len().saturating_sub(1) as f32;
        let max_scroll = (content - avail_w).max(0.0);
        let mut x = bounds.x - self.scroll_x().clamp(0.0, max_scroll);
        let mut out = Vec::with_capacity(widths.len());
        for w in widths {
            out.push(Rect::new(x, bounds.y, w, height));
            x += w + gap;
        }
        (out, max_scroll)
    }

    fn tab_rects(&self, bounds: Rect, font: &Font) -> Vec<Rect> {
        self.tab_layout(bounds, font).0
    }

    /// Scrolls the active tab into sight, once for each change of the active tab, the tab count or the strip's width,
    /// so the wheel and the pointer can still scroll it away afterwards.
    fn sync_reveal(&mut self, bounds: Rect, font: &Font) -> bool {
        let key = (self.active(), self.len(), bounds.width);
        if self.revealed == key || bounds.width <= 0.0 {
            return false;
        }
        self.revealed = key;
        let Some(active) = self.active() else {
            return false;
        };
        let (rects, max_scroll) = self.tab_layout(bounds, font);
        let Some(r) = rects.get(active).copied() else {
            return false;
        };
        let before = self.scroll_x().clamp(0.0, max_scroll);
        let mut scroll = before;
        if r.right() > bounds.right() {
            scroll += r.right() - bounds.right();
        }
        if r.x < bounds.x {
            scroll -= bounds.x - r.x;
        }
        self.set_scroll_x(scroll.clamp(0.0, max_scroll));
        self.scroll_x() != before
    }

    /// Where the indicator of the active tab is meant to be: inset inside the flat bottom edge of the tab pill.
    fn indicator_target(&self, bounds: Rect, font: &Font, radius: f32) -> Option<(f32, f32)> {
        let active = self.active()?;
        let rects = self.tab_rects(bounds, font);
        let r = rects.get(active).copied()?;
        let pill_w = (r.width - 4.0).max(0.0);
        let inset = radius.max(8.0).min(pill_w * 0.25);
        let width = (pill_w - inset * 2.0).max(0.0);
        Some((r.x + 2.0 + inset - bounds.x + self.scroll_x(), width))
    }

    /// Eases the indicator toward the active tab, `1 - exp(-24 dt)` a step; it is put there at once on first layout
    /// and when the UI doesn't move.
    fn glide_indicator(&mut self, ctx: &mut EventCtx, dt: f32) {
        let radius = 6.0;
        let Some((tx, tw)) = self.indicator_target(ctx.bounds, &ctx.font, radius) else {
            self.indicator = None;
            return;
        };
        let Some((x, w)) = self.indicator else {
            self.indicator = Some((tx, tw));
            ctx.redraw();
            return;
        };
        if Appearance::motion_speed() <= 0.0 || self.drag.active() {
            if (x, w) != (tx, tw) {
                self.indicator = Some((tx, tw));
                ctx.redraw();
            }
            return;
        }
        let k = 1.0 - (-dt.max(0.0) * 24.0 * Appearance::motion_speed()).exp();
        let (mut nx, mut nw) = (x + (tx - x) * k, w + (tw - w) * k);
        if (tx - nx).abs() < 0.25 && (tw - nw).abs() < 0.25 {
            nx = tx;
            nw = tw;
        }
        if (nx, nw) != (x, w) {
            self.indicator = Some((nx, nw));
            ctx.redraw();
        }
    }

    fn close_rect(&self, tab: Rect) -> Rect {
        if let Some(face) = self.face {
            return (face.close)(tab);
        }
        let scale = self.text_factor();
        let side = TAB_CLOSE_BOX * scale;
        Rect::new(
            tab.right() - (TAB_CLOSE_MARGIN * scale + side),
            tab.y + (tab.height - side) * 0.5,
            side,
            side,
        )
    }
}

impl<T: AsRef<str> + 'static> Widget for TabStrip<T> {
    fn theme_changed(&mut self, theme: &crate::Theme) {
        self.apply_theme(theme.text_ratio(TAB_TEXT, TextRole::Body));
    }

    /// The wheel scrolls the tabs along while they don't fit.
    fn accepts_scroll(&self) -> bool {
        self.scroll_room > 0.0
    }

    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let gap = self.gap();
        let width = (0..self.len())
            .map(|index| self.width_of(font, index) + gap)
            .sum::<f32>()
            .max(100.0);
        Vec2::new(width, self.tab_height())
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let b = ctx.bounds;
        let theme = ctx.theme;
        let font = ctx.font;
        let scale = self.text_factor();
        let size = TAB_TEXT * scale;
        let cut = self.max_tab_width() > 0.0;
        let radius = theme.radius(6.0);
        let rects = self.tab_rects(b, font);
        let clip = Rect::new(
            b.x,
            b.y,
            (b.width - self.trailing_inset()).max(0.0),
            b.height,
        );
        if let Some(face) = self.face {
            ctx.canvas.clipped(clip, |canvas| {
                for (i, r) in rects.iter().enumerate() {
                    let r = self.drag.display(i, *r);
                    if r.right() >= clip.x && r.x <= clip.right() && !self.hidden_at_edge(i, r, clip) {
                        (face.paint)(canvas, font, theme, &self.shown(i, r));
                    }
                }
            });
            return;
        }
        ctx.canvas.clipped(clip, |canvas| {
            for (i, tab) in self.tabs().iter().enumerate() {
                let Some(r) = rects.get(i).copied() else {
                    continue;
                };
                let r = self.drag.display(i, r);
                // Only the tabs in sight cost anything.
                if r.right() < clip.x || r.x > clip.right() || self.hidden_at_edge(i, r, clip) {
                    continue;
                }
                let active = self.active() == Some(i);
                // Match C# TabStrip: flat borderless tabs with a subtle translucent pill
                // and inset bottom accent indicator on the selected tab only.
                let pill = Rect::new(
                    r.x + 2.0,
                    r.y + 3.0,
                    (r.width - 4.0).max(0.0),
                    (r.height - 6.0).max(0.0),
                );
                let active_bg = theme.raised();
                if active {
                    canvas.rounded_rect(pill, radius, active_bg);
                    canvas.stroke_rect(pill, radius, 1.0, theme.hairline());
                } else if i + 1 < rects.len() && self.active() != Some(i + 1) {
                    // A hairline between neighbours that are not lit, so tabs read as tabs.
                    let line =
                        Rect::new(r.right() - 0.5, r.y + 9.0, 1.0, (r.height - 18.0).max(0.0));
                    canvas.fill_rect(line, theme.hairline());
                }
                let label_color = if active {
                    crate::theme::ensure_contrast(theme.text, active_bg, 7.5)
                } else if tab.disabled {
                    theme.muted
                } else {
                    theme.readable_muted()
                };
                let mut x = r.x + TAB_PAD_X * scale;
                if let Some(ch) = (!tab.icon.is_empty())
                    .then(|| crate::display::codicon_char(&tab.icon))
                    .flatten()
                {
                    let side = font.line_height(size).round().max(10.0);
                    let icon_rect = Rect::new(x, r.y + (r.height - side) * 0.5, side, side);
                    crate::display::draw_codicon(canvas, ch, icon_rect, label_color, ctx.scale);
                    x += side + TAB_ICON_GAP * scale;
                }
                let reserve = if tab.closable {
                    TAB_CLOSE_ROOM * scale
                } else {
                    TAB_PAD_X * scale
                };
                let label_rect = Rect::new(x, r.y, (r.right() - reserve - x).max(0.0), r.height);
                let slanted = tab.slanted.then(|| font.slanted());
                // The top of the last letter reaches past the width of the text.
                let lean = if tab.slanted { (size * 0.2).ceil() } else { 0.0 };
                let shown_in = Rect::new(label_rect.x, label_rect.y, label_rect.width + lean, label_rect.height);
                canvas.clipped(shown_in, |c| {
                    let shown = if cut {
                        middle_cut(font, &tab.label, size, label_rect.width)
                    } else {
                        std::borrow::Cow::Borrowed(tab.label.as_str())
                    };
                    let text_h = font.measure(&shown, size).y;
                    let ty = r.y + ((r.height - text_h).max(0.0) * 0.5);
                    c.text(slanted.as_ref().unwrap_or(font), &shown, Vec2::new(x, ty), size, label_color);
                });
                if tab.closable {
                    let cr = self.close_rect(r);
                    if self.hovered_close == Some(i) {
                        canvas.rounded_rect(cr, 4.0 * scale, theme.text.with_alpha(0.10));
                    }
                    // A 12px glyph in the middle of the 20px box that takes the press.
                    let glyph = Rect::new(
                        cr.x + (cr.width - 12.0 * scale) * 0.5,
                        cr.y + (cr.height - 12.0 * scale) * 0.5,
                        12.0 * scale,
                        12.0 * scale,
                    );
                    if let Some(close_ch) = crate::display::codicon_char("close") {
                        crate::display::draw_codicon(
                            canvas,
                            close_ch,
                            glyph,
                            theme.muted,
                            ctx.scale,
                        );
                    } else {
                        let pad = 3.0 * scale;
                        canvas.line(
                            Vec2::new(cr.x + pad, cr.y + pad),
                            Vec2::new(cr.right() - pad, cr.bottom() - pad),
                            1.2 * scale,
                            theme.muted,
                        );
                        canvas.line(
                            Vec2::new(cr.right() - pad, cr.y + pad),
                            Vec2::new(cr.x + pad, cr.bottom() - pad),
                            1.2 * scale,
                            theme.muted,
                        );
                    }
                }
            }
            // The indicator of the active tab, slid to where it is by `glide_indicator`.
            if let Some(active) = self.active()
                && let Some(r) = rects.get(active).copied()
            {
                let pill_y = r.y + 3.0;
                let pill_h = (r.height - 6.0).max(0.0);
                let (rel_x, w) = self.indicator.unwrap_or_else(|| {
                    let pill_w = (r.width - 4.0).max(0.0);
                    let inset = radius.max(8.0).min(pill_w * 0.25);
                    (
                        r.x + 2.0 + inset - b.x + self.scroll_x(),
                        (pill_w - inset * 2.0).max(0.0),
                    )
                });
                if w > 0.0 {
                    let x = b.x - self.scroll_x() + rel_x;
                    canvas.rounded_rect(
                        Rect::new(x, pill_y + pill_h - 2.0, w, 2.0),
                        1.0,
                        theme.accent,
                    );
                }
            }
        });
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if !ctx.hovered {
            let was_over = self.hovered.take().is_some();
            if self.hovered_close.take().is_some() || was_over {
                ctx.redraw();
            }
        }
        if self.face.is_none() {
            self.glide_indicator(ctx, dt);
        }
        self.drag.tick(ctx, dt);
        let bounds = ctx.bounds;
        self.scroll_room = self.max_scroll(&ctx.font, bounds);
        if self.drag.active() {
            if !self.drag.torn() {
                self.autoscroll(ctx, dt);
            }
            return;
        }
        if self.drag_pointer.take().is_some() {
            // A drag that is over, dropped or cancelled, leaves the open tab in sight, whatever it was dragged past.
            self.edge_clock = 0.0;
            self.revealed.1 = usize::MAX;
        }
        if self.sync_reveal(bounds, &ctx.font) {
            ctx.redraw();
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if self.drag.active() {
            if let InputEvent::Pointer(p) = &event.event {
                self.drag_pointer = match p.phase {
                    Phase::Move => Some((p.position.x, p.position.y)),
                    _ => self.drag_pointer,
                };
            }
            if self.drive_drag(ctx, event) {
                return;
            }
        }
        if let InputEvent::Pointer(p) = &event.event
            && matches!(p.phase, Phase::Move | Phase::Down)
            && !self.drag.active()
        {
            let rects = self.tab_rects(ctx.bounds, &ctx.font);
            let over = rects.iter().enumerate().position(|(i, r)| {
                point_in(*r, p.position) && !self.hidden_at_edge(i, *r, ctx.bounds)
            });
            let closes = over.filter(|&i| {
                self.tabs()[i].closable && point_in(self.close_rect(rects[i]), p.position)
            });
            let has_changed = closes != self.hovered_close || (self.face.is_some() && over != self.hovered);
            (self.hovered, self.hovered_close) = (over, closes);
            if has_changed {
                ctx.redraw();
            }
        }
        match &event.event {
            InputEvent::Pointer(p) if p.phase == Phase::Down => {
                if p.button != horizon_input::MouseButton::Left
                    || self.drag.active()
                    || !point_in(ctx.bounds, p.position)
                {
                    return;
                }
                ctx.focus();
                let rects = self.tab_rects(ctx.bounds, &ctx.font);
                for (i, tab) in self.tabs().iter().enumerate() {
                    let Some(r) = rects.get(i).copied() else {
                        continue;
                    };
                    if !point_in(r, p.position) || self.hidden_at_edge(i, r, ctx.bounds) {
                        continue;
                    }
                    if tab.closable && point_in(self.close_rect(r), p.position) {
                        if self.close_tab(i).is_some() {
                            ctx.emit(Action::Changed);
                            ctx.consume();
                            ctx.redraw();
                        }
                        return;
                    }
                    if !tab.disabled {
                        self.drag_pointer = Some((p.position.x, p.position.y));
                        self.drag.start(i, p.position, r, ctx);
                        ctx.consume();
                        ctx.redraw();
                    }
                    return;
                }
            }
            InputEvent::Scroll(s) if ctx.hovered || ctx.focused => {
                let max_scroll = self.max_scroll(&ctx.font, ctx.bounds);
                if max_scroll <= 0.0 {
                    return;
                }
                let delta = s.pixels(Vec2::new(ctx.bounds.width, ctx.bounds.height));
                // A wheel scrolls along the strip; so does sideways scrolling.
                let along = if delta.x.abs() >= delta.y.abs() { delta.x } else { delta.y };
                if along == 0.0 {
                    return;
                }
                let before = self.scroll_x().clamp(0.0, max_scroll);
                let target = if self.hide_clipped_tabs() {
                    // Whole tabs at a time, so none is left cut off at the edge.
                    let rects = self.tab_rects(ctx.bounds, &ctx.font);
                    let first = rects
                        .iter()
                        .position(|r| r.x >= ctx.bounds.x - 0.5)
                        .unwrap_or(rects.len().saturating_sub(1));
                    // A swipe sends dozens of small events where a wheel sends one.
                    let back = if s.unit == ScrollUnit::Pixels {
                        let each = rects.get(first).map_or(horizon_input::NOTCH_POINTS, |r| r.width.max(1.0));
                        self.drag.swipe.take(along, each)
                    } else {
                        along.signum() as i32
                    };
                    let next = first.saturating_add_signed(-back as isize).min(rects.len().saturating_sub(1));
                    rects
                        .get(next)
                        .map_or(before, |r| before + (r.x - ctx.bounds.x))
                } else {
                    before - along
                };
                self.set_scroll_x(target.clamp(0.0, max_scroll));
                if self.scroll_x() != before {
                    ctx.consume();
                    ctx.redraw();
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                let out = self.handle_key(*key, mods_from_event(event));
                match out {
                    TabOutcome::Activated(i) => {
                        ctx.emit(Action::Selected(i));
                        ctx.consume();
                        ctx.redraw();
                    }
                    TabOutcome::Closed(i) => {
                        ctx.emit(Action::Custom(format!("tab-closed:{i}")));
                        ctx.consume();
                        ctx.redraw();
                    }
                    TabOutcome::Reordered { from, to } => {
                        self.drag
                            .events
                            .push(crate::panels::TabEvent::Moved { from, to });
                        ctx.emit(Action::Custom(format!("tab-moved:{from}->{to}")));
                        ctx.consume();
                        ctx.redraw();
                    }
                    TabOutcome::None => {}
                }
            }
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        true
    }
}

/// The tab row of a script or a program, with the text scale and the widest a tab gets that C# `TabStrip` has.
#[derive(Debug, Clone)]
pub struct TabStripView {
    pub strip: TabStrip<String>,
    quiet: bool,
}

impl TabStripView {
    pub fn new(strip: TabStrip<String>) -> Self {
        Self {
            strip,
            quiet: false,
        }
    }

    /// Softens the strip ([`crate::Theme::quiet_chrome`]) while another part of the window is
    /// being worked in.
    pub fn set_quiet(&mut self, quiet: bool) {
        self.quiet = quiet;
    }

    pub fn is_quiet(&self) -> bool {
        self.quiet
    }

    pub fn from_labels(labels: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self::new(TabStrip::new(
            labels
                .into_iter()
                .enumerate()
                .map(|(i, l)| crate::choices::TabItem::new(format!("tab-{i}"), l))
                .collect(),
        ))
    }

    /// Multiplier on the default text size; 0 for the default.
    pub fn text_scale(&self) -> f32 {
        self.strip.text_scale()
    }

    pub fn set_text_scale(&mut self, scale: f32) {
        self.strip.set_text_scale(scale);
    }

    pub fn with_text_scale(mut self, scale: f32) -> Self {
        self.set_text_scale(scale);
        self
    }

    /// Whether inactive tabs cut off at the strip's edges are left out, drawn and hit.
    pub fn hide_clipped_tabs(&self) -> bool {
        self.strip.hide_clipped_tabs()
    }

    pub fn set_hide_clipped_tabs(&mut self, hide: bool) {
        self.strip.set_hide_clipped_tabs(hide);
    }

    pub fn with_hide_clipped_tabs(mut self, hide: bool) -> Self {
        self.set_hide_clipped_tabs(hide);
        self
    }

    /// The widest a tab gets, its title cut short in the middle past that; 0 for as wide as its title.
    pub fn max_tab_width(&self) -> f32 {
        self.strip.max_tab_width()
    }

    pub fn set_max_tab_width(&mut self, width: f32) {
        self.strip.set_max_tab_width(width);
    }

    pub fn with_max_tab_width(mut self, width: f32) -> Self {
        self.set_max_tab_width(width);
        self
    }

    pub fn trailing_inset(&self) -> f32 {
        self.strip.trailing_inset()
    }

    pub fn set_trailing_inset(&mut self, inset: f32) {
        self.strip.set_trailing_inset(inset);
    }

    pub fn with_trailing_inset(mut self, inset: f32) -> Self {
        self.set_trailing_inset(inset);
        self
    }
}

impl Widget for TabStripView {
    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<crate::Cursor> {
        Some(crate::Cursor::Pointer)
    }
    fn theme_changed(&mut self, theme: &crate::Theme) {
        <TabStrip<String> as Widget>::theme_changed(&mut self.strip, theme);
    }

    fn accepts_scroll(&self) -> bool {
        <TabStrip<String> as Widget>::accepts_scroll(&self.strip)
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        <TabStrip<String> as Widget>::measure(&self.strip, font, available)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if !self.quiet {
            <TabStrip<String> as Widget>::paint(&self.strip, ctx);
            return;
        }
        let quiet = ctx.theme.quiet_chrome();
        let mut theme = *ctx.theme;
        theme.text = quiet.title;
        theme.muted = quiet.icon;
        theme.accent = quiet.accent;
        <TabStrip<String> as Widget>::paint(
            &self.strip,
            &mut Paint {
                canvas: &mut *ctx.canvas,
                theme: &theme,
                ..*ctx
            },
        );
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.strip.event(ctx, event);
    }
    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.strip.tick(ctx, dt);
    }
    fn focusable(&self) -> bool {
        true
    }
}

impl<T: AsRef<str> + 'static> Dropdown<T> {
    pub fn list_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        self.is_open().then(|| self.popup_rect(bounds, viewport))
    }
    /// Bounds of a popup row, zero at the top, as in the C# dropdown.
    pub fn row_bounds(&self, bounds: Rect, viewport: Rect, index: usize) -> Option<Rect> {
        let popup = self.list_bounds(bounds, viewport)?;
        let row = index;
        (row < self.visible_len().saturating_sub(self.first_visible()) && row < self.max_rows())
            .then(|| {
                Rect::new(
                    popup.x,
                    popup.y + row as f32 * POPUP_ROW_H,
                    popup.width,
                    POPUP_ROW_H,
                )
            })
    }
    fn popup_rect(&self, bounds: Rect, viewport: Rect) -> Rect {
        let max_h = self.max_rows() as f32 * POPUP_ROW_H;
        let row_h = POPUP_ROW_H;
        let want_h = (self.visible_len() as f32 * row_h).clamp(row_h, max_h);
        let below = Rect::new(bounds.x, bounds.bottom(), bounds.width.max(120.0), want_h);
        if below.bottom() <= viewport.bottom() || bounds.y - want_h < viewport.y {
            below
        } else {
            Rect::new(bounds.x, bounds.y - want_h, bounds.width.max(120.0), want_h)
        }
    }

    fn label_for(&self, index: usize) -> &str {
        self.items().get(index).map(AsRef::as_ref).unwrap_or("")
    }
}

impl<T: AsRef<str> + 'static> Widget for Dropdown<T> {
    fn opens_with_arrows(&self) -> bool {
        !self.is_open()
    }
    /// Only the open list scrolls, and only when it has more entries than its popup shows; a closed dropdown is
    /// just a box in the way.
    fn accepts_scroll(&self) -> bool {
        self.is_open() && self.visible_len() > self.max_rows()
    }
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x.max(120.0), 28.0)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let b = ctx.bounds;
        let bg = if ctx.enabled {
            ctx.theme.field()
        } else {
            ctx.theme.control()
        };
        ctx.canvas.fill_rect(b, bg);
        ctx.canvas.stroke_rect(
            b,
            2.0,
            1.0,
            if ctx.focused || self.is_open() {
                ctx.theme.accent
            } else {
                ctx.theme.border
            },
        );
        // What is chosen is shown as the locale has it; the filter being typed and the prompt are literal
        let chosen = self
            .selected()
            .map(|i| crate::controls::shown(self.label_for(i)));
        let label: &str = match &chosen {
            Some(label) => label,
            None if self.filter().is_empty() => "Select...",
            None => self.filter(),
        };
        let size = ctx.font.measure(label, self.text_size);
        let ty = b.y + ((b.height - size.y).max(0.0) * 0.5);
        ctx.canvas.clipped(
            Rect::new(
                b.x + PAD_X,
                b.y,
                (b.width - PAD_X * 2.0 - 20.0).max(0.0),
                b.height,
            ),
            |c| {
                c.text(
                    ctx.font,
                    label,
                    Vec2::new(b.x + PAD_X, ty),
                    self.text_size,
                    if self.selected().is_some() {
                        ctx.theme.text
                    } else {
                        ctx.theme.muted
                    },
                );
            },
        );
        // caret
        let cx = b.right() - 14.0;
        let cy = b.y + b.height * 0.5;
        ctx.canvas
            .fill_rect(Rect::new(cx - 4.0, cy - 1.0, 8.0, 1.0), ctx.theme.muted);
        ctx.canvas
            .fill_rect(Rect::new(cx - 2.0, cy + 1.0, 4.0, 1.0), ctx.theme.muted);
        ctx.canvas
            .fill_rect(Rect::new(cx - 0.5, cy + 3.0, 1.0, 1.0), ctx.theme.muted);
    }

    fn overlay_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        if self.is_open() {
            Some(self.popup_rect(bounds, viewport))
        } else {
            None
        }
    }

    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        if !self.is_open() {
            return;
        }
        let popup = self.popup_rect(ctx.bounds, ctx.viewport);
        ctx.canvas.fill_rect(popup, ctx.theme.elevated);
        ctx.canvas.stroke_rect(popup, 2.0, 1.0, ctx.theme.border);
        let row_h = POPUP_ROW_H;
        let max_rows = (popup.height / row_h).floor() as usize;
        let start = self.first_visible();
        let end = (start + max_rows).min(self.visible_len());
        for (row, vis_idx) in (start..end).enumerate() {
            let Some(item_index) = self.visible_indices().get(vis_idx).copied() else {
                continue;
            };
            let r = Rect::new(popup.x, popup.y + row as f32 * row_h, popup.width, row_h);
            let highlighted = self.highlighted() == Some(vis_idx);
            let selected = self.selected() == Some(item_index);
            if highlighted {
                ctx.canvas.fill_rect(r, ctx.theme.selection);
            } else if selected {
                ctx.canvas.fill_rect(r, ctx.theme.hover);
            }
            let label = crate::controls::shown(self.label_for(item_index));
            let label: &str = &label;
            ctx.canvas.clipped(r, |c| {
                let size = ctx.font.measure(label, self.text_size);
                let ty = r.y + ((r.height - size.y).max(0.0) * 0.5);
                c.text(
                    ctx.font,
                    label,
                    Vec2::new(r.x + PAD_X, ty),
                    self.text_size,
                    ctx.theme.text,
                );
            });
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let popup = self.popup_rect(ctx.bounds, ctx.viewport);
        match &event.event {
            InputEvent::Pointer(p) => match p.phase {
                // A middle press is left to the runtime, which starts autoscroll on it.
                Phase::Down if p.button == MouseButton::Middle => {}
                Phase::Down => {
                    let in_base = point_in(ctx.bounds, p.position);
                    let in_popup = self.is_open() && point_in(popup, p.position);
                    if in_base {
                        ctx.focus();
                        self.toggle();
                        ctx.emit(Action::Changed);
                        ctx.consume();
                        ctx.redraw();
                        return;
                    }
                    if in_popup {
                        let row_h = POPUP_ROW_H;
                        let start = self.first_visible();
                        let row = ((p.position.y - popup.y) / row_h).floor() as i32;
                        if row >= 0 {
                            let vis_idx = start + row as usize;
                            if vis_idx < self.visible_len() {
                                self.set_highlighted_visible(vis_idx);
                                let out = self.handle_key(Key::Enter, Modifiers::default());
                                if let DropdownOutcome::SelectionChanged(i) = out {
                                    ctx.emit(Action::Selected(i));
                                    ctx.emit(Action::Submitted(self.label_for(i).to_owned()));
                                } else {
                                    ctx.emit(Action::Changed);
                                }
                                ctx.consume();
                                ctx.redraw();
                            }
                        }
                        return;
                    }
                    if self.is_open() {
                        self.close();
                        ctx.emit(Action::Changed);
                        ctx.consume();
                        ctx.redraw();
                    }
                }
                Phase::Move => {
                    if self.is_open() && point_in(popup, p.position) {
                        let row_h = POPUP_ROW_H;
                        let start = self.first_visible();
                        let row = ((p.position.y - popup.y) / row_h).floor() as i32;
                        if row >= 0 {
                            let vis_idx = start + row as usize;
                            if vis_idx < self.visible_len() && self.highlighted() != Some(vis_idx) {
                                self.set_highlighted_visible(vis_idx);
                                ctx.redraw();
                            }
                        }
                    }
                }
                _ => {}
            },
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                let out = self.handle_key(*key, mods_from_event(event));
                match out {
                    DropdownOutcome::Opened
                    | DropdownOutcome::Closed
                    | DropdownOutcome::HighlightChanged
                    | DropdownOutcome::FilterChanged => {
                        self.reveal_highlight();
                        ctx.emit(Action::Changed);
                        ctx.consume();
                        ctx.redraw();
                    }
                    DropdownOutcome::SelectionChanged(i) => {
                        ctx.emit(Action::Selected(i));
                        ctx.emit(Action::Submitted(self.label_for(i).to_owned()));
                        ctx.consume();
                        ctx.redraw();
                    }
                    DropdownOutcome::None if self.keeps(*key) => ctx.consume(),
                    DropdownOutcome::None => {
                        if self.is_open() && *key == Key::Backspace && !self.filter().is_empty() {
                            let mut f = self.filter().to_owned();
                            f.pop();
                            self.set_filter(f, |item: &T| item.as_ref());
                            ctx.emit(Action::Changed);
                            ctx.consume();
                            ctx.redraw();
                        }
                    }
                }
            }
            InputEvent::Text(text) if ctx.focused && self.is_open() => {
                if text.is_empty() || text.chars().any(|c| c.is_control()) {
                    return;
                }
                let mut f = self.filter().to_owned();
                f.push_str(text);
                self.set_filter(f, |item: &T| item.as_ref());
                ctx.emit(Action::Changed);
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Scroll(s)
                if self.is_open() && (ctx.hovered || point_in(popup, event.mouse)) =>
            {
                let step = if s.unit == ScrollUnit::Pixels {
                    let row = popup.height / self.visible_len().min(self.max_rows()).max(1) as f32;
                    -self.swipe.take(s.delta.y, row.max(1.0)) as isize
                } else if s.delta.y < 0.0 {
                    1
                } else if s.delta.y > 0.0 {
                    -1
                } else {
                    0
                };
                if step != 0 {
                    self.scroll_rows(step);
                    ctx.consume();
                    ctx.redraw();
                }
            }
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        true
    }
}

impl Widget for Table<Vec<String>> {
    fn accepts_scroll(&self) -> bool {
        self.max_scroll() > 0.0
    }
    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        TableView::new(self.clone()).measure(font, available)
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        TableView::new(self.clone()).paint(ctx);
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        // Basic interactive behavior without persistent drag-resize state.
        let mut view = TableView::new(std::mem::take(self));
        view.event(ctx, event);
        *self = view.table;
    }
    fn focusable(&self) -> bool {
        true
    }
}

#[derive(Debug, Clone)]
pub struct ListBoxView<T: AsRef<str> + 'static> {
    pub list: ListBox<T>,
}

impl<T: AsRef<str> + 'static> ListBoxView<T> {
    pub fn new(list: ListBox<T>) -> Self {
        Self { list }
    }
}

fn scrollbar_track(area: Rect) -> Rect {
    Rect::new(
        area.right() - SCROLLBAR_W - 2.0,
        area.y + 2.0,
        SCROLLBAR_W,
        (area.height - 4.0).max(0.0),
    )
}
fn scrollbar_hit(area: Rect, content_h: f32, mouse: Vec2) -> bool {
    content_h > area.height + 0.5 && point_in(scrollbar_track(area), mouse)
}
