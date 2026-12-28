//! The UI's language and debug tooling: a real, opt-in, non-blocking service that keeps a language
//! server and a debug adapter in step with the code editors.
//!
//! ```ignore
//! let mut tooling = ToolingService::new(ToolingConfig::default());
//! tooling.enable_language(Box::new(NativeLanguage::new(LanguageServer::start(options, "pyright-langserver", &args))));
//! tooling.enable_debug(Box::new(NativeDebug::new(DebugSession::start("netcoredbg", &["--interpreter=vscode".into()], None, true)?)));
//! let doc = tooling.attach("/work/main.py")?;      // the host maps `doc` to its CodeEditor
//! // every frame:
//! tooling.pump(now_ms, &mut editors);               // editors: impl EditorSet
//! while let Some(event) = tooling.take_event() { /* places, symbols, messages, debug state */ }
//! ```
//!
//! Where it plugs in, without a change to the editor:
//!
//! * `CodeEditor::document()` (its `version()` and `lines()`) is read each pump, and what changed is
//!   sent to the server (per-document versions, so what it says of an older text is held back).
//! * `CodeEditor::services_mut()` gets the diagnostics, completions, signature help, hover, code
//!   actions, inlay hints and semantic tokens the server answers, and
//!   `CodeEditor::services().breakpoints()` is what the debugger is given.
//! * [`LanguageUi::typed`], [`LanguageUi::complete`], [`LanguageUi::hover`] and the other request
//!   methods are what a host calls from the editor's events (a typed character, a hover, a key).
//! * `CodeEditor::apply_edit` and `document_mut().move_to` make formatting, rename and code-action
//!   edits and put the caret where the program stopped.
//!
//! The portable clients of `horizon-tooling` (browser) and the native process-owning ones are
//! both [`LanguageBackend`] / [`DebugBackend`]; nothing in the service waits on a process.

mod backend;
mod convert;
mod debug;
mod documents;
mod language;

pub use backend::{
    ClientDebug, ClientLanguage, DataChange, DebugAsk, DebugBackend, DebugCommand,
    InstructionChange, LanguageAsk, LanguageBackend, MessageLink, Site, Ticket,
};
#[cfg(not(target_arch = "wasm32"))]
pub use backend::{NativeDebug, NativeLanguage};
pub use convert::{
    CompletionList, checked_position, code_actions, completion_items, completion_list,
    completion_replace_range, diagnostics_to_lsp, inlay_hints, lens_items, merge_edits, path_key,
    semantic_tokens, signature_help, single_edit, single_edit_with, text_edits, word_start_column,
};
pub use debug::{
    BreakpointDetails, DebugUi, DebugUiEvent, DebugView, ExecutingLine, OutputLine, StoppedView,
};
pub use documents::{
    AppliedEdit, ClosedFiles, DocumentId, EditorSet, MOST_DOCUMENTS, SingleEditor, ToolingConfig,
    ToolingError, WorkspaceEditError,
};
pub use language::{
    ActionFile, LanguageEvent, LanguageUi, NavigationKind, ToolingCodeAction, WorkspaceFiles,
};

use horizon_tooling::{BoundedQueue, ServerRegistration, extension_listed};

/// What the host is told by the service.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolingEvent {
    Language(LanguageEvent),
    Debug(DebugUiEvent),
}

/// The language server and the debug session of a host's editors, driven by one pump.
#[derive(Debug)]
pub struct ToolingService {
    config: ToolingConfig,
    next_id: u64,
    documents: Vec<(DocumentId, String)>,
    language: Option<LanguageUi>,
    // Servers that claimed files by extension, which the default one is not given
    routed: Vec<RoutedLanguage>,
    routed_events: BoundedQueue<(String, LanguageEvent)>,
    debug: Option<DebugUi>,
    events: BoundedQueue<ToolingEvent>,
}

/// A language server that lints the files of some extensions.
#[derive(Debug)]
struct RoutedLanguage {
    name: String,
    extensions: Vec<String>,
    ui: LanguageUi,
}

