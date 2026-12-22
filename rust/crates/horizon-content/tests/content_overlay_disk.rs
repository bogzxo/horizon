//! `ContentSourceTests.LooseFilesWinOverPackedOnesAndTheRestComeFromThePackage` and
//! `AnOverlayListsAFileThatIsLooseAndPackedOnce`, with real files of their own: every test makes a folder under the
//! temp dir with the loose files of the C# test (`Assets/data/moves.hor` and `extra.hor`), puts a package of the C#
//! test's five files over it with the folder as its disk root, and takes the files away one by one when it is done.
//! Nothing here reads this crate's own files or depends on the checkout (the same-named tests of
//! `content_contracts.rs` do, and stay as they are).

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use horizon_content::paths::is_rooted;
use horizon_content::{
    ContentSource, ContentStore, DiskSource, MemorySource, OverlaySource, ReadAll,
};

/// A folder of loose files, unique to one test.
struct Folder {
    root: PathBuf,
    files: Vec<PathBuf>,
}

impl Folder {
    fn new(test: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "horizon-overlay-disk-{}-{test}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Self {
            root,
            files: Vec::new(),
        }
    }

    fn loose(mut self, path: &str, text: &str) -> Self {
        let file = path
            .split('/')
            .fold(self.root.clone(), |dir, part| dir.join(part));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
        self.files.push(file);
        self
    }

    fn at(&self, path: &str) -> PathBuf {
        path.split('/')
            .fold(self.root.clone(), |dir, part| dir.join(part))
    }

    fn disk(&self) -> DiskSource {
        DiskSource::with_root(&self.root)
    }

    /// The `Package` of the C# tests, answering for this folder's absolute paths.
    fn package(&self) -> MemorySource {
        MemorySource::from_entries([
            ("Assets/data/moves.hor", "packed moves"),
            ("Assets/data/rules.hor", "packed rules"),
            ("Assets/data/deep/inner.hor", "inner"),
            ("Assets/readme", "no extension"),
            ("shaders/a.slang", "a"),
        ])
        .unwrap()
        .with_disk_root(self.root.to_string_lossy())
    }

    /// Loose files over the package, as `new OverlayContent(new DiskContent(folder), Package(folder))`.
    fn overlay(&self) -> OverlaySource {
        OverlaySource::new(vec![Box::new(self.disk()), Box::new(self.package())]).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let mut folders = Vec::new();
        for file in &self.files {
            let _ = std::fs::remove_file(file);
            folders.extend(file.ancestors().skip(1).map(Path::to_path_buf));
        }
        folders.retain(|folder| folder.starts_with(&self.root));
        folders.sort_by_key(|folder| std::cmp::Reverse(folder.components().count()));
        folders.dedup();
        for folder in folders {
            let _ = std::fs::remove_dir(folder);
        }
        let _ = std::fs::remove_dir(&self.root);
    }
}

fn names(paths: Vec<String>) -> Vec<String> {
    let mut names: Vec<String> = paths.iter().map(|path| path.replace('\\', "/")).collect();
    names.sort();
    names
}

fn the_c_sharp_folder(test: &str) -> Folder {
    Folder::new(test)
        .loose("Assets/data/moves.hor", "loose moves")
        .loose("Assets/data/extra.hor", "loose extra")
}

#[test]
fn a_loose_file_wins_a_packed_one_is_read_from_the_package_and_a_loose_only_one_reads() {
    let folder = the_c_sharp_folder("wins");
    let overlay = folder.overlay();

    // in both: the loose one; only packed: the package's; only loose: the disk's
    assert_eq!(
        overlay.read_text("Assets/data/moves.hor").unwrap(),
        "loose moves"
    );
    assert_eq!(
        overlay.read_text("Assets/data/rules.hor").unwrap(),
        "packed rules"
    );
    assert_eq!(
        overlay.read_text("Assets/data/extra.hor").unwrap(),
        "loose extra"
    );
    // a package file under a folder the disk has none of
    assert_eq!(
        overlay.read_text("Assets/data/deep/inner.hor").unwrap(),
        "inner"
    );
    assert!(overlay.exists("shaders/a.slang"));
    assert!(!overlay.exists("Assets/data/nope.hor"));
    assert!(!overlay.exists("Assets/data"), "a folder is no file");
    assert!(overlay.dir_exists("Assets/data") && overlay.dir_exists("shaders"));
    assert_eq!(
        overlay
            .open_read("Assets/data/nope.hor")
            .err()
            .map(|e| e.kind()),
        Some(ErrorKind::NotFound)
    );

    // the loose files are on the disk and the packed-only ones are not
    assert!(folder.at("Assets/data/moves.hor").is_file());
    assert!(!folder.at("Assets/data/rules.hor").exists());
    assert!(!folder.at("shaders/a.slang").exists());
}

