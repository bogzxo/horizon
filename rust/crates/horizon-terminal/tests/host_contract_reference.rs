//! Host-contract reference for C# `TerminalHostTests` (Horizon Rust public paths).
//!
//! Scope: only behaviors with real Rust public API in this crate.
//! - `A_shell_says_its_folder_with_osc_7` -> `horizon_terminal::folder_of`
//! - `The_screen_keeps_the_folder_osc_7_said` -> `horizon_terminal::Terminal::{feed_str, working_directory}`
//!
//! Existing session/profile parity tests are mapped (not duplicated) in:
//! - `crates/horizon-terminal/tests/profile_sessions.rs`
//!   (`a_sessions_file_reads_back_as_the_object_it_declares`,
//!    `a_snapshot_matches_every_persisted_tab_and_pane_field`)
//!
//! - `A_terminal_file_is_known_by_its_folder_or_its_define` -> `horizon_terminal::terminal_files`
//!   (the decisions are pure; the one test that reads a file reads its own fixture under the target's scratch folder)
//!
//! Absent C# host features (hooks, allocation perf of session matching) are documented in
//! `docs/coverage/terminal-host-reference.md`.

use std::path::{Path, PathBuf};

use horizon_terminal::terminal_files::{
    self, FolderStep, PathRules, UserFolderInputs, full_path, has_dusk_define, head_of,
    head_of_bytes, is_terminal_file, is_terminal_path, is_under_user_folder, user_folder_plan,
};
use horizon_terminal::{Terminal, folder_of};

#[test]
fn a_shell_says_its_folder_with_osc_7() {
    let cases = [
        ("file://host/C:/Users/bogz/source", Some("C:\\Users\\bogz\\source")),
        ("file:///home/bogz/my%20folder", Some("/home/bogz/my folder")),
        ("file://machine/tmp", Some("/tmp")),
        ("http://example.com/x", None),
    ];

    for (url, expected) in cases {
        assert_eq!(
            expected,
            folder_of(url).as_deref(),
            "OSC 7 folder parse mismatch for {url}"
        );
    }
}

#[test]
fn the_screen_keeps_the_folder_osc_7_said() {
    let mut terminal = Terminal::new(20, 4);
    assert_eq!(None, terminal.working_directory());

    terminal.feed_str("\u{001b}]7;file://box/C:/work\u{001b}\\");
    assert_eq!(Some("C:\\work"), terminal.working_directory());

    terminal.feed_str("\u{001b}]7;not a url\u{0007}");
    assert_eq!(
        Some("C:\\work"),
        terminal.working_directory(),
        "invalid OSC 7 must not replace a previously accepted working directory"
    );
}

// ----- TerminalFiles -----------------------------------------------------------------------------------------------------

const WIN: PathRules = PathRules::WINDOWS;
const MAC: PathRules = PathRules::MACOS;
const LIN: PathRules = PathRules::LINUX;
const HEX: &str = "C:\\Users\\me\\AppData\\Roaming\\Hex";

#[test]
fn a_terminal_file_is_known_by_its_folder_or_its_define() {
    // The C# test: a plugin that says #define dusk, a layout that says #define layout, and the user's keys.hor
    let plugin = "C:\\work\\plugin.hor";
    assert!(is_terminal_file(plugin, "// a plugin of mine\n#define dusk\nlet plugin = {};", HEX, WIN, None));
    assert!(!is_terminal_file(plugin, "// a layout\n#define layout\nlet x = 1;", HEX, WIN, None));
    assert!(is_terminal_file(&format!("{HEX}\\keys.hor"), "let keys = {};", HEX, WIN, None));
}

