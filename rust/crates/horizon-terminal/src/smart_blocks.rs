//! Smart command blocks: what a pane knows about the commands in its scrollback besides where they are. Folding a
//! block's output to a line, how long a command took, the header that stays on top while its long output is read, and
//! the actions a block has.
//!
//! This is `TerminalBlock` and `TerminalSmartBlockState` of the C# terminal. It reads no clock: the pane says what time
//! it is (seconds from any steady start) when a command starts and finishes, so the same state works in a browser,
//! where there is no clock to ask, and is exact in a test. Nothing here runs anything: an action is only a name, what
//! it does is the host's.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// A command with its output, one block of the scrollback between two prompts, by the rows of the whole (scrollback
/// and grid).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandBlock {
    pub prompt_row: usize,
    pub input_row: usize,
    pub input_column: usize,
    /// The row the command's output starts on, `None` while it hasn't written any.
    pub output_row: Option<usize>,
    pub end_row: usize,
    /// The exit code, `None` while it isn't known.
    pub exit: Option<i32>,
    /// Whether the prompt was guessed rather than marked by the shell.
    pub guessed: bool,
}

impl CommandBlock {
    /// Whether the command ended in an error, a code that isn't 0.
    #[must_use]
    pub fn failed(&self) -> bool {
        self.exit.is_some_and(|code| code != 0)
    }
}

/// What tells one block from another as rows scroll by. Rows are counted from the oldest one kept, so what is folded
/// has to be known by a number that doesn't move when the oldest rows are dropped: the pane makes one by adding the
/// rows dropped so far (see `block_id_of` for the plain one).
pub type BlockId = u64;

/// The identifier of a block when no other is given: the row its prompt is on.
#[must_use]
pub fn block_id_of(block: &CommandBlock) -> BlockId {
    block.prompt_row as BlockId
}

/// The actions of a block's header or its sticky bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlockActionKind {
    CopyCommand,
    CopyOutput,
    Rerun,
    ToggleCollapse,
    AskAgentToFix,
}

impl BlockActionKind {
    /// The name the action goes out under, `terminal.block:` and this and the block's prompt row.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::CopyCommand => "copy_command",
            Self::CopyOutput => "copy_output",
            Self::Rerun => "rerun",
            Self::ToggleCollapse => "toggle_collapse",
            Self::AskAgentToFix => "ask_agent_to_fix",
        }
    }
}

/// A button of a block, or a command for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockAction {
    pub kind: BlockActionKind,
    pub label: &'static str,
    pub primary: bool,
}

/// The header of a block whose own has scrolled off the top while its output is still in view.
#[derive(Clone, Debug, PartialEq)]
pub struct StickyHeader {
    pub block_id: BlockId,
    pub block: CommandBlock,
    pub command: String,
    pub duration: Option<Duration>,
    pub formatted_duration: String,
    pub collapsed: bool,
    pub has_error: bool,
    pub actions: Vec<BlockAction>,
}

/// Rows hidden by the blocks that are folded, `start` and `end` inclusive, with how many rows are hidden before.
#[derive(Clone, Copy, Debug)]
struct Span {
    start: usize,
    end: usize,
    hidden_before: usize,
}

impl Span {
    fn len(&self) -> usize {
        self.end - self.start + 1
    }
    fn hidden_after(&self) -> usize {
        self.hidden_before + self.len()
    }
}

/// The state of the blocks of one pane: which are folded, when each ran, and the rows that show once they are.
#[derive(Clone, Debug, Default)]
pub struct SmartBlockState {
    collapsed: HashSet<BlockId>,
    expanded: HashSet<BlockId>,
    starts: HashMap<BlockId, f64>,
    ends: HashMap<BlockId, f64>,
    durations: HashMap<BlockId, Duration>,
    all_collapsed: bool,

    blocks: Vec<CommandBlock>,
    ids: Vec<BlockId>,
    total_rows: usize,
    spans: Vec<Span>,
    count_by_prompt: HashMap<usize, usize>,
    hidden: usize,
    version: u64,
}

