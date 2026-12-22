//! A program run under a debug adapter process that talks the Debug Adapter
//! Protocol (netcoredbg for .NET, `netcoredbg --interpreter=vscode`, debugpy,
//! lldb-dap), talked to over its stdin and stdout. Native only: this is the
//! part of Horizon.Tooling's `DebugSession` that owns a process, threads and a
//! pipe, with all of its protocol behaviour in the portable [`DebugClient`]
//! underneath.
//!
//! It starts the adapter, launches the program through it with the breakpoints
//! it was given, and then goes where it is told ([`DebugSession::continue_execution`],
//! the steps, [`DebugSession::pause`], [`DebugSession::stop`]). When the program
//! stops it asks where, the stack of the thread that stopped, and what happened
//! queues up for whoever runs the UI to take on their own thread with
//! [`DebugSession::take_event`], the way a language server's diagnostics are.
//!
//! ```ignore
//! let session = DebugSession::start("netcoredbg", &["--interpreter=vscode".into()], true)?;
//! session.launch(LaunchOptions::new(dll, folder), breakpoints);
//! while let Some(happened) = session.take_event() { /* ... */ }
//! ```

use std::io::{self, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

use crate::bounded::BoundedMap;
use crate::dap::{DapMessage, parse_dap_message};
use crate::dap_modules::DebugModule;
use crate::dap_session::{
    AttachOptions, DebugAnswer, DebugBreakpoint, DebugClient, DebugDataBreakpoint,
    DebugDataBreakpointInfo, DebugEvent, DebugFunctionBreakpoint, DebugGotoTargets,
    DebugInstruction, DebugInstructionBreakpoint, DebugRequestId, DebugReverseRequest, DebugSource,
    DebugState, ExceptionFilter, FileBreakpointStatus, LaunchOptions, RunInTerminalOutcome,
};
use crate::framing::{ContentLengthReader, ContentLengthWriter};

/// How many answers wait to be taken. Past it the oldest answer that nobody took is let go.
pub const MAILBOX_LIMIT: usize = 4096;

type Woken = Box<dyn Fn() + Send + Sync>;

struct Shared {
    client: Mutex<DebugClient>,
    mailbox: Mutex<BoundedMap<DebugRequestId, DebugAnswer>>,
    arrived: Condvar,
    writer: Mutex<Option<Sender<DapMessage>>>,
    woken: Mutex<Option<Woken>>,
    started: Instant,
    disposed: AtomicBool,
}

impl Shared {
    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn client(&self) -> MutexGuard<'_, DebugClient> {
        self.client
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    // Does something with the client, then sends what it wants sent and hands out what was answered
    fn with<R>(&self, action: impl FnOnce(&mut DebugClient, u64) -> R) -> R {
        let now = self.now_ms();
        let mut client = self.client();
        let result = action(&mut client, now);
        let outgoing = client.drain_outbox();
        let replies = client.take_replies();
        // Written to the channel under the client's lock, so what is sent goes in the order it was made
        if !outgoing.is_empty() {
            if let Some(writer) = self
                .writer
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
            {
                for message in outgoing {
                    let _ = writer.send(message);
                }
            }
        }
        if !replies.is_empty() {
            let mut mailbox = self.mailbox.lock().unwrap_or_else(|p| p.into_inner());
            for reply in replies {
                mailbox.insert(reply.id, reply.answer);
            }
            self.arrived.notify_all();
        }
        drop(client);
        result
    }

    fn wake(&self) {
        if let Some(woken) = self
            .woken
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            woken();
        }
    }
}

/// What a question to the debugger comes to, for whoever asked to take it when it is there.
pub struct PendingDebugRequest {
    shared: Arc<Shared>,
    id: DebugRequestId,
}

impl PendingDebugRequest {
    pub fn id(&self) -> DebugRequestId {
        self.id
    }

