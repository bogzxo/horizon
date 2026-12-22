//! Where Hex's own terminal files are, and which files are the terminal's: the C# `TerminalFiles`, as pure and
//! platform-neutral decisions.
//!
//! The settings folder next to the program's exe, with `settings.hor`, `keys.hor`, `plugins/`, `history.txt` and
//! `sessions.hor` in it, or the user's folder when the exe's can't be written (`%AppData%\Hex`,
//! `~/Library/Application Support/Hex`, `~/.config/hex`). Nothing here reads the file system, makes a folder or
//! reads the environment: the answers are worked out from what the caller says is there ([`UserFolderInputs`],
//! `exists` callbacks, the text of a file), and what has to be done to the disk comes back as [`FolderStep`]s for the
//! caller to do.
//!
//! A file is the terminal's by being in the user's folder or by saying `#define dusk` at its top
//! ([`is_terminal_file`]); both are exactly the C# rules, quirks included:
//! - being in the folder is the full path starting with the folder's full path as text, so `…/Hex2/keys.hor` is in
//!   `…/Hex` (there is no separator check);
//! - the folder is compared the way the platform compares paths ([`PathRules`]): without regard to case everywhere but
//!   Linux and FreeBSD;
//! - the define is looked for line by line, each trimmed, in the first 2048 characters of the file, before any line
//!   that is not blank, a `//` comment or a `#` directive; a line that *starts* with `#define dusk` is it, whatever
//!   follows (`#define dusk_marker`).
//!
//! Paths are made full lexically ([`full_path`], what `Path.GetFullPath` does without touching the disk): separators
//! are made one kind, `.` and `..` and doubled separators are gone, a relative path is put after `cwd` when the caller
//! gives one. Not done: drive-relative `C:name`, short (8.3) names, symbolic links and `\\?\` paths.

use std::path::{Path, PathBuf};

/// `settings.hor`, in sections (see `SettingsSections`).
pub const SETTINGS: &str = "settings.hor";
pub const KEYS: &str = "keys.hor";
pub const PLUGINS: &str = "plugins";
pub const HISTORY: &str = "history.txt";
pub const SESSIONS: &str = "sessions.hor";
/// The name of the folder next to the exe.
pub const BESIDE: &str = "settings";
/// How much of the top of a file is looked at for its define, in characters (UTF-16 code units, as C# counts).
pub const HEAD_CHARS: usize = 2048;

/// How a platform writes and compares paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathRules {
    /// `\` is a separator as well as `/`, and a path can start with a drive or a share.
    pub windows: bool,
    /// Paths that differ only in case are the same path (`OrdinalIgnoreCase`).
    pub case_insensitive: bool,
}

impl PathRules {
    /// Windows: both separators, case does not matter.
    pub const WINDOWS: Self = Self {
        windows: true,
        case_insensitive: true,
    };
    /// macOS: `/`, and case does not matter (`PlatformPaths.Comparison` is `OrdinalIgnoreCase` there).
    pub const MACOS: Self = Self {
        windows: false,
        case_insensitive: true,
    };
    /// Linux and FreeBSD: `/`, and case matters.
    pub const LINUX: Self = Self {
        windows: false,
        case_insensitive: false,
    };

    /// The rules of the platform this was built for.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(windows) {
            Self::WINDOWS
        } else if cfg!(any(target_os = "linux", target_os = "freebsd")) {
            Self::LINUX
        } else {
            Self::MACOS
        }
    }

    fn separator(self) -> char {
        if self.windows { '\\' } else { '/' }
    }

    fn is_separator(self, c: char) -> bool {
        c == '/' || (self.windows && c == '\\')
    }
}

