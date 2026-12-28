use std::borrow::Cow;
use std::collections::HashMap;

use horizon_input::{Key, Modifiers};

use crate::theme::Tone;

/// How a command's shortcut behaves relative to text input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyUse {
    /// The shortcut is shown but not handled by command dispatch.
    Shown,
    /// The shortcut triggers the command when not typing into text input.
    Bound,
    /// The shortcut triggers the command even while typing.
    BoundWhileTyping,
}

/// A single key press with modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyStroke {
    pub key: Key,
    /// The key a system gives its shortcuts: Command on macOS, Control elsewhere.
    pub control: bool,
    pub shift: bool,
    pub alt: bool,
    /// Control itself on macOS, written `RawCtrl`. Never set elsewhere.
    pub raw_control: bool,
}

impl KeyStroke {
    pub const fn new(key: Key, control: bool, shift: bool, alt: bool) -> Self {
        Self {
            key,
            control,
            shift,
            alt,
            raw_control: false,
        }
    }

    /// The stroke of a key that went down while `held` were.
    pub const fn pressed(key: Key, held: Modifiers) -> Self {
        Self::pressed_on(cfg!(target_os = "macos"), key, held)
    }

    const fn pressed_on(mac: bool, key: Key, held: Modifiers) -> Self {
        // macOS takes these for itself together with Command. Every editor there has them with Control.
        let stays_with_control = matches!(key, Key::Space | Key::Tab | Key::GraveAccent);
        Self {
            key,
            control: if mac {
                held.super_key || held.control && stays_with_control
            } else {
                held.control
            },
            shift: held.shift,
            alt: held.alt,
            raw_control: mac && held.control && !stays_with_control,
        }
    }
}

/// How far a key goes that moves the caret or deletes beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaretReach {
    /// One letter, or one line with Up and Down.
    One,
    Word,
    /// To the start or the end of the line.
    Line,
    /// To the start or the end of the text.
    Text,
}

impl CaretReach {
    /// What `key` with `held` reaches on this system. macOS goes by words with Option and to the ends of
    /// the line and the text with Command, the others go by words with Control and have Home and End.
    pub const fn of(key: Key, held: Modifiers) -> Self {
        Self::on(cfg!(target_os = "macos"), key, held)
    }

    const fn on(mac: bool, key: Key, held: Modifiers) -> Self {
        let primary = if mac { held.super_key } else { held.control };
        match key {
            Key::Left | Key::Right | Key::Backspace | Key::Delete => match (mac, primary) {
                (true, true) => Self::Line,
                (true, false) if held.alt => Self::Word,
                (false, true) => Self::Word,
                _ => Self::One,
            },
            Key::Up | Key::Down if mac && primary => Self::Text,
            Key::Home | Key::End if primary => Self::Text,
            Key::Home | Key::End => Self::Line,
            _ => Self::One,
        }
    }
}

impl std::fmt::Display for KeyStroke {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&format_key_stroke(*self))
    }
}

/// Parse a key name written by menu/config text.
pub fn parse_key_name(part: &str) -> Option<Key> {
    let p = part.trim();
    if p.eq_ignore_ascii_case("del") || p.eq_ignore_ascii_case("delete") {
        return Some(Key::Delete);
    }
    if p.eq_ignore_ascii_case("esc") || p.eq_ignore_ascii_case("escape") {
        return Some(Key::Escape);
    }
    if p == "-" {
        return Some(Key::Minus);
    }
    if p == "=" {
        return Some(Key::Equal);
    }
    if p == "/" {
        return Some(Key::Slash);
    }
    if p == "\\" {
        return Some(Key::BackSlash);
    }
    if p == "[" {
        return Some(Key::LeftBracket);
    }
    if p == "]" {
        return Some(Key::RightBracket);
    }
    if p == "," {
        return Some(Key::Comma);
    }
    if p == "." {
        return Some(Key::Period);
    }
    if p == ";" {
        return Some(Key::Semicolon);
    }
    if p == "'" {
        return Some(Key::Apostrophe);
    }
    if p == "`" {
        return Some(Key::GraveAccent);
    }
    if p.len() == 1 {
        let ch = p.as_bytes()[0] as char;
        if ch.is_ascii_digit() {
            return Some(match ch {
                '0' => Key::Number0,
                '1' => Key::Number1,
                '2' => Key::Number2,
                '3' => Key::Number3,
                '4' => Key::Number4,
                '5' => Key::Number5,
                '6' => Key::Number6,
                '7' => Key::Number7,
                '8' => Key::Number8,
                '9' => Key::Number9,
                _ => return None,
            });
        }
        if ch.is_ascii_alphabetic() {
            let up = ch.to_ascii_uppercase();
            return Key::parse(&up.to_string());
        }
    }
    // F-keys and named keys.
    let key = Key::parse(p)?;
    if key == Key::Unknown {
        return None;
    }
    Some(key)
}

fn key_display_name(key: Key) -> String {
    match key {
        Key::Delete => "Del".to_string(),
        Key::Escape => "Esc".to_string(),
        Key::Minus => "-".to_string(),
        Key::Equal => "=".to_string(),
        Key::Slash => "/".to_string(),
        Key::BackSlash => "\\".to_string(),
        Key::LeftBracket => "[".to_string(),
        Key::RightBracket => "]".to_string(),
        Key::Comma => ",".to_string(),
        Key::Period => ".".to_string(),
        Key::Semicolon => ";".to_string(),
        Key::Apostrophe => "'".to_string(),
        Key::GraveAccent => "`".to_string(),
        Key::Number0 => "0".to_string(),
        Key::Number1 => "1".to_string(),
        Key::Number2 => "2".to_string(),
        Key::Number3 => "3".to_string(),
        Key::Number4 => "4".to_string(),
        Key::Number5 => "5".to_string(),
        Key::Number6 => "6".to_string(),
        Key::Number7 => "7".to_string(),
        Key::Number8 => "8".to_string(),
        Key::Number9 => "9".to_string(),
        _ => key.name().to_string(),
    }
}

/// Parse "Ctrl+Shift+F" style stroke.
pub fn parse_key_stroke(written: &str) -> Option<KeyStroke> {
    let mut control = false;
    let mut shift = false;
    let mut alt = false;
    let mut raw_control = false;
    let mut key: Option<Key> = None;
    for part in written.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "cmd" | "command" | "primary" => control = true,
            "rawctrl" if cfg!(target_os = "macos") => raw_control = true,
            "rawctrl" => control = true,
            "shift" => shift = true,
            "alt" | "option" => alt = true,
            _ => {
                if key.is_some() {
                    return None;
                }
                key = Some(parse_key_name(part)?);
            }
        }
    }
    key.map(|k| KeyStroke {
        raw_control,
        ..KeyStroke::new(k, control, shift, alt)
    })
}

pub fn format_key_stroke(stroke: KeyStroke) -> String {
    let mut out = String::new();
    if stroke.raw_control {
        out.push_str("RawCtrl+");
    }
    if stroke.control {
        out.push_str("Ctrl+");
    }
    if stroke.shift {
        out.push_str("Shift+");
    }
    if stroke.alt {
        out.push_str("Alt+");
    }
    out.push_str(&key_display_name(stroke.key));
    out
}

/// A parsed chord (one or two key strokes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyChord {
    pub first: KeyStroke,
    pub second: Option<KeyStroke>,
}

impl KeyChord {
    pub fn is_chord(&self) -> bool {
        self.second.is_some()
    }
}

fn split_strokes(written: &str) -> Vec<String> {
    // Spaces around '+' are not separators between strokes (e.g. "ctrl + alt + b").
    let mut tight = String::with_capacity(written.len());
    let chars: Vec<char> = written.chars().collect();
    for i in 0..chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            let prev = tight
                .chars()
                .rev()
                .find(|c| !c.is_whitespace())
                .unwrap_or('\0');
            let mut next = '\0';
            for j in (i + 1)..chars.len() {
                if !chars[j].is_whitespace() {
                    next = chars[j];
                    break;
                }
            }
            if prev == '+' || next == '+' {
                continue;
            }
            tight.push(' ');
        } else {
            tight.push(ch);
        }
    }
    tight
        .split(' ')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

pub fn parse_chord(written: &str) -> Option<KeyChord> {
    let strokes = split_strokes(written);
    if strokes.is_empty() || strokes.len() > 2 {
        return None;
    }
    let first = parse_key_stroke(&strokes[0])?;
    if strokes.len() == 1 {
        return Some(KeyChord {
            first,
            second: None,
        });
    }
    let second = parse_key_stroke(&strokes[1])?;
    Some(KeyChord {
        first,
        second: Some(second),
    })
}

pub fn format_chord(chord: KeyChord) -> String {
    match chord.second {
        Some(second) => format!(
            "{} {}",
            format_key_stroke(chord.first),
            format_key_stroke(second)
        ),
        None => format_key_stroke(chord.first),
    }
}

pub fn tidy_shortcut(written: &str) -> Option<String> {
    parse_chord(written).map(format_chord)
}

pub fn first_of_chord(written: &str) -> Option<String> {
    parse_chord(written).map(|c| format_key_stroke(c.first))
}

pub fn is_chord(written: &str) -> bool {
    parse_chord(written).is_some_and(|c| c.second.is_some())
}

/// A registered shortcut binding.
#[derive(Clone, Debug)]
pub struct ShortcutBinding {
    pub command_id: u64,
    pub first: KeyStroke,
    pub second: Option<KeyStroke>,
    pub while_typing: bool,
    /// None means "either shift state" unless a conflicting explicit-shift binding exists.
    pub shift: Option<bool>,
    /// Higher-priority bindings are consulted first for the same key.
    pub first_priority: bool,
    pub use_mode: KeyUse,
}

impl ShortcutBinding {
    pub fn is_chord(&self) -> bool {
        self.second.is_some()
    }
}

/// Result of resolving a key press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutResolve {
    /// No binding matched.
    None,
    /// First half of a chord matched; wait for second.
    Pending(KeyStroke),
    /// A chord was pending but the next key did not complete it.
    ChordMissed { first: KeyStroke, second: KeyStroke },
    /// A command should run.
    Command(u64),
}

/// Resolves shortcuts, including chords and context-sensitive fallback.
#[derive(Clone, Debug, Default)]
pub struct ShortcutRegistry {
    bindings: Vec<ShortcutBinding>,
    pending: Option<PendingChord>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PendingChord {
    first: KeyStroke,
    at_seconds: f64,
}

impl ShortcutRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bindings(&self) -> &[ShortcutBinding] {
        &self.bindings
    }

    pub fn pending(&self) -> Option<KeyStroke> {
        self.pending.map(|p| p.first)
    }

    pub fn clear_pending(&mut self) {
        self.pending = None;
    }

    /// Adds/records a command shortcut. For a chord, shift defaults to the explicit value given.
    pub fn add_command_shortcut(
        &mut self,
        command_id: u64,
        shortcut: &str,
        use_mode: KeyUse,
        first_priority: bool,
    ) -> Result<(), String> {
        let chord = parse_chord(shortcut).ok_or_else(|| format!("invalid shortcut: {shortcut}"))?;
        let shift = (chord.second.is_some() || chord.first.shift).then_some(chord.first.shift);
        let binding = ShortcutBinding {
            command_id,
            first: chord.first,
            second: chord.second,
            while_typing: use_mode == KeyUse::BoundWhileTyping,
            shift,
            first_priority,
            use_mode,
        };
        self.add_binding(binding);
        Ok(())
    }

