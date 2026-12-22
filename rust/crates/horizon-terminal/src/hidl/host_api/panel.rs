//! What the application round the terminal host provides: its tabs and panes ([`TerminalPanel`]), the terminal that has
//! the focus ([`TerminalView`]) and where its settings are kept ([`HostSettings`]). The host core keeps the commands,
//! profiles, history, output rules and problem matchers itself and asks the application for the rest.
//!
//! Every method an application may not have a way of doing has a default that says so ([`HostError::Unsupported`]), so
//! a plugin's call on it is an error the plugin sees and not something that looks as if it worked.

use std::path::Path;

use horizon_hidl::Value;

use super::error::HostError;
use crate::profiles::TerminalProfile;

/// Which way from the focused pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    /// A direction as a plugin says it.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "up" => Some(Self::Up),
            "down" => Some(Self::Down),
            _ => None,
        }
    }
}

/// How a split lays its two panes out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitKind {
    /// The new pane on the right.
    Right,
    /// The new pane under.
    Down,
}

/// Where a program with a screen of its own is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TuiPlace {
    Tab,
    Split,
    Down,
}

/// A program with a screen of its own, by what the host found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TuiTarget {
    /// One that comes with the terminal (`files`, `git`, `processes`, `repl`, `settings`).
    Shipped(&'static str),
    /// A `.hor` file of a tui folder the host lists, or of the plugin that asked.
    File(std::path::PathBuf),
}

/// One command of a shell as the focused terminal knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockInfo {
    pub command: String,
    pub exit: Option<i32>,
    pub row: usize,
    /// Whether the terminal guessed where it started rather than being told by the shell.
    pub guessed: bool,
}

fn unsupported<T>(what: &str) -> Result<T, HostError> {
    Err(HostError::unsupported(format!(
        "this program has no {what}"
    )))
}

/// The focused terminal. What a terminal has to say about itself is required, what only some can do has a default that
/// says it can't.
pub trait TerminalView {
    /// Types text into the shell as if it was typed.
    fn send(&mut self, text: &str);
    /// Writes text onto the screen as if the shell's program had.
    fn feed(&mut self, text: &str);
    /// All the text on the screen.
    fn screen_text(&self) -> String;
    /// What is selected, empty for nothing.
    fn selection(&self) -> String;
    fn title(&self) -> String;
    fn columns(&self) -> usize;
    fn rows(&self) -> usize;
    /// Whether its shell is still going.
    fn running(&self) -> bool;
    /// The folder the shell is in as far as it has said, empty for not said.
    fn folder(&self) -> String;
    /// The id of the profile it was started with, empty for none.
    fn profile_id(&self) -> String;
    /// What the pane is called, its own name or else what its program calls it.
    fn pane_title(&self) -> String;

    /// What is typed at the prompt and not run yet, as the terminal tracked it from what was sent to the shell.
    fn typed_line(&self) -> Result<String, HostError> {
        unsupported("record of what is typed at the prompt")
    }
    /// The commands of the shell, the oldest first.
    fn blocks(&self) -> Result<Vec<BlockInfo>, HostError> {
        unsupported("record of the shell's commands")
    }
    /// What a command wrote, by its place in [`blocks`](Self::blocks).
    fn output_of(&self, _index: usize) -> Result<String, HostError> {
        unsupported("record of the shell's commands")
    }
    /// Selects what a command wrote, false when it wrote nothing.
    fn select_output(&mut self, _index: usize) -> Result<bool, HostError> {
        unsupported("record of the shell's commands")
    }
    /// Scrolls to a command's prompt and selects the command.
    fn scroll_to_block(&mut self, _index: usize) -> Result<(), HostError> {
        unsupported("record of the shell's commands")
    }
    /// Scrolls to the command before (-1) or after (1) the top of the view, false when there is none that way.
    fn jump_command(&mut self, _direction: i32) -> Result<bool, HostError> {
        unsupported("record of the shell's commands")
    }
    /// Scrolls, up by rows more than none.
    fn scroll(&mut self, _rows: i32) -> Result<(), HostError> {
        unsupported("scrollback")
    }
    fn scroll_to_end(&mut self, _top: bool) -> Result<(), HostError> {
        unsupported("scrollback")
    }
    /// Looks for a text in all of the terminal, how many matches there are.
    fn find(&mut self, _text: &str) -> Result<usize, HostError> {
        unsupported("search")
    }
    fn find_next(&mut self, _direction: i32) -> Result<bool, HostError> {
        unsupported("search")
    }
    fn find_clear(&mut self) -> Result<(), HostError> {
        unsupported("search")
    }
    /// What it looked for last, empty for nothing.
    fn finding(&self) -> String {
        String::new()
    }
}

/// The tabs and panes the application has, and what it does for a plugin that asks for something to be shown.
pub trait TerminalPanel {
    /// The titles of the tabs, in the strip's order.
    fn tab_titles(&self) -> Vec<String>;
    /// Which tab is open, `None` for no tab.
    fn current_tab(&self) -> Option<usize>;
    /// Opens a tab, of `profile` or the application's own when none, starting in `folder`, and says which tab it is.
    fn new_tab(
        &mut self,
        profile: Option<&TerminalProfile>,
        folder: Option<&str>,
    ) -> Result<usize, HostError>;
    fn close_tab(&mut self, index: usize) -> Result<(), HostError>;
    /// Opens a tab by its place, which is in range.
    fn select_tab(&mut self, index: usize) -> Result<(), HostError>;
    /// The terminal that has the keyboard.
    fn focused_view(&mut self) -> Option<&mut dyn TerminalView>;

