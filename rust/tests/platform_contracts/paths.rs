//! Where a program's folders are, how paths compare, and when a file operation is tried again.
//!
//! C# sources: `Core/PlatformPathsTests` and `Horizon/Platform/FileAccessRetry.cs` (which has no test of
//! its own there). The C# tests run on the machine's own folders; these resolve each system's layout
//! from a home folder and a table of variables instead, so every system is covered on any machine, and
//! the process-wide settings (the cache override) are put back after each test.
//!
//! The C# cases that switch `BesideProgram` on run on the test executable's own folder and the user's
//! real roots. Here `PlatformPaths::set_program_override` and `set_roots_override` give each test a
//! program folder and roots of its own under a temporary tree (see `folders::PathScope`), so a
//! beside-the-program switch writes its probe, and makes `settings`, `data` and `cache`, only there,
//! and nothing is made in the user's profile. The last test goes back to the executable's folder
//! and asks for nothing that makes a folder.

use horizon::desktop::{HostOs, PathRoots, PlatformPaths};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + use<> {
    let table: HashMap<String, OsString> = pairs
        .iter()
        .map(|&(name, value)| (name.to_owned(), OsString::from(value)))
        .collect();
    move |name| table.get(name).cloned()
}

/// A path that is absolute on the system the test runs on.
fn absolute(name: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(r"C:\").join(name)
    } else {
        PathBuf::from("/").join(name)
    }
}

fn str_of(path: &Path) -> &str {
    path.to_str().expect("test paths are text")
}

// ---------------------------------------------------------------------------------------------------
// The roots, for every system
// ---------------------------------------------------------------------------------------------------

#[test]
fn windows_keeps_settings_in_roaming_and_the_rest_in_local() {
    let home = Path::new("home").join("user");
    let roots = PathRoots::resolve(
        HostOs::Windows,
        Some(&home),
        &vars(&[("APPDATA", "roaming"), ("LOCALAPPDATA", "local")]),
    )
    .expect("resolves");
    assert_eq!(roots.config, PathBuf::from("roaming"));
    assert_eq!(roots.data, PathBuf::from("local"));
    assert_eq!(roots.state, PathBuf::from("local"));
    assert_eq!(roots.cache, PathBuf::from("local"));
}

#[test]
fn windows_without_its_variables_goes_by_the_home_folder() {
    let home = Path::new("home").join("user");
    // An empty variable is not a set one
    let roots = PathRoots::resolve(HostOs::Windows, Some(&home), &vars(&[("APPDATA", "")]))
        .expect("resolves");
    assert_eq!(roots.config, home.join("AppData").join("Roaming"));
    assert_eq!(roots.data, home.join("AppData").join("Local"));
    assert_eq!(roots.state, roots.data);
    assert_eq!(roots.cache, roots.data);
}

#[test]
fn windows_with_its_variables_needs_no_home_folder() {
    let roots = PathRoots::resolve(
        HostOs::Windows,
        None,
        &vars(&[("APPDATA", "roaming"), ("LOCALAPPDATA", "local")]),
    )
    .expect("resolves");
    assert_eq!(roots.config, PathBuf::from("roaming"));
}

#[test]
fn apple_systems_keep_everything_in_library_but_the_cache() {
    let home = Path::new("home").join("user");
    // The XDG variables are not an Apple system's business
    let roots = PathRoots::resolve(
        HostOs::Apple,
        Some(&home),
        &vars(&[("XDG_CONFIG_HOME", str_of(&absolute("xdg")))]),
    )
    .expect("resolves");
    let support = home.join("Library").join("Application Support");
    assert_eq!(roots.config, support);
    assert_eq!(roots.data, support);
    assert_eq!(roots.state, support);
    assert_eq!(roots.cache, home.join("Library").join("Caches"));
}

