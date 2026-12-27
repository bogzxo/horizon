//! Rooms between the lines: one host widget mounted between two lines of code (a peek at a definition, a diff,
//! an error, a test). The code opens around it, it takes the pointer and the keyboard when pressed, `Escape`
//! folds it away, it takes at most 40 % of the editor's height and there is no room inside a room.
//!
//! [`CodeEditor::open_room`] has the editor host the widget: it paints, ticks and routes events to it.
//! [`CodeEditor::open_room_space`] only reserves the space, for a host that places a widget of its own over
//! [`CodeEditor::room_bounds`].

use std::cell::Cell;

use super::*;
use crate::Widget;

/// The owner of the room's [`BlockSpace`].
pub const ROOM_OWNER: &str = "editor.room";
/// The most of the editor's height a room takes.
pub const ROOM_MAX_SHARE: f32 = 0.4;

#[derive(Default)]
pub(super) struct Room {
    content: Option<Box<dyn Widget>>,
    open: bool,
    height: f32,
    focused: bool,
    /// The content holds the pointer.
    capturing: bool,
    closed: bool,
    /// The open context menu belongs to the content.
    menu_is_content: Cell<bool>,
    /// This editor is itself in a room.
    pub(super) nested: bool,
}

impl CodeEditor {
    /// Open a room under `line` (0-based) that hosts `content`, `height` px tall or 40 % of the editor if that
    /// is less. The room there was is closed. False, and nothing happens, in an editor that is itself in a room.
    pub fn open_room(&mut self, line: usize, height: f32, content: impl Widget) -> bool {
        let mut content: Box<dyn Widget> = Box::new(content);
        if let Some(editor) =
            (content.as_mut() as &mut dyn std::any::Any).downcast_mut::<CodeEditor>()
        {
            editor.room.nested = true;
        }
        if !self.open_room_space(line, height) {
            return false;
        }
        self.room.content = Some(content);
        self.room.focused = true;
        true
    }

    /// Open the space of a room and leave what is in it to the host.
    pub fn open_room_space(&mut self, line: usize, height: f32) -> bool {
        if self.room.nested {
            return false;
        }
        self.room.content = None;
        self.room.focused = false;
        self.room.capturing = false;
        self.room.open = true;
        self.room.closed = false;
        self.room.height = height.max(0.0);
        let line = line.min(self.doc.line_count().saturating_sub(1));
        let height = match self.painted() {
            Some((bounds, font)) => self.room_height(bounds, &font),
            None => self.room.height,
        };
        self.set_block_space(ROOM_OWNER, line, false, height);
        self.reveal_block_space(ROOM_OWNER);
        true
    }

    /// Fold the room away and give back what was in it.
    pub fn close_room(&mut self) -> Option<Box<dyn Widget>> {
        if !self.room.open {
            return None;
        }
        self.room.open = false;
        self.room.focused = false;
        self.room.capturing = false;
        self.clear_block_space(ROOM_OWNER);
        self.room.content.take()
    }

    /// The line the room is under, followed through edits.
    #[must_use]
    pub fn room_line(&self) -> Option<usize> {
        if !self.room.open {
            return None;
        }
        self.block_spaces()
            .iter()
            .find(|space| space.owner == ROOM_OWNER)
            .map(|space| space.line)
    }

    #[must_use]
    pub fn room_is_open(&self) -> bool {
        self.room.open
    }

    /// Whether the keyboard is in the room.
    #[must_use]
    pub fn room_has_focus(&self) -> bool {
        self.room.open && self.room.focused
    }

    /// Whether a point on the screen is in the room as it was last drawn.
    #[must_use]
    pub fn room_contains(&self, point: Vec2) -> bool {
        let view = self.cache.borrow().painted_view.clone();
        view.and_then(|(bounds, font)| self.room_shown(bounds, &font))
            .is_some_and(|(_, visible)| visible.contains(point))
    }

    /// Whether the user closed the room with `Escape`. Taken once.
    pub fn take_room_closed(&mut self) -> bool {
        std::mem::take(&mut self.room.closed)
    }

    /// The hosted widget, to read or change.
    pub fn room_content_mut<T: Widget>(&mut self) -> Option<&mut T> {
        let content = self.room.content.as_mut()?;
        (content.as_mut() as &mut dyn std::any::Any).downcast_mut()
    }

