//! The workflows of the `editor_tools` example against the real tooling service, real editors and
//! the real portable protocol clients: nothing is replaced by a stand-in. The server and the adapter
//! are the other end of a conversation, so their half of it is written here as the protocol messages
//! they would send, and what the host sends is read from the client's outbox. No process is started.
//!
//! The cases follow the C# regression tests of `Horizon.Tests/Scripting`: code action resolution,
//! workspace edits that change several documents, position encodings, cancelled requests, debug
//! launches and breakpoints.
#![cfg(not(target_arch = "wasm32"))]
#![allow(dead_code)]

#[path = "../examples/editor_tools/dialog.rs"]
mod dialog;
#[path = "../examples/editor_tools/editors.rs"]
mod editors;
#[path = "../examples/editor_tools/launch.rs"]
mod launch;
#[path = "../examples/editor_tools/report.rs"]
mod report;
#[path = "../examples/editor_tools/results.rs"]
mod results;
#[path = "../examples/editor_tools/workflow.rs"]
mod workflow;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use horizon::tooling::{
    ClientOptions, CodeAction, DapMessage, DebugClient, JsonRpcId, JsonRpcMessage, LaunchOptions,
    LspPosition, LspRange, RemoteError, TextEdit, file_uri, parse_dap_message,
};
use horizon::ui::controls::TextBox;
use horizon::ui::editor::CodeEditor;
use horizon::ui::tooling::{
    ClientDebug, ClientLanguage, ClosedFiles, DebugCommand, DebugUiEvent, DocumentId,
    LanguageEvent, MessageLink, NavigationKind, ToolingCodeAction, ToolingConfig, ToolingError,
    ToolingEvent, ToolingService, WorkspaceEditError,
};
use horizon::ui::{Action, Ui, WidgetId};

use dialog::{LaunchDialog, Outcome, Target};
use editors::UiEditors;
use launch::{
    AdapterLaunch, LaunchError, ServerLaunch, Session, join_command_line, resolve_program,
    split_command_line, substitute_root,
};
use report::{
    FileStatus, Lifecycle, Log, ServerView, edit_failure, executing_text, file_status,
    output_lines, stack_lines, variable_lines,
};
use workflow::{
    Cancelled, DebugStarted, Debugger, Links, Servers, Started, StopOutcome, Transports,
    cancel_everything, language_of, language_on, route_of, sync_execution_lines,
};

// -- the command line -----------------------------------------------------------------------------

fn words(line: &str) -> Vec<String> {
    split_command_line(line).expect("a command line that splits")
}