    /// Adds a raw key binding (not a command menu entry).
    pub fn add_raw(
        &mut self,
        command_id: u64,
        key: KeyStroke,
        then: Option<KeyStroke>,
        while_typing: bool,
        shift: Option<bool>,
        first_priority: bool,
    ) {
        self.add_binding(ShortcutBinding {
            command_id,
            first: key,
            second: then,
            while_typing,
            shift: if then.is_some() {
                Some(shift.unwrap_or(key.shift))
            } else {
                shift
            },
            first_priority,
            use_mode: if while_typing {
                KeyUse::BoundWhileTyping
            } else {
                KeyUse::Bound
            },
        });
    }

    fn add_binding(&mut self, mut added: ShortcutBinding) {
        // C# behavior: a non-shift binding yields to an explicit shift binding on same key unless
        // it's a chord. Also make "don't care" explicit when conflict exists.
        for other in &mut self.bindings {
            if other.first.key != added.first.key
                || other.first.control != added.first.control
                || other.first.alt != added.first.alt
                || other.second.is_some()
                || added.second.is_some()
            {
                continue;
            }
            match (added.shift, other.shift) {
                (Some(true), None) => other.shift = Some(false),
                (None, Some(true)) => added.shift = Some(false),
                _ => {}
            }
        }
        let insert_at = if added.first_priority {
            self.bindings
                .iter()
                .position(|b| !b.first_priority)
                .unwrap_or(self.bindings.len())
        } else {
            self.bindings.len()
        };
        self.bindings.insert(insert_at, added);
    }

    /// Takes a key away, every shortcut on it (one that doesn't care about shift among them), for a key that was
    /// rebound in a file of keys. `None` if nothing was on it, otherwise whether what was on it went off while
    /// typing. Taking a key with shift leaves a single key that doesn't care about shift on the key without it,
    /// which is how the shifted key can go to something else without taking the plain one with it.
    pub fn remove(&mut self, first: KeyStroke, second: Option<KeyStroke>) -> Option<bool> {
        let mut while_typing: Option<bool> = None;
        let mut i = self.bindings.len();
        while i > 0 {
            i -= 1;
            let b = &mut self.bindings[i];
            if second.is_none()
                && first.shift
                && b.second.is_none()
                && b.shift.is_none()
                && Self::same_first(b, first)
            {
                b.shift = Some(false);
                continue;
            }
            if Self::same_first(b, first) && b.second == second {
                while_typing = Some(while_typing.unwrap_or(false) || b.while_typing);
                self.bindings.remove(i);
            }
        }
        while_typing
    }

    pub fn has(&self, first: KeyStroke, second: Option<KeyStroke>) -> bool {
        self.bindings
            .iter()
            .any(|b| Self::same_first(b, first) && b.second == second)
    }

    fn same_first(b: &ShortcutBinding, stroke: KeyStroke) -> bool {
        b.first.key == stroke.key
            && b.first.control == stroke.control
            && b.first.alt == stroke.alt
            && b.shift.unwrap_or(stroke.shift) == stroke.shift
    }

    /// Resolve a key press. `can_pick` decides if a command is currently enabled/available.
    /// `now_seconds` is used for chord timeout.
    pub fn resolve<F>(
        &mut self,
        stroke: KeyStroke,
        typing: bool,
        now_seconds: f64,
        mut can_pick: F,
    ) -> ShortcutResolve
    where
        F: FnMut(u64) -> bool,
    {
        const CHORD_WAIT_SECONDS: f64 = 2.0;
        if let Some(pending) = self.pending {
            if now_seconds - pending.at_seconds > CHORD_WAIT_SECONDS {
                self.pending = None;
            }
        }

        if let Some(pending) = self.pending {
            if stroke.key == Key::Escape && !stroke.control && !stroke.shift && !stroke.alt {
                self.pending = None;
                return ShortcutResolve::None;
            }
            self.pending = None;
            for b in &self.bindings {
                if b.second != Some(stroke) {
                    continue;
                }
                if !Self::same_first(b, pending.first) {
                    continue;
                }
                if !b.while_typing && typing {
                    continue;
                }
                if can_pick(b.command_id) {
                    return ShortcutResolve::Command(b.command_id);
                }
            }
            return ShortcutResolve::ChordMissed {
                first: pending.first,
                second: stroke,
            };
        }

        // Chord start takes precedence.
        for b in &self.bindings {
            if b.second.is_none() || (!b.while_typing && typing) {
                continue;
            }
            if Self::same_first(b, stroke) && can_pick(b.command_id) {
                self.pending = Some(PendingChord {
                    first: stroke,
                    at_seconds: now_seconds,
                });
                return ShortcutResolve::Pending(stroke);
            }
        }

        for b in &self.bindings {
            if b.second.is_some() || (!b.while_typing && typing) {
                continue;
            }
            if !Self::same_first(b, stroke) {
                continue;
            }
            if can_pick(b.command_id) {
                return ShortcutResolve::Command(b.command_id);
            }
            // If it can't be picked, keep searching (context fallback).
        }
        ShortcutResolve::None
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MenuItemModel {
    pub id: Option<u64>,
    pub label: String,
    pub shortcut: String,
    /// A word at its end where it has no keys, for how things stand: the branch, how much there is to push.
    pub end: String,
    /// What that word is about, for its color.
    pub end_tone: Tone,
    /// Why it can't be used now. It is said in place of the keys while the row is lit.
    pub why: String,
    pub icon: String,
    /// A dot of this color in place of an icon, for a menu of colors. A ring around it says that it is on.
    pub dot: Option<[u8; 3]>,
    pub enabled: bool,
    pub checked: bool,
    pub visible: bool,
    pub is_separator: bool,
    /// A quiet line that says what the rows below it are about. Nothing can be done with it.
    pub is_head: bool,
    pub is_destructive: bool,
    pub palette_only: bool,
    pub submenu: Option<MenuModel>,
}

impl MenuItemModel {
    pub fn action(id: u64, label: impl Into<String>) -> Self {
        Self {
            id: Some(id),
            label: label.into(),
            enabled: true,
            visible: true,
            ..Self::default()
        }
    }

    pub fn separator() -> Self {
        Self {
            is_separator: true,
            visible: true,
            ..Self::default()
        }
    }

    /// What the rows below it are about.
    pub fn head(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            is_head: true,
            visible: true,
            ..Self::default()
        }
    }

    pub fn submenu(label: impl Into<String>, submenu: MenuModel) -> Self {
        Self {
            label: label.into(),
            enabled: true,
            visible: true,
            submenu: Some(submenu),
            ..Self::default()
        }
    }

    pub fn is_shown(&self) -> bool {
        self.visible && !self.palette_only
    }

    /// Whether the pointer and the keyboard stop at it. They do where it is off as well, for the reason that it gives.
    pub fn is_row(&self) -> bool {
        !self.is_separator && self.is_shown() && (self.id.is_some() || self.submenu.is_some())
    }

    /// Turns it off for a reason, a few words without a full stop: "nothing to save".
    pub fn off_because(&mut self, why: impl Into<String>) -> &mut Self {
        self.enabled = false;
        self.why = why.into();
        self
    }

    pub fn can_pick(&self) -> bool {
        !self.is_separator
            && self.is_shown()
            && self.enabled
            && self.submenu.is_none()
            && self.id.is_some()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MenuModel {
    pub title: String,
    pub visible: bool,
    pub items: Vec<MenuItemModel>,
}

impl MenuModel {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            visible: true,
            items: Vec::new(),
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Separator visibility rule: shown only between two visible non-separator items.
    pub fn is_item_shown(&self, index: usize) -> bool {
        let Some(item) = self.items.get(index) else {
            return false;
        };
        if !item.is_separator {
            return item.is_shown();
        }
        let mut before = false;
        for i in (0..index).rev() {
            let it = &self.items[i];
            if it.is_separator || !it.is_shown() {
                continue;
            }
            before = true;
            break;
        }
        if !before {
            return false;
        }
        for it in &self.items[(index + 1)..] {
            if !it.is_separator && it.is_shown() {
                return true;
            }
        }
        false
    }

    pub fn shown_count(&self) -> usize {
        (0..self.items.len())
            .filter(|&i| self.is_item_shown(i))
            .count()
    }

    pub fn has_shown_actions(&self) -> bool {
        self.items
            .iter()
            .any(|it| !it.is_separator && it.is_shown())
    }

    /// The letter that picks each row, and none for what is no row. No two have the same.
    pub fn letters(&self) -> Vec<Option<MenuLetter>> {
        letters_of(self.items.iter().enumerate().map(|(at, item)| {
            (self.is_item_shown(at) && item.is_row()).then_some(item.label.as_str())
        }))
    }

    pub fn add_item(&mut self, item: MenuItemModel) {
        self.items.push(item);
    }

    pub fn add_separator(&mut self) {
        if self.items.last().is_some_and(|i| !i.is_separator) {
            self.items.push(MenuItemModel::separator());
        }
    }

    /// Flatten visible/selectable command entries with menu path.
    pub fn flatten_commands(&self) -> Vec<(String, MenuItemModel)> {
        fn walk(menu: &MenuModel, path: &str, out: &mut Vec<(String, MenuItemModel)>) {
            let here = if path.is_empty() {
                menu.title.clone()
            } else {
                format!("{path} > {}", menu.title)
            };
            for item in &menu.items {
                if let Some(sub) = &item.submenu {
                    walk(sub, &here, out);
                } else if !item.is_separator && item.id.is_some() {
                    out.push((here.clone(), item.clone()));
                }
            }
        }
        let mut out = Vec::new();
        walk(self, "", &mut out);
        out
    }
}

/// What a menu shows of a label: one `&` marks the letter that chooses, two are one that is shown. Answers with where the marked
/// letter is in the text as well.
pub(crate) fn shown_label(authored: &str) -> (String, Option<usize>) {
    crate::localization::with_text(authored, |authored| {
        let mut shown = String::with_capacity(authored.len());
        let mut marked = None;
        let mut letters = authored.chars().peekable();
        while let Some(letter) = letters.next() {
            if letter != '&' {
                shown.push(letter);
            } else if letters.next_if_eq(&'&').is_some() {
                shown.push('&');
            } else if letters.peek().is_some() {
                marked = marked.or(Some(shown.len()));
            }
        }
        (shown, marked)
    })
}

/// The letter that picks a row of a menu or a title of the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuLetter {
    pub letter: char,
    /// Where it stands in the text that is shown, in bytes.
    pub at: usize,
}

/// A letter for each label. A `&` in a label decides, then the label that comes first has its first letter, then the first
/// letter of another word, then any other. A label without one that is free has none.
fn letters_of<'a>(labels: impl Iterator<Item = Option<&'a str>>) -> Vec<Option<MenuLetter>> {
    let labels: Vec<_> = labels.map(|label| label.map(shown_label)).collect();
    let mut found: Vec<Option<MenuLetter>> = vec![None; labels.len()];
    let mut taken = Vec::new();
    for round in 0..4 {
        for (label, found) in labels.iter().zip(&mut found) {
            let (None, Some((text, marked))) = (*found, label) else {
                continue;
            };
            let mut before = ' ';
            let free = text.char_indices().find_map(|(at, letter)| {
                let begins = !before.is_alphanumeric();
                before = letter;
                let is_asked = match round {
                    0 => *marked == Some(at),
                    1 => text[..at].chars().all(|before| !before.is_alphanumeric()),
                    2 => begins,
                    _ => true,
                };
                let letter = letter.to_ascii_lowercase();
                let is_free = letter.is_ascii_lowercase() && !taken.contains(&letter);
                (is_asked && is_free).then_some(MenuLetter { letter, at })
            });
            if let Some(free) = free {
                taken.push(free.letter);
                *found = Some(free);
            }
        }
    }
    // A long menu can still have rows without one, though others only have theirs from the middle of a word and could have
    // another. The first letters only go to another row if it has none otherwise, and what an author marked always stays.
    let is_marked = |label: &Option<(String, Option<usize>)>| label.as_ref().is_some_and(|(_, marked)| marked.is_some());
    let begins: Vec<_> = found.iter().zip(&labels).map(|(found, label)| begins_with(label.as_ref(), *found)).collect();
    for stays in [begins, labels.iter().map(is_marked).collect()] {
        for row in 0..labels.len() {
            if found[row].is_none() && labels[row].is_some() {
                let mut tried = vec![false; labels.len()];
                make_room(row, &labels, &stays, &mut found, &mut tried);
            }
        }
    }
    found
}

/// Whether `found` is the first letter of its row, or the one that its author marked.
fn begins_with(label: Option<&(String, Option<usize>)>, found: Option<MenuLetter>) -> bool {
    let (Some((text, marked)), Some(found)) = (label, found) else { return false };
    *marked == Some(found.at) || text[..found.at].chars().all(|before| !before.is_alphanumeric())
}

/// Gives `row` a letter that is free, or that of another row which can have another one.
fn make_room(row: usize, labels: &[Option<(String, Option<usize>)>], stays: &[bool], found: &mut [Option<MenuLetter>], tried: &mut [bool]) -> bool {
    tried[row] = true;
    let Some((text, _)) = &labels[row] else { return false };
    let letters = || text.char_indices().filter(|(_, letter)| letter.is_ascii_alphabetic()).map(|(at, letter)| MenuLetter { letter: letter.to_ascii_lowercase(), at });
    let holder = |found: &[Option<MenuLetter>], letter: char| found.iter().position(|other| other.is_some_and(|other| other.letter == letter));
    if let Some(free) = letters().find(|own| holder(found, own.letter).is_none()) {
        found[row] = Some(free);
        return true;
    }
    for own in letters() {
        let Some(other) = holder(found, own.letter) else { continue };
        if !stays[other] && !tried[other] && make_room(other, labels, stays, found, tried) {
            found[row] = Some(own);
            return true;
        }
    }
    false
}

#[derive(Clone, Debug)]
struct DeclaredMenu {
    title: String,
    groups: Vec<String>,
    show: bool,
    items: Vec<Vec<MenuItemModel>>,
    submenus: Vec<DeclaredSubmenu>,
}

#[derive(Clone, Debug)]
struct DeclaredSubmenu {
    name: String,
    group: usize,
    menu: MenuModel,
    row: MenuItemModel,
    groups: Vec<String>,
    items: Vec<Vec<MenuItemModel>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandLocation {
    pub menu_title: String,
    pub menu_visible: bool,
    pub use_mode: KeyUse,
}

/// Command registration / menu composition model (UICommands equivalent).
#[derive(Clone, Debug, Default)]
pub struct CommandRegistry {
    menus: Vec<DeclaredMenu>,
    shortcuts: ShortcutRegistry,
    locations: HashMap<u64, CommandLocation>,
    next_id: u64,
}

impl CommandRegistry {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            ..Self::default()
        }
    }

