//! Shell integration, the marks (OSC 133) and the folder (OSC 7, or ConEmu's 9;9) a shell says when it is given a
//! script for it as it starts, never written into anybody's profile. `TerminalIntegration` of the C#.
//!
//! cmd has no script: it says its marks and its folder through the `PROMPT` variable it is started with (its `$e` is
//! an escape), and it can't say where a command's output starts or how it ended, so those are worked out round it
//! (see [`BlockTracker`](super::BlockTracker)).
//!
//! Everything the process or the disk could say comes in as a value ([`IntegrationInputs`]), so the same answer comes
//! out on a machine of another kind and in a test; the module touches neither.

use std::collections::BTreeMap;
use std::path::Path;

use crate::profiles::{ProfileKind, TerminalProfile};

/// Which shell a profile starts, for its script and the commands it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellKind {
    PowerShell,
    Bash,
    Cmd,
    Zsh,
    Fish,
    /// A shell this has no script for, or something that is not a shell (an embedded profile).
    Other,
}

impl ShellKind {
    /// The name the C# gave it and [`CommandLookup`](crate::intellisense::shell::CommandLookup) and
    /// [`ShellLine`](crate::intellisense::shell::ShellLine) take as their `kind`: "powershell", "bash", "cmd", "zsh",
    /// "fish", and "" for [`ShellKind::Other`].
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PowerShell => "powershell",
            Self::Bash => "bash",
            Self::Cmd => "cmd",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
            Self::Other => "",
        }
    }
}

/// Which kind of shell a profile is, by its id and its command line.
#[must_use]
pub fn shell_kind_of(profile: &TerminalProfile) -> ShellKind {
    if profile.kind != ProfileKind::Shell {
        return ShellKind::Other;
    }
    let id = profile.id.as_str();
    let command = profile.command.to_lowercase();
    let command = command.strip_suffix(" -l").unwrap_or(&command);
    if matches!(id, "pwsh" | "powershell")
        || command.contains("pwsh")
        || command.contains("powershell")
    {
        return ShellKind::PowerShell;
    }
    if id.starts_with("wsl:")
        || id == "git_bash"
        || command.ends_with("bash")
        || command.contains("bash.exe")
        || command.ends_with("/bash")
    {
        return ShellKind::Bash;
    }
    if id == "cmd"
        || matches!(command, "cmd" | "cmd.exe")
        || command.ends_with("\\cmd.exe")
    {
        return ShellKind::Cmd;
    }
    match program_of(&command) {
        "zsh" => ShellKind::Zsh,
        "fish" => ShellKind::Fish,
        _ => ShellKind::Other,
    }
}

/// The program a command line starts, its file's name without a folder or an extension, as the line has it.
fn program_of(command: &str) -> &str {
    let first = command.trim_start().split(' ').next().unwrap_or("");
    let first = first.trim_matches('"');
    let name = first.rsplit(['/', '\\']).next().unwrap_or("");
    match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    }
}

/// What the machine says that the environment of a profile's process is made of. The caller reads it (the process
/// environment, whether a folder is there) and this decides, so nothing here asks the operating system.
#[derive(Clone, Copy, Debug)]
pub struct IntegrationInputs<'a> {
    /// Whether the terminal is on Windows, which a Unix shell's script is told (`DUSK_HOST`) to know what paths to say.
    pub windows: bool,
    /// The `PROMPT` the machine has, `None` for none.
    pub prompt: Option<&'a str>,
    /// The `PATH` the process would have, for cmd's to put the scripts' folder in front of.
    pub path: Option<&'a str>,
    /// The `ZDOTDIR` the machine has, which zsh is told the user's own is.
    pub zdotdir: Option<&'a str>,
    /// The `WSLENV` the machine has.
    pub wslenv: Option<&'a str>,
    /// The folder of the integration scripts when it is there, `None` when it is not.
    pub scripts: Option<&'a str>,
    /// Whether the scripts' `zsh` folder is there.
    pub zsh_scripts: bool,
}

impl IntegrationInputs<'_> {
    /// Inputs for a machine that says nothing: no prompt, no `PATH`, no scripts, so only what a profile's own
    /// identity decides is in the environment.
    #[must_use]
    pub const fn bare(windows: bool) -> Self {
        Self {
            windows,
            prompt: None,
            path: None,
            zdotdir: None,
            wslenv: None,
            scripts: None,
            zsh_scripts: false,
        }
    }
}

