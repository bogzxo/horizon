//! A list of single lines, each with an icon, a name and what is said of it at the right. Lines can open to others below them,
//! have a value that is changed where it stands, and icons that do something with them. A line can also have a second row for what
//! it does or did, and several of them can be chosen at once.

mod paint;

use std::collections::BTreeSet;
use std::ops::Range;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, ScrollUnit};

use crate::controls::TextBox;
use crate::look::files::Kind;
use crate::look::{Density, Face, Icon, Ink, Variant, control, height, icon, line, parts, space, text};
use crate::motion::ScrollEase;
use crate::theme::Tone;
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};

/// The longest text that can be typed into a line.
const LONGEST: usize = 4096;
/// A name gives way to a value beside it down to this share of the room.
const NAME_KEEPS: f32 = 0.4;
/// The free room above the head of a part that stands apart, with a line in its middle.
const APART: f32 = space::INNER * 2.0;
/// The name of a line gets at least this much before it has labels.
const LABELS_LEAVE: f32 = 72.0;
/// How much higher a line is with a second row.
const SECOND: f32 = 20.0;

/// What stands before the name of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineSign {
    /// An icon in a color. `Ink::Code(SyntaxKind::Name)` is the ink of the name.
    Icon(Icon, Ink),
    /// The icon of a file, in the color of what it is.
    File(Kind),
    /// A dot that says how something stands, filled or only a ring. Unlike [`ListLine::point`] it does nothing.
    Dot(Tone, bool),
}

impl LineSign {
    /// How wide it is with the gap behind it.
    const fn room(self) -> f32 {
        match self {
            Self::Icon(..) | Self::File(_) => icon::USUAL + space::INNER,
            Self::Dot(..) => control::POINT * 2.0 + space::INNER + line::THIN,
        }
    }
}

/// What a line of a [`LineList`] holds, in the font of code at its right end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineValue {
    /// What it was before, with an arrow to what it is.
    pub before: String,
    pub now: String,
    /// `None` is the ink of the names.
    pub tone: Option<Tone>,
}

impl LineValue {
    pub fn new(now: impl Into<String>) -> Self {
        Self {
            now: now.into(),
            ..Self::default()
        }
    }

    #[must_use]
    pub const fn in_tone(mut self, tone: Tone) -> Self {
        self.tone = Some(tone);
        self
    }

    /// All of it as one text.
    fn said(&self) -> String {
        if self.before.is_empty() {
            self.now.clone()
        } else {
            format!("{}{}", self.led(), self.now)
        }
    }

    /// What stands before the newest value.
    fn led(&self) -> String {
        if self.before.is_empty() {
            String::new()
        } else {
            format!("{} \u{2192} ", self.before)
        }
    }
}

/// An icon that does something with its line. It is there while the pointer is on the line or the keyboard has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineTool {
    pub icon: Icon,
    pub tip: String,
}

impl LineTool {
    pub fn new(icon: Icon, tip: impl Into<String>) -> Self {
        Self {
            icon,
            tip: tip.into(),
        }
    }
}

/// The part of a line that is changed where it stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinePart {
    Name,
    Value,
}

struct Typed {
    at: usize,
    part: LinePart,
    field: TextBox,
    /// Once it had the keyboard, it goes when the keyboard does.
    had_keyboard: bool,
}

