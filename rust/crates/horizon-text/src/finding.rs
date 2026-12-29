//! Searching a text and replacing what is found.

use std::borrow::Cow;
use std::ops::Range;

use regex::{Captures, Match, Regex, RegexBuilder};

use crate::{EditKind, FindOptions, TextDocument, TextEdit, TextPosition, keep_case};

/// A match, from its first character to behind its last one.
type Found = (TextPosition, TextPosition);

/// A search that is ready to run.
#[derive(Clone, Debug)]
pub struct Finder {
    regex: Regex,
    options: FindOptions,
    /// It names the end of a line, so it is let loose on all lines as one text.
    over_lines: bool,
}

/// Text to search in, one line or all of them.
struct Piece<'a> {
    text: Cow<'a, str>,
    line: usize,
    /// Where each line begins, nothing for a single one.
    starts: Vec<usize>,
}

impl Piece<'_> {
    fn position(&self, at: usize) -> TextPosition {
        let line = self.starts.partition_point(|start| *start <= at).saturating_sub(1);
        let start = self.starts.get(line).copied().unwrap_or(0);
        TextPosition::new(self.line + line, at - start)
    }

    fn found(&self, found: &Match<'_>) -> Found {
        (self.position(found.start()), self.position(found.end()))
    }
}

/// The regular expression that finds `query` as it is, with `\n` for the end of a line.
pub fn literal_pattern(query: &str) -> String {
    regex::escape(query).replace("\r\n", "\n").replace(['\r', '\n'], "\\n").replace('\t', "\\t")
}

/// The regular expression for all lines as one text when it names the end of a line, `None` when a match stays in one. Every
/// line ends in one character there, whatever the file has on the disk.
pub fn pattern_over_lines(query: &str) -> Option<String> {
    let (mut pattern, mut over) = (String::with_capacity(query.len()), query.contains('\n'));
    let mut rest = query;
    while let Some(at) = rest.find('\\') {
        pattern.push_str(&rest[..at]);
        rest = &rest[at..];
        rest = if let Some(rest) = rest.strip_prefix("\\r\\n").or_else(|| rest.strip_prefix("\\n")) {
            pattern.push_str("\\n");
            over = true;
            rest
        } else {
            let len = 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
            pattern.push_str(&rest[..len]);
            &rest[len..]
        };
    }
    pattern.push_str(rest);
    over.then_some(pattern)
}

/// What `with` puts in the place of a match of `regex`, which stands between the two texts of `around`.
///
/// `\n` is a new line, `\t` a tab and `\\` a backslash. `$1`, `${1}` and `${name}` are groups, `$0` and `$&` the match, `$+` the last group,
/// `` $` `` and `$'` what comes before and behind the match, `$_` the whole text and `$$` a dollar sign. In front of any of them `\u` and `\l` write
/// one letter large or small, `\U` and `\L` all that are left. What means nothing of this stays as it is written.
pub fn filled_in(with: &str, regex: &Regex, captures: &Captures<'_>, around: [&str; 2]) -> String {
    let mut out = String::with_capacity(with.len() + 16);
    let mut rest = with;
    while let Some(ch) = rest.chars().next() {
        let pairs = rest.as_bytes().chunks_exact(2);
        let cases = 2 * pairs.take_while(|pair| matches!(pair, [b'\\', b'u' | b'l' | b'U' | b'L'])).count();
        if let Some((text, behind)) = rest[cases..].strip_prefix('$').and_then(|name| group(name, regex, captures, around)) {
            write_in_case(&text, &rest[..cases], &mut out);
            rest = behind;
            continue;
        }
        let (meant, length) = match rest.as_bytes() {
            [b'\\', b'n', ..] => ('\n', 2),
            [b'\\', b't', ..] => ('\t', 2),
            [b'\\', b'\\', ..] => ('\\', 2),
            _ => (ch, ch.len_utf8()),
        };
        out.push(meant);
        rest = &rest[length..];
    }
    out
}

/// What the name behind a dollar sign stands for, and what follows the name.
fn group<'a>(name: &'a str, regex: &Regex, captures: &Captures<'a>, [before, behind]: [&'a str; 2]) -> Option<(Cow<'a, str>, &'a str)> {
    let numbered = |number: usize| captures.get(number).map_or("", |found| found.as_str());
    let text = match name.as_bytes().first()? {
        b'$' => "$",
        b'&' => numbered(0),
        b'`' => before,
        b'\'' => behind,
        b'+' => numbered(captures.len().saturating_sub(1)),
        b'_' => return Some((Cow::Owned([before, numbered(0), behind].concat()), &name[1..])),
        b'{' => {
            let (name, rest) = name[1..].split_once('}')?;
            let text = match name.parse::<usize>() {
                Ok(number) => (number < captures.len()).then(|| numbered(number)),
                // A named group that didn't take part gives nothing.
                Err(_) => regex.capture_names().flatten().any(|known| known == name).then(|| captures.name(name).map_or("", |found| found.as_str())),
            };
            return Some((Cow::Borrowed(text?), rest));
        }
        _ => {
            let digits = name.bytes().take_while(u8::is_ascii_digit).count();
            let number = name[..digits].parse::<usize>().ok().filter(|number| *number < captures.len())?;
            return Some((Cow::Borrowed(numbered(number)), &name[digits..]));
        }
    };
    Some((Cow::Borrowed(text), &name[1..]))
}

