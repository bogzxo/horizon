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
//! let session = DebugSession::start("netcoredbg", &["--interpreter=vscode".into()], None, true)?;
//! session.launch(LaunchOptions::new(dll, folder), breakpoints);
//! while let Some(happened) = session.take_event() { /* ... */ }
//! ```

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::Path;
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
use crate::joined_sessions::{Beside, SERVES};

/// How many answers wait to be taken. Past it the oldest answer that nobody took is let go.
pub const MAILBOX_LIMIT: usize = 4096;

/// Stands in an argument of an adapter for the port it is to connect to.
pub const PORT: &str = "{port}";

/// Stands in the only argument of an adapter that listens already, in front of its port. Nothing is started for it then.
pub const LISTENS: &str = "{listens}";

/// How long an adapter may take to connect.
const CONNECTS_WITHIN: Duration = Duration::from_secs(20);

type Woken = Box<dyn Fn() + Send + Sync>;

/// The connection of an adapter that hasn't connected yet. Whoever reads or writes first waits for it.
struct Awaited {
    connected: Arc<(Mutex<Option<Result<TcpStream, String>>>, Condvar)>,
    stream: Option<TcpStream>,
}

/// The port of an adapter that listens already.
fn listens_on(arguments: &[String]) -> Option<u16> {
    arguments.first()?.strip_prefix(LISTENS)?.parse().ok()
}

/// What is written to an adapter that listens. The connection ends with it, since no process does.
struct Leaves(TcpStream);

impl Write for Leaves {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Drop for Leaves {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

/// The two directions to an adapter that talks over its pipes or a connection, and its process if this program started it.
pub(crate) struct Streams {
    pub(crate) input: Box<dyn Read + Send>,
    pub(crate) output: Box<dyn Write + Send>,
    pub(crate) child: Option<Child>,
    /// What the program writes past the adapter, by its category, and what is told when a pipe is closed.
    pub(crate) pipes: Vec<(&'static str, Box<dyn Read + Send>, Option<Arc<AtomicBool>>)>,
}

impl Streams {
    pub(crate) fn start(mut process: Command, arguments: &[String]) -> io::Result<Self> {
        if let Some(port) = listens_on(arguments) {
            let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
            stream.set_nodelay(true)?;
            let input = Box::new(stream.try_clone()?);
            return Ok(Self { input, output: Box::new(Leaves(stream)), child: None, pipes: Vec::new() });
        }
        if arguments.iter().any(|argument| argument.contains(PORT)) {
            return Self::connecting(process, arguments);
        }
        process
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = process.spawn()?;
        let input = child.stdout.take().ok_or_else(|| io::Error::other("no stdout"))?;
        let output = child.stdin.take().ok_or_else(|| io::Error::other("no stdin"))?;
        // What it says on stderr is nobody's, but it is read so the pipe never fills and stops it
        if let Some(mut errors) = child.stderr.take() {
            let _ = thread::Builder::new()
                .name("debug-adapter-stderr".into())
                .spawn(move || {
                    let mut sink = [0u8; 2048];
                    while matches!(errors.read(&mut sink), Ok(read) if read > 0) {}
                });
        }
        Ok(Self { input: Box::new(input), output: Box::new(output), child: Some(child), pipes: Vec::new() })
    }

