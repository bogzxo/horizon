//! Horizon 2D editor tools.
//!
//! Live code editors kept in step with a language server and a debug adapter by the UI tooling
//! service (`horizon::ui::tooling`): diagnostics, completion (with its additional edits), hover,
//! navigation, code actions and renames that change several open files (atomic, with the reason
//! shown when one is refused), formatting, saving, breakpoints, and a debug session with its stack,
//! variables and output.
//!
//! Nothing is started on its own. A server or an adapter is edited in a dialog (Ctrl+Shift+L,
//! F5) and only started by its Start button, as a program with arguments: no shell. See `--help`.
//!
//! ```text
//! cargo run --example editor_tools -- --root . --lsp rust-analyzer --lsp-language rust src/lib.rs src/main.rs
//! ```

#[path = "editor_tools/args.rs"]
mod args;
#[path = "editor_tools/dialog.rs"]
mod dialog;
#[path = "editor_tools/editors.rs"]
mod editors;
#[path = "editor_tools/launch.rs"]
mod launch;
#[path = "editor_tools/report.rs"]
mod report;
#[path = "editor_tools/results.rs"]
mod results;
use results::{Pick, Picker};
#[path = "editor_tools/workflow.rs"]
mod workflow;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use horizon::layout::{Fill, Style};
use horizon::prelude::*;
use horizon::syntax::Language;
use horizon::text::TextPosition;
use horizon::tooling::CompletionTrigger;
use horizon::ui::controls::Label;
use horizon::ui::editor::{CodeEditor, JumpMarker};
use horizon::ui::panels::{StatusBar, TitleBar, window_action};
use horizon::ui::tooling::{
    DebugCommand, DebugUiEvent, DocumentId, LanguageEvent, LanguageUi, NavigationKind, Ticket,
    ToolingCodeAction, ToolingConfig, ToolingError, ToolingEvent, ToolingService,
};
use horizon::ui::{Action, Theme, Ui, WidgetId};

use args::Options;
use dialog::{LaunchDialog, Outcome, Target};
use editors::{UiEditors, document_of};
use launch::{AdapterLaunch, LaunchError, ServerLaunch, can_start_processes};
use report::{Log, edit_failure, executing_text, output_lines, stack_lines, variable_lines};
use workflow::{
    Debugger, Links, Servers, StopOutcome, Transports, cancel_everything, language_of, language_on,
    sync_execution_lines,
};

const TITLE_BAR_H: f32 = 38.0;
const STATUS_BAR_H: f32 = 26.0;
const PANEL_H: f32 = 176.0;
const PANEL_LINE_H: f32 = 15.0;
const MOST_LOG_LINES: usize = 200;

