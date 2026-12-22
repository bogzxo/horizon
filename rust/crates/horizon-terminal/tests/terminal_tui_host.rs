//! Real host-adapter verification for shipped `TerminalTui` workflows (`files.hor`, `git.hor`,
//! `processes.hor`) using [`LocalTuiHost`] with explicit capability opt-ins.
//!
//! All filesystem and git fixtures live in fresh scratch directories under `CARGO_TARGET_TMPDIR`.
//! One disposable initial local commit (synthetic `Test <test@invalid>`, no signing, empty hooks,
//! no remote/network, inherited `GIT_*` removed) is created inside `CARGO_TARGET_TMPDIR` solely to
//! exercise `git.hor` log inspection (`git show --stat`) and unstaging (`git restore --staged`).
//! No user profiles, credentials, workspace git state, shells, or other OS processes are accessed.
#![cfg(feature = "hidl")]

use horizon_terminal::Terminal;
use horizon_terminal::program::{ProgramOutput, TerminalProgram};
use horizon_terminal::tui::{
    LocalTuiHost, PorcelainChange, TerminalTui, TuiHost, parse_porcelain_status,
};

const COLUMNS: usize = 80;
const ROWS: usize = 24;

struct Pane {
    terminal: Terminal,
    out: ProgramOutput,
    program: TerminalTui,
    exit: Option<i32>,
}

impl Pane {
    fn start(program: TerminalTui) -> Self {
        Self::start_sized(program, COLUMNS, ROWS)
    }

    fn start_sized(program: TerminalTui, columns: usize, rows: usize) -> Self {
        let mut pane = Self {
            terminal: Terminal::new(columns, rows),
            out: ProgramOutput::new(),
            program,
            exit: None,
        };
        pane.program.attach(&mut pane.out, columns, rows);
        pane.pump();
        pane
    }

    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    fn input(&mut self, text: &str) {
        self.program.input(text.as_bytes(), &mut self.out);
        self.pump();
    }

    fn pump(&mut self) {
        let bytes = self.out.take_bytes();
        self.terminal.feed(&bytes);
        if let Some(code) = self.out.take_exit() {
            self.exit = Some(code);
        }
    }

    fn screen(&self) -> String {
        self.program.screen_text()
    }
}

#[test]
fn default_local_host_denies_all_capabilities() {
    let mut host = LocalTuiHost::new("nonexistent-scratch-root");
    assert!(host.files(".").is_empty());
    assert!(host.processes().is_empty());
    assert!(!host.kill(1));
    assert!(!host.kill(u32::MAX));
    let run = host.run(
        "git",
        &["status".to_owned(), "--porcelain=v1".to_owned(), "-b".to_owned()],
        None,
    );
    assert_eq!(run.code, -1);
    assert!(run.output.is_empty());
    assert!(!run.errors.is_empty());

    let script = r#"
let res = "";
func on_start(tui) {
    let f = tui.files(tui.folder());
    let p = tui.processes();
    let r = tui.run("git", ["status", "--porcelain=v1", "-b"], tui.folder());
    let k = tui.kill(1);
    res = `f={f.count} p={p.count} c={r.code} k={k}`;
}
func draw(tui) {
    tui.clear();
    tui.write(0, 0, res);
}
"#;
    let pane = Pane::start(TerminalTui::new(
        "deny_check",
        script,
        LocalTuiHost::new("nonexistent-scratch-root"),
    ));
    assert!(pane.program.failed().is_none(), "{:?}", pane.program.failed());
    assert!(
        pane.screen().contains("f=0 p=0 c=-1 k=false"),
        "{}",
        pane.screen()
    );
}

