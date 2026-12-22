use std::cell::{Cell, RefCell};

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::Font;
use horizon_input::{
    Event, InputEvent, Key, Modifiers as InputModifiers, MouseButton, Phase, PointerKind,
    ScrollUnit,
};

use crate::display::{codicon_char, draw_codicon};
use crate::theme::TextRole;
use crate::tree::{
    Modifiers, TreeAction, TreeColumn, TreeDropTarget, TreeKey, TreeNodeId, TreeView, VisibleRow,
};
use crate::{Action, EventCtx, Paint, Theme, Widget};

/// Gap left of a cell's text inside its column (C# `LEFT_PAD`).
const LEFT_PAD: f32 = 6.0;
/// Gap between an icon and what follows it (C# `ICON_GAP`).
const ICON_GAP: f32 = 4.0;
/// Gap between a row's label and the detail/badge on its right (C# `DETAIL_GAP`).
const DETAIL_GAP: f32 = 10.0;
/// How far the pointer must travel before a press on a row becomes a drag (C# `DRAG_START`).
const DRAG_START: f32 = 6.0;
/// How near the top or bottom of the rows, in rows, the pointer scrolls a drag (C# `EDGE_ROWS`).
const EDGE_ROWS: f32 = 1.5;
/// How fast, in rows a second, a drag at the very edge scrolls (C# `EDGE_SPEED`).
const EDGE_SPEED: f32 = 14.0;
/// Thickness of the line along the top of a tree with the keyboard (C# `FocusLine`).
const FOCUS_LINE_HEIGHT: f32 = 2.0;
/// What a cut text ends in (C# `CUT`).
const ELLIPSIS: &str = "...";
/// Row height when neither the script nor the skin says one (the model's own default).
const DEFAULT_ROW_HEIGHT: f32 = 22.0;
/// Text size when neither the script nor the skin says one.
const DEFAULT_FONT_SIZE: f32 = 14.0;
/// Widest indent the scripted setter accepts.
const MAX_INDENT: f32 = 64.0;

/// Whether the key a drag copies with is held: Ctrl on Windows and Linux, Option (Alt) on a Mac, the way
/// Finder has it (C# `TreeView.CopyHeld`).
#[must_use]
pub fn copy_key_held(mods: InputModifiers) -> bool {
    copy_key_for(mods, cfg!(target_os = "macos"))
}

/// [`copy_key_held`] for a stated platform, so both can be checked from anywhere.
#[must_use]
pub fn copy_key_for(mods: InputModifiers, mac: bool) -> bool {
    if mac { mods.alt } else { mods.control }
}

/// Where column `column` starts inside `left..right`: its share of the sum of every column's width, negative
/// widths counting as nothing (C# `ColumnLeft`). The first column, an unknown one or a sum of nothing start at
/// `left`; a column past the last one ends at `right`.
#[must_use]
pub fn column_left(columns: &[TreeColumn], column: usize, left: f32, right: f32) -> f32 {
    if columns.is_empty() || column == 0 {
        return left;
    }
    let share = |c: &TreeColumn| {
        if c.width.is_finite() {
            c.width.max(0.0)
        } else {
            0.0
        }
    };
    let total: f32 = columns.iter().map(share).sum();
    let before: f32 = columns.iter().take(column).map(share).sum();
    if total > 0.0 {
        left + (right - left) * (before / total).min(1.0)
    } else {
        left
    }
}

/// `text` cut to `room` pixels with `"..."`, measured by `measure`; the whole text when it fits, nothing when
/// there is no room or not even two lots of dots fit (C# `Cut`). Cuts on character boundaries.
#[must_use]
pub fn fit_text_by(text: &str, room: f32, measure: impl Fn(&str) -> f32) -> String {
    if !(room > 0.0) || text.is_empty() {
        return String::new();
    }
    if measure(text) <= room {
        return text.to_owned();
    }
    if measure(ELLIPSIS) * 2.0 > room {
        return String::new();
    }
    let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    let (mut lo, mut hi) = (0usize, ends.len() - 1);
    // Longest prefix, in characters, that still fits with the dots after it.
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate = format!("{}{ELLIPSIS}", &text[..ends[mid]]);
        if measure(&candidate) <= room {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    // No blank left hanging before the dots (C# `CutLength`).
    let kept = text[..ends[lo]].trim_end();
    format!("{kept}{ELLIPSIS}")
}

/// [`fit_text_by`] with a font and text size.
#[must_use]
pub fn fit_text(font: &Font, text: &str, px: f32, room: f32) -> String {
    fit_text_by(text, room, |t| font.measure(t, px).x)
}

/// What the owner is told about a key on the picked row (C# `OnKey` with a character, `UIKeyboard.PASTE` and
/// `UIKeyboard.ESCAPE`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeKeyInput {
    /// A character typed, before the type-to-find sees it.
    Char(char),
    /// Something pasted; C# gives the owner no text (it reads the clipboard), here it is in the event.
    Paste(String),
    /// Escape, after a drag, an edit and a find have each had their turn.
    Escape,
}

/// The owner's say on a key on the picked row: `true` when it used it (C# `OnKey`).
pub type TreeKeyHandler = Box<dyn FnMut(TreeNodeId, &TreeKeyInput) -> bool>;

/// Real TreeView widget over the [`TreeView`] model/controller.
///
/// Owns scroll/hover/edit/drag interaction state while delegating row hierarchy,
/// selection, find/filter, and move safety to `TreeView`.
pub struct TreeWidget {
    tree: TreeView,
    scroll_y: f32,
    scroll_ease: crate::motion::SmoothScroll,
    scroll_view: Vec2,
    /// Effective row height: what was set, else the skin's, else the default, always in `16..=48`.
    row_height: f32,
    indent: f32,
    /// Effective text size: what was set, else the skin's body text, else the default, in `10..=32`.
    font_size: f32,
    /// What was asked for, kept raw apart from what the skin would give, so a theme change neither loses nor
    /// compounds it.
    row_height_set: Option<f32>,
    font_size_set: Option<f32>,
    /// The theme last seen by [`Widget::theme_changed`].
    theme: Option<Theme>,
    padding_x: f32,
    show_guides: bool,
    hovered: Option<TreeNodeId>,
    hovered_action: Option<(TreeNodeId, usize)>,
    drag: Option<DragState>,
    edit: Option<EditState>,
    last_click: Option<LastClick>,
    /// When true, arrows emit Pressed/Selected actions while navigating.
    arrows_press: bool,
    row_heights: RefCell<Vec<f32>>,
    content_width: Cell<f32>,
    /// Box behind the rows. `None` keeps the theme surface, a fully transparent colour draws nothing
    /// (C# `Color == null`).
    color: Option<Color>,
    /// Corner radius of the box and the border; `0` takes the skin's default.
    radius: f32,
    /// Whether the tree takes the keyboard (C# `TakesKeys`). A tree that doesn't is neither
    /// focusable nor reachable by key or text input.
    takes_keys: bool,
    /// Thin accent line along the top while the tree has the keyboard (C# `FocusLine`).
    focus_line: bool,
    hovered_header: Option<usize>,
    /// The owner's say on a key, paste or Escape on the picked row (C# `OnKey`).
    on_key: Option<TreeKeyHandler>,
    /// Whether those are also said as `tree.key:{id}:...` actions, for a script that can't hand a closure over.
    key_events: bool,
}

/// What the drag's tag shows: its text, the icon of what is carried and whether the drop copies.
struct DragTag {
    text: String,
    icon: Option<char>,
    copy: bool,
}

#[derive(Clone, Debug)]
struct DragState {
    source: TreeNodeId,
    sources: Vec<TreeNodeId>,
    started: bool,
    start_pos: Vec2,
    /// Last pointer position seen, for the edge scroll and the tag.
    pos: Vec2,
    over: Option<TreeNodeId>,
    target: Option<TreeDropTarget>,
    copy: bool,
}

#[derive(Clone, Debug)]
struct EditState {
    node: TreeNodeId,
    buffer: String,
    cursor: usize,
}

#[derive(Clone, Copy, Debug)]
struct LastClick {
    node: TreeNodeId,
    time: f64,
    pos: Vec2,
}

impl Default for TreeWidget {
    fn default() -> Self {
        Self::new(TreeView::new())
    }
}

impl TreeWidget {
    #[must_use]
    pub fn new(tree: TreeView) -> Self {
        // The model starts at the default: a different row height was chosen by whoever built it.
        let model_row = tree.row_height();
        let row_height_set =
            ((model_row - DEFAULT_ROW_HEIGHT).abs() > f32::EPSILON).then_some(model_row);
        let row_height = model_row.max(18.0);
        let indent = tree.indent().max(12.0);
        let arrows_press = tree.arrows_press();
        let mut this = Self {
            tree,
            scroll_y: 0.0,
            scroll_ease: crate::motion::SmoothScroll::new(),
            scroll_view: Vec2::ZERO,
            row_height,
            indent,
            font_size: DEFAULT_FONT_SIZE,
            row_height_set,
            font_size_set: None,
            theme: None,
            padding_x: 8.0,
            show_guides: true,
            hovered: None,
            hovered_action: None,
            drag: None,
            edit: None,
            last_click: None,
            arrows_press,
            row_heights: RefCell::new(Vec::new()),
            content_width: Cell::new(0.0),
            color: None,
            radius: 0.0,
            takes_keys: true,
            focus_line: false,
            hovered_header: None,
            on_key: None,
            key_events: false,
        };
        this.tree.set_row_height(this.row_height);
        this.tree.set_indent(this.indent);
        this
    }

