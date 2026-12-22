//! The debugging half of the UI service: keeps the breakpoints of the followed documents in step
//! with the editors' services, runs a debug adapter's session, and keeps what the host shows of it
//! ([`DebugView`]: where the program stopped, its output, threads, scopes, modules and what the
//! adapter said of each breakpoint). Nothing blocks, everything is moved on by [`DebugUi::pump`].
//!
//! The breakpoints are the editors' own ([`crate::editor_services::EditorServices::breakpoints`],
//! toggled with `toggle_breakpoint`); what a breakpoint can say beyond a line and a condition (a hit
//! count, a message to log) is kept here and set with [`DebugUi::set_breakpoint_details`].

use std::collections::{BTreeMap, HashMap};

use horizon_text::TextPosition;
use horizon_tooling::{
    AttachOptions, BoundedMap, BoundedQueue, ConditionFailure, DebugAnswer, DebugBreakpoint,
    DebugDataBreakpointInfo, DebugEvent, DebugEventKind, DebugException, DebugFrame,
    DebugGotoTargets, DebugInstruction, DebugModule, DebugReverseRequest, DebugScope, DebugState,
    DebugThread, FileBreakpointStatus, HitCondition, LaunchOptions, RunInTerminalOutcome,
};

use super::backend::{DataChange, DebugAsk, DebugBackend, DebugCommand, InstructionChange, Ticket};
use super::convert::path_key;
use super::documents::{DocumentId, EditorSet, MOST_DOCUMENTS, ToolingConfig, ToolingError};

const MOST_EVENTS_PER_PUMP: usize = 1024;
const MOST_DETAILS: usize = 4096;
const MOST_INFLIGHT: usize = 1024;

/// A line of what the program or the debugger wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputLine {
    /// stdout, stderr or console.
    pub category: String,
    pub text: String,
}

/// Where the program is stopped, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoppedView {
    pub reason: String,
    pub thread: i32,
    /// The stack, the frame it is stopped in first.
    pub frames: Vec<DebugFrame>,
    pub exception: Option<DebugException>,
    /// A breakpoint's condition that could not be told true or false where it stopped.
    pub condition_failed: Option<ConditionFailure>,
}

impl StoppedView {
    /// The file and line (from 0) it is stopped at, when the adapter said.
    pub fn location(&self) -> Option<(&str, u32)> {
        let frame = self.frames.first()?;
        Some((frame.file.as_deref()?, frame.line))
    }
}

/// What is said of a breakpoint beyond its line and condition.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BreakpointDetails {
    /// A hit count it stops on, Visual Studio's three kinds.
    pub hits: Option<HitCondition>,
    /// A message it writes to the output instead of stopping, {expressions} in it evaluated.
    pub log_message: Option<String>,
}

/// What the host shows of the debug session.
#[derive(Debug)]
pub struct DebugView {
    pub state: Option<DebugState>,
    /// Why the session could not start or went away.
    pub failure: Option<String>,
    /// Where the program is stopped, `None` while it runs.
    pub stopped: Option<StoppedView>,
    pub threads: Vec<DebugThread>,
    /// The scopes of the frame it stopped in, whose variables are asked for with
    /// [`DebugUi::variables`].
    pub scopes: Vec<DebugScope>,
    pub output: BoundedQueue<OutputLine>,
    /// What the adapter said of the breakpoints of each followed file, by path.
    pub breakpoints: BTreeMap<String, Vec<FileBreakpointStatus>>,
    pub exit_code: Option<i32>,
    pub modules: Vec<DebugModule>,
}

/// What the host is told of the session.
#[derive(Debug, Clone, PartialEq)]
pub enum DebugUiEvent {
    State(DebugState),
    /// The program stopped. [`DebugView::stopped`] says where.
    Stopped,
    Continued,
    Ended {
        exit_code: i32,
        why: String,
    },
    /// The adapter said something of the breakpoints, [`DebugView::breakpoints`] has it.
    BreakpointsChanged,
    /// The caret of a followed document was put where the program stopped.
    Revealed {
        document: DocumentId,
        line: u32,
    },
    /// The answer to a request the view does not keep (variables, evaluations, console).
    Answer {
        ticket: Ticket,
        answer: DebugAnswer,
    },
}

