//! A language server client with no I/O of its own: the whole of the protocol
//! behaviour of Horizon.Tooling's `LanguageServer` as a state machine a host
//! drives with the messages it reads and writes. A browser host feeds it from
//! a WebSocket or a worker, a native host from a process (the native
//! `LanguageServer` is the ready-made one).
//!
//! What it does for its host: initialize, initialized and capabilities,
//! everything asked before the server answered initialize waits in order,
//! incremental open, change and close, versioned diagnostics, cancellation of
//! requests that were superseded, background requests held back while typing,
//! diagnostics pulled once a file has been still, shutdown and exit.
//!
//! ```ignore
//! let mut client = LanguageClient::new(ClientOptions::new("pyright", "python", "/work"));
//! client.start();
//! loop {
//!     for message in client.drain_outbox() { transport.send(message); }
//!     if let Some(message) = transport.receive() { client.receive(message); }
//!     client.tick(now_ms);
//!     for reply in client.take_replies() { /* by reply.id */ }
//! }
//! ```

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;

use serde_json::{Value, json};

use crate::bounded::{BoundedMap, BoundedQueue};
use crate::jsonrpc::{JsonRpcId, JsonRpcMessage, RemoteError};
use crate::lsp::LspRange;
use crate::lsp_features::{
    CodeAction, CompletionDocumentation, CompletionTrigger, Completions, Place, RenamePreparation,
    SignatureHelp, Symbol, TextEdit, WorkspaceEdit, code_action_params, completion_params,
    execute_command_params, formatting_params, parse_code_action, parse_code_actions,
    parse_completion_resolution, parse_completions, parse_hover, parse_places,
    parse_prepare_rename, parse_signature_help, parse_symbols, parse_text_edits,
    parse_workspace_edit, position_params, range_formatting_params, references_params,
    rename_params,
};
use crate::lsp_navigation::{
    Call, CodeLens, FoldingRange, HierarchyItem, Highlight, InlayHint, WorkspaceSymbol,
    folding_from_symbols, hierarchy_params, inlay_hint_params, on_type_formatting_params,
    parse_calls, parse_code_lenses, parse_folding_ranges, parse_hierarchy_items, parse_highlights,
    parse_inlay_hints, parse_lens_title, parse_resolved_symbol, parse_selection_ranges,
    parse_workspace_symbols, selection_range_params, workspace_symbol_params,
};
use crate::lsp_semantic::{
    SemanticSpan, SemanticTokensState, SemanticUpdate, decode, delta_params, full_params,
    parse_tokens, parse_update, range_params,
};
use crate::lsp_session::{ClientOptions, LanguageSession, Refresh, RequestOutcome};
use crate::lsp_sync::{LineSplice, Notification, file_uri};

/// What a request was, so its answer is read the right way.
pub type RequestId = i64;

/// The most requests asked and not yet answered. Past it the oldest is cancelled.
pub const MAX_PENDING_REQUESTS: usize = 1024;
/// The most answers kept for the host to take. Past it the oldest are dropped.
pub const MAX_KEPT_REPLIES: usize = 4096;
/// The most files whose semantic tokens are kept to ask for changes against.
pub const MAX_SEMANTIC_FILES: usize = 256;

/// Why a request did not get an answer.
#[derive(Debug, Clone, PartialEq)]
pub enum RequestError {
    /// The server answered the request with an error.
    Remote(RemoteError),
    /// The server stopped, or never started, before it answered. The reason it gave, if any.
    Stopped(String),
}

impl RequestError {
    /// What went wrong, in words.
    pub fn message(&self) -> &str {
        match self {
            Self::Remote(error) => &error.message,
            Self::Stopped(why) => why,
        }
    }

    /// The server's error code, for an error the server answered with.
    pub fn code(&self) -> Option<i64> {
        match self {
            Self::Remote(error) => Some(i64::from(error.code)),
            Self::Stopped(_) => None,
        }
    }
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Remote(error) => write!(f, "{} ({})", error.message, error.code),
            Self::Stopped(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for RequestError {}

/// Where a client is in the life of its server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientState {
    /// Not started.
    Created,
    /// `initialize` is out, what is asked waits.
    Initializing,
    /// Initialize was answered, what is asked goes straight out.
    Ready,
    /// `shutdown` is out.
    ShuttingDown,
    /// Shut down and told to exit.
    Stopped,
    /// It stopped by itself or initialize failed, see [`LanguageClient::failure`].
    Failed,
}

/// What a request asked, with what is needed to read the answer.
#[derive(Debug, Clone)]
pub enum RequestKind {
    Initialize,
    Shutdown,
    Completion {
        line: u32,
        character: u32,
        word_start: u32,
    },
    CompletionResolve,
    Hover,
    Definition,
    Declaration,
    TypeDefinition,
    Implementation,
    References,
    SignatureHelp {
        /// The argument to say is the current one when the server says none.
        fallback_argument: i32,
    },
    DocumentSymbols,
    WorkspaceSymbols {
        limit: usize,
    },
    ResolveWorkspaceSymbol,
    FoldingRanges {
        line_count: u32,
    },
    // Folds from the symbols of a file, for a server that has no folding of its own
    FoldingFromSymbols {
        path: String,
        line_count: u32,
    },
    CodeLenses,
    ResolveCodeLens,
    InlayHints,
    Hierarchy,
    Calls {
        end: &'static str,
        sites_in: Option<String>,
    },
    Highlights,
    SelectionRanges,
    OnTypeFormatting,
    SemanticFull {
        uri: String,
    },
    SemanticDelta {
        uri: String,
    },
    SemanticRange,
    PrepareRename,
    Rename,
    Formatting,
    RangeFormatting,
    CodeActions {
        only: Option<String>,
    },
    CodeActionResolve,
    ExecuteCommand,
    /// A request of the server's own (an extension of the protocol, `hidl/layoutTree`), answered
    /// with what the server said as it said it ([`Answer::Custom`]).
    Custom {
        method: String,
    },
    PullDiagnostics {
        uri: String,
        version: Option<i32>,
    },
}

impl RequestKind {
    // An error the server answered with reaches the caller for these, the rest answer with nothing
    fn propagates_errors(&self) -> bool {
        matches!(
            self,
            Self::PrepareRename
                | Self::CodeActionResolve
                | Self::ExecuteCommand
                | Self::Initialize
                | Self::Custom { .. }
                | Self::Hierarchy
                | Self::Calls { .. }
        )
    }

    // What of a server's answer is not worth asking while the user types
    fn is_background(&self) -> bool {
        matches!(
            self,
            Self::DocumentSymbols
                | Self::PullDiagnostics { .. }
                | Self::FoldingRanges { .. }
                | Self::FoldingFromSymbols { .. }
                | Self::CodeLenses
                | Self::InlayHints
                | Self::Highlights
                | Self::SemanticFull { .. }
                | Self::SemanticDelta { .. }
                | Self::SemanticRange
        )
    }
}

/// What a server answered, read by what was asked.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Initialized,
    Completions(Option<Completions>),
    CompletionResolved(Option<CompletionDocumentation>),
    Hover(Option<String>),
    Places(Vec<Place>),
    Signature(Option<SignatureHelp>),
    Symbols(Vec<Symbol>),
    WorkspaceSymbols(Vec<WorkspaceSymbol>),
    /// Where a workspace symbol is, `None` when the server could not say.
    ResolvedSymbol(Option<Place>),
    /// `None` for a server with no folding, or that did not say.
    Folding(Option<Vec<FoldingRange>>),
    CodeLenses(Vec<CodeLens>),
    /// What a code lens says, `None` when it still says nothing.
    LensTitle(Option<String>),
    InlayHints(Vec<InlayHint>),
    /// What a prepared call or type hierarchy, or the supertypes or subtypes of one, found.
    Hierarchy(Vec<HierarchyItem>),
    Calls(Vec<Call>),
    Highlights(Vec<Highlight>),
    /// The ranges around a position, the smallest first.
    Selection(Vec<LspRange>),
    /// The names of a file by semantic tokens, in the encoding the server counts in (UTF-16 as this
    /// client asks for it). `None` when the tokens could not be taken (a change that did not fit what
    /// was kept: ask again for the whole).
    Semantic(Option<Vec<SemanticSpan>>),
    PrepareRename(Option<RenamePreparation>),
    Rename(Option<WorkspaceEdit>),
    Edits(Option<Vec<TextEdit>>),
    Actions(Vec<CodeAction>),
    ActionResolved(Option<CodeAction>),
    /// What a server said to a request of its own ([`LanguageClient::custom_request`]): the result
    /// as it came, `null` when the server said nothing. An error it answered with is [`Answer::Failed`].
    Custom(Value),
    /// A command ran, or diagnostics were pulled (what they said went the way a published report does).
    Done,
    ShutDown,
    /// The request was cancelled, superseded by a newer one, or the client was told to.
    Cancelled,
    /// The server answered with an error, or stopped before answering.
    Failed(RequestError),
}

