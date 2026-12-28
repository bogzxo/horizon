//! The comparison on the screen: what its two sides are, the editors, what can be done with the change that is looked at, and the
//! rows that stand for lines that are folded away.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};
use horizon_text::TextPosition;

use super::{ChangeButton, CompareModel, CompareView, HIDDEN, LEVEL};
use crate::Theme;
use crate::accessibility::{AccessNode, Role};
use crate::editor::CodeEditor;
use crate::look::{Face, Icon, State, Variant, height, icon, line, parts, space, text};
use crate::widget::{Cursor, EventCtx, Paint, Widget};

/// How far the plate of a change reaches over its first line.
const LIFTED: f32 = 20.0;

/// Where everything is.
pub(super) struct Places {
    bounds: Rect,
    headers: [Rect; 2],
    left: Rect,
    right: Rect,
    unified: Rect,
}

impl Places {
    fn of(bounds: Rect) -> Self {
        let half = (bounds.width * 0.5).floor();
        let head = height::BUTTON;
        let below = (bounds.height - head).max(0.0);
        let side = |x: f32, width: f32| {
            [
                Rect::new(x, bounds.y, width, head),
                Rect::new(x, bounds.y + head, width, below),
            ]
        };
        // The line between the sides belongs to neither of them.
        let right_x = bounds.x + half + line::THIN;
        let [[before, left], [now, right]] = [
            side(bounds.x, half),
            side(right_x, (bounds.right() - right_x).max(0.0)),
        ];
        Self {
            bounds,
            headers: [before, now],
            left,
            right,
            unified: Rect::new(bounds.x, bounds.y + head, bounds.width, below),
        }
    }
}

/// What can be done with one change, on a plate over it.
pub(super) struct Plate<D> {
    pub change: usize,
    pub area: Rect,
    pub buttons: Vec<(D, ChangeButton, Rect)>,
}

impl<M: CompareModel> CompareView<M> {
    pub(super) fn places(&self, bounds: Rect) -> Places {
        Places::of(bounds)
    }

    /// The changes that are in view, each with the rows it takes, across the editors.
    pub(super) fn changes_shown(&self, places: &Places) -> Vec<(usize, Rect)> {
        let unified = self.unified.as_ref().filter(|_| self.look.unified);
        let (editor, view) = match unified {
            Some(_) => (&self.unified_editor, places.unified),
            None => (&self.right_editor, places.right),
        };
        let Some(row) = editor.row_height() else {
            return Vec::new();
        };
        let hunks = &self.compared.hunks;
        // The first line of each change and the one after it, in that editor.
        let span = |at: usize| match unified {
            Some(text) => (
                text.changes[at],
                text.changes[at] + hunks[at].old_count + hunks[at].new_count,
            ),
            None => (
                hunks[at].new_start,
                hunks[at].new_start + hunks[at].new_count,
            ),
        };
        let first = editor.first_visible_line();
        let last = first + editor.visible_line_count();
        let (mut from, mut to) = (0, hunks.len());
        while from < to {
            let middle = (from + to) / 2;
            if span(middle).1 < first {
                from = middle + 1
            } else {
                to = middle
            }
        }
        let shown = (from..hunks.len())
            .take_while(|&at| span(at).0 <= last + 1)
            .filter_map(|at| {
                let hunk = hunks[at];
                let (top, rows) = match unified {
                    Some(_) => (
                        editor.line_top(span(at).0)?,
                        hunk.old_count + hunk.new_count,
                    ),
                    // The side that has lines knows where it begins.
                    None if hunk.new_count > 0 => (
                        editor.line_top(hunk.new_start)?,
                        hunk.old_count.max(hunk.new_count),
                    ),
                    None => (self.left_editor.line_top(hunk.old_start)?, hunk.old_count),
                };
                let place = Rect::new(view.x, top, view.width, rows as f32 * row);
                (place.bottom() > view.y && place.y < view.bottom()).then_some((at, place))
            });
        shown.collect()
    }

