//! A language server run as a process and talked to over its stdin and
//! stdout. Native only: this is the part of Horizon.Tooling's `LanguageServer`
//! that owns a process, threads and a pipe, with all of its protocol behaviour
//! in the portable [`LanguageClient`] underneath.
//!
//! It is started with a root folder, told about a file as it is opened
//! ([`LanguageServer::open`]), synchronized as it changes
//! ([`LanguageServer::change`], with range updates when the server takes
//! them) and told when it is closed. Whatever the server publishes queues up
//! ([`LanguageServer::take_diagnostics`]) for the editor's thread to take on its
//! next tick. [`LanguageServer::set_woken`] is called on the reading thread
//! when anything arrives, for an application that sleeps between frames.
//! Anything asked before the server answered `initialize` waits in order, so a
//! file can be opened the moment the server is started. The process itself is
//! started on a thread of its own, since a busy system can take a second for it.
//!
//! Questions return a [`PendingRequest`], nothing here blocks until one is
//! waited on, and a request can be cancelled.

use std::io::{self, Read, Write};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::bounded::BoundedMap;
use crate::framing::{ContentLengthReader, ContentLengthWriter};
use crate::jsonrpc::JsonRpcMessage;
use crate::lsp::LspRange;
use crate::lsp_client::{Answer, ClientState, LanguageClient, RequestId};
use crate::lsp_features::CompletionTrigger;
use crate::lsp_navigation::{CodeLens, HierarchyItem, WorkspaceSymbol};
use crate::lsp_session::{
    ClientOptions, EditRequest, FileChange, Progress, PublishedDiagnostics, Question, Refresh, Said,
};

/// How many answers wait to be taken. Past it the oldest answer that nobody took is let go.
pub const MAILBOX_LIMIT: usize = 4096;

/// How long [`LanguageServer::dispose`] lets a server take to shut down and exit before it ends the
/// process. Editors dispose their servers as they close, so a hung one must not keep them open.
pub const DISPOSE_TIMEOUT: Duration = Duration::from_millis(250);

/// How much of the server's error output is kept, the end of it.
pub const ERROR_OUTPUT_LIMIT: usize = 8192;

type Woken = Box<dyn Fn() + Send + Sync>;

struct Shared {
    client: Mutex<LanguageClient>,
    // Answers by request, taken by whoever asked
    mailbox: Mutex<BoundedMap<RequestId, Answer>>,
    arrived: Condvar,
    writer: Mutex<Option<Sender<JsonRpcMessage>>>,
    woken: Mutex<Option<Woken>>,
    errors: Mutex<String>,
    // The process, once there is one
    child: Mutex<Option<Child>>,
    // Somebody may answer at the other end
    connected: AtomicBool,
    started: Instant,
    disposed: AtomicBool,
}

impl Shared {
    fn new(options: ClientOptions) -> (Arc<Self>, Receiver<JsonRpcMessage>) {
        let (sender, receiver) = mpsc::channel();
        let shared = Self {
            client: Mutex::new(LanguageClient::new(options)),
            mailbox: Mutex::new(BoundedMap::new(MAILBOX_LIMIT)),
            arrived: Condvar::new(),
            writer: Mutex::new(Some(sender)),
            woken: Mutex::new(None),
            errors: Mutex::new(String::new()),
            child: Mutex::new(None),
            connected: AtomicBool::new(false),
            started: Instant::now(),
            disposed: AtomicBool::new(false),
        };
        (Arc::new(shared), receiver)
    }

