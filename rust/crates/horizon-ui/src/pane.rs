//! A control that stands inside another one and still has everything a [`Ui`] does for it.
//!
//! The window of an editor is often one control that draws its middle itself, a scene with handles over it, and has a
//! tree, a list of values and a dock around that. Each of these is a [`UiPane`], a control with a `Ui` of its own, so
//! focus, menus, help, the wheel, Tab and the clipboard work in it as they do in a window. What a pane draws is kept and
//! drawn again only when something in it changed, so a movement of the pointer over the scene costs nothing for the rest.
//!
//! [`Panes`] gives what happens in the host to the pane that it is for.
//!
//! ```ignore
//! // in the host, `self.tree: UiPane<View<TreeModel>>`, `self.values: UiPane<View<ValuesModel>>`, `self.panes: Panes`
//! fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
//!     if self.panes.event(ctx, event, &mut [&mut *self.tree, &mut *self.values]).is_some() {
//!         return; // a pane had it
//!     }
//!     // what the host does itself
//! }
//! ```

use std::cell::{Cell, Ref, RefCell};
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};
use std::time::{Duration, Instant};

use glam::Vec2;
use horizon_core::{Origin, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, InputState, Key, MouseButton, Phase};
use horizon_layout::Style;

use crate::accessibility::AccessNode;
use crate::compositor::OFFSCREEN;
use crate::widget::take_paint_wake;
use crate::{Action, Appearance, Cursor, EventCtx, Paint, Theme, Ui, Widget, WidgetId};

/// A pane whose control is a `W`. It is a [`Pane`] otherwise.
pub struct UiPane<W> {
    pane: Pane,
    of: PhantomData<fn() -> W>,
}

impl<W: Widget> UiPane<W> {
    pub fn new(control: W) -> Self {
        Self { pane: Pane::new(control), of: PhantomData }
    }

    /// The control.
    pub fn get(&self) -> Ref<'_, W> {
        Ref::map(self.pane.inside.borrow(), |inside| inside.ui.get(self.pane.root).expect("a pane keeps its control"))
    }

    /// The control, to change it. It is drawn again.
    pub fn get_mut(&mut self) -> &mut W {
        let ui = &mut self.pane.inside.get_mut().ui;
        ui.invalidate();
        ui.get_mut(self.pane.root).expect("a pane keeps its control")
    }
}

impl<W: Widget + Default> Default for UiPane<W> {
    fn default() -> Self {
        Self::new(W::default())
    }
}

impl<W> Deref for UiPane<W> {
    type Target = Pane;

    fn deref(&self) -> &Pane {
        &self.pane
    }
}

impl<W> DerefMut for UiPane<W> {
    fn deref_mut(&mut self) -> &mut Pane {
        &mut self.pane
    }
}

/// A `Ui` with one control, somewhere inside another control. See the [module](self).
pub struct Pane {
    inside: RefCell<Inside>,
    root: WidgetId,
    area: Cell<Rect>,
    is_shown: bool,
}

struct Inside {
    ui: Ui,
    input: InputState,
    kept: Option<Kept>,
    /// When something in it looks different without having said so, as a caret that blinks.
    wakes: Option<Instant>,
    is_due: bool,
    /// The keys that something in it took and that are still down.
    down: Vec<Key>,
    times_drawn: u64,
}

/// What the pane drew, and everything that it depends on.
struct Kept {
    canvas: Canvas,
    of: Seen,
    /// When a control wanted to be drawn again, for something it waits for.
    wakes: Option<Instant>,
}

#[derive(Clone, Debug, PartialEq)]
struct Seen {
    generation: u64,
    hovered: Option<WidgetId>,
    focused: Option<WidgetId>,
    captured: Option<WidgetId>,
    is_elsewhere: bool,
    theme: Theme,
    font: usize,
    appearance: Appearance,
    area: Rect,
    viewport: Rect,
    clip: Option<Rect>,
    scale: u32,
    headroom: u32,
    glyphs: u64,
}

