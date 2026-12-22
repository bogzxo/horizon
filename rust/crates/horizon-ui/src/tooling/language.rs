//! The language half of the UI service: follows documents, keeps a language server in step with
//! them, asks it what the editor shows, and puts what it answers into the editors' services.
//! Nothing blocks, everything is moved on by [`LanguageUi::pump`].
//!
//! * Per-document versions. Every change of a document's text is sent as it happens, and the version
//!   the server was told of is remembered against the editor's own, so what the server says about an
//!   older text (diagnostics, inlay hints, tokens, edits) is held back instead of drawn in the wrong
//!   place.
//! * Cancellation. Asking again for something that depends on the text or the caret (hover,
//!   signature help, hints, tokens, actions, completion) cancels the older request, and a request
//!   made stale by typing is cancelled before it is answered.
//! * Bounds. Requests in flight, events and remembered versions are all capped.

use std::collections::VecDeque;
mod files;
pub use files::WorkspaceFiles;
type History = VecDeque<Vec<(DocumentId, u64, u64)>>;

use horizon_text::{TextEdit, TextPosition};
use horizon_tooling::lsp_navigation::reference_count_of;
use horizon_tooling::{
    Answer, BoundedMap, BoundedQueue, CodeAction, CodeLens, CompletionTrigger, EditRequest,
    FoldingRange, Highlight, Place, PositionEncodingKind, Question, Refresh, RenamePreparation,
    RequestError, Symbol, WorkspaceEdit, WorkspaceSymbol,
};

use super::backend::{LanguageAsk, LanguageBackend, Site, Ticket};
use super::convert::{self, path_key, with_services};
use super::documents::{
    AppliedEdit, ClosedFiles, DocumentId, EditorSet, MOST_DOCUMENTS, ToolingConfig, ToolingError,
    WorkspaceEditError,
};
use crate::editor::CodeEditor;
use serde_json::Value;

use crate::editor_services::{HoverInfo, TextRange, text_position_to_lsp_position};

const CLASSES: usize = 11;
const MOST_INFLIGHT: usize = 4096;
const MOST_VERSIONS: usize = 64;
const MOST_PER_PUMP: usize = 256;

// What kind of request a document has one at a time of
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Completion,
    Hover,
    Signature,
    Inlays,
    Semantic,
    Actions,
    Folding,
    Lenses,
    Symbols,
    Highlights,
    Navigation,
}

/// What a navigation request looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavigationKind {
    Definition,
    TypeDefinition,
    Implementation,
    References,
}

/// What the host is told that the editors cannot show themselves.
#[derive(Debug, Clone, PartialEq)]
pub enum LanguageEvent {
    /// The server answered initialize.
    Ready,
    /// The server stopped, or never started, and says why.
    Stopped(String),
    /// What a definition, type, implementation or references request found, to go to or list.
    Places {
        ticket: Ticket,
        kind: NavigationKind,
        places: Vec<Place>,
    },
    DocumentSymbols {
        ticket: Ticket,
        document: DocumentId,
        symbols: Vec<Symbol>,
    },
    WorkspaceSymbols {
        ticket: Ticket,
        symbols: Vec<WorkspaceSymbol>,
    },
    Folding {
        ticket: Ticket,
        document: DocumentId,
        ranges: Option<Vec<FoldingRange>>,
    },
    CodeLenses {
        ticket: Ticket,
        document: DocumentId,
        lenses: Vec<CodeLens>,
    },
    Highlights {
        ticket: Ticket,
        document: DocumentId,
        highlights: Vec<Highlight>,
    },
    RenamePrepared {
        ticket: Ticket,
        document: DocumentId,
        preparation: Option<RenamePreparation>,
    },
    /// The server edit was malformed or its destination was read-only.
    FormatRejected {
        ticket: Ticket,
        document: DocumentId,
    },
    /// Formatting was made to a document.
    Formatted {
        ticket: Ticket,
        document: DocumentId,
    },
    /// What a rename came to: made to every document it touches, or nothing changed and why.
    Renamed {
        ticket: Ticket,
        result: Result<AppliedEdit, WorkspaceEditError>,
    },
    /// What the server asked to have edited came to, and it was told so. Nothing is changed when it
    /// failed, the configuration may also be to not make such edits at all.
    ServerEdit {
        token: u64,
        result: Result<AppliedEdit, WorkspaceEditError>,
    },
    /// What could be done about a place, all of it: the actions that change this document alone are
    /// in the editor's popup as well, the ones that change other open files (or run a command) are
    /// here, to be made with [`LanguageUi::apply_code_action`].
    CodeActions {
        ticket: Ticket,
        document: DocumentId,
        actions: Vec<ToolingCodeAction>,
    },
    /// A code lens was clicked. A lens that counts references also asked for them
    /// ([`LanguageEvent::Places`]).
    LensClicked {
        document: DocumentId,
        line: usize,
        title: String,
        command: String,
    },
    /// What the server said for somebody to read.
    Message {
        text: String,
        warning: bool,
    },
    /// What the server asked and wants answered with [`LanguageUi::answer_question`].
    Question(Question),
    /// An answer was for a text that is no longer there, so it was not used.
    Stale {
        ticket: Ticket,
    },
    RequestFailed {
        ticket: Ticket,
        error: RequestError,
    },
}

/// A code action with everything needed to make it later, to documents that may be several.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolingCodeAction {
    pub title: String,
    pub kind: String,
    /// Whether the server would pick it first.
    pub preferred: bool,
    pub edit: WorkspaceEdit,
    /// A command of the server's it runs after the edit.
    pub command: Option<Value>,
    /// The files it changes, with the document of each that is open.
    pub files: Vec<ActionFile>,
    // The versions of the texts it was asked about, an edit to any that moved on is not made
    snapshot: Snapshot,
    session: u64,
    origin: Option<DocumentId>,
    file_epoch: u64,
}

impl ToolingCodeAction {
    /// The files it changes that are not open, so it cannot be made under the configuration's
    /// [`ClosedFiles::Reject`].
    pub fn closed_files(&self) -> Vec<&str> {
        self.files
            .iter()
            .filter(|file| file.document.is_none())
            .map(|file| file.path.as_str())
            .collect()
    }

    /// Whether it changes only open documents.
    pub fn is_local(&self) -> bool {
        self.files.iter().all(|file| file.document.is_some())
    }
}

/// A file a code action changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionFile {
    pub path: String,
    /// The document it is open as, `None` for a file that is not.
    pub document: Option<DocumentId>,
}

// The version of each document's text a request was made for
type Snapshot = Vec<(DocumentId, u64)>;

#[derive(Debug, Clone)]
enum What {
    Completion {
        caret: TextPosition,
        anchor: TextPosition,
        word_start: usize,
        secondary: Vec<horizon_text::TextSelection>,
    },
    Hover,
    Signature,
    Inlays,
    Semantic,
    Actions {
        file_epoch: u64,
        path: String,
        snapshot: Snapshot,
    },
    LensTitle {
        line: u32,
        character: u32,
    },
    Command,
    Navigation(NavigationKind, Snapshot),
    Symbols,
    Folding,
    Lenses,
    Highlights,
    WorkspaceSymbols,
    PrepareRename,
    Format,
    Rename {
        file_epoch: u64,
        origin: DocumentId,
        snapshot: Snapshot,
    },
}

#[derive(Debug)]
struct Inflight {
    document: Option<DocumentId>,
    class: Option<Class>,
    // The version of the editor's text it was asked about
    version: u64,
    what: What,
}