    fn child(&self) -> MutexGuard<'_, Option<Child>> {
        self.child
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn is_disposed(&self) -> bool {
        self.disposed.load(Ordering::SeqCst)
    }

    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn client(&self) -> MutexGuard<'_, LanguageClient> {
        self.client
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    // Does something with the client, then sends what it wants sent and hands out what was answered
    fn with<R>(&self, action: impl FnOnce(&mut LanguageClient, u64) -> R) -> R {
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

/// What a question to a server comes to, for whoever asked to take it when it is there.
pub struct PendingRequest {
    shared: Arc<Shared>,
    id: RequestId,
}

impl PendingRequest {
    pub fn id(&self) -> RequestId {
        self.id
    }

    /// The answer if it has come, taking it.
    pub fn try_take(&self) -> Option<Answer> {
        self.shared
            .mailbox
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.id)
    }

    /// Waits for the answer. `None` when it did not come in time, it can be waited for again.
    pub fn wait(&self, timeout: Duration) -> Option<Answer> {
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

    /// Cancels the request, the server is told and its late answer is let go.
    pub fn cancel(&self) -> bool {
        let id = self.id;
        self.shared.with(|client, _| client.cancel(id))
    }

    /// Lets go of the request: cancels it if it is still out and drops whatever answer is kept, so
    /// nothing waits in the mailbox for someone who no longer wants it.
    pub fn discard(&self) {
        self.cancel();
        self.try_take();
    }
}

/// A language server over a pipe.
pub struct LanguageServer {
    shared: Arc<Shared>,
    name: String,
    language_id: String,
    root_directory: String,
}

/// The process of a server and what is written to and read from it.
struct Launched {
    child: Child,
    input: ChildStdout,
    output: ChildStdin,
    errors: Option<ChildStderr>,
}

fn launch(command: &str, arguments: &[String], root_directory: &str) -> io::Result<Launched> {
    let mut process = build_command(command, arguments);
    process
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if std::path::Path::new(root_directory).is_dir() {
        process.current_dir(root_directory);
    }
    let mut child = process.spawn()?;
    let streams = (child.stdout.take(), child.stdin.take());
    let errors = child.stderr.take();
    match streams {
        (Some(input), Some(output)) => Ok(Launched {
            child,
            input,
            output,
            errors,
        }),
        _ => {
            end(&mut child);
            Err(io::Error::other("the process has no pipes"))
        }
    }
}

fn end(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Keeps the end of what a server says beside the protocol.
fn read_errors(shared: Arc<Shared>, mut errors: ChildStderr) {
    let _ = thread::Builder::new()
        .name("language-server-stderr".into())
        .spawn(move || {
            let mut buffer = [0u8; 2048];
            while let Ok(read) = errors.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                let mut text = shared.errors.lock().unwrap_or_else(|p| p.into_inner());
                text.push_str(&String::from_utf8_lossy(&buffer[..read]));
                if text.len() > ERROR_OUTPUT_LIMIT {
                    let mut cut = text.len() - ERROR_OUTPUT_LIMIT;
                    while !text.is_char_boundary(cut) {
                        cut += 1;
                    }
                    text.drain(..cut);
                }
            }
        });
}

/// Begins to write what waits in `receiver` and to read what the server says.
fn connect<R, W>(shared: &Arc<Shared>, receiver: Receiver<JsonRpcMessage>, input: R, output: W)
where
    R: Read + Send + 'static,
    W: Write + Send + 'static,
{
    shared.connected.store(true, Ordering::SeqCst);

    // The writer, one thread so what is sent goes out in the order it was made and a full pipe
    // never holds up the reader
    let writing = Arc::clone(shared);
    let _ = thread::Builder::new()
        .name("language-server-writer".into())
        .spawn(move || {
            let mut writer = ContentLengthWriter::new(output);
            for message in receiver {
                if writer.write_message(&message.to_value()).is_err() {
                    let _ = writing.with(|client, _| {
                        client.closed(Some("the connection to the language server was lost"))
                    });
                    writing.wake();
                    break;
                }
            }
        });

    // The reader
    let reading = Arc::clone(shared);
    let _ = thread::Builder::new()
        .name("language-server-reader".into())
        .spawn(move || {
            let mut reader = ContentLengthReader::new(input);
            let mut why = None;
            loop {
                match reader.read_message(false) {
                    Ok(Some(body)) if body.is_empty() => continue,
                    Ok(Some(body)) => {
                        if let Ok(message) = JsonRpcMessage::parse(&body) {
                            reading.with(|client, _| client.receive(message));
                            reading.wake();
                        }
                    }
                    Ok(None) => break,
                    Err(error) => {
                        if !reading.is_disposed() {
                            why = Some(error.to_string());
                        }
                        break;
                    }
                }
            }
            reading.with(|client, _| client.closed(why.as_deref()));
            reading.wake();
        });
}

impl LanguageServer {
    /// Starts a server's process in a folder and begins initializing it. It returns at once, whatever the system takes to start the
    /// process, and what is asked meanwhile waits. When the process can't be started, for example since the command isn't there,
    /// the server has [`failed`](Self::failure).
    pub fn start(mut options: ClientOptions, command: &str, arguments: &[String]) -> Self {
        options.process_id.get_or_insert(std::process::id());
        let (command, arguments) = (command.to_owned(), arguments.to_vec());
        let root_directory = options.root_directory.clone();
        Self::start_by(options, move || {
            launch(&command, &arguments, &root_directory)
        })
    }

    /// [`start`](Self::start) with `launch` for what starts the process, which runs on a thread of its own.
    fn start_by(
        options: ClientOptions,
        launch: impl FnOnce() -> io::Result<Launched> + Send + 'static,
    ) -> Self {
        let (server, receiver) = Self::new(options);
        let shared = Arc::clone(&server.shared);
        let starting = thread::Builder::new()
            .name("language-server-start".into())
            .spawn(move || match launch() {
                Ok(Launched {
                    mut child,
                    input,
                    output,
                    errors,
                }) => {
                    let mut place = shared.child();
                    // Nobody wants it any more, and nobody else knows that it runs
                    if shared.is_disposed() {
                        drop(place);
                        end(&mut child);
                        return;
                    }
                    *place = Some(child);
                    drop(place);
                    if let Some(errors) = errors {
                        read_errors(Arc::clone(&shared), errors);
                    }
                    connect(&shared, receiver, input, output);
                }
                Err(error) => {
                    let why = format!("can't start the process: {error}");
                    shared.with(|client, _| client.closed(Some(&why)));
                    shared.wake();
                }
            });
        if let Err(error) = starting {
            let why = format!("can't create a thread: {error}");
            server.shared.with(|client, _| client.closed(Some(&why)));
        }
        server
    }

    /// A server over streams that are already open, a server in the same process, or one a test provides.
    pub fn over<R, W>(options: ClientOptions, input: R, output: W, child: Option<Child>) -> Self
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        let (server, receiver) = Self::new(options);
        *server.shared.child() = child;
        connect(&server.shared, receiver, input, output);
        server
    }

    /// A server that nobody listens to yet. What it is told waits in the receiver.
    fn new(options: ClientOptions) -> (Self, Receiver<JsonRpcMessage>) {
        let (name, language_id, root_directory) = (
            options.name.clone(),
            options.language_id.clone(),
            options.root_directory.clone(),
        );
        let (shared, receiver) = Shared::new(options);

        // Time, for what is held back while typing and what waits to be asked about a still file
        let ticking: Weak<Shared> = Arc::downgrade(&shared);
        let _ = thread::Builder::new()
            .name("language-server-timer".into())
            .spawn(move || {
                while let Some(shared) = ticking.upgrade() {
                    if shared.is_disposed() {
                        break;
                    }
                    shared.with(|client, now| client.tick(now));
                    drop(shared);
                    thread::sleep(Duration::from_millis(50));
                }
            });

        shared.with(|client, _| client.start());
        (
            Self {
                shared,
                name,
                language_id,
                root_directory,
            },
            receiver,
        )
    }

    /// The server's process, for a host that reports what its helpers cost. `None` while it is being started, when the client runs
    /// over pipes of the host's own, or when the server has been taken down.
    pub fn process_id(&self) -> Option<u32> {
        self.shared.child().as_ref().map(Child::id)
    }

    /// What it is called in a configuration, csharp-ls, pyright, what a status bar says.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn language_id(&self) -> &str {
        &self.language_id
    }

