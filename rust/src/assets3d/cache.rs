//! Names of cooked files, and how they get onto the disk.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use twox_hash::XxHash3_64;

use super::service::{Live, locked};
use super::{CookFailure, CookId};
use crate::desktop::{DiskStorage, StorageBackend};
use crate::render3d::nanite::{BUILDER_VERSION, CookOptions, HMESH_VERSION};

/// Goes up when the same source gives another record, triangle mesh or texture than before. The cooker of the
/// meshes has a number of its own, [`BUILDER_VERSION`].
const SERVICE_VERSION: u32 = 3;

/// The form that a kind of file is written in is a part of its name, and a file that is written differently gets another
/// number here. Programs of several versions share a cache. Each finds its own files there and leaves those of the others
/// alone, which [`remove_unused`] takes away when nobody has used them for long. With one name for both forms each would
/// take the files of the other for damaged and write them again.
///
/// The record of a model also gets another number when more is read from the same file, as with the bones since 3, or when its
/// textures are made of others, as with the bumps in the roughness since 4.
pub const RECORD: &str = "record 4";
pub const LIGHT: &str = "light 2";
/// See [`RECORD`]. A texture in blocks lies beside its picture, with its number in the extension.
pub const BC7: &str = "2.bc7";
pub const BC5: &str = "2.bc5";

/// Collects what goes into a cooked file. Every part has its length in front, so parts cannot run together.
pub struct Key(blake3::Hasher);

impl Key {
    pub fn new(kind: &str) -> Self {
        Self(blake3::Hasher::new()).part(kind.as_bytes()).number(SERVICE_VERSION)
    }

    pub fn part(mut self, bytes: &[u8]) -> Self {
        self.0.update(&(bytes.len() as u64).to_le_bytes());
        self.0.update(bytes);
        self
    }

    pub fn number(self, number: u32) -> Self {
        self.part(&number.to_le_bytes())
    }

    /// The cooked file cannot tell with which options it was made, so its name has to.
    pub fn cooker(self, options: &CookOptions) -> Self {
        // Nothing is made with `sdf_resolution` yet, and until then it must not cook a mesh twice.
        let CookOptions { collision_error, sdf_resolution: _, min_grid_step, plant } = options;
        self.number(BUILDER_VERSION)
            .number(HMESH_VERSION)
            .number(collision_error.to_bits())
            .number(min_grid_step.to_bits())
            .number(plant.map_or(0, |plant| plant.number()))
    }

    pub fn finish(self) -> CookId {
        CookId(self.0.finalize().into())
    }
}

pub fn digest(bytes: &[u8]) -> CookId {
    CookId(blake3::hash(bytes).into())
}

/// A checksum for what is read back from the cache. It finds what a disk did to a file, and doesn't protect from anybody who
/// wants to change one.
pub fn checksum(bytes: &[u8]) -> [u8; 8] {
    XxHash3_64::oneshot(bytes).to_le_bytes()
}

/// Puts the checksum behind the content of a file.
pub fn sealed(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes.extend(checksum(&bytes));
    bytes
}

/// The content of a [`sealed`] file, `None` if it is another one now.
pub fn opened(mut bytes: Vec<u8>) -> Option<Vec<u8>> {
    let end = bytes.len().checked_sub(8)?;
    let seal = bytes.split_off(end);
    (checksum(&bytes)[..] == seal).then_some(bytes)
}

/// The content of source files, each read once for as long as its size and its time stay the same. Hundreds of
/// parts of a model stand on one file, and each of them asks whether it is still the one it was cooked from.
#[derive(Default)]
pub struct Digests(Mutex<HashMap<PathBuf, (Stamp, CookId)>>);

/// Size and time of the last change.
type Stamp = (u64, SystemTime);

/// A file that changed less than this ago may change again without another time, because some file systems count in
/// steps of two seconds.
const SETTLED: Duration = Duration::from_secs(3);

impl Digests {
    /// Reads the file unless it is known.
    pub fn of(&self, file: &Path) -> io::Result<CookId> {
        let stamp = || fs::metadata(file).and_then(|about| Ok((about.len(), about.modified()?)));
        let before = stamp()?;
        if let Some((_, digest)) = locked(&self.0).get(file).filter(|(seen, _)| *seen == before) {
            return Ok(*digest);
        }
        let digest = CookId(blake3::Hasher::new().update_reader(File::open(file)?)?.finalize().into());
        if stamp()? == before && age(Ok(before.1)) > SETTLED {
            locked(&self.0).insert(file.into(), (before, digest));
        }
        Ok(digest)
    }

    /// Reads every file again the next time.
    pub fn forget(&self) {
        locked(&self.0).clear();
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

/// Writes a file as a whole or not at all. `write` fills it.
pub fn save(
    path: &Path,
    live: &Live,
    write: impl FnOnce(&mut dyn Write) -> Result<(), CookFailure>,
) -> Result<(), CookFailure> {
    let mut file = DiskStorage.begin_write(path).map_err(|e| file_failure(path, e))?;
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
    ["bc5", "bc7", "hlight", "hmesh", "json", "png", "tmp"].contains(&extension) && CookId::try_from(id.to_owned()).is_ok()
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
