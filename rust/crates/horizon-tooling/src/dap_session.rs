//! A debug session with no I/O of its own: the whole of the behaviour of
//! Horizon.Tooling's `DebugSession` as a state machine a host drives with the
//! DAP messages it reads and writes. A browser host feeds it from a WebSocket,
//! a native host from a process (the native `DebugSession` is the ready-made one).
//!
//! It does the negotiation (`initialize`, `launch` or `attach`, `initialized`,
//! breakpoints, exception filters, `configurationDone`), goes where it is told
//! (continue, the steps, pause, stop), and when the program stops asks where:
//! the stack of the thread that stopped, a condition, hit count or message to
//! log of the breakpoint it stopped at (gone on from when it is not to stop),
//! what the exception was. What happened queues up for whoever runs the UI to
//! take ([`DebugClient::take_event`]), the way a language server's diagnostics
//! are. Lines are the editor's, counted from 0, the protocol's from 1 is this
//! side's business.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt;

use serde_json::{Value, json};

use crate::bounded::BoundedMap;
use crate::dap::DapMessage;
use crate::dap_modules::{DebugModule, DebugModules, ModulesRefresh};
use crate::json_numbers::json_i32;

mod native;
mod timeline;

pub use timeline::{
    DebugFix, DebugJump, DebugTimeline, HIDL_KIND, MOST_TIMELINE_PAGE, TimelineMarker, TimelineReverse,
    TimelineRing, TimelineTick, TimelineTier, parse_fix, parse_jump, parse_timeline,
};

pub use native::{
    DebugDataBreakpoint, DebugDataBreakpointInfo, DebugGotoTarget, DebugGotoTargets,
    DebugInstruction, DebugInstructionBreakpoint, DebugMemory, DebugReverseRequest,
    MOST_INSTRUCTIONS, MOST_MEMORY_BYTES, MOST_NATIVE_BREAKPOINTS, MOST_REVERSE_REQUESTS,
    MOST_TERMINAL_ARGUMENT_BYTES, MOST_TERMINAL_ARGUMENTS, MOST_TERMINAL_VARIABLES,
    REVERSE_COMMANDS, RunInTerminal, RunInTerminalOutcome, same_instruction_address,
};

/// What kind of debugger netcoredbg is, .NET's, the one a launch goes by when it is not told.
pub const CORECLR: &str = "coreclr";
pub const PYTHON: &str = "debugpy";
pub const LLDB_DAP: &str = "lldb-dap";
/// vscode-js-debug, for programs that run in Node.
pub const NODE: &str = "pwa-node";
/// Delve, for Go.
pub const DELVE: &str = "go";
/// java-debug, which is a part of the Java language server and listens on a port of it.
pub const JAVA: &str = "java";
/// CodeLLDB, for Rust, C and C++, which knows the types of Rust.
pub const CODELLDB: &str = "lldb";

/// What an adapter's answer to a request is for.
pub type DebugRequestId = i64;

/// Where a debugged program is, one call of its stack, the line and column counted from 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugFrame {
    pub id: i32,
    pub name: String,
    pub file: Option<String>,
    pub line: u32,
    pub column: u32,
    pub instruction_pointer_reference: Option<String>,
    /// A source the adapter holds itself (decompiled code), asked for with [`DebugClient::read_source`].
    pub source: Option<DebugSource>,
}

/// A source descriptor. A positive reference needs the adapter's `source` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugSource {
    pub reference: i32,
    pub name: String,
    pub path: Option<String>,
    pub origin: Option<String>,
    pub presentation_hint: Option<String>,
    raw: String,
}

impl DebugSource {
    fn from_json(source: &Value) -> Self {
        let text = |key: &str| source.get(key).and_then(Value::as_str).map(str::to_owned);
        Self {
            reference: json_i32(source.get("sourceReference"), 0).max(0),
            name: text("name").unwrap_or_default(),
            path: text("path"),
            origin: text("origin"),
            presentation_hint: text("presentationHint"),
            raw: source.to_string(),
        }
    }

    fn descriptor(&self) -> Value {
        serde_json::from_str(&self.raw).unwrap_or(Value::Null)
    }
}

/// The text of a source an adapter holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugSourceContent {
    pub source: DebugSource,
    pub text: String,
    pub mime_type: Option<String>,
}

/// A scope of a frame (its locals, its arguments), whose variables are asked for by the reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugScope {
    pub name: String,
    pub reference: i32,
}

/// A variable and what it is, with a reference to ask for what is inside it when there is
/// anything, 0 when not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugVariable {
    pub name: String,
    pub value: String,
    pub type_name: Option<String>,
    pub reference: i32,
    pub read_only: bool,
    pub evaluate_name: Option<String>,
    pub memory_reference: Option<String>,
    pub indexed_variables: Option<i32>,
    pub named_variables: Option<i32>,
}

/// What an expression came to, or what the debugger said when it could not evaluate it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugEvaluation {
    pub value: Option<DebugVariable>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugThread {
    pub id: i32,
    pub name: String,
}

/// An exception a program stopped on, its type's whole name, its message, and its stack as .NET
/// writes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugException {
    pub type_name: String,
    pub message: String,
    pub stack_trace: Option<String>,
    pub unhandled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExceptionFilter {
    pub id: String,
    pub label: String,
    pub description: String,
    pub default: bool,
}

/// A breakpoint's condition that could not be evaluated where it stopped, or came to something
/// that is not true or false. It stops there, the way Visual Studio stops and says the condition
/// failed rather than going on as if it were false.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConditionFailure {
    pub file: String,
    /// Its line as it was asked for, counted from 0.
    pub line: u32,
    pub condition: String,
    /// What the evaluation said went wrong, `None` when it came to something.
    pub error: Option<String>,
    /// What it came to when that was not true or false.
    pub came_to: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugEventKind {
    /// It stopped (a breakpoint, a step, a pause, an exception), the text says why and the frames are where.
    Stopped,
    /// It is going again.
    Continued,
    /// Something it or the debugger wrote, the category (stdout, stderr, console) before a tab in the text.
    Output,
    /// It is over, with the program's exit code when it said one. The text says why it went otherwise.
    Ended,
    /// Breakpoint verification or placement changed.
    BreakpointsChanged,
}

/// What happened in a debug session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugEvent {
    pub kind: DebugEventKind,
    pub text: String,
    pub frames: Vec<DebugFrame>,
    pub exit_code: i32,
    pub exception: Option<DebugException>,
    pub condition_failed: Option<ConditionFailure>,
    /// Whose script it is, when a game stopped.
    pub entity: Option<DebugEntity>,
}

/// An entity of a running game, with the number the game's bridge has for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugEntity {
    pub id: u64,
    pub name: String,
}

impl DebugEvent {
    fn new(kind: DebugEventKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            frames: Vec::new(),
            exit_code: 0,
            exception: None,
            condition_failed: None,
            entity: None,
        }
    }

    /// For an [`DebugEventKind::Output`], the category and the text split at the tab.
    pub fn output(&self) -> Option<(&str, &str)> {
        (self.kind == DebugEventKind::Output)
            .then(|| self.text.split_once('\t'))
            .flatten()
    }
}

/// Where a debug session is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugState {
    Starting,
    Running,
    Stopped,
    Ended,
}

/// How a breakpoint's hit count decides it, Visual Studio's three.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitKind {
    /// On that hit and no other.
    Equal,
    /// On that hit and every one after.
    AtLeast,
    /// On every hit that is a multiple of it.
    MultipleOf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HitCondition {
    pub kind: HitKind,
    pub count: u32,
}

impl HitCondition {
    /// Whether a hit, counted from 1, is one it stops on.
    pub fn stops(&self, hit: u32) -> bool {
        match self.kind {
            HitKind::Equal => hit == self.count,
            HitKind::AtLeast => hit >= self.count,
            HitKind::MultipleOf => self.count > 0 && hit % self.count == 0,
        }
    }
}

/// The way DAP's `hitCondition` writes it, VS Code's (5, >=5, %5).
impl fmt::Display for HitCondition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            HitKind::Equal => write!(f, "{}", self.count),
            HitKind::AtLeast => write!(f, ">={}", self.count),
            HitKind::MultipleOf => write!(f, "%{}", self.count),
        }
    }
}

/// A breakpoint on a line counted from 0, with what can be said of it the way Visual Studio's can:
/// a condition it only stops on when it is true, a hit count, and a message to log instead of
/// stopping, with {expressions} in it evaluated.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DebugBreakpoint {
    pub line: u32,
    pub condition: Option<String>,
    pub hits: Option<HitCondition>,
    pub log_message: Option<String>,
}

impl DebugBreakpoint {
    pub fn at(line: u32) -> Self {
        Self {
            line,
            ..Self::default()
        }
    }

    fn is_plain(&self) -> bool {
        self.condition.is_none() && self.hits.is_none() && self.log_message.is_none()
    }
}

/// The debugger's verification status for a file breakpoint, lines counted from 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileBreakpointStatus {
    pub requested_line: u32,
    pub bound_line: u32,
    pub id: i32,
    pub verified: bool,
    pub message: Option<String>,
}

/// A piece of a message to log, its text or an expression from between its braces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogPart {
    pub text: String,
    pub evaluated: bool,
}

/// A message to log cut into its text and the expressions in braces; `{{` and `}}` are braces of their own.
pub fn log_parts(message: &str) -> Vec<LogPart> {
    let chars: Vec<char> = message.chars().collect();
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if (c == '{' || c == '}') && chars.get(i + 1) == Some(&c) {
            text.push(c);
            i += 2;
            continue;
        }
        let close = if c == '{' {
            (i + 1..chars.len()).find(|&j| chars[j] == '}')
        } else {
            None
        };
        let Some(close) = close else {
            text.push(c);
            i += 1;
            continue;
        };
        if !text.is_empty() {
            parts.push(LogPart {
                text: std::mem::take(&mut text),
                evaluated: false,
            });
        }
        let expression: String = chars[i + 1..close].iter().collect();
        let expression = expression.trim();
        if !expression.is_empty() {
            parts.push(LogPart {
                text: expression.to_owned(),
                evaluated: true,
            });
        }
        i = close + 1;
    }
    if !text.is_empty() {
        parts.push(LogPart {
            text,
            evaluated: false,
        });
    }
    parts
}

/// A program to launch under the debugger.
#[derive(Debug, Clone)]
pub struct LaunchOptions {
    /// What kind of debugger it is, the type of its launch ([`CORECLR`], [`PYTHON`], [`LLDB_DAP`]).
    pub kind: String,
    /// netcoredbg takes a .dll and runs it with dotnet, lldb-dap a program of the machine's own.
    pub program: String,
    pub arguments: Vec<String>,
    pub working_directory: String,
    /// What is put in the program's environment over what it would have anyway.
    pub environment: Vec<(String, String)>,
    /// A file what the program writes goes to, for a debugger that does not say it (lldb-dap on Windows).
    pub output: Option<String>,
    /// For debugpy, the interpreter to run with.
    pub interpreter: Option<String>,
    /// For debugpy, a module to run instead of a program.
    pub module: Option<String>,
    /// Native user-code filtering.
    pub just_my_code: bool,
    /// For [`CODELLDB`], a program written in Rust, whose texts, lists and enums it then shows as such.
    pub rust: bool,
    /// What only this kind of debugger takes, such as the `runtimeArgs` of [`NODE`] or the `mode` of [`DELVE`]. It goes into the
    /// launch as it is, over anything of the same name, and `null` takes that out. A `request` of `attach` makes it one.
    pub more: Vec<(String, Value)>,
}

