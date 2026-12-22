//! What the editor tools do with the tooling service that needs no window: how a server or an
//! adapter is reached, which server a file belongs to, how a server is started, restarted and
//! stopped, how the debug session is started again, and what Escape cancels. The scene calls these
//! and the workflow tests call the same ones.
//!
//! Nothing here starts anything by itself. Each function that connects a server or an adapter is
//! called for a launch the user asked for with a key or a button.
//!
//! A server or an adapter is reached in one of two ways, tried in this order:
//!
//! 1. A [`MessageLink`] the host gave in [`Links`] for it: a WebSocket, a worker's port, a pipe the
//!    host owns. This is the only way in a browser, and it is the way the tests have.
//! 2. A program started directly (no shell), on a host that starts programs.
//!
//! On a host that does neither the launch fails with [`LaunchError::NoTransport`]: no server is
//! implied to exist.

use std::collections::HashMap;

use horizon::tooling::{DapMessage, DebugClient, DebugState, JsonRpcMessage};
use horizon::ui::tooling::{
    ClientDebug, ClientLanguage, DebugBackend, DebugCommand, DocumentId, EditorSet,
    LanguageBackend, LanguageEvent, LanguageUi, MessageLink, ToolingService,
};

use super::launch::{
    AdapterLaunch, LaunchError, ServerLaunch, ServerSpec, Session, can_start_processes,
};
use super::report::{FileStatus, Lifecycle, ServerView};

/// A link to a language server the host has.
pub type LanguageLink = Box<dyn MessageLink<JsonRpcMessage>>;
/// A link to a debug adapter the host has.
pub type DebugLink = Box<dyn MessageLink<DapMessage>>;

/// The links the host gives for servers and adapters it reaches itself. A link is used once, by the
/// start of the server it was given for.
#[derive(Default)]
pub struct Links {
    languages: HashMap<String, LanguageLink>,
    debug: Option<DebugLink>,
}

impl Links {
    /// The link for the language server of that name (the name its launch has, trimmed).
    #[allow(dead_code)] // given by the page that hosts the example, and by the workflow tests
    pub fn offer_language(&mut self, name: &str, link: LanguageLink) {
        self.languages.insert(name.trim().to_owned(), link);
    }

    /// The link for the debug adapter.
    #[allow(dead_code)] // given by the page that hosts the example, and by the workflow tests
    pub fn offer_debug(&mut self, link: DebugLink) {
        self.debug = Some(link);
    }

    #[allow(dead_code)] // read by the workflow tests
    pub fn has_language(&self, name: &str) -> bool {
        self.languages.contains_key(name)
    }

    #[allow(dead_code)] // read by the workflow tests
    pub fn has_debug(&self) -> bool {
        self.debug.is_some()
    }
}

/// How a server or an adapter is reached: the links the host gave, then programs.
pub struct Transports {
    links: Links,
    path_variable: Option<String>,
}

impl Transports {
    pub fn new(links: Links) -> Self {
        Self {
            links,
            path_variable: std::env::var("PATH").ok(),
        }
    }

    /// The folders programs are looked for in, instead of the PATH of this process.
    #[allow(dead_code)] // read by the workflow tests
    pub fn with_path(mut self, path: Option<String>) -> Self {
        self.path_variable = path;
        self
    }

    #[allow(dead_code)] // read by the workflow tests
    pub fn links(&self) -> &Links {
        &self.links
    }

    /// Where the page that hosts the editor gives the link of a server or an adapter it reaches.
    #[allow(dead_code)] // given by the page that hosts the example, and by the workflow tests
    pub fn links_mut(&mut self) -> &mut Links {
        &mut self.links
    }

    /// Reaches the language server a launch describes. Nothing is changed when it fails.
    pub fn language(
        &mut self,
        launch: &ServerLaunch,
    ) -> Result<(Box<dyn LanguageBackend>, ServerSpec), LaunchError> {
        let spec = launch.spec()?;
        if let Some(link) = self.links.languages.remove(&spec.options.name) {
            let backend = ClientLanguage::start(spec.options.clone()).with_link(link);
            return Ok((Box::new(backend), spec));
        }
        if !can_start_processes() {
            return Err(LaunchError::NoTransport(format!(
                "the language server {}",
                spec.options.name
            )));
        }
        let plan = launch.plan(self.path_variable.as_deref())?;
        let program = text_of(&plan.program)?;
        let backend = start_language_process(&plan.options, &program, &plan.arguments)?;
        Ok((
            backend,
            ServerSpec {
                extensions: plan.extensions,
                options: plan.options,
            },
        ))
    }

