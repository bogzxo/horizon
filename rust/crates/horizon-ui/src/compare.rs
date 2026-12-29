//! Two versions of a text, beside each other or as one.
//!
//! What stands on the screen are ordinary editors. The lines that only one side has are blank rows in the other, so that whatever
//! is the same in both is level, and long stretches of it can be folded away.
//!
//! What the texts are, what can be done with a change and what comes of it is known by a [`CompareModel`]. A [`CompareView`] with
//! `()` only shows them.

mod compared;
mod host;
mod text;
mod values;

#[cfg(test)]
mod tests;

use std::ops::{Deref, DerefMut};

use glam::Vec2;
use horizon_core::Color;
use horizon_text::TextPosition;

use self::compared::{Compared, Same, with_lines};
pub use self::compared::{WordMark, changed_words};
pub(crate) use self::host::text_aloud;
use self::text::lines_of;
pub use self::text::{DiffHunk, DiffRun, DiffText, diff_lines, split_diff_lines};
pub use self::values::ValueChange;
use self::values::Values;
use crate::Theme;
use crate::editor::{BlankRows, CodeEditor, LineHighlight, RangeHighlight};

/// Whose the blank rows of an editor are: those that keep the sides level, and the one that stands for lines that are folded away.
const LEVEL: &str = "level";
const HIDDEN: &str = "unchanged";

/// How comparisons are shown. That is the choice of whoever looks at them, and mostly the same for all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CompareLook {
    /// Both versions as one text, with the lines that went above those that came for them.
    pub unified: bool,
    /// Lines with other whitespace at their start or end are the same.
    pub ignore_space: bool,
    /// Long stretches without a change are folded.
    pub hide_unchanged: bool,
}

/// What stands above one side of a comparison.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompareSide {
    pub name: String,
    /// What it is, in quiet words.
    pub says: String,
}

impl CompareSide {
    pub fn new(name: impl Into<String>, says: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            says: says.into(),
        }
    }
}

/// Something that can be done with a single change, on a button over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangeButton {
    pub label: &'static str,
    /// What it does, in the words of its tooltip.
    pub tip: &'static str,
}

/// What a program knows about the two versions in a [`CompareView`].
pub trait CompareModel: Sized + 'static {
    /// The things that can be done with a change.
    type Does: Copy + PartialEq + 'static;

    /// The buttons over a change, from left to right. `is_editable` when the new side can be written.
    fn buttons(&self, _is_editable: bool) -> Vec<(Self::Does, ChangeButton)> {
        Vec::new()
    }

    /// A button of a change was pressed, or [`CompareView::act`] was called for it.
    fn acts(_view: &mut CompareView<Self>, _does: Self::Does, _change: usize) {}

    /// What changed by the values in the text. They are shown first where there are any.
    fn values(&self, _before: &str, _now: &str) -> Vec<ValueChange> {
        Vec::new()
    }

    /// Somebody wants to see it like this. A program with several comparisons remembers it and gives it to the others.
    fn looks(&mut self, _look: CompareLook) {}
}

impl CompareModel for () {
    type Does = ();
}

/// Where [`CompareView::step_change`] went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeStep {
    /// To the change with this index (0-based, in the order of the hunks).
    Moved(usize),
    /// There is no change further that way: "that's the last change" / "that's the first change".
    AtEnd,
}

/// The colors behind changed lines, behind the words in them that changed, and of the numbers of those lines.
#[derive(Clone, Copy, PartialEq)]
struct Colors {
    added: Color,
    removed: Color,
    added_words: Color,
    removed_words: Color,
    added_number: Color,
    removed_number: Color,
}

impl Colors {
    /// A light page needs about twice as much of a color as a dark one before a line stands out from the white.
    fn of(theme: &Theme) -> Self {
        let (line, words) = if theme.is_dark() {
            (0.11, 0.30)
        } else {
            (0.20, 0.34)
        };
        Self {
            added: theme.success.with_alpha(line),
            removed: theme.danger.with_alpha(line),
            added_words: theme.success.with_alpha(words),
            removed_words: theme.danger.with_alpha(words),
            added_number: theme.go(),
            removed_number: theme.wrong(),
        }
    }
}

