//! What a shell has and what its prompt line can go on with: whether a command exists (for the
//! colour of the first word), the colour of every character of a typed line, and the completion of
//! the word being typed: commands, files, environment variables and the words after a tool. The C#
//! `TerminalCommandLookup`, `TerminalShellLine` and `TerminalShellCompletion`.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use super::help::ToolCompleter;
use super::{
    IntelliSenseContext, IntelliSenseHost, SuggestionKind, ToolCompletion,
    complete as engine_complete, describe_command, is_rooted, spawn_worker, tool_name,
};

/// Most completions a list holds.
pub const MOST: usize = 32;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The names a lookup compares as the file system does: case blind on Windows.
fn key(name: &str) -> String {
    if cfg!(windows) {
        name.to_lowercase()
    } else {
        name.to_string()
    }
}

/* ------------------------------------------------------------------------------------------------
 * Command lookup
 * ---------------------------------------------------------------------------------------------- */

const CMD_WORDS: &[&str] = &[
    "assoc", "break", "call", "cd", "chdir", "cls", "color", "copy", "date", "del", "dir", "echo",
    "endlocal", "erase", "exit", "for", "ftype", "goto", "if", "md", "mkdir", "mklink", "move",
    "path", "pause", "popd", "prompt", "pushd", "rd", "rem", "ren", "rename", "rmdir", "set",
    "setlocal", "shift", "start", "time", "title", "type", "ver", "verify", "vol",
];

const BASH_WORDS: &[&str] = &[
    "alias",
    "bg",
    "bind",
    "break",
    "builtin",
    "caller",
    "cd",
    "command",
    "compgen",
    "complete",
    "continue",
    "declare",
    "dirs",
    "disown",
    "echo",
    "enable",
    "eval",
    "exec",
    "exit",
    "export",
    "false",
    "fc",
    "fg",
    "getopts",
    "hash",
    "help",
    "history",
    "jobs",
    "kill",
    "let",
    "local",
    "logout",
    "mapfile",
    "popd",
    "printf",
    "pushd",
    "pwd",
    "read",
    "readarray",
    "readonly",
    "return",
    "set",
    "shift",
    "shopt",
    "source",
    ".",
    "suspend",
    "test",
    "[",
    "[[",
    "times",
    "trap",
    "true",
    "type",
    "typeset",
    "ulimit",
    "umask",
    "unalias",
    "unset",
    "wait",
    "case",
    "esac",
    "fi",
    "done",
    "for",
    "function",
    "select",
    "in",
];

// PowerShell's own aliases and words, there whatever the profile did, so they are green before Get-Command answers
const POWERSHELL_WORDS: &[&str] = &[
    "cd",
    "chdir",
    "ls",
    "dir",
    "gci",
    "cat",
    "gc",
    "type",
    "echo",
    "write",
    "cls",
    "clear",
    "cp",
    "copy",
    "cpi",
    "mv",
    "move",
    "mi",
    "rm",
    "del",
    "erase",
    "ri",
    "rd",
    "rmdir",
    "mkdir",
    "md",
    "ni",
    "pwd",
    "gl",
    "sl",
    "pushd",
    "popd",
    "ii",
    "iwr",
    "irm",
    "curl",
    "wget",
    "sort",
    "where",
    "?",
    "select",
    "foreach",
    "%",
    "measure",
    "man",
    "help",
    "history",
    "h",
    "r",
    "kill",
    "ps",
    "gps",
    "sleep",
    "start",
    "saps",
    "tee",
    "fl",
    "ft",
    "gm",
    "gal",
    "set",
    "sv",
    "gv",
    "exit",
    "return",
    "function",
    "filter",
    "param",
    "try",
    "catch",
    "finally",
    "throw",
    "break",
    "continue",
    "switch",
    "for",
    "while",
    "do",
    "if",
    "elseif",
    "else",
    "trap",
    "begin",
    "process",
    "end",
    "class",
    "enum",
    "using",
    "ipmo",
    "iex",
    "icm",
    "rvpa",
    "gi",
    "gp",
    "sp",
    "rni",
    "ren",
    "diff",
    "compare",
    "group",
    "Get-ChildItem",
    "Get-Content",
    "Set-Location",
    "Get-Location",
    "Write-Output",
    "Write-Host",
    "Get-Command",
    "Get-Help",
    "Get-Process",
    "Stop-Process",
    "Start-Process",
    "Remove-Item",
    "Copy-Item",
    "Move-Item",
    "New-Item",
    "Select-Object",
    "Where-Object",
    "ForEach-Object",
    "Sort-Object",
    "Measure-Object",
    "Invoke-WebRequest",
    "Invoke-RestMethod",
    "Import-Module",
    "Get-Item",
    "Set-Content",
    "Add-Content",
    "Out-File",
    "Clear-Host",
    "Test-Path",
    "Join-Path",
    "Split-Path",
    "Resolve-Path",
    "Get-Date",
    "Start-Sleep",
    "Format-List",
    "Format-Table",
];

// The words after which the next word is a command again
const BASH_KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "do", "while", "until", "sudo", "time", "exec", "nohup",
    "command", "builtin", "!", "xargs", "env", "watch",
];
const CMD_KEYWORDS: &[&str] = &["call", "start"];

#[derive(Default)]
struct PathState {
    commands: Option<Arc<HashSet<String>>>,
    scanned: Option<String>,
    started: bool,
    stale: bool,
}

fn path_state() -> &'static Mutex<PathState> {
    static STATE: OnceLock<Mutex<PathState>> = OnceLock::new();
    STATE.get_or_init(Mutex::default)
}

static PATH_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Marks the cached PATH command list stale so the next lookup scans PATH again.
pub fn mark_path_stale() {
    lock(path_state()).stale = true;
}

fn executable_extensions() -> Vec<String> {
    if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
            .split(';')
            .filter(|e| !e.is_empty())
            .map(str::to_lowercase)
            .collect()
    } else {
        Vec::new()
    }
}

