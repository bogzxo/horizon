//! What the pane does because it knows the shell: the overlays of the C# `TerminalView`.
//!
//! Find with every match lit and stepping between them, the commands of the scrollback as blocks
//! with a gutter mark coloured by how they ended, ghost text after the typed line, the completion
//! list under the word being typed, the "this is a secret" test, the bar of a program that ended
//! and stayed, hyperlinks in the text, the shell's caret moved to a click, and what a screen reader
//! or an input method needs of the caret and the scroll position.

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_input::{Key, Modifiers};

use super::{BLINK, CommandBlock, EventCtx, LinkSpan, TerminalPalette, TerminalWidget};
use crate::theme::{composite, towards};

/// Most completions the list shows at once.
const VISIBLE_COMPLETION_ROWS: usize = 10;
/// Widest note beside a completion, in cells.
const MOST_NOTE_CELLS: usize = 44;
/// Most matches a find collects.
const MOST_MATCHES: usize = 100_000;

/* ------------------------------------------------------------------------------------------------
 * Public types
 * ---------------------------------------------------------------------------------------------- */

/// What a completion is, for its icon and colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuggestionKind {
    Command,
    Subcommand,
    Flag,
    Value,
    Directory,
    Path,
    EnvironmentVariable,
    History,
}

/// One thing a word could be finished as: the whole of it, whether it is a folder (it gets its
/// separator on), whether it is a command, and a bit of help shown dim beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalCompletion {
    pub text: String,
    pub folder: bool,
    pub command: bool,
    pub note: Option<String>,
    pub kind: Option<SuggestionKind>,
}

impl TerminalCompletion {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            folder: false,
            command: false,
            note: None,
            kind: None,
        }
    }

    #[must_use]
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    #[must_use]
    pub fn with_kind(mut self, kind: SuggestionKind) -> Self {
        self.kind = Some(kind);
        self
    }

    #[must_use]
    pub fn folder(mut self) -> Self {
        self.folder = true;
        self
    }

    #[must_use]
    pub fn command(mut self) -> Self {
        self.command = true;
        self
    }

    /// The kind the popup styles it with.
    #[must_use]
    pub fn effective_kind(&self) -> SuggestionKind {
        if let Some(kind) = self.kind {
            kind
        } else if self.folder {
            SuggestionKind::Directory
        } else if self.command {
            SuggestionKind::Command
        } else if self.text.starts_with('-') {
            SuggestionKind::Flag
        } else {
            SuggestionKind::Path
        }
    }
}

/// What could finish the word being typed at a prompt, for the list shown under it.
pub trait TerminalCompleter {
    /// What fits the word that ends `line`, best first, and the character index where that word
    /// starts. Empty when nothing does or the word isn't one to finish. `folder` is the shell's
    /// working directory when it said one.
    fn complete(&mut self, line: &str, folder: Option<&str>) -> (Vec<TerminalCompletion>, usize);

    /// Goes up when the completer learned something that would change a list (a tool's help came
    /// in), and the list is worked out again.
    fn version(&self) -> u64 {
        0
    }
}

/// One place a find matched, on a row of the whole (scrollback and grid), in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FindMatch {
    pub row: usize,
    pub column: usize,
    pub length: usize,
}

/// What a screen reader or an input method needs to know of the pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessibleState {
    pub title: String,
    /// The text of the visible rows, trailing blanks off, one row to a line.
    pub text: String,
    /// The caret as a cell of the view.
    pub caret_row: usize,
    pub caret_column: usize,
    /// The caret as a character offset into `text`.
    pub caret_offset: usize,
    pub caret_visible: bool,
    /// Rows scrolled up from the bottom, and the most there is to scroll.
    pub scroll_offset: usize,
    pub scroll_max: usize,
    pub view_rows: usize,
    pub total_rows: usize,
    pub selection: Option<String>,
    /// The code the program ended with while the pane stays ended.
    pub ended_with: Option<i32>,
    /// How many places a find found, and which of them is stepped to.
    pub find_count: usize,
    pub find_at: Option<usize>,
}

/// The line typed at a prompt, read off the screen from the end of the prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TypedLine {
    pub row: usize,
    pub column: usize,
    /// Cells it takes, the blanks at its end off.
    pub len: usize,
    pub text: String,
    pub stride: usize,
    /// The cells (counted from the line's start) a wide character goes on into, which have no character of their own.
    pub continuations: Vec<usize>,
}

type Signature = (String, usize, usize, u64);

pub(super) struct Overlays {
    pub on_output: Option<Box<dyn FnMut(&[u8])>>,
    pub on_title: Option<Box<dyn FnMut(&str)>>,
    pub last_title: String,
    pub copy_on_select: bool,
    pub dirty: bool,

    pub find_text: String,
    pub find_matches: Vec<FindMatch>,
    pub find_at: Option<usize>,
    pub find_limited: bool,
    pub find_open: bool,
    pub find_rows: usize,
    pub find_timer: f32,

    pub jumped_to: Option<usize>,
    pub jumped_timer: f32,

    pub line: Option<TypedLine>,
    pub line_colour: super::line::LineColour,

    pub ghost: Option<String>,
    pub ghost_for: Option<String>,
    pub on_ghost_accepted: Option<Box<dyn FnMut(&str)>>,

    pub completer: Option<Box<dyn TerminalCompleter>>,
    pub completions: Vec<TerminalCompletion>,
    pub chosen: usize,
    pub scroll: usize,
    pub word_start: usize,
    pub word: String,
    pub want: bool,
    pub completed: Option<Signature>,

    pub ended: Option<(i32, String)>,
    pub ended_words: Option<Box<dyn Fn(i32) -> String>>,
    pub restart_hint: String,
    pub show_ended: bool,
    pub on_restart: Option<Box<dyn FnMut()>>,
}

impl Default for Overlays {
    fn default() -> Self {
        Self {
            on_output: None,
            on_title: None,
            last_title: String::new(),
            copy_on_select: false,
            dirty: false,
            find_text: String::new(),
            find_matches: Vec::new(),
            find_at: None,
            find_limited: false,
            find_open: false,
            find_rows: 0,
            find_timer: 0.0,
            jumped_to: None,
            jumped_timer: 0.0,
            line: None,
            line_colour: super::line::LineColour::default(),
            ghost: None,
            ghost_for: None,
            on_ghost_accepted: None,
            completer: None,
            completions: Vec::new(),
            chosen: 0,
            scroll: 0,
            word_start: 0,
            word: String::new(),
            want: false,
            completed: None,
            ended: None,
            ended_words: None,
            restart_hint: "Press Enter to restart".to_owned(),
            show_ended: true,
            on_restart: None,
        }
    }
}

/* ------------------------------------------------------------------------------------------------
 * Secrets
 * ---------------------------------------------------------------------------------------------- */

/// Whether the text before the cursor, with what was typed taken off its end where it is there, is
/// a prompt for a secret ("[sudo] password for bob:", "Enter passphrase for key", "PIN:"). The row
/// of a normal command is the shell's prompt and the command, which has to end in the typed text to
/// be left alone, so `git log --grep=password:` is a command and `Password:` is not.
#[must_use]
pub fn is_secret_prompt(before_cursor: &str, typed: &str) -> bool {
    const LONGEST_PROMPT: usize = 120;
    let text = before_cursor.trim_end();
    if !typed.trim_end().is_empty() && text.ends_with(typed.trim_end()) {
        return false;
    }
    let chars: Vec<char> = text.chars().collect();
    let text: String = chars[chars.len().saturating_sub(LONGEST_PROMPT)..]
        .iter()
        .collect();
    // What is drawn in place of the typed characters (stars, dots) is left off the end
    let text = text.trim_end_matches(['*', '•', '●', '·', ' ', '\t']);
    let Some(last) = text.chars().last() else {
        return false;
    };
    if matches!(last, '$' | '#' | '%' | '>') || !matches!(last, ':' | '?' | ']') {
        return false;
    }
    // The words of a prompt are in its last segment, after a shell prompt's "$ " or "> "
    let cut = ["$ ", "# ", "% ", "> "]
        .iter()
        .filter_map(|mark| text.rfind(mark).map(|at| at + mark.len()))
        .max();
    let segment = match cut {
        Some(cut) => &text[cut..],
        None => text,
    };
    let segment: Vec<char> = segment.chars().collect();
    let segment: String = segment[segment.len().saturating_sub(90)..]
        .iter()
        .collect::<String>()
        .to_lowercase();
    secret_words(&segment)
}