    /// Reaches the debug adapter a launch describes, with what it is asked to do. Nothing is changed
    /// when it fails.
    pub fn debug(
        &mut self,
        launch: &AdapterLaunch,
    ) -> Result<(Box<dyn DebugBackend>, Session), LaunchError> {
        let session = launch.session()?;
        if let Some(link) = self.links.debug.take() {
            let backend = ClientDebug::new(DebugClient::new()).with_link(link);
            return Ok((Box::new(backend), session));
        }
        if !can_start_processes() {
            return Err(LaunchError::NoTransport("the debug adapter".to_owned()));
        }
        let plan = launch.plan(self.path_variable.as_deref())?;
        let program = text_of(&plan.program)?;
        let backend = start_debug_process(&program, &plan.arguments)?;
        Ok((backend, plan.session))
    }
}

fn text_of(program: &std::path::Path) -> Result<String, LaunchError> {
    program
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| LaunchError::Refused {
            program: program.display().to_string(),
            why: "the path is not text".to_owned(),
        })
}

#[cfg(not(target_arch = "wasm32"))]
fn start_language_process(
    options: &horizon::tooling::ClientOptions,
    program: &str,
    arguments: &[String],
) -> Result<Box<dyn LanguageBackend>, LaunchError> {
    let server = horizon::tooling::LanguageServer::start(options.clone(), program, arguments)
        .map_err(|error| LaunchError::Refused {
            program: program.to_owned(),
            why: error.to_string(),
        })?;
    Ok(Box::new(horizon::ui::tooling::NativeLanguage::new(server)))
}

#[cfg(target_arch = "wasm32")]
fn start_language_process(
    _options: &horizon::tooling::ClientOptions,
    _program: &str,
    _arguments: &[String],
) -> Result<Box<dyn LanguageBackend>, LaunchError> {
    Err(LaunchError::NoProcesses)
}

#[cfg(not(target_arch = "wasm32"))]
fn start_debug_process(
    program: &str,
    arguments: &[String],
) -> Result<Box<dyn DebugBackend>, LaunchError> {
    let session =
        horizon::tooling::DebugSession::start(program, arguments, true).map_err(|error| {
            LaunchError::Refused {
                program: program.to_owned(),
                why: error.to_string(),
            }
        })?;
    Ok(Box::new(horizon::ui::tooling::NativeDebug::new(session)))
}

#[cfg(target_arch = "wasm32")]
fn start_debug_process(
    _program: &str,
    _arguments: &[String],
) -> Result<Box<dyn DebugBackend>, LaunchError> {
    Err(LaunchError::NoProcesses)
}

// -- which server a file is for ------------------------------------------------------------------------

/// The routed server that has a document's file, `None` for the default server (or none at all).
pub fn route_of(tooling: &ToolingService, id: DocumentId) -> Option<String> {
    let path = tooling.path_of(id)?;
    tooling.server_of(path).map(str::to_owned)
}

/// The server of a route: a routed one by name, the default one for `None`.
pub fn language_on<'a>(
    tooling: &'a mut ToolingService,
    route: &Option<String>,
) -> Option<&'a mut LanguageUi> {
    match route {
        Some(name) => tooling.language_for_mut(name),
        None => tooling.language_mut(),
    }
}

/// The server a document's requests go to.
pub fn language_of(tooling: &mut ToolingService, id: DocumentId) -> Option<&mut LanguageUi> {
    let route = route_of(tooling, id);
    language_on(tooling, &route)
}

// -- the servers the user started ----------------------------------------------------------------------

/// A language server the user started, as it was launched and how it is.
#[derive(Debug, Clone)]
pub struct ServerEntry {
    pub name: String,
    pub launch: ServerLaunch,
    /// The files it takes. Empty for the default server, which takes the rest.
    pub extensions: Vec<String>,
    pub state: Lifecycle,
}

impl ServerEntry {
    pub fn is_routed(&self) -> bool {
        !self.extensions.is_empty()
    }
}