    /// The plate of a change, over its first line and at the right end of the side that is new. It stays in view for as long as there
    /// are rows of the change.
    pub(super) fn plate_of(&self, places: &Places, change: usize) -> Option<Plate<M::Does>> {
        let (_, rows) = self
            .changes_shown(places)
            .into_iter()
            .find(|(at, _)| *at == change)?;
        let view = if self.look.unified {
            places.unified
        } else {
            places.right
        };
        let font = Font::ui();
        let high = height::BUTTON + 2.0 * space::TIGHT;
        let offers = self.buttons();
        if offers.is_empty() {
            return None;
        }
        let width_of = |button: &ChangeButton| {
            parts::button_width(&font, Face::text(button.label), Variant::Ghost)
        };
        let wide = offers
            .iter()
            .map(|(_, button)| width_of(button) + space::HAIR)
            .sum::<f32>()
            - space::HAIR
            + 2.0 * space::TIGHT;
        // A change that goes out of view at the top takes its plate along.
        let y = (rows.y - LIFTED)
            .max(view.y + space::TIGHT)
            .min(rows.bottom() - space::TIGHT)
            .round();
        let area = Rect::new(
            (view.right() - space::APART - wide).max(view.x),
            y,
            wide,
            high,
        );
        let mut x = area.x + space::TIGHT;
        let buttons = offers.into_iter().map(|(does, button)| {
            let place = Rect::new(x, area.y + space::TIGHT, width_of(&button), height::BUTTON);
            x = place.right() + space::HAIR;
            (does, button, place)
        });
        Some(Plate {
            change,
            area,
            buttons: buttons.collect(),
        })
    }

    /// The change that has its plate now: the one under the pointer, and without one that of the caret.
    pub(super) fn plate(
        &self,
        places: &Places,
        is_hovered: bool,
        is_focused: bool,
    ) -> Option<Plate<M::Does>> {
        if self.shows_values() {
            return None;
        }
        let looked_at = self
            .over
            .filter(|_| is_hovered)
            .or_else(|| self.change_at_caret().filter(|_| is_focused))?;
        self.plate_of(places, looked_at)
    }

    /// Which change the pointer is at. On its way to the plate, which reaches over the lines before the change, it stays the same.
    fn look_at_change(&mut self, places: &Places) {
        let point = self.pointer;
        let stays = self.over.filter(|at| {
            self.plate_of(places, *at)
                .is_some_and(|plate| plate.area.contains(point))
        });
        self.over = stays.or_else(|| {
            let is_in_text = self
                .panes(places)
                .iter()
                .any(|(_, view, _)| view.contains(point));
            let shown = self.changes_shown(places).into_iter();
            shown
                .filter(|_| is_in_text)
                .find(|(_, rows)| (rows.y..rows.bottom()).contains(&point.y))
                .map(|(at, _)| at)
        });
    }

    fn button_at(&self, places: &Places, point: Vec2) -> Option<(usize, M::Does, ChangeButton)> {
        let plate = self.plate(places, true, true)?;
        let pressed = plate
            .buttons
            .into_iter()
            .find(|(_, _, place)| place.contains(point))?;
        Some((plate.change, pressed.0, pressed.1))
    }

    /// The editors on screen, each with its place and its number: left, right, unified.
    pub(super) fn panes(&self, places: &Places) -> Vec<(usize, Rect, &CodeEditor)> {
        if self.look.unified {
            return vec![(2, places.unified, &self.unified_editor)];
        }
        vec![
            (0, places.left, &self.left_editor),
            (1, places.right, &self.right_editor),
        ]
    }

    /// The rows that stand for folded lines, over the whole width of an editor.
    pub(super) fn hidden_rows(
        &self,
        pane: usize,
        view: Rect,
        editor: &CodeEditor,
    ) -> Vec<(usize, Rect)> {
        let shown = editor.blank_rows_shown(HIDDEN).into_iter();
        let rows = shown.filter_map(|(blank, place)| {
            let at = self
                .hidden
                .iter()
                .position(|same| self.header(same)[pane] == blank.line)?;
            Some((at, Rect::new(view.x, place.y, view.width, place.height)))
        });
        rows.collect()
    }

