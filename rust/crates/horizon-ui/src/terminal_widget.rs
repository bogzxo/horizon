//! A 2D terminal pane widget.
//!
//! This is the Rust counterpart of the C# `TerminalView`: a monospaced cell grid painted through the
//! canvas with foreground/background colours and text attributes, a mouse selection (click, word,
//! line, drag), scrollback with a scroll bar, a blinking and gliding cursor, keyboard/paste/mouse
//! byte encoding (the legacy xterm way and the kitty "disambiguate" level), resize to the pane,
//! copy through the context and an input callback that receives every byte typed for the program.
//!
//! The widget never talks to an emulator directly. It reads a [`TerminalSource`], a small trait that
//! exposes the visible grid, the scrollback, the cursor, the input modes the program asked for and,
//! when the shell says them, its prompt marks. [`EmulatorSource`] is the real one, over
//! `horizon_terminal::Terminal` (the VT parser), and what [`TerminalWidget::new`] makes.
//!
//! On top of the grid the pane has the overlays of the C# terminal (see the `overlays` module): find
//! with lit matches, command blocks with a gutter, ghost text and a completion list at the prompt,
//! the secret-prompt test, the bar of a program that ended, hyperlinks, copy on select, and the
//! caret and scroll state for assistive technology.
//!
//! The byte encoders live in [`keys`] and have no widget state, so they can be tested alone.

use std::any::Any;
use std::borrow::Cow;
use std::cell::{Cell as StdCell, RefCell};
use std::collections::HashMap;
#[cfg(test)]
use std::collections::VecDeque;

use std::ops::Range;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font, TextOptions};
use horizon_input::{Event, InputEvent, Key, Modifiers, MouseButton, Phase, Pointer, Scroll};

use crate::accessibility::{AccessNode, Role};
use crate::look::{Ink, State, parts};
use crate::theme::{READABLE_CONTRAST, Theme, ensure_contrast, towards};
use crate::{Action, Cursor, EventCtx, Paint, Widget};

mod blocks;
mod boxes;
mod completer;
mod emulator;
mod features;
#[cfg(test)]
mod features_tests;
mod graphics;
mod hosting;
mod ligatures;
mod line;
mod overlays;
#[cfg(test)]
mod program_tests;
mod results;
mod splits;
mod transport;

pub use blocks::{CommandState, duration_in_words, running_in_words};
pub use completer::ShellCompleter;
pub use emulator::EmulatorSource;
pub use features::{ACTION_BLOCK_PREFIX, FeatureSettings};
pub use ligatures::{LigatureRun, TerminalLigatures};
pub use line::{LineKind, ShellHelp, ShellLineColourer, TerminalLineColourer};
pub use overlays::{
    AccessibleState, FindMatch, SuggestionKind, TerminalCompleter, TerminalCompletion, clean_ghost,
    is_secret, is_secret_prompt, was_echoed,
};
pub use splits::{
    ACTION_PANES, ACTION_PANES_CLOSED, ACTION_PANES_SETTLED, Closed, DIVIDER, MIN_PANE,
    SLIDE_SECONDS, TerminalSplits,
};
pub use transport::{ACTION_EXIT, ACTION_TRANSPORT_ERROR};

/// Action emitted whenever bytes were typed or pasted for the program.
pub const ACTION_INPUT: &str = "terminal.input";
/// Action emitted after the pane resized the source to a new cell count.
pub const ACTION_RESIZE: &str = "terminal.resize";
/// Prefix of the action emitted when a hyperlink is clicked with the primary modifier held.
pub const ACTION_LINK_PREFIX: &str = "terminal.link:";
/// Action emitted when the program rings the bell, whatever the pane does about it.
pub const ACTION_BELL: &str = "terminal.bell";
/// Action emitted when the program names its window anew, [`TerminalWidget::title`] is the name.
pub const ACTION_TITLE: &str = "terminal.title";
/// Prefix of the action emitted when a shell asks the host for something (OSC 1717, the dawn
/// command says `dawn;inline;C:\path`), followed by what it said.
pub const ACTION_REQUEST_PREFIX: &str = "terminal.request:";

const BLINK: f32 = 0.53;
/// What words that a program wrote faint need against their ground.
const DIM_CONTRAST: f32 = 3.0;
/// How many inks are kept that were made readable.
const MOST_INKS: usize = 4096;
/// An ink, its ground and the contrast they need, as bits.
type InkKey = [u32; 8];
const CLICK_SECONDS: f64 = 0.35;
const SCROLL_BAR_WIDTH: f32 = 6.0;
const MIN_COLUMNS: usize = 2;
const MIN_ROWS: usize = 1;
/// How long the pane flashes when the program rings the bell.
const BELL_FLASH: f32 = 0.18;
/// A frame the program asked to have shown whole (mode 2026) is held for this long at the most.
pub(crate) const SYNC_MOST: f32 = 0.1;

/* ------------------------------------------------------------------------------------------------
 * Key, character, mouse and paste encoding
 * ---------------------------------------------------------------------------------------------- */

/// What a key is to the program in a terminal: the bytes a terminal sends for it.
///
/// The old way for the old keys (an arrow is `ESC [ A`, or `ESC O A` when the program asked for
/// application cursor keys, with modifiers the xterm way, `ESC [ 1 ; 5 A` for control), control and a
/// letter the C0 byte, alt an ESC in front, and the kitty keyboard protocol's disambiguate level when
/// the program pushed its flags.
pub mod keys {
    use super::{Key, Modifiers};

    /// The modifiers of a press, counted the way the protocol counts them.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct KeyMods {
        pub shift: bool,
        pub alt: bool,
        pub control: bool,
        pub super_key: bool,
    }

    impl KeyMods {
        pub const NONE: Self = Self {
            shift: false,
            alt: false,
            control: false,
            super_key: false,
        };

        /// shift 1, alt 2, control 4, super 8.
        #[must_use]
        pub const fn bits(self) -> u32 {
            (self.shift as u32)
                | ((self.alt as u32) << 1)
                | ((self.control as u32) << 2)
                | ((self.super_key as u32) << 3)
        }

        #[must_use]
        pub const fn is_none(self) -> bool {
            self.bits() == 0
        }
    }

    impl From<Modifiers> for KeyMods {
        fn from(m: Modifiers) -> Self {
            Self {
                shift: m.shift,
                alt: m.alt,
                control: m.control,
                super_key: m.super_key,
            }
        }
    }

    /// The bytes for a key that isn't a printable character, `None` for a key that sends nothing.
    /// Printable characters go through [`character`].
    #[must_use]
    pub fn key(
        key: Key,
        mods: KeyMods,
        application_cursor_keys: bool,
        keyboard_flags: i32,
    ) -> Option<String> {
        if keyboard_flags & 1 != 0 {
            let code = match key {
                Key::Escape => Some(27),
                Key::Enter | Key::KeypadEnter => Some(13),
                Key::Tab => Some(9),
                Key::Backspace => Some(127),
                _ => None,
            };
            if let Some(code) = code {
                return if mods.is_none() {
                    legacy(key, mods, application_cursor_keys)
                } else {
                    Some(format!("\u{1b}[{code};{}u", mods.bits() + 1))
                };
            }
        }
        legacy(key, mods, application_cursor_keys)
    }

    fn legacy(key: Key, mods: KeyMods, application_cursor_keys: bool) -> Option<String> {
        let m = mods.bits() + 1;
        let plain = mods.is_none();
        match key {
            Key::Enter | Key::KeypadEnter => {
                return Some(if mods.alt { "\u{1b}\r" } else { "\r" }.to_owned());
            }
            Key::Tab => {
                return Some(if mods.shift { "\u{1b}[Z" } else { "\t" }.to_owned());
            }
            Key::Backspace => {
                return Some(
                    if mods.control {
                        "\u{8}"
                    } else if mods.alt {
                        "\u{1b}\u{7f}"
                    } else {
                        "\u{7f}"
                    }
                    .to_owned(),
                );
            }
            Key::Escape => {
                return Some(if mods.alt { "\u{1b}\u{1b}" } else { "\u{1b}" }.to_owned());
            }
            Key::Space if mods.control => return Some("\0".to_owned()),
            _ => {}
        }

        let letter = match key {
            Key::Up => Some('A'),
            Key::Down => Some('B'),
            Key::Right => Some('C'),
            Key::Left => Some('D'),
            Key::Home => Some('H'),
            Key::End => Some('F'),
            _ => None,
        };
        if let Some(l) = letter {
            return Some(if plain {
                if application_cursor_keys {
                    format!("\u{1b}O{l}")
                } else {
                    format!("\u{1b}[{l}")
                }
            } else {
                format!("\u{1b}[1;{m}{l}")
            });
        }

        let ss3 = match key {
            Key::F1 => Some('P'),
            Key::F2 => Some('Q'),
            Key::F3 => Some('R'),
            Key::F4 => Some('S'),
            _ => None,
        };
        if let Some(s) = ss3 {
            return Some(if plain {
                format!("\u{1b}O{s}")
            } else {
                format!("\u{1b}[1;{m}{s}")
            });
        }

        let tilde = match key {
            Key::Insert => Some(2),
            Key::Delete => Some(3),
            Key::PageUp => Some(5),
            Key::PageDown => Some(6),
            Key::F5 => Some(15),
            Key::F6 => Some(17),
            Key::F7 => Some(18),
            Key::F8 => Some(19),
            Key::F9 => Some(20),
            Key::F10 => Some(21),
            Key::F11 => Some(23),
            Key::F12 => Some(24),
            _ => None,
        };
        if let Some(t) = tilde {
            return Some(if plain {
                format!("\u{1b}[{t}~")
            } else {
                format!("\u{1b}[{t};{m}~")
            });
        }

        if mods.control {
            let c0 = match key {
                k if (Key::A.value()..=Key::Z.value()).contains(&k.value()) => {
                    Some((k.value() - Key::A.value() + 1) as u8)
                }
                Key::LeftBracket => Some(27),
                Key::BackSlash => Some(28),
                Key::RightBracket => Some(29),
                Key::Number2 => Some(0),
                Key::Number6 => Some(30),
                Key::Minus | Key::Slash => Some(31),
                _ => None,
            };
            if let Some(code) = c0 {
                let ch = char::from(code);
                return Some(if mods.alt {
                    format!("\u{1b}{ch}")
                } else {
                    ch.to_string()
                });
            }
        }
        None
    }

    /// The bytes for text that was typed: the text itself, with an ESC in front when alt was held, or
    /// in the protocol's form when the program asked for it and a modifier other than shift is down.
    #[must_use]
    pub fn character(text: &str, mods: KeyMods, keyboard_flags: i32) -> String {
        if keyboard_flags & 1 != 0 && (mods.alt || mods.control || mods.super_key) {
            if let Some(first) = text.chars().next() {
                let lower = first.to_lowercase().next().unwrap_or(first);
                return format!("\u{1b}[{};{}u", u32::from(lower), mods.bits() + 1);
            }
        }
        if mods.alt {
            format!("\u{1b}{text}")
        } else {
            text.to_owned()
        }
    }

    /// A press, release or drag of a mouse button at a cell, the way the program asked, X10 or SGR.
    ///
    /// `button`: 0 left, 1 middle, 2 right, 3 release (X10 only), 64 wheel up, 65 wheel down.
    /// The X10 form is raw bytes (values past 127 are single bytes, not UTF-8).
    #[must_use]
    pub fn mouse(
        button: u32,
        column: usize,
        row: usize,
        mods: KeyMods,
        pressed: bool,
        motion: bool,
        sgr: bool,
    ) -> Vec<u8> {
        let mut code = button
            + if mods.shift { 4 } else { 0 }
            + if mods.alt { 8 } else { 0 }
            + if mods.control { 16 } else { 0 }
            + if motion { 32 } else { 0 };
        if sgr {
            return format!(
                "\u{1b}[<{code};{};{}{}",
                column + 1,
                row + 1,
                if pressed { 'M' } else { 'm' }
            )
            .into_bytes();
        }
        if !pressed {
            code = (code & !3) | 3;
        }
        vec![
            0x1b,
            b'[',
            b'M',
            (32 + code.min(223)) as u8,
            (33 + column.min(222)) as u8,
            (33 + row.min(222)) as u8,
        ]
    }

    /// What a paste looks like to the program: its text between the two marks when it asked for
    /// bracketed paste. Newlines are the shell's to take, so they go as carriage returns.
    #[must_use]
    pub fn paste(text: &str, bracketed: bool) -> String {
        horizon_terminal::TerminalInput::paste(text, bracketed)
    }
}

/* ------------------------------------------------------------------------------------------------
 * Cell grid model
 * ---------------------------------------------------------------------------------------------- */

/// A colour as the program set it: the default, one of the 256 palette entries, or truecolour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TermColor {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// Text attributes of a cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TermAttrs(pub u16);

impl TermAttrs {
    pub const NONE: Self = Self(0);
    pub const BOLD: Self = Self(1 << 0);
    pub const DIM: Self = Self(1 << 1);
    pub const ITALIC: Self = Self(1 << 2);
    pub const UNDERLINE: Self = Self(1 << 3);
    pub const BLINK: Self = Self(1 << 4);
    pub const INVERSE: Self = Self(1 << 5);
    pub const INVISIBLE: Self = Self(1 << 6);
    pub const STRIKETHROUGH: Self = Self(1 << 7);
    pub const OVERLINE: Self = Self(1 << 8);
    /// First cell of a double-width character.
    pub const WIDE: Self = Self(1 << 9);
    /// Second cell of a double-width character; it draws nothing.
    pub const CONTINUATION: Self = Self(1 << 10);

    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    #[must_use]
    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[must_use]
    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

/// How an underline is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnderlineKind {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

/// The look of one cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TermStyle {
    pub fg: TermColor,
    pub bg: TermColor,
    pub underline_color: TermColor,
    pub attrs: TermAttrs,
    pub underline: UnderlineKind,
    /// Hyperlink id, 0 for none; see [`TerminalSource::link_url`].
    pub link: u16,
}

impl TermStyle {
    #[must_use]
    pub fn has(&self, attr: TermAttrs) -> bool {
        self.attrs.contains(attr)
    }

    /// The underline the cell is drawn with, folding the plain UNDERLINE attribute into a single one.
    #[must_use]
    pub fn underline_kind(&self) -> UnderlineKind {
        match self.underline {
            UnderlineKind::None if self.has(TermAttrs::UNDERLINE) => UnderlineKind::Single,
            other => other,
        }
    }
}

/// One cell of the grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TermCell {
    pub ch: char,
    /// Combining marks that follow `ch`.
    pub combining: String,
    pub style: TermStyle,
}

impl Default for TermCell {
    fn default() -> Self {
        Self::blank(TermStyle::default())
    }
}

impl TermCell {
    /// A blank that carries only the background of `style`.
    #[must_use]
    pub fn blank(style: TermStyle) -> Self {
        Self {
            ch: ' ',
            combining: String::new(),
            style: TermStyle {
                bg: style.bg,
                ..TermStyle::default()
            },
        }
    }

    #[must_use]
    pub fn is_continuation(&self) -> bool {
        self.style.has(TermAttrs::CONTINUATION)
    }

    #[must_use]
    pub fn is_wide(&self) -> bool {
        self.style.has(TermAttrs::WIDE)
    }

    fn is_plain_narrow(&self) -> bool {
        self.combining.is_empty()
            && !self.style.has(TermAttrs::WIDE)
            && !self.style.has(TermAttrs::CONTINUATION)
            && u32::from(self.ch) < 0x1_0000
            && !is_symbol(self.ch)
    }
}

/// Private-use icon glyphs and box drawing sit outside the cell-by-cell text run and are drawn a
/// cell at a time so the grid holds whatever the font's advances are.
fn is_symbol(ch: char) -> bool {
    matches!(ch, '\u{e000}'..='\u{f8ff}') || boxes::is_drawn(ch)
}

/// One row of cells.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct TermRow {
    pub cells: Vec<TermCell>,
    /// The row continues on the next one (a soft wrap), so the two are one line when copied.
    pub wrapped: bool,
}

impl TermRow {
    #[must_use]
    pub fn new(columns: usize) -> Self {
        Self {
            cells: vec![TermCell::default(); columns],
            wrapped: false,
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// The cell at a column, a blank past the end of a compacted row.
    #[must_use]
    pub fn cell(&self, column: usize) -> Cow<'_, TermCell> {
        match self.cells.get(column) {
            Some(cell) => Cow::Borrowed(cell),
            None => Cow::Owned(TermCell::default()),
        }
    }

    /// The text of the columns `from..to`, continuation cells skipped. Trailing blanks are trimmed
    /// when `trim` is set.
    #[must_use]
    pub fn text(&self, from: usize, to: usize, trim: bool) -> String {
        let to = to.min(self.cells.len());
        let mut out = String::new();
        if from >= to {
            return out;
        }
        for cell in &self.cells[from..to] {
            if cell.is_continuation() {
                continue;
            }
            out.push(cell.ch);
            out.push_str(&cell.combining);
        }
        if trim {
            out.truncate(out.trim_end_matches(' ').len());
        }
        out
    }
}

/// The shape of the cursor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

/// Where the program's cursor is and how it looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TermCursor {
    pub x: usize,
    pub y: usize,
    pub visible: bool,
    pub shape: CursorShape,
    pub blinking: bool,
}

impl Default for TermCursor {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            visible: true,
            shape: CursorShape::Block,
            blinking: true,
        }
    }
}

impl TermCursor {
    /// The cursor for a DECSCUSR code: 0 and 1 a blinking block, 2 a steady block, 3 and 4 an
    /// underline, 5 and 6 a bar, the odd ones blinking.
    #[must_use]
    pub fn from_decscusr(code: u16, x: usize, y: usize, visible: bool) -> Self {
        let (shape, blinking) = match code {
            0 | 1 => (CursorShape::Block, true),
            2 => (CursorShape::Block, false),
            3 => (CursorShape::Underline, true),
            4 => (CursorShape::Underline, false),
            5 => (CursorShape::Bar, true),
            6 => (CursorShape::Bar, false),
            _ => (CursorShape::Block, true),
        };
        Self {
            x,
            y,
            visible,
            shape,
            blinking,
        }
    }
}

/// How much of the mouse the program wants.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum MouseMode {
    #[default]
    None,
    X10,
    Presses,
    Drags,
    Motion,
}

/// The input modes the program asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TermModes {
    pub application_cursor_keys: bool,
    pub bracketed_paste: bool,
    pub focus_events: bool,
    pub alternate_screen: bool,
    pub reverse_video: bool,
    pub mouse: MouseMode,
    pub mouse_sgr: bool,
    /// The kitty keyboard flags on top of the stack; bit 0 is "disambiguate".
    pub keyboard_flags: i32,
}

// A command with its output, one block of the scrollback between two prompts, by the rows of the
// whole (scrollback and grid). It is `horizon_terminal::smart_blocks::CommandBlock`, which the folding, the
// durations and the header of a block are written over.
pub use horizon_terminal::smart_blocks::{
    BlockAction, BlockActionKind, CommandBlock, StickyHeader,
};

