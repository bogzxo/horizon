//! The host of the terminal plugins over this crate's panes: [`TerminalPluginHost`] is what an application that has
//! tabs of [`TerminalSplits`] keeps to run the plugins of its terminal.
//!
//! The plugin side is `horizon_terminal::hidl::TerminalHostCore`, which keeps the commands, profiles, history, output
//! rules and problem matchers a plugin changes and answers every member of the terminal object. This module is what it
//! asks for the rest: the tab strip ([`TerminalTabs`], real panes), the focused terminal (a [`TerminalWidget`] is a
//! `TerminalView`), and the things only the application has, which it supplies as [`TerminalHostServices`] (a way to
//! make a pane, to open a file, to show a list). A service the application leaves out is refused to the plugin as
//! unsupported, never answered as if it had worked.
//!
//! Programs with a screen of their own (`tui`) run in a pane of their own; what they ask of the application (open a
//! file, type into the shell they were started from, say something) is kept as [`TuiRequest`]s that
//! [`TerminalPluginHost::serve_tui_requests`] carries out, and their settings are the application's own, through a
//! [`SettingsBridge`].
//!
//! Needs the `terminal-hidl` feature.

mod settings;
mod watch;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use horizon_hidl::Value;
use horizon_terminal::hidl::{
    BlockInfo, Direction, HostError, HostMessage, SplitKind, Taken, TerminalHostCore,
    TerminalHostOptions, TerminalPanel, TerminalView, TuiPlace, TuiTarget,
};
use horizon_terminal::problems::{Problem, ProblemReader};
use horizon_terminal::profiles::{ProfileSet, TerminalProfile};
use horizon_terminal::sessions::SessionPane;
use horizon_terminal::split_tree::{NodeId, SplitDirection, SplitOrientation};
use horizon_terminal::tui::{self, TerminalTui, TuiEntry, TuiHost, TuiSettingsForm};

pub use settings::{SettingsBridge, SharedSettings};
pub use watch::FilePoller;

use super::{Closed, TerminalSplits, TerminalWidget};

fn unsupported<T>(what: &str) -> Result<T, HostError> {
    Err(HostError::unsupported(format!(
        "this program has no {what}"
    )))
}

// ----- What the application supplies -----------------------------------------------------------------------------------

/// What the application round the terminal does for a plugin, the things this crate can't. Making a pane is the one
/// thing every application has to say; the rest answer that there is none until it does.
pub trait TerminalHostServices {
    /// A pane for a tab or a split, of `profile` (the usual one when `None`), starting in `folder`. The application
    /// decides whether a shell is started in it and how its size is kept.
    fn new_pane(
        &mut self,
        profile: Option<&TerminalProfile>,
        folder: Option<&str>,
    ) -> Result<TerminalWidget, HostError>;

    /// A pane for a program with a screen of its own, which is a program and not a shell.
    fn new_program_pane(&mut self) -> TerminalWidget {
        TerminalWidget::new(80, 24)
    }

    /// Opens a file to edit at a line (1 for the first, 0 for wherever).
    fn open_file(&mut self, _path: &Path, _line: usize) -> Result<(), HostError> {
        unsupported("editor to open files in")
    }

    /// The command palette.
    fn palette(&mut self) -> Result<(), HostError> {
        unsupported("command palette")
    }

    /// Asks for one of a list and, later, calls [`TerminalPluginHost::answer_choice`] with `id`.
    fn choose(
        &mut self,
        _id: u64,
        _title: &str,
        _message: &str,
        _items: &[String],
    ) -> Result<(), HostError> {
        unsupported("way to ask for one of a list")
    }

    /// Asks for a line of text and, later, calls [`TerminalPluginHost::answer_text`] with `id`.
    fn ask_text(
        &mut self,
        _id: u64,
        _title: &str,
        _message: &str,
        _initial: &str,
    ) -> Result<(), HostError> {
        unsupported("way to ask for a line of text")
    }

    /// The program's settings window, at the terminal's settings.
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

// ----- The focused terminal ----------------------------------------------------------------------------------------------

impl TerminalView for TerminalWidget {
    fn send(&mut self, text: &str) {
        // What a plugin writes to the shell is not what the user typed: it is not a line run, whatever it ends with
        self.type_text_quietly(text);
    }

    fn feed(&mut self, text: &str) {
        self.feed_str(text);
    }

    fn screen_text(&self) -> String {
        let source = self.source();
        let first = source.scrollback_len();
        let rows: Vec<String> = (first..first + source.rows())
            .map(|at| {
                source
                    .row(at)
                    .map(|row| row.text(0, usize::MAX, true))
                    .unwrap_or_default()
            })
            .collect();
        rows.join("\n").trim_end().to_owned()
    }

    fn selection(&self) -> String {
        self.selected_text()
    }

    fn title(&self) -> String {
        TerminalWidget::title(self).to_owned()
    }

    fn columns(&self) -> usize {
        self.source().columns()
    }

    fn rows(&self) -> usize {
        self.source().rows()
    }

    fn running(&self) -> bool {
        self.ended_with().is_none()
    }

    fn folder(&self) -> String {
        self.working_directory().unwrap_or_default()
    }

    fn profile_id(&self) -> String {
        SessionPane::profile_id(self).unwrap_or_default().to_owned()
    }

    fn pane_title(&self) -> String {
        SessionPane::pane_name(self)
            .map_or_else(|| TerminalWidget::title(self).to_owned(), str::to_owned)
    }

    fn typed_line(&self) -> Result<String, HostError> {
        // What is typed at a prompt for a password, or to a program that does not echo it, is nobody's but the program's
        if at_secret_prompt(self) {
            return Ok(String::new());
        }
        let source = self.source();
        if !source.marks_seen() {
            return Err(HostError::unsupported(
                "the shell says nothing of its prompt (shell integration), so what is typed at it is not known",
            ));
        }
        let (Some((first, column)), true) = (source.input_start(), source.at_prompt()) else {
            return Ok(String::new());
        };
        let cursor = source.cursor();
        let last = source.scrollback_len() + cursor.y;
        let mut typed = String::new();
        for at in first..=last {
            let Some(row) = source.row(at) else { break };
            let from = if at == first { column } else { 0 };
            let to = if at == last { cursor.x } else { usize::MAX };
            typed.push_str(&row.text(from, to, false));
        }
        Ok(typed.trim_end().to_owned())
    }

