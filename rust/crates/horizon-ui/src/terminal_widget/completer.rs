//! The completer a shell pane gets: [`ShellCompleter`] puts `horizon_terminal`'s shell completion
//! (curated tool specs, installed commands, environment variables, files, and the words a tool's
//! own help and git say) behind the pane's [`TerminalCompleter`].

use std::sync::Arc;

use horizon_terminal::intellisense::help::{ToolCompleter, tool_runner};
use horizon_terminal::intellisense::shell::{CommandLookup, ShellCompletion, ShellLine};
use horizon_terminal::intellisense::{IntelliSenseHost, SuggestionKind as Kind, SystemHost};

use super::{SuggestionKind, TerminalCompleter, TerminalCompletion};

fn kind_of(kind: Kind) -> SuggestionKind {
    match kind {
        Kind::Command => SuggestionKind::Command,
        Kind::Subcommand => SuggestionKind::Subcommand,
        Kind::Flag => SuggestionKind::Flag,
        Kind::Path => SuggestionKind::Path,
        Kind::Directory => SuggestionKind::Directory,
        Kind::EnvironmentVariable => SuggestionKind::EnvironmentVariable,
        Kind::History => SuggestionKind::History,
        Kind::Value => SuggestionKind::Value,
    }
}

/// Completes the word at the end of the line typed at a shell's prompt.
pub struct ShellCompleter {
    inner: ShellCompletion,
    lookup: Arc<CommandLookup>,
}

impl ShellCompleter {
    /// A completer for a shell of this machine: `kind` is "powershell", "bash" or "cmd" (anything
    /// else is read like bash). `tools` are the programs whose words are completed, which are run to
    /// read their help, so there are none for a shell whose programs aren't this machine's, a WSL one.
    /// `tools_only` leaves the commands and files to the shell itself, as PowerShell does.
    #[must_use]
    pub fn new(kind: &str, tools: &[String], tools_only: bool) -> Self {
        let host: Arc<dyn IntelliSenseHost + Send + Sync> = Arc::new(SystemHost);
        let lookup = Arc::new(CommandLookup::new(kind));
        let line = ShellLine::new(kind, Arc::clone(&lookup), Arc::clone(&host));
        let tools = (!tools.is_empty())
            .then(|| Arc::new(ToolCompleter::with_tools(tool_runner(), tools.iter().cloned())));
        Self {
            inner: ShellCompletion::new(line, host, tools, tools_only),
            lookup,
        }
    }

    /// The commands the shell wrote down itself as it started (one a line), for the lookup that
    /// colours and completes the first word.
    pub fn set_commands(&self, text: &str) {
        self.lookup.set_written(text);
    }

    /// The commands the shell has, shared with whatever colours its line.
    #[must_use]
    pub fn lookup(&self) -> Arc<CommandLookup> {
        Arc::clone(&self.lookup)
    }

    /// The shell's line, for colouring what is typed.
    #[must_use]
    pub fn line(&self) -> &ShellLine {
        self.inner.line()
    }
}

impl TerminalCompleter for ShellCompleter {
    fn complete(&mut self, line: &str, folder: Option<&str>) -> (Vec<TerminalCompletion>, usize) {
        let (found, start) = self.inner.complete(line, folder);
        let items = found
            .into_iter()
            .map(|c| TerminalCompletion {
                text: c.text,
                folder: c.folder,
                command: c.command,
                note: c.note,
                kind: Some(kind_of(c.kind)),
            })
            .collect();
        (items, start)
    }

    fn version(&self) -> u64 {
        self.inner.version()
    }
}
