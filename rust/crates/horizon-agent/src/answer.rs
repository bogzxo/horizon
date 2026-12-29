//! What a tool answers: text and images, short enough that a model can afford to read it.

use base64::Engine as _;
use serde::{Deserialize, Serialize};

/// The most characters of one answer, about six thousand tokens. A normal one stays far below.
pub const MOST_TEXT: usize = 24_000;

/// One part of an answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Text(String),
    /// An image as base64.
    Image { mime: String, data: String },
}

/// What a tool answers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub parts: Vec<Part>,
    /// It didn't work, and the text says why and what to do next.
    #[serde(default)]
    pub failed: bool,
}

impl Answer {
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self { parts: vec![Part::Text(cut(text.into(), MOST_TEXT))], failed: false }
    }

    #[must_use]
    pub fn error(why: impl Into<String>) -> Self {
        Self { failed: true, ..Self::text(why) }
    }

    #[must_use]
    pub fn with_image(mut self, mime: &str, bytes: &[u8]) -> Self {
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        self.parts.push(Part::Image { mime: mime.to_owned(), data });
        self
    }

    /// Its images, each with its kind.
    pub fn images(&self) -> impl Iterator<Item = (&str, Vec<u8>)> {
        self.parts.iter().filter_map(|part| match part {
            Part::Image { mime, data } => Some((mime.as_str(), base64::engine::general_purpose::STANDARD.decode(data).ok()?)),
            Part::Text(_) => None,
        })
    }

    /// All of its text.
    #[must_use]
    pub fn said(&self) -> String {
        let texts = self.parts.iter().filter_map(|part| match part {
            Part::Text(text) => Some(text.as_str()),
            Part::Image { .. } => None,
        });
        texts.collect::<Vec<_>>().join("\n")
    }
}

impl From<Result<String, String>> for Answer {
    fn from(result: Result<String, String>) -> Self {
        match result {
            Ok(text) => Self::text(text),
            Err(why) => Self::error(why),
        }
    }
}

/// `text`, or its beginning up to the end of a line, and that there was more.
fn cut(mut text: String, most: usize) -> String {
    if text.len() <= most {
        return text;
    }
    let mut end = most;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let end = text[..end].rfind('\n').unwrap_or(end);
    let left = text[end..].lines().filter(|line| !line.trim().is_empty()).count();
    text.truncate(end);
    text.push_str(&format!("\n... cut here, {left} more lines. Ask for less at once."));
    text
}

/// Lines of an answer up to a number of them.
#[derive(Debug)]
pub struct Lines {
    out: String,
    room: usize,
    more: usize,
}

impl Lines {
    #[must_use]
    pub const fn new(limit: usize) -> Self {
        Self { out: String::new(), room: limit, more: 0 }
    }

    /// A line that counts. Says whether it had room.
    pub fn push(&mut self, line: &str) -> bool {
        if self.room == 0 {
            self.more += 1;
            return false;
        }
        self.room -= 1;
        self.note(line);
        true
    }

    /// A line that doesn't count, such as a headline.
    pub fn note(&mut self, line: &str) {
        if !self.out.is_empty() {
            self.out.push('\n');
        }
        self.out.push_str(line);
    }

    #[must_use]
    pub const fn is_full(&self) -> bool {
        self.room == 0
    }

    /// The text, and with lines left out how many and what gets them.
    #[must_use]
    pub fn finish(mut self, rest: &str) -> String {
        if self.more > 0 {
            let more = self.more;
            self.note(&format!("... {more} more. {rest}"));
        }
        self.out
    }
}

/// A line of a file as an answer shows it.
#[must_use]
pub fn short(line: &str, most: usize) -> String {
    let line = line.trim();
    if line.chars().count() <= most {
        return line.to_owned();
    }
    let mut text: String = line.chars().take(most).collect();
    text.push('…');
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_answer_ends_at_a_line_and_says_so() {
        let long = "a line of words\n".repeat(4_000);
        let said = Answer::text(long).said();
        assert!(said.len() < MOST_TEXT + 100 && said.contains("a line of words\n... cut here, "));
        let short = Answer::text("a line").said();
        assert_eq!(short, "a line");
    }

    #[test]
    fn lines_that_have_no_room_are_counted() {
        let mut lines = Lines::new(2);
        lines.note("Three:");
        for name in ["one", "two", "three"] {
            lines.push(name);
        }
        assert_eq!(lines.finish("Ask with limit 3."), "Three:\none\ntwo\n... 1 more. Ask with limit 3.");
    }
}
