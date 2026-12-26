//! The requests of LSP 3.17 the client has no method of its own for, typed as [`CustomRequest`]s so a
//! host asks with [`crate::LanguageServer::request`] (or hands the method, params and result to its own
//! queue) and takes the result back as a type: `textDocument/documentColor`,
//! `textDocument/colorPresentation`, `textDocument/documentLink`, `documentLink/resolve`,
//! `textDocument/inlineValue`, and the HIDL server's `hidl/liveValues` and `hidl/capabilities`.
//!
//! The ones the client has methods for (`completionItem/resolve`, `codeAction/resolve`,
//! `textDocument/codeLens`, `textDocument/inlayHint`, `textDocument/semanticTokens/full`) are asked with
//! [`crate::LanguageServer::resolve_completion`], [`crate::LanguageServer::resolve_code_action`],
//! [`crate::LanguageServer::code_lenses`], [`crate::LanguageServer::inlay_hints`] and
//! [`crate::LanguageServer::semantic_tokens`]; nothing here repeats them.
//!
//! Positions are counted in the encoding the client negotiated (UTF-16 unless the server said
//! otherwise). A server that does not offer a feature is not asked: check
//! [`crate::LanguageServer::offers`] with [`DOCUMENT_COLOR_PROVIDER`], [`DOCUMENT_LINK_PROVIDER`] or
//! [`INLINE_VALUE_PROVIDER`] first.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::lsp::{LspPosition, LspRange, TextDocumentIdentifier};
use crate::lsp_custom::{CustomError, CustomRequest};
use crate::lsp_features::{TextEdit, parse_text_edits};

/// The capability a server names for each feature, for [`crate::LanguageServer::offers`].
pub const DOCUMENT_COLOR_PROVIDER: &str = "colorProvider";
pub const DOCUMENT_LINK_PROVIDER: &str = "documentLinkProvider";
pub const INLINE_VALUE_PROVIDER: &str = "inlineValueProvider";

/// The code of the HIDL server's `noSession` error (`hidl/liveValues` without a debug session).
pub const HIDL_NO_SESSION: i64 = -33007;

fn document_of(path: &str) -> TextDocumentIdentifier {
    TextDocumentIdentifier {
        uri: crate::lsp_sync::file_uri(path),
    }
}

/// Parameters of `textDocument/documentColor` and `textDocument/documentLink`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentRequestParams {
    pub text_document: TextDocumentIdentifier,
}

impl DocumentRequestParams {
    pub fn for_path(path: &str) -> Self {
        Self {
            text_document: document_of(path),
        }
    }
}

// -- colors -----------------------------------------------------------------------------------

/// A color, each channel from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct LspColor {
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    #[serde(default = "opaque")]
    pub alpha: f64,
}

fn opaque() -> f64 {
    1.0
}

impl LspColor {
    /// The color as `(r, g, b, a)` bytes.
    pub fn to_bytes(&self) -> [u8; 4] {
        let byte = |channel: f64| (channel.clamp(0.0, 1.0) * 255.0).round() as u8;
        [byte(self.red), byte(self.green), byte(self.blue), byte(self.alpha)]
    }

    /// A color from bytes.
    pub fn from_bytes(red: u8, green: u8, blue: u8, alpha: u8) -> Self {
        Self {
            red: f64::from(red) / 255.0,
            green: f64::from(green) / 255.0,
            blue: f64::from(blue) / 255.0,
            alpha: f64::from(alpha) / 255.0,
        }
    }

    /// `#rrggbb`, or `#rrggbbaa` when it is not opaque.
    pub fn to_hex(&self) -> String {
        let [r, g, b, a] = self.to_bytes();
        if a == 255 {
            format!("#{r:02x}{g:02x}{b:02x}")
        } else {
            format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
        }
    }
}

/// A color literal in a document and the color it is.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct ColorInformation {
    pub range: LspRange,
    pub color: LspColor,
}