impl Answer {
    /// The completions, `None` for nothing to offer or another kind of answer.
    pub fn completions(self) -> Option<Completions> {
        match self {
            Answer::Completions(items) => items,
            _ => None,
        }
    }

    pub fn hover(self) -> Option<String> {
        match self {
            Answer::Hover(said) => said,
            _ => None,
        }
    }

    /// The places of a definition or a references answer, none for another kind.
    pub fn places(self) -> Vec<Place> {
        match self {
            Answer::Places(places) => places,
            _ => Vec::new(),
        }
    }

    pub fn signature(self) -> Option<SignatureHelp> {
        match self {
            Answer::Signature(help) => help,
            _ => None,
        }
    }

    pub fn symbols(self) -> Vec<Symbol> {
        match self {
            Answer::Symbols(symbols) => symbols,
            _ => Vec::new(),
        }
    }

    pub fn prepared_rename(self) -> Option<RenamePreparation> {
        match self {
            Answer::PrepareRename(prepared) => prepared,
            _ => None,
        }
    }

    /// The edits a rename made, by file.
    pub fn workspace_edit(self) -> Option<WorkspaceEdit> {
        match self {
            Answer::Rename(edit) => edit,
            _ => None,
        }
    }

    /// The edits of formatting a file or a range.
    pub fn edits(self) -> Option<Vec<TextEdit>> {
        match self {
            Answer::Edits(edits) => edits,
            _ => None,
        }
    }

    pub fn actions(self) -> Vec<CodeAction> {
        match self {
            Answer::Actions(actions) => actions,
            _ => Vec::new(),
        }
    }

    pub fn workspace_symbols(self) -> Vec<WorkspaceSymbol> {
        match self {
            Answer::WorkspaceSymbols(symbols) => symbols,
            _ => Vec::new(),
        }
    }

    pub fn folding(self) -> Option<Vec<FoldingRange>> {
        match self {
            Answer::Folding(ranges) => ranges,
            _ => None,
        }
    }

    pub fn code_lenses(self) -> Vec<CodeLens> {
        match self {
            Answer::CodeLenses(lenses) => lenses,
            _ => Vec::new(),
        }
    }

    pub fn inlay_hints(self) -> Vec<InlayHint> {
        match self {
            Answer::InlayHints(hints) => hints,
            _ => Vec::new(),
        }
    }

    pub fn hierarchy(self) -> Vec<HierarchyItem> {
        match self {
            Answer::Hierarchy(items) => items,
            _ => Vec::new(),
        }
    }

    pub fn calls(self) -> Vec<Call> {
        match self {
            Answer::Calls(calls) => calls,
            _ => Vec::new(),
        }
    }

    pub fn highlights(self) -> Vec<Highlight> {
        match self {
            Answer::Highlights(highlights) => highlights,
            _ => Vec::new(),
        }
    }

    pub fn semantic(self) -> Option<Vec<SemanticSpan>> {
        match self {
            Answer::Semantic(spans) => spans,
            _ => None,
        }
    }

    /// What the server said to a request of its own, `None` for any other answer.
    pub fn custom(self) -> Option<Value> {
        match self {
            Answer::Custom(value) => Some(value),
            _ => None,
        }
    }

    /// Why the request failed, in words, `None` for an answer that came.
    pub fn failure(&self) -> Option<&str> {
        self.error().map(RequestError::message)
    }

    /// Why the request failed, `None` for an answer that came.
    pub fn error(&self) -> Option<&RequestError> {
        match self {
            Answer::Failed(error) => Some(error),
            _ => None,
        }
    }
}

/// An answer and the request it is for.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub id: RequestId,
    pub answer: Answer,
}

#[derive(Debug)]
struct Pending {
    kind: RequestKind,
    method: String,
    uri: Option<String>,
}

/// The code of JSON-RPC for something the other side does not do.
const METHOD_NOT_FOUND: i64 = -32601;
/// How long after the last change or completion held requests go out, and the longest they are held for.
pub const QUIET_MS: u64 = 600;
pub const LONGEST_HOLD_MS: u64 = 4000;
/// How long after a file's last change it is asked what is wrong, for a server that is asked.
pub const PULL_AFTER_MS: u64 = 400;

#[derive(Debug)]
pub struct LanguageClient {
    session: LanguageSession,
    state: ClientState,
    failure: Option<String>,
    next_id: RequestId,
    pending: HashMap<RequestId, Pending>,
    outbox: VecDeque<JsonRpcMessage>,
    waiting: VecDeque<JsonRpcMessage>,
    /// What was asked before the server said what it can do, and what it needs for that.
    early: Vec<(RequestId, String)>,
    held: Vec<(RequestId, JsonRpcMessage)>,
    replies: BoundedQueue<Reply>,
    semantic: BoundedMap<String, SemanticTokensState>,
    now_ms: u64,
    busy_at: Option<u64>,
    held_since: u64,
    completing: u32,
    pull_due: HashMap<String, u64>,
    pulling: HashSet<String>,
    pull_again: HashSet<String>,
    deferred: HashMap<u64, JsonRpcId>,
}

impl LanguageClient {
    pub fn new(options: ClientOptions) -> Self {
        Self {
            session: LanguageSession::new(options),
            state: ClientState::Created,
            failure: None,
            next_id: 0,
            pending: HashMap::new(),
            outbox: VecDeque::new(),
            waiting: VecDeque::new(),
            early: Vec::new(),
            held: Vec::new(),
            replies: BoundedQueue::new(MAX_KEPT_REPLIES),
            semantic: BoundedMap::new(MAX_SEMANTIC_FILES),
            now_ms: 0,
            busy_at: None,
            held_since: 0,
            completing: 0,
            pull_due: HashMap::new(),
            pulling: HashSet::new(),
            pull_again: HashSet::new(),
            deferred: HashMap::new(),
        }
    }

    pub fn state(&self) -> ClientState {
        self.state
    }

    /// Whether initialize has been answered.
    pub fn is_ready(&self) -> bool {
        self.state == ClientState::Ready
    }

    /// Why it is not running any more, `None` while it is or before it was started.
    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    pub fn session(&self) -> &LanguageSession {
        &self.session
    }

    pub fn session_mut(&mut self) -> &mut LanguageSession {
        &mut self.session
    }

    /// How the server counts the columns of a line (UTF-16 unless it said otherwise).
    pub fn position_encoding(&self) -> crate::lsp::PositionEncodingKind {
        self.session.capabilities().position_encoding()
    }