/// A path made full without the disk: relative to `cwd` (when there is one), separators one kind, no `.`, no `..`,
/// no doubled separator. A trailing separator is kept, as `GetFullPath` keeps it.
#[must_use]
pub fn full_path(path: &str, rules: PathRules, cwd: Option<&str>) -> String {
    let sep = rules.separator();
    let starts_with_separator = path.chars().next().is_some_and(|c| rules.is_separator(c));
    let text = if rules.windows {
        if windows_drive(path, rules).is_some() || is_unc(path) {
            path.to_owned()
        } else if starts_with_separator {
            // \folder is on the drive the working folder is on
            cwd.and_then(|cwd| windows_drive(&full_path(cwd, rules, None), rules).map(str::to_owned))
                .map_or_else(|| path.to_owned(), |drive| format!("{drive}{path}"))
        } else {
            after_working_folder(path, rules, cwd)
        }
    } else if starts_with_separator {
        path.to_owned()
    } else {
        after_working_folder(path, rules, cwd)
    };

    let trailing = text
        .chars()
        .next_back()
        .is_some_and(|c| rules.is_separator(c));
    let drive = windows_drive(&text, rules);
    let unc = rules.windows && is_unc(&text);

    let (root, rest): (String, &str) = if let Some(d) = drive {
        let after = &text[d.len()..];
        (format!("{d}{sep}"), after)
    } else if unc {
        // \\server\share is the root; the server and the share are kept as they are
        let body = text.trim_start_matches(|c| rules.is_separator(c));
        let mut parts = body.splitn(3, |c| rules.is_separator(c));
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        let rest = parts.next().unwrap_or("");
        (format!("{sep}{sep}{server}{sep}{share}{sep}"), rest)
    } else if text.chars().next().is_some_and(|c| rules.is_separator(c)) {
        (sep.to_string(), text.as_str())
    } else {
        (String::new(), text.as_str())
    };

    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split(|c| rules.is_separator(c)) {
        match part {
            "" | "." => {}
            ".." => {
                if !parts.is_empty() && *parts.last().unwrap() != ".." {
                    parts.pop();
                } else if root.is_empty() {
                    parts.push("..");
                }
            }
            part => parts.push(part),
        }
    }
    let mut out = root;
    out.push_str(&parts.join(&sep.to_string()));
    if trailing && !parts.is_empty() {
        out.push(sep);
    }
    out
}

// A relative path after the working folder, left relative when there is none
fn after_working_folder(path: &str, rules: PathRules, cwd: Option<&str>) -> String {
    match cwd {
        Some(cwd) => format!(
            "{}{}{path}",
            full_path(cwd, rules, None).trim_end_matches(|c| rules.is_separator(c)),
            rules.separator()
        ),
        None => path.to_owned(),
    }
}

// `C:` at the start of a Windows path, as it is written
fn windows_drive(path: &str, rules: PathRules) -> Option<&str> {
    if !rules.windows {
        return None;
    }
    let bytes = path.as_bytes();
    (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':').then(|| &path[..2])
}

fn is_unc(path: &str) -> bool {
    let mut chars = path.chars();
    matches!(
        (chars.next(), chars.next()),
        (Some('\\' | '/'), Some('\\' | '/'))
    )
}

fn starts_with(path: &str, prefix: &str, case_insensitive: bool) -> bool {
    if !case_insensitive {
        return path.starts_with(prefix);
    }
    // OrdinalIgnoreCase: every character compared by its upper case, one for one
    let mut path = path.chars();
    for expected in prefix.chars() {
        match path.next() {
            Some(c) if c == expected || upper(c) == upper(expected) => {}
            _ => return false,
        }
    }
    true
}

fn upper(c: char) -> char {
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(single), None) => single,
        _ => c,
    }
}

/// Whether a path is in the user's folder, as `IsTerminalFile` asks it: the full path starts with the full path of the
/// folder as text (see the module's notes on that).
#[must_use]
pub fn is_under_user_folder(
    path: &str,
    user_folder: &str,
    rules: PathRules,
    cwd: Option<&str>,
) -> bool {
    let full = full_path(path, rules, cwd);
    let folder = full_path(user_folder, rules, cwd);
    starts_with(&full, &folder, rules.case_insensitive)
}

