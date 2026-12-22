use std::collections::HashSet;
use std::io::{self, Read};
use std::time::SystemTime;

use crate::paths::{current_dir, is_rooted, lexical_absolute};
use crate::source::{ContentSource, LoadState, next_source_id};

/// Sources in priority order. Loose desktop assets can override files shipped inside a package.
pub struct OverlaySource {
    sources: Vec<Box<dyn ContentSource>>,
    source_id: u64,
}

impl OverlaySource {
    pub fn new(sources: Vec<Box<dyn ContentSource>>) -> Result<Self, &'static str> {
        if sources.is_empty() {
            return Err("At least one content source is required.");
        }
        Ok(Self {
            sources,
            source_id: next_source_id(),
        })
    }

    fn owner(&self, path: &str) -> &dyn ContentSource {
        for s in &self.sources {
            if s.exists(path) || s.dir_exists(path) {
                return s.as_ref();
            }
        }
        self.sources[0].as_ref()
    }

    fn holder_of(&self, path: &str) -> &dyn ContentSource {
        for s in &self.sources {
            if s.exists(path) {
                return s.as_ref();
            }
        }
        self.sources[0].as_ref()
    }
}

fn distinct_key(path: &str) -> String {
    let norm = path.replace('\\', "/");
    if cfg!(windows) {
        norm.to_ascii_lowercase()
    } else {
        norm
    }
}

fn distinct(paths: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::<String>::new();
    let mut out = Vec::new();
    for p in paths {
        if seen.insert(distinct_key(&p)) {
            out.push(p);
        }
    }
    out
}

impl ContentSource for OverlaySource {
    fn open_read(&self, path: &str) -> io::Result<Box<dyn Read + Send>> {
        self.holder_of(path).open_read(path)
    }

    fn exists(&self, path: &str) -> bool {
        self.sources.iter().any(|s| s.exists(path))
    }

    fn dir_exists(&self, path: &str) -> bool {
        self.sources.iter().any(|s| s.dir_exists(path))
    }

    fn enumerate_files(&self, directory: &str, pattern: &str, recursive: bool) -> Vec<String> {
        let mut all = Vec::new();
        for s in &self.sources {
            if s.dir_exists(directory) {
                all.extend(s.enumerate_files(directory, pattern, recursive));
            }
        }
        // preserve priority order, then distinct
        // keep stable: distinct preserves first occurrence.
        distinct(all)
    }

    fn enumerate_dirs(&self, directory: &str) -> Vec<String> {
        let mut all = Vec::new();
        for s in &self.sources {
            if s.dir_exists(directory) {
                all.extend(s.enumerate_dirs(directory));
            }
        }
        distinct(all)
    }

    fn resolve_path(&self, path: &str) -> String {
        if is_rooted(path) {
            return lexical_absolute(&current_dir(), path)
                .to_string_lossy()
                .into_owned();
        }
        self.owner(path).resolve_path(path)
    }

    fn source_id(&self) -> u64 {
        self.source_id
    }

    fn last_write_time_utc(&self, path: &str) -> Option<SystemTime> {
        // The owner, as C# `OverlayContent.GetLastWriteTimeUtc` asks: a folder has a time too, and
        // it is the time of the first source that has it.
        self.owner(path).last_write_time_utc(path)
    }

    fn load_state(&self, path: &str) -> LoadState {
        self.sources
            .iter()
            .map(|s| s.load_state(path))
            .fold(LoadState::Missing, LoadState::best)
    }
}