/// What a start did, for the status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    pub name: String,
    pub extensions: Vec<String>,
    /// A server of the same kind was running or had run and was started again over a new connection.
    pub restarted: bool,
}

impl Started {
    pub fn text(&self) -> String {
        let verb = if self.restarted {
            "restarting"
        } else {
            "starting"
        };
        if self.extensions.is_empty() {
            format!("{verb} {} for the files no other server takes", self.name)
        } else {
            format!("{verb} {} for {}", self.name, self.extensions.join(" "))
        }
    }
}

/// The language servers the user started: any number, each by its name. One of them may take no
/// extensions and is the default server, which has the files no other claims.
#[derive(Debug, Default)]
pub struct Servers {
    entries: Vec<ServerEntry>,
}

impl Servers {
    #[allow(dead_code)] // read by the workflow tests
    pub fn entries(&self) -> &[ServerEntry] {
        &self.entries
    }

    pub fn get(&self, name: &str) -> Option<&ServerEntry> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    pub fn default_name(&self) -> Option<&str> {
        self.entries
            .iter()
            .find(|entry| !entry.is_routed())
            .map(|entry| entry.name.as_str())
    }

    /// Whether any server is running or on its way.
    pub fn any_running(&self) -> bool {
        self.entries.iter().any(|entry| entry.state.is_running())
    }

    /// The name of the server a path's file is for, when one was started for it.
    pub fn server_for(&self, tooling: &ToolingService, path: &str) -> Option<String> {
        match tooling.server_of(path) {
            Some(name) => Some(name.to_owned()),
            None if tooling.language().is_some() => self.default_name().map(str::to_owned),
            None => None,
        }
    }

    /// Starts a language server a launch describes, over a link the host gave or as a program.
    /// A server of the same name and the same files is reconnected: its documents are opened again in
    /// the new session. Otherwise it takes the place of the one of that name, and a server without
    /// extensions takes the place of the default one. Nothing is changed when the launch fails.
    pub fn start(
        &mut self,
        tooling: &mut ToolingService,
        transports: &mut Transports,
        launch: ServerLaunch,
        editors: &mut dyn EditorSet,
    ) -> Result<Started, LaunchError> {
        let (backend, spec) = transports.language(&launch)?;
        let name = spec.options.name.clone();
        let routed = !spec.extensions.is_empty();
        let before = self.get(&name).map(|entry| entry.extensions.clone());
        let same_files = before.as_ref() == Some(&spec.extensions);
        if let Some(old) = &before {
            if !same_files {
                if old.is_empty() {
                    tooling.disable_language();
                } else {
                    tooling.disable_language_for(&name);
                }
            }
        }
        if !routed {
            // The default server is one: the one that was is let go of by the new one
            self.entries
                .retain(|entry| entry.is_routed() || entry.name == name);
        }
        let mut backend = Some(backend);
        let mut restarted = false;
        if same_files {
            let language = if routed {
                tooling.language_for_mut(&name)
            } else {
                tooling.language_mut()
            };
            if let Some(language) = language {
                if let Some(backend) = backend.take() {
                    language.reconnect(backend, editors);
                    restarted = true;
                }
            }
        }
        if let Some(backend) = backend {
            if routed {
                tooling.enable_language_for(&name, spec.extensions.clone(), backend);
            } else {
                tooling.enable_language(backend);
            }
        }
        let entry = ServerEntry {
            name: name.clone(),
            launch,
            extensions: spec.extensions.clone(),
            state: Lifecycle::Starting(name.clone()),
        };
        match self.entries.iter_mut().find(|kept| kept.name == name) {
            Some(kept) => *kept = entry,
            None => self.entries.push(entry),
        }
        Ok(Started {
            name,
            extensions: spec.extensions,
            restarted,
        })
    }

