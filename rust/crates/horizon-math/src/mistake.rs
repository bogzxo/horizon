use std::fmt;
use std::ops::Range;

/// Why a formula couldn't be laid out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mistake {
    /// A sentence for the person who wrote the formula.
    pub text: String,
    /// The part of the source it is about, in bytes.
    pub range: Range<usize>,
}

impl fmt::Display for Mistake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for Mistake {}

impl Mistake {
    pub(crate) fn of_all(source: &str, text: impl Into<String>) -> Self {
        Self { text: text.into(), range: 0..source.len() }
    }
}

/// Turns what the parser says into a sentence and the place it is about.
pub(crate) fn explain(source: &str, message: &str, place: Option<Range<usize>>) -> Mistake {
    // The parser says where it had to stop, which for a brace that nobody closed is the end of the source.
    if let Some(mistake) = without_partner(source) {
        return mistake;
    }
    let (text, about) = in_words(message);
    let place = place.filter(|place| !place.is_empty() && source.get(place.clone()).is_some());
    let range = match (about, place) {
        // What comes out of a command has places of its own, so a place only counts if it says the same.
        (Some(about), place) => {
            let there = place.map(|place| place.start).filter(|start| stands_at(source, about, *start));
            let anywhere = || source.match_indices(about).map(|(at, _)| at).find(|at| stands_at(source, about, *at));
            there.or_else(anywhere).map(|start| start..start + about.len())
        }
        (None, place) => place,
    };
    Mistake { text, range: range.unwrap_or(0..source.len()) }
}

/// Whether `about` is at `start`, and not only the beginning of a longer command.
fn stands_at(source: &str, about: &str, start: usize) -> bool {
    let is_command = about.starts_with('\\') && about.ends_with(|last: char| last.is_ascii_alphabetic());
    source.get(start..).and_then(|rest| rest.strip_prefix(about)).is_some_and(|rest| {
        !about.is_empty() && !(is_command && rest.starts_with(|next: char| next.is_ascii_alphabetic()))
    })
}

