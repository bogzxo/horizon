use std::io::{self, Cursor, Read};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::ContentError;
pub use crate::state::LoadState;

// One implementation of every path rule lives in `paths`; these names stay for existing callers.
pub use crate::paths::{
    file_name, is_rooted as is_absolute_like, is_under_dir, is_within_dir,
    join_content as join_relative, matches_pattern_ignore_case as wildcard_match,
    parent_of as parent_path, path_to_string, to_os_path, try_normalize as try_normalize_path,
};

/// Allocates a process-wide unique non-zero source identity for [`ContentSource::source_id`].
pub fn next_source_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Read-only game files. Paths identify content and need not exist on the host filesystem.
pub trait ContentSource: Send + Sync {
    fn open_read(&self, path: &str) -> io::Result<Box<dyn Read + Send>>;
    fn exists(&self, path: &str) -> bool;
    fn dir_exists(&self, path: &str) -> bool;
    fn enumerate_files(&self, directory: &str, pattern: &str, recursive: bool) -> Vec<String>;
    fn enumerate_dirs(&self, directory: &str) -> Vec<String>;
    /// A canonical path for relative references and cache keys.
    fn resolve_path(&self, path: &str) -> String;
    /// A real writable file location, never a virtual path inside a package.
    fn disk_path(&self, _path: &str) -> Option<std::path::PathBuf> {
        None
    }
    /// Stable non-zero identity distinguishing separate source instances that resolve the same
    /// path (used by source-keyed caches). Returns `0` when unspecified by a custom source.
    fn source_id(&self) -> u64 {
        0
    }
    /// When mutable content changed. Immutable packages return `None`.
    fn last_write_time_utc(&self, _path: &str) -> Option<SystemTime> {
        None
    }
    /// Whether the file can be read now, is on its way, or failed to arrive. Sources that
    /// have everything up front need not override this.
    fn load_state(&self, path: &str) -> LoadState {
        if self.exists(path) {
            LoadState::Loaded
        } else {
            LoadState::Missing
        }
    }
}

pub trait ReadAll: ContentSource {
    fn read_bytes(&self, path: &str) -> io::Result<Vec<u8>> {
        let mut r = self.open_read(path)?;
        let mut buf = Vec::new();
        r.read_to_end(&mut buf)?;
        Ok(buf)
    }

    /// The file as text, decoding a UTF-8, UTF-16 or UTF-32 byte order mark and treating
    /// everything else as UTF-8 (bad bytes become U+FFFD), as a .NET `StreamReader` does.
    fn read_text(&self, path: &str) -> io::Result<String> {
        let bytes = self.read_bytes(path)?;
        decode_text(bytes)
    }

    /// The lines of the file, ended by `\n`, `\r\n` or `\r`, without a trailing empty line.
    fn read_lines(&self, path: &str) -> io::Result<Vec<String>> {
        let text = self.read_text(path)?;
        Ok(split_lines(&text))
    }

    /// Returns a seekable stream (buffers when source stream is not seekable).
    fn open_seekable(&self, path: &str) -> io::Result<Cursor<Vec<u8>>> {
        let bytes = self.read_bytes(path)?;
        Ok(Cursor::new(bytes))
    }
}

impl<T: ContentSource + ?Sized> ReadAll for T {}

/// Decodes text the way `new StreamReader(stream, Encoding.UTF8, detectEncodingFromByteOrderMarks: true)`
/// does: a UTF-32 or UTF-16 byte order mark picks that encoding, a UTF-8 one is dropped, and
/// anything else is UTF-8 with invalid bytes replaced by U+FFFD.
pub fn decode_text(bytes: Vec<u8>) -> io::Result<String> {
    if bytes.starts_with(&[0xFF, 0xFE, 0x00, 0x00]) {
        return decode_utf32(&bytes[4..], u32::from_le_bytes);
    }
    if bytes.starts_with(&[0x00, 0x00, 0xFE, 0xFF]) {
        return decode_utf32(&bytes[4..], u32::from_be_bytes);
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return Ok(decode_utf16(&bytes[2..], u16::from_le_bytes));
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return Ok(decode_utf16(&bytes[2..], u16::from_be_bytes));
    }
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    match std::str::from_utf8(body) {
        Ok(text) => Ok(text.to_owned()),
        Err(_) => Ok(String::from_utf8_lossy(body).into_owned()),
    }
}

fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    char::decode_utf16(bytes.chunks_exact(2).map(|pair| unit([pair[0], pair[1]])))
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

fn decode_utf32(bytes: &[u8], unit: fn([u8; 4]) -> u32) -> io::Result<String> {
    Ok(bytes
        .chunks_exact(4)
        .map(|quad| {
            char::from_u32(unit([quad[0], quad[1], quad[2], quad[3]]))
                .unwrap_or(char::REPLACEMENT_CHARACTER)
        })
        .collect())
}

