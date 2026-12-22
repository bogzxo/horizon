use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Cursor, Read};
use std::sync::Arc;

use crate::error::ContentError;
use crate::paths::{
    current_dir, is_canonical, is_rooted, is_under_dir, is_within_dir, lexical_absolute,
    matches_pattern, normalize_relative, parent_of, path_to_string, strip_prefix_path, to_os_path,
};
use crate::source::{ContentSource, next_source_id, normalize_path};

/// In-memory indexed content source (a package).
/// Paths are canonicalized with forward slashes and are case-sensitive on every host.
///
/// Cloning allocates a fresh [`ContentSource::source_id`] because clones own independent maps;
/// mutating entries via [`MemorySource::insert`] or [`MemorySource::remove`] also advances the ID
/// so source-keyed caches cannot serve stale assets.
#[derive(Debug)]
pub struct MemorySource {
    files: BTreeMap<String, Arc<[u8]>>,
    dirs: BTreeSet<String>,
    /// Where the package sits on the disk, so absolute paths into it resolve (as `diskRoot`).
    disk_root: Option<String>,
    source_id: u64,
}

impl Clone for MemorySource {
    fn clone(&self) -> Self {
        Self {
            files: self.files.clone(),
            dirs: self.dirs.clone(),
            disk_root: self.disk_root.clone(),
            source_id: next_source_id(),
        }
    }
}

impl MemorySource {
    pub fn new() -> Self {
        Self {
            files: BTreeMap::new(),
            dirs: BTreeSet::from([String::new()]),
            disk_root: None,
            source_id: next_source_id(),
        }
    }

    /// Makes absolute paths under `root` addressable and has listings of them answer with
    /// absolute paths too, so an overlay with a disk source lists a file once.
    pub fn with_disk_root(mut self, root: impl AsRef<str>) -> Self {
        let absolute = lexical_absolute(&current_dir(), root.as_ref());
        self.disk_root = Some(path_to_string(&absolute));
        self
    }

    pub fn source_id(&self) -> u64 {
        self.source_id
    }

    /// How many files the package holds.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Every file path in the package, in order.
    pub fn files(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    pub fn insert(
        &mut self,
        path: impl AsRef<str>,
        bytes: impl Into<Vec<u8>>,
    ) -> Result<(), String> {
        let normalized = normalize_path(path.as_ref())?;
        if normalized.is_empty() {
            return Err("empty path".to_owned());
        }
        self.add_dirs_for(&normalized);
        self.files.insert(normalized, Arc::from(bytes.into()));
        self.source_id = next_source_id();
        Ok(())
    }

    /// The bytes of a file without copying them (shared with the package).
    pub fn get(&self, path: &str) -> Option<Arc<[u8]>> {
        let key = self.resolve(path).ok()?;
        self.files.get(key.as_ref()).cloned()
    }

    /// Removes a file. Returns whether it was there. Empty directories stay.
    pub fn remove(&mut self, path: &str) -> bool {
        match self.resolve(path) {
            Ok(key) => {
                let removed = self.files.remove(key.as_ref()).is_some();
                if removed {
                    self.source_id = next_source_id();
                }
                removed
            }
            Err(_) => false,
        }
    }

    pub fn from_entries<I, P, B>(entries: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = (P, B)>,
        P: AsRef<str>,
        B: Into<Vec<u8>>,
    {
        let mut s = Self::new();
        for (p, b) in entries {
            s.insert(p, b)?;
        }
        Ok(s)
    }

    /// Convenience for embedded/WASM assets compiled into the binary.
    pub fn from_embedded(entries: &[(&str, &[u8])]) -> Result<Self, String> {
        let mut s = Self::new();
        for (p, b) in entries {
            s.insert(*p, b.to_vec())?;
        }
        Ok(s)
    }

    fn add_dirs_for(&mut self, file: &str) {
        let mut dir = parent_of(file);
        loop {
            if !self.dirs.insert(dir.to_owned()) || dir.is_empty() {
                break;
            }
            dir = parent_of(dir);
        }
    }

    /// The key the index keeps `path` by. A path already in that form is handed back as is.
    fn resolve<'a>(&self, path: &'a str) -> Result<Cow<'a, str>, ContentError> {
        if is_canonical(path) {
            return Ok(Cow::Borrowed(path));
        }
        if !is_rooted(path) {
            return normalize_relative(path).map(Cow::Owned);
        }
        let Some(root) = &self.disk_root else {
            return Err(ContentError::invalid_path(
                path,
                "A package path must be relative.",
            ));
        };
        let relative = strip_prefix_path(path, root).ok_or_else(|| {
            ContentError::invalid_path(path, "The path is outside of the package.")
        })?;
        normalize_relative(&relative).map(Cow::Owned)
    }

    fn returned_path(&self, asked: &str, canonical: &str) -> String {
        match &self.disk_root {
            Some(root) if is_rooted(asked) => {
                let root = to_os_path(root);
                let joined = if canonical.is_empty() {
                    root
                } else {
                    root.join(to_os_path(canonical))
                };
                joined.to_string_lossy().into_owned()
            }
            _ => canonical.to_owned(),
        }
    }
}

impl Default for MemorySource {
    fn default() -> Self {
        Self::new()
    }
}

impl ContentSource for MemorySource {
    fn open_read(&self, path: &str) -> io::Result<Box<dyn Read + Send>> {
        let key = self.resolve(path)?;
        let bytes = self
            .files
            .get(key.as_ref())
            .ok_or_else(|| ContentError::not_found(path))?;
        Ok(Box::new(Cursor::new(bytes.clone())))
    }

    fn exists(&self, path: &str) -> bool {
        self.resolve(path)
            .is_ok_and(|key| self.files.contains_key(key.as_ref()))
    }

    fn dir_exists(&self, path: &str) -> bool {
        self.resolve(path)
            .is_ok_and(|key| self.dirs.contains(key.as_ref()))
    }

    fn enumerate_files(&self, directory: &str, pattern: &str, recursive: bool) -> Vec<String> {
        let Ok(dir) = self.resolve(directory) else {
            return Vec::new();
        };
        if !self.dirs.contains(dir.as_ref()) {
            return Vec::new();
        }
        // Patterns mean what they mean to Directory.EnumerateFiles, case sensitive here.
        self.files
            .keys()
            .filter(|path| {
                let inside = if recursive {
                    is_under_dir(path, &dir)
                } else {
                    is_within_dir(path, &dir)
                };
                inside && matches_pattern(pattern, path.rsplit('/').next().unwrap_or(path))
            })
            .map(|path| self.returned_path(directory, path))
            .collect()
    }

    fn enumerate_dirs(&self, directory: &str) -> Vec<String> {
        let Ok(dir) = self.resolve(directory) else {
            return Vec::new();
        };
        if !self.dirs.contains(dir.as_ref()) {
            return Vec::new();
        }
        self.dirs
            .iter()
            .filter(|path| !path.is_empty() && is_within_dir(path, &dir))
            .map(|path| self.returned_path(directory, path))
            .collect()
    }

    fn resolve_path(&self, path: &str) -> String {
        match self.resolve(path) {
            Ok(key) => key.into_owned(),
            Err(_) => path.to_owned(),
        }
    }

    fn source_id(&self) -> u64 {
        self.source_id
    }
}
