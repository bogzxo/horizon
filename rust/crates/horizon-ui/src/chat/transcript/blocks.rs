//! An answer in Markdown, broken into the lines and blocks that are painted.

use std::ops::Range;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_syntax::{Highlighter, SharedHighlightResult, TextEdit};

use super::super::{LINE, behind};
use crate::Theme;
use crate::formulas::{self, Formula, Latex};
use crate::look::{Icon, State, corner, height, line, parts, space, text};
use crate::rich_text::{MarkdownBlock, MarkdownDoc, MdSpan, parse_md_inline};
use crate::theme::Elevation;

const CODE_LINE: f32 = height::BADGE;
/// The narrowest that words are broken to, however far in they stand.
const NARROWEST: f32 = 60.0;

pub(super) struct Fonts {
    pub(super) ui: Font,
    pub(super) bold: Font,
    pub(super) mono: Font,
}

impl Fonts {
    pub(super) fn of(ui: &Font) -> Self {
        Self { ui: ui.clone(), bold: ui.semibold(), mono: Font::mono() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Look {
    Usual,
    Bold,
    Italic,
    Code,
    /// With where it leads to.
    Link(String),
    Formula(Latex),
}

impl Look {
    fn of(span: &MdSpan) -> Self {
        if let Some(latex) = &span.formula {
            return Self::Formula(latex.clone());
        }
        match (&span.link, span.code, span.bold, span.italic) {
            (Some(address), ..) => Self::Link(address.clone()),
            (None, true, ..) => Self::Code,
            (None, _, true, _) => Self::Bold,
            (None, _, _, true) => Self::Italic,
            _ => Self::Usual,
        }
    }

    fn font<'a>(&self, fonts: &'a Fonts, px: f32) -> (&'a Font, f32) {
        match self {
            Self::Usual | Self::Italic | Self::Link(_) | Self::Formula(_) => (&fonts.ui, px),
            Self::Bold => (&fonts.bold, px),
            // Letters of one width look larger than others of the same size.
            Self::Code => (&fonts.mono, px - 1.0),
        }
    }
}

/// Some words of a line that look the same.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Piece {
    text: String,
    x: f32,
    look: Look,
}

/// A line of words. A formula in it can need more room than words do.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Row {
    pieces: Vec<Piece>,
    /// How much room it has above and below a usual line.
    above: f32,
    below: f32,
    /// How wide a formula in it can be before it is made smaller.
    room: f32,
}

impl Row {
    fn of(piece: Piece) -> Self {
        Self { pieces: vec![piece], ..Self::default() }
    }

    fn high(&self) -> f32 {
        LINE + self.above + self.below
    }

    /// Makes room for a formula on the line of the words.
    fn fit(&mut self, formula: &Formula, fonts: &Fonts, px: f32, room: f32) {
        let foot = foot_of(fonts, px);
        self.above = self.above.max((formula.ascent() + room - foot).ceil());
        self.below = self.below.max((formula.descent() + room - (LINE - foot)).ceil());
    }
}

/// How far below the top of a usual line its words stand.
fn foot_of(fonts: &Fonts, px: f32) -> f32 {
    (LINE - fonts.ui.line_height(px)) * 0.5 + fonts.ui.ascent(px)
}

pub(super) type Rows = Vec<Row>;

fn high_of(rows: &Rows) -> f32 {
    rows.iter().map(Row::high).sum()
}

/// Words that may be a title, an entry of a list or a quote.
#[derive(Debug, Default, PartialEq)]
struct Words {
    rows: Rows,
    px: f32,
    indent: f32,
    /// What stands before an entry of a list.
    mark: String,
    is_quote: bool,
    /// It is one formula in a place of its own.
    is_formula: bool,
}

/// A cell of a table.
#[derive(Debug, PartialEq)]
struct Cell {
    says: String,
    /// The same in pieces, if there is a formula in it.
    row: Option<Row>,
}

/// Code with its colors.
#[derive(Debug, Default, PartialEq)]
struct Code {
    language: String,
    lines: Vec<String>,
    colors: SharedHighlightResult,
}

#[derive(Debug, PartialEq)]
enum Kind {
    Words(Words),
    Code(Code),
    /// The rows with how high each of them is, the first of which is the head.
    Table(Vec<(Vec<Cell>, f32)>),
    Rule,
}

