//! A strict JSON reader for the data bridge ([`crate::from_json`]).
//!
//! JSON as `System.Text.Json` reads it with its default options, which is what the C# `HidlData.FromJson` hands its
//! text to: no comments, no trailing commas, no leading `+`, no `NaN`, at most 64 levels of lists and objects, a
//! single UTF-8 byte order mark ignored. Numbers are kept as the text they were written as, so no digit is lost to a
//! float. Two things the C# reads lazily are refused here while reading, as they are the same failure there: an
//! escape that is half of a surrogate pair (the text can't be a string), and a key written twice in one object.

use std::collections::HashSet;

use crate::data::MAX_DATA_DEPTH;

#[derive(Debug)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    /// The number as written, which is valid JSON.
    Number(String),
    Text(String),
    List(Vec<Json>),
    Object(Vec<(String, Json)>),
    /// Two to four numbers written `vec(..)`. Never read from JSON, it is what a native value comes to.
    Vector(Vec<String>),
}

/// Where in the text, as a byte offset, and how many bytes to underline.
#[derive(Debug)]
pub(crate) struct JsonError {
    pub message: String,
    pub offset: usize,
    pub length: usize,
}

pub(crate) fn parse(text: &str) -> Result<Json, JsonError> {
    let skip = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let mut parser = Parser {
        text,
        bytes: text.as_bytes(),
        at: skip,
    };
    parser.space();
    let value = parser.value(0)?;
    parser.space();
    if parser.at < parser.bytes.len() {
        return Err(parser.error("Expected the end of the JSON data."));
    }
    Ok(value)
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    at: usize,
}

fn unpaired(offset: usize) -> JsonError {
    JsonError {
        message: "Invalid JSON string data: an unpaired Unicode surrogate.".to_string(),
        offset,
        length: 6,
    }
}