    /// The version of a file's text the server was last told of, `None` for a file not open in it.
    pub fn document_version(&self, path: &str) -> Option<i32> {
        self.session.documents().version(&file_uri(path))
    }

    /// Whether the server said it does something (see `ServerCapabilities::offers`).
    pub fn offers(&self, provider: &str) -> bool {
        self.session.offers(provider)
    }

    // -- what goes out ---------------------------------------------------------

    /// Everything to write to the server, in order.
    pub fn drain_outbox(&mut self) -> Vec<JsonRpcMessage> {
        self.outbox.drain(..).collect()
    }

    /// Everything that was answered since last asked, in the order it came.
    pub fn take_replies(&mut self) -> Vec<Reply> {
        self.replies.drain()
    }

    /// Begins initializing: `initialize` goes out, and what is asked from now on waits for its answer.
    pub fn start(&mut self) -> RequestId {
        let params = crate::lsp_session::initialize_params(self.session.options());
        self.state = ClientState::Initializing;
        self.send_now(RequestKind::Initialize, "initialize", Some(params), None)
    }

    fn allocate(&mut self) -> RequestId {
        self.next_id += 1;
        self.next_id
    }

    fn write(&mut self, message: JsonRpcMessage) {
        match self.state {
            ClientState::Ready | ClientState::ShuttingDown => self.outbox.push_back(message),
            ClientState::Created | ClientState::Initializing => self.waiting.push_back(message),
            ClientState::Stopped | ClientState::Failed => {}
        }
    }

    fn send_now(
        &mut self,
        kind: RequestKind,
        method: &str,
        params: Option<Value>,
        uri: Option<String>,
    ) -> RequestId {
        let id = self.allocate();
        self.pending.insert(
            id,
            Pending {
                kind,
                method: method.to_owned(),
                uri,
            },
        );
        self.outbox.push_back(JsonRpcMessage::Request {
            id: JsonRpcId::I64(id),
            method: method.to_owned(),
            params,
        });
        id
    }

    fn notify(&mut self, notification: Notification) {
        self.write(JsonRpcMessage::Notification {
            method: notification.0,
            params: Some(notification.1),
        });
    }

    // Asks the server something once it is ready, behind everything sent before. A server that
    // stopped before this answers it at once with its failure
    fn ask(
        &mut self,
        kind: RequestKind,
        method: &str,
        params: Value,
        uri: Option<String>,
    ) -> RequestId {
        let id = self.allocate();
        if matches!(
            self.state,
            ClientState::Failed | ClientState::Stopped | ClientState::ShuttingDown
        ) {
            let why = self
                .failure
                .clone()
                .unwrap_or_else(|| "the language server exited".to_owned());
            self.replies.push(Reply {
                id,
                answer: Answer::Failed(RequestError::Stopped(why)),
            });
            return id;
        }
        if self.pending.len() >= MAX_PENDING_REQUESTS {
            // The oldest request that is not the life of the server gives way
            let oldest = self
                .pending
                .iter()
                .filter(|(_, p)| !matches!(p.kind, RequestKind::Initialize | RequestKind::Shutdown))
                .map(|(id, _)| *id)
                .min();
            if let Some(oldest) = oldest {
                self.cancel(oldest);
            }
        }
        let background = kind.is_background();
        let message = JsonRpcMessage::Request {
            id: JsonRpcId::I64(id),
            method: method.to_owned(),
            params: Some(params),
        };
        self.pending.insert(
            id,
            Pending {
                kind,
                method: method.to_owned(),
                uri: uri.clone(),
            },
        );
        if background && self.hold_background(id, &message, method, uri.as_deref()) {
            return id;
        }
        self.write(message);
        id
    }

    fn ask_if(
        &mut self,
        provider: &str,
        kind: RequestKind,
        method: &str,
        params: Value,
    ) -> Option<RequestId> {
        // Somebody who asks right after opening a file gets the answer when the server is there.
        let starting = matches!(self.state, ClientState::Created | ClientState::Initializing);
        let id = (starting || self.offers(provider)).then(|| self.ask(kind, method, params, None));
        if starting {
            self.early.extend(id.map(|id| (id, provider.to_owned())));
        }
        id
    }

    // Answers what was asked early and is not one of the things the server does.
    fn refuse_early(&mut self) {
        for (id, provider) in std::mem::take(&mut self.early) {
            if self.offers(&provider) {
                continue;
            }
            let Some(asked) = self.pending.remove(&id) else {
                continue;
            };
            self.waiting.retain(|message| {
                !matches!(message, JsonRpcMessage::Request { id: JsonRpcId::I64(waiting), .. } if *waiting == id)
            });
            self.replies.push(Reply {
                id,
                answer: Answer::Failed(RequestError::Remote(RemoteError {
                    code: METHOD_NOT_FOUND,
                    message: format!("the language server doesn't support {}", asked.method),
                    data: None,
                })),
            });
        }
    }

    // -- keeping typing quick --------------------------------------------------

    fn busy(&self) -> bool {
        self.completing > 0
            || self
                .busy_at
                .is_some_and(|at| self.now_ms.saturating_sub(at) < QUIET_MS)
    }

    /// Says the user did something that wants answering quickly.
    pub fn typing(&mut self, now_ms: u64) {
        self.now_ms = self.now_ms.max(now_ms);
        self.busy_at = Some(now_ms);
    }

    // Keeps a background request back while typing goes on, false to send it now. A newer one for the
    // same method and file supersedes the older, which is answered as cancelled
    fn hold_background(
        &mut self,
        id: RequestId,
        message: &JsonRpcMessage,
        method: &str,
        uri: Option<&str>,
    ) -> bool {
        if matches!(self.state, ClientState::Failed | ClientState::Stopped) {
            return false;
        }
        if self.held.is_empty() && !self.busy() {
            return false;
        }
        if let Some(uri) = uri {
            let same = self.held.iter().rposition(|(held_id, _)| {
                self.pending
                    .get(held_id)
                    .is_some_and(|p| p.method == method && p.uri.as_deref() == Some(uri))
            });
            if let Some(index) = same {
                let (superseded, _) = self.held.remove(index);
                self.pending.remove(&superseded);
                self.replies.push(Reply {
                    id: superseded,
                    answer: Answer::Cancelled,
                });
            }
        }
        if self.held.is_empty() {
            self.held_since = self.now_ms;
        }
        self.held.push((id, message.clone()));
        true
    }

    fn release_held(&mut self) {
        if self.held.is_empty()
            || (self.busy()
                && self.now_ms.saturating_sub(self.held_since) < LONGEST_HOLD_MS
                && self.failure.is_none())
        {
            return;
        }
        for (_, message) in std::mem::take(&mut self.held) {
            self.write(message);
        }
    }

    /// Moves time on. Held requests go out once typing has stopped (or they waited long enough),
    /// files that have been still are asked what is wrong.
    pub fn tick(&mut self, now_ms: u64) {
        self.now_ms = self.now_ms.max(now_ms);
        let due: Vec<String> = self
            .pull_due
            .iter()
            .filter(|(_, at)| **at <= self.now_ms)
            .map(|(uri, _)| uri.clone())
            .collect();
        for uri in due {
            self.pull_due.remove(&uri);
            self.pull(&uri);
        }
        self.release_held();
    }

    fn pull_soon(&mut self, uri: &str) {
        if self.session.pulls_diagnostics() && self.failure.is_none() {
            self.pull_due
                .insert(uri.to_owned(), self.now_ms + PULL_AFTER_MS);
        }
    }

