//! What the UI service needs of a language server and of a debug adapter, as two small traits, and
//! the ways to have them: the portable sans-IO clients of `horizon-tooling` (a browser host feeds
//! them from a socket or a worker) and, on native targets, the process-owning ones.
//!
//! Nothing here blocks. A request is a [`Ticket`], what came back is taken with `poll`.

use serde_json::Value;

use horizon_tooling::{
    Answer, AttachOptions, ClientState, CodeLens, CompletionTrigger, DapMessage, DebugAnswer,
    DebugBreakpoint, DebugClient, DebugDataBreakpointInfo, DebugEvent, DebugGotoTargets,
    DebugInstruction, DebugModule, DebugReverseRequest, DebugState, EditRequest,
    FileBreakpointStatus, FileChange, JsonRpcMessage, LanguageClient, LaunchOptions, LspRange,
    PositionEncodingKind, PublishedDiagnostics, Question, Refresh, Said,
};
/// What a request is known by until it is answered.
pub type Ticket = i64;

/// A way to move protocol messages to and from a server or an adapter that the host supplies and
/// this crate does not start: a WebSocket, a web worker's port, a pipe the host owns. It is what makes
/// the portable clients usable in a browser. Nothing in it blocks: `receive` gives what has arrived and
/// `None` for nothing, and `send` hands a message over, `false` when the link is gone.
pub trait MessageLink<M> {
    /// Hands a message to the other end. False when it cannot be sent any more.
    fn send(&mut self, message: M) -> bool;
    /// The next message that arrived, `None` when none has.
    fn receive(&mut self) -> Option<M>;
    /// Whether the other end is gone. Messages that arrived before are still taken first.
    fn is_closed(&self) -> bool {
        false
    }
}

struct Link<M>(Box<dyn MessageLink<M>>);

impl<M> std::fmt::Debug for Link<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Link")
    }
}

/// A place in a file, a line and a column counted the way the server counts them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    pub path: String,
    pub line: u32,
    pub character: u32,
}

impl Site {
    pub fn new(path: impl Into<String>, line: u32, character: u32) -> Self {
        Self {
            path: path.into(),
            line,
            character,
        }
    }
}

/// What the UI service asks a language server.
#[derive(Debug, Clone)]
pub enum LanguageAsk {
    Complete {
        at: Site,
        word_start: u32,
        trigger: CompletionTrigger,
    },
    Hover(Site),
    SignatureHelp {
        at: Site,
        fallback_argument: i32,
    },
    Definition(Site),
    TypeDefinition(Site),
    Implementation(Site),
    References {
        at: Site,
        include_declaration: bool,
    },
    DocumentHighlights(Site),
    DocumentSymbols {
        path: String,
    },
    WorkspaceSymbols {
        query: String,
        limit: usize,
    },
    FoldingRanges {
        path: String,
        line_count: u32,
    },
    CodeLenses {
        path: String,
    },
    InlayHints {
        path: String,
        from_line: u32,
        to_line: u32,
    },
    SemanticTokens {
        path: String,
        line_count: u32,
    },
    CodeActions {
        path: String,
        range: LspRange,
        only: Option<String>,
    },
    PrepareRename(Site),
    Rename {
        at: Site,
        new_name: String,
    },
    Format {
        path: String,
        tab_size: u32,
        insert_spaces: bool,
    },
    FormatRange {
        path: String,
        range: LspRange,
        tab_size: u32,
        insert_spaces: bool,
    },
    PrepareCallHierarchy(Site),
    /// A command of the server's, with its arguments, as the server gave it.
    ExecuteCommand(Value),
    /// A lens the server left without a title.
    ResolveCodeLens(CodeLens),
}

