//! Where a project's files come from: a folder, or a cooked `.hpak` (`HZPAK001`) pack.
//!
//! A pack is the 8 byte magic `HZPAK001`, a little-endian `u32` entry count, then one index
//! entry per file in sorted name order (`u16` name length, `u64` absolute offset, `u64` byte
//! length, 32 byte SHA-256, the UTF-8 name), then the payloads back to back. Names beginning
//! `__hpak__/` are the cook's own: `manifest.json` names the entry scene.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use hidl_compiler::gameplay::schema;
use horizon_content::{ContentSource, MemorySource};
use sha2::{Digest, Sha256};

use super::host::ScriptSource;
use super::input::parse_manifest_actions;
use crate::assets2d::{layers::manifest_list, project_layers};

const MAGIC: &[u8; 8] = b"HZPAK001";
const ENTRY_FIELDS: usize = 2 + 8 + 8 + 32;
/// The folder of a pack that holds what the cook adds.
pub const META: &str = "__hpak__/";

/// A read-only view of a project's files by project-relative, forward-slash path.
pub trait ProjectFiles {
    /// Every file, sorted.
    fn list(&self) -> Vec<String>;
    fn read(&self, path: &str) -> io::Result<Vec<u8>>;
}

/// A project folder on disk.
pub struct DirFiles(pub PathBuf);

impl ProjectFiles for DirFiles {
    fn list(&self) -> Vec<String> {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
            let Ok(entries) = fs::read_dir(dir) else { return };
            let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            paths.sort();
            for path in paths {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if name.starts_with('.')
                    || matches!(name.as_ref(), "target" | "build" | "publish" | "dist")
                {
                    continue;
                }
                if path.is_dir() {
                    walk(root, &path, out);
                } else if let Ok(relative) = path.strip_prefix(root) {
                    out.push(relative.to_string_lossy().replace('\\', "/"));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.0, &self.0, &mut out);
        out
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        fs::read(self.0.join(path))
    }
}

/// A cooked game pack, read whole and verified.
#[derive(Clone, Debug, Default)]
pub struct Pack {
    entries: BTreeMap<String, Vec<u8>>,
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("invalid HZPAK001 pack: {what}"))
}

pub(super) fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\\', ':', '\0'])
        && name.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

