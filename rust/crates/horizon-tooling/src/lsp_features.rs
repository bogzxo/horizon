//! Typed requests and answers of a language server: completion, hover,
//! signature help, navigation, symbols, rename, formatting and code actions.
//! The parsers are tolerant the way Horizon.Tooling's are, a malformed entry
//! is left out and never fails the rest. Nothing here does I/O.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::json_numbers::json_i32;
use crate::lsp::{LspPosition, LspRange};
use crate::lsp_sync::{file_uri, is_on_disk, path_from_uri};

// ---------------------------------------------------------------------------
// Reading JSON the way a server writes it

fn parse_position(value: &Value) -> Option<LspPosition> {
    let line = value.get("line")?.as_i64()?;
    let character = value.get("character")?.as_i64()?;
    if line < 0 || character < 0 {
        return None;
    }
    Some(LspPosition::new(
        u32::try_from(line).ok()?,
        u32::try_from(character).ok()?,
    ))
}

/// A range as a server writes it, `None` for anything missing a part or running backwards.
pub fn parse_range(value: &Value) -> Option<LspRange> {
    let range = LspRange::new(
        parse_position(value.get("start")?)?,
        parse_position(value.get("end")?)?,
    );
    ((range.end.line, range.end.character) >= (range.start.line, range.start.character))
        .then_some(range)
}

