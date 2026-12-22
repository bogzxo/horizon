//! The host of the terminal plugins: the part that does not depend on a window. It keeps what the terminal object
//! changes (the commands, profiles, history, output rules, problem matchers, the callbacks plugins handed over, the
//! questions asked of the user) and asks the application, through a [`TerminalPanel`], for what only it has (tabs,
//! panes, the focused terminal, a place to show a list).
//!
//! Nothing a plugin hands over is run from inside a call the plugin is making. A command, an answer, a tick and a hook
//! are run by the application from its own loop: [`TerminalHostCore::pump`], [`tick`](TerminalHostCore::tick) and the
//! hook methods. That is also where what went wrong with a plugin is seen and the plugin switched off.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use horizon_hidl::Value;

use super::bridge::{Bridge, dispatch};
use super::error::HostError;
use super::members::HostMembers;
use super::panel::{HostSettings, TerminalPanel};
use super::spec;
use crate::commands::{CommandOwner, TerminalCommands};
use crate::hidl::plugin::{ApiMember, FILE, TerminalApi, TerminalPlugin};
use crate::history::HistoryStore;
use crate::output_rules::OutputHighlighter;
use crate::problems::ProblemMatcher;
use crate::profiles::ProfileSet;

/// How many callbacks one [`TerminalHostCore::pump`] runs at the most, so a command that runs itself cannot hold the
/// application. What is left is run by the next.
pub const PUMP_LIMIT: usize = 256;

/// What the host is, where it keeps things and which places a plugin may ask to open.
#[derive(Clone, Debug)]
pub struct TerminalHostOptions {
    /// Which program this is, the `host` of the terminal object.
    pub name: String,
    /// The program's version, the `version` of the terminal object.
    pub version: String,
    /// The names the terminal object is declared under in a plugin, `terminal` and any the program adds.
    pub names: Vec<String>,
    /// The file the history is kept in, `None` for one that lasts the run.
    pub history_path: Option<PathBuf>,
    pub history_limit: usize,
    /// Folders a plugin may ask to open files of (`open`), besides its own.
    pub open_roots: Vec<PathBuf>,
    /// Folders of programs with a screen of their own, `*.hor` files, besides the ones that come with the terminal.
    pub tui_folders: Vec<PathBuf>,
    /// The file `open_settings` opens when the program has no settings window.
    pub settings_file: Option<PathBuf>,
    /// The file `open_keys` opens.
    pub keys_file: Option<PathBuf>,
    /// The keys files, each over the ones before it, which say what key a command is on whenever it is registered. A
    /// file that is not there is skipped. Empty for an application that has none.
    pub keys_files: Vec<PathBuf>,
    /// The folders plugins are kept in, and whether the program comes with them. Only the user's (not built in) are
    /// watched for a saved change, and only for the plugins of those folders and the ones a change finds in them.
    pub plugin_folders: Vec<(PathBuf, bool)>,
    /// How long after the last of a burst of changes to a watched file they are taken in, in seconds.
    pub settle_seconds: f32,
    /// Whether a plugin that a change finds in a user's plugin folder, one that was not there when the application
    /// loaded them, is started. Off, it is listed as switched off until the user switches it on: nothing that was put
    /// in a folder runs only because it was put there.
    pub start_new_plugins: bool,
}

impl Default for TerminalHostOptions {
    fn default() -> Self {
        Self {
            name: "horizon".to_owned(),
            version: String::new(),
            names: vec!["terminal".to_owned()],
            history_path: None,
            history_limit: 1000,
            open_roots: Vec::new(),
            tui_folders: Vec::new(),
            settings_file: None,
            keys_file: None,
            keys_files: Vec::new(),
            plugin_folders: Vec::new(),
            settle_seconds: super::reload::SETTLE_SECONDS,
            start_new_plugins: false,
        }
    }
}

/// Something the host said to the user, kept for the application when its panel has nowhere to show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostMessage {
    pub text: String,
    pub error: bool,
}

/// A call to make when the application next pumps.
pub(super) enum Pending {
    /// A function a plugin handed over, with the terminal object first if it takes it.
    Call {
        plugin: String,
        function: Value,
        args: Vec<Value>,
        terminal_first: bool,
    },
    /// A command of the host's own: a member of the terminal object with fixed arguments.
    Member {
        member: &'static str,
        args: Vec<Value>,
    },
}