/// Splits text into lines on `\n`, `\r\n` and lone `\r`, like `TextReader.ReadLine`.
pub fn split_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        match rest.find(['\n', '\r']) {
            Some(end) => {
                lines.push(rest[..end].to_owned());
                let skip = if rest[end..].starts_with("\r\n") {
                    2
                } else {
                    1
                };
                rest = &rest[end + skip..];
            }
            None => {
                lines.push(rest.to_owned());
                break;
            }
        }
    }
    lines
}

/// A file as one installed source names it. `key` tells caches apart and is never opened.
/// It keeps the source it was found in, so reading it again later cannot reach a source that
/// was installed since under the same name.
#[derive(Clone)]
pub struct FoundContent {
    pub source_id: u64,
    pub path: String,
    pub key: String,
    source: Option<Arc<dyn ContentSource>>,
}

impl std::fmt::Debug for FoundContent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FoundContent")
            .field("source_id", &self.source_id)
            .field("path", &self.path)
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

impl FoundContent {
    /// A found file with no source attached (only its identity).
    pub fn new(source_id: u64, path: impl Into<String>) -> Self {
        let path = path.into();
        let key = format!("{source_id}|{path}");
        Self {
            source_id,
            path,
            key,
            source: None,
        }
    }

    fn with_source(source_id: u64, path: String, source: Arc<dyn ContentSource>) -> Self {
        let key = format!("{source_id}|{path}");
        Self {
            source_id,
            path,
            key,
            source: Some(source),
        }
    }

    /// The source this file was found in, if one is attached.
    pub fn source(&self) -> Option<&Arc<dyn ContentSource>> {
        self.source.as_ref()
    }

    fn attached(&self) -> io::Result<&Arc<dyn ContentSource>> {
        self.source.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "this FoundContent has no source attached",
            )
        })
    }

    pub fn open_read(&self) -> io::Result<Box<dyn Read + Send>> {
        self.attached()?.open_read(&self.path)
    }

    pub fn exists(&self) -> bool {
        self.source.as_ref().is_some_and(|s| s.exists(&self.path))
    }

    pub fn read_bytes(&self) -> io::Result<Vec<u8>> {
        self.attached()?.read_bytes(&self.path)
    }

    pub fn last_write_time_utc(&self) -> Option<SystemTime> {
        self.source
            .as_ref()
            .and_then(|s| s.last_write_time_utc(&self.path))
    }
}

fn read<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|e| e.into_inner())
}

fn write<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|e| e.into_inner())
}

type ReloadListener = Arc<dyn Fn(&str) + Send + Sync>;

/// Identifies a reload listener so it can be removed again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ListenerId(u64);

impl ListenerId {
    /// An id for a subscription list of the crate's own (see [`crate::Localization::on_changed`]).
    pub(crate) fn from_raw(raw: u64) -> Self {
        Self(raw)
    }
}

/// [`ContentStore::explain_missing`] for any source: swaps a plain "not found" error for what
/// `source` knows about `path` (`Pending` while it is being fetched, the reason a fetch failed).
/// Other errors pass through.
pub fn explain_missing(
    source: &dyn ContentSource,
    path: &str,
    error: ContentError,
) -> ContentError {
    if !matches!(error, ContentError::NotFound { .. }) {
        return error;
    }
    match source.load_state(path) {
        LoadState::Pending => ContentError::pending(path),
        LoadState::Failed(message) => ContentError::io(path, message),
        LoadState::Loaded | LoadState::Missing => error,
    }
}

/// Installed content source with cache-key versioning and reload notifications.
/// This is the Rust equivalent of C# `ContentFiles`' global source/key behavior,
/// but can also be used as an explicit instance (see [`ContentStore::global`]).
pub struct ContentStore {
    inner: RwLock<InstalledSource>,
    next_listener: AtomicU64,
    reload_listeners: RwLock<Vec<(ListenerId, ReloadListener)>>,
}

struct InstalledSource {
    source: Arc<dyn ContentSource>,
    version: u64,
}

impl ContentStore {
    pub fn new(source: Arc<dyn ContentSource>) -> Self {
        Self {
            inner: RwLock::new(InstalledSource { source, version: 0 }),
            next_listener: AtomicU64::new(1),
            reload_listeners: RwLock::new(Vec::new()),
        }
    }

