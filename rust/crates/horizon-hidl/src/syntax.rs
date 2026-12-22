//! Lenient lexing for an editor, the C# `Lexer.Tokenize(source, lenient: true)` (`Horizon.HIDL/Lexing/Lexer.cs`).
//!
//! [`lex_lenient`] never fails. The text of somebody halfway through typing is cut into tokens all the same: a
//! character the language has no use for is a [`TokenKind::Unknown`] token of its own, a text that is never closed
//! ends with its line and a template or a block comment that is never closed ends with the source. Comments and `#`
//! directive lines are tokens too, which the parser never sees and an editor colours. Together with
//! [`crate::parse_all`] (every syntax error of a text, with the length to underline) that is what highlighting and
//! diagnostics of a half-written file need.
//!
//! Where it differs from C#: [`SyntaxToken::index`] and [`SyntaxToken::length`] count bytes of the UTF-8 source, which
//! is what slicing a Rust [`str`] takes, where C# counts UTF-16 units; [`SyntaxToken::column`] counts characters, as
//! the parser's positions do. The brackets are named for what they are, [`TokenKind::OpenCurly`] is what the C#
//! lexer calls `OpenBracket` (it has always named them the other way round).

use std::ops::Range;

use crate::lexer::{doc_of, is_keyword as is_word_keyword, unescape};

/// What a [`SyntaxToken`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TokenKind {
    // Words the language keeps to itself, `func` is `Function` and `vec` is `Vector`
    Let,
    Const,
    Function,
    If,
    Else,
    While,
    Do,
    For,
    In,
    Return,
    Break,
    Continue,
    Delete,
    Vector,
    /// `true` and `false`.
    Boolean,
    Null,
    /// Any other word.
    Identifier,
    /// A number: digits with one dot at most, only `0` to `9`. The digits of other scripts are [`Self::Unknown`].
    Number,
    /// A `"` text, quotes included in the token's range, its escapes read in [`SyntaxToken::text`].
    TextLiteral,
    /// A backtick text, [`SyntaxToken::text`] is what is between the backticks as it was written.
    Template,
    /// `// ...` or `/* ... */`, [`SyntaxToken::text`] is what documentation (`@doc`) says and empty for any other.
    Comment,
    /// A line that starts with `#`, [`SyntaxToken::text`] is all of it.
    Directive,
    /// `=`
    Equals,
    /// `==`
    Equality,
    /// `!=`
    NotEquality,
    /// `!`
    Exclamation,
    /// `=>`
    Arrow,
    /// `?.`
    QuestionDot,
    /// `?`
    Question,
    /// `...`
    Spread,
    /// `+=` `-=` `*=` `/=` `%=`, [`SyntaxToken::text`] is the operator without the `=`.
    CompoundEquals,
    /// `+ - * / % < > <= >= && || & | ??`
    BinaryOperation,
    Dot,
    Comma,
    Semicolon,
    Colon,
    OpenParenthesis,
    CloseParenthesis,
    /// `{`, `OpenBracket` in C#.
    OpenCurly,
    /// `}`, `CloseBracket` in C#.
    CloseCurly,
    /// `[`, `OpenBrace` in C#.
    OpenSquare,
    /// `]`, `CloseBrace` in C#.
    CloseSquare,
    /// A character the language has no use for.
    Unknown,
    EndOfFile,
}

/// One token of lenient lexing: what it is, what it says and where in the source it is.
#[derive(Clone, Debug, PartialEq)]
pub struct SyntaxToken {
    pub kind: TokenKind,
    /// What the token says, see [`TokenKind`]: a name or a word as written, an operator, the decoded text of a text.
    pub text: String,
    /// Where it starts, in bytes from the beginning of the source.
    pub index: usize,
    /// How many bytes of source it is, quotes and all for a text.
    pub length: usize,
    /// 1-based line and column (in characters) of its first character.
    pub line: usize,
    pub column: usize,
    /// The value of a [`TokenKind::Number`], 0 for any other.
    pub number: f64,
}

impl SyntaxToken {
    /// The bytes of the source this token is.
    pub fn range(&self) -> Range<usize> {
        self.index..self.index + self.length
    }
}

/// Whether a word is one the language keeps to itself, which no variable can be called. Any word is still a key of an
/// object: `{ for: 1 }` and `move.in` are fine.
pub fn is_keyword(word: &str) -> bool {
    is_word_keyword(word)
}