/// `cases` are some of `\u`, `\l`, `\U` and `\L`.
fn write_in_case(text: &str, cases: &str, out: &mut String) {
    let mut cases = cases.chars().filter(|ch| *ch != '\\').peekable();
    for ch in text.chars() {
        let case = cases.peek().copied();
        if matches!(case, Some('u' | 'l')) {
            cases.next();
        }
        match case {
            Some('u' | 'U') => out.extend(ch.to_uppercase()),
            Some('l' | 'L') => out.extend(ch.to_lowercase()),
            _ => out.push(ch),
        }
    }
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// Whether no letter goes on before or behind this part of the text.
fn is_whole_word(text: &str, start: usize, end: usize) -> bool {
    let found = &text[start..end];
    let (Some(first), Some(last)) = (found.chars().next(), found.chars().next_back()) else {
        return true;
    };
    let goes_on = |edge: char, beyond: Option<char>| is_word(edge) && beyond.is_some_and(is_word);
    !goes_on(first, text[..start].chars().next_back()) && !goes_on(last, text[end..].chars().next())
}

impl Finder {
    /// The search for `query`, or what is wrong with it.
    pub fn new(query: &str, options: FindOptions) -> Result<Self, String> {
        let plain = if options.regex { Cow::Borrowed(query) } else { Cow::Owned(regex::escape(query)) };
        let pattern = pattern_over_lines(&plain);
        let over_lines = pattern.is_some();
        let regex = RegexBuilder::new(pattern.as_deref().unwrap_or(&plain))
            .case_insensitive(!options.match_case)
            .multi_line(over_lines)
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self { regex, options, over_lines })
    }

    /// Whether a match can go on in the next line. Such a search looks at the whole text every time.
    pub fn goes_over_lines(&self) -> bool {
        self.over_lines
    }

    fn counts(&self, text: &str, found: &Match<'_>) -> bool {
        !self.options.whole_word || is_whole_word(text, found.start(), found.end())
    }

    /// The matches in a piece of text.
    fn matches<'a>(&'a self, piece: &'a Piece<'a>) -> impl Iterator<Item = Found> + 'a {
        let all = self.regex.find_iter(&piece.text);
        all.filter(move |found| self.counts(&piece.text, found)).map(move |found| piece.found(&found))
    }

    /// The matches with their groups, for replacing them.
    fn captures<'a>(&'a self, piece: &'a Piece<'a>) -> impl Iterator<Item = (Found, Captures<'a>)> + 'a {
        self.regex.captures_iter(&piece.text).filter_map(move |captures| {
            let all = captures.get(0)?;
            self.counts(&piece.text, &all).then(|| (piece.found(&all), captures))
        })
    }

    /// What takes the place of a match in `text`.
    fn fill(&self, text: &str, captures: &Captures<'_>, with: &str) -> String {
        let found = &captures[0];
        let put_in = if self.options.regex {
            let at = captures.get_match().range();
            filled_in(with, &self.regex, captures, [&text[..at.start], &text[at.end..]])
        } else {
            with.to_owned()
        };
        if self.options.keep_case { keep_case(found, &put_in) } else { put_in }
    }
}

