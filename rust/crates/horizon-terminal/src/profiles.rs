//! The shells a terminal can open with and the menu that lists them: the port of the C# `TerminalProfile` and
//! `TerminalProfiles` (`Horizon.Terminal/TerminalProfile.cs`).
//!
//! A [`TerminalProfile`] is a name, a command line, an icon and an id a settings file knows it by (`pwsh`,
//! `wsl:Ubuntu`). What a machine has is found by [`discover_windows`] and [`discover_unix`], which are told what
//! exists and what the environment says rather than looking, so they run anywhere and a test says what is on the
//! machine without having it. Looking at the real machine is [`machine`] (native targets only, read only, and the one
//! thing that starts a process, `wsl.exe -l -q`, is bounded by a time and a size and only runs when a program asks).
//! Nothing in here starts a shell, a distribution or a profile's command: a profile is data.
//!
//! [`ProfileSet`] is the list a panel keeps: the id lookup the settings and the sessions use (an id or a name, whatever
//! the case), the merge of what was discovered (before the embedded profiles, WSL left out when switched off), the
//! profile a new tab gets and the new tab menu.

use std::fmt;

/// What kind of thing a profile starts, a process with a terminal or something the application runs itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ProfileKind {
    /// A command line started in a pseudo terminal, a shell.
    #[default]
    Shell,
    /// Something the application feeds the terminal itself, with no process behind it, the HIDL REPL in Hex. The panel
    /// asks its owner to start one rather than starting a process.
    Embedded,
}

/// The id of the embedded HIDL REPL profile (`TerminalHost.HIDL_PROFILE`).
pub const HIDL_PROFILE: &str = "hidl";

/// A shell to open a terminal with, what the new tab menu lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalProfile {
    /// What the menu calls it, "PowerShell", "Ubuntu".
    pub name: String,
    /// A short name a settings file knows it by, "pwsh", "wsl:Ubuntu". The name in lower case when nobody says.
    pub id: String,
    /// The command line to start, as a shell would read it, empty for an embedded profile.
    pub command: String,
    /// One of the icons every skin has, "terminal-powershell", "terminal-cmd", "terminal-bash", "terminal-linux".
    pub icon: String,
    /// Where it starts, `None` for the terminal's own folder.
    pub working_directory: Option<String>,
    pub kind: ProfileKind,
    /// Whatever the application wants to keep with it, the plugin that added it say.
    pub tag: Option<String>,
}

impl Default for TerminalProfile {
    fn default() -> Self {
        Self {
            name: String::new(),
            id: String::new(),
            command: String::new(),
            icon: "terminal".to_owned(),
            working_directory: None,
            kind: ProfileKind::Shell,
            tag: None,
        }
    }
}

impl TerminalProfile {
    /// A shell by its name and command line, the id the name in lower case with its spaces made underscores.
    pub fn new(name: impl Into<String>, command: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            id: name.to_lowercase().replace(' ', "_"),
            name,
            command: command.into(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = icon.into();
        self
    }

    #[must_use]
    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }

    #[must_use]
    pub fn with_working_directory(mut self, folder: impl Into<String>) -> Self {
        self.working_directory = Some(folder.into());
        self
    }

    #[must_use]
    pub fn with_kind(mut self, kind: ProfileKind) -> Self {
        self.kind = kind;
        self
    }

    #[must_use]
    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tag = Some(tag.into());
        self
    }

    /// The embedded HIDL REPL profile Hex adds ([`HIDL_PROFILE`]).
    pub fn hidl() -> Self {
        Self::new("HIDL", "")
            .with_icon("symbol-namespace")
            .with_id(HIDL_PROFILE)
            .with_kind(ProfileKind::Embedded)
    }

    /// Whether this is a WSL distribution (`wsl:Ubuntu`).
    pub fn is_wsl(&self) -> bool {
        self.id.starts_with("wsl:")
    }
}

impl fmt::Display for TerminalProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

/// Which family of machines a discovery is for. Windows has Windows PowerShell, cmd, Git Bash and WSL, elsewhere it
/// is `$SHELL` and bash, zsh and fish.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Unix,
}

impl Platform {
    /// The platform this program was built for, `Unix` for anything that is not Windows (the web included, where
    /// nothing is found because nothing exists).
    pub const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Unix
        }
    }

    /// The variable whose change makes a cached discovery stale: `PATH` where the shells are looked for in it,
    /// `SHELL` elsewhere.
    pub const fn environment_key(self) -> &'static str {
        match self {
            Self::Windows => "PATH",
            Self::Unix => "SHELL",
        }
    }
}