    /// Renames a tab, empty for the title its shell gives it.
    fn rename_tab(&mut self, _index: usize, _title: &str) -> Result<(), HostError> {
        unsupported("way to rename tabs")
    }
    /// Moves a tab to another place of the strip, which is in range.
    fn move_tab(&mut self, _index: usize, _to: usize) -> Result<(), HostError> {
        unsupported("way to move tabs")
    }
    /// How many panes the open tab has.
    fn pane_count(&self) -> usize {
        usize::from(self.current_tab().is_some())
    }
    /// Splits the focused pane, false when there is no pane to split. The new pane has the focus when it is done.
    fn split(
        &mut self,
        _kind: SplitKind,
        _profile: Option<&TerminalProfile>,
    ) -> Result<bool, HostError> {
        unsupported("panes")
    }
    fn close_pane(&mut self) -> Result<(), HostError> {
        unsupported("panes")
    }
    fn focus_neighbour(&mut self, _direction: Direction) -> Result<bool, HostError> {
        unsupported("panes")
    }
    fn swap_neighbour(&mut self, _direction: Direction) -> Result<bool, HostError> {
        unsupported("panes")
    }
    fn toggle_zoom(&mut self) -> Result<(), HostError> {
        unsupported("zoomed panes")
    }
    /// Names the focused pane, empty for what its program calls it.
    fn rename_pane(&mut self, _name: &str) -> Result<(), HostError> {
        unsupported("named panes")
    }
    /// Types into every pane of the open tab at once, or stops. Says whether it is on now.
    fn toggle_broadcast(&mut self) -> Result<bool, HostError> {
        unsupported("typing into all panes")
    }
    /// Starts a program with a screen of its own where it is asked for.
    fn run_tui(&mut self, _target: &TuiTarget, _place: TuiPlace) -> Result<(), HostError> {
        unsupported("programs with a screen of their own")
    }

    /// The command palette.
    fn palette(&mut self) -> Result<(), HostError> {
        unsupported("command palette")
    }
    /// Asks for one of a list. The answer comes back later as `TerminalHostCore::answer_choice(id, ..)`.
    fn choose(
        &mut self,
        _id: u64,
        _title: &str,
        _message: &str,
        _items: &[String],
    ) -> Result<(), HostError> {
        unsupported("way to ask for one of a list")
    }
    /// Asks for a line of text. The answer comes back later as `TerminalHostCore::answer_text(id, ..)`.
    fn ask_text(
        &mut self,
        _id: u64,
        _title: &str,
        _message: &str,
        _initial: &str,
    ) -> Result<(), HostError> {
        unsupported("way to ask for a line of text")
    }
    /// Opens a file to edit at a line (1 for the first, 0 for wherever). The host has checked the path.
    fn open_file(&mut self, _path: &Path, _line: usize) -> Result<(), HostError> {
        unsupported("editor to open files in")
    }
    /// Shows the program's own settings window at the terminal's settings.
    fn show_settings(&mut self) -> Result<(), HostError> {
        unsupported("settings window")
    }
    /// The terminals' text bigger by so many steps, 0 for the size it comes at.
    fn zoom(&mut self, _steps: f32) -> Result<(), HostError> {
        unsupported("way to resize the text")
    }
    /// Puts text on the clipboard.
    fn copy_text(&mut self, _text: &str) -> Result<(), HostError> {
        unsupported("clipboard")
    }
    /// Something in the status bar.
    fn say(&mut self, _text: &str) -> Result<(), HostError> {
        unsupported("status bar")
    }
    /// A card in the corner.
    fn notify(&mut self, _text: &str, _error: bool) -> Result<(), HostError> {
        unsupported("way to show a card")
    }
}

/// Where the terminal's settings are kept, by key. The application's settings file or a section of it.
pub trait HostSettings {
    /// The value of a setting, `None` for a key there is none of.
    fn get(&self, key: &str) -> Option<Value>;
    /// Sets a setting. An error for a key there is none of or a value it won't take.
    fn set(&mut self, key: &str, value: &Value) -> Result<(), String>;
    /// Keeps what was set.
    fn save(&mut self) -> Result<(), String>;
    /// Makes what was set show. Called after a set and before the save.
    fn apply(&mut self) {}
    /// Reads the settings again, for after their file was changed by something else. True when something changed, so
    /// what the host saved itself and finds again is not one. The error says why the file didn't read, and the settings
    /// are as they were. A source that has no file has nothing to read.
    fn reload(&mut self) -> Result<bool, String> {
        Ok(false)
    }
}

/// Settings in memory: a fixed list of keys with their values, each of which only takes a value of the kind it has.
#[derive(Clone, Debug, Default)]
pub struct MemorySettings {
    values: Vec<(String, Value)>,
    saved: usize,
}

impl MemorySettings {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A key with the value it starts with, which also says what kind of value it takes.
    #[must_use]
    pub fn with(mut self, key: &str, value: Value) -> Self {
        self.values.retain(|(k, _)| k != key);
        self.values.push((key.to_owned(), value));
        self
    }

    /// How many times they were saved.
    #[must_use]
    pub fn saves(&self) -> usize {
        self.saved
    }
}

fn same_kind(a: &Value, b: &Value) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
}

impl HostSettings for MemorySettings {
    fn get(&self, key: &str) -> Option<Value> {
        self.values
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }

    fn set(&mut self, key: &str, value: &Value) -> Result<(), String> {
        let Some((_, held)) = self.values.iter_mut().find(|(k, _)| k == key) else {
            return Err(format!("no setting called {key}."));
        };
        if !same_kind(held, value) {
            return Err(format!("{key} doesn't take that kind of value."));
        }
        *held = value.clone();
        Ok(())
    }

    fn save(&mut self) -> Result<(), String> {
        self.saved += 1;
        Ok(())
    }
}
