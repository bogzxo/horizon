//! Measure, arrange and place for the UI tree: the layout half of Horizon.UI.
//!
//! Sizes are worked out from the leaves up ([`measure`]) and places are handed out from the root down
//! ([`arrange`], [`place`]). A node's measured size is its *outer* size: it includes the node's padding and its
//! [`Style::margin`]. Everything here is plain data in and rectangles out, so the tree that owns the nodes
//! stays free to decide what to measure again (see [`Invalidation`]).

mod invalidation;
mod tracks;

pub use invalidation::{Dirty, Invalidation, is_relayout_boundary};
pub use tracks::{MAX_EXPLICIT_TRACKS, Track, Tracks};

use glam::Vec2;
use std::cell::Cell;
use horizon_core::{Insets, Origin, Rect};

/// Which axes a component stretches to fill the space its parent gives it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fill {
    #[default]
    None,
    Horizontal,
    Vertical,
    Both,
}

impl Fill {
    pub fn horizontal(self) -> bool {
        matches!(self, Self::Horizontal | Self::Both)
    }

    pub fn vertical(self) -> bool {
        matches!(self, Self::Vertical | Self::Both)
    }
}

/// The direction children flow in a stack layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    #[default]
    Vertical,
    Horizontal,
}

/// How children are arranged inside a container.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Layout {
    Overlay,
    Stack {
        direction: Direction,
        spacing: f32,
        stretch: bool,
    },
    Grid {
        columns: usize,
        spacing: f32,
    },
    Wrap {
        spacing: Vec2,
    },
    /// A grid with explicit column and row sizes: fixed, automatic (as big as the biggest cell) or filling
    /// what is left. Children fill the cells row by row, as in [`Layout::Grid`].
    Tracks {
        columns: Tracks,
        rows: Tracks,
        spacing: Vec2,
    },
}

impl Default for Layout {
    fn default() -> Self {
        Self::Overlay
    }
}

/// Visual/layout style for a UI node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// Fixed border box per axis, including padding. Nonpositive axes size to content plus padding.
    pub size: Vec2,
    pub min: Vec2,
    /// Maximum size per axis. `0.0` means unconstrained on that axis.
    pub max: Vec2,
    /// Position offset in top-left-down coordinates (positive Y moves down).
    pub position: Vec2,
    pub padding: Insets,
    pub anchor: Origin,
    pub pivot: Option<Origin>,
    pub fill: Fill,
    pub layout: Layout,
    /// Room kept free outside the node. It is part of the size the node asks its parent for, and the node's
    /// rectangle is what is left of its slot once it is taken off. Negative sides count as zero.
    pub margin: Insets,
    /// The share of the room left over along a stack's line the node takes. `0.0` takes none.
    pub grow: f32,
    /// The share of the overflow along a stack's line the node gives back, down to its `min`. `0.0` is rigid.
    pub shrink: f32,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            size: Vec2::ZERO,
            min: Vec2::ZERO,
            max: Vec2::ZERO,
            position: Vec2::ZERO,
            padding: Insets::ZERO,
            anchor: Origin::Center,
            pivot: None,
            fill: Fill::None,
            layout: Layout::Overlay,
            margin: Insets::ZERO,
            grow: 0.0,
            shrink: 0.0,
        }
    }
}

/// A child item participating in layout.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Item {
    pub style: Style,
    /// Desired/measured size from a previous measure pass.
    pub desired: Vec2,
    pub visible: bool,
}

/// How a designed layout fits into a viewport.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit {
    /// Keep aspect, scale to fit, center in viewport.
    #[default]
    Contain,
    /// Use the full viewport bounds.
    Stretch,
}

/// Computes the layout bounds for a design size inside a viewport.
pub fn viewport_bounds(design: Vec2, viewport: Vec2, fit: Fit) -> Rect {
    let viewport = viewport.max(Vec2::ZERO);
    match fit {
        Fit::Stretch => Rect::from_min_size(Vec2::ZERO, viewport),
        Fit::Contain => {
            let design = design.max(Vec2::new(1.0, 1.0));
            let scale = (viewport.x / design.x).min(viewport.y / design.y).max(0.0);
            let size = design * scale;
            let origin = (viewport - size) * 0.5;
            Rect::from_min_size(origin, size)
        }
    }
}

/// Measures a node's desired outer size, including padding and margin.
pub fn measure(style: &Style, intrinsic: Vec2, children: &[Item], available: Vec2) -> Vec2 {
    let pad = style.padding.size();
    let mut content_available = (available - pad).max(Vec2::ZERO);
    if matches!(style.layout, Layout::Wrap { .. }) {
        // The parent's offer can be wider than this node's actual wrap line.
        // Keep any narrower offer (for example, space already taken by chrome).
        let mut width = if available.x > 0.0 {
            available.x
        } else {
            f32::INFINITY
        };
        if style.size.x > 0.0 {
            width = width.min(style.size.x);
        }
        width = apply_constraints(Vec2::new(width, 0.0), style.min, style.max).x;
        content_available.x = (width - pad.x).max(0.0);
    }
    let layout_content = measure_layout(&style.layout, children, content_available);
    // UIComponent.MeasureTreeUntimed chooses explicit axes after the container
    // has measured its padded content. Only margins sit outside that box.
    let auto = sanitize_size(intrinsic).max(sanitize_size(layout_content)) + sanitize_size(pad);

    let mut size = Vec2::new(
        if style.size.x > 0.0 {
            style.size.x
        } else {
            auto.x
        },
        if style.size.y > 0.0 {
            style.size.y
        } else {
            auto.y
        },
    );
    size = apply_constraints(size, style.min, style.max);
    sanitize_size(size) + margin_of(style).size()
}

/// Arranges children inside `bounds` according to `style.layout`.
///
/// The returned rects are aligned with `children`. Hidden entries are `Rect::ZERO`.
pub fn arrange(style: &Style, bounds: Rect, children: &[Item]) -> Vec<Rect> {
    let mut out = Vec::with_capacity(children.len());
    arrange_into(style, bounds, children, &mut out);
    out
}

/// [`arrange`] into a list the caller keeps, which is emptied first.
pub fn arrange_into(style: &Style, bounds: Rect, children: &[Item], out: &mut Vec<Rect>) {
    out.clear();
    let content = inset_rect(bounds, style.padding);
    arrange_layout(&style.layout, content, children, out);
}

