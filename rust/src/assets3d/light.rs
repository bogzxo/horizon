//! The light of light probes, finished or on its way, as files in the cache of a project.

use std::io::Write;
use std::path::{Path, PathBuf};

use super::CACHE_DIRECTORY;
use super::cache::{LIGHT, mark_used, opened, sealed};
use super::key::Key;
use super::shipped;
use crate::core::log_warning;
use crate::desktop::{DiskStorage, StorageBackend};
use crate::render3d::LightStore;

pub struct LightCache(PathBuf);

impl LightCache {
    pub fn new(project: &Path) -> Self {
        Self(project.join(CACHE_DIRECTORY))
    }

    fn file(&self, name: &[u8]) -> PathBuf {
        self.0.join(format!("{}.hlight", Key::new(LIGHT).part(name).finish()))
    }

    /// The file of this name if there is one, for a game that takes it along.
    pub fn found(&self, name: &[u8]) -> Option<PathBuf> {
        Some(self.file(name)).filter(|file| file.is_file())
    }
}

impl LightStore for LightCache {
    fn load(&self, name: &[u8]) -> Option<Vec<u8>> {
        let file = self.file(name);
        if !mark_used(&file) {
            return None;
        }
        // Damaged light is made again like missing light.
        opened(shipped::read(&file).ok()?)
    }

    fn save(&self, name: &[u8], light: Vec<u8>) {
        let path = self.file(name);
        let light = sealed(light);
        let write = || -> Result<(), Box<dyn std::error::Error>> {
            let mut file = DiskStorage.begin_write(&path)?;
            file.write_all(&light)?;
            Ok(file.commit()?)
        };
        if let Err(why) = write() {
            log_warning!("The light of the probes is not kept in {}: {why}.", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn light_is_found_by_its_name() {
        let folder = std::env::temp_dir().join(format!("horizon-light-{}", std::process::id()));
        let cache = LightCache::new(&folder);
        assert_eq!(cache.load(b"noon"), None);
        cache.save(b"noon", vec![1, 2, 3]);
        cache.save(b"night", vec![4]);
        cache.save(b"noon", vec![5]);
        assert_eq!((cache.load(b"noon"), cache.load(b"night")), (Some(vec![5]), Some(vec![4])));
        fs::write(cache.file(b"noon"), [6, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(cache.load(b"noon"), None, "it is not what was saved");
        _ = fs::remove_dir_all(folder);
    }
}