    pub fn shortcuts(&self) -> &ShortcutRegistry {
        &self.shortcuts
    }

    pub fn shortcuts_mut(&mut self) -> &mut ShortcutRegistry {
        &mut self.shortcuts
    }

    pub fn declare_menu(&mut self, title: impl Into<String>, groups: &[&str]) {
        let groups_vec: Vec<String> = groups.iter().map(|s| (*s).to_string()).collect();
        let items = vec![Vec::new(); groups_vec.len()];
        self.menus.push(DeclaredMenu {
            title: title.into(),
            groups: groups_vec,
            show: true,
            items,
            submenus: Vec::new(),
        });
    }

    pub fn show_menu_when(&mut self, title: &str, show: bool) -> Result<(), String> {
        let menu = self
            .menus
            .iter_mut()
            .find(|m| m.title == title)
            .ok_or_else(|| format!("no menu named {title}"))?;
        menu.show = show;
        Ok(())
    }

    fn menu_index(&self, title: &str) -> Result<usize, String> {
        self.menus
            .iter()
            .position(|m| m.title == title)
            .ok_or_else(|| format!("no menu named {title}"))
    }

    fn menu_and_group(&self, where_path: &str) -> Result<(usize, usize), String> {
        let parts: Vec<&str> = where_path.split('/').collect();
        if parts.is_empty() {
            return Err(format!("invalid location: {where_path}"));
        }
        let menu_idx = self.menu_index(parts[0])?;
        let group_name = parts.get(1).copied().unwrap_or("");
        let group = self.menus[menu_idx]
            .groups
            .iter()
            .position(|g| g == group_name)
            .ok_or_else(|| format!("menu {} has no group {group_name}", parts[0]))?;
        Ok((menu_idx, group))
    }

    pub fn declare_submenu(
        &mut self,
        where_path: &str,
        name: impl Into<String>,
        title: impl Into<String>,
        icon: impl Into<String>,
        groups: &[&str],
    ) -> Result<(), String> {
        let (menu_idx, group) = self.menu_and_group(where_path)?;
        let groups_vec: Vec<String> = if groups.is_empty() {
            vec![String::new()]
        } else {
            groups.iter().map(|s| (*s).to_string()).collect()
        };
        let items = vec![Vec::new(); groups_vec.len()];
        let submenu = MenuModel::new(title.into());
        let row = MenuItemModel {
            label: submenu.title.clone(),
            icon: icon.into(),
            enabled: true,
            visible: true,
            submenu: Some(submenu.clone()),
            ..MenuItemModel::default()
        };
        self.menus[menu_idx].submenus.push(DeclaredSubmenu {
            name: name.into(),
            group,
            menu: submenu,
            row,
            groups: groups_vec,
            items,
        });
        Ok(())
    }

    fn group_mut(&mut self, where_path: &str) -> Result<&mut Vec<MenuItemModel>, String> {
        let parts: Vec<&str> = where_path.split('/').collect();
        let (menu_idx, group) = self.menu_and_group(where_path)?;
        if parts.len() == 2 {
            return Ok(&mut self.menus[menu_idx].items[group]);
        }
        if parts.len() != 3 {
            return Err(format!("invalid submenu location: {where_path}"));
        }
        let sub = parts[2];
        let (name, group_name) = if let Some((n, g)) = sub.split_once(':') {
            (n, Some(g))
        } else {
            (sub, None)
        };
        let menu_title = self.menus[menu_idx].title.clone();
        let submenus = &mut self.menus[menu_idx].submenus;
        let submenu = submenus
            .iter_mut()
            .find(|s| s.name == name && s.group == group)
            .ok_or_else(|| {
                format!(
                    "menu {menu_title} has no submenu {name} in group {}",
                    parts[1]
                )
            })?;
        let inner_group = match group_name {
            None => 0,
            Some(g) => submenu
                .groups
                .iter()
                .position(|x| x == g)
                .ok_or_else(|| format!("submenu {} has no group {g}", submenu.menu.title))?,
        };
        Ok(&mut submenu.items[inner_group])
    }

    fn menu_title_for_where(&self, where_path: &str) -> Result<String, String> {
        let top = where_path
            .split('/')
            .next()
            .ok_or_else(|| format!("invalid location: {where_path}"))?;
        let idx = self.menu_index(top)?;
        Ok(self.menus[idx].title.clone())
    }

    pub fn add_command(
        &mut self,
        where_path: &str,
        label: impl Into<String>,
        shortcut: &str,
        icon: impl Into<String>,
        use_mode: KeyUse,
        destructive: bool,
    ) -> Result<u64, String> {
        if use_mode != KeyUse::Shown && !shortcut.is_empty() && parse_chord(shortcut).is_none() {
            return Err(format!("invalid shortcut: {shortcut}"));
        }
        let id = self.next_id;
        let menu_title = self.menu_title_for_where(where_path)?;
        let menu_visible = self
            .menus
            .iter()
            .find(|m| m.title == menu_title)
            .is_some_and(|m| m.show);
        let item = MenuItemModel {
            id: Some(id),
            label: label.into(),
            shortcut: shortcut.to_string(),
            icon: icon.into(),
            enabled: true,
            visible: true,
            is_destructive: destructive,
            ..MenuItemModel::default()
        };
        self.group_mut(where_path)?.push(item);
        self.next_id += 1;
        self.locations.insert(
            id,
            CommandLocation {
                menu_title,
                menu_visible,
                use_mode,
            },
        );
        if use_mode != KeyUse::Shown && !shortcut.is_empty() {
            let first_priority = !menu_visible;
            self.shortcuts
                .add_command_shortcut(id, shortcut, use_mode, first_priority)?;
        }
        Ok(id)
    }

    pub fn bind_key(
        &mut self,
        command_id: u64,
        key: KeyStroke,
        then: Option<KeyStroke>,
        while_typing: bool,
        shift: Option<bool>,
        first_priority: bool,
    ) {
        self.shortcuts
            .add_raw(command_id, key, then, while_typing, shift, first_priority);
    }

    pub fn context_of(&self, command_id: u64) -> Option<&str> {
        let loc = self.locations.get(&command_id)?;
        if loc.menu_visible {
            None
        } else {
            Some(&loc.menu_title)
        }
    }

    pub fn can_pick(&self, command_id: u64, enabled: bool) -> bool {
        enabled
            && self.locations.get(&command_id).is_none_or(|loc| {
                self.menus
                    .iter()
                    .any(|m| m.title == loc.menu_title && m.show)
            })
    }
    pub fn use_of(&self, command_id: u64) -> KeyUse {
        self.locations
            .get(&command_id)
            .map(|l| l.use_mode)
            .unwrap_or(KeyUse::Shown)
    }