/// Two versions of a text with what is different between them. The new one can be written unless it is locked. It derefs to its model.
pub struct CompareView<M: CompareModel = ()> {
    model: M,
    look: CompareLook,
    before_text: String,
    /// The right side as it was saved last.
    after_text: String,
    /// The new side can be written. Its editor may still be read-only for a while.
    is_editable: bool,
    compared: Compared,
    /// Both versions as one text, made when it is on screen.
    unified: Option<DiffText>,
    /// Nothing is different but the whitespace that isn't looked at.
    only_space: bool,
    /// The stretches that are folded away now.
    hidden: Vec<Same>,
    /// The change that the caret is at, or that was gone to last.
    current: usize,
    focus_right: bool,
    drag_pane: Option<bool>,
    live_version: u64,
    /// How far each side was scrolled, and the line of the caret, when they were looked at last.
    scrolled: [Vec2; 2],
    caret_line: usize,
    left_editor: CodeEditor,
    right_editor: CodeEditor,
    unified_editor: CodeEditor,
    values: Values,
    colors: Colors,
    pointer: Vec2,
    /// The change that the pointer is at.
    over: Option<usize>,
    sides: [CompareSide; 2],
}

impl<M: CompareModel> Deref for CompareView<M> {
    type Target = M;

    fn deref(&self) -> &M {
        &self.model
    }
}

impl<M: CompareModel> DerefMut for CompareView<M> {
    fn deref_mut(&mut self) -> &mut M {
        &mut self.model
    }
}

fn show_change_lines(
    editor: &mut CodeEditor,
    lines: Vec<LineHighlight>,
    words: Vec<RangeHighlight>,
) {
    editor.set_line_highlights(lines);
    editor.set_range_highlights(words);
}

fn word(mark: &WordMark, line: usize, color: Color) -> RangeHighlight {
    RangeHighlight {
        line,
        column: mark.column,
        length: mark.length,
        color,
    }
}

impl CompareView {
    /// Two texts that nothing is done with but to look at them.
    pub fn new(path: &str, before: impl Into<String>, now: impl Into<String>) -> Self {
        Self::of((), path, before, now)
    }
}

impl<M: CompareModel> CompareView<M> {
    /// The texts `before` and `now`, in the language that the name of the file at `path` says.
    pub fn of(model: M, path: &str, before: impl Into<String>, now: impl Into<String>) -> Self {
        let (before_text, after_text) = (before.into(), now.into());
        let editor = |text: &str| {
            let mut editor = CodeEditor::new(text);
            // Both sides stay level while one of them is searched.
            editor.set_find_over_text(true);
            editor.read_only = true;
            editor.check_syntax = false;
            // A fold on one side would have to be one on the other, where the lines may be others.
            editor.set_folding(false);
            editor.set_file_path(path);
            editor
        };
        let right_editor = editor(&after_text);
        let mut view = Self {
            model,
            sides: [
                CompareSide::new("Before", ""),
                CompareSide::new("Current", ""),
            ],
            look: CompareLook::default(),
            is_editable: false,
            compared: Compared::default(),
            unified: None,
            only_space: false,
            hidden: Vec::new(),
            current: 0,
            focus_right: true,
            drag_pane: None,
            live_version: right_editor.document().version(),
            scrolled: [Vec2::ZERO; 2],
            caret_line: 0,
            left_editor: editor(&before_text),
            right_editor,
            unified_editor: editor(""),
            values: Values::default(),
            colors: Colors::of(&Theme::default()),
            pointer: Vec2::new(-1.0, -1.0),
            over: None,
            before_text,
            after_text,
        };
        view.dress(|_| {});
        let now = view.after_text.clone();
        view.compare(&now);
        // What changes later on may be the first value that does. It stays with the lines then.
        view.values.on = !view.values.changes.is_empty();
        view
    }

    #[must_use]
    pub fn with_sides(mut self, sides: [CompareSide; 2]) -> Self {
        self.sides = sides;
        self
    }

    /// Whether the new side can be written.
    pub fn is_editable(&self) -> bool {
        self.is_editable
    }

