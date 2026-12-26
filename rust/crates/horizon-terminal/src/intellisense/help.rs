//! What a tool says it takes: its subcommands and flags read out of its own `--help`, the
//! branches, remotes and changed files of a git repository, and the SDK's own `dotnet complete`.
//!
//! Every answer comes from running the tool, which is the one thing here the platform decides, so
//! it goes through [`ToolRunner`]. The services never wait for it: the first ask starts finding
//! out on a worker and hands back nothing, and `version()` goes up when the answer is in so the
//! list is worked out again. Where a target can't start a worker (wasm) nothing is ever learned
//! and the curated specs are all there is.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::{SuggestionKind, ToolCompletion, complete_for_tool, describe_tool_token, tool_name};

/// What a tool's help is cut off at, a help that long is a manual.
#[cfg(not(target_arch = "wasm32"))]
const MOST_OUTPUT: usize = 256 * 1024;
/// How long a tool may take to print its help.
const HELP_TIMEOUT: Duration = Duration::from_millis(2500);
/// How long `dotnet complete` and msbuild may take.
const DOTNET_TIMEOUT: Duration = Duration::from_secs(5);
/// Longest note beside a flag or subcommand.
const MOST_NOTE: usize = 60;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/* ------------------------------------------------------------------------------------------------
 * Running tools
 * ---------------------------------------------------------------------------------------------- */

/// How to run a tool for what it says about itself.
#[derive(Clone, Debug)]
pub struct RunSpec {
    pub tool: String,
    pub arguments: Vec<String>,
    pub folder: Option<String>,
    pub timeout: Duration,
    /// A non-zero exit is no answer (help often exits non-zero and is one).
    pub require_success: bool,
    /// The output and the errors together; otherwise the output alone.
    pub combined: bool,
    pub environment: Vec<(String, String)>,
}

/// Starts programs for the completion services.
pub trait ToolRunner: Send + Sync {
    /// What the tool printed, `None` when it couldn't be run, took too long, or failed when
    /// `require_success` says that is no answer.
    fn run(&self, spec: &RunSpec) -> Option<String>;

    /// Whether the tool is on the PATH.
    fn exists(&self, tool: &str) -> bool;

    /// Runs `work` away from the caller, false where the target has nothing to run it on.
    fn spawn(&self, work: Box<dyn FnOnce() + Send>) -> bool;
}

static RUNNER: LazyLock<Mutex<Arc<dyn ToolRunner>>> =
    LazyLock::new(|| Mutex::new(Arc::new(SystemToolRunner::new())));

/// The program that holds the terminals starts the tools in its own way from here on. Shells that
/// are open already keep the way they have.
pub fn run_tools_with(runner: Arc<dyn ToolRunner>) {
    *lock(&RUNNER) = runner;
}

/// What a new shell asks its tools with.
#[must_use]
pub fn tool_runner() -> Arc<dyn ToolRunner> {
    Arc::clone(&lock(&RUNNER))
}

/// Whether an argument is one a tool is run with: a word or a flag and nothing a shell would read
/// anything into.
#[must_use]
pub fn is_safe_argument(argument: &str) -> bool {
    fn plain(text: &str) -> bool {
        let mut chars = text.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        first.is_ascii_alphanumeric()
            && chars.all(|ch| {
                ch.is_alphanumeric()
                    || matches!(
                        ch,
                        '_' | ':' | '.' | '/' | '=' | ',' | '%' | '(' | ')' | '-'
                    )
            })
    }
    plain(argument) || (argument.starts_with('-') && plain(argument.trim_start_matches('-')))
}

/// The runner that starts real processes: never with anything to read from, never for longer than
/// its timeout, never with a pager or colours. On Windows a tool that is a `.cmd` or a `.bat` (npm,
/// yarn, pnpm) is run through `cmd`, the only thing that can.
#[derive(Debug, Default)]
pub struct SystemToolRunner {
    found: Mutex<HashMap<String, Option<PathBuf>>>,
}

impl SystemToolRunner {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn find(&self, tool: &str) -> Option<PathBuf> {
        let key = if cfg!(windows) {
            tool.to_lowercase()
        } else {
            tool.to_string()
        };
        if let Some(known) = lock(&self.found).get(&key) {
            return known.clone();
        }
        let path = search_path(tool);
        lock(&self.found).insert(key, path.clone());
        path
    }
}

