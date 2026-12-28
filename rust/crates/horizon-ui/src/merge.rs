//! Two changed versions of a text beside each other, and what becomes of them, which is written in like any other text.
//!
//! - The texts are code editors, see `panes`. What lies over them, such as the card with the values both sides changed, is in
//!   `over`.
//! - Per conflict one side can be taken, or both in either order, or the lines are written by hand. All of it is one history of
//!   steps to go back. A file without lines is a question for one of the two, see [`MergeView::ask`].
//! - Where the texts come from and where the result goes is known by a [`MergeModel`].

mod blocks;
mod over;
mod panes;
mod values;

#[cfg(test)]
mod tests;

use std::ops::{Deref, DerefMut, Range};

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};
use horizon_text::{TextDocument, TextEdit};

use self::blocks::MergeBlock;
pub use self::blocks::{MergeChoice, MergeRegion, MergeSide, MergeTexts};
use self::over::{Over, Question, Spot};
use self::panes::{MergePanes, Pane, below_title, layout};
use crate::accessibility::{AccessNode, Role};
use crate::compare::CompareSide;
use crate::editor::CodeEditor;
use crate::look::{height, parts, space, text};
use crate::{ContextMenuEntry, Cursor, EventCtx, Paint, Theme, Widget};

/// The steps that are kept, as many as the text of the result keeps.
const HISTORY_LIMIT: usize = 300;

/// What a program does with a merge.
pub trait MergeModel: Sized + 'static {
    /// Ctrl+S: the result as it is now, [`MergeView::result_text`], is what the file shall be.
    fn saves(_view: &mut MergeView<Self>, _ctx: &mut EventCtx) {}

    /// One of the answers to a question was pressed.
    fn takes(_view: &mut MergeView<Self>, _side: MergeSide, _ctx: &mut EventCtx) {}
}

impl MergeModel for () {}

/// A question in place of the texts, for a file that has no lines to merge or that one side has deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeQuestion {
    pub title: String,
    pub says: String,
    /// What is written on the buttons, for the own side and for the other one.
    pub answers: [String; 2],
}

/// How far the merge of the open file is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MergeStanding {
    /// Which conflict is looked at, from 1, among those that somebody has to decide. `None` for one that was merged by its values.
    pub at: Option<usize>,
    /// How many conflicts somebody has to decide or had to, and how many there are with those merged by their values.
    pub needed: usize,
    pub all: usize,
    /// How many aren't decided.
    pub open: usize,
}

/// What a step in the history of the result's text did to the blocks.
#[derive(Clone, Debug)]
struct Step {
    /// The name the text has for the step.
    id: u64,
    /// The blocks as they were before it, or as they were after it once it is taken back.
    blocks: Vec<(usize, MergeBlock)>,
}

/// What somebody has decided and written in a merge, with the way back, to go on with later. See [`MergeView::work`].
#[derive(Clone, Debug)]
pub struct MergeWork {
    blocks: Vec<MergeBlock>,
    selected: usize,
    shows_base: bool,
    document: TextDocument,
    steps: Vec<Step>,
    done: usize,
    forgotten: usize,
}

impl MergeWork {
    /// The result as it stood then.
    pub fn text(&self) -> String {
        MergeBlock::join_all(&self.blocks)
    }
}

/// What is on show.
#[derive(Debug, Default)]
enum Shown {
    #[default]
    Nothing,
    Texts(MergeTexts),
    Question(MergeQuestion),
}

/// The editor for a merge. It derefs to its model.
pub struct MergeView<M: MergeModel = ()> {
    model: M,
    shown: Shown,
    /// The file, whose name says the language.
    path: String,
    /// What the own side and the other one are called, and what they had in common.
    sides: [CompareSide; 3],
    blocks: Vec<MergeBlock>,
    selected_block: usize,
    showing_base: bool,
    pointer: Vec2,
    /// What the pointer is at, and the conflict of a side that it is beside.
    lit: Option<Spot>,
    near: Option<usize>,
    /// The conflict whose card was put away.
    without_card: Option<usize>,
    /// The answer that Enter gives.
    answer: MergeSide,
    /// How high a row of the card is.
    row: f32,
    panes: MergePanes,
    /// The version of the result's text that the blocks have.
    version: u64,
    /// Where the caret was when it was last looked at.
    caret: usize,
    /// The steps of the result's history, oldest first. Those from `done` on are taken back.
    steps: Vec<Step>,
    done: usize,
    /// Steps that can't be gone back any more.
    forgotten: usize,
}

