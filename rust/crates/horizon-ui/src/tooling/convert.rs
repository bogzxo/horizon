//! What a language server said, made into what the editor's services show. Everything that
//! counts columns takes the document and the encoding the server counts in.

use horizon_text::{TextDocument, TextEdit, TextPosition};
use horizon_tooling::{
    CodeAction, CodeDiagnostic, CodeLens, Completions, Diagnostic, DiagnosticRelatedInformation,
    DiagnosticSeverity, InlayHint as LspInlayHint, Location, LspPosition, LspRange,
    PositionEncodingKind, SemanticKind, SemanticSpan, SignatureHelp as LspSignatureHelp,
    TextEdit as LspTextEdit, file_uri,
};

use crate::editor_services::{
    CodeActionItem, CompletionItem, InlayHint, SemanticToken, SemanticTokenKind, SignatureHelp,
    TextRange, lsp_position_to_text_position, text_position_to_lsp_position,
};

/// The most completion items put in a list.
pub const MOST_COMPLETIONS: usize = 200;

/// A file's path made so two spellings of one file compare equal.
pub fn path_key(path: &str) -> String {
    path.replace('\\', "/").to_lowercase()
}

/// The underlines of what a server said is wrong, as the LSP diagnostics the editor's services take.
pub fn diagnostics_to_lsp(diagnostics: &[CodeDiagnostic]) -> Vec<Diagnostic> {
    diagnostics
        .iter()
        .map(|found| {
            let range = LspRange::new(
                LspPosition::new(found.line, found.column),
                LspPosition::new(found.line, found.column.saturating_add(found.length.max(1))),
            );
            let severity = if found.hint {
                DiagnosticSeverity::Hint
            } else if found.warning {
                DiagnosticSeverity::Warning
            } else {
                DiagnosticSeverity::Error
            };
            let mut diagnostic = Diagnostic::new(range, found.message.clone());
            diagnostic.severity = Some(severity);
            diagnostic.related_information = found
                .related
                .iter()
                .map(|place| DiagnosticRelatedInformation {
                    location: Location::new(file_uri(&place.path), place.range),
                    message: String::new(),
                })
                .collect();
            diagnostic
        })
        .collect()
}

/// Whether a character can be part of a name.
pub fn is_word_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// Where the name that ends at a column starts, as a byte column of the line.
pub fn word_start_column(line: &str, column: usize) -> usize {
    let column = column.min(line.len());
    let mut start = column;
    while start > 0 {
        let Some((at, character)) = line[..start].char_indices().next_back() else {
            break;
        };
        if !is_word_char(character) {
            break;
        }
        start = at;
    }
    start
}

/// The items of a completion list, what the editor's popup shows, and with each the edits it brings
/// to elsewhere in the file (an import), both in the order the server ranked them. An item whose
/// extra edits do not fit the document is left out: taking it would write a name that is not
/// imported. Each item replaces what is typed, the editor is told from where
/// ([`completion_replace_range`]), so an item need not begin with it.
pub fn completion_items(
    completions: &Completions,
    doc: &TextDocument,
    encoding: PositionEncodingKind,
) -> (Vec<CompletionItem>, Vec<Vec<LspTextEdit>>) {
    let mut items = Vec::new();
    let mut extra = Vec::new();
    for item in &completions.items {
        if !item.additional_edits.is_empty()
            && text_edits(doc, &item.additional_edits, encoding).is_err()
        {
            continue;
        }
        items.push(CompletionItem {
            label: item.text.clone(),
            detail: (!item.detail.is_empty()).then(|| item.detail.clone()),
            documentation: (!item.documentation.is_empty()).then(|| item.documentation.clone()),
            insert_text: Some(
                item.insert_text
                    .clone()
                    .unwrap_or_else(|| item.text.clone()),
            ),
            kind: Some(item.kind.to_owned()),
            ..CompletionItem::default()
        });
        extra.push(item.additional_edits.clone());
        if items.len() >= MOST_COMPLETIONS {
            break;
        }
    }
    (items, extra)
}

/// What a completion list offers, the items the editor shows, what each brings along elsewhere in the file and
/// the range each one replaces. The three are in step: the Nth of each is the Nth item shown.
#[derive(Debug, Clone)]
pub struct CompletionList {
    pub items: Vec<CompletionItem>,
    pub additional_edits: Vec<Vec<LspTextEdit>>,
    /// The range an item replaces when it has its own, `None` for the list's common range (or the word being
    /// typed) to apply.
    pub ranges: Vec<Option<TextRange>>,
}