/// The line the program is stopped at, in the document that is followed for its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutingLine {
    /// The followed document of the file, `None` when the file is not followed.
    pub document: Option<DocumentId>,
    pub path: String,
    /// Counted from 0.
    pub line: u32,
    /// The frame it is the top of, for scopes and evaluations.
    pub frame: i32,
    pub thread: i32,
}

#[derive(Debug)]
struct Followed {
    id: DocumentId,
    path: String,
    key: String,
}

/// The debug session of the UI service.
pub struct DebugUi {
    backend: Box<dyn DebugBackend>,
    config: ToolingConfig,
    docs: Vec<Followed>,
    // What the adapter was last given, by file, to give it only what changed
    pushed: HashMap<String, Vec<DebugBreakpoint>>,
    details: BoundedMap<(String, usize), BreakpointDetails>,
    view: DebugView,
    events: BoundedQueue<DebugUiEvent>,
    inflight: BoundedMap<Ticket, ()>,
    now_ms: u64,
    launched: bool,
}

impl DebugUi {
    pub fn new(backend: Box<dyn DebugBackend>, config: ToolingConfig) -> Self {
        let view = DebugView {
            state: None,
            failure: None,
            stopped: None,
            threads: Vec::new(),
            scopes: Vec::new(),
            output: BoundedQueue::new(config.most_output_lines.max(1)),
            breakpoints: BTreeMap::new(),
            exit_code: None,
            modules: Vec::new(),
        };
        let events = BoundedQueue::new(config.most_events.max(1));
        Self {
            backend,
            config,
            docs: Vec::new(),
            pushed: HashMap::new(),
            details: BoundedMap::new(MOST_DETAILS),
            view,
            events,
            inflight: BoundedMap::new(MOST_INFLIGHT),
            now_ms: 0,
            launched: false,
        }
    }

    pub fn view(&self) -> &DebugView {
        &self.view
    }

    pub fn backend(&self) -> &dyn DebugBackend {
        self.backend.as_ref()
    }

    pub fn backend_mut(&mut self) -> &mut dyn DebugBackend {
        self.backend.as_mut()
    }

    /// Takes the oldest thing for the host.
    pub fn take_event(&mut self) -> Option<DebugUiEvent> {
        self.events.pop()
    }

    fn event(&mut self, event: DebugUiEvent) {
        self.events.push(event);
    }

    /// Whether a session was started and is not over.
    pub fn is_active(&self) -> bool {
        self.launched && !matches!(self.view.state, None | Some(DebugState::Ended))
    }

    // -- the documents followed -----------------------------------------------------------------

    pub fn attach(&mut self, id: DocumentId, path: &str) -> Result<(), ToolingError> {
        if self.docs.iter().any(|doc| doc.id == id) {
            return Ok(());
        }
        if self.docs.len() >= MOST_DOCUMENTS {
            return Err(ToolingError::TooManyDocuments);
        }
        self.docs.push(Followed {
            id,
            path: path.to_owned(),
            key: path_key(path),
        });
        Ok(())
    }

    /// Stops following a document. What the adapter was given for its file is taken back.
    pub fn detach(&mut self, id: DocumentId) {
        let Some(index) = self.docs.iter().position(|doc| doc.id == id) else {
            return;
        };
        let doc = self.docs.remove(index);
        if self
            .pushed
            .remove(&doc.path)
            .is_some_and(|set| !set.is_empty())
            && self.is_running()
        {
            self.backend.set_breakpoints(&doc.path, Vec::new());
        }
        self.view.breakpoints.remove(&doc.path);
    }

    fn is_running(&self) -> bool {
        matches!(
            self.backend.state(),
            DebugState::Running | DebugState::Stopped
        )
    }

    // -- breakpoints ----------------------------------------------------------------------------

    /// Says more of the breakpoint on a line (counted from 0) of a document than a line and a
    /// condition: how often it has to be hit to stop, a message to log. `None` for both takes it back.
    pub fn set_breakpoint_details(
        &mut self,
        id: DocumentId,
        line: usize,
        details: BreakpointDetails,
    ) {
        let Some(doc) = self.docs.iter().find(|doc| doc.id == id) else {
            return;
        };
        let key = (doc.key.clone(), line);
        if details == BreakpointDetails::default() {
            self.details.remove(&key);
        } else {
            self.details.insert(key, details);
        }
    }

