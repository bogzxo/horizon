//! Who hears an event: a panel, the documents, a row of tabs, or the lines between them.

use horizon_input::{InputEvent, Pointer};

use super::*;

/// What became of a key or a typed text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Typed {
    Taken,
    /// Nobody in the workbench has the keyboard, so the dock hears it.
    ForDock,
    /// Whoever has the keyboard has no use for it. The [`Ui`] around the workbench goes on, with its shortcuts and its next stop
    /// for Tab.
    ForParent,
}

fn is_escape(event: &Event) -> bool {
    matches!(&event.event, InputEvent::Key { key: Key::Escape, down: true, .. })
}

fn is_typed(event: &Event) -> bool {
    use InputEvent::{Composition, Key, Paste, Text};
    matches!(&event.event, Key { .. } | Text(_) | Composition { .. } | Paste(_))
}

fn pointer_of(event: &Event) -> Option<&Pointer> {
    match &event.event {
        InputEvent::Pointer(pointer) => Some(pointer),
        _ => None,
    }
}

/// Where what the pointer or fingers on a trackpad do is meant for.
fn point_of(event: &Event) -> Option<Vec2> {
    use InputEvent::{Magnify, Rotate, Scroll, SmartMagnify, Swipe};
    match &event.event {
        InputEvent::Pointer(pointer) => Some(pointer.position),
        Scroll(_) | Magnify(_) | SmartMagnify | Rotate(_) | Swipe(_) => Some(event.mouse),
        _ => None,
    }
}

fn is_down(event: &Event, button: Option<MouseButton>) -> bool {
    pointer_of(event).is_some_and(|pointer| pointer.phase == Phase::Down && button.is_none_or(|button| pointer.button == button))
}

/// Hands on what a [`Ui`] wants after an update, which is another frame, and what it copied.
pub(super) fn pass_on(ui: &mut Ui, ctx: &mut EventCtx) {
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
}

impl Workbench {
    pub(super) fn hear(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.modifiers = event.modifiers;
        if let Some(pane) = self.fullscreen_pane.clone() {
            self.hear_whole(ctx, event, &pane);
            return;
        }
        let (_, body) = self.center_rects();
        // What the pointer has left has nothing under it any more.
        for input in self.rows.iter_mut().map(|row| &mut row.input).chain([&mut self.center_input]) {
            input.modifiers = event.modifiers;
            input.mouse = event.mouse;
        }
        self.note_pane_focus();
        if self.scrolls_on(ctx, body, event) {
            return;
        }
        if matches!(event.event, InputEvent::Focus(false)) {
            if self.is_dragging() || self.tabs_captured || self.center_captured || self.held != Held::Nobody {
                self.interrupt(ctx);
            }
            self.give_dock(ctx, event);
            return;
        }
        if self.is_dragging() && is_escape(event) {
            self.interrupt(ctx);
            ctx.consume();
            return;
        }
        if let Some(pointer) = pointer_of(event) {
            if self.is_tab_out {
                self.pull_tab(ctx, pointer);
                ctx.consume();
                return;
            }
            if pointer.phase != Phase::Down && self.holds_the_dock(ctx, event, pointer.phase) {
                ctx.consume();
                return;
            }
        }
        // Whoever was pressed hears everything until the release.
        let is_over = pointer_of(event).is_some_and(|pointer| matches!(pointer.phase, Phase::Up | Phase::Cancel));
        let is_canceled = pointer_of(event).is_some_and(|pointer| pointer.phase == Phase::Cancel);
        if self.tabs_captured || self.held == Held::Tabs {
            if is_canceled {
                self.interrupt(ctx);
            } else if pointer_of(event).is_none_or(|pointer| !self.begins_to_pull(ctx, pointer)) {
                self.give_tabs(ctx, self.held_row, event);
                if is_over {
                    self.let_go_of_tabs(ctx);
                }
            }
            ctx.consume();
            return;
        }
        if self.center_captured || self.held == Held::Center {
            if is_canceled {
                self.interrupt(ctx);
            } else {
                self.give_center(ctx, body, event);
                if is_over {
                    self.center_captured = false;
                    self.held = Held::Nobody;
                    ctx.release();
                }
            }
            ctx.consume();
            return;
        }
        if let Some(point) = point_of(event) {
            let is_free = !self.dock_host.workspace().arranged_floating().iter().any(|above| above.window_rect.contains(point));
            if is_free && let Some(row) = self.tab_row_at(point) {
                self.hear_tabs(ctx, row, event);
                ctx.consume();
                return;
            }
            if is_free && body.contains(point) && self.center.get_mut().is_some() {
                self.hear_center(ctx, body, event);
                ctx.consume();
                return;
            }
        } else if is_typed(event) && self.type_it(ctx, body, event) != Typed::ForDock {
            return;
        }
        self.hear_dock(ctx, event);
    }