fn seconds_until(at: Instant) -> f32 {
    at.saturating_duration_since(Instant::now()).as_secs_f32()
}

fn in_seconds(seconds: f32) -> Instant {
    Instant::now() + Duration::from_secs_f32(seconds.clamp(0.0, 3600.0))
}

impl Inside {
    fn seen(&self, area: Rect, clip: Option<Rect>, scale: f32) -> Seen {
        Seen {
            generation: self.ui.generation(),
            hovered: self.ui.hovered(),
            focused: self.ui.focused(),
            captured: self.ui.captured(),
            is_elsewhere: self.ui.keyboard_elsewhere(),
            theme: self.ui.theme,
            font: self.ui.font.id(),
            appearance: self.ui.appearance(),
            area,
            viewport: self.ui.viewport(),
            clip,
            scale: scale.to_bits(),
            headroom: horizon_graphics::UiHdr::effective_headroom().to_bits(),
            glyphs: Font::atlas_generation(),
        }
    }

    /// Puts the control where it belongs in a window of this size.
    fn lay(&mut self, root: WidgetId, area: Rect, viewport: Rect) {
        let style = Style {
            size: area.size(),
            min: area.size(),
            max: area.size(),
            position: area.min() - viewport.min(),
            anchor: Origin::TopLeft,
            ..Style::default()
        };
        if self.ui.style(root).is_some_and(|now| *now != style) {
            self.ui.set_style(root, style);
        }
        self.ui.prepare_layout(viewport);
    }
}

impl Pane {
    pub fn new(control: impl Widget) -> Self {
        let mut ui = Ui::new();
        // Past its last stop the keyboard goes on in the next pane.
        ui.navigator_mut().wrap = false;
        ui.set_keyboard_elsewhere(true);
        let root = ui.add(control);
        let inside = Inside {
            ui,
            input: InputState::default(),
            kept: None,
            wakes: None,
            is_due: false,
            down: Vec::new(),
            times_drawn: 0,
        };
        Self { inside: RefCell::new(inside), root, area: Cell::new(Rect::ZERO), is_shown: true }
    }

    /// The `Ui` of the pane, for the font of one control or a second one beside the first.
    pub fn ui(&mut self) -> &mut Ui {
        &mut self.inside.get_mut().ui
    }

    /// Where the pane is, in the units and from the corner of the host's window.
    pub fn place(&self, area: Rect) {
        self.area.set(area);
    }

    pub fn area(&self) -> Rect {
        self.area.get()
    }

    /// A pane that isn't shown gets no events and keeps no drawing. What it knows stays.
    pub fn show(&mut self, is_shown: bool) {
        if self.is_shown == is_shown {
            return;
        }
        self.is_shown = is_shown;
        let inside = self.inside.get_mut();
        inside.kept = None;
        if !is_shown {
            inside.ui.cancel_capture();
        }
    }

    pub fn is_shown(&self) -> bool {
        self.is_shown && !self.area.get().is_empty()
    }

    /// How often what is in it was drawn, and not only shown again. For tests and for a profiler.
    pub fn times_drawn(&self) -> u64 {
        self.inside.borrow().times_drawn
    }

    /// What the control said since the last time.
    pub fn take_actions(&mut self) -> Vec<Action> {
        self.inside.get_mut().ui.drain_actions().map(|(_, action)| action).collect()
    }

    /// Whether the pointer is over something in it, also over a menu that reaches out of it.
    pub fn covers(&self, point: Vec2) -> bool {
        self.is_shown() && (self.area.get().contains(point) || self.inside.borrow().ui.hit_test(point).is_some())
    }

    /// Whether a menu or a list of it is open over the others.
    pub fn has_overlay(&self) -> bool {
        self.is_shown() && self.inside.borrow().ui.has_open_overlay()
    }

    /// Whether it has the pointer until that is let go.
    pub fn has_pointer(&self) -> bool {
        self.is_shown() && self.inside.borrow().ui.captured().is_some()
    }

