//! A tab of terminals: panes side by side and one above another in a [`SplitTree`], the pane with the keyboard framed in
//! the accent colour, the divider between two panes dragged to give one more room, one pane zoomed to fill the tab, panes
//! swapped, and the keyboard moved to the pane next to the one that has it. This is the Rust counterpart of the C#
//! `TerminalTab`'s tree and the splitting of `TerminalPanel`.
//!
//! Every pane is a [`TerminalWidget`] and takes its size from the room the tree gives it, as a pane does anywhere.
//! Keys, text, pastes and composition go to the active pane. A press makes the pane under it the active one, the drag
//! that started in a pane stays with it, and the wheel goes to the pane the pointer is over. A pane that is hidden by
//! a zoom keeps running at its own size.
//!
//! Splits and closings slide open and shut unless [`TerminalSplits::set_animated`] says not. The shell of a pane that
//! slid in is the host's to start once the slide is over ([`ACTION_PANES_SETTLED`]), so it doesn't start at a width
//! of nothing and resize all the way to its place.

use glam::Vec2;
use horizon_core::Rect;
use horizon_input::{Event, InputEvent, Modifiers, Phase};
use horizon_terminal::split_tree::{NodeId, SplitDirection, SplitOrientation, SplitTree};

use super::TerminalWidget;
use crate::accessibility::{AccessNode, Role};
use crate::widget::Cursor;
use crate::{Action, EventCtx, Paint, Widget};

/// The least a pane gets across a split, in logical pixels.
pub const MIN_PANE: f32 = 48.0;
/// The room between two panes, where the edge is dragged.
pub const DIVIDER: f32 = 1.0;
/// How long a pane takes to slide open or shut.
pub const SLIDE_SECONDS: f32 = 0.15;

/// Action emitted when the panes changed: one was added or removed, the keyboard moved, the zoom changed.
pub const ACTION_PANES: &str = "terminal.panes";
/// Action emitted when the last pane was closed, which is the end of the tab.
pub const ACTION_PANES_CLOSED: &str = "terminal.panes_closed";
/// Action emitted when a pane finished sliding in, which is when its shell is started.
pub const ACTION_PANES_SETTLED: &str = "terminal.panes_settled";

/// How far a pointer may be from a divider and still have it.
const GRAB: f32 = 3.0;

/// A split sliding open or a pane sliding shut.
struct Slide {
    split: NodeId,
    from: f32,
    to: f32,
    elapsed: f32,
    /// The pane that goes when the slide is over, `None` for one that came in.
    closing: Option<NodeId>,
}

/// What [`TerminalSplits::close_pane`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    /// There is no such pane, or it is closing already.
    Nothing,
    /// The pane is going, sliding shut or gone.
    Pane,
    /// It was the last pane, which is the end of the tab (the host drops the widget on [`ACTION_PANES_CLOSED`]).
    Tab,
}

/// A tab of terminal panes.
pub struct TerminalSplits {
    tree: SplitTree<TerminalWidget>,
    active: Option<NodeId>,
    zoomed: Option<NodeId>,
    /// The pane a drag started in, which has the pointer until it lets go.
    captured: Option<NodeId>,
    /// The split whose divider is being dragged.
    dragging: Option<NodeId>,
    /// The pane that was told it has the keyboard.
    told: Option<NodeId>,
    slides: Vec<Slide>,
    closing: Vec<NodeId>,
    pending: Vec<&'static str>,
    animated: bool,
    gap: f32,
    least: f32,
}

impl TerminalSplits {
    /// A tab with one pane.
    #[must_use]
    pub fn new(first: TerminalWidget) -> Self {
        let mut tree = SplitTree::default();
        let active = tree.add(first);
        Self {
            tree,
            active,
            zoomed: None,
            captured: None,
            dragging: None,
            told: None,
            slides: Vec::new(),
            closing: Vec::new(),
            pending: Vec::new(),
            animated: true,
            gap: DIVIDER,
            least: MIN_PANE,
        }
    }

