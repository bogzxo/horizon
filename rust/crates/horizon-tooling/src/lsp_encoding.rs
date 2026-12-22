//! Columns in the encoding a server counts them in. The protocol counts a
//! character in UTF-16 units unless the client and server agreed on another
//! (`general.positionEncodings`, the server's `positionEncoding`); an editor
//! that holds text as UTF-8 converts at its edge with these.

use crate::lsp::PositionEncodingKind;

/// How many units a character is in an encoding.
pub fn units(character: char, encoding: PositionEncodingKind) -> u32 {
    match encoding {
        PositionEncodingKind::Utf8 => character.len_utf8() as u32,
        PositionEncodingKind::Utf16 => character.len_utf16() as u32,
        PositionEncodingKind::Utf32 => 1,
    }
}

/// How many units a line is in an encoding.
pub fn line_length(line: &str, encoding: PositionEncodingKind) -> u32 {
    line.chars().map(|c| units(c, encoding)).sum()
}

/// The byte offset a column of a line is at. A column inside a character is the start of it,
/// one past the end of the line is the end of it.
pub fn column_to_byte(line: &str, column: u32, encoding: PositionEncodingKind) -> usize {
    let mut seen = 0u32;
    for (index, character) in line.char_indices() {
        let width = units(character, encoding);
        if seen >= column || seen + width > column {
            return index;
        }
        seen += width;
    }
    line.len()
}

/// The column a byte offset of a line is at. An offset inside a character counts as its start.
pub fn byte_to_column(line: &str, byte: usize, encoding: PositionEncodingKind) -> u32 {
    let mut column = 0;
    for (index, character) in line.char_indices() {
        if index >= byte {
            break;
        }
        column += units(character, encoding);
    }
    column
}

/// A column counted one way, counted the other.
pub fn convert_column(
    line: &str,
    column: u32,
    from: PositionEncodingKind,
    to: PositionEncodingKind,
) -> u32 {
    if from == to {
        return column;
    }
    let byte = column_to_byte(line, column, from);
    byte_to_column(line, byte, to)
}

/// A span of a line (a start and a length) counted one way, counted the other.
pub fn convert_span(
    line: &str,
    start: u32,
    length: u32,
    from: PositionEncodingKind,
    to: PositionEncodingKind,
) -> (u32, u32) {
    if from == to {
        return (start, length);
    }
    let first = convert_column(line, start, from, to);
    let last = convert_column(line, start.saturating_add(length), from, to);
    (first, last.saturating_sub(first))
}

/// What a server's capabilities say it counts columns in, UTF-16 when it says nothing.
pub fn encoding_of(capabilities: &serde_json::Value) -> PositionEncodingKind {
    match capabilities
        .get("positionEncoding")
        .and_then(|v| v.as_str())
    {
        Some("utf-8") => PositionEncodingKind::Utf8,
        Some("utf-32") => PositionEncodingKind::Utf32,
        _ => PositionEncodingKind::Utf16,
    }
}
