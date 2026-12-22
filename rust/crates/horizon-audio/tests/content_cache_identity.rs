#![cfg(feature = "content")]

use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use horizon_audio::SoundCache;
use horizon_content::{AssetScope, ContentSource, ContentStore, MemorySource};

/// 16-bit stereo PCM WAV filled with `level`, matching C# `ContentDecodeTests.Wave`.
fn wave(level: i16) -> Vec<u8> {
    const FRAMES: usize = 8;
    let mut bytes = Vec::with_capacity(44 + FRAMES * 4);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36u32 + (FRAMES * 4) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&44_100u32.to_le_bytes());
    bytes.extend_from_slice(&(44_100u32 * 4).to_le_bytes());
    bytes.extend_from_slice(&4u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&((FRAMES * 4) as u32).to_le_bytes());
    for _ in 0..FRAMES * 2 {
        bytes.extend_from_slice(&level.to_le_bytes());
    }
    bytes
}

struct CountingMemorySource {
    inner: MemorySource,
    opens: AtomicUsize,
}

impl CountingMemorySource {
    fn new(path: &str, bytes: Vec<u8>) -> Self {
        Self {
            inner: MemorySource::from_entries([(path, bytes)]).unwrap(),
            opens: AtomicUsize::new(0),
        }
    }

    fn opens(&self) -> usize {
        self.opens.load(Ordering::Acquire)
    }
}

impl ContentSource for CountingMemorySource {
    fn open_read(&self, path: &str) -> io::Result<Box<dyn Read + Send>> {
        self.opens.fetch_add(1, Ordering::AcqRel);
        self.inner.open_read(path)
    }
    fn exists(&self, path: &str) -> bool {
        self.inner.exists(path)
    }
    fn dir_exists(&self, path: &str) -> bool {
        self.inner.dir_exists(path)
    }
    fn enumerate_files(&self, directory: &str, pattern: &str, recursive: bool) -> Vec<String> {
        self.inner.enumerate_files(directory, pattern, recursive)
    }
    fn enumerate_dirs(&self, directory: &str) -> Vec<String> {
        self.inner.enumerate_dirs(directory)
    }
    fn resolve_path(&self, path: &str) -> String {
        self.inner.resolve_path(path)
    }
    fn source_id(&self) -> u64 {
        self.inner.source_id()
    }
}

#[test]
fn sound_cache_separates_distinct_sources_with_same_path() {
    let cache = SoundCache::new();
    let first = MemorySource::from_entries([("sounds/hit.wav", wave(100))]).unwrap();
    let second = MemorySource::from_entries([("sounds/hit.wav", wave(20_000))]).unwrap();

    // Direct load_from_source must isolate distinct sources even at the exact same resolved path.
    let quiet = cache.load_from_source(&first, "sounds/hit.wav", None).unwrap();
    let loud = cache.load_from_source(&second, "sounds/hit.wav", None).unwrap();
    assert_eq!(quiet.samples()[0], 100);
    assert_eq!(loud.samples()[0], 20_000);
    assert_eq!(cache.inner().len(), 2);

    // ContentStore::install always advances the store version, even when reinstalling a source.
    let store_cache = SoundCache::new();
    let store = ContentStore::new(Arc::new(first));
    let store_quiet = store_cache
        .load_from_store(&store, "sounds/hit.wav", None)
        .unwrap();
    store.install(Arc::new(second));
    let store_loud = store_cache
        .load_from_store(&store, "sounds/hit.wav", None)
        .unwrap();
    assert_eq!(store_quiet.samples()[0], 100);
    assert_eq!(store_loud.samples()[0], 20_000);
    assert_eq!(store_cache.inner().len(), 2);
}