    pub fn breakpoint_details(&self, id: DocumentId, line: usize) -> Option<&BreakpointDetails> {
        let doc = self.docs.iter().find(|doc| doc.id == id)?;
        self.details.get(&(doc.key.clone(), line))
    }

    // What the editor of a document says its breakpoints are, as the adapter takes them
    fn breakpoints_of(
        details: &BoundedMap<(String, usize), BreakpointDetails>,
        doc: &Followed,
        editors: &mut dyn EditorSet,
    ) -> Option<Vec<DebugBreakpoint>> {
        let editor = editors.editor_mut(doc.id)?;
        let mut set: Vec<DebugBreakpoint> = editor
            .services()
            .breakpoints()
            .iter()
            .filter(|point| point.enabled)
            .map(|point| {
                let extra = details.get(&(doc.key.clone(), point.line));
                DebugBreakpoint {
                    line: point.line as u32,
                    condition: point
                        .condition
                        .clone()
                        .filter(|text| !text.trim().is_empty()),
                    hits: extra.and_then(|extra| extra.hits),
                    log_message: extra
                        .and_then(|extra| extra.log_message.clone())
                        .filter(|text| !text.is_empty()),
                }
            })
            .collect();
        set.sort_by_key(|point| point.line);
        set.dedup_by_key(|point| point.line);
        Some(set)
    }

    fn collect_breakpoints(
        &mut self,
        editors: &mut dyn EditorSet,
    ) -> Vec<(String, Vec<DebugBreakpoint>)> {
        let mut all = Vec::new();
        for doc in &self.docs {
            if let Some(set) = Self::breakpoints_of(&self.details, doc, editors) {
                if !set.is_empty() {
                    all.push((doc.path.clone(), set));
                }
            }
        }
        self.pushed = all.iter().cloned().collect();
        all
    }

    // Gives the adapter the breakpoints that changed since it was last given them
    fn push_breakpoints(&mut self, editors: &mut dyn EditorSet) {
        if !self.is_running() {
            return;
        }
        for doc in &self.docs {
            let Some(set) = Self::breakpoints_of(&self.details, doc, editors) else {
                continue;
            };
            let before = self.pushed.get(&doc.path);
            if before.map_or(set.is_empty(), |before| *before == set) {
                continue;
            }
            self.backend.set_breakpoints(&doc.path, set.clone());
            self.pushed.insert(doc.path.clone(), set);
        }
    }

    // -- running ----------------------------------------------------------------------------------

    /// Starts a program under the debugger, with the breakpoints of the followed documents. Nothing
    /// waits for the adapter: [`DebugUi::pump`] follows the session as it starts.
    pub fn launch(&mut self, options: LaunchOptions, editors: &mut dyn EditorSet) {
        self.reset();
        let breakpoints = self.collect_breakpoints(editors);
        self.backend.launch(options, breakpoints, self.now_ms);
    }

    /// Puts the debugger on a program that is running.
    pub fn attach_to_process(&mut self, options: AttachOptions, editors: &mut dyn EditorSet) {
        self.reset();
        let breakpoints = self.collect_breakpoints(editors);
        self.backend.attach(options, breakpoints, self.now_ms);
    }

    fn reset(&mut self) {
        self.launched = true;
        self.view.state = Some(DebugState::Starting);
        self.view.failure = None;
        self.view.stopped = None;
        self.view.threads.clear();
        self.view.scopes.clear();
        self.view.output.clear();
        self.view.breakpoints.clear();
        self.view.exit_code = None;
        self.view.modules.clear();
        self.retire_queries();
    }

    /// Continues, steps, pauses or stops.
    pub fn command(&mut self, command: DebugCommand) {
        self.backend.command(command, self.now_ms);
    }

    fn ask(&mut self, ask: DebugAsk) -> Result<Ticket, ToolingError> {
        match self.backend.ask(ask, self.now_ms) {
            Some(ticket) => {
                if let Some((old, _)) = self.inflight.insert(ticket, ()) {
                    self.backend.cancel(old);
                }
                Ok(ticket)
            }
            None => Err(match self.backend.failure() {
                Some(why) => ToolingError::Stopped(why),
                None => ToolingError::Unsupported("that request"),
            }),
        }
    }

