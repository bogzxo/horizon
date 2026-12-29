//! Problems a program says about a file, read off what it printed.
//!
//! This is `TerminalProblems` and `TerminalProblems.Wraps` of the C# terminal. A [`ProblemMatcher`] is a way a program
//! says what is wrong (VS Code's problem matcher): a pattern with groups for the file, the line, the column, the kind
//! (a warning when it says so) and the message. One that is two lines (Rust says the message and the place on the line
//! after, Python the place and then the message) has a second pattern for the place.
//!
//! A [`ProblemReader`] reads the bytes a program wrote, as they come, escape sequences and all: a line is ended by a
//! new line, the escape sequences and the prompt (OSC 133 marks) are taken out of it, and the matchers are run over
//! it. It knows nothing of the screen, only of the terminal's width, which it needs to put back together the lines
//! Windows' console (ConPTY) broke at the edge: it draws a line too long for the terminal up to its edge, a new line,
//! puts the cursor back on the last column of the row before and writes that letter again. On the screen that is one
//! line and in the stream it is two, so a line that reached the edge is held back until the next one starts drawing, and
//! joined to it when that starts by going back to the edge to write the same letter again. It also reads what is drawn
//! over what was drawn (a build's progress, a prompt): a carriage return on its own, or the cursor put at the start of
//! a row, and what comes after is a line of its own and not the end of the one before.
//!
//! Positions in a [`Problem`] are what the program wrote: 1 based lines and columns, 0 when it said none.

pub mod links;

use std::sync::OnceLock;

use crate::output_rules::pattern::{Match, Pattern, PatternError};

/// A problem a program said about a file, where, how bad and what, read off a terminal by a matcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub file: String,
    pub line: usize,
    /// 0 when the program didn't say.
    pub column: usize,
    pub message: String,
    pub warning: bool,
    /// The name of the matcher that read it.
    pub matcher: String,
}

/// A way a program says what is wrong.
#[derive(Clone, Debug)]
pub struct ProblemMatcher {
    pub name: String,
    pub pattern: Pattern,
    /// The pattern of the line that says where, for a matcher that is two lines.
    pub place: Option<Pattern>,
}

fn text(chars: &[char], span: Option<(usize, usize)>) -> Option<String> {
    span.map(|(from, to)| chars[from..to].iter().collect())
}

fn number(pattern: &Pattern, found: &Match, chars: &[char], group: &str) -> usize {
    text(chars, pattern.named(found, group)).and_then(|digits| digits.parse::<i32>().ok()).map_or(0, |n| n.max(0) as usize)
}

impl ProblemMatcher {
    /// A matcher from the text of its patterns.
    pub fn new(name: &str, pattern: &str, place: Option<&str>) -> Result<Self, PatternError> {
        Ok(Self {
            name: name.to_string(),
            pattern: Pattern::new(pattern, false)?,
            place: place.map(|place| Pattern::new(place, false)).transpose()?,
        })
    }

