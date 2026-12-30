//! Where a project's files come from: a folder, or a cooked `.hpak` (`HZPAK001`) pack.
//!
//! A pack is the 8 byte magic `HZPAK001`, a little-endian `u32` entry count, then one index
//! entry per file in sorted name order (`u16` name length, `u64` absolute offset, `u64` byte
//! length, 32 byte SHA-256, the UTF-8 name), then the payloads back to back. Names beginning
//! `__hpak__/` are the cook's own: `manifest.json` names the entry scene. A file that gets
//! smaller by it is [squeezed](horizon_content::squeezed), and the length and the sum are those of
//! what is in the pack then.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Seek},
    path::{Path, PathBuf},
    sync::Arc,
};

use hidl_compiler::{
    gameplay::schema,
    packages::{Purpose, Settings, files},
};
use horizon_content::{ContentSource, ContentStore, MemorySource};
#[cfg(not(target_arch = "wasm32"))]
use horizon_content::squeezed::{Squeezed, expand};
use sha2::{Digest, Sha256};

use super::host::ScriptSource;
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
    /// Whether this is a game as it is given away, for which `profile.debug` is false.
    fn is_published(&self) -> bool {
        false
    }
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
                if name.starts_with('.') {
                    continue;
                }
                if path.is_dir() {
                    if files::is_left_out(&name) {
                        continue;
                    }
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

/// A cooked game pack, verified.
#[derive(Clone, Debug, Default)]
pub struct Pack {
    entries: BTreeMap<String, Vec<u8>>,
    /// Files that are still only in `file`.
    left: BTreeMap<String, Entry>,
    file: PathBuf,
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{} ({what})", Pack::DAMAGED))
}

pub(super) fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\\', ':', '\0'])
        && name.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

/// Where a file lies in a pack.
#[derive(Clone, Debug)]
struct Entry {
    offset: u64,
    length: u64,
    hash: [u8; 32],
}

impl Entry {
    fn check(&self, name: &str, hash: impl AsRef<[u8]>) -> io::Result<()> {
        if hash.as_ref() == self.hash { Ok(()) } else { Err(invalid(&format!("checksum mismatch in {name}"))) }
    }
}

/// The index of a pack of `size` bytes, which `input` is at the start of.
fn read_index(mut input: impl Read, size: u64) -> io::Result<Vec<(String, Entry)>> {
    let mut take = |bytes: &mut [u8]| {
        input.read_exact(bytes).map_err(|error| match error.kind() {
            io::ErrorKind::UnexpectedEof => invalid("truncated index"),
            _ => error,
        })
    };
    let (mut magic, mut count) = ([0; 8], [0; 4]);
    take(&mut magic)?;
    if &magic != MAGIC {
        return Err(invalid("bad magic"));
    }
    take(&mut count)?;
    let count = u32::from_le_bytes(count) as usize;
    let mut end = (magic.len() + 4) as u64;
    if count as u64 > size.saturating_sub(end) / ENTRY_FIELDS as u64 {
        return Err(invalid("entry count exceeds the file"));
    }
    let mut rows: Vec<(String, Entry)> = Vec::with_capacity(count);
    for _ in 0..count {
        let (mut name, mut offset, mut length, mut hash) = ([0; 2], [0; 8], [0; 8], [0; 32]);
        take(&mut name)?;
        take(&mut offset)?;
        take(&mut length)?;
        take(&mut hash)?;
        let mut name = vec![0; u16::from_le_bytes(name) as usize];
        take(&mut name)?;
        end += (ENTRY_FIELDS + name.len()) as u64;
        let name = String::from_utf8(name).map_err(|_| invalid("name is not UTF-8"))?;
        if !safe_name(&name) {
            return Err(invalid("unsafe entry name"));
        }
        rows.push((name, Entry { offset: u64::from_le_bytes(offset), length: u64::from_le_bytes(length), hash }));
    }
    for (at, (name, entry)) in rows.iter().enumerate() {
        if entry.offset != end || at > 0 && *name <= rows[at - 1].0 {
            return Err(invalid("entries are out of order"));
        }
        end = end.checked_add(entry.length).ok_or_else(|| invalid("entry overflows"))?;
        if end > size {
            return Err(invalid("entry exceeds the end of the file"));
        }
    }
    if end != size {
        return Err(invalid("trailing bytes"));
    }
    Ok(rows)
}

/// Goes over `length` bytes in parts as long as `room`.
#[cfg(not(target_arch = "wasm32"))]
fn in_parts(length: u64, room: &mut [u8], mut part: impl FnMut(u64, &mut [u8]) -> io::Result<()>) -> io::Result<()> {
    let mut at = 0;
    while at < length {
        let now = (length - at).min(room.len() as u64);
        part(at, &mut room[..now as usize])?;
        at += now;
    }
    Ok(())
}

/// Nothing is squeezed for a browser, whose server packs what it sends.
#[cfg(target_arch = "wasm32")]
fn expand(data: Vec<u8>) -> io::Result<Vec<u8>> {
    Ok(data)
}

impl Pack {
    /// What the message about a pack that can't be used starts with.
    pub const DAMAGED: &str = "the game files are damaged or incomplete";

    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::open_leaving(path, |_| false)
    }

    /// Leaves the files that `stays` names where they are, for a game with more of them than anybody wants in memory.
    /// [`list`](ProjectFiles::list) has them, [`read`](ProjectFiles::read) and [`unpack`](Self::unpack) fetch them,
    /// and nothing else knows about them.
    pub fn open_leaving(path: impl AsRef<Path>, stays: impl Fn(&str) -> bool) -> io::Result<Self> {
        let path = path.as_ref();
        let file = fs::File::open(path)?;
        let size = file.metadata()?.len();
        let mut file = io::BufReader::new(file);
        let rows = read_index(&mut file, size)?;
        let mut pack = Self { file: path.to_owned(), ..Self::default() };
        for (name, entry) in rows {
            if stays(&name) {
                pack.left.insert(name, entry);
                continue;
            }
            file.seek(io::SeekFrom::Start(entry.offset))?;
            let mut data = vec![0; entry.length as usize];
            file.read_exact(&mut data)?;
            entry.check(&name, Sha256::digest(&data))?;
            pack.entries.insert(name, expand(data)?);
        }
        Ok(pack)
    }

    pub fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        let mut pack = Self::default();
        for (name, entry) in read_index(bytes, bytes.len() as u64)? {
            let data = &bytes[entry.offset as usize..][..entry.length as usize];
            entry.check(&name, Sha256::digest(data))?;
            pack.entries.insert(name, expand(data.to_vec())?);
        }
        Ok(pack)
    }

    /// The files that were left in the pack, each with the place where it begins and how long it is there. Who reads there has to
    /// notice damaged bytes itself: only [`unpack`](Self::unpack) compares a file with its sum.
    pub fn left(&self) -> impl Iterator<Item = (&str, u64, u64)> {
        self.left.iter().map(|(name, entry)| (name.as_str(), entry.offset, entry.length))
    }

    /// Writes one of its files to the disk, without holding all of it if it was left in the pack.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn unpack(&self, name: &str, to: &Path) -> io::Result<()> {
        use std::io::Write;
        let missing = || io::Error::new(io::ErrorKind::NotFound, name.to_owned());
        let Some(entry) = self.left.get(name) else {
            return fs::write(to, self.get(name).ok_or_else(missing)?);
        };
        let mut from = fs::File::open(&self.file)?;
        from.seek(io::SeekFrom::Start(entry.offset))?;
        let mut hash = Sha256::new();
        let mut part = vec![0; 1 << 20];
        in_parts(entry.length, &mut part, |_, part| {
            from.read_exact(part)?;
            hash.update(&*part);
            Ok(())
        })?;
        entry.check(name, hash.finalize())?;
        let from = std::cell::RefCell::new(from);
        let read = |at: u64, into: &mut [u8]| {
            let mut from = from.borrow_mut();
            from.seek(io::SeekFrom::Start(entry.offset + at))?;
            from.read_exact(into)
        };
        let mut to = fs::File::create(to)?;
        let squeezed = match Squeezed::open(entry.length, read)? {
            Ok(squeezed) => squeezed,
            Err(read) => {
                return in_parts(entry.length, &mut part, |at, part| {
                    read(at, part)?;
                    to.write_all(part)
                });
            }
        };
        in_parts(squeezed.size(), &mut part, |at, part| {
            squeezed.read_at(at, part)?;
            to.write_all(part)
        })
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

    /// The folder beside a page of the browser with the cooked files of a 3D game, which are too large for one download.
    pub fn cooked_beside(&self) -> Option<String> {
        let value: serde_json::Value = serde_json::from_slice(self.get(&format!("{META}manifest.json"))?).ok()?;
        value.get("cooked")?.as_str().filter(|folder| safe_name(folder)).map(str::to_owned)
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
    fn is_published(&self) -> bool {
        true
    }

    fn list(&self) -> Vec<String> {
        let names = self.entries.keys().chain(self.left.keys()).filter(|name| !name.starts_with(META));
        let mut names: Vec<_> = names.cloned().collect();
        names.sort_unstable();
        names
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        if let Some(entry) = self.left.get(path) {
            let mut file = fs::File::open(&self.file)?;
            file.seek(io::SeekFrom::Start(entry.offset))?;
            let mut data = vec![0; entry.length as usize];
            file.read_exact(&mut data)?;
            entry.check(path, Sha256::digest(&data))?;
            return expand(data);
        }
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
    /// Scripts that are no text, by their paths. A game doesn't start with one.
    pub unreadable: Vec<String>,
    /// `(name, project path)`: a prefab file's stem and where it is.
    pub prefabs: Vec<(String, String)>,
    /// The same of the scenes, for `change_scene`.
    pub scenes: Vec<(String, String)>,
    /// The same of the presets for the environment of a 3D scene, `environments/storm.environment.hor`, for
    /// `environment.blend_to`.
    pub environments: Vec<(String, String)>,
    /// The same of the materials, `materials/brick.material.hor`, for `materials.brick`.
    pub materials: Vec<(String, String)>,
    /// The same of the clothes, `clothes/jacket.garment.hor`, for `garments.jacket`.
    pub garments: Vec<(String, String)>,
    /// Whether one of its scenes or prefabs is in 3D, which gives scripts what
    /// [`schema::D3`](hidl_compiler::gameplay::schema::D3) lists.
    pub is_3d: bool,
    /// From `project.hor`. The first is layer 1.
    pub layers: Vec<String>,
    pub tags: Vec<String>,
    pub actions: Vec<String>,
    /// The text of `project.hor`.
    pub manifest: String,
    /// Whether it is played as it is given away.
    pub published: bool,
    /// Where the scripts' `save` keeps things, such as [`save_file`](super::save_file) says. Without it a game forgets
    /// everything when it ends.
    pub saves: Option<PathBuf>,
    /// What the row of numbers begins with that chance gives, for a run that is to be the same as another. Without it
    /// every game throws its dice differently.
    pub seed: Option<i64>,
}

impl ScriptProject {
    /// Which of the blocks `run` and `build` of `project.hor` counts.
    pub fn purpose(&self) -> Purpose {
        if self.published { Purpose::Build } else { Purpose::Run }
    }

    /// What that block says. A project that can't be read has the usual settings, and whoever compiles it says why.
    pub fn settings(&self) -> Settings {
        let manifest = hidl_compiler::Module { path: "project.hor", source: &self.manifest };
        let manifest = hidl_compiler::packages::parse_manifest(manifest);
        manifest.map_or_else(|_| Settings::usual(self.purpose()), |manifest| manifest.settings(self.purpose()).clone())
    }

    /// Finds the gameplay scripts, which are the [files](files::scripts) `hidl check` looks at as well, and the
    /// prefabs.
    pub fn scan(files: &dyn ProjectFiles) -> Self {
        let names = files.list();
        let left_out = |path: &str| path.split('/').any(files::is_left_out);
        let mut unreadable = Vec::new();
        let scripts = files::scripts(names.iter().map(String::as_str))
            .into_iter()
            .filter_map(|name| {
                let Ok(text) = String::from_utf8(files.read(name).ok()?) else {
                    unreadable.push(name.to_owned());
                    return None;
                };
                // A document's own header makes it a layout or a scene, not a script.
                let first = text
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty() && !l.starts_with("//"))
                    .unwrap_or("");
                (!(first.starts_with("scene ") || first == "scene" || first.starts_with("prefab")))
                    .then(|| ScriptSource::new(name, text))
            })
            .collect();
        let Documents { scenes, prefabs, environments, materials, garments } = documents(&names);
        let read = |name: &str| String::from_utf8(files.read(name).ok()?).ok();
        let is_document = |name: &&String| name.ends_with(".scene.hor") || name.ends_with(".prefab.hor");
        let documents = names.iter().filter(|name| !left_out(name)).filter(is_document);
        let is_3d = documents.filter_map(|name| read(name)).any(|text| schema::is_3d_document(&text));
        let manifest = read("project.hor").unwrap_or_default();
        Self {
            scripts,
            unreadable,
            prefabs,
            scenes,
            environments,
            materials,
            garments,
            is_3d,
            layers: project_layers(&manifest),
            tags: manifest_list(&manifest, "tags"),
            actions: hidl_compiler::packages::actions(&manifest).into_iter().map(|action| action.name).collect(),
            manifest,
            published: files.is_published(),
            saves: None,
            seed: None,
        }
    }
}

