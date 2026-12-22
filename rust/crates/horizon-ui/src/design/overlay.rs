use crate::design::arrange::{ArrangeOverlay, ResizeEdges};
use crate::design::guides::{
    SnapConfig, SnapGuide, compute_move_snap, compute_resize_snap, paint_snap_guides,
};
use crate::design::history::{TransformEdit, TransformHistory, WidgetTransformEntry};
use crate::runtime::{Ui, WidgetId};
use crate::theme::Theme;
use glam::{Vec2, vec2};
use horizon_core::{Color, Insets, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_input::{InputEvent, InputState, Key, MouseButton, Phase, PointerKind};
use horizon_layout::{Direction, Fill, Layout, Style};
use std::collections::{HashMap, HashSet};

const DEPTH_COLORS: [Color; 5] = [
    Color::rgba(0.20, 0.85, 1.00, 0.85),
    Color::rgba(1.00, 0.35, 0.85, 0.85),
    Color::rgba(1.00, 0.90, 0.25, 0.85),
    Color::rgba(0.45, 1.00, 0.55, 0.85),
    Color::rgba(1.00, 0.55, 0.30, 0.85),
];

const PADDING_COLOR: Color = Color::rgba(0.30, 0.85, 0.40, 0.30);
const SPACING_COLOR: Color = Color::rgba(1.00, 0.60, 0.15, 0.38);
const HIDDEN_COLOR: Color = Color::rgba(0.60, 0.60, 0.60, 0.50);
const LABEL_BG: Color = Color::rgba(0.02, 0.02, 0.05, 0.92);

const HANDLES: [(f32, f32, ResizeEdges); 8] = [
    (
        0.0,
        0.0,
        ResizeEdges::from_bits(ResizeEdges::LEFT.bits() | ResizeEdges::TOP.bits()),
    ),
    (0.5, 0.0, ResizeEdges::TOP),
    (
        1.0,
        0.0,
        ResizeEdges::from_bits(ResizeEdges::RIGHT.bits() | ResizeEdges::TOP.bits()),
    ),
    (0.0, 0.5, ResizeEdges::LEFT),
    (1.0, 0.5, ResizeEdges::RIGHT),
    (
        0.0,
        1.0,
        ResizeEdges::from_bits(ResizeEdges::LEFT.bits() | ResizeEdges::BOTTOM.bits()),
    ),
    (0.5, 1.0, ResizeEdges::BOTTOM),
    (
        1.0,
        1.0,
        ResizeEdges::from_bits(ResizeEdges::RIGHT.bits() | ResizeEdges::BOTTOM.bits()),
    ),
];

/// Mirrors C# `UILayoutOverlayOptions`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutOverlayOptions {
    pub show_bounds: bool,
    pub show_padding: bool,
    pub show_spacing: bool,
    pub show_labels: bool,
    pub hovered_only: bool,
    pub show_hidden: bool,
}

impl Default for LayoutOverlayOptions {
    fn default() -> Self {
        Self {
            show_bounds: true,
            show_padding: true,
            show_spacing: true,
            show_labels: true,
            hovered_only: false,
            show_hidden: false,
        }
    }
}

/// Configuration for [`DesignOverlay`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DesignOverlayOptions {
    pub enabled: bool,
    pub layout: LayoutOverlayOptions,
    pub snap: SnapConfig,
    pub show_handles: bool,
    pub show_guides: bool,
    pub show_dimensions: bool,
    pub min_widget_size: f32,
    pub handle_reach: f32,
    pub handle_draw_size: f32,
}

impl Default for DesignOverlayOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            layout: LayoutOverlayOptions::default(),
            snap: SnapConfig::default(),
            show_handles: true,
            show_guides: true,
            show_dimensions: true,
            min_widget_size: 12.0,
            handle_reach: 8.0,
            handle_draw_size: 7.0,
        }
    }
}

/// Events emitted by [`DesignOverlay`].
#[derive(Clone, Debug, PartialEq)]
pub enum DesignAction {
    SelectionChanged(Vec<WidgetId>),
    Transformed(TransformEdit),
    Undone(String),
    Redone(String),
}

