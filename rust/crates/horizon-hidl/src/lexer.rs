//! Tokens of HIDL source.
//!
//! Words (names and the language's own words alike) are one token kind, the parser decides which are keywords, which
//! is what lets `move.in`, `{ for: 1 }` and `tui.type(...)` read the way the C# lexer's "word" rule does.

use crate::{Error, ast::Pos};

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Tok {
    Word(String),
    Number(f64),
    Text(String),
    /// The raw text between the backticks, `{expression}` holes still in it.
    Template(String),
    Sym(&'static str),
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Token {
    pub tok: Tok,
    pub pos: Pos,
    /// Where the token ends, one past its last character.
    pub end: Pos,
}

/// A comment seen while lexing, `doc` when it is documentation (`// @doc ...`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Comment {
    pub line: u32,
    pub doc: Option<String>,
}

/// Tokens, and the comments between them when they were asked for.
pub(crate) struct Lexed {
    pub tokens: Vec<Token>,
    pub comments: Vec<Comment>,
}

/// Whether the text of a comment (slashes or stars included) is documentation, and what it says. `@doc` and
/// `@comment` mark one; the marker has to be a word of its own.
pub(crate) fn doc_of(comment: &str) -> Option<String> {
    let inside = if let Some(rest) = comment.strip_prefix("//") {
        rest
    } else if let Some(rest) = comment.strip_prefix("/*") {
        rest.strip_suffix("*/").unwrap_or(rest)
    } else {
        comment
    };
    let inside = inside.trim();
    for marker in ["@doc", "@comment"] {
        let Some(rest) = inside.strip_prefix(marker) else {
            continue;
        };
        if rest.chars().next().is_some_and(char::is_alphanumeric) {
            continue;
        }
        return Some(rest.trim().to_string());
    }
    None
}

pub(crate) const KEYWORDS: &[&str] = &[
    "let", "const", "func", "if", "else", "while", "do", "for", "in", "return", "break",
    "continue", "delete", "vec", "true", "false", "null",
];

pub(crate) fn is_keyword(word: &str) -> bool {
    KEYWORDS.contains(&word)
}

/// Splits `source` into tokens, counting lines and columns from `line` and `column` (a template hole is lexed in
/// place, so its errors point into the file).
pub(crate) fn tokenize(source: &str, line: u32, column: u32) -> Result<Vec<Token>, Error> {
    Ok(lex(source, line, column, false)?.tokens)
}

/// [`tokenize`], keeping a note of every comment.
pub(crate) fn lex(source: &str, line: u32, column: u32, comments: bool) -> Result<Lexed, Error> {
    Lexer {
        chars: source.chars().collect(),
        at: 0,
        line,
        column,
        out: Vec::new(),
        comments: Vec::new(),
        keep_comments: comments,
    }
    .run()
}

struct Lexer {
    chars: Vec<char>,
    at: usize,
    line: u32,
    column: u32,
    out: Vec<Token>,
    comments: Vec<Comment>,
    keep_comments: bool,
}

const THREE: &[&str] = &["..."];
const TWO: &[&str] = &[
    "=>", "==", "!=", "<=", ">=", "&&", "||", "??", "?.", "+=", "-=", "*=", "/=", "%=",
];
const ONE: &[&str] = &[
    "(", ")", "{", "}", "[", "]", ",", ";", ":", ".", "?", "!", "=", "<", ">", "+", "-", "*", "/",
    "%", "&", "|",
];

impl Lexer {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.at + ahead).copied()
    }

    fn step(&mut self) -> Option<char> {
        let c = self.chars.get(self.at).copied()?;
        self.at += 1;
        if c == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(c)
    }

    /// Keeps a note of the comment that started at char `from` and has been read up to here.
    fn note_comment(&mut self, from: usize, pos: Pos) {
        if self.keep_comments {
            let text: String = self.chars[from..self.at].iter().collect();
            self.comments.push(Comment {
                line: pos.line,
                doc: doc_of(&text),
            });
        }
    }

    fn here(&self) -> Pos {
        Pos {
            line: self.line,
            column: self.column,
        }
    }

    fn add(&mut self, tok: Tok, pos: Pos) {
        let end = self.here();
        self.out.push(Token { tok, pos, end });
    }

    fn run(mut self) -> Result<Lexed, Error> {
        while let Some(c) = self.peek(0) {
            let pos = self.here();
            if c.is_whitespace() {
                self.step();
            } else if c == '/' && self.peek(1) == Some('/') {
                let from = self.at;
                while self.peek(0).is_some_and(|c| c != '\n') {
                    self.step();
                }
                self.note_comment(from, pos);
            } else if c == '/' && self.peek(1) == Some('*') {
                let from = self.at;
                self.step();
                self.step();
                loop {
                    match self.step() {
                        Some('*') if self.peek(0) == Some('/') => {
                            self.step();
                            self.note_comment(from, pos);
                            break;
                        }
                        Some(_) => {}
                        None => {
                            return Err(Error::new(
                                "The comment is never closed.",
                                pos.line,
                                pos.column,
                            ));
                        }
                    }
                }
            } else if c == '"' || c == '\'' {
                let text = self.text(c, pos)?;
                self.add(Tok::Text(text), pos);
            } else if c == '$' && matches!(self.peek(1), Some('"') | Some('\'')) {
                self.step();
                let quote = self.peek(0).unwrap();
                let raw = self.interpolated(quote, pos)?;
                self.add(Tok::Template(raw), pos);
            } else if c == '`' {
                let raw = self.template(pos)?;
                self.add(Tok::Template(raw), pos);
            } else if c.is_ascii_digit()
                || (c == '.'
                    && self.peek(1).is_some_and(|d| d.is_ascii_digit())
                    && !self.after_value())
            {
                let number = self.number(pos)?;
                self.add(Tok::Number(number), pos);
            } else if c.is_alphabetic() || c == '_' {
                let mut word = String::new();
                while let Some(c) = self.peek(0) {
                    if c.is_alphanumeric() || c == '_' {
                        word.push(c);
                        self.step();
                    } else {
                        break;
                    }
                }
                self.add(Tok::Word(word), pos);
            } else {
                let sym = self.symbol().ok_or_else(|| {
                    Error::new(format!("Unexpected character '{c}'."), pos.line, pos.column)
                })?;
                self.add(Tok::Sym(sym), pos);
            }
        }
        let pos = self.here();
        self.add(Tok::Eof, pos);
        Ok(Lexed {
            tokens: self.out,
            comments: self.comments,
        })
    }

    /// Whether the token before is something a dot after it would be a member access on (`a.5` is not a number).
    fn after_value(&self) -> bool {
        match self.out.last().map(|t| &t.tok) {
            // `return .5` and `else .5` are numbers, `a.5` is not
            Some(Tok::Word(w)) => !is_keyword(w) || matches!(w.as_str(), "true" | "false" | "null"),
            Some(Tok::Sym(")" | "]")) => true,
            _ => false,
        }
    }

    fn symbol(&mut self) -> Option<&'static str> {
        // `?.5` is a `?` and the number .5, a ternary on a decimal
        if self.peek(0) == Some('?')
            && self.peek(1) == Some('.')
            && self.peek(2).is_some_and(|c| c.is_ascii_digit())
        {
            self.step();
            return Some("?");
        }
        for (group, width) in [(THREE, 3), (TWO, 2), (ONE, 1)] {
            let Some(slice) = self.chars.get(self.at..self.at + width) else {
                continue;
            };
            let candidate: String = slice.iter().collect();
            if let Some(found) = group.iter().find(|s| **s == candidate) {
                for _ in 0..width {
                    self.step();
                }
                return Some(found);
            }
        }
        None
    }

    /// Digits and at most one dot, a dot only counts when a digit follows it. No sign, hex or exponent.
    fn number(&mut self, pos: Pos) -> Result<f64, Error> {
        let mut text = String::new();
        let mut dotted = false;
        while let Some(c) = self.peek(0) {
            if c.is_ascii_digit() {
                text.push(c);
                self.step();
            } else if c == '.' && !dotted && self.peek(1).is_some_and(|d| d.is_ascii_digit()) {
                dotted = true;
                text.push(c);
                self.step();
            } else {
                break;
            }
        }
        if text.starts_with('.') {
            text.insert(0, '0');
        }
        text.parse::<f64>()
            .map_err(|_| Error::new(format!("'{text}' is not a number."), pos.line, pos.column))
    }

    /// A quoted text, `"..."` as the language has it and `'...'` which is an extension (see the crate docs).
    fn text(&mut self, quote: char, pos: Pos) -> Result<String, Error> {
        self.step();
        let mut raw = String::new();
        loop {
            match self.step() {
                Some(c) if c == quote => return Ok(unescape(&raw)),
                Some('\\') => {
                    raw.push('\\');
                    match self.step() {
                        Some(next) => raw.push(next),
                        None => break,
                    }
                }
                Some(c) => raw.push(c),
                None => break,
            }
        }
        Err(Error::new(
            format!(
                "The string starting at line {}, column {} is never closed.",
                pos.line, pos.column
            ),
            pos.line,
            pos.column,
        ))
    }

    /// The raw inside of a template, holes included. A backtick ends it unless it is inside of a `{ }` hole.
    fn template(&mut self, pos: Pos) -> Result<String, Error> {
        self.interpolated('`', pos)
    }

    /// The raw inside of a template or C#-style interpolated string (`$"..."` / `$'...'`), holes included.
    /// `delim` ends it unless it is inside a `{ }` hole.
    fn interpolated(&mut self, delim: char, pos: Pos) -> Result<String, Error> {
        self.step();
        let mut raw = String::new();
        let mut depth = 0u32;
        loop {
            match self.peek(0) {
                None => {
                    return Err(Error::new(
                        format!(
                            "The template starting at line {}, column {} is never closed.",
                            pos.line, pos.column
                        ),
                        pos.line,
                        pos.column,
                    ));
                }
                Some(c) if c == delim && depth == 0 => {
                    self.step();
                    return Ok(raw);
                }
                Some('\\') if self.peek(1).is_some() => {
                    raw.push('\\');
                    self.step();
                    raw.push(self.step().unwrap_or('\\'));
                }
                Some(c) => {
                    if c == '{' {
                        depth += 1;
                    } else if c == '}' && depth > 0 {
                        depth -= 1;
                    }
                    raw.push(c);
                    self.step();
                }
            }
        }
    }
}

