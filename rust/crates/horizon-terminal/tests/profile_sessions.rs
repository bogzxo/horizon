//! The shells a machine has, the new tab menu, and the tabs of a terminal kept and put back: the C#
//! `TerminalProfilesTests` and the session tests of `TerminalHostTests`, told what is on the machine rather than
//! looking, and with nothing started (no shell, no distribution, no command of a restored session).

use horizon_terminal::profiles::{
    Platform, Probes, ProfileCache, ProfileKind, ProfileSet, TerminalProfile, WslAnswer,
    append_wsl, discover_unix, discover_windows, parse_wsl_bytes, parse_wsl_list,
};
use horizon_terminal::sessions::{
    PanePlan, PaneRecord, Session, SessionNode, SessionPane, SessionTab, SplitPlan, TabView,
    round_ratio,
};
use horizon_terminal::split_tree::{SplitOrientation, SplitTree};
use std::collections::HashSet;

fn environment(variables: &[(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
    let variables: Vec<(&'static str, &'static str)> = variables.to_vec();
    move |name| {
        variables
            .iter()
            .find(|(each, _)| each.eq_ignore_ascii_case(name))
            .map(|(_, value)| (*value).to_owned())
    }
}

fn files(paths: &[&str]) -> impl Fn(&str) -> bool {
    let paths: HashSet<String> = paths.iter().map(|path| path.to_lowercase()).collect();
    move |path| paths.contains(&path.to_lowercase())
}

fn ids(profiles: &[TerminalProfile]) -> Vec<&str> {
    profiles.iter().map(|profile| profile.id.as_str()).collect()
}

/// What `wsl -l -q` writes down a pipe: UTF-16 with a byte order mark.
fn utf16(text: &str) -> Vec<u8> {
    let mut raw = vec![0xff, 0xfe];
    for unit in text.encode_utf16() {
        raw.extend_from_slice(&unit.to_le_bytes());
    }
    raw
}

// ----- Profiles ------------------------------------------------------------------------------------------------------

#[test]
fn windows_finds_pwsh_git_bash_and_the_wsl_distributions_when_they_are_there() {
    let exists = files(&[
        r"C:\Program Files\PowerShell\7\pwsh.exe",
        r"C:\Program Files\Git\bin\bash.exe",
        r"C:\Windows\System32\wsl.exe",
    ]);
    let found = discover_windows(
        &exists,
        &environment(&[
            ("ProgramFiles", r"C:\Program Files"),
            ("SystemRoot", r"C:\Windows"),
            ("PATH", r"C:\Windows"),
        ]),
        || Some(b"Ubuntu\r\nDebian\r\n".to_vec()),
    );

    assert_eq!(
        [
            "pwsh",
            "powershell",
            "cmd",
            "git_bash",
            "wsl:Ubuntu",
            "wsl:Debian"
        ],
        ids(&found).as_slice()
    );
    assert_eq!("wsl.exe -d Ubuntu", found[4].command);
    assert_eq!("terminal-linux", found[4].icon);
    // Git Bash's login flags are the profile's own
    assert_eq!(
        "\"C:\\Program Files\\Git\\bin\\bash.exe\" --login -i",
        found[3].command
    );
    assert_eq!("pwsh.exe -NoLogo", found[0].command);
    assert_eq!("terminal-powershell", found[0].icon);
}

#[test]
fn windows_without_any_of_them_is_the_two_that_always_are() {
    let found = discover_windows(&|_| false, &|_| None, || None);

    assert_eq!(["powershell", "cmd"], ids(&found).as_slice());
    assert!(found.iter().all(|p| p.kind == ProfileKind::Shell));
}

#[test]
fn pwsh_is_found_on_the_path_and_git_in_the_other_places_it_is_installed() {
    let found = discover_windows(
        &files(&[
            r"D:\tools\pwsh.exe",
            r"C:\Users\me\AppData\Local\Programs\Git\bin\bash.exe",
        ]),
        &environment(&[
            ("PATH", r#"C:\Windows; "D:\tools" ;;"#),
            ("LocalAppData", r"C:\Users\me\AppData\Local"),
        ]),
        || None,
    );
    assert_eq!(
        ["pwsh", "powershell", "cmd", "git_bash"],
        ids(&found).as_slice()
    );
    assert!(found[3].command.contains(r"Programs\Git\bin\bash.exe"));

    let x86 = discover_windows(
        &files(&[r"C:\Program Files (x86)\Git\bin\bash.exe"]),
        &|_| None,
        || None,
    );
    assert_eq!(["powershell", "cmd", "git_bash"], ids(&x86).as_slice());
}

#[test]
fn wsl_is_only_asked_for_its_list_when_it_is_installed() {
    let mut asked = false;
    let found = discover_windows(&|_| false, &|_| None, || {
        asked = true;
        Some(b"Ubuntu\n".to_vec())
    });
    assert!(!asked, "no wsl.exe, nothing to ask");
    assert_eq!(["powershell", "cmd"], ids(&found).as_slice());
}

#[test]
fn the_wsl_list_is_read_whether_it_came_as_utf16_or_not() {
    let raw = utf16("Ubuntu-22.04\r\ndocker-desktop\r\n\r\nArch\r\n");
    assert_eq!(
        ["Ubuntu-22.04", "Arch"],
        parse_wsl_bytes(Some(&raw)).as_slice()
    );
    assert_eq!(["Ubuntu"], parse_wsl_bytes(Some(b"Ubuntu\n")).as_slice());
    assert!(parse_wsl_bytes(None).is_empty());
    assert!(parse_wsl_bytes(Some(b"")).is_empty());

    // As the C# reads it, a char to a byte
    let as_read: String = raw.iter().map(|b| char::from(*b)).collect();
    assert_eq!(
        ["Ubuntu-22.04", "Arch"],
        parse_wsl_list(Some(&as_read)).as_slice()
    );
    assert_eq!(["Ubuntu"], parse_wsl_list(Some("Ubuntu\n")).as_slice());
    assert!(parse_wsl_list(None).is_empty());
    assert!(parse_wsl_list(Some("")).is_empty());

    // A name with a docker prefix, any case, and names wsl would not allow
    assert_eq!(
        ["Ubuntu_2", "Debian.1"],
        parse_wsl_bytes(Some(
            b"Docker-Desktop-data\r\nUbuntu_2\r\nbad name\r\nDebian.1\r\n"
        ))
        .as_slice()
    );
}

#[test]
fn a_wsl_without_distributions_gives_no_profiles() {
    let none = "Windows Subsystem for Linux has no installed distributions.\r\nUse 'wsl.exe --list --online' to list available distributions\r\nand 'wsl.exe --install <Distro>' to install.\r\n";
    assert!(parse_wsl_bytes(Some(&utf16(none))).is_empty());
    assert!(
        parse_wsl_bytes(Some(
            b"Windows Subsystem for Linux has no installed distributions.\r\nDistributions can be installed by visiting the Microsoft Store:\r\nhttps://aka.ms/wslstore\r\n"
        ))
        .is_empty()
    );
}

#[test]
fn unix_lists_the_login_shell_first_and_the_rest_that_exist() {
    let found = discover_unix(
        &files(&["/bin/zsh", "/usr/bin/bash", "/opt/homebrew/bin/fish"]),
        &environment(&[("SHELL", "/bin/zsh")]),
    );
    assert_eq!(["zsh", "bash", "fish"], ids(&found).as_slice());
    assert_eq!("/bin/zsh", found[0].command);
    assert_eq!("terminal-bash", found[0].icon);
    assert_eq!("/usr/bin/bash", found[1].command);
    assert_eq!("terminal", found[2].icon);

    // No login shell named: what is there; the one named by a path is not listed twice
    let found = discover_unix(&files(&["/bin/bash", "/usr/bin/bash"]), &|_| None);
    assert_eq!(["bash"], ids(&found).as_slice());
    assert_eq!("/bin/bash", found[0].command);
    let found = discover_unix(
        &files(&["/usr/local/bin/fish"]),
        &environment(&[("SHELL", "/usr/local/bin/fish")]),
    );
    assert_eq!(["fish"], ids(&found).as_slice());
    assert!(discover_unix(&|_| false, &environment(&[("SHELL", "")])).is_empty());
}

#[test]
fn a_profile_gets_an_id_out_of_its_name_when_none_is_given() {
    let profile = TerminalProfile::new("Git Bash", "bash.exe");
    assert_eq!("git_bash", profile.id);
    assert_eq!("terminal", profile.icon);
    assert_eq!("Git Bash", profile.to_string());
    assert_eq!(ProfileKind::Shell, profile.kind);
    assert!(profile.working_directory.is_none());
    assert_eq!("mine", profile.with_id("mine").id);
}

#[test]
fn a_cache_lists_native_shells_at_once_and_merges_the_distributions_when_wsl_answers() {
    let exists = files(&[r"C:\Windows\System32\wsl.exe"]);
    let env = environment(&[("SystemRoot", r"C:\Windows"), ("PATH", r"C:\Windows")]);
    let probes = Probes {
        exists: &exists,
        environment: &env,
    };
    let mut cache = ProfileCache::new();

    let first = cache.discover(Platform::Windows, &probes, &WslAnswer::Pending);
    assert_eq!(["powershell", "cmd"], ids(&first).as_slice());
    assert_eq!(0, cache.version());

    let answered = WslAnswer::Answered(Some(utf16("Ubuntu\r\nDebian\r\n")));
    let second = cache.discover(Platform::Windows, &probes, &answered);
    assert_eq!(
        ["powershell", "cmd", "wsl:Ubuntu", "wsl:Debian"],
        ids(&second).as_slice()
    );
    assert_eq!(1, cache.version());

    // Said again, nothing is added and the version stays
    let third = cache.discover(Platform::Windows, &probes, &answered);
    assert_eq!(second, third);
    assert_eq!(1, cache.version());

    // A PATH that changed is looked at again, a cleared cache too
    let other = environment(&[("SystemRoot", r"C:\Windows"), ("PATH", r"C:\Other")]);
    let moved = Probes {
        exists: &exists,
        environment: &other,
    };
    assert_eq!(
        ["powershell", "cmd", "wsl:Ubuntu", "wsl:Debian"],
        ids(&cache.discover(Platform::Windows, &moved, &answered)).as_slice()
    );
    cache.invalidate();
    assert_eq!(
        ["powershell", "cmd"],
        ids(&cache.discover(Platform::Windows, &moved, &WslAnswer::Pending)).as_slice()
    );

    // An answer that comes while nothing is discovering is merged and counted
    let before = cache.version();
    assert!(cache.merge_wsl(&moved, Some(b"Arch\n")));
    assert_eq!(before + 1, cache.version());
    assert!(!cache.merge_wsl(&moved, Some(b"Arch\n")), "merged once");
    assert!(
        cache
            .discover(Platform::Windows, &moved, &WslAnswer::Pending)
            .iter()
            .any(|p| p.id == "wsl:Arch")
    );

    // Unix has nothing to wait for
    let unix_env = environment(&[("SHELL", "/bin/zsh")]);
    let mut unix = ProfileCache::new();
    let found = unix.discover(
        Platform::Unix,
        &Probes {
            exists: &|_| false,
            environment: &unix_env,
        },
        &WslAnswer::Pending,
    );
    assert_eq!(["zsh"], ids(&found).as_slice());
    assert_eq!(0, unix.version());
}

#[test]
fn distributions_are_added_by_id_whatever_the_case() {
    let mut target = vec![TerminalProfile::new("Ubuntu", "x").with_id("wsl:ubuntu")];
    assert!(append_wsl(
        &mut target,
        vec!["Ubuntu".to_owned(), "Debian".to_owned()]
    ));
    assert_eq!(["wsl:ubuntu", "wsl:Debian"], ids(&target).as_slice());
    assert!(!append_wsl(&mut target, vec!["DEBIAN".to_owned()]));
}

// ----- The list a panel keeps and its menu ---------------------------------------------------------------------------

/// A profile the application runs itself, with no process behind it.
fn embedded() -> TerminalProfile {
    TerminalProfile::new("Notes", "").with_kind(ProfileKind::Embedded)
}

#[test]
fn the_profile_list_finds_by_id_or_name_merges_discovered_ones_and_makes_the_menu() {
    let mut set = ProfileSet::new();
    assert!(set.usual().is_none());
    assert!(set.menu().is_empty());
    assert!(!set.shows_picker());

    assert!(set.add(TerminalProfile::new("Mine", "mine").with_icon("terminal-cmd")));
    assert!(
        !set.add(TerminalProfile::new("Other", "x").with_id("MINE")),
        "an id once"
    );
    assert!(set.add(embedded()));
    assert!(!set.add(embedded()));
    assert_eq!(ProfileKind::Embedded, set.profiles()[1].kind);

    // Discovered ones go in after the shells and before the embedded ones, in the order found
    let discovered = vec![
        TerminalProfile::new("PowerShell", "pwsh").with_id("pwsh"),
        TerminalProfile::new("Mine again", "x").with_id("mine"),
        TerminalProfile::new("Ubuntu", "wsl.exe -d Ubuntu").with_id("wsl:Ubuntu"),
        TerminalProfile::new("Zsh", "/bin/zsh").with_id("zsh"),
    ];
    assert_eq!(2, set.merge_discovered(discovered.clone(), false));
    assert_eq!(
        ["mine", "pwsh", "zsh", "notes"],
        ids(set.profiles()).as_slice()
    );
    assert_eq!(1, set.merge_discovered(discovered, true));
    assert_eq!("wsl:Ubuntu", set.profiles()[3].id);
    assert_eq!("notes", set.profiles()[4].id);

    assert_eq!(
        Some("pwsh"),
        set.profile_called("PWSH").map(|p| p.id.as_str())
    );
    assert_eq!(
        Some("pwsh"),
        set.profile_called("powershell").map(|p| p.id.as_str())
    );
    assert!(set.profile_called("").is_none());
    assert!(set.profile_called("gone").is_none());

    assert_eq!("mine", set.usual().unwrap().id);
    set.set_default(Some("zsh"));
    assert_eq!("zsh", set.usual().unwrap().id);
    set.set_default(Some("gone"));
    assert_eq!(
        "mine",
        set.usual().unwrap().id,
        "a profile nobody has is no choice"
    );
    set.set_default(None);

    assert!(set.shows_picker());
    let menu = set.menu();
    assert_eq!(set.len(), menu.len());
    assert_eq!("Mine", menu[0].label);
    assert_eq!("terminal-cmd", menu[0].icon);
    assert_eq!("mine", menu[0].id);
    assert_eq!("terminal", menu.last().unwrap().icon, "the one a profile has that names none");
}

// ----- Looking at the real machine, which only ever runs what a program asks ----------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
mod machine {
    use horizon_terminal::profiles::WslAnswer;
    use horizon_terminal::profiles::machine::{WslPrefetch, ask, environment, exists};
    use std::time::{Duration, Instant};

    #[test]
    fn a_program_that_is_not_there_is_not_started_and_answers_nothing() {
        assert_eq!(
            None,
            ask(
                "horizon-no-such-program-for-a-test",
                &[],
                Duration::from_millis(200)
            )
        );
        assert!(!exists("/horizon/no/such/file/for/a/test"));
        assert_eq!(None, environment("HORIZON_NO_SUCH_VARIABLE_FOR_A_TEST"));
    }

    #[test]
    fn a_prefetch_answers_on_its_own_thread_with_what_it_was_told_to_ask() {
        let prefetch = WslPrefetch::start_with(|| Some(b"Ubuntu\n".to_vec()));
        let started = Instant::now();
        loop {
            if let WslAnswer::Answered(answer) = prefetch.answer() {
                assert_eq!(Some(b"Ubuntu\n".to_vec()), answer);
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(5), "it answers");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

// ----- Sessions -------------------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
struct Pane {
    profile: Option<String>,
    folder: Option<String>,
    name: Option<String>,
}

fn pane(profile: &str, folder: &str) -> Pane {
    Pane {
        profile: Some(profile.to_owned()),
        folder: Some(folder.to_owned()),
        name: None,
    }
}

impl SessionPane for Pane {
    fn profile_id(&self) -> Option<&str> {
        self.profile.as_deref()
    }
    fn working_directory(&self) -> Option<&str> {
        self.folder.as_deref()
    }
    fn pane_name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

fn tab_of(pane: Pane) -> SplitTree<Pane> {
    let mut tree = SplitTree::new();
    tree.add(pane);
    tree
}

fn views<'a>(
    tabs: &'a [(Option<&'a str>, SplitTree<Pane>)],
) -> impl Iterator<Item = TabView<'a, Pane>> {
    tabs.iter().map(|(renamed, tree)| TabView {
        renamed: *renamed,
        tree,
    })
}

#[test]
fn a_snapshot_matches_every_persisted_tab_and_pane_field() {
    let folder = std::env::temp_dir().to_string_lossy().into_owned();
    let mut tabs = vec![(None, tab_of(pane("shell", &folder)))];
    let mut saved = Session::capture(Some(0), views(&tabs));
    assert!(saved.matches(Some(0), views(&tabs)));

    tabs[0].0 = Some("renamed");
    assert!(!saved.matches(Some(0), views(&tabs)));
    tabs[0].0 = None;
    assert!(saved.matches(Some(0), views(&tabs)));

    let leaf = tabs[0].1.root().unwrap();
    tabs[0].1.content_mut(leaf).unwrap().name = Some("named".to_owned());
    assert!(!saved.matches(Some(0), views(&tabs)));
    tabs[0].1.content_mut(leaf).unwrap().name = None;
    tabs[0].1.content_mut(leaf).unwrap().profile = Some("other".to_owned());
    assert!(!saved.matches(Some(0), views(&tabs)));
    tabs[0].1.content_mut(leaf).unwrap().profile = Some("shell".to_owned());
    tabs[0].1.content_mut(leaf).unwrap().folder = Some("/tmp/session-folder".to_owned());
    assert!(
        !saved.matches(Some(0), views(&tabs)),
        "the folder the shell said"
    );
    saved = Session::capture(Some(0), views(&tabs));

    // A split, its ratio written to three decimals
    let first = tabs[0].1.root().unwrap();
    tabs[0]
        .1
        .split(
            first,
            SplitOrientation::Horizontal,
            pane("shell", "/tmp"),
            false,
            0.5,
        )
        .unwrap();
    assert!(!saved.matches(Some(0), views(&tabs)));
    saved = Session::capture(Some(0), views(&tabs));
    let root = tabs[0].1.root().unwrap();
    tabs[0].1.set_ratio(root, 0.5004);
    assert!(
        saved.matches(Some(0), views(&tabs)),
        "the writer rounds ratios to three decimals"
    );
    tabs[0].1.set_ratio(root, 0.501);
    assert!(!saved.matches(Some(0), views(&tabs)));
    tabs[0].1.set_ratio(root, 0.5);
    saved = Session::capture(Some(0), views(&tabs));

    // Another way of splitting, another tab, another current one
    let mut changed = tabs[0].1.clone();
    let root = changed.root().unwrap();
    assert_eq!(
        Some(SplitOrientation::Horizontal),
        changed.orientation(root)
    );
    tabs.push((None, tab_of(pane("other", &folder))));
    assert!(!saved.matches(Some(0), views(&tabs)));
    saved = Session::capture(Some(1), views(&tabs));
    assert!(saved.matches(Some(1), views(&tabs)));
    assert!(
        !saved.matches(Some(0), views(&tabs)),
        "the selected tab persists"
    );

    // An empty tab is not kept, and a panel with none selected is the first
    tabs.push((None, SplitTree::new()));
    assert!(saved.matches(Some(1), views(&tabs)));
    assert_eq!(2, Session::capture(None, views(&tabs)).tabs.len());
    assert_eq!(0, Session::capture(None, views(&tabs)).current);
    changed.set_ratio(root, 0.25);
}

#[test]
fn a_folder_is_kept_with_forward_slashes_and_compared_that_way() {
    let tabs = vec![(None, tab_of(pane("cmd", r"C:\Users\me")))];
    let saved = Session::capture(Some(0), views(&tabs));
    let SessionNode::Pane(record) = &saved.tabs[0].tree else {
        panic!("a pane");
    };
    assert_eq!("C:/Users/me", record.folder);
    assert!(saved.matches(Some(0), views(&tabs)));

    let none = vec![(None, tab_of(Pane::default()))];
    let kept = Session::capture(Some(0), views(&none));
    assert_eq!(SessionNode::Pane(PaneRecord::default()), kept.tabs[0].tree);
    assert!(kept.matches(Some(0), views(&none)));
    assert!(!kept.matches(Some(0), views(&tabs)));
}

#[test]
fn ratios_are_rounded_to_three_decimals_the_way_they_are_written() {
    assert_eq!(0.5, round_ratio(0.5004));
    assert_eq!(0.501, round_ratio(0.501));
    assert_eq!(0.333, round_ratio(1.0 / 3.0));
}

fn a_session() -> Session {
    let left = SessionNode::Pane(PaneRecord {
        profile: "cmd".to_owned(),
        folder: "C:/".to_owned(),
        name: None,
    });
    let right = SessionNode::Pane(PaneRecord {
        profile: "pwsh".to_owned(),
        folder: String::new(),
        name: Some("build".to_owned()),
    });
    Session {
        current: 1,
        tabs: vec![
            SessionTab {
                title: String::new(),
                tree: SessionNode::Pane(PaneRecord {
                    profile: "zsh".to_owned(),
                    folder: "/home/me".to_owned(),
                    name: None,
                }),
            },
            SessionTab {
                title: "work".to_owned(),
                tree: SessionNode::Split {
                    orientation: SplitOrientation::Vertical,
                    ratio: 0.3,
                    first: Box::new(left),
                    second: Box::new(right),
                },
            },
        ],
    }
}

#[test]
fn a_restoration_is_a_plan_with_the_profiles_the_program_has_and_the_folders_that_exist() {
    let have = |id: &str| match id {
        "cmd" => Some("cmd".to_owned()),
        "PWSH" => Some("pwsh".to_owned()),
        _ => None,
    };
    let there = |folder: &str| folder == "C:/";
    let plan = a_session().restoration(&have, &there).unwrap();

    assert_eq!(1, plan.current);
    assert_eq!(2, plan.tabs.len());
    // A profile that is not there any more is the usual one, a folder that is gone is the panel's own
    assert_eq!(
        SplitPlan::Pane(PanePlan {
            profile: None,
            folder: None,
            name: None
        }),
        plan.tabs[0].tree
    );
    assert_eq!(None, plan.tabs[0].title);
    assert_eq!(Some("work".to_owned()), plan.tabs[1].title);
    let SplitPlan::Split {
        orientation,
        ratio,
        first,
        second,
    } = &plan.tabs[1].tree
    else {
        panic!("a split");
    };
    assert_eq!(SplitOrientation::Vertical, *orientation);
    assert_eq!(0.3, *ratio);
    assert_eq!(
        &SplitPlan::Pane(PanePlan {
            profile: Some("cmd".to_owned()),
            folder: Some("C:/".to_owned()),
            name: None
        }),
        first.as_ref()
    );
    assert_eq!(
        &SplitPlan::Pane(PanePlan {
            profile: None,
            folder: None,
            name: Some("build".to_owned())
        }),
        second.as_ref()
    );
}

#[test]
fn a_restoration_clamps_the_current_tab_and_the_edges_and_has_nothing_without_tabs() {
    let mut session = a_session();
    session.current = 9;
    let plan = session.restoration(&|_| None, &|_| false).unwrap();
    assert_eq!(1, plan.current);

    if let SessionNode::Split { ratio, .. } = &mut session.tabs[1].tree {
        *ratio = 0.99;
    }
    let plan = session.restoration(&|_| None, &|_| false).unwrap();
    match &plan.tabs[1].tree {
        SplitPlan::Split { ratio, .. } => assert_eq!(0.95, *ratio),
        other => panic!("{other:?}"),
    }
    if let SessionNode::Split { ratio, .. } = &mut session.tabs[1].tree {
        *ratio = 0.0;
    }
    match &session.restoration(&|_| None, &|_| false).unwrap().tabs[1].tree {
        SplitPlan::Split { ratio, .. } => assert_eq!(0.05, *ratio),
        other => panic!("{other:?}"),
    }

    assert!(
        Session::default()
            .restoration(&|_| None, &|_| false)
            .is_none()
    );
    assert_eq!(
        "cmd",
        a_session().tabs[1].tree.first_pane().profile,
        "a tab starts as its top left pane"
    );
}

#[cfg(feature = "hidl")]
mod hidl {
    use super::*;
    use horizon_hidl::Value;

    #[test]
    fn a_sessions_file_reads_back_as_the_object_it_declares() {
        let session = Session::read(
            "#define dusk\nlet session = { current: 1, tabs: [{ title: \"\", tree: { split: \"right\", ratio: 0.3, first: { profile: \"cmd\", folder: \"C:/\" }, second: { profile: \"pwsh\", folder: \"\" } } }] };",
        )
        .expect("a session");
        assert_eq!(1, session.current);
        assert_eq!(1, session.tabs.len());
        let SessionNode::Split {
            orientation,
            ratio,
            first,
            second,
        } = &session.tabs[0].tree
        else {
            panic!("a split");
        };
        assert_eq!(SplitOrientation::Horizontal, *orientation);
        assert!((ratio - 0.3).abs() < 1e-6);
        assert_eq!("cmd", first.first_pane().profile);
        assert_eq!("pwsh", second.first_pane().profile);

        assert!(Session::read("broken {{").is_none());
        assert!(Session::read("let other = 1;").is_none());
        assert!(Session::read("let session = 3;").is_none());
        assert!(Session::read("let session = {current: 1 + 2};").is_none());
        assert!(Session::read("let extra = 1; let session = {};").is_none());
        // A file cannot call the host, and a call in it is a mistake, not an effect
        assert!(Session::read("let session = launch(\"cmd\");").is_none());
    }

    #[test]
    fn a_session_is_written_and_read_back_the_same() {
        let session = a_session();
        let text = session.write();
        assert!(text.starts_with("// The tabs that were open when the terminal last closed"));
        assert!(text.contains("#define dusk\n"));
        assert!(text.contains("let session = "));
        let back = Session::read(&text).expect("reads");
        assert_eq!(session.current, back.current);
        assert_eq!(session.tabs.len(), back.tabs.len());
        for (a, b) in session.tabs.iter().zip(&back.tabs) {
            assert_eq!(a.title, b.title);
            match (&a.tree, &b.tree) {
                (SessionNode::Pane(x), SessionNode::Pane(y)) => assert_eq!(x, y),
                (
                    SessionNode::Split {
                        orientation: o1,
                        ratio: r1,
                        first: f1,
                        second: s1,
                    },
                    SessionNode::Split {
                        orientation: o2,
                        ratio: r2,
                        first: f2,
                        second: s2,
                    },
                ) => {
                    assert_eq!(o1, o2);
                    assert!((r1 - r2).abs() < 1e-6);
                    assert_eq!(f1, f2);
                    assert_eq!(s1, s2);
                }
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(text, back.write(), "written the same again");
        assert_eq!(session.object(), back.object());
    }

    #[test]
    fn a_pane_is_written_with_its_name_only_when_it_has_one() {
        let value = a_session().to_value();
        let tabs = match value.get("tabs") {
            Some(Value::Array(tabs)) => tabs,
            other => panic!("{other:?}"),
        };
        let tree = tabs[1].get("tree").unwrap();
        assert!(tree.get("first").unwrap().get("name").is_none());
        assert_eq!(
            Some(&Value::String("build".to_owned())),
            tree.get("second").unwrap().get("name")
        );
        assert_eq!(Some(&Value::String("down".to_owned())), tree.get("split"));
    }

    #[test]
    fn a_split_that_is_missing_a_half_is_the_pane_at_the_left_as_the_c_sharp_puts_it_back() {
        let value = horizon_hidl::parse(
            "let session = { current: -3, tabs: [\
                { title: \"a\", tree: { split: \"right\", name: \"ignored\", first: { profile: \"cmd\", folder: \"C:/\", name: \"left\" } } },\
                { title: \"b\", tree: { split: \"down\", profile: \"zsh\" } },\
                { title: \"c\", tree: { profile: \"fish\", name: \"kept\" } },\
                { title: \"d\" },\
                7,\
                { title: \"e\", tree: 3 }\
            ] };",
        )
        .expect("parses");
        // `parse` gives what the last statement came to: the session itself
        let session = Session::from_value(&value).expect("a session");
        assert_eq!(0, session.current, "a negative current is the first tab");
        assert_eq!(
            3,
            session.tabs.len(),
            "tabs with no tree object are left out"
        );
        let named = |tab: &SessionTab| match &tab.tree {
            SessionNode::Pane(record) => record.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!("cmd", named(&session.tabs[0]).profile);
        assert_eq!(
            None,
            named(&session.tabs[0]).name,
            "a node that says split is not named"
        );
        assert_eq!("zsh", named(&session.tabs[1]).profile);
        assert_eq!(Some("kept".to_owned()), named(&session.tabs[2]).name);
        assert!(Session::from_value(&Value::Number(1.0)).is_none());
        assert!(
            Session::from_value(&Value::Object(Vec::new()))
                .unwrap()
                .tabs
                .is_empty()
        );
    }

    #[test]
    fn a_session_with_no_ratio_splits_in_halves() {
        let value = horizon_hidl::parse(
            "let session = { tabs: [{ title: \"\", tree: { split: \"right\", first: { profile: \"a\" }, second: { profile: \"b\" } } }] };",
        )
        .expect("parses");
        let session = Session::from_value(&value).expect("a session");
        match &session.tabs[0].tree {
            SessionNode::Split { ratio, .. } => assert_eq!(0.5, *ratio),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn trusted_profiles_keep_quoted_arguments_and_reject_embedded_commands() {
    let profile = TerminalProfile::new(
        "Git Bash",
        r#""C:\Program Files\Git\bash.exe" --login -i "" 'two words'"#,
    )
    .with_working_directory("/home");
    let cfg = profile.process_config(Some("/here")).unwrap();
    assert_eq!(cfg.command, r"C:\Program Files\Git\bash.exe");
    assert_eq!(cfg.args, ["--login", "-i", "", "two words"]);
    assert_eq!(cfg.cwd.as_deref(), Some(std::path::Path::new("/here")));
    assert_eq!(
        horizon_terminal::profiles::wsl_profile("Ubuntu Work")
            .process_config(None)
            .unwrap()
            .args,
        ["-d", "Ubuntu Work"]
    );
    assert!(embedded().process_config(None).is_err());
    assert!(
        TerminalProfile::new("bad", "\"open")
            .process_config(None)
            .is_err()
    );
}
