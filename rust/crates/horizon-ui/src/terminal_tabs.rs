//! Terminals in tabs: shells in split panes, the tasks that run in tabs of their own, and the row above them that says how each
//! of them stands.
//!
//! [`TerminalTabs`] is a whole terminal for a tool. It finds the shells of the machine, starts them so that they say where their
//! commands begin and end, reads problems out of what compilers write, and keeps its commands on the keys of `keys.hor`. It starts
//! nothing and writes nothing before the program asks for it, and what only the program can do comes out of
//! [`take_events`](TerminalTabs::take_events). The panes are [`TerminalSplits`](crate::terminal_widget::TerminalSplits) of
//! [`TerminalWidget`](crate::terminal_widget::TerminalWidget), which know nothing of tabs, shells and keys.

mod commands;
mod events;
mod keys;
mod on_save;
#[cfg(not(target_arch = "wasm32"))]
mod shells;
mod strip;
mod tab;
mod tasks;
#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent};
use horizon_terminal::commands::TerminalCommands;
#[cfg(not(target_arch = "wasm32"))]
use horizon_terminal::host::{InMemoryTerminalBridge, TerminalEvent as ProcessEvent, TerminalProcessConfig};
use horizon_terminal::output_rules::OutputHighlighter;
use horizon_terminal::problems::ProblemReader;
#[cfg(not(target_arch = "wasm32"))]
use horizon_terminal::profiles::machine::WslPrefetch;
use horizon_terminal::profiles::{Platform, Probes, ProfileCache, ProfileSet, TerminalProfile, WslAnswer, wsl_profile};
use horizon_terminal::sessions::{Session, SessionPane};
use horizon_terminal::settings::TerminalSettings;
use horizon_terminal::split_tree::{NodeId, SplitDirection, SplitOrientation};

pub use self::events::{TerminalBellMode, TerminalEvent, TerminalOptions, TerminalStartIn, TerminalStatusSnapshot};
use self::on_save::OnSave;
use self::strip::Strip;
pub use self::strip::StripShown;
pub use self::tab::{TerminalTab, TerminalTabId, title_says_nothing};
use self::tasks::{TaskWatch, WaitingText};
pub use self::tasks::{TerminalProblem, build_task_command, code_after, code_of, same_path};
use crate::accessibility::{AccessNode, Role};
use crate::empty_state::EmptyState;
use crate::terminal_widget::{
    ACTION_BELL, ACTION_BLOCK_PREFIX, ACTION_EXIT, ACTION_LINK_PREFIX, ACTION_PANES, ACTION_PANES_CLOSED, ACTION_REQUEST_PREFIX,
    ACTION_TITLE, Closed, FeatureSettings, TerminalPalette, TerminalSplits, TerminalWidget,
};
use crate::theme::Theme;
use crate::{Action, Cursor, EventCtx, Paint, Widget};

/// How long the tabs have to stay as they are until their session is worth writing, in seconds.
const SESSION_DEBOUNCE_SECS: f32 = 3.0;
/// The most commands that are looked through for one that ran.
const MOST_RECENT_COMMANDS: usize = 500;

type FileExistsFn = Rc<dyn Fn(&str) -> bool>;
type OnLine = dyn FnMut(TerminalTabId, &str);
type FindProgram = Arc<dyn Fn(&str) -> Option<PathBuf> + Send + Sync>;

/// The clock of the program, see [`TerminalTabs::set_time`].
#[derive(Clone)]
struct Clock {
    seconds: Rc<dyn Fn() -> f64>,
    of_day: Rc<dyn Fn() -> String>,
}

impl Clock {
    fn give(&self, pane: &mut TerminalWidget) {
        let Self { seconds, of_day } = self.clone();
        pane.set_time(move || seconds(), move || of_day());
    }
}

/// The terminals of a program in tabs, see [the module](self).
pub struct TerminalTabs {
    options: TerminalOptions,
    profiles: ProfileSet,
    profile_cache: ProfileCache,
    commands: TerminalCommands,
    tabs: Vec<TerminalTab>,
    active_tab: Option<TerminalTabId>,
    next_tab_id: u64,

    palette: Option<TerminalPalette>,
    font: Font,
    time: Option<Clock>,

    workspace_root: Option<String>,
    active_file_dir: Option<String>,
    file_exists: Option<FileExistsFn>,
    find_program: Option<FindProgram>,
    on_line: Option<Rc<RefCell<OnLine>>>,
    /// Where the terminal keeps what it gives the shells, `None` for shells that start as they are.
    shell_folder: Option<PathBuf>,
    /// The shells of this machine were looked for, and which WSL distributions there are isn't known yet.
    waits_for_wsl: bool,

    events: Rc<RefCell<Vec<TerminalEvent>>>,
    problems: Rc<RefCell<Vec<TerminalProblem>>>,
    pending_exits: Rc<RefCell<Vec<(TerminalTabId, Option<i32>)>>>,
    waiting_texts: Vec<WaitingText>,
    task_watches: Vec<TaskWatch>,
    on_save: Vec<OnSave>,

    last_session_shape: u64,
    session_dirty_timer: f32,
    /// Where it was last laid out in the window, for files that are let go over it.
    last_bounds: Cell<Rect>,
    /// `keys.hor` files over the usual keys, the user's last.
    keys_files: Vec<PathBuf>,
    #[cfg(not(target_arch = "wasm32"))]
    wsl_prefetch: Option<WslPrefetch>,
    strip: Strip,
    /// What stands there without a terminal.
    empty: EmptyState,
}

impl Default for TerminalTabs {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalTabs {
    /// No terminal yet, with the usual options.
    #[must_use]
    pub fn new() -> Self {
        Self::with_options(TerminalOptions::default())
    }