/// The sentence for a message of the parser, and what it names in the source.
fn in_words(message: &str) -> (String, Option<&str>) {
    let mut quoted = message.split('\'').skip(1).step_by(2);
    let (first, second) = (quoted.next(), quoted.next());
    if let Some(name) = message.strip_prefix("Undefined control sequence: ") {
        let text = match name {
            r"\ce" | r"\pu" => format!("Chemistry with {name} can't be shown yet."),
            r"\includegraphics" => format!("A formula can't show an image, so {name} doesn't work here."),
            _ => format!("The command {name} isn't known."),
        };
        return (text, Some(name));
    }
    if let Some(name) = message.strip_prefix("No such environment: ") {
        return (format!("The environment {name} isn't known."), Some(name));
    }
    if message.starts_with("Double superscript") {
        let text = "Two exponents follow each other. Braces say which belongs to which, as in x^{a^b}.";
        return (text.to_owned(), None);
    }
    if message.starts_with("Double subscript") {
        let text = "Two indices follow each other. Braces say which belongs to which, as in x_{a_b}.";
        return (text.to_owned(), None);
    }
    if message.starts_with("Expected & or") || message.starts_with("Expected '") {
        // The last one is what stands there.
        let found = message.rsplit_once(", got '").map(|(_, found)| found.trim_end_matches('\''));
        return match (found, message.starts_with("Expected '").then_some(first).flatten()) {
            (Some("&"), _) => ("An & only separates the columns of an environment, such as matrix or aligned.".to_owned(), Some("&")),
            (Some("EOF"), Some(expected)) => (format!("The formula ends where {expected} is still missing."), None),
            (Some("EOF"), None) => ("The formula ends too early.".to_owned(), None),
            (Some(found), Some("EOF") | None) => (format!("{found} has no place here."), Some(found)),
            (Some(found), Some(expected)) => (format!("There is {found} where {expected} should be."), Some(found)),
            (None, _) => (as_it_is(message), None),
        };
    }
    if message.starts_with("Expected group after") && let Some(sign) = first {
        return (format!("Nothing stands after {sign}."), Some(sign));
    }
    if message.starts_with("Got function") && let Some(command) = first {
        return (format!("{command} needs braces around it and its arguments here."), Some(command));
    }
    if message.starts_with("Expected group as") || message.starts_with("Expected argument") {
        return match first {
            Some(command) => (format!("{command} is missing an argument."), Some(command)),
            None => ("An argument is missing.".to_owned(), None),
        };
    }
    if message.starts_with("Unexpected end of input") {
        return ("The formula ends before its last command has all arguments.".to_owned(), None);
    }
    if message.starts_with("Can't use function") && let Some(command) = first {
        let text = if message.ends_with("math mode") {
            format!(r"{command} only works in text, such as in \text{{…}}.")
        } else {
            format!("{command} only works in a formula, and not in the text within one.")
        };
        return (text, Some(command));
    }
    if message.starts_with("Invalid color") && let Some(color) = first {
        return (format!("{color} isn't a color. Names such as red and values such as #c04000 are."), Some(color));
    }
    if (message.starts_with("Invalid size") || message.starts_with("Invalid unit")) && let Some(length) = first {
        return (format!("{length} isn't a length. One has a number and a unit, such as 2em or 3pt."), Some(length));
    }
    if message.starts_with("Invalid delimiter") && let Some(sign) = first {
        let text = match second {
            Some(command) => format!("{sign} isn't a bracket, so it can't stand after {command}."),
            None => format!("{sign} isn't a bracket."),
        };
        return (text, Some(sign));
    }
    if ["Too many expansions", "Recursion limit", "limit exceeded", "resource"].iter().any(|part| message.contains(part)) {
        return ("The formula is nested too deep, or a command in it uses itself.".to_owned(), None);
    }
    if let Some((_, name)) = message.split_once("attempting to redefine ") {
        let name = name.split(';').next().unwrap_or(name);
        return (format!(r"{name} exists already. \renewcommand gives it a new meaning."), Some(name));
    }
    if let Some((_, name)) = message.split_once("when command ") {
        let name = name.split(' ').next().unwrap_or(name);
        return (format!(r"{name} doesn't exist yet. \newcommand makes it."), Some(name));
    }
    if message.starts_with("Too many tab characters") {
        return ("This row has more columns than its environment can take.".to_owned(), Some("&"));
    }
    if message.starts_with("only one infix operator") {
        return (r"Only one \over or \choose fits into a pair of braces.".to_owned(), None);
    }
    if message.starts_with(r"Multiple \tag") {
        return (r"A row can only have one \tag.".to_owned(), None);
    }
    (as_it_is(message), None)
}

/// For a message that has no sentence of its own.
fn as_it_is(message: &str) -> String {
    format!("The formula can't be read. The reason given is \"{}\".", message.trim_end_matches('.'))
}

/// What opens something in a formula.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Opens<'a> {
    Brace,
    Left,
    Begin(&'a str),
}

struct Opened<'a> {
    what: Opens<'a>,
    range: Range<usize>,
}