impl Parser<'_> {
    fn error(&self, message: &str) -> JsonError {
        self.error_at(message, self.at, 1)
    }

    fn error_at(&self, message: &str, offset: usize, length: usize) -> JsonError {
        JsonError {
            message: message.to_string(),
            offset,
            length: length.max(1),
        }
    }

    fn space(&mut self) {
        while matches!(self.bytes.get(self.at), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.at += 1;
        }
    }

    fn take(&mut self, byte: u8) -> bool {
        let found = self.bytes.get(self.at) == Some(&byte);
        if found {
            self.at += 1;
        }
        found
    }

    fn value(&mut self, depth: usize) -> Result<Json, JsonError> {
        match self.bytes.get(self.at) {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.list(depth),
            Some(b'"') => Ok(Json::Text(self.string()?)),
            Some(b't') => self.word("true", Json::Bool(true)),
            Some(b'f') => self.word("false", Json::Bool(false)),
            Some(b'n') => self.word("null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => Err(self.error("Expected a JSON value.")),
            None => Err(self.error("Expected a JSON value, the data ended.")),
        }
    }

    fn word(&mut self, word: &str, value: Json) -> Result<Json, JsonError> {
        if self.bytes[self.at..].starts_with(word.as_bytes()) {
            self.at += word.len();
            Ok(value)
        } else {
            Err(self.error("Expected a JSON value."))
        }
    }

    fn enter(&self, depth: usize) -> Result<(), JsonError> {
        if depth >= MAX_DATA_DEPTH {
            return Err(self.error(&format!(
                "JSON data exceeds the nesting limit of {MAX_DATA_DEPTH}."
            )));
        }
        Ok(())
    }

    fn object(&mut self, depth: usize) -> Result<Json, JsonError> {
        self.enter(depth)?;
        self.at += 1;
        let mut entries: Vec<(String, Json)> = Vec::new();
        let mut keys: HashSet<String> = HashSet::new();
        self.space();
        if self.take(b'}') {
            return Ok(Json::Object(entries));
        }
        loop {
            self.space();
            if self.bytes.get(self.at) != Some(&b'"') {
                return Err(self.error("Expected an object key."));
            }
            let start = self.at;
            let key = self.string()?;
            if !keys.insert(key.clone()) {
                return Err(self.error_at(
                    &format!("Duplicate object key '{key}'."),
                    start,
                    self.at - start,
                ));
            }
            self.space();
            if !self.take(b':') {
                return Err(self.error("Expected ':'."));
            }
            self.space();
            let value = self.value(depth + 1)?;
            entries.push((key, value));
            self.space();
            if self.take(b'}') {
                return Ok(Json::Object(entries));
            }
            if !self.take(b',') {
                return Err(self.error("Expected ',' or '}'."));
            }
        }
    }

    fn list(&mut self, depth: usize) -> Result<Json, JsonError> {
        self.enter(depth)?;
        self.at += 1;
        let mut items = Vec::new();
        self.space();
        if self.take(b']') {
            return Ok(Json::List(items));
        }
        loop {
            self.space();
            items.push(self.value(depth + 1)?);
            self.space();
            if self.take(b']') {
                return Ok(Json::List(items));
            }
            if !self.take(b',') {
                return Err(self.error("Expected ',' or ']'."));
            }
        }
    }

    fn digits(&mut self) -> bool {
        let from = self.at;
        while self.bytes.get(self.at).is_some_and(u8::is_ascii_digit) {
            self.at += 1;
        }
        self.at > from
    }

    /// `-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?`
    fn number(&mut self) -> Result<Json, JsonError> {
        let start = self.at;
        self.take(b'-');
        if !self.take(b'0') && !self.digits() {
            return Err(self.error_at("Invalid JSON number.", start, self.at - start + 1));
        }
        if self.take(b'.') && !self.digits() {
            return Err(self.error_at("Invalid JSON number.", start, self.at - start));
        }
        if matches!(self.bytes.get(self.at), Some(b'e' | b'E')) {
            self.at += 1;
            if !self.take(b'+') {
                self.take(b'-');
            }
            if !self.digits() {
                return Err(self.error_at("Invalid JSON number.", start, self.at - start));
            }
        }
        Ok(Json::Number(self.text[start..self.at].to_string()))
    }

    fn hex4(&self, at: usize) -> Option<u32> {
        let digits = self.bytes.get(at..at + 4)?;
        digits
            .iter()
            .try_fold(0u32, |acc, &b| Some(acc * 16 + char::from(b).to_digit(16)?))
    }

    fn string(&mut self) -> Result<String, JsonError> {
        let start = self.at;
        self.at += 1;
        let mut out = String::new();
        loop {
            let from = self.at;
            while self
                .bytes
                .get(self.at)
                .is_some_and(|&b| b != b'"' && b != b'\\' && b >= 0x20)
            {
                self.at += 1;
            }
            // Every byte stepped over is part of a UTF-8 sequence that ends before one of the ASCII stops
            out.push_str(&self.text[from..self.at]);
            match self.bytes.get(self.at) {
                Some(b'"') => {
                    self.at += 1;
                    return Ok(out);
                }
                Some(b'\\') => self.escape(&mut out, start)?,
                Some(_) => {
                    return Err(self.error("Invalid JSON string data: a control character."));
                }
                None => {
                    return Err(self.error_at(
                        "The JSON string is never closed.",
                        start,
                        self.at - start,
                    ));
                }
            }
        }
    }

    fn escape(&mut self, out: &mut String, start: usize) -> Result<(), JsonError> {
        let escape_at = self.at;
        self.at += 1;
        let Some(&escape) = self.bytes.get(self.at) else {
            return Err(self.error_at("The JSON string is never closed.", start, self.at - start));
        };
        self.at += 1;
        match escape {
            b'"' => out.push('"'),
            b'\\' => out.push('\\'),
            b'/' => out.push('/'),
            b'b' => out.push('\u{8}'),
            b'f' => out.push('\u{c}'),
            b'n' => out.push('\n'),
            b'r' => out.push('\r'),
            b't' => out.push('\t'),
            b'u' => {
                let Some(unit) = self.hex4(self.at) else {
                    return Err(self.error_at("Invalid JSON string escape.", escape_at, 2));
                };
                self.at += 4;
                let unpaired = || unpaired(escape_at);
                let scalar = match unit {
                    0xD800..=0xDBFF => {
                        let low = (self.bytes.get(self.at) == Some(&b'\\')
                            && self.bytes.get(self.at + 1) == Some(&b'u'))
                        .then(|| self.hex4(self.at + 2))
                        .flatten()
                        .filter(|low| (0xDC00..0xE000).contains(low))
                        .ok_or_else(unpaired)?;
                        self.at += 6;
                        0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00)
                    }
                    0xDC00..=0xDFFF => return Err(unpaired()),
                    other => other,
                };
                out.push(char::from_u32(scalar).ok_or_else(unpaired)?);
            }
            _ => return Err(self.error_at("Invalid JSON string escape.", escape_at, 2)),
        }
        Ok(())
    }
}