fn search_path(tool: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let extensions: Vec<String> = if cfg!(windows) {
        let mut list = vec![String::new()];
        let pathext =
            std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
        list.extend(
            pathext
                .split(';')
                .filter(|e| !e.is_empty())
                .map(str::to_string),
        );
        list
    } else {
        vec![String::new()]
    };
    for folder in std::env::split_paths(&path) {
        let folder = PathBuf::from(folder.to_string_lossy().trim_matches('"'));
        for extension in &extensions {
            // On Windows a name with no extension isn't something it runs: npm next to npm.cmd is
            // the shell script for bash
            if cfg!(windows)
                && extension.is_empty()
                && Path::new(tool).extension().is_some() == false
            {
                continue;
            }
            let candidate = folder.join(format!("{tool}{extension}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

impl ToolRunner for SystemToolRunner {
    fn exists(&self, tool: &str) -> bool {
        self.find(tool).is_some()
    }

    fn spawn(&self, work: Box<dyn FnOnce() + Send>) -> bool {
        super::spawn_worker(work)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn run(&self, spec: &RunSpec) -> Option<String> {
        use std::io::Read;
        use std::process::Stdio;

        let program = self.find(&spec.tool)?;
        let extension = program
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let mut command = if cfg!(windows) && (extension == "cmd" || extension == "bat") {
            let mut command = horizon_tooling::process::hidden(
                std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into()),
            );
            command.args(["/d", "/c"]).arg(&program);
            command
        } else {
            horizon_tooling::process::hidden(&program)
        };
        command.args(&spec.arguments);
        // A question about no folder in particular isn't asked in the one this program was started in.
        match spec.folder.as_deref().map(Path::new).filter(|folder| folder.is_dir()) {
            Some(folder) => command.current_dir(folder),
            None => command.current_dir(std::env::temp_dir()),
        };
        for (key, value) in &spec.environment {
            command.env(key, value);
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = command.spawn().ok()?;
        let mut stdout = child.stdout.take()?;
        let mut stderr = child.stderr.take()?;
        let out = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stdout
                .by_ref()
                .take(MOST_OUTPUT as u64)
                .read_to_end(&mut bytes);
            // What is past the cap is read and dropped so the tool is never blocked writing it
            let _ = std::io::copy(&mut stdout, &mut std::io::sink());
            bytes
        });
        let err = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stderr
                .by_ref()
                .take(MOST_OUTPUT as u64)
                .read_to_end(&mut bytes);
            let _ = std::io::copy(&mut stderr, &mut std::io::sink());
            bytes
        });

        let deadline = Instant::now() + spec.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(8))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        };
        let out = String::from_utf8_lossy(&out.join().ok()?).into_owned();
        let err = String::from_utf8_lossy(&err.join().ok()?).into_owned();
        if spec.require_success && !status.success() {
            return None;
        }
        let said = if !spec.combined {
            out
        } else if out.is_empty() {
            err
        } else {
            format!("{out}\n{err}")
        };
        Some(truncate_chars(said, MOST_OUTPUT))
    }

    #[cfg(target_arch = "wasm32")]
    fn run(&self, _spec: &RunSpec) -> Option<String> {
        None
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn truncate_chars(text: String, most: usize) -> String {
    if text.len() <= most {
        return text;
    }
    let mut end = most;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

fn help_environment() -> Vec<(String, String)> {
    // Plain text and nothing waiting on a person, git's pager and its help opening a browser included
    [
        ("PAGER", "cat"),
        ("GIT_PAGER", "cat"),
        ("GIT_TERMINAL_PROMPT", "0"),
        ("NO_COLOR", "1"),
        ("TERM", "dumb"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

fn run_for_help(
    runner: &dyn ToolRunner,
    tool: &str,
    arguments: Vec<String>,
    folder: Option<&str>,
) -> Option<String> {
    if !is_safe_argument(tool) || arguments.iter().any(|a| !is_safe_argument(a)) {
        return None;
    }
    runner.run(&RunSpec {
        tool: tool.to_string(),
        arguments,
        folder: folder.map(str::to_string),
        timeout: HELP_TIMEOUT,
        require_success: false,
        combined: true,
        environment: help_environment(),
    })
}

/* ------------------------------------------------------------------------------------------------
 * Reading help
 * ---------------------------------------------------------------------------------------------- */

/// A subcommand or a flag and the bit of help that came with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelpItem {
    pub name: String,
    pub note: Option<String>,
}

/// What a command's help said it takes, in the order the help had them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HelpTopic {
    pub subcommands: Vec<HelpItem>,
    pub flags: Vec<HelpItem>,
}

impl HelpTopic {
    /// Whether a word is one of its subcommands.
    #[must_use]
    pub fn has_subcommand(&self, word: &str) -> bool {
        self.subcommands
            .iter()
            .any(|item| item.name.eq_ignore_ascii_case(word))
    }
}

fn is_word(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | ':' | '.' | '-'))
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn note_of(text: &str) -> Option<String> {
    let note = text.trim();
    if note.is_empty() {
        return None;
    }
    if note.chars().count() <= MOST_NOTE {
        return Some(note.to_string());
    }
    let cut: String = note.chars().take(MOST_NOTE - 1).collect();
    Some(format!("{}…", cut.trim_end()))
}

/// The flags in `names`: a dash or two, then a word, not preceded by a word or a dash.
fn flag_matches(names: &str) -> Vec<(usize, String)> {
    let chars: Vec<char> = names.chars().collect();
    let mut found = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let before_ok = i == 0 || !(is_word_char(chars[i - 1]) || chars[i - 1] == '-');
        if chars[i] != '-' || !before_ok {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        if chars.get(j) == Some(&'-') {
            j += 1;
        }
        let no: Vec<char> = "[no-]".chars().collect();
        let mut end = None;
        if chars.len() >= j + 5 && chars[j..j + 5] == no[..] {
            let k = j + 5;
            if chars.get(k).is_some_and(char::is_ascii_alphanumeric) {
                let mut e = k + 1;
                while chars.get(e).is_some_and(|&c| is_word_char(c) || c == '-') {
                    e += 1;
                }
                end = Some(e);
            }
        }
        if end.is_none()
            && chars
                .get(j)
                .is_some_and(|&c| c.is_ascii_alphanumeric() || c == '?')
        {
            let mut e = j + 1;
            while chars
                .get(e)
                .is_some_and(|&c| is_word_char(c) || c == '.' || c == '-')
            {
                e += 1;
            }
            end = Some(e);
        }
        match end {
            Some(e) => {
                found.push((i, chars[i..e].iter().collect()));
                i = e;
            }
            None => i += 1,
        }
    }
    found
}

fn read_flags(line: &str, flags: &mut Vec<HelpItem>, seen: &mut HashSet<String>) {
    // The flags are what comes before a gap of two spaces (or " : " as in python --help), the help after it
    let gap = line.find("  ");
    let colon = if gap.is_none() {
        line.find(" : ")
    } else {
        None
    };
    let names = match (gap, colon) {
        (Some(g), _) => &line[..g],
        (None, Some(c)) => &line[..c],
        _ => line,
    };
    let note = match (gap, colon) {
        (Some(g), _) => note_of(line[g..].trim_start_matches([' ', ':'])),
        (None, Some(c)) => note_of(line[c + 3..].trim_start_matches([' ', ':'])),
        _ => None,
    };

    let mut add = |flag: &str| {
        // A flag that takes a value is offered with its = so the value goes straight after
        let takes_value = names
            .find(flag)
            .is_some_and(|at| names[at + flag.len()..].starts_with('='));
        let offered = if takes_value {
            format!("{flag}=")
        } else {
            flag.to_string()
        };
        if seen.insert(offered.clone()) {
            flags.push(HelpItem {
                name: offered,
                note: note.clone(),
            });
        }
    };

    for (_, flag) in flag_matches(names) {
        if flag.chars().count() < 2 || flag == "--" {
            continue;
        }
        // --[no-]verify is two flags
        if flag.contains("[no-]") {
            add(&flag.replace("[no-]", ""));
            add(&flag.replace("[no-]", "no-"));
            continue;
        }
        add(&flag);
    }
}

fn read_subcommands(line: &str, subcommands: &mut Vec<HelpItem>, seen: &mut HashSet<String>) {
    // npm's "access, adduser, audit, bugs," a line of them
    if line.contains(", ") && !line.contains("  ") {
        for part in line.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            if is_word(part) && seen.insert(part.to_lowercase()) {
                subcommands.push(HelpItem {
                    name: part.to_string(),
                    note: None,
                });
            }
        }
        return;
    }

    // "  commit    Record changes to the repository", the word and its help two spaces or more apart
    let gap = line.find("  ");
    let mut name = gap.map_or(line, |g| &line[..g]).trim();

    // "build, b    Compile the package" names two ways, the first is the one offered, and gh puts a colon after it
    if let Some(comma) = name.find(',').filter(|&c| c > 0) {
        name = &name[..comma];
    }
    let name = name.trim_end_matches(':');

    if gap.is_none() && name.contains(' ') {
        return;
    }
    if !is_word(name) || seen.contains(&name.to_lowercase()) {
        return;
    }
    let mut note = gap.and_then(|g| note_of(&line[g..]));
    // an alias written as "co = checkout" says what it is
    if let Some(text) = note.as_deref().and_then(|n| n.strip_prefix('=')) {
        note = Some(format!("alias for {}", text.trim()));
    }
    seen.insert(name.to_lowercase());
    subcommands.push(HelpItem {
        name: name.to_string(),
        note,
    });
}

fn file_stem(word: &str) -> &str {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    }
}

// The word after the command in a usage line, "usage: git stash list" or "or: git stash pop"
fn usage_subcommand(line: &str, command_words: &[&str]) -> Option<String> {
    let colon = line.find(':').filter(|&c| c <= 8)?;
    let lead = line[..colon].trim();
    if !lead.eq_ignore_ascii_case("usage") && !lead.eq_ignore_ascii_case("or") {
        return None;
    }
    let words: Vec<&str> = line[colon + 1..]
        .split(' ')
        .filter(|w| !w.is_empty())
        .collect();
    if words.len() <= command_words.len() {
        return None;
    }
    for (i, expected) in command_words.iter().enumerate() {
        // The program's name as it was run can come with a path or an extension
        if !file_stem(words[i]).eq_ignore_ascii_case(expected) {
            return None;
        }
    }
    let next = words[command_words.len()];
    is_word(next).then(|| next.to_string())
}

/// Reads what a command printed for `--help` into its subcommands and flags.
///
/// Help has no format, but most of it looks alike. A flag starts a line with a dash and its help
/// comes after two spaces or more. A subcommand is an indented word under a heading with
/// "command" in it, a comma list under one, or the word after the command in its usage lines.
/// Whatever doesn't look like any of that is left alone. `command` is the command and the
/// subcommands that were asked about ("git stash"), for its usage lines.
#[must_use]
pub fn parse_help(help: &str, command: &str) -> HelpTopic {
    let mut subcommands = Vec::new();
    let mut flags = Vec::new();
    let mut seen_sub = HashSet::new();
    let mut seen_flag = HashSet::new();
    let command_words: Vec<&str> = command.split(' ').filter(|w| !w.is_empty()).collect();

    let mut in_commands = false;
    // How far in a section's subcommands are, its first one says. A line further in is the help of
    // the one above wrapped onto another line, and a word on its own there isn't a subcommand
    let mut command_indent: Option<usize> = None;

    for raw in help.replace('\r', "").replace('\t', "    ").split('\n') {
        let line = raw.trim_end();
        let Some(first) = line.chars().next() else {
            continue;
        };
        let indented = first.is_whitespace();
        let trimmed = line.trim_start();
        let indent = line.chars().count() - trimmed.chars().count();

        // A heading: the commands start under one that says so and stop at the next that doesn't
        if !indented && !trimmed.starts_with('-') {
            if let Some(used) = usage_subcommand(trimmed, &command_words) {
                if seen_sub.insert(used.to_lowercase()) {
                    subcommands.push(HelpItem {
                        name: used,
                        note: None,
                    });
                }
            }
            let lower = trimmed.to_lowercase();
            in_commands = (lower.contains("command")
                || lower.starts_with("subgroups")
                || lower.starts_with("groups"))
                && !lower.starts_with("usage");
            command_indent = None;
            continue;
        }

        if trimmed.starts_with('-') {
            read_flags(trimmed, &mut flags, &mut seen_flag);
            continue;
        }

        // "or: git stash pop" under the first usage line
        if let Some(usage) = usage_subcommand(trimmed, &command_words) {
            if seen_sub.insert(usage.to_lowercase()) {
                subcommands.push(HelpItem {
                    name: usage,
                    note: None,
                });
            }
            continue;
        }

        if in_commands && indented {
            let at = *command_indent.get_or_insert(indent);
            if indent == at {
                read_subcommands(trimmed, &mut subcommands, &mut seen_sub);
            }
        }
    }

    HelpTopic { subcommands, flags }
}

/* ------------------------------------------------------------------------------------------------
 * Help of every tool
 * ---------------------------------------------------------------------------------------------- */

/// What every tool said it takes, learned the first time a word of it is completed and kept for
/// the run. A topic is a tool and the subcommands that lead to it ("git stash"). Git is asked with
/// `-h`: git's `--help` opens the manual in a browser.
#[derive(Clone)]
pub struct ToolHelp {
    runner: Arc<dyn ToolRunner>,
    topics: Arc<Mutex<HashMap<String, Option<Arc<HelpTopic>>>>>,
    version: Arc<AtomicU64>,
}

impl ToolHelp {
    /// A subcommand's subcommands are asked about, theirs aren't: nothing goes that deep that's
    /// worth the processes.
    pub const DEEPEST: usize = 2;
    const MAX_TOPICS: usize = 64;

    #[must_use]
    pub fn new(runner: Arc<dyn ToolRunner>) -> Self {
        Self {
            runner,
            topics: Arc::default(),
            version: Arc::default(),
        }
    }

    /// Goes up every time a topic is learned.
    #[must_use]
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    fn key(name: &str, path: &[String]) -> String {
        format!("{name} {}", path.join(" ")).to_lowercase()
    }

    /// What a tool, or a subcommand of it, takes. `None` while it's being found out, empty when it
    /// said nothing that reads.
    #[must_use]
    pub fn topic(&self, tool: &str, path: &[String]) -> Option<Arc<HelpTopic>> {
        if path.len() > Self::DEEPEST {
            return Some(Arc::default());
        }
        // By the tool's name: git and C:\Program Files\Git\cmd\git.exe are the one git
        let name = tool_name(tool);
        let key = Self::key(&name, path);
        {
            let mut topics = lock(&self.topics);
            if let Some(known) = topics.get(&key) {
                return known.clone();
            }
            if topics.len() >= Self::MAX_TOPICS {
                topics.clear();
            }
            // None marks it as on its way, the first to ask starts it
            topics.insert(key.clone(), None);
        }

        let this = self.clone();
        let path: Vec<String> = path.to_vec();
        let learn_key = key.clone();
        if !self
            .runner
            .spawn(Box::new(move || this.learn(&learn_key, &name, &path)))
        {
            // Nothing can learn here: remember there is nothing so nobody asks again
            lock(&self.topics).insert(key, Some(Arc::default()));
        }
        None
    }

    /// A topic said by hand rather than learned.
    pub fn teach(&self, tool: &str, path: &[String], topic: HelpTopic) {
        lock(&self.topics).insert(Self::key(&tool_name(tool), path), Some(Arc::new(topic)));
        self.version.fetch_add(1, Ordering::AcqRel);
    }

    fn learn(&self, key: &str, tool: &str, path: &[String]) {
        let git = tool == "git";
        let arguments: Vec<String> = if path.is_empty() && git {
            vec!["help".into(), "-a".into()]
        } else {
            let mut arguments = path.to_vec();
            arguments.push(if git { "-h" } else { "--help" }.to_string());
            arguments
        };
        let topic = run_for_help(self.runner.as_ref(), tool, arguments, None).map(|said| {
            let mut command = vec![tool.to_string()];
            command.extend(path.iter().cloned());
            Arc::new(parse_help(&said, &command.join(" ")))
        });
        {
            let mut topics = lock(&self.topics);
            match topic {
                Some(topic) => {
                    topics.insert(key.to_string(), Some(topic));
                }
                // A timeout or a missing tool can be asked again later instead of staying empty for good
                None => {
                    topics.remove(key);
                }
            }
        }
        self.version.fetch_add(1, Ordering::AcqRel);
    }
}

/* ------------------------------------------------------------------------------------------------
 * Git
 * ---------------------------------------------------------------------------------------------- */

/// What a repository has, as of when git was last asked.
#[derive(Clone, Debug)]
pub struct GitSnapshot {
    pub refs: Vec<String>,
    pub remotes: Vec<String>,
    pub changed: Vec<String>,
    pub at: Instant,
}

/// What git's own words can be in a repository, its branches and tags, its remotes and the files
/// with changes, which no help says. Asked of git in the folder the terminal is in and kept a few
/// seconds so typing a word doesn't run git on every letter.
#[derive(Clone)]
pub struct GitValues {
    runner: Arc<dyn ToolRunner>,
    known: Arc<Mutex<HashMap<String, Arc<GitSnapshot>>>>,
    asking: Arc<Mutex<HashSet<String>>>,
    version: Arc<AtomicU64>,
}

impl GitValues {
    const FRESH: Duration = Duration::from_secs(4);
    const MAX_KNOWN: usize = 32;

    #[must_use]
    pub fn new(runner: Arc<dyn ToolRunner>) -> Self {
        Self {
            runner,
            known: Arc::default(),
            asking: Arc::default(),
            version: Arc::default(),
        }
    }

    #[must_use]
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    /// What the repository a folder is in has, `None` while git is being asked the first time.
    #[must_use]
    pub fn of(&self, folder: Option<&str>) -> Option<Arc<GitSnapshot>> {
        let folder = folder.filter(|f| Path::new(f).is_dir())?;
        let snapshot = lock(&self.known).get(folder).cloned();
        let stale = snapshot
            .as_ref()
            .is_none_or(|s| s.at.elapsed() > Self::FRESH);
        if stale && lock(&self.asking).insert(folder.to_string()) {
            let this = self.clone();
            let owned = folder.to_string();
            if !self.runner.spawn(Box::new(move || this.ask(&owned))) {
                lock(&self.asking).remove(folder);
            }
        }
        snapshot
    }

    fn ask(&self, folder: &str) {
        let run = |arguments: &[&str]| {
            run_for_help(
                self.runner.as_ref(),
                "git",
                arguments.iter().map(|a| (*a).to_string()).collect(),
                Some(folder),
            )
        };
        let refs = run(&[
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ]);
        let remotes = run(&["remote"]);
        let status = run(&["status", "--porcelain"]);

        let snapshot = GitSnapshot {
            refs: lines(refs.as_deref())
                .into_iter()
                .filter(|name| !name.ends_with("/HEAD") && !name.contains(' '))
                .collect(),
            remotes: lines(remotes.as_deref()),
            changed: changed_files(status.as_deref()),
            at: Instant::now(),
        };
        {
            let mut known = lock(&self.known);
            if known.len() >= Self::MAX_KNOWN {
                known.retain(|_, s| s.at.elapsed() <= Self::FRESH * 4);
                if known.len() >= Self::MAX_KNOWN {
                    known.clear();
                }
            }
            known.insert(folder.to_string(), Arc::new(snapshot));
        }
        lock(&self.asking).remove(folder);
        self.version.fetch_add(1, Ordering::AcqRel);
    }
}

fn lines(text: Option<&str>) -> Vec<String> {
    text.unwrap_or_default()
        .split('\n')
        .map(str::trim)
        .filter(|line| {
            !line.is_empty() && !line.starts_with("fatal") && !line.starts_with("warning")
        })
        .map(str::to_string)
        .collect()
}

/// The files `git status --porcelain` says have changes, "R  old -> new" as the new one, quotes
/// taken off.
#[must_use]
pub fn changed_files(status: Option<&str>) -> Vec<String> {
    let mut files = Vec::new();
    for raw in status.unwrap_or_default().split('\n') {
        let line = raw.trim_end_matches('\r');
        let chars: Vec<char> = line.chars().collect();
        if chars.len() < 4 || chars[2] != ' ' {
            continue;
        }
        let mut path: String = chars[3..].iter().collect();
        if let Some(arrow) = path.find(" -> ") {
            path = path[arrow + 4..].to_string();
        }
        files.push(path.trim_matches('"').to_string());
    }
    files
}

/* ------------------------------------------------------------------------------------------------
 * dotnet
 * ---------------------------------------------------------------------------------------------- */

struct DotnetAnswer {
    values: Vec<String>,
    at: Instant,
}

/// Uses the selected SDK's own completion protocol (`dotnet complete`), NuGet and project aware.
#[derive(Clone)]
pub struct DotnetCompletion {
    runner: Arc<dyn ToolRunner>,
    answers: Arc<Mutex<HashMap<String, Arc<DotnetAnswer>>>>,
    pending: Arc<Mutex<HashSet<String>>>,
    latest: Arc<Mutex<HashMap<String, String>>>,
    running: Arc<AtomicUsize>,
    version: Arc<AtomicU64>,
}

impl DotnetCompletion {
    const FRESH: Duration = Duration::from_secs(10);
    const SLOTS: usize = 2;

    #[must_use]
    pub fn new(runner: Arc<dyn ToolRunner>) -> Self {
        Self {
            runner,
            answers: Arc::default(),
            pending: Arc::default(),
            latest: Arc::default(),
            running: Arc::default(),
            version: Arc::default(),
        }
    }

    #[must_use]
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    fn quote(value: &str) -> String {
        if value.chars().any(char::is_whitespace) || value.contains(['"', '|', '&', ';', '(', ')'])
        {
            format!("\"{}\"", value.replace('"', "\\\""))
        } else {
            value.to_string()
        }
    }

    /// What the SDK offers for the word, nothing for now while it is asked.
    #[must_use]
    pub fn complete(
        &self,
        words: &[String],
        word: &str,
        folder: Option<&str>,
    ) -> Vec<ToolCompletion> {
        // The command is data to `dotnet complete`, never a shell command to execute
        let mut prefix = format!(
            "dotnet {}",
            words
                .iter()
                .skip(1)
                .map(|w| Self::quote(w))
                .collect::<Vec<_>>()
                .join(" ")
        );
        if words.len() > 1 {
            prefix.push(' ');
        }
        let command = format!("{prefix}{word}");
        let place = folder
            .map(str::to_string)
            .or_else(|| {
                std::env::current_dir()
                    .ok()
                    .map(|d| d.to_string_lossy().into_owned())
            })
            .unwrap_or_default();
        let key = format!("{place}\n{command}");
        let base_key = format!("{place}\n{prefix}");
        {
            let mut latest = lock(&self.latest);
            if latest.len() >= 64 {
                latest.clear();
            }
            latest.insert(place.clone(), key.clone());
        }

        let (exact, answer) = {
            let answers = lock(&self.answers);
            let exact = answers.get(&key).cloned();
            let answer = exact.clone().or_else(|| {
                if word.is_empty() {
                    None
                } else {
                    answers.get(&base_key).cloned()
                }
            });
            (exact, answer)
        };
        if exact.as_ref().is_none_or(|e| e.at.elapsed() > Self::FRESH)
            && lock(&self.pending).insert(key.clone())
        {
            let this = self.clone();
            let (learn_key, learn_place) = (key.clone(), place.clone());
            if !self.runner.spawn(Box::new(move || {
                this.learn(&learn_key, &command, &learn_place)
            })) {
                lock(&self.pending).remove(&key);
            }
        }

        let mut path: Vec<String> = Vec::new();
        for token in words.iter().skip(1) {
            if path.len() >= 2 {
                break;
            }
            if !token.starts_with('-') {
                path.push(token.clone());
            }
        }

        let lower_word = word.to_lowercase();
        let mut results = Vec::new();
        for value in answer.iter().flat_map(|a| a.values.iter()) {
            let lowered = value.to_lowercase();
            if !lowered.starts_with(&lower_word) || lowered == lower_word {
                continue;
            }
            let (description, kind) = describe_tool_token("dotnet", &path, value);
            results.push(ToolCompletion {
                text: value.clone(),
                folder: false,
                command: kind == SuggestionKind::Subcommand,
                note: Some(description.unwrap_or_else(|| ".NET SDK".to_string())),
                kind,
            });
        }
        results
    }

    fn learn(&self, key: &str, command: &str, place: &str) {
        // Typing goes on, a moment later only the last word asked is worth asking
        std::thread::sleep(Duration::from_millis(150));
        while self.running.fetch_add(1, Ordering::AcqRel) >= Self::SLOTS {
            self.running.fetch_sub(1, Ordering::AcqRel);
            std::thread::sleep(Duration::from_millis(20));
        }
        let stale = lock(&self.latest)
            .get(place)
            .is_none_or(|latest| latest != key);
        let output = if stale {
            None
        } else {
            query_dotnet(self.runner.as_ref(), command, place)
        };
        self.running.fetch_sub(1, Ordering::AcqRel);
        if stale {
            lock(&self.pending).remove(key);
            return;
        }

        let mut values: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for line in output.as_deref().unwrap_or_default().split('\n') {
            let value = line.trim();
            if !value.is_empty()
                && !value.chars().any(char::is_control)
                && seen.insert(value.to_lowercase())
            {
                values.push(value.to_string());
                if values.len() >= 128 {
                    break;
                }
            }
        }
        {
            let mut answers = lock(&self.answers);
            if answers.len() >= 128 {
                answers.clear();
            }
            answers.insert(
                key.to_string(),
                Arc::new(DotnetAnswer {
                    values,
                    at: Instant::now(),
                }),
            );
        }
        lock(&self.pending).remove(key);
        self.version.fetch_add(1, Ordering::AcqRel);
    }
}

fn dotnet_spec(arguments: Vec<String>, folder: &str) -> RunSpec {
    RunSpec {
        tool: "dotnet".to_string(),
        arguments,
        folder: Some(folder.to_string()),
        timeout: DOTNET_TIMEOUT,
        require_success: true,
        combined: false,
        environment: vec![
            ("DOTNET_NOLOGO".to_string(), "1".to_string()),
            (
                "DOTNET_SKIP_FIRST_TIME_EXPERIENCE".to_string(),
                "1".to_string(),
            ),
        ],
    }
}

fn query_dotnet(runner: &dyn ToolRunner, command: &str, folder: &str) -> Option<String> {
    if command.len() > 8192 || command.contains(['\r', '\n', '\0']) || !runner.exists("dotnet") {
        return None;
    }
    let result = runner.run(&dotnet_spec(
        vec![
            "complete".into(),
            "--position".into(),
            command.chars().count().to_string(),
            command.into(),
        ],
        folder,
    ));
    project_frameworks(runner, command, folder).or(result)
}

fn escape_property(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace(';', "%3B")
        .replace(',', "%2C")
}

// The value of `"name": "..."` in msbuild's JSON, for the two properties it prints
fn json_string(json: &str, name: &str) -> Option<String> {
    let at = json.find(&format!("\"{name}\""))? + name.len() + 2;
    let rest = json[at..]
        .trim_start()
        .strip_prefix(':')?
        .trim_start()
        .strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

/// The target frameworks of the project a `dotnet build -f ` is for, `None` when it is not that.
fn project_frameworks(runner: &dyn ToolRunner, command: &str, folder: &str) -> Option<String> {
    let words = super::shell::command_words(command, command.chars().count());
    if words.len() < 4
        || !matches!(
            words[1].as_str(),
            "build" | "test" | "run" | "publish" | "pack"
        )
    {
        return None;
    }
    let option = words
        .iter()
        .rposition(|w| w == "--framework" || w == "-f")?;
    if option < words.len() - 2 {
        return None;
    }
    let (mut configuration, mut runtime): (Option<String>, Option<String>) = (None, None);
    let mut i = 2;
    while i < option {
        let w = words[i].as_str();
        if (w == "--configuration" || w == "-c") && i + 1 < option {
            i += 1;
            configuration = Some(words[i].clone());
        } else if let Some(value) = w.strip_prefix("--configuration=") {
            configuration = Some(value.to_string());
        } else if (w == "--runtime" || w == "-r") && i + 1 < option {
            i += 1;
            runtime = Some(words[i].clone());
        } else if let Some(value) = w.strip_prefix("--runtime=") {
            runtime = Some(value.to_string());
        }
        i += 1;
    }

    let mut project: Option<String> = None;
    let mut i = 2;
    while i < option {
        let w = words[i].as_str();
        if w == "--project" && i + 1 < option {
            i += 1;
            project = Some(words[i].clone());
        } else if let Some(value) = w.strip_prefix("--project=") {
            project = Some(value.to_string());
        }
        i += 1;
    }
    let is_project = |name: &str| {
        let lower = name.to_lowercase();
        lower.ends_with(".csproj") || lower.ends_with(".fsproj") || lower.ends_with(".vbproj")
    };
    if project.is_none() {
        project = words[2..option].iter().find(|w| is_project(w)).cloned();
    }

    let place = Path::new(folder);
    let full = project.as_ref().map(|p| {
        let path = Path::new(p);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            place.join(path)
        }
    });
    let project_folder = match &full {
        Some(path) if path.is_dir() => Some(path.clone()),
        None if configuration.is_some() || runtime.is_some() => Some(place.to_path_buf()),
        _ => None,
    };
    let project = if let Some(dir) = project_folder {
        let projects: Vec<PathBuf> = std::fs::read_dir(dir)
            .ok()?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .is_some_and(|n| is_project(&n.to_string_lossy()))
            })
            .take(2)
            .collect();
        if projects.len() != 1 {
            return None;
        }
        projects.into_iter().next()?
    } else {
        full?
    };
    if !project.is_file() {
        return None;
    }

    let mut arguments = vec![
        "msbuild".to_string(),
        project.to_string_lossy().into_owned(),
        "-nologo".to_string(),
        "-getProperty:TargetFramework,TargetFrameworks".to_string(),
    ];
    if let Some(value) = configuration {
        arguments.push(format!(
            "-property:Configuration={}",
            escape_property(&value)
        ));
    }
    if let Some(value) = runtime {
        arguments.push(format!(
            "-property:RuntimeIdentifier={}",
            escape_property(&value)
        ));
    }
    let json = runner.run(&dotnet_spec(arguments, folder))?;
    let mut frameworks: Vec<String> = Vec::new();
    for name in ["TargetFramework", "TargetFrameworks"] {
        for part in json_string(&json, name)?
            .split(';')
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            if !frameworks
                .iter()
                .any(|known| known.eq_ignore_ascii_case(part))
            {
                frameworks.push(part.to_string());
            }
        }
    }
    Some(frameworks.join("\n"))
}

