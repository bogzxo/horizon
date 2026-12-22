//! What an editor asks a language server about the code beyond completion and
//! hover: workspace symbols, folding ranges, code lenses, inlay hints, call and
//! type hierarchies, document highlights, selection ranges and formatting as
//! it is typed. Mirrors the matching partials of Horizon.Tooling's
//! `LanguageServer`. Parsers are tolerant, a malformed entry is left out.

use serde_json::{Value, json};

use crate::json_numbers::json_i32;
use crate::lsp::{LspPosition, LspRange};
use crate::lsp_features::{Place, parse_range, symbol_kind_of};
use crate::lsp_sync::path_from_uri;

fn text(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

// ---------------------------------------------------------------------------
// Workspace symbols

/// Something the workspace declares, found by name (`workspace/symbol`).
#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceSymbol {
    pub name: String,
    pub kind: &'static str,
    /// What it is in, when the server says.
    pub container: String,
    pub uri: String,
    /// Where it is. `None` for a symbol the server only said the file of, which `workspaceSymbol/resolve`
    /// answers with the range when the server resolves them.
    pub place: Option<Place>,
    /// The server's own symbol, to resolve it by.
    pub raw: Value,
}

/// The parameters of `workspace/symbol`.
pub fn workspace_symbol_params(query: &str) -> Value {
    json!({ "query": query })
}

/// The symbols of a `workspace/symbol` answer (`SymbolInformation` or `WorkspaceSymbol`). At most `limit`.
pub fn parse_workspace_symbols(answer: &Value, limit: usize) -> Vec<WorkspaceSymbol> {
    let Some(list) = answer.as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|symbol| {
            let name = text(symbol.get("name")).filter(|name| !name.is_empty())?;
            let location = symbol.get("location")?;
            let uri = text(location.get("uri"))?;
            let place = location
                .get("range")
                .and_then(parse_range)
                .map(|range| Place {
                    path: path_from_uri(uri).unwrap_or_else(|| uri.to_owned()),
                    range,
                });
            Some(WorkspaceSymbol {
                name: name.to_owned(),
                kind: symbol_kind_of(json_i32(symbol.get("kind"), 0)),
                container: text(symbol.get("containerName")).unwrap_or("").to_owned(),
                uri: uri.to_owned(),
                place,
                raw: symbol.clone(),
            })
        })
        .take(limit)
        .collect()
}

/// A resolved `WorkspaceSymbol`'s place, when it now has a range.
pub fn parse_resolved_symbol(resolved: &Value) -> Option<Place> {
    let location = resolved.get("location")?;
    let uri = text(location.get("uri"))?;
    Some(Place {
        path: path_from_uri(uri).unwrap_or_else(|| uri.to_owned()),
        range: parse_range(location.get("range")?)?,
    })
}

// ---------------------------------------------------------------------------
// Folding

/// A stretch of lines that folds.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FoldingRange {
    pub start: u32,
    pub end: u32,
    pub kind: Option<String>,
}

fn ordered(mut ranges: Vec<FoldingRange>) -> Vec<FoldingRange> {
    ranges.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    ranges.dedup();
    ranges
}

/// The ranges of a `textDocument/foldingRange` answer, those that start and end inside a file of
/// `line_count` lines and span more than a line, widest first where they start together.
pub fn parse_folding_ranges(answer: &Value, line_count: u32) -> Option<Vec<FoldingRange>> {
    let list = answer.as_array()?;
    Some(ordered(
        list.iter()
            .filter_map(|range| {
                let start = json_i32(range.get("startLine"), -1);
                let end = json_i32(range.get("endLine"), -1);
                (start >= 0 && end > start && (end as u32) < line_count).then(|| FoldingRange {
                    start: start as u32,
                    end: end as u32,
                    kind: text(range.get("kind")).map(str::to_owned),
                })
            })
            .collect(),
    ))
}