    #[must_use]
    pub fn tree(&self) -> &TreeView {
        &self.tree
    }

    pub fn tree_mut(&mut self) -> &mut TreeView {
        &mut self.tree
    }

    pub fn set_tree(&mut self, tree: TreeView) {
        self.tree = tree;
        self.sync_metrics();
    }

    fn sync_metrics(&mut self) {
        self.tree.set_row_height(self.row_height);
        self.tree.set_indent(self.indent);
    }

    /// Sets the row height, `16..=48` pixels, over the skin's; a value that isn't finite changes nothing.
    pub fn set_row_height(&mut self, value: f32) {
        if value.is_finite() {
            self.row_height_set = Some(value);
            self.refresh_metrics();
        }
    }

    /// Sets the text size, `10..=32` pixels, over the skin's; a value that isn't finite changes nothing.
    pub fn set_font_size(&mut self, value: f32) {
        if value.is_finite() {
            self.font_size_set = Some(value);
            self.refresh_metrics();
        }
    }

    /// Takes back what [`Self::set_row_height`] said: the skin's row height, else the default.
    pub fn clear_row_height(&mut self) {
        self.row_height_set = None;
        self.refresh_metrics();
    }

    /// Takes back what [`Self::set_font_size`] said: the skin's body text size, else the default.
    pub fn clear_font_size(&mut self) {
        self.font_size_set = None;
        self.refresh_metrics();
    }

    /// The row height that was set, if one was; the skin's and the default are not it.
    #[must_use]
    pub fn row_height_override(&self) -> Option<f32> {
        self.row_height_set
    }

    /// The text size that was set, if one was.
    #[must_use]
    pub fn font_size_override(&self) -> Option<f32> {
        self.font_size_set
    }

    /// Works the effective row height and text size out again from what was set, the skin and the defaults, so a
    /// repeated theme change lands on the same numbers. Row heights measured for wrapping are dropped when the
    /// sizes move.
    fn refresh_metrics(&mut self) {
        let (skin_row, skin_font) = match &self.theme {
            Some(theme) => (
                theme.row_height(DEFAULT_ROW_HEIGHT),
                theme.text_size(DEFAULT_FONT_SIZE, TextRole::Body),
            ),
            None => (DEFAULT_ROW_HEIGHT, DEFAULT_FONT_SIZE),
        };
        let pick = |set: Option<f32>, skin: f32, default: f32| {
            set.unwrap_or(if skin.is_finite() { skin } else { default })
        };
        let row = pick(self.row_height_set, skin_row, DEFAULT_ROW_HEIGHT).clamp(16.0, 48.0);
        let font = pick(self.font_size_set, skin_font, DEFAULT_FONT_SIZE).clamp(10.0, 32.0);
        let moved = row != self.row_height || font != self.font_size;
        self.row_height = row;
        self.font_size = font;
        self.sync_metrics();
        if moved {
            self.row_heights.get_mut().clear();
        }
    }

    pub fn set_columns(&mut self, columns: Vec<TreeColumn>) {
        self.tree.set_columns(columns);
    }

    pub fn set_show_guides(&mut self, show: bool) {
        self.show_guides = show;
    }

    pub fn set_arrows_press(&mut self, value: bool) {
        self.arrows_press = value;
        self.tree.set_arrows_press(value);
    }

    /// Row height in pixels (script `row_height`).
    #[must_use]
    pub fn row_height(&self) -> f32 {
        self.row_height
    }

    /// Text size in pixels (script `text_scale` sets it through [`Self::set_font_size`]).
    #[must_use]
    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    /// Whether the indent guides are drawn (script `guides`).
    #[must_use]
    pub fn show_guides(&self) -> bool {
        self.show_guides
    }

    /// Whether the arrows press the row they land on (script `arrows_press`).
    #[must_use]
    pub fn arrows_press(&self) -> bool {
        self.arrows_press
    }

    /// Pixels each depth level moves a row right (script `indent`).
    #[must_use]
    pub fn indent(&self) -> f32 {
        self.indent
    }

    /// Sets the indent, `0..=64` pixels; a value that isn't finite changes nothing.
    pub fn set_indent(&mut self, value: f32) {
        if value.is_finite() {
            self.indent = value.clamp(0.0, MAX_INDENT);
            self.sync_metrics();
        }
    }

    /// The box behind the rows (script `color`): `None` is the theme's surface, a transparent colour draws no box.
    #[must_use]
    pub fn color(&self) -> Option<Color> {
        self.color
    }

    /// Sets the box behind the rows; `None` goes back to the theme's surface.
    pub fn set_color(&mut self, color: Option<Color>) {
        self.color = color;
    }

    /// Corner radius of the box and the border, `0` for the skin's (script `radius`).
    #[must_use]
    pub fn radius(&self) -> f32 {
        self.radius
    }

    /// Sets the corner radius; below zero or not finite is `0`, the skin's.
    pub fn set_radius(&mut self, value: f32) {
        self.radius = if value.is_finite() {
            value.max(0.0)
        } else {
            0.0
        };
    }

    /// Whether the tree takes the keyboard (script `takes_keys`, default `true`).
    #[must_use]
    pub fn takes_keys(&self) -> bool {
        self.takes_keys
    }

    /// Sets whether the tree takes the keyboard. Without it the tree isn't focusable, a press doesn't focus it
    /// and keys and typed text pass it by, so an editor's shortcuts aren't withheld. An edit in progress ends.
    pub fn set_takes_keys(&mut self, value: bool) {
        self.takes_keys = value;
        if !value && self.edit.take().is_some() {
            let _ = self.tree.cancel_edit();
        }
    }

    /// Whether a thin accent line runs along the top while the tree has the keyboard (script `focus_line`).
    #[must_use]
    pub fn focus_line(&self) -> bool {
        self.focus_line
    }

    /// Sets the focus line.
    pub fn set_focus_line(&mut self, value: bool) {
        self.focus_line = value;
    }

    /// Sets the owner's say on a key, a paste or Escape on the picked row. With one, a tree takes a paste even
    /// when it has no use of it itself (C# `TakesEmptyPaste => OnKey is not null`).
    pub fn set_on_key(&mut self, handler: Option<TreeKeyHandler>) {
        self.on_key = handler;
    }

    /// Whether keys, pastes and Escape on the picked row are said as actions too: `tree.key:{id}:char:{c}`,
    /// `tree.key:{id}:paste` and `tree.key:{id}:escape`.
    #[must_use]
    pub fn key_events(&self) -> bool {
        self.key_events
    }

    /// Sets whether keys on the picked row are said as actions.
    pub fn set_key_events(&mut self, value: bool) {
        self.key_events = value;
    }

    /// Whether anything is listening for the keys of the picked row.
    #[must_use]
    pub fn wants_keys(&self) -> bool {
        self.on_key.is_some() || self.key_events
    }

    /// Tells the owner of a key on the picked row. `true` when the owner's handler used it; the action, if
    /// asked for, is said either way. `false` without a picked row or a listener.
    fn owner_key(&mut self, ctx: &mut EventCtx, input: &TreeKeyInput) -> bool {
        let Some(id) = self.tree.selected() else {
            return false;
        };
        if self.key_events {
            let said = match input {
                TreeKeyInput::Char(c) => format!("char:{c}"),
                TreeKeyInput::Paste(_) => "paste".to_owned(),
                TreeKeyInput::Escape => "escape".to_owned(),
            };
            ctx.emit(Action::Custom(format!("tree.key:{}:{said}", id.get())));
        }
        self.on_key
            .as_mut()
            .is_some_and(|handler| handler(id, input))
    }

    /// Scroll offset of the rows in pixels.
    #[must_use]
    pub fn scroll_offset(&self) -> f32 {
        self.scroll_y
    }

    /// The column title the pointer is on, as of the last pointer move.
    #[must_use]
    pub fn hovered_header(&self) -> Option<usize> {
        self.hovered_header
    }