    fn blocks(&self) -> Result<Vec<BlockInfo>, HostError> {
        Ok(TerminalWidget::blocks(self)
            .into_iter()
            .map(|block| BlockInfo {
                command: self.command_of(&block),
                exit: block.exit,
                row: block.prompt_row,
                guessed: block.guessed,
            })
            .collect())
    }

    fn output_of(&self, index: usize) -> Result<String, HostError> {
        Ok(TerminalWidget::blocks(self)
            .get(index)
            .map(|block| TerminalWidget::output_of(self, block))
            .unwrap_or_default())
    }

    fn select_output(&mut self, index: usize) -> Result<bool, HostError> {
        let block = TerminalWidget::blocks(self).get(index).cloned();
        Ok(block.is_some_and(|block| TerminalWidget::select_output(self, &block)))
    }

    fn scroll_to_block(&mut self, index: usize) -> Result<(), HostError> {
        if let Some(block) = TerminalWidget::blocks(self).get(index).cloned() {
            self.scroll_to_row(block.prompt_row);
            self.select_block(&block);
        }
        Ok(())
    }

    fn jump_command(&mut self, direction: i32) -> Result<bool, HostError> {
        Ok(self.jump_to_command(direction))
    }

    fn scroll(&mut self, rows: i32) -> Result<(), HostError> {
        self.scroll_by(rows as isize);
        Ok(())
    }

    fn scroll_to_end(&mut self, top: bool) -> Result<(), HostError> {
        TerminalWidget::scroll_to_end(self, top);
        Ok(())
    }

    fn find(&mut self, text: &str) -> Result<usize, HostError> {
        Ok(TerminalWidget::find(self, text))
    }

    fn find_next(&mut self, direction: i32) -> Result<bool, HostError> {
        Ok(TerminalWidget::find_next(self, direction))
    }

    fn find_clear(&mut self) -> Result<(), HostError> {
        self.clear_find();
        Ok(())
    }

    fn finding(&self) -> String {
        TerminalWidget::finding(self).to_owned()
    }
}

/// What the panes said about problems, in the order it happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProblemEvent {
    /// A problem a matcher read off the output of a pane.
    Found {
        problem: Problem,
        tab: u64,
        pane: NodeId,
    },
    /// A line was run in a pane: what was read off it before is old news.
    Cleared { tab: u64, pane: NodeId },
}

/// What the panes told of what was typed into them, kept for the host to take in.
#[derive(Default)]
struct LineBook {
    /// What has been typed into a pane since its last Return, as far as the host could follow it.
    lines: Vec<((u64, NodeId), String)>,
    events: Vec<Followed>,
}

enum Followed {
    /// A line was run in a shell and is to be kept and told.
    Run(String),
    /// Return was typed into a pane that is not at a prompt for a secret: what was read off it before is old news.
    ProblemsCleared { tab: u64, pane: NodeId },
    /// Bytes the user typed into a pane, for the others of the tab if it is broadcasting.
    Broadcast {
        tab: u64,
        from: NodeId,
        text: String,
    },
}

/// What a pane does with what was typed into it, the way the C# host's `Typed` does. The bytes have already gone where
/// they go; this only follows them.
fn follow(book: &RefCell<LineBook>, key: (u64, NodeId), pane: &mut TerminalWidget, bytes: &[u8]) {
    let text = String::from_utf8_lossy(bytes).into_owned();
    let Some(first) = text.chars().next() else {
        return;
    };
    // Somebody typing is a shell at its prompt, all of it drawn, the marks that wait are where they belong now
    pane.source_mut().settle_marks();

    let mut book = book.borrow_mut();
    let LineBook { lines, events } = &mut *book;
    let at = lines
        .iter()
        .position(|(k, _)| *k == key)
        .unwrap_or_else(|| {
            lines.push((key, String::new()));
            lines.len() - 1
        });
    let typed = &mut lines[at].1;

    // What is typed at a prompt for a password, or to a program that doesn't echo it, is nobody's but the program's: it
    // isn't passed on to other panes, kept in the history or told to a plugin, and nothing of it is remembered here
    let alternate = pane.source().modes().alternate_screen;
    if !alternate && pane.row_asks_for_secret(&pane.row_before_cursor(), typed) {
        if text == "\r" || text == "\n" {
            pane.source_mut().guess_prompt();
            typed.clear();
        } else if first >= ' ' && first != '\u{7f}' {
            typed.clear();
        }
        return;
    }

    events.push(Followed::Broadcast {
        tab: key.0,
        from: key.1,
        text: text.clone(),
    });
    match text.as_str() {
        "\r" | "\n" => {
            // The line as the shell has it, the keys alone lost an arrow back into the middle or a Tab completing a
            // word, and the history had the words out of order. They are kept for a shell whose prompt can't be found
            let keys = std::mem::take(typed);
            let drawn = TerminalView::typed_line(pane)
                .ok()
                .filter(|line| !line.is_empty());
            let line = drawn.unwrap_or_else(|| keys.clone());
            // Keys that weren't echoed back are a password for a program, not a line that was run
            let secret = pane.at_secret_prompt(&keys);
            pane.source_mut().guess_prompt();
            // What a compiler said is old news once a line is run again, whatever the line was (C# `ProblemsCleared`)
            events.push(Followed::ProblemsCleared {
                tab: key.0,
                pane: key.1,
            });
            if !secret {
                events.push(Followed::Run(line.trim().to_owned()));
            }
        }
        "\u{7f}" | "\u{8}" => {
            typed.pop();
        }
        _ if first == '\u{1b}' => {}
        _ if first < ' ' => {
            // Control with C or U throws the line away in every shell
            if text == "\u{3}" || text == "\u{15}" {
                typed.clear();
            }
        }
        _ => typed.push_str(&text),
    }
}