#[test]
fn other_unix_systems_follow_the_xdg_folders() {
    let home = Path::new("home").join("user");
    let roots = PathRoots::resolve(HostOs::Unix, Some(&home), &vars(&[])).expect("resolves");
    assert_eq!(roots.config, home.join(".config"));
    assert_eq!(roots.data, home.join(".local").join("share"));
    assert_eq!(roots.state, home.join(".local").join("state"));
    assert_eq!(roots.cache, home.join(".cache"));
}

#[test]
fn an_absolute_xdg_variable_is_taken_and_a_relative_one_is_not() {
    let home = Path::new("home").join("user");
    let config = absolute("config-home");
    let roots = PathRoots::resolve(
        HostOs::Unix,
        Some(&home),
        &vars(&[
            ("XDG_CONFIG_HOME", str_of(&config)),
            ("XDG_DATA_HOME", "relative/data"),
            ("XDG_STATE_HOME", ""),
        ]),
    )
    .expect("resolves");
    assert_eq!(roots.config, config);
    assert_eq!(roots.data, home.join(".local").join("share"));
    assert_eq!(roots.state, home.join(".local").join("state"));
    assert_eq!(roots.cache, home.join(".cache"));
}

#[test]
fn an_xdg_system_with_its_variables_set_needs_no_home_folder() {
    let vars = vars(&[
        ("XDG_CONFIG_HOME", str_of(&absolute("c"))),
        ("XDG_DATA_HOME", str_of(&absolute("d"))),
        ("XDG_STATE_HOME", str_of(&absolute("s"))),
        ("XDG_CACHE_HOME", str_of(&absolute("k"))),
    ]);
    let roots = PathRoots::resolve(HostOs::Unix, None, &vars).expect("resolves");
    assert_eq!(roots.cache, absolute("k"));
}

#[test]
fn an_unknown_home_folder_is_said_and_not_guessed() {
    for os in [HostOs::Apple, HostOs::Unix, HostOs::Windows] {
        let error = PathRoots::resolve(os, None, &vars(&[])).expect_err("no home");
        assert!(error.is_unsupported(), "{os:?}: {error:?}");
    }
}

#[test]
fn a_browser_has_no_folders() {
    let home = Path::new("home");
    let error = PathRoots::resolve(HostOs::Web, Some(home), &vars(&[])).expect_err("none");
    assert!(error.is_unsupported());
}

#[test]
fn file_names_differ_by_case_on_unix_and_in_a_browser_only() {
    assert!(HostOs::Unix.case_sensitive());
    assert!(HostOs::Web.case_sensitive());
    assert!(!HostOs::Windows.case_sensitive());
    assert!(!HostOs::Apple.case_sensitive());
    assert_eq!(
        PlatformPaths::case_sensitive(),
        HostOs::current().case_sensitive()
    );
}

#[test]
fn the_host_is_the_one_this_was_built_for() {
    let host = HostOs::current();
    if cfg!(target_arch = "wasm32") {
        assert_eq!(host, HostOs::Web);
    } else if cfg!(windows) {
        assert_eq!(host, HostOs::Windows);
    } else if cfg!(any(target_os = "macos", target_os = "ios")) {
        assert_eq!(host, HostOs::Apple);
    } else {
        assert_eq!(host, HostOs::Unix);
    }
}

// ---------------------------------------------------------------------------------------------------
// Comparing paths (nothing is read from the disk)
// ---------------------------------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
mod compare {
    use super::*;

    #[test]
    fn a_path_is_the_same_as_itself_written_another_way() {
        let a = absolute("one").join("two").join("three");
        assert!(PlatformPaths::same(&a, &a));
        let roundabout = absolute("one")
            .join("two")
            .join("..")
            .join("two")
            .join("three");
        assert!(PlatformPaths::same(&a, &roundabout));
        let dotted = absolute("one").join(".").join("two").join("three");
        assert!(PlatformPaths::same(&a, &dotted));
        assert!(!PlatformPaths::same(&a, &absolute("one").join("two")));
    }

