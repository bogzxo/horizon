//! What stands around the commands of a pane once its shell says where each one begins and how it ended:
//!
//! - a line at the left of a command and its output, green when it went well, red when it failed and blue while it runs,
//! - at the right of the command when it began and how long it took,
//! - a plate with what can be done with it, on the command under the pointer and else on the newest one that failed,
//! - the command on top of the view while its long output is read, and how much a folded one hides.
//!
//! All of it is laid out once and kept until something it reads has changed.

use std::time::Duration;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_terminal::smart_blocks::{BlockAction, BlockActionKind, CommandBlock, SmartBlockState, StickyHeader};

use super::features::HostTime;
use super::{EventCtx, TermCell, TerminalWidget};
use crate::look::parts::{self, Face, Variant};
use crate::look::{Icon, State, corner, icon, line, space, text};
use crate::theme::{Theme, Tone, towards};

/// Where the line of a block is, from the left of the pane, and how wide it is.
const LINE_AT: f32 = space::GAP;
const LINE_WIDE: f32 = 3.0;
/// The room at the left of the cells for that line.
pub(super) const GUTTER: f32 = 22.0;
/// How much lighter the ground of the block with the plate is.
const LIT: f32 = 0.025;
/// How high a button of the plate is, and the room around it.
const PLATE_BUTTON: f32 = 26.0;
const PLATE_ROOM: f32 = 3.0;
/// The room around a button while the plate is as high as the row of the command.
const PLATE_ROOM_ON_ROW: f32 = 1.0;
/// A command says that it runs once it has for this long, so a short one doesn't flash up words.
const RUNS_AFTER: Duration = Duration::from_secs(2);

/// How a command stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandState {
    /// It is being typed.
    Typed,
    Runs,
    Passed,
    Failed(i32),
    /// The shell never said how it ended.
    Unknown,
}

impl CommandState {
    #[must_use]
    pub const fn tone(self) -> Tone {
        match self {
            Self::Typed => Tone::Accent,
            Self::Runs => Tone::Info,
            Self::Passed => Tone::Success,
            Self::Failed(_) => Tone::Danger,
            Self::Unknown => Tone::Neutral,
        }
    }
}

/// How long something took or goes on, in words: `40 ms`, `12.8 s`, `2 min 5 s`, `1 h 4 min`.
#[must_use]
pub fn duration_in_words(duration: Duration) -> String {
    SmartBlockState::format_duration(duration)
}

/// How long something goes on by now, which changes once a second in its first minute and once a minute after it.
#[must_use]
pub fn running_in_words(duration: Duration) -> String {
    let seconds = duration.as_secs();
    match seconds {
        0..60 => format!("running for {seconds} s"),
        60..3600 => format!("running for {} min", seconds / 60),
        _ => format!("running for {} h {} min", seconds / 3600, seconds / 60 % 60),
    }
}

/// How long until [`running_in_words`] says something else, in seconds.
fn until_it_says_more(duration: Duration) -> f32 {
    let step = if duration.as_secs() < 60 { 1.0 } else { 60.0 };
    let gone = duration.as_secs_f64() % step;
    (step - gone) as f32
}

/// What the layout was worked out from. While none of it has changed the layout holds, so a frame makes no texts.
#[derive(Clone, Copy, PartialEq)]
struct Key {
    bounds: [u32; 4],
    top: usize,
    scrolled: usize,
    columns: usize,
    rows: usize,
    font: usize,
    px: u32,
    blocks: Option<(u64, u64, usize, usize, usize)>,
    /// Where the newest block ends, which goes down while it writes.
    end: usize,
    smart: u64,
    is_on: bool,
    /// The row of the block under the pointer.
    pointed: Option<usize>,
    has_ghost: bool,
    /// The row the caret is on, which may grow longer than its words leave room for.
    typed: usize,
    /// What the newest block says while it runs.
    runs_for: u64,
}

/// Some words at the right of a row.
pub(super) struct Note {
    pub(super) area: Rect,
    pub(super) says: String,
}

/// The plate with the buttons of a block.
pub(super) struct Plate {
    pub(super) block: CommandBlock,
    pub(super) area: Rect,
    pub(super) buttons: Vec<(Rect, BlockAction)>,
}

/// The command of a long output, on top of the view.
pub(super) struct Head {
    pub(super) header: StickyHeader,
    pub(super) area: Rect,
    state: CommandState,
}