/// The brace, `\left` or `\begin` without its partner that is responsible for a formula that ends too early or too late.
fn without_partner(source: &str) -> Option<Mistake> {
    let mut open: Vec<Opened<'_>> = Vec::new();
    let mut at = 0;
    while let Some(next) = source[at..].chars().next() {
        let start = at;
        at += next.len_utf8();
        let (what, closes) = match next {
            '{' => (Opens::Brace, false),
            '}' => (Opens::Brace, true),
            // The rest of the line is a comment.
            '%' => {
                at = source[at..].find('\n').map_or(source.len(), |end| at + end);
                continue;
            }
            '\\' => {
                let letters = source[at..].bytes().take_while(u8::is_ascii_alphabetic).count();
                if letters == 0 {
                    at += source[at..].chars().next().map_or(0, char::len_utf8);
                    continue;
                }
                let command = &source[at..at + letters];
                at += letters;
                match command {
                    "left" => (Opens::Left, false),
                    "right" => (Opens::Left, true),
                    "begin" | "end" => {
                        let Some((name, end)) = name_in_braces(source, at) else {
                            continue;
                        };
                        at = end;
                        (Opens::Begin(name), command == "end")
                    }
                    "verb" => {
                        at += usize::from(source[at..].starts_with('*'));
                        if let Some(sign) = source[at..].chars().next() {
                            let inside = at + sign.len_utf8();
                            at = source[inside..].find(sign).map_or(source.len(), |end| inside + end + sign.len_utf8());
                        }
                        continue;
                    }
                    _ => continue,
                }
            }
            _ => continue,
        };
        let range = start..at;
        if !closes {
            open.push(Opened { what, range });
            continue;
        }
        if open.last().is_some_and(|last| last.what == what) {
            open.pop();
        } else if let Some(last) = open.last().filter(|_| open.iter().any(|opened| opened.what == what)) {
            // Its partner is further out, so what was opened last isn't closed.
            return Some(never_closed(last));
        } else {
            return Some(never_opened(what, range, open.last()));
        }
    }
    open.last().map(never_closed)
}

/// The letter or digit after a `\left`, `\right` or `\middle` that needs a bracket there. The library would stretch it like
/// one. Only looks at what is written in the source, so a command that stands for a letter isn't found.
pub(crate) fn without_bracket(source: &str) -> Option<Mistake> {
    let mut at = 0;
    while let Some(found) = source[at..].find(['\\', '%']) {
        let start = at + found;
        let rest = &source[start + 1..];
        if source[start..].starts_with('%') {
            at = rest.find('\n').map_or(source.len(), |end| start + 1 + end);
            continue;
        }
        let letters = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        if letters == 0 {
            // The sign belongs to the backslash, as in `\\left` after the end of a row.
            at = start + 1 + rest.chars().next().map_or(0, char::len_utf8);
            continue;
        }
        at = start + 1 + letters;
        let command = &source[start..at];
        if !matches!(command, r"\left" | r"\right" | r"\middle") {
            continue;
        }
        let behind = source[at..].trim_start();
        if let Some(sign) = behind.chars().next().filter(|sign| sign.is_alphanumeric()) {
            let from = source.len() - behind.len();
            let (text, _) = in_words(&format!("Invalid delimiter '{sign}' after '{command}'"));
            return Some(Mistake { text, range: from..from + sign.len_utf8() });
        }
    }
    None
}

/// The name after `\begin` or `\end`, and where its brace closes.
fn name_in_braces(source: &str, at: usize) -> Option<(&str, usize)> {
    let inside = source[at..].trim_start().strip_prefix('{')?;
    let start = source.len() - inside.len();
    let end = start + inside.find('}')?;
    Some((&source[start..end], end + 1))
}

fn never_closed(opened: &Opened<'_>) -> Mistake {
    let text = match opened.what {
        Opens::Brace => "This { is never closed.".to_owned(),
        Opens::Left => r"This \left has no \right.".to_owned(),
        Opens::Begin(name) => format!(r"This \begin{{{name}}} has no \end{{{name}}}."),
    };
    Mistake { text, range: opened.range.clone() }
}

