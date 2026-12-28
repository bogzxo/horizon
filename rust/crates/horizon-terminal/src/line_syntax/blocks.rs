//! The blocks of a screen, a command with its output, out of the marks the shell said (OSC 133: A starts a prompt, B
//! ends it where the typing starts, C starts the output, D says how the command ended) and the text the emulator
//! holds. The block half of the C# `TerminalScreen` (`TerminalBlocks.cs`), over [`CommandBlock`].
//!
//! The model is the C#'s: what the shell said is kept as a mark on the row it was said on ([`RowMark`], by the row
//! counted from the first row ever written, so it outlives the scrollback losing its oldest rows), and the blocks are
//! worked out from the marks every time they are asked for. Round that:
//!
//! * A shell that says A and B but never C (cmd, whose prompt is all it has to say things with) has its output worked
//!   out: it starts on the row after the typed line (the rows the line wrapped over and all), when there is anything
//!   between that and the next prompt.
//! * Late marks ([`BlockTracker::set_late_marks`]): Windows' ConPTY lets a mark through the moment the shell writes it
//!   and paints the text later, so a mark lands where the cursor was before the prompt or the output was drawn. They
//!   wait, and are settled where the cursor is once the shell has gone quiet ([`BlockTracker::settle_if_quiet`]) or a
//!   key is typed ([`BlockTracker::settle`]): the prompt is the line the cursor is on (the first prompt says how many
//!   rows a prompt is high), the input where the cursor is, the output the row after the typed line.
//! * A prompt inferred for a shell that never says a mark ([`BlockTracker::guess_prompt`], when Return was seen).
//! * Rows erased whole lose what the marks said of them ([`BlockTracker::forget_rows`], and what
//!   [`BlockTracker::sync`] works out of blank rows), and a screen cleared from the top ends the block above it
//!   ([`BlockTracker::mark_cleared`]).
//!
//! Time is the caller's: the tracker reads no clock. A tick count in milliseconds from any steady start goes in
//! wherever a mark or a settle needs one, so the same code runs in a browser and is exact in a test.
//!
//! Lifetime: only the rows that carry a mark are kept, those the scrollback has let go of are dropped
//! ([`BlockTracker::sync`], [`BlockTracker::blocks`] never returns them) and the most kept is [`MOST_MARKS`].

use std::collections::{BTreeMap, BTreeSet};

use crate::smart_blocks::CommandBlock;
use crate::{Cell, CellStyle, Row, ScreenEvent, Terminal, TerminalMarkKind};

/// Marked rows beyond this many are dropped, oldest first, the scrollback never holds that many commands.
pub const MOST_MARKS: usize = 20_000;

/// The quiet a shell is given before late marks are settled, in milliseconds (`SettleIfQuiet`'s default).
pub const QUIET_MS: u64 = 40;

/// A prompt waits for its input mark this long at most, in milliseconds.
const PROMPT_WAIT_MS: u64 = 1000;

/// What the shell integration said of a row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowMark {
    /// A prompt starts on the row (A).
    pub prompt: bool,
    /// The column what is typed starts at, plus one, 0 for none (B).
    pub input_at: usize,
    /// The command's output starts on the row (C).
    pub output: bool,
    /// For a prompt row, the exit code of the command typed at it, `None` while it isn't known (D).
    pub exit: Option<i32>,
    /// Whether the prompt was guessed (a shell without marks, the row the cursor was on when Return went).
    pub guessed: bool,
    /// Whether the screen was cleared from this row down (cls), which ends whatever block was going above it.
    pub cleared: bool,
}

impl RowMark {
    /// Whether the row has nothing said of it.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.prompt && self.input_at == 0 && !self.output && self.exit.is_none() && !self.cleared
    }

    /// Two marks of rows that became one, the first's prompt and input, either's output and exit.
    #[must_use]
    pub fn with(self, other: Self) -> Self {
        Self {
            prompt: self.prompt || other.prompt,
            input_at: if self.input_at != 0 {
                self.input_at
            } else {
                other.input_at
            },
            output: self.output || other.output,
            exit: self.exit.or(other.exit),
            guessed: self.guessed && (other.guessed || !other.prompt),
            cleared: self.cleared || other.cleared,
        }
    }
}