// ----- Windows paths, put together the way Windows does whatever this program runs on -------------------------------

fn rooted(part: &str) -> bool {
    part.starts_with(['\\', '/']) || part.as_bytes().get(1) == Some(&b':')
}

/// `Path.Combine` as Windows has it: a part that is rooted replaces what came before, the others are put after a
/// backslash unless one is there.
fn win_join(parts: &[&str]) -> String {
    let mut path = String::new();
    for part in parts.iter().filter(|part| !part.is_empty()) {
        if path.is_empty() || rooted(part) {
            path = (*part).to_owned();
        } else {
            if !path.ends_with(['\\', '/', ':']) {
                path.push('\\');
            }
            path.push_str(part);
        }
    }
    path
}

fn on_path(
    exists: &dyn Fn(&str) -> bool,
    environment: &dyn Fn(&str) -> Option<String>,
    file: &str,
) -> bool {
    environment("PATH")
        .unwrap_or_default()
        .split(';')
        .map(|folder| folder.trim().trim_matches('"'))
        .filter(|folder| !folder.is_empty())
        .any(|folder| exists(&win_join(&[folder, file])))
}

/// The Windows profiles, told what exists, what the environment says and what `wsl -l -q` wrote (as the bytes it
/// wrote, `None` when it was not asked or failed): PowerShell 7 when it is there, Windows PowerShell and cmd always,
/// Git Bash wherever Git was installed (its `bin` one, with `--login -i`) and every WSL distribution.
pub fn discover_windows(
    exists: &dyn Fn(&str) -> bool,
    environment: &dyn Fn(&str) -> Option<String>,
    wsl_list: impl FnOnce() -> Option<Vec<u8>>,
) -> Vec<TerminalProfile> {
    let mut found = Vec::new();
    let program_files =
        environment("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".to_owned());
    let program_files_x86 =
        environment("ProgramFiles(x86)").unwrap_or_else(|| r"C:\Program Files (x86)".to_owned());
    let local_app_data = environment("LocalAppData").unwrap_or_default();
    let system = win_join(&[
        &environment("SystemRoot").unwrap_or_else(|| r"C:\Windows".to_owned()),
        "System32",
    ]);

    if on_path(exists, environment, "pwsh.exe")
        || exists(&win_join(&[&program_files, "PowerShell", "7", "pwsh.exe"]))
    {
        found.push(
            TerminalProfile::new("PowerShell", "pwsh.exe -NoLogo")
                .with_icon("terminal-powershell")
                .with_id("pwsh"),
        );
    }
    found.push(
        TerminalProfile::new("Windows PowerShell", "powershell.exe -NoLogo")
            .with_icon("terminal-powershell")
            .with_id("powershell"),
    );
    found.push(
        TerminalProfile::new("Command Prompt", "cmd.exe")
            .with_icon("terminal-cmd")
            .with_id("cmd"),
    );

    // Git Bash, wherever Git was installed, the bin one (the usr one is the plumbing)
    let programs = win_join(&[&local_app_data, "Programs"]);
    for root in [&program_files, &program_files_x86, &programs] {
        let bash = win_join(&[root, "Git", "bin", "bash.exe"]);
        if !root.is_empty() && exists(&bash) {
            found.push(
                TerminalProfile::new("Git Bash", format!("\"{bash}\" --login -i"))
                    .with_icon("terminal-bash")
                    .with_id("git_bash"),
            );
            break;
        }
    }

    if exists(&win_join(&[&system, "wsl.exe"])) {
        for distribution in parse_wsl_bytes(wsl_list().as_deref()) {
            found.push(wsl_profile(&distribution));
        }
    }
    found
}

/// The profile of a WSL distribution: `wsl.exe -d Name`, its id `wsl:Name`.
pub fn wsl_profile(distribution: &str) -> TerminalProfile {
    TerminalProfile::new(distribution, format!("wsl.exe -d {distribution}"))
        .with_icon("terminal-linux")
        .with_id(format!("wsl:{distribution}"))
}

