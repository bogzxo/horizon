//! Writable host storage, separate from packaged content: files on disk where there are files,
//! the browser's local storage where there are not. Saves replace the old one only after a
//! complete write. Mirrors C# `IPlatformStorage`, `DiskStorage` and `PlatformStorage`.

use super::error::PlatformError;
#[cfg(not(target_arch = "wasm32"))]
use super::paths::{FileAccessRetry, PlatformPaths};
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

/// What a storage backend can promise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageCapabilities {
    /// A save is still there after the program ends.
    pub persistent: bool,
    /// The paths are real files other programs can see.
    pub file_system: bool,
    /// A save that fails half way leaves the previous one intact.
    pub atomic_replace: bool,
}

/// A pending save. Dropping it without [`StorageWrite::commit`] leaves the previous save intact.
pub trait StorageWrite: Write + Send {
    /// Makes the save the one at the path.
    fn commit(self: Box<Self>) -> Result<(), PlatformError>;
}

/// Writable host storage. Paths from [`StorageBackend::config`] and its siblings are the only
/// ones a caller needs to know; what they mean (a folder, a key prefix) is the backend's.
pub trait StorageBackend: Send + Sync {
    fn kind(&self) -> &'static str;
    fn capabilities(&self) -> StorageCapabilities;
    fn config(&self, name: &str) -> Result<PathBuf, PlatformError>;
    fn data(&self, name: &str) -> Result<PathBuf, PlatformError>;
    fn state(&self, name: &str) -> Result<PathBuf, PlatformError>;
    fn cache(&self, name: &str) -> Result<PathBuf, PlatformError>;
    fn exists(&self, path: &Path) -> bool;
    fn read(&self, path: &Path) -> Result<Vec<u8>, PlatformError>;
    fn begin_write(&self, path: &Path) -> Result<Box<dyn StorageWrite>, PlatformError>;
    /// Takes a save away. Nothing happens when it is not there.
    fn delete(&self, path: &Path) -> Result<(), PlatformError>;
}

/// Files in the system's folders (see [`PlatformPaths`]); a save is written to a file of its own
/// beside the old one, flushed to the disk and moved over it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, Default)]
pub struct DiskStorage;

#[cfg(not(target_arch = "wasm32"))]
impl DiskStorage {
    /// For files that are checked when they are read and can be made again. They too are whole or not there, but they don't
    /// wait for the disk, which takes about 200 ms a file on a hard disk with others at work. Only a computer that loses
    /// its power can leave one that is damaged.
    pub fn begin_replaceable(path: &Path) -> Result<Box<dyn StorageWrite>, PlatformError> {
        Self::begin(path, false)
    }

