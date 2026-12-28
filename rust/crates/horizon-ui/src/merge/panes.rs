//! The texts of a merge. Both sides and what they had in common are read, the result between them is written in
//! like any other text. Each is a code editor, so the caret, selecting, line numbers and colors are those of a file.

use std::ops::Range;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, MouseButton, Phase};
use horizon_text::TextDocument;

use super::blocks::{MergeBlock, joined};
use super::{MergeRegion, MergeTexts};
use crate::compare::{WordMark, changed_words};
use crate::editor::{BlankRows, CodeEditor, LineHighlight, RangeHighlight};
use crate::look::{Family, height, line};
use crate::theme::Tone;
use crate::{ContextMenuEntry, Cursor, EventCtx, Paint, Theme, Widget};

pub(super) const TITLE_HEIGHT: f32 = height::BUTTON;
/// The line between two texts belongs to neither of them.
const GAP: f32 = line::THIN;
/// From here on the three texts stand beside each other, below it the sides are over the result. Each has room for a line of
/// usual length then, and the result for the row that answers a conflict.
const THREE_BESIDE: f32 = 1800.0;
/// Below this there is only room for the result.
const TWO_BESIDE: f32 = 480.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pane {
    Current,
    Result,
    Incoming,
    Base,
}

const PANES: [Pane; 4] = [Pane::Current, Pane::Result, Pane::Incoming, Pane::Base];

/// Who the rows belong to that stand for a conflict where a text has no line of it.
const NOTHING: &str = "no lines in this conflict";

/// The colors of the sides and of the state a conflict is in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Colors {
    pub mine: Color,
    pub theirs: Color,
    base: Color,
    pub open: Color,
    pub decided: Color,
    /// How much of its color a line has, the same in the conflict that is looked at, and how much a word has.
    line: f32,
    looked_at: f32,
    word: f32,
}

impl Colors {
    /// A light page needs about twice as much of a color as a dark one before a line stands out from the white.
    pub(super) fn of(theme: &Theme) -> Self {
        let [line, looked_at, word] = if theme.is_dark() {
            [0.11, 0.17, 0.30]
        } else {
            [0.20, 0.28, 0.34]
        };
        Self {
            mine: theme.ink_of(Tone::Info),
            theirs: theme.kind(Family::Script),
            base: theme.quiet(),
            open: theme.held(),
            decided: theme.go(),
            line,
            looked_at,
            word,
        }
    }

    pub(super) const fn of_text(&self, pane: Pane, is_decided: bool) -> Color {
        match pane {
            Pane::Current => self.mine,
            Pane::Incoming => self.theirs,
            Pane::Base => self.base,
            Pane::Result if is_decided => self.decided,
            Pane::Result => self.open,
        }
    }
}

/// The words of a conflict that are different, line by line from its first one: in the own lines, in those of the other side, and in
/// the own lines where they stand in the result until somebody has decided.
#[derive(Debug, Default)]
struct Words {
    mine: Vec<WordMark>,
    theirs: Vec<WordMark>,
    open: Vec<WordMark>,
}

impl Words {
    fn of(region: &MergeRegion) -> Self {
        let MergeRegion::Conflict {
            base_lines,
            mine_lines,
            theirs_lines,
            ..
        } = region
        else {
            return Self::default();
        };
        let [mine, theirs] = [mine_lines, theirs_lines]
            .map(|lines| lines.iter().map(String::as_str).collect::<Vec<_>>());
        let (open, against) = changed_words(&mine, &theirs).unwrap_or_default();
        let Some(base) = base_lines else {
            return Self {
                mine: open.clone(),
                theirs: against,
                open,
            };
        };
        let base = base.iter().map(String::as_str).collect::<Vec<_>>();
        let changed = |lines: &[&str]| changed_words(&base, lines).unwrap_or_default().1;
        Self {
            mine: changed(&mine),
            theirs: changed(&theirs),
            open,
        }
    }
}

pub(super) struct MergePanes {
    codes: [CodeEditor; 4],
    /// The lines of every block in each text.
    lines: [Vec<Range<usize>>; 4],
    /// The row at which every block begins in each text, with the rows without a line before it.
    rows: [Vec<usize>; 4],
    /// The words that are different, for every block.
    words: Vec<Words>,
    /// The text that has the keyboard.
    pub(super) holds: Pane,
    /// The text a button was pressed in, until it is let go.
    drag: Option<Pane>,
    /// The text whose scrolling the others follow.
    leads: Pane,
    colors: Colors,
}