fn text(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

fn flag(value: Option<&Value>) -> bool {
    value.and_then(Value::as_bool).unwrap_or(false)
}

fn position_json(position: LspPosition) -> Value {
    json!({ "line": position.line, "character": position.character })
}

fn range_json(range: LspRange) -> Value {
    json!({ "start": position_json(range.start), "end": position_json(range.end) })
}

/// A document and a place in it, the parameters of hover, definition, references and the like.
pub fn position_params(uri: &str, line: u32, character: u32) -> Value {
    json!({
        "textDocument": { "uri": uri },
        "position": { "line": line, "character": character },
    })
}

// ---------------------------------------------------------------------------
// Markdown and docs

/// What a server said as markdown, whichever way it said it: markup of a kind, a string, a piece
/// of code in a language, or a list of them, each a paragraph.
pub fn markdown(contents: Option<&Value>) -> String {
    match contents {
        Some(Value::String(plain)) => plain.trim().to_owned(),
        Some(Value::Object(object)) if object.contains_key("kind") => {
            text(object.get("value")).unwrap_or("").trim().to_owned()
        }
        Some(Value::Object(object)) if object.get("language").and_then(Value::as_str).is_some() => {
            let language = text(object.get("language")).unwrap_or("");
            let code = text(object.get("value")).unwrap_or("").trim();
            format!("```{language}\n{code}\n```")
        }
        Some(Value::Array(parts)) => {
            let mut all = String::new();
            for part in parts {
                let said = markdown(Some(part));
                if !said.is_empty() {
                    if !all.is_empty() {
                        all.push_str("\n\n");
                    }
                    all.push_str(&said);
                }
            }
            all
        }
        _ => String::new(),
    }
}

/// How much of what an item does goes beside a list.
pub const MOST_DOCS: usize = 600;
/// A declaration stands in the card of a suggestion, which breaks it into rows.
const MOST_DETAIL: usize = 400;

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn without_pictures(text: &str) -> String {
    // ![alt](target) said nothing in text
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '!' && chars.get(i + 1) == Some(&'[') {
            if let Some(end) = link_end(&chars, i + 1) {
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

// Where `[label](target)` starting at the `[` at `open` ends, one past its `)`
fn link_end(chars: &[char], open: usize) -> Option<usize> {
    let close = (open + 1..chars.len()).find(|&i| chars[i] == ']')?;
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    if chars[open + 1..close].contains(&'[') {
        return None;
    }
    let end = (close + 2..chars.len()).find(|&i| chars[i] == ')')?;
    Some(end + 1)
}

fn without_link_targets(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            if let Some(end) = link_end(&chars, i) {
                let label_end = (i + 1..end).find(|&j| chars[j] == ']').unwrap_or(i);
                out.extend(&chars[i + 1..label_end]);
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn without_emphasis(text: &str) -> String {
    // _emphasis_ the way the bold is: not inside a word, not after a backslash
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '_' && (i == 0 || !(is_word(chars[i - 1]) || chars[i - 1] == '\\')) {
            if let Some(close) = (i + 1..chars.len()).find(|&j| chars[j] == '_') {
                let inside = &chars[i + 1..close];
                let framed = !inside.is_empty()
                    && !inside[0].is_whitespace()
                    && !inside[inside.len() - 1].is_whitespace();
                let after_word = chars.get(close + 1).is_some_and(|c| is_word(*c));
                if framed && !after_word {
                    out.extend(inside);
                    i = close + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn without_escapes(text: &str) -> String {
    // a mark written escaped as itself, "elements\." said with its backslash
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.peek() {
                if "\\`*_{}[]()#+-.!|~<>".contains(*next) {
                    out.push(*next);
                    chars.next();
                    continue;
                }
            }
        }
        out.push(c);
    }
    out
}

/// What an HTML entity says, for the few that docs use and any numeric one.
fn html_decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find(';').filter(|end| *end <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// What a server's markdown documentation of something says as plain text for a box beside a
/// list: its prose up to the first example, the marks of the markdown taken out (the code, the
/// bold, a link's target) and the blank lines between paragraphs kept as one.
pub fn plain_docs(markdown: &str) -> String {
    if markdown.is_empty() {
        return String::new();
    }
    let cut = ["```", "**Example"]
        .iter()
        .filter_map(|example| markdown.find(example))
        .min()
        .unwrap_or(markdown.len());
    let mut prose = without_pictures(&markdown[..cut]);
    prose = without_link_targets(&prose);
    prose = prose.replace("**", "").replace('`', "");
    prose = without_emphasis(&prose);
    prose = without_escapes(&prose);
    prose = html_decode(&prose).replace(['\u{2014}', '\u{2013}'], "-");

    // paragraphs, each on one line, empty ones gone
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut blank_pending = false;
    for line in prose.replace("\r\n", "\n").replace('\r', "\n").split('\n') {
        if line.trim().is_empty() {
            blank_pending = true;
            continue;
        }
        if blank_pending && !current.is_empty() {
            paragraphs.push(std::mem::take(&mut current));
        }
        blank_pending = false;
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(&line.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    if !current.is_empty() {
        paragraphs.push(current);
    }
    let plain = paragraphs.join("\n");
    if plain.chars().count() > MOST_DOCS {
        let mut short: String = plain.chars().take(MOST_DOCS - 3).collect();
        short.push_str("...");
        short
    } else {
        plain
    }
}

/// What a server says about an item without the item's own name in it, its name being right
/// beside it in the list. serve-d says "int x" of x, and the list said x twice. All of it when
/// that is all there is.
pub fn detail_without(detail: &str, label: &str) -> String {
    let name = label.split(['(', ' ']).next().unwrap_or("");
    if name.is_empty() {
        return detail.to_owned();
    }
    let mut from_index = 0;
    while let Some(found) = detail[from_index..].find(name) {
        let at = from_index + found;
        let after = at + name.len();
        let before_word = detail[..at].chars().next_back().is_some_and(is_word);
        let after_word = detail[after..].chars().next().is_some_and(is_word);
        if before_word || after_word {
            from_index = at + detail[at..].chars().next().map_or(1, char::len_utf8);
            continue;
        }

        // A name said with what it is a member of goes with it
        let mut from = at;
        while detail[..from].ends_with('.') {
            from -= 1;
            while let Some(c) = detail[..from].chars().next_back() {
                if is_word(c) || matches!(c, '<' | '>' | ',') {
                    from -= c.len_utf8();
                } else {
                    break;
                }
            }
        }
        let combined = format!("{} {}", &detail[..from], &detail[after..]);
        let mut left = combined.split_whitespace().collect::<Vec<_>>().join(" ");
        left = strip_kind_in_brackets(&left).replace(" :", ":");
        if let Some(rest) = left.strip_prefix(':') {
            left = rest.trim_start().to_owned();
        }
        return if left.is_empty() {
            detail.to_owned()
        } else {
            left
        };
    }
    detail.to_owned()
}

// What kind it is in brackets in front, "(property) ", is the icon's to say
fn strip_kind_in_brackets(text: &str) -> String {
    let Some(rest) = text.strip_prefix('(') else {
        return text.to_owned();
    };
    let Some(close) = rest.find(')') else {
        return text.to_owned();
    };
    let inside = &rest[..close];
    if !inside.is_empty() && inside.chars().all(|c| c.is_ascii_lowercase() || c == ' ') {
        rest[close + 1..].trim_start().to_owned()
    } else {
        text.to_owned()
    }
}

/// A snippet's text without its placeholders: `${1:name}` as name, `$1` and `$0` as nothing,
/// `\$` as `$`.
pub fn plain_snippet(snippet: &str) -> String {
    let chars: Vec<char> = snippet.chars().collect();
    let mut plain = String::with_capacity(snippet.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            plain.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c != '$' || i + 1 >= chars.len() {
            plain.push(c);
            i += 1;
            continue;
        }
        let at = i + 1;
        if chars[at].is_ascii_digit() {
            let mut end = at;
            while end < chars.len() && chars[end].is_ascii_digit() {
                end += 1;
            }
            i = end;
            continue;
        }
        if chars[at] == '{' {
            if let Some(close) = closing_brace(&chars, at) {
                let inside: String = chars[at + 1..close].iter().collect();
                let digits = inside.chars().take_while(char::is_ascii_digit).count();
                match inside[digits..].chars().next() {
                    Some(':') => plain.push_str(&plain_snippet(&inside[digits + 1..])),
                    Some('|') => {
                        let choices = inside[digits + 1..].trim_end_matches('|');
                        plain.push_str(choices.split(',').next().unwrap_or(""));
                    }
                    _ => {}
                }
                i = close + 1;
                continue;
            }
        }
        plain.push(c);
        i += 1;
    }
    plain
}

fn closing_brace(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0;
    let mut i = open;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// What sort of thing a completion item is, by the protocol's numbers, said when the server
/// gives no detail.
pub fn completion_kind_name(kind: i32) -> &'static str {
    match kind {
        1 => "text",
        2 => "method",
        3 => "function",
        4 => "constructor",
        5 => "field",
        6 => "variable",
        7 => "class",
        8 => "interface",
        9 => "module",
        10 => "property",
        11 => "unit",
        12 => "value",
        13 => "enum",
        14 => "keyword",
        15 => "snippet",
        16 => "colour",
        17 => "file",
        18 => "reference",
        19 => "folder",
        20 => "enum member",
        21 => "constant",
        22 => "struct",
        23 => "event",
        24 => "operator",
        25 => "type parameter",
        _ => "",
    }
}

fn shorten(text: String, most: usize) -> String {
    if text.chars().count() > most {
        let mut short: String = text.chars().take(most - 1).collect();
        short.push('\u{2026}');
        short
    } else {
        text
    }
}

// ---------------------------------------------------------------------------
// Text edits

/// A change a server wants made to a text: the range it replaces (lines and characters from 0)
/// and what goes there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub range: LspRange,
    pub new_text: String,
}

impl TextEdit {
    pub fn new(range: LspRange, new_text: impl Into<String>) -> Self {
        Self {
            range,
            new_text: new_text.into(),
        }
    }

    pub fn to_value(&self) -> Value {
        json!({ "range": range_json(self.range), "newText": self.new_text })
    }
}

/// The edits of an array, each of them valid or none of them, `None` when one is not.
pub fn parse_text_edits(edits: &Value) -> Option<Vec<TextEdit>> {
    edits
        .as_array()?
        .iter()
        .map(|edit| {
            Some(TextEdit::new(
                parse_range(edit.get("range")?)?,
                text(edit.get("newText"))?,
            ))
        })
        .collect()
}

/// Edits applied to a text, last first so every range is where it was said to be. `None` when
/// one is outside the text or they overlap.
pub fn apply_text_edits(source: &str, edits: &[TextEdit]) -> Option<String> {
    let mut resolved: Vec<(usize, usize, &str)> = Vec::with_capacity(edits.len());
    for edit in edits {
        let start = crate::lsp_sync::offset_of(source, edit.range.start)?;
        let end = crate::lsp_sync::offset_of(source, edit.range.end)?;
        if end < start {
            return None;
        }
        resolved.push((start, end, edit.new_text.as_str()));
    }
    resolved.sort_by_key(|(start, end, _)| (*start, *end));
    if resolved.windows(2).any(|pair| pair[0].1 > pair[1].0) {
        return None;
    }
    let mut out = String::with_capacity(source.len());
    let mut at = 0;
    for (start, end, replacement) in resolved {
        out.push_str(&source[at..start]);
        out.push_str(replacement);
        at = end;
    }
    out.push_str(&source[at..]);
    Some(out)
}

/// A file, folder or rename a workspace edit asks for besides changes to text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceOperation {
    Create {
        uri: String,
        overwrite: bool,
    },
    Rename {
        old_uri: String,
        new_uri: String,
        overwrite: bool,
    },
    Delete {
        uri: String,
        recursive: bool,
    },
}

/// Sequence indexes into WorkspaceEdit. Each text document may occur only once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceStep {
    Text(String),
    Resource { index: usize, ignore: bool },
}

/// What a server asks to have changed across the workspace: text edits by file, in the order the
/// files were said, and the files made, renamed and deleted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceEdit {
    /// By path for a file on the disk, by the server's own URI for a place that is not.
    pub edits: BTreeMap<String, Vec<TextEdit>>,
    pub operations: Vec<ResourceOperation>,
    pub order: Vec<WorkspaceStep>,
    /// Explicit server revisions of versioned TextDocumentEdits. Null versions are unconstrained.
    pub versions: BTreeMap<String, i32>,
    /// A malformed member must not silently turn a multi-file edit into a partial success.
    pub invalid: bool,
}

impl WorkspaceEdit {
    pub fn is_empty(&self) -> bool {
        !self.invalid && self.edits.values().all(Vec::is_empty) && self.operations.is_empty()
    }
}

fn key_of(uri: &str) -> String {
    path_from_uri(uri).unwrap_or_else(|| uri.to_owned())
}

/// What a workspace edit says, from either its `changes` or its `documentChanges`.
pub fn parse_workspace_edit(edit: &Value) -> WorkspaceEdit {
    let mut parsed = WorkspaceEdit::default();
    parsed.invalid = (edit.get("changes").is_some() && edit.get("documentChanges").is_some())
        || !edit.is_object()
        || edit.get("changes").is_some_and(|v| !v.is_object())
        || edit.get("documentChanges").is_some_and(|v| !v.is_array());
    if let Some(changes) = edit.get("changes").and_then(Value::as_object) {
        for (uri, edits) in changes {
            if let Some(edits) = parse_text_edits(edits) {
                if uri.is_empty() || parsed.edits.insert(key_of(uri), edits).is_some() {
                    parsed.invalid = true;
                }
            } else {
                parsed.invalid = true;
            }
        }
    }
    if let Some(changes) = edit.get("documentChanges").and_then(Value::as_array) {
        for change in changes {
            if let Some(kind) = change.get("kind") {
                let opts = change.get("options");
                if opts.is_some_and(|o| {
                    !o.is_object()
                        || [
                            "overwrite",
                            "ignoreIfExists",
                            "ignoreIfNotExists",
                            "recursive",
                        ]
                        .iter()
                        .any(|k| o.get(*k).is_some_and(|v| !v.is_boolean()))
                }) {
                    parsed.invalid = true;
                }
                let ignore = if kind == "delete" {
                    "ignoreIfNotExists"
                } else {
                    "ignoreIfExists"
                };
                parsed.order.push(WorkspaceStep::Resource {
                    index: parsed.operations.len(),
                    ignore: flag(opts.and_then(|o| o.get(ignore))),
                });
                let valid = match kind.as_str() {
                    Some("create" | "delete") => {
                        text(change.get("uri")).is_some_and(|s| !s.is_empty())
                    }
                    Some("rename") => ["oldUri", "newUri"]
                        .iter()
                        .all(|k| text(change.get(*k)).is_some_and(|s| !s.is_empty())),
                    _ => false,
                };
                if !valid {
                    parsed.invalid = true;
                    continue;
                }
            }
            match text(change.get("kind")) {
                Some("create") => {
                    if let Some(uri) = text(change.get("uri")) {
                        parsed.operations.push(ResourceOperation::Create {
                            uri: uri.to_owned(),
                            overwrite: flag(change.get("options").and_then(|o| o.get("overwrite"))),
                        });
                    }
                }
                Some("rename") => {
                    if let (Some(old), Some(new)) =
                        (text(change.get("oldUri")), text(change.get("newUri")))
                    {
                        parsed.operations.push(ResourceOperation::Rename {
                            old_uri: old.to_owned(),
                            new_uri: new.to_owned(),
                            overwrite: flag(change.get("options").and_then(|o| o.get("overwrite"))),
                        });
                    }
                }
                Some("delete") => {
                    if let Some(uri) = text(change.get("uri")) {
                        parsed.operations.push(ResourceOperation::Delete {
                            uri: uri.to_owned(),
                            recursive: flag(change.get("options").and_then(|o| o.get("recursive"))),
                        });
                    }
                }
                _ => {
                    let uri = change.get("textDocument").and_then(|d| text(d.get("uri")));
                    let edits = change.get("edits").and_then(|edits| {
                        // an annotated edit has the same range and newText
                        parse_text_edits(edits)
                    });
                    if let (Some(uri), Some(edits)) = (uri, edits) {
                        let key = key_of(uri);
                        if let Some(value) = change
                            .pointer("/textDocument/version")
                            .filter(|v| !v.is_null())
                        {
                            if let Some(version) =
                                value.as_i64().and_then(|v| i32::try_from(v).ok())
                            {
                                if parsed
                                    .versions
                                    .insert(key.clone(), version)
                                    .is_some_and(|old| old != version)
                                {
                                    parsed.invalid = true;
                                }
                            } else {
                                parsed.invalid = true;
                            }
                        }
                        parsed.order.push(WorkspaceStep::Text(key.clone()));
                        if uri.is_empty() || parsed.edits.insert(key, edits).is_some() {
                            parsed.invalid = true;
                        }
                    } else {
                        parsed.invalid = true;
                    }
                }
            }
        }
    }
    parsed
}

// ---------------------------------------------------------------------------
// Completion

/// How a completion was asked for, the protocol's `triggerKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionTrigger {
    /// Asked for by the user (control and space).
    Invoked,
    /// A character the server said it completes after, a dot.
    Character(char),
    /// Asked again because the last answer was incomplete.
    Incomplete,
}

/// The parameters of `textDocument/completion`.
pub fn completion_params(
    uri: &str,
    line: u32,
    character: u32,
    trigger: CompletionTrigger,
) -> Value {
    let mut context = Map::new();
    match trigger {
        CompletionTrigger::Invoked => {
            context.insert("triggerKind".into(), json!(1));
        }
        CompletionTrigger::Character(c) => {
            context.insert("triggerKind".into(), json!(2));
            context.insert("triggerCharacter".into(), json!(c.to_string()));
        }
        CompletionTrigger::Incomplete => {
            context.insert("triggerKind".into(), json!(3));
        }
    }
    let mut params = position_params(uri, line, character);
    params["context"] = Value::Object(context);
    params
}

/// One thing a server offered to write at a place, ready for an editor's completion list.
#[derive(Debug, Clone, PartialEq)]
pub struct Completion {
    /// What the list shows.
    pub text: String,
    /// A line about it, its signature or its kind.
    pub detail: String,
    /// What is written when it is picked, `None` when that is [`Completion::text`].
    pub insert_text: Option<String>,
    /// What it takes, to stand right behind [`Completion::text`], such as `(by: int)`.
    pub parameters: String,
    /// What it is or where it comes from, for the end of the row. Falls back to a [`Completion::detail`] the
    /// server gave.
    pub origin: String,
    /// What typing is compared with when that is not [`Completion::text`].
    pub filter: Option<String>,
    /// [`Completion::insert_text`] with its places to fill in, for an item that has some.
    pub snippet: Option<String>,
    /// Characters that take the item when they are typed, and are then written behind it.
    pub commit: String,
    /// Whether the server takes this one for the likeliest.
    pub preselect: bool,
    /// Its documentation as Markdown, may be empty until it is resolved.
    pub documentation: String,
    pub kind: &'static str,
    /// Edits elsewhere in the file that come with it (an import).
    pub additional_edits: Vec<TextEdit>,
    /// Where what is replaced starts and ends when that is not the word being typed.
    pub replacement_start: Option<LspPosition>,
    pub replacement_end: Option<LspPosition>,
    /// The server's own item, kept to resolve it for the documentation, when it can.
    pub resolve_item: Option<Value>,
}

/// What a server offered to complete at a place, in the order it ranks them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Completions {
    pub items: Vec<Completion>,
    /// Whether the server only sent some of it, and wants asking again as more is typed.
    pub incomplete: bool,
}

/// One of a server's completion items made one of the editor's, `None` for one with no label,
/// a snippet the server sorts with a trailing space, or a text edit that does not fit the line.
pub fn parse_completion(
    item: &Value,
    line: u32,
    character: u32,
    word_start: u32,
) -> Option<Completion> {
    let label = text(item.get("label")).filter(|label| !label.is_empty())?;
    // A snippet a server sends whether it was asked for snippets or not, which it sorts with a space after its name
    if text(item.get("sortText")).is_some_and(|sort| sort.ends_with(' ')) {
        return None;
    }

    let mut insert = text(item.get("insertText")).map(str::to_owned);
    let (mut replacement_start, mut replacement_end) = (None, None);
    if let Some(native) = item.get("textEdit").filter(|edit| !edit.is_null()) {
        let new_text = text(native.get("newText"))?;
        // What is behind the caret stays unless the reader asks for it to go.
        let range = native
            .get("range")
            .or_else(|| native.get("insert"))
            .or_else(|| native.get("replace"))?;
        let range = parse_range(range)?;
        if range.start.line != line || range.end.line != line {
            return None;
        }
        let (first, last) = (range.start.character, range.end.character);
        if first > character || last < character {
            return None;
        }
        insert = Some(new_text.to_owned());
        // Ordinary prefix replacements stay reusable as the word grows. Other ranges belong to this version.
        if first != word_start {
            replacement_start = Some(LspPosition::new(line, first));
        }
        if replacement_start.is_some() || last > character {
            replacement_end = Some(LspPosition::new(line, last));
        }
    }

    let mut snippet = None;
    if insert.is_some() && json_i32(item.get("insertTextFormat"), i32::MIN) == 2 {
        snippet = insert.clone().filter(|snippet| snippet.contains('$'));
        insert = insert.map(|snippet| plain_snippet(&snippet));
    }

    let kind = completion_kind_name(json_i32(item.get("kind"), 0));
    let detail = match text(item.get("detail")).filter(|detail| !detail.is_empty()) {
        Some(said) => detail_without(said.split('\n').next().unwrap_or("").trim(), label),
        None => kind.to_owned(),
    };
    let detail = shorten(detail, MOST_DETAIL);
    let beside = |name| {
        text(
            item.get("labelDetails")
                .and_then(|details| details.get(name)),
        )
        .unwrap_or("")
        .trim()
    };
    let origin = match beside("description") {
        // The server says what goes beside the name, and here that there is nothing.
        "" if item.get("labelDetails").is_none() && detail != kind => shorten(detail.clone(), 60),
        said => shorten(said.split('\n').next().unwrap_or("").to_owned(), 60),
    };
    let commit = item.get("commitCharacters").and_then(Value::as_array);
    let commit = commit
        .map(|all| all.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    // serve-d's label says how many overloads in markdown's italics, "(*2 overloads*)"
    let shown = label.replace("(*", "(").replace("*)", ")");

    let mut additional = Vec::new();
    if let Some(extras) = item.get("additionalTextEdits").filter(|e| !e.is_null()) {
        additional = parse_text_edits(extras)?;
    }

    let insert_text = if insert.as_deref() == Some(shown.as_str()) {
        None
    } else {
        insert.or_else(|| (shown != label).then(|| label.to_owned()))
    };
    Some(Completion {
        text: shown,
        detail,
        insert_text,
        parameters: shorten(beside("detail").to_owned(), 80),
        origin,
        filter: text(item.get("filterText"))
            .filter(|filter| *filter != label)
            .map(str::to_owned),
        snippet,
        commit,
        preselect: flag(item.get("preselect")),
        documentation: markdown(item.get("documentation")),
        kind,
        additional_edits: additional,
        replacement_start,
        replacement_end,
        resolve_item: None,
    })
}

/// A server's answer to a completion request, either the list of what can go there or the list
/// and whether that is all of it. `None` for nothing to offer. Items keep their server item for
/// resolving when the server says it resolves ([`ServerCapabilities::resolves_completion`]).
pub fn parse_completions(
    answer: &Value,
    line: u32,
    character: u32,
    word_start: u32,
    resolves: bool,
) -> Option<Completions> {
    let (items, incomplete) = match answer {
        Value::Array(items) => (items, false),
        Value::Object(list) => (
            list.get("items")?.as_array()?,
            flag(list.get("isIncomplete")),
        ),
        _ => return None,
    };
    let mut offered: Vec<(String, Completion)> = Vec::with_capacity(items.len());
    for item in items {
        if let Some(mut completion) = parse_completion(item, line, character, word_start) {
            if resolves {
                completion.resolve_item = Some(item.clone());
            }
            let sort = text(item.get("sortText"))
                .map(str::to_owned)
                .unwrap_or_else(|| completion.text.clone());
            offered.push((sort, completion));
        }
    }
    // In the order the server ranks them, a stable sort so ties stay as they came
    offered.sort_by(|a, b| a.0.cmp(&b.0));
    Some(Completions {
        items: offered
            .into_iter()
            .map(|(_, completion)| completion)
            .collect(),
        incomplete,
    })
}

/// What `completionItem/resolve` added to an item.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompletionDocumentation {
    /// Its declaration, over as many lines as the server gave it.
    pub detail: String,
    /// Markdown.
    pub documentation: String,
    /// Edits elsewhere in the file that come with it (an import), for a server that finds them this late.
    pub additional_edits: Vec<TextEdit>,
}

pub fn parse_completion_resolution(
    resolved: &Value,
) -> Option<CompletionDocumentation> {
    if !resolved.is_object() {
        return None;
    }
    let edits = resolved
        .get("additionalTextEdits")
        .filter(|edits| !edits.is_null());
    Some(CompletionDocumentation {
        detail: text(resolved.get("detail")).unwrap_or("").trim().to_owned(),
        documentation: markdown(resolved.get("documentation")),
        additional_edits: edits.and_then(parse_text_edits).unwrap_or_default(),
    })
}

// ---------------------------------------------------------------------------
// Hover and signatures

/// What the name at a place is, as markdown, `None` for nothing to say.
pub fn parse_hover(answer: &Value) -> Option<String> {
    let said = markdown(answer.get("contents"));
    (!said.is_empty()).then_some(said)
}

/// What the call at a place takes: its signature with the argument being typed picked out. The
/// documentation goes under it when the server has some.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Signature {
    pub text: String,
    /// Where the active parameter is in [`Signature::text`], in characters. A length of 0 for none.
    pub start: usize,
    pub length: usize,
    pub documentation: String,
    pub parameter_documentation: String,
}

/// Every overload of a call the server offered and which one it picked.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SignatureHelp {
    pub signatures: Vec<Signature>,
    pub active: usize,
}

impl SignatureHelp {
    /// The overload the server picked.
    pub fn current(&self) -> Option<&Signature> {
        self.signatures.get(self.active)
    }
}

fn find_chars(haystack: &[char], needle: &[char], from: usize) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    (from..=haystack.len() - needle.len()).find(|&i| haystack[i..].starts_with(needle))
}

// One signature of an answer, `None` for one with no label
fn parse_overload(signature: &Value, help: &Value, fallback_argument: i32) -> Option<Signature> {
    let label = text(signature.get("label")).filter(|label| !label.is_empty())?;
    let chars: Vec<char> = label.chars().collect();
    // The argument from the signature when it says, the help otherwise, and where its name is in
    // the label, by the offsets a server gives or by finding its name
    let argument = json_i32(
        signature
            .get("activeParameter")
            .or_else(|| help.get("activeParameter")),
        fallback_argument,
    );
    let (mut start, mut length) = (0usize, 0usize);
    let mut parameter_documentation = String::new();
    if let Some(parameters) = signature.get("parameters").and_then(Value::as_array) {
        if argument >= 0 && (argument as usize) < parameters.len() {
            let argument = argument as usize;
            parameter_documentation =
                plain_docs(&markdown(parameters[argument].get("documentation")));
            let mut search_from = chars.iter().position(|c| *c == '(').map_or(0, |at| at + 1);
            for (i, parameter) in parameters.iter().enumerate().take(argument + 1) {
                let (mut at, mut count) = (0usize, 0usize);
                match parameter.get("label") {
                    Some(Value::Array(offsets)) if offsets.len() == 2 => {
                        let first = char_index_of_utf16(
                            label,
                            json_i32(offsets.first(), 0).max(0) as usize,
                        );
                        let last =
                            char_index_of_utf16(label, json_i32(offsets.get(1), 0).max(0) as usize);
                        at = first.min(chars.len());
                        count = last.saturating_sub(at).min(chars.len() - at);
                    }
                    Some(Value::String(name)) if !name.is_empty() => {
                        let needle: Vec<char> = name.chars().collect();
                        if let Some(found) =
                            find_chars(&chars, &needle, search_from.min(chars.len()))
                        {
                            (at, count) = (found, needle.len());
                        }
                    }
                    _ => {}
                }
                // Repeated labels belong to successive parameters, including after an offset-labelled parameter
                if count > 0 {
                    search_from = search_from.max(at + count);
                }
                if i == argument {
                    (start, length) = (at, count);
                }
            }
        }
    }
    Some(Signature {
        text: label.to_owned(),
        start,
        length,
        documentation: plain_docs(&markdown(signature.get("documentation"))),
        parameter_documentation,
    })
}

/// What a `signatureHelp` answer comes to: the signature the server picked with every overload
/// alongside it, each with the argument being typed picked out. `None` for one that says nothing.
pub fn parse_signature_help(answer: &Value, fallback_argument: i32) -> Option<SignatureHelp> {
    let signatures = answer
        .get("signatures")?
        .as_array()
        .filter(|s| !s.is_empty())?;
    let which =
        (json_i32(answer.get("activeSignature"), 0).max(0) as usize).min(signatures.len() - 1);
    let mut overloads = Vec::with_capacity(signatures.len());
    let mut active = 0;
    for (i, signature) in signatures.iter().enumerate() {
        match parse_overload(signature, answer, fallback_argument) {
            Some(read) => {
                if i == which {
                    active = overloads.len();
                }
                overloads.push(read);
            }
            None if i == which => return None,
            None => {}
        }
    }
    Some(SignatureHelp {
        signatures: overloads,
        active,
    })
}

fn char_index_of_utf16(text: &str, units: usize) -> usize {
    let mut seen = 0;
    for (index, c) in text.chars().enumerate() {
        if seen >= units {
            return index;
        }
        seen += c.len_utf16();
    }
    text.chars().count()
}

// ---------------------------------------------------------------------------
// Places

/// A place in a file a server pointed at.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Place {
    /// A path for a file on the disk, otherwise the server's own URI (csharp-ls's `csharp:/` for
    /// a name of the framework, whose text is asked for with `csharp/metadata`).
    pub path: String,
    pub range: LspRange,
}

impl Place {
    /// Whether it is a file on the disk.
    pub fn on_disk(&self) -> bool {
        is_on_disk(&self.path)
    }

    pub fn uri(&self) -> String {
        if self.on_disk() {
            file_uri(&self.path)
        } else {
            self.path.clone()
        }
    }
}

fn place_of(uri: &str, range: &Value, anywhere: bool) -> Option<Place> {
    let range = parse_range(range)?;
    let path = match path_from_uri(uri) {
        Some(path) => path,
        None if anywhere => uri.to_owned(),
        None => return None,
    };
    Some(Place { path, range })
}

/// Where a server pointed: a location, a list of them, or links with a target selection. Places
/// that are not files on the disk are left out unless `anywhere`.
pub fn parse_places(answer: &Value, anywhere: bool) -> Vec<Place> {
    let one = |value: &Value| -> Option<Place> {
        if let Some(uri) = text(value.get("targetUri")) {
            let range = value
                .get("targetSelectionRange")
                .or_else(|| value.get("targetRange"))?;
            return place_of(uri, range, anywhere);
        }
        place_of(text(value.get("uri"))?, value.get("range")?, anywhere)
    };
    match answer {
        Value::Array(list) => list.iter().filter_map(one).collect(),
        Value::Object(_) => one(answer).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// The parameters of `textDocument/references`.
pub fn references_params(uri: &str, line: u32, character: u32, include_declaration: bool) -> Value {
    let mut params = position_params(uri, line, character);
    params["context"] = json!({ "includeDeclaration": include_declaration });
    params
}

// ---------------------------------------------------------------------------
// Symbols

/// Something a file declares: its name, what kind of thing it is, more about it, where, and what
/// it declares inside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub kind: &'static str,
    pub detail: String,
    pub line: u32,
    pub character: u32,
    /// The line the whole of it starts on, its attributes and all.
    pub start_line: u32,
    pub children: Vec<Symbol>,
}

/// What kind of thing a symbol is, by the protocol's numbers, the way a codicon is named (symbol-class).
pub fn symbol_kind_of(kind: i32) -> &'static str {
    match kind {
        1 => "file",
        2 => "module",
        3 => "namespace",
        4 => "package",
        5 => "class",
        6 => "method",
        7 => "property",
        8 => "field",
        9 => "constructor",
        10 => "enum",
        11 => "interface",
        12 => "function",
        13 => "variable",
        14 => "constant",
        15 => "string",
        16 => "number",
        17 => "boolean",
        18 => "array",
        19 => "object",
        20 => "key",
        21 => "null",
        22 => "enum-member",
        23 => "struct",
        24 => "event",
        25 => "operator",
        26 => "type-parameter",
        _ => "misc",
    }
}

// Deepest tree of symbols read, a server that nests further is cut off
const MOST_SYMBOL_DEPTH: usize = 64;

// One of the tree kind, with what is inside it
fn parse_tree_symbol(symbol: &Value, depth: usize) -> Symbol {
    let start_of = |range: Option<&Value>| {
        let start = range.and_then(|r| r.get("start"));
        (
            json_i32(start.and_then(|s| s.get("line")), 0).max(0) as u32,
            json_i32(start.and_then(|s| s.get("character")), 0).max(0) as u32,
        )
    };
    let (line, character) = start_of(symbol.get("selectionRange").or_else(|| symbol.get("range")));
    let start_line = symbol
        .get("range")
        .map_or(line, |whole| start_of(Some(whole)).0.min(line));
    let children = match symbol.get("children").and_then(Value::as_array) {
        Some(children) if depth < MOST_SYMBOL_DEPTH => children
            .iter()
            .filter(|child| child.is_object())
            .map(|child| parse_tree_symbol(child, depth + 1))
            .collect(),
        _ => Vec::new(),
    };
    Symbol {
        name: text(symbol.get("name")).unwrap_or("").to_owned(),
        kind: symbol_kind_of(json_i32(symbol.get("kind"), 0)),
        detail: text(symbol.get("detail")).unwrap_or("").to_owned(),
        line,
        character,
        start_line,
        children,
    }
}

/// What a file declares, its types with their members inside them, from either shape of
/// `textDocument/documentSymbol`. A server that says them in a flat list has them put inside what it
/// says they are in (inside the last of that name before it). `None` for an answer that is no list.
pub fn parse_symbols(answer: &Value) -> Option<Vec<Symbol>> {
    let list: Vec<&Value> = answer
        .as_array()?
        .iter()
        .filter(|s| s.is_object())
        .collect();
    // The tree of them, DocumentSymbol, has a range of its own and children
    if list
        .first()
        .is_some_and(|first| first.get("location").is_none())
    {
        return Some(
            list.into_iter()
                .map(|symbol| parse_tree_symbol(symbol, 0))
                .collect(),
        );
    }

    // The flat kind, SymbolInformation, says the name of what it is in
    struct Flat {
        symbol: Symbol,
        parent: Option<usize>,
    }
    let mut flats: Vec<Flat> = Vec::new();
    let mut by_name: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for flat in list {
        let Some(range) = flat.get("location").and_then(|l| l.get("range")) else {
            continue;
        };
        let start = range.get("start");
        let name = text(flat.get("name")).unwrap_or("").to_owned();
        let container = text(flat.get("containerName")).unwrap_or("").to_owned();
        let parent = (!container.is_empty())
            .then(|| by_name.get(&container).copied())
            .flatten();
        by_name.insert(name.clone(), flats.len());
        flats.push(Flat {
            symbol: Symbol {
                name,
                kind: symbol_kind_of(json_i32(flat.get("kind"), 0)),
                detail: container,
                line: json_i32(start.and_then(|s| s.get("line")), 0).max(0) as u32,
                character: json_i32(start.and_then(|s| s.get("character")), 0).max(0) as u32,
                start_line: json_i32(start.and_then(|s| s.get("line")), 0).max(0) as u32,
                children: Vec::new(),
            },
            parent,
        });
    }
    // Parents come before their children, so the last is gathered into its parent first
    let mut roots = Vec::new();
    let parents: Vec<Option<usize>> = flats.iter().map(|f| f.parent).collect();
    let mut symbols: Vec<Option<Symbol>> = flats.into_iter().map(|f| Some(f.symbol)).collect();
    for index in (0..symbols.len()).rev() {
        let Some(symbol) = symbols[index].take() else {
            continue;
        };
        match parents[index] {
            Some(parent) => {
                if let Some(parent) = symbols[parent].as_mut() {
                    parent.children.insert(0, symbol);
                }
            }
            None => roots.push(symbol),
        }
    }
    roots.reverse();
    Some(roots)
}

// ---------------------------------------------------------------------------
// Rename, formatting and actions

/// What `textDocument/prepareRename` said: the range a rename would change and the name in it.
/// `range` is `None` when the server only said the place can be renamed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamePreparation {
    pub range: Option<LspRange>,
    pub placeholder: Option<String>,
}