const SCRATCH_A: &str = "\
// scratch-a: a name used here and in scratch-b is renamed in both by a server.
fn answer() -> u32 {
    42
}
";
const SCRATCH_B: &str = "\
// scratch-b
fn main() {
    let value = answer();
    println!(\"{value}\");
}
";

struct Slots {
    file: usize,
    server: usize,
    debugger: usize,
    message: usize,
}

/// What the debug panel shows of a stopped program, and the requests that fill it.
#[derive(Default)]
struct StoppedText {
    stack: Vec<String>,
    variables: Vec<String>,
    awaiting_scope: bool,
    inside: Option<Ticket>,
}

struct EditorToolsScene {
    ui: Ui,
    options: Options,
    tooling: ToolingService,
    /// The widget of each followed document, in the order they were opened.
    widgets: HashMap<DocumentId, WidgetId>,
    order: Vec<DocumentId>,
    references: Vec<(DocumentId, TextPosition, u64)>,
    reference_index: usize,
    /// The documents that are files on the disk, which Ctrl+S writes.
    on_disk: HashSet<DocumentId>,
    title_bar: Option<WidgetId>,
    status_bar: Option<WidgetId>,
    log_label: Option<WidgetId>,
    debug_label: Option<WidgetId>,
    slots: Slots,
    last_viewport: Vec2,
    elapsed: f32,
    /// All action choices in server order, with the routed server that
    /// offered each (`None` for the default one): an action is made by the server it came from.
    listed: Vec<(Option<String>, ToolingCodeAction)>,
    picker: Option<Picker>,
    picker_consumed: bool,
    reference_places: Option<(
        Vec<horizon::tooling::Place>,
        horizon::tooling::PositionEncodingKind,
    )>,
    /// How servers and adapters are reached: links the host gave, then programs.
    transports: Transports,
    /// The servers the user started, each by name.
    servers: Servers,
    /// What the server dialog starts from: the launch of the focused file's server, or the last one.
    server_launch: ServerLaunch,
    debugger: Debugger,
    dialog: Option<LaunchDialog>,
    log: Log,
    stopped: StoppedText,
    // What the labels and the status bar show now, to set them only when it changes
    shown: [String; 4],
}

impl EditorToolsScene {
    fn new(options: Options, links: Links) -> Self {
        let server_launch = options.server.clone();
        let adapter_launch = options.adapter.clone();
        Self {
            ui: Ui::new(),
            options,
            tooling: ToolingService::new(ToolingConfig::default()),
            widgets: HashMap::new(),
            order: Vec::new(),
            references: Vec::new(),
            reference_index: 0,
            on_disk: HashSet::new(),
            title_bar: None,
            status_bar: None,
            log_label: None,
            debug_label: None,
            slots: Slots {
                file: 0,
                server: 1,
                debugger: 2,
                message: 3,
            },
            last_viewport: Vec2::ZERO,
            elapsed: 0.0,
            listed: Vec::new(),
            picker: None,
            picker_consumed: false,
            reference_places: None,
            transports: Transports::new(links),
            servers: Servers::default(),
            server_launch,
            debugger: Debugger::new(adapter_launch),
            dialog: None,
            log: Log::new(MOST_LOG_LINES),
            stopped: StoppedText::default(),
            shown: Default::default(),
        }
    }

    // -- building -----------------------------------------------------------------------------------

    fn build_ui(&mut self) {
        self.ui.theme = Theme::dark();
        let theme = self.ui.theme;

        let mut title = TitleBar::new("Horizon Editor Tools").with_icon("code");
        title.height = TITLE_BAR_H;
        let title_bar = self.ui.add(title);
        self.ui.set_style(
            title_bar,
            Style {
                size: vec2(0.0, TITLE_BAR_H),
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                fill: Fill::Horizontal,
                ..Default::default()
            },
        );
        self.title_bar = Some(title_bar);

        let mut bar = StatusBar::new();
        self.slots.file = bar.add("no file", false);
        self.slots.server = bar.add(self.servers.label(&self.tooling), false);
        self.slots.debugger = bar.add(self.debugger.state.label("debugger"), false);
        self.slots.message = bar.add("Ctrl+Shift+L server, F5 debug, Esc cancels", true);
        let status_bar = self.ui.add(bar);
        self.ui.set_style(
            status_bar,
            Style {
                size: vec2(0.0, STATUS_BAR_H),
                anchor: Origin::BottomLeft,
                pivot: Some(Origin::BottomLeft),
                fill: Fill::Horizontal,
                ..Default::default()
            },
        );
        self.status_bar = Some(status_bar);

        for (slot, color) in [
            (&mut self.log_label, theme.text),
            (&mut self.debug_label, theme.text),
        ] {
            let mut label = Label::new("");
            label.size = 12.0;
            label.color = Some(color);
            let id = self.ui.add(label);
            self.ui.set_style(
                id,
                Style {
                    anchor: Origin::TopLeft,
                    pivot: Some(Origin::TopLeft),
                    ..Default::default()
                },
            );
            *slot = Some(id);
        }

        let files = self.options.files.clone();
        if files.is_empty() {
            let root = self.options.root.clone();
            self.open(&root.join("scratch-a.rs"), SCRATCH_A.to_owned(), false);
            self.open(&root.join("scratch-b.rs"), SCRATCH_B.to_owned(), false);
        }
        for path in files {
            match std::fs::read_to_string(&path) {
                Ok(text) => self.open(&path, text, true),
                Err(error) => self.say(format!("{}: {error}", path.display())),
            }
        }
        if let Some(first) = self.order.first().copied() {
            self.focus(first);
        }
        if !can_start_processes() {
            // Said once, so nobody takes the editors for connected ones
            self.say(LaunchError::NoProcesses.to_string());
        }
    }

    /// Opens a file as an editor and has the tooling follow it.
    fn open(&mut self, path: &Path, text: String, from_disk: bool) {
        let key = editors::source_key(path);
        let id = match self.tooling.attach(&key) {
            Ok(id) => id,
            Err(error) => {
                self.say(format!("{key}: {error}"));
                return;
            }
        };
        let mut editor = CodeEditor::new(&text);
        if let Some(language) = Language::from_path(&key) {
            editor.set_language(language);
        }
        let widget = self.ui.add(editor);
        self.ui.set_style(
            widget,
            Style {
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                ..Default::default()
            },
        );
        self.widgets.insert(id, widget);
        self.order.push(id);
        if from_disk {
            self.on_disk.insert(id);
        }
    }

    fn fit_layout(&mut self, viewport: Rect) {
        let size = viewport.size();
        if size.x <= 0.0 || size.y <= 0.0 || (size - self.last_viewport).length_squared() < 0.25 {
            return;
        }
        self.last_viewport = size;
        let count = self.order.len().max(1) as f32;
        let width = (size.x / count).floor();
        let height = (size.y - TITLE_BAR_H - STATUS_BAR_H - PANEL_H).max(120.0);
        for (index, id) in self.order.clone().into_iter().enumerate() {
            let Some(&widget) = self.widgets.get(&id) else {
                continue;
            };
            if let Some(style) = self.ui.style_mut(widget) {
                style.position = vec2(width * index as f32, TITLE_BAR_H);
                style.size = vec2(width, height);
            }
        }
        let top = TITLE_BAR_H + height + 6.0;
        let half = (size.x / 2.0).floor();
        for (label, x) in [(self.log_label, 8.0), (self.debug_label, half + 8.0)] {
            if let Some(style) = label.and_then(|id| self.ui.style_mut(id)) {
                style.position = vec2(x, top);
                style.size = vec2(half - 16.0, PANEL_H - 8.0);
            }
        }
    }

    fn panel_lines() -> usize {
        ((PANEL_H - 12.0) / PANEL_LINE_H) as usize
    }

    // -- what is said ---------------------------------------------------------------------------------

    fn set_slot(&mut self, slot: usize, text: impl Into<String>) {
        if let Some(bar) = self
            .status_bar
            .and_then(|id| self.ui.get_mut::<StatusBar>(id))
        {
            bar.set_text(slot, text);
        }
    }

    /// Says something in the status bar and keeps it in the log.
    fn say(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.log.push(text.clone());
        self.set_slot(self.slots.message, text);
    }

    fn report<T>(&mut self, what: &str, result: Result<T, ToolingError>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.say(format!("{what}: {error}"));
                None
            }
        }
    }

    /// Brings the labels and the status bar up to date with what is known now. Text is set only when
    /// it changed.
    fn refresh(&mut self) {
        let file = self.file_status();
        let server = self.servers.label(&self.tooling);
        let debugger = self.debugger.state.label("debugger");
        let log = self.log.text(Self::panel_lines());
        let debug = self.debug_text();
        for (index, (slot, text)) in [
            (Some(self.slots.file), file),
            (Some(self.slots.server), server),
            (Some(self.slots.debugger), debugger),
            (None, log),
        ]
        .into_iter()
        .enumerate()
        {
            if self.shown[index] == text {
                continue;
            }
            self.shown[index].clone_from(&text);
            match slot {
                Some(slot) => self.set_slot(slot, text),
                None => {
                    if let Some(label) = self.log_label.and_then(|id| self.ui.get_mut::<Label>(id))
                    {
                        label.set_text(text);
                    }
                }
            }
        }
        if let Some(label) = self.debug_label.and_then(|id| self.ui.get_mut::<Label>(id)) {
            if label.text() != debug {
                label.set_text(debug);
            }
        }
    }

    /// The focused file, and the version its editor has next to the one its server was last told:
    /// when they differ, an answer of the server's is for a text that is gone. Also the requests
    /// that server is still to answer and, when the program is stopped in this file, the line.
    fn file_status(&mut self) -> String {
        let Some(id) = self.current() else {
            return "no file".to_owned();
        };
        let text_version = self
            .widgets
            .get(&id)
            .and_then(|widget| self.ui.get::<CodeEditor>(*widget))
            .map_or(0, |editor| editor.document().version());
        let executing = self
            .tooling
            .debug()
            .and_then(|debug| debug.executing_line(id));
        self.servers
            .file_status(&self.tooling, id, text_version, executing)
            .unwrap_or_else(|| "no file".to_owned())
    }

    fn debug_text(&self) -> String {
        let visible = Self::panel_lines();
        let mut lines = Vec::new();
        if let Some(at) = self.tooling.debug().and_then(|debug| debug.executing()) {
            lines.push(executing_text(&at));
        }
        if !self.stopped.stack.is_empty() {
            lines.push("Stack".to_owned());
            lines.extend(self.stopped.stack.iter().take(5).cloned());
        }
        if !self.stopped.variables.is_empty() {
            lines.push("Variables".to_owned());
            lines.extend(self.stopped.variables.iter().take(6).cloned());
        }
        if let Some(debug) = self.tooling.debug() {
            let used = lines.len();
            let room = visible.saturating_sub(used + 1).max(2);
            let output = output_lines(debug.view().output.iter(), room);
            if !output.is_empty() {
                lines.push("Output".to_owned());
                lines.extend(output);
            }
        }
        if lines.is_empty() {
            lines.push("Debugger: F9 sets a breakpoint, F5 starts".to_owned());
        }
        let skip = lines.len().saturating_sub(visible);
        lines[skip..].join("\n")
    }

    // -- the editors ----------------------------------------------------------------------------------

    /// The document of the focused editor, the first one when none is.
    fn current(&self) -> Option<DocumentId> {
        self.ui
            .focused()
            .and_then(|widget| document_of(&self.widgets, widget))
            .or_else(|| self.order.first().copied())
    }

    fn focus(&mut self, id: DocumentId) {
        if let Some(&widget) = self.widgets.get(&id) {
            self.ui.set_focus(Some(widget));
        }
    }

    fn caret(&mut self, id: DocumentId) -> Option<TextPosition> {
        let widget = *self.widgets.get(&id)?;
        self.ui
            .get::<CodeEditor>(widget)
            .map(|editor| editor.caret_position())
    }

    fn reveal(&mut self, id: DocumentId, at: TextPosition) {
        let Some(&widget) = self.widgets.get(&id) else {
            return;
        };
        let bounds = self.ui.bounds(widget);
        let font = self.ui.font.clone();
        if let Some(editor) = self.ui.get_mut::<CodeEditor>(widget) {
            if let Some(bounds) = bounds {
                editor.scroll_to_range(bounds, &font, at.line, at.column);
            } else {
                editor.document_mut().move_to(at, false);
            }
        }
        self.focus(id);
    }

    fn clear_references(&mut self) {
        self.reference_places = None;
        if self.references.is_empty() {
            return;
        }
        self.references.clear();
        self.reference_index = 0;
        for widget in self.widgets.values() {
            if let Some(editor) = self.ui.get_mut::<CodeEditor>(*widget) {
                editor.set_jump_markers(Vec::new());
                editor.set_jump_hint(0, None);
            }
        }
    }

    fn select_reference(&mut self, index: usize) {
        let Some(&(id, at, version)) = self.references.get(index) else {
            return;
        };
        if self
            .ui
            .get::<CodeEditor>(self.widgets[&id])
            .is_none_or(|e| e.document().version() != version)
        {
            self.clear_references();
            self.say("References changed. Press Shift+F12 to refresh.");
            return;
        }
        self.reference_index = index;
        self.reveal(id, at);
        for (&doc, &widget) in &self.widgets {
            if let Some(editor) = self.ui.get_mut::<CodeEditor>(widget) {
                let label = (doc == id).then(|| {
                    format!(
                        "Reference {} of {}  F8 next",
                        index + 1,
                        self.references.len()
                    )
                });
                editor.set_jump_hint(at.line, label.as_deref());
            }
        }
    }

    /// Writes the document to its file and tells the server it was saved.
    fn save(&mut self, id: DocumentId) {
        if !self.on_disk.contains(&id) {
            self.say("a scratch buffer has no file, open a file to save it");
            return;
        }
        let Some(path) = self.tooling.path_of(id).map(str::to_owned) else {
            return;
        };
        let text = self
            .widgets
            .get(&id)
            .and_then(|widget| self.ui.get::<CodeEditor>(*widget))
            .map(|editor| editor.document().text());
        let Some(text) = text else { return };
        match std::fs::write(&path, text) {
            Ok(()) => {
                if let Some(language) = language_of(&mut self.tooling, id) {
                    language.saved(id);
                }
                self.say(format!("saved {path}"));
            }
            Err(error) => self.say(format!("{path} not saved: {error}")),
        }
    }

    // -- requests, from the editors' events -----------------------------------------------------------

    fn language_request<R>(
        &mut self,
        id: DocumentId,
        f: impl FnOnce(&mut LanguageUi, &mut UiEditors<'_>) -> Result<R, ToolingError>,
    ) -> Result<R, ToolingError> {
        // The server of the document's file: the one that takes its extension, else the default
        let language = language_of(&mut self.tooling, id)
            .ok_or(ToolingError::NotEnabled("language server"))?;
        let mut editors = UiEditors {
            ui: &mut self.ui,
            widgets: &self.widgets,
        };
        f(language, &mut editors)
    }

    fn typed(&mut self, id: DocumentId, text: &str) {
        for character in text.chars().filter(|c| !c.is_control()) {
            let mut editors = UiEditors {
                ui: &mut self.ui,
                widgets: &self.widgets,
            };
            // Without a server for the file typing is only typing
            let Some(language) = language_of(&mut self.tooling, id) else {
                return;
            };
            if let Err(error) = language.typed(id, &mut editors, character) {
                self.say(format!("typing: {error}"));
                return;
            }
        }
    }

    fn complete(&mut self, id: DocumentId) {
        let result = self.language_request(id, |language, editors| {
            language.complete(id, editors, CompletionTrigger::Invoked)
        });
        self.report("completion", result);
    }

    fn navigate(&mut self, id: DocumentId, kind: NavigationKind) {
        let Some(at) = self.caret(id) else { return };
        let result = self.language_request(id, |language, editors| {
            language.navigate(id, editors, at, kind)
        });
        self.report("navigation", result);
    }

    fn hover(&mut self, id: DocumentId) {
        let Some(at) = self.caret(id) else { return };
        let result = self.language_request(id, |language, editors| language.hover(id, editors, at));
        self.report("hover", result);
    }

    fn code_actions(&mut self, id: DocumentId) {
        let result = self.language_request(id, |language, editors| {
            language.code_actions(id, editors, None)
        });
        self.report("code actions", result);
    }

    fn format(&mut self, id: DocumentId) {
        let result =
            self.language_request(id, |language, editors| language.format(id, editors, None));
        self.report("format", result);
    }

    fn rename(&mut self, id: DocumentId) {
        let Some(name) = self.options.rename_to.clone() else {
            self.say("pass --rename NAME to say what F2 renames to");
            return;
        };
        let Some(at) = self.caret(id) else { return };
        let result = self.language_request(id, |language, editors| {
            language.rename(id, editors, at, &name)
        });
        self.report("rename", result);
    }

    fn toggle_breakpoint(&mut self, id: DocumentId) {
        let Some(at) = self.caret(id) else { return };
        let mut editors = UiEditors {
            ui: &mut self.ui,
            widgets: &self.widgets,
        };
        let result = self.tooling.toggle_breakpoint(id, &mut editors, at.line);
        if let Some(set) = self.report("breakpoint", result) {
            let line = at.line + 1;
            self.say(if set {
                format!("breakpoint on line {line}")
            } else {
                format!("breakpoint on line {line} removed")
            });
        }
    }

    /// Makes the n-th listed code action to every file it changes, or to none, and says what came.
    /// The server that offered it makes it.
    fn apply_listed(&mut self, n: usize) {
        let Some((route, action)) = self.listed.get(n).cloned() else {
            self.say("no such action listed (Ctrl+. lists them)");
            return;
        };
        self.listed.clear();
        let mut editors = UiEditors {
            ui: &mut self.ui,
            widgets: &self.widgets,
        };
        let result = match language_on(&mut self.tooling, &route) {
            Some(language) => language
                .apply_code_action(&action, &mut editors)
                .map_err(ToolingError::from),
            None => Err(ToolingError::NotEnabled("language server")),
        };
        match result {
            Ok(done) => {
                self.say(format!(
                    "{}: changed {} open file(s), {} not open",
                    action.title,
                    done.documents.len(),
                    done.elsewhere.len()
                ));
                self.listed.clear();
            }
            Err(ToolingError::Edit(error)) => self.say(edit_failure(&action.title, &error)),
            Err(error) => self.say(format!("{}: {error}", action.title)),
        }
    }

    /// Escape: cancels every request still waiting, of every server and of the debugger. What an
    /// editor shows for them is closed, and an answer that comes later changes nothing.
    fn cancel_waiting(&mut self) {
        self.clear_references();
        self.stopped.awaiting_scope = false;
        let cancelled = cancel_everything(&mut self.tooling, &self.servers);
        self.say(cancelled.text());
    }

    // -- servers, started by the user's own action ----------------------------------------------------

    /// Starts the language server a launch describes. A server with extensions takes those files
    /// and the default server keeps the rest; one of the same name is replaced, or reconnected when
    /// it takes the same files. Nothing is evaluated by a shell: the program is the file the checks
    /// found and the arguments are as typed. Nothing changes when the launch fails.
    fn start_server(&mut self, launch: ServerLaunch) -> Result<(), LaunchError> {
        let mut editors = UiEditors {
            ui: &mut self.ui,
            widgets: &self.widgets,
        };
        let started = self.servers.start(
            &mut self.tooling,
            &mut self.transports,
            launch.clone(),
            &mut editors,
        )?;
        self.listed.clear();
        self.server_launch = launch;
        self.say(started.text());
        Ok(())
    }

    /// The server of the focused file: its name, which is the routed one that takes the file or the
    /// default one.
    fn focused_server(&self) -> Option<String> {
        let id = self.current()?;
        let path = self.tooling.path_of(id)?;
        self.servers.server_for(&self.tooling, path)
    }

    /// Ctrl+Shift+K: stops the server of the focused file.
    fn stop_server(&mut self) {
        let Some(name) = self.focused_server() else {
            self.say("no language server takes this file");
            return;
        };
        self.servers.stop(&mut self.tooling, &name);
        self.listed.clear();
        self.say(format!("language server {name} stopped"));
    }

    /// Ctrl+Shift+R: starts the server of the focused file again, with what it was launched with.
    fn restart_server(&mut self) {
        let launch = self
            .focused_server()
            .and_then(|name| self.servers.get(&name).map(|entry| entry.launch.clone()))
            .unwrap_or_else(|| self.server_launch.clone());
        if let Err(error) = self.start_server(launch) {
            self.say(format!("restart: {error}"));
        }
    }

    /// Starts the debug session a launch describes, over the session that exists if there is one:
    /// that one is ended and let go of, its stopped place and variables are dropped, and the
    /// breakpoints are the editors' as they are now. Nothing changes when the launch fails.
    fn start_debugger(&mut self, launch: AdapterLaunch) -> Result<(), LaunchError> {
        let mut editors = UiEditors {
            ui: &mut self.ui,
            widgets: &self.widgets,
        };
        let started = self.debugger.start(
            &mut self.tooling,
            &mut self.transports,
            launch.clone(),
            &mut editors,
        )?;
        self.stopped = StoppedText::default();
        self.say(match (started.attached, started.restarted) {
            (true, _) => format!(
                "attaching {} to process {}",
                started.kind,
                launch.attach_process.trim()
            ),
            (false, true) => format!("debugging {} again", launch.program),
            (false, false) => format!("debugging {}", launch.program),
        });
        Ok(())
    }

    fn stop_debugger(&mut self) {
        match self.debugger.stop(&mut self.tooling) {
            StopOutcome::Asked => {}
            StopOutcome::Released => self.say("the debug session was let go of"),
            StopOutcome::NoSession => self.say("no debug session is running"),
        }
    }

    fn debug_command(&mut self, command: DebugCommand) {
        match self.tooling.debug_mut() {
            Some(debug) if debug.is_active() => debug.command(command),
            _ => self.say("no debug session is running (F5 starts one)"),
        }
    }

    /// F5: continues a stopped program, or opens the dialog that starts a session (also after one
    /// ended, which the dialog then replaces).
    fn debug_start_or_continue(&mut self) {
        let state = self
            .tooling
            .debug()
            .map(|debug| (debug.is_active(), debug.view().stopped.is_some()));
        match state {
            Some((true, true)) => self.debug_command(DebugCommand::Continue),
            Some((true, false)) => self.say("the program is running (Shift+F5 stops it)"),
            _ => self.open_dialog(Target::Adapter),
        }
    }

    // -- the dialog ---------------------------------------------------------------------------------

    fn open_dialog(&mut self, target: Target) {
        if self.dialog.is_some() {
            return;
        }
        let dialog = match target {
            Target::Server => {
                // The focused file's server, to be edited and started again; else the last launch
                let launch = self
                    .focused_server()
                    .and_then(|name| self.servers.get(&name).map(|entry| entry.launch.clone()))
                    .unwrap_or_else(|| self.server_launch.clone());
                let running = self.servers.any_running();
                LaunchDialog::for_server(&mut self.ui, &launch, running)
            }
            Target::Adapter => {
                let running = self.debugger.state.is_running();
                LaunchDialog::for_adapter(&mut self.ui, &self.debugger.launch, running)
            }
        };
        self.dialog = Some(dialog);
    }

    fn close_dialog(&mut self) {
        if let Some(dialog) = self.dialog.take() {
            dialog.close(&mut self.ui);
        }
    }

    /// What a press in the dialog does. A launch that does not pass its checks leaves the dialog
    /// open with the reason in it, to be edited.
    fn dialog_outcome(&mut self, outcome: Outcome) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        if outcome == Outcome::Cancel {
            dialog.close(&mut self.ui);
            return;
        }
        let result = match dialog.target {
            Target::Server => {
                let launch = dialog.server(&self.ui);
                self.start_server(launch)
            }
            Target::Adapter => {
                let launch = dialog.adapter(&self.ui);
                self.start_debugger(launch)
            }
        };
        match result {
            Ok(()) => dialog.close(&mut self.ui),
            Err(error) => {
                dialog.show_problem(&mut self.ui, &error.to_string());
                self.dialog = Some(dialog);
            }
        }
    }

    // -- hotkeys --------------------------------------------------------------------------------------

    fn keys(&mut self, input: &InputState) {
        let primary = input.modifiers.primary();
        let shift = input.modifiers.shift;
        let alt = input.modifiers.alt;

        if self.dialog.is_some() {
            if input.pressed(Key::Escape) {
                self.close_dialog();
            }
            return;
        }
        if input.pressed(Key::Escape) {
            self.cancel_waiting();
            return;
        }
        let Some(id) = self.current() else { return };

        if primary && alt && (input.pressed(Key::U) || input.pressed(Key::R)) {
            let redo = input.pressed(Key::R);
            let result = self.language_request(id, |language, editors| {
                if redo {
                    language.redo_workspace(editors)
                } else {
                    language.undo_workspace(editors)
                }
                .map_err(ToolingError::from)
            });
            self.report(
                if redo {
                    "workspace redo"
                } else {
                    "workspace undo"
                },
                result,
            );
        } else if primary && shift && input.pressed(Key::L) {
            self.open_dialog(Target::Server);
        } else if primary && shift && input.pressed(Key::K) {
            self.stop_server();
        } else if primary && shift && input.pressed(Key::R) {
            self.restart_server();
        } else if primary && input.pressed(Key::S) {
            self.save(id);
        } else if primary && input.pressed(Key::Space) {
            self.complete(id);
        } else if primary && input.pressed(Key::Period) {
            self.code_actions(id);
        } else if primary && input.pressed(Key::PageDown) {
            self.focus_next(id);
        } else if alt && input.pressed(Key::F) {
            self.format(id);
        } else if input.pressed(Key::F1) {
            self.hover(id);
        } else if input.pressed(Key::F2) {
            self.rename(id);
        } else if input.pressed(Key::F12) {
            self.navigate(
                id,
                if shift {
                    NavigationKind::References
                } else {
                    NavigationKind::Definition
                },
            );
        } else if primary && input.pressed(Key::F8) {
            if let Some((places, encoding)) = &self.reference_places {
                if self.references.iter().all(|(doc, _, v)| {
                    self.ui
                        .get::<CodeEditor>(self.widgets[doc])
                        .is_some_and(|e| e.document().version() == *v)
                }) {
                    self.picker = Some(Picker::locations(
                        &mut self.ui,
                        &self.tooling,
                        &self.widgets,
                        places,
                        *encoding,
                    ));
                } else {
                    self.clear_references();
                    self.say("References changed. Press Shift+F12 to refresh.");
                }
            }
        } else if input.pressed(Key::F8) && !self.references.is_empty() {
            let count = self.references.len();
            self.select_reference(
                (self.reference_index + if shift { count - 1 } else { 1 }) % count,
            );
        } else if input.pressed(Key::F9) {
            self.toggle_breakpoint(id);
        } else if input.pressed(Key::F5) {
            if primary && shift {
                let launch = self.debugger.launch.clone();
                if let Err(error) = self.start_debugger(launch) {
                    self.say(format!("relaunch: {error}"));
                }
            } else if shift {
                self.stop_debugger();
            } else {
                self.debug_start_or_continue();
            }
        } else if input.pressed(Key::F10) {
            self.debug_command(DebugCommand::StepOver);
        } else if input.pressed(Key::F11) {
            self.debug_command(if shift {
                DebugCommand::StepOut
            } else {
                DebugCommand::StepIn
            });
        }
    }

    fn action_shortcut(&mut self, input: &InputState) {
        let numbers = [
            Key::Number1,
            Key::Number2,
            Key::Number3,
            Key::Number4,
            Key::Number5,
            Key::Number6,
            Key::Number7,
            Key::Number8,
            Key::Number9,
        ];
        if let Some(n) = numbers.iter().position(|key| input.pressed(*key)) {
            if let Some(picker) = &self.picker {
                if !picker.enabled(n) {
                    return;
                }
                self.close_picker();
            }
            self.apply_listed(n);
        }
    }

    /// What follows the Ui's own update in a frame: what was typed is told to the server of the file,
    /// the keys are the commands, and the tooling is pumped and heard. Shared by the scene's update
    /// and by the tests that drive the same frame with a real [`InputState`].
    fn tick(&mut self, input: &InputState, now_ms: u64) {
        // What the focused editor was just typed: the server is told after the editor has it
        let consumed = std::mem::take(&mut self.picker_consumed);
        if !consumed
            && self.dialog.is_none()
            && self.picker.is_none()
            && !input.text.is_empty()
            && !input.modifiers.primary()
            && !input.modifiers.alt
        {
            if let Some(id) = self.current() {
                let text = input.text.clone();
                self.typed(id, &text);
            }
        }
        if !consumed {
            if self.picker.is_none() {
                self.keys(input);
            } else if input.modifiers.alt && !self.listed.is_empty() {
                self.action_shortcut(input);
            }
        }

        let mut editors = UiEditors {
            ui: &mut self.ui,
            widgets: &self.widgets,
        };
        self.tooling.pump(now_ms, &mut editors);
        self.events();
        self.inspect_scope();
        // The marker follows the session as it is now, after whatever the keys and events did
        let mut editors = UiEditors {
            ui: &mut self.ui,
            widgets: &self.widgets,
        };
        sync_execution_lines(&self.tooling, &mut editors, &self.order);
        self.refresh();
    }

    /// The server and the adapter are asked to stop when the service goes.
    fn shutdown(&mut self) {
        self.tooling.disable_debug();
        self.servers.stop_all(&mut self.tooling);
        self.tooling.disable_language();
    }

    fn focus_next(&mut self, id: DocumentId) {
        if let Some(index) = self.order.iter().position(|kept| *kept == id) {
            let next = self.order[(index + 1) % self.order.len()];
            self.focus(next);
        }
    }

    // -- what the tooling says ------------------------------------------------------------------------

    fn events(&mut self) {
        while let Some(event) = self.tooling.take_event() {
            match event {
                ToolingEvent::Language(event) => self.language_event(None, event),
                ToolingEvent::Debug(event) => self.debug_event(event),
            }
        }
        // What the servers that take files by extension say comes by their name
        while let Some((name, event)) = self.tooling.take_routed_event() {
            self.language_event(Some(name), event);
        }
    }

    /// What a server said. `route` is the name of the routed server it is, `None` for the default one.
    fn language_event(&mut self, route: Option<String>, event: LanguageEvent) {
        self.servers.heard(route.as_deref(), &event);
        let who = route
            .clone()
            .or_else(|| self.servers.default_name().map(str::to_owned))
            .unwrap_or_else(|| "language server".to_owned());
        match event {
            LanguageEvent::Ready => self.say(format!("{who} ready")),
            LanguageEvent::Stopped(why) => self.say(format!("{who} stopped: {why}")),
            LanguageEvent::Places { kind, places, .. } => {
                if let Some(server) = language_on(&mut self.tooling, &route) {
                    let encoding = server.position_encoding();
                    self.show_places(kind, &places, encoding);
                }
            }
            LanguageEvent::CodeActions {
                document, actions, ..
            } => {
                if let Some(editor) = self
                    .widgets
                    .get(&document)
                    .and_then(|&w| self.ui.get_mut::<CodeEditor>(w))
                {
                    editor.services_mut().close_code_actions();
                }
                self.list_actions(route, actions)
            }
            LanguageEvent::Renamed { result, .. } => match result {
                Ok(done) => self.say(format!(
                    "renamed in {} open file(s), {} not open",
                    done.documents.len(),
                    done.elsewhere.len()
                )),
                Err(error) => self.say(edit_failure("rename", &error)),
            },
            LanguageEvent::ServerEdit { result, .. } => match result {
                Ok(done) => self.say(format!(
                    "the server edited {} open file(s)",
                    done.documents.len()
                )),
                Err(error) => self.say(edit_failure("the server's edit", &error)),
            },
            LanguageEvent::Formatted { .. } => self.say("formatted"),
            LanguageEvent::Message { text, .. } => self.say(text),
            LanguageEvent::Question(question) => {
                // This example has no dialog for a server's question: it says it, and takes no action
                self.say(format!("server asks: {}", question.message));
                if let Some(language) = language_on(&mut self.tooling, &route) {
                    language.answer_question(question.token, None);
                }
            }
            LanguageEvent::LensClicked { title, .. } => self.say(format!("lens: {title}")),
            LanguageEvent::Stale { ticket } => self.say(format!(
                "answer {ticket} was for a text that changed, dropped"
            )),
            LanguageEvent::RequestFailed { error, .. } => self.say(format!("request: {error}")),
            _ => {}
        }
    }

    fn show_places(
        &mut self,
        kind: NavigationKind,
        places: &[horizon::tooling::Place],
        encoding: horizon::tooling::PositionEncodingKind,
    ) {
        self.close_picker();
        self.listed.clear();
        self.clear_references();
        let Some(first) = places.first() else {
            self.say("nothing found");
            return;
        };
        if kind == NavigationKind::References {
            self.reference_places = Some((places.to_vec(), encoding));
            let mut marks = HashMap::<DocumentId, Vec<JumpMarker>>::new();
            for place in places {
                let Some(id) = self.tooling.document_at(&place.path) else {
                    continue;
                };
                let Some(editor) = self.ui.get::<CodeEditor>(self.widgets[&id]) else {
                    continue;
                };
                let doc = editor.document();
                let Ok(start) =
                    horizon::ui::tooling::checked_position(doc, place.range.start, encoding)
                else {
                    continue;
                };
                let Ok(end) =
                    horizon::ui::tooling::checked_position(doc, place.range.end, encoding)
                else {
                    continue;
                };
                if end < start {
                    continue;
                }
                self.references.push((id, start, doc.version()));
                for line in start.line..=end.line {
                    let start_column = if line == start.line { start.column } else { 0 };
                    let end_column = if line == end.line {
                        end.column
                    } else {
                        doc.line_at(line).len()
                    };
                    if end_column > start_column {
                        marks.entry(id).or_default().push(JumpMarker {
                            line,
                            start_column,
                            end_column,
                            tooltip: format!("{}:{}", place.path, line + 1),
                        });
                    }
                }
            }
            for (id, markers) in marks {
                if let Some(editor) = self.ui.get_mut::<CodeEditor>(self.widgets[&id]) {
                    editor.set_jump_markers(markers);
                }
            }
            self.say(format!("{} references, going to the first", places.len()));
            if !self.references.is_empty() {
                self.select_reference(0);
                return;
            }
        }
        if places.len() > 1 {
            self.picker = Some(Picker::locations(
                &mut self.ui,
                &self.tooling,
                &self.widgets,
                places,
                encoding,
            ));
            return;
        }
        match self.tooling.document_at(&first.path) {
            Some(id) => {
                let doc = self
                    .ui
                    .get::<CodeEditor>(self.widgets[&id])
                    .unwrap()
                    .document();
                match (
                    horizon::ui::tooling::checked_position(doc, first.range.start, encoding),
                    horizon::ui::tooling::checked_position(doc, first.range.end, encoding),
                ) {
                    (Ok(start), Ok(end)) if start <= end => self.reveal(id, start),
                    _ => self.say("Invalid server location"),
                }
            }
            None => self.say(format!(
                "{}:{} is not open",
                first.path,
                first.range.start.line.saturating_add(1)
            )),
        }
    }

    fn close_picker(&mut self) {
        if let Some(p) = self.picker.take() {
            p.close(&mut self.ui);
        }
    }

    fn list_actions(&mut self, route: Option<String>, actions: Vec<ToolingCodeAction>) {
        self.close_picker();
        self.listed = actions.into_iter().map(|a| (route.clone(), a)).collect();
        if self.listed.is_empty() {
            self.say("No code actions");
            return;
        }
        self.picker = Some(Picker::actions(&mut self.ui, &self.widgets, &self.listed));
        self.say(format!(
            "{} actions. Filter, then Enter or click. Escape cancels.",
            self.listed.len()
        ));
    }

    fn debug_event(&mut self, event: DebugUiEvent) {
        match event {
            DebugUiEvent::State(state) => self.debugger.state_changed(&self.tooling, state),
            DebugUiEvent::Stopped => self.program_stopped(),
            DebugUiEvent::Continued => self.stopped = StoppedText::default(),
            DebugUiEvent::Ended { exit_code, why } => {
                self.stopped = StoppedText::default();
                self.debugger.ended();
                // The session stays, with its output, until F5 or Ctrl+Shift+F5 starts another
                // over it: nothing is relaunched by itself
                self.say(format!(
                    "program ended ({exit_code}) {why} - F5 or Ctrl+Shift+F5 starts again"
                ));
            }
            DebugUiEvent::Revealed { document, line } => {
                self.reveal(document, TextPosition::new(line as usize, 0))
            }
            DebugUiEvent::BreakpointsChanged => self.breakpoints_changed(),
            DebugUiEvent::Answer { ticket, answer } => self.debug_answer(ticket, answer),
        }
    }

    fn program_stopped(&mut self) {
        let Some(debug) = self.tooling.debug_mut() else {
            return;
        };
        let (reason, frames, first) = match &debug.view().stopped {
            Some(stopped) => (
                stopped.reason.clone(),
                stack_lines(&stopped.frames),
                stopped.frames.first().map(|frame| frame.id),
            ),
            None => return,
        };
        // inspect_on_stop already asks for the top frame. The view owns its answer.
        self.stopped = StoppedText {
            stack: frames,
            variables: Vec::new(),
            awaiting_scope: first.is_some(),
            inside: None,
        };
        let place = self
            .tooling
            .debug()
            .and_then(|debug| debug.executing())
            .map(|at| format!(" - {}", executing_text(&at)))
            .unwrap_or_default();
        self.say(format!("stopped: {reason}{place}"));
    }

    fn inspect_scope(&mut self) {
        if !self.stopped.awaiting_scope {
            return;
        }
        let Some(debug) = self.tooling.debug_mut() else {
            return;
        };
        let Some(scope) = debug.view().scopes.iter().find(|s| s.reference > 0) else {
            return;
        };
        let reference = scope.reference;
        self.stopped.awaiting_scope = false;
        match debug.variables(reference, false) {
            Ok(ticket) => self.stopped.inside = Some(ticket),
            Err(error) => self.say(format!("variables: {error:?}")),
        }
    }

    fn debug_answer(&mut self, ticket: Ticket, answer: horizon::tooling::DebugAnswer) {
        use horizon::tooling::DebugAnswer;
        match answer {
            DebugAnswer::Variables(variables) if self.stopped.inside == Some(ticket) => {
                self.stopped.inside = None;
                self.stopped.variables = variable_lines(&variables);
            }
            DebugAnswer::Failed(why) => self.say(format!("debugger: {why}")),
            _ => {}
        }
    }

    fn breakpoints_changed(&mut self) {
        let Some(debug) = self.tooling.debug() else {
            return;
        };
        let refused: Vec<String> = debug
            .view()
            .breakpoints
            .iter()
            .flat_map(|(path, found)| {
                found
                    .iter()
                    .filter(|status| !status.verified)
                    .map(move |status| match &status.message {
                        Some(message) => {
                            format!("{path}:{} {message}", status.requested_line + 1)
                        }
                        None => format!("{path}:{} not bound", status.requested_line + 1),
                    })
            })
            .collect();
        for line in refused {
            self.say(format!("breakpoint {line}"));
        }
    }

    /// A press in the dialog, if the action is one: Start or Cancel, or Enter in a box.
    fn dialog_action(&mut self, source: WidgetId, action: &Action) -> bool {
        if let Some(pick) = self
            .picker
            .as_ref()
            .and_then(|p| p.outcome(&self.ui, &self.widgets, source, action))
        {
            self.picker_consumed = true;
            self.close_picker();
            match pick {
                Pick::Location(id, at, version) => {
                    if let Some(index) =
                        self.references.iter().position(|r| *r == (id, at, version))
                    {
                        self.select_reference(index);
                    } else {
                        self.reveal(id, at);
                    }
                }
                Pick::Action(i) => self.apply_listed(i),
                Pick::Cancel => self.listed.clear(),
                Pick::Stale => self.say("The document changed. Request fresh locations."),
            }
            return true;
        }
        let Some(outcome) = self
            .dialog
            .as_ref()
            .and_then(|dialog| dialog.outcome(source, action))
        else {
            return false;
        };
        self.dialog_outcome(outcome);
        true
    }

    fn handle_action(&mut self, source: WidgetId, action: Action, commands: &mut SceneCommands) {
        if self.dialog_action(source, &action) {
            return;
        }
        if let Action::Custom(tag) = action {
            if Some(source) == self.title_bar {
                match tag.as_str() {
                    window_action::DRAG => commands.drag_window(),
                    window_action::MINIMIZE => commands.set_minimized(true),
                    window_action::MAXIMIZE => commands.set_maximized(true),
                    window_action::RESTORE => commands.set_maximized(false),
                    window_action::CLOSE => commands.exit(),
                    _ => {}
                }
            }
        }
    }
}