fn reader() -> CodeEditor {
    let mut code = CodeEditor::new("");
    code.read_only = true;
    code.check_syntax = false;
    // The texts stay level with each other while one of them is searched.
    code.set_find_over_text(true);
    code
}

impl MergePanes {
    pub(super) fn new() -> Self {
        let mut codes = [reader(), reader(), reader(), reader()];
        codes[Pane::Result as usize].read_only = false;
        Self {
            codes,
            lines: Default::default(),
            rows: Default::default(),
            words: Vec::new(),
            holds: Pane::Result,
            drag: None,
            leads: Pane::Result,
            colors: Colors::default(),
        }
    }

    pub(super) fn result(&self) -> &CodeEditor {
        &self.codes[Pane::Result as usize]
    }

    pub(super) fn result_mut(&mut self) -> &mut CodeEditor {
        &mut self.codes[Pane::Result as usize]
    }

    pub(super) const fn colors(&self) -> &Colors {
        &self.colors
    }

    pub(super) fn code(&self, pane: Pane) -> &CodeEditor {
        &self.codes[pane as usize]
    }

    /// Gives every text the look of the other editors.
    pub(super) fn dress(&mut self, look: impl Fn(&mut CodeEditor)) {
        for code in &mut self.codes {
            look(code);
            // The texts go along with each other row by row, which lines of several rows and a map of the file would
            // take the room for.
            code.set_word_wrap(false);
            code.set_minimap(false);
            code.sticky_scroll = false;
        }
    }

    pub(super) fn take_zoomed_font_size(&mut self) -> Option<f32> {
        self.codes
            .iter_mut()
            .find_map(CodeEditor::take_zoomed_font_size)
    }

    pub(super) fn open(&mut self, path: &str, texts: &MergeTexts, result: &str) {
        for (pane, given) in [
            (Pane::Current, &texts.mine),
            (Pane::Incoming, &texts.theirs),
            (Pane::Base, &texts.base),
        ] {
            let text = given
                .clone()
                .unwrap_or_else(|| text_of(&texts.regions, pane));
            self.lines[pane as usize] = places(&text, &texts.regions, pane);
            self.codes[pane as usize].set_text(text);
        }
        self.words = texts.regions.iter().map(Words::of).collect();
        self.result_mut().set_text(result);
        for code in &mut self.codes {
            code.set_file_path(path);
        }
        self.holds = Pane::Result;
        self.leads = Pane::Result;
        self.drag = None;
    }

    pub(super) fn close(&mut self) {
        for code in &mut self.codes {
            code.set_text("");
            code.set_blank_rows(NOTHING, &[]);
            code.set_line_highlights(Vec::new());
            code.set_range_highlights(Vec::new());
        }
        self.words.clear();
        self.lines = Default::default();
        self.rows = Default::default();
    }

    /// Puts a result back that was laid aside, with its way back.
    pub(super) fn put_back(&mut self, path: &str, document: TextDocument) {
        let code = self.result_mut();
        *code.document_mut() = document;
        // The colors belong to the text that was here, and are only read again for another file.
        code.set_file_path("");
        code.set_file_path(path);
    }

    /// Goes to `at` in the result, and shows it if it isn't seen.
    pub(super) fn go_to(&mut self, at: usize) {
        let code = self.result_mut();
        let to = code.document().position_of(at);
        code.document_mut().move_to(to, false);
        code.reveal_caret();
        self.leads = Pane::Result;
    }