/// Name and file of a document of the project.
pub(super) type Named = (String, String);

/// What scripts find behind `scenes.`, `prefabs.`, `environments.`, `materials.` and `garments.`.
#[derive(Default)]
pub(super) struct Documents {
    pub scenes: Vec<Named>,
    pub prefabs: Vec<Named>,
    pub environments: Vec<Named>,
    pub materials: Vec<Named>,
    pub garments: Vec<Named>,
}

fn documents(names: &[String]) -> Documents {
    let left_out = |path: &str| path.split('/').any(files::is_left_out);
    let is_word = |name: &str| {
        !name.starts_with(|c: char| c.is_ascii_digit()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let named = |end: &str| {
        let mut found: Vec<Named> = Vec::new();
        for path in names.iter().filter(|path| !left_out(path)) {
            let file = path.rsplit('/').next().unwrap_or(path);
            if let Some(name) = file.strip_suffix(end).filter(|name| !name.is_empty() && is_word(name))
                && !found.iter().any(|(existing, _)| existing == name)
            {
                found.push((name.to_owned(), path.clone()));
            }
        }
        found
    };
    let [scenes, environments, materials, garments] = [".scene.hor", ".environment.hor", ".material.hor", ".garment.hor"].map(named);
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
    Documents { scenes, prefabs, environments, materials, garments }
}

/// The documents that a store has now, which a game that is being worked on can get while it runs.
pub(super) fn documents_in(store: &ContentStore) -> Documents {
    documents(&crate::assets2d::hor_files(store))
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

    #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
    impl Pack {
        pub(crate) fn test_archive(files: &[(&str, &[u8])]) -> Vec<u8> {
            packed(files)
        }
    }

    fn packed(files: &[(&str, &[u8])]) -> Vec<u8> {
        let index: usize = files.iter().map(|(name, _)| ENTRY_FIELDS + name.len()).sum();
        let mut offset = (12 + index) as u64;
        let mut out = MAGIC.to_vec();
        out.extend((files.len() as u32).to_le_bytes());
        for (name, data) in files {
            out.extend((name.len() as u16).to_le_bytes());
            out.extend(offset.to_le_bytes());
            out.extend((data.len() as u64).to_le_bytes());
            out.extend(Sha256::digest(data));
            out.extend(name.as_bytes());
            offset += data.len() as u64;
        }
        files.iter().for_each(|(_, data)| out.extend(*data));
        out
    }

    /// The cooked models of a large game were in memory three times when it started, and once as long as it ran.
    #[test]
    fn what_is_left_in_a_pack_is_fetched_when_it_is_asked_for() {
        let folder = std::env::temp_dir().join(format!("horizon-pack-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let large: Vec<u8> = (0..3_000_000u32).map(|at| (at % 251) as u8).collect();
        let bytes = packed(&[("a.hor", b"scene 3d"), ("cooked/one", &large), ("cooked/two", b""), ("z.txt", b"end")]);
        let file = folder.join("game.hpak");
        fs::write(&file, &bytes).unwrap();
        let pack = Pack::open_leaving(&file, |name| name.starts_with("cooked/")).unwrap();
        assert_eq!(pack.entries.keys().collect::<Vec<_>>(), ["a.hor", "z.txt"]);
        let whole = Pack::from_bytes(&bytes).unwrap();
        assert_eq!(pack.list(), whole.list());
        for name in pack.list() {
            let to = folder.join("unpacked");
            pack.unpack(&name, &to).unwrap();
            assert!(fs::read(&to).unwrap() == whole.read(&name).unwrap() && pack.read(&name).unwrap() == whole.read(&name).unwrap());
        }

        // A broken file is noticed when it is fetched, and a pack that was cut short at once.
        let mut broken = bytes.clone();
        let middle = broken.len() / 2;
        broken[middle] ^= 1;
        fs::write(&file, &broken).unwrap();
        let pack = Pack::open_leaving(&file, |name| name.starts_with("cooked/")).unwrap();
        assert!(pack.read("cooked/one").is_err() && pack.unpack("cooked/one", &folder.join("unpacked")).is_err());
        assert!(Pack::open(&file).is_err() && Pack::from_bytes(&broken).is_err());
        let said = Pack::open(&file).unwrap_err().to_string();
        assert_eq!(said, "the game files are damaged or incomplete (checksum mismatch in cooked/one)");
        for size in [4, 40, bytes.len() - 1] {
            fs::write(&file, &bytes[..size]).unwrap();
            assert!(Pack::open_leaving(&file, |_| true).is_err() && Pack::from_bytes(&bytes[..size]).is_err());
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_squeezed_file_comes_out_as_it_was() {
        let folder = std::env::temp_dir().join(format!("horizon-squeezed-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let large: Vec<u8> = (0..3_000_000u32).map(|at| (at % 251) as u8).collect();
        let mut small = Vec::new();
        horizon_content::squeezed::squeeze(&mut &large[..], &mut small).unwrap().unwrap();
        let bytes = packed(&[("a.hor", &small), ("cooked/one", &small)]);
        assert!(bytes.len() < large.len() / 10);
        let file = folder.join("game.hpak");
        fs::write(&file, &bytes).unwrap();
        for pack in [Pack::open_leaving(&file, |name| name.starts_with("cooked/")).unwrap(), Pack::from_bytes(&bytes).unwrap()] {
            for name in ["a.hor", "cooked/one"] {
                pack.unpack(name, &folder.join("unpacked")).unwrap();
                assert!(pack.read(name).unwrap() == large && fs::read(folder.join("unpacked")).unwrap() == large, "{name}");
            }
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn scan_ignores_hidden_dirs_build_dirs_and_non_script_hor_files() {
        let files = MemFiles(vec![
            (".hex/settings.hor".into(), "#define dusk\n".into()),
            (".git/hooks/check.hor".into(), "func bad() {}\n".into()),
            ("target/gen.hor".into(), "func gen() {}\n".into()),
            ("build/out.hor".into(), "func out() {}\n".into()),
            ("scripts/Settings.hor".into(), "public var volume: int = 5;\n".into()),
            ("project.hor".into(), "project {}\n".into()),
            ("project.lock.hor".into(), "lock {}\n".into()),
            ("layouts/hud.layout.hor".into(), "func hud() {}\n".into()),
            ("scenes/Main.scene.hor".into(), "scene 2d\n".into()),
            ("prefabs/player.prefab.hor".into(), "prefab 2d\n".into()),
            ("Game.hor".into(), "func main(): int => 0\n".into()),
        ]);
        let scanned = ScriptProject::scan(&files);
        let paths: Vec<&str> = scanned.scripts.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(paths, vec!["scripts/Settings.hor", "Game.hor"]);
        assert_eq!(scanned.prefabs.len(), 1);
    }

    #[test]
    fn a_script_that_is_no_text_is_named() {
        struct Latin;
        impl ProjectFiles for Latin {
            fn list(&self) -> Vec<String> {
                vec!["scripts/Coin.hor".into()]
            }
            fn read(&self, _path: &str) -> io::Result<Vec<u8>> {
                Ok(b"// gr\xfcn\n".to_vec())
            }
        }
        let refused = super::super::GameplayHost::for_project(ScriptProject::scan(&Latin), None).err().unwrap();
        assert!(refused.to_string().contains("scripts/Coin.hor: not UTF-8"), "{refused}");
    }
}