impl<M: MergeModel> Deref for MergeView<M> {
    type Target = M;

    fn deref(&self) -> &M {
        &self.model
    }
}

impl<M: MergeModel> DerefMut for MergeView<M> {
    fn deref_mut(&mut self) -> &mut M {
        &mut self.model
    }
}

impl<M: MergeModel + Default> Default for MergeView<M> {
    fn default() -> Self {
        Self::of(M::default())
    }
}

impl MergeView {
    /// A merge whose result nobody takes but who reads it.
    pub fn new() -> Self {
        Self::of(())
    }
}

impl<M: MergeModel> MergeView<M> {
    pub fn of(model: M) -> Self {
        Self {
            model,
            shown: Shown::Nothing,
            path: String::new(),
            sides: ["Current", "Incoming", "Before"].map(|name| CompareSide::new(name, "")),
            blocks: Vec::new(),
            selected_block: 0,
            showing_base: false,
            pointer: Vec2::ZERO,
            lit: None,
            near: None,
            without_card: None,
            answer: MergeSide::Mine,
            row: height::CHIP,
            panes: MergePanes::new(),
            version: 0,
            caret: 0,
            steps: Vec::new(),
            done: 0,
            forgotten: 0,
        }
    }

    /// Begins with the merge of the file at `path`, in place of what was here.
    pub fn open(&mut self, path: &str, texts: MergeTexts, sides: [CompareSide; 3]) {
        self.blocks = MergeBlock::all_of(&texts);
        let first = self.blocks.iter().position(MergeBlock::is_open);
        let first = first.or_else(|| self.blocks.iter().position(MergeBlock::is_conflict));
        self.selected_block = first.unwrap_or(0);
        self.begin(path, sides);
        self.panes
            .open(path, &texts, &MergeBlock::join_all(&self.blocks));
        self.version = self.panes.result().document().version();
        self.shown = Shown::Texts(texts);
        self.show_selected();
        self.panes.mark(&self.blocks, self.selected_block);
    }

    /// Asks which of the two files is to be kept, in place of what was here.
    pub fn ask(&mut self, path: &str, question: MergeQuestion, sides: [CompareSide; 3]) {
        self.close();
        self.begin(path, sides);
        self.shown = Shown::Question(question);
    }

    fn begin(&mut self, path: &str, sides: [CompareSide; 3]) {
        path.clone_into(&mut self.path);
        self.sides = sides;
        self.showing_base = false;
        self.answer = MergeSide::Mine;
        self.look_away();
        self.forget_steps();
    }

    pub fn close(&mut self) {
        self.shown = Shown::Nothing;
        self.blocks.clear();
        self.look_away();
        self.forget_steps();
        self.panes.close();
        self.version = self.panes.result().document().version();
    }

    /// Forgets what the pointer was at and which card was put away, since they are of another text.
    fn look_away(&mut self) {
        self.lit = None;
        self.near = None;
        self.without_card = None;
    }

    /// Whether what both sides began with stands in their place.
    pub const fn shows_base(&self) -> bool {
        self.showing_base
    }

    pub fn toggle_base(&mut self) {
        self.showing_base = !self.showing_base;
        self.look_away();
    }

    /// How far the merge is, for the row above the texts.
    pub fn standing(&self) -> MergeStanding {
        let needed = || {
            self.blocks
                .iter()
                .enumerate()
                .filter(|(_, block)| block.needs_somebody())
        };
        MergeStanding {
            at: needed()
                .position(|(at, _)| at == self.selected_block)
                .map(|at| at + 1),
            needed: needed().count(),
            all: self.conflict_count(),
            open: self.unresolved_count(),
        }
    }

    /// What the own side and the other one are called, and what they had in common.
    pub const fn sides(&self) -> &[CompareSide; 3] {
        &self.sides
    }

    fn forget_steps(&mut self) {
        self.steps.clear();
        self.done = 0;
        self.forgotten = 0;
    }

    /// Gives the texts the look that code has elsewhere.
    pub fn dress(&mut self, look: impl Fn(&mut CodeEditor)) {
        self.panes.dress(look);
    }

