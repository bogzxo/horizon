//! Files that stay in use for long, without a file handle for each of them.
//!
//! A scene uses hundreds of cooked meshes, and any of their pages may be needed at any time. A Mac gives a program that is
//! started from the Finder 256 open files for everything it does, so only the files that were read last stay open.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

/// How many files stay open between two reads. Windows allows millions, and opening one there takes longer than reading a page. The
/// tests have the small number everywhere.
const MOST_OPEN: usize = if cfg!(all(windows, not(test))) { 4096 } else { 128 };

/// The files that are open, each once.
static OPEN: Mutex<Vec<Weak<SharedFile>>> = Mutex::new(Vec::new());
static READS: AtomicU64 = AtomicU64::new(0);

/// A file for several readers and threads. It is opened by the first read, may be closed when others are read more, and is opened
/// again by the next read. All of it is closed with the last reader.
pub struct SharedFile {
    path: PathBuf,
    /// Empty while it is closed.
    handles: Mutex<Vec<Arc<File>>>,
    /// The number of its last read.
    used: AtomicU64,
    /// Whether it is among [`OPEN`].
    is_noted: AtomicBool,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SharedFile {
    /// Doesn't look whether the file is there.
    pub fn new(path: impl AsRef<Path>) -> Arc<Self> {
        Arc::new(Self { path: path.as_ref().into(), handles: Mutex::default(), used: AtomicU64::new(0), is_noted: AtomicBool::new(false) })
    }

    pub fn size(self: &Arc<Self>) -> io::Result<u64> {
        self.with(|file| Ok(file.metadata()?.len()))
    }

    /// Fills `into` from `at` on, or fails.
    pub fn read_at(self: &Arc<Self>, at: u64, into: &mut [u8]) -> io::Result<()> {
        self.with(|file| read_exact_at(file, at, into))
    }

    fn with<T>(self: &Arc<Self>, work: impl FnOnce(&File) -> io::Result<T>) -> io::Result<T> {
        self.used.store(READS.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
        let mut handles = locked(&self.handles);
        // Windows lets only one thread at a time read through a handle, so there each has one to itself while it reads.
        let there = if cfg!(windows) { handles.pop() } else { handles.last().cloned() };
        let file = match there {
            Some(file) => file,
            None => {
                let file = Arc::new(File::open(&self.path)?);
                if !cfg!(windows) {
                    handles.push(file.clone());
                }
                file
            }
        };
        drop(handles);
        let done = work(&file);
        if cfg!(windows) {
            locked(&self.handles).push(file);
        }
        // It may also have been closed for others while it was read.
        if !self.is_noted.load(Ordering::Acquire) {
            self.make_room();
        }
        done
    }

    /// Notes that it is open, and closes the file that wasn't read for longest if there are too many.
    fn make_room(self: &Arc<Self>) {
        let mut open = locked(&OPEN);
        open.retain(|file| file.strong_count() > 0);
        if !self.is_noted.swap(true, Ordering::AcqRel) {
            open.push(Arc::downgrade(self));
        }
        while open.len() > MOST_OPEN {
            let last_read = |file: &Weak<Self>| file.upgrade().map_or(0, |file| file.used.load(Ordering::Relaxed));
            let Some(oldest) = (0..open.len()).min_by_key(|at| last_read(&open[*at])) else { break };
            if let Some(file) = open.swap_remove(oldest).upgrade() {
                file.is_noted.store(false, Ordering::Release);
                locked(&file.handles).clear();
            }
        }
    }
}

#[cfg(unix)]
fn read_exact_at(file: &File, at: u64, into: &mut [u8]) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, into, at)
}

#[cfg(windows)]
fn read_exact_at(file: &File, mut at: u64, mut into: &mut [u8]) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !into.is_empty() {
        match file.seek_read(into, at) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => (at, into) = (at + count as u64, &mut into[count..]),
            Err(why) if why.kind() == io::ErrorKind::Interrupted => {}
            Err(why) => return Err(why),
        }
    }
    Ok(())
}

/// A browser has no files, see [`ByteRange`](crate::page::ByteRange).
#[cfg(not(any(unix, windows)))]
fn read_exact_at(_: &File, _: u64, _: &mut [u8]) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_open(file: &SharedFile) -> bool {
        !locked(&file.handles).is_empty()
    }

    #[test]
    fn of_many_files_only_those_read_last_stay_open() {
        let folder = std::env::temp_dir().join(format!("horizon-shared-files-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let files: Vec<_> = (0..MOST_OPEN as u32 * 3).map(|number| {
            let path = folder.join(number.to_string());
            std::fs::write(&path, number.to_le_bytes()).unwrap();
            SharedFile::new(path)
        }).collect();
        for _ in 0..2 {
            for (number, file) in (0u32..).zip(&files) {
                let mut read = [0; 4];
                file.read_at(0, &mut read).unwrap();
                assert_eq!((u32::from_le_bytes(read), file.size().unwrap()), (number, 4));
                assert!(is_open(file) && files.iter().filter(|file| is_open(file)).count() <= MOST_OPEN);
            }
        }
        assert!(files[0].read_at(1, &mut [0; 4]).is_err());
        // Nothing holds the files any more, or Windows would keep the folder.
        drop(files);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn threads_read_one_file_beside_each_other() {
        let path = std::env::temp_dir().join(format!("horizon-shared-file-{}", std::process::id()));
        std::fs::write(&path, (0..40_000u32).flat_map(u32::to_le_bytes).collect::<Vec<_>>()).unwrap();
        let file = SharedFile::new(&path);
        std::thread::scope(|scope| {
            for thread in 0..8u32 {
                let file = &file;
                scope.spawn(move || {
                    for number in (thread..40_000).step_by(8) {
                        let mut read = [0; 4];
                        file.read_at(u64::from(number) * 4, &mut read).unwrap();
                        assert_eq!(u32::from_le_bytes(read), number);
                    }
                });
            }
        });
        drop(file);
        std::fs::remove_file(&path).unwrap();
    }
}
