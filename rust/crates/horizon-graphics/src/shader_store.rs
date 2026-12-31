//! Keeps the shaders of DX12 between the starts of a program. DirectX's compiler needs 15 seconds for those of a 3D
//! scene and does nothing the second time that it didn't do the first, but wgpu forgets them when the program ends.
//! `vendor/wgpu-hal` asks here before it compiles.
//!
//! Every program that is made with the engine shares one folder. A published game brings its shaders along, so that its
//! first start has them as well: [`recent`] gives them to whoever publishes, and [`ship`] takes them back in the game.
//! A program can have them in a file beside it too, [`BESIDE`], for its own first start on a computer.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, SystemTime};

use wgpu::hal::dx12::{SHADER_STORE, ShaderRequest, ShaderStore};

/// Where a published game has what [`recent`] gave.
pub const IN_A_PACK: &str = "__hpak__/shaders.dxil";
/// Where a program has it, in its own folder. `horizon-player --emit-shaders` writes the file.
pub const BESIDE: &str = "shaders.dxil";

const KIND: &str = "dxil";
/// Goes up when the vendored wgpu-hal hands DXC other arguments.
const VERSION: &[u8] = b"wgpu-hal 31.0.1, 1";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// What nobody has used for so long goes.
const KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// What was used in this time goes along with a game.
const RECENT: Duration = Duration::from_secs(14 * 24 * 60 * 60);
/// A game takes the newest up to here. All of a scene are about 5 MB.
const MOST: usize = 32 << 20;
const HASH: usize = 32;

type Hash = [u8; HASH];
/// Each as in its file.
type Shaders = HashMap<Hash, Vec<u8>>;

struct Store {
    folder: PathBuf,
    writer: &'static Writer,
    /// Which `dxcompiler.dll` it is, as part of every name.
    compiler: Hash,
}

/// Those of a published game.
static SHIPPED: Mutex<Option<Shaders>> = Mutex::new(None);
/// Those beside the program. Only read when a shader is in no other place, so not again once the folder has them.
static BROUGHT: LazyLock<Shaders> = LazyLock::new(|| {
    let program = std::env::current_exe().ok();
    let file = program.and_then(|program| fs::read(program.with_file_name(BESIDE)).ok());
    file.map(|bytes| taken_apart(&bytes)).unwrap_or_default()
});
static FOLDER: OnceLock<PathBuf> = OnceLock::new();
static WRITER: Writer = Writer::new(write);

/// Writes files on a thread of its own, one after the other, so that no pipeline waits for the disk. The thread ends when there is
/// nothing left to write.
struct Writer {
    write: fn(&Path, &[u8]),
    waiting: Mutex<Waiting>,
    is_done: Condvar,
}

struct Waiting {
    /// Each stays here until it is on the disk, for a pipeline that wants the same shader meanwhile.
    files: BTreeMap<PathBuf, Arc<[u8]>>,
    is_writing: bool,
}