/// A language server as the UI service sees it.
pub trait LanguageBackend {
    /// For hosts that supply protocol messages themselves (including a web worker).
    /// Process-backed transports exclusively own their reader and writer.
    fn protocol_client(&mut self) -> Option<&mut LanguageClient> {
        None
    }
    fn is_ready(&self) -> bool;
    /// Why it is not running any more, `None` while it is.
    fn failure(&self) -> Option<String>;
    fn position_encoding(&self) -> PositionEncodingKind;
    fn offers(&self, provider: &str) -> bool;
    fn triggers_completion(&self, character: char) -> bool;
    fn open(&mut self, path: &str, lines: Vec<String>);
    fn change(&mut self, path: &str, lines: Vec<String>, now_ms: u64);
    fn close(&mut self, path: &str);
    fn saved(&mut self, path: &str);
    /// The version of a file's text the server was last told of.
    fn document_version(&self, path: &str) -> Option<i32>;
    /// Asks, `None` when the server does not do it. Answered through [`LanguageBackend::poll`].
    fn ask(&mut self, ask: LanguageAsk, now_ms: u64) -> Option<Ticket>;
    /// Cancels a request, its answer is then `Answer::Cancelled` or not at all.
    fn cancel(&mut self, ticket: Ticket) -> bool;
    /// Moves time on and takes what was answered.
    fn poll(&mut self, now_ms: u64) -> Vec<(Ticket, Answer)>;
    fn take_diagnostics(&mut self) -> Option<PublishedDiagnostics>;
    fn take_said(&mut self) -> Option<Said>;
    fn take_question(&mut self) -> Option<Question>;
    fn take_edit_request(&mut self) -> Option<EditRequest>;
    fn take_refresh(&mut self) -> Option<Refresh>;
    fn answer_question(&mut self, token: u64, action: Option<&str>);
    fn answer_edit(&mut self, token: u64, applied: bool, failure: Option<&str>);
    /// Asks the server to shut down. What was asked and not answered is let go.
    fn shutdown(&mut self);
    /// Tells the server what changed on the disk. Only what the server registered to be told of, and not
    /// what is open in it, is sent. Nothing is sent unless the host calls this.
    fn files_changed(&mut self, _changes: &[(String, FileChange)]) {}
}

// The one list of what is asked of either kind of server, by the name of the call it comes to.
// `$wrap` makes what the call gave into an `Option<Ticket>`.
macro_rules! dispatch_language {
    ($target:expr, $ask:expr, $wrap:expr) => {{
        let target = $target;
        match $ask {
            LanguageAsk::Hover(at) => $wrap(target.hover(&at.path, at.line, at.character)),
            LanguageAsk::SignatureHelp {
                at,
                fallback_argument,
            } => {
                $wrap(target.signature_help_at(&at.path, at.line, at.character, fallback_argument))
            }
            LanguageAsk::Definition(at) => {
                $wrap(target.definition(&at.path, at.line, at.character))
            }
            LanguageAsk::TypeDefinition(at) => {
                $wrap(target.type_definition(&at.path, at.line, at.character))
            }
            LanguageAsk::Implementation(at) => {
                $wrap(target.implementation(&at.path, at.line, at.character))
            }
            LanguageAsk::References {
                at,
                include_declaration,
            } => $wrap(target.references(&at.path, at.line, at.character, include_declaration)),
            LanguageAsk::DocumentHighlights(at) => {
                $wrap(target.document_highlights(&at.path, at.line, at.character))
            }
            LanguageAsk::DocumentSymbols { path } => $wrap(target.document_symbols(&path)),
            LanguageAsk::WorkspaceSymbols { query, limit } => {
                $wrap(target.workspace_symbols(&query, limit))
            }
            LanguageAsk::FoldingRanges { path, line_count } => {
                $wrap(target.folding_ranges(&path, line_count))
            }
            LanguageAsk::CodeLenses { path } => $wrap(target.code_lenses(&path)),
            LanguageAsk::InlayHints {
                path,
                from_line,
                to_line,
            } => $wrap(target.inlay_hints(&path, from_line, to_line)),
            LanguageAsk::SemanticTokens { path, line_count } => {
                $wrap(target.semantic_tokens(&path, line_count))
            }
            LanguageAsk::CodeActions { path, range, only } => {
                $wrap(target.code_actions(&path, range, only.as_deref()))
            }
            LanguageAsk::PrepareRename(at) => {
                $wrap(target.prepare_rename(&at.path, at.line, at.character))
            }
            LanguageAsk::Rename { at, new_name } => {
                $wrap(target.rename(&at.path, at.line, at.character, &new_name))
            }
            LanguageAsk::Format {
                path,
                tab_size,
                insert_spaces,
            } => $wrap(target.format(&path, tab_size, insert_spaces)),
            LanguageAsk::FormatRange {
                path,
                range,
                tab_size,
                insert_spaces,
            } => $wrap(target.format_range(&path, range, tab_size, insert_spaces)),
            LanguageAsk::PrepareCallHierarchy(at) => {
                $wrap(target.prepare_call_hierarchy(&at.path, at.line, at.character))
            }
            LanguageAsk::ExecuteCommand(command) => $wrap(target.execute_command(&command)),
            LanguageAsk::ResolveCodeLens(lens) => $wrap(target.resolve_code_lens(&lens)),
            LanguageAsk::Complete { .. } => None,
        }
    }};
}

/// The portable language client as a backend. The host moves its messages to and from the server
/// (`client_mut().drain_outbox()`, `client_mut().receive(..)`), the UI service does the rest.
#[derive(Debug)]
pub struct ClientLanguage {
    client: LanguageClient,
    link: Option<Link<JsonRpcMessage>>,
}