#[test]
fn a_command_line_splits_on_spaces_and_quotes() {
    assert_eq!(words("server --stdio"), ["server", "--stdio"]);
    assert_eq!(words("  a   b  "), ["a", "b"]);
    assert_eq!(
        words(r#""C:\Program Files\srv.exe" --log "a b""#),
        [r"C:\Program Files\srv.exe", "--log", "a b"]
    );
    assert_eq!(words("'single quoted' x"), ["single quoted", "x"]);
    assert_eq!(words(r#"say "he said \"hi\"""#), ["say", r#"he said "hi""#]);
    assert_eq!(words(r#"empty "" end"#), ["empty", "", "end"]);
    assert!(words("").is_empty());
}

#[test]
fn a_windows_path_keeps_its_backslashes() {
    assert_eq!(words(r"C:\tools\srv.exe -x"), [r"C:\tools\srv.exe", "-x"]);
}

#[test]
fn a_quote_that_is_never_closed_is_an_error_not_a_guess() {
    assert_eq!(
        split_command_line(r#"srv "unfinished"#),
        Err(LaunchError::UnterminatedQuote('"'))
    );
    assert_eq!(
        split_command_line("srv 'unfinished"),
        Err(LaunchError::UnterminatedQuote('\''))
    );
}

#[test]
fn what_is_joined_splits_back_to_what_it_was() {
    let parts: Vec<String> = [
        "plain",
        "with space",
        r#"has "quotes""#,
        "",
        r"C:\a b\c",
        "it's",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    assert_eq!(words(&join_command_line(&parts)), parts);
}

#[test]
fn nothing_typed_is_evaluated() {
    // A shell would expand or run these, the host passes them on as they are
    let line = "srv $HOME `id` ; rm -rf x && echo %PATH% $(whoami) *";
    assert_eq!(
        words(line),
        [
            "srv",
            "$HOME",
            "`id`",
            ";",
            "rm",
            "-rf",
            "x",
            "&&",
            "echo",
            "%PATH%",
            "$(whoami)",
            "*"
        ]
    );
}

#[test]
fn root_in_an_argument_is_the_workspace_folder() {
    assert_eq!(
        substitute_root("--root={root}/src", "/work"),
        "--root=/work/src"
    );
    assert_eq!(substitute_root("--plain", "/work"), "--plain");
}

// -- what a launch is checked for -------------------------------------------------------------------

fn this_program() -> String {
    std::env::current_exe()
        .expect("the test program")
        .to_string_lossy()
        .into_owned()
}

fn temp_folder() -> String {
    std::env::temp_dir().to_string_lossy().into_owned()
}

fn server(command_line: &str) -> ServerLaunch {
    ServerLaunch {
        name: "test-server".to_owned(),
        command_line: command_line.to_owned(),
        language_id: "rust".to_owned(),
        extensions: ".rs .toml".to_owned(),
        root: temp_folder(),
    }
}

fn adapter(command_line: &str) -> AdapterLaunch {
    AdapterLaunch {
        command_line: command_line.to_owned(),
        kind: "coreclr".to_owned(),
        program: "app.dll".to_owned(),
        program_arguments: String::new(),
        working_directory: temp_folder(),
        attach_process: String::new(),
    }
}

#[test]
fn a_server_that_is_checked_is_planned_without_being_started() {
    let command = format!("\"{}\" --stdio --root {{root}}", this_program());
    let plan = server(&command).plan(None).expect("a plan");
    assert_eq!(plan.arguments, ["--stdio", "--root", &temp_folder()]);
    assert_eq!(plan.extensions, [".rs", ".toml"]);
    assert_eq!(plan.options.language_id, "rust");
    assert_eq!(plan.options.root_directory, temp_folder());
}

#[test]
fn a_launch_that_cannot_work_says_why() {
    assert_eq!(
        server("").plan(None).unwrap_err(),
        LaunchError::EmptyCommand
    );
    assert_eq!(
        server("   ").plan(None).unwrap_err(),
        LaunchError::EmptyCommand
    );
    assert!(matches!(
        server("definitely-not-a-program-xyz").plan(None),
        Err(LaunchError::NotFound(name)) if name == "definitely-not-a-program-xyz"
    ));
    // The folder is quoted as the dialog would, `temp_dir` ends in a separator on Windows and a
    // bare backslash before the closing quote would escape it
    let folder = join_command_line(&[temp_folder()]);
    assert!(matches!(
        server(&folder).plan(None),
        Err(LaunchError::NotAFile(_))
    ));
    let mut bad = server(&this_program());
    bad.extensions = ".rs rs".to_owned();
    assert_eq!(
        bad.plan(None).unwrap_err(),
        LaunchError::BadExtension("rs".to_owned())
    );
    let mut nowhere = server(&this_program());
    nowhere.root = "/no/such/folder/for/the/server".to_owned();
    assert!(matches!(nowhere.plan(None), Err(LaunchError::NoFolder(_))));
    let mut nameless = server(&this_program());
    nameless.name = " ".to_owned();
    assert_eq!(
        nameless.plan(None).unwrap_err(),
        LaunchError::Missing("name")
    );
    let mut quote = server(&this_program());
    quote.command_line.push_str(" \"open");
    assert_eq!(
        quote.plan(None).unwrap_err(),
        LaunchError::UnterminatedQuote('"')
    );
}

#[test]
fn every_message_of_a_failed_launch_can_be_read() {
    let all = [
        LaunchError::EmptyCommand,
        LaunchError::UnterminatedQuote('"'),
        LaunchError::NotFound("x".into()),
        LaunchError::NotAFile("x".into()),
        LaunchError::Missing("name"),
        LaunchError::BadExtension("x".into()),
        LaunchError::UnknownKind("x".into()),
        LaunchError::NoProgram,
        LaunchError::NoFolder("x".into()),
        LaunchError::NoProcesses,
        LaunchError::BadProcess("x".into()),
        LaunchError::NoTransport("the language server x".into()),
        LaunchError::Refused {
            program: "x".into(),
            why: "denied".into(),
        },
    ];
    for error in all {
        assert!(!error.to_string().is_empty());
    }
    assert!(LaunchError::NoProcesses.to_string().contains("browser"));
}

#[test]
fn a_program_is_found_on_the_path_by_name_and_not_run() {
    let exe = std::path::PathBuf::from(this_program());
    let folder = exe.parent().expect("a folder").to_path_buf();
    let name = exe
        .file_name()
        .expect("a name")
        .to_string_lossy()
        .into_owned();
    let path = std::env::join_paths([folder]).expect("a path");
    assert_eq!(resolve_program(&name, path.to_str()).expect("found"), exe);
    assert!(matches!(
        resolve_program(&name, None),
        Err(LaunchError::NotFound(_))
    ));
}

#[test]
fn an_adapter_launch_is_checked_for_its_kind_and_program() {
    let line = format!("\"{}\" --interpreter=vscode", this_program());
    let plan = adapter(&line).plan(None).expect("a plan");
    assert_eq!(plan.arguments, ["--interpreter=vscode"]);
    let Session::Launch(launch) = &plan.session else {
        panic!("a program to launch is a launch");
    };
    assert_eq!(launch.program, "app.dll");
    assert_eq!(launch.kind, "coreclr");

    let mut kind = adapter(&line);
    kind.kind = "gdb".to_owned();
    assert_eq!(
        kind.plan(None).unwrap_err(),
        LaunchError::UnknownKind("gdb".to_owned())
    );
    let mut none = adapter(&line);
    none.program = " ".to_owned();
    assert_eq!(none.plan(None).unwrap_err(), LaunchError::NoProgram);
    let mut arguments = adapter(&line);
    arguments.program_arguments = "a \"b c\" $HOME".to_owned();
    let Session::Launch(launch) = arguments.plan(None).expect("a plan").session else {
        panic!("a program to launch is a launch");
    };
    assert_eq!(launch.arguments, ["a", "b c", "$HOME"]);
}

// -- the dialog, in a real UI -------------------------------------------------------------------------

#[test]
fn the_dialog_holds_what_is_typed_and_reports_the_presses() {
    let mut ui = Ui::new();
    let dialog = LaunchDialog::for_server(&mut ui, &server("srv --stdio"), false);
    assert_eq!(dialog.target, Target::Server);
    assert_eq!(dialog.server(&ui), server("srv --stdio"));

    dialog.set_value(&mut ui, "command", "other --flag");
    dialog.set_value(&mut ui, "language", "toml");
    let edited = dialog.server(&ui);
    assert_eq!(edited.command_line, "other --flag");
    assert_eq!(edited.language_id, "toml");

    let start = dialog.start_button();
    let cancel = dialog.cancel_button();
    assert_eq!(
        dialog.outcome(start, &Action::Pressed),
        Some(Outcome::Start)
    );
    assert_eq!(
        dialog.outcome(cancel, &Action::Pressed),
        Some(Outcome::Cancel)
    );
    let line = dialog.field_widget("command").expect("a line");
    assert_eq!(
        dialog.outcome(line, &Action::Submitted(String::new())),
        Some(Outcome::Start)
    );
    // Typing in a line is not a decision
    assert_eq!(dialog.outcome(line, &Action::Changed), None);

    dialog.show_problem(&mut ui, "no such program");
    assert_eq!(dialog.problem_text(&ui), "no such program");
    dialog.close(&mut ui);
}

#[test]
fn a_running_server_is_offered_a_restart_and_the_adapter_its_own_lines() {
    let mut ui = Ui::new();
    let dialog = LaunchDialog::for_adapter(&mut ui, &adapter("dbg"), true);
    assert_eq!(dialog.target, Target::Adapter);
    assert_eq!(dialog.adapter(&ui), adapter("dbg"));
    dialog.close(&mut ui);
    // The text box can hold a command line longer than a default one
    let long = "x".repeat(900);
    let dialog = LaunchDialog::for_server(&mut ui, &server(&long), true);
    assert_eq!(dialog.server(&ui).command_line.len(), 900);
    let input = dialog.field_widget("command").expect("a line");
    assert!(ui.get::<TextBox>(input).is_some());
}

// -- the editors and the protocol ------------------------------------------------------------------------

/// A service with real editors in a real UI, and a real language client whose other end is the test.
struct Rig {
    service: ToolingService,
    ui: Ui,
    widgets: HashMap<DocumentId, WidgetId>,
    docs: Vec<DocumentId>,
    paths: Vec<String>,
    now: u64,
}

impl Rig {
    fn new(files: &[(&str, &str)], config: ToolingConfig) -> Self {
        let mut rig = Self {
            service: ToolingService::new(config),
            ui: Ui::new(),
            widgets: HashMap::new(),
            docs: Vec::new(),
            paths: Vec::new(),
            now: 0,
        };
        for (name, text) in files {
            rig.add(name, text);
        }
        rig
    }

    fn path(name: &str) -> String {
        std::env::temp_dir()
            .join(format!("horizon-editor-tools-{name}"))
            .to_string_lossy()
            .into_owned()
    }

    fn add(&mut self, name: &str, text: &str) -> DocumentId {
        let path = Self::path(name);
        let id = self.service.attach(&path).expect("attach");
        let widget = self.ui.add(CodeEditor::new(text));
        self.widgets.insert(id, widget);
        self.docs.push(id);
        self.paths.push(path);
        id
    }

    fn editor(&mut self, index: usize) -> &mut CodeEditor {
        let widget = self.widgets[&self.docs[index]];
        self.ui.get_mut::<CodeEditor>(widget).expect("an editor")
    }

    fn text(&mut self, index: usize) -> String {
        self.editor(index).document().text()
    }

    fn pump(&mut self) {
        self.now += 400;
        let mut editors = UiEditors {
            ui: &mut self.ui,
            widgets: &self.widgets,
        };
        self.service.pump(self.now, &mut editors);
    }

    fn uri(&self, index: usize) -> String {
        file_uri(&self.paths[index])
    }

    /// What the host sent the server since the last time.
    fn sent(&mut self) -> Vec<JsonRpcMessage> {
        self.service
            .language_mut()
            .and_then(|language| language.backend_mut().protocol_client())
            .map(|client| client.drain_outbox())
            .unwrap_or_default()
    }

    fn deliver(&mut self, message: JsonRpcMessage) {
        self.service
            .language_mut()
            .and_then(|language| language.backend_mut().protocol_client())
            .expect("a protocol client")
            .receive(message);
    }

    fn answer(&mut self, id: JsonRpcId, result: &str) {
        let text = format!(
            r#"{{"jsonrpc":"2.0","id":{},"result":{result}}}"#,
            rpc_id(&id)
        );
        self.deliver(JsonRpcMessage::parse(text.as_bytes()).expect("a response"));
    }

    fn fail(&mut self, id: JsonRpcId, message: &str) {
        self.deliver(JsonRpcMessage::Response {
            id,
            result: None,
            error: Some(RemoteError {
                code: -32803,
                message: message.to_owned(),
                data: None,
            }),
        });
    }

    /// Starts the client and has the server answer initialize, as one that offers what is used here.
    fn ready(&mut self, encoding: &str) {
        self.ready_with(encoding, "true");
    }

    /// [`Rig::ready`] with the server's own `renameProvider` (a JSON value).
    fn ready_with(&mut self, encoding: &str, rename_provider: &str) {
        let options = ClientOptions::new("test-server", "rust", temp_folder());
        self.service
            .enable_language(Box::new(ClientLanguage::start(options)));
        let initialize = self.request_of("initialize");
        self.answer(
            initialize,
            &format!(
                r#"{{"capabilities":{{"positionEncoding":"{encoding}",
                "textDocumentSync":{{"openClose":true,"change":2}},
                "codeActionProvider":true,"renameProvider":{rename_provider},
                "completionProvider":{{"triggerCharacters":["."]}},
                "hoverProvider":true,"definitionProvider":true,"referencesProvider":true}}}}"#
            ),
        );
        self.pump();
        assert!(
            self.events()
                .iter()
                .any(|e| matches!(e, ToolingEvent::Language(LanguageEvent::Ready)))
        );
        // What the server was told of the documents, so the next read sees only what follows
        let told = self.sent();
        assert!(
            told.iter().any(|m| matches!(
                m,
                JsonRpcMessage::Notification { method, .. } if method == "textDocument/didOpen"
            )),
            "the documents are opened in the server"
        );
    }

    /// The id of the request of a method the host has sent, reading what was sent until it is found.
    fn request_of(&mut self, method: &str) -> JsonRpcId {
        let sent = self.sent();
        sent.into_iter()
            .find_map(|message| match message {
                JsonRpcMessage::Request {
                    id, method: sent, ..
                } if sent == method => Some(id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("the host sent no {method}"))
    }

    fn events(&mut self) -> Vec<ToolingEvent> {
        let mut found = Vec::new();
        while let Some(event) = self.service.take_event() {
            found.push(event);
        }
        found
    }
}

fn rpc_id(id: &JsonRpcId) -> String {
    match id {
        JsonRpcId::I64(number) => number.to_string(),
        JsonRpcId::String(text) => format!("\"{text}\""),
    }
}

/// A text edit as the protocol writes it. The text must not need escaping.
fn edit(line: u32, from: u32, to_line: u32, to: u32, text: &str) -> String {
    format!(
        r#"{{"range":{{"start":{{"line":{line},"character":{from}}},"end":{{"line":{to_line},"character":{to}}}}},"newText":"{text}"}}"#
    )
}

/// The `changes` of a workspace edit: the edits to each file, by its URI.
fn changes(files: &[(String, Vec<String>)]) -> String {
    let files: Vec<String> = files
        .iter()
        .map(|(uri, edits)| format!(r#""{uri}":[{}]"#, edits.join(",")))
        .collect();
    format!("{{{}}}", files.join(","))
}

fn code_action_results(title: &str, changes: &str) -> String {
    format!(r#"[{{"title":"{title}","kind":"refactor","edit":{{"changes":{changes}}}}}]"#)
}

impl Rig {
    /// Asks for code actions at a document and has the server answer with these changes.
    fn offered(&mut self, index: usize, title: &str, changes: String) -> Vec<ToolingCodeAction> {
        let id = self.docs[index];
        {
            let mut editors = UiEditors {
                ui: &mut self.ui,
                widgets: &self.widgets,
            };
            self.service
                .language_mut()
                .expect("a language server")
                .code_actions(id, &mut editors, None)
                .expect("a request");
        }
        let request = self.request_of("textDocument/codeAction");
        self.answer(request, &code_action_results(title, &changes));
        self.pump();
        self.events()
            .into_iter()
            .find_map(|event| match event {
                ToolingEvent::Language(LanguageEvent::CodeActions { actions, .. }) => Some(actions),
                _ => None,
            })
            .expect("the actions were offered")
    }

    fn apply(
        &mut self,
        action: &ToolingCodeAction,
    ) -> Result<horizon::ui::tooling::AppliedEdit, ToolingError> {
        let mut editors = UiEditors {
            ui: &mut self.ui,
            widgets: &self.widgets,
        };
        self.service.apply_code_action(action, &mut editors)
    }
}

mod chooser {
    use super::*;
    use horizon::prelude::{InputEvent, InputState, Key, MouseButton, Rect, vec2};
    use horizon::tooling::{Place, PositionEncodingKind};
    use results::{Pick, Picker};

    fn frame(
        r: &mut Rig,
        p: Option<&Picker>,
        events: impl IntoIterator<Item = InputEvent>,
    ) -> Option<Pick> {
        let mut input = InputState::default();
        for e in events {
            input.push(e);
        }
        r.ui.update(&input, Rect::new(0., 0., 900., 600.), 0.016);
        let actions: Vec<_> = r.ui.drain_actions().collect();
        actions
            .iter()
            .find_map(|(id, a)| p?.outcome(&r.ui, &r.widgets, *id, a))
    }
    fn navigate(r: &mut Rig) -> JsonRpcId {
        let at = r.editor(0).caret_position();
        r.service
            .language_mut()
            .unwrap()
            .navigate(
                r.docs[0],
                &mut UiEditors {
                    ui: &mut r.ui,
                    widgets: &r.widgets,
                },
                at,
                NavigationKind::Definition,
            )
            .unwrap();
        r.request_of("textDocument/definition")
    }
    fn locations(r: &mut Rig) -> Picker {
        let places = [(0, 0), (1, 1), (1, 2)].map(|(i, c)| Place {
            path: r.paths[i].clone(),
            range: LspRange::new(LspPosition::new(0, c), LspPosition::new(0, c)),
        });
        Picker::locations(
            &mut r.ui,
            &r.service,
            &r.widgets,
            &places,
            PositionEncodingKind::Utf16,
        )
    }
    #[test]
    fn keyboard_skips_split_surrogate_and_activates_second_file_then_escape_cancels() {
        let mut r = Rig::new(
            &[("a.rs", A), ("b.rs", "\u{1f600}b")],
            ToolingConfig::default(),
        );
        frame(&mut r, None, []);
        let p = locations(&mut r);
        frame(&mut r, Some(&p), [InputEvent::key(Key::Down, true)]);
        let pick = frame(&mut r, Some(&p), [InputEvent::key(Key::Enter, true)]);
        assert!(
            matches!(pick,Some(Pick::Location(id,at,_)) if id==r.docs[1] && at.column==4),
            "{pick:?}"
        );
        p.close(&mut r.ui);
        let p = locations(&mut r);
        assert_eq!(
            frame(&mut r, Some(&p), [InputEvent::key(Key::Escape, true)]),
            Some(Pick::Cancel)
        );
        p.close(&mut r.ui);
        assert_eq!(r.text(1), "\u{1f600}b");
    }
    #[test]
    fn pointer_applies_other_file_only_and_source_changes_invalidate_a_second_offer() {
        let mut r = two_files();
        frame(&mut r, None, []);
        let changes = changes(&[(r.uri(1), vec![edit(0, 3, 0, 4, "c")])]);
        let a = r.offered(0, "Rename b", changes.clone()).remove(0);
        let listed = [(None, a)];
        let p = Picker::actions(&mut r.ui, &r.widgets, &listed);
        frame(&mut r, Some(&p), []);
        let bounds = r.ui.bounds(p.widget).expect("picker laid out");
        let at = vec2(bounds.x + 20., bounds.y + 72.);
        let mut pick = None;
        for down in [true, false] {
            if let Some(choice) = frame(
                &mut r,
                Some(&p),
                [InputEvent::mouse(MouseButton::Left, down, at)],
            ) {
                assert!(pick.replace(choice).is_none());
            }
        }
        assert_eq!(pick, Some(Pick::Action(0)));
        p.close(&mut r.ui);
        r.apply(&listed[0].1).unwrap();
        assert_eq!(r.text(1), "fn c() { a(); }\n");
        assert_eq!(r.text(0), A);
        let a = r.offered(0, "Rename again", changes).remove(0);
        r.editor(0).document_mut().insert("//");
        assert!(r.apply(&a).is_err());
        assert_eq!(r.text(1), "fn c() { a(); }\n");
    }
    #[test]
    fn superseded_request_and_changed_destination_never_publish_places() {
        let mut r = two_files();
        let old = navigate(&mut r);
        let new = navigate(&mut r);
        let body = format!(
            r#"[{{"uri":"{}","range":{{"start":{{"line":0,"character":0}},"end":{{"line":0,"character":1}}}}}}]"#,
            r.uri(1)
        );
        r.answer(old, &body);
        r.pump();
        assert!(
            !r.events()
                .iter()
                .any(|e| matches!(e, ToolingEvent::Language(LanguageEvent::Places { .. })))
        );
        r.editor(1).document_mut().insert("//");
        r.answer(new, &body);
        r.pump();
        let events = r.events();
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, ToolingEvent::Language(LanguageEvent::Places { .. })))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, ToolingEvent::Language(LanguageEvent::Stale { .. })))
        );
    }
}

const A: &str = "fn a() {}\n";
const B: &str = "fn b() { a(); }\n";

fn two_files() -> Rig {
    let mut rig = Rig::new(&[("a.rs", A), ("b.rs", B)], ToolingConfig::default());
    rig.ready("utf-16");
    rig
}

fn inline_a(rig: &Rig) -> String {
    changes(&[
        (rig.uri(0), vec![edit(0, 0, 1, 0, "")]),
        (rig.uri(1), vec![edit(0, 9, 0, 12, "{}")]),
    ])
}

#[test]
fn a_code_action_that_changes_two_open_files_changes_both() {
    let mut rig = two_files();
    let changes = inline_a(&rig);
    let actions = rig.offered(0, "Inline a", changes);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].files.len(), 2);
    assert!(actions[0].is_local());
    assert!(actions[0].closed_files().is_empty());

    let done = rig.apply(&actions[0]).expect("applied");
    assert_eq!(done.documents.len(), 2);
    assert!(done.elsewhere.is_empty());
    assert_eq!(rig.text(0), "");
    assert_eq!(rig.text(1), "fn b() { {}; }\n");

    // Each document took it in one undo step
    rig.editor(1).document_mut().undo();
    assert_eq!(rig.text(1), B);
}

#[test]
fn a_file_that_changed_since_the_action_was_offered_stops_all_of_it() {
    let mut rig = two_files();
    let changes = inline_a(&rig);
    let actions = rig.offered(0, "Inline a", changes);
    // The user types in the second file before choosing
    rig.editor(1).document_mut().insert("// ");
    let typed = rig.text(1);

    let error = rig.apply(&actions[0]).expect_err("stale");
    match &error {
        ToolingError::Edit(WorkspaceEditError::Stale { path }) => {
            assert!(path.to_lowercase().contains("b.rs"));
        }
        other => panic!("not stale: {other:?}"),
    }
    // Nothing was changed anywhere, not even the file that was still current
    assert_eq!(rig.text(0), A);
    assert_eq!(rig.text(1), typed);
    assert!(
        edit_failure(
            "Inline a",
            &WorkspaceEditError::Stale {
                path: "b.rs".into()
            }
        )
        .contains("ask again")
    );
}

#[test]
fn a_file_that_is_not_open_is_named_and_nothing_is_changed() {
    let mut rig = two_files();
    let closed = Rig::path("closed.rs");
    let changes = changes(&[
        (rig.uri(0), vec![edit(0, 0, 0, 2, "FN")]),
        (file_uri(&closed), vec![edit(0, 0, 0, 0, "// ")]),
    ]);
    let actions = rig.offered(0, "Touch closed", changes);
    assert!(!actions[0].is_local());
    assert_eq!(actions[0].closed_files().len(), 1);

    match rig.apply(&actions[0]).expect_err("closed") {
        ToolingError::Edit(WorkspaceEditError::Closed { paths }) => {
            assert_eq!(paths.len(), 1);
            assert!(paths[0].to_lowercase().contains("closed.rs"));
            let said = edit_failure("Touch closed", &WorkspaceEditError::Closed { paths });
            assert!(said.contains("closed.rs") && said.contains("open"));
        }
        other => panic!("not closed: {other:?}"),
    }
    assert_eq!(rig.text(0), A);
}

#[test]
fn closed_files_can_be_reported_instead_of_refused() {
    let config = ToolingConfig {
        closed_files: ClosedFiles::Report,
        ..ToolingConfig::default()
    };
    let mut rig = Rig::new(&[("a.rs", A)], config);
    rig.ready("utf-16");
    let closed = Rig::path("elsewhere.rs");
    let changes = changes(&[
        (rig.uri(0), vec![edit(0, 0, 0, 2, "FN")]),
        (file_uri(&closed), vec![edit(0, 0, 0, 0, "// ")]),
    ]);
    let actions = rig.offered(0, "Touch both", changes);
    let done = rig.apply(&actions[0]).expect("applied");
    assert_eq!(done.documents.len(), 1);
    assert_eq!(done.elsewhere.len(), 1);
    assert_eq!(rig.text(0), "FN a() {}\n");
}

#[test]
fn a_range_counted_in_utf16_lands_on_the_right_character() {
    let mut rig = Rig::new(&[("u.rs", "😀 x = 1;\n")], ToolingConfig::default());
    rig.ready("utf-16");
    // The emoji is two UTF-16 units, so x is at column 3
    let changes = changes(&[(rig.uri(0), vec![edit(0, 3, 0, 4, "y")])]);
    let actions = rig.offered(0, "Rename x", changes);
    rig.apply(&actions[0]).expect("applied");
    assert_eq!(rig.text(0), "😀 y = 1;\n");
}

#[test]
fn a_range_counted_in_bytes_is_read_that_way_when_the_server_chose_it() {
    let mut rig = Rig::new(&[("u.rs", "😀 x = 1;\n")], ToolingConfig::default());
    rig.ready("utf-8");
    // Four bytes for the emoji, one for the space
    let changes = changes(&[(rig.uri(0), vec![edit(0, 5, 0, 6, "y")])]);
    let actions = rig.offered(0, "Rename x", changes);
    rig.apply(&actions[0]).expect("applied");
    assert_eq!(rig.text(0), "😀 y = 1;\n");
}

#[test]
fn a_position_inside_a_character_or_past_the_text_is_refused_with_its_reason() {
    let mut rig = Rig::new(
        &[("u.rs", "😀 x\n"), ("v.rs", "ok\n")],
        ToolingConfig::default(),
    );
    rig.ready("utf-16");
    // Column 1 is in the middle of the emoji's two units
    let inside = changes(&[
        (rig.uri(0), vec![edit(0, 1, 0, 2, "!")]),
        (rig.uri(1), vec![edit(0, 0, 0, 1, "O")]),
    ]);
    let actions = rig.offered(0, "Inside", inside);
    match rig.apply(&actions[0]).expect_err("invalid") {
        ToolingError::Edit(WorkspaceEditError::Invalid { path, reason }) => {
            assert!(path.to_lowercase().contains("u.rs"));
            assert!(!reason.is_empty());
        }
        other => panic!("not invalid: {other:?}"),
    }
    // The other file was fine and still was not changed
    assert_eq!(rig.text(1), "ok\n");

    let beyond = changes(&[(rig.uri(0), vec![edit(40, 0, 40, 1, "!")])]);
    let actions = rig.offered(0, "Beyond", beyond);
    assert!(matches!(
        rig.apply(&actions[0]),
        Err(ToolingError::Edit(WorkspaceEditError::Invalid { .. }))
    ));
    assert_eq!(rig.text(0), "😀 x\n");
}

#[test]
fn overlapping_edits_change_nothing() {
    let mut rig = two_files();
    let changes = changes(&[
        (
            rig.uri(1),
            vec![edit(0, 0, 0, 6, "x"), edit(0, 3, 0, 9, "y")],
        ),
        (rig.uri(0), vec![edit(0, 0, 0, 2, "FN")]),
    ]);
    let actions = rig.offered(0, "Overlap", changes);
    assert!(matches!(
        rig.apply(&actions[0]),
        Err(ToolingError::Edit(WorkspaceEditError::Invalid { .. }))
    ));
    assert_eq!(rig.text(0), A);
    assert_eq!(rig.text(1), B);
}

#[test]
fn workspace_history_restores_selections_and_rejects_divergent_redo() {
    let mut rig = two_files();
    rig.editor(1).document_mut().select_all();
    let before = rig.editor(1).selections();
    let action = rig.offered(0, "Inline", inline_a(&rig)).remove(0);
    rig.apply(&action).unwrap();
    let after = rig.editor(1).selections();
    let edited = rig.text(1);
    rig.history(false).unwrap();
    assert_eq!(rig.text(0), A);
    assert_eq!(rig.text(1), B);
    assert_eq!(rig.editor(1).selections(), before);
    rig.history(true).unwrap();
    assert_eq!(rig.text(0), "");
    assert_eq!(rig.text(1), edited);
    assert_eq!(rig.editor(1).selections(), after);
    rig.history(false).unwrap();
    rig.editor(1).document_mut().insert("mine");
    assert!(rig.history(true).is_err());
    assert_eq!(rig.text(0), A);
    assert_eq!(rig.text(1), "mine");
    rig.editor(1).document_mut().undo();
    assert_eq!(rig.text(1), B);
}

impl Rig {
    fn history(&mut self, redo: bool) -> Result<(), WorkspaceEditError> {
        let language = self.service.language_mut().unwrap();
        let mut editors = UiEditors {
            ui: &mut self.ui,
            widgets: &self.widgets,
        };
        if redo {
            language.redo_workspace(&mut editors)
        } else {
            language.undo_workspace(&mut editors)
        }
    }
}

#[test]
fn a_rename_that_reaches_two_files_is_one_event_with_both() {
    let mut rig = two_files();
    let id = rig.docs[0];
    let at = rig.editor(0).caret_position();
    {
        let mut editors = UiEditors {
            ui: &mut rig.ui,
            widgets: &rig.widgets,
        };
        rig.service
            .language_mut()
            .expect("a language server")
            .rename(id, &mut editors, at, "renamed")
            .expect("a request");
    }
    let request = rig.request_of("textDocument/rename");
    let edits = changes(&[
        (rig.uri(0), vec![edit(0, 3, 0, 4, "renamed")]),
        (rig.uri(1), vec![edit(0, 9, 0, 10, "renamed")]),
    ]);
    rig.answer(request, &format!(r#"{{"changes":{edits}}}"#));
    rig.pump();
    let renamed = rig.events().into_iter().find_map(|event| match event {
        ToolingEvent::Language(LanguageEvent::Renamed { result, .. }) => Some(result),
        _ => None,
    });
    let done = renamed.expect("a rename event").expect("applied");
    assert_eq!(done.documents.len(), 2);
    assert_eq!(rig.text(0), "fn renamed() {}\n");
    assert_eq!(rig.text(1), "fn b() { renamed(); }\n");
    rig.history(false).unwrap();
    assert_eq!((rig.text(0), rig.text(1)), (A.into(), B.into()));
    rig.history(true).unwrap();
    assert_eq!(rig.text(0), "fn renamed() {}\n");
    rig.editor(1).document_mut().insert("// mine");
    let mine = rig.text(1);
    assert!(rig.history(false).is_err());
    assert_eq!(rig.text(0), "fn renamed() {}\n");
    assert_eq!(rig.text(1), mine);
}

#[test]
fn a_rename_for_a_text_that_moved_on_is_a_visible_failure() {
    let mut rig = two_files();
    let id = rig.docs[0];
    let at = rig.editor(0).caret_position();
    {
        let mut editors = UiEditors {
            ui: &mut rig.ui,
            widgets: &rig.widgets,
        };
        rig.service
            .language_mut()
            .expect("a language server")
            .rename(id, &mut editors, at, "renamed")
            .expect("a request");
    }
    let request = rig.request_of("textDocument/rename");
    rig.editor(1).document_mut().insert("x");
    let edits = changes(&[
        (rig.uri(0), vec![edit(0, 3, 0, 4, "renamed")]),
        (rig.uri(1), vec![edit(0, 9, 0, 10, "renamed")]),
    ]);
    rig.answer(request, &format!(r#"{{"changes":{edits}}}"#));
    rig.pump();
    let renamed = rig.events().into_iter().find_map(|event| match event {
        ToolingEvent::Language(LanguageEvent::Renamed { result, .. }) => Some(result),
        _ => None,
    });
    assert!(matches!(
        renamed.expect("a rename event"),
        Err(WorkspaceEditError::Stale { .. })
    ));
    assert_eq!(rig.text(0), A);
}

#[test]
fn a_server_that_asks_for_edits_is_answered_with_what_came_of_them() {
    let mut rig = two_files();
    let ask = |id: i64, changes: String| {
        let text = format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"workspace/applyEdit","params":{{"label":"fix","edit":{{"changes":{changes}}}}}}}"#
        );
        JsonRpcMessage::parse(text.as_bytes()).expect("a request")
    };
    let good = ask(900, changes(&[(rig.uri(0), vec![edit(0, 0, 0, 2, "FN")])]));
    rig.deliver(good);
    rig.pump();
    let edited = rig.events().into_iter().find_map(|event| match event {
        ToolingEvent::Language(LanguageEvent::ServerEdit { result, .. }) => Some(result),
        _ => None,
    });
    assert!(edited.expect("an event").is_ok());
    assert_eq!(rig.text(0), "FN a() {}\n");
    let reply = rig.sent().into_iter().find_map(|message| match message {
        JsonRpcMessage::Response { id, result, .. } if id == JsonRpcId::from(900_i64) => result,
        _ => None,
    });
    assert_eq!(reply.expect("a reply")["applied"], true);

    let bad = ask(901, changes(&[(rig.uri(1), vec![edit(9, 0, 9, 1, "x")])]));
    rig.deliver(bad);
    rig.pump();
    let edited = rig.events().into_iter().find_map(|event| match event {
        ToolingEvent::Language(LanguageEvent::ServerEdit { result, .. }) => Some(result),
        _ => None,
    });
    assert!(edited.expect("an event").is_err());
    assert_eq!(rig.text(1), B);
    let reply = rig.sent().into_iter().find_map(|message| match message {
        JsonRpcMessage::Response { id, result, .. } if id == JsonRpcId::from(901_i64) => result,
        _ => None,
    });
    assert_eq!(reply.expect("a reply")["applied"], false);
}

#[test]
fn unversioned_server_edit_cannot_overwrite_typing_after_receipt() {
    let mut rig = two_files();
    let changes = changes(&[(rig.uri(0), vec![edit(0, 0, 0, 1, "X")])]);
    let request = format!(
        r#"{{"jsonrpc":"2.0","id":903,"method":"workspace/applyEdit","params":{{"edit":{{"changes":{changes}}}}}}}"#
    );
    rig.deliver(JsonRpcMessage::parse(request.as_bytes()).unwrap());
    rig.editor(0).document_mut().insert("mine");
    let mine = rig.text(0);
    rig.pump();
    assert_eq!(rig.text(0), mine);
    let reply = rig
        .sent()
        .into_iter()
        .find_map(|m| match m {
            JsonRpcMessage::Response { id, result, .. } if id == JsonRpcId::from(903_i64) => result,
            _ => None,
        })
        .unwrap();
    assert_eq!(reply["applied"], false);
    assert!(reply["failureReason"].is_string());
}

#[test]
fn server_file_edit_acknowledges_only_after_application_and_rejects_stale_versions() {
    let mut rig = two_files();
    rig.service
        .language_mut()
        .unwrap()
        .grant_memory(std::collections::BTreeMap::from([(
            "/scratch/result".into(),
            None,
        )]))
        .unwrap();
    let current = rig
        .service
        .language()
        .unwrap()
        .backend()
        .document_version(&rig.paths[0])
        .unwrap();
    for (id, version, ok) in [(901_i64, current + 1, false), (902, current, true)] {
        let uri = rig.uri(0);
        let change = edit(0, 0, 0, 1, "y");
        let request = format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"workspace/applyEdit","params":{{"edit":{{"documentChanges":[{{"kind":"create","uri":"file:///scratch/result"}},{{"textDocument":{{"uri":"{uri}","version":{version}}},"edits":[{change}]}}]}}}}}}"#
        );
        rig.deliver(JsonRpcMessage::parse(request.as_bytes()).unwrap());
        assert!(
            !rig.sent()
                .iter()
                .any(|m| matches!(m,JsonRpcMessage::Response{id:i,..} if *i==JsonRpcId::from(id)))
        );
        assert_eq!(rig.text(0), A);
        rig.pump();
        let reply = rig
            .sent()
            .into_iter()
            .find_map(|m| match m {
                JsonRpcMessage::Response { id: i, result, .. } if i == JsonRpcId::from(id) => {
                    result
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(reply["applied"], ok, "{reply}");
        if !ok {
            assert!(
                reply["failureReason"]
                    .as_str()
                    .is_some_and(|why| !why.is_empty())
            );
        }
        assert_eq!(rig.text(0), if ok { "yn a() {}\n" } else { A });
        assert_eq!(
            rig.service
                .language()
                .unwrap()
                .workspace_files()
                .unwrap()
                .contents("/scratch/result"),
            ok.then_some("")
        );
    }
}

#[test]
fn a_cancelled_completion_does_not_open_a_popup_when_it_answers_late() {
    let mut rig = two_files();
    let id = rig.docs[0];
    let ticket = {
        let mut editors = UiEditors {
            ui: &mut rig.ui,
            widgets: &rig.widgets,
        };
        rig.service
            .language_mut()
            .expect("a language server")
            .complete(
                id,
                &mut editors,
                horizon::tooling::CompletionTrigger::Invoked,
            )
            .expect("a request")
    };
    let request = rig.request_of("textDocument/completion");
    assert!(rig.service.language_mut().expect("a server").cancel(ticket));
    rig.answer(
        request,
        r#"{"isIncomplete":false,"items":[{"label":"alpha"}]}"#,
    );
    rig.pump();
    assert!(rig.editor(0).services().completions().is_empty());
}

#[test]
fn a_rejected_navigation_is_an_empty_answer_as_in_csharp_and_changes_nothing() {
    // C# `Definition` asks without `propagateErrors`: a server that rejects it (content modified)
    // answers nothing, so there is no failure to show and no place to go to
    let mut rig = two_files();
    let id = rig.docs[0];
    let at = rig.editor(0).caret_position();
    {
        let mut editors = UiEditors {
            ui: &mut rig.ui,
            widgets: &rig.widgets,
        };
        rig.service
            .language_mut()
            .expect("a language server")
            .navigate(id, &mut editors, at, NavigationKind::Definition)
            .expect("a request");
    }
    let request = rig.request_of("textDocument/definition");
    rig.fail(request, "content modified");
    rig.pump();
    assert!(!rig.events().iter().any(|event| matches!(
        event,
        ToolingEvent::Language(LanguageEvent::RequestFailed { .. })
    )));
    assert_eq!(rig.text(0), A);
}

#[test]
fn a_rejected_prepare_rename_is_a_request_failure_not_a_change() {
    // C# `PrepareRename` asks with `propagateErrors: true`: the caller is told why
    let mut rig = Rig::new(&[("a.rs", A), ("b.rs", B)], ToolingConfig::default());
    rig.ready_with("utf-16", r#"{"prepareProvider":true}"#);
    let id = rig.docs[0];
    let at = rig.editor(0).caret_position();
    {
        let mut editors = UiEditors {
            ui: &mut rig.ui,
            widgets: &rig.widgets,
        };
        rig.service
            .language_mut()
            .expect("a language server")
            .prepare_rename(id, &mut editors, at)
            .expect("a request");
    }
    let request = rig.request_of("textDocument/prepareRename");
    rig.fail(request, "content modified");
    rig.pump();
    assert!(rig.events().iter().any(|event| matches!(
        event,
        ToolingEvent::Language(LanguageEvent::RequestFailed { .. })
    )));
    assert_eq!(rig.text(0), A);
}

#[test]
fn without_a_server_typing_goes_on_and_a_workspace_edit_says_why_not() {
    let mut rig = Rig::new(&[("a.rs", A)], ToolingConfig::default());
    let id = rig.docs[0];
    let mut editors = UiEditors {
        ui: &mut rig.ui,
        widgets: &rig.widgets,
    };
    // Typing with no server is not an error, the editor keeps working
    assert!(rig.service.typed(id, &mut editors, 'a').is_ok());
    let error = rig
        .service
        .apply_workspace_edit(&horizon::tooling::WorkspaceEdit::default(), &mut editors)
        .expect_err("no server");
    assert!(matches!(error, ToolingError::NotEnabled(_)));
    assert!(error.to_string().contains("not enabled"));
}

// -- breakpoints and the debugger ---------------------------------------------------------------------------

#[test]
fn a_breakpoint_is_toggled_in_the_editor_and_reported_back() {
    let mut rig = Rig::new(&[("a.rs", "one\ntwo\nthree\n")], ToolingConfig::default());
    let id = rig.docs[0];
    let mut editors = UiEditors {
        ui: &mut rig.ui,
        widgets: &rig.widgets,
    };
    assert_eq!(
        rig.service.toggle_breakpoint(id, &mut editors, 1).ok(),
        Some(true)
    );
    assert_eq!(
        rig.service.toggle_breakpoint(id, &mut editors, 1).ok(),
        Some(false)
    );
    let unknown = DocumentId(9_999);
    let error = rig.service.toggle_breakpoint(unknown, &mut editors, 0);
    assert!(error.is_err());
}

fn sent_by_adapter(rig: &mut Rig) -> Vec<DapMessage> {
    rig.service
        .debug_mut()
        .and_then(|debug| debug.backend_mut().protocol_client())
        .map(|client| client.drain_outbox())
        .unwrap_or_default()
}

fn adapter_says(rig: &mut Rig, message: DapMessage) {
    rig.service
        .debug_mut()
        .and_then(|debug| debug.backend_mut().protocol_client())
        .expect("a protocol client")
        .receive(message);
}

#[test]
fn a_launch_gives_the_program_its_arguments_as_they_were_typed() {
    let mut rig = Rig::new(&[("a.rs", "one\ntwo\nthree\n")], ToolingConfig::default());
    let id = rig.docs[0];
    rig.service
        .enable_debug(Box::new(ClientDebug::new(DebugClient::new())));
    {
        let mut editors = UiEditors {
            ui: &mut rig.ui,
            widgets: &rig.widgets,
        };
        rig.service
            .toggle_breakpoint(id, &mut editors, 1)
            .expect("a breakpoint");
    }
    let mut launch = LaunchOptions::new("app.dll", temp_folder());
    launch.arguments = split_command_line(r#"a "b c" $HOME `id`"#).expect("arguments");
    {
        let mut editors = UiEditors {
            ui: &mut rig.ui,
            widgets: &rig.widgets,
        };
        rig.service
            .debug_mut()
            .expect("a debugger")
            .launch(launch, &mut editors);
    }
    rig.pump();
    let mut sent = sent_by_adapter(&mut rig);
    let initialize = sent
        .iter()
        .find(|m| m.command.as_deref() == Some("initialize"))
        .expect("the host starts with initialize")
        .seq;
    let said = |text: String| parse_dap_message(text.as_bytes()).expect("a message");
    adapter_says(
        &mut rig,
        said(format!(
            r#"{{"seq":1,"type":"response","request_seq":{initialize},"success":true,"command":"initialize","body":{{"supportsConfigurationDoneRequest":true}}}}"#
        )),
    );
    adapter_says(
        &mut rig,
        said(r#"{"seq":2,"type":"event","event":"initialized"}"#.to_owned()),
    );
    rig.pump();
    sent.extend(sent_by_adapter(&mut rig));

    let launch = sent
        .iter()
        .find(|m| m.command.as_deref() == Some("launch"))
        .expect("the program was launched");
    let arguments = launch.arguments.as_ref().expect("launch arguments");
    assert_eq!(arguments["program"], "app.dll");
    let given: Vec<&str> = arguments["args"]
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|argument| argument.as_str())
        .collect();
    assert_eq!(given, ["a", "b c", "$HOME", "`id`"]);

    let breakpoints = sent
        .iter()
        .find(|m| m.command.as_deref() == Some("setBreakpoints"))
        .expect("the editor's breakpoint was sent");
    let lines = &breakpoints.arguments.as_ref().expect("arguments")["breakpoints"];
    assert_eq!(lines[0]["line"], 2, "line two of the editor, from 1");
}

#[test]
fn what_a_stopped_program_shows_is_read_from_the_adapters_own_answers() {
    use horizon::tooling::{DebugFrame, DebugVariable};
    let frames = vec![
        DebugFrame {
            id: 1,
            name: "main".to_owned(),
            file: Some("src/main.rs".to_owned()),
            line: 11,
            column: 0,
            instruction_pointer_reference: None,
            source: None,
        },
        DebugFrame {
            id: 2,
            name: "<unknown>".to_owned(),
            file: None,
            line: 0,
            column: 0,
            instruction_pointer_reference: None,
            source: None,
        },
    ];
    assert_eq!(
        stack_lines(&frames),
        ["#0 main src/main.rs:12", "#1 <unknown>"]
    );
    let variables = vec![
        DebugVariable {
            name: "list".to_owned(),
            value: "Count = 3".to_owned(),
            type_name: Some("List<int>".to_owned()),
            reference: 7,
            read_only: false,
            evaluate_name: None,
            memory_reference: None,
            indexed_variables: None,
            named_variables: None,
        },
        DebugVariable {
            name: "n".to_owned(),
            value: "4".to_owned(),
            type_name: None,
            reference: 0,
            read_only: false,
            evaluate_name: None,
            memory_reference: None,
            indexed_variables: None,
            named_variables: None,
        },
    ];
    assert_eq!(
        variable_lines(&variables),
        ["+ list = Count = 3 (List<int>)", "  n = 4"]
    );
}

#[test]
fn the_output_of_a_program_is_shown_newest_last_with_errors_marked() {
    use horizon::ui::tooling::OutputLine;
    let lines = vec![
        OutputLine {
            category: "stdout".to_owned(),
            text: "one\ntwo".to_owned(),
        },
        OutputLine {
            category: "stderr".to_owned(),
            text: "boom".to_owned(),
        },
    ];
    assert_eq!(output_lines(lines.iter(), 10), ["one", "two", "! boom"]);
    assert_eq!(output_lines(lines.iter(), 2), ["two", "! boom"]);
}

#[test]
fn the_log_keeps_only_the_newest_and_the_lifecycle_reads_plainly() {
    let mut log = Log::new(3);
    for n in 0..5 {
        log.push(format!("line {n}"));
    }
    assert_eq!(log.len(), 3);
    assert_eq!(log.text(10), "line 2\nline 3\nline 4");
    assert_eq!(log.text(1), "line 4");

    assert_eq!(Lifecycle::Off.label("server"), "server: off");
    assert!(!Lifecycle::Off.is_running());
    assert!(Lifecycle::Starting("x".into()).is_running());
    assert!(Lifecycle::Ready("x".into()).is_running());
    assert!(!Lifecycle::Failed("gone".into()).is_running());
    assert_eq!(
        Lifecycle::Failed("exit 1".into()).label("debugger"),
        "debugger: failed (exit 1)"
    );
}

// -- pure text: what is said of a file, of Escape and of the stop -------------------------------------------------

#[test]
fn the_file_status_puts_the_editors_version_next_to_the_servers() {
    let plain = FileStatus {
        path: "a.rs",
        text_version: 4,
        server: None,
        waiting: 0,
        executing: None,
    };
    assert_eq!(file_status(&plain), "a.rs (text 4)");
    let told = FileStatus {
        server: Some(ServerView {
            name: "rust-analyzer",
            synced: Some(3),
        }),
        waiting: 2,
        executing: Some(11),
        ..plain
    };
    assert_eq!(
        file_status(&told),
        "a.rs (text 4, rust-analyzer v3, 2 waiting, stopped here, line 12)"
    );
    let early = FileStatus {
        path: "a.rs",
        text_version: 1,
        server: Some(ServerView {
            name: "rust-analyzer",
            synced: None,
        }),
        waiting: 0,
        executing: None,
    };
    assert_eq!(
        file_status(&early),
        "a.rs (text 1, rust-analyzer not told yet)"
    );
}

#[test]
fn what_escape_cancelled_is_counted_by_who_had_it() {
    assert_eq!(Cancelled::default().total(), 0);
    assert_eq!(Cancelled::default().text(), "nothing waiting to cancel");
    let one = Cancelled {
        servers: vec![("base".to_owned(), 1), ("toml".to_owned(), 0)],
        debugger: 0,
    };
    assert_eq!(one.text(), "cancelled 1 request(s)");
    let several = Cancelled {
        servers: vec![("base".to_owned(), 2), ("toml".to_owned(), 1)],
        debugger: 1,
    };
    assert_eq!(several.total(), 4);
    assert_eq!(
        several.text(),
        "cancelled 4 request(s): base 2, toml 1, debugger 1"
    );
}

#[test]
fn a_launch_with_nothing_connected_says_so_and_does_not_imply_a_server() {
    let said = LaunchError::NoTransport("the language server x".to_owned()).to_string();
    assert!(said.contains("nothing is connected") && said.contains("the language server x"));
    assert!(said.contains("no link"));
}

// -- links, servers and the debug session of a whole editor --------------------------------------------------

/// The other end of a link the host gave: what the editor sent, and what the test has it receive.
struct Wire<M> {
    sent: Rc<RefCell<Vec<M>>>,
    arrived: Rc<RefCell<VecDeque<M>>>,
    closed: Rc<Cell<bool>>,
}

impl<M> Clone for Wire<M> {
    fn clone(&self) -> Self {
        Self {
            sent: Rc::clone(&self.sent),
            arrived: Rc::clone(&self.arrived),
            closed: Rc::clone(&self.closed),
        }
    }
}

impl<M> Wire<M> {
    fn new() -> Self {
        Self {
            sent: Rc::new(RefCell::new(Vec::new())),
            arrived: Rc::new(RefCell::new(VecDeque::new())),
            closed: Rc::new(Cell::new(false)),
        }
    }

    fn take_sent(&self) -> Vec<M> {
        std::mem::take(&mut *self.sent.borrow_mut())
    }

    fn tell(&self, message: M) {
        self.arrived.borrow_mut().push_back(message);
    }

    fn close(&self) {
        self.closed.set(true);
    }
}

impl<M> MessageLink<M> for Wire<M> {
    fn send(&mut self, message: M) -> bool {
        if self.closed.get() {
            return false;
        }
        self.sent.borrow_mut().push(message);
        true
    }

    fn receive(&mut self) -> Option<M> {
        self.arrived.borrow_mut().pop_front()
    }

    fn is_closed(&self) -> bool {
        self.closed.get()
    }
}

fn launch_for(name: &str, extensions: &str) -> ServerLaunch {
    ServerLaunch {
        name: name.to_owned(),
        // A server reached over a link has no command line
        command_line: String::new(),
        language_id: "rust".to_owned(),
        extensions: extensions.to_owned(),
        root: temp_folder(),
    }
}

fn adapter_launch() -> AdapterLaunch {
    AdapterLaunch {
        command_line: String::new(),
        kind: "coreclr".to_owned(),
        program: "app.dll".to_owned(),
        program_arguments: String::new(),
        working_directory: temp_folder(),
        attach_process: String::new(),
    }
}

fn method_of(message: &JsonRpcMessage) -> Option<&str> {
    match message {
        JsonRpcMessage::Request { method, .. } | JsonRpcMessage::Notification { method, .. } => {
            Some(method)
        }
        _ => None,
    }
}

fn json_path(path: &str) -> String {
    path.replace('\\', "\\\\")
}

const CAPABILITIES: &str = r#"{"capabilities":{"positionEncoding":"utf-16",
    "textDocumentSync":{"openClose":true,"change":2},
    "codeActionProvider":true,"renameProvider":true,
    "completionProvider":{"triggerCharacters":["."]},
    "hoverProvider":true,"definitionProvider":true,"referencesProvider":true}}"#;

/// The editors of the example as the workflow module drives them: the tooling service over real
/// editors, the servers and the debugger the user started, and every server and adapter reached over
/// a link of the test's, which is the other end of the conversation.
struct Desk {
    rig: Rig,
    servers: Servers,
    debugger: Debugger,
    transports: Transports,
    wires: HashMap<String, Wire<JsonRpcMessage>>,
    seen: HashMap<String, Vec<JsonRpcMessage>>,
    adapter: Option<Wire<DapMessage>>,
    adapter_seen: Vec<DapMessage>,
    heard: Vec<(Option<String>, LanguageEvent)>,
    debug_events: Vec<DebugUiEvent>,
}

impl Desk {
    fn new(files: &[(&str, &str)]) -> Self {
        // The stop is read from the view, no scopes are asked for on their own
        let config = ToolingConfig {
            inspect_on_stop: false,
            ..ToolingConfig::default()
        };
        Self {
            rig: Rig::new(files, config),
            servers: Servers::default(),
            debugger: Debugger::new(adapter_launch()),
            transports: Transports::new(Links::default()).with_path(None),
            wires: HashMap::new(),
            seen: HashMap::new(),
            adapter: None,
            adapter_seen: Vec::new(),
            heard: Vec::new(),
            debug_events: Vec::new(),
        }
    }

    /// What the user's Start does, over whatever links are offered.
    fn try_start(&mut self, launch: ServerLaunch) -> Result<Started, LaunchError> {
        let mut editors = UiEditors {
            ui: &mut self.rig.ui,
            widgets: &self.rig.widgets,
        };
        self.servers.start(
            &mut self.rig.service,
            &mut self.transports,
            launch,
            &mut editors,
        )
    }

    /// The host gives a link for a server and the user starts it.
    fn connect(&mut self, name: &str, extensions: &str) -> Result<Started, LaunchError> {
        let wire = Wire::new();
        self.transports
            .links_mut()
            .offer_language(name, Box::new(wire.clone()));
        let started = self.try_start(launch_for(name, extensions))?;
        self.wires.insert(name.to_owned(), wire);
        self.seen.remove(name);
        Ok(started)
    }

    /// One frame of the example: pump the service, then take what it says.
    fn tick(&mut self) {
        self.rig.pump();
        while let Some(event) = self.rig.service.take_event() {
            match event {
                ToolingEvent::Language(event) => {
                    self.servers.heard(None, &event);
                    self.heard.push((None, event));
                }
                ToolingEvent::Debug(event) => {
                    match &event {
                        DebugUiEvent::State(state) => {
                            self.debugger.state_changed(&self.rig.service, *state);
                        }
                        DebugUiEvent::Ended { .. } => self.debugger.ended(),
                        _ => {}
                    }
                    self.debug_events.push(event);
                }
            }
        }
        while let Some((name, event)) = self.rig.service.take_routed_event() {
            self.servers.heard(Some(&name), &event);
            self.heard.push((Some(name), event));
        }
    }

    fn collect(&mut self, name: &str) {
        let sent = self.wires[name].take_sent();
        self.seen.entry(name.to_owned()).or_default().extend(sent);
    }

    /// The request of a method a server was sent, taken so the next one is the next one.
    fn request(&mut self, name: &str, method: &str) -> JsonRpcId {
        self.tick();
        self.collect(name);
        let seen = self.seen.get_mut(name).expect("a server of that name");
        let at = seen
            .iter()
            .position(
                |m| matches!(m, JsonRpcMessage::Request { method: sent, .. } if sent == method),
            )
            .unwrap_or_else(|| panic!("{name} was sent no {method}"));
        match seen.remove(at) {
            JsonRpcMessage::Request { id, .. } => id,
            _ => unreachable!("a request was found"),
        }
    }

    /// Whether a server was sent a request or a notification of a method (since it was connected).
    fn was_sent(&mut self, name: &str, method: &str) -> bool {
        self.tick();
        self.collect(name);
        self.seen[name]
            .iter()
            .any(|message| method_of(message) == Some(method))
    }

    /// What the messages of a method said to a server, as text.
    fn told(&mut self, name: &str, method: &str) -> String {
        self.tick();
        self.collect(name);
        self.seen[name]
            .iter()
            .filter(|message| method_of(message) == Some(method))
            .map(|message| format!("{message:?}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn answer(&mut self, name: &str, id: JsonRpcId, result: &str) {
        let text = format!(
            r#"{{"jsonrpc":"2.0","id":{},"result":{result}}}"#,
            rpc_id(&id)
        );
        self.wires[name].tell(JsonRpcMessage::parse(text.as_bytes()).expect("a response"));
    }

    /// The server answers initialize and the documents are opened in it.
    fn ready(&mut self, name: &str) {
        let initialize = self.request(name, "initialize");
        self.answer(name, initialize, CAPABILITIES);
        // The answer reaches the client on one frame and the service sees it on the next
        for _ in 0..3 {
            self.tick();
        }
        assert_eq!(
            self.servers.get(name).map(|entry| entry.state.clone()),
            Some(Lifecycle::Ready(name.to_owned())),
            "{name} is ready"
        );
    }

    fn uri_of(&self, name: &str) -> String {
        file_uri(&Rig::path(name))
    }

    fn actions_heard(&self, from: Option<&str>) -> Vec<ToolingCodeAction> {
        self.heard
            .iter()
            .filter(|(route, _)| route.as_deref() == from)
            .filter_map(|(_, event)| match event {
                LanguageEvent::CodeActions { actions, .. } => Some(actions.clone()),
                _ => None,
            })
            .next_back()
            .unwrap_or_default()
    }

    // -- the debug adapter's end of the link --

    fn adapter_start(&mut self, launch: AdapterLaunch) -> Result<DebugStarted, LaunchError> {
        let wire = Wire::new();
        self.transports
            .links_mut()
            .offer_debug(Box::new(wire.clone()));
        let mut editors = UiEditors {
            ui: &mut self.rig.ui,
            widgets: &self.rig.widgets,
        };
        let started = self.debugger.start(
            &mut self.rig.service,
            &mut self.transports,
            launch,
            &mut editors,
        )?;
        self.adapter = Some(wire);
        self.adapter_seen.clear();
        Ok(started)
    }

    /// What the host sent the adapter since the last time, kept in `adapter_seen` too.
    fn adapter_pull(&mut self) -> Vec<DapMessage> {
        let sent = self.adapter.as_ref().expect("an adapter").take_sent();
        self.adapter_seen.extend(sent.iter().cloned());
        sent
    }

    fn adapter_says(&self, text: String) {
        let message = parse_dap_message(text.as_bytes()).expect("a message");
        self.adapter.as_ref().expect("an adapter").tell(message);
    }

    fn adapter_reply(&self, request: &DapMessage, body: &str) {
        self.adapter_says(format!(
            r#"{{"seq":{},"type":"response","request_seq":{},"success":true,"command":"{}","body":{body}}}"#,
            1000 + request.seq,
            request.seq,
            request.command.as_deref().expect("a request has a command"),
        ));
    }

    fn adapter_event(&self, event: &str, body: Option<&str>) {
        let body = body.map_or(String::new(), |body| format!(r#","body":{body}"#));
        self.adapter_says(format!(
            r#"{{"seq":500,"type":"event","event":"{event}"{body}}}"#
        ));
    }

    /// The adapter answers initialize, says it is initialized and takes everything that follows.
    fn adapter_handshake(&mut self) {
        self.tick();
        self.adapter_pull();
        let initialize = self
            .adapter_seen
            .iter()
            .find(|m| m.command.as_deref() == Some("initialize"))
            .expect("the host starts with initialize")
            .clone();
        self.adapter_reply(&initialize, r#"{"supportsConfigurationDoneRequest":true}"#);
        self.adapter_event("initialized", None);
        for _ in 0..4 {
            self.tick();
            for request in self.adapter_pull() {
                if request.kind == "request" {
                    self.adapter_reply(&request, "{}");
                }
            }
        }
        self.tick();
    }

    /// The program stops at a line of a file (from 0, as the editor counts).
    fn stop_at(&mut self, path: &str, line: u32) {
        self.adapter_event("stopped", Some(r#"{"reason":"step","threadId":1}"#));
        self.tick();
        let sent = self.adapter_pull();
        let stack = sent
            .iter()
            .find(|m| m.command.as_deref() == Some("stackTrace"))
            .expect("the host asked for the stack")
            .clone();
        self.adapter_reply(
            &stack,
            &format!(
                r#"{{"stackFrames":[{{"id":7,"name":"main","line":{},"column":1,"source":{{"path":"{}"}}}}],"totalFrames":1}}"#,
                line + 1,
                json_path(path)
            ),
        );
        self.tick();
    }

    fn status(&mut self, index: usize) -> String {
        let id = self.rig.docs[index];
        let version = self.rig.editor(index).document().version();
        let executing = self
            .rig
            .service
            .debug()
            .and_then(|debug| debug.executing_line(id));
        self.servers
            .file_status(&self.rig.service, id, version, executing)
            .expect("a followed document")
    }
}

#[test]
fn a_server_is_connected_over_the_link_the_host_gave_and_never_without_one() {
    let mut desk = Desk::new(&[("a.rs", A)]);
    // Start with nothing connected and no program: nothing starts and nothing is left behind
    assert_eq!(
        desk.try_start(launch_for("base", "")).unwrap_err(),
        LaunchError::EmptyCommand
    );
    assert!(desk.servers.entries().is_empty());
    assert!(desk.rig.service.language().is_none());
    assert_eq!(desk.servers.label(&desk.rig.service), "server: off");

    // A link offered for another name is not this server's
    desk.transports
        .links_mut()
        .offer_language("other", Box::new(Wire::<JsonRpcMessage>::new()));
    assert!(desk.try_start(launch_for("base", "")).is_err());
    assert!(desk.transports.links().has_language("other"));

    let started = desk.connect("base", "").expect("connected");
    assert_eq!(
        started,
        Started {
            name: "base".to_owned(),
            extensions: Vec::new(),
            restarted: false
        }
    );
    assert_eq!(
        started.text(),
        "starting base for the files no other server takes"
    );
    assert!(
        !desk.transports.links().has_language("base"),
        "the link is used once"
    );
    assert!(desk.rig.service.language().is_some());
    assert_eq!(
        desk.servers.label(&desk.rig.service),
        "server base: starting"
    );
    desk.ready("base");
    assert_eq!(desk.servers.label(&desk.rig.service), "server base: ready");
}

#[test]
fn a_launch_that_fails_changes_nothing_and_keeps_the_link() {
    let mut desk = Desk::new(&[("a.rs", A)]);
    desk.connect("base", "").expect("connected");
    desk.ready("base");

    desk.transports
        .links_mut()
        .offer_language("toml", Box::new(Wire::<JsonRpcMessage>::new()));
    let error = desk.try_start(launch_for("toml", "toml")).unwrap_err();
    assert_eq!(error, LaunchError::BadExtension("toml".to_owned()));
    assert!(desk.transports.links().has_language("toml"));
    assert_eq!(desk.servers.entries().len(), 1);
    assert_eq!(
        desk.servers.get("base").map(|e| e.state.short()),
        Some("ready".to_owned())
    );
    assert!(desk.rig.service.language().is_some());
    assert!(desk.rig.service.routed_servers().is_empty());

    let nameless = launch_for(" ", "");
    assert_eq!(
        desk.try_start(nameless).unwrap_err(),
        LaunchError::Missing("name")
    );
}

#[test]
fn a_server_with_extensions_takes_only_those_files_and_the_default_keeps_the_rest() {
    let mut desk = Desk::new(&[
        ("a.rs", A),
        ("c.toml", "a = 1\n"),
        ("d.md", "# d\n"),
        ("e.toml", "b = 2\n"),
    ]);
    desk.connect("base", "").expect("connected");
    let started = desk.connect("toml-ls", ".TOML").expect("connected");
    assert_eq!(started.extensions, [".toml"], "extensions are lower case");
    assert_eq!(started.text(), "starting toml-ls for .toml");
    desk.ready("base");
    desk.ready("toml-ls");

    let toml_path = Rig::path("c.toml");
    let rust_path = Rig::path("a.rs");
    assert_eq!(desk.rig.service.server_of(&toml_path), Some("toml-ls"));
    assert_eq!(desk.rig.service.server_of(&rust_path), None);
    assert_eq!(
        desk.servers.server_for(&desk.rig.service, &toml_path),
        Some("toml-ls".to_owned())
    );
    assert_eq!(
        desk.servers.server_for(&desk.rig.service, &rust_path),
        Some("base".to_owned())
    );
    assert_eq!(
        route_of(&desk.rig.service, desk.rig.docs[1]),
        Some("toml-ls".to_owned())
    );
    assert_eq!(route_of(&desk.rig.service, desk.rig.docs[0]), None);

    // Each server was told of its own files and of no other
    let routed = desk.told("toml-ls", "textDocument/didOpen");
    assert!(routed.contains(&desk.uri_of("c.toml")) && routed.contains(&desk.uri_of("e.toml")));
    assert!(!routed.contains(&desk.uri_of("a.rs")) && !routed.contains(&desk.uri_of("d.md")));
    let default = desk.told("base", "textDocument/didOpen");
    assert!(default.contains(&desk.uri_of("a.rs")) && default.contains(&desk.uri_of("d.md")));
    assert!(!default.contains(&desk.uri_of("c.toml")) && !default.contains(&desk.uri_of("e.toml")));

    // Both are said in the status bar, by name
    let label = desk.servers.label(&desk.rig.service);
    assert_eq!(label, "server base: ready | server toml-ls: ready");
    // What each says of a file carries its server's name and what it was last told
    assert!(desk.status(1).contains("toml-ls v"), "{}", desk.status(1));
    assert!(desk.status(0).contains("base v"), "{}", desk.status(0));
    assert!(desk.status(2).contains("base v"));
}

#[test]
fn what_a_routed_server_says_comes_by_its_name_and_its_actions_are_made_by_it() {
    let mut desk = Desk::new(&[("a.rs", A), ("c.toml", "a = 1\n"), ("e.toml", "b = 2\n")]);
    desk.connect("base", "").expect("connected");
    desk.connect("toml-ls", ".toml").expect("connected");
    desk.ready("base");
    desk.ready("toml-ls");
    assert!(desk.heard.iter().any(|(route, event)| {
        route.as_deref() == Some("toml-ls") && matches!(event, LanguageEvent::Ready)
    }));
    assert!(
        desk.heard
            .iter()
            .any(|(route, event)| { route.is_none() && matches!(event, LanguageEvent::Ready) })
    );

    // Code actions asked of a toml file go to the toml server and to no other
    let c = desk.rig.docs[1];
    {
        let mut editors = UiEditors {
            ui: &mut desk.rig.ui,
            widgets: &desk.rig.widgets,
        };
        language_of(&mut desk.rig.service, c)
            .expect("a server for the file")
            .code_actions(c, &mut editors, None)
            .expect("a request");
    }
    let request = desk.request("toml-ls", "textDocument/codeAction");
    let both = changes(&[
        (desk.rig.uri(1), vec![edit(0, 0, 0, 1, "x")]),
        (desk.rig.uri(2), vec![edit(0, 0, 0, 1, "y")]),
    ]);
    desk.answer(
        "toml-ls",
        request,
        &code_action_results("Rename both", &both),
    );
    desk.tick();
    assert!(!desk.was_sent("base", "textDocument/codeAction"));

    // The actions came from the routed server, and only it can make them
    assert!(desk.actions_heard(None).is_empty());
    let actions = desk.actions_heard(Some("toml-ls"));
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].files.len(), 2);
    assert!(actions[0].is_local());
    let route = Some("toml-ls".to_owned());
    let done = {
        let mut editors = UiEditors {
            ui: &mut desk.rig.ui,
            widgets: &desk.rig.widgets,
        };
        language_on(&mut desk.rig.service, &route)
            .expect("the routed server")
            .apply_code_action(&actions[0], &mut editors)
            .expect("applied")
    };
    assert_eq!(done.documents.len(), 2);
    assert_eq!(desk.rig.text(1), "x = 1\n");
    assert_eq!(desk.rig.text(2), "y = 2\n");
    // The default server never saw them
    assert_eq!(desk.rig.text(0), A);
}

#[test]
fn stopping_a_routed_server_hands_its_files_to_the_default_and_keeps_its_launch() {
    let mut desk = Desk::new(&[("a.rs", A), ("c.toml", "a = 1\n")]);
    desk.connect("base", "").expect("connected");
    desk.connect("toml-ls", ".toml").expect("connected");
    desk.ready("base");
    desk.ready("toml-ls");
    assert!(
        !desk
            .told("base", "textDocument/didOpen")
            .contains(&desk.uri_of("c.toml"))
    );

    assert!(desk.servers.stop(&mut desk.rig.service, "toml-ls"));
    assert!(
        !desk.servers.stop(&mut desk.rig.service, "toml-ls"),
        "it was not running"
    );
    assert_eq!(
        desk.servers.get("toml-ls").map(|entry| entry.state.clone()),
        Some(Lifecycle::Off)
    );
    assert_eq!(desk.rig.service.server_of(&Rig::path("c.toml")), None);
    // What it was launched with stays, to start it again
    assert_eq!(
        desk.servers
            .get("toml-ls")
            .map(|entry| entry.launch.extensions.clone()),
        Some(".toml".to_owned())
    );
    // The default server has the file now
    assert!(
        desk.told("base", "textDocument/didOpen")
            .contains(&desk.uri_of("c.toml"))
    );

    // Started again, by the user, the file goes back
    desk.connect("toml-ls", ".toml").expect("connected");
    assert_eq!(
        desk.rig.service.server_of(&Rig::path("c.toml")),
        Some("toml-ls")
    );
}

#[test]
fn restarting_a_server_reconnects_it_and_opens_the_documents_again() {
    let mut desk = Desk::new(&[("a.rs", A), ("b.rs", B)]);
    desk.connect("base", "").expect("connected");
    desk.ready("base");
    assert!(
        desk.told("base", "textDocument/didOpen")
            .contains(&desk.uri_of("b.rs"))
    );

    // The same name and the same files: the session is replaced, not a second server
    let restarted = desk.connect("base", "").expect("connected");
    assert!(restarted.restarted);
    assert!(restarted.text().starts_with("restarting base"));
    assert_eq!(desk.servers.entries().len(), 1);
    assert_eq!(
        desk.servers.get("base").map(|e| e.state.clone()),
        Some(Lifecycle::Starting("base".to_owned()))
    );
    // The new link starts with initialize and the documents are opened in it once it is ready
    desk.ready("base");
    let reopened = desk.told("base", "textDocument/didOpen");
    assert!(reopened.contains(&desk.uri_of("a.rs")) && reopened.contains(&desk.uri_of("b.rs")));

    // Other files for the same name is another registration: it replaces the first
    let moved = desk.connect("base", ".rs").expect("connected");
    assert!(!moved.restarted);
    assert_eq!(desk.rig.service.server_of(&Rig::path("a.rs")), Some("base"));
    assert!(
        desk.rig.service.language().is_none(),
        "the default one went with the old registration"
    );
}

#[test]
fn a_server_whose_link_closed_stays_failed_until_the_user_starts_it_again() {
    let mut desk = Desk::new(&[("a.rs", A)]);
    desk.connect("base", "").expect("connected");
    desk.ready("base");

    desk.wires["base"].close();
    for _ in 0..3 {
        desk.tick();
    }
    assert!(matches!(
        desk.servers.get("base").map(|entry| entry.state.clone()),
        Some(Lifecycle::Failed(_))
    ));
    assert!(
        desk.heard
            .iter()
            .any(|(_, event)| matches!(event, LanguageEvent::Stopped(_)))
    );

    // Nothing reconnects by itself, however many frames pass
    for _ in 0..5 {
        desk.tick();
    }
    assert!(!desk.transports.links().has_language("base"));
    assert!(matches!(
        desk.servers.get("base").map(|entry| entry.state.clone()),
        Some(Lifecycle::Failed(_))
    ));

    // The user's start does
    let again = desk.connect("base", "").expect("connected");
    assert!(again.restarted);
    desk.ready("base");
}

// -- Escape ----------------------------------------------------------------------------------------------------------

#[test]
fn escape_cancels_what_every_server_is_waiting_on_and_a_late_answer_changes_nothing() {
    let mut desk = Desk::new(&[("a.rs", A), ("c.toml", "a = 1\n")]);
    desk.connect("base", "").expect("connected");
    desk.connect("toml-ls", ".toml").expect("connected");
    desk.ready("base");
    desk.ready("toml-ls");

    // One request of each server is waiting
    let a = desk.rig.docs[0];
    let c = desk.rig.docs[1];
    let place = desk.rig.editor(1).caret_position();
    {
        let mut editors = UiEditors {
            ui: &mut desk.rig.ui,
            widgets: &desk.rig.widgets,
        };
        language_of(&mut desk.rig.service, a)
            .expect("the default server")
            .complete(
                a,
                &mut editors,
                horizon::tooling::CompletionTrigger::Invoked,
            )
            .expect("a request");
        language_of(&mut desk.rig.service, c)
            .expect("the toml server")
            .navigate(c, &mut editors, place, NavigationKind::Definition)
            .expect("a request");
    }
    let completion = desk.request("base", "textDocument/completion");
    let definition = desk.request("toml-ls", "textDocument/definition");
    assert_eq!(
        desk.servers.label(&desk.rig.service),
        "server base: ready (1 waiting) | server toml-ls: ready (1 waiting)"
    );
    assert!(desk.status(0).contains("1 waiting"));
    assert!(desk.status(1).contains("1 waiting"));

    let cancelled = cancel_everything(&mut desk.rig.service, &desk.servers);
    assert_eq!(
        cancelled,
        Cancelled {
            servers: vec![("base".to_owned(), 1), ("toml-ls".to_owned(), 1)],
            debugger: 0
        }
    );
    assert_eq!(cancelled.total(), 2);
    assert_eq!(
        cancelled.text(),
        "cancelled 2 request(s): base 1, toml-ls 1"
    );
    assert_eq!(
        desk.servers.label(&desk.rig.service),
        "server base: ready | server toml-ls: ready"
    );

    // The servers answer anyway: nothing opens and nothing moves
    desk.answer(
        "base",
        completion,
        r#"{"isIncomplete":false,"items":[{"label":"alpha"}]}"#,
    );
    let found = format!(
        r#"{{"uri":"{}","range":{{"start":{{"line":0,"character":0}},"end":{{"line":0,"character":1}}}}}}"#,
        desk.rig.uri(1)
    );
    desk.answer("toml-ls", definition, &found);
    desk.tick();
    desk.tick();
    assert!(desk.rig.editor(0).services().completions().is_empty());
    assert!(
        !desk
            .heard
            .iter()
            .any(|(_, event)| matches!(event, LanguageEvent::Places { .. }))
    );
    // A second Escape has nothing to cancel
    let again = cancel_everything(&mut desk.rig.service, &desk.servers);
    assert_eq!(again.total(), 0);
    assert_eq!(again.text(), "nothing waiting to cancel");
}

#[test]
fn escape_cancels_the_debuggers_requests_with_the_servers() {
    let mut desk = Desk::new(&[("a.rs", "one\ntwo\nthree\n")]);
    desk.adapter_start(adapter_launch()).expect("started");
    desk.adapter_handshake();
    let path = desk.rig.paths[0].clone();
    desk.stop_at(&path, 1);

    let ticket = desk
        .rig
        .service
        .debug_mut()
        .expect("a session")
        .variables(42, false)
        .expect("a request");
    assert!(
        desk.rig
            .service
            .debug()
            .expect("a session")
            .is_pending(ticket)
    );
    let cancelled = cancel_everything(&mut desk.rig.service, &desk.servers);
    assert_eq!(cancelled.debugger, 1);
    assert_eq!(cancelled.text(), "cancelled 1 request(s)");
    assert_eq!(
        desk.rig.service.debug().expect("a session").pending_count(),
        0
    );
}

// -- the debug session: where it is stopped, starting again ---------------------------------------------------------

#[test]
fn a_launch_over_a_link_has_the_program_its_arguments_and_the_editors_breakpoints() {
    let mut desk = Desk::new(&[("a.rs", "one\ntwo\nthree\n")]);
    let id = desk.rig.docs[0];
    {
        let mut editors = UiEditors {
            ui: &mut desk.rig.ui,
            widgets: &desk.rig.widgets,
        };
        desk.rig
            .service
            .toggle_breakpoint(id, &mut editors, 1)
            .expect("a breakpoint");
    }
    let mut launch = adapter_launch();
    launch.program_arguments = r#"a "b c" $HOME"#.to_owned();
    let started = desk.adapter_start(launch).expect("started");
    assert_eq!(
        started,
        DebugStarted {
            kind: "coreclr".to_owned(),
            attached: false,
            restarted: false
        }
    );
    assert_eq!(
        desk.debugger.state,
        Lifecycle::Starting("coreclr".to_owned())
    );
    desk.adapter_handshake();

    let launch = desk
        .adapter_seen
        .iter()
        .find(|m| m.command.as_deref() == Some("launch"))
        .expect("the program was launched");
    let arguments = launch.arguments.as_ref().expect("launch arguments");
    assert_eq!(arguments["program"], "app.dll");
    let given: Vec<&str> = arguments["args"]
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|argument| argument.as_str())
        .collect();
    assert_eq!(given, ["a", "b c", "$HOME"]);
    let breakpoints = desk
        .adapter_seen
        .iter()
        .find(|m| m.command.as_deref() == Some("setBreakpoints"))
        .expect("the editor's breakpoint was sent");
    assert_eq!(
        breakpoints.arguments.as_ref().expect("arguments")["breakpoints"][0]["line"],
        2
    );
}

#[test]
fn the_executing_line_follows_the_stop_the_continue_and_a_new_start() {
    let mut desk = Desk::new(&[("a.rs", "one\ntwo\nthree\n"), ("b.rs", "x\ny\n")]);
    let first = desk.rig.docs[0];
    let second = desk.rig.docs[1];
    desk.adapter_start(adapter_launch()).expect("started");
    desk.adapter_handshake();
    assert!(
        desk.rig
            .service
            .debug()
            .expect("a session")
            .executing()
            .is_none()
    );
    assert!(!desk.status(0).contains("stopped here"));

    // Stopped at the second line of the first file
    let path = desk.rig.paths[0].clone();
    desk.stop_at(&path, 1);
    let debug = desk.rig.service.debug().expect("a session");
    let at = debug.executing().expect("stopped");
    assert_eq!(at.document, Some(first));
    assert_eq!(at.line, 1);
    assert_eq!(debug.executing_line(first), Some(1));
    assert_eq!(debug.executing_line(second), None);
    assert_eq!(executing_text(&at), format!("stopped at {path}:2"));
    assert!(
        desk.status(0).contains("stopped here, line 2"),
        "{}",
        desk.status(0)
    );
    assert!(!desk.status(1).contains("stopped here"));
    assert!(
        desk.debug_events
            .iter()
            .any(|event| matches!(event, DebugUiEvent::Stopped))
    );
    // The caret was put on the line
    assert_eq!(desk.rig.editor(0).caret_position().line, 1);

    // Continued: no line is the executing one any more
    desk.rig
        .service
        .debug_mut()
        .expect("a session")
        .command(DebugCommand::Continue);
    desk.tick();
    for request in desk.adapter_pull() {
        if request.command.as_deref() == Some("continue") {
            desk.adapter_reply(&request, r#"{"allThreadsContinued":true}"#);
        }
    }
    desk.adapter_event(
        "continued",
        Some(r#"{"threadId":1,"allThreadsContinued":true}"#),
    );
    desk.tick();
    desk.tick();
    assert!(
        desk.rig
            .service
            .debug()
            .expect("a session")
            .executing()
            .is_none()
    );
    assert!(!desk.status(0).contains("stopped here"));
    assert!(
        desk.debug_events
            .iter()
            .any(|event| matches!(event, DebugUiEvent::Continued))
    );

    // Stopped in the other file, then started again over the session: the stop is gone at once
    let other = desk.rig.paths[1].clone();
    desk.stop_at(&other, 0);
    assert_eq!(
        desk.rig
            .service
            .debug()
            .expect("a session")
            .executing_line(second),
        Some(0)
    );
    let started = desk.adapter_start(adapter_launch()).expect("started");
    assert!(started.restarted, "the session that existed was replaced");
    assert!(
        desk.rig
            .service
            .debug()
            .expect("a session")
            .executing()
            .is_none()
    );
    assert!(!desk.status(1).contains("stopped here"));
}

#[test]
fn a_stop_in_a_file_that_is_not_open_says_so_and_marks_no_editor() {
    let mut desk = Desk::new(&[("a.rs", "one\ntwo\n")]);
    desk.adapter_start(adapter_launch()).expect("started");
    desk.adapter_handshake();
    let elsewhere = Rig::path("not-open.rs");
    desk.stop_at(&elsewhere, 4);
    let debug = desk.rig.service.debug().expect("a session");
    let at = debug.executing().expect("stopped");
    assert_eq!(at.document, None);
    assert_eq!(at.line, 4);
    assert_eq!(
        executing_text(&at),
        format!("stopped at {elsewhere}:5, which is not open here")
    );
    assert_eq!(debug.executing_line(desk.rig.docs[0]), None);
    assert!(!desk.status(0).contains("stopped here"));
}

#[test]
fn an_ended_session_is_kept_and_started_again_only_when_asked() {
    let mut desk = Desk::new(&[("a.rs", "one\ntwo\n")]);
    desk.adapter_start(adapter_launch()).expect("started");
    desk.adapter_handshake();

    desk.adapter_event("exited", Some(r#"{"exitCode":3}"#));
    desk.tick();
    desk.tick();
    assert!(
        desk.debug_events
            .iter()
            .any(|event| matches!(event, DebugUiEvent::Ended { exit_code: 3, .. }))
    );
    // The session stays, with what it showed, and nothing starts another
    let debug = desk.rig.service.debug().expect("the session is kept");
    assert!(debug.has_ended());
    assert!(!debug.is_active());
    assert_eq!(desk.debugger.state, Lifecycle::Off);
    for _ in 0..5 {
        desk.tick();
    }
    assert!(!desk.transports.links().has_debug());
    assert!(
        desk.adapter_pull()
            .iter()
            .all(|m| m.command.as_deref() != Some("initialize"))
    );

    // The user starts it again: a new adapter replaces the one that ended
    let again = desk.adapter_start(adapter_launch()).expect("started");
    assert!(again.restarted);
    desk.tick();
    assert!(
        desk.adapter_pull()
            .iter()
            .any(|m| m.command.as_deref() == Some("initialize"))
    );
    assert!(!desk.rig.service.debug().expect("a session").has_ended());

    // Stopping one that ended lets it go
    desk.adapter_handshake();
    desk.adapter_event("exited", Some(r#"{"exitCode":0}"#));
    desk.tick();
    desk.tick();
    assert_eq!(
        desk.debugger.stop(&mut desk.rig.service),
        StopOutcome::Released
    );
    assert!(desk.rig.service.debug().is_none());
    assert_eq!(
        desk.debugger.stop(&mut desk.rig.service),
        StopOutcome::NoSession
    );
}

#[test]
fn a_session_is_asked_to_stop_and_a_failed_launch_leaves_it_as_it_was() {
    let mut desk = Desk::new(&[("a.rs", "one\n")]);
    desk.adapter_start(adapter_launch()).expect("started");
    desk.adapter_handshake();
    assert!(desk.rig.service.debug().expect("a session").is_active());

    let mut bad = adapter_launch();
    bad.kind = "gdb".to_owned();
    let error = desk.adapter_start(bad).unwrap_err();
    assert_eq!(error, LaunchError::UnknownKind("gdb".to_owned()));
    // The session that runs is not touched by a launch that could not be made
    assert!(desk.rig.service.debug().expect("a session").is_active());
    assert_eq!(desk.debugger.launch.kind, "coreclr");

    assert_eq!(
        desk.debugger.stop(&mut desk.rig.service),
        StopOutcome::Asked
    );
    desk.tick();
    assert!(
        desk.adapter_pull()
            .iter()
            .any(|m| matches!(m.command.as_deref(), Some("disconnect" | "terminate")))
    );
}

#[test]
fn an_attach_is_a_deliberate_start_with_the_process_the_user_named() {
    let mut desk = Desk::new(&[("a.rs", "one\ntwo\n")]);
    let mut attach = adapter_launch();
    attach.program = String::new();
    attach.attach_process = " 4242 ".to_owned();
    let started = desk.adapter_start(attach.clone()).expect("started");
    assert!(started.attached && !started.restarted);
    desk.adapter_handshake();
    let request = desk
        .adapter_seen
        .iter()
        .find(|m| m.command.as_deref() == Some("attach"))
        .expect("the debugger attached");
    assert_eq!(
        request.arguments.as_ref().expect("arguments")["processId"],
        4242
    );
    assert!(
        desk.adapter_seen
            .iter()
            .all(|m| m.command.as_deref() != Some("launch"))
    );

    // A process that is not a number is not guessed at
    attach.attach_process = "next".to_owned();
    assert_eq!(
        desk.adapter_start(attach).unwrap_err(),
        LaunchError::BadProcess("next".to_owned())
    );
    // Over the session that exists, attaching again is a restart
    let mut again = adapter_launch();
    again.attach_process = "77".to_owned();
    assert!(desk.adapter_start(again).expect("started").restarted);
}

// -- what the service can be given without a server's answer -----------------------------------------------------------

#[test]
fn a_code_action_that_was_built_here_is_closed_or_stale_without_asking_a_server() {
    let mut desk = Desk::new(&[("a.rs", A), ("b.rs", B)]);
    desk.connect("base", "").expect("connected");
    desk.ready("base");
    let a = desk.rig.docs[0];

    let range =
        |from: u32, to: u32| LspRange::new(LspPosition::new(0, from), LspPosition::new(0, to));
    let action_over = |paths: &[String]| {
        let mut action = CodeAction {
            title: "Built here".to_owned(),
            preferred: false,
            edit: Default::default(),
            command: None,
            kind: "refactor".to_owned(),
            resolve_item: None,
        };
        for path in paths {
            action
                .edit
                .edits
                .insert(path.clone(), vec![TextEdit::new(range(0, 2), "FN")]);
        }
        action
    };

    // One file that is open: local, and made
    let open = action_over(&[desk.rig.paths[0].clone()]);
    let built = desk
        .rig
        .service
        .language()
        .expect("a server")
        .code_action(&open);
    assert!(built.is_local());
    assert_eq!(built.files[0].document, Some(a));

    // One file that is not: closed, named, and nothing is changed
    let closed_path = Rig::path("closed.rs");
    let closed = action_over(&[desk.rig.paths[0].clone(), closed_path]);
    let built_closed = desk
        .rig
        .service
        .language()
        .expect("a server")
        .code_action(&closed);
    assert!(!built_closed.is_local());
    assert_eq!(built_closed.closed_files().len(), 1);
    assert!(
        built_closed.closed_files()[0]
            .to_lowercase()
            .contains("closed.rs")
    );
    match desk.rig.apply(&built_closed).expect_err("closed") {
        ToolingError::Edit(WorkspaceEditError::Closed { paths }) => {
            assert!(
                edit_failure("Built here", &WorkspaceEditError::Closed { paths })
                    .contains("closed.rs")
            );
        }
        other => panic!("not closed: {other:?}"),
    }
    assert_eq!(desk.rig.text(0), A);

    // The text moved on after it was built: stale
    desk.rig.editor(0).document_mut().insert("// ");
    let typed = desk.rig.text(0);
    match desk.rig.apply(&built).expect_err("stale") {
        ToolingError::Edit(WorkspaceEditError::Stale { path }) => {
            assert!(path.to_lowercase().contains("a.rs"));
        }
        other => panic!("not stale: {other:?}"),
    }
    assert_eq!(desk.rig.text(0), typed);

    // Built again for the text as it is, it is made
    for _ in 0..3 {
        desk.tick();
    }
    let fresh = desk
        .rig
        .service
        .language()
        .expect("a server")
        .code_action(&open);
    desk.rig.apply(&fresh).expect("applied");
    assert!(desk.rig.text(0).starts_with("FN"));
}

#[test]
fn the_version_a_server_was_told_follows_the_text_and_is_none_before_it_is_opened() {
    let mut desk = Desk::new(&[("a.rs", A)]);
    let a = desk.rig.docs[0];
    desk.connect("base", "").expect("connected");
    // Before the server is ready the document is not open in it
    assert_eq!(
        desk.rig
            .service
            .language()
            .expect("a server")
            .synced_version(a),
        None
    );
    assert!(
        desk.status(0).contains("base not told yet"),
        "{}",
        desk.status(0)
    );
    desk.ready("base");
    let before = desk
        .rig
        .service
        .language()
        .expect("a server")
        .synced_version(a)
        .expect("opened");
    assert!(desk.status(0).contains(&format!("base v{before}")));

    desk.rig.editor(0).document_mut().insert("// ");
    desk.tick();
    desk.tick();
    let after = desk
        .rig
        .service
        .language()
        .expect("a server")
        .synced_version(a)
        .expect("opened");
    assert!(after > before, "the server was told of the edit");
    assert!(desk.status(0).contains(&format!("base v{after}")));
    assert!(desk.was_sent("base", "textDocument/didChange"));
}

#[test]
fn the_editors_marker_follows_the_stop_without_stale_marks_or_needless_changes() {
    let mut desk = Desk::new(&[("a.rs", "one\ntwo\nthree\n"), ("b.rs", "x\ny\n")]);
    let docs = desk.rig.docs.clone();
    let sync = |desk: &mut Desk| {
        let mut editors = UiEditors {
            ui: &mut desk.rig.ui,
            widgets: &desk.rig.widgets,
        };
        sync_execution_lines(&desk.rig.service, &mut editors, &docs)
    };
    let marks = |desk: &mut Desk| -> Vec<Option<u32>> {
        (0..2)
            .map(|i| desk.rig.editor(i).execution_line())
            .collect()
    };

    // No session: nothing is marked and nothing is touched
    assert_eq!(sync(&mut desk), 0);
    assert_eq!(marks(&mut desk), [None, None]);

    desk.adapter_start(adapter_launch()).expect("started");
    desk.adapter_handshake();
    assert_eq!(sync(&mut desk), 0, "running is not stopped");

    // Stopped in the first file: that line, and only there; the same stop again changes nothing
    let first = desk.rig.paths[0].clone();
    desk.stop_at(&first, 1);
    assert_eq!(sync(&mut desk), 1);
    assert_eq!(marks(&mut desk), [Some(1), None]);
    assert_eq!(sync(&mut desk), 0);

    // Stopped in the other file: the old mark is gone, not left behind
    let second = desk.rig.paths[1].clone();
    desk.stop_at(&second, 0);
    assert_eq!(sync(&mut desk), 2);
    assert_eq!(marks(&mut desk), [None, Some(0)]);

    // Resumed: cleared
    desk.rig
        .service
        .debug_mut()
        .expect("a session")
        .command(DebugCommand::Continue);
    desk.tick();
    for request in desk.adapter_pull() {
        if request.command.as_deref() == Some("continue") {
            desk.adapter_reply(&request, r#"{"allThreadsContinued":true}"#);
        }
    }
    desk.adapter_event(
        "continued",
        Some(r#"{"threadId":1,"allThreadsContinued":true}"#),
    );
    desk.tick();
    desk.tick();
    assert_eq!(sync(&mut desk), 1);
    assert_eq!(marks(&mut desk), [None, None]);

    // A stop in a file that is not open marks no editor
    let elsewhere = Rig::path("not-open.rs");
    desk.stop_at(&elsewhere, 2);
    assert_eq!(sync(&mut desk), 0);
    assert_eq!(marks(&mut desk), [None, None]);

    // Started again over a session that is stopped: the mark goes with the old session
    desk.stop_at(&first, 2);
    assert_eq!(sync(&mut desk), 1);
    assert_eq!(marks(&mut desk), [Some(2), None]);
    desk.adapter_start(adapter_launch()).expect("started");
    assert_eq!(sync(&mut desk), 1);
    assert_eq!(marks(&mut desk), [None, None]);
    desk.adapter_handshake();

    // Stopped, then the program ends: no mark survives it, and none comes back when it is let go of
    desk.stop_at(&first, 0);
    assert_eq!(sync(&mut desk), 1);
    assert_eq!(marks(&mut desk), [Some(0), None]);
    desk.adapter_event("exited", Some(r#"{"exitCode":0}"#));
    desk.tick();
    desk.tick();
    assert_eq!(sync(&mut desk), 1, "the end of the program clears it");
    assert_eq!(marks(&mut desk), [None, None]);
    assert_eq!(
        desk.debugger.stop(&mut desk.rig.service),
        StopOutcome::Released
    );
    assert_eq!(sync(&mut desk), 0);
    assert_eq!(marks(&mut desk), [None, None]);
}

#[cfg(windows)]
#[test]
fn mixed_windows_source_paths_use_the_debuggers_native_separators() {
    assert_eq!(
        editors::source_key(std::path::Path::new(
            r"C:\workspace/editor-live/Greeter\Greeter.cs"
        )),
        r"C:\workspace\editor-live\Greeter\Greeter.cs"
    );
}
