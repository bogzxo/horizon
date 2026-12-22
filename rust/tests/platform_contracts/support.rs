//! What the contract tests share: a lock for the process-wide platform settings, a scope that puts the
//! storage backend back, and a temporary folder tree of the test's own.
#![allow(dead_code)]

use horizon::desktop::{PlatformStorage, StorageBackend};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

static GLOBALS: Mutex<()> = Mutex::new(());

/// Takes the lock for the settings that are one switch for the whole process (the storage backend, the
/// cache folder override). Tests that change them hold it for as long as they do.
pub fn lock_globals() -> MutexGuard<'static, ()> {
    GLOBALS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Installs a storage backend and puts the previous one back when it goes out of scope.
pub struct StorageScope {
    _guard: MutexGuard<'static, ()>,
    previous: Arc<dyn StorageBackend>,
}

impl StorageScope {
    pub fn install(backend: Arc<dyn StorageBackend>) -> Self {
        let guard = lock_globals();
        let previous = PlatformStorage::current();
        PlatformStorage::set(backend);
        Self {
            _guard: guard,
            previous,
        }
    }
}

impl Drop for StorageScope {
    fn drop(&mut self) {
        PlatformStorage::set(Arc::clone(&self.previous));
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::{RootedDisk, TempTree};

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use horizon::desktop::{
        DiskStorage, PlatformError, StorageBackend, StorageCapabilities, StorageWrite,
    };
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A folder made for one test under the system's temporary folder, with a name no other test, run or
    /// process shares (creating it fails if it exists), removed with everything in it when dropped.
    pub struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        pub fn new(label: &str) -> Self {
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let root = std::env::temp_dir().join(format!(
                "horizon-platform-contracts-{label}-{}-{}-{nanos}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&root).expect("the test's own temporary folder is made");
            Self { root }
        }

        pub fn path(&self) -> &Path {
            &self.root
        }

        /// The names in a folder, sorted, empty if it is not there.
        pub fn names_in(&self, folder: &Path) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(folder)
                .map(|entries| {
                    entries
                        .filter_map(Result::ok)
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            names
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            // The folder was made by `new` with a name of its own, so this is only ever that folder.
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// The real [`DiskStorage`] reads, writes and deletes, with the program folders (`config`, `data`,
    /// `state`, `cache`) taken from a temporary tree instead of the user's.
    pub struct RootedDisk {
        root: PathBuf,
        disk: DiskStorage,
    }

    impl RootedDisk {
        pub fn new(root: &Path) -> Self {
            Self {
                root: root.to_path_buf(),
                disk: DiskStorage,
            }
        }

        fn folder(&self, kind: &str, name: &str) -> Result<PathBuf, PlatformError> {
            Ok(self.root.join(kind).join(name))
        }
    }

    impl StorageBackend for RootedDisk {
        fn kind(&self) -> &'static str {
            self.disk.kind()
        }

        fn capabilities(&self) -> StorageCapabilities {
            self.disk.capabilities()
        }

        fn config(&self, name: &str) -> Result<PathBuf, PlatformError> {
            self.folder("config", name)
        }

        fn data(&self, name: &str) -> Result<PathBuf, PlatformError> {
            self.folder("data", name)
        }

        fn state(&self, name: &str) -> Result<PathBuf, PlatformError> {
            self.folder("state", name)
        }

        fn cache(&self, name: &str) -> Result<PathBuf, PlatformError> {
            self.folder("cache", name)
        }

        fn exists(&self, path: &Path) -> bool {
            self.disk.exists(path)
        }

        fn read(&self, path: &Path) -> Result<Vec<u8>, PlatformError> {
            self.disk.read(path)
        }

        fn begin_write(&self, path: &Path) -> Result<Box<dyn StorageWrite>, PlatformError> {
            self.disk.begin_write(path)
        }

        fn delete(&self, path: &Path) -> Result<(), PlatformError> {
            self.disk.delete(path)
        }
    }
}
