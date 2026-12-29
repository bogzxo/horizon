//! What a program printed, with its colors, as a part of a page: the output of a build, of a test or of a cell in a notebook.

use std::cell::{Ref, RefCell};
use std::ops::Range;

use glam::Vec2;
use horizon_core::{Insets, Rect};
use horizon_graphics::{Canvas, Font, TextOptions};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};
use horizon_terminal::char_width;
use horizon_terminal::output::{OutputLine, OutputText};

use crate::controls::word_range;
use crate::look::{icon, parts, space, text};
use crate::terminal_widget::{
    CellMetrics, Face, TermAttrs, TermStyle, TerminalPalette, UnderlineKind, convert_style,
    style_colors,
};
use crate::{Action, ContextMenuEntry, Cursor, EventCtx, Paint, Widget};

/// From how many rows on the ones in the middle are folded away.
pub const FOLDS_ABOVE: usize = 200;
/// How many rows are left above and below the fold.
pub const LEFT_AROUND: usize = 40;
/// How many rows show while the program runs, the last ones.
pub const WHILE_RUNNING: usize = 12;

const DOUBLE_CLICK_SECONDS: f64 = 0.4;
const DOUBLE_CLICK_DISTANCE: f32 = 6.0;

/// Finds the links in a line, see [`OutputView::with_links`].
type Finder = Box<dyn Fn(&str) -> Vec<Link>>;

/// Output of a program in the font for code, with its colors and links. Text can be selected and copied.
///
/// It is as high as its rows and doesn't scroll, that is up to the page it is on. Only the rows in view are drawn. A long
/// one is folded in the middle ([`FOLDS_ABOVE`]), and while the program runs only its last rows show ([`WHILE_RUNNING`]). The
/// line that says how many are folded away opens them, and what is selected across it is copied whole.
///
/// A link reports [`Action::Custom`] with its address, one that the program printed (OSC 8) as well as one of
/// [`OutputView::with_links`]. Folding and unfolding reports [`Action::Changed`].
pub struct OutputView {
    text: OutputText,
    pub font_size: f32,
    pub padding: Insets,
    folds: bool,
    is_running: bool,
    is_open: bool,
    finder: Option<Finder>,
    rows: RefCell<Rows>,
    /// Where it began and where it goes to.
    selection: Option<[Place; 2]>,
    /// What was picked first with the button that is still down, and whether whole words or lines are picked.
    drag: Option<(Range<Place>, Reach)>,
    clicks: Clicks,
    over: Option<Spot>,
    pressed: Option<Spot>,
}

/// A part of a line that leads somewhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// In bytes of the line.
    pub range: Range<usize>,
    pub address: String,
}

/// A place in the text, before a byte of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    line: usize,
    at: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    Letters,
    Words,
    Lines,
}

#[derive(Clone, Copy, Debug, Default)]
struct Clicks {
    count: u8,
    time: f64,
    at: Vec2,
}

/// What the pointer is on.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Spot {
    Text,
    Link(String),
    Fold,
}

/// How the text is cut into rows, for the width it was asked for last.
#[derive(Default)]
struct Rows {
    /// The revision of the text and the number of columns they are for.
    holds_for: Option<(u64, usize)>,
    rows: Vec<Row>,
}

/// A row of a line, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Row {
    line: usize,
    from: u32,
    to: u32,
}

impl Row {
    fn range(self) -> Range<usize> {
        self.from as usize..self.to as usize
    }
}

/// Which rows show.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Shown {
    count: usize,
    /// The rows that fold, none if everything shows.
    folded: Range<usize>,
    is_open: bool,
}

impl Shown {
    /// How many there are to draw, with the one that says how many are folded.
    fn len(&self) -> usize {
        match self.folded.len() {
            0 => self.count,
            _ if self.is_open => self.count + 1,
            folded => self.count - folded + 1,
        }
    }

    /// The row at a place, or `None` for the one that says how many are folded.
    fn row(&self, at: usize) -> Option<usize> {
        if self.folded.is_empty() || at < self.folded.start {
            Some(at)
        } else if at == self.folded.start {
            None
        } else if self.is_open {
            Some(at - 1)
        } else {
            Some(at - 1 + self.folded.len())
        }
    }
}

impl Default for OutputView {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputView {
    #[must_use]
    pub fn new() -> Self {
        Self {
            text: OutputText::new(),
            font_size: text::SIDE,
            padding: Insets::ZERO,
            folds: true,
            is_running: false,
            is_open: false,
            finder: None,
            rows: RefCell::default(),
            selection: None,
            drag: None,
            clicks: Clicks::default(),
            over: None,
            pressed: None,
        }
    }