    /// Build a menu bar model snapshot. `command_enabled`/`command_checked`/`command_visible` let the
    /// parent UI provide live state for commands.
    pub fn build_menu_bar<FEnabled, FChecked, FVisible>(
        &self,
        mut command_enabled: FEnabled,
        mut command_checked: FChecked,
        mut command_visible: FVisible,
    ) -> MenuBarModel
    where
        FEnabled: FnMut(u64) -> bool,
        FChecked: FnMut(u64) -> bool,
        FVisible: FnMut(u64) -> bool,
    {
        let mut menus = Vec::new();
        for declared in &self.menus {
            let mut menu = MenuModel::new(declared.title.clone());
            menu.visible = declared.show;
            for group_idx in 0..declared.items.len() {
                let mut group_items: Vec<MenuItemModel> = declared.items[group_idx]
                    .iter()
                    .cloned()
                    .map(|mut item| {
                        if let Some(id) = item.id {
                            item.enabled = command_enabled(id);
                            item.checked = command_checked(id);
                            item.visible = command_visible(id);
                        }
                        item
                    })
                    .collect();

                for sub in declared.submenus.iter().filter(|s| s.group == group_idx) {
                    let mut sub_menu = sub.menu.clone();
                    sub_menu.items.clear();
                    // Fill submenu groups.
                    let mut sub_groups: Vec<Vec<MenuItemModel>> = sub.items.clone();
                    for g in &mut sub_groups {
                        for item in g {
                            if let Some(id) = item.id {
                                item.enabled = command_enabled(id);
                                item.checked = command_checked(id);
                                item.visible = command_visible(id);
                            }
                        }
                    }
                    // Flatten with separators between non-empty groups.
                    for (i, g) in sub_groups.into_iter().enumerate() {
                        if g.is_empty() {
                            continue;
                        }
                        if sub_menu.items.iter().any(|_| true) && !sub_menu.items.is_empty() {
                            sub_menu.add_separator();
                        }
                        for item in g {
                            sub_menu.add_item(item);
                        }
                        let _ = i;
                    }
                    let mut row = sub.row.clone();
                    row.submenu = Some(sub_menu.clone());
                    row.visible = sub_menu.has_shown_actions();
                    group_items.push(row);
                }

                if group_items.is_empty() {
                    continue;
                }
                if !menu.items.is_empty() {
                    menu.add_separator();
                }
                for item in group_items {
                    menu.items.push(item);
                }
            }
            menus.push(menu);
        }
        MenuBarModel { menus, fold: None }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MenuBarModel {
    pub menus: Vec<MenuModel>,
    /// How many of the visible menus have a title on the bar. The others are in one more at the end, each as a menu of its own.
    pub fold: Option<usize>,
}

impl MenuBarModel {
    /// The number of the menu that the others are in for which there is no room.
    pub fn more(&self) -> usize {
        self.menus.len()
    }

    /// The menus that have a title on the bar, from the left.
    pub fn on_bar(&self) -> Vec<usize> {
        let mut titles = self.visible_menus();
        if let Some(fold) = self.fold.filter(|fold| *fold < titles.len()) {
            titles.truncate(fold);
            titles.push(self.more());
        }
        titles
    }

    /// The menus that have none for want of room.
    fn folded(&self) -> Vec<usize> {
        let mut folded = self.visible_menus();
        folded.drain(..self.fold.unwrap_or(folded.len()).min(folded.len()));
        folded
    }

    /// A menu that can be opened from the bar, put together if it is [`more`](Self::more).
    pub fn menu(&self, index: usize) -> Option<Cow<'_, MenuModel>> {
        if index != self.more() {
            let has_rows = |menu: &&MenuModel| menu.is_visible() && menu.items.iter().any(MenuItemModel::is_row);
            return self.menus.get(index).filter(has_rows).map(Cow::Borrowed);
        }
        let mut more = MenuModel::new("");
        for menu in self.folded() {
            let menu = &self.menus[menu];
            more.add_item(MenuItemModel::submenu(menu.title.clone(), menu.clone()));
        }
        (!more.items.is_empty()).then_some(Cow::Owned(more))
    }

    /// The letter that opens each of the visible menus together with Alt, beside its number.
    pub fn title_letters(&self) -> Vec<(usize, Option<MenuLetter>)> {
        let visible = self.visible_menus();
        let letters = letters_of(visible.iter().map(|&menu| Some(self.menus[menu].title.as_str())));
        visible.into_iter().zip(letters).collect()
    }

    /// A command outside the model is a standalone binding. Within it, a hidden
    /// ancestor or disabled leaf must allow lower-priority bindings to win.
    pub fn can_pick(&self, id: u64) -> bool {
        fn find(menu: &MenuModel, id: u64, active: bool, found: &mut bool) -> bool {
            let active = active && menu.visible;
            for item in &menu.items {
                if item.id == Some(id) {
                    *found = true;
                    if active && item.enabled && item.visible && !item.is_separator {
                        return true;
                    }
                }
                if let Some(sub) = &item.submenu
                    && find(sub, id, active && item.is_shown() && item.enabled, found)
                {
                    return true;
                }
            }
            false
        }
        let mut found = false;
        self.menus
            .iter()
            .any(|menu| find(menu, id, true, &mut found))
            || !found
    }

    pub fn visible_menus(&self) -> Vec<usize> {
        self.menus
            .iter()
            .enumerate()
            .filter_map(|(i, m)| m.is_visible().then_some(i))
            .collect()
    }
}

/// Where a popup menu is placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuPlacement {
    /// Below a menu bar title.
    Below,
    /// At a point (context menu), flipping up when needed.
    AtPoint,
    /// Beside an item (submenu).
    BesideItem,
    /// Above an anchor (bottom UI).
    Above,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
}

impl Rect {
    pub const fn new(min_x: f32, min_y: f32, max_x: f32, max_y: f32) -> Self {
        Self {
            min_x,
            min_y,
            max_x,
            max_y,
        }
    }

    pub fn width(&self) -> f32 {
        self.max_x - self.min_x
    }

    pub fn height(&self) -> f32 {
        self.max_y - self.min_y
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.min_x && x <= self.max_x && y >= self.min_y && y <= self.max_y
    }
}

/// Padding of a popup round its row pills (C# `MenuPanel.BORDER`, 6 here).
pub const MENU_POPUP_PAD: f32 = 6.0;

/// Compute popup placement clamped inside `frame`.
/// Coordinate system matches the C# model: y grows upward.
pub fn place_popup(
    placement: MenuPlacement,
    size_w: f32,
    size_h: f32,
    anchor: Rect,
    parent_list: Rect,
    frame: Rect,
    margin: f32,
) -> Rect {
    let lowest_x = frame.min_x + margin;
    let highest_x = frame.max_x - margin - size_w;
    let bottom = frame.min_y + margin;
    let ceiling = frame.max_y - margin;

    let (mut left, mut top) = match placement {
        MenuPlacement::Below => (anchor.min_x, anchor.min_y),
        MenuPlacement::Above => {
            let top = if anchor.max_y + size_h <= ceiling {
                anchor.max_y + size_h
            } else {
                anchor.min_y
            };
            (anchor.min_x, top)
        }
        MenuPlacement::AtPoint => {
            let left = if anchor.min_x + size_w <= frame.max_x - margin {
                anchor.min_x
            } else {
                anchor.min_x - size_w
            };
            let top = if anchor.min_y - size_h >= bottom {
                anchor.min_y
            } else if anchor.min_y + size_h <= ceiling {
                anchor.min_y + size_h
            } else {
                bottom + size_h
            };
            (left, top)
        }
        MenuPlacement::BesideItem => {
            // The popup's padding round its rows, so the submenu's first row lines up with the one it opens from.
            let border = MENU_POPUP_PAD;
            let left = if anchor.max_x + border + size_w <= frame.max_x - margin {
                anchor.max_x + border
            } else {
                parent_list.min_x - size_w + border
            };
            let mut top = anchor.max_y + border;
            if top - size_h < bottom {
                top = bottom + size_h;
            }
            (left, top)
        }
    };

    if highest_x >= lowest_x {
        left = left.clamp(lowest_x, highest_x);
    } else {
        left = lowest_x;
    }
    top = top.clamp(bottom + size_h, ceiling);
    Rect::new(left, top - size_h, left + size_w, top)
}

/// Menu bar interaction state (controller model).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MenuBarState {
    pub open: Option<usize>,
    /// Alt-armed mode: menu bar has focus without an open menu.
    pub armed: bool,
    pub hot: usize,
}

impl MenuBarState {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn close(&mut self) {
        self.open = None;
        self.armed = false;
    }

    pub fn open(&mut self, index: usize) {
        self.open = Some(index);
        self.armed = false;
        self.hot = index;
    }

    pub fn arm(&mut self, first_visible: usize) {
        self.open = None;
        self.armed = true;
        self.hot = first_visible;
    }
}

/// Pure helper for bar/menu keyboard behavior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKey {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Enter,
    Escape,
    Letter(char),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKeyResult {
    None,
    Handled,
    Picked(u64),
    Close,
    PreviousMenu,
    NextMenu,
    Back,
}

/// Tracks keyboard/selection state for an open menu tree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MenuPanelState {
    /// Index path to the currently active submenu (empty = root).
    pub active_path: Vec<usize>,
    /// Selected item index per level (root + each open submenu level).
    pub keyed: Vec<Option<usize>>,
    /// The letters that pick a row are underlined, since the keyboard is what the menu is used with. Only then they do.
    pub shows_letters: bool,
}

impl MenuPanelState {
    pub fn root() -> Self {
        Self {
            active_path: Vec::new(),
            keyed: vec![None],
            shows_letters: false,
        }
    }

    pub fn reset(&mut self) {
        self.active_path.clear();
        self.keyed.clear();
        self.keyed.push(None);
        self.shows_letters = false;
    }

    fn keyed_at(&self, level: usize) -> Option<usize> {
        self.keyed.get(level).copied().flatten()
    }

    fn set_keyed(&mut self, level: usize, value: Option<usize>) {
        while self.keyed.len() <= level {
            self.keyed.push(None);
        }
        self.keyed[level] = value;
        self.keyed.truncate(level + 1);
        self.active_path.truncate(level);
    }

