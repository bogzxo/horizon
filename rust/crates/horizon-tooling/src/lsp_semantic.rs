//! A language server's semantic tokens made into what an editor colours names
//! by. The protocol sends them as five numbers a token, each place counted from
//! the one before (the line from the last token's line, the start from its start
//! when they are on the same line), then the length, the token's type as an
//! index into the legend the server gave as it started, and its modifiers as
//! bits of the legend's other list. Mirrors `LanguageServerSemantics` and
//! `LanguageServer.Semantic`: the standard types are mapped, and the ones Roslyn
//! and csharp-ls send of their own (field, constant, extension method, record,
//! delegate, static symbol, the "class name" style of Roslyn's classifications).
//!
//! Besides whole files and ranges, a server that offers deltas is asked for
//! what changed since the last answer ([`SemanticUpdate`], [`apply_edits`]).
//! Columns are in the encoding the server counts in; [`reencode_spans`] makes
//! them another (see [`crate::lsp_encoding`]).

use std::ops::{BitOr, BitOrAssign};

use serde_json::{Value, json};

use crate::lsp::PositionEncodingKind;
use crate::lsp_encoding::convert_span;

/// The token types the client says it knows, the protocol's own and the custom ones mapped below.
pub const TOKEN_TYPES: &[&str] = &[
    "namespace",
    "type",
    "class",
    "enum",
    "interface",
    "struct",
    "typeParameter",
    "parameter",
    "variable",
    "property",
    "enumMember",
    "event",
    "function",
    "method",
    "macro",
    "keyword",
    "modifier",
    "comment",
    "string",
    "number",
    "regexp",
    "operator",
    "decorator",
    "label",
    "field",
    "constant",
    "extensionMethod",
    "record",
    "recordStruct",
    "delegate",
    "staticSymbol",
    "local",
    "template",
    "alias",
    "union",
];

/// The token modifiers the client says it knows.
pub const TOKEN_MODIFIERS: &[&str] = &[
    "declaration",
    "definition",
    "readonly",
    "static",
    "deprecated",
    "abstract",
    "async",
    "modification",
    "documentation",
    "defaultLibrary",
    "mutable",
    "immutable",
    "const",
];

/// The most numbers one answer may have. A server that sends more is not believed: five numbers a
/// token, a million tokens.
pub const MOST_TOKEN_DATA: usize = 5_000_000;

/// The client's side of it, said as it starts: both ways of asking, the whole file (and what
/// changed since) and a range.
pub fn client_capabilities() -> Value {
    json!({
        "dynamicRegistration": false,
        "requests": { "range": true, "full": { "delta": true } },
        "tokenTypes": TOKEN_TYPES,
        "tokenModifiers": TOKEN_MODIFIERS,
        "formats": ["relative"],
        "overlappingTokenSupport": false,
        "multilineTokenSupport": false,
        "serverCancelSupport": false,
        "augmentsSyntaxTokens": true
    })
}

/// What a name is rather than what it looks like, the way ReSharper colours identifiers. What a
/// grammar colours fine already (keywords, texts, comments, numbers, operators) is not a kind here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SemanticKind {
    Namespace,
    Class,
    Record,
    Struct,
    Interface,
    Enum,
    EnumMember,
    Delegate,
    TypeParameter,
    Method,
    ExtensionMethod,
    Property,
    Field,
    NamedConstant,
    Event,
    Local,
    Parameter,
    Label,
}

/// What else is true of a name besides what kind it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SemanticModifiers(pub u8);

impl SemanticModifiers {
    pub const NONE: Self = Self(0);
    pub const STATIC: Self = Self(1);
    pub const READONLY: Self = Self(2);
    /// A local or a parameter that is given a new value somewhere after it is made.
    pub const MUTABLE: Self = Self(4);
    /// Obsolete, there is something newer to use.
    pub const DEPRECATED: Self = Self(8);
    /// The name being made here rather than used.
    pub const DECLARATION: Self = Self(16);

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

impl BitOr for SemanticModifiers {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for SemanticModifiers {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// A name somewhere in a file and what it is, for an editor to lay over the grammar's colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SemanticSpan {
    /// The line, from 0.
    pub line: u32,
    /// Where on it it starts, in the encoding the server counts in.
    pub start: u32,
    pub length: u32,
    pub kind: SemanticKind,
    pub modifiers: SemanticModifiers,
}

/// The numbers a server's tokens are in, once, in its capabilities.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SemanticLegend {
    pub types: Vec<String>,
    pub modifiers: Vec<String>,
}

/// What a server said it does of semantic tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticProvider {
    pub legend: SemanticLegend,
    /// The whole file can be asked for.
    pub full: bool,
    /// What changed since the last answer can be asked for.
    pub delta: bool,
    /// A range can be asked for.
    pub range: bool,
}