    #[must_use]
    pub fn with_text(mut self, text: OutputText) -> Self {
        self.set_text(text);
        self
    }

    /// Says where links are in a line, such as the files and lines that an error names.
    #[must_use]
    pub fn with_links(mut self, find: impl Fn(&str) -> Vec<Link> + 'static) -> Self {
        self.finder = Some(Box::new(find));
        self
    }

    /// Never folds anything, for a place that has nothing else in it.
    #[must_use]
    pub fn without_folding(mut self) -> Self {
        self.folds = false;
        self
    }

    #[must_use]
    pub fn text(&self) -> &OutputText {
        &self.text
    }

    pub fn set_text(&mut self, text: OutputText) {
        self.text = text;
        self.rows.get_mut().holds_for = None;
        self.selection = None;
        self.drag = None;
    }

    /// Adds what the program printed.
    pub fn feed(&mut self, printed: &str) {
        self.text.feed(printed);
    }

    /// While it runs, only the last rows show.
    pub fn set_running(&mut self, is_running: bool) {
        self.is_running = is_running;
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// Shows the rows that are folded away, or folds them again.
    pub fn set_open(&mut self, is_open: bool) {
        self.is_open = is_open;
    }

    pub fn select_all(&mut self) {
        let end = self.text.lines().last().map_or(0, |line| line.text.len());
        let last = self.text.lines().len().saturating_sub(1);
        self.selection = Some([
            Place { line: 0, at: 0 },
            Place {
                line: last,
                at: end,
            },
        ]);
    }

    /// What is selected, with the rows that are folded away.
    #[must_use]
    pub fn selected_text(&self) -> String {
        let Some(Range { start, end }) = self.selected() else {
            return String::new();
        };
        let lines = &self.text.lines()[start.line..=end.line];
        let mut said = String::new();
        for (number, line) in (start.line..).zip(lines) {
            let from = if number == start.line { start.at } else { 0 };
            let to = if number == end.line {
                end.at
            } else {
                line.text.len()
            };
            said.push_str(&line.text[from..to]);
            if number < end.line {
                said.push('\n');
            }
        }
        said
    }

    /// The selection from front to back, as far as the text still has it. A program can write over what was selected.
    fn selected(&self) -> Option<Range<Place>> {
        let [one, other] = self.selection?;
        let (start, end) = (self.kept(one.min(other))?, self.kept(one.max(other))?);
        (start < end).then_some(start..end)
    }

    fn kept(&self, place: Place) -> Option<Place> {
        let last = self.text.lines().len().checked_sub(1)?;
        let line = place.line.min(last);
        let text = &self.text.lines()[line].text;
        let mut at = if place.line > last {
            text.len()
        } else {
            place.at.min(text.len())
        };
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        Some(Place { line, at })
    }

    fn rows(&self, columns: usize) -> Ref<'_, [Row]> {
        let holds_for = Some((self.text.revision(), columns));
        if self.rows.borrow().holds_for != holds_for {
            let mut kept = self.rows.borrow_mut();
            let Rows {
                holds_for: holds,
                rows,
            } = &mut *kept;
            *holds = holds_for;
            rows.clear();
            for (line, said) in self.text.lines().iter().enumerate() {
                cut(&said.text, columns, |part| {
                    let place = |at: usize| u32::try_from(at).unwrap_or(u32::MAX);
                    rows.push(Row {
                        line,
                        from: place(part.start),
                        to: place(part.end),
                    });
                });
            }
        }
        Ref::map(self.rows.borrow(), |kept| kept.rows.as_slice())
    }

    fn shown(&self, count: usize) -> Shown {
        let folded = if !self.folds {
            0..0
        } else if self.is_running {
            0..count.saturating_sub(WHILE_RUNNING)
        } else if count > FOLDS_ABOVE {
            LEFT_AROUND..count - LEFT_AROUND
        } else {
            0..0
        };
        Shown {
            count,
            folded,
            is_open: self.is_open,
        }
    }

    fn place(&self, bounds: Rect) -> Drawn {
        let font = Font::mono();
        let cell = CellMetrics::of(&font, self.font_size, 1.0);
        let room = bounds.inset(self.padding);
        let columns = columns_in(room.width, &cell);
        Drawn {
            font,
            cell,
            room,
            columns,
        }
    }

    /// The links in a line. The ones that the program printed are in the styles of its text.
    fn links_in(&self, line: &OutputLine) -> Vec<Link> {
        let mut links = self
            .finder
            .as_ref()
            .map(|find| find(&line.text))
            .unwrap_or_default();
        links.retain(|link| !link.range.is_empty() && line.text.get(link.range.clone()).is_some());
        links
    }