/// The profiles of a Unix box, `$SHELL` first (its command is `$SHELL` as it is) and then bash, zsh and fish where
/// they are, in the usual folders.
pub fn discover_unix(
    exists: &dyn Fn(&str) -> bool,
    environment: &dyn Fn(&str) -> Option<String>,
) -> Vec<TerminalProfile> {
    let mut found: Vec<TerminalProfile> = Vec::new();
    if let Some(own) = environment("SHELL").filter(|own| !own.is_empty()) {
        let name = own.rsplit('/').next().unwrap_or_default().to_owned();
        found.push(
            TerminalProfile::new(name.clone(), own)
                .with_icon("terminal-bash")
                .with_id(name),
        );
    }
    for (name, icon) in [
        ("bash", "terminal-bash"),
        ("zsh", "terminal"),
        ("fish", "terminal"),
    ] {
        for folder in ["/bin", "/usr/bin", "/usr/local/bin", "/opt/homebrew/bin"] {
            let path = format!("{folder}/{name}");
            if exists(&path) && !found.iter().any(|p| p.command == path || p.id == name) {
                found.push(
                    TerminalProfile::new(name, path)
                        .with_icon(icon)
                        .with_id(name),
                );
                break;
            }
        }
    }
    found
}

/// The profiles as a Mac's terminals start them, as login shells. What Homebrew and others put on the `PATH` stands in
/// the files that only those read.
fn as_login(found: Vec<TerminalProfile>) -> Vec<TerminalProfile> {
    let login = |mut profile: TerminalProfile| {
        if matches!(profile.id.as_str(), "zsh" | "bash" | "fish") {
            profile.command.push_str(" -l");
        }
        profile
    };
    found.into_iter().map(login).collect()
}

fn is_distribution_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')
}

fn distributions_in(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in text.split('\n') {
        let name = line.trim_matches(['\r', ' ', '\t', '\u{feff}', '\0']);
        if name.is_empty()
            || !name.chars().all(is_distribution_char)
            || name.to_ascii_lowercase().starts_with("docker-desktop")
        {
            continue;
        }
        names.push(name.to_owned());
    }
    names
}

/// The distributions out of what `wsl -l -q` wrote, as the bytes. It writes UTF-16 with a byte order mark when its
/// output is a pipe, which is every other byte a nul, so output with a nul in it is read as UTF-16 (little endian) and
/// the rest as UTF-8. One name a line; blank lines, the docker ones and anything that is not letters, digits, dots,
/// dashes and underscores (wsl explaining that there are none, a link to the store) are left out.
pub fn parse_wsl_bytes(output: Option<&[u8]>) -> Vec<String> {
    let Some(raw) = output.filter(|raw| !raw.is_empty()) else {
        return Vec::new();
    };
    let text = if raw.contains(&0) {
        let units: Vec<u16> = raw
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect::<String>()
    } else {
        String::from_utf8_lossy(raw).into_owned()
    };
    distributions_in(&text)
}

/// [`parse_wsl_bytes`] for the output as the C# reads it, a string with one char to each byte (Latin-1): one with a
/// nul in it is those bytes read again as UTF-16.
pub fn parse_wsl_list(output: Option<&str>) -> Vec<String> {
    let Some(text) = output.filter(|text| !text.is_empty()) else {
        return Vec::new();
    };
    if text.contains('\0') {
        let raw: Vec<u8> = text.chars().map(|c| c as u32 as u8).collect();
        parse_wsl_bytes(Some(&raw))
    } else {
        distributions_in(text)
    }
}

// ----- The cache of a discovery and its version ---------------------------------------------------------------------

/// What WSL has said so far, for a discovery on Windows where asking it takes a moment and is done on the side.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum WslAnswer {
    /// Not asked, or still being asked: the native shells are listed and the distributions merged when it answers.
    #[default]
    Pending,
    /// Asked: what it wrote, `None` when it could not be run, failed or took too long.
    Answered(Option<Vec<u8>>),
}

/// What a discovery looks at, as functions so it can be told: whether a file exists and what a variable says.
pub struct Probes<'a> {
    pub exists: &'a dyn Fn(&str) -> bool,
    pub environment: &'a dyn Fn(&str) -> Option<String>,
}

/// The result of a discovery kept until the environment it read changes, and a version that goes up whenever
/// distributions that came late are merged in (`TerminalProfiles.Discover`, `Version`, `InvalidateCache`). Each
/// program keeps its own, there is no global.
#[derive(Debug, Default)]
pub struct ProfileCache {
    profiles: Option<Vec<TerminalProfile>>,
    environment_key: Option<String>,
    includes_wsl: bool,
    version: u32,
}

