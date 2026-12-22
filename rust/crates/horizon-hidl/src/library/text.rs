//! The methods of a text. Positions and lengths count characters (the C# library counts UTF-16 units, the same for
//! everything outside of the supplementary planes).

use super::Args;
use crate::value::*;

pub(crate) const METHODS: &[&str] = &[
    "upper",
    "lower",
    "trim",
    "trim_start",
    "trim_end",
    "contains",
    "starts_with",
    "ends_with",
    "index_of",
    "last_index_of",
    "count_of",
    "replace",
    "split",
    "lines",
    "chars",
    "substring",
    "pad_left",
    "pad_right",
    "repeat",
    "is_digit",
    "is_letter",
    "is_upper",
    "is_lower",
    "is_space",
    "is_word",
];

/// What every character of a text is, false for an empty text.
fn all(text: &str, what: impl Fn(char) -> bool) -> V {
    V::Bool(!text.is_empty() && text.chars().all(what))
}

fn chars_before(text: &str, byte: usize) -> f64 {
    text[..byte].chars().count() as f64
}

fn strings(items: impl IntoIterator<Item = impl AsRef<str>>) -> V {
    V::list(items.into_iter().map(V::text).collect())
}

pub(super) fn call(text: &str, name: &str, args: &Args) -> Res<V> {
    match name {
        "upper" => Ok(V::text(text.to_uppercase())),
        "lower" => Ok(V::text(text.to_lowercase())),
        "trim" => Ok(V::text(text.trim())),
        "trim_start" => Ok(V::text(text.trim_start())),
        "trim_end" => Ok(V::text(text.trim_end())),
        "contains" => Ok(V::Bool(text.contains(args.text(0)?))),
        "starts_with" => Ok(V::Bool(text.starts_with(args.text(0)?))),
        "ends_with" => Ok(V::Bool(text.ends_with(args.text(0)?))),
        "index_of" => Ok(V::Num(
            text.find(args.text(0)?)
                .map_or(-1.0, |at| chars_before(text, at)),
        )),
        "last_index_of" => Ok(V::Num(
            text.rfind(args.text(0)?)
                .map_or(-1.0, |at| chars_before(text, at)),
        )),
        // How many times a piece is in it, not counting overlaps
        "count_of" => {
            let piece = args.text(0)?;
            Ok(V::Num(if piece.is_empty() {
                0.0
            } else {
                text.matches(piece).count() as f64
            }))
        }
        "replace" => {
            let from = args.text(0)?;
            if from.is_empty() {
                return Err(args.wrong("there is nothing to look for in an empty text."));
            }
            Ok(V::text(text.replace(from, args.text(1)?)))
        }
        // Split on a separator, trimming the pieces and leaving out the empty ones. "a, b" split on "," is ["a", "b"]
        "split" => {
            let separator = args.text_or(0, ",")?;
            if separator.is_empty() {
                let whole = text.trim();
                return Ok(strings(if whole.is_empty() {
                    vec![]
                } else {
                    vec![whole]
                }));
            }
            Ok(strings(
                text.split(separator)
                    .map(str::trim)
                    .filter(|piece| !piece.is_empty()),
            ))
        }
        // Every line as it is, blank ones too, \r\n or \n
        "lines" => Ok(strings(
            text.replace("\r\n", "\n").replace('\r', "\n").split('\n'),
        )),
        "chars" => Ok(strings(text.chars().map(String::from))),
        "substring" => {
            let chars: Vec<char> = text.chars().collect();
            let from = args.integer(0)?.clamp(0, chars.len() as i64) as usize;
            let to = args
                .integer_or(1, chars.len() as i64)?
                .clamp(from as i64, chars.len() as i64) as usize;
            Ok(V::text(chars[from..to].iter().collect::<String>()))
        }
        "pad_left" | "pad_right" => {
            let width = args.integer(0)?.max(0) as usize;
            let pad = args.text_or(1, " ")?.chars().next().unwrap_or(' ');
            let missing = width.saturating_sub(text.chars().count());
            let padding: String = std::iter::repeat_n(pad, missing).collect();
            Ok(V::text(if name == "pad_left" {
                format!("{padding}{text}")
            } else {
                format!("{text}{padding}")
            }))
        }
        "repeat" => Ok(V::text(text.repeat(args.integer(0)?.max(0) as usize))),
        // A letter is a to z either way, a digit 0 to 9, a word character a letter, a digit or _, the way a name in
        // code is
        "is_digit" => Ok(all(text, |c| c.is_ascii_digit())),
        "is_letter" => Ok(all(text, |c| c.is_ascii_alphabetic())),
        "is_upper" => Ok(all(text, |c| c.is_ascii_uppercase())),
        "is_lower" => Ok(all(text, |c| c.is_ascii_lowercase())),
        "is_space" => Ok(all(text, char::is_whitespace)),
        "is_word" => Ok(all(text, |c| c.is_ascii_alphanumeric() || c == '_')),
        other => Err(args.wrong(format!("a text has no '{other}'."))),
    }
}