    /// Colors the conflicts, and gives those a row that have no line in a text.
    pub(super) fn mark(&mut self, blocks: &[MergeBlock], selected: usize) {
        self.lines[Pane::Result as usize] = lines_of(blocks);
        for pane in PANES {
            let lines = &self.lines[pane as usize];
            let is_blank =
                |at: usize| blocks[at].is_conflict() && lines.get(at).is_some_and(Range::is_empty);
            let (mut marks, mut words, mut blanks) = (Vec::new(), Vec::new(), Vec::new());
            for ((at, block), lines) in blocks
                .iter()
                .enumerate()
                .zip(lines)
                .filter(|((_, block), _)| block.is_conflict())
            {
                if lines.is_empty() {
                    blanks.push(blank_at(lines.start));
                    continue;
                }
                let color = self.colors.of_text(pane, !block.is_open());
                let strength = if at == selected {
                    self.colors.looked_at
                } else {
                    self.colors.line
                };
                marks.push(LineHighlight {
                    line: lines.start,
                    count: lines.len(),
                    color: color.with_alpha(strength),
                    number: Some(color),
                });
                let changed = self.words.get(at).map(|words| match pane {
                    Pane::Current => &words.mine[..],
                    Pane::Incoming => &words.theirs,
                    Pane::Result if block.is_open() => &words.open,
                    Pane::Result | Pane::Base => &[],
                });
                let color = color.with_alpha(self.colors.word);
                let place = |mark: &WordMark| RangeHighlight {
                    line: lines.start + mark.line,
                    column: mark.column,
                    length: mark.length,
                    color,
                };
                words.extend(changed.unwrap_or_default().iter().map(place));
            }
            let rows = rows_of(lines, is_blank);
            self.rows[pane as usize] = rows;
            let code = &mut self.codes[pane as usize];
            code.set_line_highlights(marks);
            code.set_range_highlights(words);
            code.set_blank_rows(NOTHING, &blanks);
        }
    }

    /// The blocks that are in view in a text, as it was painted last.
    pub(super) fn shown(&self, pane: Pane) -> Range<usize> {
        let code = &self.codes[pane as usize];
        let first = code.first_visible_line();
        let last = first + code.visible_line_count();
        let lines = &self.lines[pane as usize];
        let from = lines.partition_point(|lines| lines.end < first);
        from..lines
            .partition_point(|lines| lines.start <= last + 1)
            .max(from)
    }

    /// The lines of a block in a text.
    pub(super) fn lines(&self, pane: Pane, at: usize) -> Range<usize> {
        self.lines[pane as usize]
            .get(at)
            .cloned()
            .unwrap_or_default()
    }

    /// The rows of a conflict in a text whose room is `view`, as painted last. `None` when they are out of view.
    pub(super) fn place(&self, pane: Pane, at: usize, view: Rect) -> Option<Rect> {
        let code = &self.codes[pane as usize];
        let lines = self.lines[pane as usize].get(at)?;
        let (y, high) = if lines.is_empty() {
            let blank = blank_at(lines.start);
            let (_, place) = code
                .blank_rows_shown(NOTHING)
                .into_iter()
                .find(|(shown, _)| *shown == blank)?;
            (place.y, place.height)
        } else {
            (
                code.line_top(lines.start)?,
                lines.len() as f32 * code.row_height()?,
            )
        };
        (y + high > view.y && y < view.bottom()).then(|| Rect::new(view.x, y, view.width, high))
    }

    pub(super) fn theme_changed(&mut self, theme: &Theme) {
        self.colors = Colors::of(theme);
        for code in &mut self.codes {
            code.theme_changed(theme);
        }
    }