pub fn parse_prepare_rename(answer: &Value) -> Option<RenamePreparation> {
    if !answer.is_object() {
        return None;
    }
    if let Some(default) = answer.get("defaultBehavior").and_then(Value::as_bool) {
        return default.then_some(RenamePreparation {
            range: None,
            placeholder: None,
        });
    }
    let range = answer.get("range").unwrap_or(answer);
    let parsed = parse_range(range)?;
    if parsed.start == parsed.end {
        return None;
    }
    Some(RenamePreparation {
        range: Some(parsed),
        placeholder: text(answer.get("placeholder")).map(str::to_owned),
    })
}

pub fn rename_params(uri: &str, line: u32, character: u32, new_name: &str) -> Value {
    let mut params = position_params(uri, line, character);
    params["newName"] = json!(new_name);
    params
}

pub fn formatting_params(uri: &str, tab_size: u32, insert_spaces: bool) -> Value {
    json!({
        "textDocument": { "uri": uri },
        "options": { "tabSize": tab_size, "insertSpaces": insert_spaces },
    })
}

pub fn range_formatting_params(
    uri: &str,
    range: LspRange,
    tab_size: u32,
    insert_spaces: bool,
) -> Value {
    let mut params = formatting_params(uri, tab_size, insert_spaces);
    params["range"] = range_json(range);
    params
}