    /// What is at a point, and the place in the text that is the nearest to it.
    fn find(&self, bounds: Rect, point: Vec2) -> (Option<Spot>, Option<Place>) {
        let drawn = self.place(bounds);
        let rows = self.rows(drawn.columns);
        let shown = self.shown(rows.len());
        if shown.len() == 0 {
            return (None, None);
        }
        let down = (point.y - drawn.room.y) / drawn.cell.size.y;
        let at = (down.max(0.0) as usize).min(shown.len() - 1);
        let is_in = bounds.contains(point);
        let Some(row) = shown.row(at) else {
            let below = rows.get(shown.folded.start).map(|row| Place {
                line: row.line,
                at: row.range().start,
            });
            return (is_in.then_some(Spot::Fold), below);
        };
        let row = rows[row];
        let line = &self.text.lines()[row.line];
        let across = (point.x - drawn.room.x) / drawn.cell.size.x;
        let (over, nearest) = letter_at(&line.text, row.range(), across);
        let link = over
            .filter(|_| is_in && down >= 0.0 && down < shown.len() as f32)
            .and_then(|at| {
                let found = self
                    .links_in(line)
                    .into_iter()
                    .find(|link| link.range.contains(&at));
                let printed = || self.text.link(&line.style_at(at)).map(str::to_owned);
                found.map(|link| link.address).or_else(printed)
            });
        let spot = is_in.then(|| link.map_or(Spot::Text, Spot::Link));
        (
            spot,
            Some(Place {
                line: row.line,
                at: nearest,
            }),
        )
    }

    /// The word or the line that a place is in.
    fn around(&self, place: Place, reach: Reach) -> Range<Place> {
        let text = self
            .text
            .lines()
            .get(place.line)
            .map_or("", |line| line.text.as_str());
        let (from, to) = match reach {
            Reach::Letters => (place.at, place.at),
            Reach::Words => word_range(text, place.at),
            Reach::Lines => (0, text.len()),
        };
        Place { at: from, ..place }..Place { at: to, ..place }
    }

    fn begin_selection(&mut self, ctx: &mut EventCtx, place: Place, time: f64, at: Vec2) {
        let Clicks {
            count,
            time: before,
            at: there,
        } = self.clicks;
        let goes_on = (0.0..=DOUBLE_CLICK_SECONDS).contains(&(time - before))
            && at.distance(there) <= DOUBLE_CLICK_DISTANCE;
        let count = if goes_on { count % 3 + 1 } else { 1 };
        self.clicks = Clicks { count, time, at };
        let reach = [Reach::Letters, Reach::Words, Reach::Lines][usize::from(count - 1)];
        let first = self.around(place, reach);
        self.selection = Some([first.start, first.end]);
        self.drag = Some((first, reach));
        ctx.redraw();
    }

    fn select_to(&mut self, ctx: &mut EventCtx, place: Place) {
        let Some((first, reach)) = &self.drag else {
            return;
        };
        let here = self.around(place, *reach);
        let selection = if here.start < first.start {
            [first.end, here.start]
        } else {
            [first.start, here.end.max(first.end)]
        };
        if self.selection != Some(selection) {
            self.selection = Some(selection);
            ctx.redraw();
        }
    }

    fn fold(&mut self, ctx: &mut EventCtx) {
        self.is_open = !self.is_open;
        ctx.emit(Action::Changed);
        ctx.relayout();
        ctx.redraw();
    }

    fn copy(&self, ctx: &mut EventCtx) -> bool {
        let said = self.selected_text();
        if said.is_empty() {
            return false;
        }
        ctx.copy_text(said);
        true
    }

    /// The line that says how many rows are folded away.
    fn paint_fold(&self, ctx: &mut Paint<'_>, area: Rect, folded: usize) {
        let t = ctx.theme;
        let arrow = Rect::new(area.x, area.y, icon::ARROW, area.height);
        parts::fold(ctx.canvas, t, arrow, self.is_open);
        let said = said_of(folded, self.is_running, self.is_open);
        let from = arrow.right() + space::TIGHT;
        let words = Rect::new(from, area.y, (area.right() - from).max(0.0), area.height);
        let ink = if self.over == Some(Spot::Fold) {
            t.ink()
        } else {
            t.quiet()
        };
        parts::word(ctx.canvas, ctx.font, words, &said, text::SIDE, ink);
    }