    pub(super) fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        for code in &mut self.codes {
            code.scale_changed(ui_scale, display_scale);
        }
    }

    pub(super) fn prepare_measure(&mut self, font: &Font) -> bool {
        self.codes
            .iter_mut()
            .fold(false, |repaint, code| code.prepare_measure(font) | repaint)
    }

    pub(super) fn interpolating(&self) -> bool {
        self.codes.iter().any(CodeEditor::interpolating)
    }

    pub(super) fn holder(&self) -> &CodeEditor {
        &self.codes[self.holds as usize]
    }

    /// The result has the keyboard when the text that had it isn't on show any more.
    pub(super) fn keep_holder(&mut self, body: Rect, base: bool) {
        if !layout(body, base)
            .iter()
            .any(|(pane, _)| *pane == self.holds)
        {
            self.holds = Pane::Result;
        }
    }

    fn at(body: Rect, base: bool, point: Vec2) -> Option<(Pane, Rect)> {
        layout(body, base)
            .into_iter()
            .find(|(_, room)| room.contains(point))
    }

    /// The text at `point` and the room it has, without its title.
    pub(super) fn text_at(
        &self,
        body: Rect,
        base: bool,
        point: Vec2,
    ) -> Option<(&CodeEditor, Rect)> {
        let (pane, room) = Self::at(body, base, point)?;
        let room = below_title(room);
        room.contains(point)
            .then(|| (&self.codes[pane as usize], room))
    }

    pub(super) fn cursor(&self, body: Rect, base: bool, point: Vec2) -> Option<Cursor> {
        let (code, room) = self.text_at(body, base, point)?;
        code.cursor(room, point)
    }

    pub(super) fn menu(&self, body: Rect, base: bool, point: Vec2) -> Vec<ContextMenuEntry> {
        self.text_at(body, base, point)
            .map_or_else(Vec::new, |(code, room)| code.context_menu_at(room, point))
    }

    pub(super) fn menu_action(
        &mut self,
        body: Rect,
        base: bool,
        id: &str,
        ctx: &mut EventCtx,
    ) -> bool {
        let Some((pane, room)) = layout(body, base)
            .into_iter()
            .find(|(pane, _)| *pane == self.holds)
        else {
            return false;
        };
        let code = &mut self.codes[pane as usize];
        ctx.forward(below_title(room), |ctx| {
            code.on_context_menu_action(id, ctx)
        })
        .0
    }

    pub(super) fn tick(&mut self, body: Rect, base: bool, ctx: &mut EventCtx, dt: f32) {
        let focused = ctx.focused;
        for (pane, room) in layout(body, base) {
            let code = &mut self.codes[pane as usize];
            ctx.forward(below_title(room), |ctx| {
                ctx.focused = focused && pane == self.holds;
                code.tick(ctx, dt);
            });
        }
        self.go_along(&ctx.font);
    }

    /// Scrolls the other texts to where the one is that was scrolled.
    fn go_along(&mut self, font: &Font) {
        let leader = &self.codes[self.leads as usize];
        let row = leader.effective_line_height(font);
        let top = leader.scroll_pixels() / row;
        for pane in PANES {
            if pane == self.leads {
                continue;
            }
            let to = beside(
                &self.rows[self.leads as usize],
                &self.rows[pane as usize],
                top,
            ) * row;
            let code = &mut self.codes[pane as usize];
            if (code.scroll_pixels() - to).abs() > 0.5 {
                code.set_scroll_pixels(to);
            }
        }
    }

    /// Gives an event to the text it is for.
    pub(super) fn event(&mut self, body: Rect, base: bool, ctx: &mut EventCtx, event: &Event) {
        let rooms = layout(body, base);
        let focused = ctx.focused;
        let one = |panes: &mut Self, pane: Pane, ctx: &mut EventCtx| {
            let Some((_, room)) = rooms.iter().find(|(at, _)| *at == pane) else {
                return;
            };
            let holds = panes.holds == pane;
            let code = &mut panes.codes[pane as usize];
            ctx.forward(below_title(*room), |ctx| {
                ctx.focused = focused && holds;
                code.event(ctx, event);
            });
        };
        // Every text lets go of its caret, its popups and what lights up under the pointer.
        let moves =
            matches!(&event.event, InputEvent::Pointer(pointer) if pointer.phase == Phase::Move);
        if matches!(event.event, InputEvent::Focus(_)) || (moves && self.drag.is_none()) {
            for pane in PANES {
                one(self, pane, ctx);
            }
            return;
        }
        let under = |point: Vec2| Self::at(body, base, point);
        let pane = match &event.event {
            InputEvent::Pointer(pointer) => {
                // A press of the middle button begins autoscroll, whose release never comes here.
                if pointer.phase == Phase::Down && pointer.button != MouseButton::Middle {
                    let Some((pane, room)) = under(pointer.position) else {
                        return;
                    };
                    self.holds = pane;
                    self.leads = pane;
                    ctx.focus();
                    if !below_title(room).contains(pointer.position) {
                        ctx.redraw();
                        ctx.consume();
                        return;
                    }
                    if pointer.button == MouseButton::Left {
                        self.drag = Some(pane);
                    }
                }
                self.drag
                    .or_else(|| under(pointer.position).map(|(pane, _)| pane))
            }
            InputEvent::MouseMotion(point) => {
                self.drag.or_else(|| under(*point).map(|(pane, _)| pane))
            }
            InputEvent::Scroll(_) => {
                let pane = under(event.mouse).map(|(pane, _)| pane);
                self.leads = pane.unwrap_or(self.leads);
                pane
            }
            _ => {
                self.leads = self.holds;
                Some(self.holds)
            }
        };
        let Some(pane) = pane else { return };
        one(self, pane, ctx);
        if matches!(&event.event, InputEvent::Pointer(pointer) if matches!(pointer.phase, Phase::Up | Phase::Cancel))
        {
            self.drag = None;
        }
        ctx.redraw();
    }

    pub(super) fn paint(&self, body: Rect, base: bool, ctx: &mut Paint<'_>, fraction: f32) {
        let theme = ctx.theme;
        // What isn't painted over are the lines between the texts.
        ctx.canvas.fill_rect(body, theme.line());
        for (pane, room) in layout(body, base) {
            let holds = pane == self.holds;
            let room = below_title(room);
            ctx.canvas.clipped(room, |canvas| {
                let mut child = Paint {
                    canvas,
                    font: ctx.font,
                    theme,
                    bounds: room,
                    viewport: ctx.viewport,
                    scale: ctx.scale,
                    focused: ctx.focused && holds,
                    hovered: ctx.hovered,
                    pressed: ctx.pressed,
                    enabled: ctx.enabled,
                };
                self.codes[pane as usize].paint_between(&mut child, fraction);
            });
        }
    }
}