    /// Whether something is typed into it now.
    pub fn accepts_text(&self) -> bool {
        self.is_shown() && self.inside.borrow().ui.ime_enabled()
    }

    fn has_keyboard(&self) -> bool {
        !self.inside.borrow().ui.keyboard_elsewhere()
    }

    /// The host's theme, for a control that lays itself out by it.
    pub fn theme_changed(&mut self, theme: &Theme) {
        self.inside.get_mut().ui.follow(theme, Appearance::current());
    }

    pub fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        self.inside.get_mut().ui.set_scales(ui_scale, display_scale);
    }

    /// Lets time pass in it.
    pub fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if !self.is_shown() {
            return;
        }
        let inside = self.inside.get_mut();
        if inside.wakes.is_some_and(|at| Instant::now() >= at) {
            inside.is_due = true;
            ctx.redraw();
        }
        self.run(ctx, dt);
        let inside = self.inside.get_mut();
        inside.wakes = inside.ui.redraw_after_seconds().map(in_seconds);
    }

    /// Gives it an event. Says whether something in it took it.
    pub fn event(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        if !self.is_shown() {
            return false;
        }
        let input = &mut self.inside.get_mut().input;
        input.mouse = event.mouse;
        input.modifiers = event.modifiers;
        input.push_at(event.time, event.event.clone());
        self.run(ctx, 0.0);
        let Inside { ui, input, down, .. } = self.inside.get_mut();
        input.end_frame();
        match &event.event {
            InputEvent::Key { key, down: true, repeat } => {
                if ui.used_keys().contains(key) && !down.contains(key) {
                    down.push(*key);
                }
                // A repeat is of who had the press.
                down.contains(key) && (*repeat || ui.used_keys().contains(key))
            }
            InputEvent::Key { key, down: false, .. } => {
                let had = down.contains(key);
                down.retain(|other| other != key);
                had
            }
            InputEvent::Pointer(pointer) if pointer.phase == Phase::Down => !ui.used_buttons().is_empty(),
            InputEvent::Text(_) | InputEvent::Paste(_) | InputEvent::Composition { .. } => ui.ime_enabled(),
            // The host wants to know them too.
            InputEvent::Modifiers(_) => false,
            _ => true,
        }
    }

    /// The pointer went somewhere else.
    fn leave(&mut self, ctx: &mut EventCtx) {
        self.inside.get_mut().input.mouse = OFFSCREEN;
        self.run(ctx, 0.0);
    }

    /// Whether it is the one that keys go to. The control hears of it.
    fn hold_keyboard(&mut self, ctx: &mut EventCtx, has: bool) {
        if self.has_keyboard() == has {
            return;
        }
        let root = self.root;
        let inside = self.inside.get_mut();
        if !has {
            // Before it goes, so that a name being typed is taken.
            inside.input.push_at(0.0, InputEvent::Focus(false));
            self.run(ctx, 0.0);
            let inside = self.inside.get_mut();
            inside.input.end_frame();
            inside.down.clear();
            inside.ui.set_keyboard_elsewhere(true);
            return;
        }
        inside.ui.set_keyboard_elsewhere(false);
        if inside.ui.focused().is_none() {
            inside.ui.set_keyboard_focus(Some(root));
        }
        inside.input.push_at(0.0, InputEvent::Focus(true));
        self.run(ctx, 0.0);
        self.inside.get_mut().input.end_frame();
    }

    fn run(&mut self, ctx: &mut EventCtx, dt: f32) {
        let (root, area) = (self.root, self.area.get());
        let inside = self.inside.get_mut();
        if inside.ui.font.id() != ctx.font.id() {
            inside.ui.font = ctx.font.clone();
        }
        inside.lay(root, area, ctx.viewport);
        let Inside { ui, input, .. } = inside;
        ui.begin_layout_tick();
        // Without the help of a `Ui` that stands alone, as the host's shows it.
        ui.update_prepared(input, ctx.viewport, dt);
        if let Some(text) = ui.take_clipboard() {
            ctx.copy_text(text);
        }
        if ui.needs_redraw() {
            ctx.redraw();
        }
        if ui.take_smooth_requested() {
            ctx.request_smooth();
        }
        if let Some(seconds) = ui.redraw_after_seconds() {
            ctx.redraw_after(seconds);
        }
        if let Some(caret) = ui.ime_area().filter(|_| !ui.keyboard_elsewhere()) {
            ctx.set_ime_area(caret);
        }
    }

    /// Draws it, or shows what it drew the last time.
    pub fn paint(&self, ctx: &mut Paint<'_>) {
        if !self.is_shown() {
            return;
        }
        // What the host waits for itself, which the `Ui` in here would take away.
        let outer = take_paint_wake();
        let mut inside = self.inside.borrow_mut();
        let inside = &mut *inside;
        inside.ui.follow(ctx.theme, Appearance::current());
        let area = self.area.get();
        inside.lay(self.root, area, ctx.viewport);
        let clip = ctx.canvas.clip();
        if !ctx.canvas.takes_copies() {
            // Turned, moved or as a mask, what was drawn elsewhere doesn't fit.
            inside.kept = None;
            inside.times_drawn += 1;
            inside.ui.draw(ctx.canvas, ctx.scale);
            let wakes = inside.ui.redraw_after_seconds();
            return wake(ctx, outer, wakes);
        }
        let seen = inside.seen(area, clip, ctx.scale);
        let is_fresh = !inside.is_due
            && !inside.ui.needs_redraw()
            && inside.kept.as_ref().is_some_and(|kept| {
                // Glass bends what is behind it by where the pointer is.
                let is_still = kept.canvas.glass_markers().is_empty();
                is_still && kept.of == seen && kept.wakes.is_none_or(|at| Instant::now() < at)
            });
        if !is_fresh {
            let mut canvas = inside.kept.take().map_or_else(Canvas::new, |kept| kept.canvas);
            canvas.clear();
            let before = inside.ui.redraw_after_seconds();
            let room = clip.unwrap_or(ctx.viewport);
            canvas.clipped(room, |canvas| inside.ui.draw(canvas, ctx.scale));
            // Drawing lays out, which can count as a change of its own.
            let of = inside.seen(area, clip, ctx.scale);
            let after = inside.ui.redraw_after_seconds();
            let wakes = after.filter(|_| after != before).map(in_seconds);
            inside.kept = Some(Kept { canvas, of, wakes });
            inside.is_due = false;
            inside.times_drawn += 1;
        }
        let kept = inside.kept.as_ref().expect("it was just drawn");
        ctx.canvas.append(&kept.canvas);
        let wakes = kept.wakes.map(seconds_until);
        wake(ctx, outer, wakes);
    }

    /// What the pointer looks like over it.
    pub fn cursor(&self) -> Cursor {
        self.inside.borrow().ui.cursor()
    }

    /// The help for what is under the pointer.
    pub fn tooltip_at(&self, point: Vec2) -> Option<String> {
        self.inside.borrow().ui.help_at(point)
    }

    /// What is in it, for a screen reader.
    pub fn access_nodes(&self) -> Vec<AccessNode> {
        if self.is_shown() { self.inside.borrow().ui.access_tree() } else { Vec::new() }
    }
}