#[test]
fn being_in_the_users_folder_is_the_full_path_starting_with_the_folders_as_text() {
    for (path, expected) in [
        ("C:\\Users\\me\\AppData\\Roaming\\Hex\\keys.hor", true),
        ("C:/Users/me/AppData/Roaming/Hex/plugins/demo/plugin.hor", true),
        ("c:\\users\\ME\\appdata\\roaming\\hex\\KEYS.HOR", true),
        ("C:\\Users\\me\\AppData\\Roaming\\Hex", true),
        ("C:\\Users\\me\\AppData\\Roaming\\Hex\\sub\\..\\keys.hor", true),
        ("C:\\Users\\me\\AppData\\Roaming\\Hex\\..\\other\\keys.hor", false),
        ("C:\\Users\\me\\AppData\\Roaming\\Hex\\.\\\\keys.hor", true),
        ("C:\\work\\plugin.hor", false),
        ("D:\\Users\\me\\AppData\\Roaming\\Hex\\keys.hor", false),
        ("C:\\Users\\me\\AppData\\Roaming", false),
        // The C# rule has no separator at the end of the folder, so a sibling that starts with its name is in it
        ("C:\\Users\\me\\AppData\\Roaming\\Hex2\\keys.hor", true),
        ("C:\\Users\\me\\AppData\\Roaming\\HexArchive\\keys.hor", true),
        ("C:\\Users\\me\\AppData\\Roaming\\He\\keys.hor", false),
    ] {
        assert_eq!(is_under_user_folder(path, HEX, WIN, None), expected, "{path}");
    }
    // Forward slashes in the folder as well
    assert!(is_under_user_folder("C:\\Users\\me\\Hex\\a.hor", "C:/Users/me/Hex", WIN, None));
    // A folder written with a separator at the end is the full path with it, so the folder itself is not in it
    assert!(!is_under_user_folder(HEX, &format!("{HEX}\\"), WIN, None));
    assert!(is_under_user_folder(&format!("{HEX}\\keys.hor"), &format!("{HEX}\\"), WIN, None));
}

#[test]
fn case_matters_where_the_platform_says_it_does() {
    let folder = "/home/me/.config/hex";
    let upper = "/HOME/ME/.CONFIG/HEX/keys.hor";
    assert!(!is_under_user_folder(upper, folder, LIN, None));
    assert!(is_under_user_folder(upper, folder, MAC, None));
    assert!(is_under_user_folder("/home/me/.config/hex/keys.hor", folder, LIN, None));
    // Windows folds the case of other scripts than ASCII too
    assert!(is_under_user_folder("C:\\Ünï\\a.hor", "c:\\üNÏ", WIN, None));
    assert!(!is_under_user_folder("/ünï/a.hor", "/ÜNÏ", LIN, None));
    // And what is not the same letter is not folded into it
    assert!(!is_under_user_folder("C:\\straße\\a", "C:\\STRASSE", WIN, None));
}

#[test]
fn backslash_is_a_separator_only_where_the_platform_says_so() {
    // On Linux a backslash is a letter of a name
    assert!(!is_under_user_folder("/home/me/hex\\keys.hor", "/home/me/hex/", LIN, None));
    assert!(is_under_user_folder("/home/me/hex\\keys.hor", "/home/me/hex", LIN, None));
    assert_eq!(full_path("/a\\b/../c", LIN, None), "/c");
    assert_eq!(full_path("C:/a\\b", WIN, None), "C:\\a\\b");
}

#[test]
fn paths_are_made_full_the_way_get_full_path_does_without_the_disk() {
    for (path, rules, cwd, expected) in [
        ("C:\\a\\b\\..\\c", WIN, None, "C:\\a\\c"),
        ("C:/a//b/./c", WIN, None, "C:\\a\\b\\c"),
        ("C:\\a\\b\\", WIN, None, "C:\\a\\b\\"),
        ("C:\\..\\..\\a", WIN, None, "C:\\a"),
        ("C:\\", WIN, None, "C:\\"),
        ("c:\\Mixed\\Case", WIN, None, "c:\\Mixed\\Case"),
        ("\\\\server\\share\\dir\\..\\file", WIN, None, "\\\\server\\share\\file"),
        ("\\\\server\\share\\..\\..\\file", WIN, None, "\\\\server\\share\\file"),
        ("sub\\file.hor", WIN, Some("C:\\work"), "C:\\work\\sub\\file.hor"),
        ("..\\file.hor", WIN, Some("C:\\work\\deep"), "C:\\work\\file.hor"),
        ("\\file.hor", WIN, Some("D:\\work"), "D:\\file.hor"),
        ("sub", WIN, Some("C:\\"), "C:\\sub"),
        ("sub\\file", WIN, None, "sub\\file"),
        ("..\\sub", WIN, None, "..\\sub"),
        ("/a/b/../c/", LIN, None, "/a/c/"),
        ("/../a", LIN, None, "/a"),
        ("//a///b", LIN, None, "/a/b"),
        ("/", LIN, None, "/"),
        ("a/b", LIN, Some("/home/me"), "/home/me/a/b"),
        ("a/b", LIN, Some("/"), "/a/b"),
        ("./a/../b", LIN, Some("/home/me/"), "/home/me/b"),
        ("a/b", LIN, None, "a/b"),
        ("", LIN, None, ""),
    ] {
        assert_eq!(full_path(path, rules, cwd), expected, "{path:?} in {cwd:?}");
    }
}