    /// Whether a drag is going on, the pointer past the distance that makes a press a drag.
    #[must_use]
    pub fn is_dragging(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| d.started)
    }

    /// Height of the strip of column titles, nothing without columns.
    #[must_use]
    pub fn header_height(&self) -> f32 {
        if self.tree.columns().is_empty() {
            0.0
        } else {
            self.row_height
        }
    }

    /// Where the rows go inside `bounds`, under the strip of titles.
    #[must_use]
    pub fn rows_area(&self, bounds: Rect) -> Rect {
        let header = self.header_height();
        Rect::new(
            bounds.x,
            bounds.y + header,
            bounds.width,
            (bounds.height - header).max(0.0),
        )
    }

    /// Where column `column`'s title is inside a tree at `bounds`; `None` without that column.
    #[must_use]
    pub fn header_bounds(&self, bounds: Rect, column: usize) -> Option<Rect> {
        let columns = self.tree.columns();
        if column >= columns.len() {
            return None;
        }
        let from = column_left(columns, column, bounds.x, bounds.right());
        let to = if column + 1 == columns.len() {
            bounds.right()
        } else {
            column_left(columns, column + 1, bounds.x, bounds.right())
        };
        Some(Rect::new(
            from,
            bounds.y,
            (to - from).max(0.0),
            self.header_height(),
        ))
    }

    /// Which column title a point is on.
    #[must_use]
    pub fn header_at(&self, bounds: Rect, point: Vec2) -> Option<usize> {
        (0..self.tree.columns().len()).find(|&c| {
            self.header_bounds(bounds, c)
                .is_some_and(|r| r.contains(point))
        })
    }

    /// Where a visible node's row is inside a tree at `bounds` right now, scroll counted; `None` for a node out
    /// of the visible rows. It may lie outside `bounds` when scrolled out of sight.
    #[must_use]
    pub fn row_bounds(&self, bounds: Rect, node: TreeNodeId) -> Option<Rect> {
        let index = self.tree.row_index_of(node)?;
        Some(self.row_rect(self.rows_area(bounds), index))
    }

    /// Where a visible node's text in a column is drawn, as far as its letters go: `None` without columns, for a
    /// node that isn't visible, a column with nothing in it or one with no room (C# `CellBounds`).
    #[must_use]
    pub fn cell_bounds(
        &self,
        bounds: Rect,
        font: &Font,
        node: TreeNodeId,
        column: usize,
    ) -> Option<Rect> {
        let index = self.tree.row_index_of(node)?;
        let row = self.tree.visible_row(index)?;
        let row_rect = self.row_rect(self.rows_area(bounds), index);
        let (shown, x, _) = self.cell(font, row, column, bounds, self.label_left(bounds.x, row))?;
        if shown.is_empty() {
            return None;
        }
        let size = font.measure(&shown, self.cell_px(column));
        let top = Self::text_top(font, row_rect, self.cell_px(column));
        Some(Rect::new(x, top, size.x, size.y))
    }

    /// A column title pressed as if by the pointer, for a script or test: emits `tree.header:{column}` for the
    /// owner, who sorts the rows and says which column is sorted (the model keeps `sort_column`). `false` for a
    /// column that doesn't exist.
    pub fn press_header(&mut self, ctx: &mut EventCtx, column: usize) -> bool {
        if column >= self.tree.columns().len() {
            return false;
        }
        ctx.emit(Action::Custom(format!("tree.header:{column}")));
        ctx.redraw();
        true
    }

    fn sync_tree_row_heights(&mut self) {
        let heights = self.row_heights.borrow().clone();
        if heights.len() == self.tree.visible_rows().len() {
            self.tree.set_visible_row_heights(heights);
        }
    }

    fn content_height(&self) -> f32 {
        self.total_height()
    }

    fn max_scroll(&self, viewport: Rect) -> f32 {
        (self.content_height() - viewport.height.max(0.0)).max(0.0)
    }

    fn clamp_scroll(&mut self, viewport: Rect) {
        let max = self.max_scroll(viewport);
        if !self.scroll_y.is_finite() {
            self.scroll_y = 0.0;
        }
        self.scroll_y = self.scroll_y.clamp(0.0, max);
        self.tree.set_scroll_offset(self.scroll_y);
    }

    fn row_rect(&self, bounds: Rect, index: usize) -> Rect {
        let y = bounds.y + self.row_y(index) - self.scroll_y;
        Rect::new(bounds.x, y, bounds.width, self.row_h(index))
    }

    fn row_at_point(&self, bounds: Rect, point: Vec2) -> Option<(usize, VisibleRow)> {
        if !bounds.contains(point) {
            return None;
        }
        let local_y = (point.y - bounds.y + self.scroll_y).max(0.0);
        let idx = self.row_at_y(local_y)?;
        let row = self.tree.visible_row(idx)?.clone();
        Some((idx, row))
    }

    fn chevron_rect(&self, bounds: Rect, row_y: f32, depth: usize) -> Rect {
        let x = bounds.x + self.padding_x + depth as f32 * self.indent;
        let side = self.icon_side();
        Rect::new(
            x,
            row_y + ((self.row_height - side) * 0.5).max(0.0),
            side,
            side,
        )
    }

    fn column_layout(&self, bounds: Rect) -> Vec<(Rect, &TreeColumn)> {
        self.tree
            .columns()
            .iter()
            .enumerate()
            .filter_map(|(i, col)| self.header_bounds(bounds, i).map(|r| (r, col)))
            .collect()
    }

    /// Text size of a column's cell: the label at full size, the others a notch down like the detail they carry.
    fn cell_px(&self, column: usize) -> f32 {
        if column == 0 {
            self.font_size
        } else {
            self.font_size * 0.9
        }
    }

    /// Side of the chevron/icon slot (C# uses Round(line * 0.62) for both).
    fn icon_side(&self) -> f32 {
        (self.row_height * 0.62).round().max(10.0)
    }

    // Canvas::text adds the shaped baseline to its top-left origin.
    fn text_top(font: &Font, area: Rect, px: f32) -> f32 {
        area.y + (area.height - font.line_height(px)) * 0.5
    }

    /// Where a row's label starts: past its depth, its chevron slot and its icon.
    fn label_left(&self, left: f32, row: &VisibleRow) -> f32 {
        let node = self.tree.node(row.id);
        let has_children = node.is_some_and(|n| n.has_children());
        let expanded = node.is_some_and(|n| n.expanded);
        let icon = node.map(|n| n.icon.as_str()).unwrap_or("");
        let slot = self.icon_side();
        let mut x = left + self.padding_x + row.depth as f32 * self.indent + slot + ICON_GAP;
        if Self::resolve_codicon(icon, has_children, expanded).is_some() {
            x += slot + ICON_GAP;
        }
        x
    }

    /// What a row says in a column, cut to the column, where it starts and the room it has (C# `Cell`): column 0
    /// is the label from `label_left`, 1 the detail, 2 the note, 3 the badge, each left aligned a little in from
    /// its column's left edge. `None` without columns or past the fourth.
    fn cell(
        &self,
        font: &Font,
        row: &VisibleRow,
        column: usize,
        bounds: Rect,
        label_left: f32,
    ) -> Option<(String, f32, f32)> {
        let columns = self.tree.columns();
        if column >= columns.len() {
            return None;
        }
        let node = self.tree.node(row.id)?;
        let text = match column {
            0 => row.text.as_str(),
            1 => node.detail.as_str(),
            2 => node.note.as_str(),
            3 => node.badge.as_str(),
            _ => return None,
        };
        let from = if column == 0 {
            label_left
        } else {
            column_left(columns, column, bounds.x, bounds.right()) + LEFT_PAD
        };
        let to = if column + 1 >= columns.len() {
            bounds.right() - LEFT_PAD
        } else {
            column_left(columns, column + 1, bounds.x, bounds.right()) - LEFT_PAD
        };
        let room = (to - from).max(0.0);
        // A row whose text wraps keeps all of it, the wrapping is its way of fitting.
        let shown = if column == 0 && node.wraps {
            if room > 0.0 {
                text.to_owned()
            } else {
                String::new()
            }
        } else {
            fit_text(font, text, self.cell_px(column), room)
        };
        Some((shown, from, room))
    }

    fn ensure_visible_selection(&mut self, font: &Font, rows_bounds: Rect) {
        if self.row_heights.borrow().len() != self.tree.visible_rows().len() {
            self.compute_row_heights(font, rows_bounds.width);
            self.sync_tree_row_heights();
        }
        if let Some(sel) = self.tree.selected() {
            if self.row_heights.borrow().len() == self.tree.visible_rows().len() {
                let _ = self.tree.reveal_in_view_variable(sel, rows_bounds.height);
            } else {
                let _ = self
                    .tree
                    .reveal_in_view(sel, rows_bounds.height, self.row_height);
            }
            self.scroll_y = self.tree.scroll_offset();
            self.clamp_scroll(rows_bounds);
        }
    }

    fn resolve_codicon(name: &str, has_children: bool, expanded: bool) -> Option<char> {
        let normalized = name.trim();
        if normalized.is_empty() {
            return None;
        }
        let mapped = match normalized.to_ascii_lowercase().as_str() {
            "dir" | "directory" | "folder" => {
                if expanded {
                    "folder-opened"
                } else {
                    "folder"
                }
            }
            "folder-open" | "folder_open" | "folder-opened" | "folder_opened" => "folder-opened",
            "doc" | "document" => "file",
            "media" | "image" | "img" => "file-media",
            "zip" | "archive" => "file-zip",
            "pdf" => "file-pdf",
            "binary" | "bin" => "file-binary",
            "text" | "txt" => "file-text",
            "md" => "markdown",
            "cfg" | "config" => "settings",
            "db" => "database",
            _ => normalized,
        };
        if let Some(ch) = codicon_char(mapped).or_else(|| codicon_char(normalized)) {
            return Some(ch);
        }
        if normalized.chars().count() == 1 {
            return normalized.chars().next();
        }
        codicon_char(if has_children {
            if expanded { "folder-opened" } else { "folder" }
        } else {
            "file"
        })
    }

    fn modifiers(mods: InputModifiers) -> Modifiers {
        Modifiers {
            ctrl: mods.control || mods.super_key,
            shift: mods.shift,
            alt: mods.alt,
        }
    }
}

impl TreeWidget {
    fn emit_selection_actions(&self, ctx: &mut EventCtx, before: Option<TreeNodeId>) {
        let after = self.tree.selected();
        if after != before {
            if let Some(id) = after {
                if let Some(idx) = self.tree.row_index_of(id) {
                    ctx.emit(Action::Selected(idx));
                }
                ctx.emit(Action::Custom(format!("tree.select:{}", id.get())));
            }
        }
    }

    fn begin_edit_for_selected(&mut self, ctx: &mut EventCtx) {
        let Some(id) = self.tree.selected() else {
            return;
        };
        let Some(node) = self.tree.node(id) else {
            return;
        };
        let text = node.text.clone();
        let cursor = text.chars().count();
        self.edit = Some(EditState {
            node: id,
            buffer: text.clone(),
            cursor,
        });
        let _ = self.tree.begin_edit(id, text, 0, cursor);
        ctx.focus();
        ctx.redraw();
    }