fn never_opened(what: Opens<'_>, range: Range<usize>, inside_of: Option<&Opened<'_>>) -> Mistake {
    let text = match (what, inside_of.map(|opened| opened.what)) {
        (Opens::Begin(name), Some(Opens::Begin(begun))) => {
            format!(r"\begin{{{begun}}} can't be closed with \end{{{name}}}.")
        }
        (Opens::Begin(name), _) => format!(r"This \end{{{name}}} has no \begin{{{name}}}."),
        (Opens::Brace, _) => "This } closes nothing.".to_owned(),
        (Opens::Left, _) => r"This \right has no \left.".to_owned(),
    };
    Mistake { text, range }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Style, layout};

    /// What is said about `source`, and the part of it that is meant.
    fn said(source: &str) -> (String, &str) {
        let mistake = layout(source, Style::Display, &|_| None).expect_err(source);
        (mistake.text, &source[mistake.range])
    }

    #[test]
    fn what_is_never_closed_is_named_where_it_opens() {
        assert_eq!(said(r"\frac{a}{b"), ("This { is never closed.".to_owned(), "{"));
        assert_eq!(said(r"\left( \frac{a}{b}"), (r"This \left has no \right.".to_owned(), r"\left"));
        assert_eq!(said(r"\left( x_{1 \right)").0, "This { is never closed.");
        assert_eq!(
            said(r"\begin{matrix} a & b"),
            (r"This \begin{matrix} has no \end{matrix}.".to_owned(), r"\begin{matrix}")
        );
    }

    #[test]
    fn what_closes_nothing_is_named() {
        assert_eq!(said("a}"), ("This } closes nothing.".to_owned(), "}"));
        assert_eq!(said(r"x \right)"), (r"This \right has no \left.".to_owned(), r"\right"));
        assert_eq!(said(r"\end{matrix}"), (r"This \end{matrix} has no \begin{matrix}.".to_owned(), r"\end{matrix}"));
        assert_eq!(
            said(r"\begin{matrix} a \end{pmatrix}"),
            (r"\begin{matrix} can't be closed with \end{pmatrix}.".to_owned(), r"\end{pmatrix}")
        );
    }

    #[test]
    fn braces_that_are_letters_or_in_a_comment_do_not_count() {
        for source in [r"\{ a", "a % {\n b", r"\verb|{| a", r"\left\{ a \right.", r"\begin{matrix} \left( a \right] \end{matrix}"] {
            assert_eq!(without_partner(source), None, "{source}");
        }
    }

    #[test]
    fn a_command_that_is_not_known_is_named() {
        assert_eq!(said(r"a + \foo{x}"), (r"The command \foo isn't known.".to_owned(), r"\foo"));
        assert_eq!(said(r"\ce{H2O}"), (r"Chemistry with \ce can't be shown yet.".to_owned(), r"\ce"));
        assert_eq!(said(r"\includegraphics{a.png}").1, r"\includegraphics");
        assert_eq!(said(r"\begin{foo} a \end{foo}"), ("The environment foo isn't known.".to_owned(), "foo"));
    }

    #[test]
    fn the_other_usual_mistakes_have_a_sentence() {
        let (text, place) = said("x^2^3");
        assert!(text.starts_with("Two exponents follow each other."), "{text}");
        assert_eq!(place, "^");
        assert_eq!(said("a & b").1, "&");
        assert_eq!(said("x^"), ("Nothing stands after ^.".to_owned(), "^"));
        assert_eq!(said(r"\textcolor{#12}{x}").1, "#12");
        assert_eq!(
            said(r"\left x y \right)"),
            (r"x isn't a bracket, so it can't stand after \left.".to_owned(), "x")
        );
        assert_eq!(said(r"\left( y \right 2").1, "2");
        for source in ["\\left( % \\left x\n y \\right.", r"\left\{ a \middle| b \right]", r"\begin{matrix} a \\left \end{matrix}"] {
            assert_eq!(without_bracket(source), None, "{source}");
        }
        for source in [r"\frac", r"\frac{a}", r"\def\a{\a}\a", r"\sqrt[3", r"\newcommand{\alpha}{b}", r"\text{\alpha}"] {
            let text = said(source).0;
            assert!(!text.contains("The reason given"), "{source} is explained with {text}");
        }
    }

    #[test]
    fn a_place_from_within_a_command_is_not_taken_for_one_of_the_source() {
        let mistake = explain(r"\bar{x} \foo", r"Undefined control sequence: \foo", Some(1..5));
        assert_eq!(mistake.range, 8..12);
        let mistake = explain(r"\foobar \foo", r"Undefined control sequence: \foo", None);
        assert_eq!(mistake.range, 8..12);
        let mistake = explain("äb", "Something", Some(1..2));
        assert_eq!(mistake.range, 0..3);
    }
}