/// Asks for the next drawing at the earlier of two times.
fn wake(ctx: &Paint<'_>, outer: Option<f32>, inner: Option<f32>) {
    for seconds in outer.into_iter().chain(inner) {
        ctx.redraw_after(seconds);
    }
}

/// Which of several panes the keys and the pointer go to. The panes are given with each call, always in the same order, the
/// one that lies on top of the others last.
#[derive(Debug, Default)]
pub struct Panes {
    keyboard: Option<usize>,
    over: Option<usize>,
    has_pointer: bool,
}

impl Panes {
    pub fn new() -> Self {
        Self::default()
    }

    /// The pane that keys go to. `None` is the host itself.
    pub fn keyboard(&self) -> Option<usize> {
        self.keyboard
    }

    /// The pane under the pointer.
    pub fn over(&self) -> Option<usize> {
        self.over
    }

    /// Whether one of them has the pointer until that is let go.
    pub fn has_pointer(&self) -> bool {
        self.has_pointer
    }

    /// The pointer is over something of the host that lies on top of the panes.
    pub fn leave(&mut self, ctx: &mut EventCtx, panes: &mut [&mut Pane]) {
        if let Some(before) = self.over.take()
            && let Some(pane) = panes.get_mut(before)
        {
            pane.leave(ctx);
        }
    }