fn keyword_kind(word: &str) -> TokenKind {
    match word {
        "let" => TokenKind::Let,
        "const" => TokenKind::Const,
        "func" => TokenKind::Function,
        "if" => TokenKind::If,
        "else" => TokenKind::Else,
        "while" => TokenKind::While,
        "do" => TokenKind::Do,
        "for" => TokenKind::For,
        "in" => TokenKind::In,
        "return" => TokenKind::Return,
        "break" => TokenKind::Break,
        "continue" => TokenKind::Continue,
        "delete" => TokenKind::Delete,
        "vec" => TokenKind::Vector,
        "true" | "false" => TokenKind::Boolean,
        "null" => TokenKind::Null,
        _ => TokenKind::Identifier,
    }
}

/// Cuts `source` into tokens, never failing, the last one [`TokenKind::EndOfFile`].
pub fn lex_lenient(source: &str) -> Vec<SyntaxToken> {
    let mut lexer = Lexer {
        chars: source.chars().collect(),
        offsets: source
            .char_indices()
            .map(|(at, _)| at)
            .chain(std::iter::once(source.len()))
            .collect(),
        at: 0,
        line: 1,
        column: 1,
        line_start: true,
        out: Vec::new(),
    };
    lexer.run();
    lexer.out
}

struct Lexer {
    chars: Vec<char>,
    /// The byte offset of each character, and of the end.
    offsets: Vec<usize>,
    at: usize,
    line: usize,
    column: usize,
    line_start: bool,
    out: Vec<SyntaxToken>,
}