impl SemanticProvider {
    /// Reads `semanticTokensProvider` of a server's capabilities. `None` for a server that does not
    /// do them or says no types.
    pub fn from_capabilities(capabilities: &Value) -> Option<Self> {
        let provider = capabilities.get("semanticTokensProvider")?;
        let legend = provider.get("legend")?;
        let names = |key: &str| -> Vec<String> {
            legend
                .get(key)
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .map(|each| each.as_str().unwrap_or("").to_owned())
                        .collect()
                })
                .unwrap_or_default()
        };
        let types = names("tokenTypes");
        if types.is_empty() {
            return None;
        }
        // full is true or says whether it does deltas, either way the whole file can be asked for
        let (full, delta) = match provider.get("full") {
            Some(Value::Object(options)) => (
                true,
                options
                    .get("delta")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            ),
            Some(Value::Bool(on)) => (*on, false),
            _ => (false, false),
        };
        Some(Self {
            legend: SemanticLegend {
                types,
                modifiers: names("tokenModifiers"),
            },
            full,
            delta,
            range: provider
                .get("range")
                .is_some_and(|r| !r.is_null() && *r != Value::Bool(false)),
        })
    }
}

/// What a server answered with: the numbers, and the id to ask what changed since by.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SemanticTokens {
    pub result_id: Option<String>,
    pub data: Vec<u32>,
}

/// A change of a server's last numbers: at `start`, `delete_count` numbers go and `data` comes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticTokensEdit {
    pub start: usize,
    pub delete_count: usize,
    pub data: Vec<u32>,
}

/// What a server answered to a request for what changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SemanticUpdate {
    Full(SemanticTokens),
    Delta {
        result_id: Option<String>,
        edits: Vec<SemanticTokensEdit>,
    },
}

fn numbers(list: &Value) -> Option<Vec<u32>> {
    let list = list.as_array()?;
    if list.len() > MOST_TOKEN_DATA {
        return None;
    }
    Some(
        list.iter()
            .map(|value| match value {
                Value::Number(number) => number
                    .as_u64()
                    .map(|n| n.min(u32::MAX as u64) as u32)
                    .or_else(|| {
                        number
                            .as_f64()
                            .map(|f| f.max(0.0).min(u32::MAX as f64) as u32)
                    })
                    .unwrap_or(0),
                _ => 0,
            })
            .collect(),
    )
}

/// The numbers of a `textDocument/semanticTokens/full` or `/range` answer.
pub fn parse_tokens(answer: &Value) -> Option<SemanticTokens> {
    Some(SemanticTokens {
        result_id: answer
            .get("resultId")
            .and_then(Value::as_str)
            .map(str::to_owned),
        data: numbers(answer.get("data")?)?,
    })
}

/// The answer to `textDocument/semanticTokens/full/delta`, either the changes or the whole of it.
pub fn parse_update(answer: &Value) -> Option<SemanticUpdate> {
    let Some(edits) = answer.get("edits").and_then(Value::as_array) else {
        return parse_tokens(answer).map(SemanticUpdate::Full);
    };
    let mut parsed = Vec::with_capacity(edits.len().min(1024));
    for edit in edits.iter().take(MOST_TOKEN_DATA) {
        parsed.push(SemanticTokensEdit {
            start: edit.get("start")?.as_u64()? as usize,
            delete_count: edit.get("deleteCount")?.as_u64()? as usize,
            data: edit.get("data").map_or(Some(Vec::new()), numbers)?,
        });
    }
    Some(SemanticUpdate::Delta {
        result_id: answer
            .get("resultId")
            .and_then(Value::as_str)
            .map(str::to_owned),
        edits: parsed,
    })
}

