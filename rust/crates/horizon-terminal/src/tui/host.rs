//! Reusable, deny-by-default local host adapter for [`TerminalTui`](super::TerminalTui).
//!
//! Nothing runs unless the caller opts in explicitly:
//! - filesystem listing is confined to `root` and excludes symlinks/junctions escaping `root`;
//! - process execution is disabled unless [`GitHostConfig`] is provided, and even then only
//!   invokes the configured `git` binary directly (no shell, no hooks, no repo/user/system config,
//!   no network/remotes) with a strict subcommand/argument allowlist (staging/unstaging is a
//!   separate opt-in);
//! - process listing is disabled unless [`LocalTuiHost::with_self_process_only`] is enabled,
//!   and only exposes the current process's own pid and executable stem (no OS process enumeration);
//! - process termination (`kill`) is always refused.
//!
//! On `wasm32` targets all local capabilities safely return empty/unavailable results.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{TuiEntry, TuiHost, TuiProcess, TuiRun};

const DEFAULT_GIT_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_MAX_OUTPUT_BYTES: usize = 1024 * 1024;
#[cfg(not(target_arch = "wasm32"))]
const MAX_LISTED_FILES: usize = 5000;

/// Explicit opt-in configuration for safe local `git` execution from `git.hor`.
#[derive(Clone, Debug)]
pub struct GitHostConfig {
    /// Absolute path to an installed `git` executable.
    pub executable: PathBuf,
    /// Allow `git add -- <path>` and `git restore --staged -- <path>` for confined relative paths.
    /// Defaults to `false` (read-only `status`/`log`/`show` only).
    pub allow_stage: bool,
    /// Per-command wall-clock limit before terminating the child.
    pub timeout: Duration,
    /// Maximum bytes captured from each of stdout and stderr.
    pub max_output_bytes: usize,
    /// Optional isolated scratch directory assigned to child `HOME`/`USERPROFILE`/`APPDATA`/
    /// `LOCALAPPDATA`/`XDG_CONFIG_HOME`/`TMP`/`TEMP` so real user profiles are never touched.
    pub scratch_home: Option<PathBuf>,
}

impl GitHostConfig {
    /// Read-only safe git configuration using `executable` (`allow_stage = false`).
    #[must_use]
    pub fn read_only(executable: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
            allow_stage: false,
            timeout: DEFAULT_GIT_TIMEOUT,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            scratch_home: None,
        }
    }

    #[must_use]
    pub fn with_stage(mut self, allow: bool) -> Self {
        self.allow_stage = allow;
        self
    }

    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    #[must_use]
    pub fn with_max_output_bytes(mut self, max_bytes: usize) -> Self {
        self.max_output_bytes = max_bytes;
        self
    }

    #[must_use]
    pub fn with_scratch_home(mut self, dir: impl Into<PathBuf>) -> Self {
        self.scratch_home = Some(dir.into());
        self
    }
}

/// Callback signatures for optional UI handoffs (`open`, `type_text`, `say`) and process snapshots.
type OpenHook = Box<dyn FnMut(&str, i64)>;
type TextHook = Box<dyn FnMut(&str)>;
type ProcessHook = Box<dyn FnMut() -> Vec<TuiProcess>>;

/// Capability-scoped local [`TuiHost`] adapter rooted at a single directory.
///
/// All capabilities default to denied (`files` off, `git` off, `processes` off, `kill` always false).
pub struct LocalTuiHost {
    root: PathBuf,
    allow_files: bool,
    git: Option<GitHostConfig>,
    process_lister: Option<ProcessHook>,
    on_open: Option<OpenHook>,
    on_type: Option<TextHook>,
    on_say: Option<TextHook>,
}

