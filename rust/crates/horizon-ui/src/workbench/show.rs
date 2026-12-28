//! What the workbench draws, and what it does in each frame.

use super::events::pass_on;
use super::*;

impl Workbench {
    pub(super) fn show(&self, ctx: &mut Paint<'_>) {
        if let Some(pane) = &self.fullscreen_pane {
            ctx.canvas.fill_rect(ctx.bounds, ctx.theme.background);
            let mut ui = self.dock_host.ensure_pane_ui(pane);
            self.show_ui(ctx, &mut ui, &self.whole_input, ctx.bounds, ctx.bounds);
            return;
        }
        self.tell_who_has_the_keyboard(ctx.focused);
        // First, since this puts the panels and the middle where they go after one was opened or closed.
        self.dock_host.paint(ctx);

        let (row, body) = self.center_rects();
        if !row.is_empty() {
            ctx.canvas.fill_rect(row, ctx.theme.surface);
            self.show_tabs(ctx, 0);
            if let SecondRow::Beside(at) = self.second_row {
                self.show_tabs(ctx, 1);
                // The line between the documents goes on between their tabs.
                let x = row.x + at - Splitter::GAP * 0.5 - 0.5;
                ctx.canvas.fill_rect(Rect::new(x, row.y, 1.0, row.height), ctx.theme.border);
            }
            Self::line_below(ctx, row);
        }
        if !body.is_empty()
            && let Some(ui) = self.center.borrow_mut().as_mut()
        {
            ctx.canvas.fill_rect(body, ctx.theme.background);
            let will_be = self.center_to_be(ctx.bounds);
            Self::hint_at_wrap(ui, self.editor, &self.has_wrap_hint, will_be);
            self.show_ui(ctx, ui, &self.center_input, body, body);
        }
        let below = self.tab_rows()[1];
        if matches!(self.second_row, SecondRow::Below(_)) && !below.is_empty() {
            ctx.canvas.fill_rect(below, ctx.theme.surface);
            self.show_tabs(ctx, 1);
            Self::line_below(ctx, below);
        }
        if let Some(mark) = self.drop_mark.filter(|_| self.is_tab_out) {
            ctx.canvas.fill_rect(mark, ctx.theme.accent.with_alpha(0.18));
            ctx.canvas.stroke_rect(mark, 0.0, 1.0, ctx.theme.accent);
        }
    }

    fn line_below(ctx: &mut Paint<'_>, row: Rect) {
        let line = Rect::new(row.x, (row.bottom() - 1.0).floor(), row.width, 1.0);
        ctx.canvas.fill_rect(line, ctx.theme.border);
    }

    /// Draws a [`Ui`] of the workbench at `place`, cut off at `clip`. When its place has changed since its last update, it is laid
    /// out again before.
    fn show_ui(&self, ctx: &mut Paint<'_>, ui: &mut Ui, input: &InputState, place: Rect, clip: Rect) {
        if self.theme.is_none() {
            ui.theme = *ctx.theme;
        }
        if ui.viewport() != place {
            ui.update(input, place, 0.0);
        }
        ctx.canvas.clipped(clip, |canvas| ui.draw(canvas, ctx.scale));
    }

    fn show_tabs(&self, ctx: &mut Paint<'_>, row: usize) {
        let place = self.tab_rows()[row];
        if place.is_empty() {
            return;
        }
        let (reserve, TabRow { ui, widget, input }) = (self.reserve_of(row), &self.rows[row]);
        let mut ui = ui.borrow_mut();
        if let Some(view) = ui.get_mut::<TabStripView>(*widget) {
            view.set_trailing_inset(reserve);
            // The tabs step back while a panel or the other group has the keyboard.
            view.set_quiet(!self.center_has_keyboard() || row != self.front_row);
        }
        let strip = strip_of(place);
        let clip = Rect { width: (strip.width - reserve).max(0.0), ..strip };
        self.show_ui(ctx, &mut ui, input, strip, clip);
    }

    /// Where the documents will be once the panel that opens or closes now is there.
    fn center_to_be(&self, bounds: Rect) -> Option<Rect> {
        if !self.dock_host.any_pane_animating() {
            return None;
        }
        let mut center = self.dock_host.target_center_rect(bounds)?;
        if self.show_tab_bar {
            let bar = TABS.min(center.height);
            center.y += bar;
            center.height -= bar;
        }
        center.height -= self.foot_of(center.height);
        Some(center)
    }

    fn hint_at_wrap(ui: &mut Ui, editor: Option<WidgetId>, has_hint: &Cell<bool>, will_be: Option<Rect>) {
        let had_hint = has_hint.replace(will_be.is_some());
        if will_be.is_none() && !had_hint {
            return;
        }
        let font = ui.font.clone();
        if let Some(editor) = editor.and_then(|id| ui.get_mut::<CodeEditor>(id)) {
            let width = will_be.map(|bounds| editor.wrap_width_for_viewport(bounds, &font));
            editor.set_wrap_width_hint(width);
        }
    }

    pub(super) fn go_on(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.tell_who_has_the_keyboard(ctx.focused);
        if let Some(pane) = self.fullscreen_pane.clone() {
            self.whole_input.modifiers = self.modifiers;
            let raised: Vec<_> = {
                let mut ui = self.dock_host.ensure_pane_ui(&pane);
                ui.update(&self.whole_input, ctx.bounds, dt);
                pass_on(&mut ui, ctx);
                ui.drain_actions().collect()
            };
            self.whole_input.end_frame();
            for (widget, action) in raised {
                self.route(ActionOrigin::Pane(pane.clone()), widget, action);
            }
            return;
        }
        let was_moving = self.dock_host.any_pane_animating();
        self.dock_host.tick(ctx, dt);
        if was_moving || self.dock_host.any_pane_animating() {
            ctx.redraw();
            ctx.request_smooth();
        }
        self.collect_pane_actions();
        self.note_pane_focus();
        for (row, place) in self.tab_rows().into_iter().enumerate().filter(|(_, place)| !place.is_empty()) {
            let reserve = self.reserve_of(row);
            let TabRow { ui, widget, input } = &mut self.rows[row];
            input.modifiers = self.modifiers;
            let ui = ui.get_mut();
            if ui.get::<TabStripView>(*widget).is_some_and(|view| view.trailing_inset() != reserve)
                && let Some(view) = ui.get_mut::<TabStripView>(*widget)
            {
                view.set_trailing_inset(reserve);
            }
            ui.update(input, strip_of(place), dt);
            input.end_frame();
            pass_on(ui, ctx);
            self.take_from_tabs(row);
        }
        let (_, body) = self.center_rects();
        let will_be = self.center_to_be(ctx.bounds);
        if let Some(ui) = self.center.get_mut() {
            Self::hint_at_wrap(ui, self.editor, &self.has_wrap_hint, will_be);
            if !body.is_empty() {
                self.center_input.modifiers = self.modifiers;
                ui.update(&self.center_input, body, dt);
                self.center_input.end_frame();
                pass_on(ui, ctx);
                self.take_from_center();
            }
        }
        let has_ended = match &self.scrolls {
            Some(Scrolls::Center) => !self.center_captured || body.is_empty(),
            Some(Scrolls::Pane(id)) => !self.pane_captured(id),
            None => false,
        };
        if has_ended {
            self.end_scroll(ctx);
        }
    }
}