    /// A row with its left end at `at`.
    fn paint_row(
        &self,
        ctx: &mut Paint<'_>,
        drawn: &Drawn,
        palette: &TerminalPalette,
        row: Row,
        at: Vec2,
    ) {
        let line = &self.text.lines()[row.line];
        let cell = drawn.cell.size;
        let links = self.links_in(line);
        let mut parts = Vec::new();
        let mut x = at.x;
        for range in line.parts(row.range(), &links) {
            let style = line.style_at(range.start);
            let is_link = links.iter().any(|link| link.range.contains(&range.start))
                || self.text.link(&style).is_some();
            let wide = cells_of(&line.text[range.clone()]) as f32 * cell.x;
            let style = convert_style(&style);
            // What shows through is the page, so only a ground that was asked for is drawn.
            if style.bg != TermStyle::default().bg || style.has(TermAttrs::INVERSE) {
                let (_, ground) = style_colors(&style, palette, false);
                ctx.canvas
                    .fill_rect(Rect::new(x, at.y, wide, cell.y), ground);
            }
            parts.push((range, style, is_link, x));
            x += wide;
        }
        if let Some(selected) = self.selected() {
            self.paint_selection(ctx, &selected, row, at, cell);
        }
        for (range, style, is_link, x) in parts {
            let mut face = Face::of(&style, palette, false, true);
            if face.hidden {
                continue;
            }
            if is_link {
                face.ink = ctx.theme.link();
                (face.underline, face.underline_color) = (UnderlineKind::Single, face.ink);
            }
            let said = &line.text[range];
            drawn.paint_text(
                ctx.canvas,
                said,
                Vec2::new(x, at.y),
                &face,
                self.font_size,
                ctx.scale,
            );
            let end = x + cells_of(said) as f32 * cell.x;
            face.lines(ctx.canvas, &drawn.cell, x, end, at.y);
        }
    }

    fn paint_selection(
        &self,
        ctx: &mut Paint<'_>,
        selected: &Range<Place>,
        row: Row,
        at: Vec2,
        cell: Vec2,
    ) {
        let line = &self.text.lines()[row.line].text;
        let part = row.range();
        let place = |at: usize| Place { line: row.line, at };
        let from = selected.start.max(place(part.start));
        let to = selected.end.min(place(part.end));
        if from > to || selected.end <= place(part.start) || selected.start > place(part.end) {
            return;
        }
        let x = at.x + cells_of(&line[part.start..from.at]) as f32 * cell.x;
        let mut wide = cells_of(&line[from.at..to.at]) as f32 * cell.x;
        if part.end == line.len() && selected.end.line > row.line {
            // The line break is selected as well, which is all there is to see of an empty line.
            wide += cell.x * 0.5;
        }
        ctx.canvas
            .fill_rect(Rect::new(x, at.y, wide, cell.y), ctx.theme.selection);
    }
}

/// Where the rows go, and in which font.
struct Drawn {
    font: Font,
    cell: CellMetrics,
    room: Rect,
    columns: usize,
}

impl Drawn {
    /// Characters of the usual width in one piece, others each in its cells, so that the columns hold whatever font has them.
    fn paint_text(
        &self,
        canvas: &mut Canvas,
        text: &str,
        at: Vec2,
        face: &Face,
        px: f32,
        scale: f32,
    ) {
        let mut x = at.x;
        let mut rest = text;
        while !rest.is_empty() {
            let usual = if rest.is_ascii() {
                rest.len()
            } else {
                rest.find(|letter: char| !is_usual(letter))
                    .unwrap_or(rest.len())
            };
            let length = match rest.chars().next() {
                Some(first) if usual == 0 => {
                    let behind = &rest[first.len_utf8()..];
                    let marks = behind.find(|letter: char| char_width(letter) != 0);
                    first.len_utf8() + marks.unwrap_or(behind.len())
                }
                _ => usual,
            };
            let (piece, behind) = rest.split_at(length);
            if !piece.trim().is_empty() {
                let layout = self
                    .font
                    .layout_shared(piece.trim_end(), px, &TextOptions::default());
                let font = if face.italic {
                    self.font.slanted()
                } else {
                    self.font.clone()
                };
                let mut draw = |shift: f32| {
                    canvas.draw_text(
                        &font,
                        &layout,
                        Vec2::new(x + shift, at.y),
                        px,
                        scale,
                        face.ink,
                    );
                };
                draw(0.0);
                if face.bold {
                    // The font for code has one weight, so bold is drawn twice, a stem's width apart.
                    draw((px / 24.0).clamp(0.5, 1.5));
                }
            }
            x += cells_of(piece) as f32 * self.cell.size.x;
            rest = behind;
        }
    }
}

/// Whether a character surely has the width of the others in a font for code.
fn is_usual(letter: char) -> bool {
    let is_symbol = ('\u{e000}'..='\u{f8ff}').contains(&letter);
    letter < '\u{10000}' && !is_symbol && char_width(letter) == 1
}

fn cells_of(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        text.chars().map(char_width).sum()
    }
}

