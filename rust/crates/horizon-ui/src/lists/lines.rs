//! A list of single lines, each with an icon, a name and what is said of it at the right. Lines can open to others below them,
//! have a value that is changed where it stands, and icons that do something with them. A line can also have a second row for what
//! it does or did.

mod below;
mod carried;
mod columns;
mod graph;
mod paint;
mod source;

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Font, Image};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, ScrollUnit};
use horizon_syntax::SyntaxSpan;

use crate::accessibility::{AccessNode, Role};
use crate::controls::TextBox;
use crate::look::files::Kind;
use crate::look::{
    Density, FAINT, Face, Icon, Ink, OFF, Variant, control, height, icon, line, parts, space, text,
};
use crate::motion::ScrollEase;
use crate::theme::Tone;
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};
use below::{Below, Stop};
pub use below::{BelowText, LineBelow};
pub(crate) use carried::Carried;
pub use carried::Landing;
pub use columns::{LineCell, LineColumn};
pub use graph::{Lead, LineGraph, lane_ink};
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
/// How much of the width the steps to the right of a deep line take at most, so that its name keeps some room.
const DEEPEST: f32 = 0.32;
/// How soon a second press on a line has to follow the first, in seconds.
const TWICE: f64 = 0.5;

/// What stands before the name of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineSign {
    /// An icon in a color. `Ink::Code(SyntaxKind::Name)` is the ink of the name.
    Icon(Icon, Ink),
    /// The icon of a file, in the color of what it is.
    File(Kind),
    /// An icon on a disc in a color that somebody gave it, in red, green and blue.
    Disc(Icon, [u8; 3]),
    /// A dot that says how something stands, filled or only a ring. Unlike [`ListLine::point`] it does nothing.
    Dot(Tone, bool),
}

