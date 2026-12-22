//! What the example puts on screen about the tools, as plain text built from the service's own
//! types: the lifecycle of a server or an adapter, the stack and variables of a stopped program,
//! its output, and why an edit was not made.

use std::collections::VecDeque;

use horizon::tooling::{DebugFrame, DebugVariable};
use horizon::ui::tooling::{ExecutingLine, OutputLine, WorkspaceEditError};

/// Where a server or an adapter is in its life, as the status bar says it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Lifecycle {
    /// Nothing was started, or it was stopped by the user.
    #[default]
    Off,
    /// Started, and has not said it is ready.
    Starting(String),
    Ready(String),
    /// It was never started or went away, and says why.
    Failed(String),
}

impl Lifecycle {
    pub fn label(&self, what: &str) -> String {
        match self {
            Self::Off => format!("{what}: off"),
            Self::Starting(name) => format!("{what}: starting {name}"),
            Self::Ready(name) => format!("{what}: {name}"),
            Self::Failed(why) => format!("{what}: failed ({why})"),
        }
    }

    /// How it is, without its name, for a line that names it already.
    pub fn short(&self) -> String {
        match self {
            Self::Off => "off".to_owned(),
            Self::Starting(_) => "starting".to_owned(),
            Self::Ready(_) => "ready".to_owned(),
            Self::Failed(why) => format!("failed ({why})"),
        }
    }

    /// Whether something is running or on its way.
    pub fn is_running(&self) -> bool {
        matches!(self, Self::Starting(_) | Self::Ready(_))
    }
}

/// The last things that happened, newest last, never more than it was told to keep.
#[derive(Debug, Clone)]
pub struct Log {
    lines: VecDeque<String>,
    most: usize,
}

impl Log {
    pub fn new(most: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            most: most.max(1),
        }
    }

    pub fn push(&mut self, line: impl Into<String>) {
        if self.lines.len() == self.most {
            self.lines.pop_front();
        }
        self.lines.push_back(line.into());
    }

    #[allow(dead_code)] // read by the workflow tests
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    #[allow(dead_code)] // read by the workflow tests
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The newest `visible` lines as one text.
    pub fn text(&self, visible: usize) -> String {
        let skip = self.lines.len().saturating_sub(visible);
        self.lines
            .iter()
            .skip(skip)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The stack of a stopped program, the frame it stopped in first, lines from 1 as people count.
pub fn stack_lines(frames: &[DebugFrame]) -> Vec<String> {
    frames
        .iter()
        .enumerate()
        .map(|(depth, frame)| match &frame.file {
            Some(file) => format!("#{depth} {} {file}:{}", frame.name, frame.line + 1),
            None => format!("#{depth} {}", frame.name),
        })
        .collect()
}

/// The variables of a scope; a `+` marks one with something inside it.
pub fn variable_lines(variables: &[DebugVariable]) -> Vec<String> {
    variables
        .iter()
        .map(|variable| {
            let inside = if variable.reference > 0 { "+ " } else { "  " };
            match &variable.type_name {
                Some(type_name) => format!(
                    "{inside}{} = {} ({type_name})",
                    variable.name, variable.value
                ),
                None => format!("{inside}{} = {}", variable.name, variable.value),
            }
        })
        .collect()
}

/// The newest of what the program wrote, one line each, errors marked.
pub fn output_lines<'a>(
    lines: impl Iterator<Item = &'a OutputLine>,
    visible: usize,
) -> Vec<String> {
    let mut all: Vec<String> = lines
        .flat_map(|line| {
            let mark = if line.category == "stderr" { "! " } else { "" };
            line.text
                .lines()
                .map(|text| format!("{mark}{text}"))
                .collect::<Vec<_>>()
        })
        .collect();
    let skip = all.len().saturating_sub(visible);
    all.drain(..skip);
    all
}

/// Why an edit that changes several files was not made, and what to do about it. Nothing was
/// changed in any file when this is shown.
pub fn edit_failure(what: &str, error: &WorkspaceEditError) -> String {
    match error {
        WorkspaceEditError::Stale { path } => {
            format!("{what} not made: {path} changed since the server offered it, ask again")
        }
        WorkspaceEditError::Closed { paths } => format!(
            "{what} not made: it also changes {} which {} not open, open {} first",
            paths.join(", "),
            if paths.len() == 1 { "is" } else { "are" },
            if paths.len() == 1 { "it" } else { "them" },
        ),
        other => format!("{what} not made: {other}"),
    }
}

/// What the status bar says of the focused file.
pub struct FileStatus<'a> {
    pub path: &'a str,
    /// The version of the editor's text.
    pub text_version: u64,
    /// The server that has the file and the version of the text it was last told, `None` for a
    /// file no server has.
    pub server: Option<ServerView<'a>>,
    /// Requests of that server that are still waiting for an answer.
    pub waiting: usize,
    /// The line (from 0) the program is stopped at, when it is stopped in this file.
    pub executing: Option<u32>,
}

/// The server a file is followed by.
pub struct ServerView<'a> {
    pub name: &'a str,
    /// The version of the text the server was last told, `None` before it was opened in it.
    pub synced: Option<i32>,
}

/// The focused file next to what its server knows of it: when the versions differ, an answer of the
/// server's is for a text that is gone.
pub fn file_status(status: &FileStatus<'_>) -> String {
    let mut parts = vec![format!("text {}", status.text_version)];
    if let Some(server) = &status.server {
        parts.push(match server.synced {
            Some(told) => format!("{} v{told}", server.name),
            None => format!("{} not told yet", server.name),
        });
        if status.waiting > 0 {
            parts.push(format!("{} waiting", status.waiting));
        }
    }
    if let Some(line) = status.executing {
        parts.push(format!("stopped here, line {}", line + 1));
    }
    format!("{} ({})", status.path, parts.join(", "))
}

/// Where the program is stopped, lines from 1 as people count, and whether the file is open here.
pub fn executing_text(at: &ExecutingLine) -> String {
    let line = at.line + 1;
    match at.document {
        Some(_) => format!("stopped at {}:{line}", at.path),
        None => format!("stopped at {}:{line}, which is not open here", at.path),
    }
}
