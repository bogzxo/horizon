//! Characters that aren't what they seem to be. Nobody sees them, or they look like a letter or a sign that code is made
//! of. They come in with text that is copied from a page or a chat, and a compiler only says that it can't read the line.

use std::ops::Range;

use unicode_script::{Script, UnicodeScript};
use unicode_security::GeneralSecurityProfile;
use unicode_security::general_security_profile::IdentifierType;

use crate::{Language, SyntaxKind, SyntaxSpan};

/// How many characters of a word are looked at to each side.
const WORD: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unusual {
    /// Nothing of it is drawn.
    Invisible,
    /// It is invisible as well and changes the order in which the characters around it are drawn, so the code that is
    /// seen isn't the code that runs.
    Bidirectional,
    /// It looks like this character.
    Ambiguous(char),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnusualCharacter {
    /// The byte in the line that it begins at.
    pub start: usize,
    pub character: char,
    pub unusual: Unusual,
}

impl UnusualCharacter {
    #[must_use]
    pub const fn end(&self) -> usize {
        self.start + self.character.len_utf8()
    }

    /// What to write in its place, if it isn't to be removed.
    #[must_use]
    pub const fn replacement(&self) -> Option<char> {
        match self.unusual {
            Unusual::Ambiguous(like) => Some(like),
            Unusual::Invisible | Unusual::Bidirectional => None,
        }
    }
}

/// The unusual characters in a piece of a line. `spans` are the colours of the whole line. Without any, only what is
/// invisible counts, since nobody knows whether the line is code.
#[must_use]
pub fn unusual_characters(line: &str, piece: Range<usize>, spans: &[SyntaxSpan], language: Language) -> Vec<UnusualCharacter> {
    let Some(text) = line.get(piece.clone()) else {
        return Vec::new();
    };
    // Nearly every line of code has none, and this is quicker than one character after the other.
    if text.bytes().all(|byte| matches!(byte, b' '..=b'~' | b'\t')) {
        return Vec::new();
    }
    let characters = text.char_indices().map(|(at, character)| (piece.start + at, character));
    characters
        .filter_map(|(start, character)| {
            if matches!(character, ' '..='~') {
                return None;
            }
            let unusual = if matches!(character, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
                Unusual::Bidirectional
            } else if is_invisible(character) {
                if belongs_to(character, line[..start].chars().next_back()) {
                    return None;
                }
                Unusual::Invisible
            } else {
                Unusual::Ambiguous(looks_like(line, start, character, spans, language)?)
            };
            Some(UnusualCharacter { start, character, unusual })
        })
        .collect()
}

fn is_invisible(character: char) -> bool {
    character != '\t'
        && (character.is_control()
            || matches!(character, '\u{2028}' | '\u{2029}' | '\u{206a}'..='\u{206f}')
            || character.identifier_type() == Some(IdentifierType::Default_Ignorable))
}

/// Whether an invisible character does something to the one before it. Some scripts can't be written without them, and many
/// faces are several characters that are joined.
fn belongs_to(character: char, before: Option<char>) -> bool {
    let joins = matches!(
        character,
        '\u{34f}' | '\u{61c}' | '\u{180b}'..='\u{180f}' | '\u{200c}'..='\u{200f}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0020}'..='\u{e01ef}'
    );
    // The digits are for the keys of a telephone, which are a digit and two more characters.
    joins && before.is_some_and(|before| !before.is_ascii() || matches!(before, '0'..='9' | '#' | '*'))
}

fn looks_like(line: &str, start: usize, character: char, spans: &[SyntaxSpan], language: Language) -> Option<char> {
    if character.is_ascii() || spans.is_empty() {
        return None;
    }
    if character.is_alphanumeric() {
        let wide = matches!(character, '\u{ff01}'..='\u{ff5e}');
        let script = character.script();
        // Formulas are written with the small Greek letters, such as α_max. The o is the one that nobody can tell apart.
        let of_formulas = script == Script::Greek && character.is_lowercase() && character != 'ο';
        if !wide && script == Script::Latin || of_formulas || language == Language::Markdown {
            return None;
        }
        let like = twin_of(character).filter(char::is_ascii_alphanumeric)?;
        // A word in another alphabet is a word. It is a mistake or a trap when it has Latin letters too, or when a name in
        // the code could be read as a Latin one from its first letter to its last.
        let mut word = word_around(line, start);
        let counts = word.clone().any(|character| character.is_ascii_alphabetic())
            || is_code(spans, start) && word.all(|character| character.is_ascii() || twin_of(character).is_some());
        return counts.then_some(like);
    }
    // Between tags stands a text for people, with quotes and dashes of its own.
    let prose = matches!(
        language,
        Language::Markdown | Language::Html | Language::Xml | Language::JavaScript | Language::TypeScript | Language::Ini | Language::Diff
    );
    if prose || !is_code(spans, start) {
        return None;
    }
    if character.is_whitespace() {
        return Some(' ');
    }
    twin_of(character).filter(char::is_ascii_punctuation)
}

/// The characters of the word at `start`, not in their order.
fn word_around(line: &str, start: usize) -> impl Iterator<Item = char> + Clone {
    let of_word = |character: &char| character.is_alphanumeric() || *character == '_';
    let before = line[..start].chars().rev().take(WORD).take_while(of_word);
    before.chain(line[start..].chars().take(WORD).take_while(of_word))
}

fn is_code(spans: &[SyntaxSpan], column: usize) -> bool {
    let next = spans.partition_point(|span| span.end() <= column);
    spans.get(next).is_none_or(|span| {
        span.start > column || !matches!(span.kind, SyntaxKind::Comment | SyntaxKind::Text | SyntaxKind::Escape | SyntaxKind::Markup)
    })
}

/// The ASCII character that looks the same.
fn twin_of(character: char) -> Option<char> {
    match character {
        '\u{ff01}'..='\u{ff5e}' => return char::from_u32(character as u32 - 0xfee0),
        // Unicode has them as two single ones.
        '“' | '”' | '„' | '‟' => return Some('"'),
        _ => {}
    }
    let looks = |character: char| unicode_security::skeleton(character.encode_utf8(&mut [0; 4])).collect::<String>();
    let seen = looks(character);
    if !seen.is_ascii() {
        return None;
    }
    // A capital I, a small l and a stroke look the same to Unicode, so the kind of character decides.
    let kind = |character: char| (character.is_alphabetic(), character.is_uppercase(), character.is_numeric());
    ('!'..='~').find(|ascii| kind(*ascii) == kind(character) && looks(*ascii) == seen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Highlighter;

    fn found(line: &str, language: Language) -> Vec<(usize, Unusual)> {
        let read = Highlighter::new(language).highlight(line);
        unusual_characters(line, 0..line.len(), &read.lines[0], language).iter().map(|found| (found.start, found.unusual)).collect()
    }

    #[test]
    fn what_nobody_sees_is_found_in_code_and_in_text() {
        assert_eq!(found("let a\u{200b} = 1;", Language::Rust), [(5, Unusual::Invisible)]);
        assert_eq!(found("// a\u{ad}b", Language::Rust), [(4, Unusual::Invisible)]);
        assert_eq!(found("let a = \"\u{1b}[0m\";", Language::Rust), [(9, Unusual::Invisible)]);
        assert_eq!(found("/*\u{202e} } */ if admin {", Language::Rust), [(2, Unusual::Bidirectional)]);
        assert_eq!(found("\tlet a = 1;", Language::Rust), []);
    }

    #[test]
    fn a_letter_of_another_alphabet_counts_only_among_latin_ones() {
        // The а, the І and the Ο are no Latin letters.
        assert_eq!(found("let wаrd = 1;", Language::Rust), [(5, Unusual::Ambiguous('a'))]);
        assert_eq!(found("let Іtem = 1;", Language::Rust), [(4, Unusual::Ambiguous('I'))]);
        assert_eq!(found("let LΟW = 1;", Language::Rust), [(5, Unusual::Ambiguous('O'))]);
        // A name that is Cyrillic from its first letter to its last, but nobody can see that.
        assert_eq!(found("let а = 1;", Language::Rust), [(4, Unusual::Ambiguous('a'))]);
        assert_eq!(found("сор();", Language::Python).len(), 3);
        for line in ["// Привет, мир, а вот сор", "let имя = 1;", "let über = \"kapı\";", "let α_max = 1;", "let Δx = 1;", "let 名前 = 1;"] {
            assert_eq!(found(line, Language::Rust), [], "{line}");
        }
    }

    #[test]
    fn signs_that_look_like_those_of_code_count_only_in_code() {
        assert_eq!(found("let a = 1\u{37e}", Language::Rust), [(9, Unusual::Ambiguous(';'))]);
        assert_eq!(found("let a\u{a0}= 1;", Language::Rust), [(5, Unusual::Ambiguous(' '))]);
        assert_eq!(found("print（“hi”）", Language::Python), [
            (5, Unusual::Ambiguous('(')),
            (8, Unusual::Ambiguous('"')),
            (13, Unusual::Ambiguous('"')),
            (16, Unusual::Ambiguous(')')),
        ]);
        assert_eq!(found("let a = \"“so” – he\u{a0}said\"; // “yes” – no", Language::Rust), []);
        assert_eq!(found("“So” – he said, it’s fine", Language::Markdown), []);
        assert_eq!(found("<p>“So” – he said, it’s fine</p>", Language::Html), []);
    }

    #[test]
    fn what_a_script_or_a_face_needs_is_left_alone() {
        for line in ["let a = \"👩\u{200d}💻\";", "let a = \"❤\u{fe0f}\";", "let a = \"1\u{fe0f}\u{20e3}\";", "// می\u{200c}خواهم"] {
            assert_eq!(found(line, Language::Rust), [], "{line}");
        }
        // Behind a Latin letter there is nothing that it could join.
        assert_eq!(found("let a\u{200d} = 1;", Language::Rust), [(5, Unusual::Invisible)]);
    }

    #[test]
    fn only_the_piece_that_is_asked_for_is_looked_at() {
        let line = "a\u{200b}b\u{200b}c";
        let found = unusual_characters(line, 4..line.len(), &[], Language::Rust);
        assert_eq!(found.iter().map(|found| (found.start, found.end())).collect::<Vec<_>>(), [(5, 8)]);
    }
}
