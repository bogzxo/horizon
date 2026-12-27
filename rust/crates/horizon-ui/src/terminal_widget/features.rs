//! What the pane does beyond drawing a grid, the part of the C# terminal that knows the marks and the screen:
//!
//! - **Dropped files** (`TerminalDroppedPaths`, `TerminalView.PastePaths`): the paths a host hands over, typed at the
//!   prompt quoted as the shell reads them, never run. See [`TerminalWidget::drop_paths`].
//! - **Ligatures** (`TerminalLigatures`): the font's ligatures on or off, and the one under the cursor cut back into
//!   its characters.
//! - **Smart blocks** (`TerminalSmartBlocks`): a command's output folded to its prompt line, how long a command took,
//!   and the header that stays on top while a long output is read, with the actions of a block.
//! - **The minimap** (`TerminalView.Minimap`): the scrollback drawn small down the right, with a slider to drag.
//!
//! The rules (quoting, folding, the map's geometry) are in `horizon_terminal`, with their tests. This is what ties them to
//! the pane: the cells they are drawn over, the pointer, the clock and the actions it tells the host of.

use std::cell::{Cell as StdCell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_terminal::dropped::{self, Quoting};
use horizon_terminal::minimap::{self, Bar, Ink, MapView, Press};
use horizon_terminal::smart_blocks::{
    BlockAction, BlockActionKind, BlockId, CommandBlock, SmartBlockState, StickyHeader,
};

use super::ligatures::{LigatureRun, TerminalLigatures};
use super::{
    Action, EventCtx, SCROLL_BAR_WIDTH, TermAttrs, TermCell, TerminalPalette, TerminalWidget,
};

/// What a block's header or sticky bar asks of the host, `terminal.block:` then the action's name
/// ([`BlockActionKind::name`]), a colon and the prompt row of the block. Only `rerun` and `ask_agent_to_fix` are the
/// host's to do: the pane copies and folds by itself. Nothing is ever run by the pane.
pub const ACTION_BLOCK_PREFIX: &str = "terminal.block:";

/// How many of the newest blocks are looked at for a start or an end every time the shell says a mark.
const RECENT_BLOCKS: usize = 8;

/// The look and the behaviours of this file in one place, for a host that has them in its settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FeatureSettings {
    /// The minimap down the right (`terminal_minimap`), off unless the host turns it on.
    pub minimap: bool,
    /// Ligatures of the font (`terminal_ligatures`), on.
    pub ligatures: bool,
    /// The ligature under the cursor cut back into its characters, on.
    pub split_ligatures_at_cursor: bool,
    /// Folding, durations and the sticky header, on.
    pub smart_blocks: bool,
    /// How dropped paths are quoted, `None` to follow the shell the pane was started with.
    pub shell_quoting: Option<Quoting>,
}

impl Default for FeatureSettings {
    fn default() -> Self {
        Self {
            minimap: false,
            ligatures: true,
            split_ligatures_at_cursor: true,
            smart_blocks: true,
            shell_quoting: None,
        }
    }
}

/// The bars of the rows of the scrollback, worked out once and kept until the colours or the width change. A terminal
/// printing fast goes through the cells of the few rows at the bottom and not the thousands above them.
#[derive(Default)]
struct BarCache {
    palette: Option<TerminalPalette>,
    reverse: bool,
    columns: usize,
    history: usize,
    rows: HashMap<u64, Vec<Bar<Color>>>,
}

/// The state of this file's behaviours, one field of the pane.
pub(super) struct Features {
    quoting: Quoting,
    quoting_chosen: bool,
    /// See [`transport::loses_a_letter`](super::transport::loses_a_letter).
    loses_a_letter: bool,
    drag: Option<usize>,

    ligatures: bool,
    split_at_cursor: bool,
    shaping: RefCell<Option<(usize, bool, Font)>>,

    minimap: bool,
    earned: bool,
    dragging: bool,
    grab: f32,
    scale: StdCell<f32>,
    rows_drawn: StdCell<usize>,
    first_row: StdCell<usize>,
    cache: RefCell<BarCache>,
    /// The header and the badges as last laid out, kept while nothing they read has changed.
    overlay: RefCell<OverlayCache>,

    smart_blocks: bool,
    smart: SmartBlockState,
    pub(super) blocks: Vec<CommandBlock>,
    pub(super) hidden: Vec<(usize, usize)>,
    clock: f64,
    key: Option<(u64, u64, usize, usize, usize)>,
    skip_before: Option<BlockId>,
}

impl Default for Features {
    fn default() -> Self {
        Self {
            quoting: dropped::quoting_of("", ""),
            quoting_chosen: false,
            loses_a_letter: false,
            drag: None,
            ligatures: true,
            split_at_cursor: true,
            shaping: RefCell::new(None),
            minimap: false,
            earned: false,
            dragging: false,
            grab: 0.0,
            scale: StdCell::new(1.0),
            rows_drawn: StdCell::new(0),
            first_row: StdCell::new(0),
            cache: RefCell::new(BarCache::default()),
            overlay: RefCell::new(OverlayCache::default()),
            smart_blocks: true,
            smart: SmartBlockState::new(),
            blocks: Vec::new(),
            hidden: Vec::new(),
            clock: 0.0,
            key: None,
            skip_before: None,
        }
    }
}

impl Features {
    /// A new source has none of the old one's rows: nothing kept of them is true of it.
    pub(super) fn reset_for_source(&mut self) {
        self.smart = SmartBlockState::new();
        self.blocks.clear();
        self.hidden.clear();
        self.key = None;
        self.skip_before = None;
        self.earned = false;
        self.dragging = false;
        *self.cache.borrow_mut() = BarCache::default();
        *self.overlay.borrow_mut() = OverlayCache::default();
        self.rows_drawn.set(0);
    }

    pub(super) fn minimap_dragging(&self) -> bool {
        self.dragging
    }

    pub(super) fn stop_minimap_drag(&mut self) {
        self.dragging = false;
    }
}

/// What the header and the badges were laid out from: when none of it has changed they are the same, so a frame
/// builds none of their text and lists again.
#[derive(Clone, Copy, PartialEq)]
struct OverlayKey {
    bounds: [u32; 4],
    top: usize,
    scrolled: usize,
    columns: usize,
    rows: usize,
    font: usize,
    px: u32,
    blocks: Option<(u64, u64, usize, usize, usize)>,
    smart: u64,
    smart_blocks: bool,
    /// Half seconds of the pane's clock while a header can be showing a running time.
    bucket: u64,
}

#[derive(Default)]
struct OverlayCache {
    key: Option<OverlayKey>,
    badges: Vec<Badge>,
    sticky: Option<StickyLayout>,
}