#[test]
fn sound_cache_reuses_within_same_source_and_releases_by_scope() {
    let cache = SoundCache::new();
    let src_a = CountingMemorySource::new("sounds/hit.wav", wave(100));
    let src_b = CountingMemorySource::new("sounds/hit.wav", wave(20_000));
    let scope_a = AssetScope::new("scene_a");
    let scope_b = AssetScope::new("scene_b");

    let a1 = cache
        .load_from_source(&src_a, "sounds/hit.wav", Some(&scope_a))
        .unwrap();
    let a2 = cache
        .load_from_source(&src_a, "sounds/hit.wav", Some(&scope_a))
        .unwrap();
    let b1 = cache
        .load_from_source(&src_b, "sounds/hit.wav", Some(&scope_b))
        .unwrap();
    assert_eq!(a1.samples()[0], 100);
    assert_eq!(a2.samples()[0], 100);
    assert_eq!(b1.samples()[0], 20_000);
    assert_eq!(src_a.opens(), 1);
    assert_eq!(src_b.opens(), 1);
    assert_eq!(cache.inner().len(), 2);

    assert_eq!(cache.release_scope(&scope_a), 1);
    assert_eq!(cache.inner().len(), 1);
    // Reloading after scope release re-opens source A without disturbing source B.
    let a3 = cache
        .load_from_source(&src_a, "sounds/hit.wav", Some(&scope_b))
        .unwrap();
    assert_eq!(a3.samples()[0], 100);
    assert_eq!(src_a.opens(), 2);
    assert_eq!(src_b.opens(), 1);
}

#[test]
fn sound_cache_invalidates_on_store_reload_notice() {
    let cache = SoundCache::new();
    let src = Arc::new(CountingMemorySource::new("sounds/hit.wav", wave(500)));
    let store = Arc::new(ContentStore::new(src.clone()));
    let listener = cache.attach_reload(&store);

    let first = cache
        .load_from_store(&store, "sounds/hit.wav", None)
        .unwrap();
    assert_eq!(first.samples()[0], 500);
    assert_eq!(src.opens(), 1);

    // Same key stays cached until reload notification.
    let _ = cache
        .load_from_store(&store, "sounds/hit.wav", None)
        .unwrap();
    assert_eq!(src.opens(), 1);

    store.notify_reloaded("sounds/hit.wav");
    let after = cache
        .load_from_store(&store, "sounds/hit.wav", None)
        .unwrap();
    assert_eq!(after.samples()[0], 500);
    assert_eq!(src.opens(), 2);

    assert!(store.off_reloaded(listener));
}

/// Custom third-party `ContentSource` returning the compatible default `source_id() == 0`.
struct DefaultIdSource {
    inner: MemorySource,
    opens: AtomicUsize,
}

impl DefaultIdSource {
    fn new(path: &str, bytes: Vec<u8>) -> Self {
        Self {
            inner: MemorySource::from_entries([(path, bytes)]).unwrap(),
            opens: AtomicUsize::new(0),
        }
    }

    fn opens(&self) -> usize {
        self.opens.load(Ordering::Acquire)
    }
}

impl ContentSource for DefaultIdSource {
    fn open_read(&self, path: &str) -> io::Result<Box<dyn Read + Send>> {
        self.opens.fetch_add(1, Ordering::AcqRel);
        self.inner.open_read(path)
    }
    fn exists(&self, path: &str) -> bool {
        self.inner.exists(path)
    }
    fn dir_exists(&self, path: &str) -> bool {
        self.inner.dir_exists(path)
    }
    fn enumerate_files(&self, directory: &str, pattern: &str, recursive: bool) -> Vec<String> {
        self.inner.enumerate_files(directory, pattern, recursive)
    }
    fn enumerate_dirs(&self, directory: &str) -> Vec<String> {
        self.inner.enumerate_dirs(directory)
    }
    fn resolve_path(&self, path: &str) -> String {
        self.inner.resolve_path(path)
    }
    // Deliberately inherits default source_id() == 0.
}