    #[test]
    fn paths_that_differ_only_by_case_are_the_same_where_the_system_says_so() {
        let lower = absolute("folder").join("file.txt");
        let upper = absolute("FOLDER").join("FILE.TXT");
        assert_eq!(
            PlatformPaths::same(&lower, &upper),
            !PlatformPaths::case_sensitive()
        );
        assert_eq!(
            PlatformPaths::is_under(&lower, &absolute("FOLDER")),
            !PlatformPaths::case_sensitive()
        );
    }

    #[test]
    fn a_path_is_under_a_folder_when_it_is_in_it_or_it_is_the_folder() {
        let folder = absolute("data").join("app");
        assert!(PlatformPaths::is_under(&folder, &folder));
        assert!(PlatformPaths::is_under(&folder.join("save.hor"), &folder));
        assert!(PlatformPaths::is_under(
            &folder.join("a").join("b"),
            &folder
        ));
    }

    #[test]
    fn a_path_is_not_under_a_folder_that_only_starts_the_same() {
        let folder = absolute("data").join("app");
        let sibling = absolute("data").join("app2").join("save.hor");
        assert!(!PlatformPaths::is_under(&sibling, &folder));
        assert!(!PlatformPaths::is_under(&absolute("data"), &folder));
    }

    #[test]
    fn a_path_that_climbs_out_of_the_folder_is_not_under_it() {
        let folder = absolute("data").join("app");
        let escaping = folder.join("..").join("other").join("save.hor");
        assert!(!PlatformPaths::is_under(&escaping, &folder));
        let coming_back = folder.join("..").join("app").join("save.hor");
        assert!(PlatformPaths::is_under(&coming_back, &folder));
    }
}

// ---------------------------------------------------------------------------------------------------
// Names, and the isolated cache (PlatformPathsTests)
// ---------------------------------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
mod folders {
    use super::*;
    use crate::support::{TempTree, lock_globals};
    use horizon::desktop::PlatformError;

    /// Puts the cache override back as it was, whatever the test does.
    struct CacheOverride(Option<PathBuf>);

    impl CacheOverride {
        fn set(path: Option<PathBuf>) -> Self {
            let previous = PlatformPaths::cache_directory_override();
            PlatformPaths::set_cache_directory_override(path);
            Self(previous)
        }
    }

    impl Drop for CacheOverride {
        fn drop(&mut self) {
            PlatformPaths::set_cache_directory_override(self.0.take());
        }
    }

    #[test]
    fn an_isolated_hosts_cache_takes_precedence_over_the_programs_own() {
        let _lock = lock_globals();
        let tree = TempTree::new("cache");
        let folder = tree.path().join("isolated");
        let _override = CacheOverride::set(Some(folder.clone()));

        let cache = PlatformPaths::cache("Hex").expect("cache folder");
        assert_eq!(cache, folder);
        assert!(
            folder.is_dir(),
            "the folder is made the first time it is asked for"
        );
        // Whatever name is asked for, the isolated one is the answer, so a name is not looked at
        assert_eq!(PlatformPaths::cache("Other").expect("cache folder"), folder);
        assert_eq!(PlatformPaths::cache_directory_override(), Some(folder));
    }

    #[test]
    fn taking_the_override_away_goes_back_to_the_systems_cache() {
        let _lock = lock_globals();
        let tree = TempTree::new("cache-off");
        let _override = CacheOverride::set(Some(tree.path().join("isolated")));
        PlatformPaths::set_cache_directory_override(None);
        assert_eq!(PlatformPaths::cache_directory_override(), None);
        // Asking for a refused name now fails as it does without an isolated host
        assert!(PlatformPaths::cache("a/b").is_err());
    }

    /// Takes the process-wide path settings for one test (the lock, the program folder, the roots, the
    /// cache and the beside-the-program switch) and puts them back as a fresh process has them.
    struct PathScope {
        _lock: std::sync::MutexGuard<'static, ()>,
        tree: TempTree,
    }