    /// No terminal yet. No shell is started and nothing is read from the disk.
    #[must_use]
    pub fn with_options(mut options: TerminalOptions) -> Self {
        let mut commands = TerminalCommands::new();
        keys::register_terminal_commands(&mut commands);
        let problems = commands::load_key_layers(&mut commands, &[]);
        let events = problems
            .into_iter()
            .map(|text| TerminalEvent::StatusMessage { text, error: true })
            .collect();
        options.font_size = options.font_size.clamp(6.0, 96.0);
        let mut tabs = Self {
            options,
            profiles: ProfileSet::new(),
            profile_cache: ProfileCache::default(),
            commands,
            tabs: Vec::new(),
            active_tab: None,
            next_tab_id: 1,
            palette: None,
            font: Font::mono(),
            time: None,
            workspace_root: None,
            active_file_dir: None,
            file_exists: None,
            find_program: None,
            on_line: None,
            shell_folder: None,
            waits_for_wsl: false,
            events: Rc::new(RefCell::new(events)),
            problems: Rc::default(),
            pending_exits: Rc::default(),
            waiting_texts: Vec::new(),
            task_watches: Vec::new(),
            on_save: Vec::new(),
            last_session_shape: 0,
            session_dirty_timer: -1.0,
            last_bounds: Cell::new(Rect::ZERO),
            keys_files: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            wsl_prefetch: None,
            strip: Strip::default(),
            empty: EmptyState::new("terminal", "No terminal open", "").with_button("New Terminal"),
        };
        tabs.sync_strip();
        tabs
    }

    /// The clock that says how long a command runs, in seconds from any start, and the time of day that stands at a command.
    pub fn set_time(&mut self, seconds: impl Fn() -> f64 + 'static, of_day: impl Fn() -> String + 'static) {
        let time = Clock {
            seconds: Rc::new(seconds),
            of_day: Rc::new(of_day),
        };
        self.each_pane(|pane| time.give(pane));
        self.time = Some(time);
    }

    fn each_pane(&mut self, mut change: impl FnMut(&mut TerminalWidget)) {
        for tab in &mut self.tabs {
            for id in tab.splits.panes() {
                if let Some(pane) = tab.splits.pane_mut(id) {
                    change(pane);
                }
            }
        }
    }

    /// Whether a command that failed offers to ask an agent about it.
    pub fn set_offers_agent(&mut self, offers: bool) {
        self.options.offers_agent = offers;
        self.each_pane(|pane| pane.set_offers_agent(offers));
    }

    /// Is given each line that the programs of the tabs write, without colors and prompts. It counts for tabs that are opened
    /// afterwards, and runs on the thread of the window.
    pub fn set_on_line(&mut self, on_line: impl FnMut(TerminalTabId, &str) + 'static) {
        self.on_line = Some(Rc::new(RefCell::new(on_line)));
    }

    /// Looks for the program of a task before the system does, for tools that aren't on `PATH`. It is asked on the thread that
    /// starts the program.
    pub fn set_find_program(&mut self, find: impl Fn(&str) -> Option<PathBuf> + Send + Sync + 'static) {
        self.find_program = Some(Arc::new(find));
    }

    #[must_use]
    pub fn options(&self) -> &TerminalOptions {
        &self.options
    }

    pub fn set_workspace_root(&mut self, root: Option<String>) {
        self.workspace_root = root.filter(|s| !s.is_empty());
    }

    pub fn set_active_file_dir(&mut self, dir: Option<String>) {
        self.active_file_dir = dir.filter(|s| !s.is_empty());
    }

    /// Supplies a host file-existence check used when resolving compiler problems and file links.
    pub fn set_file_exists(&mut self, exists: impl Fn(&str) -> bool + 'static) {
        let shared: FileExistsFn = Rc::new(exists);
        self.each_pane(|pane| {
            let check = Rc::clone(&shared);
            pane.set_link_file_exists(move |path| check(path));
        });
        self.file_exists = Some(shared);
    }

    /// The folder of the terminal's own files. The scripts that the shells are started with are written into it.
    pub fn set_shell_folder(&mut self, folder: Option<PathBuf>) {
        self.shell_folder = folder;
    }

    /// Applies Horizon's shared [`TerminalSettings`] to the options and every pane there is.
    pub fn apply_settings(&mut self, settings: &TerminalSettings) {
        self.options.apply_settings(settings);
        self.profiles.set_default(self.options.default_profile.as_deref());
        for tab in &mut self.tabs {
            tab.splits.set_animated(self.options.animations);
            for id in tab.splits.panes() {
                if let Some(pane) = tab.splits.pane_mut(id) {
                    apply_options_to_pane(pane, &self.options);
                    #[cfg(not(target_arch = "wasm32"))]
                    if pane.shell_help().is_some()
                        && let Some(profile) = pane.profile_id().and_then(|id| self.profiles.profile_called(id))
                    {
                        shells::help(pane, profile, &self.options, self.shell_folder.as_deref());
                    }
                }
            }
        }
    }

    /// The colors of all panes.
    pub fn set_palette(&mut self, palette: TerminalPalette) {
        self.palette = Some(palette);
        self.each_pane(|pane| pane.set_palette(Some(palette)));
    }

    /// The palette that goes with a theme, for all panes.
    pub fn set_theme(&mut self, theme: &Theme) {
        self.set_palette(TerminalPalette::from_theme(theme));
    }

    /// The font of all panes.
    pub fn set_font(&mut self, font: Font) {
        self.font = font;
        let font = self.font.clone();
        self.each_pane(|pane| pane.set_font(font.clone()));
    }

    /// The size of the text of all panes, in logical pixels.
    pub fn set_font_size(&mut self, px: f32) {
        if !px.is_finite() || px <= 0.0 {
            return;
        }
        let px = px.clamp(6.0, 96.0);
        self.options.font_size = px;
        self.each_pane(|pane| pane.set_font_size(px));
    }

    /// What happened since this was last asked.
    pub fn take_events(&mut self) -> Vec<TerminalEvent> {
        std::mem::take(&mut *self.events.borrow_mut())
    }