    fn hidden_at(&self, places: &Places, point: Vec2) -> Option<usize> {
        if self.hidden.is_empty() || self.shows_values() {
            return None;
        }
        let over = self
            .panes(places)
            .into_iter()
            .find(|(_, view, _)| view.contains(point));
        let (pane, view, editor) = over?;
        self.hidden_rows(pane, view, editor)
            .into_iter()
            .find(|(_, place)| place.contains(point))
            .map(|(at, _)| at)
    }

    /// A right click at `point`. The caret goes there, unless it is on what is selected, and a change there is the one that the
    /// commands of the menu mean. `None` where there is no text.
    pub fn right_click(&mut self, bounds: Rect, point: Vec2) -> Option<()> {
        if self.shows_values() {
            return None;
        }
        let places = self.places(bounds);
        let shown = self.changes_shown(&places);
        let over = shown
            .iter()
            .find(|(_, rows)| (rows.y..rows.bottom()).contains(&point.y))
            .map(|(at, _)| *at);
        let pane = self
            .panes(&places)
            .into_iter()
            .find(|(_, view, _)| view.contains(point))
            .map(|(pane, _, _)| pane);
        if let Some(pane) = pane {
            self.focus_right = pane != 0;
            let editor = self.focused_editor_mut();
            let at = editor.text_position_at(point);
            let document = editor.document_mut();
            let is_on = |at: &TextPosition| {
                (document.selection_start()..=document.selection_end()).contains(at)
            };
            if let Some(at) = at.filter(|at| !document.has_selection() || !is_on(at)) {
                let at = document.clamp(at);
                document.move_to(at, false);
            }
        } else {
            return None;
        }
        self.follow_caret();
        if let Some(at) = over {
            self.choose(at);
        }
        Some(())
    }

    /// What the sides are: a word and what it means here.
    fn paint_headers(&self, ctx: &mut Paint<'_>, places: &Places) {
        let theme = ctx.theme;
        let font = Font::ui();
        let [before, now] = places.headers;
        let row = Rect::new(
            places.bounds.x,
            before.y,
            places.bounds.width,
            before.height,
        );
        ctx.canvas.fill_rect(row, theme.background);
        parts::rule(
            ctx.canvas,
            theme,
            row.x,
            row.bottom() - line::THIN,
            row.width,
        );
        let mut from = before.x;
        for (side, place) in self.sides.iter().zip([before, now]) {
            // One text has both of them beside each other.
            let place = if self.look.unified {
                Rect::new(from, row.y, (row.right() - from).max(0.0), row.height)
            } else {
                place
            };
            let place = Rect::new(
                place.x + space::EDGE,
                place.y,
                (place.width - 2.0 * space::EDGE).max(0.0),
                place.height,
            );
            let end = parts::word(
                ctx.canvas,
                parts::bold(),
                place,
                &side.name,
                text::SIDE,
                theme.ink(),
            );
            let rest = Rect::new(
                end + space::GAP,
                place.y,
                (place.right() - end - space::GAP).max(0.0),
                place.height,
            );
            from = parts::word(
                ctx.canvas,
                &font,
                rest,
                &side.says,
                text::SIDE,
                theme.quiet(),
            ) + space::GAP;
        }
    }

    fn paint_editor(
        &self,
        ctx: &mut Paint<'_>,
        pane: usize,
        view: Rect,
        editor: &CodeEditor,
        fraction: f32,
    ) {
        let focused = ctx.focused && (pane == 2 || (pane == 1) == self.focus_right);
        ctx.canvas.clipped(view, |canvas| {
            let mut child = Paint {
                canvas,
                font: ctx.font,
                theme: ctx.theme,
                bounds: view,
                viewport: ctx.viewport,
                scale: ctx.scale,
                focused,
                hovered: ctx.hovered,
                pressed: ctx.pressed,
                enabled: ctx.enabled,
            };
            editor.paint_between(&mut child, fraction);
        });
    }