    /// The matchers that come with the terminal: .NET and MSBuild, Python, gcc and clang, MSVC, Rust, Slang, D and HIDL,
    /// and the exceptions a D or a .NET program stops on.
    #[must_use]
    pub fn shipped() -> Vec<Self> {
        static SHIPPED: OnceLock<Vec<ProblemMatcher>> = OnceLock::new();
        SHIPPED
            .get_or_init(|| {
                let matcher = |name, pattern, place| match ProblemMatcher::new(name, pattern, place) {
                    Ok(matcher) => matcher,
                    Err(error) => panic!("the shipped problem matcher {name} is not a pattern: {error}"),
                };
                vec![
                    // A file of these has no > in it, which keeps a prompt that echoed one of these lines from being read as a file
                    matcher(
                        "dotnet",
                        r"^\s*(?<file>[^\s(>][^(>]*?)\((?<line>\d+),(?<column>\d+)\)\s*:\s*(?<kind>error|warning)\s+(?<code>[A-Z]+\d+)\s*:\s*(?<message>.*?)(?:\s+\[[^\]]*\])?$",
                        None,
                    ),
                    // A project's own, MSBuild's, NuGet's (a package with a hole in it) and the SDK's, the file a whole path with its drive or not
                    matcher(
                        "msbuild",
                        r"^\s*(?<file>(?:[A-Za-z]:)?[^\s:>][^:>]*?)\s*:\s*(?<kind>error|warning)\s+(?<code>(?:MSB|NU|NETSDK)\d+)\s*:\s*(?<message>.*?)(?:\s+\[[^\]]*\])?$",
                        None,
                    ),
                    matcher("python", r"^(?<kind>[\w]+(?:\.[\w]+)*)(?:: (?<message>.*))?$", Some(r#"^\s*File "(?<file>[^"]+)", line (?<line>\d+)"#)),
                    matcher(
                        "gcc",
                        r"^(?<file>(?:[A-Za-z]:)?[^:\s>][^:>]*?):(?<line>\d+)(?::(?<column>\d+))?: (?<kind>error|warning|fatal error): (?<message>.*)$",
                        None,
                    ),
                    // MSVC and clang-cl, including MSBuild's numbered project prefix and Clang's code-less diagnostics.
                    matcher(
                        "msvc",
                        r"^\s*(?:\d+>)?(?<file>[^\s>][^>]*?)\((?<line>\d+)(?:,(?<column>\d+))?\)\s*:\s*(?<kind>fatal error|error|warning)(?:\s+(?<code>[A-Z]+\d+))?\s*:\s*(?<message>.*)$",
                        None,
                    ),
                    matcher("rust", r"^(?<kind>error|warning)(?:\[(?<code>E\d+)\])?: (?<message>.*)$", Some(r"^\s*--> (?<file>[^:]+):(?<line>\d+):(?<column>\d+)")),
                    matcher("slang", r"^(?<file>[^\s(][^(]*?)\((?<line>\d+)\): (?<kind>error|warning) (?<code>\d+): (?<message>.*)$", None),
                    // dmd, ldc2 and gdc, with the column (-vcolumns) or without it, when the line of code it quotes after has a ^
                    // under the place (the reader takes the column from that). A deprecation is a warning
                    matcher("d", r"^(?<file>[^\s(>][^(>]*?\.di?)\((?<line>\d+)(?:,(?<column>\d+))?\): (?<kind>Error|Warning|Deprecation): (?<message>.*)$", None),
                    // A D program that stopped on what it threw, core.exception.ArrayIndexError@util.d(15), where it threw it
                    matcher("d-exception", r"^(?<kind>(?:\w+\.)*\w*(?:Exception|Error))@(?<file>[^\s(][^(]*?\.di?)\((?<line>\d+)\): (?<message>.*)$", None),
                    // A .NET program that stopped on an exception, what it was and then the first frame of it that has a file
                    matcher("dotnet-exception", r"^Unhandled exception\. (?<kind>[\w.]+): (?<message>.*)$", Some(r"^\s+at .+ in (?<file>.+):line (?<line>\d+)\s*$")),
                    matcher("hidl", r"^(?<file>[^\s:][^:]*\.hor):(?<line>\d+):(?<column>\d+): (?<message>.*)$", None),
                ]
            })
            .clone()
    }

    /// A problem out of a line, None for a line this doesn't match. The kind out of the line, a warning when it says so.
    #[must_use]
    pub fn match_line(&self, line: &str) -> Option<Problem> {
        let chars: Vec<char> = line.chars().collect();
        self.match_chars(&chars)
    }

    fn match_chars(&self, line: &[char]) -> Option<Problem> {
        let found = self.pattern.find(line)?;
        self.pattern.group_index("file").and_then(|index| found.group(index))?;
        Some(self.problem(&self.pattern, &found, line, &self.pattern, &found, line))
    }

    /// A two line problem, the message of one line and the place of the next, None when they aren't one.
    #[must_use]
    pub fn match_pair(&self, message: &str, place: &str) -> Option<Problem> {
        let message: Vec<char> = message.chars().collect();
        let place: Vec<char> = place.chars().collect();
        self.match_pair_chars(&message, &place)
    }

    fn match_pair_chars(&self, message: &[char], place: &[char]) -> Option<Problem> {
        let at_pattern = self.place.as_ref()?;
        let said = self.pattern.find(message)?;
        let at = at_pattern.find(place)?;
        Some(self.problem(&self.pattern, &said, message, at_pattern, &at, place))
    }

    fn problem(&self, said_pattern: &Pattern, said: &Match, said_text: &[char], at_pattern: &Pattern, at: &Match, at_text: &[char]) -> Problem {
        let kind = text(said_text, said_pattern.named(said, "kind")).unwrap_or_else(|| "error".to_string());
        let code = text(said_text, said_pattern.named(said, "code")).map_or(String::new(), |code| format!("{code}: "));
        let said_message = text(said_text, said_pattern.named(said, "message"));
        let mut message = said_message.as_deref().map_or_else(|| said_text[said.start..said.end].iter().collect::<String>(), str::to_string).trim().to_string();
        // An exception's kind is half of what it says, ZeroDivisionError on its own said nothing of what went wrong
        if self.name == "python" {
            message = if said_message.is_some() { format!("{kind}: {message}") } else { kind.clone() };
        } else if self.name.ends_with("exception") {
            message = format!("{kind}: {message}");
        }
        let lower = kind.to_lowercase();
        let warning = lower.starts_with("warn") || lower.starts_with("deprecat");
        Problem {
            file: text(at_text, at_pattern.named(at, "file")).unwrap_or_default().trim().to_string(),
            line: number(at_pattern, at, at_text, "line"),
            column: number(at_pattern, at, at_text, "column"),
            message: format!("{code}{message}"),
            warning,
            matcher: self.name.clone(),
        }
    }
}

const ESC: char = '\u{1b}';
const BEL: char = '\u{7}';

// The marks of a shell with integration (OSC 133): where a prompt starts, where it ends and the typing starts, where
// the command's output starts
const PROMPT_STARTS: &str = "\u{1b}]133;A";
const PROMPT_ENDS: &str = "\u{1b}]133;B";
const OUTPUT_STARTS: &str = "\u{1b}]133;C";

// How long a line can get, a build's warning with its links and colours is a good few hundred
const LONGEST: usize = 16384;

/// How long the escape sequence at a position is, None when there isn't one. A CSI (`ESC [ params final`), an OSC
/// (`ESC ] text` ended by a bell or `ESC \`, only the two characters of it when it isn't ended) or one of the other
/// two character sequences (`ESC` and a letter `@` to `Z` or `\` to `_`).
fn escape_len(chars: &[char], at: usize) -> Option<usize> {
    if chars.get(at) != Some(&ESC) {
        return None;
    }
    let n = chars.len();
    let i = at + 1;
    match *chars.get(i)? {
        '[' => {
            let mut j = i + 1;
            while j < n && ('0'..='?').contains(&chars[j]) {
                j += 1;
            }
            while j < n && (' '..='/').contains(&chars[j]) {
                j += 1;
            }
            (j < n && ('@'..='~').contains(&chars[j])).then(|| j + 1 - at)
        }
        ']' => {
            let mut j = i + 1;
            while j < n && chars[j] != BEL && chars[j] != ESC {
                j += 1;
            }
            if j < n && chars[j] == BEL {
                Some(j + 1 - at)
            } else if j + 1 < n && chars[j] == ESC && chars[j + 1] == '\\' {
                Some(j + 2 - at)
            } else {
                Some(2)
            }
        }
        c if ('@'..='Z').contains(&c) || ('\\'..='_').contains(&c) => Some(2),
        _ => None,
    }
}

fn strip_escapes(chars: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(chars.len());
    let mut at = 0;
    while at < chars.len() {
        if let Some(len) = escape_len(chars, at) {
            at += len;
        } else {
            out.push(chars[at]);
            at += 1;
        }
    }
    out
}

// Whether what's between two marks draws nothing, the end of the first mark and escape sequences aside
fn is_blank(between: &str) -> bool {
    let chars: Vec<char> = between.chars().collect();
    strip_escapes(&chars).iter().all(|&c| c.is_whitespace() || c == BEL)
}

// How many letters some of a line draws, the escape sequences and the other control characters in it left out
fn drawn(raw: &[char]) -> usize {
    let mut count = 0;
    let mut at = 0;
    while at < raw.len() {
        if let Some(len) = escape_len(raw, at) {
            at += len;
            continue;
        }
        if !raw[at].is_control() {
            count += 1;
        }
        at += 1;
    }
    count
}

// Where the last letter a line draws is in it, None for a line that draws none
fn last_drawn(raw: &[char]) -> Option<usize> {
    let mut last = None;
    let mut at = 0;
    while at < raw.len() {
        if let Some(len) = escape_len(raw, at) {
            at += len;
            continue;
        }
        if !raw[at].is_control() {
            last = Some(at);
        }
        at += 1;
    }
    last
}

fn digits(chars: &[char], from: usize) -> usize {
    let mut at = from;
    while at < chars.len() && chars[at].is_ascii_digit() {
        at += 1;
    }
    at
}

/// The column of the cursor put somewhere (`CSI row;column H`), None for anything else.
fn placed_column(sequence: &[char]) -> Option<usize> {
    if sequence.len() < 2 || sequence[0] != ESC || sequence[1] != '[' {
        return None;
    }
    let mut at = digits(sequence, 2);
    if sequence.get(at) != Some(&';') {
        return None;
    }
    at += 1;
    let end = digits(sequence, at);
    (end > at && end + 1 == sequence.len() && matches!(sequence[end], 'H' | 'f')).then(|| sequence[at..end].iter().collect::<String>().parse().unwrap_or(usize::MAX))
}

/// Whether a sequence puts the cursor at the start of a row (`CSI H`, `CSI row H`, `CSI row;1 H`).
fn is_row_start(sequence: &[char]) -> bool {
    if sequence.len() < 3 || sequence[0] != ESC || sequence[1] != '[' {
        return false;
    }
    let mut at = digits(sequence, 2);
    if sequence.get(at) == Some(&';') && sequence.get(at + 1) == Some(&'1') {
        at += 2;
    }
    at + 1 == sequence.len() && matches!(sequence[at], 'H' | 'f')
}

type Exists = Box<dyn Fn(&str) -> bool + Send + Sync>;
type OnLine = Box<dyn FnMut(&str)>;

/// What a terminal's program printed, read a line at a time for problems.
pub struct ProblemReader {
    matchers: Vec<ProblemMatcher>,
    columns: usize,
    exists: Option<Exists>,
    on_line: Option<OnLine>,
    tail: Vec<u8>,
    pending: Vec<char>,
    // Whether the last thing read was a carriage return, which a new line may or may not follow (in the next bytes, even)
    returned: bool,
    // A line that ran to the terminal's edge, waiting to see whether the next carries on with it
    broken: Option<Vec<char>>,
    // Where the last row of the line being read started (the edge, for the rest of a line broken there), and how much
    // of it was drawn on the rows before
    starts_at: usize,
    drawn_before: usize,
    last_message: Vec<Option<String>>,
    last_place: Vec<Option<String>>,
    // A D problem waiting for the ^ under its code, for so many lines more (the code, then the ^)
    held: Option<Problem>,
    held_for: i32,
    // The line read before this one and this one, for the start of a path that was broken off onto the line before
    line_before: Option<String>,
    last_line: Option<String>,
    found: Vec<Problem>,
}

impl std::fmt::Debug for ProblemReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProblemReader").field("matchers", &self.matchers.len()).field("columns", &self.columns).finish_non_exhaustive()
    }
}

