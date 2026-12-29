//! Names of cooked files, and how they get onto the disk.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::key::checksum;
use super::service::{Live, is_under, locked};
use super::{AssetPath, CookFailure, CookId};
use crate::desktop::DiskStorage;

/// The form that a kind of file is written in is a part of its name, and a file that is written differently gets another
/// number here. Programs of several versions share a cache. Each finds its own files there and leaves those of the others
/// alone, which [`remove_unused`] takes away when nobody has used them for long. With one name for both forms each would
/// take the files of the other for damaged and write them again.
///
/// The record of a model also gets another number when more is read from the same file, as with the bones since 3, or when its
/// textures are made of others, as with the bumps in the roughness since 4, or when it names another mesh, as with glass that has no
/// bricks since 5. Leaves have pictures without the colour of their holes since 6. Light falls on avatars since 7.
/// Limbs that hung beside the body hang on it since 8. No light comes through hair since 9.
/// Since 10, masked wood no longer inherits the light transmission of leaves.
pub const RECORD: &str = "record 10";
pub const LIGHT: &str = "light 2";
/// The record of a picture that a material names itself.
pub const PICTURE: &str = "picture 1";

pub fn digest(bytes: &[u8]) -> CookId {
    CookId(blake3::hash(bytes).into())
}

/// Puts the checksum behind the content of a file. [`opened`](super::key::opened) takes it away again.
pub fn sealed(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes.extend(checksum(&bytes));
    bytes
}

/// The content of source files, each read once for as long as its size and its time stay the same. Hundreds of
/// parts of a model stand on one file, and each of them asks whether it is still the one it was cooked from. A street has
/// gigabytes of such files, so what was found is kept for the next start as well.
#[derive(Default)]
pub struct Digests {
    seen: Mutex<Seen>,
    /// A line for each file, the last one counts. Several programs may add to it at the same time.
    kept: Option<PathBuf>,
}

#[derive(Default)]
struct Seen {
    files: HashMap<PathBuf, (Stamp, CookId)>,
    /// Whether the lines have been read.
    read: bool,
}

/// Size and time of the last change.
type Stamp = (u64, SystemTime);

/// A file that changed less than this ago may change again without another time, because some file systems count in
/// steps of two seconds.
const SETTLED: Duration = Duration::from_secs(3);

impl Digests {
    pub fn kept_in(file: PathBuf) -> Self {
        Self { seen: Mutex::default(), kept: Some(file) }
    }

    fn seen(&self) -> MutexGuard<'_, Seen> {
        let mut seen = locked(&self.seen);
        if !std::mem::replace(&mut seen.read, true)
            && let Some(kept) = &self.kept
        {
            seen.files = read_lines(kept);
        }
        seen
    }

    /// Reads the file unless it is known.
    pub fn of(&self, file: &Path) -> io::Result<CookId> {
        let stamp = || fs::metadata(file).and_then(|about| Ok((about.len(), about.modified()?)));
        let before = stamp()?;
        if let Some((_, digest)) = self.seen().files.get(file).filter(|(seen, _)| *seen == before) {
            return Ok(*digest);
        }
        let digest = CookId(blake3::Hasher::new().update_reader(File::open(file)?)?.finalize().into());
        if stamp()? == before && age(Ok(before.1)) > SETTLED {
            self.seen().files.insert(file.into(), (before, digest));
            if let (Some(kept), Some(line)) = (&self.kept, line(file, before, digest)) {
                // Without it the next start reads the file again.
                _ = add(kept, &line);
            }
        }
        Ok(digest)
    }

    /// Reads a file of the project in `root` again the next time, or all those in a folder. An empty path stands for the
    /// whole project, of which nobody knows what has changed in it, and there the next start still goes by size and time.
    pub fn forget(&self, root: &Path, changed: &AssetPath) {
        let mut seen = self.seen();
        if changed.is_empty() {
            seen.files.clear();
            return;
        }
        let before = seen.files.len();
        let root = root.canonicalize().unwrap_or_else(|_| root.into());
        // The files are known by where they really are, and a link may lead there.
        let real = root.join(changed.as_str()).canonicalize().ok();
        seen.files.retain(|file, _| {
            let path = file.strip_prefix(&root).unwrap_or(file).to_string_lossy().replace('\\', "/");
            !is_under(&path, changed.as_str()) && real.as_ref().is_none_or(|real| !file.starts_with(real))
        });
        if let Some(kept) = self.kept.as_ref().filter(|_| seen.files.len() < before) {
            write_lines(kept, &seen.files);
        }
    }
}

/// `None` for a file whose name or time can't be written down.
fn line(file: &Path, (size, time): Stamp, digest: CookId) -> Option<String> {
    let (time, file) = (time.duration_since(UNIX_EPOCH).ok()?, file.to_str()?);
    let (seconds, rest) = (time.as_secs(), time.subsec_nanos());
    (!file.contains(['\n', '\r'])).then(|| format!("{digest} {size} {seconds} {rest} {file}\n"))
}

