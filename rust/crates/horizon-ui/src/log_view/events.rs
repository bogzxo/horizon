//! What the pointer and the keys do with a log.

use glam::Vec2;
use horizon_core::Rect;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, Pointer, ScrollUnit};

use super::{BAR, Held, LogView, Place};
use crate::look::{space, text};
use crate::{Action, EventCtx, Widget};

/// How fast it scrolls while text is marked beyond its edge, in heights of the way out per second.
const PULL: f32 = 8.0;
/// The time between two presses that belong together.
const AGAIN: f64 = 0.4;

impl LogView {
    pub(super) fn go_on(&mut self, ctx: &mut EventCtx, dt: f32) {
        let bounds = ctx.bounds;
        let wide = self.inside(bounds).width;
        if wide != self.width {
            // The line at the upper edge stays there while the window is made wider.
            let kept = self
                .row_at(self.inside(bounds), bounds.y)
                .filter(|_| !self.follows);
            self.width = wide;
            self.break_all();
            if let Some((number, _)) = kept
                && let Some(top) = self.kept(number).map(|kept| kept.top)
            {
                self.scroll_y = space::NEAR + top as f32 * self.high;
            }
            ctx.redraw();
        }
        let most = self.max_scroll(bounds.height);
        if let Some(Held::Marks { .. }) = self.held
            && let Some(point) = self.pointer
        {
            let above = (bounds.y - point.y).max(0.0);
            let below = (point.y - bounds.bottom()).max(0.0);
            if above + below > 0.0 {
                self.scroll_to(self.scroll_y + (below - above) * PULL * dt, most);
                self.mark_to(bounds, point);
                ctx.request_smooth();
                ctx.redraw();
            }
        }
        if self.scroll_ease.needs_frame() || self.scroll_ease.goal.is_some() {
            self.scroll_ease.clamp(most);
            self.scroll_ease.take_needs_frame();
            let next = self.scroll_ease.step(self.scroll_y, dt, 1.0);
            if next != self.scroll_y {
                self.scroll_to(next, most);
                ctx.redraw();
            }
            if self.scroll_ease.needs_frame() || self.scroll_ease.goal.is_some() {
                ctx.request_smooth();
            }
        }
        let wanted = if self.follows {
            most
        } else {
            self.scroll_y.min(most)
        };
        if wanted != self.scroll_y {
            self.scroll_y = wanted;
            ctx.redraw();
        }
        if let Some(place) = self.prompt_place(bounds) {
            let font = self.font.clone();
            if let Some(prompt) = &mut self.prompt {
                ctx.forward(place, |child| {
                    child.font = font;
                    prompt.field.tick(child, dt);
                });
            }
        }
    }

    /// Scrolls there. At the end it goes on with what comes.
    fn scroll_to(&mut self, y: f32, most: f32) {
        self.scroll_y = y.clamp(0.0, most);
        self.follows = self.scroll_y >= most - 1.0;
    }

    pub(super) fn mark_all(&mut self) {
        let last = self.last();
        self.anchor = Place {
            line: self.first,
            byte: 0,
        };
        self.caret = Place {
            line: last,
            byte: self.kept(last).map_or(0, |kept| kept.line.says.len()),
        };
    }

    /// The word around a place, or the run of other characters.
    fn word_at(&self, place: Place) -> [Place; 2] {
        let Some(kept) = self.kept(place.line) else {
            return [place, place];
        };
        let says = &kept.line.says;
        let is_word = |character: char| character.is_alphanumeric() || character == '_';
        let (before, after) = says.split_at_checked(place.byte).unwrap_or((says, ""));
        let next = after.chars().next().or_else(|| before.chars().next_back());
        let belongs = |character: &char| {
            next.is_some_and(|next| {
                is_word(next) == is_word(*character) && !character.is_whitespace()
            })
        };
        let back: usize = before
            .chars()
            .rev()
            .take_while(belongs)
            .map(char::len_utf8)
            .sum();
        let on: usize = after.chars().take_while(belongs).map(char::len_utf8).sum();
        [place.byte - back, place.byte + on].map(|byte| Place { byte, ..place })
    }

    /// Marks to where the pointer is, by whole words if a double click began it.
    fn mark_to(&mut self, bounds: Rect, point: Vec2) {
        let Some(place) = self.place_at(bounds, point) else {
            return;
        };
        self.caret = place;
        if let Some(Held::Marks { word: Some(word) }) = self.held {
            let [from, to] = self.word_at(place);
            (self.anchor, self.caret) = if from < word[0] {
                (word[1], from)
            } else {
                (word[0], to.max(word[1]))
            };
        }
    }