    /// Stop displaying the answer even when a transport cannot interrupt the adapter.
    pub fn cancel(&mut self, ticket: Ticket) -> bool {
        if self.inflight.remove(&ticket).is_none() {
            return false;
        }
        self.backend.cancel(ticket);
        true
    }
    fn retire_queries(&mut self) {
        for (&ticket, _) in self.inflight.iter() {
            self.backend.cancel(ticket);
        }
        self.inflight.clear();
    }
    pub fn threads(&mut self) -> Result<Ticket, ToolingError> {
        self.ask(DebugAsk::Threads)
    }

    /// Makes a thread of a stopped program the one that is stepped. Its stack replaces the one in the view.
    pub fn select_thread(&mut self, thread: i32) -> Result<Ticket, ToolingError> {
        self.view.scopes.clear();
        self.ask(DebugAsk::SelectThread(thread))
    }

    pub fn scopes(&mut self, frame: i32) -> Result<Ticket, ToolingError> {
        self.view.scopes.clear();
        self.ask(DebugAsk::Scopes(frame))
    }

    /// Asks what is inside a scope or a variable, answered as [`DebugUiEvent::Answer`].
    pub fn variables(&mut self, reference: i32, hexadecimal: bool) -> Result<Ticket, ToolingError> {
        self.ask(DebugAsk::Variables {
            reference,
            hexadecimal,
        })
    }

    /// Evaluates an expression in a frame (`watch`, `hover` or `repl` as the context).
    pub fn evaluate(
        &mut self,
        expression: &str,
        frame: i32,
        context: &str,
    ) -> Result<Ticket, ToolingError> {
        self.ask(DebugAsk::Evaluate {
            expression: expression.to_owned(),
            frame,
            context: context.to_owned(),
        })
    }

    /// Evaluates what is typed in the debug console, a command of the debugger or an expression.
    pub fn evaluate_console(
        &mut self,
        expression: &str,
        frame: i32,
    ) -> Result<Ticket, ToolingError> {
        self.ask(DebugAsk::EvaluateConsole {
            expression: expression.to_owned(),
            frame,
        })
    }

    /// Asks the adapter for the loaded modules, they are put in [`DebugView::modules`].
    pub fn refresh_modules(&mut self) -> Result<Ticket, ToolingError> {
        self.ask(DebugAsk::RefreshModules)
    }

    // -- the native side of the program ---------------------------------------------------------------
    //
    // Everything here asks the adapter for what it said it can do (see [`DebugUi::can`]) and is answered as
    // a [`DebugUiEvent::Answer`]. What is offered by an answer (a data id, an instruction, goto targets) is
    // only taken back while the program is stopped where it was.

    /// Whether the adapter said it can do something, a DAP capability by its name
    /// (`supportsDataBreakpoints`, `supportsDisassembleRequest`, ...).
    pub fn can(&self, capability: &str) -> bool {
        self.backend.can(capability)
    }

    /// Asks whether a variable (by the reference of what holds it, and its name) can be broken on.
    /// The answer is [`DebugAnswer::DataBreakpointInfo`].
    pub fn data_breakpoint_info(
        &mut self,
        reference: i32,
        name: &str,
        frame: i32,
    ) -> Result<Ticket, ToolingError> {
        self.ask(DebugAsk::DataBreakpointInfo {
            reference,
            name: name.to_owned(),
            frame,
        })
    }

    /// Breaks on a variable's data, as [`DebugUi::data_breakpoint_info`] offered, for the access type the
    /// adapter listed (`read`, `write`, `readWrite`).
    pub fn add_data_breakpoint(
        &mut self,
        info: &DebugDataBreakpointInfo,
        access_type: &str,
    ) -> Result<Ticket, ToolingError> {
        self.change_data_breakpoints(DataChange::Add {
            info: info.clone(),
            access_type: access_type.to_owned(),
        })
    }

    /// Adds, enables, removes or clears data breakpoints. The answer is [`DebugAnswer::DataBreakpointsSet`].
    pub fn change_data_breakpoints(&mut self, change: DataChange) -> Result<Ticket, ToolingError> {
        self.ask(DebugAsk::DataBreakpoints(change))
    }

    /// Adds, enables, removes or clears breakpoints on instructions. The answer is
    /// [`DebugAnswer::InstructionBreakpointsSet`].
    pub fn change_instruction_breakpoints(
        &mut self,
        change: InstructionChange,
    ) -> Result<Ticket, ToolingError> {
        self.ask(DebugAsk::InstructionBreakpoints(change))
    }