    /// What a word of a pane means, that the program got as an [`Action::Custom`](crate::Action::Custom) of this widget. The
    /// tabs do their own part of it, such as closing one whose last pane is gone.
    pub fn handle_action(&mut self, action: &str) -> Option<TerminalEvent> {
        let active = self.active_tab;
        if let Some(target) = action.strip_prefix(ACTION_LINK_PREFIX) {
            return Some(TerminalEvent::LinkRequested {
                target: target.to_owned(),
            });
        }
        if let Some(payload) = action.strip_prefix(ACTION_REQUEST_PREFIX) {
            let tab = active?;
            return Some(TerminalEvent::HostRequest {
                tab,
                payload: payload.to_owned(),
            });
        }
        if let Some(rest) = action.strip_prefix(ACTION_BLOCK_PREFIX) {
            let tab = active?;
            return Some(TerminalEvent::BlockAction {
                tab,
                action: rest.to_owned(),
            });
        }
        match action {
            ACTION_BELL => active.map(|tab| TerminalEvent::Bell { tab }),
            ACTION_TITLE => {
                let tab = self.active_tab?;
                let title = self.tab(tab)?.title();
                Some(TerminalEvent::TitleChanged { tab, title })
            }
            ACTION_PANES => {
                self.mark_session_dirty();
                None
            }
            ACTION_PANES_CLOSED => {
                let id = self.active_tab?;
                self.close_tab(id);
                None
            }
            ACTION_EXIT => {
                self.process_pending_exits();
                None
            }
            _ => None,
        }
    }

    #[must_use]
    pub fn profiles(&self) -> &ProfileSet {
        &self.profiles
    }

    pub fn profiles_mut(&mut self) -> &mut ProfileSet {
        &mut self.profiles
    }

    /// Selects the default shell profile by id or name.
    pub fn set_default_profile(&mut self, id: Option<&str>) {
        self.options.default_profile = id.filter(|s| !s.is_empty()).map(str::to_owned);
        self.profiles.set_default(self.options.default_profile.as_deref());
    }

    #[must_use]
    pub fn usual_profile(&self) -> Option<&TerminalProfile> {
        self.profiles.usual()
    }

    #[must_use]
    pub fn profile_called(&self, name: &str) -> Option<&TerminalProfile> {
        self.profiles.profile_called(name)
    }

    /// Looks for shells the way the program says, without starting one or reading the environment.
    pub fn discover_profiles_with(&mut self, platform: Platform, probes: &Probes<'_>, wsl: &WslAnswer) -> usize {
        let found = self.profile_cache.discover(platform, probes, wsl);
        self.profiles.merge_discovered(found, self.options.with_wsl)
    }

    /// Looks for the shells of this machine, and starts none of them. On Windows, `query_wsl` has `wsl.exe -l -q` asked in the
    /// background which distributions there are.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn discover_machine_profiles(&mut self, query_wsl: bool) -> usize {
        if query_wsl && self.options.with_wsl && self.wsl_prefetch.is_none() {
            self.wsl_prefetch = Some(WslPrefetch::start());
        }
        // Looked at first, or an answer that comes in between would never be asked for again.
        let is_answered = |asked: &WslPrefetch| matches!(asked.answer(), WslAnswer::Answered(_));
        self.waits_for_wsl = cfg!(windows) && self.options.with_wsl && !self.wsl_prefetch.as_ref().is_some_and(is_answered);
        let found = horizon_terminal::profiles::machine::discover(&mut self.profile_cache, self.wsl_prefetch.as_ref());
        let added = self.profiles.merge_discovered(found, self.options.with_wsl);
        // The usual shell may be a distribution, and the first terminal doesn't wait for the answer.
        let usual = self.options.default_profile.as_deref().and_then(|id| id.strip_prefix("wsl:"));
        match usual.filter(|_| self.waits_for_wsl) {
            Some(distribution) => added + self.profiles.merge_discovered([wsl_profile(distribution)], true),
            None => added,
        }
    }

    /// Whether [`discover_machine_profiles`](Self::discover_machine_profiles) may find more shells than there are now.
    #[must_use]
    pub fn wants_profiles(&self) -> bool {
        self.profiles.is_empty() || self.waits_for_wsl
    }

    /// The profile of the shell that the active pane of `tab` has or had.
    #[must_use]
    pub fn profile_of(&self, tab: TerminalTabId) -> Option<&TerminalProfile> {
        self.profiles.profile_called(self.tab(tab)?.active_pane()?.profile_id()?)
    }

    /// Resolves where a new terminal should start based on `start_in` (`"workspace"` vs `"file"`).
    #[must_use]
    pub fn resolve_cwd(&self, workspace_root: Option<&str>, active_file_dir: Option<&str>) -> Option<String> {
        let root = workspace_root.filter(|s| !s.is_empty()).or(self.workspace_root.as_deref());
        let file = active_file_dir.filter(|s| !s.is_empty()).or(self.active_file_dir.as_deref());
        match self.options.start_in {
            TerminalStartIn::File => file.or(root).map(str::to_owned),
            TerminalStartIn::Workspace => root.or(file).map(str::to_owned),
        }
    }

    #[must_use]
    pub fn active_cwd(&self) -> Option<String> {
        self.active_tab().and_then(TerminalTab::active_cwd)
    }

    #[must_use]
    pub fn tabs(&self) -> &[TerminalTab] {
        &self.tabs
    }

    #[must_use]
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    #[must_use]
    pub fn active_tab_id(&self) -> Option<TerminalTabId> {
        self.active_tab
    }

    #[must_use]
    pub fn active_tab_index(&self) -> Option<usize> {
        let active = self.active_tab?;
        self.tabs.iter().position(|t| t.id == active)
    }

    #[must_use]
    pub fn active_tab(&self) -> Option<&TerminalTab> {
        let active = self.active_tab?;
        self.tabs.iter().find(|t| t.id == active)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut TerminalTab> {
        let active = self.active_tab?;
        self.tabs.iter_mut().find(|t| t.id == active)
    }

    #[must_use]
    pub fn tab(&self, id: TerminalTabId) -> Option<&TerminalTab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn tab_mut(&mut self, id: TerminalTabId) -> Option<&mut TerminalTab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    #[must_use]
    pub fn active_pane(&self) -> Option<&TerminalWidget> {
        self.active_tab().and_then(TerminalTab::active_pane)
    }

    pub fn active_pane_mut(&mut self) -> Option<&mut TerminalWidget> {
        self.active_tab_mut().and_then(TerminalTab::active_pane_mut)
    }

    /// Opens a tab with a shell, or the usual one, in a folder. The shell itself is started only with
    /// [`TerminalOptions::spawn_on_open`], else [`start_shell_in_tab`](Self::start_shell_in_tab) does it.
    pub fn open_tab(&mut self, profile: Option<&TerminalProfile>, cwd: Option<&str>, background: bool) -> TerminalTabId {
        let id = TerminalTabId(self.next_tab_id);
        self.next_tab_id += 1;
        let chosen = profile.cloned().or_else(|| self.profiles.usual().cloned());
        let folder = cwd
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| chosen.as_ref().and_then(|p| p.working_directory.clone()));
        let pane = self.build_pane(id, chosen.as_ref(), folder.as_deref());
        let mut splits = TerminalSplits::new(pane);
        splits.set_animated(self.options.animations);
        let tab = TerminalTab::new(id, splits, folder);
        self.tabs.push(tab);
        if !background || self.active_tab.is_none() {
            self.active_tab = Some(id);
        }
        self.mark_session_dirty();
        id
    }