/// Places a root/child rectangle of `desired` size inside `area` using anchor, pivot, fill and position.
pub fn place(style: &Style, desired: Vec2, area: Rect) -> Rect {
    let margin = margin_of(style);
    let area = inset_rect(area, margin);
    let desired = (sanitize_size(desired) - margin.size()).max(Vec2::ZERO);
    let mut size = apply_constraints(desired, style.min, style.max);
    let mut anchor = style.anchor.factor();
    let mut pivot = style.pivot.unwrap_or(style.anchor).factor();

    if style.fill.horizontal() {
        size.x = area.width.max(0.0);
        anchor.x = 0.0;
        pivot.x = 0.0;
    }
    if style.fill.vertical() {
        size.y = area.height.max(0.0);
        anchor.y = 0.0;
        pivot.y = 0.0;
    }

    let anchor_point = area.min() + area.size() * anchor;
    let pivot_point = size * pivot;
    let origin = anchor_point + style.position - pivot_point;
    Rect::from_min_size(origin, sanitize_size(size))
}

fn measure_layout(layout: &Layout, children: &[Item], available: Vec2) -> Vec2 {
    match *layout {
        Layout::Overlay => measure_overlay(children),
        Layout::Stack {
            direction,
            spacing,
            stretch: _,
        } => measure_stack(direction, spacing, children),
        Layout::Grid { columns, spacing } => measure_grid(columns, spacing, children),
        Layout::Wrap { spacing } => measure_wrap(spacing, children, available),
        Layout::Tracks {
            columns,
            rows,
            spacing,
        } => tracks::measure(&columns, &rows, spacing, children),
    }
}

fn arrange_layout(layout: &Layout, content: Rect, children: &[Item], out: &mut Vec<Rect>) {
    match *layout {
        Layout::Overlay => arrange_overlay(content, children, out),
        Layout::Stack {
            direction,
            spacing,
            stretch,
        } => arrange_stack(direction, spacing, stretch, content, children, out),
        Layout::Grid { columns, spacing } => arrange_grid(columns, spacing, content, children, out),
        Layout::Wrap { spacing } => out.extend(arrange_wrap(spacing, content, children)),
        Layout::Tracks {
            columns,
            rows,
            spacing,
        } => out.extend(tracks::arrange(&columns, &rows, spacing, content, children)),
    }
}

/// Intrinsic content for a C# Group, before padding, explicit axes and margins.
/// Unlike a Panel, a Group extends symmetrically around its centre to enclose
/// offset children anchored and pivoted there. Placement itself stays unchanged.
pub fn group_content_size(children: &[Item]) -> Vec2 {
    let mut size = Vec2::ZERO;
    for child in children.iter().filter(|child| child.visible) {
        let style = &child.style;
        let mut extent = sanitize_size(child.desired);
        if style.anchor == Origin::Center && matches!(style.pivot, None | Some(Origin::Center)) {
            extent += sanitize_size(style.position.abs()) * 2.0;
        }
        size = size.max(extent);
    }
    size
}

fn measure_overlay(children: &[Item]) -> Vec2 {
    let mut size = Vec2::ZERO;
    for child in children {
        if !child.visible {
            continue;
        }
        size = size.max(sanitize_size(child.desired));
    }
    size
}

fn arrange_overlay(content: Rect, children: &[Item], out: &mut Vec<Rect>) {
    out.extend(children.iter().map(|child| {
        if child.visible {
            place(&child.style, child.desired, content)
        } else {
            Rect::ZERO
        }
    }));
}

fn measure_stack(direction: Direction, spacing: f32, children: &[Item]) -> Vec2 {
    let spacing = spacing.max(0.0);
    let mut along = 0.0f32;
    let mut across = 0.0f32;
    let mut count = 0usize;

    for child in children {
        if !child.visible {
            continue;
        }
        let desired = sanitize_size(child.desired);
        match direction {
            Direction::Vertical => {
                along += desired.y;
                across = across.max(desired.x);
            }
            Direction::Horizontal => {
                along += desired.x;
                across = across.max(desired.y);
            }
        }
        count += 1;
    }

    if count > 1 {
        along += spacing * (count as f32 - 1.0);
    }

    match direction {
        Direction::Vertical => Vec2::new(across, along),
        Direction::Horizontal => Vec2::new(along, across),
    }
}

/// A visible child's border box and margin, before the line's spare room or overflow is shared out.
struct Slot {
    index: usize,
    border: Vec2,
    margin: Insets,
}

/// The lists a line of children is arranged with, kept from one line to the next.
#[derive(Default)]
struct StackLists {
    slots: Vec<Slot>,
    sizes: Vec<f32>,
    weights: Vec<f32>,
    bounds: Vec<f32>,
    open: Vec<usize>,
}

thread_local! {
    static STACK_LISTS: Cell<StackLists> = Cell::default();
}

fn arrange_stack(
    direction: Direction,
    spacing: f32,
    stretch: bool,
    content: Rect,
    children: &[Item],
    out: &mut Vec<Rect>,
) {
    let mut lists = STACK_LISTS.take();
    let StackLists {
        slots,
        sizes,
        weights,
        bounds,
        open,
    } = &mut lists;
    let (main, cross) = axes(direction);
    let spacing = spacing.max(0.0);
    let origin = content.min();
    let room = content.size().max(Vec2::ZERO);

    slots.clear();
    for (index, child) in children.iter().enumerate() {
        if child.visible {
            slots.push(Slot {
                index,
                border: border_size(child),
                margin: margin_of(&child.style),
            });
        }
    }

    let gaps = spacing * slots.len().saturating_sub(1) as f32;
    let used: f32 = slots
        .iter()
        .map(|slot| slot.border[main] + margin_extent(slot.margin, main))
        .sum::<f32>()
        + gaps;
    let spare = room[main] - used;
    if spare > f32::EPSILON && slots.iter().any(|s| children[s.index].style.grow > 0.0) {
        refill(sizes, slots.iter().map(|s| s.border[main]));
        refill(
            weights,
            slots
                .iter()
                .map(|s| sanitize_weight(children[s.index].style.grow)),
        );
        refill(
            bounds,
            slots
                .iter()
                .map(|s| upper_limit(&children[s.index].style, main)),
        );
        distribute(sizes, weights, bounds, spare, open);
        for (slot, size) in slots.iter_mut().zip(sizes) {
            slot.border[main] = *size;
        }
    } else if spare < -f32::EPSILON && slots.iter().any(|s| children[s.index].style.shrink > 0.0) {
        // A child gives back in proportion to how big it is, the way a bigger child has more to give.
        refill(sizes, slots.iter().map(|s| s.border[main]));
        refill(
            weights,
            slots
                .iter()
                .map(|s| sanitize_weight(children[s.index].style.shrink) * s.border[main]),
        );
        refill(
            bounds,
            slots
                .iter()
                .map(|s| lower_limit(&children[s.index].style, main)),
        );
        shrink_sizes(sizes, weights, bounds, -spare, open);
        for (slot, size) in slots.iter_mut().zip(sizes) {
            slot.border[main] = *size;
        }
    }

    out.resize(children.len(), Rect::ZERO);
    let mut cursor = origin[main];
    for slot in &*slots {
        let child = &children[slot.index];
        let across_margin = margin_extent(slot.margin, cross);
        let across_room = (room[cross] - across_margin).max(0.0);

        let mut border = slot.border;
        let mut anchor = child.style.anchor.factor()[cross];
        let fills = match direction {
            Direction::Vertical => child.style.fill.horizontal(),
            Direction::Horizontal => child.style.fill.vertical(),
        };
        if stretch || fills {
            border[cross] = across_room;
            anchor = 0.0;
        }
        border = apply_constraints(border, child.style.min, child.style.max);
        border[cross] = border[cross].min(across_room).max(0.0);

        let along = cursor + margin_lead(slot.margin, main);
        let across = origin[cross]
            + margin_lead(slot.margin, cross)
            + anchor * (across_room - border[cross]).max(0.0);
        out[slot.index] = match direction {
            Direction::Vertical => Rect::new(across, along, border.x, border.y),
            Direction::Horizontal => Rect::new(along, across, border.x, border.y),
        };
        cursor += margin_extent(slot.margin, main) + border[main] + spacing;
    }
    STACK_LISTS.set(lists);
}