/// The marks of a screen's main buffer, kept as the emulator says them.
///
/// Feed it every [`ScreenEvent`] the emulator gives out ([`Terminal::take_events`]) with [`BlockTracker::track`] (or
/// [`BlockTracker::track_with`] where marks come late), call [`BlockTracker::sync`] once a tick, and ask
/// [`BlockTracker::blocks`] with the terminal the marks are of.
#[derive(Clone, Debug)]
pub struct BlockTracker {
    rows: BTreeMap<u64, RowMark>,
    /// (typed row, prompt row): a command with no C whose output is the rows between, worked out when asked.
    unsaid: Vec<(u64, u64)>,
    last_prompt: Option<u64>,
    input_row: Option<u64>,
    input_column: usize,
    seen: bool,
    late: bool,
    prompt_pending: bool,
    input_pending: bool,
    output_pending: bool,
    exit_pending: Option<i32>,
    last_fed: u64,
    prompt_since: u64,
    prompt_height: usize,
    prompt_arrived_at: Option<u64>,
    prompt_learned: bool,
    command_since: Option<u64>,
    finished: u32,
    last_exit: i32,
    last_took: f32,
    serial: u64,
}

impl Default for BlockTracker {
    fn default() -> Self {
        Self {
            rows: BTreeMap::new(),
            unsaid: Vec::new(),
            last_prompt: None,
            input_row: None,
            input_column: 0,
            seen: false,
            late: false,
            prompt_pending: false,
            input_pending: false,
            output_pending: false,
            exit_pending: None,
            last_fed: 0,
            prompt_since: 0,
            prompt_height: 1,
            prompt_arrived_at: None,
            prompt_learned: false,
            command_since: None,
            finished: 0,
            last_exit: 0,
            last_took: 0.0,
            serial: 0,
        }
    }
}