/* ------------------------------------------------------------------------------------------------
 * The words after a tool
 * ---------------------------------------------------------------------------------------------- */

/// The tools that are asked for their help unless told otherwise: well known ones whose `--help`
/// only prints. A tool off the list is never run, a script that doesn't know `--help` would do
/// whatever it does.
pub const DEFAULT_TOOLS: [&str; 38] = [
    "git",
    "dotnet",
    "npm",
    "pnpm",
    "yarn",
    "npx",
    "cargo",
    "rustup",
    "go",
    "docker",
    "podman",
    "kubectl",
    "gh",
    "pip",
    "pip3",
    "uv",
    "pytest",
    "winget",
    "choco",
    "scoop",
    "az",
    "helm",
    "terraform",
    "deno",
    "bun",
    "node",
    "python",
    "python3",
    "py",
    "cmake",
    "make",
    "ninja",
    "msbuild",
    "pwsh",
    "powershell",
    "wsl",
    "rg",
    "jq",
];

// Git's subcommands that take a branch or a tag, the ones that take a file with changes, and the
// ones whose first word is a remote and second a branch
const GIT_REFS: [&str; 21] = [
    "checkout",
    "switch",
    "merge",
    "rebase",
    "branch",
    "log",
    "diff",
    "cherry-pick",
    "reset",
    "show",
    "revert",
    "tag",
    "rev-parse",
    "rev-list",
    "range-diff",
    "worktree",
    "bisect",
    "blame",
    "describe",
    "format-patch",
    "shortlog",
];
const GIT_FILES: [&str; 10] = [
    "add", "restore", "rm", "mv", "diff", "checkout", "stage", "commit", "blame", "difftool",
];
const GIT_REMOTES: [&str; 3] = ["push", "pull", "fetch"];