/// What is done with the answer to a question.
pub(super) enum Then {
    Plugin { plugin: String, function: Value },
    PutOnPrompt(Vec<String>),
    ScrollToBlock(Vec<usize>),
    RunCommand(Vec<String>),
    NewTabWith(Vec<String>),
    TogglePlugin(Vec<String>),
    RenameTab(usize),
    RenamePane,
    Find,
}

pub(super) struct Prompt {
    pub id: u64,
    pub then: Then,
}

/// Everything the terminal object changes. Apart from the plugins so a call a plugin makes can borrow it.
pub(super) struct HostState {
    pub options: TerminalHostOptions,
    pub commands: TerminalCommands,
    pub profiles: ProfileSet,
    pub history: HistoryStore,
    pub highlighter: OutputHighlighter,
    pub matchers: Vec<ProblemMatcher>,
    pub matchers_version: u32,
    pub settings: Box<dyn HostSettings>,
    pub queue: Rc<RefCell<VecDeque<Pending>>>,
    pub ticking: Vec<(String, Value)>,
    pub prompts: Vec<Prompt>,
    pub next_prompt: u64,
    pub owners: Vec<String>,
    pub folders: Vec<(String, PathBuf)>,
    pub plugin_list: Vec<PluginRow>,
    pub messages: Vec<HostMessage>,
    /// The files that changed and are waiting for their burst to settle.
    pub changes: super::reload::Changes,
    /// The members the application added to the terminal object.
    pub members: Vec<super::members::MemberSet>,
    /// The plugins that are switched off, for a host whose settings keep no list of them: the run's own.
    pub run_disabled: Vec<String>,
}

/// What `plugins` lists, kept apart from the plugins themselves so a call can read it.
#[derive(Clone, Debug)]
pub(super) struct PluginRow {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

impl HostState {
    pub fn owner_of(&mut self, plugin: &str) -> CommandOwner {
        let at = self.owners.iter().position(|o| o == plugin).unwrap_or_else(|| {
            self.owners.push(plugin.to_owned());
            self.owners.len() - 1
        });
        CommandOwner(at as u64 + 1)
    }

    pub fn message(&mut self, text: impl Into<String>, error: bool) {
        self.messages.push(HostMessage {
            text: text.into(),
            error,
        });
    }

    pub fn forget(&mut self, plugin: &str) {
        let owner = self.owner_of(plugin);
        self.commands.unregister(owner);
        self.ticking.retain(|(p, _)| p != plugin);
        self.queue.borrow_mut().retain(|pending| match pending {
            Pending::Call { plugin: p, .. } => p != plugin,
            Pending::Member { .. } => true,
        });
        self.prompts.retain(|prompt| match &prompt.then {
            Then::Plugin { plugin: p, .. } => p != plugin,
            _ => true,
        });
    }
}

/// The host of the terminal plugins of an application.
pub struct TerminalHostCore {
    pub(super) state: HostState,
    pub(super) plugins: Vec<TerminalPlugin>,
    print: Rc<dyn Fn(&str)>,
}

impl TerminalHostCore {
    /// A host with the settings the application keeps and the profiles it opens tabs of.
    #[must_use]
    pub fn new(
        options: TerminalHostOptions,
        settings: Box<dyn HostSettings>,
        profiles: ProfileSet,
    ) -> Self {
        let history = HistoryStore::new(options.history_path.clone(), options.history_limit);
        Self {
            state: HostState {
                commands: TerminalCommands::new(),
                profiles,
                history,
                highlighter: OutputHighlighter::new(),
                matchers: ProblemMatcher::shipped(),
                matchers_version: 0,
                settings,
                queue: Rc::new(RefCell::new(VecDeque::new())),
                ticking: Vec::new(),
                prompts: Vec::new(),
                next_prompt: 1,
                owners: Vec::new(),
                folders: Vec::new(),
                plugin_list: Vec::new(),
                messages: Vec::new(),
                changes: super::reload::Changes::default(),
                members: Vec::new(),
                run_disabled: Vec::new(),
                options,
            },
            plugins: Vec::new(),
            print: Rc::new(|_| {}),
        }
    }

    /// Where what a plugin `print`s goes.
    pub fn set_print(&mut self, print: impl Fn(&str) + 'static) {
        self.print = Rc::new(print);
    }

    #[must_use]
    pub fn options(&self) -> &TerminalHostOptions {
        &self.state.options
    }

    #[must_use]
    pub fn commands(&self) -> &TerminalCommands {
        &self.state.commands
    }

