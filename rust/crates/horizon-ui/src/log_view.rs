//! What a program has said, line by line, and a place to answer it.
//!
//! A [`LogView`] stays at its end while lines come in, breaks long ones, and its text is marked and copied like any other. With a
//! prompt it is a console, for a debugger as well as for a game.
//!
//! With [`LogView::in_a_page`] it is a part of a page: as high as its rows, folded in the middle when it is long, and scrolled by
//! the page. [`LogView::show_output`] shows what a program printed, with its colors.

mod events;
mod feed;
mod folds;
mod printed;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::collections::VecDeque;
use std::ops::Range;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::Event;
use horizon_syntax::{Highlighter, Language, SyntaxSpan};
pub use horizon_terminal::output::{OutputText, Span as StyledSpan};
use horizon_terminal::problems::links;
pub use horizon_terminal::problems::links::TerminalLink;

pub use feed::{LogFeed, Told};
pub use folds::{FOLDS_ABOVE, LEFT_AROUND, WHILE_RUNNING};
use folds::{Folding, Shown};
use printed::{Finder, bytes_of};

use crate::accessibility::{AccessNode, Role};
use crate::controls::TextBox;
use crate::look::{Icon, Ink, State, icon, line, parts, space, text};
use crate::motion::ScrollEase;
use crate::rich_text::syntax_color;
use crate::terminal_widget::TerminalPalette;
use crate::{Action, ContextMenuEntry, Cursor, EventCtx, Paint, Theme, Widget};

/// The longest text that can be typed at the prompt.
const LONGEST: usize = 16 * 1024;
/// How far the text is in where some lines have a sign before them.
const LED: f32 = 14.0;
/// The strip at the right where the scroll bar is taken.
const BAR: f32 = 12.0;
/// So many bytes of the end of the text are its value for a screen reader.
const LONGEST_VALUE: usize = 2 * 1024;

/// One line of a [`LogView`].
#[derive(Clone, Debug, Default)]
pub struct LogLine {
    pub says: String,
    /// `None` is the usual ink of text.
    pub ink: Option<Ink>,
    /// The line is in this language and has its colors.
    pub language: Option<Language>,
    /// It was typed at the prompt, which stands before it.
    pub is_asked: bool,
    /// What stands before it in a log that has [`LogView::with_signs`].
    pub sign: Option<Icon>,
    /// The colors a program printed, from left to right. What is in none of them has the usual ink.
    pub styles: Vec<StyledSpan>,
    /// The parts of it that lead to an address, in bytes.
    pub leads: Vec<(Range<usize>, String)>,
}

impl LogLine {
    pub fn new(says: impl Into<String>) -> Self {
        Self {
            says: says.into(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn in_ink(mut self, ink: impl Into<Ink>) -> Self {
        self.ink = Some(ink.into());
        self
    }

    #[must_use]
    pub const fn with_sign(mut self, sign: Icon) -> Self {
        self.sign = Some(sign);
        self
    }

    /// What was typed at the prompt.
    #[must_use]
    pub fn asked(says: impl Into<String>, language: Option<Language>) -> Self {
        Self {
            says: says.into(),
            language,
            is_asked: true,
            ..Self::default()
        }
    }
}

/// A line with where it breaks.
struct Kept {
    line: LogLine,
    /// The parts it is broken into, or nothing while all of it is one row.
    rows: Vec<Range<usize>>,
    /// How many rows were there before it, those that are gone among them.
    top: u64,
    spans: Vec<SyntaxSpan>,
}

impl Kept {
    fn many(&self) -> usize {
        self.rows.len().max(1)
    }

    fn row(&self, at: usize) -> Range<usize> {
        self.rows
            .get(at)
            .cloned()
            .unwrap_or(0..self.line.says.len())
    }
}

/// A place in the text. Lines keep their number when earlier ones go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    line: u64,
    byte: usize,
}

/// What is done with the pointer while it is down.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Held {
    /// Marks text, by whole words after a double click.
    Marks { word: Option<[Place; 2]> },
    /// Has the scroll bar, so far below its upper end.
    Bar(f32),
    /// Is in the field at the prompt.
    Prompt,
    /// Is on the line that says how many rows are folded away.
    Fold,
}

/// The part of a line under the pointer that leads somewhere.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Lead {
    line: u64,
    bytes: Range<usize>,
    link: TerminalLink,
}