/// A header's buttons laid out: where each is, and what it does.
pub(super) struct StickyLayout {
    header: StickyHeader,
    rect: Rect,
    pub(super) buttons: Vec<(Rect, BlockAction)>,
    command: String,
    command_at: Vec2,
    duration_at: Option<(String, Vec2)>,
    px: f32,
}

/// The "[+ N lines collapsed]" badge on a folded block's prompt row.
pub(super) struct Badge {
    pub(super) rect: Rect,
    text: String,
    pub(super) block: CommandBlock,
}

impl TerminalWidget {
    /* Dropped files */

    /// How the paths dropped on the pane are quoted. A pane started with [`TerminalWidget::spawn_process`] takes the
    /// quoting of the shell it started, the system's usual one otherwise.
    pub fn set_shell_quoting(&mut self, quoting: Quoting) {
        self.features.quoting = quoting;
        self.features.quoting_chosen = true;
    }

    /// How dropped paths are quoted for the shell of the pane.
    #[must_use]
    pub fn shell_quoting(&self) -> Quoting {
        self.features.quoting
    }

    /// Tells the pane which shell it has by the profile that started it, an id (`wsl-ubuntu`, `cmd`) and the command.
    /// What the dropped paths are quoted for, unless [`set_shell_quoting`](Self::set_shell_quoting) said otherwise.
    pub fn set_shell_command(&mut self, id: &str, command: &str) {
        self.features.loses_a_letter = super::transport::loses_a_letter(command);
        if !self.features.quoting_chosen {
            self.features.quoting = dropped::quoting_of(id, command);
        }
    }

    pub(super) const fn loses_a_letter(&self) -> bool {
        self.features.loses_a_letter
    }

    /// Files dropped on the pane: their paths typed at the shell's prompt quoted the way it quotes, each followed by a
    /// space, as a paste (so between the marks of a bracketed one when the program asked). A newline is never typed,
    /// so a drop is put at the prompt and never run. Returns whether anything was typed: not for no paths, paths a
    /// shell can't be told safely (see [`horizon_terminal::dropped::typed`]), or a pane whose program has ended.
    ///
    /// A host that is told of a file dropped on its window (the engine's `file_dropped`) calls this on the pane the
    /// drop landed on, or on the one with the keyboard when the platform didn't say where, and gives that pane the
    /// focus. [`set_drag_hover`](Self::set_drag_hover) says what letting go would do while the files are held.
    pub fn drop_paths<S: AsRef<str>>(&mut self, paths: impl IntoIterator<Item = S>) -> bool {
        self.features.drag = None;
        if self.ended_with().is_some() {
            return false;
        }
        let text = dropped::typed(paths, self.features.quoting);
        if text.is_empty() {
            return false;
        }
        self.paste(&text);
        true
    }

    /// One file dropped, as the platform reports them, a path at a time. A path that isn't text can't be typed, and
    /// isn't (nothing is typed in place of it).
    pub fn drop_path(&mut self, path: &Path) -> bool {
        match path.to_str() {
            Some(path) => self.drop_paths([path]),
            None => {
                self.features.drag = None;
                false
            }
        }
    }

    /// Files held over the pane, how many, or `None` once they are let go of or dragged away. The pane says what
    /// dropping them would do: a line round it, and "Paste 2 paths into PowerShell".
    pub fn set_drag_hover(&mut self, files: Option<usize>) {
        self.features.drag = files.filter(|count| *count > 0);
    }

    /// How many files are held over the pane.
    #[must_use]
    pub fn drag_hover(&self) -> Option<usize> {
        self.features.drag
    }

    /* Ligatures */

    /// Whether the font's ligatures are drawn (default true). A font without any, as the default Hack, is not changed
    /// by this; the `=>` and `->` of Inter are.
    pub fn set_ligatures(&mut self, enabled: bool) {
        self.features.ligatures = enabled;
    }

    #[must_use]
    pub fn ligatures(&self) -> bool {
        self.features.ligatures
    }

    /// Whether the ligature the cursor is on is drawn as its characters (default true).
    pub fn set_split_ligatures_at_cursor(&mut self, enabled: bool) {
        self.features.split_at_cursor = enabled;
    }

    #[must_use]
    pub fn split_ligatures_at_cursor(&self) -> bool {
        self.features.split_at_cursor
    }

    /// The pane's font shaped with its ligatures on or off. Made once and kept for as long as the font and the setting
    /// are the same, as a font made by `Font::with_features` starts with an empty cache of shaped text.
    pub(super) fn shaping_font(&self) -> Font {
        let wanted = self.features.ligatures;
        let id = self.font.id();
        if let Some((kept_id, kept_for, font)) = &*self.features.shaping.borrow()
            && *kept_id == id
            && *kept_for == wanted
        {
            return font.clone();
        }
        let font = TerminalLigatures::font_for(&self.font, wanted);
        *self.features.shaping.borrow_mut() = Some((id, wanted, font.clone()));
        font
    }

    /// The column the cursor is on in a row, for the ligature under it to be cut: only the row it is on, with the view
    /// at the bottom and the cursor showing.
    pub(super) fn ligature_cursor(&self, abs: usize) -> Option<usize> {
        if !self.features.ligatures || !self.features.split_at_cursor || self.scrolled() != 0 {
            return None;
        }
        let cursor = self.source.cursor();
        (cursor.visible && abs == self.source.scrollback_len() + cursor.y).then_some(cursor.x)
    }

    /// The ligatures of a row of the whole as the pane draws it: the runs of plain cells one to a column (wide
    /// characters and the rest cut them), with the one under the cursor cut when the cursor is on the row.
    #[must_use]
    pub fn ligature_runs(&self, abs: usize) -> Vec<LigatureRun> {
        let Some(row) = self.source.row(abs) else {
            return Vec::new();
        };
        let mut runs = Vec::new();
        let mut text = String::new();
        let mut start = 0;
        let flush = |text: &mut String, start: usize, runs: &mut Vec<LigatureRun>| {
            if text.is_empty() {
                return;
            }
            let cursor = self
                .ligature_cursor(abs)
                .filter(|c| (start..start + text.chars().count()).contains(c))
                .map(|c| c - start);
            let found = TerminalLigatures::shape_row(
                text,
                cursor,
                self.features.ligatures,
                self.features.split_at_cursor,
                &self.font,
                self.font_size,
            );
            runs.extend(found.into_iter().map(|run| LigatureRun {
                start: run.start + start,
                length: run.length,
            }));
            text.clear();
        };
        for (column, cell) in row.cells.iter().enumerate() {
            if cell.style.has(TermAttrs::CONTINUATION) {
                continue;
            }
            if plain(cell) {
                if text.is_empty() {
                    start = column;
                }
                text.push(cell.ch);
            } else {
                flush(&mut text, start, &mut runs);
            }
        }
        flush(&mut text, start, &mut runs);
        runs
    }