    pub fn set_editable(&mut self, is_editable: bool) {
        self.is_editable = is_editable;
        self.right_editor.read_only = !is_editable;
    }

    /// Gives each of its editors a look, such as the size of the text. What only suits a text by itself is left out.
    pub fn dress(&mut self, mut dress: impl FnMut(&mut CodeEditor)) {
        for editor in self.editors_mut() {
            dress(editor);
            editor.set_minimap(false);
            editor.line_numbers = true;
            editor.sticky_scroll = false;
            editor.problem_text = false;
        }
        for editor in [&mut self.left_editor, &mut self.right_editor] {
            // A line that takes more rows on one side than on the other would put the rest out of step.
            editor.set_word_wrap(false);
        }
    }

    pub fn look(&self) -> CompareLook {
        self.look
    }

    pub fn set_look(&mut self, look: CompareLook) {
        let was = std::mem::replace(&mut self.look, look);
        if was == look {
            return;
        }
        if was.ignore_space != look.ignore_space {
            let live = self.right_editor.document().text();
            self.compare(&live);
        }
        if (was.ignore_space, was.hide_unchanged) != (look.ignore_space, look.hide_unchanged) {
            self.hidden = if look.hide_unchanged {
                self.compared.same()
            } else {
                Vec::new()
            };
        }
        if was.unified != look.unified {
            self.unified = None;
        }
        self.write_unified();
        self.mark();
        self.fold();
    }

    /// Shows the lines like this from now on, as somebody asked for, and tells the model.
    pub fn choose_look(&mut self, look: CompareLook) {
        self.values.on = false;
        if look != self.look {
            self.set_look(look);
            self.model.looks(look);
        }
    }

    /// Shows both versions as one text, or beside each other.
    pub fn show_unified(&mut self, unified: bool) {
        self.choose_look(CompareLook {
            unified,
            ..self.look
        });
    }

    /// Whether lines with other whitespace at their ends count as the same from now on.
    pub fn toggle_ignore_space(&mut self) -> bool {
        self.choose_look(CompareLook {
            ignore_space: !self.look.ignore_space,
            ..self.look
        });
        self.look.ignore_space
    }

    /// Whether long stretches without a change are folded from now on.
    pub fn toggle_hide_unchanged(&mut self) -> bool {
        self.choose_look(CompareLook {
            hide_unchanged: !self.look.hide_unchanged,
            ..self.look
        });
        self.look.hide_unchanged
    }

    /// The values that are different, where the model knows of any.
    pub fn value_changes(&self) -> &[ValueChange] {
        &self.values.changes
    }

    pub fn shows_values(&self) -> bool {
        self.values.shows()
    }

    /// Goes between the values and the lines. `false` when there are no values.
    pub fn toggle_values(&mut self) -> bool {
        if self.values.changes.is_empty() {
            return false;
        }
        self.values.on = !self.values.on;
        true
    }

    pub fn before_text(&self) -> &str {
        &self.before_text
    }

    pub fn after_text(&self) -> &str {
        &self.after_text
    }

    pub fn is_right_dirty(&self) -> bool {
        self.is_editable() && !self.right_editor.document().text_equals(&self.after_text)
    }

    pub fn sides(&self) -> &[CompareSide; 2] {
        &self.sides
    }

    /// What stands above the two sides from now on.
    pub fn set_sides(&mut self, sides: [CompareSide; 2]) {
        self.sides = sides;
    }

    pub fn hunks(&self) -> &[DiffHunk] {
        &self.compared.hunks
    }

    /// Which of the changes it is at.
    pub fn summary(&self) -> String {
        match self.compared.hunks.len() {
            0 if self.only_space => "whitespace changes only".to_owned(),
            0 => "no changes".to_owned(),
            count => format!("change {} of {count}", self.current.min(count - 1) + 1),
        }
    }

    pub fn left_editor(&self) -> &CodeEditor {
        &self.left_editor
    }

    pub fn right_editor(&self) -> &CodeEditor {
        &self.right_editor
    }