/// Whether a pane is at a prompt that asks for a secret, or a program is reading what it does not echo.
fn at_secret_prompt(pane: &TerminalWidget) -> bool {
    pane.at_secret_prompt("")
}

// ----- Tabs ----------------------------------------------------------------------------------------------------------------

/// A tab of the strip: panes split in a tree, and a title the user or a plugin gave it.
pub struct TerminalTab {
    id: u64,
    title: Option<String>,
    fallback: String,
    splits: TerminalSplits,
    broadcast: bool,
}

impl TerminalTab {
    /// A tab of one pane. `fallback` is what it is called while its shell has not named it, the profile's name.
    #[must_use]
    pub fn new(fallback: impl Into<String>, first: TerminalWidget) -> Self {
        Self {
            id: 0,
            title: None,
            fallback: fallback.into(),
            splits: TerminalSplits::new(first),
            broadcast: false,
        }
    }

    /// What the strip says: the name it was given, else what the focused pane's program calls itself, else the
    /// fallback.
    #[must_use]
    pub fn title(&self) -> String {
        if let Some(title) = &self.title {
            return title.clone();
        }
        self.splits
            .active_pane()
            .map(TerminalWidget::title)
            .filter(|title| !title.is_empty())
            .map_or_else(|| self.fallback.clone(), str::to_owned)
    }

    /// Names the tab, `None` for what its shell calls it.
    pub fn set_title(&mut self, title: Option<String>) {
        self.title = title.filter(|title| !title.is_empty());
    }

    #[must_use]
    pub fn splits(&self) -> &TerminalSplits {
        &self.splits
    }

    pub fn splits_mut(&mut self) -> &mut TerminalSplits {
        &mut self.splits
    }

    /// Whether what is typed goes to every pane of the tab ([`TerminalTabs::type_text`]).
    #[must_use]
    pub fn broadcasting(&self) -> bool {
        self.broadcast
    }

    /// Which tab it is for as long as it is in the strip, whatever its place.
    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }
}

/// The tab strip the plugin host works on.
#[derive(Default)]
pub struct TerminalTabs {
    tabs: Vec<TerminalTab>,
    current: usize,
    next_id: u64,
}

impl TerminalTabs {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts a tab at the end and opens it. Which place it is.
    pub fn push(&mut self, mut tab: TerminalTab) -> usize {
        self.next_id += 1;
        tab.id = self.next_id;
        self.tabs.push(tab);
        self.current = self.tabs.len() - 1;
        self.current
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    #[must_use]
    pub fn tabs(&self) -> &[TerminalTab] {
        &self.tabs
    }

    pub fn tabs_mut(&mut self) -> &mut [TerminalTab] {
        &mut self.tabs
    }

    /// The place of the open tab, `None` for no tab.
    #[must_use]
    pub fn current_index(&self) -> Option<usize> {
        (!self.tabs.is_empty()).then(|| self.current.min(self.tabs.len() - 1))
    }

    #[must_use]
    pub fn current(&self) -> Option<&TerminalTab> {
        self.current_index().map(|at| &self.tabs[at])
    }

    pub fn current_mut(&mut self) -> Option<&mut TerminalTab> {
        let at = self.current_index()?;
        Some(&mut self.tabs[at])
    }

    /// Opens a tab by its place, false when there is none.
    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() {
            return false;
        }
        self.current = index;
        true
    }

    /// Takes a tab out, the open one staying open where it can.
    pub fn remove(&mut self, index: usize) -> Option<TerminalTab> {
        if index >= self.tabs.len() {
            return None;
        }
        let tab = self.tabs.remove(index);
        if index < self.current || self.current >= self.tabs.len() {
            self.current = self.current.saturating_sub(1);
        }
        Some(tab)
    }

    /// Moves a tab to another place, which it then has open.
    pub fn move_tab(&mut self, index: usize, to: usize) -> bool {
        if index >= self.tabs.len() || to >= self.tabs.len() {
            return false;
        }
        let tab = self.tabs.remove(index);
        self.tabs.insert(to, tab);
        self.current = to;
        true
    }

    fn position_of(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    /// Types text into the open tab: its focused pane, or every pane of it when it is broadcasting. The application
    /// sends what the user types through here, which is what makes `broadcast` do what it says.
    ///
    /// What is typed at a prompt for a password is the pane's alone: it is not passed on to the other panes, and a pane
    /// that is at such a prompt is not given what is typed into another.
    pub fn type_text(&mut self, text: &str) {
        let Some(tab) = self.current_mut() else {
            return;
        };
        let active = tab.splits.active();
        let secret_here = tab.splits.active_pane().is_some_and(at_secret_prompt);
        // A pane that tells its host what is typed into it (see `TerminalPluginHost`) has the others given it from there,
        // one that does not is done for here
        let reports = tab
            .splits
            .active_pane()
            .is_some_and(TerminalWidget::has_input_observer);
        if tab.broadcast && !secret_here && !reports {
            for id in tab.splits.panes() {
                let Some(pane) = tab.splits.pane_mut(id) else {
                    continue;
                };
                if Some(id) == active {
                    pane.type_text(text);
                } else if !at_secret_prompt(pane) {
                    pane.type_text_quietly(text);
                }
            }
        } else if let Some(pane) = tab.splits.active_pane_mut() {
            pane.type_text(text);
        }
    }
}

// ----- What a program with a screen of its own asks ---------------------------------------------------------------

/// What a program with a screen of its own asked of the application, kept for [`TerminalPluginHost::serve_tui_requests`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TuiRequest {
    /// A file to open at a line.
    Open { path: String, line: i64 },
    /// Text for the shell of the pane the program was started from, or the keyboard's pane of that tab when the pane has
    /// since gone.
    Type {
        tab: u64,
        pane: Option<NodeId>,
        text: String,
    },
    /// A line for the status bar.
    Say(String),
}

type Requests = Rc<RefCell<Vec<TuiRequest>>>;