    /// Everything of this file at once from a host's settings.
    pub fn apply_features(&mut self, settings: &FeatureSettings) {
        self.set_minimap(settings.minimap);
        self.set_ligatures(settings.ligatures);
        self.set_split_ligatures_at_cursor(settings.split_ligatures_at_cursor);
        self.set_smart_blocks(settings.smart_blocks);
        if let Some(quoting) = settings.shell_quoting {
            self.set_shell_quoting(quoting);
        }
    }

    /* Smart blocks */

    /// Whether blocks fold, are timed and have a sticky header (default true).
    pub fn set_smart_blocks(&mut self, enabled: bool) {
        self.features.smart_blocks = enabled;
        self.refresh_blocks(true);
    }

    #[must_use]
    pub fn smart_blocks(&self) -> bool {
        self.features.smart_blocks
    }

    /// What tells a block from another, the row its prompt is on counted from the first row ever written, so a fold
    /// stays on its block as the oldest rows are dropped.
    fn block_id(&self, block: &CommandBlock) -> BlockId {
        block.prompt_row as BlockId + self.source.rows_trimmed()
    }

    /// Whether the rows of a block's output can fold: those that are in the scrollback, whole. The rows of the screen
    /// are the program's, and what is hidden of them couldn't be typed at.
    fn foldable(&self, block: &CommandBlock) -> bool {
        let total = self.source.scrollback_len() + self.source.rows();
        SmartBlockState::body_row_range(block, total)
            .is_some_and(|(_, end)| end < self.source.scrollback_len())
    }

    /// Folds the output of a block to its prompt line, or opens it again. The new state: folded. False, and nothing
    /// done, for a block that can't fold (it has no output, or its output is still on the screen).
    pub fn toggle_block_collapse(&mut self, block: &CommandBlock) -> bool {
        if !self.features.smart_blocks || !self.foldable(block) {
            return false;
        }
        let id = self.block_id(block);
        let folded = self.features.smart.toggle_collapse(id);
        self.refresh_blocks(true);
        folded
    }

    /// Folds every block that can.
    pub fn collapse_all_blocks(&mut self) {
        self.features.smart.collapse_all();
        self.refresh_blocks(true);
    }

    /// Opens every folded block.
    pub fn expand_all_blocks(&mut self) {
        self.features.smart.expand_all();
        self.refresh_blocks(true);
    }

    /// Whether a block is folded away.
    #[must_use]
    pub fn block_collapsed(&self, block: &CommandBlock) -> bool {
        self.features.smart.is_collapsed(self.block_id(block))
            && self
                .features
                .smart
                .collapsed_line_count_at_prompt(block.prompt_row)
                > 0
    }

    /// The rows of the whole that folding hides, first and last, the first first.
    #[must_use]
    pub fn hidden_rows(&self) -> &[(usize, usize)] {
        &self.features.hidden
    }

    /// How long a command took, or has so far if it is running. `None` for one the pane didn't see start.
    #[must_use]
    pub fn block_duration(&self, block: &CommandBlock) -> Option<Duration> {
        self.features
            .smart
            .duration(self.block_id(block), self.features.clock)
    }

    /// What can be done with a block: copying what it ran or wrote, running it again, folding it, asking an agent to
    /// fix a failure.
    #[must_use]
    pub fn block_actions(&self, block: &CommandBlock) -> Vec<BlockAction> {
        self.features
            .smart
            .actions_of(block, Some(self.block_id(block)))
    }

    /// The command typed in a block, what is on its input row from the input's column up to where its output starts.
    #[must_use]
    pub fn command_of(&self, block: &CommandBlock) -> String {
        let total = self.source.scrollback_len() + self.source.rows();
        let last = match block.output_row {
            Some(output) => output.saturating_sub(1),
            None => block.end_row.min(block.input_row),
        };
        let mut text = String::new();
        for row in block.input_row..=last {
            if row >= total {
                break;
            }
            let Some(line) = self.source.row(row) else {
                break;
            };
            let from = if row == block.input_row {
                block.input_column
            } else {
                0
            };
            text.push_str(&line.text(from, usize::MAX, !line.wrapped));
            if !line.wrapped {
                break;
            }
        }
        text.trim().to_owned()
    }

    /// What a block's command wrote, every row of its output, the rows a line wrapped over joined.
    #[must_use]
    pub fn output_of(&self, block: &CommandBlock) -> String {
        let Some(first) = block.output_row else {
            return String::new();
        };
        let total = self.source.scrollback_len() + self.source.rows();
        let mut text = String::new();
        for row in first..=block.end_row {
            if row >= total {
                break;
            }
            let Some(line) = self.source.row(row) else {
                break;
            };
            text.push_str(&line.text(0, usize::MAX, !line.wrapped));
            if !line.wrapped {
                text.push('\n');
            }
        }
        text.trim_end().to_owned()
    }

    /// The header kept on top of the view while the output of a long command is read and its own prompt is above:
    /// what the pane paints, for a host that wants to say the same elsewhere. `None` at the bottom, at a prompt, or
    /// with blocks off.
    #[must_use]
    pub fn sticky_header(&self) -> Option<StickyHeader> {
        if !self.features.smart_blocks
            || self.source.modes().alternate_screen
            || self.scrolled() == 0
            || self.features.blocks.is_empty()
        {
            return None;
        }
        let trimmed = self.source.rows_trimmed();
        let top = self.view_top();
        let id_of = move |block: &CommandBlock, _: usize| block.prompt_row as BlockId + trimmed;
        self.features.smart.sticky_header(
            &self.features.blocks,
            top,
            Some(&|block: &CommandBlock| self.command_of(block)),
            &id_of,
            self.features.clock,
        )
    }

    /// What the pane keeps of the blocks when the shell has said something, the rows have moved or the size changed:
    /// when each command started and finished, which rows are folded away, the blocks as the header and the map read
    /// them. Costs nothing when none of it changed.
    pub(super) fn refresh_blocks(&mut self, force: bool) {
        let scrollback = self.source.scrollback_len();
        let total = scrollback + self.source.rows();
        let trimmed = self.source.rows_trimmed();
        // The rows that scroll into history don't move any row of the whole, so the blocks are the same until something
        // is said or the view is up in them
        let key = (
            self.source.marks_serial(),
            trimmed,
            self.source.columns(),
            self.source.rows(),
            if self.scrolled > 0 { scrollback } else { 0 },
        );
        if !force && self.features.key == Some(key) {
            return;
        }
        self.features.key = Some(key);

        let blocks = if self.source.marks_seen() {
            self.source.blocks()
        } else {
            Vec::new()
        };
        self.time_blocks(&blocks, trimmed);

        let foldable: Vec<CommandBlock> = blocks
            .iter()
            .copied()
            .filter(|b| {
                self.features.smart_blocks
                    && SmartBlockState::body_row_range(b, total)
                        .is_some_and(|(_, end)| end < scrollback)
            })
            .collect();
        let id_of = move |block: &CommandBlock, _: usize| block.prompt_row as BlockId + trimmed;
        self.features
            .smart
            .update_projection_by(&foldable, total, &id_of);
        self.features.smart.forget_before(trimmed as BlockId);
        self.features.hidden = if self.features.smart_blocks {
            self.features.smart.hidden_ranges()
        } else {
            Vec::new()
        };
        self.features.blocks = blocks;
    }