/// A part of an answer.
#[derive(Debug, PartialEq)]
pub(super) struct Block {
    kind: Kind,
    /// The room below it, which is smaller between the entries of a list.
    below: f32,
}

/// Breaks spans into lines. A piece of code stays in one, if it fits there at all.
fn rows_of(fonts: &Fonts, spans: &[(Look, &str)], px: f32, wide: f32) -> Rows {
    let mut rows: Rows = vec![Row::default()];
    let mut x = 0.0;
    for (look, said) in spans {
        let mut look = look;
        if let Look::Formula(latex) = look {
            if let Ok(formula) = Formula::within(&fonts.ui, &latex.source, latex.is_display, px, wide) {
                if x > 0.0 && (latex.is_display || x + formula.width() > wide) {
                    rows.push(Row::default());
                    x = 0.0;
                }
                let at = if latex.is_display { ((wide - formula.width()) * 0.5).max(0.0) } else { x };
                if let Some(row) = rows.last_mut() {
                    row.pieces.push(Piece { text: (*said).to_owned(), x: at, look: look.clone() });
                    row.room = wide;
                    row.fit(&formula, fonts, px, if latex.is_display { space::NEAR } else { line::MARK });
                }
                // Nothing stands beside one that has a place of its own.
                x = if latex.is_display { f32::INFINITY } else { x + formula.width() };
                continue;
            }
            // One with an error shows its source.
            look = &Look::Code;
        }
        let (font, px) = look.font(fonts, px);
        let is_whole = *look == Look::Code && font.measure(said, px).x <= wide;
        let words: Vec<&str> = if is_whole { vec![said] } else { said.split_inclusive(' ').collect() };
        // A single word that is wider than a line, such as an address, is cut.
        let cut = |word: &str| {
            let fits = font.measure(word, px).x <= wide;
            if fits { vec![word.to_owned()] } else { parts::wrap(font, word, px, wide) }
        };
        for word in words.into_iter().flat_map(cut) {
            if x > 0.0 && x + font.measure(word.trim_end(), px).x > wide {
                rows.push(Row::default());
                x = 0.0;
            }
            let word = if x == 0.0 { word.trim_start().to_owned() } else { word };
            if word.is_empty() {
                continue;
            }
            let end = x + font.measure(&word, px).x + behind(font, &word, px);
            if let Some(row) = rows.last_mut() {
                match row.pieces.last_mut() {
                    Some(last) if last.look == *look => last.text.push_str(&word),
                    _ => row.pieces.push(Piece { text: word, x, look: look.clone() }),
                }
            }
            x = end;
        }
    }
    rows
}

/// What somebody typed is shown as it is, but for the marks around a piece of code.
pub(super) fn typed_rows(fonts: &Fonts, said: &str, wide: f32) -> Rows {
    let row = |line: &str| {
        let parts: Vec<&str> = line.split('`').collect();
        let has_pairs = parts.len() > 2 && parts.len() % 2 == 1;
        if has_pairs && parts.iter().skip(1).step_by(2).all(|code| !code.trim().is_empty()) {
            let look = |at: usize| if at % 2 == 1 { Look::Code } else { Look::Usual };
            let spans = parts.iter().enumerate().map(|(at, part)| (look(at), *part));
            let spans: Vec<_> = spans.filter(|(_, part)| !part.is_empty()).collect();
            return rows_of(fonts, &spans, text::NAME, wide);
        }
        let plain = |text: String| Row::of(Piece { text, x: 0.0, look: Look::Usual });
        parts::wrap(&fonts.ui, line, text::NAME, wide).into_iter().map(plain).collect()
    };
    said.split('\n').flat_map(row).collect()
}

/// How wide the longest row is.
pub(super) fn width(fonts: &Fonts, rows: &Rows) -> f32 {
    let end = |piece: &Piece| {
        let (font, px) = piece.look.font(fonts, text::NAME);
        piece.x + font.measure(&piece.text, px).x
    };
    rows.iter().filter_map(|row| row.pieces.last()).map(end).fold(0.0, f32::max)
}

fn cell_of(fonts: &Fonts, cell: &str) -> Cell {
    let spans = parse_md_inline(cell);
    let row = spans.iter().any(|span| span.formula.is_some()).then(|| {
        let mut spans: Vec<_> = spans.iter().map(|span| (Look::of(span), span.text.as_str())).collect();
        for (look, _) in &mut spans {
            if let Look::Formula(latex) = look {
                latex.is_display = false;
            }
        }
        rows_of(fonts, &spans, text::SIDE, f32::INFINITY).swap_remove(0)
    });
    Cell { says: spans.into_iter().map(|span| span.text).collect(), row }
}