pub(super) fn below_title(room: Rect) -> Rect {
    Rect::new(
        room.x,
        room.y + TITLE_HEIGHT,
        room.width,
        (room.height - TITLE_HEIGHT).max(0.0),
    )
}

/// The texts on show and the room each has.
pub(super) fn layout(body: Rect, base: bool) -> Vec<(Pane, Rect)> {
    let row = |y: f32, height: f32, panes: &[Pane]| -> Vec<(Pane, Rect)> {
        let width = ((body.width - GAP * (panes.len() - 1) as f32) / panes.len() as f32).max(0.0);
        let at = |(place, pane): (usize, &Pane)| {
            (
                *pane,
                Rect::new(body.x + (width + GAP) * place as f32, y, width, height),
            )
        };
        panes.iter().enumerate().map(at).collect()
    };
    let sides: &[Pane] = if base {
        &[Pane::Base]
    } else {
        &[Pane::Current, Pane::Incoming]
    };
    if body.width >= THREE_BESIDE {
        let all: &[Pane] = if base {
            &[Pane::Base, Pane::Result]
        } else {
            &[Pane::Current, Pane::Result, Pane::Incoming]
        };
        row(body.y, body.height, all)
    } else if base || body.width >= TWO_BESIDE {
        let above = ((body.height - GAP) * 0.42).max(0.0);
        let mut rooms = row(body.y, above, sides);
        rooms.extend(row(
            body.y + above + GAP,
            (body.height - above - GAP).max(0.0),
            &[Pane::Result],
        ));
        rooms
    } else {
        row(body.y, body.height, &[Pane::Result])
    }
}

/// The lines `pane` has in a region. A clean one may have those that both had before.
fn of_side(region: &MergeRegion, pane: Pane) -> [&[String]; 2] {
    match region {
        MergeRegion::Clean { lines, base_lines } => {
            let before = base_lines.as_deref().unwrap_or(lines);
            if pane == Pane::Base {
                [before, before]
            } else {
                [lines, before]
            }
        }
        MergeRegion::Conflict {
            base_lines,
            mine_lines,
            theirs_lines,
            ..
        } => {
            let lines = match pane {
                Pane::Current | Pane::Result => mine_lines,
                Pane::Incoming => theirs_lines,
                Pane::Base => base_lines.as_deref().unwrap_or(&[]),
            };
            [lines, lines]
        }
    }
}

/// The text of a side that is only known from the markers in the file.
fn text_of(regions: &[MergeRegion], pane: Pane) -> String {
    regions
        .iter()
        .map(|region| joined(of_side(region, pane)[0]))
        .collect()
}