    impl PathScope {
        /// Folders of the test's own: the program's under `program`, the system's roots under `roots`.
        fn new(label: &str) -> Self {
            let lock = lock_globals();
            let tree = TempTree::new(label);
            std::fs::create_dir(tree.path().join("program")).expect("program folder");
            PlatformPaths::set_program_override(Some(tree.path().join("program")));
            PlatformPaths::set_roots_override(Some(PathRoots {
                config: tree.path().join("roots").join("config"),
                data: tree.path().join("roots").join("data"),
                state: tree.path().join("roots").join("state"),
                cache: tree.path().join("roots").join("cache"),
            }));
            PlatformPaths::set_cache_directory_override(None);
            PlatformPaths::set_beside_program(false);
            Self { _lock: lock, tree }
        }

        fn program(&self) -> PathBuf {
            self.tree.path().join("program")
        }

        fn roots(&self) -> PathRoots {
            PlatformPaths::roots_override().expect("the test's roots")
        }
    }

    impl Drop for PathScope {
        fn drop(&mut self) {
            PlatformPaths::set_beside_program(false);
            PlatformPaths::set_cache_directory_override(None);
            PlatformPaths::set_roots_override(None);
            PlatformPaths::set_program_override(None);
        }
    }

    #[test]
    fn beside_the_program_every_folder_is_next_to_the_exe() {
        let scope = PathScope::new("beside");
        PlatformPaths::set_beside_program(true);

        // The program's folder can be written to, so the switch takes
        assert!(PlatformPaths::beside_program());
        assert_eq!(PlatformPaths::program().expect("program"), scope.program());
        for (made, beside) in [
            (PlatformPaths::config("Anything"), "settings"),
            (PlatformPaths::data("Anything"), "data"),
            (PlatformPaths::state("Anything"), "data"),
            (PlatformPaths::cache("Anything"), "cache"),
        ] {
            let made = made.expect("folder");
            assert!(PlatformPaths::same(&made, &scope.program().join(beside)));
            assert!(made.is_dir(), "{made:?} is made when it is asked for");
        }
        // Data and state share a folder, and nothing else was made, in the program's or the system's
        assert_eq!(
            scope.tree.names_in(&scope.program()),
            ["cache", "data", "settings"],
            "the probe file is gone"
        );
        assert!(!scope.roots().config.exists() && !scope.roots().cache.exists());
        assert_eq!(
            [
                horizon::desktop::paths::SETTINGS_BESIDE,
                horizon::desktop::paths::DATA_BESIDE,
                horizon::desktop::paths::CACHE_BESIDE
            ],
            ["settings", "data", "cache"]
        );
    }

    #[test]
    fn otherwise_they_are_the_users_and_the_roots_never_move() {
        let scope = PathScope::new("users");
        let roots = scope.roots();
        PlatformPaths::set_beside_program(false);

        let cache = PlatformPaths::cache("HorizonTests").expect("cache");
        let config = PlatformPaths::config("HorizonTests").expect("config");
        let data = PlatformPaths::data("HorizonTests").expect("data");
        let state = PlatformPaths::state("HorizonTests").expect("state");
        assert!(PlatformPaths::is_under(&cache, &roots.cache));
        assert!(PlatformPaths::is_under(&config, &roots.config));
        assert!(PlatformPaths::is_under(&data, &roots.data));
        assert!(PlatformPaths::is_under(&state, &roots.state));
        assert!(cache.is_dir() && config.is_dir());
        assert!(
            !scope.program().join("settings").exists(),
            "nothing is made next to the program"
        );

        // The roots are the system's whichever way
        PlatformPaths::set_beside_program(true);
        assert!(PlatformPaths::beside_program());
        assert_eq!(PlatformPaths::roots().expect("roots"), roots);
    }

    #[test]
    fn a_program_folder_that_cannot_be_written_to_keeps_the_users_folders() {
        let scope = PathScope::new("fallback");
        let missing = scope.tree.path().join("not-made");
        PlatformPaths::set_program_override(Some(missing.clone()));
        PlatformPaths::set_beside_program(true);

        assert!(
            !PlatformPaths::beside_program(),
            "the switch is on but nothing can be written there"
        );
        let config = PlatformPaths::config("App").expect("config");
        assert!(PlatformPaths::is_under(&config, &scope.roots().config));
        assert!(config.is_dir());
        assert!(!missing.exists(), "no folder was made beside the program");
    }

