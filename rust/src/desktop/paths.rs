//! Where a program's files go on this system, how paths compare, and retrying short file-sharing
//! conflicts. Mirrors C# `Horizon.Core.Platform.PlatformPaths` and `Horizon.Platform.FileAccessRetry`.
//!
//! Folders are made the first time they are asked for and nothing is read or written before that.
//! `RefreshPath` of the C# class is not ported: Rust 2024 marks `std::env::set_var` unsafe and the
//! machine and user `PATH` values need the registry, which has no safe API in the workspace.

use super::error::PlatformError;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

/// Folder beside the program that holds settings when [`PlatformPaths::beside_program`] is on.
pub const SETTINGS_BESIDE: &str = "settings";
/// Folder beside the program that holds data and state when [`PlatformPaths::beside_program`] is on.
pub const DATA_BESIDE: &str = "data";
/// Folder beside the program that holds the cache when [`PlatformPaths::beside_program`] is on.
pub const CACHE_BESIDE: &str = "cache";

/// The file-system family the paths follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostOs {
    Windows,
    /// macOS and iOS: `~/Library`.
    Apple,
    /// Linux, the BSDs, Android: the XDG folders.
    Unix,
    /// A browser has no folders, see [`super::PlatformStorage`].
    Web,
}

impl HostOs {
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_arch = "wasm32") {
            Self::Web
        } else if cfg!(windows) {
            Self::Windows
        } else if cfg!(any(target_os = "macos", target_os = "ios")) {
            Self::Apple
        } else {
            Self::Unix
        }
    }

    /// Whether `Foo.png` and `foo.png` are two files. Windows and Apple volumes are not, which
    /// goes by the usual (a case-sensitive APFS volume is rare), Unix ones are.
    #[must_use]
    pub const fn case_sensitive(self) -> bool {
        matches!(self, Self::Unix | Self::Web)
    }
}

/// The folders above the programs' own folders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathRoots {
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub cache: PathBuf,
}

impl PathRoots {
    /// Works the roots out from the home folder and an environment lookup, so any system's layout
    /// can be resolved anywhere. `%APPDATA%`, `%LOCALAPPDATA%` and `$XDG_*_HOME` count only when
    /// set and (for XDG) absolute, as the C# class has it.
    pub fn resolve(
        os: HostOs,
        home: Option<&Path>,
        var: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<Self, PlatformError> {
        let set = |name: &str| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let need_home = || {
            home.map(Path::to_path_buf)
                .ok_or(PlatformError::Unsupported {
                    feature: "platform paths",
                    reason: "the user's home folder is unknown",
                })
        };
        match os {
            HostOs::Windows => {
                let config = match set("APPDATA") {
                    Some(p) => p,
                    None => need_home()?.join("AppData").join("Roaming"),
                };
                let data = match set("LOCALAPPDATA") {
                    Some(p) => p,
                    None => need_home()?.join("AppData").join("Local"),
                };
                Ok(Self {
                    config,
                    state: data.clone(),
                    cache: data.clone(),
                    data,
                })
            }
            HostOs::Apple => {
                let support = need_home()?.join("Library").join("Application Support");
                Ok(Self {
                    config: support.clone(),
                    data: support.clone(),
                    state: support,
                    cache: need_home()?.join("Library").join("Caches"),
                })
            }
            HostOs::Unix => {
                let xdg = |name: &str, otherwise: &[&str]| -> Result<PathBuf, PlatformError> {
                    if let Some(p) = set(name).filter(|p| p.is_absolute()) {
                        return Ok(p);
                    }
                    let mut p = need_home()?;
                    p.extend(otherwise);
                    Ok(p)
                };
                Ok(Self {
                    config: xdg("XDG_CONFIG_HOME", &[".config"])?,
                    data: xdg("XDG_DATA_HOME", &[".local", "share"])?,
                    state: xdg("XDG_STATE_HOME", &[".local", "state"])?,
                    cache: xdg("XDG_CACHE_HOME", &[".cache"])?,
                })
            }
            HostOs::Web => Err(PlatformError::Unsupported {
                feature: "platform paths",
                reason: "a browser has no folders, use PlatformStorage",
            }),
        }
    }
}

static BESIDE_PROGRAM: AtomicBool = AtomicBool::new(false);
static CACHE_OVERRIDE: Mutex<Option<PathBuf>> = Mutex::new(None);
static PROGRAM: OnceLock<Option<PathBuf>> = OnceLock::new();
static PROGRAM_OVERRIDE: Mutex<Option<PathBuf>> = Mutex::new(None);
static ROOTS_OVERRIDE: Mutex<Option<PathRoots>> = Mutex::new(None);
/// Whether the program folder in use was writable, with the folder it was probed for: the probe
/// writes once per folder, and a folder that changes is probed again.
static PROGRAM_WRITABLE: Mutex<Option<(PathBuf, bool)>> = Mutex::new(None);

/// Where things go on the machine a program is running on. Windows keeps settings in `%AppData%`
/// and the rest in `%LocalAppData%`, Apple systems under `~/Library`, the others go by the XDG
/// folders. Every folder is made the first time it is asked for.
pub struct PlatformPaths;

impl PlatformPaths {
    /// Whether this system's file names differ by case.
    #[must_use]
    pub const fn case_sensitive() -> bool {
        HostOs::current().case_sensitive()
    }