impl ClientLanguage {
    /// Queue initialize immediately. The host drains it through protocol_client().
    pub fn start(options: horizon_tooling::ClientOptions) -> Self {
        let mut client = LanguageClient::new(options);
        client.start();
        Self::new(client)
    }
    pub fn new(client: LanguageClient) -> Self {
        Self { client, link: None }
    }

    /// The client over a link the host supplies: [`LanguageBackend::poll`] sends what the client wants
    /// sent and gives it what arrived, and the client is told when the link closes. Without a link the
    /// host moves the messages itself through `protocol_client()`.
    pub fn with_link(mut self, link: Box<dyn MessageLink<JsonRpcMessage>>) -> Self {
        self.link = Some(Link(link));
        self
    }

    // Moves what is to be sent over the link and what arrived into the client
    fn move_messages(&mut self) {
        let Some(Link(link)) = &mut self.link else {
            return;
        };
        let mut sent = true;
        for message in self.client.drain_outbox() {
            sent &= link.send(message);
        }
        while let Some(message) = link.receive() {
            self.client.receive(message);
        }
        let closed = !sent || link.is_closed();
        if closed {
            self.client
                .closed(Some("the connection to the server closed"));
        }
        for message in self.client.drain_outbox() {
            link.send(message);
        }
        // Told once
        if closed {
            self.link = None;
        }
    }

    pub fn client(&self) -> &LanguageClient {
        &self.client
    }

    pub fn client_mut(&mut self) -> &mut LanguageClient {
        &mut self.client
    }
}

