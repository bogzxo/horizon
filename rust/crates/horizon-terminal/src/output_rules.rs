//! What programs write, coloured by what it looks like, where they left it plain.
//!
//! This is `TerminalOutputHighlighter` and the colouring half of `TerminalView.Output` of the C# terminal. Rules are a
//! pattern and a colour of the palette, gone through in order with a later rule going over an earlier one, so the rules
//! of a whole line (a diff's) come first and the small ones (a path, a number) after. A program's own colours always
//! win: [`output_ink`] says to keep the cell's colour when the program set one, and [`OutputColouring`] colours nothing
//! while a program has the whole screen (the alternate screen).
//!
//! Nothing here paints. A rule makes a code byte for every cell of a row (the colour in the low nibble, [`UNDERLINE`]
//! on top), [`OutputColouring`] keeps the codes of the rows on screen, working a row again only when its text changed,
//! and the view reads them with [`OutputColouring::code_at`] and turns one into an ink with [`output_ink`].

pub mod pattern;

use std::sync::OnceLock;

use crate::{Cell, CellStyle, Row, Terminal};
pub use pattern::{Match, Pattern, PatternError};

/// The bit of a code that says to underline what a rule matched.
pub const UNDERLINE: u8 = 0x10;

/// How far toward the background a [`OutputColour::Dim`] cell's ink is mixed, 0 is its own ink and 1 is the background.
pub const DIM_MIX: f32 = 0.45;

/// A colour out of the terminal's palette for what a rule matched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum OutputColour {
    #[default]
    None = 0,
    Red = 1,
    Green = 2,
    Yellow = 3,
    Blue = 4,
    Magenta = 5,
    Cyan = 6,
    /// The text's own colour faded, what matters less (the frames of a stack trace that aren't yours).
    Dim = 7,
}

impl OutputColour {
    /// A colour by the name a plugin uses, red, green, yellow, blue, magenta, cyan or dim (and error, success,
    /// warning, link and purple for the first four and the fifth), `None` for one it isn't.
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        match name.to_lowercase().as_str() {
            "red" | "error" => Self::Red,
            "green" | "success" => Self::Green,
            "yellow" | "warning" => Self::Yellow,
            "blue" | "link" => Self::Blue,
            "magenta" | "purple" => Self::Magenta,
            "cyan" => Self::Cyan,
            "dim" => Self::Dim,
            _ => Self::None,
        }
    }

    /// The colour a code byte has, whatever the underline.
    #[must_use]
    pub fn from_code(code: u8) -> Self {
        match code & 0x0F {
            1 => Self::Red,
            2 => Self::Green,
            3 => Self::Yellow,
            4 => Self::Blue,
            5 => Self::Magenta,
            6 => Self::Cyan,
            7 => Self::Dim,
            _ => Self::None,
        }
    }

    /// The colour as a letter (r g y b m c d, `.` for none), as the C# tests write them.
    #[must_use]
    pub fn letter(self) -> char {
        match self {
            Self::None => '.',
            Self::Red => 'r',
            Self::Green => 'g',
            Self::Yellow => 'y',
            Self::Blue => 'b',
            Self::Magenta => 'm',
            Self::Cyan => 'c',
            Self::Dim => 'd',
        }
    }
}

/// A code byte as a letter, upper case when it is underlined.
#[must_use]
pub fn code_letter(code: u8) -> char {
    let letter = OutputColour::from_code(code).letter();
    if code & UNDERLINE != 0 {
        letter.to_ascii_uppercase()
    } else {
        letter
    }
}

/// A rule of the output's colours, what to look for and the colour of what is found, a plugin can add its own.
#[derive(Clone, Debug)]
pub struct OutputRule {
    pub name: String,
    pub pattern: Pattern,
    pub colour: OutputColour,
    pub underline: bool,
}

impl OutputRule {
    /// A rule from the text of its pattern.
    pub fn new(
        name: &str,
        pattern: &str,
        colour: OutputColour,
        underline: bool,
        ignore_case: bool,
    ) -> Result<Self, PatternError> {
        Ok(Self {
            name: name.to_string(),
            pattern: Pattern::new(pattern, ignore_case)?,
            colour,
            underline,
        })
    }

    /// What a cell matched by it is written as, the colour and the underline in one byte.
    #[must_use]
    pub fn code(&self) -> u8 {
        self.colour as u8 | if self.underline { UNDERLINE } else { 0 }
    }
}

