//! Portable document synchronization for a language server: file URIs, the
//! shared version sequence, and the smallest range edit between two states of
//! a document. Mirrors `LanguageServer.Synchronization` and the open, change
//! and close methods of Horizon.Tooling's `LanguageServer`.
//!
//! Nothing here touches I/O, so a browser host drives it the same way a native
//! host does and sends the produced `(method, params)` pairs itself.

use std::collections::HashMap;

use serde_json::Value;

use crate::json_numbers::json_i32;
use crate::lsp::{
    LspPosition, LspRange, TextDocumentContentChangeEvent, TextDocumentIdentifier,
    TextDocumentItem, VersionedTextDocumentIdentifier,
};
use crate::{lsp::PositionEncodingKind, lsp_encoding::line_length};

/// A notification ready to write, its method and parameters.
pub type Notification = (String, Value);

/// How a path is written as a `file:` URI. Backslashes become slashes, a
/// Windows drive keeps its colon, everything but unreserved characters is
/// percent-encoded as UTF-8.
pub fn file_uri(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    // The way Windows writes a path in full. As a server name it would send a language server to another project.
    let normalized = match normalized.strip_prefix("//?/") {
        Some(rest) => match rest.strip_prefix("UNC/") {
            Some(share) => format!("//{share}"),
            None => rest.to_owned(),
        },
        None => normalized,
    };
    let (authority, rest) = if let Some(unc) = normalized.strip_prefix("//") {
        match unc.find('/') {
            Some(at) => (&unc[..at], &unc[at..]),
            None => (unc, ""),
        }
    } else {
        ("", normalized.as_str())
    };
    let mut uri = String::with_capacity(normalized.len() + 12);
    uri.push_str("file://");
    uri.push_str(authority);
    let bytes = rest.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if drive || (authority.is_empty() && !rest.starts_with('/')) {
        uri.push('/');
    }
    for (index, byte) in bytes.iter().enumerate() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'~' | b'/' | b'!' | b'$' | b'&' | b'\''
            )
            || matches!(byte, b'(' | b')' | b'*' | b'+' | b',' | b';' | b'=' | b'@')
            || (drive && index == 1 && *byte == b':');
        if keep {
            uri.push(*byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

/// The path a `file:` URI names, `None` for any other scheme (a server's own
/// place such as `csharp:/metadata`, which is not on the disk).
pub fn path_from_uri(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let decoded = percent_decode(rest);
    #[cfg(windows)]
    {
        Some(normalize_windows_uri_path(&decoded))
    }
    #[cfg(not(windows))]
    {
        let bytes = decoded.as_bytes();
        // file:///C:/x, the drive after the slash that starts the path
        if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
            return Some(decoded[1..].to_owned());
        }
        // file://server/share, a network path
        if !decoded.starts_with('/') && !decoded.is_empty() {
            return Some(format!("//{decoded}"));
        }
        Some(decoded)
    }
}

/// Normalizes a percent-decoded `file://` URI remainder to a Windows native path:
/// strips the leading slash before a drive letter, uppercases the drive letter,
/// and converts `/` separators to `\`.
#[cfg(any(windows, test))]
pub(crate) fn normalize_windows_uri_path(decoded: &str) -> String {
    let bytes = decoded.as_bytes();
    // file:///d:/foo/bar.cpp or file:///D:/foo/bar.cpp (already percent-decoded from %3A/%3a)
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        let mut out = String::with_capacity(decoded.len() - 1);
        out.push((bytes[1] as char).to_ascii_uppercase());
        out.push_str(&decoded[2..].replace('/', "\\"));
        return out;
    }
    // file://server/share -> \\server\share
    if !decoded.starts_with('/') && !decoded.is_empty() {
        return format!("\\\\{}", decoded.replace('/', "\\"));
    }
    decoded.replace('/', "\\")
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' && at + 2 < bytes.len() {
            let pair = std::str::from_utf8(&bytes[at + 1..at + 3]).ok();
            if let Some(byte) = pair.and_then(|pair| u8::from_str_radix(pair, 16).ok()) {
                out.push(byte);
                at += 3;
                continue;
            }
        }
        out.push(bytes[at]);
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether a path is on the machine's own disk rather than a server's own URI.
pub fn is_on_disk(path_or_uri: &str) -> bool {
    !path_or_uri.contains(":/") || path_or_uri.as_bytes().get(1) == Some(&b':')
}

