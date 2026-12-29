//! What a program printed, as lines with their colors, for a place that isn't a terminal: the output of a build, of a test
//! or of a cell in a notebook.
//!
//! There is no grid, because such a place has no number of columns, so a line is as long as it was written. What programs do
//! to show how far they are works all the same. A carriage return writes over a line, and the cursor can go up to the lines
//! above. What only makes sense on a whole screen is left out.

use std::ops::Range;

use crate::{CellStyle, VtParams};

/// As far as a program can move the cursor over lines and columns that don't exist yet.
const FARTHEST: usize = 1000;
/// An escape sequence that is longer than this isn't one.
const LONGEST_SEQUENCE: usize = 1 << 16;
const TAB: usize = 8;

/// Lines of text with their colors. [`OutputText::feed`] adds what a program printed, cut up in any way.
#[derive(Clone, Debug)]
pub struct OutputText {
    /// One at least, the one that is written next.
    lines: Vec<OutputLine>,
    row: usize,
    /// In characters.
    column: usize,
    style: CellStyle,
    /// The addresses that [`CellStyle::link`] counts, the first of which is none.
    links: Vec<String>,
    /// An escape sequence whose end hasn't come yet.
    partial: String,
    revision: u64,
}

/// A line of [`OutputText`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutputLine {
    pub text: String,
    /// What isn't plain text in it, from left to right.
    pub spans: Vec<Span>,
    /// How many characters it has.
    length: usize,
}

/// A part of a line with a style of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    /// In bytes of the text.
    pub range: Range<usize>,
    pub style: CellStyle,
}

impl Default for OutputText {
    fn default() -> Self {
        Self::new()
    }
}

impl From<&str> for OutputText {
    fn from(printed: &str) -> Self {
        let mut text = Self::new();
        text.feed(printed);
        text
    }
}

impl OutputText {
    #[must_use]
    pub fn new() -> Self {
        Self {
            lines: vec![OutputLine::default()],
            row: 0,
            column: 0,
            style: CellStyle::default(),
            links: vec![String::new()],
            partial: String::new(),
            revision: 0,
        }
    }

    /// The lines. A line break at the end begins no further one.
    #[must_use]
    pub fn lines(&self) -> &[OutputLine] {
        match self.lines.split_last() {
            Some((last, before)) if last.text.is_empty() => before,
            _ => &self.lines,
        }
    }

    /// Goes up with everything that is printed.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The address that a part of a line leads to.
    #[must_use]
    pub fn link(&self, style: &CellStyle) -> Option<&str> {
        self.links
            .get(usize::from(style.link))
            .map(String::as_str)
            .filter(|address| !address.is_empty())
    }