#[test]
fn a_loose_file_resolves_to_the_disk_and_a_packed_one_to_the_package_so_they_never_share_a_cache_key()
 {
    let folder = the_c_sharp_folder("resolves");
    let overlay = folder.overlay();

    // the loose file: its place on the disk
    let moves = overlay.resolve_path("Assets/data/moves.hor");
    assert!(is_rooted(&moves), "{moves}");
    assert_eq!(Path::new(&moves), folder.at("Assets/data/moves.hor"));
    let extra = overlay.resolve_path("Assets/data/extra.hor");
    assert_eq!(Path::new(&extra), folder.at("Assets/data/extra.hor"));
    // the packed one: the package's own path
    assert_eq!(
        overlay.resolve_path("Assets/data/rules.hor"),
        "Assets/data/rules.hor"
    );
    assert_eq!(overlay.resolve_path("shaders/a.slang"), "shaders/a.slang");
    // however the packed path is written
    assert_eq!(
        overlay.resolve_path("./Assets//data/./deep/../rules.hor"),
        "Assets/data/rules.hor"
    );
    // asked by the place on the disk, the answer is that place, whether the file is loose or only in the package
    let shader = folder.at("shaders/a.slang");
    assert_eq!(
        Path::new(&overlay.resolve_path(&shader.to_string_lossy())),
        shader
    );
    let loose = folder.at("Assets/data/moves.hor");
    assert_eq!(
        Path::new(&overlay.resolve_path(&loose.to_string_lossy())),
        loose
    );

    // so the installed store keys them apart: the loose one by its place, the packed one by its package path
    let store = ContentStore::new(Arc::new(folder.overlay()));
    let loose_key = store.cache_key("Assets/data/moves.hor");
    let packed_key = store.cache_key("Assets/data/rules.hor");
    assert_eq!(loose_key, format!("0|{moves}"));
    assert_eq!(packed_key, "0|Assets/data/rules.hor");
    assert_ne!(loose_key, packed_key);
    // a file written both ways is one key
    assert_eq!(
        store.cache_key(&loose.to_string_lossy()),
        loose_key,
        "the loose file by its place on the disk is the same file"
    );
    // and what each key opens is what the overlay reads
    assert_eq!(
        store.find("Assets/data/moves.hor").read_bytes().unwrap(),
        b"loose moves"
    );
    assert_eq!(
        store.find("Assets/data/rules.hor").read_bytes().unwrap(),
        b"packed rules"
    );
    // only the loose file has a write time
    assert!(
        overlay
            .last_write_time_utc("Assets/data/moves.hor")
            .is_some()
    );
}