    pub fn commands_mut(&mut self) -> &mut TerminalCommands {
        &mut self.state.commands
    }

    #[must_use]
    pub fn profiles(&self) -> &ProfileSet {
        &self.state.profiles
    }

    pub fn profiles_mut(&mut self) -> &mut ProfileSet {
        &mut self.state.profiles
    }

    pub fn history(&mut self) -> &mut HistoryStore {
        &mut self.state.history
    }

    /// The output rules, the shipped ones and what plugins added.
    #[must_use]
    pub fn highlighter(&self) -> &OutputHighlighter {
        &self.state.highlighter
    }

    /// The problem matchers, the shipped ones and what plugins added or replaced.
    #[must_use]
    pub fn problem_matchers(&self) -> &[ProblemMatcher] {
        &self.state.matchers
    }

    /// Goes up when the problem matchers change, so the terminals read their output with the new ones.
    #[must_use]
    pub fn problem_matchers_version(&self) -> u32 {
        self.state.matchers_version
    }

    #[must_use]
    pub fn settings(&self) -> &dyn HostSettings {
        self.state.settings.as_ref()
    }

    pub fn settings_mut(&mut self) -> &mut dyn HostSettings {
        self.state.settings.as_mut()
    }

    #[must_use]
    pub fn plugins(&self) -> &[TerminalPlugin] {
        &self.plugins
    }

    /// What the host said that its panel had nowhere to show, oldest first, emptied.
    pub fn take_messages(&mut self) -> Vec<HostMessage> {
        std::mem::take(&mut self.state.messages)
    }

    /// Keeps something for the application to read with [`take_messages`](Self::take_messages), for a host that has
    /// something to say to the user and no place to say it.
    pub fn keep_message(&mut self, text: impl Into<String>, error: bool) {
        self.state.message(text, error);
    }

    /// Whether a callback is waiting for the next [`pump`](Self::pump).
    #[must_use]
    pub fn has_pending(&self) -> bool {
        !self.state.queue.borrow().is_empty()
    }

    /// How many questions are waiting for an answer.
    #[must_use]
    pub fn questions_waiting(&self) -> usize {
        self.state.prompts.len()
    }

    /// The functions of the terminal object, described, for an editor's completion.
    #[must_use]
    pub fn api_functions() -> &'static [spec::ApiFunction] {
        spec::CORE_FUNCTIONS
    }

    /// Adds members to the terminal object that are the application's own (Hex's `file`, `workspace`, `problem`,
    /// `clear_problems`), answered by `handler`, which is given nothing of the host (see [`HostMembers`]). Added before
    /// any plugin is loaded: a plugin is handed the terminal object as it is when it loads, and the same names have to be
    /// there for every plugin and every load. A name that is not a plain lower case word, one the terminal object has
    /// already (a plugin cannot be given another meaning of `say`) or one added before is refused, and nothing is added.
    pub fn add_members(
        &mut self,
        functions: &[spec::ApiFunction],
        handler: impl HostMembers + 'static,
    ) -> Result<(), HostError> {
        if !self.plugins.is_empty() {
            return Err(HostError::denied(
                "members are added before the first plugin is loaded.",
            ));
        }
        super::members::check(&self.state.members, functions)?;
        self.state.members.push(super::members::MemberSet {
            functions: functions.to_vec(),
            handler: Box::new(handler),
        });
        Ok(())
    }

    /// Every function of the terminal object a plugin has here, the terminal's own and the application's, described,
    /// for an editor's completion or a file that lists them (C# `ApiFile`).
    #[must_use]
    pub fn member_functions(&self) -> Vec<spec::ApiFunction> {
        spec::functions()
            .copied()
            .chain(self.state.members.iter().flat_map(|set| set.functions.iter().copied()))
            .collect()
    }

    /// The terminal object as the plugin `plugin` is handed it.
    #[must_use]
    pub fn api_for(&self, plugin: &str, folder: &Path) -> TerminalApi {
        let members = spec::functions()
            .copied()
            .chain(self.state.members.iter().flat_map(|set| set.functions.iter().copied()))
            .map(|f| ApiMember::new(f.name, f.arity))
            .collect();
        let mut api = TerminalApi::new(self.state.options.names.clone(), members);
        for (name, _) in spec::CONSTANTS {
            let value = match *name {
                "plugin_folder" => folder.to_string_lossy().into_owned(),
                "host" => self.state.options.name.clone(),
                "version" => self.state.options.version.clone(),
                _ => platform().to_owned(),
            };
            api = api.with_value(*name, value);
        }
        let _ = plugin;
        api
    }