    /// The size the wheel zoomed one of the texts to, once.
    pub fn take_zoomed_font_size(&mut self) -> Option<f32> {
        self.panes.take_zoomed_font_size()
    }

    /// Whether the user made any choice or edit that has not been undone back to the start.
    pub fn has_unsaved_changes(&self) -> bool {
        self.done + self.forgotten > 0
    }

    /// Whether [`Self::undo`] has a state to go back to.
    pub fn can_undo(&self) -> bool {
        self.done > 0
    }

    /// Whether [`Self::redo`] has an undone state to bring back.
    pub fn can_redo(&self) -> bool {
        self.done < self.steps.len()
    }

    /// What was decided and written, to be put back into a merge of the same texts. `None` when there is nothing to keep.
    pub fn work(&self) -> Option<MergeWork> {
        self.has_unsaved_changes().then(|| MergeWork {
            blocks: self.blocks.clone(),
            selected: self.selected_block,
            shows_base: self.showing_base,
            document: self.panes.result().document().clone(),
            steps: self.steps.clone(),
            done: self.done,
            forgotten: self.forgotten,
        })
    }

    /// Goes on with `work`. False when it is of other texts.
    pub fn put_back(&mut self, work: &MergeWork) -> bool {
        let regions = self.blocks.iter().map(|block| &block.region);
        if !self.has_texts() || !regions.eq(work.blocks.iter().map(|block| &block.region)) {
            return false;
        }
        self.blocks.clone_from(&work.blocks);
        self.selected_block = work.selected;
        self.showing_base = work.shows_base;
        self.steps.clone_from(&work.steps);
        self.done = work.done;
        self.forgotten = work.forgotten;
        self.panes.put_back(&self.path, work.document.clone());
        self.panes.result_mut().reveal_caret();
        self.version = self.panes.result().document().version();
        self.caret = self.caret_at();
        self.panes.mark(&self.blocks, self.selected_block);
        true
    }

    /// Steps back one edit or choice. Returns `false` when there is nothing to undo.
    pub fn undo(&mut self) -> bool {
        self.step(self.can_undo(), TextDocument::undo)
    }

    /// Re-applies the most recently undone edit or choice.
    pub fn redo(&mut self) -> bool {
        self.step(self.can_redo(), TextDocument::redo)
    }

    fn step(&mut self, can: bool, step: impl FnOnce(&mut TextDocument)) -> bool {
        if can {
            let result = self.panes.result_mut();
            step(result.document_mut());
            result.reveal_caret();
            self.follow();
        }
        can
    }

    /// Takes over what happened to the text of the result since the last look, and which conflict the caret is in.
    fn follow(&mut self) {
        let document = self.panes.result().document();
        let changed = document.version() != self.version;
        if changed {
            let (back, forward) = (document.history_step(false), document.history_step(true));
            let text = document.text();
            self.version = document.version();
            let place = |id: Option<u64>| self.steps.iter().rposition(|step| Some(step.id) == id);
            // With everything taken back, the step that is next tells the place: older ones may be forgotten.
            let done = place(back)
                .map(|at| at + 1)
                .or_else(|| place(forward).filter(|_| back.is_none()));
            if let Some(done) = done {
                self.walk_to(done);
            }
            self.take_typed(&text, back);
        }
        let caret = self.caret_at();
        if !changed && caret == self.caret {
            return;
        }
        self.caret = caret;
        let before = self.selected_block;
        self.selected_block = self.conflict_at(caret).unwrap_or(before);
        if changed || self.selected_block != before {
            self.panes.mark(&self.blocks, self.selected_block);
        }
    }

    /// Goes back or forward until `done` steps are done.
    fn walk_to(&mut self, done: usize) {
        let mut swap = |step: &mut Step| {
            for (at, block) in &mut step.blocks {
                std::mem::swap(&mut self.blocks[*at], block);
            }
        };
        if done < self.done {
            self.steps[done..self.done]
                .iter_mut()
                .rev()
                .for_each(&mut swap);
        } else {
            self.steps[self.done..done].iter_mut().for_each(&mut swap);
        }
        self.done = done;
    }