#[test]
fn an_overlay_lists_a_file_that_is_loose_and_packed_once_and_the_nested_folders_of_either() {
    let folder = the_c_sharp_folder("lists");
    let overlay = folder.overlay();

    // one name from each source and the one that is in both, once
    assert_eq!(
        names(overlay.enumerate_files("Assets/data", "*.hor", false)),
        [
            "Assets/data/extra.hor",
            "Assets/data/moves.hor",
            "Assets/data/rules.hor"
        ]
    );
    // below the folder, the package's nested file as well
    assert_eq!(
        names(overlay.enumerate_files("Assets", "*.hor", true)),
        [
            "Assets/data/deep/inner.hor",
            "Assets/data/extra.hor",
            "Assets/data/moves.hor",
            "Assets/data/rules.hor"
        ]
    );
    assert_eq!(
        names(overlay.enumerate_files("Assets", "readme", false)),
        ["Assets/readme"]
    );

    // asked by where it is on the disk, both sources answer with paths on the disk and still once each
    let data = folder.at("Assets/data");
    let rooted = overlay.enumerate_files(&data.to_string_lossy(), "*.hor", false);
    assert_eq!(rooted.len(), 3, "{rooted:?}");
    assert!(rooted.iter().all(|path| is_rooted(path)), "{rooted:?}");
    assert!(rooted.iter().all(|path| overlay.exists(path)), "{rooted:?}");

    // the folders: `Assets/data` once, though both sources have it, and `deep`, which only the package has
    assert_eq!(names(overlay.enumerate_dirs("Assets")), ["Assets/data"]);
    assert_eq!(
        names(overlay.enumerate_dirs("Assets/data")),
        ["Assets/data/deep"]
    );
    assert!(overlay.dir_exists("Assets/data/deep"));
    assert_eq!(names(overlay.enumerate_dirs("")), ["Assets", "shaders"]);
}

#[test]
fn a_folder_that_only_the_disk_has_is_listed_and_read_next_to_the_packages() {
    let folder = the_c_sharp_folder("nested")
        .loose("Assets/mods/pack/one.hor", "loose one")
        .loose("Assets/data/deep/inner.hor", "loose inner");
    let overlay = folder.overlay();

    assert_eq!(
        overlay.read_text("Assets/mods/pack/one.hor").unwrap(),
        "loose one"
    );
    assert!(overlay.dir_exists("Assets/mods/pack") && !overlay.exists("Assets/mods/pack"));
    assert_eq!(
        names(overlay.enumerate_dirs("Assets")),
        ["Assets/data", "Assets/mods"]
    );
    assert_eq!(
        names(overlay.enumerate_dirs("Assets/mods")),
        ["Assets/mods/pack"]
    );
    assert_eq!(
        names(overlay.enumerate_files("Assets/mods/pack", "*.hor", false)),
        ["Assets/mods/pack/one.hor"]
    );

    // a loose file in a folder both have wins there too, and the folder is still listed once
    assert_eq!(
        overlay.read_text("Assets/data/deep/inner.hor").unwrap(),
        "loose inner"
    );
    assert_eq!(
        names(overlay.enumerate_dirs("Assets/data")),
        ["Assets/data/deep"]
    );
    assert_eq!(
        names(overlay.enumerate_files("Assets/data/deep", "*", false)),
        ["Assets/data/deep/inner.hor"]
    );
    assert_eq!(
        names(overlay.enumerate_files("Assets", "*.hor", true)),
        [
            "Assets/data/deep/inner.hor",
            "Assets/data/extra.hor",
            "Assets/data/moves.hor",
            "Assets/data/rules.hor",
            "Assets/mods/pack/one.hor"
        ]
    );
}

#[test]
fn a_file_that_is_no_longer_loose_is_read_from_the_package_again() {
    let folder = the_c_sharp_folder("removed");
    let overlay = folder.overlay();
    let store = ContentStore::new(Arc::new(folder.overlay()));
    assert_eq!(
        overlay.read_text("Assets/data/moves.hor").unwrap(),
        "loose moves"
    );
    let loose_key = store.cache_key("Assets/data/moves.hor");

    std::fs::remove_file(folder.at("Assets/data/moves.hor")).unwrap();
    assert_eq!(
        overlay.read_text("Assets/data/moves.hor").unwrap(),
        "packed moves"
    );
    assert_eq!(
        overlay.resolve_path("Assets/data/moves.hor"),
        "Assets/data/moves.hor"
    );
    // the key follows where the file now is, so what was cached from the disk is not served for the package's
    let packed_key = store.cache_key("Assets/data/moves.hor");
    assert_ne!(packed_key, loose_key);
    assert_eq!(packed_key, "0|Assets/data/moves.hor");
    assert_eq!(
        names(overlay.enumerate_files("Assets/data", "moves.hor", false)),
        ["Assets/data/moves.hor"]
    );
}