    /// Notes when the newest commands started (their output began) and finished (their exit was said).
    fn time_blocks(&mut self, blocks: &[CommandBlock], trimmed: u64) {
        let id_of = |block: &CommandBlock| block.prompt_row as BlockId + trimmed;
        // What had already run when the pane first saw the marks has no start the pane saw
        if self.features.skip_before.is_none() && !blocks.is_empty() {
            let known = blocks
                .iter()
                .rev()
                .find(|b| b.output_row.is_some())
                .map_or(0, |b| id_of(b) + 1);
            self.features.skip_before = Some(known);
        }
        let skip = self.features.skip_before.unwrap_or(0);
        let now = self.features.clock;
        for block in blocks.iter().rev().take(RECENT_BLOCKS) {
            let id = id_of(block);
            if id < skip {
                continue;
            }
            let smart = &mut self.features.smart;
            if block.output_row.is_some() && smart.start_time(id).is_none() {
                smart.record_start(id, now);
            }
            if block.exit.is_some()
                && smart.end_time(id).is_none()
                && smart.start_time(id).is_some()
            {
                smart.record_finish(id, now);
            }
        }
    }

    /// Tells the pane its shell's marks come ahead of the text they are about, as they do over Windows' ConPTY, so they
    /// are settled where the text puts the cursor once the shell has gone quiet. A no-op over a source that is not the
    /// emulator.
    pub fn set_late_marks(&mut self, late: bool) {
        if let Some(emulator) = self.emulator_mut() {
            emulator.set_late_marks(late);
        }
    }