    fn press(&mut self, ctx: &mut EventCtx, event: &Event, point: Vec2) {
        let bounds = ctx.bounds;
        if point.x >= bounds.right() - BAR
            && !self.is_in_page
            && let Some(thumb) = self.thumb(bounds)
        {
            let is_on = (thumb.y..thumb.bottom()).contains(&point.y);
            let below = if is_on {
                point.y - thumb.y
            } else {
                thumb.height * 0.5
            };
            self.held = Some(Held::Bar(below));
            self.drag_bar(bounds, point, below);
            return;
        }
        let Some(place) = self.place_at(bounds, point) else {
            return;
        };
        let is_again = event.time - self.last_press.0 <= AGAIN && self.caret.line == place.line;
        let times = if is_again {
            self.last_press.1 % 3 + 1
        } else {
            1
        };
        self.last_press = (event.time, times);
        let mut word = None;
        match times {
            1 if event.modifiers.shift => self.caret = place,
            1 => (self.anchor, self.caret) = (place, place),
            2 => {
                let around = self.word_at(place);
                [self.anchor, self.caret] = around;
                word = Some(around);
            }
            _ => {
                let whole = self.kept(place.line).map_or(0, |kept| kept.line.says.len());
                [self.anchor, self.caret] = [0, whole].map(|byte| Place { byte, ..place });
                word = Some([self.anchor, self.caret]);
            }
        }
        self.held = Some(Held::Marks { word });
    }

    fn drag_bar(&mut self, bounds: Rect, point: Vec2, below: f32) {
        let Some(thumb) = self.thumb(bounds) else {
            return;
        };
        let room = (bounds.height - space::HAIR * 2.0 - thumb.height).max(1.0);
        let share = (point.y - below - bounds.y - space::HAIR) / room;
        let most = self.max_scroll(bounds.height);
        self.scroll_ease.stop();
        self.scroll_to(share.clamp(0.0, 1.0) * most, most);
    }

    /// Hands something to the field at the prompt. True when the field took it.
    fn ask(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let Some(place) = self.prompt_place(ctx.bounds) else {
            return false;
        };
        let font = self.font.clone();
        let Some(prompt) = &mut self.prompt else {
            return false;
        };
        let mut child = ctx.nested(place);
        child.font = font;
        prompt.field.event(&mut child, event);
        let actions = child.take_actions();
        let is_taken = ctx.absorb(child);
        let is_new = |action: &Action| matches!(action, Action::Changed | Action::Submitted(_));
        if actions.iter().any(is_new) {
            self.follow();
        }
        for action in actions {
            if let Action::Submitted(said) = action {
                self.set_typed("");
                if !said.trim().is_empty() {
                    ctx.emit(Action::Submitted(said));
                }
            } else {
                ctx.emit(action);
            }
        }
        ctx.redraw();
        is_taken
    }

    /// Brings back what was typed before, or after that.
    fn recall(&mut self, is_older: bool) -> bool {
        let Some(prompt) = &mut self.prompt else {
            return false;
        };
        let many = prompt.history.len();
        let at = match (prompt.at, is_older) {
            (None, true) => many.checked_sub(1),
            (Some(at), true) => Some(at.saturating_sub(1)),
            (Some(at), false) if at + 1 < many => Some(at + 1),
            (Some(_), false) => None,
            (None, false) => return true,
        };
        if prompt.at.is_none() {
            prompt.draft = prompt.field.text().to_owned();
        }
        let said = match at {
            Some(at) => prompt.history[at].clone(),
            None => std::mem::take(&mut prompt.draft),
        };
        self.set_typed(&said);
        if let Some(prompt) = &mut self.prompt {
            prompt.at = at;
        }
        true
    }

    fn move_pointer(&mut self, ctx: &mut EventCtx, event: &Event, point: Vec2) {
        self.pointer = Some(point);
        match self.held {
            Some(Held::Marks { .. }) => self.mark_to(ctx.bounds, point),
            Some(Held::Bar(below)) => self.drag_bar(ctx.bounds, point, below),
            Some(Held::Prompt) => {
                self.ask(ctx, event);
            }
            Some(Held::Fold) => {}
            None => {
                let over = self.link_at(ctx.bounds, point);
                let over_fold = self.is_fold_at(ctx.bounds, point);
                if over != self.over_link || over_fold != self.over_fold {
                    (self.over_link, self.over_fold) = (over, over_fold);
                    ctx.redraw();
                }
                return;
            }
        }
        ctx.consume();
        ctx.redraw();
    }

