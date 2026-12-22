//! A small backtracking pattern matcher for the terminal's output rules and problem matchers.
//!
//! The C# terminal writes its rules as .NET regular expressions, and plugins add their own. This crate has no regex
//! dependency (and the same code has to build for the browser), so this is the part of the syntax those patterns use,
//! with the same meaning: literals and escapes (`\d \w \s \b \x1B \u00e9` and the like), `.`, classes with ranges and
//! negation, groups (plain, `(?:..)` and named `(?<name>..)`), alternation, the greedy and lazy quantifiers
//! (`* + ? {n} {n,} {n,m}`), the anchors `^ $`, and lookahead and lookbehind (`(?=..) (?!..) (?<=..) (?<!..)`).
//!
//! Text is a slice of `char`, so a position is a column of a terminal row and an index is a cell. A match runs on a
//! step budget, so a pattern that backtracks without end (a plugin's) finds nothing rather than stopping a frame, the
//! way the C# patterns have a 20 millisecond timeout.

use std::fmt;

/// Why a pattern could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternError {
    pub message: String,
    /// Where in the pattern, as a character index.
    pub at: usize,
}

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (at {})", self.message, self.at)
    }
}

impl std::error::Error for PatternError {}

#[derive(Clone, Debug)]
enum ClassItem {
    Range(char, char),
    Digit(bool),
    Word(bool),
    Space(bool),
}

#[derive(Clone, Debug)]
struct Class {
    negate: bool,
    items: Vec<ClassItem>,
}

#[derive(Clone, Debug)]
enum Node {
    Char(char),
    Any,
    Class(Class),
    Start,
    End,
    WordBoundary(bool),
    Group(Box<Node>, Option<usize>),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat {
        node: Box<Node>,
        min: usize,
        max: usize,
        lazy: bool,
    },
    Look {
        node: Box<Node>,
        ahead: bool,
        negate: bool,
        /// For a lookbehind, how many characters it can take (least, most), None when there is no most.
        width: Option<(usize, usize)>,
    },
}

impl Node {
    /// The least and the most characters the node takes, None for no most.
    fn width(&self) -> Option<(usize, usize)> {
        match self {
            Node::Char(_) | Node::Any | Node::Class(_) => Some((1, 1)),
            Node::Start | Node::End | Node::WordBoundary(_) | Node::Look { .. } => Some((0, 0)),
            Node::Group(inner, _) => inner.width(),
            Node::Concat(items) => items.iter().try_fold((0usize, 0usize), |(least, most), item| {
                let (a, b) = item.width()?;
                Some((least + a, most.checked_add(b)?))
            }),
            Node::Alt(branches) => branches.iter().try_fold((usize::MAX, 0usize), |(least, most), branch| {
                let (a, b) = branch.width()?;
                Some((least.min(a), most.max(b)))
            }),
            Node::Repeat { node, min, max, .. } => {
                let (a, b) = node.width()?;
                let most = if *max == usize::MAX { if b == 0 { 0 } else { return None } } else { b.checked_mul(*max)? };
                Some((a.saturating_mul(*min), most))
            }
        }
    }
}

/// Where a pattern matched and where each group did, in characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub start: usize,
    pub end: usize,
    caps: Vec<Option<(usize, usize)>>,
}

impl Match {
    #[must_use]
    pub fn len(&self) -> usize {
        self.end - self.start
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.end == self.start
    }

    /// A group by number, 0 is the whole match.
    #[must_use]
    pub fn group(&self, index: usize) -> Option<(usize, usize)> {
        if index == 0 {
            Some((self.start, self.end))
        } else {
            self.caps.get(index).copied().flatten()
        }
    }
}

/// A pattern, read once and matched as often as needed.
#[derive(Clone, Debug)]
pub struct Pattern {
    source: String,
    root: Node,
    names: Vec<Option<String>>,
    ignore_case: bool,
    anchored: bool,
}

impl Pattern {
    /// A pattern read from its text, `ignore_case` for the letters of it to match either case.
    pub fn new(source: &str, ignore_case: bool) -> Result<Self, PatternError> {
        let chars: Vec<char> = source.chars().collect();
        let mut parser = Parser {
            chars: &chars,
            at: 0,
            names: vec![None],
        };
        let root = parser.alternation()?;
        if parser.at < chars.len() {
            return Err(parser.error("unbalanced )"));
        }
        let anchored = match &root {
            Node::Concat(items) => matches!(items.first(), Some(Node::Start)),
            Node::Start => true,
            _ => false,
        };
        Ok(Self {
            source: source.to_string(),
            root,
            names: parser.names,
            ignore_case,
            anchored,
        })
    }