/// cmd's prompt with the marks round it and the folder said, whatever `PROMPT` the machine had (`$P$G`, the usual
/// `C:\work>`, for none). `$e` is cmd's escape: `A` starts the prompt, `9;9;$P` says the folder, `B` ends it where
/// the typing starts.
#[must_use]
pub fn cmd_prompt(prompt: Option<&str>) -> String {
    let prompt = prompt.filter(|p| !p.is_empty()).unwrap_or("$P$G");
    format!("$e]133;A$e\\$e]9;9;$P$e\\{prompt}$e]133;B$e\\")
}

/// What a profile's process is started with on top of the machine's environment: the file the shell writes what
/// commands it has into (`DUSK_COMMANDS_FILE`, passed through to WSL), cmd's prompt with its marks and the folder of
/// the scripts on its `PATH`, the Unix shells' `DUSK_HOST`, zsh's `ZDOTDIR`. Nothing when `enabled` is false.
#[must_use]
pub fn integration_environment(
    profile: &TerminalProfile,
    commands_file: Option<&str>,
    enabled: bool,
    inputs: &IntegrationInputs<'_>,
) -> BTreeMap<String, String> {
    let mut environment = BTreeMap::new();
    if !enabled {
        return environment;
    }

    let kind = shell_kind_of(profile);
    if kind == ShellKind::Cmd {
        environment.insert("PROMPT".to_owned(), cmd_prompt(inputs.prompt));
        if let Some(scripts) = inputs.scripts {
            let separator = if inputs.windows { ';' } else { ':' };
            environment.insert(
                "PATH".to_owned(),
                format!("{scripts}{separator}{}", inputs.path.unwrap_or_default()),
            );
        }
    }

    // zsh reads its dotfiles from ZDOTDIR, which is the integration's, and the user's own one is passed along for it to read
    if kind == ShellKind::Zsh && inputs.zsh_scripts {
        if let Some(scripts) = inputs.scripts {
            let folder = Path::new(scripts).join("zsh");
            environment.insert("ZDOTDIR".to_owned(), folder.to_string_lossy().into_owned());
            environment.insert(
                "DUSK_USER_ZDOTDIR".to_owned(),
                inputs.zdotdir.unwrap_or_default().to_owned(),
            );
        }
    }

    // Which side the terminal is on, for the dawn command of the Unix shells' scripts: a Windows terminal wants a
    // Windows path (a WSL distribution's shell, Git Bash's), one on Linux or a Mac the path as it is
    let mut to_wsl: Vec<&str> = Vec::new();
    let unix_shell = matches!(kind, ShellKind::Bash | ShellKind::Zsh | ShellKind::Fish);
    if unix_shell {
        let host = if inputs.windows { "windows" } else { "unix" };
        environment.insert("DUSK_HOST".to_owned(), host.to_owned());
        to_wsl.push("DUSK_HOST");
    }

    if let Some(file) = commands_file {
        if unix_shell || kind == ShellKind::PowerShell {
            environment.insert("DUSK_COMMANDS_FILE".to_owned(), file.replace('\\', "/"));
            to_wsl.push("DUSK_COMMANDS_FILE/p");
        }
    }

    if profile.is_wsl() && !to_wsl.is_empty() {
        let passed = inputs.wslenv.unwrap_or_default();
        let joined = to_wsl.join(":");
        let value = if passed.is_empty() {
            joined
        } else {
            format!("{passed}:{joined}")
        };
        environment.insert("WSLENV".to_owned(), value);
    }

    environment
}

/// The file a profile's shell writes its commands into, one a profile in `user_folder`'s `cache` folder. The name is
/// the profile's id with what isn't an ASCII letter or digit made `_`. An id past 80 characters (an application
/// profile can encode a path in it) is named by a hash of it instead, to keep the name short.
///
/// The hash is FNV-1a over the id's UTF-8 bytes, 16 hex digits: the C# uses SHA-256, which would be a dependency
/// for a name nobody reads. It names the same file every time, which is all that is asked of it.
#[must_use]
pub fn commands_file(profile: &TerminalProfile, user_folder: &str) -> String {
    let name = if profile.id.chars().count() > 80 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in profile.id.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("commands-{hash:016X}.txt")
    } else {
        let id: String = profile
            .id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        format!("commands-{id}.txt")
    };
    Path::new(user_folder)
        .join("cache")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

/* ------------------------------------------------------------------------------------------------
 * What a profile is started with: the launch plan
 * ---------------------------------------------------------------------------------------------- */

/// Where the integration scripts are and what the caller can say of them, so a launch plan is worked out without a
/// file being touched here: `exists` answers whether a file is there (the caller's `Path::is_file`, or a fixture).
#[derive(Clone, Copy)]
pub struct Scripts<'a> {
    /// The folder of the shell scripts (`dusk.ps1`, `dusk.bash`, `dusk.fish`, `dusk.zsh`, `zsh/`).
    pub folder: &'a str,
    /// Whether the terminal is on Windows, which Git Bash's path to a script needs written the Unix way for.
    pub windows: bool,
    /// Whether a file is there.
    pub exists: &'a dyn Fn(&str) -> bool,
}

