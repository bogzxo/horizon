//! The line typed at a shell's prompt and what surrounds it: the colour of every character, the
//! commands a shell has, the shell integration a profile is started with (its prompt marks and its
//! folder) and the blocks those marks make, with the output worked out for a shell that never says
//! where it starts. The C# `TerminalLine`, `TerminalCommandLookup`, `TerminalIntegration` and the
//! block half of `TerminalScreen`.
//!
//! Nothing here is a parser of its own for the shells' lines: the lexer is
//! [`ShellLine`](crate::intellisense::shell::ShellLine) and the lookup
//! [`CommandLookup`](crate::intellisense::shell::CommandLookup), which the pane's completer shares, and they are
//! re-exported so one `use` is all a consumer needs. What this adds is what they had no home for:
//!
//! * [`kind_letter`] and [`kinds_text`], one letter a [`LineKind`], for a test or a log to read a coloured line;
//! * [`shell_kind_of`], [`integration_environment`], [`cmd_prompt`] and [`commands_file`], what a profile's process
//!   is started with so that its shell says its marks and its folder, and the name of the file it lists its commands in;
//! * [`BlockTracker`], [`command_of`] and [`output_of`], the [`CommandBlock`]s of a screen out of the marks its
//!   emulator said (`ScreenEvent::Mark`), the command typed in one and what it wrote.
//!
//! The line's file checks go through [`IntelliSenseHost`], so the caller decides what is there (a pure fixture in
//! a test, `SystemHost` in a pane); this module reads no file, starts no process and scans no folder. It builds
//! for the browser as it is.

mod blocks;
mod integration;

pub use blocks::{BlockTracker, MOST_MARKS, QUIET_MS, RowMark, command_of, last_output, last_used_row, output_of};
pub use integration::{
    IntegrationInputs, SCRIPTS, Scripts, ShellKind, cmd_prompt, commands_file, integration_environment,
    launch_command, missing_marks_reason, msys_path, shell_kind_of, wsl_path,
};

pub use crate::intellisense::IntelliSenseHost;
pub use crate::intellisense::shell::{CommandLookup, LineKind, ShellCompletion, ShellLine};
pub use crate::smart_blocks::CommandBlock;

/// The letter the C# tests write a [`LineKind`] as, `c` a command, `m` a missing one, `k` a keyword, `f` a flag,
/// `s` a string, `o` an open one, `v` a variable, `n` a number, `p` an operator, `#` a comment, `u` a file that is
/// there, `d` a folder that is, and `.` for what has no colour.
#[must_use]
pub fn kind_letter(kind: LineKind) -> char {
    match kind {
        LineKind::Command => 'c',
        LineKind::MissingCommand => 'm',
        LineKind::Keyword => 'k',
        LineKind::Flag => 'f',
        LineKind::String => 's',
        LineKind::OpenString => 'o',
        LineKind::Variable => 'v',
        LineKind::Number => 'n',
        LineKind::Operator => 'p',
        LineKind::Comment => '#',
        LineKind::Path => 'u',
        LineKind::Folder => 'd',
        _ => '.',
    }
}

/// A line's kinds as [`kind_letter`] writes them, a letter a character.
#[must_use]
pub fn kinds_text(kinds: &[LineKind]) -> String {
    kinds.iter().copied().map(kind_letter).collect()
}