/// What a program with a screen of its own is given to ask with.
struct UiTuiHost {
    folder: String,
    tab: u64,
    /// The pane that had the keyboard when the program was started.
    pane: Option<NodeId>,
    requests: Requests,
    settings: Option<SettingsBridge>,
    /// Where a program that is not one of the terminal's own may look and open, `None` for no limit.
    roots: Option<Vec<PathBuf>>,
}

impl UiTuiHost {
    fn permitted(&self, path: &str) -> bool {
        let Some(roots) = &self.roots else {
            return true;
        };
        let wanted = Path::new(path);
        if wanted.components().any(|c| c.as_os_str() == "..") {
            return false;
        }
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let wanted = canon(wanted);
        roots.iter().any(|root| wanted.starts_with(canon(root)))
    }
}

impl TuiHost for UiTuiHost {
    fn open(&mut self, path: &str, line: i64) {
        if self.permitted(path) {
            self.requests.borrow_mut().push(TuiRequest::Open {
                path: path.to_owned(),
                line,
            });
        } else {
            self.requests.borrow_mut().push(TuiRequest::Say(format!(
                "{path} is not a place this program may open"
            )));
        }
    }

    fn type_text(&mut self, text: &str) {
        self.requests.borrow_mut().push(TuiRequest::Type {
            tab: self.tab,
            pane: self.pane,
            text: text.to_owned(),
        });
    }

    fn say(&mut self, text: &str) {
        self.requests
            .borrow_mut()
            .push(TuiRequest::Say(text.to_owned()));
    }

    fn folder(&self) -> String {
        self.folder.clone()
    }

    fn files(&mut self, folder: &str) -> Vec<TuiEntry> {
        if !self.permitted(folder) {
            return Vec::new();
        }
        list_folder(Path::new(folder))
    }

    fn settings(&mut self) -> Option<TuiSettingsForm> {
        self.settings.as_ref().and_then(SettingsBridge::form)
    }

    fn set_setting(&mut self, key: &str, value: &Value) -> bool {
        self.settings
            .as_ref()
            .is_some_and(|settings| settings.change_from_program(key, value))
    }
}

/// The entries of a folder, as the files program lists them.
fn list_folder(folder: &Path) -> Vec<TuiEntry> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let meta = entry.metadata().ok();
            TuiEntry {
                hidden: name.starts_with('.'),
                path: entry.path().to_string_lossy().into_owned(),
                folder: meta.as_ref().is_some_and(std::fs::Metadata::is_dir),
                size: meta.as_ref().map_or(0, std::fs::Metadata::len),
                modified: meta
                    .and_then(|m| m.modified().ok())
                    .map(date_of)
                    .unwrap_or_default(),
                name,
            }
        })
        .collect()
}

/// A time as `2026-12-20 14:05`, in UTC.
fn date_of(time: SystemTime) -> String {
    let seconds = time
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let days = seconds.div_euclid(86_400);
    let of_day = seconds.rem_euclid(86_400);
    // Days since 1970-01-01 as a civil date
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        of_day / 3600,
        of_day % 3600 / 60
    )
}

// ----- The panel the core works on ---------------------------------------------------------------------------------

struct UiPanel<'a> {
    tabs: &'a mut TerminalTabs,
    services: &'a mut dyn TerminalHostServices,
    requests: &'a Requests,
    settings: &'a SettingsBridge,
    roots: &'a [PathBuf],
}

fn orientation(kind: SplitKind) -> SplitOrientation {
    match kind {
        SplitKind::Right => SplitOrientation::Horizontal,
        SplitKind::Down => SplitOrientation::Vertical,
    }
}

fn direction(direction: Direction) -> SplitDirection {
    match direction {
        Direction::Left => SplitDirection::Left,
        Direction::Right => SplitDirection::Right,
        Direction::Up => SplitDirection::Up,
        Direction::Down => SplitDirection::Down,
    }
}

impl UiPanel<'_> {
    fn pane_for(
        &mut self,
        profile: Option<&TerminalProfile>,
        folder: Option<&str>,
    ) -> Result<TerminalWidget, HostError> {
        let mut pane = self.services.new_pane(profile, folder)?;
        if let Some(profile) = profile {
            pane.set_profile(Some(profile), folder);
        }
        Ok(pane)
    }
}