    /// Stops a server, asking it to shut down. Its files go to the default server if there is one.
    /// What it was launched with is kept, to start it again. False when it was not running.
    pub fn stop(&mut self, tooling: &mut ToolingService, name: &str) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.name == name) else {
            return false;
        };
        let was_running = entry.state.is_running();
        if entry.is_routed() {
            tooling.disable_language_for(name);
        } else {
            tooling.disable_language();
        }
        entry.state = Lifecycle::Off;
        was_running
    }

    pub fn stop_all(&mut self, tooling: &mut ToolingService) {
        let names: Vec<String> = self
            .entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        for name in names {
            self.stop(tooling, &name);
        }
    }

    /// Takes what a server said into how it is: ready, or gone with its reason. `route` is where
    /// the event came from, the name of a routed server or `None` for the default one.
    pub fn heard(&mut self, route: Option<&str>, event: &LanguageEvent) {
        let entry = match route {
            Some(name) => self.entries.iter_mut().find(|entry| entry.name == name),
            None => self.entries.iter_mut().find(|entry| !entry.is_routed()),
        };
        let Some(entry) = entry else { return };
        match event {
            LanguageEvent::Ready => entry.state = Lifecycle::Ready(entry.name.clone()),
            LanguageEvent::Stopped(why) => entry.state = Lifecycle::Failed(why.clone()),
            _ => {}
        }
    }

    /// The status bar's words for the servers, with the requests each is still to answer.
    pub fn label(&self, tooling: &ToolingService) -> String {
        if self.entries.is_empty() {
            return Lifecycle::Off.label("server");
        }
        self.entries
            .iter()
            .map(|entry| {
                let language = if entry.is_routed() {
                    tooling.language_for(&entry.name)
                } else {
                    tooling.language()
                };
                let waiting = language.map_or(0, LanguageUi::pending_count);
                let mut text = format!("server {}: {}", entry.name, entry.state.short());
                if waiting > 0 {
                    text.push_str(&format!(" ({waiting} waiting)"));
                }
                text
            })
            .collect::<Vec<_>>()
            .join(" | ")
    }

    /// What the status bar says of a document: its text and what its server was last told of it.
    pub fn file_status(
        &self,
        tooling: &ToolingService,
        id: DocumentId,
        text_version: u64,
        executing: Option<u32>,
    ) -> Option<String> {
        let path = tooling.path_of(id)?;
        let route = route_of(tooling, id);
        let language = match &route {
            Some(name) => tooling.language_for(name),
            None => tooling.language(),
        };
        let name = match &route {
            Some(name) => Some(name.as_str()),
            None => self.default_name(),
        };
        let server = language.zip(name).map(|(language, name)| ServerView {
            name,
            synced: language.synced_version(id),
        });
        let waiting = language.map_or(0, LanguageUi::pending_count);
        Some(super::report::file_status(&FileStatus {
            path,
            text_version,
            server,
            waiting,
            executing,
        }))
    }
}

// -- the debug session ----------------------------------------------------------------------------------

/// What a debug start did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugStarted {
    pub kind: String,
    /// It attached to a running process instead of launching a program.
    pub attached: bool,
    /// A session existed and was ended and let go of for this one.
    pub restarted: bool,
}

/// What stopping did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopOutcome {
    /// The adapter was asked to end the program, the session ends when it says so.
    Asked,
    /// The session had ended and the adapter was let go of.
    Released,
    NoSession,
}

/// The debug session the user started and how it is.
#[derive(Debug)]
pub struct Debugger {
    pub launch: AdapterLaunch,
    pub state: Lifecycle,
}

impl Debugger {
    pub fn new(launch: AdapterLaunch) -> Self {
        Self {
            launch,
            state: Lifecycle::Off,
        }
    }

    /// Starts a session: on the session that exists, which is ended and let go of (its program
    /// and adapter), or on a new one. The breakpoints are the editors' as they are now. Nothing is
    /// changed when the launch fails.
    pub fn start(
        &mut self,
        tooling: &mut ToolingService,
        transports: &mut Transports,
        launch: AdapterLaunch,
        editors: &mut dyn EditorSet,
    ) -> Result<DebugStarted, LaunchError> {
        let (backend, session) = transports.debug(&launch)?;
        let restarted = tooling.debug().is_some();
        let attached = matches!(session, Session::Attach(_));
        if let Some(debug) = tooling.debug_mut() {
            match session {
                Session::Launch(options) => debug.relaunch(backend, options, editors),
                Session::Attach(options) => debug.reattach(backend, options, editors),
            }
        } else {
            let debug = tooling.enable_debug(backend);
            match session {
                Session::Launch(options) => debug.launch(options, editors),
                Session::Attach(options) => debug.attach_to_process(options, editors),
            }
        }
        let kind = launch.kind.clone();
        self.state = Lifecycle::Starting(kind.clone());
        self.launch = launch;
        Ok(DebugStarted {
            kind,
            attached,
            restarted,
        })
    }