impl ToolingService {
    /// A service with nothing enabled. It does nothing until a server or an adapter is given.
    pub fn new(config: ToolingConfig) -> Self {
        let most_events = config.most_events.max(1);
        let events = BoundedQueue::new(most_events);
        Self {
            config,
            next_id: 0,
            documents: Vec::new(),
            language: None,
            routed: Vec::new(),
            routed_events: BoundedQueue::new(most_events),
            debug: None,
            events,
        }
    }

    pub fn config(&self) -> &ToolingConfig {
        &self.config
    }

    // -- the documents ------------------------------------------------------------------------------

    /// Follows the file at a path and gives it its id, the one its editor is reached by. A path that
    /// is followed already gives the id it has.
    pub fn attach(&mut self, path: &str) -> Result<DocumentId, ToolingError> {
        let key = path_key(path);
        if let Some((id, _)) = self
            .documents
            .iter()
            .find(|(_, kept)| path_key(kept) == key)
        {
            return Ok(*id);
        }
        if self.documents.len() >= MOST_DOCUMENTS {
            return Err(ToolingError::TooManyDocuments);
        }
        self.next_id += 1;
        let id = DocumentId(self.next_id);
        match self
            .routed
            .iter_mut()
            .find(|routed| extension_listed(&routed.extensions, path))
        {
            Some(routed) => routed.ui.attach(id, path)?,
            None => {
                if let Some(language) = &mut self.language {
                    language.attach(id, path)?;
                }
            }
        }
        if let Some(debug) = &mut self.debug {
            debug.attach(id, path)?;
        }
        self.documents.push((id, path.to_owned()));
        Ok(id)
    }

    /// Stops following a document, its server is told it closed.
    pub fn detach(&mut self, id: DocumentId) {
        self.documents.retain(|(kept, _)| *kept != id);
        if let Some(language) = &mut self.language {
            language.detach(id);
        }
        for routed in &mut self.routed {
            routed.ui.detach(id);
        }
        if let Some(debug) = &mut self.debug {
            debug.detach(id);
        }
    }

    /// The path a document is followed by.
    pub fn path_of(&self, id: DocumentId) -> Option<&str> {
        self.documents
            .iter()
            .find(|(kept, _)| *kept == id)
            .map(|(_, path)| path.as_str())
    }

    /// The document followed at a path.
    pub fn document_at(&self, path: &str) -> Option<DocumentId> {
        let key = path_key(path);
        self.documents
            .iter()
            .find(|(_, kept)| path_key(kept) == key)
            .map(|(id, _)| *id)
    }

    // -- enabling -----------------------------------------------------------------------------------

    /// Starts using a language server. What is followed already is opened in it on the next pump.
    pub fn enable_language(&mut self, backend: Box<dyn LanguageBackend>) -> &mut LanguageUi {
        self.disable_language();
        let mut language = LanguageUi::new(backend, self.config.clone());
        for (id, path) in &self.documents {
            if self.server_of(path).is_none() {
                let _ = language.attach(*id, path);
            }
        }
        self.language.insert(language)
    }

    /// Starts using a debug adapter.
    pub fn enable_debug(&mut self, backend: Box<dyn DebugBackend>) -> &mut DebugUi {
        self.disable_debug();
        let mut debug = DebugUi::new(backend, self.config.clone());
        for (id, path) in &self.documents {
            let _ = debug.attach(*id, path);
        }
        self.debug.insert(debug)
    }

