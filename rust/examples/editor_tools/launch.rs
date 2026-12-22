//! What a language server or a debug adapter is started with, as the user edits it, and the checks
//! made before anything is started.
//!
//! The model is the C# `LanguageServers.Registration` (name, command, arguments, language id,
//! extensions, `{root}` in an argument) and the C# debugger's launch (kind, program, arguments,
//! working directory). A command line is split here, by quoting rules, and the program is started
//! directly with its arguments: no shell is involved, so nothing typed is ever evaluated.

use std::fmt;
use std::path::{Path, PathBuf};

use horizon::tooling::{AttachOptions, ClientOptions, LaunchOptions};

/// The debug adapters' kinds a launch knows.
pub const ADAPTER_KINDS: [&str; 3] = ["coreclr", "debugpy", "lldb-dap"];

/// Why a server or an adapter was not started, said so a person can act on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchError {
    /// The command line has no program in it.
    EmptyCommand,
    /// A quote was opened and never closed.
    UnterminatedQuote(char),
    /// The program is not a file, or is on no folder of the PATH.
    NotFound(String),
    /// The program is a folder.
    NotAFile(String),
    /// The language id or the name is empty.
    Missing(&'static str),
    /// An extension that is not `.something`.
    BadExtension(String),
    /// The debug adapter kind is none of [`ADAPTER_KINDS`].
    UnknownKind(String),
    /// A debugger needs a program to debug.
    NoProgram,
    /// The working folder is not a folder.
    NoFolder(String),
    /// The host cannot start a process (a browser).
    NoProcesses,
    /// The process to attach to is not a number.
    BadProcess(String),
    /// Nothing was connected for it: the host that has a server or an adapter somewhere else (over a
    /// socket or in a worker) gives the editor a link before Start, and none was given.
    NoTransport(String),
    /// The system refused to start it.
    Refused { program: String, why: String },
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyCommand => f.write_str("type the program to start, with its arguments"),
            Self::UnterminatedQuote(quote) => write!(f, "a {quote} quote is never closed"),
            Self::NotFound(program) => write!(
                f,
                "{program} is not a file and is not on the PATH, give its full path"
            ),
            Self::NotAFile(program) => write!(f, "{program} is a folder, not a program"),
            Self::Missing(what) => write!(f, "the {what} is empty"),
            Self::BadExtension(ext) => {
                write!(f, "{ext} is not an extension, write it like .rs")
            }
            Self::UnknownKind(kind) => write!(
                f,
                "{kind} is not an adapter kind, use {}",
                ADAPTER_KINDS.join(", ")
            ),
            Self::NoProgram => f.write_str("the program to debug is empty"),
            Self::NoFolder(folder) => write!(f, "{folder} is not a folder"),
            Self::NoProcesses => f.write_str(
                "this host cannot start programs (a browser): a server or an adapter it has \
                 somewhere else is connected by a link the page gives the editor",
            ),
            Self::BadProcess(text) => write!(f, "{text} is not a process id"),
            Self::NoTransport(what) => write!(
                f,
                "nothing is connected for {what}: this host starts no programs and the page \
                 gave the editor no link to one, so nothing was started or connected"
            ),
            Self::Refused { program, why } => write!(f, "{program} did not start: {why}"),
        }
    }
}

impl std::error::Error for LaunchError {}

/// Whether this host can start programs at all.
pub const fn can_start_processes() -> bool {
    cfg!(not(target_arch = "wasm32"))
}

/// Splits a command line the way a person writes it: spaces separate, a pair of `"` or `'` holds
/// spaces together, and inside `"` a backslash before `"` or `\` is an escape. Anywhere else a
/// backslash is a backslash, so `C:\tools\server.exe` is what it looks like.
pub fn split_command_line(line: &str) -> Result<Vec<String>, LaunchError> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut quote: Option<char> = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(open) => {
                if c == open {
                    quote = None;
                } else if open == '"' && c == '\\' && matches!(chars.peek(), Some('"' | '\\')) {
                    current.extend(chars.next());
                } else {
                    current.push(c);
                }
            }
            None => match c {
                '"' | '\'' => {
                    quote = Some(c);
                    started = true;
                }
                c if c.is_whitespace() => {
                    if started {
                        parts.push(std::mem::take(&mut current));
                        started = false;
                    }
                }
                c => {
                    current.push(c);
                    started = true;
                }
            },
        }
    }
    if let Some(open) = quote {
        return Err(LaunchError::UnterminatedQuote(open));
    }
    if started {
        parts.push(current);
    }
    Ok(parts)
}