/// Completion for the words after a tool, its subcommands and its flags out of its own help, for
/// every tool on the list of the ones that are fine to ask. Git gets what no help says on top: its
/// branches, tags, remotes and changed files where those go.
#[derive(Clone)]
pub struct ToolCompleter {
    tools: HashSet<String>,
    help: ToolHelp,
    git: GitValues,
    dotnet: DotnetCompletion,
}

impl ToolCompleter {
    /// Completes the tools of [`DEFAULT_TOOLS`], running them through `runner`.
    #[must_use]
    pub fn new(runner: Arc<dyn ToolRunner>) -> Self {
        Self::with_tools(runner, DEFAULT_TOOLS.iter().map(|t| (*t).to_string()))
    }

    #[must_use]
    pub fn with_tools(
        runner: Arc<dyn ToolRunner>,
        tools: impl IntoIterator<Item = String>,
    ) -> Self {
        Self {
            tools: tools.into_iter().map(|t| tool_name(&t)).collect(),
            help: ToolHelp::new(Arc::clone(&runner)),
            git: GitValues::new(Arc::clone(&runner)),
            dotnet: DotnetCompletion::new(runner),
        }
    }

    /// The help the completer reads, to teach it by hand.
    #[must_use]
    pub fn help(&self) -> &ToolHelp {
        &self.help
    }