#[derive(Debug)]
struct DocState {
    id: DocumentId,
    path: String,
    key: String,
    opened: bool,
    // The version of the editor's text the server was last told
    synced: u64,
    changed_at: u64,
    // The server's version of the text against the editor's, newest last
    versions: VecDeque<(i32, u64)>,
    want_decorations: bool,
    slots: [Option<Ticket>; CLASSES],
    // The lenses the server gave, with the command each carries
    lenses: Vec<(CodeLens, String)>,
}

fn next_session() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
/// The language server of the UI service.
pub struct LanguageUi {
    files: Option<WorkspaceFiles>,
    file_epoch: u64,
    undos: History,
    redos: History,
    session: u64,
    backend: Box<dyn LanguageBackend>,
    config: ToolingConfig,
    docs: Vec<DocState>,
    inflight: BoundedMap<Ticket, Inflight>,
    events: BoundedQueue<LanguageEvent>,
    encoding: PositionEncodingKind,
    ready: bool,
    failed: bool,
    now_ms: u64,
}

impl LanguageUi {
    pub fn new(backend: Box<dyn LanguageBackend>, config: ToolingConfig) -> Self {
        let events = BoundedQueue::new(config.most_events.max(1));
        Self {
            session: next_session(),
            files: None,
            file_epoch: 0,
            undos: History::new(),
            redos: History::new(),
            backend,
            config,
            docs: Vec::new(),
            inflight: BoundedMap::new(MOST_INFLIGHT),
            events,
            encoding: PositionEncodingKind::Utf16,
            ready: false,
            failed: false,
            now_ms: 0,
        }
    }