impl LocalTuiHost {
    /// Creates a host confined to `root` with every capability denied.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            allow_files: false,
            git: None,
            process_lister: None,
            on_open: None,
            on_type: None,
            on_say: None,
        }
    }

    /// Enables directory listing strictly inside `root` (escaping symlinks/junctions excluded).
    #[must_use]
    pub fn with_files(mut self, allow: bool) -> Self {
        self.allow_files = allow;
        self
    }

    /// Enables safe direct `git` execution according to `config`.
    #[must_use]
    pub fn with_git(mut self, config: GitHostConfig) -> Self {
        self.git = Some(config);
        self
    }

    /// Enables `processes()` returning only the current process's own pid and executable name,
    /// with `memory: None` and `threads: None` (no fabricated metrics, no OS process enumeration).
    #[must_use]
    pub fn with_self_process_only(mut self, allow: bool) -> Self {
        self.process_lister = if allow {
            #[cfg(not(target_arch = "wasm32"))]
            {
                Some(Box::new(|| vec![self_process_entry()]))
            }
            #[cfg(target_arch = "wasm32")]
            {
                Some(Box::new(Vec::new))
            }
        } else {
            None
        };
        self
    }

    /// Enables `processes()` backed by a caller-supplied snapshot callback so hosts with real
    /// measurements can expose them without giving the TUI ambient OS enumeration. `kill` stays denied.
    #[must_use]
    pub fn with_processes(mut self, lister: impl FnMut() -> Vec<TuiProcess> + 'static) -> Self {
        self.process_lister = Some(Box::new(lister));
        self
    }

    #[must_use]
    pub fn with_on_open(mut self, hook: impl FnMut(&str, i64) + 'static) -> Self {
        self.on_open = Some(Box::new(hook));
        self
    }

    #[must_use]
    pub fn with_on_type(mut self, hook: impl FnMut(&str) + 'static) -> Self {
        self.on_type = Some(Box::new(hook));
        self
    }

    #[must_use]
    pub fn with_on_say(mut self, hook: impl FnMut(&str) + 'static) -> Self {
        self.on_say = Some(Box::new(hook));
        self
    }

    /// The configured root folder.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }
}

/// Returns a [`TuiProcess`] describing only the current process (no OS process enumeration).
///
/// `memory` and `threads` are `None` because portable `std` does not measure working-set
/// memory or thread counts without unsafe OS queries. Callers with real measurements should
/// supply them via [`LocalTuiHost::with_processes`].
#[must_use]
pub fn self_process_entry() -> TuiProcess {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let name = std::env::current_exe()
            .ok()
            .and_then(|path| {
                path.file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
            })
            .filter(|stem| !stem.is_empty())
            .unwrap_or_else(|| "current".to_owned());
        TuiProcess {
            pid: std::process::id(),
            name,
            memory: None,
            threads: None,
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        TuiProcess {
            pid: 0,
            name: "wasm".to_owned(),
            memory: None,
            threads: None,
        }
    }
}

/// One parsed file change entry from `git status --porcelain=v1 -b`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PorcelainChange {
    pub staged: char,
    pub changed: char,
    pub path: String,
    pub from: Option<String>,
}

/// Parsed output of `git status --porcelain=v1 -b`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PorcelainStatus {
    pub branch: String,
    pub changes: Vec<PorcelainChange>,
}

/// Parses `git status --porcelain=v1 -b` output with Git C-quoting and rename/copy handling.
///
/// Quotes are stripped only when Git wrapped a path in C-quoted syntax (`"..."`), preserving
/// literal quotes inside filenames (`\"`) and leaving unquoted paths untouched. Multi-byte
/// octal escapes (e.g. `\303\251`) are decoded as raw UTF-8 bytes.
#[must_use]
pub fn parse_porcelain_status(output: &str) -> PorcelainStatus {
    let mut branch = String::new();
    let mut changes = Vec::new();
    for raw_line in output.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some(rest) = line.strip_prefix("## ") {
            branch = rest.to_owned();
            continue;
        }
        let mut chars = line.chars();
        let (Some(staged), Some(changed), Some(' ')) = (chars.next(), chars.next(), chars.next())
        else {
            continue;
        };
        let rest = chars.as_str();
        if rest.is_empty() {
            continue;
        }
        let is_rename_or_copy = matches!(staged, 'R' | 'C') || matches!(changed, 'R' | 'C');
        let (from, path) = if is_rename_or_copy {
            parse_rename_paths(rest)
        } else {
            (None, decode_porcelain_token(rest))
        };
        changes.push(PorcelainChange {
            staged,
            changed,
            path,
            from,
        });
    }
    PorcelainStatus { branch, changes }
}