    /// Gives what was typed to the blocks it is in. It belongs to the step `id` of the text.
    fn take_typed(&mut self, text: &str, id: Option<u64>) {
        let old = self.result_text();
        if old == text {
            // A letter typed over the same one changes nothing, but it is a step of the text.
            return self.remember(id, Vec::new());
        }
        let (place, new) = difference(&old, text, self.caret_at());
        let were = MergeBlock::apply_edit(
            &mut self.blocks,
            place.start,
            place.end,
            new,
            &mut self.selected_block,
        );
        self.remember(id, were);
    }

    /// Keeps the blocks as they were before the step `id`, which may have begun with an earlier letter.
    fn remember(&mut self, id: Option<u64>, were: Vec<(usize, MergeBlock)>) {
        let Some(id) = id else { return };
        if self.done == 0 || self.steps[self.done - 1].id != id {
            self.steps.truncate(self.done);
            self.steps.push(Step {
                id,
                blocks: Vec::new(),
            });
            if self.steps.len() > HISTORY_LIMIT {
                self.steps.remove(0);
                self.forgotten += 1;
            }
            self.done = self.steps.len();
        }
        let step = &mut self.steps[self.done - 1];
        for (at, block) in were {
            if !step.blocks.iter().any(|(known, _)| *known == at) {
                step.blocks.push((at, block));
            }
        }
    }

    /// The language of the result.
    pub fn language(&self) -> horizon_syntax::Language {
        self.panes.result().language()
    }

    /// The line and the column in the result that the status bar names, both from 1.
    pub fn line_and_column(&self) -> (usize, usize) {
        let document = self.panes.result().document();
        let caret = document.caret();
        (caret.line + 1, document.grapheme_column(caret) + 1)
    }

    fn caret_at(&self) -> usize {
        let document = self.panes.result().document();
        document.offset_of(document.caret())
    }

    /// The conflict that has the byte `at` of the result, or stands there without a line.
    fn conflict_at(&self, at: usize) -> Option<usize> {
        let mut start = 0;
        self.blocks.iter().position(|block| {
            let end = start + block.text.len();
            let here = (start..end).contains(&at) || (start == end && start == at);
            start = end;
            here && block.is_conflict()
        })
    }

    pub fn conflict_count(&self) -> usize {
        self.blocks
            .iter()
            .filter(|block| block.is_conflict())
            .count()
    }

    pub fn unresolved_count(&self) -> usize {
        self.blocks.iter().filter(|block| block.is_open()).count()
    }

    pub fn result_text(&self) -> String {
        MergeBlock::join_all(&self.blocks)
    }

    /// Resolves `block_idx` with `choice`, as one step that can be undone.
    pub fn accept_block(&mut self, block_idx: usize, choice: MergeChoice) {
        if !self
            .blocks
            .get(block_idx)
            .is_some_and(MergeBlock::is_conflict)
        {
            return;
        }
        self.choose_where(block_idx..block_idx + 1, choice, MergeBlock::is_conflict);
        self.selected_block = block_idx;
        self.show_selected();
        self.panes.mark(&self.blocks, self.selected_block);
    }

    /// Resolves the blocks among `places` that `is_meant` with `choice`.
    fn choose_where(
        &mut self,
        places: Range<usize>,
        choice: MergeChoice,
        is_meant: impl Fn(&MergeBlock) -> bool,
    ) {
        self.follow();
        let old = &self.blocks[places.clone()];
        let new = old
            .iter()
            .map(|block| {
                if is_meant(block) {
                    block.with_choice(choice)
                } else {
                    block.clone()
                }
            })
            .collect();
        self.put(places, new);
    }

    /// Makes the file what it was when the merge was opened, as one step that can be undone.
    pub fn start_over(&mut self) {
        self.follow();
        let Shown::Texts(texts) = &self.shown else {
            return;
        };
        let new = MergeBlock::all_of(texts);
        self.put(0..self.blocks.len(), new);
        self.without_card = None;
        self.caret = self.caret_at();
        self.panes.mark(&self.blocks, self.selected_block);
    }

    /// Puts others in the place of the blocks among `places`, in the text as well.
    fn put(&mut self, places: Range<usize>, new: Vec<MergeBlock>) {
        if self.blocks[places.clone()] == *new {
            return;
        }
        let start = self.block_start_byte(places.start);
        let end = self.block_start_byte(places.end);
        let document = self.panes.result_mut().document_mut();
        let edit = TextEdit {
            start: document.position_of(start),
            end: document.position_of(end),
            text: MergeBlock::join_all(&new),
        };
        if !document.apply_edits(&[edit]) {
            return;
        }
        let id = document.history_step(false);
        self.version = document.version();
        let mut were = Vec::new();
        for (at, new) in places.zip(new) {
            if self.blocks[at] != new {
                were.push((at, std::mem::replace(&mut self.blocks[at], new)));
            }
        }
        self.remember(id, were);
    }

