//! What the tabs are told, what they say to the program, and how they stand.

use horizon_terminal::intellisense::help::DEFAULT_TOOLS;
use horizon_terminal::problems::links::TerminalLink;
use horizon_terminal::settings::{DEFAULT_LINE_SPACING, NameSet, TerminalSettings};

use super::tab::TerminalTabId;
use super::tasks::TerminalProblem;

/// What a bell does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TerminalBellMode {
    #[default]
    Flash,
    Sound,
    None,
}

impl TerminalBellMode {
    #[must_use]
    pub fn from_setting(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "sound" => Self::Sound,
            "none" | "off" => Self::None,
            _ => Self::Flash,
        }
    }
}

/// Where a new terminal starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TerminalStartIn {
    #[default]
    Workspace,
    File,
}

impl TerminalStartIn {
    #[must_use]
    pub fn from_setting(value: &str) -> Self {
        if value.eq_ignore_ascii_case("file") {
            Self::File
        } else {
            Self::Workspace
        }
    }
}

/// How the terminals behave. As they are here no shell starts by itself and no program in a terminal writes to the clipboard.
#[derive(Clone, Debug)]
pub struct TerminalOptions {
    pub start_in: TerminalStartIn,
    pub default_profile: Option<String>,
    pub scrollback: usize,
    pub minimap: bool,
    pub animations: bool,
    pub cursor_glide: f32,
    pub font_size: f32,
    /// How far the rows are apart, see [`TerminalWidget::set_line_spacing`](crate::TerminalWidget::set_line_spacing).
    pub line_spacing: f32,
    pub with_wsl: bool,
    pub close_on_exit: bool,
    pub restore_sessions: bool,
    pub shell_integration: bool,
    pub allow_clipboard_write: bool,
    pub copy_on_select: bool,
    pub right_click_paste: bool,
    pub multi_line_paste_warning: bool,
    pub bell: TerminalBellMode,
    pub ligatures: bool,
    pub split_ligatures_at_cursor: bool,
    pub smart_blocks: bool,
    /// The line typed at a prompt is colored, except in the profiles named after it.
    pub highlight_line: bool,
    pub plain_profiles: NameSet,
    /// The word being typed is completed, and those after the named programs too.
    pub completion: bool,
    pub completion_tools: NameSet,
    pub highlight_output: bool,
    /// Whether a new tab and a new pane start their shell at once. Without it the program does that, see
    /// [`TerminalTabs::start_shell_in_tab`](super::TerminalTabs::start_shell_in_tab).
    pub spawn_on_open: bool,
    /// Whether a command that failed offers to ask an agent about it, which comes as [`TerminalEvent::BlockAction`].
    pub offers_agent: bool,
    pub initial_cols: usize,
    pub initial_rows: usize,
}

impl Default for TerminalOptions {
    fn default() -> Self {
        Self {
            start_in: TerminalStartIn::Workspace,
            default_profile: None,
            scrollback: 5000,
            minimap: false,
            animations: true,
            cursor_glide: 0.036,
            font_size: 13.5,
            line_spacing: DEFAULT_LINE_SPACING,
            with_wsl: cfg!(windows),
            close_on_exit: true,
            restore_sessions: true,
            shell_integration: true,
            allow_clipboard_write: false,
            copy_on_select: false,
            right_click_paste: false,
            multi_line_paste_warning: true,
            bell: TerminalBellMode::Flash,
            ligatures: true,
            split_ligatures_at_cursor: true,
            smart_blocks: true,
            highlight_line: true,
            plain_profiles: NameSet::new(),
            completion: true,
            completion_tools: NameSet::from_names(DEFAULT_TOOLS),
            highlight_output: false,
            spawn_on_open: false,
            offers_agent: false,
            initial_cols: 80,
            initial_rows: 24,
        }
    }
}

impl TerminalOptions {
    /// Takes over what the settings say.
    pub fn apply_settings(&mut self, settings: &TerminalSettings) {
        self.start_in = TerminalStartIn::from_setting(&settings.start_in);
        self.default_profile = (!settings.profile.is_empty()).then(|| settings.profile.clone());
        self.scrollback = settings.scrollback.max(0) as usize;
        self.minimap = settings.minimap;
        self.animations = settings.animations;
        self.cursor_glide = if settings.animations {
            settings.cursor_glide.max(0.0)
        } else {
            0.0
        };
        self.line_spacing = settings.line_spacing;
        self.with_wsl = settings.wsl;
        self.close_on_exit = settings.close_on_exit;
        self.restore_sessions = settings.restore_sessions;
        self.shell_integration = settings.shell_integration;
        self.allow_clipboard_write = settings.clipboard_write;
        self.copy_on_select = settings.copy_on_select;
        self.right_click_paste = settings.right_click_paste;
        self.multi_line_paste_warning = settings.multi_line_paste_warning;
        self.bell = TerminalBellMode::from_setting(&settings.bell);
        self.highlight_line = settings.highlight_line;
        self.plain_profiles.clone_from(&settings.plain_profiles);
        self.completion = settings.completion;
        self.completion_tools.clone_from(&settings.completion_tools);
        self.highlight_output = settings.highlight_output;
    }
}