    /// Whether splits and closings slide, which they do unless this says not.
    pub fn set_animated(&mut self, animated: bool) {
        self.animated = animated;
    }

    /// Sets the room between panes and the least a pane gets across a split.
    pub fn set_metrics(&mut self, gap: f32, least: f32) {
        self.gap = gap.max(0.0);
        self.least = least.max(0.0);
    }

    /* Panes */

    /// How many panes there are.
    #[must_use]
    pub fn pane_count(&self) -> usize {
        self.tree.count()
    }

    /// Every pane, in the tree's order (left to right, top to bottom).
    #[must_use]
    pub fn panes(&self) -> Vec<NodeId> {
        self.tree.leaves()
    }

    /// The pane with the keyboard.
    #[must_use]
    pub fn active(&self) -> Option<NodeId> {
        self.active
    }

    /// The pane that fills the tab, if one does.
    #[must_use]
    pub fn zoomed(&self) -> Option<NodeId> {
        self.zoomed
    }

    #[must_use]
    pub fn pane(&self, id: NodeId) -> Option<&TerminalWidget> {
        self.tree.content(id)
    }

    pub fn pane_mut(&mut self, id: NodeId) -> Option<&mut TerminalWidget> {
        self.tree.content_mut(id)
    }

    /// The pane with the keyboard.
    #[must_use]
    pub fn active_pane(&self) -> Option<&TerminalWidget> {
        self.active.and_then(|id| self.tree.content(id))
    }

    pub fn active_pane_mut(&mut self) -> Option<&mut TerminalWidget> {
        let id = self.active?;
        self.tree.content_mut(id)
    }

    /// Where a pane is as of the last layout.
    #[must_use]
    pub fn pane_bounds(&self, id: NodeId) -> Rect {
        self.tree.bounds(id)
    }

    /// The panes whose program ended (the bar says so), for a host that closes them on [`ACTION_EXIT`](super::ACTION_EXIT).
    #[must_use]
    pub fn ended_panes(&self) -> Vec<NodeId> {
        self.tree
            .leaves()
            .into_iter()
            .filter(|id| {
                self.tree
                    .content(*id)
                    .is_some_and(|p| p.ended_with().is_some())
            })
            .collect()
    }

    /// Whether a split or a closing is still sliding.
    #[must_use]
    pub fn sliding(&self) -> bool {
        !self.slides.is_empty()
    }

    /// The tree, to read where things are.
    #[must_use]
    pub fn tree(&self) -> &SplitTree<TerminalWidget> {
        &self.tree
    }

    /// Gives a pane the keyboard.
    pub fn focus_pane(&mut self, id: NodeId) {
        if self.tree.is_leaf(id) && !self.closing.contains(&id) && self.active != Some(id) {
            self.active = Some(id);
            self.pending.push(ACTION_PANES);
        }
    }

    /// Moves the keyboard to the pane next to the active one in a direction, false when there is none that way.
    pub fn focus_neighbour(&mut self, direction: SplitDirection) -> bool {
        let Some(next) = self
            .active
            .and_then(|id| self.tree.neighbour(id, direction))
            .filter(|id| !self.closing.contains(id))
        else {
            return false;
        };
        self.focus_pane(next);
        true
    }

    /* Splitting */

    /// Splits the active pane, `pane` going on its right (`Horizontal`) or under it (`Vertical`) and getting the
    /// keyboard. A split while a pane is zoomed brings the whole tab back first.
    pub fn split(&mut self, orientation: SplitOrientation, pane: TerminalWidget) -> Option<NodeId> {
        let leaf = self.active?;
        self.zoomed = None;
        let share = if self.animated { 0.0 } else { 0.5 };
        let added = self.tree.split(leaf, orientation, pane, false, share)?;
        if self.animated
            && let Some(split) = self.tree.parent(added)
        {
            self.tree.set_animating(split, true);
            self.slides.push(Slide {
                split,
                from: self.tree.ratio(split),
                to: 0.5,
                elapsed: 0.0,
                closing: None,
            });
        } else {
            self.pending.push(ACTION_PANES_SETTLED);
        }
        self.active = Some(added);
        self.pending.push(ACTION_PANES);
        Some(added)
    }