impl Scene for EditorToolsScene {
    fn initialize(&mut self, c: &mut SceneContext<'_>) {
        self.build_ui();
        self.fit_layout(c.viewport);
    }

    fn update(&mut self, c: &mut SceneContext<'_>, dt: f32) {
        if self.options.quit_after > 0.0 {
            self.elapsed += dt;
            if self.elapsed >= self.options.quit_after {
                c.exit();
                return;
            }
        }
        self.fit_layout(c.viewport);
        c.update_ui(&mut self.ui, dt);

        let actions: Vec<_> = self.ui.drain_actions().into_iter().collect();
        for (source, action) in actions {
            self.handle_action(source, action, c.commands);
        }

        self.tick(c.input, (c.time * 1000.0) as u64);
    }

    fn draw(&mut self, _c: &mut SceneContext<'_>, f: &mut Frame) {
        f.clear_color = Theme::dark().background;
        f.draw_ui(&mut self.ui);
    }

    fn close_requested(&mut self, _c: &mut SceneContext<'_>) -> bool {
        self.shutdown();
        true
    }
}

/// The links to servers and adapters this host has. A page that reaches a language server or a
/// debug adapter over a WebSocket or in a worker offers each here, as a `MessageLink`, and Start then
/// connects it. This example has none: in a browser Start says that nothing is connected.
fn host_links() -> Links {
    Links::default()
}