impl Writer {
    const fn new(write: fn(&Path, &[u8])) -> Self {
        Self { write, waiting: Mutex::new(Waiting { files: BTreeMap::new(), is_writing: false }), is_done: Condvar::new() }
    }

    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&'static self, path: PathBuf, file: Vec<u8>) {
        let mut waiting = self.lock();
        waiting.files.insert(path, file.into());
        if std::mem::replace(&mut waiting.is_writing, true) {
            return;
        }
        drop(waiting);
        // Without a thread to be had it is written here.
        if std::thread::Builder::new().name("Keep shaders".into()).spawn(|| self.write_all()).is_err() {
            self.write_all();
        }
    }

    fn write_all(&self) {
        let mut waiting = self.lock();
        while let Some((path, file)) = waiting.files.first_key_value().map(|(path, file)| (path.clone(), file.clone())) {
            drop(waiting);
            (self.write)(&path, &file);
            waiting = self.lock();
            waiting.files.remove(&path);
        }
        waiting.is_writing = false;
        self.is_done.notify_all();
    }

    fn get(&self, path: &Path) -> Option<Arc<[u8]>> {
        self.lock().files.get(path).cloned()
    }

    fn finish(&self) {
        let mut waiting = self.lock();
        while waiting.is_writing {
            waiting = self.is_done.wait(waiting).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Waits with the last handle of a device until every shader is on the disk.
#[derive(Debug)]
pub(crate) struct Finish;

impl Drop for Finish {
    fn drop(&mut self) {
        WRITER.finish();
    }
}

fn write(path: &Path, file: &[u8]) {
    // Two programs may write the same one at the same time. Each has a name of its own until the file is whole.
    let new = path.with_extension(format!("{}.tmp", std::process::id()));
    if fs::write(&new, file).and_then(|()| fs::rename(&new, path)).is_err() {
        _ = fs::remove_file(new);
    }
}

/// From here on compiled shaders are kept in `folder`, or in the one that `HORIZON_SHADERS` names. Only the first call of a
/// program counts.
pub fn keep_in(folder: PathBuf) {
    let named = std::env::var_os(crate::pipeline_store::SETTING).filter(|named| !named.is_empty());
    let folder = named.map_or(folder, PathBuf::from);
    if FOLDER.set(folder.clone()).is_err() || fs::create_dir_all(&folder).is_err() {
        return;
    }
    let length = crate::dxc::find().and_then(|dxc| fs::metadata(dxc).ok()).map_or(0, |about| about.len());
    let compiler = *blake3::Hasher::new().update(VERSION).update(&length.to_le_bytes()).finalize().as_bytes();
    let tidied = folder.clone();
    _ = std::thread::Builder::new().name("Old shaders".into()).spawn(move || remove_old(&tidied));
    _ = SHADER_STORE.set(Box::new(Store { folder, writer: &WRITER, compiler }));
}

/// Takes the shaders that came with a game, as [`recent`] put them together.
pub fn ship(bytes: &[u8]) {
    *SHIPPED.lock().unwrap_or_else(PoisonError::into_inner) = Some(taken_apart(bytes));
}

fn taken_apart(bytes: &[u8]) -> Shaders {
    let mut shaders = HashMap::new();
    let mut rest = bytes;
    while let Some((name, after)) = rest.split_first_chunk::<HASH>()
        && let Some((length, after)) = after.split_first_chunk::<4>()
        && let Some((file, after)) = after.split_at_checked(u32::from_le_bytes(*length) as usize)
    {
        shaders.insert(*name, file.to_vec());
        rest = after;
    }
    shaders
}

/// The shaders that programs of the engine used on this computer in the last days, for a game that is published, and
/// after them those beside this program, which a game needs that nobody has drawn here yet.
pub fn recent() -> Vec<u8> {
    WRITER.finish();
    recent_in(FOLDER.get().map(PathBuf::as_path), &BROUGHT)
}

fn recent_in(folder: Option<&Path>, brought: &Shaders) -> Vec<u8> {
    let mut files = folder.map(files).unwrap_or_default();
    files.retain(|(_, _, used)| age(*used) < RECENT);
    files.sort_by_key(|(name, _, used)| (std::cmp::Reverse(*used), *name));
    let used: HashSet<Hash> = files.iter().map(|(name, ..)| *name).collect();
    let used_files = files.into_iter().filter_map(|(name, path, _)| Some((name, fs::read(path).ok()?)));
    let mut others: Vec<_> = brought.iter().filter(|(name, _)| !used.contains(*name)).collect();
    others.sort_by_key(|(name, _)| **name);
    let mut all = Vec::new();
    for (name, file) in used_files.chain(others.into_iter().map(|(name, file)| (*name, file.clone()))) {
        if shader_of(&file).is_none() {
            continue;
        }
        if all.len() + file.len() > MOST {
            break;
        }
        all.extend_from_slice(&name);
        all.extend_from_slice(&(file.len() as u32).to_le_bytes());
        all.extend_from_slice(&file);
    }
    all
}

/// The files of the folder that are ours, with when they were last used.
fn files(folder: &Path) -> Vec<(Hash, PathBuf, SystemTime)> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let ours = entries.filter_map(|entry| {
        let path = entry.path();
        let name = path.extension().filter(|kind| *kind == KIND).and(path.file_stem())?.to_str()?;
        let name = blake3::Hash::from_hex(name).ok()?;
        let about = entry.metadata().ok().filter(fs::Metadata::is_file)?;
        Some((*name.as_bytes(), path, about.modified().ok()?))
    });
    ours.collect()
}

fn remove_old(folder: &Path) {
    for (_, path, used) in files(folder) {
        if age(used) > KEPT {
            _ = fs::remove_file(path);
        }
    }
}

fn age(time: SystemTime) -> Duration {
    time.elapsed().unwrap_or_default()
}

/// A file is the hash of the shader and the shader. The driver believes what it is given, so half a file or one with
/// other bytes counts as none.
fn shader_of(file: &[u8]) -> Option<&[u8]> {
    let (hash, shader) = file.split_first_chunk::<HASH>()?;
    (blake3::hash(shader).as_bytes() == hash).then_some(shader)
}

impl Store {
    fn name(&self, request: &ShaderRequest<'_>) -> blake3::Hash {
        let mut hash = blake3::Hasher::new();
        hash.update(&self.compiler);
        for part in [request.source, request.entry_point, request.profile, request.switches] {
            hash.update(&(part.len() as u64).to_le_bytes()).update(part.as_bytes());
        }
        hash.finalize()
    }

    fn path(&self, name: &blake3::Hash) -> PathBuf {
        self.folder.join(&*name.to_hex()).with_extension(KIND)
    }

    /// One of those beside the program. The folder has it from then on, so that the next start doesn't read all of
    /// them, and a game published here takes it along.
    fn brought(&self, name: &blake3::Hash, brought: &Shaders) -> Option<Vec<u8>> {
        let file = brought.get(name.as_bytes())?;
        let shader = shader_of(file)?;
        self.writer.add(self.path(name), file.clone());
        Some(shader.to_vec())
    }

}

impl ShaderStore for Store {
    fn load(&self, request: &ShaderRequest<'_>) -> Option<Vec<u8>> {
        let name = self.name(request);
        let path = self.path(&name);
        if let Ok(file) = fs::read(&path)
            && let Some(shader) = shader_of(&file)
        {
            let used = fs::metadata(&path).and_then(|about| about.modified());
            if used.is_ok_and(|used| age(used) > DAY) {
                _ = OpenOptions::new().write(true).open(&path).and_then(|file: File| file.set_modified(SystemTime::now()));
            }
            return Some(shader.to_vec());
        }
        if let Some(shader) = self.writer.get(&path).and_then(|file| shader_of(&file).map(<[u8]>::to_vec)) {
            return Some(shader);
        }
        let shipped = SHIPPED.lock().unwrap_or_else(PoisonError::into_inner);
        let file = shipped.as_ref().and_then(|shipped| shipped.get(name.as_bytes()));
        if let Some(shader) = file.and_then(|file| shader_of(file)) {
            return Some(shader.to_vec());
        }
        drop(shipped);
        self.brought(&name, &BROUGHT)
    }

    fn save(&self, request: &ShaderRequest<'_>, shader: &[u8]) {
        let mut file = blake3::hash(shader).as_bytes().to_vec();
        file.extend_from_slice(shader);
        self.writer.add(self.path(&self.name(request)), file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(source: &str) -> ShaderRequest<'_> {
        ShaderRequest { source, entry_point: "main", profile: "cs_6_6", switches: "dxc" }
    }

    #[test]
    fn a_shader_is_kept_and_a_damaged_one_is_not_used() {
        let folder = std::env::temp_dir().join(format!("horizon-shaders-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let store = Store { folder: folder.clone(), writer: &WRITER, compiler: [1; HASH] };
        assert_eq!(store.load(&request("a")), None);
        store.save(&request("a"), b"compiled a");
        store.save(&request("b"), b"compiled b");
        WRITER.finish();
        assert_eq!(store.load(&request("a")).as_deref(), Some(&b"compiled a"[..]));
        assert_eq!(store.load(&ShaderRequest { switches: "fxc", ..request("a") }), None);
        assert_eq!(Store { folder: folder.clone(), writer: &WRITER, compiler: [2; HASH] }.load(&request("a")), None);

        // Half a file, as after the power went.
        let path = store.path(&store.name(&request("b")));
        let whole = fs::read(&path).unwrap();
        fs::write(&path, &whole[..whole.len() - 1]).unwrap();
        assert_eq!(store.load(&request("b")), None);

        // A game takes what is whole along, and has it without a folder.
        let none = Shaders::new();
        let taken = recent_in(Some(&folder), &none);
        fs::write(folder.join("something else.txt"), "stays").unwrap();
        let old = SystemTime::now() - 2 * KEPT;
        for (_, path, _) in files(&folder) {
            OpenOptions::new().write(true).open(path).unwrap().set_modified(old).unwrap();
        }
        assert!(recent_in(Some(&folder), &none).is_empty());
        // Where nothing was drawn, it takes those beside the program.
        let beside = taken_apart(&taken);
        assert_eq!(recent_in(Some(&folder), &beside), taken);
        assert_eq!(recent_in(None, &beside), taken);
        remove_old(&folder);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        assert_eq!(store.load(&request("a")), None);
        ship(&taken);
        assert_eq!(store.load(&request("a")).as_deref(), Some(&b"compiled a"[..]));
        assert_eq!(store.load(&request("b")), None);
        ship(&taken[..taken.len() - 1]);
        assert_eq!(store.load(&request("a")), None);

        // What lies beside the program goes into the folder when it is used.
        let name = store.name(&request("a"));
        assert_eq!(store.brought(&name, &taken_apart(&taken[..taken.len() - 1])), None);
        assert_eq!(store.brought(&name, &taken_apart(&taken)).as_deref(), Some(&b"compiled a"[..]));
        assert_eq!(store.load(&request("a")).as_deref(), Some(&b"compiled a"[..]));
        WRITER.finish();
        assert_eq!(recent_in(Some(&folder), &none), taken);
        // One that is in both comes along once.
        assert_eq!(recent_in(Some(&folder), &beside), taken);
        fs::remove_dir_all(folder).unwrap();
    }

    /// The disk takes its time, and the pipeline that wanted the shader goes on.
    #[test]
    fn no_pipeline_waits_until_its_shader_is_on_the_disk() {
        static DISK: Mutex<()> = Mutex::new(());
        static SLOW: Writer = Writer::new(|path, file| {
            drop(DISK.lock().unwrap());
            write(path, file);
        });
        let folder = std::env::temp_dir().join(format!("horizon-slow-shaders-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let store = || Store { folder: folder.clone(), writer: &SLOW, compiler: [1; HASH] };
        let busy = DISK.lock().unwrap();
        let (done, is_done) = std::sync::mpsc::channel();
        let saves = store();
        let pipeline = std::thread::spawn(move || {
            saves.save(&request("a"), b"compiled a");
            saves.save(&request("b"), b"compiled b");
            done.send(saves.load(&request("a"))).unwrap();
        });
        let shader = is_done.recv_timeout(Duration::from_secs(20));
        let written = files(&folder).len();
        drop(busy);
        pipeline.join().unwrap();
        SLOW.finish();
        assert_eq!(shader.expect("it waits for the disk").as_deref(), Some(&b"compiled a"[..]));
        assert_eq!((written, files(&folder).len()), (0, 2));
        assert_eq!(store().load(&request("b")).as_deref(), Some(&b"compiled b"[..]));
        fs::remove_dir_all(folder).unwrap();
    }
}
