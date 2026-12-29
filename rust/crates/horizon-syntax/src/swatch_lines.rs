//! The colours written in a text that is being edited. An edit costs the lines it changed, not the whole text.

use crate::behind::Behind;
use crate::css_colors::read_css_line;
use crate::hidl::{HidlSwatch, read_hidl_line, read_shader_line};
use crate::{Language, TextEdit};

/// How a language writes colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwatchNotation {
    /// `vec(r, g, b)`.
    Hidl,
    /// `float4(r, g, b, a)` and the like in WGSL and Slang.
    Shader,
    /// `#rrggbb`, names and functions in CSS, SCSS and Less.
    Css,
}

impl SwatchNotation {
    /// `None` for a language whose colours aren't looked for.
    #[must_use]
    pub const fn of(language: Language) -> Option<Self> {
        match language {
            Language::Hidl => Some(Self::Hidl),
            Language::Wgsl | Language::Slang => Some(Self::Shader),
            Language::Css => Some(Self::Css),
            _ => None,
        }
    }
}

/// What is open where a line begins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Open {
    /// How many comments are open in each other.
    pub(crate) comments: u16,
    /// Whether a value may stand here in a style sheet, so that a selector's or a property's name is no colour.
    pub(crate) value: bool,
    /// How many of the last colours are in a statement of a style sheet that isn't finished. A `{` makes a selector of it,
    /// which has none.
    pub(crate) unsure: usize,
}

/// The colours of a text, in its order.
#[derive(Clone, Debug)]
pub struct SwatchLines {
    notation: SwatchNotation,
    /// What is open where each line begins and at the end, `None` where that was never read.
    starts: Vec<Option<Open>>,
    found: Vec<HidlSwatch>,
    behind: Behind,
}

impl SwatchLines {
    /// For a text of `lines` lines, none of which is read yet.
    #[must_use]
    pub fn new(notation: SwatchNotation, lines: usize) -> Self {
        let mut starts = vec![None; lines + 1];
        starts[0] = Some(Open::default());
        let mut behind = Behind::default();
        if lines > 0 {
            behind.add(0);
        }
        Self { notation, starts, found: Vec::new(), behind }
    }

    #[must_use]
    pub const fn notation(&self) -> SwatchNotation {
        self.notation
    }

    #[must_use]
    pub fn line_count(&self) -> usize {
        self.starts.len() - 1
    }

    #[must_use]
    pub fn found(&self) -> &[HidlSwatch] {
        &self.found
    }

    /// Whether lines still have to be read.
    #[must_use]
    pub fn is_behind(&self) -> bool {
        self.behind.first().is_some()
    }

    /// Moves the colours along with an edit that left `lines` lines. The lines it changed are read next. `false` when the edit
    /// isn't one of this text.
    pub fn follow(&mut self, edit: TextEdit, lines: usize) -> bool {
        let TextEdit { start_line: start, old_end_line, new_end_line } = edit;
        let known = self.line_count();
        if start > old_end_line
            || start > new_end_line
            || old_end_line >= known
            || known + new_end_line != lines + old_end_line
        {
            return false;
        }
        self.starts.splice(start + 1..=old_end_line, std::iter::repeat_n(None, new_end_line - start));
        let first = self.found.partition_point(|swatch| swatch.line < start);
        let after = self.found.partition_point(|swatch| swatch.line <= old_end_line);
        for swatch in &mut self.found[after..] {
            swatch.line = swatch.line - old_end_line + new_end_line;
        }
        self.found.drain(first..after);
        self.behind.follow(start, old_end_line + 1, new_end_line + 1);
        // Read from where no colour in front can turn out to be none. Where nothing is known a line above is waiting already.
        let mut from = start;
        while self.starts[from].is_some_and(|open| open.unsure > 0) {
            from -= 1;
        }
        if self.starts[from].is_some() {
            self.behind.add(from);
        }
        true
    }

    /// Reads up to about `most` of the lines that have to be read. Returns how many it were.
    pub fn read_on<S: AsRef<str>>(&mut self, lines: &[S], most: usize) -> usize {
        let mut read = 0;
        while read < most
            && let Some(start) = self.behind.first()
        {
            read += self.read_from(lines, start, most - read);
        }
        read
    }

