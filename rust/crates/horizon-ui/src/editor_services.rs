use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font, TextOptions, TextWrap};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};
use horizon_text::{TextDocument, TextEdit, TextPosition};
use horizon_tooling::{
    Diagnostic, DiagnosticSeverity, Location, LspPosition, LspRange, PositionEncodingKind,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::{EventCtx, Paint};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextRange {
    pub start: TextPosition,
    pub end: TextPosition,
}
impl TextRange {
    pub fn new(start: TextPosition, end: TextPosition) -> Self {
        Self { start, end }
    }
    pub fn is_empty(self) -> bool {
        self.start == self.end
    }
}

fn line_slice(doc: &TextDocument, line: usize) -> &str {
    if line >= doc.line_count() {
        ""
    } else {
        doc.line_at(line)
    }
}

/// Convert an LSP position (line, character) to a TextDocument position (line, UTF-8 byte column).
/// UTF-16 is the LSP default; UTF-32 and UTF-8 are also supported. Mapping is grapheme/char-boundary safe.
pub fn lsp_position_to_text_position(
    doc: &TextDocument,
    pos: LspPosition,
    encoding: PositionEncodingKind,
) -> TextPosition {
    let line = (pos.line as usize).min(doc.line_count().saturating_sub(1));
    let src = line_slice(doc, line);
    let col = match encoding {
        PositionEncodingKind::Utf8 => byte_col_from_utf8_units(src, pos.character as usize),
        PositionEncodingKind::Utf16 => byte_col_from_utf16_units(src, pos.character as usize),
        PositionEncodingKind::Utf32 => byte_col_from_utf32_units(src, pos.character as usize),
    };
    TextPosition::new(line, doc.clamp(TextPosition::new(line, col)).column)
}

pub fn text_position_to_lsp_position(
    doc: &TextDocument,
    pos: TextPosition,
    encoding: PositionEncodingKind,
) -> LspPosition {
    let pos = doc.clamp(pos);
    let src = line_slice(doc, pos.line);
    let character = match encoding {
        PositionEncodingKind::Utf8 => src[..pos.column].len() as u32,
        PositionEncodingKind::Utf16 => src[..pos.column].encode_utf16().count() as u32,
        PositionEncodingKind::Utf32 => src[..pos.column].chars().count() as u32,
    };
    LspPosition::new(pos.line as u32, character)
}

pub fn lsp_range_to_text_range(
    doc: &TextDocument,
    range: LspRange,
    encoding: PositionEncodingKind,
) -> TextRange {
    let start = lsp_position_to_text_position(doc, range.start, encoding);
    let end = lsp_position_to_text_position(doc, range.end, encoding);
    if start <= end {
        TextRange::new(start, end)
    } else {
        TextRange::new(end, start)
    }
}

pub fn text_range_to_lsp_range(
    doc: &TextDocument,
    range: TextRange,
    encoding: PositionEncodingKind,
) -> LspRange {
    LspRange::new(
        text_position_to_lsp_position(doc, range.start, encoding),
        text_position_to_lsp_position(doc, range.end, encoding),
    )
}

fn byte_col_from_utf16_units(line: &str, units: usize) -> usize {
    let mut seen = 0usize;
    for (byte_idx, ch) in line.char_indices() {
        let n = ch.len_utf16();
        if seen + n > units {
            return byte_idx;
        }
        seen += n;
        if seen == units {
            return byte_idx + ch.len_utf8();
        }
    }
    line.len()
}
fn byte_col_from_utf32_units(line: &str, units: usize) -> usize {
    for (count, (byte_idx, ch)) in line.char_indices().enumerate() {
        if count == units {
            return byte_idx;
        }
        let _ = ch;
    }
    line.len()
}
fn byte_col_from_utf8_units(line: &str, units: usize) -> usize {
    let mut col = units.min(line.len());
    while col > 0 && !line.is_char_boundary(col) {
        col -= 1;
    }
    col
}

/// Reject reversed ranges, nonexistent lines and positions inside encoded scalars.
fn checked_edit(
    doc: &TextDocument,
    edit: &horizon_tooling::lsp_features::TextEdit,
    encoding: PositionEncodingKind,
) -> Option<TextEdit> {
    let range = lsp_range_to_text_range(doc, edit.range, encoding);
    if text_range_to_lsp_range(doc, range, encoding) != edit.range {
        return None;
    }
    Some(TextEdit {
        start: range.start,
        end: range.end,
        text: edit.new_text.clone(),
    })
}
/// All positions refer to the same pre-edit revision.
pub fn apply_lsp_edits(
    doc: &mut TextDocument,
    edits: &[horizon_tooling::lsp_features::TextEdit],
    encoding: PositionEncodingKind,
) -> bool {
    let Some(batch) = edits
        .iter()
        .map(|e| checked_edit(doc, e, encoding))
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    doc.apply_edits(&batch)
}
/// Apply an LSP text edit to the document. Positions are interpreted with `encoding`.
pub fn apply_lsp_text_edit(
    doc: &mut TextDocument,
    range: LspRange,
    new_text: &str,
    encoding: PositionEncodingKind,
) -> TextRange {
    let tr = lsp_range_to_text_range(doc, range, encoding);
    if text_range_to_lsp_range(doc, tr, encoding) != range {
        return TextRange::new(doc.caret(), doc.caret());
    }
    doc.apply_text_edit(&TextEdit {
        start: tr.start,
        end: tr.end,
        text: new_text.to_owned(),
    });
    let end = doc.caret();
    TextRange::new(tr.start, end)
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditorLayout {
    pub bounds: Rect,
    pub text_origin_x: f32,
    pub line_height: f32,
    pub char_advance: f32,
    pub scroll: Vec2,
    pub font_px: f32,
}
impl EditorLayout {
    pub fn point_for_position(
        &self,
        _line: usize,
        column_chars: usize,
        first_visible_line: usize,
        line_index: usize,
    ) -> Vec2 {
        let _ = first_visible_line;
        Vec2::new(
            self.text_origin_x - self.scroll.x + column_chars as f32 * self.char_advance,
            self.bounds.y - self.scroll.y + line_index as f32 * self.line_height,
        )
    }

    pub fn text_options(tab_width: f32) -> TextOptions {
        TextOptions {
            wrap: TextWrap::None,
            tab_width: tab_width.max(1.0),
            ..TextOptions::default()
        }
    }

    /// Horizontal offset from line start for UTF-8 `byte_col` using actual `Font` shaping.
    pub fn x_for_byte(&self, font: &Font, line_text: &str, byte_col: usize, tab_width: f32) -> f32 {
        let col = clamp_char_boundary(line_text, byte_col);
        if col == 0 || line_text.is_empty() {
            return 0.0;
        }
        let opts = Self::text_options(tab_width);
        if line_text.len() <= 2048 {
            return font
                .layout_shared(line_text, self.font_px, &opts)
                .caret(col)
                .position
                .x;
        }
        font.layout_shared(&line_text[..col], self.font_px, &opts)
            .size
            .x
    }

    /// Nearest UTF-8 byte offset on `line_text` for horizontal offset `local_x` using actual `Font` hit-testing.
    pub fn byte_at_x(&self, font: &Font, line_text: &str, local_x: f32, tab_width: f32) -> usize {
        if line_text.is_empty() || local_x <= 0.0 {
            return 0;
        }
        let opts = Self::text_options(tab_width);
        if line_text.len() <= 2048 {
            return font
                .layout_shared(line_text, self.font_px, &opts)
                .hit(Vec2::new(local_x, 0.0))
                .index;
        }
        let mut x = 0.0f32;
        for (idx, g) in line_text.grapheme_indices(true) {
            let w = font.layout_shared(g, self.font_px, &opts).size.x;
            if local_x < x + w * 0.5 {
                return idx;
            }
            x += w;
        }
        line_text.len()
    }
}

#[derive(Clone, Debug)]
pub struct DiagnosticDecoration {
    pub range: TextRange,
    pub severity: DiagnosticSeverity,
    pub message: String,
    pub source: Option<String>,
    pub code: Option<String>,
    pub related: Vec<Location>,
}
impl DiagnosticDecoration {
    pub fn from_lsp(doc: &TextDocument, diag: &Diagnostic, encoding: PositionEncodingKind) -> Self {
        Self {
            range: lsp_range_to_text_range(doc, diag.range, encoding),
            severity: diag.severity.unwrap_or(DiagnosticSeverity::Error),
            message: diag.message.clone(),
            source: diag.source.clone(),
            code: diag.code.as_ref().map(|v| match v {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            }),
            related: diag
                .related_information
                .iter()
                .map(|r| r.location.clone())
                .collect(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CompletionItem {
    pub label: String,
    pub detail: Option<String>,
    pub documentation: Option<String>,
    pub insert_text: Option<String>,
    pub kind: Option<String>,
}
#[derive(Clone, Debug, Default)]
pub struct SignatureHelp {
    pub label: String,
    pub documentation: Option<String>,
    pub parameters: Vec<String>,
    pub active_parameter: Option<usize>,
}
#[derive(Clone, Debug, Default)]
pub struct HoverInfo {
    pub range: Option<TextRange>,
    pub contents: String,
    /// The label of a button under the text, empty for none. A press on it is taken once with
    /// [`EditorServices::take_hover_action`].
    pub action: String,
}
#[derive(Clone, Debug, Default)]
pub struct CodeActionItem {
    pub title: String,
    pub kind: Option<String>,
    pub edit: Option<TextEdit>,
}
#[derive(Clone, Debug, Default)]
pub struct InlineCompletion {
    pub text: String,
    pub range: Option<TextRange>,
}
#[derive(Clone, Debug, Default)]
pub struct InlayHint {
    pub position: TextPosition,
    pub label: String,
    pub padding_left: bool,
    pub padding_right: bool,
}
#[derive(Clone, Debug)]
pub struct Breakpoint {
    pub line: usize,
    pub enabled: bool,
    pub condition: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SemanticTokenKind {
    Keyword,
    Type,
    Function,
    Variable,
    Property,
    Number,
    String,
    Comment,
    Operator,
    Namespace,
    Parameter,
    Macro,
    Entity,
    Component,
    Prefab,
    Event,
    Asset,
    Unit,
    WorldScope,
    ExportedProperty,
    EffectCall,
    ReadonlyVariable,
}
#[derive(Clone, Debug)]
pub struct SemanticToken {
    pub range: TextRange,
    pub kind: SemanticTokenKind,
}
#[derive(Clone, Debug)]
pub struct RemoteCaret {
    pub name: String,
    pub position: TextPosition,
    pub selection: Option<TextRange>,
    pub color: Color,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PopupKind {
    #[default]
    None,
    Completion,
    Signature,
    Hover,
    CodeAction,
}

#[derive(Clone, Debug, Default)]
pub struct EditorServices {
    pub encoding: Option<PositionEncodingKind>,
    diagnostics: Vec<DiagnosticDecoration>,
    completion_stamp: Option<(u64, TextPosition, TextPosition)>,
    request_id: u64,
    completions: Vec<CompletionItem>,
    completion_index: usize,
    completion_scroll: usize,
    completion_replace_range: Option<TextRange>,
    completion_replace_ranges: Vec<Option<TextRange>>,
    completion_additional_edits: Vec<Vec<TextEdit>>,
    completion_lsp_additional_edits: Vec<Vec<horizon_tooling::lsp_features::TextEdit>>,
    defer_snippet_expansion: bool,
    pending_snippet: Option<crate::snippets::SnippetSession>,
    paint_semantic_underlines: bool,
    paint_breakpoint_dots: bool,
    signature_help: Option<SignatureHelp>,
    hover: Option<HoverInfo>,
    /// Where the hover was last painted: the card and, when it has one, its button.
    hover_card: std::cell::Cell<(Rect, Rect)>,
    hover_action_pressed: bool,
    /// The hover's text as Markdown blocks, read once when it is set.
    hover_doc: crate::MarkdownDoc,
    /// What the hover card is not to cover: the room open between the lines.
    keep_clear: std::cell::Cell<Option<Rect>>,
    code_actions: Vec<CodeActionItem>,
    code_action_index: usize,
    inline_completion: Option<InlineCompletion>,
    pub(crate) inlays: Vec<InlayHint>,
    pub(crate) inlay_source: Option<crate::editor::InlaySource>,
    pub(crate) inlay_version: u64,
    breakpoints: Vec<Breakpoint>,
    semantic_tokens: Vec<SemanticToken>,
    semantic_tokens_version: u64,
    pub(crate) semantic_context_version: Option<u64>,
    pub(crate) semantic_document_version: Option<u64>,
    remote_carets: Vec<RemoteCaret>,
    popup: PopupKind,
    tab_width: f32,
}
impl EditorServices {
    pub fn new() -> Self {
        Self {
            encoding: Some(PositionEncodingKind::Utf16),
            paint_semantic_underlines: true,
            paint_breakpoint_dots: true,
            tab_width: 4.0,
            ..Default::default()
        }
    }
    pub fn set_encoding(&mut self, encoding: PositionEncodingKind) {
        self.encoding = Some(encoding);
    }
    fn enc(&self) -> PositionEncodingKind {
        self.encoding.unwrap_or(PositionEncodingKind::Utf16)
    }
    pub(crate) fn set_defer_snippet_expansion(&mut self, defer: bool) {
        self.defer_snippet_expansion = defer;
    }
    /// The editor draws the marks of the gutter itself; a bare `EditorServices` keeps its dot.
    pub(crate) fn set_paint_breakpoint_dots(&mut self, paint: bool) {
        self.paint_breakpoint_dots = paint;
    }
    pub(crate) fn set_paint_semantic_underlines(&mut self, paint: bool) {
        self.paint_semantic_underlines = paint;
    }
    pub(crate) fn set_tab_width(&mut self, tab_width: f32) {
        self.tab_width = tab_width.max(1.0);
    }
    pub(crate) fn take_pending_snippet(&mut self) -> Option<crate::snippets::SnippetSession> {
        self.pending_snippet.take()
    }
    pub fn semantic_tokens_version(&self) -> u64 {
        self.semantic_tokens_version
    }

    pub fn set_diagnostics_from_lsp(&mut self, doc: &TextDocument, diagnostics: &[Diagnostic]) {
        let enc = self.enc();
        self.diagnostics = diagnostics
            .iter()
            .map(|d| DiagnosticDecoration::from_lsp(doc, d, enc))
            .collect();
    }
    pub fn diagnostics(&self) -> &[DiagnosticDecoration] {
        &self.diagnostics
    }
    pub fn clear_diagnostics(&mut self) {
        self.diagnostics.clear();
    }

    pub fn begin_completion_request(&mut self, doc: &TextDocument) -> u64 {
        self.close_completions();
        self.completion_stamp = Some((doc.version(), doc.caret(), doc.anchor()));
        self.request_id
    }
    pub fn complete_request(
        &mut self,
        doc: &TextDocument,
        request: u64,
        items: Vec<CompletionItem>,
    ) -> bool {
        if request != self.request_id
            || self.completion_stamp != Some((doc.version(), doc.caret(), doc.anchor()))
        {
            return false;
        }
        self.set_completions(items);
        self.completion_stamp = Some((doc.version(), doc.caret(), doc.anchor()));
        true
    }
    pub fn cancel_stale(&mut self, doc: &TextDocument) {
        let current = (doc.version(), doc.caret(), doc.anchor());
        if self.completion_stamp.is_some_and(|stamp| stamp != current) {
            self.close_completions();
        } else if !self.completions.is_empty() {
            self.completion_stamp = Some(current);
        }
    }
    pub fn set_completions(&mut self, items: Vec<CompletionItem>) {
        self.request_id = self.request_id.wrapping_add(1);
        self.completion_stamp = None;
        self.completions = items;
        self.completion_index = 0;
        self.completion_scroll = 0;
        self.completion_replace_range = None;
        self.completion_replace_ranges.clear();
        self.completion_additional_edits.clear();
        self.completion_lsp_additional_edits.clear();
        self.popup = if self.completions.is_empty() {
            PopupKind::None
        } else {
            PopupKind::Completion
        };
    }
    pub fn set_completion_replace_range(&mut self, range: Option<TextRange>) {
        self.completion_replace_range = range;
    }
    /// Indexed like the current completion list. Missing entries use the common
    /// replacement range, then the selection or word prefix.
    pub fn set_completion_replace_ranges(&mut self, ranges: Vec<Option<TextRange>>) {
        self.completion_replace_ranges = ranges;
    }
    pub fn set_completion_additional_edits(&mut self, edits_per_item: Vec<Vec<TextEdit>>) {
        self.completion_additional_edits = edits_per_item;
        self.completion_lsp_additional_edits.clear();
    }
    pub fn set_completion_additional_lsp_edits(
        &mut self,
        edits_per_item: Vec<Vec<horizon_tooling::lsp_features::TextEdit>>,
    ) {
        self.completion_lsp_additional_edits = edits_per_item;
        self.completion_additional_edits.clear();
    }
    pub fn set_completions_with_lsp_edits(
        &mut self,
        doc: &TextDocument,
        items: Vec<CompletionItem>,
        replace_range: Option<TextRange>,
        additional_edits: Vec<Vec<horizon_tooling::lsp_features::TextEdit>>,
    ) {
        self.set_completions(items);
        self.completion_stamp = Some((doc.version(), doc.caret(), doc.anchor()));
        self.completion_replace_range = replace_range;
        self.completion_lsp_additional_edits = additional_edits;
    }
    pub fn completions(&self) -> &[CompletionItem] {
        &self.completions
    }
    pub fn completion_index(&self) -> usize {
        self.completion_index
    }
    pub fn close_completions(&mut self) {
        self.request_id = self.request_id.wrapping_add(1);
        self.completion_stamp = None;
        self.completions.clear();
        self.completion_index = 0;
        self.completion_scroll = 0;
        self.completion_replace_range = None;
        self.completion_replace_ranges.clear();
        self.completion_additional_edits.clear();
        self.completion_lsp_additional_edits.clear();
        if self.popup == PopupKind::Completion {
            self.popup = PopupKind::None;
        }
    }

    pub fn set_signature_help(&mut self, sig: Option<SignatureHelp>) {
        self.signature_help = sig;
        if self.signature_help.is_some() {
            self.popup = PopupKind::Signature;
        } else if self.popup == PopupKind::Signature {
            self.popup = PopupKind::None;
        }
    }
    pub fn signature_help(&self) -> Option<&SignatureHelp> {
        self.signature_help.as_ref()
    }

    pub fn set_hover(&mut self, hover: Option<HoverInfo>) {
        self.hover = hover;
        self.hover_doc = self
            .hover
            .as_ref()
            .map(|hover| crate::MarkdownDoc::parse(&hover.contents))
            .unwrap_or_default();
        if self.hover.is_some() {
            self.popup = PopupKind::Hover;
        } else if self.popup == PopupKind::Hover {
            self.popup = PopupKind::None;
        }
    }
    pub fn hover(&self) -> Option<&HoverInfo> {
        self.hover.as_ref()
    }

    pub fn set_code_actions(&mut self, actions: Vec<CodeActionItem>) {
        self.code_actions = actions;
        self.code_action_index = 0;
        if !self.code_actions.is_empty() {
            self.popup = PopupKind::CodeAction;
        }
    }
    pub fn code_actions(&self) -> &[CodeActionItem] {
        &self.code_actions
    }
    pub fn close_code_actions(&mut self) {
        self.code_actions.clear();
        if self.popup == PopupKind::CodeAction {
            self.popup = PopupKind::None;
        }
    }

    pub fn set_inline_completion(&mut self, item: Option<InlineCompletion>) {
        self.inline_completion = item;
    }
    pub fn inline_completion(&self) -> Option<&InlineCompletion> {
        self.inline_completion.as_ref()
    }
    pub fn accept_inline_completion(&mut self, doc: &mut TextDocument) -> bool {
        let Some(item) = self.inline_completion.take() else {
            return false;
        };
        if let Some(range) = item.range {
            let edit = TextEdit {
                start: range.start,
                end: range.end,
                text: item.text,
            };
            if !doc.can_apply_edits(std::slice::from_ref(&edit)) {
                return false;
            }
            doc.apply_text_edit(&edit);
        } else {
            doc.insert(&item.text);
        }
        true
    }

    pub fn set_inlays(&mut self, inlays: Vec<InlayHint>) {
        self.inlay_version = self.inlay_version.wrapping_add(1);
        self.inlay_source = None;
        self.inlays = inlays;
        self.inlays.sort_by_key(|h| h.position);
    }
    pub(crate) fn line_inlays(&self, line: usize) -> &[InlayHint] {
        let hints = self.inlays();
        let first = hints.partition_point(|h| h.position.line < line);
        let last = hints.partition_point(|h| h.position.line <= line);
        &hints[first..last]
    }
    pub fn inlays(&self) -> &[InlayHint] {
        self.inlay_source
            .as_ref()
            .and_then(|s| s.projected())
            .unwrap_or(&self.inlays)
    }
    pub fn set_breakpoints(&mut self, breakpoints: Vec<Breakpoint>) {
        self.breakpoints = breakpoints;
    }
    pub fn breakpoints(&self) -> &[Breakpoint] {
        &self.breakpoints
    }
    pub fn toggle_breakpoint(&mut self, line: usize) {
        if let Some(i) = self.breakpoints.iter().position(|b| b.line == line) {
            self.breakpoints.remove(i);
        } else {
            self.breakpoints.push(Breakpoint {
                line,
                enabled: true,
                condition: None,
            });
        }
    }

    pub fn set_semantic_tokens(&mut self, tokens: Vec<SemanticToken>) {
        self.semantic_document_version = self.semantic_context_version;
        self.semantic_tokens = tokens;
        self.semantic_tokens_version = self.semantic_tokens_version.wrapping_add(1);
    }

    /// Publish tokens computed from a specific document revision. Returns false
    /// if the editor has moved on since that revision.
    pub fn set_semantic_tokens_for_version(
        &mut self,
        version: u64,
        tokens: Vec<SemanticToken>,
    ) -> bool {
        if self
            .semantic_context_version
            .is_some_and(|current| current != version)
        {
            return false;
        }
        self.set_semantic_tokens(tokens);
        self.semantic_document_version = Some(version);
        true
    }

    pub fn semantic_tokens(&self) -> &[SemanticToken] {
        &self.semantic_tokens
    }

    pub fn set_remote_carets(&mut self, carets: Vec<RemoteCaret>) {
        self.remote_carets = carets;
    }
    pub fn remote_carets(&self) -> &[RemoteCaret] {
        &self.remote_carets
    }
    pub fn upsert_remote_caret(&mut self, caret: RemoteCaret) {
        if let Some(existing) = self.remote_carets.iter_mut().find(|c| c.name == caret.name) {
            *existing = caret;
        } else {
            self.remote_carets.push(caret);
        }
    }

    pub fn apply_lsp_did_change_range(
        &self,
        doc: &mut TextDocument,
        range: LspRange,
        new_text: &str,
    ) -> TextRange {
        apply_lsp_text_edit(doc, range, new_text, self.enc())
    }
    pub fn lsp_position(&self, doc: &TextDocument, pos: TextPosition) -> LspPosition {
        text_position_to_lsp_position(doc, pos, self.enc())
    }
    pub fn text_position(&self, doc: &TextDocument, pos: LspPosition) -> TextPosition {
        lsp_position_to_text_position(doc, pos, self.enc())
    }
    pub fn visible_popup(&self) -> bool {
        self.popup != PopupKind::None
            && (self.popup != PopupKind::Completion || !self.completions.is_empty())
    }

    pub(crate) fn completion_start(&self, doc: &TextDocument) -> Option<TextPosition> {
        (self.popup == PopupKind::Completion && !self.completions.is_empty())
            .then(|| self.completion_replace_bounds(doc, self.completion_index).0)
    }

    fn completion_replace_bounds(
        &self,
        doc: &TextDocument,
        index: usize,
    ) -> (TextPosition, TextPosition) {
        if let Some(range) = self
            .completion_replace_ranges
            .get(index)
            .copied()
            .flatten()
            .or(self.completion_replace_range)
        {
            return (range.start, range.end);
        }
        if doc.has_selection() {
            return (doc.selection_start(), doc.selection_end());
        }
        let caret = doc.caret();
        let prefix_len = doc.word_before_caret().len();
        let start_col = caret.column.saturating_sub(prefix_len);
        (TextPosition::new(caret.line, start_col), caret)
    }

    pub fn accept_completion_at(&mut self, doc: &mut TextDocument, index: usize) -> bool {
        self.cancel_stale(doc);
        let Some(item) = self.completions.get(index).cloned() else {
            return false;
        };
        let text = item.insert_text.unwrap_or(item.label);
        let (start, end) = self.completion_replace_bounds(doc, index);
        let is_snippet = looks_like_snippet(&text);
        let enc = self.enc();
        let mut extra = self
            .completion_additional_edits
            .get(index)
            .cloned()
            .unwrap_or_default();
        if let Some(lsp_list) = self.completion_lsp_additional_edits.get(index) {
            for e in lsp_list {
                let Some(edit) = checked_edit(doc, e, enc) else {
                    self.close_completions();
                    return false;
                };
                extra.push(edit);
            }
        }
        self.close_completions();
        extra.push(TextEdit { start, end, text });
        if !doc.can_apply_edits(&extra) {
            return false;
        }
        let main = extra.pop().unwrap();
        let mut offset = doc.offset_of(start);
        for e in &extra {
            if e.end <= start {
                offset = offset + e.text.replace("\r\n", "\n").len()
                    - (doc.offset_of(e.end) - doc.offset_of(e.start));
            }
        }
        if is_snippet && self.defer_snippet_expansion {
            doc.begin_undo_group();
            doc.apply_edits(&extra);
            let from = doc.position_of(offset);
            let to = if start.line == end.line {
                TextPosition::new(from.line, from.column + end.column - start.column)
            } else {
                TextPosition::new(from.line + end.line - start.line, end.column)
            };
            self.pending_snippet = Some(crate::snippets::SnippetSession::start_replacing(
                doc, from, to, &main.text, None,
            ));
            doc.end_undo_group();
        } else {
            let caret = offset + main.text.replace("\r\n", "\n").len();
            extra.push(main);
            if !doc.apply_edits(&extra) {
                return false;
            }
            doc.move_to(doc.position_of(caret), false);
        }
        true
    }

    fn sync_completion_scroll(&mut self) {
        const VISIBLE: usize = 8;
        if self.completion_index < self.completion_scroll {
            self.completion_scroll = self.completion_index;
        } else if self.completion_index >= self.completion_scroll + VISIBLE {
            self.completion_scroll = self.completion_index + 1 - VISIBLE;
        }
    }

    /// Handle keyboard/pointer input for active service popups. Returns true when consumed.
    pub fn handle_event(
        &mut self,
        ctx: &mut EventCtx,
        doc: &mut TextDocument,
        event: &Event,
    ) -> bool {
        self.handle_event_at(ctx, doc, event, None)
    }

    /// The editor supplies its shaped caret anchor, including all virtual rows.
    pub(crate) fn handle_event_at(
        &mut self,
        ctx: &mut EventCtx,
        doc: &mut TextDocument,
        event: &Event,
        geometry: Option<(EditorLayout, Vec2)>,
    ) -> bool {
        self.cancel_stale(doc);
        match &event.event {
            InputEvent::Key {
                key, down: true, ..
            } => {
                let ctrl = event.modifiers.primary();
                if ctrl && *key == Key::Space {
                    // owner should request completions; we just mark intent by keeping state.
                    return false;
                }
                match self.popup {
                    PopupKind::Completion if !self.completions.is_empty() => match *key {
                        Key::Down => {
                            self.completion_index = (self.completion_index + 1)
                                .min(self.completions.len().saturating_sub(1));
                            self.sync_completion_scroll();
                            ctx.consume();
                            ctx.redraw();
                            return true;
                        }
                        Key::Up => {
                            self.completion_index = self.completion_index.saturating_sub(1);
                            self.sync_completion_scroll();
                            ctx.consume();
                            ctx.redraw();
                            return true;
                        }
                        Key::PageDown => {
                            self.completion_index = (self.completion_index + 8)
                                .min(self.completions.len().saturating_sub(1));
                            self.sync_completion_scroll();
                            ctx.consume();
                            ctx.redraw();
                            return true;
                        }
                        Key::PageUp => {
                            self.completion_index = self.completion_index.saturating_sub(8);
                            self.sync_completion_scroll();
                            ctx.consume();
                            ctx.redraw();
                            return true;
                        }
                        Key::Enter | Key::KeypadEnter | Key::Tab => {
                            let idx = self.completion_index;
                            let _ = self.accept_completion_at(doc, idx);
                            ctx.consume();
                            ctx.redraw();
                            return true;
                        }
                        Key::Escape => {
                            self.close_completions();
                            ctx.consume();
                            ctx.redraw();
                            return true;
                        }
                        _ => {}
                    },
                    PopupKind::CodeAction if !self.code_actions.is_empty() => match *key {
                        Key::Down => {
                            self.code_action_index = (self.code_action_index + 1)
                                .min(self.code_actions.len().saturating_sub(1));
                            ctx.consume();
                            ctx.redraw();
                            return true;
                        }
                        Key::Up => {
                            self.code_action_index = self.code_action_index.saturating_sub(1);
                            ctx.consume();
                            ctx.redraw();
                            return true;
                        }
                        Key::Enter | Key::KeypadEnter | Key::Tab => {
                            if let Some(action) =
                                self.code_actions.get(self.code_action_index).cloned()
                            {
                                if let Some(edit) = action.edit {
                                    doc.apply_text_edit(&edit);
                                }
                            }
                            self.close_code_actions();
                            ctx.consume();
                            ctx.redraw();
                            return true;
                        }
                        Key::Escape => {
                            self.close_code_actions();
                            ctx.consume();
                            ctx.redraw();
                            return true;
                        }
                        _ => {}
                    },
                    PopupKind::Signature | PopupKind::Hover => {
                        if *key == Key::Escape {
                            self.popup = PopupKind::None;
                            self.signature_help = None;
                            self.hover = None;
                            ctx.consume();
                            ctx.redraw();
                            return true;
                        }
                    }
                    _ => {}
                }
                if *key == Key::Escape && self.inline_completion.is_some() {
                    self.inline_completion = None;
                    ctx.consume();
                    ctx.redraw();
                    return true;
                }
                if ((*key == Key::Tab && !ctrl) || (*key == Key::Right && ctrl))
                    && self.inline_completion.is_some()
                {
                    if self.accept_inline_completion(doc) {
                        ctx.consume();
                        ctx.redraw();
                        return true;
                    }
                }
            }
            InputEvent::Pointer(p) if p.phase == Phase::Down && p.button == MouseButton::Left => {
                if self.popup == PopupKind::Completion && !self.completions.is_empty() {
                    let (layout, anchor) = geometry.unwrap_or_else(|| {
                        let layout = self.approx_layout(ctx);
                        (layout, self.default_popup_anchor(ctx, doc, layout))
                    });
                    let container = popup_container(ctx.viewport, layout);
                    let rect = self.completion_rect(anchor, layout.line_height, container);
                    if rect.contains(p.position) {
                        let rel_y = p.position.y - (rect.y + 4.0);
                        if rel_y >= 0.0 {
                            let row = (rel_y / 20.0).floor() as usize;
                            let idx = self.completion_scroll + row;
                            if row < self.completions.len().min(8) && idx < self.completions.len() {
                                self.completion_index = idx;
                                let _ = self.accept_completion_at(doc, idx);
                                ctx.consume();
                                ctx.redraw();
                                return true;
                            }
                        }
                        // Padding and detail text belong to the popup, not the editor underneath.
                        ctx.consume();
                        return true;
                    } else {
                        self.close_completions();
                        ctx.redraw();
                    }
                } else if self.popup == PopupKind::CodeAction && !self.code_actions.is_empty() {
                    let (layout, anchor) = geometry.unwrap_or_else(|| {
                        let layout = self.approx_layout(ctx);
                        (layout, self.default_popup_anchor(ctx, doc, layout))
                    });
                    let container = popup_container(ctx.viewport, layout);
                    let rect = self.code_action_rect(anchor, layout.line_height, container);
                    if rect.contains(p.position) {
                        let rel_y = p.position.y - (rect.y + 4.0);
                        if rel_y >= 0.0 {
                            let idx = (rel_y / 20.0).floor() as usize;
                            if let Some(action) = self.code_actions.get(idx).cloned() {
                                if let Some(edit) = action.edit {
                                    doc.apply_text_edit(&edit);
                                }
                                self.close_code_actions();
                                ctx.consume();
                                ctx.redraw();
                                return true;
                            }
                        }
                    } else {
                        self.close_code_actions();
                        ctx.redraw();
                    }
                } else if self.popup == PopupKind::Hover
                    && self
                        .hover_card()
                        .is_some_and(|card| card.contains(p.position))
                {
                    // A press on the card stays with it; on its button it is the host's to act on.
                    if self.hover_button().is_some_and(|b| b.contains(p.position)) {
                        self.hover_action_pressed = true;
                        self.popup = PopupKind::None;
                        self.hover = None;
                    }
                    ctx.consume();
                    ctx.redraw();
                    return true;
                } else if matches!(self.popup, PopupKind::Hover | PopupKind::Signature) {
                    self.popup = PopupKind::None;
                    self.hover = None;
                    self.signature_help = None;
                    ctx.redraw();
                }
            }
            _ => {}
        }
        false
    }

    fn approx_layout(&self, ctx: &EventCtx) -> EditorLayout {
        let px = 14.0;
        let adv = ctx.font.measure("M", px).x.max(px * 0.6);
        EditorLayout {
            bounds: ctx.bounds,
            text_origin_x: ctx.bounds.x + 48.0,
            line_height: ctx.font.line_height(px).max(1.0),
            char_advance: adv,
            scroll: Vec2::ZERO,
            font_px: px,
        }
    }

    pub fn diagnostic_for_line(&self, line: usize) -> Option<&DiagnosticDecoration> {
        self.diagnostics
            .iter()
            .find(|d| line >= d.range.start.line && line <= d.range.end.line)
    }

    pub fn diagnostic_at(&self, pos: TextPosition) -> Option<&DiagnosticDecoration> {
        self.diagnostics.iter().find(|d| {
            pos.line >= d.range.start.line
                && pos.line <= d.range.end.line
                && (pos.line != d.range.start.line || pos.column >= d.range.start.column)
                && (pos.line != d.range.end.line || pos.column <= d.range.end.column)
        })
    }

    /// Total width of inlay hints on `line` whose byte columns fall in `[from..to)`.
    pub fn inlays_width_between(
        &self,
        font: &horizon_graphics::Font,
        font_px: f32,
        line: usize,
        from: usize,
        to: usize,
    ) -> f32 {
        let mut total = 0.0f32;
        for inlay in self.line_inlays(line) {
            if inlay.position.line == line
                && inlay.position.column >= from
                && inlay.position.column < to
            {
                total += inlay_pill_total_width(font, font_px, inlay);
            }
        }
        total
    }

    fn x_with_inlays(
        &self,
        font: &horizon_graphics::Font,
        layout: EditorLayout,
        line: usize,
        line_text: &str,
        byte_col: usize,
        row_start: usize,
        row_indent: f32,
    ) -> f32 {
        let start = row_start.min(line_text.len());
        let col = clamp_char_boundary(line_text, byte_col).max(start);
        let text_w = if col > start {
            layout.x_for_byte(font, &line_text[start..], col - start, self.tab_width)
        } else {
            0.0
        };
        let inlay_w = self.inlays_width_between(font, layout.font_px, line, start, col);
        layout.text_origin_x - layout.scroll.x + row_indent + text_w + inlay_w
    }

    /// Paint per-row decorations (diagnostic squiggles, semantic tokens overlay, breakpoint gutter dot, inlays, remote carets, inline completion).
    pub fn paint_row(
        &self,
        ctx: &mut Paint<'_>,
        doc: &TextDocument,
        layout: EditorLayout,
        line: usize,
        row_index: usize,
        line_text: &str,
    ) {
        self.paint_row_slice(
            ctx,
            doc,
            layout,
            line,
            row_index,
            0,
            line_text.len(),
            0.0,
            true,
            line_text,
        );
    }

    /// Paint per-row decorations for a wrapped or full row slice `[row_start..row_end]` using actual `Font` metrics.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_row_slice(
        &self,
        ctx: &mut Paint<'_>,
        doc: &TextDocument,
        layout: EditorLayout,
        line: usize,
        row_index: usize,
        row_start: usize,
        row_end: usize,
        row_indent: f32,
        is_last_row_of_line: bool,
        line_text: &str,
    ) {
        let font = ctx.font;
        self.paint_row_mapped(
            ctx,
            doc,
            layout,
            line,
            row_index,
            row_start,
            row_end,
            is_last_row_of_line,
            line_text,
            &|col| self.x_with_inlays(font, layout, line, line_text, col, row_start, row_indent),
            &|col| self.x_with_inlays(font, layout, line, line_text, col, row_start, row_indent),
            &|s, e| {
                let x = |col| {
                    self.x_with_inlays(font, layout, line, line_text, col, row_start, row_indent)
                };
                let (a, b) = (x(s), x(e));
                std::iter::once((a.min(b), (a - b).abs()))
            },
        );
    }
    pub(crate) fn paint_row_mapped<I: IntoIterator<Item = (f32, f32)>>(
        &self,
        ctx: &mut Paint<'_>,
        doc: &TextDocument,
        layout: EditorLayout,
        line: usize,
        row_index: usize,
        row_start: usize,
        row_end: usize,

        is_last_row_of_line: bool,
        line_text: &str,
        x_at: &impl Fn(usize) -> f32,
        inlay_x: &impl Fn(usize) -> f32,
        boxes: &impl Fn(usize, usize) -> I,
    ) {
        let font = ctx.font;
        let theme = ctx.theme;
        let canvas = &mut *ctx.canvas;
        let y = layout.bounds.y - layout.scroll.y + row_index as f32 * layout.line_height;
        let row_end = clamp_char_boundary(line_text, row_end);
        let row_start = clamp_char_boundary(line_text, row_start.min(row_end));

        // breakpoints in gutter (on the first row of the logical line)
        if row_start == 0 && self.paint_breakpoint_dots {
            if let Some(bp) = self.breakpoints.iter().find(|b| b.line == line) {
                let color = if bp.enabled {
                    Color::rgb8(220, 80, 80)
                } else {
                    theme.muted
                };
                let gx = layout.bounds.x + 6.0;
                canvas.fill_rect(
                    Rect::new(gx, y + layout.line_height * 0.25, 10.0, 10.0),
                    color,
                );
            }
        }

        // semantic tokens (fallback underline when standalone without CodeEditor text overlay)
        if self.paint_semantic_underlines {
            for tok in &self.semantic_tokens {
                if line < tok.range.start.line || line > tok.range.end.line {
                    continue;
                }
                let (sb, eb) = line_byte_bounds(line_text, line, tok.range);
                let s = sb.max(row_start);
                let e = eb.min(row_end);
                if e <= s {
                    continue;
                }
                for (x0, w) in boxes(s, e) {
                    let w = w.max(2.0);
                    let c = crate::rich_text::syntax_color(
                        theme,
                        crate::editor::map_semantic_kind(tok.kind),
                    );
                    canvas.fill_rect(
                        Rect::new(x0, y + layout.line_height - 2.0, w, 1.0),
                        c.with_alpha(0.35),
                    );
                }
            }
        }
        // diagnostics squiggles
        for diag in &self.diagnostics {
            if line < diag.range.start.line || line > diag.range.end.line {
                continue;
            }
            let (sb, eb) = line_byte_bounds(line_text, line, diag.range);
            let s = sb.max(row_start);
            let e = eb.min(row_end);
            if e <= s
                && !(sb == eb
                    && sb >= row_start
                    && sb <= row_end
                    && diag.range.start.line == diag.range.end.line)
            {
                continue;
            }
            let mut draw = |x0: f32, w: f32| {
                let w = w.max((layout.line_height * 0.4).max(4.0));
                let color = severity_color(diag.severity);
                if diag.severity == DiagnosticSeverity::Hint {
                    draw_hint_dots(canvas, x0, y + layout.line_height - 2.5, w, color);
                } else {
                    draw_squiggle(
                        canvas,
                        x0,
                        y + layout.line_height - 2.5,
                        w,
                        layout.line_height,
                        color,
                    );
                }
            };
            if s == e {
                draw(x_at(s), 0.);
            } else {
                for (x, w) in boxes(s, e) {
                    draw(x, w);
                }
            }
        }

        // inlays
        let mut last_hint = None;
        let mut offset = 0.;
        for inlay in self.line_inlays(line) {
            if inlay.position.line != line {
                continue;
            }
            let col = clamp_char_boundary(line_text, inlay.position.column);
            if col < row_start || col > row_end || (col == row_end && !is_last_row_of_line) {
                continue;
            }
            let mut x = inlay_x(col);
            if last_hint != Some(col) {
                offset = 0.;
            }
            x += offset;
            offset += inlay_pill_total_width(font, layout.font_px, inlay);
            last_hint = Some(col);
            if inlay.padding_left {
                x += 4.0;
            }
            let pill_px = (layout.font_px * 0.85).max(8.0);
            let text_w = font.measure(&inlay.label, pill_px).x;
            let pill_w = text_w + 6.0;
            canvas.fill_rect(
                Rect::new(x, y + 2.0, pill_w, (layout.line_height - 4.0).max(4.0)),
                theme.surface.with_alpha(0.9),
            );
            canvas.text(
                font,
                &inlay.label,
                Vec2::new(
                    x + 3.0,
                    y + (layout.line_height - font.line_height(pill_px)) * 0.5,
                ),
                pill_px,
                theme.muted,
            );
        }

        // remote carets/selections
        for rc in &self.remote_carets {
            if let Some(sel) = rc.selection {
                if line >= sel.start.line && line <= sel.end.line {
                    let (sb, eb) = line_byte_bounds(line_text, line, sel);
                    let s = sb.max(row_start);
                    let e = eb.min(row_end);
                    if e > s {
                        for (x0, w) in boxes(s, e) {
                            canvas.fill_rect(
                                Rect::new(x0, y, w.max(2.0), layout.line_height),
                                rc.color.with_alpha(0.20),
                            );
                        }
                    }
                }
            }
            if rc.position.line == line {
                let col = clamp_char_boundary(line_text, rc.position.column);
                if col >= row_start && (col < row_end || (col == row_end && is_last_row_of_line)) {
                    let x = x_at(col);
                    canvas.fill_rect(Rect::new(x, y, 2.0, layout.line_height), rc.color);
                    let name_w = (font.measure(&rc.name, 10.0).x + 6.0).max(20.0);
                    canvas.fill_rect(Rect::new(x, y - 14.0, name_w, 14.0), rc.color);
                    canvas.text(
                        font,
                        &rc.name,
                        Vec2::new(x + 3.0, y - 13.0),
                        10.0,
                        Color::WHITE,
                    );
                }
            }
        }

        // inline completion ghost preview at caret
        if let Some(inline) = &self.inline_completion
            && self.completions.is_empty()
        {
            let caret = doc.caret();
            if caret.line == line {
                let col = clamp_char_boundary(line_text, caret.column);
                if col >= row_start && (col < row_end || (col == row_end && is_last_row_of_line)) {
                    let x = x_at(col);
                    let preview: &str = inline.text.lines().next().unwrap_or("");
                    if !preview.is_empty() {
                        canvas.text(
                            font,
                            preview,
                            Vec2::new(x, y + 2.0),
                            layout.font_px,
                            theme.muted.with_alpha(0.7),
                        );
                    }
                }
            }
        }
    }

    fn default_popup_anchor(
        &self,
        ctx: &EventCtx,
        doc: &TextDocument,
        layout: EditorLayout,
    ) -> Vec2 {
        let caret = doc.caret();
        let line_text = line_slice(doc, caret.line);
        let x = self.x_with_inlays(
            &ctx.font,
            layout,
            caret.line,
            line_text,
            caret.column,
            0,
            0.0,
        );
        let y = layout.bounds.y - layout.scroll.y + (caret.line + 1) as f32 * layout.line_height;
        Vec2::new(x.max(layout.bounds.x + 4.0), y)
    }

    /// Paint popup overlays (completion, signature help, hover, code actions).
    pub fn paint_overlay(&self, ctx: &mut Paint<'_>, doc: &TextDocument, layout: EditorLayout) {
        self.paint_overlay_at(ctx, doc, layout, None);
    }

    /// Paint popup overlays anchored at an explicit caret screen position (accounting for folding/wrap).
    pub fn paint_overlay_at(
        &self,
        ctx: &mut Paint<'_>,
        doc: &TextDocument,
        layout: EditorLayout,
        caret_display_pos: Option<Vec2>,
    ) {
        let caret = doc.caret();
        let anchor = if let Some(pos) = caret_display_pos {
            pos
        } else {
            let line_text = line_slice(doc, caret.line);
            let x = self.x_with_inlays(
                ctx.font,
                layout,
                caret.line,
                line_text,
                caret.column,
                0,
                0.0,
            );
            let y =
                layout.bounds.y - layout.scroll.y + (caret.line + 1) as f32 * layout.line_height;
            Vec2::new(x.max(layout.bounds.x + 4.0), y)
        };
        let container = popup_container(ctx.viewport, layout);
        match self.popup {
            PopupKind::Completion => {
                self.paint_completion(ctx, anchor, layout.line_height, container)
            }
            PopupKind::Signature => {
                self.paint_signature(ctx, anchor, layout.line_height, container)
            }
            PopupKind::Hover => self.paint_hover(ctx, anchor, layout.line_height, container),
            PopupKind::CodeAction => {
                self.paint_code_actions(ctx, anchor, layout.line_height, container)
            }
            PopupKind::None => {
                if let Some(diag) = self.diagnostic_for_line(caret.line) {
                    self.paint_diagnostic(ctx, anchor, layout.line_height, container, diag);
                }
            }
        }
    }

    pub(crate) fn completion_rect(&self, anchor: Vec2, line_h: f32, container: Rect) -> Rect {
        const MARGIN: f32 = 6.0;
        let w = (container.width - 2.0 * MARGIN).clamp(0.0, 360.0);
        let item_h = 20.0f32;
        let visible = self.completions.len().min(8);
        let selected_detail = self
            .completions
            .get(self.completion_index)
            .and_then(|c| c.detail.as_deref())
            .filter(|d| !d.is_empty());
        let footer_h = if selected_detail.is_some() { 22.0 } else { 0.0 };
        let h = visible as f32 * item_h + 8.0 + footer_h;
        let h = h.min((container.height - 2.0 * MARGIN).max(0.0));
        let left = container.x + MARGIN;
        let top = container.y + MARGIN;
        let last_y = (container.bottom() - MARGIN - h).max(top);
        let y = if anchor.y > last_y {
            anchor.y - line_h - h
        } else {
            anchor.y
        };
        Rect::new(
            anchor
                .x
                .clamp(left, (container.right() - MARGIN - w).max(left)),
            y.clamp(top, last_y),
            w,
            h,
        )
    }

    fn code_action_rect(&self, anchor: Vec2, line_h: f32, container: Rect) -> Rect {
        let w = 320.0f32.min((container.width - 16.0).max(160.0));
        let item_h = 20.0f32;
        let h = (self.code_actions.len().min(6) as f32 * item_h + 8.0).min(140.0);
        clamp_popup_rect(anchor, Vec2::new(w, h), line_h, container)
    }

    fn paint_completion(&self, ctx: &mut Paint<'_>, anchor: Vec2, line_h: f32, container: Rect) {
        if self.completions.is_empty() {
            return;
        }
        let item_h = 20.0f32;
        let visible = self.completions.len().min(8);
        let max_start = self.completions.len().saturating_sub(visible);
        let scroll = self.completion_scroll.min(max_start);
        let rect = self.completion_rect(anchor, line_h, container);
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let selected = self.completions.get(self.completion_index);
        let selected_detail = selected
            .and_then(|c| c.detail.as_deref())
            .filter(|d| !d.is_empty());
        let footer_h = if selected_detail.is_some() { 22.0 } else { 0.0 };
        let c = &mut *ctx.canvas;
        c.fill_rect(rect, ctx.theme.elevated);
        c.stroke_rect(rect, 4.0, 1.0, ctx.theme.border);
        c.clipped(rect, |c| {
            for (row, (i, item)) in self
                .completions
                .iter()
                .enumerate()
                .skip(scroll)
                .take(visible)
                .enumerate()
            {
                let y = rect.y + 4.0 + row as f32 * item_h;
                if i == self.completion_index {
                    c.fill_rect(
                        Rect::new(rect.x + 2.0, y, rect.width - 4.0, item_h),
                        ctx.theme.selection,
                    );
                }
                let mut label = item.label.clone();
                if let Some(kind) = &item.kind {
                    label = format!("[{kind}] {label}");
                }
                c.text(
                    ctx.font,
                    &label,
                    Vec2::new(rect.x + 8.0, y + 2.0),
                    13.0,
                    ctx.theme.text,
                );
            }
            if self.completions.len() > visible {
                let track_h = visible as f32 * item_h;
                let thumb_h =
                    (track_h * (visible as f32 / self.completions.len() as f32)).max(10.0);
                let t = scroll as f32 / max_start.max(1) as f32;
                c.fill_rect(
                    Rect::new(
                        rect.right() - 5.0,
                        rect.y + 4.0 + t * (track_h - thumb_h),
                        3.0,
                        thumb_h,
                    ),
                    ctx.theme.muted.with_alpha(0.6),
                );
            }
            if let Some(detail) = selected_detail {
                let fy = rect.bottom() - footer_h;
                c.fill_rect(
                    Rect::new(rect.x + 2.0, fy, rect.width - 4.0, 1.0),
                    ctx.theme.border,
                );
                c.text(
                    ctx.font,
                    detail,
                    Vec2::new(rect.x + 8.0, fy + 4.0),
                    11.5,
                    ctx.theme.muted,
                );
            }
        });
        if let Some(doc_text) = selected
            .and_then(|c| c.documentation.as_deref())
            .filter(|d| !d.is_empty())
        {
            let doc_w = 280.0f32.min((container.width - 24.0).max(140.0));
            let doc_lines = wrap_text_with_font(ctx.font, doc_text, 12.0, doc_w - 16.0);
            let doc_lh = ctx.font.line_height(12.0).max(15.0);
            let doc_h = (doc_lines.len().clamp(1, 10) as f32 * doc_lh + 14.0).min(180.0);
            let doc_x = if rect.right() + 6.0 + doc_w <= container.right() - 4.0 {
                rect.right() + 6.0
            } else if rect.x - 6.0 - doc_w >= container.x + 4.0 {
                rect.x - 6.0 - doc_w
            } else {
                (container.right() - doc_w - 4.0).max(container.x + 4.0)
            };
            let doc_rect = Rect::new(
                doc_x,
                rect.y
                    .min((container.bottom() - doc_h - 4.0).max(container.y + 4.0)),
                doc_w,
                doc_h,
            );
            c.fill_rect(doc_rect, ctx.theme.elevated);
            c.stroke_rect(doc_rect, 4.0, 1.0, ctx.theme.border);
            for (idx, line) in doc_lines.iter().take(10).enumerate() {
                c.text(
                    ctx.font,
                    line,
                    Vec2::new(doc_rect.x + 8.0, doc_rect.y + 7.0 + idx as f32 * doc_lh),
                    12.0,
                    ctx.theme.muted,
                );
            }
        }
    }
    fn paint_signature(&self, ctx: &mut Paint<'_>, anchor: Vec2, line_h: f32, container: Rect) {
        let Some(sig) = &self.signature_help else {
            return;
        };
        let w = 420.0f32.min((container.width - 16.0).max(180.0));
        let px = 12.5;
        let row_h = ctx.font.line_height(px).max(16.0);
        let mut lines = wrap_text_with_font(ctx.font, &sig.label, px, w - 16.0);
        if let Some(active) = sig.active_parameter.and_then(|i| sig.parameters.get(i)) {
            lines.push(format!("Active: {active}"));
        }
        if let Some(doc) = &sig.documentation {
            lines.extend(wrap_text_with_font(ctx.font, doc, px, w - 16.0));
        }
        let h = (lines.len().max(1) as f32 * row_h + 14.0).min(180.0);
        let preferred = Vec2::new(anchor.x, anchor.y - line_h - h - 4.0);
        let rect = clamp_popup_rect(preferred, Vec2::new(w, h), line_h, container);
        let c = &mut *ctx.canvas;
        c.fill_rect(rect, ctx.theme.elevated);
        c.stroke_rect(rect, 4.0, 1.0, ctx.theme.border);
        for (idx, line) in lines.iter().take(10).enumerate() {
            let color = if idx == 0 {
                ctx.theme.text
            } else if sig.active_parameter.is_some() && line.starts_with("Active: ") {
                ctx.theme.accent
            } else {
                ctx.theme.muted
            };
            c.text(
                ctx.font,
                line,
                Vec2::new(rect.x + 8.0, rect.y + 6.0 + idx as f32 * row_h),
                px,
                color,
            );
        }
    }
    /// Where the hover card is on screen, as last painted; `None` while there is none.
    #[must_use]
    pub fn hover_card(&self) -> Option<Rect> {
        let (card, _) = self.hover_card.get();
        (self.hover.is_some() && !card.is_empty()).then_some(card)
    }

    /// Where the hover's button is, for a hover that has one.
    #[must_use]
    pub fn hover_button(&self) -> Option<Rect> {
        let (_, button) = self.hover_card.get();
        self.hover_card()
            .filter(|_| !button.is_empty())
            .map(|_| button)
    }

    /// The part of the window the hover card stays off, `None` for none.
    pub(crate) fn keep_popups_off(&self, area: Option<Rect>) {
        self.keep_clear.set(area);
    }

    /// Whether the hover's button was pressed. Taken once.
    pub fn take_hover_action(&mut self) -> bool {
        std::mem::take(&mut self.hover_action_pressed)
    }

    fn paint_hover(&self, ctx: &mut Paint<'_>, anchor: Vec2, line_h: f32, container: Rect) {
        let Some(hover) = &self.hover else {
            return;
        };
        let w = 420.0f32.min((container.width - 16.0).max(180.0));
        let px = 12.5;
        let row_h = ctx.font.line_height(px).max(16.0);
        let mono = horizon_graphics::Font::mono();
        let text_h = self
            .hover_doc
            .measure_card(w - 20.0, ctx.font, &mono, ctx.theme);
        // The button keeps its room at the foot, whatever the length of the text.
        let foot = if hover.action.is_empty() { 0.0 } else { 30.0 };
        let h = (text_h.max(row_h) + 14.0).min(280.0) + foot;
        let mut rect = clamp_popup_rect(anchor, Vec2::new(w, h), line_h, container);
        if let Some(room) = self.keep_clear.get() {
            rect = rect_clear_of(rect, anchor, line_h, container, room);
        }
        let c = &mut *ctx.canvas;
        c.fill_rect(rect, ctx.theme.elevated);
        c.stroke_rect(rect, 4.0, 1.0, ctx.theme.border);
        let inner = Rect::new(
            rect.x + 10.0,
            rect.y + 7.0,
            (rect.width - 20.0).max(0.0),
            (rect.height - foot - 14.0).max(0.0),
        );
        let (doc, font, theme) = (&self.hover_doc, ctx.font, ctx.theme);
        c.clipped(inner, |c| doc.paint_card(c, inner, font, &mono, theme));
        let mut button = Rect::ZERO;
        if !hover.action.is_empty() {
            let text = ctx.font.measure(&hover.action, px).x;
            button = Rect::new(
                rect.x + 8.0,
                rect.bottom() - 30.0,
                (text + 20.0).min(rect.width - 16.0),
                24.0,
            );
            c.rounded_rect(button, 5.0, ctx.theme.accent);
            c.text(
                ctx.font,
                &hover.action,
                Vec2::new(button.x + 10.0, button.y + (24.0 - row_h) * 0.5),
                px,
                ctx.theme.on_accent,
            );
        }
        self.hover_card.set((rect, button));
    }
    fn paint_code_actions(&self, ctx: &mut Paint<'_>, anchor: Vec2, line_h: f32, container: Rect) {
        if self.code_actions.is_empty() {
            return;
        }
        let item_h = 20.0f32;
        let rect = self.code_action_rect(anchor, line_h, container);
        let c = &mut *ctx.canvas;
        c.fill_rect(rect, ctx.theme.elevated);
        c.stroke_rect(rect, 4.0, 1.0, ctx.theme.border);
        for (i, action) in self.code_actions.iter().take(6).enumerate() {
            let y = rect.y + 4.0 + i as f32 * item_h;
            if i == self.code_action_index {
                c.fill_rect(
                    Rect::new(rect.x + 2.0, y, rect.width - 4.0, item_h),
                    ctx.theme.selection,
                );
            }
            c.text(
                ctx.font,
                &action.title,
                Vec2::new(rect.x + 8.0, y + 2.0),
                13.0,
                ctx.theme.text,
            );
        }
    }
    fn paint_diagnostic(
        &self,
        ctx: &mut Paint<'_>,
        anchor: Vec2,
        line_h: f32,
        container: Rect,
        diag: &DiagnosticDecoration,
    ) {
        let w = 420.0f32.min((container.width - 16.0).max(180.0));
        let px = 12.0;
        let row_h = ctx.font.line_height(px).max(16.0);
        let lines = wrap_text_with_font(ctx.font, &diag.message, px, w - 16.0);
        let h = (lines.len().max(1) as f32 * row_h + 14.0).min(160.0);
        let rect = clamp_popup_rect(anchor, Vec2::new(w, h), line_h, container);
        let c = &mut *ctx.canvas;
        c.fill_rect(rect, ctx.theme.elevated);
        c.stroke_rect(rect, 4.0, 1.0, severity_color(diag.severity));
        for (idx, line) in lines.iter().take(9).enumerate() {
            c.text(
                ctx.font,
                line,
                Vec2::new(rect.x + 8.0, rect.y + 7.0 + idx as f32 * row_h),
                px,
                ctx.theme.text,
            );
        }
    }
}

fn popup_container(viewport: Rect, layout: EditorLayout) -> Rect {
    if viewport.width > 0.0 && viewport.height > 0.0 {
        viewport
    } else {
        layout.bounds
    }
}

fn looks_like_snippet(text: &str) -> bool {
    let bytes = text.as_bytes();
    for i in 0..bytes.len().saturating_sub(1) {
        if bytes[i] == b'$' {
            let next = bytes[i + 1];
            if next == b'{' || next.is_ascii_digit() {
                if i == 0 || bytes[i - 1] != b'\\' {
                    return true;
                }
            }
        }
    }
    false
}

pub(crate) fn inlay_pill_total_width(
    font: &horizon_graphics::Font,
    font_px: f32,
    inlay: &InlayHint,
) -> f32 {
    let pill_px = (font_px * 0.85).max(8.0);
    let mut w = font.measure(&inlay.label, pill_px).x + 6.0;
    if inlay.padding_left {
        w += 4.0;
    }
    if inlay.padding_right {
        w += 4.0;
    }
    w
}

fn clamp_char_boundary(s: &str, mut col: usize) -> usize {
    col = col.min(s.len());
    while col > 0 && !s.is_char_boundary(col) {
        col -= 1;
    }
    col
}

fn line_byte_bounds(line_text: &str, line: usize, range: TextRange) -> (usize, usize) {
    let s = if range.start.line == line {
        clamp_char_boundary(line_text, range.start.column)
    } else {
        0
    };
    let e = if range.end.line == line {
        clamp_char_boundary(line_text, range.end.column)
    } else {
        line_text.len()
    };
    (s, e.max(s))
}

fn clamp_popup_rect(anchor: Vec2, size: Vec2, line_h: f32, bounds: Rect) -> Rect {
    let mut x = anchor.x;
    let mut y = anchor.y;
    if x + size.x > bounds.right() - 4.0 {
        x = (bounds.right() - size.x - 4.0).max(bounds.x + 4.0);
    }
    if x < bounds.x + 4.0 {
        x = bounds.x + 4.0;
    }
    if y + size.y > bounds.bottom() - 4.0 {
        let above = anchor.y - line_h - size.y - 4.0;
        y = if above >= bounds.y + 4.0 {
            above
        } else {
            (bounds.bottom() - size.y - 4.0).max(bounds.y + 4.0)
        };
    }
    if y < bounds.y + 4.0 {
        y = bounds.y + 4.0;
    }
    Rect::new(x, y, size.x, size.y)
}

/// `card` moved off `avoid`: above both the line and the area, else under the area, and no
/// taller than the side that has more room.
fn rect_clear_of(card: Rect, anchor: Vec2, line_h: f32, bounds: Rect, avoid: Rect) -> Rect {
    let covers = card.x < avoid.right()
        && card.right() > avoid.x
        && card.y < avoid.bottom()
        && card.bottom() > avoid.y;
    if !covers {
        return card;
    }
    let floor = (anchor.y - line_h).min(avoid.y) - 4.0;
    let ceiling = anchor.y.max(avoid.bottom()) + 4.0;
    let over = floor - bounds.y - 4.0;
    let under = bounds.bottom() - 4.0 - ceiling;
    let above = card.height <= over || (card.height > under && over >= under);
    let height = card.height.min(if above { over } else { under });
    // With no room on either side the card stays where it was. A card of one line is shorter than
    // the least a long one is cut to, and moves whole.
    if height < card.height.min(48.0) {
        return card;
    }
    let y = if above { floor - height } else { ceiling };
    Rect::new(card.x, y, card.width, height)
}

fn wrap_text_with_font(
    font: &horizon_graphics::Font,
    text: &str,
    px: f32,
    max_width: f32,
) -> Vec<String> {
    let max_width = max_width.max(48.0);
    let mut out = Vec::new();
    for raw in text.lines() {
        if raw.is_empty() {
            out.push(String::new());
            continue;
        }
        let ranges = font.wrap(raw, px, max_width);
        if ranges.is_empty() {
            out.push(raw.to_owned());
        } else {
            for r in ranges {
                out.push(raw[r].to_owned());
            }
        }
    }
    out
}

fn severity_color(sev: DiagnosticSeverity) -> Color {
    match sev {
        DiagnosticSeverity::Error => Color::rgb8(240, 80, 80),
        DiagnosticSeverity::Warning => Color::rgb8(240, 180, 60),
        DiagnosticSeverity::Information => Color::rgb8(90, 170, 255),
        DiagnosticSeverity::Hint => Color::rgb8(140, 200, 140),
    }
}

fn draw_hint_dots(canvas: &mut Canvas, x: f32, y: f32, width: f32, color: Color) {
    let mut px = x;
    let end = x + width;
    while px < end {
        canvas.fill_rect(Rect::new(px, y, 1.5, 1.5), color.with_alpha(0.6));
        px += 4.0;
    }
}
fn draw_squiggle(canvas: &mut Canvas, x: f32, y: f32, width: f32, line_height: f32, color: Color) {
    let amp = (line_height * 0.08).max(1.5);
    let thickness = (line_height * 0.055).max(1.0);
    let step = (amp * 2.0).max(2.5);
    let end = x + width;
    let mut pts = Vec::new();
    let mut px = x;
    let mut up = true;
    while px < end {
        pts.push(Vec2::new(px, if up { y - amp } else { y + amp }));
        px += step;
        up = !up;
    }
    pts.push(Vec2::new(end, if up { y - amp } else { y + amp }));
    if pts.len() >= 2 {
        canvas.polyline(&pts, thickness, color);
    }
}

#[cfg(test)]
mod hover_card_tests {
    use super::*;

    #[test]
    fn the_card_stays_off_an_open_room() {
        let window = Rect::new(0.0, 0.0, 800.0, 600.0);
        let room = Rect::new(100.0, 240.0, 700.0, 200.0);
        let anchor = Vec2::new(300.0, 240.0);
        let below = Rect::new(300.0, 240.0, 420.0, 150.0);
        let moved = rect_clear_of(below, anchor, 20.0, window, room);
        assert_eq!(moved, Rect::new(300.0, 66.0, 420.0, 150.0));
        // Near the top there is no room above, so it goes under the area.
        let anchor = Vec2::new(300.0, 40.0);
        let room = Rect::new(100.0, 40.0, 700.0, 200.0);
        let below = Rect::new(300.0, 40.0, 420.0, 150.0);
        let moved = rect_clear_of(below, anchor, 20.0, window, room);
        assert_eq!(moved, Rect::new(300.0, 244.0, 420.0, 150.0));
        // A card of one line moves too.
        let short = Rect::new(300.0, 40.0, 420.0, 42.0);
        let moved = rect_clear_of(short, anchor, 20.0, window, room);
        assert_eq!(moved, Rect::new(300.0, 244.0, 420.0, 42.0));
        // A card that covers nothing stays.
        let aside = Rect::new(0.0, 500.0, 90.0, 50.0);
        assert_eq!(rect_clear_of(aside, anchor, 20.0, window, room), aside);
    }
}