    /// The hosted widget, to read.
    #[must_use]
    pub fn room_content<T: Widget>(&self) -> Option<&T> {
        let content = self.room.content.as_deref()?;
        (content as &dyn std::any::Any).downcast_ref()
    }

    /// Where the room is, not cut off at the editor's edges; `None` while it is folded away.
    #[must_use]
    pub fn room_bounds(&self, bounds: Rect, font: &Font) -> Option<Rect> {
        if !self.room.open {
            return None;
        }
        self.block_space_bounds(ROOM_OWNER, bounds, font)
    }

    /// The height that fits the cap, in whole rows.
    fn room_height(&self, bounds: Rect, font: &Font) -> f32 {
        let line = self.effective_line_height(font);
        let rows = (bounds.height * ROOM_MAX_SHARE / line).floor().max(1.0);
        self.room.height.min(rows * line)
    }

    /// The room as it shows: its full area and the part of it inside the editor.
    fn room_shown(&self, bounds: Rect, font: &Font) -> Option<(Rect, Rect)> {
        let font = self.editor_font(font);
        let full = self.room_bounds(bounds, &font)?;
        full.intersection(bounds).map(|visible| (full, visible))
    }

    fn forward_to_room(&mut self, ctx: &mut EventCtx, full: Rect, event: &Event) -> bool {
        let focused = self.room.focused && ctx.focused;
        let Some(content) = self.room.content.as_mut() else {
            return false;
        };
        let mut child = ctx.nested(full);
        child.focused = focused;
        content.event(&mut child, event);
        match child.capture_request() {
            Some(capture) => self.room.capturing = capture,
            None => {}
        }
        ctx.absorb(child)
    }

    /// Lets go of what the pointer holds in the room.
    pub(super) fn end_room_drag(&mut self) {
        self.room.capturing = false;
        if let Some(editor) = self.room_content_mut::<CodeEditor>() {
            editor.end_drag();
        } else if let Some(peek) = self.room_content_mut::<PeekView>() {
            peek.code_mut().end_drag();
        }
    }

    fn close_room_by_user(&mut self, ctx: &mut EventCtx) {
        self.close_room();
        self.room.closed = true;
        ctx.redraw();
        ctx.consume();
    }

    /// Route an event to the room. True when the editor's own text must not see it.
    pub(super) fn room_event(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        if !self.room.open {
            return false;
        }
        let escape = matches!(
            event.event,
            InputEvent::Key {
                key: Key::Escape,
                down: true,
                ..
            }
        );
        let shown = self.room_shown(ctx.bounds, &ctx.font);
        // A drag that began in the code stays the code's over the room, and ends there too.
        let codes = !self.room.capturing && (self.dragging || self.minimap_dragging || self.held_bar.is_some());
        match &event.event {
            InputEvent::Pointer(p) if codes && p.phase != Phase::Down => false,
            InputEvent::MouseMotion(_) if codes => false,
            // The code hears of it as well.
            InputEvent::Focus(false) if self.room.capturing => {
                let full = shown.map_or(ctx.bounds, |(full, _)| full);
                self.forward_to_room(ctx, full, event);
                self.room.capturing = false;
                false
            }
            InputEvent::Pointer(p) => {
                let inside = shown.is_some_and(|(_, visible)| visible.contains(p.position));
                if p.phase == Phase::Down {
                    self.room.menu_is_content.set(false);
                    if self.room.focused != inside {
                        self.room.focused = inside;
                        ctx.redraw();
                    }
                    if !inside {
                        return false;
                    }
                    ctx.focus();
                }
                if !inside && !self.room.capturing {
                    return false;
                }
                let full = shown.map_or(ctx.bounds, |(full, _)| full);
                self.forward_to_room(ctx, full, event);
                if p.phase == Phase::Cancel {
                    self.room.capturing = false;
                }
                if self.room_content_mut::<PeekView>().is_some_and(PeekView::take_closes) {
                    self.close_room_by_user(ctx);
                    return true;
                }
                // The wheel's button keeps its root autoscroll.
                if p.phase == Phase::Down && p.button != MouseButton::Middle {
                    ctx.consume();
                }
                true
            }
            InputEvent::MouseMotion(point) => match shown {
                Some((full, visible)) if visible.contains(*point) || self.room.capturing => {
                    self.forward_to_room(ctx, full, event);
                    true
                }
                _ => false,
            },
            InputEvent::Scroll(_) => match shown {
                // What the content has no use for scrolls the code.
                Some((full, visible)) if visible.contains(event.mouse) => {
                    self.forward_to_room(ctx, full, event)
                }
                _ => false,
            },
            InputEvent::Key { .. }
            | InputEvent::Text(_)
            | InputEvent::Paste(_)
            | InputEvent::Composition { .. }
                if self.room.focused && self.room.content.is_some() =>
            {
                let full = shown.map_or(ctx.bounds, |(full, _)| full);
                let taken = self.forward_to_room(ctx, full, event);
                if !taken && escape {
                    self.close_room_by_user(ctx);
                }
                // What the content did not take goes on to the parents, never into this text.
                true
            }
            InputEvent::Key { .. }
                if escape
                    && ctx.focused
                    && !self.find.open
                    && self.services.completions().is_empty()
                    && self.prediction.is_none()
                    && !self.doc.has_extra_carets() =>
            {
                self.close_room_by_user(ctx);
                true
            }
            _ => false,
        }
    }

