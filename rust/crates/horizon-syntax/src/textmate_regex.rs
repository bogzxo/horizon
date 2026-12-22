//! Oniguruma compatible regular expressions for TextMate grammars.
//!
//! VS Code's grammars (and the C# engine's, through TextMateSharp) are written for Oniguruma's default syntax. This is a
//! backtracking engine for that dialect, with no dependencies, safe Rust and the same behaviour on native and wasm.
//!
//! What it covers: numbered, named and non capturing groups (every group captures, as the TextMate hosts compile with
//! `ONIG_OPTION_CAPTURE_GROUP`), backreferences `\1` `\k<name>`, subroutine calls `\g<name>` `\g<1>` `\g<0>` including
//! recursion, atomic groups, possessive `* + ?`, lazy quantifiers, counted repeats (counters, never unrolled), lookahead,
//! lookbehind of any bounded alternative length, the absent operator `(?~...)`, inline options `(?imx-imx)` and
//! `(?imx-imx:...)` with Oniguruma's "rest of the group" meaning, extended mode, `\A \z \Z \G \K \b \B`, `\h \R \X \O \N`,
//! `\Q...\E`, nested character classes with `&&`, POSIX brackets and `\p{...}` properties.
//!
//! Where it differs from Oniguruma, on purpose: Unicode case folding is the simple one-to-one lower casing (no `ß`/`ss`),
//! the `\p{...}` categories and scripts come from the small tables in `unicode_props` (see there), a conditional group
//! `(?(cond)...)` is refused with an explicit error, and the absent operator takes the first match of its operand at each
//! start as that start's shortest.
//!
//! Execution is bounded: every search is given a step budget and one stack limit. Running out is reported as
//! [`Exhausted`], never as "no match", so a caller can tell a line it gave up on from one that has nothing in it.

use std::cell::Cell;

use crate::unicode_props::{Prop, is_word};

/// The deepest a pattern may nest groups.
const MAX_PATTERN_NESTING: usize = 256;
/// The largest repeat count Oniguruma accepts.
const MAX_REPEAT: u32 = 100_000;
/// How many subroutine calls may be open at once.
const MAX_CALL_DEPTH: u32 = 128;
/// How many call frames one search may create.
const MAX_FRAMES: usize = 20_000;
/// The longest backtrack stack a search may build.
const MAX_STACK: usize = 400_000;
/// How many lookarounds and atomic groups may be open at once.
const MAX_NEST: u32 = 160;
const NONE: u32 = u32::MAX;
const UNSET: usize = usize::MAX;

/// Why a pattern could not be compiled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegexError {
    pub message: String,
}

impl std::fmt::Display for RegexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// A search ran out of its step budget, its backtrack stack or its call depth before it could say yes or no.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exhausted;

type PResult<T> = Result<T, RegexError>;

fn fail<T>(message: impl Into<String>) -> PResult<T> {
    Err(RegexError {
        message: message.into(),
    })
}

/* ------------------------------------------------------------------ syntax tree */

#[derive(Clone, Debug)]
enum Node {
    Empty,
    Char(char, bool),
    Any(bool),
    Class(usize),
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Group(usize, Box<Node>),
    Repeat {
        node: Box<Node>,
        min: u32,
        max: Option<u32>,
        lazy: bool,
        possessive: bool,
    },
    Atomic(Box<Node>),
    Look {
        ahead: bool,
        neg: bool,
        node: Box<Node>,
    },
    Absent(Box<Node>),
    Backref(RefTarget, bool),
    Call(RefTarget),
    Assert(Assert),
    Keep,
}

