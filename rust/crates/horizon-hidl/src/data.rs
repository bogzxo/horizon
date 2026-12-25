//! Engine data kept as one HIDL literal declaration, the C# `HidlData` (`Horizon/HidlData.cs`).
//!
//! `let save = { ... };` and nothing else: no calculations, no names, no calls, no directives, no duplicate keys,
//! double-quoted texts only and nothing nested more than 64 levels. [`read_data`] says where the first thing wrong is,
//! with the length of the token to underline. [`write_data`] writes such a declaration, refusing what cannot be read
//! back.
//!
//! The JSON bridge keeps every digit of a number, which a [`Value::Number`] (an `f64`) cannot: [`from_json`] writes
//! JSON as a declaration with each number as the text it was written as (an exponent written out in full, at most
//! 4096 places either way), and [`to_json`] reads a declaration as compact JSON, a vector as a list of numbers and
//! `.5` or `007` as the JSON spellings `0.5` and `7`. The `_bytes` variants take UTF-8 as bytes and say where it
//! stops being UTF-8.
//!
//! Where it differs from C#: text is a Rust [`String`], valid UTF-8 always, so a lone surrogate can only arrive as an
//! escape in the source (`"\udc00"`), which is refused as C# refuses it. [`to_json`] writes a text with the escapes
//! JSON needs and nothing more (`System.Text.Json` also writes every character past ASCII, and `<`, `>`, `&`, `'` and
//! `+`, as `\uXXXX`), the JSON is the same data spelled shorter. The JSON reader is this crate's own, as a native
//! and `wasm32` build takes no dependency for a grammar this small.

use std::fmt;

use std::collections::HashSet;

use crate::{
    Value,
    document::HidlDocument,
    document::Item,
    interop::{FromHidl, ToHidl},
    json::{Json, JsonError},
    lexer::{Tok, Token, lex},
    writer::{append_text, is_identifier},
};

/// How many levels of lists and objects data may nest.
pub const MAX_DATA_DEPTH: usize = 64;

/// Data that isn't a single literal declaration, or can't be one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataError {
    pub message: String,
    /// 1-based, 0 when the error is about the name or the value and not a place in the text.
    pub line: usize,
    pub column: usize,
    /// How many characters to underline, at least 1.
    pub length: usize,
}

impl fmt::Display for DataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DataError {}

impl DataError {
    fn plain(message: impl Into<String>) -> Self {
        DataError {
            message: message.into(),
            line: 0,
            column: 0,
            length: 1,
        }
    }
}

/// Reads `let name = literal;` from `text`.
pub fn read_data(name: &str, text: &str) -> Result<Value, DataError> {
    Ok(read(name, text, false)?.value())
}

/// [`read_data`] for UTF-8 as bytes, the error says where the bytes stop being UTF-8.
pub fn read_data_bytes(name: &str, bytes: &[u8]) -> Result<Value, DataError> {
    read_data(name, utf8(bytes)?)
}

/// Writes JSON as `let name = ...;`, every number as the digits it was written with.
///
/// Objects and lists are written one entry a line, four spaces a level, a comma after each; a key that is not a name
/// is quoted. `{"a":1}` and `{"\u0061":1,"a":2}` differ: a key written twice, however it is spelled, is refused.
pub fn from_json(name: &str, json: &str) -> Result<String, DataError> {
    from_json_in(name, json, Layout::Expanded)
}

/// [`from_json`] in the compact layout the engine saves its levels, prefabs and profiles in (the C# `compact: true`):
/// a list of up to four numbers on one line (`[1, 2, 3]`), and an object of values and such lists on one line where it
/// is an item of a list (`{ x: 1, y: [2, 3] }`). Everything else as [`from_json`] has it.
pub fn from_json_compact(name: &str, json: &str) -> Result<String, DataError> {
    from_json_in(name, json, Layout::Compact)
}

/// The literal of a JSON value alone, with no declaration round it: `{"a":1}` is `{\n    a: 1,\n}`. What a source
/// editor puts in the place of the value it replaces.
pub fn from_json_literal(json: &str) -> Result<String, DataError> {
    let declared = from_json("value", json)?;
    Ok(declared["let value = ".len()..declared.len() - 2].to_string())
}

