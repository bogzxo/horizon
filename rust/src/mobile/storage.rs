//! Where an app on a phone keeps what it writes. Mirrors C# `AndroidStorage` / `IosStorage`:
//! settings, data and state go in folders of their own under the app's private files folder,
//! what can be made again goes under its cache folder (which the system may empty), and every path
//! has to be inside one of those roots. A name or a path that climbs out of them is an error
//! rather than a write somewhere else. Saves are the desktop's: a file beside the old one, flushed
//! and moved over it.
//!
//! This is a [`StorageBackend`] for [`PlatformStorage`], which is what the settings code and
//! [`crate::desktop::BoundsStore`] go through, so they work where `PlatformPaths` has no
//! home folder (Android).

use super::settings::inside;
use crate::desktop::{
    DiskStorage, PlatformError, PlatformStorage, StorageBackend, StorageCapabilities, StorageWrite,
};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// The folders an app writes in. `files` and `cache` are the system's, the rest are folders under
/// `files`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MobileStorageRoots {
    pub files: PathBuf,
    pub cache: PathBuf,
    /// Settings.
    pub config: PathBuf,
    /// What the game keeps that is not settings, saves and the like.
    pub data: PathBuf,
    /// State, backups and history.
    pub state: PathBuf,
}

impl MobileStorageRoots {
    /// Over the files and cache folders the system gave. Both have to be full paths.
    pub fn new(files: &Path, cache: &Path) -> Result<Self, PlatformError> {
        let files = full(files, "files folder")?;
        let cache = full(cache, "cache folder")?;
        Ok(Self {
            config: files.join("config"),
            data: files.join("data"),
            state: files.join("state"),
            files,
            cache,
        })
    }

    /// Every root a path may be inside.
    #[must_use]
    pub fn all(&self) -> [&Path; 4] {
        [&self.config, &self.data, &self.state, &self.cache]
    }
}

fn full(folder: &Path, what: &'static str) -> Result<PathBuf, PlatformError> {
    if folder.as_os_str().is_empty() || !folder.is_absolute() {
        return Err(PlatformError::invalid(
            what,
            format!("{} isn't a full path", folder.display()),
        ));
    }
    let mut out = PathBuf::new();
    for component in folder.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    Ok(out)
}

/// App-private storage over [`MobileStorageRoots`].
#[derive(Clone, Debug)]
pub struct MobileStorage {
    roots: MobileStorageRoots,
    disk: DiskStorage,
}

impl MobileStorage {
    #[must_use]
    pub fn new(roots: MobileStorageRoots) -> Self {
        Self {
            roots,
            disk: DiskStorage,
        }
    }

    #[must_use]
    pub fn roots(&self) -> &MobileStorageRoots {
        &self.roots
    }

    /// Makes this the storage of [`PlatformStorage`], returning what it replaced.
    pub fn install(self) -> Option<Arc<dyn StorageBackend>> {
        PlatformStorage::set(Arc::new(self))
    }

    // A program's folder under a root, made the first time it's asked for. It may be a few names
    // deep (the shader cache asks for Horizon/<game>), either slash goes, but it is always relative
    // and nothing in it climbs, so it can't land anywhere but under the root.
    fn made(root: &Path, name: &str) -> Result<PathBuf, PlatformError> {
        let bad = |why: &str| PlatformError::invalid("folder name", format!("'{name}' {why}"));
        if name.trim().is_empty() {
            return Err(bad("is empty"));
        }
        if name.contains('\0') || name.starts_with(['/', '\\']) || Path::new(name).has_root() {
            return Err(bad("has to be relative to the app's own folder"));
        }
        let mut folder = root.to_path_buf();
        let mut parts = 0;
        for part in name.split(['/', '\\']).filter(|p| !p.is_empty()) {
            if part == "." || part == ".." || part.trim().is_empty() {
                return Err(bad("may not have an empty, '.' or '..' part"));
            }
            folder.push(part);
            parts += 1;
        }
        if parts == 0 {
            return Err(bad("has no name in it"));
        }
        std::fs::create_dir_all(&folder)
            .map_err(|e| PlatformError::io("create folder", &folder, &e))?;
        Ok(folder)
    }

    // Relative paths count from the files folder, as the app's working directory would have them
    fn checked(&self, path: &Path) -> Result<PathBuf, PlatformError> {
        let from_files = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.roots.files.join(path)
        };
        self.roots
            .all()
            .into_iter()
            .find_map(|root| inside(root, &from_files))
            .ok_or_else(|| {
                PlatformError::invalid(
                    "storage path",
                    format!(
                        "'{}' isn't inside the app's storage folders",
                        path.display()
                    ),
                )
            })
    }
}

