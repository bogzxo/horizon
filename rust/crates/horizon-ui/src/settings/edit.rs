//! A line of text being typed into, the editing inside the settings page's search, number, text and list boxes.
use glam::Vec2;
use horizon_graphics::Font;
use horizon_input::{Key, Modifiers};

use crate::commands::CaretReach;

fn byte_at(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(at, _)| at)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// One line of text with a caret and an optional selection, positions counted in characters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineEdit {
    text: String,
    caret: usize,
    anchor: Option<usize>,
    /// Where the line is scrolled to in pixels, kept so the caret is in sight.
    pub scroll: f32,
}

impl LineEdit {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let caret = text.chars().count();
        Self {
            text,
            caret,
            anchor: None,
            scroll: 0.0,
        }
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn len(&self) -> usize {
        self.text.chars().count()
    }
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
    pub fn caret(&self) -> usize {
        self.caret
    }
    /// Replaces the text with the caret at its end.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.caret = self.len();
        self.anchor = None;
        self.scroll = 0.0;
    }
    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.caret = self.len();
    }
    /// The selection as a range of characters, `None` for none.
    pub fn selection(&self) -> Option<(usize, usize)> {
        self.anchor
            .filter(|anchor| *anchor != self.caret)
            .map(|anchor| (anchor.min(self.caret), anchor.max(self.caret)))
    }
    pub fn selected_text(&self) -> &str {
        match self.selection() {
            Some((from, to)) => &self.text[byte_at(&self.text, from)..byte_at(&self.text, to)],
            None => "",
        }
    }
    fn delete_selection(&mut self) -> bool {
        let Some((from, to)) = self.selection() else {
            self.anchor = None;
            return false;
        };
        let (a, b) = (byte_at(&self.text, from), byte_at(&self.text, to));
        self.text.replace_range(a..b, "");
        self.caret = from;
        self.anchor = None;
        true
    }
    /// Types text over the selection. Line breaks are dropped, this is one line.
    pub fn insert(&mut self, typed: &str) -> bool {
        let typed: String = typed.chars().filter(|c| !c.is_control()).collect();
        if typed.is_empty() && self.selection().is_none() {
            return false;
        }
        self.delete_selection();
        let at = byte_at(&self.text, self.caret);
        self.text.insert_str(at, &typed);
        self.caret += typed.chars().count();
        true
    }
    /// Where a key that moves or deletes to the left (or right) gets from the caret.
    fn reached(&self, reach: CaretReach, right: bool) -> usize {
        match (reach, right) {
            (CaretReach::One, false) => self.caret.saturating_sub(1),
            (CaretReach::One, true) => (self.caret + 1).min(self.len()),
            (CaretReach::Word, false) => self.word_left(),
            (CaretReach::Word, true) => self.word_right(),
            (_, false) => 0,
            (_, true) => self.len(),
        }
    }
    pub fn backspace(&mut self, reach: CaretReach) -> bool {
        if self.delete_selection() {
            return true;
        }
        if self.caret == 0 {
            return false;
        }
        let to = self.reached(reach, false);
        let (a, b) = (byte_at(&self.text, to), byte_at(&self.text, self.caret));
        self.text.replace_range(a..b, "");
        self.caret = to;
        true
    }
    pub fn delete(&mut self, reach: CaretReach) -> bool {
        if self.delete_selection() {
            return true;
        }
        if self.caret >= self.len() {
            return false;
        }
        let to = self.reached(reach, true);
        let (a, b) = (byte_at(&self.text, self.caret), byte_at(&self.text, to));
        self.text.replace_range(a..b, "");
        true
    }
    fn word_left(&self) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut at = self.caret;
        while at > 0 && !is_word(chars[at - 1]) {
            at -= 1;
        }
        while at > 0 && is_word(chars[at - 1]) {
            at -= 1;
        }
        at
    }
    fn word_right(&self) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut at = self.caret;
        while at < chars.len() && !is_word(chars[at]) {
            at += 1;
        }
        while at < chars.len() && is_word(chars[at]) {
            at += 1;
        }
        at
    }
    /// The caret moved to a place, the selection growing from where it was when `select`.
    pub fn move_to(&mut self, to: usize, select: bool) {
        let to = to.min(self.len());
        if select {
            self.anchor.get_or_insert(self.caret);
        } else {
            self.anchor = None;
        }
        self.caret = to;
    }

    /// A key that edits the line or moves in it, true when it was one. Copy, cut and paste are the caller's, it has
    /// the clipboard.
    pub fn key(&mut self, key: Key, mods: Modifiers) -> bool {
        let reach = CaretReach::of(key, mods);
        match key {
            Key::Left => {
                match self.selection() {
                    Some((from, _)) if !mods.shift => {
                        self.caret = from;
                        self.anchor = None;
                    }
                    _ => {
                        self.move_to(self.reached(reach, false), mods.shift);
                    }
                }
                true
            }
            Key::Right => {
                match self.selection() {
                    Some((_, to)) if !mods.shift => {
                        self.caret = to;
                        self.anchor = None;
                    }
                    _ => {
                        self.move_to(self.reached(reach, true), mods.shift);
                    }
                }
                true
            }
            Key::Home => {
                self.move_to(0, mods.shift);
                true
            }
            Key::End => {
                self.move_to(self.len(), mods.shift);
                true
            }
            Key::Backspace => {
                self.backspace(reach);
                true
            }
            Key::Delete => {
                self.delete(reach);
                true
            }
            Key::A if mods.primary() => {
                self.select_all();
                true
            }
            _ => false,
        }
    }

    /// The caret's x from the left of the text at a size.
    pub fn caret_x(&self, font: &Font, px: f32) -> f32 {
        let before = &self.text[..byte_at(&self.text, self.caret)];
        if before.is_empty() {
            0.0
        } else {
            font.measure(before, px).x
        }
    }

    /// Scrolls the line so the caret is in a field `width` wide.
    pub fn keep_caret_in(&mut self, font: &Font, px: f32, width: f32) {
        let x = self.caret_x(font, px);
        if x - self.scroll > width - 2.0 {
            self.scroll = x - width + 2.0;
        }
        if x - self.scroll < 0.0 {
            self.scroll = x;
        }
        self.scroll = self.scroll.max(0.0);
    }

    /// The character place nearest to an x measured from the field's left edge.
    pub fn place_at(&self, font: &Font, px: f32, x: f32) -> usize {
        let x = (x + self.scroll).max(0.0);
        let mut best = (0, f32::INFINITY);
        for place in 0..=self.len() {
            let before = &self.text[..byte_at(&self.text, place)];
            let width = if before.is_empty() {
                0.0
            } else {
                font.measure(before, px).x
            };
            let distance = (width - x).abs();
            if distance < best.1 {
                best = (place, distance);
            }
        }
        best.0
    }

    /// The x extent of the selection from the left of the text, for painting it.
    pub fn selection_span(&self, font: &Font, px: f32) -> Option<(f32, f32)> {
        let (from, to) = self.selection()?;
        let width = |chars: usize| {
            let before = &self.text[..byte_at(&self.text, chars)];
            if before.is_empty() {
                0.0
            } else {
                font.measure(before, px).x
            }
        };
        Some((width(from), width(to)))
    }

    /// The size the whole text takes.
    pub fn measure(&self, font: &Font, px: f32) -> Vec2 {
        font.measure(&self.text, px)
    }
}
