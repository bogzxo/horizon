//! The real VT emulator behind the pane: a [`TerminalSource`] over `horizon_terminal::Terminal`.
//!
//! The emulator is the only parser: it reads the byte stream, however it is cut up between reads, and
//! says what is not on its grid (the shell integration marks of FinalTerm, OSC 133, the shell's working
//! directory, the bell, the clipboard, what a shell asks of the program) as [`horizon_terminal::ScreenEvent`]s
//! stamped where its cursor was when the sequence ended. This adapter keeps nothing of the stream, it
//! turns those marks into the command blocks of the scrollback and hands the rest to the pane.

use std::any::Any;
use std::borrow::Cow;
use std::cell::RefCell;

use horizon_terminal as vt;
use horizon_terminal::line_syntax::{BlockTracker, last_used_row};

use super::{
    CommandBlock, MouseMode, SourceEvent, SourceGraphics, TermAttrs, TermCell, TermColor,
    TermCursor, TermModes, TermRow, TermStyle, TerminalPalette, TerminalSource, UnderlineKind,
};

/// `horizon_terminal::Terminal` as the pane's source. The shell's marks are kept by one
/// [`BlockTracker`], which is also what works the blocks out of them, so there is one account of
/// what the shell said.
pub struct EmulatorSource {
    terminal: vt::Terminal,
    tracker: BlockTracker,
    said: Vec<SourceEvent>,
    /// Counts the resizes, which change what a block is on the screen without the marks changing,
    /// added to the tracker's own count for the blocks built over them to know when they are stale.
    resizes: u64,
    /// The last time the pane said, in milliseconds, for the marks that wait on a quiet moment.
    now_ms: u64,
    /// The row of the scrollback that was read last, written over by the next one.
    row_scratch: RefCell<vt::Row>,
}

impl EmulatorSource {
    /// A fresh emulator of this many columns and rows.
    #[must_use]
    pub fn new(columns: usize, rows: usize) -> Self {
        Self::with_terminal(vt::Terminal::new(columns, rows))
    }

    /// Wrap an emulator that already holds a screen.
    #[must_use]
    pub fn with_terminal(terminal: vt::Terminal) -> Self {
        Self {
            terminal,
            tracker: BlockTracker::new(),
            said: Vec::new(),
            resizes: 0,
            now_ms: 0,
            row_scratch: RefCell::new(vt::Row::new(0, vt::CellStyle::default())),
        }
    }

    /// The marks the shell has said and the blocks they make.
    #[must_use]
    pub fn tracker(&self) -> &BlockTracker {
        &self.tracker
    }

    /// Marks that come ahead of the text they are about (Windows' ConPTY), see [`BlockTracker::set_late_marks`].
    pub fn set_late_marks(&mut self, late: bool) {
        self.tracker.set_late_marks(late);
    }

    /// Time passing, for the marks that wait to be settled once the shell has gone quiet: a tick count in
    /// milliseconds from any steady start. Does nothing when no mark waits.
    pub fn sync_blocks(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
        if self.tracker.marks_seen() {
            self.tracker.sync(&self.terminal, now_ms);
        }
    }

    /// A line was given to a shell that never says its marks: the row the cursor is on is taken for its prompt.
    pub fn guess_prompt(&mut self) {
        self.tracker.guess_prompt(&self.terminal);
    }

    #[must_use]
    pub fn terminal(&self) -> &vt::Terminal {
        &self.terminal
    }

    pub fn terminal_mut(&mut self) -> &mut vt::Terminal {
        &mut self.terminal
    }

    #[must_use]
    pub fn into_terminal(self) -> vt::Terminal {
        self.terminal
    }

    /// Rows pushed out of the scrollback by its limit, so a stable row maps to a current one.
    fn trimmed(&self) -> u64 {
        self.terminal.trimmed_rows()
    }

    /// What the emulator said since the last read: the shell's marks go to the tracker, the rest is the
    /// pane's to take.
    fn absorb(&mut self) {
        for event in self.terminal.take_events() {
            self.tracker.track_with(&event, self.now_ms, &self.terminal);
            match event {
                vt::ScreenEvent::Bell => self.said.push(SourceEvent::Bell),
                vt::ScreenEvent::Clipboard(text) => self.said.push(SourceEvent::Clipboard(text)),
                vt::ScreenEvent::Request(text) => self.said.push(SourceEvent::Request(text)),
                // The marks are the tracker's, and the folder is read off the emulator when asked
                vt::ScreenEvent::Mark { .. } | vt::ScreenEvent::WorkingDirectory(_) => {}
            }
        }
    }

    /// Where each logical line (a row and the wrapped rows that continue it) starts, counted
    /// over the scrollback and then the screen.
    fn line_starts(&self) -> (Vec<usize>, usize) {
        let rows = (0..).map_while(|index| self.terminal.row_wrapped(index));
        let mut starts = Vec::new();
        let mut previous_wrapped = false;
        let mut total = 0;
        for (index, wrapped) in rows.enumerate() {
            if index == 0 || !previous_wrapped {
                starts.push(index);
            }
            previous_wrapped = wrapped;
            total = index + 1;
        }
        (starts, total)
    }

