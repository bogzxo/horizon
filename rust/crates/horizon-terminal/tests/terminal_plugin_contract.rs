//! The terminal object of a plugin against a host with real state: a `TerminalHostCore` with its commands, profiles,
//! history and settings, and an application whose tabs are real in-memory terminals. Each test says what a call did to
//! them, or why it refused.
#![cfg(feature = "hidl")]

use std::path::{Path, PathBuf};

use horizon_hidl::Value;
use horizon_terminal::Terminal;
use horizon_terminal::hidl::host_api::spec;
use horizon_terminal::hidl::{
    BlockInfo, Direction, HostError, MemorySettings, SplitKind, TerminalHostCore,
    TerminalHostOptions, TerminalPanel, TerminalView, TuiPlace, TuiTarget,
};
use horizon_terminal::profiles::{ProfileSet, TerminalProfile};

fn s(text: &str) -> Value {
    Value::String(text.to_owned())
}

fn n(number: f64) -> Value {
    Value::Number(number)
}

/// One tab of the application: a terminal that has been fed text, and a record of what was typed into it.
struct Tab {
    title: String,
    terminal: Terminal,
    sent: Vec<String>,
    typed: String,
    selected: String,
    blocks: Vec<(BlockInfo, String)>,
    scrolled: Vec<String>,
    found: String,
    panes: usize,
    pane_name: String,
    profile: String,
}

impl Tab {
    fn new(title: &str, profile: &str) -> Self {
        Self {
            title: title.to_owned(),
            terminal: Terminal::new(30, 5),
            sent: Vec::new(),
            typed: String::new(),
            selected: String::new(),
            blocks: Vec::new(),
            scrolled: Vec::new(),
            found: String::new(),
            panes: 1,
            pane_name: String::new(),
            profile: profile.to_owned(),
        }
    }
}

impl TerminalView for Tab {
    fn send(&mut self, text: &str) {
        self.sent.push(text.to_owned());
        for c in text.chars() {
            match c {
                '\u{7f}' => {
                    self.typed.pop();
                }
                '\r' => self.typed.clear(),
                c => self.typed.push(c),
            }
        }
    }
    fn feed(&mut self, text: &str) {
        self.terminal.feed_str(text);
    }
    fn screen_text(&self) -> String {
        self.terminal.all_text()
    }
    fn selection(&self) -> String {
        self.selected.clone()
    }
    fn title(&self) -> String {
        self.terminal.title().to_owned()
    }
    fn columns(&self) -> usize {
        self.terminal.cols()
    }
    fn rows(&self) -> usize {
        self.terminal.rows()
    }
    fn running(&self) -> bool {
        true
    }
    fn folder(&self) -> String {
        "C:/work".to_owned()
    }
    fn profile_id(&self) -> String {
        self.profile.clone()
    }
    fn pane_title(&self) -> String {
        if self.pane_name.is_empty() { self.title.clone() } else { self.pane_name.clone() }
    }
    fn typed_line(&self) -> Result<String, HostError> {
        Ok(self.typed.clone())
    }
    fn blocks(&self) -> Result<Vec<BlockInfo>, HostError> {
        Ok(self.blocks.iter().map(|(b, _)| b.clone()).collect())
    }
    fn output_of(&self, index: usize) -> Result<String, HostError> {
        Ok(self.blocks.get(index).map(|(_, o)| o.clone()).unwrap_or_default())
    }
    fn select_output(&mut self, index: usize) -> Result<bool, HostError> {
        let out = self.output_of(index)?;
        self.selected = out.clone();
        Ok(!out.is_empty())
    }
    fn scroll_to_block(&mut self, index: usize) -> Result<(), HostError> {
        self.scrolled.push(format!("block {index}"));
        Ok(())
    }
    fn jump_command(&mut self, direction: i32) -> Result<bool, HostError> {
        self.scrolled.push(format!("jump {direction}"));
        Ok(!self.blocks.is_empty())
    }
    fn scroll(&mut self, rows: i32) -> Result<(), HostError> {
        self.scrolled.push(format!("scroll {rows}"));
        Ok(())
    }
    fn scroll_to_end(&mut self, top: bool) -> Result<(), HostError> {
        self.scrolled.push(if top { "top" } else { "bottom" }.to_owned());
        Ok(())
    }
    fn find(&mut self, text: &str) -> Result<usize, HostError> {
        self.found = text.to_owned();
        Ok(self.terminal.all_text().matches(text).count())
    }
    fn find_next(&mut self, direction: i32) -> Result<bool, HostError> {
        self.scrolled.push(format!("find {direction}"));
        Ok(true)
    }
    fn find_clear(&mut self) -> Result<(), HostError> {
        self.found.clear();
        Ok(())
    }
    fn finding(&self) -> String {
        self.found.clone()
    }
}

/// An application with tabs and, optionally, somewhere to show a list.
#[derive(Default)]
struct App {
    tabs: Vec<Tab>,
    current: usize,
    said: Vec<String>,
    notified: Vec<(String, bool)>,
    asked: Vec<(u64, String, Vec<String>)>,
    questions: Vec<(u64, String, String)>,
    opened: Vec<(PathBuf, usize)>,
    clipboard: String,
    tuis: Vec<(TuiTarget, TuiPlace)>,
    zoomed: Vec<f32>,
    /// Whether it has a way to show lists and questions, a status bar and an editor.
    ui: bool,
    broadcasting: bool,
}

impl App {
    fn with_ui() -> Self {
        let mut app = Self { ui: true, ..Self::default() };
        app.tabs.push(Tab::new("main", "pwsh"));
        app.tabs.push(Tab::new("logs", "bash"));
        app
    }

    fn bare() -> Self {
        let mut app = Self::default();
        app.tabs.push(Tab::new("main", "pwsh"));
        app
    }
}

impl TerminalPanel for App {
    fn tab_titles(&self) -> Vec<String> {
        self.tabs.iter().map(|t| t.title.clone()).collect()
    }
    fn current_tab(&self) -> Option<usize> {
        (!self.tabs.is_empty()).then_some(self.current)
    }
    fn new_tab(&mut self, profile: Option<&TerminalProfile>, folder: Option<&str>) -> Result<usize, HostError> {
        let name = profile.map_or("shell".to_owned(), |p| p.name.clone());
        let mut tab = Tab::new(&name, profile.map_or("", |p| p.id.as_str()));
        if let Some(folder) = folder {
            tab.terminal.feed_str(&format!("in {folder}"));
        }
        self.tabs.push(tab);
        self.current = self.tabs.len() - 1;
        Ok(self.current)
    }
    fn close_tab(&mut self, index: usize) -> Result<(), HostError> {
        self.tabs.remove(index);
        self.current = self.current.min(self.tabs.len().saturating_sub(1));
        Ok(())
    }
    fn select_tab(&mut self, index: usize) -> Result<(), HostError> {
        self.current = index;
        Ok(())
    }
    fn focused_view(&mut self) -> Option<&mut dyn TerminalView> {
        self.tabs.get_mut(self.current).map(|t| t as &mut dyn TerminalView)
    }
    fn rename_tab(&mut self, index: usize, title: &str) -> Result<(), HostError> {
        self.tabs[index].title = title.to_owned();
        Ok(())
    }
    fn move_tab(&mut self, index: usize, to: usize) -> Result<(), HostError> {
        let tab = self.tabs.remove(index);
        self.tabs.insert(to, tab);
        self.current = to;
        Ok(())
    }
    fn pane_count(&self) -> usize {
        self.tabs.get(self.current).map_or(0, |t| t.panes)
    }
    fn split(&mut self, _kind: SplitKind, _profile: Option<&TerminalProfile>) -> Result<bool, HostError> {
        let tab = &mut self.tabs[self.current];
        tab.panes += 1;
        // The new pane has the focus, so the test keeps it as a second terminal in the strip's place
        let mut pane = Tab::new("split", &tab.profile);
        pane.panes = tab.panes;
        self.tabs.insert(self.current + 1, pane);
        self.current += 1;
        Ok(true)
    }
    fn focus_neighbour(&mut self, direction: Direction) -> Result<bool, HostError> {
        match direction {
            Direction::Left if self.current > 0 => {
                self.current -= 1;
                Ok(true)
            }
            Direction::Right if self.current + 1 < self.tabs.len() => {
                self.current += 1;
                Ok(true)
            }
            _ => Ok(false),
        }
    }
    fn rename_pane(&mut self, name: &str) -> Result<(), HostError> {
        self.tabs[self.current].pane_name = name.to_owned();
        Ok(())
    }
    fn toggle_broadcast(&mut self) -> Result<bool, HostError> {
        self.broadcasting = !self.broadcasting;
        Ok(self.broadcasting)
    }
    fn run_tui(&mut self, target: &TuiTarget, place: TuiPlace) -> Result<(), HostError> {
        self.tuis.push((target.clone(), place));
        Ok(())
    }
    fn open_file(&mut self, path: &Path, line: usize) -> Result<(), HostError> {
        if !self.ui {
            return Err(HostError::unsupported("this program has no editor"));
        }
        self.opened.push((path.to_path_buf(), line));
        Ok(())
    }
    fn choose(&mut self, id: u64, title: &str, _message: &str, items: &[String]) -> Result<(), HostError> {
        if !self.ui {
            return Err(HostError::unsupported("this program shows no lists"));
        }
        self.asked.push((id, title.to_owned(), items.to_vec()));
        Ok(())
    }
    fn ask_text(&mut self, id: u64, title: &str, _message: &str, initial: &str) -> Result<(), HostError> {
        if !self.ui {
            return Err(HostError::unsupported("this program asks for no text"));
        }
        self.questions.push((id, title.to_owned(), initial.to_owned()));
        Ok(())
    }
    fn copy_text(&mut self, text: &str) -> Result<(), HostError> {
        self.clipboard = text.to_owned();
        Ok(())
    }
    fn zoom(&mut self, steps: f32) -> Result<(), HostError> {
        self.zoomed.push(steps);
        Ok(())
    }
    fn say(&mut self, text: &str) -> Result<(), HostError> {
        if !self.ui {
            return Err(HostError::unsupported("no status bar"));
        }
        self.said.push(text.to_owned());
        Ok(())
    }
    fn notify(&mut self, text: &str, error: bool) -> Result<(), HostError> {
        if !self.ui {
            return Err(HostError::unsupported("no cards"));
        }
        self.notified.push((text.to_owned(), error));
        Ok(())
    }
}