    /// The text the pattern was made from.
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The number of a named group, None for a name the pattern doesn't have.
    #[must_use]
    pub fn group_index(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n.as_deref() == Some(name))
    }

    /// The span of a named group of a match, None when the group didn't take part.
    #[must_use]
    pub fn named(&self, found: &Match, name: &str) -> Option<(usize, usize)> {
        found.group(self.group_index(name)?)
    }

    /// The first match from a position on, with the text before it there for the lookbehinds. None for no match, and
    /// for a pattern that used up its steps.
    #[must_use]
    pub fn find_at(&self, text: &[char], from: usize) -> Option<Match> {
        let mut state = State {
            text,
            caps: vec![None; self.names.len()],
            steps: 0,
            budget: 20_000 + 64 * text.len(),
            exhausted: false,
            ignore_case: self.ignore_case,
        };
        if self.anchored && from > 0 {
            return None;
        }
        let last = if self.anchored { 0 } else { text.len() };
        for start in from..=last {
            for cap in &mut state.caps {
                *cap = None;
            }
            let mut end = start;
            if self.root.run(start, &mut state, &mut |p, _| {
                end = p;
                true
            }) {
                return Some(Match {
                    start,
                    end,
                    caps: state.caps,
                });
            }
            if state.exhausted {
                return None;
            }
        }
        None
    }

    /// The first match in a text.
    #[must_use]
    pub fn find(&self, text: &[char]) -> Option<Match> {
        self.find_at(text, 0)
    }

    /// Whether the pattern matches anywhere in a text.
    #[must_use]
    pub fn is_match(&self, text: &[char]) -> bool {
        self.find_at(text, 0).is_some()
    }

    /// Every match from the left, one after another and not over each other, an empty one moves on by a character.
    #[must_use]
    pub fn find_all(&self, text: &[char]) -> Vec<Match> {
        let mut found = Vec::new();
        let mut at = 0;
        while at <= text.len() {
            let Some(next) = self.find_at(text, at) else {
                break;
            };
            at = if next.end == next.start { next.end + 1 } else { next.end };
            found.push(next);
        }
        found
    }
}

struct State<'t> {
    text: &'t [char],
    caps: Vec<Option<(usize, usize)>>,
    steps: usize,
    budget: usize,
    exhausted: bool,
    ignore_case: bool,
}