    pub fn right_editor_mut(&mut self) -> &mut CodeEditor {
        &mut self.right_editor
    }

    /// Compares again with the right side as it is now. What was saved last stays the same, so unsaved edits do too.
    pub fn sync_from_right_editor(&mut self) {
        self.live_version = self.right_editor.document().version();
        let live = self.right_editor.document().text();
        self.compare(&live);
        // The lines of the left side are where they were. A stretch that the caret came into opens.
        let caret = self.right_editor.caret_position().line;
        self.keep_hidden(false);
        self.hidden
            .retain(|same| !(same.new + 1..=same.new + same.lines).contains(&caret));
        self.fold();
    }

    /// The new side was read again, and the old one with it if there is a text for it. What was typed on the right goes, and one
    /// step of undo brings it back.
    pub fn read_again(&mut self, before: Option<&str>, now: &str) {
        if let Some(before) = before {
            self.before_text = before.to_owned();
            self.left_editor.document_mut().replace(before);
        }
        self.right_editor.document_mut().replace(now);
        self.sync_from_right_editor();
        self.mark_saved();
    }

    /// There is another old text, and maybe another new one. Without one the right side stays as it was written. Whether anything
    /// is different from before.
    pub fn take_versions(&mut self, before: &str, after: Option<&str>) -> bool {
        let after = after.filter(|after| **after != self.after_text);
        if before == self.before_text && after.is_none() {
            return false;
        }
        if before != self.before_text {
            self.before_text = before.to_owned();
            self.left_editor.document_mut().replace(before);
        }
        if let Some(after) = after {
            self.right_editor.document_mut().replace(after);
            self.after_text = after.to_owned();
        }
        self.live_version = self.right_editor.document().version();
        let live = self.right_editor.document().text();
        self.compare(&live);
        if after.is_none() {
            self.keep_hidden(true);
        } else if self.look.hide_unchanged {
            self.hidden = self.compared.same();
        } else {
            self.hidden.clear();
        }
        self.fold();
        true
    }

    /// Marks the current right-side text as the saved baseline (`after_text`).
    pub fn mark_saved(&mut self) {
        self.after_text = self.right_editor.document().text();
    }

    fn compare(&mut self, after: &str) {
        self.compared = Compared::new(&self.before_text, after, self.look.ignore_space);
        self.only_space = self.look.ignore_space
            && self.compared.hunks.is_empty()
            && lines_of(&self.before_text) != lines_of(after);
        self.current = self
            .current
            .min(self.compared.hunks.len().saturating_sub(1));
        self.over = None;
        let [old, new] = self.compared.blanks();
        self.left_editor.set_blank_rows(LEVEL, &old);
        self.right_editor.set_blank_rows(LEVEL, &new);
        self.unified = None;
        self.write_unified();
        self.mark();
        self.values.set(self.model.values(&self.before_text, after));
    }

    /// Wears the colors of a theme that may be another one than when it was seen last.
    pub fn take_colors(&mut self, theme: &Theme) {
        let colors = Colors::of(theme);
        if self.colors != colors {
            self.colors = colors;
            self.mark();
        }
    }

    fn write_unified(&mut self) {
        if !self.look.unified || self.unified.is_some() {
            return;
        }
        let live = self.right_editor.document().text();
        let text = DiffText::with_hunks(&self.before_text, &live, &self.compared.hunks);
        let editor = &mut self.unified_editor;
        if !editor.document().text_equals(&text.text) {
            let scroll = editor.scroll_offset();
            editor.document_mut().replace(&text.text);
            editor.set_scroll_offset(scroll);
        }
        editor.set_diff_line_numbers(Some(text.numbers()));
        self.unified = Some(text);
    }