    /// Opens a tab using the usual profile and `start_in` folder resolution.
    pub fn open_default_tab(
        &mut self,
        workspace_root: Option<&str>,
        active_file_dir: Option<&str>,
        background: bool,
    ) -> TerminalTabId {
        let cwd = self.resolve_cwd(workspace_root, active_file_dir);
        self.open_tab(None, cwd.as_deref(), background)
    }

    /// Starts a shell in the pane in front of a tab.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_shell_in_tab(
        &mut self,
        tab_id: TerminalTabId,
        profile: &TerminalProfile,
        cwd: Option<&str>,
    ) -> std::io::Result<()> {
        let start = self.shell_process(profile, cwd);
        let pane = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .and_then(TerminalTab::active_pane_mut)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "terminal tab not found"))?;
        pane.spawn_process_by(&profile.command, cwd, start);
        pane.set_profile(Some(profile), cwd);
        shells::help(pane, profile, &self.options, self.shell_folder.as_deref());
        Ok(())
    }

    /// What works out the program that a shell's profile starts, with the script that has it say its prompts and its
    /// commands. It looks for files and writes some, so it is for the thread of the process.
    #[cfg(not(target_arch = "wasm32"))]
    fn shell_process(
        &self,
        profile: &TerminalProfile,
        cwd: Option<&str>,
    ) -> impl FnOnce(&InMemoryTerminalBridge) -> std::io::Result<TerminalProcessConfig> + Send + use<> {
        let folder = self.shell_folder.clone().filter(|_| self.options.shell_integration);
        let (profile, cwd) = (profile.clone(), cwd.map(str::to_owned));
        move |bridge| {
            if let Some(Err(error)) = folder.as_deref().map(shells::write_scripts) {
                // The shell starts without them.
                bridge.push_event(ProcessEvent::Error(format!(
                    "can't write the shell integration scripts: {error}"
                )));
            }
            shells::start(&profile, cwd.as_deref(), folder.as_deref())
        }
    }

    /// Starts a shell in the active pane of the active tab when no transport is attached yet.
    /// `Ok(true)` when a shell was started and `Ok(false)` when one was running already.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn ensure_shell_in_active_pane(&mut self, profile: Option<&TerminalProfile>, cwd: Option<&str>) -> std::io::Result<bool> {
        let Some(tab_id) = self.active_tab else {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no open terminal"));
        };
        let attached = self.active_pane().is_some_and(TerminalWidget::transport_attached);
        if attached {
            return Ok(false);
        }
        let chosen = profile
            .or_else(|| self.profile_of(tab_id))
            .or_else(|| self.profiles.usual())
            .cloned()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no shell profile available"))?;
        let folder = cwd
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| self.tab(tab_id).and_then(TerminalTab::active_cwd))
            .or_else(|| self.resolve_cwd(None, None));
        self.start_shell_in_tab(tab_id, &chosen, folder.as_deref())?;
        Ok(true)
    }

    pub fn select_tab(&mut self, id: TerminalTabId) -> bool {
        if !self.tabs.iter().any(|t| t.id == id) {
            return false;
        }
        self.active_tab = Some(id);
        if let Some(tab) = self.tab_mut(id) {
            tab.acknowledge_bell();
        }
        self.mark_session_dirty();
        true
    }

    pub fn select_tab_index(&mut self, index: usize) -> bool {
        let Some(id) = self.tabs.get(index).map(|t| t.id) else {
            return false;
        };
        self.select_tab(id)
    }

    pub fn next_tab(&mut self) -> bool {
        let Some(idx) = self.active_tab_index() else {
            return false;
        };
        if self.tabs.len() < 2 {
            return false;
        }
        self.select_tab_index((idx + 1) % self.tabs.len())
    }

    pub fn prev_tab(&mut self) -> bool {
        let Some(idx) = self.active_tab_index() else {
            return false;
        };
        if self.tabs.len() < 2 {
            return false;
        }
        self.select_tab_index((idx + self.tabs.len() - 1) % self.tabs.len())
    }

    pub fn rename_tab(&mut self, id: TerminalTabId, title: Option<String>) -> bool {
        let Some(tab) = self.tab_mut(id) else {
            return false;
        };
        tab.renamed = title.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        self.mark_session_dirty();
        true
    }

    /// Moves a tab `delta` places along the strip (negative is left); `false` at the ends.
    pub fn move_tab(&mut self, id: TerminalTabId, delta: isize) -> bool {
        let Some(from) = self.tabs.iter().position(|t| t.id == id) else {
            return false;
        };
        let to = from as isize + delta;
        if delta == 0 || to < 0 || to >= self.tabs.len() as isize {
            return false;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to as usize, tab);
        self.mark_session_dirty();
        true
    }

    /// Names the active pane. An empty name leaves it to the program in it.
    pub fn rename_pane(&mut self, name: Option<String>) -> bool {
        let Some(pane) = self.active_pane_mut() else {
            return false;
        };
        pane.set_pane_name(name.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()));
        self.mark_session_dirty();
        true
    }

    /// Closes a tab, tearing down all transports/PTYs inside it and selecting a neighbor.
    pub fn close_tab(&mut self, id: TerminalTabId) -> bool {
        let Some(pos) = self.tabs.iter().position(|t| t.id == id) else {
            return false;
        };
        let mut removed = self.tabs.remove(pos);
        removed.close_all_transports();
        drop(removed);
        self.waiting_texts.retain(|waiting| waiting.tab != id);
        self.task_watches.retain(|watch| watch.tab != id);
        self.on_save.retain(|line| line.tab != id);
        if self.active_tab == Some(id) {
            self.active_tab = if self.tabs.is_empty() {
                None
            } else {
                Some(self.tabs[pos.min(self.tabs.len() - 1)].id)
            };
        }
        self.events.borrow_mut().push(TerminalEvent::TabClosed { tab: id });
        self.mark_session_dirty();
        true
    }

    pub fn close_active_tab(&mut self) -> bool {
        match self.active_tab {
            Some(id) => self.close_tab(id),
            None => false,
        }
    }

    /// Cleanly tears down and removes all open tabs and PTY processes.
    pub fn close_all_tabs(&mut self) {
        let ids: Vec<TerminalTabId> = self.tabs.iter().map(|t| t.id).collect();
        for id in ids {
            self.close_tab(id);
        }
    }

    /// Splits the active tab's focused pane in `orientation`, inheriting its working directory.
    pub fn split_active(&mut self, orientation: SplitOrientation) -> Option<NodeId> {
        let active_id = self.active_tab?;
        let profile = self.profile_of(active_id).or_else(|| self.profiles.usual()).cloned();
        let cwd = self.tab(active_id)?.active_cwd().or_else(|| self.resolve_cwd(None, None));
        let pane = self.build_pane(active_id, profile.as_ref(), cwd.as_deref());
        let added = self.tab_mut(active_id)?.splits.split(orientation, pane);
        if added.is_some() {
            self.mark_session_dirty();
        }
        added
    }

    /// Closes the active pane, closing the whole tab if it was the last pane.
    pub fn close_active_pane(&mut self) -> Closed {
        let Some(active_id) = self.active_tab else {
            return Closed::Nothing;
        };
        let result = self.tab_mut(active_id).map_or(Closed::Nothing, |tab| tab.close_pane(None));
        if result == Closed::Tab {
            self.close_tab(active_id);
        } else if result == Closed::Pane {
            self.mark_session_dirty();
        }
        result
    }

    pub fn focus_pane_direction(&mut self, direction: SplitDirection) -> bool {
        self.active_tab_mut().is_some_and(|tab| tab.focus_neighbour(direction))
    }

    pub fn swap_pane_direction(&mut self, direction: SplitDirection) -> bool {
        let swapped = self.active_tab_mut().is_some_and(|tab| tab.swap_neighbour(direction));
        if swapped {
            self.mark_session_dirty();
        }
        swapped
    }

    pub fn toggle_zoom(&mut self) {
        if let Some(tab) = self.active_tab_mut() {
            tab.toggle_zoom();
        }
    }

    /// The tabs and how they are split, to be kept. Nothing is written here.
    #[must_use]
    pub fn capture_session(&self) -> Session {
        Session::capture(self.active_tab_index(), self.tabs.iter().map(TerminalTab::session_view))
    }

    /// Opens the tabs of a session again: splits, shells by their profile, names, and the folders that are still there.
    /// Nothing that a session says is run.
    pub fn restore_session(&mut self, session: &Session, folder_exists: &dyn Fn(&str) -> bool, background: bool) -> bool {
        // Without the shells of this machine a terminal would forget which one it had.
        #[cfg(not(target_arch = "wasm32"))]
        if self.profiles.is_empty() {
            self.discover_machine_profiles(false);
        }
        let profile_lookup = |id: &str| self.profiles.profile_called(id).map(|p| p.id.clone());
        let Some(plan) = session.restoration(&profile_lookup, folder_exists) else {
            return false;
        };
        let start_len = self.tabs.len();
        for tab_plan in &plan.tabs {
            let id = TerminalTabId(self.next_tab_id);
            self.next_tab_id += 1;
            let mut splits = TerminalSplits::from_plan(
                &tab_plan.tree,
                &self.profiles,
                self.options.initial_cols.max(2),
                self.options.initial_rows.max(1),
            );
            splits.set_animated(self.options.animations);
            for pane_id in splits.panes() {
                if let Some(pane) = splits.pane_mut(pane_id) {
                    self.wire_pane(pane, id, None, None);
                }
            }
            let mut tab = TerminalTab::new(id, splits, None);
            tab.renamed = tab_plan.title.clone();
            self.tabs.push(tab);
        }
        if !background || self.active_tab.is_none() {
            let select = (start_len + plan.current).min(self.tabs.len().saturating_sub(1));
            self.active_tab = self.tabs.get(select).map(|t| t.id);
        }
        self.mark_session_dirty();
        true
    }

    pub fn type_text(&mut self, text: &str) -> bool {
        let Some(pane) = self.active_pane_mut() else {
            return false;
        };
        pane.type_text(text);
        true
    }

    pub fn paste_text(&mut self, text: &str) -> bool {
        let Some(pane) = self.active_pane_mut() else {
            return false;
        };
        pane.paste(text);
        true
    }

    /// Pastes into the pane in front of `tab`. Lines that its shell would run at once are asked about first, unless
    /// `is_agreed`.
    pub fn paste_in(&mut self, tab: TerminalTabId, text: &str, is_agreed: bool) {
        let Some(pane) = self.tab_mut(tab).and_then(TerminalTab::active_pane_mut) else {
            return;
        };
        if is_agreed {
            pane.paste(text);
        } else {
            pane.paste_or_ask(text);
        }
    }

    pub fn copy_selection(&mut self) -> Option<String> {
        let text = self.active_pane()?.selected_text();
        if text.is_empty() {
            return None;
        }
        self.events.borrow_mut().push(TerminalEvent::ClipboardWrite(text.clone()));
        Some(text)
    }

    pub fn select_all(&mut self) -> bool {
        let Some(pane) = self.active_pane_mut() else {
            return false;
        };
        pane.select_all();
        true
    }

    pub fn clear_selection(&mut self) -> bool {
        let Some(pane) = self.active_pane_mut() else {
            return false;
        };
        pane.clear_selection();
        true
    }

    /// Clears the pane in front with its scrollback, and the problems that were read.
    pub fn clear_active(&mut self) -> bool {
        let cleared = self.active_tab_mut().is_some_and(TerminalTab::clear_active);
        if cleared {
            self.clear_problems();
        }
        cleared
    }

    pub fn scroll_to_bottom(&mut self) {
        if let Some(pane) = self.active_pane_mut() {
            pane.scroll_to_bottom();
        }
    }

    pub fn scroll_to_top(&mut self) {
        if let Some(pane) = self.active_pane_mut() {
            pane.scroll_to_top();
        }
    }

    pub fn scroll_by(&mut self, rows: isize) {
        if let Some(pane) = self.active_pane_mut() {
            pane.scroll_by(rows);
        }
    }

    pub fn begin_find(&mut self) {
        if let Some(pane) = self.active_pane_mut() {
            pane.begin_find();
        }
    }

    /// Whether somebody looks for something in the pane in front.
    #[must_use]
    pub fn is_finding(&self) -> bool {
        self.active_pane().is_some_and(TerminalWidget::find_bar_open)
    }

    pub fn close_find(&mut self) {
        if let Some(pane) = self.active_pane_mut() {
            pane.close_find();
        }
    }

    pub fn find_next(&mut self, direction: i32) -> bool {
        self.active_pane_mut().is_some_and(|pane| pane.find_next(direction))
    }

    /// Selects the output of the last command the active pane's shell ran (shell integration).
    pub fn select_last_output(&mut self) -> bool {
        let Some(pane) = self.active_pane_mut() else {
            return false;
        };
        match pane.last_run() {
            Some(block) => pane.select_output(&block),
            None => false,
        }
    }

    /// Copies the output of the last command to the clipboard (`ClipboardWrite`).
    pub fn copy_last_output(&mut self) -> bool {
        let Some(pane) = self.active_pane() else {
            return false;
        };
        let Some(block) = pane.last_run() else {
            return false;
        };
        let text = pane.output_of(&block);
        if text.is_empty() {
            return false;
        }
        self.events.borrow_mut().push(TerminalEvent::ClipboardWrite(text));
        true
    }

    /// Types the last command at the prompt again and runs it.
    pub fn rerun_last_command(&mut self) -> bool {
        let Some(pane) = self.active_pane_mut() else {
            return false;
        };
        let Some(block) = pane.last_run() else {
            return false;
        };
        let command = pane.command_of(&block);
        if command.trim().is_empty() {
            return false;
        }
        pane.type_text(&format!("{command}\r"));
        true
    }

    /// Brings a tab with a shell to the front when the one there belongs to a task, which doesn't read what is typed.
    /// `false` when there is none.
    pub fn show_a_shell(&mut self) -> bool {
        if self.active_tab().is_some_and(|tab| tab.tag.is_none()) {
            return true;
        }
        let shell = self.tabs.iter().rev().find(|tab| tab.tag.is_none()).map(|tab| tab.id);
        shell.is_some_and(|id| self.select_tab(id))
    }

    /// Types the command of the block whose prompt is on `row` of `tab` again.
    pub fn rerun_block(&mut self, tab: TerminalTabId, row: usize) -> bool {
        let Some(pane) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == tab)
            .and_then(TerminalTab::active_pane_mut)
        else {
            return false;
        };
        let Some(block) = pane.blocks().into_iter().find(|b| b.prompt_row == row) else {
            return false;
        };
        let command = pane.command_of(&block);
        if command.is_empty() {
            return false;
        }
        pane.type_text(&format!("{command}\r"));
        true
    }

    pub fn jump_to_command(&mut self, direction: i32) -> bool {
        self.active_pane_mut().is_some_and(|pane| pane.jump_to_command(direction))
    }

    pub fn collapse_all_blocks(&mut self) {
        if let Some(pane) = self.active_pane_mut() {
            pane.collapse_all_blocks();
        }
    }

    pub fn expand_all_blocks(&mut self) {
        if let Some(pane) = self.active_pane_mut() {
            pane.expand_all_blocks();
        }
    }

    /// The pane at a point of the window as it was last laid out, `None` over the tabs or outside.
    #[must_use]
    pub fn pane_at(&self, point: Vec2) -> Option<NodeId> {
        let (_, content) = self.split_rects(self.last_bounds.get());
        if content.is_empty() || !content.contains(point) {
            return None;
        }
        let tab = self.active_tab()?;
        tab.splits
            .panes()
            .into_iter()
            .find(|id| tab.splits.pane_bounds(*id).contains(point))
            .or_else(|| tab.splits.active())
    }

    /// Files were let go at `point`. Over a pane their paths are typed at the prompt of its shell, quoted as the shell wants
    /// it and never run, and the pane gets the keyboard. `None` when it wasn't over a pane, else whether the shell got them.
    pub fn handle_file_drop(&mut self, point: Vec2, paths: &[PathBuf]) -> Option<bool> {
        let id = self.pane_at(point)?;
        let tab = self.active_tab_mut()?;
        tab.splits.focus_pane(id);
        let typed = tab
            .splits
            .pane_mut(id)
            .is_some_and(|pane| pane.drop_paths(paths.iter().filter_map(|path| path.to_str())));
        self.clear_drag_hover();
        Some(typed)
    }

    /// While `files` are held over the window at `point` the pane under it says what letting go
    /// would do (a line round it and "Paste 2 paths into PowerShell"); every other pane stops
    /// saying it. `None` or no files clears them all.
    pub fn update_drag_hover(&mut self, point: Option<Vec2>, files: usize) {
        let target = point.filter(|_| files > 0).and_then(|p| self.pane_at(p));
        for tab in &mut self.tabs {
            for id in tab.splits.panes() {
                let hover = (Some(id) == target && self.active_tab == Some(tab.id)).then_some(files);
                if let Some(pane) = tab.splits.pane_mut(id) {
                    pane.set_drag_hover(hover);
                }
            }
        }
    }

    /// Drops every "files held here" hint.
    pub fn clear_drag_hover(&mut self) {
        self.update_drag_hover(None, 0);
    }

    pub fn drop_paths<S: AsRef<str>>(&mut self, paths: impl IntoIterator<Item = S>) -> bool {
        self.active_pane_mut().is_some_and(|pane| pane.drop_paths(paths))
    }

    #[must_use]
    pub fn problems(&self) -> Vec<TerminalProblem> {
        self.problems.borrow().clone()
    }

    pub fn clear_problems(&mut self) {
        let mut list = self.problems.borrow_mut();
        if list.is_empty() {
            return;
        }
        list.clear();
        drop(list);
        self.events.borrow_mut().push(TerminalEvent::ProblemsCleared);
    }

    /// Forgets the problems of a file, for one that was saved.
    pub fn forget_problems_for_path(&mut self, path: &str) {
        let mut list = self.problems.borrow_mut();
        let before = list.len();
        list.retain(|p| !same_path(&p.path, path));
        if list.len() != before {
            drop(list);
            self.events.borrow_mut().push(TerminalEvent::ProblemsCleared);
        }
    }

    #[must_use]
    pub fn status(&self) -> TerminalStatusSnapshot {
        let active = self.active_tab();
        let pane = active.and_then(TerminalTab::active_pane);
        let (scrolled_up, alternate_screen, ended_with) = match pane {
            Some(p) => (p.scroll_position().0, p.source().modes().alternate_screen, p.ended_with()),
            None => (0, false, None),
        };
        let (last_exit, at_prompt) = pane.and_then(TerminalWidget::emulator).map_or((None, false), |emu| {
            let tracker = emu.tracker();
            ((tracker.finished() > 0).then(|| tracker.last_exit()), tracker.at_prompt())
        });
        let shell = pane
            .and_then(SessionPane::profile_id)
            .and_then(|id| self.profiles.profile_called(id));
        TerminalStatusSnapshot {
            tab_count: self.tabs.len(),
            running_tabs: self.tabs.iter().filter(|tab| self.is_working(tab)).count(),
            size: pane.map(|pane| (pane.source().columns(), pane.source().rows())),
            shell: shell.map(|shell| shell.name.clone()).unwrap_or_default(),
            active_tab: self.active_tab,
            active_title: active.map_or_else(String::new, TerminalTab::title),
            active_cwd: active.and_then(TerminalTab::active_cwd),
            scrolled_up,
            alternate_screen,
            running_job: active.is_some_and(TerminalTab::foreground_job_running),
            bell_count: self.tabs.iter().map(TerminalTab::total_bells).sum(),
            problem_count: self.problems.borrow().len(),
            ended_with,
            last_exit,
            at_prompt,
        }
    }

    /// Whether a task or a command runs in a tab.
    fn is_working(&self, tab: &TerminalTab) -> bool {
        self.task_watches.iter().any(|watch| watch.tab == tab.id) || tab.foreground_job_running()
    }

    /// Keeps an event for the program, and says that there was something to do.
    fn say(&mut self, event: TerminalEvent) -> bool {
        self.events.borrow_mut().push(event);
        true
    }

    fn build_pane(&mut self, tab_id: TerminalTabId, profile: Option<&TerminalProfile>, cwd: Option<&str>) -> TerminalWidget {
        let mut pane = TerminalWidget::new(self.options.initial_cols.max(2), self.options.initial_rows.max(1));
        self.wire_pane(&mut pane, tab_id, profile, cwd);

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(prof) = profile
            && self.options.spawn_on_open
        {
            pane.spawn_process_by(&prof.command, cwd, self.shell_process(prof, cwd));
            pane.set_profile(Some(prof), cwd);
            shells::help(&mut pane, prof, &self.options, self.shell_folder.as_deref());
        }
        pane
    }

    fn wire_pane(&self, pane: &mut TerminalWidget, tab_id: TerminalTabId, profile: Option<&TerminalProfile>, cwd: Option<&str>) {
        if profile.is_some() || cwd.is_some() {
            pane.set_profile(profile, cwd);
        }
        pane.set_font(self.font.clone());
        pane.set_font_size(self.options.font_size);
        if let Some(palette) = self.palette {
            pane.set_palette(Some(palette));
        }
        apply_options_to_pane(pane, &self.options);
        if let Some(time) = &self.time {
            time.give(pane);
        }

        let events = Rc::clone(&self.events);
        pane.set_on_title(move |title| {
            events.borrow_mut().push(TerminalEvent::TitleChanged {
                tab: tab_id,
                title: title.to_owned(),
            });
        });

        let events = Rc::clone(&self.events);
        pane.set_on_transport_error(move |message| {
            events.borrow_mut().push(TerminalEvent::TransportError {
                tab: tab_id,
                message: message.to_owned(),
            });
        });

        let exits = Rc::clone(&self.pending_exits);
        pane.set_on_exit(move |code| {
            exits.borrow_mut().push((tab_id, code));
        });

        let events = Rc::clone(&self.events);
        pane.set_on_file_link(move |link| {
            events.borrow_mut().push(TerminalEvent::FileLinkRequested(link));
        });

        let events = Rc::clone(&self.events);
        pane.set_on_restart(move || {
            events.borrow_mut().push(TerminalEvent::RestartRequested { tab: tab_id });
        });

        let events = Rc::clone(&self.events);
        pane.set_on_right_click_paste(move || {
            events.borrow_mut().push(TerminalEvent::PasteRequested { tab: tab_id });
        });

        let events = Rc::clone(&self.events);
        pane.set_on_menu(move |at| events.borrow_mut().push(TerminalEvent::MenuRequested { at, of_tab: false }));

        let events = Rc::clone(&self.events);
        pane.set_on_paste_of_lines(move |text| {
            events.borrow_mut().push(TerminalEvent::PasteOfLines {
                tab: tab_id,
                text: text.to_owned(),
            });
        });

        if let Some(exists) = &self.file_exists {
            let check = Rc::clone(exists);
            pane.set_link_file_exists(move |path| check(path));
        }

        let problems = Rc::clone(&self.problems);
        let events = Rc::clone(&self.events);
        let exists = self.file_exists.clone();
        let fallback_cwd = cwd.map(str::to_owned);
        let mut reader = ProblemReader::shipped();
        if let Some(on_line) = self.on_line.clone() {
            reader.set_on_line(Some(Box::new(move |line| on_line.borrow_mut()(tab_id, line))));
        }
        pane.set_problem_reader(reader, move |raw| {
            let problem = TerminalProblem::from_horizon(raw, fallback_cwd.as_deref());
            if let Some(check) = &exists
                && problem.path.contains(['/', '\\', '.'])
                && !check(&problem.path)
            {
                return;
            }
            let mut list = problems.borrow_mut();
            if list.iter().any(|existing| existing.same_as(&problem)) {
                return;
            }
            list.push(problem.clone());
            drop(list);
            events.borrow_mut().push(TerminalEvent::Problem(problem));
        });
    }

    fn mark_session_dirty(&mut self) {
        self.sync_strip();
        let shape = self.session_shape();
        if shape != self.last_session_shape {
            self.last_session_shape = shape;
            if !self.tabs.is_empty() {
                self.session_dirty_timer = SESSION_DEBOUNCE_SECS;
            }
        }
    }

    fn session_shape(&self) -> u64 {
        let mut hash = self.tabs.len() as u64 * 7919 + self.active_tab_index().unwrap_or(0) as u64;
        for tab in &self.tabs {
            hash = hash.wrapping_mul(31).wrapping_add(tab.pane_count() as u64);
        }
        hash
    }
}