    pub fn root_directory(&self) -> &str {
        &self.root_directory
    }

    /// Called on a thread of the server's when something arrives, for the editor's thread to be woken. A server that has failed
    /// before this calls it at once.
    pub fn set_woken(&self, woken: impl Fn() + Send + Sync + 'static) {
        *self.shared.woken.lock().unwrap_or_else(|p| p.into_inner()) = Some(Box::new(woken));
        if self.state() == ClientState::Failed {
            self.shared.wake();
        }
    }

    /// Whether initialize has been answered, after which what was asked goes straight out.
    pub fn is_ready(&self) -> bool {
        self.shared.client().is_ready()
    }

    pub fn state(&self) -> ClientState {
        self.shared.client().state()
    }

    /// Why it is not running any more, `None` while it is or before it was started.
    pub fn failure(&self) -> Option<String> {
        self.shared.client().failure().map(str::to_owned)
    }

    /// Whether its process is up or being started, and the connection open.
    pub fn is_running(&self) -> bool {
        let connected = !matches!(
            self.shared.client().state(),
            ClientState::Failed | ClientState::Stopped | ClientState::ShuttingDown
        );
        let alive = match self.shared.child().as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => true,
        };
        connected && alive
    }

    /// The last 8192 characters of the server's error output, including startup failures.
    pub fn error_output(&self) -> String {
        self.shared
            .errors
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Waits for the server to answer initialize. False when it failed or did not in time.
    pub fn wait_ready(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            match self.state() {
                ClientState::Ready => return true,
                ClientState::Failed | ClientState::Stopped | ClientState::ShuttingDown => {
                    return false;
                }
                _ => {}
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn ask(
        &self,
        asked: impl FnOnce(&mut LanguageClient, u64) -> Option<RequestId>,
    ) -> Option<PendingRequest> {
        let id = self.shared.with(asked)?;
        Some(PendingRequest {
            shared: Arc::clone(&self.shared),
            id,
        })
    }

    // -- the files open in it ----------------------------------------------------

    /// Tells the server a file is open, with its text as it is in the editor.
    pub fn open(&self, path: &str, text: &str) {
        self.shared.with(|client, _| client.open(path, text));
    }

    /// Tells the server a file is open, from a snapshot of its lines.
    pub fn open_lines(&self, path: &str, lines: Vec<String>) {
        self.shared.with(|client, _| client.open_lines(path, lines));
    }

    /// Synchronizes a changed file, a range update when the server supports incremental changes.
    pub fn change(&self, path: &str, text: &str) {
        self.shared
            .with(|client, now| client.change(path, text, now));
    }

    pub fn change_lines(&self, path: &str, lines: Vec<String>) {
        self.shared
            .with(|client, now| client.change_lines(path, lines, now));
    }

    /// How many lines the server's copy of a file has, when it takes edits of single lines.
    pub fn held_lines(&self, path: &str) -> Option<usize> {
        self.shared.with(|client, _| client.held_lines(path))
    }

    /// Sends edits of single lines. `false` when they don't fit what the server has, then it needs the whole text.
    pub fn splice_lines(&self, path: &str, splices: Vec<crate::LineSplice>) -> bool {
        self.shared
            .with(|client, now| client.splice_lines(path, splices, now))
    }

    /// Tells the server a file was closed, it says nothing more about it.
    pub fn close(&self, path: &str) {
        self.shared.with(|client, _| client.close(path));
    }

    /// Tells the server a file open in it was saved.
    pub fn saved(&self, path: &str, text: Option<String>) {
        self.shared.with(|client, _| client.saved(path, text));
    }

    /// Tells the server what changed on the disk in its workspace that is not open in it.
    pub fn files_changed(&self, changes: &[(String, FileChange)]) {
        self.shared.with(|client, _| client.files_changed(changes));
    }

    /// Changes what the server is told to be while it runs.
    pub fn change_settings(&self, settings: Option<Value>) {
        self.shared
            .with(|client, _| client.change_settings(settings));
    }

    // -- what it says --------------------------------------------------------------

    /// Takes what the server last said about a file, oldest first.
    pub fn take_diagnostics(&self) -> Option<PublishedDiagnostics> {
        self.shared
            .with(|client, _| client.session_mut().take_diagnostics())
    }

    /// Takes the next thing the server said for somebody to read.
    pub fn take_said(&self) -> Option<Said> {
        self.shared
            .with(|client, _| client.session_mut().take_said())
    }

    /// Takes the next notification of the server's own that [`ClientOptions::listens_to`] names.
    pub fn take_told(&self) -> Option<(String, Value)> {
        self.shared
            .with(|client, _| client.session_mut().take_told())
    }

    /// What the server is at work on and how far it is.
    pub fn progress(&self) -> Option<Progress> {
        self.shared.client().session().progress().cloned()
    }

    /// Whether a server that says when it has read the projects, as jdtls does, has said so.
    pub fn has_loaded(&self) -> bool {
        self.shared.client().session().has_loaded()
    }

    /// Takes the next question the server asked.
    pub fn take_question(&self) -> Option<Question> {
        self.shared
            .with(|client, _| client.session_mut().take_question())
    }

    pub fn answer_question(&self, token: u64, action: Option<&str>) {
        self.shared
            .with(|client, _| client.answer_question(token, action));
    }

    /// Takes the next edits the server asked to have made.
    pub fn take_edit_request(&self) -> Option<EditRequest> {
        self.shared
            .with(|client, _| client.session_mut().take_edit_request())
    }

    pub fn answer_edit(&self, token: u64, applied: bool, failure: Option<&str>) {
        self.shared
            .with(|client, _| client.answer_edit(token, applied, failure));
    }

    pub fn take_refresh(&self) -> Option<Refresh> {
        self.shared.with(|client, _| client.take_refresh())
    }

    /// Whether the server said it does something (`hoverProvider`, `renameProvider`).
    pub fn offers(&self, provider: &str) -> bool {
        self.shared.client().offers(provider)
    }

    /// How the server counts the columns of a line (UTF-16 unless it said otherwise).
    pub fn position_encoding(&self) -> crate::lsp::PositionEncodingKind {
        self.shared.client().position_encoding()
    }

    /// The version of a file's text the server was last told of, `None` for a file not open in it.
    pub fn document_version(&self, path: &str) -> Option<i32> {
        self.shared.client().document_version(path)
    }

    /// Whether the server asks for completion when this character is typed.
    pub fn triggers_completion(&self, character: char) -> bool {
        self.shared
            .client()
            .session()
            .capabilities()
            .triggers_completion(character)
    }

    // -- asking it ------------------------------------------------------------------

    /// Asks what can be written at a place, with what is offered made to replace from `word_start`.
    pub fn complete(
        &self,
        path: &str,
        line: u32,
        character: u32,
        word_start: u32,
        trigger: CompletionTrigger,
    ) -> PendingRequest {
        self.ask(|client, now| {
            Some(client.complete(path, line, character, word_start, trigger, now))
        })
        .expect("complete always asks")
    }

    /// What the name at a place is. `None` when the server does not do it, nothing was asked.
    pub fn hover(&self, path: &str, line: u32, character: u32) -> Option<PendingRequest> {
        self.ask(|client, _| client.hover(path, line, character))
    }

    pub fn definition(&self, path: &str, line: u32, character: u32) -> Option<PendingRequest> {
        self.ask(|client, _| client.definition(path, line, character))
    }

    pub fn declaration(&self, path: &str, line: u32, character: u32) -> Option<PendingRequest> {
        self.ask(|client, _| client.declaration(path, line, character))
    }

    pub fn type_definition(&self, path: &str, line: u32, character: u32) -> Option<PendingRequest> {
        self.ask(|client, _| client.type_definition(path, line, character))
    }

    pub fn implementation(&self, path: &str, line: u32, character: u32) -> Option<PendingRequest> {
        self.ask(|client, _| client.implementation(path, line, character))
    }

    pub fn references(
        &self,
        path: &str,
        line: u32,
        character: u32,
        include_declaration: bool,
    ) -> Option<PendingRequest> {
        self.ask(|client, _| client.references(path, line, character, include_declaration))
    }

    pub fn signature_help(&self, path: &str, line: u32, character: u32) -> Option<PendingRequest> {
        self.ask(|client, _| client.signature_help(path, line, character))
    }

    /// Signature help, with the argument to say is the current one when the server says none.
    pub fn signature_help_at(
        &self,
        path: &str,
        line: u32,
        character: u32,
        fallback_argument: i32,
    ) -> Option<PendingRequest> {
        self.ask(|client, _| client.signature_help_at(path, line, character, fallback_argument))
    }

    pub fn document_symbols(&self, path: &str) -> Option<PendingRequest> {
        self.ask(|client, _| client.document_symbols(path))
    }

    pub fn workspace_symbols(&self, query: &str, limit: usize) -> Option<PendingRequest> {
        self.ask(|client, _| client.workspace_symbols(query, limit))
    }

    pub fn resolve_workspace_symbol(&self, symbol: &WorkspaceSymbol) -> Option<PendingRequest> {
        self.ask(|client, _| client.resolve_workspace_symbol(symbol))
    }

    pub fn folding_ranges(&self, path: &str, line_count: u32) -> Option<PendingRequest> {
        self.ask(|client, _| client.folding_ranges(path, line_count))
    }

    pub fn code_lenses(&self, path: &str) -> Option<PendingRequest> {
        self.ask(|client, _| client.code_lenses(path))
    }

    pub fn resolve_code_lens(&self, lens: &CodeLens) -> Option<PendingRequest> {
        self.ask(|client, _| client.resolve_code_lens(lens))
    }

    pub fn inlay_hints(&self, path: &str, from_line: u32, to_line: u32) -> Option<PendingRequest> {
        self.ask(|client, _| client.inlay_hints(path, from_line, to_line))
    }

    pub fn prepare_call_hierarchy(
        &self,
        path: &str,
        line: u32,
        character: u32,
    ) -> Option<PendingRequest> {
        self.ask(|client, _| client.prepare_call_hierarchy(path, line, character))
    }

    pub fn incoming_calls(&self, item: &HierarchyItem) -> Option<PendingRequest> {
        self.ask(|client, _| client.incoming_calls(item))
    }

    pub fn outgoing_calls(&self, item: &HierarchyItem) -> Option<PendingRequest> {
        self.ask(|client, _| client.outgoing_calls(item))
    }

    pub fn prepare_type_hierarchy(
        &self,
        path: &str,
        line: u32,
        character: u32,
    ) -> Option<PendingRequest> {
        self.ask(|client, _| client.prepare_type_hierarchy(path, line, character))
    }

    pub fn supertypes(&self, item: &HierarchyItem) -> Option<PendingRequest> {
        self.ask(|client, _| client.supertypes(item))
    }

    pub fn subtypes(&self, item: &HierarchyItem) -> Option<PendingRequest> {
        self.ask(|client, _| client.subtypes(item))
    }

    pub fn document_highlights(
        &self,
        path: &str,
        line: u32,
        character: u32,
    ) -> Option<PendingRequest> {
        self.ask(|client, _| client.document_highlights(path, line, character))
    }

    pub fn selection_ranges(
        &self,
        path: &str,
        line: u32,
        character: u32,
    ) -> Option<PendingRequest> {
        self.ask(|client, _| client.selection_ranges(path, line, character))
    }

    /// Whether the server formats as this character is typed.
    pub fn triggers_formatting(&self, character: char) -> bool {
        self.shared.client().triggers_formatting(character)
    }

    pub fn format_on_type(
        &self,
        path: &str,
        line: u32,
        character: u32,
        typed: char,
        tab_size: u32,
        insert_spaces: bool,
    ) -> Option<PendingRequest> {
        self.ask(|client, _| {
            client.format_on_type(path, line, character, typed, tab_size, insert_spaces)
        })
    }

    /// The semantic tokens of a file, what changed since the last when the server does that.
    pub fn semantic_tokens(&self, path: &str, line_count: u32) -> Option<PendingRequest> {
        self.ask(|client, _| client.semantic_tokens(path, line_count))
    }

    pub fn prepare_rename(&self, path: &str, line: u32, character: u32) -> Option<PendingRequest> {
        self.ask(|client, _| client.prepare_rename(path, line, character))
    }

    pub fn rename(
        &self,
        path: &str,
        line: u32,
        character: u32,
        new_name: &str,
    ) -> Option<PendingRequest> {
        self.ask(|client, _| client.rename(path, line, character, new_name))
    }

    /// What the new names of files and folders change in other files, see [`LanguageClient::rename_files`].
    pub fn rename_files(&self, files: &[(String, String, bool)]) -> Option<PendingRequest> {
        self.ask(|client, _| client.rename_files(files))
    }

    pub fn format(&self, path: &str, tab_size: u32, insert_spaces: bool) -> Option<PendingRequest> {
        self.ask(|client, _| client.format(path, tab_size, insert_spaces))
    }

    pub fn format_range(
        &self,
        path: &str,
        range: LspRange,
        tab_size: u32,
        insert_spaces: bool,
    ) -> Option<PendingRequest> {
        self.ask(|client, _| client.format_range(path, range, tab_size, insert_spaces))
    }

    pub fn code_actions(
        &self,
        path: &str,
        range: LspRange,
        only: Option<&str>,
    ) -> Option<PendingRequest> {
        self.ask(|client, _| client.code_actions(path, range, only))
    }

    pub fn resolve_completion(&self, item: Value) -> PendingRequest {
        self.ask(|client, _| Some(client.resolve_completion(item)))
            .expect("resolve always asks")
    }

    pub fn resolve_code_action(&self, item: Value) -> PendingRequest {
        self.ask(|client, _| Some(client.resolve_code_action(item)))
            .expect("resolve always asks")
    }

    /// Asks for something of the server's own that the protocol does not name (an extension such as
    /// `hidl/layoutTree`). Nothing blocks: the answer ([`Answer::Custom`], or [`Answer::Failed`] for
    /// an error the server answered with or a server that stopped) is taken from the request. `None`
    /// for a method the client keeps for itself (the lifecycle, cancellation, `textDocument/did*`).
    /// It goes out behind every change already made, in order, so the server reads what the host has.
    /// See [`crate::lsp_custom`] for the typed way.
    pub fn custom_request(&self, method: &str, params: Value) -> Option<PendingRequest> {
        self.ask(|client, _| client.custom_request(method, params))
    }

    /// Tells the server something of its own that wants no answer. False for a reserved method or a
    /// server that has stopped.
    pub fn custom_notification(&self, method: &str, params: Value) -> bool {
        self.shared
            .with(|client, _| client.custom_notification(method, params))
    }

    /// Runs a command of the server's (a fix's), which may ask for edits back.
    pub fn execute_command(&self, command: &Value) -> Option<PendingRequest> {
        self.ask(|client, _| client.execute_command(command))
    }

    /// Asks what is wrong with an open file at once, for a server that offers it.
    pub fn pull_diagnostics_now(&self, path: &str) -> bool {
        self.shared
            .with(|client, _| client.pull_diagnostics_now(path))
    }

    // -- the end ----------------------------------------------------------------------

    /// Asks the server to shut down and ends its process, giving it [`DISPOSE_TIMEOUT`] to go by
    /// itself.
    pub fn dispose(&self) {
        self.dispose_within(DISPOSE_TIMEOUT);
    }

    /// [`dispose`](Self::dispose) with another limit: three fifths of `timeout` for the answer to
    /// `shutdown`, and what is left of it for the process to exit, which is killed after that.
    /// Only the first of any number of calls does something.
    pub fn dispose_within(&self, timeout: Duration) {
        let started = Instant::now();
        if self.shared.disposed.swap(true, Ordering::SeqCst) {
            return;
        }
        let pending = self.shared.with(|client, _| client.shutdown());
        // A server whose process is still being started can't answer
        if let Some(id) = pending.filter(|_| self.shared.connected.load(Ordering::SeqCst)) {
            let request = PendingRequest {
                shared: Arc::clone(&self.shared),
                id,
            };
            let _ = request.wait(timeout * 3 / 5);
        }
        // Dropping the sender ends the writer thread, which closes the server's stdin
        self.shared
            .writer
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        self.shared.with(|client, _| client.closed(None));
        let child = self.shared.child().take();
        if let Some(mut child) = child {
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if started.elapsed() < timeout => {
                        let left = timeout.saturating_sub(started.elapsed());
                        thread::sleep(left.min(Duration::from_millis(5)));
                    }
                    _ => {
                        end(&mut child);
                        break;
                    }
                }
            }
        }
        self.shared.arrived.notify_all();
    }
}