/// The numbers after a server's edits, all of them against the numbers before. `None` when they
/// do not fit (overlap, run past the end, or make more than [`MOST_TOKEN_DATA`]), when the whole
/// has to be asked for again.
pub fn apply_edits(previous: &[u32], edits: &[SemanticTokensEdit]) -> Option<Vec<u32>> {
    let mut order: Vec<&SemanticTokensEdit> = edits.iter().collect();
    order.sort_by_key(|edit| edit.start);
    let mut out = Vec::with_capacity(previous.len());
    let mut at = 0usize;
    for edit in order {
        let end = edit.start.checked_add(edit.delete_count)?;
        if edit.start < at || end > previous.len() {
            return None;
        }
        out.extend_from_slice(&previous[at..edit.start]);
        out.extend_from_slice(&edit.data);
        at = end;
        if out.len() > MOST_TOKEN_DATA {
            return None;
        }
    }
    out.extend_from_slice(&previous[at..]);
    (out.len() <= MOST_TOKEN_DATA).then_some(out)
}

/// What the last answer for a file was, to ask what changed since by.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SemanticTokensState {
    pub result_id: Option<String>,
    pub data: Vec<u32>,
}

impl SemanticTokensState {
    /// Takes in an update. The numbers after it, `None` when a delta did not fit the numbers kept
    /// (the state is dropped then, the whole is asked for again).
    pub fn update(&mut self, update: SemanticUpdate) -> Option<&[u32]> {
        match update {
            SemanticUpdate::Full(tokens) => {
                self.result_id = tokens.result_id;
                self.data = tokens.data;
            }
            SemanticUpdate::Delta { result_id, edits } => match apply_edits(&self.data, &edits) {
                Some(data) => {
                    self.result_id = result_id;
                    self.data = data;
                }
                None => {
                    *self = Self::default();
                    return None;
                }
            },
        }
        Some(&self.data)
    }
}

/// The parameters of `textDocument/semanticTokens/full`.
pub fn full_params(uri: &str) -> Value {
    json!({ "textDocument": { "uri": uri } })
}

/// The parameters of `textDocument/semanticTokens/full/delta`.
pub fn delta_params(uri: &str, previous_result_id: &str) -> Value {
    json!({ "textDocument": { "uri": uri }, "previousResultId": previous_result_id })
}

/// The parameters of a request for the lines of a file, for a server that only answers a range.
pub fn range_params(uri: &str, line_count: u32) -> Value {
    json!({
        "textDocument": { "uri": uri },
        "range": {
            "start": { "line": 0, "character": 0 },
            "end": { "line": line_count, "character": 0 }
        }
    })
}

/// The modifiers a token's bits say, by the legend's names.
pub fn modifiers_of(bits: u32, modifiers: &[String]) -> SemanticModifiers {
    let mut with = SemanticModifiers::NONE;
    for (bit, name) in modifiers.iter().enumerate().take(31) {
        if bits >> bit == 0 {
            break;
        }
        if bits & (1 << bit) == 0 {
            continue;
        }
        with |= match name.as_str() {
            "static" => SemanticModifiers::STATIC,
            "readonly" | "immutable" | "const" => SemanticModifiers::READONLY,
            "deprecated" => SemanticModifiers::DEPRECATED,
            "declaration" | "definition" => SemanticModifiers::DECLARATION,
            "mutable" | "modification" => SemanticModifiers::MUTABLE,
            _ => SemanticModifiers::NONE,
        };
    }
    with
}

// A token type as one word in lower case without Roslyn's " name" on the end, "extension method name" is extensionmethod
fn normalised(kind: &str) -> String {
    let mut word: String = kind
        .chars()
        .filter(|c| c.is_alphabetic())
        .take(64)
        .flat_map(char::to_lowercase)
        .collect();
    if word.len() > 4 && word.ends_with("name") {
        word.truncate(word.len() - 4);
    }
    word
}