    /// One panel has all the room.
    fn hear_whole(&mut self, ctx: &mut EventCtx, event: &Event, pane: &str) {
        let input = &mut self.whole_input;
        input.mouse = event.mouse;
        input.modifiers = event.modifiers;
        if let Some(pointer) = pointer_of(event) {
            input.mouse = pointer.position;
            match pointer.phase {
                Phase::Down if ctx.bounds.contains(pointer.position) => {
                    self.held = Held::Whole;
                    ctx.focus();
                }
                Phase::Up | Phase::Cancel => self.held = Held::Nobody,
                _ => {}
            }
        }
        input.push_at(event.time, event.event.clone());
        let mut ui = self.dock_host.ensure_pane_ui(pane);
        ui.update(input, ctx.bounds, 0.0);
        input.end_frame();
        let (is_new, is_captured) = (ui.needs_redraw(), ui.captured().is_some());
        pass_on(&mut ui, ctx);
        if is_captured {
            ctx.capture();
        } else {
            ctx.release();
        }
        if is_new || is_captured {
            ctx.consume();
            ctx.redraw();
        }
    }

    /// The panels and the lines between them.
    fn hear_dock(&mut self, ctx: &mut EventCtx, event: &Event) {
        let presses = is_down(event, None);
        let on_pane = presses && point_of(event).is_some_and(|point| self.is_on_pane(point));
        if presses {
            self.held = Held::Dock;
            ctx.capture();
        }
        self.give_dock(ctx, event);
        if !on_pane {
            return;
        }
        // The dock has brought the panel to the front, and the keys follow it.
        self.front_pane = self.dock_host.focused_pane_id();
        self.pressed_pane = self.front_pane.clone();
        if let Some(id) = self.front_pane.clone() {
            self.chosen = Chosen::Pane;
            if is_down(event, Some(MouseButton::Middle)) && self.pane_captured(&id) {
                self.scrolls = Some(Scrolls::Pane(id));
            }
        }
    }

    pub(super) fn give_dock(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.dock_host.event(ctx, event);
        self.collect_pane_actions();
    }

    /// The pointer is moved or let go while the panels or a line between them have it. The rest hears nothing of it then, also when
    /// it goes on over the documents.
    fn holds_the_dock(&mut self, ctx: &mut EventCtx, event: &Event, phase: Phase) -> bool {
        let is_over = matches!(phase, Phase::Up | Phase::Cancel);
        if self.held == Held::Dock || self.dock_host.is_dragging_splitter() {
            self.give_dock(ctx, event);
            if is_over {
                self.held = Held::Nobody;
                ctx.release();
            } else {
                self.held = Held::Dock;
                ctx.capture();
            }
            return true;
        }
        // The panel that had all the room has gone back to its place meanwhile.
        if self.held == Held::Whole {
            if is_over {
                self.held = Held::Nobody;
                ctx.release();
            }
            return true;
        }
        false
    }

    /// The documents.
    fn hear_center(&mut self, ctx: &mut EventCtx, body: Rect, event: &Event) {
        if is_down(event, None) {
            // The keyboard goes along, also while the dock still has a panel in front.
            self.chosen = Chosen::Center;
            self.held = Held::Center;
            ctx.capture();
        }
        self.give_center(ctx, body, event);
        if self.center_captured {
            if is_down(event, Some(MouseButton::Middle)) {
                self.scrolls = Some(Scrolls::Center);
            }
            ctx.capture();
        }
    }

    fn give_center(&mut self, ctx: &mut EventCtx, body: Rect, event: &Event) {
        let Some(ui) = self.center.get_mut() else {
            return;
        };
        let input = &mut self.center_input;
        input.mouse = event.mouse;
        input.modifiers = event.modifiers;
        input.push_at(event.time, event.event.clone());
        let _ = ctx.forward(body, |inside| {
            ui.update(input, body, 0.0);
            input.end_frame();
            pass_on(ui, inside);
        });
        self.take_from_center();
    }

    /// What the documents raised, who of them has the keyboard, and whether one holds the pointer.
    pub(super) fn take_from_center(&mut self) {
        let Some(ui) = self.center.get_mut() else {
            self.center_captured = false;
            return;
        };
        self.center_focus = ui.focused().or(self.center_focus);
        self.center_captured = ui.captured().is_some();
        let raised: Vec<_> = ui.drain_actions().collect();
        for (widget, action) in raised {
            self.route(ActionOrigin::Center, widget, action);
        }
    }