fn refill<T>(list: &mut Vec<T>, items: impl Iterator<Item = T>) {
    list.clear();
    list.extend(items);
}

/// The index of the line's axis and of the one across it, in a `Vec2`.
fn axes(direction: Direction) -> (usize, usize) {
    match direction {
        Direction::Vertical => (1, 0),
        Direction::Horizontal => (0, 1),
    }
}

/// A node's margin with every side made usable.
fn margin_of(style: &Style) -> Insets {
    let side = |value: f32| {
        if value.is_finite() {
            value.max(0.0)
        } else {
            0.0
        }
    };
    Insets::new(
        side(style.margin.left),
        side(style.margin.top),
        side(style.margin.right),
        side(style.margin.bottom),
    )
}

/// The margin before (left or top) the box along an axis.
fn margin_lead(margin: Insets, axis: usize) -> f32 {
    if axis == 0 { margin.left } else { margin.top }
}

/// The margin on both sides of the box along an axis.
fn margin_extent(margin: Insets, axis: usize) -> f32 {
    if axis == 0 {
        margin.horizontal()
    } else {
        margin.vertical()
    }
}

/// The size of the box a child is drawn in: what it asked for less its margin, kept to its min and max.
fn border_size(child: &Item) -> Vec2 {
    let margin = margin_of(&child.style).size();
    let inner = (sanitize_size(child.desired) - margin).max(Vec2::ZERO);
    apply_constraints(inner, child.style.min, child.style.max)
}

/// The room a child takes in its parent: its box and its margin.
fn slot_size(child: &Item) -> Vec2 {
    border_size(child) + margin_of(&child.style).size()
}

fn sanitize_weight(weight: f32) -> f32 {
    if weight.is_finite() {
        weight.max(0.0)
    } else {
        0.0
    }
}

/// The most a child's box may be along an axis, infinite when its style doesn't say.
fn upper_limit(style: &Style, axis: usize) -> f32 {
    let max = style.max[axis];
    if max > 0.0 { max } else { f32::INFINITY }
}

/// The least a child's box may be along an axis.
fn lower_limit(style: &Style, axis: usize) -> f32 {
    sanitize_size(style.min)[axis]
}

/// Shares `amount` out over `sizes` by `weights`, none growing past its `limits`. What a limit
/// keeps a child from taking goes to the others.
fn distribute(
    sizes: &mut [f32],
    weights: &[f32],
    limits: &[f32],
    amount: f32,
    open: &mut Vec<usize>,
) {
    let mut left = amount;
    refill(open, (0..sizes.len()).filter(|&i| weights[i] > 0.0));
    while left > f32::EPSILON && !open.is_empty() {
        let total: f32 = open.iter().map(|&i| weights[i]).sum();
        if total <= 0.0 {
            break;
        }
        let mut spent = 0.0f32;
        open.retain(|&i| {
            let share = left * weights[i] / total;
            let take = share.min((limits[i] - sizes[i]).max(0.0));
            sizes[i] += take;
            spent += take;
            sizes[i] + f32::EPSILON < limits[i]
        });
        if spent <= f32::EPSILON {
            break;
        }
        left -= spent;
    }
}

/// Takes `amount` off `sizes` by `weights`, none shrinking below its `floors`. What a floor keeps a child
/// from giving back is taken from the others.
fn shrink_sizes(
    sizes: &mut [f32],
    weights: &[f32],
    floors: &[f32],
    amount: f32,
    open: &mut Vec<usize>,
) {
    let mut left = amount;
    refill(open, (0..sizes.len()).filter(|&i| weights[i] > 0.0));
    while left > f32::EPSILON && !open.is_empty() {
        let total: f32 = open.iter().map(|&i| weights[i]).sum();
        if total <= 0.0 {
            break;
        }
        let mut taken = 0.0f32;
        open.retain(|&i| {
            let share = left * weights[i] / total;
            let give = share.min((sizes[i] - floors[i]).max(0.0));
            sizes[i] -= give;
            taken += give;
            sizes[i] > floors[i] + f32::EPSILON
        });
        if taken <= f32::EPSILON {
            break;
        }
        left -= taken;
    }
}

fn measure_grid(columns: usize, spacing: f32, children: &[Item]) -> Vec2 {
    let columns = columns.max(1);
    let spacing = spacing.max(0.0);
    let mut cell = Vec2::ZERO;
    let mut count = 0usize;
    for child in children {
        if !child.visible {
            continue;
        }
        cell = cell.max(sanitize_size(child.desired));
        count += 1;
    }
    if count == 0 {
        return Vec2::ZERO;
    }
    let across = columns.min(count);
    let down = (count + columns - 1) / columns;
    Vec2::new(
        across as f32 * cell.x + (across.saturating_sub(1)) as f32 * spacing,
        down as f32 * cell.y + (down.saturating_sub(1)) as f32 * spacing,
    )
}

fn arrange_grid(
    columns: usize,
    spacing: f32,
    content: Rect,
    children: &[Item],
    out: &mut Vec<Rect>,
) {
    let columns = columns.max(1);
    let spacing = spacing.max(0.0);
    let mut cell = Vec2::ZERO;
    for child in children {
        if child.visible {
            cell = cell.max(sanitize_size(child.desired));
        }
    }

    let mut index = 0usize;
    for child in children {
        if !child.visible {
            out.push(Rect::ZERO);
            continue;
        }
        let column = index % columns;
        let row = index / columns;
        index += 1;

        let slot = Rect::new(
            content.x + column as f32 * (cell.x + spacing),
            content.y + row as f32 * (cell.y + spacing),
            cell.x.max(0.0),
            cell.y.max(0.0),
        );
        out.push(place_in_cell(child, slot));
    }
}