/// The lines each region has in the text of a side.
fn places(text: &str, regions: &[MergeRegion], pane: Pane) -> Vec<Range<usize>> {
    /// How far from its place a conflict is looked for, when lines that are there twice led past it.
    const NEAR: usize = 400;
    let lines: Vec<&str> = text.lines().collect();
    let is_at = |at: usize, wanted: &[String]| {
        let there = at
            .checked_add(wanted.len())
            .and_then(|end| lines.get(at..end));
        there.is_some_and(|there| {
            there
                .iter()
                .zip(wanted)
                .all(|(line, wanted)| line == wanted)
        })
    };
    let mut at = 0;
    let mut place = |region: &MergeRegion| {
        let ways = of_side(region, pane);
        if region.is_conflict() && !is_at(at, ways[0]) {
            let from = at;
            let mut near = (1..NEAR)
                .flat_map(|by| [from.checked_sub(by), Some(from + by)])
                .flatten();
            at = near.find(|&near| is_at(near, ways[0])).unwrap_or(from);
        }
        let fitting = ways
            .iter()
            .filter(|way| is_at(at, way))
            .map(|way| way.len())
            .max();
        let start = at.min(lines.len());
        at = (start + fitting.unwrap_or(ways[0].len())).min(lines.len());
        start..at
    };
    regions.iter().map(&mut place).collect()
}

/// The lines of every block in the result.
fn lines_of(blocks: &[MergeBlock]) -> Vec<Range<usize>> {
    let mut at = 0;
    let of_one = |block: &MergeBlock| {
        let start = at;
        at += block.text.matches('\n').count();
        let open = !block.text.is_empty() && !block.text.ends_with('\n');
        start..at + usize::from(open)
    };
    blocks.iter().map(of_one).collect()
}

/// The row that a conflict has in a text without a line of it. It stands where the lines would, before the line `start`.
fn blank_at(start: usize) -> BlankRows {
    BlankRows {
        line: start.saturating_sub(1),
        above: start == 0,
        rows: 1,
    }
}

/// The row every block begins at, when a conflict without a line has a row all the same.
fn rows_of(lines: &[Range<usize>], is_blank: impl Fn(usize) -> bool) -> Vec<usize> {
    let mut blanks = 0;
    let of_one = |(at, lines): (usize, &Range<usize>)| {
        let row = lines.start + blanks;
        blanks += usize::from(is_blank(at));
        row
    };
    lines.iter().enumerate().map(of_one).collect()
}