    /// Breaks on an instruction a disassembly offered.
    pub fn add_instruction_breakpoint(
        &mut self,
        instruction: &DebugInstruction,
    ) -> Result<Ticket, ToolingError> {
        self.change_instruction_breakpoints(InstructionChange::Add(instruction.clone()))
    }

    /// The instructions from a memory reference (a frame's instruction pointer reference), answered as
    /// [`DebugAnswer::Disassembly`].
    pub fn disassemble(&mut self, reference: &str, count: i32) -> Result<Ticket, ToolingError> {
        self.ask(DebugAsk::Disassemble {
            reference: reference.to_owned(),
            count,
        })
    }

    /// Reads memory from a reference, answered as [`DebugAnswer::Memory`].
    pub fn read_memory(
        &mut self,
        reference: &str,
        offset: i64,
        count: i32,
    ) -> Result<Ticket, ToolingError> {
        self.ask(DebugAsk::ReadMemory {
            reference: reference.to_owned(),
            offset,
            count,
        })
    }

    /// Asks where execution can be moved to on a line (from 0), which changes nothing. The answer is
    /// [`DebugAnswer::GotoTargets`].
    pub fn goto_targets(&mut self, path: &str, line: u32) -> Result<Ticket, ToolingError> {
        self.ask(DebugAsk::GotoTargets {
            path: path.to_owned(),
            line,
        })
    }

    /// Moves execution to one of the targets offered, skipping what is between. The answer is
    /// [`DebugAnswer::Moved`].
    pub fn goto_target(
        &mut self,
        found: &DebugGotoTargets,
        target: i32,
    ) -> Result<Ticket, ToolingError> {
        self.ask(DebugAsk::Goto {
            found: found.clone(),
            target,
        })
    }

    /// Runs to a line (from 0) of a file. The answer is [`DebugAnswer::RunToStarted`].
    pub fn run_to(&mut self, path: &str, line: u32) -> Result<Ticket, ToolingError> {
        self.ask(DebugAsk::RunTo {
            path: path.to_owned(),
            line,
        })
    }

    /// Runs to a line of a followed document.
    pub fn run_to_line(&mut self, id: DocumentId, line: u32) -> Result<Ticket, ToolingError> {
        let path = self
            .docs
            .iter()
            .find(|doc| doc.id == id)
            .map(|doc| doc.path.clone())
            .ok_or(ToolingError::UnknownDocument(id))?;
        self.run_to(&path, line)
    }

    /// The next instruction, over calls or into them, where the adapter steps by instruction.
    pub fn step_instruction(&mut self, over: bool) {
        self.backend.step_instruction(over);
    }

    /// Takes on the adapter's own requests named (`runInTerminal`, `startDebugging`). Without this they are
    /// refused and nothing is ever run for the adapter. Call it before [`DebugUi::launch`].
    pub fn route_reverse_requests(&mut self, commands: &[&str]) {
        self.backend.route_reverse_requests(commands);
    }

    /// The next of the adapter's requests that was routed to the host. A `runInTerminal` is read with
    /// [`DebugReverseRequest::run_in_terminal`]. Nothing has been done: the host starts the program (or not)
    /// and answers with [`DebugUi::answer_run_in_terminal`] or [`DebugUi::answer_reverse_request`].
    pub fn take_reverse_request(&mut self) -> Option<DebugReverseRequest> {
        self.backend.take_reverse_request()
    }

    /// Answers a routed request: the body of what was done, or why it was not.
    pub fn answer_reverse_request(
        &mut self,
        seq: i64,
        outcome: Result<serde_json::Value, String>,
    ) -> bool {
        self.backend.answer_reverse_request(seq, outcome)
    }

    /// Answers a `runInTerminal` request with what the host started.
    pub fn answer_run_in_terminal(
        &mut self,
        seq: i64,
        outcome: Result<RunInTerminalOutcome, String>,
    ) -> bool {
        let outcome = outcome.map(|started| {
            let mut body = serde_json::json!({});
            if let Some(id) = started.process_id {
                body["processId"] = serde_json::json!(id);
            }
            if let Some(id) = started.shell_process_id {
                body["shellProcessId"] = serde_json::json!(id);
            }
            body
        });
        self.backend.answer_reverse_request(seq, outcome)
    }