    /// A press of the middle button scrolls along with the pointer until the next one, whatever that is over.
    fn scrolls_on(&mut self, ctx: &mut EventCtx, body: Rect, event: &Event) -> bool {
        let Some(who) = self.scrolls.clone() else {
            return false;
        };
        let is_meant = matches!(&event.event, InputEvent::Pointer(_) | InputEvent::MouseMotion(_) | InputEvent::Focus(false));
        if !is_meant && !is_escape(event) {
            return false;
        }
        let goes_on = match who {
            Scrolls::Center => {
                self.give_center(ctx, body, event);
                self.center_captured
            }
            Scrolls::Pane(id) => {
                self.give_dock(ctx, event);
                self.pane_captured(&id)
            }
        };
        if goes_on {
            ctx.capture();
        } else {
            self.end_scroll(ctx);
        }
        ctx.consume();
        true
    }

    pub(super) fn end_scroll(&mut self, ctx: &mut EventCtx) {
        self.scrolls = None;
        self.held = Held::Nobody;
        ctx.release();
    }

    /// A key, a text or something pasted goes to whoever has the keyboard, if it is of use there.
    fn type_it(&mut self, ctx: &mut EventCtx, body: Rect, event: &Event) -> Typed {
        let target = self.key_target();
        if target == KeyTarget::None {
            return Typed::ForDock;
        }
        // Escape that a panel has no use for leads back to the documents.
        let leaves = matches!(target, KeyTarget::Pane(_)) && is_escape(event);
        let is_plain = !event.modifiers.primary() && !event.modifiers.alt;
        let is_of_use = match &event.event {
            InputEvent::Key { key: Key::Tab, down: true, .. } if is_plain => {
                self.took_tab_key = self.takes_tab(event.modifiers.shift);
                self.took_tab_key
            }
            // The release goes where the press went.
            InputEvent::Key { key: Key::Tab, .. } if is_plain => std::mem::take(&mut self.took_tab_key),
            InputEvent::Key { key, .. } => self.takes_key(*key, event.modifiers),
            _ => self.with_key_target(|ui| ui.wants_text_input() || ui.has_keyboard_owner()).unwrap_or(false),
        };
        if !is_of_use {
            if !leaves {
                return Typed::ForParent;
            }
            self.focus_center();
            ctx.redraw();
        } else if target == KeyTarget::Center {
            self.give_center(ctx, body, event);
        } else {
            self.give_dock(ctx, event);
            if leaves && self.with_key_target(Ui::escape_unused) == Some(true) {
                self.focus_center();
                ctx.redraw();
            }
        }
        ctx.consume();
        Typed::Taken
    }

    // ---- tabs ------------------------------------------------------------------------------------------------------

    fn say(&mut self, what: TabDone) {
        self.done.push_back((self.held_row, what));
    }

    fn hear_tabs(&mut self, ctx: &mut EventCtx, row: usize, event: &Event) {
        self.held_row = row;
        match pointer_of(event) {
            Some(pointer) if pointer.button == MouseButton::Middle && self.closes_tab(ctx, pointer) => {}
            Some(pointer) if pointer.phase == Phase::Down => {
                let is_left = pointer.button == MouseButton::Left;
                let pressed = if is_left { self.id_at(ctx, pointer.position) } else { None };
                self.give_tabs(ctx, row, event);
                // Its cross has closed it by now.
                let pressed = pressed.filter(|id| self.place_of_id(id).is_some());
                self.keep_at_twice(pressed.clone(), event.time);
                self.pressed_tab = pressed.map(|id| (id, pointer.position));
                self.held = Held::Tabs;
                ctx.capture();
            }
            _ => {
                self.give_tabs(ctx, row, event);
                if self.tabs_captured {
                    ctx.capture();
                }
            }
        }
    }

    fn give_tabs(&mut self, ctx: &mut EventCtx, row: usize, event: &Event) {
        let strip = strip_of(self.tab_rows()[row]);
        let TabRow { ui, input, .. } = &mut self.rows[row];
        input.mouse = event.mouse;
        input.modifiers = event.modifiers;
        input.push_at(event.time, event.event.clone());
        let ui = ui.get_mut();
        let _ = ctx.forward(strip, |inside| {
            ui.update(input, strip, 0.0);
            input.end_frame();
            pass_on(ui, inside);
        });
        self.tabs_captured = ui.captured().is_some();
        self.take_from_tabs(row);
    }

    pub(super) fn take_from_tabs(&mut self, row: usize) {
        let raised = self.rows[row].ui.get_mut().drain_actions();
        self.done.extend(raised.filter_map(|(_, action)| Some((row, TabDone::of(&action)?))));
        if let Some(view) = self.rows[row].view() {
            // It keeps a list of its own as well, which nobody reads here.
            let _ = view.strip.take_tab_events();
        }
    }

    /// The tab at a point, by its id.
    fn id_at(&mut self, ctx: &EventCtx, point: Vec2) -> Option<String> {
        let (row, at) = self.tab_at(&ctx.font, point)?;
        Some(self.rows[row].view()?.strip.tabs().get(at)?.id.clone())
    }