impl State<'_> {
    fn spend(&mut self) -> bool {
        self.steps += 1;
        if self.steps > self.budget {
            self.exhausted = true;
        }
        !self.exhausted
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_digit(c: char) -> bool {
    c.is_ascii_digit() || (!c.is_ascii() && c.is_numeric())
}

fn same_letter(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

impl Class {
    fn has(&self, c: char, ignore_case: bool) -> bool {
        let hit = |c: char| {
            self.items.iter().any(|item| match *item {
                ClassItem::Range(lo, hi) => lo <= c && c <= hi,
                ClassItem::Digit(negated) => is_digit(c) != negated,
                ClassItem::Word(negated) => is_word(c) != negated,
                ClassItem::Space(negated) => c.is_whitespace() != negated,
            })
        };
        let mut found = hit(c);
        if !found && ignore_case {
            found = c.to_lowercase().any(hit) || c.to_uppercase().any(hit);
        }
        found != self.negate
    }
}

/// A node that takes exactly one character, a repeat of it can be counted rather than backtracked into a frame each.
fn single(node: &Node, c: char, ignore_case: bool) -> Option<bool> {
    match node {
        Node::Char(want) => Some(if ignore_case { same_letter(*want, c) } else { *want == c }),
        Node::Any => Some(c != '\n'),
        Node::Class(class) => Some(class.has(c, ignore_case)),
        _ => None,
    }
}

type Next<'a, 't> = &'a mut dyn FnMut(usize, &mut State<'t>) -> bool;

impl Node {
    fn run<'t>(&self, pos: usize, st: &mut State<'t>, k: Next<'_, 't>) -> bool {
        if !st.spend() {
            return false;
        }
        match self {
            Node::Char(_) | Node::Any | Node::Class(_) => match st.text.get(pos) {
                Some(&c) if single(self, c, st.ignore_case) == Some(true) => k(pos + 1, st),
                _ => false,
            },
            Node::Start => pos == 0 && k(pos, st),
            Node::End => pos == st.text.len() && k(pos, st),
            Node::WordBoundary(want) => {
                let before = pos > 0 && is_word(st.text[pos - 1]);
                let after = st.text.get(pos).is_some_and(|&c| is_word(c));
                (before != after) == *want && k(pos, st)
            }
            Node::Group(inner, index) => match index {
                None => inner.run(pos, st, k),
                Some(i) => {
                    let i = *i;
                    inner.run(pos, st, &mut |p, st| {
                        let old = st.caps[i];
                        st.caps[i] = Some((pos, p));
                        if k(p, st) {
                            true
                        } else {
                            st.caps[i] = old;
                            false
                        }
                    })
                }
            },
            Node::Concat(items) => sequence(items, 0, pos, st, k),
            Node::Alt(branches) => {
                for branch in branches {
                    if branch.run(pos, st, k) {
                        return true;
                    }
                    if st.exhausted {
                        return false;
                    }
                }
                false
            }
            Node::Repeat { node, min, max, lazy } => repeat(node, *min, *max, *lazy, pos, st, k),
            Node::Look { node, ahead, negate, width } => {
                let found = if *ahead {
                    node.run(pos, st, &mut |_, _| true)
                } else {
                    let mut seen = false;
                    // Only where a match could end at the position, which for the usual one character is the one place
                    let (least, most) = width.unwrap_or((0, pos));
                    let first = pos.saturating_sub(most);
                    let last = pos.saturating_sub(least);
                    for start in (first..=last).rev() {
                        if node.run(start, st, &mut |p, _| p == pos) {
                            seen = true;
                            break;
                        }
                        if st.exhausted {
                            break;
                        }
                    }
                    seen
                };
                !st.exhausted && found != *negate && k(pos, st)
            }
        }
    }
}

fn sequence<'t>(items: &[Node], index: usize, pos: usize, st: &mut State<'t>, k: Next<'_, 't>) -> bool {
    match items.get(index) {
        None => k(pos, st),
        Some(item) => item.run(pos, st, &mut |p, st| sequence(items, index + 1, p, st, k)),
    }
}

fn repeat<'t>(node: &Node, min: usize, max: usize, lazy: bool, pos: usize, st: &mut State<'t>, k: Next<'_, 't>) -> bool {
    // One character at a time, counted along the text
    if matches!(node, Node::Char(_) | Node::Any | Node::Class(_)) {
        let mut count = 0;
        if lazy {
            let mut at = pos;
            loop {
                if count >= min && k(at, st) {
                    return true;
                }
                if count >= max || !st.spend() {
                    return false;
                }
                match st.text.get(at) {
                    Some(&c) if single(node, c, st.ignore_case) == Some(true) => {
                        at += 1;
                        count += 1;
                    }
                    _ => return false,
                }
            }
        }
        while count < max {
            match st.text.get(pos + count) {
                Some(&c) if single(node, c, st.ignore_case) == Some(true) => count += 1,
                _ => break,
            }
            if !st.spend() {
                return false;
            }
        }
        if count < min {
            return false;
        }
        loop {
            if k(pos + count, st) {
                return true;
            }
            if count == min || !st.spend() {
                return false;
            }
            count -= 1;
        }
    }
    more(node, min, max, lazy, 0, pos, st, k)
}

#[allow(clippy::too_many_arguments)]
fn more<'t>(node: &Node, min: usize, max: usize, lazy: bool, count: usize, pos: usize, st: &mut State<'t>, k: Next<'_, 't>) -> bool {
    if !st.spend() {
        return false;
    }
    if count < min {
        return step(node, min, max, lazy, count, pos, st, k);
    }
    if lazy {
        k(pos, st) || (!st.exhausted && step(node, min, max, lazy, count, pos, st, k))
    } else {
        step(node, min, max, lazy, count, pos, st, k) || (!st.exhausted && k(pos, st))
    }
}