/// The number of UTF-16 code units in a string, what the protocol counts a
/// character in unless a server negotiated another encoding.
pub fn utf16_len(text: &str) -> u32 {
    text.chars().map(|c| c.len_utf16() as u32).sum()
}

/// Where a byte offset of a text is, lines counted from 0 at `\n`, `\r` or
/// `\r\n`, characters in UTF-16 units from the start of the line.
pub fn position_at(text: &str, offset: usize) -> LspPosition {
    position_at_with(text, offset, PositionEncodingKind::Utf16)
}
pub fn position_at_with(text: &str, offset: usize, encoding: PositionEncodingKind) -> LspPosition {
    let bytes = text.as_bytes();
    let offset = text.floor_char_boundary(offset.min(bytes.len()));
    let mut line = 0u32;
    let mut line_start = 0usize;
    let mut at = 0usize;
    while at < offset {
        match bytes[at] {
            b'\r' => {
                if at + 1 < offset && bytes[at + 1] == b'\n' {
                    at += 1;
                }
                line += 1;
                line_start = at + 1;
            }
            b'\n' => {
                line += 1;
                line_start = at + 1;
            }
            _ => {}
        }
        at += 1;
    }
    LspPosition::new(line, line_length(&text[line_start..offset], encoding))
}

/// The byte offset a position is at in a text, `None` when the line is not
/// there. A character past the end of its line is the end of the line.
pub fn offset_of(text: &str, position: LspPosition) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut line = 0u32;
    let mut at = 0usize;
    while line < position.line {
        match bytes.get(at)? {
            b'\r' => {
                if bytes.get(at + 1) == Some(&b'\n') {
                    at += 1;
                }
                line += 1;
            }
            b'\n' => line += 1,
            _ => {}
        }
        at += 1;
    }
    let mut units = 0u32;
    for (index, character) in text[at..].char_indices() {
        if units >= position.character || matches!(character, '\r' | '\n') {
            return Some(at + index);
        }
        units += character.len_utf16() as u32;
    }
    Some(text.len())
}

/// A text with a range replaced, `None` for a range outside it, which is how a
/// host keeps its own copy in step with the edits it sent.
pub fn apply_change(text: &str, range: LspRange, replacement: &str) -> Option<String> {
    let start = offset_of(text, range.start)?;
    let end = offset_of(text, range.end)?;
    if end < start {
        return None;
    }
    let mut out = String::with_capacity(text.len() - (end - start) + replacement.len());
    out.push_str(&text[..start]);
    out.push_str(replacement);
    out.push_str(&text[end..]);
    Some(out)
}

// A range must not start or end halfway through a CRLF line ending. A Rust char is a whole
// scalar value, so a surrogate pair cannot be split here.
fn splits_crlf(text: &str, at: usize) -> bool {
    let bytes = text.as_bytes();
    at > 0 && at < bytes.len() && bytes[at - 1] == b'\r' && bytes[at] == b'\n'
}

// What of two strings is the same at the start and at the end, in bytes on character boundaries
fn changed_span(before: &str, after: &str) -> (usize, usize, usize) {
    let mut start = 0usize;
    for (a, b) in before.chars().zip(after.chars()) {
        if a != b {
            break;
        }
        start += a.len_utf8();
    }
    if splits_crlf(before, start) || splits_crlf(after, start) {
        start -= 1;
    }
    let (mut end, mut new_end) = (before.len(), after.len());
    let mut tail = before[start..]
        .chars()
        .rev()
        .zip(after[start..].chars().rev());
    while end > start && new_end > start {
        match tail.next() {
            Some((a, b)) if a == b => {
                end -= a.len_utf8();
                new_end -= b.len_utf8();
            }
            _ => break,
        }
    }
    if end < before.len()
        && new_end < after.len()
        && (splits_crlf(before, end) || splits_crlf(after, new_end))
    {
        end += 1;
        new_end += 1;
    }
    (start, end, new_end)
}

/// The one range edit that turns `before` into `after`: what they share at
/// both ends is left out. Equal texts give an empty edit at the end.
pub fn text_change(before: &str, after: &str) -> TextDocumentContentChangeEvent {
    text_change_with(before, after, PositionEncodingKind::Utf16)
}
pub fn text_change_with(
    before: &str,
    after: &str,
    encoding: PositionEncodingKind,
) -> TextDocumentContentChangeEvent {
    let (start, end, new_end) = changed_span(before, after);
    TextDocumentContentChangeEvent::incremental(
        LspRange::new(
            position_at_with(before, start, encoding),
            position_at_with(before, end, encoding),
        ),
        &after[start..new_end],
    )
}