    /// What lies over an editor: the rows without a line, and the rows that stand for folded lines.
    fn paint_rows(&self, ctx: &mut Paint<'_>, pane: usize, view: Rect, editor: &CodeEditor) {
        let theme = ctx.theme;
        let over = ctx.hovered.then_some(self.pointer);
        let shade = parts::faint_shade(theme);
        ctx.canvas.clipped(view, |canvas| {
            for (_, place) in editor.blank_rows_shown(LEVEL) {
                parts::stripes(
                    canvas,
                    theme,
                    Rect::new(view.x, place.y, view.width, place.height),
                    view,
                );
            }
            for (at, place) in self.hidden_rows(pane, view, editor) {
                let is_lit = over.is_some_and(|point| place.contains(point));
                let ink = if is_lit { theme.ink() } else { theme.quiet() };
                canvas.fill_rect(place, theme.background);
                canvas.fill_rect(place, if is_lit { theme.filled_over() } else { shade });
                let x = editor.text_left().unwrap_or(view.x) - icon::ARROW;
                let sign = Rect::new(x, place.y, icon::ARROW, place.height);
                parts::sign(canvas, sign, Icon::RIGHT, icon::ARROW, ink);
                let words = Rect::new(
                    sign.right() + space::GAP,
                    place.y,
                    (place.right() - sign.right() - space::GAP).max(0.0),
                    place.height,
                );
                parts::word(
                    canvas,
                    &Font::ui(),
                    words,
                    &self.says_hidden(at, pane),
                    text::SIDE,
                    ink,
                );
            }
        });
    }

    /// Which lines are folded away, by the numbers that they have on this side.
    pub(super) fn says_hidden(&self, at: usize, pane: usize) -> String {
        let same = &self.hidden[at];
        // The line it is folded under stays, and people count from one.
        let first = if pane == 0 { same.old } else { same.new } + 2;
        match same.lines {
            1 => format!("line {first} is the same"),
            lines => format!("lines {first} to {} are the same", first + lines - 1),
        }
    }

    fn paint_plate(&self, ctx: &mut Paint<'_>, places: &Places) {
        let Some(plate) = self.plate(places, ctx.hovered, ctx.focused) else {
            return;
        };
        let (theme, font) = (ctx.theme, Font::ui());
        let over = ctx.hovered.then_some(self.pointer);
        let view = if self.look.unified {
            places.unified
        } else {
            places.right
        };
        ctx.canvas.clipped(view, |canvas| {
            parts::plate(canvas, theme, plate.area);
            for (_, button, place) in plate.buttons {
                let state = State::over(over.is_some_and(|point| place.contains(point)));
                parts::button(
                    canvas,
                    &font,
                    theme,
                    place,
                    Face::text(button.label),
                    Variant::Ghost,
                    state,
                );
            }
        });
    }

    fn route_to_pane(&mut self, ctx: &mut EventCtx, event: &Event, right: bool, places: &Places) {
        let focused = ctx.focused && self.focus_right == right;
        let (view, editor) = if right {
            (places.right, &mut self.right_editor)
        } else {
            (places.left, &mut self.left_editor)
        };
        ctx.forward(view, |child| {
            child.focused = focused;
            editor.event(child, event);
        });
        self.settle();
        ctx.redraw();
    }
}

/// A text as data, called `name`. What its editor says of itself stays.
pub(crate) fn text_aloud(code: &CodeEditor, name: &str, says: &str, place: Rect) -> AccessNode {
    let role = if code.read_only {
        Role::Document
    } else {
        Role::MultilineTextInput
    };
    let node = code.access_node(place);
    let mut node = node.unwrap_or_else(|| AccessNode::new(role, "", place));
    name.clone_into(&mut node.name);
    node.describing(says)
}