    /// Colors what changed.
    fn mark(&mut self) {
        let Colors {
            added,
            removed,
            added_words,
            removed_words,
            added_number,
            removed_number,
        } = self.colors;
        let Compared {
            hunks,
            old_words,
            new_words,
            ..
        } = &self.compared;
        let run = |lines: std::ops::Range<usize>, color, number| {
            (!lines.is_empty()).then(|| LineHighlight {
                line: lines.start,
                count: lines.len(),
                color,
                number: Some(number),
            })
        };
        show_change_lines(
            &mut self.left_editor,
            hunks
                .iter()
                .filter_map(|hunk| run(hunk.old(), removed, removed_number))
                .collect(),
            old_words
                .iter()
                .map(|mark| word(mark, mark.line, removed_words))
                .collect(),
        );
        show_change_lines(
            &mut self.right_editor,
            hunks
                .iter()
                .filter_map(|hunk| run(hunk.new(), added, added_number))
                .collect(),
            new_words
                .iter()
                .map(|mark| word(mark, mark.line, added_words))
                .collect(),
        );
        let Some(text) = &self.unified else { return };
        let runs = text.runs.iter().map(|run| LineHighlight {
            line: run.line,
            count: run.count,
            color: if run.added { added } else { removed },
            number: Some(if run.added {
                added_number
            } else {
                removed_number
            }),
        });
        // Where in the one text a line of a change is: first come the old lines, and then the new ones.
        let place = |mark: &WordMark, right: bool| {
            let of = if right { DiffHunk::new } else { DiffHunk::old };
            let at = hunks.partition_point(|hunk| of(*hunk).end <= mark.line);
            let before = if right { hunks[at].old_count } else { 0 };
            text.changes[at] + before + mark.line - of(hunks[at]).start
        };
        let mut words: Vec<RangeHighlight> = old_words
            .iter()
            .map(|mark| word(mark, place(mark, false), removed_words))
            .collect();
        words.extend(
            new_words
                .iter()
                .map(|mark| word(mark, place(mark, true), added_words)),
        );
        show_change_lines(&mut self.unified_editor, runs.collect(), words);
    }

    /// Drops the folded stretches that something changed in, and finds the others in the side that has new lines. `by_right` when
    /// the right side is as it was.
    fn keep_hidden(&mut self, by_right: bool) {
        let compared = &self.compared;
        self.hidden.retain_mut(|same| {
            let from = if by_right { same.new } else { same.old };
            let beside = compared
                .beside(from, by_right)
                .filter(|_| compared.is_same(from, from + same.lines, by_right));
            let Some(beside) = beside else { return false };
            *(if by_right {
                &mut same.old
            } else {
                &mut same.new
            }) = beside;
            true
        });
    }

    /// The line that a folded stretch begins after, in each of the editors.
    fn header(&self, same: &Same) -> [usize; 3] {
        let unified = self
            .unified
            .as_ref()
            .and_then(|text| text.new_lines.get(same.new))
            .copied();
        [same.old, same.new, unified.unwrap_or(0)]
    }

    fn fold(&mut self) {
        let headers: Vec<[usize; 3]> = self.hidden.iter().map(|same| self.header(same)).collect();
        let unified = self.unified.is_some();
        let editors = [
            &mut self.left_editor,
            &mut self.right_editor,
            &mut self.unified_editor,
        ];
        for (pane, editor) in editors
            .into_iter()
            .enumerate()
            .take(if unified { 3 } else { 2 })
        {
            let want: Vec<(usize, usize)> = headers
                .iter()
                .zip(&self.hidden)
                .map(|(at, same)| (at[pane], at[pane] + same.lines))
                .collect();
            let has = |line: &usize| want.binary_search_by_key(line, |fold| fold.0).is_ok();
            let folded = editor.folded_lines();
            let open: Vec<usize> = folded.iter().copied().filter(|line| !has(line)).collect();
            if !open.is_empty() {
                editor.unfold_lines(&open);
            }
            let missing: Vec<_> = want
                .iter()
                .copied()
                .filter(|fold| !folded.contains(&fold.0))
                .collect();
            editor.fold_lines(&missing);
            let rows: Vec<BlankRows> = want
                .iter()
                .map(|fold| BlankRows {
                    line: fold.0,
                    above: false,
                    rows: 1,
                })
                .collect();
            editor.set_blank_rows(HIDDEN, &rows);
        }
    }