impl ProfileCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Goes up whenever distributions that were asked for on the side are merged into what was found.
    pub fn version(&self) -> u32 {
        self.version
    }

    /// Forgets what was found so the next [`discover`](Self::discover) looks again.
    pub fn invalidate(&mut self) {
        self.profiles = None;
        self.environment_key = None;
        self.includes_wsl = false;
    }

    /// The profiles of the machine in the order a menu lists them, the usual shell first. On Windows the native shells
    /// are there at once and the distributions follow when `wsl` is [`Answered`](WslAnswer::Answered) (the version goes
    /// up then); elsewhere there is nothing to wait for.
    pub fn discover(
        &mut self,
        platform: Platform,
        probes: &Probes<'_>,
        wsl: &WslAnswer,
    ) -> Vec<TerminalProfile> {
        let key = (probes.environment)(platform.environment_key()).unwrap_or_default();
        let answered = match wsl {
            WslAnswer::Answered(output) => Some(output.clone()),
            WslAnswer::Pending => None,
        };
        let stale =
            self.profiles.is_none() || self.environment_key.as_deref() != Some(key.as_str());
        if stale {
            self.profiles = Some(match platform {
                Platform::Windows => discover_windows(probes.exists, probes.environment, || {
                    answered.clone().flatten()
                }),
                Platform::Unix if cfg!(target_os = "macos") => {
                    as_login(discover_unix(probes.exists, probes.environment))
                }
                Platform::Unix => discover_unix(probes.exists, probes.environment),
            });
            self.environment_key = Some(key);
            self.includes_wsl = platform == Platform::Unix || answered.is_some();
        } else if platform == Platform::Windows
            && !self.includes_wsl
            && let Some(output) = answered
        {
            if self.merge(probes, output.as_deref()) {
                self.version = self.version.wrapping_add(1);
            }
            self.includes_wsl = true;
        }
        self.profiles.clone().unwrap_or_default()
    }

    /// Merges what WSL wrote into what was found, for an answer that came while nothing was asking. True when
    /// distributions were added (and the version went up). Nothing happens before a discovery has found something to
    /// add to, or when `wsl.exe` is not there.
    pub fn merge_wsl(&mut self, probes: &Probes<'_>, output: Option<&[u8]>) -> bool {
        if self.profiles.is_none() || self.includes_wsl {
            return false;
        }
        let changed = self.merge(probes, output);
        self.includes_wsl = true;
        if changed {
            self.version = self.version.wrapping_add(1);
        }
        changed
    }

    fn merge(&mut self, probes: &Probes<'_>, output: Option<&[u8]>) -> bool {
        let system = win_join(&[
            &(probes.environment)("SystemRoot").unwrap_or_else(|| r"C:\Windows".to_owned()),
            "System32",
            "wsl.exe",
        ]);
        if !(probes.exists)(&system) {
            return false;
        }
        match self.profiles.as_mut() {
            Some(target) => append_wsl(target, parse_wsl_bytes(output)),
            None => false,
        }
    }
}

/// Adds the distributions that are not in `target` yet (by id, whatever the case), true when any was.
pub fn append_wsl(target: &mut Vec<TerminalProfile>, distributions: Vec<String>) -> bool {
    let mut added = false;
    for distribution in distributions {
        let profile = wsl_profile(&distribution);
        if !target
            .iter()
            .any(|p| p.id.eq_ignore_ascii_case(&profile.id))
        {
            target.push(profile);
            added = true;
        }
    }
    added
}

// ----- The list a panel keeps and the new tab menu -------------------------------------------------------------------

/// One line of the new tab menu: what it says, its icon and the id of the profile a pick opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileMenuEntry {
    pub id: String,
    pub label: String,
    pub icon: String,
}

/// The shells a tab or a split can be opened with, the first is the usual one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileSet {
    profiles: Vec<TerminalProfile>,
    default_id: Option<String>,
}