fn main() -> Result<(), horizon::RunError> {
    let current = std::env::current_dir().unwrap_or_default();
    let options = match args::parse(std::env::args().skip(1), current) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return Ok(());
        }
    };
    let quit_after = options.quit_after;
    let mut config = EngineConfig::new("Horizon Editor Tools", 1280, 760);
    if quit_after <= 0.0 {
        config = config.application();
    }
    config.window.decorations = false;
    config.window.resizable = true;
    config.window.vsync = true;
    config.clear_color = Theme::dark().background;
    GameEngine::new(config).run(EditorToolsScene::new(options, host_links()))
}

/// The example's own frame driven by real input and real programs, opt in with `--ignored`. Nothing is
/// simulated: the scene is built from a real command line, keys and mouse go through [`Ui::update`]
/// and the focused editors, the dialog is pressed with the mouse, the language server and the debug
/// adapter are the installed programs, and what is asserted is what the editors and the panel show.
///
/// `HORIZON_LIVE_PROJECT` is the disposable project (`Program.cs`, `Greeter.cs`, built to
/// `bin/Debug/net10.0/Greeter.dll`), `HORIZON_LSP` is csharp-ls and `HORIZON_DAP` is netcoredbg.
/// No window is opened.
#[cfg(test)]
mod live {
    use super::*;
    use std::time::{Duration, Instant};