    /// The text without its colors.
    #[must_use]
    pub fn plain(&self) -> String {
        self.lines()
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Adds what a program printed.
    pub fn feed(&mut self, printed: &str) {
        if printed.is_empty() {
            return;
        }
        self.revision += 1;
        let joined;
        let mut rest = if self.partial.is_empty() {
            printed
        } else {
            joined = std::mem::take(&mut self.partial) + printed;
            &joined
        };
        while !rest.is_empty() {
            let plain = rest.find(char::is_control).unwrap_or(rest.len());
            if plain > 0 {
                self.write(&rest[..plain]);
                rest = &rest[plain..];
                continue;
            }
            let Some(length) = sequence_length(rest) else {
                if rest.len() < LONGEST_SEQUENCE {
                    self.partial = rest.to_owned();
                }
                return;
            };
            let (sequence, behind) = rest.split_at(length);
            self.control(sequence);
            rest = behind;
        }
    }

    /// Writes characters where the cursor is, over the ones that are there.
    fn write(&mut self, text: &str) {
        let line = &mut self.lines[self.row];
        let count = text.chars().count();
        if self.column == line.length {
            line.push(text, count, self.style);
        } else {
            let mut cells = line.cells();
            let end = self.column + count;
            if cells.len() < end {
                cells.resize(end, (' ', CellStyle::default()));
            }
            for (cell, letter) in cells[self.column..end].iter_mut().zip(text.chars()) {
                *cell = (letter, self.style);
            }
            *line = OutputLine::of(&cells);
        }
        self.column += count;
    }

    /// Goes to a line, which is made if it doesn't exist.
    fn go_to(&mut self, row: usize) {
        self.row = row;
        if self.lines.len() <= row {
            self.lines.resize_with(row + 1, OutputLine::default);
        }
    }

    fn control(&mut self, sequence: &str) {
        match sequence.as_bytes() {
            b"\n" => {
                self.column = 0;
                self.go_to(self.row + 1);
            }
            b"\r" => self.column = 0,
            b"\x08" => self.column = self.column.saturating_sub(1),
            b"\t" => self.write(&" ".repeat(TAB - self.column % TAB)),
            [0x1b, b'[', params @ .., last] => {
                if let Ok(params) = std::str::from_utf8(params) {
                    self.control_sequence(params, *last);
                }
            }
            [0x1b, b']', ..] => {
                // `8;` with settings nobody needs, then the address. An empty one ends the link.
                let said = sequence[2..].trim_end_matches(['\x07', '\\', '\x1b']);
                if let Some((_, address)) = said
                    .strip_prefix("8;")
                    .and_then(|said| said.split_once(';'))
                {
                    self.style.link = self.link_number(address);
                }
            }
            _ => {}
        }
    }

    fn link_number(&mut self, address: &str) -> u16 {
        let known = self.links.iter().position(|link| link == address);
        let number = known.unwrap_or_else(|| {
            self.links.push(address.to_owned());
            self.links.len() - 1
        });
        u16::try_from(number).unwrap_or(0)
    }

    fn control_sequence(&mut self, said: &str, last: u8) {
        let mut params = VtParams::default();
        for part in said.split(';') {
            for (at, number) in part.split(':').enumerate() {
                params.push(number.parse().unwrap_or(0), at > 0);
            }
        }
        // How far, or how often: 1 unless something else is said.
        let count = usize::from(params.at(0, 1)).min(FARTHEST);
        match last {
            b'm' if !said.starts_with(['<', '=', '>', '?']) => self.style.set_graphics(&params),
            b'A' => self.row = self.row.saturating_sub(count),
            b'B' => self.go_to(self.row + count),
            b'C' => self.column += count,
            b'D' => self.column = self.column.saturating_sub(count),
            b'E' => {
                self.column = 0;
                self.go_to(self.row + count);
            }
            b'F' => (self.row, self.column) = (self.row.saturating_sub(count), 0),
            b'G' => self.column = usize::from(params.at(0, 1)) - 1,
            b'K' => {
                let mut cells = self.lines[self.row].cells();
                let here = self.column.min(cells.len());
                match params.get(0) {
                    0 => cells.truncate(here),
                    1 => cells[..here].fill((' ', CellStyle::default())),
                    _ => cells.clear(),
                }
                self.lines[self.row] = OutputLine::of(&cells);
            }
            b'J' if params.get(0) == 0 => {
                let mut cells = self.lines[self.row].cells();
                cells.truncate(self.column);
                self.lines[self.row] = OutputLine::of(&cells);
                self.lines.truncate(self.row + 1);
            }
            // The whole screen is wiped, so what was on it is over.
            b'J' if params.get(0) >= 2 => {
                (self.row, self.column) = (0, 0);
                self.lines = vec![OutputLine::default()];
            }
            _ => {}
        }
    }
}

impl OutputLine {
    fn push(&mut self, text: &str, count: usize, style: CellStyle) {
        let from = self.text.len();
        self.text.push_str(text);
        self.length += count;
        if style == CellStyle::default() {
            return;
        }
        let range = from..self.text.len();
        match self.spans.last_mut() {
            Some(last) if last.range.end == from && last.style == style => {
                last.range.end = range.end
            }
            _ => self.spans.push(Span { range, style }),
        }
    }

    fn cells(&self) -> Vec<(char, CellStyle)> {
        let mut spans = self.spans.iter().peekable();
        let letters = self.text.char_indices();
        letters
            .map(|(at, letter)| {
                while spans.next_if(|span| span.range.end <= at).is_some() {}
                let style = spans
                    .peek()
                    .filter(|span| span.range.contains(&at))
                    .map(|span| span.style);
                (letter, style.unwrap_or_default())
            })
            .collect()
    }