impl BlockTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the marks come ahead of the text they are about (Windows' ConPTY), see the module. Marks fed any other
    /// way are taken where they are.
    pub fn set_late_marks(&mut self, late: bool) {
        self.late = late;
    }

    #[must_use]
    pub fn late_marks(&self) -> bool {
        self.late
    }

    /// Takes in what the emulator said, with no clock and no screen: marks are taken where they are, and a late mark
    /// ([`BlockTracker::set_late_marks`]) waits for [`BlockTracker::settle_if_quiet`]. Anything but a mark of the
    /// main buffer is left alone.
    pub fn track(&mut self, event: &ScreenEvent) {
        self.apply(event, 0, None);
    }

    /// [`BlockTracker::track`] with the tick (in milliseconds) the event came at and the screen it is of, which a late
    /// mark needs to settle the prompt that waits when the next one comes.
    pub fn track_with(&mut self, event: &ScreenEvent, now_ms: u64, terminal: &Terminal) {
        self.apply(event, now_ms, Some(terminal));
    }

    fn apply(&mut self, event: &ScreenEvent, now: u64, terminal: Option<&Terminal>) {
        let ScreenEvent::Mark {
            kind,
            row,
            column,
            alternate_screen,
        } = event
        else {
            return;
        };
        if *alternate_screen {
            return;
        }
        let row = *row;
        self.seen = true;
        self.serial += 1;

        // How commands went, the same however late the marks come
        match kind {
            TerminalMarkKind::CommandExecuted => self.command_since = Some(now),
            TerminalMarkKind::CommandFinished(code) => {
                if let Some(since) = self.command_since.take() {
                    self.last_exit = code.unwrap_or(0);
                    self.last_took = now.saturating_sub(since) as f32 / 1000.0;
                    self.finished += 1;
                }
            }
            _ => {}
        }

        if self.late {
            self.last_fed = now;
            match kind {
                TerminalMarkKind::PromptStart => {
                    // A new prompt while one waits, the one before was drawn already, it settles first
                    if self.prompt_pending {
                        if let Some(terminal) = terminal {
                            self.settle(terminal);
                        }
                    }
                    self.prompt_pending = true;
                    self.prompt_since = now;
                    self.prompt_arrived_at = Some(row);
                }
                TerminalMarkKind::CommandStart => self.input_pending = true,
                TerminalMarkKind::CommandExecuted => self.output_pending = true,
                TerminalMarkKind::CommandFinished(code) => {
                    self.exit_pending = Some(code.unwrap_or(0));
                }
            }
            return;
        }

        match kind {
            TerminalMarkKind::PromptStart => self.start_prompt(row),
            TerminalMarkKind::CommandStart => self.start_input(row, *column),
            TerminalMarkKind::CommandExecuted => {
                self.mark(row).output = true;
                self.input_row = None;
            }
            TerminalMarkKind::CommandFinished(code) => {
                if let Some(prompt) = self.last_prompt {
                    self.mark(prompt).exit = Some(code.unwrap_or(0));
                }
                self.input_row = None;
            }
        }
        self.limit();
    }

    fn mark(&mut self, row: u64) -> &mut RowMark {
        self.rows.entry(row).or_default()
    }

    fn start_prompt(&mut self, row: u64) {
        self.work_out_unsaid(row);
        // a command that wrote nothing had its output start where this prompt is, that was no output at all
        let mark = self.mark(row);
        mark.output = false;
        mark.prompt = true;
        mark.guessed = false;
        // a prompt just drawn has no command run at it yet, whatever a row drawn over kept
        mark.exit = None;
        self.last_prompt = Some(row);
        self.input_row = None;
    }

    fn start_input(&mut self, row: u64, column: usize) {
        self.mark(row).input_at = column + 1;
        self.input_row = Some(row);
        self.input_column = column;
    }

    /// The command typed at `input_row` never said where its output starts: remembered, to be worked out against the
    /// rows' wrapping when the blocks are asked for.
    fn work_out_unsaid(&mut self, next_prompt: u64) {
        if let Some(typed) = self.input_row.take() {
            self.unsaid.push((typed, next_prompt));
        }
    }

    fn limit(&mut self) {
        if self.rows.len() > MOST_MARKS {
            if let Some(&first_kept) = self.rows.keys().nth(MOST_MARKS / 4) {
                self.rows = self.rows.split_off(&first_kept);
                self.unsaid.retain(|(typed, _)| *typed >= first_kept);
            }
        }
        if self.unsaid.len() > MOST_MARKS {
            self.unsaid.drain(..MOST_MARKS / 4);
        }
    }

    /// Whether the shell has said any mark, which is when the blocks are the shell's and not guessed.
    #[must_use]
    pub fn marks_seen(&self) -> bool {
        self.seen
    }

    /// How many commands the shell has said were done (OSC 133 D).
    #[must_use]
    pub fn finished(&self) -> u32 {
        self.finished
    }

    /// How the last command that was done ended, 0 for well.
    #[must_use]
    pub fn last_exit(&self) -> i32 {
        self.last_exit
    }

    /// How long the last command that was done ran, in seconds, from its output starting to it being done.
    #[must_use]
    pub fn last_took(&self) -> f32 {
        self.last_took
    }

    /// Whether a command typed at the prompt is running as the marks have it (C said, D not yet). False for a shell
    /// that never says its marks.
    #[must_use]
    pub fn command_running(&self) -> bool {
        self.command_since.is_some()
    }

    /// Whether the shell is at its prompt waiting for a line as the marks have it (B said and C not yet). A C that
    /// came and waits to be settled counts already.
    #[must_use]
    pub fn at_prompt(&self) -> bool {
        self.input_row.is_some() && !self.output_pending
    }

    /// The row of the whole (scrollback and grid) and the column what is typed at the prompt starts at, `None` when
    /// the shell isn't at one.
    #[must_use]
    pub fn input(&self, terminal: &Terminal) -> Option<(usize, usize)> {
        let row = self.input_row?;
        Some((whole(terminal, row)?, self.input_column))
    }

    /// Forgets every mark and everything waiting, a screen that was reset (RIS). The late setting stays.
    pub fn clear(&mut self) {
        let (late, serial) = (self.late, self.serial + 1);
        *self = Self::default();
        self.late = late;
        self.serial = serial;
    }

    /// Settles the marks that wait once nothing has come for [`QUIET_MS`], to be called every tick by whoever feeds the
    /// screen. A prompt waits for the mark at its end as well, a shell can write its prompt in pieces with a quiet
    /// moment between them.
    pub fn settle_if_quiet(&mut self, terminal: &Terminal, now_ms: u64) {
        if !(self.prompt_pending
            || self.input_pending
            || self.output_pending
            || self.exit_pending.is_some())
        {
            return;
        }
        if now_ms.saturating_sub(self.last_fed) < QUIET_MS {
            return;
        }
        if self.prompt_pending
            && !self.input_pending
            && now_ms.saturating_sub(self.prompt_since) < PROMPT_WAIT_MS
        {
            return;
        }
        self.settle(terminal);
    }

    /// Settles the marks that came ahead of their text where the text has put the cursor, a key typed being the other
    /// moment, see [`BlockTracker::set_late_marks`].
    pub fn settle(&mut self, terminal: &Terminal) {
        if !(self.prompt_pending
            || self.input_pending
            || self.output_pending
            || self.exit_pending.is_some())
        {
            return;
        }
        self.serial += 1;
        let trimmed = terminal.trimmed_rows();
        let last = trimmed + terminal.total_rows().saturating_sub(1) as u64;
        let cursor = terminal.stable_cursor_row();

        if self.output_pending {
            // The output starts on the row after what was typed, the typed line's wrapped rows and all
            let from = self
                .input_row
                .filter(|row| whole(terminal, *row).is_some())
                .or(self
                    .last_prompt
                    .filter(|row| whole(terminal, *row).is_some()));
            if let Some(mut row) = from {
                while row < last && is_wrapped(terminal, row) {
                    row += 1;
                }
                if row < last {
                    row += 1;
                }
                self.mark(row).output = true;
            }
            self.output_pending = false;
            self.input_row = None;
        }

        // How the last command ended goes on its prompt, before the next prompt takes its place
        if let Some(code) = self.exit_pending.take() {
            if let Some(prompt) = self.last_prompt {
                self.mark(prompt).exit = Some(code);
            }
        }

        if self.prompt_pending {
            // The prompt starts at the start of the line the cursor is on once the prompt is drawn, so many rows up as
            // the shell's prompt is high. The first prompt says how high, nothing was written before it to be in the way
            let mut row = cursor;
            while row > trimmed && is_wrapped(terminal, row - 1) {
                row -= 1;
            }
            if let Some(arrived) = self.prompt_arrived_at {
                if !self.prompt_learned && self.last_prompt.is_none() && arrived <= row {
                    // a banner the shell wrote first (cmd's) ends with a blank row, a prompt never has one inside it
                    let mut from = arrived;
                    for above in (arrived..row).rev() {
                        if !row_used(terminal, above) {
                            from = above + 1;
                            break;
                        }
                    }
                    self.prompt_height = usize::try_from(row - from + 1).unwrap_or(1).clamp(1, 4);
                    self.prompt_learned = true;
                }
            }
            // Never under the last prompt, and never past the last row either. A clear or a reflow can leave the cursor
            // on or over the last prompt's row, and one past it was a row that wasn't there
            let floor = self.last_prompt.map_or(trimmed, |prompt| prompt + 1);
            let up = (self.prompt_height - 1) as u64;
            let row = floor.max(row.saturating_sub(up)).clamp(trimmed, last);
            self.start_prompt(row);
            self.prompt_pending = false;
        }

        if self.input_pending {
            let row = cursor;
            self.start_input(row, terminal.cursor_x());
            self.input_pending = false;
        }
        self.limit();
    }

    /// The row the cursor is on taken for a prompt, by somebody who saw Return go to a shell that never says its
    /// marks, so the blocks are there anyway, guessed. Nothing when the shell does say them.
    pub fn guess_prompt(&mut self, terminal: &Terminal) {
        if self.seen || terminal.alternate_screen() {
            return;
        }
        let row = terminal.stable_cursor_row();
        let mark = self.mark(row);
        if !mark.prompt {
            mark.prompt = true;
            mark.guessed = true;
            self.serial += 1;
        }
        self.limit();
    }

    /// Rows `from` up to `to` (exclusive, counted from the first row ever written) erased whole (`ESC [ K` from the
    /// first column, `ESC [ 2K`, `ESC [ J`) lose what the marks said of them, or the green and red bars of the commands
    /// before a clear stayed down the side of an empty screen. A prompt that goes is no longer the one an exit code
    /// goes to, so the command that cleared the screen (cls itself) doesn't put a bar back on the blank row it was
    /// typed at.
    pub fn forget_rows(&mut self, from: u64, to: u64) {
        if from >= to {
            return;
        }
        let doomed: Vec<u64> = self.rows.range(from..to).map(|(row, _)| *row).collect();
        if !doomed.is_empty() {
            self.serial += 1;
        }
        self.unsaid.retain(|(typed, _)| !(from..to).contains(typed));
        for row in doomed {
            self.rows.remove(&row);
            if self.last_prompt == Some(row) {
                self.last_prompt = None;
            }
            if self.input_row == Some(row) {
                self.input_row = None;
            }
        }
    }

    /// The screen was cleared from the top (`ESC [ 2J`, not Windows' ConPTY's way of redrawing it from the top with
    /// every line erased): `row` is the first row of the main grid, which is given the mark that ends whatever block
    /// was going above it.
    pub fn mark_cleared(&mut self, row: u64) {
        self.mark(row).cleared = true;
        self.serial += 1;
        self.limit();
    }

    /// Once a tick, after the feed: drops the marks of rows the scrollback let go of, forgets those of the grid above
    /// the last prompt that have nothing left they could be about (the terminal doesn't say what was erased, so this
    /// reads it off the screen, see [`BlockTracker::is_erased`]), and settles late marks that have waited long enough
    /// ([`BlockTracker::settle_if_quiet`]).
    pub fn sync(&mut self, terminal: &Terminal, now_ms: u64) {
        let trimmed = terminal.trimmed_rows();
        if self.rows.range(..trimmed).next().is_some() {
            self.rows = self.rows.split_off(&trimmed);
        }
        self.unsaid.retain(|(typed, _)| *typed >= trimmed);
        if self.last_prompt.is_some_and(|row| row < trimmed) {
            self.last_prompt = None;
        }
        if self.input_row.is_some_and(|row| row < trimmed) {
            self.input_row = None;
        }

        // Only rows of the grid can be erased, and the row of the prompt that waits is left to be written
        let grid_first = trimmed + terminal.scrollback_len() as u64;
        let limit = self
            .last_prompt
            .unwrap_or_else(|| terminal.stable_cursor_row());
        let blank: Vec<u64> = if grid_first < limit {
            self.rows
                .range(grid_first..limit)
                .filter(|(row, mark)| !mark.is_empty() && self.is_erased(terminal, **row, limit))
                .map(|(row, _)| *row)
                .collect()
        } else {
            Vec::new()
        };
        for row in blank {
            self.forget_rows(row, row + 1);
        }

        self.settle_if_quiet(terminal, now_ms);
    }

    /// Whether nothing is left of what the marks of a row are about. A prompt goes down to the row that is typed on
    /// (with none known, to its command's output or the next prompt), an output down to the next prompt. An empty row
    /// alone says nothing, since Git Bash begins its prompt with one and a command can begin what it writes with one.
    fn is_erased(&self, terminal: &Terminal, row: u64, last: u64) -> bool {
        if !row_blank(terminal, row) {
            return false;
        }
        let mark = self.rows.get(&row).copied().unwrap_or_default();
        if mark.input_at != 0 || !(mark.prompt || mark.output) {
            return true;
        }
        let end = self
            .rows
            .range(row + 1..)
            .find_map(|(next, said)| {
                if said.prompt {
                    Some(*next)
                } else if mark.output {
                    None
                } else if said.input_at != 0 {
                    Some(next + 1)
                } else {
                    said.output.then_some(*next)
                }
            })
            .unwrap_or(last + 1);
        (row + 1..end).all(|below| row_blank(terminal, below))
    }

    /// Moves every mark to where a reflow (or anything else that moved rows) put it. `f` is given a marked row
    /// (counted from the first row ever written) and the column what is typed starts at on it (0 for a row with no
    /// input mark) and answers where that is now, or `None` for a mark that is gone. Rows that became one have their
    /// marks joined, the first's input kept. The prompt, the input and the commands waiting for their output follow.
    pub fn relocate(&mut self, mut f: impl FnMut(u64, usize) -> Option<(u64, usize)>) {
        self.serial += 1;
        let old = std::mem::take(&mut self.rows);
        let mut moved: BTreeMap<u64, Option<u64>> = BTreeMap::new();
        for (row, mut mark) in old {
            let column = mark.input_at.saturating_sub(1);
            let Some((now, column)) = f(row, column) else {
                moved.insert(row, None);
                continue;
            };
            if mark.input_at != 0 {
                mark.input_at = column + 1;
            }
            moved.insert(row, Some(now));
            match self.rows.get_mut(&now) {
                Some(joined) => {
                    let input_at = joined.input_at;
                    *joined = joined.with(mark);
                    if input_at != 0 {
                        joined.input_at = input_at;
                    }
                }
                None => {
                    self.rows.insert(now, mark);
                }
            }
        }
        let follow = |row: u64, f: &mut dyn FnMut(u64, usize) -> Option<(u64, usize)>| match moved
            .get(&row)
        {
            Some(now) => *now,
            None => f(row, 0).map(|(now, _)| now),
        };
        self.last_prompt = self.last_prompt.and_then(|row| follow(row, &mut f));
        if let Some(row) = self.input_row {
            match f(row, self.input_column) {
                Some((now, column)) => {
                    self.input_row = Some(now);
                    self.input_column = column;
                }
                None => self.input_row = None,
            }
        }
        let unsaid = std::mem::take(&mut self.unsaid);
        for (typed, next) in unsaid {
            if let (Some(typed), Some(next)) = (follow(typed, &mut f), follow(next, &mut f)) {
                self.unsaid.push((typed, next));
            }
        }
        self.prompt_arrived_at = self.prompt_arrived_at.and_then(|row| follow(row, &mut f));
    }

    /// How many rows carry a mark.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether no row carries a mark.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Goes up with every change of what the tracker holds (a mark taken, settled, forgotten or moved), for whoever
    /// keeps something worked out of the blocks to know it is stale.
    #[must_use]
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// Every block there is, the oldest first, by the rows of the whole (scrollback and grid) of `terminal`. A
    /// block's output row is the one the shell said, or worked out when it never said C (see the module).
    #[must_use]
    pub fn blocks(&self, terminal: &Terminal) -> Vec<CommandBlock> {
        let trimmed = terminal.trimmed_rows();
        let total = terminal.total_rows();
        let last_row = trimmed + total.saturating_sub(1) as u64;

        // The output a command never said: the row after what was typed, the line's wrapped rows and all
        let mut worked_out: BTreeSet<u64> = BTreeSet::new();
        for &(typed, next_prompt) in &self.unsaid {
            if whole(terminal, typed).is_none() {
                continue;
            }
            let mut row = typed;
            while row < last_row && is_wrapped(terminal, row) {
                row += 1;
            }
            row += 1;
            if row < next_prompt {
                worked_out.insert(row);
            }
        }

        let mut marks: BTreeMap<u64, RowMark> = self
            .rows
            .range(trimmed..=last_row)
            .map(|(row, mark)| (*row, *mark))
            .collect();
        for row in worked_out {
            marks.entry(row).or_default().output = true;
        }

        struct Open {
            prompt: u64,
            input: Option<(u64, usize)>,
            output: Option<u64>,
            mark: RowMark,
        }
        let to_whole = |row: u64| usize::try_from(row - trimmed).unwrap_or(usize::MAX);
        let last_used = last_used_row(terminal);
        let close = |open: &Open, end: usize| {
            let prompt = to_whole(open.prompt);
            let input = open
                .input
                .map_or((prompt, 0), |(row, column)| (to_whole(row), column));
            let end = end.max(prompt);
            CommandBlock {
                prompt_row: prompt,
                input_row: input.0,
                input_column: input.1,
                // a C said where the next prompt is was a command that wrote nothing
                output_row: open.output.map(to_whole).filter(|row| *row <= end),
                end_row: end,
                exit: open.mark.exit,
                guessed: open.mark.guessed,
            }
        };

        let mut blocks = Vec::new();
        let mut open: Option<Open> = None;
        for (&row, mark) in &marks {
            // A clear ends the block above it where the screen was blanked, its bar doesn't go on down an empty screen
            if mark.cleared {
                if let Some(done) = open.take() {
                    blocks.push(close(&done, to_whole(row).saturating_sub(1)));
                }
            }
            if mark.prompt {
                if let Some(done) = open.take() {
                    blocks.push(close(&done, to_whole(row).saturating_sub(1)));
                }
                open = Some(Open {
                    prompt: row,
                    input: (mark.input_at != 0).then(|| (row, mark.input_at - 1)),
                    output: mark.output.then_some(row),
                    mark: *mark,
                });
                continue;
            }
            if let Some(current) = open.as_mut() {
                if current.input.is_none() && mark.input_at != 0 {
                    current.input = Some((row, mark.input_at - 1));
                }
                if current.output.is_none() && mark.output {
                    current.output = Some(row);
                }
            }
        }
        if let Some(done) = open.take() {
            blocks.push(close(&done, last_used));
        }
        blocks
    }
}