impl LanguageBackend for ClientLanguage {
    fn protocol_client(&mut self) -> Option<&mut LanguageClient> {
        Some(&mut self.client)
    }
    fn is_ready(&self) -> bool {
        self.client.is_ready()
    }
    fn failure(&self) -> Option<String> {
        self.client.failure().map(str::to_owned)
    }
    fn position_encoding(&self) -> PositionEncodingKind {
        self.client.position_encoding()
    }
    fn offers(&self, provider: &str) -> bool {
        self.client.offers(provider)
    }
    fn triggers_completion(&self, character: char) -> bool {
        self.client
            .session()
            .capabilities()
            .triggers_completion(character)
    }
    fn open(&mut self, path: &str, lines: Vec<String>) {
        self.client.open_lines(path, lines);
    }
    fn change(&mut self, path: &str, lines: Vec<String>, now_ms: u64) {
        self.client.change_lines(path, lines, now_ms);
    }
    fn close(&mut self, path: &str) {
        self.client.close(path);
    }
    fn saved(&mut self, path: &str) {
        self.client.saved(path, None);
    }
    fn document_version(&self, path: &str) -> Option<i32> {
        self.client.document_version(path)
    }
    fn ask(&mut self, ask: LanguageAsk, now_ms: u64) -> Option<Ticket> {
        if let LanguageAsk::Complete {
            at,
            word_start,
            trigger,
        } = ask
        {
            return Some(self.client.complete(
                &at.path,
                at.line,
                at.character,
                word_start,
                trigger,
                now_ms,
            ));
        }
        dispatch_language!(&mut self.client, ask, |asked: Option<i64>| asked)
    }
    fn cancel(&mut self, ticket: Ticket) -> bool {
        self.client.cancel(ticket)
    }
    fn poll(&mut self, now_ms: u64) -> Vec<(Ticket, Answer)> {
        self.move_messages();
        self.client.tick(now_ms);
        self.move_messages();
        self.client
            .take_replies()
            .into_iter()
            .map(|reply| (reply.id, reply.answer))
            .collect()
    }
    fn take_diagnostics(&mut self) -> Option<PublishedDiagnostics> {
        self.client.session_mut().take_diagnostics()
    }
    fn take_said(&mut self) -> Option<Said> {
        self.client.session_mut().take_said()
    }
    fn take_question(&mut self) -> Option<Question> {
        self.client.session_mut().take_question()
    }
    fn take_edit_request(&mut self) -> Option<EditRequest> {
        self.client.session_mut().take_edit_request()
    }
    fn take_refresh(&mut self) -> Option<Refresh> {
        self.client.take_refresh()
    }
    fn answer_question(&mut self, token: u64, action: Option<&str>) {
        self.client.answer_question(token, action);
    }
    fn answer_edit(&mut self, token: u64, applied: bool, failure: Option<&str>) {
        self.client.answer_edit(token, applied, failure);
    }
    fn shutdown(&mut self) {
        if !matches!(
            self.client.state(),
            ClientState::Stopped | ClientState::Failed
        ) {
            self.client.shutdown();
        }
    }
    fn files_changed(&mut self, changes: &[(String, FileChange)]) {
        self.client.files_changed(changes);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::{NativeDebug, NativeLanguage};

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use horizon_tooling::{
        BoundedMap, DebugRequestId, DebugSession, LanguageServer, PendingDebugRequest,
        PendingRequest,
    };

    /// The most requests waiting for an answer from one server. Past it the oldest is cancelled.
    pub const MOST_WAITING: usize = 1024;

    /// A language server in a process of its own. Its threads read, write and keep time, nothing
    /// here waits for it.
    pub struct NativeLanguage {
        server: LanguageServer,
        waiting: BoundedMap<Ticket, PendingRequest>,
        lost: Vec<(Ticket, Answer)>,
    }

    impl NativeLanguage {
        pub fn new(server: LanguageServer) -> Self {
            Self {
                server,
                waiting: BoundedMap::new(MOST_WAITING),
                lost: Vec::new(),
            }
        }

        pub fn server(&self) -> &LanguageServer {
            &self.server
        }

        // Keeps a request to look for its answer in, one that was pushed out is cancelled
        fn keep(
            waiting: &mut BoundedMap<Ticket, PendingRequest>,
            lost: &mut Vec<(Ticket, Answer)>,
            request: PendingRequest,
        ) -> Ticket {
            let id = request.id();
            if let Some((old, pushed_out)) = waiting.insert(id, request) {
                pushed_out.cancel();
                lost.push((old, Answer::Cancelled));
            }
            id
        }
    }

    impl LanguageBackend for NativeLanguage {
        fn is_ready(&self) -> bool {
            self.server.is_ready()
        }
        fn failure(&self) -> Option<String> {
            self.server.failure()
        }
        fn position_encoding(&self) -> PositionEncodingKind {
            self.server.position_encoding()
        }
        fn offers(&self, provider: &str) -> bool {
            self.server.offers(provider)
        }
        fn triggers_completion(&self, character: char) -> bool {
            self.server.triggers_completion(character)
        }
        fn open(&mut self, path: &str, lines: Vec<String>) {
            self.server.open_lines(path, lines);
        }
        fn change(&mut self, path: &str, lines: Vec<String>, _now_ms: u64) {
            self.server.change_lines(path, lines);
        }
        fn close(&mut self, path: &str) {
            self.server.close(path);
        }
        fn saved(&mut self, path: &str) {
            self.server.saved(path, None);
        }
        fn document_version(&self, path: &str) -> Option<i32> {
            self.server.document_version(path)
        }
        fn ask(&mut self, ask: LanguageAsk, _now_ms: u64) -> Option<Ticket> {
            let waiting = &mut self.waiting;
            let lost = &mut self.lost;
            if let LanguageAsk::Complete {
                at,
                word_start,
                trigger,
            } = ask
            {
                let request =
                    self.server
                        .complete(&at.path, at.line, at.character, word_start, trigger);
                return Some(Self::keep(waiting, lost, request));
            }
            dispatch_language!(&self.server, ask, |asked: Option<PendingRequest>| asked
                .map(|request| Self::keep(waiting, lost, request)))
        }
        fn cancel(&mut self, ticket: Ticket) -> bool {
            self.waiting
                .remove(&ticket)
                .is_some_and(|request| request.cancel())
        }
        fn poll(&mut self, _now_ms: u64) -> Vec<(Ticket, Answer)> {
            let mut answered = std::mem::take(&mut self.lost);
            let ids: Vec<Ticket> = self.waiting.keys().copied().collect();
            for id in ids {
                let answer = self.waiting.get(&id).and_then(PendingRequest::try_take);
                if let Some(answer) = answer {
                    self.waiting.remove(&id);
                    answered.push((id, answer));
                }
            }
            answered
        }
        fn take_diagnostics(&mut self) -> Option<PublishedDiagnostics> {
            self.server.take_diagnostics()
        }
        fn take_said(&mut self) -> Option<Said> {
            self.server.take_said()
        }
        fn take_question(&mut self) -> Option<Question> {
            self.server.take_question()
        }
        fn take_edit_request(&mut self) -> Option<EditRequest> {
            self.server.take_edit_request()
        }
        fn take_refresh(&mut self) -> Option<Refresh> {
            self.server.take_refresh()
        }
        fn answer_question(&mut self, token: u64, action: Option<&str>) {
            self.server.answer_question(token, action);
        }
        fn answer_edit(&mut self, token: u64, applied: bool, failure: Option<&str>) {
            self.server.answer_edit(token, applied, failure);
        }
        fn shutdown(&mut self) {
            // dispose says shutdown and exit and lets go of the process without waiting on it here
            self.server.dispose();
        }
        fn files_changed(&mut self, changes: &[(String, FileChange)]) {
            self.server.files_changed(changes);
        }
    }

    /// A debug adapter in a process of its own.
    pub struct NativeDebug {
        session: DebugSession,
        waiting: BoundedMap<DebugRequestId, PendingDebugRequest>,
    }

    impl NativeDebug {
        pub fn new(session: DebugSession) -> Self {
            Self {
                session,
                waiting: BoundedMap::new(MOST_WAITING),
            }
        }

        pub fn session(&self) -> &DebugSession {
            &self.session
        }

        fn keep(&mut self, request: PendingDebugRequest) -> Ticket {
            let id = request.id();
            if let Some((_, old)) = self.waiting.insert(id, request) {
                old.cancel();
            }
            id
        }
    }

    impl DebugBackend for NativeDebug {
        fn state(&self) -> DebugState {
            self.session.state()
        }
        fn failure(&self) -> Option<String> {
            self.session.failed()
        }
        fn launch(
            &mut self,
            options: LaunchOptions,
            breakpoints: Vec<(String, Vec<DebugBreakpoint>)>,
            _now_ms: u64,
        ) {
            self.session.launch(options, breakpoints);
        }
        fn attach(
            &mut self,
            options: AttachOptions,
            breakpoints: Vec<(String, Vec<DebugBreakpoint>)>,
            _now_ms: u64,
        ) {
            self.session.attach(options, breakpoints);
        }
        fn set_breakpoints(&mut self, file: &str, set: Vec<DebugBreakpoint>) {
            self.session.set_breakpoints(file, set);
        }
        fn file_breakpoints(&self, file: &str) -> Vec<FileBreakpointStatus> {
            self.session.file_breakpoints(file)
        }
        fn take_event(&mut self) -> Option<DebugEvent> {
            self.session.take_event()
        }
        fn command(&mut self, command: DebugCommand, _now_ms: u64) {
            match command {
                DebugCommand::Continue => self.session.continue_execution(),
                DebugCommand::StepOver => self.session.step_over(),
                DebugCommand::StepIn => self.session.step_in(),
                DebugCommand::StepOut => self.session.step_out(),
                DebugCommand::Pause => self.session.pause(),
                DebugCommand::Stop => self.session.stop(),
                DebugCommand::Detach => self.session.detach_without_terminating(),
            }
        }
        fn ask(&mut self, ask: DebugAsk, _now_ms: u64) -> Option<Ticket> {
            let request = match ask {
                DebugAsk::Threads => self.session.threads(),
                DebugAsk::SelectThread(thread) => self.session.select_thread(thread),
                DebugAsk::Scopes(frame) => self.session.scopes(frame),
                DebugAsk::Variables {
                    reference,
                    hexadecimal,
                } => self
                    .session
                    .variables(reference, hexadecimal, None, None, None),
                DebugAsk::Evaluate {
                    expression,
                    frame,
                    context,
                } => self.session.evaluate(&expression, frame, &context),
                DebugAsk::EvaluateConsole { expression, frame } => {
                    self.session.evaluate_console(&expression, frame)
                }
                DebugAsk::RefreshModules => self.session.refresh_modules()?,
                DebugAsk::DataBreakpointInfo {
                    reference,
                    name,
                    frame,
                } => self.session.data_breakpoint_info(reference, &name, frame),
                DebugAsk::DataBreakpoints(change) => match change {
                    DataChange::Add { info, access_type } => {
                        self.session.add_data_breakpoint(&info, &access_type)
                    }
                    DataChange::Enable { data_id, enabled } => {
                        self.session.enable_data_breakpoint(&data_id, enabled)
                    }
                    DataChange::Remove(data_id) => self.session.remove_data_breakpoint(&data_id),
                    DataChange::EnableAll(enabled) => self.session.enable_data_breakpoints(enabled),
                    DataChange::Clear => self.session.clear_data_breakpoints(),
                },
                DebugAsk::InstructionBreakpoints(change) => match change {
                    InstructionChange::Add(instruction) => {
                        self.session.add_instruction_breakpoint(&instruction)
                    }
                    InstructionChange::Enable { address, enabled } => self
                        .session
                        .enable_instruction_breakpoint(&address, enabled),
                    InstructionChange::Remove(address) => {
                        self.session.remove_instruction_breakpoint(&address)
                    }
                    InstructionChange::EnableAll(enabled) => {
                        self.session.enable_instruction_breakpoints(enabled)
                    }
                    InstructionChange::Clear => self.session.clear_instruction_breakpoints(),
                },
                DebugAsk::Disassemble { reference, count } => {
                    self.session.disassemble(&reference, count)
                }
                DebugAsk::ReadMemory {
                    reference,
                    offset,
                    count,
                } => self.session.read_memory(&reference, offset, count),
                DebugAsk::GotoTargets { path, line } => self.session.prepare_goto(&path, line),
                DebugAsk::Goto { found, target } => self.session.goto_target(&found, target),
                DebugAsk::RunTo { path, line } => self.session.run_to(&path, line),
            };
            Some(self.keep(request))
        }
        fn cancel(&mut self, ticket: Ticket) -> bool {
            self.waiting.remove(&ticket).is_some_and(|r| r.cancel())
        }
        fn poll(&mut self, _now_ms: u64) -> Vec<(Ticket, DebugAnswer)> {
            let ids: Vec<Ticket> = self.waiting.keys().copied().collect();
            let mut answered = Vec::new();
            for id in ids {
                let answer = self
                    .waiting
                    .get(&id)
                    .and_then(PendingDebugRequest::try_take);
                if let Some(answer) = answer {
                    self.waiting.remove(&id);
                    answered.push((id, answer));
                }
            }
            answered
        }
        fn selected_thread(&self) -> i32 {
            self.session.selected_thread()
        }
        fn loaded_modules(&self) -> Vec<DebugModule> {
            self.session.loaded_modules()
        }
        fn dispose(&mut self) {
            self.session.dispose();
        }
        fn can(&self, capability: &str) -> bool {
            self.session.can(capability)
        }
        fn step_instruction(&mut self, over: bool) {
            if over {
                self.session.step_instruction_over();
            } else {
                self.session.step_instruction_in();
            }
        }
        fn route_reverse_requests(&mut self, commands: &[&str]) {
            self.session.route_reverse_requests(commands);
        }
        fn take_reverse_request(&mut self) -> Option<DebugReverseRequest> {
            self.session.take_reverse_request()
        }
        fn answer_reverse_request(&mut self, seq: i64, outcome: Result<Value, String>) -> bool {
            self.session.answer_reverse_request(seq, outcome)
        }
    }
}

/// A command to a debugged program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugCommand {
    Continue,
    StepOver,
    StepIn,
    StepOut,
    Pause,
    /// Ends the session, and the program when the debugger started it.
    Stop,
    /// Ends the session and leaves the program running.
    Detach,
}

