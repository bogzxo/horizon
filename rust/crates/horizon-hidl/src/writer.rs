//! Values as HIDL source text, which [`crate::parse`] reads back to the same value.
//!
//! Objects and lists are written one entry a line, four spaces a level, a comma after every entry. Functions inside
//! of an object or a list are left out (their scope can't be written), a function on its own is written as a stub
//! meant for reading, and a number that isn't finite is written as `null`, the source has no way to say it.

use crate::{Value, lexer::is_keyword};

const INDENT: &str = "    ";

/// Whether `name` can be written bare, as a variable or a key. HIDL has names of the letters `a` to `z`, digits and
/// `_`, so any other stands in quotes.
pub(crate) fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        // The language has no other letters in a name.
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_') && !is_keyword(name)
}

pub(crate) fn write_value(value: &Value) -> String {
    let mut out = String::new();
    append(&mut out, value, 0);
    out
}

/// A number the way it reads back: whole numbers without a point, anything else the shortest text that is the same
/// number again. Never an exponent, the lexer has none.
pub(crate) fn format_number(n: f64) -> String {
    if !n.is_finite() {
        return "null".to_string();
    }
    if n == 0.0 && n.is_sign_negative() {
        return "-0".to_string();
    }
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str(INDENT);
    }
}

pub(crate) fn append_text(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn is_function(value: &Value) -> bool {
    matches!(value, Value::Function(_))
}

/// How deep values are written; deeper than that is written as `null`, on a stack this is not meant to run off of.
const MAX_WRITE_DEPTH: usize = 4_096;

fn append(out: &mut String, value: &Value, depth: usize) {
    if depth > MAX_WRITE_DEPTH {
        out.push_str("null");
        return;
    }
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&format_number(*n)),
        Value::Measure(n, _) if !n.is_finite() => out.push_str("null"),
        Value::Measure(n, unit) => {
            out.push_str(&format_number(*n));
            out.push_str(unit.ending());
        }
        Value::String(s) => append_text(out, s),
        Value::Vector(v) => {
            out.push('(');
            for (i, n) in v.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&format_number(f64::from(*n)));
            }
            out.push(')');
        }
        Value::Array(items) => {
            let items: Vec<&Value> = items.iter().filter(|i| !is_function(i)).collect();
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            for item in items {
                indent(out, depth + 1);
                append(out, item, depth + 1);
                out.push_str(",\n");
            }
            indent(out, depth);
            out.push(']');
        }
        Value::Object(entries) => {
            let entries: Vec<&(String, Value)> =
                entries.iter().filter(|(_, v)| !is_function(v)).collect();
            if entries.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            for (key, item) in entries {
                indent(out, depth + 1);
                if is_identifier(key) {
                    out.push_str(key);
                } else {
                    append_text(out, key);
                }
                out.push_str(": ");
                append(out, item, depth + 1);
                out.push_str(",\n");
            }
            indent(out, depth);
            out.push('}');
        }
        Value::Function(f) => {
            out.push_str("func");
            if let Some(name) = &f.name {
                out.push(' ');
                out.push_str(name);
            }
            out.push('(');
            out.push_str(&f.params.join(", "));
            out.push_str(") { /*...*/ }");
        }
    }
}