/// A fix or a refactoring a server offers at a place.
#[derive(Debug, Clone, PartialEq)]
pub struct CodeAction {
    pub title: String,
    /// Whether the server would pick it first.
    pub preferred: bool,
    pub edit: WorkspaceEdit,
    /// A command of the server's to run after the edits (what some fixes are instead of edits).
    pub command: Option<Value>,
    pub kind: String,
    /// The server's own action when it has to be resolved for its edit.
    pub resolve_item: Option<Value>,
}

impl CodeAction {
    /// Whether it fixes something wrong (a quick fix, or one the server says to prefer) rather than refactors.
    pub fn fixes(&self) -> bool {
        self.preferred || self.kind.starts_with("quickfix")
    }
}

/// One code action of a server, `None` for one without a title or one the server marked disabled.
pub fn parse_code_action(action: &Value) -> Option<CodeAction> {
    let title = text(action.get("title")).filter(|title| !title.is_empty())?;
    if action.get("disabled").is_some_and(|d| !d.is_null()) {
        return None;
    }
    let edit = action
        .get("edit")
        .filter(|edit| edit.is_object())
        .map(parse_workspace_edit)
        .unwrap_or_default();
    let command = match action.get("command") {
        Some(Value::String(_)) => Some(action.clone()),
        Some(Value::Null) | None => None,
        Some(command) => Some(command.clone()),
    };
    Some(CodeAction {
        title: title.trim_end_matches('.').to_owned(),
        preferred: flag(action.get("isPreferred")),
        edit,
        command,
        kind: text(action.get("kind")).unwrap_or("").to_owned(),
        resolve_item: None,
    })
}