impl LaunchOptions {
    pub fn new(program: impl Into<String>, working_directory: impl Into<String>) -> Self {
        Self {
            kind: CORECLR.to_owned(),
            program: program.into(),
            arguments: Vec::new(),
            working_directory: working_directory.into(),
            environment: Vec::new(),
            output: None,
            interpreter: None,
            module: None,
            just_my_code: true,
            rust: false,
            more: Vec::new(),
        }
    }

    /// The arguments of the `launch` that the adapter gets. `in_terminal` says whether the client gives the program a terminal.
    #[must_use]
    pub fn into_launch(self, in_terminal: bool) -> Value {
        let options = self;
        let kind = options.kind.clone();
        let args = options.arguments.clone();
        let mut launch = if kind == CORECLR || kind == PYTHON {
            json!({
                "name": "Horizon", "type": kind, "request": "launch",
                "program": options.program, "args": args, "cwd": options.working_directory,
                "stopAtEntry": false, "console": "internalConsole", "justMyCode": options.just_my_code
            })
        } else {
            json!({
                "name": "Horizon", "type": kind, "request": "launch",
                "program": options.program, "args": args, "cwd": options.working_directory,
                "stopOnEntry": false
            })
        };
        if kind == CORECLR {
            launch["enableStepFiltering"] = json!(options.just_my_code);
        }
        if kind == HIDL_KIND {
            // Keep fast scripts alive at their final step so the F7 execution heatmap,
            // inline values, and time-travel scrubber remain inspectable on screen. The heat itself is
            // asked for when it is shown: counting it at every stop would hold up stepping.
            launch["keepAliveOnExit"] = json!(true);
        }
        if kind == PYTHON {
            let object = launch.as_object_mut().expect("a launch is an object");
            object.remove("stopAtEntry");
            if let Some(module) = &options.module {
                object.remove("program");
                object.insert("module".into(), json!(module));
            }
            object.insert("stopOnEntry".into(), json!(false));
            // In a terminal it is seen as it is written, and there a program can also ask for something.
            object.insert("redirectOutput".into(), json!(!in_terminal));
            if let Some(interpreter) = &options.interpreter {
                object.insert("python".into(), json!([interpreter]));
            }
        }
        if kind == CODELLDB {
            // In the console an expression is meant, a command of LLDB begins with "/cmd".
            launch["_adapterSettings"] = json!({ "consoleMode": "evaluate" });
            if options.rust {
                launch["sourceLanguages"] = json!(["rust"]);
            }
        }
        if [CODELLDB, PYTHON, JAVA].contains(&kind.as_str()) {
            // Without a terminal what the program writes comes out of the pipes of the debugger.
            launch["console"] = json!(if in_terminal { "integratedTerminal" } else { "internalConsole" });
        }
        // The others take variables as an object, lldb-dap as NAME=value lines
        if !options.environment.is_empty() {
            launch["env"] = if [CORECLR, PYTHON, CODELLDB, NODE, DELVE, JAVA].contains(&kind.as_str()) {
                Value::Object(
                    options
                        .environment
                        .iter()
                        .map(|(k, v)| (k.clone(), json!(v)))
                        .collect(),
                )
            } else {
                Value::Array(
                    options
                        .environment
                        .iter()
                        .map(|(k, v)| json!(format!("{k}={v}")))
                        .collect(),
                )
            };
        }
        if kind == NODE {
            launch["console"] = json!("internalConsole");
            // Everything it writes, not only what goes through `console`.
            launch["outputCapture"] = json!("std");
            launch["skipFiles"] = json!(["<node_internals>/**"]);
            // Many packages name maps that they don't bring along. Each would be a line of the console.
            launch["resolveSourceMapLocations"] = json!(["**", "!**/node_modules/**"]);
        }
        // What it writes into a file, stdin left as it is and stdout and stderr both there
        if let Some(output) = &options.output {
            launch["stdio"] = json!([null, output, output]);
        }
        for (name, value) in options.more {
            match value {
                Value::Null => _ = launch.as_object_mut().and_then(|launch| launch.remove(&name)),
                value => launch[name] = value,
            }
        }
        launch
    }
}

/// A program that is running already, to put the debugger on.
#[derive(Debug, Clone)]
pub struct AttachOptions {
    pub kind: String,
    pub process_id: u32,
    pub just_my_code: bool,
    /// For a program that is its own adapter: it may still be loading, so its first answer is waited
    /// for as long as the connection stands, not for [`CONFIGURE_TIMEOUT_MS`]. The connection may
    /// have been one of an earlier session, so what comes before that answer is not for this one.
    pub patient: bool,
}

impl AttachOptions {
    pub fn new(process_id: u32) -> Self {
        Self {
            kind: CORECLR.to_owned(),
            process_id,
            just_my_code: true,
            patient: false,
        }
    }
}

/// A breakpoint on a function by name, and what the adapter said of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugFunctionBreakpoint {
    pub name: String,
    /// The adapter's id for it, -1 when it gave none.
    pub id: i32,
    pub verified: bool,
    pub message: Option<String>,
    pub file: Option<String>,
    /// Where it is, from 0. -1 until the adapter says.
    pub line: i32,
}