    fn menu_at_path<'a>(&self, root: &'a MenuModel) -> &'a MenuModel {
        let mut cur = root;
        for &idx in &self.active_path {
            if let Some(item) = cur.items.get(idx) {
                if let Some(sub) = &item.submenu {
                    cur = sub;
                    continue;
                }
            }
            break;
        }
        cur
    }

    fn level(&self) -> usize {
        self.active_path.len()
    }

    fn stops(menu: &MenuModel, index: usize) -> bool {
        menu.items.get(index).is_some_and(MenuItemModel::is_row)
    }

    /// Where the keyboard begins: the first row that can be used.
    fn first(menu: &MenuModel) -> Option<usize> {
        let usable = |at: &usize| Self::stops(menu, *at) && menu.items[*at].enabled;
        (0..menu.items.len()).find(usable).or_else(|| Self::step(menu, None, 1))
    }

    /// Opens the menu in `row` of the innermost one that is open, with nothing chosen in it.
    pub fn enter(&mut self, row: usize) {
        let level = self.level();
        self.set_keyed(level, Some(row));
        self.active_path.push(row);
        self.keyed.push(None);
    }

    fn step(menu: &MenuModel, from: Option<usize>, by: i32) -> Option<usize> {
        let count = menu.items.len();
        if count == 0 {
            return None;
        }
        let mut at = match from {
            Some(i) => i as i32,
            None => {
                if by > 0 {
                    -1
                } else {
                    count as i32
                }
            }
        };
        for _ in 0..count {
            at = (at + by).rem_euclid(count as i32);
            let idx = at as usize;
            if Self::stops(menu, idx) {
                return Some(idx);
            }
        }
        None
    }

    pub fn key_first(&mut self, root: &MenuModel) {
        self.reset();
        self.shows_letters = true;
        self.set_keyed(0, Self::first(root));
    }

    pub fn move_key(&mut self, root: &MenuModel, key: MenuKey) -> MenuKeyResult {
        let level = self.level();
        let menu = self.menu_at_path(root).clone();
        let current = self.keyed_at(level);
        let had_letters = std::mem::replace(&mut self.shows_letters, true);

        match key {
            MenuKey::Down | MenuKey::Up => {
                let by = if matches!(key, MenuKey::Down) { 1 } else { -1 };
                let next = Self::step(&menu, current, by);
                // Moving in current level closes any deeper submenu.
                self.active_path.truncate(level);
                self.keyed.truncate(level + 1);
                self.set_keyed(level, next);
                MenuKeyResult::Handled
            }
            MenuKey::Home | MenuKey::End => {
                let next = if matches!(key, MenuKey::Home) {
                    Self::step(&menu, None, 1)
                } else {
                    Self::step(&menu, None, -1)
                };
                self.active_path.truncate(level);
                self.keyed.truncate(level + 1);
                self.set_keyed(level, next);
                MenuKeyResult::Handled
            }
            MenuKey::Letter(ch) => {
                let ch = ch.to_ascii_lowercase();
                let its = |letter: &Option<MenuLetter>| letter.is_some_and(|its| its.letter == ch);
                if had_letters {
                    let Some(row) = menu.letters().iter().position(its) else {
                        return MenuKeyResult::Handled;
                    };
                    self.set_keyed(level, Some(row));
                    return self.move_key(root, MenuKey::Enter);
                }
                // Nobody has seen a letter yet, so one goes to the next row that begins with it.
                let count = menu.items.len();
                let from = current.map_or(0, |row| row + 1);
                let begins = |at: &usize| {
                    let (label, _) = shown_label(&menu.items[*at].label);
                    Self::stops(&menu, *at)
                        && label.chars().next().is_some_and(|first| first.to_ascii_lowercase() == ch)
                };
                if let Some(row) = (0..count).map(|step| (from + step) % count).find(begins) {
                    self.set_keyed(level, Some(row));
                }
                MenuKeyResult::Handled
            }
            MenuKey::Right | MenuKey::Enter => {
                let Some(idx) = current else {
                    return if matches!(key, MenuKey::Right) && level == 0 {
                        MenuKeyResult::NextMenu
                    } else {
                        MenuKeyResult::Handled
                    };
                };
                let Some(item) = menu.items.get(idx) else {
                    return MenuKeyResult::None;
                };
                if item.enabled {
                    if let Some(sub) = &item.submenu {
                        // Open submenu and select its first item.
                        self.enter(idx);
                        self.set_keyed(level + 1, Self::first(sub));
                        return MenuKeyResult::Handled;
                    }
                }
                if matches!(key, MenuKey::Enter) {
                    if item.can_pick() {
                        return MenuKeyResult::Picked(item.id.unwrap());
                    }
                    return MenuKeyResult::Handled;
                }
                if level == 0 {
                    MenuKeyResult::NextMenu
                } else {
                    MenuKeyResult::Handled
                }
            }
            MenuKey::Left => {
                if level == 0 {
                    MenuKeyResult::PreviousMenu
                } else {
                    // Close current submenu level.
                    self.active_path.truncate(level - 1);
                    self.keyed.truncate(level);
                    MenuKeyResult::Handled
                }
            }
            MenuKey::Escape => {
                if level == 0 {
                    MenuKeyResult::Close
                } else {
                    self.active_path.truncate(level - 1);
                    self.keyed.truncate(level);
                    MenuKeyResult::Handled
                }
            }
        }
    }

    /// Returns the currently keyed command id, if any.
    pub fn keyed_command(&self, root: &MenuModel) -> Option<u64> {
        let level = self.level();
        let menu = self.menu_at_path(root);
        let idx = self.keyed_at(level)?;
        let item = menu.items.get(idx)?;
        if item.can_pick() { item.id } else { None }
    }
}

/// Menu bar keyboard controller (mnemonics / open/close / arrowing).
#[derive(Clone, Debug, Default)]
pub struct MenuBarController {
    pub model: MenuBarModel,
    pub state: MenuBarState,
    pub panel: MenuPanelState,
    /// The menu that was opened last, whether with the keyboard, and how it looked then.
    opened: Option<(usize, bool, MenuPanelState)>,
}

impl MenuBarController {
    pub fn new(model: MenuBarModel) -> Self {
        Self {
            model,
            state: MenuBarState::default(),
            panel: MenuPanelState::root(),
            opened: None,
        }
    }

    /// Other menus, or the same ones with what they say now. A menu that is open stays open. An application can so wait with what its
    /// rows depend on until one is opened: while nothing happened in it yet, it opens again with the new rows.
    pub fn set_model(&mut self, model: MenuBarModel) {
        self.model = model;
        if let Some((index, by_keys, panel)) = self.opened.take()
            && self.state.is_open()
            && self.panel == panel
        {
            let is_there = if by_keys { self.open_with_keys(index) } else { self.open(index) };
            if !is_there {
                self.close();
            }
            return;
        }
        let Some(open) = self.state.open else {
            return;
        };
        let Some(menu) = self.model.menu(open) else {
            self.close();
            return;
        };
        // What was open inside of it may have gone.
        let mut inner = &*menu;
        let mut depth = 0;
        while let Some(next) = self.panel.active_path.get(depth) {
            match inner.items.get(*next).and_then(|item| item.submenu.as_ref()) {
                Some(menu) => inner = menu,
                None => break,
            }
            depth += 1;
        }
        self.panel.active_path.truncate(depth);
        self.panel.keyed.truncate(depth + 1);
    }

    /// Says how many menus there is room for. One that is open closes if that changes, since its title moves.
    pub fn set_fold(&mut self, fold: Option<usize>) {
        if self.model.fold != fold {
            self.model.fold = fold;
            self.close();
        }
    }

    /// Opens a menu. One without a title comes up inside the menu that it is in.
    pub fn open(&mut self, index: usize) -> bool {
        if index != self.model.more() && !self.model.menus.get(index).is_some_and(MenuModel::is_visible) {
            return false;
        }
        self.panel.reset();
        if let Some(row) = self.model.folded().iter().position(|menu| *menu == index) {
            self.state.open(self.model.more());
            self.panel.enter(row);
        } else if self.model.menu(index).is_some() {
            self.state.open(index);
        } else {
            return false;
        }
        self.opened = Some((index, false, self.panel.clone()));
        true
    }

    pub fn open_with_keys(&mut self, index: usize) -> bool {
        if !self.open(index) {
            return false;
        }
        let level = self.panel.level();
        if level == 0 {
            if let Some(menu) = self.model.menu(index) {
                self.panel.key_first(&menu);
            }
        } else {
            self.panel.shows_letters = true;
            let first = MenuPanelState::first(&self.model.menus[index]);
            self.panel.set_keyed(level, first);
        }
        self.opened = Some((index, true, self.panel.clone()));
        true
    }

    pub fn close(&mut self) {
        self.state.close();
        self.panel.reset();
    }

    pub fn arm(&mut self) -> bool {
        let Some(first) = self.model.on_bar().first().copied() else {
            return false;
        };
        self.state.arm(first);
        self.panel.reset();
        true
    }

    /// The title at the right or the left of one, round the bar.
    fn beside(&self, index: usize, dir: i32) -> Option<usize> {
        let titles = self.model.on_bar();
        let count = titles.len() as i32;
        let at = titles.iter().position(|title| *title == index)? as i32;
        titles.get((at + dir).rem_euclid(count) as usize).copied()
    }

    /// The menu that a letter opens together with Alt.
    pub fn menu_for_letter(&self, letter: char) -> Option<usize> {
        let letter = letter.to_ascii_lowercase();
        let mut letters = self.model.title_letters().into_iter();
        letters.find_map(|(menu, its)| (its?.letter == letter).then_some(menu))
    }

    /// Handle a menu-bar key while popup is active/armed. Returns picked command id if any.
    pub fn on_key(&mut self, key: MenuKey) -> (MenuKeyResult, Option<u64>) {
        if self.state.open.is_none() {
            if !self.state.armed {
                return (MenuKeyResult::None, None);
            }
            match key {
                MenuKey::Left | MenuKey::Right => {
                    let dir = if matches!(key, MenuKey::Right) { 1 } else { -1 };
                    if let Some(next) = self.beside(self.state.hot, dir) {
                        self.state.hot = next;
                    }
                    (MenuKeyResult::Handled, None)
                }
                MenuKey::Down | MenuKey::Up | MenuKey::Enter => {
                    let hot = self.state.hot;
                    let _ = self.open_with_keys(hot);
                    (MenuKeyResult::Handled, None)
                }
                MenuKey::Letter(ch) => {
                    if let Some(index) = self.menu_for_letter(ch) {
                        let _ = self.open_with_keys(index);
                        (MenuKeyResult::Handled, None)
                    } else {
                        (MenuKeyResult::None, None)
                    }
                }
                MenuKey::Escape => {
                    self.close();
                    (MenuKeyResult::Close, None)
                }
                _ => (MenuKeyResult::None, None),
            }
        } else {
            let open = self.state.open.unwrap_or(0);
            let Some(menu) = self.model.menu(open).map(Cow::into_owned) else {
                self.close();
                return (MenuKeyResult::Close, None);
            };
            let result = self.panel.move_key(&menu, key);
            match result {
                MenuKeyResult::Picked(id) => {
                    self.close();
                    (result, Some(id))
                }
                MenuKeyResult::Close => {
                    self.close();
                    (result, None)
                }
                MenuKeyResult::PreviousMenu | MenuKeyResult::NextMenu => {
                    let dir = if matches!(result, MenuKeyResult::NextMenu) {
                        1
                    } else {
                        -1
                    };
                    if let Some(next) = self.beside(open, dir) {
                        let _ = self.open_with_keys(next);
                    }
                    (MenuKeyResult::Handled, None)
                }
                MenuKeyResult::Back => (MenuKeyResult::Handled, None),
                _ => (result, None),
            }
        }
    }
}

/// A chooser row model (controller-level).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub text: String,
    pub quiet: String,
    pub detail: String,
    pub keys: String,
    pub icon: String,
    pub header: bool,
    pub pinned: bool,
    pub demoted: bool,
    pub preview: String,
}

impl Choice {
    pub fn new(id: impl Into<String>, text: impl Into<String>) -> Self {
        let id = id.into();
        let text = text.into();
        Self {
            id,
            text,
            quiet: String::new(),
            detail: String::new(),
            keys: String::new(),
            icon: String::new(),
            header: false,
            pinned: false,
            demoted: false,
            preview: String::new(),
        }
    }

    /// Parse "Menu: Save   (Ctrl+S)" style label into parts.
    pub fn from_legacy_written(written: impl Into<String>) -> Self {
        let written = written.into();
        let (quiet, mut text, keys) = split_chooser_columns(&written);
        let mut detail = String::new();
        if let Some(tab) = text.find('\t') {
            detail = text[(tab + 1)..].to_string();
            text.truncate(tab);
        }
        let mut c = Choice::new(written.clone(), text);
        c.quiet = quiet;
        c.detail = detail;
        c.keys = keys;
        c
    }

    pub fn display_text(&self) -> String {
        if self.quiet.is_empty() {
            self.text.clone()
        } else {
            format!("{}: {}", self.quiet, self.text)
        }
    }
}