    /// Goes up when something was learned that could change a list.
    #[must_use]
    pub fn version(&self) -> u64 {
        self.help.version() + self.git.version() + self.dotnet.version()
    }

    /// What fits the word being typed after a tool, best first, `None` when the command isn't a
    /// tool on the list (so the files and commands are offered as they always were). `words` is the
    /// command's words before the one being typed, the tool first.
    #[must_use]
    pub fn complete(
        &self,
        words: &[String],
        word: &str,
        folder: Option<&str>,
    ) -> Option<Vec<ToolCompletion>> {
        let tool = words.first()?;
        let name = tool_name(tool);
        if !self.tools.contains(&name) {
            return None;
        }
        if name == "dotnet" {
            return Some(self.complete_dotnet(words, word, folder));
        }
        let is_git = name == "git";

        // Down the subcommands that were typed, as far as they are subcommands, the rest are what they're given
        let mut path: Vec<String> = Vec::new();
        let mut given: Vec<String> = Vec::new();
        let mut topic = self.help.topic(tool, &path);
        // The nearest topic up the path that has flags: git stash's help has every one of its subcommands' flags in it
        let mut flagged = topic.clone().filter(|t| !t.flags.is_empty());
        for typed in words.iter().skip(1) {
            if typed.starts_with('-') {
                continue;
            }
            if given.is_empty()
                && path.len() < ToolHelp::DEEPEST
                && topic.as_ref().is_some_and(|t| t.has_subcommand(typed))
            {
                path.push(typed.clone());
                topic = self.help.topic(tool, &path);
                if let Some(t) = topic.as_ref().filter(|t| !t.flags.is_empty()) {
                    flagged = Some(Arc::clone(t));
                }
                continue;
            }
            given.push(typed.clone());
        }

        let mut found: Vec<ToolCompletion> = Vec::new();
        let has_learned = topic
            .as_ref()
            .is_some_and(|t| !t.subcommands.is_empty() || !t.flags.is_empty())
            || flagged.is_some();

        let note_for = |note: &Option<String>, item: &str| -> Option<String> {
            match note {
                Some(n) if !n.trim().is_empty() => Some(n.clone()),
                _ => describe_tool_token(&name, &path, item).0,
            }
        };

        if word.starts_with('-') {
            let flags = topic
                .as_ref()
                .filter(|t| !t.flags.is_empty())
                .or(flagged.as_ref())
                .map(|t| t.flags.as_slice())
                .unwrap_or_default();
            if flags.is_empty() {
                found.extend(complete_for_tool(words, word));
            } else {
                for flag in flags {
                    if flag.name.starts_with(word) && flag.name != word {
                        found.push(ToolCompletion {
                            text: flag.name.clone(),
                            folder: false,
                            command: false,
                            note: note_for(&flag.note, &flag.name),
                            kind: SuggestionKind::Flag,
                        });
                    }
                }
            }
            return Some(found);
        }

        let lower_word = word.to_lowercase();
        if has_learned {
            if given.is_empty() {
                if let Some(topic) = &topic {
                    for sub in &topic.subcommands {
                        let lowered = sub.name.to_lowercase();
                        if lowered.starts_with(&lower_word) && lowered != lower_word {
                            found.push(ToolCompletion {
                                text: sub.name.clone(),
                                folder: false,
                                command: true,
                                note: note_for(&sub.note, &sub.name),
                                kind: SuggestionKind::Subcommand,
                            });
                        }
                    }
                }
            }
            // A leaf subcommand on a trailing space (`git commit `): the curated flags and values
            if found.is_empty() && word.is_empty() {
                found.extend(complete_for_tool(words, word));
            }
        } else {
            // Instant curated specs while --help loads in the background, or if it timed out
            found.extend(complete_for_tool(words, word));
        }

        if is_git {
            // When help hasn't loaded yet, the subcommand path comes from the words so refs and files still resolve
            let git_path: Vec<String> = if path.is_empty() {
                subcommand_path(words)
            } else {
                path.clone()
            };
            let position = if path.is_empty() {
                (words.len() - 1).saturating_sub(git_path.len())
            } else {
                given.len()
            };
            if !git_path.is_empty() {
                self.add_git_values(&git_path, position, word, folder, &mut found);
            }
        }
        Some(found)
    }