/// What the UI service asks a debug adapter.
#[derive(Debug, Clone)]
pub enum DebugAsk {
    Threads,
    SelectThread(i32),
    Scopes(i32),
    Variables {
        reference: i32,
        hexadecimal: bool,
    },
    Evaluate {
        expression: String,
        frame: i32,
        context: String,
    },
    EvaluateConsole {
        expression: String,
        frame: i32,
    },
    RefreshModules,
    /// Whether a variable (by the reference of what holds it) can be broken on.
    DataBreakpointInfo {
        reference: i32,
        name: String,
        frame: i32,
    },
    DataBreakpoints(DataChange),
    InstructionBreakpoints(InstructionChange),
    /// The instructions from a memory reference, at most `horizon_tooling::MOST_INSTRUCTIONS`.
    Disassemble {
        reference: String,
        count: i32,
    },
    /// Memory from a reference, at most `horizon_tooling::MOST_MEMORY_BYTES`.
    ReadMemory {
        reference: String,
        offset: i64,
        count: i32,
    },
    /// The places on a line (from 0) execution can be moved to.
    GotoTargets {
        path: String,
        line: u32,
    },
    Goto {
        found: DebugGotoTargets,
        target: i32,
    },
    /// Runs to a line (from 0) of a file, with a breakpoint there for this run only.
    RunTo {
        path: String,
        line: u32,
    },
}