    /// The process-wide store, reading from the working directory until a source is installed.
    pub fn global() -> &'static ContentStore {
        static GLOBAL: OnceLock<ContentStore> = OnceLock::new();
        GLOBAL.get_or_init(|| ContentStore::new(Arc::new(crate::disk::DiskSource::new())))
    }

    pub fn source(&self) -> Arc<dyn ContentSource> {
        read(&self.inner).source.clone()
    }

    /// Replaces the source. Caches keyed by [`ContentStore::cache_key`] get a new identity.
    pub fn install(&self, source: Arc<dyn ContentSource>) {
        let mut installed = write(&self.inner);
        let version = installed.version + 1;
        *installed = InstalledSource { source, version };
    }

    /// How many times a source has been installed.
    pub fn version(&self) -> u64 {
        read(&self.inner).version
    }

    pub fn resolve_path(&self, path: &str) -> String {
        self.source().resolve_path(path)
    }

    /// A cache identity, never a path to open.
    pub fn cache_key(&self, path: &str) -> String {
        self.find(path).key
    }

    /// Cache key that changes when mutable content changes (for disk hot reload).
    pub fn cache_key_with_mtime(&self, path: &str) -> String {
        let found = self.find(path);
        match found.last_write_time_utc() {
            Some(time) => {
                let nanos = time
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |since| since.as_nanos());
                format!("{}|{nanos}", found.key)
            }
            None => found.key,
        }
    }

    /// The source, canonical path and cache key of a file, all from one installed source.
    pub fn find(&self, path: &str) -> FoundContent {
        let installed = read(&self.inner);
        let resolved = installed.source.resolve_path(path);
        FoundContent::with_source(installed.version, resolved, installed.source.clone())
    }

    pub fn open_read(&self, path: &str) -> io::Result<Box<dyn Read + Send>> {
        self.source().open_read(path)
    }

    pub fn exists(&self, path: &str) -> bool {
        self.source().exists(path)
    }

    pub fn dir_exists(&self, path: &str) -> bool {
        self.source().dir_exists(path)
    }

    pub fn last_write_time_utc(&self, path: &str) -> Option<SystemTime> {
        self.source().last_write_time_utc(path)
    }

    /// Whether the installed source can read the file now, is fetching it, or failed to.
    pub fn load_state(&self, path: &str) -> LoadState {
        self.source().load_state(path)
    }

    /// Swaps a plain "not found" error for what the installed source knows about the path:
    /// `Pending` while it is being fetched, or the reason the fetch failed. Other errors pass
    /// through.
    pub fn explain_missing(&self, path: &str, error: ContentError) -> ContentError {
        explain_missing(&*self.source(), path, error)
    }

    pub fn enumerate_files(&self, directory: &str, pattern: &str, recursive: bool) -> Vec<String> {
        self.source().enumerate_files(directory, pattern, recursive)
    }

    pub fn enumerate_dirs(&self, directory: &str) -> Vec<String> {
        self.source().enumerate_dirs(directory)
    }

    pub fn read_bytes(&self, path: &str) -> io::Result<Vec<u8>> {
        self.source().read_bytes(path)
    }

    pub fn read_text(&self, path: &str) -> io::Result<String> {
        self.source().read_text(path)
    }

    pub fn read_lines(&self, path: &str) -> io::Result<Vec<String>> {
        self.source().read_lines(path)
    }

    /// A seekable stream for decoders that rewind.
    pub fn open_seekable(&self, path: &str) -> io::Result<Cursor<Vec<u8>>> {
        self.source().open_seekable(path)
    }

    /// Registers a listener for [`ContentStore::notify_reloaded`].
    pub fn on_reloaded(&self, listener: ReloadListener) -> ListenerId {
        let id = ListenerId(self.next_listener.fetch_add(1, Ordering::Relaxed));
        write(&self.reload_listeners).push((id, listener));
        id
    }

    /// Removes a listener. Returns whether it was registered.
    pub fn off_reloaded(&self, id: ListenerId) -> bool {
        let mut listeners = write(&self.reload_listeners);
        let before = listeners.len();
        listeners.retain(|(listener, _)| *listener != id);
        listeners.len() != before
    }

    /// Broadcasts a live content reload for `path`. Blank paths are ignored.
    pub fn notify_reloaded(&self, path: &str) {
        if path.trim().is_empty() {
            return;
        }
        let listeners: Vec<ReloadListener> = read(&self.reload_listeners)
            .iter()
            .map(|(_, listener)| listener.clone())
            .collect();
        for listener in listeners {
            listener(path);
        }
    }
}

/// Normalizes a content/package path to canonical forward-slash relative form.
/// Rejects rooted paths and traversal outside root.
pub fn normalize_path(path: &str) -> Result<String, String> {
    if path.is_empty() {
        return Ok(String::new());
    }
    if crate::paths::is_rooted(path) {
        return Err("A package path must be relative.".to_owned());
    }
    crate::paths::normalize_relative(path).map_err(|e| e.to_string())
}