    fn complete_dotnet(
        &self,
        words: &[String],
        word: &str,
        folder: Option<&str>,
    ) -> Vec<ToolCompletion> {
        let live = self.dotnet.complete(words, word, folder);
        let curated = complete_for_tool(words, word);
        let mut merged: Vec<ToolCompletion> = Vec::with_capacity(curated.len() + live.len());
        let mut seen: HashSet<String> = HashSet::new();

        // Curated subcommands, flags and values come first with real descriptions and kinds
        for item in curated {
            if seen.insert(item.text.to_lowercase()) {
                merged.push(item);
            }
        }

        // The live `dotnet complete` and MSBuild framework items go after, the subcommands and values
        // ahead of global flags unless a dash or a slash was typed
        let wants_flag = word.starts_with('-') || word.starts_with('/');
        let mut deferred: Vec<ToolCompletion> = Vec::new();
        for item in live {
            if !seen.insert(item.text.to_lowercase()) {
                continue;
            }
            let is_flag = item.text.starts_with('-') || item.text.starts_with('/');
            if is_flag && !wants_flag && words.len() == 1 {
                deferred.push(item);
            } else {
                merged.push(item);
            }
        }
        merged.extend(deferred);
        merged
    }

    fn add_git_values(
        &self,
        path: &[String],
        position: usize,
        word: &str,
        folder: Option<&str>,
        found: &mut Vec<ToolCompletion>,
    ) {
        let Some(repository) = self.git.of(folder) else {
            return;
        };
        let subcommand = path[0].as_str();
        let changed: HashSet<String> = repository
            .changed
            .iter()
            .map(|c| c.to_lowercase())
            .collect();
        let remotes: HashSet<String> = repository
            .remotes
            .iter()
            .map(|c| c.to_lowercase())
            .collect();

        let mut values: Vec<&String> = Vec::new();
        if GIT_REMOTES.contains(&subcommand) {
            if position == 0 {
                values.extend(repository.remotes.iter());
            } else {
                values.extend(repository.refs.iter().filter(|name| !name.contains('/')));
            }
        } else if subcommand == "remote" && (path.len() > 1 || position >= 1) {
            // git remote remove origin, git remote rename origin upstream
            values.extend(repository.remotes.iter());
        } else {
            if GIT_FILES.contains(&subcommand) {
                values.extend(repository.changed.iter());
            }
            if GIT_REFS.contains(&subcommand) {
                values.extend(repository.refs.iter());
            }
        }

        let mut seen: HashSet<String> = found.iter().map(|item| item.text.clone()).collect();
        let lower_word = word.to_lowercase();
        for value in values {
            if value.to_lowercase().starts_with(&lower_word)
                && value != word
                && seen.insert(value.clone())
            {
                let lowered = value.to_lowercase();
                let is_changed = changed.contains(&lowered);
                let is_remote = !is_changed && remotes.contains(&lowered);
                found.push(ToolCompletion {
                    text: value.clone(),
                    folder: false,
                    command: false,
                    note: Some(
                        if is_changed {
                            "changed"
                        } else if is_remote {
                            "remote"
                        } else {
                            "branch"
                        }
                        .to_string(),
                    ),
                    kind: if is_changed {
                        SuggestionKind::Path
                    } else {
                        SuggestionKind::Value
                    },
                });
            }
        }
    }
}