    fn viewport() -> Rect {
        Rect::new(0.0, 0.0, 1280.0, 760.0)
    }

    struct Rig {
        scene: EditorToolsScene,
        input: InputState,
        started: Instant,
        greeter: DocumentId,
        entry: DocumentId,
    }

    fn variable(name: &str) -> String {
        std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
    }

    impl Rig {
        fn new(extra: &[&str]) -> Self {
            let project = std::path::PathBuf::from(variable("HORIZON_LIVE_PROJECT"));
            let mut args: Vec<String> = vec!["--root".into(), project.to_string_lossy().into()];
            args.extend(extra.iter().map(|arg| arg.to_string()));
            args.push(project.join("Program.cs").to_string_lossy().into());
            args.push(project.join("Greeter.cs").to_string_lossy().into());
            let options = args::parse(args, project.clone()).expect("the command line parses");
            let mut scene = EditorToolsScene::new(options, Links::default());
            scene.build_ui();
            let entry = scene.order[0];
            let greeter = scene.order[1];
            let mut rig = Self {
                scene,
                input: InputState::default(),
                started: Instant::now(),
                greeter,
                entry,
            };
            rig.frame();
            rig
        }

        /// One frame as the scene's own update does it, with the input given so far.
        fn frame(&mut self) {
            self.scene.fit_layout(viewport());
            self.scene.ui.update(&self.input, viewport(), 0.016);
            let actions: Vec<_> = self.scene.ui.drain_actions().into_iter().collect();
            for (source, action) in actions {
                self.scene.dialog_action(source, &action);
            }
            let now = self.started.elapsed().as_millis() as u64;
            self.scene.tick(&self.input, now);
            self.input.end_frame();
        }