/// One line of a [`LineList`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListLine {
    pub sign: Option<LineSign>,
    /// Short names on a ground of their own before the name, such as the branches that are at a commit. The last ones are left
    /// out where the name would get no room.
    pub labels: Vec<(String, Ink)>,
    pub name: String,
    /// At the right, as it is read. Left out where there is no room for it beside the name.
    pub says: Vec<(String, Tone)>,
    /// How far in it stands.
    pub depth: usize,
    /// A room at its left that stays free, for what is drawn there over the list. [`LineList::in_sight`] has the places.
    pub inset: f32,
    /// Whether it opens to the lines below it, and whether it is open. Its arrow, or Left and Right on the keyboard, say
    /// [`Action::Command`] with its number, and whoever owns the list changes the lines.
    pub opens: Option<bool>,
    /// The name of a group, that opens wherever it is pressed and has a line above it.
    pub is_head: bool,
    /// It only stands for the lines below it, such as `3 files`: it opens wherever it is pressed, as a head does, but has no line
    /// above it.
    pub is_summary: bool,
    /// It lies on a ground of its own that says that it belongs to the line above.
    pub is_inner: bool,
    /// The name is code. It gives way to what stands at the right, and starts where the marked part can be seen.
    pub is_code: bool,
    /// The part of the name with the accent behind it, in bytes.
    pub marked: Range<usize>,
    /// A point where the arrow would be, and whether it is filled or only a ring. A press on it, or the space bar, says
    /// [`Action::Command`] with the number of the line, for one that is switched on and off.
    pub point: Option<(Tone, bool)>,
    /// Quiet, right behind the name. It is the first to give way.
    pub note: String,
    /// The color of the note, for one that wants to be seen. `Neutral` is quiet.
    pub note_tone: Tone,
    /// The color of the name. `Neutral` is the ink of the names.
    pub tone: Tone,
    /// The name is bold, for what nobody has looked at yet.
    pub is_new: bool,
    /// A second row below the name, quiet. The line is higher with it.
    pub below: Option<String>,
    /// How high it is, where that is to be something else than its rows need.
    pub high: Option<f32>,
    pub value: Option<LineValue>,
    /// The name is quiet, such as the one of what is switched off.
    pub is_quiet: bool,
    /// The room of an arrow is kept without one, so that the name stands below the names of lines that open.
    pub keeps_room: bool,
    pub tools: Vec<LineTool>,
}

impl ListLine {
    /// Whether it stands for others, and isn't something to choose by itself.
    const fn stands_for_others(&self) -> bool {
        self.is_head || self.is_summary
    }

    /// The row with the name, which is all of the line unless it has a second one.
    fn first_row(&self, place: Rect) -> Rect {
        if self.below.is_none() {
            return place;
        }
        Rect::new(
            place.x,
            place.y + space::TIGHT,
            place.width,
            place.height * 0.5 - space::TIGHT,
        )
    }

    /// Whether something stands before the icon and the name, or its room is kept.
    const fn has_room(&self) -> bool {
        self.opens.is_some() || self.point.is_some() || self.keeps_room
    }


    const fn is_switched(&self) -> bool {
        self.opens.is_some() || self.point.is_some()
    }
}

/// Lines to choose from, such as the names in a file or what was done last. [`Action::Selected`] has the number of the one
/// that was pressed, and with the keyboard the arrow keys choose and Enter takes one. [`Self::tool`] says which icon of a line
/// was pressed, and what was typed into a line after [`Self::edit`] comes as [`Action::Submitted`].
///
/// With [`Self::with_many`] a press with Control takes a line along or leaves it out, and one with Shift, or the arrow keys with
/// Shift, take all lines up to there. [`Self::all_chosen`] has them for a menu, and nothing is said of it.
pub struct LineList {
    code: Font,
    lines: Vec<ListLine>,
    /// What it says without a line.
    empty: String,
    /// What the line under the pointer has a button for.
    offers: Option<String>,
    chosen: Option<usize>,
    takes_many: bool,
    /// All that are chosen, as long as they are more than one.
    many: BTreeSet<usize>,
    /// Where the lines begin that Shift takes.
    many_from: Option<usize>,
    /// How far in the lines stand that belong to another.
    step: f32,
    /// The ground of a line goes from one edge of the list to the other.
    is_wide: bool,
    pointer: Option<Vec2>,
    scroll_y: f32,
    scroll_ease: ScrollEase,
    /// Another line is chosen and comes into view with the next tick.
    follows: bool,
    high: f32,
    /// How far down each line begins, and where the last one ends.
    tops: Vec<f32>,
    /// Whether the heads stand apart from what is above them.
    is_airy: bool,
    typed: Option<Typed>,
    typed_last: Option<usize>,
}