    /// Whether two paths are the same file by their lexically normalized absolute paths, the way
    /// this system compares them. Reads nothing from the disk.
    #[must_use]
    pub fn same(a: &Path, b: &Path) -> bool {
        components_equal(&normalize(a), &normalize(b), Self::case_sensitive())
    }

    /// Whether `path` is inside `folder` (or is it), the way this system compares them.
    #[must_use]
    pub fn is_under(path: &Path, folder: &Path) -> bool {
        let case = Self::case_sensitive();
        let path = normalize(path);
        let folder = normalize(folder);
        let mut inside = path.components();
        folder.components().all(|f| {
            inside
                .next()
                .is_some_and(|p| names_equal(p.as_os_str(), f.as_os_str(), case))
        })
    }

    /// The user's home folder.
    pub fn home() -> Result<PathBuf, PlatformError> {
        home_dir().ok_or(PlatformError::Unsupported {
            feature: "platform paths",
            reason: "the user's home folder is unknown",
        })
    }

    /// Whether the program keeps its files next to itself, which needs that folder to be
    /// writable (probed once, by writing into it).
    #[must_use]
    pub fn beside_program() -> bool {
        BESIDE_PROGRAM.load(Ordering::Relaxed) && program_writable()
    }

    /// Makes the program keep its files next to itself (`settings`, `data`, `cache` folders), a
    /// copy that carries everything with it. Set before anything asks for a folder.
    pub fn set_beside_program(on: bool) {
        BESIDE_PROGRAM.store(on, Ordering::Relaxed);
    }