    /// What was opened on one side, by the pointer or because the caret went there, is opened on the other.
    fn follow_folds(&mut self) {
        if self.hidden.is_empty() {
            return;
        }
        let folded = [&self.left_editor, &self.right_editor, &self.unified_editor]
            .map(CodeEditor::folded_lines);
        let panes = if self.look.unified { 2..3 } else { 0..2 };
        let headers: Vec<[usize; 3]> = self.hidden.iter().map(|same| self.header(same)).collect();
        let mut stays = headers
            .iter()
            .map(|at| panes.clone().all(|pane| folded[pane].contains(&at[pane])));
        let before = self.hidden.len();
        self.hidden.retain(|_| stays.next().unwrap_or(false));
        if self.hidden.len() != before {
            self.fold();
        }
    }

    fn open_hidden(&mut self, at: usize) {
        if at < self.hidden.len() {
            self.hidden.remove(at);
            self.fold();
        }
    }

    /// Both sides show the same place, whichever was scrolled.
    fn follow_scroll(&mut self) {
        if self.look.unified {
            return;
        }
        let now = [
            self.left_editor.scroll_offset(),
            self.right_editor.scroll_offset(),
        ];
        if now == self.scrolled {
            return;
        }
        let moved = [now[0] != self.scrolled[0], now[1] != self.scrolled[1]];
        let leads = usize::from(moved[1] && (self.focus_right || !moved[0]));
        // The other side may have shorter lines and not go as far to the right. That doesn't bring this one back.
        let mut to = now[1 - leads];
        if now[leads].x != self.scrolled[leads].x {
            to.x = now[leads].x;
        }
        if now[leads].y != self.scrolled[leads].y {
            to.y = now[leads].y;
        }
        let other = if leads == 1 {
            &mut self.left_editor
        } else {
            &mut self.right_editor
        };
        other.set_scroll_offset(to);
        self.scrolled = [
            self.left_editor.scroll_offset(),
            self.right_editor.scroll_offset(),
        ];
    }

    /// The change that the caret is in, or the last one before it, is the one that is counted.
    fn follow_caret(&mut self) {
        let line = self.focused_caret().line;
        if line == self.caret_line {
            return;
        }
        self.caret_line = line;
        self.current = self
            .starts()
            .partition_point(|&start| start <= line)
            .saturating_sub(1);
    }

    /// After anything that may have changed or moved one of the editors.
    fn settle(&mut self) {
        if self.right_editor.document().version() != self.live_version {
            self.sync_from_right_editor();
        } else {
            self.follow_folds();
        }
        self.follow_scroll();
        self.follow_caret();
    }

    /// The first line of every change in the editor that has the keyboard.
    fn starts(&self) -> Vec<usize> {
        match &self.unified {
            Some(text) if self.look.unified => text.changes.clone(),
            _ if self.focus_right => self
                .compared
                .hunks
                .iter()
                .map(|hunk| hunk.new_start)
                .collect(),
            _ => self
                .compared
                .hunks
                .iter()
                .map(|hunk| hunk.old_start)
                .collect(),
        }
    }

    /// Navigates to the hunk containing or nearest after 0-based `line`.
    pub fn jump_to_line(&mut self, line: usize) {
        let at = self
            .compared
            .hunks
            .iter()
            .position(|hunk| hunk.new().end >= line);
        self.go_to_hunk(at.unwrap_or(0));
    }

    /// On to the next change after the caret, or back to the one before it, in the editor that has the keyboard. Unlike
    /// [`Self::next_hunk`] it does not wrap round: past the last (or first) change it stays put and says [`ChangeStep::AtEnd`].
    pub fn step_change(&mut self, forward: bool) -> ChangeStep {
        let caret = self.focused_caret().line;
        let starts = self.starts();
        let target = if forward {
            starts.iter().position(|&start| start > caret)
        } else {
            starts.iter().rposition(|&start| start < caret)
        };
        match target {
            Some(index) => {
                self.go_to_hunk(index);
                ChangeStep::Moved(index)
            }
            None => ChangeStep::AtEnd,
        }
    }

    pub fn next_hunk(&mut self) -> Option<usize> {
        match self.step_change(true) {
            ChangeStep::Moved(index) => Some(index),
            ChangeStep::AtEnd => self.go_to_hunk(0),
        }
    }