fn secret_words(text: &str) -> bool {
    const PHRASES: [&str; 20] = [
        "password",
        "passphrase",
        "passcode",
        "passwd",
        "one-time code",
        "one time code",
        "one-time password",
        "one time password",
        "verification code",
        "security code",
        "2fa",
        "mfa code",
        "api key",
        "api_key",
        "api-key",
        "apikey",
        "access token",
        "auth token",
        "authentication token",
        "private key",
    ];
    if PHRASES.iter().any(|phrase| text.contains(phrase)) || text.contains("credential") {
        return true;
    }
    ["pin", "secret", "otp"]
        .iter()
        .any(|word| contains_word(text, word))
}

fn contains_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

/// Whether what was typed was echoed: the row the cursor is on has it. Nothing typed is trivially
/// echoed. A program that echoes nothing (sudo, ssh) leaves the row as it was.
#[must_use]
pub fn was_echoed(typed: &str, row_before_cursor: &str) -> bool {
    let typed = typed.trim();
    typed.is_empty() || row_before_cursor.contains(typed)
}

/// Whether a line about to be run was typed at a secret prompt: its keys weren't echoed back, or
/// the prompt asked for a secret.
#[must_use]
pub fn is_secret(typed: &str, row_before_cursor: &str) -> bool {
    !typed.trim().is_empty()
        && (!was_echoed(typed, row_before_cursor) || is_secret_prompt(row_before_cursor, typed))
}

/// What may be shown and typed from a suggestion: line ends become a space, every other control
/// character (below space, DEL, the C1 range) is dropped, and text with an escape in it is no
/// suggestion at all, since it goes to the program as keys. `None` when nothing is left.
#[must_use]
pub fn clean_ghost(text: Option<&str>) -> Option<String> {
    let text = text.filter(|t| !t.is_empty())?;
    let mut clean = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' || ('\u{80}'..='\u{9f}').contains(&c) {
            return None;
        }
        if c == '\r' || c == '\n' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            clean.push(' ');
        } else if c >= ' ' && c != '\u{7f}' {
            clean.push(c);
        }
    }
    let clean = clean.trim_end().to_owned();
    (!clean.is_empty()).then_some(clean)
}

/* ------------------------------------------------------------------------------------------------
 * The widget's side
 * ---------------------------------------------------------------------------------------------- */

impl TerminalWidget {
    /* Callbacks */

    /// Called with every byte string the program wrote, before the screen has read it.
    pub fn set_on_output(&mut self, callback: impl FnMut(&[u8]) + 'static) {
        self.overlays.on_output = Some(Box::new(callback));
    }

    /// Called with the new title when the program sets one.
    pub fn set_on_title(&mut self, callback: impl FnMut(&str) + 'static) {
        self.overlays.on_title = Some(Box::new(callback));
    }

    /// Whether a selection is copied the moment it is made, as on Linux terminals.
    pub fn set_copy_on_select(&mut self, copy: bool) {
        self.overlays.copy_on_select = copy;
    }

    pub(super) fn notify_output(&mut self, bytes: &[u8]) {
        if let Some(callback) = &mut self.overlays.on_output {
            callback(bytes);
        }
    }

    /* Blocks */

    /// The commands of the scrollback, the oldest first (empty until the shell says its marks).
    #[must_use]
    pub fn blocks(&self) -> Vec<CommandBlock> {
        self.source.blocks()
    }

    /// The last block whose command has run, the one before the prompt being typed at.
    #[must_use]
    pub fn last_run(&self) -> Option<CommandBlock> {
        let blocks = self.source.blocks();
        let count = blocks.len();
        blocks
            .into_iter()
            .enumerate()
            .rev()
            .find(|(i, block)| block.output_row.is_some() || i + 1 < count)
            .map(|(_, block)| block)
    }

    /// The scrollback scrolled so a row of the whole is at the top, as far as there is scrollback.
    pub fn scroll_to_row(&mut self, row: usize) {
        let history = self.source.scrollback_len();
        self.scrolled = history.saturating_sub(row).min(history);
    }

    /// The top of the scrollback, or the bottom where the shell is.
    pub fn scroll_to_end(&mut self, top: bool) {
        if top {
            self.scroll_to_row(0);
        } else {
            self.scroll_to_bottom();
        }
    }

    /// The matches of a find and the marker of a jump moved up with the rows the history's limit dropped, the ones in
    /// those rows gone.
    pub(super) fn drop_overlay_rows(&mut self, cut: usize) {
        let overlays = &mut self.overlays;
        let gone = overlays.find_matches.partition_point(|m| m.row < cut);
        if gone > 0 {
            overlays.find_matches.drain(..gone);
            overlays.find_at = overlays.find_at.and_then(|at| at.checked_sub(gone));
        }
        for found in &mut overlays.find_matches {
            found.row -= cut;
        }
        overlays.jumped_to = overlays.jumped_to.and_then(|row| row.checked_sub(cut));
        if let Some(line) = &mut overlays.line {
            line.row = line.row.saturating_sub(cut);
        }
    }

    /// The prompt before (`-1`) or after (`1`) the top of the view brought to the top, false when
    /// there is none that way.
    pub fn jump_to_command(&mut self, direction: i32) -> bool {
        let top = self.view_top();
        let blocks = self.source.blocks();
        let found = if direction < 0 {
            blocks.iter().rev().find(|b| b.prompt_row < top)
        } else {
            blocks.iter().find(|b| b.prompt_row > top)
        };
        match found {
            Some(block) => {
                let row = block.prompt_row;
                self.scroll_to_row(row);
                self.overlays.jumped_to = Some(row);
                self.overlays.jumped_timer = 1.5;
                self.overlays.dirty = true;
                true
            }
            None => {
                if direction > 0 {
                    self.scroll_to_end(false);
                }
                false
            }
        }
    }

    /// The whole of a block selected, its prompt to its last row.
    pub fn select_block(&mut self, block: &CommandBlock) {
        let last = self.source.columns().saturating_sub(1);
        self.select(
            (0, block.prompt_row),
            (last, block.end_row.max(block.prompt_row)),
        );
    }

    /// A block's output selected, false for one that wrote nothing.
    pub fn select_output(&mut self, block: &CommandBlock) -> bool {
        let Some(output) = block.output_row else {
            return false;
        };
        if output > block.end_row {
            return false;
        }
        let last = self.source.columns().saturating_sub(1);
        self.select((0, output), (last, block.end_row));
        self.scroll_to_row(block.prompt_row.min(self.source.scrollback_len()));
        true
    }

    fn block_at(&self, row: usize) -> Option<CommandBlock> {
        self.source
            .blocks()
            .into_iter()
            .find(|b| b.prompt_row <= row && row <= b.end_row.max(b.prompt_row))
    }

    /// A press in the gutter selects the block there whole. False for a press anywhere else.
    pub(super) fn gutter_pressed(&mut self, bounds: Rect, point: Vec2) -> bool {
        if !self.source.marks_seen() || point.x > self.origin(bounds).x {
            return false;
        }
        let (_, row) = self.cell_at(bounds, point);
        match self.block_at(self.abs_row(row)) {
            Some(block) => {
                self.select_block(&block);
                true
            }
            None => false,
        }
    }

    /* Find */

    /// Looks for a text in all of it, case aside, every match lit, the one nearest the bottom
    /// stepped to. How many there are.
    pub fn find(&mut self, text: &str) -> usize {
        self.overlays.find_text = text.to_owned();
        self.run_find();
        if let Some(last) = self.overlays.find_matches.len().checked_sub(1) {
            self.step_find_to(last);
        }
        self.overlays.dirty = true;
        self.overlays.find_matches.len()
    }

