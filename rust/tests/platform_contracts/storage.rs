//! Writable storage: saves that replace the old one only when complete, and the text they hold.
//!
//! C# sources: `StorageTests` (a committed save replaces the old and leaves no temporary file; a save
//! that is dropped, or that fails half way, leaves the old one). Committing twice cannot be written
//! here: `StorageWrite::commit` takes the write by value, so the compiler refuses it. The disk cases
//! run the real `DiskStorage` on a folder of the test's own; the memory ones need no disk at all.

use crate::support::StorageScope;
use horizon::desktop::{
    MemoryStorage, PlatformError, PlatformStorage, StorageBackend, StorageCapabilities,
};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

fn in_memory() -> (Arc<MemoryStorage>, StorageScope) {
    let memory = Arc::new(MemoryStorage::new());
    let scope = StorageScope::install(Arc::new(Arc::clone(&memory)));
    (memory, scope)
}

fn text_of(backend: &dyn StorageBackend, path: &Path) -> String {
    String::from_utf8(backend.read(path).expect("reads")).expect("text")
}

// ---------------------------------------------------------------------------------------------------
// Saves that replace the old one only when complete (StorageTests), on the disk
// ---------------------------------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
mod disk {
    use super::*;
    use crate::support::TempTree;
    use horizon::desktop::DiskStorage;

    fn save(storage: &DiskStorage, path: &Path, text: &str) {
        let mut write = storage.begin_write(path).expect("begins");
        write.write_all(text.as_bytes()).expect("writes");
        write.commit().expect("commits");
    }

    #[test]
    fn disk_storage_says_what_it_promises() {
        assert_eq!(DiskStorage.kind(), "disk");
        assert_eq!(
            DiskStorage.capabilities(),
            StorageCapabilities {
                persistent: true,
                file_system: true,
                atomic_replace: true
            }
        );
    }

    #[test]
    fn a_committed_save_replaces_the_old_one_in_a_folder_it_makes() {
        let tree = TempTree::new("commit");
        let storage = DiskStorage;
        let path = tree.path().join("deep").join("er").join("save.hor");

        assert!(!storage.exists(&path));
        save(&storage, &path, "old");
        assert!(storage.exists(&path));
        assert_eq!(text_of(&storage, &path), "old");

        save(&storage, &path, "new and longer");
        assert_eq!(text_of(&storage, &path), "new and longer");

        // Nothing but the save is left in the folder
        assert_eq!(tree.names_in(path.parent().expect("folder")), ["save.hor"]);
    }

    #[test]
    fn a_shorter_save_leaves_none_of_the_longer_one_before_it() {
        let tree = TempTree::new("shorter");
        let path = tree.path().join("save.hor");
        save(&DiskStorage, &path, "a much longer first save");
        save(&DiskStorage, &path, "short");
        assert_eq!(text_of(&DiskStorage, &path), "short");
    }

    #[test]
    fn a_save_that_is_never_committed_leaves_the_old_one_and_no_temporary_file() {
        let tree = TempTree::new("dropped");
        let path = tree.path().join("save.hor");
        save(&DiskStorage, &path, "old");

        {
            let mut write = DiskStorage.begin_write(&path).expect("begins");
            write.write_all(b"not finished").expect("writes");
            // Dropped here without a commit
        }
        assert_eq!(text_of(&DiskStorage, &path), "old");
        assert_eq!(tree.names_in(tree.path()), ["save.hor"]);
    }

    #[test]
    fn a_first_save_that_is_never_committed_leaves_nothing_to_read() {
        let tree = TempTree::new("first");
        let path = tree.path().join("made").join("save.hor");
        {
            let mut write = DiskStorage.begin_write(&path).expect("begins");
            write.write_all(b"half").expect("writes");
        }
        assert!(!DiskStorage.exists(&path));
        assert!(
            DiskStorage
                .read(&path)
                .expect_err("nothing there")
                .is_not_found()
        );
        assert!(tree.names_in(path.parent().expect("folder")).is_empty());
    }

    #[test]
    fn a_save_that_fails_half_way_leaves_the_old_one_and_no_temporary_file() {
        let tree = TempTree::new("failed");
        let path = tree.path().join("save.hor");
        save(&DiskStorage, &path, "old");

        // What a caller does when producing the data fails after some of it was written
        let attempt = |storage: &DiskStorage| -> Result<(), PlatformError> {
            let mut write = storage.begin_write(&path)?;
            write
                .write_all(b"partial")
                .map_err(|e| PlatformError::io("write", &path, &e))?;
            let data_is_whole = false;
            if !data_is_whole {
                return Err(PlatformError::backend("test", "the data could not be made"));
            }
            write.commit()
        };
        assert!(attempt(&DiskStorage).is_err());

        assert_eq!(text_of(&DiskStorage, &path), "old");
        assert_eq!(tree.names_in(tree.path()), ["save.hor"]);
    }