#[test]
fn a_relative_path_is_in_the_folder_when_the_working_folder_puts_it_there() {
    assert!(is_under_user_folder("keys.hor", HEX, WIN, Some(HEX)));
    assert!(!is_under_user_folder("keys.hor", HEX, WIN, Some("C:\\work")));
    assert!(!is_under_user_folder("keys.hor", HEX, WIN, None));
    assert!(is_under_user_folder("../Hex/keys.hor", HEX, WIN, Some("C:\\Users\\me\\AppData\\Roaming\\other")));
}

#[test]
fn the_define_is_looked_for_at_the_top_before_anything_that_is_code() {
    for (text, expected) in [
        ("// a plugin of mine\n#define dusk\nlet plugin = {};", true),
        ("#define dusk", true),
        ("#define dusk\n", true),
        ("\n\n// comment\n   #define dusk   \nlet x = 1;", true),
        ("\t#define dusk\t", true),
        ("// header\r\n#define dusk\r\nlet x = 1;", true),
        ("#define something_else\n#define dusk\nlet x = 1;", true),
        ("// comment\n# unknown directive style\n#define dusk", true),
        // The rule is a prefix, as C# has it
        ("#define dusk_plugin_marker", true),
        ("#define duskfoo", true),
        ("#define dusk 1", true),
        ("// a layout\n#define layout\nlet x = 1;", false),
        ("let plugin = {};\n#define dusk", false),
        ("let x = 1; #define dusk", false),
        ("#define Dusk", false),
        ("#define  dusk", false),
        ("# define dusk", false),
        ("#dusk", false),
        ("/* #define dusk */", false),
        ("// #define dusk", false),
        ("#define dus", false),
        ("", false),
        ("   \n\t\n", false),
        ("\r\n\r\n", false),
        ("\u{feff}#define dusk", false),
    ] {
        assert_eq!(has_dusk_define(text), expected, "{text:?}");
    }
}

#[test]
fn the_extension_and_the_name_decide_nothing_the_folder_and_the_define_do() {
    for name in ["plugin.hor", "plugin.txt", "plugin", "PLUGIN.HOR", "plugin.hor.bak", "p.cs"] {
        let outside = format!("C:\\work\\{name}");
        assert!(is_terminal_file(&outside, "#define dusk\n", HEX, WIN, None), "{name}");
        assert!(!is_terminal_file(&outside, "let x = 1;", HEX, WIN, None), "{name}");
        let inside = format!("{HEX}\\{name}");
        assert!(is_terminal_file(&inside, "not a dusk file", HEX, WIN, None), "{name}");
        assert!(is_terminal_file(&inside, "", HEX, WIN, None), "{name}");
    }
}

#[test]
fn only_the_top_of_a_file_is_looked_at() {
    let blanks = " ".repeat(2000);
    // On the line that fits
    assert!(is_terminal_file("x", &format!("{blanks}\n#define dusk"), HEX, WIN, None));
    // Past the first 2048 characters
    let far = format!("{}\n#define dusk", "/".repeat(2047));
    assert!(!is_terminal_file("x", &far, HEX, WIN, None), "the comment line fills the top");
    let comment = format!("//{}", " ".repeat(2046));
    assert!(!is_terminal_file("x", &format!("{comment}\n#define dusk"), HEX, WIN, None));
    assert!(is_terminal_file("x", &format!("{}\n#define dusk", &comment[..2000]), HEX, WIN, None));
    // The head is counted in UTF-16 units, as C# counts characters
    let wide = "😀".repeat(1024);
    assert_eq!(head_of(&wide).chars().count(), 1024);
    assert_eq!(head_of(&format!("{wide}x")).chars().count(), 1024);
    assert_eq!(head_of("short"), "short");
    assert_eq!(head_of(&"a".repeat(3000)).len(), 2048);
}