/// The kind a token type is and anything it says besides: `None` for a type that is not a name (a
/// keyword, a comment) or one that only says something about a name (a static symbol).
pub fn kind_of(token_type: &str) -> (Option<SemanticKind>, SemanticModifiers) {
    let name = normalised(token_type);
    let kind = match name.as_str() {
        "namespace" | "module" | "package" => Some(SemanticKind::Namespace),
        "class" | "type" | "template" | "alias" | "typealias" | "typedef" | "concept" => {
            Some(SemanticKind::Class)
        }
        "record" | "recordclass" | "recordstruct" => Some(SemanticKind::Record),
        "struct" | "union" => Some(SemanticKind::Struct),
        "interface" => Some(SemanticKind::Interface),
        "enum" => Some(SemanticKind::Enum),
        "enummember" => Some(SemanticKind::EnumMember),
        "delegate" => Some(SemanticKind::Delegate),
        "typeparameter" => Some(SemanticKind::TypeParameter),
        "method" | "function" | "member" => Some(SemanticKind::Method),
        "extensionmethod" => Some(SemanticKind::ExtensionMethod),
        "property" => Some(SemanticKind::Property),
        "field" => Some(SemanticKind::Field),
        "constant" => Some(SemanticKind::NamedConstant),
        "event" => Some(SemanticKind::Event),
        "variable" | "local" => Some(SemanticKind::Local),
        "parameter" => Some(SemanticKind::Parameter),
        "label" => Some(SemanticKind::Label),
        _ => None,
    };
    if name == "staticsymbol" {
        return (None, SemanticModifiers::STATIC);
    }
    (kind, SemanticModifiers::NONE)
}

/// The spans a server's numbers come to, with its legend. A token of a type that is not a name is
/// left out, a static symbol (Roslyn sends one on top of the name it is about) goes onto that name
/// as static. Numbers that run out half way through a token are the end of it.
pub fn decode(data: &[u32], legend: &SemanticLegend) -> Vec<SemanticSpan> {
    let mut found: Vec<SemanticSpan> = Vec::with_capacity(data.len() / 5);
    let (mut line, mut start) = (0u32, 0u32);
    // A modifier with no kind of its own waiting for the name at the same place
    let mut pending: Option<(u32, u32, u32, SemanticModifiers)> = None;

    for token in data.chunks_exact(5) {
        let (delta_line, delta_start, length, kind_index, bits) =
            (token[0], token[1], token[2], token[3] as usize, token[4]);
        line = line.saturating_add(delta_line);
        start = if delta_line == 0 {
            start.saturating_add(delta_start)
        } else {
            delta_start
        };
        if length == 0 || kind_index >= legend.types.len() {
            continue;
        }

        let mut with = modifiers_of(bits, &legend.modifiers);
        let (kind, extra) = kind_of(&legend.types[kind_index]);
        with |= extra;

        let Some(named) = kind else {
            if extra.is_empty() {
                continue;
            }
            // A static symbol after its name, or before it
            match found.last_mut() {
                Some(last) if last.line == line && last.start == start && last.length == length => {
                    last.modifiers |= extra;
                }
                _ => pending = Some((line, start, length, extra)),
            }
            continue;
        };

        // Only a local or a parameter is mutable the way ReSharper means it, a property written to is just written to
        if !matches!(named, SemanticKind::Local | SemanticKind::Parameter) {
            with = with.without(SemanticModifiers::MUTABLE);
        }
        if let Some((l, s, n, waiting)) = pending {
            if l == line && s == start && n == length {
                with |= waiting;
            }
        }
        pending = None;

        // The same place said twice, the second is the more particular
        match found.last_mut() {
            Some(before)
                if before.line == line && before.start == start && before.length == length =>
            {
                *before = SemanticSpan {
                    line,
                    start,
                    length,
                    kind: named,
                    modifiers: before.modifiers | with,
                };
            }
            _ => found.push(SemanticSpan {
                line,
                start,
                length,
                kind: named,
                modifiers: with,
            }),
        }
    }
    found
}

/// Spans counted in one encoding counted in another. `line_text` gives the text of a line (from 0),
/// a line it has none for keeps its columns.
pub fn reencode_spans<'a>(
    spans: &mut [SemanticSpan],
    mut line_text: impl FnMut(u32) -> Option<&'a str>,
    from: PositionEncodingKind,
    to: PositionEncodingKind,
) {
    if from == to {
        return;
    }
    for span in spans {
        if let Some(text) = line_text(span.line) {
            let (start, length) = convert_span(text, span.start, span.length, from, to);
            span.start = start;
            span.length = length;
        }
    }
}