/// A child's rectangle in the cell it was given: its box, slid between the cell's edges by its anchor, or
/// stretched to them along an axis it fills. The cell is the child's slot, so its margin comes off first.
fn place_in_cell(child: &Item, slot: Rect) -> Rect {
    let area = inset_rect(slot, margin_of(&child.style));
    let mut desired = border_size(child);
    let mut ax = child.style.anchor.factor().x;
    let mut ay = child.style.anchor.factor().y;
    if child.style.fill.horizontal() {
        desired.x = apply_constraints(
            Vec2::new(area.width, desired.y),
            child.style.min,
            child.style.max,
        )
        .x
        .min(area.width)
        .max(0.0);
        ax = 0.0;
    }
    if child.style.fill.vertical() {
        desired.y = apply_constraints(
            Vec2::new(desired.x, area.height),
            child.style.min,
            child.style.max,
        )
        .y
        .min(area.height)
        .max(0.0);
        ay = 0.0;
    }
    let x = area.x + ax * (area.width - desired.x).max(0.0);
    let y = area.y + ay * (area.height - desired.y).max(0.0);
    Rect::new(x, y, desired.x.max(0.0), desired.y.max(0.0))
}

fn measure_wrap(spacing: Vec2, children: &[Item], available: Vec2) -> Vec2 {
    let spacing = spacing.max(Vec2::ZERO);
    let max_width = available.x;

    let mut line_width = 0.0f32;
    let mut line_height = 0.0f32;
    let mut total_width: f32 = 0.0;
    let mut total_height = 0.0f32;
    let mut any = false;

    for child in children {
        if !child.visible {
            continue;
        }
        let desired = slot_size(child);
        let next_width = if any && line_width > 0.0 {
            line_width + spacing.x + desired.x
        } else {
            desired.x
        };

        if any && line_width > 0.0 && next_width > max_width {
            total_width = total_width.max(line_width);
            total_height += line_height + spacing.y;
            line_width = desired.x;
            line_height = desired.y;
            any = true;
        } else {
            line_width = next_width;
            line_height = line_height.max(desired.y);
            any = true;
        }
    }

    if line_width > 0.0 || line_height > 0.0 || any {
        total_width = total_width.max(line_width);
        total_height += line_height;
    }

    Vec2::new(total_width, total_height)
}

fn arrange_wrap(spacing: Vec2, content: Rect, children: &[Item]) -> Vec<Rect> {
    let spacing = spacing.max(Vec2::ZERO);
    let max_width = content.width.max(0.0);

    struct Line {
        start: usize,
        end: usize,
        height: f32,
    }

    let mut lines: Vec<Line> = Vec::new();
    let mut line_start = 0usize;
    let mut line_width = 0.0f32;
    let mut line_height = 0.0f32;
    let mut has_line_items = false;

    for (i, child) in children.iter().enumerate() {
        if !child.visible {
            continue;
        }
        let desired = slot_size(child);
        let next_width = if has_line_items {
            line_width + spacing.x + desired.x
        } else {
            desired.x
        };
        if has_line_items && next_width > max_width && line_width > 0.0 {
            lines.push(Line {
                start: line_start,
                end: i,
                height: line_height,
            });
            line_start = i;
            line_width = desired.x;
            line_height = desired.y;
            has_line_items = true;
        } else {
            if !has_line_items {
                line_start = i;
            }
            line_width = next_width;
            line_height = line_height.max(desired.y);
            has_line_items = true;
        }
    }
    if has_line_items {
        lines.push(Line {
            start: line_start,
            end: children.len(),
            height: line_height,
        });
    }

    let mut out = vec![Rect::ZERO; children.len()];
    let mut y = content.y;
    for line in lines {
        let mut x = content.x;
        let mut first = true;
        for (i, child) in children.iter().enumerate().take(line.end).skip(line.start) {
            if !child.visible {
                continue;
            }
            if !first {
                x += spacing.x;
            }
            let margin = margin_of(&child.style);
            let mut border = border_size(child);
            if child.style.fill.vertical() {
                border.y = (line.height - margin.vertical()).max(0.0);
            }
            let ay = child.style.anchor.factor().y;
            let child_y =
                y + margin.top + ay * (line.height - margin.vertical() - border.y).max(0.0);
            out[i] = Rect::new(
                x + margin.left,
                child_y,
                border.x.max(0.0),
                border.y.max(0.0),
            );
            x += border.x + margin.horizontal();
            first = false;
        }
        y += line.height + spacing.y;
    }

    out
}

fn apply_constraints(size: Vec2, min: Vec2, max: Vec2) -> Vec2 {
    let mut min = sanitize_size(min);
    let max_v = Vec2::new(
        if max.x > 0.0 { max.x } else { f32::INFINITY },
        if max.y > 0.0 { max.y } else { f32::INFINITY },
    );
    if max_v.x.is_finite() && min.x > max_v.x {
        min.x = max_v.x;
    }
    if max_v.y.is_finite() && min.y > max_v.y {
        min.y = max_v.y;
    }
    let mut out = size.max(min);
    if max_v.x.is_finite() {
        out.x = out.x.min(max_v.x);
    }
    if max_v.y.is_finite() {
        out.y = out.y.min(max_v.y);
    }
    out
}

fn sanitize_size(size: Vec2) -> Vec2 {
    Vec2::new(
        if size.x.is_finite() {
            size.x.max(0.0)
        } else {
            0.0
        },
        if size.y.is_finite() {
            size.y.max(0.0)
        } else {
            0.0
        },
    )
}

/// The rectangle left once `insets` are taken off `rect`. Insets that together are more than the room (padding
/// round a node squeezed below it) give way in proportion, so the content ends up as a rectangle of no size inside
/// the node rather than outside it. Negative insets grow the rectangle.
fn inset_rect(rect: Rect, insets: Insets) -> Rect {
    let (left, right) = effective_pair(insets.left, insets.right, rect.width);
    let (top, bottom) = effective_pair(insets.top, insets.bottom, rect.height);
    let min = rect.min() + Vec2::new(left, top);
    let max = rect.max() - Vec2::new(right, bottom);
    Rect::from_min_size(min, (max - min).max(Vec2::ZERO))
}

/// Two opposite insets made to fit in `room`: both kept if they do, both scaled to share it if they don't.
fn effective_pair(before: f32, after: f32, room: f32) -> (f32, f32) {
    let usable = |value: f32| if value.is_finite() { value } else { 0.0 };
    let (before, after) = (usable(before), usable(after));
    let room = room.max(0.0);
    let total = before + after;
    if before >= 0.0 && after >= 0.0 && total > room && total > 0.0 {
        let scale = room / total;
        (before * scale, after * scale)
    } else {
        (before, after)
    }
}

