//! A small JSON reader for grammar files and the `package.json` files that say which grammar belongs to which language.
//!
//! It reads what those files hold: objects keep their keys in file order (the first of a repeated key wins when asked
//! for), numbers are kept as `f64`, a byte order mark in front is skipped, and `\uD83D\uDE00` style surrogate pairs
//! become one character.

use crate::textmate::GrammarError;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    pub(crate) fn as_object(&self) -> Option<&[(String, JsonValue)]> {
        match self {
            JsonValue::Object(o) => Some(o),
            _ => None,
        }
    }

    pub(crate) fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            JsonValue::Array(a) => Some(a),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            JsonValue::String(s) => Some(s),
            _ => None,
        }
    }

    /// The value under `key` of an object.
    pub(crate) fn get(&self, key: &str) -> Option<&JsonValue> {
        get_field(self.as_object()?, key)
    }

    /// The strings of an array, anything else in it left out.
    pub(crate) fn strings(&self) -> Vec<String> {
        self.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }
}

pub(crate) fn get_field<'a>(obj: &'a [(String, JsonValue)], key: &str) -> Option<&'a JsonValue> {
    obj.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

pub(crate) fn get_string(obj: &[(String, JsonValue)], key: &str) -> Option<String> {
    match get_field(obj, key)? {
        JsonValue::String(s) => Some(s.clone()),
        _ => None,
    }
}

/// `true`, or a non zero number, as grammars write a flag.
pub(crate) fn get_flag(obj: &[(String, JsonValue)], key: &str) -> Option<bool> {
    match get_field(obj, key)? {
        JsonValue::Bool(b) => Some(*b),
        JsonValue::Number(n) => Some(*n != 0.0),
        _ => None,
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    src: &'a str,
    pos: usize,
    depth: usize,
}

const MAX_JSON_DEPTH: usize = 512;

pub(crate) fn parse_json_value(src: &str) -> Result<JsonValue, GrammarError> {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let mut p = JsonParser {
        bytes: src.as_bytes(),
        src,
        pos: 0,
        depth: 0,
    };
    let v = p.value()?;
    p.skip_ws();
    if p.pos < p.bytes.len() {
        return Err(p.err("unexpected text after the JSON value"));
    }
    Ok(v)
}

impl JsonParser<'_> {
    fn err(&self, message: impl Into<String>) -> GrammarError {
        GrammarError {
            message: message.into(),
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn value(&mut self) -> Result<JsonValue, GrammarError> {
        self.skip_ws();
        let Some(&b) = self.bytes.get(self.pos) else {
            return Err(self.err("unexpected EOF in JSON"));
        };
        match b {
            b'{' => self.nested(Self::object),
            b'[' => self.nested(Self::array),
            b'"' => self.string().map(JsonValue::String),
            b't' if self.src[self.pos..].starts_with("true") => {
                self.pos += 4;
                Ok(JsonValue::Bool(true))
            }
            b'f' if self.src[self.pos..].starts_with("false") => {
                self.pos += 5;
                Ok(JsonValue::Bool(false))
            }
            b'n' if self.src[self.pos..].starts_with("null") => {
                self.pos += 4;
                Ok(JsonValue::Null)
            }
            b'-' | b'0'..=b'9' => self.number(),
            _ => Err(self.err(format!("unexpected JSON byte at offset {}", self.pos))),
        }
    }

    fn nested(
        &mut self,
        f: fn(&mut Self) -> Result<JsonValue, GrammarError>,
    ) -> Result<JsonValue, GrammarError> {
        self.depth += 1;
        if self.depth > MAX_JSON_DEPTH {
            return Err(self.err("JSON nests too deeply"));
        }
        let r = f(self);
        self.depth -= 1;
        r
    }

    fn object(&mut self) -> Result<JsonValue, GrammarError> {
        self.pos += 1;
        let mut entries = Vec::new();
        loop {
            self.skip_ws();
            if self.bytes.get(self.pos) == Some(&b'}') {
                self.pos += 1;
                return Ok(JsonValue::Object(entries));
            }
            if !entries.is_empty() {
                if self.bytes.get(self.pos) != Some(&b',') {
                    return Err(self.err("expected ',' in JSON object"));
                }
                self.pos += 1;
                self.skip_ws();
            }
            let key = self.string()?;
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return Err(self.err("expected ':' in JSON object"));
            }
            self.pos += 1;
            let val = self.value()?;
            entries.push((key, val));
        }
    }

    fn array(&mut self) -> Result<JsonValue, GrammarError> {
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.bytes.get(self.pos) == Some(&b']') {
                self.pos += 1;
                return Ok(JsonValue::Array(items));
            }
            if !items.is_empty() {
                if self.bytes.get(self.pos) != Some(&b',') {
                    return Err(self.err("expected ',' in JSON array"));
                }
                self.pos += 1;
            }
            items.push(self.value()?);
        }
    }

    fn hex4(&mut self) -> Result<u32, GrammarError> {
        if self.pos + 4 > self.bytes.len() || !self.src.is_char_boundary(self.pos + 4) {
            return Err(self.err("incomplete \\u escape"));
        }
        let hex = &self.src[self.pos..self.pos + 4];
        let code = u32::from_str_radix(hex, 16).map_err(|_| self.err("invalid \\u hex"))?;
        self.pos += 4;
        Ok(code)
    }

    fn string(&mut self) -> Result<String, GrammarError> {
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(self.err("expected JSON string"));
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let Some(&esc) = self.bytes.get(self.pos) else {
                    return Err(self.err("unterminated escape"));
                };
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let mut code = self.hex4()?;
                        if (0xD800..0xDC00).contains(&code)
                            && self.src[self.pos..].starts_with("\\u")
                        {
                            let save = self.pos;
                            self.pos += 2;
                            let low = self.hex4()?;
                            if (0xDC00..0xE000).contains(&low) {
                                code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                            } else {
                                self.pos = save;
                            }
                        }
                        out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                    }
                    other => out.push(other as char),
                }
                continue;
            }
            let Some(ch) = self.src[self.pos..].chars().next() else {
                break;
            };
            out.push(ch);
            self.pos += ch.len_utf8();
        }
        Err(self.err("unterminated JSON string"))
    }

    fn number(&mut self) -> Result<JsonValue, GrammarError> {
        let start = self.pos;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E') {
                self.pos += 1;
            } else {
                break;
            }
        }
        let n: f64 = self.src[start..self.pos]
            .parse()
            .map_err(|_| self.err("invalid JSON number"))?;
        Ok(JsonValue::Number(n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_objects_arrays_and_escapes() {
        let v = parse_json_value(
            "\u{feff}{\"a\": [1, 2.5, true, null, \"x\\n\\u00e9\\uD83D\\uDE00\"], \"b\": {}}",
        )
        .unwrap();
        let a = v.get("a").and_then(JsonValue::as_array).unwrap();
        assert_eq!(a[1], JsonValue::Number(2.5));
        assert_eq!(a[4].as_str(), Some("x\n\u{e9}\u{1f600}"));
        assert!(
            v.get("b")
                .and_then(JsonValue::as_object)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse_json_value("{\"a\": }").is_err());
        assert!(parse_json_value("[1, 2").is_err());
        assert!(parse_json_value("{} x").is_err());
        assert!(parse_json_value("\"abc").is_err());
    }
}