    /// Gives the keyboard to a pane, or with `None` back to the host.
    pub fn go(&mut self, ctx: &mut EventCtx, to: Option<usize>, panes: &mut [&mut Pane]) {
        let to = to.filter(|at| panes.get(*at).is_some_and(|pane| pane.is_shown()));
        self.keyboard = to;
        self.share_keyboard(ctx, panes);
        if to.is_some() {
            ctx.focus();
        }
        ctx.redraw();
    }

    fn share_keyboard(&self, ctx: &mut EventCtx, panes: &mut [&mut Pane]) {
        // Who loses it hears of it first.
        for has in [false, true] {
            for (at, pane) in panes.iter_mut().enumerate() {
                if (self.keyboard == Some(at)) == has {
                    pane.hold_keyboard(ctx, has);
                }
            }
        }
    }

    /// Lets time pass in all of them.
    pub fn tick(&mut self, ctx: &mut EventCtx, dt: f32, panes: &mut [&mut Pane]) {
        let is_gone = self.keyboard.is_some_and(|at| panes.get(at).is_none_or(|pane| !pane.is_shown()));
        if is_gone {
            self.keyboard = None;
        }
        for (at, pane) in panes.iter_mut().enumerate() {
            // Without a caret that blinks while somebody types elsewhere in the window.
            let types_here = ctx.focused && self.keyboard == Some(at);
            pane.ui().set_keyboard_elsewhere(!types_here);
            pane.tick(ctx, dt);
        }
    }

    /// Gives an event to the pane that it is for. Says which one had it, and `None` leaves it to the host.
    pub fn event(&mut self, ctx: &mut EventCtx, event: &Event, panes: &mut [&mut Pane]) -> Option<usize> {
        let had = match &event.event {
            InputEvent::Pointer(pointer) => self.point(ctx, event, pointer.phase, panes),
            // The `Ui` of a pane makes this of the movement that came before it.
            InputEvent::MouseMotion(point) => self.under(*point, panes),
            InputEvent::Key { .. }
            | InputEvent::Text(_)
            | InputEvent::Paste(_)
            | InputEvent::Composition { .. }
            | InputEvent::Modifiers(_) => self.type_into(ctx, event, panes),
            InputEvent::Focus(_) => {
                let to = self.keyboard?;
                panes.get_mut(to)?.event(ctx, event).then_some(to)
            }
            _ => {
                let to = self.under(event.mouse, panes)?;
                panes[to].event(ctx, event).then_some(to)
            }
        };
        let has_pointer = panes.iter().any(|pane| pane.has_pointer());
        if has_pointer {
            ctx.capture();
        } else if self.has_pointer {
            ctx.release();
        }
        self.has_pointer = has_pointer;
        if had.is_some() {
            ctx.consume();
        }
        had
    }

    /// The pane that has the pointer, else the one that lies on top there.
    fn under(&self, point: Vec2, panes: &[&mut Pane]) -> Option<usize> {
        let held = panes.iter().position(|pane| pane.has_pointer());
        let open = || panes.iter().rposition(|pane| pane.has_overlay() && pane.covers(point));
        held.or_else(open).or_else(|| panes.iter().rposition(|pane| pane.covers(point)))
    }