impl SmartBlockState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Changes whenever what is folded, or the rows it folds, does. A pane keeps what it worked out from this.
    #[must_use]
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Whether the block is folded.
    #[must_use]
    pub fn is_collapsed(&self, id: BlockId) -> bool {
        if self.collapsed.contains(&id) {
            return true;
        }
        if self.expanded.contains(&id) {
            return false;
        }
        self.all_collapsed
    }

    /// Folds or unfolds a block.
    pub fn set_collapsed(&mut self, id: BlockId, collapsed: bool) {
        if collapsed {
            self.expanded.remove(&id);
            if !self.all_collapsed {
                self.collapsed.insert(id);
            }
        } else {
            self.collapsed.remove(&id);
            if self.all_collapsed {
                self.expanded.insert(id);
            }
        }
        self.project();
    }

    /// Folds a block that isn't, unfolds one that is. The new state.
    pub fn toggle_collapse(&mut self, id: BlockId) -> bool {
        let next = !self.is_collapsed(id);
        self.set_collapsed(id, next);
        next
    }

    /// Folds every block.
    pub fn collapse_all(&mut self) {
        self.all_collapsed = true;
        self.collapsed.clear();
        self.expanded.clear();
        self.project();
    }

    /// Unfolds every block.
    pub fn expand_all(&mut self) {
        self.all_collapsed = false;
        self.collapsed.clear();
        self.expanded.clear();
        self.project();
    }

    /// Records when a block's command started, at `now` seconds.
    pub fn record_start(&mut self, id: BlockId, now: f64) {
        self.starts.insert(id, now);
        self.ends.remove(&id);
        self.durations.remove(&id);
    }

    /// Records when a block's command finished, at `now` seconds.
    pub fn record_finish(&mut self, id: BlockId, now: f64) {
        self.ends.insert(id, now);
        if let Some(started) = self.starts.get(&id) {
            self.durations
                .insert(id, Duration::from_secs_f64((now - started).max(0.0)));
        }
    }

    /// Sets how long a block took.
    pub fn set_duration(&mut self, id: BlockId, duration: Duration) {
        self.durations.insert(id, duration);
    }

    /// Lets go of what is known of the blocks with an identifier below `first`, the ones whose rows have been dropped.
    pub fn forget_before(&mut self, first: BlockId) {
        self.collapsed.retain(|id| *id >= first);
        self.expanded.retain(|id| *id >= first);
        self.starts.retain(|id, _| *id >= first);
        self.ends.retain(|id, _| *id >= first);
        self.durations.retain(|id, _| *id >= first);
    }

    /// When a block started, if it was seen to.
    #[must_use]
    pub fn start_time(&self, id: BlockId) -> Option<f64> {
        self.starts.get(&id).copied()
    }

    /// When a block finished, if it was seen to.
    #[must_use]
    pub fn end_time(&self, id: BlockId) -> Option<f64> {
        self.ends.get(&id).copied()
    }

    /// How long a block took: the time it was finished with or given, else the time since it started while it runs.
    #[must_use]
    pub fn duration(&self, id: BlockId, now: f64) -> Option<Duration> {
        if let Some(recorded) = self.durations.get(&id) {
            return Some(*recorded);
        }
        let started = *self.starts.get(&id)?;
        let until = self.ends.get(&id).copied().unwrap_or(now);
        Some(Duration::from_secs_f64((until - started).max(0.0)))
    }

    /// A duration for a header: `42 ms`, `3.4 s`, `2m 15s`, `1h 2m 5s`.
    #[must_use]
    pub fn format_duration(duration: Duration) -> String {
        let millis = duration.as_secs_f64() * 1000.0;
        if millis < 999.5 {
            return format!("{} ms", millis.round_ties_even() as u64);
        }
        let seconds = duration.as_secs_f64();
        if seconds < 59.95 {
            return format!("{seconds:.1} s");
        }
        let whole = duration.as_secs();
        if whole < 3600 {
            return format!("{}m {}s", whole / 60, whole % 60);
        }
        format!("{}h {}m {}s", whole / 3600, whole / 60 % 60, whole % 60)
    }

    /// The badge on a folded block's header: `[+ 142 lines collapsed]`, empty for none.
    #[must_use]
    pub fn format_collapsed_summary(lines: usize) -> String {
        match lines {
            0 => String::new(),
            1 => "[+ 1 line collapsed]".to_owned(),
            n => format!("[+ {n} lines collapsed]"),
        }
    }

    /// What can be done with a block, given whether it is folded. Asking an agent to fix it is there when the command
    /// ended with a code that isn't 0.
    #[must_use]
    pub fn actions(block: &CommandBlock, collapsed: bool) -> Vec<BlockAction> {
        let action = |kind, label, primary| BlockAction {
            kind,
            label,
            primary,
        };
        let mut actions = vec![action(BlockActionKind::CopyCommand, "Copy Command", false)];
        let has_output = block.output_row.is_some_and(|row| row <= block.end_row);
        if has_output {
            actions.push(action(BlockActionKind::CopyOutput, "Copy Output", false));
        }
        actions.push(action(BlockActionKind::Rerun, "Rerun", false));
        if has_output || block.end_row > block.prompt_row.max(block.input_row) {
            actions.push(action(
                BlockActionKind::ToggleCollapse,
                if collapsed { "Expand" } else { "Collapse" },
                false,
            ));
        }
        if block.failed() {
            actions.push(action(
                BlockActionKind::AskAgentToFix,
                "Ask Agent to Fix",
                true,
            ));
        }
        actions
    }

    /// What can be done with a block, by whether this state has it folded.
    #[must_use]
    pub fn actions_of(&self, block: &CommandBlock, id: Option<BlockId>) -> Vec<BlockAction> {
        Self::actions(
            block,
            self.is_collapsed(id.unwrap_or_else(|| block_id_of(block))),
        )
    }

    /// The block whose header has scrolled off above `viewport_top` while its output is in view, with the plain
    /// identifiers.
    #[must_use]
    pub fn find_sticky_header(
        &self,
        blocks: &[CommandBlock],
        viewport_top: usize,
    ) -> Option<CommandBlock> {
        self.find_sticky_header_by(blocks, viewport_top, &|block: &CommandBlock, _: usize| {
            block_id_of(block)
        })
    }

    /// The block whose header has scrolled off above `viewport_top` while its output is in view, the last such.
    #[must_use]
    pub fn find_sticky_header_by(
        &self,
        blocks: &[CommandBlock],
        viewport_top: usize,
        id_of: &dyn Fn(&CommandBlock, usize) -> BlockId,
    ) -> Option<CommandBlock> {
        self.sticky_index(blocks, viewport_top, id_of)
            .map(|(_, block)| block)
    }

    fn sticky_index(
        &self,
        blocks: &[CommandBlock],
        viewport_top: usize,
        id_of: &dyn Fn(&CommandBlock, usize) -> BlockId,
    ) -> Option<(BlockId, CommandBlock)> {
        if blocks.is_empty() || viewport_top == 0 {
            return None;
        }
        for (i, block) in blocks.iter().enumerate().rev() {
            if block.prompt_row >= viewport_top {
                continue;
            }
            if block.output_row.is_none() || block.end_row < viewport_top {
                continue;
            }
            let id = id_of(block, i);
            if self.is_collapsed(id) {
                continue;
            }
            return Some((id, *block));
        }
        None
    }

    /// The header to keep on top, with the command (read by `command_reader`), how long it took and its actions.
    #[must_use]
    pub fn sticky_header(
        &self,
        blocks: &[CommandBlock],
        viewport_top: usize,
        command_reader: Option<&dyn Fn(&CommandBlock) -> String>,
        id_of: &dyn Fn(&CommandBlock, usize) -> BlockId,
        now: f64,
    ) -> Option<StickyHeader> {
        let (block_id, block) = self.sticky_index(blocks, viewport_top, id_of)?;
        let duration = self.duration(block_id, now);
        Some(StickyHeader {
            block_id,
            block,
            command: command_reader.map(|read| read(&block)).unwrap_or_default(),
            duration,
            formatted_duration: duration.map(Self::format_duration).unwrap_or_default(),
            collapsed: false,
            has_error: block.failed(),
            actions: Self::actions(&block, false),
        })
    }

    /// Says which rows the blocks are on, for the rows folding hides and the ones that show, with the plain
    /// identifiers.
    pub fn update_projection(&mut self, blocks: &[CommandBlock], total_rows: usize) {
        self.update_projection_by(blocks, total_rows, &|block: &CommandBlock, _: usize| {
            block_id_of(block)
        });
    }

    /// Says which rows the blocks are on, for the rows folding hides and the ones that show.
    pub fn update_projection_by(
        &mut self,
        blocks: &[CommandBlock],
        total_rows: usize,
        id_of: &dyn Fn(&CommandBlock, usize) -> BlockId,
    ) {
        self.blocks = blocks.to_vec();
        self.ids = blocks
            .iter()
            .enumerate()
            .map(|(i, b)| id_of(b, i))
            .collect();
        self.total_rows = total_rows;
        self.project();
    }

    /// How many rows show after the folded blocks' bodies are left out.
    #[must_use]
    pub fn visible_row_count(&self) -> usize {
        self.total_rows.saturating_sub(self.hidden)
    }

    /// The row of the screen a row of what shows is, `None` past the end.
    #[must_use]
    pub fn map_visible_row_to_screen_row(&self, visible_row: usize) -> Option<usize> {
        if visible_row >= self.visible_row_count() {
            return None;
        }
        if self.spans.is_empty() {
            return Some(visible_row);
        }
        // The last folded span that starts at or before the row, among the rows that show
        let after = self
            .spans
            .partition_point(|span| span.start - span.hidden_before <= visible_row);
        let hidden = after
            .checked_sub(1)
            .map_or(0, |i| self.spans[i].hidden_after());
        Some(visible_row + hidden)
    }

    /// The row of what shows a row of the screen is, `None` for one inside a folded block or past the end.
    #[must_use]
    pub fn map_screen_row_to_visible_row(&self, screen_row: usize) -> Option<usize> {
        if screen_row >= self.total_rows {
            return None;
        }
        // The spans before the row, and none that holds it
        let before = self.spans.partition_point(|span| span.end < screen_row);
        if self
            .spans
            .get(before)
            .is_some_and(|span| span.start <= screen_row)
        {
            return None;
        }
        let hidden = before
            .checked_sub(1)
            .map_or(0, |i| self.spans[i].hidden_after());
        Some(screen_row - hidden)
    }

    /// The rows hidden when blocks are folded, merged where they touch, `(first, last)` of each, the first first.
    #[must_use]
    pub fn hidden_ranges(&self) -> Vec<(usize, usize)> {
        self.spans.iter().map(|s| (s.start, s.end)).collect()
    }

    /// How many body rows hide behind the folded block whose prompt is on `prompt_row`, 0 for one that isn't.
    #[must_use]
    pub fn collapsed_line_count_at_prompt(&self, prompt_row: usize) -> usize {
        self.count_by_prompt.get(&prompt_row).copied().unwrap_or(0)
    }

    /// The badge for the folded block on `prompt_row`, empty for one that isn't.
    #[must_use]
    pub fn collapsed_summary_at_prompt(&self, prompt_row: usize) -> String {
        Self::format_collapsed_summary(self.collapsed_line_count_at_prompt(prompt_row))
    }

    /// The rows of a block's body, `(first, last)`, that fold away when it is folded. `None` for one that has none.
    #[must_use]
    pub fn body_row_range(block: &CommandBlock, total_rows: usize) -> Option<(usize, usize)> {
        if total_rows == 0 {
            return None;
        }
        let header_end = match block.output_row {
            Some(output) => block.prompt_row.max(output.saturating_sub(1)),
            None => block.prompt_row.max(block.input_row),
        };
        let start = block.output_row.unwrap_or(header_end + 1);
        let end = block.end_row.min(total_rows - 1);
        (start <= end).then_some((start, end))
    }

    fn project(&mut self) {
        self.version = self.version.wrapping_add(1);
        self.spans.clear();
        self.count_by_prompt.clear();
        self.hidden = 0;
        if self.blocks.is_empty() || self.total_rows == 0 {
            return;
        }

        let mut raw = Vec::new();
        for (block, id) in self.blocks.iter().zip(&self.ids) {
            if !self.is_collapsed(*id) {
                continue;
            }
            let Some((start, end)) = Self::body_row_range(block, self.total_rows) else {
                continue;
            };
            self.count_by_prompt
                .insert(block.prompt_row, end - start + 1);
            raw.push((start, end));
        }
        raw.sort_by_key(|span| span.0);

        let mut hidden = 0;
        for (start, end) in raw {
            if let Some(last) = self.spans.last_mut()
                && start <= last.end + 1
            {
                let merged = last.end.max(end);
                hidden += merged - last.end;
                last.end = merged;
                continue;
            }
            self.spans.push(Span {
                start,
                end,
                hidden_before: hidden,
            });
            hidden += end - start + 1;
        }
        self.hidden = hidden;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(prompt: usize, output: Option<usize>, end: usize, exit: Option<i32>) -> CommandBlock {
        CommandBlock {
            prompt_row: prompt,
            input_row: prompt,
            input_column: 2,
            output_row: output,
            end_row: end,
            exit,
            guessed: false,
        }
    }

    #[test]
    fn sticky_header_finds_a_long_output_block_and_ignores_the_prompt_and_the_folded() {
        let mut state = SmartBlockState::new();
        let blocks = [block(0, Some(1), 142, Some(1)), block(143, None, 143, None)];
        state.set_duration(0, Duration::from_secs_f64(3.4));

        // The header in view: nothing to keep
        assert_eq!(state.find_sticky_header(&blocks, 0), None);

        // Into the middle of the first block's output
        let sticky = state.find_sticky_header(&blocks, 25).expect("sticky");
        assert_eq!(sticky.prompt_row, 0);

        let rich = state
            .sticky_header(
                &blocks,
                25,
                Some(&|_: &CommandBlock| "dotnet test".to_owned()),
                &|b: &CommandBlock, _: usize| block_id_of(b),
                0.0,
            )
            .expect("rich");
        assert_eq!(rich.command, "dotnet test");
        assert_eq!(rich.formatted_duration, "3.4 s");
        assert!(rich.has_error);
        assert!(
            rich.actions
                .iter()
                .any(|a| a.kind == BlockActionKind::AskAgentToFix)
        );

        // At the prompt being typed at
        assert_eq!(state.find_sticky_header(&blocks, 143), None);

        // Folded, its body is gone from the view
        state.toggle_collapse(0);
        assert_eq!(state.find_sticky_header(&blocks, 25), None);
    }

    #[test]
    fn folding_rows_are_exact() {
        let mut state = SmartBlockState::new();
        let blocks = [
            block(0, Some(1), 142, Some(0)),
            block(143, Some(144), 148, Some(0)),
            block(149, None, 149, None),
        ];
        state.update_projection(&blocks, 150);
        assert_eq!(state.visible_row_count(), 150);
        assert_eq!(state.map_visible_row_to_screen_row(143), Some(143));

        assert!(state.toggle_collapse(0));
        assert!(state.is_collapsed(0));
        assert_eq!(state.visible_row_count(), 8);
        assert_eq!(state.collapsed_line_count_at_prompt(0), 142);
        assert_eq!(
            state.collapsed_summary_at_prompt(0),
            "[+ 142 lines collapsed]"
        );

        assert_eq!(state.map_visible_row_to_screen_row(0), Some(0));
        assert_eq!(state.map_visible_row_to_screen_row(1), Some(143));
        assert_eq!(state.map_visible_row_to_screen_row(2), Some(144));
        assert_eq!(state.map_visible_row_to_screen_row(7), Some(149));
        assert_eq!(state.map_visible_row_to_screen_row(8), None);

        assert_eq!(state.map_screen_row_to_visible_row(50), None);
        assert_eq!(state.map_screen_row_to_visible_row(143), Some(1));
        assert_eq!(state.map_screen_row_to_visible_row(149), Some(7));
        assert_eq!(state.map_screen_row_to_visible_row(150), None);

        // Everything: 142 and 5 rows hidden, three show
        state.collapse_all();
        assert!(state.is_collapsed(0) && state.is_collapsed(143));
        assert_eq!(state.visible_row_count(), 3);
        assert_eq!(state.map_visible_row_to_screen_row(0), Some(0));
        assert_eq!(state.map_visible_row_to_screen_row(1), Some(143));
        assert_eq!(state.map_visible_row_to_screen_row(2), Some(149));
        assert_eq!(state.hidden_ranges(), vec![(1, 142), (144, 148)]);

        // One unfolded among them all folded
        state.set_collapsed(143, false);
        assert!(!state.is_collapsed(143) && state.is_collapsed(0));
        assert_eq!(state.visible_row_count(), 8);

        state.expand_all();
        assert!(!state.is_collapsed(0) && !state.is_collapsed(143));
        assert_eq!(state.visible_row_count(), 150);
    }

    #[test]
    fn touching_folds_merge_and_the_row_maps_round_trip() {
        let mut state = SmartBlockState::new();
        // The second block's body starts on the row after the first one's ends
        let blocks = [block(0, Some(1), 4, Some(0)), block(5, Some(6), 9, Some(0))];
        state.update_projection(&blocks, 12);
        state.collapse_all();
        assert_eq!(state.hidden_ranges(), vec![(1, 4), (6, 9)]);
        assert_eq!(state.visible_row_count(), 4);
        for visible in 0..state.visible_row_count() {
            let screen = state.map_visible_row_to_screen_row(visible).unwrap();
            assert_eq!(state.map_screen_row_to_visible_row(screen), Some(visible));
        }

        // Bodies of blocks that overlap are one span
        let blocks = [block(0, Some(1), 8, Some(0)), block(3, Some(4), 6, Some(0))];
        state.update_projection(&blocks, 12);
        assert_eq!(state.hidden_ranges(), vec![(1, 8)]);
        assert_eq!(state.visible_row_count(), 4);
    }

    #[test]
    fn durations_are_formatted_and_timed() {
        let f = SmartBlockState::format_duration;
        assert_eq!(f(Duration::from_millis(42)), "42 ms");
        assert_eq!(f(Duration::from_secs_f64(3.4)), "3.4 s");
        assert_eq!(f(Duration::from_secs(135)), "2m 15s");
        assert_eq!(f(Duration::from_secs(3600 + 2 * 60 + 5)), "1h 2m 5s");
        assert_eq!(f(Duration::ZERO), "0 ms");
        assert_eq!(f(Duration::from_millis(999)), "999 ms");
        assert_eq!(f(Duration::from_micros(999_600)), "1.0 s");

        let mut state = SmartBlockState::new();
        state.record_start(10, 100.0);
        assert_eq!(state.duration(10, 100.5), Some(Duration::from_millis(500)));
        state.record_finish(10, 102.5);
        assert_eq!(
            state.duration(10, 999.0),
            Some(Duration::from_secs_f64(2.5))
        );
        assert_eq!(state.start_time(10), Some(100.0));
        assert_eq!(state.end_time(10), Some(102.5));
        assert_eq!(state.duration(11, 1.0), None);

        // Started again, the old end is forgotten
        state.record_start(10, 200.0);
        assert_eq!(state.end_time(10), None);
        assert_eq!(state.duration(10, 201.0), Some(Duration::from_secs(1)));
        // A clock that went back is no time at all
        assert_eq!(state.duration(10, 150.0), Some(Duration::ZERO));
        assert_eq!(
            SmartBlockState::format_collapsed_summary(1),
            "[+ 1 line collapsed]"
        );
        assert_eq!(SmartBlockState::format_collapsed_summary(0), "");
    }

    #[test]
    fn actions_offer_asking_an_agent_only_after_a_failure() {
        let success = block(0, Some(1), 5, Some(0));
        let failed = block(6, Some(7), 12, Some(2));
        let running = block(13, None, 13, None);

        let kinds = |actions: &[BlockAction]| actions.iter().map(|a| a.kind).collect::<Vec<_>>();
        let actions = SmartBlockState::actions(&success, false);
        let kinds_of = kinds(&actions);
        assert!(!kinds_of.contains(&BlockActionKind::AskAgentToFix));
        for kind in [
            BlockActionKind::CopyCommand,
            BlockActionKind::CopyOutput,
            BlockActionKind::Rerun,
            BlockActionKind::ToggleCollapse,
        ] {
            assert!(kinds_of.contains(&kind), "{kind:?}");
        }

        let actions = SmartBlockState::actions(&failed, true);
        assert!(
            actions
                .iter()
                .any(|a| a.kind == BlockActionKind::AskAgentToFix && a.primary)
        );
        assert!(
            actions
                .iter()
                .any(|a| a.kind == BlockActionKind::ToggleCollapse && a.label == "Expand")
        );

        let actions = SmartBlockState::actions(&running, false);
        let kinds_of = kinds(&actions);
        assert!(!kinds_of.contains(&BlockActionKind::CopyOutput));
        assert!(!kinds_of.contains(&BlockActionKind::AskAgentToFix));
        assert!(!kinds_of.contains(&BlockActionKind::ToggleCollapse));
    }

    #[test]
    fn a_block_with_no_output_has_no_body_to_fold() {
        let prompt = block(149, None, 149, None);
        assert_eq!(SmartBlockState::body_row_range(&prompt, 150), None);
        let ran = block(0, Some(1), 5, Some(0));
        assert_eq!(SmartBlockState::body_row_range(&ran, 150), Some((1, 5)));
        // A block that runs past the rows there are
        assert_eq!(SmartBlockState::body_row_range(&ran, 3), Some((1, 2)));
        assert_eq!(SmartBlockState::body_row_range(&ran, 0), None);
        // A command that wrapped over rows, its output after them
        let wrapped = CommandBlock {
            input_row: 1,
            ..block(0, Some(3), 8, Some(0))
        };
        assert_eq!(SmartBlockState::body_row_range(&wrapped, 20), Some((3, 8)));
    }

    #[test]
    fn identifiers_that_do_not_move_keep_a_fold_when_rows_are_dropped() {
        // Rows 0..10 dropped from the oldest end: the block on row 12 is on row 2 now
        let mut state = SmartBlockState::new();
        let dropped = 10u64;
        let id_of = move |b: &CommandBlock, _: usize| b.prompt_row as u64 + dropped;
        state.set_collapsed(12, true);
        let blocks = [block(2, Some(3), 6, Some(0))];
        state.update_projection_by(&blocks, 10, &id_of);
        assert_eq!(state.hidden_ranges(), vec![(3, 6)]);
        assert_eq!(state.collapsed_line_count_at_prompt(2), 4);

        // Rows dropped from the oldest end take what was known of them
        state.record_start(5, 1.0);
        state.record_start(12, 2.0);
        state.forget_before(10);
        assert_eq!(state.start_time(5), None);
        assert_eq!(state.start_time(12), Some(2.0));
        assert!(state.is_collapsed(12));
        state.forget_before(13);
        assert!(!state.is_collapsed(12));
    }
}