/// Whether a text says `#define dusk` at its top: the lines, split at `\n` and trimmed, up to the first one that is not
/// blank, a `//` comment or a `#` directive, and one that starts with `#define dusk` is it.
#[must_use]
pub fn has_dusk_define(text: &str) -> bool {
    for line in text.split('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with("#define dusk") {
            return true;
        }
        if !trimmed.is_empty() && !trimmed.starts_with("//") && !trimmed.starts_with('#') {
            return false;
        }
    }
    false
}

/// The top of a text that a define is looked for in, [`HEAD_CHARS`] characters of it.
#[must_use]
pub fn head_of(text: &str) -> &str {
    let mut units = 0;
    for (at, c) in text.char_indices() {
        units += c.len_utf16();
        if units > HEAD_CHARS {
            return &text[..at];
        }
    }
    text
}

/// The top of a file's bytes as text: a byte order mark says UTF-8 or UTF-16 (and is not part of the text), anything
/// else is UTF-8, and what is not is what a lossy read makes of it. At most [`HEAD_CHARS`] characters.
#[must_use]
pub fn head_of_bytes(bytes: &[u8]) -> String {
    let text = if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        String::from_utf8_lossy(rest).into_owned()
    } else if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        utf16(rest, u16::from_le_bytes)
    } else if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        utf16(rest, u16::from_be_bytes)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    head_of(&text).to_owned()
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units: Vec<u16> = bytes.chunks_exact(2).map(|b| unit([b[0], b[1]])).collect();
    String::from_utf16_lossy(&units)
}

/// Whether a file is one of the terminal's: in the user's folder, or saying `#define dusk` at its top. `text` is the file's
/// text (or its top), a text that is not there is the empty one.
#[must_use]
pub fn is_terminal_file(
    path: &str,
    text: &str,
    user_folder: &str,
    rules: PathRules,
    cwd: Option<&str>,
) -> bool {
    is_under_user_folder(path, user_folder, rules, cwd) || has_dusk_define(head_of(text))
}

/// [`is_terminal_file`] for a file that may be anywhere: the head is asked for only when the folder did not decide
/// (`head` is told the path, and says what is at the top of it, `None` for a file that is not there or does not
/// read).
#[must_use]
pub fn is_terminal_path(
    path: &str,
    user_folder: &str,
    rules: PathRules,
    cwd: Option<&str>,
    head: impl FnOnce(&str) -> Option<String>,
) -> bool {
    is_under_user_folder(path, user_folder, rules, cwd)
        || head(path).is_some_and(|text| has_dusk_define(head_of(&text)))
}