/// What a source says besides its grid, taken by the pane and answered with an action or a flash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceEvent {
    /// The program rang the bell.
    Bell,
    /// The program set the clipboard (OSC 52). The pane copies it only when it is allowed to,
    /// see [`TerminalWidget::set_allow_clipboard`].
    Clipboard(String),
    /// A shell asked the host for something (OSC 1717).
    Request(String),
}

/// What the widget reads from (and writes to) an emulator.
///
/// Rows are numbered over the whole of the scrollback and the visible grid: `0..scrollback_len()`
/// is the scrollback, oldest first, and the visible rows follow. A source returns `None` past the
/// end. All columns are cells; double-width characters are a [`TermAttrs::WIDE`] cell followed by a
/// [`TermAttrs::CONTINUATION`] one.
/// The pictures of a source.
#[derive(Clone, Copy)]
pub struct SourceGraphics<'a> {
    pub store: &'a horizon_terminal::graphics::InlineGraphics,
    /// What a placement's row has added to it to be a row of [`TerminalSource::row`].
    pub row_offset: i64,
}

pub trait TerminalSource: Any {
    fn columns(&self) -> usize;
    fn rows(&self) -> usize;
    fn scrollback_len(&self) -> usize;
    fn row(&self, index: usize) -> Option<Cow<'_, TermRow>>;
    /// [`TerminalSource::row`] for reading one row after another: a source whose rows are not kept as
    /// [`TermRow`]s writes the row over `scratch` instead of making a new one.
    fn view_row<'a>(&'a self, index: usize, scratch: &'a mut TermRow) -> Option<&'a TermRow> {
        match self.row(index)? {
            Cow::Borrowed(row) => Some(row),
            Cow::Owned(row) => {
                *scratch = row;
                Some(scratch)
            }
        }
    }
    fn cursor(&self) -> TermCursor;
    fn modes(&self) -> TermModes;
    /// Resize the visible grid; the source keeps the scrollback and the cursor consistent.
    fn resize(&mut self, columns: usize, rows: usize);
    /// Output from the program, bytes to parse.
    fn feed(&mut self, bytes: &[u8]);
    /// The answers the screen owes the program (cursor reports, device attributes). Taken once.
    fn take_responses(&mut self) -> Vec<u8> {
        Vec::new()
    }
    fn title(&self) -> &str {
        ""
    }
    /// The target of a hyperlink id found in [`TermStyle::link`].
    fn link_url(&self, _id: u16) -> Option<String> {
        None
    }
    /// The commands of the scrollback as blocks, the oldest first. Empty for a source that has no
    /// shell integration marks.
    fn blocks(&self) -> Vec<CommandBlock> {
        Vec::new()
    }
    /// Whether the shell has said any of its marks, which is when the blocks are the shell's.
    fn marks_seen(&self) -> bool {
        false
    }
    /// The last row of the whole that something is written on, at least that of the cursor. What a command that runs has written
    /// goes down to there.
    fn last_used_row(&self) -> usize {
        self.scrollback_len() + self.cursor().y
    }
    /// Whether the shell is at its prompt waiting for a line, as its marks have it.
    fn at_prompt(&self) -> bool {
        false
    }
    /// The row of the whole and the column what is typed at the prompt starts at, `None` when the
    /// shell isn't at one or never said.
    fn input_start(&self) -> Option<(usize, usize)> {
        None
    }
    /// The shell's working directory, when it said one.
    fn working_directory(&self) -> Option<String> {
        None
    }
    /// What the program said that is not on the grid, oldest first, taken once.
    fn take_events(&mut self) -> Vec<SourceEvent> {
        Vec::new()
    }
    /// Whether the program wants the frame it is writing shown whole (mode 2026), so the pane holds
    /// what it reads until the frame ends.
    fn synchronized_output(&self) -> bool {
        false
    }
    /// The colours the pane is drawn in, for a program that asks what they are.
    fn set_colors(&mut self, _palette: &TerminalPalette) {}
    /// The pictures (Kitty graphics and Sixel) the program put on the screen, and where their rows
    /// are among the rows of [`TerminalSource::row`]. `None` for a source that has none.
    fn graphics(&self) -> Option<SourceGraphics<'_>> {
        None
    }
    /// How big a cell is in pixels, for how many rows a picture takes and so where the cursor goes
    /// after it.
    fn set_cell_pixels(&mut self, _width: f32, _height: f32) {}
    /// How many marks the shell has said in all, which changes whenever a block might have. A source that has none
    /// says 0.
    fn marks_serial(&self) -> u64 {
        0
    }
    /// The marks that came ahead of their text settled where the text has put the cursor: a shell at its prompt has
    /// drawn all of it and parked the cursor where the typing goes, which is what typing a key says. A source whose marks
    /// do not wait has nothing to do.
    fn settle_marks(&mut self) {}
    /// The row the cursor is on taken for a prompt, by somebody who saw Return go to a shell that never says its marks,
    /// so the blocks are there anyway, guessed. Nothing when the shell does say them.
    fn guess_prompt(&mut self) {}
    /// How many rows have been dropped off the oldest end of the scrollback by its limit, so a row can be known by a
    /// number that doesn't move when they are. A source that never drops any says 0.
    fn rows_trimmed(&self) -> u64 {
        0
    }
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

/* ------------------------------------------------------------------------------------------------
 * A self-contained source: TerminalGrid
 * ---------------------------------------------------------------------------------------------- */

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Parse {
    Ground,
    Escape,
    Csi,
    Osc,
    OscEscape,
}

/// A small standalone screen for the tests: it prints text with a style, wraps, scrolls into a scrollback and
/// resizes. `feed` understands UTF-8, the C0 controls (BS, HT, LF, CR), SGR colours and attributes
/// and OSC titles; cursor addressing and the rest of VT belong to the real emulator.
#[cfg(test)]
pub struct TerminalGrid {
    columns: usize,
    rows: usize,
    grid: Vec<TermRow>,
    scrollback: VecDeque<TermRow>,
    max_scrollback: usize,
    x: usize,
    y: usize,
    pending_wrap: bool,
    style: TermStyle,
    cursor: TermCursor,
    modes: TermModes,
    title: String,
    parse: Parse,
    csi: String,
    osc: String,
    utf8: Vec<u8>,
    utf8_need: usize,
}

#[cfg(test)]
impl TerminalGrid {
    #[must_use]
    pub fn new(columns: usize, rows: usize) -> Self {
        let columns = columns.max(MIN_COLUMNS);
        let rows = rows.max(MIN_ROWS);
        Self {
            columns,
            rows,
            grid: (0..rows).map(|_| TermRow::new(columns)).collect(),
            scrollback: VecDeque::new(),
            max_scrollback: 10_000,
            x: 0,
            y: 0,
            pending_wrap: false,
            style: TermStyle::default(),
            cursor: TermCursor::default(),
            modes: TermModes::default(),
            title: String::new(),
            parse: Parse::Ground,
            csi: String::new(),
            osc: String::new(),
            utf8: Vec::new(),
            utf8_need: 0,
        }
    }

    pub fn set_max_scrollback(&mut self, max: usize) {
        self.max_scrollback = max;
        while self.scrollback.len() > max {
            self.scrollback.pop_front();
        }
    }

    pub fn set_style(&mut self, style: TermStyle) {
        self.style = style;
    }

    #[must_use]
    pub fn style(&self) -> TermStyle {
        self.style
    }

    pub fn modes_mut(&mut self) -> &mut TermModes {
        &mut self.modes
    }

    pub fn cursor_mut(&mut self) -> &mut TermCursor {
        &mut self.cursor
    }

    pub fn set_title(&mut self, title: impl Into<String>) {
        self.title = title.into();
    }

    /// Move the cursor to a cell of the visible grid.
    pub fn move_to(&mut self, x: usize, y: usize) {
        self.x = x.min(self.columns - 1);
        self.y = y.min(self.rows - 1);
        self.pending_wrap = false;
    }

    #[must_use]
    pub fn position(&self) -> (usize, usize) {
        (self.x, self.y)
    }

    /// The visible rows.
    #[must_use]
    pub fn grid(&self) -> &[TermRow] {
        &self.grid
    }

    /// Blank the visible grid and put the cursor home. The scrollback stays.
    pub fn clear(&mut self) {
        for row in &mut self.grid {
            *row = TermRow::new(self.columns);
        }
        self.move_to(0, 0);
    }

    /// Print text with the current style; `\n` is a line feed, `\r` a carriage return.
    pub fn print(&mut self, text: &str) {
        for ch in text.chars() {
            self.put(ch);
        }
    }

    /// Print one character or control.
    pub fn put(&mut self, ch: char) {
        match ch {
            '\n' => self.line_feed(),
            '\r' => {
                self.x = 0;
                self.pending_wrap = false;
            }
            '\u{8}' => {
                self.x = self.x.saturating_sub(1);
                self.pending_wrap = false;
            }
            '\t' => {
                let next = (self.x / 8 + 1) * 8;
                self.x = next.min(self.columns - 1);
                self.pending_wrap = false;
            }
            c if c < ' ' || c == '\u{7f}' => {}
            c => self.print_char(c),
        }
    }

    fn print_char(&mut self, ch: char) {
        let code = u32::from(ch);
        // Combining marks and zero-width characters join the previous cell
        if (0x0300..=0x036F).contains(&code)
            || (0x200B..=0x200F).contains(&code)
            || (0xFE00..=0xFE0F).contains(&code)
        {
            let at = if self.pending_wrap {
                Some(self.x)
            } else {
                self.x.checked_sub(1)
            };
            if let Some(at) = at {
                self.grid[self.y].cells[at].combining.push(ch);
            }
            return;
        }
        let width = if is_wide(ch) { 2 } else { 1 };
        if self.pending_wrap {
            self.wrap();
        }
        if width == 2 && self.x + 1 >= self.columns {
            self.wrap();
        }
        let style = self.style;
        let row = &mut self.grid[self.y];
        row.cells[self.x] = TermCell {
            ch,
            combining: String::new(),
            style: if width == 2 {
                TermStyle {
                    attrs: style.attrs.with(TermAttrs::WIDE),
                    ..style
                }
            } else {
                style
            },
        };
        if width == 2 {
            row.cells[self.x + 1] = TermCell {
                ch: ' ',
                combining: String::new(),
                style: TermStyle {
                    attrs: TermAttrs::CONTINUATION,
                    bg: style.bg,
                    ..TermStyle::default()
                },
            };
        }
        self.x += width;
        if self.x >= self.columns {
            self.x = self.columns - 1;
            self.pending_wrap = true;
        }
    }

    fn wrap(&mut self) {
        self.grid[self.y].wrapped = true;
        self.x = 0;
        self.pending_wrap = false;
        self.line_feed();
    }

    /// Move down a row, scrolling when at the bottom.
    pub fn line_feed(&mut self) {
        self.pending_wrap = false;
        if self.y + 1 >= self.rows {
            self.scroll_up();
        } else {
            self.y += 1;
        }
    }

    fn scroll_up(&mut self) {
        let top = self.grid.remove(0);
        self.grid.push(TermRow::new(self.columns));
        if !self.modes.alternate_screen {
            self.scrollback.push_back(top);
            while self.scrollback.len() > self.max_scrollback {
                self.scrollback.pop_front();
            }
        }
    }

    fn sgr(&mut self) {
        let params: Vec<Option<u32>> = if self.csi.is_empty() {
            vec![Some(0)]
        } else {
            self.csi
                .split([';', ':'])
                .map(|p| {
                    if p.is_empty() {
                        Some(0)
                    } else {
                        p.parse().ok()
                    }
                })
                .collect()
        };
        let mut i = 0;
        while i < params.len() {
            let p = params[i].unwrap_or(0);
            match p {
                0 => self.style = TermStyle::default(),
                1 => self.style.attrs = self.style.attrs.with(TermAttrs::BOLD),
                2 => self.style.attrs = self.style.attrs.with(TermAttrs::DIM),
                3 => self.style.attrs = self.style.attrs.with(TermAttrs::ITALIC),
                4 => {
                    self.style.attrs = self.style.attrs.with(TermAttrs::UNDERLINE);
                    self.style.underline = UnderlineKind::Single;
                }
                5 | 6 => self.style.attrs = self.style.attrs.with(TermAttrs::BLINK),
                7 => self.style.attrs = self.style.attrs.with(TermAttrs::INVERSE),
                8 => self.style.attrs = self.style.attrs.with(TermAttrs::INVISIBLE),
                9 => self.style.attrs = self.style.attrs.with(TermAttrs::STRIKETHROUGH),
                21 => {
                    self.style.attrs = self.style.attrs.with(TermAttrs::UNDERLINE);
                    self.style.underline = UnderlineKind::Double;
                }
                22 => {
                    self.style.attrs = self
                        .style
                        .attrs
                        .without(TermAttrs::BOLD)
                        .without(TermAttrs::DIM)
                }
                23 => self.style.attrs = self.style.attrs.without(TermAttrs::ITALIC),
                24 => {
                    self.style.attrs = self.style.attrs.without(TermAttrs::UNDERLINE);
                    self.style.underline = UnderlineKind::None;
                }
                25 => self.style.attrs = self.style.attrs.without(TermAttrs::BLINK),
                27 => self.style.attrs = self.style.attrs.without(TermAttrs::INVERSE),
                28 => self.style.attrs = self.style.attrs.without(TermAttrs::INVISIBLE),
                29 => self.style.attrs = self.style.attrs.without(TermAttrs::STRIKETHROUGH),
                30..=37 => self.style.fg = TermColor::Indexed((p - 30) as u8),
                38 | 48 | 58 => {
                    let color = match params.get(i + 1).copied().flatten() {
                        Some(5) => {
                            let c = params
                                .get(i + 2)
                                .copied()
                                .flatten()
                                .map(|v| v.min(255) as u8);
                            i += 2;
                            c.map(TermColor::Indexed)
                        }
                        Some(2) => {
                            let rgb: Vec<u8> = (2..=4)
                                .map(|k| {
                                    params.get(i + k).copied().flatten().unwrap_or(0).min(255) as u8
                                })
                                .collect();
                            i += 4;
                            Some(TermColor::Rgb(rgb[0], rgb[1], rgb[2]))
                        }
                        _ => None,
                    };
                    if let Some(color) = color {
                        match p {
                            38 => self.style.fg = color,
                            48 => self.style.bg = color,
                            _ => self.style.underline_color = color,
                        }
                    }
                }
                39 => self.style.fg = TermColor::Default,
                40..=47 => self.style.bg = TermColor::Indexed((p - 40) as u8),
                49 => self.style.bg = TermColor::Default,
                59 => self.style.underline_color = TermColor::Default,
                90..=97 => self.style.fg = TermColor::Indexed((p - 90 + 8) as u8),
                100..=107 => self.style.bg = TermColor::Indexed((p - 100 + 8) as u8),
                _ => {}
            }
            i += 1;
        }
    }

    fn feed_byte(&mut self, b: u8) {
        match self.parse {
            Parse::Ground => {
                if self.utf8_need > 0 {
                    if b & 0xC0 == 0x80 {
                        self.utf8.push(b);
                        self.utf8_need -= 1;
                        if self.utf8_need == 0 {
                            let ch = std::str::from_utf8(&self.utf8)
                                .ok()
                                .and_then(|s| s.chars().next())
                                .unwrap_or('\u{FFFD}');
                            self.utf8.clear();
                            self.put(ch);
                        }
                        return;
                    }
                    self.utf8.clear();
                    self.utf8_need = 0;
                    self.put('\u{FFFD}');
                }
                match b {
                    0x1b => self.parse = Parse::Escape,
                    0x00..=0x7F => self.put(char::from(b)),
                    0xC0..=0xDF => self.begin_utf8(b, 1),
                    0xE0..=0xEF => self.begin_utf8(b, 2),
                    0xF0..=0xF7 => self.begin_utf8(b, 3),
                    _ => self.put('\u{FFFD}'),
                }
            }
            Parse::Escape => match b {
                b'[' => {
                    self.csi.clear();
                    self.parse = Parse::Csi;
                }
                b']' => {
                    self.osc.clear();
                    self.parse = Parse::Osc;
                }
                0x20..=0x2F => {}
                _ => self.parse = Parse::Ground,
            },
            Parse::Csi => match b {
                0x30..=0x3F => self.csi.push(char::from(b)),
                0x20..=0x2F => {}
                0x40..=0x7E => {
                    if b == b'm'
                        && self
                            .csi
                            .bytes()
                            .all(|c| c.is_ascii_digit() || c == b';' || c == b':')
                    {
                        self.sgr();
                    }
                    self.parse = Parse::Ground;
                }
                _ => self.parse = Parse::Ground,
            },
            Parse::Osc => match b {
                0x07 => self.finish_osc(),
                0x1b => self.parse = Parse::OscEscape,
                _ => self.osc.push(char::from(b)),
            },
            Parse::OscEscape => {
                self.finish_osc();
            }
        }
    }

    fn begin_utf8(&mut self, first: u8, more: usize) {
        self.utf8.clear();
        self.utf8.push(first);
        self.utf8_need = more;
    }

    fn finish_osc(&mut self) {
        if let Some(title) = self
            .osc
            .strip_prefix("0;")
            .or_else(|| self.osc.strip_prefix("2;"))
        {
            self.title = title.to_owned();
        }
        self.osc.clear();
        self.parse = Parse::Ground;
    }
}

#[cfg(test)]
fn is_wide(ch: char) -> bool {
    let c = u32::from(ch);
    matches!(c,
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD)
}

#[cfg(test)]
impl TerminalSource for TerminalGrid {
    fn columns(&self) -> usize {
        self.columns
    }

    fn rows(&self) -> usize {
        self.rows
    }

    fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }

    fn row(&self, index: usize) -> Option<Cow<'_, TermRow>> {
        let history = self.scrollback.len();
        if index < history {
            self.scrollback.get(index).map(Cow::Borrowed)
        } else {
            self.grid.get(index - history).map(Cow::Borrowed)
        }
    }

    fn cursor(&self) -> TermCursor {
        TermCursor {
            x: self.x,
            y: self.y,
            ..self.cursor
        }
    }

    fn modes(&self) -> TermModes {
        self.modes
    }

    fn resize(&mut self, columns: usize, rows: usize) {
        let columns = columns.max(MIN_COLUMNS);
        let rows = rows.max(MIN_ROWS);
        for row in self.grid.iter_mut().chain(self.scrollback.iter_mut()) {
            row.cells.resize(columns, TermCell::default());
        }
        // Shrinking pushes the top rows into the scrollback while the cursor is below them
        while self.grid.len() > rows {
            if self.y > 0 {
                let top = self.grid.remove(0);
                if !self.modes.alternate_screen {
                    self.scrollback.push_back(top);
                }
                self.y -= 1;
            } else {
                self.grid.pop();
            }
        }
        // Growing takes rows back out of the scrollback before it adds blanks
        while self.grid.len() < rows {
            match self.scrollback.pop_back() {
                Some(row) if !self.modes.alternate_screen => {
                    self.grid.insert(0, row);
                    self.y += 1;
                }
                _ => self.grid.push(TermRow::new(columns)),
            }
        }
        self.columns = columns;
        self.rows = rows;
        self.x = self.x.min(columns - 1);
        self.y = self.y.min(rows - 1);
        self.pending_wrap = false;
    }

    fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.feed_byte(b);
        }
    }

    fn title(&self) -> &str {
        &self.title
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/* ------------------------------------------------------------------------------------------------
 * Colours
 * ---------------------------------------------------------------------------------------------- */

/// The colours a terminal is drawn in: the default ink and ground, the cursor, the selection and
/// the sixteen ANSI colours. The rest of the 256 is the xterm cube and grey ramp.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerminalPalette {
    pub foreground: Color,
    pub background: Color,
    pub cursor: Color,
    pub selection: Color,
    pub ansi: [Color; 16],
}