#[test]
fn parse_porcelain_status_decodes_quotes_escapes_unicode_tabs_dashes_and_renames() {
    let sample = concat!(
        "## main\n",
        "?? -dash.txt\n",
        "?? --opt.txt\n",
        "?? \"my notes.txt\"\n",
        "?? \"a\\\"b.txt\"\n",
        "?? \"dir\\\\file.txt\"\n",
        "?? \"a\\tb.txt\"\n",
        "?? \"caf\\303\\251.txt\"\n",
        "?? 日本語.txt\n",
        "?? foo\"bar.txt\n",
        "?? \"a -> b.txt\"\n",
        "?? \"unterminated\n",
        "R  old.txt -> new.txt\n",
        "R  \"old name.txt\" -> \"new \\\"quoted\\\".txt\"\n",
        "C  \"a\\tb\" -> \"c -> d.txt\"\n",
    );
    let status = parse_porcelain_status(sample);
    assert_eq!(status.branch, "main");
    let expected = vec![
        PorcelainChange { staged: '?', changed: '?', path: "-dash.txt".to_owned(), from: None },
        PorcelainChange { staged: '?', changed: '?', path: "--opt.txt".to_owned(), from: None },
        PorcelainChange { staged: '?', changed: '?', path: "my notes.txt".to_owned(), from: None },
        PorcelainChange { staged: '?', changed: '?', path: "a\"b.txt".to_owned(), from: None },
        PorcelainChange { staged: '?', changed: '?', path: "dir\\file.txt".to_owned(), from: None },
        PorcelainChange { staged: '?', changed: '?', path: "a\tb.txt".to_owned(), from: None },
        PorcelainChange { staged: '?', changed: '?', path: "café.txt".to_owned(), from: None },
        PorcelainChange { staged: '?', changed: '?', path: "日本語.txt".to_owned(), from: None },
        PorcelainChange { staged: '?', changed: '?', path: "foo\"bar.txt".to_owned(), from: None },
        PorcelainChange { staged: '?', changed: '?', path: "a -> b.txt".to_owned(), from: None },
        PorcelainChange { staged: '?', changed: '?', path: "\"unterminated".to_owned(), from: None },
        PorcelainChange { staged: 'R', changed: ' ', path: "new.txt".to_owned(), from: Some("old.txt".to_owned()) },
        PorcelainChange { staged: 'R', changed: ' ', path: "new \"quoted\".txt".to_owned(), from: Some("old name.txt".to_owned()) },
        PorcelainChange { staged: 'C', changed: ' ', path: "c -> d.txt".to_owned(), from: Some("a\tb".to_owned()) },
    ];
    assert_eq!(status.changes, expected);
}

#[cfg(not(target_arch = "wasm32"))]
mod native_host {
    use super::*;
    use std::cell::RefCell;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use horizon_terminal::tui::{GitHostConfig, TuiProcess, self_process_entry};

    static NEXT_ID: AtomicU64 = AtomicU64::new(1);

    const SCRUB_GIT_VARS: &[&str] = &[
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_PREFIX",
        "GIT_NAMESPACE",
        "GIT_EXEC_PATH",
        "GIT_CEILING_DIRECTORIES",
        "GIT_CONFIG",
        "GIT_CONFIG_PARAMETERS",
        "GIT_SSH",
        "GIT_SSH_COMMAND",
        "GIT_EXTERNAL_DIFF",
        "GIT_PAGER",
        "GIT_EDITOR",
    ];

    struct Scratch {
        dir: PathBuf,
    }

    impl Scratch {
        fn new(label: &str) -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let tmp_root = Path::new(env!("CARGO_TARGET_TMPDIR"));
            let dir = tmp_root
                .join("terminal-tui-host")
                .join(format!("{label}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create scratch dir");
            let canon_root = fs::canonicalize(tmp_root).expect("canonicalize tmp root");
            let canon_dir = fs::canonicalize(&dir).expect("canonicalize scratch dir");
            assert!(
                canon_dir.starts_with(&canon_root),
                "scratch dir {} must stay under {}",
                canon_dir.display(),
                canon_root.display()
            );
            Self { dir }
        }

        fn path(&self) -> &Path {
            &self.dir
        }