    /// [`split`](Self::split) with the pane made by the caller, handed the folder the active pane's shell said it is
    /// in when that folder is here (a shell in WSL says a path of its own sort), so the new pane starts where the
    /// one split is.
    pub fn split_here(
        &mut self,
        orientation: SplitOrientation,
        make: impl FnOnce(Option<&str>) -> TerminalWidget,
    ) -> Option<NodeId> {
        let folder = self
            .active_pane()
            .and_then(TerminalWidget::working_directory)
            .filter(|folder| std::path::Path::new(folder).is_dir());
        let pane = make(folder.as_deref());
        self.split(orientation, pane)
    }

    /// Closes a pane (the active one when none is given), its program ended, the room going to its neighbour. The
    /// last pane closes the tab.
    pub fn close_pane(&mut self, id: Option<NodeId>) -> Closed {
        let Some(leaf) = id.or(self.active) else {
            return Closed::Nothing;
        };
        if !self.tree.is_leaf(leaf) || self.closing.contains(&leaf) {
            return Closed::Nothing;
        }
        if let Some(pane) = self.tree.content_mut(leaf) {
            pane.close_transport();
        }
        if self.tree.count() - self.closing.len() <= 1 {
            self.pending.push(ACTION_PANES_CLOSED);
            return Closed::Tab;
        }
        let Some(split) = self.tree.parent(leaf) else {
            return Closed::Nothing;
        };
        let Some((first, second)) = self.tree.children(split) else {
            return Closed::Nothing;
        };
        let first_goes = first == leaf;
        let sibling = if first_goes { second } else { first };

        // The keyboard goes to the nearest pane on the other side before this one is gone
        if self.active == Some(leaf) {
            self.active = self
                .tree
                .leaves_under(sibling)
                .into_iter()
                .rev()
                .find(|id| !self.closing.contains(id));
        }
        if self.zoomed == Some(leaf) {
            self.zoomed = None;
        }
        if self.captured == Some(leaf) {
            self.captured = None;
        }
        self.pending.push(ACTION_PANES);

        if !self.animated {
            self.drop_pane(leaf);
            return Closed::Pane;
        }
        self.closing.push(leaf);
        self.tree.set_animating(split, true);
        self.slides.push(Slide {
            split,
            from: self.tree.ratio(split),
            to: if first_goes { 0.0 } else { 1.0 },
            elapsed: 0.0,
            closing: Some(leaf),
        });
        Closed::Pane
    }

    fn drop_pane(&mut self, leaf: NodeId) {
        self.closing.retain(|id| *id != leaf);
        drop(self.tree.remove(leaf));
        if self.told == Some(leaf) {
            self.told = None;
        }
        if self.tree.is_empty() {
            self.active = None;
            self.pending.push(ACTION_PANES_CLOSED);
            return;
        }
        if self
            .active
            .is_none_or(|id| id == leaf || !self.tree.is_leaf(id))
        {
            self.active = self
                .tree
                .leaves()
                .into_iter()
                .rev()
                .find(|id| !self.closing.contains(id));
        }
        self.pending.push(ACTION_PANES);
    }

    /* Swapping and zooming */

    /// Swaps two panes, each taking the other's place, the keyboard staying with the pane it was with.
    pub fn swap_panes(&mut self, a: NodeId, b: NodeId) {
        if a == b || !self.tree.is_leaf(a) || !self.tree.is_leaf(b) {
            return;
        }
        self.tree.swap(a, b);
        let follow = |slot: &mut Option<NodeId>| {
            if *slot == Some(a) {
                *slot = Some(b);
            } else if *slot == Some(b) {
                *slot = Some(a);
            }
        };
        follow(&mut self.active);
        follow(&mut self.zoomed);
        follow(&mut self.captured);
        follow(&mut self.told);
        self.pending.push(ACTION_PANES);
    }

