//! Text of a program with the colors and links it printed, for a [`LogView`].

use std::ops::Range;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_terminal::output::{OutputLine, OutputText, Span};
use horizon_terminal::problems::links::TerminalLink;

use super::{Kept, Lead, LogLine, LogView};
use crate::Theme;
use crate::look::text;
use crate::terminal_widget::{
    CellMetrics, Face, TermAttrs, TermStyle, TerminalPalette, UnderlineKind, convert_style, style_colors,
};
use crate::theme::{READABLE_CONTRAST, ensure_contrast};

/// Finds links in a line. Their columns are in characters.
pub(super) type Finder = Box<dyn Fn(&str) -> Vec<TerminalLink>>;

impl LogLine {
    /// A line of what a program printed.
    fn printed(line: &OutputLine, text: &OutputText) -> Self {
        let mut leads: Vec<(Range<usize>, String)> = Vec::new();
        for span in &line.spans {
            let Some(address) = text.link(&span.style) else { continue };
            match leads.last_mut() {
                // One link can have several colors.
                Some((range, last)) if range.end == span.range.start && last == address => range.end = span.range.end,
                _ => leads.push((span.range.clone(), address.to_owned())),
            }
        }
        Self { says: line.text.clone(), styles: line.spans.clone(), leads, ..Self::default() }
    }
}

impl LogView {
    /// Shows what a program printed, with its colors and its links. Only the lines that changed since the last time are worked on, so
    /// it can be called with each part that comes. A progress bar that writes over its line needs nothing else.
    pub fn show_output(&mut self, text: &OutputText) {
        let lines = text.lines();
        let is_same = |(kept, line): &(&Kept, &OutputLine)| kept.line.says == line.text && kept.line.styles == line.spans;
        let same = self.lines.iter().zip(lines).take_while(is_same).count();
        if same == self.lines.len() && same == lines.len() {
            return;
        }
        self.cut_to(same);
        for line in &lines[same..] {
            self.push(LogLine::printed(line, text));
        }
    }

    /// Takes the lines from this one on away.
    fn cut_to(&mut self, many: usize) {
        if many >= self.lines.len() {
            return;
        }
        self.lines.truncate(many);
        self.over_link = None;
        self.changes += 1;
        if self.anchor.max(self.caret).line >= self.first + many as u64 {
            self.unmark();
        }
    }

    /// The links in a line that show without the pointer on them: those the program printed, and those of the finder.
    pub(super) fn leads_in(&self, number: u64) -> Vec<Lead> {
        let Some(kept) = self.kept(number) else { return Vec::new() };
        let says = &kept.line.says;
        let printed = kept.line.leads.iter().map(|(bytes, address)| {
            let column = |byte| says.get(..byte).map_or(0, |before: &str| before.chars().count());
            let link = TerminalLink {
                target: address.clone(),
                from: column(bytes.start),
                to: column(bytes.end),
                file: None,
                line: 0,
                column: 0,
            };
            Lead { line: number, bytes: bytes.clone(), link }
        });
        let mut leads: Vec<Lead> = printed.collect();
        for link in self.finder.iter().flat_map(|find| find(says)) {
            let bytes = bytes_of(says, &link);
            if !bytes.is_empty() && leads.iter().all(|lead| lead.bytes.end <= bytes.start || bytes.end <= lead.bytes.start) {
                leads.push(Lead { line: number, bytes, link });
            }
        }
        leads
    }

    /// Draws the grounds of a row that has colors, below what is selected.
    pub(super) fn paint_grounds(
        &self,
        canvas: &mut Canvas,
        palette: &TerminalPalette,
        kept: &Kept,
        row: &Range<usize>,
        place: Rect,
        x_of: &dyn Fn(usize) -> f32,
    ) {
        for span in in_row(&kept.line.styles, row) {
            let style = convert_style(&span.style);
            // What shows through is the page, so only a ground that was asked for is drawn.
            if style.bg != TermStyle::default().bg || style.has(TermAttrs::INVERSE) {
                let (left, right) = (x_of(span.range.start.max(row.start)), x_of(span.range.end.min(row.end)));
                let (_, ground) = style_colors(&style, palette, false);
                canvas.fill_rect(Rect::new(left, place.y, right - left, place.height), ground);
            }
        }
    }

    /// Draws the text of a row in its colors. `y` is the top of the text.
    pub(super) fn paint_printed(
        &self,
        canvas: &mut Canvas,
        t: &Theme,
        palette: &TerminalPalette,
        number: u64,
        row: &Range<usize>,
        y: f32,
        x_of: &dyn Fn(usize) -> f32,
    ) {
        let Some(kept) = self.kept(number) else { return };
        let (line, px) = (&kept.line, text::SIDE);
        let leads = self.leads_in(number);
        let cell = CellMetrics::of(&self.font, px, 1.0);
        let slanted = self.font.slanted();
        for part in parts(&line.styles, &leads, row) {
            let style = line.styles.iter().find(|span| span.range.contains(&part.start)).map(|span| span.style);
            let style = convert_style(&style.unwrap_or_default());
            let mut face = Face::of(&style, palette, false, true);
            if face.hidden {
                continue;
            }
            if leads.iter().any(|lead| lead.bytes.contains(&part.start)) {
                face.ink = t.link();
                (face.underline, face.underline_color) = (UnderlineKind::Single, face.ink);
            } else if style == TermStyle::default() {
                face.ink = line.ink.map_or_else(|| t.ink(), |ink| t.ink_by(ink));
            } else if !style.has(TermAttrs::DIM) {
                let (_, ground) = style_colors(&style, palette, false);
                face.ink = ensure_contrast(face.ink, ground, READABLE_CONTRAST);
            }
            let (left, right) = (x_of(part.start), x_of(part.end));
            let says = line.says.get(part).unwrap_or_default();
            if !says.trim().is_empty() {
                let font = if face.italic { &slanted } else { &self.font };
                canvas.text(font, says, Vec2::new(left, y), px, face.ink);
                if face.bold {
                    // The font for code has one weight, so bold is drawn twice, a stem's width apart.
                    canvas.text(font, says, Vec2::new(left + (px / 24.0).clamp(0.5, 1.5), y), px, face.ink);
                }
            }
            face.lines(canvas, &cell, left, right, y);
        }
    }
}

/// The part of a line that a link covers, in bytes.
pub(super) fn bytes_of(says: &str, link: &TerminalLink) -> Range<usize> {
    let byte = |column| says.char_indices().nth(column).map_or(says.len(), |(byte, _)| byte);
    byte(link.from)..byte(link.to)
}

fn in_row<'a>(styles: &'a [Span], row: &Range<usize>) -> impl Iterator<Item = &'a Span> {
    let (start, end) = (row.start, row.end);
    let first = styles.partition_point(|span| span.range.end <= start);
    styles[first..].iter().take_while(move |span| span.range.start < end)
}

/// A row in parts, each of which has one style and is a link or isn't.
fn parts(styles: &[Span], leads: &[Lead], row: &Range<usize>) -> Vec<Range<usize>> {
    let ranges = in_row(styles, row).map(|span| &span.range).chain(leads.iter().map(|lead| &lead.bytes));
    let mut cuts: Vec<usize> = ranges
        .flat_map(|range| [range.start, range.end])
        .filter(|at| row.contains(at))
        .chain([row.start, row.end])
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2).map(|pair| pair[0]..pair[1]).collect()
}