    pub(super) fn tick_room(&mut self, ctx: &mut EventCtx, dt: f32) {
        if !self.room.open {
            return;
        }
        if ctx.bounds.height > 0.0 {
            let font = self.editor_font(&ctx.font);
            let height = self.room_height(ctx.bounds, &font);
            if let Some(line) = self.room_line() {
                self.set_block_space(ROOM_OWNER, line, false, height);
            }
        }
        let shown = self.room_shown(ctx.bounds, &ctx.font);
        let focused = self.room.focused && ctx.focused;
        if let (Some((full, _)), Some(content)) = (shown, self.room.content.as_mut()) {
            let mut child = ctx.nested(full);
            child.focused = focused;
            content.tick(&mut child, dt);
            ctx.absorb(child);
        }
    }

    pub(super) fn paint_room(&self, ctx: &mut Paint<'_>) {
        let Some((full, visible)) = self.room_shown(ctx.bounds, ctx.font) else {
            return;
        };
        let theme = ctx.theme;
        ctx.canvas.clipped(visible, |canvas| {
            canvas.fill_rect(full, theme.field());
        });
        if let Some(content) = self.room.content.as_ref() {
            let (font, viewport, scale) = (ctx.font, ctx.viewport, ctx.scale);
            let focused = ctx.focused && self.room.focused;
            let (hovered, pressed, enabled) = (ctx.hovered, ctx.pressed, ctx.enabled);
            ctx.canvas.clipped(visible, |canvas| {
                content.paint(&mut Paint {
                    canvas,
                    font,
                    theme,
                    bounds: full,
                    viewport,
                    scale,
                    focused,
                    hovered,
                    pressed,
                    enabled,
                });
            });
        }
        let edge = if self.room_has_focus() && ctx.focused {
            theme.accent
        } else {
            theme.line()
        };
        ctx.canvas.clipped(ctx.bounds, |canvas| {
            canvas.fill_rect(Rect::new(full.x, full.y, full.width, 1.0), edge);
            canvas.fill_rect(Rect::new(full.x, full.bottom() - 1.0, full.width, 1.0), edge);
        });
    }

    /// The content under `point`, with the room's area.
    pub(super) fn room_content_at(&self, bounds: Rect, point: Vec2) -> Option<(&dyn Widget, Rect)> {
        let content = self.room.content.as_deref()?;
        let font = self.cache.borrow().painted_view.clone()?.1;
        let full = self.room_bounds(bounds, &font)?;
        (full.contains(point) && bounds.contains(point)).then_some((content, full))
    }

    /// The content while the keyboard is in it.
    pub(super) fn focused_room_content(&self) -> Option<&dyn Widget> {
        if !self.room_has_focus() {
            return None;
        }
        self.room.content.as_deref()
    }

    /// The menu entries of the content under `point`, remembered as the content's.
    pub(super) fn room_menu(
        &self,
        bounds: Rect,
        point: Vec2,
    ) -> Option<Vec<crate::ContextMenuEntry>> {
        let found = self.room_content_at(bounds, point);
        self.room.menu_is_content.set(found.is_some());
        found.map(|(content, full)| content.context_menu_at(full, point))
    }

    pub(super) fn room_menu_action(&mut self, id: &str, ctx: &mut EventCtx) -> Option<bool> {
        if !self.room.menu_is_content.get() {
            return None;
        }
        let (full, _) = self.room_shown(ctx.bounds, &ctx.font)?;
        let content = self.room.content.as_mut()?;
        let mut child = ctx.nested(full);
        let handled = content.on_context_menu_action(id, &mut child);
        ctx.absorb(child);
        Some(handled)
    }