    /// Puts the caret into the selected conflict.
    fn show_selected(&mut self) {
        self.panes.go_to(self.block_start_byte(self.selected_block));
        self.caret = self.caret_at();
    }

    /// Resolves the currently selected conflict with `choice` (what `Alt+1..4` do). Returns `false` when no conflict is selected.
    pub fn accept_selected(&mut self, choice: MergeChoice) -> bool {
        let idx = self.selected_block;
        if !self.blocks.get(idx).is_some_and(MergeBlock::is_conflict) {
            return false;
        }
        self.accept_block(idx, choice);
        true
    }

    /// Decides every conflict that is still open with `choice`, as one step.
    pub fn accept_open(&mut self, choice: MergeChoice) {
        let first = self.blocks.iter().position(MergeBlock::is_open);
        let last = self.blocks.iter().rposition(MergeBlock::is_open);
        let Some((first, last)) = first.zip(last) else {
            return;
        };
        self.choose_where(first..last + 1, choice, MergeBlock::is_open);
        self.caret = self.caret_at();
        self.panes.mark(&self.blocks, self.selected_block);
    }

    /// Steps selection to the next (`1`) or previous (`-1`) conflict block.
    pub fn step_conflict(&mut self, direction: isize) {
        let count = self.blocks.len();
        if count == 0 || self.conflict_count() == 0 {
            return;
        }
        let mut idx = self.selected_block;
        for _ in 0..count {
            idx = if direction >= 0 {
                (idx + 1) % count
            } else {
                (idx + count - 1) % count
            };
            if self.blocks[idx].is_conflict() {
                self.selected_block = idx;
                self.show_selected();
                self.panes.mark(&self.blocks, self.selected_block);
                return;
            }
        }
    }

    fn block_start_byte(&self, target: usize) -> usize {
        self.blocks.iter().take(target).map(|b| b.text.len()).sum()
    }