/// What is at the top of a file on disk, `None` for one that is not there or does not read. The path is the
/// caller's; only the head of the file is read.
#[must_use]
pub fn read_head(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    // A character is at most 4 bytes of UTF-8, and a BOM 3 of them
    std::fs::File::open(path)
        .ok()?
        .take((HEAD_CHARS * 4 + 4) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(head_of_bytes(&bytes))
}

// ----- Where the files are ---------------------------------------------------------------------------------------------

/// A file of the terminal's: the one next to the exe when there is one there (a file or a folder), the user's
/// otherwise. `exists` says whether something is at a path.
#[must_use]
pub fn file_in(
    user_folder: &Path,
    name: &str,
    program_folder: Option<&Path>,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    if let Some(program) = program_folder {
        let beside = program.join(name);
        if exists(&beside) {
            return beside;
        }
    }
    user_folder.join(name)
}

/// The folders plugins are found in, the program's own (built in) first, then the user's, then any next to the exe,
/// a plugin of the same folder name in a later one standing in for the earlier. The user's has to be made by the
/// caller (a plugin added after a fresh start is seen then); `dir_exists` says whether a folder is there.
#[must_use]
pub fn plugin_folders(
    built_in: &Path,
    user_folder: &Path,
    program_folder: Option<&Path>,
    dir_exists: impl Fn(&Path) -> bool,
) -> Vec<(PathBuf, bool)> {
    let mut folders = vec![
        (built_in.to_path_buf(), true),
        (user_folder.join(PLUGINS), false),
    ];
    if let Some(program) = program_folder {
        let beside = program.join(PLUGINS);
        if dir_exists(&beside) {
            folders.push((beside, false));
        }
    }
    folders
}

/// What `UserFolder` is worked out from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserFolderInputs {
    /// `HEX_HOME` (or `DUSK_HOME`, as it was), `None` or empty when it is not set. Moves the whole folder, for a test.
    pub home: Option<String>,
    /// `PlatformPaths.ConfigRoot`: `%AppData%`, `~/Library/Application Support`, `~/.config`.
    pub config_root: PathBuf,
    /// The folder the exe is in (`AppContext.BaseDirectory`).
    pub program_folder: PathBuf,
    pub windows: bool,
    pub mac: bool,
    /// The program keeps all its files beside itself (`PlatformPaths.BesideProgram`, which Hex does).
    pub beside_program: bool,
    /// `config_root/Hex` is there.
    pub user_exists: bool,
    /// Dusk's folder from before it was a part of Hex is there.
    pub old_exists: bool,
    /// The `settings` folder next to the exe is there.
    pub beside_exists: bool,
    /// A folder next to the exe can be made and written into, which a program in Program Files' can't.
    pub beside_writable: bool,
}

/// Something to do to the disk for the folder to be as the plan says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderStep {
    /// Make the folder, and say nothing when it can't be (nothing is kept in a folder that can't be made).
    Make(PathBuf),
    /// Copy every file under `from` to the same place under `to`, over nothing that is there. What doesn't come over is
    /// made anew.
    Copy { from: PathBuf, to: PathBuf },
}

/// The folder and what to do for it to be there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserFolderPlan {
    pub folder: PathBuf,
    pub steps: Vec<FolderStep>,
}

/// The user's folder of Hex's files, as C# works it out:
/// - `HEX_HOME` wins, made;
/// - else the folder next to the exe (`settings`) when the system is Windows, or one is there already, or the program
///   keeps its files beside itself, and it can be written; the user's folder is copied into it the first time;
/// - else the user's folder (`Hex`, or `hex` on Linux), made, with what Dusk's folder had copied into it once.
#[must_use]
pub fn user_folder_plan(inputs: &UserFolderInputs) -> UserFolderPlan {
    if let Some(home) = inputs.home.as_deref().filter(|home| !home.is_empty()) {
        let folder = PathBuf::from(home);
        return UserFolderPlan {
            steps: vec![FolderStep::Make(folder.clone())],
            folder,
        };
    }

    let linux = !inputs.windows && !inputs.mac;
    let user = inputs
        .config_root
        .join(if linux { "hex" } else { "Hex" });
    let old = inputs
        .config_root
        .join(if linux { "dusk" } else { "Dusk" });
    let mut steps = Vec::new();
    // Dusk's folder from before, moved over once and left where it was in case
    let mut user_is_there = inputs.user_exists;
    if !inputs.user_exists && inputs.old_exists {
        steps.push(FolderStep::Copy {
            from: old,
            to: user.clone(),
        });
        user_is_there = true;
    }

    let beside = inputs.program_folder.join(BESIDE);
    let fresh = !inputs.beside_exists;
    let beside_wanted = inputs.windows || !fresh || inputs.beside_program;
    if beside_wanted && inputs.beside_writable {
        if fresh && user_is_there {
            steps.push(FolderStep::Copy {
                from: user,
                to: beside.clone(),
            });
        }
        return UserFolderPlan {
            folder: beside,
            steps,
        };
    }

    steps.push(FolderStep::Make(user.clone()));
    UserFolderPlan {
        folder: user,
        steps,
    }
}