/// `textDocument/documentColor`: every color literal of a document.
pub struct DocumentColorRequest;
impl CustomRequest for DocumentColorRequest {
    const METHOD: &'static str = "textDocument/documentColor";
    type Params = DocumentRequestParams;
    type Result = Option<Vec<ColorInformation>>;
}

/// Parameters of `textDocument/colorPresentation`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColorPresentationParams {
    pub text_document: TextDocumentIdentifier,
    pub color: LspColor,
    pub range: LspRange,
}

impl ColorPresentationParams {
    pub fn new(path: &str, color: LspColor, range: LspRange) -> Self {
        Self {
            text_document: document_of(path),
            color,
            range,
        }
    }
}

/// One way to write a color: the label, and the edit that writes it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawColorPresentation {
    pub label: String,
    #[serde(default)]
    pub text_edit: Option<Value>,
    #[serde(default)]
    pub additional_text_edits: Option<Value>,
}

impl RawColorPresentation {
    /// The edit that replaces the color literal with this presentation, when the server gave one.
    pub fn edit(&self) -> Option<TextEdit> {
        let list = parse_text_edits(&Value::Array(vec![self.text_edit.clone()?]))?;
        list.into_iter().next()
    }

    /// The other edits this presentation needs (an import).
    pub fn additional_edits(&self) -> Vec<TextEdit> {
        self.additional_text_edits
            .as_ref()
            .and_then(parse_text_edits)
            .unwrap_or_default()
    }
}

/// `textDocument/colorPresentation`: the ways to write a color in place of a literal.
pub struct ColorPresentationRequest;
impl CustomRequest for ColorPresentationRequest {
    const METHOD: &'static str = "textDocument/colorPresentation";
    type Params = ColorPresentationParams;
    type Result = Option<Vec<RawColorPresentation>>;
}

// -- links ------------------------------------------------------------------------------------

/// A span of a document that is a link (a path, a URL), with where it goes when the server knows.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DocumentLink {
    pub range: LspRange,
    /// Where it goes. `None` for a link the server has to resolve ([`DocumentLinkResolveRequest`]).
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub tooltip: Option<String>,
    /// What the server wants back when it is asked to resolve the link.
    #[serde(default)]
    pub data: Option<Value>,
}

impl DocumentLink {
    /// The link as the JSON `documentLink/resolve` takes.
    pub fn to_value(&self) -> Value {
        let mut link = Map::new();
        link.insert(
            "range".to_owned(),
            serde_json::to_value(self.range).unwrap_or(Value::Null),
        );
        if let Some(target) = &self.target {
            link.insert("target".to_owned(), Value::String(target.clone()));
        }
        if let Some(tooltip) = &self.tooltip {
            link.insert("tooltip".to_owned(), Value::String(tooltip.clone()));
        }
        if let Some(data) = &self.data {
            link.insert("data".to_owned(), data.clone());
        }
        Value::Object(link)
    }
}

/// `textDocument/documentLink`: the links of a document.
pub struct DocumentLinkRequest;
impl CustomRequest for DocumentLinkRequest {
    const METHOD: &'static str = "textDocument/documentLink";
    type Params = DocumentRequestParams;
    type Result = Option<Vec<DocumentLink>>;
}

/// `documentLink/resolve`: where a link goes. The params are the link ([`DocumentLink::to_value`]).
pub struct DocumentLinkResolveRequest;
impl CustomRequest for DocumentLinkResolveRequest {
    const METHOD: &'static str = "documentLink/resolve";
    type Params = Value;
    type Result = Option<DocumentLink>;
}

// -- inline values ------------------------------------------------------------------------------

/// Parameters of `textDocument/inlineValue`: the lines to show values on and where the debugger is.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineValueParams {
    pub text_document: TextDocumentIdentifier,
    pub range: LspRange,
    pub context: InlineValueContext,
}

/// Where a stopped debugger is (DAP's frame and the line it stopped on).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineValueContext {
    pub frame_id: i64,
    pub stopped_location: LspRange,
}