#[derive(Clone, Debug)]
pub struct SnapshotNode {
    pub id: WidgetId,
    pub parent: Option<WidgetId>,
    pub children: Vec<WidgetId>,
    pub bounds: Rect,
    pub style: Style,
    pub visible: bool,
    pub depth: usize,
}

/// Cached logical geometry snapshot read from a [`Ui`] tree.
#[derive(Clone, Debug, Default)]
pub struct DesignSnapshot {
    pub viewport: Rect,
    pub nodes: Vec<SnapshotNode>,
    index: HashMap<WidgetId, usize>,
}

impl DesignSnapshot {
    pub fn sync(&mut self, ui: &mut Ui, viewport: Rect, ignored: &HashSet<WidgetId>) {
        self.viewport = viewport;
        self.nodes.clear();
        self.index.clear();

        let roots: Vec<WidgetId> = ui.roots().to_vec();
        for root in roots {
            self.collect_node(ui, root, None, 0, ignored);
        }
    }

    fn collect_node(
        &mut self,
        ui: &mut Ui,
        id: WidgetId,
        parent: Option<WidgetId>,
        depth: usize,
        ignored: &HashSet<WidgetId>,
    ) {
        if ignored.contains(&id) {
            return;
        }
        let Some(style) = ui.style_mut(id).copied() else {
            return;
        };
        let bounds = ui.bounds(id).unwrap_or(Rect::ZERO);
        let visible = ui.is_visible(id);
        let children: Vec<WidgetId> = ui
            .children(id)
            .map(|list| {
                list.iter()
                    .copied()
                    .filter(|cid| !ignored.contains(cid))
                    .collect()
            })
            .unwrap_or_default();

        let idx = self.nodes.len();
        self.index.insert(id, idx);
        self.nodes.push(SnapshotNode {
            id,
            parent,
            children: children.clone(),
            bounds,
            style,
            visible,
            depth,
        });

        for child in children {
            self.collect_node(ui, child, Some(id), depth + 1, ignored);
        }
    }

    pub fn node(&self, id: WidgetId) -> Option<&SnapshotNode> {
        self.index.get(&id).and_then(|&i| self.nodes.get(i))
    }

    /// Finds the innermost widget at `point` in reverse draw order, matching C# `UILayoutOverlay.FindUnder`.
    pub fn find_under(&self, point: Vec2, show_hidden: bool) -> Option<WidgetId> {
        for node in self.nodes.iter().rev() {
            if (!node.visible && !show_hidden) || node.bounds.is_empty() {
                continue;
            }
            if node.bounds.contains(point) {
                return Some(node.id);
            }
        }
        None
    }

    fn is_ancestor_or_self(&self, ancestor: WidgetId, candidate: Option<WidgetId>) -> bool {
        let mut cur = candidate;
        while let Some(id) = cur {
            if id == ancestor {
                return true;
            }
            cur = self.node(id).and_then(|n| n.parent);
        }
        false
    }
}

#[derive(Clone, Debug)]
struct DragItem {
    id: WidgetId,
    before_style: Style,
    before_rect: Rect,
}

#[derive(Clone, Debug)]
enum DragMode {
    Move {
        grabbed_bounds: Rect,
        grabbed_at: Vec2,
        items: Vec<DragItem>,
    },
    Resize {
        edges: ResizeEdges,
        grabbed_bounds: Rect,
        grabbed_at: Vec2,
        items: Vec<DragItem>,
    },
    Marquee {
        origin: Vec2,
        current: Vec2,
        additive: bool,
        base_selection: Vec<WidgetId>,
    },
}

/// Interactive UI design overlay supporting selection, multi-selection move/resize,
/// 8 handles, snap/alignment guides, keyboard nudging, layout visualization, and undo/redo.
#[derive(Clone, Debug, Default)]
pub struct DesignOverlay {
    pub options: DesignOverlayOptions,
    pub history: TransformHistory,
    snapshot: DesignSnapshot,
    selected: Vec<WidgetId>,
    ignored: HashSet<WidgetId>,
    hovered_widget: Option<WidgetId>,
    hovered_handle: ResizeEdges,
    active_guides: Vec<SnapGuide>,
    drag: Option<DragMode>,
    pointer: Vec2,
    actions: Vec<DesignAction>,
}

impl DesignOverlay {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_options(options: DesignOverlayOptions) -> Self {
        Self {
            options,
            ..Self::default()
        }
    }