    /// Transfer ownership of an explicit file grant. Replacing it invalidates outstanding actions.
    pub fn set_workspace_files(&mut self, files: Option<WorkspaceFiles>) {
        self.files = files;
        self.file_epoch = next_session();
    }
    /// Grant only the specified leaves of a private directory to this server session.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn grant_directory(
        &mut self,
        root: &std::path::Path,
        names: &[&str],
    ) -> Result<(), WorkspaceEditError> {
        self.set_workspace_files(Some(WorkspaceFiles::directory(root, names)?));
        Ok(())
    }
    pub fn grant_memory(
        &mut self,
        files: std::collections::BTreeMap<String, Option<String>>,
    ) -> Result<(), WorkspaceEditError> {
        self.set_workspace_files(Some(WorkspaceFiles::memory(files)?));
        Ok(())
    }
    pub fn workspace_files(&self) -> Option<&WorkspaceFiles> {
        self.files.as_ref()
    }
    pub fn undo_workspace(
        &mut self,
        editors: &mut dyn EditorSet,
    ) -> Result<(), WorkspaceEditError> {
        self.move_history(editors, false)
    }
    pub fn redo_workspace(
        &mut self,
        editors: &mut dyn EditorSet,
    ) -> Result<(), WorkspaceEditError> {
        self.move_history(editors, true)
    }
    fn move_history(
        &mut self,
        editors: &mut dyn EditorSet,
        redo: bool,
    ) -> Result<(), WorkspaceEditError> {
        let (source, target) = if redo {
            (&mut self.redos, &mut self.undos)
        } else {
            (&mut self.undos, &mut self.redos)
        };
        let group = source.back().ok_or_else(|| WorkspaceEditError::Invalid {
            path: String::new(),
            reason: "no workspace history",
        })?;
        for &(id, step, rev) in group {
            let path = self.docs.iter().find(|d| d.id == id);
            if path.is_none()
                || editors.editor_mut(id).is_none_or(|e| {
                    e.read_only
                        || e.document().history_step(redo) != Some(step)
                        || e.document().version() != rev
                })
            {
                return Err(WorkspaceEditError::Stale {
                    path: path.map_or_else(|| format!("{id:?}"), |d| d.path.clone()),
                });
            }
        }
        let mut group = source.pop_back().unwrap();
        for (id, _, rev) in &mut group {
            let editor = editors
                .editor_mut(*id)
                .expect("stable EditorSet during history operation");
            editor.clear_prediction();
            let doc = editor.document_mut();
            if redo {
                doc.redo()
            } else {
                doc.undo()
            }
            *rev = doc.version();
            if let Some((_, next, version)) = source.iter_mut().rev().flatten().find(|r| r.0 == *id)
            {
                if doc.history_step(redo) == Some(*next) {
                    *version = *rev;
                }
            }
        }
        target.push_back(group);
        Ok(())
    }
    pub fn position_encoding(&self) -> PositionEncodingKind {
        self.encoding
    }

    pub fn config(&self) -> &ToolingConfig {
        &self.config
    }

    pub fn set_config(&mut self, config: ToolingConfig) {
        self.config = config;
    }

    pub fn backend(&self) -> &dyn LanguageBackend {
        self.backend.as_ref()
    }

    pub fn backend_mut(&mut self) -> &mut dyn LanguageBackend {
        self.backend.as_mut()
    }

    /// Whether the server answered initialize and has not stopped since.
    pub fn is_ready(&self) -> bool {
        self.ready && !self.failed
    }

    /// Takes the oldest thing for the host.
    pub fn take_event(&mut self) -> Option<LanguageEvent> {
        self.events.pop()
    }

    fn event(&mut self, event: LanguageEvent) {
        self.events.push(event);
    }

    // -- the documents followed -----------------------------------------------------------------

    /// Follows a document. It is opened in the server on the next pump that finds its editor.
    pub fn attach(&mut self, id: DocumentId, path: &str) -> Result<(), ToolingError> {
        if self.docs.iter().any(|doc| doc.id == id) {
            return Ok(());
        }
        if self.docs.len() >= MOST_DOCUMENTS {
            return Err(ToolingError::TooManyDocuments);
        }
        self.docs.push(DocState {
            id,
            path: path.to_owned(),
            key: path_key(path),
            opened: false,
            synced: 0,
            changed_at: 0,
            versions: VecDeque::new(),
            want_decorations: true,
            slots: [None; CLASSES],
            lenses: Vec::new(),
        });
        Ok(())
    }

    /// Stops following a document: what was asked of it is cancelled and the server is told it closed.
    pub fn detach(&mut self, id: DocumentId) {
        let Some(index) = self.docs.iter().position(|doc| doc.id == id) else {
            return;
        };
        let state = self.docs.remove(index);
        for ticket in state.slots.into_iter().flatten() {
            self.backend.cancel(ticket);
            self.inflight.remove(&ticket);
        }
        if state.opened {
            self.backend.close(&state.path);
        }
    }

    /// Tells the server a document was saved.
    pub fn saved(&mut self, id: DocumentId) {
        if let Some(state) = self.docs.iter().find(|doc| doc.id == id && doc.opened) {
            self.backend.saved(&state.path);
        }
    }

    /// The document at a path, when it is followed.
    pub fn document_at(&self, path: &str) -> Option<DocumentId> {
        let key = path_key(path);
        self.docs
            .iter()
            .find(|doc| doc.key == key)
            .map(|doc| doc.id)
    }

    fn index_of(&self, id: DocumentId) -> Result<usize, ToolingError> {
        self.docs
            .iter()
            .position(|doc| doc.id == id)
            .ok_or(ToolingError::UnknownDocument(id))
    }

    // -- moving on --------------------------------------------------------------------------------

    /// Does everything that is due: tells the server of what changed in the documents, takes what it
    /// answered and said and puts it into the editors, and asks for what the editors show once a
    /// document has been still.
    pub fn pump(&mut self, now_ms: u64, editors: &mut dyn EditorSet) {
        self.now_ms = self.now_ms.max(now_ms);
        self.track_state();
        if self.failed {
            return;
        }
        self.sync_documents(editors);
        let answers = self.backend.poll(self.now_ms);
        // The answer to initialize, or the end of the link, can arrive in this poll: say so now and
        // open the followed documents in the server that just became ready, not a pump later
        let was_ready = self.ready;
        self.track_state();
        if !was_ready && self.ready && !self.failed {
            self.sync_documents(editors);
        }
        for (ticket, answer) in answers {
            self.answered(ticket, answer, editors);
        }
        self.drain_server(editors);
        self.request_decorations(editors);
        self.poll_lenses(editors);
    }

    // A clicked code lens is told of, and one that counts references finds them
    fn poll_lenses(&mut self, editors: &mut dyn EditorSet) {
        let ids: Vec<DocumentId> = self.docs.iter().map(|doc| doc.id).collect();
        for id in ids {
            let Some(lens) = editors.editor_mut(id).and_then(|e| e.take_clicked_lens()) else {
                continue;
            };
            let references = reference_count_of(&lens.title).is_some();
            self.event(LanguageEvent::LensClicked {
                document: id,
                line: lens.line,
                title: lens.title.clone(),
                command: lens.command.clone(),
            });
            if references && !self.failed && self.ready {
                let at = self
                    .docs
                    .iter()
                    .find(|doc| doc.id == id)
                    .and_then(|doc| {
                        doc.lenses
                            .iter()
                            .find(|(known, _)| known.line as usize == lens.line)
                    })
                    .map(|(known, _)| known.character as usize)
                    .unwrap_or(0);
                // The lens counts the references to the name it stands on, as the server counts columns
                let position = editors.editor_mut(id).map(|editor| {
                    let doc = editor.document();
                    let line = lens.line.min(doc.line_count().saturating_sub(1));
                    let text = doc.line_at(line);
                    let column = horizon_tooling::lsp_encoding::column_to_byte(
                        text,
                        at as u32,
                        self.encoding,
                    );
                    TextPosition { line, column }
                });
                if let Some(position) = position {
                    let _ = self.navigate(id, editors, position, NavigationKind::References);
                }
            }
        }
    }

    fn track_state(&mut self) {
        if !self.failed {
            if let Some(why) = self.backend.failure() {
                self.failed = true;
                for doc in &mut self.docs {
                    doc.slots = [None; CLASSES];
                }
                self.inflight.clear();
                self.event(LanguageEvent::Stopped(why));
                return;
            }
        }
        if !self.ready && self.backend.is_ready() {
            self.ready = true;
            self.encoding = self.backend.position_encoding();
            self.event(LanguageEvent::Ready);
        }
    }

    fn sync_documents(&mut self, editors: &mut dyn EditorSet) {
        let now = self.now_ms;
        for state in &mut self.docs {
            let Some(editor) = editors.editor_mut(state.id) else {
                continue;
            };
            if editor.services().encoding != Some(self.encoding) {
                editor.services_mut().set_encoding(self.encoding);
            }
            let version = editor.document().version();
            if state.opened && version == state.synced {
                continue;
            }
            let lines = editor.document().lines().to_vec();
            if state.opened {
                self.backend.change(&state.path, lines, now);
                // What depended on the old text or the caret is answered for something that is gone
                for class in [
                    Class::Completion,
                    Class::Hover,
                    Class::Signature,
                    Class::Inlays,
                    Class::Semantic,
                    Class::Actions,
                    Class::Folding,
                    Class::Lenses,
                    Class::Symbols,
                    Class::Highlights,
                    Class::Navigation,
                ] {
                    if let Some(ticket) = state.slots[class as usize].take() {
                        self.backend.cancel(ticket);
                        self.inflight.remove(&ticket);
                    }
                }
            } else {
                self.backend.open(&state.path, lines);
                state.opened = true;
            }
            state.synced = version;
            state.changed_at = now;
            state.want_decorations = true;
            if let Some(server_version) = self.backend.document_version(&state.path) {
                state.versions.push_back((server_version, version));
                while state.versions.len() > MOST_VERSIONS {
                    state.versions.pop_front();
                }
            }
        }
    }

    fn request_decorations(&mut self, editors: &mut dyn EditorSet) {
        if !self.ready {
            return;
        }
        let due: Vec<usize> = (0..self.docs.len())
            .filter(|&i| {
                let doc = &self.docs[i];
                doc.opened
                    && doc.want_decorations
                    && self.now_ms.saturating_sub(doc.changed_at) >= self.config.settle_ms
            })
            .collect();
        for index in due {
            let id = self.docs[index].id;
            let path = self.docs[index].path.clone();
            let Some(editor) = editors.editor_mut(id) else {
                continue;
            };
            let version = editor.document().version();
            let line_count = editor.document().line_count() as u32;
            self.docs[index].want_decorations = false;
            if self.config.inlay_hints && self.backend.offers("inlayHintProvider") {
                self.start(
                    Some(index),
                    Some(Class::Inlays),
                    LanguageAsk::InlayHints {
                        path: path.clone(),
                        from_line: 0,
                        to_line: line_count,
                    },
                    version,
                    What::Inlays,
                );
            }
            if self.config.code_lenses && self.backend.offers("codeLensProvider") {
                self.start(
                    Some(index),
                    Some(Class::Lenses),
                    LanguageAsk::CodeLenses { path: path.clone() },
                    version,
                    What::Lenses,
                );
            }
            if self.config.semantic_tokens {
                self.start(
                    Some(index),
                    Some(Class::Semantic),
                    LanguageAsk::SemanticTokens { path, line_count },
                    version,
                    What::Semantic,
                );
            }
        }
    }

    // Asks, remembers what for, and cancels the older request of the same kind of the document
    fn start(
        &mut self,
        document: Option<usize>,
        class: Option<Class>,
        ask: LanguageAsk,
        version: u64,
        what: What,
    ) -> Option<Ticket> {
        if let (Some(index), Some(class)) = (document, class) {
            if let Some(older) = self.docs[index].slots[class as usize].take() {
                self.backend.cancel(older);
                self.inflight.remove(&older);
            }
        }
        let ticket = self.backend.ask(ask, self.now_ms)?;
        let id = document.map(|index| self.docs[index].id);
        if let Some((evicted, _)) = self.inflight.insert(
            ticket,
            Inflight {
                document: id,
                class,
                version,
                what,
            },
        ) {
            self.backend.cancel(evicted);
        }
        if let (Some(index), Some(class)) = (document, class) {
            self.docs[index].slots[class as usize] = Some(ticket);
        }
        Some(ticket)
    }

    // Keeps the document of a request that is not one of its kinds, for the event it ends in
    fn belongs_to(&mut self, ticket: Option<Ticket>, id: DocumentId) -> Option<Ticket> {
        if let Some(flight) = ticket.and_then(|ticket| self.inflight.get_mut(&ticket)) {
            flight.document = Some(id);
        }
        ticket
    }

    // -- what the server says -----------------------------------------------------------------------

    fn drain_server(&mut self, editors: &mut dyn EditorSet) {
        for _ in 0..MOST_PER_PUMP {
            let Some(published) = self.backend.take_diagnostics() else {
                break;
            };
            let key = path_key(&published.path);
            let Some(index) = self.docs.iter().position(|d| d.key == key) else {
                continue;
            };
            let Some(editor) = editors.editor_mut(self.docs[index].id) else {
                continue;
            };
            // Said about a text that is not the one in the editor, the next report will be about this one
            if let Some(version) = published.version {
                let known = self.docs[index]
                    .versions
                    .iter()
                    .rev()
                    .find(|(server, _)| *server == version)
                    .map(|(_, editor_version)| *editor_version);
                if known != Some(editor.document().version())
                    && !self.docs[index].versions.is_empty()
                {
                    continue;
                }
            }
            let diagnostics = convert::diagnostics_to_lsp(&published.diagnostics);
            with_services(editor, |services, doc| {
                services.set_diagnostics_from_lsp(doc, &diagnostics)
            });
        }
        for _ in 0..MOST_PER_PUMP {
            let Some(said) = self.backend.take_said() else {
                break;
            };
            self.event(LanguageEvent::Message {
                text: said.text,
                warning: said.warning,
            });
        }
        for _ in 0..MOST_PER_PUMP {
            let Some(question) = self.backend.take_question() else {
                break;
            };
            self.event(LanguageEvent::Question(question));
        }
        for _ in 0..MOST_PER_PUMP {
            let Some(request) = self.backend.take_edit_request() else {
                break;
            };
            self.server_edit(request, editors);
        }
        while let Some(refresh) = self.backend.take_refresh() {
            if matches!(
                refresh,
                Refresh::InlayHints | Refresh::SemanticTokens | Refresh::CodeLens
            ) {
                let settled = self.now_ms.saturating_sub(self.config.settle_ms);
                for doc in &mut self.docs {
                    doc.want_decorations = true;
                    doc.changed_at = doc.changed_at.min(settled);
                }
            }
        }
    }

    fn server_edit(&mut self, request: EditRequest, editors: &mut dyn EditorSet) {
        let result = if self.config.apply_server_edits {
            // The server edits the text it was last told of, so it must still be the text in the editor
            let snapshot = self.snapshot();
            self.apply_workspace_edit(&request.edit, editors, Some(&snapshot))
        } else {
            Err(WorkspaceEditError::ResourceOperation(
                "the editor does not make edits a server asks for".to_owned(),
            ))
        };
        match &result {
            Ok(_) => self.backend.answer_edit(request.token, true, None),
            Err(error) => {
                let why = error.to_string();
                self.backend.answer_edit(request.token, false, Some(&why));
            }
        }
        self.event(LanguageEvent::ServerEdit {
            token: request.token,
            result,
        });
    }

    // The version of each followed document's text the server was last told
    fn snapshot(&self) -> Snapshot {
        self.docs
            .iter()
            .filter(|doc| doc.opened)
            .map(|doc| (doc.id, doc.synced))
            .collect()
    }

    /// Makes a multi-file edit to the documents it is for, or changes nothing. Every file is checked
    /// before any is touched: that it is open and its text is the one the edit was made for (`against`
    /// gives the version of each, `None` skips that), and that every range, counted the way the server
    /// counts, falls in the text and no two edits overlap. Each document is changed in one undo step.
    /// What is done with files that are not open is the configuration's
    /// ([`ToolingConfig::closed_files`]).
    pub fn apply_workspace_edit(
        &mut self,
        edit: &WorkspaceEdit,
        editors: &mut dyn EditorSet,
        against: Option<&[(DocumentId, u64)]>,
    ) -> Result<AppliedEdit, WorkspaceEditError> {
        if edit.invalid || edit.versions.keys().any(|p| !edit.edits.contains_key(p)) {
            return Err(WorkspaceEditError::Invalid {
                path: String::new(),
                reason: "malformed workspace edit",
            });
        }
        if self.files.is_none()
            && let Some(operation) = edit.operations.first()
        {
            return Err(WorkspaceEditError::ResourceOperation(format!(
                "{operation:?}"
            )));
        }
        let mut steps: Vec<(DocumentId, Vec<TextEdit>)> = Vec::new();
        let mut closed = Vec::new();
        let mut elsewhere = Vec::new();
        for (path, edits) in &edit.edits {
            let key = path_key(path);
            let open = self
                .docs
                .iter()
                .find(|doc| doc.key == key)
                .map(|doc| doc.id)
                .and_then(|id| editors.editor_mut(id).map(|editor| (id, editor)));
            let Some((id, editor)) = open else {
                if self.document_at(path).is_some() && self.files.is_some() {
                    return Err(WorkspaceEditError::Stale { path: path.clone() });
                }
                closed.push(path.clone());
                elsewhere.push((path.clone(), edits.clone()));
                continue;
            };
            if let Some(expected) = edit.versions.get(path) {
                let matches = self
                    .docs
                    .iter()
                    .find(|doc| doc.id == id)
                    .is_some_and(|doc| {
                        self.backend.document_version(&doc.path) == Some(*expected)
                            && doc.synced == editor.document().version()
                    });
                if !matches {
                    return Err(WorkspaceEditError::Stale { path: path.clone() });
                }
            }
            if edits.is_empty() {
                continue;
            }
            if editor.read_only {
                return Err(WorkspaceEditError::Invalid {
                    path: path.clone(),
                    reason: "a read-only editor",
                });
            }
            if steps.iter().any(|(seen, _)| *seen == id) {
                return Err(WorkspaceEditError::Invalid {
                    path: path.clone(),
                    reason: "the same document under multiple paths",
                });
            }
            if let Some(against) = against {
                let current = against
                    .iter()
                    .find(|(known, _)| *known == id)
                    .is_some_and(|(_, version)| *version == editor.document().version());
                if !current {
                    return Err(WorkspaceEditError::Stale { path: path.clone() });
                }
            }
            let converted =
                convert::text_edits(editor.document(), edits, self.encoding).map_err(|reason| {
                    WorkspaceEditError::Invalid {
                        path: path.clone(),
                        reason,
                    }
                })?;
            steps.push((id, converted));
        }
        let disk = if !edit.operations.is_empty() || !closed.is_empty() && self.files.is_some() {
            let grant = self
                .files
                .as_ref()
                .ok_or_else(|| WorkspaceEditError::ResourceOperation("no file grant".into()))?;
            let plan = grant.plan(edit, &closed, self.encoding, |p| {
                self.document_at(p).is_some()
            })?;
            elsewhere.clear();
            Some(plan)
        } else {
            None
        };
        if disk.is_none() && !closed.is_empty() && self.config.closed_files == ClosedFiles::Reject {
            return Err(WorkspaceEditError::Closed { paths: closed });
        }
        let mut documents = Vec::with_capacity(steps.len());
        let mut history = Vec::new();
        let mut originals = Vec::new();
        let result = (|| {
            for (id, edits) in steps {
                let editor = editors
                    .editor_mut(id)
                    .ok_or_else(|| WorkspaceEditError::Stale {
                        path: format!("{id:?}"),
                    })?;
                let old = editor.document().clone();
                let before = old.history_step(false);
                originals.push((id, old));
                if !editor.apply_shared_edits(&edits) {
                    return Err(WorkspaceEditError::Invalid {
                        path: format!("{id:?}"),
                        reason: "editor refused edit",
                    });
                }
                let doc = editor.document();
                if let Some(step) = doc.history_step(false).filter(|s| Some(*s) != before) {
                    history.push((id, step, doc.version()));
                } else if !doc.text_equals(&originals.last().unwrap().1.text()) {
                    return Err(WorkspaceEditError::Invalid {
                        path: format!("{id:?}"),
                        reason: "nested undo group",
                    });
                }
                documents.push(id);
            }
            if let Some(next) = disk {
                self.files.as_mut().unwrap().publish(next)?;
                self.file_epoch = next_session();
                self.undos.clear();
                self.redos.clear();
            } else if history.len() > 1 {
                if self.undos.len() == 100 {
                    self.undos.pop_front();
                }
                self.undos.push_back(history);
                self.redos.clear();
            }
            Ok(())
        })();
        if let Err(error) = result {
            for (id, original) in originals {
                if let Some(editor) = editors.editor_mut(id) {
                    *editor.document_mut() = original;
                }
            }
            return Err(error);
        }
        Ok(AppliedEdit {
            documents,
            elsewhere,
        })
    }

    /// Makes a code action: its edit to every document it changes (see
    /// [`LanguageUi::apply_workspace_edit`], nothing is changed when any part cannot be made), then
    /// its command is run by the server. An action whose file text moved on since it was offered fails
    /// as stale, one that changes files that are not open as closed.
    pub fn apply_code_action(
        &mut self,
        action: &ToolingCodeAction,
        editors: &mut dyn EditorSet,
    ) -> Result<AppliedEdit, WorkspaceEditError> {
        if self.failed
            || action.session != self.session
            || action.file_epoch != self.file_epoch
            || action.origin.is_some_and(|id| {
                !action.snapshot.iter().any(|&(doc, version)| {
                    doc == id
                        && editors
                            .editor_mut(id)
                            .is_some_and(|e| e.document().version() == version)
                })
            })
        {
            return Err(WorkspaceEditError::Stale {
                path: action.title.clone(),
            });
        }
        if action.edit.is_empty() && action.command.is_none() {
            return Err(WorkspaceEditError::Invalid {
                path: action.title.clone(),
                reason: "an action that does nothing until the server resolves it",
            });
        }
        let applied = self.apply_workspace_edit(&action.edit, editors, Some(&action.snapshot))?;
        if let Some(command) = &action.command {
            self.start(
                None,
                None,
                LanguageAsk::ExecuteCommand(command.clone()),
                0,
                What::Command,
            );
        }
        Ok(applied)
    }

    fn tooling_action(&self, action: &CodeAction, snapshot: &Snapshot) -> ToolingCodeAction {
        let files = action
            .edit
            .edits
            .iter()
            .filter(|(_, edits)| !edits.is_empty())
            .map(|(path, _)| {
                let key = path_key(path);
                ActionFile {
                    path: path.clone(),
                    document: self
                        .docs
                        .iter()
                        .find(|doc| doc.key == key)
                        .map(|doc| doc.id),
                }
            })
            .collect();
        ToolingCodeAction {
            title: action.title.clone(),
            kind: action.kind.clone(),
            preferred: action.preferred,
            edit: action.edit.clone(),
            command: action.command.clone(),
            files,
            snapshot: snapshot.clone(),
            session: self.session,
            origin: None,
            file_epoch: self.file_epoch,
        }
    }

    /// Answers a question the server asked ([`LanguageEvent::Question`]) with one of its actions.
    pub fn answer_question(&mut self, token: u64, action: Option<&str>) {
        self.backend.answer_question(token, action);
    }

    // -- what was asked, answered ----------------------------------------------------------------------

    fn answered(&mut self, ticket: Ticket, answer: Answer, editors: &mut dyn EditorSet) {
        let Some(flight) = self.inflight.remove(&ticket) else {
            return;
        };
        let document = flight.document;
        if let (Some(id), Some(class)) = (document, flight.class) {
            if let Some(state) = self.docs.iter_mut().find(|doc| doc.id == id) {
                if state.slots[class as usize] == Some(ticket) {
                    state.slots[class as usize] = None;
                }
            }
        }
        match answer {
            Answer::Cancelled => return,
            Answer::Failed(error) => {
                self.event(LanguageEvent::RequestFailed { ticket, error });
                return;
            }
            _ => {}
        }
        let encoding = self.encoding;
        // Said about a text that has changed since, asked for again once it is still
        let current = document
            .and_then(|id| editors.editor_mut(id))
            .is_some_and(|editor| editor.document().version() == flight.version);
        match flight.what {
            What::Completion {
                caret: requested,
                anchor,
                word_start,
                secondary,
            } => {
                let Some(editor) = document.and_then(|id| editors.editor_mut(id)) else {
                    return;
                };
                let caret = editor.caret_position();
                if !current
                    || caret != requested
                    || editor.document().anchor() != anchor
                    || editor.document().extra_carets() != secondary
                    || editor.read_only
                {
                    self.event(LanguageEvent::Stale { ticket });
                    return;
                }
                let found = answer.completions().unwrap_or_default();
                with_services(editor, |services, doc| {
                    let list = convert::completion_list(&found, doc, caret, word_start, encoding);
                    let range =
                        convert::completion_replace_range(&found, doc, caret, word_start, encoding);
                    if list.items.is_empty() {
                        services.close_completions();
                    } else {
                        services.set_completions_with_lsp_edits(
                            doc,
                            list.items,
                            Some(range),
                            list.additional_edits,
                        );
                        // After the list is set, which resets the ranges
                        services.set_completion_replace_ranges(list.ranges);
                    }
                });
            }
            What::Hover => {
                if let Some(editor) = document.and_then(|id| editors.editor_mut(id)) {
                    let hover = answer.hover().map(|contents| HoverInfo {
                        action: String::new(),
                        range: None,
                        contents,
                    });
                    editor.services_mut().set_hover(hover);
                }
            }
            What::Signature => {
                if let Some(editor) = document.and_then(|id| editors.editor_mut(id)) {
                    let help = answer
                        .signature()
                        .and_then(|help| convert::signature_help(&help));
                    editor.services_mut().set_signature_help(help);
                }
            }
            What::Inlays => {
                let Answer::InlayHints(hints) = answer else {
                    return;
                };
                if !current {
                    self.retry_decorations(document);
                    self.event(LanguageEvent::Stale { ticket });
                    return;
                }
                if let Some(editor) = document.and_then(|id| editors.editor_mut(id)) {
                    let hints =
                        with_services(editor, |_, doc| convert::inlay_hints(doc, &hints, encoding));
                    editor.services_mut().set_inlays(hints);
                }
            }
            What::Semantic => {
                let Answer::Semantic(spans) = answer else {
                    return;
                };
                let Some(spans) = spans.filter(|_| current) else {
                    // A change that did not fit what was kept, or a text that moved on: ask again
                    self.retry_decorations(document);
                    return;
                };
                if let Some(editor) = document.and_then(|id| editors.editor_mut(id)) {
                    let tokens = with_services(editor, |_, doc| {
                        convert::semantic_tokens(doc, &spans, encoding)
                    });
                    editor
                        .services_mut()
                        .set_semantic_tokens_for_version(flight.version, tokens);
                }
            }
            What::Actions {
                path,
                snapshot,
                file_epoch,
            } => {
                if file_epoch != self.file_epoch || !current {
                    self.event(LanguageEvent::Stale { ticket });
                    return;
                }
                let all = answer.actions();
                let Some(document) = document else { return };
                if let Some(editor) = editors.editor_mut(document) {
                    let items = convert::code_actions(editor.document(), &path, &all, encoding);
                    if items.is_empty() {
                        editor.services_mut().close_code_actions();
                    } else {
                        editor.services_mut().set_code_actions(items);
                    }
                }
                let actions = all
                    .iter()
                    .map(|action| {
                        let mut offered = self.tooling_action(action, &snapshot);
                        offered.origin = Some(document);
                        offered
                    })
                    .collect();
                self.event(LanguageEvent::CodeActions {
                    ticket,
                    document,
                    actions,
                });
            }
            What::Command => {}
            What::LensTitle { line, character } => {
                let (Some(document), Answer::LensTitle(Some(title))) = (document, answer) else {
                    return;
                };
                if let Some(state) = self.docs.iter_mut().find(|doc| doc.id == document) {
                    if let Some((lens, _)) = state
                        .lenses
                        .iter_mut()
                        .find(|(lens, _)| lens.line == line && lens.character == character)
                    {
                        lens.title = title;
                    }
                    let items = convert::lens_items(&state.lenses);
                    if let Some(editor) = editors.editor_mut(document) {
                        editor.set_lenses(items);
                    }
                }
            }
            What::Navigation(kind, snapshot) => {
                let places = answer.places();
                let stale = places.iter().any(|place| {
                    self.document_at(&place.path).is_some_and(|id| {
                        !snapshot.iter().any(|&(doc, version)| {
                            doc == id
                                && editors
                                    .editor_mut(id)
                                    .is_some_and(|e| e.document().version() == version)
                        })
                    })
                });
                if !current || stale {
                    self.event(LanguageEvent::Stale { ticket });
                } else {
                    self.event(LanguageEvent::Places {
                        ticket,
                        kind,
                        places,
                    });
                }
            }
            What::Symbols => {
                if let Some(document) = document {
                    self.event(LanguageEvent::DocumentSymbols {
                        ticket,
                        document,
                        symbols: answer.symbols(),
                    });
                }
            }
            What::Folding => {
                if let Some(document) = document {
                    self.event(LanguageEvent::Folding {
                        ticket,
                        document,
                        ranges: answer.folding(),
                    });
                }
            }
            What::Lenses => {
                let Some(document) = document else { return };
                let lenses = answer.code_lenses();
                let kept: Vec<(CodeLens, String)> = lenses
                    .iter()
                    .map(|lens| {
                        let command = lens
                            .raw
                            .get("command")
                            .and_then(|command| command.get("command"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned();
                        (lens.clone(), command)
                    })
                    .collect();
                if let Some(state) = self.docs.iter_mut().find(|doc| doc.id == document) {
                    state.lenses = kept;
                    let items = convert::lens_items(&state.lenses);
                    if let Some(editor) = editors.editor_mut(document) {
                        editor.set_lenses(items);
                    }
                }
                // Lenses a server leaves to be resolved say nothing until they are
                for lens in lenses.iter().filter(|lens| lens.title.is_empty()).take(64) {
                    self.start(
                        None,
                        None,
                        LanguageAsk::ResolveCodeLens(lens.clone()),
                        0,
                        What::LensTitle {
                            line: lens.line,
                            character: lens.character,
                        },
                    );
                }
                self.event(LanguageEvent::CodeLenses {
                    ticket,
                    document,
                    lenses,
                });
            }
            What::Highlights => {
                if let Some(document) = document {
                    self.event(LanguageEvent::Highlights {
                        ticket,
                        document,
                        highlights: answer.highlights(),
                    });
                }
            }
            What::WorkspaceSymbols => self.event(LanguageEvent::WorkspaceSymbols {
                ticket,
                symbols: answer.workspace_symbols(),
            }),
            What::PrepareRename => {
                if let Some(document) = document {
                    self.event(LanguageEvent::RenamePrepared {
                        ticket,
                        document,
                        preparation: answer.prepared_rename(),
                    });
                }
            }
            What::Format => {
                let Some(document) = document else { return };
                if !current {
                    self.event(LanguageEvent::Stale { ticket });
                    return;
                }
                let Some(editor) = editors.editor_mut(document) else {
                    return;
                };
                let applied = !editor.read_only
                    && answer.edits().is_some_and(|edits| {
                        convert::text_edits(editor.document(), &edits, encoding)
                            .is_ok_and(|edits| editor.apply_shared_edits(&edits))
                    });
                if !applied {
                    self.event(LanguageEvent::FormatRejected { ticket, document });
                    return;
                }
                self.event(LanguageEvent::Formatted { ticket, document });
            }
            What::Rename {
                snapshot,
                file_epoch,
                origin,
            } => {
                let Some(edit) = answer.workspace_edit() else {
                    return;
                };
                let result = if file_epoch != self.file_epoch
                    || !snapshot.iter().any(|&(id, v)| {
                        id == origin
                            && editors
                                .editor_mut(id)
                                .is_some_and(|e| e.document().version() == v)
                    }) {
                    Err(WorkspaceEditError::Stale {
                        path: self
                            .docs
                            .iter()
                            .find(|d| d.id == origin)
                            .map(|d| d.path.clone())
                            .unwrap_or_default(),
                    })
                } else {
                    self.apply_workspace_edit(&edit, editors, Some(&snapshot))
                };
                self.event(LanguageEvent::Renamed { ticket, result });
            }
        }
    }

    fn retry_decorations(&mut self, document: Option<DocumentId>) {
        let now = self.now_ms;
        if let Some(state) = self.docs.iter_mut().find(|doc| Some(doc.id) == document) {
            state.want_decorations = true;
            state.changed_at = now;
        }
    }

    // -- asking ------------------------------------------------------------------------------------------

    // The version of the text in each followed document's editor now
    fn versions(&self, editors: &mut dyn EditorSet) -> Snapshot {
        self.docs
            .iter()
            .filter_map(|doc| {
                editors
                    .editor_mut(doc.id)
                    .map(|editor| (doc.id, editor.document().version()))
            })
            .collect()
    }

    fn target<'a>(
        &mut self,
        id: DocumentId,
        editors: &'a mut dyn EditorSet,
    ) -> Result<(usize, &'a mut CodeEditor), ToolingError> {
        let index = self.index_of(id)?;
        self.track_state();
        if self.failed {
            return Err(ToolingError::Stopped(
                self.backend
                    .failure()
                    .unwrap_or_else(|| "server stopped".into()),
            ));
        }
        // A typed trigger can precede this frame's pump. Send the edit before the request that uses it.
        if !self.docs[index].opened
            || editors
                .editor_mut(id)
                .is_some_and(|e| e.document().version() != self.docs[index].synced)
        {
            self.sync_documents(editors);
        }
        let editor = editors.editor_mut(id).ok_or(ToolingError::NoEditor(id))?;
        Ok((index, editor))
    }

    fn site_of(&self, index: usize, editor: &CodeEditor, at: TextPosition) -> Site {
        let position = text_position_to_lsp_position(editor.document(), at, self.encoding);
        Site::new(
            self.docs[index].path.clone(),
            position.line,
            position.character,
        )
    }

    fn started(&self, ticket: Option<Ticket>, what: &'static str) -> Result<Ticket, ToolingError> {
        match (ticket, self.backend.failure()) {
            (Some(ticket), _) => Ok(ticket),
            (None, Some(why)) => Err(ToolingError::Stopped(why)),
            (None, None) => Err(ToolingError::Unsupported(what)),
        }
    }

    /// Asks what can be written at the caret. The list is put into the editor's services as it is
    /// answered, kept to what continues what is typed.
    pub fn complete(
        &mut self,
        id: DocumentId,
        editors: &mut dyn EditorSet,
        trigger: CompletionTrigger,
    ) -> Result<Ticket, ToolingError> {
        let (index, editor) = self.target(id, editors)?;
        let caret = editor.caret_position();
        let word_start =
            convert::word_start_column(editor.document().line_at(caret.line), caret.column);
        let version = editor.document().version();
        let at = self.site_of(index, editor, caret);
        let start = text_position_to_lsp_position(
            editor.document(),
            TextPosition::new(caret.line, word_start),
            self.encoding,
        );
        let ticket = self.start(
            Some(index),
            Some(Class::Completion),
            LanguageAsk::Complete {
                at,
                word_start: start.character,
                trigger,
            },
            version,
            What::Completion {
                caret,
                anchor: editor.document().anchor(),
                secondary: editor.document().extra_carets().to_vec(),
                word_start,
            },
        );
        self.started(ticket, "completion")
    }

    /// Tells the service a character was typed at the caret, after the editor wrote it. Asks for
    /// completion where the server completes after it or a name is being typed, for signature help
    /// after an opening bracket or a comma, and closes the completion list on anything else.
    pub fn typed(
        &mut self,
        id: DocumentId,
        editors: &mut dyn EditorSet,
        character: char,
    ) -> Result<Option<Ticket>, ToolingError> {
        let trigger = if self.backend.triggers_completion(character) {
            Some(CompletionTrigger::Character(character))
        } else if convert::is_word_char(character) && self.backend.offers("completionProvider") {
            Some(CompletionTrigger::Invoked)
        } else {
            None
        };
        if let Some(trigger) = trigger {
            return self.complete(id, editors, trigger).map(Some);
        }
        if let Ok((_, editor)) = self.target(id, editors) {
            editor.services_mut().close_completions();
        }
        if matches!(character, '(' | ',') && self.backend.offers("signatureHelpProvider") {
            return self.signature_help(id, editors).map(Some);
        }
        Ok(None)
    }

    pub fn hover(
        &mut self,
        id: DocumentId,
        editors: &mut dyn EditorSet,
        at: TextPosition,
    ) -> Result<Ticket, ToolingError> {
        let (index, editor) = self.target(id, editors)?;
        let site = self.site_of(index, editor, at);
        let version = editor.document().version();
        let ticket = self.start(
            Some(index),
            Some(Class::Hover),
            LanguageAsk::Hover(site),
            version,
            What::Hover,
        );
        self.started(ticket, "hover")
    }

    /// Asks for the signature of the call the caret is in.
    pub fn signature_help(
        &mut self,
        id: DocumentId,
        editors: &mut dyn EditorSet,
    ) -> Result<Ticket, ToolingError> {
        let (index, editor) = self.target(id, editors)?;
        let caret = editor.caret_position();
        let before = editor
            .document()
            .line_at(caret.line)
            .get(..caret.column)
            .unwrap_or("");
        // The argument the caret is in when the server does not say: the commas since the bracket
        let mut depth = 0i32;
        let mut argument = 0i32;
        for character in before.chars().rev() {
            match character {
                ')' | ']' | '}' => depth += 1,
                '(' | '[' | '{' if depth == 0 => break,
                '(' | '[' | '{' => depth -= 1,
                ',' if depth == 0 => argument += 1,
                _ => {}
            }
        }
        let site = self.site_of(index, editor, caret);
        let version = editor.document().version();
        let ticket = self.start(
            Some(index),
            Some(Class::Signature),
            LanguageAsk::SignatureHelp {
                at: site,
                fallback_argument: argument,
            },
            version,
            What::Signature,
        );
        self.started(ticket, "signature help")
    }

    /// Asks where a name is declared, its type is, it is implemented or it is used. The places
    /// come back as [`LanguageEvent::Places`].
    pub fn navigate(
        &mut self,
        id: DocumentId,
        editors: &mut dyn EditorSet,
        at: TextPosition,
        kind: NavigationKind,
    ) -> Result<Ticket, ToolingError> {
        let (index, editor) = self.target(id, editors)?;
        let site = self.site_of(index, editor, at);
        let version = editor.document().version();
        let ask = match kind {
            NavigationKind::Definition => LanguageAsk::Definition(site),
            NavigationKind::TypeDefinition => LanguageAsk::TypeDefinition(site),
            NavigationKind::Implementation => LanguageAsk::Implementation(site),
            // The C# editor lists the declaration among the places a name is used
            NavigationKind::References => LanguageAsk::References {
                at: site,
                include_declaration: true,
            },
        };
        let snapshot = self.versions(editors);
        let ticket = self.start(
            Some(index),
            Some(Class::Navigation),
            ask,
            version,
            What::Navigation(kind, snapshot),
        );
        self.started(ticket, "navigation")
    }

    /// Asks what could be done about the selection, or the caret. The list goes into the editor's
    /// code actions popup, reduced to the actions that change this document alone.
    pub fn code_actions(
        &mut self,
        id: DocumentId,
        editors: &mut dyn EditorSet,
        range: Option<TextRange>,
    ) -> Result<Ticket, ToolingError> {
        let snapshot = self.versions(editors);
        let (index, editor) = self.target(id, editors)?;
        let caret = editor.caret_position();
        let range = range.unwrap_or(TextRange::new(caret, caret));
        let lsp = convert::lsp_range(editor.document(), range, self.encoding);
        let version = editor.document().version();
        let path = self.docs[index].path.clone();
        let ticket = self.start(
            Some(index),
            Some(Class::Actions),
            LanguageAsk::CodeActions {
                path: path.clone(),
                range: lsp,
                only: None,
            },
            version,
            What::Actions {
                path,
                snapshot,
                file_epoch: self.file_epoch,
            },
        );
        self.started(ticket, "code actions")
    }

    /// Formats the whole document, or the range. The edit is made to the editor when it is answered,
    /// as one undo step, and only if the text is still the one that was formatted.
    pub fn format(
        &mut self,
        id: DocumentId,
        editors: &mut dyn EditorSet,
        range: Option<TextRange>,
    ) -> Result<Ticket, ToolingError> {
        let (index, editor) = self.target(id, editors)?;
        let version = editor.document().version();
        let path = self.docs[index].path.clone();
        let (tab_size, insert_spaces) = (self.config.tab_size, self.config.insert_spaces);
        let ask = match range {
            Some(range) => LanguageAsk::FormatRange {
                path,
                range: convert::lsp_range(editor.document(), range, self.encoding),
                tab_size,
                insert_spaces,
            },
            None => LanguageAsk::Format {
                path,
                tab_size,
                insert_spaces,
            },
        };
        let ticket = self.start(None, None, ask, version, What::Format);
        let ticket = self.belongs_to(ticket, id);
        self.started(ticket, "formatting")
    }

    /// Asks whether the name at a position can be renamed, and what is renamed.
    pub fn prepare_rename(
        &mut self,
        id: DocumentId,
        editors: &mut dyn EditorSet,
        at: TextPosition,
    ) -> Result<Ticket, ToolingError> {
        let (index, editor) = self.target(id, editors)?;
        let site = self.site_of(index, editor, at);
        let version = editor.document().version();
        let ticket = self.start(
            None,
            None,
            LanguageAsk::PrepareRename(site),
            version,
            What::PrepareRename,
        );
        let ticket = self.belongs_to(ticket, id);
        self.started(ticket, "rename")
    }

    /// Renames the name at a position. The edits are made to the documents followed when it is
    /// answered, the edits to other files come out in [`LanguageEvent::Renamed`].
    pub fn rename(
        &mut self,
        id: DocumentId,
        editors: &mut dyn EditorSet,
        at: TextPosition,
        new_name: &str,
    ) -> Result<Ticket, ToolingError> {
        let snapshot = self.versions(editors);
        let (index, editor) = self.target(id, editors)?;
        let site = self.site_of(index, editor, at);
        let version = editor.document().version();
        let ticket = self.start(
            None,
            None,
            LanguageAsk::Rename {
                at: site,
                new_name: new_name.to_owned(),
            },
            version,
            What::Rename {
                snapshot,
                file_epoch: self.file_epoch,
                origin: id,
            },
        );
        self.started(ticket, "rename")
    }

    /// Asks what a document declares.
    pub fn document_symbols(&mut self, id: DocumentId) -> Result<Ticket, ToolingError> {
        self.document_request(id, Class::Symbols, What::Symbols, |path| {
            LanguageAsk::DocumentSymbols { path }
        })
    }

    pub fn folding_ranges(
        &mut self,
        id: DocumentId,
        line_count: u32,
    ) -> Result<Ticket, ToolingError> {
        self.document_request(id, Class::Folding, What::Folding, move |path| {
            LanguageAsk::FoldingRanges { path, line_count }
        })
    }

    pub fn code_lenses(&mut self, id: DocumentId) -> Result<Ticket, ToolingError> {
        self.document_request(id, Class::Lenses, What::Lenses, |path| {
            LanguageAsk::CodeLenses { path }
        })
    }

    fn document_request(
        &mut self,
        id: DocumentId,
        class: Class,
        what: What,
        ask: impl FnOnce(String) -> LanguageAsk,
    ) -> Result<Ticket, ToolingError> {
        let index = self.index_of(id)?;
        let path = self.docs[index].path.clone();
        let version = self.docs[index].synced;
        let ticket = self.start(Some(index), Some(class), ask(path), version, what);
        self.started(ticket, "that")
    }

    /// Asks where the name at a position is read and written in the file.
    pub fn document_highlights(
        &mut self,
        id: DocumentId,
        editors: &mut dyn EditorSet,
        at: TextPosition,
    ) -> Result<Ticket, ToolingError> {
        let (index, editor) = self.target(id, editors)?;
        let site = self.site_of(index, editor, at);
        let version = editor.document().version();
        let ticket = self.start(
            Some(index),
            Some(Class::Highlights),
            LanguageAsk::DocumentHighlights(site),
            version,
            What::Highlights,
        );
        self.started(ticket, "document highlights")
    }

    /// Asks for declarations in the workspace by name.
    pub fn workspace_symbols(&mut self, query: &str, limit: usize) -> Result<Ticket, ToolingError> {
        let ticket = self.start(
            None,
            None,
            LanguageAsk::WorkspaceSymbols {
                query: query.to_owned(),
                limit,
            },
            0,
            What::WorkspaceSymbols,
        );
        self.started(ticket, "workspace symbols")
    }

    /// Cancels a request. Its answer is let go.
    pub fn cancel(&mut self, ticket: Ticket) -> bool {
        let known = self.inflight.remove(&ticket);
        if let Some(flight) = &known {
            if let (Some(id), Some(class)) = (flight.document, flight.class) {
                if let Some(state) = self.docs.iter_mut().find(|doc| doc.id == id) {
                    if state.slots[class as usize] == Some(ticket) {
                        state.slots[class as usize] = None;
                    }
                }
            }
        }
        self.backend.cancel(ticket) || known.is_some()
    }

    // -- what is waiting ---------------------------------------------------------------------------------

    /// The requests asked and not answered yet, oldest first, for a host that shows what is pending.
    pub fn pending(&self) -> Vec<Ticket> {
        let mut tickets: Vec<Ticket> = self.inflight.keys().copied().collect();
        tickets.sort_unstable();
        tickets
    }

    /// How many requests are waiting.
    pub fn pending_count(&self) -> usize {
        self.inflight.len()
    }

    /// Whether a request is still waiting for its answer.
    pub fn is_pending(&self, ticket: Ticket) -> bool {
        self.inflight.get(&ticket).is_some()
    }

    /// Cancels every request that is waiting, the way [`LanguageUi::cancel`] does one, and says how
    /// many there were. A late answer to one changes nothing.
    pub fn cancel_all(&mut self) -> usize {
        let tickets = self.pending();
        let count = tickets.len();
        for ticket in tickets {
            self.cancel(ticket);
        }
        count
    }

    /// The version of a followed document's text the server was last told of, `None` for one that
    /// is not open in it.
    pub fn synced_version(&self, id: DocumentId) -> Option<i32> {
        let doc = self.docs.iter().find(|doc| doc.id == id)?;
        doc.opened
            .then(|| self.backend.document_version(&doc.path))
            .flatten()
    }

    /// A code action of the server's made into one this service can make, for the documents it
    /// follows as they are now (their text as the server was last told). It is the way to make one
    /// without a request, to try a closed file or a stale edit. It belongs to this server session:
    /// after [`LanguageUi::reconnect`] it is stale.
    pub fn code_action(&self, action: &CodeAction) -> ToolingCodeAction {
        self.tooling_action(action, &self.snapshot())
    }

    /// Asks the server to shut down, and lets go of everything waiting.
    /// Reopen followed documents against a fresh transport and negotiate its encoding independently.
    pub fn reconnect(&mut self, backend: Box<dyn LanguageBackend>, editors: &mut dyn EditorSet) {
        self.shutdown();
        self.backend = backend;
        self.session = next_session();
        self.set_workspace_files(None);
        self.ready = false;
        self.failed = false;
        self.encoding = PositionEncodingKind::Utf16;
        self.events.clear();
        for state in &mut self.docs {
            state.opened = false;
            state.versions.clear();
            state.lenses.clear();
            state.want_decorations = true;
            if let Some(editor) = editors.editor_mut(state.id) {
                editor.set_lenses(Vec::new());
                let services = editor.services_mut();
                services.close_completions();
                services.close_code_actions();
                services.clear_diagnostics();
                services.set_hover(None);
                services.set_signature_help(None);
                services.set_inlays(Vec::new());
                services.set_semantic_tokens(Vec::new());
            }
        }
    }

    /// Tells the server of files that changed on the disk (a project added, what a checkout or a build
    /// wrote), when the host has watched for them. Only what the server registered to be told of and is
    /// not open in it is sent (see `LanguageSession::files_changed`); a server that is not ready is told
    /// nothing.
    pub fn files_changed(&mut self, changes: &[(String, horizon_tooling::FileChange)]) {
        if self.ready && !self.failed && !changes.is_empty() {
            self.backend.files_changed(changes);
        }
    }

    pub fn shutdown(&mut self) {
        self.ready = false;
        self.failed = true;
        for (&ticket, _) in self.inflight.iter() {
            self.backend.cancel(ticket);
        }
        self.inflight.clear();
        for doc in &mut self.docs {
            doc.slots = [None; CLASSES];
        }
        self.backend.shutdown();
    }
}

impl std::fmt::Debug for LanguageUi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanguageUi")
            .field("ready", &self.ready)
            .field("failed", &self.failed)
            .field("documents", &self.docs.len())
            .field("in_flight", &self.inflight.len())
            .finish()
    }
}