    /// The match after (`1`) or before (`-1`) the one stepped to, round the ends, false when none.
    pub fn find_next(&mut self, direction: i32) -> bool {
        let count = self.overlays.find_matches.len();
        if count == 0 {
            return false;
        }
        let at = self.overlays.find_at.unwrap_or(0) as i64;
        let next = (at + i64::from(direction)).rem_euclid(count as i64) as usize;
        self.step_find_to(next);
        self.overlays.dirty = true;
        true
    }

    /// The matches let go of.
    pub fn clear_find(&mut self) {
        self.overlays.find_text.clear();
        self.overlays.find_matches.clear();
        self.overlays.find_at = None;
        self.overlays.find_limited = false;
        self.overlays.dirty = true;
    }

    /// What was looked for last.
    #[must_use]
    pub fn finding(&self) -> &str {
        &self.overlays.find_text
    }

    /// How many places what was looked for is, and which of them is the one stepped to.
    #[must_use]
    pub fn found(&self) -> (usize, Option<usize>) {
        (self.overlays.find_matches.len(), self.overlays.find_at)
    }

    #[must_use]
    pub fn find_matches(&self) -> &[FindMatch] {
        &self.overlays.find_matches
    }

    /// Whether the find stopped at its limit of matches.
    #[must_use]
    pub fn find_limited(&self) -> bool {
        self.overlays.find_limited
    }

    /// Opens the find bar: typing edits the query, Enter and the arrows step, Escape closes it.
    pub fn begin_find(&mut self) {
        self.overlays.find_open = true;
        self.overlays.dirty = true;
    }

    /// Closes the find bar and lets go of the matches.
    pub fn close_find(&mut self) {
        self.overlays.find_open = false;
        self.clear_find();
    }

    #[must_use]
    pub fn find_bar_open(&self) -> bool {
        self.overlays.find_open
    }