    pub fn ignore_widget(&mut self, id: WidgetId) {
        self.ignored.insert(id);
        self.selected.retain(|s| *s != id);
    }

    pub fn unignore_widget(&mut self, id: WidgetId) {
        self.ignored.remove(&id);
    }

    pub fn selected(&self) -> &[WidgetId] {
        &self.selected
    }

    pub fn primary(&self) -> Option<WidgetId> {
        self.selected.first().copied()
    }

    pub fn hovered_widget(&self) -> Option<WidgetId> {
        self.hovered_widget
    }

    pub fn hovered_handle(&self) -> ResizeEdges {
        self.hovered_handle
    }

    pub fn active_guides(&self) -> &[SnapGuide] {
        &self.active_guides
    }

    pub fn marquee_rect(&self) -> Option<Rect> {
        match &self.drag {
            Some(DragMode::Marquee {
                origin, current, ..
            }) => Some(Rect::from_corners(*origin, *current)),
            _ => None,
        }
    }

    pub fn snapshot(&self) -> &DesignSnapshot {
        &self.snapshot
    }

    pub fn drain_actions(&mut self) -> impl Iterator<Item = DesignAction> + '_ {
        self.actions.drain(..)
    }

    pub fn sync(&mut self, ui: &mut Ui, viewport: Rect) {
        self.snapshot.sync(ui, viewport, &self.ignored);
        let before_len = self.selected.len();
        self.selected.retain(|id| self.snapshot.node(*id).is_some());
        if self.selected.len() != before_len {
            self.actions
                .push(DesignAction::SelectionChanged(self.selected.clone()));
        }
    }

    pub fn select(&mut self, id: WidgetId) {
        if self.ignored.contains(&id) {
            return;
        }
        if self.selected.as_slice() != [id] {
            self.selected.clear();
            self.selected.push(id);
            self.actions
                .push(DesignAction::SelectionChanged(self.selected.clone()));
        }
    }

    pub fn select_many(&mut self, ids: &[WidgetId]) {
        let mut next = Vec::with_capacity(ids.len());
        for &id in ids {
            if !self.ignored.contains(&id) && !next.contains(&id) {
                next.push(id);
            }
        }
        if next != self.selected {
            self.selected = next;
            self.actions
                .push(DesignAction::SelectionChanged(self.selected.clone()));
        }
    }

    pub fn toggle_select(&mut self, id: WidgetId) {
        if self.ignored.contains(&id) {
            return;
        }
        if let Some(pos) = self.selected.iter().position(|s| *s == id) {
            self.selected.remove(pos);
        } else {
            self.selected.push(id);
        }
        self.actions
            .push(DesignAction::SelectionChanged(self.selected.clone()));
    }

    pub fn clear_selection(&mut self) {
        if !self.selected.is_empty() {
            self.selected.clear();
            self.actions
                .push(DesignAction::SelectionChanged(Vec::new()));
        }
    }

    /// Combined bounding box of all selected widgets in logical coordinates.
    pub fn selection_bounds(&self) -> Option<Rect> {
        let mut union: Option<Rect> = None;
        for &id in &self.selected {
            let Some(node) = self.snapshot.node(id) else {
                continue;
            };
            if node.bounds.is_empty() {
                continue;
            }
            union = Some(match union {
                Some(acc) => acc.union(node.bounds),
                None => node.bounds,
            });
        }
        union
    }

    /// Nudges all selected widgets by `delta` logical pixels and records an undoable edit.
    pub fn nudge(&mut self, ui: &mut Ui, delta: Vec2) -> bool {
        if self.selected.is_empty() || delta == Vec2::ZERO {
            return false;
        }
        self.sync(ui, self.snapshot.viewport);
        let mut entries = Vec::with_capacity(self.selected.len());
        for &id in &self.selected {
            let Some(node) = self.snapshot.node(id) else {
                continue;
            };
            let before = node.style;
            let mut after = before;
            let next_rect = node.bounds.translate(delta);
            apply_rect_to_style(
                &mut after,
                node.bounds,
                next_rect,
                false,
                self.options.min_widget_size,
            );
            if after != before {
                ui.set_style(id, after);
                entries.push(WidgetTransformEntry { id, before, after });
            }
        }
        let edit = TransformEdit::new("Nudge", entries);
        if self.history.push(edit.clone()) {
            self.actions.push(DesignAction::Transformed(edit));
            self.sync(ui, self.snapshot.viewport);
            true
        } else {
            false
        }
    }

    pub fn undo(&mut self, ui: &mut Ui) -> Option<String> {
        let label = self.history.undo(ui)?;
        self.sync(ui, self.snapshot.viewport);
        self.actions.push(DesignAction::Undone(label.clone()));
        Some(label)
    }

    pub fn redo(&mut self, ui: &mut Ui) -> Option<String> {
        let label = self.history.redo(ui)?;
        self.sync(ui, self.snapshot.viewport);
        self.actions.push(DesignAction::Redone(label.clone()));
        Some(label)
    }

    /// Processes input events against `ui`, updating selection, live styles, snap guides, and undo history.
    pub fn update(&mut self, ui: &mut Ui, input: &InputState, viewport: Rect) {
        self.sync(ui, viewport);
        if !self.options.enabled {
            self.drag = None;
            self.active_guides.clear();
            return;
        }

        self.pointer = input.mouse;
        let events = input.events().to_vec();
        if events.is_empty() {
            self.refresh_hover(input.mouse);
            return;
        }

        for event in &events {
            match &event.event {
                InputEvent::Pointer(p) if p.kind == PointerKind::Mouse => {
                    self.pointer = p.position;
                    match p.phase {
                        Phase::Move => self.on_pointer_move(
                            ui,
                            p.position,
                            event.modifiers.shift,
                            event.modifiers.alt,
                        ),
                        Phase::Down if p.button == MouseButton::Left => {
                            self.on_pointer_down(p.position, event.modifiers.shift);
                        }
                        Phase::Up if p.button == MouseButton::Left => {
                            self.on_pointer_up(ui);
                        }
                        Phase::Cancel => {
                            self.cancel_drag(ui);
                        }
                        _ => {}
                    }
                }
                InputEvent::Key {
                    key, down: true, ..
                } => {
                    let mods = event.modifiers;
                    if mods.primary() && *key == Key::Z {
                        if mods.shift {
                            self.redo(ui);
                        } else {
                            self.undo(ui);
                        }
                        continue;
                    }
                    if mods.primary() && *key == Key::Y {
                        self.redo(ui);
                        continue;
                    }
                    let step = if mods.shift { 10.0 } else { 1.0 };
                    match key {
                        Key::Escape => {
                            if self.drag.is_some() {
                                self.cancel_drag(ui);
                            } else {
                                self.clear_selection();
                            }
                        }
                        Key::Left => {
                            self.nudge(ui, vec2(-step, 0.0));
                        }
                        Key::Right => {
                            self.nudge(ui, vec2(step, 0.0));
                        }
                        Key::Up => {
                            self.nudge(ui, vec2(0.0, -step));
                        }
                        Key::Down => {
                            self.nudge(ui, vec2(0.0, step));
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    fn refresh_hover(&mut self, point: Vec2) {
        self.hovered_widget = self
            .snapshot
            .find_under(point, self.options.layout.show_hidden);
        self.hovered_handle = if self.options.show_handles {
            self.selection_bounds().map_or(ResizeEdges::NONE, |b| {
                ArrangeOverlay::handle_at_rect(b, point, self.options.handle_reach)
            })
        } else {
            ResizeEdges::NONE
        };
    }

    fn on_pointer_down(&mut self, point: Vec2, shift: bool) {
        if self.options.show_handles
            && let Some(sel_bounds) = self.selection_bounds()
        {
            let handle =
                ArrangeOverlay::handle_at_rect(sel_bounds, point, self.options.handle_reach);
            if !handle.is_empty() {
                let items = self.capture_selected_items();
                self.hovered_handle = handle;
                self.drag = Some(DragMode::Resize {
                    edges: handle,
                    grabbed_bounds: sel_bounds,
                    grabbed_at: point,
                    items,
                });
                return;
            }
        }

        let hit = self
            .snapshot
            .find_under(point, self.options.layout.show_hidden);
        if shift && let Some(id) = hit {
            self.toggle_select(id);
            return;
        }

        if let Some(sel_bounds) = self.selection_bounds()
            && (sel_bounds.contains(point) || hit.is_some_and(|id| self.selected.contains(&id)))
        {
            let items = self.capture_selected_items();
            self.drag = Some(DragMode::Move {
                grabbed_bounds: sel_bounds,
                grabbed_at: point,
                items,
            });
            return;
        }

        if let Some(id) = hit {
            self.select(id);
            if let Some(sel_bounds) = self.selection_bounds() {
                let items = self.capture_selected_items();
                self.drag = Some(DragMode::Move {
                    grabbed_bounds: sel_bounds,
                    grabbed_at: point,
                    items,
                });
            }
        } else {
            let base = if shift {
                self.selected.clone()
            } else {
                self.clear_selection();
                Vec::new()
            };
            self.drag = Some(DragMode::Marquee {
                origin: point,
                current: point,
                additive: shift,
                base_selection: base,
            });
        }
    }

    fn on_pointer_move(&mut self, ui: &mut Ui, point: Vec2, shift: bool, alt: bool) {
        let Some(drag) = self.drag.clone() else {
            self.refresh_hover(point);
            return;
        };

        match drag {
            DragMode::Move {
                grabbed_bounds,
                grabbed_at,
                items,
            } => {
                let raw_delta = point - grabbed_at;
                let moved = grabbed_bounds.translate(raw_delta);
                let mut snap_delta = Vec2::ZERO;
                self.active_guides.clear();

                if !alt && self.options.snap.enabled {
                    let targets = self.snap_targets(&items);
                    let outcome = compute_move_snap(moved, &targets, &self.options.snap);
                    snap_delta = outcome.delta;
                    if self.options.show_guides {
                        self.active_guides = outcome.guides;
                    }
                }

                let total_delta = raw_delta + snap_delta;
                for item in &items {
                    let mut style = item.before_style;
                    apply_rect_to_style(
                        &mut style,
                        item.before_rect,
                        item.before_rect.translate(total_delta),
                        false,
                        self.options.min_widget_size,
                    );
                    ui.set_style(item.id, style);
                }
                self.sync(ui, self.snapshot.viewport);
            }
            DragMode::Resize {
                edges,
                grabbed_bounds,
                grabbed_at,
                items,
            } => {
                let mut by = point - grabbed_at;
                let min_size = self.options.min_widget_size.max(4.0);
                let mut next_bounds =
                    ArrangeOverlay::resized_with_min(grabbed_bounds, edges, by, shift, min_size);
                self.active_guides.clear();

                if !alt && self.options.snap.enabled {
                    let targets = self.snap_targets(&items);
                    let outcome =
                        compute_resize_snap(next_bounds, edges, &targets, &self.options.snap);
                    if outcome.delta != Vec2::ZERO {
                        by += outcome.delta;
                        next_bounds = ArrangeOverlay::resized_with_min(
                            grabbed_bounds,
                            edges,
                            by,
                            shift,
                            min_size,
                        );
                    }
                    if self.options.show_guides {
                        self.active_guides = outcome.guides;
                    }
                }

                let old_size = grabbed_bounds.size().max(Vec2::ONE);
                let new_size = next_bounds.size().max(Vec2::splat(min_size));
                for item in &items {
                    let rel_min = (item.before_rect.min() - grabbed_bounds.min()) / old_size;
                    let rel_max = (item.before_rect.max() - grabbed_bounds.min()) / old_size;
                    let item_rect = Rect::from_corners(
                        next_bounds.min() + rel_min * new_size,
                        next_bounds.min() + rel_max * new_size,
                    );
                    let mut style = item.before_style;
                    apply_rect_to_style(&mut style, item.before_rect, item_rect, true, min_size);
                    ui.set_style(item.id, style);
                }
                self.sync(ui, self.snapshot.viewport);
            }
            DragMode::Marquee {
                origin,
                additive,
                base_selection,
                ..
            } => {
                let marquee = Rect::from_corners(origin, point);
                let mut hits = if additive {
                    base_selection.clone()
                } else {
                    Vec::new()
                };
                for node in &self.snapshot.nodes {
                    if (!node.visible && !self.options.layout.show_hidden) || node.bounds.is_empty()
                    {
                        continue;
                    }
                    if node.bounds.intersects(marquee) && !hits.contains(&node.id) {
                        hits.push(node.id);
                    }
                }
                self.select_many(&hits);
                self.drag = Some(DragMode::Marquee {
                    origin,
                    current: point,
                    additive,
                    base_selection,
                });
            }
        }
    }

    fn on_pointer_up(&mut self, ui: &mut Ui) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        self.active_guides.clear();

        match drag {
            DragMode::Move { items, .. } => self.commit_drag(ui, "Move", &items),
            DragMode::Resize { items, .. } => self.commit_drag(ui, "Resize", &items),
            DragMode::Marquee { .. } => {}
        }
        self.refresh_hover(self.pointer);
    }

    fn cancel_drag(&mut self, ui: &mut Ui) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        self.active_guides.clear();
        match drag {
            DragMode::Move { items, .. } | DragMode::Resize { items, .. } => {
                for item in items {
                    ui.set_style(item.id, item.before_style);
                }
                self.sync(ui, self.snapshot.viewport);
            }
            DragMode::Marquee { base_selection, .. } => {
                self.select_many(&base_selection);
            }
        }
    }

    fn commit_drag(&mut self, ui: &mut Ui, label: &str, items: &[DragItem]) {
        let mut entries = Vec::with_capacity(items.len());
        for item in items {
            let Some(after) = ui.style_mut(item.id).copied() else {
                continue;
            };
            entries.push(WidgetTransformEntry {
                id: item.id,
                before: item.before_style,
                after,
            });
        }
        let edit = TransformEdit::new(label, entries);
        if self.history.push(edit.clone()) {
            self.actions.push(DesignAction::Transformed(edit));
        }
    }

    fn capture_selected_items(&self) -> Vec<DragItem> {
        self.selected
            .iter()
            .filter_map(|id| {
                self.snapshot.node(*id).map(|node| DragItem {
                    id: *id,
                    before_style: node.style,
                    before_rect: node.bounds,
                })
            })
            .collect()
    }

    fn snap_targets(&self, items: &[DragItem]) -> Vec<Rect> {
        let mut targets = Vec::new();
        if !self.snapshot.viewport.is_empty() {
            targets.push(self.snapshot.viewport);
        }
        for node in &self.snapshot.nodes {
            if !node.visible || node.bounds.is_empty() {
                continue;
            }
            if items.iter().any(|item| item.id == node.id) {
                continue;
            }
            targets.push(node.bounds);
        }
        targets
    }

    /// Paints layout overlays, selection highlights, multi-select handles, snap guides, and marquee box.
    pub fn paint(&self, canvas: &mut Canvas, font: &Font, theme: &Theme, scale: f32) {
        if !self.options.enabled {
            return;
        }
        let scale = scale.max(0.25);
        paint_layout_overlay(
            canvas,
            font,
            &self.snapshot,
            &self.options.layout,
            self.hovered_widget,
            scale,
        );

        let accent = theme.accent.with_alpha(1.0);
        for &id in &self.selected {
            if let Some(node) = self.snapshot.node(id) {
                paint_selection_highlight(
                    canvas,
                    font,
                    node,
                    accent,
                    self.options.show_dimensions,
                    scale,
                );
            }
        }

        if let Some(bounds) = self.selection_bounds() {
            let inv = 1.0 / scale;
            if self.selected.len() > 1 {
                canvas.stroke_rect(bounds, 0.0, (1.5 * inv).max(1.0), accent);
            }
            if self.options.show_handles {
                let handle_size = self.options.handle_draw_size * inv;
                let border = (1.25 * inv).max(1.0);
                let min_span = handle_size * 3.2;
                let active_held = match &self.drag {
                    Some(DragMode::Resize { edges, .. }) => *edges,
                    _ => ResizeEdges::NONE,
                };

                for (hx, hy, edges) in HANDLES {
                    let is_edge = edges == ResizeEdges::LEFT
                        || edges == ResizeEdges::RIGHT
                        || edges == ResizeEdges::TOP
                        || edges == ResizeEdges::BOTTOM;
                    if is_edge {
                        let span = if edges.intersects(ResizeEdges::HORIZONTAL) {
                            bounds.height
                        } else {
                            bounds.width
                        };
                        if span < min_span {
                            continue;
                        }
                    }
                    let center = bounds.min() + bounds.size() * vec2(hx, hy);
                    let hrect = Rect::from_min_size(
                        center - Vec2::splat(handle_size * 0.5),
                        Vec2::splat(handle_size),
                    );
                    let lit = self.hovered_handle == edges || active_held == edges;
                    canvas.fill_rect(
                        hrect,
                        if lit {
                            accent
                        } else {
                            Color::rgba(1.0, 1.0, 1.0, 0.96)
                        },
                    );
                    canvas.stroke_rect(hrect, 0.0, border, accent);
                }
            }
        }

        if self.options.show_guides && !self.active_guides.is_empty() {
            paint_snap_guides(canvas, font, &self.active_guides, accent, scale);
        }

        if let Some(marquee) = self.marquee_rect()
            && !marquee.is_empty()
        {
            canvas.fill_rect(marquee, accent.with_alpha(0.16));
            canvas.stroke_rect(marquee, 0.0, 1.25, accent);
        }
    }
}

/// Paints C# `UILayoutOverlay`-style bounds, padding strips, stack spacing, and hover label.
pub fn paint_layout_overlay(
    canvas: &mut Canvas,
    font: &Font,
    snapshot: &DesignSnapshot,
    options: &LayoutOverlayOptions,
    under: Option<WidgetId>,
    scale: f32,
) {
    let inv = 1.0 / scale.max(0.25);
    let line = 1.0 * inv;

    for node in &snapshot.nodes {
        if !node.visible && !options.show_hidden {
            continue;
        }
        if options.hovered_only && !snapshot.is_ancestor_or_self(node.id, under) {
            continue;
        }
        if node.bounds.is_empty() {
            continue;
        }

        if options.show_padding {
            paint_padding(canvas, node.bounds, node.style.padding);
        }
        if options.show_spacing
            && let Layout::Stack { direction, .. } = node.style.layout
        {
            paint_stack_spacing(canvas, snapshot, node, direction);
        }
        if options.show_bounds {
            let color = if !node.visible {
                HIDDEN_COLOR
            } else if Some(node.id) == under {
                Color::WHITE
            } else {
                DEPTH_COLORS[node.depth % DEPTH_COLORS.len()]
            };
            let thickness = if Some(node.id) == under {
                line * 2.0
            } else {
                line
            };
            canvas.stroke_rect(node.bounds, 0.0, thickness, color);
        }
    }

    if options.show_labels
        && let Some(id) = under
        && let Some(node) = snapshot.node(id)
    {
        paint_node_label(canvas, font, snapshot, node, scale);
    }
}

/// Paints selection highlight, padding overlay, and dimension badge for a single [`SnapshotNode`].
pub fn paint_selection_highlight(
    canvas: &mut Canvas,
    font: &Font,
    node: &SnapshotNode,
    accent: Color,
    show_label: bool,
    scale: f32,
) {
    if node.bounds.is_empty() {
        return;
    }
    paint_padding(canvas, node.bounds, node.style.padding);
    let inv = 1.0 / scale.max(0.25);
    canvas.stroke_rect(node.bounds, 0.0, (1.5 * inv).max(1.0), accent);
    if show_label {
        let text = format!("{:.0} x {:.0}", node.bounds.width, node.bounds.height);
        let tl = font.layout(&text, 11.5);
        let pos = vec2(
            node.bounds.left(),
            (node.bounds.top() - tl.size.y - 6.0).max(4.0),
        );
        let back = Rect::new(pos.x, pos.y, tl.size.x + 10.0, tl.size.y + 4.0);
        canvas.rounded_rect(back, 3.0, LABEL_BG);
        canvas.draw_text(font, &tl, pos + vec2(5.0, 2.0), 11.5, scale, Color::WHITE);
    }
}

fn paint_padding(canvas: &mut Canvas, outer: Rect, padding: Insets) {
    if padding == Insets::ZERO {
        return;
    }
    let inner = outer.inset(padding);
    canvas.fill_rect(
        Rect::from_corners(outer.min(), vec2(outer.right(), inner.top())),
        PADDING_COLOR,
    );
    canvas.fill_rect(
        Rect::from_corners(vec2(outer.left(), inner.bottom()), outer.max()),
        PADDING_COLOR,
    );
    canvas.fill_rect(
        Rect::from_corners(
            vec2(outer.left(), inner.top()),
            vec2(inner.left(), inner.bottom()),
        ),
        PADDING_COLOR,
    );
    canvas.fill_rect(
        Rect::from_corners(
            vec2(inner.right(), inner.top()),
            vec2(outer.right(), inner.bottom()),
        ),
        PADDING_COLOR,
    );
}

fn paint_stack_spacing(
    canvas: &mut Canvas,
    snapshot: &DesignSnapshot,
    stack: &SnapshotNode,
    direction: Direction,
) {
    let content = stack.bounds.inset(stack.style.padding);
    let mut prev: Option<Rect> = None;
    for &cid in &stack.children {
        let Some(child) = snapshot.node(cid) else {
            continue;
        };
        if !child.visible || child.bounds.is_empty() {
            continue;
        }
        if let Some(p) = prev {
            let gap = match direction {
                Direction::Vertical => Rect::from_corners(
                    vec2(content.left(), p.bottom()),
                    vec2(content.right(), child.bounds.top()),
                ),
                Direction::Horizontal => Rect::from_corners(
                    vec2(p.right(), content.top()),
                    vec2(child.bounds.left(), content.bottom()),
                ),
            };
            if !gap.is_empty() {
                canvas.fill_rect(gap, SPACING_COLOR);
            }
        }
        prev = Some(child.bounds);
    }
}

fn paint_node_label(
    canvas: &mut Canvas,
    font: &Font,
    snapshot: &DesignSnapshot,
    node: &SnapshotNode,
    scale: f32,
) {
    let mut text = format!(
        "{:.0} x {:.0}",
        node.bounds.width.round(),
        node.bounds.height.round()
    );
    let p = node.style.padding;
    if p != Insets::ZERO {
        text.push_str(&format!(
            "  pad {:.0} {:.0} {:.0} {:.0}",
            p.left, p.top, p.right, p.bottom
        ));
    }
    if let Layout::Stack { spacing, .. } = node.style.layout
        && node.children.len() > 1
    {
        let mut visible_children = node
            .children
            .iter()
            .filter_map(|cid| snapshot.node(*cid))
            .filter(|c| c.visible);
        if let (Some(a), Some(b)) = (visible_children.next(), visible_children.next()) {
            let gap = match node.style.layout {
                Layout::Stack {
                    direction: Direction::Vertical,
                    ..
                } => (b.bounds.top() - a.bounds.bottom()).max(0.0),
                _ => (b.bounds.left() - a.bounds.right()).max(0.0),
            };
            text.push_str(&format!("  gap {:.0}", gap.max(spacing)));
        }
    }

    let tl = font.layout(&text, 11.5);
    let margin = vec2(6.0, 4.0);
    let corner = vec2(node.bounds.left(), node.bounds.bottom() + 2.0);
    let back = Rect::from_min_size(corner, tl.size + margin * 2.0);
    canvas.rounded_rect(back, 3.0, LABEL_BG);
    canvas.draw_text(font, &tl, corner + margin, 11.5, scale, Color::WHITE);
}

fn apply_rect_to_style(
    style: &mut Style,
    before_rect: Rect,
    after_rect: Rect,
    is_resize: bool,
    min_size: f32,
) {
    let min_size = min_size.max(1.0);
    let fill_h = matches!(style.fill, Fill::Horizontal | Fill::Both);
    let fill_v = matches!(style.fill, Fill::Vertical | Fill::Both);
    let mut pivot = style.pivot.unwrap_or(style.anchor).factor();
    if fill_h {
        pivot.x = 0.0;
    }
    if fill_v {
        pivot.y = 0.0;
    }
    let mut next_size = before_rect.size();

    if is_resize {
        if !fill_h {
            next_size.x = after_rect.width.max(min_size);
            style.size.x = next_size.x;
        }
        if !fill_v {
            next_size.y = after_rect.height.max(min_size);
            style.size.y = next_size.y;
        }
    }

    let delta_origin = after_rect.min() - before_rect.min();
    let delta_size = next_size - before_rect.size();
    style.position += delta_origin + delta_size * pivot;
}