/// How many lines a folded block hides, behind its command.
pub(super) struct Folded {
    pub(super) area: Rect,
    says: String,
    pub(super) block: CommandBlock,
}

#[derive(Default)]
pub(super) struct Layout {
    key: Option<Key>,
    pub(super) lines: Vec<(Rect, CommandState)>,
    /// The ground of the block that has the plate.
    lit: Option<Rect>,
    pub(super) notes: Vec<Note>,
    pub(super) plate: Option<Plate>,
    pub(super) head: Option<Head>,
    pub(super) folded: Vec<Folded>,
}

impl TerminalWidget {
    /// How the pane knows the time: seconds that go on evenly, for how long a command takes, and the time of day in
    /// words, such as `10:31`, for when it began. Without it the time between two ticks is added up, which is too little
    /// in a window that rests, and the time of day isn't said.
    pub fn set_time(&mut self, seconds: impl Fn() -> f64 + 'static, of_day: impl Fn() -> String + 'static) {
        self.features.time = Some(HostTime {
            seconds: Box::new(seconds),
            of_day: Box::new(of_day),
        });
    }

    /// Whether the plate of a command that failed offers to ask an agent about it. The host does that, see
    /// [`ACTION_BLOCK_PREFIX`](super::ACTION_BLOCK_PREFIX).
    pub fn set_offers_agent(&mut self, offers: bool) {
        self.features.offers_agent = offers;
        self.features.layout.borrow_mut().key = None;
    }

    /// How a block stands.
    #[must_use]
    pub fn state_of(&self, block: &CommandBlock) -> CommandState {
        match block.exit {
            Some(0) => CommandState::Passed,
            Some(code) => CommandState::Failed(code),
            None if self.features.blocks.last().map(|last| last.prompt_row) != Some(block.prompt_row) => CommandState::Unknown,
            None if block.output_row.is_some() => CommandState::Runs,
            None => CommandState::Typed,
        }
    }

    /// The newest command that isn't only being typed.
    #[must_use]
    pub fn newest_command(&self) -> Option<CommandBlock> {
        self.features
            .blocks
            .iter()
            .rev()
            .find(|block| self.state_of(block) != CommandState::Typed)
            .copied()
    }

    /// When a command began, as the host said the time then.
    #[must_use]
    pub fn began_at(&self, block: &CommandBlock) -> Option<&str> {
        self.features.began.get(&self.block_id(block)).map(String::as_str)
    }

    /// Whether anything of this file is shown: switched on, and on the screen of a shell that says its marks.
    fn has_blocks(&self) -> bool {
        self.features.smart_blocks && !self.features.blocks.is_empty() && !self.source.modes().alternate_screen
    }

    /// The first block that reaches into the view and those after it.
    fn blocks_from(&self, top: usize) -> &[CommandBlock] {
        let blocks = &self.features.blocks;
        &blocks[blocks.partition_point(|block| block.prompt_row <= top).saturating_sub(1)..]
    }

    /// The block under a point, one that is only being typed not counted.
    fn block_under(&self, bounds: Rect, point: Vec2) -> Option<CommandBlock> {
        if !self.has_blocks() || !bounds.contains(point) {
            return None;
        }
        let (_, row) = self.cell_at(bounds, point);
        let abs = self.abs_row(row);
        self.blocks_from(abs)
            .first()
            .filter(|block| block.prompt_row <= abs && abs <= block.end_row && self.state_of(block) != CommandState::Typed)
            .copied()
    }

    /// The pointer is somewhere else. True when that changes what is shown.
    pub(super) fn point_at_blocks(&mut self, bounds: Rect, point: Option<Vec2>) -> bool {
        let on_a_button = |pane: &Self, point: Option<Vec2>| {
            let layout = pane.features.layout.borrow();
            let plate = layout.plate.as_ref()?;
            plate
                .buttons
                .iter()
                .position(|(area, _)| point.is_some_and(|point| area.contains(point)))
        };
        let before = (self.features.pointed, on_a_button(self, self.features.pointer));
        // On the plate it stays with the block that the plate belongs to.
        let holds = |plate: &Plate| {
            point
                .is_some_and(|point| plate.area.contains(point))
                .then_some(plate.block.prompt_row)
        };
        let held = self.features.layout.borrow().plate.as_ref().and_then(holds);
        let is_free = !self.selection.dragging && !self.reporting;
        self.features.pointed = held.or_else(|| {
            self.block_under(bounds, point.filter(|_| is_free)?)
                .map(|block| block.prompt_row)
        });
        self.features.pointer = point;
        before != (self.features.pointed, on_a_button(self, point))
    }