    /// Swaps the active pane with the one next to it in a direction, false when there is none that way.
    pub fn swap_neighbour(&mut self, direction: SplitDirection) -> bool {
        let Some(active) = self.active else {
            return false;
        };
        let Some(other) = self
            .tree
            .neighbour(active, direction)
            .filter(|id| !self.closing.contains(id))
        else {
            return false;
        };
        self.swap_panes(active, other);
        true
    }

    /// Makes the active pane fill the tab, or gives the tab back to the panes.
    pub fn toggle_zoom(&mut self) {
        self.zoomed = match self.zoomed {
            Some(_) => None,
            None if self.tree.count() > 1 => self.active,
            None => None,
        };
        self.pending.push(ACTION_PANES);
    }

    /* Where things are */

    fn layout(&mut self, bounds: Rect) {
        self.tree.layout(bounds, self.gap, self.least);
    }

    /// Where a pane is drawn: the whole tab if it is zoomed.
    fn shown_bounds(&self, id: NodeId, whole: Rect) -> Rect {
        if self.zoomed == Some(id) {
            whole
        } else {
            self.tree.bounds(id)
        }
    }

    fn visible(&self, id: NodeId) -> bool {
        self.zoomed.is_none_or(|z| z == id)
    }

    fn pane_at(&self, point: Vec2, whole: Rect) -> Option<NodeId> {
        if let Some(zoomed) = self.zoomed {
            return whole.contains(point).then_some(zoomed);
        }
        self.tree
            .leaves()
            .into_iter()
            .find(|id| !self.closing.contains(id) && self.tree.bounds(*id).contains(point))
    }

    /// The split whose divider is at a point.
    fn divider_at(&self, point: Vec2) -> Option<NodeId> {
        if self.zoomed.is_some() || self.gap <= 0.0 {
            return None;
        }
        let mut stack: Vec<NodeId> = self.tree.root().into_iter().collect();
        while let Some(node) = stack.pop() {
            let Some((first, second)) = self.tree.children(node) else {
                continue;
            };
            stack.push(first);
            stack.push(second);
            if self.tree.animating(node) {
                continue;
            }
            let (a, b, whole) = (
                self.tree.bounds(first),
                self.tree.bounds(second),
                self.tree.bounds(node),
            );
            let line = if self.tree.orientation(node) == Some(SplitOrientation::Horizontal) {
                Rect::new(
                    a.right() - GRAB,
                    whole.y,
                    b.x - a.right() + 2.0 * GRAB,
                    whole.height,
                )
            } else {
                Rect::new(
                    whole.x,
                    a.bottom() - GRAB,
                    whole.width,
                    b.y - a.bottom() + 2.0 * GRAB,
                )
            };
            if line.contains(point) {
                return Some(node);
            }
        }
        None
    }

    fn drag_divider(&mut self, split: NodeId, point: Vec2) {
        let whole = self.tree.bounds(split);
        let across = self.tree.orientation(split) == Some(SplitOrientation::Horizontal);
        let (start, length, at) = if across {
            (whole.x, whole.width, point.x)
        } else {
            (whole.y, whole.height, point.y)
        };
        let room = (length - self.gap).max(1.0);
        self.tree.set_ratio(
            split,
            ((at - start - self.gap * 0.5) / room).clamp(0.0, 1.0),
        );
    }

    /* Contexts */

    fn child_ctx(&self, parent: &EventCtx, bounds: Rect, focused: bool, point: Vec2) -> EventCtx {
        EventCtx::new(
            bounds,
            parent.viewport,
            focused,
            bounds.contains(point),
            parent.pressed,
            parent.enabled,
            parent.font.clone(),
        )
    }