impl InlineValueParams {
    /// The values of lines `from_line..=to_line` of a file for a debugger stopped on `stopped_line` in
    /// frame `frame_id` (all counted from 0).
    pub fn new(path: &str, from_line: u32, to_line: u32, frame_id: i64, stopped_line: u32) -> Self {
        Self {
            text_document: document_of(path),
            range: LspRange::new(
                LspPosition::new(from_line, 0),
                LspPosition::new(to_line.saturating_add(1), 0),
            ),
            context: InlineValueContext {
                frame_id,
                stopped_location: LspRange::new(
                    LspPosition::new(stopped_line, 0),
                    LspPosition::new(stopped_line.saturating_add(1), 0),
                ),
            },
        }
    }
}

/// Text to show as it is.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct InlineValueText {
    pub range: LspRange,
    pub text: String,
}

/// A variable the host looks up in the debugger and shows the value of.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineValueVariableLookup {
    pub range: LspRange,
    #[serde(default)]
    pub variable_name: Option<String>,
    pub case_sensitive_lookup: bool,
}

/// An expression the host evaluates in the debugger and shows the value of.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct InlineValueEvaluatable {
    pub range: LspRange,
    #[serde(default)]
    pub expression: Option<String>,
}

/// One value a server wants shown inline while a program is stopped.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum InlineValue {
    Text(InlineValueText),
    VariableLookup(InlineValueVariableLookup),
    EvaluatableExpression(InlineValueEvaluatable),
}

impl InlineValue {
    /// Where on the line it is shown.
    pub fn range(&self) -> LspRange {
        match self {
            Self::Text(v) => v.range,
            Self::VariableLookup(v) => v.range,
            Self::EvaluatableExpression(v) => v.range,
        }
    }

    /// What to ask the debugger to evaluate: the variable's name, or the expression. `None` for text
    /// and for a lookup that names nothing (the host reads the name from the range).
    pub fn expression(&self) -> Option<&str> {
        match self {
            Self::Text(_) => None,
            Self::VariableLookup(v) => v.variable_name.as_deref(),
            Self::EvaluatableExpression(v) => v.expression.as_deref(),
        }
    }
}

/// `textDocument/inlineValue`: the values to show inline in the lines a program is stopped in.
pub struct InlineValueRequest;
impl CustomRequest for InlineValueRequest {
    const METHOD: &'static str = "textDocument/inlineValue";
    type Params = InlineValueParams;
    type Result = Option<Vec<InlineValue>>;
}

// -- HIDL ------------------------------------------------------------------------------------

/// Parameters of `hidl/liveValues`. With a document the server runs it for a moment with the pure
/// library and answers with the values it had. Without one it answers with what a debug session told
/// it, or with `noSession`. Every other field is left to `extra`, which is sent as it is.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveValuesParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_document: Option<TextDocumentIdentifier>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl LiveValuesParams {
    pub fn for_path(path: &str) -> Self {
        Self {
            text_document: Some(document_of(path)),
            extra: Map::new(),
        }
    }
}

/// One live value, as the server reports it under its name. The known fields are read, the rest kept.
#[derive(Debug, Clone, PartialEq, Deserialize, Default)]
pub struct LiveValue {
    #[serde(default)]
    pub value: Option<Value>,
    /// The line it is declared in, counted from 1.
    #[serde(default)]
    pub line: Option<u32>,
    /// The tick of the game it is of, when a debug session said it.
    #[serde(default)]
    pub tick: Option<u64>,
    #[serde(default, rename = "type")]
    pub type_name: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl LiveValue {
    /// The value as text for a values pane.
    pub fn display(&self) -> String {
        match &self.value {
            None | Some(Value::Null) => "null".to_owned(),
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
        }
    }
}

/// What `hidl/liveValues` answers: every value under its name.
#[derive(Debug, Clone, PartialEq, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LiveValuesResult {
    pub live_values: BTreeMap<String, LiveValue>,
}

impl LiveValuesResult {
    /// The values in the order of their lines, those without a line at the end.
    pub fn in_order(&self) -> Vec<(&str, &LiveValue)> {
        let mut all: Vec<_> = self.live_values.iter().map(|(name, value)| (name.as_str(), value)).collect();
        all.sort_by_key(|(_, value)| value.line.unwrap_or(u32::MAX));
        all
    }