    // Asks about one file at the version it is at, one request a file at a time; a change while it is
    // out asks once more when it is back
    fn pull(&mut self, uri: &str) {
        if !self.session.pulls_diagnostics() || self.failure.is_some() {
            return;
        }
        let Some(version) = self.session.documents().version(uri) else {
            return;
        };
        if !self.pulling.insert(uri.to_owned()) {
            self.pull_again.insert(uri.to_owned());
            return;
        }
        let params = json!({ "textDocument": { "uri": uri } });
        self.ask(
            RequestKind::PullDiagnostics {
                uri: uri.to_owned(),
                version: Some(version),
            },
            "textDocument/diagnostic",
            params,
            Some(uri.to_owned()),
        );
    }

    /// Asks what is wrong with an open file at once, for a server that offers it whether or not it
    /// is one that has to be asked. False when it does not or the file is not open.
    pub fn pull_diagnostics_now(&mut self, path: &str) -> bool {
        let uri = file_uri(path);
        if !self.session.offers("diagnosticProvider") || self.failure.is_some() {
            return false;
        }
        let Some(version) = self.session.documents().version(&uri) else {
            return false;
        };
        self.ask_urgent(
            RequestKind::PullDiagnostics {
                uri: uri.clone(),
                version: Some(version),
            },
            "textDocument/diagnostic",
            json!({ "textDocument": { "uri": uri } }),
        );
        true
    }

    fn ask_urgent(&mut self, kind: RequestKind, method: &str, params: Value) -> RequestId {
        let id = self.allocate();
        self.pending.insert(
            id,
            Pending {
                kind,
                method: method.to_owned(),
                uri: None,
            },
        );
        self.write(JsonRpcMessage::Request {
            id: JsonRpcId::I64(id),
            method: method.to_owned(),
            params: Some(params),
        });
        id
    }

    // -- documents ---------------------------------------------------------------

    /// Tells the server a file is open, with its text as it is in the editor.
    pub fn open(&mut self, path: &str, text: impl Into<String>) {
        let uri = file_uri(path);
        let language = self.session.options().language_id_of(path).to_owned();
        let notification = self
            .session
            .documents_mut()
            .open(&uri, &language, text.into());
        self.notify(notification);
        self.pull_soon(&uri);
    }

    /// The same for a document held as lines.
    pub fn open_lines(&mut self, path: &str, lines: Vec<String>) {
        let uri = file_uri(path);
        let language = self.session.options().language_id_of(path).to_owned();
        let notification = self
            .session
            .documents_mut()
            .open_lines(&uri, &language, lines);
        self.notify(notification);
        self.pull_soon(&uri);
    }

    /// Synchronizes a changed file, a range edit when the server takes them. Nothing for a file not open.
    pub fn change(&mut self, path: &str, text: impl Into<String>, now_ms: u64) {
        self.typing(now_ms);
        let uri = file_uri(path);
        if let Some(notification) = self.session.documents_mut().change(&uri, text.into()) {
            self.notify(notification);
            self.pull_soon(&uri);
        }
    }

    pub fn change_lines(&mut self, path: &str, lines: Vec<String>, now_ms: u64) {
        self.typing(now_ms);
        let uri = file_uri(path);
        if let Some(notification) = self.session.documents_mut().change_lines(&uri, lines) {
            self.notify(notification);
            self.pull_soon(&uri);
        }
    }

    /// How many lines the server's copy of a file has, when it takes edits of single lines.
    pub fn held_lines(&self, path: &str) -> Option<usize> {
        self.session.documents().held_lines(&file_uri(path))
    }

    /// Sends edits of single lines. `false` when they don't fit what the server has, then it needs the whole text.
    pub fn splice_lines(&mut self, path: &str, splices: Vec<LineSplice>, now_ms: u64) -> bool {
        self.typing(now_ms);
        let uri = file_uri(path);
        let Some(notification) = self.session.documents_mut().splice_lines(&uri, splices) else {
            return false;
        };
        self.notify(notification);
        self.pull_soon(&uri);
        true
    }

    /// Tells the server a file was closed, it says nothing more about it.
    pub fn close(&mut self, path: &str) {
        let uri = file_uri(path);
        if let Some(notification) = self.session.documents_mut().close(&uri) {
            self.notify(notification);
            self.session.forget(&uri);
            self.pull_due.remove(&uri);
            self.pull_again.remove(&uri);
            self.semantic.remove(&uri);
        }
    }

    /// Tells the server a file open in it was saved.
    pub fn saved(&mut self, path: &str, text: Option<String>) {
        let uri = file_uri(path);
        if let Some(notification) = self.session.documents().save(&uri, text) {
            self.notify(notification);
        }
    }

    /// Tells the server what changed on the disk in its workspace that is not open in it.
    pub fn files_changed(&mut self, changes: &[(String, crate::lsp_session::FileChange)]) {
        if let Some(notification) = self.session.files_changed(changes) {
            self.notify(notification);
        }
    }

    /// Changes what the server is told to be while it runs.
    pub fn change_settings(&mut self, settings: Option<Value>) {
        let notification = self.session.change_settings(settings);
        self.notify(notification);
    }

    // -- questions ---------------------------------------------------------------

    /// Asks what can be written at a place (line and character from 0), with what is offered made to
    /// replace from `word_start`, the start of the word being typed on that line. The file has to be
    /// up to date in the server first ([`LanguageClient::change`]).
    pub fn complete(
        &mut self,
        path: &str,
        line: u32,
        character: u32,
        word_start: u32,
        trigger: CompletionTrigger,
        now_ms: u64,
    ) -> RequestId {
        // What the editor asks for by itself waits while this is asked
        self.typing(now_ms);
        self.completing += 1;
        self.ask(
            RequestKind::Completion {
                line,
                character,
                word_start,
            },
            "textDocument/completion",
            completion_params(&file_uri(path), line, character, trigger),
            None,
        )
    }

    /// Asks for the documentation of a completion item the server kept for resolving.
    pub fn resolve_completion(&mut self, item: Value) -> RequestId {
        self.ask(
            RequestKind::CompletionResolve,
            "completionItem/resolve",
            item,
            None,
        )
    }

    /// What the name at a place is. `None` when the server does not do it, nothing was asked.
    pub fn hover(&mut self, path: &str, line: u32, character: u32) -> Option<RequestId> {
        self.ask_if(
            "hoverProvider",
            RequestKind::Hover,
            "textDocument/hover",
            position_params(&file_uri(path), line, character),
        )
    }

    pub fn definition(&mut self, path: &str, line: u32, character: u32) -> Option<RequestId> {
        self.ask_if(
            "definitionProvider",
            RequestKind::Definition,
            "textDocument/definition",
            position_params(&file_uri(path), line, character),
        )
    }

    pub fn declaration(&mut self, path: &str, line: u32, character: u32) -> Option<RequestId> {
        self.ask_if(
            "declarationProvider",
            RequestKind::Declaration,
            "textDocument/declaration",
            position_params(&file_uri(path), line, character),
        )
    }

    pub fn type_definition(&mut self, path: &str, line: u32, character: u32) -> Option<RequestId> {
        self.ask_if(
            "typeDefinitionProvider",
            RequestKind::TypeDefinition,
            "textDocument/typeDefinition",
            position_params(&file_uri(path), line, character),
        )
    }

    pub fn implementation(&mut self, path: &str, line: u32, character: u32) -> Option<RequestId> {
        self.ask_if(
            "implementationProvider",
            RequestKind::Implementation,
            "textDocument/implementation",
            position_params(&file_uri(path), line, character),
        )
    }

    /// Everywhere the name at a place is used.
    pub fn references(
        &mut self,
        path: &str,
        line: u32,
        character: u32,
        include_declaration: bool,
    ) -> Option<RequestId> {
        self.ask_if(
            "referencesProvider",
            RequestKind::References,
            "textDocument/references",
            references_params(&file_uri(path), line, character, include_declaration),
        )
    }