struct Prompt {
    field: TextBox,
    history: Vec<String>,
    /// Which one of them is shown, and what was typed before it.
    at: Option<usize>,
    draft: String,
}

/// Lines of text that are read from the end.
///
/// [`Action::Selected`](crate::Action::Selected) has the line whose link was pressed, which [`Self::link`] says, and
/// [`Action::Submitted`](crate::Action::Submitted) what was typed at the prompt. [`Self::CLEAR`] is asked for in its menu.
pub struct LogView {
    font: Font,
    lines: VecDeque<Kept>,
    /// The number of the first line, counted from the first one ever.
    first: u64,
    /// The most lines that are kept. 0 keeps all.
    most: usize,
    /// What it says without a line.
    empty: String,
    prompt: Option<Prompt>,
    high: f32,
    /// How wide the text was when the lines were broken.
    width: f32,
    /// Whether it goes on to the end as lines come.
    follows: bool,
    scroll_y: f32,
    scroll_ease: ScrollEase,
    anchor: Place,
    caret: Place,
    held: Option<Held>,
    pointer: Option<Vec2>,
    /// The folders that files in the text are looked for in, `None` while nothing in it is a link.
    folders: Option<Vec<String>>,
    over_link: Option<Lead>,
    can_clear: bool,
    has_signs: bool,
    /// It is as high as its rows, and the page it is on scrolls.
    is_in_page: bool,
    folding: Folding,
    over_fold: bool,
    /// Finds links that are neither a file nor an address, see [`Self::with_links`].
    finder: Option<Finder>,
    /// What a screen reader calls it.
    name: String,
    /// Counts what makes it higher or lower.
    changes: u64,
    /// How many rows it had for another width, with that width and the changes until then.
    measured: Cell<Option<(f32, u64, usize)>>,
    last_press: (f64, u32),
    /// What it has of the feed that it shows.
    fed: feed::Fed,
}

impl LogView {
    /// What [`Action::Custom`](crate::Action::Custom) says when somebody wants all lines gone.
    pub const CLEAR: &str = "clear";

    /// `empty` is what it says without a line.
    pub fn new(empty: impl Into<String>) -> Self {
        let mut view = Self {
            font: Font::mono(),
            lines: VecDeque::new(),
            first: 0,
            most: 0,
            empty: empty.into(),
            prompt: None,
            high: 0.0,
            width: 0.0,
            follows: true,
            scroll_y: 0.0,
            scroll_ease: ScrollEase::new(),
            anchor: Place::default(),
            caret: Place::default(),
            held: None,
            pointer: None,
            folders: None,
            over_link: None,
            can_clear: false,
            has_signs: false,
            is_in_page: false,
            folding: Folding::default(),
            over_fold: false,
            finder: None,
            name: "Log".to_owned(),
            changes: 0,
            measured: Cell::new(None),
            last_press: (f64::NEG_INFINITY, 0),
            fed: feed::Fed::default(),
        };
        view.set_code_font(Font::mono());
        view
    }

    /// Lets somebody type at its end, with `hint` there while nothing is typed.
    #[must_use]
    pub fn with_prompt(mut self, hint: impl Into<String>) -> Self {
        let mut field = TextBox::new("").bare();
        field.placeholder = hint.into();
        field.set_max_length(LONGEST);
        field.set_text_scale(text::SIDE / text::NAME);
        self.prompt = Some(Prompt {
            field,
            history: Vec::new(),
            at: None,
            draft: String::new(),
        });
        self
    }

    /// Keeps no more than so many lines, the newest ones.
    #[must_use]
    pub const fn with_most(mut self, most: usize) -> Self {
        self.most = most;
        self
    }

    /// Has an entry in its menu that asks for all lines to go, see [`Self::CLEAR`].
    #[must_use]
    pub const fn that_clears(mut self) -> Self {
        self.can_clear = true;
        self
    }