    fn run_find(&mut self) {
        let query: Vec<char> = self.overlays.find_text.chars().map(lower).collect();
        let mut matches = Vec::new();
        let mut limited = false;
        let total = self.source.scrollback_len() + self.source.rows();
        if !query.is_empty() {
            let mut cells: Vec<(char, usize)> = Vec::new();
            'rows: for y in 0..total {
                let Some(row) = self.source.row(y) else { break };
                cells.clear();
                for (column, cell) in row.cells.iter().enumerate() {
                    if !cell.is_continuation() {
                        cells.push((lower(cell.ch), column));
                    }
                }
                if cells.len() < query.len() {
                    continue;
                }
                for start in 0..=cells.len() - query.len() {
                    if cells[start..start + query.len()]
                        .iter()
                        .zip(&query)
                        .all(|((c, _), q)| c == q)
                    {
                        if matches.len() >= MOST_MATCHES {
                            limited = true;
                            break 'rows;
                        }
                        let column = cells[start].1;
                        let end = cells
                            .get(start + query.len())
                            .map_or(row.len(), |(_, column)| *column);
                        matches.push(FindMatch {
                            row: y,
                            column,
                            length: (end - column).max(1),
                        });
                    }
                }
            }
        }
        self.overlays.find_matches = matches;
        self.overlays.find_limited = limited;
        self.overlays.find_at = None;
        self.overlays.find_rows = total;
    }

    fn step_find_to(&mut self, index: usize) {
        let Some(found) = self.overlays.find_matches.get(index).copied() else {
            return;
        };
        self.overlays.find_at = Some(index);
        self.select(
            (found.column, found.row),
            (found.column + found.length - 1, found.row),
        );
        // A match inside a folded block opens it
        self.reveal_row(found.row);
        // In sight, a few rows under the top
        if self
            .display_row_of(found.row)
            .is_none_or(|row| row >= self.source.rows())
        {
            self.scroll_to_row(found.row.saturating_sub(self.source.rows() / 3));
        }
    }

    fn find_key(&mut self, ctx: &mut EventCtx, key: Key, mods: Modifiers) -> bool {
        // Copy still copies what the match selected
        if key == Key::C && (mods.control || mods.primary()) {
            return false;
        }
        match key {
            Key::Escape => self.close_find(),
            Key::Enter | Key::KeypadEnter => {
                if self.overlays.find_matches.is_empty() {
                    self.find(&self.overlays.find_text.clone());
                } else {
                    self.find_next(if mods.shift { -1 } else { 1 });
                }
            }
            Key::Down => {
                self.find_next(1);
            }
            Key::Up => {
                self.find_next(-1);
            }
            Key::Backspace => {
                let mut text = self.overlays.find_text.clone();
                text.pop();
                self.find(&text);
            }
            _ => {}
        }
        ctx.consume();
        ctx.redraw();
        true
    }

    /// Text typed while the find bar is open edits the query. True when it took it.
    pub(super) fn overlay_text(&mut self, ctx: &mut EventCtx, text: &str) -> bool {
        if !self.overlays.find_open {
            return false;
        }
        let mut query = self.overlays.find_text.clone();
        query.extend(text.chars().filter(|c| *c >= ' ' && *c != '\u{7f}'));
        self.find(&query);
        ctx.consume();
        ctx.redraw();
        true
    }

    /* Keys */

    /// The keys the overlays take before the program sees them. True when one did.
    pub(super) fn overlay_key(&mut self, ctx: &mut EventCtx, key: Key, mods: Modifiers) -> bool {
        let plain = !mods.control && !mods.alt && !mods.shift && !mods.super_key;
        if self.overlays.find_open {
            return self.find_key(ctx, key, mods);
        }
        if key == Key::F && mods.control && mods.shift && !mods.alt {
            self.begin_find();
            ctx.consume();
            ctx.redraw();
            return true;
        }
        let handled = self.completion_key(key, mods)
            || self.ghost_key(key, plain)
            || self.restart_key(key, plain)
            || self.scroll_key(key, mods);
        if handled {
            ctx.consume();
            ctx.redraw();
        }
        handled
    }

    fn scroll_key(&mut self, key: Key, mods: Modifiers) -> bool {
        if mods.alt || mods.super_key || self.source.modes().alternate_screen {
            return false;
        }
        match key {
            Key::Home if mods.shift && !mods.control => self.scroll_to_top(),
            Key::End if mods.shift && !mods.control => self.scroll_to_bottom(),
            Key::Up if mods.shift && mods.control => self.scroll_by(1),
            Key::Down if mods.shift && mods.control => self.scroll_by(-1),
            _ => return false,
        }
        true
    }

    /* Moving the shell's caret to a click */

    /// The shell's caret moved to a column of the row it is on, by as many left or right arrows as
    /// it is away, which is what alt and a click do at a prompt. False for a click on another row
    /// or a program that has the whole screen.
    pub fn move_caret_to(&mut self, column: usize, row_of_grid: usize) -> bool {
        let cursor = self.source.cursor();
        let modes = self.source.modes();
        if modes.alternate_screen || row_of_grid != cursor.y || self.scrolled() != 0 {
            return false;
        }
        let target = column.min(self.source.columns().saturating_sub(1));
        let by = target as isize - cursor.x as isize;
        if by == 0 {
            return true;
        }
        let arrow = match (by > 0, modes.application_cursor_keys) {
            (true, true) => "\u{1b}OC",
            (true, false) => "\u{1b}[C",
            (false, true) => "\u{1b}OD",
            (false, false) => "\u{1b}[D",
        };
        let keys = arrow.repeat(by.unsigned_abs());
        self.send(keys.as_bytes());
        true
    }

    /* Links in the text */

    /// The hyperlink at a cell of the whole: one the program marked (OSC 8) or a file or URL in the
    /// text, with its span on the row and where it goes.
    pub(super) fn link_target_at(
        &self,
        column: usize,
        row_abs: usize,
    ) -> Option<(LinkSpan, horizon_terminal::problems::links::TerminalLink)> {
        use horizon_terminal::problems::links::{self, TerminalLink};
        let url_target = |span: LinkSpan, target: String| {
            (
                span,
                TerminalLink {
                    target,
                    from: span.from,
                    to: span.to,
                    file: None,
                    line: 0,
                    column: 0,
                },
            )
        };
        if let Some((span, id)) = self.link_span(column, row_abs)
            && let Some(url) = self.source.link_url(id)
        {
            return Some(url_target(span, url));
        }
        let row = self.source.row(row_abs)?;
        if column >= row.len() {
            return None;
        }
        // The matcher uses character indices. Map both ends back to cells,
        // accounting for wide glyphs and combining marks earlier in the row.
        let cells: Vec<_> = row
            .cells
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.is_continuation())
            .flat_map(|(col, c)| {
                std::iter::once(c.ch)
                    .chain(c.combining.chars())
                    .map(move |ch| (ch, col))
            })
            .collect();
        let at = cells
            .partition_point(|(_, c)| *c <= column)
            .checked_sub(1)?;
        let stop = |c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\'' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}'
                )
        };
        // Back to where the word starts, then forward over what a URL may hold
        let mut start = at;
        while start > 0 && !stop(cells[start - 1].0) {
            start -= 1;
        }
        let mut end = at + 1;
        while end < cells.len() && !stop(cells[end].0) {
            end += 1;
        }
        while end > start && matches!(cells[end - 1].0, '.' | ',' | ';' | ':' | '!' | '?') {
            end -= 1;
        }
        if end <= at {
            return None;
        }
        let text: String = cells[start..end].iter().map(|(c, _)| *c).collect();
        let lower_text = text.to_ascii_lowercase();
        if ["https://", "http://", "file://"]
            .iter()
            .any(|s| lower_text.starts_with(s) && text.len() > s.len())
        {
            let from = cells[start].1;
            let to = cells.get(end).map_or(row.len(), |(_, column)| *column);
            return Some(url_target(
                LinkSpan {
                    row: row_abs,
                    from,
                    to,
                },
                text,
            ));
        }
        let line: String = cells.iter().map(|(c, _)| *c).collect();
        let folder = horizon_terminal::sessions::SessionPane::working_directory(self);
        let mut link = links::at(&line, at, folder, self.hosting.exists.as_deref())?;
        link.from = cells.get(link.from)?.1;
        link.to = cells.get(link.to).map_or(row.len(), |(_, column)| *column);
        Some((
            LinkSpan {
                row: row_abs,
                from: link.from,
                to: link.to,
            },
            link,
        ))
    }

    /* The typed line */

    /// The line typed at a prompt, read off the screen from the end of the prompt along its row
    /// and the rows it wrapped onto. `None` where the shell hasn't said where its input starts.
    pub(super) fn read_line(&self) -> Option<TypedLine> {
        if self.source.modes().alternate_screen {
            return None;
        }
        let (start_row, start_column) = self.source.input_start()?;
        let stride = self.source.columns();
        let total = self.source.scrollback_len() + self.source.rows();
        let mut cells: Vec<char> = Vec::new();
        let mut at = start_row;
        while at < total {
            let row = self.source.row(at)?;
            let first = if at == start_row { start_column } else { 0 };
            for column in first..stride {
                cells.push(match row.cells.get(column) {
                    Some(cell) if cell.is_continuation() => '\0',
                    Some(cell) => cell.ch,
                    None => ' ',
                });
            }
            if !row.wrapped {
                break;
            }
            at += 1;
        }
        while matches!(cells.last(), Some(' ' | '\0')) {
            cells.pop();
        }
        Some(TypedLine {
            row: start_row,
            column: start_column,
            len: cells.len(),
            text: cells.iter().filter(|c| **c != '\0').collect(),
            stride,
            continuations: cells
                .iter()
                .enumerate()
                .filter(|(_, c)| **c == '\0')
                .map(|(at, _)| at)
                .collect(),
        })
    }

    /// Whether the caret is at the end of the typed line, where a suggestion would go.
    fn line_at_caret_end(&self, line: &TypedLine) -> bool {
        let cursor = self.source.cursor();
        let row = (self.source.scrollback_len() + cursor.y) as isize;
        let index = (row - line.row as isize) * line.stride as isize + cursor.x as isize
            - line.column as isize;
        index == line.len as isize
    }

    /// The text of the row the cursor is on, up to the cursor (what is drawn after it is not what
    /// was typed).
    #[must_use]
    pub fn row_before_cursor(&self) -> String {
        let cursor = self.source.cursor();
        let Some(row) = self.source.row(self.source.scrollback_len() + cursor.y) else {
            return String::new();
        };
        row.cells
            .iter()
            .take(cursor.x)
            .filter(|c| !c.is_continuation())
            .map(|c| c.ch)
            .collect()
    }

    /// Whether the row asks for a secret by its words. A shell that marks its prompts and says it
    /// is at one isn't asking: the words are in its path or branch name.
    #[must_use]
    pub fn row_asks_for_secret(&self, row: &str, typed: &str) -> bool {
        !(self.source.marks_seen() && self.source.at_prompt()) && is_secret_prompt(row, typed)
    }

    /// Whether the cursor sits after a prompt that asks for a secret, or a program is reading what
    /// it doesn't echo, for `typed`, what has been typed since the last Return. Nothing typed here
    /// should be kept or predicted.
    #[must_use]
    pub fn at_secret_prompt(&self, typed: &str) -> bool {
        if self.source.modes().alternate_screen {
            return false;
        }
        let row = self.row_before_cursor();
        if self.row_asks_for_secret(&row, typed) {
            return true;
        }
        // Keys that went in and aren't on the cursor's row weren't echoed, unless the shell has a
        // line of its own with them in it
        !was_echoed(typed, &row) && self.read_line().is_none()
    }

    /* Ghost text */

    /// Puts a suggestion after `line`, the line as it is typed now.
    pub fn set_ghost(&mut self, line: &str, text: Option<&str>) {
        let clean = clean_ghost(text);
        self.overlays.ghost_for = clean.as_ref().map(|_| line.to_owned());
        self.overlays.ghost = clean;
        self.overlays.dirty = true;
    }

    pub fn clear_ghost(&mut self) {
        self.overlays.ghost = None;
        self.overlays.ghost_for = None;
        self.overlays.dirty = true;
    }

    /// The line the ghost text was set for.
    #[must_use]
    pub fn ghost_line(&self) -> Option<&str> {
        self.overlays.ghost_for.as_deref()
    }

    /// Called with the text that was taken, once it has been typed.
    pub fn set_on_ghost_accepted(&mut self, callback: impl FnMut(&str) + 'static) {
        self.overlays.on_ghost_accepted = Some(Box::new(callback));
    }

    /// The suggestion showing after the line as it is now. It belongs to the line it was set for:
    /// once what is typed is anything else, or the caret isn't at the end, or a program that isn't
    /// a shell at its prompt has the screen, it isn't shown.
    #[must_use]
    pub fn ghost_text(&self) -> Option<&str> {
        let ghost = self.overlays.ghost.as_deref().filter(|g| !g.is_empty())?;
        let line = self.overlays.line.as_ref()?;
        if self.source.modes().alternate_screen || self.scrolled() != 0 {
            return None;
        }
        if self.source.marks_seen() && !self.source.at_prompt() {
            return None;
        }
        if !self.line_at_caret_end(line) || self.overlays.ghost_for.as_deref() != Some(&line.text) {
            return None;
        }
        Some(ghost)
    }

    /// Takes the suggestion showing, typing it. True when there was one.
    pub fn accept_ghost(&mut self) -> bool {
        let Some(text) = self.ghost_text().and_then(|t| clean_ghost(Some(t))) else {
            return false;
        };
        self.clear_ghost();
        self.typed(text.as_bytes());
        if let Some(callback) = &mut self.overlays.on_ghost_accepted {
            callback(&text);
        }
        true
    }

    fn ghost_key(&mut self, key: Key, plain: bool) -> bool {
        if self.overlays.ghost.is_none() || !plain || self.ghost_text().is_none() {
            return false;
        }
        match key {
            Key::Tab | Key::Right => self.accept_ghost(),
            Key::Escape => {
                self.clear_ghost();
                true
            }
            _ => false,
        }
    }

    /* Completion */

    /// What finishes the word being typed, `None` for no list.
    pub fn set_completer(&mut self, completer: Option<Box<dyn TerminalCompleter>>) {
        self.overlays.completer = completer;
        self.hide_completion();
    }

    /// What the list shows, empty while there is none.
    #[must_use]
    pub fn completions(&self) -> &[TerminalCompletion] {
        &self.overlays.completions
    }

    /// Which of them is picked.
    #[must_use]
    pub fn completion_chosen(&self) -> usize {
        self.overlays.chosen
    }

    pub fn hide_completion(&mut self) {
        self.overlays.completions.clear();
        self.overlays.chosen = 0;
        self.overlays.scroll = 0;
        self.overlays.want = false;
        self.overlays.dirty = true;
    }

    /// Asks for the list now, as Ctrl+Space does.
    pub fn request_completion(&mut self) {
        if self.overlays.completer.is_some() {
            self.overlays.want = true;
            self.overlays.completed = None;
        }
    }

    /// The picked one typed in, the rest of the word. True when there was one.
    pub fn accept_completion(&mut self) -> bool {
        let Some(picked) = self.overlays.completions.get(self.overlays.chosen).cloned() else {
            return false;
        };
        let word: Vec<char> = self.overlays.word.chars().collect();
        let text: Vec<char> = picked.text.chars().collect();
        let prefix = text.len() >= word.len()
            && word
                .iter()
                .zip(&text)
                .all(|(a, b)| a.to_lowercase().eq(b.to_lowercase()));
        let typed: String = if prefix {
            text[word.len()..].iter().collect()
        } else {
            let mut common = 0;
            while common < word.len().min(text.len()) && word[common] == text[common] {
                common += 1;
            }
            let mut typed = "\u{7f}".repeat(word.len() - common);
            typed.extend(&text[common..]);
            typed
        };
        self.hide_completion();
        if !typed.is_empty() {
            self.typed(typed.as_bytes());
        }
        // Into a folder, the list of what's in it comes up next
        self.overlays.want = picked.folder;
        if picked.folder {
            self.overlays.completed = None;
        }
        true
    }

    fn move_completion(&mut self, index: usize) {
        let count = self.overlays.completions.len();
        let chosen = index.min(count.saturating_sub(1));
        self.overlays.chosen = chosen;
        if chosen < self.overlays.scroll {
            self.overlays.scroll = chosen;
        } else if chosen >= self.overlays.scroll + VISIBLE_COMPLETION_ROWS {
            self.overlays.scroll = chosen + 1 - VISIBLE_COMPLETION_ROWS;
        }
    }

    fn completion_key(&mut self, key: Key, mods: Modifiers) -> bool {
        let plain = !mods.control && !mods.alt && !mods.shift && !mods.super_key;
        if key == Key::Space
            && mods.control
            && !mods.alt
            && !mods.shift
            && self.overlays.completer.is_some()
        {
            self.request_completion();
            self.overlays.line = self.read_line();
            self.update_completion();
            return true;
        }
        let count = self.overlays.completions.len();
        if count == 0 {
            return false;
        }
        let chosen = self.overlays.chosen;
        match key {
            Key::Tab if plain => {
                self.accept_completion();
            }
            Key::Down if plain => self.move_completion((chosen + 1) % count),
            Key::Up if plain => self.move_completion((chosen + count - 1) % count),
            Key::PageDown if plain => {
                self.move_completion((chosen + VISIBLE_COMPLETION_ROWS).min(count - 1))
            }
            Key::PageUp if plain => {
                self.move_completion(chosen.saturating_sub(VISIBLE_COMPLETION_ROWS))
            }
            Key::Escape => self.hide_completion(),
            Key::ShiftLeft
            | Key::ShiftRight
            | Key::ControlLeft
            | Key::ControlRight
            | Key::AltLeft
            | Key::AltRight => return false,
            _ => {
                // The key goes to the shell, a backspace or a letter brings a new list once it has written it
                self.hide_completion();
                self.overlays.want = key == Key::Backspace;
                return false;
            }
        }
        true
    }

    /// What was sent decides whether a list is wanted: a letter typed is, a line run or an arrow isn't.
    pub(super) fn overlay_typed(&mut self, bytes: &[u8]) {
        self.overlays.dirty = true;
        if self.overlays.completer.is_none() {
            return;
        }
        let Ok(text) = std::str::from_utf8(bytes) else {
            self.hide_completion();
            return;
        };
        let mut chars = text.chars();
        if let (Some(c), None) = (chars.next(), chars.next())
            && c >= ' '
            && c != '\u{7f}'
        {
            self.overlays.want = true;
            return;
        }
        if text == "\u{7f}" || text == "\u{8}" {
            return;
        }
        self.hide_completion();
    }

    fn update_completion(&mut self) {
        if !self.overlays.want || self.overlays.completer.is_none() {
            return;
        }
        let Some(line) = self.overlays.line.clone() else {
            self.hide_completion();
            return;
        };
        if self.scrolled() != 0 {
            return;
        }
        let cursor = self.source.cursor();
        let learned = self.overlays.completer.as_ref().map_or(0, |c| c.version());
        let signature = (line.text.clone(), cursor.x, cursor.y, learned);
        if self.overlays.completed.as_ref() == Some(&signature) {
            return;
        }
        self.overlays.completed = Some(signature);
        let picked = self
            .overlays
            .completions
            .get(self.overlays.chosen)
            .map(|c| c.text.clone());

        // Only at the end of the line, a word in the middle of one isn't being typed
        if !self.line_at_caret_end(&line) {
            self.overlays.completions.clear();
            self.overlays.dirty = true;
            return;
        }
        let folder = self.source.working_directory();
        let Some(completer) = self.overlays.completer.as_mut() else {
            return;
        };
        let (next, start) = completer.complete(&line.text, folder.as_deref());
        let chars: Vec<char> = line.text.chars().collect();
        let start = start.min(chars.len());
        self.overlays.word_start = start;
        self.overlays.word = chars[start..].iter().collect();
        self.overlays.completions = next;

        // What was picked stays picked when the list only grew
        self.overlays.chosen = picked
            .and_then(|p| self.overlays.completions.iter().position(|c| c.text == p))
            .unwrap_or(0);
        let count = self.overlays.completions.len();
        self.overlays.scroll = self
            .overlays
            .scroll
            .min(count.saturating_sub(VISIBLE_COMPLETION_ROWS));
        let chosen = self.overlays.chosen;
        if chosen < self.overlays.scroll {
            self.overlays.scroll = chosen;
        } else if chosen >= self.overlays.scroll + VISIBLE_COMPLETION_ROWS {
            self.overlays.scroll = chosen + 1 - VISIBLE_COMPLETION_ROWS;
        }
        self.overlays.dirty = true;
    }

    /* Ended */

    /// The pane's program ended and the pane stays: the cursor goes and a bar says how it ended.
    pub fn mark_ended(&mut self, code: i32) {
        let said = match &self.overlays.ended_words {
            Some(words) => words(code),
            None if code == 0 => "Exited".to_owned(),
            None => format!("Exited with code {code}"),
        };
        self.overlays.ended = Some((code, said));
        self.overlays.dirty = true;
    }

    /// The pane's program runs again.
    pub fn clear_ended(&mut self) {
        self.overlays.ended = None;
        self.overlays.dirty = true;
    }

    /// The code its program ended with while the pane stays ended.
    #[must_use]
    pub fn ended_with(&self) -> Option<i32> {
        self.overlays.ended.as_ref().map(|(code, _)| *code)
    }

    /// What the bar says of how it ended, empty while it hasn't.
    #[must_use]
    pub fn ended_said(&self) -> &str {
        self.overlays
            .ended
            .as_ref()
            .map_or("", |(_, said)| said.as_str())
    }

    /// What the bar says for a code, asked once as it ends.
    pub fn set_ended_words(&mut self, words: impl Fn(i32) -> String + 'static) {
        self.overlays.ended_words = Some(Box::new(words));
    }

    /// What the bar says after that while the pane can be started again, the key that does it.
    pub fn set_restart_hint(&mut self, hint: impl Into<String>) {
        self.overlays.restart_hint = hint.into();
    }

    /// Whether the bar is drawn when it ends. Off for a pane that says how it ended itself.
    pub fn set_show_ended(&mut self, show: bool) {
        self.overlays.show_ended = show;
    }

    /// What Enter does in an ended pane, the host starting its profile in it again.
    pub fn set_on_restart(&mut self, callback: impl FnMut() + 'static) {
        self.overlays.on_restart = Some(Box::new(callback));
    }

    pub(super) fn ended_shown(&self) -> bool {
        self.overlays.ended.is_some() && self.overlays.show_ended
    }

    /// How tall the bar is, a line and room round it, nothing while it isn't shown.
    pub(super) fn ended_height(&self) -> f32 {
        if self.ended_shown() {
            (self.cell_size().y + 12.0).round()
        } else {
            0.0
        }
    }

    fn restart_key(&mut self, key: Key, plain: bool) -> bool {
        if self.overlays.ended.is_none() || !plain || !matches!(key, Key::Enter | Key::KeypadEnter)
        {
            return false;
        }
        match self.overlays.on_restart.take() {
            Some(mut restart) => {
                restart();
                self.overlays.on_restart = Some(restart);
                true
            }
            None => false,
        }
    }

    /* Accessibility */

    /// The caret as a rectangle in the pane's bounds, where an input method puts its window and a
    /// magnifier looks.
    #[must_use]
    pub fn caret_rect(&self, bounds: Rect) -> Rect {
        let cell = self.cell_size();
        let cursor = self.source.cursor();
        let origin = self.origin(bounds);
        let whole = self.source.scrollback_len() + cursor.y;
        let row = self
            .view_row_of(whole as i64)
            .unwrap_or_else(|| whole as i64 - self.offset() as i64);
        Rect::new(
            origin.x + cursor.x as f32 * cell.x,
            origin.y + row as f32 * cell.y,
            cell.x,
            cell.y,
        )
    }

    /// The scroll position: rows up from the bottom and the most there is.
    #[must_use]
    pub fn scroll_position(&self) -> (usize, usize) {
        (self.scrolled(), self.source.scrollback_len())
    }

    /// The visible text, the caret and the scroll position for assistive technology.
    #[must_use]
    pub fn accessible_state(&self) -> AccessibleState {
        let rows = self.source.rows();
        let cursor = self.source.cursor();
        let mut text = String::new();
        let mut caret_offset = 0;
        // The rows as they are drawn, the folded ones left out
        let mut abs = self.view_top();
        let cursor_abs = self.source.scrollback_len() + cursor.y;
        for r in 0..rows {
            let row_abs = abs;
            let row = self.source.row(abs);
            abs = self.skip_hidden(abs + 1);
            let line = row
                .as_ref()
                .map(|row| row.text(0, row.len(), true))
                .unwrap_or_default();
            if row_abs == cursor_abs && self.scrolled() == 0 {
                let before = row
                    .as_ref()
                    .map_or(0, |row| row.text(0, cursor.x, false).chars().count());
                caret_offset = text.chars().count() + before;
            }
            text.push_str(&line);
            if r + 1 < rows {
                text.push('\n');
            }
        }
        AccessibleState {
            title: self.source.title().to_owned(),
            text,
            caret_row: cursor.y,
            caret_column: cursor.x,
            caret_offset,
            caret_visible: cursor.visible && self.scrolled() == 0 && !self.ended_shown(),
            scroll_offset: self.scrolled(),
            scroll_max: self.source.scrollback_len(),
            view_rows: rows,
            total_rows: self.source.scrollback_len() + rows,
            selection: self.has_selection().then(|| self.selected_text()),
            ended_with: self.ended_with(),
            find_count: self.overlays.find_matches.len(),
            find_at: self.overlays.find_at,
        }
    }

    /* Ticking */

    pub(super) fn overlay_tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        // Titles
        if self.overlays.on_title.is_some() && self.source.title() != self.overlays.last_title {
            let title = self.source.title().to_owned();
            if let Some(callback) = &mut self.overlays.on_title {
                callback(&title);
            }
            self.overlays.last_title = title;
        }

        // The prompt a jump went to is lit for a moment
        if self.overlays.jumped_to.is_some() {
            self.overlays.jumped_timer -= dt;
            if self.overlays.jumped_timer <= 0.0 {
                self.overlays.jumped_to = None;
                self.overlays.dirty = true;
            }
        }

        // A find over output that keeps coming is run again, not too often
        if !self.overlays.find_text.is_empty() {
            self.overlays.find_timer += dt;
            let total = self.source.scrollback_len() + self.source.rows();
            if total != self.overlays.find_rows && self.overlays.find_timer >= 0.25 {
                self.overlays.find_timer = 0.0;
                let at = self.overlays.find_at;
                self.run_find();
                self.overlays.find_at = at.filter(|i| *i < self.overlays.find_matches.len());
                self.overlays.dirty = true;
            }
        }

        // The typed line is read again when something wants it
        if self.overlays.completer.is_some()
            || self.overlays.ghost.is_some()
            || self.overlays.line_colour.colourer.is_some()
        {
            let line = self.read_line();
            if line != self.overlays.line {
                self.overlays.line = line;
                self.overlays.dirty = true;
            }
            self.update_line_colour();
            self.update_completion();
        } else {
            self.overlays.line = None;
        }

        if self.overlays.dirty {
            self.overlays.dirty = false;
            ctx.redraw();
        }
    }

    /* Painting */

    /// The gutter's marks and the matches of a find, over the rows painted.
    pub(super) fn paint_marks(&self, canvas: &mut Canvas, bounds: Rect, palette: &TerminalPalette) {
        let cell = self.cell_size();
        let origin = self.origin(bounds);
        let rows = self.source.rows();

        if !self.source.modes().alternate_screen
            && (self.source.marks_seen() || self.overlays.jumped_to.is_some())
        {
            let left = bounds.x + self.padding.max(2.0) * 0.5 + 1.0;
            // The blocks the pane kept at its last refresh: painting asks the source for none, so a pane that is
            // painted again with nothing said does no scan of the marks
            for block in &self.features.blocks {
                // The row of the view it is on, none for one scrolled away or folded into a block's summary
                let Some(row) = self.display_row_of(block.prompt_row).filter(|r| *r < rows) else {
                    continue;
                };
                let mut ink = match block.exit {
                    None => palette.foreground.with_alpha(0.3),
                    Some(0) => palette.ansi[2],
                    Some(_) => palette.ansi[1],
                };
                if self.overlays.jumped_to == Some(block.prompt_row) {
                    ink = palette.cursor;
                }
                let top = origin.y + row as f32 * cell.y;
                canvas.fill_rect(Rect::new(left, top, 2.0, cell.y), ink);
            }
        }

        let matches = &self.overlays.find_matches;
        let first = matches.partition_point(|m| m.row < self.view_top());
        for (i, found) in matches.iter().enumerate().skip(first) {
            let Some(row) = self.display_row_of(found.row) else {
                continue;
            };
            if row >= rows {
                break;
            }
            let lit = if self.overlays.find_at == Some(i) {
                palette.cursor.with_alpha(0.45)
            } else {
                palette.ansi[3].with_alpha(0.28)
            };
            canvas.fill_rect(
                Rect::new(
                    origin.x + found.column as f32 * cell.x,
                    origin.y + row as f32 * cell.y,
                    found.length as f32 * cell.x,
                    cell.y,
                ),
                lit,
            );
        }
    }

    /// An icon from the icon font, `size` tall, from its top left.
    fn icon_at(
        &self,
        canvas: &mut Canvas,
        glyph: char,
        at: Vec2,
        size: f32,
        color: Color,
        scale: f32,
    ) {
        let icons = Font::icons();
        let text = glyph.to_string();
        let layout = icons.layout(&text, size);
        canvas.draw_text(&icons, &layout, at, size, scale, color);
    }

    /// Ghost text, the completion list, the ended bar and the find bar over the cells.
    pub(super) fn paint_popups(
        &self,
        canvas: &mut Canvas,
        bounds: Rect,
        palette: &TerminalPalette,
        scale: f32,
    ) {
        self.paint_ghost(canvas, bounds, palette, scale);
        self.paint_completion(canvas, bounds, palette, scale);
        self.paint_ended(canvas, bounds, palette, scale);
        self.paint_find_bar(canvas, bounds, palette, scale);
    }

    fn paint_ghost(
        &self,
        canvas: &mut Canvas,
        bounds: Rect,
        palette: &TerminalPalette,
        scale: f32,
    ) {
        let (Some(text), Some(line)) = (self.ghost_text(), self.overlays.line.as_ref()) else {
            return;
        };
        let cell = self.cell_size();
        let origin = self.origin(bounds);
        let place = line.column + line.len;
        let stride = line.stride.max(1);
        let Some(row) = self.display_row_of(line.row + place / stride) else {
            return;
        };
        if row >= self.source.rows() {
            return;
        }
        let column = place % stride;
        let room = self.source.columns().saturating_sub(column);
        if room == 0 {
            return;
        }
        let shown: String = text.chars().take(room).collect();
        let dim = towards(palette.foreground, palette.background, 0.55);
        let at = Vec2::new(
            origin.x + column as f32 * cell.x,
            origin.y + row as f32 * cell.y,
        );
        self.text_at(canvas, &shown, at, dim, false, false, scale);
    }

    fn paint_completion(
        &self,
        canvas: &mut Canvas,
        bounds: Rect,
        palette: &TerminalPalette,
        scale: f32,
    ) {
        let o = &self.overlays;
        let Some(line) = o.line.as_ref() else { return };
        if o.completions.is_empty() || self.scrolled() != 0 {
            return;
        }
        let cell = self.cell_size();
        let origin = self.origin(bounds);
        let area = Rect::new(
            origin.x,
            origin.y,
            self.source.columns() as f32 * cell.x,
            self.source.rows() as f32 * cell.y,
        );
        let count = o.completions.len();
        let visible = count.min(VISIBLE_COMPLETION_ROWS);
        let start = o.scroll.min(count - visible);

        // Browsing inside a nested folder, the shared folder prefix is left off every row
        let prefix = shared_directory_prefix(&o.completions, &o.word);
        let word_chars: Vec<char> = o.word.chars().collect();
        let mut query: Vec<char> = if prefix > 0 && prefix <= word_chars.len() {
            word_chars[prefix..].to_vec()
        } else {
            word_chars.clone()
        };
        if prefix > 0
            && matches!(word_chars.first(), Some('"' | '\''))
            && query.last() == word_chars.first()
        {
            query.pop();
        }

        let mut longest = 0;
        let mut longest_note = 0;
        for item in &o.completions {
            longest = longest.max(item.text.chars().count().saturating_sub(prefix).max(1));
            longest_note = longest_note.max(
                item.note
                    .as_ref()
                    .map_or(0, |n| n.chars().count().min(MOST_NOTE_CELLS)),
            );
        }

        // [pad][icon][text][gap][note][pad]
        let icon_col = cell.x * 2.4;
        let left_pad = cell.x * 0.8;
        let right_pad = cell.x;
        let text_start = left_pad + icon_col;
        let note_start = text_start + (longest + 2) as f32 * cell.x;
        let desired = text_start
            + longest as f32 * cell.x
            + if longest_note > 0 {
                (longest_note + 2) as f32 * cell.x
            } else {
                0.0
            }
            + right_pad;
        let width = desired.min(area.width);

        let place = line.column + o.word_start + prefix;
        let stride = line.stride.max(1);
        let Some(word_row) = self.display_row_of(line.row + place / stride) else {
            return;
        };
        let x = (area.x + (place % stride) as f32 * cell.x - text_start)
            .clamp(area.x, (area.right() - width).max(area.x));

        let row_height = cell.y * 1.12;
        let pad_y = (cell.y * 0.2).round();
        let box_height = visible as f32 * row_height + pad_y * 2.0;
        let word_top = area.y + word_row as f32 * cell.y;
        let under = (word_row + 1) as f32 * cell.y + box_height <= area.height;
        let box_top = if under {
            word_top + cell.y + 2.0
        } else {
            word_top - box_height - 2.0
        };
        let box_rect = Rect::new(x, box_top, width, box_height);

        let surface = composite(palette.foreground.with_alpha(0.08), palette.background);
        canvas.rounded_rect(box_rect, 6.0, surface);
        canvas.stroke_rect(box_rect, 6.0, 1.0, palette.foreground.with_alpha(0.24));

        let max_text_cells = (((width - text_start - right_pad) / cell.x.max(1.0)) as usize).max(4);
        let max_note_cells = ((box_rect.right() - right_pad - (box_rect.x + note_start))
            / cell.x.max(1.0))
        .max(0.0) as usize;
        let match_accent = palette.ansi[14];
        let dim = towards(palette.foreground, palette.background, 0.42);

        for r in 0..visible {
            let index = start + r;
            let item = &o.completions[index];
            let kind = item.effective_kind();
            let row_top = box_rect.y + pad_y + r as f32 * row_height;
            let text_y = row_top + (row_height - cell.y) * 0.5;

            if index == o.chosen {
                canvas.rounded_rect(
                    Rect::new(
                        box_rect.x + 3.0,
                        row_top + 1.0,
                        box_rect.width - 6.0,
                        row_height - 2.0,
                    ),
                    4.0,
                    composite(palette.selection, palette.background),
                );
            }

            let kind_color = completion_kind_color(kind, palette);
            let icon_size = (cell.y * 0.78).min(cell.x * 1.6);
            self.icon_at(
                canvas,
                completion_kind_glyph(kind),
                Vec2::new(
                    box_rect.x + left_pad,
                    row_top + (row_height - icon_size) * 0.5,
                ),
                icon_size,
                kind_color,
                scale,
            );

            let chars: Vec<char> = item.text.chars().collect();
            let mut shown: Vec<char> = if prefix > 0 && prefix < chars.len() {
                chars[prefix..].to_vec()
            } else {
                chars.clone()
            };
            if prefix > 0
                && matches!(chars.first(), Some('"' | '\''))
                && shown.len() > 1
                && shown.last() == chars.first()
            {
                shown.pop();
            }
            shown.truncate(max_text_cells);
            let mask = matched_mask(&shown, &query);
            let text_x = box_rect.x + text_start;
            let mut run = 0;
            while run < shown.len() {
                let is_match = mask[run];
                let mut end = run + 1;
                while end < shown.len() && mask[end] == is_match {
                    end += 1;
                }
                let slice: String = shown[run..end].iter().collect();
                self.text_at(
                    canvas,
                    &slice,
                    Vec2::new(text_x + run as f32 * cell.x, text_y),
                    if is_match { match_accent } else { kind_color },
                    is_match,
                    false,
                    scale,
                );
                run = end;
            }

            if max_note_cells >= 3
                && let Some(note) = item.note.as_ref().filter(|n| !n.is_empty())
            {
                let allowed = MOST_NOTE_CELLS.min(max_note_cells);
                let note_chars: Vec<char> = note.chars().collect();
                let shown_note: String = if note_chars.len() <= allowed {
                    note.clone()
                } else {
                    note_chars[..allowed - 1].iter().chain(&['…']).collect()
                };
                self.text_at(
                    canvas,
                    &shown_note,
                    Vec2::new(box_rect.x + note_start, text_y),
                    dim,
                    false,
                    false,
                    scale,
                );
            }
        }

        // A thumb when there are more than fit
        if count > visible {
            let track = box_height - pad_y * 2.0;
            let thumb = (track * visible as f32 / count as f32).max(14.0);
            let travel = (track - thumb).max(0.0);
            let top = box_rect.y + pad_y + travel * (start as f32 / (count - visible) as f32);
            canvas.rounded_rect(
                Rect::new(box_rect.right() - 4.0, top, 2.0, thumb),
                1.0,
                palette.foreground.with_alpha(0.35),
            );
        }
    }

    fn paint_ended(
        &self,
        canvas: &mut Canvas,
        bounds: Rect,
        palette: &TerminalPalette,
        scale: f32,
    ) {
        if !self.ended_shown() {
            return;
        }
        let Some((code, said)) = self.overlays.ended.as_ref() else {
            return;
        };
        let cell = self.cell_size();
        let height = self.ended_height();
        let pad = self.padding.max(2.0);
        let bar = Rect::new(
            bounds.x + pad,
            bounds.bottom() - pad * 0.5 - height,
            bounds.width - pad * 2.0,
            height,
        );
        if bar.width <= cell.y * 2.0 {
            return;
        }
        let outcome = if *code == 0 {
            palette.ansi[2]
        } else {
            palette.ansi[1]
        };
        let card = towards(palette.background, palette.foreground, 0.07).with_alpha(1.0);
        let dim = towards(palette.foreground, palette.background, 0.4);
        canvas.rounded_rect(bar, (height * 0.3).min(8.0), card);
        canvas.fill_rect(
            Rect::new(bar.x, bar.y + 4.0, 3.0, bar.height - 4.0 * 2.0),
            outcome,
        );

        let side = cell.y.round();
        let mut x = bar.x + 12.0;
        self.icon_at(
            canvas,
            if *code == 0 { '\u{eba4}' } else { '\u{ea87}' },
            Vec2::new(x, bar.y + (bar.height - side) * 0.5),
            side * 0.8,
            outcome,
            scale,
        );
        x += side + 8.0;
        let y = bar.y + (bar.height - cell.y) * 0.5;
        self.text_at(
            canvas,
            said,
            Vec2::new(x, y),
            palette.foreground,
            false,
            false,
            scale,
        );
        let hint = &self.overlays.restart_hint;
        if self.overlays.on_restart.is_some() && !hint.is_empty() {
            x += said.chars().count() as f32 * cell.x + cell.x * 2.0;
            if x + hint.chars().count() as f32 * cell.x <= bar.right() - 8.0 {
                self.text_at(canvas, hint, Vec2::new(x, y), dim, false, false, scale);
            }
        }
    }

    fn paint_find_bar(
        &self,
        canvas: &mut Canvas,
        bounds: Rect,
        palette: &TerminalPalette,
        scale: f32,
    ) {
        if !self.overlays.find_open {
            return;
        }
        let cell = self.cell_size();
        let width = (cell.x * 38.0).min(bounds.width - 16.0);
        if width < cell.x * 12.0 {
            return;
        }
        let height = cell.y + 10.0;
        let bar = Rect::new(bounds.right() - width - 14.0, bounds.y + 6.0, width, height);
        let surface =
            composite(palette.foreground.with_alpha(0.1), palette.background).with_alpha(1.0);
        canvas.rounded_rect(bar, 6.0, surface);
        canvas.stroke_rect(bar, 6.0, 1.0, palette.foreground.with_alpha(0.28));

        let (count, at) = self.found();
        let label = if self.overlays.find_text.is_empty() {
            String::new()
        } else if count == 0 {
            "No results".to_owned()
        } else if self.overlays.find_limited {
            format!("{}+", MOST_MATCHES)
        } else {
            format!("{} of {count}", at.map_or(0, |i| i + 1))
        };
        let label_width = label.chars().count() as f32 * cell.x;
        let y = bar.y + 5.0;
        let room = ((bar.width - 20.0 - label_width - cell.x) / cell.x).max(1.0) as usize;
        let chars: Vec<char> = self.overlays.find_text.chars().collect();
        let shown: String = chars[chars.len().saturating_sub(room)..].iter().collect();
        if shown.is_empty() {
            let hint = "Find in terminal";
            let hint: String = hint.chars().take(room).collect();
            self.text_at(
                canvas,
                &hint,
                Vec2::new(bar.x + 10.0, y),
                towards(palette.foreground, palette.background, 0.55),
                false,
                false,
                scale,
            );
        } else {
            self.text_at(
                canvas,
                &shown,
                Vec2::new(bar.x + 10.0, y),
                palette.foreground,
                false,
                false,
                scale,
            );
        }
        let caret_x = bar.x + 10.0 + shown.chars().count() as f32 * cell.x;
        if self.blink < BLINK {
            canvas.fill_rect(
                Rect::new(caret_x, y + 1.0, 1.5, cell.y - 2.0),
                palette.cursor,
            );
        }
        let label_ink = if count == 0 && !self.overlays.find_text.is_empty() {
            palette.ansi[1]
        } else {
            towards(palette.foreground, palette.background, 0.4)
        };
        self.text_at(
            canvas,
            &label,
            Vec2::new(bar.right() - 10.0 - label_width, y),
            label_ink,
            false,
            false,
            scale,
        );
    }
}