    fn of(cells: &[(char, CellStyle)]) -> Self {
        let mut line = Self::default();
        for (letter, style) in cells {
            line.push(letter.encode_utf8(&mut [0; 4]), 1, *style);
        }
        line
    }
}

/// How long the control character or the escape sequence is that `text` begins with. `None` if its end hasn't come yet.
fn sequence_length(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&0x1b) {
        return text.chars().next().map(char::len_utf8);
    }
    let is_in = |byte: &u8, from: u8, to: u8| (from..=to).contains(byte);
    match bytes.get(1)? {
        b'[' => {
            let end = bytes[2..]
                .iter()
                .position(|byte| !is_in(byte, 0x20, 0x3f))?
                + 2;
            // Something that doesn't belong there ends it, and is read by itself.
            Some(if is_in(&bytes[end], 0x40, 0x7e) {
                end + 1
            } else {
                end
            })
        }
        b']' | b'P' | b'X' | b'^' | b'_' => {
            let end = bytes[2..]
                .iter()
                // What says a title or an address is in one line, so a program that never ends it loses that line only.
                .position(|byte| matches!(byte, 0x07 | 0x1b) || bytes[1] == b']' && matches!(byte, b'\n' | b'\r'))?
                + 2;
            match bytes[end] {
                0x07 => Some(end + 1),
                _ if *bytes.get(end + 1)? == b'\\' => Some(end + 2),
                _ => Some(end),
            }
        }
        byte if is_in(byte, 0x20, 0x2f) => {
            let end = bytes[1..]
                .iter()
                .position(|byte| !is_in(byte, 0x20, 0x2f))?
                + 1;
            Some(if bytes[end].is_ascii() { end + 1 } else { end })
        }
        byte if byte.is_ascii() && !byte.is_ascii_control() => Some(2),
        _ => Some(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Attributes, TerminalColor};

    fn plain(printed: &str) -> String {
        OutputText::from(printed).plain()
    }

    /// The parts of a line with the number of their color.
    fn colors(line: &OutputLine) -> Vec<(&str, u8)> {
        line.spans
            .iter()
            .map(|span| {
                (
                    &line.text[span.range.clone()],
                    span.style.foreground.index(),
                )
            })
            .collect()
    }

    #[test]
    fn colors_go_on_over_lines_until_they_end() {
        let text = OutputText::from("a \x1b[31mred\nstill \x1b[1;32mgreen\x1b[0m plain");
        let [first, second] = text.lines() else {
            panic!("two lines")
        };
        assert_eq!(
            (first.text.as_str(), colors(first)),
            ("a red", vec![("red", 1)])
        );
        assert_eq!(
            (second.text.as_str(), colors(second)),
            ("still green plain", vec![("still ", 1), ("green", 2)])
        );
        assert!(second.spans[1].style.has(Attributes::BOLD));
        let text = OutputText::from("\x1b[38;5;208mx\x1b[38;2;1;2;3my\x1b[48:2::9:8:7mz");
        let styles: Vec<_> = text.lines()[0]
            .spans
            .iter()
            .map(|span| span.style)
            .collect();
        assert_eq!(styles[0].foreground, TerminalColor::indexed(208));
        assert_eq!(styles[1].foreground, TerminalColor::rgb(1, 2, 3));
        assert_eq!(styles[2].background, TerminalColor::rgb(9, 8, 7));
    }

    #[test]
    fn progress_is_written_over_itself() {
        assert_eq!(plain("  0%\r 50%\r100%\ndone\n"), "100%\ndone");
        assert_eq!(plain("a long line\rshort\x1b[K"), "short");
        assert_eq!(plain("a long line\rshort"), "shortg line");
        assert_eq!(plain("one\r\ntwo\r\n"), "one\ntwo");
        assert_eq!(plain("ab\x08c"), "ac");
        // Two bars below each other, as tqdm and rich do it.
        assert_eq!(plain("A 0%\nB 0%\n\x1b[2AA 9%\nB 5%\n"), "A 9%\nB 5%");
        assert_eq!(plain("a\nb\nc\x1b[2F\x1b[Jz"), "z");
        assert_eq!(plain("before\x1b[2J\x1b[Hafter"), "after");
    }

    #[test]
    fn a_color_in_the_middle_of_a_line_is_replaced_there_only() {
        let text = OutputText::from("\x1b[31mabcdef\r\x1b[2C\x1b[32mXY");
        assert_eq!(colors(&text.lines()[0]), [("ab", 1), ("XY", 2), ("ef", 1)]);
        let text = OutputText::from("ab\x1b[5Gé\x1b[2D\x1b[34mx");
        assert_eq!(
            (text.plain().as_str(), colors(&text.lines()[0])),
            ("ab xé", vec![("x", 4)])
        );
    }

    #[test]
    fn a_sequence_that_was_cut_anywhere_is_read_whole() {
        let printed = "a\x1b[1;31mb\x1b]8;;https://a.test/\x1b\\c\x1b]8;;\x07d\x1b(Be\x1b[0m\tf\r\ng\x1b[?25l";
        let whole = OutputText::from(printed);
        assert_eq!(whole.plain(), "abcde   f\ng");
        for cut in (0..=printed.len()).filter(|&cut| printed.is_char_boundary(cut)) {
            let mut text = OutputText::from(&printed[..cut]);
            text.feed(&printed[cut..]);
            assert_eq!(text.lines(), whole.lines(), "cut at {cut}");
        }
        let link = |letter: &str| {
            let line = &whole.lines()[0];
            let at = line.text.find(letter).unwrap();
            whole.link(
                &line
                    .spans
                    .iter()
                    .find(|span| span.range.contains(&at))
                    .unwrap()
                    .style,
            )
        };
        assert_eq!(
            (link("b"), link("c"), link("d")),
            (None, Some("https://a.test/"), None)
        );
    }

    #[test]
    fn nonsense_neither_hangs_nor_grows() {
        for odd in [
            "\x1b",
            "\x1b[",
            "\x1b[999999999999A",
            "\x1b[1\x1b[2",
            "\x1b]8",
            "\x1b]0;a title",
            "\x1b[é",
            "\x1bé",
            "\x1b é",
            "\u{9b}31m",
        ] {
            let mut text = OutputText::from(odd);
            text.feed("\nx");
            assert!(
                text.lines().len() < 4 && text.plain().ends_with('x'),
                "{odd:?} is {:?}",
                text.plain()
            );
        }
        assert!(OutputText::from("\x1b[60000B\x1b[60000Cx").lines().len() <= FARTHEST + 1);
        let mut text = OutputText::from("\x1b]0;");
        for _ in 0..200 {
            text.feed(&"y".repeat(1000));
        }
        assert!(text.partial.len() < LONGEST_SEQUENCE);
        assert_eq!(OutputText::new().lines(), []);
    }
}
