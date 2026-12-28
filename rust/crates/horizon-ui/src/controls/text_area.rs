//! A field with several lines that is as high as its text, such as the message of a commit. Inside it is a small code editor, so
//! the caret, selecting and Undo are those of a file.

use std::ops::Range;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, Modifiers, Phase};
use horizon_text::TextPosition;

use crate::accessibility::{AccessNode, Role};
use crate::editor::CodeEditor;
use crate::look::{State, parts, text};
use crate::{Action, ContextMenuEntry, Cursor, EventCtx, Paint, Theme, Widget};

/// It grows up to this many rows and scrolls from there on.
const MOST_ROWS: usize = 10;
const PAD_X: f32 = 9.0;
const PAD_Y: f32 = 6.0;
const LEAST_HEIGHT: f32 = 32.0;

/// A field for a text of several lines. [`Action::Changed`] says that it is another one now.
///
/// Keys that it does nothing with, such as the one that saves a file, go on to the window.
pub struct TextArea {
    code: CodeEditor,
    font: Font,
    /// What it says while nothing is in it.
    pub hint: String,
    pub most_rows: usize,
    /// It stands on a larger control, so it has no ground and no edge.
    is_bare: bool,
    /// The text that was shown or told last, and what the document was then.
    known: (String, u64),
    /// Whose text it is.
    of: String,
}

impl Default for TextArea {
    fn default() -> Self {
        Self::new("")
    }
}

impl TextArea {
    pub fn new(hint: impl Into<String>) -> Self {
        let mut code = CodeEditor::new("");
        code.highlight = false;
        code.check_syntax = false;
        code.line_numbers = false;
        code.scroll_past_end = false;
        code.sticky_scroll = false;
        code.set_word_wrap(true);
        code.set_minimap(false);
        code.set_ligatures(false);
        code.set_indent_guides(false);
        code.set_bracket_scope_guides(false);
        code.set_highlight_todos(false);
        code.set_in_a_field(true);
        code.set_gutter_interactive(false);
        // Tab goes on to the next part, a text in a field has no indents.
        code.set_tab_moves_focus(true);
        code.document_mut().set_close_pairs(false);
        code.set_font_size(text::SIDE);
        let version = code.document().version();
        Self {
            code,
            font: Font::ui(),
            hint: hint.into(),
            most_rows: MOST_ROWS,
            is_bare: false,
            known: (String::new(), version),
            of: String::new(),
        }
    }

    /// One without a ground of its own, for a larger control that has several things on its own. Its letters are `px` high and its
    /// rows `row`, and it has as many of them as there are.
    #[must_use]
    pub fn bare(mut self, px: f32, row: f32) -> Self {
        self.code.set_font_size(px);
        self.code.set_line_spacing(row / px);
        self.most_rows = usize::MAX;
        self.is_bare = true;
        self
    }

    pub fn set_font(&mut self, font: Font) {
        self.font = font;
    }

    /// What is in it.
    pub fn text(&self) -> &str {
        &self.known.0
    }

    pub const fn is_read_only(&self) -> bool {
        self.code.read_only
    }

    pub const fn set_read_only(&mut self, is_read_only: bool) {
        self.code.read_only = is_read_only;
    }

    /// Shows a text, with the caret at its end. `of` is what it belongs to: with another one the field begins anew, and any other
    /// change can be undone. Nothing happens with the text that it has.
    pub fn show(&mut self, text: &str, of: &str) {
        if self.of != of {
            of.clone_into(&mut self.of);
            return self.set_text(text);
        } else if self.known.0 != text {
            self.code.document_mut().replace(text);
        } else {
            return;
        }
        self.known = (text.to_owned(), self.code.document().version());
        self.go_to_end();
    }

    /// Another text, with the caret at its end. There is nothing to undo in it.
    pub fn set_text(&mut self, text: &str) {
        self.code.set_text(text);
        self.code.document_mut().set_close_pairs(false);
        self.known = (text.to_owned(), self.code.document().version());
        self.go_to_end();
    }

    /// The text, after which it is empty.
    pub fn take(&mut self) -> String {
        let text = std::mem::take(&mut self.known.0);
        self.set_text("");
        text
    }

    /// Writes where the caret is, in place of what is selected.
    pub fn insert(&mut self, text: &str) {
        self.code.insert_text(text);
        self.has_changed();
    }

    /// Writes in place of a part of the text, which is one step to undo.
    pub fn put(&mut self, there: Range<usize>, text: &str) {
        let document = self.code.document_mut();
        let [from, to] = [there.start, there.end].map(|at| document.position_of(at));
        document.select(from, to);
        self.insert(text);
    }