    pub fn cancel(&self) -> bool {
        self.shared.with(|client, _| client.cancel(self.id))
    }
    /// The answer if it has come, taking it.
    pub fn try_take(&self) -> Option<DebugAnswer> {
        self.shared
            .mailbox
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.id)
    }

    /// Waits for the answer. `None` when it did not come in time, it can be waited for again.
    pub fn wait(&self, timeout: Duration) -> Option<DebugAnswer> {
        let deadline = Instant::now() + timeout;
        let mut mailbox = self
            .shared
            .mailbox
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        loop {
            if let Some(answer) = mailbox.remove(&self.id) {
                return Some(answer);
            }
            let left = deadline.checked_duration_since(Instant::now())?;
            let (next, result) = self
                .shared
                .arrived
                .wait_timeout(mailbox, left)
                .unwrap_or_else(|p| p.into_inner());
            mailbox = next;
            if result.timed_out() && !mailbox.contains_key(&self.id) {
                return None;
            }
        }
    }
}

/// A debug session over a pipe to an adapter.
pub struct DebugSession {
    shared: Arc<Shared>,
    child: Mutex<Option<Child>>,
}

impl DebugSession {
    /// Starts a debug adapter. An error when it cannot be started (not there, not a program).
    /// `terminate_debuggee_on_stop` is false for an externally started process that is left running
    /// when debugging ends.
    pub fn start(
        command: &str,
        arguments: &[String],
        terminate_debuggee_on_stop: bool,
    ) -> io::Result<Self> {
        let mut process = Command::new(command);
        process
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW
            process.creation_flags(0x0800_0000);
        }
        let mut child = process.spawn()?;
        let input = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("no stdout"))?;
        let output = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("no stdin"))?;
        // What it says on stderr is nobody's, but it is read so the pipe never fills and stops it
        if let Some(mut errors) = child.stderr.take() {
            let _ = thread::Builder::new()
                .name("debug-adapter-stderr".into())
                .spawn(move || {
                    let mut sink = [0u8; 2048];
                    while matches!(errors.read(&mut sink), Ok(read) if read > 0) {}
                });
        }
        Ok(Self::over(
            input,
            output,
            Some(child),
            terminate_debuggee_on_stop,
        ))
    }

    /// A session over streams an adapter is on the other end of, or one a test provides.
    pub fn over<R, W>(
        input: R,
        output: W,
        child: Option<Child>,
        terminate_debuggee_on_stop: bool,
    ) -> Self
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        let (sender, receiver) = mpsc::channel::<DapMessage>();
        let mut client = DebugClient::new();
        client.set_terminates_debuggee_on_stop(terminate_debuggee_on_stop);
        let shared = Arc::new(Shared {
            client: Mutex::new(client),
            mailbox: Mutex::new(BoundedMap::new(MAILBOX_LIMIT)),
            arrived: Condvar::new(),
            writer: Mutex::new(Some(sender)),
            woken: Mutex::new(None),
            started: Instant::now(),
            disposed: AtomicBool::new(false),
        });

        // One thread writes, so what is sent goes out in the order it was made and a full pipe never
        // holds up the reader
        let writing = Arc::clone(&shared);
        let _ = thread::Builder::new()
            .name("debug-adapter-writer".into())
            .spawn(move || {
                let mut writer = ContentLengthWriter::new(output);
                for message in receiver {
                    let sent = serde_json::to_value(&message)
                        .map_err(io::Error::other)
                        .and_then(|value| writer.write_message(&value));
                    if sent.is_err() {
                        writing.with(|client, _| {
                            client.closed(Some("the pipe to the debugger broke"))
                        });
                        writing.wake();
                        break;
                    }
                }
            });

        let reading = Arc::clone(&shared);
        let _ = thread::Builder::new()
            .name("debug-adapter-reader".into())
            .spawn(move || {
                let mut reader = ContentLengthReader::new(input);
                let mut why = None;
                loop {
                    match reader.read_message(true) {
                        Ok(Some(body)) if body.is_empty() => continue,
                        Ok(Some(body)) => {
                            if let Ok(message) = parse_dap_message(&body) {
                                reading.with(|client, _| client.receive(message));
                                reading.wake();
                            }
                        }
                        Ok(None) => break,
                        Err(error) => {
                            if !reading.disposed.load(Ordering::SeqCst) {
                                why = Some(error.to_string());
                            }
                            break;
                        }
                    }
                }
                reading.with(|client, _| client.closed(why.as_deref()));
                reading.wake();
            });

        // Time, for an adapter that never gets ready and a disconnect that is not acknowledged
        let ticking: Weak<Shared> = Arc::downgrade(&shared);
        let _ = thread::Builder::new()
            .name("debug-adapter-timer".into())
            .spawn(move || {
                while let Some(shared) = ticking.upgrade() {
                    if shared.disposed.load(Ordering::SeqCst) {
                        break;
                    }
                    let before = shared.client().state();
                    shared.with(|client, now| client.tick(now));
                    if before != DebugState::Ended && shared.client().state() == DebugState::Ended {
                        shared.wake();
                    }
                    drop(shared);
                    thread::sleep(Duration::from_millis(50));
                }
            });

        Self {
            shared,
            child: Mutex::new(child),
        }
    }

    /// Called on the reading thread when something happened, for the UI's thread to be woken.
    pub fn set_woken(&self, woken: impl Fn() + Send + Sync + 'static) {
        *self.shared.woken.lock().unwrap_or_else(|p| p.into_inner()) = Some(Box::new(woken));
    }

    // -- starting ----------------------------------------------------------------------

    /// Launches a program under the debugger, with its breakpoints (file, then lines counted from
    /// 0). Waiting for it is [`DebugSession::wait_started`].
    pub fn launch(&self, options: LaunchOptions, breakpoints: Vec<(String, Vec<DebugBreakpoint>)>) {
        self.shared
            .with(|client, now| client.launch(options, breakpoints, now));
    }

    /// Puts the debugger on a program that is running already, by its process id.
    pub fn attach(&self, options: AttachOptions, breakpoints: Vec<(String, Vec<DebugBreakpoint>)>) {
        self.shared
            .with(|client, now| client.attach(options, breakpoints, now));
    }

    /// Waits until the program is going or the session failed or ended. True when it is going,
    /// otherwise [`DebugSession::failed`] says why.
    pub fn wait_started(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            match self.state() {
                DebugState::Running | DebugState::Stopped => return true,
                DebugState::Ended => return false,
                DebugState::Starting => {}
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    // -- where it is --------------------------------------------------------------------

    pub fn state(&self) -> DebugState {
        self.shared.client().state()
    }

    /// What went wrong starting it, `None` while nothing did.
    pub fn failed(&self) -> Option<String> {
        self.shared.client().failed().map(str::to_owned)
    }

    pub fn process_id(&self) -> u32 {
        self.shared.client().process_id()
    }

    pub fn selected_thread(&self) -> i32 {
        self.shared.client().selected_thread()
    }

    /// Whether the adapter said it can do something, a capability of DAP's by its name.
    pub fn can(&self, capability: &str) -> bool {
        self.shared.client().can(capability)
    }

    pub fn exception_filters(&self) -> Vec<ExceptionFilter> {
        self.shared.client().exception_filters()
    }

    /// Chooses which exception filters to break on while the session runs.
    pub fn set_exception_breakpoints(&self, filters: &[String]) -> Result<(), String> {
        self.shared
            .with(|client, _| client.set_exception_breakpoints(filters))
    }

    /// Which exception filters to break on when the session is configured, by id. Set before launch.
    pub fn choose_exception_filters(&self, filters: Option<Vec<String>>) {
        self.shared
            .with(|client, _| client.choose_exception_filters(filters));
    }

    /// Takes the next thing that happened, `None` when nothing has.
    pub fn take_event(&self) -> Option<DebugEvent> {
        self.shared.client().take_event()
    }

    // -- breakpoints -----------------------------------------------------------------------

    /// The breakpoints of a file, lines counted from 0, all of them (an empty list takes them all away).
    pub fn set_breakpoints(&self, file: &str, set: Vec<DebugBreakpoint>) {
        self.shared
            .with(|client, _| client.set_breakpoints(file, set));
    }

    pub fn breakpoint_status(&self, file: &str, line: u32) -> Option<FileBreakpointStatus> {
        self.shared.client().breakpoint_status(file, line)
    }

    pub fn file_breakpoints(&self, file: &str) -> Vec<FileBreakpointStatus> {
        self.shared.client().file_breakpoints(file)
    }

    pub fn hits_of(&self, file: &str, line: u32) -> u32 {
        self.shared.client().hits_of(file, line)
    }

    // -- going ---------------------------------------------------------------------------------

    /// Goes on from where it stopped.
    pub fn continue_execution(&self) {
        self.shared.with(|client, _| client.continue_execution());
    }

    pub fn step_over(&self) {
        self.shared.with(|client, _| client.step_over());
    }

    pub fn step_in(&self) {
        self.shared.with(|client, _| client.step_in());
    }

    pub fn step_out(&self) {
        self.shared.with(|client, _| client.step_out());
    }

    pub fn pause(&self) {
        self.shared.with(|client, _| client.pause());
    }

    /// Whether the adapter can step and continue backwards.
    pub fn can_step_back(&self) -> bool {
        self.shared.with(|client, _| client.can_step_back())
    }

    /// Whether the adapter is the HIDL one, with the `hidl/*` requests.
    pub fn is_hidl(&self) -> bool {
        self.shared.with(|client, _| client.is_hidl())
    }

    /// Back to the previous line. Nothing is sent to an adapter that cannot.
    pub fn step_back(&self) {
        self.shared.with(|client, _| client.step_back());
    }

    /// Back to the previous breakpoint, or the start of the entry.
    pub fn reverse_continue(&self) {
        self.shared.with(|client, _| client.reverse_continue());
    }

    /// Where the HIDL session is in time. The answer is `DebugAnswer::Timeline`.
    pub fn timeline(&self, start: u32, count: u32) -> PendingDebugRequest {
        self.ask(|client| client.timeline(start, count))
    }

    /// Takes the HIDL session to a retained tick. The answer is `DebugAnswer::Custom`.
    pub fn jump_to_tick(&self, tick: u64) -> PendingDebugRequest {
        self.ask(|client| client.jump_to_tick(tick))
    }

    /// Swaps an edited module into the HIDL session stopped on a fault and runs again. The answer is
    /// `DebugAnswer::Custom`, or `DebugAnswer::Failed` with why the change was not taken.
    pub fn fix_and_resume(&self, path: &str, source: &str) -> PendingDebugRequest {
        self.ask(|client| client.fix_and_resume(path, source))
    }

    /// Replaces the result of the trapped HIDL call with an expression's value and goes on.
    pub fn patch_fault(&self, expression: &str) -> PendingDebugRequest {
        self.ask(|client| client.patch_fault(expression))
    }

    /// Ends the HIDL entry that trapped.
    pub fn abandon_entry(&self) -> PendingDebugRequest {
        self.ask(|client| client.abandon_entry())
    }

    /// Any other `hidl/` request. The answer is `DebugAnswer::Custom`.
    pub fn extension_request(
        &self,
        command: &str,
        arguments: serde_json::Value,
    ) -> PendingDebugRequest {
        self.ask(|client| client.extension_request(command, arguments))
    }

    /// Ends debugging, terminating an owned program or detaching from an external one.
    pub fn stop(&self) {
        self.shared.with(|client, now| client.stop(now));
    }

    /// Detaches so the target process continues running, and ends the session.
    pub fn detach_without_terminating(&self) {
        self.shared
            .with(|client, now| client.detach_without_terminating(now));
    }

    // -- inspecting ------------------------------------------------------------------------------

    fn ask(&self, asked: impl FnOnce(&mut DebugClient) -> DebugRequestId) -> PendingDebugRequest {
        let id = self.shared.with(|client, _| asked(client));
        PendingDebugRequest {
            shared: Arc::clone(&self.shared),
            id,
        }
    }

    /// Whether the adapter lists the modules a program has loaded.
    pub fn can_request_modules(&self) -> bool {
        self.shared.with(|client, _| client.can_request_modules())
    }

    /// The modules loaded, by name.
    pub fn loaded_modules(&self) -> Vec<DebugModule> {
        self.shared.with(|client, _| client.loaded_modules())
    }

    pub fn loaded_module_count(&self) -> usize {
        self.shared.with(|client, _| client.loaded_module_count())
    }

    /// Moves whenever the loaded modules change.
    pub fn modules_revision(&self) -> u64 {
        self.shared.with(|client, _| client.modules_revision())
    }

    /// Asks for the whole list of loaded modules; `None` when the adapter lists none or the session
    /// is not running. The answer is `DebugAnswer::ModulesRefreshed`.
    pub fn refresh_modules(&self) -> Option<PendingDebugRequest> {
        let id = self.shared.with(|client, _| client.refresh_modules())?;
        Some(PendingDebugRequest {
            shared: Arc::clone(&self.shared),
            id,
        })
    }

    /// The function breakpoints to place when the session starts. Set before launch.
    pub fn set_initial_function_breakpoints(&self, names: &[String]) {
        self.shared
            .with(|client, _| client.set_initial_function_breakpoints(names));
    }

    /// Replaces the function breakpoints with those named.
    pub fn set_function_breakpoints(&self, names: &[String]) -> Result<(), String> {
        self.shared
            .with(|client, _| client.set_function_breakpoints(names))
    }

    pub fn function_breakpoint(&self, name: &str) -> Option<DebugFunctionBreakpoint> {
        self.shared
            .with(|client, _| client.function_breakpoint(name).cloned())
    }

    pub fn function_breakpoints(&self) -> Vec<DebugFunctionBreakpoint> {
        self.shared
            .with(|client, _| client.function_breakpoints().to_vec())
    }

    pub fn threads(&self) -> PendingDebugRequest {
        self.ask(|client| client.threads())
    }

    pub fn select_thread(&self, thread: i32) -> PendingDebugRequest {
        self.ask(|client| client.select_thread(thread))
    }

    pub fn scopes(&self, frame_id: i32) -> PendingDebugRequest {
        self.ask(|client| client.scopes(frame_id))
    }

    pub fn variables(
        &self,
        reference: i32,
        hexadecimal: bool,
        start: Option<u32>,
        count: Option<u32>,
        filter: Option<&str>,
    ) -> PendingDebugRequest {
        self.ask(|client| client.variables(reference, hexadecimal, start, count, filter))
    }

    /// What an expression comes to in a frame ("watch", "hover" or "repl").
    pub fn evaluate(&self, expression: &str, frame_id: i32, context: &str) -> PendingDebugRequest {
        self.ask(|client| client.evaluate(expression, frame_id, context))
    }

    pub fn evaluate_console(&self, expression: &str, frame_id: i32) -> PendingDebugRequest {
        self.ask(|client| client.evaluate_console(expression, frame_id))
    }

    pub fn set_variable(
        &self,
        reference: i32,
        name: &str,
        value: &str,
    ) -> Result<PendingDebugRequest, String> {
        let id = self
            .shared
            .with(|client, _| client.set_variable(reference, name, value))?;
        Ok(PendingDebugRequest {
            shared: Arc::clone(&self.shared),
            id,
        })
    }

    pub fn set_expression(
        &self,
        expression: &str,
        value: &str,
        frame_id: i32,
    ) -> Result<PendingDebugRequest, String> {
        let id = self
            .shared
            .with(|client, _| client.set_expression(expression, value, frame_id))?;
        Ok(PendingDebugRequest {
            shared: Arc::clone(&self.shared),
            id,
        })
    }

    pub fn read_source(&self, source: &DebugSource) -> Result<PendingDebugRequest, String> {
        let id = self.shared.with(|client, _| client.read_source(source))?;
        Ok(PendingDebugRequest {
            shared: Arc::clone(&self.shared),
            id,
        })
    }

    // -- native: data and instruction breakpoints, disassembly, memory, going, reverse requests ----

    pub fn data_breakpoint_info(
        &self,
        reference: i32,
        name: &str,
        frame_id: i32,
    ) -> PendingDebugRequest {
        self.ask(|client| client.data_breakpoint_info(reference, name, frame_id))
    }

    pub fn add_data_breakpoint(
        &self,
        info: &DebugDataBreakpointInfo,
        access_type: &str,
    ) -> PendingDebugRequest {
        self.ask(|client| client.add_data_breakpoint(info, access_type))
    }

    pub fn enable_data_breakpoint(&self, data_id: &str, enabled: bool) -> PendingDebugRequest {
        self.ask(|client| client.enable_data_breakpoint(data_id, enabled))
    }

    pub fn remove_data_breakpoint(&self, data_id: &str) -> PendingDebugRequest {
        self.ask(|client| client.remove_data_breakpoint(data_id))
    }

    pub fn enable_data_breakpoints(&self, enabled: bool) -> PendingDebugRequest {
        self.ask(|client| client.enable_data_breakpoints(enabled))
    }

    pub fn clear_data_breakpoints(&self) -> PendingDebugRequest {
        self.ask(|client| client.clear_data_breakpoints())
    }

    pub fn data_breakpoints(&self) -> Vec<DebugDataBreakpoint> {
        self.shared.client().data_breakpoints()
    }

    pub fn add_instruction_breakpoint(
        &self,
        instruction: &DebugInstruction,
    ) -> PendingDebugRequest {
        self.ask(|client| client.add_instruction_breakpoint(instruction))
    }

    pub fn enable_instruction_breakpoint(
        &self,
        address: &str,
        enabled: bool,
    ) -> PendingDebugRequest {
        self.ask(|client| client.enable_instruction_breakpoint(address, enabled))
    }

    pub fn remove_instruction_breakpoint(&self, address: &str) -> PendingDebugRequest {
        self.ask(|client| client.remove_instruction_breakpoint(address))
    }

    pub fn enable_instruction_breakpoints(&self, enabled: bool) -> PendingDebugRequest {
        self.ask(|client| client.enable_instruction_breakpoints(enabled))
    }

    pub fn clear_instruction_breakpoints(&self) -> PendingDebugRequest {
        self.ask(|client| client.clear_instruction_breakpoints())
    }

    pub fn instruction_breakpoints(&self) -> Vec<DebugInstructionBreakpoint> {
        self.shared.client().instruction_breakpoints()
    }

    pub fn disassemble(&self, reference: &str, count: i32) -> PendingDebugRequest {
        self.ask(|client| client.disassemble(reference, count))
    }

    pub fn read_memory(&self, reference: &str, offset: i64, count: i32) -> PendingDebugRequest {
        self.ask(|client| client.read_memory(reference, offset, count))
    }

    pub fn prepare_goto(&self, file: &str, line: u32) -> PendingDebugRequest {
        self.ask(|client| client.prepare_goto(file, line))
    }

    pub fn goto_target(&self, found: &DebugGotoTargets, target: i32) -> PendingDebugRequest {
        self.ask(|client| client.goto_target(found, target))
    }

    /// Runs to a line (counted from 0). The answer is `DebugAnswer::RunToStarted`.
    pub fn run_to(&self, file: &str, line: u32) -> PendingDebugRequest {
        self.ask(|client| client.run_to(file, line))
    }

    pub fn step_instruction_over(&self) {
        self.shared.with(|client, _| client.step_instruction_over());
    }

    pub fn step_instruction_in(&self) {
        self.shared.with(|client, _| client.step_instruction_in());
    }

    /// Takes on the adapter's own requests (`runInTerminal`, `startDebugging`) named here, and no others.
    /// Nothing is run for the adapter without this. Call it before launch.
    pub fn route_reverse_requests(&self, commands: &[&str]) {
        self.shared
            .with(|client, _| client.route_reverse_requests(commands.iter().copied()));
    }

    /// The next of the adapter's requests that was routed to the host, which answers it with
    /// [`DebugSession::answer_reverse_request`].
    pub fn take_reverse_request(&self) -> Option<DebugReverseRequest> {
        self.shared.client().take_reverse_request()
    }

    pub fn answer_reverse_request(
        &self,
        seq: i64,
        outcome: Result<serde_json::Value, String>,
    ) -> bool {
        self.shared
            .with(|client, _| client.answer_reverse_request(seq, outcome))
    }

    pub fn answer_run_in_terminal(
        &self,
        seq: i64,
        outcome: Result<RunInTerminalOutcome, String>,
    ) -> bool {
        self.shared
            .with(|client, _| client.answer_run_in_terminal(seq, outcome))
    }

    // -- the end ------------------------------------------------------------------------------------

    /// Ends the session and the adapter's process, waiting a moment for them to go by themselves.
    pub fn dispose(&self) {
        if self.shared.disposed.swap(true, Ordering::SeqCst) {
            return;
        }
        // Closing an adapter while paused must resume an external process too: the disconnect is
        // acknowledged before the pipes are torn down
        let owned = self.shared.client().terminates_debuggee_on_stop();
        if !owned || self.shared.client().state() != DebugState::Ended {
            self.shared.with(|client, now| client.stop(now));
            let deadline = Instant::now() + Duration::from_secs(3);
            while self.shared.client().state() != DebugState::Ended && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
        }
        self.shared.with(|client, _| client.closed(None));
        self.shared
            .writer
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(mut child) = self.child.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let deadline = Instant::now() + Duration::from_millis(300);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(10))
                    }
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                }
            }
        }
        self.shared.arrived.notify_all();
    }
}

impl Drop for DebugSession {
    fn drop(&mut self) {
        self.dispose();
    }
}