        fn home(&self) -> PathBuf {
            let home = self.dir.join("child-home");
            fs::create_dir_all(&home).expect("create isolated child home");
            home
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn find_git() -> Option<PathBuf> {
        let name = if cfg!(windows) { "git.exe" } else { "git" };
        let path_var = std::env::var_os("PATH")?;
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }

    fn git_isolated(git_exe: &Path, repo: &Path, scratch_home: &Path, empty_hooks: &Path) -> Command {
        let null_dev = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let mut cmd = Command::new(git_exe);
        for var in SCRUB_GIT_VARS {
            cmd.env_remove(var);
        }
        cmd.current_dir(repo)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", null_dev)
            .env("GIT_CONFIG_COUNT", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "")
            .env("GCM_INTERACTIVE", "never")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("HOME", scratch_home)
            .env("USERPROFILE", scratch_home)
            .env("APPDATA", scratch_home)
            .env("LOCALAPPDATA", scratch_home)
            .env("XDG_CONFIG_HOME", scratch_home)
            .env("TMP", scratch_home)
            .env("TEMP", scratch_home)
            .args([
                "-c",
                &format!("core.hooksPath={}", empty_hooks.display()),
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.autocrlf=false",
                "-c",
                "core.quotepath=false",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "protocol.allow=never",
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@invalid",
            ]);
        cmd
    }

    fn init_repo_with_one_initial_commit(git_exe: &Path, scratch: &Scratch, repo: &Path) -> PathBuf {
        let home = scratch.home();
        let empty_hooks = home.join("empty-hooks");
        let empty_template = home.join("empty-template");
        fs::create_dir_all(&empty_hooks).expect("create empty hooks dir");
        fs::create_dir_all(&empty_template).expect("create empty template dir");
        fs::create_dir_all(repo).expect("create repo dir");

        let out = git_isolated(git_exe, repo, &home, &empty_hooks)
            .args(["init", "-b", "main"])
            .arg(format!("--template={}", empty_template.display()))
            .output()
            .expect("spawn git init");
        assert!(
            out.status.success(),
            "git init failed: stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );

        fs::write(repo.join("seed.txt"), "seed\n").unwrap();
        let add = git_isolated(git_exe, repo, &home, &empty_hooks)
            .args(["add", "--", "seed.txt"])
            .output()
            .expect("spawn git add");
        assert!(add.status.success(), "git add failed: {}", String::from_utf8_lossy(&add.stderr));

        let commit = git_isolated(git_exe, repo, &home, &empty_hooks)
            .args(["commit", "--no-verify", "--no-gpg-sign", "-m", "initial fixture"])
            .output()
            .expect("spawn git commit");
        assert!(
            commit.status.success(),
            "git commit failed: stdout={} stderr={}",
            String::from_utf8_lossy(&commit.stdout),
            String::from_utf8_lossy(&commit.stderr)
        );
        home
    }

    fn create_dir_symlink(link: &Path, target: &Path) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link)
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_dir(target, link)
        }
    }

    #[test]
    fn files_shipped_tui_handles_nested_dirs_dotfiles_spaces_unicode_and_dashes() {
        let scratch = Scratch::new("files");
        let root = scratch.path().join("root");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("alpha.txt"), "a").unwrap();
        fs::write(root.join("my notes.txt"), "notes").unwrap();
        fs::write(root.join("café.txt"), "cafe").unwrap();
        fs::write(root.join("-dash.txt"), "dash").unwrap();
        fs::write(root.join(".hidden"), "h").unwrap();
        fs::write(root.join("sub").join("inside.cs"), "c").unwrap();

        let opened = Rc::new(RefCell::new(None::<(String, i64)>));
        let opened_cb = Rc::clone(&opened);
        let host = LocalTuiHost::new(&root)
            .with_files(true)
            .with_on_open(move |path, line| *opened_cb.borrow_mut() = Some((path.to_owned(), line)));