fn core_with(options: TerminalHostOptions) -> TerminalHostCore {
    let mut profiles = ProfileSet::new();
    profiles.add(TerminalProfile::new("PowerShell", "pwsh").with_id("pwsh"));
    profiles.add(TerminalProfile::new("Bash", "bash").with_id("bash"));
    let settings = MemorySettings::new()
        .with("profile", s("pwsh"))
        .with("highlight_output", Value::Bool(true))
        .with("text_scale", n(0.16));
    TerminalHostCore::new(options, Box::new(settings), profiles)
}

fn core() -> TerminalHostCore {
    core_with(TerminalHostOptions { name: "test-host".to_owned(), version: "1.2.3".to_owned(), ..Default::default() })
}

fn call(core: &mut TerminalHostCore, app: &mut App, member: &str, args: &[Value]) -> Result<Value, HostError> {
    core.call("", member, args, app)
}

fn ok(core: &mut TerminalHostCore, app: &mut App, member: &str, args: &[Value]) -> Value {
    match call(core, app, member, args) {
        Ok(value) => value,
        Err(error) => panic!("{member} failed: {error:?}"),
    }
}

fn refused(core: &mut TerminalHostCore, app: &mut App, member: &str, args: &[Value]) -> HostError {
    match call(core, app, member, args) {
        Ok(value) => panic!("{member} was meant to be refused, it answered {value:?}"),
        Err(error) => error,
    }
}

fn load(core: &mut TerminalHostCore, app: &mut App, name: &str, source: &str) {
    assert!(
        core.load_plugin_source(format!("plugins/{name}"), source, app),
        "{:?}",
        core.plugins().iter().find(|p| p.id() == name).and_then(|p| p.failed())
    );
}

// ----- The table

#[test]
fn the_table_lists_every_member_of_the_csharp_terminal_object() {
    assert_eq!(spec::CORE_FUNCTIONS.len(), 61);
    assert_eq!(spec::BLOCK_FUNCTIONS.len(), 15);
    assert_eq!(spec::CONSTANTS.len(), 4);
    assert_eq!(spec::names().count(), 80);
    let mut names: Vec<&str> = spec::names().collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 80, "a name is in the table twice");
    for function in spec::functions() {
        assert!(!function.help.trim().is_empty(), "{} has no help", function.name);
    }
    assert!(horizon_terminal::hidl::HOOKS.iter().any(|hook| hook.0 == "on_line"));
    for name in ["command", "new_tab", "split", "tui", "problem_matcher", "output_rule", "every_tick", "broadcast", "put_on_prompt"] {
        assert!(spec::function(name).is_some(), "{name}");
    }
}

#[test]
fn a_plugin_reads_what_the_host_is_and_where_it_is() {
    let mut core = core();
    let mut app = App::with_ui();
    load(
        &mut core,
        &mut app,
        "who",
        "terminal.say(terminal.host + \" \" + terminal.version + \" \" + terminal.platform + \" \" + terminal.plugin_folder)",
    );
    assert_eq!(
        app.said,
        [format!("test-host 1.2.3 {} plugins/who", horizon_terminal::hidl::host_api::platform())]
    );
}

#[test]
fn every_function_of_the_table_is_on_the_object_a_plugin_gets() {
    let mut core = core();
    let mut app = App::with_ui();
    let mut script = String::from("let names = [");
    for function in spec::functions() {
        script.push_str(&format!("\"{}\", ", function.name));
    }
    script.push_str("]\nlet missing = 0\n");
    for function in spec::functions() {
        script.push_str(&format!("if (terminal.{} == null) {{ missing = missing + 1 }}\n", function.name));
    }
    script.push_str("terminal.say(\"checked\")\nterminal.set_setting(\"text_scale\", missing)\n");
    load(&mut core, &mut app, "names", &script);
    assert_eq!(app.said, ["checked"]);
    assert_eq!(core.settings().get("text_scale"), Some(n(0.0)));
}

#[test]
fn a_member_that_is_not_in_the_table_is_unknown_and_too_many_arguments_are_refused() {
    let mut core = core();
    let mut app = App::with_ui();
    assert!(matches!(refused(&mut core, &mut app, "format_disk", &[]), HostError::Unknown(_)));
    assert!(matches!(refused(&mut core, &mut app, "tab", &[n(1.0)]), HostError::BadArguments(_)));
}

// ----- Tabs and panes

#[test]
fn tabs_are_opened_picked_renamed_moved_and_closed_on_the_application() {
    let mut core = core();
    let mut app = App::with_ui();
    assert_eq!(ok(&mut core, &mut app, "tabs", &[]), Value::Array(vec![s("main"), s("logs")]));
    assert_eq!(ok(&mut core, &mut app, "tab", &[]), n(0.0));

    // A tab of a profile by its id, opened in a folder, and which one it is
    assert_eq!(ok(&mut core, &mut app, "new_tab", &[s("bash"), s("C:/src")]), n(2.0));
    assert_eq!(app.tabs[2].title, "Bash");
    assert_eq!(app.tabs[2].profile, "bash");
    assert!(app.tabs[2].terminal.all_text().contains("in C:/src"));

    ok(&mut core, &mut app, "select_tab", &[n(0.0)]);
    assert_eq!(app.current, 0);
    ok(&mut core, &mut app, "previous_tab", &[]);
    assert_eq!(app.current, 2, "round to the last");
    ok(&mut core, &mut app, "next_tab", &[]);
    assert_eq!(app.current, 0, "round to the first");

    ok(&mut core, &mut app, "rename_tab", &[s("work")]);
    assert_eq!(app.tabs[0].title, "work");
    ok(&mut core, &mut app, "step_tab", &[n(1.0)]);
    assert_eq!(app.tab_titles(), ["logs", "work", "Bash"]);
    ok(&mut core, &mut app, "move_tab", &[n(2.0)]);
    assert_eq!(app.tab_titles(), ["logs", "Bash", "work"]);

    ok(&mut core, &mut app, "close_tab", &[n(0.0)]);
    assert_eq!(app.tab_titles(), ["Bash", "work"]);
}

#[test]
fn a_tab_that_is_not_there_and_a_profile_nobody_has_are_refused_and_change_nothing() {
    let mut core = core();
    let mut app = App::with_ui();
    assert!(matches!(refused(&mut core, &mut app, "select_tab", &[n(9.0)]), HostError::BadArguments(_)));
    assert!(matches!(refused(&mut core, &mut app, "close_tab", &[n(-1.0)]), HostError::BadArguments(_)));
    let error = refused(&mut core, &mut app, "new_tab", &[s("fish")]);
    assert_eq!(error.message(), "new_tab: no profile called fish.");
    assert_eq!(app.tabs.len(), 2);
    assert!(matches!(refused(&mut core, &mut app, "select_tab", &[s("one")]), HostError::BadArguments(_)));
}

#[test]
fn panes_are_split_focused_swapped_by_the_application_and_a_bad_direction_is_refused() {
    let mut core = core();
    let mut app = App::with_ui();
    assert_eq!(ok(&mut core, &mut app, "panes", &[]), n(1.0));
    assert_eq!(ok(&mut core, &mut app, "split", &[s("down"), s("bash")]), Value::Bool(true));
    assert_eq!(ok(&mut core, &mut app, "panes", &[]), n(2.0));
    assert_eq!(ok(&mut core, &mut app, "focus", &[s("left")]), Value::Bool(true));
    assert_eq!(ok(&mut core, &mut app, "focus", &[s("left")]), Value::Bool(false));
    assert!(matches!(refused(&mut core, &mut app, "focus", &[s("sideways")]), HostError::BadArguments(_)));
    assert!(matches!(refused(&mut core, &mut app, "split", &[s("diagonal")]), HostError::BadArguments(_)));

    ok(&mut core, &mut app, "rename_pane", &[s("build")]);
    assert_eq!(ok(&mut core, &mut app, "pane_title", &[]), s("build"));

    // The application has no way to swap panes or zoom one: that is what the plugin is told
    assert!(matches!(refused(&mut core, &mut app, "swap_pane", &[s("left")]), HostError::Unsupported(_)));
    assert!(matches!(refused(&mut core, &mut app, "zoom_pane", &[]), HostError::Unsupported(_)));
    assert!(matches!(refused(&mut core, &mut app, "close_pane", &[]), HostError::Unsupported(_)));
}

#[test]
fn broadcast_says_whether_it_is_on() {
    let mut core = core();
    let mut app = App::with_ui();
    assert_eq!(ok(&mut core, &mut app, "broadcast", &[]), Value::Bool(true));
    assert_eq!(ok(&mut core, &mut app, "broadcast", &[]), Value::Bool(false));
    assert_eq!(app.said, ["typing into all 1 panes of the tab", "typing into one pane again"]);
}

// ----- The focused terminal: read, write and feed