/// A change to the data breakpoints.
#[derive(Debug, Clone)]
pub enum DataChange {
    Add {
        info: DebugDataBreakpointInfo,
        access_type: String,
    },
    Enable {
        data_id: String,
        enabled: bool,
    },
    Remove(String),
    EnableAll(bool),
    Clear,
}

/// A change to the instruction breakpoints.
#[derive(Debug, Clone)]
pub enum InstructionChange {
    Add(DebugInstruction),
    Enable { address: String, enabled: bool },
    Remove(String),
    EnableAll(bool),
    Clear,
}

/// A debug adapter as the UI service sees it.
pub trait DebugBackend {
    /// Raw portable client for the host to drain requests and deliver responses and events.
    fn protocol_client(&mut self) -> Option<&mut DebugClient> {
        None
    }
    fn state(&self) -> DebugState;
    fn failure(&self) -> Option<String>;
    fn launch(
        &mut self,
        options: LaunchOptions,
        breakpoints: Vec<(String, Vec<DebugBreakpoint>)>,
        now_ms: u64,
    );
    fn attach(
        &mut self,
        options: AttachOptions,
        breakpoints: Vec<(String, Vec<DebugBreakpoint>)>,
        now_ms: u64,
    );
    /// Replaces the breakpoints of a file. Ignored while the session is starting or over.
    fn set_breakpoints(&mut self, file: &str, set: Vec<DebugBreakpoint>);
    fn file_breakpoints(&self, file: &str) -> Vec<FileBreakpointStatus>;
    fn take_event(&mut self) -> Option<DebugEvent>;
    fn command(&mut self, command: DebugCommand, now_ms: u64);
    fn ask(&mut self, ask: DebugAsk, now_ms: u64) -> Option<Ticket>;
    fn cancel(&mut self, _ticket: Ticket) -> bool {
        false
    }
    /// Moves time on and takes what was answered.
    fn poll(&mut self, now_ms: u64) -> Vec<(Ticket, DebugAnswer)>;
    fn selected_thread(&self) -> i32;
    /// The modules the program has loaded, by name.
    fn loaded_modules(&self) -> Vec<DebugModule>;
    /// Ends the session. May wait a moment for the adapter to say goodbye.
    fn dispose(&mut self);
    /// Whether the adapter said it can do something, a capability of DAP's by its name.
    fn can(&self, _capability: &str) -> bool {
        false
    }
    /// The next instruction, over calls (`over`) or into them. Does nothing where the adapter does not
    /// step by instruction.
    fn step_instruction(&mut self, _over: bool) {}
    /// Takes on the adapter's own requests named here (`runInTerminal`, `startDebugging`). Without it
    /// they are refused. Call it before the session starts.
    fn route_reverse_requests(&mut self, _commands: &[&str]) {}
    /// The next of the adapter's requests that was routed to the host.
    fn take_reverse_request(&mut self) -> Option<DebugReverseRequest> {
        None
    }
    /// Answers a routed request: the body of what was done, or why it was not.
    fn answer_reverse_request(&mut self, _seq: i64, _outcome: Result<Value, String>) -> bool {
        false
    }
}