/// [`completion_items`] with the range each item replaces. An item that left out its own range, or whose range
/// is not one on the caret's line holding the caret (stale, outside the text, in another line), has none. An item
/// whose additional edits do not fit the text is left out of all three, so what is kept stays in step.
pub fn completion_list(
    completions: &Completions,
    doc: &TextDocument,
    caret: TextPosition,
    word_start: usize,
    encoding: PositionEncodingKind,
) -> CompletionList {
    let (items, additional_edits) = completion_items(completions, doc, encoding);
    let mut ranges = Vec::with_capacity(items.len());
    let mut kept = completions.items.iter().filter(|item| {
        item.additional_edits.is_empty()
            || text_edits(doc, &item.additional_edits, encoding).is_ok()
    });
    for _ in 0..items.len() {
        let Some(item) = kept.next() else {
            ranges.push(None);
            continue;
        };
        ranges.push(item_replace_range(item, doc, caret, word_start, encoding));
    }
    CompletionList {
        items,
        additional_edits,
        ranges,
    }
}

// The range of one item, the word's start where it gave an end alone and the caret where it gave a start alone
fn item_replace_range(
    item: &horizon_tooling::lsp_features::Completion,
    doc: &TextDocument,
    caret: TextPosition,
    word_start: usize,
    encoding: PositionEncodingKind,
) -> Option<TextRange> {
    if item.replacement_start.is_none() && item.replacement_end.is_none() {
        return None;
    }
    let start = match item.replacement_start {
        Some(start) => checked_position(doc, start, encoding).ok()?,
        None => TextPosition::new(caret.line, word_start.min(caret.column)),
    };
    let end = match item.replacement_end {
        Some(end) => checked_position(doc, end, encoding).ok()?,
        None => caret,
    };
    (start.line == caret.line && end.line == caret.line && start <= caret && caret <= end)
        .then(|| TextRange::new(start, end))
}

/// What a completion list replaces: the range the server gave when every item gives the same one
/// and it holds the caret, otherwise the name being typed up to the caret.
pub fn completion_replace_range(
    completions: &Completions,
    doc: &TextDocument,
    caret: TextPosition,
    word_start: usize,
    encoding: PositionEncodingKind,
) -> TextRange {
    let default = TextRange::new(
        TextPosition::new(caret.line, word_start.min(caret.column)),
        caret,
    );
    let mut given = completions.items.iter().filter_map(|item| {
        Some(LspRange::new(
            item.replacement_start?,
            item.replacement_end?,
        ))
    });
    let Some(first) = given.next() else {
        return default;
    };
    // An item with no range of its own replaces the word being typed, as in the C# client, so a
    // sibling's range is the list's only when every item gave it
    if given.any(|other| other != first)
        || completions
            .items
            .iter()
            .any(|item| item.replacement_start.is_none() || item.replacement_end.is_none())
    {
        return default;
    }
    let (Ok(start), Ok(end)) = (
        checked_position(doc, first.start, encoding),
        checked_position(doc, first.end, encoding),
    ) else {
        return default;
    };
    if start.line == caret.line && end.line == caret.line && start <= caret && caret <= end {
        TextRange::new(start, end)
    } else {
        default
    }
}

/// What signature help says, for the editor's popup. `None` for an answer with no overload.
pub fn signature_help(help: &LspSignatureHelp) -> Option<SignatureHelp> {
    let current = help.current()?;
    let parameter: String = current
        .text
        .chars()
        .skip(current.start)
        .take(current.length)
        .collect();
    let parameters = if current.length > 0 {
        vec![parameter]
    } else {
        Vec::new()
    };
    let documentation = [
        current.documentation.as_str(),
        current.parameter_documentation.as_str(),
    ]
    .iter()
    .filter(|text| !text.is_empty())
    .copied()
    .collect::<Vec<_>>()
    .join("\n\n");
    Some(SignatureHelp {
        label: current.text.clone(),
        documentation: (!documentation.is_empty()).then_some(documentation),
        active_parameter: (!parameters.is_empty()).then_some(0),
        parameters,
        language: String::new(),
    })
}