impl<M: CompareModel> CompareView<M> {
    /// Both texts, the lines that are folded away, and what can be done with the change that is looked at.
    fn said_aloud(&self, bounds: Rect) -> AccessNode {
        let places = self.places(bounds);
        let all = AccessNode::new(Role::Group, "Comparison", bounds);
        if self.shows_values() {
            return all.with_children([self.values.aloud(places.bounds)]);
        }
        let [before, now] = &self.sides;
        let mut parts = Vec::new();
        for (pane, view, code) in self.panes(&places) {
            let (name, says) = match pane {
                0 => (before.name.clone(), before.says.clone()),
                1 => (now.name.clone(), now.says.clone()),
                _ => (format!("{} and {}", before.name, now.name), String::new()),
            };
            let hidden = self.hidden_rows(pane, view, code).into_iter();
            let hidden = hidden.map(|(at, place)| {
                AccessNode::new(Role::Button, self.says_hidden(at, pane), place)
                    .describing("Show these lines")
            });
            parts.push(text_aloud(code, &name, &says, view).with_children(hidden));
        }
        let plate = self.plate(&places, true, true);
        let buttons = plate.into_iter().flat_map(|plate| plate.buttons);
        let buttons = buttons.map(|(_, button, place)| {
            AccessNode::new(Role::Button, button.label, place).describing(button.tip)
        });
        all.with_children(parts).with_children(buttons)
    }
}

