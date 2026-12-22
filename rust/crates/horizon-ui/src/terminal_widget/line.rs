//! The line typed at a shell's prompt, coloured as it is typed. The colours are laid over the cells at paint and
//! never written into the screen, so the shell's own come back the moment the line is run. A command's colour
//! (green there, red not) goes over whatever the shell said, the rest only over cells the shell left plain (PSReadLine
//! colours its line already, and better), and a path that is there is underlined either way.
//!
//! What colours it is a [`TerminalLineColourer`]. [`ShellLineColourer`] is the one for the shells, over
//! `horizon_terminal`'s `ShellLine` and the commands a shell has (its lookup is shared with the pane's
//! [`ShellCompleter`](super::ShellCompleter) by [`TerminalWidget::set_shell`]).

use std::sync::Arc;

use horizon_terminal::intellisense::shell::{CommandLookup, ShellLine};
use horizon_terminal::intellisense::{IntelliSenseHost, SystemHost};

pub use horizon_terminal::intellisense::shell::LineKind;

use super::{ShellCompleter, TerminalPalette, TerminalWidget};
use crate::theme::towards;

/// Colours a line typed at a prompt, a kind for each character.
pub trait TerminalLineColourer {
    /// What each character of `line` is. `folder` is the shell's working directory as far as anybody knows, for the
    /// paths. The answer is as long as the line has characters.
    fn colour(&mut self, line: &str, folder: Option<&str>) -> Vec<LineKind>;

    /// Goes up when the same line would come out coloured differently (the shell said what commands it has).
    fn version(&self) -> u64 {
        0
    }
}

/// The colourer of the shells' lines, PowerShell, bash and cmd. The first word of every command of the line is
/// looked up, green when the shell has it and red when it hasn't, left alone while that isn't known for sure.
pub struct ShellLineColourer {
    line: ShellLine,
}

impl ShellLineColourer {
    /// A colourer for a shell of this machine, `kind` being "powershell", "bash" or "cmd" (anything else is read like
    /// bash), with commands of its own.
    #[must_use]
    pub fn new(kind: &str) -> Self {
        Self::with_lookup(kind, Arc::new(CommandLookup::new(kind)))
    }

    /// A colourer that knows the commands a completer does, so the shell is looked up once.
    #[must_use]
    pub fn with_lookup(kind: &str, lookup: Arc<CommandLookup>) -> Self {
        let host: Arc<dyn IntelliSenseHost + Send + Sync> = Arc::new(SystemHost);
        Self {
            line: ShellLine::new(kind, lookup, host),
        }
    }
}

impl TerminalLineColourer for ShellLineColourer {
    fn colour(&mut self, line: &str, folder: Option<&str>) -> Vec<LineKind> {
        self.line.colour(line, folder)
    }

    fn version(&self) -> u64 {
        self.line.version()
    }
}

/// What the colour of a typed line was worked out from, so it is worked out again only when that changed.
type Signature = (String, usize, usize, u64, Option<String>);

/// The coloured line of a pane.
#[derive(Default)]
pub(super) struct LineColour {
    pub colourer: Option<Box<dyn TerminalLineColourer>>,
    /// What each cell of the typed line is, from where the line starts.
    pub kinds: Vec<LineKind>,
    pub signature: Option<Signature>,
}

impl LineColour {
    pub fn clear(&mut self) {
        self.kinds.clear();
        self.signature = None;
    }
}

impl TerminalWidget {
    /// Colours the line typed at the prompt with `colourer`, or stops colouring it (`None`).
    pub fn set_line_colourer(&mut self, colourer: Option<Box<dyn TerminalLineColourer>>) {
        self.overlays.line_colour.colourer = colourer;
        self.overlays.line_colour.clear();
        self.overlays.dirty = true;
    }

    /// Whether the typed line is being coloured.
    #[must_use]
    pub fn colours_line(&self) -> bool {
        self.overlays.line_colour.colourer.is_some()
    }