impl Drop for LanguageServer {
    fn drop(&mut self) {
        self.dispose();
    }
}

fn build_command(command: &str, arguments: &[String]) -> Command {
    #[cfg(windows)]
    {
        let resolved = resolve_windows_command(command);
        let is_batch = resolved
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
        if is_batch {
            let mut cmd = crate::process::hidden("cmd.exe");
            cmd.arg("/d").arg("/c").arg(&resolved).args(arguments);
            return cmd;
        }
        let mut cmd = crate::process::hidden(resolved);
        cmd.args(arguments);
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = crate::process::hidden(command);
        cmd.args(arguments);
        cmd
    }
}

#[cfg(any(windows, test))]
fn windows_pathext() -> Vec<String> {
    let raw = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned());
    let mut exts = Vec::new();
    for preferred in [".exe", ".cmd", ".bat", ".com"] {
        exts.push(preferred.to_owned());
    }
    for part in raw.split(';') {
        let trimmed = part.trim().to_ascii_lowercase();
        if trimmed.starts_with('.') && !exts.contains(&trimmed) {
            exts.push(trimmed);
        }
    }
    exts
}

/// Resolves a Windows command checking `PATHEXT` (`.exe`, `.cmd`, `.bat`, `.com` first)
/// before any extensionless POSIX shim file (such as `npm`'s `#!/bin/sh` wrappers).
#[cfg(any(windows, test))]
fn resolve_windows_command_in(
    command: &str,
    search_dirs: &[std::path::PathBuf],
    exts: &[String],
) -> Option<std::path::PathBuf> {
    let raw = std::path::Path::new(command);
    let has_sep = command.contains('\\') || command.contains('/');
    let has_ext = raw.extension().is_some();

    let probe_dir = |base: &std::path::Path| -> Option<std::path::PathBuf> {
        if has_ext && base.is_file() {
            return Some(base.to_path_buf());
        }
        let name = base.file_name()?.to_str()?;
        let parent = base.parent()?;
        for ext in exts {
            let candidate = parent.join(format!("{name}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    };

    if has_sep {
        if let Some(found) = probe_dir(raw) {
            return Some(found);
        }
        return raw.is_file().then(|| raw.to_path_buf());
    }

    let mut extensionless: Option<std::path::PathBuf> = None;
    for dir in search_dirs {
        let base = dir.join(command);
        if let Some(found) = probe_dir(&base) {
            return Some(found);
        }
        if extensionless.is_none() && base.is_file() {
            extensionless = Some(base);
        }
    }
    extensionless
}

#[cfg(windows)]
fn resolve_windows_command(command: &str) -> std::path::PathBuf {
    let dirs: Vec<std::path::PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let exts = windows_pathext();
    resolve_windows_command_in(command, &dirs, &exts)
        .unwrap_or_else(|| std::path::PathBuf::from(command))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn until(is: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        while !is() {
            assert!(Instant::now() < end, "it takes too long");
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_command_that_is_not_there_is_a_server_that_failed() {
        let options = ClientOptions::new("nobody", "text", ".");
        let server = LanguageServer::start(options, "no-such-language-server", &[]);
        let hears = || {
            let (tells, told) = mpsc::channel();
            server.set_woken(move || drop(tells.send(())));
            told.recv_timeout(Duration::from_secs(60))
                .expect("it says so");
        };
        hears();
        let why = server.failure().expect("it failed");
        assert!(why.starts_with("can't start the process: "), "{why}");
        assert!(!server.is_running() && server.process_id().is_none());
        hears(); // also for somebody who only listens now
    }

    /// The process is held back until the test lets it go, so this would never end if anything here waited for it.
    #[test]
    fn nothing_waits_for_the_process_to_start() {
        let (go, may_go) = mpsc::channel::<()>();
        let options = ClientOptions::new("slow", "text", ".");
        let server = LanguageServer::start_by(options.clone(), move || {
            let _ = may_go.recv();
            Err(io::Error::other("the test says so"))
        });
        server.open("a.txt", "one");
        server.change("a.txt", "two");
        assert!(server.is_running() && !server.is_ready());
        assert_eq!(server.process_id(), None);
        drop(go);
        until(|| server.state() == ClientState::Failed);
        assert_eq!(
            server.failure().as_deref(),
            Some("can't start the process: the test says so")
        );

        // One that nobody wants any more isn't waited for either, and is ended as soon as it is there
        let (go, may_go) = mpsc::channel::<()>();
        let (tells, ended) = mpsc::channel();
        let server = LanguageServer::start_by(options, move || {
            let _ = may_go.recv();
            let (command, arguments) = if cfg!(windows) {
                ("ping", ["-n", "30", "127.0.0.1"].as_slice())
            } else {
                ("sleep", ["30"].as_slice())
            };
            let arguments: Vec<String> = arguments.iter().map(|a| (*a).to_owned()).collect();
            let started = launch(command, &arguments, ".")?;
            let _ = tells.send(started.child.id());
            Ok(started)
        });
        let shared = Arc::clone(&server.shared);
        let started = Instant::now();
        server.dispose();
        assert!(
            started.elapsed() < DISPOSE_TIMEOUT / 2,
            "nobody is there who could answer"
        );
        assert_eq!(server.state(), ClientState::Stopped);
        drop(go);
        ended
            .recv_timeout(Duration::from_secs(60))
            .expect("it was started");
        // The thread lets go of what it shares once it has ended the process
        drop(server);
        until(|| Arc::strong_count(&shared) == 1);
        assert!(shared.child().is_none());
    }

    #[test]
    fn a_server_that_never_answers_is_ended_in_time() {
        // Runs for half a minute and reads nothing
        let (command, arguments) = if cfg!(windows) {
            ("ping", ["-n", "30", "127.0.0.1"].as_slice())
        } else {
            ("sleep", ["30"].as_slice())
        };
        let arguments: Vec<String> = arguments.iter().map(|a| (*a).to_owned()).collect();
        // The default and a limit of the caller's own
        for (within, most) in [(None, 250), (Some(Duration::from_millis(40)), 40)] {
            let server = LanguageServer::start(
                ClientOptions::new("silent", "text", "."),
                command,
                &arguments,
            );
            assert!(
                server.is_running(),
                "while its process is being started too"
            );
            until(|| server.process_id().is_some());
            assert!(server.is_running());
            let started = Instant::now();
            match within {
                Some(timeout) => server.dispose_within(timeout),
                None => server.dispose(),
            }
            let took = started.elapsed();
            assert!(
                took >= Duration::from_millis(most * 9 / 10),
                "it had its time: {took:?}"
            );
            // The program goes on for half a minute if nobody ends it. How long Windows needs to end one depends on what
            // else it has to do.
            assert!(took < Duration::from_secs(15), "{took:?}");
            assert!(server.shared.child().is_none());
            assert!(!server.is_running());
            // A second time there is nothing left to wait for
            let again = Instant::now();
            server.dispose_within(Duration::from_secs(15));
            drop(server);
            assert!(again.elapsed() < Duration::from_secs(10), "it waited again");
        }
    }

    #[test]
    fn windows_command_resolution_prefers_cmd_over_extensionless_shim() {
        let dir =
            std::env::temp_dir().join(format!("horizon_lsp_resolve_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let shim = dir.join("pyright-langserver");
        let cmd = dir.join("pyright-langserver.cmd");
        std::fs::write(&shim, "#!/bin/sh\necho posix\n").unwrap();
        std::fs::write(&cmd, "@echo off\r\necho cmd\r\n").unwrap();

        let exts = vec![
            ".exe".to_owned(),
            ".cmd".to_owned(),
            ".bat".to_owned(),
            ".com".to_owned(),
        ];
        let resolved = resolve_windows_command_in("pyright-langserver", &[dir.clone()], &exts);
        assert_eq!(resolved, Some(cmd.clone()));

        let direct_cmd = resolve_windows_command_in(shim.to_str().unwrap(), &[], &exts);
        assert_eq!(direct_cmd, Some(cmd));

        let exe = dir.join("pyright-langserver.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let resolved_exe = resolve_windows_command_in("pyright-langserver", &[dir.clone()], &exts);
        assert_eq!(resolved_exe, Some(exe.clone()));

        let direct_exe = resolve_windows_command_in(shim.to_str().unwrap(), &[], &exts);
        assert_eq!(direct_exe, Some(exe));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