    #[test]
    fn two_saves_begun_together_do_not_share_a_temporary_file() {
        let tree = TempTree::new("together");
        let path = tree.path().join("save.hor");
        let mut first = DiskStorage.begin_write(&path).expect("begins");
        let mut second = DiskStorage.begin_write(&path).expect("begins too");
        first.write_all(b"first").expect("writes");
        second.write_all(b"second").expect("writes");
        first.commit().expect("commits");
        assert_eq!(text_of(&DiskStorage, &path), "first");
        second.commit().expect("commits");
        assert_eq!(text_of(&DiskStorage, &path), "second");
        assert_eq!(tree.names_in(tree.path()), ["save.hor"]);
    }

    #[test]
    fn taking_a_save_away_is_quiet_when_it_is_not_there() {
        let tree = TempTree::new("delete");
        let path = tree.path().join("save.hor");
        DiskStorage
            .delete(&path)
            .expect("nothing to delete is fine");
        save(&DiskStorage, &path, "here");
        DiskStorage.delete(&path).expect("deletes");
        assert!(!DiskStorage.exists(&path));
        DiskStorage.delete(&path).expect("and again");
    }

    #[test]
    fn a_folder_is_not_a_save() {
        let tree = TempTree::new("folder");
        assert!(!DiskStorage.exists(tree.path()));
    }

    #[test]
    fn text_written_through_the_platform_is_the_file_on_the_disk() {
        let tree = TempTree::new("platform");
        let _scope = StorageScope::install(Arc::new(crate::support::RootedDisk::new(tree.path())));
        let path = PlatformStorage::config("App")
            .expect("folder")
            .join("settings.txt");
        assert!(path.starts_with(tree.path()));

        PlatformStorage::write_string(&path, "tab\tand ünïcode").expect("writes");
        assert!(PlatformStorage::exists(&path));
        assert_eq!(
            std::fs::read(&path).expect("reads"),
            "tab\tand ünïcode".as_bytes(),
            "UTF-8 with no byte-order mark"
        );
        assert_eq!(
            PlatformStorage::read_to_string(&path).expect("reads"),
            "tab\tand ünïcode"
        );
        PlatformStorage::delete(&path).expect("deletes");
        assert!(!PlatformStorage::exists(&path));
    }
}

// ---------------------------------------------------------------------------------------------------
// The same contract in memory
// ---------------------------------------------------------------------------------------------------

#[test]
fn memory_storage_says_it_keeps_nothing_past_the_program() {
    let (memory, _scope) = in_memory();
    let backend: &dyn StorageBackend = &memory;
    assert_eq!(backend.kind(), "memory");
    assert_eq!(
        backend.capabilities(),
        StorageCapabilities {
            persistent: false,
            file_system: false,
            atomic_replace: true
        }
    );
}

#[test]
fn a_committed_memory_save_replaces_the_old_one() {
    let (memory, _scope) = in_memory();
    let path = PlatformStorage::data("App")
        .expect("folder")
        .join("deep")
        .join("save.hor");
    PlatformStorage::write_string(&path, "old").expect("writes");
    PlatformStorage::write_string(&path, "new").expect("writes");
    assert_eq!(text_of(&memory, &path), "new");
}

#[test]
fn a_memory_save_that_is_dropped_leaves_the_old_one() {
    let (memory, _scope) = in_memory();
    let path = PlatformStorage::data("App")
        .expect("folder")
        .join("save.hor");
    PlatformStorage::write_string(&path, "old").expect("writes");
    {
        let mut write = memory.begin_write(&path).expect("begins");
        write.write_all(b"not finished").expect("writes");
    }
    assert_eq!(text_of(&memory, &path), "old");
}

#[test]
fn a_memory_save_that_is_dropped_first_leaves_nothing() {
    let (memory, _scope) = in_memory();
    let path = PlatformStorage::data("App")
        .expect("folder")
        .join("save.hor");
    drop(memory.begin_write(&path).expect("begins"));
    assert!(!PlatformStorage::exists(&path));
    assert!(memory.read(&path).expect_err("none").is_not_found());
}

#[test]
fn a_memory_save_can_be_taken_away_and_the_nothing_after_it_too() {
    let (_memory, _scope) = in_memory();
    let path = PlatformStorage::state("App")
        .expect("folder")
        .join("save.hor");
    PlatformStorage::delete(&path).expect("nothing to delete is fine");
    PlatformStorage::write_string(&path, "here").expect("writes");
    PlatformStorage::delete(&path).expect("deletes");
    assert!(!PlatformStorage::exists(&path));
}

