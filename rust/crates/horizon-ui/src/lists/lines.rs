//! A list of single lines, each with an icon, a name and what is said of it at the right. Lines can open to others below them,
//! have a value that is changed where it stands, and icons that do something with them. A line can also have a second row for what
//! it does or did, and several of them can be chosen at once.

mod paint;
mod source;

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, ScrollUnit};
use horizon_syntax::SyntaxSpan;

use crate::accessibility::{AccessNode, Role};
use crate::controls::TextBox;
use crate::look::files::Kind;
use crate::look::{Density, Face, Icon, Ink, Variant, control, height, icon, line, parts, space, text};
use crate::motion::ScrollEase;
use crate::theme::Tone;
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};
pub use source::LineSource;
use source::Made;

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
/// The least room of the numbers of lines, so that the text doesn't move from one file to the next.
const NUMBERS: f32 = 28.0;
/// How soon a second press on a line has to follow the first, in seconds.
const TWICE: f64 = 0.5;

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

/// The number that a line has in its file, in a column of its own at the left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineNumber {
    pub now: usize,
    /// The largest one of the column, which makes it as wide as it is.
    pub most: usize,
}

impl LineNumber {
    fn room(self) -> f32 {
        let most = self.most.max(self.now).to_string();
        Font::ui().measure(&most, text::SIDE).x.ceil().max(NUMBERS)
    }
}

/// How the line was taken that [`Action::Selected`] is about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Taken {
    #[default]
    Pressed,
    /// With a second press right after the first.
    Twice,
    /// With Enter.
    Entered,
    /// With Enter and Control, or Command on a Mac, for beside what is there.
    Beside,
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
    /// Before everything else.
    pub number: Option<LineNumber>,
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
    /// The name stands out, such as the one of a file above what was found in it, or of what nobody has looked at yet.
    pub is_bold: bool,
    /// The name is code. It gives way to what stands at the right, and starts where the marked part can be seen.
    pub is_code: bool,
    /// The colors of the code.
    pub spans: Vec<SyntaxSpan>,
    /// The part of the code that the line is about, in bytes, with a ground behind it.
    pub marked: Range<usize>,
    /// What comes in place of the marked part. That is struck through then, and this stands behind it.
    pub becomes: Option<String>,
    /// A point where the arrow would be, and whether it is filled or only a ring. A press on it, or the space bar, says
    /// [`Action::Command`] with the number of the line, for one that is switched on and off.
    pub point: Option<(Tone, bool)>,
    /// Quiet, right behind the name. It is the first to give way.
    pub note: String,
    /// The color of the note, for one that wants to be seen. `Neutral` is quiet.
    pub note_tone: Tone,
    /// The color of the name. `Neutral` is the ink of the names.
    pub tone: Tone,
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

    /// How high it is in a list whose lines usually have this height.
    fn height(&self, usual: f32) -> f32 {
        let below = self.below.as_ref().map_or(0.0, |_| SECOND);
        self.high.unwrap_or(usual + below)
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

    fn access_node(&self, place: Rect, is_tree: bool) -> AccessNode {
        let role = match (is_tree, self.is_head) {
            (true, _) => Role::TreeItem,
            (false, true) => Role::Heading,
            _ => Role::ListBoxOption,
        };
        let labels = self.labels.iter().map(|(label, _)| label.as_str());
        let says = self.says.iter().map(|(says, _)| says.as_str());
        let below = self.below.as_deref().unwrap_or_default();
        let rest: Vec<_> = labels
            .chain([self.note.as_str(), below])
            .chain(says)
            .filter(|words| !words.is_empty())
            .collect();
        let value = self.value.as_ref().map_or("", |value| &value.now);
        let mut node = AccessNode::new(role, &*self.name, place)
            .with_value(value)
            .describing(rest.join(", "))
            .expanded(self.opens)
            .at_level(self.depth);
        node.is_checked = self.point.map(|(_, is_on)| is_on);
        node
    }

    /// The font of its name when it isn't code.
    fn font<'a>(&self, usual: &'a Font) -> &'a Font {
        if self.is_bold { parts::bold() } else { usual }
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
/// was pressed, [`Self::taken`] how, and what was typed into a line after [`Self::edit`] comes as [`Action::Submitted`].
///
/// With [`Self::with_many`] a press with Control takes a line along or leaves it out, and one with Shift, or the arrow keys with
/// Shift, take all lines up to there. [`Self::all_chosen`] has them for a menu, and nothing is said of it.
///
/// A list that is long gets a [`LineSource`], which makes the lines that are in sight.
pub struct LineList {
    code: Font,
    lines: Rc<dyn LineSource>,
    many: usize,
    made: RefCell<Made>,
    /// What it says without a line.
    empty: String,
    /// What the line under the pointer has a button for.
    offers: Option<String>,
    chosen: Option<usize>,
    takes_many: bool,
    /// All that are chosen, as long as they are more than one.
    all: BTreeSet<usize>,
    /// Where the lines begin that Shift takes.
    all_from: Option<usize>,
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
    /// Whether all lines are that high.
    is_even: bool,
    /// How far down each line begins, and where the last one ends. `None` where one follows the other without a gap and all are
    /// as high as each other.
    tops: Option<Vec<f32>>,
    /// Whether the heads stand apart from what is above them.
    is_airy: bool,
    /// Whether a head has a line above it.
    is_ruled: bool,
    taken: Taken,
    /// The line that was pressed last, and when.
    pressed: Option<(usize, f64)>,
    typed: Option<Typed>,
    typed_last: Option<usize>,
}