fn apply_options_to_pane(pane: &mut TerminalWidget, options: &TerminalOptions) {
    pane.apply_features(&FeatureSettings {
        minimap: options.minimap,
        ligatures: options.ligatures,
        split_ligatures_at_cursor: options.split_ligatures_at_cursor,
        smart_blocks: options.smart_blocks,
        shell_quoting: None,
    });
    pane.set_line_spacing(options.line_spacing);
    pane.set_offers_agent(options.offers_agent);
    pane.set_allow_clipboard(options.allow_clipboard_write);
    pane.set_copy_on_select(options.copy_on_select);
    pane.set_right_click_pastes(options.right_click_paste);
    pane.set_asks_before_lines(options.multi_line_paste_warning);
    if pane.output_highlighter_mut().is_some() != options.highlight_output {
        pane.set_output_highlighter(options.highlight_output.then(OutputHighlighter::new));
    }
    pane.set_cursor_glide(if options.animations { options.cursor_glide } else { 0.0 });
    if let Some(emulator) = pane.emulator_mut() {
        emulator.terminal_mut().set_max_scrollback(options.scrollback);
    }
}

impl Widget for TerminalTabs {
    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        let content = self
            .active_tab()
            .map_or(Vec2::new(480.0, 200.0), |tab| tab.splits.measure(font, available));
        Vec2::new(content.x, content.y + self.strip_height())
    }

    fn focusable(&self) -> bool {
        true
    }

    fn accepts_text(&self) -> bool {
        true
    }

    /// Tab is the shell's.
    fn wants_tab(&self) -> bool {
        true
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    /// The row with its tabs and buttons, and the terminal in front.
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let (bar, content) = self.split_rects(bounds);
        let mut node = AccessNode::new(Role::Group, "Terminals", bounds);
        if !bar.is_empty() {
            node.children = self.strip_nodes(bar);
        }
        let front = match self.active_tab() {
            Some(tab) => tab.splits.access_node(content),
            None => self.empty.access_node(content),
        };
        Some(node.with_children(front))
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let (bar, content) = self.split_rects(bounds);
        if bar.contains(point) {
            return Some(if self.is_on_strip_part(bar, point) {
                Cursor::Pointer
            } else {
                Cursor::Default
            });
        }
        match self.active_tab() {
            Some(tab) => tab.splits.cursor(content, point),
            None => self.empty.cursor(content, point),
        }
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let (bar, content) = self.split_rects(bounds);
        if bar.contains(point) {
            return self.strip_tooltip(bar, point);
        }
        self.active_tab()?.splits.tooltip_at(content, point)
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        let whole = ctx.bounds;
        self.last_bounds.set(whole);
        let (bar, content) = self.split_rects(whole);
        if self.strip_event(ctx, event, bar) {
            return;
        }
        if let InputEvent::Key { key, down: true, .. } = event.event
            && ctx.focused
            && let Some(command) = self.match_shortcut(key, event.modifiers)
        {
            self.run_command(&command);
            ctx.consume();
            ctx.redraw();
            return;
        }
        if let Some(tab) = self.active_tab_mut() {
            ctx.bounds = content;
            tab.splits.event(ctx, event);
            ctx.bounds = whole;
            return;
        }
        let mut child = ctx.nested(content);
        self.empty.event(&mut child, event);
        if child.take_actions().iter().any(|action| matches!(action, Action::Selected(_))) {
            self.say(TerminalEvent::NewRequested);
        }
        ctx.absorb(child);
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let dt = if dt.is_finite() { dt.clamp(0.0, 1.0) } else { 0.0 };
        let whole = ctx.bounds;
        self.last_bounds.set(whole);
        let (bar, content) = self.split_rects(whole);
        let front = self.active_tab;
        for tab in &mut self.tabs {
            ctx.bounds = content;
            tab.splits.tick(ctx, dt);
            ctx.bounds = whole;
            if tab.sync_bell(front == Some(tab.id)) {
                self.events.borrow_mut().push(TerminalEvent::Bell { tab: tab.id });
                ctx.redraw();
            }
        }
        self.process_pending_exits();
        if self.give_waiting_texts(dt) {
            ctx.redraw();
        }
        self.tick_strip(ctx, dt, bar);
        if self.session_dirty_timer > 0.0 {
            self.session_dirty_timer -= dt;
            if self.session_dirty_timer <= 0.0 {
                self.session_dirty_timer = -1.0;
                self.events.borrow_mut().push(TerminalEvent::SessionDirty);
            }
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        self.last_bounds.set(ctx.bounds);
        let (bar, content) = self.split_rects(ctx.bounds);
        self.paint_strip(ctx, bar);
        let mut inner = Paint {
            canvas: &mut *ctx.canvas,
            bounds: content,
            ..*ctx
        };
        if let Some(tab) = self.active_tab() {
            tab.splits.paint(&mut inner);
        } else {
            inner.canvas.fill_rect(content, inner.theme.window());
            self.empty.paint(&mut inner);
        }
    }
}