    /// The cache folder an isolated profile uses in place of the system's.
    #[must_use]
    pub fn cache_directory_override() -> Option<PathBuf> {
        CACHE_OVERRIDE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn set_cache_directory_override(path: Option<PathBuf>) {
        *CACHE_OVERRIDE
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = path;
    }

    /// The program folder [`Self::program`] answers in place of the executable's, `None` to go
    /// back to it. Meant for a host that is told where its files are (a portable install) and
    /// for checks that must not write next to the test executable. Set before anything asks for
    /// a folder; the writability probe is made again for the new folder.
    pub fn set_program_override(folder: Option<PathBuf>) {
        *PROGRAM_OVERRIDE
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = folder;
        *PROGRAM_WRITABLE
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    #[must_use]
    pub fn program_override() -> Option<PathBuf> {
        PROGRAM_OVERRIDE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The roots [`Self::roots`] answers in place of the system's, `None` to go back to them.
    /// For checks that must not make folders in the user's profile, and for a host that keeps
    /// every program under a folder of its own.
    pub fn set_roots_override(roots: Option<PathRoots>) {
        *ROOTS_OVERRIDE
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = roots;
    }

    #[must_use]
    pub fn roots_override() -> Option<PathRoots> {
        ROOTS_OVERRIDE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether files can be made in `folder`: one is written there and taken away again, so the
    /// folder is left as it was. `false` for a folder that is not there or is read-only, and
    /// always in a browser.
    #[must_use]
    pub fn can_write(folder: &Path) -> bool {
        probe_writable(folder)
    }

    /// The roots the system keeps programs' folders in.
    pub fn roots() -> Result<PathRoots, PlatformError> {
        if let Some(roots) = Self::roots_override() {
            return Ok(roots);
        }
        let home = home_dir();
        PathRoots::resolve(HostOs::current(), home.as_deref(), &|name| {
            std::env::var_os(name)
        })
    }

    /// The folder of a program's settings, made if it is not there.
    pub fn config(name: &str) -> Result<PathBuf, PlatformError> {
        if Self::beside_program() {
            return made(program_dir()?.join(SETTINGS_BESIDE));
        }
        made(Self::roots()?.config.join(named(name)?))
    }

    /// The folder of what a program keeps that is not settings.
    pub fn data(name: &str) -> Result<PathBuf, PlatformError> {
        if Self::beside_program() {
            return made(program_dir()?.join(DATA_BESIDE));
        }
        made(Self::roots()?.data.join(named(name)?))
    }

    /// The folder of a program's state (backups, history, window bounds).
    pub fn state(name: &str) -> Result<PathBuf, PlatformError> {
        if Self::beside_program() {
            return made(program_dir()?.join(DATA_BESIDE));
        }
        made(Self::roots()?.state.join(named(name)?))
    }

    /// The folder of what can be thrown away and made again.
    pub fn cache(name: &str) -> Result<PathBuf, PlatformError> {
        if let Some(over) = Self::cache_directory_override() {
            return made(over);
        }
        if Self::beside_program() {
            return made(program_dir()?.join(CACHE_BESIDE));
        }
        made(Self::roots()?.cache.join(named(name)?))
    }

    /// The folder a program's own files are in: next to the executable, or `Contents/Resources`
    /// of a macOS `.app` that has an `Assets` folder there.
    pub fn program() -> Result<PathBuf, PlatformError> {
        program_dir()
    }
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::env::home_dir().filter(|p| !p.as_os_str().is_empty())
    }
    #[cfg(target_arch = "wasm32")]
    {
        None
    }
}

fn program_dir() -> Result<PathBuf, PlatformError> {
    if let Some(folder) = PlatformPaths::program_override() {
        return Ok(folder);
    }
    PROGRAM
        .get_or_init(|| {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let exe = std::env::current_exe().ok()?;
                let beside = exe.parent()?.to_path_buf();
                if cfg!(target_os = "macos")
                    && beside.file_name().is_some_and(|n| n == "MacOS")
                    && let Some(contents) = beside.parent()
                {
                    let resources = contents.join("Resources");
                    if resources.join("Assets").is_dir() {
                        return Some(resources);
                    }
                }
                Some(beside)
            }
            #[cfg(target_arch = "wasm32")]
            {
                None
            }
        })
        .clone()
        .ok_or(PlatformError::Unsupported {
            feature: "program folder",
            reason: "the program's location is unknown here",
        })
}

fn program_writable() -> bool {
    let Ok(dir) = program_dir() else {
        return false;
    };
    let mut known = PROGRAM_WRITABLE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some((folder, writable)) = known.as_ref()
        && *folder == dir
    {
        return *writable;
    }
    let writable = probe_writable(&dir);
    *known = Some((dir, writable));
    writable
}

fn probe_writable(dir: &Path) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let probe = dir.join(format!(".written{}", std::process::id()));
        let wrote = std::fs::write(&probe, []).is_ok();
        if wrote {
            let _ = std::fs::remove_file(&probe);
        }
        wrote
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = dir;
        false
    }
}

/// Windows' and Apple's folders are named as programs are, the others' in lower case. A name
/// that would leave its parent folder is refused.
fn named(name: &str) -> Result<String, PlatformError> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\', ':', '\0'])
        || name.trim() != name
    {
        return Err(PlatformError::invalid(
            "program folder name",
            format!("{name:?} is empty or has a path separator"),
        ));
    }
    Ok(match HostOs::current() {
        HostOs::Windows | HostOs::Apple => name.to_owned(),
        _ => name.to_lowercase(),
    })
}