#[test]
fn the_four_kinds_of_folder_are_different_folders_of_the_same_program() {
    let (_memory, _scope) = in_memory();
    let kinds = [
        PlatformStorage::config("App").expect("config"),
        PlatformStorage::data("App").expect("data"),
        PlatformStorage::state("App").expect("state"),
        PlatformStorage::cache("App").expect("cache"),
    ];
    for (i, a) in kinds.iter().enumerate() {
        for b in &kinds[i + 1..] {
            assert_ne!(a, b);
        }
    }
}

#[test]
fn a_program_name_that_would_leave_its_memory_folder_is_refused() {
    let (_memory, _scope) = in_memory();
    for name in ["", ".", "..", "a/b", "a\\b", "nul\0byte"] {
        assert!(PlatformStorage::config(name).is_err(), "{name:?}");
        assert!(PlatformStorage::cache(name).is_err(), "{name:?}");
    }
}

#[test]
fn installing_a_backend_gives_back_the_one_it_replaced() {
    let (first, _scope) = in_memory();
    let second = Arc::new(MemoryStorage::new());
    let replaced = PlatformStorage::set(Arc::new(Arc::clone(&second))).expect("one was installed");
    // The first is what was in use: a save made through it is there to read
    let path = PlatformStorage::state("App")
        .expect("folder")
        .join("save.hor");
    first
        .begin_write(&path)
        .map(|mut write| {
            write.write_all(b"in the first").expect("writes");
            write.commit().expect("commits");
        })
        .expect("begins");
    assert!(replaced.exists(&path));
    // And the second knows nothing of it. The scope puts the first back when it ends
    assert!(!PlatformStorage::exists(&path));
}

// ---------------------------------------------------------------------------------------------------
// The text of a save
// ---------------------------------------------------------------------------------------------------

fn utf16(text: &str, little_endian: bool) -> Vec<u8> {
    let mut bytes = if little_endian {
        vec![0xFF, 0xFE]
    } else {
        vec![0xFE, 0xFF]
    };
    for unit in text.encode_utf16() {
        let pair = if little_endian {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        };
        bytes.extend_from_slice(&pair);
    }
    bytes
}

fn read_text_of(bytes: &[u8]) -> Result<String, PlatformError> {
    let path = PlatformStorage::config("App")?.join("text.txt");
    PlatformStorage::write_bytes(&path, bytes)?;
    PlatformStorage::read_to_string(&path)
}

#[test]
fn text_is_utf8_with_or_without_a_byte_order_mark_or_utf16_with_one() {
    let (_memory, _scope) = in_memory();
    let text = "héllo, wörld ✓";
    let mut marked = vec![0xEF, 0xBB, 0xBF];
    marked.extend_from_slice(text.as_bytes());

    assert_eq!(read_text_of(text.as_bytes()).expect("utf-8"), text);
    assert_eq!(read_text_of(&marked).expect("utf-8 with a mark"), text);
    assert_eq!(read_text_of(&utf16(text, true)).expect("utf-16 le"), text);
    assert_eq!(read_text_of(&utf16(text, false)).expect("utf-16 be"), text);
}

#[test]
fn a_save_with_no_text_reads_as_an_empty_string() {
    let (_memory, _scope) = in_memory();
    assert_eq!(read_text_of(b"").expect("empty"), "");
    assert_eq!(
        read_text_of(&[0xEF, 0xBB, 0xBF]).expect("only the mark"),
        ""
    );
    assert_eq!(read_text_of(&[0xFF, 0xFE]).expect("only the mark"), "");
}

#[test]
fn text_that_is_not_text_is_an_error_and_not_a_guess() {
    let (_memory, _scope) = in_memory();
    for (bytes, why) in [
        (&[0xC3, 0x28][..], "not UTF-8"),
        (&[0xFF, 0xFE, 0x41][..], "UTF-16 with half a unit"),
        (
            &[0xFF, 0xFE, 0x00, 0xD8][..],
            "UTF-16 with a lone surrogate",
        ),
        (
            &[0xEF, 0xBB, 0xBF, 0xC3][..],
            "UTF-8 after the mark, cut short",
        ),
    ] {
        match read_text_of(bytes) {
            Err(PlatformError::Invalid { .. }) => {}
            other => panic!("{why}: expected an invalid-text error, got {other:?}"),
        }
    }
}

#[test]
fn a_save_that_is_not_there_is_a_not_found_error() {
    let (_memory, _scope) = in_memory();
    let path = PlatformStorage::config("App")
        .expect("folder")
        .join("never.txt");
    let error = PlatformStorage::read_to_string(&path).expect_err("not there");
    assert!(error.is_not_found());
}