fn from_json_in(name: &str, json: &str, layout: Layout) -> Result<String, DataError> {
    if !is_identifier(name) {
        return Err(DataError::plain("A HIDL variable name is required."));
    }
    let parsed = crate::json::parse(json).map_err(|e| json_error(json, e))?;
    declaration(name, &parsed, layout)
}

/// [`from_json`] for UTF-8 as bytes.
pub fn from_json_bytes(name: &str, bytes: &[u8]) -> Result<String, DataError> {
    from_json(name, utf8(bytes)?)
}

/// Reads `let name = literal;` as compact JSON, keeping the digits of every number.
pub fn to_json(name: &str, text: &str) -> Result<String, DataError> {
    let node = read(name, text, true)?;
    let mut out = String::with_capacity(text.len().clamp(256, 256 * 1024));
    node.write_json(&mut out);
    Ok(out)
}

/// [`to_json`] for UTF-8 as bytes.
pub fn to_json_bytes(name: &str, bytes: &[u8]) -> Result<String, DataError> {
    to_json(name, utf8(bytes)?)
}

fn read(name: &str, text: &str, preserve: bool) -> Result<Node, DataError> {
    if !is_identifier(name) {
        return Err(DataError::plain("A HIDL variable name is required."));
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lexed = lex(text, 1, 1, false).map_err(|e| DataError {
        message: e.message,
        line: e.line,
        column: e.column,
        length: crate::source_map::token_length(text, e.line, e.column),
    })?;
    let chars: Vec<char> = text.chars().collect();
    let mut starts = vec![0];
    starts.extend(
        chars
            .iter()
            .enumerate()
            .filter(|(_, c)| **c == '\n')
            .map(|(i, _)| i + 1),
    );
    let mut reader = Reader {
        chars,
        starts,
        tokens: lexed.tokens,
        index: 0,
        preserve,
    };
    reader.read(name)
}

fn utf8(bytes: &[u8]) -> Result<&str, DataError> {
    std::str::from_utf8(bytes).map_err(|e| {
        let valid = std::str::from_utf8(&bytes[..e.valid_up_to()]).unwrap_or("");
        let (line, column) = position(valid, valid.len());
        let length = e.error_len().unwrap_or(1);
        DataError {
            message: format!("The data is not valid UTF-8. Line {line}, column {column}."),
            line,
            column,
            length,
        }
    })
}

/// 1-based line and column, in characters, of the byte `offset` of `text`.
pub(crate) fn position(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .map_or(0, |last| last.chars().count())
        + 1;
    (line, column)
}

fn json_error(json: &str, error: JsonError) -> DataError {
    let text = json.strip_prefix('\u{feff}').unwrap_or(json);
    let offset = error.offset - (json.len() - text.len());
    let (line, column) = position(text, offset);
    let end = (offset + error.length).min(text.len());
    let length = text
        .get(offset..end)
        .map_or(error.length, |s| s.chars().count());
    DataError {
        message: format!(
            "Invalid JSON data. {} Line {line}, column {column}.",
            error.message
        ),
        line,
        column,
        length: length.max(1),
    }
}

/// Writes `let name = value;` for data: numbers that are finite, texts, booleans, null, vectors, lists and objects
/// nested no more than 64 levels. Functions and anything else are refused.
pub fn write_data(name: &str, value: &Value) -> Result<String, DataError> {
    if !is_identifier(name) {
        return Err(DataError::plain("A HIDL variable name is required."));
    }
    validate(value, 0)?;
    HidlDocument::new()
        .declare(name, Item::Value(value.clone()), None)
        .write()
        .map_err(|e| DataError::plain(e.message))
}

fn validate(value: &Value, depth: usize) -> Result<(), DataError> {
    let wrong = || DataError::plain("Expected finite HIDL literal data within the nesting limit.");
    match value {
        Value::Null | Value::Bool(_) | Value::String(_) => Ok(()),
        Value::Number(n) if n.is_finite() => Ok(()),
        Value::Vector(v) if (2..=4).contains(&v.len()) && v.iter().all(|c| c.is_finite()) => Ok(()),
        Value::Object(entries) if depth < MAX_DATA_DEPTH => entries
            .iter()
            .try_for_each(|(_, item)| validate(item, depth + 1)),
        Value::Array(items) if depth < MAX_DATA_DEPTH => {
            items.iter().try_for_each(|item| validate(item, depth + 1))
        }
        _ => Err(wrong()),
    }
}

/// What a declaration holds: numbers as the digits written, which a native read turns into numbers and a JSON read
/// keeps.
enum Node {
    Null,
    Bool(bool),
    Number(Number),
    Text(String),
    List(Vec<Node>),
    Object(Vec<(String, Node)>),
    Vector(Vec<Number>),
}

struct Number {
    /// Valid JSON: no sign unless negative, no leading zeros, a digit before any point.
    text: String,
    value: f64,
}

impl Node {
    fn value(self) -> Value {
        match self {
            Node::Null => Value::Null,
            Node::Bool(b) => Value::Bool(b),
            Node::Number(n) => Value::Number(n.value),
            Node::Text(t) => Value::String(t),
            Node::List(items) => Value::Array(items.into_iter().map(Node::value).collect()),
            Node::Object(entries) => Value::Object(
                entries
                    .into_iter()
                    .map(|(key, item)| (key, item.value()))
                    .collect(),
            ),
            Node::Vector(parts) => Value::Vector(parts.iter().map(|n| n.value as f32).collect()),
        }
    }

    fn write_json(&self, out: &mut String) {
        match self {
            Node::Null => out.push_str("null"),
            Node::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Node::Number(n) => out.push_str(&n.text),
            Node::Text(t) => json_text(out, t),
            Node::List(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write_json(out);
                }
                out.push(']');
            }
            Node::Object(entries) => {
                out.push('{');
                for (i, (key, item)) in entries.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    json_text(out, key);
                    out.push(':');
                    item.write_json(out);
                }
                out.push('}');
            }
            Node::Vector(parts) => {
                out.push('[');
                for (i, part) in parts.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&part.text);
                }
                out.push(']');
            }
        }
    }
}