        /// Frames for a while, so what runs elsewhere has time to arrive.
        fn wait(&mut self, what: &str, seconds: u64, mut done: impl FnMut(&mut Self) -> bool) {
            let end = Instant::now() + Duration::from_secs(seconds);
            while Instant::now() < end {
                self.frame();
                if done(self) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!(
                "timed out waiting for {what}\nlog:\n{}\ndebugger panel:\n{}\nstack {:?}, variables {:?}, scopes {:?}, variables asked {:?}, the session's scopes {:?}",
                self.scene.log.text(60),
                self.scene.debug_text(),
                self.scene.stopped.stack,
                self.scene.stopped.variables,
                self.scene.stopped.awaiting_scope,
                self.scene.stopped.inside,
                self.scene
                    .tooling
                    .debug()
                    .map(|debug| debug.view().scopes.clone()),
            );
        }

        /// Presses the keys together, one frame, and lets go, one frame.
        fn press(&mut self, keys: &[Key]) {
            for key in keys {
                self.input.push(InputEvent::key(*key, true));
            }
            self.frame();
            for key in keys.iter().rev() {
                self.input.push(InputEvent::key(*key, false));
            }
            self.frame();
        }

        fn type_text(&mut self, text: &str) {
            for character in text.chars() {
                self.input.push(InputEvent::Text(character.to_string()));
                self.frame();
            }
        }

        /// A click of the left button in the middle of a widget.
        fn click(&mut self, widget: WidgetId) {
            let bounds = self
                .scene
                .ui
                .bounds(widget)
                .expect("the widget is laid out");
            let at = vec2(
                bounds.x + bounds.width / 2.0,
                bounds.y + bounds.height / 2.0,
            );
            self.input.push(InputEvent::moved(at));
            self.frame();
            self.input
                .push(InputEvent::mouse(MouseButton::Left, true, at));
            self.frame();
            self.input
                .push(InputEvent::mouse(MouseButton::Left, false, at));
            self.frame();
        }

        fn editor(&self, id: DocumentId) -> &CodeEditor {
            let widget = self.scene.widgets[&id];
            self.scene.ui.get::<CodeEditor>(widget).unwrap()
        }

        fn text(&self, id: DocumentId) -> String {
            self.editor(id).document().text()
        }

        /// Puts the caret on the first place of `needle` in the document, `into` bytes into it, and
        /// gives the editor the focus.
        fn caret_at(&mut self, id: DocumentId, needle: &str, into: usize) {
            let text = self.text(id);
            let offset = text
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} is in {text}"));
            let before = &text[..offset + into];
            let line = before.matches('\n').count();
            let column = before.len() - before.rfind('\n').map_or(0, |at| at + 1);
            let widget = self.scene.widgets[&id];
            let editor = self.scene.ui.get_mut::<CodeEditor>(widget).unwrap();
            editor
                .document_mut()
                .move_to(TextPosition::new(line, column), false);
            self.scene.focus(id);
            self.frame();
        }