impl ProblemReader {
    /// A reader of the problems the matchers know, with no terminal width and no way to tell a file is there.
    #[must_use]
    pub fn new(matchers: Vec<ProblemMatcher>) -> Self {
        let count = matchers.len();
        Self {
            matchers,
            columns: 0,
            exists: None,
            on_line: None,
            tail: Vec::new(),
            pending: Vec::new(),
            returned: false,
            broken: None,
            starts_at: 1,
            drawn_before: 0,
            last_message: vec![None; count],
            last_place: vec![None; count],
            held: None,
            held_for: 0,
            line_before: None,
            last_line: None,
            found: Vec::new(),
        }
    }

    /// A reader of the shipped matchers.
    #[must_use]
    pub fn shipped() -> Self {
        Self::new(ProblemMatcher::shipped())
    }

    /// How wide the terminal is, which puts the lines Windows' console broke at its edge back together. 0 for not
    /// knowing, a line is never taken for a broken one then.
    pub fn set_columns(&mut self, columns: usize) {
        self.columns = columns;
    }

    /// A way to say whether a file is there, which puts the start of a path back on a problem whose file isn't, from the
    /// line before.
    pub fn set_exists(&mut self, exists: Option<Exists>) {
        self.exists = exists;
    }

    /// Is given each line that isn't empty, without prompts and escape sequences and put together again where the terminal
    /// broke it. For what a program looks for in the output besides problems, such as the address of a server.
    pub fn set_on_line(&mut self, on_line: Option<Box<dyn FnMut(&str)>>) {
        self.on_line = on_line;
    }