fn same_file(uri: &str, path: &str) -> bool {
    let Some(local) = path_from_uri(uri) else {
        return false;
    };
    let normal = |p: &str| {
        let p = p.replace('\\', "/");
        if cfg!(windows) { p.to_lowercase() } else { p }
    };
    normal(&local) == normal(path)
}

/// Folds from the structure of a file, for a server that gives symbol ranges rather than folding
/// ranges (pyright). Modules, namespaces, classes, methods, constructors, functions and structs
/// fold from their name's line to the end of their range.
pub fn folding_from_symbols(
    answer: &Value,
    path: &str,
    line_count: u32,
) -> Option<Vec<FoldingRange>> {
    fn read(list: &[Value], path: &str, line_count: u32, found: &mut Vec<FoldingRange>) {
        for symbol in list.iter().filter(|s| s.is_object()) {
            let location = symbol.get("location").filter(|l| l.is_object());
            let same =
                location.is_none_or(|l| text(l.get("uri")).is_some_and(|uri| same_file(uri, path)));
            let foldable = matches!(json_i32(symbol.get("kind"), 0), 2 | 3 | 5 | 6 | 9 | 12 | 23);
            let range = symbol
                .get("range")
                .or_else(|| location.and_then(|l| l.get("range")));
            if let (true, true, Some(range)) = (same, foldable, range) {
                let start = json_i32(
                    symbol
                        .get("selectionRange")
                        .unwrap_or(range)
                        .get("start")
                        .and_then(|s| s.get("line")),
                    -1,
                );
                let mut end = json_i32(range.get("end").and_then(|e| e.get("line")), -1);
                if json_i32(range.get("end").and_then(|e| e.get("character")), -1) == 0 {
                    end -= 1;
                }
                if start >= 0 && end > start && (end as u32) < line_count {
                    found.push(FoldingRange {
                        start: start as u32,
                        end: end as u32,
                        kind: None,
                    });
                }
            }
            if let Some(children) = symbol.get("children").and_then(Value::as_array) {
                read(children, path, line_count, found);
            }
        }
    }
    let mut found = Vec::new();
    read(answer.as_array()?, path, line_count, &mut found);
    Some(ordered(found))
}

// ---------------------------------------------------------------------------
// Code lenses

/// A code lens a server says is in a file: where it goes and what it says. The title is empty until
/// it is resolved, and the lens as the server said it is kept to hand back when it is.
#[derive(Debug, Clone, PartialEq)]
pub struct CodeLens {
    pub line: u32,
    pub character: u32,
    pub title: String,
    pub raw: Value,
}