fn clean_position(
    doc: &TextDocument,
    line: u32,
    character: u32,
    encoding: PositionEncodingKind,
) -> TextPosition {
    lsp_position_to_text_position(doc, LspPosition::new(line, character), encoding)
}

/// Inlay hints at the places in the document they were asked for. A hint past the end of its line
/// is put at the end of it.
pub fn inlay_hints(
    doc: &TextDocument,
    hints: &[LspInlayHint],
    encoding: PositionEncodingKind,
) -> Vec<InlayHint> {
    hints
        .iter()
        .filter(|hint| (hint.line as usize) < doc.line_count())
        .map(|hint| InlayHint {
            position: clean_position(doc, hint.line, hint.character, encoding),
            label: hint.text.clone(),
            padding_left: hint.pad_left,
            padding_right: hint.pad_right,
        })
        .collect()
}

fn token_kind(kind: SemanticKind) -> SemanticTokenKind {
    use SemanticKind as K;
    use SemanticTokenKind as T;
    match kind {
        K::Namespace => T::Namespace,
        K::Class
        | K::Record
        | K::Struct
        | K::Interface
        | K::Enum
        | K::Delegate
        | K::TypeParameter => T::Type,
        K::Method | K::ExtensionMethod => T::Function,
        K::Property | K::Field | K::Event => T::Property,
        K::EnumMember | K::NamedConstant | K::Local | K::Label => T::Variable,
        K::Parameter => T::Parameter,
    }
}

/// The names of a file by semantic tokens, in ranges of the document. A span the document has no
/// room for is left out.
pub fn semantic_tokens(
    doc: &TextDocument,
    spans: &[SemanticSpan],
    encoding: PositionEncodingKind,
) -> Vec<SemanticToken> {
    spans
        .iter()
        .filter(|span| (span.line as usize) < doc.line_count() && span.length > 0)
        .map(|span| SemanticToken {
            range: TextRange::new(
                clean_position(doc, span.line, span.start, encoding),
                clean_position(
                    doc,
                    span.line,
                    span.start.saturating_add(span.length),
                    encoding,
                ),
            ),
            kind: token_kind(span.kind),
        })
        .collect()
}

/// A position the server gave, as the document's. A column past the end of its line is the end of
/// the line (the protocol says so), the line after the last at column 0 is the end of the text. A
/// line that is not there, or a column inside a character, is not a position.
pub fn checked_position(
    doc: &TextDocument,
    position: LspPosition,
    encoding: PositionEncodingKind,
) -> Result<TextPosition, &'static str> {
    let count = doc.line_count();
    let line = position.line as usize;
    if line == count && position.character == 0 {
        let last = count.saturating_sub(1);
        return Ok(TextPosition::new(last, doc.line_at(last).len()));
    }
    if line >= count {
        return Err("a line that is not in the file");
    }
    let end = TextPosition::new(line, doc.line_at(line).len());
    if position.character >= text_position_to_lsp_position(doc, end, encoding).character {
        return Ok(end);
    }
    let found = lsp_position_to_text_position(doc, position, encoding);
    if text_position_to_lsp_position(doc, found, encoding) != position {
        return Err("a column inside a character");
    }
    Ok(found)
}

/// Edits of a document, as the server counts the columns, made the editor's own after every one was
/// checked. Fails with what is wrong with the first that is, or when they overlap.
pub fn text_edits(
    doc: &TextDocument,
    edits: &[LspTextEdit],
    encoding: PositionEncodingKind,
) -> Result<Vec<TextEdit>, &'static str> {
    let mut checked = Vec::with_capacity(edits.len());
    for edit in edits {
        let start = checked_position(doc, edit.range.start, encoding)?;
        let end = checked_position(doc, edit.range.end, encoding)?;
        if end < start {
            return Err("a range that ends before it starts");
        }
        checked.push(TextEdit {
            start,
            end,
            text: edit.new_text.clone(),
        });
    }
    if !doc.can_apply_edits(&checked) {
        return Err("edits that overlap");
    }
    Ok(checked)
}