fn end_of(lines: &[String], encoding: PositionEncodingKind) -> LspPosition {
    match lines.last() {
        None => LspPosition::new(0, 0),
        Some(last) => LspPosition::new((lines.len() - 1) as u32, line_length(last, encoding)),
    }
}

/// The same as [`text_change`] for a document held as lines (joined with `\n`
/// on the wire), comparing line by line so only the changed lines are looked at.
pub fn lines_change(before: &[String], after: &[String]) -> TextDocumentContentChangeEvent {
    lines_change_with(before, after, PositionEncodingKind::Utf16)
}
pub fn lines_change_with(
    before: &[String],
    after: &[String],
    encoding: PositionEncodingKind,
) -> TextDocumentContentChangeEvent {
    let limit = before.len().min(after.len());
    let mut top = 0usize;
    while top < limit && before[top] == after[top] {
        top += 1;
    }

    if top == before.len() && top == after.len() {
        let eof = end_of(before, encoding);
        return TextDocumentContentChangeEvent::incremental(LspRange::new(eof, eof), "");
    }

    let (mut b_end, mut a_end) = (before.len(), after.len());
    while b_end > top && a_end > top && before[b_end - 1] == after[a_end - 1] {
        b_end -= 1;
        a_end -= 1;
    }

    // One line changed, the typing hot path: diff just that line by character
    if b_end == top + 1 && a_end == top + 1 {
        let (before_line, after_line) = (&before[top], &after[top]);
        let (start, end, new_end) = changed_span(before_line, after_line);
        let line = top as u32;
        return TextDocumentContentChangeEvent::incremental(
            LspRange::new(
                LspPosition::new(line, line_length(&before_line[..start], encoding)),
                LspPosition::new(line, line_length(&before_line[..end], encoding)),
            ),
            &after_line[start..new_end],
        );
    }

    let join = |from: usize, to: usize| after[from..to].join("\n");

    // Lines taken out or put in the middle, whole lines from the start of one to the start of another
    if b_end < before.len() {
        let inserted = if a_end > top {
            format!("{}\n", join(top, a_end))
        } else {
            String::new()
        };
        return TextDocumentContentChangeEvent::incremental(
            LspRange::new(
                LspPosition::new(top as u32, 0),
                LspPosition::new(b_end as u32, 0),
            ),
            inserted,
        );
    }

    // The change reaches the end of the document
    let eof_end = end_of(before, encoding);
    if b_end == top {
        let appended = if before.is_empty() {
            join(top, a_end)
        } else {
            format!("\n{}", join(top, a_end))
        };
        return TextDocumentContentChangeEvent::incremental(
            LspRange::new(eof_end, eof_end),
            appended,
        );
    }
    if a_end == top {
        let from = if top == 0 {
            LspPosition::new(0, 0)
        } else {
            LspPosition::new((top - 1) as u32, line_length(&before[top - 1], encoding))
        };
        return TextDocumentContentChangeEvent::incremental(LspRange::new(from, eof_end), "");
    }
    TextDocumentContentChangeEvent::incremental(
        LspRange::new(LspPosition::new(top as u32, 0), eof_end),
        join(top, a_end),
    )
}

/// Lines put in the place of others. `old_count` lines from `first` on make room for `lines`, and neither is empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineSplice {
    pub first: usize,
    pub old_count: usize,
    pub lines: Vec<String>,
}

impl LineSplice {
    /// Takes in the edit that came right after, when it lies in the lines this one put there, as typing on in a line
    /// does. Gives it back otherwise.
    pub fn join(&mut self, next: LineSplice) -> Option<LineSplice> {
        let end = self.first + self.lines.len();
        if next.first < self.first || next.first + next.old_count > end {
            return Some(next);
        }
        let from = next.first - self.first;
        self.lines.splice(from..from + next.old_count, next.lines);
        None
    }

    /// Makes the edit in `lines`. `false` when it doesn't fit them.
    pub fn put_into(self, lines: &mut Vec<String>) -> bool {
        let end = self.first + self.old_count;
        if self.old_count == 0 || self.lines.is_empty() || end > lines.len() {
            return false;
        }
        lines.splice(self.first..end, self.lines);
        true
    }
}