fn table_row(fonts: &Fonts, cells: &[String]) -> (Vec<Cell>, f32) {
    let cells: Vec<Cell> = cells.iter().map(|cell| cell_of(fonts, cell)).collect();
    let high = cells.iter().filter_map(|cell| cell.row.as_ref()).map(|row| row.high() + space::NEAR);
    let high = high.fold(height::BUTTON, f32::max);
    (cells, high)
}

impl Code {
    /// `before` is what was there of the same code before it grew. All of its lines but the last one are taken over.
    fn new(language: String, code: &str, before: Option<Self>) -> Self {
        let reader = horizon_syntax::Language::from_fence_info(&language).map(Highlighter::new);
        let many = code.lines().count().max(1);
        let Self { mut lines, mut colors, .. } = before.filter(|before| before.language == language).unwrap_or_default();
        let old_end = lines.len().saturating_sub(1);
        let first = old_end.min(many - 1);
        lines.truncate(first);
        lines.extend(code.lines().skip(first).map(|line| line.replace('\t', "    ")));
        if lines.is_empty() {
            lines.push(String::new());
        }
        if let Some(reader) = reader {
            colors = if first == 0 {
                reader.highlight_shared_lines(&lines)
            } else {
                let edit = TextEdit { start_line: first, old_end_line: old_end, new_end_line: many - 1 };
                reader.highlight_shared_incremental(&lines, &colors, edit)
            };
        }
        Self { language, lines, colors }
    }
}

/// How much of a text is finished: whatever comes behind it, that part is broken into the same blocks. It ends with an empty line, an
/// entry of a list, or where a piece of code begins or ends. What may still be the beginning of a formula isn't finished.
fn finished(said: &str) -> usize {
    let is_entry = |line: &str| {
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        let is_numbered = digits > 0 && line[digits..].starts_with(". ");
        // With this sign it may still become the head of a table.
        (is_numbered || ["- ", "* ", "+ "].iter().any(|mark| line.starts_with(mark))) && !line.contains('|')
    };
    let (mut end, mut at, mut in_code) = (0, 0, false);
    let lines: Vec<&str> = said.split_inclusive('\n').take_while(|line| line.ends_with('\n')).collect();
    // A formula goes over so many lines from here on.
    let mut in_formula = 0;
    for (number, line) in lines.iter().enumerate() {
        let from = at;
        at += line.len();
        if in_formula > 0 {
            in_formula -= 1;
            continue;
        }
        if !in_code && line.contains(['$', '\\']) {
            let lines = &lines[number..];
            if formulas::may_go_on(lines) {
                break;
            }
            in_formula = formulas::shown_together(lines) - 1;
            if in_formula > 0 {
                continue;
            }
        }
        let line = line.trim();
        let is_fence = line.starts_with("```");
        if is_fence && in_code || !in_code && (line.is_empty() || is_entry(line)) {
            end = at;
        } else if is_fence {
            end = from;
        }
        in_code ^= is_fence;
    }
    end
}

/// An answer in its blocks. While it grows, those that are finished stay as they are.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Said {
    blocks: Vec<Block>,
    /// How much of the text the finished blocks are, and how many of them there are.
    read: usize,
    done: usize,
    high: f32,
}

impl Said {
    pub(super) fn new(fonts: &Fonts, said: &str, wide: f32) -> Self {
        let mut all = Self::default();
        all.grow(fonts, said, wide);
        all
    }

    /// Takes over a text that begins with the one it has.
    pub(super) fn grow(&mut self, fonts: &Fonts, said: &str, wide: f32) {
        let rest = &said[self.read..];
        let (ready, open) = rest.split_at(finished(rest));
        // What isn't finished is read again. Of a long piece of code only the end is.
        let mut old = self.blocks.split_off(self.done).into_iter();
        let mut before = old.next().and_then(|block| match block.kind {
            Kind::Code(code) => Some(code),
            _ => None,
        });
        for (part, is_ready) in [(ready, true), (open, false)] {
            for block in MarkdownDoc::parse(part).blocks {
                self.blocks.push(Block { kind: kind_of(fonts, block, wide, before.take()), below: space::GAP });
            }
            if is_ready {
                self.done = self.blocks.len();
            }
        }
        self.read += ready.len();
        for at in 0..self.blocks.len() {
            let next = self.blocks.get(at + 1);
            // The last part needs no room below it.
            let below = next.map_or(0.0, |next| if self.blocks[at].is_entry() && next.is_entry() { space::TIGHT } else { space::GAP });
            self.blocks[at].below = below;
        }
        let high = self.blocks.iter().map(|block| block.high() + block.below).sum::<f32>();
        self.high = high.max(LINE);
    }