    // -- what is waiting, where it is --------------------------------------------------------------------

    /// The questions asked of the adapter and not answered yet, oldest first.
    pub fn pending(&self) -> Vec<Ticket> {
        let mut tickets: Vec<Ticket> = self.inflight.keys().copied().collect();
        tickets.sort_unstable();
        tickets
    }

    pub fn pending_count(&self) -> usize {
        self.inflight.len()
    }

    pub fn is_pending(&self, ticket: Ticket) -> bool {
        self.inflight.get(&ticket).is_some()
    }

    /// Cancels every question that is waiting, says how many there were.
    pub fn cancel_all(&mut self) -> usize {
        let count = self.inflight.len();
        self.retire_queries();
        count
    }

    /// Why the session could not start or went away. Unlike [`DebugView::failure`] it is there before
    /// the first [`DebugUi::pump`] that sees it.
    pub fn failure(&self) -> Option<String> {
        self.view.failure.clone().or_else(|| {
            if self.launched {
                self.backend.failure()
            } else {
                None
            }
        })
    }

    /// Whether a session was started and has ended (the program exited, the adapter went, it was
    /// stopped), for a host that offers to start another with [`DebugUi::relaunch`].
    pub fn has_ended(&self) -> bool {
        self.launched && matches!(self.backend.state(), DebugState::Ended)
    }

    /// Where the program is stopped, `None` while it runs or when the adapter did not say a file.
    pub fn executing(&self) -> Option<ExecutingLine> {
        let stopped = self.view.stopped.as_ref()?;
        let frame = stopped.frames.first()?;
        let path = frame.file.clone()?;
        let key = path_key(&path);
        Some(ExecutingLine {
            document: self
                .docs
                .iter()
                .find(|doc| doc.key == key)
                .map(|doc| doc.id),
            path,
            line: frame.line,
            frame: frame.id,
            thread: stopped.thread,
        })
    }

    /// The line (from 0) the program is stopped at in a followed document, for the host to mark it.
    pub fn executing_line(&self, id: DocumentId) -> Option<u32> {
        self.executing()
            .filter(|at| at.document == Some(id))
            .map(|at| at.line)
    }

    /// Starts again on a new adapter: the old session is ended and let go of, what the view showed
    /// of it is cleared, and the program is launched with the breakpoints as the editors have them now.
    /// The host supplies the backend (a new process or link). Nothing is started by this crate.
    pub fn relaunch(
        &mut self,
        backend: Box<dyn DebugBackend>,
        options: LaunchOptions,
        editors: &mut dyn EditorSet,
    ) {
        self.replace_backend(backend);
        self.launch(options, editors);
    }

    /// Like [`DebugUi::relaunch`], attaching to a process that is running.
    pub fn reattach(
        &mut self,
        backend: Box<dyn DebugBackend>,
        options: AttachOptions,
        editors: &mut dyn EditorSet,
    ) {
        self.replace_backend(backend);
        self.attach_to_process(options, editors);
    }

    fn replace_backend(&mut self, backend: Box<dyn DebugBackend>) {
        self.retire_queries();
        self.backend.dispose();
        self.backend = backend;
        self.pushed.clear();
        self.launched = false;
    }

    /// Ends the session and lets go of its adapter.
    pub fn dispose(&mut self) {
        self.backend.dispose();
        self.launched = false;
        self.retire_queries();
        self.view.scopes.clear();
        self.view.threads.clear();
        self.view.stopped = None;
        self.view.state = Some(DebugState::Ended);
    }

    // -- moving on ---------------------------------------------------------------------------------

    /// Takes what the adapter answered and said, shows it in the view and in the editors, and
    /// gives the adapter the breakpoints that changed.
    pub fn pump(&mut self, now_ms: u64, editors: &mut dyn EditorSet) {
        self.now_ms = self.now_ms.max(now_ms);
        let answers = self.backend.poll(self.now_ms);
        for _ in 0..MOST_EVENTS_PER_PUMP {
            let Some(event) = self.backend.take_event() else {
                break;
            };
            self.happened(event, editors);
        }
        // Stops and resumes invalidate all frame and variable handles from the previous pause.
        for (ticket, answer) in answers {
            if self.inflight.remove(&ticket).is_some() {
                self.answered(ticket, answer);
            }
        }
        if self.launched {
            let state = self.backend.state();
            if self.view.state != Some(state) {
                self.view.state = Some(state);
                self.event(DebugUiEvent::State(state));
            }
            if self.view.failure.is_none() {
                self.view.failure = self.backend.failure();
            }
            self.push_breakpoints(editors);
        }
    }