fn parse_rename_paths(rest: &str) -> (Option<String>, String) {
    if rest.starts_with('"') {
        if let Some((first, after)) = parse_c_quoted_prefix(rest) {
            if let Some(second) = after.strip_prefix(" -> ") {
                return (Some(first), decode_porcelain_token(second));
            }
            return (None, first);
        }
    }
    if let Some((first, second)) = rest.split_once(" -> ") {
        return (Some(first.to_owned()), decode_porcelain_token(second));
    }
    (None, rest.to_owned())
}

fn decode_porcelain_token(raw: &str) -> String {
    if raw.starts_with('"') {
        if let Some((decoded, after)) = parse_c_quoted_prefix(raw) {
            if after.is_empty() {
                return decoded;
            }
        }
    }
    raw.to_owned()
}

/// Parses a leading Git C-quoted string (`"..."`), returning `(decoded, remaining)`.
/// Returns `None` if no valid closing quote exists.
fn parse_c_quoted_prefix(input: &str) -> Option<(String, &str)> {
    let bytes = input.as_bytes();
    if bytes.first() != Some(&b'"') {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 1usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            return Some((String::from_utf8_lossy(&out).into_owned(), &input[i + 1..]));
        }
        if b == b'\\' {
            i += 1;
            let esc = *bytes.get(i)?;
            match esc {
                b'\\' => out.push(b'\\'),
                b'"' => out.push(b'"'),
                b'a' => out.push(0x07),
                b'b' => out.push(0x08),
                b'f' => out.push(0x0c),
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                b'v' => out.push(0x0b),
                b'0'..=b'7' => {
                    let b1 = *bytes.get(i + 1)?;
                    let b2 = *bytes.get(i + 2)?;
                    if !matches!(b1, b'0'..=b'7') || !matches!(b2, b'0'..=b'7') {
                        return None;
                    }
                    let val = u16::from(esc - b'0') * 64
                        + u16::from(b1 - b'0') * 8
                        + u16::from(b2 - b'0');
                    if val > 255 {
                        return None;
                    }
                    out.push(val as u8);
                    i += 2;
                }
                other => out.push(other),
            }
        } else {
            out.push(b);
        }
        i += 1;
    }
    None
}

impl TuiHost for LocalTuiHost {
    fn open(&mut self, path: &str, line: i64) {
        if let Some(hook) = &mut self.on_open {
            hook(path, line);
        }
    }

    fn type_text(&mut self, text: &str) {
        if let Some(hook) = &mut self.on_type {
            hook(text);
        }
    }

    fn say(&mut self, text: &str) {
        if let Some(hook) = &mut self.on_say {
            hook(text);
        }
    }

    fn folder(&self) -> String {
        display_path(&self.root)
    }

    fn files(&mut self, folder: &str) -> Vec<TuiEntry> {
        if !self.allow_files {
            return Vec::new();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            native::list_files(&self.root, folder)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = folder;
            Vec::new()
        }
    }

    fn run(&mut self, program: &str, arguments: &[String], folder: Option<&str>) -> TuiRun {
        let Some(config) = &self.git else {
            return TuiRun::unavailable();
        };
        if program != "git" {
            return denied("only git is permitted by this host");
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            native::run_git(&self.root, config, arguments, folder)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (config, arguments, folder);
            TuiRun::unavailable()
        }
    }

    fn processes(&mut self) -> Vec<TuiProcess> {
        match &mut self.process_lister {
            Some(lister) => lister(),
            None => Vec::new(),
        }
    }