impl Pack {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::from_bytes(&fs::read(path)?)
    }

    pub fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        fn take<'a>(input: &mut &'a [u8], count: usize) -> io::Result<&'a [u8]> {
            let (head, rest) = input
                .split_at_checked(count)
                .ok_or_else(|| invalid("truncated index"))?;
            *input = rest;
            Ok(head)
        }
        let mut index = bytes;
        if take(&mut index, 8)? != MAGIC {
            return Err(invalid("bad magic"));
        }
        let count = u32::from_le_bytes(take(&mut index, 4)?.try_into().unwrap()) as usize;
        if count > index.len() / ENTRY_FIELDS {
            return Err(invalid("entry count exceeds the file"));
        }
        let mut rows = Vec::with_capacity(count);
        for _ in 0..count {
            let name_len = u16::from_le_bytes(take(&mut index, 2)?.try_into().unwrap()) as usize;
            let offset = u64::from_le_bytes(take(&mut index, 8)?.try_into().unwrap());
            let length = u64::from_le_bytes(take(&mut index, 8)?.try_into().unwrap());
            let hash: [u8; 32] = take(&mut index, 32)?.try_into().unwrap();
            let name = std::str::from_utf8(take(&mut index, name_len)?)
                .map_err(|_| invalid("name is not UTF-8"))?;
            if !safe_name(name) {
                return Err(invalid("unsafe entry name"));
            }
            rows.push((name.to_owned(), offset, length, hash));
        }
        let mut entries = BTreeMap::new();
        let mut end = (bytes.len() - index.len()) as u64;
        for (name, offset, length, hash) in rows {
            if offset != end || entries.keys().next_back().is_some_and(|p: &String| name <= *p) {
                return Err(invalid("entries are out of order"));
            }
            end = offset.checked_add(length).ok_or_else(|| invalid("entry overflows"))?;
            let data = bytes
                .get(offset as usize..end as usize)
                .ok_or_else(|| invalid("entry lies past the end"))?;
            if Sha256::digest(data).as_slice() != hash {
                return Err(invalid(&format!("checksum mismatch in {name}")));
            }
            entries.insert(name, data.to_vec());
        }
        if end != bytes.len() as u64 {
            return Err(invalid("trailing bytes"));
        }
        Ok(Self { entries })
    }

    pub fn get(&self, path: &str) -> Option<&[u8]> {
        self.entries.get(path).map(Vec::as_slice)
    }

    /// The entry scene the cook recorded.
    pub fn entry_scene(&self) -> Option<String> {
        let manifest = self.get(&format!("{META}manifest.json"))?;
        let value: serde_json::Value = serde_json::from_slice(manifest).ok()?;
        value.get("entry_scene")?.as_str().map(str::to_owned)
    }

    /// The game's name, from the manifest.
    pub fn name(&self) -> Option<String> {
        let value: serde_json::Value =
            serde_json::from_slice(self.get(&format!("{META}manifest.json"))?).ok()?;
        value.get("name")?.as_str().map(str::to_owned)
    }

    /// The pack as a content source assets and documents load from, without the cook's own
    /// `__hpak__/` entries.
    pub fn source(&self) -> PackSource {
        let mut memory = MemorySource::new();
        for (name, bytes) in &self.entries {
            if !name.starts_with(META) {
                let _ = memory.insert(name, bytes.clone());
            }
        }
        PackSource(Arc::new(memory))
    }

    /// Where a standalone game finds its pack when started with no arguments: `game.hpak` beside
    /// the executable, or `../Resources/game.hpak` for `<Game>.app/Contents/MacOS/<Game>`.
    pub fn beside_executable() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
        let dir = exe.parent()?;
        [dir.join("game.hpak"), dir.join("../Resources/game.hpak")]
            .into_iter()
            .find(|candidate| candidate.is_file())
    }
}

impl ProjectFiles for Pack {
    fn list(&self) -> Vec<String> {
        self.entries
            .keys()
            .filter(|name| !name.starts_with(META))
            .cloned()
            .collect()
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        self.get(path)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path.to_owned()))
    }
}

/// A pack's files as a [`ContentSource`].
#[derive(Clone, Debug)]
pub struct PackSource(Arc<MemorySource>);

impl PackSource {
    pub fn content(&self) -> Arc<dyn ContentSource> {
        self.0.clone()
    }
}

/// The scripts and prefabs of a project, and the names it gives things.
#[derive(Clone, Debug, Default)]
pub struct ScriptProject {
    pub scripts: Vec<ScriptSource>,
    /// `(name, project path)`: a prefab file's stem and where it is.
    pub prefabs: Vec<(String, String)>,
    /// Whether one of its scenes or prefabs is in 3D, which gives scripts what
    /// [`schema::D3`](hidl_compiler::gameplay::schema::D3) lists.
    pub is_3d: bool,
    /// From `project.hor`. The first is layer 1.
    pub layers: Vec<String>,
    pub tags: Vec<String>,
    pub actions: Vec<String>,
}