    /// How high it is. One that has said nothing yet takes a line.
    pub(super) const fn high(&self) -> f32 {
        self.high
    }

    pub(super) fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// The blocks with their numbers and where each of them is.
    pub(super) fn places(&self, area: Rect) -> impl Iterator<Item = (usize, &Block, Rect)> {
        let mut y = area.y;
        self.blocks.iter().enumerate().map(move |(at, block)| {
            let place = Rect::new(area.x, y, area.width, block.high());
            y = place.bottom() + block.below;
            (at, block, place)
        })
    }
}

fn kind_of(fonts: &Fonts, block: MarkdownBlock, wide: f32, before: Option<Code>) -> Kind {
    let words = |said: &str, is_title: bool, px: f32, indent: f32| {
        let spans = parse_md_inline(said);
        let look = |span: &MdSpan| match Look::of(span) {
            Look::Usual if is_title => Look::Bold,
            look => look,
        };
        let spans: Vec<_> = spans.iter().map(|span| (look(span), span.text.as_str())).collect();
        let rows = rows_of(fonts, &spans, px, (wide - indent).max(NARROWEST));
        Words { rows, px, indent, ..Words::default() }
    };
    match block {
        MarkdownBlock::Heading { level, text } => {
            Kind::Words(words(&text, true, if level <= 2 { text::HEAD } else { text::NAME }, 0.0))
        }
        MarkdownBlock::Paragraph(text) => Kind::Words(words(&text, false, text::NAME, 0.0)),
        MarkdownBlock::ListItem { ordered, index, indent, text } => {
            let mark = if ordered { format!("{index}.") } else { "\u{2022}".to_owned() };
            // Numbers take the room of two digits at least, so that the texts from 1 to 99 begin below each other.
            let number = || fonts.ui.measure(&mark, text::NAME).x.max(fonts.ui.measure("00.", text::NAME).x).ceil() + space::NEAR;
            let own = if ordered { number() } else { space::STEP };
            let words = words(&text, false, text::NAME, space::STEP * indent.min(4) as f32 + own);
            Kind::Words(Words { mark, ..words })
        }
        MarkdownBlock::Blockquote(text) => {
            Kind::Words(Words { is_quote: true, ..words(&text, false, text::NAME, space::EDGE) })
        }
        MarkdownBlock::CodeBlock { language, code } => Kind::Code(Code::new(language, &code, before)),
        MarkdownBlock::Table { headers, rows } => {
            Kind::Table(std::iter::once(&headers).chain(&rows).map(|row| table_row(fonts, row)).collect())
        }
        MarkdownBlock::Rule => Kind::Rule,
        MarkdownBlock::Formula(source) => {
            let said = source.clone();
            let spans = [(Look::Formula(Latex { source, is_display: true }), said.as_str())];
            Kind::Words(Words { rows: rows_of(fonts, &spans, text::NAME, wide), px: text::NAME, is_formula: true, ..Words::default() })
        }
    }
}

/// The code in a block of a text, or the LaTeX of a formula, as it is written there.
pub(super) fn code(said: &str, block: usize) -> Option<String> {
    match MarkdownDoc::parse(said).blocks.into_iter().nth(block)? {
        MarkdownBlock::CodeBlock { code, .. } => Some(code),
        MarkdownBlock::Formula(latex) => Some(latex),
        _ => None,
    }
}

impl Block {
    pub(super) const fn is_code(&self) -> bool {
        matches!(self.kind, Kind::Code(_))
    }

    /// Whether [`code`] has something for it.
    pub(super) const fn has_source(&self) -> bool {
        self.is_code() || matches!(&self.kind, Kind::Words(words) if words.is_formula)
    }

    const fn is_entry(&self) -> bool {
        matches!(&self.kind, Kind::Words(words) if !words.mark.is_empty())
    }