    /// Makes the pane a shell's: the line typed at its prompt coloured and the words completed, from one lookup of the
    /// shell's commands. `kind` is "powershell", "bash" or "cmd" (anything else is read like bash). `tools` turns on
    /// the words after a tool, which are read by running the tool's help, so it is off for a shell whose tools aren't
    /// this machine's (a WSL one). `tools_only` leaves the commands and files to the shell, as PowerShell does.
    /// `colour` and `complete` turn each part on.
    pub fn set_shell(
        &mut self,
        kind: &str,
        colour: bool,
        complete: bool,
        tools: bool,
        tools_only: bool,
    ) {
        let completer = ShellCompleter::new(kind, tools, tools_only);
        let colourer = colour.then(|| {
            Box::new(ShellLineColourer::with_lookup(kind, completer.lookup()))
                as Box<dyn TerminalLineColourer>
        });
        self.set_line_colourer(colourer);
        self.set_completer(
            complete.then(|| Box::new(completer) as Box<dyn super::TerminalCompleter>),
        );
    }

    /// The colour of the typed line, worked out again when the line, where it is or what the colourer knows changed.
    pub(super) fn update_line_colour(&mut self) {
        let folder = self.source.working_directory();
        let Some(line) = self.overlays.line.as_ref() else {
            self.overlays.line_colour.clear();
            return;
        };
        let Some(colourer) = self.overlays.line_colour.colourer.as_mut() else {
            return;
        };
        let signature = (
            line.text.clone(),
            line.row,
            line.column,
            colourer.version(),
            folder.clone(),
        );
        if self.overlays.line_colour.signature.as_ref() == Some(&signature) {
            return;
        }
        let by_character = colourer.colour(&line.text, folder.as_deref());

        // A cell a wide character goes on into has the kind of the character
        let mut kinds = Vec::with_capacity(line.len);
        let mut next = by_character.iter().copied();
        let mut last = LineKind::None;
        for cell in 0..line.len {
            if line.continuations.binary_search(&cell).is_ok() {
                kinds.push(last);
            } else {
                last = next.next().unwrap_or(LineKind::None);
                kinds.push(last);
            }
        }
        self.overlays.line_colour.kinds = kinds;
        self.overlays.line_colour.signature = Some(signature);
        self.overlays.dirty = true;
    }

    /// What the typed line makes of a cell, for a cell of the whole at `row` and `column`.
    pub(super) fn line_kind_at(&self, row: usize, column: usize) -> LineKind {
        let Some(line) = &self.overlays.line else {
            return LineKind::None;
        };
        let kinds = &self.overlays.line_colour.kinds;
        if kinds.is_empty() || row < line.row || column >= line.stride {
            return LineKind::None;
        }
        let at = (row - line.row) * line.stride + column;
        at.checked_sub(line.column)
            .and_then(|at| kinds.get(at))
            .copied()
            .unwrap_or(LineKind::None)
    }

    /// The ink a kind of the line gives a cell, `ink` being what the shell said (the kinds only go over a plain cell).
    pub(super) fn line_ink(
        kind: LineKind,
        plain: bool,
        ink: horizon_core::Color,
        palette: &TerminalPalette,
    ) -> horizon_core::Color {
        match kind {
            LineKind::Command | LineKind::Keyword => palette.ansi[2],
            LineKind::MissingCommand => palette.ansi[1],
            _ if !plain => ink,
            LineKind::Flag => palette.ansi[6],
            LineKind::String => palette.ansi[3],
            LineKind::OpenString => towards(palette.ansi[3], palette.background, 0.45),
            LineKind::Variable | LineKind::Operator => palette.ansi[5],
            LineKind::Number | LineKind::Folder => palette.ansi[4],
            LineKind::Comment => towards(palette.foreground, palette.background, 0.45),
            _ => ink,
        }
    }
}