    fn take_pointer(&mut self, ctx: &mut EventCtx, event: &Event, pointer: &Pointer) {
        let point = pointer.position;
        match pointer.phase {
            Phase::Down if ctx.bounds.contains(point) => {
                ctx.focus();
                let prompt = self.prompt_place(ctx.bounds);
                if prompt.is_some_and(|prompt| point.y >= prompt.y && point.x < prompt.right()) {
                    self.held = Some(Held::Prompt);
                    self.unmark();
                    self.ask(ctx, event);
                } else if self.is_fold_at(ctx.bounds, point) {
                    self.held = Some(Held::Fold);
                } else {
                    self.press(ctx, event, point);
                }
                ctx.capture();
            }
            Phase::Up | Phase::Cancel if self.held.is_some() => {
                match self.held.take() {
                    Some(Held::Prompt) => {
                        self.ask(ctx, event);
                    }
                    Some(Held::Fold) if pointer.phase == Phase::Up && self.is_fold_at(ctx.bounds, point) => {
                        self.folding.is_open = !self.folding.is_open;
                        ctx.emit(Action::Changed);
                        ctx.relayout();
                    }
                    Some(Held::Marks { .. }) if pointer.phase == Phase::Up && !self.has_mark() => {
                        self.over_link = self.link_at(ctx.bounds, point);
                        if let Some(lead) = &self.over_link {
                            ctx.emit(Action::Selected((lead.line - self.first) as usize));
                        }
                    }
                    _ => {}
                }
                ctx.release();
            }
            _ => return,
        }
        ctx.consume();
        ctx.redraw();
    }

    fn take_key(&mut self, ctx: &mut EventCtx, event: &Event, key: Key) {
        let page = (ctx.bounds.height - self.high).max(self.high);
        let most = self.max_scroll(ctx.bounds.height);
        let has_prompt = self.prompt.is_some();
        let primary = event.modifiers.primary();
        match key {
            Key::C if primary && self.has_mark() => ctx.copy_text(self.marked()),
            Key::A if primary && self.typed().is_empty() => self.mark_all(),
            Key::Escape if self.has_mark() => self.unmark(),
            // The page scrolls, and goes on with everything else.
            _ if self.is_in_page && !has_prompt => return,
            Key::PageUp => self.scroll_to(self.scroll_y - page, most),
            Key::PageDown => self.scroll_to(self.scroll_y + page, most),
            Key::Home if primary || !has_prompt => self.scroll_to(0.0, most),
            Key::End if primary || !has_prompt => self.scroll_to(most, most),
            Key::Up | Key::Down if has_prompt => {
                self.recall(key == Key::Up);
            }
            Key::Up => self.scroll_to(self.scroll_y - self.high, most),
            Key::Down => self.scroll_to(self.scroll_y + self.high, most),
            _ => {
                self.ask(ctx, event);
                return;
            }
        }
        self.scroll_ease.stop();
        ctx.consume();
        ctx.redraw();
    }

    pub(super) fn take(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::MouseMotion(point) => self.move_pointer(ctx, event, *point),
            InputEvent::Pointer(pointer) if pointer.button == MouseButton::Left => {
                self.take_pointer(ctx, event, pointer);
            }
            InputEvent::Scroll(scroll) if !self.is_in_page && ctx.bounds.contains(event.mouse) => {
                let most = self.max_scroll(ctx.bounds.height);
                if scroll.unit == ScrollUnit::Lines {
                    let by = -scroll.delta.y * 3.0 * self.high;
                    self.scroll_ease.wheel(self.scroll_y, by, most);
                    // Going up lets go of the end at once, or it would pull back.
                    self.follows &= by >= 0.0;
                    ctx.request_smooth();
                } else {
                    self.scroll_ease.stop();
                    self.scroll_to(self.scroll_y - scroll.pixels(ctx.bounds.size()).y, most);
                    ctx.redraw();
                }
                ctx.consume();
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => self.take_key(ctx, event, *key),
            _ if ctx.focused => {
                self.ask(ctx, event);
            }
            _ => {}
        }
    }
}

/// The size of the text, for a program that places something beside it.
impl LogView {
    pub const TEXT: f32 = text::SIDE;
}