impl TerminalPanel for UiPanel<'_> {
    fn tab_titles(&self) -> Vec<String> {
        self.tabs.tabs().iter().map(TerminalTab::title).collect()
    }

    fn current_tab(&self) -> Option<usize> {
        self.tabs.current_index()
    }

    fn new_tab(
        &mut self,
        profile: Option<&TerminalProfile>,
        folder: Option<&str>,
    ) -> Result<usize, HostError> {
        let pane = self.pane_for(profile, folder)?;
        let name = profile.map_or_else(|| "shell".to_owned(), |p| p.name.clone());
        Ok(self.tabs.push(TerminalTab::new(name, pane)))
    }

    fn close_tab(&mut self, index: usize) -> Result<(), HostError> {
        self.tabs
            .remove(index)
            .map(|_| ())
            .ok_or_else(|| HostError::failed(format!("there is no tab {index}")))
    }

    fn select_tab(&mut self, index: usize) -> Result<(), HostError> {
        if self.tabs.select(index) {
            Ok(())
        } else {
            Err(HostError::failed(format!("there is no tab {index}")))
        }
    }

    fn focused_view(&mut self) -> Option<&mut dyn TerminalView> {
        self.tabs
            .current_mut()?
            .splits
            .active_pane_mut()
            .map(|pane| pane as &mut dyn TerminalView)
    }

    fn rename_tab(&mut self, index: usize, title: &str) -> Result<(), HostError> {
        let tab = self
            .tabs
            .tabs_mut()
            .get_mut(index)
            .ok_or_else(|| HostError::failed(format!("there is no tab {index}")))?;
        tab.set_title(Some(title.to_owned()));
        Ok(())
    }

    fn move_tab(&mut self, index: usize, to: usize) -> Result<(), HostError> {
        if self.tabs.move_tab(index, to) {
            Ok(())
        } else {
            Err(HostError::failed(format!(
                "a tab can't go from {index} to {to}"
            )))
        }
    }

    fn pane_count(&self) -> usize {
        self.tabs.current().map_or(0, |tab| tab.splits.pane_count())
    }

    fn split(
        &mut self,
        kind: SplitKind,
        profile: Option<&TerminalProfile>,
    ) -> Result<bool, HostError> {
        let Some(folder) = self
            .tabs
            .current()
            .and_then(|tab| tab.splits.active_pane())
            .map(|pane| pane.working_directory())
        else {
            return Ok(false);
        };
        let pane = self.pane_for(profile, folder.as_deref())?;
        let Some(tab) = self.tabs.current_mut() else {
            return Ok(false);
        };
        Ok(tab.splits.split(orientation(kind), pane).is_some())
    }

    fn close_pane(&mut self) -> Result<(), HostError> {
        let Some(at) = self.tabs.current_index() else {
            return Err(HostError::failed("there is no pane to close"));
        };
        match self.tabs.tabs_mut()[at].splits.close_pane(None) {
            Closed::Nothing => Err(HostError::failed("there is no pane to close")),
            Closed::Pane => Ok(()),
            Closed::Tab => {
                self.tabs.remove(at);
                Ok(())
            }
        }
    }

    fn focus_neighbour(&mut self, way: Direction) -> Result<bool, HostError> {
        Ok(self
            .tabs
            .current_mut()
            .is_some_and(|tab| tab.splits.focus_neighbour(direction(way))))
    }

    fn swap_neighbour(&mut self, way: Direction) -> Result<bool, HostError> {
        Ok(self
            .tabs
            .current_mut()
            .is_some_and(|tab| tab.splits.swap_neighbour(direction(way))))
    }

    fn toggle_zoom(&mut self) -> Result<(), HostError> {
        match self.tabs.current_mut() {
            Some(tab) => {
                tab.splits.toggle_zoom();
                Ok(())
            }
            None => Err(HostError::failed("there is no pane to zoom")),
        }
    }

    fn rename_pane(&mut self, name: &str) -> Result<(), HostError> {
        match self
            .tabs
            .current_mut()
            .and_then(|tab| tab.splits.active_pane_mut())
        {
            Some(pane) => {
                pane.set_pane_name(Some(name.to_owned()));
                Ok(())
            }
            None => Err(HostError::failed("there is no pane to name")),
        }
    }

    fn toggle_broadcast(&mut self) -> Result<bool, HostError> {
        match self.tabs.current_mut() {
            Some(tab) => {
                tab.broadcast = !tab.broadcast;
                Ok(tab.broadcast)
            }
            None => Err(HostError::failed("there is no tab to type into")),
        }
    }

    fn run_tui(&mut self, target: &TuiTarget, place: TuiPlace) -> Result<(), HostError> {
        let (name, source, roots) = match target {
            TuiTarget::Shipped(name) => (
                (*name).to_owned(),
                tui::shipped(name)
                    .ok_or_else(|| HostError::failed(format!("{name} is not there")))?
                    .to_owned(),
                None,
            ),
            TuiTarget::File(file) => {
                let source = std::fs::read_to_string(file).map_err(|e| {
                    HostError::failed(format!("{} can't be read, {e}", file.display()))
                })?;
                let name = file
                    .file_stem()
                    .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
                // A program that is not the terminal's own reaches what a plugin may reach and no further
                let mut roots: Vec<PathBuf> = self.roots.to_vec();
                if let Some(parent) = file.parent() {
                    roots.push(parent.to_path_buf());
                }
                (name, source, Some(roots))
            }
        };
        let (tab, pane, folder) = self.tabs.current().map_or((None, None, None), |tab| {
            (
                Some(tab.id),
                tab.splits.active(),
                Some(tab.splits.active_pane().and_then(|p| p.working_directory())),
            )
        });
        let host = UiTuiHost {
            folder: folder.flatten().unwrap_or_else(|| ".".to_owned()),
            tab: tab.unwrap_or(0),
            pane,
            requests: Rc::clone(self.requests),
            settings: Some(self.settings.clone()),
            roots,
        };
        let mut pane = self.services.new_program_pane();
        pane.attach_program(Box::new(TerminalTui::new(name.clone(), source, host)));
        match (place, self.tabs.current_mut()) {
            (TuiPlace::Split | TuiPlace::Down, Some(tab)) => {
                let how = if place == TuiPlace::Split {
                    SplitOrientation::Horizontal
                } else {
                    SplitOrientation::Vertical
                };
                tab.splits
                    .split(how, pane)
                    .map(|_| ())
                    .ok_or_else(|| HostError::failed("the pane couldn't be split"))
            }
            _ => {
                self.tabs.push(TerminalTab::new(name, pane));
                Ok(())
            }
        }
    }

    fn palette(&mut self) -> Result<(), HostError> {
        self.services.palette()
    }

    fn choose(
        &mut self,
        id: u64,
        title: &str,
        message: &str,
        items: &[String],
    ) -> Result<(), HostError> {
        self.services.choose(id, title, message, items)
    }

    fn ask_text(
        &mut self,
        id: u64,
        title: &str,
        message: &str,
        initial: &str,
    ) -> Result<(), HostError> {
        self.services.ask_text(id, title, message, initial)
    }

    fn open_file(&mut self, path: &Path, line: usize) -> Result<(), HostError> {
        self.services.open_file(path, line)
    }

    fn show_settings(&mut self) -> Result<(), HostError> {
        self.services.show_settings()
    }

    fn zoom(&mut self, steps: f32) -> Result<(), HostError> {
        self.services.zoom(steps)
    }

    fn copy_text(&mut self, text: &str) -> Result<(), HostError> {
        self.services.copy_text(text)
    }

    fn say(&mut self, text: &str) -> Result<(), HostError> {
        self.services.say(text)
    }

    fn notify(&mut self, text: &str, error: bool) -> Result<(), HostError> {
        self.services.notify(text, error)
    }
}