    /// What a pane said while it handled something, passed up. Whether it took the event.
    fn merge(&mut self, id: NodeId, parent: &mut EventCtx, child: &mut EventCtx) -> bool {
        for action in child.take_actions() {
            parent.emit(action);
        }
        if child.wants_focus() {
            if self.active != Some(id) {
                self.active = Some(id);
                self.pending.push(ACTION_PANES);
            }
            parent.focus();
        }
        match child.capture_request() {
            Some(true) => {
                self.captured = Some(id);
                parent.capture();
            }
            Some(false) => {
                if self.captured == Some(id) {
                    self.captured = None;
                }
                parent.release();
            }
            None => {}
        }
        if child.needs_relayout() {
            parent.relayout();
        } else if child.needs_redraw() {
            parent.redraw();
        }
        if let Some(seconds) = child.redraw_after_seconds() {
            parent.redraw_after(seconds);
        }
        if let Some(text) = child.take_clipboard() {
            parent.copy_text(text);
        }
        if let Some(area) = child.take_ime_area() {
            parent.set_ime_area(area);
        }
        child.consumed()
    }

    /// Hands an event to a pane. Whether it took it.
    fn send(&mut self, ctx: &mut EventCtx, id: NodeId, event: &Event, focused: bool) -> bool {
        let bounds = self.shown_bounds(id, ctx.bounds);
        let mut child = self.child_ctx(ctx, bounds, focused, event.mouse);
        let Some(pane) = self.tree.content_mut(id) else {
            return false;
        };
        pane.event(&mut child, event);
        self.merge(id, ctx, &mut child)
    }

    /// Tells the pane that has the keyboard so, and the one that had it that it doesn't.
    fn sync_focus(&mut self, ctx: &mut EventCtx) {
        let wanted = if ctx.focused { self.active } else { None };
        if self.told == wanted {
            return;
        }
        let was = self.told;
        self.told = wanted;
        for (id, has) in [(was, false), (wanted, true)] {
            let Some(id) = id else {
                continue;
            };
            let event = Event {
                time: 0.0,
                event: InputEvent::Focus(has),
                modifiers: Modifiers::default(),
                mouse: Vec2::ZERO,
            };
            self.send(ctx, id, &event, has);
        }
        ctx.redraw();
    }

    fn flush(&mut self, ctx: &mut EventCtx) {
        for action in std::mem::take(&mut self.pending) {
            ctx.emit(Action::Custom(action.to_owned()));
        }
        if !self.slides.is_empty() {
            ctx.redraw();
        }
    }

    fn advance(&mut self, ctx: &mut EventCtx, dt: f32) {
        let mut finished = Vec::new();
        for (index, slide) in self.slides.iter_mut().enumerate() {
            slide.elapsed += dt;
            let t = (slide.elapsed / SLIDE_SECONDS).clamp(0.0, 1.0);
            // A pane slides in slowing down and out speeding up
            let eased = if slide.closing.is_some() {
                t * t * t
            } else {
                1.0 - (1.0 - t).powi(3)
            };
            self.tree
                .set_ratio(slide.split, slide.from + (slide.to - slide.from) * eased);
            if t >= 1.0 {
                finished.push(index);
            }
        }
        for index in finished.into_iter().rev() {
            let slide = self.slides.remove(index);
            self.tree.set_animating(slide.split, false);
            match slide.closing {
                Some(leaf) => self.drop_pane(leaf),
                None => self.pending.push(ACTION_PANES_SETTLED),
            }
        }
        if !self.slides.is_empty() {
            ctx.redraw();
        }
    }
}

impl Widget for TerminalSplits {
    fn measure(&self, font: &horizon_graphics::Font, available: Vec2) -> Vec2 {
        self.tree
            .leaves()
            .first()
            .and_then(|id| self.tree.content(*id))
            .map_or(Vec2::ZERO, |pane| pane.measure(font, available))
    }

    fn focusable(&self) -> bool {
        true
    }

    fn accepts_text(&self) -> bool {
        true
    }

    /// Tab is the shell's, for its completion.
    fn wants_tab(&self) -> bool {
        true
    }