    pub fn signature_help(&mut self, path: &str, line: u32, character: u32) -> Option<RequestId> {
        self.signature_help_at(path, line, character, 0)
    }

    /// Signature help, with the argument to say is the current one when the server says none (the
    /// number of commas the caller counted before the position).
    pub fn signature_help_at(
        &mut self,
        path: &str,
        line: u32,
        character: u32,
        fallback_argument: i32,
    ) -> Option<RequestId> {
        self.ask_if(
            "signatureHelpProvider",
            RequestKind::SignatureHelp { fallback_argument },
            "textDocument/signatureHelp",
            position_params(&file_uri(path), line, character),
        )
    }

    /// What a file declares, asked once typing has stopped.
    pub fn document_symbols(&mut self, path: &str) -> Option<RequestId> {
        let uri = file_uri(path);
        self.offers("documentSymbolProvider").then(|| {
            self.ask(
                RequestKind::DocumentSymbols,
                "textDocument/documentSymbol",
                json!({ "textDocument": { "uri": uri } }),
                Some(uri.clone()),
            )
        })
    }

    // -- navigation, structure and decoration -------------------------------------

    /// Declarations in the whole workspace whose name matches the query, at most `limit` of them.
    pub fn workspace_symbols(&mut self, query: &str, limit: usize) -> Option<RequestId> {
        self.ask_if(
            "workspaceSymbolProvider",
            RequestKind::WorkspaceSymbols { limit },
            "workspace/symbol",
            workspace_symbol_params(query),
        )
    }

    /// Where a workspace symbol that came without a range is, for a server that resolves them.
    pub fn resolve_workspace_symbol(&mut self, symbol: &WorkspaceSymbol) -> Option<RequestId> {
        self.session
            .capabilities()
            .resolves_workspace_symbol()
            .then(|| {
                self.ask(
                    RequestKind::ResolveWorkspaceSymbol,
                    "workspaceSymbol/resolve",
                    symbol.raw.clone(),
                    None,
                )
            })
    }

    /// The folds of a file, asked once typing has stopped. A server with no folding of its own that
    /// says the symbols of a file gives them from those.
    pub fn folding_ranges(&mut self, path: &str, line_count: u32) -> Option<RequestId> {
        let uri = file_uri(path);
        let params = json!({ "textDocument": { "uri": uri } });
        if self.offers("foldingRangeProvider") {
            Some(self.ask(
                RequestKind::FoldingRanges { line_count },
                "textDocument/foldingRange",
                params,
                Some(uri),
            ))
        } else if self.offers("documentSymbolProvider") {
            Some(self.ask(
                RequestKind::FoldingFromSymbols {
                    path: path.to_owned(),
                    line_count,
                },
                "textDocument/documentSymbol",
                params,
                Some(uri),
            ))
        } else {
            None
        }
    }

    /// The code lenses of a file, asked once typing has stopped.
    pub fn code_lenses(&mut self, path: &str) -> Option<RequestId> {
        let uri = file_uri(path);
        self.offers("codeLensProvider").then(|| {
            self.ask(
                RequestKind::CodeLenses,
                "textDocument/codeLens",
                json!({ "textDocument": { "uri": uri } }),
                Some(uri.clone()),
            )
        })
    }

    /// What a code lens says, for a server that leaves it to be resolved.
    pub fn resolve_code_lens(&mut self, lens: &CodeLens) -> Option<RequestId> {
        self.session.capabilities().resolves_code_lens().then(|| {
            self.ask(
                RequestKind::ResolveCodeLens,
                "codeLens/resolve",
                lens.raw.clone(),
                None,
            )
        })
    }

    /// The inlay hints of the lines `from_line` to `to_line`.
    pub fn inlay_hints(&mut self, path: &str, from_line: u32, to_line: u32) -> Option<RequestId> {
        let uri = file_uri(path);
        self.offers("inlayHintProvider").then(|| {
            self.ask(
                RequestKind::InlayHints,
                "textDocument/inlayHint",
                inlay_hint_params(&uri, from_line, to_line),
                Some(uri.clone()),
            )
        })
    }

    /// The items a call hierarchy starts from at a position.
    pub fn prepare_call_hierarchy(
        &mut self,
        path: &str,
        line: u32,
        character: u32,
    ) -> Option<RequestId> {
        self.ask_if(
            "callHierarchyProvider",
            RequestKind::Hierarchy,
            "textDocument/prepareCallHierarchy",
            position_params(&file_uri(path), line, character),
        )
    }

    /// What calls an item.
    pub fn incoming_calls(&mut self, item: &HierarchyItem) -> Option<RequestId> {
        self.ask_if(
            "callHierarchyProvider",
            RequestKind::Calls {
                end: "from",
                sites_in: None,
            },
            "callHierarchy/incomingCalls",
            hierarchy_params(item),
        )
    }

    /// What an item calls, the places of the calls in the item's own file.
    pub fn outgoing_calls(&mut self, item: &HierarchyItem) -> Option<RequestId> {
        self.ask_if(
            "callHierarchyProvider",
            RequestKind::Calls {
                end: "to",
                sites_in: Some(item.declared.path.clone()),
            },
            "callHierarchy/outgoingCalls",
            hierarchy_params(item),
        )
    }

    /// The items a type hierarchy starts from at a position.
    pub fn prepare_type_hierarchy(
        &mut self,
        path: &str,
        line: u32,
        character: u32,
    ) -> Option<RequestId> {
        self.ask_if(
            "typeHierarchyProvider",
            RequestKind::Hierarchy,
            "textDocument/prepareTypeHierarchy",
            position_params(&file_uri(path), line, character),
        )
    }

    pub fn supertypes(&mut self, item: &HierarchyItem) -> Option<RequestId> {
        self.ask_if(
            "typeHierarchyProvider",
            RequestKind::Hierarchy,
            "typeHierarchy/supertypes",
            hierarchy_params(item),
        )
    }

    pub fn subtypes(&mut self, item: &HierarchyItem) -> Option<RequestId> {
        self.ask_if(
            "typeHierarchyProvider",
            RequestKind::Hierarchy,
            "typeHierarchy/subtypes",
            hierarchy_params(item),
        )
    }

    /// Where the name at a position is read and written in the file.
    pub fn document_highlights(
        &mut self,
        path: &str,
        line: u32,
        character: u32,
    ) -> Option<RequestId> {
        let uri = file_uri(path);
        self.offers("documentHighlightProvider").then(|| {
            self.ask(
                RequestKind::Highlights,
                "textDocument/documentHighlight",
                position_params(&uri, line, character),
                Some(uri.clone()),
            )
        })
    }

    /// The ranges around a position, to grow a selection by.
    pub fn selection_ranges(&mut self, path: &str, line: u32, character: u32) -> Option<RequestId> {
        self.ask_if(
            "selectionRangeProvider",
            RequestKind::SelectionRanges,
            "textDocument/selectionRange",
            selection_range_params(&file_uri(path), line, character),
        )
    }

    /// Whether the server formats as this character is typed.
    pub fn triggers_formatting(&self, character: char) -> bool {
        self.session.capabilities().triggers_formatting(character)
    }

    /// The edits formatting as a character is typed asks for.
    pub fn format_on_type(
        &mut self,
        path: &str,
        line: u32,
        character: u32,
        typed: char,
        tab_size: u32,
        insert_spaces: bool,
    ) -> Option<RequestId> {
        if !self.triggers_formatting(typed) {
            return None;
        }
        Some(self.ask(
            RequestKind::OnTypeFormatting,
            "textDocument/onTypeFormatting",
            on_type_formatting_params(
                &file_uri(path),
                line,
                character,
                typed,
                tab_size,
                insert_spaces,
            ),
            None,
        ))
    }