/// What a client keeps of an open document to send range edits from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Snapshot {
    Text(String),
    Lines(Vec<String>),
}

impl Snapshot {
    fn into_text(self) -> String {
        match self {
            Snapshot::Text(text) => text,
            Snapshot::Lines(lines) => lines.join("\n"),
        }
    }
}

#[derive(Debug)]
struct OpenDocument {
    version: i32,
    snapshot: Option<Snapshot>,
}

/// The documents open in a server and the versions they were last sent at.
///
/// One sequence numbers every open and change, so a file that is closed and
/// opened again never reuses an earlier version and a diagnostic published for
/// the old text is told apart from one for the new. Whether range edits are
/// sent or whole texts follows what the server said it takes
/// ([`DocumentSync::set_sync_kind`]).
#[derive(Debug, Default)]
pub struct DocumentSync {
    next_version: i32,
    incremental: bool,
    encoding: Option<PositionEncodingKind>,
    documents: HashMap<String, OpenDocument>,
}

impl DocumentSync {
    pub fn new() -> Self {
        Self::default()
    }

    /// What `textDocumentSync` of the server's capabilities says, either the
    /// kind itself or an object with it in `change`. Only 2 sends ranges.
    pub fn set_sync_from_capabilities(&mut self, capabilities: Option<&Value>) {
        self.encoding = capabilities.map(crate::lsp_encoding::encoding_of);
        let sync = capabilities.and_then(|capabilities| capabilities.get("textDocumentSync"));
        let kind = match sync {
            Some(Value::Object(options)) => json_i32(options.get("change"), 0),
            other => json_i32(other, 0),
        };
        self.incremental = kind == 2;
    }

    pub fn set_incremental(&mut self, incremental: bool) {
        self.incremental = incremental;
    }

    pub fn is_incremental(&self) -> bool {
        self.incremental
    }

    /// The version a document was last sent at, `None` for one not open.
    pub fn version(&self, uri: &str) -> Option<i32> {
        self.documents.get(uri).map(|document| document.version)
    }

    pub fn is_open(&self, uri: &str) -> bool {
        self.documents.contains_key(uri)
    }

    pub fn open_uris(&self) -> impl Iterator<Item = &str> {
        self.documents.keys().map(String::as_str)
    }

    fn bump(&mut self) -> i32 {
        self.next_version = self.next_version.wrapping_add(1).max(1);
        self.next_version
    }

    /// Opens a document with its text. A document opened again starts over with a new version.
    pub fn open(&mut self, uri: &str, language_id: &str, text: String) -> Notification {
        let version = self.bump();
        let snapshot = self.incremental.then(|| Snapshot::Text(text.clone()));
        self.documents
            .insert(uri.to_owned(), OpenDocument { version, snapshot });
        crate::lsp::LspNotification::did_open(TextDocumentItem::new(
            uri,
            language_id,
            version,
            text,
        ))
    }

    /// Opens a document held as lines, joined with `\n` for the server.
    pub fn open_lines(&mut self, uri: &str, language_id: &str, lines: Vec<String>) -> Notification {
        let version = self.bump();
        let text = lines.join("\n");
        let snapshot = self.incremental.then_some(Snapshot::Lines(lines));
        self.documents
            .insert(uri.to_owned(), OpenDocument { version, snapshot });
        crate::lsp::LspNotification::did_open(TextDocumentItem::new(
            uri,
            language_id,
            version,
            text,
        ))
    }

    /// The change that brings the server's copy to `text`, `None` for a document that is not open.
    /// A range edit when the server takes them and the last text is known, the whole text otherwise.
    pub fn change(&mut self, uri: &str, text: String) -> Option<Notification> {
        if !self.documents.contains_key(uri) {
            return None;
        }
        let version = self.bump();
        let incremental = self.incremental;
        let encoding = self.encoding.unwrap_or(PositionEncodingKind::Utf16);
        let document = self.documents.get_mut(uri)?;
        document.version = version;
        let change = if !incremental {
            TextDocumentContentChangeEvent::full(text)
        } else {
            let before = document.snapshot.take().map(Snapshot::into_text);
            document.snapshot = Some(Snapshot::Text(text.clone()));
            match before {
                Some(before) => text_change_with(&before, &text, encoding),
                None => TextDocumentContentChangeEvent::full(text),
            }
        };
        Some(Self::did_change(uri, version, change))
    }