    /// Starts a language server as a process and uses it. Nothing waits for the process. One that
    /// can't be started is a server that failed.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_language_server(
        &mut self,
        options: horizon_tooling::ClientOptions,
        command: &str,
        arguments: &[String],
    ) -> &mut LanguageUi {
        let server = horizon_tooling::LanguageServer::start(options, command, arguments);
        self.enable_language(Box::new(NativeLanguage::new(server)))
    }

    /// Starts a debug adapter as a process and uses it. It runs in `folder`, or without one in that of this program.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_debug_adapter(
        &mut self,
        command: &str,
        arguments: &[String],
        folder: Option<&std::path::Path>,
        terminate_debuggee_on_stop: bool,
    ) -> std::io::Result<&mut DebugUi> {
        let session = horizon_tooling::DebugSession::start(command, arguments, folder, terminate_debuggee_on_stop)?;
        Ok(self.enable_debug(Box::new(NativeDebug::new(session))))
    }

    // -- servers by extension -----------------------------------------------------------------------

    /// Uses a language server for the files with these extensions (with their dots, case ignored),
    /// which the default server of [`ToolingService::enable_language`] is not given. A server of the
    /// same name is shut down and replaced. The followed documents it claims are opened in it on the
    /// next pump. The host starts the server and says which files are its: nothing is started here.
    /// What it says comes from [`ToolingService::take_routed_event`], by its name.
    pub fn enable_language_for(
        &mut self,
        name: &str,
        extensions: Vec<String>,
        backend: Box<dyn LanguageBackend>,
    ) -> &mut LanguageUi {
        self.disable_language_for(name);
        let mut ui = LanguageUi::new(backend, self.config.clone());
        for (id, path) in &self.documents {
            if extension_listed(&extensions, path) {
                if let Some(language) = &mut self.language {
                    language.detach(*id);
                }
                for other in &mut self.routed {
                    other.ui.detach(*id);
                }
                let _ = ui.attach(*id, path);
            }
        }
        self.routed.push(RoutedLanguage {
            name: name.to_owned(),
            extensions,
            ui,
        });
        &mut self.routed.last_mut().expect("just pushed").ui
    }

    /// [`ToolingService::enable_language_for`] for what a registry says (its name and extensions).
    pub fn enable_registered_language(
        &mut self,
        registration: &ServerRegistration,
        backend: Box<dyn LanguageBackend>,
    ) -> &mut LanguageUi {
        self.enable_language_for(&registration.name, registration.extensions.clone(), backend)
    }

    /// Stops using a routed server, asking it to shut down. Its files go to the default server, if any.
    pub fn disable_language_for(&mut self, name: &str) {
        let Some(at) = self.routed.iter().position(|routed| routed.name == name) else {
            return;
        };
        let mut gone = self.routed.remove(at);
        gone.ui.shutdown();
        for (id, path) in &self.documents {
            if extension_listed(&gone.extensions, path) {
                if let Some(language) = &mut self.language {
                    let _ = language.attach(*id, path);
                }
            }
        }
    }

    pub fn language_for(&self, name: &str) -> Option<&LanguageUi> {
        self.routed
            .iter()
            .find(|routed| routed.name == name)
            .map(|routed| &routed.ui)
    }

    pub fn language_for_mut(&mut self, name: &str) -> Option<&mut LanguageUi> {
        self.routed
            .iter_mut()
            .find(|routed| routed.name == name)
            .map(|routed| &mut routed.ui)
    }

    /// The name of the routed server that has a path's file, `None` for the default one (or none).
    pub fn server_of(&self, path: &str) -> Option<&str> {
        self.routed
            .iter()
            .find(|routed| extension_listed(&routed.extensions, path))
            .map(|routed| routed.name.as_str())
    }

    /// The names of the routed servers.
    pub fn routed_servers(&self) -> Vec<&str> {
        self.routed
            .iter()
            .map(|routed| routed.name.as_str())
            .collect()
    }

    /// Takes the oldest thing a routed server said, with its name. Tickets are the server's own, so
    /// they are told apart by the name.
    pub fn take_routed_event(&mut self) -> Option<(String, LanguageEvent)> {
        self.routed_events.pop()
    }

    pub fn language(&self) -> Option<&LanguageUi> {
        self.language.as_ref()
    }

    pub fn language_mut(&mut self) -> Option<&mut LanguageUi> {
        self.language.as_mut()
    }

    pub fn debug(&self) -> Option<&DebugUi> {
        self.debug.as_ref()
    }

    pub fn debug_mut(&mut self) -> Option<&mut DebugUi> {
        self.debug.as_mut()
    }

    /// Stops using the language server, asking it to shut down.
    pub fn disable_language(&mut self) {
        if let Some(mut language) = self.language.take() {
            language.shutdown();
        }
    }

    /// Stops using the debug adapter, ending its session.
    pub fn disable_debug(&mut self) {
        if let Some(mut debug) = self.debug.take() {
            debug.dispose();
        }
    }

    // -- through the service ------------------------------------------------------------------------

    /// Makes a code action offered by [`LanguageEvent::CodeActions`], to every document it changes
    /// or to none: an action whose files moved on is stale, one that changes a file that is not open
    /// fails as closed (see [`ClosedFiles`]).
    pub fn apply_code_action(
        &mut self,
        action: &ToolingCodeAction,
        editors: &mut dyn EditorSet,
    ) -> Result<AppliedEdit, ToolingError> {
        let language = self
            .language
            .as_mut()
            .ok_or(ToolingError::NotEnabled("language server"))?;
        Ok(language.apply_code_action(action, editors)?)
    }

    /// Tells the language server what changed on the disk, which it goes by for what it has loaded and
    /// did not ask the editors for. See [`LanguageUi::files_changed`]. Does nothing without a server.
    pub fn files_changed(&mut self, changes: &[(String, horizon_tooling::FileChange)]) {
        if let Some(language) = &mut self.language {
            language.files_changed(changes);
        }
    }

    /// Starts using a new language server in place of one that stopped, the host's choice of when. The
    /// followed documents are opened in it on the next pump, with their current text. The old server is
    /// told to shut down.
    pub fn restart_language(&mut self, backend: Box<dyn LanguageBackend>) -> &mut LanguageUi {
        self.enable_language(backend)
    }

    /// Makes an edit of a server's, to every document it is for or to none. See
    /// [`LanguageUi::apply_workspace_edit`].
    pub fn apply_workspace_edit(
        &mut self,
        edit: &horizon_tooling::WorkspaceEdit,
        editors: &mut dyn EditorSet,
    ) -> Result<AppliedEdit, ToolingError> {
        let language = self
            .language
            .as_mut()
            .ok_or(ToolingError::NotEnabled("language server"))?;
        Ok(language.apply_workspace_edit(edit, editors, None)?)
    }

    /// Tells the language server of a typed character, which may ask for completions or signature
    /// help. Does nothing without a server.
    pub fn typed(
        &mut self,
        id: DocumentId,
        editors: &mut dyn EditorSet,
        character: char,
    ) -> Result<(), ToolingError> {
        match &mut self.language {
            Some(language) => language.typed(id, editors, character).map(|_| ()),
            None => Ok(()),
        }
    }

    /// Puts a breakpoint on a line, or takes it away, in the editor. The debugger is given what
    /// changed on the next pump.
    pub fn toggle_breakpoint(
        &mut self,
        id: DocumentId,
        editors: &mut dyn EditorSet,
        line: usize,
    ) -> Result<bool, ToolingError> {
        if !self.documents.iter().any(|(kept, _)| *kept == id) {
            return Err(ToolingError::UnknownDocument(id));
        }
        let editor = editors.editor_mut(id).ok_or(ToolingError::NoEditor(id))?;
        editor.services_mut().toggle_breakpoint(line);
        Ok(editor
            .services()
            .breakpoints()
            .iter()
            .any(|breakpoint| breakpoint.line == line))
    }

    // -- moving on --------------------------------------------------------------------------------

    /// Moves everything on: the editors are synchronized with the server, what it answered and said
    /// goes into them, the debugger gets the breakpoints that changed. Call it once a frame (and when
    /// the backend's `set_woken` says something arrived).
    pub fn pump(&mut self, now_ms: u64, editors: &mut dyn EditorSet) {
        if let Some(language) = &mut self.language {
            language.pump(now_ms, editors);
            while let Some(event) = language.take_event() {
                self.events.push(ToolingEvent::Language(event));
            }
        }
        for routed in &mut self.routed {
            routed.ui.pump(now_ms, editors);
            while let Some(event) = routed.ui.take_event() {
                self.routed_events.push((routed.name.clone(), event));
            }
        }
        if let Some(debug) = &mut self.debug {
            debug.pump(now_ms, editors);
            while let Some(event) = debug.take_event() {
                self.events.push(ToolingEvent::Debug(event));
            }
        }
    }

    /// Takes the oldest thing the host is to be told.
    pub fn take_event(&mut self) -> Option<ToolingEvent> {
        self.events.pop()
    }

    /// Whether there is anything to take.
    pub fn has_events(&self) -> bool {
        !self.events.is_empty()
    }
}

impl Drop for ToolingService {
    fn drop(&mut self) {
        for routed in &mut self.routed {
            routed.ui.shutdown();
        }
        self.disable_language();
        self.disable_debug();
    }
}