/// Returns the visible child index range `[first, end)` for a vertical stack with uniform row stride.
/// Useful for fixed-height virtualization.
pub fn visible_index_range(
    offset: f32,
    viewport: f32,
    count: usize,
    item_extent: f32,
    spacing: f32,
) -> (usize, usize) {
    if count == 0 {
        return (0, 0);
    }
    let extent = (item_extent + spacing).max(0.001);
    let offset = offset.max(0.0);
    let first = ((offset / extent).floor() as usize).min(count.saturating_sub(1));
    let last = (((offset + viewport.max(0.0)) / extent).ceil() as usize + 1).min(count);
    (first, last.max(first))
}

/// A visible row produced by [`VirtualStack::layout`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VirtualItem {
    pub index: usize,
    pub top: f32,
    pub height: f32,
}

/// The visible window of a virtual stack.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VirtualLayout {
    pub offset: f32,
    pub content_height: f32,
    pub visible: Vec<VirtualItem>,
}

/// Variable-height virtual scrolling for a vertical stack of rows.
///
/// Heights are measured/cached per row and width bucket; anchors keep a row stable when
/// content above it changes.
#[derive(Clone, Debug, Default)]
pub struct VirtualStack {
    item_count: usize,
    spacing: f32,
    offset: f32,
    /// Measured heights by the key of their row (the row's number unless [`VirtualStack::set_keys`] says better)
    /// and the width bucket they were measured in.
    heights: std::collections::HashMap<u64, (i32, f32)>,
    /// A key per row, when rows have identities of their own that outlive their numbers.
    keys: Option<Vec<u64>>,
    most_heights: usize,
    pending: Option<Reveal>,
    /// Row revealed with `Reveal::Visible` while still unmeasured, re-checked once after `report_height`
    /// so a row that turns out taller than the viewport aligns its top cleanly.
    pending_visible_check: Option<usize>,
    last_view: f32,
    tops: Vec<f32>,
    laid_count: usize,
    laid_bucket: i32,
    dirty: bool,
    anchor_row: Option<usize>,
    anchor_top_was: f32,
    /// A row was held by [`VirtualStack::anchor_to`]: it stays where it is on screen through the layouts that take in
    /// the measuring of the rows round it, not only the row at the top.
    anchor_held: bool,
    /// The offset was said outright (`set_scroll_offset`, a reveal): the next layout takes it as it is, the rows put
    /// in or measured above the anchor moving nothing.
    offset_said: bool,
    /// The view follows the end of the rows as they grow while it is at the end (C# `StickToEnd`).
    stick_to_end: bool,
    /// How far down the view could go as of the last layout, what "at the end" means while it sticks there.
    laid_max: f32,
    /// A scroll to the end was asked for (`scroll_to_end`): every layout puts the view at the end of the rows as
    /// they are then, until a layout finds nothing new to measure, so the rows measured on the way do not leave it
    /// short of the real end.
    end_wanted: bool,
    /// An offset asked for beyond the end of rows that were still being measured (a list just filled and asked to
    /// scroll). It is gone back to as the rows grow, until it is reached or a layout finds nothing new to measure.
    held: Option<f32>,
    /// How far the last layouts moved the offset for rows put in or measured above the anchor, for the owner to move
    /// what is easing to a goal by as much. See [`VirtualStack::take_anchor_shift`].
    anchor_shift: f32,
}

/// A scroll that was asked for before the rows had been measured, carried out by the next layout.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reveal {
    /// The row's top at the top of the view.
    Top(usize),
    /// The row anywhere in the view, by the least scrolling.
    Visible(usize),
}

impl VirtualStack {
    const WIDTH_BUCKET: f32 = 8.0;
    /// The most measured heights kept, as in `Horizon.UI`'s `VirtualStack.MostHeights`.
    pub const DEFAULT_MOST_HEIGHTS: usize = 20_000;

    pub fn new() -> Self {
        Self {
            laid_bucket: i32::MIN,
            most_heights: Self::DEFAULT_MOST_HEIGHTS,
            ..Self::default()
        }
    }

    /// Gives every row a key that stays its own whatever number it has. Heights are kept by key, so rows put in
    /// or taken out above the ones in sight keep what was measured of them, and the rows after a change need no
    /// measuring again. Rows past the end of the keys go by their number.
    pub fn set_keys(&mut self, keys: impl IntoIterator<Item = u64>) {
        self.keys = Some(keys.into_iter().collect());
        self.dirty = true;
    }

    /// Goes back to keeping heights by the number of the row.
    pub fn clear_keys(&mut self) {
        self.keys = None;
        self.dirty = true;
    }

    /// How many measured heights are kept at most. Past that the heights of rows out of sight are forgotten.
    pub fn most_heights(&self) -> usize {
        self.most_heights
    }

    pub fn set_most_heights(&mut self, most: usize) {
        self.most_heights = most.max(1);
    }

    /// Whether row `index` already has a measured height cached for `width`'s bucket.
    pub fn has_measured_height(&self, index: usize, width: f32) -> bool {
        if index >= self.item_count {
            return false;
        }
        let bucket = Self::bucket(width);
        matches!(self.heights.get(&self.key(index)), Some(&(b, _)) if b == bucket)
    }

    /// Whether a reveal (`scroll_to` or `ensure_visible`) is waiting for the next layout pass.
    pub fn has_pending_reveal(&self) -> bool {
        self.pending.is_some()
    }

    /// Cancels any pending reveal request (e.g. when a user turns the mouse wheel).
    pub fn cancel_pending_reveal(&mut self) {
        self.pending = None;
        self.pending_visible_check = None;
    }

    /// How many heights are being kept.
    pub fn measured_count(&self) -> usize {
        self.heights.len()
    }

    fn key(&self, index: usize) -> u64 {
        self.keys
            .as_ref()
            .and_then(|keys| keys.get(index).copied())
            .unwrap_or(index as u64)
    }

    /// Where a row's top was as of the last layout, `content_height` for a row past the end. A list that has
    /// not been laid out knows nothing and answers zero.
    pub fn top_of(&self, index: usize) -> f32 {
        if self.laid_count == 0 {
            return 0.0;
        }
        self.tops
            .get(index.min(self.laid_count))
            .copied()
            .unwrap_or(0.0)
    }

    /// A row's height as of the last layout.
    pub fn height_at(&self, index: usize) -> f32 {
        if index >= self.laid_count {
            return 0.0;
        }
        (self.tops[index + 1] - self.tops[index]).max(0.0)
    }

    /// Scrolls so the row is in the view with the least movement, once the rows have been measured. A row
    /// taller than the view is brought to its top.
    pub fn ensure_visible(&mut self, index: usize) {
        if self.item_count == 0 {
            self.pending = None;
            self.pending_visible_check = None;
            self.end_wanted = false;
            self.held = None;
            self.anchor_held = false;
            return;
        }
        self.end_wanted = false;
        self.held = None;
        self.anchor_held = false;
        self.pending_visible_check = None;
        self.pending = Some(Reveal::Visible(index.min(self.item_count - 1)));
    }

    pub fn item_count(&self) -> usize {
        self.item_count
    }

