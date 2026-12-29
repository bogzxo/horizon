use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::paths::{current_dir, is_rooted, lexical_absolute, matches_pattern_host, relative_path};
use crate::source::{ContentSource, next_source_id};

/// Desktop content, including absolute paths opened by tools. With no root it follows the
/// working directory. Paths are resolved lexically (no symlink or existence checks), so `.`
/// and `..` mean the same here as in `Path.GetFullPath`.
#[derive(Clone, Debug)]
pub struct DiskSource {
    root: Option<PathBuf>,
    source_id: u64,
}

impl Default for DiskSource {
    fn default() -> Self {
        Self::new()
    }
}

impl DiskSource {
    pub fn new() -> Self {
        Self {
            root: None,
            source_id: next_source_id(),
        }
    }

    pub fn with_root(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref().to_string_lossy();
        Self {
            root: Some(lexical_absolute(&current_dir(), &root)),
            source_id: next_source_id(),
        }
    }

    pub fn root(&self) -> PathBuf {
        self.root.clone().unwrap_or_else(current_dir)
    }

    fn resolve(&self, path: &str) -> PathBuf {
        lexical_absolute(&self.root(), path)
    }

    /// Listings answer with absolute paths when asked about an absolute directory, and with
    /// paths relative to the root otherwise.
    fn return_path(&self, asked_dir: &str, full: &Path) -> String {
        if is_rooted(asked_dir) {
            full.to_string_lossy().into_owned()
        } else {
            relative_path(&self.root(), full)
                .to_string_lossy()
                .into_owned()
        }
    }
}

impl ContentSource for DiskSource {
    fn disk_path(&self, path: &str) -> Option<PathBuf> {
        Some(self.resolve(path))
    }

    fn open_read(&self, path: &str) -> io::Result<Box<dyn Read + Send>> {
        Ok(Box::new(fs::File::open(self.resolve(path))?))
    }

    fn exists(&self, path: &str) -> bool {
        self.resolve(path).is_file()
    }

    fn dir_exists(&self, path: &str) -> bool {
        self.resolve(path).is_dir()
    }

    fn enumerate_files(&self, directory: &str, pattern: &str, recursive: bool) -> Vec<String> {
        let dir = self.resolve(directory);
        if !dir.is_dir() {
            return Vec::new();
        }
        let mut found = Vec::new();
        collect_files(&dir, pattern, recursive, &mut found);
        found.sort();
        found
            .iter()
            .map(|path| self.return_path(directory, path))
            .collect()
    }

    fn enumerate_dirs(&self, directory: &str) -> Vec<String> {
        let dir = self.resolve(directory);
        let Ok(entries) = fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        found.sort();
        found
            .iter()
            .map(|path| self.return_path(directory, path))
            .collect()
    }

    fn resolve_path(&self, path: &str) -> String {
        self.resolve(path).to_string_lossy().into_owned()
    }

    fn source_id(&self) -> u64 {
        self.source_id
    }

    fn last_write_time_utc(&self, path: &str) -> Option<SystemTime> {
        fs::metadata(self.resolve(path)).ok()?.modified().ok()
    }
}

/// Walks `dir` collecting files whose name matches. Symlinked directories are listed as
/// files would be but never entered, so a link cycle cannot loop the walk.
fn collect_files(dir: &Path, pattern: &str, recursive: bool, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if recursive {
                collect_files(&path, pattern, recursive, out);
            }
        } else if path.is_file() {
            let name = entry.file_name();
            if matches_pattern_host(pattern, &name.to_string_lossy()) {
                out.push(path);
            }
        }
    }
}
