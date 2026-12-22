//! Content and localisation regression contracts ported from the C# `Horizon.Tests/Content`
//! sources (`ContentSourceTests`, `ContentRetentionTests`, and the script and language cases of
//! `ContentDecodeTests`), written against the public production APIs of `horizon-content` only.
//!
//! The unit tests inside the crate cover path helper functions and the basic localisation
//! round trip, so they are not repeated here. `docs/coverage/content-contracts.md` maps every
//! test to the C# source it comes from and lists what has no Rust counterpart.
//!
//! Nothing here writes to the file system. The few tests that touch the disk only read files of
//! this crate (`Cargo.toml`, `src/lib.rs`) through `CARGO_MANIFEST_DIR`.

use std::collections::BTreeMap;
use std::io::{self, Cursor, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use horizon_content::paths::is_rooted;
use horizon_content::{
    AssetCache, AssetScope, ContentError, ContentSource, ContentStore, DEFAULT_MAX_TOTAL_BYTES,
    DiskSource, FoundContent, LoadState, Localization, MemorySource, OverlaySource, Primed,
    PrimedSource, ReadAll, ReloadWatcher, SourceIncludeResolver, normalize_path, run_script,
};
use horizon_hidl::Value;

// ---------------------------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------------------------

/// The package of `ContentSourceTests.Package`: five files in three folders.
fn package() -> MemorySource {
    MemorySource::from_entries([
        ("Assets/data/moves.hor", "packed moves"),
        ("Assets/data/rules.hor", "packed rules"),
        ("Assets/data/deep/inner.hor", "packed inner"),
        ("Assets/readme", "packed readme"),
        ("shaders/a.slang", "packed shader"),
    ])
    .expect("the fixture paths are valid")
}

fn files(entries: &[(&str, &str)]) -> MemorySource {
    MemorySource::from_entries(
        entries
            .iter()
            .map(|(path, text)| (*path, text.as_bytes().to_vec())),
    )
    .expect("the fixture paths are valid")
}

fn manifest() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Every separator the same, so paths from sources that return host separators compare equal.
fn slashes(path: &str) -> String {
    path.replace('\\', "/")
}

fn sorted_slashes(paths: Vec<String>) -> Vec<String> {
    let mut paths: Vec<String> = paths.iter().map(|path| slashes(path)).collect();
    paths.sort();
    paths
}

fn open_error(source: &dyn ContentSource, path: &str) -> io::Error {
    match source.open_read(path) {
        Ok(_) => panic!("'{path}' was opened but should not have been"),
        Err(error) => error,
    }
}

fn content_error(error: &io::Error) -> ContentError {
    ContentError::of(error)
        .unwrap_or_else(|| panic!("'{error}' carries no ContentError"))
        .clone()
}

fn text_of(source: &dyn ContentSource, path: &str) -> String {
    source
        .read_text(path)
        .unwrap_or_else(|error| panic!("reading '{path}' failed: {error}"))
}

fn store_of(source: impl ContentSource + 'static) -> ContentStore {
    ContentStore::new(Arc::new(source))
}

/// A source whose reads give one byte at a time, which `MemoryContent.Trickle` does in C#.
struct TrickleSource {
    bytes: Vec<u8>,
}

struct Trickle(Cursor<Vec<u8>>);

impl Read for Trickle {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let limit = buffer.len().min(1);
        self.0.read(&mut buffer[..limit])
    }
}

impl ContentSource for TrickleSource {
    fn open_read(&self, path: &str) -> io::Result<Box<dyn Read + Send>> {
        if path == "a.txt" {
            Ok(Box::new(Trickle(Cursor::new(self.bytes.clone()))))
        } else {
            Err(ContentError::not_found(path).into())
        }
    }
    fn exists(&self, path: &str) -> bool {
        path == "a.txt"
    }
    fn dir_exists(&self, path: &str) -> bool {
        path.is_empty()
    }
    fn enumerate_files(&self, _: &str, _: &str, _: bool) -> Vec<String> {
        Vec::new()
    }
    fn enumerate_dirs(&self, _: &str) -> Vec<String> {
        Vec::new()
    }
    fn resolve_path(&self, path: &str) -> String {
        path.to_owned()
    }
}

/// A package whose files have write times that a test moves, which a disk does on its own.
#[derive(Default)]
struct StampedSource {
    inner: MemorySource,
    stamps: Mutex<BTreeMap<String, SystemTime>>,
}

impl StampedSource {
    fn new(inner: MemorySource) -> Self {
        Self {
            inner,
            stamps: Mutex::default(),
        }
    }

    fn stamp(&self, path: &str, seconds: Option<u64>) {
        let mut stamps = self.stamps.lock().unwrap();
        match seconds {
            Some(seconds) => {
                stamps.insert(
                    path.to_owned(),
                    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds),
                );
            }
            None => {
                stamps.remove(path);
            }
        }
    }
}