    fn commit_edit(&mut self, ctx: &mut EventCtx) {
        let Some(edit) = self.edit.take() else {
            return;
        };
        let node_id = edit.node;
        let text = edit.buffer.clone();
        let _ = self.tree.commit_edit();
        if let Some(node) = self.tree.node_mut(node_id) {
            node.text = text.clone();
        }
        self.tree.refresh_visible();
        ctx.emit(Action::Submitted(text));
        ctx.emit(Action::Changed);
        ctx.redraw();
    }

    fn cancel_edit(&mut self, ctx: &mut EventCtx) {
        if self.edit.take().is_some() {
            let _ = self.tree.cancel_edit();
            ctx.redraw();
        }
    }

    fn handle_text_input(&mut self, ctx: &mut EventCtx, text: &str) {
        if text.is_empty() || !self.takes_keys {
            return;
        }
        if let Some(edit) = &mut self.edit {
            for ch in text.chars() {
                if ch.is_control() {
                    continue;
                }
                edit.buffer.insert_str(
                    byte_index_at_char(&edit.buffer, edit.cursor),
                    &ch.to_string(),
                );
                edit.cursor += 1;
            }
            self.tree.set_edit_text(edit.buffer.clone());
            ctx.redraw();
            return;
        }

        // The owner has first go at a character, a row of its own can mean something by it; then type-to-find
        let find = self.tree.type_to_find();
        if find || self.wants_keys() {
            let mut changed = false;
            for ch in text.chars() {
                if ch.is_control() {
                    continue;
                }
                if self.owner_key(ctx, &TreeKeyInput::Char(ch)) {
                    ctx.redraw();
                    ctx.consume();
                    continue;
                }
                if !find {
                    continue;
                }
                let before = self.tree.selected();
                if self.tree.type_find_char(ch) {
                    changed = true;
                    self.emit_selection_actions(ctx, before);
                }
            }
            if changed {
                let rows_bounds = self.rows_viewport(ctx.bounds, ctx.viewport);
                self.ensure_visible_selection(&ctx.font, rows_bounds);
                ctx.redraw();
                ctx.consume();
            }
        }
    }

    /// A paste: into the name being edited, else to the owner for the picked row (C# `OnPaste`).
    fn handle_paste(&mut self, ctx: &mut EventCtx, text: &str) {
        if !self.takes_keys {
            return;
        }
        if self.edit.is_some() {
            self.handle_text_input(ctx, text);
            ctx.consume();
            return;
        }
        if self.wants_keys() && self.tree.selected().is_some() {
            let used = self.owner_key(ctx, &TreeKeyInput::Paste(text.to_owned()));
            if used {
                ctx.redraw();
            }
            ctx.consume();
        }
    }

    fn rows_viewport(&self, bounds: Rect, viewport: Rect) -> Rect {
        let rows_bounds = self.rows_area(bounds);
        if viewport.is_empty() {
            rows_bounds
        } else {
            rows_bounds.intersection(viewport).unwrap_or(rows_bounds)
        }
    }