    /// What stands around and over the texts in `bounds`.
    fn over(&self, bounds: Rect) -> Over<'_> {
        // The card is there for as long as the caret is in the conflict, and out of the way otherwise.
        let looks_at = self
            .conflict_at(self.caret)
            .filter(|at| *at == self.selected_block);
        Over {
            panes: &self.panes,
            blocks: &self.blocks,
            sides: &self.sides,
            rooms: layout(bounds, self.showing_base),
            selected: self.selected_block,
            card: looks_at.filter(|at| self.without_card != Some(*at)),
            near: self.near,
            row: self.row,
        }
    }

    /// What is at `point` over the texts, see [`Over::at`].
    fn spot_at(&self, bounds: Rect, point: Vec2) -> Option<Option<Spot>> {
        match &self.shown {
            Shown::Nothing => None,
            Shown::Question(asks) => Some(Question::new(asks, bounds).at(point)),
            Shown::Texts(_) => self.over(bounds).at(point),
        }
    }

    /// Takes over where the pointer is. Answers whether that looks different.
    fn point_at(&mut self, bounds: Rect, point: Vec2) -> bool {
        self.pointer = point;
        let near = self
            .has_texts()
            .then(|| self.over(bounds).conflict_at(point))
            .flatten();
        let was = (std::mem::replace(&mut self.near, near), self.lit);
        self.lit = self.spot_at(bounds, point).flatten();
        was != (self.near, self.lit)
    }

    fn press(&mut self, spot: Spot, ctx: &mut EventCtx) {
        match spot {
            Spot::Take(at, choice) => self.accept_block(at, choice),
            Spot::Look(at) => self.look_at(at),
            Spot::Side(side) => {
                self.answer = side;
                M::takes(self, side, ctx);
            }
        }
    }

    fn look_at(&mut self, at: usize) {
        if self.blocks.get(at).is_some_and(MergeBlock::is_conflict) {
            self.selected_block = at;
            self.without_card = None;
            self.show_selected();
            self.panes.mark(&self.blocks, at);
        }
    }

    /// Where a place in the result is on the screen, for what a program shows beside it.
    pub fn place_on_screen(
        &self,
        bounds: Rect,
        font: &Font,
        at: horizon_text::TextPosition,
    ) -> Option<Vec2> {
        let rooms = layout(bounds, self.showing_base);
        let (_, room) = rooms.into_iter().find(|(pane, _)| *pane == Pane::Result)?;
        self.panes
            .result()
            .position_screen_pos(below_title(room), font, at)
    }

    /// Whether the file has lines that can be merged.
    pub fn has_texts(&self) -> bool {
        matches!(self.shown, Shown::Texts(_))
    }

    /// The keys of a question: the arrows and Tab go to the other answer, Enter gives it.
    fn answer_key(&mut self, key: Key, event: &Event, ctx: &mut EventCtx) {
        if event.modifiers.primary() || event.modifiers.alt {
            return;
        }
        match key {
            Key::Left => self.answer = MergeSide::Mine,
            Key::Right => self.answer = MergeSide::Theirs,
            Key::Enter | Key::Space => M::takes(self, self.answer, ctx),
            _ => return,
        }
        ctx.redraw();
        ctx.consume();
    }

    /// The keys of the merge editor. The rest is for the text.
    fn run_key(&mut self, key: Key, event: &Event, ctx: &mut EventCtx) -> bool {
        let held = event.modifiers;
        let choice = match key {
            Key::Number1 => Some(MergeChoice::Mine),
            Key::Number2 => Some(MergeChoice::Theirs),
            Key::Number3 => Some(MergeChoice::BothMineFirst),
            Key::Number4 => Some(MergeChoice::BothTheirsFirst),
            _ => None,
        };
        let only_alt = held.alt && !held.primary();
        if let Some(choice) = choice.filter(|_| only_alt) {
            self.accept_block(self.selected_block, choice);
        } else if only_alt && key == Key::F5 {
            self.step_conflict(if held.shift { -1 } else { 1 });
        } else if held.primary() && !held.alt && key == Key::S {
            M::saves(self, ctx);
        } else if held.primary() && !held.alt && key == Key::Z {
            let _ = if held.shift { self.redo() } else { self.undo() };
        } else if held.primary() && !held.alt && key == Key::Y {
            let _ = self.redo();
        } else if key == Key::Escape && self.puts_card_away() {
            self.without_card = Some(self.selected_block);
        } else {
            return false;
        }
        ctx.redraw();
        ctx.consume();
        true
    }

    /// Escape ends a search, a selection or further carets in the text first.
    fn puts_card_away(&self) -> bool {
        let code = self.panes.holder();
        let is_busy = code.is_find_open()
            || code.document().has_selection()
            || code.document().has_extra_carets();
        let is_open = self
            .blocks
            .get(self.selected_block)
            .is_some_and(MergeBlock::is_open);
        is_open && !is_busy && self.without_card != Some(self.selected_block)
    }
}