impl ProfileSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn profiles(&self) -> &[TerminalProfile] {
        &self.profiles
    }

    pub fn len(&self) -> usize {
        self.profiles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.profiles.is_empty()
    }

    /// Puts a profile at the end, true unless one with its id (whatever the case) is there already.
    pub fn add(&mut self, profile: TerminalProfile) -> bool {
        if self.contains(&profile.id) {
            return false;
        }
        self.profiles.push(profile);
        true
    }

    pub fn contains(&self, id: &str) -> bool {
        self.profiles.iter().any(|p| p.id.eq_ignore_ascii_case(id))
    }

    /// The profile an id or a name says, whatever the case (`TerminalHost.ProfileCalled`), `None` for an empty one or
    /// one nobody has: a session saved with a profile that is not there any more gets the usual one.
    pub fn profile_called(&self, id: &str) -> Option<&TerminalProfile> {
        if id.is_empty() {
            return None;
        }
        self.profiles
            .iter()
            .find(|p| p.id.eq_ignore_ascii_case(id) || p.name.eq_ignore_ascii_case(id))
    }

    /// The profile a new tab gets when nobody picked one: the default set, else the first.
    pub fn usual(&self) -> Option<&TerminalProfile> {
        self.default_id
            .as_deref()
            .and_then(|id| self.profile_called(id))
            .or_else(|| self.profiles.first())
    }

    /// Chooses the usual profile by id or name, `None` for the first of the list. The setting says it
    /// (`Settings.Profile`); one nobody has is no choice.
    pub fn set_default(&mut self, id: Option<&str>) {
        self.default_id = id.filter(|id| !id.is_empty()).map(str::to_owned);
    }

    /// Merges what was discovered into the list: each one that is not there yet (by id) goes in before the embedded
    /// profiles, after the shells already listed, in the order found. `with_wsl` false leaves the distributions out.
    /// Returns how many were added.
    pub fn merge_discovered(
        &mut self,
        discovered: impl IntoIterator<Item = TerminalProfile>,
        with_wsl: bool,
    ) -> usize {
        let mut at = self
            .profiles
            .iter()
            .position(|p| p.kind == ProfileKind::Embedded)
            .unwrap_or(self.profiles.len());
        let mut added = 0;
        for profile in discovered {
            if (!with_wsl && profile.is_wsl()) || self.contains(&profile.id) {
                continue;
            }
            self.profiles.insert(at, profile);
            at += 1;
            added += 1;
        }
        added
    }

    /// Adds the embedded HIDL profile when it is not there (`EnsureStarted`).
    pub fn ensure_hidl(&mut self) -> bool {
        self.add(TerminalProfile::hidl())
    }

    /// Whether the plus has a picker beside it: only while there is more than one profile to pick from.
    pub fn shows_picker(&self) -> bool {
        self.profiles.len() > 1
    }

    /// The new tab menu: every profile by its name and icon in the order of the list. Empty when there are none, which
    /// is a plus that opens a tab of the usual shell without asking.
    pub fn menu(&self) -> Vec<ProfileMenuEntry> {
        self.profiles
            .iter()
            .map(|p| ProfileMenuEntry {
                id: p.id.clone(),
                label: p.name.clone(),
                icon: p.icon.clone(),
            })
            .collect()
    }
}

// ----- Looking at the real machine ------------------------------------------------------------------------------------

/// Looking at the machine this program runs on. Read only, and the one process it starts is `wsl.exe -l -q` (it lists
/// distributions, it does not start one) with its input closed, a time limit and a size limit. Nothing here runs unless
/// a program calls it, and it is not built for the web.
#[cfg(not(target_arch = "wasm32"))]
pub mod machine {
    use super::{Platform, Probes, ProfileCache, TerminalProfile, WslAnswer};
    use std::io::Read;
    use std::path::Path;
    use std::process::Stdio;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// How long `wsl` gets to list its distributions (`WSL_TIMEOUT_MS`).
    pub const WSL_TIMEOUT: Duration = Duration::from_secs(2);
    /// The most of its answer that is read; a list of names is a few hundred bytes.
    pub const WSL_MAX_BYTES: usize = 64 * 1024;

    pub fn exists(path: &str) -> bool {
        Path::new(path).exists()
    }