impl Default for TerminalPalette {
    /// xterm's sixteen on the C# terminal's default ground.
    fn default() -> Self {
        let c = |r: f32, g: f32, b: f32| Color::rgba(r, g, b, 1.0);
        Self {
            foreground: c(0.84, 0.87, 0.93),
            background: c(0.055, 0.06, 0.08),
            cursor: c(0.84, 0.87, 0.93),
            selection: Color::rgba(0.38, 0.62, 1.0, 0.35),
            ansi: [
                c(0.0, 0.0, 0.0),
                c(0.8, 0.0, 0.0),
                c(0.0, 0.8, 0.0),
                c(0.8, 0.8, 0.0),
                c(0.0, 0.0, 0.93),
                c(0.8, 0.0, 0.8),
                c(0.0, 0.8, 0.8),
                c(0.9, 0.9, 0.9),
                c(0.5, 0.5, 0.5),
                c(1.0, 0.0, 0.0),
                c(0.0, 1.0, 0.0),
                c(1.0, 1.0, 0.0),
                c(0.36, 0.36, 1.0),
                c(1.0, 0.0, 1.0),
                c(0.0, 1.0, 1.0),
                c(1.0, 1.0, 1.0),
            ],
        }
    }
}

impl TerminalPalette {
    /// The colors a theme gives a terminal. It has the ground and the ink of the window, the accent for the cursor and the selection
    /// of the theme. Red, green and yellow are those that the rest of the window says the same with, for what is wrong, what passed
    /// and what waits, and their bright ones are a step closer to the ink. Blue, magenta and cyan belong to the terminal, because
    /// a program names them by their hue and a theme can have links and code in any color.
    #[must_use]
    pub fn from_theme(theme: &Theme) -> Self {
        let ground = theme.window().with_alpha(1.0);
        let ink = theme.ink().with_alpha(1.0);
        let dark = theme.is_dark();
        let own = |r, g, b| ensure_contrast(Color::rgba(r, g, b, 1.0), ground, READABLE_CONTRAST);
        let [blue, magenta, cyan, bright_blue, bright_magenta, bright_cyan] = if dark {
            [own(0.42, 0.66, 0.96), own(0.76, 0.54, 0.92), own(0.40, 0.80, 0.84), own(0.54, 0.76, 1.0), own(0.86, 0.66, 1.0), own(0.52, 0.90, 0.94)]
        } else {
            [own(0.08, 0.35, 0.64), own(0.48, 0.22, 0.56), own(0.06, 0.42, 0.48), own(0.14, 0.42, 0.72), own(0.56, 0.28, 0.64), own(0.10, 0.50, 0.56)]
        };
        let black = if dark {
            towards(ground, ink, 0.1)
        } else {
            towards(ink, ground, 0.1)
        };
        let white = if dark {
            towards(ink, ground, 0.18)
        } else {
            towards(ink, ground, 0.25)
        };
        let base = [
            black,
            theme.wrong().with_alpha(1.0),
            theme.go().with_alpha(1.0),
            theme.held().with_alpha(1.0),
            blue,
            magenta,
            cyan,
            white,
        ];
        let mut ansi = [Color::BLACK; 16];
        for (i, color) in base.iter().enumerate() {
            ansi[i] = *color;
            ansi[i + 8] = match i {
                0 => ensure_contrast(towards(ground, ink, 0.45), ground, READABLE_CONTRAST),
                4 => bright_blue,
                5 => bright_magenta,
                6 => bright_cyan,
                7 => ink,
                _ => towards(*color, ink, 0.3),
            };
        }
        Self {
            foreground: ink,
            background: ground,
            cursor: theme.accent.with_alpha(1.0),
            selection: theme.selection,
            ansi,
        }
    }

    /// One of the 256 indexed colours.
    #[must_use]
    pub fn indexed(&self, index: u8) -> Color {
        match index {
            0..=15 => self.ansi[usize::from(index)],
            16..=231 => {
                let i = index - 16;
                let level = |step: u8| {
                    if step == 0 {
                        0.0
                    } else {
                        (55.0 + f32::from(step) * 40.0) / 255.0
                    }
                };
                Color::rgba(level(i / 36), level(i / 6 % 6), level(i % 6), 1.0)
            }
            232..=255 => {
                let grey = (8.0 + f32::from(index - 232) * 10.0) / 255.0;
                Color::rgba(grey, grey, grey, 1.0)
            }
        }
    }

    /// A cell colour as drawn; the default is the ink for a foreground and the ground otherwise.
    #[must_use]
    pub fn resolve(&self, color: TermColor, foreground: bool) -> Color {
        match color {
            TermColor::Default => {
                if foreground {
                    self.foreground
                } else {
                    self.background
                }
            }
            TermColor::Indexed(i) => self.indexed(i),
            TermColor::Rgb(r, g, b) => Color::rgb8(r, g, b),
        }
    }
}

/* ------------------------------------------------------------------------------------------------
 * The widget
 * ---------------------------------------------------------------------------------------------- */

#[derive(Clone, Copy, Debug, Default)]
struct Selection {
    anchor: (usize, usize),
    end: (usize, usize),
    has: bool,
    dragging: bool,
    clicks: u8,
    last_click: f64,
    /// The cell the last press was on: a word selected moves the anchor off it, and the next click is still on it.
    last_cell: (usize, usize),
}

#[derive(Clone, Copy, Debug)]
struct LinkSpan {
    row: usize,
    from: usize,
    to: usize,
}

/// A terminal pane: see the module documentation.
pub struct TerminalWidget {
    source: Box<dyn TerminalSource>,
    font: Font,
    font_size: f32,
    padding: f32,
    /// See [`readable`](Self::readable): what was worked out for an ink on a ground, and the last of them.
    inks: RefCell<HashMap<InkKey, Color>>,
    last_ink: StdCell<Option<(InkKey, Color)>>,
    /// How high a row is, in lines of the font.
    line_spacing: f32,
    palette: Option<TerminalPalette>,
    preferred: (usize, usize),
    metrics: StdCell<Option<Vec2>>,
    scrolled: usize,
    wheel_rows: f32,
    wheel_turns: f32,
    last_scrollback: usize,
    /// The rows dropped off the oldest end of the history as of the last time the view was held.
    last_trimmed: u64,
    selection: Selection,
    reporting: bool,
    dragging_bar: bool,
    edge_scroll: f32,
    blink: f32,
    last_lit: bool,
    cursor_blink: bool,
    cursor_glide: f32,
    cursor_at: Option<Vec2>,
    /// The row and the run of text that were painted last, written over by the next ones.
    row_scratch: StdCell<TermRow>,
    run_text: StdCell<String>,
    composition: Option<(String, Option<Range<usize>>)>,
    last_pointer: Vec2,
    hover_link: Option<LinkSpan>,
    on_input: Option<Box<dyn FnMut(&[u8])>>,
    on_resize: Option<Box<dyn FnMut(usize, usize)>>,
    outbox: Vec<u8>,
    overlays: overlays::Overlays,
    link: transport::Link,
    said: Vec<SourceEvent>,
    graphics: graphics::GraphicsView,
    bells: usize,
    bell_flash: f32,
    allow_clipboard: bool,
    title_said: String,
    features: features::Features,
    hosting: hosting::Hosting,
}

impl Default for TerminalWidget {
    fn default() -> Self {
        Self::new(80, 24)
    }
}

impl TerminalWidget {
    /// A pane over a fresh VT emulator ([`EmulatorSource`]) of the given size, which is also its
    /// preferred size.
    #[must_use]
    pub fn new(columns: usize, rows: usize) -> Self {
        Self::with_source(Box::new(EmulatorSource::new(columns, rows)))
    }

    /// A pane over the test grid, whose modes a test sets directly.
    #[cfg(test)]
    fn test_grid(columns: usize, rows: usize) -> Self {
        Self::with_source(Box::new(TerminalGrid::new(columns, rows)))
    }

    /// The emulator, when the pane is over one.
    #[must_use]
    pub fn emulator(&self) -> Option<&EmulatorSource> {
        self.source_as::<EmulatorSource>()
    }

    pub fn emulator_mut(&mut self) -> Option<&mut EmulatorSource> {
        self.source_as_mut::<EmulatorSource>()
    }

    /// A pane over any source; its current size is the preferred size.
    #[must_use]
    pub fn with_source(source: Box<dyn TerminalSource>) -> Self {
        let preferred = (source.columns(), source.rows());
        let last_scrollback = source.scrollback_len();
        let last_trimmed = source.rows_trimmed();
        Self {
            source,
            font: Font::mono(),
            font_size: 14.0,
            padding: 4.0,
            inks: RefCell::default(),
            last_ink: StdCell::new(None),
            line_spacing: 1.0,
            palette: None,
            preferred,
            metrics: StdCell::new(None),
            scrolled: 0,
            wheel_rows: 0.0,
            wheel_turns: 0.0,
            last_scrollback,
            last_trimmed,
            selection: Selection::default(),
            reporting: false,
            dragging_bar: false,
            edge_scroll: 0.0,
            blink: 0.0,
            last_lit: true,
            cursor_blink: true,
            cursor_glide: 0.06,
            cursor_at: None,
            row_scratch: StdCell::default(),
            run_text: StdCell::default(),
            composition: None,
            last_pointer: Vec2::ZERO,
            hover_link: None,
            on_input: None,
            on_resize: None,
            outbox: Vec::new(),
            overlays: overlays::Overlays::default(),
            link: transport::Link::default(),
            said: Vec::new(),
            graphics: graphics::GraphicsView::default(),
            bells: 0,
            bell_flash: 0.0,
            allow_clipboard: false,
            title_said: String::new(),
            features: features::Features::default(),
            hosting: Default::default(),
        }
    }

    /* The source */

    #[must_use]
    pub fn source(&self) -> &dyn TerminalSource {
        &*self.source
    }

    pub fn source_mut(&mut self) -> &mut dyn TerminalSource {
        &mut *self.source
    }

    /// The source as its concrete type, `None` when it is another one.
    #[must_use]
    pub fn source_as<T: TerminalSource>(&self) -> Option<&T> {
        self.source.as_any().downcast_ref()
    }

    pub fn source_as_mut<T: TerminalSource>(&mut self) -> Option<&mut T> {
        self.source.as_any_mut().downcast_mut()
    }

    pub fn set_source(&mut self, source: Box<dyn TerminalSource>) {
        self.source = source;
        // Each store assigns its own serials. A new store can reuse every old image ID.
        self.graphics = Default::default();
        self.refresh_graphics();
        self.clear_find();
        self.clear_ghost();
        self.hide_completion();
        self.said.clear();
        self.link.discard_frame();
        self.scrolled = 0;
        self.selection = Selection::default();
        self.last_scrollback = self.source.scrollback_len();
        self.last_trimmed = self.source.rows_trimmed();
        self.cursor_at = None;
        self.features.reset_for_source();
        self.refresh_blocks(true);
    }