    fn kill(&mut self, _pid: u32) -> bool {
        // Process termination is always denied by LocalTuiHost.
        false
    }
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn denied(message: &str) -> TuiRun {
    TuiRun {
        code: -1,
        output: String::new(),
        errors: message.to_owned(),
    }
}

fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    #[cfg(windows)]
    {
        if let Some(stripped) = text.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{stripped}");
        }
        if let Some(stripped) = text.strip_prefix(r"\\?\") {
            return stripped.to_owned();
        }
    }
    text.into_owned()
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::fs;
    use std::io::Read;
    use std::path::{Component, Path, PathBuf};
    use std::process::Stdio;
    use std::thread;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use super::{GitHostConfig, MAX_LISTED_FILES, TuiEntry, TuiRun, denied, display_path};

    fn canonical_root(root: &Path) -> Option<PathBuf> {
        if root.as_os_str().is_empty() {
            return None;
        }
        fs::canonicalize(root).ok()
    }

    fn contains_nul(text: &str) -> bool {
        text.bytes().any(|b| b == 0)
    }

    /// Resolves `requested` as a directory strictly inside `canonical_root`, rejecting
    /// empty/NUL inputs, `..` escapes, and symlinks or junctions pointing outside `root`.
    fn resolve_confined_dir(canon_root: &Path, requested: &str) -> Option<PathBuf> {
        if requested.is_empty() || contains_nul(requested) {
            return None;
        }
        let req = Path::new(requested);
        let candidate = if req.is_absolute() {
            req.to_path_buf()
        } else {
            canon_root.join(req)
        };
        let resolved = fs::canonicalize(candidate).ok()?;
        if !resolved.starts_with(canon_root) || !resolved.is_dir() {
            return None;
        }
        Some(resolved)
    }

    pub(super) fn list_files(root: &Path, folder: &str) -> Vec<TuiEntry> {
        let Some(canon_root) = canonical_root(root) else {
            return Vec::new();
        };
        let Some(dir) = resolve_confined_dir(&canon_root, folder) else {
            return Vec::new();
        };
        let Ok(read_dir) = fs::read_dir(&dir) else {
            return Vec::new();
        };
        let display_dir = PathBuf::from(display_path(&dir));
        let mut out = Vec::new();
        for item in read_dir.flatten() {
            if out.len() >= MAX_LISTED_FILES {
                break;
            }
            let entry_path = item.path();
            // Reject symlinks/junctions whose real target escapes the confined root (or is dangling outside it).
            let Ok(resolved) = fs::canonicalize(&entry_path) else {
                continue;
            };
            if !resolved.starts_with(&canon_root) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&entry_path) else {
                continue;
            };
            let target_meta = if meta.file_type().is_symlink() {
                let Ok(tm) = fs::metadata(&resolved) else {
                    continue;
                };
                tm
            } else {
                meta
            };
            let name = item.file_name().to_string_lossy().into_owned();
            let hidden = is_hidden(&name, &target_meta);
            let is_dir = target_meta.is_dir();
            let size = if is_dir { 0 } else { target_meta.len() };
            let modified = target_meta
                .modified()
                .ok()
                .map(format_utc_minute)
                .unwrap_or_default();
            out.push(TuiEntry {
                path: display_path(&display_dir.join(&name)),
                name,
                folder: is_dir,
                size,
                modified,
                hidden,
            });
        }
        out
    }

    fn is_hidden(name: &str, meta: &fs::Metadata) -> bool {
        if name.starts_with('.') {
            return true;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
            if meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0 {
                return true;
            }
        }
        let _ = meta;
        false
    }

    /// Formats a `SystemTime` as UTC `YYYY-MM-DD HH:MM` without external dependencies.
    fn format_utc_minute(time: SystemTime) -> String {
        let secs = match time.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_secs(),
            Err(_) => return String::new(),
        };
        let total_minutes = secs / 60;
        let minute = total_minutes % 60;
        let total_hours = total_minutes / 60;
        let hour = total_hours % 24;
        let days = (total_hours / 24) as i64;
        // Howard Hinnant's civil_from_days algorithm.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097) as u64;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let y = yoe as i64 + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = if m <= 2 { y + 1 } else { y };
        format!("{year:04}-{m:02}-{d:02} {hour:02}:{minute:02}")
    }

    enum AllowedGit {
        Status,
        Log { count: u32 },
        Show { rev: String },
        Add { path: String },
        RestoreStaged { path: String },
    }

    fn validate_git_args(
        args: &[String],
        canon_root: &Path,
        cwd: &Path,
        allow_stage: bool,
    ) -> Result<AllowedGit, &'static str> {
        let Some((sub, rest)) = args.split_first() else {
            return Err("missing git subcommand");
        };
        match sub.as_str() {
            "status" if rest == ["--porcelain=v1", "-b"] => Ok(AllowedGit::Status),
            "log" if rest.len() == 4
                && rest[0] == "--oneline"
                && rest[1] == "--decorate"
                && rest[2] == "-n" =>
            {
                let count = rest[3]
                    .parse::<u32>()
                    .ok()
                    .filter(|n| (1..=300).contains(n))
                    .ok_or("git log count must be between 1 and 300")?;
                Ok(AllowedGit::Log { count })
            }
            "show" if rest.len() == 3
                && rest[0] == "--stat"
                && rest[1] == "--format=%h %an, %ar%n%n%s%n" =>
            {
                let rev = &rest[2];
                if !(4..=64).contains(&rev.len())
                    || !rev.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err("git show accepts only a hex commit id");
                }
                Ok(AllowedGit::Show { rev: rev.clone() })
            }
            "add" if rest.len() == 2 && rest[0] == "--" => {
                if !allow_stage {
                    return Err("git staging is disabled by this host");
                }
                let path = validate_repo_rel_path(&rest[1], canon_root, cwd)?;
                Ok(AllowedGit::Add { path })
            }
            "restore" if rest.len() == 3 && rest[0] == "--staged" && rest[1] == "--" => {
                if !allow_stage {
                    return Err("git unstaging is disabled by this host");
                }
                let path = validate_repo_rel_path(&rest[2], canon_root, cwd)?;
                Ok(AllowedGit::RestoreStaged { path })
            }
            _ => Err("git subcommand or arguments are not allowed"),
        }
    }

    fn validate_repo_rel_path(
        raw: &str,
        canon_root: &Path,
        cwd: &Path,
    ) -> Result<String, &'static str> {
        if raw.is_empty() || contains_nul(raw) {
            return Err("invalid path");
        }
        let path = Path::new(raw);
        if path.is_absolute() {
            return Err("git path must be relative");
        }
        for comp in path.components() {
            match comp {
                Component::Normal(_) | Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err("git path escapes repository root");
                }
            }
        }
        let joined = cwd.join(path);
        // Check target if present, otherwise nearest existing ancestor, against canon_root.
        let mut probe = joined.as_path();
        while !probe.exists() {
            probe = probe
                .parent()
                .ok_or("git path escapes repository root")?;
        }
        let resolved = fs::canonicalize(probe).map_err(|_| "git path could not be resolved")?;
        if !resolved.starts_with(canon_root) {
            return Err("git path escapes repository root");
        }
        Ok(raw.to_owned())
    }

    fn null_device() -> &'static str {
        if cfg!(windows) { "NUL" } else { "/dev/null" }
    }

    fn read_capped(mut reader: impl Read + Send + 'static, cap: usize) -> thread::JoinHandle<Vec<u8>> {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            while buf.len() < cap {
                let want = chunk.len().min(cap - buf.len());
                match reader.read(&mut chunk[..want]) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                }
            }
            // Drain any remaining bytes so child never blocks writing to a full pipe.
            let mut sink = [0u8; 4096];
            while let Ok(n) = reader.read(&mut sink) {
                if n == 0 {
                    break;
                }
            }
            buf
        })
    }

    pub(super) fn run_git(
        root: &Path,
        config: &GitHostConfig,
        arguments: &[String],
        folder: Option<&str>,
    ) -> TuiRun {
        let Some(canon_root) = canonical_root(root) else {
            return denied("host root folder is unavailable");
        };
        let cwd = match folder {
            Some(dir) => match resolve_confined_dir(&canon_root, dir) {
                Some(resolved) => resolved,
                None => return denied("git folder is outside the allowed root"),
            },
            None => canon_root.clone(),
        };
        let allowed = match validate_git_args(arguments, &canon_root, &cwd, config.allow_stage) {
            Ok(allowed) => allowed,
            Err(reason) => return denied(reason),
        };
        if !config.executable.is_file() {
            return denied("configured git executable was not found");
        }

        let mut cmd = horizon_tooling::process::hidden(&config.executable);
        for var in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_PREFIX",
            "GIT_NAMESPACE",
            "GIT_EXEC_PATH",
            "GIT_CEILING_DIRECTORIES",
            "GIT_CONFIG",
            "GIT_CONFIG_PARAMETERS",
            "GIT_SSH",
            "GIT_SSH_COMMAND",
            "GIT_EXTERNAL_DIFF",
            "GIT_PAGER",
            "GIT_EDITOR",
        ] {
            cmd.env_remove(var);
        }
        cmd.current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", null_device())
            .env("GIT_CONFIG_COUNT", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "")
            .env("GCM_INTERACTIVE", "never")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .arg("-c")
            .arg(format!("core.hooksPath={}", null_device()))
            .arg("-c")
            .arg("core.fsmonitor=false")
            .arg("-c")
            .arg("core.pager=cat")
            .arg("-c")
            .arg("core.quotepath=false")
            .arg("-c")
            .arg("diff.external=")
            .arg("-c")
            .arg("core.sshCommand=false")
            .arg("-c")
            .arg("core.editor=false")
            .arg("-c")
            .arg("commit.gpgsign=false")
            .arg("-c")
            .arg("gc.auto=0")
            .arg("-c")
            .arg("protocol.allow=never")
            .arg("-c")
            .arg("core.autocrlf=false");

        if let Some(scratch) = &config.scratch_home {
            cmd.env("HOME", scratch)
                .env("USERPROFILE", scratch)
                .env("APPDATA", scratch)
                .env("LOCALAPPDATA", scratch)
                .env("XDG_CONFIG_HOME", scratch)
                .env("TMP", scratch)
                .env("TEMP", scratch);
        }

        match &allowed {
            AllowedGit::Status => {
                cmd.args(["status", "--porcelain=v1", "-b"]);
            }
            AllowedGit::Log { count } => {
                cmd.args(["log", "--oneline", "--decorate", "-n"])
                    .arg(count.to_string());
            }
            AllowedGit::Show { rev } => {
                cmd.args(["show", "--stat", "--format=%h %an, %ar%n%n%s%n", rev]);
            }
            AllowedGit::Add { path } => {
                cmd.args(["add", "--", path]);
            }
            AllowedGit::RestoreStaged { path } => {
                cmd.args(["restore", "--staged", "--", path]);
            }
        }

        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(error) => return denied(&error.to_string()),
        };

        let out_handle = child
            .stdout
            .take()
            .map(|stdout| read_capped(stdout, config.max_output_bytes));
        let err_handle = child
            .stderr
            .take()
            .map(|stderr| read_capped(stderr, config.max_output_bytes));

        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {
                    if start.elapsed() >= config.timeout {
                        let _ = child.kill();
                        let _ = child.wait();
                        break None;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return denied(&error.to_string());
                }
            }
        };

        let output = out_handle
            .and_then(|h| h.join().ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        let errors = err_handle
            .and_then(|h| h.join().ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();

        match status {
            Some(status) => TuiRun {
                code: status.code().unwrap_or(-1),
                output,
                errors,
            },
            None => TuiRun {
                code: -1,
                output: String::new(),
                errors: format!("it took longer than {} seconds", config.timeout.as_secs()),
            },
        }
    }
}