    /// The same for a document held as lines, compared without joining them first.
    pub fn change_lines(&mut self, uri: &str, lines: Vec<String>) -> Option<Notification> {
        let document = self.documents.get(uri)?;
        if matches!(&document.snapshot, Some(Snapshot::Lines(held)) if self.incremental && *held == lines) {
            return None;
        }
        let version = self.bump();
        let incremental = self.incremental;
        let encoding = self.encoding.unwrap_or(PositionEncodingKind::Utf16);
        let document = self.documents.get_mut(uri)?;
        document.version = version;
        let change = if !incremental {
            TextDocumentContentChangeEvent::full(lines.join("\n"))
        } else {
            let before = document.snapshot.take();
            let change = match before {
                Some(Snapshot::Lines(before)) => lines_change_with(&before, &lines, encoding),
                Some(Snapshot::Text(before)) => {
                    text_change_with(&before, &lines.join("\n"), encoding)
                }
                None => TextDocumentContentChangeEvent::full(lines.join("\n")),
            };
            document.snapshot = Some(Snapshot::Lines(lines));
            change
        };
        Some(Self::did_change(uri, version, change))
    }

    /// How many lines the server's copy has, when edits of single lines can be sent for it
    /// ([`splice_lines`](Self::splice_lines)). `None` when only the whole text brings it up to date.
    pub fn held_lines(&self, uri: &str) -> Option<usize> {
        match &self.documents.get(uri)?.snapshot {
            Some(Snapshot::Lines(lines)) if self.incremental => Some(lines.len()),
            _ => None,
        }
    }

    /// Sends edits of single lines, each made to what the one before left. Neither the text nor its lines are looked
    /// through, so an edit costs the same in a file of any length. `None`, with nothing changed, when one of them
    /// doesn't fit the lines the server has.
    pub fn splice_lines(&mut self, uri: &str, splices: Vec<LineSplice>) -> Option<Notification> {
        let mut count = self.held_lines(uri)?;
        for splice in &splices {
            if splice.old_count == 0 || splice.lines.is_empty() || splice.first + splice.old_count > count {
                return None;
            }
            count = count - splice.old_count + splice.lines.len();
        }
        let version = self.bump();
        let encoding = self.encoding.unwrap_or(PositionEncodingKind::Utf16);
        let document = self.documents.get_mut(uri)?;
        let Some(Snapshot::Lines(held)) = &mut document.snapshot else {
            return None;
        };
        document.version = version;
        let mut changes = Vec::with_capacity(splices.len());
        for splice in splices {
            let old = &held[splice.first..splice.first + splice.old_count];
            let mut change = lines_change_with(old, &splice.lines, encoding);
            if let Some(range) = &mut change.range {
                range.start.line += splice.first as u32;
                range.end.line += splice.first as u32;
            }
            changes.push(change);
            splice.put_into(held);
        }
        Some(crate::lsp::LspNotification::did_change(
            VersionedTextDocumentIdentifier::new(uri, version),
            changes,
        ))
    }

    fn did_change(uri: &str, version: i32, change: TextDocumentContentChangeEvent) -> Notification {
        crate::lsp::LspNotification::did_change(
            VersionedTextDocumentIdentifier::new(uri, version),
            vec![change],
        )
    }

    /// Closes a document, `None` for one that was not open. The server says nothing more of it,
    /// so what it published stays dropped (see `DiagnosticStore::forget`).
    pub fn close(&mut self, uri: &str) -> Option<Notification> {
        self.documents.remove(uri)?;
        Some(crate::lsp::LspNotification::did_close(
            TextDocumentIdentifier::new(uri),
        ))
    }

    /// Saved on the disk, with the text when the server asked for it.
    pub fn save(&self, uri: &str, text: Option<String>) -> Option<Notification> {
        self.documents
            .contains_key(uri)
            .then(|| crate::lsp::LspNotification::did_save(TextDocumentIdentifier::new(uri), text))
    }