/// A JSON string: `"` and `\` and the control characters escaped, everything else as it is.
fn json_text(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

struct Reader {
    chars: Vec<char>,
    /// Where each line starts in `chars`.
    starts: Vec<usize>,
    tokens: Vec<Token>,
    index: usize,
    /// Keep every number as written, past the range of the runtime's numbers.
    preserve: bool,
}

impl Reader {
    fn peek(&self) -> &Token {
        &self.tokens[self.index.min(self.tokens.len() - 1)]
    }

    /// The offset in `chars` of a position of a token, `end` being one past a token's last character.
    fn offset(&self, line: u32, column: u32) -> usize {
        let start = self
            .starts
            .get(line as usize - 1)
            .copied()
            .unwrap_or(self.chars.len());
        (start + column as usize - 1).min(self.chars.len())
    }

    fn error(&self, token: &Token, message: &str) -> DataError {
        let (line, column) = (token.pos.line as usize, token.pos.column as usize);
        let length = if token.end.line == token.pos.line && token.end.column > token.pos.column {
            (token.end.column - token.pos.column) as usize
        } else {
            let from = self.offset(token.pos.line, token.pos.column);
            self.chars[from..]
                .iter()
                .take_while(|c| !c.is_whitespace())
                .count()
        };
        DataError {
            message: format!("{message} Line {line}, column {column}."),
            line,
            column,
            length: length.max(1),
        }
    }

    fn is_sym(&self, sym: &str) -> bool {
        matches!(&self.peek().tok, Tok::Sym(s) if *s == sym)
    }

    fn take_sym(&mut self, sym: &str) -> bool {
        let found = self.is_sym(sym);
        if found {
            self.index += 1;
        }
        found
    }

    fn require_sym(&mut self, sym: &str) -> Result<(), DataError> {
        if self.take_sym(sym) {
            return Ok(());
        }
        Err(self.error(&self.peek().clone(), &format!("Expected '{sym}'.")))
    }

    fn require_word(&mut self, what: &str) -> Result<String, DataError> {
        match self.peek().tok.clone() {
            Tok::Word(w) => {
                self.index += 1;
                Ok(w)
            }
            _ => Err(self.error(&self.peek().clone(), &format!("Expected {what}."))),
        }
    }

    fn read(&mut self, name: &str) -> Result<Node, DataError> {
        let keyword = self.peek().clone();
        if self.require_word("let")? != "let" {
            return Err(self.error(&keyword, "Expected let."));
        }
        let variable = self.peek().clone();
        let found = self.require_word("an identifier")?;
        if found != name {
            return Err(self.error(&variable, &format!("Expected the declaration '{name}'.")));
        }
        self.require_sym("=")?;
        let value = self.value(0)?;
        self.require_sym(";")?;
        if self.peek().tok != Tok::Eof {
            return Err(self.error(&self.peek().clone(), "Expected the end of the file."));
        }
        Ok(value)
    }

    fn value(&mut self, depth: usize) -> Result<Node, DataError> {
        let token = self.peek().clone();
        match &token.tok {
            Tok::Sym("{") if depth < MAX_DATA_DEPTH => self.object(depth),
            Tok::Sym("[") if depth < MAX_DATA_DEPTH => self.list(depth),
            Tok::Sym("{" | "[") => Err(self.error(
                &token,
                &format!("HIDL data exceeds the nesting limit of {MAX_DATA_DEPTH}."),
            )),
            Tok::Text(_) => {
                self.index += 1;
                Ok(Node::Text(self.text(&token)?))
            }
            Tok::Word(w) if w == "true" || w == "false" => {
                self.index += 1;
                Ok(Node::Bool(w == "true"))
            }
            Tok::Word(w) if w == "null" => {
                self.index += 1;
                Ok(Node::Null)
            }
            Tok::Word(w) if w == "vec" => {
                self.index += 1;
                self.vector()
            }
            Tok::Sym("(") => self.vector(),
            Tok::Number(_) | Tok::Sym("-") => Ok(Node::Number(self.number()?)),
            _ => Err(self.error(&token, "Expected a HIDL literal.")),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Node, DataError> {
        self.require_sym("{")?;
        let mut entries: Vec<(String, Node)> = Vec::new();
        let mut keys: HashSet<String> = HashSet::new();
        while !self.take_sym("}") {
            let token = self.peek().clone();
            self.index += 1;
            let key = match &token.tok {
                Tok::Text(_) => self.text(&token)?,
                Tok::Word(w) => w.clone(),
                _ => return Err(self.error(&token, "Expected an object key.")),
            };
            if !keys.insert(key.clone()) {
                return Err(self.error(&token, &format!("Duplicate object key '{key}'.")));
            }
            self.require_sym(":")?;
            let value = self.value(depth + 1)?;
            entries.push((key, value));
            if self.take_sym("}") {
                break;
            }
            self.require_sym(",")?;
        }
        Ok(Node::Object(entries))
    }

    fn list(&mut self, depth: usize) -> Result<Node, DataError> {
        self.require_sym("[")?;
        let mut items = Vec::new();
        while !self.take_sym("]") {
            items.push(self.value(depth + 1)?);
            if self.take_sym("]") {
                break;
            }
            self.require_sym(",")?;
        }
        Ok(Node::List(items))
    }

    fn vector(&mut self) -> Result<Node, DataError> {
        let vec = self.peek().clone();
        // `(3)` is no vector, `vec(3)` is.
        let named = self.index > 0
            && matches!(&self.tokens[self.index - 1].tok, Tok::Word(w) if w == "vec");
        self.require_sym("(")?;
        let mut parts = vec![self.number()?];
        while self.take_sym(",") && !self.is_sym(")") {
            if parts.len() == 4 {
                return Err(self.error(&vec, "A vector requires one to four numeric components."));
            }
            parts.push(self.number()?);
        }
        self.require_sym(")")?;
        // A single component is the native spelling for a square two-dimensional vector
        if parts.len() == 1 && !named {
            return Err(self.error(&vec, "Expected a HIDL literal."));
        }
        if parts.len() == 1 {
            parts.push(Number {
                text: parts[0].text.clone(),
                value: parts[0].value,
            });
        }
        Ok(Node::Vector(parts))
    }

    fn number(&mut self) -> Result<Number, DataError> {
        let negative = self.take_sym("-");
        let token = self.peek().clone();
        let Tok::Number(n) = token.tok else {
            return Err(self.error(&token, "Expected a number."));
        };
        self.index += 1;
        if !self.preserve {
            // The range of the C# runtime's numbers: finite, and not so small that a number written with digits is zero
            let single = n as f32;
            if !n.is_finite() || !single.is_finite() || (n != 0.0 && single == 0.0) {
                return Err(self.error(&token, "Number is outside the finite HIDL runtime range."));
            }
        }
        // HIDL accepts .5 and redundant leading zeroes, JSON does not
        let from = self.offset(token.pos.line, token.pos.column);
        let to = self.offset(token.end.line, token.end.column);
        let written: String = self.chars[from..to].iter().collect();
        let mut digits = written.as_str();
        while digits.len() > 1
            && digits.starts_with('0')
            && digits[1..].starts_with(|c: char| c.is_ascii_digit())
        {
            digits = &digits[1..];
        }
        let zero = if digits.starts_with('.') { "0" } else { "" };
        let text = format!("{}{zero}{digits}", if negative { "-" } else { "" });
        Ok(Number {
            text,
            value: if negative { -n } else { n },
        })
    }

    /// The text of a token, its escapes checked as the source wrote them: only `\" \\ \n \t \r \0` and `\u` with
    /// four hex digits, and a surrogate only as half of a pair.
    fn text(&self, token: &Token) -> Result<String, DataError> {
        let Tok::Text(decoded) = &token.tok else {
            return Err(self.error(token, "Expected a text."));
        };
        let from = self.offset(token.pos.line, token.pos.column);
        if self.chars.get(from) != Some(&'"') {
            return Err(self.error(token, "A text is written in double quotes."));
        }
        let to = self.offset(token.end.line, token.end.column);
        let chars = &self.chars[from + 1..to.saturating_sub(1).max(from + 1)];
        let mut i = 0;
        while i < chars.len() {
            if chars[i] != '\\' {
                i += 1;
                continue;
            }
            i += 1;
            let Some(&escape) = chars.get(i) else {
                return Err(self.error(token, "Incomplete string escape."));
            };
            if matches!(escape, '"' | '\\' | 'n' | 't' | 'r' | '0') {
                i += 1;
                continue;
            }
            let unit = (escape == 'u')
                .then(|| hex4(chars, i + 1))
                .flatten()
                .ok_or_else(|| self.error(token, "Invalid string escape."))?;
            i += 5;
            let paired = (0xD800..0xDC00).contains(&unit)
                && chars.get(i) == Some(&'\\')
                && chars.get(i + 1) == Some(&'u')
                && hex4(chars, i + 2).is_some_and(|low| (0xDC00..0xE000).contains(&low));
            if paired {
                i += 6;
            } else if (0xD800..0xE000).contains(&unit) {
                return Err(self.error(token, "HIDL data contains an unpaired Unicode surrogate."));
            }
        }
        Ok(decoded.clone())
    }
}

/// How [`from_json`] and [`serialize`] lay a declaration out.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// One entry a line, however short.
    Expanded,
    /// Up to four numbers in a list on one line, and an object of nothing but values and such lists on one line
    /// where it is an item of a list.
    Compact,
}

fn indent(out: &mut String, depth: usize) {
    out.push('\n');
    out.extend(std::iter::repeat_n(' ', depth * 4));
}

/// Up to four numbers, which is a place or a colour and reads better on a line.
fn short_numbers(value: &Json) -> bool {
    match value {
        Json::List(items) => items.len() <= 4 && items.iter().all(|i| matches!(i, Json::Number(_))),
        _ => false,
    }
}

/// An object that has no object and no list but short ones of numbers in it.
fn flat(value: &Json) -> bool {
    match value {
        Json::Object(entries) => entries.iter().all(|(_, item)| match item {
            Json::Object(_) => false,
            Json::List(_) => short_numbers(item),
            _ => true,
        }),
        _ => false,
    }
}

/// JSON written as HIDL: see [`from_json`].
fn write_json(
    out: &mut String,
    value: &Json,
    depth: usize,
    layout: Layout,
    inline: bool,
) -> Result<(), DataError> {
    let compact = layout == Layout::Compact;
    match value {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Number(n) => append_decimal(out, n)?,
        Json::Text(t) => append_text(out, t),
        Json::Vector(parts) => {
            out.push('(');
            out.push_str(&parts.join(", "));
            out.push(')');
        }
        Json::List(items) if compact && short_numbers(value) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_json(out, item, depth + 1, layout, false)?;
            }
            out.push(']');
        }
        Json::List(items) => {
            out.push('[');
            for item in items {
                indent(out, depth + 1);
                write_json(out, item, depth + 1, layout, compact && flat(item))?;
                out.push(',');
            }
            if !items.is_empty() {
                indent(out, depth);
            }
            out.push(']');
        }
        Json::Object(entries) => {
            out.push('{');
            for (at, (key, item)) in entries.iter().enumerate() {
                if inline {
                    out.push_str(if at == 0 { " " } else { ", " });
                } else {
                    indent(out, depth + 1);
                }
                if is_identifier(key) {
                    out.push_str(key);
                } else {
                    append_text(out, key);
                }
                out.push_str(": ");
                write_json(out, item, depth + 1, layout, false)?;
                if !inline {
                    out.push(',');
                }
            }
            if inline && !entries.is_empty() {
                out.push(' ');
            } else if !entries.is_empty() {
                indent(out, depth);
            }
            out.push('}');
        }
    }
    Ok(())
}