    fn connecting(mut process: Command, arguments: &[String]) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port().to_string();
        process
            .args(arguments.iter().map(|argument| argument.replace(PORT, &port)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = process.spawn()?;
        // An adapter takes about a second until it connects, which the threads of the session wait for.
        let ended = Arc::new(AtomicBool::new(false));
        let input = Awaited::on(listener, Arc::clone(&ended))?;
        let output = input.other();
        let mut pipes: Vec<(&'static str, Box<dyn Read + Send>, Option<Arc<AtomicBool>>)> = Vec::new();
        if let Some(pipe) = child.stdout.take() {
            pipes.push(("stdout", Box::new(pipe), Some(ended)));
        }
        if let Some(pipe) = child.stderr.take() {
            pipes.push(("stderr", Box::new(pipe), None));
        }
        Ok(Self { input: Box::new(input), output: Box::new(output), child: Some(child), pipes })
    }
}

/// Hands on what a program writes into `pipe`, and says in `ended` when it closed it.
pub(crate) fn hand_on(
    category: &'static str,
    mut pipe: Box<dyn Read + Send>,
    ended: Option<Arc<AtomicBool>>,
    mut to: impl FnMut(String) + Send + 'static,
) {
    let _ = thread::Builder::new().name(format!("debuggee-{category}")).spawn(move || {
        let (mut bytes, mut held) = ([0u8; 4096], Vec::new());
        while let Ok(read) = pipe.read(&mut bytes)
            && read > 0
        {
            held.extend_from_slice(&bytes[..read]);
            to(whole_letters(&mut held));
        }
        if let Some(ended) = ended {
            ended.store(true, Ordering::SeqCst);
        }
    });
}

impl Awaited {
    /// Waits for whoever connects to `listener`, until `ended` says that the adapter is gone.
    fn on(listener: TcpListener, ended: Arc<AtomicBool>) -> io::Result<Self> {
        listener.set_nonblocking(true)?;
        let connected = Arc::new((Mutex::new(None), Condvar::new()));
        let answer = Arc::clone(&connected);
        thread::Builder::new().name("debug-adapter-connects".into()).spawn(move || {
            let until = Instant::now() + CONNECTS_WITHIN;
            let stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        // A message is written in two parts, and the second must not wait until the first is confirmed.
                        break stream.set_nonblocking(false).and_then(|()| stream.set_nodelay(true)).map(|()| stream);
                    }
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock
                            && Instant::now() < until
                            && !ended.load(Ordering::SeqCst) =>
                    {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => break Err(error),
                }
            };
            let stream = stream.map_err(|_| "the debugger exited or didn't connect".to_owned());
            *answer.0.lock().unwrap_or_else(|p| p.into_inner()) = Some(stream);
            answer.1.notify_all();
        })?;
        Ok(Self { connected, stream: None })
    }

    /// The other direction of the same connection.
    fn other(&self) -> Self {
        Self { connected: Arc::clone(&self.connected), stream: None }
    }

    fn stream(&mut self) -> io::Result<&mut TcpStream> {
        if self.stream.is_none() {
            let mut answer = self.connected.0.lock().unwrap_or_else(|p| p.into_inner());
            while answer.is_none() {
                answer = self.connected.1.wait(answer).unwrap_or_else(|p| p.into_inner());
            }
            match answer.as_ref() {
                Some(Ok(stream)) => self.stream = Some(stream.try_clone()?),
                Some(Err(why)) => return Err(io::Error::other(why.clone())),
                None => {}
            }
        }
        self.stream.as_mut().ok_or_else(|| io::Error::other("not connected"))
    }
}

impl Read for Awaited {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.stream()?.read(bytes)
    }
}

impl Write for Awaited {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.stream()?.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream()?.flush()
    }
}

/// Takes the text out of `held`, all but a letter at its end whose last bytes haven't come yet.
fn whole_letters(held: &mut Vec<u8>) -> String {
    let end = match std::str::from_utf8(held) {
        // Without a length it ends in the middle of one. Bytes that are no text are shown as such.
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        _ => held.len(),
    };
    let text = String::from_utf8_lossy(&held[..end]).into_owned();
    held.drain(..end);
    text
}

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
    /// It runs in `folder`, or without one in that of this program. Most adapters start what they debug in the folder that
    /// [`LaunchOptions`](crate::LaunchOptions) names, but one that runs the program itself, as that of HIDL does, has to be in it.
    /// `terminate_debuggee_on_stop` is false for an externally started process that is left running
    /// when debugging ends. With [`PORT`] in an argument the adapter connects to that port of this machine and talks
    /// over it. What comes out of its pipes is what the program writes, which has them from the adapter. With [`SERVES`] the
    /// adapter is a server. With [`LISTENS`] and a port as the only argument it listens there already, and `command` is only its name.
    pub fn start(
        command: &str,
        arguments: &[String],
        folder: Option<&Path>,
        terminate_debuggee_on_stop: bool,
    ) -> io::Result<Self> {
        let mut process = crate::process::hidden(command);
        if let Some(folder) = folder {
            process.current_dir(folder);
        }
        if arguments.iter().any(|argument| argument.contains(SERVES)) {
            return Self::start_joined(process, arguments, terminate_debuggee_on_stop, Vec::new());
        }
        let Streams { input, output, child, pipes } = Streams::start(process, arguments)?;
        let session = Self::over(input, output, child, terminate_debuggee_on_stop);
        for (category, pipe, ended) in pipes {
            let shared = Arc::clone(&session.shared);
            hand_on(category, pipe, ended, move |text| {
                shared.with(|client, _| client.program_wrote(category, &text));
                shared.wake();
            });
        }
        Ok(session)
    }