    /// Every pane scrolls itself.
    fn accepts_scroll(&self) -> bool {
        true
    }

    /// The panes that can be seen. The one with the keyboard is the chosen one.
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let panes = self.tree.leaves().into_iter().filter(|id| self.visible(*id));
        let nodes = panes.filter_map(|id| {
            let node = self.tree.content(id)?.access_node(self.shown_bounds(id, bounds))?;
            Some(node.selected(self.active == Some(id)))
        });
        Some(AccessNode::new(Role::Group, "", bounds).with_children(nodes))
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if let Some(split) = self.dragging.or_else(|| self.divider_at(point)) {
            return Some(
                if self.tree.orientation(split) == Some(SplitOrientation::Horizontal) {
                    Cursor::ResizeHorizontal
                } else {
                    Cursor::ResizeVertical
                },
            );
        }
        let id = self.pane_at(point, bounds)?;
        self.tree
            .content(id)?
            .cursor(self.shown_bounds(id, bounds), point)
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled || self.tree.is_empty() {
            return;
        }
        self.layout(ctx.bounds);
        self.sync_focus(ctx);

        match &event.event {
            InputEvent::Pointer(pointer) => {
                let point = pointer.position;
                match pointer.phase {
                    Phase::Down => {
                        if let Some(split) = self.divider_at(point) {
                            self.dragging = Some(split);
                            ctx.capture();
                            ctx.consume();
                            return;
                        }
                        if let Some(id) = self.pane_at(point, ctx.bounds) {
                            if self.active != Some(id) {
                                self.active = Some(id);
                                self.pending.push(ACTION_PANES);
                            }
                            ctx.focus();
                            if self.send(ctx, id, event, true) {
                                ctx.consume();
                            }
                        }
                    }
                    Phase::Move | Phase::Up | Phase::Cancel => {
                        if let Some(split) = self.dragging {
                            if pointer.phase == Phase::Move {
                                self.drag_divider(split, point);
                            } else {
                                self.dragging = None;
                                ctx.release();
                            }
                            self.layout(ctx.bounds);
                            ctx.redraw();
                            ctx.consume();
                            return;
                        }
                        let target = self
                            .captured
                            .filter(|id| self.tree.is_leaf(*id))
                            .or_else(|| self.pane_at(point, ctx.bounds));
                        if let Some(id) = target {
                            let focused = ctx.focused && self.active == Some(id);
                            if self.send(ctx, id, event, focused) {
                                ctx.consume();
                            }
                        }
                        // The other panes have no pointer any more.
                        for id in self.tree.leaves() {
                            if target != Some(id)
                                && let Some(pane) = self.tree.content_mut(id)
                                && pane.point_at_blocks(Rect::ZERO, None)
                            {
                                ctx.redraw();
                            }
                        }
                    }
                }
            }
            InputEvent::Scroll(_) => {
                let target = self.pane_at(event.mouse, ctx.bounds).or(self.active);
                if let Some(id) = target {
                    let focused = ctx.focused && self.active == Some(id);
                    if self.send(ctx, id, event, focused) {
                        ctx.consume();
                    }
                }
            }
            InputEvent::Key { .. }
            | InputEvent::Text(_)
            | InputEvent::Composition { .. }
            | InputEvent::Paste(_) => {
                if let Some(id) = self.active
                    && self.send(ctx, id, event, ctx.focused)
                {
                    ctx.consume();
                }
            }
            // The keyboard moving is told to the panes by the focus the widget has, not by this event
            _ => {}
        }
        self.flush(ctx);
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.tree.is_empty() {
            return;
        }
        let dt = if dt.is_finite() {
            dt.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.advance(ctx, dt);
        self.layout(ctx.bounds);
        self.sync_focus(ctx);

        let whole = ctx.bounds;
        for id in self.tree.leaves() {
            let bounds = self.shown_bounds(id, whole);
            let focused = ctx.focused && self.active == Some(id);
            let mut child = self.child_ctx(ctx, bounds, focused, Vec2::new(f32::NAN, f32::NAN));
            let Some(pane) = self.tree.content_mut(id) else {
                continue;
            };
            pane.tick(&mut child, dt);
            self.merge(id, ctx, &mut child);
        }
        self.flush(ctx);
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let whole = ctx.bounds;
        if whole.is_empty() {
            return;
        }
        let panes = self.tree.leaves();
        let shared = panes.len() > 1 && self.zoomed.is_none();
        for id in &panes {
            if !self.visible(*id) {
                continue;
            }
            let bounds = self.shown_bounds(*id, whole);
            if bounds.is_empty() {
                continue;
            }
            let Some(pane) = self.tree.content(*id) else {
                continue;
            };
            let active = self.active == Some(*id);
            let mut inner = Paint {
                canvas: &mut *ctx.canvas,
                font: ctx.font,
                theme: ctx.theme,
                bounds,
                viewport: ctx.viewport,
                scale: ctx.scale,
                focused: ctx.focused && active,
                hovered: ctx.hovered,
                pressed: ctx.pressed,
                enabled: ctx.enabled,
            };
            pane.paint(&mut inner);
        }
        if shared && self.gap > 0.0 {
            let mut stack: Vec<NodeId> = self.tree.root().into_iter().collect();
            while let Some(node) = stack.pop() {
                let Some((first, second)) = self.tree.children(node) else {
                    continue;
                };
                stack.push(first);
                stack.push(second);
                let (a, b, area) = (
                    self.tree.bounds(first),
                    self.tree.bounds(second),
                    self.tree.bounds(node),
                );
                let line = if self.tree.orientation(node) == Some(SplitOrientation::Horizontal) {
                    Rect::new(a.right(), area.y, (b.x - a.right()).max(0.0), area.height)
                } else {
                    Rect::new(area.x, a.bottom(), area.width, (b.y - a.bottom()).max(0.0))
                };
                ctx.canvas.fill_rect(line, ctx.theme.line());
            }
        }
    }
}