    fn begin(path: &Path, flushed: bool) -> Result<Box<dyn StorageWrite>, PlatformError> {
        let target =
            std::path::absolute(path).map_err(|e| PlatformError::io("resolve", path, &e))?;
        if let Some(folder) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(folder)
                .map_err(|e| PlatformError::io("create folder", folder, &e))?;
        }
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let unique = format!(
            "{:x}{:x}{:x}",
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        );
        let mut name = target
            .file_name()
            .map(std::ffi::OsStr::to_os_string)
            .unwrap_or_default();
        name.push(format!(".{unique}.tmp"));
        let temporary = target.with_file_name(name);
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|e| PlatformError::io("create", &temporary, &e))?;
        Ok(Box::new(DiskWrite {
            file: Some(file),
            temporary,
            target,
            flushed,
            committed: false,
        }))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl StorageBackend for DiskStorage {
    fn kind(&self) -> &'static str {
        "disk"
    }

    fn capabilities(&self) -> StorageCapabilities {
        StorageCapabilities {
            persistent: true,
            file_system: true,
            atomic_replace: true,
        }
    }

    fn config(&self, name: &str) -> Result<PathBuf, PlatformError> {
        PlatformPaths::config(name)
    }

    fn data(&self, name: &str) -> Result<PathBuf, PlatformError> {
        PlatformPaths::data(name)
    }

    fn state(&self, name: &str) -> Result<PathBuf, PlatformError> {
        PlatformPaths::state(name)
    }

    fn cache(&self, name: &str) -> Result<PathBuf, PlatformError> {
        PlatformPaths::cache(name)
    }

    fn exists(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, PlatformError> {
        FileAccessRetry::run(|| std::fs::read(path))
            .map_err(|e| PlatformError::io("read", path, &e))
    }

    fn begin_write(&self, path: &Path) -> Result<Box<dyn StorageWrite>, PlatformError> {
        Self::begin(path, true)
    }

    fn delete(&self, path: &Path) -> Result<(), PlatformError> {
        match FileAccessRetry::run(|| std::fs::remove_file(path)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(PlatformError::io("delete", path, &e)),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct DiskWrite {
    file: Option<std::fs::File>,
    temporary: PathBuf,
    target: PathBuf,
    /// Whether [`StorageWrite::commit`] waits until the disk has it.
    flushed: bool,
    committed: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Write for DiskWrite {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.file {
            Some(f) => f.write(buf),
            None => Err(io::Error::other("save already committed")),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.file {
            Some(f) => f.flush(),
            None => Ok(()),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl StorageWrite for DiskWrite {
    fn commit(mut self: Box<Self>) -> Result<(), PlatformError> {
        let Some(file) = self.file.take() else {
            return Err(PlatformError::invalid("save", "it was already committed"));
        };
        if self.flushed {
            file.sync_all()
                .map_err(|e| PlatformError::io("flush", &self.temporary, &e))?;
        }
        drop(file);
        FileAccessRetry::run_retry_missing(|| std::fs::rename(&self.temporary, &self.target))
            .map_err(|e| PlatformError::io("replace", &self.target, &e))?;
        self.committed = true;
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for DiskWrite {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        // A write that failed half way is no reason to keep the temporary file.
        drop(self.file.take());
        let _ = std::fs::remove_file(&self.temporary);
    }
}

/// Saves held in memory for as long as the program runs. A host with no better place (a browser
/// that denies local storage) or a program that wants nothing kept installs it, and
/// [`StorageCapabilities::persistent`] says so.
#[derive(Debug, Default)]
pub struct MemoryStorage {
    files: Mutex<HashMap<PathBuf, Vec<u8>>>,
}

impl MemoryStorage {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn folder(kind: &str, name: &str) -> Result<PathBuf, PlatformError> {
        validate_name(name)?;
        Ok(PathBuf::from("/horizon").join(kind).join(name))
    }
}

fn validate_name(name: &str) -> Result<(), PlatformError> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return Err(PlatformError::invalid(
            "program folder name",
            format!("{name:?} is empty or has a path separator"),
        ));
    }
    Ok(())
}

struct MemoryWrite {
    store: Arc<MemoryStorage>,
    path: PathBuf,
    bytes: Vec<u8>,
}

impl Write for MemoryWrite {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl StorageWrite for MemoryWrite {
    fn commit(self: Box<Self>) -> Result<(), PlatformError> {
        let MemoryWrite { store, path, bytes } = *self;
        store
            .files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(path, bytes);
        Ok(())
    }
}

/// [`MemoryStorage`] is shared by its writes, so the backend is the `Arc`.
impl StorageBackend for Arc<MemoryStorage> {
    fn kind(&self) -> &'static str {
        "memory"
    }

    fn capabilities(&self) -> StorageCapabilities {
        StorageCapabilities {
            persistent: false,
            file_system: false,
            atomic_replace: true,
        }
    }

    fn config(&self, name: &str) -> Result<PathBuf, PlatformError> {
        MemoryStorage::folder("config", name)
    }

    fn data(&self, name: &str) -> Result<PathBuf, PlatformError> {
        MemoryStorage::folder("data", name)
    }

    fn state(&self, name: &str) -> Result<PathBuf, PlatformError> {
        MemoryStorage::folder("state", name)
    }

    fn cache(&self, name: &str) -> Result<PathBuf, PlatformError> {
        MemoryStorage::folder("cache", name)
    }

    fn exists(&self, path: &Path) -> bool {
        self.files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(path)
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, PlatformError> {
        self.files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(path)
            .cloned()
            .ok_or_else(|| PlatformError::io("read", path, &io::ErrorKind::NotFound.into()))
    }

    fn begin_write(&self, path: &Path) -> Result<Box<dyn StorageWrite>, PlatformError> {
        Ok(Box::new(MemoryWrite {
            store: Arc::clone(self),
            path: path.to_path_buf(),
            bytes: Vec::new(),
        }))
    }

    fn delete(&self, path: &Path) -> Result<(), PlatformError> {
        self.files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(path);
        Ok(())
    }
}

/// The browser's `localStorage`, one key (`horizon:` and the path) for each save, the bytes in
/// base64 as it holds text only. Reached through `js-sys` reflection, so it needs no `web-sys`
/// feature. The browser limits it to a few megabytes and says so when `setItem` throws, which
/// comes back as [`PlatformError::Backend`].
#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy, Debug, Default)]
pub struct BrowserStorage;

#[cfg(target_arch = "wasm32")]
mod web {
    use super::PlatformError;
    use js_sys::{Function, Reflect};
    use wasm_bindgen::{JsCast, JsValue};

    const PREFIX: &str = "horizon:";

    pub(super) fn describe(error: &JsValue) -> String {
        error
            .as_string()
            .or_else(|| {
                Reflect::get(error, &JsValue::from_str("message"))
                    .ok()
                    .and_then(|m| m.as_string())
            })
            .unwrap_or_else(|| "the browser refused".to_owned())
    }

    pub(super) fn local_storage() -> Result<JsValue, PlatformError> {
        let storage = Reflect::get(&js_sys::global(), &JsValue::from_str("localStorage"))
            .map_err(|e| PlatformError::backend("browser storage", describe(&e)))?;
        if storage.is_undefined() || storage.is_null() {
            return Err(PlatformError::Unsupported {
                feature: "browser storage",
                reason: "localStorage is not available in this context (worker, or blocked)",
            });
        }
        Ok(storage)
    }

    fn call(storage: &JsValue, method: &str, args: &[&str]) -> Result<JsValue, PlatformError> {
        let function: Function = Reflect::get(storage, &JsValue::from_str(method))
            .map_err(|e| PlatformError::backend("browser storage", describe(&e)))?
            .dyn_into()
            .map_err(|_| PlatformError::Unsupported {
                feature: "browser storage",
                reason: "localStorage lacks the Storage methods",
            })?;
        let result = match args {
            [a] => function.call1(storage, &JsValue::from_str(a)),
            [a, b] => function.call2(storage, &JsValue::from_str(a), &JsValue::from_str(b)),
            _ => function.call0(storage),
        };
        result.map_err(|e| PlatformError::backend("browser storage", describe(&e)))
    }

    pub(super) fn key(path: &std::path::Path) -> String {
        format!("{PREFIX}{}", path.to_string_lossy().replace('\\', "/"))
    }

    pub(super) fn get(path: &std::path::Path) -> Result<Option<String>, PlatformError> {
        let storage = local_storage()?;
        Ok(call(&storage, "getItem", &[&key(path)])?.as_string())
    }

    pub(super) fn set(path: &std::path::Path, value: &str) -> Result<(), PlatformError> {
        let storage = local_storage()?;
        call(&storage, "setItem", &[&key(path), value]).map(|_| ())
    }

    pub(super) fn remove(path: &std::path::Path) -> Result<(), PlatformError> {
        let storage = local_storage()?;
        call(&storage, "removeItem", &[&key(path)]).map(|_| ())
    }

    pub(super) fn available() -> bool {
        local_storage().is_ok()
    }
}

#[cfg(target_arch = "wasm32")]
impl BrowserStorage {
    /// Whether this context has `localStorage` to save into.
    #[must_use]
    pub fn is_available() -> bool {
        web::available()
    }

    fn folder(kind: &str, name: &str) -> Result<PathBuf, PlatformError> {
        validate_name(name)?;
        Ok(PathBuf::from(kind).join(name))
    }
}

#[cfg(target_arch = "wasm32")]
struct BrowserWrite {
    path: PathBuf,
    bytes: Vec<u8>,
}

#[cfg(target_arch = "wasm32")]
impl Write for BrowserWrite {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(target_arch = "wasm32")]
impl StorageWrite for BrowserWrite {
    fn commit(self: Box<Self>) -> Result<(), PlatformError> {
        // One setItem replaces the value or throws, so a failed save leaves the old one.
        web::set(&self.path, &base64_encode(&self.bytes))
    }
}

#[cfg(target_arch = "wasm32")]
impl StorageBackend for BrowserStorage {
    fn kind(&self) -> &'static str {
        "browser local storage"
    }

    fn capabilities(&self) -> StorageCapabilities {
        StorageCapabilities {
            persistent: web::available(),
            file_system: false,
            atomic_replace: true,
        }
    }

    fn config(&self, name: &str) -> Result<PathBuf, PlatformError> {
        Self::folder("config", name)
    }

    fn data(&self, name: &str) -> Result<PathBuf, PlatformError> {
        Self::folder("data", name)
    }

    fn state(&self, name: &str) -> Result<PathBuf, PlatformError> {
        Self::folder("state", name)
    }

    fn cache(&self, name: &str) -> Result<PathBuf, PlatformError> {
        Self::folder("cache", name)
    }

    fn exists(&self, path: &Path) -> bool {
        web::get(path).is_ok_and(|v| v.is_some())
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, PlatformError> {
        let text = web::get(path)?
            .ok_or_else(|| PlatformError::io("read", path, &io::ErrorKind::NotFound.into()))?;
        base64_decode(&text).ok_or_else(|| {
            PlatformError::invalid("browser storage value", "it is not a Horizon save")
        })
    }

    fn begin_write(&self, path: &Path) -> Result<Box<dyn StorageWrite>, PlatformError> {
        web::local_storage()?;
        Ok(Box::new(BrowserWrite {
            path: path.to_path_buf(),
            bytes: Vec::new(),
        }))
    }

    fn delete(&self, path: &Path) -> Result<(), PlatformError> {
        web::remove(path)
    }
}

#[cfg(target_arch = "wasm32")]
const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

#[cfg(target_arch = "wasm32")]
fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(BASE64[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(target_arch = "wasm32")]
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut buffer = 0u32;
    let mut bits = 0;
    for byte in text.trim_end_matches('=').bytes() {
        let value = BASE64.iter().position(|&c| c == byte)? as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
}

static CURRENT: RwLock<Option<Arc<dyn StorageBackend>>> = RwLock::new(None);

/// The writable storage the host installed before settings are loaded: files on disk on a
/// desktop, local storage in a browser (memory, said so by its capabilities, where the browser
/// gives none). Nothing is created before the first call.
pub struct PlatformStorage;

impl PlatformStorage {
    /// The backend in use.
    #[must_use]
    pub fn current() -> Arc<dyn StorageBackend> {
        if let Some(found) = CURRENT
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            return Arc::clone(found);
        }
        let mut slot = CURRENT.write().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(slot.get_or_insert_with(Self::default_backend))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn default_backend() -> Arc<dyn StorageBackend> {
        Arc::new(DiskStorage)
    }

    #[cfg(target_arch = "wasm32")]
    fn default_backend() -> Arc<dyn StorageBackend> {
        if BrowserStorage::is_available() {
            Arc::new(BrowserStorage)
        } else {
            Arc::new(Arc::new(MemoryStorage::new()))
        }
    }

    /// Installs a backend, returning the one it replaced.
    pub fn set(backend: Arc<dyn StorageBackend>) -> Option<Arc<dyn StorageBackend>> {
        CURRENT
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(backend)
    }

    pub fn config(name: &str) -> Result<PathBuf, PlatformError> {
        Self::current().config(name)
    }

    pub fn data(name: &str) -> Result<PathBuf, PlatformError> {
        Self::current().data(name)
    }

    pub fn state(name: &str) -> Result<PathBuf, PlatformError> {
        Self::current().state(name)
    }

    pub fn cache(name: &str) -> Result<PathBuf, PlatformError> {
        Self::current().cache(name)
    }

    #[must_use]
    pub fn exists(path: &Path) -> bool {
        Self::current().exists(path)
    }

    /// The text of a save: UTF-8 or UTF-16 with a byte-order mark, UTF-8 without one.
    pub fn read_to_string(path: &Path) -> Result<String, PlatformError> {
        decode_text(&Self::current().read(path)?)
    }

    /// Writes a whole save as UTF-8 without a mark and commits it. If anything fails the save
    /// that was there stays.
    pub fn write_string(path: &Path, text: &str) -> Result<(), PlatformError> {
        Self::write_bytes(path, text.as_bytes())
    }

    pub fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), PlatformError> {
        let mut write = Self::current().begin_write(path)?;
        write
            .write_all(bytes)
            .map_err(|e| PlatformError::io("write", path, &e))?;
        write.commit()
    }

    /// Takes a save away. Nothing happens when it is not there.
    pub fn delete(path: &Path) -> Result<(), PlatformError> {
        Self::current().delete(path)
    }
}

fn decode_text(bytes: &[u8]) -> Result<String, PlatformError> {
    let utf16 = |rest: &[u8], le: bool| -> Result<String, PlatformError> {
        if rest.len() % 2 != 0 {
            return Err(PlatformError::invalid("text", "odd length for UTF-16"));
        }
        let units = rest.chunks_exact(2).map(|p| {
            if le {
                u16::from_le_bytes([p[0], p[1]])
            } else {
                u16::from_be_bytes([p[0], p[1]])
            }
        });
        char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .map_err(|_| PlatformError::invalid("text", "bad UTF-16"))
    };
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8(rest.to_vec()),
        [0xFF, 0xFE, rest @ ..] => return utf16(rest, true),
        [0xFE, 0xFF, rest @ ..] => return utf16(rest, false),
        all => String::from_utf8(all.to_vec()),
    }
    .map_err(|e| PlatformError::invalid("text", format!("not UTF-8: {e}")))
}