    /// Up to which column a row is written on, counted in cells, so that wide characters count as two.
    fn used_columns(&self, row: usize) -> usize {
        let is_used = |cell: &TermCell| cell.ch != ' ' || !cell.combining.is_empty() || cell.is_continuation() || cell.is_wide();
        self.source
            .row(row)
            .map_or(0, |row| row.cells.iter().rposition(is_used).map_or(0, |last| last + 1))
    }

    /// The words at the right of a command, the long ones first and shorter ones for less room.
    fn words_of(&self, block: &CommandBlock) -> Vec<String> {
        let took = self.block_duration(block);
        match self.state_of(block) {
            CommandState::Typed if self.ghost_text().is_some() => vec!["Right arrow accepts".to_owned()],
            CommandState::Typed | CommandState::Unknown => Vec::new(),
            CommandState::Runs => took
                .filter(|took| *took >= RUNS_AFTER)
                .map(running_in_words)
                .into_iter()
                .collect(),
            state @ (CommandState::Passed | CommandState::Failed(_)) => {
                let took = took.map(duration_in_words);
                // What the tests came to says more than the code that their program ends with.
                let ended = self.features.results.get(&self.block_id(block)).cloned().or(match state {
                    CommandState::Failed(code) => Some(format!("exit code {code}")),
                    _ => None,
                });
                let all: Vec<&str> = [self.began_at(block), took.as_deref(), ended.as_deref()]
                    .into_iter()
                    .flatten()
                    .collect();
                (0..all.len()).map(|from| all[from..].join(", ")).collect()
            }
        }
    }

    /// What of its buttons the plate of a block has.
    fn buttons_of(&self, block: &CommandBlock) -> Vec<BlockAction> {
        let runs = self.state_of(block) == CommandState::Runs;
        let mut actions = self.block_actions(block);
        actions.retain(|action| match action.kind {
            BlockActionKind::AskAgentToFix => self.features.offers_agent,
            BlockActionKind::Rerun => !runs,
            BlockActionKind::ToggleCollapse => self.foldable(block),
            BlockActionKind::CopyOutput => true,
            BlockActionKind::CopyCommand => false,
        });
        actions.sort_by_key(|action| match action.kind {
            BlockActionKind::AskAgentToFix => 0,
            BlockActionKind::Rerun => 1,
            BlockActionKind::CopyOutput => 2,
            _ => 3,
        });
        actions
    }

    /// The rows of the view between two rows of the whole that are in it, the first and the last. Rows folded away and
    /// rows outside don't count.
    fn rows_in_view(&self, first: usize, last: usize) -> Option<(i64, i64)> {
        let last = if self.skip_hidden(last) == last {
            last
        } else {
            self.visible_before(last)?
        };
        let (first, last) = (self.view_row_of(first as i64)?, self.view_row_of(last as i64)?);
        (last >= 0 && first < self.source.rows() as i64).then_some((first, last.min(self.source.rows() as i64 - 1)))
    }