    fn point(&mut self, ctx: &mut EventCtx, event: &Event, phase: Phase, panes: &mut [&mut Pane]) -> Option<usize> {
        let to = self.under(event.mouse, panes);
        if let Some(before) = self.over.filter(|before| Some(*before) != to)
            && let Some(pane) = panes.get_mut(before)
        {
            pane.leave(ctx);
        }
        self.over = to;
        if phase == Phase::Down {
            // A press beside a menu closes it, and does nothing else.
            let closes = (0..panes.len()).rev().find(|at| {
                let pane = &mut panes[*at];
                Some(*at) != to && pane.has_overlay() && pane.event(ctx, event)
            });
            if closes.is_some() {
                return closes;
            }
            // A button of a bar leaves the keyboard where it is.
            let takes = to.is_none_or(|to| panes[to].takes_keyboard_at(event.mouse));
            if takes && self.keyboard != to {
                self.keyboard = to;
                self.share_keyboard(ctx, panes);
            }
            if takes && to.is_some() {
                ctx.focus();
            }
        }
        let to = to?;
        let had = panes[to].event(ctx, event);
        // The host may have a menu for what a press with the right button chose in the pane.
        let asks = matches!(&event.event, InputEvent::Pointer(pointer) if pointer.button == MouseButton::Right);
        (had || !asks || phase != Phase::Down).then_some(to)
    }

    fn type_into(&mut self, ctx: &mut EventCtx, event: &Event, panes: &mut [&mut Pane]) -> Option<usize> {
        // An open menu has the keys wherever the keyboard is.
        let open = panes.iter().rposition(|pane| pane.has_overlay());
        let to = open.or(self.keyboard).filter(|to| *to < panes.len())?;
        let step = match &event.event {
            InputEvent::Key { key: Key::Tab, down: true, .. } if !event.modifiers.primary() && !event.modifiers.alt => {
                Some(event.modifiers.shift)
            }
            _ => None,
        };
        if panes[to].event(ctx, event) {
            return Some(to);
        }
        // Past the last stop of a pane it goes on in the next one, and round.
        let is_back = step.filter(|_| open.is_none())?;
        let count = panes.len();
        let around = (1..count).map(|by| if is_back { (to + count - by) % count } else { (to + by) % count });
        let next = around.into_iter().find(|at| panes[*at].is_shown() && panes[*at].has_stops())?;
        self.keyboard = Some(next);
        self.share_keyboard(ctx, panes);
        panes[next].ui().enter_tab(is_back);
        ctx.redraw();
        Some(next)
    }

    /// Draws all of them, one with an open menu last.
    pub fn paint(&self, ctx: &mut Paint<'_>, panes: &[&Pane]) {
        let (open, closed): (Vec<&Pane>, Vec<&Pane>) = panes.iter().partition(|pane| pane.has_overlay());
        for pane in closed.into_iter().chain(open) {
            pane.paint(ctx);
        }
    }

    /// What the pointer looks like, over a pane.
    pub fn cursor(&self, panes: &[&Pane]) -> Option<Cursor> {
        Some(panes.get(self.over?)?.cursor())
    }

    /// The help under the pointer, over a pane.
    pub fn tooltip_at(&self, point: Vec2, panes: &[&Pane]) -> Option<String> {
        panes.get(self.over?)?.tooltip_at(point)
    }

    /// Whether something is typed into one of them now.
    pub fn accepts_text(&self, panes: &[&Pane]) -> bool {
        let to = self.keyboard.and_then(|at| panes.get(at));
        to.is_some_and(|pane| pane.accepts_text())
    }
}

impl Pane {
    /// Whether a press there gives it the keyboard.
    fn takes_keyboard_at(&self, point: Vec2) -> bool {
        let inside = self.inside.borrow();
        let hit = inside.ui.hit_test(point);
        hit.is_none_or(|id| !inside.ui.preserves_focus(id))
    }

    fn has_stops(&self) -> bool {
        !self.inside.borrow().ui.tab_stops().is_empty()
    }
}

#[cfg(test)]
mod tests;