/// A row of the whole's index for a row counted from the first ever written, `None` for one that isn't there.
fn whole(terminal: &Terminal, row: u64) -> Option<usize> {
    let index = usize::try_from(row.checked_sub(terminal.trimmed_rows())?).ok()?;
    (index < terminal.total_rows()).then_some(index)
}

/// Whether a row is there and its cells pass a test.
fn cells_are(terminal: &Terminal, row: u64, test: impl Fn(&[Cell]) -> bool) -> bool {
    let mut scratch = Row::new(0, CellStyle::default());
    whole(terminal, row)
        .and_then(|row| terminal.view_row(row, &mut scratch))
        .is_some_and(|line| test(&line.cells))
}

fn is_wrapped(terminal: &Terminal, row: u64) -> bool {
    whole(terminal, row).and_then(|row| terminal.row_wrapped(row)) == Some(true)
}

fn row_used(terminal: &Terminal, row: u64) -> bool {
    cells_are(terminal, row, |cells| cells.iter().any(|cell| !cell.is_blank()))
}

fn row_blank(terminal: &Terminal, row: u64) -> bool {
    cells_are(terminal, row, |cells| cells.iter().all(|cell| cell.is_blank()))
}

/// The last row (of the whole) that has anything on it, at least the cursor's.
#[must_use]
pub fn last_used_row(terminal: &Terminal) -> usize {
    let history = terminal.scrollback_len();
    let cursor = terminal.cursor_y();
    let mut last = history + cursor;
    for (y, row) in terminal.grid().iter().enumerate().rev() {
        if y <= cursor {
            break;
        }
        if row.cells.iter().any(|cell| !cell.is_blank()) {
            last = history + y;
            break;
        }
    }
    last
}