    /// Works out all of it for a pane of these bounds.
    fn lay_out_blocks(&self, bounds: Rect) -> Layout {
        let mut layout = Layout::default();
        if !self.has_blocks() {
            return layout;
        }
        let (cell, origin) = (self.cell_size(), self.origin(bounds));
        let row_at = |row: i64| origin.y + row as f32 * cell.y;
        let right = (origin.x + self.source.columns() as f32 * cell.x).min(bounds.right() - space::STEP);
        let ui = Font::ui();

        // The newest one that failed has the plate until somebody points at another one.
        let failed = self
            .newest_command()
            .filter(|block| matches!(self.state_of(block), CommandState::Failed(_)));
        let pointed = self
            .features
            .pointed
            .and_then(|row| self.features.blocks.iter().find(|block| block.prompt_row == row));
        let lit = pointed.copied().or(failed);

        let top = self.view_top();
        for block in self.blocks_from(top) {
            let Some((first, last)) = self.rows_in_view(block.prompt_row, block.end_row.max(block.prompt_row)) else {
                if block.prompt_row > top {
                    break;
                }
                continue;
            };
            let state = self.state_of(block);
            let from = if first < 0 { bounds.y } else { row_at(first) + line::MARK };
            let to = row_at(last + 1) - line::MARK;
            layout.lines.push((
                Rect::new(bounds.x + LINE_AT, from, LINE_WIDE, (to - from).max(line::MARK)),
                state,
            ));
            if lit.is_some_and(|lit| lit.prompt_row == block.prompt_row) {
                layout.lit = Some(Rect::new(
                    bounds.x,
                    from - line::MARK,
                    bounds.width,
                    to - from + line::MARK * 2.0,
                ));
            }
            if first < 0 {
                continue;
            }

            let used = origin.x + (self.used_columns(block.prompt_row) + 1) as f32 * cell.x;
            let mut free = used;
            let hides = self.features.smart.collapsed_line_count_at_prompt(block.prompt_row);
            if hides > 0 {
                let says = SmartBlockState::format_collapsed_summary(hides);
                let wide = ui.measure(&says, text::SMALL).x + space::INNER * 2.0 + icon::ARROW + space::TIGHT;
                let area = Rect::new(used.min(right - wide).max(origin.x), row_at(first) + 1.0, wide, cell.y - 2.0);
                free = area.right() + cell.x;
                layout.folded.push(Folded {
                    area,
                    says,
                    block: *block,
                });
            }
            let fits = |says: &String| ui.measure(says, text::SIDE).x <= right - free;
            if let Some(says) = self.words_of(block).into_iter().find(fits) {
                let wide = ui.measure(&says, text::SIDE).x;
                layout.notes.push(Note {
                    area: Rect::new(right - wide, row_at(first), wide, cell.y),
                    says,
                });
            }
        }

        layout.head = self.sticky_header().map(|header| Head {
            state: self.state_of(&header.block),
            area: Rect::new(bounds.x, bounds.y, bounds.width, origin.y - bounds.y + cell.y + line::MARK),
            header,
        });
        layout.plate = lit.and_then(|block| self.lay_out_plate(&block, pointed.is_some(), right, bounds, &layout));
        layout
    }

    /// Where the plate of a block is: below the end of its command if nothing is written there, else on the command, and
    /// then no higher than its row, so that the rows beside it can be read. It covers no text by itself, only while somebody
    /// points at the block.
    fn lay_out_plate(&self, block: &CommandBlock, is_pointed: bool, right: f32, bounds: Rect, layout: &Layout) -> Option<Plate> {
        let (cell, origin, ui) = (self.cell_size(), self.origin(bounds), Font::ui());
        let actions = self.buttons_of(block);
        let width_of = |action: &BlockAction| parts::button_width(&ui, Face::text(action.label), Variant::Ghost);
        let wide = actions.iter().map(width_of).sum::<f32>() + PLATE_ROOM * 2.0;
        let high = PLATE_BUTTON + PLATE_ROOM * 2.0;
        let x = right - wide + space::NEAR;
        if actions.is_empty() || x < origin.x {
            return None;
        }

        let (first, last) = self.rows_in_view(block.prompt_row, block.end_row)?;
        let begins = first.max(0);
        let is_free = |from: i64, to: i64| {
            (from..=to.min(last)).all(|row| {
                let used = self.used_columns(self.abs_row(row.max(0) as usize));
                origin.x + used as f32 * cell.x + space::INNER <= x
            })
        };
        let below = origin.y + (begins + 1) as f32 * cell.y + line::MARK;
        let covers = begins + 1 + (high / cell.y).ceil() as i64;
        let on_the_command = origin.y + begins as f32 * cell.y;
        let (y, high, room) =
            if below + high <= bounds.bottom() && (is_free(begins + 1, covers) || layout.head.is_some() && is_pointed) {
                (below, high, PLATE_ROOM)
            } else if is_free(begins, begins) || is_pointed {
                (on_the_command, cell.y.min(high), PLATE_ROOM_ON_ROW)
            } else {
                return None;
            };

        let area = Rect::new(x, y, wide, high);
        let mut at = x + PLATE_ROOM;
        let buttons = actions
            .into_iter()
            .map(|action| {
                let button = Rect::new(at, y + room, width_of(&action), high - room * 2.0);
                at = button.right();
                (button, action)
            })
            .collect();
        Some(Plate {
            block: *block,
            area,
            buttons,
        })
    }