    fn high(&self) -> f32 {
        match &self.kind {
            Kind::Words(words) => high_of(&words.rows),
            Kind::Code(Code { lines, .. }) => height::BUTTON + lines.len() as f32 * CODE_LINE + space::INNER,
            Kind::Table(rows) => rows.iter().map(|(_, high)| high).sum(),
            Kind::Rule => space::EDGE,
        }
    }

    /// Where the button is that copies a block of code.
    pub(super) fn copy(area: Rect) -> Rect {
        parts::at_end(&mut Self::head(area), height::BUTTON)
    }

    fn head(area: Rect) -> Rect {
        Rect::new(area.x + space::EDGE, area.y, area.width - space::EDGE - space::TIGHT, height::BUTTON)
    }

    /// The links in it with where each of their rows is. One that is broken into two rows is there twice.
    pub(super) fn links(&self, fonts: &Fonts, area: Rect) -> Vec<(Rect, &str)> {
        let Kind::Words(words) = &self.kind else { return Vec::new() };
        let mut y = area.y;
        let rows = words.rows.iter().map(|row| {
            let top = y + row.above;
            y += row.high();
            (top, row)
        });
        let pieces = rows.flat_map(|(top, row)| row.pieces.iter().map(move |piece| (top, piece)));
        let link = |(top, piece): (f32, &'_ Piece)| match &piece.look {
            Look::Link(_) => {
                let (font, px) = piece.look.font(fonts, words.px);
                let wide = font.measure(&piece.text, px).x;
                Some(Rect::new(area.x + words.indent + piece.x, top, wide, LINE))
            }
            _ => None,
        };
        let places: Vec<_> = pieces.filter_map(link).collect();
        places.into_iter().zip(self.addresses()).collect()
    }

    /// Where the links of it lead to, in the same order.
    pub(super) fn addresses(&self) -> impl Iterator<Item = &str> {
        let rows = match &self.kind {
            Kind::Words(words) => words.rows.as_slice(),
            _ => &[],
        };
        rows.iter().flat_map(|row| &row.pieces).filter_map(|piece| match &piece.look {
            Look::Link(address) => Some(address.as_str()),
            _ => None,
        })
    }

    pub(super) fn paint(&self, c: &mut Canvas, fonts: &Fonts, t: &Theme, (area, seen): (Rect, Rect), copy: State) {
        match &self.kind {
            Kind::Words(words) => {
                if words.is_quote {
                    c.fill_rect(Rect { width: line::MARK, ..area }, t.accent);
                }
                if !words.mark.is_empty() {
                    let place = Rect::new(area.x, area.y, words.indent - space::NEAR, LINE);
                    parts::word_at_end(c, &fonts.ui, place, &words.mark, text::NAME, t.quiet());
                }
                let ink = if words.is_quote { t.quiet() } else { t.ink() };
                paint_rows(c, fonts, t, &words.rows, (Vec2::new(area.x + words.indent, area.y), seen), words.px, ink);
            }
            Kind::Code(Code { language, lines, colors }) => {
                parts::lifted(c, t, area, t.radius(corner::BUTTON), t.field(), Elevation::Flat);
                let mut head = Self::head(area);
                let place = parts::at_end(&mut head, height::BUTTON);
                parts::button(c, &fonts.ui, t, place, parts::Face::icon(Icon::COPY), parts::Variant::Ghost, copy);
                let name = if language.is_empty() { "code" } else { language };
                parts::word(c, &fonts.ui, head, name, text::SMALL, t.quiet());
                let first = Rect::new(area.x + space::EDGE, area.y + height::BUTTON, area.width - space::EDGE * 2.0, CODE_LINE);
                for at in in_sight(first.y, CODE_LINE, lines.len(), seen) {
                    let row = Rect { y: first.y + at as f32 * CODE_LINE, ..first };
                    parts::code(c, &fonts.mono, t, row, &lines[at], colors.line(at).unwrap_or_default(), text::SIDE);
                }
            }
            Kind::Table(rows) => {
                let columns = rows.first().map_or(1, |(head, _)| head.len().max(1));
                let wide = area.width / columns as f32;
                let mut y = area.y;
                for (at, (cells, high)) in rows.iter().enumerate() {
                    let font = if at == 0 { &fonts.bold } else { &fonts.ui };
                    for (column, cell) in cells.iter().take(columns).enumerate() {
                        let place = Rect::new(area.x + column as f32 * wide, y, wide - space::GAP, *high);
                        if let Some(row) = &cell.row {
                            let top = y + (high - row.high()) * 0.5;
                            c.clipped(place, |c| paint_row(c, fonts, t, row, Vec2::new(place.x, top), text::SIDE, t.ink()));
                        } else {
                            parts::word(c, font, place, &cell.says, text::SIDE, t.ink());
                        }
                    }
                    y += high;
                    parts::rule(c, t, area.x, y - line::THIN, area.width);
                }
            }
            Kind::Rule => parts::rule(c, t, area.x, area.y + space::EDGE * 0.5, area.width),
        }
    }
}