    /// The word that ends at the caret, back to the white space before it, as bytes of the text. There is none while something is
    /// selected.
    pub fn word(&self) -> Range<usize> {
        let document = self.code.document();
        let caret = document.offset_of(document.caret()).min(self.known.0.len());
        if document.has_selection() {
            return caret..caret;
        }
        let blank = self.known.0[..caret].char_indices().rfind(|(_, letter)| letter.is_whitespace());
        blank.map_or(0, |(at, letter)| at + letter.len_utf8())..caret
    }

    /// Has another text from here on, with the caret at its start. Undo doesn't bring back the one before.
    pub fn begin(&mut self, text: &str) {
        self.code.set_text(text);
        self.code.document_mut().set_close_pairs(false);
        self.known = (text.to_owned(), self.code.document().version());
        self.go_to_start();
    }

    /// Takes over what was typed. True when the text is another one.
    fn has_changed(&mut self) -> bool {
        let document = self.code.document();
        if document.version() == self.known.1 {
            return false;
        }
        let known = (document.text(), document.version());
        let has_changed = known.0 != self.known.0;
        self.known = known;
        has_changed
    }

    fn end(&self) -> TextPosition {
        let document = self.code.document();
        let line = document.line_count().saturating_sub(1);
        TextPosition::new(line, document.line_at(line).len())
    }

    pub fn go_to_start(&mut self) {
        self.code
            .document_mut()
            .move_to(TextPosition::new(0, 0), false);
    }

    pub fn go_to_end(&mut self) {
        let end = self.end();
        self.code.document_mut().move_to(end, false);
    }

    /// Whether what is written now begins a line.
    pub fn is_at_line_start(&self) -> bool {
        self.code.document().selection_start().column == 0
    }

    /// The line with the caret, counted from 0.
    pub fn caret_line(&self) -> usize {
        self.code.document().caret().line
    }

    /// Whether Up is pressed at the beginning of the text or Down at its end, for a program that brings back older texts with that.
    pub fn leaves_with(&self, key: Key, modifiers: Modifiers) -> bool {
        let is_plain = !modifiers.shift && !modifiers.alt && !modifiers.primary();
        let document = self.code.document();
        is_plain
            && !document.has_selection()
            && match key {
                Key::Up => document.caret() == TextPosition::new(0, 0),
                Key::Down => document.caret() == self.end(),
                _ => false,
            }
    }

    /// Whether it does something with this key.
    fn takes(key: Key, modifiers: Modifiers) -> bool {
        let edits = matches!(
            key,
            Key::Left | Key::Right | Key::Home | Key::End | Key::Backspace | Key::Delete
        );
        if modifiers.primary() {
            let is_command = matches!(
                key,
                Key::A | Key::C | Key::V | Key::X | Key::Z | Key::Y | Key::Insert
            );
            return edits || is_command;
        }
        let moves = matches!(key, Key::Up | Key::Down | Key::PageUp | Key::PageDown);
        let writes = matches!(key, Key::Enter | Key::KeypadEnter | Key::Insert);
        edits || (!modifiers.alt && (moves || writes))
    }

    // --- Where the text is ---

    /// What is free on each side of the text.
    const fn edge(&self) -> Vec2 {
        if self.is_bare { Vec2::ZERO } else { Vec2::new(PAD_X, PAD_Y) }
    }

    fn row_height(&self) -> f32 {
        self.code.effective_line_height(&self.font)
    }

    fn rows(&self, width: f32) -> usize {
        let inner = Rect::new(0.0, 0.0, (width - self.edge().x * 2.0).max(0.0), LEAST_HEIGHT);
        self.code.rows_in(inner, &self.font).max(1)
    }

    /// As high as the text needs, but no higher than `most`.
    pub fn height(&self, width: f32, most: f32) -> f32 {
        let rows = self.rows(width).min(self.most_rows) as f32;
        let height = rows * self.row_height() + self.edge().y * 2.0;
        let least = if self.is_bare { self.row_height() } else { LEAST_HEIGHT };
        height.min(most).max(least)
    }

    fn rows_shown(&self, field: Rect) -> usize {
        let fitting = (field.height - self.edge().y * 2.0) / self.row_height() + 0.01;
        self.rows(field.width)
            .min(fitting.floor().max(1.0) as usize)
    }

    fn scrolls(&self, field: Rect) -> bool {
        self.rows(field.width) > self.rows_shown(field)
    }