        fn log(&self) -> String {
            self.scene.log.text(MOST_LOG_LINES)
        }

        fn lines(&self, id: DocumentId) -> Vec<String> {
            self.text(id).lines().map(str::to_owned).collect()
        }

        /// What Start of the dialog does, by the mouse.
        fn start_from_dialog(&mut self, keys: &[Key]) {
            self.press(keys);
            let start = self
                .scene
                .dialog
                .as_ref()
                .expect("the key opened the dialog")
                .start_button();
            self.click(start);
            assert!(
                self.scene.dialog.is_none(),
                "Start closed the dialog: {}",
                self.log()
            );
        }
    }

    fn open_server_dialog() -> [Key; 3] {
        [Key::ControlLeft, Key::ShiftLeft, Key::L]
    }

    #[test]
    #[ignore = "starts the installed csharp-ls on a disposable project, set HORIZON_LIVE_PROJECT and HORIZON_LSP"]
    fn live_language_workflow_with_csharp_ls() {
        let server = variable("HORIZON_LSP");
        let mut rig = Rig::new(&[
            "--lsp",
            &server,
            "--lsp-language",
            "csharp",
            "--lsp-extensions",
            ".cs",
            "--rename",
            "Welcome",
        ]);
        let (entry, greeter) = (rig.entry, rig.greeter);

        // Nothing started by being on the command line
        assert!(!rig.scene.servers.any_running());
        rig.start_from_dialog(&open_server_dialog());
        rig.wait("the server to be ready", 60, |rig| {
            rig.log().contains("ready")
        });
        // It lints only .cs files, so it is a routed server and takes both files
        assert_eq!(rig.scene.focused_server().as_deref(), Some("csharp-ls"));
        assert_eq!(
            rig.scene
                .tooling
                .server_of(rig.scene.tooling.path_of(greeter).unwrap()),
            Some("csharp-ls")
        );

        // F1 on the call: the editor shows what the server says
        rig.caret_at(entry, "Greet(", 2);
        let mut hovered = String::new();
        let mut asked = 0;
        rig.wait("hover content", 90, |rig| {
            if rig.editor(entry).services().hover().is_none() && asked % 50 == 0 {
                rig.press(&[Key::F1]);
            }
            asked += 1;
            match rig.editor(entry).services().hover() {
                Some(info) => {
                    hovered = info.contents.clone();
                    true
                }
                None => false,
            }
        });
        assert!(hovered.contains("Greet"), "hover said: {hovered}");

        // F12 on the call goes to the method in the other file
        rig.caret_at(entry, "Greet(", 2);
        rig.press(&[Key::F12]);
        rig.wait("the definition", 30, |rig| {
            rig.scene.current() == Some(greeter)
        });
        let at = rig.editor(greeter).caret_position();
        assert_eq!(
            rig.lines(greeter)[at.line].trim(),
            "public static string Greet(string name)"
        );

        // Shift+F12 lists the references: the declaration and the call
        rig.press(&[Key::ShiftLeft, Key::F12]);
        rig.wait("the references", 30, |rig| {
            rig.log().contains("references, going to the first")
        });
        let log = rig.log();
        let count: usize = log
            .lines()
            .rev()
            .find_map(|line| line.strip_suffix(" references, going to the first"))
            .and_then(|n| n.parse().ok())
            .expect("a count of references");
        assert!(count >= 2, "references: {log}");
        for id in [entry, greeter] {
            assert!(!rig.editor(id).jump_markers().is_empty());
        }
        let initial = rig.scene.current();
        rig.press(&[Key::ControlLeft, Key::F8]);
        assert!(rig.scene.picker.is_some());
        rig.press(&[Key::Down]);
        rig.press(&[Key::Enter]);
        assert!(rig.scene.picker.is_none());
        assert_ne!(rig.scene.current(), initial);
        rig.press(&[Key::ShiftLeft, Key::F8]);
        assert_eq!(rig.scene.current(), initial);
        rig.press(&[Key::F8]);
        assert_ne!(rig.scene.current(), initial);
        rig.press(&[Key::ShiftLeft, Key::F8]);
        assert_eq!(rig.scene.current(), initial);
        rig.press(&[Key::Escape]);
        for id in [entry, greeter] {
            assert!(rig.editor(id).jump_markers().is_empty());
        }

        // Typing in the editor reaches the server, and a completion is accepted with Enter
        rig.scene.focus(entry);
        let widget = rig.scene.widgets[&entry];
        let last = rig.lines(entry).len();
        rig.scene
            .ui
            .get_mut::<CodeEditor>(widget)
            .unwrap()
            .document_mut()
            .move_to(TextPosition::new(last, 0), false);
        let told_before = rig
            .scene
            .tooling
            .language_for("csharp-ls")
            .and_then(|language| language.synced_version(entry));
        assert!(told_before.is_some(), "the file was opened in the server");
        rig.press(&[Key::Enter]);
        rig.type_text("var again = Greeter.Gr");
        rig.press(&[Key::ControlLeft, Key::Space]);
        rig.wait("completions that offer Greet", 60, |rig| {
            rig.editor(entry)
                .services()
                .completions()
                .iter()
                .any(|item| item.label == "Greet")
        });
        let index = rig
            .editor(entry)
            .services()
            .completions()
            .iter()
            .position(|item| item.label == "Greet")
            .unwrap();
        for _ in 0..index {
            rig.press(&[Key::Down]);
        }
        rig.press(&[Key::Enter]);
        assert!(
            rig.text(entry).contains("var again = Greeter.Greet"),
            "accepted into: {}",
            rig.text(entry)
        );
        // The server was told of the new text: its version of the document went up
        rig.wait("the server to be told of the typing", 30, |rig| {
            let told = rig
                .scene
                .tooling
                .language_for("csharp-ls")
                .and_then(|language| language.synced_version(entry));
            told > told_before
                && rig
                    .scene
                    .file_status()
                    .contains(&format!("csharp-ls v{}", told.unwrap()))
        });

        // F2: the rename reaches both open files
        rig.caret_at(greeter, "Greet(", 2);
        rig.press(&[Key::F2]);
        rig.wait("the rename", 60, |rig| {
            rig.log().contains("renamed in") || rig.log().contains("rename:")
        });
        assert!(
            rig.log().contains("renamed in 2 open file(s)"),
            "{}",
            rig.log()
        );
        assert!(rig.text(greeter).contains("string Welcome(string name)"));
        assert!(rig.text(entry).contains("Greeter.Welcome(\"horizon\")"));
        assert!(rig.text(entry).contains("var again = Greeter.Welcome"));

        // Ctrl+Shift+K stops the server, the same as closing does
        rig.press(&[Key::ControlLeft, Key::ShiftLeft, Key::K]);
        assert!(!rig.scene.servers.any_running(), "{}", rig.log());
        rig.scene.shutdown();
    }