    /// Starts an adapter as [`start`](Self::start) does, and with its program those of other adapters in the same session, such
    /// as the page and the server that it asks. Threads have the name of their program in front, and all of them end with the
    /// first one.
    pub fn start_together(
        command: &str,
        arguments: &[String],
        folder: Option<&Path>,
        terminate_debuggee_on_stop: bool,
        others: Vec<Beside>,
    ) -> io::Result<Self> {
        if others.is_empty() {
            return Self::start(command, arguments, folder, terminate_debuggee_on_stop);
        }
        let mut process = crate::process::hidden(command);
        if let Some(folder) = folder {
            process.current_dir(folder);
        }
        Self::start_joined(process, arguments, terminate_debuggee_on_stop, others)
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
                            client.closed(Some("the connection to the debugger was lost"))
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

    /// The exception filters to break on or not when the session is configured, by id. Set before launch.
    pub fn choose_exception_filters(&self, choice: BTreeMap<String, bool>) {
        self.shared
            .with(|client, _| client.choose_exception_filters(choice));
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

    /// Starts another program in the session, see [`DebugClient::launch_beside`].
    pub fn launch_beside(&self, configuration: serde_json::Value) -> PendingDebugRequest {
        self.ask(|client| client.launch_beside(configuration))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_adapter_that_connects_late_is_waited_for() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let place = listener.local_addr().unwrap();
        let mut input = Awaited::on(listener, Arc::new(AtomicBool::new(false))).unwrap();
        let mut output = input.other();
        let adapter = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            let mut stream = TcpStream::connect(place).unwrap();
            let mut asked = [0; 3];
            stream.read_exact(&mut asked).unwrap();
            stream.write_all(b"yes").unwrap();
            asked
        });
        output.write_all(b"ok?").unwrap();
        let mut answer = [0; 3];
        input.read_exact(&mut answer).unwrap();
        assert_eq!((&answer, &adapter.join().unwrap()), (b"yes", b"ok?"));
    }

    #[test]
    fn an_adapter_runs_in_the_folder_it_is_given() {
        let folder = std::env::temp_dir().join(format!("adapter-in-its-folder-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (shell, line) = if cfg!(windows) { ("cmd", ["/d", "/c", "echo it> here.txt"].as_slice()) } else { ("sh", ["-c", "echo it > here.txt"].as_slice()) };
        let arguments: Vec<String> = line.iter().map(|&word| word.to_owned()).collect();
        let session = DebugSession::start(shell, &arguments, Some(&folder), true).unwrap();
        let end = Instant::now() + Duration::from_secs(20);
        while !folder.join("here.txt").is_file() && Instant::now() < end {
            thread::sleep(Duration::from_millis(10));
        }
        let wrote = folder.join("here.txt").is_file();
        drop(session);
        let _ = std::fs::remove_dir_all(&folder);
        assert!(wrote);
    }

    #[test]
    fn an_adapter_that_listens_is_only_connected_to() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let here = [format!("{LISTENS}{}", listener.local_addr().unwrap().port())];
        let adapter = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = ContentLengthReader::new(stream.try_clone().unwrap());
            let asked: serde_json::Value = serde_json::from_slice(&reader.read_message(true).unwrap().unwrap()).unwrap();
            // The connection has to end with the session, as nothing here is killed.
            let refusal = serde_json::json!({ "seq": 1, "type": "response", "request_seq": asked["seq"], "success": false, "command": "initialize", "message": "no Java" });
            ContentLengthWriter::new(stream).write_message(&refusal).unwrap();
            while let Ok(Some(_)) = reader.read_message(true) {}
            asked["arguments"]["adapterID"].clone()
        });
        let session = DebugSession::start("java-debug", &here, None, true).unwrap();
        let kind = crate::dap_session::JAVA.to_owned();
        session.launch(LaunchOptions { kind, ..LaunchOptions::new("", ".") }, Vec::new());
        assert!(!session.wait_started(Duration::from_secs(20)));
        assert!(session.failed().is_some_and(|why| why.contains("no Java")), "{:?}", session.failed());
        drop(session);
        assert_eq!(adapter.join().unwrap(), "java");
        assert!(DebugSession::start("java-debug", &here, None, true).is_err(), "nobody listens there any more");
    }

    #[test]
    fn an_adapter_that_ended_is_not_waited_for() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut input = Awaited::on(listener, Arc::new(AtomicBool::new(true))).unwrap();
        assert!(input.read(&mut [0; 3]).is_err());
    }

    #[test]
    fn a_letter_that_came_in_two_parts_is_whole() {
        let mut held = "aé".as_bytes()[..2].to_vec();
        assert_eq!(whole_letters(&mut held), "a");
        held.push("é".as_bytes()[1]);
        assert_eq!(whole_letters(&mut held), "é");
        held.extend([b'b', 0xFF, b'c']);
        assert_eq!(whole_letters(&mut held), "b\u{FFFD}c");
        assert!(held.is_empty());
    }
}