    pub(super) fn room_theme_changed(&mut self, theme: &crate::Theme) {
        if let Some(content) = self.room.content.as_mut() {
            content.theme_changed(theme);
        }
    }

    pub(super) fn room_scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        if let Some(content) = self.room.content.as_mut() {
            content.scale_changed(ui_scale, display_scale);
        }
    }
}

#[cfg(test)]
mod tests {
    use horizon_input::{Modifiers, Pointer};

    use super::*;

    const BOUNDS: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);

    fn send(editor: &mut CodeEditor, event: InputEvent, mouse: Vec2, modifiers: Modifiers) {
        let mut ctx = EventCtx::new(BOUNDS, BOUNDS, true, false, false, true, Font::mono());
        editor.event(&mut ctx, &Event { time: 0.0, event, modifiers, mouse });
    }

    fn pointer(editor: &mut CodeEditor, phase: Phase, at: Vec2) {
        let event = InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left));
        send(editor, event, at, Modifiers::default());
    }

    /// An editor with another one in a room under its fourth line, a row of its text, and the room's middle.
    fn with_room() -> (CodeEditor, impl Fn(usize) -> Vec2, Vec2) {
        let mut editor = CodeEditor::new("a row of the code\n".repeat(60));
        assert!(editor.open_room(3, 160.0, CodeEditor::new("a row of the room = 5;\n".repeat(30))));
        let mut ctx = EventCtx::new(BOUNDS, BOUNDS, true, false, false, true, Font::mono());
        editor.tick(&mut ctx, 0.016);
        assert_eq!(editor.scroll_pixels(), 0.0);
        let row = editor.effective_line_height(&editor.editor_font(&Font::mono()));
        let (full, _) = editor.room_shown(BOUNDS, &Font::mono()).expect("a room");
        (editor, move |line| Vec2::new(150.0, row * (line as f32 + 0.5)), full.center())
    }

    fn chosen(editor: &CodeEditor) -> (usize, usize) {
        (editor.document().anchor().line, editor.document().caret().line)
    }

    #[test]
    fn the_code_takes_drags_after_one_in_the_room_was_cancelled() {
        let (mut editor, line, middle) = with_room();
        pointer(&mut editor, Phase::Down, middle);
        pointer(&mut editor, Phase::Move, middle + Vec2::new(0.0, 30.0));
        assert!(editor.room.capturing);
        pointer(&mut editor, Phase::Cancel, middle);
        assert!(!editor.room.capturing);
        pointer(&mut editor, Phase::Up, middle);
        pointer(&mut editor, Phase::Down, line(0));
        pointer(&mut editor, Phase::Move, line(3));
        assert_eq!(chosen(&editor), (0, 3));
        pointer(&mut editor, Phase::Up, line(3));
    }

    #[test]
    fn a_drag_of_the_code_ends_over_the_room() {
        for end in [Phase::Up, Phase::Cancel] {
            let (mut editor, line, middle) = with_room();
            pointer(&mut editor, Phase::Down, line(0));
            pointer(&mut editor, Phase::Move, line(2));
            pointer(&mut editor, Phase::Move, middle);
            pointer(&mut editor, end, middle);
            let before = chosen(&editor);
            assert_eq!(before.0, 0);
            pointer(&mut editor, Phase::Move, line(1));
            assert_eq!(chosen(&editor), before, "{end:?}");
        }
    }

    #[test]
    fn a_lost_focus_ends_a_drag_in_the_room() {
        for forgotten in [false, true] {
            let (mut editor, _, middle) = with_room();
            pointer(&mut editor, Phase::Down, middle);
            pointer(&mut editor, Phase::Move, middle + Vec2::new(0.0, 20.0));
            if forgotten {
                editor.end_drag();
            } else {
                send(&mut editor, InputEvent::Focus(false), middle, Modifiers::default());
            }
            let inside = |editor: &mut CodeEditor| {
                let room = editor.room_content_mut::<CodeEditor>().expect("an editor");
                (room.document().anchor(), room.document().caret())
            };
            let before = inside(&mut editor);
            pointer(&mut editor, Phase::Move, middle + Vec2::new(0.0, -40.0));
            assert_eq!(inside(&mut editor), before, "forgotten {forgotten}");
        }
    }
}