    #[test]
    fn a_program_folder_that_is_a_file_cannot_be_written_to_either() {
        let scope = PathScope::new("file");
        let file = scope.tree.path().join("program-is-a-file");
        std::fs::write(&file, b"x").expect("file");
        assert!(!PlatformPaths::can_write(&file));
        PlatformPaths::set_program_override(Some(file));
        PlatformPaths::set_beside_program(true);
        assert!(!PlatformPaths::beside_program());
    }

    #[test]
    fn whether_a_folder_can_be_written_to_is_asked_again_when_the_program_folder_changes() {
        let scope = PathScope::new("reprobe");
        PlatformPaths::set_beside_program(true);
        assert!(PlatformPaths::beside_program());

        PlatformPaths::set_program_override(Some(scope.tree.path().join("gone")));
        assert!(!PlatformPaths::beside_program());

        PlatformPaths::set_program_override(Some(scope.program()));
        assert!(PlatformPaths::beside_program());
        assert_eq!(PlatformPaths::program_override(), Some(scope.program()));
    }

    #[test]
    fn asking_whether_a_folder_can_be_written_to_leaves_it_as_it_was() {
        let scope = PathScope::new("probe");
        assert!(PlatformPaths::can_write(&scope.program()));
        assert!(scope.tree.names_in(&scope.program()).is_empty());
    }

    #[test]
    fn an_isolated_cache_beats_the_program_folder_whether_portable_or_not() {
        for portable in [true, false] {
            let scope = PathScope::new("isolated-cache");
            let isolated = scope.tree.path().join("isolated");
            PlatformPaths::set_beside_program(portable);
            PlatformPaths::set_cache_directory_override(Some(isolated.clone()));

            assert_eq!(PlatformPaths::cache("Hex").expect("cache"), isolated);
            assert!(isolated.is_dir());
            assert!(
                !scope.program().join("cache").exists(),
                "portable {portable}: the program's cache was not used"
            );
        }
    }

    #[test]
    fn taking_the_overrides_away_goes_back_to_the_executable_and_the_system() {
        let _scope = PathScope::new("restore");
        PlatformPaths::set_program_override(None);
        PlatformPaths::set_roots_override(None);
        assert_eq!(PlatformPaths::program_override(), None);
        assert_eq!(PlatformPaths::roots_override(), None);
        let exe = std::env::current_exe().expect("exe");
        assert!(PlatformPaths::same(
            &PlatformPaths::program().expect("program"),
            exe.parent().expect("folder")
        ));
    }