impl<M: CompareModel> Widget for CompareView<M> {
    fn keep_drag(&mut self) {
        self.end_drag();
    }

    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        Some(self.said_aloud(bounds))
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x.max(320.0), available.y.max(160.0))
    }

    fn theme_changed(&mut self, theme: &Theme) {
        for editor in self.editors_mut() {
            editor.theme_changed(theme);
        }
        self.take_colors(theme);
    }

    fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        for editor in self.editors_mut() {
            editor.scale_changed(ui_scale, display_scale);
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn accepts_text(&self) -> bool {
        !self.shows_values() && self.focused_editor().accepts_text()
    }

    fn wants_tab(&self) -> bool {
        !self.shows_values() && self.focused_editor().wants_tab()
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn prepare_measure(&mut self, font: &Font) -> bool {
        if self.look.unified {
            return self.unified_editor.prepare_measure(font);
        }
        let left = self.left_editor.prepare_measure(font);
        self.right_editor.prepare_measure(font) || left
    }

    fn interpolating(&self) -> bool {
        if self.look.unified {
            return self.unified_editor.interpolating();
        }
        self.left_editor.interpolating() || self.right_editor.interpolating()
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let places = self.places(bounds);
        if self.button_at(&places, point).is_some() || self.hidden_at(&places, point).is_some() {
            return Some(Cursor::Pointer);
        }
        if self.shows_values() {
            return None;
        }
        let over = self
            .panes(&places)
            .into_iter()
            .find(|(_, view, _)| view.contains(point));
        over.and_then(|(_, view, editor)| editor.cursor(view, point))
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let places = self.places(bounds);
        if self.shows_values() {
            let y = point.y - places.bounds.y;
            return (y >= 0.0).then(|| self.values.tip_at(y)).flatten();
        }
        if let Some((_, _, button)) = self.button_at(&places, point) {
            return Some(button.tip.to_owned());
        }
        self.hidden_at(&places, point)
            .map(|_| "Show these lines".to_owned())
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.paint_between(ctx, 1.0);
    }

    fn paint_between(&self, ctx: &mut Paint<'_>, fraction: f32) {
        let places = self.places(ctx.bounds);
        if self.shows_values() {
            self.values.paint(ctx, places.bounds);
            return;
        }
        let panes = self.panes(&places);
        for &(pane, view, editor) in &panes {
            self.paint_editor(ctx, pane, view, editor, fraction);
        }
        // Where the rows are is known once the editors are painted.
        for (pane, view, editor) in panes {
            self.paint_rows(ctx, pane, view, editor);
        }
        self.paint_headers(ctx, &places);
        if !self.look.unified {
            let between = Rect::new(
                places.left.right(),
                places.bounds.y,
                line::THIN,
                places.bounds.height,
            );
            ctx.canvas.fill_rect(between, ctx.theme.line());
        }
        self.paint_plate(ctx, &places);
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.shows_values() {
            return;
        }
        let places = self.places(ctx.bounds);
        let (focused, right) = (ctx.focused, self.focus_right);
        if self.look.unified {
            ctx.forward(places.unified, |child| {
                child.focused = focused;
                self.unified_editor.tick(child, dt);
            });
        } else {
            ctx.forward(places.left, |child| {
                child.focused = focused && !right;
                self.left_editor.tick(child, dt);
            });
            ctx.forward(places.right, |child| {
                child.focused = focused && right;
                self.right_editor.tick(child, dt);
            });
        }
        self.settle();
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let places = self.places(ctx.bounds);
        if let InputEvent::MouseMotion(point) = &event.event {
            let was = self.over;
            self.pointer = *point;
            if !self.shows_values() {
                self.look_at_change(&places);
            }
            // The plate and the folded rows show where the pointer is.
            if self.over.is_some() || was.is_some() || !self.hidden.is_empty() {
                ctx.redraw();
            }
        }
        if let InputEvent::Pointer(pointer) = &event.event
            && pointer.button == MouseButton::Left
            && pointer.phase == Phase::Down
        {
            let point = pointer.position;
            let pressed = if let Some((change, does, _)) = self.button_at(&places, point) {
                self.act(does, change)
            } else if let Some(at) = self.hidden_at(&places, point) {
                self.open_hidden(at);
                true
            } else {
                false
            };
            if pressed {
                ctx.consume();
                ctx.redraw();
                return;
            }
        }

        if let InputEvent::Key {
            key, down: true, ..
        } = &event.event
        {
            let did = match key {
                Key::F5 if event.modifiers.alt => {
                    if event.modifiers.shift {
                        self.prev_hunk();
                    } else {
                        self.next_hunk();
                    }
                    true
                }
                Key::F4 => self.toggle_values(),
                Key::F6 if event.modifiers.alt => {
                    self.focus_other_side();
                    true
                }
                key if self.shows_values() => self.values.key(*key, places.bounds.height),
                _ => false,
            };
            if did {
                ctx.consume();
                ctx.redraw();
                return;
            }
        }
        if self.shows_values() {
            if let InputEvent::Scroll(scroll) = &event.event {
                let body = places.bounds;
                self.values
                    .scroll_by(scroll.pixels(body.size()).y, body.height);
                ctx.consume();
                ctx.redraw();
            }
            return;
        }

        // Every editor hears of the focus, so that each can drop its caret, popups and drags.
        if matches!(event.event, InputEvent::Focus(_)) {
            let focused = ctx.focused;
            for (view, editor) in [
                (places.left, &mut self.left_editor),
                (places.right, &mut self.right_editor),
                (places.unified, &mut self.unified_editor),
            ] {
                ctx.forward(view, |child| {
                    child.focused = focused;
                    editor.event(child, event);
                });
            }
            self.drag_pane = None;
            ctx.redraw();
            return;
        }

        if self.look.unified {
            let focused = ctx.focused;
            ctx.forward(places.unified, |child| {
                child.focused = focused;
                self.unified_editor.event(child, event);
            });
            self.settle();
            ctx.redraw();
            return;
        }

        if let InputEvent::Pointer(pointer) = &event.event
            // A middle press starts autoscroll, not a drag: the pane never sees its release.
            && pointer.phase == Phase::Down
            && pointer.button != MouseButton::Middle
        {
            if places.left.contains(pointer.position) {
                self.focus_right = false;
                self.drag_pane = Some(false);
            } else if places.right.contains(pointer.position) {
                self.focus_right = true;
                self.drag_pane = Some(true);
            }
        }

        // A drag that started in one pane keeps going to it, even once the pointer leaves it.
        let to_right = |point: Vec2| self.drag_pane.unwrap_or_else(|| point.x >= places.right.x);
        let right = match &event.event {
            InputEvent::Pointer(pointer) => to_right(pointer.position),
            InputEvent::MouseMotion(point) => to_right(*point),
            InputEvent::Scroll(_) => event.mouse.x >= places.right.x,
            _ => self.focus_right,
        };
        self.route_to_pane(ctx, event, right, &places);
        if let InputEvent::Pointer(pointer) = &event.event
            && matches!(pointer.phase, Phase::Up | Phase::Cancel)
        {
            self.drag_pane = None;
        }
    }
}