// What is asked of the portable client that only it knows about, `None` for what is asked of everything
fn ask_native_client(client: &mut DebugClient, ask: DebugAsk) -> Option<Ticket> {
    Some(match ask {
        DebugAsk::DataBreakpointInfo {
            reference,
            name,
            frame,
        } => client.data_breakpoint_info(reference, &name, frame),
        DebugAsk::DataBreakpoints(change) => match change {
            DataChange::Add { info, access_type } => {
                client.add_data_breakpoint(&info, &access_type)
            }
            DataChange::Enable { data_id, enabled } => {
                client.enable_data_breakpoint(&data_id, enabled)
            }
            DataChange::Remove(data_id) => client.remove_data_breakpoint(&data_id),
            DataChange::EnableAll(enabled) => client.enable_data_breakpoints(enabled),
            DataChange::Clear => client.clear_data_breakpoints(),
        },
        DebugAsk::InstructionBreakpoints(change) => match change {
            InstructionChange::Add(instruction) => client.add_instruction_breakpoint(&instruction),
            InstructionChange::Enable { address, enabled } => {
                client.enable_instruction_breakpoint(&address, enabled)
            }
            InstructionChange::Remove(address) => client.remove_instruction_breakpoint(&address),
            InstructionChange::EnableAll(enabled) => client.enable_instruction_breakpoints(enabled),
            InstructionChange::Clear => client.clear_instruction_breakpoints(),
        },
        DebugAsk::Disassemble { reference, count } => client.disassemble(&reference, count),
        DebugAsk::ReadMemory {
            reference,
            offset,
            count,
        } => client.read_memory(&reference, offset, count),
        DebugAsk::GotoTargets { path, line } => client.prepare_goto(&path, line),
        DebugAsk::Goto { found, target } => client.goto_target(&found, target),
        DebugAsk::RunTo { path, line } => client.run_to(&path, line),
        _ => return None,
    })
}

/// The portable debug client as a backend. The host moves its messages to and from the adapter.
#[derive(Debug)]
pub struct ClientDebug {
    client: DebugClient,
    link: Option<Link<DapMessage>>,
}

impl ClientDebug {
    pub fn new(client: DebugClient) -> Self {
        Self { client, link: None }
    }

    /// The client over a link the host supplies, moved on by [`DebugBackend::poll`]. See
    /// [`ClientLanguage::with_link`].
    pub fn with_link(mut self, link: Box<dyn MessageLink<DapMessage>>) -> Self {
        self.link = Some(Link(link));
        self
    }