impl<M: MergeModel> Widget for MergeView<M> {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        Some(match &self.shown {
            Shown::Nothing => AccessNode::new(Role::Group, "Merge", bounds),
            Shown::Question(asks) => Question::new(asks, bounds).aloud(bounds),
            Shown::Texts(_) => AccessNode::new(Role::Group, "Merge", bounds)
                .with_children(self.over(bounds).aloud()),
        })
    }

    fn focusable(&self) -> bool {
        true
    }

    fn accepts_text(&self) -> bool {
        self.has_texts() && self.panes.holder().accepts_text()
    }

    fn wants_tab(&self) -> bool {
        self.has_texts() && self.panes.holder().wants_tab()
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.row = theme.rows().list;
        self.panes.theme_changed(theme);
        self.panes.mark(&self.blocks, self.selected_block);
    }

    fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        self.panes.scale_changed(ui_scale, display_scale);
    }

    fn prepare_measure(&mut self, font: &Font) -> bool {
        self.panes.prepare_measure(font)
    }

    fn interpolating(&self) -> bool {
        self.has_texts() && self.panes.interpolating()
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x.max(360.0), available.y.max(240.0))
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        match self.spot_at(bounds, point) {
            Some(Some(_)) => Some(Cursor::Pointer),
            Some(None) => None,
            None if self.has_texts() => self.panes.cursor(bounds, self.showing_base, point),
            None => None,
        }
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        if let Some(spot) = self.spot_at(bounds, point) {
            return spot.and_then(|spot| spot.tip(&self.sides));
        }
        if !self.has_texts() {
            return None;
        }
        let (code, room) = self.panes.text_at(bounds, self.showing_base, point)?;
        code.tooltip_at(room, point)
    }

    fn context_menu_at(&self, bounds: Rect, point: Vec2) -> Vec<ContextMenuEntry> {
        if !self.has_texts() || self.spot_at(bounds, point).is_some() {
            return Vec::new();
        }
        self.panes.menu(bounds, self.showing_base, point)
    }

    fn on_context_menu_action(&mut self, id: &str, ctx: &mut EventCtx) -> bool {
        let done = self.has_texts()
            && self
                .panes
                .menu_action(ctx.bounds, self.showing_base, id, ctx);
        self.follow();
        done
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.has_texts() {
            self.panes.tick(ctx.bounds, self.showing_base, ctx, dt);
            self.follow();
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if matches!(self.shown, Shown::Nothing) {
            return;
        }
        let bounds = ctx.bounds;
        let moved = match &event.event {
            InputEvent::Pointer(pointer) if pointer.phase == Phase::Move => Some(pointer.position),
            InputEvent::MouseMotion(point) => Some(*point),
            _ => None,
        };
        if let Some(point) = moved
            && self.point_at(bounds, point)
        {
            ctx.redraw();
        }
        match &event.event {
            InputEvent::Pointer(pointer) if pointer.phase == Phase::Down => {
                // Nothing under a button or the card hears of the press.
                if let Some(spot) = self.spot_at(bounds, pointer.position) {
                    ctx.focus();
                    if let Some(spot) = spot.filter(|_| pointer.button == MouseButton::Left) {
                        self.press(spot, ctx);
                        self.point_at(bounds, pointer.position);
                    }
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if !self.has_texts() => self.answer_key(*key, event, ctx),
            InputEvent::Key {
                key, down: true, ..
            } if self.run_key(*key, event, ctx) => return,
            _ => {}
        }
        if !self.has_texts() {
            return;
        }
        self.panes.keep_holder(bounds, self.showing_base);
        self.panes.event(bounds, self.showing_base, ctx, event);
        self.follow();
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.paint_between(ctx, 1.0);
    }

    fn paint_between(&self, ctx: &mut Paint<'_>, fraction: f32) {
        if ctx.bounds.is_empty() {
            return;
        }
        let over = self.lit.filter(|_| ctx.hovered);
        match &self.shown {
            Shown::Nothing => {
                let theme = ctx.theme;
                ctx.canvas.fill_rect(ctx.bounds, theme.background);
                let wide = (ctx.bounds.width - 2.0 * space::EDGE).max(0.0);
                let row = Rect::new(ctx.bounds.x + space::EDGE, ctx.bounds.y, wide, height::HEAD);
                parts::word(
                    ctx.canvas,
                    &Font::ui(),
                    row,
                    "No merge editor open",
                    text::NAME,
                    theme.quiet(),
                );
            }
            Shown::Question(asks) => {
                let chosen = ctx.focus_visible().then_some(self.answer);
                Question::new(asks, ctx.bounds).paint(ctx, over, chosen);
            }
            Shown::Texts(_) => {
                self.panes
                    .paint(ctx.bounds, self.showing_base, ctx, fraction);
                // Where the lines are is known once the texts are painted.
                self.over(ctx.bounds).paint(ctx, over);
            }
        }
    }
}

/// The stretch in which `new` differs from `old`, and what stands there now. The caret, at the byte `caret` of `new`,
/// tells which of two equal letters beside each other was typed or taken away.
fn difference<'a>(old: &str, new: &'a str, caret: usize) -> (Range<usize>, &'a str) {
    let more = new.len().saturating_sub(old.len());
    let less = old.len().saturating_sub(new.len());
    let at = caret.saturating_sub(more);
    let same = |a: Option<&str>, b: Option<&str>| a.is_some() && a == b;
    if same(old.get(..at), new.get(..at)) && same(old.get(at + less..), new.get(at + more..)) {
        return (at..at + less, &new[at..at + more]);
    }
    let letters = old.chars().zip(new.chars());
    let start: usize = letters
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let letters = old[start..].chars().rev().zip(new[start..].chars().rev());
    let end: usize = letters
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    (start..old.len() - end, &new[start..new.len() - end])
}