fn columns_in(width: f32, cell: &CellMetrics) -> usize {
    if width.is_finite() {
        // A width that was measured as so many cells holds them, whatever the rounding made of it.
        ((width / cell.size.x + 0.01).max(1.0)) as usize
    } else {
        usize::MAX
    }
}

/// Cuts a line into rows of so many columns, behind a space where there is one in the second half of a row.
fn cut(text: &str, columns: usize, mut each: impl FnMut(Range<usize>)) {
    let mut from = 0;
    // No character has more cells than bytes.
    while text.len() - from > columns {
        let mut cells = 0;
        let mut space = None;
        let mut end = text.len();
        for (at, letter) in text[from..].char_indices() {
            let wide = char_width(letter);
            if at > 0 && cells + wide > columns {
                // A space that has no room hangs over the edge, where nobody sees it.
                end = if letter == ' ' {
                    from + at + 1
                } else {
                    space.unwrap_or(from + at)
                };
                break;
            }
            cells += wide;
            if letter == ' ' && cells * 2 > columns {
                space = Some(from + at + 1);
            }
        }
        each(from..end);
        from = end;
        if from == text.len() {
            return;
        }
    }
    each(from..text.len());
}

/// The letter in a row that is `across` cells from its left end, if there is one, and the nearest place between two letters.
fn letter_at(text: &str, row: Range<usize>, across: f32) -> (Option<usize>, usize) {
    let mut cells = 0.0;
    let mut over = None;
    for (at, letter) in text[row.clone()].char_indices() {
        let wide = char_width(letter) as f32;
        if wide == 0.0 {
            continue;
        }
        let at = row.start + at;
        if over.is_some() {
            return (over, at);
        }
        if across < cells + wide * 0.5 {
            return ((across >= cells).then_some(at), at);
        }
        if across < cells + wide {
            over = Some(at);
        }
        cells += wide;
    }
    (over, row.end)
}

fn said_of(folded: usize, is_running: bool, is_open: bool) -> String {
    let lines = if folded == 1 { "line" } else { "lines" };
    let count = grouped(folded);
    match (is_open, is_running) {
        (true, _) => format!("Fold {count} {lines}"),
        (false, true) => format!("{count} {lines} above"),
        (false, false) => format!("{count} more {lines}"),
    }
}

/// A number with commas between its thousands.
fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut said = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at) % 3 == 0 {
            said.push(',');
        }
        said.push(digit);
    }
    said
}

/// What [`OutputLine`] says about a part of itself.
trait Parts {
    fn style_at(&self, at: usize) -> horizon_terminal::CellStyle;
    /// A row in parts, each of which has one style and is a link or isn't.
    fn parts(&self, row: Range<usize>, links: &[Link]) -> Vec<Range<usize>>;
}

impl Parts for OutputLine {
    fn style_at(&self, at: usize) -> horizon_terminal::CellStyle {
        let next = self.spans.partition_point(|span| span.range.end <= at);
        let span = self.spans.get(next).filter(|span| span.range.start <= at);
        span.map(|span| span.style).unwrap_or_default()
    }

    fn parts(&self, row: Range<usize>, links: &[Link]) -> Vec<Range<usize>> {
        let first = self
            .spans
            .partition_point(|span| span.range.end <= row.start);
        let spans = self.spans[first..].iter().map(|span| &span.range);
        let spans = spans.take_while(|range| range.start < row.end);
        let mut cuts: Vec<usize> = spans
            .chain(links.iter().map(|link| &link.range))
            .flat_map(|range| [range.start, range.end])
            .filter(|at| row.contains(at))
            .chain([row.start, row.end])
            .collect();
        cuts.sort_unstable();
        cuts.dedup();
        cuts.windows(2).map(|pair| pair[0]..pair[1]).collect()
    }
}