/// Writes arguments back as one line that [`split_command_line`] reads as they were.
pub fn join_command_line(parts: &[String]) -> String {
    parts
        .iter()
        .map(|part| {
            if part.is_empty()
                || part
                    .chars()
                    .any(|c| c.is_whitespace() || c == '"' || c == '\'')
            {
                format!("\"{}\"", part.replace('\\', "\\\\").replace('"', "\\\""))
            } else {
                part.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Finds the file a program name stands for: a path as it is, a bare name on the folders of the
/// PATH (with the extensions of PATHEXT on Windows). The file is looked for, not run.
pub fn resolve_program(program: &str, path_variable: Option<&str>) -> Result<PathBuf, LaunchError> {
    if !can_start_processes() {
        return Err(LaunchError::NoProcesses);
    }
    let direct = Path::new(program);
    let has_folder = program.contains('/') || program.contains('\\');
    if has_folder || direct.is_absolute() {
        return check_file(direct, program);
    }
    let extensions: Vec<String> = if cfg!(windows) {
        let list = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned());
        std::iter::once(String::new())
            .chain(list.split(';').filter(|e| !e.is_empty()).map(str::to_owned))
            .collect()
    } else {
        vec![String::new()]
    };
    if let Some(variable) = path_variable {
        for folder in std::env::split_paths(variable) {
            for extension in &extensions {
                let candidate = folder.join(format!("{program}{extension}"));
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
    }
    Err(LaunchError::NotFound(program.to_owned()))
}

fn check_file(path: &Path, shown: &str) -> Result<PathBuf, LaunchError> {
    if path.is_dir() {
        Err(LaunchError::NotAFile(shown.to_owned()))
    } else if path.is_file() {
        Ok(path.to_path_buf())
    } else {
        Err(LaunchError::NotFound(shown.to_owned()))
    }
}

/// `{root}` in an argument is the workspace folder, as in the C# registration.
pub fn substitute_root(argument: &str, root: &str) -> String {
    argument.replace("{root}", root)
}

/// What the user edits for a language server (the C# `Registration`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerLaunch {
    /// What the status bar calls it.
    pub name: String,
    /// The program and its arguments, one line, see [`split_command_line`].
    pub command_line: String,
    pub language_id: String,
    /// The files it lints, `.rs .toml`: separated by spaces or commas.
    pub extensions: String,
    /// The folder it is started in and takes as the workspace.
    pub root: String,
}

/// What a server is started with, once it has passed the checks.
#[derive(Debug, Clone)]
pub struct ServerPlan {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub extensions: Vec<String>,
    pub options: ClientOptions,
}

/// What a server is told and which files it takes, once the checks that need no file system and no
/// program have passed. A server reached over a link needs no more than this.
#[derive(Debug, Clone)]
pub struct ServerSpec {
    pub extensions: Vec<String>,
    pub options: ClientOptions,
}

impl ServerLaunch {
    fn options(&self) -> ClientOptions {
        ClientOptions::new(
            self.name.trim().to_owned(),
            self.language_id.trim().to_owned(),
            self.root.clone(),
        )
    }

    /// The checks that hold however the server is reached: a name, a language id, extensions that
    /// look like `.x`. The command line is not part of it, a link has none.
    pub fn spec(&self) -> Result<ServerSpec, LaunchError> {
        if self.name.trim().is_empty() {
            return Err(LaunchError::Missing("name"));
        }
        if self.language_id.trim().is_empty() {
            return Err(LaunchError::Missing("language id"));
        }
        Ok(ServerSpec {
            extensions: self.extension_list()?,
            options: self.options(),
        })
    }

    pub fn extension_list(&self) -> Result<Vec<String>, LaunchError> {
        self.extensions
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|e| !e.is_empty())
            .map(|e| {
                if e.len() > 1 && e.starts_with('.') && !e.contains(['/', '\\']) {
                    Ok(e.to_ascii_lowercase())
                } else {
                    Err(LaunchError::BadExtension(e.to_owned()))
                }
            })
            .collect()
    }

    /// Checks everything that can be checked without starting it.
    pub fn plan(&self, path_variable: Option<&str>) -> Result<ServerPlan, LaunchError> {
        let words = split_command_line(&self.command_line)?;
        let (program, arguments) = words.split_first().ok_or(LaunchError::EmptyCommand)?;
        if self.name.trim().is_empty() {
            return Err(LaunchError::Missing("name"));
        }
        if self.language_id.trim().is_empty() {
            return Err(LaunchError::Missing("language id"));
        }
        let extensions = self.extension_list()?;
        if !can_start_processes() {
            return Err(LaunchError::NoProcesses);
        }
        if !Path::new(&self.root).is_dir() {
            return Err(LaunchError::NoFolder(self.root.clone()));
        }
        let program = resolve_program(program, path_variable)?;
        let arguments = arguments
            .iter()
            .map(|argument| substitute_root(argument, &self.root))
            .collect();
        let mut options = self.options();
        options.process_id = Some(std::process::id());
        Ok(ServerPlan {
            program,
            arguments,
            extensions,
            options,
        })
    }

    /// The server as the command line gave it, for a form to start from.
    pub fn from_command(
        command: &str,
        arguments: &[String],
        language_id: &str,
        root: &str,
    ) -> Self {
        let mut words = vec![command.to_owned()];
        words.extend(arguments.iter().cloned());
        Self {
            name: Path::new(command)
                .file_stem()
                .map_or_else(|| command.to_owned(), |s| s.to_string_lossy().into_owned()),
            command_line: join_command_line(&words),
            language_id: language_id.to_owned(),
            extensions: String::new(),
            root: root.to_owned(),
        }
    }
}

/// What the user edits for a debug adapter and the program it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterLaunch {
    /// The adapter and its arguments, one line.
    pub command_line: String,
    /// `coreclr`, `debugpy` or `lldb-dap`.
    pub kind: String,
    /// The program to debug.
    pub program: String,
    /// What the program is given, one line.
    pub program_arguments: String,
    pub working_directory: String,
    /// The id of a running process to attach to. Empty launches [`AdapterLaunch::program`].
    pub attach_process: String,
}

/// What the adapter is asked to do once it is connected.
#[derive(Debug, Clone)]
pub enum Session {
    /// Start the program under the debugger.
    Launch(LaunchOptions),
    /// Debug a process that is running.
    Attach(AttachOptions),
}

#[derive(Debug, Clone)]
pub struct AdapterPlan {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub session: Session,
}

impl AdapterLaunch {
    /// What the adapter is asked to do, checked without a file system or a program: the kind, and
    /// either a process to attach to or a program (with its arguments) to launch. An adapter reached
    /// over a link needs no more than this.
    pub fn session(&self) -> Result<Session, LaunchError> {
        if !ADAPTER_KINDS.contains(&self.kind.as_str()) {
            return Err(LaunchError::UnknownKind(self.kind.clone()));
        }
        let attach = self.attach_process.trim();
        if !attach.is_empty() {
            let process_id = attach
                .parse::<u32>()
                .map_err(|_| LaunchError::BadProcess(attach.to_owned()))?;
            let mut options = AttachOptions::new(process_id);
            options.kind = self.kind.clone();
            return Ok(Session::Attach(options));
        }
        if self.program.trim().is_empty() {
            return Err(LaunchError::NoProgram);
        }
        let program_arguments = split_command_line(&self.program_arguments)?;
        let mut launch = LaunchOptions::new(self.program.trim(), self.working_directory.clone());
        launch.kind = self.kind.clone();
        launch.arguments = program_arguments
            .iter()
            .map(|argument| substitute_root(argument, &self.working_directory))
            .collect();
        Ok(Session::Launch(launch))
    }

    pub fn plan(&self, path_variable: Option<&str>) -> Result<AdapterPlan, LaunchError> {
        let words = split_command_line(&self.command_line)?;
        let (adapter, arguments) = words.split_first().ok_or(LaunchError::EmptyCommand)?;
        let session = self.session()?;
        if !can_start_processes() {
            return Err(LaunchError::NoProcesses);
        }
        if matches!(session, Session::Launch(_)) && !Path::new(&self.working_directory).is_dir() {
            return Err(LaunchError::NoFolder(self.working_directory.clone()));
        }
        let adapter = resolve_program(adapter, path_variable)?;
        Ok(AdapterPlan {
            program: adapter,
            arguments: arguments.to_vec(),
            session,
        })
    }
}
