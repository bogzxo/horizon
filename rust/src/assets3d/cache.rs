//! Names of cooked files, and how they get onto the disk.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use super::service::{Live, locked};
use super::{CACHE_DIRECTORY, CookFailure, CookId};
use crate::desktop::{DiskStorage, StorageBackend};
use crate::render3d::nanite::{BUILDER_VERSION, CookOptions, HMESH_VERSION};

/// Goes up when the same source gives another record, triangle mesh or texture than before. The cooker of the
/// meshes has a number of its own, [`BUILDER_VERSION`].
const SERVICE_VERSION: u32 = 2;

/// Collects what goes into a cooked file. Every part has its length in front, so parts cannot run together.
pub struct Key(Sha256);

impl Key {
    pub fn new(kind: &str) -> Self {
        Self(Sha256::new()).part(kind.as_bytes()).number(SERVICE_VERSION)
    }

    pub fn part(mut self, bytes: &[u8]) -> Self {
        self.0.update((bytes.len() as u64).to_le_bytes());
        self.0.update(bytes);
        self
    }

    pub fn number(self, number: u32) -> Self {
        self.part(&number.to_le_bytes())
    }

    /// The cooked file cannot tell with which options it was made, so its name has to.
    pub fn cooker(self, options: &CookOptions) -> Self {
        let CookOptions { collision_error, sdf_resolution, min_grid_step } = options;
        self.number(BUILDER_VERSION)
            .number(HMESH_VERSION)
            .number(collision_error.to_bits())
            .number((*sdf_resolution).into())
            .number(min_grid_step.to_bits())
    }

    pub fn finish(self) -> CookId {
        CookId(self.0.finalize().into())
    }
}

pub fn digest(bytes: &[u8]) -> CookId {
    CookId(Sha256::digest(bytes).into())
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
    let Ok(about) = fs::metadata(file) else { return false };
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
    ["bc7", "hmesh", "json", "png", "tmp"].contains(&extension) && CookId::try_from(id.to_owned()).is_ok()
}

/// Removes the cooked files of a project that nobody has used for [`KEPT`], and returns how many. It touches
/// nothing else, and nothing at all if a link leads to the cache or out of it.
pub fn remove_unused(root: &Path, cleaning: &Mutex<()>) -> usize {
    let Ok(mut folder) = root.canonicalize() else { return 0 };
    folder.extend(CACHE_DIRECTORY.split('/'));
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