/* ------------------------------------------------------------------------------------------------
 * Helpers
 * ---------------------------------------------------------------------------------------------- */

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn completion_kind_color(kind: SuggestionKind, palette: &TerminalPalette) -> Color {
    match kind {
        SuggestionKind::Command => palette.ansi[2],
        SuggestionKind::Subcommand => palette.ansi[6],
        SuggestionKind::Flag => palette.ansi[3],
        SuggestionKind::Value => palette.ansi[5],
        SuggestionKind::Directory => palette.ansi[4],
        SuggestionKind::EnvironmentVariable => palette.ansi[13],
        SuggestionKind::History => towards(palette.ansi[3], palette.foreground, 0.35),
        SuggestionKind::Path => palette.foreground,
    }
}

/// The icon font's glyph for a kind (codicons: terminal, symbol-method, symbol-property,
/// symbol-enum, folder, symbol-variable, history, file).
fn completion_kind_glyph(kind: SuggestionKind) -> char {
    match kind {
        SuggestionKind::Command => '\u{ea85}',
        SuggestionKind::Subcommand => '\u{ea8c}',
        SuggestionKind::Flag => '\u{eb65}',
        SuggestionKind::Value => '\u{ea95}',
        SuggestionKind::Directory => '\u{ea83}',
        SuggestionKind::EnvironmentVariable => '\u{ea88}',
        SuggestionKind::History => '\u{ea82}',
        SuggestionKind::Path => '\u{ea7b}',
    }
}