#[test]
fn unknown_identity_sources_never_share_cached_sounds() {
    let cache = SoundCache::new();
    let first = DefaultIdSource::new("sounds/hit.wav", wave(123));
    let second = DefaultIdSource::new("sounds/hit.wav", wave(19_876));
    assert_eq!(first.source_id(), 0);
    assert_eq!(second.source_id(), 0);

    let a = cache
        .load_from_source(&first, "sounds/hit.wav", None)
        .unwrap();
    let b = cache
        .load_from_source(&second, "sounds/hit.wav", None)
        .unwrap();
    assert_eq!(a.samples()[0], 123);
    assert_eq!(b.samples()[0], 19_876);
    assert_eq!(first.opens(), 1);
    assert_eq!(second.opens(), 1);
    // Unknown-identity sources bypass the shared cache so no wrong sound can ever be retained.
    assert!(cache.inner().is_empty());
}

#[test]
fn cloned_and_mutated_memory_sources_do_not_share_stale_sounds() {
    let cache = SoundCache::new();
    let mut original = MemorySource::from_entries([("sounds/hit.wav", wave(100))]).unwrap();
    let mut cloned = original.clone();
    assert_ne!(original.source_id(), cloned.source_id());

    cloned.insert("sounds/hit.wav", wave(20_000)).unwrap();
    let orig_sound = cache
        .load_from_source(&original, "sounds/hit.wav", None)
        .unwrap();
    let clone_sound = cache
        .load_from_source(&cloned, "sounds/hit.wav", None)
        .unwrap();
    assert_eq!(orig_sound.samples()[0], 100);
    assert_eq!(clone_sound.samples()[0], 20_000);

    // Mutating original advances its source_id so the cache does not serve the old clip.
    original.insert("sounds/hit.wav", wave(7_777)).unwrap();
    let updated = cache
        .load_from_source(&original, "sounds/hit.wav", None)
        .unwrap();
    assert_eq!(updated.samples()[0], 7_777);
}

#[test]
fn primed_source_clones_share_until_replaced_and_separate_instances_isolate() {
    use horizon_content::PrimedSource;

    let cache = SoundCache::new();
    let p1 = PrimedSource::new();
    let p2 = p1.clone();
    let p3 = PrimedSource::new();
    assert_eq!(p1.source_id(), p2.source_id());
    assert_ne!(p1.source_id(), p3.source_id());

    p1.prime("sounds/hit.wav", wave(150)).unwrap();
    p3.prime("sounds/hit.wav", wave(25_000)).unwrap();

    let s1 = cache.load_from_source(&p1, "sounds/hit.wav", None).unwrap();
    let s2 = cache.load_from_source(&p2, "sounds/hit.wav", None).unwrap();
    let s3 = cache.load_from_source(&p3, "sounds/hit.wav", None).unwrap();
    assert_eq!(s1.samples()[0], 150);
    assert_eq!(s2.samples()[0], 150);
    assert_eq!(s3.samples()[0], 25_000);
    assert_eq!(cache.inner().len(), 2);

    // Replacing bytes in p1 advances the shared inner MemorySource source_id, so p2 sees v2.
    p1.prime("sounds/hit.wav", wave(9_000)).unwrap();
    let s2_after = cache.load_from_source(&p2, "sounds/hit.wav", None).unwrap();
    assert_eq!(s2_after.samples()[0], 9_000);
}

#[test]
fn overlay_source_precedence_and_long_path_key_do_not_collide() {
    use horizon_content::OverlaySource;

    let long_name = format!("sounds/{}/hit.wav", "nested_".repeat(40));
    let packed = MemorySource::from_entries([(long_name.as_str(), wave(111))]).unwrap();
    let loose = MemorySource::from_entries([(long_name.as_str(), wave(22_222))]).unwrap();
    let overlay =
        OverlaySource::new(vec![Box::new(loose), Box::new(packed.clone())]).unwrap();

    let cache = SoundCache::new();
    let from_overlay = cache.load_from_source(&overlay, &long_name, None).unwrap();
    let from_packed = cache.load_from_source(&packed, &long_name, None).unwrap();
    assert_eq!(from_overlay.samples()[0], 22_222);
    assert_eq!(from_packed.samples()[0], 111);
    assert_eq!(cache.inner().len(), 2);
}