impl LineList {
    /// `empty` is what it says without a line.
    pub fn new(empty: impl Into<String>) -> Self {
        Self {
            code: Font::mono(),
            lines: Vec::new(),
            empty: empty.into(),
            offers: None,
            chosen: None,
            takes_many: false,
            many: BTreeSet::new(),
            many_from: None,
            step: space::STEP,
            is_wide: false,
            pointer: None,
            scroll_y: 0.0,
            scroll_ease: ScrollEase::new(),
            follows: false,
            high: Density::default().row() - line::THIN,
            tops: vec![0.0],
            is_airy: false,
            typed: None,
            typed_last: None,
        }
    }

    /// The line and the number of the icon on it that an action of this list is about.
    #[must_use]
    pub fn tool(action: &Action) -> Option<(usize, usize)> {
        let Action::Custom(said) = action else {
            return None;
        };
        let (at, which) = said.split_once('.')?;
        Some((at.parse().ok()?, which.parse().ok()?))
    }

    /// Lets somebody type over the name or the value of a line, which begins with `text` chosen. Enter says
    /// [`Action::Submitted`], Escape and a press elsewhere leave it as it was.
    pub fn edit(&mut self, at: usize, part: LinePart, text: &str, hint: &str) {
        if at >= self.lines.len() {
            return;
        }
        let mut field = TextBox::new(text);
        field.placeholder = hint.to_owned();
        field.set_max_length(LONGEST);
        field.select(0, usize::MAX);
        self.typed = Some(Typed {
            at,
            part,
            field,
            had_keyboard: false,
        });
        self.typed_last = Some(at);
        self.chosen = Some(at);
        self.follows = true;
    }

    pub fn end_edit(&mut self) {
        self.typed = None;
    }

    pub const fn is_editing(&self) -> bool {
        self.typed.is_some()
    }

    /// The line that somebody types into, or did last.
    pub const fn edited(&self) -> Option<usize> {
        self.typed_last
    }

    /// Gives the line under the pointer a button. A press on it is [`Action::Custom`] with the number of the line.
    #[must_use]
    pub fn with_offer(mut self, says: impl Into<String>) -> Self {
        self.offers = Some(says.into());
        self
    }

    /// Gives the heads some room above them, for the parts of a whole panel.
    #[must_use]
    pub fn with_heads_apart(mut self) -> Self {
        self.is_airy = true;
        self.lay();
        self
    }

    /// Lets several lines be chosen at once.
    #[must_use]
    pub const fn with_many(mut self) -> Self {
        self.takes_many = true;
        self
    }

    /// The ground of a chosen line goes from edge to edge, for a list that fills a panel by itself.
    #[must_use]
    pub const fn with_wide_grounds(mut self) -> Self {
        self.is_wide = true;
        self
    }