    // ----- Plugins ---------------------------------------------------------------------------------------------------

    pub(super) fn position(&self, id: &str) -> Option<usize> {
        self.plugins.iter().position(|p| p.id() == id)
    }

    pub(super) fn row(&mut self, id: &str, name: &str, enabled: bool) {
        match self.state.plugin_list.iter_mut().find(|r| r.id == id) {
            Some(row) => {
                row.name = name.to_owned();
                row.enabled = enabled;
            }
            None => self.state.plugin_list.push(PluginRow {
                id: id.to_owned(),
                name: name.to_owned(),
                enabled,
            }),
        }
    }

    /// Loads a plugin from its folder, `plugin.hor`, and runs it. False with the plugin's
    /// [`failed`](TerminalPlugin::failed) saying why when it didn't run. One already loaded under that folder's name is
    /// replaced.
    pub fn load_plugin(
        &mut self,
        folder: impl Into<PathBuf>,
        built_in: bool,
        panel: &mut dyn TerminalPanel,
    ) -> bool {
        self.load_with(folder.into(), built_in, None, panel)
    }

    /// [`load_plugin`](Self::load_plugin) with the text of `plugin.hor` given, for a host that keeps its plugins
    /// somewhere other than the disk and for tests.
    pub fn load_plugin_source(
        &mut self,
        folder: impl Into<PathBuf>,
        source: &str,
        panel: &mut dyn TerminalPanel,
    ) -> bool {
        self.load_with(folder.into(), false, Some(source), panel)
    }

    pub(super) fn load_with(
        &mut self,
        folder: PathBuf,
        built_in: bool,
        source: Option<&str>,
        panel: &mut dyn TerminalPanel,
    ) -> bool {
        let mut plugin = TerminalPlugin::new(&folder, built_in);
        let id = plugin.id();
        if let Some(at) = self.position(&id) {
            self.plugins.remove(at);
            self.state.forget(&id);
        }
        self.state.folders.retain(|(p, _)| *p != id);
        self.state.folders.push((id.clone(), folder.clone()));
        // One of the user's that the settings say is switched off is known and listed, and not run. Those that come
        // with the program are always on
        if !built_in && self.is_disabled(&id) {
            let name = plugin.name().to_owned();
            self.row(&id, &name, false);
            self.plugins.push(plugin);
            return false;
        }
        plugin.set_enabled(true);
        let api = self.api_for(&id, &folder);
        let print = Rc::clone(&self.print);
        let printed = move |text: &str| print(text);
        let ran = {
            let mut bridge = Bridge::new(&mut self.state, panel);
            match source {
                Some(text) => plugin.load_source(text, &api, &mut bridge, printed),
                None => plugin.load(&api, &mut bridge, printed),
            }
        };
        let name = plugin.name().to_owned();
        self.row(&id, &name, true);
        self.plugins.push(plugin);
        self.settle(&id, panel);
        ran
    }