    /// The logical line a row is on.
    fn line_of(starts: &[usize], row: usize) -> usize {
        starts
            .partition_point(|start| *start <= row)
            .saturating_sub(1)
    }

    /// Resizes and carries the command marks over the reflow: each is kept as the logical
    /// line it was on and how far into it, then put at the same place in the rewrapped line.
    /// The line the cursor is on anchors the two layouts, since lines that scrolled out of
    /// the history or blank ones under the cursor are the only ones the reflow drops.
    fn resize_keeping_marks(&mut self, columns: usize, rows: usize) {
        self.resizes += 1;
        if self.terminal.alternate_screen() || self.tracker.is_empty() {
            // The main screen is out of reach behind the alternate one, and there is
            // nothing to keep in an empty one.
            if self.terminal.alternate_screen() {
                self.tracker.relocate(|_, _| None);
            }
            self.terminal.resize(columns, rows);
            return;
        }
        let old_columns = self.terminal.cols().max(1);
        let (old_starts, old_total) = self.line_starts();
        let old_trim = self.trimmed();
        let old_cursor = self.terminal.scrollback_len() + self.terminal.cursor_y();
        let cursor_line = Self::line_of(&old_starts, old_cursor);
        let locate = |stable: u64, column: usize| -> Option<(usize, usize)> {
            let row = usize::try_from(stable.checked_sub(old_trim)?).ok()?;
            if row >= old_total {
                return None;
            }
            let line = Self::line_of(&old_starts, row);
            Some((line, (row - old_starts[line]) * old_columns + column))
        };
        self.terminal.resize(columns, rows);

        let new_columns = self.terminal.cols().max(1);
        let (new_starts, new_total) = self.line_starts();
        let new_trim = self.trimmed();
        let new_cursor = self.terminal.scrollback_len() + self.terminal.cursor_y();
        let new_cursor_line = Self::line_of(&new_starts, new_cursor);
        let shift = cursor_line as isize - new_cursor_line as isize;
        let relocate = |(line, offset): (usize, usize)| -> Option<(u64, usize)> {
            let line = usize::try_from(line as isize - shift).ok()?;
            let start = *new_starts.get(line)?;
            let end = new_starts.get(line + 1).copied().unwrap_or(new_total);
            let height = end.saturating_sub(start).max(1);
            let into = (offset / new_columns).min(height - 1);
            let column = (offset - into * new_columns).min(new_columns - 1);
            Some(((start + into) as u64 + new_trim, column))
        };
        // Each mark, and the prompt and the input the tracker follows, is where it was in the old layout and
        // goes to the same place in the new one. A line that scrolled out of the history is gone.
        self.tracker
            .relocate(|row, column| relocate(locate(row, column)?));
    }
}

fn convert_color(color: vt::TerminalColor) -> TermColor {
    match color.kind() {
        vt::ColorKind::Default => TermColor::Default,
        vt::ColorKind::Indexed => TermColor::Indexed(color.index()),
        vt::ColorKind::Rgb => TermColor::Rgb(color.r(), color.g(), color.b()),
    }
}

pub(crate) fn convert_style(style: &vt::CellStyle) -> TermStyle {
    TermStyle {
        fg: convert_color(style.foreground),
        bg: convert_color(style.background),
        underline_color: convert_color(style.underline_color),
        attrs: TermAttrs(style.attributes.bits()),
        underline: match style.underline {
            vt::UnderlineStyle::None => UnderlineKind::None,
            vt::UnderlineStyle::Single => UnderlineKind::Single,
            vt::UnderlineStyle::Double => UnderlineKind::Double,
            vt::UnderlineStyle::Curly => UnderlineKind::Curly,
            vt::UnderlineStyle::Dotted => UnderlineKind::Dotted,
            vt::UnderlineStyle::Dashed => UnderlineKind::Dashed,
        },
        link: style.link,
    }
}

/// Writes a row over another one, whose cells are used again.
fn convert_row_into(row: &vt::Row, out: &mut TermRow) {
    out.wrapped = row.wrapped;
    out.cells.resize_with(row.cells.len(), TermCell::default);
    // Next to each other cells mostly look the same.
    let mut last: Option<(&vt::CellStyle, TermStyle)> = None;
    for (cell, out) in row.cells.iter().zip(&mut out.cells) {
        let style = match last {
            Some((from, style)) if *from == cell.style => style,
            _ => convert_style(&cell.style),
        };
        last = Some((&cell.style, style));
        out.ch = cell.ch;
        out.combining.clone_from(&cell.combining);
        out.style = style;
    }
}

fn convert_row(row: &vt::Row) -> TermRow {
    let mut out = TermRow::default();
    convert_row_into(row, &mut out);
    out
}

impl TerminalSource for EmulatorSource {
    fn marks_serial(&self) -> u64 {
        self.tracker.serial() + self.resizes
    }

    fn settle_marks(&mut self) {
        self.tracker.settle(&self.terminal);
    }

