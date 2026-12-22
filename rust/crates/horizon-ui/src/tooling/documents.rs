//! The documents the tooling service follows, how it reaches their editors, and how it is set up.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use crate::editor::CodeEditor;

/// A document the service follows. The host decides what it is and hands the service the editors
/// by it ([`EditorSet`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DocumentId(pub u64);

/// How the service reaches the editor of a document. It is asked on every pump, for each document
/// it follows; a document with no editor (its tab closed, say) is left alone until it has one.
/// Implementations must keep document identities and availability stable within each operation.
pub trait EditorSet {
    fn editor_mut(&mut self, id: DocumentId) -> Option<&mut CodeEditor>;
}

impl EditorSet for HashMap<DocumentId, CodeEditor> {
    fn editor_mut(&mut self, id: DocumentId) -> Option<&mut CodeEditor> {
        self.get_mut(&id)
    }
}

impl EditorSet for BTreeMap<DocumentId, CodeEditor> {
    fn editor_mut(&mut self, id: DocumentId) -> Option<&mut CodeEditor> {
        self.get_mut(&id)
    }
}

/// One editor for one document, for a host that has a single editor.
pub struct SingleEditor<'a> {
    pub id: DocumentId,
    pub editor: &'a mut CodeEditor,
}

impl<'a> SingleEditor<'a> {
    pub fn new(id: DocumentId, editor: &'a mut CodeEditor) -> Self {
        Self { id, editor }
    }
}

impl EditorSet for SingleEditor<'_> {
    fn editor_mut(&mut self, id: DocumentId) -> Option<&mut CodeEditor> {
        (id == self.id).then_some(&mut *self.editor)
    }
}

/// The most documents followed at once.
pub const MOST_DOCUMENTS: usize = 4096;

/// How the service behaves. The defaults suit an editor on a laptop.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolingConfig {
    /// How long a document has to be still before its inlay hints and semantic tokens are asked for.
    pub settle_ms: u64,
    pub inlay_hints: bool,
    pub semantic_tokens: bool,
    /// Whether edits a server asks to make (`workspace/applyEdit`) are made to followed documents
    /// without asking. When off they come out as events and are answered as not applied.
    pub apply_server_edits: bool,
    /// Whether the editor's caret goes to where the program stopped.
    pub reveal_on_stop: bool,
    /// Whether the threads and scopes of where the program stopped are asked for at once.
    pub inspect_on_stop: bool,
    /// What is done with the edits of a multi-file edit that are to files that are not open.
    pub closed_files: ClosedFiles,
    /// Whether code lenses are asked for once a document is still, and shown above their lines.
    pub code_lenses: bool,
    /// What formatting is asked with.
    pub tab_size: u32,
    pub insert_spaces: bool,
    /// The most lines of the program's output kept.
    pub most_output_lines: usize,
    /// The most events kept for the host to take.
    pub most_events: usize,
}

impl Default for ToolingConfig {
    fn default() -> Self {
        Self {
            settle_ms: 300,
            inlay_hints: true,
            semantic_tokens: true,
            apply_server_edits: true,
            reveal_on_stop: true,
            inspect_on_stop: true,
            closed_files: ClosedFiles::Reject,
            code_lenses: true,
            tab_size: 4,
            insert_spaces: true,
            most_output_lines: 4096,
            most_events: 1024,
        }
    }
}

/// What happens to an edit that is partly to files the editor does not have open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClosedFiles {
    /// Nothing is changed and the edit fails, naming the files ([`WorkspaceEditError::Closed`]).
    Reject,
    /// What is open is changed, the edits to the rest are handed back for the host to make.
    Report,
}

/// Why a multi-file edit was not made. When it is returned nothing was changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceEditError {
    /// The text of a file changed since the edit was asked for, its places may be wrong now.
    Stale { path: String },
    /// Files the edit changes are not open in the editor.
    Closed { paths: Vec<String> },
    /// An edit does not fit its file: a line or column that is not there, a range that ends before
    /// it starts, or edits that overlap.
    Invalid { path: String, reason: &'static str },
    /// The edit creates, renames or deletes files, which an editor of open documents does not do.
    ResourceOperation(String),
}

impl fmt::Display for WorkspaceEditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stale { path } => write!(f, "{path} changed since the edit was asked for"),
            Self::Closed { paths } => write!(f, "these files are not open: {}", paths.join(", ")),
            Self::Invalid { path, reason } => {
                write!(f, "the edit to {path} is not valid: {reason}")
            }
            Self::ResourceOperation(what) => {
                write!(f, "the edit changes files, not text ({what})")
            }
        }
    }
}

impl std::error::Error for WorkspaceEditError {}

/// What a multi-file edit did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppliedEdit {
    /// The documents that were changed.
    pub documents: Vec<DocumentId>,
    /// Edits to files that are not open, only with [`ClosedFiles::Report`].
    pub elsewhere: Vec<(String, Vec<horizon_tooling::TextEdit>)>,
}

/// Why the service could not do what it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolingError {
    /// There is no such document followed.
    UnknownDocument(DocumentId),
    /// The document is followed but its editor is not in the set.
    NoEditor(DocumentId),
    /// Too many documents are followed.
    TooManyDocuments,
    /// There is no language server or debugger set up for it.
    NotEnabled(&'static str),
    /// The server does not do what was asked.
    Unsupported(&'static str),
    /// The server or debugger is gone, and says why.
    Stopped(String),
    /// An edit was not made, see the error.
    Edit(WorkspaceEditError),
}

impl From<WorkspaceEditError> for ToolingError {
    fn from(error: WorkspaceEditError) -> Self {
        Self::Edit(error)
    }
}

impl fmt::Display for ToolingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownDocument(id) => write!(f, "document {} is not followed", id.0),
            Self::NoEditor(id) => write!(f, "document {} has no editor", id.0),
            Self::TooManyDocuments => f.write_str("too many documents are followed"),
            Self::NotEnabled(what) => write!(f, "{what} is not enabled"),
            Self::Unsupported(what) => write!(f, "the server does not support {what}"),
            Self::Stopped(why) => write!(f, "stopped: {why}"),
            Self::Edit(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ToolingError {}
