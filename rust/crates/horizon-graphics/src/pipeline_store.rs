//! Keeps compiled pipelines between the starts of a program on Vulkan. The driver has a store as well, but all programs of
//! the computer share it, and when it is full a game compiles everything again at each start, which takes seconds. On DX12
//! `shader_store` does this, and Metal and browsers do it themselves.
//!
//! Each program has a file for each card, and a new one after an update of the program or of the driver. It is read when
//! the device is made, and written off the main thread once pictures are shown and nothing has been compiled for a moment,
//! and at the end. Every place of the engine that makes a pipeline asks [`of`] for it, and a test looks that none is left out.
//!
//! With src/experimental.rs, src/trusted.rs and src/card.rs this is all the unsafe code there is in this crate.
#![allow(unsafe_code)]

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime};

/// Names a folder for this and goes before the one of the program. For tests, `shader_store` uses it too.
pub(crate) const SETTING: &str = "HORIZON_SHADERS";
const KIND: &str = "pipelines";
/// Goes up when the file is put together in another way.
const VERSION: &str = "Horizon Vulkan 1";
const HASH: usize = 32;
/// A file that would be longer is thrown away, and the next start begins a new one. What is in it never goes otherwise.
const MOST: usize = 128 << 20;
/// All files together. The ones that weren't used for the longest time go first.
const MOST_OF_ALL: u64 = 512 << 20;
const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// What nobody has used for so long goes.
const KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// For so long nothing may have been compiled before the file is written while the program runs.
const QUIET: Duration = Duration::from_secs(2);