    fn handle_key(
        &mut self,
        ctx: &mut EventCtx,
        key: Key,
        down: bool,
        _repeat: bool,
        mods: InputModifiers,
    ) {
        if !down || !self.takes_keys {
            return;
        }

        if self.edit.is_some() {
            match key {
                Key::Enter => {
                    self.commit_edit(ctx);
                    ctx.consume();
                }
                Key::Escape => {
                    self.cancel_edit(ctx);
                    ctx.consume();
                }
                Key::Backspace => {
                    let mut e = self.edit.take().unwrap();
                    if e.cursor > 0 {
                        let start = byte_index_at_char(&e.buffer, e.cursor - 1);
                        let end = byte_index_at_char(&e.buffer, e.cursor);
                        e.buffer.replace_range(start..end, "");
                        e.cursor -= 1;
                    }
                    self.tree.set_edit_text(e.buffer.clone());
                    self.edit = Some(e);
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Left => {
                    if let Some(e) = &mut self.edit {
                        e.cursor = e.cursor.saturating_sub(1);
                    }
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Right => {
                    if let Some(e) = &mut self.edit {
                        let len = e.buffer.chars().count();
                        e.cursor = (e.cursor + 1).min(len);
                    }
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Home => {
                    if let Some(e) = &mut self.edit {
                        e.cursor = 0;
                    }
                    ctx.redraw();
                    ctx.consume();
                }
                Key::End => {
                    if let Some(e) = &mut self.edit {
                        e.cursor = e.buffer.chars().count();
                    }
                    ctx.redraw();
                    ctx.consume();
                }
                _ => {}
            }
            return;
        }

        // Escape drops what is being dragged, nothing moves (C# `CancelDrag`).
        if key == Key::Escape && self.cancel_drag(ctx) {
            return;
        }

        // Ctrl+C copies selected node text before key match returns early.
        if mods.primary() && key == Key::C {
            if let Some(id) = self.tree.selected() {
                if let Some(node) = self.tree.node(id) {
                    ctx.copy_text(node.text.clone());
                    ctx.consume();
                    return;
                }
            }
        }

        // Ctrl+A / Super+A selects all visible rows when multi-select is active.
        if mods.primary() && key == Key::A && self.tree.multi_select() {
            let before = self.tree.selected();
            if self.tree.select_all_visible() {
                self.emit_selection_actions(ctx, before);
                ctx.emit(Action::Changed);
                ctx.redraw();
            }
            ctx.consume();
            return;
        }

        let rows_bounds = self.rows_viewport(ctx.bounds, ctx.viewport);
        let page_rows = (rows_bounds.height / self.row_height.max(1.0))
            .floor()
            .max(1.0) as usize;
        let before = self.tree.selected();
        let outcome = match key {
            Key::Up => {
                if mods.shift && self.tree.multi_select() {
                    self.tree.move_visible_cursor(-1, true)
                } else {
                    self.tree.handle_key(TreeKey::Up)
                }
            }
            Key::Down => {
                if mods.shift && self.tree.multi_select() {
                    self.tree.move_visible_cursor(1, true)
                } else {
                    self.tree.handle_key(TreeKey::Down)
                }
            }
            Key::Home => {
                if mods.shift && self.tree.multi_select() {
                    self.tree.select_edge_visible(false, true)
                } else {
                    self.tree.handle_key(TreeKey::Home)
                }
            }
            Key::End => {
                if mods.shift && self.tree.multi_select() {
                    self.tree.select_edge_visible(true, true)
                } else {
                    self.tree.handle_key(TreeKey::End)
                }
            }
            Key::PageUp => {
                if mods.shift && self.tree.multi_select() {
                    self.tree.move_visible_cursor(-(page_rows as isize), true)
                } else {
                    self.tree.handle_key(TreeKey::PageUp(page_rows))
                }
            }
            Key::PageDown => {
                if mods.shift && self.tree.multi_select() {
                    self.tree.move_visible_cursor(page_rows as isize, true)
                } else {
                    self.tree.handle_key(TreeKey::PageDown(page_rows))
                }
            }
            Key::Left => self.tree.handle_key(TreeKey::Left),
            Key::Right => self.tree.handle_key(TreeKey::Right),
            Key::Enter => self.tree.handle_key(TreeKey::Enter),
            Key::Space => self.tree.handle_key(TreeKey::Space),
            Key::Escape => self.tree.handle_key(TreeKey::Escape),
            Key::Backspace => self.tree.handle_key(TreeKey::Backspace),
            Key::F2 => {
                self.begin_edit_for_selected(ctx);
                return;
            }
            _ => return,
        };

        // What no drag, edit or find took of Escape is the owner's
        if key == Key::Escape
            && !outcome.consumed
            && !outcome.find_changed
            && self.owner_key(ctx, &TreeKeyInput::Escape)
        {
            ctx.redraw();
            ctx.consume();
            return;
        }

        if outcome.selection_changed
            || outcome.pressed.is_some()
            || outcome.activated.is_some()
            || outcome.toggled.is_some()
            || outcome.action_invoked.is_some()
            || outcome.find_changed
        {
            if outcome.selection_changed {
                self.emit_selection_actions(ctx, before);
            }
            if let Some(id) = outcome.pressed {
                if let Some(idx) = self.tree.row_index_of(id) {
                    ctx.emit(Action::Pressed);
                    ctx.emit(Action::Selected(idx));
                }
            }
            if let Some(id) = outcome.activated {
                if let Some(idx) = self.tree.row_index_of(id) {
                    ctx.emit(Action::Selected(idx));
                }
                ctx.emit(Action::Submitted(
                    self.tree
                        .node(id)
                        .map(|n| n.text.clone())
                        .unwrap_or_default(),
                ));
            }
            if let Some((id, action_id)) = outcome.action_invoked {
                ctx.emit(Action::Custom(format!(
                    "tree.action:{}:{action_id}",
                    id.get()
                )));
            }
            if outcome.toggled.is_some() {
                self.compute_row_heights(&ctx.font, rows_bounds.width);
                self.sync_tree_row_heights();
                ctx.emit(Action::Changed);
            }
            self.ensure_visible_selection(&ctx.font, rows_bounds);
            ctx.redraw();
            ctx.consume();
        } else if outcome.consumed {
            self.ensure_visible_selection(&ctx.font, rows_bounds);
            ctx.consume();
        }
    }
}
impl TreeWidget {
    /// Ends a press or drag on a row without dropping anything. `true` when there was one.
    pub fn cancel_drag(&mut self, ctx: &mut EventCtx) -> bool {
        let Some(drag) = self.drag.take() else {
            return false;
        };
        if drag.started {
            let _ = self.tree.cancel_drag();
        }
        ctx.release();
        ctx.redraw();
        ctx.consume();
        true
    }

    /// Looks again at the row under the dragged pointer and sets where a drop would go: into an open container
    /// at its start, else before the row, only where the model allows it.
    fn aim_drag(&mut self, rows_clip: Rect) {
        let Some(pos) = self.drag.as_ref().map(|d| d.pos) else {
            return;
        };
        let hit = self.row_at_point(rows_clip, pos).map(|(_, row)| row.id);
        let Some(drag) = &mut self.drag else {
            return;
        };
        let target = hit.and_then(|id| {
            let n = self.tree.node(id)?;
            if n.has_children() && n.expanded {
                Some(TreeDropTarget {
                    parent: id,
                    before: n.children.first().copied(),
                })
            } else {
                n.parent.map(|p| TreeDropTarget {
                    parent: p,
                    before: Some(id),
                })
            }
        });
        let valid = target.filter(|t| self.tree.can_drop(&drag.sources, t));
        drag.over = hit;
        drag.target = valid.clone();
        self.tree.update_drag_target(hit, valid);
    }

    /// A pointer move while a row is held: starts the drag past [`DRAG_START`], follows the copy key, aims.
    fn drag_move(&mut self, ctx: &mut EventCtx, mods: InputModifiers, pos: Vec2, rows_clip: Rect) {
        let copy = copy_key_held(mods);
        let Some(drag) = &mut self.drag else {
            return;
        };
        drag.pos = pos;
        drag.copy = copy;
        if !drag.started {
            if (pos - drag.start_pos).length() < DRAG_START {
                return;
            }
            drag.started = true;
            let _ = self.tree.begin_drag(drag.sources.clone(), copy);
            ctx.capture();
        }
        self.tree.set_drag_copy(copy);
        self.aim_drag(rows_clip);
        ctx.redraw();
    }

    /// The tag that follows the pointer in a drag: "N items" for several, else the node's text; the icon of
    /// what is carried (a stack of files for several) when it has one, and a plus while the drop copies
    /// (C# `PaintDragTag`).
    fn drag_tag(&self, drag: &DragState) -> DragTag {
        let node = self.tree.node(drag.source);
        let text = if drag.sources.len() > 1 {
            format!("{} items", drag.sources.len())
        } else {
            node.map(|n| n.text.clone()).unwrap_or_default()
        };
        let icon = node.filter(|n| !n.icon.is_empty()).and_then(|n| {
            let name = if drag.sources.len() > 1 {
                "files"
            } else {
                n.icon.as_str()
            };
            Self::resolve_codicon(name, n.has_children(), n.expanded)
        });
        DragTag {
            text,
            icon,
            copy: drag.copy,
        }
    }

    fn row_h(&self, index: usize) -> f32 {
        self.row_heights
            .borrow()
            .get(index)
            .copied()
            .unwrap_or(self.row_height)
            .max(1.0)
    }
    fn row_y(&self, index: usize) -> f32 {
        let heights = self.row_heights.borrow();
        if heights.len() == self.tree.visible_rows().len() {
            heights.iter().take(index).sum()
        } else {
            index as f32 * self.row_height
        }
    }
    fn total_height(&self) -> f32 {
        let heights = self.row_heights.borrow();
        if heights.len() == self.tree.visible_rows().len() && !heights.is_empty() {
            heights.iter().sum()
        } else {
            self.tree.total_content_height(self.row_height)
        }
    }
    fn row_at_y(&self, y: f32) -> Option<usize> {
        let heights = self.row_heights.borrow();
        if heights.len() != self.tree.visible_rows().len() {
            let idx = (y / self.row_height.max(1.0)).floor() as isize;
            return if idx >= 0 && (idx as usize) < self.tree.visible_rows().len() {
                Some(idx as usize)
            } else {
                None
            };
        }
        let mut acc = 0.0f32;
        for (i, h) in heights.iter().copied().enumerate() {
            let h = h.max(1.0);
            if y < acc + h {
                return Some(i);
            }
            acc += h;
        }
        None
    }
    fn action_rects(
        &self,
        bounds: Rect,
        row_rect: Rect,
        actions: &[TreeAction],
        badge: &str,
        font: &Font,
    ) -> Vec<Rect> {
        if actions.is_empty() {
            return Vec::new();
        }
        let side = (self.row_height - 4.0).clamp(14.0, 24.0);
        let gap = 2.0;
        let badge_w = if badge.is_empty() {
            0.0
        } else {
            font.measure(badge, self.font_size * 0.9).x + 6.0
        };
        let right = bounds.right() - self.padding_x - badge_w;
        let top = row_rect.y + ((self.row_height - side) * 0.5).max(1.0);
        actions
            .iter()
            .enumerate()
            .map(|(i, _)| {
                let offset = (actions.len() - i) as f32;
                let left = right - offset * (side + gap);
                Rect::new(left, top, side, side)
            })
            .collect()
    }
    fn wrap_lines(&self, font: &Font, text: &str, max_width: f32) -> Vec<String> {
        let max_width = max_width.max(24.0);
        let mut lines: Vec<String> = Vec::new();
        for para in text.split('\n') {
            let mut line = String::new();
            for word in para.split_whitespace() {
                let cand = if line.is_empty() {
                    word.to_string()
                } else {
                    format!("{} {}", line, word)
                };
                if font.measure(&cand, self.font_size).x <= max_width || line.is_empty() {
                    line = cand;
                } else {
                    lines.push(line);
                    line = word.to_string();
                }
            }
            if line.is_empty() {
                if para.is_empty() {
                    lines.push(String::new());
                }
            } else {
                lines.push(line);
            }
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
        lines
    }
    fn compute_row_heights(&self, font: &Font, width: f32) {
        self.content_width.set(width);
        let rows = self.tree.visible_rows();
        let mut heights = self.row_heights.borrow_mut();
        heights.clear();
        heights.reserve(rows.len());
        for row in rows {
            let node = self.tree.node(row.id);
            let wraps = node.is_some_and(|n| n.wraps);
            let h = if wraps {
                let max_w = (width - self.label_left(0., row) - 90.0).max(40.0);
                let lines = self.wrap_lines(font, &row.text, max_w);
                (lines.len().max(1) as f32 * (self.font_size + 6.0)).max(self.row_height)
            } else {
                self.row_height
            };
            heights.push(h);
        }
    }
    fn visible_range(&self, viewport: Rect) -> std::ops::Range<usize> {
        let heights = self.row_heights.borrow();
        let total = self.tree.visible_rows().len();
        if heights.len() == total {
            if total == 0 {
                return 0..0;
            }
            let mut y = 0.0f32;
            let mut start = total;
            let mut end = total;
            let bottom = self.scroll_y + viewport.height;
            for (i, h) in heights.iter().copied().enumerate() {
                let y2 = y + h.max(1.0);
                if start == total && y2 > self.scroll_y {
                    start = i;
                }
                if y < bottom {
                    end = i + 1;
                } else if start != total {
                    break;
                }
                y = y2;
            }
            if start == total {
                0..0
            } else {
                start..end.min(total)
            }
        } else {
            self.tree
                .visible_range_fixed(self.scroll_y, viewport.height, self.row_height)
        }
    }
}

impl Widget for TreeWidget {
    fn accepts_scroll_in(&self, bounds: Rect) -> bool {
        self.max_scroll(self.rows_area(bounds)) > 0.
    }

    fn can_autoscroll_at(&self, bounds: Rect, point: Vec2) -> (bool, bool) {
        let rows = self.rows_area(bounds);
        (false, rows.contains(point) && self.max_scroll(rows) > 0.0)
    }

    fn autoscroll_at(&mut self, bounds: Rect, _anchor: Vec2, delta_px: Vec2) -> bool {
        let before = self.scroll_y;
        let rows = self.rows_area(bounds);
        self.scroll_y = (before + delta_px.y).clamp(0.0, self.max_scroll(rows));
        self.scroll_ease
            .set_offset(self.scroll_y, self.max_scroll(rows));
        before != self.scroll_y
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        let mut width: f32 = 120.0;
        let rows = self.tree.visible_rows();
        let sample = rows.len().min(64);
        for row in &rows[..sample] {
            let text_w = font.measure(&row.text, self.font_size).x;
            width = width.max(self.label_left(0., row) + text_w + self.padding_x + 40.0);
        }
        if !self.tree.columns().is_empty() {
            width = width.max(240.0);
        }
        let height = (rows.len() as f32 * self.row_height).max(self.row_height * 3.0);
        Vec2::new(
            width.min(available.x.max(120.0)),
            height.min(available.y.max(80.0)),
        )
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.theme = Some(*theme);
        self.refresh_metrics();
    }

    fn focusable(&self) -> bool {
        self.takes_keys
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        // A resized viewport can expose every row without another wheel event.
        let rows = self.rows_area(ctx.bounds);
        if self.scroll_ease.is_active() {
            let max = (self.total_height() - rows.height).max(0.0);
            let active = self.scroll_ease.tick(dt, max);
            self.scroll_y = self.scroll_ease.painted_offset();
            if active {
                ctx.redraw();
            }
            if self.scroll_ease.is_active() {
                ctx.request_smooth();
            }
        }
        if self.scroll_view != rows.size() {
            self.scroll_view = rows.size();
            if self.scroll_y > 0. {
                if (self.content_width.get() - rows.width).abs() > 0.5 {
                    self.compute_row_heights(&ctx.font, rows.width);
                    self.sync_tree_row_heights();
                }
                let previous = self.scroll_y;
                self.clamp_scroll(rows);
                if self.scroll_y != previous {
                    ctx.redraw();
                }
            }
        }
        // A drag with the pointer near the top or bottom scrolls the rows by itself, faster the nearer the edge,
        // and looks at the row under the pointer again as they go by (C# `UpdateDrag`).
        let Some(pos) = self.drag.as_ref().filter(|d| d.started).map(|d| d.pos) else {
            return;
        };
        let edge = (self.row_height * EDGE_ROWS).min(rows.height * 0.25);
        if !(edge > 0.0) || !dt.is_finite() {
            return;
        }
        let by = if pos.y > rows.bottom() - edge {
            ((pos.y - (rows.bottom() - edge)) / edge).min(1.0)
        } else if pos.y < rows.y + edge {
            -((rows.y + edge - pos.y) / edge).min(1.0)
        } else {
            0.0
        };
        if by == 0.0 || self.max_scroll(rows) <= 0.0 {
            return;
        }
        let before = self.scroll_y;
        self.scroll_y += by * self.row_height * EDGE_SPEED * dt.max(0.0);
        self.clamp_scroll(rows);
        if (self.scroll_y - before).abs() > f32::EPSILON {
            let clip = self.rows_viewport(ctx.bounds, ctx.viewport);
            self.aim_drag(clip);
            ctx.redraw();
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let bounds = ctx.bounds;
        let viewport = if ctx.viewport.is_empty() {
            bounds
        } else {
            ctx.viewport
        };
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };

        let keyed = ctx.focused && self.takes_keys;
        // The radius asked for, else the skin's corner radius, else 4
        let radius = if self.radius > 0.0 {
            self.radius
        } else {
            ctx.theme.radius(4.0)
        };

        // Background: the skin's surface, or the colour asked for, see-through for none
        let background = self.color.unwrap_or(ctx.theme.surface);
        if background.a > 0.0 {
            ctx.canvas.rounded_rect(bounds, radius, background);
        }

        let header_h = self.header_height();
        let rows_bounds = self.rows_area(bounds);

        if self.row_heights.borrow().len() != self.tree.visible_rows().len()
            || (self.content_width.get() - rows_bounds.width).abs() > 0.5
        {
            self.compute_row_heights(ctx.font, rows_bounds.width);
        }
        let rows_clip = rows_bounds.intersection(clip).unwrap_or(Rect::ZERO);

        // Column headers: the title cut to its column, lit under the pointer, an arrow on the sorted one,
        // a rule between columns and one under the strip (C# `PaintHeader`)
        if !self.tree.columns().is_empty() {
            let header = Rect::new(bounds.x, bounds.y, bounds.width, header_h);
            ctx.canvas.fill_rect(header, ctx.theme.elevated);
            let sorted_column = self.tree.sort_column();
            let arrow = (self.row_height - 8.0).clamp(10.0, 16.0);
            for (column, (rect, col)) in self.column_layout(bounds).into_iter().enumerate() {
                if self.hovered_header == Some(column) {
                    ctx.canvas.rounded_rect(
                        rect.inset(horizon_core::Insets::symmetric(2.0, 1.0)),
                        3.0,
                        ctx.theme.hover,
                    );
                }
                let sorted = sorted_column == Some(column);
                let tx = if column == 0 {
                    let slot = self.icon_side();
                    rect.x + self.padding_x + (slot + ICON_GAP) * 2.0
                } else {
                    rect.x + LEFT_PAD
                };
                let room =
                    rect.right() - tx - LEFT_PAD - if sorted { arrow + ICON_GAP } else { 0.0 };
                let title = fit_text(ctx.font, &col.title, self.font_size, room);
                if !title.is_empty() {
                    let ty = Self::text_top(ctx.font, rect, self.font_size);
                    ctx.canvas.text(
                        ctx.font,
                        &title,
                        Vec2::new(tx, ty),
                        self.font_size,
                        if sorted {
                            ctx.theme.text
                        } else {
                            ctx.theme.muted
                        },
                    );
                    if sorted {
                        let name = if self.tree.sort_descending() {
                            "arrow-down"
                        } else {
                            "arrow-up"
                        };
                        if let Some(ch) = codicon_char(name) {
                            let size = ctx.font.measure(&title, self.font_size).x;
                            let left = (tx + size + ICON_GAP).min(rect.right() - LEFT_PAD - arrow);
                            let at =
                                Rect::new(left, rect.y + (header_h - arrow) * 0.5, arrow, arrow);
                            draw_codicon(ctx.canvas, ch, at, ctx.theme.muted, ctx.scale);
                        }
                    }
                }
                if column > 0 {
                    ctx.canvas.line(
                        Vec2::new(rect.x, rect.y + 4.0),
                        Vec2::new(rect.x, rect.bottom() - 4.0),
                        1.0,
                        ctx.theme.border,
                    );
                }
            }
            ctx.canvas.line(
                Vec2::new(bounds.x, header.bottom()),
                Vec2::new(bounds.right(), header.bottom()),
                1.0,
                ctx.theme.border,
            );
        }

        ctx.canvas.clipped(rows_clip, |canvas| {
            let range = self.visible_range(rows_clip);
            for index in range.clone() {
                let Some(row) = self.tree.visible_row(index) else {
                    continue;
                };
                let row_rect = self.row_rect(rows_bounds, index);
                if row_rect.bottom() < rows_clip.y || row_rect.y > rows_clip.bottom() {
                    continue;
                }
                let selected = self.tree.is_selected(row.id);
                let hovered = self.hovered == Some(row.id);
                // What's picked is the theme's selection while the tree has the keyboard, a quiet
                // hover tone while it hasn't
                let bg = if selected {
                    if keyed {
                        ctx.theme.selection
                    } else {
                        ctx.theme.hover
                    }
                } else if hovered {
                    ctx.theme.hover
                } else {
                    Color::TRANSPARENT
                };
                if bg.a > 0.0 {
                    canvas.fill_rect(row_rect, bg);
                }

                // guides
                if self.show_guides && row.depth > 0 {
                    let slot = self.icon_side();
                    for d in 0..row.depth {
                        let gx = bounds.x + self.padding_x + d as f32 * self.indent + slot * 0.5;
                        canvas.line(
                            Vec2::new(gx, row_rect.y),
                            Vec2::new(gx, row_rect.bottom()),
                            1.0,
                            ctx.theme.border,
                        );
                    }
                }

                let node = self.tree.node(row.id);
                let has_children = node.is_some_and(|n| n.has_children());
                let expanded = node.is_some_and(|n| n.expanded);
                let icon = node.map(|n| n.icon.as_str()).unwrap_or("");
                let detail = node.map(|n| n.detail.as_str()).unwrap_or("");
                let badge = node.map(|n| n.badge.as_str()).unwrap_or("");

                // disclosure chevron
                let chev = self.chevron_rect(bounds, row_rect.y, row.depth);
                if has_children {
                    let name = if expanded {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    };
                    if let Some(ch) = codicon_char(name) {
                        draw_codicon(
                            canvas,
                            ch,
                            chev.inset(horizon_core::Insets::all(2.0)),
                            ctx.theme.muted,
                            ctx.scale,
                        );
                    } else {
                        let glyph = if expanded { "v" } else { ">" };
                        canvas.text(
                            ctx.font,
                            glyph,
                            Vec2::new(
                                chev.x + 4.0,
                                Self::text_top(ctx.font, row_rect, self.font_size),
                            ),
                            self.font_size,
                            ctx.theme.muted,
                        );
                    }
                }

                // node codicon
                let slot = self.icon_side();
                let mut text_x =
                    bounds.x + self.padding_x + row.depth as f32 * self.indent + slot + ICON_GAP;
                if let Some(ch) = Self::resolve_codicon(icon, has_children, expanded) {
                    let icon_rect = Rect::new(
                        text_x,
                        row_rect.y + ((row_rect.height - slot) * 0.5).max(0.0),
                        slot,
                        slot,
                    );
                    draw_codicon(canvas, ch, icon_rect, ctx.theme.accent, ctx.scale);
                    text_x += slot + ICON_GAP;
                }

                let has_cols = !self.tree.columns().is_empty();
                let actions = node.map(|n| n.actions.as_slice()).unwrap_or(&[]);
                let show_actions = !actions.is_empty() && (hovered || (selected && keyed));
                let action_rects = if show_actions {
                    self.action_rects(bounds, row_rect, actions, badge, ctx.font)
                } else {
                    Vec::new()
                };

                // The detail or badge on the right of a plain row, and so the room the label has; with
                // columns each has its own cell instead
                let small = self.font_size * 0.9;
                let detail_shown = if !has_cols && badge.is_empty() && !show_actions {
                    fit_text(ctx.font, detail, small, bounds.width * 0.4)
                } else {
                    String::new()
                };
                let mut label_right = bounds.right() - self.padding_x;
                if !has_cols {
                    if !badge.is_empty() {
                        label_right -= ctx.font.measure(badge, small).x + DETAIL_GAP;
                    } else if !detail_shown.is_empty() {
                        label_right -= ctx.font.measure(&detail_shown, small).x + DETAIL_GAP;
                    }
                    if let Some(first) = action_rects.first() {
                        label_right = label_right.min(first.x - ICON_GAP);
                    }
                }

                // label / edit
                let is_editing = self
                    .edit
                    .as_ref()
                    .is_some_and(|e| e.node == row.id && !row.is_wrap_continuation);
                if is_editing {
                    let edit = self.edit.as_ref().unwrap();
                    let edit_rect = Rect::new(
                        text_x - 2.0,
                        row_rect.y + 2.0,
                        (bounds.right() - text_x - 80.0).max(60.0),
                        (self.row_height - 4.0).max(16.0),
                    );
                    canvas.fill_rect(edit_rect, ctx.theme.elevated);
                    canvas.stroke_rect(edit_rect, 3.0, 1.0, ctx.theme.accent);
                    canvas.text(
                        ctx.font,
                        &edit.buffer,
                        Vec2::new(
                            edit_rect.x + 4.0,
                            Self::text_top(ctx.font, edit_rect, self.font_size),
                        ),
                        self.font_size,
                        ctx.theme.text,
                    );
                    // caret
                    let before: String = edit.buffer.chars().take(edit.cursor).collect();
                    let caret_x = edit_rect.x + 4.0 + ctx.font.measure(&before, self.font_size).x;
                    canvas.line(
                        Vec2::new(caret_x, edit_rect.y + 3.0),
                        Vec2::new(caret_x, edit_rect.bottom() - 3.0),
                        1.0,
                        ctx.theme.text,
                    );
                } else {
                    // The label cut to its room with dots; a row that wraps keeps every line.
                    let label = if has_cols {
                        self.cell(ctx.font, row, 0, bounds, text_x)
                            .map(|(shown, _, _)| shown)
                            .unwrap_or_default()
                    } else if node.is_some_and(|n| n.wraps) {
                        row.text.clone()
                    } else {
                        fit_text(ctx.font, &row.text, self.font_size, label_right - text_x)
                    };
                    canvas.text(
                        ctx.font,
                        &label,
                        Vec2::new(text_x, Self::text_top(ctx.font, row_rect, self.font_size)),
                        self.font_size,
                        ctx.theme.text,
                    );
                }

                // detail, note and badge in their columns
                if has_cols {
                    for column in 1..self.tree.columns().len().min(4) {
                        if let Some((shown, x, _)) =
                            self.cell(ctx.font, row, column, bounds, text_x)
                        {
                            if !shown.is_empty() {
                                canvas.text(
                                    ctx.font,
                                    &shown,
                                    Vec2::new(
                                        x,
                                        Self::text_top(ctx.font, row_rect, self.cell_px(column)),
                                    ),
                                    self.cell_px(column),
                                    ctx.theme.muted,
                                );
                            }
                        }
                    }
                }

                // detail + badge on the right of a row without columns
                if !has_cols && !badge.is_empty() {
                    let w = ctx.font.measure(badge, self.font_size * 0.9).x;
                    canvas.text(
                        ctx.font,
                        badge,
                        Vec2::new(
                            bounds.right() - self.padding_x - w,
                            Self::text_top(ctx.font, row_rect, small),
                        ),
                        self.font_size * 0.9,
                        ctx.theme.muted,
                    );
                } else if !has_cols && !detail_shown.is_empty() {
                    let w = ctx.font.measure(&detail_shown, small).x;
                    let x = (bounds.right() - self.padding_x - w).max(text_x + 40.0);
                    canvas.text(
                        ctx.font,
                        &detail_shown,
                        Vec2::new(x, Self::text_top(ctx.font, row_rect, small)),
                        self.font_size * 0.9,
                        ctx.theme.muted,
                    );
                }

                if show_actions {
                    for (action_idx, (act, act_rect)) in
                        actions.iter().zip(action_rects.iter()).enumerate()
                    {
                        let act_hovered = self.hovered_action == Some((row.id, action_idx));
                        if act_hovered {
                            canvas.rounded_rect(*act_rect, 3.0, ctx.theme.hover);
                        }
                        let color = if act_hovered {
                            ctx.theme.accent
                        } else {
                            ctx.theme.muted
                        };
                        let name = if act.icon.is_empty() {
                            &act.id
                        } else {
                            &act.icon
                        };
                        if let Some(ch) = Self::resolve_codicon(name, false, false) {
                            draw_codicon(
                                canvas,
                                ch,
                                act_rect.inset(horizon_core::Insets::all(2.0)),
                                color,
                                ctx.scale,
                            );
                        } else {
                            let gw = ctx.font.measure(name, self.font_size * 0.85).x;
                            let gx = act_rect.x + ((act_rect.width - gw) * 0.5).max(1.0);
                            let gy = Self::text_top(ctx.font, *act_rect, self.font_size * 0.85);
                            canvas.text(
                                ctx.font,
                                name,
                                Vec2::new(gx, gy),
                                self.font_size * 0.85,
                                color,
                            );
                        }
                    }
                }

                // focused row outline
                if selected && keyed {
                    canvas.stroke_rect(
                        row_rect.inset(horizon_core::Insets::all(1.0)),
                        2.0,
                        1.0,
                        ctx.theme.accent,
                    );
                }
            }

            // drag/drop insertion line
            if let Some(drag) = &self.drag {
                if drag.started {
                    if let Some(target) = &drag.target {
                        if let Some(parent_idx) = self.tree.row_index_of(target.parent) {
                            let y = if let Some(before) = target.before {
                                if let Some(before_idx) = self.tree.row_index_of(before) {
                                    self.row_rect(rows_bounds, before_idx).y
                                } else {
                                    self.row_rect(rows_bounds, parent_idx).bottom()
                                }
                            } else {
                                self.row_rect(rows_bounds, parent_idx).bottom()
                            };
                            canvas.line(
                                Vec2::new(bounds.x + self.padding_x, y),
                                Vec2::new(bounds.right() - self.padding_x, y),
                                2.0,
                                ctx.theme.accent,
                            );
                            if drag.copy {
                                canvas.text(
                                    ctx.font,
                                    "+",
                                    Vec2::new(bounds.right() - self.padding_x - 10.0, y - 4.0),
                                    self.font_size,
                                    ctx.theme.accent,
                                );
                            }
                        }
                    }
                }
            }

            // the drag's tag by the pointer, up and to its right: a plus while the drop copies, the icon of
            // what is carried, its name; lit and in the accent when there is a place to drop
            if let Some(drag) = self.drag.as_ref().filter(|d| d.started) {
                let tag = self.drag_tag(drag);
                let size = ctx.font.measure(&tag.text, self.font_size);
                let icon = (self.row_height * 0.55).round();
                let slot = icon + ICON_GAP;
                let w = 8.0
                    + if tag.copy { slot } else { 0.0 }
                    + if tag.icon.is_some() { slot } else { 0.0 }
                    + size.x
                    + 10.0;
                let h = self.row_height;
                let x = (drag.pos.x + 14.0).min(clip.right() - w).max(clip.x);
                let y = (drag.pos.y - 10.0 - h).min(clip.bottom() - h).max(clip.y);
                let at = Rect::new(x, y, w, h);
                let dropping = drag.target.is_some();
                canvas.rounded_rect(at, radius, ctx.theme.elevated);
                canvas.stroke_rect(
                    at,
                    radius,
                    1.0,
                    if dropping {
                        ctx.theme.accent
                    } else {
                        ctx.theme.border
                    },
                );
                let mut left = x + 8.0;
                let top = y + (h - icon) * 0.5;
                if tag.copy {
                    if let Some(ch) = codicon_char("add") {
                        let at = Rect::new(left, top, icon, icon);
                        draw_codicon(canvas, ch, at, ctx.theme.accent, ctx.scale);
                    } else {
                        canvas.text(
                            ctx.font,
                            "+",
                            Vec2::new(left, y + (h - ctx.font.line_height(self.font_size)) * 0.5),
                            self.font_size,
                            ctx.theme.accent,
                        );
                    }
                    left += slot;
                }
                if let Some(ch) = tag.icon {
                    let at = Rect::new(left, top, icon, icon);
                    draw_codicon(canvas, ch, at, ctx.theme.muted, ctx.scale);
                    left += slot;
                }
                canvas.text(
                    ctx.font,
                    &tag.text,
                    Vec2::new(left, y + (h - ctx.font.line_height(self.font_size)) * 0.5),
                    self.font_size,
                    if dropping {
                        ctx.theme.text
                    } else {
                        ctx.theme.muted
                    },
                );
            }
        });

        // with the keyboard, a thin line in the accent along the top
        if self.focus_line && keyed {
            ctx.canvas.clipped(clip, |canvas| {
                canvas.fill_rect(
                    Rect::new(bounds.x, bounds.y, bounds.width, FOCUS_LINE_HEIGHT),
                    ctx.theme.accent,
                );
            });
        }

        // border
        ctx.canvas
            .stroke_rect(bounds, radius, 1.0, ctx.theme.border);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let bounds = ctx.bounds;
        let viewport = if ctx.viewport.is_empty() {
            bounds
        } else {
            ctx.viewport
        };
        let rows_bounds = self.rows_area(bounds);
        let rows_clip = rows_bounds.intersection(viewport).unwrap_or(rows_bounds);

        if self.row_heights.borrow().len() != self.tree.visible_rows().len()
            || (self.content_width.get() - rows_bounds.width).abs() > 0.5
        {
            self.compute_row_heights(&ctx.font, rows_bounds.width);
            self.sync_tree_row_heights();
        }

        match &event.event {
            InputEvent::Scroll(scroll) => {
                let delta = scroll.delta.y;
                let max = (self.total_height() - rows_bounds.height).max(0.0);
                if matches!(scroll.unit, ScrollUnit::Lines) {
                    if (self.scroll_ease.offset() - self.scroll_y).abs() > 1.0 {
                        self.scroll_ease.set_offset(self.scroll_y, max);
                    }
                    self.scroll_ease.wheel(-delta * self.row_height * 3.0, max);
                    ctx.request_smooth();
                } else {
                    self.scroll_y -= scroll.pixels(rows_bounds.size()).y;
                    self.clamp_scroll(rows_bounds);
                    self.scroll_ease.set_offset(self.scroll_y, max);
                }
                ctx.redraw();
                ctx.consume();
            }
            InputEvent::Pointer(pointer) => {
                if pointer.kind != PointerKind::Mouse
                    && pointer.kind != PointerKind::Touch
                    && pointer.kind != PointerKind::Pen
                {
                    return;
                }
                let pos = pointer.position;
                match pointer.phase {
                    Phase::Move => {
                        let header = self.header_at(bounds, pos);
                        if header != self.hovered_header {
                            self.hovered_header = header;
                            ctx.redraw();
                        }
                        if self.drag.is_some() {
                            self.drag_move(ctx, event.modifiers, pos, rows_clip);
                        }
                        if let Some((idx, row)) = self.row_at_point(rows_clip, pos) {
                            let old_hovered = self.hovered;
                            let old_action = self.hovered_action;
                            self.hovered = Some(row.id);
                            let row_rect = self.row_rect(rows_bounds, idx);
                            let next_action = self.tree.node(row.id).and_then(|n| {
                                if n.actions.is_empty() {
                                    return None;
                                }
                                let rects = self.action_rects(
                                    bounds, row_rect, &n.actions, &n.badge, &ctx.font,
                                );
                                rects
                                    .iter()
                                    .position(|r| r.contains(pos))
                                    .map(|i| (row.id, i))
                            });
                            self.hovered_action = next_action;
                            if old_hovered != self.hovered || old_action != self.hovered_action {
                                ctx.redraw();
                            }
                        } else {
                            let changed = self.hovered.take().is_some()
                                || self.hovered_action.take().is_some();
                            if changed {
                                ctx.redraw();
                            }
                        }
                    }
                    Phase::Down => {
                        if pointer.button != MouseButton::Left
                            && pointer.button != MouseButton::Right
                        {
                            return;
                        }
                        if self.takes_keys {
                            ctx.focus();
                        }
                        // A column title: the owner sorts, the tree only says which was pressed.
                        if pointer.button == MouseButton::Left {
                            if let Some(column) = self.header_at(bounds, pos) {
                                if self.press_header(ctx, column) {
                                    ctx.consume();
                                }
                                return;
                            }
                        }
                        let Some((idx, row)) = self.row_at_point(rows_clip, pos) else {
                            return;
                        };
                        let node_id = row.id;
                        let before = self.tree.selected();
                        let mods = Self::modifiers(event.modifiers);

                        // Row inline action buttons (before row toggle/select/drag).
                        if pointer.button == MouseButton::Left {
                            let row_rect = self.row_rect(rows_bounds, idx);
                            if let Some(node) = self.tree.node(node_id) {
                                if !node.actions.is_empty()
                                    && (self.hovered == Some(node_id)
                                        || self.tree.is_selected(node_id))
                                {
                                    let rects = self.action_rects(
                                        bounds,
                                        row_rect,
                                        &node.actions,
                                        &node.badge,
                                        &ctx.font,
                                    );
                                    if let Some(action_idx) =
                                        rects.iter().position(|r| r.contains(pos))
                                    {
                                        let action_id = node.actions[action_idx].id.clone();
                                        self.last_click = None;
                                        ctx.emit(Action::Custom(format!(
                                            "tree.action:{}:{action_id}",
                                            node_id.get()
                                        )));
                                        ctx.redraw();
                                        ctx.consume();
                                        return;
                                    }
                                }
                            }
                        }

                        // chevron toggle
                        let chev =
                            self.chevron_rect(bounds, self.row_rect(rows_bounds, idx).y, row.depth);
                        let on_chevron = self.tree.node(node_id).is_some_and(|n| n.has_children())
                            && chev.contains(pos);
                        let double = self.last_click.is_some_and(|lc| {
                            lc.node == node_id
                                && (0.0..0.4).contains(&(event.time - lc.time))
                                && (pos - lc.pos).length() < 4.0
                        });

                        if pointer.button == MouseButton::Right {
                            self.tree.select(Some(node_id));
                            self.emit_selection_actions(ctx, before);
                            ctx.emit(Action::Custom(format!("tree.context:{}", node_id.get())));
                            ctx.redraw();
                            ctx.consume();
                            return;
                        }

                        let click = self.tree.click_row(node_id, mods, on_chevron, double);
                        if click.selection_changed
                            || click.toggled.is_some()
                            || click.activated.is_some()
                        {
                            self.emit_selection_actions(ctx, before);
                            if let Some(id) = click.toggled {
                                ctx.emit(Action::Changed);
                                let _ = id;
                            }
                            if let Some(id) = click.activated {
                                ctx.emit(Action::Submitted(
                                    self.tree
                                        .node(id)
                                        .map(|n| n.text.clone())
                                        .unwrap_or_default(),
                                ));
                            }
                            self.ensure_visible_selection(&ctx.font, rows_bounds);
                        }

                        let sources = if self.tree.is_selected(node_id) {
                            let selected = self.tree.selected_items();
                            if selected.is_empty() {
                                vec![node_id]
                            } else {
                                selected
                            }
                        } else {
                            vec![node_id]
                        };
                        self.last_click = Some(LastClick {
                            node: node_id,
                            time: event.time,
                            pos,
                        });
                        self.drag = Some(DragState {
                            source: node_id,
                            sources,
                            started: false,
                            start_pos: pos,
                            pos,
                            over: Some(node_id),
                            target: None,
                            copy: copy_key_held(event.modifiers),
                        });
                        ctx.capture();
                        ctx.redraw();
                        ctx.consume();
                    }
                    Phase::Up => {
                        if let Some(drag) = self.drag.take() {
                            if drag.started {
                                // Whether the key is held as it lands, not as it was when the drag began
                                let copy = copy_key_held(event.modifiers);
                                if let Some(target) = drag.target.clone() {
                                    if self.tree.can_drop(&drag.sources, &target) {
                                        let ok = if copy {
                                            self.tree.copy_nodes(&drag.sources, target.clone())
                                        } else {
                                            self.tree.move_nodes(&drag.sources, target.clone())
                                        };
                                        if ok {
                                            let verb = if copy { "copy" } else { "move" };
                                            ctx.emit(Action::Changed);
                                            ctx.emit(Action::Custom(format!(
                                                "tree.{verb}:{}->{}",
                                                drag.source.get(),
                                                target.parent.get()
                                            )));
                                        }
                                    }
                                }
                                let _ = self.tree.cancel_drag();
                                ctx.release();
                                ctx.redraw();
                                ctx.consume();
                                return;
                            }
                            ctx.release();
                        }
                        ctx.consume();
                    }
                    Phase::Cancel => {
                        if self.drag.take().is_some() {
                            let _ = self.tree.cancel_drag();
                            ctx.release();
                            ctx.redraw();
                        }
                    }
                }
            }
            InputEvent::Key { key, down, repeat } => {
                self.handle_key(ctx, *key, *down, *repeat, event.modifiers);
            }
            InputEvent::Text(text) => {
                self.handle_text_input(ctx, text);
            }
            InputEvent::Paste(text) => self.handle_paste(ctx, text),
            _ => {}
        }
    }
}

fn byte_index_at_char(s: &str, char_index: usize) -> usize {
    s.char_indices()
        .nth(char_index)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::TreeView;

    fn make_widget() -> (TreeWidget, TreeNodeId, TreeNodeId, TreeNodeId) {
        let mut tree = TreeView::new();
        let root = tree.create_node("root");
        let child = tree.create_node("child");
        let leaf = tree.create_node("leaf");
        tree.add_root(root);
        tree.add_child(root, child);
        tree.add_child(root, leaf);
        tree.set_expanded(root, true);
        tree.refresh_visible();
        (TreeWidget::new(tree), root, child, leaf)
    }

    #[test]
    fn widget_wraps_tree_controller() {
        let (mut w, root, child, _leaf) = make_widget();
        assert_eq!(w.tree().roots(), &[root]);
        assert_eq!(w.tree().visible_rows().len(), 3);
        w.tree_mut().select(Some(child));
        assert_eq!(w.tree().selected(), Some(child));
    }

    #[test]
    fn virtualized_range_and_scroll_clamp() {
        let mut tree = TreeView::new();
        for i in 0..100 {
            let id = tree.create_node(format!("row {i}"));
            tree.add_root(id);
        }
        tree.refresh_visible();
        let mut w = TreeWidget::new(tree);
        w.set_row_height(20.0);
        let viewport = Rect::new(0.0, 0.0, 200.0, 60.0);
        w.scroll_y = 1000.0;
        w.clamp_scroll(viewport);
        assert!(w.scroll_y <= w.max_scroll(viewport));
        let range = w
            .tree()
            .visible_range_fixed(w.scroll_y, viewport.height, 20.0);
        assert!(range.end <= 100);
        assert!(range.start < range.end);
    }

    #[test]
    fn edit_buffer_helpers() {
        let (mut w, _root, child, _leaf) = make_widget();
        w.tree_mut().select(Some(child));
        // simulate edit state directly
        w.edit = Some(EditState {
            node: child,
            buffer: "abc".into(),
            cursor: 1,
        });
        assert_eq!(byte_index_at_char(&w.edit.as_ref().unwrap().buffer, 1), 1);
        // commit updates node text through controller/model path
        let edit = w.edit.take().unwrap();
        let _ = w.tree_mut().begin_edit(edit.node, "abc", 0, 1);
        w.tree_mut().set_edit_text(edit.buffer.clone());
        let committed = w.tree_mut().commit_edit().unwrap();
        if let Some(node) = w.tree_mut().node_mut(committed.0) {
            node.text = committed.1;
        }
        assert_eq!(w.tree().node(child).unwrap().text, "abc");
    }
}