    #[test]
    fn a_program_name_that_would_leave_its_folder_is_refused_and_nothing_is_made() {
        let _lock = lock_globals();
        let _override = CacheOverride::set(None);
        for name in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "../escape",
            "c:name",
            " leading",
            "trailing ",
            "nul\0byte",
        ] {
            for ask in [
                PlatformPaths::config(name),
                PlatformPaths::data(name),
                PlatformPaths::state(name),
                PlatformPaths::cache(name),
            ] {
                match ask {
                    Err(PlatformError::Invalid { .. }) => {}
                    other => panic!("{name:?} was not refused: {other:?}"),
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------
// Trying a file operation again (FileAccessRetry)
// ---------------------------------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
mod retry {
    use horizon::desktop::FileAccessRetry;
    use std::cell::Cell;
    use std::io;

    /// Windows' `ERROR_SHARING_VIOLATION`, `ERROR_LOCK_VIOLATION` and `ERROR_UNABLE_TO_REMOVE_REPLACED`.
    const TRANSIENT: [i32; 3] = [32, 33, 1175];

    #[test]
    fn a_sharing_or_lock_violation_is_brief_on_windows_and_nothing_elsewhere() {
        for code in TRANSIENT {
            assert_eq!(
                FileAccessRetry::is_transient(&io::Error::from_raw_os_error(code)),
                cfg!(windows),
                "os error {code}"
            );
        }
    }

    #[test]
    fn other_errors_are_never_brief() {
        for error in [
            io::Error::from(io::ErrorKind::NotFound),
            io::Error::from(io::ErrorKind::PermissionDenied),
            io::Error::other("something else"),
            io::Error::from_raw_os_error(5),
        ] {
            assert!(!FileAccessRetry::is_transient(&error), "{error:?}");
        }
    }

    #[test]
    fn an_operation_that_works_is_run_once() {
        let calls = Cell::new(0);
        let value = FileAccessRetry::run(|| {
            calls.set(calls.get() + 1);
            Ok(7)
        })
        .expect("works");
        assert_eq!((value, calls.get()), (7, 1));
    }

    #[test]
    fn an_error_that_is_not_brief_comes_back_at_once() {
        for error_kind in [io::ErrorKind::PermissionDenied, io::ErrorKind::InvalidData] {
            let calls = Cell::new(0);
            let error = FileAccessRetry::run(|| -> io::Result<()> {
                calls.set(calls.get() + 1);
                Err(error_kind.into())
            })
            .expect_err("fails");
            assert_eq!((error.kind(), calls.get()), (error_kind, 1));
        }
    }

    #[test]
    fn a_sharing_violation_is_tried_again_four_times_on_windows_and_returned_elsewhere() {
        let calls = Cell::new(0);
        let error = FileAccessRetry::run(|| -> io::Result<()> {
            calls.set(calls.get() + 1);
            Err(io::Error::from_raw_os_error(32))
        })
        .expect_err("never works");
        assert_eq!(error.raw_os_error(), Some(32));
        // After 10, 25, 50 and 100 ms
        assert_eq!(calls.get(), if cfg!(windows) { 5 } else { 1 });
    }

    #[test]
    fn a_file_that_comes_free_in_a_moment_is_got_on_windows() {
        let calls = Cell::new(0);
        let result = FileAccessRetry::run(|| {
            calls.set(calls.get() + 1);
            if calls.get() < 3 {
                Err(io::Error::from_raw_os_error(33))
            } else {
                Ok("read")
            }
        });
        if cfg!(windows) {
            assert_eq!(result.expect("works the third time"), "read");
            assert_eq!(calls.get(), 3);
        } else {
            assert!(result.is_err());
            assert_eq!(calls.get(), 1);
        }
    }

    #[test]
    fn a_missing_file_is_not_waited_for_unless_asked_and_then_only_on_windows() {
        let calls = Cell::new(0);
        let plain = FileAccessRetry::run(|| -> io::Result<()> {
            calls.set(calls.get() + 1);
            Err(io::ErrorKind::NotFound.into())
        })
        .expect_err("missing");
        assert_eq!((plain.kind(), calls.get()), (io::ErrorKind::NotFound, 1));

        // A replace can leave neither version under the name for a moment: three more tries, 1, 2 and 4 ms
        calls.set(0);
        let patient = FileAccessRetry::run_retry_missing(|| -> io::Result<()> {
            calls.set(calls.get() + 1);
            Err(io::ErrorKind::NotFound.into())
        })
        .expect_err("still missing");
        assert_eq!(patient.kind(), io::ErrorKind::NotFound);
        assert_eq!(calls.get(), if cfg!(windows) { 4 } else { 1 });
    }

    #[test]
    fn a_replace_that_shows_up_in_a_moment_is_found_when_asked_on_windows() {
        let calls = Cell::new(0);
        let found = FileAccessRetry::run_retry_missing(|| {
            calls.set(calls.get() + 1);
            if calls.get() < 2 {
                Err(io::Error::from(io::ErrorKind::NotFound))
            } else {
                Ok(calls.get())
            }
        });
        if cfg!(windows) {
            assert_eq!(found.expect("found"), 2);
        } else {
            assert!(found.is_err());
        }
    }
}