    /// The semantic tokens of a file, asked once typing has stopped: what changed since the last
    /// answer when the server does that and one is kept, the whole file, or its `line_count` lines
    /// for a server that only answers a range. `None` for a server with no semantic tokens.
    pub fn semantic_tokens(&mut self, path: &str, line_count: u32) -> Option<RequestId> {
        let provider = self.session.capabilities().semantic_provider()?;
        let uri = file_uri(path);
        let (kind, method, params) = if provider.full {
            let previous = provider
                .delta
                .then(|| {
                    self.semantic
                        .get(&uri)
                        .and_then(|kept| kept.result_id.clone())
                })
                .flatten();
            match previous {
                Some(previous) => (
                    RequestKind::SemanticDelta { uri: uri.clone() },
                    "textDocument/semanticTokens/full/delta",
                    delta_params(&uri, &previous),
                ),
                None => (
                    RequestKind::SemanticFull { uri: uri.clone() },
                    "textDocument/semanticTokens/full",
                    full_params(&uri),
                ),
            }
        } else if provider.range {
            (
                RequestKind::SemanticRange,
                "textDocument/semanticTokens/range",
                range_params(&uri, line_count),
            )
        } else {
            return None;
        };
        Some(self.ask(kind, method, params, Some(uri)))
    }

    /// Forgets what was kept of a file's semantic tokens (a file closed).
    pub fn forget_semantic_tokens(&mut self, path: &str) {
        self.semantic.remove(&file_uri(path));
    }

    /// Whether a rename can be asked about before it is made.
    pub fn prepares_rename(&self) -> bool {
        self.session.capabilities().prepares_rename()
    }

    pub fn prepare_rename(&mut self, path: &str, line: u32, character: u32) -> Option<RequestId> {
        self.prepares_rename().then(|| {
            self.ask(
                RequestKind::PrepareRename,
                "textDocument/prepareRename",
                position_params(&file_uri(path), line, character),
                None,
            )
        })
    }

    /// Every place a name is used made the new name.
    pub fn rename(
        &mut self,
        path: &str,
        line: u32,
        character: u32,
        new_name: &str,
    ) -> Option<RequestId> {
        self.ask_if(
            "renameProvider",
            RequestKind::Rename,
            "textDocument/rename",
            rename_params(&file_uri(path), line, character, new_name),
        )
    }

    /// Asks what the new names of files and folders change elsewhere, before the server hears of them as gone and made. Each
    /// has its old path, its new one and whether it is a folder. `None` when the server wants to know of none of them.
    pub fn rename_files(&mut self, files: &[(String, String, bool)]) -> Option<RequestId> {
        let capabilities = self.session.capabilities();
        let files: Vec<Value> = files
            .iter()
            .filter(|(from, _, is_folder)| capabilities.asks_about_renamed(from, *is_folder))
            .map(|(from, to, _)| json!({ "oldUri": file_uri(from), "newUri": file_uri(to) }))
            .collect();
        (!files.is_empty())
            .then(|| self.ask(RequestKind::Rename, "workspace/willRenameFiles", json!({ "files": files }), None))
    }

    /// The edits that format a whole file the server's way.
    pub fn format(&mut self, path: &str, tab_size: u32, insert_spaces: bool) -> Option<RequestId> {
        self.ask_if(
            "documentFormattingProvider",
            RequestKind::Formatting,
            "textDocument/formatting",
            formatting_params(&file_uri(path), tab_size, insert_spaces),
        )
    }

    pub fn format_range(
        &mut self,
        path: &str,
        range: LspRange,
        tab_size: u32,
        insert_spaces: bool,
    ) -> Option<RequestId> {
        self.ask_if(
            "documentRangeFormattingProvider",
            RequestKind::RangeFormatting,
            "textDocument/rangeFormatting",
            range_formatting_params(&file_uri(path), range, tab_size, insert_spaces),
        )
    }

    /// The fixes and refactorings offered for a range, with what the server said is wrong there.
    pub fn code_actions(
        &mut self,
        path: &str,
        range: LspRange,
        only: Option<&str>,
    ) -> Option<RequestId> {
        let offers = match only {
            Some(kind) => self.session.capabilities().offers_action_kind(kind),
            None => self.offers("codeActionProvider"),
        };
        if !offers {
            return None;
        }
        let uri = file_uri(path);
        let params = code_action_params(&uri, range, self.session.raw_diagnostics(&uri), only);
        Some(self.ask(
            RequestKind::CodeActions {
                only: only.map(str::to_owned),
            },
            "textDocument/codeAction",
            params,
            None,
        ))
    }

    /// Asks for the edit of an action the server kept for resolving.
    pub fn resolve_code_action(&mut self, item: Value) -> RequestId {
        self.ask(
            RequestKind::CodeActionResolve,
            "codeAction/resolve",
            item,
            None,
        )
    }

    /// Runs a command of the server's (a fix's), which may ask for edits back ([`LanguageSession::take_edit_request`]).
    pub fn execute_command(&mut self, command: &Value) -> Option<RequestId> {
        let params = execute_command_params(command)?;
        Some(self.ask(
            RequestKind::ExecuteCommand,
            "workspace/executeCommand",
            params,
            None,
        ))
    }

    /// Asks the server for something of its own that the protocol does not name (an extension such
    /// as `hidl/layoutTree`), once it is ready and behind everything sent before it, so the server
    /// has the text the host has when it reads it. Its answer is [`Answer::Custom`], an error it
    /// answers with [`Answer::Failed`]. `None` for a method the client keeps for itself: the
    /// lifecycle (`initialize`, `shutdown`, ...), cancellation and document sync (`textDocument/did*`).
    pub fn custom_request(&mut self, method: &str, params: Value) -> Option<RequestId> {
        let method = method.trim();
        if is_reserved_method(method) {
            return None;
        }
        Some(self.ask(
            RequestKind::Custom {
                method: method.to_owned(),
            },
            method,
            params,
            None,
        ))
    }

    /// Tells the server something of its own that wants no answer. False for a method the client
    /// keeps for itself ([`LanguageClient::custom_request`]) or a server that has stopped.
    pub fn custom_notification(&mut self, method: &str, params: Value) -> bool {
        let method = method.trim();
        if is_reserved_method(method)
            || matches!(
                self.state,
                ClientState::Stopped | ClientState::Failed | ClientState::ShuttingDown
            )
        {
            return false;
        }
        self.write(JsonRpcMessage::Notification {
            method: method.to_owned(),
            params: Some(params),
        });
        true
    }

    // -- cancellation and shutdown ---------------------------------------------

    /// Cancels a request. A request not sent yet is simply dropped, one that was sent is told to the
    /// server (`$/cancelRequest`) and its late answer let go. Its reply is [`Answer::Cancelled`].
    pub fn cancel(&mut self, id: RequestId) -> bool {
        let Some(pending) = self.pending.remove(&id) else {
            return false;
        };
        if matches!(pending.kind, RequestKind::Completion { .. }) {
            self.completing = self.completing.saturating_sub(1);
        }
        let was_held = self.held.iter().any(|(held, _)| *held == id);
        self.held.retain(|(held, _)| *held != id);
        let before = self.waiting.len();
        self.waiting.retain(|message| !matches!(message, JsonRpcMessage::Request { id: JsonRpcId::I64(waiting), .. } if *waiting == id));
        if !was_held && self.waiting.len() == before && self.state != ClientState::Created {
            self.outbox.push_back(JsonRpcMessage::Notification {
                method: "$/cancelRequest".to_owned(),
                params: Some(json!({ "id": id })),
            });
        }
        if let RequestKind::PullDiagnostics { uri, .. } = &pending.kind {
            self.pulling.remove(uri);
        }
        self.replies.push(Reply {
            id,
            answer: Answer::Cancelled,
        });
        true
    }

