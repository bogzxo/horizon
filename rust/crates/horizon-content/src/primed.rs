//! A content source whose bytes arrive after it is installed.
//!
//! A browser has no file system and cannot block on a download, so the files a scene needs are
//! fetched first (see [`crate::FetchSource`]) and read synchronously afterwards, exactly as the
//! rest of the engine reads any other [`ContentSource`]. Until a file arrives a read says
//! [`ContentError::Pending`], and a fetch that failed says why, so a loading screen can tell
//! "not yet" from "never".

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use crate::error::ContentError;
use crate::memory::MemorySource;
use crate::paths::{is_rooted, normalize_relative};
use crate::source::{ContentSource, LoadState};

/// The most bytes a [`PrimedSource`] keeps unless told otherwise (512 MiB).
pub const DEFAULT_MAX_TOTAL_BYTES: usize = 512 * 1024 * 1024;

/// What priming a path changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Primed {
    /// The path had no bytes before.
    Added,
    /// The path had other bytes before. Caches keyed by it are stale.
    Replaced,
    /// The path already had exactly these bytes.
    Unchanged,
}

#[derive(Debug)]
enum Slot {
    Pending,
    Failed(String),
}

#[derive(Debug)]
struct Inner {
    files: MemorySource,
    slots: BTreeMap<String, Slot>,
    total: usize,
    max_total: usize,
}

/// The key a package path is kept under. A rooted path names nothing in a package.
fn key_of(path: &str) -> Result<String, ContentError> {
    if is_rooted(path) {
        return Err(ContentError::invalid_path(
            path,
            "A package path must be relative.",
        ));
    }
    normalize_relative(path)
}

/// Shared handle to a growing in-memory package. Clones see the same files, so one clone can be
/// installed in a [`crate::ContentStore`] while another is filled by a fetch.
#[derive(Debug, Clone)]
pub struct PrimedSource {
    inner: Arc<RwLock<Inner>>,
}

impl Default for PrimedSource {
    fn default() -> Self {
        Self::new()
    }
}

impl PrimedSource {
    pub fn new() -> Self {
        Self::with_limit(DEFAULT_MAX_TOTAL_BYTES)
    }

    /// A source that refuses bytes past `max_total_bytes` in all.
    pub fn with_limit(max_total_bytes: usize) -> Self {
        Self {
            inner: Arc::new(RwLock::new(Inner {
                files: MemorySource::new(),
                slots: BTreeMap::new(),
                total: 0,
                max_total: max_total_bytes,
            })),
        }
    }