impl Widget for OutputView {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        let is_free = !(available.x.is_finite() && available.x > 0.0);
        let width = if is_free { f32::INFINITY } else { available.x };
        let drawn = self.place(Rect::new(0.0, 0.0, width, 0.0));
        let rows = self.rows(drawn.columns);
        let shown = self.shown(rows.len());
        let high = shown.len() as f32 * drawn.cell.size.y + self.padding.vertical();
        if is_free {
            let widest = self
                .text
                .lines()
                .iter()
                .map(|line| cells_of(&line.text))
                .max();
            let wide = widest.unwrap_or(0) as f32 * drawn.cell.size.x + self.padding.horizontal();
            return Vec2::new(wide.ceil(), high);
        }
        Vec2::new(width, high)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let drawn = self.place(ctx.bounds);
        let rows = self.rows(drawn.columns);
        let shown = self.shown(rows.len());
        let clip = ctx.canvas.clip().unwrap_or(ctx.viewport);
        let Some(view) = clip.intersection(ctx.viewport) else {
            return;
        };
        let palette = TerminalPalette::from_theme(ctx.theme);
        let high = drawn.cell.size.y;
        let row_at = |y: f32| ((y - drawn.room.y) / high).max(0.0);
        let first = row_at(view.y).floor() as usize;
        let end = (row_at(view.bottom()).ceil() as usize).min(shown.len());
        for at in first..end {
            let left = Vec2::new(drawn.room.x, drawn.room.y + at as f32 * high);
            match shown.row(at) {
                Some(row) => self.paint_row(ctx, &drawn, &palette, rows[row], left),
                None => {
                    let area = Rect::new(left.x, left.y, drawn.room.width, high);
                    self.paint_fold(ctx, area, shown.folded.len());
                }
            }
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let is_left = pointer.button == MouseButton::Left;
                let (spot, place) = self.find(ctx.bounds, pointer.position);
                if spot != self.over {
                    self.over.clone_from(&spot);
                    ctx.redraw();
                }
                match pointer.phase {
                    Phase::Move => {
                        if let Some(place) = place {
                            self.select_to(ctx, place);
                        }
                    }
                    Phase::Down if is_left => {
                        let Some(spot) = spot else {
                            return;
                        };
                        if let (Some(place), true) = (place, spot != Spot::Fold) {
                            self.begin_selection(ctx, place, event.time, pointer.position);
                        }
                        self.pressed = Some(spot);
                        ctx.focus();
                        ctx.capture();
                        ctx.consume();
                    }
                    Phase::Up if is_left => {
                        self.drag = None;
                        let Some(pressed) = self.pressed.take() else {
                            return;
                        };
                        ctx.release();
                        ctx.consume();
                        if spot.as_ref() != Some(&pressed) {
                            return;
                        }
                        match pressed {
                            Spot::Fold => self.fold(ctx),
                            Spot::Link(address) if self.selected().is_none() => {
                                ctx.emit(Action::Custom(address));
                            }
                            Spot::Link(_) | Spot::Text => {}
                        }
                    }
                    Phase::Cancel => (self.drag, self.pressed) = (None, None),
                    _ => {}
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => match key {
                Key::C if event.modifiers.primary() => {
                    if self.copy(ctx) {
                        ctx.consume();
                    }
                }
                Key::A if event.modifiers.primary() => {
                    self.select_all();
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Escape if self.selected().is_some() => {
                    self.selection = None;
                    ctx.redraw();
                    ctx.consume();
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, _dt: f32) {
        if !ctx.hovered && self.pressed.is_none() && self.over.take().is_some() {
            ctx.redraw();
        }
    }

    fn focusable(&self) -> bool {
        !self.text.lines().is_empty()
    }

    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        self.over.as_ref().map(|spot| match spot {
            Spot::Text => Cursor::Text,
            Spot::Link(_) | Spot::Fold => Cursor::Pointer,
        })
    }

    fn context_menu_at(&self, _bounds: Rect, _point: Vec2) -> Vec<ContextMenuEntry> {
        let copy = ContextMenuEntry::new("copy", "Copy").with_shortcut("Ctrl+C");
        vec![
            copy.with_enabled(self.selected().is_some()),
            ContextMenuEntry::new("copy_all", "Copy All"),
            ContextMenuEntry::new("select_all", "Select All").with_shortcut("Ctrl+A"),
        ]
    }

    fn on_context_menu_action(&mut self, id: &str, ctx: &mut EventCtx) -> bool {
        match id {
            "copy" => {
                self.copy(ctx);
            }
            "copy_all" => ctx.copy_text(self.text.plain()),
            "select_all" => {
                self.select_all();
                ctx.redraw();
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_input::{Modifiers, Pointer};

    const WIDE: f32 = 4000.0;

    fn view(printed: &str) -> OutputView {
        OutputView::new().with_text(OutputText::from(printed))
    }

    fn numbered(count: usize) -> String {
        (1..=count)
            .map(|number| format!("line {number}\n"))
            .collect()
    }

    fn high(view: &OutputView, width: f32) -> usize {
        let cell = CellMetrics::of(&Font::mono(), view.font_size, 1.0);
        (view.measure(&Font::ui(), Vec2::new(width, 0.0)).y / cell.size.y).round() as usize
    }

    fn cut_at(text: &str, columns: usize) -> Vec<&str> {
        let mut rows = Vec::new();
        cut(text, columns, |row| rows.push(&text[row]));
        rows
    }

    /// In a letter of a row, nearer to its left side.
    fn cell(row: usize, column: usize) -> Vec2 {
        let size = CellMetrics::of(&Font::mono(), text::SIDE, 1.0).size;
        Vec2::new(column as f32 + 0.3, row as f32 + 0.5) * size
    }

    fn does(view: &mut OutputView, phase: Phase, at: Vec2, time: f64) -> Vec<Action> {
        let size = view.measure(&Font::ui(), Vec2::new(WIDE, 0.0));
        let bounds = Rect::new(0.0, 0.0, size.x, size.y);
        let mut ctx = EventCtx::new(bounds, bounds, true, true, false, true, Font::ui());
        let event = Event {
            time,
            event: InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)),
            modifiers: Modifiers::default(),
            mouse: at,
        };
        view.event(&mut ctx, &event);
        ctx.take_actions()
    }

    fn click(view: &mut OutputView, at: Vec2, time: f64) -> Vec<Action> {
        does(view, Phase::Down, at, time);
        does(view, Phase::Up, at, time)
    }

    #[test]
    fn rows_end_behind_a_space_if_there_is_one() {
        assert_eq!(cut_at("", 5), [""]);
        assert_eq!(cut_at("abcde", 5), ["abcde"]);
        assert_eq!(cut_at("abcdefghijk", 5), ["abcde", "fghij", "k"]);
        assert_eq!(cut_at("one two three", 8), ["one two ", "three"]);
        assert_eq!(cut_at("a bcdefghi", 6), ["a bcde", "fghi"]);
        assert_eq!(cut_at("abcde fgh", 5), ["abcde ", "fgh"]);
        assert_eq!(cut_at("abcde ", 5), ["abcde "]);
        assert_eq!(cut_at("漢字漢字", 5), ["漢字", "漢字"]);
        assert_eq!(cut_at("漢字", 1), ["漢", "字"]);
        assert_eq!(
            cut_at("e\u{301}e\u{301}e\u{301}", 2),
            ["e\u{301}e\u{301}", "e\u{301}"]
        );
    }

    #[test]
    fn long_output_folds_in_the_middle_and_opens() {
        let mut view = view(&numbered(FOLDS_ABOVE));
        assert_eq!(high(&view, WIDE), FOLDS_ABOVE);
        view.feed("one more\n");
        assert_eq!(high(&view, WIDE), LEFT_AROUND * 2 + 1);
        let shown = view.shown(FOLDS_ABOVE + 1);
        let rows: Vec<_> = (0..shown.len()).map(|at| shown.row(at)).collect();
        assert_eq!(
            rows[LEFT_AROUND - 1..=LEFT_AROUND + 1],
            [Some(39), None, Some(161)]
        );
        assert_eq!(rows.last(), Some(&Some(FOLDS_ABOVE)));

        let at = cell(LEFT_AROUND, 3);
        assert_eq!(click(&mut view, at, 1.0), [Action::Changed]);
        assert!(view.is_open());
        assert_eq!(high(&view, WIDE), FOLDS_ABOVE + 2);
        let shown = view.shown(FOLDS_ABOVE + 1);
        let rows: Vec<_> = (0..shown.len()).filter_map(|at| shown.row(at)).collect();
        assert_eq!(rows, (0..=FOLDS_ABOVE).collect::<Vec<_>>());
        assert_eq!(click(&mut view, at, 2.0), [Action::Changed]);
        assert_eq!(high(&view, WIDE), LEFT_AROUND * 2 + 1);
        assert_eq!(high(&view.without_folding(), WIDE), FOLDS_ABOVE + 1);
    }

    #[test]
    fn a_running_program_shows_its_last_rows() {
        let mut view = view(&numbered(43));
        view.set_running(true);
        assert_eq!(high(&view, WIDE), WHILE_RUNNING + 1);
        assert_eq!(view.shown(43).row(1), Some(31));
        assert_eq!(said_of(31, true, false), "31 lines above");
        assert_eq!(said_of(1, false, false), "1 more line");
        assert_eq!(said_of(1_234_567, false, true), "Fold 1,234,567 lines");
        view.set_running(false);
        assert_eq!(high(&view, WIDE), 43);
        assert_eq!(high(&OutputView::new(), WIDE), 0);
    }

    #[test]
    fn what_is_selected_across_the_fold_is_copied_whole() {
        let printed = numbered(300);
        let mut view = view(&printed);
        does(&mut view, Phase::Down, cell(1, 5), 1.0);
        does(&mut view, Phase::Move, cell(LEFT_AROUND * 2, 6), 1.1);
        let said = view.selected_text();
        assert!(
            said.starts_with("2\nline 3\n") && said.ends_with("\nline 299\nline 3"),
            "{said}"
        );
        assert_eq!(said.lines().count(), 299);
        view.select_all();
        assert_eq!(view.selected_text(), printed.trim_end());
        // The program writes its last line anew, and shorter.
        view.set_text(OutputText::from("one\nlong"));
        view.select_all();
        view.feed("\r\x1b[Kab");
        assert_eq!(view.selected_text(), "one\nab");
        view.feed("\x1b[2J\x1b[H");
        assert_eq!(view.selected_text(), "");
    }

    #[test]
    fn two_clicks_take_a_word_and_three_a_line() {
        let mut view = view("one two_2 three\nnext line");
        let at = cell(0, 5);
        click(&mut view, at, 1.0);
        assert_eq!(view.selected_text(), "");
        click(&mut view, at, 1.2);
        assert_eq!(view.selected_text(), "two_2");
        click(&mut view, at, 1.4);
        assert_eq!(view.selected_text(), "one two_2 three");
        click(&mut view, at, 1.6);
        assert_eq!(view.selected_text(), "");
        click(&mut view, at, 3.0);
        does(&mut view, Phase::Down, at, 3.1);
        does(&mut view, Phase::Move, cell(0, 1), 3.2);
        assert_eq!(view.selected_text(), "one two_2");
        does(&mut view, Phase::Move, cell(1, 1), 3.3);
        assert_eq!(view.selected_text(), "two_2 three\nnext");
    }

    #[test]
    fn links_of_the_program_and_of_the_place_lead_somewhere() {
        let find = |line: &str| -> Vec<Link> {
            let at = line.find("line 3");
            let link = |at| Link {
                range: at..at + 6,
                address: "cell:5:3".to_owned(),
            };
            at.map(link).into_iter().collect()
        };
        let printed =
            "Cell \x1b[32mIn[5], line 3\x1b[0m\n漢 \x1b]8;;https://a.test/\x07here\x1b]8;;\x07 no";
        let mut view = view(printed).with_links(find);
        let goes = |address: &str| vec![Action::Custom(address.to_owned())];
        let click_at = |view: &mut OutputView, row, column, time| {
            let at = cell(row, column);
            click(view, at, time)
        };
        assert_eq!(click_at(&mut view, 0, 12, 1.0), goes("cell:5:3"));
        assert_eq!(click_at(&mut view, 0, 8, 2.0), []);
        assert_eq!(click_at(&mut view, 1, 3, 3.0), goes("https://a.test/"));
        assert_eq!(click_at(&mut view, 1, 2, 4.0), []);
        assert_eq!(click_at(&mut view, 1, 8, 5.0), []);
        // Someone who selects a part of a link doesn't follow it.
        does(&mut view, Phase::Down, cell(0, 12), 6.0);
        does(&mut view, Phase::Move, cell(0, 15), 6.1);
        assert_eq!(does(&mut view, Phase::Up, cell(0, 15), 6.2), []);
        assert_eq!(view.selected_text(), "lin");
        let line = &view.text.lines()[0];
        let links = view.links_in(line);
        let parts: Vec<_> = line
            .parts(0..18, &links)
            .into_iter()
            .map(|part| &line.text[part])
            .collect();
        assert_eq!(parts, ["Cell ", "In[5], ", "line 3"]);
    }

    #[test]
    fn a_place_is_the_nearest_between_two_letters() {
        let text = "a漢e\u{301}b";
        let all = 0..text.len();
        assert_eq!(letter_at(text, all.clone(), -1.0), (None, 0));
        assert_eq!(letter_at(text, all.clone(), 0.2), (Some(0), 0));
        assert_eq!(letter_at(text, all.clone(), 0.8), (Some(0), 1));
        assert_eq!(letter_at(text, all.clone(), 1.9), (Some(1), 1));
        assert_eq!(letter_at(text, all.clone(), 2.1), (Some(1), 4));
        assert_eq!(letter_at(text, all.clone(), 3.8), (Some(4), 7));
        assert_eq!(letter_at(text, all, 99.0), (None, 8));
        assert_eq!(letter_at("", 0..0, 1.0), (None, 0));
    }
}