impl Lexer {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.at + ahead).copied()
    }

    fn step(&mut self) {
        if self.chars[self.at] == '\n' {
            self.line += 1;
            self.column = 1;
            self.line_start = true;
        } else {
            self.column += 1;
        }
        self.at += 1;
    }

    fn until_line_end(&mut self) {
        while self.peek(0).is_some_and(|c| c != '\n' && c != '\r') {
            self.step();
        }
    }

    fn slice(&self, from: usize, to: usize) -> String {
        self.chars[from..to].iter().collect()
    }

    fn add(&mut self, kind: TokenKind, text: String, from: usize, line: usize, column: usize) {
        self.add_number(kind, text, from, line, column, 0.0);
    }

    fn add_number(
        &mut self,
        kind: TokenKind,
        text: String,
        from: usize,
        line: usize,
        column: usize,
        number: f64,
    ) {
        self.out.push(SyntaxToken {
            kind,
            text,
            index: self.offsets[from],
            length: self.offsets[self.at] - self.offsets[from],
            line,
            column,
            number,
        });
    }

    fn run(&mut self) {
        while let Some(current) = self.peek(0) {
            if current.is_whitespace() {
                self.step();
                continue;
            }
            let (from, line, column) = (self.at, self.line, self.column);
            let next = self.peek(1).unwrap_or('\0');
            let was_line_start = self.line_start;
            self.line_start = false;

            // A directive, a # first on its line, to the end of it
            if current == '#' && was_line_start {
                self.until_line_end();
                let text = self.slice(from, self.at);
                self.add(TokenKind::Directive, text, from, line, column);
                continue;
            }
            if current == '/' && next == '/' {
                self.until_line_end();
                self.comment(from, line, column);
                continue;
            }
            if current == '/' && next == '*' {
                self.step();
                self.step();
                while self.peek(0).is_some()
                    && !(self.peek(0) == Some('*') && self.peek(1) == Some('/'))
                {
                    self.step();
                }
                if self.peek(0).is_some() {
                    self.step();
                    self.step();
                }
                self.comment(from, line, column);
                continue;
            }
            if current == '"' {
                self.text(from, line, column);
                continue;
            }
            if current == '`' {
                self.template(from, line, column);
                continue;
            }
            if self.symbol(current, next, from, line, column) {
                continue;
            }
            // Numbers, digits with one dot at most. Only 0 to 9: the digits of other scripts are digits to
            // `char::is_numeric` and not to a number
            if current.is_ascii_digit() || (current == '.' && next.is_ascii_digit()) {
                let mut dotted = false;
                while let Some(c) = self.peek(0) {
                    let more = c.is_ascii_digit()
                        || (c == '.'
                            && !dotted
                            && self.peek(1).is_some_and(|d| d.is_ascii_digit()));
                    if !more {
                        break;
                    }
                    dotted |= c == '.';
                    self.step();
                }
                let digits = self.slice(from, self.at);
                let number = digits.parse::<f64>().unwrap_or(0.0);
                self.add_number(TokenKind::Number, digits, from, line, column, number);
                continue;
            }
            if current.is_alphabetic() || current == '_' {
                while self
                    .peek(0)
                    .is_some_and(|c| c.is_alphanumeric() || c == '_')
                {
                    self.step();
                }
                let word = self.slice(from, self.at);
                let kind = keyword_kind(&word);
                self.add(kind, word, from, line, column);
                continue;
            }
            self.step();
            let text = self.slice(from, self.at);
            self.add(TokenKind::Unknown, text, from, line, column);
        }
        let (at, line, column) = (self.at, self.line, self.column);
        self.add(TokenKind::EndOfFile, String::new(), at, line, column);
    }

    fn comment(&mut self, from: usize, line: usize, column: usize) {
        let source = self.slice(from, self.at);
        let doc = doc_of(&source).unwrap_or_default();
        self.add(TokenKind::Comment, doc, from, line, column);
    }

    /// A `"` text, with the usual escapes. Never closed, it ends with its line: halfway through typing it, what there
    /// is of it is a text as far as the colours go.
    fn text(&mut self, from: usize, line: usize, column: usize) {
        self.step();
        let inside = self.at;
        while self.peek(0).is_some_and(|c| c != '"' && c != '\n') {
            if self.peek(0) == Some('\\') && self.peek(1).is_some() {
                self.step();
            }
            self.step();
        }
        let raw = self.slice(inside, self.at);
        if self.peek(0) == Some('"') {
            self.step();
        }
        let text = if raw.contains('\\') {
            unescape(&raw)
        } else {
            raw
        };
        self.add(TokenKind::TextLiteral, text, from, line, column);
    }

    /// A backtick text, a backtick inside of a `{ }` hole doesn't end it. Never closed, it ends with the source.
    fn template(&mut self, from: usize, line: usize, column: usize) {
        self.step();
        let inside = self.at;
        let mut depth = 0;
        while let Some(c) = self.peek(0) {
            if c == '`' && depth == 0 {
                break;
            }
            if c == '\\' && self.peek(1).is_some() {
                self.step();
            } else if c == '{' {
                depth += 1;
            } else if c == '}' && depth > 0 {
                depth -= 1;
            }
            self.step();
        }
        let raw = self.slice(inside, self.at);
        if self.peek(0).is_some() {
            self.step();
        }
        self.add(TokenKind::Template, raw, from, line, column);
    }

    /// Operators and punctuation, three characters, then two, then one, so the longest wins.
    fn symbol(
        &mut self,
        current: char,
        next: char,
        from: usize,
        line: usize,
        column: usize,
    ) -> bool {
        use TokenKind::*;
        let third = self.peek(2);
        let (kind, text, width) = match (current, next) {
            ('.', '.') if third == Some('.') => (Spread, "...", 3),
            ('=', '=') => (Equality, "==", 2),
            ('=', '>') => (Arrow, "=>", 2),
            ('!', '=') => (NotEquality, "!=", 2),
            ('>', '=') => (BinaryOperation, ">=", 2),
            ('<', '=') => (BinaryOperation, "<=", 2),
            ('&', '&') => (BinaryOperation, "&&", 2),
            ('|', '|') => (BinaryOperation, "||", 2),
            ('?', '?') => (BinaryOperation, "??", 2),
            ('+', '=') => (CompoundEquals, "+", 2),
            ('-', '=') => (CompoundEquals, "-", 2),
            ('*', '=') => (CompoundEquals, "*", 2),
            ('/', '=') => (CompoundEquals, "/", 2),
            ('%', '=') => (CompoundEquals, "%", 2),
            // `?.5` is a `?` and a number, `a?.b` a member that may be null
            ('?', '.') if !third.is_some_and(|c| c.is_ascii_digit()) => (QuestionDot, "?.", 2),
            ('(', _) => (OpenParenthesis, "(", 1),
            (')', _) => (CloseParenthesis, ")", 1),
            (';', _) => (Semicolon, ";", 1),
            (':', _) => (Colon, ":", 1),
            (',', _) => (Comma, ",", 1),
            // `.5` is a number
            ('.', n) if !n.is_ascii_digit() => (Dot, ".", 1),
            ('!', _) => (Exclamation, "!", 1),
            ('?', _) => (Question, "?", 1),
            ('{', _) => (OpenCurly, "{", 1),
            ('}', _) => (CloseCurly, "}", 1),
            ('[', _) => (OpenSquare, "[", 1),
            (']', _) => (CloseSquare, "]", 1),
            ('=', _) => (Equals, "=", 1),
            ('/', _) => (BinaryOperation, "/", 1),
            ('+', _) => (BinaryOperation, "+", 1),
            ('-', _) => (BinaryOperation, "-", 1),
            ('*', _) => (BinaryOperation, "*", 1),
            ('%', _) => (BinaryOperation, "%", 1),
            ('<', _) => (BinaryOperation, "<", 1),
            ('>', _) => (BinaryOperation, ">", 1),
            ('|', _) => (BinaryOperation, "|", 1),
            ('&', _) => (BinaryOperation, "&", 1),
            _ => return false,
        };
        for _ in 0..width {
            self.step();
        }
        self.add(kind, text.to_string(), from, line, column);
        true
    }
}