#[test]
fn what_is_written_is_typed_and_what_is_fed_is_on_the_screen_of_the_focused_terminal() {
    let mut core = core();
    let mut app = App::with_ui();
    ok(&mut core, &mut app, "feed", &[s("hello\r\nworld")]);
    ok(&mut core, &mut app, "write", &[s("ls")]);
    ok(&mut core, &mut app, "send", &[s("pwd")]);
    assert_eq!(app.tabs[0].sent, ["ls", "pwd\r"]);
    assert!(app.tabs[1].sent.is_empty(), "only the focused terminal");

    let Value::String(screen) = ok(&mut core, &mut app, "screen", &[]) else { panic!() };
    assert!(screen.contains("hello") && screen.contains("world"), "{screen:?}");
    assert_eq!(ok(&mut core, &mut app, "columns", &[]), n(30.0));
    assert_eq!(ok(&mut core, &mut app, "rows", &[]), n(5.0));
    assert_eq!(ok(&mut core, &mut app, "folder", &[]), s("C:/work"));
    assert_eq!(ok(&mut core, &mut app, "current_profile", &[]), s("pwsh"));
    assert_eq!(ok(&mut core, &mut app, "running", &[]), Value::Bool(true));

    // Another terminal is another screen
    ok(&mut core, &mut app, "select_tab", &[n(1.0)]);
    let Value::String(other) = ok(&mut core, &mut app, "screen", &[]) else { panic!() };
    assert!(!other.contains("hello"));
}

#[test]
fn a_title_the_program_set_is_read_back() {
    let mut core = core();
    let mut app = App::with_ui();
    ok(&mut core, &mut app, "feed", &[s("\u{1b}]0;building\u{7}")]);
    assert_eq!(ok(&mut core, &mut app, "title", &[]), s("building"));
}

#[test]
fn the_selection_is_read_and_copy_only_copies_what_is_selected() {
    let mut core = core();
    let mut app = App::with_ui();
    assert_eq!(ok(&mut core, &mut app, "selection", &[]), s(""));
    app.tabs[0].selected = "world".to_owned();
    assert_eq!(ok(&mut core, &mut app, "selection", &[]), s("world"));
    assert_eq!(ok(&mut core, &mut app, "copy", &[]), Value::Null);
    assert_eq!(app.clipboard, "world");
}

#[test]
fn with_no_terminal_in_focus_what_would_be_done_to_it_is_refused_and_what_is_read_is_empty() {
    let mut core = core();
    let mut app = App::default();
    for member in ["write", "send", "feed"] {
        let error = refused(&mut core, &mut app, member, &[s("x")]);
        assert!(matches!(error, HostError::NeedsFocusedView(_)), "{member}: {error:?}");
    }
    assert!(matches!(refused(&mut core, &mut app, "scroll", &[s("top")]), HostError::NeedsFocusedView(_)));
    assert!(matches!(refused(&mut core, &mut app, "jump_command", &[]), HostError::NeedsFocusedView(_)));
    assert_eq!(ok(&mut core, &mut app, "screen", &[]), s(""));
    assert_eq!(ok(&mut core, &mut app, "columns", &[]), n(0.0));
    assert_eq!(ok(&mut core, &mut app, "blocks", &[]), Value::Array(vec![]));
    assert_eq!(ok(&mut core, &mut app, "tab", &[]), n(-1.0));
}

#[test]
fn an_argument_of_the_wrong_kind_is_refused_and_nothing_is_typed() {
    let mut core = core();
    let mut app = App::with_ui();
    assert!(matches!(refused(&mut core, &mut app, "write", &[n(5.0)]), HostError::BadArguments(_)));
    assert!(matches!(refused(&mut core, &mut app, "write", &[]), HostError::BadArguments(_)));
    assert!(app.tabs[0].sent.is_empty());
}

// ----- Commands and what they hand over

#[test]
fn a_command_a_plugin_registers_runs_the_plugin_s_function_when_the_application_pumps() {
    let mut core = core();
    let mut app = App::with_ui();
    load(
        &mut core,
        &mut app,
        "greeter",
        "terminal.command(\"hello\", \"Say hello\", func(t) { t.send(\"echo hello\") }, \"Ctrl+Shift+H\")",
    );
    assert_eq!(ok(&mut core, &mut app, "commands", &[]), Value::Array(vec![s("hello")]));
    assert_eq!(ok(&mut core, &mut app, "key_of", &[s("hello")]), s("Ctrl+Shift+H"));
    assert_eq!(core.commands().find("hello").map(|c| c.title()), Some("Say hello"));

    // Running it is a request the application carries out in its own loop, not a call from inside the plugin
    assert_eq!(ok(&mut core, &mut app, "run", &[s("hello")]), Value::Bool(true));
    assert!(app.tabs[0].sent.is_empty());
    assert!(core.has_pending());
    assert_eq!(core.pump(&mut app), 1);
    assert_eq!(app.tabs[0].sent, ["echo hello\r"]);
    assert_eq!(ok(&mut core, &mut app, "run", &[s("nothing")]), Value::Bool(false));
}