impl ScriptProject {
    /// Finds the gameplay scripts (every `.hor` that is not inside a hidden/build folder,
    /// nor a scene, prefab, layout, manifest, or `settings.hor`; when a `scripts/` folder exists
    /// only the files in it) and the prefabs.
    pub fn scan(files: &dyn ProjectFiles) -> Self {
        let names = files.list();
        let is_ignored_dir = |path: &str| {
            path.split('/').any(|part| {
                part.starts_with('.')
                    || matches!(part, "target" | "build" | "publish" | "dist")
            })
        };
        let is_non_script = |name: &str| {
            let file = name.rsplit('/').next().unwrap_or(name);
            matches!(
                file,
                "project.hor" | "project.lock.hor" | "settings.hor"
            ) || name.ends_with(".scene.hor")
                || name.ends_with(".prefab.hor")
                || name.ends_with(".layout.hor")
        };
        let candidates: Vec<&String> = names
            .iter()
            .filter(|n| n.ends_with(".hor") && !is_ignored_dir(n) && !is_non_script(n))
            .collect();
        let scoped: Vec<&String> = candidates
            .iter()
            .copied()
            .filter(|n| n.starts_with("scripts/"))
            .collect();
        let chosen = if scoped.is_empty() { candidates } else { scoped };
        let scripts = chosen
            .into_iter()
            .filter_map(|name| {
                let text = String::from_utf8(files.read(name).ok()?).ok()?;
                // A document's own header makes it a layout or a scene, not a script.
                let first = text
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty() && !l.starts_with("//"))
                    .unwrap_or("");
                (!(first.starts_with("scene ") || first == "scene" || first.starts_with("prefab")))
                    .then(|| ScriptSource::new(name.clone(), text))
            })
            .collect();
        let mut prefabs: Vec<(String, String)> = Vec::new();
        for name in names.iter().filter(|n| n.ends_with(".prefab.hor")) {
            let stem = name
                .rsplit('/')
                .next()
                .and_then(|file| file.strip_suffix(".prefab.hor"))
                .unwrap_or(name);
            if !prefabs.iter().any(|(existing, _)| existing == stem) {
                prefabs.push((stem.to_owned(), name.clone()));
            }
        }
        let read = |name: &str| String::from_utf8(files.read(name).ok()?).ok();
        let is_document = |name: &&String| name.ends_with(".scene.hor") || name.ends_with(".prefab.hor");
        let documents = names.iter().filter(|name| !is_ignored_dir(name)).filter(is_document);
        let is_3d = documents.filter_map(|name| read(name)).any(|text| schema::is_3d_document(&text));
        let manifest = read("project.hor").unwrap_or_default();
        Self {
            scripts,
            prefabs,
            is_3d,
            layers: project_layers(&manifest),
            tags: manifest_list(&manifest, "tags"),
            actions: parse_manifest_actions(&manifest),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MemFiles(Vec<(String, String)>);
    impl ProjectFiles for MemFiles {
        fn list(&self) -> Vec<String> {
            self.0.iter().map(|(k, _)| k.clone()).collect()
        }
        fn read(&self, path: &str) -> io::Result<Vec<u8>> {
            self.0
                .iter()
                .find(|(k, _)| k == path)
                .map(|(_, v)| v.as_bytes().to_vec())
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path))
        }
    }

    #[test]
    fn scan_ignores_hidden_dirs_build_dirs_and_non_script_hor_files() {
        let files = MemFiles(vec![
            (".hex/settings.hor".into(), "#define dusk\n".into()),
            (".git/hooks/check.hor".into(), "func bad() {}\n".into()),
            ("target/gen.hor".into(), "func gen() {}\n".into()),
            ("build/out.hor".into(), "func out() {}\n".into()),
            ("settings.hor".into(), "#define dusk\n".into()),
            ("project.hor".into(), "project {}\n".into()),
            ("project.lock.hor".into(), "lock {}\n".into()),
            ("layouts/hud.layout.hor".into(), "func hud() {}\n".into()),
            ("scenes/Main.scene.hor".into(), "scene 2d\n".into()),
            ("prefabs/player.prefab.hor".into(), "prefab\n".into()),
            ("Game.hor".into(), "func main(): int => 0\n".into()),
        ]);
        let scanned = ScriptProject::scan(&files);
        let paths: Vec<&str> = scanned.scripts.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(paths, vec!["Game.hor"]);
        assert_eq!(scanned.prefabs.len(), 1);
    }
}