impl LineSign {
    /// How wide it is with the gap behind it.
    const fn room(self) -> f32 {
        match self {
            Self::Icon(..) | Self::File(_) | Self::Disc(..) => icon::USUAL + space::INNER,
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

/// An icon that does something with its line. It is there while the pointer is on the line or the keyboard has it. Without an
/// icon its words stand on a button, which is always there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineTool {
    pub icon: Option<Icon>,
    /// What it does, in the tooltip of the icon or on the button.
    pub tip: String,
    /// It also says how the line is, such as a lock, and stays without the pointer.
    pub is_on: bool,
    /// Fainter than the others, for what would be so after a press.
    pub is_faint: bool,
    /// It stays without the pointer, such as the plus of a group.
    pub is_kept: bool,
}

impl LineTool {
    pub fn new(icon: Icon, tip: impl Into<String>) -> Self {
        Self {
            icon: Some(icon),
            tip: tip.into(),
            is_on: false,
            is_faint: false,
            is_kept: false,
        }
    }

    /// A button with words, which stays without the pointer.
    pub fn button(says: impl Into<String>) -> Self {
        Self {
            icon: None,
            tip: says.into(),
            is_on: false,
            is_faint: false,
            is_kept: true,
        }
    }

    fn face(&self) -> (Face<'_>, Variant) {
        match self.icon {
            Some(icon) => (Face::icon(icon), Variant::Ghost),
            None => (Face::text(&self.tip), Variant::Secondary),
        }
    }

    fn wide(&self) -> f32 {
        match self.icon {
            Some(_) => height::CHIP,
            None => parts::button_width(&Font::ui(), Face::text(&self.tip), Variant::Secondary) + space::NEAR,
        }
    }

    #[must_use]
    pub const fn on(mut self, is_on: bool) -> Self {
        self.is_on = is_on;
        self
    }

    #[must_use]
    pub const fn kept(mut self) -> Self {
        self.is_kept = true;
        self
    }

    /// Whether it is seen while neither the pointer nor the keyboard is on its line.
    const fn stays(&self) -> bool {
        self.is_on || self.is_kept
    }

    #[must_use]
    pub const fn faint(mut self, is_faint: bool) -> Self {
        self.is_faint = is_faint;
        self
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
    /// Together with those that are chosen already, or no longer with them. Only in a list with
    /// [`LineList::set_several`].
    Also,
    /// With all between it and the one that was chosen last.
    UpTo,
}

/// The part of a line that is changed where it stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinePart {
    Name,
    Value,
    /// The name of a file, where all but its kind is chosen at first, such as `.scene.hor`.
    File,
}

struct Typed {
    at: usize,
    part: LinePart,
    field: TextBox,
    /// Once it had the keyboard, it goes when the keyboard does.
    had_keyboard: bool,
}

/// How much of a line is seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineInk {
    #[default]
    Full,
    /// Less than of the others, such as of a file that Git leaves out.
    Faint,
    /// Of one that is going away.
    Off,
}

impl LineInk {
    const fn strength(self) -> f32 {
        match self {
            Self::Full => 1.0,
            Self::Faint => FAINT,
            Self::Off => OFF,
        }
    }
}

/// How many letters of the name of a file are before its kind. A name that begins with a point is all name.
fn before_kind(name: &str) -> usize {
    let mut letters = name.chars().enumerate().skip(1);
    letters
        .find(|(_, letter)| *letter == '.')
        .map_or(usize::MAX, |(at, _)| at)
}

/// One line of a [`LineList`].
#[derive(Clone, Debug, Default)]
pub struct ListLine {
    pub sign: Option<LineSign>,
    /// A small image in place of the icon, such as the texture of a sprite.
    pub picture: Option<Image>,
    /// The image is a thumbnail as high as both rows, on a ground of its own. Its place is kept with the icon in it until the image
    /// is there.
    pub is_pictured: bool,
    /// Short names on a ground of their own before the name, such as the branches that are at a commit. The last ones are left
    /// out where the name would get no room.
    pub labels: Vec<(String, Ink)>,
    pub name: String,
    /// At the right, as it is read. Left out where there is no room for it beside the name.
    pub says: Vec<(String, Tone)>,
    /// How far in it stands, in steps of [`LineList::with_step`].
    pub depth: usize,
    /// Some more room at its left.
    pub inset: f32,
    /// The part of a graph that is beside it, at its left.
    pub graph: Option<Rc<LineGraph>>,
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
    /// It lies on a ground of its own that says that it belongs to the line above, in a list [`LineList::with_wide_grounds`].
    pub is_inner: bool,
    /// Quiet words above the lines of a group. They can't be chosen, the arrow keys go on past them.
    pub is_label: bool,
    /// The name stands out, such as the one of a file above what was found in it.
    pub is_bold: bool,
    /// The name is code. It gives way to what stands at the right, and starts where the marked part can be seen.
    pub is_code: bool,
    /// The colors of the code.
    pub spans: Vec<SyntaxSpan>,
    /// The part of the code that the line is about, in bytes, with a ground behind it.
    pub marked: Range<usize>,
    /// Other parts of it with the same ground, such as a name that is in the line more than once.
    pub also_marked: Vec<Range<usize>>,
    /// What comes in place of the marked part. That is struck through then, and this stands behind it.
    pub becomes: Option<String>,
    /// A point where the arrow would be, and whether it is filled or only a ring. A press on it, or the space bar, says
    /// [`Action::Command`] with the number of the line, for one that is switched on and off.
    pub point: Option<(Tone, bool)>,
    /// Quiet, right behind the name. It is the first to give way.
    pub note: String,
    /// The color of the note, for one that wants to be seen. `Neutral` is quiet.
    pub note_tone: Tone,
    /// A second row below the name, quiet. The line is higher with it.
    pub second: Option<String>,
    /// How high it is, where that is to be something else than its rows need.
    pub high: Option<f32>,
    pub value: Option<LineValue>,
    /// The name is quiet, such as the one of what is switched off.
    pub is_quiet: bool,
    /// The name says how something is, such as the one of a file with errors.
    pub tone: Option<Tone>,
    /// The room of an arrow is kept without one, so that the name stands below the names of lines that open.
    pub keeps_room: bool,
    /// What it says at the right is worth more than the end of its name.
    pub says_first: bool,
    /// A point at its right end, for something about what is in it, and what that is in words.
    pub mark: Option<(Tone, &'static str)>,
    /// Points in colors that somebody gave it, before what it says, and what they are called.
    pub dots: Vec<(Color, &'static str)>,
    /// A sample of a color and what it colors.
    pub swatch: Option<(Color, &'static str)>,
    /// It is chosen together with others.
    pub is_selected: bool,
    pub strength: LineInk,
    pub tools: Vec<LineTool>,
    /// What stands in the columns after the one with the name, see [`LineList::set_columns`].
    pub cells: Vec<LineCell>,
}

impl ListLine {
    /// Whether it stands for others, and isn't something to choose by itself.
    const fn stands_for_others(&self) -> bool {
        self.is_head || self.is_summary
    }

    /// How high it is in a list whose lines usually have this height.
    fn height(&self, usual: f32) -> f32 {
        let second = self.second.as_ref().map_or(0.0, |_| SECOND);
        self.high.unwrap_or(usual + second)
    }

    /// How large its thumbnail is, for a line that [is pictured](Self::is_pictured).
    fn picture_side(&self, place: Rect) -> f32 {
        (place.height - space::NEAR).max(icon::USUAL)
    }

    /// The row with the name, which is all of the line unless it has a second one.
    fn first_row(&self, place: Rect) -> Rect {
        if self.second.is_none() {
            return place;
        }
        let high = place.height * 0.5 - space::TIGHT;
        Rect::new(place.x, place.y + space::TIGHT, place.width, high)
    }

    fn access_node(&self, place: Rect, is_tree: bool, columns: &[LineColumn]) -> AccessNode {
        let role = match (is_tree, self.is_head || self.is_label) {
            (_, true) if self.is_label => Role::Heading,
            (true, _) => Role::TreeItem,
            (false, true) => Role::Heading,
            _ => Role::ListBoxOption,
        };
        let labels = self.labels.iter().map(|(label, _)| label.as_str());
        let says = self.says.iter().map(|(says, _)| says.as_str());
        let dots = self.dots.iter().map(|(_, name)| *name);
        let mark = self.mark.map_or("", |(_, what)| what);
        let second = self.second.as_deref().unwrap_or_default();
        let rest: Vec<_> = labels
            .chain([self.note.as_str(), second])
            .chain(dots)
            .chain(self.swatch.map(|(_, name)| name))
            .chain(says)
            .chain([mark])
            .filter(|words| !words.is_empty())
            .map(str::to_owned)
            .chain(columns::aloud(columns, &self.cells))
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

    /// Whether what can be done with it is there now. Buttons with words always are.
    fn shows_tools(&self, is_lit: bool) -> bool {
        let has_words = || self.tools.iter().any(|tool| tool.icon.is_none());
        !self.tools.is_empty() && (is_lit || has_words())
    }
}

/// Lines to choose from, such as the names in a file or what was done last. [`Action::Selected`] has the number of the one
/// that was pressed, and with the keyboard the arrow keys choose and Enter takes one. [`Self::tool`] says which icon of a line
/// was pressed, [`Self::taken`] how, and what was typed into a line after [`Self::edit`] comes as [`Action::Submitted`].
///
/// A list that is long gets a [`LineSource`], which makes the lines that are in sight.
pub struct LineList {
    code: Font,
    lines: Rc<dyn LineSource>,
    many: usize,
    made: RefCell<Made>,
    /// The columns after the one with the names. With any of them their titles stand above the lines.
    columns: Vec<LineColumn>,
    /// The title of the names.
    names: String,
    /// What it says without a line.
    empty: String,
    /// What the line under the pointer has a button for.
    offers: Option<String>,
    chosen: Option<usize>,
    /// How far in the lines stand that belong to another.
    step: f32,
    /// The ground of a line goes from one edge of the list to the other.
    is_wide: bool,
    pointer: Option<Vec2>,
    scroll_y: f32,
    scroll_ease: ScrollEase,
    /// Another line is chosen and comes into view with the next tick.
    follows: bool,
    /// It comes into the middle then.
    is_amid: bool,
    high: f32,
    /// How high a line is that isn't one of a text.
    row: f32,
    /// Whether all lines are as high as each other.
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
    /// What is wrong with what is typed.
    wrong: Option<String>,
    /// Whether several lines can be chosen.
    is_several: bool,
    carried: Option<Carried>,
    landing: Option<Landing>,
    /// What stands below the chosen line.
    below: Option<Below>,
    /// How large it was when it was last asked where something is.
    view: Cell<Vec2>,
}

impl LineList {
    /// `empty` is what it says without a line.
    pub fn new(empty: impl Into<String>) -> Self {
        Self {
            code: Font::mono(),
            lines: Rc::new(Vec::new()),
            many: 0,
            made: RefCell::default(),
            columns: Vec::new(),
            names: String::new(),
            empty: empty.into(),
            offers: None,
            chosen: None,
            step: space::STEP,
            is_wide: false,
            pointer: None,
            scroll_y: 0.0,
            scroll_ease: ScrollEase::new(),
            follows: false,
            is_amid: false,
            high: Density::default().row() - line::THIN,
            row: Density::default().row() - line::THIN,
            is_even: true,
            tops: None,
            is_airy: false,
            is_ruled: true,
            taken: Taken::Pressed,
            pressed: None,
            typed: None,
            typed_last: None,
            wrong: None,
            is_several: false,
            carried: None,
            landing: None,
            below: None,
            view: Cell::default(),
        }
    }

    /// What can be done with the line under the pointer or the chosen one, as a button at its end. `None` takes it away.
    pub(crate) fn set_offer(&mut self, says: Option<&str>) {
        if self.offers.as_deref() != says {
            self.offers = says.map(str::to_owned);
        }
    }

    /// The line whose button an action of this list is about.
    #[must_use]
    pub fn offered(action: &Action) -> Option<usize> {
        let Action::Custom(said) = action else {
            return None;
        };
        said.parse().ok()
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
        let chosen = match part {
            LinePart::File => before_kind(text),
            LinePart::Name | LinePart::Value => usize::MAX,
        };
        field.select(0, chosen);
        self.typed = Some(Typed {
            at,
            part,
            field,
            had_keyboard: false,
        });
        self.wrong = None;
        self.typed_last = Some(at);
        self.chosen = Some(at);
        self.follows = true;
    }

    pub fn end_edit(&mut self) {
        self.typed = None;
    }

    /// Says what is wrong with what somebody types below its line. Enter does nothing as long as something is.
    pub fn set_wrong(&mut self, says: Option<String>) {
        if let Some(typed) = &mut self.typed {
            typed.field.set_wrong(says.is_some());
        }
        self.wrong = says;
    }

    /// What stands in a line that somebody types over.
    pub fn typed_text(&self) -> Option<&str> {
        self.typed.as_ref().map(|typed| typed.field.text())
    }

    /// Lets somebody choose several lines, with Shift or Control and a press, or with Shift and the arrow keys. [`Self::taken`]
    /// says so, and whoever owns the list gives the lines anew with [`ListLine::is_selected`].
    pub const fn set_several(&mut self, is_several: bool) {
        self.is_several = is_several;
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
        self.titles_high() + self.end().max(self.high) + space::NEAR
    }

    /// How far down a line begins.
    fn top(&self, at: usize) -> f32 {
        let is_lower = self.below.as_ref().is_some_and(|below| at > below.at);
        let below = if is_lower { self.below_high() } else { 0.0 };
        below
            + match &self.tops {
                Some(tops) => tops.get(at).copied().unwrap_or_default(),
                None => at as f32 * self.high,
            }
    }

    /// Takes note of how large it is, as what stands below a line is as high as there is room beside it.
    fn fit(&self, bounds: Rect) {
        self.view.set(self.below_titles(bounds).size());
        self.lay_below();
    }

    fn end(&self) -> f32 {
        self.top(self.many)
    }

    /// The last line that begins above `y`.
    fn above(&self, y: f32) -> Option<usize> {
        let y = self.below.as_ref().map_or(y, |below| {
            let from = self.top(below.at) + self.high_of(below.at);
            if y < from {
                y
            } else {
                // What stands below a line belongs to it.
                (y - self.below_high()).max(from - 0.5)
            }
        });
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
        let graph = line.graph.as_ref().map_or(0.0, |graph| graph.width());
        let steps = (line.depth as f32 * self.step).min(place.width * DEEPEST);
        place.x + space::INNER + line.inset + graph + steps + number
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

    /// Lets so many lines go past, upwards with a negative number.
    pub fn scroll_lines(&mut self, lines: f32) {
        self.scroll_ease.stop();
        // What is past the end is taken back with the next frame, which knows how high the list is.
        self.scroll_y = (self.scroll_y + lines * self.high).max(0.0);
    }

    /// How high it is with all of its lines, or with so many of them.
    pub fn height_with(&self, most: usize) -> f32 {
        self.titles_high() + self.top(self.many.min(most))
    }

    /// How much of this room it takes so that no line is cut by an edge below it, while there are more lines than fit.
    pub(crate) fn ends_whole(&self, room: f32) -> f32 {
        if self.whole() <= room || self.tops.is_some() || self.below.is_some() {
            return room;
        }
        let titles = self.titles_high();
        let lines = ((room - titles - space::INNER) / self.high).floor();
        if lines < 1.0 { room } else { titles + lines * self.high }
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

    fn measure(&mut self) {
        self.high = if self.lines.is_text() {
            self.code.line_height(text::SIDE).ceil() + space::HAIR
        } else {
            self.row
        };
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
        self.measure();
        self.lay();
        let many = self.many;
        let mut kept = |at: usize| now(at).filter(|&at| at < many);
        self.chosen = self.chosen.and_then(&mut kept);
        let typed = self.typed.take().and_then(|typed| {
            let at = kept(typed.at)?;
            Some(Typed { at, ..typed })
        });
        if let Some(typed) = &typed {
            self.typed_last = Some(typed.at);
        }
        self.typed = typed;
        self.below = self.below.take().and_then(|below| {
            let at = kept(below.at)?;
            Some(below.moved(at))
        });
        self.lay_below();
    }

    /// Takes its lines, which one is chosen and what stands below that one, all at once. What somebody looks at stays where it is
    /// then, the chosen line while the lines are the same, else the first one in sight, if the source knows which one that is.
    pub fn show(
        &mut self,
        lines: Rc<dyn LineSource>,
        chosen: Option<usize>,
        below: Option<LineBelow>,
    ) {
        let is_other = !Rc::ptr_eq(&self.lines, &lines);
        let seen = if is_other {
            self.first_read()
        } else {
            let y = chosen.map(|at| (at, self.top(at) - self.scroll_y));
            y.filter(|(_, y)| (0.0..self.view.get().y).contains(y))
        };
        let id = seen.and_then(|(at, _)| self.lines.id(at));
        if is_other {
            let (before, now) = (Rc::clone(&self.lines), Rc::clone(&lines));
            // What is typed into goes along with its line.
            self.change_source(lines, |at| match before.id(at) {
                Some(id) => (0..now.count()).find(|&at| now.id(at) == Some(id)),
                None => Some(at),
            });
        }
        if self.chosen != chosen {
            self.mark(chosen);
        }
        self.set_below(below);
        let Some((before, y)) = seen else { return };
        let now = if is_other {
            id.and_then(|id| (0..self.many).find(|&at| self.lines.id(at) == Some(id)))
        } else {
            Some(before)
        };
        let Some(at) = now else { return };
        let scroll = (self.top(at) - y).max(0.0);
        if (scroll - self.scroll_y).abs() > 0.01 {
            self.scroll_ease.stop();
            self.scroll_y = scroll;
        }
    }

    /// The line at the upper edge and how far below that it begins. At the very top it is none, as the top stays the top.
    fn first_read(&self) -> Option<(usize, f32)> {
        if self.scroll_y <= 0.0 {
            return None;
        }
        let at = self.above(self.scroll_y)?;
        Some((at, self.top(at) - self.scroll_y))
    }

    /// Chooses a line without bringing it into view, for one that is chosen by itself.
    pub fn mark(&mut self, at: Option<usize>) {
        self.chosen = at.filter(|&at| at < self.many);
        self.leave_below();
    }

    pub fn choose(&mut self, at: Option<usize>) {
        let at = at.filter(|&at| at < self.many);
        self.leave_below();
        self.follows |= at.is_some() && self.chosen != at;
        self.chosen = at;
    }

    /// Brings the chosen line into view.
    pub const fn reveal(&mut self) {
        self.follows = self.chosen.is_some();
    }

    /// Brings the chosen line into the middle if it is out of sight, so that what is around it can be seen as well.
    pub const fn reveal_around(&mut self) {
        self.reveal();
        self.is_amid = true;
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

    /// Chooses the line below or above.
    pub fn step(&mut self, down: bool) {
        self.go(down, 1);
    }

    /// Chooses the line so many places on.
    fn go(&mut self, down: bool, by: usize) {
        let last = self.many.saturating_sub(1);
        let to = match self.chosen {
            None => 0,
            Some(at) if down => at.saturating_add(by).min(last),
            Some(at) => at.saturating_sub(by),
        };
        self.choose(self.beside_label(to, down));
    }

    /// The line at `to`, or the next one from there that can be chosen, on in the same direction if there is any.
    fn beside_label(&self, to: usize, down: bool) -> Option<usize> {
        let can = |at: &usize| !self.line(*at).is_label;
        let after = || (to..self.many).find(can);
        let before = || (0..=to).rev().filter(|at| *at < self.many).find(can);
        if down { after().or_else(before) } else { before().or_else(after) }
    }

    /// The line at a place, for what a program shows about it.
    pub fn at(&self, bounds: Rect, point: Vec2) -> Option<usize> {
        self.fit(bounds);
        let bounds = self.below_titles(bounds);
        let y = point.y - bounds.y + self.scroll_y;
        let at = self.above(y)?;
        (bounds.contains(point) && y < self.top(at) + self.high_of(at)).then_some(at)
    }

    /// The line at a place, or the one whose texts and buttons are there.
    pub(crate) fn owner_at(&self, bounds: Rect, point: Vec2) -> Option<usize> {
        let line = self.at(bounds, point);
        line.or_else(|| {
            let is_in = bounds.contains(point) && self.is_in_below(bounds, point);
            Some(self.below.as_ref().filter(|_| is_in)?.at)
        })
    }

    /// Where a line is, for what opens beside it.
    pub fn place(&self, bounds: Rect, at: usize) -> Rect {
        self.fit(bounds);
        let bounds = self.below_titles(bounds);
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
        self.fit(bounds);
        let first = if self.scroll_y < self.end() {
            let first = self.above(self.scroll_y).unwrap_or(0);
            // That one may be above, where the room before the next head is.
            first + usize::from(self.top(first) + self.high_of(first) <= self.scroll_y)
        } else {
            self.many
        };
        let lowest = self.scroll_y + self.view.get().y;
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
            self.named(place).right() - wide - line::MARK,
            place.center().y - height::CHIP * 0.5,
            wide,
            height::CHIP,
        ))
    }

    /// Where the icons and buttons of a line are, from the left.
    fn tools(&self, place: Rect, at: usize) -> impl Iterator<Item = Rect> + use<> {
        let line = self.line(at);
        let mut x = self.named(place).right() - line::MARK - line.tools.iter().map(LineTool::wide).sum::<f32>();
        let y = line.first_row(place).center().y - height::CHIP * 0.5;
        (0..line.tools.len()).map(move |which| {
            let tool = &line.tools[which];
            let gap = if tool.icon.is_some() { 0.0 } else { space::NEAR };
            let area = Rect::new(x + gap, y, tool.wide() - gap, height::CHIP);
            x = area.right();
            area
        })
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
        if let Some(says) = self.below_tip(bounds, point) {
            return Some(says);
        }
        let (at, which) = self.tool_at(bounds, point)?;
        Some(self.line(at).tools.get(which)?.tip.clone())
    }

    /// Whether the icons and the button of a line are there.
    fn is_lit(&self, at: usize, over: Option<usize>, has_keyboard: bool) -> bool {
        over == Some(at) || (has_keyboard && self.chosen == Some(at))
    }

    fn label_width(font: &Font, says: &str) -> f32 {
        font.measure(says, text::SMALL).x + space::NEAR * 2.0
    }

    /// The labels of a line that have room, from `x` on, each with its width.
    fn labels(line: &ListLine, room: f32) -> impl Iterator<Item = f32> {
        let font = Font::ui();
        let mut left = room - LABELS_LEAVE;
        line.labels.iter().map_while(move |(said, _)| {
            let wide = Self::label_width(&font, said);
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
        let sign = if line.is_pictured {
            line.picture_side(place) + space::GAP
        } else if line.picture.is_some() {
            icon::USUAL + space::INNER
        } else {
            line.sign.map_or(0.0, LineSign::room)
        };
        self.from(line, place) + arrow + sign
    }

    /// Where the second row of a line is.
    fn second_row(&self, line: &ListLine, place: Rect) -> Rect {
        let (first, x) = (line.first_row(place), self.name_at(line, place));
        let wide = (self.named(place).right() - space::INNER - x).max(0.0);
        Rect::new(x, first.bottom(), wide, first.height)
    }

    /// The same with the labels in it.
    fn behind_sign(&self, place: Rect, at: usize, is_lit: bool) -> Rect {
        let line = self.line(at);
        let x = self.name_at(&line, place);
        let mut end = self.named(place).right() - space::INNER;
        let mut tools = line.tools.iter().zip(self.tools(place, at));
        if let Some((_, first)) = tools.find(|(tool, _)| is_lit || tool.stays()) {
            end = first.x - space::TIGHT;
        } else if is_lit && let Some(offer) = self.offer(place) {
            end = offer.x - space::INNER;
        }
        let row = line.first_row(place);
        Rect::new(x, row.y, (end - x).max(0.0), row.height)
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
            LinePart::Name | LinePart::File => words.x - space::NEAR,
            LinePart::Value => {
                let name = Font::ui().measure(&line.name, text::NAME).x;
                words.x + name.min(words.width * NAME_KEEPS) + space::INNER
            }
        };
        Some(Rect::new(
            x,
            place.y,
            (self.named(place).right() - x).max(0.0),
            place.height,
        ))
    }

    /// The line under the pointer, and which icon of it or whether its button, or what of the things below a line.
    fn under(&self, bounds: Rect) -> (Option<(usize, Option<usize>, bool)>, Option<Stop>) {
        let below = self.pointer.and_then(|point| self.below_at(bounds, point));
        (self.line_under(bounds), below)
    }

    fn line_under(&self, bounds: Rect) -> Option<(usize, Option<usize>, bool)> {
        let point = self.pointer?;
        let at = self.at(bounds, point)?;
        let tool = self.tool_at(bounds, point).map(|(_, which)| which);
        let offer = self.offer(self.place(bounds, at));
        Some((at, tool, offer.is_some_and(|offer| offer.contains(point))))
    }

    /// What is typed looks like what it takes the place of.
    fn typed_font(&self, typed: &Typed) -> Font {
        if typed.part == LinePart::Value || self.line(typed.at).is_code {
            self.code.clone()
        } else {
            Font::ui()
        }
    }

    /// With Shift the keys choose all up to where they lead.
    fn went(&mut self, ctx: &mut EventCtx, event: &Event) {
        if let Some(at) = self
            .chosen
            .filter(|_| self.is_several && event.modifiers.shift)
        {
            self.take(ctx, at, Taken::UpTo);
        }
        ctx.consume();
        ctx.redraw();
    }

    fn take(&mut self, ctx: &mut EventCtx, at: usize, how: Taken) {
        self.chosen = Some(at);
        self.taken = how;
        ctx.emit(Action::Selected(at));
    }

    /// Gives the field in a line what happened. True when it took it.
    fn type_into(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let Some(place) = self.typed_place(ctx.bounds) else {
            return false;
        };
        let font = self.typed.as_ref().map(|typed| self.typed_font(typed));
        let (Some(typed), Some(font)) = (&mut self.typed, font) else {
            return false;
        };
        let is_enter = matches!(
            event.event,
            InputEvent::Key {
                key: Key::Enter | Key::KeypadEnter,
                down: true,
                ..
            }
        );
        if is_enter && self.wrong.is_some() {
            ctx.consume();
            return true;
        }
        let mut child = ctx.nested(place);
        child.font = font;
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

impl LineList {
    /// What stands below the line at `at`, as data.
    fn below_of(&self, at: usize, bounds: Rect) -> Vec<AccessNode> {
        let is_there = self.below.as_ref().is_some_and(|below| below.at == at);
        if is_there {
            self.below_aloud(bounds)
        } else {
            Vec::new()
        }
    }
}

impl Widget for LineList {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let view = self.below_titles(bounds);
        // Of a list with very many lines only those in sight are made.
        let seen: Vec<_> = self
            .in_sight(bounds)
            .filter_map(|(at, place)| Some((at, place, place.intersection(view)?, self.line(at))))
            .collect();
        let is_tree = seen
            .iter()
            .any(|(.., line)| line.opens.is_some() || line.depth > 0);
        let role = if is_tree { Role::Tree } else { Role::ListBox };
        let lines = seen.iter().map(|(at, place, shown, line)| {
            let (at, place, shown) = (*at, *place, *shown);
            let tools = self.tools(place, at).zip(&line.tools);
            let tools = tools.filter_map(|(place, tool)| {
                let mut node = AccessNode::new(Role::Button, &*tool.tip, place.intersection(view)?);
                node.is_checked = tool.is_on.then_some(true);
                Some(node)
            });
            line.access_node(shown, is_tree, &self.columns)
                .selected(if self.is_several {
                    line.is_selected
                } else {
                    self.chosen == Some(at)
                })
                .placed(at, self.many)
                .with_children(tools)
                .with_children(self.below_of(at, bounds))
        });
        let name = if self.many == 0 { &*self.empty } else { "" };
        Some(AccessNode::new(role, name, bounds).with_children(lines))
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.row = theme.rows().list;
        self.measure();
        self.lay();
        let below = self.below.take();
        self.below = below.map(|below| {
            let at = below.at;
            below.moved(at)
        });
        self.lay_below();
    }

    fn can_autoscroll_at(&self, bounds: Rect, point: Vec2) -> (bool, bool) {
        self.fit(bounds);
        (
            false,
            bounds.contains(point) && self.max_scroll(bounds.height) > 0.0,
        )
    }

    fn autoscroll_at(&mut self, bounds: Rect, anchor: Vec2, delta_px: Vec2) -> bool {
        if !bounds.contains(anchor) {
            return false;
        }
        self.fit(bounds);
        self.scroll_ease.stop();
        let before = self.scroll_y;
        self.scroll_y = (before + delta_px.y).clamp(0.0, self.max_scroll(bounds.height));
        self.scroll_y != before
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.fit(ctx.bounds);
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
            // With as much of what stands below it as there is room for.
            let is_more = self.below.as_ref().is_some_and(|below| below.at == at);
            let high = self.high_of(at) + if is_more { self.below_high() } else { 0.0 };
            let view = self.view.get().y;
            let lowest = (top + high - view).max(0.0);
            let mut shown = self.scroll_y.clamp(lowest.min(top), top);
            if std::mem::take(&mut self.is_amid) && shown != self.scroll_y {
                shown = (top - (view - high) * 0.5).clamp(0.0, most);
            }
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
        let wide = available.x.max(120.0);
        self.fit(Rect::new(0.0, 0.0, wide, self.titles_high() + self.view.get().y));
        Vec2::new(wide, self.whole())
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if let Some(place) = self
            .typed_place(bounds)
            .filter(|place| place.contains(point))
            && let Some(typed) = &self.typed
        {
            return typed.field.cursor(place, point);
        }
        let is_line = self.at(bounds, point).is_some_and(|at| !self.line(at).is_label);
        (is_line || self.below_at(bounds, point).is_some()).then_some(Cursor::Pointer)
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
        if let Some(says) = self.cell_tip(self.place(bounds, at), line, point) {
            return Some(says);
        }
        let font = Font::ui();
        let whole = line.font(&font).measure(&line.name, text::NAME).x;
        let room = self.words(self.place(bounds, at), at, true);
        let [name, wide] = self.shares(&font, line, room.width);
        let Some(value) = &line.value else {
            // Code shows the part that counts, and the file has the rest of it.
            let is_cut = !line.is_code && name + 0.5 < whole;
            let second = line.second.as_deref().unwrap_or_default();
            let room = self.second_row(line, self.place(bounds, at)).width;
            if room + 0.5 < font.measure(second, text::SIDE).x {
                return Some(format!("{}\n{second}", line.name));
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
        self.fit(ctx.bounds);
        if self.below_takes(ctx, event) {
            return;
        }
        if let InputEvent::Key {
            key, down: true, ..
        } = &event.event
            && ctx.focused
            && self.below_key(ctx, *key, event)
        {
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
                let at = self.at(ctx.bounds, pointer.position);
                let Some(at) = at.filter(|at| !self.line(*at).is_label) else {
                    return;
                };
                let place = self.place(ctx.bounds, at);
                let offer = self.offer(place);
                if let Some((_, which)) = self.tool_at(ctx.bounds, pointer.position) {
                    ctx.emit(Action::Custom(format!("{at}.{which}")));
                } else if self.is_opened_at(&self.line(at), place, pointer.position.x) {
                    // What is read stays chosen when what stands below it folds.
                    if !self.line(at).is_summary {
                        self.chosen = Some(at);
                    }
                    ctx.emit(Action::Command(at as u64));
                } else if offer.is_some_and(|offer| offer.contains(pointer.position)) {
                    ctx.emit(Action::Custom(at.to_string()));
                } else {
                    let before = self.pressed.replace((at, event.time));
                    let is_second =
                        before.is_some_and(|(line, when)| line == at && event.time - when < TWICE);
                    let how = match () {
                        () if self.is_several && event.modifiers.shift => Taken::UpTo,
                        () if self.is_several && event.modifiers.primary() => Taken::Also,
                        () if is_second => Taken::Twice,
                        () => Taken::Pressed,
                    };
                    self.take(ctx, at, how);
                }
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key: key @ (Key::Up | Key::Down),
                down: true,
                ..
            } if ctx.focused => {
                self.step(*key == Key::Down);
                self.went(ctx, event);
            }
            InputEvent::Key {
                key: key @ (Key::Home | Key::End),
                down: true,
                ..
            } if ctx.focused && self.many > 0 => {
                let is_end = *key == Key::End;
                let to = if is_end { self.many - 1 } else { 0 };
                // The first line that can be chosen may stand below a label.
                self.choose(self.beside_label(to, !is_end));
                self.went(ctx, event);
            }
            InputEvent::Key {
                key: key @ (Key::PageUp | Key::PageDown),
                down: true,
                ..
            } if ctx.focused && self.many > 0 => {
                let page = (self.view.get().y / self.high) as usize;
                self.go(*key == Key::PageDown, page.saturating_sub(1).max(1));
                self.went(ctx, event);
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