/// The folder part of the word every completion shares, to leave off the rows. 0 when they don't
/// all start with it or aren't paths.
fn shared_directory_prefix(items: &[TerminalCompletion], word: &str) -> usize {
    let chars: Vec<char> = word.chars().collect();
    let Some(cut) = chars.iter().rposition(|c| matches!(c, '/' | '\\')) else {
        return 0;
    };
    if items.is_empty() {
        return 0;
    }
    let prefix = cut + 1;
    for item in items {
        if !matches!(
            item.effective_kind(),
            SuggestionKind::Directory | SuggestionKind::Path
        ) {
            return 0;
        }
        let text: Vec<char> = item.text.chars().collect();
        if text.len() <= prefix
            || !text[..prefix]
                .iter()
                .zip(&chars[..prefix])
                .all(|(a, b)| a.to_lowercase().eq(b.to_lowercase()))
        {
            return 0;
        }
    }
    prefix
}

/// Which characters of `text` the query matched: a prefix, else a substring, else an ordered
/// subsequence, case aside. Nothing marked when it doesn't match at all.
fn matched_mask(text: &[char], query: &[char]) -> Vec<bool> {
    let mut mask = vec![false; text.len()];
    if query.is_empty() || text.is_empty() {
        return mask;
    }
    let same = |a: char, b: char| lower(a) == lower(b);
    if text.len() >= query.len() && text.iter().zip(query).all(|(a, b)| same(*a, *b)) {
        mask[..query.len()].fill(true);
        return mask;
    }
    if text.len() >= query.len() {
        for start in 0..=text.len() - query.len() {
            if text[start..start + query.len()]
                .iter()
                .zip(query)
                .all(|(a, b)| same(*a, *b))
            {
                mask[start..start + query.len()].fill(true);
                return mask;
            }
        }
    }
    let mut q = 0;
    for (i, c) in text.iter().enumerate() {
        if q < query.len() && same(*c, query[q]) {
            mask[i] = true;
            q += 1;
        }
    }
    if q < query.len() {
        mask.fill(false);
    }
    mask
}