    /// How far in a line stands for each line that it belongs to.
    #[must_use]
    pub const fn with_step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }

    /// What it says without a line.
    pub fn set_empty(&mut self, empty: impl Into<String>) {
        self.empty = empty.into();
    }

    /// The font of lines that are code.
    pub fn set_code_font(&mut self, font: Font) {
        self.code = font;
    }

    /// How high it is with all its lines.
    pub fn whole(&self) -> f32 {
        self.tops.last().map_or(0.0, |&end| end.max(self.high)) + space::NEAR
    }

    /// Where the text of a line begins without the arrow and the icon.
    fn from(&self, line: &ListLine, place: Rect) -> f32 {
        place.x + space::INNER + line.inset + line.depth as f32 * self.step
    }

    /// Whether a press at `x` is on what opens a line, or on its point.
    fn is_opened_at(&self, line: &ListLine, place: Rect, x: f32) -> bool {
        let is_before = x < self.from(line, place) + icon::ARROW + space::TIGHT;
        (line.opens.is_some() && line.stands_for_others()) || (is_before && line.is_switched())
    }

    /// How high a line is.
    fn high_of(&self, at: usize) -> f32 {
        let line = self.lines.get(at);
        let rows = |line: &ListLine| self.high + line.below.as_ref().map_or(0.0, |_| SECOND);
        line.map_or(self.high, |line| line.high.unwrap_or_else(|| rows(line)))
    }

    /// The room above a line that isn't its own.
    fn gap(&self, at: usize) -> f32 {
        if self.is_airy && at > 0 && self.lines[at].is_head {
            APART
        } else {
            0.0
        }
    }

    /// Works out where the lines are.
    fn lay(&mut self) {
        let mut end = 0.0;
        let mut tops = Vec::with_capacity(self.lines.len() + 1);
        for at in 0..self.lines.len() {
            end += self.gap(at);
            tops.push(end);
            end += self.high_of(at);
        }
        tops.push(end);
        self.tops = tops;
    }

    fn max_scroll(&self, view: f32) -> f32 {
        (self.whole() - view).max(0.0)
    }

    pub fn lines(&self) -> &[ListLine] {
        &self.lines
    }

    /// Takes other lines. What is chosen and typed into stays where it is.
    pub fn set_lines(&mut self, lines: Vec<ListLine>) {
        self.change_lines(lines, Some);
    }

    /// Takes other lines where `now` says at which place a line of before is, so that what is chosen and what is typed into
    /// moves along with it. Typing ends where the line is gone.
    pub fn change_lines(
        &mut self,
        lines: Vec<ListLine>,
        mut now: impl FnMut(usize) -> Option<usize>,
    ) {
        let many = lines.len();
        self.lines = lines;
        self.lay();
        let mut kept = |at: usize| now(at).filter(|&at| at < many);
        self.chosen = self.chosen.and_then(&mut kept);
        self.many_from = self.many_from.and_then(&mut kept);
        self.many = std::mem::take(&mut self.many)
            .into_iter()
            .filter_map(&mut kept)
            .collect();
        if self.many.len() < 2 {
            self.many.clear();
        }
        let typed = self.typed.take().and_then(|typed| {
            let at = kept(typed.at)?;
            Some(Typed { at, ..typed })
        });
        if let Some(typed) = &typed {
            self.typed_last = Some(typed.at);
        }
        self.typed = typed;
    }

    /// Chooses a line without bringing it into view, for one that is chosen by itself.
    pub fn mark(&mut self, at: Option<usize>) {
        let at = at.filter(|&at| at < self.lines.len());
        if at != self.chosen {
            self.many.clear();
        }
        self.chosen = at;
    }

    pub fn choose(&mut self, at: Option<usize>) {
        let at = at.filter(|&at| at < self.lines.len());
        self.follows |= at.is_some() && self.chosen != at;
        self.mark(at);
    }

    /// All chosen lines from the top down, which is one or none unless the list was made [`Self::with_many`].
    #[must_use]
    pub fn all_chosen(&self) -> Vec<usize> {
        if self.many.is_empty() {
            self.chosen.into_iter().collect()
        } else {
            self.many.iter().copied().collect()
        }
    }

    fn is_chosen(&self, at: usize) -> bool {
        if self.many.is_empty() {
            self.chosen == Some(at)
        } else {
            self.many.contains(&at)
        }
    }

    /// Takes a line along with the ones that are chosen, or leaves it out.
    fn take_along(&mut self, at: usize) {
        if self.lines[at].stands_for_others() {
            return;
        }
        let first = self.chosen.filter(|&first| !self.lines[first].stands_for_others());
        if self.many.is_empty() {
            self.many.extend(first);
        }
        if !self.many.remove(&at) {
            self.many.insert(at);
        }
        self.many_from = Some(at);
        if self.many.len() < 2 {
            // The one that is left is chosen by itself.
            self.chosen = self.many.pop_first().or(self.chosen);
        }
    }

    /// Chooses all lines from where Shift was first held to `to`.
    fn take_up_to(&mut self, to: usize) {
        let from = self.many_from.or(self.chosen).unwrap_or(to);
        let lines = &self.lines;
        let is_line = |at: &usize| !lines[*at].stands_for_others();
        self.many = (from.min(to)..=from.max(to)).filter(is_line).collect();
        self.many_from = Some(from);
        if self.many.len() < 2 {
            self.many.clear();
        }
    }

    /// Only one line is chosen again. `false` if it was only one.
    fn leave_many(&mut self) -> bool {
        self.many_from = None;
        !std::mem::take(&mut self.many).is_empty()
    }

    pub const fn chosen(&self) -> Option<usize> {
        self.chosen
    }

    /// The line that the one at `at` belongs to.
    fn parent(&self, at: usize) -> Option<usize> {
        let depth = self.lines.get(at)?.depth;
        (0..at).rev().find(|&above| {
            let above = &self.lines[above];
            above.opens.is_some() && above.depth < depth
        })
    }

    fn choose_only(&mut self, at: usize) {
        self.leave_many();
        self.chosen = Some(at);
        self.many_from = Some(at);
    }

    /// Chooses the line below or above.
    pub fn step(&mut self, down: bool) {
        self.choose(Some(match self.chosen {
            None => 0,
            Some(at) if down => (at + 1).min(self.lines.len().saturating_sub(1)),
            Some(at) => at.saturating_sub(1),
        }));
    }

    /// The line at a place, for what a program shows about it.
    pub fn at(&self, bounds: Rect, point: Vec2) -> Option<usize> {
        let y = point.y - bounds.y + self.scroll_y;
        let at = self
            .tops
            .partition_point(|&top| top <= y)
            .checked_sub(1)
            .filter(|&at| at < self.lines.len())?;
        (bounds.contains(point) && y < self.tops[at] + self.high_of(at)).then_some(at)
    }

    /// Where a line is, for what opens beside it.
    pub fn place(&self, bounds: Rect, at: usize) -> Rect {
        let top = self.tops.get(at).copied().unwrap_or_default();
        Rect::new(
            bounds.x + space::NEAR,
            (bounds.y + top - self.scroll_y).round(),
            (bounds.width - space::NEAR * 2.0).max(0.0),
            self.high_of(at),
        )
    }

    /// The lines in sight, and where each of them is.
    pub fn in_sight(&self, bounds: Rect) -> impl Iterator<Item = (usize, Rect)> + '_ {
        let lowest = self.scroll_y + bounds.height;
        let last_above = self
            .tops
            .partition_point(|&top| top <= self.scroll_y)
            .saturating_sub(1);
        let is_gone = |at: usize| {
            self.tops.get(at).is_some_and(|top| top + self.high_of(at) <= self.scroll_y)
        };
        let first = last_above + usize::from(is_gone(last_above));
        let after = self.tops.partition_point(|&top| top < lowest);
        (first..after.min(self.lines.len())).map(move |at| (at, self.place(bounds, at)))
    }

    /// Where the button of a line is.
    fn offer(&self, place: Rect) -> Option<Rect> {
        let wide = parts::button_width(
            &Font::ui(),
            Face::text(self.offers.as_ref()?),
            Variant::Secondary,
        );
        Some(Rect::new(
            place.right() - wide - line::MARK,
            place.center().y - height::CHIP * 0.5,
            wide,
            height::CHIP,
        ))
    }

    /// Where the icons of a line are, from the left.
    fn tools(&self, place: Rect, at: usize) -> impl Iterator<Item = Rect> {
        let many = self.lines[at].tools.len();
        let side = height::CHIP;
        let left = place.right() - line::MARK - many as f32 * side;
        let y = self.lines[at].first_row(place).center().y - side * 0.5;
        (0..many).map(move |which| Rect::new(left + which as f32 * side, y, side, side))
    }

    fn tool_at(&self, bounds: Rect, point: Vec2) -> Option<(usize, usize)> {
        let at = self.at(bounds, point)?;
        let mut tools = self.tools(self.place(bounds, at), at);
        tools
            .position(|tool| tool.contains(point))
            .map(|which| (at, which))
    }

    /// Whether the icons and the button of a line are there.
    fn is_lit(&self, at: usize, over: Option<usize>, has_keyboard: bool) -> bool {
        over == Some(at) || (has_keyboard && self.chosen == Some(at))
    }

    /// The labels of a line that have room, from `x` on, each with its width.
    fn labels(&self, at: usize, room: f32) -> impl Iterator<Item = f32> {
        let font = Font::ui();
        let mut left = room - LABELS_LEAVE;
        self.lines[at].labels.iter().map_while(move |(said, _)| {
            let wide = font.measure(said, text::SMALL).x + space::NEAR * 2.0;
            left -= wide + space::NEAR;
            (left >= 0.0).then_some(wide)
        })
    }

    /// Where the text of a line begins behind its arrow, its point, its icon and its labels, and where it has to end.
    fn words(&self, place: Rect, at: usize, is_lit: bool) -> Rect {
        let room = self.behind_sign(place, at, is_lit);
        let labels: f32 = self
            .labels(at, room.width)
            .map(|wide| wide + space::NEAR)
            .sum();
        Rect::new(room.x + labels, room.y, room.width - labels, room.height)
    }

    /// Where the name of a line begins if it has no labels.
    fn name_at(&self, line: &ListLine, place: Rect) -> f32 {
        let arrow = if line.has_room() { icon::ARROW + space::NEAR } else { 0.0 };
        self.from(line, place) + arrow + line.sign.map_or(0.0, LineSign::room)
    }

    /// The same with the labels in it.
    fn behind_sign(&self, place: Rect, at: usize, is_lit: bool) -> Rect {
        let line = &self.lines[at];
        let x = self.name_at(line, place);
        let mut end = place.right() - space::INNER;
        if is_lit && !line.tools.is_empty() {
            end = self
                .tools(place, at)
                .next()
                .map_or(end, |first| first.x - space::TIGHT);
        } else if is_lit && let Some(offer) = self.offer(place) {
            end = offer.x - space::INNER;
        }
        let row = line.first_row(place);
        Rect::new(x, row.y, (end - x).max(0.0), row.height)
    }

    /// Where the second row of a line is.
    fn second_row(&self, line: &ListLine, place: Rect) -> Rect {
        let (first, x) = (line.first_row(place), self.name_at(line, place));
        Rect::new(
            x,
            first.bottom(),
            (place.right() - space::INNER - x).max(0.0),
            first.height,
        )
    }

    /// The font of a name.
    fn font_of<'a>(line: &ListLine, usual: &'a Font) -> &'a Font {
        if line.is_new { parts::bold() } else { usual }
    }

    /// How wide the name and the value of a line may be. The value gives way first, down to what the name leaves.
    fn shares(&self, font: &Font, line: &ListLine, room: f32) -> [f32; 2] {
        let name = font.measure(&line.name, text::NAME).x;
        let Some(value) = &line.value else {
            return [name.min(room), 0.0];
        };
        let value = self.code.measure(&value.said(), text::SIDE).x;
        if name + space::GAP + value <= room {
            return [name, value];
        }
        let name = name.min((room - space::GAP - value).max(room * NAME_KEEPS));
        [name, (room - space::GAP - name).max(0.0)]
    }

    /// Where somebody types.
    fn typed_place(&self, bounds: Rect) -> Option<Rect> {
        let typed = self.typed.as_ref()?;
        let place = self.place(bounds, typed.at);
        let line = &self.lines[typed.at];
        let words = self.words(place, typed.at, false);
        let x = match typed.part {
            LinePart::Name => words.x - space::NEAR,
            LinePart::Value => {
                let name = Font::ui().measure(&line.name, text::NAME).x;
                words.x + name.min(words.width * NAME_KEEPS) + space::INNER
            }
        };
        Some(Rect::new(
            x,
            place.y,
            (place.right() - x).max(0.0),
            place.height,
        ))
    }

    /// Gives the field in a line what happened. True when it took it.
    fn type_into(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let Some(place) = self.typed_place(ctx.bounds) else {
            return false;
        };
        let Some(typed) = &mut self.typed else {
            return false;
        };
        let mut child = ctx.nested(place);
        child.font = self.code.clone();
        typed.field.event(&mut child, event);
        let actions = child.take_actions();
        let is_done = actions
            .iter()
            .any(|action| matches!(action, Action::Submitted(_)));
        let is_taken = ctx.absorb(child);
        for action in actions {
            ctx.emit(action);
        }
        let leaves = match &event.event {
            InputEvent::Key {
                key: Key::Escape,
                down: true,
                ..
            } => !is_taken,
            InputEvent::Pointer(pointer) => {
                pointer.phase == Phase::Down && !place.contains(pointer.position)
            }
            _ => false,
        };
        if is_done || leaves {
            self.typed = None;
            ctx.redraw();
        }
        if leaves && matches!(event.event, InputEvent::Key { .. }) {
            ctx.consume();
            return true;
        }
        is_taken
    }
}