    /// Has room before its lines for the signs of those that have one.
    #[must_use]
    pub const fn with_signs(mut self) -> Self {
        self.has_signs = true;
        self
    }

    /// Makes it a part of a page. It is as high as its rows and leaves the wheel to the page. More than [`FOLDS_ABOVE`] rows are folded
    /// in the middle, and while the program runs only the last [`WHILE_RUNNING`] show, see [`Self::set_running`]. The line that says
    /// how many are folded away opens them, which is an [`Action::Changed`](crate::Action::Changed).
    #[must_use]
    pub const fn in_a_page(mut self) -> Self {
        self.is_in_page = true;
        self.folding.folds = true;
        self
    }

    /// Shows all rows of a log that is [in a page](Self::in_a_page).
    #[must_use]
    pub const fn without_folds(mut self) -> Self {
        self.folding.folds = false;
        self
    }

    /// What a screen reader calls it.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Says where links are in a line that lead to something other than a file or an address, such as a cell of a notebook.
    /// [`Self::link`] has the one that was pressed, with what `find` gave as its target.
    #[must_use]
    pub fn with_links(mut self, find: impl Fn(&str) -> Vec<TerminalLink> + 'static) -> Self {
        self.finder = Some(Box::new(find));
        self
    }

    /// While the program runs, a log in a page shows only its last rows.
    pub const fn set_running(&mut self, is_running: bool) {
        self.folding.is_running = is_running;
    }

    /// Whether the rows that fold are shown.
    pub const fn is_open(&self) -> bool {
        self.folding.is_open
    }

    pub const fn set_open(&mut self, is_open: bool) {
        self.folding.is_open = is_open;
    }

    /// Makes links of the addresses in the text and of the files that are there, looked for in `folders`. The ways that
    /// compilers write a line and a column after a file are known.
    pub fn set_folders(&mut self, folders: Vec<String>) {
        if self.folders.as_ref() != Some(&folders) {
            self.folders = Some(folders);
            self.over_link = None;
        }
    }

    /// Where the link under the pointer leads.
    pub fn link(&self) -> Option<&TerminalLink> {
        self.over_link.as_ref().map(|lead| &lead.link)
    }

    pub fn set_code_font(&mut self, font: Font) {
        self.high = (font.line_height(text::SIDE) + space::TIGHT).round();
        self.font = font;
        self.break_all();
    }