    #[test]
    #[ignore = "starts the installed netcoredbg on a disposable program, set HORIZON_LIVE_PROJECT and HORIZON_DAP"]
    fn live_debug_workflow_with_netcoredbg() {
        let adapter = variable("HORIZON_DAP");
        let program = format!(
            "{}/bin/Debug/net10.0/Greeter.dll",
            variable("HORIZON_LIVE_PROJECT").replace('\\', "/")
        );
        let mut rig = Rig::new(&[
            "--dap",
            &adapter,
            "--dap-arg",
            "--interpreter=vscode",
            "--program",
            &program,
        ]);
        let (entry, greeter) = (rig.entry, rig.greeter);

        // F9 on `var prefix`, which is line 7 as people count
        rig.caret_at(greeter, "var prefix", 0);
        rig.press(&[Key::F9]);
        assert!(rig.log().contains("breakpoint on line 7"), "{}", rig.log());
        assert_eq!(rig.editor(greeter).services().breakpoints().len(), 1);

        // F5 opens the dialog and its Launch button starts the session
        assert!(rig.scene.tooling.debug().is_none());
        rig.start_from_dialog(&[Key::F5]);
        rig.wait("the program to stop at the breakpoint", 60, |rig| {
            rig.scene
                .tooling
                .debug()
                .is_some_and(|debug| debug.view().stopped.is_some())
        });
        let at = rig.scene.tooling.debug().unwrap().executing().unwrap();
        assert!(at.path.ends_with("Greeter.cs"), "{at:?}");
        assert_eq!(at.line, 6);
        assert_eq!(at.document, Some(greeter));
        rig.frame();
        assert_eq!(rig.editor(greeter).execution_line(), Some(6));
        assert_eq!(rig.editor(entry).execution_line(), None);
        assert!(rig.log().contains("stopped: breakpoint"), "{}", rig.log());
        rig.wait("the stack and the variables of the stop", 30, |rig| {
            !rig.scene.stopped.stack.is_empty() && !rig.scene.stopped.variables.is_empty()
        });
        assert!(
            rig.scene.stopped.stack[0].contains("Greet"),
            "{:?}",
            rig.scene.stopped.stack
        );
        assert!(
            rig.scene.stopped.stack[0].contains("Greeter.cs:7"),
            "{:?}",
            rig.scene.stopped.stack
        );
        assert!(
            rig.scene
                .stopped
                .variables
                .iter()
                .any(|line| line.contains("name = \"horizon\"")),
            "{:?}",
            rig.scene.stopped.variables
        );

        // F10 steps to the next line: the marker and the variables move with it
        rig.press(&[Key::F10]);
        rig.wait("the step over", 30, |rig| {
            rig.editor(greeter).execution_line() == Some(7)
                && rig
                    .scene
                    .stopped
                    .variables
                    .iter()
                    .any(|line| line.contains("prefix = \"Hello, \""))
        });
        rig.press(&[Key::F10]);
        rig.wait("the second step over", 30, |rig| {
            rig.editor(greeter).execution_line() == Some(8)
                && rig
                    .scene
                    .stopped
                    .variables
                    .iter()
                    .any(|line| line.contains("text = \"Hello, horizon\""))
        });

        // Shift+F11 leaves the method: the marker is in the other file
        rig.press(&[Key::ShiftLeft, Key::F11]);
        rig.wait("the step out", 30, |rig| {
            rig.editor(entry).execution_line().is_some()
        });
        assert_eq!(rig.editor(greeter).execution_line(), None);
        assert_eq!(rig.editor(entry).execution_line(), Some(2));

        // F5 continues to the end: nothing is stopped, the program wrote its line and ended
        rig.press(&[Key::F5]);
        rig.wait("the program to end", 30, |rig| {
            rig.log().contains("program ended (0)")
        });
        assert_eq!(rig.editor(entry).execution_line(), None);
        let output: String = rig
            .scene
            .tooling
            .debug()
            .unwrap()
            .view()
            .output
            .iter()
            .map(|line| line.text.clone())
            .collect();
        assert!(output.contains("Hello, horizon"), "output: {output}");

        // Shift+F5 lets go of the session that ended
        rig.press(&[Key::ShiftLeft, Key::F5]);
        rig.scene.shutdown();
        rig.frame();
        assert!(rig.scene.tooling.debug().is_none());
    }
}