    /// Forgets every open document, for a server that was restarted and has to be told of them again.
    pub fn forget_all(&mut self) {
        self.documents.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|line| (*line).to_owned()).collect()
    }

    /// The text after what a server is told, read as a server reads it.
    fn told(text: &str, notification: &Notification) -> String {
        let mut text = text.to_owned();
        for change in notification.1["contentChanges"].as_array().unwrap() {
            let at = |end: &str| {
                let place = &change["range"][end];
                let number = |name: &str| place[name].as_u64().unwrap() as usize;
                let before: usize = text.split_inclusive('\n').take(number("line")).map(str::len).sum();
                before + number("character")
            };
            let (start, end) = (at("start"), at("end"));
            text.replace_range(start..end, change["text"].as_str().unwrap());
        }
        text
    }

    #[test]
    fn edits_of_single_lines_leave_the_server_with_the_same_text() {
        let first = ["one", "two", "three", "four", ""];
        let splice = |first, old_count, lines: &[&str]| LineSplice { first, old_count, lines: owned(lines) };
        for splices in [
            vec![splice(1, 1, &["twos"])],
            vec![splice(1, 1, &["two", "and a half"])],
            vec![splice(1, 3, &["four"])],
            vec![splice(4, 1, &["", ""])],
            vec![splice(3, 2, &["four"])],
            vec![splice(0, 5, &[""])],
            vec![splice(0, 1, &["zero", "one"]), splice(5, 1, &["end"]), splice(2, 2, &["2"])],
        ] {
            let mut sync = DocumentSync::new();
            sync.set_incremental(true);
            sync.open_lines("a", "rust", owned(&first));
            let mut lines = owned(&first);
            for splice in &splices {
                assert!(splice.clone().put_into(&mut lines));
            }
            let said = sync.splice_lines("a", splices.clone()).expect("they fit");
            assert_eq!(told(&first.join("\n"), &said), lines.join("\n"), "{splices:?}");
            assert_eq!(sync.held_lines("a"), Some(lines.len()));
        }
    }

    #[test]
    fn an_edit_that_does_not_fit_changes_nothing() {
        let mut sync = DocumentSync::new();
        sync.open_lines("a", "rust", owned(&["one"]));
        let splice = |first| vec![LineSplice { first, old_count: 1, lines: owned(&["x"]) }];
        assert!(sync.splice_lines("a", splice(0)).is_none(), "the server takes whole texts only");
        sync.set_incremental(true);
        sync.open_lines("a", "rust", owned(&["one"]));
        let version = sync.version("a");
        assert!(sync.splice_lines("a", splice(1)).is_none(), "there is no second line");
        assert_eq!((sync.version("a"), sync.held_lines("a")), (version, Some(1)));
    }

    #[test]
    fn typing_on_in_a_line_stays_one_edit() {
        let mut edit = LineSplice { first: 3, old_count: 1, lines: owned(&["a", "b"]) };
        assert_eq!(edit.join(LineSplice { first: 4, old_count: 1, lines: owned(&["bc"]) }), None);
        assert_eq!(edit, LineSplice { first: 3, old_count: 1, lines: owned(&["a", "bc"]) });
        let far = LineSplice { first: 5, old_count: 1, lines: owned(&["x"]) };
        assert_eq!(edit.join(far.clone()), Some(far));
    }

    #[test]
    fn a_path_windows_wrote_in_full_names_the_same_file() {
        assert_eq!(file_uri(r"\\?\E:\game\a.hor"), file_uri(r"E:\game\a.hor"));
        assert_eq!(file_uri(r"\\?\UNC\there\game\a.hor"), file_uri(r"\\there\game\a.hor"));
    }

    #[test]
    fn windows_file_uri_normalizes_encoded_drive_and_slashes() {
        assert_eq!(
            normalize_windows_uri_path(&percent_decode("/d%3A/foo/bar.cpp")),
            r"D:\foo\bar.cpp"
        );
        assert_eq!(
            normalize_windows_uri_path(&percent_decode("/d%3a/foo/bar.py")),
            r"D:\foo\bar.py"
        );
        assert_eq!(
            normalize_windows_uri_path(&percent_decode("/d:/foo/bar.cs")),
            r"D:\foo\bar.cs"
        );
        assert_eq!(
            normalize_windows_uri_path(&percent_decode("/D:/foo/bar.ts")),
            r"D:\foo\bar.ts"
        );
        #[cfg(windows)]
        {
            assert_eq!(
                path_from_uri("file:///d%3A/Dev/app/main.cpp").as_deref(),
                Some(r"D:\Dev\app\main.cpp")
            );
            assert_eq!(
                path_from_uri("file:///c:/src/lib.rs").as_deref(),
                Some(r"C:\src\lib.rs")
            );
            assert_eq!(path_from_uri("csharp:/metadata"), None);
        }
    }
}