#[derive(Clone, Debug)]
enum RefTarget {
    Index(usize),
    Name(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Assert {
    Bol,
    Eol,
    BufStart,
    BufEnd,
    BufEndNl,
    WordB,
    NotWordB,
    G,
}

impl Node {
    fn seq(mut items: Vec<Node>) -> Node {
        match items.len() {
            0 => Node::Empty,
            1 => items.pop().unwrap_or(Node::Empty),
            _ => Node::Seq(items),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Flags {
    ci: bool,
    dotall: bool,
    ext: bool,
}

/* ------------------------------------------------------------------ character classes */

#[derive(Clone, Debug)]
enum Item {
    Range(char, char),
    Prop(Prop, bool),
    Sub(Box<ClassExpr>),
}

/// `[...]`: an intersection (`&&`) of unions, optionally negated.
#[derive(Clone, Debug)]
struct ClassExpr {
    neg: bool,
    ands: Vec<Vec<Item>>,
}

impl ClassExpr {
    fn matches(&self, c: char, ci: bool) -> bool {
        let inner = self
            .ands
            .iter()
            .all(|union| union.iter().any(|item| item.matches(c, ci)));
        inner != self.neg
    }
}

impl Item {
    fn matches(&self, c: char, ci: bool) -> bool {
        match self {
            Item::Range(lo, hi) => {
                if (*lo..=*hi).contains(&c) {
                    return true;
                }
                if ci {
                    let f = fold(c);
                    if (*lo..=*hi).contains(&f) {
                        return true;
                    }
                    let u = upper(c);
                    return (*lo..=*hi).contains(&u);
                }
                false
            }
            Item::Prop(p, neg) => {
                let mut r = p.matches(c);
                if !r && ci && matches!(p, Prop::Lower | Prop::Upper | Prop::Ll | Prop::Lu) {
                    r = p.matches(fold(c)) || p.matches(upper(c));
                }
                r != *neg
            }
            Item::Sub(expr) => expr.matches(c, ci),
        }
    }
}

#[derive(Clone, Debug)]
struct Class {
    expr: ClassExpr,
    ci: bool,
    ascii: [u64; 2],
}

impl Class {
    fn new(expr: ClassExpr, ci: bool) -> Self {
        let mut ascii = [0u64; 2];
        for b in 0u8..128 {
            if expr.matches(b as char, ci) {
                ascii[(b >> 6) as usize] |= 1 << (b & 63);
            }
        }
        Self { expr, ci, ascii }
    }

    #[inline]
    fn matches(&self, c: char) -> bool {
        let u = c as u32;
        if u < 128 {
            return self.ascii[(u >> 6) as usize] & (1 << (u & 63)) != 0;
        }
        self.expr.matches(c, self.ci)
    }
}

/// The simple case fold: the single lower case character, or the character itself.
fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let mut it = c.to_lowercase();
    match (it.next(), it.next()) {
        (Some(x), None) => x,
        _ => c,
    }
}

fn upper(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_uppercase();
    }
    let mut it = c.to_uppercase();
    match (it.next(), it.next()) {
        (Some(x), None) => x,
        _ => c,
    }
}

/* ------------------------------------------------------------------ parser */

struct Parser {
    src: Vec<char>,
    pos: usize,
    ngroups: usize,
    total_groups: usize,
    names: Vec<(String, usize)>,
    classes: Vec<Class>,
    depth: usize,
}

enum Parsed {
    Node(Node),
    /// `(?i)` in the middle of a group: the rest of the group is parsed with these flags.
    Rest(Flags),
    Nothing,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.src.get(self.pos).copied()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.src.get(self.pos + n).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn skip_extended(&mut self) {
        while let Some(c) = self.peek() {
            if c.is_whitespace() {
                self.pos += 1;
            } else if c == '#' {
                while let Some(d) = self.next() {
                    if d == '\n' {
                        break;
                    }
                }
            } else {
                break;
            }
        }
    }

    fn parse_alt(&mut self, flags: Flags) -> PResult<Node> {
        self.depth += 1;
        if self.depth > MAX_PATTERN_NESTING {
            return fail("pattern nests too deeply");
        }
        let mut alts: Vec<Node> = Vec::new();
        let mut seq: Vec<Node> = Vec::new();
        loop {
            if flags.ext {
                self.skip_extended();
            }
            let Some(c) = self.peek() else { break };
            match c {
                ')' => break,
                '|' => {
                    self.pos += 1;
                    alts.push(Node::seq(std::mem::take(&mut seq)));
                }
                _ => match self.parse_item(flags)? {
                    Parsed::Node(n) => seq.push(n),
                    Parsed::Nothing => {}
                    Parsed::Rest(inner) => {
                        let rest = self.parse_alt(inner)?;
                        seq.push(rest);
                        break;
                    }
                },
            }
        }
        self.depth -= 1;
        alts.push(Node::seq(seq));
        Ok(if alts.len() == 1 {
            alts.pop().unwrap_or(Node::Empty)
        } else {
            Node::Alt(alts)
        })
    }

    fn parse_item(&mut self, flags: Flags) -> PResult<Parsed> {
        match self.parse_atom(flags)? {
            Parsed::Node(n) => Ok(Parsed::Node(self.parse_quantifiers(n, flags)?)),
            other => Ok(other),
        }
    }

    /// `{n}` `{n,}` `{n,m}` `{,m}` at the cursor, which is left alone when it is not one.
    fn try_interval(&mut self) -> Option<(u32, Option<u32>, bool)> {
        let mut i = self.pos + 1;
        let digits = |i: &mut usize, src: &[char]| -> Option<u32> {
            let start = *i;
            let mut v: u64 = 0;
            while let Some(d) = src.get(*i).and_then(|c| c.to_digit(10)) {
                v = (v * 10 + u64::from(d)).min(u64::from(MAX_REPEAT) + 1);
                *i += 1;
            }
            (*i > start).then_some(v as u32)
        };
        let lo = digits(&mut i, &self.src);
        let (min, max, fixed) = if self.src.get(i) == Some(&',') {
            i += 1;
            let hi = digits(&mut i, &self.src);
            if lo.is_none() && hi.is_none() {
                return None;
            }
            (lo.unwrap_or(0), hi, false)
        } else {
            let n = lo?;
            (n, Some(n), true)
        };
        if self.src.get(i) != Some(&'}') {
            return None;
        }
        self.pos = i + 1;
        Some((min, max, fixed))
    }

    fn parse_quantifiers(&mut self, mut node: Node, flags: Flags) -> PResult<Node> {
        loop {
            if flags.ext {
                self.skip_extended();
            }
            let Some(c) = self.peek() else { break };
            let (min, max, fixed) = match c {
                '*' => {
                    self.pos += 1;
                    (0, None, false)
                }
                '+' => {
                    self.pos += 1;
                    (1, None, false)
                }
                '?' => {
                    self.pos += 1;
                    (0, Some(1), false)
                }
                '{' => match self.try_interval() {
                    Some(t) => t,
                    None => break,
                },
                _ => break,
            };
            if min > MAX_REPEAT || max.is_some_and(|m| m > MAX_REPEAT) {
                return fail("too big number for repeat range");
            }
            if let Some(m) = max
                && m < min
            {
                // Oniguruma reads {n,m} with n > m as {m,n}.
                node = Node::Repeat {
                    node: Box::new(node),
                    min: m,
                    max: Some(min),
                    lazy: false,
                    possessive: false,
                };
                continue;
            }
            let mut lazy = false;
            let mut possessive = false;
            if self.peek() == Some('?') && !fixed {
                lazy = true;
                self.pos += 1;
            } else if self.peek() == Some('+') && matches!(c, '*' | '+' | '?') {
                possessive = true;
                self.pos += 1;
            }
            node = Node::Repeat {
                node: Box::new(node),
                min,
                max,
                lazy,
                possessive,
            };
        }
        Ok(node)
    }

    fn add_class(&mut self, expr: ClassExpr, ci: bool) -> usize {
        self.classes.push(Class::new(expr, ci));
        self.classes.len() - 1
    }

    fn prop_node(&mut self, p: Prop, neg: bool) -> Node {
        let id = self.add_class(
            ClassExpr {
                neg: false,
                ands: vec![vec![Item::Prop(p, neg)]],
            },
            false,
        );
        Node::Class(id)
    }

    fn parse_atom(&mut self, flags: Flags) -> PResult<Parsed> {
        let Some(c) = self.next() else {
            return Ok(Parsed::Nothing);
        };
        let node = match c {
            '(' => return self.parse_group(flags),
            '[' => {
                let expr = self.parse_class_body(flags)?;
                Node::Class(self.add_class(expr, flags.ci))
            }
            '.' => Node::Any(flags.dotall),
            '^' => Node::Assert(Assert::Bol),
            '$' => Node::Assert(Assert::Eol),
            '*' | '+' | '?' => return fail("target of repeat operator is not specified"),
            '\\' => self.parse_escape(flags)?,
            other => Node::Char(other, flags.ci),
        };
        Ok(Parsed::Node(node))
    }

    fn expect_close(&mut self) -> PResult<()> {
        if self.eat(')') {
            Ok(())
        } else {
            fail("end pattern with unmatched parenthesis")
        }
    }

    fn parse_group(&mut self, flags: Flags) -> PResult<Parsed> {
        if !self.eat('?') {
            self.ngroups += 1;
            let idx = self.ngroups;
            let body = self.parse_alt(flags)?;
            self.expect_close()?;
            return Ok(Parsed::Node(Node::Group(idx, Box::new(body))));
        }
        let Some(c) = self.next() else {
            return fail("end pattern in group");
        };
        let node = match c {
            ':' => {
                let body = self.parse_alt(flags)?;
                self.expect_close()?;
                body
            }
            '=' | '!' => {
                let body = self.parse_alt(flags)?;
                self.expect_close()?;
                Node::Look {
                    ahead: true,
                    neg: c == '!',
                    node: Box::new(body),
                }
            }
            '>' => {
                let body = self.parse_alt(flags)?;
                self.expect_close()?;
                Node::Atomic(Box::new(body))
            }
            '~' => {
                let body = self.parse_alt(flags)?;
                self.expect_close()?;
                Node::Absent(Box::new(body))
            }
            '#' => {
                while let Some(d) = self.next() {
                    if d == ')' {
                        return Ok(Parsed::Nothing);
                    }
                }
                return fail("end pattern in group");
            }
            '<' if matches!(self.peek(), Some('=' | '!')) => {
                let neg = self.next() == Some('!');
                let body = self.parse_alt(flags)?;
                self.expect_close()?;
                Node::Look {
                    ahead: false,
                    neg,
                    node: Box::new(body),
                }
            }
            '<' | '\'' => {
                let close = if c == '<' { '>' } else { '\'' };
                let mut name = String::new();
                loop {
                    match self.next() {
                        Some(d) if d == close => break,
                        Some(d) => name.push(d),
                        None => return fail("invalid group name <>"),
                    }
                }
                if name.is_empty() || name.chars().next().is_some_and(|d| d.is_ascii_digit()) {
                    return fail("invalid group name <>");
                }
                self.ngroups += 1;
                let idx = self.ngroups;
                self.names.push((name, idx));
                let body = self.parse_alt(flags)?;
                self.expect_close()?;
                Node::Group(idx, Box::new(body))
            }
            '(' => return fail("conditional groups (?(...)...) are not supported"),
            _ => {
                // Inline options: (?imx-imx) or (?imx-imx:subexp)
                self.pos -= 1;
                let mut now = flags;
                let mut on = true;
                loop {
                    let Some(d) = self.next() else {
                        return fail("end pattern in group");
                    };
                    match d {
                        'i' => now.ci = on,
                        'm' | 's' => now.dotall = on,
                        'x' => now.ext = on,
                        'a' | 'u' | 'd' | 'l' => {}
                        '-' => on = false,
                        ')' => return Ok(Parsed::Rest(now)),
                        ':' => {
                            let body = self.parse_alt(now)?;
                            self.expect_close()?;
                            return Ok(Parsed::Node(body));
                        }
                        _ => return fail("undefined group option"),
                    }
                }
            }
        };
        Ok(Parsed::Node(node))
    }

    fn hex_digits(&mut self, max: usize) -> Option<u32> {
        let mut v = 0u32;
        let mut n = 0;
        while n < max {
            let Some(d) = self.peek().and_then(|c| c.to_digit(16)) else {
                break;
            };
            v = v.checked_mul(16)?.checked_add(d)?;
            self.pos += 1;
            n += 1;
        }
        (n > 0).then_some(v)
    }

    fn braced_hex(&mut self) -> PResult<char> {
        let v = self.hex_digits(8).ok_or_else(|| RegexError {
            message: "too short digits".into(),
        })?;
        if !self.eat('}') || v > 0x7fff_ffff {
            return fail("invalid code point value");
        }
        // Oniguruma takes code points up to 0x7fffffff (the grammars write `[\x{7f}-\x{7fffffff}]` for "anything
        // not ASCII"). Text here is Unicode, so a code point past it, or a surrogate, stands for the largest
        // character: as the end of a range that is the whole range, which is what the pattern means.
        Ok(char::from_u32(v).unwrap_or(char::MAX))
    }

    /// The character an escape that stands for one character gives, `c` being the character after the backslash.
    fn char_escape(&mut self, c: char) -> PResult<Option<char>> {
        Ok(Some(match c {
            't' => '\t',
            'n' => '\n',
            'r' => '\r',
            'f' => '\u{0c}',
            'v' => '\u{0b}',
            'a' => '\u{07}',
            'e' => '\u{1b}',
            'x' => {
                if self.eat('{') {
                    self.braced_hex()?
                } else {
                    let v = self.hex_digits(2).unwrap_or(0);
                    char::from_u32(v).unwrap_or('\0')
                }
            }
            'u' => {
                let v = self.hex_digits(4).ok_or_else(|| RegexError {
                    message: "too short digits".into(),
                })?;
                char::from_u32(v).unwrap_or('\u{fffd}')
            }
            '0' => {
                let mut v = 0u32;
                let mut n = 0;
                while n < 2 {
                    let Some(d) = self.peek().and_then(|c| c.to_digit(8)) else {
                        break;
                    };
                    v = v * 8 + d;
                    self.pos += 1;
                    n += 1;
                }
                char::from_u32(v).unwrap_or('\0')
            }
            'c' => {
                let Some(d) = self.next() else {
                    return fail("too short control sequence");
                };
                char::from_u32((d as u32) & 0x1f).unwrap_or('\0')
            }
            _ => return Ok(None),
        }))
    }

    fn property(&mut self, negated: bool) -> PResult<(Prop, bool)> {
        if !self.eat('{') {
            return fail("invalid character property name {}");
        }
        let mut neg = negated;
        if self.eat('^') {
            neg = !neg;
        }
        let mut name = String::new();
        loop {
            match self.next() {
                Some('}') => break,
                Some(d) => name.push(d),
                None => return fail("invalid character property name {}"),
            }
        }
        match Prop::from_name(&name) {
            Some(p) => Ok((p, neg)),
            None => fail(format!("unsupported character property name {{{name}}}")),
        }
    }

    fn ref_target(&mut self, call: bool) -> PResult<RefTarget> {
        let Some(open) = self.next() else {
            return fail("invalid backref number/name");
        };
        let close = match open {
            '<' => '>',
            '\'' => '\'',
            _ => return fail("invalid backref number/name"),
        };
        let mut name = String::new();
        loop {
            match self.next() {
                Some(d) if d == close => break,
                Some(d) => name.push(d),
                None => return fail("invalid backref number/name"),
            }
        }
        // Recursion levels (\k<n+0>) are not supported, a plain relative or absolute number is.
        let sign = name.chars().next();
        let is_num = name
            .trim_start_matches(['+', '-'])
            .chars()
            .all(|d| d.is_ascii_digit())
            && name.trim_start_matches(['+', '-']).chars().next().is_some();
        if !is_num {
            if name.is_empty() {
                return fail("group name is empty");
            }
            return Ok(RefTarget::Name(name));
        }
        let n: usize = name
            .trim_start_matches(['+', '-'])
            .parse()
            .map_err(|_| RegexError {
                message: "invalid backref number/name".into(),
            })?;
        let idx = match sign {
            Some('-') => {
                if n == 0 || n > self.ngroups {
                    return fail("invalid backref number/name");
                }
                self.ngroups + 1 - n
            }
            Some('+') => {
                if !call || n == 0 {
                    return fail("invalid backref number/name");
                }
                self.ngroups + n
            }
            _ => n,
        };
        Ok(RefTarget::Index(idx))
    }

    fn parse_escape(&mut self, flags: Flags) -> PResult<Node> {
        let Some(c) = self.next() else {
            return fail("end pattern at escape");
        };
        Ok(match c {
            'd' => self.prop_node(Prop::Digit, false),
            'D' => self.prop_node(Prop::Digit, true),
            'w' => self.prop_node(Prop::Word, false),
            'W' => self.prop_node(Prop::Word, true),
            's' => self.prop_node(Prop::Space, false),
            'S' => self.prop_node(Prop::Space, true),
            'h' => self.prop_node(Prop::XDigit, false),
            'H' => self.prop_node(Prop::XDigit, true),
            // Without its brace, `\p` is just a `p` to Oniguruma (the `log` grammar writes `[\s\d\p]`)
            'p' | 'P' if self.peek() != Some('{') => Node::Char(c, flags.ci),
            'p' | 'P' => {
                let (p, neg) = self.property(c == 'P')?;
                self.prop_node(p, neg)
            }
            'b' => Node::Assert(Assert::WordB),
            'B' => Node::Assert(Assert::NotWordB),
            'A' => Node::Assert(Assert::BufStart),
            'z' => Node::Assert(Assert::BufEnd),
            'Z' => Node::Assert(Assert::BufEndNl),
            'G' => Node::Assert(Assert::G),
            'K' => Node::Keep,
            'O' => Node::Any(true),
            'N' => Node::Any(false),
            'R' => {
                // (?>\r\n|[\n\v\f\r\u0085\u2028\u2029])
                let class = self.add_class(
                    ClassExpr {
                        neg: false,
                        ands: vec![vec![
                            Item::Range('\n', '\r'),
                            Item::Range('\u{85}', '\u{85}'),
                            Item::Range('\u{2028}', '\u{2029}'),
                        ]],
                    },
                    false,
                );
                Node::Atomic(Box::new(Node::Alt(vec![
                    Node::Seq(vec![Node::Char('\r', false), Node::Char('\n', false)]),
                    Node::Class(class),
                ])))
            }
            'X' => {
                // An approximation of an extended grapheme cluster: a character and the marks after it.
                let marks = self.prop_node(Prop::M, false);
                Node::Atomic(Box::new(Node::Seq(vec![
                    Node::Any(true),
                    Node::Repeat {
                        node: Box::new(marks),
                        min: 0,
                        max: None,
                        lazy: false,
                        possessive: false,
                    },
                ])))
            }
            'Q' => {
                let mut items = Vec::new();
                while let Some(d) = self.next() {
                    if d == '\\' && self.peek() == Some('E') {
                        self.pos += 1;
                        break;
                    }
                    items.push(Node::Char(d, flags.ci));
                }
                Node::seq(items)
            }
            'k' => {
                let target = self.ref_target(false)?;
                Node::Backref(target, flags.ci)
            }
            'g' => {
                let target = self.ref_target(true)?;
                Node::Call(target)
            }
            '1'..='9' => {
                // \N is a backreference when N is a single digit or names an existing group.
                let start = self.pos - 1;
                let mut n = c.to_digit(10).unwrap_or(0) as usize;
                while let Some(d) = self.peek().and_then(|x| x.to_digit(10)) {
                    let candidate = n * 10 + d as usize;
                    if candidate > self.total_groups {
                        break;
                    }
                    n = candidate;
                    self.pos += 1;
                }
                if n > 9 && n > self.total_groups {
                    self.pos = start;
                    return fail("invalid backref number/name");
                }
                Node::Backref(RefTarget::Index(n), flags.ci)
            }
            _ => match self.char_escape(c)? {
                Some(ch) => Node::Char(ch, flags.ci),
                None => Node::Char(c, flags.ci),
            },
        })
    }

    /// `[:name:]` at the cursor (just after the `[`), which is left alone when it is not one.
    fn try_posix(&mut self) -> PResult<Option<Item>> {
        let mut i = self.pos + 1;
        let neg = self.src.get(i) == Some(&'^');
        if neg {
            i += 1;
        }
        let start = i;
        while self.src.get(i).is_some_and(|c| c.is_ascii_alphabetic()) {
            i += 1;
        }
        if i == start || self.src.get(i) != Some(&':') || self.src.get(i + 1) != Some(&']') {
            return Ok(None);
        }
        let name: String = self.src[start..i].iter().collect();
        let prop = match name.as_str() {
            "alnum" | "alpha" | "ascii" | "blank" | "cntrl" | "digit" | "graph" | "lower"
            | "print" | "punct" | "space" | "upper" | "xdigit" | "word" => Prop::from_name(&name),
            _ => None,
        };
        let Some(prop) = prop else {
            return fail("invalid POSIX bracket type");
        };
        self.pos = i + 2;
        Ok(Some(Item::Prop(prop, neg)))
    }

    /// One thing in a class: a character, or a shorthand that is a set.
    fn class_atom(&mut self, c: char) -> PResult<ClassAtom> {
        if c != '\\' {
            return Ok(ClassAtom::Char(c));
        }
        let Some(e) = self.next() else {
            return fail("end pattern at escape");
        };
        Ok(match e {
            'd' => ClassAtom::Item(Item::Prop(Prop::Digit, false)),
            'D' => ClassAtom::Item(Item::Prop(Prop::Digit, true)),
            'w' => ClassAtom::Item(Item::Prop(Prop::Word, false)),
            'W' => ClassAtom::Item(Item::Prop(Prop::Word, true)),
            's' => ClassAtom::Item(Item::Prop(Prop::Space, false)),
            'S' => ClassAtom::Item(Item::Prop(Prop::Space, true)),
            'h' => ClassAtom::Item(Item::Prop(Prop::XDigit, false)),
            'H' => ClassAtom::Item(Item::Prop(Prop::XDigit, true)),
            'p' | 'P' if self.peek() != Some('{') => ClassAtom::Char(e),
            'p' | 'P' => {
                let (p, neg) = self.property(e == 'P')?;
                ClassAtom::Item(Item::Prop(p, neg))
            }
            'b' => ClassAtom::Char('\u{08}'),
            _ => match self.char_escape(e)? {
                Some(ch) => ClassAtom::Char(ch),
                None => ClassAtom::Char(e),
            },
        })
    }

    /// The inside of `[...]`, the cursor just after the `[`, left after the `]`.
    fn parse_class_body(&mut self, flags: Flags) -> PResult<ClassExpr> {
        self.depth += 1;
        if self.depth > MAX_PATTERN_NESTING {
            return fail("pattern nests too deeply");
        }
        let neg = self.eat('^');
        let mut ands: Vec<Vec<Item>> = vec![Vec::new()];
        let mut first = true;
        loop {
            let Some(c) = self.next() else {
                return fail("premature end of char-class");
            };
            match c {
                ']' if !first => break,
                '[' => {
                    if self.peek() == Some(':')
                        && let Some(item) = self.try_posix()?
                    {
                        ands.last_mut().map(|u| u.push(item));
                    } else {
                        let sub = self.parse_class_body(flags)?;
                        ands.last_mut().map(|u| u.push(Item::Sub(Box::new(sub))));
                    }
                }
                '&' if self.peek() == Some('&') => {
                    self.pos += 1;
                    ands.push(Vec::new());
                }
                _ => match self.class_atom(c)? {
                    ClassAtom::Item(item) => {
                        ands.last_mut().map(|u| u.push(item));
                    }
                    ClassAtom::Char(a) => {
                        let mut pushed = false;
                        if self.peek() == Some('-')
                            && self.peek_at(1).is_some_and(|n| n != ']' && n != '[')
                        {
                            let save = self.pos;
                            self.pos += 1;
                            let c2 = self.next().unwrap_or(']');
                            match self.class_atom(c2)? {
                                ClassAtom::Char(b) => {
                                    if b < a {
                                        return fail("empty range in char class");
                                    }
                                    ands.last_mut().map(|u| u.push(Item::Range(a, b)));
                                    pushed = true;
                                }
                                ClassAtom::Item(_) => {
                                    // `a-\d`: the dash is a character, the escape is read again
                                    self.pos = save + 1;
                                }
                            }
                            if !pushed {
                                ands.last_mut().map(|u| {
                                    u.push(Item::Range(a, a));
                                    u.push(Item::Range('-', '-'));
                                });
                                pushed = true;
                            }
                        }
                        if !pushed {
                            ands.last_mut().map(|u| u.push(Item::Range(a, a)));
                        }
                    }
                },
            }
            first = false;
        }
        self.depth -= 1;
        Ok(ClassExpr { neg, ands })
    }
}

enum ClassAtom {
    Char(char),
    Item(Item),
}

/// How many capturing groups a pattern opens, counted without parsing it, to tell `\10` the backreference from `\10` the
/// octal escape.
fn count_groups(src: &[char]) -> usize {
    let mut n = 0;
    let mut i = 0;
    let mut class_depth = 0usize;
    while i < src.len() {
        match src[i] {
            '\\' => i += 1,
            '[' => class_depth += 1,
            ']' if class_depth > 0 => class_depth -= 1,
            '(' if class_depth == 0 => {
                if src.get(i + 1) != Some(&'?') {
                    n += 1;
                } else if matches!(src.get(i + 2), Some('<' | '\''))
                    && !matches!(src.get(i + 3), Some('=' | '!'))
                {
                    n += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    n
}

/* ------------------------------------------------------------------ analysis */

/// The fewest and most characters a node can match, `None` for no upper bound.
fn len_range(node: &Node) -> (usize, Option<usize>) {
    match node {
        Node::Empty | Node::Assert(_) | Node::Keep | Node::Look { .. } => (0, Some(0)),
        Node::Char(..) | Node::Any(_) | Node::Class(_) => (1, Some(1)),
        Node::Seq(items) => items.iter().fold((0, Some(0)), |(lo, hi), n| {
            let (a, b) = len_range(n);
            (lo + a, hi.zip(b).map(|(x, y)| x + y))
        }),
        Node::Alt(items) => {
            let mut lo = usize::MAX;
            let mut hi = Some(0usize);
            for n in items {
                let (a, b) = len_range(n);
                lo = lo.min(a);
                hi = hi.zip(b).map(|(x, y)| x.max(y));
            }
            (if lo == usize::MAX { 0 } else { lo }, hi)
        }
        Node::Group(_, n) | Node::Atomic(n) => len_range(n),
        Node::Repeat { node, min, max, .. } => {
            let (a, b) = len_range(node);
            let lo = a.saturating_mul(*min as usize);
            let hi = match (b, max) {
                (Some(0), _) => Some(0),
                (Some(x), Some(m)) => Some(x.saturating_mul(*m as usize)),
                _ => None,
            };
            (lo, hi)
        }
        Node::Absent(_) | Node::Backref(..) | Node::Call(_) => (0, None),
    }
}

/// Marks the bytes a match can start with. `Err` means "cannot tell"; `Ok(true)` that the node can match empty.
fn first_bytes(node: &Node, classes: &[Class], set: &mut [bool; 256]) -> Result<bool, ()> {
    match node {
        Node::Empty | Node::Assert(_) | Node::Keep | Node::Look { .. } => Ok(true),
        Node::Char(c, ci) => {
            let mut buf = [0u8; 4];
            set[c.encode_utf8(&mut buf).as_bytes()[0] as usize] = true;
            if *ci {
                for v in [fold(*c), upper(*c)] {
                    let mut b2 = [0u8; 4];
                    set[v.encode_utf8(&mut b2).as_bytes()[0] as usize] = true;
                }
                for b in 0x80..=0xff {
                    set[b] = true;
                }
            }
            Ok(false)
        }
        Node::Any(_) => {
            set.fill(true);
            Ok(false)
        }
        Node::Class(id) => {
            let class = &classes[*id];
            for b in 0u8..128 {
                if class.ascii[(b >> 6) as usize] & (1 << (b & 63)) != 0 {
                    set[b as usize] = true;
                }
            }
            for b in 0x80..=0xff {
                set[b] = true;
            }
            Ok(false)
        }
        Node::Seq(items) => {
            for n in items {
                if !first_bytes(n, classes, set)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        Node::Alt(items) => {
            let mut nullable = false;
            for n in items {
                nullable |= first_bytes(n, classes, set)?;
            }
            Ok(nullable)
        }
        Node::Group(_, n) | Node::Atomic(n) => first_bytes(n, classes, set),
        Node::Repeat { node, min, .. } => Ok(first_bytes(node, classes, set)? || *min == 0),
        Node::Absent(_) | Node::Backref(..) | Node::Call(_) => Err(()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Anchor {
    None,
    LineStart,
    G,
    BufStart,
}

fn leading_anchor(node: &Node) -> Anchor {
    match node {
        Node::Assert(Assert::Bol) => Anchor::LineStart,
        Node::Assert(Assert::G) => Anchor::G,
        Node::Assert(Assert::BufStart) => Anchor::BufStart,
        Node::Seq(items) => items.first().map_or(Anchor::None, leading_anchor),
        Node::Group(_, n) | Node::Atomic(n) => leading_anchor(n),
        Node::Alt(items) => {
            let mut it = items.iter().map(leading_anchor);
            let first = it.next().unwrap_or(Anchor::None);
            if it.all(|a| a == first) {
                first
            } else {
                Anchor::None
            }
        }
        _ => Anchor::None,
    }
}

/// The literal text every match starts with, when there is one.
fn leading_literal(node: &Node, out: &mut String) -> bool {
    match node {
        Node::Char(c, false) => {
            out.push(*c);
            true
        }
        Node::Seq(items) => {
            for n in items {
                if !leading_literal(n, out) {
                    return false;
                }
            }
            true
        }
        Node::Group(_, n) => leading_literal(n, out),
        _ => false,
    }
}

fn uses_assert(node: &Node, which: Assert) -> bool {
    match node {
        Node::Assert(a) => *a == which,
        Node::Seq(v) | Node::Alt(v) => v.iter().any(|n| uses_assert(n, which)),
        Node::Group(_, n) | Node::Atomic(n) | Node::Absent(n) => uses_assert(n, which),
        Node::Repeat { node, .. } | Node::Look { node, .. } => uses_assert(node, which),
        _ => false,
    }
}

/* ------------------------------------------------------------------ program */

#[derive(Clone, Copy, Debug)]
enum Inst {
    Char(char),
    CharCi(char),
    Any,
    AnyNl,
    Class(u32),
    Split(u32, u32),
    Jmp(u32),
    Save(u32),
    Bol,
    Eol,
    BufStart,
    BufEnd,
    BufEndNl,
    WordB,
    NotWordB,
    GAnchor,
    Keep,
    Backref {
        table: u32,
        ci: bool,
    },
    RegSet(u32),
    PosSave(u32),
    EmptyCheck {
        reg: u32,
        exit: u32,
    },
    RepeatBranch {
        reg: u32,
        min: u32,
        max: u32,
        lazy: bool,
        exit: u32,
    },
    CounterInc(u32),
    Atomic(u32),
    Look {
        neg: bool,
        behind: bool,
        lo: u32,
        hi: u32,
        end: u32,
    },
    Absent(u32),
    SubEnd,
    Call {
        target: u32,
        group: u32,
    },
    Ret(u32),
    Match,
}

struct Lower<'a> {
    prog: Vec<Inst>,
    names: &'a [(String, usize)],
    ngroups: usize,
    callable: Vec<bool>,
    group_start: Vec<u32>,
    calls: Vec<(usize, usize)>,
    nregs: u32,
    backrefs: Vec<Vec<u32>>,
}

impl Lower<'_> {
    fn pc(&self) -> u32 {
        self.prog.len() as u32
    }

    fn push(&mut self, i: Inst) -> usize {
        self.prog.push(i);
        self.prog.len() - 1
    }

    fn resolve(&self, t: &RefTarget) -> PResult<Vec<usize>> {
        match t {
            RefTarget::Index(i) => {
                if *i > self.ngroups {
                    return fail("invalid backref number/name");
                }
                Ok(vec![*i])
            }
            RefTarget::Name(n) => {
                let v: Vec<usize> = self
                    .names
                    .iter()
                    .filter(|(k, _)| k == n)
                    .map(|(_, i)| *i)
                    .collect();
                if v.is_empty() {
                    fail(format!("undefined name <{n}> reference"))
                } else {
                    Ok(v)
                }
            }
        }
    }

    fn new_reg(&mut self) -> u32 {
        self.nregs += 1;
        self.nregs - 1
    }

    fn emit(&mut self, node: &Node) -> PResult<()> {
        match node {
            Node::Empty => {}
            Node::Char(c, ci) => {
                if *ci && (fold(*c) != *c || upper(*c) != *c) {
                    self.push(Inst::CharCi(fold(*c)));
                } else {
                    self.push(Inst::Char(*c));
                }
            }
            Node::Any(dotall) => {
                self.push(if *dotall { Inst::AnyNl } else { Inst::Any });
            }
            Node::Class(id) => {
                self.push(Inst::Class(*id as u32));
            }
            Node::Seq(items) => {
                for n in items {
                    self.emit(n)?;
                }
            }
            Node::Alt(items) => {
                let mut jumps = Vec::new();
                for (i, n) in items.iter().enumerate() {
                    if i + 1 < items.len() {
                        let split = self.push(Inst::Split(0, 0));
                        self.emit(n)?;
                        jumps.push(self.push(Inst::Jmp(0)));
                        let next = self.pc();
                        self.prog[split] = Inst::Split(split as u32 + 1, next);
                    } else {
                        self.emit(n)?;
                    }
                }
                let end = self.pc();
                for j in jumps {
                    self.prog[j] = Inst::Jmp(end);
                }
            }
            Node::Group(idx, body) => {
                if self.callable[*idx] {
                    self.group_start[*idx] = self.pc();
                }
                self.push(Inst::Save((idx * 2) as u32));
                self.emit(body)?;
                self.push(Inst::Save((idx * 2 + 1) as u32));
                if self.callable[*idx] {
                    self.push(Inst::Ret(*idx as u32));
                }
            }
            Node::Repeat {
                node,
                min,
                max,
                lazy,
                possessive,
            } => {
                if *possessive {
                    let at = self.push(Inst::Atomic(0));
                    self.emit_repeat(node, *min, *max, *lazy)?;
                    self.push(Inst::SubEnd);
                    let end = self.pc();
                    self.prog[at] = Inst::Atomic(end);
                } else {
                    self.emit_repeat(node, *min, *max, *lazy)?;
                }
            }
            Node::Atomic(body) => {
                let at = self.push(Inst::Atomic(0));
                self.emit(body)?;
                self.push(Inst::SubEnd);
                let end = self.pc();
                self.prog[at] = Inst::Atomic(end);
            }
            Node::Look { ahead, neg, node } => {
                let (lo, hi) = if *ahead {
                    (0, 0)
                } else {
                    let (a, b) = len_range(node);
                    (a as u32, b.map_or(NONE, |x| x as u32))
                };
                let at = self.push(Inst::Look {
                    neg: *neg,
                    behind: !*ahead,
                    lo,
                    hi,
                    end: 0,
                });
                self.emit(node)?;
                self.push(Inst::SubEnd);
                let end = self.pc();
                self.prog[at] = Inst::Look {
                    neg: *neg,
                    behind: !*ahead,
                    lo,
                    hi,
                    end,
                };
            }
            Node::Absent(body) => {
                let at = self.push(Inst::Absent(0));
                self.emit(body)?;
                self.push(Inst::SubEnd);
                let end = self.pc();
                self.prog[at] = Inst::Absent(end);
            }
            Node::Backref(t, ci) => {
                let groups: Vec<u32> = self.resolve(t)?.into_iter().map(|g| g as u32).collect();
                self.backrefs.push(groups);
                let table = (self.backrefs.len() - 1) as u32;
                self.push(Inst::Backref { table, ci: *ci });
            }
            Node::Call(t) => {
                let g = self.resolve(t)?[0];
                let at = self.push(Inst::Call {
                    target: 0,
                    group: g as u32,
                });
                self.calls.push((at, g));
            }
            Node::Assert(a) => {
                self.push(match a {
                    Assert::Bol => Inst::Bol,
                    Assert::Eol => Inst::Eol,
                    Assert::BufStart => Inst::BufStart,
                    Assert::BufEnd => Inst::BufEnd,
                    Assert::BufEndNl => Inst::BufEndNl,
                    Assert::WordB => Inst::WordB,
                    Assert::NotWordB => Inst::NotWordB,
                    Assert::G => Inst::GAnchor,
                });
            }
            Node::Keep => {
                self.push(Inst::Keep);
            }
        }
        Ok(())
    }

    fn emit_repeat(&mut self, node: &Node, min: u32, max: Option<u32>, lazy: bool) -> PResult<()> {
        let nullable = len_range(node).0 == 0;
        match (min, max) {
            (_, Some(0)) => {
                // Never matches the body, but a group in it may still be called.
                let jmp = self.push(Inst::Jmp(0));
                self.emit(node)?;
                let end = self.pc();
                self.prog[jmp] = Inst::Jmp(end);
            }
            (0, Some(1)) => {
                let split = self.push(Inst::Split(0, 0));
                self.emit(node)?;
                let end = self.pc();
                self.prog[split] = if lazy {
                    Inst::Split(end, split as u32 + 1)
                } else {
                    Inst::Split(split as u32 + 1, end)
                };
            }
            (0, None) => {
                let split = self.push(Inst::Split(0, 0));
                let reg = nullable.then(|| self.new_reg());
                if let Some(r) = reg {
                    self.push(Inst::PosSave(r));
                }
                self.emit(node)?;
                let check = reg.map(|r| (self.push(Inst::EmptyCheck { reg: r, exit: 0 }), r));
                self.push(Inst::Jmp(split as u32));
                let end = self.pc();
                if let Some((at, r)) = check {
                    self.prog[at] = Inst::EmptyCheck { reg: r, exit: end };
                }
                self.prog[split] = if lazy {
                    Inst::Split(end, split as u32 + 1)
                } else {
                    Inst::Split(split as u32 + 1, end)
                };
            }
            (1, None) => {
                let start = self.pc();
                let reg = nullable.then(|| self.new_reg());
                if let Some(r) = reg {
                    self.push(Inst::PosSave(r));
                }
                self.emit(node)?;
                let check = reg.map(|r| (self.push(Inst::EmptyCheck { reg: r, exit: 0 }), r));
                let split = self.push(Inst::Split(0, 0));
                let end = self.pc();
                if let Some((at, r)) = check {
                    self.prog[at] = Inst::EmptyCheck { reg: r, exit: end };
                }
                self.prog[split] = if lazy {
                    Inst::Split(end, start)
                } else {
                    Inst::Split(start, end)
                };
            }
            _ => {
                let counter = self.new_reg();
                self.push(Inst::RegSet(counter));
                let branch = self.push(Inst::RepeatBranch {
                    reg: counter,
                    min,
                    max: max.unwrap_or(NONE),
                    lazy,
                    exit: 0,
                });
                let reg = nullable.then(|| self.new_reg());
                if let Some(r) = reg {
                    self.push(Inst::PosSave(r));
                }
                self.emit(node)?;
                let check = reg.map(|r| (self.push(Inst::EmptyCheck { reg: r, exit: 0 }), r));
                self.push(Inst::CounterInc(counter));
                self.push(Inst::Jmp(branch as u32));
                let end = self.pc();
                if let Some((at, r)) = check {
                    self.prog[at] = Inst::EmptyCheck { reg: r, exit: end };
                }
                self.prog[branch] = Inst::RepeatBranch {
                    reg: counter,
                    min,
                    max: max.unwrap_or(NONE),
                    lazy,
                    exit: end,
                };
            }
        }
        Ok(())
    }
}

fn collect_calls(node: &Node, lower: &Lower<'_>, out: &mut Vec<bool>) -> PResult<()> {
    match node {
        Node::Call(t) => {
            let g = lower.resolve(t)?[0];
            out[g] = true;
        }
        Node::Seq(v) | Node::Alt(v) => {
            for n in v {
                collect_calls(n, lower, out)?;
            }
        }
        Node::Group(_, n) | Node::Atomic(n) | Node::Absent(n) => collect_calls(n, lower, out)?,
        Node::Repeat { node, .. } | Node::Look { node, .. } => collect_calls(node, lower, out)?,
        _ => {}
    }
    Ok(())
}

/* ------------------------------------------------------------------ compiled regex */

/// A compiled pattern.
#[derive(Clone, Debug)]
pub struct Regex {
    prog: Vec<Inst>,
    classes: Vec<Class>,
    backrefs: Vec<Vec<u32>>,
    ngroups: usize,
    nregs: usize,
    first: Option<Box<[bool; 256]>>,
    prefix: Option<String>,
    anchor: Anchor,
    uses_g: bool,
}

/// What a search is run over.
#[derive(Clone, Copy, Debug)]
pub struct MatchContext<'a> {
    /// The text, a line with its newline.
    pub text: &'a str,
    /// Where `\G` matches, if it matches anywhere.
    pub g_pos: Option<usize>,
    /// Whether `\A` matches at the start of the text.
    pub allow_a: bool,
}

/// A match, as byte offsets into the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub start: usize,
    pub end: usize,
    /// Group 0 is the whole match, then one entry per group in the order their parentheses open.
    pub captures: Vec<Option<(usize, usize)>>,
}

impl Regex {
    /// Compiles an Oniguruma pattern.
    pub fn new(pattern: &str) -> Result<Self, RegexError> {
        let src: Vec<char> = pattern.chars().collect();
        let total_groups = count_groups(&src);
        let mut parser = Parser {
            src,
            pos: 0,
            ngroups: 0,
            total_groups,
            names: Vec::new(),
            classes: Vec::new(),
            depth: 0,
        };
        let root = parser.parse_alt(Flags::default())?;
        if parser.pos < parser.src.len() {
            return fail("unmatched close parenthesis");
        }
        let ngroups = parser.ngroups;
        let mut lower = Lower {
            prog: Vec::new(),
            names: &parser.names,
            ngroups,
            callable: vec![false; ngroups + 1],
            group_start: vec![NONE; ngroups + 1],
            calls: Vec::new(),
            nregs: 0,
            backrefs: Vec::new(),
        };
        let mut callable = vec![false; ngroups + 1];
        collect_calls(&root, &lower, &mut callable)?;
        lower.callable = callable;
        lower.emit(&root)?;
        if lower.callable[0] {
            lower.push(Inst::Ret(0));
            lower.group_start[0] = 0;
        }
        lower.push(Inst::Match);
        let calls = std::mem::take(&mut lower.calls);
        for (at, g) in calls {
            let target = lower.group_start[g];
            if target == NONE {
                return fail("never ending recursion");
            }
            lower.prog[at] = Inst::Call {
                target,
                group: g as u32,
            };
        }
        let Lower {
            prog,
            nregs,
            backrefs,
            ..
        } = lower;

        let mut set = [false; 256];
        let first = match first_bytes(&root, &parser.classes, &mut set) {
            Ok(false) => Some(Box::new(set)),
            _ => None,
        };
        let mut prefix_text = String::new();
        let _ = leading_literal(&root, &mut prefix_text);
        let prefix = (!prefix_text.is_empty()).then_some(prefix_text);
        Ok(Self {
            prog,
            classes: parser.classes,
            backrefs,
            ngroups,
            nregs: nregs as usize,
            first,
            prefix,
            anchor: leading_anchor(&root),
            uses_g: uses_assert(&root, Assert::G),
        })
    }

    /// Whether a match depends on `\G`, so a result found from one place can not stand for a search from another.
    #[must_use]
    pub const fn uses_g(&self) -> bool {
        self.uses_g
    }

    /// The first match that starts at or after `from`, spending from `budget`.
    pub fn find(
        &self,
        ctx: &MatchContext<'_>,
        from: usize,
        budget: &mut u64,
    ) -> Result<Option<Match>, Exhausted> {
        let text = ctx.text;
        let len = text.len();
        if from > len {
            return Ok(None);
        }
        let bytes = text.as_bytes();
        let mut vm = Vm::new(self, ctx, *budget);
        let mut start = from;
        let result = loop {
            if start > len {
                break None;
            }
            match self.anchor {
                Anchor::G => {
                    match ctx.g_pos {
                        Some(g) if g >= start && g <= len && text.is_char_boundary(g) => start = g,
                        _ => break None,
                    }
                    let r = vm.attempt(start);
                    match r {
                        Ok(true) => break Some(start),
                        Ok(false) => break None,
                        Err(e) => {
                            *budget = vm.steps_left;
                            return Err(e);
                        }
                    }
                }
                Anchor::BufStart => {
                    if start > 0 || !ctx.allow_a {
                        break None;
                    }
                }
                Anchor::LineStart => {
                    while start > 0 && !(start < len && bytes[start - 1] == b'\n') {
                        match text[start..].find('\n') {
                            Some(i) => start += i + 1,
                            None => {
                                start = len + 1;
                                break;
                            }
                        }
                    }
                    if start > len {
                        break None;
                    }
                }
                Anchor::None => {
                    if let Some(prefix) = &self.prefix {
                        match text[start..].find(prefix.as_str()) {
                            Some(i) => start += i,
                            None => break None,
                        }
                    } else if let Some(first) = &self.first {
                        while start < len && !first[bytes[start] as usize] {
                            start += 1;
                        }
                        if start >= len {
                            break None;
                        }
                        if !text.is_char_boundary(start) {
                            start += 1;
                            continue;
                        }
                    }
                }
            }
            match vm.attempt(start) {
                Ok(true) => break Some(start),
                Ok(false) => {}
                Err(e) => {
                    *budget = vm.steps_left;
                    return Err(e);
                }
            }
            if start >= len {
                break None;
            }
            start += text[start..].chars().next().map_or(1, char::len_utf8);
        };
        *budget = vm.steps_left;
        Ok(result.map(|s| vm.result(s)))
    }

    /// The match that starts exactly at `at`.
    #[cfg(test)]
    pub fn match_at(
        &self,
        ctx: &MatchContext<'_>,
        at: usize,
        budget: &mut u64,
    ) -> Result<Option<Match>, Exhausted> {
        if at > ctx.text.len() || !ctx.text.is_char_boundary(at) {
            return Ok(None);
        }
        let mut vm = Vm::new(self, ctx, *budget);
        let r = vm.attempt(at);
        *budget = vm.steps_left;
        Ok(r?.then(|| vm.result(at)))
    }
}

/* ------------------------------------------------------------------ machine */

#[derive(Clone, Copy, Debug)]
enum Bt {
    Alt {
        pc: u32,
        pos: usize,
        frame: u32,
    },
    Slot {
        slot: u32,
        old: usize,
    },
    Reg {
        reg: u32,
        old: usize,
    },
    Keep {
        old: usize,
    },
    Absent {
        pc: u32,
        lo: usize,
        hi: usize,
        frame: u32,
    },
}

impl Bt {
    const fn is_undo(&self) -> bool {
        matches!(self, Bt::Slot { .. } | Bt::Reg { .. } | Bt::Keep { .. })
    }
}

struct Frame {
    group: u32,
    ret_pc: u32,
    parent: u32,
    depth: u32,
    regs: Option<Box<[usize]>>,
}

struct Vm<'r, 't> {
    re: &'r Regex,
    ctx: &'r MatchContext<'t>,
    text: &'t str,
    bytes: &'t [u8],
    slots: Vec<usize>,
    regs: Vec<usize>,
    stack: Vec<Bt>,
    frames: Vec<Frame>,
    cur_frame: u32,
    keep: usize,
    end_pos: usize,
    steps_left: u64,
    nest: u32,
}

/// The memory of a machine that is done, for the next one. A line of code takes a few hundred.
#[derive(Default)]
struct Spare {
    slots: Vec<usize>,
    regs: Vec<usize>,
    stack: Vec<Bt>,
    frames: Vec<Frame>,
}

thread_local! {
    static SPARE: Cell<Spare> = Cell::default();
}

impl Drop for Vm<'_, '_> {
    fn drop(&mut self) {
        // A pattern that went astray may have needed far more than the next ones do.
        self.stack.truncate(0);
        self.stack.shrink_to(1024);
        self.frames.clear();
        self.frames.shrink_to(1024);
        let spare = Spare {
            slots: std::mem::take(&mut self.slots),
            regs: std::mem::take(&mut self.regs),
            stack: std::mem::take(&mut self.stack),
            frames: std::mem::take(&mut self.frames),
        };
        let _ = SPARE.try_with(|cell| cell.set(spare));
    }
}

impl<'r, 't> Vm<'r, 't> {
    fn new(re: &'r Regex, ctx: &'r MatchContext<'t>, budget: u64) -> Self {
        let mut spare = SPARE.take();
        spare.slots.clear();
        spare.slots.resize((re.ngroups + 1) * 2, UNSET);
        spare.regs.clear();
        spare.regs.resize(re.nregs, 0);
        Self {
            re,
            ctx,
            text: ctx.text,
            bytes: ctx.text.as_bytes(),
            slots: spare.slots,
            regs: spare.regs,
            stack: spare.stack,
            frames: spare.frames,
            cur_frame: NONE,
            keep: UNSET,
            end_pos: 0,
            steps_left: budget,
            nest: 0,
        }
    }

    /// Runs the program from `start`. On a miss every change it made is undone, so the next attempt starts clean.
    fn attempt(&mut self, start: usize) -> Result<bool, Exhausted> {
        self.frames.clear();
        self.cur_frame = NONE;
        let ok = self.run(0, start, None)?;
        if ok {
            self.slots[0] = start;
            self.slots[1] = self.end_pos;
        }
        Ok(ok)
    }

    fn result(&self, start: usize) -> Match {
        let mut captures = Vec::with_capacity(self.re.ngroups + 1);
        let from = if self.keep == UNSET { start } else { self.keep };
        captures.push(Some((from.min(self.end_pos), self.end_pos)));
        for g in 1..=self.re.ngroups {
            let (s, e) = (self.slots[g * 2], self.slots[g * 2 + 1]);
            captures.push((s != UNSET && e != UNSET && s <= e).then_some((s, e)));
        }
        Match {
            start: from.min(self.end_pos),
            end: self.end_pos,
            captures,
        }
    }

    #[inline]
    fn char_at(&self, pos: usize) -> Option<(char, usize)> {
        let b = *self.bytes.get(pos)?;
        if b < 0x80 {
            return Some((b as char, 1));
        }
        let c = self.text.get(pos..)?.chars().next()?;
        Some((c, c.len_utf8()))
    }

    fn prev_char(&self, pos: usize) -> Option<(char, usize)> {
        if pos == 0 {
            return None;
        }
        let b = self.bytes[pos - 1];
        if b < 0x80 {
            return Some((b as char, pos - 1));
        }
        let mut i = pos - 1;
        while i > 0 && !self.text.is_char_boundary(i) {
            i -= 1;
        }
        let c = self.text[i..].chars().next()?;
        Some((c, i))
    }

    fn push(&mut self, bt: Bt) -> Result<(), Exhausted> {
        if self.stack.len() >= MAX_STACK {
            return Err(Exhausted);
        }
        self.stack.push(bt);
        Ok(())
    }

    fn set_slot(&mut self, slot: u32, value: usize) -> Result<(), Exhausted> {
        let old = self.slots[slot as usize];
        self.push(Bt::Slot { slot, old })?;
        self.slots[slot as usize] = value;
        Ok(())
    }

    fn set_reg(&mut self, reg: u32, value: usize) -> Result<(), Exhausted> {
        let old = self.regs[reg as usize];
        self.push(Bt::Reg { reg, old })?;
        self.regs[reg as usize] = value;
        Ok(())
    }

    /// Pops to the most recent choice above `base`, undoing what was recorded since, and returns where it resumes.
    fn backtrack(&mut self, base: usize) -> Result<Option<(usize, usize)>, Exhausted> {
        while self.stack.len() > base {
            let Some(top) = self.stack.pop() else { break };
            match top {
                Bt::Slot { slot, old } => self.slots[slot as usize] = old,
                Bt::Reg { reg, old } => self.regs[reg as usize] = old,
                Bt::Keep { old } => self.keep = old,
                Bt::Alt { pc, pos, frame } => {
                    self.cur_frame = frame;
                    return Ok(Some((pc as usize, pos)));
                }
                Bt::Absent { pc, lo, hi, frame } => {
                    self.cur_frame = frame;
                    if hi > lo {
                        let prev = self.prev_char(hi).map_or(lo, |(_, p)| p.max(lo));
                        self.push(Bt::Absent {
                            pc,
                            lo,
                            hi: prev,
                            frame,
                        })?;
                    }
                    return Ok(Some((pc as usize, hi)));
                }
            }
        }
        Ok(None)
    }

    /// Drops everything above `to`, undoing it.
    fn unwind(&mut self, to: usize) {
        while self.stack.len() > to {
            match self.stack.pop() {
                Some(Bt::Slot { slot, old }) => self.slots[slot as usize] = old,
                Some(Bt::Reg { reg, old }) => self.regs[reg as usize] = old,
                Some(Bt::Keep { old }) => self.keep = old,
                _ => {}
            }
        }
    }

    /// Drops the choices above `from`, keeping what is needed to undo the captures they made.
    fn compact(&mut self, from: usize) {
        let mut w = from;
        for r in from..self.stack.len() {
            let e = self.stack[r];
            if e.is_undo() {
                self.stack[w] = e;
                w += 1;
            }
        }
        self.stack.truncate(w);
    }

    fn run(&mut self, pc: usize, pos: usize, end_req: Option<usize>) -> Result<bool, Exhausted> {
        self.nest += 1;
        if self.nest > MAX_NEST {
            self.nest -= 1;
            return Err(Exhausted);
        }
        let r = self.run_inner(pc, pos, end_req);
        self.nest -= 1;
        r
    }

    fn look_behind(
        &mut self,
        body: usize,
        pos: usize,
        lo: u32,
        hi: u32,
    ) -> Result<bool, Exhausted> {
        let mut start = pos;
        for _ in 0..lo {
            match self.prev_char(start) {
                Some((_, p)) => start = p,
                None => return Ok(false),
            }
        }
        let mut k = lo;
        loop {
            if self.run(body, start, Some(pos))? {
                return Ok(true);
            }
            if (hi != NONE && k >= hi) || start == 0 {
                return Ok(false);
            }
            match self.prev_char(start) {
                Some((_, p)) => start = p,
                None => return Ok(false),
            }
            k += 1;
        }
    }

    #[allow(clippy::too_many_lines)]
    fn run_inner(
        &mut self,
        mut pc: usize,
        mut pos: usize,
        end_req: Option<usize>,
    ) -> Result<bool, Exhausted> {
        let base = self.stack.len();
        macro_rules! backtrack {
            () => {{
                match self.backtrack(base)? {
                    Some((p, q)) => {
                        pc = p;
                        pos = q;
                        continue;
                    }
                    None => return Ok(false),
                }
            }};
        }
        loop {
            if self.steps_left == 0 {
                return Err(Exhausted);
            }
            self.steps_left -= 1;
            match self.re.prog[pc] {
                Inst::Char(c) => match self.char_at(pos) {
                    Some((ch, n)) if ch == c => {
                        pos += n;
                        pc += 1;
                    }
                    _ => backtrack!(),
                },
                Inst::CharCi(c) => match self.char_at(pos) {
                    Some((ch, n)) if ch == c || fold(ch) == c => {
                        pos += n;
                        pc += 1;
                    }
                    _ => backtrack!(),
                },
                Inst::Any => match self.char_at(pos) {
                    Some((ch, n)) if ch != '\n' => {
                        pos += n;
                        pc += 1;
                    }
                    _ => backtrack!(),
                },
                Inst::AnyNl => match self.char_at(pos) {
                    Some((_, n)) => {
                        pos += n;
                        pc += 1;
                    }
                    None => backtrack!(),
                },
                Inst::Class(id) => match self.char_at(pos) {
                    Some((ch, n)) if self.re.classes[id as usize].matches(ch) => {
                        pos += n;
                        pc += 1;
                    }
                    _ => backtrack!(),
                },
                Inst::Split(a, b) => {
                    let frame = self.cur_frame;
                    self.push(Bt::Alt { pc: b, pos, frame })?;
                    pc = a as usize;
                }
                Inst::Jmp(a) => pc = a as usize,
                Inst::Save(slot) => {
                    self.set_slot(slot, pos)?;
                    pc += 1;
                }
                Inst::Bol => {
                    if pos == 0 || (pos < self.bytes.len() && self.bytes[pos - 1] == b'\n') {
                        pc += 1;
                    } else {
                        backtrack!();
                    }
                }
                Inst::Eol => {
                    if pos >= self.bytes.len() || self.bytes[pos] == b'\n' {
                        pc += 1;
                    } else {
                        backtrack!();
                    }
                }
                Inst::BufStart => {
                    if pos == 0 && self.ctx.allow_a {
                        pc += 1;
                    } else {
                        backtrack!();
                    }
                }
                Inst::BufEnd => {
                    if pos == self.bytes.len() {
                        pc += 1;
                    } else {
                        backtrack!();
                    }
                }
                Inst::BufEndNl => {
                    let n = self.bytes.len();
                    if pos == n || (pos + 1 == n && self.bytes[pos] == b'\n') {
                        pc += 1;
                    } else {
                        backtrack!();
                    }
                }
                Inst::WordB | Inst::NotWordB => {
                    let before = self.prev_char(pos).is_some_and(|(c, _)| is_word(c));
                    let after = self.char_at(pos).is_some_and(|(c, _)| is_word(c));
                    let at_boundary = before != after;
                    if at_boundary == matches!(self.re.prog[pc], Inst::WordB) {
                        pc += 1;
                    } else {
                        backtrack!();
                    }
                }
                Inst::GAnchor => {
                    if self.ctx.g_pos == Some(pos) {
                        pc += 1;
                    } else {
                        backtrack!();
                    }
                }
                Inst::Keep => {
                    let old = self.keep;
                    self.push(Bt::Keep { old })?;
                    self.keep = pos;
                    pc += 1;
                }
                Inst::Backref { table, ci } => {
                    let mut matched = None;
                    for &g in self.re.backrefs[table as usize].iter().rev() {
                        let (s, e) = (self.slots[g as usize * 2], self.slots[g as usize * 2 + 1]);
                        if s == UNSET || e == UNSET || e < s {
                            continue;
                        }
                        let want = &self.text[s..e];
                        let have = &self.text[pos..];
                        if !ci {
                            if have.starts_with(want) {
                                matched = Some(want.len());
                                break;
                            }
                        } else {
                            let mut hc = have.chars();
                            let mut used = 0;
                            let mut ok = true;
                            for wc in want.chars() {
                                match hc.next() {
                                    Some(h) if h == wc || fold(h) == fold(wc) => {
                                        used += h.len_utf8();
                                    }
                                    _ => {
                                        ok = false;
                                        break;
                                    }
                                }
                            }
                            if ok {
                                matched = Some(used);
                                break;
                            }
                        }
                    }
                    match matched {
                        Some(n) => {
                            pos += n;
                            pc += 1;
                        }
                        None => backtrack!(),
                    }
                }
                Inst::RegSet(r) => {
                    self.set_reg(r, 0)?;
                    pc += 1;
                }
                Inst::PosSave(r) => {
                    self.set_reg(r, pos)?;
                    pc += 1;
                }
                Inst::EmptyCheck { reg, exit } => {
                    if self.regs[reg as usize] == pos {
                        pc = exit as usize;
                    } else {
                        pc += 1;
                    }
                }
                Inst::CounterInc(r) => {
                    let v = self.regs[r as usize] + 1;
                    self.set_reg(r, v)?;
                    pc += 1;
                }
                Inst::RepeatBranch {
                    reg,
                    min,
                    max,
                    lazy,
                    exit,
                } => {
                    let count = self.regs[reg as usize];
                    if count < min as usize {
                        pc += 1;
                    } else if max != NONE && count >= max as usize {
                        pc = exit as usize;
                    } else if lazy {
                        let frame = self.cur_frame;
                        self.push(Bt::Alt {
                            pc: pc as u32 + 1,
                            pos,
                            frame,
                        })?;
                        pc = exit as usize;
                    } else {
                        let frame = self.cur_frame;
                        self.push(Bt::Alt {
                            pc: exit,
                            pos,
                            frame,
                        })?;
                        pc += 1;
                    }
                }
                Inst::Atomic(end) => {
                    let mark = self.stack.len();
                    if self.run(pc + 1, pos, None)? {
                        pos = self.end_pos;
                        self.compact(mark);
                        pc = end as usize;
                    } else {
                        backtrack!();
                    }
                }
                Inst::Look {
                    neg,
                    behind,
                    lo,
                    hi,
                    end,
                } => {
                    let mark = self.stack.len();
                    let ok = if behind {
                        self.look_behind(pc + 1, pos, lo, hi)?
                    } else {
                        self.run(pc + 1, pos, None)?
                    };
                    if neg {
                        if ok {
                            self.unwind(mark);
                            backtrack!();
                        }
                        pc = end as usize;
                    } else if ok {
                        self.compact(mark);
                        pc = end as usize;
                    } else {
                        backtrack!();
                    }
                }
                Inst::Absent(end) => {
                    // The longest stretch from here that holds no match of the operand, shorter ones on backtrack.
                    let len = self.bytes.len();
                    let mut limit = len + 1;
                    let mut s = pos;
                    while s < limit && s <= len {
                        let mark = self.stack.len();
                        if self.run(pc + 1, s, None)? {
                            limit = limit.min(self.end_pos);
                            self.unwind(mark);
                        }
                        match self.char_at(s) {
                            Some((_, n)) => s += n,
                            None => break,
                        }
                    }
                    if limit <= pos {
                        backtrack!();
                    }
                    let mut hi = (limit - 1).min(len);
                    while hi > pos && !self.text.is_char_boundary(hi) {
                        hi -= 1;
                    }
                    if hi > pos {
                        let prev = self.prev_char(hi).map_or(pos, |(_, p)| p.max(pos));
                        let frame = self.cur_frame;
                        self.push(Bt::Absent {
                            pc: end,
                            lo: pos,
                            hi: prev,
                            frame,
                        })?;
                    }
                    pos = hi;
                    pc = end as usize;
                }
                Inst::SubEnd => {
                    if let Some(e) = end_req
                        && pos != e
                    {
                        backtrack!();
                    }
                    self.end_pos = pos;
                    return Ok(true);
                }
                Inst::Call { target, group } => {
                    let depth = if self.cur_frame == NONE {
                        1
                    } else {
                        self.frames[self.cur_frame as usize].depth + 1
                    };
                    if depth > MAX_CALL_DEPTH || self.frames.len() >= MAX_FRAMES {
                        return Err(Exhausted);
                    }
                    let regs =
                        (!self.regs.is_empty()).then(|| self.regs.clone().into_boxed_slice());
                    self.frames.push(Frame {
                        group,
                        ret_pc: pc as u32 + 1,
                        parent: self.cur_frame,
                        depth,
                        regs,
                    });
                    self.cur_frame = (self.frames.len() - 1) as u32;
                    pc = target as usize;
                }
                Inst::Ret(g) => {
                    if self.cur_frame != NONE && self.frames[self.cur_frame as usize].group == g {
                        let (ret_pc, parent) = {
                            let f = &self.frames[self.cur_frame as usize];
                            (f.ret_pc, f.parent)
                        };
                        if let Some(saved) = self.frames[self.cur_frame as usize].regs.clone() {
                            for (i, v) in saved.iter().enumerate() {
                                if self.regs[i] != *v {
                                    self.set_reg(i as u32, *v)?;
                                }
                            }
                        }
                        self.cur_frame = parent;
                        pc = ret_pc as usize;
                    } else {
                        pc += 1;
                    }
                }
                Inst::Match => {
                    self.end_pos = pos;
                    return Ok(true);
                }
            }
        }
    }
}

/* ------------------------------------------------------------------ helpers for the tokenizer */

/// Escapes every character `vscode-textmate` escapes when it puts a captured piece of text into an `end` or `while`
/// pattern (`escapeRegExpCharacters`).
#[must_use]
pub fn escape_regex(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 4);
    for c in text.chars() {
        if matches!(
            c,
            '-' | '\\'
                | '{'
                | '}'
                | '*'
                | '+'
                | '?'
                | '|'
                | '^'
                | '$'
                | '.'
                | ','
                | '['
                | ']'
                | '('
                | ')'
                | '#'
        ) || c.is_whitespace()
        {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Whether a pattern has a `\1` style reference, which makes it one that is built again for each begin match
/// (`HAS_BACK_REFERENCES` in `vscode-textmate`).
#[must_use]
pub fn has_back_references(pattern: &str) -> bool {
    let b = pattern.as_bytes();
    (0..b.len().saturating_sub(1)).any(|i| b[i] == b'\\' && b[i + 1].is_ascii_digit())
}

/// Puts the text each `\N` of `pattern` stands for, escaped, in its place (`resolveBackReferences`).
#[must_use]
pub fn resolve_back_references(
    pattern: &str,
    text: &str,
    captures: &[Option<(usize, usize)>],
) -> String {
    let b = pattern.as_bytes();
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut i = 0;
    let mut last = 0;
    while i + 1 < b.len() {
        if b[i] == b'\\' && b[i + 1].is_ascii_digit() {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            out.push_str(&pattern[last..i]);
            if let Ok(n) = pattern[i + 1..j].parse::<usize>()
                && let Some(Some((s, e))) = captures.get(n)
            {
                out.push_str(&escape_regex(&text[*s..*e]));
            }
            last = j;
            i = j;
        } else {
            i += 1;
        }
    }
    out.push_str(&pattern[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(pattern: &str, text: &str) -> Option<Match> {
        let re = Regex::new(pattern).unwrap_or_else(|e| panic!("{pattern}: {e}"));
        let ctx = MatchContext {
            text,
            g_pos: Some(0),
            allow_a: true,
        };
        let mut budget = 1_000_000;
        re.find(&ctx, 0, &mut budget).unwrap()
    }

    fn span(pattern: &str, text: &str) -> Option<(usize, usize)> {
        find(pattern, text).map(|m| (m.start, m.end))
    }

    fn group(pattern: &str, text: &str, n: usize) -> Option<String> {
        let m = find(pattern, text)?;
        m.captures[n].map(|(s, e)| text[s..e].to_owned())
    }

    #[test]
    fn literals_classes_and_quantifiers() {
        assert_eq!(span("abc", "xxabcxx"), Some((2, 5)));
        assert_eq!(span("a+b", "caaab"), Some((1, 5)));
        assert_eq!(span("a.c", "a\nc abc"), Some((4, 7)));
        assert_eq!(span("(?m)a.c", "a\nc"), Some((0, 3)));
        assert_eq!(span("[a-c]+", "xxbcaxx"), Some((2, 5)));
        assert_eq!(span("[^a-c]+", "abxyc"), Some((2, 4)));
        assert_eq!(span("x{2,3}", "xxxxx"), Some((0, 3)));
        assert_eq!(span("x{2,3}?", "xxxxx"), Some((0, 2)));
        assert_eq!(span("a{,2}", "aaa"), Some((0, 2)));
        assert_eq!(span("a{2}", "aaa"), Some((0, 2)));
        assert_eq!(span("a{x", "a{x"), Some((0, 3)));
        assert_eq!(span("(?i)AbC", "xabcx"), Some((1, 4)));
    }

    #[test]
    fn nested_classes_posix_and_intersection() {
        assert_eq!(span("[a-z&&[^aeiou]]+", "aebcdi"), Some((2, 5)));
        assert_eq!(span("[[:alpha:]]+", "12ab3"), Some((2, 4)));
        assert_eq!(span("[[:^digit:]]+", "12ab3"), Some((2, 4)));
        assert_eq!(span("[\\d\\-]+", "ab-12-c"), Some((2, 6)));
        assert_eq!(span("[]a]+", "x]a]"), Some((1, 4)));
        assert_eq!(span("\\h+", "xyz1fAgz"), Some((3, 6)));
    }

    #[test]
    fn anchors_and_word_boundaries() {
        assert_eq!(span("^b", "a\nb\n"), Some((2, 3)));
        assert_eq!(span("a$", "ba\n"), Some((1, 2)));
        assert_eq!(span("\\bcat\\b", "concat cat"), Some((7, 10)));
        assert_eq!(span("\\Bcat", "concat cat"), Some((3, 6)));
        assert_eq!(span("\\Aab", "ab"), Some((0, 2)));
        assert_eq!(span("b\\Z", "ab\n"), Some((1, 2)));
        assert_eq!(span("b\\z", "ab\n"), None);
    }

    #[test]
    fn g_anchor_follows_the_context() {
        let re = Regex::new("\\Gab").unwrap();
        let text = "xxab";
        let mut budget = 10_000;
        let at2 = MatchContext {
            text,
            g_pos: Some(2),
            allow_a: true,
        };
        assert_eq!(
            re.find(&at2, 0, &mut budget).unwrap().map(|m| m.start),
            Some(2)
        );
        let none = MatchContext {
            text,
            g_pos: None,
            allow_a: true,
        };
        assert_eq!(re.find(&none, 0, &mut budget).unwrap(), None);
    }

    #[test]
    fn groups_names_and_backreferences() {
        assert_eq!(group("(a)(b)?", "ac", 2), None);
        assert_eq!(
            group("(?<q>['\"]).*?\\k<q>", "say 'hi' now", 1).as_deref(),
            Some("'")
        );
        assert_eq!(span("(['\"]).*?\\1", "say 'hi' now"), Some((4, 8)));
        assert_eq!(group("(?<x>a)(b)", "ab", 2).as_deref(), Some("b"));
        assert_eq!(span("(a)\\1", "aa"), Some((0, 2)));
        assert_eq!(span("(?i)(a)\\1", "aA"), Some((0, 2)));
    }

    #[test]
    fn lookaround() {
        assert_eq!(span("a(?=b)", "ac ab"), Some((3, 4)));
        assert_eq!(span("a(?!b)", "ab ac"), Some((3, 4)));
        assert_eq!(span("(?<=x)y", "ay xy"), Some((4, 5)));
        assert_eq!(span("(?<!x)y", "xy ay"), Some((4, 5)));
        assert_eq!(span("(?<=ab|c)d", "abd"), Some((2, 3)));
        assert_eq!(span("(?<=ab|c)d", "cd"), Some((1, 2)));
        assert_eq!(span("(?<=\\bfoo)bar", "foobar"), Some((3, 6)));
        assert_eq!(group("(?=(a+))a", "aaa", 1).as_deref(), Some("aaa"));
    }

    #[test]
    fn atomic_possessive_and_lazy() {
        assert_eq!(span("(?>a+)b", "aaab"), Some((0, 4)));
        assert_eq!(span("(?>a+)a", "aaa"), None);
        assert_eq!(span("a++a", "aaa"), None);
        assert_eq!(span("a*+b", "aab"), Some((0, 3)));
        assert_eq!(span("a+?", "aaa"), Some((0, 1)));
        assert_eq!(span("<.+?>", "<a><b>"), Some((0, 3)));
    }

    #[test]
    fn keep_and_inline_options() {
        assert_eq!(span("foo\\Kbar", "foobar"), Some((3, 6)));
        assert_eq!(span("a(?i)b", "aB"), Some((0, 2)));
        // The option runs to the end of the group, alternatives included.
        assert_eq!(span("a(?i)b|c", "aC"), Some((0, 2)));
        assert_eq!(span("(?i:a)b", "Ab"), Some((0, 2)));
        assert_eq!(span("(?i:a)b", "AB"), None);
        assert_eq!(span("(?x) a b # comment\n c", "abc"), Some((0, 3)));
    }

    #[test]
    fn alternation_and_empty_loops() {
        assert_eq!(span("cat|dog", "hotdog"), Some((3, 6)));
        assert_eq!(span("(a*)*b", "aab"), Some((0, 3)));
        assert_eq!(span("(a|b*)*c", "abbc"), Some((0, 4)));
        assert_eq!(span("(?:)", "x"), Some((0, 0)));
    }

    #[test]
    fn counted_repeats_do_not_unroll() {
        assert_eq!(span("(ab){3}", "abababab"), Some((0, 6)));
        assert_eq!(span("(?:a|bc){2,}d", "abcad"), Some((0, 5)));
        assert_eq!(span("(?:a{2}){2}", "aaaaa"), Some((0, 4)));
        assert!(Regex::new("a{1,9000}b{5000}").is_ok());
    }

    #[test]
    fn subroutine_calls_and_recursion() {
        assert_eq!(
            span("(?<p>\\((?:[^()]|\\g<p>)*\\))", "x(a(b)c)y"),
            Some((1, 8))
        );
        assert_eq!(span("(\\w)\\g<1>", "ab"), Some((0, 2)));
        assert_eq!(span("\\((?:[^()]|\\g<0>)*\\)", "(a(b))"), Some((0, 6)));
        assert_eq!(span("(?<n>\\d+)-\\g<n>", "12-345"), Some((0, 6)));
    }

    #[test]
    fn absent_operator() {
        // The block comment of the C# grammar: begin, whatever holds no end, end.
        assert_eq!(
            span("/\\*(?~\\*/)\\*/", "a /* b * c */ d */"),
            Some((2, 13))
        );
        assert_eq!(span("(?~ab)", "xxabyy"), Some((0, 3)));
        assert_eq!(span("a(?~b)c", "azzzc"), Some((0, 5)));
    }

    #[test]
    fn properties_and_unicode() {
        assert_eq!(span("\\p{L}+", "12\u{e9}\u{e8}34"), Some((2, 6)));
        assert_eq!(span("\\p{^L}+", "ab12cd"), Some((2, 4)));
        assert_eq!(span("\\P{L}+", "ab12cd"), Some((2, 4)));
        assert_eq!(span("\\p{Han}+", "ab\u{4e2d}\u{6587}"), Some((2, 8)));
        assert_eq!(span("\\w+", "\u{e9}t\u{e9}!"), Some((0, 5)));
        assert!(Regex::new("\\p{Nope}").is_err());
    }

    #[test]
    fn escapes() {
        assert_eq!(span("\\x41\\u0042\\x{43}", "ABC"), Some((0, 3)));
        assert_eq!(span("\\Qa.b\\E", "axb a.b"), Some((4, 7)));
        assert_eq!(span("\\t\\n", "a\t\nb"), Some((1, 3)));
        assert_eq!(span("\\R", "a\r\nb"), Some((1, 3)));
        assert_eq!(span("a\\/b", "a/b"), Some((0, 3)));
    }

    #[test]
    fn code_points_past_unicode_end_a_range_at_the_last_character() {
        // The markdown grammar writes "any character that is not ASCII" this way
        assert_eq!(
            span("[\\x{7f}-\\x{7fffffff}]+", "ab\u{e9}\u{4e2d}cd"),
            Some((2, 7))
        );
        assert_eq!(span("[a-\\x{7fffffff}]", "\u{10ffff}"), Some((0, 4)));
        assert!(Regex::new("\\x{80000000}").is_err());
        assert!(Regex::new("\\x{41").is_err());
    }

    #[test]
    fn a_property_escape_without_its_brace_is_the_letter() {
        assert_eq!(span("[\\s\\d\\p]+", "ab 1p"), Some((2, 5)));
        assert_eq!(span("\\pa", "xpa"), Some((1, 3)));
        assert!(Regex::new("\\p{").is_err());
    }

    #[test]
    fn errors_are_explicit() {
        assert!(Regex::new("(?(1)a|b)").is_err());
        assert!(Regex::new("(a").is_err());
        assert!(Regex::new("a)").is_err());
        assert!(Regex::new("*a").is_err());
        assert!(Regex::new("[a").is_err());
        assert!(Regex::new("\\k<missing>").is_err());
        assert!(Regex::new("(?<a>x)\\g<b>").is_err());
        let deep = "(".repeat(MAX_PATTERN_NESTING + 8) + &")".repeat(MAX_PATTERN_NESTING + 8);
        assert!(Regex::new(&deep).is_err());
    }

    #[test]
    fn budget_is_reported_not_swallowed() {
        let re = Regex::new("(a+)+$").unwrap();
        let text = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab\n";
        let ctx = MatchContext {
            text,
            g_pos: None,
            allow_a: true,
        };
        let mut budget = 50_000;
        assert_eq!(re.find(&ctx, 0, &mut budget), Err(Exhausted));
        assert_eq!(budget, 0);
    }

    #[test]
    fn unbounded_recursion_is_bounded() {
        let re = Regex::new("(?<a>x\\g<a>?)").unwrap();
        let text = "x".repeat(400);
        let ctx = MatchContext {
            text: &text,
            g_pos: None,
            allow_a: true,
        };
        let mut budget = 1_000_000;
        assert_eq!(re.find(&ctx, 0, &mut budget), Err(Exhausted));
    }

    #[test]
    fn back_reference_substitution_matches_vscode_textmate() {
        let caps = [Some((0, 6)), Some((2, 4))];
        assert!(has_back_references("^\\1$"));
        assert!(!has_back_references("^x$"));
        assert_eq!(resolve_back_references("end\\1", "ab<<>>", &caps), "end<<");
        assert_eq!(escape_regex("a.b c"), "a\\.b\\ c");
        assert_eq!(resolve_back_references("x\\9y", "ab", &caps), "xy");
    }

    #[test]
    fn find_from_and_match_at() {
        let re = Regex::new("a").unwrap();
        let ctx = MatchContext {
            text: "aXa",
            g_pos: None,
            allow_a: true,
        };
        let mut budget = 1000;
        assert_eq!(
            re.find(&ctx, 1, &mut budget).unwrap().map(|m| m.start),
            Some(2)
        );
        assert!(re.match_at(&ctx, 1, &mut budget).unwrap().is_none());
        assert!(re.match_at(&ctx, 2, &mut budget).unwrap().is_some());
    }
}