/// Scans the PATH's programs on a worker, for every terminal there is, and again when a terminal
/// finds the PATH changed. Nothing happens where there is no worker to scan on.
pub fn scan_path() {
    let path = std::env::var("PATH").unwrap_or_default();
    {
        let mut state = lock(path_state());
        if state.scanned.as_deref() == Some(path.as_str()) || state.started {
            return;
        }
        state.started = true;
    }
    let scanned = path.clone();
    let started = spawn_worker(Box::new(move || {
        let extensions = executable_extensions();
        let mut found: HashSet<String> = HashSet::new();
        for folder in std::env::split_paths(&path) {
            let Ok(entries) = std::fs::read_dir(&folder) else {
                continue;
            };
            for entry in entries.filter_map(Result::ok) {
                if !entry.file_type().is_ok_and(|t| !t.is_dir()) {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if cfg!(windows) {
                    let lower = name.to_lowercase();
                    if !extensions.iter().any(|e| lower.ends_with(e.as_str())) {
                        continue;
                    }
                    if let Some(dot) = name.rfind('.').filter(|&d| d > 0) {
                        found.insert(key(&name[..dot]));
                    }
                    found.insert(key(&name));
                } else {
                    found.insert(name);
                }
            }
        }
        let mut state = lock(path_state());
        state.commands = Some(Arc::new(found));
        state.scanned = Some(scanned);
        state.started = false;
        PATH_GENERATION.fetch_add(1, Ordering::AcqRel);
    }));
    if !started {
        lock(path_state()).started = false;
    }
}

/// Whether a shell has a command, for the colour of the first word of a line. Three places it can
/// be: the shell's own words (cd, echo, set); the programs of the PATH, scanned once on a worker
/// and kept for every terminal; and what the shell wrote itself as it started (every alias,
/// function and cmdlet of a PowerShell, everything `compgen -c` knows in a bash), given with
/// [`CommandLookup::set_written`]. A shell this can't be sure about gets no answer rather than a
/// red word that's wrong.
pub struct CommandLookup {
    kind: String,
    words: HashSet<String>,
    keywords: HashSet<String>,
    given: Option<(HashSet<String>, bool)>,
    written: Mutex<Option<Arc<HashSet<String>>>>,
    generation: AtomicU64,
}

impl CommandLookup {
    /// A lookup for "cmd", "powershell", "bash", or what else a profile is.
    #[must_use]
    pub fn new(kind: &str) -> Self {
        let set = |words: &[&str]| words.iter().map(|w| key(w)).collect::<HashSet<_>>();
        let (words, keywords) = match kind {
            "cmd" => (set(CMD_WORDS), set(CMD_KEYWORDS)),
            "powershell" => (set(POWERSHELL_WORDS), HashSet::new()),
            "bash" => (set(BASH_WORDS), set(BASH_KEYWORDS)),
            // zsh, fish and what else a profile is have no words of their own listed, and read their lines like
            // bash: sudo and if are followed by a command in all of them
            _ => (HashSet::new(), set(BASH_KEYWORDS)),
        };
        Self {
            kind: kind.to_string(),
            words,
            keywords,
            given: None,
            written: Mutex::new(None),
            generation: AtomicU64::new(0),
        }
    }

    /// A lookup told what there is, sure or not about what isn't in it.
    #[must_use]
    pub fn with_known(kind: &str, known: impl IntoIterator<Item = String>, sure: bool) -> Self {
        let mut lookup = Self::new(kind);
        lookup.given = Some((known.into_iter().map(|k| key(&k)).collect(), sure));
        lookup
    }

    #[must_use]
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// Goes up whenever it has learned something, the PATH scanned or the shell's list read, so a
    /// line is looked up again.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire) + PATH_GENERATION.load(Ordering::Acquire)
    }

    /// What the shell said it has, one command a line, as the shell's integration writes it.
    pub fn set_written(&self, text: &str) {
        // PowerShell of Windows begins the file with a byte order mark.
        let names: HashSet<String> = text
            .trim_start_matches('\u{feff}')
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(key)
            .collect();
        *lock(&self.written) = Some(Arc::new(names));
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    fn uses_path(&self) -> bool {
        self.kind == "cmd" || self.kind == "powershell"
    }

    fn path_commands(&self) -> Option<Arc<HashSet<String>>> {
        if !self.uses_path() {
            return None;
        }
        let rescan = {
            let mut state = lock(path_state());
            let rescan = state.commands.is_none() || state.stale;
            state.stale = false;
            rescan
        };
        if rescan {
            scan_path();
        }
        lock(path_state()).commands.clone()
    }

    /// Whether the shell has the command, `None` while that can't be known.
    #[must_use]
    pub fn knows(&self, word: &str) -> Option<bool> {
        if word.is_empty() {
            return None;
        }
        let name = key(word);
        if self.words.contains(&name) {
            return Some(true);
        }
        if let Some((known, sure)) = &self.given {
            return if known.contains(&name) {
                Some(true)
            } else if *sure {
                Some(false)
            } else {
                None
            };
        }
        let written = lock(&self.written).clone();
        if written.as_ref().is_some_and(|w| w.contains(&name)) {
            return Some(true);
        }
        let path = self.path_commands();
        if path.as_ref().is_some_and(|p| p.contains(&name)) {
            return Some(true);
        }
        // Sure once everything it could be in has been read
        match self.kind.as_str() {
            "cmd" => path.map(|_| false),
            "powershell" => (path.is_some() && written.is_some()).then_some(false),
            _ => written.map(|_| false),
        }
    }

    /// Whether a word is one after which comes a command (sudo, if, do).
    #[must_use]
    pub fn is_keyword(&self, word: &str) -> bool {
        self.keywords.contains(&key(word))
    }

    /// The commands it knows that start with what is typed, the shell's own words first.
    #[must_use]
    pub fn starting_with(&self, start: &str) -> Vec<String> {
        let path = if self.given.is_none() {
            self.path_commands()
        } else {
            None
        };
        let written = lock(&self.written).clone();
        let lower = start.to_lowercase();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let mut take = |name: &String| {
            if name.to_lowercase().starts_with(&lower) && seen.insert(key(name)) {
                out.push(name.clone());
            }
        };
        // The shell's own words keep their case, the sets that are case blind are lowered already
        let mut own: Vec<&String> = self.words.iter().collect();
        own.sort();
        own.into_iter().for_each(&mut take);
        if let Some((known, _)) = &self.given {
            let mut known: Vec<&String> = known.iter().collect();
            known.sort();
            known.into_iter().for_each(&mut take);
        }
        for set in [written, path].into_iter().flatten() {
            let mut names: Vec<&String> = set.iter().collect();
            names.sort();
            names.into_iter().for_each(&mut take);
        }
        out
    }
}

/* ------------------------------------------------------------------------------------------------
 * Words
 * ---------------------------------------------------------------------------------------------- */

/// Splits the command the word is in into its words, back to the last operator, quotes kept
/// together and taken off. A word in quotes isn't a subcommand anyway. `end` is a character index.
#[must_use]
pub fn command_words(typed: &str, end: usize) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = '\0';
    for c in typed.chars().take(end) {
        if quote != '\0' {
            if c == quote {
                quote = '\0';
            } else {
                word.push(c);
            }
        } else if c == '"' || c == '\'' {
            quote = c;
        } else if matches!(c, '|' | '&' | ';' | '(') {
            // Operators start a new command only outside quoted arguments
            words.clear();
            word.clear();
        } else if c.is_whitespace() {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
        } else {
            word.push(c);
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// A word with the shell's escapes taken out of it (`\ ` in bash, a backtick in PowerShell).
#[must_use]
pub fn unescape_shell_path(raw: &str, kind: &str) -> String {
    let escape = match kind {
        "powershell" => '`',
        "cmd" => '\0',
        _ => '\\',
    };
    if escape == '\0' || !raw.contains(escape) {
        return raw.to_string();
    }
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == escape
            && i + 1 < chars.len()
            && matches!(chars[i + 1], ' ' | '(' | ')' | '&' | ';' | '$' | '\'' | '"')
        {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/* ------------------------------------------------------------------------------------------------
 * Colouring a line
 * ---------------------------------------------------------------------------------------------- */

/// What a character of the line typed at a prompt is, for its colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineKind {
    #[default]
    None,
    /// The first word of a command and the shell knows it.
    Command,
    /// The first word of a command and the shell doesn't know it.
    MissingCommand,
    /// A shell's own word that takes a command after it (if, sudo, do).
    Keyword,
    Flag,
    String,
    /// A string that hasn't been closed yet.
    OpenString,
    Variable,
    Number,
    Operator,
    Comment,
    /// A word that is a file that is there.
    Path,
    /// A word that is a folder that is there.
    Folder,
}

/// The shells' line, read with a small lexer of its own (the shells' grammars have far more in
/// them than a line at a prompt needs).
pub struct ShellLine {
    kind: String,
    lookup: Arc<CommandLookup>,
    host: Arc<dyn IntelliSenseHost + Send + Sync>,
    cmd: bool,
    powershell: bool,
}

impl ShellLine {
    #[must_use]
    pub fn new(
        kind: &str,
        lookup: Arc<CommandLookup>,
        host: Arc<dyn IntelliSenseHost + Send + Sync>,
    ) -> Self {
        Self {
            kind: kind.to_string(),
            lookup,
            host,
            cmd: kind == "cmd",
            powershell: kind == "powershell",
        }
    }

    #[must_use]
    pub fn kind(&self) -> &str {
        &self.kind
    }

    #[must_use]
    pub fn lookup(&self) -> &CommandLookup {
        &self.lookup
    }

    /// Goes up when the same line would come out coloured differently.
    #[must_use]
    pub fn version(&self) -> u64 {
        self.lookup.generation()
    }

    fn is_operator(&self, c: char) -> bool {
        match c {
            '|' | ';' | '<' | '>' | '&' => true,
            '(' | ')' => !self.cmd,
            '{' | '}' => self.powershell,
            _ => false,
        }
    }

    /// What every character of `line` is, a kind a character.
    #[must_use]
    pub fn colour(&self, line: &str, folder: Option<&str>) -> Vec<LineKind> {
        let chars: Vec<char> = line.chars().collect();
        let mut kinds = vec![LineKind::None; chars.len()];
        let fill = |kinds: &mut [LineKind], from: usize, to: usize, kind: LineKind| {
            kinds[from..to].fill(kind)
        };
        let (mut command, mut redirect) = (true, false);
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c.is_whitespace() {
                i += 1;
                continue;
            }
            // A comment runs to the end, # where a word starts
            if c == '#' && !self.cmd {
                fill(&mut kinds, i, chars.len(), LineKind::Comment);
                break;
            }
            if self.is_operator(c) {
                let start = i;
                while i < chars.len() && self.is_operator(chars[i]) {
                    i += 1;
                }
                fill(&mut kinds, start, i, LineKind::Operator);
                redirect = chars[start..i].iter().any(|&o| o == '>' || o == '<');
                // a pipe, a ; or a && starts another command, a redirection is followed by a file
                if !redirect {
                    command = true;
                }
                continue;
            }
            if c == '"' || (c == '\'' && !self.cmd) {
                let start = i;
                i += 1;
                while i < chars.len() && chars[i] != c {
                    // a backtick in PowerShell and a backslash in bash's double quotes keep the next one in
                    let escaped = (self.powershell && chars[i] == '`')
                        || (!self.powershell && !self.cmd && c == '"' && chars[i] == '\\');
                    if escaped && i + 1 < chars.len() {
                        i += 1;
                    }
                    i += 1;
                }
                let closed = i < chars.len();
                if closed {
                    i += 1;
                }
                let end = i.min(chars.len());
                fill(
                    &mut kinds,
                    start,
                    end,
                    if closed {
                        LineKind::String
                    } else {
                        LineKind::OpenString
                    },
                );
                command = false;
                redirect = false;
                continue;
            }
            if c == '$' && !self.cmd {
                let start = i;
                i += 1;
                if chars.get(i) == Some(&'{') {
                    while i < chars.len() && chars[i] != '}' {
                        i += 1;
                    }
                    if i < chars.len() {
                        i += 1;
                    }
                } else {
                    while i < chars.len()
                        && (chars[i].is_alphanumeric() || matches!(chars[i], '_' | ':' | '?'))
                    {
                        i += 1;
                    }
                }
                fill(&mut kinds, start, i, LineKind::Variable);
                command = false;
                continue;
            }

            // A word, to the next space or operator
            let from = i;
            while i < chars.len()
                && !chars[i].is_whitespace()
                && !self.is_operator(chars[i])
                && !(chars[i] == '"' && i > from && self.cmd)
            {
                i += 1;
            }
            let word: String = chars[from..i].iter().collect();

            if self.cmd && command && word.eq_ignore_ascii_case("rem") {
                fill(&mut kinds, from, chars.len(), LineKind::Comment);
                break;
            }
            if self.cmd && word.chars().count() > 2 && word.starts_with('%') && word.ends_with('%')
            {
                fill(&mut kinds, from, i, LineKind::Variable);
                command = false;
                continue;
            }

            if command && !redirect {
                // bash's NAME=value before a command is a variable and the command is still to come
                if !self.cmd && !self.powershell {
                    if let Some(eq) = word.find('=').filter(|&e| e > 0 && is_name(&word[..e])) {
                        let _ = eq;
                        fill(&mut kinds, from, i, LineKind::Variable);
                        continue;
                    }
                }
                if self.lookup.is_keyword(&word) {
                    fill(&mut kinds, from, i, LineKind::Keyword);
                    continue;
                }
                let kind = self.command_kind(&word, folder);
                fill(&mut kinds, from, i, kind);
                command = false;
                continue;
            }

            redirect = false;
            if self.is_flag(&word) {
                fill(&mut kinds, from, i, LineKind::Flag);
            } else if is_number(&word) {
                fill(&mut kinds, from, i, LineKind::Number);
            } else {
                let path = self.path_kind(&word, folder);
                if path != LineKind::None {
                    fill(&mut kinds, from, i, path);
                }
            }
        }
        kinds
    }

    fn command_kind(&self, word: &str, folder: Option<&str>) -> LineKind {
        // A path to a program is there or it isn't
        if word.contains(['/', '\\']) {
            let Some(full) = self.resolve(word, folder) else {
                return LineKind::None;
            };
            let there = self.host.is_file(&full)
                || (self.cmd && self.host.is_file(&format!("{full}.exe")))
                || (self.powershell && self.host.is_file(&format!("{full}.ps1")));
            return if there {
                LineKind::Command
            } else {
                LineKind::MissingCommand
            };
        }
        match self.lookup.knows(word) {
            Some(true) => LineKind::Command,
            Some(false) => LineKind::MissingCommand,
            None => LineKind::None,
        }
    }

    fn is_flag(&self, word: &str) -> bool {
        let count = word.chars().count();
        if count > 1 && word.starts_with('-') && !is_number(word) {
            return true;
        }
        // cmd's switches, /s and /b, short so as not to take a path
        self.cmd
            && (2..=4).contains(&count)
            && word.starts_with('/')
            && word.chars().nth(1).is_some_and(char::is_alphanumeric)
    }

    fn path_kind(&self, word: &str, folder: Option<&str>) -> LineKind {
        // a bare word is checked too, a file or folder of the folder the shell is in is most of what follows cd and cat
        if word.chars().count() > 260 || word.contains(['*', '?']) {
            return LineKind::None;
        }
        let Some(full) = self.resolve(word, folder) else {
            return LineKind::None;
        };
        if self.host.is_dir(&full) {
            LineKind::Folder
        } else if self.host.is_file(&full) {
            LineKind::Path
        } else {
            LineKind::None
        }
    }

    /// A word as the shell would read it as a path, `~` and the variables expanded, against the
    /// folder it is in.
    #[must_use]
    pub fn resolve(&self, word: &str, folder: Option<&str>) -> Option<String> {
        let mut trimmed = word.trim();
        if let Some(q) = trimmed.chars().next().filter(|c| *c == '"' || *c == '\'') {
            trimmed = if trimmed.len() > 1 && trimmed.ends_with(q) {
                &trimmed[1..trimmed.len() - 1]
            } else {
                &trimmed[1..]
            };
        }
        let mut path = unescape_shell_path(trimmed, &self.kind);
        if let Some(rest) = path.strip_prefix('~') {
            let home = self
                .host
                .var("USERPROFILE")
                .or_else(|| self.host.var("HOME"))?;
            path = format!("{home}{rest}");
        }
        if path.contains('%') {
            path = self.expand_percent(&path);
        }
        let lower = path.to_lowercase();
        if lower.starts_with("$env:") || path.starts_with("$HOME") {
            let skip = if lower.starts_with("$env:") { 5 } else { 1 };
            let end = path[1..].find(['/', '\\']).map(|e| e + 1);
            let name = &path[skip..end.unwrap_or(path.len())];
            let value = self.host.var(name)?;
            path = format!("{value}{}", end.map_or("", |e| &path[e..]));
        }
        // bash on Windows writes /c/Users, which is C:\Users
        let b = path.as_bytes();
        if cfg!(windows)
            && b.len() >= 2
            && b[0] == b'/'
            && b[1].is_ascii_alphabetic()
            && (b.len() == 2 || b[2] == b'/')
        {
            let drive = (b[1] as char).to_ascii_uppercase();
            path = format!("{drive}:{}", if b.len() == 2 { "\\" } else { &path[2..] });
        }
        if !is_rooted(&path) {
            let folder = folder?;
            let sep = if folder.contains('\\') && !folder.contains('/') {
                '\\'
            } else {
                '/'
            };
            path = format!("{}{sep}{path}", folder.trim_end_matches(['/', '\\']));
        }
        Some(path)
    }

    fn expand_percent(&self, text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(open) = rest.find('%') {
            out.push_str(&rest[..open]);
            let after = &rest[open + 1..];
            match after.find('%') {
                Some(close) => {
                    match self.host.var(&after[..close]) {
                        Some(value) => out.push_str(&value),
                        None => out.push_str(&rest[open..open + close + 2]),
                    }
                    rest = &after[close + 1..];
                }
                None => {
                    out.push_str(&rest[open..]);
                    rest = "";
                }
            }
        }
        out.push_str(rest);
        out
    }
}

fn is_number(word: &str) -> bool {
    let chars: Vec<char> = word.chars().collect();
    let at = usize::from(chars.len() > 1 && chars[0] == '-');
    if at >= chars.len() || !chars[at].is_ascii_digit() {
        return false;
    }
    chars[at..]
        .iter()
        .all(|c| c.is_ascii_digit() || matches!(c, '.' | '_'))
}

fn is_name(word: &str) -> bool {
    let mut chars = word.chars();
    chars
        .next()
        .is_some_and(|c| !c.is_ascii_digit() && (c.is_ascii_alphanumeric() || c == '_'))
        && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/* ------------------------------------------------------------------------------------------------
 * Completing a line
 * ---------------------------------------------------------------------------------------------- */

const DIRECTORY_ONLY_COMMANDS: &[&str] =
    &["cd", "chdir", "pushd", "set-location", "sl", "rmdir", "rd"];

fn is_directory_only(command: &str) -> bool {
    DIRECTORY_ONLY_COMMANDS.contains(&tool_name(command).as_str())
}

fn item(
    text: String,
    folder: bool,
    command: bool,
    note: Option<&str>,
    kind: SuggestionKind,
) -> ToolCompletion {
    ToolCompletion {
        text,
        folder,
        command,
        note: note.map(str::to_string),
        kind,
    }
}

struct Token {
    start: Option<usize>,
    first: bool,
    open_quote: Option<char>,
    trailing_closed_quote: bool,
}

/// Where the word being typed starts, whether it is the first of its command, and how its quote
/// stands.
fn parse_current_token(typed: &[char], shell: &str) -> Token {
    let escape = match shell {
        "powershell" => '`',
        "cmd" => '\0',
        _ => '\\',
    };
    let mut start: Option<usize> = None;
    let mut first = true;
    let mut open = '\0';
    let mut last_closed: Option<(Option<usize>, char)> = None;

    let mut i = 0;
    while i < typed.len() {
        let c = typed[i];
        if open != '\0' {
            if escape != '\0'
                && (open == '"' || shell == "powershell")
                && c == escape
                && i + 1 < typed.len()
            {
                i += 2;
                continue;
            }
            if c == open {
                if i == typed.len() - 1 {
                    last_closed = Some((start, open));
                }
                open = '\0';
            }
            i += 1;
            continue;
        }
        if escape != '\0' && c == escape && i + 1 < typed.len() {
            start.get_or_insert(i);
            i += 2;
            continue;
        }
        if matches!(c, '|' | '&' | ';' | '(') {
            start = None;
            first = true;
        } else if c == '<' || c == '>' {
            start = None;
            first = false;
        } else if c.is_whitespace() {
            if start.is_some() {
                start = None;
                first = false;
            }
        } else if c == '"' || c == '\'' {
            start.get_or_insert(i);
            open = c;
        } else {
            start.get_or_insert(i);
        }
        i += 1;
    }

    // A trailing closed quoted directory (`cd "Program Files\"`) so accepting a space-containing
    // folder immediately browses inside it
    let mut trailing = false;
    if open == '\0' {
        if let Some((closed_start, quote)) = last_closed {
            if closed_start.is_some()
                && closed_start == start
                && typed.len() - closed_start.unwrap_or(0) >= 3
                && typed.len() >= 2
                && matches!(typed[typed.len() - 2], '/' | '\\')
            {
                open = quote;
                trailing = true;
            }
        }
    }
    Token {
        start,
        first,
        open_quote: (open != '\0').then_some(open),
        trailing_closed_quote: trailing,
    }
}

/// Completion of the word at the end of a shell's line: curated tool specs, installed commands,
/// environment variables, file paths, and the live providers (`dotnet complete`, git refs and
/// remotes and status, a tool's `--help`).
pub struct ShellCompletion {
    line: ShellLine,
    tools: Option<Arc<ToolCompleter>>,
    tools_only: bool,
    separator: char,
    host: Arc<dyn IntelliSenseHost + Send + Sync>,
}

impl ShellCompletion {
    /// `tools` completes the words after a tool, `None` for none (a WSL shell, whose tools aren't
    /// this machine's). `tools_only` leaves the commands and files to the shell itself, PowerShell's.
    #[must_use]
    pub fn new(
        line: ShellLine,
        host: Arc<dyn IntelliSenseHost + Send + Sync>,
        tools: Option<Arc<ToolCompleter>>,
        tools_only: bool,
    ) -> Self {
        let separator = if line.kind == "cmd" || (cfg!(windows) && line.kind == "powershell") {
            '\\'
        } else {
            '/'
        };
        Self {
            line,
            tools,
            tools_only,
            separator,
            host,
        }
    }

    #[must_use]
    pub fn line(&self) -> &ShellLine {
        &self.line
    }

    /// Goes up when the completer learned something that would change a list.
    #[must_use]
    pub fn version(&self) -> u64 {
        self.tools.as_ref().map_or(0, |t| t.version()) + self.line.lookup.generation()
    }

    /// What fits the word that ends `typed`, best first, and the character index where that word
    /// starts. Empty when nothing does or the word isn't one to finish.
    #[must_use]
    pub fn complete(&self, typed: &str, folder: Option<&str>) -> (Vec<ToolCompletion>, usize) {
        let chars: Vec<char> = typed.chars().collect();
        let mut word_start = chars.len();
        if chars.is_empty() {
            return (Vec::new(), word_start);
        }
        let kind = self.line.kind.as_str();
        let token = parse_current_token(&chars, kind);

        // Trailing whitespace (outside quotes and escaped spaces): a tool's words, or the folders for `cd `
        let Some(start) = token.start else {
            let words = command_words(typed, chars.len());
            if let Some(mut after) = self.tool_words(&words, "", folder) {
                if !after.is_empty() {
                    after.truncate(MOST);
                    return (after, word_start);
                }
            }
            if !self.tools_only
                && !words.is_empty()
                && is_directory_only(&words[0])
                && folder.is_some_and(|f| !f.is_empty())
            {
                let mut dirs = Vec::new();
                self.add_files("", folder, &mut dirs, true, None, false, true);
                sort_path_entries(&mut dirs, "");
                dirs.truncate(MOST);
                return (dirs, word_start);
            }
            return (Vec::new(), word_start);
        };

        let raw: String = chars[start..].iter().collect();
        word_start = start;
        let open_quote = token.open_quote;
        let unquoted: String = if token.trailing_closed_quote && raw.chars().count() >= 2 {
            let inner: Vec<char> = raw.chars().collect();
            inner[1..inner.len() - 1].iter().collect()
        } else if open_quote.is_some_and(|q| raw.starts_with(q)) {
            raw.chars().skip(1).collect()
        } else {
            unescape_shell_path(&raw, kind)
        };

        // $VAR, ${VAR, $env:VAR
        if !self.tools_only && open_quote.is_none() && raw.starts_with('$') {
            let context = IntelliSenseContext {
                working_directory: folder.map(str::to_string),
                path_separator: self.separator,
                ..IntelliSenseContext::default()
            };
            let (found, _) =
                engine_complete(self.host.as_ref(), typed, chars.len(), &context, MOST);
            if !found.is_empty() {
                let items = found
                    .into_iter()
                    .map(|s| {
                        item(
                            s.effective_insert_text().to_string(),
                            false,
                            false,
                            s.description.as_deref(),
                            s.kind,
                        )
                    })
                    .collect();
                return (items, word_start);
            }
        }

        let preceding = (!token.first).then(|| command_words(typed, start));

        // After a tool on the list its own words come first, the files after them
        if let (false, None, Some(words)) = (token.first, open_quote, preceding.as_ref()) {
            if !words.is_empty() {
                if let Some(mut from_tool) = self.tool_words(words, &unquoted, folder) {
                    if !self.tools_only && !unquoted.starts_with('-') {
                        self.add_files(
                            &unquoted,
                            folder,
                            &mut from_tool,
                            false,
                            None,
                            false,
                            false,
                        );
                    }
                    from_tool.truncate(MOST);
                    return (from_tool, word_start);
                }
            }
        }

        if self.tools_only {
            return (Vec::new(), word_start);
        }

        let mut found: Vec<ToolCompletion> = Vec::new();
        let directories_only = !token.first
            && preceding
                .as_ref()
                .is_some_and(|w| !w.is_empty() && is_directory_only(&w[0]));
        let ub = unquoted.as_bytes();
        let path_like = open_quote.is_some()
            || unquoted.contains(['/', '\\'])
            || unquoted.starts_with('.')
            || unquoted.starts_with('~')
            || (cfg!(windows) && ub.len() == 2 && ub[0].is_ascii_alphabetic() && ub[1] == b':');

        if token.first && !path_like {
            let mut seen = HashSet::new();
            for name in self.line.lookup.starting_with(&unquoted) {
                // git and git.exe are one command to cmd, the one without the extension is offered
                if name.eq_ignore_ascii_case(&unquoted)
                    || (kind == "cmd" && name.contains('.') && !unquoted.contains('.'))
                {
                    continue;
                }
                if !seen.insert(name.to_lowercase()) {
                    continue;
                }
                let note = describe_command(&name);
                found.push(item(
                    name,
                    false,
                    true,
                    note.as_deref(),
                    SuggestionKind::Command,
                ));
                if found.len() >= MOST * 4 {
                    break;
                }
            }
        }

        self.add_files(
            &unquoted,
            folder,
            &mut found,
            directories_only,
            open_quote,
            token.trailing_closed_quote,
            false,
        );

        if token.first && !path_like {
            found.sort_by(|a, b| {
                b.command
                    .cmp(&a.command)
                    .then_with(|| a.text.chars().count().cmp(&b.text.chars().count()))
                    .then_with(|| a.text.to_lowercase().cmp(&b.text.to_lowercase()))
            });
        } else {
            let cut = unquoted.rfind(['/', '\\']);
            let query = cut.map_or(unquoted.as_str(), |c| &unquoted[c + 1..]);
            sort_path_entries(&mut found, query);
        }
        found.truncate(MOST);
        (found, word_start)
    }

    fn tool_words(
        &self,
        words: &[String],
        word: &str,
        folder: Option<&str>,
    ) -> Option<Vec<ToolCompletion>> {
        if words.is_empty() {
            return None;
        }
        self.tools.as_ref()?.complete(words, word, folder)
    }

    #[allow(clippy::too_many_arguments)]
    fn add_files(
        &self,
        unquoted: &str,
        folder: Option<&str>,
        found: &mut Vec<ToolCompletion>,
        directories_only: bool,
        open_quote: Option<char>,
        trailing_closed_quote: bool,
        allow_empty: bool,
    ) {
        let has_slash = unquoted.contains('/');
        let has_backslash = unquoted.contains('\\');
        let sep = if has_slash && !has_backslash {
            '/'
        } else if has_backslash && !has_slash {
            '\\'
        } else {
            self.separator
        };
        let folder_item = |text: String, note: &str| {
            item(text, true, false, Some(note), SuggestionKind::Directory)
        };

        // Special navigation prefixes: ~, ., .., ../.., and Windows drive roots like C:
        if !allow_empty {
            if unquoted == "~" {
                found.push(folder_item(
                    self.format_path(&format!("~{sep}"), true, open_quote, trailing_closed_quote),
                    "home folder",
                ));
                return;
            }
            if unquoted == ".." {
                found.push(folder_item(
                    self.format_path(&format!("..{sep}"), true, open_quote, trailing_closed_quote),
                    "parent folder",
                ));
                return;
            }
            if unquoted.ends_with("/..") || unquoted.ends_with("\\..") {
                found.push(folder_item(
                    self.format_path(
                        &format!("{unquoted}{sep}"),
                        true,
                        open_quote,
                        trailing_closed_quote,
                    ),
                    "parent folder",
                ));
                return;
            }
            let b = unquoted.as_bytes();
            if cfg!(windows) && b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
                let drive = (b[0] as char).to_ascii_uppercase();
                if self.host.is_dir(&format!("{}:\\", b[0] as char)) {
                    found.push(folder_item(
                        self.format_path(
                            &format!("{drive}:{sep}"),
                            true,
                            open_quote,
                            trailing_closed_quote,
                        ),
                        "drive",
                    ));
                }
                return;
            }
            if unquoted == "." {
                found.push(folder_item(
                    self.format_path(&format!(".{sep}"), true, open_quote, trailing_closed_quote),
                    "current folder",
                ));
                found.push(folder_item(
                    self.format_path(&format!("..{sep}"), true, open_quote, trailing_closed_quote),
                    "parent folder",
                ));
            }
        }

        let cut = unquoted.rfind(['/', '\\']);
        let (folder_part, name_part) = match cut {
            Some(c) => (&unquoted[..=c], &unquoted[c + 1..]),
            None => ("", unquoted),
        };
        let place = if folder_part.is_empty() {
            folder.map(str::to_string)
        } else {
            self.line.resolve(folder_part, folder)
        };
        let Some(place) = place else { return };
        if !self.host.is_dir(&place)
            || (!allow_empty && name_part.is_empty() && folder_part.is_empty())
        {
            return;
        }

        let mut seen = 0;
        for (name, is_folder) in self.host.list_dir(&place) {
            if directories_only && !is_folder {
                continue;
            }
            if name.starts_with('.') && !name_part.starts_with('.') {
                continue;
            }
            // Skip exact file matches (nothing left to append), but keep exact folder matches so Tab appends '/' and opens it
            if !is_folder && name.eq_ignore_ascii_case(name_part) {
                continue;
            }
            let prefix =
                name_part.is_empty() || name.to_lowercase().starts_with(&name_part.to_lowercase());
            let fuzzy =
                !prefix && name_part.chars().count() >= 2 && is_subsequence(&name, name_part);
            if !prefix && !fuzzy {
                continue;
            }
            let combined = format!(
                "{folder_part}{name}{}",
                if is_folder {
                    sep.to_string()
                } else {
                    String::new()
                }
            );
            found.push(item(
                self.format_path(&combined, is_folder, open_quote, trailing_closed_quote),
                is_folder,
                false,
                is_folder.then_some("folder"),
                if is_folder {
                    SuggestionKind::Directory
                } else {
                    SuggestionKind::Path
                },
            ));
            seen += 1;
            if seen >= MOST * 8 {
                break;
            }
        }
    }

    fn format_path(
        &self,
        path: &str,
        is_folder: bool,
        open_quote: Option<char>,
        trailing_closed_quote: bool,
    ) -> String {
        let kind = self.line.kind.as_str();
        if let Some(q) = open_quote {
            return if trailing_closed_quote || !is_folder {
                format!("{q}{path}{q}")
            } else {
                format!("{q}{path}")
            };
        }
        if !needs_quoting(path, kind) {
            return path.to_string();
        }
        // If only spaces need escaping in bash/zsh or PowerShell, escape them inline so typing & Tab drill-down continue smoothly
        if kind != "cmd" && !has_special_other_than_space(path, kind) {
            return if kind == "powershell" {
                path.replace(' ', "` ")
            } else {
                path.replace(' ', "\\ ")
            };
        }
        let q = if kind == "cmd" { '"' } else { '\'' };
        format!("{q}{path}{q}")
    }
}

fn special_chars(kind: &str) -> &'static str {
    match kind {
        "cmd" => "&()[]{}^=;!'+,`",
        "powershell" => "&()[]{}@$;'`\",#|<>",
        _ => "&()[]{}$;'`\"|<>*?!#",
    }
}

fn needs_quoting(path: &str, kind: &str) -> bool {
    path.chars()
        .any(|c| c.is_whitespace() || special_chars(kind).contains(c))
}

fn has_special_other_than_space(path: &str, kind: &str) -> bool {
    path.chars().any(|c| {
        c != ' ' && (c.is_whitespace() || (kind != "cmd" && special_chars(kind).contains(c)))
    })
}

fn is_subsequence(text: &str, query: &str) -> bool {
    let mut wanted = query.chars().flat_map(char::to_uppercase).peekable();
    for c in text.chars().flat_map(char::to_uppercase) {
        if wanted.peek() == Some(&c) {
            wanted.next();
        }
    }
    wanted.peek().is_none()
}

fn entry_name(path: &str) -> &str {
    let trimmed = path
        .trim_matches('"')
        .trim_matches('\'')
        .trim_end_matches(['/', '\\']);
    trimmed
        .rfind(['/', '\\'])
        .map_or(trimmed, |c| &trimmed[c + 1..])
}

fn sort_path_entries(items: &mut [ToolCompletion], query: &str) {
    let lower_query = query.to_lowercase();
    items.sort_by(|a, b| {
        if !query.is_empty() {
            let a_prefix = entry_name(&a.text).to_lowercase().starts_with(&lower_query);
            let b_prefix = entry_name(&b.text).to_lowercase().starts_with(&lower_query);
            if a_prefix != b_prefix {
                return b_prefix.cmp(&a_prefix);
            }
        }
        b.folder
            .cmp(&a.folder)
            .then_with(|| a.text.to_lowercase().cmp(&b.text.to_lowercase()))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;
    impl IntelliSenseHost for Fake {
        fn list_dir(&self, dir: &str) -> Vec<(String, bool)> {
            match dir {
                "/work" => vec![
                    ("src".into(), true),
                    ("My Docs".into(), true),
                    ("main.rs".into(), false),
                    (".git".into(), true),
                ],
                "/work/src" => vec![("lib.rs".into(), false)],
                _ => Vec::new(),
            }
        }
        fn environment(&self) -> Vec<(String, String)> {
            vec![("HOME".into(), "/home/me".into())]
        }
        fn is_dir(&self, path: &str) -> bool {
            matches!(path, "/work" | "/work/src" | "/work/My Docs")
        }
        fn is_file(&self, path: &str) -> bool {
            matches!(path, "/work/main.rs" | "/work/src/lib.rs")
        }
        fn var(&self, name: &str) -> Option<String> {
            (name == "HOME").then(|| "/home/me".to_string())
        }
    }

    fn bash(tools: Option<Arc<ToolCompleter>>) -> ShellCompletion {
        let lookup = Arc::new(CommandLookup::with_known(
            "bash",
            ["git".to_string(), "grep".to_string(), "ls".to_string()],
            true,
        ));
        let host: Arc<dyn IntelliSenseHost + Send + Sync> = Arc::new(Fake);
        ShellCompletion::new(
            ShellLine::new("bash", lookup, Arc::clone(&host)),
            host,
            tools,
            false,
        )
    }

    #[test]
    fn words_stop_at_operators_and_drop_quotes() {
        assert_eq!(command_words("ls | git 'a b' c", 16), ["git", "a b", "c"]);
    }

    #[test]
    fn first_word_completes_commands() {
        let (found, start) = bash(None).complete("g", Some("/work"));
        assert_eq!(start, 0);
        let names: Vec<_> = found.iter().map(|i| i.text.as_str()).collect();
        assert!(names.contains(&"git") && names.contains(&"grep"));
        assert!(found[0].command);
    }

    #[test]
    fn later_words_complete_files_and_quote_spaces() {
        let completion = bash(None);
        let (found, start) = completion.complete("cat s", Some("/work"));
        assert_eq!(start, 4);
        assert_eq!(found[0].text, "src/");
        assert!(found[0].folder);
        let (found, _) = completion.complete("cd M", Some("/work"));
        assert_eq!(found[0].text, "My\\ Docs/");
    }

    #[test]
    fn cd_with_a_space_lists_folders_only() {
        let (found, start) = bash(None).complete("cd ", Some("/work"));
        assert_eq!(start, 3);
        assert!(found.iter().all(|i| i.folder));
        assert!(found.iter().any(|i| i.text == "src/"));
    }

    /// Characters of two, three and four bytes stand anywhere in what is typed, also right behind a dollar sign, a quote or a drive.
    #[test]
    fn a_character_of_several_bytes_ends_no_completion() {
        let lines = [
            "$café",
            "echo $env:PATH ${HOME} %TEMP%\\a",
            "cd ~/My\\ Docs/'a b'/\"c d\"",
            "git commit -m \"a\" --amend=b | ls ./src && cat C:\\x > /c/out 2>&1 # end",
            "$HOME/src $env:HOME\\src `a` $(b) @{c}",
        ];
        let host: Arc<dyn IntelliSenseHost + Send + Sync> = Arc::new(Fake);
        for kind in ["bash", "pwsh", "cmd", "fish"] {
            let lookup = Arc::new(CommandLookup::with_known(kind, ["git".to_string(), "ls".to_string()], true));
            let line = ShellLine::new(kind, lookup, Arc::clone(&host));
            let completion = ShellCompletion::new(line, Arc::clone(&host), None, false);
            for text in lines {
                let letters: Vec<char> = text.chars().collect();
                for at in 0..=letters.len() {
                    for odd in ['\u{e9}', '\u{a0}', '\u{2026}', '\u{65e5}', '\u{1f600}'] {
                        let mut typed: String = letters[..at].iter().collect();
                        typed.push(odd);
                        for rest in [String::new(), letters[at..].iter().collect()] {
                            let all = format!("{typed}{rest}");
                            let (_, start) = completion.complete(&all, Some("/work"));
                            assert!(start <= all.chars().count(), "{kind} {all:?}");
                            assert_eq!(completion.line().colour(&all, Some("/work")).len(), all.chars().count(), "{kind} {all:?}");
                            for word in all.split(' ') {
                                let _ = completion.line().resolve(word, Some("/work"));
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn colours_known_and_missing_commands() {
        let lookup = Arc::new(CommandLookup::with_known("bash", ["git".to_string()], true));
        let host: Arc<dyn IntelliSenseHost + Send + Sync> = Arc::new(Fake);
        let line = ShellLine::new("bash", lookup, host);
        let kinds = line.colour("git -v nope", Some("/work"));
        assert_eq!(kinds[0], LineKind::Command);
        assert_eq!(kinds[4], LineKind::Flag);
        let kinds = line.colour("nope main.rs # c", Some("/work"));
        assert_eq!(kinds[0], LineKind::MissingCommand);
        assert_eq!(kinds[5], LineKind::Path);
        assert_eq!(kinds[14], LineKind::Comment);
    }
}