fn declaration(name: &str, value: &Json, layout: Layout) -> Result<String, DataError> {
    let mut out = format!("let {name} = ");
    write_json(&mut out, value, 0, layout, false)?;
    out.push_str(";\n");
    Ok(out)
}

/// A native value as the tree the layouts write. A number is the shortest text that reads back as the same number,
/// and signed zero keeps its sign.
fn json_of(value: &Value, depth: usize) -> Result<Json, DataError> {
    let wrong = || DataError::plain("Expected finite HIDL literal data within the nesting limit.");
    Ok(match value {
        Value::Null => Json::Null,
        Value::Bool(b) => Json::Bool(*b),
        Value::String(s) => Json::Text(s.clone()),
        Value::Number(n) if n.is_finite() => Json::Number(number_text(*n)),
        Value::Vector(v) if (2..=4).contains(&v.len()) && v.iter().all(|c| c.is_finite()) => {
            Json::Vector(v.iter().map(|c| number_text(f64::from(*c))).collect())
        }
        Value::Array(items) if depth < MAX_DATA_DEPTH => Json::List(
            items
                .iter()
                .map(|item| json_of(item, depth + 1))
                .collect::<Result<_, _>>()?,
        ),
        Value::Object(entries) if depth < MAX_DATA_DEPTH => {
            let mut keys = HashSet::new();
            let mut written = Vec::with_capacity(entries.len());
            for (key, item) in entries {
                if !keys.insert(key.as_str()) {
                    return Err(DataError::plain(format!("Duplicate object key '{key}'.")));
                }
                written.push((key.clone(), json_of(item, depth + 1)?));
            }
            Json::Object(written)
        }
        _ => return Err(wrong()),
    })
}