static FOLDER: OnceLock<fn() -> Option<PathBuf>> = OnceLock::new();
/// Those of the devices there are. A device can't be asked for something of ours.
static OPEN: Mutex<Vec<Weak<Kept>>> = Mutex::new(Vec::new());
static COMPILED: AtomicU32 = AtomicU32::new(0);
thread_local! {
    static COMPILED_HERE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// How many pipelines this program has compiled so far, on all devices, for somebody who waits for them.
pub fn compiled() -> u32 {
    COMPILED.load(Ordering::Relaxed)
}

/// How many of them this thread has compiled itself. The one that draws has to wait for each.
pub fn compiled_here() -> u32 {
    COMPILED_HERE.get()
}

fn locked<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// From here on devices on Vulkan keep their pipelines in this folder, which is only asked for when there is one. Only
/// the first call of a program counts.
pub fn keep_in(folder: fn() -> Option<PathBuf>) {
    _ = FOLDER.set(folder);
}

fn folder() -> Option<PathBuf> {
    match std::env::var_os(SETTING).filter(|folder| !folder.is_empty()) {
        Some(folder) => Some(folder.into()),
        None => FOLDER.get()?(),
    }
}

/// The pipelines of one device.
#[derive(Debug)]
pub(crate) struct Kept {
    device: horizon_gpu::Device,
    cache: horizon_gpu::PipelineCache,
    file: Kind,
    work: Mutex<Work>,
    /// Held while the file is written.
    writes: Mutex<()>,
}

#[derive(Debug)]
struct Work {
    /// How many pipelines are being compiled.
    running: u32,
    /// How many have been, and how many of them there were when the file was last written.
    made: u64,
    written: u64,
    last: Instant,
}

impl Work {
    fn new() -> Self {
        Self { running: 0, made: 0, written: 0, last: Instant::now() }
    }

    fn is_due(&self, now: Instant) -> bool {
        self.running == 0 && self.made != self.written && now.saturating_duration_since(self.last) >= QUIET
    }
}

/// The store of a device while a pipeline is compiled. It has to live until the pipeline is there, which it does as part
/// of the call.
pub struct Making(Option<Arc<Kept>>);

/// For the `cache` of a pipeline: `cache: pipeline_store::of(device).cache()`. There is none where the device keeps nothing.
pub fn of(device: &horizon_gpu::Device) -> Making {
    let mut open = locked(&OPEN);
    open.retain(|kept| kept.strong_count() > 0);
    let kept = open.iter().filter_map(Weak::upgrade).find(|kept| kept.device == *device);
    drop(open);
    if let Some(kept) = &kept {
        locked(&kept.work).running += 1;
    }
    Making(kept)
}

impl Making {
    pub fn cache(&self) -> Option<&horizon_gpu::PipelineCache> {
        self.0.as_ref().map(|kept| &kept.cache)
    }
}

impl Drop for Making {
    fn drop(&mut self) {
        COMPILED.fetch_add(1, Ordering::Relaxed);
        COMPILED_HERE.set(COMPILED_HERE.get().wrapping_add(1));
        if let Some(kept) = &self.0 {
            let mut work = locked(&kept.work);
            work.running -= 1;
            work.made += 1;
            work.last = Instant::now();
        }
    }
}

/// What a device needs so that its pipelines can be kept. Nothing where they aren't.
pub(crate) fn feature(adapter: &horizon_gpu::Adapter) -> horizon_gpu::Features {
    let wanted = horizon_gpu::util::pipeline_cache_key(&adapter.get_info()).is_some() && (FOLDER.get().is_some() || std::env::var_os(SETTING).is_some());
    if wanted { adapter.features() & horizon_gpu::Features::PIPELINE_CACHE } else { horizon_gpu::Features::empty() }
}

impl Kept {
    /// `None` when the device keeps none, because of what it is or because there is no folder for it.
    pub(crate) async fn open(adapter: &horizon_gpu::Adapter, device: &horizon_gpu::Device) -> Option<Arc<Self>> {
        if !device.features().contains(horizon_gpu::Features::PIPELINE_CACHE) {
            return None;
        }
        let begun = Instant::now();
        let folder = folder()?;
        fs::create_dir_all(&folder).ok()?;
        let info = adapter.get_info();
        let file = Kind::new(&folder, &horizon_gpu::util::pipeline_cache_key(&info)?, &format!("{}, {}", info.driver, info.driver_info));
        let found = file.read();
        let scope = device.push_error_scope(horizon_gpu::ErrorFilter::Validation);
        // SAFETY: the data must be what `get_data` returned earlier. Only `Kind::write` makes these files, and only of that.
        // `Kind::read` gives nothing back unless the checksum in the file is that of the data together with the card, the
        // driver and the program, so neither half a file or one with other bytes gets here, nor one of another card or
        // driver. wgpu then compares the card and the version of the driver with its own header, and `fallback` begins an
        // empty cache when they differ. The checksum doesn't keep out somebody who writes such a file on purpose. The folder
        // belongs to the user, and who can write there can start programs as them as well.
        let cache = unsafe {
            device.create_pipeline_cache(&horizon_gpu::PipelineCacheDescriptor {
                label: Some("kept pipelines"),
                data: found.as_deref(),
                fallback: true,
            })
        };
        if let Some(error) = scope.pop().await {
            horizon_core::log_info!("compiled pipelines are not kept: {error}");
            _ = fs::remove_file(&file.path);
            return None;
        }
        if let Some(found) = &found {
            let (size, time) = (found.len() as f64 / 1e6, begun.elapsed().as_millis());
            horizon_core::log_info!("Loaded {size:.1} MB of compiled pipelines in {time} ms");
        }
        let old = file.clone();
        _ = std::thread::Builder::new().name("Old pipelines".into()).spawn(move || old.tidy());
        let kept = Arc::new(Self { device: device.clone(), cache, file, work: Mutex::new(Work::new()), writes: Mutex::new(()) });
        locked(&OPEN).push(Arc::downgrade(&kept));
        Some(kept)
    }

    /// Called with every picture that was shown. Writes the file on a thread of its own when there is something new.
    pub(crate) fn picture_shown(self: &Arc<Self>) {
        let mut work = locked(&self.work);
        if !work.is_due(Instant::now()) {
            return;
        }
        // The thread says itself what is written, so that nobody who ends the program meanwhile takes it for done. Until it
        // has, the next picture isn't to start another one.
        work.last = Instant::now();
        drop(work);
        let kept = self.clone();
        _ = std::thread::Builder::new().name("Keep pipelines".into()).spawn(move || kept.finish());
    }

    /// Writes what is new, and waits for a thread that does so already.
    pub(crate) fn finish(&self) {
        let _one_at_a_time = locked(&self.writes);
        let mut work = locked(&self.work);
        if work.made == work.written {
            return;
        }
        work.written = work.made;
        drop(work);
        if let Some(data) = self.cache.get_data() {
            self.file.write(&data);
        }
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        self.finish();
    }
}

/// A file, with all that says whether what is in it fits.
#[derive(Clone, Debug)]
struct Kind {
    path: PathBuf,
    /// The beginning of its name, which stays the same after an update.
    whose: String,
    stamp: String,
}

/// Sixteen letters are enough for names. What counts is the checksum in the file.
fn short(text: &str) -> String {
    blake3::hash(text.as_bytes()).to_hex()[..16].to_owned()
}

impl Kind {
    fn new(folder: &Path, card: &str, driver: &str) -> Self {
        let program = std::env::current_exe().unwrap_or_default();
        let about = fs::metadata(&program).ok();
        let changed = about.as_ref().and_then(|about| about.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok());
        let length = about.map_or(0, |about| about.len());
        let version = format!("{VERSION}, {}, {length}, {}", env!("CARGO_PKG_VERSION"), changed.unwrap_or_default().as_nanos());
        Self::named(folder, &program.to_string_lossy(), card, &format!("{driver}, {version}"))
    }

    fn named(folder: &Path, program: &str, card: &str, version: &str) -> Self {
        let whose = format!("{}-{}-", short(program), short(card));
        let path = folder.join(format!("{whose}{}.{KIND}", short(version)));
        Self { path, whose, stamp: format!("{program}\n{card}\n{version}\n") }
    }

    fn checksum(&self, data: &[u8]) -> blake3::Hash {
        blake3::Hasher::new().update(self.stamp.as_bytes()).update(data).finalize()
    }

    /// The data, when it is whole and belongs here. A file with anything else in it goes. One that can't be read just now,
    /// since another program holds it, stays for the next start.
    fn read(&self) -> Option<Vec<u8>> {
        let about = fs::metadata(&self.path).ok()?;
        let fits = about.len() <= (HASH + MOST) as u64;
        let file = if fits { fs::read(&self.path).ok()? } else { vec![] };
        let whole = Some(file).and_then(|mut file| {
            let (hash, data) = file.split_first_chunk::<HASH>()?;
            (self.checksum(data).as_bytes() == hash).then(|| file.split_off(HASH))
        });
        if whole.is_none() {
            _ = fs::remove_file(&self.path);
        } else if about.modified().is_ok_and(|used| age(used) > DAY) {
            _ = OpenOptions::new().write(true).open(&self.path).and_then(|file| file.set_modified(SystemTime::now()));
        }
        whole
    }

    /// Two games at once, or two devices of one, each write all they have. A file only gives way to a longer one: what the
    /// shorter one had besides is compiled at the next start and added then.
    fn write(&self, data: &[u8]) {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        if data.len() > MOST {
            horizon_core::log_info!("The pipeline cache ({} MB) exceeds its limit. It is rebuilt on the next start", data.len() >> 20);
            _ = fs::remove_file(&self.path);
            return;
        }
        let there = fs::metadata(&self.path).map_or(0, |about| about.len());
        if data.is_empty() || there >= (HASH + data.len()) as u64 {
            return;
        }
        let mut file = self.checksum(data).as_bytes().to_vec();
        file.extend_from_slice(data);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let new = self.path.with_extension(format!("{}-{number}.tmp", std::process::id()));
        match fs::write(&new, file).and_then(|()| fs::rename(&new, &self.path)) {
            Ok(()) => horizon_core::log_info!("Saved {:.1} MB of compiled pipelines", data.len() as f64 / 1e6),
            Err(_) => _ = fs::remove_file(new),
        }
    }

    /// Takes away the files of earlier versions of this program, those nobody uses any more, and the oldest when there is
    /// too much.
    fn tidy(&self) {
        let Some(folder) = self.path.parent() else { return };
        let mut files = Vec::new();
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else { continue };
            let Some((ours, kind)) = name.split_once('.') else { continue };
            let is_ours = ours.len() == 50 && ours.split('-').all(|part| part.len() == 16 && part.bytes().all(|b| b.is_ascii_hexdigit()));
            let Some(about) = entry.metadata().ok().filter(|about| is_ours && about.is_file() && path != self.path) else { continue };
            let Ok(used) = about.modified() else { continue };
            let old = match kind {
                KIND => ours.starts_with(&self.whose) || age(used) > KEPT,
                // Of a program that ended while it wrote.
                _ if kind.ends_with(".tmp") => age(used) > HOUR,
                _ => continue,
            };
            if old {
                _ = fs::remove_file(path);
            } else if kind == KIND {
                files.push((used, about.len(), path));
            }
        }
        files.sort_by_key(|(used, ..)| std::cmp::Reverse(*used));
        let mut all = fs::metadata(&self.path).map_or(0, |about| about.len());
        for (_, length, path) in files {
            all += length;
            if all > MOST_OF_ALL {
                _ = fs::remove_file(path);
            }
        }
    }
}