/// Those of many rows of one height that are in sight. The first begins at `y`.
pub(super) fn in_sight(y: f32, high: f32, many: usize, seen: Rect) -> Range<usize> {
    let row = |to: f32| ((to - y) / high).max(0.0) as usize;
    let end = (row(seen.bottom()) + 1).min(many);
    row(seen.y).min(end)..end
}

/// Paints as much of some rows as is in sight, with where they begin.
pub(super) fn paint_rows(c: &mut Canvas, fonts: &Fonts, t: &Theme, rows: &Rows, (at, seen): (Vec2, Rect), px: f32, ink: Color) {
    let mut top = at.y;
    for row in rows {
        if top >= seen.bottom() {
            break;
        }
        let end = top + row.high();
        if end > seen.y {
            paint_row(c, fonts, t, row, Vec2::new(at.x, top), px, ink);
        }
        top = end;
    }
}

fn paint_row(c: &mut Canvas, fonts: &Fonts, t: &Theme, row: &Row, at: Vec2, px: f32, ink: Color) {
    // All of them stand on the line of the usual letters.
    let foot = at.y + row.above + foot_of(fonts, px);
    for piece in &row.pieces {
        if let Look::Formula(latex) = &piece.look {
            // It had this size when the line was broken. One that was made smaller for its line is as wide as its room.
            let shown = Formula::within(&fonts.ui, &latex.source, latex.is_display, px, row.room);
            if let Ok(formula) = shown {
                let density = c.density();
                formula.paint(c, Vec2::new((at.x + piece.x).round(), foot.round()), ink, density);
            }
            continue;
        }
        let (font, px) = piece.look.font(fonts, px);
        let ink = match piece.look {
            Look::Code | Look::Link(_) => t.info(),
            Look::Italic => t.quiet(),
            Look::Usual | Look::Bold | Look::Formula(_) => ink,
        };
        let place = Vec2::new((at.x + piece.x).round(), (foot - font.ascent(px)).round());
        c.text(font, &piece.text, place, px, ink);
        if matches!(piece.look, Look::Link(_)) {
            let wide = font.measure(&piece.text, px).x;
            c.fill_rect(Rect::new(place.x, (foot + line::MARK).round(), wide, line::THIN), ink);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fonts() -> Fonts {
        Fonts::of(&Font::ui())
    }

    fn said(rows: &Rows) -> Vec<String> {
        let row = |row: &Row| row.pieces.iter().map(|piece| piece.text.as_str()).collect::<String>();
        rows.iter().map(|pieces| row(pieces).trim_end().to_owned()).collect()
    }

    #[test]
    fn what_was_typed_is_shown_as_it_is_and_code_as_code() {
        let looks = |typed: &str| -> Vec<(String, bool)> {
            let rows = typed_rows(&fonts(), typed, 2000.0);
            rows.into_iter().flat_map(|row| row.pieces).map(|piece| (piece.text, piece.look == Look::Code)).collect()
        };
        let expected = [("Rename ", false), ("a", true), (" to ", false), ("b", true), (".", false)];
        assert_eq!(looks("Rename `a` to `b`."), expected.map(|(said, is_code)| (said.to_owned(), is_code)));
        for plain in ["# a list", "```rust", "a ` alone", "two `` and two ``"] {
            assert_eq!(looks(plain), [(plain.to_owned(), false)]);
        }
        assert_eq!(typed_rows(&fonts(), "one\n\ntwo", 2000.0).len(), 3, "an empty line stays one");
    }

    #[test]
    fn lines_break_between_words_and_code_stays_whole() {
        let fonts = fonts();
        let spans = [(Look::Usual, "The speed comes from "), (Look::Code, "this.sprint_speed now"), (Look::Usual, " and wins.")];
        // As wide as the code and not wide enough for another word beside it.
        let before = fonts.ui.measure("The speed comes from", text::NAME).x;
        let wide = before.max(fonts.mono.measure("this.sprint_speed now", text::NAME).x) + 8.0;
        let rows = rows_of(&fonts, &spans, text::NAME, wide);
        assert_eq!(said(&rows), ["The speed comes from", "this.sprint_speed now", "and wins."]);
        assert!(rows[1].pieces[0].look == Look::Code && rows.iter().all(|row| row.pieces[0].x == 0.0));
        // The space between two that look different is as wide as any other.
        let rows = rows_of(&fonts, &spans, text::NAME, 2000.0);
        assert!(rows.len() == 1 && rows[0].pieces[1].x > before + 2.0 && rows[0].pieces[2].text == " and wins.");
        // An address without a space is cut and nothing of it is lost.
        let long = "https://example.org/a/very/long/address/that/has/no/space/in/it";
        let rows = rows_of(&fonts, &[(Look::Usual, long)], text::NAME, 120.0);
        assert!(rows.len() > 2 && said(&rows).concat() == long);
    }

    #[test]
    fn code_has_the_colors_of_its_language_and_is_copied_as_it_is() {
        let text = "Look:\n\n```hidl\nlet\ta = 1;\n```\n\n```rs\nfn a() {}\n```\n\n```\nplain\n```\n\n```hor,ignore\nonce { }";
        let said = Said::new(&fonts(), text, 600.0);
        let colored = said.blocks().iter().filter_map(|block| match &block.kind {
            Kind::Code(code) => Some(code.colors.line(0).is_some_and(|spans| !spans.is_empty())),
            _ => None,
        });
        assert_eq!(colored.collect::<Vec<_>>(), [true, true, false, true]);
        assert_eq!(code(text, 1).as_deref(), Some("let\ta = 1;"));
        assert_eq!(code(text, 0), None);
    }

    #[test]
    fn the_number_of_an_entry_is_shown_whole() {
        let fonts = fonts();
        let said = Said::new(&fonts, "1. One.\n2. Two.\n10. Ten.\n1000. Many.\n- A point.", 600.0);
        let entries: Vec<_> = said.blocks().iter().filter_map(|block| match &block.kind {
            Kind::Words(words) if !words.mark.is_empty() => Some((words.mark.as_str(), words.indent)),
            _ => None,
        }).collect();
        assert_eq!(entries.iter().map(|(mark, _)| *mark).collect::<Vec<_>>(), ["1.", "2.", "10.", "1000.", "\u{2022}"]);
        for (mark, indent) in &entries {
            assert_eq!(parts::fit(&fonts.ui, mark, text::NAME, indent - space::NEAR), *mark, "{mark} has {indent} px");
        }
        assert!(entries[0].1 == entries[2].1, "the texts of one list begin below each other: {entries:?}");
    }

    #[test]
    fn an_answer_is_as_high_as_its_parts() {
        let all = |said: &str| Said::new(&fonts(), said, 600.0).high();
        assert_eq!(all("One line."), LINE);
        assert_eq!(all("One.\n\nTwo."), LINE * 2.0 + space::GAP);
        assert_eq!(all("- One.\n- Two.\n\nThree."), LINE * 3.0 + space::TIGHT + space::GAP);
        assert_eq!(all(""), LINE, "one that has said nothing yet takes a line");
    }

    #[test]
    fn a_link_knows_where_it_is_and_where_it_leads() {
        let said = Said::new(&fonts(), "Read [the guide](https://example.com/guide) first.", 600.0);
        let links = said.blocks()[0].links(&fonts(), Rect::new(10.0, 20.0, 600.0, LINE));
        let [(place, address)] = links[..] else { panic!("there is one link") };
        assert_eq!(address, "https://example.com/guide");
        assert!(place.x > 40.0 && place.y == 20.0 && place.width > 30.0);
    }

    /// Everything that a block can be, with what turns one into another while it is written.
    const ALL: &str = "The gate **opens** now.\nIt was\nshut.\n\n# What I did\n- one | two\n- three\n1. four\n2. five\nand on\n> a quote\n> goes on\n\n\
        a | b\n---|---\n1 | 2\n3 | 4\nThen:\n```hidl\nscript Gate {\n\t// a note\n\n    let text a = \"``\";\n}\n```\nAnd\n```rs\n/* open\nlet a = 1;\n*/ fn b() {}\n```\n***\nA $\\frac{a}{b}$ and\n$$\nx = 1\n\n- y\n$$\nIt costs $5.\n\n- $a +\nb$ it is\n\nc | d\n---|---\n$z^2$ | 4\n\nDone.";

    #[test]
    fn an_answer_that_grows_is_the_same_as_one_that_came_at_once() {
        let fonts = fonts();
        for step in [1, 7, 40] {
            let mut grown = Said::default();
            for end in (0..=ALL.len()).step_by(step).chain([ALL.len()]) {
                grown.grow(&fonts, &ALL[..end], 300.0);
                let once = Said::new(&fonts, &ALL[..end], 300.0);
                assert_eq!(grown.blocks, once.blocks, "after {end} bytes in steps of {step}");
                assert_eq!(grown.high, once.high);
            }
        }
    }

    #[test]
    fn a_formula_stands_on_the_line_and_takes_the_room_it_needs() {
        let fonts = fonts();
        let said = Said::new(&fonts, r"With $x$ it is $\dfrac{a}{b}$ now, for $5 each.", 600.0);
        let [Block { kind: Kind::Words(words), .. }] = said.blocks() else { panic!("one paragraph") };
        let looks: Vec<_> = words.rows[0].pieces.iter().map(|piece| (piece.text.as_str(), matches!(piece.look, Look::Formula(_)))).collect();
        assert_eq!(looks, [("With ", false), ("$x$", true), (" it is ", false), (r"$\dfrac{a}{b}$", true), (" now, for $5 each.", false)]);
        assert!(words.rows.len() == 1 && said.high() > LINE + 4.0, "{}", said.high());
        assert_eq!(Said::new(&fonts, "With $x$ in it.", 600.0).high(), LINE, "a letter needs no more room than words");

        // One in a place of its own is in the middle, and its LaTeX can be copied.
        let text = "Then\n\n$$\\sum_{i=1}^n i$$";
        let said = Said::new(&fonts, text, 600.0);
        let Kind::Words(words) = &said.blocks()[1].kind else { panic!("a formula") };
        assert!(words.rows[0].pieces[0].x > 200.0 && said.blocks()[1].has_source() && !said.blocks()[1].is_code());
        assert_eq!(code(text, 1).as_deref(), Some("\\sum_{i=1}^n i"));

        // One with an error shows its source.
        let said = Said::new(&fonts, r"See $\frac{a$ here.", 600.0);
        let Kind::Words(words) = &said.blocks()[0].kind else { panic!("words") };
        let shown = words.rows[0].pieces.iter().find(|piece| piece.look == Look::Code).expect("the source");
        assert!(shown.text.contains(r"\frac{a"), "{}", shown.text);
    }

    #[test]
    fn only_the_end_of_an_answer_is_read_again() {
        let long = "A sentence.\n\n".repeat(200) + "- an entry\n- another\n\nLook:\n```rs\nlet a = 1;\n";
        let said = Said::new(&fonts(), &long, 600.0);
        assert!(long[said.read..].starts_with("```rs"), "{}", &long[said.read..]);
        assert_eq!(said.done, said.blocks.len() - 1);
        // What could still become something else is not finished.
        for (text, rest) in [("one\ntwo", "one\ntwo"), ("- a | b\n", "- a | b\n"), ("> a\n", "> a\n"), ("- a", "- a"), ("a\n\nb", "b"), ("```\na\n```\n", ""), ("$$\na\n\n", "$$\na\n\n"), ("$$\na\n\n$$\n\nb", "b"), ("- $a\n", "- $a\n"), ("- $5\n\nb", "b")] {
            assert_eq!(&text[finished(text)..], rest);
        }
    }

    #[test]
    fn only_the_rows_in_sight_are_painted() {
        let seen = Rect::new(0.0, 100.0, 600.0, 50.0);
        assert_eq!(in_sight(0.0, 10.0, 1000, seen), 10..16);
        assert_eq!(in_sight(120.0, 10.0, 1000, seen), 0..4);
        assert_eq!(in_sight(0.0, 10.0, 12, seen), 10..12);
        assert_eq!(in_sight(0.0, 10.0, 3, seen), 3..3);
    }
}