/// What [`line`] has written. Somebody may have ended while they wrote one.
fn read_line(line: &str) -> Option<(PathBuf, (Stamp, CookId))> {
    let mut parts = line.splitn(5, ' ');
    let digest = CookId::try_from(parts.next()?.to_owned()).ok()?;
    let mut number = || parts.next()?.parse::<u64>().ok();
    let (size, seconds, rest) = (number()?, number()?, number()?);
    let time = UNIX_EPOCH.checked_add(Duration::from_secs(seconds))?.checked_add(Duration::from_nanos(rest))?;
    Some((parts.next()?.into(), ((size, time), digest)))
}

fn add(kept: &Path, line: &str) -> io::Result<()> {
    if let Some(folder) = kept.parent() {
        fs::create_dir_all(folder)?;
    }
    OpenOptions::new().create(true).append(true).open(kept)?.write_all(line.as_bytes())
}

fn read_lines(kept: &Path) -> HashMap<PathBuf, (Stamp, CookId)> {
    if !mark_used(kept) {
        return HashMap::new();
    }
    let bytes = fs::read(kept).unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    let files: HashMap<_, _> = text.split_terminator('\n').filter_map(read_line).collect();
    // Each change of a file leaves a line that no longer counts.
    if text.lines().count() > 2 * files.len() + 100 {
        write_lines(kept, &files);
    }
    files
}

fn write_lines(kept: &Path, files: &HashMap<PathBuf, (Stamp, CookId)>) {
    let text: String = files.iter().filter_map(|(file, (stamp, digest))| line(file, *stamp, *digest)).collect();
    // Lines that are wrong are worse than none.
    if save(kept, &Live::default(), |out| out.write_all(text.as_bytes()).map_err(|e| file_failure(kept, e))).is_err() {
        _ = fs::remove_file(kept);
    }
}

/// The most that is written between two looks at whether the job was cancelled.
const PIECE: usize = 1 << 20;

struct Cancellable<'a> {
    out: &'a mut dyn Write,
    live: &'a Live,
}

impl Write for Cancellable<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.live.is_cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        self.out.write(&bytes[..bytes.len().min(PIECE)])
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

pub fn file_failure(path: &Path, error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> CookFailure {
    CookFailure::File { path: path.into(), source: Arc::new(io::Error::other(error)) }
}

/// Writes a file as a whole or not at all. `write` fills it. Every cooked file is checked when it is read, and made again if it is
/// damaged, so nobody waits here until the disk has it.
pub fn save(
    path: &Path,
    live: &Live,
    write: impl FnOnce(&mut dyn Write) -> Result<(), CookFailure>,
) -> Result<(), CookFailure> {
    let mut file = DiskStorage::begin_replaceable(path).map_err(|e| file_failure(path, e))?;
    let written = write(&mut Cancellable { out: &mut file, live });
    // Dropping the file takes it away again.
    live.check()?;
    written?;
    file.commit().map_err(|e| file_failure(path, e))
}

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// How long a file stays that no request has used.
const KEPT: Duration = DAY.saturating_mul(30);

/// How long ago a file was written or marked. Nothing if its time is in the future.
fn age(modified: io::Result<SystemTime>) -> Duration {
    modified.ok().and_then(|time| time.elapsed().ok()).unwrap_or_default()
}

/// Whether the file is there. The time of its last change stands for its last use, because systems often don't
/// keep the time of the last read. Once a day is enough.
pub fn mark_used(file: &Path) -> bool {
    let Ok(about) = fs::metadata(file) else { return super::shipped::has(file) };
    if age(about.modified()) > DAY {
        // A folder that can't be written to can't be cleaned either.
        _ = OpenOptions::new().write(true).open(file).and_then(|file: File| file.set_modified(SystemTime::now()));
    }
    true
}

/// Whether the service gave a file this name: the hash first, one of its extensions last. A `.tmp` is left from a
/// program that ended while it wrote.
fn is_own(name: &str) -> bool {
    let id = name.split('.').next().unwrap_or_default();
    let extension = name.rsplit('.').next().unwrap_or_default();
    ["bc5", "bc7", "hlight", "hmesh", "json", "png", "seen", "shape", "tmp"].contains(&extension) && CookId::try_from(id.to_owned()).is_ok()
}

/// Removes the cooked files that nobody has used for [`KEPT`] from the cache at `place` in `root`, and returns how
/// many. It touches nothing else, and nothing at all if a link leads from `root` to the cache or out of it.
pub fn remove_unused(root: &Path, place: &str, cleaning: &Mutex<()>) -> usize {
    let Ok(mut folder) = root.canonicalize() else { return 0 };
    folder.extend(place.split('/').filter(|part| !part.is_empty()));
    if !folder.canonicalize().is_ok_and(|real| real == folder) {
        return 0;
    }
    let Ok(files) = fs::read_dir(&folder) else { return 0 };
    let unused = |file: &fs::DirEntry| {
        // This is about the entry itself, not about what a link leads to.
        let about = file.metadata();
        file.file_name().to_str().is_some_and(is_own)
            && about.is_ok_and(|about| about.is_file() && age(about.modified()) > KEPT)
    };
    let remove = |file: &fs::DirEntry| {
        let _cleaning = locked(cleaning);
        // The listing can be old by now, so the time is asked for again.
        fs::symlink_metadata(file.path()).is_ok_and(|about| about.is_file() && age(about.modified()) > KEPT)
            && fs::remove_file(file.path()).is_ok()
    };
    files.flatten().filter(|file| unused(file) && remove(file)).count()
}