pub fn parse_code_lenses(answer: &Value) -> Vec<CodeLens> {
    answer
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|lens| {
                    let range = parse_range(lens.get("range")?)?;
                    Some(CodeLens {
                        line: range.start.line,
                        character: range.start.character,
                        title: text(lens.get("command").and_then(|c| c.get("title")))
                            .unwrap_or("")
                            .to_owned(),
                        raw: lens.clone(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// What a resolved lens says.
pub fn parse_lens_title(resolved: &Value) -> Option<String> {
    text(resolved.get("command").and_then(|c| c.get("title"))).map(str::to_owned)
}

/// How many places a lens says use what it is over, out of "3 references", "1 Reference(s)" or
/// "12 usages". `None` for a lens that says something else (Run Test, say).
pub fn reference_count_of(title: &str) -> Option<u32> {
    let lower = title.to_lowercase();
    let bytes = lower.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if !bytes[at].is_ascii_digit() {
            at += 1;
            continue;
        }
        let digits_end = (at..bytes.len())
            .find(|&i| !bytes[i].is_ascii_digit())
            .unwrap_or(bytes.len());
        let rest = lower[digits_end..].trim_start();
        if rest.starts_with("reference") || rest.starts_with("usage") {
            if let Ok(count) = lower[at..digits_end].parse() {
                return Some(count);
            }
        }
        at = digits_end;
    }
    None
}

// ---------------------------------------------------------------------------
// Inlay hints

/// A hint a server writes in among the code, the name of a parameter or the type of a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlayHint {
    pub line: u32,
    pub character: u32,
    pub text: String,
    pub pad_left: bool,
    pub pad_right: bool,
    /// 1 for a type, 2 for a parameter, when the server says.
    pub kind: Option<i32>,
}

/// The parameters of `textDocument/inlayHint` for some lines.
pub fn inlay_hint_params(uri: &str, from_line: u32, to_line: u32) -> Value {
    json!({
        "textDocument": { "uri": uri },
        "range": {
            "start": { "line": from_line, "character": 0 },
            "end": { "line": to_line, "character": 0 }
        }
    })
}

pub fn parse_inlay_hints(answer: &Value) -> Vec<InlayHint> {
    let Some(list) = answer.as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|hint| {
            let at = hint.get("position")?;
            // The label is a string, or parts of one each with a value
            let label = match hint.get("label") {
                Some(Value::String(plain)) => plain.clone(),
                Some(Value::Array(parts)) => parts
                    .iter()
                    .map(|part| text(part.get("value")).unwrap_or(""))
                    .collect::<String>(),
                _ => String::new(),
            };
            let label = label.trim();
            if label.is_empty() {
                return None;
            }
            let flag = |key: &str| hint.get(key).and_then(Value::as_bool).unwrap_or(false);
            Some(InlayHint {
                line: json_i32(at.get("line"), 0).max(0) as u32,
                character: json_i32(at.get("character"), 0).max(0) as u32,
                text: label.to_owned(),
                pad_left: flag("paddingLeft"),
                pad_right: flag("paddingRight"),
                kind: hint.get("kind").map(|k| json_i32(Some(k), 0)),
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Call and type hierarchies

/// Something a hierarchy is about, a method say: its name, what it is in, what kind of symbol it
/// is and where it is declared. The server's own item is kept, it is what the server is asked
/// about it with again.
#[derive(Debug, Clone, PartialEq)]
pub struct HierarchyItem {
    pub name: String,
    pub detail: String,
    pub kind: i32,
    pub declared: Place,
    pub raw: Value,
}

impl HierarchyItem {
    pub fn kind_name(&self) -> &'static str {
        symbol_kind_of(self.kind)
    }
}

pub type CallItem = HierarchyItem;
pub type TypeItem = HierarchyItem;

/// One end of some calls, what calls something (or what something calls) and where those calls are.
/// For a caller the places are in the caller's file, for what is called they are in the file of the
/// one doing the calling.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub other: CallItem,
    pub sites: Vec<Place>,
}

/// A server's `CallHierarchyItem` or `TypeHierarchyItem`, `None` for one with no file.
pub fn parse_hierarchy_item(item: &Value) -> Option<HierarchyItem> {
    let uri = text(item.get("uri"))?;
    let path = path_from_uri(uri)?;
    let range = item
        .get("selectionRange")
        .or_else(|| item.get("range"))
        .and_then(parse_range)
        .unwrap_or_default();
    Some(HierarchyItem {
        name: text(item.get("name")).unwrap_or("?").to_owned(),
        detail: text(item.get("detail")).unwrap_or("").to_owned(),
        kind: json_i32(item.get("kind"), 0),
        declared: Place { path, range },
        raw: item.clone(),
    })
}

/// The items of `prepareCallHierarchy` or `prepareTypeHierarchy`, or of the types a hierarchy lists.
pub fn parse_hierarchy_items(answer: &Value) -> Vec<HierarchyItem> {
    answer
        .as_array()
        .map(|items| items.iter().filter_map(parse_hierarchy_item).collect())
        .unwrap_or_default()
}

/// The parameters of `callHierarchy/incomingCalls`, `outgoingCalls`, `typeHierarchy/supertypes`
/// and `subtypes`.
pub fn hierarchy_params(of: &HierarchyItem) -> Value {
    json!({ "item": of.raw })
}

/// The calls of an incomingCalls or outgoingCalls answer, the other end of each under the name given
/// ("from" or "to"). The places of a call are in the other end's file, or in the file given (the
/// file of the one that is calling).
pub fn parse_calls(answer: &Value, end: &str, sites_in: Option<&str>) -> Vec<Call> {
    let Some(calls) = answer.as_array() else {
        return Vec::new();
    };
    calls
        .iter()
        .filter_map(|call| {
            let other = parse_hierarchy_item(call.get(end)?)?;
            let file = sites_in.unwrap_or(&other.declared.path).to_owned();
            let sites = call
                .get("fromRanges")
                .and_then(Value::as_array)
                .map(|ranges| {
                    ranges
                        .iter()
                        .filter_map(parse_range)
                        .map(|range| Place {
                            path: file.clone(),
                            range,
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(Call { other, sites })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Highlights and selections

/// How a document highlight is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HighlightKind {
    Text,
    Read,
    Write,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Highlight {
    pub range: LspRange,
    pub kind: HighlightKind,
}

/// The places the symbol at a position is used in the same file, by how.
pub fn parse_highlights(answer: &Value) -> Vec<Highlight> {
    answer
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let range = parse_range(item.get("range")?)?;
                    if range.start == range.end {
                        return None;
                    }
                    Some(Highlight {
                        range,
                        kind: match json_i32(item.get("kind"), 1) {
                            2 => HighlightKind::Read,
                            3 => HighlightKind::Write,
                            _ => HighlightKind::Text,
                        },
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The parameters of `textDocument/selectionRange` for one position.
pub fn selection_range_params(uri: &str, line: u32, character: u32) -> Value {
    json!({ "textDocument": { "uri": uri }, "positions": [{ "line": line, "character": character }] })
}

/// The ranges that grow from the smallest around a position outward, as the server nests them.
/// A range that does not contain the one inside it ends the chain.
pub fn parse_selection_ranges(answer: &Value) -> Vec<LspRange> {
    let mut ranges: Vec<LspRange> = Vec::new();
    let mut node = answer.as_array().and_then(|list| list.first());
    let mut count = 0;
    while let Some(current) = node {
        if count >= 256 {
            break;
        }
        count += 1;
        let Some(range) = current.get("range").and_then(parse_range) else {
            break;
        };
        if let Some(last) = ranges.last() {
            let key = |p: LspPosition| (p.line, p.character);
            if key(range.start) > key(last.start) || key(range.end) < key(last.end) {
                break;
            }
            if range == *last {
                node = current.get("parent");
                continue;
            }
        }
        ranges.push(range);
        node = current.get("parent");
    }
    ranges
}

// ---------------------------------------------------------------------------
// Formatting as it is typed

/// Whether the server asks to format when this character is typed.
pub fn triggers_formatting(capabilities: &Value, character: char) -> bool {
    let Some(provider) = capabilities
        .get("documentOnTypeFormattingProvider")
        .filter(|p| p.is_object())
    else {
        return false;
    };
    let is = |value: &Value| {
        let mut chars = value.as_str().unwrap_or("").chars();
        chars.next() == Some(character) && chars.next().is_none()
    };
    provider.get("firstTriggerCharacter").is_some_and(is)
        || provider
            .get("moreTriggerCharacter")
            .and_then(Value::as_array)
            .is_some_and(|more| more.iter().any(is))
}

/// The parameters of `textDocument/onTypeFormatting`.
pub fn on_type_formatting_params(
    uri: &str,
    line: u32,
    character: u32,
    typed: char,
    tab_size: u32,
    insert_spaces: bool,
) -> Value {
    json!({
        "textDocument": { "uri": uri },
        "position": { "line": line, "character": character },
        "ch": typed.to_string(),
        "options": { "tabSize": tab_size, "insertSpaces": insert_spaces }
    })
}