    // Moves what is to be sent over the link and what arrived into the client
    fn move_messages(&mut self) {
        let Some(Link(link)) = &mut self.link else {
            return;
        };
        let mut sent = true;
        for message in self.client.drain_outbox() {
            sent &= link.send(message);
        }
        while let Some(message) = link.receive() {
            self.client.receive(message);
        }
        let closed = !sent || link.is_closed();
        if closed {
            self.client
                .closed(Some("the connection to the debugger closed"));
        }
        for message in self.client.drain_outbox() {
            link.send(message);
        }
        // Told once
        if closed {
            self.link = None;
        }
    }

    pub fn client(&self) -> &DebugClient {
        &self.client
    }

    pub fn client_mut(&mut self) -> &mut DebugClient {
        &mut self.client
    }
}

impl DebugBackend for ClientDebug {
    fn protocol_client(&mut self) -> Option<&mut DebugClient> {
        Some(&mut self.client)
    }
    fn state(&self) -> DebugState {
        self.client.state()
    }
    fn failure(&self) -> Option<String> {
        self.client.failed().map(str::to_owned)
    }
    fn launch(
        &mut self,
        options: LaunchOptions,
        breakpoints: Vec<(String, Vec<DebugBreakpoint>)>,
        now_ms: u64,
    ) {
        self.client.launch(options, breakpoints, now_ms);
    }
    fn attach(
        &mut self,
        options: AttachOptions,
        breakpoints: Vec<(String, Vec<DebugBreakpoint>)>,
        now_ms: u64,
    ) {
        self.client.attach(options, breakpoints, now_ms);
    }
    fn set_breakpoints(&mut self, file: &str, set: Vec<DebugBreakpoint>) {
        self.client.set_breakpoints(file, set);
    }
    fn file_breakpoints(&self, file: &str) -> Vec<FileBreakpointStatus> {
        self.client.file_breakpoints(file)
    }
    fn take_event(&mut self) -> Option<DebugEvent> {
        self.client.take_event()
    }
    fn command(&mut self, command: DebugCommand, now_ms: u64) {
        match command {
            DebugCommand::Continue => self.client.continue_execution(),
            DebugCommand::StepOver => self.client.step_over(),
            DebugCommand::StepIn => self.client.step_in(),
            DebugCommand::StepOut => self.client.step_out(),
            DebugCommand::Pause => self.client.pause(),
            DebugCommand::Stop => self.client.stop(now_ms),
            DebugCommand::Detach => self.client.detach_without_terminating(now_ms),
        }
    }
    fn ask(&mut self, ask: DebugAsk, _now_ms: u64) -> Option<Ticket> {
        Some(match ask {
            DebugAsk::Threads => self.client.threads(),
            DebugAsk::SelectThread(thread) => self.client.select_thread(thread),
            DebugAsk::Scopes(frame) => self.client.scopes(frame),
            DebugAsk::Variables {
                reference,
                hexadecimal,
            } => self
                .client
                .variables(reference, hexadecimal, None, None, None),
            DebugAsk::Evaluate {
                expression,
                frame,
                context,
            } => self.client.evaluate(&expression, frame, &context),
            DebugAsk::EvaluateConsole { expression, frame } => {
                self.client.evaluate_console(&expression, frame)
            }
            DebugAsk::RefreshModules => self.client.refresh_modules()?,
            other => return ask_native_client(&mut self.client, other),
        })
    }
    fn cancel(&mut self, ticket: Ticket) -> bool {
        self.client.cancel(ticket)
    }
    fn poll(&mut self, now_ms: u64) -> Vec<(Ticket, DebugAnswer)> {
        self.move_messages();
        self.client.tick(now_ms);
        self.move_messages();
        self.client
            .take_replies()
            .into_iter()
            .map(|reply| (reply.id, reply.answer))
            .collect()
    }
    fn selected_thread(&self) -> i32 {
        self.client.selected_thread()
    }
    fn loaded_modules(&self) -> Vec<DebugModule> {
        self.client.loaded_modules()
    }
    fn dispose(&mut self) {
        if self.client.state() != DebugState::Ended {
            self.client.stop(0);
        }
    }
    fn can(&self, capability: &str) -> bool {
        self.client.can(capability)
    }
    fn step_instruction(&mut self, over: bool) {
        if over {
            self.client.step_instruction_over();
        } else {
            self.client.step_instruction_in();
        }
    }
    fn route_reverse_requests(&mut self, commands: &[&str]) {
        self.client.route_reverse_requests(commands.iter().copied());
    }
    fn take_reverse_request(&mut self) -> Option<DebugReverseRequest> {
        self.client.take_reverse_request()
    }
    fn answer_reverse_request(&mut self, seq: i64, outcome: Result<Value, String>) -> bool {
        self.client.answer_reverse_request(seq, outcome)
    }
}