    fn read_from<S: AsRef<str>>(&mut self, lines: &[S], start: usize, most: usize) -> usize {
        let count = self.line_count();
        let mut open = self.starts[start].unwrap_or_default();
        let mut found = Vec::new();
        let mut line = start;
        let mut settled = false;
        while line < count && !settled && (line - start < most || open.unsure > 0) {
            let text = lines.get(line).map_or("", AsRef::as_ref);
            match self.notation {
                SwatchNotation::Hidl => read_hidl_line(line, text, &mut open.comments, &mut found),
                SwatchNotation::Shader => read_shader_line(line, text, &mut open.comments, &mut found),
                SwatchNotation::Css => read_css_line(line, text, &mut open, &mut found),
            }
            line += 1;
            // What follows was read with the same things open, and nothing in it takes back a colour of these lines.
            settled = open.unsure == 0 && self.starts[line] == Some(open);
            self.starts[line] = Some(open);
        }
        let first = self.found.partition_point(|swatch| swatch.line < start);
        let after = self.found.partition_point(|swatch| swatch.line < line);
        self.found.splice(first..after, found);
        self.behind.was_read(start..line, !settled && line < count);
        line - start
    }
}

/// The colours of a whole text.
pub(crate) fn whole<S: AsRef<str>>(notation: SwatchNotation, lines: &[S]) -> Vec<HidlSwatch> {
    let mut read = SwatchLines::new(notation, lines.len());
    read.read_on(lines, usize::MAX);
    read.found
}

#[cfg(test)]
mod tests {
    use super::*;

    const HIDL: [&str; 9] =
        ["let a = vec(1, 0.5, 0);", "/* vec(1, 1, 1)", "*/ let b = vec(0, 0, 1, 1);", "", "}", "/*", "*/", "// /*", "color: vec(1,1,1)"];
    const SHADER: [&str; 6] = ["float4(1, 0, 0, 1);", "/* vec3(1.0, 1.0, 1.0)", "*/ vec3(0.0, 1.0, 0.0);", "", "/*", "*/"];
    const CSS: [&str; 11] =
        ["a { color: red;", "}", "a:hover, #fff", "{", "  background: #abc", "  , blue;", "/*", "*/", "b: is(#add000,", "", "border: 1px solid #123456; }"];

    #[test]
    fn colours_after_any_edit_are_those_of_the_whole_text() {
        let mut seed = 7_u64;
        let mut random = |below: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % below
        };
        for (notation, pieces) in [(SwatchNotation::Hidl, &HIDL[..]), (SwatchNotation::Shader, &SHADER), (SwatchNotation::Css, &CSS)] {
            let mut lines: Vec<&str> = (0..300).map(|_| pieces[random(pieces.len())]).collect();
            let mut read = SwatchLines::new(notation, lines.len());
            let mut most = 0;
            for step in 0..2_000 {
                let start = random(lines.len());
                let old_end_line = (start + random(3)).min(lines.len() - 1);
                let new: Vec<_> = (0..1 + random(3)).map(|_| pieces[random(pieces.len())]).collect();
                let edit = TextEdit { start_line: start, old_end_line, new_end_line: start + new.len() - 1 };
                lines.splice(start..=old_end_line, new);
                assert!(read.follow(edit, lines.len()));
                // Often the next edit comes before all is read.
                read.read_on(&lines, [1, 5, 40, usize::MAX][random(4)]);
                if random(4) == 0 {
                    read.read_on(&lines, usize::MAX);
                    assert!(!read.is_behind());
                    assert_eq!(read.found(), whole(notation, &lines), "{notation:?} after step {step}");
                    most = most.max(read.found().len());
                }
            }
            // Many of the pieces open a comment, in HIDL one inside another, so only a few of the 300 lines show a color.
            assert!(most > 10, "{notation:?} {most}");
        }
    }

    #[test]
    fn a_key_reads_one_line_in_a_text_of_any_length() {
        for count in [1_000, 100_000] {
            for (notation, line) in [
                (SwatchNotation::Hidl, "let a = vec(1, 0.5, 0);"),
                (SwatchNotation::Shader, "let a = float3(1, 0.5, 0);"),
                (SwatchNotation::Css, "a { color: #ff8800; }"),
            ] {
                let mut lines = vec![line; count];
                let mut read = SwatchLines::new(notation, count);
                assert_eq!(read.read_on(&lines, usize::MAX), count);
                let at = count / 2;
                assert!(read.follow(TextEdit { start_line: at, old_end_line: at, new_end_line: at }, count));
                assert_eq!(read.read_on(&lines, usize::MAX), 1, "{notation:?}");
                lines.insert(at, "");
                assert!(read.follow(TextEdit { start_line: at, old_end_line: at, new_end_line: at + 1 }, count + 1));
                assert_eq!(read.read_on(&lines, usize::MAX), 2, "{notation:?}");
                // A comment that is opened goes on to the end, a part at a time.
                lines[at] = "/*";
                assert!(read.follow(TextEdit { start_line: at, old_end_line: at, new_end_line: at }, count + 1));
                assert_eq!(read.read_on(&lines, 100), 100, "{notation:?}");
                assert!(read.is_behind());
            }
        }
    }
}