/// Makes the folder. Whoever writes in it finds out if it could not be made.
fn made(folder: PathBuf) -> Result<PathBuf, PlatformError> {
    #[cfg(not(target_arch = "wasm32"))]
    let _ = std::fs::create_dir_all(&folder);
    Ok(folder)
}

/// Absolute with `.` and `..` folded away, no disk access except the working directory.
fn normalize(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn names_equal(a: &OsStr, b: &OsStr, case_sensitive: bool) -> bool {
    a == b
        || (!case_sensitive
            && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase())
}

fn components_equal(a: &Path, b: &Path, case_sensitive: bool) -> bool {
    let mut left = a.components();
    let mut right = b.components();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if names_equal(x.as_os_str(), y.as_os_str(), case_sensitive) => {}
            _ => return false,
        }
    }
}

/// Retries brief Windows file-sharing conflicts without retrying unrelated I/O failures.
pub struct FileAccessRetry;

impl FileAccessRetry {
    const DELAYS_MS: [u64; 4] = [10, 25, 50, 100];
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    const ERROR_UNABLE_TO_REMOVE_REPLACED: i32 = 1175;

    /// Runs `operation`, trying again after 10, 25, 50 and 100 ms when Windows says the file is
    /// in use for a moment. Every other error, and every error elsewhere, comes back at once.
    pub fn run<T>(operation: impl FnMut() -> io::Result<T>) -> io::Result<T> {
        Self::run_with(false, operation)
    }

    /// Like [`Self::run`], and also tries up to three more times after 1, 2 and 4 ms when the
    /// file is missing on Windows, as a replace can leave neither version under the name for a
    /// moment.
    pub fn run_retry_missing<T>(operation: impl FnMut() -> io::Result<T>) -> io::Result<T> {
        Self::run_with(true, operation)
    }

    fn run_with<T>(
        retry_missing: bool,
        mut operation: impl FnMut() -> io::Result<T>,
    ) -> io::Result<T> {
        let mut attempt = 0usize;
        loop {
            match operation() {
                Ok(value) => return Ok(value),
                Err(error) => {
                    let wait = if retry_missing
                        && attempt < 3
                        && cfg!(windows)
                        && error.kind() == io::ErrorKind::NotFound
                    {
                        Some(1u64 << attempt)
                    } else if attempt < Self::DELAYS_MS.len() && Self::is_transient(&error) {
                        Some(Self::DELAYS_MS[attempt])
                    } else {
                        None
                    };
                    let Some(ms) = wait else {
                        return Err(error);
                    };
                    if !sleep_ms(ms) {
                        return Err(error);
                    }
                    attempt += 1;
                }
            }
        }
    }

    /// Whether the error is Windows saying another process has the file for a moment (sharing
    /// or lock violation, or a replace that could not remove the old file).
    #[must_use]
    pub fn is_transient(error: &io::Error) -> bool {
        cfg!(windows)
            && matches!(
                error.raw_os_error(),
                Some(
                    Self::ERROR_SHARING_VIOLATION
                        | Self::ERROR_LOCK_VIOLATION
                        | Self::ERROR_UNABLE_TO_REMOVE_REPLACED
                )
            )
    }
}

/// Sleeps where a thread can; a browser's main thread cannot, so it answers `false` and the
/// failure is returned instead of waiting.
fn sleep_ms(ms: u64) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::thread::sleep(std::time::Duration::from_millis(ms));
        true
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = ms;
        false
    }
}