#[test]
fn the_top_of_a_file_is_read_by_its_byte_order_mark() {
    assert_eq!(head_of_bytes(b"#define dusk\n"), "#define dusk\n");
    assert_eq!(head_of_bytes(b"\xef\xbb\xbf#define dusk\n"), "#define dusk\n");
    let utf16le: Vec<u8> = [0xff, 0xfe].into_iter().chain("#define dusk\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
    let utf16be: Vec<u8> = [0xfe, 0xff].into_iter().chain("#define dusk\n".encode_utf16().flat_map(u16::to_be_bytes)).collect();
    assert_eq!(head_of_bytes(&utf16le), "#define dusk\n");
    assert_eq!(head_of_bytes(&utf16be), "#define dusk\n");
    assert_eq!(head_of_bytes(b"\xff\xfd#define"), "\u{fffd}\u{fffd}#define");
    assert!(has_dusk_define(&head_of_bytes(b"\xef\xbb\xbf// mine\n#define dusk\nlet a = 1;")));
    assert_eq!(head_of_bytes(b""), "");
}

#[test]
fn a_file_is_asked_about_its_head_only_when_the_folder_did_not_decide() {
    let mut asked = Vec::new();
    let mut ask = |path: &str| {
        asked.push(path.to_owned());
        Some("#define dusk\n".to_owned())
    };
    assert!(is_terminal_path(&format!("{HEX}\\a.hor"), HEX, WIN, None, &mut ask));
    assert!(is_terminal_path("C:\\work\\a.hor", HEX, WIN, None, &mut ask));
    assert_eq!(asked, ["C:\\work\\a.hor"]);
    assert!(!is_terminal_path("C:\\work\\none.hor", HEX, WIN, None, |_| None));
    assert!(!is_terminal_path("C:\\work\\b.hor", HEX, WIN, None, |_| Some("let a = 1;".into())));
}

fn fixture(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("terminal-files");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

#[test]
fn the_head_of_a_file_on_disk_is_read_from_the_fixture_the_test_made() {
    let file = fixture("plugin.hor");
    std::fs::write(&file, "// a plugin of mine\n#define dusk\nlet plugin = {};").unwrap();
    let path = file.to_str().unwrap();
    let rules = PathRules::current();
    assert!(is_terminal_path(path, "/nowhere/at/all", rules, None, |p| terminal_files::read_head(Path::new(p))));

    std::fs::write(&file, "// a layout\n#define layout\nlet x = 1;").unwrap();
    assert!(!is_terminal_path(path, "/nowhere/at/all", rules, None, |p| terminal_files::read_head(Path::new(p))));

    // A file that isn't there, and a long file that is read only as far as the head
    assert_eq!(terminal_files::read_head(&fixture("missing.hor")), None);
    std::fs::write(&file, format!("{}#define dusk", " ".repeat(5000))).unwrap();
    let head = terminal_files::read_head(&file).unwrap();
    assert_eq!(head.len(), 2048);
    assert!(!has_dusk_define(&head));
    let _ = std::fs::remove_file(&file);
}

#[test]
fn a_file_of_the_terminal_is_beside_the_program_when_it_is_there_or_the_users() {
    let user = Path::new("/u/Hex");
    let program = Path::new("/p");
    let there = |path: &Path| path == Path::new("/p/keys.hor");
    assert_eq!(terminal_files::file_in(user, "keys.hor", Some(program), there), Path::new("/p/keys.hor"));
    assert_eq!(terminal_files::file_in(user, "settings.hor", Some(program), there), Path::new("/u/Hex/settings.hor"));
    assert_eq!(terminal_files::file_in(user, "keys.hor", None, there), Path::new("/u/Hex/keys.hor"));
    // A folder beside the program counts as there, as it does for plugins
    let folder = |path: &Path| path == Path::new("/p/plugins");
    assert_eq!(terminal_files::file_in(user, "plugins", Some(program), folder), Path::new("/p/plugins"));
    assert_eq!(
        [terminal_files::SETTINGS, terminal_files::KEYS, terminal_files::HISTORY, terminal_files::SESSIONS, terminal_files::PLUGINS, terminal_files::BESIDE],
        ["settings.hor", "keys.hor", "history.txt", "sessions.hor", "plugins", "settings"]
    );
}

#[test]
fn plugins_are_found_built_in_first_then_the_users_then_beside_the_program() {
    let built_in = Path::new("/app/plugins");
    let user = Path::new("/u/Hex");
    let program = Path::new("/p");
    let folders = terminal_files::plugin_folders(built_in, user, Some(program), |_| false);
    assert_eq!(folders, [(PathBuf::from("/app/plugins"), true), (PathBuf::from("/u/Hex/plugins"), false)]);
    let folders = terminal_files::plugin_folders(built_in, user, Some(program), |path| path == Path::new("/p/plugins"));
    assert_eq!(folders.len(), 3);
    assert_eq!(folders[2], (PathBuf::from("/p/plugins"), false));
    assert_eq!(terminal_files::plugin_folders(built_in, user, None, |_| true).len(), 2);
}

fn inputs() -> UserFolderInputs {
    UserFolderInputs {
        home: None,
        config_root: PathBuf::from("/cfg"),
        program_folder: PathBuf::from("/prog"),
        windows: false,
        mac: false,
        beside_program: false,
        user_exists: false,
        old_exists: false,
        beside_exists: false,
        beside_writable: true,
    }
}

#[test]
fn the_users_folder_is_hex_home_when_it_is_said() {
    let plan = user_folder_plan(&UserFolderInputs { home: Some("/tmp/h".into()), ..inputs() });
    assert_eq!(plan.folder, Path::new("/tmp/h"));
    assert_eq!(plan.steps, [FolderStep::Make(PathBuf::from("/tmp/h"))]);
    // An empty one is not said
    let plan = user_folder_plan(&UserFolderInputs { home: Some(String::new()), ..inputs() });
    assert_eq!(plan.folder, Path::new("/cfg/hex"));
}

#[test]
fn off_windows_the_users_folder_is_theirs_unless_one_is_beside_the_program_or_the_program_keeps_its_files_there() {
    // Linux: ~/.config/hex, made
    let plan = user_folder_plan(&inputs());
    assert_eq!(plan.folder, Path::new("/cfg/hex"));
    assert_eq!(plan.steps, [FolderStep::Make(PathBuf::from("/cfg/hex"))]);
    // macOS: Hex
    let plan = user_folder_plan(&UserFolderInputs { mac: true, ..inputs() });
    assert_eq!(plan.folder, Path::new("/cfg/Hex"));
    // Somebody made a settings folder beside it: that one, nothing to copy
    let plan = user_folder_plan(&UserFolderInputs { beside_exists: true, user_exists: true, ..inputs() });
    assert_eq!(plan.folder, Path::new("/prog/settings"));
    assert!(plan.steps.is_empty());
    // The program keeps its files beside itself and there is a user's folder: it is copied over once
    let plan = user_folder_plan(&UserFolderInputs { beside_program: true, user_exists: true, ..inputs() });
    assert_eq!(plan.folder, Path::new("/prog/settings"));
    assert_eq!(plan.steps, [FolderStep::Copy { from: PathBuf::from("/cfg/hex"), to: PathBuf::from("/prog/settings") }]);
    // Beside the program but it can't be written: the user's
    let plan = user_folder_plan(&UserFolderInputs { beside_program: true, beside_writable: false, ..inputs() });
    assert_eq!(plan.folder, Path::new("/cfg/hex"));
}

#[test]
fn on_windows_the_folder_beside_the_exe_is_the_one_unless_it_cannot_be_written() {
    let windows = UserFolderInputs { windows: true, config_root: PathBuf::from("C:/cfg"), program_folder: PathBuf::from("C:/prog"), ..inputs() };
    let plan = user_folder_plan(&windows);
    assert_eq!(plan.folder, Path::new("C:/prog/settings"));
    assert!(plan.steps.is_empty(), "nothing in AppData to bring over");
    let plan = user_folder_plan(&UserFolderInputs { user_exists: true, ..windows.clone() });
    assert_eq!(plan.steps, [FolderStep::Copy { from: PathBuf::from("C:/cfg/Hex"), to: PathBuf::from("C:/prog/settings") }]);
    // Already there: nothing is copied over what the user has put there
    let plan = user_folder_plan(&UserFolderInputs { user_exists: true, beside_exists: true, ..windows.clone() });
    assert!(plan.steps.is_empty());
    // Program Files: %AppData%\Hex
    let plan = user_folder_plan(&UserFolderInputs { beside_writable: false, ..windows });
    assert_eq!(plan.folder, Path::new("C:/cfg/Hex"));
    assert_eq!(plan.steps, [FolderStep::Make(PathBuf::from("C:/cfg/Hex"))]);
}

#[test]
fn dusks_old_folder_is_copied_to_hexs_once() {
    let old = UserFolderInputs { old_exists: true, ..inputs() };
    let plan = user_folder_plan(&old);
    assert_eq!(plan.folder, Path::new("/cfg/hex"));
    assert_eq!(
        plan.steps,
        [
            FolderStep::Copy { from: PathBuf::from("/cfg/dusk"), to: PathBuf::from("/cfg/hex") },
            FolderStep::Make(PathBuf::from("/cfg/hex"))
        ]
    );
    // The user's folder is already there: nothing is brought over
    let plan = user_folder_plan(&UserFolderInputs { user_exists: true, ..old.clone() });
    assert_eq!(plan.steps, [FolderStep::Make(PathBuf::from("/cfg/hex"))]);
    // On a Mac the old folder is Dusk, and once copied it is what a folder beside the program is copied from
    let plan = user_folder_plan(&UserFolderInputs { mac: true, beside_program: true, ..old });
    assert_eq!(plan.folder, Path::new("/prog/settings"));
    assert_eq!(
        plan.steps,
        [
            FolderStep::Copy { from: PathBuf::from("/cfg/Dusk"), to: PathBuf::from("/cfg/Hex") },
            FolderStep::Copy { from: PathBuf::from("/cfg/Hex"), to: PathBuf::from("/prog/settings") }
        ]
    );
}