#[test]
fn a_command_name_that_is_not_one_word_is_refused_and_a_blank_title_takes_the_name() {
    let mut core = core();
    let mut app = App::with_ui();
    let source = "
let bad = false
terminal.command(\"plain\", \"\", func(t) { })
";
    load(&mut core, &mut app, "names", source);
    assert_eq!(core.commands().find("plain").map(|c| c.title()), Some("plain"));

    let mut bad = App::with_ui();
    let mut other = core_with(TerminalHostOptions::default());
    assert!(!other.load_plugin_source("plugins/bad", "terminal.command(\"two words\", \"x\", func(t) { })", &mut bad));
    assert!(other.plugins()[0].failed().unwrap().contains("one word"));
    assert!(other.commands().all().is_empty());
}

#[test]
fn commands_of_the_host_s_own_run_the_member_they_are_named_for() {
    let mut core = core();
    let mut app = App::with_ui();
    core.register_builtin_commands();
    assert!(core.commands().contains("split_down"));
    assert!(core.commands().contains("zoom_in"));
    assert!(core.commands_mut().run("new_tab"));
    assert!(core.commands_mut().run("zoom_in"));
    assert_eq!(app.tabs.len(), 2, "nothing happens until the application pumps");
    assert_eq!(core.pump(&mut app), 2);
    assert_eq!(app.tabs.len(), 3);
    assert_eq!(app.tabs[2].profile, "pwsh", "the usual profile");
    assert_eq!(app.zoomed, [1.0]);
}

#[test]
fn a_command_of_the_host_the_application_cannot_do_is_said_not_pretended() {
    let mut core = core();
    let mut app = App::with_ui();
    core.register_builtin_commands();
    assert!(core.commands_mut().run("close_pane"));
    core.pump(&mut app);
    assert_eq!(app.notified.len(), 1);
    assert!(app.notified[0].1, "as an error");
    assert!(app.notified[0].0.contains("close_pane"));
}

#[test]
fn a_command_that_runs_itself_does_not_hold_the_application() {
    let mut core = core();
    let mut app = App::with_ui();
    load(&mut core, &mut app, "loop", "terminal.command(\"again\", \"Again\", func(t) { t.run(\"again\") })");
    core.commands_mut().run("again");
    assert_eq!(core.pump(&mut app), horizon_terminal::hidl::host_api::PUMP_LIMIT);
    assert!(core.has_pending(), "what is left waits for the next pump");
}

#[test]
fn a_plugin_that_goes_wrong_is_switched_off_with_its_commands_and_the_user_is_told() {
    let mut core = core();
    let mut app = App::with_ui();
    load(
        &mut core,
        &mut app,
        "broken",
        "terminal.command(\"boom\", \"Boom\", func(t) { t.select_tab(99) })\nterminal.command(\"fine\", \"Fine\", func(t) { })",
    );
    assert_eq!(core.commands().all().len(), 2);
    core.commands_mut().run("boom");
    core.pump(&mut app);
    assert!(core.commands().all().is_empty(), "its commands went with it");
    assert!(core.plugins()[0].failed().unwrap().contains("there is no tab 99"));
    assert_eq!(app.notified.len(), 1);
    assert!(app.notified[0].0.contains("switched off"));
}

// ----- Navigation, blocks and search

fn with_blocks(app: &mut App) {
    app.tabs[0].blocks = vec![
        (BlockInfo { command: "cargo build".into(), exit: Some(0), row: 0, guessed: false }, "compiled\nfinished".into()),
        (BlockInfo { command: "cargo test".into(), exit: Some(101), row: 3, guessed: false }, "1 failed".into()),
        (BlockInfo { command: "ls".into(), exit: None, row: 6, guessed: true }, String::new()),
    ];
}

#[test]
fn the_commands_of_the_terminal_are_listed_with_how_they_ended_and_what_they_wrote() {
    let mut core = core();
    let mut app = App::with_ui();
    with_blocks(&mut app);
    let Value::Array(blocks) = ok(&mut core, &mut app, "blocks", &[]) else { panic!() };
    assert_eq!(blocks.len(), 3);
    assert_eq!(blocks[1].get("command"), Some(&s("cargo test")));
    assert_eq!(blocks[1].get("exit"), Some(&n(101.0)));
    assert_eq!(blocks[2].get("exit"), Some(&Value::Null));
    assert_eq!(blocks[2].get("guessed"), Some(&Value::Bool(true)));
    assert_eq!(blocks[1].get("row"), Some(&n(3.0)));

    assert_eq!(ok(&mut core, &mut app, "output_of", &[n(0.0)]), s("compiled\nfinished"));
    assert_eq!(ok(&mut core, &mut app, "output_of", &[]), s("1 failed"), "the one before the last when none is given");
    assert_eq!(ok(&mut core, &mut app, "output_of", &[n(9.0)]), s(""));
}

#[test]
fn scrolling_jumping_and_finding_reach_the_focused_terminal() {
    let mut core = core();
    let mut app = App::with_ui();
    with_blocks(&mut app);
    ok(&mut core, &mut app, "feed", &[s("one needle\r\ntwo needle\r\nthree")]);
    ok(&mut core, &mut app, "scroll", &[s("top")]);
    ok(&mut core, &mut app, "scroll", &[s("bottom")]);
    ok(&mut core, &mut app, "scroll", &[n(-3.0)]);
    assert_eq!(ok(&mut core, &mut app, "jump_command", &[n(-1.0)]), Value::Bool(true));
    assert_eq!(ok(&mut core, &mut app, "jump_command", &[n(7.0)]), Value::Bool(true));
    ok(&mut core, &mut app, "find", &[s("needle")]);
    ok(&mut core, &mut app, "find_next", &[n(-5.0)]);
    ok(&mut core, &mut app, "find_next", &[]);
    assert_eq!(app.tabs[0].scrolled, ["top", "bottom", "scroll -3", "jump -1", "jump 1", "find -1", "find 1"]);
    assert_eq!(app.tabs[0].found, "needle");
    assert_eq!(app.said, ["2 of needle, F3 for the next"]);
    ok(&mut core, &mut app, "find_clear", &[]);
    assert_eq!(app.tabs[0].found, "");
    assert!(matches!(refused(&mut core, &mut app, "scroll", &[s("middle")]), HostError::BadArguments(_)));
}

#[test]
fn find_with_no_text_asks_for_it_and_looks_when_the_answer_comes() {
    let mut core = core();
    let mut app = App::with_ui();
    ok(&mut core, &mut app, "feed", &[s("a needle")]);
    ok(&mut core, &mut app, "find", &[]);
    let (id, title, _) = app.questions[0].clone();
    assert_eq!(title, "Find");
    assert!(core.answer_text(id, Some("needle".into()), &mut app));
    assert_eq!(app.tabs[0].found, "needle");
    assert_eq!(app.said, ["1 of needle, F3 for the next"]);
    assert!(!core.answer_text(id, Some("again".into()), &mut app), "an answer is taken once");
}

#[test]
fn the_output_of_the_last_command_is_selected_copied_and_the_command_run_again() {
    let mut core = core();
    let mut app = App::with_ui();
    with_blocks(&mut app);
    // `ls`, the last block, wrote nothing
    ok(&mut core, &mut app, "select_output", &[]);
    assert_eq!(app.said.last().map(String::as_str), Some("the last command wrote nothing"));
    ok(&mut core, &mut app, "copy_output", &[]);
    assert_eq!(app.clipboard, "");

    app.tabs[0].blocks.pop();
    ok(&mut core, &mut app, "copy_output", &[]);
    assert_eq!(app.clipboard, "1 failed");
    assert_eq!(app.said.last().map(String::as_str), Some("copied what cargo test wrote"));
    ok(&mut core, &mut app, "select_output", &[]);
    assert_eq!(app.tabs[0].selected, "1 failed");

    app.tabs[0].send("half typed");
    ok(&mut core, &mut app, "rerun", &[]);
    let sent = &app.tabs[0].sent;
    assert_eq!(sent[sent.len() - 2], format!("{}cargo test", "\u{7f}".repeat("half typed".len())));
    assert_eq!(sent[sent.len() - 1], "\r");
}

#[test]
fn a_terminal_that_keeps_no_record_of_commands_is_refused_by_name() {
    struct Plain;
    impl TerminalView for Plain {
        fn send(&mut self, _: &str) {}
        fn feed(&mut self, _: &str) {}
        fn screen_text(&self) -> String { String::new() }
        fn selection(&self) -> String { String::new() }
        fn title(&self) -> String { String::new() }
        fn columns(&self) -> usize { 1 }
        fn rows(&self) -> usize { 1 }
        fn running(&self) -> bool { false }
        fn folder(&self) -> String { String::new() }
        fn profile_id(&self) -> String { String::new() }
        fn pane_title(&self) -> String { String::new() }
    }
    struct Panel(Plain);
    impl TerminalPanel for Panel {
        fn tab_titles(&self) -> Vec<String> { vec!["t".into()] }
        fn current_tab(&self) -> Option<usize> { Some(0) }
        fn new_tab(&mut self, _: Option<&TerminalProfile>, _: Option<&str>) -> Result<usize, HostError> { Ok(0) }
        fn close_tab(&mut self, _: usize) -> Result<(), HostError> { Ok(()) }
        fn select_tab(&mut self, _: usize) -> Result<(), HostError> { Ok(()) }
        fn focused_view(&mut self) -> Option<&mut dyn TerminalView> { Some(&mut self.0) }
    }
    let mut core = core();
    let mut panel = Panel(Plain);
    for member in ["blocks", "find_clear", "scroll"] {
        let args: &[Value] = if member == "scroll" { &[n(1.0)] } else { &[] };
        let error = core.call("", member, args, &mut panel).unwrap_err();
        assert!(matches!(error, HostError::Unsupported(_)), "{member}: {error:?}");
    }
}

// ----- History and the prompt

#[test]
fn lines_run_go_in_the_history_which_a_plugin_reads_and_clears() {
    let mut core = core();
    let mut app = App::with_ui();
    assert!(core.line_run("cargo test", &mut app));
    assert!(core.line_run("git status", &mut app));
    assert!(!core.line_run("git status", &mut app), "the same twice running is once");
    assert!(!core.line_run("   ", &mut app), "and a blank one is none");
    assert_eq!(ok(&mut core, &mut app, "history", &[]), Value::Array(vec![s("cargo test"), s("git status")]));
    ok(&mut core, &mut app, "clear_history", &[]);
    assert_eq!(ok(&mut core, &mut app, "history", &[]), Value::Array(vec![]));
}

#[test]
fn a_history_with_a_file_keeps_what_was_run_and_clearing_it_empties_the_file() {
    let dir = std::env::temp_dir().join(format!("horizon-plugin-history-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("history.txt");
    let options = TerminalHostOptions { history_path: Some(file.clone()), ..Default::default() };
    let mut app = App::with_ui();
    {
        let mut core = core_with(options.clone());
        core.line_run("echo kept", &mut app);
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "echo kept\n");
    let mut again = core_with(options);
    assert_eq!(ok(&mut again, &mut app, "history", &[]), Value::Array(vec![s("echo kept")]));
    ok(&mut again, &mut app, "clear_history", &[]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_history_is_searched_in_a_list_and_a_pick_goes_on_the_prompt_over_what_was_typed() {
    let mut core = core();
    let mut app = App::with_ui();
    core.line_run("cargo test", &mut app);
    core.line_run("git status", &mut app);
    app.tabs[0].send("typed");
    ok(&mut core, &mut app, "history_search", &[]);
    let (id, title, items) = app.asked[0].clone();
    assert_eq!(title, "History");
    assert_eq!(items, ["git status", "cargo test"], "the newest first");
    assert!(core.answer_choice(id, Some(1), &mut app));
    let sent = app.tabs[0].sent.last().unwrap();
    assert_eq!(*sent, format!("{}cargo test", "\u{7f}".repeat(5)));
    assert_eq!(app.tabs[0].typed, "cargo test");

    // Nothing picked is nothing done
    ok(&mut core, &mut app, "history_search", &[]);
    let (id, _, _) = app.asked[1].clone();
    let before = app.tabs[0].sent.len();
    core.answer_choice(id, None, &mut app);
    assert_eq!(app.tabs[0].sent.len(), before);
}

#[test]
fn run_in_split_takes_the_line_off_the_prompt_and_runs_it_in_the_new_pane() {
    let mut core = core();
    let mut app = App::with_ui();
    ok(&mut core, &mut app, "run_in_split", &[]);
    assert_eq!(app.said.last().map(String::as_str), Some("nothing typed to run in a split"));
    app.tabs[0].send("make");
    ok(&mut core, &mut app, "run_in_split", &[]);
    assert_eq!(app.tabs[0].typed, "", "taken off where it was");
    assert_eq!(app.tabs[1].sent, ["make\r"], "and run in the pane that was made");
}

// ----- Profiles and settings

#[test]
fn profiles_are_added_replaced_named_and_one_is_made_the_usual_and_kept() {
    let mut core = core();
    let mut app = App::with_ui();
    assert_eq!(ok(&mut core, &mut app, "profiles", &[]), Value::Array(vec![s("pwsh"), s("bash")]));
    assert_eq!(ok(&mut core, &mut app, "profile_name", &[s("bash")]), s("Bash"));
    assert_eq!(ok(&mut core, &mut app, "profile_name", &[s("nothing")]), s(""));

    ok(&mut core, &mut app, "profile", &[s("fish"), s("Fish"), s("fish -l"), s("terminal-linux")]);
    assert_eq!(ok(&mut core, &mut app, "profiles", &[]), Value::Array(vec![s("pwsh"), s("bash"), s("fish")]));
    let fish = core.profiles().profile_called("fish").unwrap();
    assert_eq!((fish.command.as_str(), fish.icon.as_str()), ("fish -l", "terminal-linux"));

    ok(&mut core, &mut app, "profile", &[s("bash"), s("Bash 5"), s("bash --login")]);
    assert_eq!(ok(&mut core, &mut app, "profiles", &[]), Value::Array(vec![s("pwsh"), s("fish"), s("bash")]));
    assert_eq!(core.profiles().profile_called("bash").unwrap().icon, "terminal", "the icon a profile has when it says none");

    assert_eq!(ok(&mut core, &mut app, "default_profile", &[]), s("pwsh"));
    assert_eq!(ok(&mut core, &mut app, "default_profile", &[s("fish")]), s("fish"));
    assert_eq!(core.settings().get("profile"), Some(s("fish")), "and kept in the settings");
    ok(&mut core, &mut app, "new_tab", &[]);
    assert_eq!(app.tabs[2].profile, "fish");
    assert!(matches!(refused(&mut core, &mut app, "default_profile", &[s("zsh")]), HostError::BadArguments(_)));
}

#[test]
fn a_setting_is_read_set_and_kept_and_one_nobody_has_is_refused() {
    let mut core = core();
    let mut app = App::with_ui();
    assert_eq!(ok(&mut core, &mut app, "setting", &[s("text_scale")]), n(0.16));
    ok(&mut core, &mut app, "set_setting", &[s("highlight_output"), Value::Bool(false)]);
    assert_eq!(core.settings().get("highlight_output"), Some(Value::Bool(false)));
    let error = refused(&mut core, &mut app, "setting", &[s("flux")]);
    assert_eq!(error.message(), "setting: no setting called flux.");
    assert!(matches!(refused(&mut core, &mut app, "set_setting", &[s("flux"), n(1.0)]), HostError::BadArguments(_)));
    // A value of another kind is refused too, and what was there stays
    assert!(matches!(refused(&mut core, &mut app, "set_setting", &[s("text_scale"), s("big")]), HostError::BadArguments(_)));
    assert_eq!(core.settings().get("text_scale"), Some(n(0.16)));
    assert!(matches!(refused(&mut core, &mut app, "set_setting", &[s("text_scale")]), HostError::BadArguments(_)));
}

// ----- Output rules and problem matchers

#[test]
fn an_output_rule_a_plugin_adds_colours_what_the_terminal_shows() {
    let mut core = core();
    let mut app = App::with_ui();
    let before = core.highlighter().rules().len();
    let version = core.highlighter().version();
    ok(&mut core, &mut app, "output_rule", &[s("ticket"), s("TICKET-\\d+"), s("magenta"), Value::Bool(true)]);
    assert_eq!(core.highlighter().rules().len(), before + 1);
    assert!(core.highlighter().version() > version);

    let row: Vec<char> = "see TICKET-42 now".chars().collect();
    let mut codes = vec![0u8; row.len()];
    core.highlighter().colour(&row, &mut codes);
    let rule = core.highlighter().rules().last().unwrap();
    assert_eq!(rule.name, "ticket");
    assert_eq!(&codes[4..13], &[rule.code(); 9]);
    assert_eq!(codes[0], 0);

    // The same name again replaces it
    ok(&mut core, &mut app, "output_rule", &[s("ticket"), s("NOPE"), s("red")]);
    assert_eq!(core.highlighter().rules().len(), before + 1);
}

#[test]
fn a_colour_nobody_knows_and_a_pattern_that_does_not_read_are_refused() {
    let mut core = core();
    let mut app = App::with_ui();
    let before = core.highlighter().rules().len();
    let colour = refused(&mut core, &mut app, "output_rule", &[s("x"), s("a"), s("chartreuse")]);
    assert_eq!(colour.message(), "output_rule: 'chartreuse' is no colour, red, green, yellow, blue, magenta, cyan or dim");
    let pattern = refused(&mut core, &mut app, "output_rule", &[s("x"), s("(unclosed"), s("red")]);
    assert!(pattern.message().contains("that pattern doesn't read"), "{pattern:?}");
    assert_eq!(core.highlighter().rules().len(), before);
    let matcher = refused(&mut core, &mut app, "problem_matcher", &[s("x"), s("[bad")]);
    assert!(matcher.message().contains("that pattern doesn't read"), "{matcher:?}");
}

#[test]
fn a_problem_matcher_a_plugin_adds_reads_a_line_and_one_of_the_same_name_replaces_it() {
    let mut core = core();
    let mut app = App::with_ui();
    let before = core.problem_matchers().len();
    let version = core.problem_matchers_version();
    ok(
        &mut core,
        &mut app,
        "problem_matcher",
        &[s("lint"), s(r"^(?<file>[\w./]+):(?<line>\d+):(?<column>\d+): (?<kind>error|warning): (?<message>.+)$")],
    );
    assert_eq!(core.problem_matchers().len(), before + 1);
    assert!(core.problem_matchers_version() > version);
    let matcher = core.problem_matchers().iter().find(|m| m.name == "lint").unwrap();
    let problem = matcher.match_line("src/app.x:12:4: error: it broke").expect("a problem");
    assert_eq!(problem.line, 12);
    assert_eq!(problem.message, "it broke");

    ok(&mut core, &mut app, "problem_matcher", &[s("lint"), s(r"^(?<message>NEVER)$")]);
    assert_eq!(core.problem_matchers().len(), before + 1);
    assert!(core.problem_matchers().iter().find(|m| m.name == "lint").unwrap().match_line("src/app.x:12:4: error: it broke").is_none());
}

// ----- Asking the user, and what a program without a window says

#[test]
fn choose_and_ask_are_shown_by_the_application_and_the_answer_runs_the_plugin_s_function() {
    let mut core = core();
    let mut app = App::with_ui();
    let source = "
let names = [\"alpha\", \"beta\"]
terminal.command(\"pick\", \"Pick\", func(t) {
  t.choose(\"Which\", names, func(i) { t.write(names[i]) })
  t.ask(\"Name\", \"What name\", \"start\", func(text) { t.send(text) })
})
";
    load(&mut core, &mut app, "asker", source);
    core.commands_mut().run("pick");
    core.pump(&mut app);
    assert_eq!(app.asked.len(), 1);
    assert_eq!(app.asked[0].1, "Which");
    assert_eq!(app.asked[0].2, ["alpha", "beta"]);
    assert_eq!(app.questions[0].1, "Name");
    assert_eq!(app.questions[0].2, "start");
    assert_eq!(core.questions_waiting(), 2);

    core.answer_choice(app.asked[0].0, Some(1), &mut app);
    core.answer_text(app.questions[0].0, Some("carol".into()), &mut app);
    assert!(app.tabs[0].sent.is_empty(), "the answers are run by the pump, not by the one who answered");
    assert_eq!(core.pump(&mut app), 2);
    assert_eq!(app.tabs[0].sent, ["beta", "carol\r"]);
    assert_eq!(core.questions_waiting(), 0);
}

#[test]
fn a_cancelled_question_runs_nothing() {
    let mut core = core();
    let mut app = App::with_ui();
    load(&mut core, &mut app, "asker", "terminal.command(\"c\", \"C\", func(t) { t.ask(\"Name\", \"\", \"\", func(x) { t.send(x) }) })");
    core.commands_mut().run("c");
    core.pump(&mut app);
    core.answer_text(app.questions[0].0, None, &mut app);
    assert!(!core.has_pending());
    assert!(app.tabs[0].sent.is_empty());
}

#[test]
fn an_application_with_no_way_to_ask_refuses_and_what_it_cannot_say_is_kept_for_it() {
    let mut core = core();
    let mut app = App::bare();
    let source = "terminal.choose(\"x\", [\"a\"], func(i) { })";
    assert!(!core.load_plugin_source("plugins/quiet", source, &mut app));
    assert!(core.plugins()[0].failed().unwrap().contains("shows no lists"));
    assert_eq!(core.questions_waiting(), 0, "a question nobody took is not waiting");

    ok(&mut core, &mut app, "say", &[s("hello")]);
    ok(&mut core, &mut app, "notify", &[s("careful"), Value::Bool(true)]);
    let kept = core.take_messages();
    assert!(kept.iter().any(|m| m.text == "hello" && !m.error));
    assert!(kept.iter().any(|m| m.text == "careful" && m.error));
    assert!(core.take_messages().is_empty());

    assert!(matches!(refused(&mut core, &mut app, "palette", &[]), HostError::Unsupported(_)));
    assert!(matches!(refused(&mut core, &mut app, "ask_rename", &[]), HostError::Unsupported(_)));
    assert!(matches!(refused(&mut core, &mut app, "keys", &[]), HostError::Unsupported(_)));
}

#[test]
fn the_lists_the_host_has_of_its_own_are_asked_and_answered_by_the_host() {
    let mut core = core();
    let mut app = App::with_ui();
    core.register_builtin_commands();
    load(&mut core, &mut app, "demo", "let plugin = { name: \"Demo\" }");

    ok(&mut core, &mut app, "new_tab_with", &[]);
    assert_eq!(app.asked[0].2, ["PowerShell", "Bash"]);
    core.answer_choice(app.asked[0].0, Some(1), &mut app);
    assert_eq!(app.tabs.last().unwrap().profile, "bash");

    ok(&mut core, &mut app, "select_tab", &[n(0.0)]);
    ok(&mut core, &mut app, "ask_rename", &[]);
    assert_eq!(app.questions[0].2, "main", "starting from the name it has");
    core.answer_text(app.questions[0].0, Some("renamed".into()), &mut app);
    assert_eq!(app.tabs[0].title, "renamed");

    ok(&mut core, &mut app, "plugins", &[]);
    let (id, _, items) = app.asked.last().unwrap().clone();
    assert_eq!(items, ["Demo   on"]);
    core.answer_choice(id, Some(0), &mut app);
    assert!(!core.plugins()[0].enabled());
    assert!(!core.plugins()[0].is_loaded());
    ok(&mut core, &mut app, "plugins", &[]);
    assert_eq!(app.asked.last().unwrap().2, ["Demo   off"]);

    ok(&mut core, &mut app, "keys", &[]);
    let (id, _, items) = app.asked.last().unwrap().clone();
    assert!(items.len() > 20);
    let at = core.commands().all().iter().position(|c| c.name() == "zoom_out").unwrap();
    core.answer_choice(id, Some(at), &mut app);
    core.pump(&mut app);
    assert_eq!(app.zoomed, [-1.0]);
}

// ----- Files and programs: the places a plugin may reach

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("horizon-plugin-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_plugin_opens_files_of_its_own_folder_and_of_the_folders_the_program_lists_and_no_others() {
    let plugins = scratch("plugins");
    let folder = plugins.join("opener");
    let work = scratch("work");
    let elsewhere = scratch("elsewhere");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("notes.txt"), "x").unwrap();
    std::fs::write(work.join("a.rs"), "x").unwrap();
    std::fs::write(elsewhere.join("secret.txt"), "x").unwrap();

    let options = TerminalHostOptions { open_roots: vec![work.clone()], ..Default::default() };
    let mut core = core_with(options);
    let mut app = App::with_ui();
    assert!(core.load_plugin_source(&folder, "let plugin = { name: \"Opener\" }", &mut app));

    let open = |core: &mut TerminalHostCore, app: &mut App, path: &str, line: f64| core.call("opener", "open", &[s(path), n(line)], app);
    assert!(open(&mut core, &mut app, "notes.txt", 3.0).is_ok());
    assert!(open(&mut core, &mut app, work.join("a.rs").to_str().unwrap(), 0.0).is_ok());
    assert_eq!(app.opened[0], (folder.join("notes.txt"), 3));
    assert_eq!(app.opened[1], (work.join("a.rs"), 0));

    let denied = open(&mut core, &mut app, elsewhere.join("secret.txt").to_str().unwrap(), 0.0).unwrap_err();
    assert!(matches!(denied, HostError::Denied(_)), "{denied:?}");
    let up = open(&mut core, &mut app, "../other/plugin.hor", 0.0).unwrap_err();
    assert!(matches!(up, HostError::Denied(_)), "{up:?}");
    assert_eq!(app.opened.len(), 2, "nothing was opened by a call that was refused");

    assert!(core.call("opener", "edit_plugin", &[], &mut app).is_ok());
    assert_eq!(app.opened[2].0, folder.join("plugin.hor"));

    let mut bare = App::bare();
    let unsupported = core.call("opener", "open", &[s("notes.txt")], &mut bare).unwrap_err();
    assert!(matches!(unsupported, HostError::Unsupported(_)));
    for dir in [plugins, work, elsewhere] {
        std::fs::remove_dir_all(dir).ok();
    }
}

#[test]
fn a_program_with_a_screen_of_its_own_is_started_by_name_and_a_path_outside_the_folders_is_denied() {
    let tui = scratch("tui");
    let elsewhere = scratch("tui-else");
    std::fs::write(tui.join("clock.hor"), "").unwrap();
    std::fs::write(tui.join("widgets.hor"), "").unwrap();
    std::fs::write(elsewhere.join("evil.hor"), "").unwrap();
    let mut core = core_with(TerminalHostOptions { tui_folders: vec![tui.clone()], ..Default::default() });
    let mut app = App::with_ui();

    let Value::Array(names) = ok(&mut core, &mut app, "tuis", &[]) else { panic!() };
    let names: Vec<String> = names.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
    assert_eq!(names, ["clock", "files", "git", "processes", "repl", "settings"]);

    assert_eq!(ok(&mut core, &mut app, "tui", &[s("git"), s("split")]), Value::Bool(true));
    assert_eq!(ok(&mut core, &mut app, "tui", &[s("clock")]), Value::Bool(true));
    assert_eq!(app.tuis[0], (TuiTarget::Shipped("git"), TuiPlace::Split));
    assert_eq!(app.tuis[1], (TuiTarget::File(tui.join("clock.hor")), TuiPlace::Tab));

    assert_eq!(ok(&mut core, &mut app, "tui", &[s("nothing")]), Value::Bool(false));
    assert_eq!(app.said.last().map(String::as_str), Some("there is no program called nothing"));
    assert!(matches!(
        refused(&mut core, &mut app, "tui", &[s(elsewhere.join("evil.hor").to_str().unwrap())]),
        HostError::Denied(_)
    ));
    assert!(matches!(refused(&mut core, &mut app, "tui", &[s("git"), s("floating")]), HostError::BadArguments(_)));
    assert_eq!(app.tuis.len(), 2);
    for dir in [tui, elsewhere] {
        std::fs::remove_dir_all(dir).ok();
    }
}

#[test]
fn the_settings_window_is_the_application_s_and_without_one_the_settings_file_is_opened() {
    let file = scratch("settings").join("settings.hor");
    std::fs::write(&file, "").unwrap();
    let mut core = core_with(TerminalHostOptions { settings_file: Some(file.clone()), ..Default::default() });
    let mut app = App::with_ui();
    ok(&mut core, &mut app, "open_settings", &[]);
    assert_eq!(app.opened, [(file, 0)]);

    let mut plain = core_with(TerminalHostOptions::default());
    assert!(matches!(refused(&mut plain, &mut app, "open_settings", &[]), HostError::Unsupported(_)));
    assert!(matches!(refused(&mut plain, &mut app, "open_keys", &[]), HostError::Unsupported(_)));
}

// ----- Hooks, ticks and the lifecycle of a plugin

#[test]
fn the_hooks_a_plugin_has_are_raised_with_the_terminal_object_and_what_happened() {
    let mut core = core();
    let mut app = App::with_ui();
    let source = "
func on_start(terminal) { terminal.say(\"started\") }
func on_tabs(terminal) { terminal.say(\"tabs\") }
func on_focus(terminal) { terminal.say(\"focus\") }
func on_exit(terminal, code) { terminal.set_setting(\"text_scale\", code) }
func on_theme(terminal, name) { terminal.say(name) }
func on_line(terminal, line) { terminal.say(line) }
";
    load(&mut core, &mut app, "hooks", source);
    core.started(&mut app);
    core.tabs_changed(&mut app);
    core.focus_changed(&mut app);
    core.shell_exited(3, &mut app);
    core.theme_changed("dusk dark", &mut app);
    core.line_run("make all", &mut app);
    assert_eq!(app.said, ["started", "tabs", "focus", "dusk dark", "make all"]);
    assert_eq!(core.settings().get("text_scale"), Some(n(3.0)));
    assert_eq!(ok(&mut core, &mut app, "history", &[]), Value::Array(vec![s("make all")]));
}

#[test]
fn a_function_handed_to_every_tick_is_called_each_tick_with_how_long_it_was() {
    let mut core = core();
    let mut app = App::with_ui();
    load(&mut core, &mut app, "ticker", "terminal.every_tick(func(t, seconds) { t.set_setting(\"text_scale\", seconds) })");
    core.tick(0.5, &mut app);
    assert_eq!(core.settings().get("text_scale"), Some(n(0.5)));
    core.tick(0.25, &mut app);
    assert_eq!(core.settings().get("text_scale"), Some(n(0.25)));
    core.disable_plugin("ticker");
    core.tick(9.0, &mut app);
    assert_eq!(core.settings().get("text_scale"), Some(n(0.25)), "a plugin switched off is not called");
}

#[test]
fn a_plugin_loaded_from_its_folder_is_read_from_disk_and_listed() {
    let root = scratch("load");
    for (name, source) in [("one", "let plugin = { name: \"One\", version: \"2\" }"), ("two", "let plugin = { name: \"Two\" }\nterminal.command(\"two_run\", \"Two\", func(t) { })")] {
        std::fs::create_dir_all(root.join(name)).unwrap();
        std::fs::write(root.join(name).join("plugin.hor"), source).unwrap();
    }
    std::fs::create_dir_all(root.join("empty")).unwrap();
    let mut core = core();
    let mut app = App::with_ui();
    assert_eq!(core.load_folder(&root, false, &mut app), 2);
    let names: Vec<&str> = core.plugins().iter().map(|p| p.name()).collect();
    assert_eq!(names, ["One", "Two"]);
    assert_eq!(core.plugins()[0].version(), "2");
    assert!(core.commands().contains("two_run"));
    assert!(core.disable_plugin("two"));
    assert!(!core.commands().contains("two_run"), "a plugin switched off takes its commands");
    assert!(core.enable_plugin("two", &mut app));
    assert!(core.commands().contains("two_run"));
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn the_functions_a_plugin_has_for_its_own_are_not_a_way_to_anything_else() {
    // A plugin has the terminal object and nothing else of the host: no file, no process, no network.
    let core = core();
    let mut app = App::with_ui();
    for attempt in ["run_process(\"cmd\")", "read_file(\"C:/Windows/win.ini\")", "http_get(\"http://example.com\")", "terminal.shell(\"dir\")"] {
        let mut other = core_with(TerminalHostOptions::default());
        let source = format!("{attempt}\n");
        assert!(!other.load_plugin_source("plugins/escape", &source, &mut app), "{attempt}");
    }
    assert!(core.plugins().is_empty());
}

// ----- Keys, the plugins that are on, and the files changing under a running host ----------------------------------------

use horizon_terminal::hidl::{HostSettings, PluginChange, Taken};
use std::cell::RefCell;
use std::rc::Rc;

/// The settings of a host that keeps the list of the switched-off plugins: what is held, what its file says (which
/// another program can change), and what was done to it.
#[derive(Default)]
struct Store {
    disabled: Vec<String>,
    in_file: Vec<String>,
    saves: usize,
    refuses_to_save: bool,
    unreadable: Option<String>,
}

#[derive(Clone, Default)]
struct Kept(Rc<RefCell<Store>>);

impl HostSettings for Kept {
    fn get(&self, key: &str) -> Option<Value> {
        (key == "disabled_plugins")
            .then(|| Value::Array(self.0.borrow().disabled.iter().map(|n| s(n)).collect()))
    }

    fn set(&mut self, key: &str, value: &Value) -> Result<(), String> {
        let (true, Value::Array(items)) = (key == "disabled_plugins", value) else {
            return Err(format!("no setting called {key}."));
        };
        self.0.borrow_mut().disabled = items.iter().filter_map(|i| i.as_str().map(str::to_owned)).collect();
        Ok(())
    }

    fn save(&mut self) -> Result<(), String> {
        let mut store = self.0.borrow_mut();
        if store.refuses_to_save {
            return Err("the disk is full".to_owned());
        }
        store.saves += 1;
        store.in_file = store.disabled.clone();
        Ok(())
    }

    fn reload(&mut self) -> Result<bool, String> {
        let mut store = self.0.borrow_mut();
        if let Some(why) = &store.unreadable {
            return Err(why.clone());
        }
        if store.in_file == store.disabled {
            return Ok(false);
        }
        store.disabled = store.in_file.clone();
        Ok(true)
    }
}

fn watching(root: &Path) -> TerminalHostOptions {
    TerminalHostOptions {
        plugin_folders: vec![(root.join("builtin"), true), (root.join("plugins"), false)],
        settings_file: Some(root.join("settings.hor")),
        keys_files: vec![root.join("keys.hor")],
        ..Default::default()
    }
}

fn core_over(options: TerminalHostOptions, settings: Box<dyn HostSettings>) -> TerminalHostCore {
    let mut profiles = ProfileSet::new();
    profiles.add(TerminalProfile::new("PowerShell", "pwsh").with_id("pwsh"));
    TerminalHostCore::new(options, settings, profiles)
}

fn put(root: &Path, id: &str, source: &str) -> PathBuf {
    let folder = root.join("plugins").join(id);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("plugin.hor"), source).unwrap();
    folder.join("plugin.hor")
}

/// A plugin that says it loaded, has one command and one tick, each saying which version they are.
fn versioned(version: &str) -> String {
    format!(
        "let plugin = {{ name: \"Versioned\" }}\nterminal.say(\"loaded {version}\")\nterminal.command(\"go\", \"Go\", func(t) {{ t.say(\"go {version}\") }}, \"\")\nterminal.every_tick(func(t, seconds) {{ t.say(\"tick {version}\") }})\n"
    )
}

fn count(app: &App, text: &str) -> usize {
    app.said.iter().filter(|said| said.as_str() == text).count()
}

#[test]
fn a_keys_file_wins_over_the_key_a_command_asks_for_whenever_it_is_registered() {
    let root = scratch("keys-win");
    std::fs::write(root.join("keys.hor"), "let keys = { new_tab: \"Ctrl+T\", split_right: \"\" };").unwrap();
    let mut core = core_with(watching(&root));
    let mut app = App::with_ui();
    load(&mut core, &mut app, "layout", "terminal.command(\"split_right\", \"Split right\", func(t) { }, \"Ctrl+Shift+D\")");
    core.load_keys(&mut app);
    load(&mut core, &mut app, "tabs", "terminal.command(\"new_tab\", \"New tab\", func(t) { }, \"Ctrl+Shift+T\")");
    assert_eq!(core.commands().key_of("new_tab"), "Ctrl+T", "a command registered after the file was read");
    assert_eq!(core.commands().key_of("split_right"), "", "a file may take a key away");
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn a_later_keys_file_goes_over_an_earlier_one_and_a_file_that_is_not_there_is_skipped() {
    let root = scratch("keys-layers");
    std::fs::write(root.join("a.hor"), "let keys = { palette: \"Ctrl+Shift+P\", copy: \"Ctrl+Shift+C\" };").unwrap();
    std::fs::write(root.join("b.hor"), "let keys = { palette: \"F1\" };").unwrap();
    let options = TerminalHostOptions {
        keys_files: vec![root.join("a.hor"), root.join("b.hor"), root.join("missing.hor")],
        ..Default::default()
    };
    let mut core = core_with(options);
    let mut app = App::with_ui();
    load(
        &mut core,
        &mut app,
        "both",
        "terminal.command(\"palette\", \"Palette\", func(t) { }, \"\")\nterminal.command(\"copy\", \"Copy\", func(t) { }, \"\")",
    );
    core.load_keys(&mut app);
    assert_eq!(core.commands().key_of("palette"), "F1");
    assert_eq!(core.commands().key_of("copy"), "Ctrl+Shift+C");
    assert!(app.notified.is_empty(), "{:?}", app.notified);
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn a_key_that_is_not_one_and_a_keys_file_that_does_not_read_are_said_and_the_command_keeps_its_key() {
    let root = scratch("keys-bad");
    std::fs::write(root.join("keys.hor"), "let keys = { go: \"Ctrl+Banana\" };").unwrap();
    let mut core = core_with(watching(&root));
    let mut app = App::with_ui();
    load(&mut core, &mut app, "keyed", "terminal.command(\"go\", \"Go\", func(t) { }, \"Ctrl+Shift+G\")");
    core.load_keys(&mut app);
    assert!(app.notified.iter().any(|(text, error)| *error && text.contains("Banana")), "{:?}", app.notified);
    assert_eq!(core.commands().key_of("go"), "Ctrl+Shift+G");

    std::fs::write(root.join("keys.hor"), "let keys = {").unwrap();
    app.notified.clear();
    core.load_keys(&mut app);
    assert!(app.notified.iter().any(|(text, error)| *error && text.contains("didn't read")), "{:?}", app.notified);
    assert_eq!(core.commands().key_of("go"), "Ctrl+Shift+G");
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn which_plugins_are_off_is_kept_in_the_settings_and_a_new_run_starts_them_off() {
    let root = scratch("enabled");
    put(&root, "one", "let plugin = { name: \"One\" }\nterminal.command(\"one_run\", \"One\", func(t) { }, \"\")");
    put(&root, "two", "let plugin = { name: \"Two\" }\nterminal.command(\"two_run\", \"Two\", func(t) { }, \"\")");
    let store = Kept::default();
    let mut core = core_over(watching(&root), Box::new(store.clone()));
    let mut app = App::with_ui();
    assert_eq!(core.load_folder(&root.join("plugins"), false, &mut app), 2);

    assert!(core.disable_plugin("two"));
    assert_eq!(store.0.borrow().disabled, ["two"]);
    assert_eq!(store.0.borrow().saves, 1);
    assert!(!core.commands().contains("two_run"));

    // The next run of the application reads the settings, and the plugin is there, listed, and not run
    let mut again = core_over(watching(&root), Box::new(store.clone()));
    let mut app = App::with_ui();
    assert_eq!(again.load_folder(&root.join("plugins"), false, &mut app), 1);
    assert!(again.commands().contains("one_run"));
    assert!(!again.commands().contains("two_run"));
    let listed: Vec<(String, bool)> = again.plugins().iter().map(|p| (p.id(), p.enabled())).collect();
    assert_eq!(listed, [("one".to_owned(), true), ("two".to_owned(), false)]);

    assert!(again.enable_plugin("two", &mut app));
    assert!(store.0.borrow().disabled.is_empty());
    assert!(again.commands().contains("two_run"));
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn a_plugin_that_comes_with_the_program_stays_on_and_a_setting_that_is_not_kept_is_said() {
    let root = scratch("enabled-edges");
    put(&root, "core", "let plugin = { name: \"Core\" }\nterminal.command(\"core_run\", \"Core\", func(t) { }, \"\")");
    put(&root, "extra", "terminal.command(\"extra_run\", \"Extra\", func(t) { }, \"\")");
    let store = Kept::default();
    let mut core = core_over(watching(&root), Box::new(store.clone()));
    let mut app = App::with_ui();
    assert!(core.load_plugin(root.join("plugins").join("core"), true, &mut app));
    assert!(core.load_plugin(root.join("plugins").join("extra"), false, &mut app));
    assert!(!core.disable_plugin("core"), "a plugin of the program's own is not switched off");
    assert!(core.commands().contains("core_run"));
    assert!(core.take_messages().iter().any(|m| m.text.contains("stays on")));
    assert!(store.0.borrow().disabled.is_empty());

    store.0.borrow_mut().refuses_to_save = true;
    assert!(core.disable_plugin("extra"), "it is off for the run all the same");
    assert!(!core.commands().contains("extra_run"));
    assert!(core.take_messages().iter().any(|m| m.error && m.text.contains("could not be kept") && m.text.contains("disk is full")));
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn a_host_whose_settings_keep_no_such_list_remembers_for_the_run_and_does_not_start_it_again() {
    let root = scratch("enabled-run");
    let file = put(&root, "two", "terminal.command(\"two_run\", \"Two\", func(t) { }, \"\")");
    let mut core = core();
    let mut app = App::with_ui();
    assert!(core.load_plugin(file.parent().unwrap().to_path_buf(), false, &mut app));
    assert!(core.disable_plugin("two"));
    assert_eq!(core.disabled_plugins(), ["two"]);
    assert!(core.is_disabled("TWO"), "folder names are compared without regard to case");
    assert!(!core.load_plugin(file.parent().unwrap().to_path_buf(), false, &mut app), "loaded again, it is not run");
    assert!(!core.commands().contains("two_run"));
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn only_the_files_the_host_reads_are_watched_and_the_others_queue_nothing() {
    let root = scratch("watched");
    let mut core = core_with(watching(&root));
    for path in [
        root.join("settings.hor"),
        root.join("keys.hor"),
        root.join("plugins").join("my_plugin").join("plugin.hor"),
        root.join("plugins").join("my_plugin").join("nested").join("helper.hor"),
    ] {
        assert!(core.is_watched(&path), "{}", path.display());
    }
    for path in [
        root.join("sessions.hor"),
        root.join("api.hor"),
        root.join("history.txt"),
        root.join("cache").join("commands-pwsh.txt"),
        root.join("builtin").join("core").join("plugin.hor"),
        root.join("plugins"),
        root.join("plugins").join("..").join("elsewhere").join("plugin.hor"),
        PathBuf::new(),
        PathBuf::from("   "),
    ] {
        assert!(!core.is_watched(&path), "{}", path.display());
        assert!(!core.note_changed(&path));
    }
    assert_eq!(core.changes_pending(), 0);
    assert_eq!(core.wake_in(), None);
    assert!(core.note_changed(root.join("settings.hor")));
    assert_eq!(core.changes_pending(), 1);
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn a_burst_of_writes_is_one_reload_after_it_has_been_quiet_and_an_idle_host_does_nothing() {
    let root = scratch("burst");
    let file = put(&root, "versioned", &versioned("v1"));
    let mut core = core_with(watching(&root));
    let mut app = App::with_ui();
    core.load_folder(&root.join("plugins"), false, &mut app);
    assert_eq!(count(&app, "loaded v1"), 1);
    assert_eq!(core.reload_due(1.0, &mut app), None, "nothing noted, nothing read");
    assert_eq!(core.wake_in(), None);

    std::fs::write(&file, versioned("v2")).unwrap();
    assert!(core.note_changed(&file));
    assert!(core.note_changed(file.with_file_name("helper.hor")), "another file of the same plugin");
    assert!(core.note_changed(&file));
    assert_eq!(core.changes_pending(), 2, "the same file is queued once");
    assert!(core.wake_in().unwrap() > 0.0);
    assert_eq!(core.reload_due(0.1, &mut app), None, "not quiet for long enough yet");
    assert!(core.note_changed(&file), "another write in the burst starts the wait over");
    assert_eq!(core.reload_due(0.15, &mut app), None);
    let taken = core.reload_due(0.1, &mut app).expect("quiet now");
    assert_eq!(taken.plugins, [("versioned".to_owned(), PluginChange::Restarted)]);
    assert_eq!(count(&app, "loaded v2"), 1);
    assert_eq!(count(&app, "loaded v1"), 1, "it was not run again for each write");
    assert_eq!(core.changes_pending(), 0);
    assert_eq!(core.reload_due(5.0, &mut app), None);
    assert_eq!(core.wake_in(), None);
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn a_plugin_run_again_has_let_go_of_what_the_old_one_registered_and_asked_for() {
    let root = scratch("stale");
    let file = put(&root, "versioned", &versioned("v1"));
    let mut core = core_with(watching(&root));
    let mut app = App::with_ui();
    core.load_folder(&root.join("plugins"), false, &mut app);
    // The old command is asked to run and has not yet, when the file is saved
    ok(&mut core, &mut app, "run", &[s("go")]);
    assert!(core.has_pending());
    std::fs::write(&file, versioned("v2")).unwrap();
    core.note_changed(&file);
    core.reload_due(1.0, &mut app).unwrap();
    assert!(!core.has_pending(), "what the old plugin queued is not run against the new one");
    assert_eq!(core.pump(&mut app), 0);
    assert_eq!(count(&app, "go v1"), 0);

    core.tick(0.1, &mut app);
    assert_eq!(count(&app, "tick v2"), 1);
    assert_eq!(count(&app, "tick v1"), 0);
    core.tick(0.1, &mut app);
    assert_eq!(count(&app, "tick v2"), 2, "one call a tick, not one for each time it was loaded");
    ok(&mut core, &mut app, "run", &[s("go")]);
    core.pump(&mut app);
    assert_eq!(count(&app, "go v2"), 1);
    assert_eq!(core.commands().all().iter().filter(|c| c.name() == "go").count(), 1);
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn a_saved_plugin_that_does_not_read_leaves_the_running_one_as_it_was_and_one_that_fails_is_switched_off() {
    let root = scratch("transaction");
    let file = put(&root, "versioned", &versioned("v1"));
    let mut core = core_with(watching(&root));
    let mut app = App::with_ui();
    core.load_folder(&root.join("plugins"), false, &mut app);

    std::fs::write(&file, "let plugin = {").unwrap();
    core.note_changed(&file);
    let taken = core.reload_due(1.0, &mut app).unwrap();
    assert!(matches!(taken.plugins.as_slice(), [(id, PluginChange::Kept(_))] if id == "versioned"), "{taken:?}");
    assert!(app.notified.iter().any(|(text, error)| *error && text.contains("goes on as it was")), "{:?}", app.notified);
    assert!(core.commands().contains("go"), "the plugin that was running still is");
    core.tick(0.1, &mut app);
    assert_eq!(count(&app, "tick v1"), 1);
    assert!(core.plugins()[0].failed().is_none());

    // It reads, and goes wrong as it runs: that is the plugin's failure, it is off and its commands are gone
    std::fs::write(&file, "terminal.command(\"go\", \"Go\", func(t) { }, \"\")\nterminal.nothing_of_the_sort()").unwrap();
    core.note_changed(&file);
    let taken = core.reload_due(1.0, &mut app).unwrap();
    assert!(matches!(taken.plugins.as_slice(), [(_, PluginChange::Failed(_))]), "{taken:?}");
    assert!(!core.commands().contains("go"));
    assert!(core.plugins()[0].failed().is_some());

    // Saved right again, it is given another chance, as in C#
    std::fs::write(&file, versioned("v4")).unwrap();
    core.note_changed(&file);
    let taken = core.reload_due(1.0, &mut app).unwrap();
    assert_eq!(taken.plugins, [("versioned".to_owned(), PluginChange::Restarted)]);
    assert!(core.commands().contains("go"));
    assert!(core.plugins()[0].failed().is_none());
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn a_plugin_whose_file_is_gone_is_let_go_of_and_one_switched_off_is_not_started_by_a_save() {
    let root = scratch("gone");
    let file = put(&root, "versioned", &versioned("v1"));
    let other = put(&root, "other", "terminal.say(\"other loaded\")\nterminal.command(\"other_run\", \"Other\", func(t) { }, \"\")");
    let mut core = core_with(watching(&root));
    let mut app = App::with_ui();
    core.load_folder(&root.join("plugins"), false, &mut app);
    assert!(core.disable_plugin("other"));
    std::fs::write(&other, "terminal.say(\"other loaded\")").unwrap();
    core.note_changed(&other);
    let taken = core.reload_due(1.0, &mut app).unwrap();
    assert_eq!(count(&app, "other loaded"), 1, "saved while off, it is not run: {taken:?}");

    std::fs::remove_file(&file).unwrap();
    core.note_changed(&file);
    let taken = core.reload_due(1.0, &mut app).unwrap();
    assert_eq!(taken.plugins, [("versioned".to_owned(), PluginChange::Removed)]);
    assert!(!core.commands().contains("go"));
    assert!(core.plugins().iter().all(|p| p.id() != "versioned"));
    assert!(app.said.iter().any(|said| said.contains("is gone")));
    core.tick(0.1, &mut app);
    assert_eq!(count(&app, "tick v1"), 0);
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn a_plugin_that_appears_is_listed_off_unless_the_application_opted_in_to_starting_new_ones() {
    let root = scratch("new");
    let mut core = core_with(watching(&root));
    let mut app = App::with_ui();
    let file = put(&root, "arrived", "terminal.say(\"arrived loaded\")\nterminal.command(\"arrived_run\", \"Arrived\", func(t) { }, \"\")");
    core.note_changed(&file);
    let taken = core.reload_due(1.0, &mut app).unwrap();
    assert_eq!(taken.plugins, [("arrived".to_owned(), PluginChange::Found)]);
    assert_eq!(count(&app, "arrived loaded"), 0, "put in a folder, not run");
    assert!(!core.commands().contains("arrived_run"));
    assert!(core.plugins().iter().any(|p| p.id() == "arrived" && !p.enabled()));
    // The user switches it on, which is the opt-in for that plugin
    assert!(core.enable_plugin("arrived", &mut app));
    assert_eq!(count(&app, "arrived loaded"), 1);

    let mut core = core_with(TerminalHostOptions { start_new_plugins: true, ..watching(&root) });
    let mut app = App::with_ui();
    let again = put(&root, "second", "terminal.say(\"second loaded\")");
    core.note_changed(&again);
    let taken = core.reload_due(1.0, &mut app).unwrap();
    assert_eq!(taken.plugins, [("second".to_owned(), PluginChange::Started)]);
    assert_eq!(count(&app, "second loaded"), 1);
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn the_settings_changed_by_something_else_switch_plugins_and_what_the_host_saved_itself_is_not_a_change() {
    let root = scratch("settings-change");
    put(&root, "two", "terminal.command(\"two_run\", \"Two\", func(t) { }, \"\")");
    let store = Kept::default();
    let mut core = core_over(watching(&root), Box::new(store.clone()));
    let mut app = App::with_ui();
    core.load_folder(&root.join("plugins"), false, &mut app);
    let settings = root.join("settings.hor");

    store.0.borrow_mut().in_file = vec!["two".to_owned()];
    core.note_changed(&settings);
    let taken = core.reload_due(1.0, &mut app).unwrap();
    assert!(taken.settings);
    assert_eq!(taken.plugins, [("two".to_owned(), PluginChange::Switched(false))]);
    assert!(!core.commands().contains("two_run"));
    assert_eq!(store.0.borrow().saves, 0, "what the file said is not written back");

    store.0.borrow_mut().in_file.clear();
    core.note_changed(&settings);
    let taken = core.reload_due(1.0, &mut app).unwrap();
    assert_eq!(taken.plugins, [("two".to_owned(), PluginChange::Switched(true))]);
    assert!(core.commands().contains("two_run"));

    // Its own write comes back as a change of the file and finds nothing different
    assert!(core.disable_plugin("two"));
    core.note_changed(&settings);
    let taken = core.reload_due(1.0, &mut app).unwrap();
    assert_eq!(taken, Taken::default());
    assert!(!core.commands().contains("two_run"));

    // A file that does not read leaves the settings and the plugins as they were and says so
    store.0.borrow_mut().unreadable = Some("expected a closing brace".to_owned());
    core.note_changed(&settings);
    let taken = core.reload_due(1.0, &mut app).unwrap();
    assert!(taken.is_empty());
    assert!(app.notified.iter().any(|(text, error)| *error && text.contains("settings.hor doesn't read")));
    assert_eq!(store.0.borrow().disabled, ["two"]);
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn a_saved_keys_file_binds_the_commands_again_through_the_same_reload() {
    let root = scratch("keys-reload");
    std::fs::write(root.join("keys.hor"), "let keys = { go: \"F2\" };").unwrap();
    put(&root, "versioned", &versioned("v1"));
    let mut core = core_with(watching(&root));
    let mut app = App::with_ui();
    core.load_folder(&root.join("plugins"), false, &mut app);
    core.load_keys(&mut app);
    assert_eq!(core.commands().key_of("go"), "F2");

    std::fs::write(root.join("keys.hor"), "let keys = { go: \"F3\" };").unwrap();
    core.note_changed(root.join("keys.hor"));
    let taken = core.reload_due(1.0, &mut app).unwrap();
    assert!(taken.keys);
    assert_eq!(core.commands().key_of("go"), "F3");
    assert!(app.said.iter().any(|said| said == "keys.hor read again"));

    // A plugin run again takes the key the file gives, not the one it asks for
    std::fs::write(root.join("plugins").join("versioned").join("plugin.hor"), versioned("v2")).unwrap();
    core.note_changed(root.join("plugins").join("versioned").join("plugin.hor"));
    core.reload_due(1.0, &mut app).unwrap();
    assert_eq!(core.commands().key_of("go"), "F3");
    std::fs::remove_dir_all(root).ok();
}