/// A row's text from a column on, its blanks at the end left off.
fn push_text(out: &mut String, row: &Row, from: usize) {
    let mut end = row.cells.len();
    while end > from && row.cells[end - 1].is_blank() {
        end -= 1;
    }
    let Some(cells) = row.cells.get(from..end) else {
        return;
    };
    for cell in cells {
        if cell.is_continuation() {
            continue;
        }
        out.push(cell.ch);
        out.push_str(&cell.combining);
    }
}

/// The command typed in a block: what is on its input row from the input's column up to where its output starts,
/// the rows the line wrapped over joined.
#[must_use]
pub fn command_of(terminal: &Terminal, block: &CommandBlock) -> String {
    let last = match block.output_row {
        Some(output) => output.saturating_sub(1),
        None => block.end_row.min(block.input_row),
    };
    let total = terminal.total_rows();
    let mut text = String::new();
    let mut row = block.input_row;
    let mut scratch = Row::new(0, CellStyle::default());
    while row <= last && row < total {
        let Some(line) = terminal.view_row(row, &mut scratch) else {
            break;
        };
        push_text(
            &mut text,
            line,
            if row == block.input_row {
                block.input_column
            } else {
                0
            },
        );
        if !line.wrapped {
            break;
        }
        row += 1;
    }
    text.trim().to_owned()
}

/// What a block's command wrote, every row of its output, the rows a line wrapped over joined. Empty while the
/// block has no output.
#[must_use]
pub fn output_of(terminal: &Terminal, block: &CommandBlock) -> String {
    let Some(start) = block.output_row else {
        return String::new();
    };
    let total = terminal.total_rows();
    let mut text = String::new();
    let mut row = start;
    let mut scratch = Row::new(0, CellStyle::default());
    while row <= block.end_row && row < total {
        let Some(line) = terminal.view_row(row, &mut scratch) else {
            break;
        };
        push_text(&mut text, line, 0);
        if !line.wrapped {
            text.push('\n');
        }
        row += 1;
    }
    text.trim_end().to_owned()
}

/// What the last command that was done wrote: the output of the newest block that has an exit, empty while none has.
#[must_use]
pub fn last_output(terminal: &Terminal, blocks: &[CommandBlock]) -> String {
    blocks
        .iter()
        .rev()
        .find(|block| block.exit.is_some())
        .map(|block| output_of(terminal, block))
        .unwrap_or_default()
}
