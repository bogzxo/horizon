//! One tab: the panes it is split into, its name, and what is still to be heard from it.

use std::path::Path;

use horizon_terminal::sessions::{SessionPane, TabView};
use horizon_terminal::split_tree::{NodeId, SplitDirection};

use crate::terminal_widget::{Closed, TerminalSplits, TerminalWidget};

/// Which tab it is, for as long as the tabs are there. No other tab ever gets the same one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TerminalTabId(pub u64);

/// One tab of [`TerminalTabs`](super::TerminalTabs).
pub struct TerminalTab {
    pub id: TerminalTabId,
    /// The task it belongs to.
    pub tag: Option<String>,
    /// The name that somebody or a task gave it.
    pub renamed: Option<String>,
    /// Its panes.
    pub splits: TerminalSplits,
    /// The folder it was opened in.
    pub initial_cwd: Option<String>,
    /// Whether it stays when its program has ended.
    pub keep_on_exit: bool,
    /// A bell rang while another tab was in front.
    pub has_bell: bool,
    /// How many bells were heard when it was last looked at.
    pub seen_bells: usize,
    /// The code its program ended with.
    pub last_exit_code: Option<i32>,
    /// Somebody ended its task.
    pub was_canceled: bool,
}

impl TerminalTab {
    #[must_use]
    pub fn new(id: TerminalTabId, splits: TerminalSplits, initial_cwd: Option<String>) -> Self {
        Self {
            id,
            tag: None,
            renamed: None,
            splits,
            initial_cwd,
            keep_on_exit: false,
            has_bell: false,
            seen_bells: 0,
            last_exit_code: None,
            was_canceled: false,
        }
    }

    /// How many panes it has.
    #[must_use]
    pub fn pane_count(&self) -> usize {
        self.splits.pane_count()
    }

    /// The pane that has or had the keyboard.
    #[must_use]
    pub fn active_pane(&self) -> Option<&TerminalWidget> {
        self.splits.active_pane()
    }

    pub fn active_pane_mut(&mut self) -> Option<&mut TerminalWidget> {
        self.splits.active_pane_mut()
    }

    /// Its panes in the order they are laid out.
    #[must_use]
    pub fn pane_ids(&self) -> Vec<NodeId> {
        self.splits.panes()
    }

    /// What it is called: its given name, else that of its pane, what the program calls itself unless that is only its own path,
    /// or the folder.
    #[must_use]
    pub fn title(&self) -> String {
        if let Some(name) = self.renamed.as_deref().filter(|s| !s.is_empty()) {
            return name.to_owned();
        }
        let Some(pane) = self.splits.active_pane() else {
            return "terminal".to_owned();
        };
        if let Some(custom) = pane.pane_name().filter(|s| !s.is_empty()) {
            return custom.to_owned();
        }
        let raw_title = pane.title().trim();
        if !raw_title.is_empty() && !title_says_nothing(raw_title) {
            return raw_title.to_owned();
        }
        if let Some(cwd) = self.active_cwd()
            && let Some(base) = folder_basename(&cwd)
        {
            return base;
        }
        if let Some(id) = pane.profile_id().filter(|s| !s.is_empty()) {
            return id.to_owned();
        }
        "terminal".to_owned()
    }

    /// Whether somebody or a task has named it or its pane.
    pub(super) fn has_own_name(&self) -> bool {
        let is_named = |name: Option<&str>| name.is_some_and(|name| !name.is_empty());
        is_named(self.renamed.as_deref()) || is_named(self.active_pane().and_then(|pane| pane.pane_name()))
    }

    /// The folder the active pane is in.
    #[must_use]
    pub fn active_cwd(&self) -> Option<String> {
        self.splits
            .active_pane()
            .and_then(|pane| {
                pane.working_directory()
                    .or_else(|| SessionPane::working_directory(pane).map(str::to_owned))
            })
            .filter(|s| !s.is_empty())
            .or_else(|| self.initial_cwd.clone().filter(|s| !s.is_empty()))
    }

    /// Whether the program of the active pane still runs.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.splits
            .active_pane()
            .is_some_and(|pane| pane.transport_attached() && pane.ended_with().is_none())
    }

    /// How many bells its panes have rung.
    #[must_use]
    pub fn total_bells(&self) -> usize {
        self.splits
            .panes()
            .into_iter()
            .filter_map(|id| self.splits.pane(id))
            .map(TerminalWidget::bells)
            .sum()
    }

    /// Its bells were heard.
    pub fn acknowledge_bell(&mut self) {
        self.has_bell = false;
        self.seen_bells = self.total_bells();
    }

    /// Looks for bells since the last time. `true` for a new one while another tab is in front.
    pub fn sync_bell(&mut self, active: bool) -> bool {
        let total = self.total_bells();
        if active {
            self.seen_bells = total;
            self.has_bell = false;
            return false;
        }
        if total > self.seen_bells {
            self.seen_bells = total;
            self.has_bell = true;
            return true;
        }
        false
    }

    /// Closes a pane, the active one if none is named.
    pub fn close_pane(&mut self, id: Option<NodeId>) -> Closed {
        self.splits.close_pane(id)
    }

    pub fn focus_neighbour(&mut self, direction: SplitDirection) -> bool {
        self.splits.focus_neighbour(direction)
    }

    pub fn swap_neighbour(&mut self, direction: SplitDirection) -> bool {
        self.splits.swap_neighbour(direction)
    }

    pub fn toggle_zoom(&mut self) {
        self.splits.toggle_zoom();
    }

    /// Clears the active pane with its scrollback.
    pub fn clear_active(&mut self) -> bool {
        let Some(pane) = self.splits.active_pane_mut() else {
            return false;
        };
        pane.clear_selection();
        pane.scroll_to_bottom();
        // ED 2 (clear viewport), ED 3 (clear scrollback), CUP (home cursor).
        pane.feed(b"\x1b[2J\x1b[3J\x1b[H");
        true
    }

    /// Ends the programs of all its panes.
    pub fn close_all_transports(&mut self) {
        for id in self.splits.panes() {
            if let Some(pane) = self.splits.pane_mut(id) {
                pane.close_transport();
            }
        }
    }

    /// Whether a command runs in one of its panes, as far as the shells say it.
    #[must_use]
    pub fn foreground_job_running(&self) -> bool {
        self.splits.panes().into_iter().any(|id| {
            let Some(pane) = self.splits.pane(id) else {
                return false;
            };
            if pane.ended_with().is_some() {
                return false;
            }
            pane.emulator().is_some_and(|emu| emu.tracker().command_running())
        })
    }

    /// What a [`Session`](horizon_terminal::sessions::Session) keeps of it.
    #[must_use]
    pub fn session_view(&self) -> TabView<'_, TerminalWidget> {
        self.splits.session_view(self.renamed.as_deref())
    }
}

impl Drop for TerminalTab {
    fn drop(&mut self) {
        self.close_all_transports();
    }
}

/// Whether a title is only the path of a program, as Windows gives one to a shell that has no title.
#[must_use]
pub fn title_says_nothing(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    lower.ends_with(".exe") && (title.contains('\\') || title.contains('/'))
}

#[must_use]
fn folder_basename(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return None;
    }
    let name = Path::new(trimmed)
        .file_name()
        .and_then(|s| s.to_str())
        .or_else(|| trimmed.rsplit(['/', '\\']).next())?;
    (!name.is_empty()).then(|| name.to_owned())
}