    /// What is seen of the text, and the room the editor thinks it has. An editor scrolls until two rows are free below the text,
    /// so one that has all its rows on show gets those two on top, and has nothing to scroll.
    fn rooms(&self, field: Rect) -> (Rect, Rect) {
        let shown = self.rows_shown(field) as f32 * self.row_height();
        // A field that is higher than its text begins at the top.
        let most = if self.is_bare { 0.0 } else { PAD_Y.max((LEAST_HEIGHT - self.row_height()) * 0.5) };
        let top = field.y + ((field.height - shown) * 0.5).clamp(0.0, most);
        let width = (field.width - self.edge().x * 2.0).max(0.0);
        let seen = Rect::new(field.x + self.edge().x, top, width, shown);
        let height = if self.scrolls(field) {
            shown
        } else {
            shown + self.row_height() * 2.0
        };
        (seen, Rect { height, ..seen })
    }

    /// Runs the editor as if it were a widget of its own, and says what came of it.
    fn with<R>(
        &mut self,
        ctx: &mut EventCtx,
        act: impl FnOnce(&mut CodeEditor, &mut EventCtx) -> R,
    ) -> R {
        let (_, room) = self.rooms(ctx.bounds);
        let mut child = ctx.nested(room);
        child.font = self.font.clone();
        let done = act(&mut self.code, &mut child);
        // What the editor says is about a file.
        child.take_actions();
        ctx.absorb(child);
        if self.has_changed() {
            ctx.emit(Action::Changed);
            ctx.relayout();
        }
        done
    }
}

impl Widget for TextArea {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let role = if self.is_read_only() {
            Role::Document
        } else {
            Role::MultilineTextInput
        };
        Some(AccessNode::new(role, &*self.hint, bounds).with_value(self.text()))
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.code.background = Some(if self.is_bare { theme.panel() } else { theme.field() });
        self.code.theme_changed(theme);
    }

    fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        self.code.scale_changed(ui_scale, display_scale);
    }

    fn prepare_measure(&mut self, _font: &Font) -> bool {
        self.code.prepare_measure(&self.font)
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x, self.height(available.x, f32::INFINITY))
    }

    fn focusable(&self) -> bool {
        true
    }

    fn accepts_text(&self) -> bool {
        !self.code.read_only
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn accepts_scroll_in(&self, bounds: Rect) -> bool {
        self.scrolls(bounds)
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        bounds.contains(point).then_some(Cursor::Text)
    }

    fn context_menu_at(&self, bounds: Rect, point: Vec2) -> Vec<ContextMenuEntry> {
        self.code.context_menu_at(self.rooms(bounds).1, point)
    }

    fn on_context_menu_action(&mut self, id: &str, ctx: &mut EventCtx) -> bool {
        self.with(ctx, |code, ctx| code.on_context_menu_action(id, ctx))
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.with(ctx, |code, ctx| code.tick(ctx, dt));
        if !self.scrolls(ctx.bounds) && self.code.scroll_pixels() != 0.0 {
            self.code.set_scroll_pixels(0.0);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let mut event = event.clone();
        match &mut event.event {
            InputEvent::Key { key, .. } if !Self::takes(*key, event.modifiers) => return,
            // With the key for commands the wheel makes code larger, which this isn't.
            InputEvent::Scroll(_) if event.modifiers.primary() || !self.scrolls(ctx.bounds) => {
                return;
            }
            // A press on the edge of the field is one on the letter beside it.
            InputEvent::Pointer(pointer) if pointer.phase == Phase::Down => {
                let (seen, _) = self.rooms(ctx.bounds);
                let last = (seen.max() - Vec2::ONE).max(seen.min());
                pointer.position = pointer.position.clamp(seen.min(), last);
            }
            _ => {}
        }
        self.with(ctx, |code, ctx| code.event(ctx, &event));
    }

    fn interpolating(&self) -> bool {
        self.code.interpolating()
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.paint_between(ctx, 1.0);
    }

    fn paint_between(&self, ctx: &mut Paint<'_>, fraction: f32) {
        let (t, field) = (ctx.theme, ctx.bounds);
        let state = if ctx.focused {
            State::Pressed
        } else {
            State::Rest
        };
        if !self.is_bare {
            parts::field(ctx.canvas, t, field, true, state);
        }
        let (seen, room) = self.rooms(field);
        let Paint {
            viewport,
            scale,
            focused,
            hovered,
            pressed,
            enabled,
            ..
        } = *ctx;
        ctx.canvas.clipped(seen, |canvas| {
            let mut child = Paint {
                canvas,
                font: &self.font,
                theme: t,
                bounds: room,
                viewport,
                scale,
                focused,
                hovered,
                pressed,
                enabled,
            };
            self.code.paint_between(&mut child, fraction);
        });
        if self.known.0.is_empty() {
            let line = Rect::new(
                seen.x + 1.0,
                seen.y,
                (seen.width - 4.0).max(0.0),
                self.row_height(),
            );
            parts::word(
                ctx.canvas,
                &Font::ui(),
                line,
                &self.hint,
                self.code.font_size(),
                t.quiet(),
            );
        }
    }
}