        let mut pane = Pane::start(TerminalTui::shipped("files", host).expect("files shipped"));
        assert!(pane.program.failed().is_none(), "{:?}", pane.program.failed());
        let screen = pane.screen();
        assert!(screen.contains("sub\\"), "{screen}");
        assert!(screen.contains("alpha.txt"), "{screen}");
        assert!(screen.contains("my notes.txt"), "{screen}");
        assert!(screen.contains("café.txt"), "{screen}");
        assert!(screen.contains("-dash.txt"), "{screen}");
        assert!(screen.contains("5 of 6"), "{screen}");
        assert!(!screen.contains(".hidden"), "{screen}");

        // Enter nested folder and navigate back up
        pane.input("\r");
        assert!(pane.screen().contains("inside.cs"), "{}", pane.screen());
        pane.input("\u{7f}");
        assert!(pane.screen().contains("alpha.txt"), "{}", pane.screen());

        // Alt+H toggles dotfiles
        pane.input("\u{1b}h");
        assert!(pane.screen().contains(".hidden"), "{}", pane.screen());
        assert!(pane.screen().contains("6 of 6"), "{}", pane.screen());
        pane.input("\u{1b}h");
        assert!(!pane.screen().contains(".hidden"), "{}", pane.screen());

        // Filter and open Unicode filename
        pane.input("caf");
        assert!(pane.screen().contains("1 of 6"), "{}", pane.screen());
        pane.input("\r");
        let (path, line) = opened.borrow().clone().expect("open called");
        assert_eq!(line, 0);
        assert_eq!(
            fs::canonicalize(&path).unwrap(),
            fs::canonicalize(root.join("café.txt")).unwrap()
        );
        assert_eq!(pane.exit, Some(0));

        // Tab on filename with spaces quotes the path for the shell
        let typed = Rc::new(RefCell::new(None::<String>));
        let typed_cb = Rc::clone(&typed);
        let host2 = LocalTuiHost::new(&root)
            .with_files(true)
            .with_on_type(move |text| *typed_cb.borrow_mut() = Some(text.to_owned()));
        let mut again = Pane::start(TerminalTui::shipped("files", host2).expect("files shipped"));
        again.input("my notes");
        again.input("\t");
        let got = typed.borrow().clone().expect("type called");
        assert!(got.starts_with('"') && got.ends_with("\" "), "expected quoted path, got {got:?}");
        let inner = got.trim_end().trim_matches('"');
        assert_eq!(
            fs::canonicalize(inner).unwrap(),
            fs::canonicalize(root.join("my notes.txt")).unwrap()
        );
        assert_eq!(again.exit, Some(0));