pub fn split_chooser_columns(text: &str) -> (String, String, String) {
    let mut keys = String::new();
    let mut base = text.to_string();
    if let Some(open) = base.rfind("   (") {
        if base.ends_with(')') {
            keys = base[(open + 4)..(base.len() - 1)].to_string();
            base.truncate(open);
        }
    }
    let mut quiet = String::new();
    let mut label = base.clone();
    if let Some(colon) = base.find(": ") {
        let prefix = &base[..colon];
        if colon <= 32 && !prefix.contains('/') && !prefix.contains('\\') {
            quiet = prefix.to_string();
            label = base[(colon + 2)..].to_string();
        }
    }
    (quiet, label, keys)
}

fn said_of(text: &str) -> &str {
    let mut said = text;
    if let Some(open) = said.rfind("   (") {
        if said.ends_with(')') {
            said = &said[..open];
        }
    }
    if let Some(colon) = said.find(": ") {
        let prefix = &said[..colon];
        if colon <= 32 && !prefix.contains('/') && !prefix.contains('\\') {
            said = &said[(colon + 2)..];
        }
    }
    said
}

fn is_word_start(text: &str, byte_at: usize) -> bool {
    if byte_at == 0 {
        return true;
    }
    let bytes = text.as_bytes();
    let before = bytes[byte_at - 1] as char;
    let at = bytes[byte_at] as char;
    before == ' '
        || before == '/'
        || before == '\\'
        || before == '.'
        || before == '_'
        || before == '-'
        || before == ':'
        || before == '('
        || (before.is_ascii_lowercase() && at.is_ascii_uppercase())
}

fn eq_ignore_ascii_case(a: char, b: char) -> bool {
    a.to_ascii_lowercase() == b.to_ascii_lowercase()
}

fn contains_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.len() > h.len() {
        return false;
    }
    'outer: for i in 0..=(h.len() - n.len()) {
        for j in 0..n.len() {
            if (h[i + j] as char).to_ascii_lowercase() != (n[j] as char).to_ascii_lowercase() {
                continue 'outer;
            }
        }
        return true;
    }
    false
}

fn find_ignore_ascii_case(haystack: &str, needle: &str, from: usize) -> Option<usize> {
    if needle.is_empty() {
        return Some(from.min(haystack.len()));
    }
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.len() > h.len() || from >= h.len() {
        return None;
    }
    let last = h.len() - n.len();
    let mut i = from;
    while i <= last {
        let mut ok = true;
        for j in 0..n.len() {
            if (h[i + j] as char).to_ascii_lowercase() != (n[j] as char).to_ascii_lowercase() {
                ok = false;
                break;
            }
        }
        if ok {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn starts_with_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    if needle.len() > haystack.len() {
        return false;
    }
    haystack
        .chars()
        .zip(needle.chars())
        .all(|(a, b)| eq_ignore_ascii_case(a, b))
}

fn initials_match(text: &str, query: &str) -> bool {
    let mut at = 0usize;
    let bytes = text.as_bytes();
    for ch in query.chars() {
        if ch.is_whitespace() {
            continue;
        }
        let mut found = false;
        while at < bytes.len() {
            let tc = bytes[at] as char;
            if eq_ignore_ascii_case(tc, ch) && is_word_start(text, at) {
                at += 1;
                found = true;
                break;
            }
            at += 1;
        }
        if !found {
            return false;
        }
    }
    true
}

fn few_runs(text: &str, query: &str) -> bool {
    const MOST_RUNS: i32 = 3;
    let letters: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).collect();
    if letters.is_empty() {
        return true;
    }
    if letters.len() > text.len() {
        return false;
    }
    let text_chars: Vec<char> = text.chars().collect();
    let upper: Vec<char> = text_chars.iter().map(|c| c.to_ascii_uppercase()).collect();
    let letters_upper: Vec<char> = letters.iter().map(|c| c.to_ascii_uppercase()).collect();
    let mut runs = vec![i32::MAX / 4; upper.len()];
    for t in 0..upper.len() {
        if upper[t] == letters_upper[0] {
            runs[t] = 1;
        }
    }
    for i in 1..letters_upper.len() {
        let mut next = vec![i32::MAX / 4; upper.len()];
        let mut fewest_prev = i32::MAX / 4;
        let mut least_next = i32::MAX / 4;
        for t in 0..upper.len() {
            let mut best = i32::MAX / 4;
            if upper[t] == letters_upper[i] {
                if t > 0 {
                    best = runs[t - 1];
                }
                if is_word_start(text, t) {
                    best = best.min(fewest_prev + 1);
                }
            }
            next[t] = best;
            least_next = least_next.min(best);
            fewest_prev = fewest_prev.min(runs[t]);
        }
        if least_next > MOST_RUNS {
            return false;
        }
        runs = next;
    }
    runs.into_iter().min().unwrap_or(i32::MAX / 4) <= MOST_RUNS
}

/// Rank (lower is better). Mirrors the C# chooser ranking.
pub fn rank_match(text: &str, typed: &str) -> Option<i32> {
    let query = typed.trim();
    if query.is_empty() {
        return Some(0);
    }
    let said = said_of(text);
    if starts_with_ignore_ascii_case(said, query) {
        return Some(0);
    }
    let mut at = find_ignore_ascii_case(said, query, 0);
    let mut found_whole_in_said = false;
    while let Some(pos) = at {
        found_whole_in_said = true;
        if is_word_start(said, pos) {
            return Some(1);
        }
        at = find_ignore_ascii_case(said, query, pos + 1);
    }
    if found_whole_in_said {
        return Some(2);
    }
    if contains_ignore_ascii_case(text, query) && said.len() != text.len() {
        return Some(3);
    }
    if initials_match(text, query) {
        return Some(4);
    }
    if few_runs(text, query) {
        return Some(5);
    }
    None
}

/// Whether somebody typed all of a row, which then comes before the longer ones that only begin with it.
pub fn is_exact_match(text: &str, typed: &str) -> bool {
    let typed = typed.trim();
    said_of(text).eq_ignore_ascii_case(typed) || text.eq_ignore_ascii_case(typed)
}

pub fn matches_query(text: &str, typed: &str) -> bool {
    let query = typed.trim();
    if query.is_empty() || contains_ignore_ascii_case(text, query) {
        return true;
    }
    if query.contains(char::is_whitespace) {
        return query
            .split_whitespace()
            .all(|token| contains_ignore_ascii_case(text, token) || initials_match(text, token) || few_runs(text, token));
    }
    initials_match(text, query) || few_runs(text, query)
}

/// Highlight spans (start, length in bytes) for matched query.
/// Supports multi-word out-of-order queries by merging per-token match spans.
pub fn match_spans(text: &str, typed: &str) -> Vec<(usize, usize)> {
    let query = typed.trim();
    if query.is_empty() || text.is_empty() {
        return Vec::new();
    }
    if query.contains(char::is_whitespace) && !contains_ignore_ascii_case(text, query) {
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for token in query.split_whitespace() {
            merged.extend(single_match_spans(text, token));
        }
        return normalize_spans(merged);
    }
    single_match_spans(text, query)
}

fn single_match_spans(text: &str, query: &str) -> Vec<(usize, usize)> {
    if query.is_empty() || text.is_empty() {
        return Vec::new();
    }
    if starts_with_ignore_ascii_case(text, query) {
        return vec![(0, query.len())];
    }
    let mut whole: Option<usize> = None;
    let mut at = find_ignore_ascii_case(text, query, 0);
    while let Some(pos) = at {
        if is_word_start(text, pos) {
            return vec![(pos, query.len())];
        }
        if whole.is_none() {
            whole = Some(pos);
        }
        at = find_ignore_ascii_case(text, query, pos + 1);
    }
    if let Some(pos) = whole {
        return vec![(pos, query.len())];
    }
    initial_spans(text, query)
        .or_else(|| run_spans(text, query))
        .unwrap_or_default()
}

fn normalize_spans(mut spans: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    if spans.len() <= 1 {
        return spans;
    }
    spans.sort_by_key(|&(start, len)| (start, len));
    let mut out: Vec<(usize, usize)> = Vec::with_capacity(spans.len());
    for (start, len) in spans {
        if len == 0 {
            continue;
        }
        if let Some(last) = out.last_mut() {
            let last_end = last.0 + last.1;
            if start <= last_end {
                last.1 = last_end.max(start + len) - last.0;
                continue;
            }
        }
        out.push((start, len));
    }
    out
}

fn initial_spans(text: &str, query: &str) -> Option<Vec<(usize, usize)>> {
    let mut at_indices: Vec<usize> = Vec::new();
    let mut from = 0usize;
    let bytes = text.as_bytes();
    for ch in query.chars() {
        if ch.is_whitespace() {
            continue;
        }
        let mut found = false;
        while from < bytes.len() {
            let tc = bytes[from] as char;
            if eq_ignore_ascii_case(tc, ch) && is_word_start(text, from) {
                at_indices.push(from);
                from += 1;
                found = true;
                break;
            }
            from += 1;
        }
        if !found {
            return None;
        }
    }
    Some(join_spans(&at_indices))
}

fn run_spans(text: &str, query: &str) -> Option<Vec<(usize, usize)>> {
    const MOST_RUNS: i32 = 3;
    let letters: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).collect();
    if letters.is_empty() || letters.len() > text.len() {
        return None;
    }
    let text_chars: Vec<char> = text.chars().collect();
    let upper: Vec<char> = text_chars.iter().map(|c| c.to_ascii_uppercase()).collect();
    let letters_upper: Vec<char> = letters.iter().map(|c| c.to_ascii_uppercase()).collect();
    let cols = upper.len();
    let rows_n = letters_upper.len();
    let mut runs = vec![i32::MAX / 4; rows_n * cols];
    for t in 0..cols {
        runs[t] = if upper[t] == letters_upper[0] {
            1
        } else {
            i32::MAX / 4
        };
    }
    for i in 1..rows_n {
        let mut fewest = i32::MAX / 4;
        for t in 0..cols {
            let mut best = i32::MAX / 4;
            if upper[t] == letters_upper[i] {
                if t > 0 {
                    best = runs[(i - 1) * cols + (t - 1)];
                }
                // word start in char terms approximated by byte index walk; use original string check by byte offset.
                // For ASCII-heavy UI this is fine; we map char index to byte index.
                let byte_at = char_to_byte_index(text, t);
                if is_word_start(text, byte_at) {
                    best = best.min(fewest + 1);
                }
            }
            runs[i * cols + t] = best;
            fewest = fewest.min(runs[(i - 1) * cols + t]);
        }
    }
    let last = rows_n - 1;
    let mut end: Option<usize> = None;
    for t in 0..cols {
        let v = runs[last * cols + t];
        if v < i32::MAX / 4 && (end.is_none() || v < runs[last * cols + end.unwrap()]) {
            end = Some(t);
        }
    }
    let end = end?;
    if runs[last * cols + end] > MOST_RUNS {
        return None;
    }
    let mut at = vec![0usize; rows_n];
    at[last] = end;
    for i in (1..rows_n).rev() {
        let here = at[i];
        let pieces = runs[i * cols + here];
        if here > 0 && runs[(i - 1) * cols + (here - 1)] == pieces {
            at[i - 1] = here - 1;
            continue;
        }
        let mut before: Option<usize> = None;
        if here > 0 {
            let mut b = here - 1;
            loop {
                let byte_at = char_to_byte_index(text, here);
                let _ = byte_at;
                if runs[(i - 1) * cols + b] + 1 == pieces
                    && is_word_start(text, char_to_byte_index(text, here))
                {
                    before = Some(b);
                    break;
                }
                if b == 0 {
                    break;
                }
                b -= 1;
            }
        }
        // fallback linear scan
        if before.is_none() {
            let mut b_opt: Option<usize> = None;
            for b in 0..here {
                if runs[(i - 1) * cols + b] + 1 == pieces {
                    b_opt = Some(b);
                }
            }
            before = b_opt;
        }
        at[i - 1] = before?;
    }
    // Convert char indices to byte spans (ASCII assumption mostly holds; still compute).
    let mut byte_indices = Vec::with_capacity(at.len());
    for ci in at {
        byte_indices.push(char_to_byte_index(text, ci));
    }
    Some(join_spans(&byte_indices))
}