    pub fn environment(name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    /// What `wsl.exe -l -q` wrote, `None` when it could not be run, failed or took longer than `timeout` (it is killed
    /// then). Its input is closed so one that wants a key pressed gets an end, and its errors are thrown away.
    pub fn ask_wsl(timeout: Duration) -> Option<Vec<u8>> {
        ask("wsl.exe", &["-l", "-q"], timeout)
    }

    /// Runs a program that lists things and reads at most [`WSL_MAX_BYTES`] of what it writes, bounded by `timeout`.
    pub fn ask(program: &str, args: &[&str], timeout: Duration) -> Option<Vec<u8>> {
        let mut child = horizon_tooling::process::hidden(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut stdout = child.stdout.take()?;
        let reader = std::thread::spawn(move || {
            let mut read = Vec::new();
            let _ = (&mut stdout)
                .take(WSL_MAX_BYTES as u64)
                .read_to_end(&mut read);
            read
        });
        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if started.elapsed() < timeout => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let read = reader.join().ok()?;
        // Without a distribution, or with WSL switched off, it fails and writes why down the same pipe, which is not a list
        status.filter(|status| status.success()).map(|_| read)
    }

    /// The answer of a question asked on its own thread, so a program that is starting does not wait for it.
    #[derive(Clone, Debug, Default)]
    pub struct WslPrefetch {
        answer: Arc<Mutex<WslAnswer>>,
    }

    impl WslPrefetch {
        /// Asks `wsl.exe -l -q` on a thread of its own.
        pub fn start() -> Self {
            Self::start_with(|| ask_wsl(WSL_TIMEOUT))
        }

        /// Asks with something else, the way a test says what WSL answers.
        pub fn start_with(ask: impl FnOnce() -> Option<Vec<u8>> + Send + 'static) -> Self {
            let answer = Arc::new(Mutex::new(WslAnswer::Pending));
            let slot = Arc::clone(&answer);
            std::thread::spawn(move || {
                let output = ask();
                if let Ok(mut slot) = slot.lock() {
                    *slot = WslAnswer::Answered(output);
                }
            });
            Self { answer }
        }

        /// What it has answered so far.
        pub fn answer(&self) -> WslAnswer {
            self.answer
                .lock()
                .map(|answer| answer.clone())
                .unwrap_or_default()
        }
    }

    /// The profiles of this machine, through `cache`, with what `prefetch` has answered (`None` for no question asked:
    /// the distributions are then not listed, and nothing is started).
    pub fn discover(
        cache: &mut ProfileCache,
        prefetch: Option<&WslPrefetch>,
    ) -> Vec<TerminalProfile> {
        let probes = Probes {
            exists: &exists,
            environment: &environment,
        };
        let wsl = prefetch.map(WslPrefetch::answer).unwrap_or_default();
        cache.discover(Platform::current(), &probes, &wsl)
    }
}
impl TerminalProfile {
    /// Convert a trusted shell profile to argv without invoking a command interpreter.
    /// Quotes group spaces. Backslashes in native paths stay literal. For arbitrary
    /// shell syntax or custom escaping, supply TerminalProcessConfig directly.
    pub fn process_config(
        &self,
        folder: Option<&str>,
    ) -> std::io::Result<crate::host::TerminalProcessConfig> {
        use std::io::{Error, ErrorKind};
        if self.kind != ProfileKind::Shell {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "embedded profiles need a program",
            ));
        }
        // WSL distribution names are one argument even when the reported
        // name contains spaces. Do not reinterpret a discovered name as flags.
        if let Some(name) = self.id.strip_prefix("wsl:")
            && !name.is_empty()
            && !name.contains(['\0', '\r', '\n'])
            && self.command.strip_prefix("wsl.exe -d ") == Some(name)
        {
            return Ok(crate::host::TerminalProcessConfig {
                command: "wsl.exe".into(),
                args: vec!["-d".into(), name.into()],
                cwd: folder.or(self.working_directory.as_deref()).map(Into::into),
                ..Default::default()
            });
        }
        let mut words = Vec::new();
        let mut word = String::new();
        let mut started = false;
        let mut quote = None;
        for ch in self.command.chars() {
            if let Some(q) = quote {
                if ch == q {
                    quote = None;
                } else {
                    word.push(ch);
                }
            } else if ch == '"' || ch == '\'' {
                quote = Some(ch);
                started = true;
            } else if ch.is_whitespace() {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            } else {
                word.push(ch);
                started = true;
            }
        }
        if started {
            words.push(word);
        }
        if quote.is_some()
            || words.first().is_none_or(String::is_empty)
            || self.command.contains('\0')
        {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "invalid shell profile command",
            ));
        }
        let mut args = words.into_iter();
        Ok(crate::host::TerminalProcessConfig {
            command: args.next().unwrap(),
            args: args.collect(),
            cwd: folder.or(self.working_directory.as_deref()).map(Into::into),
            ..Default::default()
        })
    }
}