/// One more turn of a repeat, and then the rest of it.
#[allow(clippy::too_many_arguments)]
fn step<'t>(node: &Node, min: usize, max: usize, lazy: bool, count: usize, pos: usize, st: &mut State<'t>, k: Next<'_, 't>) -> bool {
    count < max
        && node.run(pos, st, &mut |p, st| {
            // A turn that took nothing can't be taken again, once the least is done
            if p == pos && count >= min {
                return false;
            }
            more(node, min, max, lazy, count + 1, p, st, k)
        })
}

struct Parser<'a> {
    chars: &'a [char],
    at: usize,
    names: Vec<Option<String>>,
}

impl Parser<'_> {
    fn error(&self, message: &str) -> PatternError {
        PatternError {
            message: message.to_string(),
            at: self.at,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn starts_with(&self, text: &str) -> bool {
        text.chars().enumerate().all(|(i, c)| self.chars.get(self.at + i) == Some(&c))
    }

    fn alternation(&mut self) -> Result<Node, PatternError> {
        let mut branches = vec![self.concatenation()?];
        while self.eat('|') {
            branches.push(self.concatenation()?);
        }
        Ok(if branches.len() == 1 { branches.remove(0) } else { Node::Alt(branches) })
    }

    fn concatenation(&mut self) -> Result<Node, PatternError> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let atom = self.atom()?;
            items.push(self.quantified(atom)?);
        }
        Ok(if items.len() == 1 { items.remove(0) } else { Node::Concat(items) })
    }

    fn quantified(&mut self, atom: Node) -> Result<Node, PatternError> {
        let mut node = atom;
        loop {
            let (min, max) = match self.peek() {
                Some('*') => (0, usize::MAX),
                Some('+') => (1, usize::MAX),
                Some('?') => (0, 1),
                Some('{') => match self.braces() {
                    Some(range) => {
                        // braces() left the position after the closing brace
                        let lazy = self.eat('?');
                        node = Node::Repeat {
                            node: Box::new(node),
                            min: range.0,
                            max: range.1,
                            lazy,
                        };
                        continue;
                    }
                    None => return Ok(node),
                },
                _ => return Ok(node),
            };
            self.at += 1;
            let lazy = self.eat('?');
            node = Node::Repeat {
                node: Box::new(node),
                min,
                max,
                lazy,
            };
        }
    }

    /// `{n}`, `{n,}` or `{n,m}` at the position, consumed, or nothing consumed for a brace that is only a brace.
    fn braces(&mut self) -> Option<(usize, usize)> {
        let start = self.at;
        self.at += 1;
        let number = |p: &mut Self| {
            let from = p.at;
            while p.peek().is_some_and(|c| c.is_ascii_digit()) {
                p.at += 1;
            }
            (p.at > from).then(|| p.chars[from..p.at].iter().collect::<String>().parse::<usize>().unwrap_or(usize::MAX))
        };
        let min = number(self);
        let range = match (min, self.peek()) {
            (Some(n), Some('}')) => Some((n, n)),
            (Some(n), Some(',')) => {
                self.at += 1;
                let max = number(self);
                (self.peek() == Some('}')).then_some((n, max.unwrap_or(usize::MAX)))
            }
            _ => None,
        };
        if range.is_some() {
            self.at += 1;
        } else {
            self.at = start;
        }
        range
    }

    fn atom(&mut self) -> Result<Node, PatternError> {
        let c = self.peek().ok_or_else(|| self.error("unexpected end"))?;
        self.at += 1;
        Ok(match c {
            '.' => Node::Any,
            '^' => Node::Start,
            '$' => Node::End,
            '(' => self.group()?,
            '[' => Node::Class(self.class()?),
            '\\' => self.escape()?,
            '*' | '+' | '?' => return Err(PatternError { message: "nothing to repeat".to_string(), at: self.at - 1 }),
            c => Node::Char(c),
        })
    }

    fn group(&mut self) -> Result<Node, PatternError> {
        let node = if self.starts_with("?:") {
            self.at += 2;
            let inner = self.alternation()?;
            Node::Group(Box::new(inner), None)
        } else if self.starts_with("?=") || self.starts_with("?!") {
            let negate = self.chars[self.at + 1] == '!';
            self.at += 2;
            Node::Look {
                node: Box::new(self.alternation()?),
                ahead: true,
                negate,
                width: None,
            }
        } else if self.starts_with("?<=") || self.starts_with("?<!") {
            let negate = self.chars[self.at + 2] == '!';
            self.at += 3;
            let inner = self.alternation()?;
            let width = inner.width();
            Node::Look {
                node: Box::new(inner),
                ahead: false,
                negate,
                width,
            }
        } else if self.starts_with("?<") || self.starts_with("?P<") || self.starts_with("?'") {
            let close = if self.starts_with("?'") { '\'' } else { '>' };
            self.at += if self.starts_with("?P<") { 3 } else { 2 };
            let from = self.at;
            while self.peek().is_some_and(|c| c != close) {
                self.at += 1;
            }
            let name: String = self.chars[from..self.at].iter().collect();
            if !self.eat(close) || name.is_empty() {
                return Err(self.error("a group name must end with its closing mark"));
            }
            let index = self.names.len();
            self.names.push(Some(name));
            Node::Group(Box::new(self.alternation()?), Some(index))
        } else if self.peek() == Some('?') {
            return Err(self.error("unsupported group"));
        } else {
            let index = self.names.len();
            self.names.push(None);
            Node::Group(Box::new(self.alternation()?), Some(index))
        };
        if self.eat(')') {
            Ok(node)
        } else {
            Err(self.error("missing )"))
        }
    }

    /// The character a `\` stands for outside a class, or the class it is.
    fn escape(&mut self) -> Result<Node, PatternError> {
        let c = self.peek().ok_or_else(|| self.error("a pattern can't end with \\"))?;
        self.at += 1;
        Ok(match c {
            'd' => Node::Class(Class { negate: false, items: vec![ClassItem::Digit(false)] }),
            'D' => Node::Class(Class { negate: false, items: vec![ClassItem::Digit(true)] }),
            'w' => Node::Class(Class { negate: false, items: vec![ClassItem::Word(false)] }),
            'W' => Node::Class(Class { negate: false, items: vec![ClassItem::Word(true)] }),
            's' => Node::Class(Class { negate: false, items: vec![ClassItem::Space(false)] }),
            'S' => Node::Class(Class { negate: false, items: vec![ClassItem::Space(true)] }),
            'b' => Node::WordBoundary(true),
            'B' => Node::WordBoundary(false),
            'A' => Node::Start,
            'z' | 'Z' => Node::End,
            _ => {
                self.at -= 1;
                Node::Char(self.escaped_char()?)
            }
        })
    }

    /// A character written with a `\`, the position on the character after the backslash.
    fn escaped_char(&mut self) -> Result<char, PatternError> {
        let c = self.peek().ok_or_else(|| self.error("a pattern can't end with \\"))?;
        self.at += 1;
        Ok(match c {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'f' => '\u{c}',
            'v' => '\u{b}',
            'a' => '\u{7}',
            'e' => '\u{1b}',
            '0' => '\0',
            'x' => self.hex(2)?,
            'u' => self.hex(4)?,
            c if c.is_ascii_alphanumeric() => return Err(PatternError { message: format!("unsupported escape \\{c}"), at: self.at - 1 }),
            c => c,
        })
    }

    fn hex(&mut self, digits: usize) -> Result<char, PatternError> {
        let mut value = 0u32;
        for _ in 0..digits {
            let digit = self.peek().and_then(|c| c.to_digit(16)).ok_or_else(|| self.error("a hexadecimal digit was expected"))?;
            self.at += 1;
            value = value * 16 + digit;
        }
        char::from_u32(value).ok_or_else(|| self.error("not a character"))
    }

    fn class(&mut self) -> Result<Class, PatternError> {
        let negate = self.eat('^');
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let c = self.peek().ok_or_else(|| self.error("missing ]"))?;
            self.at += 1;
            if c == ']' && !first {
                break;
            }
            first = false;
            let low = if c == '\\' {
                match self.peek() {
                    Some('d') | Some('D') | Some('w') | Some('W') | Some('s') | Some('S') => {
                        let kind = self.peek().unwrap_or('d');
                        self.at += 1;
                        items.push(match kind {
                            'd' => ClassItem::Digit(false),
                            'D' => ClassItem::Digit(true),
                            'w' => ClassItem::Word(false),
                            'W' => ClassItem::Word(true),
                            's' => ClassItem::Space(false),
                            _ => ClassItem::Space(true),
                        });
                        continue;
                    }
                    Some('b') => {
                        self.at += 1;
                        '\u{8}'
                    }
                    _ => self.escaped_char()?,
                }
            } else {
                c
            };
            // A range, unless the dash is the last thing in the class
            if self.peek() == Some('-') && self.chars.get(self.at + 1).is_some_and(|&n| n != ']') {
                self.at += 1;
                let n = self.peek().ok_or_else(|| self.error("missing ]"))?;
                self.at += 1;
                let high = if n == '\\' { self.escaped_char()? } else { n };
                if high < low {
                    return Err(self.error("a range goes backwards"));
                }
                items.push(ClassItem::Range(low, high));
            } else {
                items.push(ClassItem::Range(low, low));
            }
        }
        Ok(Class { negate, items })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(text: &str) -> Vec<char> {
        text.chars().collect()
    }

    fn spans(pattern: &str, ignore_case: bool, text: &str) -> Vec<(usize, usize)> {
        let pattern = Pattern::new(pattern, ignore_case).unwrap();
        pattern.find_all(&chars(text)).iter().map(|m| (m.start, m.end)).collect()
    }

    #[test]
    fn literals_classes_and_quantifiers() {
        assert_eq!(spans(r"a+b?", false, "caab ab a"), vec![(1, 4), (5, 7), (8, 9)]);
        assert_eq!(spans(r"[a-c]{2,3}", false, "abcd bb"), vec![(0, 3), (5, 7)]);
        assert_eq!(spans(r"\d+(\.\d+)?", false, "v1.25 and 7"), vec![(1, 5), (10, 11)]);
        assert_eq!(spans(r"a.*?c", false, "abcabc"), vec![(0, 3), (3, 6)]);
        assert_eq!(spans(r"a.*c", false, "abcabc"), vec![(0, 6)]);
    }

    #[test]
    fn anchors_lookaround_and_boundaries() {
        assert_eq!(spans(r"^\+(?!\+\+ ).*", false, "+ one"), vec![(0, 5)]);
        assert!(spans(r"^\+(?!\+\+ ).*", false, "+++ b/file").is_empty());
        assert_eq!(spans(r"(?<![\w.])\d+(?![\w.])", false, "a1 22 3.4 5"), vec![(3, 5), (10, 11)]);
        assert_eq!(spans(r"\bfoo\b", false, "foo food foo"), vec![(0, 3), (9, 12)]);
        assert_eq!(spans(r#""[^"]{1,8}"(?=\s*:)"#, false, r#"{"a": 1, "b" : 2, "c"}"#), vec![(1, 4), (9, 12)]);
    }

    #[test]
    fn alternation_ignore_case_and_groups_by_name() {
        assert_eq!(spans(r"\b(error|fail(ed|ure)?)\b", true, "Error FAILED fine"), vec![(0, 5), (6, 12)]);
        let pattern = Pattern::new(r"^(?<file>[^:]+):(?<line>\d+)(?::(?<column>\d+))?$", false).unwrap();
        let text = chars("src/a.c:7:12");
        let found = pattern.find(&text).unwrap();
        assert_eq!(pattern.named(&found, "file"), Some((0, 7)));
        assert_eq!(pattern.named(&found, "line"), Some((8, 9)));
        assert_eq!(pattern.named(&found, "column"), Some((10, 12)));
        let text = chars("src/a.c:7");
        let found = pattern.find(&text).unwrap();
        assert_eq!(pattern.named(&found, "column"), None);
    }

    #[test]
    fn escapes_and_odd_classes() {
        assert_eq!(spans(r"\x1B\[[0-?]*[ -/]*[@-~]", false, "a\u{1b}[31;1mb"), vec![(1, 8)]);
        assert_eq!(spans(r"[@-Z\\-_]", false, "a@\\_`"), vec![(1, 2), (2, 3), (3, 4)]);
        assert_eq!(spans(r"[^\]]+", false, "ab]cd"), vec![(0, 2), (3, 5)]);
        assert_eq!(spans(r"a{", false, "a{"), vec![(0, 2)]);
    }

    #[test]
    fn a_pattern_that_cannot_stop_finds_nothing() {
        let pattern = Pattern::new(r"(a*)*b", false).unwrap();
        assert!(pattern.find(&chars(&"a".repeat(64))).is_none());
    }

    #[test]
    fn bad_patterns_are_errors() {
        for bad in ["(a", "a)", "[a", "*a", r"\", r"\q", "(?<n", "[z-a]"] {
            assert!(Pattern::new(bad, false).is_err(), "{bad}");
        }
    }
}
