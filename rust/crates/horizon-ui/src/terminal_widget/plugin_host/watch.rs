//! Noticing that the files the plugin host reads were changed, for an application that has no file-watching service of
//! its own to tell it. It never starts a thread (a browser has none): the application's update gives it the time that
//! passed, and once an interval has passed it looks at the settings file, the keys files and what is in the folders of
//! the user's plugins, and says which of them moved since it last looked.
//!
//! It is something to switch on (`TerminalPluginHost::watch_files`), not something that happens. An application that
//! has an operating system watcher tells the host with `note_changed` and never needs this; with this on, an idle
//! application is woken once an interval to look at a handful of files, and asks [`FilePoller::next_in`] when.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// How often it looks unless told, in seconds.
pub const DEFAULT_INTERVAL: f32 = 1.0;

/// How deep into a plugin's folder it looks, and how many files it follows in all, so a folder somebody put a whole
/// project in costs no more than a plugin does.
const MAX_DEPTH: usize = 4;
const MAX_FILES: usize = 2048;

type Stamp = (Option<SystemTime>, u64);

/// What it saw the last time it looked.
#[derive(Debug)]
pub struct FilePoller {
    interval: f32,
    waited: f32,
    seen: BTreeMap<PathBuf, Stamp>,
    primed: bool,
}

impl FilePoller {
    /// A poller that looks every `interval` seconds, at least a tenth of one.
    #[must_use]
    pub fn new(interval: f32) -> Self {
        Self {
            interval: if interval.is_finite() {
                interval.max(0.1)
            } else {
                DEFAULT_INTERVAL
            },
            waited: 0.0,
            seen: BTreeMap::new(),
            primed: false,
        }
    }

    /// How long until it looks, in seconds.
    #[must_use]
    pub fn next_in(&self) -> f32 {
        (self.interval - self.waited).max(0.0)
    }

    /// Time passing. When an interval has passed it asks for what to look at (`targets` gives the files and the folders
    /// of plugins) and returns the paths that were made, changed or removed since the last look. The first look only
    /// remembers.
    pub fn advance(
        &mut self,
        seconds: f32,
        targets: impl FnOnce() -> (Vec<PathBuf>, Vec<PathBuf>),
    ) -> Vec<PathBuf> {
        if seconds.is_finite() && seconds > 0.0 {
            self.waited += seconds;
        }
        if self.waited < self.interval {
            return Vec::new();
        }
        self.waited = 0.0;
        let (files, folders) = targets();
        let now = look(&files, &folders);
        let mut changed = Vec::new();
        if self.primed {
            for (path, stamp) in &now {
                if self.seen.get(path) != Some(stamp) {
                    changed.push(path.clone());
                }
            }
            for path in self.seen.keys() {
                if !now.contains_key(path) {
                    changed.push(path.clone());
                }
            }
        }
        self.seen = now;
        self.primed = true;
        changed
    }
}

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    meta.is_file().then(|| (meta.modified().ok(), meta.len()))
}

fn look(files: &[PathBuf], folders: &[PathBuf]) -> BTreeMap<PathBuf, Stamp> {
    let mut seen = BTreeMap::new();
    for file in files {
        if let Some(stamp) = stamp(file) {
            seen.insert(file.clone(), stamp);
        }
    }
    for folder in folders {
        walk(folder, 0, &mut seen);
    }
    seen
}

fn walk(folder: &Path, depth: usize, seen: &mut BTreeMap<PathBuf, Stamp>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if seen.len() >= MAX_FILES {
            return;
        }
        if path.is_dir() {
            if depth < MAX_DEPTH {
                walk(&path, depth + 1, seen);
            }
        } else if let Some(stamp) = stamp(&path) {
            seen.insert(path, stamp);
        }
    }
}