        // Filter and open leading-dash filename
        let opened3 = Rc::new(RefCell::new(None::<(String, i64)>));
        let opened3_cb = Rc::clone(&opened3);
        let host3 = LocalTuiHost::new(&root)
            .with_files(true)
            .with_on_open(move |path, line| *opened3_cb.borrow_mut() = Some((path.to_owned(), line)));
        let mut dash = Pane::start(TerminalTui::shipped("files", host3).expect("files shipped"));
        dash.input("-dash");
        dash.input("\r");
        let (dash_path, _) = opened3.borrow().clone().expect("open called");
        assert_eq!(
            fs::canonicalize(&dash_path).unwrap(),
            fs::canonicalize(root.join("-dash.txt")).unwrap()
        );
    }

    #[test]
    fn files_host_blocks_traversal_and_escaping_symlinks() {
        let scratch = Scratch::new("files-escape");
        let root = scratch.path().join("root");
        let outside = scratch.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(root.join("safe.txt"), "ok").unwrap();
        fs::write(outside.join("secret.txt"), "no").unwrap();

        let escape_link = root.join("escape-dir");
        let link_created = match create_dir_symlink(&escape_link, &outside) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("note: escaping symlink creation unavailable in this environment: {error}");
                false
            }
        };

        let mut host = LocalTuiHost::new(&root).with_files(true);
        let listed = host.files(&root.to_string_lossy());
        let names: Vec<&str> = listed.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"safe.txt"), "{names:?}");
        assert!(
            !names.contains(&"escape-dir"),
            "escaping symlink must be excluded: {names:?}"
        );

        assert!(host.files(&outside.to_string_lossy()).is_empty());
        assert!(host.files("../outside").is_empty());
        assert!(host.files(&format!("{}\\..\\outside", root.display())).is_empty());
        assert!(host.files("safe\0dir").is_empty());
        if link_created {
            assert!(host.files(&escape_link.to_string_lossy()).is_empty());
        }
    }

    #[test]
    fn git_shipped_tui_reports_non_repository_folder() {
        let Some(git_exe) = find_git() else {
            eprintln!("skipping: git executable not found in PATH");
            return;
        };
        let scratch = Scratch::new("git-nonrepo");
        let folder = scratch.path().join("plain");
        fs::create_dir_all(&folder).unwrap();
        let config = GitHostConfig::read_only(git_exe)
            .with_timeout(Duration::from_secs(10))
            .with_scratch_home(scratch.home());
        let host = LocalTuiHost::new(&folder).with_git(config);
        let pane = Pane::start_sized(
            TerminalTui::shipped("git", host)
                .expect("git shipped")
                .with_call_limit(Duration::from_secs(15)),
            180,
            ROWS,
        );
        assert!(pane.program.failed().is_none(), "{:?}", pane.program.failed());
        let screen = pane.screen();
        assert!(screen.contains("isn't in a git repository"), "{screen}");
        assert!(screen.contains("r again"), "{screen}");
    }

    #[test]
    fn git_shipped_tui_covers_status_stage_unstage_special_names_log_and_show() {
        let Some(git_exe) = find_git() else {
            eprintln!("skipping: git executable not found in PATH");
            return;
        };
        let scratch = Scratch::new("git-repo");
        let repo = scratch.path().join("repo");
        let home = init_repo_with_one_initial_commit(&git_exe, &scratch, &repo);

        // Add untracked files with leading dash, Unicode, and space.
        fs::write(repo.join("-dash.txt"), "dash\n").unwrap();
        fs::write(repo.join("café.txt"), "cafe\n").unwrap();
        fs::write(repo.join("my notes.txt"), "notes\n").unwrap();

        // Read-only mode: shows all three + branch, refuses staging ('s'), views commit log & show.
        let ro_config = GitHostConfig::read_only(&git_exe)
            .with_timeout(Duration::from_secs(10))
            .with_scratch_home(&home);
        let mut ro_pane = Pane::start_sized(
            TerminalTui::shipped("git", LocalTuiHost::new(&repo).with_git(ro_config))
                .expect("git shipped")
                .with_call_limit(Duration::from_secs(15)),
            100,
            ROWS,
        );
        assert!(ro_pane.program.failed().is_none(), "{:?}", ro_pane.program.failed());
        let screen = ro_pane.screen();
        assert!(screen.contains(" Status "), "{screen}");
        assert!(screen.contains("3 changes"), "{screen}");
        assert!(screen.contains("main"), "{screen}");
        assert!(screen.contains("new      -dash.txt"), "{screen}");
        assert!(screen.contains("new      café.txt"), "{screen}");
        // Adapted git.hor decodes porcelain v1 quotes cleanly for filenames with spaces.
        assert!(screen.contains("new      my notes.txt"), "{screen}");
        assert!(!screen.contains("\"my notes.txt\""), "{screen}");

        // Staging refused in read-only mode
        ro_pane.input("s");
        let after_refused = ro_pane.screen();
        assert!(after_refused.contains("disabled"), "{after_refused}");
        assert!(after_refused.contains("new      -dash.txt"), "{after_refused}");

        // Log tab shows the single initial commit and Enter runs `git show --stat`
        ro_pane.input("\t");
        let log_screen = ro_pane.screen();
        assert!(log_screen.contains("What it changed"), "{log_screen}");
        assert!(log_screen.contains("initial fixture"), "{log_screen}");
        ro_pane.input("\r");
        let show_screen = ro_pane.screen();
        assert!(
            !show_screen.contains("enter on a commit shows it here"),
            "{show_screen}"
        );
        assert!(show_screen.contains("initial fixture"), "{show_screen}");
        assert!(show_screen.contains("seed.txt"), "{show_screen}");
        ro_pane.input("q");
        assert_eq!(ro_pane.exit, Some(0));

        // Explicit opt-in stage + unstage across leading-dash, Unicode, and spaced filenames via shipped git.hor
        let opened = Rc::new(RefCell::new(None::<(String, i64)>));
        let opened_cb = Rc::clone(&opened);
        let rw_config = GitHostConfig::read_only(&git_exe)
            .with_stage(true)
            .with_timeout(Duration::from_secs(10))
            .with_scratch_home(&home);
        let rw_host = LocalTuiHost::new(&repo)
            .with_git(rw_config.clone())
            .with_on_open(move |path, line| *opened_cb.borrow_mut() = Some((path.to_owned(), line)));
        let mut rw_pane = Pane::start_sized(
            TerminalTui::shipped("git", rw_host)
                .expect("git shipped")
                .with_call_limit(Duration::from_secs(15)),
            100,
            ROWS,
        );
        // Item 0: -dash.txt
        rw_pane.input("s");
        assert!(rw_pane.screen().contains("staged -dash.txt"), "{}", rw_pane.screen());
        assert!(rw_pane.screen().contains("staged A"), "{}", rw_pane.screen());
        rw_pane.input("u");
        assert!(rw_pane.screen().contains("unstaged -dash.txt"), "{}", rw_pane.screen());
        assert!(rw_pane.screen().contains("new      -dash.txt"), "{}", rw_pane.screen());

        // Move down to café.txt: stage (git sorts staged entries to row 0), up to row 0 to unstage
        rw_pane.input("\u{1b}[B");
        rw_pane.input("s");
        assert!(rw_pane.screen().contains("staged café.txt"), "{}", rw_pane.screen());
        assert!(rw_pane.screen().contains("staged A"), "{}", rw_pane.screen());
        rw_pane.input("\u{1b}[A");
        rw_pane.input("u");
        assert!(rw_pane.screen().contains("unstaged café.txt"), "{}", rw_pane.screen());

        // Move down to row 2 (my notes.txt): stage through git.hor, verify index update, unstage, and open
        rw_pane.input("\u{1b}[B\u{1b}[B");
        rw_pane.input("s");
        let staged_spaced = rw_pane.screen();
        assert!(staged_spaced.contains("staged my notes.txt"), "{staged_spaced}");
        assert!(staged_spaced.contains("staged A"), "{staged_spaced}");
        rw_pane.input("\u{1b}[A\u{1b}[A");
        rw_pane.input("u");
        let unstaged_spaced = rw_pane.screen();
        assert!(unstaged_spaced.contains("unstaged my notes.txt"), "{unstaged_spaced}");
        assert!(unstaged_spaced.contains("new      my notes.txt"), "{unstaged_spaced}");
        rw_pane.input("\u{1b}[B\u{1b}[B");
        rw_pane.input("\r");
        let (path, line) = opened.borrow().clone().expect("open called");
        assert_eq!(line, 0);
        assert_eq!(
            fs::canonicalize(&path).unwrap(),
            fs::canonicalize(repo.join("my notes.txt")).unwrap()
        );
        rw_pane.input("q");
        assert_eq!(rw_pane.exit, Some(0));

        // Real rename in the same disposable repo (no extra commit) renders `old -> new` cleanly
        let empty_hooks = home.join("empty-hooks");
        let mv = git_isolated(&git_exe, &repo, &home, &empty_hooks)
            .args(["mv", "--", "seed.txt", "renamed seed.txt"])
            .output()
            .expect("spawn git mv");
        assert!(mv.status.success(), "git mv failed: {}", String::from_utf8_lossy(&mv.stderr));
        let mut mv_pane = Pane::start_sized(
            TerminalTui::shipped("git", LocalTuiHost::new(&repo).with_git(rw_config))
                .expect("git shipped")
                .with_call_limit(Duration::from_secs(15)),
            100,
            ROWS,
        );
        let mv_screen = mv_pane.screen();
        assert!(mv_screen.contains("seed.txt -> renamed seed.txt"), "{mv_screen}");
        mv_pane.input("q");
        assert_eq!(mv_pane.exit, Some(0));
    }

    #[test]
    fn git_host_rejects_untrusted_commands_flags_and_escapes() {
        let Some(git_exe) = find_git() else {
            eprintln!("skipping: git executable not found in PATH");
            return;
        };
        let scratch = Scratch::new("git-deny");
        let home = scratch.home();
        let repo = scratch.path().join("repo");
        let outside = scratch.path().join("outside");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let config = GitHostConfig::read_only(&git_exe)
            .with_stage(true)
            .with_scratch_home(&home);
        let mut host = LocalTuiHost::new(&repo).with_git(config);
        let repo_str = repo.to_string_lossy().into_owned();
        let outside_str = outside.to_string_lossy().into_owned();

        let cases: &[(&str, &[&str], Option<&str>)] = &[
            ("cmd", &["/c", "echo", "hi"], Some(&repo_str)),
            ("sh", &["-c", "echo hi"], Some(&repo_str)),
            ("git", &["config", "--list"], Some(&repo_str)),
            ("git", &["commit", "-m", "nope"], Some(&repo_str)),
            ("git", &["push"], Some(&repo_str)),
            ("git", &["checkout", "--", "a"], Some(&repo_str)),
            ("git", &["clone", "https://example.invalid/x"], Some(&repo_str)),
            ("git", &["status", "--porcelain=v1", "-b", "--ignored"], Some(&repo_str)),
            ("git", &["log", "--oneline", "--decorate", "-n", "0"], Some(&repo_str)),
            ("git", &["log", "--oneline", "--decorate", "-n", "301"], Some(&repo_str)),
            ("git", &["log", "--oneline", "--decorate", "-n", "-1"], Some(&repo_str)),
            ("git", &["show", "--stat", "--format=%h %an, %ar%n%n%s%n", "--output=evil"], Some(&repo_str)),
            ("git", &["show", "--stat", "--format=%h %an, %ar%n%n%s%n", "HEAD"], Some(&repo_str)),
            ("git", &["show", "--stat", "--format=%h %an, %ar%n%n%s%n", "abc;id"], Some(&repo_str)),
            ("git", &["add", "--", "../outside/x"], Some(&repo_str)),
            ("git", &["add", "--", &outside_str], Some(&repo_str)),
            ("git", &["restore", "--worktree", "--", "a"], Some(&repo_str)),
            ("git", &["status", "--porcelain=v1", "-b"], Some(&outside_str)),
        ];

        for (prog, args, cwd) in cases {
            let owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
            let res = host.run(prog, &owned, *cwd);
            assert_eq!(res.code, -1, "expected denial for {prog} {args:?} cwd={cwd:?}: {res:?}");
            assert!(res.output.is_empty(), "{res:?}");
            assert!(!res.errors.is_empty(), "{res:?}");
        }
    }

    #[test]
    fn self_process_entry_leaves_unmeasured_metrics_missing() {
        let scratch = Scratch::new("proc-self");
        let self_proc = self_process_entry();
        assert_eq!(self_proc.pid, std::process::id());
        assert!(!self_proc.name.is_empty());
        assert_eq!(self_proc.memory, None);
        assert_eq!(self_proc.threads, None);

        let script = r#"
let line = "";
func on_start(tui) {
    let list = tui.processes();
    let p = list[0];
    line = `count={list.count} pid={p.pid} mem_null={p.memory == null} thr_null={p.threads == null}`;
}
func draw(tui) {
    tui.clear();
    tui.write(0, 0, line);
}
"#;
        let host = LocalTuiHost::new(scratch.path()).with_self_process_only(true);
        let pane = Pane::start(TerminalTui::new("proc_self", script, host));
        assert!(pane.program.failed().is_none(), "{:?}", pane.program.failed());
        let expected = format!(
            "count=1 pid={} mem_null=true thr_null=true",
            std::process::id()
        );
        assert!(pane.screen().contains(&expected), "{}", pane.screen());
    }

    #[test]
    fn processes_shipped_tui_renders_unmeasured_self_and_mixed_snapshots_and_refuses_kill() {
        let scratch = Scratch::new("proc-self-shipped");
        let self_proc = self_process_entry();
        let self_host = LocalTuiHost::new(scratch.path()).with_self_process_only(true);
        let mut self_pane =
            Pane::start(TerminalTui::shipped("processes", self_host).expect("processes shipped"));
        assert!(self_pane.program.failed().is_none(), "{:?}", self_pane.program.failed());
        let self_screen = self_pane.screen();
        assert!(self_screen.contains("1 of 1"), "{self_screen}");
        assert!(self_screen.contains(&self_proc.pid.to_string()), "{self_screen}");
        assert!(self_screen.contains(&self_proc.name), "{self_screen}");
        assert!(self_screen.contains("unknown"), "{self_screen}");
        assert!(!self_screen.contains("0 MB"), "{self_screen}");
        self_pane.input("\u{1b}");
        assert_eq!(self_pane.exit, Some(0));

        // Mixed snapshot: measured row sorts above unmeasured row without crashing or fabricating values.
        let pid = self_proc.pid;
        let name = self_proc.name.clone();
        let host = LocalTuiHost::new(scratch.path()).with_processes(move || {
            vec![
                TuiProcess {
                    pid: pid.saturating_add(1),
                    name: "unmeasured-peer".to_owned(),
                    memory: None,
                    threads: None,
                },
                TuiProcess {
                    pid,
                    name: name.clone(),
                    memory: Some(42.0),
                    threads: Some(7),
                },
            ]
        });
        let mut pane =
            Pane::start(TerminalTui::shipped("processes", host).expect("processes shipped"));
        assert!(pane.program.failed().is_none(), "{:?}", pane.program.failed());
        let screen = pane.screen();
        assert!(screen.contains("memory"), "{screen}");
        assert!(screen.contains("2 of 2"), "{screen}");
        let measured_at = screen.find("42 MB").expect("measured memory rendered");
        let unknown_at = screen.find("unknown").expect("unmeasured rendered as unknown");
        assert!(measured_at < unknown_at, "measured row must sort above unmeasured:\n{screen}");
        assert!(screen.contains("7"), "{screen}");

        // Narrow to self
        pane.input(&self_proc.name);
        assert!(pane.screen().contains("1 of 2"), "{}", pane.screen());

        // Narrow to non-existent process
        pane.input("\u{1b}");
        pane.input("zzz_no_such_proc");
        assert!(pane.screen().contains("0 of 2"), "{}", pane.screen());

        // Clear filter, attempt kill (Del then 'y') -> denied cleanly
        pane.input("\u{1b}");
        pane.input("\u{1b}[3~");
        assert!(pane.screen().contains("y to end it"), "{}", pane.screen());
        pane.input("y");
        assert!(pane.screen().contains("couldn't be ended"), "{}", pane.screen());

        pane.input("\u{1b}");
        assert!(!pane.program.is_running());
        assert_eq!(pane.exit, Some(0));
    }
}