impl LineList {
    /// `empty` is what it says without a line.
    pub fn new(empty: impl Into<String>) -> Self {
        Self {
            code: Font::mono(),
            lines: Rc::new(Vec::new()),
            many: 0,
            made: RefCell::default(),
            empty: empty.into(),
            offers: None,
            chosen: None,
            takes_many: false,
            all: BTreeSet::new(),
            all_from: None,
            step: space::STEP,
            is_wide: false,
            pointer: None,
            scroll_y: 0.0,
            scroll_ease: ScrollEase::new(),
            follows: false,
            high: Density::default().row() - line::THIN,
            is_even: true,
            tops: None,
            is_airy: false,
            is_ruled: true,
            taken: Taken::Pressed,
            pressed: None,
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
        if at >= self.many {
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

    /// Whether the heads stand apart from what is above them, and whether each has a line above it. One whose heads are lines like
    /// the others has neither.
    pub fn set_heads(&mut self, stand_apart: bool, have_lines: bool) {
        self.is_ruled = have_lines;
        if self.is_airy != stand_apart {
            self.is_airy = stand_apart;
            self.lay();
        }
    }

    /// How the line was taken that the last [`Action::Selected`] was about.
    pub const fn taken(&self) -> Taken {
        self.taken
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
        self.end().max(self.high) + space::NEAR
    }

    /// How far down a line begins.
    fn top(&self, at: usize) -> f32 {
        match &self.tops {
            Some(tops) => tops.get(at).copied().unwrap_or_default(),
            None => at as f32 * self.high,
        }
    }

    fn end(&self) -> f32 {
        self.top(self.many)
    }

    /// The last line that begins above `y`.
    fn above(&self, y: f32) -> Option<usize> {
        let at = match &self.tops {
            Some(tops) => tops.partition_point(|&top| top <= y).checked_sub(1)?,
            None if y < 0.0 => return None,
            None => (y / self.high) as usize,
        };
        (at < self.many).then_some(at)
    }

    /// Where the text of a line begins without the arrow and the icon.
    fn from(&self, line: &ListLine, place: Rect) -> f32 {
        let number = line.number.map_or(0.0, |number| number.room() + space::GAP);
        place.x + space::INNER + line.inset + line.depth as f32 * self.step + number
    }

    /// Whether a press at `x` is on what opens a line, or on its point.
    fn is_opened_at(&self, line: &ListLine, place: Rect, x: f32) -> bool {
        let is_before = x < self.from(line, place) + icon::ARROW + space::TIGHT;
        (line.opens.is_some() && line.stands_for_others()) || (is_before && line.is_switched())
    }

    /// How high a line is.
    fn high_of(&self, at: usize) -> f32 {
        if self.is_even || at >= self.many {
            self.high
        } else {
            self.lines.height(at, self.high)
        }
    }

    /// The room above a line that isn't its own.
    fn gap(&self, at: usize) -> f32 {
        if self.is_airy && at > 0 && self.lines.is_head(at) {
            APART
        } else {
            0.0
        }
    }

    /// Works out where the lines are.
    fn lay(&mut self) {
        if !self.is_airy && self.is_even {
            self.tops = None;
            return;
        }
        let mut end = 0.0;
        let mut tops = Vec::with_capacity(self.many + 1);
        for at in 0..self.many {
            end += self.gap(at);
            tops.push(end);
            end += self.high_of(at);
        }
        tops.push(end);
        self.tops = Some(tops);
    }

    fn max_scroll(&self, view: f32) -> f32 {
        (self.whole() - view).max(0.0)
    }

    /// How many lines there are.
    pub const fn count(&self) -> usize {
        self.many
    }

    /// The line at `at`, an empty one where there is none.
    pub fn line(&self, at: usize) -> Rc<ListLine> {
        if at >= self.many {
            return Rc::default();
        }
        self.made.borrow_mut().line(&*self.lines, at)
    }

    /// Takes other lines. What is chosen and typed into stays where it is.
    pub fn set_lines(&mut self, lines: Vec<ListLine>) {
        self.change_lines(lines, Some);
    }

    /// Takes other lines where `now` says at which place a line of before is, so that what is chosen and what is typed into
    /// moves along with it. Typing ends where the line is gone.
    pub fn change_lines(&mut self, lines: Vec<ListLine>, now: impl FnMut(usize) -> Option<usize>) {
        self.change_source(Rc::new(lines), now);
    }

    /// Takes its lines from somewhere else. With the source it has already nothing is done.
    pub fn set_source(&mut self, lines: Rc<dyn LineSource>) {
        self.change_source(lines, Some);
    }

    /// The same for a source whose lines `now` finds again, see [`Self::change_lines`].
    pub fn change_source(
        &mut self,
        lines: Rc<dyn LineSource>,
        mut now: impl FnMut(usize) -> Option<usize>,
    ) {
        if Rc::ptr_eq(&self.lines, &lines) {
            return;
        }
        (self.many, self.is_even) = (lines.count(), lines.is_even());
        self.lines = lines;
        self.made.borrow_mut().clear();
        self.lay();
        let many = self.many;
        let mut kept = |at: usize| now(at).filter(|&at| at < many);
        self.chosen = self.chosen.and_then(&mut kept);
        self.all_from = self.all_from.and_then(&mut kept);
        self.all = std::mem::take(&mut self.all)
            .into_iter()
            .filter_map(&mut kept)
            .collect();
        if self.all.len() < 2 {
            self.all.clear();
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
        let at = at.filter(|&at| at < self.many);
        if at != self.chosen {
            self.all.clear();
        }
        self.chosen = at;
    }

    pub fn choose(&mut self, at: Option<usize>) {
        let at = at.filter(|&at| at < self.many);
        self.follows |= at.is_some() && self.chosen != at;
        self.mark(at);
    }

    /// All chosen lines from the top down, which is one or none unless the list was made [`Self::with_many`].
    #[must_use]
    pub fn all_chosen(&self) -> Vec<usize> {
        if self.all.is_empty() {
            self.chosen.into_iter().collect()
        } else {
            self.all.iter().copied().collect()
        }
    }

    fn is_chosen(&self, at: usize) -> bool {
        if self.all.is_empty() {
            self.chosen == Some(at)
        } else {
            self.all.contains(&at)
        }
    }

    /// Takes a line along with the ones that are chosen, or leaves it out.
    fn take_along(&mut self, at: usize) {
        if self.line(at).stands_for_others() {
            return;
        }
        let first = self.chosen.filter(|&first| !self.line(first).stands_for_others());
        if self.all.is_empty() {
            self.all.extend(first);
        }
        if !self.all.remove(&at) {
            self.all.insert(at);
        }
        self.all_from = Some(at);
        if self.all.len() < 2 {
            // The one that is left is chosen by itself.
            self.chosen = self.all.pop_first().or(self.chosen);
        }
    }

    /// Chooses all lines from where Shift was first held to `to`.
    fn take_up_to(&mut self, to: usize) {
        let from = self.all_from.or(self.chosen).unwrap_or(to);
        let is_line = |at: &usize| !self.line(*at).stands_for_others();
        let all: BTreeSet<_> = (from.min(to)..=from.max(to)).filter(is_line).collect();
        self.all = if all.len() < 2 { BTreeSet::new() } else { all };
        self.all_from = Some(from);
    }

    /// Only one line is chosen again. `false` if it was only one.
    fn leave_many(&mut self) -> bool {
        self.all_from = None;
        !std::mem::take(&mut self.all).is_empty()
    }

    /// Brings the chosen line into view.
    pub const fn reveal(&mut self) {
        self.follows = self.chosen.is_some();
    }

    /// Goes to the beginning, for a list with other lines than before.
    pub fn scroll_to_top(&mut self) {
        self.scroll_ease.stop();
        self.scroll_y = 0.0;
        self.follows = false;
    }

    pub const fn chosen(&self) -> Option<usize> {
        self.chosen
    }

    fn choose_only(&mut self, at: usize) {
        self.leave_many();
        self.chosen = Some(at);
        self.all_from = Some(at);
    }

    /// Chooses the line below or above.
    pub fn step(&mut self, down: bool) {
        self.go(down, 1);
    }

    /// Chooses the line so many places on.
    fn go(&mut self, down: bool, by: usize) {
        let last = self.many.saturating_sub(1);
        self.choose(Some(match self.chosen {
            None => 0,
            Some(at) if down => at.saturating_add(by).min(last),
            Some(at) => at.saturating_sub(by),
        }));
    }

    /// The line at a place, for what a program shows about it.
    pub fn at(&self, bounds: Rect, point: Vec2) -> Option<usize> {
        let y = point.y - bounds.y + self.scroll_y;
        let at = self.above(y)?;
        (bounds.contains(point) && y < self.top(at) + self.high_of(at)).then_some(at)
    }

    /// Where a line is, for what opens beside it.
    pub fn place(&self, bounds: Rect, at: usize) -> Rect {
        let top = self.top(at.min(self.many));
        Rect::new(
            bounds.x + space::NEAR,
            (bounds.y + top - self.scroll_y).round(),
            (bounds.width - space::NEAR * 2.0).max(0.0),
            self.high_of(at),
        )
    }

    /// The lines in sight, and where each of them is.
    pub fn in_sight(&self, bounds: Rect) -> impl Iterator<Item = (usize, Rect)> + '_ {
        let first = if self.scroll_y < self.end() {
            let first = self.above(self.scroll_y).unwrap_or(0);
            // That one may be above, where the room before the next head is.
            first + usize::from(self.top(first) + self.high_of(first) <= self.scroll_y)
        } else {
            self.many
        };
        let lowest = self.scroll_y + bounds.height;
        (first..self.many)
            .take_while(move |&at| self.top(at) < lowest)
            .map(move |at| (at, self.place(bounds, at)))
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
        let many = self.line(at).tools.len();
        let side = height::CHIP;
        let left = place.right() - line::MARK - many as f32 * side;
        let y = self.line(at).first_row(place).center().y - side * 0.5;
        (0..many).map(move |which| Rect::new(left + which as f32 * side, y, side, side))
    }

    fn tool_at(&self, bounds: Rect, point: Vec2) -> Option<(usize, usize)> {
        let at = self.at(bounds, point)?;
        let mut tools = self.tools(self.place(bounds, at), at);
        tools
            .position(|tool| tool.contains(point))
            .map(|which| (at, which))
    }

    /// What the icon at a point does.
    pub(crate) fn tool_tip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let (at, which) = self.tool_at(bounds, point)?;
        Some(self.line(at).tools.get(which)?.tip.clone())
    }

    /// Whether the icons and the button of a line are there.
    fn is_lit(&self, at: usize, over: Option<usize>, has_keyboard: bool) -> bool {
        over == Some(at) || (has_keyboard && self.chosen == Some(at))
    }

    /// The labels of a line that have room, from `x` on, each with its width.
    fn labels(line: &ListLine, room: f32) -> impl Iterator<Item = f32> {
        let font = Font::ui();
        let mut left = room - LABELS_LEAVE;
        line.labels.iter().map_while(move |(said, _)| {
            let wide = font.measure(said, text::SMALL).x + space::NEAR * 2.0;
            left -= wide + space::NEAR;
            (left >= 0.0).then_some(wide)
        })
    }

    /// Where the text of a line begins behind its arrow, its point, its icon and its labels, and where it has to end.
    fn words(&self, place: Rect, at: usize, is_lit: bool) -> Rect {
        let room = self.behind_sign(place, at, is_lit);
        let labels: f32 = Self::labels(&self.line(at), room.width)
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
        let line = self.line(at);
        let x = self.name_at(&line, place);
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

    /// How wide the name and the value of a line may be. The value gives way first, down to what the name leaves.
    fn shares(&self, font: &Font, line: &ListLine, room: f32) -> [f32; 2] {
        let name = line.font(font).measure(&line.name, text::NAME).x;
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
        let line = self.line(typed.at);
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

    /// The line under the pointer, and which icon of it or whether its button.
    fn under(&self, bounds: Rect) -> Option<(usize, Option<usize>, bool)> {
        let point = self.pointer?;
        let at = self.at(bounds, point)?;
        let tool = self.tool_at(bounds, point).map(|(_, which)| which);
        let offer = self.offer(self.place(bounds, at));
        Some((at, tool, offer.is_some_and(|offer| offer.contains(point))))
    }

    fn take(&mut self, ctx: &mut EventCtx, at: usize, how: Taken) {
        self.choose_only(at);
        self.taken = how;
        ctx.emit(Action::Selected(at));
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
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        // Of a list with very many lines only those in sight are made.
        let seen: Vec<_> = self
            .in_sight(bounds)
            .map(|(at, place)| (at, place, self.line(at)))
            .collect();
        let is_tree = seen
            .iter()
            .any(|(.., line)| line.opens.is_some() || line.depth > 0);
        let role = if is_tree { Role::Tree } else { Role::ListBox };
        let lines = seen.iter().map(|(at, place, line)| {
            let (at, place) = (*at, *place);
            let tools = self.tools(place, at).zip(&line.tools);
            let tools = tools.map(|(place, tool)| AccessNode::new(Role::Button, &*tool.tip, place));
            line.access_node(place, is_tree)
                .selected(self.is_chosen(at))
                .placed(at, self.many)
                .with_children(tools)
        });
        let name = if self.many == 0 { &*self.empty } else { "" };
        Some(AccessNode::new(role, name, bounds).with_children(lines))
    }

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
            let top = self.top(at);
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
        if let Some(says) = self.tool_tip_at(bounds, point) {
            return Some(says);
        }
        let at = self.at(bounds, point)?;
        let line = &*self.line(at);
        let font = Font::ui();
        let whole = line.font(&font).measure(&line.name, text::NAME).x;
        let room = self.words(self.place(bounds, at), at, true);
        let [name, wide] = self.shares(&font, line, room.width);
        let Some(value) = &line.value else {
            // Code shows the part that counts, and the file has the rest of it.
            let is_cut = !line.is_code && name + 0.5 < whole;
            let below = line.below.as_deref().unwrap_or_default();
            let second = self.second_row(line, self.place(bounds, at)).width;
            if second + 0.5 < font.measure(below, text::SIDE).x {
                return Some(format!("{}\n{below}", line.name));
            }
            return is_cut.then(|| line.name.clone());
        };
        let is_cut =
            name + 0.5 < whole || wide + 0.5 < self.code.measure(&value.said(), text::SIDE).x;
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
                // It is drawn again only when something else is under the pointer.
                let before = self.under(ctx.bounds);
                self.pointer = Some(*point);
                if self.under(ctx.bounds) != before {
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
                } else if self.is_opened_at(&self.line(at), place, pointer.position.x) {
                    // One that stands for others isn't chosen by being opened.
                    if !self.line(at).is_summary {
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
                    let before = self.pressed.replace((at, event.time));
                    let is_second =
                        before.is_some_and(|(line, when)| line == at && event.time - when < TWICE);
                    self.take(
                        ctx,
                        at,
                        if is_second {
                            Taken::Twice
                        } else {
                            Taken::Pressed
                        },
                    );
                }
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key: key @ (Key::Up | Key::Down),
                down: true,
                ..
            } if ctx.focused => {
                let from = self.all_from.or(self.chosen);
                self.step(*key == Key::Down);
                self.leave_many();
                if let Some(to) = self.chosen.filter(|_| self.takes_many && event.modifiers.shift) {
                    self.all_from = from;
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
            } if ctx.focused && self.many > 0 => {
                self.choose(Some(if *key == Key::Home { 0 } else { self.many - 1 }));
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key: key @ (Key::PageUp | Key::PageDown),
                down: true,
                ..
            } if ctx.focused && self.many > 0 => {
                let page = (ctx.bounds.height / self.high) as usize;
                self.go(*key == Key::PageDown, page.saturating_sub(1).max(1));
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key: Key::Enter | Key::KeypadEnter,
                down: true,
                ..
            } if ctx.focused => {
                if let Some(at) = self.chosen {
                    if self.line(at).stands_for_others() {
                        ctx.emit(Action::Command(at as u64));
                    } else {
                        let is_beside = event.modifiers.primary();
                        self.take(
                            ctx,
                            at,
                            if is_beside {
                                Taken::Beside
                            } else {
                                Taken::Entered
                            },
                        );
                    }
                    ctx.consume();
                }
            }
            InputEvent::Key {
                key: Key::Space,
                down: true,
                ..
            } if ctx.focused => {
                let chosen = self.chosen.filter(|&at| self.line(at).is_switched());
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
                match (self.line(at).opens, *key == Key::Right) {
                    (Some(is_open), wanted) if is_open != wanted => {
                        ctx.emit(Action::Command(at as u64));
                    }
                    (Some(_), true) => self.step(true),
                    (_, false) => match self.lines.parent(at) {
                        Some(parent) => self.choose(Some(parent)),
                        None => return,
                    },
                    _ => return,
                }
                ctx.consume();
                ctx.redraw();
            }
            _ => {}
        }
    }
}