    pub fn set_hint(&mut self, hint: impl Into<String>) {
        if let Some(prompt) = &mut self.prompt {
            prompt.field.placeholder = hint.into();
        }
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn lines(&self) -> impl ExactSizeIterator<Item = &LogLine> + DoubleEndedIterator {
        self.lines.iter().map(|kept| &kept.line)
    }

    /// All of its text.
    pub fn text(&self) -> String {
        let says: Vec<&str> = self.lines().map(|line| line.says.as_str()).collect();
        says.join("\n")
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.changes += 1;
        self.scroll_y = 0.0;
        self.follows = true;
        self.unmark();
    }

    pub fn set_lines(&mut self, lines: impl IntoIterator<Item = LogLine>) {
        let (follows, scroll_y) = (self.follows, self.scroll_y);
        self.clear();
        (self.follows, self.scroll_y) = (follows, scroll_y);
        for line in lines {
            self.push(line);
        }
    }

    pub fn push(&mut self, line: LogLine) {
        self.changes += 1;
        let spans = line.language.map_or_else(Vec::new, |language| {
            let found = Highlighter::new(language).highlight(&line.says);
            found.line(0).map_or_else(Vec::new, <[SyntaxSpan]>::to_vec)
        });
        let rows = self.broken(&line.says);
        let last = self.lines.back();
        let top = last.map_or(0, |last| last.top + last.many() as u64);
        self.lines.push_back(Kept {
            line,
            rows,
            top,
            spans,
        });
        if self.most > 0 && self.lines.len() > self.most {
            self.forget(self.lines.len() - self.most);
        }
    }

    /// Adds to its last line, for a program that goes on in the line it began.
    pub fn grow(&mut self, more: &str) {
        if let Some(Kept { mut line, .. }) = self.lines.pop_back() {
            line.says.push_str(more);
            self.push(line);
        }
    }

    /// Takes the oldest lines away. What is in view stays where it is.
    pub fn forget(&mut self, many: usize) {
        let (before, many) = (self.rows(), many.min(self.lines.len()));
        self.lines.drain(..many);
        self.changes += 1;
        self.first += many as u64;
        let gone = before - self.rows();
        self.scroll_y = (self.scroll_y - gone as f32 * self.high).max(0.0);
        if self.anchor.min(self.caret).line < self.first {
            self.unmark();
        }
    }

    /// Goes to its end and stays there.
    pub fn follow(&mut self) {
        self.follows = true;
    }

    pub const fn is_following(&self) -> bool {
        self.follows
    }

    /// What is typed at the prompt.
    pub fn typed(&self) -> &str {
        self.prompt
            .as_ref()
            .map_or("", |prompt| prompt.field.text())
    }

    pub fn set_typed(&mut self, text: &str) {
        if let Some(prompt) = &mut self.prompt {
            prompt.field.set_text(text);
            prompt.field.select(usize::MAX, usize::MAX);
            prompt.at = None;
        }
        self.follow();
    }

    /// What was typed before, the oldest first, for the arrow keys.
    pub fn set_history(&mut self, history: Vec<String>) {
        if let Some(prompt) = self
            .prompt
            .as_mut()
            .filter(|prompt| prompt.history != history)
        {
            prompt.history = history;
            prompt.at = None;
        }
    }

    /// The text that is marked.
    pub fn marked(&self) -> String {
        let [from, to] = self.range();
        let mut said = String::new();
        for number in from.line..=to.line {
            let Some(kept) = self.kept(number) else {
                continue;
            };
            let part = self.marked_in(number, 0..kept.line.says.len());
            if number > from.line {
                said.push('\n');
            }
            said.push_str(kept.line.says.get(part).unwrap_or_default());
        }
        said
    }

    fn unmark(&mut self) {
        let end = Place {
            line: self.first,
            byte: 0,
        };
        (self.anchor, self.caret) = (end, end);
    }

    const fn has_mark(&self) -> bool {
        self.anchor.line != self.caret.line || self.anchor.byte != self.caret.byte
    }

    fn range(&self) -> [Place; 2] {
        [self.anchor.min(self.caret), self.anchor.max(self.caret)]
    }

    /// Which part of a row of a line is marked.
    fn marked_in(&self, number: u64, row: Range<usize>) -> Range<usize> {
        let [from, to] = self.range();
        if number < from.line || number > to.line || !self.has_mark() {
            return row.start..row.start;
        }
        let start = if number == from.line { from.byte } else { 0 };
        let end = if number == to.line {
            to.byte
        } else {
            usize::MAX
        };
        let start = start.clamp(row.start, row.end);
        start..end.clamp(start, row.end)
    }

    fn kept(&self, number: u64) -> Option<&Kept> {
        self.lines
            .get(usize::try_from(number.checked_sub(self.first)?).ok()?)
    }

    fn last(&self) -> u64 {
        self.first + self.lines.len().saturating_sub(1) as u64
    }

    /// Where a line is broken, nothing if all of it fits.
    fn broken(&self, says: &str) -> Vec<Range<usize>> {
        self.broken_at(says, self.width)
    }

    fn broken_at(&self, says: &str, width: f32) -> Vec<Range<usize>> {
        // A character of ASCII is as wide as any other of them.
        let is_short = says.is_ascii()
            && says.len() as f32 * self.font.measure("0", text::SIDE).x <= width
            && !says.contains('\t');
        if is_short || width <= 0.0 {
            return Vec::new();
        }
        let rows = self.font.wrap(says, text::SIDE, width);
        if rows.len() > 1 { rows } else { Vec::new() }
    }

    fn break_all(&mut self) {
        self.changes += 1;
        let mut top = 0;
        for at in 0..self.lines.len() {
            let rows = self.broken(&self.lines[at].line.says);
            let kept = &mut self.lines[at];
            (kept.rows, kept.top) = (rows, top);
            top += kept.many() as u64;
        }
    }

    /// The rows of all lines.
    fn rows(&self) -> u64 {
        match (self.lines.front(), self.lines.back()) {
            (Some(first), Some(last)) => last.top + last.many() as u64 - first.top,
            _ => 0,
        }
    }

    /// Which rows show.
    fn shown(&self) -> Shown {
        self.folding.of(self.rows() as usize)
    }

    /// How many rows there would be if the text were so wide.
    fn rows_at(&self, width: f32) -> usize {
        if width == self.width {
            return self.rows() as usize;
        }
        if let Some((_, _, rows)) = self.measured.get().filter(|known| (known.0, known.1) == (width, self.changes)) {
            return rows;
        }
        let rows = self.lines.iter().map(|kept| self.broken_at(&kept.line.says, width).len().max(1)).sum();
        self.measured.set(Some((width, self.changes, rows)));
        rows
    }

    /// How high everything is with the prompt.
    fn whole(&self) -> f32 {
        let prompt = u64::from(self.prompt.is_some());
        (self.shown().len() as u64 + prompt) as f32 * self.high + space::NEAR * 2.0
    }

    fn max_scroll(&self, view: f32) -> f32 {
        if self.is_in_page { 0.0 } else { (self.whole() - view).max(0.0) }
    }

    /// Where the text is.
    fn inside(&self, bounds: Rect) -> Rect {
        let led = match (self.has_signs, self.prompt.is_some()) {
            (true, _) => icon::USUAL + space::INNER,
            (false, true) => LED,
            (false, false) => 0.0,
        };
        let [side, above, bar] = if self.is_in_page { [0.0; 3] } else { [space::EDGE, space::NEAR, BAR] };
        let x = bounds.x + side + led;
        Rect::new(
            x,
            bounds.y + above - self.scroll_y,
            (bounds.right() - bar - x).max(0.0),
            self.shown().len() as f32 * self.high,
        )
    }

    /// Where somebody types, below the last line.
    fn prompt_place(&self, bounds: Rect) -> Option<Rect> {
        self.prompt.as_ref()?;
        let inside = self.inside(bounds);
        // The field has some room of its own before its text.
        let x = inside.x - space::INNER;
        Some(Rect::new(x, inside.bottom(), inside.right() - x, self.high))
    }

    /// The line and which of its rows is at a height, the first or the last one beyond them. At the line that says how many are folded
    /// away it is the first of those.
    fn row_at(&self, inside: Rect, y: f32) -> Option<(u64, usize)> {
        let shown = self.shown();
        let at = ((y - inside.y) / self.high).floor().max(0.0) as usize;
        let at = at.min(shown.len().checked_sub(1)?);
        self.line_of(shown.row(at).unwrap_or(shown.folded.start))
    }

    /// The line that a row belongs to, and which of its rows that is.
    fn line_of(&self, row: usize) -> Option<(u64, usize)> {
        let row = self.lines.front()?.top + row as u64;
        let at = self.lines.partition_point(|kept| kept.top <= row).checked_sub(1)?;
        Some((self.first + at as u64, (row - self.lines[at].top) as usize))
    }

    /// Whether the line that says how many rows are folded away is at a point.
    fn is_fold_at(&self, bounds: Rect, point: Vec2) -> bool {
        let down = (point.y - self.inside(bounds).y) / self.high;
        self.folding.folds && bounds.contains(point) && down >= 0.0 && self.shown().is_fold(down as usize)
    }

    /// The place in the text that is nearest to a point.
    fn place_at(&self, bounds: Rect, point: Vec2) -> Option<Place> {
        let inside = self.inside(bounds);
        let (number, at) = self.row_at(inside, point.y)?;
        let kept = self.kept(number)?;
        let row = kept.row(at);
        let says = &kept.line.says[row.clone()];
        let byte = row.start + self.font.index_at_x(says, point.x - inside.x, text::SIDE);
        Some(Place { line: number, byte })
    }

    /// The link at a point.
    fn link_at(&self, bounds: Rect, point: Vec2) -> Option<Lead> {
        if self.folders.is_none() && self.finder.is_none() && self.lines.iter().all(|kept| kept.line.leads.is_empty()) {
            return None;
        }
        let inside = self.inside(bounds);
        if self.is_fold_at(bounds, point) || !bounds.contains(point) || point.y >= inside.bottom() || point.y < inside.y {
            return None;
        }
        let place = self.place_at(bounds, point)?;
        let says = &self.kept(place.line)?.line.says;
        let (_, at) = self.row_at(inside, point.y)?;
        let row = self.kept(place.line)?.row(at);
        if point.x >= inside.x + self.font.measure(&says[row], text::SIDE).x {
            return None;
        }
        // A press on the last half of a letter is nearer to the next one.
        let is_same = |lead: &&Lead| lead.line == place.line && lead.bytes.contains(&place.byte);
        if let Some(lead) = self.over_link.as_ref().filter(is_same) {
            return Some(lead.clone());
        }
        if let Some(lead) = self.leads_in(place.line).into_iter().find(|lead| lead.bytes.contains(&place.byte)) {
            return Some(lead);
        }
        let folders = self.folders.as_ref()?;
        let column = says.get(..place.byte)?.chars().count();
        let link = if folders.is_empty() {
            links::at(says, column, None, Some(&|_| false))
        } else {
            let mut folders = folders.iter();
            folders.find_map(|folder| links::at(says, column, Some(folder), None))
        }?;
        Some(Lead {
            line: place.line,
            bytes: bytes_of(says, &link),
            link,
        })
    }

    /// The thumb of the scroll bar.
    fn thumb(&self, bounds: Rect) -> Option<Rect> {
        let most = self.max_scroll(bounds.height);
        if most <= 0.0 {
            return None;
        }
        let track = bounds.height - space::HAIR * 2.0;
        let high = (bounds.height / self.whole() * track).clamp(18.0_f32.min(track), track);
        let y = bounds.y + space::HAIR + (self.scroll_y / most).min(1.0) * (track - high);
        let wide = space::NEAR;
        Some(Rect::new(
            bounds.right() - wide - space::HAIR,
            y,
            wide,
            high,
        ))
    }

    fn paint_row(&self, canvas: &mut Canvas, t: &Theme, number: u64, at: usize, place: Rect) {
        let Some(kept) = self.kept(number) else {
            return;
        };
        let (font, px, line) = (&self.font, text::SIDE, &kept.line);
        let row = kept.row(at);
        let y = place.center().y - font.line_height(px) * 0.5;
        // From a byte of the line to its place in this row.
        let says = line.says.get(row.clone()).unwrap_or_default();
        let x_of = |byte: usize| {
            place.x + font.offset_of(says, byte.clamp(row.start, row.end) - row.start, px)
        };
        let has_leads = !line.leads.is_empty() || self.finder.is_some();
        let palette = (!line.styles.is_empty() || has_leads).then(|| TerminalPalette::from_theme(t));
        if let Some(palette) = &palette {
            self.paint_grounds(canvas, palette, kept, &row, place, &x_of);
        }
        let marked = self.marked_in(number, row.clone());
        let [from, to] = self.range();
        // The end of a line is marked with it, so that an empty one is seen as well.
        let goes_on = self.has_mark()
            && number >= from.line
            && number < to.line
            && row.end == line.says.len();
        if !marked.is_empty() || goes_on {
            let (left, right) = (x_of(marked.start), x_of(marked.end));
            let more = if goes_on { space::TIGHT } else { 0.0 };
            let area = Rect::new(left, place.y, right - left + more, place.height);
            canvas.fill_rect(area, t.selection.with_alpha(t.selection.a * 0.75));
        }
        if let Some(palette) = palette {
            self.paint_printed(canvas, t, &palette, number, &row, y, &x_of);
            return;
        }
        let usual = line.ink.map_or_else(|| t.ink(), |ink| t.ink_by(ink));
        let mut at = row.start;
        let mut write = |canvas: &mut Canvas, until: usize, ink| {
            if let Some(part) = line.says.get(at..until).filter(|part| !part.is_empty()) {
                canvas.text(font, part, Vec2::new(x_of(at), y), px, ink);
            }
            at = at.max(until);
        };
        for span in &kept.spans {
            let [start, end] = [span.start, span.start + span.length];
            if end <= row.start || start >= row.end {
                continue;
            }
            write(canvas, start.max(row.start), usual);
            write(canvas, end.min(row.end), syntax_color(t, span.kind));
        }
        write(canvas, row.end, usual);
        let lead = self.over_link.as_ref().filter(|lead| lead.line == number);
        let link = lead.map_or(0..0, |lead| {
            lead.bytes.start.max(row.start)..lead.bytes.end.min(row.end)
        });
        if !link.is_empty() {
            let (left, right) = (x_of(link.start), x_of(link.end));
            let under = (y + font.line_height(px)).round();
            canvas.fill_rect(Rect::new(left, under, right - left, line::THIN), usual);
        }
    }
}

impl Widget for LogView {
    fn theme_changed(&mut self, theme: &Theme) {
        if let Some(prompt) = &mut self.prompt {
            prompt.field.theme_changed(theme);
        }
    }

    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let mut value = self.text();
        if value.len() > LONGEST_VALUE {
            let from = (value.len() - LONGEST_VALUE..).find(|at| value.is_char_boundary(*at));
            value.drain(..from.unwrap_or(0));
        }
        let mut node = AccessNode::new(Role::Log, self.name.as_str(), bounds).with_value(value);
        let shown = self.shown();
        if !shown.folded.is_empty() {
            let inside = self.inside(bounds);
            let y = inside.y + shown.folded.start as f32 * self.high;
            let place = Rect::new(inside.x, y, inside.width, self.high);
            let label = self.folding.label(shown.folded.len());
            node = node.with_children([AccessNode::new(Role::Button, label, place).expanded(Some(shown.is_open))]);
        }
        Some(node)
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        if !self.is_in_page {
            return available;
        }
        let wide = if available.x.is_finite() && available.x > 0.0 {
            available.x
        } else {
            let widest = self.lines().map(|line| self.font.measure(&line.says, text::SIDE).x);
            widest.fold(0.0, f32::max).ceil()
        };
        let place = Rect::new(0.0, 0.0, wide, 0.0);
        let rows = self.folding.of(self.rows_at(self.inside(place).width)).len();
        let prompt = usize::from(self.prompt.is_some());
        Vec2::new(wide, (rows + prompt) as f32 * self.high)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn accepts_scroll(&self) -> bool {
        !self.is_in_page
    }

