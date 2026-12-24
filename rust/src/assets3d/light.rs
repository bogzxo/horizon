//! The light of light probes, finished or on its way, as files in the cache of a project.

use std::io::Write;
use std::path::{Path, PathBuf};

use super::CACHE_DIRECTORY;
use super::cache::{LIGHT, mark_used, sealed};
use super::key::{Key, opened};
use super::packed::PackedLight;
use super::shipped;
use crate::core::log_warning;
use crate::desktop::{DiskStorage, StorageBackend};
use crate::render3d::gi::nearest_light;
use crate::render3d::{KeptLight, LightStore};

pub struct LightCache {
    folder: PathBuf,
    /// What a finished game was published with.
    packed: Vec<PackedLight>,
}

impl LightCache {
    pub fn new(project: &Path) -> Self {
        Self::with(project, vec![])
    }

    pub(super) fn with(project: &Path, packed: Vec<PackedLight>) -> Self {
        Self { folder: project.join(CACHE_DIRECTORY), packed }
    }

    fn file(&self, name: &[u8]) -> PathBuf {
        self.folder.join(format!("{}.hlight", Key::new(LIGHT).part(name).finish()))
    }

    /// The file of this name if there is one, for a game that takes it along.
    pub fn found(&self, name: &[u8]) -> Option<PathBuf> {
        Some(self.file(name)).filter(|file| file.is_file())
    }
}

impl LightStore for LightCache {
    fn load(&self, name: &[u8]) -> KeptLight {
        let mut file = self.file(name);
        if !mark_used(&file) {
            // The PC that published the game may have another sine than this system.
            let near = nearest_light(name, self.packed.iter().map(|light| &light.name[..]));
            let Some(near) = near else { return KeptLight::Missing };
            file = self.folder.join(&self.packed[near].file);
        }
        // Damaged light is made again like missing light.
        shipped::read(&file).ok().and_then(opened).map_or(KeptLight::Missing, KeptLight::There)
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
        assert_eq!(cache.load(b"noon"), KeptLight::Missing);
        cache.save(b"noon", vec![1, 2, 3]);
        cache.save(b"night", vec![4]);
        cache.save(b"noon", vec![5]);
        assert_eq!((cache.load(b"noon"), cache.load(b"night")), (KeptLight::There(vec![5]), KeptLight::There(vec![4])));
        // A finished game that finds its light by a name whose last bits are others.
        let name = |x: f32| [7u32.to_le_bytes(), x.to_le_bytes()].concat();
        cache.save(&name(0.5), vec![8]);
        let file = cache.file(&name(0.5)).file_name().unwrap().to_string_lossy().into_owned();
        let game = LightCache::with(&folder, vec![PackedLight { name: name(0.5), file, size: 9 }]);
        assert_eq!([0.500_000_1, 0.6].map(|x| game.load(&name(x))), [KeptLight::There(vec![8]), KeptLight::Missing]);
        fs::write(cache.file(b"noon"), [6, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(cache.load(b"noon"), KeptLight::Missing, "it is not what was saved");
        _ = fs::remove_dir_all(folder);
    }
}