impl ContentSource for StampedSource {
    fn open_read(&self, path: &str) -> io::Result<Box<dyn Read + Send>> {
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
    fn last_write_time_utc(&self, path: &str) -> Option<SystemTime> {
        self.stamps.lock().unwrap().get(path).copied()
    }
}

// ---------------------------------------------------------------------------------------------
// Package paths (ContentSourceTests)
// ---------------------------------------------------------------------------------------------

#[test]
fn a_package_path_is_normalised_whatever_way_it_is_written() {
    let source = package();
    let canonical = "Assets/data/moves.hor";

    for written in [
        r"Assets\data\moves.hor",
        "./Assets//data/./deep/../moves.hor",
        r".\Assets\data\\deep\..\moves.hor",
    ] {
        assert_eq!(source.resolve_path(written), canonical, "{written}");
        assert!(source.exists(written), "{written}");
        assert_eq!(text_of(&source, written), "packed moves", "{written}");
    }

    assert_eq!(source.resolve_path(""), "");
    assert_eq!(source.resolve_path("."), "");
    assert_eq!(source.resolve_path("Assets/.."), "");
    assert_eq!(normalize_path(r"a\b/./c").as_deref(), Ok("a/b/c"));

    // The same folder written the same ways is the same folder, and a listing names the files the
    // way the package keeps them whichever way the folder was asked for.
    assert!(source.dir_exists(r"Assets\data\deep\.."));
    assert_eq!(
        source.enumerate_files(r"Assets\data", "*.hor", false),
        ["Assets/data/moves.hor", "Assets/data/rules.hor"]
    );
}

#[test]
fn a_file_is_added_under_the_path_the_package_keeps_it_by() {
    let mut source = MemorySource::new();
    source.insert(r"a\b/./c.txt", "c").unwrap();

    assert_eq!(source.files().collect::<Vec<_>>(), ["a/b/c.txt"]);
    assert!(source.dir_exists("a") && source.dir_exists("a/b"));
    assert_eq!(source.get("a/b/c.txt").as_deref(), Some(b"c".as_slice()));
    assert_eq!(source.insert("", "x"), Err("empty path".to_owned()));
    assert!(source.insert("../outside.hor", "x").is_err());
    assert!(source.insert("/rooted.hor", "x").is_err());
    assert_eq!(source.len(), 1);
}

#[test]
fn a_path_cannot_leave_the_package() {
    let source = package();

    for escape in [
        "../outside.hor",
        "Assets/../../outside.hor",
        r"..\outside.hor",
    ] {
        let error = open_error(&source, escape);
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{escape}");
        assert_eq!(
            content_error(&error),
            ContentError::invalid_path(escape, "A package path cannot leave its root."),
            "{escape}"
        );
        assert!(!source.exists(escape), "{escape}");
        assert!(!source.dir_exists(escape), "{escape}");
        assert!(
            source.enumerate_files(escape, "*", true).is_empty(),
            "{escape}"
        );
        assert!(source.enumerate_dirs(escape).is_empty(), "{escape}");
    }

    // Going up and back in is not leaving, going up from the root is.
    assert!(source.exists("Assets/data/../data/moves.hor"));
    assert!(!source.exists("../Assets/data/moves.hor"));
    assert!(!source.dir_exists(".."));
    assert!(source.enumerate_files("..", "*", true).is_empty());

    // A path that cannot be resolved is handed back as it was written, which is a cache key that
    // never matches a file.
    assert_eq!(source.resolve_path("../outside.hor"), "../outside.hor");
}

#[test]
fn a_rooted_path_is_no_package_path_unless_the_package_answers_for_a_disk_folder() {
    let source = package();

    for rooted in ["/abs/moves.hor", r"\abs\moves.hor", "C:/abs/moves.hor"] {
        let error = open_error(&source, rooted);
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{rooted}");
        assert_eq!(
            content_error(&error),
            ContentError::invalid_path(rooted, "A package path must be relative."),
            "{rooted}"
        );
        assert!(!source.exists(rooted), "{rooted}");
        assert!(!source.dir_exists(rooted), "{rooted}");
        assert!(
            source.enumerate_files(rooted, "*", false).is_empty(),
            "{rooted}"
        );
    }
    assert_eq!(
        normalize_path("/abs/moves.hor"),
        Err("A package path must be relative.".to_owned())
    );
}

#[test]
fn paths_are_case_sensitive_on_every_host() {
    let source = package();

    assert!(source.exists("Assets/data/moves.hor"));
    assert!(!source.exists("assets/data/moves.hor"));
    assert!(!source.exists("Assets/data/Moves.hor"));
    assert!(!source.dir_exists("assets"));
    assert!(source.enumerate_files("assets/data", "*", false).is_empty());
    // A pattern matches names the same strict way.
    assert!(
        source
            .enumerate_files("Assets/data", "*.HOR", false)
            .is_empty()
    );
    assert_eq!(
        source.enumerate_files("Assets/data", "M*", false),
        Vec::<String>::new()
    );
    assert_eq!(
        source.enumerate_files("Assets/data", "m*", false),
        ["Assets/data/moves.hor"]
    );
}

#[test]
fn a_missing_file_is_not_found_and_says_which() {
    let source = package();
    let error = open_error(&source, "Assets/data/nope.hor");

    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert_eq!(
        content_error(&error),
        ContentError::not_found("Assets/data/nope.hor")
    );
    assert_eq!(
        error.to_string(),
        "Content 'Assets/data/nope.hor' was not found."
    );

    // The path that is named is the one that was asked about, not the one it normalises to.
    let error = open_error(&source, r"Assets\data\nope.hor");
    assert_eq!(
        content_error(&error),
        ContentError::not_found(r"Assets\data\nope.hor")
    );
    assert_eq!(
        source.read_bytes("nope").unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn files_and_folders_are_told_apart_and_missing_ones_are_empty() {
    let source = package();

    assert!(!source.exists("Assets/data"), "a folder is no file");
    assert!(
        !source.dir_exists("Assets/data/moves.hor"),
        "a file is no folder"
    );
    assert!(source.dir_exists("Assets/data"));
    assert!(source.dir_exists("Assets/data/deep"));
    assert!(
        source.dir_exists(""),
        "the root is a folder of every package"
    );
    assert!(!source.exists(""));

    assert!(source.enumerate_files("Missing", "*", true).is_empty());
    assert!(source.enumerate_dirs("Missing").is_empty());
    assert!(
        source
            .enumerate_files("Assets/data/moves.hor", "*", false)
            .is_empty()
    );

    // A package keeps no write times; the C# DateTime.MinValue is None here.
    assert_eq!(source.last_write_time_utc("Assets/data/moves.hor"), None);
    assert_eq!(source.last_write_time_utc("Missing"), None);

    assert_eq!(
        source.load_state("Assets/data/moves.hor"),
        LoadState::Loaded
    );
    assert_eq!(
        source.load_state("Assets/data/nope.hor"),
        LoadState::Missing
    );
}

#[test]
fn listings_follow_the_folder_the_pattern_and_whether_they_recurse() {
    let source = package();
    let list =
        |dir: &str, pattern: &str, recursive: bool| source.enumerate_files(dir, pattern, recursive);

    assert_eq!(
        list("Assets/data", "*", false),
        ["Assets/data/moves.hor", "Assets/data/rules.hor"]
    );
    assert_eq!(
        list("Assets/data", "*.hor", false),
        list("Assets/data", "*", false)
    );
    assert_eq!(
        list("Assets/data", "moves.*", false),
        ["Assets/data/moves.hor"]
    );
    assert_eq!(
        list("Assets/data", "?oves.hor", false),
        ["Assets/data/moves.hor"]
    );
    assert_eq!(list("Assets/data", "*.slang", false), Vec::<String>::new());
    assert_eq!(list("Assets", "*", false), ["Assets/readme"]);

    // "*.*" is everything in the folder, a name without a dot included.
    assert_eq!(list("Assets", "*.*", false), ["Assets/readme"]);
    assert_eq!(
        list("Assets/data", "*.*", false),
        list("Assets/data", "*", false)
    );

    assert_eq!(
        list("Assets/data", "*.hor", true),
        [
            "Assets/data/deep/inner.hor",
            "Assets/data/moves.hor",
            "Assets/data/rules.hor"
        ]
    );
    assert_eq!(
        list("", "*", false),
        Vec::<String>::new(),
        "no file is right in the root"
    );
    assert_eq!(
        list("", "*", true),
        [
            "Assets/data/deep/inner.hor",
            "Assets/data/moves.hor",
            "Assets/data/rules.hor",
            "Assets/readme",
            "shaders/a.slang"
        ]
    );
    assert_eq!(list("", "*.slang", true), ["shaders/a.slang"]);

    assert_eq!(source.enumerate_dirs(""), ["Assets", "shaders"]);
    assert_eq!(source.enumerate_dirs("Assets"), ["Assets/data"]);
    assert_eq!(source.enumerate_dirs("Assets/data"), ["Assets/data/deep"]);
    assert!(source.enumerate_dirs("Assets/data/deep").is_empty());
}

#[test]
fn a_package_answers_for_the_absolute_paths_of_the_folder_it_stands_for() {
    let root = manifest().join("package-root");
    let source = package().with_disk_root(root.to_string_lossy());
    let at = |relative: &str| {
        relative
            .split('/')
            .fold(root.clone(), |path, part| path.join(part))
            .to_string_lossy()
            .into_owned()
    };
    let moves = at("Assets/data/moves.hor");

    assert_eq!(source.resolve_path(&moves), "Assets/data/moves.hor");
    assert!(source.exists(&moves));
    assert_eq!(text_of(&source, &moves), "packed moves");
    assert!(source.dir_exists(&at("Assets")));
    assert!(
        source.dir_exists(&root.to_string_lossy()),
        "the root itself"
    );

    // A path in another folder is nowhere in the package, however alike the names.
    let elsewhere = manifest().join("elsewhere").join("moves.hor");
    let elsewhere = elsewhere.to_string_lossy();
    assert!(!source.exists(&elsewhere));
    let error = open_error(&source, &elsewhere);
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert_eq!(
        content_error(&error),
        ContentError::invalid_path(&elsewhere, "The path is outside of the package.")
    );

    // Asked by where it is on the disk, a listing answers with paths on the disk.
    let rooted = source.enumerate_files(&at("Assets/data"), "*.hor", false);
    assert_eq!(rooted.len(), 2);
    for path in &rooted {
        assert!(is_rooted(path), "{path}");
        assert!(source.exists(path), "{path}");
    }
    assert_eq!(
        sorted_slashes(rooted)
            .iter()
            .map(|path| path.rsplit('/').next().unwrap().to_owned())
            .collect::<Vec<_>>(),
        ["moves.hor", "rules.hor"]
    );
    let dirs = source.enumerate_dirs(&at("Assets"));
    assert_eq!(dirs.len(), 1);
    assert!(is_rooted(&dirs[0]) && slashes(&dirs[0]).ends_with("Assets/data"));
}

// ---------------------------------------------------------------------------------------------
// Reading helpers (ContentSourceTests.ReadingHelpersCopeWithStreamsThatTrickle and BOMs)
// ---------------------------------------------------------------------------------------------

#[test]
fn reading_helpers_cope_with_streams_that_trickle() {
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice("first\r\nsecond\nthird".as_bytes());
    let source = TrickleSource {
        bytes: bytes.clone(),
    };

    assert_eq!(source.read_bytes("a.txt").unwrap(), bytes);
    assert_eq!(source.read_text("a.txt").unwrap(), "first\r\nsecond\nthird");
    assert_eq!(
        source.read_lines("a.txt").unwrap(),
        ["first", "second", "third"]
    );

    let mut seekable = source.open_seekable("a.txt").unwrap();
    let length = seekable.seek(SeekFrom::End(0)).unwrap();
    assert_eq!(length, bytes.len() as u64);
    seekable.seek(SeekFrom::Start(3)).unwrap();
    let mut rest = String::new();
    seekable.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "first\r\nsecond\nthird");

    assert_eq!(
        source.read_bytes("other").unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn text_is_read_by_its_byte_order_mark() {
    let utf16 = |bom: [u8; 2], text: &str, big: bool| {
        let mut bytes = bom.to_vec();
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&if big {
                unit.to_be_bytes()
            } else {
                unit.to_le_bytes()
            });
        }
        bytes
    };
    let utf32 = |bom: [u8; 4], text: &str, big: bool| {
        let mut bytes = bom.to_vec();
        for ch in text.chars() {
            let unit = ch as u32;
            bytes.extend_from_slice(&if big {
                unit.to_be_bytes()
            } else {
                unit.to_le_bytes()
            });
        }
        bytes
    };
    let text = "héllo wörld";
    let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
    utf8_bom.extend_from_slice(text.as_bytes());

    let source = MemorySource::from_entries([
        ("plain.txt", text.as_bytes().to_vec()),
        ("utf8.txt", utf8_bom),
        ("utf16le.txt", utf16([0xFF, 0xFE], text, false)),
        ("utf16be.txt", utf16([0xFE, 0xFF], text, true)),
        ("utf32le.txt", utf32([0xFF, 0xFE, 0, 0], text, false)),
        ("utf32be.txt", utf32([0, 0, 0xFE, 0xFF], text, true)),
    ])
    .unwrap();

    for name in [
        "plain.txt",
        "utf8.txt",
        "utf16le.txt",
        "utf16be.txt",
        "utf32le.txt",
        "utf32be.txt",
    ] {
        assert_eq!(text_of(&source, name), text, "{name}");
    }
}

#[test]
fn lines_end_at_either_newline_and_do_not_end_with_an_empty_one() {
    let source = files(&[
        ("mixed.txt", "a\r\nb\nc\rd"),
        ("final.txt", "a\nb\n"),
        ("blank.txt", "a\n\nb"),
        ("empty.txt", ""),
    ]);

    assert_eq!(
        source.read_lines("mixed.txt").unwrap(),
        ["a", "b", "c", "d"]
    );
    assert_eq!(source.read_lines("final.txt").unwrap(), ["a", "b"]);
    assert_eq!(source.read_lines("blank.txt").unwrap(), ["a", "", "b"]);
    assert!(source.read_lines("empty.txt").unwrap().is_empty());
}

// ---------------------------------------------------------------------------------------------
// Overlays (ContentSourceTests, ContentRetentionTests)
// ---------------------------------------------------------------------------------------------

/// Loose files on the disk (this crate's own folder, read only) over a package of the same
/// folder: `Cargo.toml` and `src/lib.rs` are in both, `src/packed-only.hor` only in the package.
fn loose_over_packed() -> OverlaySource {
    let root = manifest();
    let packed = files(&[
        ("Cargo.toml", "packed cargo"),
        ("src/lib.rs", "packed lib"),
        ("src/packed-only.hor", "packed only"),
    ])
    .with_disk_root(root.to_string_lossy());
    OverlaySource::new(vec![
        Box::new(DiskSource::with_root(&root)),
        Box::new(packed),
    ])
    .unwrap()
}

#[test]
fn an_overlay_needs_a_source() {
    assert_eq!(
        OverlaySource::new(Vec::new()).err(),
        Some("At least one content source is required.")
    );
}

#[test]
fn loose_files_win_over_packed_ones_and_the_rest_come_from_the_package() {
    let overlay = loose_over_packed();

    assert!(
        text_of(&overlay, "Cargo.toml").starts_with("[package]"),
        "the loose file is the one that is read"
    );
    assert!(text_of(&overlay, "src/lib.rs").contains("pub mod"));
    assert_eq!(text_of(&overlay, "src/packed-only.hor"), "packed only");
    assert!(overlay.exists("src/memory.rs"), "only loose");
    assert!(!overlay.exists("src/nope.hor"));
    assert!(!overlay.exists("src"), "a folder is no file");
    assert!(overlay.dir_exists("src"));

    let error = open_error(&overlay, "src/nope.hor");
    assert_eq!(error.kind(), ErrorKind::NotFound);
}

#[test]
fn a_loose_file_resolves_to_the_disk_and_a_packed_one_to_the_package() {
    let overlay = loose_over_packed();
    let store = store_of(loose_over_packed());
    let loose = manifest().join("Cargo.toml");

    let resolved = overlay.resolve_path("Cargo.toml");
    assert!(is_rooted(&resolved));
    assert_eq!(Path::new(&resolved), loose);
    assert_eq!(
        overlay.resolve_path("src/packed-only.hor"),
        "src/packed-only.hor"
    );
    // Asked by where it is on the disk, the answer is that path, whatever holds the file.
    let rooted = loose.to_string_lossy().into_owned();
    assert_eq!(Path::new(&overlay.resolve_path(&rooted)), loose);

    // So the two never share a cache key, and a key is tied to the installed source.
    let loose_key = store.cache_key("Cargo.toml");
    let packed_key = store.cache_key("src/packed-only.hor");
    assert!(
        loose_key.starts_with("0|") && is_rooted(&loose_key[2..]),
        "{loose_key}"
    );
    assert_eq!(packed_key, "0|src/packed-only.hor");
}

#[test]
fn an_overlay_lists_a_file_that_is_loose_and_packed_once() {
    let overlay = loose_over_packed();

    assert_eq!(
        sorted_slashes(overlay.enumerate_files("src", "lib.*", false)),
        ["src/lib.rs"]
    );
    assert_eq!(
        sorted_slashes(overlay.enumerate_files("src", "*.hor", false)),
        ["src/packed-only.hor"]
    );
    let all = sorted_slashes(overlay.enumerate_files("src", "*", false));
    assert!(
        all.contains(&"src/memory.rs".to_owned()),
        "a loose file is listed"
    );
    assert!(
        all.contains(&"src/packed-only.hor".to_owned()),
        "a packed one too"
    );
    assert_eq!(all.iter().filter(|path| *path == "src/lib.rs").count(), 1);

    // Asked by where it is on the disk, both sources answer with paths on the disk and it is
    // still one file.
    let src = manifest().join("src");
    let rooted = overlay.enumerate_files(&src.to_string_lossy(), "lib.rs", false);
    assert_eq!(rooted.len(), 1, "{rooted:?}");
    assert!(is_rooted(&rooted[0]));
    assert!(overlay.exists(&rooted[0]));

    // Folders are listed once as well.
    let dirs = sorted_slashes(overlay.enumerate_dirs(""));
    assert_eq!(
        dirs.iter().filter(|dir| *dir == "src").count(),
        1,
        "{dirs:?}"
    );
}

#[test]
fn an_absolute_alias_still_opens_the_same_file_after_resolving_an_overlay() {
    let first_root = manifest().join("first");
    let second_root = manifest().join("second");
    let first = MemorySource::from_entries([("art/hero.ase", vec![1u8])])
        .unwrap()
        .with_disk_root(first_root.to_string_lossy());
    let second = MemorySource::from_entries([("art/hero.ase", vec![2u8])])
        .unwrap()
        .with_disk_root(second_root.to_string_lossy());
    let store = store_of(OverlaySource::new(vec![Box::new(first), Box::new(second)]).unwrap());

    let first_path = first_root
        .join("art")
        .join("hero.ase")
        .to_string_lossy()
        .into_owned();
    let second_path = second_root
        .join("art")
        .join("hero.ase")
        .to_string_lossy()
        .into_owned();

    let first_found = store.find(&first_path);
    let second_found = store.find(&second_path);
    let named = store.find("art/hero.ase");

    assert_eq!(first_found.read_bytes().unwrap(), [1]);
    assert_eq!(second_found.read_bytes().unwrap(), [2]);
    assert_ne!(first_found.key, second_found.key);
    assert_eq!(
        named.read_bytes().unwrap(),
        [1],
        "the first source has the plain name"
    );
    assert_ne!(named.key, first_found.key);
    assert_ne!(named.key, second_found.key);
}

#[test]
fn an_overlay_says_how_far_a_file_has_come_by_the_best_of_its_sources() {
    let fetching = PrimedSource::new();
    let other = PrimedSource::new();
    let overlay = OverlaySource::new(vec![
        Box::new(fetching.clone()),
        Box::new(other.clone()),
        Box::new(files(&[("done.hor", "done")])),
    ])
    .unwrap();

    assert_eq!(overlay.load_state("unknown.hor"), LoadState::Missing);

    fetching.mark_failed("a.hor", "404");
    assert_eq!(overlay.load_state("a.hor"), LoadState::Failed("404".into()));

    other.mark_pending("a.hor").unwrap();
    assert_eq!(
        overlay.load_state("a.hor"),
        LoadState::Pending,
        "a fetch under way beats a failure"
    );
    assert!(!overlay.load_state("a.hor").is_settled());

    fetching.prime("a.hor", "now").unwrap();
    assert_eq!(overlay.load_state("a.hor"), LoadState::Loaded);
    assert_eq!(
        text_of(&overlay, "a.hor"),
        "now",
        "the source that has it is the one read"
    );
    assert_eq!(overlay.load_state("done.hor"), LoadState::Loaded);
}

// ---------------------------------------------------------------------------------------------
// Disk (DiskContent tests, read only)
// ---------------------------------------------------------------------------------------------

#[test]
fn a_disk_keeps_relative_listings_relative_and_absolute_ones_absolute() {
    let root = manifest();
    let disk = DiskSource::with_root(&root);

    assert_eq!(Path::new(&disk.resolve_path("")), root);
    assert_eq!(
        Path::new(&disk.resolve_path("src/lib.rs")),
        root.join("src").join("lib.rs")
    );
    assert_eq!(
        Path::new(&disk.resolve_path(r"src\lib.rs")),
        root.join("src").join("lib.rs"),
        "either separator"
    );

    let relative = disk.enumerate_files("src", "lib.rs", false);
    assert_eq!(relative.len(), 1);
    assert_eq!(Path::new(&relative[0]), Path::new("src").join("lib.rs"));

    let rooted = disk.enumerate_files(&root.join("src").to_string_lossy(), "lib.rs", false);
    assert_eq!(rooted.len(), 1);
    assert_eq!(Path::new(&rooted[0]), root.join("src").join("lib.rs"));

    assert!(disk.exists("Cargo.toml"));
    assert!(!disk.exists("src"), "a folder is no file");
    assert!(disk.dir_exists("src"));
    assert!(!disk.exists("src/missing-file.hor"));
    assert!(disk.enumerate_files("missing-folder", "*", true).is_empty());
    assert!(disk.last_write_time_utc("Cargo.toml").is_some());
    assert_eq!(disk.last_write_time_utc("missing-file.hor"), None);
    assert_eq!(
        open_error(&disk, "missing-file.hor").kind(),
        ErrorKind::NotFound
    );
}

// ---------------------------------------------------------------------------------------------
// The installed source and cache keys (ContentSourceTests.ACacheKeyChangesWithTheSource...)
// ---------------------------------------------------------------------------------------------

#[test]
fn a_cache_key_changes_with_the_source_but_the_path_doesnt() {
    let first: Arc<dyn ContentSource> = Arc::new(package());
    let second: Arc<dyn ContentSource> =
        Arc::new(files(&[("Assets/data/moves.hor", "second moves")]));
    let store = ContentStore::new(first.clone());

    assert_eq!(store.version(), 0);
    let first_key = store.cache_key("Assets/data/moves.hor");
    let found = store.find(r"Assets\data\moves.hor");
    assert_eq!(first_key, found.key);
    assert_eq!(first_key, "0|Assets/data/moves.hor");

    store.install(second.clone());
    assert_eq!(store.version(), 1);
    let second_key = store.cache_key("Assets/data/moves.hor");
    assert_ne!(first_key, second_key);
    assert_eq!(second_key, "1|Assets/data/moves.hor");

    // What was found before the swap still reads the source it came from, so a swapped-in source
    // cannot hand it somebody else's bytes under the same name.
    assert_eq!(found.path, "Assets/data/moves.hor");
    assert_eq!(found.source_id, 0);
    assert!(std::ptr::addr_eq(
        Arc::as_ptr(found.source().expect("found content keeps its source")),
        Arc::as_ptr(&first)
    ));
    assert_eq!(found.read_bytes().unwrap(), b"packed moves");
    assert!(found.exists());
    assert_eq!(
        store.find("Assets/data/moves.hor").read_bytes().unwrap(),
        b"second moves"
    );
}

#[test]
fn a_cache_key_can_carry_the_write_time_of_the_file() {
    let source = Arc::new(StampedSource::new(package()));
    let store = ContentStore::new(source.clone());

    // No write time, nothing to add.
    assert_eq!(
        store.cache_key_with_mtime("Assets/data/moves.hor"),
        store.cache_key("Assets/data/moves.hor")
    );

    source.stamp("Assets/data/moves.hor", Some(5));
    let at_five = store.cache_key_with_mtime("Assets/data/moves.hor");
    assert_eq!(at_five, "0|Assets/data/moves.hor|5000000000");
    source.stamp("Assets/data/moves.hor", Some(6));
    assert_ne!(store.cache_key_with_mtime("Assets/data/moves.hor"), at_five);
    assert_eq!(
        store.last_write_time_utc("Assets/data/moves.hor"),
        source.last_write_time_utc("Assets/data/moves.hor")
    );
}

#[test]
fn found_content_that_was_made_by_hand_has_no_source_to_read() {
    let found = FoundContent::new(7, "a/b.png");

    assert_eq!(found.key, "7|a/b.png");
    assert!(found.source().is_none());
    assert!(!found.exists());
    assert_eq!(found.last_write_time_utc(), None);
    assert_eq!(
        found.read_bytes().unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    assert_eq!(
        found.open_read().err().map(|e| e.kind()),
        Some(ErrorKind::Unsupported)
    );
}

#[test]
fn a_store_reads_through_whatever_source_is_installed() {
    let store = store_of(package());

    assert!(store.exists("Assets/readme"));
    assert!(store.dir_exists("Assets"));
    assert_eq!(store.resolve_path(r"Assets\readme"), "Assets/readme");
    assert_eq!(store.read_text("Assets/readme").unwrap(), "packed readme");
    assert_eq!(store.read_bytes("Assets/readme").unwrap(), b"packed readme");
    assert_eq!(
        store.read_lines("Assets/readme").unwrap(),
        ["packed readme"]
    );
    assert_eq!(
        store.enumerate_files("Assets", "*", false),
        ["Assets/readme"]
    );
    assert_eq!(store.enumerate_dirs("Assets"), ["Assets/data"]);
    assert_eq!(store.load_state("Assets/readme"), LoadState::Loaded);
    assert_eq!(
        store.open_seekable("Assets/readme").unwrap().into_inner(),
        b"packed readme"
    );

    store.install(Arc::new(files(&[("other", "o")])));
    assert!(!store.exists("Assets/readme"));
    assert!(store.exists("other"));
}

// ---------------------------------------------------------------------------------------------
// Asset scopes and caches (retention, finalizers)
// ---------------------------------------------------------------------------------------------

#[test]
fn releasing_a_scope_frees_what_only_it_used() {
    let cache = AssetCache::<String>::new();
    let scene = AssetScope::new("scene");
    let other = AssetScope::new("other");

    cache.insert("own", "own".to_owned(), Some(&scene));
    cache.insert("shared", "shared".to_owned(), Some(&scene));
    cache.insert("pinned", "pinned".to_owned(), None);
    cache.insert("pinned-and-used", "p".to_owned(), None);

    // Asking for a named asset notes that the scope uses it, and does not load it again.
    let loads = AtomicUsize::new(0);
    let load = |_: &str| -> Result<String, ()> {
        loads.fetch_add(1, Ordering::Relaxed);
        Ok("loaded".to_owned())
    };
    assert_eq!(
        *cache
            .get_or_load("shared", Some(&other), load)
            .unwrap()
            .value,
        "shared"
    );
    assert_eq!(
        *cache
            .get_or_load("pinned-and-used", Some(&scene), load)
            .unwrap()
            .value,
        "p"
    );
    assert_eq!(loads.load(Ordering::Relaxed), 0);
    assert_eq!(cache.len(), 4);

    assert_eq!(
        cache.release_scope(&scene),
        1,
        "only what nobody else uses goes"
    );
    assert!(scene.is_released());
    assert!(!cache.contains("own"));
    assert!(cache.contains("shared"), "another scope still uses it");
    assert!(cache.contains("pinned"));
    assert!(
        cache.contains("pinned-and-used"),
        "a pinned asset stays whoever used it"
    );

    assert_eq!(cache.release_scope(&other), 1);
    assert!(!cache.contains("shared"));
    assert_eq!(cache.len(), 2);
    assert_eq!(
        cache.release_scope(&other),
        0,
        "releasing twice frees nothing more"
    );

    cache.clear();
    assert!(cache.is_empty());
}

#[test]
fn an_entered_scope_owns_what_is_made_in_it() {
    let cache = AssetCache::<u32>::new();
    let outer = AssetScope::new("outer");
    let inner = AssetScope::new("inner");

    assert_eq!(AssetScope::current(), None);
    assert!(!AssetScope::is_global());
    {
        let _outer = outer.enter();
        assert_eq!(AssetScope::current(), Some(outer.clone()));
        cache.insert("outer", 1, None);
        {
            let _inner = inner.enter();
            assert_eq!(
                AssetScope::current().map(|scope| scope.id()),
                Some(inner.id())
            );
            cache.insert("inner", 2, None);
        }
        assert_eq!(
            AssetScope::current(),
            Some(outer.clone()),
            "leaving goes back to the one before"
        );

        // An explicit scope beats the entered one.
        cache.insert("explicit", 3, Some(&inner));
    }
    assert_eq!(AssetScope::current(), None);
    cache.insert("nobody's", 4, None);

    assert_eq!(
        cache.release_scope(&inner),
        2,
        "its own and the explicit one"
    );
    assert!(cache.contains("outer") && cache.contains("nobody's"));
    assert_eq!(cache.release_scope(&outer), 1);
    assert!(
        cache.contains("nobody's"),
        "what was made outside of any scope stays"
    );
}

#[test]
fn a_global_entry_is_nobodys_even_inside_a_scope() {
    let cache = AssetCache::<u32>::new();
    let scene = AssetScope::new("scene");
    let _scene = scene.enter();

    {
        let _global = AssetScope::enter_global();
        assert_eq!(AssetScope::current(), None);
        assert!(AssetScope::is_global());
        cache.insert("shared by everything", 1, None);

        // Entering a scope inside of it is made for that scope again, and leaving it is global again.
        let nested = AssetScope::new("nested");
        {
            let _nested = nested.enter();
            assert!(!AssetScope::is_global());
            assert_eq!(AssetScope::current(), Some(nested));
        }
        assert!(AssetScope::is_global());
        assert_eq!(AssetScope::current(), None);
    }

    assert!(!AssetScope::is_global());
    assert_eq!(AssetScope::current(), Some(scene.clone()));
    cache.insert("scene's", 2, None);

    assert_eq!(cache.release_scope(&scene), 1);
    assert!(cache.contains("shared by everything"));
}

#[test]
fn a_released_scope_owns_nothing_that_is_made_after() {
    let cache = AssetCache::<u32>::new();
    let scene = AssetScope::new("scene");
    scene.mark_released();
    assert!(scene.is_released());

    {
        let _entered = scene.enter();
        assert_eq!(
            AssetScope::current(),
            None,
            "a released scope enters as no scope"
        );
        cache.insert("made in it", 1, None);
    }
    cache.insert("given to it", 2, Some(&scene));

    // They belong to nobody, so releasing again frees neither.
    assert_eq!(cache.release_scope(&scene), 0);
    assert!(cache.contains("made in it") && cache.contains("given to it"));
}

#[test]
fn finalizers_run_newest_first_once_and_a_failing_one_does_not_stop_the_rest() {
    let scope = AssetScope::new("scene");
    let ran = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    for name in ["first", "second"] {
        let ran = ran.clone();
        scope.on_release(move || ran.lock().unwrap().push(name));
    }
    scope.on_release(|| panic!("a finalizer that fails"));
    {
        let ran = ran.clone();
        scope.on_release(move || ran.lock().unwrap().push("last"));
    }
    assert!(
        ran.lock().unwrap().is_empty(),
        "nothing runs before the scope is finalised"
    );

    // Clones are the same scope.
    assert_eq!(scope.clone().finalize(), 4);
    assert!(scope.is_released());
    assert_eq!(*ran.lock().unwrap(), ["last", "second", "first"]);

    assert_eq!(scope.finalize(), 0, "finalising again runs nothing");
    assert_eq!(ran.lock().unwrap().len(), 3);

    // One that is added to a finished scope runs at once.
    let late = ran.clone();
    scope.on_release(move || late.lock().unwrap().push("late"));
    assert_eq!(ran.lock().unwrap().last(), Some(&"late"));
}

#[test]
fn a_named_asset_is_loaded_once_and_a_failed_load_leaves_nothing() {
    let cache = AssetCache::<String>::new();
    let calls = AtomicUsize::new(0);
    let keys = Mutex::new(Vec::<String>::new());

    let load = |key: &str| -> Result<String, String> {
        calls.fetch_add(1, Ordering::Relaxed);
        keys.lock().unwrap().push(key.to_owned());
        Ok(format!("decoded {key}"))
    };

    let first = cache.get_or_load("0|a.png", None, load).unwrap();
    let again = cache.get_or_load("0|a.png", None, load).unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(
        *keys.lock().unwrap(),
        ["0|a.png"],
        "the loader is told the key"
    );
    assert!(
        Arc::ptr_eq(&first.value, &again.value),
        "the same decoded asset"
    );
    assert_eq!(
        cache.get("0|a.png").as_deref().map(String::as_str),
        Some("decoded 0|a.png")
    );

    let failed = cache.get_or_load("0|bad.png", None, |_| {
        Err::<String, _>("not a png".to_owned())
    });
    assert_eq!(failed.unwrap_err(), "not a png");
    assert!(!cache.contains("0|bad.png"));
    assert_eq!(cache.len(), 1);
}

#[test]
fn storing_again_replaces_the_value_and_keeps_every_owner() {
    let cache = AssetCache::<String>::new();
    let a = AssetScope::new("a");
    let b = AssetScope::new("b");

    let old = cache.insert("k", "old".to_owned(), Some(&a));
    let new = cache.reload("k", "new".to_owned(), Some(&b));

    assert_eq!(*old.value, "old", "who holds the old asset still has it");
    assert_eq!(cache.get("k").as_deref().map(String::as_str), Some("new"));
    assert!(Arc::ptr_eq(&cache.get("k").unwrap(), &new.value));
    assert_eq!(cache.len(), 1);

    assert_eq!(cache.release_scope(&a), 0, "b still uses it");
    assert_eq!(cache.release_scope(&b), 1);
    assert!(cache.is_empty());
}

#[test]
fn invalidating_by_key_prefix_and_path_drops_every_version_of_a_file() {
    let cache = AssetCache::<u32>::new();
    for key in [
        "0|Assets/a.png",
        "3|Assets/a.png",
        "3|Assets/a.png|1700000000",
        "3|Assets/ab.png",
        "3|Assets/a.png.bak",
        "3|Assets/sub/a.png",
    ] {
        cache.insert(key, 0, None);
    }

    assert_eq!(cache.invalidate_path("Assets/a.png"), 3);
    for kept in [
        "3|Assets/ab.png",
        "3|Assets/a.png.bak",
        "3|Assets/sub/a.png",
    ] {
        assert!(cache.contains(kept), "{kept}");
    }

    assert!(cache.invalidate("3|Assets/ab.png"));
    assert!(!cache.invalidate("3|Assets/ab.png"));
    assert_eq!(cache.invalidate_prefix("3|Assets/a"), 1);
    assert_eq!(cache.invalidate_prefix("9|"), 0);
    assert_eq!(cache.len(), 1);
}

#[test]
fn a_reload_notice_drops_what_was_cached_for_the_path_it_names() {
    let store = Arc::new(store_of(package()));
    let cache = Arc::new(AssetCache::<u32>::new());
    let id = cache.invalidate_on_reload(&store);

    cache.insert(store.cache_key("Assets/data/moves.hor"), 1, None);
    cache.insert(
        format!("{}|99", store.cache_key("Assets/data/moves.hor")),
        2,
        None,
    );
    cache.insert(store.cache_key("Assets/data/rules.hor"), 3, None);

    // A blank path is no notice.
    store.notify_reloaded("  ");
    store.notify_reloaded("");
    assert_eq!(cache.len(), 3);

    // The path is resolved the way the source does, so it may be written any way.
    store.notify_reloaded(r"Assets\data\moves.hor");
    assert_eq!(cache.len(), 1);
    assert!(cache.contains(&store.cache_key("Assets/data/rules.hor")));

    // A key made for an earlier source is dropped as well: it is the file that changed.
    let old_key = store.cache_key("Assets/data/rules.hor");
    store.install(Arc::new(package()));
    assert_ne!(old_key, store.cache_key("Assets/data/rules.hor"));
    store.notify_reloaded("Assets/data/rules.hor");
    assert!(cache.is_empty());

    // Unsubscribing ends it.
    cache.insert(store.cache_key("Assets/data/moves.hor"), 4, None);
    assert!(store.off_reloaded(id));
    assert!(!store.off_reloaded(id));
    store.notify_reloaded("Assets/data/moves.hor");
    assert_eq!(cache.len(), 1);
}

#[test]
fn a_reload_subscription_does_not_keep_the_cache_or_the_store_alive() {
    let store = Arc::new(store_of(package()));
    let cache = Arc::new(AssetCache::<u32>::new());
    cache.invalidate_on_reload(&store);

    let weak_cache = Arc::downgrade(&cache);
    drop(cache);
    assert!(
        weak_cache.upgrade().is_none(),
        "the listener only holds it weakly"
    );
    store.notify_reloaded("Assets/data/moves.hor");

    let cache = Arc::new(AssetCache::<u32>::new());
    cache.invalidate_on_reload(&store);
    let weak_store = Arc::downgrade(&store);
    drop(store);
    assert!(weak_store.upgrade().is_none(), "nor the store");
    assert!(cache.is_empty());
}

#[test]
fn listeners_hear_every_notice_in_the_order_they_subscribed() {
    let store = store_of(package());
    let heard = Arc::new(Mutex::new(Vec::<String>::new()));
    let first = {
        let heard = heard.clone();
        store.on_reloaded(Arc::new(move |path: &str| {
            heard.lock().unwrap().push(format!("1:{path}"))
        }))
    };
    let second = {
        let heard = heard.clone();
        store.on_reloaded(Arc::new(move |path: &str| {
            heard.lock().unwrap().push(format!("2:{path}"))
        }))
    };
    assert_ne!(first, second);

    store.notify_reloaded("x.hor");
    assert!(store.off_reloaded(first));
    store.notify_reloaded("y.hor");

    assert_eq!(*heard.lock().unwrap(), ["1:x.hor", "2:x.hor", "2:y.hor"]);
}

// ---------------------------------------------------------------------------------------------
// Watching files for changes
// ---------------------------------------------------------------------------------------------

fn stamped_store() -> (Arc<StampedSource>, Arc<ContentStore>) {
    let source = Arc::new(StampedSource::new(package()));
    let store = Arc::new(ContentStore::new(source.clone()));
    (source, store)
}

#[test]
fn a_watcher_reports_a_file_that_changed_appeared_or_went() {
    let (source, store) = stamped_store();
    source.stamp("Assets/data/moves.hor", Some(10));
    let mut watcher = ReloadWatcher::new();

    assert!(watcher.is_empty());
    assert!(watcher.watch(&store, "Assets/data/moves.hor"));
    assert!(watcher.watch(&store, "Assets/data/created.hor"));
    assert!(watcher.is_watching("Assets/data/moves.hor"));
    assert_eq!(watcher.len(), 2);
    assert!(
        watcher.check_now(&store).is_empty(),
        "nothing has happened yet"
    );

    source.stamp("Assets/data/moves.hor", Some(11));
    assert_eq!(
        watcher.check_now(&store),
        ["Assets/data/moves.hor"],
        "changed"
    );
    assert!(watcher.check_now(&store).is_empty(), "and said once");

    source.stamp("Assets/data/created.hor", Some(12));
    assert_eq!(
        watcher.check_now(&store),
        ["Assets/data/created.hor"],
        "created"
    );

    source.stamp("Assets/data/moves.hor", None);
    assert_eq!(
        watcher.check_now(&store),
        ["Assets/data/moves.hor"],
        "deleted"
    );

    assert!(watcher.unwatch("Assets/data/moves.hor"));
    assert!(!watcher.unwatch("Assets/data/moves.hor"));
    source.stamp("Assets/data/moves.hor", Some(99));
    assert!(watcher.check_now(&store).is_empty(), "no longer followed");
}

#[test]
fn watching_a_path_again_keeps_what_was_remembered_and_the_limit_holds() {
    let (source, store) = stamped_store();
    source.stamp("Assets/data/moves.hor", Some(1));
    let mut watcher = ReloadWatcher::new().with_limit(2);

    assert!(watcher.watch(&store, "Assets/data/moves.hor"));
    source.stamp("Assets/data/moves.hor", Some(2));
    assert!(
        watcher.watch(&store, "Assets/data/moves.hor"),
        "again is no new path"
    );
    assert_eq!(
        watcher.check_now(&store),
        ["Assets/data/moves.hor"],
        "the change is not forgotten"
    );

    assert!(watcher.watch(&store, "Assets/data/rules.hor"));
    assert!(
        !watcher.watch(&store, "shaders/a.slang"),
        "the limit is two"
    );
    assert_eq!(watcher.len(), 2);
    assert!(watcher.unwatch("Assets/data/rules.hor"));
    assert!(watcher.watch(&store, "shaders/a.slang"), "room again");
}

#[test]
fn a_watcher_only_looks_once_the_interval_has_passed() {
    let (source, store) = stamped_store();
    source.stamp("Assets/readme", Some(1));
    let mut watcher = ReloadWatcher::new().with_interval(1.0);
    watcher.watch(&store, "Assets/readme");
    source.stamp("Assets/readme", Some(2));

    assert!(watcher.poll(&store, 0.4).is_empty());
    assert!(watcher.poll(&store, 0.4).is_empty());
    assert!(
        watcher.poll(&store, -5.0).is_empty(),
        "time does not run backwards"
    );
    assert_eq!(
        watcher.poll(&store, 0.4),
        ["Assets/readme"],
        "1.2 seconds in"
    );

    // The wait starts over after a look.
    source.stamp("Assets/readme", Some(3));
    assert!(watcher.poll(&store, 0.5).is_empty());
    assert_eq!(watcher.poll(&store, 0.5), ["Assets/readme"]);
}

#[test]
fn a_source_without_write_times_never_reports_a_change() {
    let store = store_of(package());
    let mut watcher = ReloadWatcher::new();

    assert_eq!(watcher.watch_dir(&store, "Assets/data", "*.hor", true), 3);
    assert_eq!(watcher.len(), 3);
    assert!(watcher.check_now(&store).is_empty());
    assert_eq!(watcher.poll_and_notify(&store, 10.0), 0);

    let mut limited = ReloadWatcher::new().with_limit(2);
    assert_eq!(
        limited.watch_dir(&store, "Assets/data", "*.hor", true),
        2,
        "stops at the limit"
    );
}

#[test]
fn a_change_that_is_seen_drops_what_was_cached_for_the_file() {
    let (source, store) = stamped_store();
    let cache = Arc::new(AssetCache::<String>::new());
    cache.invalidate_on_reload(&store);
    let heard = Arc::new(Mutex::new(Vec::<String>::new()));
    {
        let heard = heard.clone();
        store.on_reloaded(Arc::new(move |path: &str| {
            heard.lock().unwrap().push(path.to_owned())
        }));
    }

    source.stamp("Assets/data/moves.hor", Some(1));
    let mut watcher = ReloadWatcher::new();
    watcher.watch_dir(&store, "Assets/data", "*.hor", false);
    cache.insert(
        store.cache_key_with_mtime("Assets/data/moves.hor"),
        "moves".into(),
        None,
    );
    cache.insert(
        store.cache_key_with_mtime("Assets/data/rules.hor"),
        "rules".into(),
        None,
    );

    source.stamp("Assets/data/moves.hor", Some(2));
    assert_eq!(watcher.poll_and_notify(&store, 1.0), 1);

    assert_eq!(*heard.lock().unwrap(), ["Assets/data/moves.hor"]);
    assert_eq!(cache.len(), 1);
    assert!(cache.contains(&store.cache_key_with_mtime("Assets/data/rules.hor")));
}

// ---------------------------------------------------------------------------------------------
// Files that are still arriving, or failed to (pending and failed sources)
// ---------------------------------------------------------------------------------------------

#[test]
fn a_file_that_is_being_fetched_is_pending_until_its_bytes_arrive() {
    let primed = PrimedSource::new();
    let store = store_of(primed.clone());
    assert!(primed.is_empty());

    primed.mark_pending("art/hero.png").unwrap();
    assert_eq!(store.load_state("art/hero.png"), LoadState::Pending);
    assert!(!store.load_state("art/hero.png").is_settled());
    assert!(!store.exists("art/hero.png"));
    assert_eq!(primed.pending(), ["art/hero.png"]);

    let error = open_error(&primed, "art/hero.png");
    assert_eq!(error.kind(), ErrorKind::WouldBlock);
    assert_eq!(content_error(&error), ContentError::pending("art/hero.png"));
    assert!(content_error(&error).is_pending());

    // A plain "not found" is told apart from "not yet" by asking what the source knows.
    let not_found = ContentError::not_found("art/hero.png");
    assert_eq!(
        store.explain_missing("art/hero.png", not_found.clone()),
        ContentError::pending("art/hero.png")
    );
    assert_eq!(
        store.explain_missing("art/other.png", ContentError::not_found("art/other.png")),
        ContentError::not_found("art/other.png")
    );
    let invalid = ContentError::invalid_path("x", "why");
    assert_eq!(
        store.explain_missing("art/hero.png", invalid.clone()),
        invalid,
        "other errors pass"
    );

    assert_eq!(
        primed.prime("art/hero.png", vec![1u8, 2, 3]).unwrap(),
        Primed::Added
    );
    assert!(primed.pending().is_empty());
    assert_eq!(store.load_state("art/hero.png"), LoadState::Loaded);
    assert_eq!(store.read_bytes("art/hero.png").unwrap(), [1, 2, 3]);
    assert_eq!(primed.total_bytes(), 3);
    assert_eq!(primed.len(), 1);
}

#[test]
fn priming_says_whether_it_added_replaced_or_changed_nothing() {
    let primed = PrimedSource::new();

    assert_eq!(primed.prime("a.bin", vec![1u8]).unwrap(), Primed::Added);
    assert_eq!(primed.prime("a.bin", vec![1u8]).unwrap(), Primed::Unchanged);
    assert_eq!(
        primed.prime(r".\a.bin", vec![2u8, 2]).unwrap(),
        Primed::Replaced
    );
    assert_eq!(
        primed.total_bytes(),
        2,
        "the old bytes are no longer counted"
    );

    // A readable file stays readable through a new fetch or a failed one.
    primed.mark_pending("a.bin").unwrap();
    primed.mark_failed("a.bin", "went away");
    assert_eq!(primed.load_state("a.bin"), LoadState::Loaded);
    assert_eq!(primed.read_bytes("a.bin").unwrap(), [2, 2]);
    assert!(primed.pending().is_empty() && primed.failures().is_empty());

    assert!(primed.forget("a.bin"));
    assert!(!primed.forget("a.bin"));
    assert_eq!(primed.load_state("a.bin"), LoadState::Missing);
    assert_eq!(primed.total_bytes(), 0);
    assert_eq!(open_error(&primed, "a.bin").kind(), ErrorKind::NotFound);
}

#[test]
fn a_failed_fetch_says_why_until_the_file_arrives() {
    let primed = PrimedSource::new();
    let store = store_of(primed.clone());
    primed.mark_failed("b.bin", "404 from the server");

    assert_eq!(
        store.load_state("b.bin"),
        LoadState::Failed("404 from the server".into())
    );
    assert!(store.load_state("b.bin").is_settled());
    assert_eq!(
        primed.failures(),
        [("b.bin".to_owned(), "404 from the server".to_owned())]
    );

    let error = open_error(&primed, "b.bin");
    assert_eq!(error.kind(), ErrorKind::Other);
    assert_eq!(
        content_error(&error),
        ContentError::io("b.bin", "404 from the server")
    );
    assert_eq!(
        store.explain_missing("b.bin", ContentError::not_found("b.bin")),
        ContentError::io("b.bin", "404 from the server")
    );

    primed.prime("b.bin", vec![9u8]).unwrap();
    assert!(primed.failures().is_empty());
    assert_eq!(store.load_state("b.bin"), LoadState::Loaded);
}

#[test]
fn a_source_that_holds_a_limit_of_bytes_says_which_file_did_not_fit() {
    let primed = PrimedSource::with_limit(8);

    assert_eq!(primed.prime("a", vec![0u8; 5]).unwrap(), Primed::Added);
    let error = primed.prime("b", vec![0u8; 5]).unwrap_err();
    assert_eq!(
        error,
        ContentError::io(
            "b",
            "the 8 byte limit of the source would be exceeded by 5 bytes"
        )
    );
    assert_eq!(
        primed.load_state("b"),
        LoadState::Failed("the 8 byte limit of the source would be exceeded by 5 bytes".into())
    );
    assert_eq!(primed.total_bytes(), 5);

    // A file that is replaced gives back its own bytes, and one that does not fit keeps the old.
    assert_eq!(primed.prime("a", vec![0u8; 8]).unwrap(), Primed::Replaced);
    assert_eq!(primed.total_bytes(), 8);
    assert!(primed.prime("a", vec![0u8; 9]).is_err());
    assert_eq!(primed.load_state("a"), LoadState::Loaded);
    assert_eq!(primed.read_bytes("a").unwrap().len(), 8);

    assert_eq!(DEFAULT_MAX_TOTAL_BYTES, 512 * 1024 * 1024);
}

#[test]
fn a_primed_source_is_shared_by_its_clones_and_takes_package_paths_only() {
    let primed = PrimedSource::new();
    let clone = primed.clone();
    clone.prime("data/a.hor", "from the clone").unwrap();

    assert_eq!(text_of(&primed, r"data\a.hor"), "from the clone");
    assert!(primed.dir_exists("data"));
    assert_eq!(
        primed.enumerate_files("data", "*.hor", false),
        ["data/a.hor"]
    );
    assert_eq!(primed.enumerate_dirs(""), ["data"]);
    assert_eq!(primed.resolve_path(r".\data\a.hor"), "data/a.hor");

    let rooted = primed.prime("/data/a.hor", "x").unwrap_err();
    assert_eq!(
        rooted,
        ContentError::invalid_path("/data/a.hor", "A package path must be relative.")
    );
    assert_eq!(
        primed.mark_pending("/data/b.hor").unwrap_err(),
        ContentError::invalid_path("/data/b.hor", "A package path must be relative.")
    );
    assert!(primed.prime("../a.hor", "x").is_err());
    assert!(primed.mark_pending("../a.hor").is_err());
    assert_eq!(primed.len(), 1);
}

// ---------------------------------------------------------------------------------------------
// Fetching (native transport reads from the disk; the browser transport is HTTP)
// ---------------------------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
mod fetching {
    use super::*;
    use horizon_content::{FetchLimits, FetchSource};
    use std::cell::RefCell;
    use std::future::Future;
    use std::rc::Rc;
    use std::task::{Context, Poll, Waker};

    fn block_on<F: Future>(future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
                return value;
            }
        }
    }

    fn from_this_crate() -> FetchSource {
        FetchSource::new(manifest().to_string_lossy())
    }

    #[test]
    fn a_fetched_file_arrives_in_the_source_it_is_read_from() {
        let fetch = from_this_crate();
        let primed = fetch.source();

        assert_eq!(block_on(fetch.fetch("Cargo.toml")), Ok(Primed::Added));
        assert!(
            primed
                .read_text("Cargo.toml")
                .unwrap()
                .starts_with("[package]")
        );
        assert_eq!(
            block_on(fetch.fetch(r".\Cargo.toml")),
            Ok(Primed::Unchanged)
        );
        assert!(primed.pending().is_empty());
        assert_eq!(fetch.base(), manifest().to_string_lossy());
    }

    #[test]
    fn a_fetch_that_fails_leaves_the_reason_in_the_source() {
        let fetch = from_this_crate();
        let primed = fetch.source();

        let error = block_on(fetch.fetch("missing/never.bin")).unwrap_err();
        assert!(
            matches!(&error, ContentError::Io { path, .. } if path == "missing/never.bin"),
            "{error:?}"
        );
        assert!(matches!(
            primed.load_state("missing/never.bin"),
            LoadState::Failed(_)
        ));
        assert_eq!(primed.failures().len(), 1);
        assert!(primed.pending().is_empty(), "it is not pending any more");
    }

    #[test]
    fn a_fetch_names_a_file_of_the_package_or_fails_before_it_starts() {
        let fetch = from_this_crate();
        let primed = fetch.source();

        assert_eq!(
            block_on(fetch.fetch("/Cargo.toml")),
            Err(ContentError::invalid_path(
                "/Cargo.toml",
                "A fetched path must be relative."
            ))
        );
        assert_eq!(
            block_on(fetch.fetch("")),
            Err(ContentError::invalid_path("", "A fetched path is empty."))
        );
        assert_eq!(
            block_on(fetch.fetch("../Cargo.toml")),
            Err(ContentError::invalid_path(
                "../Cargo.toml",
                "A package path cannot leave its root."
            ))
        );
        assert!(primed.pending().is_empty() && primed.failures().is_empty() && primed.is_empty());
    }

    #[test]
    fn a_file_larger_than_the_limit_is_refused() {
        let fetch = from_this_crate().with_limits(FetchLimits {
            max_file_bytes: 4,
            ..FetchLimits::default()
        });
        assert_eq!(fetch.limits().max_file_bytes, 4);

        let error = block_on(fetch.fetch("Cargo.toml")).unwrap_err();
        assert_eq!(
            error,
            ContentError::io("Cargo.toml", "larger than the 4 byte file limit")
        );
        assert!(matches!(
            fetch.source().load_state("Cargo.toml"),
            LoadState::Failed(_)
        ));

        // A limit of no files at a time still fetches, one after the other.
        let one_at_a_time = from_this_crate().with_limits(FetchLimits {
            concurrency: 0,
            ..FetchLimits::default()
        });
        assert_eq!(one_at_a_time.limits().concurrency, 1);
    }

    #[test]
    fn fetching_a_list_reports_what_was_stored_unchanged_and_failed() {
        let fetch = from_this_crate();
        let paths = [
            "Cargo.toml",
            "./Cargo.toml",
            "src/lib.rs",
            "nope.bin",
            "/rooted.bin",
        ]
        .map(String::from)
        .to_vec();

        let report = block_on(fetch.fetch_all(&paths));

        assert_eq!(
            report.stored, 2,
            "the same file listed twice is fetched once"
        );
        assert_eq!(report.unchanged, 0);
        assert!(!report.is_ok());
        let mut failed: Vec<&str> = report
            .failed
            .iter()
            .map(|(path, _)| path.as_str())
            .collect();
        failed.sort();
        assert_eq!(failed, ["/rooted.bin", "nope.bin"]);
        assert_eq!(fetch.source().len(), 2);

        let again = block_on(fetch.fetch_all(&["Cargo.toml".to_owned()]));
        assert_eq!((again.stored, again.unchanged, again.is_ok()), (0, 1, true));
    }

    #[test]
    fn a_manifest_that_lists_too_many_files_is_refused_whole() {
        let fetch = from_this_crate().with_limits(FetchLimits {
            max_manifest_entries: 1,
            ..FetchLimits::default()
        });

        // This crate's Cargo.toml has more than one line that is not a comment or blank.
        let error = block_on(fetch.fetch_manifest("Cargo.toml")).unwrap_err();
        assert!(
            matches!(&error, ContentError::InvalidData(message) if message.contains("more than the limit of 1")),
            "{error:?}"
        );
        assert_eq!(
            fetch.source().len(),
            1,
            "only the manifest itself was fetched"
        );
        let missing = block_on(fetch.fetch_manifest("no-manifest.txt")).unwrap_err();
        assert!(
            missing
                .to_string()
                .contains("Reading 'no-manifest.txt' failed"),
            "{missing}"
        );
    }

    #[test]
    fn a_future_that_is_dropped_before_it_runs_leaves_nothing_pending() {
        let fetch = from_this_crate();

        // There is no cancelling a fetch under way (the native transport finishes in one poll,
        // the browser one cannot be interrupted), but one that was never started marks nothing.
        drop(fetch.fetch("Cargo.toml"));
        drop(fetch.fetch_all(&["src/lib.rs".to_owned()]));

        assert!(fetch.source().pending().is_empty());
        assert!(fetch.source().is_empty());
    }

    #[test]
    fn a_spawned_fetch_marks_its_files_pending_and_reports_when_it_is_done() {
        let fetch = from_this_crate();
        let report = Rc::new(RefCell::new(None));
        let sink = report.clone();

        fetch.spawn_fetch(
            vec!["Cargo.toml".to_owned(), "nope.bin".to_owned()],
            move |done| *sink.borrow_mut() = Some(done),
        );

        // The native stand-in for a browser task polls once, and the file reads finish in it.
        let done = report.borrow_mut().take().expect("the report came back");
        assert_eq!(done.stored, 1);
        assert_eq!(done.failed.len(), 1);
        assert_eq!(done.failed[0].0, "nope.bin");
        assert_eq!(fetch.source().load_state("Cargo.toml"), LoadState::Loaded);
        assert!(matches!(
            fetch.source().load_state("nope.bin"),
            LoadState::Failed(_)
        ));

        let manifest_done = Rc::new(RefCell::new(None));
        let sink = manifest_done.clone();
        fetch.spawn_manifest("no-manifest.txt".to_owned(), move |result| {
            *sink.borrow_mut() = Some(result);
        });
        assert!(
            manifest_done
                .borrow()
                .as_ref()
                .is_some_and(|result| result.is_err())
        );
    }

    #[test]
    fn a_file_that_was_replaced_tells_the_store_so_that_caches_let_go_of_it() {
        let store = Arc::new(store_of(PrimedSource::new()));
        let primed = PrimedSource::new();
        primed.prime("Cargo.toml", "old bytes").unwrap();
        store.install(Arc::new(primed.clone()));

        let cache = Arc::new(AssetCache::<u32>::new());
        cache.invalidate_on_reload(&store);
        cache.insert(store.cache_key("Cargo.toml"), 1, None);
        cache.insert(store.cache_key("src/lib.rs"), 2, None);

        let heard = Arc::new(Mutex::new(Vec::<String>::new()));
        {
            let heard = heard.clone();
            store.on_reloaded(Arc::new(move |path: &str| {
                heard.lock().unwrap().push(path.to_owned())
            }));
        }
        let fetch = FetchSource::with_source(manifest().to_string_lossy(), primed.clone())
            .notify_store(&store);

        assert_eq!(block_on(fetch.fetch("src/lib.rs")), Ok(Primed::Added));
        assert!(
            heard.lock().unwrap().is_empty(),
            "a file that is new replaced nothing"
        );
        assert_eq!(block_on(fetch.fetch("Cargo.toml")), Ok(Primed::Replaced));

        assert_eq!(*heard.lock().unwrap(), ["Cargo.toml"]);
        assert!(!cache.contains(&store.cache_key("Cargo.toml")));
        assert!(cache.contains(&store.cache_key("src/lib.rs")));
        assert!(
            primed
                .read_text("Cargo.toml")
                .unwrap()
                .starts_with("[package]")
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Scripts and their includes (ContentDecodeTests.ScriptsIncludeFilesNextToTheIncludedFile...)
// ---------------------------------------------------------------------------------------------

fn no_host(name: &str, _: &[Value]) -> Result<Value, String> {
    Err(format!("{name} is not available in these tests"))
}

fn script_package() -> MemorySource {
    files(&[
        (
            "Assets/data/main.hor",
            "let shared = include(\"parts/shared.hor\");\nlet answer = shared.value;\n",
        ),
        (
            "Assets/data/parts/shared.hor",
            "let deeper = include(\"../more/deeper.hor\");\nlet value = deeper.number + 1;\n",
        ),
        ("Assets/data/more/deeper.hor", "let number = 41;\n"),
    ])
}

#[test]
fn scripts_include_files_next_to_the_included_file_inside_the_package() {
    let store = store_of(script_package());

    let run = run_script(&store, "Assets/data/main.hor", no_host).unwrap();

    assert_eq!(run.global("answer").and_then(Value::as_f64), Some(42.0));
    assert_eq!(run.path, "Assets/data/main.hor");
    assert_eq!(
        run.includes,
        [
            "Assets/data/parts/shared.hor",
            "Assets/data/more/deeper.hor"
        ]
    );
    assert_eq!(
        run.dependencies().collect::<Vec<_>>(),
        [
            "Assets/data/main.hor",
            "Assets/data/parts/shared.hor",
            "Assets/data/more/deeper.hor"
        ]
    );
    assert!(run.global("nothing").is_none());
}

#[test]
fn a_script_is_found_whichever_way_its_path_is_written() {
    let store = store_of(script_package());

    let run = run_script(&store, r"Assets\data\.\main.hor", no_host).unwrap();

    assert_eq!(
        run.path, "Assets/data/main.hor",
        "the dependency is the canonical path"
    );
    assert_eq!(run.global("answer").and_then(Value::as_f64), Some(42.0));
}

#[test]
fn an_include_that_climbs_out_of_the_scripts_folder_is_found_and_listed_once() {
    let store = store_of(files(&[
        (
            "Assets/data/main.hor",
            "let a = include(\"../common.hor\");\nlet b = include(\"../common.hor\");\nlet total = a.n + b.n;\n",
        ),
        ("Assets/common.hor", "let n = 4;\n"),
    ]));

    let run = run_script(&store, "Assets/data/main.hor", no_host).unwrap();

    assert_eq!(run.global("total").and_then(Value::as_f64), Some(8.0));
    assert_eq!(run.includes, ["Assets/common.hor"]);
}

#[test]
fn an_include_that_is_missing_fails_the_script() {
    let store = store_of(files(&[(
        "Assets/data/main.hor",
        "include(\"nope.hor\");\n",
    )]));

    let error = run_script(&store, "Assets/data/main.hor", no_host).unwrap_err();

    match error {
        ContentError::InvalidData(message) => {
            assert!(message.starts_with("Assets/data/main.hor: "), "{message}");
            assert!(message.contains("nope.hor"), "{message}");
        }
        other => panic!("expected InvalidData, got {other:?}"),
    }
}

#[test]
fn a_script_that_is_missing_is_not_found_and_one_that_is_arriving_is_pending() {
    let primed = PrimedSource::new();
    let store = store_of(primed.clone());

    assert_eq!(
        run_script(&store, "scripts/main.hor", no_host).unwrap_err(),
        ContentError::not_found("scripts/main.hor")
    );

    primed.mark_pending("scripts/main.hor").unwrap();
    let pending = run_script(&store, "scripts/main.hor", no_host).unwrap_err();
    assert_eq!(pending, ContentError::pending("scripts/main.hor"));
    assert!(pending.is_pending());

    primed.mark_failed("scripts/other.hor", "404");
    assert_eq!(
        run_script(&store, "scripts/other.hor", no_host).unwrap_err(),
        ContentError::io("scripts/other.hor", "404")
    );

    primed
        .prime("scripts/main.hor", "let ready = true;")
        .unwrap();
    let run = run_script(&store, "scripts/main.hor", no_host).unwrap();
    assert_eq!(run.global("ready").and_then(Value::as_bool), Some(true));
}

#[test]
fn an_include_that_is_arriving_makes_the_script_pending_so_it_can_be_run_again() {
    let primed = PrimedSource::new();
    primed
        .prime(
            "scripts/main.hor",
            "let part = include(\"parts/late.hor\");\nlet got = part.value;\n",
        )
        .unwrap();
    primed.mark_pending("scripts/parts/late.hor").unwrap();
    let store = store_of(primed.clone());

    // Pending, and naming the include, not the script and not an error of the script's own.
    let error = run_script(&store, "scripts/main.hor", no_host).unwrap_err();
    assert_eq!(error, ContentError::pending("scripts/parts/late.hor"));

    // When the include has arrived the same call works, and lists both files.
    primed
        .prime("scripts/parts/late.hor", "let value = 7;")
        .unwrap();
    let run = run_script(&store, "scripts/main.hor", no_host).unwrap();
    assert_eq!(run.global("got").and_then(Value::as_f64), Some(7.0));
    assert_eq!(
        run.dependencies().collect::<Vec<_>>(),
        ["scripts/main.hor", "scripts/parts/late.hor"]
    );
}

#[test]
fn an_include_that_failed_to_arrive_is_an_error_of_the_script_with_the_reason() {
    let primed = PrimedSource::new();
    primed
        .prime("scripts/main.hor", "include(\"parts/bad.hor\");\n")
        .unwrap();
    primed.mark_failed("scripts/parts/bad.hor", "404 from the server");
    let store = store_of(primed);

    let error = run_script(&store, "scripts/main.hor", no_host).unwrap_err();

    match error {
        ContentError::InvalidData(message) => {
            assert!(message.starts_with("scripts/main.hor: "), "{message}");
            assert!(message.contains("404 from the server"), "{message}");
        }
        other => panic!("expected InvalidData, got {other:?}"),
    }
}

#[test]
fn includes_that_go_round_in_a_circle_fail_instead_of_running_for_ever() {
    let store = store_of(files(&[
        ("a/one.hor", "include(\"two.hor\");\n"),
        ("a/two.hor", "include(\"one.hor\");\n"),
    ]));

    let error = run_script(&store, "a/one.hor", no_host).unwrap_err();

    assert!(
        matches!(&error, ContentError::InvalidData(message) if message.contains("round and round")),
        "{error:?}"
    );
}

#[test]
fn a_loose_script_replaces_the_packed_one_and_its_includes_come_from_the_same_overlay() {
    let loose = files(&[("Assets/data/parts/shared.hor", "let value = 100;\n")]);
    let packed = script_package();
    let overlay = OverlaySource::new(vec![Box::new(loose), Box::new(packed)]).unwrap();
    let store = store_of(overlay);

    let run = run_script(&store, "Assets/data/main.hor", no_host).unwrap();

    // shared.hor is the loose one, which includes nothing, and main.hor is the packed one.
    assert_eq!(run.global("answer").and_then(Value::as_f64), Some(100.0));
    assert_eq!(run.includes, ["Assets/data/parts/shared.hor"]);
}

// ---------------------------------------------------------------------------------------------
// Localisation (ContentDecodeTests.LanguagesAreListedAndReadOutOfThePackage)
// ---------------------------------------------------------------------------------------------

fn language_package() -> MemorySource {
    files(&[
        (
            "Assets/lang/en-gb.hor",
            "let strings = { menu: { quit: \"Quit\" } };\n",
        ),
        (
            "Assets/lang/fr-fr.hor",
            "let strings = { menu: { quit: \"Quitter\" } };\n",
        ),
        ("Assets/lang/README", "not a language"),
    ])
}

#[test]
fn languages_are_listed_and_read_out_of_the_package() {
    let source = language_package();

    assert_eq!(
        Localization::available(&source, "Assets/lang"),
        ["en-gb", "fr-fr"]
    );

    let mut texts = Localization::new();
    assert_eq!(texts.count(), 0);
    texts
        .load_from_source(&source, "Assets/lang", "en-gb")
        .unwrap();
    assert_eq!(texts.get("menu.quit"), "Quit");
    assert_eq!((texts.language(), texts.folder()), ("en-gb", "Assets/lang"));

    texts
        .load_from_source(&source, "Assets/lang", "fr-fr")
        .unwrap();
    assert_eq!(texts.get("menu.quit"), "Quitter");
    assert_eq!(texts.language(), "fr-fr");
    assert_eq!(
        texts.keys().collect::<Vec<_>>(),
        ["menu.quit"],
        "a language replaces the last"
    );
    assert!(texts.has("menu.quit") && !texts.has("menu"));
    assert_eq!(
        texts.get("menu.missing"),
        "menu.missing",
        "a missing key is its own text"
    );
}

#[test]
fn a_language_that_is_not_there_or_does_not_read_leaves_the_loaded_one_alone() {
    let source = files(&[
        (
            "Assets/lang/en-gb.hor",
            "let strings = { menu: { quit: \"Quit\" } };\n",
        ),
        (
            "Assets/lang/broken.hor",
            "let strings = { menu: { quit: 4 } };\n",
        ),
        ("Assets/lang/empty.hor", "let other = 1;\n"),
    ]);
    let mut texts = Localization::new();
    texts
        .load_from_source(&source, "Assets/lang", "en-gb")
        .unwrap();

    assert_eq!(
        texts.load_from_source(&source, "Assets/lang", "de-de"),
        Err("There is no de-de in Assets/lang, there is no Assets/lang/de-de.hor.".to_owned())
    );
    assert_eq!(
        texts.load_from_source(&source, "Assets/lang", "broken"),
        Err("Assets/lang/broken.hor has menu.quit as something that isn't a text, a list of lines of one, or an object of them.".to_owned())
    );
    assert_eq!(
        texts.load_from_source(&source, "Assets/lang", "empty"),
        Err("Assets/lang/empty.hor has to declare an object called strings.".to_owned())
    );

    assert_eq!(
        (texts.language(), texts.get("menu.quit").as_str()),
        ("en-gb", "Quit")
    );
}

#[test]
fn a_language_file_that_is_not_a_script_or_has_a_bad_line_says_so() {
    let source = files(&[
        ("l/syntax.hor", "let strings = {;\n"),
        ("l/lines.hor", "let strings = { help: [\"one\", 2] };\n"),
        (
            "l/ok.hor",
            "let strings = { help: [\"one\", \"two\"], title: \"T\" };\n",
        ),
    ]);

    let syntax = Localization::read_file(&source, "l/syntax.hor").unwrap_err();
    assert!(syntax.starts_with("l/syntax.hor didn't run, "), "{syntax}");
    assert_eq!(
        Localization::read_file(&source, "l/lines.hor"),
        Err("l/lines.hor has a line of help that isn't a text.".to_owned())
    );
    assert_eq!(
        Localization::read_file(&source, "l/ok.hor").unwrap(),
        BTreeMap::from([
            ("help".to_owned(), "one\ntwo".to_owned()),
            ("title".to_owned(), "T".to_owned())
        ])
    );
    assert!(Localization::read_file(&source, "l/none.hor").is_err());
}

#[test]
fn a_language_file_cannot_call_back_into_the_host() {
    let source = files(&[("l/host.hor", "let strings = { a: spawn_everything() };\n")]);

    let error = Localization::read_file(&source, "l/host.hor").unwrap_err();

    assert!(error.starts_with("l/host.hor didn't run, "), "{error}");
    assert!(error.contains("spawn_everything"), "{error}");
}

#[test]
fn languages_are_read_through_an_overlay_where_a_loose_file_wins_and_is_listed_once() {
    let loose = files(&[
        (
            "Assets/lang/fr-fr.hor",
            "let strings = { menu: { quit: \"Quitter (loose)\" } };\n",
        ),
        (
            "Assets/lang/de-de.hor",
            "let strings = { menu: { quit: \"Beenden\" } };\n",
        ),
    ]);
    let overlay = OverlaySource::new(vec![Box::new(loose), Box::new(language_package())]).unwrap();

    assert_eq!(
        Localization::available(&overlay, "Assets/lang"),
        ["de-de", "en-gb", "fr-fr"]
    );

    let mut texts = Localization::new();
    texts
        .load_from_source(&overlay, "Assets/lang", "fr-fr")
        .unwrap();
    assert_eq!(texts.get("menu.quit"), "Quitter (loose)");
    texts
        .load_from_source(&overlay, "Assets/lang", "en-gb")
        .unwrap();
    assert_eq!(
        texts.get("menu.quit"),
        "Quit",
        "a language only the package has"
    );
    texts
        .load_from_source(&overlay, "Assets/lang", "de-de")
        .unwrap();
    assert_eq!(
        texts.get("menu.quit"),
        "Beenden",
        "and one only the loose files have"
    );
}

#[test]
fn languages_are_listed_by_their_files_stem_in_a_folder_that_may_not_exist() {
    let source = files(&[
        ("lang/en-gb.hor", "let strings = {};\n"),
        ("lang/zh.hans.hor", "let strings = {};\n"),
        ("lang/notes.txt", "x"),
        ("lang/nested/fr.hor", "let strings = {};\n"),
        ("lang/Upper.HOR", "let strings = {};\n"),
    ]);

    assert_eq!(
        Localization::available(&source, "lang"),
        ["en-gb", "zh.hans"]
    );
    assert!(Localization::available(&source, "missing").is_empty());
    assert!(
        Localization::available(&source, "lang/en-gb.hor").is_empty(),
        "a file is no folder"
    );
}

#[test]
fn the_localisation_folder_is_found_next_to_a_layout_or_some_folders_above_it() {
    let source = files(&[
        ("Assets/ui/localisation/en-gb.hor", "let strings = {};\n"),
        ("Assets/ui/layouts/x/deep.hor", ""),
        ("Assets/other/file.hor", ""),
    ]);
    let overlay = OverlaySource::new(vec![
        Box::new(files(&[("Assets/ui/layouts/menu.hor", "")])),
        Box::new(source),
    ])
    .unwrap();

    // Each level up is looked in, and so are the folders beside it.
    assert_eq!(
        Localization::find_near(&overlay, "Assets/ui/layouts/menu.hor", 4).as_deref(),
        Some("Assets/ui/localisation")
    );
    assert_eq!(
        Localization::find_near(&overlay, "Assets/ui/layouts/x/deep.hor", 1),
        None
    );
    assert_eq!(
        Localization::find_near(&overlay, "Assets/ui/layouts/x/deep.hor", 2).as_deref(),
        Some("Assets/ui/localisation")
    );
    assert_eq!(
        Localization::find_near(&overlay, "Assets/other/file.hor", 0),
        None
    );
    assert_eq!(
        Localization::find_near(&overlay, r"Assets\ui\layouts\menu.hor", 4).as_deref(),
        Some("Assets/ui/localisation"),
        "the path is resolved first"
    );
}

// ---------------------------------------------------------------------------------------------
// Localisation through a source: includes, pending files, subscriptions, other languages
// (Localisation.Read, Load, Changed, Languages, In)
// ---------------------------------------------------------------------------------------------

/// Counts the files that were opened, by path, over a package.
struct CountingSource {
    inner: MemorySource,
    opened: Arc<Mutex<Vec<String>>>,
}

impl CountingSource {
    fn new(inner: MemorySource) -> (Self, Arc<Mutex<Vec<String>>>) {
        let opened = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                inner,
                opened: opened.clone(),
            },
            opened,
        )
    }
}

impl ContentSource for CountingSource {
    fn open_read(&self, path: &str) -> io::Result<Box<dyn Read + Send>> {
        self.opened.lock().unwrap().push(path.to_owned());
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
}

fn opens(opened: &Mutex<Vec<String>>, path: &str) -> usize {
    opened.lock().unwrap().iter().filter(|p| *p == path).count()
}

#[test]
fn a_language_file_includes_files_the_way_c_sharp_reads_them() {
    // `Localisation.Read` evaluates the text with no file, so an include is a path from the root of the
    // content, and the includes of an included file are next to that file.
    let source = files(&[
        (
            "Assets/lang/en-gb.hor",
            "let shared = include(\"Assets/lang/shared/common.hor\");\nlet strings = { menu: { quit: shared.quit }, help: shared.help };\n",
        ),
        (
            "Assets/lang/shared/common.hor",
            "let part = include(\"parts/help.hor\");\nlet quit = \"Quit\";\nlet help = part.lines;\n",
        ),
        (
            "Assets/lang/shared/parts/help.hor",
            "let lines = [\"one\", \"two\"];\n",
        ),
        (
            "Assets/lang/beside.hor",
            "let shared = include(\"shared/common.hor\");\nlet strings = { a: shared.quit };\n",
        ),
    ]);
    let mut texts = Localization::new();

    texts
        .load_from_source(&source, "Assets/lang", "en-gb")
        .unwrap();
    assert_eq!(texts.get("menu.quit"), "Quit");
    assert_eq!(texts.get("help"), "one\ntwo");

    // Next to the language file is not where the first include looks, so this fails, and says which file.
    let error = texts.load(&source, "Assets/lang", "beside").unwrap_err();
    match error {
        ContentError::InvalidData(message) => {
            assert!(
                message.starts_with("Assets/lang/beside.hor didn't run, "),
                "{message}"
            );
            assert!(message.contains("shared/common.hor"), "{message}");
        }
        other => panic!("expected InvalidData, got {other:?}"),
    }
    assert_eq!(
        texts.language(),
        "en-gb",
        "the language that was loaded stays"
    );
    assert_eq!(texts.get("menu.quit"), "Quit");
}

#[test]
fn a_language_that_is_pending_or_has_a_pending_include_leaves_the_loaded_one_and_loads_later() {
    let primed = PrimedSource::new();
    primed
        .prime("lang/en-gb.hor", "let strings = { quit: \"Quit\" };")
        .unwrap();
    let mut texts = Localization::new();
    texts.load(&primed, "lang", "en-gb").unwrap();

    // The file is on its way.
    primed.mark_pending("lang/fr-fr.hor").unwrap();
    assert_eq!(
        texts.load(&primed, "lang", "fr-fr"),
        Err(ContentError::pending("lang/fr-fr.hor"))
    );
    assert_eq!(
        texts.load_from_source(&primed, "lang", "fr-fr"),
        Err("Content 'lang/fr-fr.hor' is still loading.".to_owned())
    );

    // The file is here and a file it includes is on its way: pending, naming the include.
    primed
        .prime(
            "lang/fr-fr.hor",
            "let common = include(\"lang/common.hor\");\nlet strings = { quit: common.quit };",
        )
        .unwrap();
    primed.mark_pending("lang/common.hor").unwrap();
    assert_eq!(
        texts.load(&primed, "lang", "fr-fr"),
        Err(ContentError::pending("lang/common.hor"))
    );
    assert_eq!(
        (texts.language(), texts.get("quit").as_str()),
        ("en-gb", "Quit")
    );

    // It failed to arrive: an error of the language with the reason, not pending.
    primed.mark_failed("lang/common.hor", "404 from the server");
    match texts.load(&primed, "lang", "fr-fr").unwrap_err() {
        ContentError::InvalidData(message) => {
            assert!(
                message.starts_with("lang/fr-fr.hor didn't run, "),
                "{message}"
            );
            assert!(message.contains("404 from the server"), "{message}");
        }
        other => panic!("expected InvalidData, got {other:?}"),
    }
    assert_eq!(texts.language(), "en-gb");

    // Once it arrived the same call loads.
    primed
        .prime("lang/common.hor", "let quit = \"Quitter\";")
        .unwrap();
    texts.load(&primed, "lang", "fr-fr").unwrap();
    assert_eq!(
        (texts.language(), texts.get("quit").as_str()),
        ("fr-fr", "Quitter")
    );

    // A language that failed to arrive says why, and one that is not there is not found.
    primed.mark_failed("lang/de-de.hor", "500");
    assert_eq!(
        texts.load(&primed, "lang", "de-de"),
        Err(ContentError::io("lang/de-de.hor", "500"))
    );
    assert_eq!(
        texts.load(&primed, "lang", "xx"),
        Err(ContentError::not_found("lang/xx.hor"))
    );
}

#[test]
fn reading_a_file_of_texts_keeps_the_kind_of_failure() {
    let primed = PrimedSource::new();
    primed
        .prime(
            "help.hor",
            "let part = include(\"part.hor\");\nlet strings = { a: part.a };",
        )
        .unwrap();
    primed.mark_pending("part.hor").unwrap();

    assert_eq!(
        Localization::read_file_checked(&primed, "help.hor"),
        Err(ContentError::pending("part.hor"))
    );
    assert!(
        Localization::read_file(&primed, "help.hor")
            .unwrap_err()
            .contains("still loading")
    );
    assert_eq!(
        Localization::read_file_checked(&primed, "none.hor"),
        Err(ContentError::not_found("none.hor"))
    );

    primed.prime("part.hor", "let a = \"A\";").unwrap();
    assert_eq!(
        Localization::read_file(&primed, "help.hor").unwrap(),
        BTreeMap::from([("a".to_owned(), "A".to_owned())])
    );
}

#[test]
fn listeners_hear_a_language_load_and_only_a_load_that_worked() {
    let source = language_package();
    let mut texts = Localization::new();
    let heard = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let first = {
        let heard = heard.clone();
        texts.on_changed(Arc::new(move || heard.lock().unwrap().push("first")))
    };
    let second = {
        let heard = heard.clone();
        texts.on_changed(Arc::new(move || heard.lock().unwrap().push("second")))
    };
    assert_ne!(first, second);

    texts
        .load_from_source(&source, "Assets/lang", "en-gb")
        .unwrap();
    assert_eq!(
        *heard.lock().unwrap(),
        ["first", "second"],
        "in the order they were added"
    );

    // Not there, or no language: nothing changed, so nothing is said.
    assert!(
        texts
            .load_from_source(&source, "Assets/lang", "de-de")
            .is_err()
    );
    assert!(
        texts
            .load_from_source(&source, "Assets/lang", "README")
            .is_err()
    );
    assert_eq!(heard.lock().unwrap().len(), 2);

    assert!(texts.off_changed(first));
    assert!(!texts.off_changed(first));
    texts
        .load_from_source(&source, "Assets/lang", "fr-fr")
        .unwrap();
    assert_eq!(*heard.lock().unwrap(), ["first", "second", "second"]);
}

#[test]
fn a_listener_goes_with_the_texts_it_was_added_to() {
    let source = language_package();
    let witness = Arc::new(());
    let counted = Arc::new(Mutex::new(0usize));

    let mut texts = Localization::new();
    {
        let held = witness.clone();
        let counted = counted.clone();
        texts.on_changed(Arc::new(move || {
            let _keeps = &held;
            *counted.lock().unwrap() += 1;
        }));
    }
    assert_eq!(Arc::strong_count(&witness), 2);

    // A copy of the texts has no subscriptions of its own: loading it says nothing to the original's.
    let mut copy = texts.clone();
    copy.load_from_source(&source, "Assets/lang", "fr-fr")
        .unwrap();
    assert_eq!(*counted.lock().unwrap(), 0);
    assert_eq!(Arc::strong_count(&witness), 2);

    texts
        .load_from_source(&source, "Assets/lang", "en-gb")
        .unwrap();
    assert_eq!(*counted.lock().unwrap(), 1);
    assert_eq!(texts.get("menu.quit"), "Quit");
    assert_eq!(copy.get("menu.quit"), "Quitter");

    // Dropping the texts drops what the listener held.
    drop(texts);
    assert_eq!(Arc::strong_count(&witness), 1);
    drop(copy);
}

#[test]
fn the_languages_of_the_folder_that_was_loaded_are_listed() {
    let source = language_package();
    let mut texts = Localization::new();

    assert!(
        texts.languages(&source).is_empty(),
        "none loaded, no folder"
    );

    texts
        .load_from_source(&source, "Assets/lang", "en-gb")
        .unwrap();
    assert_eq!(texts.languages(&source), ["en-gb", "fr-fr"]);

    // It follows the source it is asked of, a language of the loose files among them.
    let loose = files(&[("Assets/lang/de-de.hor", "let strings = {};")]);
    let overlay = OverlaySource::new(vec![Box::new(loose), Box::new(language_package())]).unwrap();
    assert_eq!(texts.languages(&overlay), ["de-de", "en-gb", "fr-fr"]);
    assert!(
        texts.languages(&files(&[("other/x.hor", "")])).is_empty(),
        "the folder is not there"
    );
}

#[test]
fn what_a_key_says_in_another_language_is_read_once_without_loading_it() {
    let (counting, opened) = CountingSource::new(files(&[
        (
            "Assets/lang/en-gb.hor",
            "let strings = { menu: { quit: \"Quit\" }, only_en: \"E\" };",
        ),
        (
            "Assets/lang/fr-fr.hor",
            "let strings = { menu: { quit: \"Quitter\" } };",
        ),
        (
            "Assets/lang/bad.hor",
            "let strings = { menu: { quit: 1 } };",
        ),
    ]));
    let store = ContentStore::new(Arc::new(counting));
    let mut texts = Localization::new();
    texts
        .load(&*store.source(), "Assets/lang", "en-gb")
        .unwrap();
    assert_eq!(opens(&opened, "Assets/lang/en-gb.hor"), 1);

    // The loaded language answers from what it has.
    assert_eq!(
        texts.in_language(&store, "en-gb", "menu.quit").as_deref(),
        Some("Quit")
    );
    assert_eq!(texts.in_language(&store, "en-gb", "fr_only"), None);

    // Another one is read the first time and remembered.
    assert_eq!(
        texts.in_language(&store, "fr-fr", "menu.quit").as_deref(),
        Some("Quitter")
    );
    assert_eq!(
        texts.in_language(&store, "fr-fr", "menu.quit").as_deref(),
        Some("Quitter")
    );
    assert_eq!(
        texts.in_language(&store, "fr-fr", "only_en"),
        None,
        "it has no such key"
    );
    assert_eq!(opens(&opened, "Assets/lang/fr-fr.hor"), 1);
    assert_eq!(texts.get("menu.quit"), "Quit", "and it was not loaded");
    assert_eq!(texts.language(), "en-gb");

    // One that does not read is remembered as no use, one that is not there is looked for each time.
    assert_eq!(texts.in_language(&store, "bad", "menu.quit"), None);
    assert_eq!(texts.in_language(&store, "bad", "menu.quit"), None);
    assert_eq!(opens(&opened, "Assets/lang/bad.hor"), 1);
    assert_eq!(texts.in_language(&store, "xx", "menu.quit"), None);
    assert_eq!(opens(&opened, "Assets/lang/xx.hor"), 0);

    // A load starts them over.
    texts
        .load(&*store.source(), "Assets/lang", "en-gb")
        .unwrap();
    assert_eq!(
        texts.in_language(&store, "fr-fr", "menu.quit").as_deref(),
        Some("Quitter")
    );
    assert_eq!(opens(&opened, "Assets/lang/fr-fr.hor"), 2);

    // And so does a source that is installed after: its file is another file.
    store.install(Arc::new(files(&[(
        "Assets/lang/fr-fr.hor",
        "let strings = { menu: { quit: \"Quitter!\" } };",
    )])));
    assert_eq!(
        texts.in_language(&store, "fr-fr", "menu.quit").as_deref(),
        Some("Quitter!")
    );
}

#[test]
fn a_language_that_is_still_being_fetched_is_asked_for_again_until_it_arrives() {
    let primed = PrimedSource::new();
    primed
        .prime("lang/en-gb.hor", "let strings = { quit: \"Quit\" };")
        .unwrap();
    primed.mark_pending("lang/fr-fr.hor").unwrap();
    let store = store_of(primed.clone());
    let mut texts = Localization::new();
    texts.load(&primed, "lang", "en-gb").unwrap();

    assert_eq!(texts.in_language(&store, "fr-fr", "quit"), None);

    // It arrives, with an include that is not here yet: still no answer, and still not remembered.
    primed
        .prime(
            "lang/fr-fr.hor",
            "let c = include(\"lang/c.hor\");\nlet strings = { quit: c.quit };",
        )
        .unwrap();
    primed.mark_pending("lang/c.hor").unwrap();
    assert_eq!(texts.in_language(&store, "fr-fr", "quit"), None);

    primed
        .prime("lang/c.hor", "let quit = \"Quitter\";")
        .unwrap();
    assert_eq!(
        texts.in_language(&store, "fr-fr", "quit").as_deref(),
        Some("Quitter")
    );
}

// ---------------------------------------------------------------------------------------------
// Include resolvers over a source
// ---------------------------------------------------------------------------------------------

#[test]
fn includes_over_a_source_say_what_they_read_and_what_is_still_arriving() {
    let primed = PrimedSource::new();
    primed.prime("lib/a.hor", "let a = 1;").unwrap();
    primed.mark_pending("lib/late.hor").unwrap();

    let mut next_to = SourceIncludeResolver::new(&primed, "lib/main.hor");
    assert_eq!(next_to.resolve("a.hor").unwrap(), "let a = 1;");
    assert_eq!(next_to.resolve("./a.hor").unwrap(), "let a = 1;");
    assert_eq!(
        next_to.includes().to_vec(),
        ["lib/a.hor"],
        "read twice, listed once"
    );

    let late = next_to.resolve("late.hor").unwrap_err();
    assert_eq!(
        late,
        "include 'late.hor': Content 'lib/late.hor' is still loading."
    );
    assert_eq!(
        next_to.take_blocked(),
        Some(ContentError::pending("lib/late.hor"))
    );
    assert_eq!(next_to.take_blocked(), None, "said once");

    // Not pending: missing and no path are errors of the script, nothing to wait for.
    assert!(
        next_to
            .resolve("nope.hor")
            .unwrap_err()
            .contains("nope.hor")
    );
    assert_eq!(
        next_to.resolve("../../outside.hor").unwrap_err(),
        "include '../../outside.hor': A package path cannot leave its root."
    );
    assert_eq!(next_to.take_blocked(), None);
    assert_eq!(next_to.into_includes(), ["lib/a.hor"]);

    // Read from a folder, or the root as written.
    let mut from_root = SourceIncludeResolver::in_folder(&primed, "");
    assert_eq!(from_root.resolve("lib/a.hor").unwrap(), "let a = 1;");
    assert!(from_root.resolve("a.hor").is_err());
    let mut from_lib = SourceIncludeResolver::in_folder(&primed, "lib");
    assert_eq!(from_lib.resolve("a.hor").unwrap(), "let a = 1;");
}

// ---------------------------------------------------------------------------------------------
// Overlay: write times of folders, paths that are no paths
// ---------------------------------------------------------------------------------------------

fn at(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

#[test]
fn an_overlay_gives_the_write_time_of_the_source_that_owns_the_path() {
    let first = StampedSource::new(files(&[("a/one.hor", "1")]));
    let second = StampedSource::new(files(&[("b/two.hor", "2"), ("a/two.hor", "2")]));
    first.stamp("a", Some(1));
    first.stamp("a/one.hor", Some(2));
    second.stamp("a", Some(6));
    second.stamp("b", Some(7));
    second.stamp("b/two.hor", Some(8));
    second.stamp("a/two.hor", Some(9));
    let overlay = OverlaySource::new(vec![Box::new(first), Box::new(second)]).unwrap();

    // A file has the time of the source that holds it.
    assert_eq!(overlay.last_write_time_utc("a/one.hor"), Some(at(2)));
    assert_eq!(overlay.last_write_time_utc("a/two.hor"), Some(at(9)));
    assert_eq!(overlay.last_write_time_utc("b/two.hor"), Some(at(8)));
    // A folder only a later source has is that source's, and one that both have is the first's, as
    // `OverlayContent.GetLastWriteTimeUtc` asks `Owner`.
    assert_eq!(overlay.last_write_time_utc("b"), Some(at(7)));
    assert_eq!(overlay.last_write_time_utc("a"), Some(at(1)));
    // Nothing has it: the first source says (it has nothing either).
    assert_eq!(overlay.last_write_time_utc("nope"), None);
}

#[test]
fn an_overlay_asked_about_a_path_that_is_no_path_answers_like_for_a_missing_one() {
    let overlay = OverlaySource::new(vec![
        Box::new(package()),
        Box::new(files(&[("x.hor", "x")])),
    ])
    .unwrap();

    for invalid in ["../x.hor", "Assets/../../x.hor"] {
        assert!(!overlay.exists(invalid), "{invalid}");
        assert!(!overlay.dir_exists(invalid), "{invalid}");
        assert!(
            overlay.enumerate_files(invalid, "*", true).is_empty(),
            "{invalid}"
        );
        assert!(overlay.enumerate_dirs(invalid).is_empty(), "{invalid}");
        assert_eq!(overlay.load_state(invalid), LoadState::Missing, "{invalid}");
        assert_eq!(overlay.last_write_time_utc(invalid), None, "{invalid}");
        assert_eq!(
            overlay.resolve_path(invalid),
            invalid,
            "handed back as written"
        );
        let error = open_error(&overlay, invalid);
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{invalid}");
        assert!(
            matches!(content_error(&error), ContentError::InvalidPath { .. }),
            "{invalid}"
        );
    }
    // A valid path in the second source is still found past the first, which has no such file.
    assert_eq!(text_of(&overlay, "x.hor"), "x");
    assert_eq!(overlay.resolve_path("x.hor"), "x.hor");
}

// ---------------------------------------------------------------------------------------------
// Primed sources: a path that is no package path
// ---------------------------------------------------------------------------------------------

#[test]
fn a_primed_source_treats_a_path_that_is_no_package_path_the_same_way_everywhere() {
    let primed = PrimedSource::new();
    let store = store_of(primed.clone());
    primed.prime("data/a.hor", "a").unwrap();
    primed.mark_pending("data/late.hor").unwrap();

    let rooted_reason = "A package path must be relative.";
    let leaving_reason = "A package path cannot leave its root.";
    for (path, reason) in [
        ("/data/a.hor", rooted_reason),
        (r"\data\late.hor", rooted_reason),
        ("C:/data/late.hor", rooted_reason),
        ("../data/a.hor", leaving_reason),
        ("data/../../late.hor", leaving_reason),
    ] {
        // Nothing is readable, listed or known under it, whatever its twin inside the package is.
        let error = open_error(&primed, path);
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{path}");
        assert_eq!(
            content_error(&error),
            ContentError::invalid_path(path, reason),
            "{path}"
        );
        assert!(!primed.exists(path) && !primed.dir_exists(path), "{path}");
        assert!(primed.enumerate_files(path, "*", true).is_empty(), "{path}");
        assert_eq!(primed.load_state(path), LoadState::Missing, "{path}");
        assert!(!store.load_state(path).is_loaded(), "{path}");
        // The error is told as it is, not swapped for pending or a failure.
        let invalid = ContentError::invalid_path(path, reason);
        assert_eq!(
            store.explain_missing(path, invalid.clone()),
            invalid,
            "{path}"
        );

        // Nothing is noted under it either, so nothing of the package changes.
        primed.mark_failed(path, "should be ignored");
        assert!(!primed.forget(path), "{path}");
        assert!(primed.mark_pending(path).is_err(), "{path}");
    }

    assert!(primed.failures().is_empty());
    assert_eq!(primed.pending(), ["data/late.hor"]);
    assert_eq!(
        text_of(&primed, "data/a.hor"),
        "a",
        "the file the paths looked like was not forgotten"
    );
    assert_eq!(primed.load_state("data/late.hor"), LoadState::Pending);
    assert_eq!(
        horizon_content::source::explain_missing(
            &primed,
            "data/late.hor",
            ContentError::not_found("data/late.hor")
        ),
        ContentError::pending("data/late.hor")
    );
}