    /// Text the program wrote, for a test.
    pub fn feed_str(&mut self, text: &str) -> Vec<Problem> {
        self.feed(text.as_bytes())
    }

    /// Bytes the program wrote, as they came. The problems that were completed by them, in the order they were read.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Problem> {
        self.tail.extend_from_slice(bytes);
        let data = std::mem::take(&mut self.tail);
        let mut chars = Vec::with_capacity(data.len());
        let mut rest = &data[..];
        loop {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    chars.extend(valid.chars());
                    break;
                }
                Err(error) => {
                    let (good, bad) = rest.split_at(error.valid_up_to());
                    chars.extend(std::str::from_utf8(good).unwrap_or_default().chars());
                    match error.error_len() {
                        Some(skip) => {
                            chars.push('\u{fffd}');
                            rest = &bad[skip..];
                        }
                        // the rest of a character is still on its way
                        None => {
                            self.tail = bad.to_vec();
                            break;
                        }
                    }
                }
            }
        }
        for c in chars {
            self.read(c);
        }
        std::mem::take(&mut self.found)
    }

    fn read(&mut self, c: char) {
        // A carriage return that isn't the start of a new line has the line drawn over from its start (two of them
        // before a new line are still the one line's end)
        if self.returned && c != '\n' && c != '\r' {
            self.drawn_over();
        }
        self.returned = c == '\r';

        if c == '\n' {
            self.ended();
        } else if c != '\r' && self.pending.len() < LONGEST {
            self.pending.push(c);
            if self.broken.is_some() {
                self.continued();
            } else if c == 'H' || c == 'f' {
                self.jumped();
            }
        }
    }

    /// A line without the prompts on it and what was typed at them: from where a prompt starts (or the line's start, for
    /// the end of a prompt that started on a line before) up to where the output starts, or the line's end. What was
    /// typed is an error echoed back as a command and no error of anybody's. Windows' console draws with the cursor
    /// rather than new lines, so a line can be an error and the next prompt both, and the error stays. It also sends the
    /// marks on ahead of what it draws, so a prompt with nothing between its marks is only the marks, and what comes
    /// after them (a new tab's first output) is kept.
    #[must_use]
    pub fn without_prompts(raw: &str) -> String {
        let mut raw = raw.to_string();
        let mut at = 0;
        loop {
            let starts = raw[at..].find(PROMPT_STARTS).map(|i| i + at);
            let ends = raw[at..].find(PROMPT_ENDS).map(|i| i + at);
            if starts.is_none() && ends.is_none() {
                return raw;
            }

            if let (Some(s), Some(e)) = (starts, ends) {
                if e > s && is_blank(&raw[s + PROMPT_STARTS.len()..e]) {
                    let mark_ends = raw[e..].find(BEL).map(|i| i + e);
                    let resume = mark_ends.map_or(e + PROMPT_ENDS.len(), |m| m + BEL.len_utf8());
                    raw = format!("{}{}", &raw[..s], &raw[resume..]);
                    at = s;
                    continue;
                }
            }

            let cut = match (starts, ends) {
                (Some(s), e) if e.map_or(true, |e| s < e) => s,
                (_, e) => {
                    if at == 0 {
                        0
                    } else {
                        e.unwrap_or(0)
                    }
                }
            };
            let from = cut.max(ends.unwrap_or(0));
            raw = match raw[from..].find(OUTPUT_STARTS) {
                Some(i) => format!("{}{}", &raw[..cut], &raw[from + i..]),
                None => raw[..cut].to_string(),
            };
            at = cut;
        }
    }

    /// A new line in the stream, the line read so far held back when it reached the edge, read otherwise.
    fn ended(&mut self) {
        let raw = std::mem::take(&mut self.pending);

        // Nothing came between, the line held back was a line of its own
        if let Some(held_back) = self.broken.take() {
            self.line(&held_back);
        }

        let width = self.columns;
        let drawn_now = drawn(&raw) as isize - self.drawn_before as isize;

        // The letter written again on the edge and then a new line straight after, the rest drawn from the start of the
        // row under it (ConPTY does that when the rest starts with a space). Still the one line, the new line goes
        if self.starts_at == width && width > 0 && drawn_now == 1 {
            self.pending.extend_from_slice(&raw);
            self.drawn_before = (self.drawn_before as isize + drawn_now) as usize;
            self.starts_at = 1;
            return;
        }

        let at_edge = width > 0 && drawn_now > 0 && (self.starts_at as isize - 1 + drawn_now - 1) % width as isize + 1 == width as isize;
        self.starts_at = 1;
        self.drawn_before = 0;
        if at_edge {
            self.broken = Some(raw);
        } else {
            self.line(&raw);
        }
    }

    /// Something came after a line that was held back. Escape sequences are waited out, the first letter drawn says
    /// whether it carries on with it, the cursor put back on the edge and the letter the line ended with written again.
    fn continued(&mut self) {
        let so = &self.pending;
        let mut at = 0;
        let mut last: Option<&[char]> = None;
        while at < so.len() {
            if so[at] != ESC {
                break;
            }
            match escape_len(so, at) {
                None => return, // the rest of it is still on its way
                Some(len) => {
                    last = Some(&so[at..at + len]);
                    at += len;
                }
            }
        }
        if at >= so.len() {
            return;
        }

        let first = so[at];
        let placed = last.and_then(placed_column);
        let Some(line) = self.broken.take() else {
            return;
        };
        let width = self.columns;
        let letter = last_drawn(&line);
        let carries_on = placed == Some(width) && letter.is_some_and(|letter| line[letter] == first);
        let Some(letter) = letter.filter(|_| carries_on) else {
            self.line(&line);
            return;
        };

        // The letter written again is this row's first, the rows before it the line so far
        let mut before = line;
        before.remove(letter);
        self.drawn_before = drawn(&before);
        self.pending.splice(0..0, before);
        self.starts_at = width;
    }

    /// The cursor went back to the start of the line on its own, and what comes next is drawn over it. What was drawn
    /// goes, its escape sequences stay (a prompt's marks among them).
    fn drawn_over(&mut self) {
        let so = std::mem::take(&mut self.pending);
        let mut at = 0;
        while at < so.len() {
            if let Some(len) = escape_len(&so, at) {
                self.pending.extend_from_slice(&so[at..at + len]);
                at += len;
            } else {
                at += 1;
            }
        }
        self.starts_at = 1;
        self.drawn_before = 0;
    }

    /// A sequence that moves the cursor may have just ended the line read so far. One that puts it at the start of a row
    /// ends the line there, what was read of it is read and what comes is a line of its own. A progress line drawn over
    /// by a warning had the warning read as the end of the progress, and nothing matched it.
    fn jumped(&mut self) {
        let mut escape = self.pending.len() as isize - 2;
        while escape >= 0 && self.pending.len() as isize - escape <= 16 && self.pending[escape as usize] != ESC {
            escape -= 1;
        }
        if escape < 0 || self.pending[escape as usize] != ESC || !is_row_start(&self.pending[escape as usize..]) {
            return;
        }

        let before = self.pending[..escape as usize].to_vec();
        self.pending.clear();
        self.starts_at = 1;
        self.drawn_before = 0;
        self.line(&before);
    }

    fn line(&mut self, raw: &[char]) {
        // A shell without the marks has its prompt kept out by what it looks like (no > in a file, see the matchers)
        let raw: String = raw.iter().collect();
        let kept: Vec<char> = Self::without_prompts(&raw).chars().collect();
        let stripped: String = strip_escapes(&kept).into_iter().collect();
        let line = stripped.trim_end().to_string();
        self.line_before = self.last_line.take();
        self.last_line = Some(line.clone());
        if let Some(on_line) = self.on_line.as_mut().filter(|_| !line.is_empty()) {
            on_line(&line);
        }

        // A D problem said without its column has it from the ^ under the code it quotes on the line after
        if let Some(waiting) = self.held.clone() {
            if let Some(caret) = line.chars().position(|c| c == '^') {
                if line.chars().take(caret).all(char::is_whitespace) {
                    self.held = None;
                    self.found.push(Problem { column: caret + 1, ..waiting });
                    return;
                }
            }

            self.held_for -= 1;
            if self.held_for <= 0 {
                self.held = None;
                self.found.push(waiting);
            }
        }

        if line.is_empty() {
            return;
        }

        let chars: Vec<char> = line.chars().collect();
        for index in 0..self.matchers.len() {
            let matcher = &self.matchers[index];

            // Python always prints the place before the exception. Never carry an unlocated exception forward into the
            // next run, or mistake an indented source line for its exception type.
            if matcher.name == "python" {
                if let Some(place) = &matcher.place {
                    if line == "Traceback (most recent call last):" {
                        self.last_place[index] = None;
                    } else if place.is_match(&chars) {
                        self.last_place[index] = Some(line.clone());
                    } else if matcher.pattern.is_match(&chars) {
                        if let Some(at) = self.last_place[index].take() {
                            let at: Vec<char> = at.chars().collect();
                            if let Some(problem) = matcher.match_pair_chars(&chars, &at) {
                                self.found.push(problem);
                                return;
                            }
                        }
                    }
                    continue;
                }
            }

            let Some(place) = &matcher.place else {
                if let Some(problem) = matcher.match_chars(&chars) {
                    self.found_one(problem);
                    return;
                }
                continue;
            };

            // Rust says the message first and the place after, Python the place first (the deepest frame last) and the
            // message a line or two after, so each two line matcher keeps the last of either it has seen
            if place.is_match(&chars) {
                if let Some(message) = self.last_message[index].take() {
                    let message: Vec<char> = message.chars().collect();
                    if let Some(problem) = matcher.match_pair_chars(&message, &chars) {
                        self.found.push(problem);
                        return;
                    }
                }
                self.last_place[index] = Some(line.clone());
            } else if matcher.pattern.is_match(&chars) {
                if let Some(at) = self.last_place[index].take() {
                    let at: Vec<char> = at.chars().collect();
                    if let Some(problem) = matcher.match_pair_chars(&chars, &at) {
                        self.found.push(problem);
                        return;
                    }
                }
                self.last_message[index] = Some(line.clone());
            }
        }
    }

    /// A problem whose file isn't there may have had the start of its path broken off onto the line before, when Windows'
    /// console wrapped the line in a way the reader couldn't see (NuGet's warning about a project was under
    /// `DL\Horizon.HIDL.csproj` when it was `Horizon.HIDL\Horizon.HIDL.csproj`). The line before, or its last word, is
    /// put back on the front when that makes a file that is there.
    fn rejoined(&self, problem: Problem) -> Problem {
        let (Some(exists), Some(before)) = (&self.exists, &self.line_before) else {
            return problem;
        };
        if before.is_empty() || problem.file.is_empty() || exists(&problem.file) {
            return problem;
        }

        let head = before.trim();
        let word = head.rfind(' ').map_or("", |space| &head[space + 1..]);
        for start in [head, word] {
            if !start.is_empty() && exists(&format!("{start}{}", problem.file)) {
                return Problem {
                    file: format!("{start}{}", problem.file),
                    ..problem
                };
            }
        }
        problem
    }

    fn found_one(&mut self, problem: Problem) {
        let problem = self.rejoined(problem);
        if let Some(before) = self.held.take() {
            self.found.push(before);
        }

        if problem.column == 0 && problem.matcher == "d" {
            self.held = Some(problem);
            self.held_for = 2;
            return;
        }

        self.found.push(problem);
    }
}