/// The row in one text that belongs to `row` of another. A block that is shorter there waits at its end.
fn beside(from: &[usize], to: &[usize], row: f32) -> f32 {
    let block = from
        .partition_point(|&start| start as f32 <= row)
        .saturating_sub(1);
    let (Some(&start), Some(&there)) = (from.get(block), to.get(block)) else {
        return row;
    };
    let room = to
        .get(block + 1)
        .map_or(f32::MAX, |next| (next - there) as f32);
    there as f32 + (row - start as f32).min(room)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "a\nb\nc\nd\ne\nf\ng\n";
    /// Changes `b` alone, and `e` as the other side does.
    const MINE: &str = "a\nb1\nb2\nc\nd\nmine\nmine too\nf\ng\n";
    /// Takes `g` away.
    const THEIRS: &str = "a\nb\nc\nd\ntheirs\nf\n";

    #[test]
    fn a_conflict_is_found_in_both_sides_and_in_what_they_had_in_common() {
        let regions = MergeTexts::of(BASE, MINE, THEIRS).regions;
        let at = regions
            .iter()
            .position(MergeRegion::is_conflict)
            .expect("a conflict");
        for (pane, text, wanted) in [
            (Pane::Current, MINE, vec!["mine", "mine too"]),
            (Pane::Incoming, THEIRS, vec!["theirs"]),
            (Pane::Base, BASE, vec!["e"]),
        ] {
            let places = places(text, &regions, pane);
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(lines[places[at].clone()], wanted, "{pane:?}");
            assert_eq!(places.first().map(|first| first.start), Some(0));
            assert!(
                places.windows(2).all(|two| two[0].end == two[1].start),
                "{pane:?} {places:?}"
            );
            assert_eq!(
                places.last().map(|last| last.end),
                Some(lines.len()),
                "{pane:?}"
            );
        }
    }

    #[test]
    fn the_words_that_are_different_are_known_for_every_text() {
        let region = |base: Option<&str>, mine: &str, theirs: &str| MergeRegion::Conflict {
            base_lines: base.map(|line| vec![line.to_owned()]),
            mine_lines: vec![mine.to_owned()],
            theirs_lines: vec![theirs.to_owned()],
        };
        let (mine, theirs) = (
            "change(clouds: 0.9, wind: 0.8, time: 6);",
            "change(clouds: 0.4, wind: 0.5, time: 10);",
        );
        let said = |line: &str, marks: &[WordMark]| {
            marks
                .iter()
                .map(|mark| line[mark.column..mark.column + mark.length].to_owned())
                .collect::<Vec<_>>()
        };
        let words = Words::of(&region(
            Some("change(clouds: 0.7, wind: 0.5, time: 6);"),
            mine,
            theirs,
        ));
        assert_eq!(said(mine, &words.mine), ["0.9", "0.8"]);
        assert_eq!(said(theirs, &words.theirs), ["0.4", "10"]);
        // What is open is what the two don't agree on, the time as well, which only one of them changed.
        assert_eq!(said(mine, &words.open), ["0.9", "0.8", "6"]);
        let words = Words::of(&region(None, mine, theirs));
        assert_eq!(
            (said(mine, &words.mine), said(theirs, &words.theirs)),
            (
                said(mine, &words.open),
                ["0.4", "0.5", "10"].map(str::to_owned).to_vec()
            )
        );
    }

    #[test]
    fn a_side_that_isnt_known_as_a_whole_has_the_lines_of_its_regions() {
        let regions = MergeTexts::of("a\nb\n", "a\nmine\nb\n", "a\ntheirs\ntoo\nb\n").regions;
        assert_eq!(text_of(&regions, Pane::Current), "a\nmine\nb\n");
        assert_eq!(text_of(&regions, Pane::Incoming), "a\ntheirs\ntoo\nb\n");
    }

    #[test]
    fn the_texts_go_along_with_each_other() {
        // Three blocks: three lines, a conflict of four rows here and two there, and the rest.
        let (here, there) = ([0, 3, 7], [0, 3, 5]);
        for (row, wanted) in [
            (0.0, 0.0),
            (2.5, 2.5),
            (4.0, 4.0),
            (6.5, 5.0),
            (7.0, 5.0),
            (20.0, 18.0),
        ] {
            assert_eq!(beside(&here, &there, row), wanted, "row {row}");
        }
        assert_eq!(beside(&there, &here, 18.0), 20.0);
        assert_eq!(beside(&[], &[], 4.0), 4.0);
        // The second block has no line in the other text, and a row without one stands for it there.
        assert_eq!(rows_of(&[0..3, 3..5, 5..9], |_| false), [0, 3, 5]);
        assert_eq!(rows_of(&[0..3, 3..3, 3..7], |at| at == 1), [0, 3, 4]);
    }

    #[test]
    fn there_is_room_for_the_result_at_every_width() {
        for (width, base, wanted) in [
            (
                1900.0,
                false,
                vec![Pane::Current, Pane::Result, Pane::Incoming],
            ),
            (1900.0, true, vec![Pane::Base, Pane::Result]),
            (
                1470.0,
                false,
                vec![Pane::Current, Pane::Incoming, Pane::Result],
            ),
            (
                700.0,
                false,
                vec![Pane::Current, Pane::Incoming, Pane::Result],
            ),
            (700.0, true, vec![Pane::Base, Pane::Result]),
            (300.0, false, vec![Pane::Result]),
            (300.0, true, vec![Pane::Base, Pane::Result]),
        ] {
            let body = Rect::new(10.0, 60.0, width, 500.0);
            let rooms = layout(body, base);
            assert_eq!(
                rooms.iter().map(|(pane, _)| *pane).collect::<Vec<_>>(),
                wanted
            );
            for (at, (pane, room)) in rooms.iter().enumerate() {
                assert!(
                    room.x >= body.x && room.right() <= body.right() + 0.1,
                    "{pane:?} {room:?}"
                );
                assert!(
                    room.y >= body.y && room.bottom() <= body.bottom() + 0.1,
                    "{pane:?} {room:?}"
                );
                let over = |other: &Rect| {
                    other.x < room.right()
                        && room.x < other.right()
                        && other.y < room.bottom()
                        && room.y < other.bottom()
                };
                assert!(
                    !rooms[at + 1..].iter().any(|(_, other)| over(other)),
                    "{pane:?} lies over another"
                );
            }
        }
    }
}