impl StorageBackend for MobileStorage {
    fn kind(&self) -> &'static str {
        "app-private storage"
    }

    fn capabilities(&self) -> StorageCapabilities {
        StorageCapabilities {
            persistent: true,
            file_system: true,
            atomic_replace: true,
        }
    }

    fn config(&self, name: &str) -> Result<PathBuf, PlatformError> {
        Self::made(&self.roots.config, name)
    }

    fn data(&self, name: &str) -> Result<PathBuf, PlatformError> {
        Self::made(&self.roots.data, name)
    }

    fn state(&self, name: &str) -> Result<PathBuf, PlatformError> {
        Self::made(&self.roots.state, name)
    }

    fn cache(&self, name: &str) -> Result<PathBuf, PlatformError> {
        Self::made(&self.roots.cache, name)
    }

    fn exists(&self, path: &Path) -> bool {
        self.checked(path).is_ok_and(|full| self.disk.exists(&full))
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, PlatformError> {
        self.disk.read(&self.checked(path)?)
    }

    fn begin_write(&self, path: &Path) -> Result<Box<dyn StorageWrite>, PlatformError> {
        self.disk.begin_write(&self.checked(path)?)
    }

    fn delete(&self, path: &Path) -> Result<(), PlatformError> {
        self.disk.delete(&self.checked(path)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    // A folder of the test's own under the system's temporary one, each root inside it
    struct Fixture {
        base: PathBuf,
        storage: MobileStorage,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let base =
                std::env::temp_dir().join(format!("horizon-mobile-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&base).unwrap();
            let roots = MobileStorageRoots::new(&base.join("files"), &base.join("cache")).unwrap();
            Self {
                base,
                storage: MobileStorage::new(roots),
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            // Only what the tests made, file by file and then the folders, never a recursive delete
            for root in [
                &self.storage.roots.state,
                &self.storage.roots.data,
                &self.storage.roots.config,
                &self.storage.roots.files,
                &self.storage.roots.cache,
                &self.base,
            ] {
                if let Ok(entries) = std::fs::read_dir(root) {
                    for entry in entries.flatten() {
                        if entry.path().is_file() {
                            let _ = std::fs::remove_file(entry.path());
                        }
                    }
                }
            }
        }
    }

    fn write(storage: &MobileStorage, path: &Path, text: &str, commit: bool) {
        let mut write = storage.begin_write(path).unwrap();
        write.write_all(text.as_bytes()).unwrap();
        if commit {
            write.commit().unwrap();
        }
    }

    // C# DeviceChecks.Storage: a committed save reads back, an abandoned one changes nothing and
    // leaves nothing beside the save
    #[test]
    fn a_committed_save_reads_back_and_an_abandoned_one_changes_nothing() {
        let f = Fixture::new("commit");
        let folder = f.storage.state("device-checks").unwrap();
        let path = folder.join("save.txt");
        write(&f.storage, &path, "first", true);
        write(&f.storage, &path, "second", true);
        assert_eq!(f.storage.read(&path).unwrap(), b"second");
        write(&f.storage, &path, "abandoned", false);
        assert_eq!(f.storage.read(&path).unwrap(), b"second");
        let beside: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        assert_eq!(beside, vec![path.clone()]);
        f.storage.delete(&path).unwrap();
        assert!(!f.storage.exists(&path));
        f.storage.delete(&path).unwrap();
    }

    #[test]
    fn paths_outside_the_roots_are_refused() {
        let f = Fixture::new("outside");
        let climbing = f.storage.roots.files.join("..").join("outside.txt");
        assert!(f.storage.begin_write(&climbing).is_err());
        assert!(
            f.storage
                .begin_write(&f.base.join("elsewhere.txt"))
                .is_err()
        );
        assert!(!f.storage.exists(&f.base.join("elsewhere.txt")));
        assert!(f.storage.read(&climbing).is_err());
        // The files folder itself is no root a save may go to, only the four below it
        assert!(
            f.storage
                .begin_write(&f.storage.roots.files.join("loose.txt"))
                .is_err()
        );
    }

    #[test]
    fn a_relative_path_counts_from_the_files_folder() {
        let f = Fixture::new("relative");
        f.storage.state("rel").unwrap();
        write(&f.storage, Path::new("state/rel/a.txt"), "x", true);
        assert_eq!(
            f.storage
                .read(&f.storage.roots.state.join("rel").join("a.txt"))
                .unwrap(),
            b"x"
        );
        f.storage.delete(Path::new("state/rel/a.txt")).unwrap();
    }

    // C# DeviceChecks.NestedCache
    #[test]
    fn a_nested_cache_name_is_made_under_the_cache_and_climbing_names_are_refused() {
        let f = Fixture::new("nested");
        let nested = f.storage.cache("Horizon/Horizon.Testing").unwrap();
        assert!(nested.starts_with(&f.storage.roots.cache) && nested != f.storage.roots.cache);
        assert!(nested.is_dir());
        assert_eq!(f.storage.cache("Horizon\\Horizon.Testing").unwrap(), nested);
        for bad in [
            "../x",
            "/x",
            "a/../../x",
            "",
            " ",
            "\\x",
            ".",
            "a/./b",
            "//",
        ] {
            assert!(f.storage.cache(bad).is_err(), "cache({bad:?}) was allowed");
        }
        assert!(f.storage.cache("a\0b").is_err());
    }

    #[test]
    fn roots_have_to_be_full_paths_and_are_normalized() {
        assert!(MobileStorageRoots::new(Path::new("files"), Path::new("cache")).is_err());
        let base = std::env::temp_dir();
        let roots = MobileStorageRoots::new(
            &base.join("a").join(".").join("files"),
            &base.join("b").join("..").join("cache"),
        )
        .unwrap();
        assert_eq!(roots.files, base.join("a").join("files"));
        assert_eq!(roots.cache, base.join("cache"));
        assert_eq!(roots.state, roots.files.join("state"));
    }
}