    /// Loads every folder of `root` that has a `plugin.hor`, in the order of their names, and says how many ran.
    pub fn load_folder(
        &mut self,
        root: &Path,
        built_in: bool,
        panel: &mut dyn TerminalPanel,
    ) -> usize {
        let Ok(entries) = std::fs::read_dir(root) else {
            return 0;
        };
        let mut folders: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.join(FILE).is_file())
            .collect();
        folders.sort();
        folders
            .into_iter()
            .filter(|folder| self.load_plugin(folder.clone(), built_in, panel))
            .count()
    }

    /// Switches a plugin off, its commands, ticks and questions with it, and keeps that in the settings
    /// (`disabled_plugins`). One that comes with the program stays on, as in C#, and the user is told. False for a
    /// plugin there is none of or one that stays on. A setting that could not be kept is said in
    /// [`take_messages`](Self::take_messages), the plugin is off for the run all the same.
    pub fn disable_plugin(&mut self, id: &str) -> bool {
        let Some(at) = self.position(id) else {
            return false;
        };
        if self.plugins[at].built_in() {
            let text = format!(
                "{} comes with the terminal and stays on",
                self.plugins[at].name()
            );
            self.state.message(text, false);
            return false;
        }
        self.switch_off(at);
        self.remember_enabled(id, false);
        true
    }

    /// The plugin at a place switched off for the run, what it registered and asked for let go of. Not kept.
    pub(super) fn switch_off(&mut self, at: usize) {
        let id = self.plugins[at].id();
        self.plugins[at].set_enabled(false);
        self.plugins[at].unload();
        self.state.forget(&id);
        let name = self.plugins[at].name().to_owned();
        self.row(&id, &name, false);
    }

    /// Switches a plugin on again, its file read again, and keeps that in the settings.
    pub fn enable_plugin(&mut self, id: &str, panel: &mut dyn TerminalPanel) -> bool {
        let Some(at) = self.position(id) else {
            return false;
        };
        let folder = self.plugins[at].folder().to_path_buf();
        self.remember_enabled(id, true);
        self.load_with(folder, self.plugins[at].built_in(), None, panel)
    }

    /// The setting that lists the plugins of the user's that are switched off, by the name of their folder.
    pub const DISABLED_SETTING: &'static str = "disabled_plugins";

    /// The names of the plugins that are switched off now: what the settings say when they have the list, the run's own
    /// when the application keeps none.
    #[must_use]
    pub fn disabled_plugins(&self) -> Vec<String> {
        match self.state.settings.get(Self::DISABLED_SETTING) {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect(),
            _ => self.state.run_disabled.clone(),
        }
    }

    /// Whether the plugin of a folder name is switched off, names compared without regard to ASCII case as C# does.
    #[must_use]
    pub fn is_disabled(&self, id: &str) -> bool {
        self.disabled_plugins()
            .iter()
            .any(|name| name.eq_ignore_ascii_case(id))
    }

    /// Puts a plugin on the list of the switched off or takes it off, and saves the settings when they have the list.
    fn remember_enabled(&mut self, id: &str, on: bool) {
        let mut names = self.disabled_plugins();
        names.retain(|name| !name.eq_ignore_ascii_case(id));
        if !on {
            names.push(id.to_owned());
        }
        names.sort_by_key(|name| name.to_ascii_lowercase());
        self.state.run_disabled.clone_from(&names);
        if self.state.settings.get(Self::DISABLED_SETTING).is_none() {
            return;
        }
        let value = Value::Array(names.into_iter().map(Value::String).collect());
        let kept = self
            .state
            .settings
            .set(Self::DISABLED_SETTING, &value)
            .and_then(|()| {
                self.state.settings.apply();
                self.state.settings.save()
            });
        if let Err(why) = kept {
            self.state.message(
                format!("whether {id} is on could not be kept, {why}"),
                true,
            );
        }
    }

    /// What happened to a plugin in a call: if it went wrong it is switched off and the user is told.
    fn settle(&mut self, id: &str, panel: &mut dyn TerminalPanel) {
        let Some(at) = self.position(id) else { return };
        let Some(why) = self.plugins[at].failed().map(str::to_owned) else {
            return;
        };
        if self.state.plugin_list.iter().any(|r| r.id == id && !r.enabled) {
            return;
        }
        self.state.forget(id);
        let name = self.plugins[at].name().to_owned();
        self.row(id, &name, false);
        let text = format!("the plugin {name} went wrong and is switched off: {why}");
        super::bridge::say_error(&mut self.state, panel, &text);
    }

    // ----- Commands of the host's own --------------------------------------------------------------------------------

    /// Registers the commands every host has by name (`new_tab`, `split_right`, `find`, ...), each running the member of
    /// the terminal object it is named for with the arguments it needs, so a key or the palette does what a plugin's
    /// call does. They are run by [`pump`](Self::pump).
    pub fn register_builtin_commands(&mut self) {
        for (name, title, member, args) in BUILTIN_COMMANDS {
            let queue = Rc::clone(&self.state.queue);
            let values: Vec<Value> = args.iter().map(Arg::value).collect();
            let member: &'static str = member;
            self.state.commands.register(
                *name,
                *title,
                move || {
                    queue.borrow_mut().push_back(Pending::Member {
                        member,
                        args: values.clone(),
                    });
                },
                "",
                None,
            );
        }
    }

    // ----- Running what was handed over ------------------------------------------------------------------------------

    /// Runs what is waiting: the commands that were run, the answers given. A callback that asks for another is run
    /// too, up to [`PUMP_LIMIT`] in all. Says how many ran.
    pub fn pump(&mut self, panel: &mut dyn TerminalPanel) -> usize {
        let mut ran = 0;
        while ran < PUMP_LIMIT {
            let next = self.state.queue.borrow_mut().pop_front();
            let Some(pending) = next else { break };
            ran += 1;
            match pending {
                Pending::Call {
                    plugin,
                    function,
                    args,
                    terminal_first,
                } => self.call_back(&plugin, &function, args, terminal_first, panel),
                Pending::Member { member, .. } if member == HISTORY_TOGGLE => {
                    super::bridge::toggle_history(&mut self.state, panel);
                }
                Pending::Member { member, args } => {
                    if let Err(error) = dispatch(&mut self.state, panel, "", member, &args) {
                        let text = format!("{member}: {error}");
                        super::bridge::say_error(&mut self.state, panel, &text);
                    }
                }
            }
        }
        ran
    }

    fn call_back(
        &mut self,
        id: &str,
        function: &Value,
        args: Vec<Value>,
        terminal_first: bool,
        panel: &mut dyn TerminalPanel,
    ) {
        let Some(at) = self.position(id) else { return };
        let mut given = Vec::with_capacity(args.len() + 1);
        if terminal_first {
            given.push(self.plugins[at].api().cloned().unwrap_or(Value::Null));
        }
        given.extend(args);
        {
            let mut bridge = Bridge::new(&mut self.state, panel);
            self.plugins[at].invoke(function, &given, &mut bridge);
        }
        self.settle(id, panel);
    }

    /// Calls the functions plugins asked to have called every tick, with the terminal object and how long the tick was.
    pub fn tick(&mut self, seconds: f32, panel: &mut dyn TerminalPanel) {
        let ticking = self.state.ticking.clone();
        for (plugin, function) in ticking {
            self.call_back(
                &plugin,
                &function,
                vec![Value::Number(f64::from(seconds))],
                true,
                panel,
            );
        }
    }

    /// Calls a hook (`on_start`, ...) of every plugin that has it.
    pub fn raise(&mut self, hook: &str, args: &[Value], panel: &mut dyn TerminalPanel) {
        let ids: Vec<String> = self.plugins.iter().map(TerminalPlugin::id).collect();
        for id in ids {
            let Some(at) = self.position(&id) else { continue };
            {
                let mut bridge = Bridge::new(&mut self.state, panel);
                self.plugins[at].raise(hook, args, &mut bridge);
            }
            self.settle(&id, panel);
        }
    }

    /// The program is up and the first tab is open.
    pub fn started(&mut self, panel: &mut dyn TerminalPanel) {
        self.raise("on_start", &[], panel);
    }

    /// A tab opened, closed, renamed or another one was picked.
    pub fn tabs_changed(&mut self, panel: &mut dyn TerminalPanel) {
        self.raise("on_tabs", &[], panel);
    }

    /// The keyboard went to another terminal.
    pub fn focus_changed(&mut self, panel: &mut dyn TerminalPanel) {
        self.raise("on_focus", &[], panel);
    }

    /// A shell ended.
    pub fn shell_exited(&mut self, code: i32, panel: &mut dyn TerminalPanel) {
        self.raise("on_exit", &[Value::Number(f64::from(code))], panel);
    }

    pub fn theme_changed(&mut self, name: &str, panel: &mut dyn TerminalPanel) {
        self.raise("on_theme", &[Value::String(name.to_owned())], panel);
    }

    /// A line was run in a shell: put in the history and given to the plugins. False for a line the history leaves out
    /// (a blank one, the same as the last).
    pub fn line_run(&mut self, line: &str, panel: &mut dyn TerminalPanel) -> bool {
        let added = self.state.history.add(line);
        self.raise("on_line", &[Value::String(line.to_owned())], panel);
        added
    }

    // ----- Answers ---------------------------------------------------------------------------------------------------

    /// The answer to a question asked with `choose` (or one of the host's own lists): the place of the one picked,
    /// `None` for none. False when nothing was asked under that id.
    pub fn answer_choice(
        &mut self,
        id: u64,
        picked: Option<usize>,
        panel: &mut dyn TerminalPanel,
    ) -> bool {
        let Some(at) = self.state.prompts.iter().position(|p| p.id == id) else {
            return false;
        };
        let prompt = self.state.prompts.remove(at);
        let Some(index) = picked else { return true };
        match prompt.then {
            Then::Plugin { plugin, function } => self.state.queue.borrow_mut().push_back(
                Pending::Call {
                    plugin,
                    function,
                    args: vec![Value::Number(index as f64)],
                    terminal_first: false,
                },
            ),
            Then::PutOnPrompt(lines) => {
                if let Some(line) = lines.get(index) {
                    let line = line.clone();
                    if let Err(error) = super::bridge::put_on_prompt(panel, &line) {
                        super::bridge::say_error(&mut self.state, panel, error.message());
                    }
                }
            }
            Then::ScrollToBlock(blocks) => {
                if let (Some(&block), Some(view)) = (blocks.get(index), panel.focused_view()) {
                    if let Err(error) = view.scroll_to_block(block) {
                        super::bridge::say_error(&mut self.state, panel, error.message());
                    }
                }
            }
            Then::RunCommand(names) => {
                if let Some(name) = names.get(index) {
                    self.state.commands.run(name);
                }
            }
            Then::NewTabWith(ids) => {
                if let Some(profile) = ids
                    .get(index)
                    .and_then(|id| self.state.profiles.profile_called(id))
                    .cloned()
                {
                    if let Err(error) = panel.new_tab(Some(&profile), None) {
                        super::bridge::say_error(&mut self.state, panel, error.message());
                    }
                }
            }
            Then::TogglePlugin(ids) => {
                if let Some(id) = ids.get(index).cloned() {
                    let on = self
                        .state
                        .plugin_list
                        .iter()
                        .any(|r| r.id == id && r.enabled);
                    if on {
                        self.disable_plugin(&id);
                    } else {
                        self.enable_plugin(&id, panel);
                    }
                }
            }
            Then::RenameTab(_) | Then::RenamePane | Then::Find => {}
        }
        true
    }

    /// The answer to a question asked with `ask`: the text, `None` for cancelled. False when nothing was asked under
    /// that id.
    pub fn answer_text(
        &mut self,
        id: u64,
        text: Option<String>,
        panel: &mut dyn TerminalPanel,
    ) -> bool {
        let Some(at) = self.state.prompts.iter().position(|p| p.id == id) else {
            return false;
        };
        let prompt = self.state.prompts.remove(at);
        let Some(text) = text else { return true };
        let result = match prompt.then {
            Then::Plugin { plugin, function } => {
                self.state.queue.borrow_mut().push_back(Pending::Call {
                    plugin,
                    function,
                    args: vec![Value::String(text)],
                    terminal_first: false,
                });
                Ok(())
            }
            Then::RenameTab(index) => panel.rename_tab(index, &text),
            Then::RenamePane => panel.rename_pane(&text),
            Then::Find => dispatch(
                &mut self.state,
                panel,
                "",
                "find",
                &[Value::String(text)],
            )
            .map(|_| ()),
            _ => Ok(()),
        };
        if let Err(error) = result {
            super::bridge::say_error(&mut self.state, panel, error.message());
        }
        true
    }

    /// A call on the terminal object made by the application itself, as a plugin would make it, for a host that wants
    /// to do what a command does without the command. `plugin` is the folder name of whoever is asking, empty for the
    /// host.
    pub fn call(
        &mut self,
        plugin: &str,
        member: &str,
        args: &[Value],
        panel: &mut dyn TerminalPanel,
    ) -> Result<Value, HostError> {
        dispatch(&mut self.state, panel, plugin, member, args)
    }
}

