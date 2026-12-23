//! Cooked files that stay inside the one file of a finished game.
//!
//! A game may bring gigabytes of them. They are read from where they lie, so nobody waits for them to be copied and
//! no disk has them twice. For everybody else they are in the game's folder: a file that really is there counts
//! first, which is how a damaged one gets replaced.

use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{PoisonError, RwLock};

use super::CACHE_DIRECTORY;
use crate::render3d::nanite::HMeshError;
use crate::render3d::nanite::page::{ByteRange, FileRange, StreamedMesh};

struct Shipped {
    pack: PathBuf,
    /// Where each file begins, and its size, by its name without a folder.
    files: BTreeMap<String, (u64, u64)>,
}

/// By the folder that the files seem to be in. A program runs one game, and an editor none.
static SHIPPED: RwLock<BTreeMap<PathBuf, Shipped>> = RwLock::new(BTreeMap::new());

/// From now on the project in `root` has the cooked files that lie in `pack`. Each comes with its path in the project,
/// where it begins, and its size. What isn't in the cache of cooked files is left out.
pub fn ship<'a>(root: &Path, pack: &Path, files: impl IntoIterator<Item = (&'a str, u64, u64)>) {
    let cooked = |(path, start, size): (&'a str, u64, u64)| {
        let name = path.strip_prefix(CACHE_DIRECTORY)?.strip_prefix('/')?;
        Some((name.to_owned(), (start, size)))
    };
    // The program may go to another folder while it runs.
    let pack = std::path::absolute(pack).unwrap_or_else(|_| pack.into());
    let shipped = Shipped { pack, files: files.into_iter().filter_map(cooked).collect() };
    SHIPPED.write().unwrap_or_else(PoisonError::into_inner).insert(root.join(CACHE_DIRECTORY), shipped);
}

fn find(file: &Path) -> Option<(PathBuf, u64, u64)> {
    let all = SHIPPED.read().unwrap_or_else(PoisonError::into_inner);
    let shipped = all.get(file.parent()?)?;
    let (start, size) = shipped.files.get(file.file_name()?.to_str()?)?;
    Some((shipped.pack.clone(), *start, *size))
}

/// Whether the game brought this file.
pub fn has(file: &Path) -> bool {
    find(file).is_some()
}

pub fn is_there(file: &Path) -> bool {
    file.exists() || has(file)
}

pub fn open(file: &Path) -> io::Result<FileRange> {
    match FileRange::open(file) {
        Err(why) if why.kind() == io::ErrorKind::NotFound => {
            let (pack, start, size) = find(file).ok_or(why)?;
            FileRange::part(File::open(pack)?, start, size)
        }
        opened => opened,
    }
}

pub fn read(file: &Path) -> io::Result<Vec<u8>> {
    let range = open(file)?;
    let mut bytes = vec![0; range.size() as usize];
    range.read_at(0, &mut bytes)?;
    Ok(bytes)
}

pub fn open_mesh(file: &Path) -> Result<StreamedMesh, HMeshError> {
    StreamedMesh::new(Box::new(open(file)?))
}
