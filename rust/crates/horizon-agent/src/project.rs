//! What the tools need of whoever has the project open.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use horizon_tooling::{LanguageServer, PositionEncodingKind, WorkspaceEdit};

use serde_json::Value;

use crate::{Cancel, Folders};

/// How bad a problem is, the worst first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Error,
    Warning,
    Hint,
}

impl Level {
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Hint => "hint",
        }
    }
}

/// Something wrong in a file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Problem {
    pub path: PathBuf,
    /// From 1, 0 for the whole file.
    pub line: u32,
    /// From 1.
    pub column: u32,
    pub level: Level,
    pub message: String,
    /// The tool that says so.
    pub source: String,
}

/// Why no language server answers for a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoServer {
    /// Nobody has one for this kind of file.
    NotKnown,
    /// It isn't installed. How it is, if that is known.
    Missing { name: String, install: Option<String> },
    /// The reason in a sentence: switched off, no project file, the folder isn't trusted, it stopped.
    Off(String),
}

impl std::fmt::Display for NoServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotKnown => write!(f, "There is no language server for this kind of file, use search and read_file."),
            Self::Missing { name, install: Some(install) } => {
                write!(f, "{name} isn't installed, so there is no code sense for this file. The person can install it in Hex, or with \"{install}\".")
            }
            Self::Missing { name, install: None } => write!(f, "{name} isn't installed, so there is no code sense for this file."),
            Self::Off(why) => write!(f, "{why}"),
        }
    }
}

/// A language server with a file open in it.
#[derive(Clone)]
pub struct Served {
    pub server: Arc<LanguageServer>,
    /// The path by which the server knows the file.
    pub path: String,
}

/// A file with another text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewText {
    pub path: PathBuf,
    /// The text the change was made from. If the file has another one by now, nothing is changed. None for a new file.
    pub before: Option<String>,
    /// With `\n` line endings.
    pub text: String,
}

/// A change of files. It is made as a whole or not at all, and is one step to undo.
#[derive(Debug, Clone)]
pub enum Change {
    Texts(Vec<NewText>),
    /// What a language server wants changed, and how it counts columns.
    Server { edit: Box<WorkspaceEdit>, encoding: PositionEncodingKind },
    /// A file or folder gets another name or place, and what names it follows.
    Move { from: PathBuf, to: PathBuf },
    /// A file with text goes away, if it still has this one.
    Delete { path: PathBuf, before: String },
}

/// What came of a change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changed {
    pub files: Vec<PathBuf>,
    /// These also hold text that the person hasn't saved, so the change is only in the editor.
    pub not_saved: Vec<PathBuf>,
    /// These were formatted, so their text isn't quite what the agent wrote.
    pub formatted: Vec<PathBuf>,
}

/// Whoever has the project open. The tools ask from threads of their own and wait for the answer.
pub trait Project: Send + Sync {
    fn folders(&self) -> Folders;

    /// The text of a file as it is in the editor, or on the disk, with `\n` line endings.
    fn text(&self, path: &Path) -> Result<String, String>;

    /// The agent was given the text of a file, so it knows what stands there now.
    fn has_seen(&self, _path: &Path) {}

    /// What others who work here at the same time have changed in a file since the agent has seen it. It is said once.
    fn meanwhile(&self, _path: &Path) -> Option<String> {
        None
    }

    /// Files with text that isn't saved.
    fn unsaved(&self) -> Vec<PathBuf>;

    /// The language server of a file, with the file open in it. It is started if it has to be.
    fn server(&self, path: &Path) -> Result<Served, NoServer>;

    /// The language servers that run.
    fn servers(&self) -> Vec<Arc<LanguageServer>>;

    /// What the server of a file is still at work on, such as `Indexing 45%`. It knows only a part until that is done.
    fn busy(&self, path: &Path) -> Option<String>;

    /// The problems known now, of one file or of all.
    fn problems(&self, path: Option<&Path>) -> Vec<Problem>;

    /// Whether the problems of a file are those of its present text.
    fn is_checked(&self, path: &Path) -> bool;

    fn change(&self, change: Change) -> Result<Changed, String>;

    /// Runs a command of a language server, and makes the change that the server then asks for.
    fn run_command(&self, served: &Served, command: &Value, cancel: &Cancel) -> Result<Changed, String>;
}