    /// The newest tick any of the values is of.
    pub fn tick(&self) -> Option<u64> {
        self.live_values.values().filter_map(|value| value.tick).max()
    }
}

/// `hidl/liveValues`: the values of a HIDL document or debug session. Answered `noSession` when no
/// document was named and no session is attached to the language server ([`is_no_session`]).
pub struct LiveValuesRequest;
impl CustomRequest for LiveValuesRequest {
    const METHOD: &'static str = "hidl/liveValues";
    type Params = LiveValuesParams;
    type Result = LiveValuesResult;
}

/// Whether a request failed because the HIDL server has no debug session to report from.
pub fn is_no_session(error: &CustomError) -> bool {
    match error {
        CustomError::Remote(remote) => {
            remote.code == HIDL_NO_SESSION
                || remote
                    .data
                    .as_ref()
                    .and_then(|data| data.get("kind"))
                    .and_then(Value::as_str)
                    == Some("noSession")
        }
        _ => false,
    }
}

/// What the live values part of `hidl/capabilities` says.
#[derive(Debug, Clone, PartialEq, Deserialize, Default)]
pub struct LiveValuesCapability {
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

/// What `hidl/capabilities` answers with (the parts a host reads).
#[derive(Debug, Clone, PartialEq, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HidlCapabilities {
    #[serde(default)]
    pub protocol: Option<Value>,
    #[serde(default)]
    pub methods: Vec<String>,
    #[serde(default)]
    pub live_values: Option<LiveValuesCapability>,
}

impl HidlCapabilities {
    /// Whether the server answers a method of its own.
    pub fn has_method(&self, method: &str) -> bool {
        self.methods.iter().any(|m| m == method)
    }

    /// Whether `hidl/liveValues` can report values now.
    pub fn live_values_available(&self) -> bool {
        self.live_values.as_ref().is_some_and(|v| v.available)
    }
}

/// `hidl/capabilities`: what the HIDL server answers and whether live values can be had.
pub struct HidlCapabilitiesRequest;
impl CustomRequest for HidlCapabilitiesRequest {
    const METHOD: &'static str = "hidl/capabilities";
    type Params = Map<String, Value>;
    type Result = HidlCapabilities;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn color_round_trips_to_hex() {
        let color = LspColor::from_bytes(0xa9, 0x9b, 0xff, 255);
        assert_eq!(color.to_hex(), "#a99bff");
        assert_eq!(LspColor::from_bytes(1, 2, 3, 128).to_hex(), "#01020380");
    }

    #[test]
    fn inline_values_tell_their_shape_apart() {
        let values: Vec<InlineValue> = serde_json::from_value(json!([
            { "range": { "start": {"line":1,"character":0}, "end": {"line":1,"character":3} }, "text": "x = 1" },
            { "range": { "start": {"line":2,"character":0}, "end": {"line":2,"character":3} },
              "variableName": "n", "caseSensitiveLookup": true },
            { "range": { "start": {"line":3,"character":0}, "end": {"line":3,"character":9} },
              "expression": "a + b" }
        ]))
        .unwrap();
        assert!(matches!(values[0], InlineValue::Text(_)));
        assert_eq!(values[1].expression(), Some("n"));
        assert_eq!(values[2].expression(), Some("a + b"));
    }

    #[test]
    fn links_resolve_with_what_they_were_given() {
        let link: DocumentLink = serde_json::from_value(json!({
            "range": { "start": {"line":0,"character":0}, "end": {"line":0,"character":4} },
            "data": { "id": 7 }
        }))
        .unwrap();
        assert!(link.target.is_none());
        assert_eq!(link.to_value()["data"]["id"], 7);
    }

    #[test]
    fn live_values_without_a_session_are_recognised() {
        let error = CustomError::Remote(crate::jsonrpc::RemoteError {
            code: HIDL_NO_SESSION,
            message: "No HIDL debug session is attached".to_owned(),
            data: None,
        });
        assert!(is_no_session(&error));
    }
}