    pub fn set_item_count(&mut self, count: usize) {
        self.item_count = count;
        self.dirty = true;
    }

    pub fn spacing(&self) -> f32 {
        self.spacing
    }

    pub fn set_spacing(&mut self, spacing: f32) {
        self.spacing = spacing.max(0.0);
        self.dirty = true;
    }

    pub fn scroll_offset(&self) -> f32 {
        self.offset
    }

    /// Says where the view is outright, as C# `Offset = ...` does: the next layout takes it as it is, rows put in or
    /// measured above the row at the top moving nothing. To move it by an amount instead, see
    /// [`pan_by`](Self::pan_by).
    pub fn set_scroll_offset(&mut self, offset: f32) {
        let before = self.offset;
        self.offset = if offset.is_finite() {
            offset.max(0.0)
        } else {
            0.0
        };
        self.anchor_held = false;
        // Saying where it already is says nothing (a caller clamping or settling the offset every frame), so the
        // rows put in above in the meantime still move the view, and what was asked for before is still asked for.
        if self.offset != before {
            self.offset_said = true;
            self.pending = None;
            self.pending_visible_check = None;
            self.end_wanted = false;
            // C# `Offset`: past the end of the rows as they are now it is kept for the layouts that grow them.
            let most = self.max_offset(self.last_view);
            self.held = (self.offset > most + 0.5).then_some(self.offset);
        }
    }

    /// Moves the view by `delta` (a wheel, a finger, the middle button) without saying where it ends up outright:
    /// rows put in or measured above the row at the top before the next layout still move it by as much, so what
    /// is on screen stays under the scroll that is going on. Whether the offset changed.
    pub fn pan_by(&mut self, delta: f32) -> bool {
        if !delta.is_finite() || delta == 0.0 {
            return false;
        }
        let before = self.offset;
        self.offset = (self.offset + delta).max(0.0);
        let moved = self.offset != before;
        if moved {
            // Somebody scrolling by hand takes the view from where a request put it.
            self.pending = None;
            self.pending_visible_check = None;
            self.end_wanted = false;
            self.held = None;
        }
        moved
    }

    pub fn content_height(&self) -> f32 {
        if self.laid_count == 0 {
            0.0
        } else {
            self.tops.get(self.laid_count).copied().unwrap_or(0.0)
        }
    }

    pub fn max_offset(&self, viewport_height: f32) -> f32 {
        (self.content_height() - viewport_height.max(0.0)).max(0.0)
    }

    pub fn scroll_to(&mut self, index: usize) {
        if self.item_count == 0 {
            self.offset = 0.0;
            self.pending = None;
            self.pending_visible_check = None;
            self.end_wanted = false;
            self.held = None;
            self.anchor_held = false;
            self.offset_said = true;
            return;
        }
        let index = index.min(self.item_count - 1);
        self.end_wanted = false;
        self.held = None;
        self.pending_visible_check = None;
        if self.laid_count == self.item_count && !self.dirty && index < self.tops.len() {
            self.offset = self.tops[index].max(0.0);
            self.pending = None;
            self.offset_said = true;
        } else {
            // Not measured yet: the next layout knows where the row is.
            self.pending = Some(Reveal::Top(index));
        }
        self.anchor_held = false;
    }

    /// Whether the view follows the end of the rows as they come and grow, while it is at the end.
    pub fn stick_to_end(&self) -> bool {
        self.stick_to_end
    }

    /// Makes the view follow the end of the rows (C# `StickToEnd`): at the end it stays there as rows are put in,
    /// measured or taken out, scrolled up it stays where it was put, and a row held by
    /// [`anchor_to`](Self::anchor_to) keeps its place over the end. Off unless asked for.
    pub fn set_stick_to_end(&mut self, on: bool) {
        self.stick_to_end = on;
    }

    /// Scrolls to the end of the rows (C# `ScrollToEnd`), for a list that grows at its end. Rows not measured yet
    /// are no hindrance: the end is the end of the rows as the next layouts know them. Said outright, so rows put
    /// in above in the meantime do not move it, and any scroll by hand (`pan_by`) or other request takes it over.
    pub fn scroll_to_end(&mut self) {
        self.end_wanted = true;
        self.held = None;
        self.pending = None;
        self.pending_visible_check = None;
        self.anchor_held = false;
        self.offset_said = true;
    }

    /// How far rows put in, taken out or measured above the row at the top have moved the offset since the last
    /// call, once, so what eases toward a goal can move by as much (C# moves `ease.Goal` with the offset).
    pub fn take_anchor_shift(&mut self) -> f32 {
        std::mem::take(&mut self.anchor_shift)
    }

    /// Keeps `index` at its current top through the next layout pass.
    /// Overrides `stick_to_end`, earlier `scroll_to_end`, deferred offsets, and pending reveals.
    pub fn anchor_to(&mut self, index: usize) {
        if index >= self.item_count {
            return;
        }
        self.anchor_top_was = self.top_of(index);
        self.anchor_row = Some(index);
        self.anchor_held = true;
        self.end_wanted = false;
        self.held = None;
        self.pending = None;
        self.pending_visible_check = None;
        self.offset_said = false;
    }

    pub fn unanchor(&mut self) {
        self.anchor_row = None;
        self.anchor_held = false;
    }

    pub fn item_grew(&mut self, index: usize) {
        let key = self.key(index);
        self.heights.remove(&key);
        self.dirty = true;
    }

    pub fn insert_items(&mut self, index: usize, count: usize) {
        if count == 0 {
            return;
        }
        let index = index.min(self.item_count);
        // Heights kept by number move with their rows; ones kept by key stay with theirs, the caller gives the new
        // keys with `set_keys`.
        if self.keys.is_none() && self.item_count > index {
            let mut shifted: std::collections::HashMap<u64, (i32, f32)> =
                std::collections::HashMap::with_capacity(self.heights.len());
            for (k, v) in self.heights.drain() {
                let nk = if k >= index as u64 {
                    k + count as u64
                } else {
                    k
                };
                shifted.insert(nk, v);
            }
            self.heights = shifted;
        }
        if self.pending.is_some() {
            self.pending = self.pending.map(|reveal| match reveal {
                Reveal::Top(row) if row >= index => Reveal::Top(row + count),
                Reveal::Visible(row) if row >= index => Reveal::Visible(row + count),
                other => other,
            });
        }
        if let Some(row) = self.pending_visible_check {
            if row >= index {
                self.pending_visible_check = Some(row + count);
            }
        }
        if let Some(anchor) = self.anchor_row {
            if index <= anchor {
                self.anchor_row = Some(anchor + count);
            }
        }
        self.item_count += count;
        self.dirty = true;
    }

