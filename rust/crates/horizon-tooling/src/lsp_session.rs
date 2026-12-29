//! The state of one language server session that does not depend on how it is
//! talked to: what the editor tells the server it can do, what the server said
//! it does, the documents open in it, the diagnostics it published, and what
//! it asks of the client. Mirrors the state half of Horizon.Tooling's
//! `LanguageServer`; the portable [`crate::LanguageClient`] and the native
//! `LanguageServer` both sit on it.

use std::collections::{HashMap, VecDeque};

use serde_json::{Map, Value, json};

use crate::lsp_features::{CodeDiagnostic, WorkspaceEdit, parse_diagnostics, parse_workspace_edit};
use crate::lsp_sync::{DocumentSync, Notification, file_uri, path_from_uri};

/// What a server said it does as it was initialized, asked of by the name of its capability
/// (`hoverProvider`, `renameProvider`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServerCapabilities(Value);

impl ServerCapabilities {
    pub fn new(capabilities: Value) -> Self {
        Self(capabilities)
    }

    pub fn raw(&self) -> &Value {
        &self.0
    }

    /// Whether the server said it does something. False until it has said anything, and for one
    /// that said false or nothing.
    pub fn offers(&self, provider: &str) -> bool {
        match self.0.get(provider) {
            None | Some(Value::Null) | Some(Value::Bool(false)) => false,
            Some(_) => true,
        }
    }

    /// Whether the server asks for completion when this character is typed.
    pub fn triggers_completion(&self, character: char) -> bool {
        self.0
            .get("completionProvider")
            .and_then(|provider| provider.get("triggerCharacters"))
            .and_then(Value::as_array)
            .is_some_and(|triggers| {
                triggers.iter().any(|trigger| {
                    let mut chars = trigger.as_str().unwrap_or("").chars();
                    chars.next() == Some(character) && chars.next().is_none()
                })
            })
    }