fn number_text(n: f64) -> String {
    if n == 0.0 && n.is_sign_negative() {
        "-0".to_string()
    } else {
        crate::writer::format_number(n)
    }
}

/// Writes `value` as `let name = ...;` the way [`from_json`] lays JSON out, or the way [`from_json_compact`] does:
/// the C# `HidlData.Serialize` over what the type says it is ([`ToHidl`]).
///
/// What differs from [`write_data`] is the layout, which is what a level or a profile saved by the engine looks like
/// (and what an edit of one is compared with): never a comment, one entry a line, trailing commas, and with
/// `compact` up to four numbers on a line. A vector stays `vec(..)`. A [`ToHidl`] that has nothing to write, a
/// number that is not finite, a function, a key written twice or nesting deeper than 64 levels are errors.
pub fn serialize<T: ToHidl + ?Sized>(
    name: &str,
    value: &T,
    compact: bool,
) -> Result<String, DataError> {
    if !is_identifier(name) {
        return Err(DataError::plain("A HIDL variable name is required."));
    }
    let value = value
        .to_hidl()
        .ok_or_else(|| DataError::plain("Expected HIDL data to write, there is nothing."))?;
    declaration(
        name,
        &json_of(&value, 0)?,
        if compact {
            Layout::Compact
        } else {
            Layout::Expanded
        },
    )
}

