use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::Font;
use horizon_graphics::effects::GlassParams;
use horizon_input::{
    Event, InputEvent, InputState, Key, Modifiers, MouseButton, Phase, PointerKind,
};

use crate::look::parts::Variant;
use crate::look::{OFF, State};
use crate::panels::glass_fill;
use crate::skin::renderer::SkinState;
use crate::{Action, Cursor, EventCtx, Paint, Theme, Ui, Widget, WidgetId};

/// Named key constants matching C# `OnScreenKeyboard` and extended virtual keys.
pub const KEY_BACKSPACE: &str = "DEL";
pub const KEY_SPACE: &str = "SPACE";
pub const KEY_ENTER: &str = "ENTER";
pub const KEY_SHIFT: &str = "SHIFT";
pub const KEY_CAPS: &str = "CAPS";
pub const KEY_TAB: &str = "TAB";
pub const KEY_SYMBOLS: &str = "?123";
pub const KEY_SYMBOLS_ALT: &str = "=\\<";
pub const KEY_LETTERS: &str = "ABC";
pub const KEY_NEXT_FIELD: &str = "NEXT";
pub const KEY_PREV_FIELD: &str = "PREV";
pub const KEY_LEFT: &str = "LEFT";
pub const KEY_RIGHT: &str = "RIGHT";
pub const KEY_UP: &str = "UP";
pub const KEY_DOWN: &str = "DOWN";
pub const KEY_CTRL: &str = "CTRL";
pub const KEY_ALT: &str = "ALT";
pub const KEY_SUPER: &str = "CMD";
pub const KEY_ESC: &str = "ESC";

const KEY_SPACING: f32 = 6.0;
const KEY_PADDING: f32 = 8.0;
const DEFAULT_KEY_W: f32 = 54.0;
const DEFAULT_KEY_H: f32 = 46.0;
const REPEAT_DELAY: f32 = 0.42;
const REPEAT_INTERVAL: f32 = 0.034;
const FAST_ARROW_AFTER: f32 = 1.0;
const FAST_ARROW_INTERVAL: f32 = 1.0 / 80.0;
const MAX_REPEATS_PER_TICK: usize = 6;
const LONG_PRESS_SECS: f32 = 0.45;
const VARIANT_CELL_W: f32 = 34.0;
const VARIANT_CELL_H: f32 = 34.0;
const MAX_PENDING_EVENTS: usize = 256;

/// Editing / navigation command produced by keyboard shortcuts or virtual keys.
///
/// Mirrors the editing key codes in C# `UIKeyboard`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EditAction {
    Backspace,
    WordBackspace,
    Delete,
    WordDelete,
    Enter,
    Tab,
    ShiftTab,
    Escape,
    SelectAll,
    Copy,
    Cut,
    Paste,
    Left,
    Right,
    WordLeft,
    WordRight,
    Home,
    End,
    SelectLeft,
    SelectRight,
    SelectWordLeft,
    SelectWordRight,
    SelectHome,
    SelectEnd,
    Up,
    Down,
    SelectUp,
    SelectDown,
    PageUp,
    PageDown,
    SelectPageUp,
    SelectPageDown,
    TextStart,
    TextEnd,
    SelectTextStart,
    SelectTextEnd,
    Undo,
    Redo,
    ToggleComment,
    Duplicate,
    NextOccurrence,
    CaretAbove,
    CaretBelow,
    CaretsAtLineEnds,
    SelectAllOccurrences,
    SelectLine,
    CopyLinesUp,
    CopyLinesDown,
    ToggleBlockComment,
    Fold,
    Unfold,
    Complete,
    MoveLinesUp,
    MoveLinesDown,
    BoxUp,
    BoxDown,
    BoxLeft,
    BoxRight,
    KillLine,
    Yank,
    Transpose,
    OpenLine,
    ParameterInfo,
    ToggleStar,
    PickAndOpen,
    NextField,
    PrevField,
}

impl EditAction {
    /// Stable numeric command ID for `Action::Command(u64)`.
    pub const fn command_id(self) -> u64 {
        0x4B42_0000 + (self as u64)
    }

    pub const fn moves_caret(self) -> bool {
        matches!(
            self,
            Self::Left
                | Self::Right
                | Self::Up
                | Self::Down
                | Self::WordLeft
                | Self::WordRight
                | Self::SelectLeft
                | Self::SelectRight
                | Self::SelectUp
                | Self::SelectDown
                | Self::SelectWordLeft
                | Self::SelectWordRight
        )
    }