impl Scripts<'_> {
    fn path(&self, name: &str) -> String {
        Path::new(self.folder)
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    fn has(&self, name: &str) -> bool {
        (self.exists)(&self.path(name))
    }
}

/// Why a shell cannot report command completion marks, `None` if it can try. cmd needs no script (its prompt says
/// them), the others need theirs to be there.
#[must_use]
pub fn missing_marks_reason(
    profile: &TerminalProfile,
    enabled: bool,
    scripts: &Scripts<'_>,
) -> Option<&'static str> {
    if !enabled {
        return Some("shell integration is disabled");
    }
    let kind = shell_kind_of(profile);
    if kind == ShellKind::Cmd {
        return None;
    }
    let script = match kind {
        ShellKind::PowerShell => "dusk.ps1",
        ShellKind::Bash => "dusk.bash",
        ShellKind::Zsh => "zsh/.zshrc",
        ShellKind::Fish => "dusk.fish",
        ShellKind::Cmd | ShellKind::Other => return Some("this shell has no integration"),
    };
    let missing = !scripts.has(script)
        || (kind == ShellKind::Zsh && !(scripts.has("zsh/.zshenv") && scripts.has("dusk.zsh")));
    missing.then_some("the shell integration scripts are missing")
}

/// A Windows path as Git Bash writes it, `C:\Users` to `/c/Users`.
#[must_use]
pub fn msys_path(path: &str) -> String {
    let mut chars = path.chars();
    match (chars.next(), chars.next()) {
        (Some(drive), Some(':')) => {
            let rest: String = chars.collect();
            format!("/{}{}", drive.to_lowercase(), rest.replace('\\', "/"))
        }
        _ => path.replace('\\', "/"),
    }
}

/// A Windows path as WSL sees it, `C:\Users` to `/mnt/c/Users`.
#[must_use]
pub fn wsl_path(path: &str) -> String {
    format!("/mnt{}", msys_path(path))
}

/// Whether a PowerShell command line gives its own policy, `-ExecutionPolicy` or how PowerShell lets it be cut
/// short (`-ep`, `-ex`, `-exec`), with `-` or `/`.
fn has_execution_policy(command: &str) -> bool {
    command.split_whitespace().any(|word| {
        let Some(name) = word.strip_prefix(['-', '/']) else {
            return false;
        };
        let name = name.to_ascii_lowercase();
        name == "ep" || (name.starts_with("ex") && name.chars().all(|c| c.is_ascii_lowercase()))
    })
}

/// The command line a profile is started with to say its marks, its own when its shell has no script (or the script
/// is not there). Nothing is run: the line is the plan, the host starts it. `ExecutionPolicy Bypass` is for that
/// process only and writes no policy anywhere; one the profile already picks is left alone.
#[must_use]
pub fn launch_command(profile: &TerminalProfile, scripts: &Scripts<'_>) -> String {
    let command = profile.command.as_str();
    match shell_kind_of(profile) {
        ShellKind::PowerShell => {
            if !scripts.has("dusk.ps1") {
                return command.to_owned();
            }
            let script = scripts.path("dusk.ps1");
            let policy = if has_execution_policy(command) {
                ""
            } else {
                " -ExecutionPolicy Bypass"
            };
            format!(
                "{command}{policy} -NoExit -Command \". '{}'\"",
                script.replace('\'', "''")
            )
        }
        ShellKind::Bash => {
            if !scripts.has("dusk.bash") {
                return command.to_owned();
            }
            let script = scripts.path("dusk.bash");
            if profile.is_wsl() {
                return format!("{command} -- bash --init-file '{}' -i", wsl_path(&script));
            }
            // Git Bash's own login is read by the script, a second --login would skip it
            let shell = command.replace(" --login", "").replace(" -i", "");
            let shell = shell.strip_suffix(" -l").unwrap_or(&shell);
            let script = if scripts.windows {
                msys_path(&script)
            } else {
                script
            };
            format!("{shell} --init-file '{script}' -i")
        }
        ShellKind::Fish => {
            if !scripts.has("dusk.fish") {
                return command.to_owned();
            }
            let script = scripts.path("dusk.fish");
            format!(
                "{command} --init-command \"source '{}'\"",
                script.replace('\'', "\\'")
            )
        }
        ShellKind::Cmd | ShellKind::Zsh | ShellKind::Other => command.to_owned(),
    }
}