fn subcommand_path(words: &[String]) -> Vec<String> {
    words
        .iter()
        .skip(1)
        .filter(|w| !w.starts_with('-'))
        .take(2)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIT_HELP: &str = "usage: git stash list [<log-options>]\n   or: git stash pop [--index]\n\nstart a working area (see also: git help tutorial)\n   clone     Clone a repository into a new directory\n   init      Create an empty Git repository\n\nOptions:\n  -v, --verbose   Be verbose\n  --[no-]verify   Bypass hooks\n  --message=<msg>  Commit message\n";

    #[test]
    fn parses_flags_and_usage_subcommands() {
        let topic = parse_help(GIT_HELP, "git stash");
        assert!(topic.has_subcommand("list") && topic.has_subcommand("pop"));
        let flags: Vec<_> = topic.flags.iter().map(|f| f.name.as_str()).collect();
        assert!(flags.contains(&"-v") && flags.contains(&"--verbose"));
        assert!(flags.contains(&"--verify") && flags.contains(&"--no-verify"));
        assert!(flags.contains(&"--message="));
        assert_eq!(
            topic
                .flags
                .iter()
                .find(|f| f.name == "--verbose")
                .and_then(|f| f.note.as_deref()),
            Some("Be verbose")
        );
    }

    #[test]
    fn parses_command_sections() {
        let help = "Commands:\n  build, b    Compile the package\n  run         Run it\n    wrapped help words\n";
        let topic = parse_help(help, "tool");
        let names: Vec<_> = topic.subcommands.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["build", "run"]);
    }

    #[test]
    fn changed_files_reads_porcelain() {
        let files = changed_files(Some(" M src/a.rs\nR  old.rs -> \"new one.rs\"\n?? b.txt\n"));
        assert_eq!(files, ["src/a.rs", "new one.rs", "b.txt"]);
    }

    #[test]
    fn only_plain_words_are_run() {
        assert!(
            is_safe_argument("--help")
                && is_safe_argument("for-each-ref")
                && is_safe_argument("-h")
        );
        assert!(!is_safe_argument("a;b") && !is_safe_argument("$(x)") && !is_safe_argument(""));
    }

    struct Never;
    impl ToolRunner for Never {
        fn run(&self, _: &RunSpec) -> Option<String> {
            None
        }
        fn exists(&self, _: &str) -> bool {
            false
        }
        fn spawn(&self, _: Box<dyn FnOnce() + Send>) -> bool {
            false
        }
    }

    #[test]
    fn a_tool_nothing_can_learn_falls_back_to_the_curated_specs() {
        let completer = ToolCompleter::new(Arc::new(Never));
        let words = vec!["git".to_string()];
        let found = completer.complete(&words, "sta", None).unwrap();
        assert!(found.iter().any(|c| c.text == "status"));
        assert!(
            completer
                .complete(&["notepad".to_string()], "", None)
                .is_none()
        );
    }
}