    pub fn prev_hunk(&mut self) -> Option<usize> {
        match self.step_change(false) {
            ChangeStep::Moved(index) => Some(index),
            ChangeStep::AtEnd => self.go_to_hunk(self.compared.hunks.len().checked_sub(1)?),
        }
    }

    pub fn go_to_hunk(&mut self, index: usize) -> Option<usize> {
        let hunk = *self.compared.hunks.get(index)?;
        // Stepping through changes is a matter of lines
        self.values.on = false;
        let place = |editor: &mut CodeEditor, line| {
            let at = editor.document().clamp(TextPosition::new(line, 0));
            editor.document_mut().move_to(at, false);
        };
        place(&mut self.left_editor, hunk.old_start);
        place(&mut self.right_editor, hunk.new_start);
        if let Some(text) = &self.unified {
            place(&mut self.unified_editor, text.changes[index]);
        }
        self.focused_editor_mut().reveal_caret_in_the_middle();
        self.current = index;
        self.caret_line = self.focused_caret().line;
        Some(index)
    }

    /// What can be done with a change here.
    pub fn buttons(&self) -> Vec<(M::Does, ChangeButton)> {
        self.model.buttons(self.is_editable())
    }

    /// Makes a change the one that commands mean, unless the caret is in it already. What is in view stays.
    fn choose(&mut self, index: usize) {
        self.current = index;
        if self.change_at_caret() == Some(index) {
            return;
        }
        let hunk = self.compared.hunks[index];
        let line = match (&self.unified, self.focus_right) {
            (Some(text), _) if self.look.unified => text.changes[index],
            (_, true) => hunk.new_start,
            (_, false) => hunk.old_start,
        };
        let editor = self.focused_editor_mut();
        let at = editor.document().clamp(TextPosition::new(line, 0));
        editor.document_mut().move_to(at, false);
        self.caret_line = self.focused_caret().line;
    }

    /// The line of the file on the right that belongs to where the caret is.
    pub fn line_in_file(&self) -> usize {
        let line = self.focused_caret().line;
        match &self.unified {
            Some(text) if self.look.unified => text.new_lines.partition_point(|&at| at < line),
            _ if self.focus_right => line,
            _ => self.compared.beside(line, false).unwrap_or_else(|| {
                let at = self
                    .compared
                    .hunks
                    .partition_point(|hunk| hunk.old().end <= line);
                self.compared.hunks.get(at).map_or(0, |hunk| hunk.new_start)
            }),
        }
    }

    /// The change that the caret is in.
    pub fn change_at_caret(&self) -> Option<usize> {
        let line = self.focused_caret().line;
        let start = *self.starts().get(self.current)?;
        let hunk = self.compared.hunks[self.current];
        let count = match self.look.unified {
            true => hunk.old_count + hunk.new_count,
            false if self.focus_right => hunk.new_count,
            false => hunk.old_count,
        };
        // Where lines were only taken out, the caret is on the line after them.
        (start..start + count.max(1))
            .contains(&line)
            .then_some(self.current)
    }

    /// Does something with one change, as its button does. `false` if there is no such change or that can't be done here.
    pub fn act(&mut self, does: M::Does, change: usize) -> bool {
        let can = change < self.compared.hunks.len()
            && self.buttons().iter().any(|(can, _)| *can == does);
        if can {
            M::acts(self, does, change);
        }
        can
    }

    /// The old text with one change in it as the new side has it now, and whether nothing is different any more after that.
    pub fn before_with(&self, change: usize) -> (String, bool) {
        let hunk = self.compared.hunks[change];
        let now = self.right_editor.document().text();
        let text = with_lines(&self.before_text, hunk.old(), &now, hunk.new());
        let is_all = lines_of(&text) == lines_of(&now) && !self.is_right_dirty();
        (text, is_all)
    }

    /// The new text without one of its changes, and whether nothing is different any more after that.
    pub fn after_without(&self, change: usize) -> (String, bool) {
        let hunk = self.compared.hunks[change];
        let now = self.right_editor.document().text();
        let text = with_lines(&now, hunk.new(), &self.before_text, hunk.old());
        let is_all = lines_of(&text) == lines_of(&self.before_text);
        (text, is_all)
    }