    /// Converts this action into a matching `horizon_input::Event` for target widgets.
    pub fn to_input_event(self, time: f64, mouse: Vec2, repeat: bool) -> Event {
        let (key, modifiers) = match self {
            Self::Backspace => (Key::Backspace, Modifiers::default()),
            Self::WordBackspace => (
                Key::Backspace,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::Delete => (Key::Delete, Modifiers::default()),
            Self::WordDelete => (
                Key::Delete,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::Enter => (Key::Enter, Modifiers::default()),
            Self::Tab | Self::NextField => (Key::Tab, Modifiers::default()),
            Self::ShiftTab | Self::PrevField => (
                Key::Tab,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::Escape => (Key::Escape, Modifiers::default()),
            Self::SelectAll => (
                Key::A,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::Copy => (
                Key::C,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::Cut => (
                Key::X,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::Paste => (
                Key::V,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::Left => (Key::Left, Modifiers::default()),
            Self::Right => (Key::Right, Modifiers::default()),
            Self::WordLeft => (
                Key::Left,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::WordRight => (
                Key::Right,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::Home => (Key::Home, Modifiers::default()),
            Self::End => (Key::End, Modifiers::default()),
            Self::SelectLeft => (
                Key::Left,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::SelectRight => (
                Key::Right,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::SelectWordLeft => (
                Key::Left,
                Modifiers {
                    control: true,
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::SelectWordRight => (
                Key::Right,
                Modifiers {
                    control: true,
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::SelectHome => (
                Key::Home,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::SelectEnd => (
                Key::End,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::Up => (Key::Up, Modifiers::default()),
            Self::Down => (Key::Down, Modifiers::default()),
            Self::SelectUp => (
                Key::Up,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::SelectDown => (
                Key::Down,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::PageUp => (Key::PageUp, Modifiers::default()),
            Self::PageDown => (Key::PageDown, Modifiers::default()),
            Self::SelectPageUp => (
                Key::PageUp,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::SelectPageDown => (
                Key::PageDown,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::TextStart => (
                Key::Home,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::TextEnd => (
                Key::End,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::SelectTextStart => (
                Key::Home,
                Modifiers {
                    control: true,
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::SelectTextEnd => (
                Key::End,
                Modifiers {
                    control: true,
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::Undo => (
                Key::Z,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::Redo => (
                Key::Z,
                Modifiers {
                    control: true,
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::ToggleComment => (
                Key::Slash,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::Duplicate => (
                Key::D,
                Modifiers {
                    control: true,
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::NextOccurrence => (
                Key::D,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::CaretAbove => (
                Key::Up,
                Modifiers {
                    control: true,
                    alt: true,
                    ..Default::default()
                },
            ),
            Self::CaretBelow => (
                Key::Down,
                Modifiers {
                    control: true,
                    alt: true,
                    ..Default::default()
                },
            ),
            Self::CaretsAtLineEnds => (
                Key::I,
                Modifiers {
                    shift: true,
                    alt: true,
                    ..Default::default()
                },
            ),
            Self::SelectAllOccurrences => (
                Key::L,
                Modifiers {
                    control: true,
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::SelectLine => (
                Key::L,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::CopyLinesUp => (
                Key::Up,
                Modifiers {
                    shift: true,
                    alt: true,
                    ..Default::default()
                },
            ),
            Self::CopyLinesDown => (
                Key::Down,
                Modifiers {
                    shift: true,
                    alt: true,
                    ..Default::default()
                },
            ),
            Self::ToggleBlockComment => (
                Key::A,
                Modifiers {
                    shift: true,
                    alt: true,
                    ..Default::default()
                },
            ),
            Self::Fold => (
                Key::LeftBracket,
                Modifiers {
                    control: true,
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::Unfold => (
                Key::RightBracket,
                Modifiers {
                    control: true,
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::Complete => (
                Key::Space,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::MoveLinesUp => (
                Key::Up,
                Modifiers {
                    alt: true,
                    ..Default::default()
                },
            ),
            Self::MoveLinesDown => (
                Key::Down,
                Modifiers {
                    alt: true,
                    ..Default::default()
                },
            ),
            Self::BoxUp => (
                Key::Up,
                Modifiers {
                    shift: true,
                    alt: true,
                    ..Default::default()
                },
            ),
            Self::BoxDown => (
                Key::Down,
                Modifiers {
                    shift: true,
                    alt: true,
                    ..Default::default()
                },
            ),
            Self::BoxLeft => (
                Key::Left,
                Modifiers {
                    shift: true,
                    alt: true,
                    ..Default::default()
                },
            ),
            Self::BoxRight => (
                Key::Right,
                Modifiers {
                    shift: true,
                    alt: true,
                    ..Default::default()
                },
            ),
            Self::KillLine => (
                Key::K,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::Yank => (
                Key::Y,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::Transpose => (
                Key::T,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::OpenLine => (
                Key::O,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            Self::ParameterInfo => (
                Key::Space,
                Modifiers {
                    control: true,
                    shift: true,
                    ..Default::default()
                },
            ),
            Self::ToggleStar => (
                Key::K,
                Modifiers {
                    alt: true,
                    ..Default::default()
                },
            ),
            Self::PickAndOpen => (
                Key::Enter,
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
        };
        Event {
            time,
            event: InputEvent::Key {
                key,
                down: true,
                repeat,
            },
            modifiers,
            mouse,
        }
    }
}

/// Maps a hardware key + modifier state to `(EditAction, repeats)` matching C# `UIKeyboard.Meaning`.
pub fn meaning_of(
    key: Key,
    primary: bool,
    shift: bool,
    alt: bool,
    mac: bool,
    visual_studio: bool,
    control: bool,
) -> Option<(EditAction, bool)> {
    if mac && control && !primary && !alt && !shift {
        if let Some(cocoa) = match key {
            Key::A => Some((EditAction::Home, false)),
            Key::E => Some((EditAction::End, false)),
            Key::F => Some((EditAction::Right, true)),
            Key::B => Some((EditAction::Left, true)),
            Key::N => Some((EditAction::Down, true)),
            Key::P => Some((EditAction::Up, true)),
            Key::D => Some((EditAction::Delete, true)),
            Key::H => Some((EditAction::Backspace, true)),
            Key::K => Some((EditAction::KillLine, false)),
            Key::Y => Some((EditAction::Yank, false)),
            Key::T => Some((EditAction::Transpose, false)),
            Key::O => Some((EditAction::OpenLine, false)),
            _ => None,
        } {
            return Some(cocoa);
        }
    }

    if visual_studio {
        let vs = match key {
            Key::Up if alt && shift && !primary => Some((EditAction::BoxUp, true)),
            Key::Down if alt && shift && !primary => Some((EditAction::BoxDown, true)),
            Key::Left if alt && shift && !primary => Some((EditAction::BoxLeft, true)),
            Key::Right if alt && shift && !primary => Some((EditAction::BoxRight, true)),
            Key::D if primary && !shift && !alt => Some((EditAction::Duplicate, false)),
            Key::Period if alt && shift && !primary => Some((EditAction::NextOccurrence, false)),
            Key::Semicolon if alt && shift && !primary => {
                Some((EditAction::SelectAllOccurrences, false))
            }
            _ => None,
        };
        if vs.is_some() {
            return vs;
        }
    }

    match key {
        Key::Backspace if mac && alt => Some((EditAction::WordBackspace, true)),
        Key::Delete if mac && alt => Some((EditAction::WordDelete, true)),
        Key::Left if mac && primary => Some((
            if shift {
                EditAction::SelectHome
            } else {
                EditAction::Home
            },
            false,
        )),
        Key::Right if mac && primary => Some((
            if shift {
                EditAction::SelectEnd
            } else {
                EditAction::End
            },
            false,
        )),
        Key::Left if mac && alt => Some((
            if shift {
                EditAction::SelectWordLeft
            } else {
                EditAction::WordLeft
            },
            true,
        )),
        Key::Right if mac && alt => Some((
            if shift {
                EditAction::SelectWordRight
            } else {
                EditAction::WordRight
            },
            true,
        )),
        Key::Up if mac && primary && !alt => Some((
            if shift {
                EditAction::SelectTextStart
            } else {
                EditAction::TextStart
            },
            false,
        )),
        Key::Down if mac && primary && !alt => Some((
            if shift {
                EditAction::SelectTextEnd
            } else {
                EditAction::TextEnd
            },
            false,
        )),
        Key::Backspace => Some((
            if primary {
                EditAction::WordBackspace
            } else {
                EditAction::Backspace
            },
            true,
        )),
        Key::Delete => Some((
            if primary {
                EditAction::WordDelete
            } else {
                EditAction::Delete
            },
            true,
        )),
        Key::Enter | Key::KeypadEnter => {
            if primary {
                if alt || shift {
                    None
                } else {
                    Some((EditAction::PickAndOpen, false))
                }
            } else {
                Some((EditAction::Enter, false))
            }
        }
        Key::Tab => {
            if primary {
                None
            } else if shift {
                Some((EditAction::ShiftTab, false))
            } else {
                Some((EditAction::Tab, false))
            }
        }
        Key::Escape => Some((EditAction::Escape, false)),
        Key::Left | Key::Right if alt && !primary => None,
        Key::Left => Some((
            match (shift, primary) {
                (true, true) => EditAction::SelectWordLeft,
                (true, false) => EditAction::SelectLeft,
                (false, true) => EditAction::WordLeft,
                (false, false) => EditAction::Left,
            },
            true,
        )),
        Key::Right => Some((
            match (shift, primary) {
                (true, true) => EditAction::SelectWordRight,
                (true, false) => EditAction::SelectRight,
                (false, true) => EditAction::WordRight,
                (false, false) => EditAction::Right,
            },
            true,
        )),
        Key::Home => Some((
            match (shift, primary) {
                (true, true) => EditAction::SelectTextStart,
                (false, true) => EditAction::TextStart,
                (true, false) => EditAction::SelectHome,
                (false, false) => EditAction::Home,
            },
            false,
        )),
        Key::End => Some((
            match (shift, primary) {
                (true, true) => EditAction::SelectTextEnd,
                (false, true) => EditAction::TextEnd,
                (true, false) => EditAction::SelectEnd,
                (false, false) => EditAction::End,
            },
            false,
        )),
        Key::Up if alt && primary => Some((EditAction::CaretAbove, true)),
        Key::Down if alt && primary => Some((EditAction::CaretBelow, true)),
        Key::Up if alt && shift => Some((EditAction::CopyLinesUp, true)),
        Key::Down if alt && shift => Some((EditAction::CopyLinesDown, true)),
        Key::Up if alt => Some((EditAction::MoveLinesUp, true)),
        Key::Down if alt => Some((EditAction::MoveLinesDown, true)),
        Key::Up => Some((
            if shift {
                EditAction::SelectUp
            } else {
                EditAction::Up
            },
            true,
        )),
        Key::Down => Some((
            if shift {
                EditAction::SelectDown
            } else {
                EditAction::Down
            },
            true,
        )),
        Key::PageUp => Some((
            if shift {
                EditAction::SelectPageUp
            } else {
                EditAction::PageUp
            },
            true,
        )),
        Key::PageDown => Some((
            if shift {
                EditAction::SelectPageDown
            } else {
                EditAction::PageDown
            },
            true,
        )),
        Key::Z if primary && shift => Some((EditAction::Redo, true)),
        Key::Z if primary => Some((EditAction::Undo, true)),
        Key::Y if primary => Some((EditAction::Redo, true)),
        Key::Slash if primary => Some((EditAction::ToggleComment, false)),
        Key::D if primary && shift => Some((EditAction::Duplicate, false)),
        Key::D if primary => Some((EditAction::NextOccurrence, false)),
        Key::L if primary && shift => Some((EditAction::SelectAllOccurrences, false)),
        Key::L if primary => Some((EditAction::SelectLine, true)),
        Key::K if alt && !shift && !primary => Some((EditAction::ToggleStar, false)),
        Key::I if alt && shift && !primary => Some((EditAction::CaretsAtLineEnds, false)),
        Key::A if alt && shift && !primary => Some((EditAction::ToggleBlockComment, false)),
        Key::LeftBracket if primary && shift => Some((EditAction::Fold, false)),
        Key::RightBracket if primary && shift => Some((EditAction::Unfold, false)),
        Key::Space if primary && shift => Some((EditAction::ParameterInfo, false)),
        Key::Space if primary => Some((EditAction::Complete, false)),
        Key::A if primary => Some((EditAction::SelectAll, false)),
        Key::C if primary => Some((EditAction::Copy, false)),
        Key::X if primary => Some((EditAction::Cut, false)),
        Key::V if primary => Some((EditAction::Paste, false)),
        _ => None,
    }
}

/// US keyboard character mapping for a `Key` + `shift`, matching C# `UIKeyboard.CharacterOf`.
pub fn character_of(key: Key, shift: bool) -> Option<char> {
    let raw = match key {
        Key::A => 'a',
        Key::B => 'b',
        Key::C => 'c',
        Key::D => 'd',
        Key::E => 'e',
        Key::F => 'f',
        Key::G => 'g',
        Key::H => 'h',
        Key::I => 'i',
        Key::J => 'j',
        Key::K => 'k',
        Key::L => 'l',
        Key::M => 'm',
        Key::N => 'n',
        Key::O => 'o',
        Key::P => 'p',
        Key::Q => 'q',
        Key::R => 'r',
        Key::S => 's',
        Key::T => 't',
        Key::U => 'u',
        Key::V => 'v',
        Key::W => 'w',
        Key::X => 'x',
        Key::Y => 'y',
        Key::Z => 'z',
        Key::Number0 => return Some(if shift { ')' } else { '0' }),
        Key::Number1 => return Some(if shift { '!' } else { '1' }),
        Key::Number2 => return Some(if shift { '@' } else { '2' }),
        Key::Number3 => return Some(if shift { '#' } else { '3' }),
        Key::Number4 => return Some(if shift { '$' } else { '4' }),
        Key::Number5 => return Some(if shift { '%' } else { '5' }),
        Key::Number6 => return Some(if shift { '^' } else { '6' }),
        Key::Number7 => return Some(if shift { '&' } else { '7' }),
        Key::Number8 => return Some(if shift { '*' } else { '8' }),
        Key::Number9 => return Some(if shift { '(' } else { '9' }),
        Key::Space => return Some(' '),
        Key::Comma => return Some(if shift { '<' } else { ',' }),
        Key::Period => return Some(if shift { '>' } else { '.' }),
        Key::Slash => return Some(if shift { '?' } else { '/' }),
        Key::Semicolon => return Some(if shift { ':' } else { ';' }),
        Key::Apostrophe => return Some(if shift { '"' } else { '\'' }),
        Key::LeftBracket => return Some(if shift { '{' } else { '[' }),
        Key::RightBracket => return Some(if shift { '}' } else { ']' }),
        Key::BackSlash => return Some(if shift { '|' } else { '\\' }),
        Key::Minus => return Some(if shift { '_' } else { '-' }),
        Key::Equal => return Some(if shift { '+' } else { '=' }),
        Key::GraveAccent => return Some(if shift { '~' } else { '`' }),
        _ => return None,
    };
    Some(if shift { raw.to_ascii_uppercase() } else { raw })
}

/// Active IME / dead-key composition state matching `UICompositor` and `InputEvent::Composition`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompositionState {
    pub text: String,
    pub cursor: Option<Range<usize>>,
    pub active: bool,
}

impl CompositionState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update(&mut self, text: impl Into<String>, cursor: Option<Range<usize>>) -> InputEvent {
        let text = text.into();
        let len = text.len();
        let clamped = cursor.map(|r| r.start.min(len)..r.end.min(len));
        self.active = !text.is_empty();
        self.text = text.clone();
        self.cursor = clamped.clone();
        InputEvent::Composition {
            text,
            cursor: clamped,
        }
    }

    pub fn commit(&mut self) -> Option<InputEvent> {
        if !self.active && self.text.is_empty() {
            return None;
        }
        let out = std::mem::take(&mut self.text);
        self.cursor = None;
        self.active = false;
        Some(InputEvent::Text(out))
    }

    pub fn cancel(&mut self) -> InputEvent {
        self.text.clear();
        self.cursor = None;
        self.active = false;
        InputEvent::Composition {
            text: String::new(),
            cursor: None,
        }
    }
}

/// International dead-key / diacritic composition helper.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeadKeyComposer {
    pending: Option<char>,
}

impl DeadKeyComposer {
    pub fn new() -> Self {
        Self { pending: None }
    }

    pub fn pending(&self) -> Option<char> {
        self.pending
    }

    pub fn is_dead_key(ch: char) -> bool {
        matches!(ch, '´' | '`' | '^' | '¨' | '~' | '¸' | '°')
    }

    pub fn combine(dead: char, base: char) -> Option<char> {
        match (dead, base) {
            ('´', 'a') => Some('á'),
            ('´', 'e') => Some('é'),
            ('´', 'i') => Some('í'),
            ('´', 'o') => Some('ó'),
            ('´', 'u') => Some('ú'),
            ('´', 'y') => Some('ý'),
            ('´', 'A') => Some('Á'),
            ('´', 'E') => Some('É'),
            ('´', 'I') => Some('Í'),
            ('´', 'O') => Some('Ó'),
            ('´', 'U') => Some('Ú'),
            ('´', 'Y') => Some('Ý'),
            ('`', 'a') => Some('à'),
            ('`', 'e') => Some('è'),
            ('`', 'i') => Some('ì'),
            ('`', 'o') => Some('ò'),
            ('`', 'u') => Some('ù'),
            ('`', 'A') => Some('À'),
            ('`', 'E') => Some('È'),
            ('`', 'I') => Some('Ì'),
            ('`', 'O') => Some('Ò'),
            ('`', 'U') => Some('Ù'),
            ('^', 'a') => Some('â'),
            ('^', 'e') => Some('ê'),
            ('^', 'i') => Some('î'),
            ('^', 'o') => Some('ô'),
            ('^', 'u') => Some('û'),
            ('^', 'A') => Some('Â'),
            ('^', 'E') => Some('Ê'),
            ('^', 'I') => Some('Î'),
            ('^', 'O') => Some('Ô'),
            ('^', 'U') => Some('Û'),
            ('¨', 'a') => Some('ä'),
            ('¨', 'e') => Some('ë'),
            ('¨', 'i') => Some('ï'),
            ('¨', 'o') => Some('ö'),
            ('¨', 'u') => Some('ü'),
            ('¨', 'y') => Some('ÿ'),
            ('¨', 'A') => Some('Ä'),
            ('¨', 'E') => Some('Ë'),
            ('¨', 'I') => Some('Ï'),
            ('¨', 'O') => Some('Ö'),
            ('¨', 'U') => Some('Ü'),
            ('~', 'a') => Some('ã'),
            ('~', 'n') => Some('ñ'),
            ('~', 'o') => Some('õ'),
            ('~', 'A') => Some('Ã'),
            ('~', 'N') => Some('Ñ'),
            ('~', 'O') => Some('Õ'),
            ('¸', 'c') => Some('ç'),
            ('¸', 'C') => Some('Ç'),
            ('°', 'a') => Some('å'),
            ('°', 'A') => Some('Å'),
            _ => None,
        }
    }

    /// Feeds a character through dead-key composition and updates `composition`, returning produced `InputEvent`s.
    pub fn feed(&mut self, ch: char, composition: &mut CompositionState) -> Vec<InputEvent> {
        let mut out = Vec::new();
        if let Some(dead) = self.pending.take() {
            if ch == dead {
                out.push(composition.cancel());
                out.push(InputEvent::Text(dead.to_string()));
                return out;
            }
            if ch == ' ' {
                out.push(composition.cancel());
                out.push(InputEvent::Text(dead.to_string()));
                return out;
            }
            if let Some(combined) = Self::combine(dead, ch) {
                out.push(composition.cancel());
                out.push(InputEvent::Text(combined.to_string()));
                return out;
            }
            out.push(composition.cancel());
            if Self::is_dead_key(ch) {
                out.push(InputEvent::Text(dead.to_string()));
                self.pending = Some(ch);
                let s = ch.to_string();
                let len = s.len();
                out.push(composition.update(s, Some(0..len)));
                return out;
            }
            out.push(InputEvent::Text(format!("{dead}{ch}")));
            return out;
        }

        if Self::is_dead_key(ch) {
            self.pending = Some(ch);
            let s = ch.to_string();
            let len = s.len();
            out.push(composition.update(s, Some(0..len)));
        } else {
            out.push(InputEvent::Text(ch.to_string()));
        }
        out
    }

    pub fn clear(&mut self, composition: &mut CompositionState) -> Option<InputEvent> {
        self.pending = None;
        composition.active.then(|| composition.cancel())
    }
}

/// Latch state for a modifier key on [`OnScreenKeyboard`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModifierMode {
    #[default]
    Off,
    Latched,
    Locked,
}

impl ModifierMode {
    pub fn is_active(self) -> bool {
        !matches!(self, Self::Off)
    }

    pub fn toggle_latch(self, allow_lock: bool) -> Self {
        match self {
            Self::Off => Self::Latched,
            Self::Latched => {
                if allow_lock {
                    Self::Locked
                } else {
                    Self::Off
                }
            }
            Self::Locked => Self::Off,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModifierKey {
    Shift,
    Ctrl,
    Alt,
    Super,
}

/// Tracks latched, locked, and physically/touch-held modifiers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModifierLatch {
    pub shift: ModifierMode,
    pub caps_lock: bool,
    pub ctrl: ModifierMode,
    pub alt: ModifierMode,
    pub super_key: ModifierMode,
    pub held_shift: usize,
    pub held_ctrl: usize,
    pub held_alt: usize,
    pub held_super: usize,
    pub double_tap_caps: bool,
}

impl ModifierLatch {
    pub fn shift_active(&self) -> bool {
        self.shift.is_active() || self.held_shift > 0
    }

    pub fn ctrl_active(&self) -> bool {
        self.ctrl.is_active() || self.held_ctrl > 0
    }

    pub fn alt_active(&self) -> bool {
        self.alt.is_active() || self.held_alt > 0
    }

    pub fn super_active(&self) -> bool {
        self.super_key.is_active() || self.held_super > 0
    }

    /// Whether letters capitalize right now (`shift_active != caps_lock`), matching C# `Capitals`.
    pub fn capitals(&self) -> bool {
        self.shift_active() != self.caps_lock
    }

    pub fn to_input_modifiers(&self) -> Modifiers {
        Modifiers {
            shift: self.shift_active(),
            control: self.ctrl_active(),
            alt: self.alt_active(),
            super_key: self.super_active(),
        }
    }

    pub fn press_modifier(&mut self, key: ModifierKey) {
        match key {
            ModifierKey::Shift => {
                if self.double_tap_caps && self.shift == ModifierMode::Latched {
                    self.shift = ModifierMode::Off;
                    self.caps_lock = !self.caps_lock;
                } else {
                    self.shift = self.shift.toggle_latch(false);
                }
            }
            ModifierKey::Ctrl => self.ctrl = self.ctrl.toggle_latch(true),
            ModifierKey::Alt => self.alt = self.alt.toggle_latch(true),
            ModifierKey::Super => self.super_key = self.super_key.toggle_latch(true),
        }
    }

    pub fn set_held(&mut self, key: ModifierKey, down: bool) {
        let count = match key {
            ModifierKey::Shift => &mut self.held_shift,
            ModifierKey::Ctrl => &mut self.held_ctrl,
            ModifierKey::Alt => &mut self.held_alt,
            ModifierKey::Super => &mut self.held_super,
        };
        if down {
            *count += 1;
        } else {
            *count = count.saturating_sub(1);
        }
    }

    pub fn consume_oneshot(&mut self) {
        if self.shift == ModifierMode::Latched {
            self.shift = ModifierMode::Off;
        }
        if self.ctrl == ModifierMode::Latched {
            self.ctrl = ModifierMode::Off;
        }
        if self.alt == ModifierMode::Latched {
            self.alt = ModifierMode::Off;
        }
        if self.super_key == ModifierMode::Latched {
            self.super_key = ModifierMode::Off;
        }
    }
}

/// One key of an [`OnScreenKeyboard`].
///
/// Mirrors C# `KeyDefinition`.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyDefinition {
    pub label: String,
    pub types: String,
    pub shifted_types: Option<String>,
    pub alt_variants: Vec<String>,
    pub sprite: String,
    pub width: f32,
}

impl KeyDefinition {
    pub fn new(label: impl Into<String>, types: impl Into<String>) -> Self {
        let label = label.into();
        let types = types.into();
        Self {
            sprite: sprite_for(&label),
            width: width_for(&label),
            label,
            types,
            shifted_types: None,
            alt_variants: Vec::new(),
        }
    }

    pub fn of(label: impl Into<String>) -> Self {
        let label = label.into();
        let types = if label.chars().count() == 1 || is_named_key(&label) {
            label.clone()
        } else {
            String::new()
        };
        let mut def = Self::new(label, types);
        def.shifted_types = default_shifted_for(&def.types).map(str::to_string);
        def.alt_variants = default_variants_for(&def.types)
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        def
    }

    pub fn with_shifted(mut self, shifted: impl Into<String>) -> Self {
        self.shifted_types = Some(shifted.into());
        self
    }

    pub fn with_variants(mut self, variants: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.alt_variants = variants.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_sprite(mut self, sprite: impl Into<String>) -> Self {
        self.sprite = sprite.into();
        self
    }

    pub fn with_width(mut self, width: f32) -> Self {
        self.width = width.max(0.5);
        self
    }
}

pub fn is_named_key(label: &str) -> bool {
    matches!(
        label,
        KEY_BACKSPACE
            | KEY_SPACE
            | KEY_ENTER
            | KEY_SHIFT
            | KEY_CAPS
            | KEY_TAB
            | KEY_SYMBOLS
            | KEY_SYMBOLS_ALT
            | KEY_LETTERS
            | KEY_NEXT_FIELD
            | KEY_PREV_FIELD
            | KEY_LEFT
            | KEY_RIGHT
            | KEY_UP
            | KEY_DOWN
            | KEY_CTRL
            | KEY_ALT
            | KEY_SUPER
            | KEY_ESC
    )
}

pub fn sprite_for(label: &str) -> String {
    let named = match label {
        "`" => Some("grave"),
        "-" => Some("minus"),
        "=" => Some("equals"),
        "[" => Some("lbracket"),
        "]" => Some("rbracket"),
        "\\" => Some("backslash"),
        ";" => Some("semicolon"),
        "'" => Some("quote"),
        "," => Some("comma"),
        "." => Some("period"),
        "/" => Some("slash"),
        KEY_BACKSPACE => Some("backspace"),
        KEY_SPACE => Some("space"),
        KEY_ENTER => Some("enter"),
        KEY_SHIFT => Some("shift"),
        KEY_CAPS => Some("caps"),
        KEY_TAB => Some("tab"),
        KEY_ESC => Some("esc"),
        KEY_CTRL => Some("ctrl"),
        KEY_ALT => Some("alt"),
        KEY_UP => Some("up"),
        KEY_DOWN => Some("down"),
        KEY_LEFT => Some("left"),
        KEY_RIGHT => Some("right"),
        _ => None,
    };
    if let Some(n) = named {
        return format!("key_{n}");
    }
    if label.len() == 1 {
        let ch = label.as_bytes()[0] as char;
        if ch.is_ascii_alphanumeric() {
            return format!("key_{}", ch.to_ascii_lowercase());
        }
    }
    String::new()
}

pub fn width_for(label: &str) -> f32 {
    match label {
        KEY_SPACE => 5.5,
        KEY_BACKSPACE | KEY_ENTER | KEY_SHIFT | KEY_CAPS | KEY_TAB => 1.75,
        KEY_SYMBOLS | KEY_SYMBOLS_ALT | KEY_LETTERS | KEY_NEXT_FIELD | KEY_PREV_FIELD => 1.5,
        KEY_CTRL | KEY_ALT | KEY_SUPER => 1.25,
        _ => 1.0,
    }
}

fn default_shifted_for(types: &str) -> Option<&'static str> {
    match types {
        "`" => Some("~"),
        "1" => Some("!"),
        "2" => Some("@"),
        "3" => Some("#"),
        "4" => Some("$"),
        "5" => Some("%"),
        "6" => Some("^"),
        "7" => Some("&"),
        "8" => Some("*"),
        "9" => Some("("),
        "0" => Some(")"),
        "-" => Some("_"),
        "=" => Some("+"),
        "[" => Some("{"),
        "]" => Some("}"),
        "\\" => Some("|"),
        ";" => Some(":"),
        "'" => Some("\""),
        "," => Some("<"),
        "." => Some(">"),
        "/" => Some("?"),
        _ => None,
    }
}

fn default_variants_for(types: &str) -> &'static [&'static str] {
    match types {
        "A" | "a" => &["à", "á", "â", "ä", "ã", "å", "æ"],
        "E" | "e" => &["è", "é", "ê", "ë", "ē"],
        "I" | "i" => &["ì", "í", "î", "ï", "ī"],
        "O" | "o" => &["ò", "ó", "ô", "ö", "õ", "ø", "œ"],
        "U" | "u" => &["ù", "ú", "û", "ü", "ū"],
        "C" | "c" => &["ç", "ć", "č"],
        "N" | "n" => &["ñ", "ń"],
        "S" | "s" => &["ß", "ś", "š"],
        "Y" | "y" => &["ý", "ÿ"],
        "Z" | "z" => &["ž", "ź", "ż"],
        _ => &[],
    }
}

/// Built-in [`OnScreenKeyboard`] layout presets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyboardLayout {
    Numeric,
    #[default]
    Alphanumeric,
    Full,
    Symbols,
    SymbolsExtended,
    International,
    Custom,
}

fn build_rows(rows: &[&[&str]]) -> Vec<Vec<KeyDefinition>> {
    rows.iter()
        .map(|row| row.iter().map(|&lbl| KeyDefinition::of(lbl)).collect())
        .collect()
}

pub fn numeric_layout() -> Vec<Vec<KeyDefinition>> {
    build_rows(&[
        &["1", "2", "3"],
        &["4", "5", "6"],
        &["7", "8", "9"],
        &[".", "0", KEY_BACKSPACE],
    ])
}

pub fn alphanumeric_layout() -> Vec<Vec<KeyDefinition>> {
    build_rows(&[
        &["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
        &["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P"],
        &["A", "S", "D", "F", "G", "H", "J", "K", "L", "-"],
        &[
            KEY_SHIFT,
            "Z",
            "X",
            "C",
            "V",
            "B",
            "N",
            "M",
            ".",
            KEY_BACKSPACE,
        ],
        &[
            KEY_SYMBOLS,
            KEY_LEFT,
            KEY_RIGHT,
            KEY_SPACE,
            KEY_NEXT_FIELD,
            KEY_ENTER,
        ],
    ])
}

pub fn full_layout() -> Vec<Vec<KeyDefinition>> {
    build_rows(&[
        &[
            "`",
            "1",
            "2",
            "3",
            "4",
            "5",
            "6",
            "7",
            "8",
            "9",
            "0",
            "-",
            "=",
            KEY_BACKSPACE,
        ],
        &[
            KEY_TAB, "Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P", "[", "]", "\\",
        ],
        &[
            KEY_CAPS, "A", "S", "D", "F", "G", "H", "J", "K", "L", ";", "'", KEY_ENTER,
        ],
        &[
            KEY_SHIFT, "Z", "X", "C", "V", "B", "N", "M", ",", ".", "/", KEY_SHIFT,
        ],
        &[
            KEY_CTRL,
            KEY_ALT,
            KEY_SYMBOLS,
            KEY_SPACE,
            KEY_LEFT,
            KEY_DOWN,
            KEY_UP,
            KEY_RIGHT,
            KEY_NEXT_FIELD,
        ],
    ])
}

pub fn symbols_layout() -> Vec<Vec<KeyDefinition>> {
    build_rows(&[
        &["!", "@", "#", "$", "%", "^", "&", "*", "(", ")"],
        &["-", "_", "=", "+", "[", "]", "{", "}", "\\", "|"],
        &[
            KEY_SYMBOLS_ALT,
            "~",
            "`",
            "<",
            ">",
            ";",
            ":",
            "\"",
            "'",
            KEY_BACKSPACE,
        ],
        &[
            KEY_LETTERS,
            ",",
            ".",
            "/",
            "?",
            KEY_LEFT,
            KEY_RIGHT,
            KEY_SPACE,
            KEY_NEXT_FIELD,
            KEY_ENTER,
        ],
    ])
}

pub fn symbols_extended_layout() -> Vec<Vec<KeyDefinition>> {
    build_rows(&[
        &["€", "£", "¥", "¢", "§", "¶", "°", "•", "±", "×"],
        &["´", "`", "^", "¨", "~", "¸", "¿", "¡", "«", "»"],
        &[
            KEY_SYMBOLS,
            "ß",
            "æ",
            "œ",
            "ø",
            "å",
            "ñ",
            "ç",
            "€",
            KEY_BACKSPACE,
        ],
        &[
            KEY_LETTERS,
            KEY_LEFT,
            KEY_RIGHT,
            KEY_SPACE,
            KEY_NEXT_FIELD,
            KEY_ENTER,
        ],
    ])
}

pub fn international_layout() -> Vec<Vec<KeyDefinition>> {
    build_rows(&[
        &[
            "1",
            "2",
            "3",
            "4",
            "5",
            "6",
            "7",
            "8",
            "9",
            "0",
            "´",
            "`",
            KEY_BACKSPACE,
        ],
        &["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P", "¨", "^"],
        &[
            KEY_CAPS, "A", "S", "D", "F", "G", "H", "J", "K", "L", "ñ", "ç", KEY_ENTER,
        ],
        &[
            KEY_SHIFT, "Z", "X", "C", "V", "B", "N", "M", ",", ".", "~", KEY_SHIFT,
        ],
        &[
            KEY_SYMBOLS,
            KEY_LEFT,
            KEY_RIGHT,
            KEY_SPACE,
            KEY_UP,
            KEY_DOWN,
            KEY_NEXT_FIELD,
        ],
    ])
}

#[derive(Clone, Debug)]
struct PointerPress {
    row: usize,
    col: usize,
    held_secs: f32,
    next_repeat_at: f32,
    held_modifier: Option<ModifierKey>,
    variant_popup_open: bool,
    selected_variant: Option<usize>,
}

#[derive(Clone, Debug)]
struct VariantPopup {
    anchor_row: usize,
    anchor_col: usize,
    variants: Vec<String>,
    hovered: Option<usize>,
}

/// Virtual on-screen keyboard widget supporting layouts, symbols, arrows, next-field,
/// modifier latching, backspace/arrow repeat, multi-pointer mouse/touch, and international compositions.
///
/// Mirrors C# `OnScreenKeyboard` and `UIKeyboard` while keeping focus on the target editor.
#[derive(Clone, Debug)]
pub struct OnScreenKeyboard {
    layout_kind: KeyboardLayout,
    base_letter_layout: KeyboardLayout,
    rows: Vec<Vec<KeyDefinition>>,
    key_size: Vec2,
    key_spacing: f32,
    selected_row: usize,
    selected_col: usize,
    pub show_selection: bool,
    pub use_art: bool,
    pub steal_focus: bool,
    pub visual_studio_keys: bool,
    pub enabled: bool,
    /// Glass the keyboard sits on, see [`Panel::glass`](crate::panels::Panel::glass).
    pub glass: Option<GlassParams>,
    modifiers: ModifierLatch,
    composition: CompositionState,
    dead_keys: DeadKeyComposer,
    pointers: BTreeMap<u64, PointerPress>,
    hovered: Option<(usize, usize)>,
    variant_popup: Option<VariantPopup>,
    pending_events: VecDeque<Event>,
    pending_commands: VecDeque<EditAction>,
    last_event_time: f64,
    last_mouse_pos: Vec2,
}

impl Default for OnScreenKeyboard {
    fn default() -> Self {
        Self::new()
    }
}

impl OnScreenKeyboard {
    pub fn new() -> Self {
        Self::with_layout(KeyboardLayout::Alphanumeric)
    }

    pub fn with_layout(kind: KeyboardLayout) -> Self {
        let rows = match kind {
            KeyboardLayout::Numeric => numeric_layout(),
            KeyboardLayout::Alphanumeric | KeyboardLayout::Custom => alphanumeric_layout(),
            KeyboardLayout::Full => full_layout(),
            KeyboardLayout::Symbols => symbols_layout(),
            KeyboardLayout::SymbolsExtended => symbols_extended_layout(),
            KeyboardLayout::International => international_layout(),
        };
        let base_letter_layout = match kind {
            KeyboardLayout::Symbols | KeyboardLayout::SymbolsExtended => {
                KeyboardLayout::Alphanumeric
            }
            other => other,
        };
        Self {
            layout_kind: kind,
            base_letter_layout,
            rows,
            key_size: Vec2::new(DEFAULT_KEY_W, DEFAULT_KEY_H),
            key_spacing: KEY_SPACING,
            selected_row: 0,
            selected_col: 0,
            show_selection: true,
            use_art: true,
            steal_focus: false,
            visual_studio_keys: false,
            enabled: true,
            glass: None,
            modifiers: ModifierLatch::default(),
            composition: CompositionState::new(),
            dead_keys: DeadKeyComposer::new(),
            pointers: BTreeMap::new(),
            hovered: None,
            variant_popup: None,
            pending_events: VecDeque::new(),
            pending_commands: VecDeque::new(),
            last_event_time: 0.0,
            last_mouse_pos: Vec2::ZERO,
        }
    }

    pub fn from_labels(labels: &[&[&str]]) -> Self {
        let rows = build_rows(labels);
        Self::from_definitions(rows)
    }

    pub fn from_definitions(rows: Vec<Vec<KeyDefinition>>) -> Self {
        let mut kb = Self::with_layout(KeyboardLayout::Custom);
        if !rows.is_empty() && rows.iter().all(|r| !r.is_empty()) {
            kb.rows = rows;
        }
        kb.selected_row = 0;
        kb.selected_col = 0;
        kb
    }

    pub fn layout_kind(&self) -> KeyboardLayout {
        self.layout_kind
    }

    pub fn set_layout(&mut self, kind: KeyboardLayout) {
        if kind == KeyboardLayout::Custom {
            self.layout_kind = kind;
            return;
        }
        if !matches!(
            kind,
            KeyboardLayout::Symbols | KeyboardLayout::SymbolsExtended
        ) {
            self.base_letter_layout = kind;
        }
        self.layout_kind = kind;
        self.rows = match kind {
            KeyboardLayout::Numeric => numeric_layout(),
            KeyboardLayout::Alphanumeric => alphanumeric_layout(),
            KeyboardLayout::Full => full_layout(),
            KeyboardLayout::Symbols => symbols_layout(),
            KeyboardLayout::SymbolsExtended => symbols_extended_layout(),
            KeyboardLayout::International => international_layout(),
            KeyboardLayout::Custom => return,
        };
        self.clamp_selection();
        self.pointers.clear();
        self.variant_popup = None;
    }

    pub fn rows(&self) -> &[Vec<KeyDefinition>] {
        &self.rows
    }

    pub fn key_size(&self) -> Vec2 {
        self.key_size
    }

    pub fn set_key_size(&mut self, size: Vec2) {
        self.key_size = Vec2::new(size.x.max(24.0), size.y.max(24.0));
    }

    pub fn key_spacing(&self) -> f32 {
        self.key_spacing
    }

    pub fn set_key_spacing(&mut self, spacing: f32) {
        self.key_spacing = spacing.max(0.0);
    }

    pub fn modifiers(&self) -> &ModifierLatch {
        &self.modifiers
    }

    pub fn modifiers_mut(&mut self) -> &mut ModifierLatch {
        &mut self.modifiers
    }

    pub fn capitals(&self) -> bool {
        self.modifiers.capitals()
    }

    pub fn shift_mode(&self) -> ModifierMode {
        self.modifiers.shift
    }

    pub fn caps_locked(&self) -> bool {
        self.modifiers.caps_lock
    }

    pub fn set_double_tap_caps(&mut self, enabled: bool) {
        self.modifiers.double_tap_caps = enabled;
    }

    pub fn composition(&self) -> &CompositionState {
        &self.composition
    }

    pub fn dead_key_pending(&self) -> Option<char> {
        self.dead_keys.pending()
    }

    pub fn active_pointer_count(&self) -> usize {
        self.pointers.len()
    }

    pub fn is_variant_popup_open(&self) -> bool {
        self.variant_popup.is_some()
    }

    pub fn selected(&self) -> &str {
        self.rows
            .get(self.selected_row)
            .and_then(|r| r.get(self.selected_col))
            .map(|k| k.label.as_str())
            .unwrap_or("")
    }

    pub fn selected_pos(&self) -> (usize, usize) {
        (self.selected_row, self.selected_col)
    }

    pub fn select_label(&mut self, label: &str) -> bool {
        for (r, row) in self.rows.iter().enumerate() {
            for (c, key) in row.iter().enumerate() {
                if key.label == label {
                    self.selected_row = r;
                    self.selected_col = c;
                    return true;
                }
            }
        }
        false
    }

    pub fn select_pos(&mut self, row: usize, col: usize) {
        if row < self.rows.len() && col < self.rows[row].len() {
            self.selected_row = row;
            self.selected_col = col;
        }
    }

    /// Moves keyboard selection, picking the horizontally nearest key when changing rows.
    ///
    /// Mirrors C# `OnScreenKeyboard.Navigate`.
    pub fn navigate(&mut self, right: isize, down: isize) {
        if self.rows.is_empty() {
            return;
        }
        let new_row =
            (self.selected_row as isize + down).clamp(0, self.rows.len() as isize - 1) as usize;
        let mut new_col = self.selected_col;
        if new_row != self.selected_row {
            let font = Font::inter();
            let bounds = Rect::from_min_size(Vec2::ZERO, self.measure(&font, Vec2::splat(2000.0)));
            let rects = self.key_rects(&font, bounds);
            if let Some(cur_r) = rects
                .get(self.selected_row)
                .and_then(|r| r.get(self.selected_col))
            {
                let cur_cx = cur_r.center().x;
                let mut best = f32::MAX;
                if let Some(target_row) = rects.get(new_row) {
                    for (c, r) in target_row.iter().enumerate() {
                        let dist = (r.center().x - cur_cx).abs();
                        if dist < best {
                            best = dist;
                            new_col = c;
                        }
                    }
                }
            }
        }
        let row_len = self.rows[new_row].len().max(1);
        let final_col = (new_col as isize + right).clamp(0, row_len as isize - 1) as usize;
        self.selected_row = new_row;
        self.selected_col = final_col;
    }

    /// Like [`navigate`](Self::navigate), returning `false` when moving past an edge.
    ///
    /// Mirrors C# `OnScreenKeyboard.OnNavigate`.
    pub fn navigate_edge(&mut self, right: isize, down: isize) -> bool {
        let nr = self.selected_row as isize + down;
        let nc = self.selected_col as isize + right;
        if nr < 0 || nr >= self.rows.len() as isize {
            return false;
        }
        if down == 0 && (nc < 0 || nc >= self.rows[self.selected_row].len() as isize) {
            return false;
        }
        self.navigate(right, down);
        true
    }

    /// Activates the currently highlighted key.
    pub fn press_selected(&mut self) -> Vec<Action> {
        let mut actions = Vec::new();
        self.activate_cell(self.selected_row, self.selected_col, false, &mut |a| {
            actions.push(a);
        });
        actions
    }

    /// Activates the key matching `label` if present.
    pub fn press_label(&mut self, label: &str) -> Vec<Action> {
        if self.select_label(label) {
            self.press_selected()
        } else {
            Vec::new()
        }
    }

    pub fn drain_events(&mut self) -> Vec<Event> {
        self.pending_events.drain(..).collect()
    }

    pub fn drain_commands(&mut self) -> Vec<EditAction> {
        self.pending_commands.drain(..).collect()
    }

    /// Pushes all pending generated input events into an [`InputState`] so `Ui::update`
    /// delivers them to the currently focused target widget without stealing focus.
    pub fn apply_to_input(&mut self, input: &mut InputState) {
        for ev in self.pending_events.drain(..) {
            input.push_at(ev.time, ev.event);
        }
    }

    /// Dispatches all pending keyboard events directly to `target` without stealing focus.
    pub fn send_to_widget<W: Widget>(
        &mut self,
        target: &mut W,
        target_bounds: Rect,
        viewport: Rect,
        font: &Font,
    ) -> Vec<Action> {
        let events = self.drain_events();
        dispatch_events_no_focus(target, target_bounds, viewport, font, &events)
    }

    /// Dispatches all pending keyboard events to `target_id` inside `ui` without changing `ui.focused()`.
    pub fn send_to_ui_target<W: Widget>(
        &mut self,
        ui: &mut Ui,
        target_id: WidgetId,
    ) -> Vec<Action> {
        let events = self.drain_events();
        dispatch_to_ui_target::<W>(ui, target_id, &events)
    }

    fn clamp_selection(&mut self) {
        if self.rows.is_empty() {
            self.selected_row = 0;
            self.selected_col = 0;
            return;
        }
        self.selected_row = self.selected_row.min(self.rows.len() - 1);
        let row_len = self.rows[self.selected_row].len();
        self.selected_col = if row_len == 0 {
            0
        } else {
            self.selected_col.min(row_len - 1)
        };
    }

    fn is_letter_layout(&self) -> bool {
        self.rows
            .iter()
            .flatten()
            .any(|k| k.types == KEY_SHIFT || k.types == KEY_CAPS)
    }

    fn key_display_label(&self, key: &KeyDefinition) -> String {
        if key.types.len() == 1 {
            let ch = key.types.chars().next().unwrap_or('\0');
            if self.modifiers.shift_active() {
                if let Some(shifted) = &key.shifted_types {
                    return shifted.clone();
                }
            }
            if ch.is_ascii_alphabetic() && self.is_letter_layout() {
                return if self.modifiers.capitals() {
                    ch.to_ascii_uppercase().to_string()
                } else {
                    ch.to_ascii_lowercase().to_string()
                };
            }
        }
        key.label.clone()
    }

    fn key_width(&self, font: &Font, key: &KeyDefinition) -> f32 {
        let display = self.key_display_label(key);
        let needed = font.measure(&display, 13.0).x + 16.0;
        (self.key_size.x * key.width).max(needed.ceil())
    }

    fn row_widths(&self, font: &Font) -> Vec<f32> {
        self.rows
            .iter()
            .map(|row| {
                let sum: f32 = row.iter().map(|k| self.key_width(font, k)).sum();
                let gaps = row.len().saturating_sub(1) as f32 * self.key_spacing;
                sum + gaps
            })
            .collect()
    }

    pub fn key_rects(&self, font: &Font, bounds: Rect) -> Vec<Vec<Rect>> {
        let header_h = self.header_height();
        let mut out = Vec::with_capacity(self.rows.len());
        let mut y = bounds.y + KEY_PADDING + header_h;
        let inner_w = (bounds.width - KEY_PADDING * 2.0).max(40.0);
        for row in &self.rows {
            let natural_w: f32 = row.iter().map(|k| self.key_width(font, k)).sum::<f32>()
                + row.len().saturating_sub(1) as f32 * self.key_spacing;
            let scale = if natural_w > 0.0 {
                (inner_w / natural_w).min(1.35)
            } else {
                1.0
            };
            let row_w = row
                .iter()
                .map(|k| self.key_width(font, k) * scale)
                .sum::<f32>()
                + row.len().saturating_sub(1) as f32 * self.key_spacing;
            let mut x = bounds.x + KEY_PADDING + (inner_w - row_w).max(0.0) * 0.5;
            let mut row_rects = Vec::with_capacity(row.len());
            for key in row {
                let w = self.key_width(font, key) * scale;
                row_rects.push(Rect::new(x, y, w, self.key_size.y));
                x += w + self.key_spacing;
            }
            out.push(row_rects);
            y += self.key_size.y + self.key_spacing;
        }
        out
    }

    fn header_height(&self) -> f32 {
        if self.composition.active
            || self.modifiers.ctrl_active()
            || self.modifiers.alt_active()
            || self.modifiers.super_active()
        {
            24.0
        } else {
            0.0
        }
    }

    fn hit_test_key(&self, font: &Font, bounds: Rect, pos: Vec2) -> Option<(usize, usize)> {
        let rects = self.key_rects(font, bounds);
        for (r, row) in rects.iter().enumerate() {
            for (c, rect) in row.iter().enumerate() {
                if rect.contains(pos) {
                    return Some((r, c));
                }
            }
        }
        None
    }

    fn variant_popup_rect(&self, font: &Font, bounds: Rect, viewport: Rect) -> Option<Rect> {
        let popup = self.variant_popup.as_ref()?;
        let rects = self.key_rects(font, bounds);
        let anchor = rects
            .get(popup.anchor_row)
            .and_then(|r| r.get(popup.anchor_col))?;
        let w = popup.variants.len() as f32 * VARIANT_CELL_W + 8.0;
        let h = VARIANT_CELL_H + 8.0;
        let limit = if viewport.is_empty() {
            bounds
        } else {
            viewport
        };
        let x = (anchor.center().x - w * 0.5)
            .clamp(limit.x + 4.0, (limit.right() - w - 4.0).max(limit.x + 4.0));
        let y = if anchor.y - h - 4.0 >= limit.y {
            anchor.y - h - 4.0
        } else {
            (anchor.bottom() + 4.0).min((limit.bottom() - h - 4.0).max(limit.y))
        };
        Some(Rect::new(x, y, w, h))
    }

    fn modifier_of(types: &str) -> Option<ModifierKey> {
        match types {
            KEY_SHIFT => Some(ModifierKey::Shift),
            KEY_CTRL => Some(ModifierKey::Ctrl),
            KEY_ALT => Some(ModifierKey::Alt),
            KEY_SUPER => Some(ModifierKey::Super),
            _ => None,
        }
    }

    fn is_repeatable_key(types: &str) -> bool {
        matches!(
            types,
            KEY_BACKSPACE | KEY_LEFT | KEY_RIGHT | KEY_UP | KEY_DOWN
        )
    }

    fn push_event(&mut self, input: InputEvent, modifiers: Modifiers) {
        if self.pending_events.len() >= MAX_PENDING_EVENTS {
            self.pending_events.pop_front();
        }
        self.pending_events.push_back(Event {
            time: self.last_event_time,
            event: input,
            modifiers,
            mouse: self.last_mouse_pos,
        });
    }

    fn push_command(&mut self, cmd: EditAction) {
        if self.pending_commands.len() >= MAX_PENDING_EVENTS {
            self.pending_commands.pop_front();
        }
        self.pending_commands.push_back(cmd);
    }

    fn emit_text_or_dead_key(&mut self, text: &str, emit: &mut dyn FnMut(Action)) {
        let mods = self.modifiers.to_input_modifiers();
        if mods.control || mods.alt || mods.super_key {
            if let Some(ch) = text.chars().next() {
                if let Some(key) = key_from_char(ch) {
                    let primary = if cfg!(target_os = "macos") {
                        mods.super_key
                    } else {
                        mods.control
                    };
                    if let Some((cmd, _)) = meaning_of(
                        key,
                        primary,
                        mods.shift,
                        mods.alt,
                        cfg!(target_os = "macos"),
                        self.visual_studio_keys,
                        mods.control,
                    ) {
                        self.push_command(cmd);
                        emit(Action::Command(cmd.command_id()));
                    }
                    self.push_event(
                        InputEvent::Key {
                            key,
                            down: true,
                            repeat: false,
                        },
                        mods,
                    );
                    self.push_event(
                        InputEvent::Key {
                            key,
                            down: false,
                            repeat: false,
                        },
                        mods,
                    );
                    self.modifiers.consume_oneshot();
                    return;
                }
            }
        }

        let mut produced = String::new();
        for ch in text.chars() {
            let events = self.dead_keys.feed(ch, &mut self.composition);
            for ev in events {
                if let InputEvent::Text(ref t) = ev {
                    produced.push_str(t);
                }
                self.push_event(ev, Modifiers::default());
            }
        }
        if !produced.is_empty() {
            emit(Action::Changed);
            emit(Action::Custom(format!("osk.text:{produced}")));
        }
        self.modifiers.consume_oneshot();
    }

    fn activate_cell(
        &mut self,
        row: usize,
        col: usize,
        repeat: bool,
        emit: &mut dyn FnMut(Action),
    ) {
        let Some(key) = self.rows.get(row).and_then(|r| r.get(col)).cloned() else {
            return;
        };
        let mods = self.modifiers.to_input_modifiers();
        match key.types.as_str() {
            KEY_BACKSPACE => {
                if let Some(cancel_ev) = self.dead_keys.clear(&mut self.composition) {
                    self.push_event(cancel_ev, mods);
                } else {
                    let cmd = if mods.control {
                        EditAction::WordBackspace
                    } else {
                        EditAction::Backspace
                    };
                    self.push_command(cmd);
                    self.push_event(
                        InputEvent::Key {
                            key: Key::Backspace,
                            down: true,
                            repeat,
                        },
                        mods,
                    );
                    if !repeat {
                        self.push_event(
                            InputEvent::Key {
                                key: Key::Backspace,
                                down: false,
                                repeat: false,
                            },
                            mods,
                        );
                    }
                    emit(Action::Changed);
                    emit(Action::Command(cmd.command_id()));
                }
            }
            KEY_SPACE => {
                self.emit_text_or_dead_key(" ", emit);
            }
            KEY_TAB => {
                self.push_command(if mods.shift {
                    EditAction::ShiftTab
                } else {
                    EditAction::Tab
                });
                self.push_event(
                    InputEvent::Key {
                        key: Key::Tab,
                        down: true,
                        repeat,
                    },
                    mods,
                );
                self.push_event(
                    InputEvent::Key {
                        key: Key::Tab,
                        down: false,
                        repeat: false,
                    },
                    mods,
                );
                self.modifiers.consume_oneshot();
            }
            KEY_ENTER => {
                if let Some(commit_ev) = self.composition.commit() {
                    self.push_event(commit_ev, mods);
                }
                self.push_command(EditAction::Enter);
                self.push_event(
                    InputEvent::Key {
                        key: Key::Enter,
                        down: true,
                        repeat: false,
                    },
                    mods,
                );
                self.push_event(
                    InputEvent::Key {
                        key: Key::Enter,
                        down: false,
                        repeat: false,
                    },
                    mods,
                );
                emit(Action::Submitted(String::new()));
                emit(Action::Command(EditAction::Enter.command_id()));
                self.modifiers.consume_oneshot();
            }
            KEY_SHIFT => {
                if !repeat {
                    self.modifiers.press_modifier(ModifierKey::Shift);
                }
            }
            KEY_CAPS => {
                if !repeat {
                    self.modifiers.caps_lock = !self.modifiers.caps_lock;
                }
            }
            KEY_CTRL => {
                if !repeat {
                    self.modifiers.press_modifier(ModifierKey::Ctrl);
                }
            }
            KEY_ALT => {
                if !repeat {
                    self.modifiers.press_modifier(ModifierKey::Alt);
                }
            }
            KEY_SUPER => {
                if !repeat {
                    self.modifiers.press_modifier(ModifierKey::Super);
                }
            }
            KEY_SYMBOLS => {
                self.set_layout(KeyboardLayout::Symbols);
            }
            KEY_SYMBOLS_ALT => {
                self.set_layout(KeyboardLayout::SymbolsExtended);
            }
            KEY_LETTERS => {
                let target = self.base_letter_layout;
                self.set_layout(target);
            }
            KEY_NEXT_FIELD => {
                self.push_command(EditAction::NextField);
                self.push_event(
                    InputEvent::Key {
                        key: Key::Tab,
                        down: true,
                        repeat: false,
                    },
                    Modifiers::default(),
                );
                emit(Action::Custom("osk.next_field".to_string()));
                emit(Action::Command(EditAction::NextField.command_id()));
                self.modifiers.consume_oneshot();
            }
            KEY_PREV_FIELD => {
                let shift_mod = Modifiers {
                    shift: true,
                    ..Default::default()
                };
                self.push_command(EditAction::PrevField);
                self.push_event(
                    InputEvent::Key {
                        key: Key::Tab,
                        down: true,
                        repeat: false,
                    },
                    shift_mod,
                );
                emit(Action::Custom("osk.prev_field".to_string()));
                emit(Action::Command(EditAction::PrevField.command_id()));
                self.modifiers.consume_oneshot();
            }
            KEY_LEFT | KEY_RIGHT | KEY_UP | KEY_DOWN => {
                let (hw_key, cmd) = match key.types.as_str() {
                    KEY_LEFT => (
                        Key::Left,
                        if mods.shift {
                            EditAction::SelectLeft
                        } else {
                            EditAction::Left
                        },
                    ),
                    KEY_RIGHT => (
                        Key::Right,
                        if mods.shift {
                            EditAction::SelectRight
                        } else {
                            EditAction::Right
                        },
                    ),
                    KEY_UP => (
                        Key::Up,
                        if mods.shift {
                            EditAction::SelectUp
                        } else {
                            EditAction::Up
                        },
                    ),
                    _ => (
                        Key::Down,
                        if mods.shift {
                            EditAction::SelectDown
                        } else {
                            EditAction::Down
                        },
                    ),
                };
                self.push_command(cmd);
                self.push_event(
                    InputEvent::Key {
                        key: hw_key,
                        down: true,
                        repeat,
                    },
                    mods,
                );
                if !repeat {
                    self.push_event(
                        InputEvent::Key {
                            key: hw_key,
                            down: false,
                            repeat: false,
                        },
                        mods,
                    );
                }
                emit(Action::Command(cmd.command_id()));
            }
            KEY_ESC => {
                if let Some(cancel_ev) = self.dead_keys.clear(&mut self.composition) {
                    self.push_event(cancel_ev, mods);
                }
                self.push_command(EditAction::Escape);
                self.push_event(
                    InputEvent::Key {
                        key: Key::Escape,
                        down: true,
                        repeat: false,
                    },
                    mods,
                );
                emit(Action::Command(EditAction::Escape.command_id()));
            }
            "" => {
                // Custom-only key reports via Action::Custom below.
            }
            raw => {
                let typed = if self.modifiers.shift_active() {
                    if let Some(shifted) = &key.shifted_types {
                        shifted.clone()
                    } else if raw.chars().count() == 1 {
                        let ch = raw.chars().next().unwrap_or('\0');
                        if ch.is_ascii_alphabetic() && self.is_letter_layout() {
                            if self.modifiers.capitals() {
                                ch.to_ascii_uppercase().to_string()
                            } else {
                                ch.to_ascii_lowercase().to_string()
                            }
                        } else {
                            raw.to_string()
                        }
                    } else {
                        raw.to_string()
                    }
                } else if raw.chars().count() == 1 {
                    let ch = raw.chars().next().unwrap_or('\0');
                    if ch.is_ascii_alphabetic() && self.is_letter_layout() {
                        if self.modifiers.capitals() {
                            ch.to_ascii_uppercase().to_string()
                        } else {
                            ch.to_ascii_lowercase().to_string()
                        }
                    } else {
                        raw.to_string()
                    }
                } else {
                    raw.to_string()
                };
                self.emit_text_or_dead_key(&typed, emit);
            }
        }
        emit(Action::Pressed);
        emit(Action::Custom(format!("osk.key:{}", key.label)));
    }

    /// Whether the key is one that is on: a modifier that is latched or held, the layout that is showing.
    fn is_latched(&self, key: &KeyDefinition) -> bool {
        match key.types.as_str() {
            KEY_SHIFT => self.modifiers.shift_active(),
            KEY_CAPS => self.modifiers.caps_lock,
            KEY_CTRL => self.modifiers.ctrl_active(),
            KEY_ALT => self.modifiers.alt_active(),
            KEY_SUPER => self.modifiers.super_active(),
            KEY_SYMBOLS => self.layout_kind == KeyboardLayout::Symbols,
            KEY_SYMBOLS_ALT => self.layout_kind == KeyboardLayout::SymbolsExtended,
            _ => false,
        }
    }

    fn key_fill_colors(
        &self,
        theme: &Theme,
        key: &KeyDefinition,
        pressed: bool,
        hovered: bool,
        selected: bool,
        enabled: bool,
    ) -> (Color, Color, Color) {
        let is_active_mod = self.is_latched(key);
        let is_primary = key.types == KEY_ENTER;
        let state = if !enabled {
            State::Off
        } else if pressed {
            State::Pressed
        } else {
            State::over(hovered)
        };
        let variant = if is_active_mod || is_primary {
            Variant::Primary
        } else {
            Variant::Secondary
        };
        let (fill, ink) = variant.colors(theme, state);
        let mut fill = fill.unwrap_or_else(|| theme.filled());
        // The keys that type nothing themselves lie a little deeper.
        if variant == Variant::Secondary && state == State::Rest && is_named_key(&key.types) {
            fill = theme.field();
        }
        let strength = if enabled { 1.0 } else { OFF };
        let border = if selected {
            theme.accent
        } else {
            theme.line()
        };
        let faded = |color: Color| color.with_alpha(color.a * strength);
        (faded(fill), border, faded(ink))
    }

    fn is_cell_pressed(&self, row: usize, col: usize) -> bool {
        self.pointers.values().any(|p| p.row == row && p.col == col)
    }
}

fn key_from_char(ch: char) -> Option<Key> {
    match ch.to_ascii_uppercase() {
        'A' => Some(Key::A),
        'B' => Some(Key::B),
        'C' => Some(Key::C),
        'D' => Some(Key::D),
        'E' => Some(Key::E),
        'F' => Some(Key::F),
        'G' => Some(Key::G),
        'H' => Some(Key::H),
        'I' => Some(Key::I),
        'J' => Some(Key::J),
        'K' => Some(Key::K),
        'L' => Some(Key::L),
        'M' => Some(Key::M),
        'N' => Some(Key::N),
        'O' => Some(Key::O),
        'P' => Some(Key::P),
        'Q' => Some(Key::Q),
        'R' => Some(Key::R),
        'S' => Some(Key::S),
        'T' => Some(Key::T),
        'U' => Some(Key::U),
        'V' => Some(Key::V),
        'W' => Some(Key::W),
        'X' => Some(Key::X),
        'Y' => Some(Key::Y),
        'Z' => Some(Key::Z),
        '/' => Some(Key::Slash),
        '[' => Some(Key::LeftBracket),
        ']' => Some(Key::RightBracket),
        ' ' => Some(Key::Space),
        _ => None,
    }
}

impl Widget for OnScreenKeyboard {
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let max_w = self.row_widths(font).into_iter().fold(0.0f32, f32::max);
        let rows_h = self.rows.len() as f32 * self.key_size.y
            + self.rows.len().saturating_sub(1) as f32 * self.key_spacing;
        Vec2::new(
            (max_w + KEY_PADDING * 2.0).max(160.0),
            (rows_h + KEY_PADDING * 2.0 + self.header_height()).max(64.0),
        )
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let t = ctx.theme;
        let active = self.enabled && ctx.enabled;
        if !ctx.skin("keyboard", SkinState::Normal, ctx.bounds, Color::WHITE) {
            ctx.canvas
                .rounded_rect(ctx.bounds, 10.0, glass_fill(self.glass.as_ref(), t.surface));
            ctx.canvas.stroke_rect(ctx.bounds, 10.0, 1.0, t.border);
        }

        let header_h = self.header_height();
        if header_h > 0.0 {
            let mut hx = ctx.bounds.x + KEY_PADDING;
            let hy = ctx.bounds.y + 4.0;
            for (flag, label) in [
                (self.modifiers.ctrl_active(), "CTRL"),
                (self.modifiers.alt_active(), "ALT"),
                (self.modifiers.super_active(), "CMD"),
            ] {
                if flag {
                    let pill = Rect::new(hx, hy, 42.0, 18.0);
                    ctx.canvas.rounded_rect(pill, 4.0, t.accent);
                    let size = ctx.font.measure(label, 10.0);
                    let _ = ctx.canvas.text(
                        ctx.font,
                        label,
                        Vec2::new(
                            pill.x + (pill.width - size.x) * 0.5,
                            pill.y + (pill.height - size.y) * 0.5,
                        ),
                        10.0,
                        t.on_accent_for(),
                    );
                    hx += 46.0;
                }
            }
            if self.composition.active {
                let comp_label = format!("Composing: {}", self.composition.text);
                let _ = ctx.canvas.text(
                    ctx.font,
                    &comp_label,
                    Vec2::new(hx + 4.0, hy + 2.0),
                    12.0,
                    t.accent,
                );
            }
        }

        let rects = self.key_rects(ctx.font, ctx.bounds);
        for (r, (row, row_rects)) in self.rows.iter().zip(rects.iter()).enumerate() {
            for (c, (key, rect)) in row.iter().zip(row_rects.iter()).enumerate() {
                let pressed = self.is_cell_pressed(r, c);
                let hovered = self.hovered == Some((r, c));
                let selected =
                    self.show_selection && self.selected_row == r && self.selected_col == c;
                let (fill, border, ink) =
                    self.key_fill_colors(t, key, pressed, hovered, selected, active);
                let state = if !active {
                    SkinState::Disabled
                } else if pressed {
                    SkinState::Pressed
                } else if self.is_latched(key) {
                    SkinState::Selected
                } else if hovered {
                    SkinState::Hover
                } else if selected {
                    SkinState::Focused
                } else {
                    SkinState::Normal
                };
                if ctx.skin("key", state, *rect, Color::WHITE) {
                    if selected {
                        ctx.canvas.stroke_rect(*rect, 6.0, 2.0, border);
                    }
                } else {
                    ctx.canvas.rounded_rect(*rect, 6.0, fill);
                    ctx.canvas
                        .stroke_rect(*rect, 6.0, if selected { 2.0 } else { 1.0 }, border);
                }

                // A named key shows its art when the skin has it (a letter's label follows the shift, so
                // a letter never does).
                let art = self.use_art && !key.sprite.is_empty() && is_named_key(&key.types) && {
                    let side = (rect.height * 0.55).min(rect.width);
                    let icon = Rect::new(
                        rect.center().x - side * 0.5,
                        rect.center().y - side * 0.5,
                        side,
                        side,
                    );
                    ctx.skin(&key.sprite, state, icon, ink)
                };

                if !art {
                    let display = self.key_display_label(key);
                    let px = if display.chars().count() > 2 {
                        11.0
                    } else {
                        14.0
                    };
                    let text_size = ctx.font.measure(&display, px);
                    let text_pos = Vec2::new(
                        rect.x + (rect.width - text_size.x).max(0.0) * 0.5,
                        rect.y + (rect.height - text_size.y).max(0.0) * 0.5,
                    );
                    ctx.canvas.clipped(*rect, |canvas| {
                        let _ = canvas.text(ctx.font, &display, text_pos, px, ink);
                    });
                }

                if !key.alt_variants.is_empty() && active {
                    ctx.canvas.circle(
                        Vec2::new(rect.right() - 6.0, rect.y + 6.0),
                        1.5,
                        t.quiet(),
                    );
                }
            }
        }
    }

    fn glass(&self) -> Option<GlassParams> {
        self.glass.map(|glass| glass.with_radius(10.0))
    }

    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        (self.enabled && (self.hovered.is_some() || !self.pointers.is_empty()))
            .then_some(Cursor::Pointer)
    }

    fn overlay_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        let font = Font::inter();
        self.variant_popup_rect(&font, bounds, viewport)
    }

    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        let Some(popup) = &self.variant_popup else {
            return;
        };
        let Some(rect) = self.variant_popup_rect(ctx.font, ctx.bounds, ctx.viewport) else {
            return;
        };
        let t = ctx.theme;
        ctx.canvas
            .shadow(rect, 8.0, 14.0, Color::rgba(0.0, 0.0, 0.0, 0.4));
        ctx.canvas.rounded_rect(rect, 8.0, t.elevated);
        ctx.canvas.stroke_rect(rect, 8.0, 1.0, t.border);

        for (i, ch) in popup.variants.iter().enumerate() {
            let cell = Rect::new(
                rect.x + 4.0 + i as f32 * VARIANT_CELL_W,
                rect.y + 4.0,
                VARIANT_CELL_W,
                VARIANT_CELL_H,
            );
            let is_hov = popup.hovered == Some(i);
            let fill = if is_hov { t.accent } else { t.control() };
            let ink = if is_hov { t.on_accent_for() } else { t.text };
            ctx.canvas.rounded_rect(cell, 5.0, fill);
            let size = ctx.font.measure(ch, 15.0);
            let _ = ctx.canvas.text(
                ctx.font,
                ch,
                Vec2::new(
                    cell.x + (cell.width - size.x) * 0.5,
                    cell.y + (cell.height - size.y) * 0.5,
                ),
                15.0,
                ink,
            );
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if !ctx.hovered && self.hovered.take().is_some() {
            ctx.redraw();
        }
        if !self.enabled || !ctx.enabled || self.pointers.is_empty() {
            return;
        }
        let dt = dt.clamp(0.0, 0.1);
        let mut actions = Vec::new();
        let mut repeat_cells: Vec<(usize, usize, bool)> = Vec::new();
        let mut open_popup: Option<(usize, usize)> = None;

        for press in self.pointers.values_mut() {
            press.held_secs += dt;
            let Some(key) = self.rows.get(press.row).and_then(|r| r.get(press.col)) else {
                continue;
            };
            if !key.alt_variants.is_empty()
                && !press.variant_popup_open
                && press.held_secs >= LONG_PRESS_SECS
            {
                press.variant_popup_open = true;
                open_popup = Some((press.row, press.col));
            }
            if Self::is_repeatable_key(&key.types) {
                let is_arrow =
                    matches!(key.types.as_str(), KEY_LEFT | KEY_RIGHT | KEY_UP | KEY_DOWN);
                let interval = if is_arrow && press.held_secs >= FAST_ARROW_AFTER {
                    FAST_ARROW_INTERVAL
                } else {
                    REPEAT_INTERVAL
                };
                let mut count = 0usize;
                while press.held_secs >= press.next_repeat_at && count < MAX_REPEATS_PER_TICK {
                    repeat_cells.push((press.row, press.col, true));
                    press.next_repeat_at += interval;
                    count += 1;
                }
            }
        }

        if let Some((r, c)) = open_popup {
            let variants = self.rows[r][c].alt_variants.clone();
            if !variants.is_empty() {
                self.variant_popup = Some(VariantPopup {
                    anchor_row: r,
                    anchor_col: c,
                    variants,
                    hovered: Some(0),
                });
                ctx.redraw();
            }
        }
        for (r, c, repeat) in repeat_cells {
            self.activate_cell(r, c, repeat, &mut |a| actions.push(a));
            ctx.redraw();
        }
        for a in actions {
            ctx.emit(a);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.enabled || !ctx.enabled {
            return;
        }
        self.last_event_time = event.time;
        self.last_mouse_pos = event.mouse;

        match &event.event {
            InputEvent::Pointer(p) => match p.phase {
                Phase::Down => {
                    // Check if clicking an open international variant popup first.
                    if let Some(popup_r) =
                        self.variant_popup_rect(&ctx.font, ctx.bounds, ctx.viewport)
                    {
                        if popup_r.contains(p.position) {
                            let idx = ((p.position.x - popup_r.x - 4.0) / VARIANT_CELL_W).floor()
                                as isize;
                            if let Some(popup) = self.variant_popup.take() {
                                if idx >= 0 && (idx as usize) < popup.variants.len() {
                                    let chosen = popup.variants[idx as usize].clone();
                                    let mut emitted = Vec::new();
                                    self.emit_text_or_dead_key(&chosen, &mut |a| emitted.push(a));
                                    for a in emitted {
                                        ctx.emit(a);
                                    }
                                    ctx.redraw();
                                    ctx.consume();
                                    return;
                                }
                            }
                        } else {
                            self.variant_popup = None;
                        }
                    }

                    let Some((r, c)) = self.hit_test_key(&ctx.font, ctx.bounds, p.position) else {
                        return;
                    };
                    if p.button == MouseButton::Right {
                        let variants = self.rows[r][c].alt_variants.clone();
                        if !variants.is_empty() {
                            self.variant_popup = Some(VariantPopup {
                                anchor_row: r,
                                anchor_col: c,
                                variants,
                                hovered: Some(0),
                            });
                            ctx.redraw();
                            ctx.consume();
                        }
                        return;
                    }
                    if p.button != MouseButton::Left && p.kind == PointerKind::Mouse {
                        return;
                    }

                    self.selected_row = r;
                    self.selected_col = c;
                    let held_mod = Self::modifier_of(&self.rows[r][c].types);
                    if let Some(m) = held_mod {
                        self.modifiers.set_held(m, true);
                    }
                    let pid = if p.kind == PointerKind::Mouse {
                        0
                    } else {
                        p.id
                    };
                    self.pointers.insert(
                        pid,
                        PointerPress {
                            row: r,
                            col: c,
                            held_secs: 0.0,
                            next_repeat_at: REPEAT_DELAY,
                            held_modifier: held_mod,
                            variant_popup_open: false,
                            selected_variant: None,
                        },
                    );
                    if self.steal_focus {
                        ctx.focus();
                    }
                    ctx.capture();
                    ctx.redraw();
                    ctx.consume();
                }
                Phase::Move => {
                    if let Some(popup_r) =
                        self.variant_popup_rect(&ctx.font, ctx.bounds, ctx.viewport)
                    {
                        if popup_r.contains(p.position) {
                            let idx = ((p.position.x - popup_r.x - 4.0) / VARIANT_CELL_W).floor()
                                as isize;
                            if let Some(popup) = &mut self.variant_popup {
                                let hovered = (idx >= 0 && (idx as usize) < popup.variants.len())
                                    .then_some(idx as usize);
                                if popup.hovered != hovered {
                                    popup.hovered = hovered;
                                    ctx.redraw();
                                }
                            }
                            if let Some(press) =
                                self.pointers.get_mut(&if p.kind == PointerKind::Mouse {
                                    0
                                } else {
                                    p.id
                                })
                            {
                                press.selected_variant =
                                    self.variant_popup.as_ref().and_then(|vp| vp.hovered);
                            }
                            ctx.consume();
                            return;
                        }
                    }
                    let hit = self.hit_test_key(&ctx.font, ctx.bounds, p.position);
                    if p.kind == PointerKind::Mouse && self.hovered != hit {
                        self.hovered = hit;
                        ctx.redraw();
                    }
                    let pid = if p.kind == PointerKind::Mouse {
                        0
                    } else {
                        p.id
                    };
                    if let Some(press) = self.pointers.get_mut(&pid) {
                        if let Some((nr, nc)) = hit {
                            if (press.row, press.col) != (nr, nc) {
                                if let Some(old_m) = press.held_modifier.take() {
                                    self.modifiers.set_held(old_m, false);
                                }
                                let new_m = Self::modifier_of(&self.rows[nr][nc].types);
                                if let Some(m) = new_m {
                                    self.modifiers.set_held(m, true);
                                }
                                press.row = nr;
                                press.col = nc;
                                press.held_secs = 0.0;
                                press.next_repeat_at = REPEAT_DELAY;
                                press.held_modifier = new_m;
                                ctx.redraw();
                            }
                        }
                    }
                }
                Phase::Up | Phase::Cancel => {
                    let pid = if p.kind == PointerKind::Mouse {
                        0
                    } else {
                        p.id
                    };
                    if let Some(press) = self.pointers.remove(&pid) {
                        if let Some(m) = press.held_modifier {
                            self.modifiers.set_held(m, false);
                        }
                        if self.pointers.is_empty() {
                            ctx.release();
                        }
                        if p.phase == Phase::Up {
                            if press.variant_popup_open {
                                if let Some(popup) = self.variant_popup.take() {
                                    let chosen = press
                                        .selected_variant
                                        .or(popup.hovered)
                                        .and_then(|i| popup.variants.get(i).cloned());
                                    if let Some(text) = chosen {
                                        let mut emitted = Vec::new();
                                        self.emit_text_or_dead_key(&text, &mut |a| emitted.push(a));
                                        for a in emitted {
                                            ctx.emit(a);
                                        }
                                    }
                                }
                            } else {
                                let (r, c) = self
                                    .hit_test_key(&ctx.font, ctx.bounds, p.position)
                                    .unwrap_or((press.row, press.col));
                                let mut emitted = Vec::new();
                                self.activate_cell(r, c, false, &mut |a| emitted.push(a));
                                for a in emitted {
                                    ctx.emit(a);
                                }
                            }
                        } else if press.variant_popup_open {
                            self.variant_popup = None;
                        }
                        ctx.redraw();
                        ctx.consume();
                    }
                }
            },
            InputEvent::Key {
                key,
                down: true,
                repeat: _,
            } => match key {
                Key::Left => {
                    self.navigate(-1, 0);
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Right => {
                    self.navigate(1, 0);
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Up => {
                    self.navigate(0, -1);
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Down => {
                    self.navigate(0, 1);
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Enter | Key::KeypadEnter | Key::Space => {
                    for a in self.press_selected() {
                        ctx.emit(a);
                    }
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Escape if self.variant_popup.is_some() => {
                    self.variant_popup = None;
                    ctx.redraw();
                    ctx.consume();
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        self.steal_focus && self.enabled
    }
}

/// Dispatches generated `horizon_input::Event`s directly to `target` without changing focus.
pub fn dispatch_events_no_focus<W: Widget + ?Sized>(
    target: &mut W,
    target_bounds: Rect,
    viewport: Rect,
    font: &Font,
    events: &[Event],
) -> Vec<Action> {
    let mut actions = Vec::new();
    for event in events {
        let mut ctx = EventCtx::new(
            target_bounds,
            viewport,
            true,
            false,
            false,
            true,
            font.clone(),
        );
        target.event(&mut ctx, event);
        actions.extend(ctx.take_actions());
    }
    actions
}

/// Dispatches generated `horizon_input::Event`s to `target_id` inside `ui` without stealing `ui.focused()`.
pub fn dispatch_to_ui_target<W: Widget>(
    ui: &mut Ui,
    target_id: WidgetId,
    events: &[Event],
) -> Vec<Action> {
    let Some(bounds) = ui.bounds(target_id) else {
        return Vec::new();
    };
    let font = ui.font.clone();
    let Some(target) = ui.get_mut::<W>(target_id) else {
        return Vec::new();
    };
    dispatch_events_no_focus(target, bounds, bounds, &font, events)
}