/// The actions of a `textDocument/codeAction` answer, preferred ones first, those with nothing to
/// do and nothing to resolve left out. With `only` set a kind outside it is left out too.
pub fn parse_code_actions(answer: &Value, only: Option<&str>, resolves: bool) -> Vec<CodeAction> {
    let Some(list) = answer.as_array() else {
        return Vec::new();
    };
    let mut actions = Vec::new();
    for item in list {
        let Some(mut action) = parse_code_action(item) else {
            continue;
        };
        if let Some(only) = only {
            let nested = format!("{only}.");
            if action.kind != only && !action.kind.starts_with(&nested) {
                continue;
            }
        }
        if !item.get("command").is_some_and(Value::is_string)
            && item.get("edit").is_none()
            && resolves
        {
            action.resolve_item = Some(item.clone());
        }
        if !action.edit.is_empty() || action.command.is_some() || action.resolve_item.is_some() {
            actions.push(action);
        }
    }
    // preferred first, a stable sort
    actions.sort_by_key(|action| !action.preferred);
    actions
}

/// The parameters of `textDocument/codeAction`: the range, what the server said is wrong on the
/// lines it covers (as it said it, which it goes by for its fixes), and optionally one kind.
pub fn code_action_params(
    uri: &str,
    range: LspRange,
    raw_diagnostics: &[Value],
    only: Option<&str>,
) -> Value {
    let wrong: Vec<&Value> = raw_diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic
                .get("range")
                .and_then(parse_range)
                .is_some_and(|r| r.start.line <= range.end.line && r.end.line >= range.start.line)
        })
        .collect();
    let mut context = json!({ "diagnostics": wrong });
    if let Some(only) = only {
        context["only"] = json!([only]);
    }
    json!({
        "textDocument": { "uri": uri },
        "range": range_json(range),
        "context": context,
    })
}