    fn answered(&mut self, ticket: Ticket, answer: DebugAnswer) {
        match answer {
            DebugAnswer::Threads(threads) => self.view.threads = threads,
            DebugAnswer::Scopes(scopes) => self.view.scopes = scopes,
            DebugAnswer::ThreadSelected(Some(frames)) => {
                self.view.scopes.clear();
                let thread = self.backend.selected_thread();
                if let Some(stopped) = &mut self.view.stopped {
                    stopped.frames = frames;
                    stopped.thread = thread;
                }
                self.event(DebugUiEvent::Stopped);
            }
            DebugAnswer::ModulesRefreshed(true) => {
                self.view.modules = self.backend.loaded_modules();
            }
            DebugAnswer::ModulesRefreshed(false) | DebugAnswer::ThreadSelected(None) => {}
            other => self.event(DebugUiEvent::Answer {
                ticket,
                answer: other,
            }),
        }
    }

    fn happened(&mut self, event: DebugEvent, editors: &mut dyn EditorSet) {
        match event.kind {
            DebugEventKind::Output => {
                if let Some((category, text)) = event.output() {
                    self.view.output.push(OutputLine {
                        category: category.to_owned(),
                        text: text.to_owned(),
                    });
                }
            }
            DebugEventKind::Stopped => {
                self.retire_queries();
                self.view.scopes.clear();
                self.view.threads.clear();
                let thread = self.backend.selected_thread();
                let frame = event.frames.first().cloned();
                self.view.stopped = Some(StoppedView {
                    reason: event.text,
                    thread,
                    frames: event.frames,
                    exception: event.exception,
                    condition_failed: event.condition_failed,
                });
                self.event(DebugUiEvent::Stopped);
                if self.config.inspect_on_stop {
                    let _ = self.threads();
                    if let Some(frame) = &frame {
                        let _ = self.scopes(frame.id);
                    }
                }
                if self.config.reveal_on_stop {
                    if let Some(frame) = frame {
                        self.reveal(&frame, editors);
                    }
                }
            }
            DebugEventKind::Continued => {
                self.retire_queries();
                self.view.stopped = None;
                self.view.scopes.clear();
                self.event(DebugUiEvent::Continued);
            }
            DebugEventKind::Ended => {
                self.retire_queries();
                self.view.threads.clear();
                self.view.stopped = None;
                self.view.scopes.clear();
                self.view.exit_code = Some(event.exit_code);
                self.event(DebugUiEvent::Ended {
                    exit_code: event.exit_code,
                    why: event.text,
                });
            }
            DebugEventKind::BreakpointsChanged => {
                for doc in &self.docs {
                    let status = self.backend.file_breakpoints(&doc.path);
                    if status.is_empty() {
                        self.view.breakpoints.remove(&doc.path);
                    } else {
                        self.view.breakpoints.insert(doc.path.clone(), status);
                    }
                }
                self.event(DebugUiEvent::BreakpointsChanged);
            }
        }
    }

    // Puts the caret of the document the program stopped in at the line it stopped on
    fn reveal(&mut self, frame: &DebugFrame, editors: &mut dyn EditorSet) {
        let Some(file) = frame.file.as_deref() else {
            return;
        };
        let key = path_key(file);
        let Some(id) = self
            .docs
            .iter()
            .find(|doc| doc.key == key)
            .map(|doc| doc.id)
        else {
            return;
        };
        let Some(editor) = editors.editor_mut(id) else {
            return;
        };
        let line = (frame.line as usize).min(editor.document().line_count().saturating_sub(1));
        editor
            .document_mut()
            .move_to(TextPosition::new(line, 0), false);
        self.event(DebugUiEvent::Revealed {
            document: id,
            line: frame.line,
        });
    }
}

impl std::fmt::Debug for DebugUi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DebugUi")
            .field("state", &self.view.state)
            .field("documents", &self.docs.len())
            .finish()
    }
}