impl DebugFunctionBreakpoint {
    fn from_json(name: &str, point: Option<&Value>) -> Self {
        let get = |key: &str| point.and_then(|p| p.get(key));
        Self {
            name: name.to_owned(),
            id: json_i32(get("id"), -1),
            verified: get("verified").and_then(Value::as_bool) == Some(true),
            message: get("message").and_then(Value::as_str).map(str::to_owned),
            file: get("source")
                .and_then(|source| source.get("path"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            line: json_i32(get("line"), 0) - 1,
        }
    }
}

/// The most function breakpoints kept.
pub const MOST_FUNCTION_BREAKPOINTS: usize = 1_024;

/// What a request the host made came to.
#[derive(Debug, Clone, PartialEq)]
pub enum DebugAnswer {
    Threads(Vec<DebugThread>),
    Scopes(Vec<DebugScope>),
    Variables(Vec<DebugVariable>),
    Evaluated(DebugEvaluation),
    /// What an expression evaluated in the console came to, or what the debugger said.
    Console(String),
    Source(DebugSourceContent),
    /// The stack of the thread that was selected, `None` when it went stale first.
    ThreadSelected(Option<Vec<DebugFrame>>),
    /// The modules were asked for. True when they were taken in, false when a newer request or the
    /// end of the session made the answer stale.
    ModulesRefreshed(bool),
    /// Whether a variable can be broken on, `None` when the program went on first.
    DataBreakpointInfo(Option<DebugDataBreakpointInfo>),
    /// The data breakpoints were placed (true) or could not be.
    DataBreakpointsSet(bool),
    /// The instruction breakpoints were placed (true) or could not be.
    InstructionBreakpointsSet(bool),
    /// The instructions disassembled, `None` when the program went on first.
    Disassembly(Option<Vec<DebugInstruction>>),
    /// A block of memory, `None` when it could not be asked or the program went on first.
    Memory(Option<DebugMemory>),
    /// Where execution can be moved to on a line, `None` when the program went on first.
    GotoTargets(Option<DebugGotoTargets>),
    /// Whether execution was moved.
    Moved(bool),
    /// Where a HIDL session is in time (`hidl/timeline`).
    Timeline(DebugTimeline),
    /// What an adapter's own request (`hidl/jumpToTick`, `hidl/fixAndResume`, ...) answered with.
    Custom { command: String, body: Value },
    /// Whether the program went on to the line it was to run to.
    RunToStarted(bool),
    Done,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DebugReply {
    pub id: DebugRequestId,
    pub answer: DebugAnswer,
}

#[derive(Debug, Clone)]
struct Placed {
    wanted: DebugBreakpoint,
    id: i32,
    verified: bool,
    line: u32,
    message: Option<String>,
    answered: bool,
}

impl Placed {
    fn new(wanted: DebugBreakpoint) -> Self {
        Self {
            line: wanted.line,
            wanted,
            id: -1,
            verified: false,
            message: None,
            answered: false,
        }
    }

    fn status(&self) -> FileBreakpointStatus {
        FileBreakpointStatus {
            requested_line: self.wanted.line,
            bound_line: self.line,
            id: self.id,
            verified: self.verified,
            message: self.message.clone(),
        }
    }
}

#[derive(Debug)]
struct FileBreakpoints {
    generation: u64,
    placed: Vec<Placed>,
}

// What the host was told, kept while the stack and the breakpoint's conditions are worked out
#[derive(Debug, Clone)]
struct StopContext {
    epoch: u64,
    thread: i32,
    reason: String,
    text: Option<String>,
    entity: Option<DebugEntity>,
    frames: Vec<DebugFrame>,
    breakpoint: Option<DebugBreakpoint>,
    failure: Option<ConditionFailure>,
    log: Vec<LogPart>,
    log_at: usize,
    said: String,
    // The adapter says a function breakpoint was hit, so no condition or hit count is its to judge
    function_hit: bool,
}

#[derive(Debug, Clone)]
enum Kind {
    Initialize,
    Launch,
    SetBreakpoints {
        key: String,
        generation: u64,
    },
    SetExceptions,
    ConfigurationDone,
    Disconnect,
    StopStack(u64),
    StopCondition(u64),
    StopLog(u64),
    StopException(u64),
    Go {
        command: String,
        epoch: u64,
    },
    Quiet,
    PauseThreads(u64),
    Pause,
    Threads,
    SelectThread {
        thread: i32,
        epoch: u64,
    },
    Scopes,
    Variables,
    Evaluate {
        expression: String,
    },
    EvaluateConsole,
    Change,
    Source(DebugSource),
    Modules(ModulesRefresh),
    SetFunctions(Vec<String>),
    DataInfo {
        epoch: u64,
        selection: u64,
        name: String,
    },
    SetRows {
        host: i64,
        family: native::Family,
        wanted: Vec<native::Row>,
    },
    Disassemble {
        epoch: u64,
        selection: u64,
    },
    Memory {
        epoch: u64,
        selection: u64,
        count: i32,
    },
    GotoTargets {
        epoch: u64,
        selection: u64,
        request: u64,
        thread: i32,
        line: u32,
    },
    Goto,
    Timeline,
    Custom {
        command: String,
    },
}

#[derive(Debug)]
struct Pending {
    kind: Kind,
}

/// The most breakpoints whose hits are counted. Past it the counts of the oldest are let go.
pub const MOST_HIT_COUNTS: usize = 65_536;
/// The most events kept for the host to take. Past it output goes first, then the oldest event.
pub const MOST_KEPT_EVENTS: usize = 16_384;
/// The most answers kept for the host to take. Past it the oldest are dropped.
pub const MOST_KEPT_REPLIES: usize = 4_096;
/// The most requests of the host's that wait for the adapter. Past it the oldest is failed.
pub const MOST_PENDING_REQUESTS: usize = 1_024;

/// How long the adapter has to say it is ready for the breakpoints.
pub const CONFIGURE_TIMEOUT_MS: u64 = 20_000;
/// How long a disconnect waits for the adapter to acknowledge it.
pub const DISCONNECT_TIMEOUT_MS: u64 = 3_000;

#[derive(Debug)]
pub struct DebugClient {
    state: DebugState,
    failed: Option<String>,
    capabilities: Value,
    adapter_kind: String,
    pauses_process: bool,
    terminate_debuggee: bool,
    next_seq: i64,
    pending: HashMap<i64, Pending>,
    outbox: VecDeque<DapMessage>,
    events: VecDeque<DebugEvent>,
    replies: VecDeque<DebugReply>,
    breakpoints: HashMap<String, FileBreakpoints>,
    generation: u64,
    hits: BoundedMap<(String, u32), u32>,
    modules: DebugModules,
    function_names: Vec<String>,
    placed_functions: Vec<DebugFunctionBreakpoint>,
    initial_functions: Vec<String>,
    exception_selection: HashSet<String>,
    exception_choice: BTreeMap<String, bool>,
    // handshake
    request: Option<(String, Value)>,
    initial_breakpoints: Vec<(String, Vec<DebugBreakpoint>)>,
    initialized_event: bool,
    configured: bool,
    launch_answered: bool,
    configuration_answered: bool,
    configure_deadline: Option<u64>,
    /// Nothing counts before the first answer, see [`AttachOptions::patient`].
    awaits_greeting: bool,
    disconnect_deadline: Option<u64>,
    now_ms: u64,
    // running
    epoch: u64,
    stopped_thread: i32,
    last_stopped: Option<DebugEvent>,
    stop: Option<StopContext>,
    selection: u64,
    pausing: bool,
    process_id: u32,
    ended: bool,
    native: native::Native,
}

impl Default for DebugClient {
    fn default() -> Self {
        Self::new()
    }
}

impl DebugClient {
    pub fn new() -> Self {
        Self {
            state: DebugState::Starting,
            failed: None,
            capabilities: Value::Null,
            adapter_kind: String::new(),
            pauses_process: false,
            terminate_debuggee: true,
            next_seq: 0,
            pending: HashMap::new(),
            outbox: VecDeque::new(),
            events: VecDeque::new(),
            replies: VecDeque::new(),
            breakpoints: HashMap::new(),
            generation: 0,
            hits: BoundedMap::new(MOST_HIT_COUNTS),
            modules: DebugModules::new(),
            function_names: Vec::new(),
            placed_functions: Vec::new(),
            initial_functions: Vec::new(),
            exception_selection: HashSet::new(),
            exception_choice: BTreeMap::new(),
            request: None,
            initial_breakpoints: Vec::new(),
            initialized_event: false,
            configured: false,
            launch_answered: false,
            configuration_answered: false,
            configure_deadline: None,
            awaits_greeting: false,
            disconnect_deadline: None,
            now_ms: 0,
            epoch: 0,
            stopped_thread: -1,
            last_stopped: None,
            stop: None,
            selection: 0,
            pausing: false,
            process_id: 0,
            ended: false,
            native: native::Native::new(),
        }
    }

    pub fn state(&self) -> DebugState {
        self.state
    }

    /// What went wrong starting it, `None` while nothing did.
    pub fn failed(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    /// The process id of the program once known from the `process` event or [`DebugClient::attach`], else 0.
    pub fn process_id(&self) -> u32 {
        self.process_id
    }

    pub fn selected_thread(&self) -> i32 {
        self.stopped_thread
    }

    /// Whether ending the session also ends its program. False for an externally started process.
    pub fn terminates_debuggee_on_stop(&self) -> bool {
        self.terminate_debuggee
    }

    pub fn set_terminates_debuggee_on_stop(&mut self, terminate: bool) {
        self.terminate_debuggee = terminate;
    }

    /// Whether the adapter said it can do something, a capability of DAP's by its name.
    pub fn can(&self, capability: &str) -> bool {
        self.capabilities.get(capability).and_then(Value::as_bool) == Some(true)
    }

    pub fn can_set_variable(&self) -> bool {
        self.can("supportsSetVariable")
    }

    pub fn can_set_expression(&self) -> bool {
        self.can("supportsSetExpression")
    }

    pub fn exception_filters(&self) -> Vec<ExceptionFilter> {
        self.capabilities
            .get("exceptionBreakpointFilters")
            .and_then(Value::as_array)
            .map(|filters| {
                filters
                    .iter()
                    .filter_map(|filter| {
                        let id = filter
                            .get("filter")
                            .and_then(Value::as_str)
                            .filter(|id| !id.is_empty())?;
                        let text =
                            |key: &str| filter.get(key).and_then(Value::as_str).map(str::to_owned);
                        Some(ExceptionFilter {
                            id: id.to_owned(),
                            label: text("label").unwrap_or_else(|| id.to_owned()),
                            description: text("description").unwrap_or_default(),
                            default: filter.get("default").and_then(Value::as_bool) == Some(true),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn breaks_on_exception(&self, filter: &str) -> bool {
        self.exception_selection.contains(filter)
    }

    /// The exception filters to break on or not when the session is configured, by id. One that
    /// isn't among them is as the adapter has it. Set before [`DebugClient::launch`].
    pub fn choose_exception_filters(&mut self, choice: BTreeMap<String, bool>) {
        self.exception_choice = choice;
    }

    // -- what goes out and what comes back ---------------------------------------

    pub fn drain_outbox(&mut self) -> Vec<DapMessage> {
        self.outbox.drain(..).collect()
    }

    /// What happened, oldest first.
    pub fn take_event(&mut self) -> Option<DebugEvent> {
        self.events.pop_front()
    }

    pub fn take_replies(&mut self) -> Vec<DebugReply> {
        self.replies.drain(..).collect()
    }

    /// Retire a host query. Adapter support controls wire cancellation, never late reply delivery.
    /// Lifecycle and breakpoint requests belong to the state machine and cannot be cancelled here.
    pub fn cancel(&mut self, id: DebugRequestId) -> bool {
        if !self.pending.get(&id).is_some_and(|p| {
            matches!(
                p.kind,
                Kind::Threads
                    | Kind::Scopes
                    | Kind::Variables
                    | Kind::Evaluate { .. }
                    | Kind::EvaluateConsole
                    | Kind::SelectThread { .. }
                    | Kind::Source(_)
                    | Kind::DataInfo { .. }
                    | Kind::Disassemble { .. }
                    | Kind::Memory { .. }
                    | Kind::GotoTargets { .. }
            )
        }) {
            return false;
        }
        self.pending.remove(&id);
        let queued = self.outbox.len();
        self.outbox.retain(|m| m.seq != id);
        if queued == self.outbox.len() && self.can("supportsCancelRequest") {
            self.next_seq += 1;
            self.outbox.push_back(DapMessage::request(
                self.next_seq,
                "cancel",
                Some(json!({"requestId":id})),
            ));
        }
        self.reply(id, DebugAnswer::Failed("Request canceled".to_owned()));
        true
    }

    fn send(&mut self, kind: Kind, command: &str, arguments: Option<Value>) -> i64 {
        if self.pending.len() >= MOST_PENDING_REQUESTS {
            // The oldest request of the host's that the adapter never answered gives way
            let oldest = self
                .pending
                .iter()
                .filter(|(_, p)| {
                    matches!(
                        p.kind,
                        Kind::Threads
                            | Kind::Scopes
                            | Kind::Variables
                            | Kind::Evaluate { .. }
                            | Kind::EvaluateConsole
                            | Kind::Change
                            | Kind::Source(_)
                            | Kind::Modules(_)
                            | Kind::DataInfo { .. }
                            | Kind::Disassemble { .. }
                            | Kind::Memory { .. }
                            | Kind::GotoTargets { .. }
                            | Kind::Timeline
                            | Kind::Custom { .. }
                    )
                })
                .map(|(seq, _)| *seq)
                .min();
            if let Some(oldest) = oldest {
                self.pending.remove(&oldest);
                self.reply(
                    oldest,
                    DebugAnswer::Failed("The debug adapter timed out.".to_owned()),
                );
            }
        }
        self.next_seq += 1;
        let seq = self.next_seq;
        self.pending.insert(seq, Pending { kind });
        self.outbox
            .push_back(DapMessage::request(seq, command, arguments));
        seq
    }

    fn event(&mut self, event: DebugEvent) {
        if self.events.len() >= MOST_KEPT_EVENTS {
            let output = self
                .events
                .iter()
                .position(|kept| kept.kind == DebugEventKind::Output);
            match output {
                Some(index) => {
                    self.events.remove(index);
                }
                None => {
                    self.events.pop_front();
                }
            }
        }
        self.events.push_back(event);
    }

    /// What the program wrote itself, for a debugger that doesn't report it.
    pub fn program_wrote(&mut self, category: &str, text: &str) {
        if !text.is_empty() {
            self.output(category, text);
        }
    }

    fn output(&mut self, category: &str, text: &str) {
        self.event(DebugEvent::new(
            DebugEventKind::Output,
            format!("{category}\t{text}"),
        ));
    }

    fn reply(&mut self, id: i64, answer: DebugAnswer) -> i64 {
        if self.replies.len() >= MOST_KEPT_REPLIES {
            self.replies.pop_front();
        }
        self.replies.push_back(DebugReply { id, answer });
        id
    }

    // A request of the host's that has nothing to ask because the session is over
    fn answered_now(&mut self, answer: DebugAnswer) -> i64 {
        self.next_seq += 1;
        let id = self.next_seq;
        self.reply(id, answer)
    }

    // -- starting ----------------------------------------------------------------------

    fn initialize(&mut self, kind: &str, now_ms: u64) {
        self.now_ms = self.now_ms.max(now_ms);
        self.configure_deadline = Some(self.now_ms + CONFIGURE_TIMEOUT_MS);
        self.adapter_kind = kind.to_owned();
        self.pauses_process = kind == LLDB_DAP || kind == CODELLDB;
        let mut arguments = json!({
            "clientID": "horizon",
            "clientName": "Horizon",
            "adapterID": kind,
            "linesStartAt1": true,
            "columnsStartAt1": true,
            "pathFormat": "path",
            "supportsVariableType": true,
            "supportsMemoryReferences": true,
            "supportsVariablePaging": true
        });
        // The adapter is told the client can do what the host took on, and nothing else
        if self.native.routes("runInTerminal") {
            arguments["supportsRunInTerminalRequest"] = json!(true);
        }
        if self.native.routes("startDebugging") {
            arguments["supportsStartDebuggingRequest"] = json!(true);
        }
        self.send(Kind::Initialize, "initialize", Some(arguments));
    }

    /// Launches a program under the debugger, with its breakpoints (file, then lines counted from
    /// 0). What goes out is [`DebugClient::drain_outbox`]; the session is running when
    /// [`DebugClient::state`] says so, or it failed ([`DebugClient::failed`]).
    pub fn launch(
        &mut self,
        options: LaunchOptions,
        breakpoints: Vec<(String, Vec<DebugBreakpoint>)>,
        now_ms: u64,
    ) {
        let kind = options.kind.clone();
        let launch = options.into_launch(self.native.routes("runInTerminal"));
        // Some programs run already and only wait for the debugger. Their options say so.
        let request = launch["request"].as_str().unwrap_or("launch").to_owned();
        self.request = Some((request, launch));
        self.initial_breakpoints = breakpoints;
        self.initialize(&kind, now_ms);
    }

    /// Puts the debugger on a program that is running already, by its process id. A test host
    /// started with `VSTEST_HOST_DEBUG` waits for this before it runs a test. Ending the session
    /// ends the program unless [`DebugClient::set_terminates_debuggee_on_stop`] says not.
    pub fn attach(
        &mut self,
        options: AttachOptions,
        breakpoints: Vec<(String, Vec<DebugBreakpoint>)>,
        now_ms: u64,
    ) {
        if options.process_id > 0 {
            self.process_id = options.process_id;
        }
        let mut attach = json!({
            "name": "Horizon", "type": options.kind, "request": "attach",
            "processId": options.process_id, "justMyCode": options.just_my_code
        });
        if options.kind == CORECLR {
            attach["enableStepFiltering"] = json!(options.just_my_code);
        }
        self.request = Some(("attach".to_owned(), attach));
        self.initial_breakpoints = breakpoints;
        self.initialize(&options.kind.clone(), now_ms);
        if options.patient {
            self.configure_deadline = None;
            self.awaits_greeting = true;
        }
    }

    // The adapter is ready for the breakpoints (it said initialized, or answered launch without)
    fn configure(&mut self) {
        if self.configured || self.state == DebugState::Ended {
            return;
        }
        self.configured = true;
        for (file, set) in std::mem::take(&mut self.initial_breakpoints) {
            self.send_breakpoints(&file, set);
        }
        let functions = std::mem::take(&mut self.initial_functions);
        if !functions.is_empty() && self.can("supportsFunctionBreakpoints") {
            self.send_function_breakpoints(functions);
        }
        self.configure_exceptions();
        self.send(Kind::ConfigurationDone, "configurationDone", None);
    }

    fn configure_exceptions(&mut self) {
        let filters = self.exception_filters();
        if filters.is_empty() {
            return;
        }
        let wanted = |f: &&ExceptionFilter| *self.exception_choice.get(&f.id).unwrap_or(&f.default);
        let selected = filters.iter().filter(wanted).map(|f| f.id.clone()).collect();
        self.send_exception_filters(selected);
    }

    fn send_exception_filters(&mut self, mut selected: Vec<String>) {
        selected.sort();
        selected.dedup();
        self.exception_selection = selected.iter().cloned().collect();
        self.send(
            Kind::SetExceptions,
            "setExceptionBreakpoints",
            Some(json!({ "filters": selected })),
        );
    }

    /// The function breakpoints to place when the session starts, before it is running.
    pub fn set_initial_function_breakpoints(&mut self, names: &[String]) {
        self.initial_functions = clean_function_names(names);
    }

    /// Replaces the function breakpoints with those named. An error when the adapter has none, or
    /// there are too many.
    pub fn set_function_breakpoints(&mut self, names: &[String]) -> Result<(), String> {
        if self.state == DebugState::Starting && !self.configured {
            self.set_initial_function_breakpoints(names);
            return Ok(());
        }
        if !self.can("supportsFunctionBreakpoints") {
            return Err("The debugger doesn't support function breakpoints.".to_owned());
        }
        if self.state == DebugState::Ended {
            return Ok(());
        }
        let wanted = clean_function_names(names);
        if wanted.len() >= MOST_FUNCTION_BREAKPOINTS {
            return Err("Too many function breakpoints.".to_owned());
        }
        self.send_function_breakpoints(wanted);
        Ok(())
    }

    /// What the adapter said of the function breakpoint of a name.
    pub fn function_breakpoint(&self, name: &str) -> Option<&DebugFunctionBreakpoint> {
        self.placed_functions
            .iter()
            .find(|point| point.name == name)
    }

    pub fn function_breakpoints(&self) -> &[DebugFunctionBreakpoint] {
        &self.placed_functions
    }

    fn send_function_breakpoints(&mut self, wanted: Vec<String>) {
        let mut list: Vec<Value> = wanted.iter().map(|name| json!({ "name": name })).collect();
        // lldb on Windows has no C++ throw filter of its own, a breakpoint on the throwing function stands in
        if cfg!(windows)
            && self.pauses_process
            && self.exception_selection.contains("cpp_throw")
            && !wanted.iter().any(|name| name == "_CxxThrowException")
        {
            list.push(json!({ "name": "_CxxThrowException" }));
        }
        self.send(
            Kind::SetFunctions(wanted),
            "setFunctionBreakpoints",
            Some(json!({ "breakpoints": list })),
        );
    }

    fn functions_answered(&mut self, wanted: Vec<String>, body: Option<&Value>) {
        let said = body
            .and_then(|b| b.get("breakpoints"))
            .and_then(Value::as_array);
        self.placed_functions = wanted
            .iter()
            .enumerate()
            .map(|(index, name)| {
                DebugFunctionBreakpoint::from_json(name, said.and_then(|list| list.get(index)))
            })
            .collect();
        self.function_names = wanted;
        self.event(DebugEvent::new(DebugEventKind::BreakpointsChanged, ""));
    }

    // A function breakpoint the debugger verified, rejected or moved
    fn function_moved(&mut self, point: Option<&Value>) {
        let Some(point) = point else { return };
        let id = json_i32(point.get("id"), -1);
        if id < 0 {
            return;
        }
        let mut changed = false;
        for one in self.placed_functions.iter_mut().filter(|one| one.id == id) {
            let updated = DebugFunctionBreakpoint::from_json(&one.name, Some(point));
            one.verified = updated.verified;
            one.message = updated.message;
            one.file = updated.file.or(one.file.take());
            if updated.line >= 0 {
                one.line = updated.line;
            }
            changed = true;
        }
        if changed {
            self.event(DebugEvent::new(DebugEventKind::BreakpointsChanged, ""));
        }
    }

    /// Chooses which exception filters to break on while the session runs. An error for a filter
    /// the debugger does not offer.
    pub fn set_exception_breakpoints(&mut self, filters: &[String]) -> Result<(), String> {
        if self.state == DebugState::Ended {
            return Ok(());
        }
        let available: HashSet<String> =
            self.exception_filters().into_iter().map(|f| f.id).collect();
        if let Some(unknown) = filters.iter().find(|filter| !available.contains(*filter)) {
            return Err(format!(
                "The debugger has no exception filter {unknown}."
            ));
        }
        self.send_exception_filters(filters.to_vec());
        Ok(())
    }

    // -- breakpoints -------------------------------------------------------------------

    /// The breakpoints of a file, lines counted from 0, all of them (an empty list takes them all
    /// away). Before the session is going they are given to launch instead.
    pub fn set_breakpoints(&mut self, file: &str, set: Vec<DebugBreakpoint>) {
        // Not ready for them yet: they go with the ones the session began with.
        if self.state == DebugState::Starting && !self.configured {
            self.initial_breakpoints
                .retain(|(name, _)| !name.eq_ignore_ascii_case(file));
            if !set.is_empty() {
                self.initial_breakpoints.push((file.to_owned(), set));
            }
            return;
        }
        self.send_breakpoints(file, set);
    }

    fn send_breakpoints(&mut self, file: &str, set: Vec<DebugBreakpoint>) {
        if self.state == DebugState::Ended {
            return;
        }
        let set = self.with_run_target(file, set);
        self.generation += 1;
        let generation = self.generation;
        let key = file.to_lowercase();
        let debugger_conditions = self.can("supportsConditionalBreakpoints");
        let debugger_logs = self.can("supportsLogPoints");
        let list: Vec<Value> = set
            .iter()
            .map(|one| {
                let mut breakpoint = json!({ "line": one.line + 1 });
                if let Some(condition) = one
                    .condition
                    .as_deref()
                    .filter(|c| !c.is_empty())
                    .filter(|_| debugger_conditions)
                {
                    breakpoint["condition"] = json!(condition);
                }
                if let Some(log) = one
                    .log_message
                    .as_deref()
                    .filter(|l| !l.is_empty())
                    .filter(|_| debugger_logs)
                {
                    breakpoint["logMessage"] = json!(log);
                }
                breakpoint
            })
            .collect();
        let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
        self.breakpoints.insert(
            key.clone(),
            FileBreakpoints {
                generation,
                placed: set.into_iter().map(Placed::new).collect(),
            },
        );
        self.send(
            Kind::SetBreakpoints { key, generation },
            "setBreakpoints",
            Some(json!({ "source": { "path": as_the_system_writes(file), "name": name }, "breakpoints": list })),
        );
    }

    /// The debugger's verification status for a file breakpoint on a line, `None` before it answered.
    pub fn breakpoint_status(&self, file: &str, line: u32) -> Option<FileBreakpointStatus> {
        self.breakpoints
            .get(&file.to_lowercase())?
            .placed
            .iter()
            .find(|one| one.wanted.line == line)
            .filter(|one| one.answered)
            .map(Placed::status)
    }

    /// Every answered file breakpoint status of a file.
    pub fn file_breakpoints(&self, file: &str) -> Vec<FileBreakpointStatus> {
        self.breakpoints
            .get(&file.to_lowercase())
            .map(|set| {
                set.placed
                    .iter()
                    .filter(|one| one.answered)
                    .map(Placed::status)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// How many times a breakpoint has been hit this session (its condition true each time).
    pub fn hits_of(&self, file: &str, line: u32) -> u32 {
        self.hits
            .get(&(file.to_lowercase(), line))
            .copied()
            .unwrap_or(0)
    }

    fn breakpoint_answered(&mut self, key: &str, generation: u64, body: Option<&Value>) {
        let starting = self.state == DebugState::Starting;
        let Some(set) = self
            .breakpoints
            .get_mut(key)
            .filter(|set| set.generation == generation)
        else {
            return;
        };
        let Some(said) = body
            .and_then(|b| b.get("breakpoints"))
            .and_then(Value::as_array)
        else {
            return;
        };
        let mut changed = false;
        // What it put where, in the order they were asked for, and moved later by its breakpoint events
        for (placed, item) in set.placed.iter_mut().zip(said) {
            let verified = item.get("verified").and_then(Value::as_bool) == Some(true);
            let line =
                (json_i32(item.get("line"), placed.wanted.line as i32 + 1) - 1).max(0) as u32;
            let message = item
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned);
            placed.answered = true;
            placed.verified = verified;
            placed.id = json_i32(item.get("id"), -1);
            placed.line = line;
            placed.message = message.clone();
            if !starting || !verified || line != placed.wanted.line || message.is_some() {
                changed = true;
            }
        }
        if changed {
            self.event(DebugEvent::new(DebugEventKind::BreakpointsChanged, ""));
        }
    }

    // A breakpoint the debugger verified, rejected or moved (netcoredbg resolves a pending one once its code is loaded)
    fn breakpoint_moved(&mut self, breakpoint: Option<&Value>, reason: Option<&str>) {
        let Some(breakpoint) = breakpoint else { return };
        let id = json_i32(breakpoint.get("id"), -1);
        if id < 0 {
            return;
        }
        let mut changed = false;
        for set in self.breakpoints.values_mut() {
            for one in &mut set.placed {
                if one.id != id {
                    continue;
                }
                let verified = reason != Some("removed")
                    && breakpoint
                        .get("verified")
                        .and_then(Value::as_bool)
                        .unwrap_or(one.verified);
                let line = if breakpoint.get("line").is_some() {
                    (json_i32(breakpoint.get("line"), one.line as i32 + 1) - 1).max(0) as u32
                } else {
                    one.line
                };
                let message = if breakpoint.get("message").is_some() {
                    breakpoint
                        .get("message")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                } else if verified {
                    None
                } else {
                    one.message.clone()
                };
                if !one.answered
                    || one.verified != verified
                    || one.line != line
                    || one.message != message
                {
                    one.answered = true;
                    one.verified = verified;
                    one.line = line;
                    one.message = message;
                    changed = true;
                }
            }
        }
        if changed {
            self.event(DebugEvent::new(DebugEventKind::BreakpointsChanged, ""));
        }
    }

    // The breakpoint a frame is stopped on, by its file and the line it was asked for or put on
    fn breakpoint_at(&self, frame: &DebugFrame) -> Option<DebugBreakpoint> {
        let set = self.breakpoints.get(&frame.file.as_ref()?.to_lowercase())?;
        set.placed
            .iter()
            .find(|one| one.line == frame.line || one.wanted.line == frame.line)
            .map(|one| one.wanted.clone())
    }

    // -- going -----------------------------------------------------------------------

    /// Goes on from where it stopped.
    pub fn continue_execution(&mut self) {
        self.go("continue");
    }

    /// The next line, over calls.
    pub fn step_over(&mut self) {
        self.go("next");
    }

    /// The next line, into a call.
    pub fn step_in(&mut self) {
        self.go("stepIn");
    }

    /// Out of the call it is in.
    pub fn step_out(&mut self) {
        self.go("stepOut");
    }

    fn go(&mut self, command: &str) {
        self.go_with(command, None, false);
    }

    // `run_to` is the one way on while a run to a line is placing its breakpoint
    fn go_with(&mut self, command: &str, granularity: Option<&str>, run_to: bool) {
        if self.state != DebugState::Stopped || self.stopped_thread < 0 {
            return;
        }
        if !run_to && self.preparing_run_to() {
            return;
        }
        self.epoch += 1;
        self.state = DebugState::Running;
        self.event(DebugEvent::new(DebugEventKind::Continued, ""));
        let epoch = self.epoch;
        let mut arguments = json!({ "threadId": self.stopped_thread });
        if let Some(granularity) = granularity {
            arguments["granularity"] = json!(granularity);
        }
        self.send(
            Kind::Go {
                command: command.to_owned(),
                epoch,
            },
            command,
            Some(arguments),
        );
    }

    // On from a stop nobody is told of, the thread that stopped going again
    fn go_on_quietly(&mut self, thread: i32) {
        if self.state != DebugState::Ended {
            self.send(Kind::Quiet, "continue", Some(json!({ "threadId": thread })));
        }
    }

    /// Stops it where it is.
    pub fn pause(&mut self) {
        if self.state != DebugState::Running || self.pausing {
            return;
        }
        self.pausing = true;
        // LLDB interrupts the process and ignores threadId. Its running-thread enumeration can be
        // empty; netcoredbg instead requires a real thread.
        if self.pauses_process {
            self.send(Kind::Pause, "pause", Some(json!({ "threadId": 0 })));
        } else {
            let epoch = self.epoch;
            self.send(Kind::PauseThreads(epoch), "threads", None);
        }
    }

    /// Ends debugging, terminating an owned program or detaching from an external one. The session
    /// has ended once the adapter acknowledged it, or [`DISCONNECT_TIMEOUT_MS`] passed.
    pub fn stop(&mut self, now_ms: u64) {
        if self.disconnect_deadline.is_some() || self.state == DebugState::Ended {
            return;
        }
        self.now_ms = self.now_ms.max(now_ms);
        self.disconnect_deadline = Some(self.now_ms + DISCONNECT_TIMEOUT_MS);
        let terminate = self.terminate_debuggee;
        self.send(
            Kind::Disconnect,
            "disconnect",
            Some(json!({ "terminateDebuggee": terminate, "suspendDebuggee": false })),
        );
    }

    /// Detaches cleanly so the target process continues running (for example for C# hot reload).
    pub fn detach_without_terminating(&mut self, now_ms: u64) {
        self.terminate_debuggee = false;
        self.stop(now_ms);
    }

    // -- inspecting ----------------------------------------------------------------------

    pub fn threads(&mut self) -> DebugRequestId {
        if self.state == DebugState::Ended {
            return self.answered_now(DebugAnswer::Threads(Vec::new()));
        }
        self.send(Kind::Threads, "threads", None)
    }

    /// Whether the adapter lists the modules a program has loaded.
    pub fn can_request_modules(&self) -> bool {
        self.can("supportsModulesRequest")
    }

    /// The modules loaded, by name.
    pub fn loaded_modules(&self) -> Vec<DebugModule> {
        self.modules.list()
    }

    pub fn loaded_module_count(&self) -> usize {
        self.modules.len()
    }

    /// Moves whenever the loaded modules change, to know when to take the list again.
    pub fn modules_revision(&self) -> u64 {
        self.modules.revision()
    }

    /// Asks for the whole list of loaded modules, keeping the `module` events that come meanwhile.
    /// The answer is [`DebugAnswer::ModulesRefreshed`]; `None` when the adapter lists no modules or
    /// the session is not running.
    pub fn refresh_modules(&mut self) -> Option<DebugRequestId> {
        if !self.can_request_modules()
            || matches!(self.state, DebugState::Starting | DebugState::Ended)
        {
            return None;
        }
        let refresh = self.modules.begin_refresh();
        Some(self.send(
            Kind::Modules(refresh),
            "modules",
            Some(json!({ "startModule": 0, "moduleCount": 0 })),
        ))
    }

    /// Selects a thread of a stopped program: its stack comes back, and it is the one stepped from now on.
    pub fn select_thread(&mut self, thread: i32) -> DebugRequestId {
        if self.state != DebugState::Stopped {
            return self.answered_now(DebugAnswer::ThreadSelected(None));
        }
        self.selection += 1;
        let epoch = self.epoch;
        self.send(
            Kind::SelectThread { thread, epoch },
            "stackTrace",
            Some(json!({ "threadId": thread, "levels": 50 })),
        )
    }

    /// The scopes of a frame, its locals and the rest.
    pub fn scopes(&mut self, frame_id: i32) -> DebugRequestId {
        if self.state == DebugState::Ended {
            return self.answered_now(DebugAnswer::Scopes(Vec::new()));
        }
        self.send(Kind::Scopes, "scopes", Some(json!({ "frameId": frame_id })))
    }

    /// The variables of a scope or of a variable with something inside it.
    pub fn variables(
        &mut self,
        reference: i32,
        hexadecimal: bool,
        start: Option<u32>,
        count: Option<u32>,
        filter: Option<&str>,
    ) -> DebugRequestId {
        if self.state == DebugState::Ended {
            return self.answered_now(DebugAnswer::Variables(Vec::new()));
        }
        let mut arguments = json!({ "variablesReference": reference });
        if let Some(start) = start {
            arguments["start"] = json!(start);
        }
        if let Some(count) = count {
            arguments["count"] = json!(count);
        }
        if let Some(filter) = filter {
            arguments["filter"] = json!(filter);
        }
        if hexadecimal && self.can("supportsValueFormattingOptions") {
            arguments["format"] = json!({ "hex": true });
        }
        self.send(Kind::Variables, "variables", Some(arguments))
    }

    /// What an expression comes to in a frame as a variable, or what the debugger said when it
    /// could not. The context is DAP's, "watch", "hover" or "repl".
    pub fn evaluate(&mut self, expression: &str, frame_id: i32, context: &str) -> DebugRequestId {
        if self.state == DebugState::Ended {
            return self.answered_now(DebugAnswer::Evaluated(DebugEvaluation {
                value: None,
                error: Some("The debugger exited.".to_owned()),
            }));
        }
        self.send(
            Kind::Evaluate {
                expression: expression.to_owned(),
            },
            "evaluate",
            Some(json!({ "expression": expression, "frameId": frame_id, "context": context })),
        )
    }

    /// What an expression comes to in a frame as text. [`DebugAnswer::Failed`] with the debugger's message when it
    /// can't be worked out.
    pub fn evaluate_console(&mut self, expression: &str, frame_id: i32) -> DebugRequestId {
        if self.state == DebugState::Ended {
            return self.answered_now(DebugAnswer::Console(String::new()));
        }
        self.send(
            Kind::EvaluateConsole,
            "evaluate",
            Some(json!({ "expression": expression, "frameId": frame_id, "context": "repl" })),
        )
    }

    /// Assigns a value to a variable of a stopped program. An error when the debugger cannot.
    pub fn set_variable(
        &mut self,
        reference: i32,
        name: &str,
        value: &str,
    ) -> Result<DebugRequestId, String> {
        if !self.can_set_variable() || self.state != DebugState::Stopped {
            return Err("Variables can't be edited in the current state.".to_owned());
        }
        Ok(self.send(
            Kind::Change,
            "setVariable",
            Some(json!({ "variablesReference": reference, "name": name, "value": value })),
        ))
    }

    /// Assigns a value to a watched expression in a frame using the adapter's evaluator.
    pub fn set_expression(
        &mut self,
        expression: &str,
        value: &str,
        frame_id: i32,
    ) -> Result<DebugRequestId, String> {
        if !self.can_set_expression() || self.state != DebugState::Stopped {
            return Err("Expressions can't be edited in the current state.".to_owned());
        }
        Ok(self.send(
            Kind::Change,
            "setExpression",
            Some(json!({ "expression": expression, "value": value, "frameId": frame_id })),
        ))
    }

    /// The content of a source the adapter holds (a positive reference).
    pub fn read_source(&mut self, source: &DebugSource) -> Result<DebugRequestId, String> {
        if source.reference <= 0 {
            return Err("The source isn't available from the debug adapter.".to_owned());
        }
        if self.state == DebugState::Ended {
            return Err("The debug session has ended.".to_owned());
        }
        Ok(self.send(
            Kind::Source(source.clone()),
            "source",
            Some(json!({ "source": source.descriptor(), "sourceReference": source.reference })),
        ))
    }

    // -- time and the end ---------------------------------------------------------------------

    /// Moves time on: a session whose adapter never got ready fails, a disconnect that was not acknowledged ends.
    pub fn tick(&mut self, now_ms: u64) {
        self.now_ms = self.now_ms.max(now_ms);
        if self.state == DebugState::Starting
            && self
                .configure_deadline
                .is_some_and(|deadline| self.now_ms > deadline)
        {
            self.fail_start("The debugger timed out during initialization.");
        }
        if self.state != DebugState::Ended
            && self
                .disconnect_deadline
                .is_some_and(|deadline| self.now_ms > deadline)
        {
            self.end(-1, "");
        }
    }

    /// The connection to the adapter ended.
    pub fn closed(&mut self, reason: Option<&str>) {
        self.end(-1, reason.unwrap_or("the debugger exited"));
    }

    fn fail_start(&mut self, message: &str) {
        self.request = None;
        self.configure_deadline = None;
        if self.failed.is_none() {
            self.failed = Some(message.to_owned());
            self.output("stderr", &format!("{message}\n"));
        }
        self.end(-1, message);
    }

    fn end(&mut self, exit_code: i32, why: &str) {
        if std::mem::replace(&mut self.ended, true) {
            return;
        }
        self.epoch += 1;
        self.state = DebugState::Ended;
        self.stop = None;
        self.modules.clear();
        let mut ended = DebugEvent::new(DebugEventKind::Ended, why);
        ended.exit_code = exit_code;
        self.event(ended);
        self.native_end();
        let ids: Vec<i64> = self.pending.keys().copied().collect();
        for id in ids {
            if let Some(pending) = self.pending.remove(&id) {
                // What was asked of a session that is over is answered with nothing
                if let Some(answer) = ended_answer(&pending.kind) {
                    self.reply(id, answer);
                }
            }
        }
    }

    // -- what comes in --------------------------------------------------------------------------

    /// Takes in a message from the adapter. Answers to the host's requests go to
    /// [`DebugClient::take_replies`], what happened to [`DebugClient::take_event`].
    pub fn receive(&mut self, message: DapMessage) {
        match message.kind.as_str() {
            "response" => {
                let Some(seq) = message.request_seq else {
                    return;
                };
                let Some(pending) = self.pending.remove(&seq) else {
                    return;
                };
                let outcome = if message.success.unwrap_or(false) {
                    Ok(message.body)
                } else {
                    Err(message.message.unwrap_or_else(|| "failed".to_owned()))
                };
                self.answered(seq, pending, outcome);
            }
            "event" if self.awaits_greeting => {}
            "event" => {
                let name = message.event.unwrap_or_default();
                self.happened(&name, message.body.as_ref());
            }
            // The adapter's own requests are refused unless the host took the command on
            "request" => self.reverse_arrived(message),
            _ => {}
        }
    }

    fn happened(&mut self, name: &str, body: Option<&Value>) {
        if self.state == DebugState::Ended {
            return;
        }
        match name {
            "initialized" => {
                self.initialized_event = true;
                // Before the adapter answered initialize the launch is not out yet, it goes on from there
                if self.capabilities != Value::Null {
                    self.configure();
                }
            }
            "module" => self.modules.changed(body),
            "stopped" => {
                self.epoch += 1;
                self.stopped_thread =
                    json_i32(body.and_then(|b| b.get("threadId")), self.stopped_thread);
                let text = |key: &str| {
                    body.and_then(|b| b.get(key))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                };
                let context = StopContext {
                    epoch: self.epoch,
                    thread: self.stopped_thread,
                    reason: text("reason").unwrap_or_else(|| "stopped".to_owned()),
                    // lldb-dap says what an exception was in the description and leaves the text out
                    text: text("text").or_else(|| text("description")),
                    entity: body.and_then(|b| b.get("entity")).and_then(|entity| {
                        Some(DebugEntity {
                            id: entity.get("id")?.as_u64()?,
                            name: entity.get("name")?.as_str()?.to_owned(),
                        })
                    }),
                    frames: Vec::new(),
                    breakpoint: None,
                    failure: None,
                    log: Vec::new(),
                    log_at: 0,
                    said: String::new(),
                    function_hit: body
                        .and_then(|b| b.get("hitBreakpointIds"))
                        .and_then(Value::as_array)
                        .is_some_and(|ids| {
                            ids.iter().any(|id| {
                                let id = json_i32(Some(id), -1);
                                id >= 0 && self.placed_functions.iter().any(|f| f.id == id)
                            })
                        })
                        || self.native_hit(body),
                };
                let thread = context.thread;
                self.stop = Some(context);
                let epoch = self.epoch;
                self.send(
                    Kind::StopStack(epoch),
                    "stackTrace",
                    Some(json!({ "threadId": thread, "levels": 50 })),
                );
            }
            "continued" => {
                // Go already retired the paused context. An externally initiated resume still retires it
                // An adapter can resume without a local Go, even before stackTrace returned.
                // A duplicate acknowledgment while already running must not cancel PauseThreads.
                if self.state == DebugState::Stopped || self.stop.take().is_some() {
                    self.stop = None;
                    self.epoch += 1;
                    self.event(DebugEvent::new(DebugEventKind::Continued, ""));
                }
                self.state = DebugState::Running;
            }
            "output" => {
                let category = body
                    .and_then(|b| b.get("category"))
                    .and_then(Value::as_str)
                    .unwrap_or("console");
                let text = body
                    .and_then(|b| b.get("output"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if category != "telemetry" && !text.is_empty() {
                    self.output(category, text);
                }
            }
            "exited" => self.end(json_i32(body.and_then(|b| b.get("exitCode")), 0), ""),
            "terminated" => self.end(-1, ""),
            "process" => {
                let pid = json_i32(body.and_then(|b| b.get("systemProcessId")), 0);
                if pid > 0 {
                    self.process_id = pid as u32;
                }
            }
            "breakpoint" => {
                let reason = body.and_then(|b| b.get("reason")).and_then(Value::as_str);
                let point = body.and_then(|b| b.get("breakpoint"));
                self.breakpoint_moved(point, reason);
                self.function_moved(point);
                self.native_moved(point);
            }
            _ => {}
        }
    }

    fn answered(&mut self, id: i64, pending: Pending, outcome: Result<Option<Value>, String>) {
        let ended = self.state == DebugState::Ended;
        match pending.kind {
            Kind::Initialize => match outcome {
                Ok(body) => {
                    self.awaits_greeting = false;
                    if ended || self.ended {
                        self.request = None;
                        self.configure_deadline = None;
                        return;
                    }
                    self.capabilities = body.unwrap_or(Value::Null);
                    if self.adapter_kind == DELVE {
                        // It builds the program first, for minutes when Go has to compile its own packages for the debugger.
                        self.configure_deadline = None;
                    }
                    if let Some((command, arguments)) = self.request.take() {
                        self.send(Kind::Launch, &command, Some(arguments));
                    }
                    if self.initialized_event {
                        self.configure();
                    }
                }
                Err(message) => self.fail_start(&message),
            },
            Kind::Launch => match outcome {
                Ok(_) => {
                    self.launch_answered = true;
                    // answered without saying initialized: the configuration goes now
                    self.configure();
                    self.maybe_running();
                }
                Err(message) => self.fail_start(&message),
            },
            Kind::ConfigurationDone => match outcome {
                Ok(_) => {
                    self.configuration_answered = true;
                    self.maybe_running();
                }
                Err(message) => self.fail_start(&message),
            },
            Kind::SetBreakpoints { key, generation } => match outcome {
                Ok(body) => {
                    self.breakpoint_answered(&key, generation, body.as_ref());
                    self.run_to_answered(&key, generation, None);
                }
                Err(message) => self.run_to_answered(&key, generation, Some(message)),
            },
            Kind::DataInfo { .. }
            | Kind::SetRows { .. }
            | Kind::Disassemble { .. }
            | Kind::Memory { .. }
            | Kind::GotoTargets { .. }
            | Kind::Goto => self.native_answered(id, pending.kind, outcome),
            Kind::Timeline | Kind::Custom { .. } => {
                self.timeline_answered(id, pending.kind, outcome)
            }
            Kind::SetFunctions(wanted) => {
                if let Ok(body) = outcome {
                    self.functions_answered(wanted, body.as_ref());
                }
            }
            Kind::SetExceptions | Kind::Quiet => {}
            Kind::Pause => {
                self.pausing = false;
                if let Err(message) = outcome {
                    if self.state == DebugState::Running {
                        self.output("stderr", &format!("Could not pause: {message}\n"));
                    }
                }
            }
            Kind::Disconnect => self.end(-1, ""),
            Kind::StopStack(epoch) => {
                let frames = outcome
                    .ok()
                    .flatten()
                    .map(|b| parse_frames(&b))
                    .unwrap_or_default();
                // stopped somewhere it cannot say is still stopped
                self.stopped_stack(epoch, frames);
            }
            Kind::StopCondition(epoch) => self.stopped_condition(epoch, outcome),
            Kind::StopLog(epoch) => self.stopped_log(epoch, outcome),
            Kind::StopException(epoch) => {
                let exception = outcome.ok().flatten().map(|b| parse_exception(&b));
                self.stopped_finish(epoch, exception);
            }
            Kind::Go { command, epoch } => {
                if let Err(error) = outcome {
                    // If the adapter rejected the step or continue and nothing else has stopped or ended
                    // the session since, restore the stopped state so the UI never wedges in Running
                    // with disabled step controls
                    if self.state == DebugState::Running && self.epoch == epoch && !ended {
                        let message = if error.trim().is_empty() {
                            "the debugger rejected the request".to_owned()
                        } else {
                            error
                        };
                        let prefix = if command == "continue" {
                            "continue failed"
                        } else {
                            "step failed"
                        };
                        self.output("stderr", &format!("Could not {command}: {message}\n"));
                        let mut restored = match self.last_stopped.clone() {
                            Some(prior) => DebugEvent {
                                text: format!("{prefix}: {message}"),
                                condition_failed: None,
                                ..prior
                            },
                            None => DebugEvent::new(
                                DebugEventKind::Stopped,
                                format!("{prefix}: {message}"),
                            ),
                        };
                        restored.kind = DebugEventKind::Stopped;
                        self.last_stopped = Some(restored.clone());
                        self.state = DebugState::Stopped;
                        self.clear_run_target();
                        self.event(restored);
                    }
                }
            }
            Kind::PauseThreads(epoch) => self.pause_with(epoch, outcome),
            Kind::Threads => {
                let answer = match outcome {
                    Ok(body) => {
                        DebugAnswer::Threads(body.map(|b| parse_threads(&b)).unwrap_or_default())
                    }
                    Err(message) => DebugAnswer::Failed(message),
                };
                self.reply(id, answer);
            }
            Kind::Modules(refresh) => {
                let answer = match outcome {
                    Ok(body) => match self.modules.finish_refresh(refresh, body.as_ref()) {
                        Ok(applied) => DebugAnswer::ModulesRefreshed(applied),
                        Err(message) => DebugAnswer::Failed(message.to_owned()),
                    },
                    Err(message) => DebugAnswer::Failed(message),
                };
                self.reply(id, answer);
            }
            Kind::SelectThread { thread, epoch } => {
                let answer = match outcome {
                    Ok(body) => {
                        let frames = body.map(|b| parse_frames(&b)).unwrap_or_default();
                        if self.state == DebugState::Stopped && self.epoch == epoch {
                            self.stopped_thread = thread;
                            if let Some(prior) = &mut self.last_stopped {
                                prior.frames = frames.clone();
                            }
                            DebugAnswer::ThreadSelected(Some(frames))
                        } else {
                            DebugAnswer::ThreadSelected(None)
                        }
                    }
                    Err(message) => DebugAnswer::Failed(message),
                };
                self.reply(id, answer);
            }
            Kind::Scopes => {
                let answer = match outcome {
                    Ok(body) => DebugAnswer::Scopes(
                        body.and_then(|b| {
                            b.get("scopes").and_then(Value::as_array).map(|list| {
                                list.iter()
                                    .map(|scope| DebugScope {
                                        name: scope
                                            .get("name")
                                            .and_then(Value::as_str)
                                            .unwrap_or("?")
                                            .to_owned(),
                                        reference: json_i32(scope.get("variablesReference"), 0),
                                    })
                                    .collect()
                            })
                        })
                        .unwrap_or_default(),
                    ),
                    Err(message) => DebugAnswer::Failed(message),
                };
                self.reply(id, answer);
            }
            Kind::Variables => {
                let answer = match outcome {
                    Ok(body) => DebugAnswer::Variables(
                        body.and_then(|b| {
                            b.get("variables")
                                .and_then(Value::as_array)
                                .map(|list| list.iter().map(parse_variable).collect())
                        })
                        .unwrap_or_default(),
                    ),
                    Err(message) => DebugAnswer::Failed(message),
                };
                self.reply(id, answer);
            }
            Kind::Evaluate { expression } => {
                let evaluation = match outcome {
                    Ok(Some(body)) => DebugEvaluation {
                        value: Some(evaluation_variable(&expression, &body)),
                        error: None,
                    },
                    Ok(None) => DebugEvaluation {
                        value: None,
                        error: None,
                    },
                    Err(message) => DebugEvaluation {
                        value: None,
                        error: Some(message),
                    },
                };
                self.reply(id, DebugAnswer::Evaluated(evaluation));
            }
            Kind::EvaluateConsole => {
                let text = |body: Value| Some(body.get("result")?.as_str()?.to_owned());
                let answer = match outcome {
                    Ok(body) => DebugAnswer::Console(body.and_then(text).unwrap_or_default()),
                    Err(message) => DebugAnswer::Failed(message),
                };
                self.reply(id, answer);
            }
            Kind::Change => {
                let answer = match outcome {
                    Ok(_) => DebugAnswer::Done,
                    Err(message) => DebugAnswer::Failed(message),
                };
                self.reply(id, answer);
            }
            Kind::Source(source) => {
                let answer = match outcome {
                    Ok(Some(body)) if body.get("content").and_then(Value::as_str).is_some() => {
                        DebugAnswer::Source(DebugSourceContent {
                            text: body["content"].as_str().unwrap_or("").to_owned(),
                            mime_type: body
                                .get("mimeType")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            source,
                        })
                    }
                    Ok(_) => {
                        DebugAnswer::Failed("The debugger returned no source text.".to_owned())
                    }
                    Err(message) => DebugAnswer::Failed(message),
                };
                self.reply(id, answer);
            }
        }
    }

    fn maybe_running(&mut self) {
        if self.launch_answered && self.configuration_answered && self.state == DebugState::Starting
        {
            self.state = DebugState::Running;
            self.configure_deadline = None;
        }
    }

    // Pause of a running program: a real thread for an adapter that needs one
    fn pause_with(&mut self, epoch: u64, outcome: Result<Option<Value>, String>) {
        if self.state != DebugState::Running || epoch != self.epoch {
            self.pausing = false;
            return;
        }
        let threads = outcome
            .ok()
            .flatten()
            .map(|b| parse_threads(&b))
            .unwrap_or_default();
        let thread = if threads.iter().any(|t| t.id == self.stopped_thread) {
            self.stopped_thread
        } else {
            threads.first().map_or(0, |t| t.id)
        };
        if thread <= 0 {
            self.pausing = false;
            self.output(
                "stderr",
                "Can't pause: no thread is running.\n",
            );
            return;
        }
        self.send(Kind::Pause, "pause", Some(json!({ "threadId": thread })));
    }

    // -- a stop, worked out before anybody is told ----------------------------------------------------

    fn current(&self, epoch: u64) -> bool {
        self.state != DebugState::Ended && self.epoch == epoch
    }

    fn stopped_stack(&mut self, epoch: u64, frames: Vec<DebugFrame>) {
        if !self.current(epoch) {
            return;
        }
        let Some(mut context) = self.stop.take().filter(|c| c.epoch == epoch) else {
            return;
        };
        context.frames = frames;
        // A breakpoint with a hit count, a message to log or a condition this debugger does not do
        // itself is gone on from here when it is not to stop
        if context.reason == "breakpoint" && !context.function_hit {
            if let Some(frame) = context.frames.first().cloned() {
                if let Some(breakpoint) = self.breakpoint_at(&frame).filter(|b| !b.is_plain()) {
                    context.breakpoint = Some(breakpoint.clone());
                    let debugger_conditions = self.can("supportsConditionalBreakpoints");
                    if let Some(condition) =
                        breakpoint.condition.as_deref().filter(|c| !c.is_empty())
                    {
                        if !debugger_conditions {
                            self.stop = Some(context);
                            self.send(
                                Kind::StopCondition(epoch),
                                "evaluate",
                                Some(json!({ "expression": condition, "frameId": frame.id, "context": "watch" })),
                            );
                            return;
                        }
                    }
                    self.stopped_hits(context);
                    return;
                }
            }
        }
        self.stopped_exception(context);
    }

    fn stopped_condition(&mut self, epoch: u64, outcome: Result<Option<Value>, String>) {
        if !self.current(epoch) {
            return;
        }
        let Some(mut context) = self.stop.take().filter(|c| c.epoch == epoch) else {
            return;
        };
        let (Some(breakpoint), Some(frame)) =
            (context.breakpoint.clone(), context.frames.first().cloned())
        else {
            return self.stopped_exception(context);
        };
        let condition = breakpoint.condition.clone().unwrap_or_default();
        let file = frame.file.clone().unwrap_or_default();
        let came_to = match outcome {
            Ok(body) => Ok(body
                .and_then(|b| b.get("result").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_default()),
            Err(message) => Err(message),
        };
        match came_to {
            Ok(value) if is_false(&value) => {
                self.go_on_quietly(context.thread);
            }
            Ok(value) if !is_truthy(&value) => {
                context.failure = Some(ConditionFailure {
                    file,
                    line: breakpoint.line,
                    condition,
                    error: None,
                    came_to: Some(value),
                });
                self.stopped_exception(context);
            }
            Err(message) => {
                context.failure = Some(ConditionFailure {
                    file,
                    line: breakpoint.line,
                    condition,
                    error: Some(if message.is_empty() {
                        "?".to_owned()
                    } else {
                        message
                    }),
                    came_to: None,
                });
                self.stopped_exception(context);
            }
            Ok(_) => self.stopped_hits(context),
        }
    }

    // The breakpoint's condition held (or there was none): counted, and gone on from if not to stop on this hit
    fn stopped_hits(&mut self, mut context: StopContext) {
        let (Some(breakpoint), Some(frame)) =
            (context.breakpoint.clone(), context.frames.first().cloned())
        else {
            return self.stopped_exception(context);
        };
        let key = (
            frame.file.clone().unwrap_or_default().to_lowercase(),
            breakpoint.line,
        );
        let hit = {
            let count = self.hits.get(&key).copied().unwrap_or(0).saturating_add(1);
            self.hits.insert(key, count);
            count
        };
        if breakpoint.hits.is_some_and(|hits| !hits.stops(hit)) {
            self.go_on_quietly(context.thread);
            return;
        }
        if let Some(log) = breakpoint.log_message.as_deref().filter(|l| !l.is_empty()) {
            if !self.can("supportsLogPoints") {
                context.log = log_parts(log);
                context.log_at = 0;
                context.said.clear();
                self.stopped_log_next(context);
                return;
            }
        }
        self.stopped_exception(context);
    }

    // The next part of a message to log: text as it is, an expression evaluated where it stopped
    fn stopped_log_next(&mut self, mut context: StopContext) {
        let frame = context.frames.first().cloned();
        while context.log_at < context.log.len() {
            let part = context.log[context.log_at].clone();
            if !part.evaluated {
                let name = frame.as_ref().map_or("", |f| f.name.as_str());
                context.said.push_str(&part.text.replace("$FUNCTION", name));
                context.log_at += 1;
                continue;
            }
            let frame_id = frame.as_ref().map_or(0, |f| f.id);
            let epoch = context.epoch;
            self.stop = Some(context);
            self.send(
                Kind::StopLog(epoch),
                "evaluate",
                Some(json!({ "expression": part.text, "frameId": frame_id, "context": "watch" })),
            );
            return;
        }
        let said = std::mem::take(&mut context.said);
        self.output("console", &format!("{said}\n"));
        self.go_on_quietly(context.thread);
    }

    fn stopped_log(&mut self, epoch: u64, outcome: Result<Option<Value>, String>) {
        if !self.current(epoch) {
            return;
        }
        let Some(mut context) = self.stop.take().filter(|c| c.epoch == epoch) else {
            return;
        };
        let expression = context
            .log
            .get(context.log_at)
            .map(|p| p.text.clone())
            .unwrap_or_default();
        // What could not be evaluated says why in its place, never a value that is not one
        match outcome {
            Ok(body) => {
                let result =
                    body.and_then(|b| b.get("result").and_then(Value::as_str).map(str::to_owned));
                match result {
                    Some(value) => context.said.push_str(&value),
                    None => context.said.push_str(&format!("<{expression}: ?>")),
                }
            }
            Err(message) => context.said.push_str(&format!("<{expression}: {message}>")),
        }
        context.log_at += 1;
        self.stopped_log_next(context);
    }

    fn stopped_exception(&mut self, context: StopContext) {
        if context.reason == "exception" && self.can("supportsExceptionInfoRequest") {
            let (epoch, thread) = (context.epoch, context.thread);
            self.stop = Some(context);
            self.send(
                Kind::StopException(epoch),
                "exceptionInfo",
                Some(json!({ "threadId": thread })),
            );
            return;
        }
        self.finish_stop(context, None);
    }

    fn stopped_finish(&mut self, epoch: u64, exception: Option<DebugException>) {
        if !self.current(epoch) {
            return;
        }
        if let Some(context) = self.stop.take().filter(|c| c.epoch == epoch) {
            self.finish_stop(context, exception);
        }
    }

    fn finish_stop(&mut self, context: StopContext, exception: Option<DebugException>) {
        if !self.current(context.epoch) {
            return;
        }
        // Wherever it stopped, the run to a line is over and the file's own breakpoints are back
        self.clear_run_target();
        let text = match context.text.as_deref().filter(|t| !t.is_empty()) {
            Some(text) => format!("{}, {text}", context.reason),
            None => context.reason.clone(),
        };
        let mut stopped = DebugEvent::new(DebugEventKind::Stopped, text);
        stopped.frames = context.frames;
        stopped.exception = exception;
        stopped.condition_failed = context.failure;
        stopped.entity = context.entity;
        self.stopped_thread = context.thread;
        self.last_stopped = Some(stopped.clone());
        self.state = DebugState::Stopped;
        self.event(stopped);
    }
}

// What a request the host made is answered with when the session ended first
fn ended_answer(kind: &Kind) -> Option<DebugAnswer> {
    match kind {
        Kind::Threads => Some(DebugAnswer::Threads(Vec::new())),
        Kind::Scopes => Some(DebugAnswer::Scopes(Vec::new())),
        Kind::Variables => Some(DebugAnswer::Variables(Vec::new())),
        Kind::Evaluate { .. } => Some(DebugAnswer::Evaluated(DebugEvaluation {
            value: None,
            error: Some("The debugger exited.".to_owned()),
        })),
        Kind::EvaluateConsole => Some(DebugAnswer::Console(String::new())),
        Kind::SelectThread { .. } => Some(DebugAnswer::ThreadSelected(None)),
        Kind::Modules(_) => Some(DebugAnswer::ModulesRefreshed(false)),
        Kind::DataInfo { .. } => Some(DebugAnswer::DataBreakpointInfo(None)),
        Kind::Disassemble { .. } => Some(DebugAnswer::Disassembly(None)),
        Kind::Memory { .. } => Some(DebugAnswer::Memory(None)),
        Kind::GotoTargets { .. } => Some(DebugAnswer::GotoTargets(None)),
        Kind::Goto => Some(DebugAnswer::Moved(false)),
        Kind::Timeline | Kind::Custom { .. } => Some(DebugAnswer::Failed(
            "The debug session has ended.".to_owned(),
        )),
        Kind::Change | Kind::Source(_) => Some(DebugAnswer::Failed(
            "The debug session has ended.".to_owned(),
        )),
        _ => None,
    }
}

// Names trimmed, none empty, each once, and no more than are kept
fn clean_function_names(names: &[String]) -> Vec<String> {
    let mut wanted: Vec<String> = Vec::new();
    for name in names {
        let name = name.trim();
        if !name.is_empty() && !wanted.iter().any(|kept| kept == name) {
            wanted.push(name.to_owned());
            if wanted.len() >= MOST_FUNCTION_BREAKPOINTS {
                break;
            }
        }
    }
    wanted
}

// A C# condition is a bool, only lldb's C has a number that is not 0 for true
fn is_truthy(value: &str) -> bool {
    matches!(value, "true" | "True") || value.trim().parse::<f64>().is_ok_and(|n| n != 0.0)
}

fn is_false(value: &str) -> bool {
    matches!(value, "false" | "False") || value.trim().parse::<f64>().is_ok_and(|n| n == 0.0)
}

fn is_read_only(value: &Value) -> bool {
    value
        .get("presentationHint")
        .and_then(|hint| hint.get("attributes"))
        .and_then(Value::as_array)
        .is_some_and(|attributes| {
            attributes
                .iter()
                .any(|a| matches!(a.as_str(), Some("readOnly" | "constant")))
        })
}

fn opt_int(value: &Value, key: &str) -> Option<i32> {
    value.get(key).map(|v| json_i32(Some(v), 0))
}

fn parse_variable(one: &Value) -> DebugVariable {
    let text = |key: &str| one.get(key).and_then(Value::as_str).map(str::to_owned);
    DebugVariable {
        name: text("name").unwrap_or_else(|| "?".to_owned()),
        value: text("value").unwrap_or_default(),
        type_name: text("type"),
        reference: json_i32(one.get("variablesReference"), 0),
        read_only: is_read_only(one),
        evaluate_name: text("evaluateName"),
        memory_reference: text("memoryReference"),
        indexed_variables: opt_int(one, "indexedVariables"),
        named_variables: opt_int(one, "namedVariables"),
    }
}

fn evaluation_variable(expression: &str, body: &Value) -> DebugVariable {
    let text = |key: &str| body.get(key).and_then(Value::as_str).map(str::to_owned);
    DebugVariable {
        name: expression.to_owned(),
        value: text("result").unwrap_or_default(),
        type_name: text("type"),
        reference: json_i32(body.get("variablesReference"), 0),
        read_only: is_read_only(body),
        evaluate_name: None,
        memory_reference: text("memoryReference"),
        indexed_variables: opt_int(body, "indexedVariables"),
        named_variables: opt_int(body, "namedVariables"),
    }
}

fn parse_threads(body: &Value) -> Vec<DebugThread> {
    body.get("threads")
        .and_then(Value::as_array)
        .map(|threads| {
            threads
                .iter()
                .map(|thread| DebugThread {
                    id: json_i32(thread.get("id"), 0),
                    name: thread
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("?")
                        .to_owned(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_frames(body: &Value) -> Vec<DebugFrame> {
    body.get("stackFrames")
        .and_then(Value::as_array)
        .map(|frames| {
            frames
                .iter()
                .filter(|frame| frame.is_object())
                .map(|frame| {
                    let source = frame.get("source").filter(|s| s.is_object());
                    DebugFrame {
                        id: json_i32(frame.get("id"), 0),
                        name: frame
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("?")
                            .to_owned(),
                        file: source
                            .and_then(|s| s.get("path"))
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        line: (json_i32(frame.get("line"), 1) - 1).max(0) as u32,
                        column: (json_i32(frame.get("column"), 1) - 1).max(0) as u32,
                        instruction_pointer_reference: frame
                            .get("instructionPointerReference")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        source: source
                            .filter(|s| json_i32(s.get("sourceReference"), 0) > 0)
                            .map(DebugSource::from_json),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_exception(body: &Value) -> DebugException {
    let text = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
    let details = body.get("details");
    DebugException {
        type_name: text(details.and_then(|d| d.get("fullTypeName")))
            .or_else(|| text(body.get("exceptionId")).map(|id| id.replace("CLR/", "")))
            .unwrap_or_else(|| "?".to_owned()),
        message: text(details.and_then(|d| d.get("message")))
            .or_else(|| text(body.get("description")))
            .unwrap_or_default(),
        stack_trace: text(details.and_then(|d| d.get("stackTrace"))),
        unhandled: matches!(
            text(body.get("breakMode")).as_deref(),
            Some("unhandled" | "userUnhandled")
        ),
    }
}

/// A path with a drive in the way of Windows. netcoredbg compares it with the one in the symbols letter by letter, so a breakpoint
/// in `D:/shop/Cart.cs` would never be hit.
fn as_the_system_writes(path: &str) -> String {
    let has_drive = path.as_bytes().get(1) == Some(&b':');
    if has_drive { path.replace('/', "\\") } else { path.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(message: Value) -> DapMessage {
        serde_json::from_value(message).expect("a message")
    }

    /// What went out: the commands, and the number of the last.
    fn asked(client: &mut DebugClient) -> (Vec<String>, i64) {
        let sent = client.drain_outbox();
        let last = sent.last().map_or(0, |message| message.seq);
        let commands = sent.into_iter().filter_map(|message| message.command);
        (commands.collect(), last)
    }

    fn answer(client: &mut DebugClient, seq: i64, command: &str) {
        client.receive(said(json!({
            "seq": 1, "type": "response", "request_seq": seq, "command": command, "success": true,
            "body": {}
        })));
    }

    #[test]
    fn a_program_that_loads_for_long_still_gets_its_breakpoints() {
        let mut client = DebugClient::new();
        let mut options = AttachOptions::new(0);
        options.kind = HIDL_KIND.to_owned();
        options.patient = true;
        client.attach(options, Vec::new(), 0);
        let (commands, hello) = asked(&mut client);
        assert_eq!(commands, ["initialize"]);

        // The end of the session before this one.
        client.receive(said(
            json!({"seq": 9, "type": "event", "event": "terminated"}),
        ));
        client.tick(10 * CONFIGURE_TIMEOUT_MS);
        assert_eq!(client.state(), DebugState::Starting);
        client.set_breakpoints("/a.hor", vec![DebugBreakpoint::at(3)]);
        client.set_breakpoints("/b.hor", vec![DebugBreakpoint::at(4)]);
        client.set_breakpoints("/b.hor", Vec::new());
        assert!(asked(&mut client).0.is_empty());

        answer(&mut client, hello, "initialize");
        client.receive(said(
            json!({"seq": 2, "type": "event", "event": "initialized"}),
        ));
        let sent = client.drain_outbox();
        let files: Vec<_> = sent
            .iter()
            .filter(|message| message.command.as_deref() == Some("setBreakpoints"))
            .map(|message| message.arguments.clone().unwrap_or_default()["source"]["path"].clone())
            .collect();
        assert_eq!(files, ["/a.hor"]);
        for message in &sent {
            answer(
                &mut client,
                message.seq,
                message.command.as_deref().unwrap_or_default(),
            );
        }
        assert_eq!(client.state(), DebugState::Running);
        client.receive(said(
            json!({"seq": 9, "type": "event", "event": "terminated"}),
        ));
        assert_eq!(client.state(), DebugState::Ended);
    }

    #[test]
    fn a_debugger_gets_the_paths_of_windows_with_backslashes() {
        assert_eq!(as_the_system_writes("D:/shop/src\\Cart.cs"), r"D:\shop\src\Cart.cs");
        assert_eq!(as_the_system_writes("/shop/Cart.cs"), "/shop/Cart.cs");
    }

    /// What was chosen for one adapter says nothing of the filters of another.
    #[test]
    fn a_filter_nobody_chose_is_as_the_adapter_has_it() {
        let hello = json!({"supportsConfigurationDoneRequest": true, "exceptionBreakpointFilters": [
            {"filter": "faults", "default": true}, {"filter": "all"}, {"filter": "thrown", "default": true},
        ]});
        for (choice, wanted) in [
            (vec![], vec!["faults", "thrown"]),
            (vec![("other", true)], vec!["faults", "thrown"]),
            (vec![("faults", false), ("all", true)], vec!["all", "thrown"]),
        ] {
            let mut client = DebugClient::new();
            client.choose_exception_filters(choice.into_iter().map(|(id, on)| (id.to_owned(), on)).collect());
            client.attach(AttachOptions::new(0), Vec::new(), 0);
            let (_, first) = asked(&mut client);
            client.receive(said(json!({
                "seq": 1, "type": "response", "request_seq": first, "command": "initialize", "success": true,
                "body": hello,
            })));
            client.receive(said(json!({"seq": 2, "type": "event", "event": "initialized"})));
            let sent = client.drain_outbox();
            let set = sent.iter().find(|m| m.command.as_deref() == Some("setExceptionBreakpoints"));
            let set = set.and_then(|m| m.arguments.clone()).expect("the filters");
            assert_eq!(set["filters"], json!(wanted));
        }
    }

    #[test]
    fn a_stop_in_a_game_says_whose_script_it_is() {
        let mut client = DebugClient::new();
        client.attach(AttachOptions::new(0), Vec::new(), 0);
        let (_, first) = asked(&mut client);
        answer(&mut client, first, "initialize");
        for (entity, wanted) in [
            (json!({"id": 4_294_967_299_u64, "name": "Guard"}), Some((4_294_967_299, "Guard"))),
            (Value::Null, None),
        ] {
            client.receive(said(json!({"seq": 2, "type": "event", "event": "stopped", "body": {
                "reason": "breakpoint", "threadId": 1, "text": "in Guard", "entity": entity,
            }})));
            let (_, stack) = asked(&mut client);
            answer(&mut client, stack, "stackTrace");
            let event = std::iter::from_fn(|| client.take_event())
                .find(|event| event.kind == DebugEventKind::Stopped)
                .expect("the stop");
            assert_eq!(event.text, "breakpoint, in Guard");
            assert_eq!(event.entity.as_ref().map(|e| (e.id, e.name.as_str())), wanted);
        }
    }

    #[test]
    fn an_expression_that_is_refused_in_the_console_is_no_value() {
        let mut client = DebugClient::new();
        client.attach(AttachOptions::new(0), Vec::new(), 0);
        let (_, first) = asked(&mut client);
        answer(&mut client, first, "initialize");
        for (said_back, wanted) in [
            (json!({"success": true, "body": {"result": "4"}}), DebugAnswer::Console("4".to_owned())),
            (json!({"success": false, "message": "no such name"}), DebugAnswer::Failed("no such name".to_owned())),
        ] {
            client.evaluate_console("speed", 1);
            let (_, seq) = asked(&mut client);
            let mut message = json!({"seq": 3, "type": "response", "request_seq": seq, "command": "evaluate"});
            message.as_object_mut().unwrap().extend(said_back.as_object().unwrap().clone());
            client.receive(said(message));
            let answers: Vec<_> = client.take_replies().into_iter().map(|reply| reply.answer).collect();
            assert_eq!(answers, [wanted]);
        }
    }

    #[test]
    fn delve_has_the_time_it_needs_to_build_the_program() {
        let mut client = DebugClient::new();
        let mut options = LaunchOptions::new("", "/shop");
        options.kind = DELVE.to_owned();
        client.launch(options, Vec::new(), 0);
        let (commands, hello) = asked(&mut client);
        assert_eq!(commands, ["initialize"]);
        answer(&mut client, hello, "initialize");
        client.tick(10 * CONFIGURE_TIMEOUT_MS);
        assert_eq!(client.state(), DebugState::Starting);
    }

    #[test]
    fn an_adapter_that_says_nothing_is_given_up() {
        let mut client = DebugClient::new();
        client.attach(AttachOptions::new(7), Vec::new(), 0);
        client.tick(CONFIGURE_TIMEOUT_MS + 1);
        assert_eq!(client.state(), DebugState::Ended);
        assert!(client.failed().is_some());
    }
}