    /// Takes the session's state into how it is. A session that ended with a reason is a failure.
    pub fn state_changed(&mut self, tooling: &ToolingService, state: DebugState) {
        let kind = self.launch.kind.clone();
        self.state = match state {
            DebugState::Ended => match tooling.debug().and_then(|debug| debug.failure()) {
                Some(why) => Lifecycle::Failed(why),
                None => Lifecycle::Off,
            },
            DebugState::Starting => Lifecycle::Starting(kind),
            other => Lifecycle::Ready(format!("{kind} {other:?}")),
        };
    }

    /// The program ended. The session is kept, with its output, until a start replaces it.
    pub fn ended(&mut self) {
        self.state = Lifecycle::Off;
    }

    /// Shift+F5: ends the program of an active session, or lets go of one that ended.
    pub fn stop(&mut self, tooling: &mut ToolingService) -> StopOutcome {
        match tooling.debug_mut() {
            Some(debug) if debug.is_active() => {
                debug.command(DebugCommand::Stop);
                StopOutcome::Asked
            }
            Some(_) => {
                tooling.disable_debug();
                self.state = Lifecycle::Off;
                StopOutcome::Released
            }
            None => StopOutcome::NoSession,
        }
    }
}

// -- Escape -----------------------------------------------------------------------------------------------

/// What Escape cancelled: the requests each server and the debugger were still to answer.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Cancelled {
    /// By the name of the server.
    pub servers: Vec<(String, usize)>,
    pub debugger: usize,
}

impl Cancelled {
    pub fn total(&self) -> usize {
        self.servers.iter().map(|(_, count)| count).sum::<usize>() + self.debugger
    }

    pub fn text(&self) -> String {
        let total = self.total();
        if total == 0 {
            return "nothing waiting to cancel".to_owned();
        }
        let mut by: Vec<String> = self
            .servers
            .iter()
            .filter(|(_, count)| *count > 0)
            .map(|(name, count)| format!("{name} {count}"))
            .collect();
        if self.debugger > 0 {
            by.push(format!("debugger {}", self.debugger));
        }
        if by.len() > 1 {
            format!("cancelled {total} request(s): {}", by.join(", "))
        } else {
            format!("cancelled {total} request(s)")
        }
    }
}

/// Cancels every request still waiting, of the default server, of every routed one and of the
/// debugger. An answer that comes after it changes nothing.
pub fn cancel_everything(tooling: &mut ToolingService, servers: &Servers) -> Cancelled {
    let mut cancelled = Cancelled::default();
    if let Some(language) = tooling.language_mut() {
        let name = servers.default_name().unwrap_or("server").to_owned();
        cancelled.servers.push((name, language.cancel_all()));
    }
    let routed: Vec<String> = tooling
        .routed_servers()
        .into_iter()
        .map(str::to_owned)
        .collect();
    for name in routed {
        if let Some(language) = tooling.language_for_mut(&name) {
            cancelled.servers.push((name, language.cancel_all()));
        }
    }
    if let Some(debug) = tooling.debug_mut() {
        cancelled.debugger = debug.cancel_all();
    }
    cancelled
}

// -- the marker of the executing line ----------------------------------------------------------------------

/// Puts the editors' execution-line marker where the debug session says the program is stopped, and
/// takes it away everywhere else: after a stop in another file or on another frame, a resume, the
/// end of the session and a session that was let go of. An editor is touched only when its marker
/// differs from the wanted one, so a frame in which nothing moved changes nothing and asks for no
/// redraw. Returns how many editors were changed.
pub fn sync_execution_lines(
    tooling: &ToolingService,
    editors: &mut dyn EditorSet,
    documents: &[DocumentId],
) -> usize {
    let mut changed = 0;
    for &id in documents {
        let wanted = tooling.debug().and_then(|debug| debug.executing_line(id));
        let Some(editor) = editors.editor_mut(id) else {
            continue;
        };
        if editor.execution_line() != wanted {
            editor.set_execution_line(wanted);
            changed += 1;
        }
    }
    changed
}
