//! What a program has said, line by line, and a place to answer it.
//!
//! A [`LogView`] stays at its end while lines come in, breaks long ones, and its text is marked and copied like any other. With a
//! prompt it is a console, for a debugger as well as for a game.

mod events;
mod feed;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::ops::Range;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::Event;
use horizon_syntax::{Highlighter, Language, SyntaxSpan};
use horizon_terminal::problems::links;
pub use horizon_terminal::problems::links::TerminalLink;

pub use feed::{LogFeed, Told};

use crate::controls::TextBox;
use crate::look::{Icon, Ink, State, icon, line, parts, space, text};
use crate::motion::ScrollEase;
use crate::rich_text::syntax_color;
use crate::{Action, ContextMenuEntry, Cursor, EventCtx, Paint, Theme, Widget};

/// The longest text that can be typed at the prompt.
const LONGEST: usize = 16 * 1024;
/// How far the text is in where some lines have a sign before them.
const LED: f32 = 14.0;
/// The strip at the right where the scroll bar is taken.
const BAR: f32 = 12.0;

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
        // A character of ASCII is as wide as any other of them.
        let is_short = says.is_ascii()
            && says.len() as f32 * self.font.measure("0", text::SIDE).x <= self.width
            && !says.contains('\t');
        if is_short || self.width <= 0.0 {
            return Vec::new();
        }
        let rows = self.font.wrap(says, text::SIDE, self.width);
        if rows.len() > 1 { rows } else { Vec::new() }
    }

    fn break_all(&mut self) {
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

    /// How high everything is with the prompt.
    fn whole(&self) -> f32 {
        let prompt = u64::from(self.prompt.is_some());
        (self.rows() + prompt) as f32 * self.high + space::NEAR * 2.0
    }

    fn max_scroll(&self, view: f32) -> f32 {
        (self.whole() - view).max(0.0)
    }

    /// Where the text is.
    fn inside(&self, bounds: Rect) -> Rect {
        let led = match (self.has_signs, self.prompt.is_some()) {
            (true, _) => icon::USUAL + space::INNER,
            (false, true) => LED,
            (false, false) => 0.0,
        };
        let x = bounds.x + space::EDGE + led;
        Rect::new(
            x,
            bounds.y + space::NEAR - self.scroll_y,
            (bounds.right() - BAR - x).max(0.0),
            self.rows() as f32 * self.high,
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

    /// The line and which of its rows is at a height, the first or the last one beyond them.
    fn row_at(&self, inside: Rect, y: f32) -> Option<(u64, usize)> {
        let first = self.lines.front()?.top;
        let row = ((y - inside.y) / self.high).floor().max(0.0) as u64;
        let row = row.min(self.rows() - 1) + first;
        let at = self.lines.partition_point(|kept| kept.top <= row) - 1;
        Some((self.first + at as u64, (row - self.lines[at].top) as usize))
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
        let folders = self.folders.as_ref()?;
        let inside = self.inside(bounds);
        if !bounds.contains(point) || point.y >= inside.bottom() || point.y < inside.y {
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
        let column = says.get(..place.byte)?.chars().count();
        let link = if folders.is_empty() {
            links::at(says, column, None, Some(&|_| false))
        } else {
            let mut folders = folders.iter();
            folders.find_map(|folder| links::at(says, column, Some(folder), None))
        }?;
        let byte = |column| {
            let mut letters = says.char_indices();
            letters.nth(column).map_or(says.len(), |(byte, _)| byte)
        };
        Some(Lead {
            line: place.line,
            bytes: byte(link.from)..byte(link.to),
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

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn focusable(&self) -> bool {
        true
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn accepts_text(&self) -> bool {
        self.prompt.is_some()
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let is_text = point.x < bounds.right() - BAR;
        match self.over_link {
            Some(_) => Some(Cursor::Pointer),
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
        canvas.clipped(bounds, |canvas| {
            if self.is_empty() && self.prompt.is_none() {
                let place = Rect::new(inside.x, inside.y, inside.width, self.high);
                parts::word(canvas, ctx.font, place, &self.empty, text::SIDE, t.quiet());
                return;
            }
            let Some((mut number, mut at)) = self.row_at(inside, bounds.y) else {
                return;
            };
            let first = self.lines.front().map_or(0, |first| first.top);
            while let Some(kept) = self.kept(number) {
                let row = kept.top - first + at as u64;
                let y = inside.y + row as f32 * self.high;
                if y >= bounds.bottom() {
                    break;
                }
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
                at += 1;
                if at >= kept.many() {
                    (number, at) = (number + 1, 0);
                }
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
    /// The sign of the prompt, and of what was typed there.
    fn paint_sign(&self, canvas: &mut Canvas, t: &Theme, x: f32, y: f32) {
        let place = Rect::new(x - LED - line::MARK, y, icon::ARROW, self.high);
        parts::sign(canvas, place, Icon::RIGHT, icon::ARROW, t.chosen_ink());
    }
}