    /// The second press on a tab soon after the first keeps it. The program gives the row its tabs again when another one comes to
    /// the front, so the strip can't tell by itself.
    fn keep_at_twice(&mut self, pressed: Option<String>, now: f64) {
        let last = std::mem::replace(&mut self.clicked_tab, pressed.clone().map(|id| (id, now)));
        let (Some(id), Some((last, before))) = (pressed, last) else { return };
        if last == id
            && (0.0..TWICE).contains(&(now - before))
            && let Some(at) = self.place_of_id(&id)
        {
            self.say(TabDone::Kept(at));
        }
    }

    /// The middle button goes down and up on the same tab.
    fn closes_tab(&mut self, ctx: &EventCtx, pointer: &Pointer) -> bool {
        let row = self.held_row;
        let at = self.tab_at(&ctx.font, pointer.position).map(|(_, at)| at);
        let can_close =
            |at: &usize| self.rows[row].view().is_some_and(|view| view.strip.tabs().get(*at).is_some_and(|tab| tab.closable));
        let at = at.filter(can_close);
        match pointer.phase {
            Phase::Down => {
                self.middle_tab = at;
                at.is_some()
            }
            Phase::Up => {
                let Some(pressed) = self.middle_tab.take() else {
                    return false;
                };
                if at == Some(pressed) {
                    self.say(TabDone::Closed(pressed));
                }
                true
            }
            _ => false,
        }
    }

    /// Where the tab with this id is now in the row that has the pointer.
    fn place_of_id(&mut self, id: &str) -> Option<usize> {
        self.rows[self.held_row].view()?.strip.tabs().iter().position(|tab| tab.id == id)
    }

    /// A tab leaves its row when it is pulled far enough up or down, or over the other row.
    fn begins_to_pull(&mut self, ctx: &mut EventCtx, pointer: &Pointer) -> bool {
        let row = self.tab_rows()[self.held_row];
        if pointer.phase != Phase::Move || row.is_empty() || self.dock_host.is_dragging_splitter() {
            return false;
        }
        let Some((id, from)) = self.pressed_tab.clone() else {
            return false;
        };
        let at = pointer.position;
        let is_outside = at.y < row.y - PULL || at.y > row.bottom() + PULL;
        let is_on_other = self.tab_row_at(at).is_some_and(|other| other != self.held_row);
        if !(is_outside && (at.y - from.y).abs() >= PULL || is_on_other) {
            return false;
        }
        if self.place_of_id(&id).is_none() {
            return false;
        }
        self.is_tab_out = true;
        self.cancel_tabs();
        if let Some(tab) = self.place_of_id(&id) {
            self.say(TabDone::Pulled(tab));
        }
        self.say(TabDone::PulledTo(at));
        ctx.capture();
        ctx.redraw();
        true
    }

    /// The row lets go of the tab it moves, which goes back to where it was.
    fn cancel_tabs(&mut self) {
        self.rows[self.held_row].ui.get_mut().cancel_capture();
        self.take_from_tabs(self.held_row);
        self.tabs_captured = false;
    }

    fn pull_tab(&mut self, ctx: &mut EventCtx, pointer: &Pointer) {
        match pointer.phase {
            Phase::Move => {
                self.say(TabDone::PulledTo(pointer.position));
                ctx.redraw();
            }
            Phase::Up => {
                self.is_tab_out = false;
                self.let_go_of_tabs(ctx);
                self.say(TabDone::Dropped(pointer.position));
                ctx.redraw();
            }
            Phase::Cancel => self.interrupt(ctx),
            Phase::Down => {}
        }
    }

    fn let_go_of_tabs(&mut self, ctx: &mut EventCtx) {
        self.pressed_tab = None;
        self.tabs_captured = false;
        self.held = Held::Nobody;
        ctx.release();
        self.give_back_the_keyboard();
    }

    /// Ends whatever is dragged without its effect, since Escape was pressed, the window lost the keyboard or something came over it.
    fn interrupt(&mut self, ctx: &mut EventCtx) {
        if let Some(center) = self.center.get_mut() {
            // Nobody but Escape says that a number that is dragged goes back.
            if !self.takes_back.get() {
                center.keep_drag();
            }
            // Whoever holds the pointer hears of it, or it goes on with its drag without a button.
            if std::mem::take(&mut self.center_captured) {
                center.cancel_capture();
            }
        }
        if self.tabs_captured {
            self.cancel_tabs();
        }
        self.pressed_tab = None;
        self.held = Held::Nobody;
        ctx.release();
        if std::mem::take(&mut self.is_tab_out) {
            self.say(TabDone::PutBack);
        }
        ctx.redraw();
    }
}