    /// Puts the lines of the old text back in the new one for a change, as one step that can be undone.
    pub fn put_back(&mut self, change: usize) {
        let hunk = self.compared.hunks[change];
        let lines: Vec<&str> = lines_of(&self.before_text)[hunk.old()].to_vec();
        put_lines(&mut self.right_editor, hunk.new(), &lines);
        self.settle();
    }

    /// Whether the right side is the one that has the keyboard.
    pub fn focus_right(&self) -> bool {
        self.focus_right
    }

    /// Gives the keyboard to the other side, at the line beside the one that the caret is in. One text has only one side.
    pub fn focus_other_side(&mut self) {
        if self.look.unified || self.values.shows() {
            return;
        }
        let line = self.focused_caret().line;
        let beside = self
            .compared
            .beside(line, self.focus_right)
            .unwrap_or_else(|| {
                // Within a change it is the same one on the other side.
                let hunk = self.compared.hunks.get(self.current);
                hunk.map_or(line, |hunk| {
                    if self.focus_right {
                        hunk.old_start
                    } else {
                        hunk.new_start
                    }
                })
            });
        self.focus_right = !self.focus_right;
        let editor = self.focused_editor_mut();
        let at = editor.document().clamp(TextPosition::new(beside, 0));
        editor.document_mut().move_to(at, false);
        self.caret_line = at.line;
    }

    /// The editor that currently has the caret (unified view always uses the unified pane).
    pub fn focused_editor(&self) -> &CodeEditor {
        match self.look.unified {
            true => &self.unified_editor,
            false if self.focus_right => &self.right_editor,
            false => &self.left_editor,
        }
    }

    pub fn focused_editor_mut(&mut self) -> &mut CodeEditor {
        match self.look.unified {
            true => &mut self.unified_editor,
            false if self.focus_right => &mut self.right_editor,
            false => &mut self.left_editor,
        }
    }

    /// The left side, the right one and the one text.
    pub fn editors_mut(&mut self) -> [&mut CodeEditor; 3] {
        [
            &mut self.left_editor,
            &mut self.right_editor,
            &mut self.unified_editor,
        ]
    }

    /// Caret of the pane that has the keyboard, for the status bar.
    pub fn focused_caret(&self) -> TextPosition {
        self.focused_editor().caret_position()
    }

    /// The size that Ctrl with the wheel gave the text of one of the editors, once.
    pub fn take_zoomed_font_size(&mut self) -> Option<f32> {
        self.editors_mut()
            .into_iter()
            .filter_map(CodeEditor::take_zoomed_font_size)
            .next()
    }

    /// The file has another name, which may be one of another language.
    pub fn set_file_path(&mut self, path: &str) {
        for editor in self.editors_mut() {
            editor.set_file_path(path);
        }
    }

    /// Ends a drag in one of its texts. What it has reached stays.
    pub fn end_drag(&mut self) {
        for editor in self.editors_mut() {
            editor.end_drag();
        }
    }
}

/// Puts `lines` in place of the lines `at` of the text, as one step that can be undone.
fn put_lines(editor: &mut CodeEditor, at: std::ops::Range<usize>, lines: &[&str]) {
    let document = editor.document();
    let count = document.line_count();
    let end_of = |line: usize| TextPosition::new(line, document.line_at(line).len());
    // An empty text has a line all the same, and it goes with the first ones that come in.
    let empty = count == 1 && document.line_at(0).is_empty();
    let mut text = lines.join("\n");
    let (from, to) = if at.end < count && !empty {
        if !lines.is_empty() {
            text.push('\n');
        }
        (TextPosition::new(at.start, 0), TextPosition::new(at.end, 0))
    } else if at.start > 0 {
        if !lines.is_empty() {
            text.insert(0, '\n');
        }
        (end_of(at.start - 1), end_of(count - 1))
    } else {
        (TextPosition::new(0, 0), end_of(count - 1))
    };
    editor.replace_range(from, to, &text);
}