    fn blocks_key(&self, bounds: Rect) -> Key {
        let runs = self
            .newest_command()
            .filter(|block| self.state_of(block) == CommandState::Runs);
        let runs_for = runs
            .and_then(|block| self.block_duration(&block))
            .map_or(0, |ago| ago.as_secs());
        let cursor = self.source.cursor();
        let is_typed = self
            .features
            .blocks
            .last()
            .is_some_and(|block| self.state_of(block) == CommandState::Typed);
        Key {
            bounds: [bounds.x, bounds.y, bounds.width, bounds.height].map(f32::to_bits),
            top: self.view_top(),
            scrolled: self.scrolled(),
            columns: self.source.columns(),
            rows: self.source.rows(),
            font: self.font.id(),
            px: self.font_size.to_bits(),
            blocks: self.features.key,
            end: self.features.blocks.last().map_or(0, |last| last.end_row),
            smart: self.features.smart.version(),
            is_on: self.features.smart_blocks,
            pointed: self.features.pointed,
            has_ghost: is_typed && self.ghost_text().is_some(),
            typed: if is_typed {
                cursor.x + cursor.y * self.source.columns()
            } else {
                0
            },
            runs_for: if runs_for < 60 { runs_for } else { runs_for / 60 * 60 },
        }
    }

    /// The layout for these bounds, worked out again only when something it reads has changed.
    pub(super) fn with_blocks<R>(&self, bounds: Rect, read: impl FnOnce(&Layout) -> R) -> R {
        let key = self.blocks_key(bounds);
        if self.features.layout.borrow().key != Some(key) {
            let mut layout = self.lay_out_blocks(bounds);
            layout.key = Some(key);
            *self.features.layout.borrow_mut() = layout;
        }
        read(&self.features.layout.borrow())
    }

    /// Asks for the frame in which a command that runs says something else.
    pub(super) fn tick_blocks(&mut self, ctx: &mut EventCtx) {
        if !ctx.hovered && self.point_at_blocks(ctx.bounds, None) {
            ctx.redraw();
        }
        if !self.has_blocks() {
            return;
        }
        let Some(ago) = self
            .newest_command()
            .filter(|block| self.state_of(block) == CommandState::Runs)
            .and_then(|block| self.block_duration(&block))
        else {
            return;
        };
        ctx.redraw_after(until_it_says_more(ago));
    }

    /// The ground of the block with the plate, below the text.
    pub(super) fn paint_lit_block(&self, canvas: &mut Canvas, t: &Theme, bounds: Rect) {
        self.with_blocks(bounds, |layout| {
            if let Some(area) = layout.lit {
                canvas.fill_rect(area, t.ink().with_alpha(LIT));
            }
        });
    }

    /// The lines at the left. The one of a prompt that somebody has just jumped to is in the accent.
    pub(super) fn paint_block_lines(&self, canvas: &mut Canvas, t: &Theme, bounds: Rect) {
        self.with_blocks(bounds, |layout| {
            for (area, state) in &layout.lines {
                canvas.rounded_rect(*area, t.radius(LINE_WIDE * 0.5), ink_of(t, *state));
            }
        });
        let jumped = self
            .overlays
            .jumped_to
            .and_then(|row| self.display_row_of(row))
            .filter(|row| *row < self.source.rows());
        if let Some(row) = jumped {
            let cell = self.cell_size();
            let y = self.origin(bounds).y + row as f32 * cell.y;
            canvas.rounded_rect(
                Rect::new(bounds.x + LINE_AT, y, LINE_WIDE, cell.y),
                t.radius(LINE_WIDE * 0.5),
                t.accent,
            );
        }
    }