fn shipped_rules() -> &'static [OutputRule] {
    static SHIPPED: OnceLock<Vec<OutputRule>> = OnceLock::new();
    SHIPPED.get_or_init(|| {
        let rule = |name, pattern, colour, underline, ignore_case| match OutputRule::new(name, pattern, colour, underline, ignore_case) {
            Ok(rule) => rule,
            Err(error) => panic!("the shipped output rule {name} is not a pattern: {error}"),
        };
        use OutputColour::{Blue, Cyan, Dim, Green, Magenta, Red, Yellow};
        vec![
            rule("diff_added", r"^\+(?!\+\+ ).*", Green, false, false),
            rule("diff_removed", r"^-(?!-- ).*", Red, false, false),
            rule("stack_frame", r"^\s+at\s.*", Dim, false, false),
            rule("json_key", r#""[^"\r\n]{1,64}"(?=\s*:)"#, Cyan, false, false),
            rule("number", r"(?<![\w.])\d+(\.\d+)?(ms|s|m|h|KB|MB|GB|kB|B|%)?(?![\w.])", Magenta, false, false),
            rule("timestamp", r"\b\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}(:\d{2}(\.\d+)?)?Z?", Blue, false, false),
            // after the numbers, or the numbers in it are numbers
            rule("diff_hunk", r"^@@ .*? @@", Cyan, false, false),
            rule("success", r"\b(succeeded|success|passed|ok|done)\b", Green, false, true),
            rule("warning", r"\b(warning|warn|deprecated)\b", Yellow, false, true),
            rule("error", r"\b(error|errors|fatal|failed|failure|fail|exception|panic(ked)?)\b", Red, false, true),
            rule("path", r#"(?<![\w/])(?:[A-Za-z]:\\|\.{0,2}/|~/)[^\s:"'<>|*?()]+(?::\d+(?::\d+)?|\(\d+(,\d+)?\))?"#, Cyan, true, false),
            rule("url", r#"\bhttps?://[^\s"'<>]+"#, Blue, true, false),
        ]
    })
}

/// Colours what programs write by what it looks like, where they left it plain.
#[derive(Clone, Debug)]
pub struct OutputHighlighter {
    rules: Vec<OutputRule>,
    version: u32,
}

impl Default for OutputHighlighter {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputHighlighter {
    /// A highlighter with the rules a terminal comes with.
    #[must_use]
    pub fn new() -> Self {
        Self {
            rules: shipped_rules().to_vec(),
            version: 0,
        }
    }

    /// A highlighter with no rules at all.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            rules: Vec::new(),
            version: 0,
        }
    }

    /// The rules a terminal comes with, in the order they are gone through.
    #[must_use]
    pub fn shipped() -> &'static [OutputRule] {
        shipped_rules()
    }

    /// The rules now, the last of them goes over the others.
    #[must_use]
    pub fn rules(&self) -> &[OutputRule] {
        &self.rules
    }

    /// Goes up when the rules change, so the rows on screen are coloured again.
    #[must_use]
    pub fn version(&self) -> u32 {
        self.version
    }

    /// A rule added, a plugin's. One of the same name is replaced and the new one goes last.
    pub fn add(&mut self, rule: OutputRule) {
        self.rules.retain(|existing| existing.name != rule.name);
        self.rules.push(rule);
        self.version += 1;
    }

    /// A rule taken away by its name, true when there was one.
    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.rules.len();
        self.rules.retain(|existing| existing.name != name);
        let removed = self.rules.len() != before;
        if removed {
            self.version += 1;
        }
        removed
    }

    /// The cells of a row written with what each matched, 0 for nothing. `codes` is at least as long as the row.
    pub fn colour(&self, row: &[char], codes: &mut [u8]) {
        let used = row.len().min(codes.len());
        codes[..used].fill(0);
        let row = &row[..used];
        for rule in &self.rules {
            let code = rule.code();
            let mut at = 0;
            while at <= row.len() {
                let Some(found) = rule.pattern.find_at(row, at) else {
                    break;
                };
                if found.end > found.start {
                    codes[found.start..found.end].fill(code);
                }
                at = if found.end == found.start {
                    found.end + 1
                } else {
                    found.end
                };
            }
        }
    }

    /// The codes of a text, for a test or for a caller that has no row.
    #[must_use]
    pub fn colour_text(&self, text: &str) -> Vec<u8> {
        let row: Vec<char> = text.chars().collect();
        let mut codes = vec![0; row.len()];
        self.colour(&row, &mut codes);
        codes
    }
}

/// A cell as the rules read it: its letter, a `W` for the second half of a wide letter (a word character, as in the
/// C# view), a space for nothing or for what isn't one `char` of the basic plane.
#[must_use]
pub fn cell_char(cell: &Cell) -> char {
    if cell.is_continuation() {
        'W'
    } else if cell.ch != '\0' && (cell.ch as u32) < 0x10000 {
        cell.ch
    } else {
        ' '
    }
}

/// The cells of a row as the rules read them, up to the last that has anything written in it.
#[must_use]
pub fn row_text(row: &Row) -> Vec<char> {
    let used = row
        .cells
        .iter()
        .rposition(|cell| !cell.is_blank())
        .map_or(0, |last| last + 1);
    row.cells[..used].iter().map(cell_char).collect()
}

/// What the paint does with a cell's code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputInk {
    /// The cell's own ink, there is no code or the program set a colour.
    Keep,
    /// The palette's ANSI colour of that number, 1 red to 6 cyan.
    Ansi(u8),
    /// The cell's ink mixed toward the background by [`DIM_MIX`].
    Dim,
}