    /// Whether the server can add documentation to a completion item when asked.
    pub fn resolves_completion(&self) -> bool {
        self.0
            .get("completionProvider")
            .and_then(|provider| provider.get("resolveProvider"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// Whether the server can say what a code lens says when asked.
    pub fn resolves_code_lens(&self) -> bool {
        self.0
            .get("codeLensProvider")
            .and_then(|provider| provider.get("resolveProvider"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// Whether the server can say where a workspace symbol is when asked.
    pub fn resolves_workspace_symbol(&self) -> bool {
        self.0
            .get("workspaceSymbolProvider")
            .and_then(|provider| provider.get("resolveProvider"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// Whether the server formats as this character is typed.
    pub fn triggers_formatting(&self, character: char) -> bool {
        crate::lsp_navigation::triggers_formatting(&self.0, character)
    }

    /// What the server says of semantic tokens, `None` for a server that has none.
    pub fn semantic_provider(&self) -> Option<crate::lsp_semantic::SemanticProvider> {
        crate::lsp_semantic::SemanticProvider::from_capabilities(&self.0)
    }

    /// How the server counts the columns of a line. UTF-16 unless it said otherwise.
    pub fn position_encoding(&self) -> crate::lsp::PositionEncodingKind {
        crate::lsp_encoding::encoding_of(&self.0)
    }

    /// Whether the server can add edits to a code action when asked.
    pub fn resolves_code_actions(&self) -> bool {
        self.0
            .get("codeActionProvider")
            .and_then(|provider| provider.get("resolveProvider"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// Whether a rename can be asked about before it is made (`prepareRename`).
    pub fn prepares_rename(&self) -> bool {
        self.0
            .get("renameProvider")
            .and_then(|provider| provider.get("prepareProvider"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// Whether the server wants to be asked what another name of a file or folder changes elsewhere
    /// (`workspace/willRenameFiles`). `path` is the one before.
    pub fn asks_about_renamed(&self, path: &str, is_folder: bool) -> bool {
        let path = path.replace('\\', "/").to_lowercase();
        let filters = self.0.pointer("/workspace/fileOperations/willRename/filters");
        filters.and_then(Value::as_array).into_iter().flatten().any(|filter| {
            let of = |name: &str| filter["pattern"][name].as_str();
            filter["scheme"].as_str().is_none_or(|scheme| scheme == "file")
                && of("matches").is_none_or(|kind| (kind == "folder") == is_folder)
                && of("glob").is_some_and(|glob| glob_matches(&glob.to_lowercase(), &path, None))
        })
    }

    /// Whether the server offers actions of a kind. A server that names no kinds offers any.
    pub fn offers_action_kind(&self, kind: &str) -> bool {
        if !self.offers("codeActionProvider") {
            return false;
        }
        let Some(kinds) = self
            .0
            .get("codeActionProvider")
            .and_then(|provider| provider.get("codeActionKinds"))
            .and_then(Value::as_array)
        else {
            return true;
        };
        kinds.iter().filter_map(Value::as_str).any(|offered| {
            offered == kind
                || offered.is_empty()
                || kind.starts_with(&format!("{offered}."))
                || offered.starts_with(&format!("{kind}."))
        })
    }

    /// The commands the server runs for `workspace/executeCommand`.
    pub fn execute_commands(&self) -> Vec<&str> {
        self.0
            .get("executeCommandProvider")
            .and_then(|provider| provider.get("commands"))
            .and_then(Value::as_array)
            .map(|commands| commands.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default()
    }
}

/// What a session is started with.
#[derive(Debug, Clone)]
pub struct ClientOptions {
    /// What it is called in a configuration or a status bar (csharp-ls, pyright).
    pub name: String,
    /// The language id the protocol knows the files by (csharp, python, json).
    pub language_id: String,
    /// The language id of a file by its extension (with the dot) where it is not `language_id`.
    pub language_ids: HashMap<String, String>,
    /// The folder the server is started in, the workspace as far as it knows.
    pub root_directory: String,
    /// What the server is told to be, its settings by their sections. `None` for a server left to
    /// its own, which is not told the editor has any.
    pub settings: Option<Value>,
    /// What it is told as it is initialized.
    pub initialization_options: Option<Value>,
    /// Whether the editor asks what is wrong rather than being told (`textDocument/diagnostic`).
    pub pull_diagnostics: bool,
    /// Whether the server may ask for edits to be made (`workspace/applyEdit`).
    pub allow_workspace_edits: bool,
    /// Advertise only when the host has granted a workspace file capability.
    pub allow_resource_operations: bool,
    /// The notifications of the server's own that the host takes with [`crate::LanguageServer::take_told`]. Others are dropped.
    pub listens_to: Vec<String>,
    pub process_id: Option<u32>,
    pub client_name: String,
    pub client_version: String,
}

impl ClientOptions {
    pub fn new(
        name: impl Into<String>,
        language_id: impl Into<String>,
        root_directory: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            language_id: language_id.into(),
            language_ids: HashMap::new(),
            root_directory: root_directory.into(),
            settings: None,
            initialization_options: None,
            pull_diagnostics: false,
            allow_workspace_edits: true,
            allow_resource_operations: false,
            listens_to: Vec::new(),
            process_id: None,
            client_name: "Horizon".to_owned(),
            client_version: "1.0".to_owned(),
        }
    }

    /// The language id a file is opened with, by its extension, the main one when nothing says otherwise.
    pub fn language_id_of(&self, path: &str) -> &str {
        if !self.language_ids.is_empty() {
            let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
            if let Some(dot) = name.rfind('.') {
                let extension = &name[dot..];
                for (known, id) in &self.language_ids {
                    if known.eq_ignore_ascii_case(extension) {
                        return id;
                    }
                }
            }
        }
        &self.language_id
    }

    fn workspace_name(&self) -> String {
        self.root_directory
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .to_owned()
    }
}

/// What the editor tells a server it can do, the way Horizon's editor does: plain-text
/// completions, markdown hovers, hierarchical symbols, versioned diagnostics, link locations,
/// workspace edits with document changes.
pub fn client_capabilities(options: &ClientOptions) -> Value {
    let off = || json!({ "dynamicRegistration": false });
    let mut text_document = json!({
        "synchronization": { "dynamicRegistration": false, "willSave": false, "willSaveWaitUntil": false, "didSave": true },
        "publishDiagnostics": {
            "relatedInformation": true, "codeDescriptionSupport": true, "versionSupport": true,
            "tagSupport": { "valueSet": [1, 2] }
        },
        "completion": {
            "dynamicRegistration": false,
            "contextSupport": true,
            "completionItem": {
                "snippetSupport": true,
                "commitCharactersSupport": true,
                "preselectSupport": true,
                "insertReplaceSupport": true,
                "labelDetailsSupport": true,
                "resolveSupport": { "properties": ["detail", "documentation", "additionalTextEdits"] },
                "documentationFormat": ["markdown", "plaintext"]
            }
        },
        "hover": { "dynamicRegistration": false, "contentFormat": ["markdown", "plaintext"] },
        "signatureHelp": {
            "dynamicRegistration": false,
            "signatureInformation": {
                "documentationFormat": ["markdown", "plaintext"],
                "parameterInformation": { "labelOffsetSupport": true },
                "activeParameterSupport": true
            }
        },
        "definition": { "dynamicRegistration": false, "linkSupport": true },
        "declaration": { "dynamicRegistration": false, "linkSupport": true },
        "typeDefinition": { "dynamicRegistration": false, "linkSupport": true },
        "implementation": { "dynamicRegistration": false, "linkSupport": true },
        "selectionRange": off(),
        "foldingRange": { "dynamicRegistration": false, "lineFoldingOnly": true },
        "references": off(),
        "callHierarchy": off(),
        "typeHierarchy": off(),
        "codeLens": off(),
        "inlayHint": off(),
        "documentSymbol": { "dynamicRegistration": false, "hierarchicalDocumentSymbolSupport": true },
        "semanticTokens": crate::lsp_semantic::client_capabilities(),
        "documentHighlight": off(),
        "rename": { "dynamicRegistration": false, "prepareSupport": true, "prepareSupportDefaultBehavior": 1 },
        "formatting": off(),
        "rangeFormatting": off(),
        "onTypeFormatting": off(),
        "codeAction": {
            "dynamicRegistration": false,
            "dataSupport": true,
            "resolveSupport": { "properties": ["edit"] },
            "isPreferredSupport": true,
            "disabledSupport": true,
            "codeActionLiteralSupport": {
                "codeActionKind": { "valueSet": ["", "quickfix", "refactor", "refactor.extract", "refactor.inline", "refactor.rewrite", "source", "source.organizeImports", "source.fixAll"] }
            }
        }
    });
    let mut workspace = json!({
        "workspaceFolders": false,
        "configuration": options.settings.is_some(),
        "applyEdit": options.allow_workspace_edits,
        "workspaceEdit": { "documentChanges": true },
        // A server asks for the files it wants watched and is told of those alone
        "didChangeWatchedFiles": { "dynamicRegistration": true },
        "fileOperations": { "dynamicRegistration": false, "willRename": true },
        "semanticTokens": { "refreshSupport": true },
        "codeLens": { "refreshSupport": true },
        "inlayHint": { "refreshSupport": true }
    });
    if options.allow_workspace_edits && options.allow_resource_operations {
        workspace["workspaceEdit"]["resourceOperations"] = json!(["create", "rename", "delete"]);
    }
    // Asking what is wrong, said only to a server that has to be asked
    if options.pull_diagnostics {
        text_document["diagnostic"] =
            json!({ "dynamicRegistration": false, "relatedDocumentSupport": false });
        workspace["diagnostics"] = json!({ "refreshSupport": true });
    }
    json!({
        "textDocument": text_document,
        // Columns are counted in UTF-16, which every server does
        "general": { "positionEncodings": ["utf-16","utf-8","utf-32"] },
        // csharp-ls says where a name of the framework is declared (a csharp:/ place, its source
        // decompiled) only to a client that says it can open one
        "experimental": { "csharp": { "metadataUris": true } },
        // A server that reads a project says how far it is
        "window": { "workDoneProgress": true },
        "workspace": workspace,
    })
}

/// The parameters of `initialize` for a folder.
pub fn initialize_params(options: &ClientOptions) -> Value {
    let root_uri = file_uri(&options.root_directory);
    let mut params = Map::new();
    params.insert("processId".into(), json!(options.process_id));
    params.insert(
        "clientInfo".into(),
        json!({ "name": options.client_name, "version": options.client_version }),
    );
    params.insert("rootPath".into(), json!(options.root_directory));
    params.insert("rootUri".into(), json!(root_uri));
    params.insert("capabilities".into(), client_capabilities(options));
    params.insert(
        "workspaceFolders".into(),
        json!([{ "uri": root_uri, "name": options.workspace_name() }]),
    );
    if let Some(initialization) = &options.initialization_options {
        params.insert("initializationOptions".into(), initialization.clone());
    }
    Value::Object(params)
}

/// What a server published about a file, ready for an editor to take.
#[derive(Debug, Clone, PartialEq)]
pub struct PublishedDiagnostics {
    pub uri: String,
    /// The path of the file on the disk.
    pub path: String,
    /// The version of the text it was about, when the server said.
    pub version: Option<i32>,
    pub diagnostics: Vec<CodeDiagnostic>,
}

/// A question a server asked whoever is at the keyboard (`window/showMessageRequest`): what it
/// says and the answers it takes. serve-d asks to download DCD this way, and answered with nothing
/// it never completes a thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// What to answer it by ([`LanguageSession::answer_question`]).
    pub token: u64,
    pub server: String,
    pub message: String,
    /// Whether it was said as an error or a warning rather than as something to know.
    pub warning: bool,
    /// What it can be answered with, by their titles as the server wrote them.
    pub actions: Vec<String>,
}

/// Edits a server asked to have made (`workspace/applyEdit`), for the editor to make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditRequest {
    pub token: u64,
    pub label: Option<String>,
    pub edit: WorkspaceEdit,
}

/// Something a server said for somebody to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub text: String,
    pub warning: bool,
}

/// Something a server is at work on and how far it is (`$/progress`), such as reading a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    token: Value,
    pub title: String,
    /// What it is at now, `12/80 (serde)`. Empty when the server doesn't say.
    pub message: String,
    pub percentage: Option<u8>,
}

impl std::fmt::Display for Progress {
    /// Short enough for a status bar: `Indexing 45%`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let what = [&self.title, &self.message].into_iter().find(|text| !text.is_empty());
        let what = what.map_or("Working", String::as_str);
        match what.char_indices().nth(MAX_PROGRESS_CHARS) {
            Some((end, _)) => write!(f, "{}\u{2026}", what[..end].trim_end())?,
            None => f.write_str(what)?,
        }
        match self.percentage {
            Some(share) => write!(f, " {share}%"),
            None => Ok(()),
        }
    }
}

const MAX_PROGRESS_CHARS: usize = 40;

/// The most work of one server that is kept, for one that never says when it is done.
const MAX_PROGRESS: usize = 32;

/// What a server said changed and wants asked for again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Refresh {
    CodeLens,
    InlayHints,
    SemanticTokens,
    Diagnostics,
}

/// A capability a server registered after initialize (`client/registerCapability`).
#[derive(Debug, Clone, PartialEq)]
pub struct Registration {
    pub id: String,
    pub method: String,
    pub options: Value,
}

/// What the client does with a request a server made.
#[derive(Debug, Clone, PartialEq)]
pub enum RequestOutcome {
    /// Answer it now with this result (`None` is null).
    Reply(Option<Value>),
    /// The answer waits on the editor, by this token ([`LanguageSession::answer_question`],
    /// [`LanguageSession::answer_edit`]).
    Deferred(u64),
}

/// The change kinds `didChangeWatchedFiles` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChange {
    Created = 1,
    Changed = 2,
    Deleted = 3,
}

/// The one way of several to write the address of a file. A server may answer about `file:///c%3A/a.rs` or `file:///c:/a.rs`
/// when it was told of `file:///C:/a.rs`.
fn as_written_here(uri: &str) -> String {
    path_from_uri(uri).map_or_else(|| uri.to_owned(), |path| file_uri(&path))
}

#[derive(Debug)]
pub struct LanguageSession {
    options: ClientOptions,
    capabilities: ServerCapabilities,
    sync: DocumentSync,
    settings: Option<Value>,
    published: VecDeque<PublishedDiagnostics>,
    raw_diagnostics: HashMap<String, Vec<Value>>,
    edits: VecDeque<EditRequest>,
    questions: VecDeque<Question>,
    said: VecDeque<Said>,
    told: VecDeque<(String, Value)>,
    progress: Vec<Progress>,
    has_loaded: bool,
    refreshes: VecDeque<Refresh>,
    registrations: Vec<Registration>,
    waiting_questions: HashMap<u64, Vec<Value>>,
    waiting_edits: HashMap<u64, ()>,
    next_token: u64,
}

impl LanguageSession {
    pub fn new(options: ClientOptions) -> Self {
        let settings = options.settings.clone();
        Self {
            options,
            capabilities: ServerCapabilities::default(),
            sync: DocumentSync::new(),
            settings,
            published: VecDeque::new(),
            raw_diagnostics: HashMap::new(),
            edits: VecDeque::new(),
            questions: VecDeque::new(),
            said: VecDeque::new(),
            told: VecDeque::new(),
            progress: Vec::new(),
            has_loaded: false,
            refreshes: VecDeque::new(),
            registrations: Vec::new(),
            waiting_questions: HashMap::new(),
            waiting_edits: HashMap::new(),
            next_token: 0,
        }
    }

    pub fn options(&self) -> &ClientOptions {
        &self.options
    }

    pub fn capabilities(&self) -> &ServerCapabilities {
        &self.capabilities
    }

    pub fn offers(&self, provider: &str) -> bool {
        self.capabilities.offers(provider)
    }

    pub fn documents(&self) -> &DocumentSync {
        &self.sync
    }

    pub fn documents_mut(&mut self) -> &mut DocumentSync {
        &mut self.sync
    }

    pub fn settings(&self) -> Option<&Value> {
        self.settings.as_ref()
    }

    /// The server said what it does. Notifications to send straight after the answer to
    /// `initialize`: `initialized`, then the settings when it has some.
    pub fn initialized(&mut self, result: Option<&Value>) -> Vec<Notification> {
        let capabilities = result
            .and_then(|result| result.get("capabilities"))
            .cloned()
            .unwrap_or(Value::Null);
        self.sync.set_sync_from_capabilities(Some(&capabilities));
        self.capabilities = ServerCapabilities::new(capabilities);
        let mut notifications = vec![("initialized".to_owned(), json!({}))];
        if let Some(settings) = &self.settings {
            notifications.push(configuration_notification(Some(settings)));
        }
        notifications
    }

    /// Changes what the server is told to be, said to it as a change of configuration and what it
    /// is answered from now on when it asks for a section.
    pub fn change_settings(&mut self, settings: Option<Value>) -> Notification {
        let notification = configuration_notification(settings.as_ref());
        self.settings = settings;
        notification
    }

    /// Whether the server waits to be asked what is wrong rather than saying.
    pub fn pulls_diagnostics(&self) -> bool {
        self.options.pull_diagnostics && self.capabilities.offers("diagnosticProvider")
    }

    // -- what the server says --------------------------------------------------

    /// Takes in what a server said: diagnostics it published, messages for the user.
    pub fn handle_notification(&mut self, method: &str, params: Option<&Value>) {
        match method {
            "textDocument/publishDiagnostics" => {
                if let Some(params) = params {
                    self.publish(params);
                }
            }
            "window/showMessage" => {
                let message = params
                    .and_then(|p| p.get("message"))
                    .and_then(Value::as_str)
                    .filter(|m| !m.is_empty());
                if let Some(message) = message {
                    let kind = crate::json_i32(params.and_then(|p| p.get("type")), 3);
                    self.said.push_back(Said {
                        text: message.trim().to_owned(),
                        warning: kind <= 2,
                    });
                }
            }
            "$/progress" => {
                if let Some(params) = params {
                    self.take_progress(params);
                }
            }
            // jdtls says it once the projects are read. The commands of its plugins are there from then on.
            "language/status" => {
                let kind = params.and_then(|p| p.get("type")).and_then(Value::as_str);
                self.has_loaded |= kind == Some("ServiceReady");
            }
            // serve-d's word on how an install it was asked for is going
            "coded/logInstall" => {
                if let Some(line) = params.and_then(Value::as_str).filter(|l| !l.is_empty()) {
                    self.said.push_back(Said {
                        text: line.trim().to_owned(),
                        warning: false,
                    });
                }
            }
            _ if self.options.listens_to.iter().any(|name| name == method) => {
                self.told.push_back((method.to_owned(), params.cloned().unwrap_or_default()));
            }
            _ => {}
        }
    }

    fn take_progress(&mut self, params: &Value) {
        let (Some(token), Some(value)) = (params.get("token"), params.get("value")) else {
            return;
        };
        let text = |key: &str| {
            let text = value.get(key).and_then(Value::as_str)?;
            Some(text.trim().to_owned())
        };
        let percentage = value.get("percentage").and_then(Value::as_f64);
        let percentage = percentage.map(|share| share.clamp(0.0, 100.0) as u8);
        let known = self.progress.iter().position(|work| work.token == *token);
        match value.get("kind").and_then(Value::as_str) {
            Some("begin") => {
                known.map(|at| self.progress.remove(at));
                if self.progress.len() == MAX_PROGRESS {
                    self.progress.remove(0);
                }
                self.progress.push(Progress {
                    token: token.clone(),
                    title: text("title").unwrap_or_default(),
                    message: text("message").unwrap_or_default(),
                    percentage,
                });
            }
            // What it doesn't say again is as before
            Some("report") => {
                if let Some(work) = known.and_then(|at| self.progress.get_mut(at)) {
                    work.percentage = percentage.or(work.percentage);
                    if let Some(message) = text("message") {
                        work.message = message;
                    }
                }
            }
            Some("end") => {
                known.map(|at| self.progress.remove(at));
            }
            _ => {}
        }
    }

    /// What the server is at work on, `None` while it only waits for questions. Of several things the one that began
    /// last.
    pub fn progress(&self) -> Option<&Progress> {
        self.progress.last()
    }

    /// Whether a server that says when it has read the projects, as jdtls does, has said so. Others never do.
    pub fn has_loaded(&self) -> bool {
        self.has_loaded
    }

    /// Takes in a diagnostics report, either published by the server or pulled by the client. One
    /// about older text than what is open is let go.
    pub fn publish(&mut self, params: &Value) -> bool {
        let Some(uri) = params.get("uri").and_then(Value::as_str) else {
            return false;
        };
        let Some(path) = path_from_uri(uri) else {
            return false;
        };
        let version = params
            .get("version")
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok());
        if let (Some(sent), Some(current)) = (version, self.sync.version(uri)) {
            if sent < current {
                return false;
            }
        }
        let list = params.get("diagnostics").cloned().unwrap_or(Value::Null);
        // Kept as the server said them, for asking it what fixes there are
        self.raw_diagnostics
            .insert(file_uri(&path), list.as_array().cloned().unwrap_or_default());
        self.published.push_back(PublishedDiagnostics {
            uri: uri.to_owned(),
            path,
            version,
            diagnostics: parse_diagnostics(&list),
        });
        true
    }

    /// Takes what the server last said about a file, oldest first. A report that has gone stale
    /// since it was queued, because the file changed again, is skipped.
    pub fn take_diagnostics(&mut self) -> Option<PublishedDiagnostics> {
        while let Some(next) = self.published.pop_front() {
            if let (Some(version), Some(current)) = (next.version, self.sync.version(&next.uri)) {
                if version < current {
                    continue;
                }
            }
            return Some(next);
        }
        None
    }

    /// What the server last said is wrong with a file, as it said it, for asking what fixes there are.
    pub fn raw_diagnostics(&self, uri: &str) -> &[Value] {
        self.raw_diagnostics.get(&as_written_here(uri)).map_or(&[], Vec::as_slice)
    }

    /// Forgets what was said of a file that was closed.
    pub fn forget(&mut self, uri: &str) {
        let uri = as_written_here(uri);
        self.raw_diagnostics.remove(&uri);
        self.published.retain(|report| as_written_here(&report.uri) != uri);
    }

    pub fn take_said(&mut self) -> Option<Said> {
        self.said.pop_front()
    }

    /// The next notification of [`ClientOptions::listens_to`], its method and its parameters.
    pub fn take_told(&mut self) -> Option<(String, Value)> {
        self.told.pop_front()
    }

    pub fn take_question(&mut self) -> Option<Question> {
        self.questions.pop_front()
    }

    pub fn take_edit_request(&mut self) -> Option<EditRequest> {
        self.edits.pop_front()
    }

    pub fn take_refresh(&mut self) -> Option<Refresh> {
        self.refreshes.pop_front()
    }

    /// Answers a question with one of its actions by title, or with nothing for none of them. The
    /// result is what answers the server's request.
    pub fn answer_question(&mut self, token: u64, action: Option<&str>) -> Option<Value> {
        let actions = self.waiting_questions.remove(&token)?;
        Some(
            action
                .and_then(|wanted| {
                    actions
                        .into_iter()
                        .find(|each| each.get("title").and_then(Value::as_str) == Some(wanted))
                })
                .unwrap_or(Value::Null),
        )
    }

    /// Answers a request for edits, whether the editor made them.
    pub fn answer_edit(
        &mut self,
        token: u64,
        applied: bool,
        failure: Option<&str>,
    ) -> Option<Value> {
        self.waiting_edits.remove(&token)?;
        let mut answer = json!({ "applied": applied });
        if let (false, Some(failure)) = (applied, failure) {
            answer["failureReason"] = json!(failure);
        }
        Some(answer)
    }

    /// Lets go of everything waiting on the editor, the server being gone. Answers are not sent.
    pub fn abandon_waiting(&mut self) {
        self.waiting_questions.clear();
        self.waiting_edits.clear();
        self.questions.clear();
        self.edits.clear();
        self.progress.clear();
        self.has_loaded = false;
    }

    /// A request of the server's answered on the spot where it can be: its settings when it asks
    /// for them, a section each by its dotted name; refreshes noted; registrations kept.
    pub fn handle_request(&mut self, method: &str, params: Option<&Value>) -> RequestOutcome {
        match method {
            "workspace/codeLens/refresh" => self.refreshes.push_back(Refresh::CodeLens),
            "workspace/inlayHint/refresh" => self.refreshes.push_back(Refresh::InlayHints),
            "workspace/semanticTokens/refresh" => self.refreshes.push_back(Refresh::SemanticTokens),
            "workspace/diagnostic/refresh" => self.refreshes.push_back(Refresh::Diagnostics),
            "client/registerCapability" => self.register(params),
            "client/unregisterCapability" => self.unregister(params),
            "workspace/configuration" => {
                let Some(items) = params
                    .and_then(|p| p.get("items"))
                    .and_then(Value::as_array)
                else {
                    return RequestOutcome::Reply(None);
                };
                let sections = items
                    .iter()
                    .map(|item| {
                        let section = item
                            .get("section")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty());
                        section_of(self.settings.as_ref(), section)
                            .cloned()
                            .unwrap_or(Value::Null)
                    })
                    .collect();
                return RequestOutcome::Reply(Some(Value::Array(sections)));
            }
            "workspace/applyEdit" => {
                if !self.options.allow_workspace_edits {
                    return RequestOutcome::Reply(Some(json!({
                        "applied": false,
                        "failureReason": "This language server session can't edit workspace files."
                    })));
                }
                let mut edit = params
                    .and_then(|p| p.get("edit"))
                    .map(parse_workspace_edit)
                    .unwrap_or_else(|| WorkspaceEdit {
                        invalid: true,
                        ..Default::default()
                    });
                let token = self.token();
                // Capture the revision at receipt, before the UI can flush a newer
                // didChange. A null version still addresses that original buffer.
                for path in edit.edits.keys() {
                    if let Some(received) = self.sync.version(&file_uri(path)) {
                        if *edit.versions.entry(path.clone()).or_insert(received) != received {
                            edit.invalid = true;
                        }
                    }
                }
                self.waiting_edits.insert(token, ());
                self.edits.push_back(EditRequest {
                    token,
                    label: params
                        .and_then(|p| p.get("label"))
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    edit,
                });
                return RequestOutcome::Deferred(token);
            }
            "window/showMessageRequest" => {
                let Some(asked) = params.filter(|p| p.is_object()) else {
                    return RequestOutcome::Reply(None);
                };
                let actions: Vec<Value> = asked
                    .get("actions")
                    .and_then(Value::as_array)
                    .map(|actions| actions.iter().filter(|a| a.is_object()).cloned().collect())
                    .unwrap_or_default();
                let token = self.token();
                self.questions.push_back(Question {
                    token,
                    server: self.options.name.clone(),
                    message: asked
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_owned(),
                    warning: crate::json_i32(asked.get("type"), 3) <= 2,
                    actions: actions
                        .iter()
                        .map(|a| {
                            a.get("title")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned()
                        })
                        .collect(),
                });
                self.waiting_questions.insert(token, actions);
                return RequestOutcome::Deferred(token);
            }
            _ => {}
        }
        RequestOutcome::Reply(None)
    }

    fn token(&mut self) -> u64 {
        self.next_token += 1;
        self.next_token
    }

    fn register(&mut self, params: Option<&Value>) {
        let Some(list) = params
            .and_then(|p| p.get("registrations"))
            .and_then(Value::as_array)
        else {
            return;
        };
        for registration in list {
            let (Some(id), Some(method)) = (
                registration.get("id").and_then(Value::as_str),
                registration.get("method").and_then(Value::as_str),
            ) else {
                continue;
            };
            self.registrations.retain(|known| known.id != id);
            self.registrations.push(Registration {
                id: id.to_owned(),
                method: method.to_owned(),
                options: registration
                    .get("registerOptions")
                    .cloned()
                    .unwrap_or(Value::Null),
            });
        }
    }

    fn unregister(&mut self, params: Option<&Value>) {
        let Some(list) = params
            .and_then(|p| {
                p.get("unregisterations")
                    .or_else(|| p.get("unregistrations"))
            })
            .and_then(Value::as_array)
        else {
            return;
        };
        for entry in list {
            if let Some(id) = entry.get("id").and_then(Value::as_str) {
                self.registrations.retain(|known| known.id != id);
            }
        }
    }

    pub fn registrations(&self) -> &[Registration] {
        &self.registrations
    }

    // -- watched files ---------------------------------------------------------

    // What the server registered to be told of, each as its kinds, its glob and the folder the glob is under. A
    // watcher that cannot be read (no glob, a folder that is not a file) is let go of, as it is in C#.
    fn watchers(&self) -> Vec<(i32, String, Option<String>)> {
        self.registrations
            .iter()
            .filter(|r| r.method == "workspace/didChangeWatchedFiles")
            .filter_map(|r| r.options.get("watchers").and_then(Value::as_array))
            .flatten()
            .filter_map(|watcher| {
                let kinds = crate::json_i32(watcher.get("kind"), 7);
                match watcher.get("globPattern")? {
                    Value::String(pattern) if !pattern.is_empty() => {
                        Some((kinds, pattern.clone(), None))
                    }
                    Value::Object(relative) => {
                        let base = relative.get("baseUri").and_then(|b| {
                            b.as_str().or_else(|| b.get("uri").and_then(Value::as_str))
                        })?;
                        let base = path_from_uri(base)?.replace('\\', "/");
                        let pattern = relative.get("pattern").and_then(Value::as_str)?;
                        (!pattern.is_empty()).then(|| (kinds, pattern.to_owned(), Some(base)))
                    }
                    _ => None,
                }
            })
            .collect()
    }

    /// Whether the server wants to be told of this change to a file on the disk. By what it registered
    /// for `workspace/didChangeWatchedFiles`, case ignored as the C# client does; a server that has
    /// registered nothing readable is told of everything.
    pub fn watches(&self, path: &str, change: FileChange) -> bool {
        let watchers = self.watchers();
        if watchers.is_empty() {
            return true;
        }
        let wanted = 1 << (change as i32 - 1);
        let normalized = path.replace('\\', "/").to_lowercase();
        watchers.iter().any(|(kinds, pattern, base)| {
            kinds & wanted != 0
                && glob_matches(
                    &pattern.to_lowercase(),
                    &normalized,
                    base.as_ref().map(|base| base.to_lowercase()).as_deref(),
                )
        })
    }

    /// Whether the server said which files it wants to be told of, rather than being told of all of them.
    pub fn watches_files(&self) -> bool {
        !self.watchers().is_empty()
    }

    /// The `didChangeWatchedFiles` notification for what changed on the disk, leaving out what is
    /// open in the server (its text goes by `didChange` alone, a second word about the same write
    /// made an edit twice) and what the server did not ask for. `None` for nothing to say.
    pub fn files_changed(&self, changes: &[(String, FileChange)]) -> Option<Notification> {
        let list: Vec<Value> = changes
            .iter()
            .filter(|(path, change)| {
                let open = self.sync.is_open(&file_uri(path));
                (*change == FileChange::Deleted || !open) && self.watches(path, *change)
            })
            .map(|(path, change)| json!({ "uri": file_uri(path), "type": *change as i32 }))
            .collect();
        (!list.is_empty()).then(|| {
            (
                "workspace/didChangeWatchedFiles".to_owned(),
                json!({ "changes": list }),
            )
        })
    }
}

fn configuration_notification(settings: Option<&Value>) -> Notification {
    (
        "workspace/didChangeConfiguration".to_owned(),
        json!({ "settings": settings.cloned().unwrap_or_else(|| json!({})) }),
    )
}

/// A section of settings by its dotted name; the whole of them for none.
pub fn section_of<'a>(settings: Option<&'a Value>, section: Option<&str>) -> Option<&'a Value> {
    let mut at = settings?;
    if let Some(section) = section {
        for part in section.split('.') {
            at = at.get(part)?;
        }
    }
    Some(at)
}

// ---------------------------------------------------------------------------
// Globs of `didChangeWatchedFiles`: `*`, `**`, `?`, `{a,b}` and `[abc]`

fn expand_braces(pattern: &str) -> Vec<String> {
    let Some(open) = pattern.find('{') else {
        return vec![pattern.to_owned()];
    };
    let mut depth = 0;
    let mut close = None;
    for (index, c) in pattern[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + index);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(close) = close else {
        return vec![pattern.to_owned()];
    };
    let (head, tail) = (&pattern[..open], &pattern[close + 1..]);
    let (mut options, mut depth, mut from) = (Vec::new(), 0, open + 1);
    for (index, c) in pattern[open + 1..close].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            ',' if depth == 0 => {
                options.push(&pattern[from..open + 1 + index]);
                from = open + 2 + index;
            }
            _ => {}
        }
    }
    options.push(&pattern[from..close]);
    options
        .into_iter()
        .flat_map(|option| expand_braces(&format!("{head}{option}{tail}")))
        .collect()
}

fn match_segments(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((&"**", rest)) => (0..=path.len()).any(|skip| match_segments(rest, &path[skip..])),
        Some((first, rest)) => match path.split_first() {
            Some((segment, remaining)) => {
                match_segment(first, segment) && match_segments(rest, remaining)
            }
            None => false,
        },
    }
}

fn match_segment(pattern: &str, text: &str) -> bool {
    fn go(p: &[char], t: &[char]) -> bool {
        match p.split_first() {
            None => t.is_empty(),
            Some(('*', rest)) => (0..=t.len()).any(|skip| go(rest, &t[skip..])),
            Some(('?', rest)) => !t.is_empty() && go(rest, &t[1..]),
            Some(('[', rest)) => {
                let Some(close) = rest.iter().position(|c| *c == ']') else {
                    return !t.is_empty() && t[0] == '[' && go(rest, &t[1..]);
                };
                let (set, after) = (&rest[..close], &rest[close + 1..]);
                let (negated, set) = match set.split_first() {
                    Some(('!' | '^', inner)) => (true, inner),
                    _ => (false, set),
                };
                let Some(&c) = t.first() else { return false };
                let mut hit = false;
                let mut i = 0;
                while i < set.len() {
                    if i + 2 < set.len() && set[i + 1] == '-' {
                        hit |= set[i] <= c && c <= set[i + 2];
                        i += 3;
                    } else {
                        hit |= set[i] == c;
                        i += 1;
                    }
                }
                hit != negated && go(after, &t[1..])
            }
            Some((c, rest)) => t.first() == Some(c) && go(rest, &t[1..]),
        }
    }
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    go(&p, &t)
}

/// Whether a path matches a watcher's glob. A pattern that is not absolute is looked for anywhere
/// below its base (the whole path for a bare pattern).
pub fn glob_matches(pattern: &str, path: &str, base: Option<&str>) -> bool {
    let pattern = pattern.replace('\\', "/");
    let path_in = |from: &str| -> Option<String> {
        let from = from.trim_end_matches('/');
        path.strip_prefix(from)
            .and_then(|rest| rest.strip_prefix('/'))
            .map(str::to_owned)
    };
    let target = match base {
        Some(base) => match path_in(base) {
            Some(relative) => relative,
            None => return false,
        },
        None => path.to_owned(),
    };
    let absolute = pattern.starts_with('/') || pattern.as_bytes().get(1) == Some(&b':');
    expand_braces(&pattern).into_iter().any(|alternative| {
        let alternative = if base.is_none() && !absolute {
            format!("**/{alternative}")
        } else {
            alternative
        };
        let pattern_segments: Vec<&str> = alternative.trim_start_matches('/').split('/').collect();
        let path_segments: Vec<&str> = target.trim_start_matches('/').split('/').collect();
        match_segments(&pattern_segments, &path_segments)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_is_asked_about_the_names_it_wants_to_know() {
        let of = |filters: Value| {
            ServerCapabilities::new(json!({ "workspace": { "fileOperations": { "willRename": { "filters": filters } } } }))
        };
        let rust = of(json!([
            { "scheme": "file", "pattern": { "glob": "**/*.rs", "matches": "file" } },
            { "scheme": "file", "pattern": { "glob": "**", "matches": "folder" } },
        ]));
        assert!(rust.asks_about_renamed("C:\\work\\src\\Main.RS", false));
        assert!(!rust.asks_about_renamed("C:\\work\\notes.md", false));
        assert!(rust.asks_about_renamed("C:\\work\\src", true));
        let both = of(json!([{ "pattern": { "glob": "**/*.{ts,tsx}" } }]));
        assert!(both.asks_about_renamed("/work/a.tsx", false) && both.asks_about_renamed("/work/odd.ts", true));
        assert!(!of(json!([{ "scheme": "untitled", "pattern": { "glob": "**" } }])).asks_about_renamed("/work/a.ts", false));
        assert!(!ServerCapabilities::new(json!({})).asks_about_renamed("/work/a.ts", false));
    }

    /// rust-analyzer writes the drive in lower case, others escape its colon. What they said was wrong has to go along when
    /// they are asked for fixes.
    #[test]
    fn what_is_wrong_with_a_file_is_known_however_the_server_writes_its_address() {
        let mut session = LanguageSession::new(ClientOptions::new("server", "rust", "/project"));
        let here = file_uri("C:/project/a b.rs");
        let mut ways = vec!["file:///C%3A/project/a%20b.rs", "file:///C:/project/a%20b.rs"];
        if cfg!(windows) {
            ways.extend(["file:///c:/project/a%20b.rs", "file:///c%3A/project/a%20b.rs"]);
        }
        for (count, way) in ways.into_iter().enumerate() {
            let wrong = vec![json!({ "message": way }); count + 1];
            assert!(session.publish(&json!({ "uri": way, "diagnostics": wrong })), "{way}");
            assert_eq!(session.raw_diagnostics(&here), wrong, "{way}");
            session.forget(&here);
            assert!(session.raw_diagnostics(&here).is_empty() && session.take_diagnostics().is_none(), "{way}");
        }
    }

    #[test]
    fn the_work_of_a_server_is_known_until_it_is_done() {
        let mut session = LanguageSession::new(ClientOptions::new("server", "rust", "/project"));
        assert_eq!(client_capabilities(session.options())["window"]["workDoneProgress"], true);
        let mut says = |token: Value, value: Value| {
            session.handle_notification("$/progress", Some(&json!({ "token": token, "value": value })));
            session.progress().map(ToString::to_string)
        };
        assert_eq!(says(json!(1), json!({ "kind": "report", "percentage": 3 })), None, "it never began");
        assert_eq!(says(json!(1), json!({ "kind": "begin", "title": "Loading" })).as_deref(), Some("Loading"));
        let begins = json!({ "kind": "begin", "title": "Indexing", "percentage": 0 });
        assert_eq!(says(json!("index"), begins).as_deref(), Some("Indexing 0%"));
        let goes_on = json!({ "kind": "report", "message": "12/80 (serde)", "percentage": 15.7 });
        assert_eq!(says(json!("index"), goes_on).as_deref(), Some("Indexing 15%"));
        let more = json!({ "kind": "report", "message": "13/80 (syn)" });
        assert_eq!(says(json!("index"), more).as_deref(), Some("Indexing 15%"), "the share is as before");
        assert_eq!(says(json!("index"), json!({ "kind": "end" })).as_deref(), Some("Loading"));
        assert_eq!(says(json!(1), json!({ "kind": "end" })), None);

        let long = json!({ "kind": "begin", "title": "", "message": "\u{e4}".repeat(90) });
        assert_eq!(says(json!(2), long), Some("\u{e4}".repeat(40) + "\u{2026}"));
        for token in 0..100 {
            says(json!(token), json!({ "kind": "begin", "title": "Again" }));
        }
        assert_eq!(session.progress.len(), MAX_PROGRESS);
        session.abandon_waiting();
        assert_eq!(session.progress(), None);
    }

    #[test]
    fn a_host_takes_the_notifications_that_it_listens_to() {
        let mut options = ClientOptions::new("vue", "vue", "/shop");
        options.listens_to = vec!["tsserver/request".to_owned()];
        let mut session = LanguageSession::new(options);
        session.handle_notification("tsserver/request", Some(&json!([[1, "_vue:projectInfo", {}]])));
        session.handle_notification("vue/other", Some(&json!({})));
        assert_eq!(session.take_told(), Some(("tsserver/request".to_owned(), json!([[1, "_vue:projectInfo", {}]]))));
        assert_eq!(session.take_told(), None);
    }

    #[test]
    fn a_server_that_says_when_it_has_read_the_projects_has_loaded() {
        let mut session = LanguageSession::new(ClientOptions::new("server", "java", "/project"));
        for kind in ["Starting", "ProjectStatus", "Started"] {
            session.handle_notification("language/status", Some(&json!({ "type": kind, "message": "Ready" })));
            assert!(!session.has_loaded(), "{kind}");
        }
        session.handle_notification("language/status", Some(&json!({ "type": "ServiceReady", "message": "ServiceReady" })));
        assert!(session.has_loaded());
        session.abandon_waiting();
        assert!(!session.has_loaded(), "the next one begins anew");
    }
}