/// The parameters of `workspace/executeCommand` for a command a code action carried.
pub fn execute_command_params(command: &Value) -> Option<Value> {
    let name = text(command.get("command")).filter(|name| !name.is_empty())?;
    let mut params = json!({ "command": name });
    if let Some(arguments) = command.get("arguments").filter(|a| a.is_array()) {
        params["arguments"] = arguments.clone();
    }
    Some(params)
}

// ---------------------------------------------------------------------------
// Diagnostics

/// One thing a server says is wrong, as an editor underlines it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeDiagnostic {
    pub line: u32,
    pub column: u32,
    /// Characters to underline: to the end of the range on one line, else to column 200.
    pub length: u32,
    /// The server's message, with its code after it in brackets when it has one.
    pub message: String,
    /// Anything that is not an error.
    pub warning: bool,
    /// Information and hints, drawn quieter than a warning.
    pub hint: bool,
    pub deprecated: bool,
    pub related: Vec<Place>,
    pub documentation_url: Option<String>,
    /// Which tool says so, such as `rustc`. Empty when the server doesn't tell.
    pub source: String,
}

/// What a `publishDiagnostics` (or a pulled report) says as underlines. Entries with no message,
/// roslyn's markers for its code fixes, are left out, they have nothing to show.
pub fn parse_diagnostics(diagnostics: &Value) -> Vec<CodeDiagnostic> {
    let Some(list) = diagnostics.as_array() else {
        return Vec::new();
    };
    let mut found = Vec::with_capacity(list.len());
    for diagnostic in list {
        let Some(range) = diagnostic.get("range").and_then(parse_range) else {
            continue;
        };
        let (line, column) = (range.start.line, range.start.character);
        let length = if range.end.line == line {
            range.end.character.saturating_sub(column).max(1)
        } else {
            200u32.saturating_sub(column).max(1)
        };
        let severity = json_i32(diagnostic.get("severity"), 1);
        let mut message = text(diagnostic.get("message")).unwrap_or("").to_owned();
        if message.trim().is_empty() {
            continue;
        }
        let code = match diagnostic.get("code") {
            Some(Value::String(code)) if !code.is_empty() => Some(code.clone()),
            Some(Value::Number(code)) => Some(code.to_string()),
            _ => None,
        };
        if let Some(code) = &code {
            message = format!("{message} ({code})");
        }
        let tagged = diagnostic
            .get("tags")
            .and_then(Value::as_array)
            .is_some_and(|tags| tags.iter().any(|tag| json_i32(Some(tag), 0) == 2));
        // csharp-ls doesn't tag them, so C#'s own codes for using something [Obsolete] count too
        let deprecated = tagged || matches!(code.as_deref(), Some("CS0612" | "CS0618" | "CS0619"));
        let related = diagnostic
            .get("relatedInformation")
            .and_then(Value::as_array)
            .map(|related| {
                related
                    .iter()
                    .filter_map(|info| {
                        let location = info.get("location")?;
                        place_of(text(location.get("uri"))?, location.get("range")?, true)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let documentation_url = text(
            diagnostic
                .get("codeDescription")
                .and_then(|d| d.get("href")),
        )
        .filter(|href| href.starts_with("https://") || href.starts_with("http://"))
        .map(str::to_owned);
        found.push(CodeDiagnostic {
            line,
            column,
            length,
            message,
            warning: severity != 1,
            hint: severity >= 3,
            deprecated,
            related,
            documentation_url,
            source: text(diagnostic.get("source")).unwrap_or_default().to_owned(),
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_declaration_reaches_the_card_whole_and_the_list_in_short() {
        let declared = "(field: field, to: dynamic, time: duration, ease?: choice): Task<bool>";
        let read = |item: Value| parse_completion(&item, 0, 5, 0).expect("a suggestion");
        let one = read(json!({ "label": "tween", "detail": format!("tween{declared}") }));
        assert_eq!(one.detail, declared);
        assert!(one.origin.chars().count() == 60 && one.origin.ends_with('\u{2026}'), "{}", one.origin);
        let endless = read(json!({ "label": "all", "detail": "word ".repeat(400) }));
        assert_eq!(endless.detail.chars().count(), MOST_DETAIL);
    }
}