/// What a rule made of a cell, where the program left the text plain: a program's foreground colour or inverse video
/// keeps the cell as it is.
#[must_use]
pub fn output_ink(code: u8, style: &CellStyle) -> OutputInk {
    plain_output_ink(
        code,
        style.foreground.is_default() && !style.has(crate::Attributes::INVERSE),
    )
}

/// Resolve an output code for a renderer with its own grid style.
pub fn plain_output_ink(code: u8, plain: bool) -> OutputInk {
    if !plain {
        return OutputInk::Keep;
    }
    match OutputColour::from_code(code) {
        OutputColour::None => OutputInk::Keep,
        OutputColour::Dim => OutputInk::Dim,
        colour => OutputInk::Ansi(colour as u8),
    }
}

/// The codes of the rows on screen of one view, each row worked again only when its text changed (or the rules did).
/// The buffers are kept and grown, so a tick with nothing changed makes nothing.
#[derive(Clone, Debug, Default)]
pub struct OutputColouring {
    codes: Vec<u8>,
    texts: Vec<Option<Vec<char>>>,
    stride: usize,
    offset: usize,
    rules_version: Option<u32>,
    scratch: Vec<char>,
}

impl OutputColouring {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets every row, so the next [`update`](Self::update) works them all again.
    pub fn invalidate(&mut self) {
        for text in &mut self.texts {
            *text = None;
        }
        self.rules_version = None;
    }

    /// The rows on screen coloured again where they changed, `row_offset` the index of the first row on screen in the
    /// terminal's rows (scrollback first). With no highlighter, or a program that has the whole screen, there is
    /// nothing coloured and every code reads as 0.
    pub fn update(
        &mut self,
        terminal: &Terminal,
        highlighter: Option<&OutputHighlighter>,
        row_offset: usize,
    ) {
        let Some(highlighter) = highlighter else {
            self.stride = 0;
            return;
        };
        if terminal.alternate_screen() {
            self.stride = 0;
            return;
        }

        self.begin_view(terminal.rows(), terminal.cols(), row_offset, highlighter);
        let mut scratch = Row::new(0, CellStyle::default());
        for y in 0..terminal.rows() {
            let row = row_offset
                .checked_add(y)
                .filter(|&i| i < terminal.total_rows())
                .and_then(|i| terminal.view_row(i, &mut scratch));
            let cells = row.map_or(&[][..], |row| row.cells.as_slice());
            let used = cells
                .iter()
                .rposition(|cell| !cell.is_blank())
                .map_or(0, |last| last + 1);
            self.colour_row(y, cells[..used].iter().map(cell_char), highlighter);
        }
    }

    /// Start a viewport. A folded view feeds its visible rows in display order.
    pub fn begin_view(
        &mut self,
        rows: usize,
        stride: usize,
        row_offset: usize,
        highlighter: &OutputHighlighter,
    ) {
        if stride != self.stride || self.texts.len() != rows || self.codes.len() != rows * stride {
            self.codes = vec![0; rows * stride];
            self.texts = vec![None; rows];
        }
        if self.rules_version != Some(highlighter.version()) {
            for text in &mut self.texts {
                *text = None;
            }
        }
        self.rules_version = Some(highlighter.version());
        self.stride = stride;
        self.offset = row_offset;
    }

    /// Match only when the contents in this screen slot or the rules changed.
    pub fn colour_row(
        &mut self,
        y: usize,
        chars: impl IntoIterator<Item = char>,
        highlighter: &OutputHighlighter,
    ) -> &[u8] {
        if y >= self.texts.len() || self.stride == 0 {
            return &[];
        }
        let codes = &mut self.codes[y * self.stride..(y + 1) * self.stride];
        self.scratch.clear();
        self.scratch.extend(chars.into_iter().take(self.stride));
        if self.texts[y].as_ref() != Some(&self.scratch) {
            codes.fill(0);
            highlighter.colour(&self.scratch, codes);
            std::mem::swap(
                &mut self.scratch,
                self.texts[y].get_or_insert_with(Vec::new),
            );
        }
        codes
    }

    /// The code of a cell, `row_index` as the terminal's row index (the same as `row_offset` + the row on screen), 0
    /// for no colour, a row not on screen or no colouring at all.
    #[must_use]
    pub fn code_at(&self, row_index: usize, column: usize) -> u8 {
        if self.stride == 0 || column >= self.stride || row_index < self.offset {
            return 0;
        }
        let y = row_index - self.offset;
        y.checked_mul(self.stride)
            .and_then(|i| i.checked_add(column))
            .and_then(|i| self.codes.get(i))
            .copied()
            .unwrap_or(0)
    }

    /// The kinds of a row on screen as letters (r g y b m c d, upper case underlined, . nothing), for a test.
    #[must_use]
    pub fn codes_text(&self, screen_row: usize) -> String {
        let mut text: String = (0..self.stride)
            .map(|x| code_letter(self.code_at(self.offset + screen_row, x)))
            .collect();
        text.truncate(text.trim_end_matches('.').len());
        text
    }
}