// ----- The host ------------------------------------------------------------------------------------------------------

/// The terminal plugins of an application with tabs of [`TerminalSplits`]: the plugin host core, the tab strip it works
/// on and the application's services. The application calls [`update`](Self::update) every frame, hands it what
/// happened (a line run, a shell ended) and answers the questions it was asked ([`TerminalHostServices::choose`]).
pub struct TerminalPluginHost {
    core: TerminalHostCore,
    tabs: TerminalTabs,
    services: Box<dyn TerminalHostServices>,
    requests: Requests,
    settings: SettingsBridge,
    problems: Rc<RefCell<Vec<Problem>>>,
    problem_events: Rc<RefCell<Vec<ProblemEvent>>>,
    applied: (u32, u32),
    reloaded: Vec<Taken>,
    poller: Option<FilePoller>,
    /// What has been typed into a pane since its last Return, as far as the host could follow it.
    book: Rc<RefCell<LineBook>>,
}

impl TerminalPluginHost {
    /// A host for the profiles an application opens tabs of, with the settings it keeps.
    #[must_use]
    pub fn new(
        options: TerminalHostOptions,
        settings: SettingsBridge,
        profiles: ProfileSet,
        services: Box<dyn TerminalHostServices>,
    ) -> Self {
        Self {
            core: TerminalHostCore::new(options, Box::new(settings.clone()), profiles),
            tabs: TerminalTabs::new(),
            services,
            requests: Rc::default(),
            settings,
            problems: Rc::default(),
            problem_events: Rc::default(),
            applied: (u32::MAX, u32::MAX),
            reloaded: Vec::new(),
            poller: None,
            book: Rc::default(),
        }
    }

    #[must_use]
    pub fn core(&self) -> &TerminalHostCore {
        &self.core
    }

    pub fn core_mut(&mut self) -> &mut TerminalHostCore {
        &mut self.core
    }

    #[must_use]
    pub fn tabs(&self) -> &TerminalTabs {
        &self.tabs
    }

    pub fn tabs_mut(&mut self) -> &mut TerminalTabs {
        &mut self.tabs
    }

    #[must_use]
    pub fn settings(&self) -> &SettingsBridge {
        &self.settings
    }

