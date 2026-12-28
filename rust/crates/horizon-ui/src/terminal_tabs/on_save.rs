//! What can be done about a command that has ended: read about its failure, go to its first error, and have it run again at every
//! save until somebody has enough of it.

use horizon_terminal::problems::ProblemReader;

use super::TerminalTabs;
use super::tab::{TerminalTab, TerminalTabId};
use super::tasks::{PromptLine, TerminalProblem, line_at};

/// The most of a command's output that a report has, in bytes from its end.
const MOST_REPORT_BYTES: usize = 6000;

/// A command that runs again at every save.
#[derive(Debug)]
pub(super) struct OnSave {
    pub(super) tab: TerminalTabId,
    command: String,
    /// How many commands its shell had finished when it was last typed.
    typed_at: Option<u32>,
}

impl TerminalTabs {
    /// Has the last command of a tab run again whenever [`run_on_save`](Self::run_on_save) is called, or no longer if it does
    /// already. Whether it does now, `None` if there is no such command.
    pub fn toggle_on_save(&mut self, tab: TerminalTabId) -> Option<bool> {
        let pane = self.tab(tab)?.active_pane()?;
        let command = pane.last_run().map(|block| pane.command_of(&block)).unwrap_or_default();
        let command = command.trim();
        let had = self
            .on_save
            .iter()
            .position(|line| line.tab == tab)
            .map(|at| self.on_save.remove(at));
        let is_on = !command.is_empty() && had.is_none_or(|had| had.command != command);
        if is_on {
            self.on_save.push(OnSave {
                tab,
                command: command.to_owned(),
                typed_at: None,
            });
        } else if command.is_empty() {
            return None;
        }
        self.sync_strip();
        Some(is_on)
    }

    /// The command of a tab that runs again at every save.
    #[must_use]
    pub fn on_save_in(&self, tab: TerminalTabId) -> Option<&str> {
        self.on_save
            .iter()
            .find(|line| line.tab == tab)
            .map(|line| line.command.as_str())
    }

    /// Something was saved: types those commands again. Gives back how many were typed and how many were not, since they still
    /// run or somebody is writing at their prompt.
    pub fn run_on_save(&mut self) -> (usize, usize) {
        let (mut typed, mut waiting) = (0, 0);
        for line in &mut self.on_save {
            let tab = self.tabs.iter_mut().find(|tab| tab.id == line.tab);
            let Some(pane) = tab.and_then(TerminalTab::active_pane_mut) else {
                continue;
            };
            let finished = pane.emulator().map_or(0, |emulator| emulator.tracker().finished());
            if line.typed_at.is_some_and(|before| finished <= before) {
                continue;
            }
            // Nothing is added to what somebody writes.
            if line_at(pane) == PromptLine::Empty {
                pane.type_text(&format!("{}\r", line.command));
                line.typed_at = Some(finished);
                typed += 1;
            } else {
                waiting += 1;
            }
        }
        (typed, waiting)
    }

    /// The command whose prompt is on `row` of a tab, or else its last one if that failed, with the end of what it wrote, for an
    /// agent to read.
    #[must_use]
    pub fn failure_report(&self, tab: TerminalTabId, row: Option<usize>) -> Option<String> {
        let pane = self.tab(tab)?.active_pane()?;
        let block = match row {
            Some(row) => pane.blocks().into_iter().find(|block| block.prompt_row == row)?,
            None => pane.last_run().filter(|block| block.failed())?,
        };
        let output = pane.output_of(&block);
        let mut cut = output.len().saturating_sub(MOST_REPORT_BYTES);
        while !output.is_char_boundary(cut) {
            cut += 1;
        }
        Some(format!(
            "This command failed:\n\n    {}\n\nIts output ends with:\n\n```\n{}\n```",
            pane.command_of(&block),
            output[cut..].trim_end()
        ))
    }

    /// Where the first error of the last command of a tab is, its line and column counted from 0.
    #[must_use]
    pub fn first_error(&self, tab: TerminalTabId) -> Option<(String, usize, usize)> {
        let tab = self.tab(tab)?;
        let pane = tab.active_pane()?;
        // The reader works on whole lines.
        let output = pane.output_of(&pane.last_run()?) + "\n";
        let folder = tab.active_cwd().or_else(|| self.workspace_root.clone());
        ProblemReader::shipped()
            .feed_str(&output)
            .into_iter()
            .map(|problem| TerminalProblem::from_horizon(problem, folder.as_deref()))
            .find(|problem| !problem.warning)
            .map(|problem| (problem.path, problem.line, problem.column))
    }
}