    /// Asks the server to shut down; `exit` follows its answer.
    pub fn shutdown(&mut self) -> Option<RequestId> {
        if !matches!(self.state, ClientState::Ready | ClientState::Initializing) {
            return None;
        }
        self.pull_due.clear();
        self.held.clear();
        // Do not send deferred editor requests during teardown. Initialize must precede shutdown.
        self.waiting.clear();
        self.early.clear();
        let id = self.allocate();
        self.pending.insert(
            id,
            Pending {
                kind: RequestKind::Shutdown,
                method: "shutdown".into(),
                uri: None,
            },
        );
        self.write(JsonRpcMessage::Request {
            id: JsonRpcId::I64(id),
            method: "shutdown".into(),
            params: None,
        });
        self.state = ClientState::ShuttingDown;
        Some(id)
    }

    /// The connection ended, by the server stopping or the host closing it. The first reason is kept,
    /// everything still asked is answered as failed.
    pub fn closed(&mut self, reason: Option<&str>) {
        if matches!(self.state, ClientState::Stopped | ClientState::Failed) {
            return;
        }
        if self.state == ClientState::ShuttingDown {
            self.state = ClientState::Stopped;
        } else {
            self.fail(reason.unwrap_or("the server closed the connection"));
        }
        self.finish_pending("the language server exited");
    }

    fn fail(&mut self, why: &str) {
        if self.failure.is_none() {
            self.failure = Some(why.to_owned());
        }
        self.state = ClientState::Failed;
        self.waiting.clear();
        self.early.clear();
        self.held.clear();
        self.pull_due.clear();
        self.session.abandon_waiting();
        let why = self.failure.clone().unwrap_or_default();
        self.finish_pending(&why);
    }

    fn finish_pending(&mut self, why: &str) {
        let ids: Vec<RequestId> = self.pending.keys().copied().collect();
        for id in ids {
            self.pending.remove(&id);
            self.replies.push(Reply {
                id,
                answer: Answer::Failed(RequestError::Stopped(why.to_owned())),
            });
        }
        self.completing = 0;
    }

    // -- what comes in -----------------------------------------------------------

    /// Takes in a message from the server, its answers into [`LanguageClient::take_replies`], what it
    /// asked of the client answered or left for the host (questions, edits).
    pub fn receive(&mut self, message: JsonRpcMessage) {
        match message {
            JsonRpcMessage::Notification { method, params } => {
                self.session.handle_notification(&method, params.as_ref());
            }
            JsonRpcMessage::Request { id, method, params } => {
                match self.session.handle_request(&method, params.as_ref()) {
                    RequestOutcome::Reply(result) => self.respond(id, result),
                    RequestOutcome::Deferred(token) => {
                        self.deferred.insert(token, id);
                    }
                }
            }
            JsonRpcMessage::Response { id, result, error } => {
                if let JsonRpcId::I64(id) = id {
                    self.answered(id, result, error);
                }
            }
        }
    }

    fn respond(&mut self, id: JsonRpcId, result: Option<Value>) {
        self.outbox.push_back(JsonRpcMessage::Response {
            id,
            result: Some(result.unwrap_or(Value::Null)),
            error: None,
        });
    }

    /// Answers a question a server asked ([`LanguageSession::take_question`]) with one of its actions by title.
    pub fn answer_question(&mut self, token: u64, action: Option<&str>) {
        if let (Some(result), Some(id)) = (
            self.session.answer_question(token, action),
            self.deferred.remove(&token),
        ) {
            self.respond(id, Some(result));
        }
    }

    /// Answers a request for edits ([`LanguageSession::take_edit_request`]) with whether they were made.
    pub fn answer_edit(&mut self, token: u64, applied: bool, failure: Option<&str>) {
        if let (Some(result), Some(id)) = (
            self.session.answer_edit(token, applied, failure),
            self.deferred.remove(&token),
        ) {
            self.respond(id, Some(result));
        }
    }

    /// What the server said changed and wants asked for again.
    pub fn take_refresh(&mut self) -> Option<Refresh> {
        let refresh = self.session.take_refresh();
        // A server that says what it knows changed has everything open asked again the same way
        if refresh == Some(Refresh::Diagnostics) {
            let uris: Vec<String> = self
                .session
                .documents()
                .open_uris()
                .map(str::to_owned)
                .collect();
            for uri in uris {
                self.pull_soon(&uri);
            }
        }
        refresh
    }

    fn answered(&mut self, id: RequestId, result: Option<Value>, error: Option<RemoteError>) {
        // A request cancelled, or superseded, answers late and is let go
        let Some(pending) = self.pending.remove(&id) else {
            return;
        };
        if matches!(pending.kind, RequestKind::Completion { .. }) {
            self.completing = self.completing.saturating_sub(1);
            self.busy_at = Some(self.now_ms);
        }
        let answer = match (&pending.kind, error) {
            (RequestKind::Initialize, Some(error)) => {
                self.fail(&format!("initialization failed: {}", error.message));
                return;
            }
            (RequestKind::Initialize, None) => {
                self.initialized(result.as_ref());
                Answer::Initialized
            }
            (RequestKind::Shutdown, _) => {
                self.outbox.push_back(JsonRpcMessage::Notification {
                    method: "exit".into(),
                    params: None,
                });
                self.state = ClientState::Stopped;
                self.session.abandon_waiting();
                self.deferred.clear();
                self.finish_pending("the language server exited");
                Answer::ShutDown
            }
            (kind, Some(error)) if kind.propagates_errors() => {
                Answer::Failed(RequestError::Remote(error))
            }
            (kind, Some(_)) => {
                if let RequestKind::PullDiagnostics { uri, .. } = kind {
                    self.pulled(uri);
                }
                empty_answer(kind)
            }
            (kind, None) => {
                let value = result.unwrap_or(Value::Null);
                if let RequestKind::PullDiagnostics { uri, version } = kind {
                    self.pull_report(uri, *version, &value);
                    self.pulled(uri);
                    Answer::Done
                } else {
                    self.answer_for(kind, &value)
                }
            }
        };
        self.replies.push(Reply { id, answer });
    }

    fn pulled(&mut self, uri: &str) {
        self.pulling.remove(uri);
        if self.pull_again.remove(uri) {
            self.pull_soon(uri);
        }
    }

    // A full report goes the way a server's own word does, with the version it was asked about so an
    // answer about older text is let go. "unchanged" only comes to a client that sent a previous result id
    fn pull_report(&mut self, uri: &str, version: Option<i32>, report: &Value) {
        if report.get("kind").and_then(Value::as_str) != Some("full") {
            return;
        }
        let items = report.get("items").cloned().unwrap_or_else(|| json!([]));
        self.session
            .publish(&json!({ "uri": uri, "version": version, "diagnostics": items }));
    }

    fn initialized(&mut self, result: Option<&Value>) {
        for notification in self.session.initialized(result) {
            self.outbox.push_back(JsonRpcMessage::Notification {
                method: notification.0,
                params: Some(notification.1),
            });
        }
        // What waited goes out first, in order, and only then is it ready
        let closing = self.state == ClientState::ShuttingDown;
        if !closing {
            self.state = ClientState::Ready;
        }
        self.refuse_early();
        for message in std::mem::take(&mut self.waiting) {
            self.outbox.push_back(message);
        }
        if closing {
            return;
        }
        for uri in self
            .session
            .documents()
            .open_uris()
            .map(str::to_owned)
            .collect::<Vec<_>>()
        {
            self.pull_soon(&uri);
        }
    }