/// What happened in the terminals or is wanted of the program, see [`TerminalTabs::take_events`](super::TerminalTabs::take_events).
#[derive(Clone, Debug, PartialEq)]
pub enum TerminalEvent {
    /// A program wrote about a problem, as compilers do.
    Problem(TerminalProblem),
    /// The problems so far don't hold any more.
    ProblemsCleared,
    /// A task has ended, with its exit code and what it wrote.
    TaskFinished {
        tab: TerminalTabId,
        key: Option<String>,
        code: i32,
        output: String,
    },
    /// A tab was closed and its programs ended.
    TabClosed { tab: TerminalTabId },
    /// The tabs or their splits are others now, so a session that is kept has to be written.
    SessionDirty,
    /// Somebody clicked on an address.
    LinkRequested { target: String },
    /// Somebody clicked on a file that is there.
    FileLinkRequested(TerminalLink),
    /// A program in a terminal asks something of this program (OSC 1717).
    HostRequest { tab: TerminalTabId, payload: String },
    /// A button of a command that this program has to do, `rerun` or `ask_agent_to_fix`, with the row of its prompt behind a colon.
    BlockAction { tab: TerminalTabId, action: String },
    /// Somebody wants to see the first error of a command. Line and column are counted from 0.
    BlockOpen { path: String, line: usize, column: usize },
    /// A bell rang in a tab that isn't in front.
    Bell { tab: TerminalTabId },
    /// The program in a tab calls itself something else.
    TitleChanged { tab: TerminalTabId, title: String },
    /// A text for the clipboard.
    ClipboardWrite(String),
    /// Something to say in passing.
    StatusMessage { text: String, error: bool },
    /// Somebody wants the list of commands of the program.
    PaletteRequested,
    /// Somebody wants the settings of the terminal.
    SettingsRequested,
    /// Somebody wants to give a tab a name.
    RenameRequested { tab: TerminalTabId, current: String },
    /// The key of a command that the program registered was pressed while the terminal had the keyboard, see
    /// [`TerminalTabs::commands_mut`](super::TerminalTabs::commands_mut).
    CommandTriggered { name: String },
    /// A program couldn't be started or reached.
    TransportError { tab: TerminalTabId, message: String },
    /// Enter was pressed in a pane whose program has ended, to start it again.
    RestartRequested { tab: TerminalTabId },
    /// A right click wants the text of the clipboard ([`TerminalTabs::paste_in`](super::TerminalTabs::paste_in)).
    PasteRequested { tab: TerminalTabId },
    /// Somebody has to say whether these lines are pasted, which the shell would run at once.
    PasteOfLines { tab: TerminalTabId, text: String },
    /// Somebody wants larger or smaller text, by so many steps. 0 is the usual size.
    ZoomRequested { steps: f32 },
    /// Somebody wants the menu of a tab, which is in front now, or of a pane, which has the keyboard now. `at` is a point of
    /// the window.
    MenuRequested { at: glam::Vec2, of_tab: bool },
    /// Somebody wants to give the active pane a name.
    RenamePaneRequested { tab: TerminalTabId, current: String },
    /// Somebody wants a tab with a shell to be chosen.
    ChooseShellRequested,
    /// Somebody wants to see the commands of the terminal, `(name, "title   key")`.
    CommandListRequested { entries: Vec<(String, String)> },
    /// Somebody looks for a command that ran. The newest is first, and the chosen one goes to the prompt.
    HistorySearchRequested { lines: Vec<String> },
    /// Somebody wants to write other keys into `keys.hor`.
    OpenKeysRequested,
    /// The button for a new terminal was pressed.
    NewRequested,
    /// The button that splits the pane in front was pressed.
    SplitRequested,
}

/// How the terminals stand, for a status bar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalStatusSnapshot {
    pub tab_count: usize,
    /// In how many tabs a command runs.
    pub running_tabs: usize,
    /// The size of the pane in front in cells, columns and rows.
    pub size: Option<(usize, usize)>,
    /// The name of its shell.
    pub shell: String,
    pub active_tab: Option<TerminalTabId>,
    pub active_title: String,
    pub active_cwd: Option<String>,
    /// How many rows it is scrolled up.
    pub scrolled_up: usize,
    pub alternate_screen: bool,
    pub running_job: bool,
    pub bell_count: usize,
    pub problem_count: usize,
    pub ended_with: Option<i32>,
    /// Exit code of the last command the active pane's shell finished (shell integration), `None`
    /// before any command ended or when the shell sends no marks.
    pub last_exit: Option<i32>,
    /// The active pane's shell is waiting at a prompt (shell integration).
    pub at_prompt: bool,
}

impl TerminalStatusSnapshot {
    /// Whether somebody reads further up while the shell goes on writing at the end.
    #[must_use]
    pub fn is_scrolled_up(&self) -> bool {
        self.scrolled_up > 0 && !self.alternate_screen
    }
}