impl TerminalSplits {
    /// Borrow an existing live tree for Session::capture and Session::matches.
    pub fn session_view<'a>(
        &'a self,
        renamed: Option<&'a str>,
    ) -> horizon_terminal::sessions::TabView<'a, TerminalWidget> {
        horizon_terminal::sessions::TabView {
            renamed,
            tree: &self.tree,
        }
    }

    /// Restore the split geometry and pane metadata only. A host attaches
    /// transports after layout, so even a saved profile cannot launch a command.
    pub fn from_plan(
        plan: &horizon_terminal::sessions::SplitPlan,
        profiles: &horizon_terminal::profiles::ProfileSet,
        columns: usize,
        rows: usize,
    ) -> Self {
        use horizon_terminal::sessions::SplitPlan;
        let pane = |mut node: &SplitPlan| {
            while let SplitPlan::Split { first, .. } = node {
                node = first;
            }
            let SplitPlan::Pane(record) = node else {
                unreachable!()
            };
            let profile = record
                .profile
                .as_deref()
                .and_then(|id| profiles.profile_called(id))
                .or_else(|| profiles.usual());
            let mut widget = TerminalWidget::new(columns, rows);
            widget.set_profile(profile, record.folder.as_deref());
            widget.set_pane_name(record.name.clone());
            widget
        };
        let mut tab = Self::new(pane(plan));
        let mut pending = vec![(tab.tree.root().expect("new tab has a pane"), plan)];
        while let Some((id, node)) = pending.pop() {
            if let SplitPlan::Split {
                orientation,
                ratio,
                first,
                second,
            } = node
            {
                let right = tab
                    .tree
                    .split(
                        id,
                        *orientation,
                        pane(second),
                        false,
                        1. - ratio.clamp(0.05, 0.95),
                    )
                    .expect("each plan node splits a leaf once");
                pending.push((right, second.as_ref()));
                pending.push((id, first.as_ref()));
            }
        }
        tab
    }
}