    fn read(&self) -> RwLockReadGuard<'_, Inner> {
        self.inner.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> RwLockWriteGuard<'_, Inner> {
        self.inner.write().unwrap_or_else(|e| e.into_inner())
    }

    /// How many files are readable.
    pub fn len(&self) -> usize {
        self.read().files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.read().files.is_empty()
    }

    /// Bytes held.
    pub fn total_bytes(&self) -> usize {
        self.read().total
    }

    /// Notes that a fetch for `path` started. A file that is already readable stays readable.
    pub fn mark_pending(&self, path: &str) -> Result<(), ContentError> {
        let key = key_of(path)?;
        let mut inner = self.write();
        if !inner.files.exists(&key) {
            inner.slots.insert(key, Slot::Pending);
        }
        Ok(())
    }

    /// Notes that a fetch for `path` ended in an error. A file that is already readable keeps its
    /// old bytes (a failed refresh does not take a working asset away).
    /// A path that is no path of a package (rooted, or leaving it) is ignored, as `forget` and the
    /// lookups treat it: nothing is ever noted under a name that cannot be read.
    pub fn mark_failed(&self, path: &str, message: impl Into<String>) {
        let Ok(key) = key_of(path) else {
            return;
        };
        let mut inner = self.write();
        if !inner.files.exists(&key) {
            inner.slots.insert(key, Slot::Failed(message.into()));
        }
    }

    /// Stores the bytes of `path`, making it readable and clearing any pending or failed note.
    pub fn prime(&self, path: &str, bytes: impl Into<Vec<u8>>) -> Result<Primed, ContentError> {
        let key = key_of(path)?;
        let bytes: Vec<u8> = bytes.into();
        let mut inner = self.write();
        let old = inner.files.get(&key);
        if old.as_deref() == Some(bytes.as_slice()) {
            inner.slots.remove(&key);
            return Ok(Primed::Unchanged);
        }
        let old_len = old.as_ref().map_or(0, |b| b.len());
        let total = inner.total - old_len;
        if total
            .checked_add(bytes.len())
            .is_none_or(|t| t > inner.max_total)
        {
            let message = format!(
                "the {} byte limit of the source would be exceeded by {} bytes",
                inner.max_total,
                bytes.len()
            );
            if old.is_none() {
                inner.slots.insert(key, Slot::Failed(message.clone()));
            }
            return Err(ContentError::io(path, message));
        }
        let new_len = bytes.len();
        inner
            .files
            .insert(&key, bytes)
            .map_err(|reason| ContentError::invalid_path(path, reason))?;
        inner.total = total + new_len;
        inner.slots.remove(&key);
        Ok(if old.is_some() {
            Primed::Replaced
        } else {
            Primed::Added
        })
    }

    /// Drops a file and any note about it. Returns whether bytes were held.
    pub fn forget(&self, path: &str) -> bool {
        let Ok(key) = key_of(path) else {
            return false;
        };
        let mut inner = self.write();
        inner.slots.remove(&key);
        let len = inner.files.get(&key).map(|b| b.len());
        let removed = inner.files.remove(&key);
        if let Some(len) = len {
            inner.total = inner.total.saturating_sub(len);
        }
        removed
    }

    /// The paths whose fetch has not finished.
    pub fn pending(&self) -> Vec<String> {
        self.read()
            .slots
            .iter()
            .filter(|(_, slot)| matches!(slot, Slot::Pending))
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// The paths whose fetch failed, with the reason.
    pub fn failures(&self) -> Vec<(String, String)> {
        self.read()
            .slots
            .iter()
            .filter_map(|(path, slot)| match slot {
                Slot::Failed(message) => Some((path.clone(), message.clone())),
                Slot::Pending => None,
            })
            .collect()
    }

    /// The error a read of `path` gives when it has no bytes.
    fn unreadable(inner: &Inner, path: &str) -> ContentError {
        let key = match key_of(path) {
            Ok(key) => key,
            Err(invalid) => return invalid,
        };
        match inner.slots.get(&key) {
            Some(Slot::Pending) => ContentError::pending(path),
            Some(Slot::Failed(message)) => ContentError::io(path, message.clone()),
            None => ContentError::not_found(path),
        }
    }
}

impl ContentSource for PrimedSource {
    fn open_read(&self, path: &str) -> io::Result<Box<dyn Read + Send>> {
        let inner = self.read();
        match inner.files.open_read(path) {
            Ok(reader) => Ok(reader),
            Err(_) => Err(Self::unreadable(&inner, path).into()),
        }
    }

    fn exists(&self, path: &str) -> bool {
        self.read().files.exists(path)
    }

    fn dir_exists(&self, path: &str) -> bool {
        self.read().files.dir_exists(path)
    }

    fn enumerate_files(&self, directory: &str, pattern: &str, recursive: bool) -> Vec<String> {
        self.read()
            .files
            .enumerate_files(directory, pattern, recursive)
    }

    fn enumerate_dirs(&self, directory: &str) -> Vec<String> {
        self.read().files.enumerate_dirs(directory)
    }

    fn resolve_path(&self, path: &str) -> String {
        self.read().files.resolve_path(path)
    }

    fn source_id(&self) -> u64 {
        self.read().files.source_id()
    }

    fn load_state(&self, path: &str) -> LoadState {
        let inner = self.read();
        if inner.files.exists(path) {
            return LoadState::Loaded;
        }
        let Ok(key) = key_of(path) else {
            return LoadState::Missing;
        };
        match inner.slots.get(&key) {
            Some(Slot::Pending) => LoadState::Pending,
            Some(Slot::Failed(message)) => LoadState::Failed(message.clone()),
            None => LoadState::Missing,
        }
    }
}