    pub fn remove_items(&mut self, index: usize, count: usize) {
        if count == 0 || index >= self.item_count {
            return;
        }
        let end = index.saturating_add(count).min(self.item_count);
        let removed = end - index;
        if self.keys.is_none() {
            let mut shifted: std::collections::HashMap<u64, (i32, f32)> =
                std::collections::HashMap::with_capacity(self.heights.len());
            for (k, v) in self.heights.drain() {
                if k >= index as u64 && k < end as u64 {
                    continue;
                }
                let nk = if k >= end as u64 {
                    k - removed as u64
                } else {
                    k
                };
                shifted.insert(nk, v);
            }
            self.heights = shifted;
        } else if let Some(keys) = &self.keys {
            // The rows are gone, and so is what was measured of them.
            for row in index..end {
                if let Some(key) = keys.get(row) {
                    self.heights.remove(key);
                }
            }
        }
        self.pending = match self.pending {
            Some(Reveal::Top(row)) | Some(Reveal::Visible(row)) if row >= end => {
                self.pending.map(|reveal| match reveal {
                    Reveal::Top(_) => Reveal::Top(row - removed),
                    Reveal::Visible(_) => Reveal::Visible(row - removed),
                })
            }
            Some(Reveal::Top(row)) | Some(Reveal::Visible(row)) if row >= index => None,
            other => other,
        };
        self.pending_visible_check = match self.pending_visible_check {
            Some(row) if row >= end => Some(row - removed),
            Some(row) if row >= index => None,
            other => other,
        };

        if let Some(anchor) = self.anchor_row {
            if anchor >= end {
                self.anchor_row = Some(anchor - removed);
            } else if anchor >= index {
                let remaining = self.item_count - removed;
                if remaining == 0 {
                    self.anchor_row = None;
                    self.anchor_top_was = 0.0;
                    self.anchor_held = false;
                } else {
                    let next = index.min(remaining - 1);
                    self.anchor_top_was = self.top_of(next);
                    self.anchor_row = Some(next);
                }
            }
        }

        self.item_count -= removed;
        self.dirty = true;
    }

    pub fn reset(&mut self) {
        self.heights.clear();
        self.keys = None;
        self.pending = None;
        self.pending_visible_check = None;
        self.tops.clear();
        self.laid_count = 0;
        self.laid_bucket = i32::MIN;
        self.offset = 0.0;
        self.anchor_row = None;
        self.anchor_top_was = 0.0;
        self.anchor_held = false;
        self.offset_said = false;
        self.end_wanted = false;
        self.held = None;
        self.laid_max = 0.0;
        self.anchor_shift = 0.0;
        self.dirty = true;
    }

    /// Reports a measured row height. Returns `true` if layout data changed.
    pub fn report_height(&mut self, index: usize, width: f32, height: f32) -> bool {
        if index >= self.item_count {
            return false;
        }
        let bucket = Self::bucket(width);
        let height = if height.is_finite() {
            height.max(0.0)
        } else {
            0.0
        };
        let key = self.key(index);
        if let Some(&(old_bucket, old_height)) = self.heights.get(&key) {
            if old_bucket == bucket && (old_height - height).abs() < 0.5 {
                return false;
            }
        }
        self.heights.insert(key, (bucket, height));
        self.dirty = true;
        true
    }

    pub fn total_height(&mut self, width: f32, mut estimate: impl FnMut(usize, f32) -> f32) -> f32 {
        self.ensure_tops(width, &mut estimate);
        self.content_height()
    }

    /// Computes the visible row window for a viewport.
    pub fn layout(
        &mut self,
        viewport_height: f32,
        width: f32,
        mut estimate: impl FnMut(usize, f32) -> f32,
    ) -> VirtualLayout {
        let viewport_height = viewport_height.max(0.0);
        self.last_view = viewport_height;
        // Rows put in or measured since the last layout: the layouts that take in their measuring keep a held row put.
        let remeasured = self.dirty;
        self.ensure_tops(width, &mut estimate);

        let mut revealing = self.pending.is_some();
        if let Some(reveal) = self.pending.take() {
            if self.item_count > 0 {
                self.offset = match reveal {
                    Reveal::Top(row) => {
                        self.pending_visible_check = None;
                        self.tops[row.min(self.item_count - 1)]
                    }
                    Reveal::Visible(row) => {
                        let row = row.min(self.item_count - 1);
                        let top = self.tops[row];
                        let bottom = self.tops[row + 1];
                        self.pending_visible_check =
                            (!self.has_measured_height(row, width)).then_some(row);
                        if top < self.offset || bottom - top >= viewport_height {
                            top
                        } else if bottom > self.offset + viewport_height {
                            bottom - viewport_height
                        } else {
                            self.offset
                        }
                    }
                };
                // What is to be shown is where the caller wants it, not where the anchor held the old view.
                self.offset_said = true;
            }
        } else if let Some(row) = self.pending_visible_check.take() {
            if remeasured && self.item_count > 0 && !self.offset_said {
                let row = row.min(self.item_count - 1);
                let top = self.tops[row];
                let bottom = self.tops[row + 1];
                let next = if top < self.offset || bottom - top >= viewport_height {
                    top
                } else if bottom > self.offset + viewport_height {
                    bottom - viewport_height
                } else {
                    self.offset
                };
                if (next - self.offset).abs() >= 0.01 {
                    self.offset = next;
                    self.offset_said = true;
                    revealing = true;
                }
            }
        }

        let said = self.offset_said;
        let valid_anchor = self.anchor_row.filter(|&row| row < self.item_count);
        let holding = self.anchor_held && !said && valid_anchor.is_some();
        let max = (self.content_height() - viewport_height).max(0.0);
        // At its end it stays there as rows come, measure and go, when it sticks to it (or was sent there): the end of
        // the rows as they are now. A row held by `anchor_to`, an explicit offset, or a deferred held offset win over `stick_to_end`.
        let at_end = self.item_count > 0
            && !revealing
            && (self.end_wanted
                || (self.stick_to_end
                    && !holding
                    && !said
                    && self.held.is_none()
                    && self.offset >= self.laid_max - 0.5));
        if at_end {
            self.offset = max;
        } else if let Some(held) = self.held {
            // What was asked for beyond the rows as they were is gone back to as they grow
            self.offset = held;
        } else if !said && let Some(anchor) = valid_anchor {
            // Rows put in, taken out or measured above the anchor since the last layout move the offset by as much,
            // on top of however far it was scrolled meanwhile, unless the offset was said outright.
            let shift = self.tops[anchor] - self.anchor_top_was;
            if shift.abs() >= 0.01 {
                self.offset = (self.offset + shift).max(0.0);
                self.anchor_shift += shift;
            }
        }
        self.offset_said = false;
        // A held row stays held while the rows round it are being measured, and is let go by the layout that finds
        // nothing new to measure. So is a scroll to the end.
        self.anchor_held = holding && remeasured && !at_end;
        self.end_wanted = self.end_wanted && remeasured;

        let wanted = match self.held {
            Some(held) if !at_end => held,
            _ => self.offset,
        };
        self.offset = if at_end {
            max
        } else {
            wanted.clamp(0.0, max)
        };
        // Reached, or nothing new to measure that could take it further
        if at_end || self.offset >= wanted - 0.5 || !remeasured {
            self.held = None;
        }
        self.laid_max = max;

        self.anchor_row = match (self.item_count, valid_anchor) {
            (0, _) => None,
            (_, Some(row)) if self.anchor_held => Some(row),
            _ => Some(self.row_at(self.offset)),
        };
        if let Some(anchor) = self.anchor_row {
            self.anchor_top_was = self.tops[anchor];
        }

        let mut visible = Vec::new();
        if self.heights.len() > self.most_heights {
            self.forget_far_heights();
        }
        if self.item_count == 0 {
            return VirtualLayout {
                offset: self.offset,
                content_height: self.content_height(),
                visible,
            };
        }

        let from = (self.offset - viewport_height).max(0.0);
        let to = self.offset + viewport_height * 2.0;
        let first = self.row_at(from);
        let last = self.row_at(to).min(self.item_count - 1);
        for index in first..=last {
            visible.push(VirtualItem {
                index,
                top: self.tops[index],
                height: self.height_of(index, width, &mut estimate),
            });
        }

        VirtualLayout {
            offset: self.offset,
            content_height: self.content_height(),
            visible,
        }
    }