impl Widget for LineList {
    fn theme_changed(&mut self, theme: &Theme) {
        self.high = theme.rows().list;
        self.lay();
    }

    fn can_autoscroll_at(&self, bounds: Rect, point: Vec2) -> (bool, bool) {
        (
            false,
            bounds.contains(point) && self.max_scroll(bounds.height) > 0.0,
        )
    }

    fn autoscroll_at(&mut self, bounds: Rect, anchor: Vec2, delta_px: Vec2) -> bool {
        if !bounds.contains(anchor) {
            return false;
        }
        self.scroll_ease.stop();
        let before = self.scroll_y;
        self.scroll_y = (before + delta_px.y).clamp(0.0, self.max_scroll(bounds.height));
        self.scroll_y != before
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let most = self.max_scroll(ctx.bounds.height);
        if let Some(place) = self.typed_place(ctx.bounds)
            && let Some(typed) = &mut self.typed
        {
            ctx.forward(place, |child| typed.field.tick(child, dt));
            typed.had_keyboard |= ctx.focused;
            if typed.had_keyboard && !ctx.focused {
                self.typed = None;
                ctx.redraw();
            }
        }
        if std::mem::take(&mut self.follows)
            && let Some(at) = self.chosen
        {
            let top = self.tops[at];
            let lowest = (top + self.high_of(at) - ctx.bounds.height).max(0.0);
            let shown = self.scroll_y.clamp(lowest.min(top), top);
            if shown != self.scroll_y {
                self.scroll_ease.stop();
                self.scroll_y = shown;
                ctx.redraw();
            }
        }
        if self.scroll_y > most {
            self.scroll_y = most;
            ctx.redraw();
        }
        if self.scroll_ease.needs_frame() || self.scroll_ease.goal.is_some() {
            self.scroll_ease.clamp(most);
            self.scroll_ease.take_needs_frame();
            let next = self
                .scroll_ease
                .step(self.scroll_y, dt, 1.0)
                .clamp(0.0, most);
            if next != self.scroll_y {
                self.scroll_y = next;
                ctx.redraw();
            }
            if self.scroll_ease.needs_frame() || self.scroll_ease.goal.is_some() {
                ctx.request_smooth();
            }
        }
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x.max(120.0), self.whole())
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if let Some(place) = self
            .typed_place(bounds)
            .filter(|place| place.contains(point))
            && let Some(typed) = &self.typed
        {
            return typed.field.cursor(place, point);
        }
        self.at(bounds, point).map(|_| Cursor::Pointer)
    }

    fn accepts_text(&self) -> bool {
        self.is_editing()
    }

    /// What an icon does, or the whole of a name and a value that are cut.
    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        if let Some((at, which)) = self.tool_at(bounds, point) {
            return Some(self.lines[at].tools[which].tip.clone());
        }
        let at = self.at(bounds, point)?;
        let line = &self.lines[at];
        let font = Self::font_of(line, &Font::ui()).clone();
        let room = self.words(self.place(bounds, at), at, true);
        let [name, wide] = self.shares(&font, line, room.width);
        let Some(value) = &line.value else {
            // Code shows the part that counts, and the file has the rest of it.
            let is_cut = !line.is_code && name + 0.5 < font.measure(&line.name, text::NAME).x;
            let below = line.below.as_deref().unwrap_or_default();
            let second = self.second_row(line, self.place(bounds, at)).width;
            if second + 0.5 < Font::ui().measure(below, text::SIDE).x {
                return Some(format!("{}\n{below}", line.name));
            }
            return is_cut.then(|| line.name.clone());
        };
        let is_cut = name + 0.5 < font.measure(&line.name, text::NAME).x
            || wide + 0.5 < self.code.measure(&value.said(), text::SIDE).x;
        is_cut.then(|| format!("{}\n{}", line.name, value.said()))
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn focusable(&self) -> bool {
        true
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.paint_all(ctx);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        // A press elsewhere ends the typing and still does what it does.
        if self.typed.is_some() && self.type_into(ctx, event) {
            return;
        }
        match &event.event {
            InputEvent::MouseMotion(point) => {
                if self.pointer != Some(*point) {
                    self.pointer = Some(*point);
                    ctx.redraw();
                }
            }
            InputEvent::Scroll(scroll) if ctx.bounds.contains(event.mouse) => {
                let most = self.max_scroll(ctx.bounds.height);
                if scroll.unit == ScrollUnit::Lines {
                    self.scroll_ease
                        .wheel(self.scroll_y, -scroll.delta.y * 3.0 * self.high, most);
                    ctx.request_smooth();
                } else {
                    self.scroll_y =
                        (self.scroll_y - scroll.pixels(ctx.bounds.size()).y).clamp(0.0, most);
                    self.scroll_ease.stop();
                    ctx.redraw();
                }
                ctx.consume();
            }
            InputEvent::Pointer(pointer)
                if pointer.phase == Phase::Down && pointer.button == MouseButton::Left =>
            {
                let Some(at) = self.at(ctx.bounds, pointer.position) else {
                    return;
                };
                let place = self.place(ctx.bounds, at);
                let offer = self.offer(place);
                if let Some((_, which)) = self.tool_at(ctx.bounds, pointer.position) {
                    ctx.emit(Action::Custom(format!("{at}.{which}")));
                } else if self.is_opened_at(&self.lines[at], place, pointer.position.x) {
                    // One that stands for others isn't chosen by being opened.
                    if !self.lines[at].is_summary {
                        self.choose_only(at);
                    }
                    ctx.emit(Action::Command(at as u64));
                } else if offer.is_some_and(|offer| offer.contains(pointer.position)) {
                    ctx.emit(Action::Custom(at.to_string()));
                } else if self.takes_many && event.modifiers.primary() {
                    self.take_along(at);
                } else if self.takes_many && event.modifiers.shift {
                    self.take_up_to(at);
                } else {
                    self.choose_only(at);
                    ctx.emit(Action::Selected(at));
                }
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key: key @ (Key::Up | Key::Down),
                down: true,
                ..
            } if ctx.focused => {
                let from = self.many_from.or(self.chosen);
                self.step(*key == Key::Down);
                self.leave_many();
                if let Some(to) = self.chosen.filter(|_| self.takes_many && event.modifiers.shift) {
                    self.many_from = from;
                    self.take_up_to(to);
                }
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key: Key::Escape,
                down: true,
                ..
            } if ctx.focused && self.leave_many() => {
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key: key @ (Key::Home | Key::End),
                down: true,
                ..
            } if ctx.focused && !self.lines.is_empty() => {
                self.choose(Some(if *key == Key::Home {
                    0
                } else {
                    self.lines.len() - 1
                }));
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key: Key::Enter | Key::KeypadEnter,
                down: true,
                ..
            } if ctx.focused => {
                if let Some(at) = self.chosen {
                    ctx.emit(if self.lines[at].stands_for_others() {
                        Action::Command(at as u64)
                    } else {
                        Action::Selected(at)
                    });
                    ctx.consume();
                }
            }
            InputEvent::Key {
                key: Key::Space,
                down: true,
                ..
            } if ctx.focused => {
                let chosen = self.chosen.filter(|&at| self.lines[at].is_switched());
                if let Some(at) = chosen {
                    ctx.emit(Action::Command(at as u64));
                    ctx.consume();
                }
            }
            InputEvent::Key {
                key: key @ (Key::Left | Key::Right),
                down: true,
                ..
            } if ctx.focused => {
                let Some(at) = self.chosen else { return };
                match (self.lines[at].opens, *key == Key::Right) {
                    (Some(is_open), wanted) if is_open != wanted => {
                        ctx.emit(Action::Command(at as u64));
                    }
                    (Some(_), true) => self.step(true),
                    (_, false) if self.parent(at).is_some() => self.choose(self.parent(at)),
                    _ => return,
                }
                ctx.consume();
                ctx.redraw();
            }
            _ => {}
        }
    }
}