/// Reads `let name = literal;` into a type ([`FromHidl`]): the C# `ToJsonUtf8` and a deserialize. The numbers are not
/// limited to what a C# `float` holds (as JSON is not), a `vec(..)` stays a vector, as [`ToHidl`] writes one.
/// An error says where the declaration is wrong, or (no place) that it is not a `T`.
pub fn deserialize<T: FromHidl>(name: &str, text: &str) -> Result<T, DataError> {
    let value = read(name, text, true)?.value();
    T::from_hidl(&value).ok_or_else(|| {
        DataError::plain(format!(
            "Expected {}.",
            std::any::type_name::<T>()
                .rsplit("::")
                .next()
                .unwrap_or("data")
        ))
    })
}

/// [`deserialize`] for UTF-8 as bytes.
pub fn deserialize_bytes<T: FromHidl>(name: &str, bytes: &[u8]) -> Result<T, DataError> {
    deserialize(name, utf8(bytes)?)
}

/// How far an exponent is written out, either way, as HIDL has no exponent notation.
const MAX_EXPANDED_EXPONENT: i64 = 4096;

/// A JSON number as a HIDL one: the same digits, an exponent moved into them.
fn append_decimal(out: &mut String, number: &str) -> Result<(), DataError> {
    let Some(at) = number.find(['e', 'E']) else {
        out.push_str(number);
        return Ok(());
    };
    let exponent = number[at + 1..]
        .parse::<i64>()
        .ok()
        .filter(|e| (-MAX_EXPANDED_EXPONENT..=MAX_EXPANDED_EXPONENT).contains(e))
        .ok_or_else(|| {
            DataError::plain("The JSON number exponent is outside the HIDL data expansion limit.")
        })?;
    let mut digits = &number[..at];
    let negative = digits.starts_with('-');
    if negative {
        digits = &digits[1..];
    }
    let whole = digits.find('.').unwrap_or(digits.len());
    let mantissa: String = digits.chars().filter(|c| *c != '.').collect();
    let zeros = mantissa
        .bytes()
        .take(mantissa.len() - 1)
        .take_while(|b| *b == b'0')
        .count();
    let significant = &mantissa[zeros..];
    let point = whole as i64 + exponent - zeros as i64;

    if negative {
        out.push('-');
    }
    if significant == "0" {
        out.push('0');
    } else if point <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-point) as usize));
        out.push_str(significant);
    } else if point as usize >= significant.len() {
        out.push_str(significant);
        out.extend(std::iter::repeat_n('0', point as usize - significant.len()));
    } else {
        out.push_str(&significant[..point as usize]);
        out.push('.');
        out.push_str(&significant[point as usize..]);
    }
    Ok(())
}

fn hex4(chars: &[char], at: usize) -> Option<u32> {
    let digits = chars.get(at..at + 4)?;
    digits
        .iter()
        .try_fold(0u32, |acc, c| Some(acc * 16 + c.to_digit(16)?))
}