/// `windows`, `mac` or `linux`, the `platform` of the terminal object.
#[must_use]
pub fn platform() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else {
        "linux"
    }
}

/// An argument of a command of the host's own.
enum Arg {
    Text(&'static str),
    Number(f64),
}

impl Arg {
    fn value(&self) -> Value {
        match self {
            Self::Text(text) => Value::String((*text).to_owned()),
            Self::Number(number) => Value::Number(*number),
        }
    }
}

/// The commands `register_builtin_commands` puts in: name, title, the member of the terminal object it runs, and what it
/// is run with.
const BUILTIN_COMMANDS: &[(&str, &str, &str, &[Arg])] = &[
    ("new_tab", "New tab", "new_tab", &[]),
    ("new_tab_with", "New tab with a shell", "new_tab_with", &[]),
    ("close_tab", "Close tab", "close_tab", &[]),
    ("next_tab", "Next tab", "next_tab", &[]),
    ("previous_tab", "Previous tab", "previous_tab", &[]),
    ("ask_rename", "Rename tab", "ask_rename", &[]),
    ("split_right", "Split right", "split", &[Arg::Text("right")]),
    ("split_down", "Split down", "split", &[Arg::Text("down")]),
    ("close_pane", "Close pane", "close_pane", &[]),
    ("zoom_pane", "Zoom pane", "zoom_pane", &[]),
    ("focus_left", "Focus the pane on the left", "focus", &[Arg::Text("left")]),
    ("focus_right", "Focus the pane on the right", "focus", &[Arg::Text("right")]),
    ("focus_up", "Focus the pane above", "focus", &[Arg::Text("up")]),
    ("focus_down", "Focus the pane below", "focus", &[Arg::Text("down")]),
    ("palette", "Command palette", "palette", &[]),
    ("keys", "Keys", "keys", &[]),
    ("plugins", "Plugins", "plugins", &[]),
    ("open_settings", "Settings", "open_settings", &[]),
    ("open_keys", "Edit keys", "open_keys", &[]),
    ("copy", "Copy", "copy", &[]),
    ("zoom_in", "Bigger text", "zoom", &[Arg::Number(1.0)]),
    ("zoom_out", "Smaller text", "zoom", &[Arg::Number(-1.0)]),
    ("zoom_reset", "Text as it comes", "zoom", &[Arg::Number(0.0)]),
    ("clear_history", "Forget the history", "clear_history", &[]),
    ("jump_previous_command", "Previous command", "jump_command", &[Arg::Number(-1.0)]),
    ("jump_next_command", "Next command", "jump_command", &[Arg::Number(1.0)]),
    ("select_output", "Select the last output", "select_output", &[]),
    ("copy_output", "Copy the last output", "copy_output", &[]),
    ("rerun", "Run the last command again", "rerun", &[]),
    ("list_commands", "Commands of this terminal", "list_commands", &[]),
    ("find", "Find", "find", &[]),
    ("find_next", "Find next", "find_next", &[Arg::Number(1.0)]),
    ("find_previous", "Find previous", "find_next", &[Arg::Number(-1.0)]),
    ("find_clear", "Clear the find", "find_clear", &[]),
    ("history_search", "Search the history", "history_search", &[]),
    ("run_in_split", "Run the line in a split", "run_in_split", &[]),
    ("broadcast", "Type into every pane", "broadcast", &[]),
    ("close_whole_tab", "Close tab", "close_tab", &[]),
    ("tab_1", "Tab 1", "select_tab", &[Arg::Number(0.0)]),
    ("tab_2", "Tab 2", "select_tab", &[Arg::Number(1.0)]),
    ("tab_3", "Tab 3", "select_tab", &[Arg::Number(2.0)]),
    ("tab_4", "Tab 4", "select_tab", &[Arg::Number(3.0)]),
    ("tab_5", "Tab 5", "select_tab", &[Arg::Number(4.0)]),
    ("move_tab_left", "Move tab left", "step_tab", &[Arg::Number(-1.0)]),
    ("move_tab_right", "Move tab right", "step_tab", &[Arg::Number(1.0)]),
    ("swap_pane_left", "Swap pane left", "swap_pane", &[Arg::Text("left")]),
    ("swap_pane_right", "Swap pane right", "swap_pane", &[Arg::Text("right")]),
    ("swap_pane_up", "Swap pane up", "swap_pane", &[Arg::Text("up")]),
    ("swap_pane_down", "Swap pane down", "swap_pane", &[Arg::Text("down")]),
    ("rename_pane", "Rename pane", "rename_pane", &[]),
    ("previous_command", "Previous command", "jump_command", &[Arg::Number(-1.0)]),
    ("next_command", "Next command", "jump_command", &[Arg::Number(1.0)]),
    ("scroll_top", "To the top of the scrollback", "scroll", &[Arg::Text("top")]),
    ("scroll_bottom", "To the bottom, where the shell is", "scroll", &[Arg::Text("bottom")]),
    ("clear", "Clear the screen", "feed", &[Arg::Text("\u{1b}[H\u{1b}[2J\u{1b}[3J")]),
    ("history_toggle", "Toggle history on the arrows", HISTORY_TOGGLE, &[]),
    ("tui_files", "TUI \u{b7} Files, a file picker", "tui", &[Arg::Text("files")]),
    ("tui_git", "TUI \u{b7} Git, the status and the log", "tui", &[Arg::Text("git")]),
    ("tui_processes", "TUI \u{b7} Processes", "tui", &[Arg::Text("processes")]),
    ("tui_settings", "TUI \u{b7} Settings in the terminal", "tui", &[Arg::Text("settings")]),
    ("tui_repl", "TUI \u{b7} HIDL with a list of names", "tui", &[Arg::Text("repl"), Arg::Text("split")]),
];

/// The one built-in command that is not a single member of the terminal object: it reads a setting and turns it over.
const HISTORY_TOGGLE: &str = "history_toggle";