    /// Output from the program. What the screen owes in answer goes out through the input sink.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.notify_output(bytes);
        self.read_problems(bytes);
        self.source.feed(bytes);
        // The view holds as the rows go under it, now and not at the next tick, or what was written before the
        // wheel was turned would be counted as written after
        self.hold_view();
        self.said.extend(self.source.take_events());
        self.flush_responses();
        self.refresh_graphics();
    }

    /// Holds the view still while output scrolls the rows under it, as the C# does with the rows that went off the top
    /// (`RowsScrolledOff`), the ones the history's limit dropped counted too. What was kept by the number of a row
    /// (the selection, the matches of a find, the jump marker) moves up with the rows the limit dropped, and one that was
    /// in them is let go of. A history that got shorter by itself was cleared, and the selection with it.
    fn hold_view(&mut self) {
        let history = self.source.scrollback_len();
        let trimmed = self.source.rows_trimmed();
        let cut = usize::try_from(trimmed.saturating_sub(self.last_trimmed)).unwrap_or(usize::MAX);
        if cut > 0 {
            self.drop_rows(cut);
        }
        let reached = history.saturating_add(cut);
        if reached > self.last_scrollback {
            if self.scrolled > 0 {
                self.scrolled += reached - self.last_scrollback;
            }
        } else if reached < self.last_scrollback {
            self.selection.has = false;
        }
        self.last_scrollback = history;
        self.last_trimmed = trimmed;
        self.scrolled = self.scrolled.min(history);
    }

    /// The rows kept by number, after the history's limit dropped `cut` of the oldest.
    fn drop_rows(&mut self, cut: usize) {
        // A selection that began in the rows dropped begins at the start of what is left
        let shift = |(column, row): (usize, usize)| {
            if row < cut {
                (0, 0)
            } else {
                (column, row - cut)
            }
        };
        let selection = &mut self.selection;
        if selection.anchor.1 < cut && selection.end.1 < cut {
            selection.has = false;
            selection.dragging = false;
        }
        selection.anchor = shift(selection.anchor);
        selection.end = shift(selection.end);
        selection.last_cell = shift(selection.last_cell);
        self.hover_link = self.hover_link.and_then(|link| {
            link.row
                .checked_sub(cut)
                .map(|row| LinkSpan { row, ..link })
        });
        self.drop_overlay_rows(cut);
    }

    /// How many times the program has rung the bell, for a tab strip to mark a pane that rang while
    /// it wasn't shown.
    #[must_use]
    pub fn bells(&self) -> usize {
        self.bells
    }

    /// Whether a program may set the clipboard (OSC 52), off by default: a program that can is a
    /// program that can replace what the user copied.
    pub fn set_allow_clipboard(&mut self, allow: bool) {
        self.allow_clipboard = allow;
    }

    /// Answers what the source said: the bell flashes and is told, the clipboard is set when allowed,
    /// a shell's request goes out as an action, and a new title is told once.
    fn answer_events(&mut self, ctx: &mut EventCtx) {
        self.said.extend(self.source.take_events());
        for event in std::mem::take(&mut self.said) {
            match event {
                SourceEvent::Bell => {
                    self.bells += 1;
                    self.bell_flash = BELL_FLASH;
                    ctx.emit(Action::Custom(ACTION_BELL.to_owned()));
                    ctx.redraw();
                }
                SourceEvent::Clipboard(text) => {
                    if self.allow_clipboard {
                        ctx.copy_text(text);
                    }
                }
                SourceEvent::Request(text) => {
                    ctx.emit(Action::Custom(format!("{ACTION_REQUEST_PREFIX}{text}")));
                }
            }
        }
        if self.source.title() != self.title_said {
            self.title_said = self.source.title().to_owned();
            if !self.title_said.is_empty() {
                ctx.emit(Action::Custom(ACTION_TITLE.to_owned()));
            }
        }
    }

    pub fn feed_str(&mut self, text: &str) {
        self.feed(text.as_bytes());
    }

    #[must_use]
    pub fn title(&self) -> &str {
        self.source.title()
    }

    /// The folder the shell said it is in, when it said one.
    #[must_use]
    pub fn working_directory(&self) -> Option<String> {
        self.source.working_directory()
    }

    /* Look */

    pub fn set_font(&mut self, font: Font) {
        self.font = font;
        self.metrics.set(None);
    }

    pub fn set_font_size(&mut self, px: f32) {
        if px.is_finite() && px > 0.0 {
            self.font_size = px.clamp(6.0, 96.0);
            self.metrics.set(None);
        }
    }

    #[must_use]
    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    /// How far the rows are apart: 1 for as close as the font has them, 1.2 for a fifth more. The text is in the middle of its
    /// row. Between 1 and 3.
    pub fn set_line_spacing(&mut self, spacing: f32) {
        let spacing = if spacing.is_finite() { spacing.clamp(1.0, 3.0) } else { 1.0 };
        if self.line_spacing != spacing {
            self.line_spacing = spacing;
            self.metrics.set(None);
        }
    }

    #[must_use]
    pub fn line_spacing(&self) -> f32 {
        self.line_spacing
    }

    pub fn set_padding(&mut self, padding: f32) {
        self.padding = padding.clamp(0.0, 64.0);
    }

    /// Colours of this pane; `None` follows the theme it is painted with.
    pub fn set_palette(&mut self, palette: Option<TerminalPalette>) {
        if let Some(palette) = &palette {
            self.source.set_colors(palette);
        }
        self.palette = palette;
    }

    /// The size the pane asks to be in cells before layout gives it its own.
    pub fn set_preferred_size(&mut self, columns: usize, rows: usize) {
        self.preferred = (columns.max(MIN_COLUMNS), rows.max(MIN_ROWS));
    }

    /// Whether the cursor blinks when its program asked for a blinking one (default true).
    pub fn set_cursor_blink(&mut self, blink: bool) {
        self.cursor_blink = blink;
    }

    /// Seconds the cursor takes to glide most of the way to its next cell, 0 to jump.
    pub fn set_cursor_glide(&mut self, seconds: f32) {
        self.cursor_glide = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
        self.cursor_at = None;
    }

    /// The size of a cell in logical pixels.
    #[must_use]
    pub fn cell_size(&self) -> Vec2 {
        if let Some(size) = self.metrics.get() {
            return size;
        }
        // The advance of a long run of M so that rounding in the layout doesn't skew a single one
        const PROBE: usize = 16;
        let width = self.font.measure(&"M".repeat(PROBE), self.font_size).x / PROBE as f32;
        let height = (self.font.line_height(self.font_size) * self.line_spacing).round();
        let size = Vec2::new(
            if width.is_finite() && width > 0.0 {
                width
            } else {
                self.font_size * 0.6
            },
            if height.is_finite() && height > 0.0 {
                height
            } else {
                self.font_size * 1.2 * self.line_spacing
            },
        );
        self.metrics.set(Some(size));
        size
    }

    /// How far below the top of its row a line of text begins, so that it is in the middle of it.
    fn text_top(&self) -> f32 {
        let line = self.font.line_height(self.font_size).round();
        if self.line_spacing > 1.0 && line.is_finite() { ((self.cell_size().y - line) * 0.5).floor().max(0.0) } else { 0.0 }
    }

    /// Distance from the top of a cell to the baseline of the text in it, from the font.
    fn baseline(&self) -> f32 {
        let ascent = self.font.ascent(self.font_size);
        if ascent.is_finite() && ascent > 0.0 {
            (self.text_top() + ascent).min(self.cell_size().y)
        } else {
            self.cell_size().y * 0.8
        }
    }

    /// How far the font's glyphs reach below the baseline, always positive.
    fn descent(&self) -> f32 {
        let descent = self.font.descent(self.font_size).abs();
        if descent.is_finite() && descent > 0.0 {
            descent
        } else {
            self.cell_size().y * 0.2
        }
    }

    /// The top of the underline of a cell whose top is `top`: just under the baseline, a
    /// little way into the descent, and never out of the cell.
    fn underline_at(&self, top: f32, thickness: f32) -> f32 {
        let cell = self.cell_size().y;
        (top + self.baseline() + self.descent() * 0.4).min(top + cell - thickness * 2.0)
    }

    /// How many columns and rows fit a pane of these bounds.
    #[must_use]
    pub fn grid_size(&self, bounds: Rect) -> (usize, usize) {
        let cell = self.cell_size();
        let usable = Vec2::new(
            (bounds.width - self.left_inset() - self.padding - self.minimap_width(bounds.width))
                .max(0.0),
            (bounds.height - self.above() - self.padding - self.ended_height()).max(0.0),
        );
        (
            ((usable.x / cell.x).floor() as usize).max(MIN_COLUMNS),
            ((usable.y / cell.y).floor() as usize).max(MIN_ROWS),
        )
    }

    /* Input sink */

    /// Called with every byte string typed, pasted or answered for the program.
    pub fn set_on_input(&mut self, callback: impl FnMut(&[u8]) + 'static) {
        self.on_input = Some(Box::new(callback));
    }

    pub fn clear_on_input(&mut self) {
        self.on_input = None;
    }

    /// Called with the new columns and rows after the pane resized its source.
    pub fn set_on_resize(&mut self, callback: impl FnMut(usize, usize) + 'static) {
        self.on_resize = Some(Box::new(callback));
    }

    /// Bytes for the program that no callback took, drained.
    pub fn take_input(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.outbox)
    }

    fn send(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let transported = self.send_to_transport(bytes);
        match &mut self.on_input {
            Some(callback) => callback(bytes),
            None if !transported => self.outbox.extend_from_slice(bytes),
            None => {}
        }
    }

    fn flush_responses(&mut self) {
        let responses = self.source.take_responses();
        self.send(&responses);
    }

    /// Typed bytes: back to the bottom, the selection gone, the cursor lit.
    fn typed(&mut self, bytes: &[u8]) {
        self.scrolled = 0;
        self.selection.has = false;
        self.blink = 0.0;
        self.send(bytes);
        self.overlay_typed(bytes);
    }

    /// Text sent as if it had been typed.
    pub fn type_text(&mut self, text: &str) {
        self.typed(text.as_bytes());
    }

    /// Text pasted as a paste is, between the marks of a bracketed paste when the program asked.
    pub fn paste(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let bytes = keys::paste(text, self.source.modes().bracketed_paste);
        self.typed(bytes.as_bytes());
    }

    /* Scrollback */

    /// Rows scrolled up from the bottom; always 0 on the alternate screen.
    #[must_use]
    pub fn scrolled(&self) -> usize {
        if self.source.modes().alternate_screen {
            0
        } else {
            self.scrolled.min(self.source.scrollback_len())
        }
    }

    pub fn scroll_by(&mut self, rows: isize) {
        let history = self.source.scrollback_len();
        if self.source.modes().alternate_screen || self.features.hidden.is_empty() {
            let max = history as isize;
            self.scrolled = (self.scrolled as isize + rows).clamp(0, max) as usize;
            return;
        }
        let (_, display_scrollback, display_top) = self.display_metrics();
        let target = (display_top as isize - rows).clamp(0, display_scrollback as isize) as usize;
        self.scroll_to_display_row(target);
    }

    pub fn scroll_to_bottom(&mut self) {
        self.scrolled = 0;
    }

    pub fn scroll_to_top(&mut self) {
        self.scrolled = self.source.scrollback_len();
    }

    /// The first row of the whole (scrollback and grid) at the top of the view.
    fn offset(&self) -> usize {
        self.source.scrollback_len() - self.scrolled()
    }

    /* Selection */

    #[must_use]
    pub fn has_selection(&self) -> bool {
        self.selection.has
    }

    pub fn clear_selection(&mut self) {
        self.selection.has = false;
        self.selection.dragging = false;
    }

    /// Select a span of the whole (scrollback and grid), columns and rows inclusive.
    pub fn select(&mut self, from: (usize, usize), to: (usize, usize)) {
        self.selection.anchor = from;
        self.selection.end = to;
        self.selection.has = true;
    }

    pub fn select_all(&mut self) {
        let total = self.source.scrollback_len() + self.source.rows();
        self.select(
            (0, 0),
            (
                self.source.columns().saturating_sub(1),
                total.saturating_sub(1),
            ),
        );
    }

    /// The selection as (x1, y1, x2, y2) with the start first.
    fn selection_bounds(&self) -> Option<(usize, usize, usize, usize)> {
        if !self.selection.has {
            return None;
        }
        let (ax, ay) = self.selection.anchor;
        let (ex, ey) = self.selection.end;
        Some(if (ey, ex) < (ay, ax) {
            (ex, ey, ax, ay)
        } else {
            (ax, ay, ex, ey)
        })
    }

    /// The selected text; rows joined by a newline unless the program wrapped them.
    #[must_use]
    pub fn selected_text(&self) -> String {
        let Some((x1, y1, x2, y2)) = self.selection_bounds() else {
            return String::new();
        };
        // The text of the whole, the rows a folded block hides included: a fold is how the rows are shown, as the folds
        // of an editor are, and a copy that left out what it covers would lose it without being asked to
        let total = self.source.scrollback_len() + self.source.rows();
        let mut out = String::new();
        for y in y1..=y2.min(total.saturating_sub(1)) {
            let Some(row) = self.source.row(y) else { break };
            let mut from = if y == y1 { x1 } else { 0 };
            if from > 0 && from < row.len() && row.cell(from).is_continuation() {
                from -= 1;
            }
            let mut to = if y == y2 { x2 + 1 } else { usize::MAX };
            // As the C# `TerminalRow.Text`: the blanks that end what is taken are dropped, but not off a row that
            // goes on, which keeps its spaces so the lines it joins are as they were typed. The one cell left blank
            // where a wide character did not fit and went on to the next row is not text
            let mut trim = !row.wrapped;
            if row.wrapped
                && to >= row.len()
                && row.len() > 0
                && row.cell(row.len() - 1).ch == ' '
                && self
                    .source
                    .row(y + 1)
                    .is_some_and(|next| next.cell(0).is_wide())
            {
                to = row.len() - 1;
                trim = false;
            }
            out.push_str(&row.text(from, to, trim));
            if y < y2 && !row.wrapped {
                out.push('\n');
            }
        }
        out
    }

    fn is_word(cell: &TermCell) -> bool {
        cell.ch > ' ' && !"()[]{}\"',;|<>".contains(cell.ch) && !cell.is_continuation()
    }

    fn select_word(&mut self) {
        let (ax, ay) = self.selection.anchor;
        let (ex, ey) = self.selection.end;
        let ((mut ax, ay), (mut ex, ey)) = if (ey, ex) < (ay, ax) {
            ((ex, ey), (ax, ay))
        } else {
            ((ax, ay), (ex, ey))
        };
        if let Some(start) = self.source.row(ay) {
            while ax > 0 && Self::is_word(&start.cell(ax - 1)) {
                ax -= 1;
            }
        }
        if let Some(end) = self.source.row(ey) {
            while ex + 1 < end.len() && Self::is_word(&end.cell(ex + 1)) {
                ex += 1;
            }
            if ex + 1 < end.len() && end.cell(ex).is_wide() && end.cell(ex + 1).is_continuation() {
                ex += 1;
            }
        }
        self.selection.anchor = (ax, ay);
        self.selection.end = (ex, ey);
        self.selection.has = true;
    }

    fn select_line(&mut self) {
        let last = self.source.columns().saturating_sub(1);
        self.selection.anchor = (0, self.selection.anchor.1);
        self.selection.end = (last, self.selection.end.1);
        self.selection.has = true;
    }

    /* Geometry */

    /// The space left of the cells: the padding, and room for the lines of the blocks. A pane that has a shell keeps it
    /// from the start, since the cells would get another size when the first prompt comes.
    fn left_inset(&self) -> f32 {
        let has_lines = self.features.smart_blocks && (self.has_shell() || self.source.marks_seen());
        self.padding + if has_lines { blocks::GUTTER } else { 0.0 }
    }

    fn origin(&self, bounds: Rect) -> Vec2 {
        bounds.min() + Vec2::new(self.left_inset(), self.above())
    }

    /// The room above the first row. It is larger than that at the sides, since there is often a line or a row of tabs right above.
    fn above(&self) -> f32 {
        2.0 * self.padding
    }

    /// The cell under a point, clamped to the grid, as (column, row in the view).
    fn cell_at(&self, bounds: Rect, point: Vec2) -> (usize, usize) {
        let cell = self.cell_size();
        let local = point - self.origin(bounds);
        let column = (local.x / cell.x).floor().max(0.0) as usize;
        let row = (local.y / cell.y).floor().max(0.0) as usize;
        (
            column.min(self.source.columns().saturating_sub(1)),
            row.min(self.source.rows().saturating_sub(1)),
        )
    }

    fn scroll_bar(&self, bounds: Rect) -> Option<(Rect, Rect)> {
        let history = self.source.scrollback_len();
        if history == 0 || self.source.modes().alternate_screen {
            return None;
        }
        let (display_total, max_display_scroll, display_top) = self.display_metrics();
        if max_display_scroll == 0 {
            return None;
        }
        let track = Rect::new(
            bounds.right() - SCROLL_BAR_WIDTH - 1.0,
            bounds.y + 1.0,
            SCROLL_BAR_WIDTH,
            (bounds.height - 2.0).max(0.0),
        );
        let rows = self.source.rows() as f32;
        let thumb_h = (track.height * rows / display_total as f32)
            .clamp(16.0_f32.min(track.height), track.height);
        let travel = (track.height - thumb_h).max(0.0);
        let top = display_top as f32 / max_display_scroll as f32;
        Some((
            track,
            Rect::new(track.x, track.y + travel * top, track.width, thumb_h),
        ))
    }

    fn scroll_from_bar(&mut self, bounds: Rect, y: f32) {
        let (_, max_display_scroll, _) = self.display_metrics();
        if max_display_scroll == 0 || self.source.modes().alternate_screen {
            return;
        }
        let track_h = (bounds.height - 2.0).max(1.0);
        let fraction = ((y - bounds.y - 1.0) / track_h).clamp(0.0, 1.0);
        let display_top = (fraction * max_display_scroll as f32).round() as usize;
        self.scroll_to_display_row(display_top);
    }

    /* Resize */

    /// Fit the source to the bounds; returns whether it changed size.
    pub fn fit(&mut self, bounds: Rect) -> bool {
        if bounds.width <= 0.0
            || bounds.height <= 0.0
            || !bounds.width.is_finite()
            || !bounds.height.is_finite()
        {
            return false;
        }
        let (columns, rows) = self.grid_size(bounds);
        if columns == self.source.columns() && rows == self.source.rows() {
            return false;
        }
        self.source.resize(columns, rows);
        self.refresh_blocks(false);
        self.scrolled = self.scrolled.min(self.source.scrollback_len());
        self.last_scrollback = self.source.scrollback_len();
        self.last_trimmed = self.source.rows_trimmed();
        self.cursor_at = None;
        if let Some(callback) = &mut self.on_resize {
            callback(columns, rows);
        }
        self.resize_transport(columns, rows);
        true
    }

    /* Cursor */

    fn cursor_lit(&self) -> bool {
        let cursor = self.source.cursor();
        !(self.cursor_blink && cursor.blinking) || self.blink < BLINK
    }

    /* Mouse reporting */

    fn mouse_mods(mods: Modifiers) -> keys::KeyMods {
        keys::KeyMods::from(mods)
    }

    fn report(
        &mut self,
        button: u32,
        cell: (usize, usize),
        mods: Modifiers,
        pressed: bool,
        motion: bool,
    ) {
        let sgr = self.source.modes().mouse_sgr;
        let bytes = keys::mouse(
            button,
            cell.0,
            cell.1,
            Self::mouse_mods(mods),
            pressed,
            motion,
            sgr,
        );
        self.send(&bytes);
    }

    /// The hyperlink at a cell of the view, as its span on the row.
    fn link_span(&self, column: usize, row_abs: usize) -> Option<(LinkSpan, u16)> {
        let row = self.source.row(row_abs)?;
        let id = row.cells.get(column)?.style.link;
        if id == 0 {
            return None;
        }
        let mut from = column;
        while from > 0 && row.cells[from - 1].style.link == id {
            from -= 1;
        }
        let mut to = column + 1;
        while to < row.len() && row.cells[to].style.link == id {
            to += 1;
        }
        Some((
            LinkSpan {
                row: row_abs,
                from,
                to,
            },
            id,
        ))
    }

    /* Events */

    fn on_key(&mut self, ctx: &mut EventCtx, key: Key, mods: Modifiers) {
        self.blink = 0.0;
        let mode = self.source.modes();
        let km = keys::KeyMods::from(mods);

        // Copy: control with shift and C always, the primary modifier with C while something is selected
        let copy = key == Key::C
            && ((mods.control && mods.shift)
                || (mods.primary() && (mods.shift || self.selection.has)));
        if copy || (key == Key::Insert && mods.control && !mods.shift) {
            if self.selection.has {
                ctx.copy_text(self.selected_text());
                ctx.consume();
                ctx.redraw();
            } else if copy && mods.shift {
                ctx.consume();
            }
            if ctx.consumed() {
                return;
            }
        }
        // Paste arrives as its own event from the platform
        if (key == Key::V && mods.control && mods.shift)
            || (key == Key::Insert && mods.shift && !mods.control)
        {
            ctx.consume();
            return;
        }
        // Shift with page up and down reads the scrollback
        if mods.shift
            && !mods.control
            && !mods.alt
            && matches!(key, Key::PageUp | Key::PageDown)
            && !mode.alternate_screen
        {
            let page = self.source.rows().saturating_sub(1).max(1) as isize;
            self.scroll_by(if key == Key::PageUp { page } else { -page });
            ctx.consume();
            ctx.redraw();
            return;
        }
        if let Some(bytes) = keys::key(key, km, mode.application_cursor_keys, mode.keyboard_flags) {
            self.typed(bytes.as_bytes());
            ctx.emit(Action::Custom(ACTION_INPUT.to_owned()));
            ctx.consume();
            ctx.redraw();
        }
    }

    fn on_text(&mut self, ctx: &mut EventCtx, text: &str, mods: Modifiers) {
        // Control codes come through key events, and a control chord is the key's, not text
        if (mods.control && !mods.alt) || mods.super_key {
            return;
        }
        let text: String = text
            .chars()
            .filter(|c| *c >= ' ' && *c != '\u{7f}')
            .collect();
        if text.is_empty() {
            return;
        }
        let bytes = keys::character(
            &text,
            keys::KeyMods::from(mods),
            self.source.modes().keyboard_flags,
        );
        self.typed(bytes.as_bytes());
        ctx.emit(Action::Custom(ACTION_INPUT.to_owned()));
        ctx.consume();
        ctx.redraw();
    }

    fn on_pointer(&mut self, ctx: &mut EventCtx, p: &Pointer, mods: Modifiers, time: f64) {
        let bounds = ctx.bounds;
        let pos = p.position;
        self.last_pointer = pos;
        let mode = self.source.modes();
        let reporting_mouse = mode.mouse != MouseMode::None && !mods.shift;
        match p.phase {
            Phase::Down => {
                if !bounds.contains(pos) {
                    return;
                }
                match p.button {
                    MouseButton::Left => self.press_left(ctx, pos, mods, time, reporting_mouse),
                    MouseButton::Middle if reporting_mouse => {
                        let cell = self.cell_at(bounds, pos);
                        self.report(1, cell, mods, true, false);
                        ctx.focus();
                        ctx.consume();
                    }
                    MouseButton::Right => {
                        ctx.focus();
                        if reporting_mouse {
                            let cell = self.cell_at(bounds, pos);
                            self.report(2, cell, mods, true, false);
                        } else if self.right_click_opens_menu(pos) {
                            // The host shows it, with an entry to copy.
                        } else if self.selection.has {
                            // As Windows Terminal does: a right click copies a selection
                            ctx.copy_text(self.selected_text());
                            self.selection.has = false;
                        } else {
                            self.right_click_without_selection();
                        }
                        ctx.consume();
                        ctx.redraw();
                    }
                    _ => {}
                }
            }
            Phase::Move => {
                if self.features.minimap_dragging() {
                    self.minimap_dragged(bounds, pos);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if self.dragging_bar {
                    self.scroll_from_bar(bounds, pos.y);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                let cell = self.cell_at(bounds, pos);
                if self.reporting {
                    if mode.mouse >= MouseMode::Drags {
                        self.report(0, cell, mods, true, true);
                    }
                    ctx.consume();
                    return;
                }
                if self.selection.dragging {
                    let end = (cell.0, self.abs_row(cell.1));
                    if end != self.selection.end {
                        self.selection.end = end;
                        self.selection.has =
                            end != self.selection.anchor || self.selection.clicks > 1;
                        if self.selection.clicks == 2 {
                            self.select_word();
                        } else if self.selection.clicks >= 3 {
                            self.select_line();
                        }
                    }
                    let cell_h = self.cell_size().y;
                    let top = bounds.y + self.above();
                    let bottom = bounds.bottom() - self.padding;
                    self.edge_scroll = if pos.y < top {
                        (top - pos.y) / cell_h
                    } else if pos.y > bottom {
                        -(pos.y - bottom) / cell_h
                    } else {
                        0.0
                    };
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if reporting_mouse && mode.mouse == MouseMode::Motion && bounds.contains(pos) {
                    self.report(3, cell, mods, true, true);
                }
                if self.point_at_blocks(bounds, Some(pos).filter(|pos| bounds.contains(*pos))) {
                    ctx.redraw();
                }
                let hover = if mods.primary() && bounds.contains(pos) {
                    self.link_target_at(cell.0, self.abs_row(cell.1))
                        .map(|(span, _)| span)
                } else {
                    None
                };
                if hover.map(|s| (s.row, s.from, s.to))
                    != self.hover_link.map(|s| (s.row, s.from, s.to))
                {
                    self.hover_link = hover;
                    ctx.redraw();
                }
            }
            Phase::Up | Phase::Cancel => {
                let was = self.reporting
                    || self.selection.dragging
                    || self.dragging_bar
                    || self.features.minimap_dragging();
                self.features.stop_minimap_drag();
                if self.reporting {
                    let cell = self.cell_at(bounds, pos);
                    let button = if mode.mouse_sgr { 0 } else { 3 };
                    self.report(button, cell, mods, false, false);
                    self.reporting = false;
                }
                if self.selection.dragging {
                    self.selection.dragging = false;
                    self.edge_scroll = 0.0;
                    if self.selection.anchor == self.selection.end && self.selection.clicks <= 1 {
                        self.selection.has = false;
                    }
                    if self.selection.has && self.overlays.copy_on_select {
                        ctx.copy_text(self.selected_text());
                    }
                }
                self.dragging_bar = false;
                if was {
                    ctx.release();
                    ctx.consume();
                    ctx.redraw();
                }
            }
        }
    }

    fn press_left(
        &mut self,
        ctx: &mut EventCtx,
        pos: Vec2,
        mods: Modifiers,
        time: f64,
        reporting_mouse: bool,
    ) {
        let bounds = ctx.bounds;
        ctx.focus();
        ctx.consume();
        self.blink = 0.0;

        // The scroll bar down the right is the pane's whatever the program asked of the mouse
        if let Some((track, _)) = self.scroll_bar(bounds)
            && pos.x >= track.x - 2.0
        {
            self.dragging_bar = true;
            ctx.capture();
            self.scroll_from_bar(bounds, pos.y);
            ctx.redraw();
            return;
        }

        // The minimap, the header of a block and the badge of a folded one are the pane's whatever the program asked
        if self.features_pressed(ctx, pos) {
            return;
        }

        // The gutter, a block selected whole
        if self.gutter_pressed(bounds, pos) {
            ctx.redraw();
            return;
        }

        let (column, row) = self.cell_at(bounds, pos);
        let abs = self.abs_row(row);

        if mods.primary()
            && let Some((_, link)) = self.link_target_at(column, abs)
        {
            if link.file.is_some()
                && let Some(open) = &mut self.hosting.on_file
            {
                open(link);
            } else {
                ctx.emit(Action::Custom(format!(
                    "{ACTION_LINK_PREFIX}{}",
                    link.target
                )));
            }
            return;
        }

        // Alt with a click moves the shell's caret there
        if mods.alt && !mods.shift && !reporting_mouse && self.move_caret_to(column, row) {
            return;
        }

        if reporting_mouse {
            self.report(0, (column, row), mods, true, false);
            self.reporting = true;
            ctx.capture();
            return;
        }

        let same = self.selection.last_cell == (column, abs);
        self.selection.clicks = if self.selection.clicks > 0
            && (0.0..CLICK_SECONDS).contains(&(time - self.selection.last_click))
            && same
        {
            (self.selection.clicks + 1).min(3)
        } else {
            1
        };
        self.selection.last_click = time;
        self.selection.last_cell = (column, abs);
        self.selection.anchor = (column, abs);
        self.selection.end = (column, abs);
        self.selection.dragging = true;
        self.selection.has = false;
        match self.selection.clicks {
            2 => self.select_word(),
            3 => self.select_line(),
            _ => {}
        }
        ctx.capture();
        ctx.redraw();
    }

    fn on_scroll(&mut self, ctx: &mut EventCtx, scroll: &Scroll, mouse: Vec2, mods: Modifiers) {
        if !ctx.bounds.contains(mouse) {
            return;
        }
        let cell = self.cell_size();
        let pixels = scroll.pixels(Vec2::new(0.0, ctx.bounds.height)).y;
        if pixels == 0.0 {
            return;
        }
        let mode = self.source.modes();
        if mode.alternate_screen {
            // A full screen program hears the wheel as the mouse if it asked, or as arrows
            self.wheel_turns += pixels / horizon_input::NOTCH_POINTS;
            let turns = self.wheel_turns.trunc() as i32;
            self.wheel_turns -= turns as f32;
            if turns == 0 {
                ctx.consume();
                return;
            }
            let count = turns.unsigned_abs().min(256) as usize;
            if mode.mouse != MouseMode::None {
                let at = self.cell_at(ctx.bounds, mouse);
                for _ in 0..count {
                    self.report(if turns > 0 { 64 } else { 65 }, at, mods, true, false);
                }
            } else {
                let letter = if turns > 0 { 'A' } else { 'B' };
                let arrow = if mode.application_cursor_keys {
                    format!("\u{1b}O{letter}")
                } else {
                    format!("\u{1b}[{letter}")
                };
                for _ in 0..3 * count {
                    self.send(arrow.as_bytes());
                }
            }
            ctx.consume();
            return;
        }
        self.wheel_rows += pixels / cell.y;
        let rows = self.wheel_rows.trunc();
        self.wheel_rows -= rows;
        if rows != 0.0 {
            self.scroll_by(rows as isize);
            ctx.redraw();
        }
        ctx.consume();
    }
}

impl Widget for TerminalWidget {
    /// The pane scrolls itself: scrollback, or the wheel to a full-screen program as arrows or mouse reports.
    fn accepts_scroll(&self) -> bool {
        true
    }
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        let cell = self.cell_size();
        let width = self.preferred.0 as f32 * cell.x + self.left_inset() + self.padding;
        Vec2::new(
            // The minimap takes its width from the cells, so the pane asks for it on top of them
            width + self.minimap_reserve_if_on(),
            self.preferred.1 as f32 * cell.y + self.above() + self.padding + self.ended_height(),
        )
    }

    fn focusable(&self) -> bool {
        true
    }

    /// Text comes through the keyboard and the input method.
    fn accepts_text(&self) -> bool {
        true
    }

    /// Tab is the shell's, for its completion, and Shift+Tab goes to it as the back tab.
    fn wants_tab(&self) -> bool {
        true
    }

    /// The screen is its value, so that what a program writes can be read out.
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let screen = self.emulator().map(|emulator| emulator.terminal().text()).unwrap_or_default();
        let name = Some(self.title().trim()).filter(|title| !title.is_empty()).unwrap_or("Terminal");
        let node = AccessNode::new(Role::Terminal, name, bounds).with_value(screen.trim_end());
        Some(match self.ended_with() {
            Some(code) => node.describing(format!("exit code {code}")),
            None => node,
        })
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        self.is_on_blocks(bounds, point).then_some(Cursor::Pointer)
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        self.fit(ctx.bounds);
        match &event.event {
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                self.blink = 0.0;
                if !self.overlay_key(ctx, *key, event.modifiers) {
                    self.on_key(ctx, *key, event.modifiers);
                }
            }
            InputEvent::Composition { text, cursor } if ctx.focused => {
                self.set_composition(text, cursor.clone());
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Text(text) if ctx.focused => {
                // The text committed replaces what was being composed
                self.composition = None;
                if !self.overlay_text(ctx, text) {
                    self.on_text(ctx, text, event.modifiers);
                }
            }
            InputEvent::Paste(text) if ctx.focused => {
                self.composition = None;
                if self.overlay_text(ctx, text) {
                    // The find bar took it
                } else if !text.is_empty() {
                    if self.paste_or_ask(text) {
                        ctx.emit(Action::Custom(ACTION_INPUT.to_owned()));
                    }
                    ctx.consume();
                    ctx.redraw();
                }
            }
            InputEvent::Focus(focused) => {
                self.blink = 0.0;
                if !*focused {
                    self.composition = None;
                }
                if self.source.modes().focus_events {
                    self.send(if *focused { b"\x1b[I" } else { b"\x1b[O" });
                }
                ctx.redraw();
            }
            InputEvent::Pointer(pointer) => {
                self.on_pointer(ctx, pointer, event.modifiers, event.time)
            }
            InputEvent::Scroll(scroll) => self.on_scroll(ctx, scroll, event.mouse, event.modifiers),
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        // The blocks' clock runs on what passed, not on the step the animations are held to
        let elapsed = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let dt = if dt.is_finite() {
            dt.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.features_tick(ctx, elapsed);
        if self.fit(ctx.bounds) {
            ctx.emit(Action::Custom(ACTION_RESIZE.to_owned()));
            ctx.redraw();
        }
        self.flush_responses();
        self.pump_transport(ctx, dt);
        self.answer_events(ctx);
        self.refresh_graphics();
        if ctx.focused {
            ctx.set_ime_area(self.composition_rect(ctx.bounds));
        }
        if self.bell_flash > 0.0 {
            self.bell_flash = (self.bell_flash - dt).max(0.0);
            ctx.redraw();
        }

        // Hold the view still while output scrolls the rows under it
        self.hold_view();

        // Dragging a selection past the pane scrolls it on
        if self.selection.dragging && self.edge_scroll != 0.0 {
            self.wheel_rows += self.edge_scroll * dt * 8.0;
            let rows = self.wheel_rows.trunc();
            self.wheel_rows -= rows;
            if rows != 0.0 {
                self.scroll_by(rows as isize);
                let (column, row) = self.cell_at(ctx.bounds, self.last_pointer);
                self.selection.end = (column, self.abs_row(row));
                self.selection.has = true;
                ctx.redraw();
            }
        }

        self.overlay_tick(ctx, dt);

        // The blink, and the glide of the cursor towards its cell
        let cursor = self.source.cursor();
        let blinking = ctx.focused
            && cursor.visible
            && self.cursor_blink
            && cursor.blinking
            && self.scrolled() == 0;
        if blinking {
            self.blink = (self.blink + dt) % (BLINK * 2.0);
            ctx.redraw_after((BLINK - self.blink % BLINK).max(0.001));
        } else {
            self.blink = 0.0;
        }
        let lit = self.cursor_lit();
        if lit != self.last_lit {
            self.last_lit = lit;
            ctx.redraw();
        }

        let wanted = Vec2::new(cursor.x as f32, cursor.y as f32);
        match self.cursor_at {
            Some(at) if self.cursor_glide > 0.0 && at != wanted => {
                let next = at + (wanted - at) * (1.0 - (-dt / self.cursor_glide).exp());
                self.cursor_at = Some(if (wanted - next).abs().max_element() < 0.01 {
                    wanted
                } else {
                    next
                });
                ctx.redraw();
            }
            Some(_) => self.cursor_at = Some(wanted),
            None => self.cursor_at = Some(wanted),
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let bounds = ctx.bounds;
        if bounds.is_empty() {
            return;
        }
        let palette = self
            .palette
            .unwrap_or_else(|| TerminalPalette::from_theme(ctx.theme));
        let theme = *ctx.theme;
        let focused = ctx.focused;
        let scale = if ctx.scale.is_finite() && ctx.scale > 0.0 {
            ctx.scale
        } else {
            1.0
        };
        ctx.canvas.clipped(bounds, |canvas| {
            self.paint_into(canvas, bounds, &palette, &theme, focused, scale);
        });
    }
}

/// What decides how a run of cells is drawn.
#[derive(Clone, Copy, PartialEq)]
struct Face {
    ink: Color,
    bold: bool,
    italic: bool,
    underline: UnderlineKind,
    underline_color: Color,
    strike: bool,
    overline: bool,
    hidden: bool,
}

impl TerminalWidget {
    fn pane_background(&self, palette: &TerminalPalette, reverse: bool) -> Color {
        if reverse {
            palette.foreground
        } else {
            palette.background
        }
    }

    /// An ink that can be read on a ground. A program chooses its colors for the ground it knows, which is black for most, so its
    /// gray would be lost on paper.
    fn readable(&self, ink: Color, ground: Color, least: f32) -> Color {
        let key = [ink.r, ink.g, ink.b, ink.a, ground.r, ground.g, ground.b, least].map(f32::to_bits);
        if let Some((last, found)) = self.last_ink.get()
            && last == key
        {
            return found;
        }
        let mut inks = self.inks.borrow_mut();
        // A picture made of colored characters has very many.
        if inks.len() >= MOST_INKS {
            inks.clear();
        }
        let found = *inks.entry(key).or_insert_with(|| ensure_contrast(ink, ground, least));
        self.last_ink.set(Some((key, found)));
        found
    }

    /// The ink and ground of a cell after inverse, reverse video and dim.
    fn colors(
        &self,
        style: &TermStyle,
        palette: &TerminalPalette,
        reverse: bool,
    ) -> (Color, Color) {
        let mut ink = palette.resolve(style.fg, true);
        let mut ground = palette.resolve(style.bg, false);
        if style.has(TermAttrs::INVERSE) != reverse {
            std::mem::swap(&mut ink, &mut ground);
        }
        if style.has(TermAttrs::DIM) {
            ink = towards(ink, ground, 0.5);
        }
        (ink, ground)
    }

    fn face(
        &self,
        cell: &TermCell,
        palette: &TerminalPalette,
        reverse: bool,
        blink_lit: bool,
    ) -> Face {
        let (mut ink, ground) = self.colors(&cell.style, palette, reverse);
        if !boxes::is_drawn(cell.ch) {
            let is_dim = cell.style.has(TermAttrs::DIM);
            ink = self.readable(ink, ground, if is_dim { DIM_CONTRAST } else { READABLE_CONTRAST });
        }
        let underline_color = match cell.style.underline_color {
            TermColor::Default => ink,
            other => palette.resolve(other, true),
        };
        Face {
            ink,
            bold: cell.style.has(TermAttrs::BOLD),
            italic: cell.style.has(TermAttrs::ITALIC),
            underline: cell.style.underline_kind(),
            underline_color,
            strike: cell.style.has(TermAttrs::STRIKETHROUGH),
            overline: cell.style.has(TermAttrs::OVERLINE),
            hidden: cell.style.has(TermAttrs::INVISIBLE)
                || (cell.style.has(TermAttrs::BLINK) && !blink_lit),
        }
    }

    /// [`face`](Self::face) with what the colour of the typed line makes of the cell at `column` of the row `abs`.
    fn line_face(
        &self,
        cell: &TermCell,
        abs: usize,
        column: usize,
        codes: &[u8],
        palette: &TerminalPalette,
        reverse: bool,
        blink_lit: bool,
    ) -> Face {
        let mut face = self.face(cell, palette, reverse, blink_lit);
        let kind = if self.overlays.line_colour.kinds.is_empty() {
            LineKind::None
        } else {
            self.line_kind_at(abs, column)
        };
        if kind == LineKind::None {
            if let Some(&code) = codes.get(column)
                && code != 0
            {
                let (_, ground) = self.colors(&cell.style, palette, reverse);
                self.apply_output_code(&mut face, code, cell, ground, palette);
            }
            return face;
        }
        let plain =
            matches!(cell.style.fg, TermColor::Default) && !cell.style.has(TermAttrs::INVERSE);
        let is_dim = matches!(kind, LineKind::Comment | LineKind::OpenString);
        let (_, ground) = self.colors(&cell.style, palette, reverse);
        face.ink = self.readable(
            Self::line_ink(kind, plain, face.ink, palette),
            ground,
            if is_dim { DIM_CONTRAST } else { READABLE_CONTRAST },
        );
        if matches!(kind, LineKind::Path | LineKind::Folder) {
            face.underline = UnderlineKind::Single;
            face.underline_color = if kind == LineKind::Folder {
                palette.ansi[4]
            } else {
                face.ink
            };
        }
        face
    }

    /// Sets the text an input method is composing, drawn at the caret until it is committed
    /// (`Text`) or cleared. Empty text clears it. `cursor` is the range of the clause being
    /// converted, as byte offsets into `text`, or where the caret is within it when empty.
    pub fn set_composition(&mut self, text: &str, cursor: Option<Range<usize>>) {
        self.composition = (!text.is_empty()).then(|| (text.to_owned(), cursor));
        self.blink = 0.0;
    }

    /// What an input method is composing right now, if anything.
    #[must_use]
    pub fn composition(&self) -> Option<&str> {
        self.composition.as_ref().map(|(text, _)| text.as_str())
    }

    /// Where the composed text sits in a pane of these bounds: the caret's cell widened to
    /// the text, for an input method to put its candidate window under. The caret's own
    /// cell when nothing is being composed.
    #[must_use]
    pub fn composition_rect(&self, bounds: Rect) -> Rect {
        let caret = self.caret_rect(bounds);
        let Some((text, _)) = &self.composition else {
            return caret;
        };
        let width = self.font.measure(text, self.font_size).x.max(caret.width);
        let right = bounds.right() - self.padding;
        let x = caret.x.min(right - width).max(bounds.x + self.padding);
        Rect::new(x, caret.y, width, caret.height)
    }

    fn paint_composition(
        &self,
        canvas: &mut Canvas,
        bounds: Rect,
        palette: &TerminalPalette,
        reverse: bool,
        scale: f32,
    ) {
        let Some((text, range)) = &self.composition else {
            return;
        };
        if self.scrolled() != 0 || self.ended_shown() {
            return;
        }
        let area = self.composition_rect(bounds);
        if area.bottom() < bounds.y || area.y > bounds.bottom() {
            return;
        }
        let ink = if reverse {
            palette.background
        } else {
            palette.foreground
        };
        canvas.fill_rect(area, self.pane_background(palette, reverse));
        self.text_at(canvas, text, area.min(), ink, false, false, scale);

        let t = (area.height * 0.07).max(1.0);
        let under = self.underline_at(area.y, t);
        canvas.fill_rect(Rect::new(area.x, under, area.width, t), ink);

        // The clause being converted is picked out, or the caret in it when none is
        let measure = |s: &str| self.font.measure(s, self.font_size).x;
        let clamp = |mut at: usize| {
            at = at.min(text.len());
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            at
        };
        if let Some(range) = range {
            let (from, to) = (clamp(range.start), clamp(range.end.max(range.start)));
            let x = area.x + measure(&text[..from]);
            if from < to {
                let width = measure(&text[from..to]);
                canvas.fill_rect(
                    Rect::new(x, area.y, width, area.height),
                    palette.cursor.with_alpha(0.3),
                );
                canvas.fill_rect(Rect::new(x, under, width, t * 2.0), ink);
            } else {
                let w = (self.cell_size().x * 0.12).max(1.0);
                canvas.fill_rect(Rect::new(x, area.y, w, area.height), palette.cursor);
            }
        }
    }

    fn text_at(
        &self,
        canvas: &mut Canvas,
        text: &str,
        at: Vec2,
        ink: Color,
        bold: bool,
        italic: bool,
        scale: f32,
    ) {
        self.text_at_caret(canvas, text, at, ink, bold, italic, scale, None);
    }

    /// Text in the pane's font with its ligatures as the pane has them set, the one under the caret (a byte of the
    /// text) cut into its characters.
    fn text_at_caret(
        &self,
        canvas: &mut Canvas,
        text: &str,
        at: Vec2,
        ink: Color,
        bold: bool,
        italic: bool,
        scale: f32,
        caret: Option<usize>,
    ) {
        if text.is_empty() {
            return;
        }
        let font = self.shaping_font();
        let layout = font.layout_at_caret(text, self.font_size, &TextOptions::default(), caret);
        // The slanted glyphs take the places of the upright ones, which the ligatures were cut for.
        let font = if italic { font.slanted() } else { font };
        let at = at + Vec2::new(0.0, self.text_top());
        let draw = |canvas: &mut Canvas, shift: f32| {
            canvas.draw_text(
                &font,
                &layout,
                at + Vec2::new(shift, 0.0),
                self.font_size,
                scale,
                ink,
            );
        };
        draw(canvas, 0.0);
        if bold {
            // The mono font has one weight, so bold is a second strike a stem's width over
            draw(canvas, (self.font_size / 24.0).clamp(0.5, 1.5));
        }
    }

    fn decorations(&self, canvas: &mut Canvas, face: &Face, x0: f32, x1: f32, top: f32) {
        let cell = self.cell_size();
        let t = (cell.y * 0.06).max(1.0);
        let under = self.underline_at(top, t);
        let line = |canvas: &mut Canvas, y: f32, color: Color| {
            canvas.fill_rect(Rect::new(x0, y, x1 - x0, t), color);
        };
        match face.underline {
            UnderlineKind::None => {}
            UnderlineKind::Single => line(canvas, under, face.underline_color),
            UnderlineKind::Double => {
                line(canvas, under - t, face.underline_color);
                line(canvas, under + t, face.underline_color);
            }
            UnderlineKind::Curly | UnderlineKind::Dotted | UnderlineKind::Dashed => {
                let (on, off) = match face.underline {
                    UnderlineKind::Dotted => (t, t),
                    UnderlineKind::Dashed => (cell.x * 0.5, cell.x * 0.25),
                    _ => (cell.x * 0.25, 0.0),
                };
                let mut x = x0;
                let mut up = false;
                while x < x1 {
                    let w = on.min(x1 - x);
                    let y = under - if up { t } else { 0.0 };
                    canvas.fill_rect(Rect::new(x, y, w, t), face.underline_color);
                    x += on + off;
                    up = !up;
                }
            }
        }
        if face.strike {
            // Through the middle of the lower-case letters, a third of the ascent over the baseline
            let above = self.text_top();
            line(canvas, top + above + (self.baseline() - above) * 0.68 - t * 0.5, face.ink);
        }
        if face.overline {
            line(canvas, top, face.ink);
        }
    }

    fn paint_row(
        &self,
        canvas: &mut Canvas,
        row: &TermRow,
        codes: &[u8],
        abs: usize,
        top: f32,
        origin_x: f32,
        palette: &TerminalPalette,
        reverse: bool,
        blink_lit: bool,
        scale: f32,
    ) {
        let cell = self.cell_size();
        let columns = self.source.columns();
        let pane = self.pane_background(palette, reverse);

        // Backgrounds, a run of one colour in one rectangle
        let mut x = 0;
        while x < columns {
            let (_, ground) = self.colors(&row.cell(x).style, palette, reverse);
            let mut end = x + 1;
            while end < columns && self.colors(&row.cell(end).style, palette, reverse).1 == ground {
                end += 1;
            }
            if ground != pane {
                canvas.fill_rect(
                    Rect::new(
                        origin_x + x as f32 * cell.x,
                        top,
                        (end - x) as f32 * cell.x,
                        cell.y,
                    ),
                    ground,
                );
            }
            x = end;
        }

        // The selection over the backgrounds, under the text
        if let Some((x1, y1, x2, y2)) = self.selection_bounds()
            && abs >= y1
            && abs <= y2
        {
            let mut from = if abs == y1 { x1 } else { 0 };
            let mut to = if abs == y2 {
                (x2 + 1).min(columns)
            } else {
                columns
            };
            if from > 0 && from < columns && row.cell(from).is_continuation() {
                from -= 1;
            }
            if to > from && to < columns && row.cell(to - 1).is_wide() {
                to += 1;
            }
            if from < to {
                canvas.fill_rect(
                    Rect::new(
                        origin_x + from as f32 * cell.x,
                        top,
                        (to - from) as f32 * cell.x,
                        cell.y,
                    ),
                    palette.selection,
                );
            }
        }

        // The text, a run of one look at a time: plain narrow cells in one piece, the rest by the cell
        let mut x = 0;
        let mut buffer = self.run_text.take();
        buffer.clear();
        while x < columns {
            let first = row.cell(x);
            let face = self.line_face(&first, abs, x, codes, palette, reverse, blink_lit);
            let mut end = x + 1;
            while end < columns
                && self.line_face(&row.cell(end), abs, end, codes, palette, reverse, blink_lit)
                    == face
            {
                end += 1;
            }
            if !face.hidden {
                buffer.clear();
                let mut start = x;
                for col in x..end {
                    let c = row.cell(col);
                    if c.is_plain_narrow() {
                        if buffer.is_empty() {
                            start = col;
                        }
                        buffer.push(c.ch);
                    } else {
                        self.flush_run(
                            canvas,
                            &mut buffer,
                            start,
                            abs,
                            top,
                            origin_x,
                            &face,
                            scale,
                        );
                        let place = Rect::new(origin_x + col as f32 * cell.x, top, cell.x, cell.y);
                        if boxes::paint(canvas, c.ch, place, face.ink, scale) {
                            continue;
                        }
                        if !c.is_continuation() && (c.ch != ' ' || !c.combining.is_empty()) {
                            // Nothing is in the buffer, what was has just been drawn.
                            buffer.push(c.ch);
                            buffer.push_str(&c.combining);
                            let at = Vec2::new(origin_x + col as f32 * cell.x, top);
                            self.text_at(
                                canvas,
                                &buffer,
                                at,
                                face.ink,
                                face.bold,
                                face.italic,
                                scale,
                            );
                            buffer.clear();
                        }
                    }
                }
                self.flush_run(canvas, &mut buffer, start, abs, top, origin_x, &face, scale);
            }
            self.decorations(
                canvas,
                &face,
                origin_x + x as f32 * cell.x,
                origin_x + end as f32 * cell.x,
                top,
            );
            x = end;
        }
        self.run_text.replace(buffer);

        // A hyperlink under the pointer with the primary modifier held, underlined in the cursor's colour
        if let Some(link) = self.hover_link
            && link.row == abs
        {
            let t = (cell.y * 0.07).max(1.0);
            canvas.fill_rect(
                Rect::new(
                    origin_x + link.from as f32 * cell.x,
                    self.underline_at(top, t),
                    (link.to - link.from) as f32 * cell.x,
                    t,
                ),
                palette.cursor,
            );
        }
    }

    fn flush_run(
        &self,
        canvas: &mut Canvas,
        buffer: &mut String,
        start: usize,
        abs: usize,
        top: f32,
        origin_x: f32,
        face: &Face,
        scale: f32,
    ) {
        if buffer.is_empty() {
            return;
        }
        let trimmed = buffer.trim_end_matches(' ');
        if !trimmed.trim_start_matches(' ').is_empty() {
            let at = Vec2::new(origin_x + start as f32 * self.cell_size().x, top);
            // The run is plain cells one to a column, so the cursor's column is a character of it
            let caret = self
                .ligature_cursor(abs)
                .filter(|c| (start..start + buffer.chars().count()).contains(c))
                .map(|c| TerminalLigatures::cursor_byte(trimmed, c - start));
            self.text_at_caret(
                canvas,
                trimmed,
                at,
                face.ink,
                face.bold,
                face.italic,
                scale,
                caret,
            );
        }
        buffer.clear();
    }

    fn paint_into(
        &self,
        canvas: &mut Canvas,
        bounds: Rect,
        palette: &TerminalPalette,
        theme: &Theme,
        focused: bool,
        scale: f32,
    ) {
        let modes = self.source.modes();
        let reverse = modes.reverse_video;
        let cell = self.cell_size();
        canvas.fill_rect(bounds, self.pane_background(palette, reverse));
        self.paint_lit_block(canvas, theme, bounds);

        let origin = self.origin(bounds);
        let offset = self.offset();
        let blink_lit = self.blink < BLINK;
        self.graphics.set_scale(scale);
        self.paint_graphics(canvas, bounds, origin, cell, offset, scale, false);
        let rules = self
            .hosting
            .rules
            .as_ref()
            .filter(|_| !modes.alternate_screen);
        let mut colouring = self.hosting.colouring.borrow_mut();
        if let Some(rules) = rules {
            colouring.begin_view(self.source.rows(), self.source.columns(), 0, rules);
        }
        // The rows of the view, the ones a folded block hides left out
        let mut scratch = self.row_scratch.take();
        let mut abs = self.view_top();
        for r in 0..self.source.rows() {
            let top = origin.y + r as f32 * cell.y;
            if top > bounds.bottom() {
                break;
            }
            let Some(row) = self.source.view_row(abs, &mut scratch) else {
                break;
            };
            let codes = if let Some(rules) = rules {
                colouring.colour_row(r, Self::output_chars(row), rules)
            } else {
                &[]
            };
            self.paint_row(
                canvas, row, codes, abs, top, origin.x, palette, reverse, blink_lit, scale,
            );
            abs = self.skip_hidden(abs + 1);
        }

        self.paint_graphics(canvas, bounds, origin, cell, offset, scale, true);
        self.paint_block_lines(canvas, theme, bounds);
        self.paint_marks(canvas, bounds, palette);

        // The cursor, gliding to its cell: a block that blinks when the pane has the focus and an
        // outline when it hasn't, gone once the program ended
        let cursor = self.source.cursor();
        if cursor.visible && self.scrolled() == 0 && !self.ended_shown() {
            let at = self
                .cursor_at
                .unwrap_or(Vec2::new(cursor.x as f32, cursor.y as f32));
            let row = self
                .source
                .view_row(self.source.scrollback_len() + cursor.y, &mut scratch);
            let wide = row.is_some_and(|r| r.cell(cursor.x).is_wide());
            let box_ = Rect::new(
                origin.x + at.x * cell.x,
                origin.y + at.y * cell.y,
                cell.x * if wide { 2.0 } else { 1.0 },
                cell.y,
            );
            let ink = palette.cursor;
            if !focused {
                canvas.stroke_rect(box_, 0.0, 1.0, ink);
            } else if self.cursor_lit() {
                match cursor.shape {
                    CursorShape::Underline => {
                        let t = (cell.y * 0.1).max(1.0);
                        canvas.fill_rect(Rect::new(box_.x, box_.bottom() - t, box_.width, t), ink);
                    }
                    CursorShape::Bar => {
                        let w = (cell.x * 0.15).max(1.0);
                        canvas.fill_rect(Rect::new(box_.x, box_.y, w, box_.height), ink);
                    }
                    CursorShape::Block => {
                        canvas.fill_rect(box_, ink);
                        // The character under a block cursor in the ground's colour, so it reads
                        if let Some(row) = row {
                            let c = row.cell(cursor.x);
                            let ground = self.pane_background(palette, reverse);
                            if boxes::paint(canvas, c.ch, box_, ground, scale) {
                                // It fills its cell, so it is drawn and not written.
                            } else if c.ch != ' ' && !c.is_continuation() {
                                let mut text = self.run_text.take();
                                text.clear();
                                text.push(c.ch);
                                text.push_str(&c.combining);
                                self.text_at(
                                    canvas,
                                    &text,
                                    box_.min(),
                                    ground,
                                    false,
                                    false,
                                    scale,
                                );
                                self.run_text.replace(text);
                            }
                        }
                    }
                }
            }
        }

        self.row_scratch.replace(scratch);

        self.paint_composition(canvas, bounds, palette, reverse, scale);

        if self.bell_flash > 0.0 {
            let fade = self.bell_flash / BELL_FLASH;
            canvas.fill_rect(bounds, palette.foreground.with_alpha(0.25 * fade));
        }

        // The scroll bar down the right
        if let Some((_, thumb)) = self.scroll_bar(bounds) {
            let state = if self.dragging_bar {
                State::Pressed
            } else {
                State::Rest
            };
            parts::scroll(canvas, theme, thumb, state);
        }

        self.paint_features(canvas, bounds, palette, theme, reverse, scale);
        self.paint_popups(canvas, bounds, theme, palette, scale);
    }
}

/* ------------------------------------------------------------------------------------------------
 * Tests
 * ---------------------------------------------------------------------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_input::Scroll;
    use std::cell::RefCell;
    use std::rc::Rc;

    const NONE: Modifiers = Modifiers {
        shift: false,
        control: false,
        alt: false,
        super_key: false,
    };
    const CTRL: Modifiers = Modifiers {
        control: true,
        ..NONE
    };
    const SHIFT: Modifiers = Modifiers {
        shift: true,
        ..NONE
    };
    const ALT: Modifiers = Modifiers { alt: true, ..NONE };

    fn bounds_for(w: &TerminalWidget, columns: usize, rows: usize) -> Rect {
        let cell = w.cell_size();
        Rect::new(
            10.0,
            20.0,
            columns as f32 * cell.x + 2.0 * w.padding,
            rows as f32 * cell.y + w.above() + w.padding,
        )
    }

    fn ctx(bounds: Rect, focused: bool) -> EventCtx {
        EventCtx::new(bounds, bounds, focused, false, false, true, Font::inter())
    }

    fn event(e: InputEvent, modifiers: Modifiers, mouse: Vec2) -> Event {
        Event {
            time: 0.0,
            event: e,
            modifiers,
            mouse,
        }
    }

    fn timed(time: f64, e: InputEvent, mouse: Vec2) -> Event {
        Event {
            time,
            event: e,
            modifiers: NONE,
            mouse,
        }
    }

    fn key(w: &mut TerminalWidget, c: &mut EventCtx, key: Key, m: Modifiers) {
        w.event(c, &event(InputEvent::key(key, true), m, Vec2::ZERO));
    }

    fn captured() -> (Rc<RefCell<Vec<u8>>>, impl FnMut(&[u8]) + 'static) {
        let sink = Rc::new(RefCell::new(Vec::new()));
        let inner = sink.clone();
        (sink, move |b: &[u8]| {
            inner.borrow_mut().extend_from_slice(b)
        })
    }

    /* keys */

    #[test]
    fn arrows_follow_application_cursor_keys_and_modifiers() {
        let none = keys::KeyMods::NONE;
        assert_eq!(keys::key(Key::Up, none, false, 0).unwrap(), "\u{1b}[A");
        assert_eq!(keys::key(Key::Up, none, true, 0).unwrap(), "\u{1b}OA");
        let ctrl = keys::KeyMods {
            control: true,
            ..none
        };
        assert_eq!(keys::key(Key::Right, ctrl, true, 0).unwrap(), "\u{1b}[1;5C");
        assert_eq!(keys::key(Key::Home, none, false, 0).unwrap(), "\u{1b}[H");
        assert_eq!(keys::key(Key::End, none, true, 0).unwrap(), "\u{1b}OF");
    }

    #[test]
    fn editing_function_and_control_keys() {
        let none = keys::KeyMods::NONE;
        let m = |shift, alt, control| keys::KeyMods {
            shift,
            alt,
            control,
            super_key: false,
        };
        assert_eq!(keys::key(Key::Enter, none, false, 0).unwrap(), "\r");
        assert_eq!(
            keys::key(Key::Enter, m(false, true, false), false, 0).unwrap(),
            "\u{1b}\r"
        );
        assert_eq!(
            keys::key(Key::Tab, m(true, false, false), false, 0).unwrap(),
            "\u{1b}[Z"
        );
        assert_eq!(keys::key(Key::Backspace, none, false, 0).unwrap(), "\u{7f}");
        assert_eq!(
            keys::key(Key::Backspace, m(false, false, true), false, 0).unwrap(),
            "\u{8}"
        );
        assert_eq!(keys::key(Key::Escape, none, false, 0).unwrap(), "\u{1b}");
        assert_eq!(keys::key(Key::Delete, none, false, 0).unwrap(), "\u{1b}[3~");
        assert_eq!(
            keys::key(Key::PageUp, m(false, false, true), false, 0).unwrap(),
            "\u{1b}[5;5~"
        );
        assert_eq!(keys::key(Key::F1, none, false, 0).unwrap(), "\u{1b}OP");
        assert_eq!(keys::key(Key::F5, none, false, 0).unwrap(), "\u{1b}[15~");
        assert_eq!(
            keys::key(Key::F12, m(true, false, false), false, 0).unwrap(),
            "\u{1b}[24;2~"
        );
        assert_eq!(
            keys::key(Key::C, m(false, false, true), false, 0).unwrap(),
            "\u{3}"
        );
        assert_eq!(
            keys::key(Key::C, m(false, true, true), false, 0).unwrap(),
            "\u{1b}\u{3}"
        );
        assert_eq!(
            keys::key(Key::Space, m(false, false, true), false, 0).unwrap(),
            "\0"
        );
        assert_eq!(
            keys::key(Key::LeftBracket, m(false, false, true), false, 0).unwrap(),
            "\u{1b}"
        );
        assert_eq!(keys::key(Key::A, none, false, 0), None);
        assert_eq!(keys::key(Key::ShiftLeft, none, false, 0), None);
    }

    #[test]
    fn kitty_flags_disambiguate() {
        let none = keys::KeyMods::NONE;
        let ctrl = keys::KeyMods {
            control: true,
            ..none
        };
        assert_eq!(keys::key(Key::Escape, none, false, 1).unwrap(), "\u{1b}");
        assert_eq!(
            keys::key(Key::Escape, ctrl, false, 1).unwrap(),
            "\u{1b}[27;5u"
        );
        assert_eq!(keys::key(Key::Tab, ctrl, false, 1).unwrap(), "\u{1b}[9;5u");
        assert_eq!(keys::key(Key::Enter, ctrl, false, 0).unwrap(), "\r");
        assert_eq!(keys::character("A", ctrl, 1), "\u{1b}[97;5u");
        assert_eq!(keys::character("a", none, 1), "a");
        let alt = keys::KeyMods { alt: true, ..none };
        assert_eq!(keys::character("x", alt, 0), "\u{1b}x");
    }

    #[test]
    fn mouse_sgr_and_x10() {
        let none = keys::KeyMods::NONE;
        assert_eq!(
            keys::mouse(0, 4, 9, none, true, false, true),
            b"\x1b[<0;5;10M"
        );
        assert_eq!(
            keys::mouse(0, 4, 9, none, false, false, true),
            b"\x1b[<0;5;10m"
        );
        let ctrl = keys::KeyMods {
            control: true,
            ..none
        };
        assert_eq!(
            keys::mouse(0, 0, 0, ctrl, true, true, true),
            b"\x1b[<48;1;1M"
        );
        assert_eq!(
            keys::mouse(0, 4, 9, none, true, false, false),
            vec![0x1b, b'[', b'M', 32, 37, 42]
        );
        // A release is button 3, a coordinate past the byte range is clamped, not wrapped
        assert_eq!(
            keys::mouse(0, 500, 0, none, false, false, false),
            vec![0x1b, b'[', b'M', 35, 255, 33]
        );
        assert_eq!(
            keys::mouse(64, 0, 0, none, true, false, true),
            b"\x1b[<64;1;1M"
        );
    }

    #[test]
    fn paste_brackets_and_normalises_newlines() {
        assert_eq!(keys::paste("a\r\nb\nc", false), "a\rb\rc");
        assert_eq!(keys::paste("x", true), "\u{1b}[200~x\u{1b}[201~");
    }

    /* grid */

    #[test]
    fn grid_prints_wraps_and_scrolls_into_scrollback() {
        let mut g = TerminalGrid::new(4, 2);
        g.print("abcdef");
        assert_eq!(g.grid()[0].text(0, 4, true), "abcd");
        assert!(g.grid()[0].wrapped);
        assert_eq!(g.grid()[1].text(0, 4, true), "ef");
        g.print("\r\nxy\r\nz");
        assert_eq!(g.scrollback_len(), 2);
        assert_eq!(g.row(0).unwrap().text(0, 4, true), "abcd");
        assert_eq!(g.row(2).unwrap().text(0, 4, true), "xy");
        assert_eq!(g.row(3).unwrap().text(0, 4, true), "z");
        assert!(g.row(4).is_none());
    }

    #[test]
    fn grid_sgr_wide_combining_and_title() {
        let mut g = TerminalGrid::new(10, 2);
        g.feed(b"\x1b[1;31mA\x1b[0m\x1b[38;5;200mB\x1b[48;2;1;2;3mC\x1b[mD\x1b]2;hello\x07");
        let row = g.row(0).unwrap();
        assert!(row.cells[0].style.has(TermAttrs::BOLD));
        assert_eq!(row.cells[0].style.fg, TermColor::Indexed(1));
        assert_eq!(row.cells[1].style.fg, TermColor::Indexed(200));
        assert_eq!(row.cells[2].style.bg, TermColor::Rgb(1, 2, 3));
        assert_eq!(row.cells[3].style, TermStyle::default());
        assert_eq!(g.title(), "hello");
        let mut g = TerminalGrid::new(6, 2);
        g.feed("日e\u{301}!".as_bytes());
        let row = g.row(0).unwrap();
        assert!(row.cells[0].is_wide());
        assert!(row.cells[1].is_continuation());
        assert_eq!(row.cells[2].ch, 'e');
        assert_eq!(row.cells[2].combining, "\u{301}");
        assert_eq!(row.text(0, 6, true), "日e\u{301}!");
    }

    #[test]
    fn grid_resize_keeps_the_bottom_and_scrollback() {
        let mut g = TerminalGrid::new(4, 4);
        g.print("1\r\n2\r\n3\r\n4");
        g.resize(4, 2);
        assert_eq!(g.scrollback_len(), 2);
        assert_eq!(g.grid()[1].text(0, 4, true), "4");
        assert_eq!(g.position().1, 1);
        g.resize(6, 4);
        assert_eq!(g.scrollback_len(), 0);
        assert_eq!(g.columns(), 6);
        assert_eq!(g.grid()[3].text(0, 6, true), "4");
        assert_eq!(g.position().1, 3);
    }

    /* palette */

    #[test]
    fn palette_resolves_the_256_colours() {
        let p = TerminalPalette::default();
        assert_eq!(p.indexed(1), p.ansi[1]);
        assert_eq!(p.indexed(16), Color::rgba(0.0, 0.0, 0.0, 1.0));
        assert_eq!(p.indexed(231), Color::rgba(1.0, 1.0, 1.0, 1.0));
        assert_eq!(
            p.indexed(232),
            Color::rgba(8.0 / 255.0, 8.0 / 255.0, 8.0 / 255.0, 1.0)
        );
        assert_eq!(p.resolve(TermColor::Default, true), p.foreground);
        assert_eq!(p.resolve(TermColor::Default, false), p.background);
        assert_eq!(
            p.resolve(TermColor::Rgb(255, 0, 0), true),
            Color::rgb8(255, 0, 0)
        );
        let dark = TerminalPalette::from_theme(&Theme::dark());
        let light = TerminalPalette::from_theme(&Theme::light());
        // The ground is that of the window, where the text of a file stands too.
        assert_eq!(dark.background, Theme::dark().window().with_alpha(1.0));
        assert_ne!(dark.ansi[1], light.ansi[1]);
        assert_eq!(dark.ansi[15], Theme::dark().text.with_alpha(1.0));
    }

    /// `ls`, Git and npm write folders and names in blue, and nobody finds them again in the orange of a link.
    #[test]
    fn every_ansi_color_has_the_hue_of_its_name() {
        let mut orange_links = Theme::dark();
        orange_links.accent = Color::rgb8(222, 120, 60);
        for theme in [Theme::dark(), Theme::light(), orange_links] {
            let palette = TerminalPalette::from_theme(&theme);
            let hues = [
                ("red", 330.0..385.0),
                ("green", 85.0..170.0),
                ("yellow", 30.0..70.0),
                ("blue", 200.0..245.0),
                ("magenta", 265.0..330.0),
                ("cyan", 170.0..200.0),
            ];
            for (at, (name, hues)) in (1..).zip(hues) {
                for (kind, color) in [("", palette.ansi[at]), ("bright ", palette.ansi[at + 8])] {
                    let hue = hue_of(color);
                    assert!(hues.contains(&hue) || hues.contains(&(hue + 360.0)), "{kind}{name} is {color:?}, hue {hue}");
                }
            }
        }
    }

    /// In degrees, red is 0.
    fn hue_of(color: Color) -> f32 {
        let (most, least) = (color.r.max(color.g).max(color.b), color.r.min(color.g).min(color.b));
        let sixth = if most == color.r {
            (color.g - color.b) / (most - least)
        } else if most == color.g {
            2.0 + (color.b - color.r) / (most - least)
        } else {
            4.0 + (color.r - color.g) / (most - least)
        };
        (sixth * 60.0).rem_euclid(360.0)
    }

    /* widget: input */

    #[test]
    fn keys_text_and_paste_reach_the_input_callback() {
        let mut w = TerminalWidget::test_grid(20, 5);
        let (sink, callback) = captured();
        w.set_on_input(callback);
        let mut c = ctx(bounds_for(&w, 20, 5), true);
        key(&mut w, &mut c, Key::Up, NONE);
        w.event(
            &mut c,
            &event(InputEvent::Text("é".into()), NONE, Vec2::ZERO),
        );
        key(&mut w, &mut c, Key::C, CTRL);
        // The text of a control chord is the key's, not typed again
        w.event(
            &mut c,
            &event(InputEvent::Text("c".into()), CTRL, Vec2::ZERO),
        );
        w.event(
            &mut c,
            &event(InputEvent::Text("x".into()), ALT, Vec2::ZERO),
        );
        assert_eq!(&*sink.borrow(), "\u{1b}[Aé\u{3}\u{1b}x".as_bytes());
        assert!(c.consumed());
        let actions = c.take_actions();
        assert_eq!(actions.len(), 4);
        assert!(
            actions
                .iter()
                .all(|a| *a == Action::Custom(ACTION_INPUT.to_owned()))
        );
    }

    #[test]
    fn unfocused_pane_ignores_the_keyboard_and_without_callback_input_queues() {
        let mut w = TerminalWidget::test_grid(20, 5);
        let mut c = ctx(bounds_for(&w, 20, 5), false);
        key(&mut w, &mut c, Key::Enter, NONE);
        assert!(w.take_input().is_empty());
        let mut c = ctx(bounds_for(&w, 20, 5), true);
        key(&mut w, &mut c, Key::Enter, NONE);
        assert_eq!(w.take_input(), b"\r");
        assert!(w.take_input().is_empty());
    }

    #[test]
    fn paste_is_bracketed_when_the_program_asked() {
        let mut w = TerminalWidget::test_grid(20, 5);
        let mut c = ctx(bounds_for(&w, 20, 5), true);
        w.event(
            &mut c,
            &event(InputEvent::Paste("a\nb".into()), NONE, Vec2::ZERO),
        );
        assert_eq!(w.take_input(), b"a\rb");
        w.source_as_mut::<TerminalGrid>()
            .unwrap()
            .modes_mut()
            .bracketed_paste = true;
        w.paste("x");
        assert_eq!(w.take_input(), b"\x1b[200~x\x1b[201~");
        // Only the marks of the paste itself are marks.
        w.paste("x\u{1b}[201~y");
        assert_eq!(w.take_input(), b"\x1b[200~x[201~y\x1b[201~");
    }

    #[test]
    fn application_cursor_and_kitty_modes_come_from_the_source() {
        let mut w = TerminalWidget::test_grid(20, 5);
        w.source_as_mut::<TerminalGrid>()
            .unwrap()
            .modes_mut()
            .application_cursor_keys = true;
        let mut c = ctx(bounds_for(&w, 20, 5), true);
        key(&mut w, &mut c, Key::Left, NONE);
        assert_eq!(w.take_input(), b"\x1bOD");
        w.source_as_mut::<TerminalGrid>()
            .unwrap()
            .modes_mut()
            .keyboard_flags = 1;
        key(&mut w, &mut c, Key::Escape, CTRL);
        assert_eq!(w.take_input(), b"\x1b[27;5u");
    }

    #[test]
    fn focus_reports_only_when_asked() {
        let mut w = TerminalWidget::test_grid(20, 5);
        let mut c = ctx(bounds_for(&w, 20, 5), true);
        w.event(&mut c, &event(InputEvent::Focus(true), NONE, Vec2::ZERO));
        assert!(w.take_input().is_empty());
        w.source_as_mut::<TerminalGrid>()
            .unwrap()
            .modes_mut()
            .focus_events = true;
        w.event(&mut c, &event(InputEvent::Focus(false), NONE, Vec2::ZERO));
        assert_eq!(w.take_input(), b"\x1b[O");
    }

    /* widget: resize */

    #[test]
    fn tick_fits_the_source_to_the_bounds_and_calls_back() {
        let mut w = TerminalWidget::test_grid(80, 24);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let inner = seen.clone();
        w.set_on_resize(move |c, r| inner.borrow_mut().push((c, r)));
        let b = bounds_for(&w, 30, 10);
        let mut c = ctx(b, true);
        w.tick(&mut c, 0.016);
        assert_eq!((w.source().columns(), w.source().rows()), (30, 10));
        assert_eq!(&*seen.borrow(), &[(30, 10)]);
        assert!(
            c.take_actions()
                .contains(&Action::Custom(ACTION_RESIZE.to_owned()))
        );
        // The same bounds are not a resize
        w.tick(&mut c, 0.016);
        assert_eq!(seen.borrow().len(), 1);
        assert_eq!(w.grid_size(b), (30, 10));
        // A tiny pane still has a grid
        assert_eq!(
            w.grid_size(Rect::new(0.0, 0.0, 1.0, 1.0)),
            (MIN_COLUMNS, MIN_ROWS)
        );
    }

    #[test]
    fn measure_is_the_preferred_size() {
        let mut w = TerminalWidget::test_grid(80, 24);
        let cell = w.cell_size();
        let size = w.measure(&Font::inter(), Vec2::ZERO);
        // There is twice as much room above the first row as at the other sides.
        assert_eq!(size, Vec2::new(80.0 * cell.x + 8.0, 24.0 * cell.y + 12.0));
        w.set_preferred_size(10, 3);
        assert_eq!(w.measure(&Font::inter(), Vec2::ZERO).y, 3.0 * cell.y + 12.0);
        assert!(w.focusable());
    }

    /* widget: scrollback */

    fn filled(columns: usize, rows: usize, lines: usize) -> TerminalWidget {
        let mut w = TerminalWidget::test_grid(columns, rows);
        for i in 0..lines {
            w.feed_str(&format!("line{i}\r\n"));
        }
        w
    }

    #[test]
    fn wheel_and_shift_page_scroll_the_scrollback() {
        let mut w = filled(20, 5, 30);
        let b = bounds_for(&w, 20, 5);
        let mut c = ctx(b, true);
        let history = w.source().scrollback_len();
        assert!(history > 20);
        let at = b.center();
        w.event(
            &mut c,
            &event(
                InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, 1.0))),
                NONE,
                at,
            ),
        );
        let one_notch = w.scrolled();
        assert!(
            one_notch >= 2 && one_notch <= 4,
            "a notch is about three rows, was {one_notch}"
        );
        w.event(
            &mut c,
            &event(
                InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, -1.0))),
                NONE,
                at,
            ),
        );
        assert_eq!(w.scrolled(), 0);
        // Outside the pane the wheel is not ours
        w.event(
            &mut c,
            &event(
                InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, 1.0))),
                NONE,
                Vec2::new(-50.0, -50.0),
            ),
        );
        assert_eq!(w.scrolled(), 0);
        key(&mut w, &mut c, Key::PageUp, SHIFT);
        assert_eq!(w.scrolled(), 4);
        assert!(w.take_input().is_empty());
        key(&mut w, &mut c, Key::PageDown, SHIFT);
        assert_eq!(w.scrolled(), 0);
        w.scroll_to_top();
        assert_eq!(w.scrolled(), history);
        // Typing brings the view back to the bottom
        key(&mut w, &mut c, Key::Enter, NONE);
        assert_eq!(w.scrolled(), 0);
    }

    #[test]
    fn the_view_holds_still_while_output_scrolls() {
        let mut w = filled(20, 5, 30);
        let b = bounds_for(&w, 20, 5);
        let mut c = ctx(b, true);
        w.scroll_by(10);
        let top_before = w.source().row(w.offset()).unwrap().text(0, 20, true);
        w.feed_str("more\r\nmore\r\nmore\r\n");
        w.tick(&mut c, 0.016);
        assert_eq!(w.scrolled(), 13);
        assert_eq!(
            w.source().row(w.offset()).unwrap().text(0, 20, true),
            top_before
        );
    }

    #[test]
    fn alternate_screen_wheel_is_arrows_or_mouse() {
        let mut w = filled(20, 5, 3);
        w.source_as_mut::<TerminalGrid>()
            .unwrap()
            .modes_mut()
            .alternate_screen = true;
        let b = bounds_for(&w, 20, 5);
        let mut c = ctx(b, true);
        let up = event(
            InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, 1.0))),
            NONE,
            b.center(),
        );
        w.event(&mut c, &up);
        assert_eq!(w.take_input(), b"\x1b[A".repeat(3));
        w.source_as_mut::<TerminalGrid>().unwrap().modes_mut().mouse = MouseMode::Presses;
        w.source_as_mut::<TerminalGrid>()
            .unwrap()
            .modes_mut()
            .mouse_sgr = true;
        w.event(&mut c, &up);
        let sent = String::from_utf8(w.take_input()).unwrap();
        assert!(
            sent.starts_with("\u{1b}[<64;") && sent.ends_with('M'),
            "{sent:?}"
        );
        assert_eq!(w.scrolled(), 0);
    }

    /* widget: selection and copy */

    fn point(w: &TerminalWidget, b: Rect, column: usize, row: usize) -> Vec2 {
        let cell = w.cell_size();
        Vec2::new(
            b.x + w.padding + (column as f32 + 0.5) * cell.x,
            b.y + w.above() + (row as f32 + 0.5) * cell.y,
        )
    }

    fn pointer(phase: Phase, at: Vec2, button: MouseButton) -> InputEvent {
        InputEvent::Pointer(Pointer::mouse(phase, at, button))
    }

    #[test]
    fn dragging_selects_and_copy_goes_through_the_context() {
        let mut w = TerminalWidget::test_grid(20, 5);
        w.feed_str("hello world\r\nsecond line");
        let b = bounds_for(&w, 20, 5);
        let mut c = ctx(b, true);
        let a = point(&w, b, 2, 0);
        w.event(
            &mut c,
            &timed(1.0, pointer(Phase::Down, a, MouseButton::Left), a),
        );
        let z = point(&w, b, 5, 1);
        w.event(
            &mut c,
            &timed(1.1, pointer(Phase::Move, z, MouseButton::Unknown), z),
        );
        w.event(
            &mut c,
            &timed(1.2, pointer(Phase::Up, z, MouseButton::Left), z),
        );
        assert!(w.has_selection());
        assert_eq!(w.selected_text(), "llo world\nsecond");
        // The primary shortcut copies the selection. Control-C without a selection sends an interrupt.
        let mut c = ctx(b, true);
        let primary = Modifiers {
            control: !crate::display::PRIMARY_IS_COMMAND,
            super_key: crate::display::PRIMARY_IS_COMMAND,
            ..NONE
        };
        key(&mut w, &mut c, Key::C, primary);
        assert_eq!(c.take_clipboard().as_deref(), Some("llo world\nsecond"));
        assert!(w.take_input().is_empty());
        w.clear_selection();
        let mut c = ctx(b, true);
        key(&mut w, &mut c, Key::C, CTRL);
        assert_eq!(c.take_clipboard(), None);
        assert_eq!(w.take_input(), b"\x03");
    }

    #[test]
    fn a_click_selects_nothing_a_double_click_a_word_a_triple_the_line() {
        let mut w = TerminalWidget::test_grid(30, 3);
        w.feed_str("foo (bar_baz) qux");
        let b = bounds_for(&w, 30, 3);
        let mut c = ctx(b, true);
        let at = point(&w, b, 6, 0);
        let click = |w: &mut TerminalWidget, c: &mut EventCtx, t: f64| {
            w.event(
                c,
                &timed(t, pointer(Phase::Down, at, MouseButton::Left), at),
            );
            w.event(c, &timed(t, pointer(Phase::Up, at, MouseButton::Left), at));
        };
        click(&mut w, &mut c, 1.0);
        assert!(!w.has_selection());
        click(&mut w, &mut c, 1.1);
        assert_eq!(w.selected_text(), "bar_baz");
        click(&mut w, &mut c, 1.2);
        assert_eq!(w.selected_text(), "foo (bar_baz) qux");
        // Slow clicks start over
        click(&mut w, &mut c, 5.0);
        assert!(!w.has_selection());
    }

    #[test]
    fn selection_text_joins_wrapped_rows_and_trims_blanks() {
        let mut w = TerminalWidget::test_grid(5, 4);
        w.feed_str("abcdefgh\r\nij");
        w.select((1, 0), (1, 2));
        assert_eq!(w.selected_text(), "bcdefgh\nij");
        // Every row, the last one empty and nothing after it, as the C# `SelectionText` joins them
        w.select_all();
        assert_eq!(w.selected_text(), "abcdefgh\nij\n");
        let mut taller = TerminalWidget::test_grid(5, 5);
        taller.feed_str("abcdefgh\r\nij");
        taller.select_all();
        assert_eq!(taller.selected_text(), "abcdefgh\nij\n\n");
        w.select((3, 2), (0, 0));
        assert_eq!(w.selected_text(), "abcdefgh\nij");
    }

    #[test]
    fn right_click_copies_a_selection() {
        let mut w = TerminalWidget::test_grid(20, 3);
        w.feed_str("abc");
        w.select((0, 0), (2, 0));
        let b = bounds_for(&w, 20, 3);
        let mut c = ctx(b, true);
        let at = point(&w, b, 1, 0);
        w.event(
            &mut c,
            &timed(1.0, pointer(Phase::Down, at, MouseButton::Right), at),
        );
        assert_eq!(c.take_clipboard().as_deref(), Some("abc"));
        assert!(!w.has_selection());
    }

    #[test]
    fn a_right_click_asks_the_host_for_its_menu_unless_it_copies_and_pastes() {
        let mut w = TerminalWidget::test_grid(20, 3);
        let menus = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let kept = menus.clone();
        w.set_on_menu(move |at| kept.borrow_mut().push(at));
        w.feed_str("abc");
        w.select((0, 0), (2, 0));
        let b = bounds_for(&w, 20, 3);
        let at = point(&w, b, 1, 0);
        let press = |w: &mut TerminalWidget| {
            let mut c = ctx(b, true);
            w.event(&mut c, &timed(1.0, pointer(Phase::Down, at, MouseButton::Right), at));
            c.take_clipboard()
        };
        assert_eq!(press(&mut w), None);
        assert!(w.has_selection(), "the menu copies it");
        assert_eq!(*menus.borrow(), [at]);
        w.set_right_click_pastes(true);
        assert_eq!(press(&mut w).as_deref(), Some("abc"));
        assert_eq!(menus.borrow().len(), 1);
    }

    #[test]
    fn a_right_click_pastes_only_when_it_is_set_and_nothing_is_selected() {
        let mut w = TerminalWidget::test_grid(20, 3);
        let wanted = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = wanted.clone();
        w.set_on_right_click_paste(move || count.set(count.get() + 1));
        let b = bounds_for(&w, 20, 3);
        let at = point(&w, b, 1, 0);
        let press = |w: &mut TerminalWidget| {
            w.event(&mut ctx(b, true), &timed(1.0, pointer(Phase::Down, at, MouseButton::Right), at));
        };
        press(&mut w);
        assert_eq!(wanted.get(), 0);
        w.set_right_click_pastes(true);
        press(&mut w);
        assert_eq!(wanted.get(), 1);
        w.feed_str("abc");
        w.select((0, 0), (2, 0));
        press(&mut w);
        assert_eq!(wanted.get(), 1, "it copied");
    }

    #[test]
    fn several_lines_are_asked_about_where_a_shell_would_run_them_at_once() {
        let mut w = TerminalWidget::test_grid(20, 5);
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let kept = asked.clone();
        w.set_on_paste_of_lines(move |text| kept.borrow_mut().push(text.to_owned()));
        let paste = |w: &mut TerminalWidget, text: &str| {
            let mut c = ctx(bounds_for(w, 20, 5), true);
            w.event(&mut c, &event(InputEvent::Paste(text.into()), NONE, Vec2::ZERO));
            w.take_input()
        };
        assert_eq!(paste(&mut w, "a\nb"), b"a\rb", "nobody wants to be asked");
        w.set_asks_before_lines(true);
        assert_eq!(paste(&mut w, "a\nb"), b"");
        assert_eq!(asked.borrow().as_slice(), ["a\nb"]);
        assert_eq!(paste(&mut w, "a\r\n"), b"a\r", "one line with its end");
        w.source_as_mut::<TerminalGrid>().unwrap().modes_mut().bracketed_paste = true;
        assert_eq!(paste(&mut w, "a\nb"), b"\x1b[200~a\rb\x1b[201~", "the shell waits for Enter");
        assert_eq!(asked.borrow().len(), 1);
    }

    #[test]
    fn typing_clears_the_selection() {
        let mut w = TerminalWidget::test_grid(20, 3);
        w.feed_str("abc");
        w.select((0, 0), (2, 0));
        let mut c = ctx(bounds_for(&w, 20, 3), true);
        w.event(
            &mut c,
            &event(InputEvent::Text("x".into()), NONE, Vec2::ZERO),
        );
        assert!(!w.has_selection());
    }

    /* widget: mouse reporting */

    #[test]
    fn a_program_that_asked_for_the_mouse_gets_it_and_shift_keeps_it_for_selection() {
        let mut w = TerminalWidget::test_grid(20, 5);
        {
            let modes = w.source_as_mut::<TerminalGrid>().unwrap().modes_mut();
            modes.mouse = MouseMode::Drags;
            modes.mouse_sgr = true;
        }
        let b = bounds_for(&w, 20, 5);
        let mut c = ctx(b, true);
        let a = point(&w, b, 3, 2);
        w.event(
            &mut c,
            &timed(1.0, pointer(Phase::Down, a, MouseButton::Left), a),
        );
        let d = point(&w, b, 4, 2);
        w.event(
            &mut c,
            &timed(1.1, pointer(Phase::Move, d, MouseButton::Unknown), d),
        );
        w.event(
            &mut c,
            &timed(1.2, pointer(Phase::Up, d, MouseButton::Left), d),
        );
        assert_eq!(w.take_input(), b"\x1b[<0;4;3M\x1b[<32;5;3M\x1b[<0;5;3m");
        assert!(!w.has_selection());

        let shift = Event {
            modifiers: SHIFT,
            ..timed(2.0, pointer(Phase::Down, a, MouseButton::Left), a)
        };
        w.event(&mut c, &shift);
        assert!(w.take_input().is_empty());
        assert!(w.selection.dragging);
    }

    #[test]
    fn x10_release_is_button_three() {
        let mut w = TerminalWidget::test_grid(20, 5);
        w.source_as_mut::<TerminalGrid>().unwrap().modes_mut().mouse = MouseMode::Presses;
        let b = bounds_for(&w, 20, 5);
        let mut c = ctx(b, true);
        let a = point(&w, b, 0, 0);
        w.event(
            &mut c,
            &timed(1.0, pointer(Phase::Down, a, MouseButton::Left), a),
        );
        w.event(
            &mut c,
            &timed(1.1, pointer(Phase::Up, a, MouseButton::Left), a),
        );
        assert_eq!(
            w.take_input(),
            vec![0x1b, b'[', b'M', 32, 33, 33, 0x1b, b'[', b'M', 35, 33, 33]
        );
    }

    /* widget: scroll bar, links, blink */

    #[test]
    fn dragging_the_scroll_bar_scrolls() {
        let mut w = filled(20, 5, 30);
        let b = bounds_for(&w, 20, 5);
        let (track, _) = w.scroll_bar(b).expect("scrollback gives a bar");
        let mut c = ctx(b, true);
        let top = Vec2::new(track.x + 2.0, track.y);
        w.event(
            &mut c,
            &timed(1.0, pointer(Phase::Down, top, MouseButton::Left), top),
        );
        assert_eq!(w.scrolled(), w.source().scrollback_len());
        let bottom = Vec2::new(track.x + 2.0, track.bottom());
        w.event(
            &mut c,
            &timed(
                1.1,
                pointer(Phase::Move, bottom, MouseButton::Unknown),
                bottom,
            ),
        );
        assert_eq!(w.scrolled(), 0);
        w.event(
            &mut c,
            &timed(1.2, pointer(Phase::Up, bottom, MouseButton::Left), bottom),
        );
        assert!(!w.has_selection());
        // The alternate screen has no scrollback to show
        w.source_as_mut::<TerminalGrid>()
            .unwrap()
            .modes_mut()
            .alternate_screen = true;
        assert!(w.scroll_bar(b).is_none());
    }

    struct Linked(TerminalGrid);

    impl TerminalSource for Linked {
        fn columns(&self) -> usize {
            self.0.columns()
        }
        fn rows(&self) -> usize {
            self.0.rows()
        }
        fn scrollback_len(&self) -> usize {
            self.0.scrollback_len()
        }
        fn row(&self, i: usize) -> Option<Cow<'_, TermRow>> {
            self.0.row(i)
        }
        fn cursor(&self) -> TermCursor {
            self.0.cursor()
        }
        fn modes(&self) -> TermModes {
            self.0.modes()
        }
        fn resize(&mut self, c: usize, r: usize) {
            self.0.resize(c, r)
        }
        fn feed(&mut self, b: &[u8]) {
            self.0.feed(b)
        }
        fn link_url(&self, id: u16) -> Option<String> {
            (id == 7).then(|| "https://example.test".to_owned())
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
        fn as_any_mut(&mut self) -> &mut dyn Any {
            self
        }
    }

    #[test]
    fn primary_click_on_a_link_emits_its_target() {
        let mut inner = TerminalGrid::new(20, 3);
        inner.set_style(TermStyle {
            link: 7,
            ..TermStyle::default()
        });
        inner.print("site");
        inner.set_style(TermStyle::default());
        inner.print(" plain");
        let mut w = TerminalWidget::with_source(Box::new(Linked(inner)));
        let b = bounds_for(&w, 20, 3);
        let mut c = ctx(b, true);
        let at = point(&w, b, 2, 0);
        let primary = Modifiers {
            control: !cfg!(target_os = "macos"),
            super_key: cfg!(target_os = "macos"),
            ..NONE
        };
        let ev = Event {
            modifiers: primary,
            ..timed(1.0, pointer(Phase::Down, at, MouseButton::Left), at)
        };
        w.event(&mut c, &ev);
        assert_eq!(
            c.take_actions(),
            vec![Action::Custom(format!(
                "{ACTION_LINK_PREFIX}https://example.test"
            ))]
        );
        assert!(!w.selection.dragging);
        // Hovering with the modifier marks the span, away from it clears
        let hover = Event {
            modifiers: primary,
            ..timed(1.1, pointer(Phase::Move, at, MouseButton::Unknown), at)
        };
        w.event(&mut c, &hover);
        let span = w.hover_link.expect("link hovered");
        assert_eq!((span.from, span.to), (0, 4));
        let away = point(&w, b, 10, 0);
        let hover = Event {
            modifiers: primary,
            ..timed(1.2, pointer(Phase::Move, away, MouseButton::Unknown), away)
        };
        w.event(&mut c, &hover);
        assert!(w.hover_link.is_none());
    }

    #[test]
    fn the_cursor_blinks_while_focused_and_stays_lit_otherwise() {
        let mut w = TerminalWidget::test_grid(20, 3);
        let b = bounds_for(&w, 20, 3);
        let mut c = ctx(b, true);
        w.tick(&mut c, 0.0);
        assert!(w.cursor_lit());
        w.tick(&mut c, 0.6);
        assert!(!w.cursor_lit());
        assert!(c.redraw_after_seconds().is_some());
        w.tick(&mut c, 0.5);
        assert!(w.cursor_lit());
        // Typing lights it again at once
        w.tick(&mut c, 0.6);
        assert!(!w.cursor_lit());
        key(&mut w, &mut c, Key::Enter, NONE);
        assert!(w.cursor_lit());
        // Not focused, steady, or a steady shape: always lit
        w.tick(&mut c, 0.6);
        let mut unfocused = ctx(b, false);
        w.tick(&mut unfocused, 0.0);
        assert!(w.cursor_lit());
        w.tick(&mut c, 0.6);
        w.source_as_mut::<TerminalGrid>()
            .unwrap()
            .cursor_mut()
            .blinking = false;
        assert!(w.cursor_lit());
        w.source_as_mut::<TerminalGrid>()
            .unwrap()
            .cursor_mut()
            .blinking = true;
        w.set_cursor_blink(false);
        assert!(w.cursor_lit());
    }

    #[test]
    fn the_cursor_glides_to_its_cell() {
        let mut w = TerminalWidget::test_grid(20, 3);
        let b = bounds_for(&w, 20, 3);
        let mut c = ctx(b, true);
        w.tick(&mut c, 0.016);
        assert_eq!(w.cursor_at, Some(Vec2::ZERO));
        w.feed_str("0123456789");
        w.tick(&mut c, 0.016);
        let mid = w.cursor_at.unwrap();
        assert!(mid.x > 0.0 && mid.x < 10.0, "{mid:?}");
        for _ in 0..200 {
            w.tick(&mut c, 0.016);
        }
        assert_eq!(w.cursor_at, Some(Vec2::new(10.0, 0.0)));
        w.set_cursor_glide(0.0);
        w.feed_str("ab");
        w.tick(&mut c, 0.016);
        w.tick(&mut c, 0.016);
        assert_eq!(w.cursor_at, Some(Vec2::new(12.0, 0.0)));
    }

    #[test]
    fn terminal_answers_go_to_the_input_sink() {
        struct Asks(TerminalGrid, bool);
        impl TerminalSource for Asks {
            fn columns(&self) -> usize {
                self.0.columns()
            }
            fn rows(&self) -> usize {
                self.0.rows()
            }
            fn scrollback_len(&self) -> usize {
                0
            }
            fn row(&self, i: usize) -> Option<Cow<'_, TermRow>> {
                self.0.row(i)
            }
            fn cursor(&self) -> TermCursor {
                self.0.cursor()
            }
            fn modes(&self) -> TermModes {
                self.0.modes()
            }
            fn resize(&mut self, c: usize, r: usize) {
                self.0.resize(c, r)
            }
            fn feed(&mut self, _: &[u8]) {
                self.1 = true
            }
            fn take_responses(&mut self) -> Vec<u8> {
                if std::mem::take(&mut self.1) {
                    b"\x1b[0n".to_vec()
                } else {
                    Vec::new()
                }
            }
            fn as_any(&self) -> &dyn Any {
                self
            }
            fn as_any_mut(&mut self) -> &mut dyn Any {
                self
            }
        }
        let mut w = TerminalWidget::with_source(Box::new(Asks(TerminalGrid::new(10, 2), false)));
        w.feed(b"\x1b[5n");
        assert_eq!(w.take_input(), b"\x1b[0n");
        assert!(w.take_input().is_empty());
    }

    /* painting */

    fn paint(w: &TerminalWidget, b: Rect, theme: &Theme, focused: bool) -> Canvas {
        let mut canvas = Canvas::new();
        let font = Font::inter();
        let mut ctx = Paint {
            canvas: &mut canvas,
            font: &font,
            theme,
            bounds: b,
            viewport: b,
            scale: 1.0,
            focused,
            hovered: false,
            pressed: false,
            enabled: true,
        };
        w.paint(&mut ctx);
        canvas
    }

    fn quiet(columns: usize, rows: usize) -> TerminalWidget {
        let mut w = TerminalWidget::test_grid(columns, rows);
        w.set_cursor_glide(0.0);
        w.source_as_mut::<TerminalGrid>()
            .unwrap()
            .cursor_mut()
            .visible = false;
        w
    }

    #[test]
    fn an_empty_pane_is_one_background() {
        let w = quiet(10, 3);
        let b = bounds_for(&w, 10, 3);
        assert_eq!(paint(&w, b, &Theme::dark(), true).len(), 1);
        assert!(paint(&w, Rect::new(0.0, 0.0, 0.0, 0.0), &Theme::dark(), true).is_empty());
    }

    #[test]
    fn text_backgrounds_and_decorations_add_quads() {
        let theme = Theme::dark();
        let w = quiet(10, 3);
        let b = bounds_for(&w, 10, 3);
        let base = paint(&w, b, &theme, true).len();

        let mut text = quiet(10, 3);
        text.feed_str("hi there");
        let plain = paint(&text, b, &theme, true).len();
        assert!(plain > base, "glyphs are quads: {plain} vs {base}");

        let mut colored = quiet(10, 3);
        colored.feed_str("\x1b[41mhi there");
        assert_eq!(
            paint(&colored, b, &theme, true).len(),
            plain + 1,
            "one background run"
        );

        let mut underlined = quiet(10, 3);
        underlined.feed_str("\x1b[4mhi there");
        assert_eq!(paint(&underlined, b, &theme, true).len(), plain + 1);

        let mut struck = quiet(10, 3);
        struck.feed_str("\x1b[4;9mhi there");
        assert_eq!(paint(&struck, b, &theme, true).len(), plain + 2);

        let mut hidden = quiet(10, 3);
        hidden.feed_str("\x1b[8mhi there");
        assert_eq!(paint(&hidden, b, &theme, true).len(), base);

        let mut bold = quiet(10, 3);
        bold.feed_str("\x1b[1mhi there");
        assert!(
            paint(&bold, b, &theme, true).len() > plain,
            "bold strikes twice"
        );

        let mut selected = quiet(10, 3);
        selected.feed_str("hi there");
        selected.select((0, 0), (3, 0));
        assert_eq!(paint(&selected, b, &theme, true).len(), plain + 1);
    }

    #[test]
    fn inverse_swaps_ink_and_ground_and_reverse_video_flips_the_pane() {
        let w = quiet(10, 3);
        let palette = TerminalPalette::default();
        let plain = TermStyle::default();
        assert_eq!(
            w.colors(&plain, &palette, false),
            (palette.foreground, palette.background)
        );
        let inverse = TermStyle {
            attrs: TermAttrs::INVERSE,
            ..plain
        };
        assert_eq!(
            w.colors(&inverse, &palette, false),
            (palette.background, palette.foreground)
        );
        assert_eq!(
            w.colors(&plain, &palette, true),
            (palette.background, palette.foreground)
        );
        assert_eq!(
            w.colors(&inverse, &palette, true),
            (palette.foreground, palette.background)
        );
        let dim = TermStyle {
            attrs: TermAttrs::DIM,
            ..plain
        };
        assert_ne!(w.colors(&dim, &palette, false).0, palette.foreground);
        let blue = TermStyle {
            fg: TermColor::Indexed(4),
            bg: TermColor::Indexed(2),
            attrs: TermAttrs::INVERSE,
            ..plain
        };
        assert_eq!(
            w.colors(&blue, &palette, false),
            (palette.ansi[2], palette.ansi[4])
        );

        let mut rev = quiet(10, 3);
        rev.source_as_mut::<TerminalGrid>()
            .unwrap()
            .modes_mut()
            .reverse_video = true;
        let b = bounds_for(&rev, 10, 3);
        assert_eq!(paint(&rev, b, &Theme::dark(), true).len(), 1);
    }

    #[test]
    fn cursor_shapes_focus_and_scroll_change_what_is_drawn() {
        let theme = Theme::dark();
        let mut w = TerminalWidget::test_grid(10, 3);
        w.set_cursor_glide(0.0);
        let b = bounds_for(&w, 10, 3);
        let base = paint(&w, b, &theme, true).len();
        // The cursor is a block when focused, a one-quad outline when not
        let hidden = {
            let mut h = quiet(10, 3);
            h.set_cursor_glide(0.0);
            paint(&h, b, &theme, true).len()
        };
        assert_eq!(base, hidden + 1);
        let unfocused = paint(&w, b, &theme, false).len();
        assert!(unfocused >= hidden + 1);
        w.source_as_mut::<TerminalGrid>()
            .unwrap()
            .cursor_mut()
            .shape = CursorShape::Bar;
        assert_eq!(paint(&w, b, &theme, true).len(), hidden + 1);
        w.source_as_mut::<TerminalGrid>()
            .unwrap()
            .cursor_mut()
            .shape = CursorShape::Underline;
        assert_eq!(paint(&w, b, &theme, true).len(), hidden + 1);
        // Off in the blink's dark half, and not drawn at all when scrolled into the history
        w.blink = BLINK + 0.1;
        assert_eq!(paint(&w, b, &theme, true).len(), hidden);
        w.blink = 0.0;
        let mut h = filled(10, 3, 12);
        h.set_cursor_glide(0.0);
        let b = bounds_for(&h, 10, 3);
        let at_bottom = paint(&h, b, &theme, true).len();
        h.scroll_by(5);
        let scrolled = paint(&h, b, &theme, true).len();
        assert_ne!(at_bottom, scrolled);
    }

    #[test]
    fn scroll_bar_paints_only_with_history() {
        let theme = Theme::dark();
        let mut w = quiet(10, 3);
        let b = bounds_for(&w, 10, 3);
        let without = paint(&w, b, &theme, true).len();
        assert!(w.scroll_bar(b).is_none());
        for _ in 0..10 {
            w.feed_str("\r\n");
        }
        // Only a thumb, no track under it, as every scroll bar has it.
        assert_eq!(paint(&w, b, &theme, true).len(), without + 1);
        let (track, thumb) = w.scroll_bar(b).unwrap();
        assert!(thumb.y >= track.y && thumb.bottom() <= track.bottom() + 0.01);
        // At the bottom the thumb is at the bottom, scrolled to the top it is at the top
        assert!((thumb.bottom() - track.bottom()).abs() < 0.01);
        w.scroll_to_top();
        let (track, thumb) = w.scroll_bar(b).unwrap();
        assert!((thumb.y - track.y).abs() < 0.01);
    }

    #[test]
    fn works_in_a_ui_as_a_widget_object() {
        fn takes(_: &dyn Widget) {}
        takes(&TerminalWidget::test_grid(10, 3));
        fn is_any<T: Any>() {}
        is_any::<TerminalWidget>();
    }
}