fn char_to_byte_index(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

fn join_spans(at: &[usize]) -> Vec<(usize, usize)> {
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for &index in at {
        if let Some(last) = spans.last_mut() {
            if last.0 + last.1 == index {
                last.1 += 1;
                continue;
            }
        }
        spans.push((index, 1));
    }
    spans
}

/// File/path "leftover" penalty for chooser sorting.
pub fn leftover_path_penalty(path: &str) -> i32 {
    if path.ends_with('~') {
        return 2;
    }
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(ext.as_str(), "orig" | "bak" | "rej" | "tmp" | "old" | "swp") {
        return 2;
    }
    // C# uses UIFileKinds.IsText; without that table here, treat common text/code as 0 and images/binaries unknown as 1 best-effort.
    if matches!(
        ext.as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "bmp"
            | "webp"
            | "svg"
            | "ico"
            | "exe"
            | "dll"
            | "so"
            | "dylib"
            | "zip"
            | "7z"
            | "rar"
            | "pdf"
            | "mp4"
            | "mov"
            | "wav"
            | "mp3"
    ) {
        return 1;
    }
    0
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecentList {
    items: Vec<String>,
    most: usize,
}

impl RecentList {
    pub fn new(most: usize) -> Self {
        Self {
            items: Vec::new(),
            most,
        }
    }

    pub fn items(&self) -> &[String] {
        &self.items
    }

    /// Replace persisted recents (host-owned storage / UIRecentList integration).
    pub fn set_items(&mut self, items: impl IntoIterator<Item = String>) {
        self.items.clear();
        if self.most == 0 {
            return;
        }
        for item in items.into_iter() {
            if item.is_empty() || self.items.iter().any(|x| x == &item) {
                continue;
            }
            self.items.push(item);
            if self.items.len() >= self.most {
                break;
            }
        }
    }

    pub fn remember(&mut self, id: &str) {
        if id.is_empty() {
            return;
        }
        if self.items.first().is_some_and(|x| x == id) {
            return;
        }
        self.items.retain(|x| x != id);
        self.items.insert(0, id.to_string());
        if self.items.len() > self.most {
            self.items.truncate(self.most);
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }
}

/// Generation-tagged async search message for chooser results.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChooserSearchResults {
    pub generation: u64,
    pub query: String,
    pub items: Vec<Choice>,
}

/// State model for chooser filtering/selection.
#[derive(Clone, Debug)]
pub struct ChooserState {
    pub query: String,
    pub active_prefix: char,
    all_items: Vec<Choice>,
    filtered: Vec<usize>,        // indices into all_items
    pub selected: Option<usize>, // index into filtered
    pub recent: RecentList,
    search_generation: u64,
    pending_search_generation: Option<u64>,
    on_recent_remember: Option<fn(&str)>,
}

impl ChooserState {
    pub fn new(items: Vec<Choice>) -> Self {
        let mut s = Self {
            query: String::new(),
            active_prefix: '\0',
            all_items: items,
            filtered: Vec::new(),
            selected: None,
            recent: RecentList::new(20),
            search_generation: 0,
            pending_search_generation: None,
            on_recent_remember: None,
        };
        s.refilter();
        s
    }

    pub fn items(&self) -> &[Choice] {
        &self.all_items
    }

    pub fn filtered_items(&self) -> impl Iterator<Item = &Choice> {
        self.filtered.iter().filter_map(|&i| self.all_items.get(i))
    }

    pub fn filtered_ids(&self) -> Vec<String> {
        self.filtered_items().map(|c| c.id.clone()).collect()
    }

    pub fn selected_choice(&self) -> Option<&Choice> {
        let sel = self.selected?;
        let idx = *self.filtered.get(sel)?;
        self.all_items.get(idx)
    }

    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
        self.refilter();
    }

    pub fn set_items(&mut self, items: Vec<Choice>) {
        self.all_items = items;
        self.refilter();
    }

    /// Host-provided recent persistence callback (UIRecentList owner can hook this).
    pub fn set_recent_remember_callback(&mut self, cb: Option<fn(&str)>) {
        self.on_recent_remember = cb;
    }

    pub fn set_recent_items(&mut self, items: impl IntoIterator<Item = String>) {
        self.recent.set_items(items);
        self.refilter();
    }

    pub fn recent_items(&self) -> &[String] {
        self.recent.items()
    }

    /// Begin an async search for `query`; returns generation tag to stamp results.
    /// No threads are spawned here; host schedules work and sends results back.
    pub fn begin_search(&mut self, query: impl Into<String>) -> u64 {
        self.query = query.into();
        self.search_generation = self.search_generation.wrapping_add(1);
        let generation = self.search_generation;
        self.pending_search_generation = Some(generation);
        generation
    }

    pub fn pending_search_generation(&self) -> Option<u64> {
        self.pending_search_generation
    }

    /// Apply async search results only if generation/query are current.
    /// Returns true when applied.
    pub fn apply_search_results(&mut self, results: ChooserSearchResults) -> bool {
        if Some(results.generation) != self.pending_search_generation {
            return false;
        }
        if results.query != self.query {
            return false;
        }
        self.pending_search_generation = None;
        self.all_items = results.items;
        self.refilter();
        true
    }

    pub fn move_selection(&mut self, delta: i32) {
        if self.filtered.is_empty() {
            self.selected = None;
            return;
        }
        let len = self.filtered.len() as i32;
        let cur = self.selected.unwrap_or(0) as i32;
        let mut next = cur + delta;
        next = next.clamp(0, len - 1);
        // Skip headers.
        let dir = if delta >= 0 { 1 } else { -1 };
        let mut i = next;
        for _ in 0..len {
            if i < 0 || i >= len {
                break;
            }
            let idx = self.filtered[i as usize];
            if !self.all_items[idx].header {
                self.selected = Some(i as usize);
                return;
            }
            i += dir;
        }
        self.selected = Some(next as usize);
    }

    pub fn select_next(&mut self) {
        self.move_selection(1);
    }
    pub fn select_prev(&mut self) {
        self.move_selection(-1);
    }

    pub fn page_down(&mut self, page: usize) {
        self.move_selection(page as i32);
    }
    pub fn page_up(&mut self, page: usize) {
        self.move_selection(-(page as i32));
    }

    pub fn take_selected(&mut self) -> Option<Choice> {
        let choice = self.selected_choice()?.clone();
        if !choice.header {
            self.recent.remember(&choice.id);
            if let Some(cb) = self.on_recent_remember {
                cb(&choice.id);
            }
        }
        Some(choice)
    }

    fn refilter(&mut self) {
        let query = self.query.trim().to_string();
        let mut ranked: Vec<(usize, i32, usize)> = Vec::new(); // (index, rank, original)
        let mut pinned: Vec<usize> = Vec::new();
        let mut best_rank = i32::MAX;
        for (i, choice) in self.all_items.iter().enumerate() {
            if choice.pinned {
                pinned.push(i);
                continue;
            }
            if choice.header {
                if query.is_empty() {
                    ranked.push((i, 0, i));
                    best_rank = 0;
                }
                continue;
            }
            let haystack = choice.display_text();
            if query.is_empty() {
                ranked.push((i, 0, i));
                best_rank = 0;
            } else if let Some(r) = rank_match(&haystack, &query) {
                if r < best_rank {
                    best_rank = r;
                }
                ranked.push((i, r, i));
            }
        }
        if best_rank == i32::MAX {
            best_rank = 0;
        }
        // Drop loose matches when better ones exist.
        ranked.retain(|(_, r, _)| *r < 5 || best_rank >= 5);
        ranked.sort_by(|a, b| {
            let ca = &self.all_items[a.0];
            let cb = &self.all_items[b.0];
            let is_longer = |choice: &Choice| !is_exact_match(&choice.display_text(), &query);
            (ca.demoted, a.1, is_longer(ca), a.2).cmp(&(cb.demoted, b.1, is_longer(cb), b.2))
        });

        // Recent-first when no prefix/for default list.
        let mut out: Vec<usize> = Vec::new();
        if query.is_empty() || !self.recent.items().is_empty() {
            let mut recent_set = std::collections::HashSet::new();
            for rid in self.recent.items() {
                if let Some(pos) = ranked
                    .iter()
                    .position(|(i, _, _)| self.all_items[*i].id == *rid)
                {
                    let (i, _, _) = ranked.remove(pos);
                    out.push(i);
                    recent_set.insert(self.all_items[i].id.clone());
                }
            }
            let _ = recent_set;
        }
        out.extend(ranked.into_iter().map(|(i, _, _)| i));
        out.extend(pinned);

        self.filtered = out;
        self.selected = self
            .filtered
            .iter()
            .position(|&i| !self.all_items[i].header);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_keys_reach_as_far_as_each_system_is_used_to() {
        use CaretReach::{Line, One, Text, Word};
        let none = Modifiers::default();
        let control = Modifiers {
            control: true,
            ..none
        };
        let alt = Modifiers { alt: true, ..none };
        let command = Modifiers {
            super_key: true,
            ..none
        };
        for key in [Key::Left, Key::Right, Key::Backspace, Key::Delete] {
            let on = |mac: bool| [none, control, alt, command].map(|m| CaretReach::on(mac, key, m));
            assert_eq!(on(false), [One, Word, One, One], "{key:?}");
            assert_eq!(on(true), [One, One, Word, Line], "{key:?} on a Mac");
        }
        for key in [Key::Up, Key::Down] {
            let on = |mac: bool| [none, control, alt, command].map(|m| CaretReach::on(mac, key, m));
            assert_eq!(on(false), [One; 4]);
            assert_eq!(on(true), [One, One, One, Text]);
        }
        assert_eq!(CaretReach::on(false, Key::End, control), Text);
        assert_eq!(CaretReach::on(true, Key::End, command), Text);
        assert_eq!(CaretReach::on(true, Key::Home, none), Line);
    }

    #[test]
    fn control_on_a_mac_is_a_key_of_its_own() {
        let control = Modifiers {
            control: true,
            ..Modifiers::default()
        };
        let back = KeyStroke::pressed_on(true, Key::Minus, control);
        assert!(back.raw_control && !back.control);
        assert_eq!(format_key_stroke(back), "RawCtrl+-");
        let tab = KeyStroke::pressed_on(true, Key::Tab, control);
        assert_eq!(tab, KeyStroke::new(Key::Tab, true, false, false));
        let elsewhere = KeyStroke::pressed_on(false, Key::Minus, control);
        assert_eq!(elsewhere, KeyStroke::new(Key::Minus, true, false, false));
        let read = parse_key_stroke("RawCtrl+-").expect("a stroke");
        let mac = cfg!(target_os = "macos");
        assert_eq!((read.raw_control, read.control), (mac, !mac));
    }

    fn stroke(key: Key, control: bool, shift: bool, alt: bool) -> KeyStroke {
        KeyStroke::new(key, control, shift, alt)
    }

    #[test]
    fn parses_and_formats_shortcuts_and_chords() {
        let s = parse_key_stroke("Ctrl+Shift+F").unwrap();
        assert_eq!(s, stroke(Key::F, true, true, false));
        assert_eq!(format_key_stroke(s), "Ctrl+Shift+F");

        let chord = parse_chord("Ctrl+K Z").unwrap();
        assert_eq!(chord.first, stroke(Key::K, true, false, false));
        assert_eq!(chord.second, Some(stroke(Key::Z, false, false, false)));
        assert_eq!(format_chord(chord), "Ctrl+K Z");
        assert_eq!(tidy_shortcut("control+k z").as_deref(), Some("Ctrl+K Z"));
        assert!(is_chord("Ctrl+K Ctrl+S"));
        assert!(!is_chord("Ctrl+S"));
    }

    #[test]
    fn shortcut_registry_resolves_chords_and_shift_fallback() {
        let mut reg = ShortcutRegistry::new();
        reg.add_command_shortcut(1, "Ctrl+S", KeyUse::Bound, false)
            .unwrap();
        reg.add_command_shortcut(2, "Ctrl+K Z", KeyUse::Bound, false)
            .unwrap();

        // Plain Ctrl+S resolves.
        let r = reg.resolve(stroke(Key::S, true, false, false), false, 0.0, |_| true);
        assert_eq!(r, ShortcutResolve::Command(1));

        // Ctrl+Shift+S falls back to Ctrl+S when no explicit shift binding exists.
        let r = reg.resolve(stroke(Key::S, true, true, false), false, 0.0, |_| true);
        assert_eq!(r, ShortcutResolve::Command(1));

        // Chord pending then completes.
        let r = reg.resolve(stroke(Key::K, true, false, false), false, 1.0, |_| true);
        assert_eq!(
            r,
            ShortcutResolve::Pending(stroke(Key::K, true, false, false))
        );
        let r = reg.resolve(stroke(Key::Z, false, false, false), false, 1.1, |_| true);
        assert_eq!(r, ShortcutResolve::Command(2));
    }

    #[test]
    fn shortcut_resolution_skips_disabled_context_and_falls_back() {
        let mut reg = ShortcutRegistry::new();
        reg.add_command_shortcut(10, "Ctrl+G", KeyUse::Bound, true)
            .unwrap(); // contextual (e.g. layout)
        reg.add_command_shortcut(20, "Ctrl+G", KeyUse::Bound, false)
            .unwrap(); // fallback

        let r = reg.resolve(stroke(Key::G, true, false, false), false, 0.0, |id| {
            id == 20
        });
        assert_eq!(r, ShortcutResolve::Command(20));

        let r = reg.resolve(stroke(Key::G, true, false, false), false, 0.0, |id| {
            id == 10
        });
        assert_eq!(r, ShortcutResolve::Command(10));
    }

    #[test]
    fn command_registry_builds_menus_with_nested_groups_and_visibility_rules() {
        let mut reg = CommandRegistry::new();
        reg.declare_menu("File", &["new", "save"]);
        reg.declare_menu("Layout", &["group"]);
        reg.show_menu_when("Layout", false).unwrap();
        let _new = reg
            .add_command(
                "File/new",
                "New",
                "Ctrl+N",
                "",
                KeyUse::BoundWhileTyping,
                false,
            )
            .unwrap();
        let save = reg
            .add_command("File/save", "Save", "Ctrl+S", "save", KeyUse::Bound, false)
            .unwrap();
        let group = reg
            .add_command("Layout/group", "Group", "Ctrl+G", "", KeyUse::Bound, false)
            .unwrap();
        reg.declare_submenu("File/save", "prefs", "Preferences", "", &["main"])
            .unwrap();
        let pref = reg
            .add_command(
                "File/save/prefs:main",
                "Settings",
                "",
                "",
                KeyUse::Shown,
                false,
            )
            .unwrap();

        let bar = reg.build_menu_bar(|id| id != save, |_| false, |_| true);
        assert_eq!(bar.menus.len(), 2);
        assert_eq!(bar.menus[0].title, "File");
        assert_eq!(bar.menus[1].title, "Layout");
        assert!(!bar.menus[1].visible);
        // Save command is disabled by callback.
        let save_item = bar.menus[0]
            .items
            .iter()
            .find(|i| i.id == Some(save))
            .unwrap();
        assert!(!save_item.enabled);
        // Submenu exists and contains settings command.
        let submenu = bar.menus[0]
            .items
            .iter()
            .find_map(|i| i.submenu.as_ref().filter(|m| m.title == "Preferences"))
            .unwrap();
        assert!(submenu.items.iter().any(|i| i.id == Some(pref)));

        assert_eq!(reg.use_of(group), KeyUse::Bound);
        assert_eq!(reg.context_of(group), Some("Layout"));
    }

    #[test]
    fn menu_bar_keyboard_navigation_and_nested_menus() {
        let mut root = MenuModel::new("File");
        let mut recent = MenuModel::new("Recent");
        recent.add_item(MenuItemModel {
            id: Some(11),
            label: "One".into(),
            enabled: true,
            visible: true,
            ..MenuItemModel::default()
        });
        recent.add_item(MenuItemModel {
            id: Some(12),
            label: "Two".into(),
            enabled: false,
            visible: true,
            ..MenuItemModel::default()
        });
        recent.add_item(MenuItemModel {
            id: Some(13),
            label: "Three".into(),
            enabled: true,
            visible: true,
            ..MenuItemModel::default()
        });
        root.add_item(MenuItemModel {
            id: Some(1),
            label: "Open".into(),
            enabled: true,
            visible: true,
            ..MenuItemModel::default()
        });
        root.add_item(MenuItemModel::submenu("Recent", recent));
        root.add_separator();
        root.add_item(MenuItemModel {
            id: Some(2),
            label: "Exit".into(),
            enabled: true,
            visible: true,
            ..MenuItemModel::default()
        });

        let mut bar = MenuBarModel::default();
        bar.menus.push(root);
        bar.menus.push(MenuModel::new("Edit"));
        let mut ctl = MenuBarController::new(bar);
        assert!(ctl.arm());
        assert!(ctl.state.armed);
        // Down opens hot menu with keys.
        let (res, _) = ctl.on_key(MenuKey::Down);
        assert_eq!(res, MenuKeyResult::Handled);
        assert!(ctl.state.is_open());
        // Move to submenu row and open it.
        let (res, _) = ctl.on_key(MenuKey::Down); // on Recent
        assert_eq!(res, MenuKeyResult::Handled);
        let (res, _) = ctl.on_key(MenuKey::Right); // open submenu
        assert_eq!(res, MenuKeyResult::Handled);
        // Down goes to "Two" as well, whose reason can be read there, but Enter does nothing with it.
        let (res, _) = ctl.on_key(MenuKey::Down);
        assert_eq!(res, MenuKeyResult::Handled);
        let (res, picked) = ctl.on_key(MenuKey::Enter);
        assert!(picked.is_none() && ctl.state.is_open(), "{res:?}");
        let (res, _) = ctl.on_key(MenuKey::Down);
        assert_eq!(res, MenuKeyResult::Handled);
        let picked = ctl.panel.keyed_command(&ctl.model.menus[0]);
        assert_eq!(picked, Some(13));
        // Enter picks.
        let (res, picked) = ctl.on_key(MenuKey::Enter);
        assert_eq!(res, MenuKeyResult::Picked(13));
        assert_eq!(picked, Some(13));
        assert!(!ctl.state.is_open());
    }

    #[test]
    fn what_is_typed_whole_comes_before_longer_names() {
        let rows = ["combo-sound", "combo", "main"].map(|name| Choice::new(name, name));
        let mut chooser = ChooserState::new(rows.to_vec());
        chooser.set_query("combo");
        assert_eq!(chooser.selected_choice().map(|choice| choice.text.as_str()), Some("combo"));
        chooser.set_query("com");
        assert_eq!(chooser.selected_choice().map(|choice| choice.text.as_str()), Some("combo-sound"));
        assert!(is_exact_match("Git: Fetch", "fetch") && !is_exact_match("Git: Fetch All", "fetch"));
    }

    #[test]
    fn fuzzy_search_rank_and_highlights() {
        assert_eq!(rank_match("File: Save", "sav"), Some(0));
        assert_eq!(rank_match("File: Save As", "as"), Some(1));
        assert!(matches_query("Select Show Lines", "ssl"));
        assert_eq!(rank_match("Select Show Lines", "ssl"), Some(4));

        let spans = match_spans("File: Save As...", "sa");
        assert!(!spans.is_empty());
        // "Sa" in Save starts at byte index 6 ("File: " = 6 chars).
        assert_eq!(spans[0].0, 6);

        assert!(match_spans("Selection Move Line Up", "stop").is_empty());
    }

    #[test]
    fn chooser_state_filters_orders_and_selects() {
        let items = vec![
            Choice::from_legacy_written("File: Save   (Ctrl+S)"),
            Choice::from_legacy_written("File: Save As   (Ctrl+Shift+S)"),
            Choice::from_legacy_written("Edit: Find   (Ctrl+F)"),
            Choice::new("line", "Go to line"),
        ];
        let mut chooser = ChooserState::new(items);
        chooser.set_query("sa");
        let ids = chooser.filtered_ids();
        assert!(!ids.is_empty());
        assert!(ids.iter().any(|s| s.contains("Save")));
        // keyboard selection moves.
        let first = chooser.selected_choice().unwrap().id.clone();
        chooser.select_next();
        let second = chooser.selected_choice().unwrap().id.clone();
        assert_ne!(first, second);
        chooser.select_prev();
        assert_eq!(chooser.selected_choice().unwrap().id, first);
    }

    #[test]
    fn popup_placement_keeps_menu_inside_frame() {
        let frame = Rect::new(0.0, 0.0, 800.0, 600.0);
        let anchor = Rect::new(700.0, 580.0, 780.0, 600.0);
        let placed = place_popup(
            MenuPlacement::Below,
            200.0,
            300.0,
            anchor,
            Rect::default(),
            frame,
            4.0,
        );
        assert!(placed.min_x >= frame.min_x);
        assert!(placed.max_x <= frame.max_x);
        assert!(placed.min_y >= frame.min_y);
        assert!(placed.max_y <= frame.max_y);

        let ctx = place_popup(
            MenuPlacement::AtPoint,
            200.0,
            100.0,
            Rect::new(790.0, 10.0, 790.0, 10.0),
            Rect::default(),
            frame,
            4.0,
        );
        assert!(ctx.min_x >= 0.0);
        assert!(ctx.max_x <= 800.0);
    }
}