    /// Read-only view of the visible row window without cloning the height cache or prefix sums.
    ///
    /// Uses the cached layout directly when clean at the current count and width bucket; otherwise
    /// falls back to a temporary prefix sum so `paint` can run before the first `layout` pass.
    pub fn visible_window(
        &self,
        viewport_height: f32,
        width: f32,
        mut estimate: impl FnMut(usize, f32) -> f32,
    ) -> VirtualLayout {
        let viewport_height = viewport_height.max(0.0);
        if self.item_count == 0 {
            return VirtualLayout {
                offset: 0.0,
                content_height: 0.0,
                visible: Vec::new(),
            };
        }
        let bucket = Self::bucket(width);
        if !self.dirty
            && self.laid_count == self.item_count
            && self.laid_bucket == bucket
            && self.tops.len() > self.item_count
        {
            let content_height = self.tops[self.item_count];
            let max = (content_height - viewport_height).max(0.0);
            let offset = self.offset.clamp(0.0, max);
            let from = (offset - viewport_height).max(0.0);
            let to = offset + viewport_height * 2.0;
            let first = self.row_at(from);
            let last = self.row_at(to).min(self.item_count - 1);
            let mut visible = Vec::with_capacity(last - first + 1);
            for index in first..=last {
                visible.push(VirtualItem {
                    index,
                    top: self.tops[index],
                    height: self.height_of(index, width, &mut estimate),
                });
            }
            return VirtualLayout {
                offset,
                content_height,
                visible,
            };
        }

        let mut at = 0.0f32;
        let mut any = false;
        let mut row_tops = Vec::with_capacity(self.item_count + 1);
        for i in 0..self.item_count {
            let h = self.height_of(i, width, &mut estimate);
            if h > 0.0 && any {
                at += self.spacing;
            }
            row_tops.push(at);
            at += h;
            any |= h > 0.0;
        }
        row_tops.push(at);
        let content_height = at;
        let max = (content_height - viewport_height).max(0.0);
        let offset = if self.pending.is_none()
            && (self.end_wanted
                || (self.stick_to_end
                    && !self.anchor_held
                    && !self.offset_said
                    && self.held.is_none()
                    && self.offset >= self.laid_max - 0.5))
        {
            max
        } else {
            self.offset.clamp(0.0, max)
        };
        let from = (offset - viewport_height).max(0.0);
        let to = offset + viewport_height * 2.0;
        let first = row_tops
            .partition_point(|&t| t <= from)
            .saturating_sub(1)
            .min(self.item_count - 1);
        let last = row_tops
            .partition_point(|&t| t <= to)
            .saturating_sub(1)
            .min(self.item_count - 1);
        let mut visible = Vec::with_capacity(last - first + 1);
        for index in first..=last {
            visible.push(VirtualItem {
                index,
                top: row_tops[index],
                height: self.height_of(index, width, &mut estimate),
            });
        }
        VirtualLayout {
            offset,
            content_height,
            visible,
        }
    }

    fn bucket(width: f32) -> i32 {
        if !width.is_finite() || width <= 0.0 {
            0
        } else {
            (width / Self::WIDTH_BUCKET).floor() as i32
        }
    }

    fn height_of(
        &self,
        index: usize,
        width: f32,
        estimate: &mut impl FnMut(usize, f32) -> f32,
    ) -> f32 {
        // Measured at another width it is taken as that until it is seen again, nearer than any estimate.
        if let Some(&(_bucket, h)) = self.heights.get(&self.key(index)) {
            return h.max(0.0);
        }
        let est = estimate(index, width);
        if est.is_finite() { est.max(0.0) } else { 0.0 }
    }

    /// Keeps the measured heights of the rows around the view and lets go of the farthest ones.
    fn forget_far_heights(&mut self) {
        let keep_from = self.row_at((self.offset - 4.0 * self.max_view()).max(0.0));
        let keep_to = self.row_at(self.offset + 5.0 * self.max_view());
        let mut keep = std::collections::HashSet::new();
        for row in keep_from..=keep_to.min(self.item_count.saturating_sub(1)) {
            keep.insert(self.key(row));
        }
        self.heights.retain(|key, _| keep.contains(key));
    }

    /// A stand-in for the height of the view when forgetting heights, the layout's last window.
    fn max_view(&self) -> f32 {
        self.last_view.max(1.0)
    }

    fn ensure_tops(&mut self, width: f32, estimate: &mut impl FnMut(usize, f32) -> f32) {
        let bucket = Self::bucket(width);
        if !self.dirty && self.laid_count == self.item_count && self.laid_bucket == bucket {
            return;
        }
        let needed = self.item_count + 1;
        if self.tops.len() < needed {
            self.tops.resize(needed, 0.0);
        }
        let mut at = 0.0f32;
        let mut any = false;
        for i in 0..self.item_count {
            let h = self.height_of(i, width, estimate);
            if h > 0.0 && any {
                at += self.spacing;
            }
            self.tops[i] = at;
            at += h;
            any |= h > 0.0;
        }
        self.tops[self.item_count] = at;
        self.laid_count = self.item_count;
        self.laid_bucket = bucket;
        self.dirty = false;
    }

    fn row_at(&self, y: f32) -> usize {
        if self.item_count == 0 {
            return 0;
        }
        let y = y.max(0.0);
        let mut low = 0usize;
        let mut high = self.item_count - 1;
        while low < high {
            let mid = (low + high) / 2;
            let bottom = self.tops.get(mid + 1).copied().unwrap_or(0.0);
            if bottom <= y {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        low
    }
}