impl TextDocument {
    /// The lines to search in, each of them alone or, for a search that goes over their ends, all lines of the text at once.
    /// Hidden lines are left out.
    fn pieces(&self, finder: &Finder, lines: Range<usize>) -> impl DoubleEndedIterator<Item = Piece<'_>> {
        let end = lines.end.min(self.lines.len());
        let (whole, single) =
            if finder.over_lines { (self.stretches(), 0..0) } else { (Vec::new(), lines.start.min(end)..end) };
        let whole = whole.into_iter().map(move |stretch| {
            let line = stretch.start;
            let mut start = 0;
            let starts = self.lines[stretch.clone()].iter().map(|line| {
                let at = start;
                start += line.len() + 1;
                at
            });
            let starts = starts.collect();
            Piece { text: Cow::Owned(self.lines[stretch].join("\n")), line, starts }
        });
        let single = single.filter(move |line| !self.is_line_hidden(*line));
        let single = single.map(move |line| Piece { text: Cow::Borrowed(self.lines[line].as_str()), line, starts: Vec::new() });
        whole.into_iter().chain(single)
    }

    fn finder(&mut self, query: &str, options: FindOptions) -> Option<Finder> {
        let made = Finder::new(query, options);
        self.find_error = made.as_ref().err().cloned();
        made.ok()
    }

    /// Adds the matches that touch these lines, from the first to before the last.
    pub fn matches_in_lines(&self, finder: &Finder, lines: Range<usize>, out: &mut Vec<Found>) {
        for piece in self.pieces(finder, lines.clone()) {
            out.extend(finder.matches(&piece).filter(|(start, end)| start.line < lines.end && end.line >= lines.start));
        }
    }

    /// Selects the next match, or the one before with `forward` off, and goes round at the end.
    pub fn find(&mut self, query: &str, options: FindOptions, forward: bool) -> bool {
        let start = if forward { self.selection_end() } else { self.selection_start() };
        self.find_from(query, options, start, forward)
    }

    pub fn find_from(&mut self, query: &str, options: FindOptions, from: TextPosition, forward: bool) -> bool {
        let Some(finder) = self.finder(query, options) else {
            return false;
        };
        // The second look is for a match around the place itself.
        let edge = if forward { TextPosition::default() } else { self.end_position() };
        let found = self.search(&finder, from, forward).or_else(|| self.search(&finder, edge, forward));
        if let Some((start, end)) = found {
            self.select(start, end);
        }
        found.is_some()
    }

    fn search(&self, finder: &Finder, from: TextPosition, forward: bool) -> Option<Found> {
        let line = from.line.min(self.lines.len().checked_sub(1)?);
        let (before, behind) = (0..line + 1, line..self.lines.len());
        if forward {
            self.pieces(finder, behind)
                .find_map(|piece| finder.matches(&piece).find(|(start, _)| *start >= from))
                .or_else(|| self.pieces(finder, before).find_map(|piece| finder.matches(&piece).find(|(start, end)| *start < from && *end <= from)))
        } else {
            self.pieces(finder, before)
                .rev()
                .find_map(|piece| finder.matches(&piece).filter(|(_, end)| *end <= from).last())
                .or_else(|| self.pieces(finder, behind).rev().find_map(|piece| finder.matches(&piece).filter(|(start, _)| *start >= from).last()))
        }
    }

    /// Every match in the text.
    pub fn find_all(&mut self, query: &str, options: FindOptions) -> Vec<Found> {
        let mut out = Vec::new();
        if let Some(finder) = self.finder(query, options) {
            self.matches_in_lines(&finder, 0..self.lines.len(), &mut out);
        }
        out
    }

    /// The edits that replace every match, or those between two places.
    pub fn replacement_edits(&mut self, query: &str, with: &str, options: FindOptions, scope: Option<Found>) -> Vec<TextEdit> {
        let Some(finder) = self.finder(query, options) else {
            return Vec::new();
        };
        let (low, high) = scope.unwrap_or((TextPosition::default(), self.end_position()));
        let mut edits = Vec::new();
        for piece in self.pieces(&finder, low.line..high.line + 1) {
            let found = finder.captures(&piece).filter(|((start, end), _)| *start >= low && *end <= high);
            edits.extend(found.map(|((start, end), captures)| TextEdit { start, end, text: finder.fill(&piece.text, &captures, with) }));
        }
        edits
    }

    pub fn replace_all(&mut self, query: &str, with: &str, options: FindOptions) -> usize {
        let edits = self.replacement_edits(query, with, options, None);
        if self.apply_edits(&edits) { edits.len() } else { 0 }
    }

    /// Replaces the match that is selected and selects the next one. `false` when none was selected, then it only finds one.
    pub fn replace_next(&mut self, query: &str, with: &str, options: FindOptions) -> bool {
        let Some(finder) = self.finder(query, options) else {
            return false;
        };
        let selected = (self.selection_start(), self.selection_end());
        let text = self.has_selection().then(|| {
            let mut pieces = self.pieces(&finder, selected.0.line..selected.0.line + 1);
            pieces.find_map(|piece| {
                let found = finder.captures(&piece).find(|(found, _)| *found == selected);
                found.map(|(_, captures)| finder.fill(&piece.text, &captures, with))
            })
        });
        let text = text.flatten();
        if let Some(text) = &text {
            self.record(EditKind::Other);
            self.delete_raw(selected.0, selected.1);
            let end = self.insert_raw(selected.0, text);
            self.caret = end;
            self.anchor = end;
            self.preferred_column = self.grapheme_column(self.caret);
            self.last_kind = EditKind::Other;
            self.touch();
        }
        let _ = self.find(query, options, true);
        text.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regex() -> FindOptions {
        FindOptions { regex: true, match_case: true, ..FindOptions::default() }
    }

    fn at(line: usize, column: usize) -> TextPosition {
        TextPosition::new(line, column)
    }

    #[test]
    fn a_search_goes_over_the_end_of_a_line_when_it_says_so() {
        let mut document = TextDocument::from_text("if a {\n    b();\n}\n\n\nif c {\n}\n");
        assert_eq!(document.find_all(r"\{\n\s+\w", regex()), [(at(0, 5), at(1, 5))]);
        // The ends of the lines are the same, however a file has them.
        assert_eq!(document.find_all(r"\{\r\n\}", regex()), [(at(5, 5), at(6, 1))]);
        assert_eq!(document.find_all(r"\{\r?\n\}", regex()), [(at(5, 5), at(6, 1))]);
        // A line begins and ends in the middle of the text too, and a dot stays in its line.
        assert_eq!(document.find_all(r"^\}$\n", regex()), [(at(2, 0), at(3, 0)), (at(6, 0), at(7, 0))]);
        assert_eq!(document.find_all(r"\n.*\{", regex()), [(at(4, 0), at(5, 6))]);
        // Without a word on the end of a line each of them is searched alone, and a backslash before an n is no such word.
        assert!(document.find_all(r"\{\s+", regex()).is_empty());
        assert_eq!(pattern_over_lines(r"a\\n"), None);
        assert_eq!(pattern_over_lines(r"\\\r\nä\").as_deref(), Some(r"\\\nä\"));
        // A backslash and an n in plain text aren't one either.
        assert!(!Finder::new(r"\n", FindOptions::default()).expect("a search").goes_over_lines());
    }

    #[test]
    fn matches_over_lines_are_found_in_both_directions_and_replaced() {
        let mut document = TextDocument::from_text("a\n\n\nb\n\nc");
        let blank = r"\n{2,}";
        for (start, end) in [(at(0, 1), at(3, 0)), (at(3, 1), at(5, 0)), (at(0, 1), at(3, 0))] {
            assert!(document.find(blank, regex(), true));
            assert_eq!((document.selection_start(), document.selection_end()), (start, end));
        }
        assert!(document.find(blank, regex(), false));
        assert_eq!(document.selection_start(), at(3, 1));
        assert!(document.replace_next(blank, r"\n", regex()));
        assert_eq!(document.text(), "a\n\n\nb\nc");
        assert_eq!(document.selection_start(), at(0, 1), "the next one is selected");
        assert_eq!(document.replace_all(blank, r"\n", regex()), 1);
        assert_eq!(document.text(), "a\nb\nc");
        document.undo();
        assert_eq!(document.text(), "a\n\n\nb\nc");
        // Only what lies between two places.
        let edits = document.replacement_edits(r"\n", "", regex(), Some((at(1, 0), at(3, 1))));
        assert_eq!(edits.iter().map(|edit| edit.start.line).collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn a_replacement_can_have_new_lines_and_tabs() {
        let mut document = TextDocument::from_text("one, two");
        assert_eq!(document.replace_all(r"(\w+), (\w+)", r"$2:\n\t$1\\n", regex()), 1);
        assert_eq!(document.text(), "two:\n\tone\\n");
        // What isn't a regular expression is put in as it is.
        assert_eq!(document.replace_all("two", r"\n", FindOptions::default()), 1);
        assert_eq!(document.text(), "\\n:\n\tone\\n");
    }

    #[test]
    fn groups_go_into_a_replacement_in_large_or_small_letters() {
        for (with, becomes) in [
            ("$1$2$3", "(max width)"),
            // A letter behind the number of a group isn't part of its name.
            ("$1of_$2", "(maxof_ width)"),
            ("${first}Of$0", "(maxOfmax width)"),
            (r"\u$1\U$2", "(Max WIDTH)"),
            (r"\u\u$1", "(MAx)"),
            (r"\U${first}_\L$1", "(MAX_max)"),
            (r"\l\U$1", "(mAX)"),
            (r"$`$'$$1", "(()$1)"),
            // Neither a group nor a sign, so it stays.
            (r"\u{e9} \d $9 ${none} $", r"(\u{e9} \d $9 ${none} $)"),
            (r"\\u$1", r"(\umax)"),
        ] {
            let mut document = TextDocument::from_text("(max width)");
            assert_eq!(document.replace_all(r"(?<first>\w+)( \w+)(x)?", with, regex()), 1);
            assert_eq!(document.text(), becomes, "{with}");
        }
    }

    #[test]
    fn a_text_of_several_lines_becomes_a_search() {
        let mut document = TextDocument::from_text("x\nf(a);\n\tg();\ny");
        let pattern = literal_pattern("f(a);\r\n\tg()");
        assert_eq!(pattern, r"f\(a\);\n\tg\(\)");
        assert_eq!(document.find_all(&pattern, regex()), [(at(1, 0), at(2, 4))]);
    }
}