    // The spans of a semantic tokens answer, kept to ask for what changed against next time
    fn semantic_answer(&mut self, uri: &str, value: &Value) -> Option<Vec<SemanticSpan>> {
        let legend = self.session.capabilities().semantic_provider()?.legend;
        let Some(update) = parse_update(value) else {
            self.semantic.remove(&uri.to_owned());
            return None;
        };
        let key = uri.to_owned();
        if !self.semantic.contains_key(&key) {
            self.semantic
                .insert(key.clone(), SemanticTokensState::default());
        }
        let state = self.semantic.get_mut(&key)?;
        let fits = match update {
            SemanticUpdate::Full(tokens) => state.update(SemanticUpdate::Full(tokens)).is_some(),
            delta => state.update(delta).is_some(),
        };
        if !fits {
            self.semantic.remove(&key);
            return None;
        }
        let spans = decode(&self.semantic.get(&key)?.data, &legend);
        Some(spans)
    }

    fn answer_for(&mut self, kind: &RequestKind, value: &Value) -> Answer {
        match kind {
            RequestKind::Completion {
                line,
                character,
                word_start,
            } => {
                let resolves = self.session.capabilities().resolves_completion();
                Answer::Completions(parse_completions(
                    value,
                    *line,
                    *character,
                    *word_start,
                    resolves,
                ))
            }
            RequestKind::CompletionResolve => {
                Answer::CompletionResolved(parse_completion_resolution(value))
            }
            RequestKind::Hover => Answer::Hover(parse_hover(value)),
            RequestKind::Definition
            | RequestKind::Declaration
            | RequestKind::TypeDefinition
            | RequestKind::Implementation => {
                Answer::Places(parse_places(value, true))
            }
            RequestKind::References => Answer::Places(parse_places(value, false)),
            RequestKind::SignatureHelp { fallback_argument } => {
                Answer::Signature(parse_signature_help(value, *fallback_argument))
            }
            RequestKind::DocumentSymbols => {
                Answer::Symbols(parse_symbols(value).unwrap_or_default())
            }
            RequestKind::WorkspaceSymbols { limit } => {
                Answer::WorkspaceSymbols(parse_workspace_symbols(value, *limit))
            }
            RequestKind::ResolveWorkspaceSymbol => {
                Answer::ResolvedSymbol(parse_resolved_symbol(value))
            }
            RequestKind::FoldingRanges { line_count } => {
                Answer::Folding(parse_folding_ranges(value, *line_count))
            }
            RequestKind::FoldingFromSymbols { path, line_count } => {
                Answer::Folding(folding_from_symbols(value, path, *line_count))
            }
            RequestKind::CodeLenses => Answer::CodeLenses(parse_code_lenses(value)),
            RequestKind::ResolveCodeLens => Answer::LensTitle(parse_lens_title(value)),
            RequestKind::InlayHints => Answer::InlayHints(parse_inlay_hints(value)),
            RequestKind::Hierarchy => Answer::Hierarchy(parse_hierarchy_items(value)),
            RequestKind::Calls { end, sites_in } => {
                Answer::Calls(parse_calls(value, end, sites_in.as_deref()))
            }
            RequestKind::Highlights => Answer::Highlights(parse_highlights(value)),
            RequestKind::SelectionRanges => Answer::Selection(parse_selection_ranges(value)),
            RequestKind::OnTypeFormatting => Answer::Edits(parse_text_edits(value)),
            RequestKind::SemanticFull { uri } | RequestKind::SemanticDelta { uri } => {
                Answer::Semantic(self.semantic_answer(uri, value))
            }
            RequestKind::SemanticRange => {
                let legend = self
                    .session
                    .capabilities()
                    .semantic_provider()
                    .map(|provider| provider.legend);
                Answer::Semantic(
                    legend
                        .zip(parse_tokens(value))
                        .map(|(legend, tokens)| decode(&tokens.data, &legend)),
                )
            }
            RequestKind::PrepareRename => Answer::PrepareRename(parse_prepare_rename(value)),
            RequestKind::Rename => {
                Answer::Rename(value.is_object().then(|| parse_workspace_edit(value)))
            }
            RequestKind::Formatting | RequestKind::RangeFormatting => {
                Answer::Edits(parse_text_edits(value))
            }
            RequestKind::CodeActions { only } => {
                let resolves = self.session.capabilities().resolves_code_actions();
                Answer::Actions(parse_code_actions(value, only.as_deref(), resolves))
            }
            RequestKind::CodeActionResolve => Answer::ActionResolved(
                parse_code_action(value)
                    .filter(|action| !action.edit.is_empty() || action.command.is_some()),
            ),
            RequestKind::ExecuteCommand => Answer::Done,
            RequestKind::Custom { .. } => Answer::Custom(value.clone()),
            RequestKind::Initialize
            | RequestKind::Shutdown
            | RequestKind::PullDiagnostics { .. } => Answer::Done,
        }
    }
}

// Methods the client owns: a host sending them would break the life of the server or its documents
fn is_reserved_method(method: &str) -> bool {
    method.is_empty()
        || method.starts_with("textDocument/did")
        || method.starts_with("workspace/did")
        || matches!(
            method,
            "initialize" | "initialized" | "shutdown" | "exit" | "$/cancelRequest"
        )
}

// What each kind of request answers with when the server could not say
fn empty_answer(kind: &RequestKind) -> Answer {
    match kind {
        RequestKind::Initialize => Answer::Initialized,
        RequestKind::Shutdown => Answer::ShutDown,
        RequestKind::Completion { .. } => Answer::Completions(None),
        RequestKind::CompletionResolve => Answer::CompletionResolved(None),
        RequestKind::Hover => Answer::Hover(None),
        RequestKind::Definition
        | RequestKind::Declaration
        | RequestKind::TypeDefinition
        | RequestKind::Implementation
        | RequestKind::References => Answer::Places(Vec::new()),
        RequestKind::SignatureHelp { .. } => Answer::Signature(None),
        RequestKind::DocumentSymbols => Answer::Symbols(Vec::new()),
        RequestKind::WorkspaceSymbols { .. } => Answer::WorkspaceSymbols(Vec::new()),
        RequestKind::ResolveWorkspaceSymbol => Answer::ResolvedSymbol(None),
        RequestKind::FoldingRanges { .. } | RequestKind::FoldingFromSymbols { .. } => {
            Answer::Folding(None)
        }
        RequestKind::CodeLenses => Answer::CodeLenses(Vec::new()),
        RequestKind::ResolveCodeLens => Answer::LensTitle(None),
        RequestKind::InlayHints => Answer::InlayHints(Vec::new()),
        RequestKind::Hierarchy => Answer::Hierarchy(Vec::new()),
        RequestKind::Calls { .. } => Answer::Calls(Vec::new()),
        RequestKind::Highlights => Answer::Highlights(Vec::new()),
        RequestKind::SelectionRanges => Answer::Selection(Vec::new()),
        RequestKind::OnTypeFormatting => Answer::Edits(None),
        RequestKind::SemanticFull { .. }
        | RequestKind::SemanticDelta { .. }
        | RequestKind::SemanticRange => Answer::Semantic(None),
        RequestKind::PrepareRename => Answer::PrepareRename(None),
        RequestKind::Rename => Answer::Rename(None),
        RequestKind::Formatting | RequestKind::RangeFormatting => Answer::Edits(None),
        RequestKind::CodeActions { .. } => Answer::Actions(Vec::new()),
        RequestKind::CodeActionResolve => Answer::ActionResolved(None),
        RequestKind::Custom { .. } => Answer::Custom(Value::Null),
        RequestKind::ExecuteCommand | RequestKind::PullDiagnostics { .. } => Answer::Done,
    }
}