    fn accepts_text(&self) -> bool {
        self.prompt.is_some()
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let is_text = self.is_in_page || point.x < bounds.right() - BAR;
        match self.over_link {
            Some(_) => Some(Cursor::Pointer),
            None if self.over_fold => Some(Cursor::Pointer),
            None => is_text.then_some(Cursor::Text),
        }
    }

    fn context_menu_at(&self, bounds: Rect, point: Vec2) -> Vec<ContextMenuEntry> {
        if !bounds.contains(point) {
            return Vec::new();
        }
        let mut menu = vec![
            ContextMenuEntry::new("copy", "Copy")
                .with_icon("copy")
                .with_enabled(self.has_mark()),
            ContextMenuEntry::new("copy-all", "Copy All").with_enabled(!self.is_empty()),
            ContextMenuEntry::new("select-all", "Select All").with_enabled(!self.is_empty()),
        ];
        if self.can_clear {
            let clear = ContextMenuEntry::new(Self::CLEAR, "Clear").with_icon("clear-all");
            menu.push(
                clear
                    .with_enabled(!self.is_empty())
                    .with_separator_before(true),
            );
        }
        menu
    }

    fn on_context_menu_action(&mut self, id: &str, ctx: &mut EventCtx) -> bool {
        match id {
            "copy" if self.has_mark() => ctx.copy_text(self.marked()),
            "copy-all" => ctx.copy_text(self.text()),
            "select-all" => self.mark_all(),
            Self::CLEAR => ctx.emit(Action::Custom(Self::CLEAR.to_owned())),
            _ => return false,
        }
        ctx.redraw();
        true
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.go_on(ctx, dt);
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let bounds = ctx.bounds;
        let inside = self.inside(bounds);
        let (t, canvas) = (ctx.theme, &mut *ctx.canvas);
        // In a page most of a long one is out of sight.
        let sight = canvas.clip().unwrap_or(ctx.viewport).intersection(ctx.viewport);
        let Some(sight) = sight.and_then(|sight| sight.intersection(bounds)) else {
            return;
        };
        canvas.clipped(bounds, |canvas| {
            if self.is_empty() && self.prompt.is_none() {
                let place = Rect::new(inside.x, inside.y, inside.width, self.high);
                parts::word(canvas, ctx.font, place, &self.empty, text::SIDE, t.quiet());
                return;
            }
            let shown = self.shown();
            let first = ((sight.y - inside.y) / self.high).floor().max(0.0) as usize;
            for row in first..shown.len() {
                let y = inside.y + row as f32 * self.high;
                if y >= sight.bottom() {
                    break;
                }
                let Some(row) = shown.row(row) else {
                    let place = Rect::new(inside.x, y, inside.width, self.high);
                    self.paint_fold(canvas, ctx.font, t, place, shown.folded.len());
                    continue;
                };
                let Some((number, at)) = self.line_of(row) else { break };
                let Some(kept) = self.kept(number) else { break };
                if at == 0 && kept.line.is_asked {
                    self.paint_sign(canvas, t, inside.x, y);
                }
                if at == 0
                    && let Some(sign) = kept.line.sign.filter(|_| self.has_signs)
                {
                    let x = inside.x - space::INNER - icon::USUAL;
                    let place = Rect::new(x, y, icon::USUAL, self.high);
                    let ink = kept.line.ink.map_or_else(|| t.quiet(), |ink| t.ink_by(ink));
                    parts::sign(canvas, place, sign, icon::USUAL, ink);
                }
                let place = Rect::new(inside.x, y, inside.width, self.high);
                self.paint_row(canvas, t, number, at, place);
            }
        });
        if let (Some(place), Some(prompt)) = (self.prompt_place(bounds), &self.prompt)
            && place.y < bounds.bottom()
        {
            let (viewport, scale) = (ctx.viewport, ctx.scale);
            let (focused, hovered, enabled) = (ctx.focused, ctx.hovered, ctx.enabled);
            canvas.clipped(bounds, |canvas| {
                self.paint_sign(canvas, t, inside.x, place.y);
                prompt.field.paint(&mut Paint {
                    canvas,
                    font: &self.font,
                    theme: t,
                    bounds: place,
                    viewport,
                    scale,
                    focused,
                    hovered,
                    pressed: false,
                    enabled,
                });
            });
        }
        if let Some(thumb) = self.thumb(bounds) {
            let is_held = matches!(self.held, Some(Held::Bar(_)));
            let is_over = self
                .pointer
                .is_some_and(|point| point.x >= bounds.right() - BAR);
            let state = match (is_held, is_over && ctx.hovered) {
                (true, _) => State::Pressed,
                (false, is_over) => State::over(is_over),
            };
            parts::scroll(ctx.canvas, t, thumb, state);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.take(ctx, event);
    }
}

impl LogView {
    /// The line that says how many rows are folded away.
    fn paint_fold(&self, canvas: &mut Canvas, font: &Font, t: &Theme, place: Rect, folded: usize) {
        let arrow = Rect::new(place.x, place.y, icon::ARROW, place.height);
        parts::fold(canvas, t, arrow, self.folding.is_open);
        let from = arrow.right() + space::TIGHT;
        let words = Rect::new(from, place.y, (place.right() - from).max(0.0), place.height);
        let ink = if self.over_fold { t.ink() } else { t.quiet() };
        parts::word(canvas, font, words, &self.folding.label(folded), text::SIDE, ink);
    }

    /// The sign of the prompt, and of what was typed there.
    fn paint_sign(&self, canvas: &mut Canvas, t: &Theme, x: f32, y: f32) {
        let place = Rect::new(x - LED - line::MARK, y, icon::ARROW, self.high);
        parts::sign(canvas, place, Icon::RIGHT, icon::ARROW, t.chosen_ink());
    }
}