    fn with_panel<R>(
        &mut self,
        run: impl FnOnce(&mut TerminalHostCore, &mut UiPanel<'_>) -> R,
    ) -> R {
        let roots = {
            let options = self.core.options();
            let mut roots = options.open_roots.clone();
            roots.extend(options.tui_folders.iter().cloned());
            roots
        };
        let mut panel = UiPanel {
            tabs: &mut self.tabs,
            services: &mut *self.services,
            requests: &self.requests,
            settings: &self.settings,
            roots: &roots,
        };
        let result = run(&mut self.core, &mut panel);
        // What the call opened (a tab, a split, a program) is followed from its first key
        self.wire_inputs();
        result
    }

    /// Opens a tab of a profile (the usual one for `None`) in the strip, as `new_tab` of a plugin does.
    pub fn open_tab(
        &mut self,
        profile: Option<&str>,
        folder: Option<&str>,
    ) -> Result<usize, HostError> {
        let text = |value: Option<&str>| value.map_or(Value::Null, |v| Value::String(v.to_owned()));
        let args = [text(profile), text(folder)];
        match self.call("", "new_tab", &args)? {
            Value::Number(index) => Ok(index as usize),
            other => Err(HostError::failed(format!("new_tab answered {other:?}"))),
        }
    }

    // ----- Plugins and what they were handed

    /// Loads every plugin folder of `root`, how many ran.
    pub fn load_plugins(&mut self, root: &Path, built_in: bool) -> usize {
        self.with_panel(|core, panel| core.load_folder(root, built_in, panel))
    }

    /// Loads one plugin from its folder.
    pub fn load_plugin(&mut self, folder: impl Into<PathBuf>, built_in: bool) -> bool {
        let folder = folder.into();
        self.with_panel(|core, panel| core.load_plugin(folder, built_in, panel))
    }

    /// Loads a plugin whose text the application has.
    pub fn load_plugin_source(&mut self, folder: impl Into<PathBuf>, source: &str) -> bool {
        let folder = folder.into();
        self.with_panel(|core, panel| core.load_plugin_source(folder, source, panel))
    }

    /// A call on the terminal object by the application itself, as a plugin would make it.
    pub fn call(&mut self, plugin: &str, member: &str, args: &[Value]) -> Result<Value, HostError> {
        self.with_panel(|core, panel| core.call(plugin, member, args, panel))
    }

    /// The program is up and its first tab is open.
    pub fn started(&mut self) {
        self.with_panel(|core, panel| core.started(panel));
    }

    pub fn tabs_changed(&mut self) {
        self.with_panel(|core, panel| core.tabs_changed(panel));
    }

    pub fn focus_changed(&mut self) {
        self.with_panel(|core, panel| core.focus_changed(panel));
    }

    pub fn shell_exited(&mut self, code: i32) {
        self.with_panel(|core, panel| core.shell_exited(code, panel));
    }

    pub fn theme_changed(&mut self, name: &str) {
        self.with_panel(|core, panel| core.theme_changed(name, panel));
    }

    /// A line was run in a shell: kept in the history and given to the plugins.
    pub fn line_run(&mut self, line: &str) -> bool {
        self.with_panel(|core, panel| core.line_run(line, panel))
    }

    /// Text the user types into the open tab, as the application's key handling gives it: it goes to the pane with the
    /// keyboard, and to the others of a tab that is broadcasting, and what the host follows of it (see
    /// [`flush_input`](Self::flush_input)) is taken in now.
    pub fn type_text(&mut self, text: &str) {
        self.wire_inputs();
        self.tabs.type_text(text);
        self.flush_input();
    }

    /// What the user typed into the pane with the keyboard, for an application that does not give the host the panes'
    /// input (a pane the host did not open): the host follows the line being typed, and Return puts it in the history
    /// and tells the plugins (`on_line`). True when a line was run and kept. Panes the host holds report what is typed
    /// into them by themselves ([`TerminalWidget::set_input_observer`]), which does not touch where the bytes go; do not
    /// give the same keys to both.
    ///
    /// What is typed at a prompt for a password, or to a program that does not echo it, is nobody's but the program's: it
    /// is not kept in the history, not told to a plugin, not passed on to other panes and nothing of it is remembered
    /// here. Keys that were not echoed back are a password for a program, not a line that was run.
    pub fn typed(&mut self, bytes: &str) -> bool {
        let Some(tab) = self.tabs.current_mut() else {
            return false;
        };
        let key = (tab.id, tab.splits.active());
        let (Some(id), Some(pane)) = (key.1, tab.splits.active_pane_mut()) else {
            return false;
        };
        follow(&self.book, (key.0, id), pane, bytes.as_bytes());
        self.flush_input()
    }

    /// Takes in what the panes told of what was typed into them since the last time: a line that was run goes to the
    /// history and the plugins, what was typed into one pane of a broadcasting tab goes to the others (not the ones at a
    /// prompt for a secret). Called every [`update`](Self::update), and by the methods that type. True when a line was
    /// run and kept.
    pub fn flush_input(&mut self) -> bool {
        let events = std::mem::take(&mut self.book.borrow_mut().events);
        let mut ran = false;
        for event in events {
            match event {
                Followed::Run(line) => {
                    ran |= self.with_panel(|core, panel| core.line_run(&line, panel));
                }
                Followed::ProblemsCleared { tab, pane } => {
                    self.problem_events
                        .borrow_mut()
                        .push(ProblemEvent::Cleared { tab, pane });
                }
                Followed::Broadcast { tab, from, text } => {
                    let Some(at) = self.tabs.position_of(tab) else {
                        continue;
                    };
                    let tab = &mut self.tabs.tabs_mut()[at];
                    if !tab.broadcast {
                        continue;
                    }
                    for id in tab.splits.panes() {
                        if id == from {
                            continue;
                        }
                        if let Some(pane) = tab.splits.pane_mut(id) {
                            if !at_secret_prompt(pane) {
                                pane.type_text_quietly(&text);
                            }
                        }
                    }
                }
            }
        }
        ran
    }

    /// Has every pane of every tab tell the host what is typed into it. Done for the panes that do not yet.
    fn wire_inputs(&mut self) {
        for tab in self.tabs.tabs_mut() {
            let tab_id = tab.id;
            for id in tab.splits.panes() {
                let Some(pane) = tab.splits.pane_mut(id) else {
                    continue;
                };
                if pane.has_input_observer() {
                    continue;
                }
                let book = Rc::clone(&self.book);
                pane.set_input_observer(move |pane, bytes| {
                    follow(&book, (tab_id, id), pane, bytes)
                });
            }
        }
    }

    /// The answer to a list the application showed for a plugin.
    pub fn answer_choice(&mut self, id: u64, picked: Option<usize>) -> bool {
        self.with_panel(|core, panel| core.answer_choice(id, picked, panel))
    }

    /// The answer to a line of text the application asked for.
    pub fn answer_text(&mut self, id: u64, text: Option<String>) -> bool {
        self.with_panel(|core, panel| core.answer_text(id, text, panel))
    }

    /// Tells the host a file changed, the way a file watcher or the application's own save would. True when it is a file
    /// the host reads (the settings, a keys file, a file of a user's plugin) and was queued; anything else queues nothing.
    pub fn note_changed(&mut self, path: impl AsRef<Path>) -> bool {
        self.core.note_changed(path)
    }

    /// How long until what was noted is taken in, in seconds, `None` when nothing is waiting: an application that only
    /// updates when something happened asks to be woken then and not before.
    #[must_use]
    pub fn wake_in(&self) -> Option<f32> {
        let polling = self.poller.as_ref().map(FilePoller::next_in);
        match (self.core.wake_in(), polling) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Has the host look at the files it reads (the settings, the keys, the user's plugins) itself, every
    /// `interval_seconds` of the time [`update`](Self::update) is given, for an application with no file watcher to tell
    /// it with [`note_changed`](Self::note_changed). A change found goes the same way one told does: it is taken in once
    /// the burst has settled.
    pub fn watch_files(&mut self, interval_seconds: f32) {
        self.poller = Some(FilePoller::new(interval_seconds));
    }

    /// Stops looking at the files; what was noted and not yet taken in still is.
    pub fn stop_watching(&mut self) {
        self.poller = None;
    }

    fn poll_files(&mut self, seconds: f32) {
        let Some(poller) = &mut self.poller else {
            return;
        };
        let options = self.core.options();
        let changed = poller.advance(seconds, || {
            let mut files: Vec<PathBuf> = options.keys_files.clone();
            files.extend(options.settings_file.clone());
            let folders = options
                .plugin_folders
                .iter()
                .filter(|(_, built_in)| !built_in)
                .map(|(folder, _)| folder.clone())
                .collect();
            (files, folders)
        });
        for path in changed {
            self.core.note_changed(path);
        }
    }

    /// Binds the commands to what the keys files say. Once the commands are registered, or again after a file changed.
    pub fn load_keys(&mut self) {
        self.with_panel(|core, panel| core.load_keys(panel));
    }

    /// What taking in changed files did since the last time this was asked, one for each burst.
    pub fn take_reloaded(&mut self) -> Vec<Taken> {
        std::mem::take(&mut self.reloaded)
    }

    /// What the host said that the application had no place to show.
    pub fn take_messages(&mut self) -> Vec<HostMessage> {
        self.core.take_messages()
    }

    /// The problems the panes read from what programs wrote, with the problem matchers plugins added, taken.
    pub fn take_problems(&mut self) -> Vec<Problem> {
        std::mem::take(&mut self.problems.borrow_mut())
    }

    /// What the panes said was wrong and when a line was run again, in the order it happened, taken: the problems of
    /// [`take_problems`](Self::take_problems) with the pane they were read off (their file found from the folder the
    /// shell was in when it can be, as C# `Found` does) and the moments a Return made what was said before old news
    /// (C# `ProblemsCleared`). Only what was read off a pane's output is here. What a plugin adds itself (through a
    /// member the application gave it) or what an editor says of a file is the application's to keep, and it is the
    /// application that decides what a `Cleared` takes out of them.
    pub fn take_problem_events(&mut self) -> Vec<ProblemEvent> {
        let mut events = std::mem::take(&mut *self.problem_events.borrow_mut());
        for event in &mut events {
            if let ProblemEvent::Found { problem, tab, pane } = event {
                let folder = self
                    .tabs
                    .tabs()
                    .iter()
                    .find(|t| t.id == *tab)
                    .and_then(|t| t.splits.pane(*pane))
                    .and_then(TerminalWidget::working_directory);
                if let Some(file) = horizon_terminal::problems::links::resolve(
                    &problem.file,
                    folder.as_deref(),
                    None,
                ) {
                    problem.file = file;
                }
            }
        }
        events
    }

    /// Adds members to the terminal object of the plugins that are the application's own, before any plugin is loaded.
    /// See [`TerminalHostCore::add_members`].
    pub fn add_members(
        &mut self,
        functions: &[horizon_terminal::hidl::ApiFunction],
        handler: impl horizon_terminal::hidl::HostMembers + 'static,
    ) -> Result<(), HostError> {
        self.core.add_members(functions, handler)
    }

    // ----- Every frame

    /// What a frame does for the plugins: the functions they asked to have called every tick, the commands and
    /// answers waiting, what the programs with a screen of their own asked, and the output rules and problem
    /// matchers on every pane. How many callbacks ran.
    ///
    /// This is also where a change to a file reaches the plugins: what [`note_changed`](Self::note_changed) was told is
    /// taken in here, once its burst has settled, before anything is called, so no plugin is in the middle of a call
    /// while it is replaced. With nothing noted that costs nothing.
    pub fn update(&mut self, seconds: f32) -> usize {
        self.flush_input();
        if !self.book.borrow().lines.is_empty() {
            // What was typed into a pane that is gone is let go of
            let tabs = &self.tabs;
            self.book.borrow_mut().lines.retain(|((tab, pane), _)| {
                tabs.tabs()
                    .iter()
                    .find(|t| t.id == *tab)
                    .is_some_and(|t| t.splits.pane(*pane).is_some())
            });
        }
        self.poll_files(seconds);
        if let Some(taken) = self.with_panel(|core, panel| core.reload_due(seconds, panel)) {
            self.reloaded.push(taken);
        }
        self.flush_messages();
        self.with_panel(|core, panel| core.tick(seconds, panel));
        let ran = self.with_panel(|core, panel| core.pump(panel));
        self.serve_tui_requests();
        self.apply_to_panes();
        ran
    }

    /// What the host kept to say (a setting it could not keep) to the user, as cards where the application has them.
    fn flush_messages(&mut self) {
        for message in self.core.take_messages() {
            if self.services.notify(&message.text, message.error).is_err() {
                self.core.keep_message(message.text, message.error);
            }
        }
    }

    /// Carries out what programs with a screen of their own asked: a file opened, text typed into the shell they were
    /// started from, a line said. How many were carried out; one the application could not do is said to the user.
    pub fn serve_tui_requests(&mut self) -> usize {
        let requests = std::mem::take(&mut *self.requests.borrow_mut());
        let mut served = 0;
        for request in requests {
            let done = match request {
                TuiRequest::Open { path, line } => self
                    .services
                    .open_file(Path::new(&path), usize::try_from(line).unwrap_or(0))
                    .map_err(|e| e.to_string()),
                TuiRequest::Type { tab, pane, text } => match self.tabs.position_of(tab) {
                    Some(at) => {
                        let splits = &mut self.tabs.tabs_mut()[at].splits;
                        let target = match pane.and_then(|id| splits.pane_mut(id)) {
                            Some(origin) => Some(origin),
                            None => splits.active_pane_mut(),
                        };
                        if let Some(target) = target {
                            target.type_text(&text);
                        }
                        Ok(())
                    }
                    None => Err("the tab the program was started from is gone".to_owned()),
                },
                TuiRequest::Say(text) => self.services.say(&text).map_err(|e| e.to_string()),
            };
            match done {
                Ok(()) => served += 1,
                Err(why) => {
                    if self.services.notify(&why, true).is_err() {
                        self.core.keep_message(why, true);
                    }
                }
            }
        }
        served
    }

    /// Gives every pane the output rules and the problem matchers the plugins made, when they changed or a pane has
    /// none yet. `highlight_output` in the settings, when there is one and it is off, leaves the output as it is.
    pub fn apply_to_panes(&mut self) {
        let highlight = !matches!(
            horizon_terminal::hidl::HostSettings::get(&self.settings, "highlight_output"),
            Some(Value::Bool(false))
        );
        let versions = (
            self.core.highlighter().version() + u32::from(highlight) * 0x8000_0000,
            self.core.problem_matchers_version(),
        );
        let changed = versions != self.applied;
        self.applied = versions;
        for tab in self.tabs.tabs_mut() {
            for id in tab.splits.panes() {
                let Some(pane) = tab.splits.pane_mut(id) else {
                    continue;
                };
                let fresh = highlight && pane.output_highlighter_mut().is_none();
                if !changed && !fresh {
                    continue;
                }
                pane.set_output_highlighter(highlight.then(|| self.core.highlighter().clone()));
                let sink = Rc::clone(&self.problems);
                let events = Rc::clone(&self.problem_events);
                let tab_id = tab.id;
                pane.set_problem_reader(
                    ProblemReader::new(self.core.problem_matchers().to_vec()),
                    move |problem| {
                        events.borrow_mut().push(ProblemEvent::Found {
                            problem: problem.clone(),
                            tab: tab_id,
                            pane: id,
                        });
                        sink.borrow_mut().push(problem);
                    },
                );
            }
        }
    }
}