/// Edits of one document as the one edit that makes the same change, which takes the editor one
/// undo step to make. `None` when they change nothing.
pub fn merge_edits(doc: &TextDocument, edits: &[TextEdit]) -> Option<TextEdit> {
    if let [only] = edits {
        return Some(only.clone());
    }
    let old = doc.text();
    let mut new = old.clone();
    let mut order: Vec<&TextEdit> = edits.iter().collect();
    order.sort_by(|a, b| b.start.cmp(&a.start));
    for edit in order {
        let (from, to) = (doc.offset_of(edit.start), doc.offset_of(edit.end));
        if from > to || to > new.len() || !new.is_char_boundary(from) || !new.is_char_boundary(to) {
            return None;
        }
        new.replace_range(from..to, &edit.text);
    }
    if new == old {
        return None;
    }
    let mut prefix = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(prefix) || !new.is_char_boundary(prefix) {
        prefix -= 1;
    }
    let mut suffix = old.as_bytes()[prefix..]
        .iter()
        .rev()
        .zip(new.as_bytes()[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    while suffix > 0
        && (!old.is_char_boundary(old.len() - suffix) || !new.is_char_boundary(new.len() - suffix))
    {
        suffix -= 1;
    }
    Some(TextEdit {
        start: doc.position_of(prefix),
        end: doc.position_of(old.len() - suffix),
        text: new[prefix..new.len() - suffix].to_owned(),
    })
}

/// Edits of a document, as UTF-16 columns, as the one edit that makes the same change. `None` when
/// they do not fit the text, or change nothing.
pub fn single_edit(doc: &TextDocument, edits: &[LspTextEdit]) -> Option<TextEdit> {
    single_edit_with(doc, edits, PositionEncodingKind::Utf16)
}

/// [`single_edit`] for columns counted in the given encoding.
pub fn single_edit_with(
    doc: &TextDocument,
    edits: &[LspTextEdit],
    encoding: PositionEncodingKind,
) -> Option<TextEdit> {
    merge_edits(doc, &text_edits(doc, edits, encoding).ok()?)
}

/// The code actions that change this file alone, as the editor's popup lists them. Actions that
/// change other files, or only run a command, have nothing to apply to a single document and are
/// left out.
pub fn code_actions(
    doc: &TextDocument,
    path: &str,
    actions: &[CodeAction],
    encoding: PositionEncodingKind,
) -> Vec<CodeActionItem> {
    let key = path_key(path);
    actions
        .iter()
        .filter_map(|action| {
            if action.edit.invalid
                || !action.edit.versions.is_empty()
                || action.edit.edits.is_empty()
                || !action.edit.operations.is_empty()
            {
                return None;
            }
            let mut mine = None;
            for (file, edits) in &action.edit.edits {
                if edits.is_empty() {
                    continue;
                }
                if path_key(file) != key || mine.is_some() {
                    return None;
                }
                mine = Some(edits);
            }
            let edit = single_edit_with(doc, mine?, encoding)?;
            Some(CodeActionItem {
                title: action.title.clone(),
                kind: (!action.kind.is_empty()).then(|| action.kind.clone()),
                edit: Some(edit),
            })
        })
        .collect()
}

/// A range of the document as the server counts it.
pub fn lsp_range(doc: &TextDocument, range: TextRange, encoding: PositionEncodingKind) -> LspRange {
    LspRange::new(
        text_position_to_lsp_position(doc, range.start, encoding),
        text_position_to_lsp_position(doc, range.end, encoding),
    )
}

/// Does something with an editor's services and its document together. The two are fields of one
/// editor and its accessors cannot be borrowed at once, so the services are taken out for the time
/// (what is in them, popups and all, is moved and put back, never copied).
pub(crate) fn with_services<R>(
    editor: &mut crate::editor::CodeEditor,
    action: impl FnOnce(&mut crate::editor_services::EditorServices, &TextDocument) -> R,
) -> R {
    let mut services = std::mem::take(editor.services_mut());
    let result = action(&mut services, editor.document());
    *editor.services_mut() = services;
    result
}

/// The code lenses of an answer as the editor draws them, above their lines. A lens whose title is
/// not known yet is left out until it is resolved.
pub fn lens_items(lenses: &[(CodeLens, String)]) -> Vec<crate::editor::CodeLensItem> {
    lenses
        .iter()
        .filter(|(lens, _)| !lens.title.is_empty())
        .map(|(lens, command)| crate::editor::CodeLensItem {
            line: lens.line as usize,
            title: lens.title.clone(),
            above: true,
            command: command.clone(),
        })
        .collect()
}