fn age(time: SystemTime) -> Duration {
    time.elapsed().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("horizon-pipelines-{name}-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn count(folder: &Path) -> usize {
        fs::read_dir(folder).unwrap().count()
    }

    #[test]
    fn a_file_is_only_used_when_it_is_whole_and_fits() {
        let folder = scratch("whole");
        let file = Kind::named(&folder, "game", "card", "driver 1, program 1");
        assert_eq!(file.read(), None);
        file.write(b"compiled");
        assert_eq!(file.read().as_deref(), Some(&b"compiled"[..]));
        assert_eq!(count(&folder), 1, "nothing is left beside it");

        // Half a file, other bytes, nothing in it, or the file of another driver under this name.
        let whole = fs::read(&file.path).unwrap();
        let mut other = whole.clone();
        *other.last_mut().unwrap() ^= 1;
        let foreign = Kind::named(&folder, "game", "card", "driver 2, program 1");
        for damaged in [&whole[..whole.len() - 1], &other[..], &[], &whole[..7]] {
            fs::write(&file.path, damaged).unwrap();
            assert_eq!(file.read(), None);
            assert!(!file.path.exists());
        }
        fs::write(&foreign.path, &whole).unwrap();
        assert_eq!(foreign.read(), None);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_shorter_of_two_does_not_replace_the_longer() {
        let folder = scratch("longer");
        let file = Kind::named(&folder, "game", "card", "1");
        file.write(b"one two three");
        file.write(b"one four");
        assert_eq!(file.read().as_deref(), Some(&b"one two three"[..]));
        std::thread::scope(|threads| {
            for number in 1..9_u8 {
                let file = &file;
                threads.spawn(move || file.write(&vec![number; 1000 * usize::from(number)]));
            }
        });
        let left = file.read().expect("one of them, and whole");
        assert!(left.len() >= 1000 && left.iter().all(|byte| *byte == left[0]));
        assert_eq!(count(&folder), 1);
        // Too much is as good as nothing.
        file.write(&vec![0; MOST + 1]);
        assert_eq!(count(&folder), 0);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn old_files_go_and_the_others_stay() {
        let folder = scratch("old");
        let old = |path: &Path, age: Duration| {
            OpenOptions::new().write(true).open(path).unwrap().set_modified(SystemTime::now() - age).unwrap();
        };
        let mine = Kind::named(&folder, "game", "card", "2");
        let before = Kind::named(&folder, "game", "card", "1");
        let second_card = Kind::named(&folder, "game", "other card", "1");
        let other = Kind::named(&folder, "other game", "card", "1");
        let forgotten = Kind::named(&folder, "a third game", "card", "1");
        for file in [&mine, &before, &second_card, &other, &forgotten] {
            file.write(b"compiled");
        }
        old(&forgotten.path, 2 * KEPT);
        let (stopped, writing) = (other.path.with_extension("7-0.tmp"), other.path.with_extension("8-0.tmp"));
        let not_ours = [folder.join("something else.pipelines"), folder.join("shader.dxil"), folder.join("9.tmp")];
        for path in not_ours.iter().chain([&stopped, &writing]) {
            fs::write(path, "").unwrap();
        }
        old(&stopped, 2 * HOUR);
        not_ours.iter().for_each(|path| old(path, 2 * KEPT));
        mine.tidy();
        for path in [&mine.path, &second_card.path, &other.path, &writing].into_iter().chain(&not_ours) {
            assert!(path.exists(), "{}", path.display());
        }
        for path in [&before.path, &forgotten.path, &stopped] {
            assert!(!path.exists(), "{}", path.display());
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_file_is_written_when_nothing_is_compiled_any_more() {
        let mut work = Work::new();
        let later = work.last + QUIET;
        assert!(!work.is_due(later), "nothing new");
        work.made = 3;
        assert!(work.is_due(later) && !work.is_due(work.last));
        work.running = 1;
        assert!(!work.is_due(later));
        (work.running, work.written) = (0, 3);
        assert!(!work.is_due(later));
    }

    /// Whoever adds a pipeline gives it the store, or each start compiles it again. Tests need none, and `every_shader.rs` is
    /// one that has to compile everything itself.
    #[test]
    fn every_pipeline_of_the_engine_is_kept() {
        fn visit(folder: &Path, left_out: &mut Vec<String>, kept: &mut usize) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if path.is_dir() {
                    if !["tests", "target", "examples", "benches"].contains(&name.as_str()) {
                        visit(&path, left_out, kept);
                    }
                } else if name.ends_with(".rs") && !["tests.rs", "every_shader.rs"].contains(&name.as_str()) {
                    for (number, line) in fs::read_to_string(&path).unwrap().lines().enumerate() {
                        match line.trim().strip_prefix("cache: ") {
                            Some("None,") => left_out.push(format!("{}:{}", path.display(), number + 1)),
                            Some(cache) if cache.contains("pipeline_store::of(") => *kept += 1,
                            _ => {}
                        }
                    }
                }
            }
        }
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let (mut left_out, mut kept) = (Vec::new(), 0);
        visit(crates, &mut left_out, &mut kept);
        visit(&crates.with_file_name("src"), &mut left_out, &mut kept);
        assert!(left_out.is_empty(), "{left_out:#?}");
        assert!(kept > 40, "{kept}");
    }
}
