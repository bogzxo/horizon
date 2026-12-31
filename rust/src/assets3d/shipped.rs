//! Cooked files that stay inside the one file of a finished game.
//!
//! A game may bring gigabytes of them. They are read from where they lie, so nobody waits for them to be copied and
//! no disk has them twice. For everybody else they are in the game's folder: a file that really is there counts
//! first, which is how a damaged one gets replaced. Many are squeezed there, see [`squeezed`](crate::content::squeezed).

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use super::CACHE_DIRECTORY;
use crate::content::squeezed::Squeezed;
use crate::render3d::nanite::HMeshError;
use crate::render3d::nanite::page::{ByteRange, FileRange, StreamedMesh};
use crate::render3d::nanite::shared_file::SharedFile;

struct Shipped {
    /// All files in it are read through this one, however many there are.
    pack: Arc<SharedFile>,
    /// Where each file begins, and how long it is there, by its name without a folder.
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
    let shipped = Shipped { pack: SharedFile::new(pack), files: files.into_iter().filter_map(cooked).collect() };
    SHIPPED.write().unwrap_or_else(PoisonError::into_inner).insert(root.join(CACHE_DIRECTORY), shipped);
}

fn find(file: &Path) -> Option<(Arc<SharedFile>, u64, u64)> {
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

/// A squeezed file, as if it was the one before.
struct Unsqueezed<R>(Squeezed<R>);

impl<R: Fn(u64, &mut [u8]) -> io::Result<()> + Send + Sync> ByteRange for Unsqueezed<R> {
    fn size(&self) -> u64 {
        self.0.size()
    }

    fn read_at(&self, at: u64, into: &mut [u8]) -> io::Result<()> {
        self.0.read_at(at, into)
    }
}

pub fn open(file: &Path) -> io::Result<Box<dyn ByteRange>> {
    match FileRange::open(file) {
        Err(why) if why.kind() == io::ErrorKind::NotFound => {
            let (pack, start, size) = find(file).ok_or(why)?;
            let there = FileRange::part(&pack, start, size)?;
            Ok(match Squeezed::open(size, move |at, into: &mut [u8]| there.read_at(at, into))? {
                Ok(squeezed) => Box::new(Unsqueezed(squeezed)),
                Err(_) => Box::new(FileRange::part(&pack, start, size)?),
            })
        }
        opened => Ok(Box::new(opened?)),
    }
}

pub fn read(file: &Path) -> io::Result<Vec<u8>> {
    let range = open(file)?;
    let mut bytes = vec![0; range.size() as usize];
    range.read_at(0, &mut bytes)?;
    Ok(bytes)
}

pub fn open_mesh(file: &Path) -> Result<StreamedMesh, HMeshError> {
    StreamedMesh::new(open(file)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_squeezed_file_in_a_pack_is_read_as_if_it_was_whole() {
        let root = std::env::temp_dir().join(format!("horizon-shipped-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let long: Vec<u8> = (0..700_000u32).map(|at| (at / 7) as u8).collect();
        let mut pack = b"something before".to_vec();
        let start = pack.len() as u64;
        let size = crate::content::squeezed::squeeze(&mut &long[..], &mut pack).unwrap().unwrap();
        let short = pack.len() as u64;
        pack.extend(b"as it is");
        std::fs::write(root.join("game.hpak"), &pack).unwrap();
        let name = |name: &str| format!("{CACHE_DIRECTORY}/{name}");
        ship(&root, &root.join("game.hpak"), [(&*name("long"), start, size), (&*name("short"), short, 8)]);
        let at = |name: &str| root.join(CACHE_DIRECTORY).join(name);
        assert!(read(&at("long")).unwrap() == long);
        assert_eq!(read(&at("short")).unwrap(), b"as it is");
        let (file, mut part) = (open(&at("long")).unwrap(), vec![0; 300_000]);
        assert_eq!(file.size(), long.len() as u64);
        file.read_at(131_000, &mut part).unwrap();
        assert!(part == long[131_000..431_000]);
        assert!(open(&at("none")).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