/// Reads the escapes of a text: `\n \t \r \0`, `\uXXXX` (four hex digits, a surrogate pair is one character), and any
/// other character after a backslash is itself (`\" \\ \' \{`).
pub(crate) fn unescape(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c != '\\' || i + 1 >= chars.len() {
            out.push(c);
            i += 1;
            continue;
        }
        if chars[i + 1] == 'u' {
            if let Some(unit) = hex4(&chars, i + 2) {
                i += 6;
                if (0xD800..0xDC00).contains(&unit)
                    && chars.get(i) == Some(&'\\')
                    && chars.get(i + 1) == Some(&'u')
                    && let Some(low) = hex4(&chars, i + 2)
                    && (0xDC00..0xE000).contains(&low)
                {
                    let code = 0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
                    out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                    i += 6;
                } else {
                    out.push(char::from_u32(unit).unwrap_or('\u{FFFD}'));
                }
                continue;
            }
        }
        out.push(match chars[i + 1] {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0' => '\0',
            other => other,
        });
        i += 2;
    }
    out
}

fn hex4(chars: &[char], at: usize) -> Option<u32> {
    let digits = chars.get(at..at + 4)?;
    let mut value = 0;
    for d in digits {
        value = value * 16 + d.to_digit(16)?;
    }
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::{Tok, tokenize};

    #[test]
    fn dollar_interpolated_string_lexes_as_template() {
        let tokens = tokenize(r#"let s = $"Score: {score}";"#, 1, 1).expect("lexes cleanly");
        assert!(tokens.iter().any(|t| matches!(&t.tok, Tok::Template(raw) if raw == "Score: {score}")));
    }
}