    /// The pane's own work every tick: the clock the durations read, the blocks, and the minimap's coming up.
    pub(super) fn features_tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.features.clock += f64::from(dt);
        // The marks that came ahead of their text wait for the shell to go quiet, and that is told by this clock
        let now_ms = (self.features.clock * 1000.0) as u64;
        if let Some(emulator) = self.emulator_mut() {
            emulator.sync_blocks(now_ms);
        }
        self.refresh_blocks(false);
        let earned = minimap::keeps_earned(
            self.features.earned,
            self.source.scrollback_len(),
            self.source.rows(),
            self.source.modes().alternate_screen,
        );
        if earned != self.features.earned {
            self.features.earned = earned;
            if self.features.minimap {
                ctx.redraw();
            }
        }
        // A running command's time on the header goes on
        if self.features.smart_blocks && self.scrolled() > 0 {
            let running = self.with_overlay(ctx.bounds, |cache| {
                cache.sticky.as_ref().is_some_and(|sticky| {
                    sticky.header.duration.is_some()
                        && self
                            .features
                            .smart
                            .end_time(sticky.header.block_id)
                            .is_none()
                })
            });
            if running {
                ctx.redraw_after(0.5);
            }
        }
    }

    /* Folded rows, between the rows of the whole and the rows of the view */

    /// The first row at or after `row` that isn't folded away.
    pub(super) fn skip_hidden(&self, mut row: usize) -> usize {
        for &(first, last) in &self.features.hidden {
            if row < first {
                break;
            }
            if row <= last {
                row = last + 1;
            }
        }
        row
    }

    /// The visible row before `row` (one that isn't folded away), `None` when there is none.
    fn visible_before(&self, row: usize) -> Option<usize> {
        let mut at = row.checked_sub(1)?;
        loop {
            match self
                .features
                .hidden
                .iter()
                .find(|&&(first, last)| first <= at && at <= last)
            {
                Some(&(first, _)) => at = first.checked_sub(1)?,
                None => return Some(at),
            }
        }
    }

    /// The row of the whole at the top of what is drawn. It is the one `offset` says, passed over what is folded away,
    /// but a view up in the history with folds in it would then run out of rows at its bottom (the folded rows
    /// are not drawn, so the same count of rows reaches further down), so near the end the top is brought back to where
    /// the last row is the last there is.
    pub(super) fn view_top(&self) -> usize {
        let offset = self.offset();
        if self.features.hidden.is_empty() || self.source.modes().alternate_screen {
            return offset;
        }
        let total = self.source.scrollback_len() + self.source.rows();
        let mut top = self.skip_hidden(offset);
        let shown = total
            .saturating_sub(top)
            .saturating_sub(self.hidden_between(top, total));
        let mut missing = self.source.rows().saturating_sub(shown);
        while missing > 0 {
            let Some(before) = self.visible_before(top) else {
                break;
            };
            top = before;
            missing -= 1;
        }
        top
    }

    /// The row of the whole at a row of the view, the rows folded away left out.
    pub(super) fn abs_row(&self, display: usize) -> usize {
        let mut row = self.view_top();
        for _ in 0..display {
            row = self.skip_hidden(row + 1);
        }
        row
    }

    /// The row of the view a row of the whole is shown on, `None` for one folded away or above the view.
    pub(super) fn display_row_of(&self, abs: usize) -> Option<usize> {
        let top = self.view_top();
        if abs < top || self.skip_hidden(abs) != abs {
            return None;
        }
        Some(abs - top - self.hidden_between(top, abs))
    }

    /// Like [`display_row_of`](Self::display_row_of) for a row that may be above the view, which is then a negative
    /// row, and `None` only for one folded away.
    pub(super) fn view_row_of(&self, whole: i64) -> Option<i64> {
        let top = self.view_top();
        if whole < top as i64 {
            let Ok(row) = usize::try_from(whole) else {
                return Some(whole - top as i64);
            };
            if self.skip_hidden(row) != row {
                return None;
            }
            // The rows between, those folded away not counted
            let between = top - row - self.hidden_between(row, top);
            return Some(-(between as i64));
        }
        let row = usize::try_from(whole).ok()?;
        self.display_row_of(row).map(|d| d as i64)
    }

    /// How many rows from `abs` on are drawn one under the other, before a folded block's rows (or the end of what
    /// there is) break them: what a picture that starts on `abs` can cover.
    pub(super) fn rows_before_fold(&self, abs: usize) -> usize {
        let total = self.source.scrollback_len() + self.source.rows();
        let next = self
            .features
            .hidden
            .iter()
            .find(|&&(first, _)| first > abs)
            .map_or(total, |&(first, _)| first.min(total));
        next.saturating_sub(abs)
    }

    /// Opens the folded block that hides a row of the whole, for a find that landed in it. False when the row isn't
    /// hidden.
    pub(super) fn reveal_row(&mut self, abs: usize) -> bool {
        if self.skip_hidden(abs) == abs {
            return false;
        }
        let blocks = std::mem::take(&mut self.features.blocks);
        let total = self.source.scrollback_len() + self.source.rows();
        let mut opened = false;
        for block in &blocks {
            if let Some((first, last)) = SmartBlockState::body_row_range(block, total)
                && (first..=last).contains(&abs)
                && self.block_collapsed(block)
            {
                self.toggle_block_collapse(block);
                opened = true;
            }
        }
        if self.features.blocks.is_empty() {
            self.features.blocks = blocks;
        }
        opened
    }

    /// Display-row metrics excluding folded spans on the main screen:
    /// `(display_total, display_scrollback, display_top)`.
    pub(super) fn display_metrics(&self) -> (usize, usize, usize) {
        let history = self.source.scrollback_len();
        let rows = self.source.rows();
        let total = history + rows;
        if self.source.modes().alternate_screen || self.features.hidden.is_empty() {
            return (total, history, self.offset());
        }
        let display_total = total.saturating_sub(self.hidden_between(0, total));
        let display_scrollback = display_total.saturating_sub(rows);
        let top = self.view_top();
        let display_top = top
            .saturating_sub(self.hidden_between(0, top))
            .min(display_scrollback);
        (display_total, display_scrollback, display_top)
    }

    /// The display-row index from the top of scrollback for `abs`, or `None` if folded away.
    pub(super) fn display_index_of(&self, abs: usize) -> Option<usize> {
        if self.source.modes().alternate_screen {
            return abs.checked_sub(self.source.scrollback_len());
        }
        if self.skip_hidden(abs) != abs {
            return None;
        }
        Some(abs.saturating_sub(self.hidden_between(0, abs)))
    }

    /// The whole-row index of the `n`-th unhidden row, skipping folded spans in O(folds).
    pub(super) fn nth_visible_row(&self, n: usize) -> usize {
        let total = self.source.scrollback_len() + self.source.rows();
        if self.source.modes().alternate_screen || self.features.hidden.is_empty() {
            return n.min(total.saturating_sub(1));
        }
        let mut row = n;
        for &(first, last) in &self.features.hidden {
            if row < first {
                break;
            }
            row = row.saturating_add(last.saturating_sub(first).saturating_add(1));
        }
        row.min(total.saturating_sub(1))
    }

    /// Scrolls so the `display_top`-th unhidden row is at the top of the view.
    pub(super) fn scroll_to_display_row(&mut self, display_top: usize) {
        let (_, display_scrollback, _) = self.display_metrics();
        if display_top >= display_scrollback {
            self.scrolled = 0;
            return;
        }
        let abs = self.nth_visible_row(display_top);
        self.scroll_to_row(abs);
    }

    fn hidden_between(&self, from: usize, to: usize) -> usize {
        self.features
            .hidden
            .iter()
            .map(|&(first, last)| {
                let (a, b) = (first.max(from), (last + 1).min(to));
                b.saturating_sub(a)
            })
            .sum()
    }

    /* Drawing */

    /// Smaller text for the header and the badges, from its top left.
    fn small_text(
        &self,
        canvas: &mut Canvas,
        text: &str,
        at: Vec2,
        px: f32,
        ink: Color,
        scale: f32,
    ) {
        if text.is_empty() {
            return;
        }
        let layout = self
            .font
            .layout_shared(text, px, &horizon_graphics::TextOptions::default());
        canvas.draw_text(&self.font, &layout, at, px, scale, ink);
    }

    fn small_width(&self, text: &str, px: f32) -> f32 {
        self.font.measure(text, px).x
    }

    /// A text cut to a width, an ellipsis at its end when it was.
    fn fit_text(&self, text: &str, px: f32, width: f32) -> String {
        if width <= 0.0 {
            return String::new();
        }
        if self.small_width(text, px) <= width {
            return text.to_owned();
        }
        let mut out = String::new();
        for ch in text.chars() {
            out.push(ch);
            if self.small_width(&format!("{out}…"), px) > width {
                out.pop();
                break;
            }
        }
        out.push('…');
        out
    }

    /// Where the sticky header is and what is in it, for painting and for a press. The header covers the first row of
    /// the view.
    pub(super) fn sticky_layout(&self, bounds: Rect) -> Option<StickyLayout> {
        let header = self.sticky_header()?;
        let cell = self.cell_size();
        let origin = self.origin(bounds);
        let right = origin.x + self.source.columns() as f32 * cell.x;
        let rect = Rect::new(bounds.x, origin.y, (right - bounds.x).max(0.0), cell.y);
        let px = (self.font_size * 0.8).max(6.0);
        let line = self.font.line_height(px);
        let y = rect.y + ((rect.height - line) * 0.5).max(0.0);
        let mut edge = rect.right() - 6.0;
        let mut buttons = Vec::new();
        for action in header.actions.iter().rev() {
            let width = self.small_width(action.label, px) + 12.0;
            // Room is kept for the command, and the buttons that don't fit go, the oldest of them first
            if edge - width < rect.x + 140.0_f32.min(rect.width * 0.4) {
                break;
            }
            let button = Rect::new(
                edge - width,
                rect.y + 2.0,
                width,
                (rect.height - 4.0).max(0.0),
            );
            buttons.push((button, *action));
            edge -= width + 4.0;
        }
        let mut duration_at = None;
        if !header.formatted_duration.is_empty() {
            let width = self.small_width(&header.formatted_duration, px);
            edge -= 6.0;
            duration_at = Some((
                header.formatted_duration.clone(),
                Vec2::new(edge - width, y),
            ));
            edge -= width + 8.0;
        }
        let left = rect.x + 10.0;
        let command = self.fit_text(&header.command, px, edge - left);
        Some(StickyLayout {
            header,
            rect,
            buttons,
            command,
            command_at: Vec2::new(left, y),
            duration_at,
            px,
        })
    }

    fn layout_key(&self, bounds: Rect) -> OverlayKey {
        OverlayKey {
            bounds: [
                bounds.x.to_bits(),
                bounds.y.to_bits(),
                bounds.width.to_bits(),
                bounds.height.to_bits(),
            ],
            top: self.view_top(),
            scrolled: self.scrolled(),
            columns: self.source.columns(),
            rows: self.source.rows(),
            font: self.font.id(),
            px: self.font_size.to_bits(),
            blocks: self.features.key,
            smart: self.features.smart.version(),
            smart_blocks: self.features.smart_blocks,
            bucket: if self.scrolled() > 0 {
                (self.features.clock * 2.0) as u64
            } else {
                0
            },
        }
    }

    /// The header and the badges for a pane of these bounds, worked out again only when something they read changed,
    /// so a frame that changes none of it allocates none of their text and lists.
    fn with_overlay<R>(&self, bounds: Rect, read: impl FnOnce(&OverlayCache) -> R) -> R {
        let key = self.layout_key(bounds);
        if self.features.overlay.borrow().key != Some(key) {
            let badges = self.build_badges(bounds);
            let sticky = self.sticky_layout(bounds);
            *self.features.overlay.borrow_mut() = OverlayCache {
                key: Some(key),
                badges,
                sticky,
            };
        }
        read(&self.features.overlay.borrow())
    }

    /// The badges of the folded blocks in view, laid out.
    pub(super) fn build_badges(&self, bounds: Rect) -> Vec<Badge> {
        let mut out = Vec::new();
        if !self.features.smart_blocks || self.features.hidden.is_empty() {
            return out;
        }
        let cell = self.cell_size();
        let origin = self.origin(bounds);
        let rows = self.source.rows();
        let px = (self.font_size * 0.8).max(6.0);
        let limit = origin.x + self.source.columns() as f32 * cell.x;
        for block in &self.features.blocks {
            let text = self
                .features
                .smart
                .collapsed_summary_at_prompt(block.prompt_row);
            if text.is_empty() {
                continue;
            }
            let Some(display) = self.display_row_of(block.prompt_row) else {
                continue;
            };
            if display >= rows {
                continue;
            }
            // Past the words on the row, counted in cell columns so wide glyphs and combining marks align
            let used = self.source.row(block.prompt_row).map_or(0, |row| {
                row.cells
                    .iter()
                    .rposition(|c| {
                        c.ch != ' ' || !c.combining.is_empty() || c.is_continuation() || c.is_wide()
                    })
                    .map_or(0, |last| last + 1)
            });
            let width = self.small_width(&text, px) + 10.0;
            let x = (origin.x + (used + 1) as f32 * cell.x)
                .min(limit - width)
                .max(origin.x);
            out.push(Badge {
                rect: Rect::new(
                    x,
                    origin.y + display as f32 * cell.y + 1.0,
                    width,
                    cell.y - 2.0,
                ),
                text,
                block: *block,
            });
        }
        out
    }

    /// The line round the pane and the words of a drop held over it, the badges of folded blocks, the sticky header
    /// and the minimap, over the cells.
    pub(super) fn paint_features(
        &self,
        canvas: &mut Canvas,
        bounds: Rect,
        palette: &TerminalPalette,
        reverse: bool,
        scale: f32,
    ) {
        self.features
            .scale
            .set(if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                1.0
            });
        let pane = self.pane_background(palette, reverse);
        let px = (self.font_size * 0.8).max(6.0);

        self.with_overlay(bounds, |cache| {
            // The folded blocks' badges
            for badge in &cache.badges {
                canvas.rounded_rect(badge.rect, 3.0, palette.foreground.with_alpha(0.14));
                let y =
                    badge.rect.y + ((badge.rect.height - self.font.line_height(px)) * 0.5).max(0.0);
                self.small_text(
                    canvas,
                    &badge.text,
                    Vec2::new(badge.rect.x + 5.0, y),
                    px,
                    palette.foreground.with_alpha(0.8),
                    scale,
                );
            }
        });

        self.paint_minimap(canvas, bounds, palette, reverse, scale);

        // The header that stays on top
        self.with_overlay(bounds, |cache| {
            let Some(sticky) = cache.sticky.as_ref() else {
                return;
            };
            let ground = pane.lerp(palette.foreground.with_alpha(pane.a), 0.1);
            canvas.fill_rect(sticky.rect, ground);
            canvas.fill_rect(
                Rect::new(
                    sticky.rect.x,
                    sticky.rect.bottom() - 1.0,
                    sticky.rect.width,
                    1.0,
                ),
                palette.foreground.with_alpha(0.18),
            );
            if sticky.header.has_error {
                canvas.fill_rect(
                    Rect::new(sticky.rect.x, sticky.rect.y, 2.0, sticky.rect.height),
                    palette.ansi[1],
                );
            }
            self.small_text(
                canvas,
                &sticky.command,
                sticky.command_at,
                sticky.px,
                palette.foreground.with_alpha(0.9),
                scale,
            );
            if let Some((text, at)) = &sticky.duration_at {
                self.small_text(
                    canvas,
                    text,
                    *at,
                    sticky.px,
                    palette.foreground.with_alpha(0.6),
                    scale,
                );
            }
            for (rect, action) in &sticky.buttons {
                let hover = rect.contains(self.last_pointer);
                if action.primary {
                    canvas.rounded_rect(
                        *rect,
                        3.0,
                        palette.ansi[1].with_alpha(if hover { 0.45 } else { 0.28 }),
                    );
                } else if hover {
                    canvas.rounded_rect(*rect, 3.0, palette.foreground.with_alpha(0.14));
                }
                let y = rect.y + ((rect.height - self.font.line_height(sticky.px)) * 0.5).max(0.0);
                self.small_text(
                    canvas,
                    action.label,
                    Vec2::new(rect.x + 6.0, y),
                    sticky.px,
                    palette.foreground.with_alpha(0.85),
                    scale,
                );
            }
        });

        // What letting go of the files held over the pane would do
        if let Some(count) = self.features.drag {
            canvas.stroke_rect(bounds, 0.0, 2.0, palette.cursor.with_alpha(0.8));
            let paths = if count == 1 {
                "1 path".to_owned()
            } else {
                format!("{count} paths")
            };
            let text = format!("Paste {paths} into {}", self.features.quoting.shell_name());
            let width = self.small_width(&text, px) + 20.0;
            let height = self.font.line_height(px) + 10.0;
            let rect = Rect::new(
                bounds.x + (bounds.width - width) * 0.5,
                bounds.bottom() - height - 12.0,
                width,
                height,
            );
            canvas.rounded_rect(rect, 4.0, pane.with_alpha(0.92));
            canvas.stroke_rect(rect, 4.0, 1.0, palette.cursor.with_alpha(0.6));
            self.small_text(
                canvas,
                &text,
                Vec2::new(rect.x + 10.0, rect.y + 5.0),
                px,
                palette.foreground,
                scale,
            );
        }
    }

    /* The minimap */

    /// Whether the minimap is drawn: switched on, and enough gone off the top of the scrollback to be worth a map.
    #[must_use]
    pub fn minimap_up(&self) -> bool {
        self.features.minimap && self.features.earned
    }

    /// Whether the minimap is on (default false). It comes up by itself once more than two screens of rows have gone
    /// off the top (`horizon_terminal::minimap::AFTER_SCREENS`), takes the columns it needs from the cells, and stays
    /// until the history is cleared.
    pub fn set_minimap(&mut self, enabled: bool) {
        self.features.minimap = enabled;
        if !enabled {
            self.features.dragging = false;
        }
    }

    #[must_use]
    pub fn minimap(&self) -> bool {
        self.features.minimap
    }

    /// How many rows the minimap drew last time, for a test.
    #[must_use]
    pub fn minimap_rows_drawn(&self) -> usize {
        self.features.rows_drawn.get()
    }

    /// The first row of the whole the minimap drew last time, for a test.
    #[must_use]
    pub fn minimap_first_row(&self) -> usize {
        self.features.first_row.get()
    }

    /// How much of the width the minimap takes from the cells, with the room before the scroll bar.
    fn minimap_reserve(&self) -> f32 {
        minimap::WIDTH + minimap::GAP + SCROLL_BAR_WIDTH + 4.0
    }

    /// What a pane asks for on top of its cells while the minimap is up, nothing while it is away.
    pub(super) fn minimap_reserve_if_up(&self) -> f32 {
        if self.minimap_up() {
            self.minimap_reserve()
        } else {
            0.0
        }
    }

    /// Whether the minimap is drawn in a pane this wide: the cells keep room for a few columns.
    fn minimap_fits(&self, width: f32) -> bool {
        self.minimap_up()
            && width - self.minimap_reserve() - self.left_inset() >= self.cell_size().x * 10.0
    }

    /// What the minimap takes from the width of the cells for a pane of this width.
    pub(super) fn minimap_width(&self, width: f32) -> f32 {
        if self.minimap_fits(width) {
            self.minimap_reserve()
        } else {
            0.0
        }
    }

    /// The minimap's place in a pane, on whole pixels, nothing while it is away.
    #[must_use]
    pub fn minimap_bounds(&self, bounds: Rect) -> Rect {
        self.minimap_area(bounds).unwrap_or_default()
    }

    fn minimap_area(&self, bounds: Rect) -> Option<Rect> {
        if !self.minimap_fits(bounds.width) {
            return None;
        }
        let scale = self.features.scale.get();
        let snap = |v: f32| (v * scale).round() / scale;
        let right = bounds.right() - SCROLL_BAR_WIDTH - 4.0;
        let (left, top) = (snap(right - minimap::WIDTH), snap(bounds.y + 1.0));
        let (right, bottom) = (snap(right), snap(bounds.bottom() - 1.0));
        Some(Rect::new(left, top, right - left, (bottom - top).max(0.0)))
    }

    pub(super) fn map_view(&self, area: Rect) -> MapView {
        let alternate = self.source.modes().alternate_screen;
        let (total_rows, scrollback, _) = self.display_metrics();
        MapView {
            total_rows,
            scrollback,
            screen_rows: self.source.rows(),
            alternate,
            row_height: minimap::row(self.features.scale.get()),
            height: area.height,
        }
    }

    /// The colour a cell is drawn in the map: its text's, or its background's when it is blank on one of its own.
    fn minimap_ink(
        &self,
        cell: &TermCell,
        palette: &TerminalPalette,
        reverse: bool,
        pane: Color,
    ) -> Ink<Color> {
        let (ink, ground) = self.colors(&cell.style, palette, reverse);
        let shows =
            (cell.ch > ' ' || cell.is_continuation()) && !cell.style.has(TermAttrs::INVISIBLE);
        if shows {
            return Ink::Text(ink.with_alpha(minimap::INK));
        }
        if ground != pane {
            return Ink::Back(ground.with_alpha(minimap::BACK));
        }
        Ink::Blank
    }

    /// The bars of a row, kept for the rows of the scrollback.
    fn minimap_bars(
        &self,
        abs: usize,
        palette: &TerminalPalette,
        reverse: bool,
        pane: Color,
    ) -> Vec<Bar<Color>> {
        let history = self.source.scrollback_len();
        let columns = self.source.columns();
        let key = abs as u64 + self.source.rows_trimmed();
        {
            let mut cache = self.features.cache.borrow_mut();
            // Every row is worked out again once the colours, the width or the history aren't what its bars were made with
            if cache.palette != Some(*palette)
                || cache.reverse != reverse
                || cache.columns != columns
                || cache.history > history
            {
                cache.rows.clear();
                cache.palette = Some(*palette);
                cache.reverse = reverse;
                cache.columns = columns;
            }
            cache.history = history;
            if abs < history
                && let Some(bars) = cache.rows.get(&key)
            {
                return bars.clone();
            }
            if cache.rows.len() > 30_000 {
                cache.rows.clear();
            }
        }
        let Some(row) = self.source.row(abs) else {
            return Vec::new();
        };
        let bars = minimap::row_bars(row.cells.len().min(columns), |x| match row.cells.get(x) {
            Some(cell) => self.minimap_ink(cell, palette, reverse, pane),
            None => Ink::Blank,
        });
        if abs < history {
            self.features
                .cache
                .borrow_mut()
                .rows
                .insert(key, bars.clone());
        }
        bars
    }

    fn paint_minimap(
        &self,
        canvas: &mut Canvas,
        bounds: Rect,
        palette: &TerminalPalette,
        reverse: bool,
        scale: f32,
    ) {
        self.features.rows_drawn.set(0);
        let Some(map) = self.minimap_area(bounds) else {
            return;
        };
        if map.width <= 0.0 || map.height <= 0.0 {
            return;
        }
        let snap = |v: f32| (v * scale).round() / scale;
        let view = self.map_view(map);
        let (start, count) = view.rows();
        if count == 0 {
            return;
        }
        let row = view.row_height;
        let character = minimap::whole(minimap::CHARACTER, scale);
        let gap = minimap::gap(row, scale);
        let (_, _, top) = self.display_metrics();
        let scrolled = view.scrolled(top);
        let first = scrolled.min(count.saturating_sub(1));
        let last = (count.saturating_sub(1)).min(first + (map.height / row) as usize);
        let use_folds = !view.alternate && !self.features.hidden.is_empty();
        let first_abs = if use_folds {
            self.nth_visible_row(first)
        } else {
            start + first
        };
        self.features.first_row.set(first_abs);
        let pane = self.pane_background(palette, reverse);
        let scrolls = view.scrolls();

        canvas.clipped(map, |canvas| {
            if scrolls {
                canvas.fill_rect(map, palette.foreground.with_alpha(0.025));
            }
            let left = snap(map.x + 4.0);
            let most = minimap::COLUMNS.min(((map.right() - left) / character) as usize);
            let mut abs = first_abs;
            for index in first..=last {
                let y = map.y + (index - scrolled) as f32 * row;
                for bar in self.minimap_bars(abs, palette, reverse, pane) {
                    let to = bar.to.min(most);
                    if bar.from >= most || to <= bar.from {
                        continue;
                    }
                    let colour = bar.colour.with_alpha(bar.colour.a * minimap::BAR_ALPHA);
                    canvas.fill_rect(
                        Rect::new(
                            left + bar.from as f32 * character,
                            y,
                            (to - bar.from) as f32 * character,
                            (row - gap).max(0.5 / scale),
                        ),
                        colour,
                    );
                }
                // A command's prompt, a mark down the left edge in the colour of how it ended
                if let Ok(at) = self
                    .features
                    .blocks
                    .binary_search_by_key(&abs, |block| block.prompt_row)
                {
                    let ink = match self.features.blocks[at].exit {
                        None => palette.foreground.with_alpha(0.4),
                        Some(0) => palette.ansi[2],
                        Some(_) => palette.ansi[1],
                    };
                    canvas.fill_rect(Rect::new(map.x, y, 2.0, row), ink);
                }
                abs = if use_folds {
                    self.skip_hidden(abs + 1)
                } else {
                    start + index + 1
                };
            }
            self.features.rows_drawn.set(last + 1 - first);

            // What a find found, down the right edge across the rows it's on
            let matches = &self.overlays.find_matches;
            let from = matches.partition_point(|m| m.row < first_abs);
            for (i, found) in matches.iter().enumerate().skip(from) {
                let Some(index) = (if use_folds {
                    self.display_index_of(found.row)
                } else {
                    found.row.checked_sub(start)
                }) else {
                    continue;
                };
                if index > last {
                    break;
                }
                let y = map.y + (index - scrolled) as f32 * row;
                let lit = if self.overlays.find_at == Some(i) {
                    palette.cursor.with_alpha(0.8)
                } else {
                    palette.ansi[3].with_alpha(0.6)
                };
                canvas.fill_rect(Rect::new(map.right() - 5.0, y, 5.0, row), lit);
            }

            // The slider over the rows in sight, only with a scrollback to go through
            if scrolls {
                let (down, height) = view.slider(top);
                let lit = self.features.dragging || map.contains(self.last_pointer);
                let y = snap(map.y + down);
                let h = (height * scale).round() / scale;
                canvas.rounded_rect(
                    Rect::new(map.x, y, map.width, h),
                    4.0_f32.min(map.width * 0.5),
                    palette.foreground.with_alpha(if lit {
                        minimap::SLIDER_LIT
                    } else {
                        minimap::SLIDER
                    }),
                );
            }
        });
    }

    /// A press on the minimap: the slider taken hold of, or the row pressed brought to the middle and the slider held by
    /// its middle from there. A press on it with nothing to scroll is still its own and does nothing. False off it.
    fn minimap_pressed(&mut self, ctx: &mut EventCtx, point: Vec2) -> bool {
        let Some(map) = self.minimap_area(ctx.bounds) else {
            return false;
        };
        if !map.contains(point) {
            return false;
        }
        let view = self.map_view(map);
        let (_, _, top) = self.display_metrics();
        match view.press(top, point.y - map.y) {
            Press::Nothing => {}
            Press::Grab(grab) => {
                self.features.grab = grab;
                self.features.dragging = true;
                ctx.capture();
            }
            Press::Scroll { top, grab } => {
                self.scroll_to_display_row(top);
                self.features.grab = grab;
                self.features.dragging = true;
                ctx.capture();
            }
        }
        ctx.redraw();
        true
    }

    /// The slider dragged, the view scrolled to where it is.
    pub(super) fn minimap_dragged(&mut self, bounds: Rect, point: Vec2) {
        let Some(map) = self.minimap_area(bounds) else {
            return;
        };
        let view = self.map_view(map);
        if let Some(top) = view.drag(point.y - map.y, self.features.grab) {
            self.scroll_to_display_row(top);
        }
    }

    /* Presses on the header, the badges and the map */

    /// A left press that is the features' own: on the minimap, a button of the sticky header, or the badge of a folded
    /// block. False for a press anywhere else.
    pub(super) fn features_pressed(&mut self, ctx: &mut EventCtx, point: Vec2) -> bool {
        if self.minimap_pressed(ctx, point) {
            return true;
        }
        let bounds = ctx.bounds;
        // What the press is on, taken out of the laid out header and badges before anything is done about it
        enum Hit {
            Header(CommandBlock, Option<BlockActionKind>),
            Badge(CommandBlock),
        }
        let hit = self.with_overlay(bounds, |cache| {
            if let Some(sticky) = cache.sticky.as_ref()
                && sticky.rect.contains(point)
            {
                let action = sticky
                    .buttons
                    .iter()
                    .find(|(rect, _)| rect.contains(point))
                    .map(|(_, action)| action.kind);
                return Some(Hit::Header(sticky.header.block, action));
            }
            cache
                .badges
                .iter()
                .find(|b| b.rect.contains(point))
                .map(|badge| Hit::Badge(badge.block))
        });
        match hit {
            Some(Hit::Header(block, action)) => {
                if let Some(kind) = action {
                    self.block_action(ctx, &block, kind);
                }
                ctx.redraw();
                true
            }
            Some(Hit::Badge(block)) => {
                self.toggle_block_collapse(&block);
                ctx.redraw();
                true
            }
            None => false,
        }
    }

    /// What an action of a block does. Copying and folding are the pane's, the rest goes to the host as an action
    /// (see [`ACTION_BLOCK_PREFIX`]): the pane never types a command.
    pub fn block_action(
        &mut self,
        ctx: &mut EventCtx,
        block: &CommandBlock,
        kind: BlockActionKind,
    ) {
        match kind {
            BlockActionKind::CopyCommand => {
                let command = self.command_of(block);
                if !command.is_empty() {
                    ctx.copy_text(command);
                }
            }
            BlockActionKind::CopyOutput => {
                let output = self.output_of(block);
                if !output.is_empty() {
                    ctx.copy_text(output);
                }
            }
            BlockActionKind::ToggleCollapse => {
                self.toggle_block_collapse(block);
            }
            BlockActionKind::Rerun | BlockActionKind::AskAgentToFix => {
                ctx.emit(Action::Custom(format!(
                    "{ACTION_BLOCK_PREFIX}{}:{}",
                    kind.name(),
                    block.prompt_row
                )));
            }
        }
    }
}

/// Whether a cell is drawn as the plain character it holds, the one column of one `char` a ligature can be in.
fn plain(cell: &TermCell) -> bool {
    cell.combining.is_empty()
        && !cell.style.has(TermAttrs::WIDE)
        && !cell.style.has(TermAttrs::CONTINUATION)
        && u32::from(cell.ch) < 0x1_0000
        && !(0xE000..=0xF8FF).contains(&u32::from(cell.ch))
}