    /// The words, what is folded, the command on top and the plate, over the text.
    pub(super) fn paint_blocks(&self, canvas: &mut Canvas, t: &Theme, bounds: Rect) {
        let ui = Font::ui();
        let pointer = self.features.pointer;
        self.with_blocks(bounds, |layout| {
            for note in &layout.notes {
                parts::word_at_end(canvas, &ui, note.area, &note.says, text::SIDE, t.quiet());
            }
            for folded in &layout.folded {
                let state = State::over(pointer.is_some_and(|point| folded.area.contains(point)));
                canvas.rounded_rect(
                    folded.area,
                    t.radius(corner::FIELD),
                    if state == State::Rest { t.filled() } else { t.filled_over() },
                );
                let sign = Rect::new(folded.area.x + space::INNER, folded.area.y, icon::ARROW, folded.area.height);
                parts::sign(canvas, sign, Icon::RIGHT, icon::ARROW, t.quiet());
                let words = Rect::new(
                    sign.right() + space::TIGHT,
                    folded.area.y,
                    folded.area.width,
                    folded.area.height,
                );
                parts::word(canvas, &ui, words, &folded.says, text::SMALL, t.ink());
            }
            if let Some(head) = &layout.head {
                self.paint_head(canvas, t, bounds, head);
            }
            if let Some(plate) = &layout.plate {
                parts::plate(canvas, t, plate.area);
                for (area, action) in &plate.buttons {
                    let state = State::over(pointer.is_some_and(|point| area.contains(point)));
                    parts::button(canvas, &ui, t, *area, Face::text(action.label), Variant::Ghost, state);
                }
            }
        });
    }

    fn paint_head(&self, canvas: &mut Canvas, t: &Theme, bounds: Rect, head: &Head) {
        let origin = self.origin(bounds);
        let row = Rect::new(
            origin.x,
            origin.y,
            (bounds.right() - space::STEP - origin.x).max(0.0),
            self.cell_size().y,
        );
        canvas.fill_rect(head.area, towards(t.window(), t.ink(), LIT * 2.0).with_alpha(1.0));
        parts::rule(canvas, t, head.area.x, head.area.bottom() - line::THIN, head.area.width);
        let mark = Rect::new(
            bounds.x + LINE_AT,
            row.y + line::MARK,
            LINE_WIDE,
            row.height - line::MARK * 2.0,
        );
        canvas.rounded_rect(mark, t.radius(LINE_WIDE * 0.5), ink_of(t, head.state));
        let words = self.words_of(&head.header.block).into_iter().next().unwrap_or_default();
        let ends = parts::word_at_end(canvas, &Font::ui(), row, &words, text::SIDE, t.quiet());
        let room = Rect::new(row.x, row.y, (ends - space::STEP - row.x).max(0.0), row.height);
        parts::word(canvas, &self.font, room, &head.header.command, self.font_size, t.ink());
    }

    /// A left press on the plate, the command on top or what is folded. False for one anywhere else.
    pub(super) fn press_blocks(&mut self, ctx: &mut EventCtx, point: Vec2) -> bool {
        enum Hit {
            Button(CommandBlock, BlockActionKind),
            Plate,
            Head(usize),
            Folded(CommandBlock),
        }
        let hit = self.with_blocks(ctx.bounds, |layout| {
            if let Some(plate) = layout.plate.as_ref().filter(|plate| plate.area.contains(point)) {
                let button = plate.buttons.iter().find(|(area, _)| area.contains(point));
                return Some(button.map_or(Hit::Plate, |(_, action)| Hit::Button(plate.block, action.kind)));
            }
            if let Some(head) = layout.head.as_ref().filter(|head| head.area.contains(point)) {
                return Some(Hit::Head(head.header.block.prompt_row));
            }
            layout
                .folded
                .iter()
                .find(|folded| folded.area.contains(point))
                .map(|folded| Hit::Folded(folded.block))
        });
        match hit {
            Some(Hit::Button(block, kind)) => self.block_action(ctx, &block, kind),
            Some(Hit::Head(row)) => self.scroll_to_row(row),
            Some(Hit::Folded(block)) => {
                self.toggle_block_collapse(&block);
            }
            Some(Hit::Plate) => {}
            None => return false,
        }
        ctx.redraw();
        true
    }

    /// Whether a point is on something of this file that is pressed.
    pub(super) fn is_on_blocks(&self, bounds: Rect, point: Vec2) -> bool {
        self.with_blocks(bounds, |layout| {
            layout.plate.as_ref().is_some_and(|plate| plate.area.contains(point))
                || layout.head.as_ref().is_some_and(|head| head.area.contains(point))
                || layout.folded.iter().any(|folded| folded.area.contains(point))
        })
    }
}

fn ink_of(t: &Theme, state: CommandState) -> horizon_core::Color {
    match state {
        CommandState::Unknown => t.edge(),
        state => t.ink_of(state.tone()),
    }
}