    fn guess_prompt(&mut self) {
        self.tracker.guess_prompt(&self.terminal);
    }

    fn rows_trimmed(&self) -> u64 {
        self.trimmed()
    }

    fn columns(&self) -> usize {
        self.terminal.cols()
    }

    fn rows(&self) -> usize {
        self.terminal.rows()
    }

    fn scrollback_len(&self) -> usize {
        self.terminal.scrollback_len()
    }

    fn row(&self, index: usize) -> Option<Cow<'_, TermRow>> {
        self.terminal
            .row_at(index)
            .map(|row| Cow::Owned(convert_row(row)))
    }

    fn view_row<'a>(&'a self, index: usize, scratch: &'a mut TermRow) -> Option<&'a TermRow> {
        let mut read = self.row_scratch.borrow_mut();
        convert_row_into(self.terminal.view_row(index, &mut read)?, scratch);
        Some(scratch)
    }

    fn cursor(&self) -> TermCursor {
        let shape = TermCursor::from_decscusr(self.terminal.cursor_shape(), 0, 0, true);
        TermCursor {
            x: self.terminal.cursor_x(),
            y: self.terminal.cursor_y(),
            visible: self.terminal.cursor_visible(),
            shape: shape.shape,
            blinking: shape.blinking,
        }
    }

    fn modes(&self) -> TermModes {
        TermModes {
            application_cursor_keys: self.terminal.application_cursor_keys(),
            bracketed_paste: self.terminal.bracketed_paste(),
            focus_events: self.terminal.focus_events_enabled(),
            alternate_screen: self.terminal.alternate_screen(),
            reverse_video: self.terminal.reverse_video(),
            mouse: match self.terminal.mouse_mode() {
                vt::MouseMode::None => MouseMode::None,
                vt::MouseMode::X10 => MouseMode::X10,
                vt::MouseMode::Presses => MouseMode::Presses,
                vt::MouseMode::Drags => MouseMode::Drags,
                vt::MouseMode::Motion => MouseMode::Motion,
            },
            mouse_sgr: self.terminal.mouse_sgr(),
            keyboard_flags: self.terminal.keyboard_flags(),
        }
    }

    fn resize(&mut self, columns: usize, rows: usize) {
        if columns == self.terminal.cols() && rows == self.terminal.rows() {
            return;
        }
        self.resize_keeping_marks(columns, rows);
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.terminal.feed(bytes);
        self.absorb();
        // What the scrollback let go of and the rows a clear emptied. Only what was said changes the tracker, so a pane
        // that is not written to does no work.
        if self.tracker.marks_seen() {
            self.tracker.sync(&self.terminal, self.now_ms);
        }
    }

    fn take_events(&mut self) -> Vec<SourceEvent> {
        std::mem::take(&mut self.said)
    }

    fn synchronized_output(&self) -> bool {
        self.terminal.synchronized_output()
    }

    fn graphics(&self) -> Option<SourceGraphics<'_>> {
        let store = self.terminal.graphics();
        // A placement's row counts from the first row ever written on the main screen, the whole
        // counts from the oldest row kept: the rows the scrollback lost are the difference
        let base = i64::try_from(self.terminal.graphics_base_row()).unwrap_or(i64::MAX);
        let scrollback = i64::try_from(self.terminal.scrollback_len()).unwrap_or(i64::MAX);
        Some(SourceGraphics {
            store,
            row_offset: scrollback.saturating_sub(base),
        })
    }

    fn set_cell_pixels(&mut self, width: f32, height: f32) {
        self.terminal.set_cell_pixels(width, height);
    }

    fn set_colors(&mut self, palette: &TerminalPalette) {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        let rgb = |c: horizon_core::Color| [byte(c.r), byte(c.g), byte(c.b)];
        self.terminal.set_colors(vt::ScreenColors {
            foreground: rgb(palette.foreground),
            background: rgb(palette.background),
            cursor: rgb(palette.cursor),
            ansi: palette.ansi.map(rgb),
        });
    }

    fn take_responses(&mut self) -> Vec<u8> {
        self.terminal.take_responses().into_bytes()
    }

    fn title(&self) -> &str {
        self.terminal.title()
    }

    fn link_url(&self, id: u16) -> Option<String> {
        self.terminal
            .links()
            .get(usize::from(id))
            .filter(|url| !url.is_empty())
            .cloned()
    }

    fn blocks(&self) -> Vec<CommandBlock> {
        self.tracker.blocks(&self.terminal)
    }

    fn marks_seen(&self) -> bool {
        self.tracker.marks_seen()
    }

    fn last_used_row(&self) -> usize {
        last_used_row(&self.terminal)
    }

    fn at_prompt(&self) -> bool {
        self.tracker.at_prompt() && !self.terminal.alternate_screen()
    }

    fn input_start(&self) -> Option<(usize, usize)> {
        self.tracker.input(&self.terminal)
    }

    fn working_directory(&self) -> Option<String> {
        self.terminal.working_directory().map(str::to_owned)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
