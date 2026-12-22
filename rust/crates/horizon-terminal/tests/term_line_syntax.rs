//! Parity of the C# `TerminalLineTests` (rows 51 to 60 of the manual mappings audit): the line typed at a prompt
//! coloured, the lookup of commands, a cmd prompt's marks and the blocks made of them with the output worked out.
//!
//! Every case reads no file and starts no process: what is "there" is a fixture ([`Fixture`], an
//! `IntelliSenseHost`), the commands a shell has are given, and the screen is fed bytes. The C# tests that make a
//! temporary folder for the file checks get the same answers from the fixture.

use std::sync::Arc;

use horizon_terminal::Terminal;
use horizon_terminal::line_syntax::{
    BlockTracker, CommandLookup, IntegrationInputs, IntelliSenseHost, LineKind, MOST_MARKS,
    Scripts, ShellKind, ShellLine, cmd_prompt, command_of, commands_file, integration_environment,
    kind_letter, kinds_text, last_output, launch_command, missing_marks_reason, msys_path,
    output_of, shell_kind_of, wsl_path,
};
use horizon_terminal::profiles::{ProfileKind, TerminalProfile};

/// What is there, and nothing else: no disk, no environment.
struct Fixture {
    files: &'static [&'static str],
    folders: &'static [&'static str],
}

impl IntelliSenseHost for Fixture {
    fn list_dir(&self, _dir: &str) -> Vec<(String, bool)> {
        Vec::new()
    }
    fn environment(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn is_dir(&self, path: &str) -> bool {
        self.folders.contains(&path)
    }
    fn is_file(&self, path: &str) -> bool {
        self.files.contains(&path)
    }
    fn var(&self, _name: &str) -> Option<String> {
        None
    }
}

const NOTHING: Fixture = Fixture {
    files: &[],
    folders: &[],
};

/// The letters of the line's kinds, as the C# test's `Kinds` writes them.
fn kinds_with(
    kind: &str,
    line: &str,
    known: &[&str],
    sure: bool,
    folder: Option<&str>,
    host: Fixture,
) -> String {
    let lookup = Arc::new(CommandLookup::with_known(
        kind,
        known.iter().map(|k| (*k).to_owned()),
        sure,
    ));
    let host: Arc<dyn IntelliSenseHost + Send + Sync> = Arc::new(host);
    let shell = ShellLine::new(kind, lookup, host);
    let kinds = shell.colour(line, folder);
    assert_eq!(
        kinds.len(),
        line.chars().count(),
        "a kind for every character"
    );
    kinds_text(&kinds)
}

fn kinds(kind: &str, line: &str, known: &[&str]) -> String {
    kinds_with(kind, line, known, true, None, NOTHING)
}

/// What the kinds say under one word of the line, the C# test's `Under`.
fn under(kinds: &str, line: &str, word: &str) -> String {
    let at = line.find(word).expect("the word is in the line");
    let start = line[..at].chars().count();
    kinds
        .chars()
        .skip(start)
        .take(word.chars().count())
        .collect()
}

#[test]
fn a_command_the_shell_has_is_green_and_one_it_hasnt_is_red() {
    assert_eq!("ccc.......", kinds("bash", "git status", &["git"]));
    assert_eq!("mmm.......", kinds("bash", "gti status", &["git"]));
    assert_eq!(
        "..........",
        kinds_with("bash", "gti status", &["git"], false, None, NOTHING)
    );
}

#[test]
fn every_command_of_a_pipeline_is_looked_up_and_a_redirection_is_followed_by_a_file() {
    let line = "git log -n 5 --oneline | nope > out.txt";
    let kinds = kinds("bash", line, &["git"]);
    assert_eq!("ccc", under(&kinds, line, "git"));
    assert_eq!("ff", under(&kinds, line, "-n"));
    assert_eq!("n", under(&kinds, line, "5"));
    assert_eq!("fffffffff", under(&kinds, line, "--oneline"));
    assert_eq!("p", under(&kinds, line, "|"));
    assert_eq!("mmmm", under(&kinds, line, "nope"));
    assert_eq!("p", under(&kinds, line, ">"));
    // the word after the redirection is a file, not a command: it is only coloured if it is there
    assert_eq!(".......", under(&kinds, line, "out.txt"));
}

#[test]
fn strings_closed_and_open_variables_and_comments() {
    let line = "echo \"hi there\" $HOME ${X} 'open";
    let kinds = kinds("bash", line, &[]);
    assert_eq!("cccc", under(&kinds, line, "echo"));
    assert_eq!("ssssssssss", under(&kinds, line, "\"hi there\""));
    assert_eq!("vvvvv", under(&kinds, line, "$HOME"));
    assert_eq!("vvvv", under(&kinds, line, "${X}"));
    assert_eq!("ooooo", under(&kinds, line, "'open"));

    assert_eq!("ccc.######", self::kinds("bash", "git # note", &["git"]));
    assert_eq!("######", self::kinds("cmd", "rem hi", &[]));
}

#[test]
fn an_assignment_and_sudo_come_before_the_command() {
    let line = "NAME=1 sudo nope";
    let kinds = kinds("bash", line, &[]);
    assert_eq!("vvvvvv", under(&kinds, line, "NAME=1"));
    assert_eq!("kkkk", under(&kinds, line, "sudo"));
    assert_eq!("mmmm", under(&kinds, line, "nope"));
}

#[test]
fn cmd_has_its_switches_and_its_percent_variables() {
    let line = "dir /b %TEMP%";
    let kinds = kinds("cmd", line, &[]);
    assert_eq!("ccc", under(&kinds, line, "dir"));
    assert_eq!("ff", under(&kinds, line, "/b"));
    assert_eq!("vvvvvv", under(&kinds, line, "%TEMP%"));
}

#[test]
fn powershell_has_its_blocks_and_its_cmdlets() {
    let line = "Get-Thing -Recurse | ForEach-Object { $_.Name }";
    let kinds = kinds("powershell", line, &["Get-Thing", "ForEach-Object"]);
    assert_eq!("ccccccccc", under(&kinds, line, "Get-Thing"));
    assert_eq!("ffffffff", under(&kinds, line, "-Recurse"));
    assert_eq!("cccccccccccccc", under(&kinds, line, "ForEach-Object"));
    assert_eq!("p", under(&kinds, line, "{"));
    assert_eq!("vv", under(&kinds, line, "$_"));
}

#[test]
fn a_file_or_folder_that_is_there_is_underlined() {
    let host = Fixture {
        files: &["/work/a.txt"],
        folders: &["/work", "/work/sub"],
    };
    let line = "cat a.txt sub nothing";
    let kinds = kinds_with("bash", line, &["cat"], true, Some("/work"), host);
    assert_eq!("uuuuu", under(&kinds, line, "a.txt"));
    assert_eq!("ddd", under(&kinds, line, "sub"));
    assert_eq!(".......", under(&kinds, line, "nothing"));
}

#[test]
fn a_lookup_offers_what_starts_with_what_is_typed() {
    let lookup =
        CommandLookup::with_known("bash", ["git", "gitk", "grep"].map(str::to_owned), true);
    let offered = lookup.starting_with("gi");
    assert!(offered.contains(&"gitk".to_owned()), "{offered:?}");
    assert!(!offered.contains(&"grep".to_owned()), "{offered:?}");
}

#[test]
fn cmd_says_its_marks_and_its_folder_through_its_prompt() {
    let profile = TerminalProfile::new("Command Prompt", "cmd.exe").with_id("cmd");
    let inputs = IntegrationInputs::bare(true);
    let environment = integration_environment(&profile, None, true, &inputs);
    let prompt = &environment["PROMPT"];
    assert!(prompt.starts_with("$e]133;A$e\\"), "{prompt}");
    assert!(prompt.ends_with("$e]133;B$e\\"), "{prompt}");
    assert!(integration_environment(&profile, None, false, &inputs).is_empty());

    let wsl = TerminalProfile::new("Ubuntu", "wsl.exe -d Ubuntu").with_id("wsl:Ubuntu");
    let passed = integration_environment(&wsl, Some(r"C:\Users\me\commands.txt"), true, &inputs);
    assert_eq!("C:/Users/me/commands.txt", passed["DUSK_COMMANDS_FILE"]);
    assert!(
        passed["WSLENV"].ends_with("DUSK_COMMANDS_FILE/p"),
        "{passed:?}"
    );
}

/// What cmd writes with that prompt, the marks and the folder round `C:\work>`, a command, its output, the next prompt.
#[test]
fn a_cmd_prompt_makes_blocks_with_the_output_worked_out() {
    let mut screen = Terminal::new(40, 10);
    let mut tracker = BlockTracker::new();
    let mut feed = |screen: &mut Terminal, text: &str| {
        screen.feed_str(text);
        for event in screen.take_events() {
            tracker.track(&event);
        }
    };
    feed(
        &mut screen,
        "\u{1b}]133;A\u{1b}\\\u{1b}]9;9;C:\\work\u{1b}\\C:\\work>\u{1b}]133;B\u{1b}\\dir\r\n a.txt\r\n\r\n",
    );
    feed(
        &mut screen,
        "\u{1b}]133;A\u{1b}\\\u{1b}]9;9;C:\\work\u{1b}\\C:\\work>\u{1b}]133;B\u{1b}\\",
    );

    assert_eq!(Some("C:\\work"), screen.working_directory());
    let blocks = tracker.blocks(&screen);
    assert_eq!(2, blocks.len(), "{blocks:?}");
    assert_eq!("dir", command_of(&screen, &blocks[0]));
    assert_eq!("a.txt", output_of(&screen, &blocks[0]).trim());
    // the prompt that waits has typed nothing and has written nothing
    assert_eq!("", command_of(&screen, &blocks[1]));
    assert_eq!(None, blocks[1].output_row);
}

// What follows is Rust's own, about the parts the C# tests above reach only through the one case each.

#[test]
fn the_letters_are_the_ones_the_csharp_tests_write() {
    let all = [
        (LineKind::None, '.'),
        (LineKind::Command, 'c'),
        (LineKind::MissingCommand, 'm'),
        (LineKind::Keyword, 'k'),
        (LineKind::Flag, 'f'),
        (LineKind::String, 's'),
        (LineKind::OpenString, 'o'),
        (LineKind::Variable, 'v'),
        (LineKind::Number, 'n'),
        (LineKind::Operator, 'p'),
        (LineKind::Comment, '#'),
        (LineKind::Path, 'u'),
        (LineKind::Folder, 'd'),
    ];
    for (kind, letter) in all {
        assert_eq!(letter, kind_letter(kind), "{kind:?}");
    }
}

#[test]
fn a_profile_is_a_shell_by_its_id_or_its_command_line() {
    let kind = |name: &str, command: &str, id: &str| {
        shell_kind_of(&TerminalProfile::new(name, command).with_id(id))
    };
    assert_eq!(
        ShellKind::PowerShell,
        kind("PowerShell", "pwsh.exe -NoLogo", "pwsh")
    );
    assert_eq!(
        ShellKind::PowerShell,
        kind("Custom", r"C:\tools\powershell.exe", "custom")
    );
    assert_eq!(ShellKind::Cmd, kind("Command Prompt", "cmd.exe", "cmd"));
    assert_eq!(
        ShellKind::Cmd,
        kind("Mine", r"C:\Windows\System32\cmd.exe", "mine")
    );
    assert_eq!(
        ShellKind::Bash,
        kind("Ubuntu", "wsl.exe -d Ubuntu", "wsl:Ubuntu")
    );
    assert_eq!(
        ShellKind::Bash,
        kind("Git Bash", r"C:\Git\bin\bash.exe --login", "git_bash")
    );
    assert_eq!(ShellKind::Bash, kind("Bash", "/usr/bin/bash", "bash"));
    assert_eq!(ShellKind::Zsh, kind("Zsh", "/bin/zsh", "zsh"));
    assert_eq!(ShellKind::Fish, kind("Fish", "/usr/bin/fish", "fish"));
    assert_eq!(ShellKind::Other, kind("Nu", "nu", "nu"));
    let embedded = TerminalProfile::new("HIDL", "pwsh").with_kind(ProfileKind::Embedded);
    assert_eq!(
        ShellKind::Other,
        shell_kind_of(&embedded),
        "an embedded profile starts no shell"
    );
    assert_eq!("powershell", ShellKind::PowerShell.as_str());
    assert_eq!("", ShellKind::Other.as_str());
}

#[test]
fn the_cmd_prompt_keeps_the_machines_own_prompt_between_its_marks() {
    assert_eq!(
        "$e]133;A$e\\$e]9;9;$P$e\\$P$G$e]133;B$e\\",
        cmd_prompt(None)
    );
    assert_eq!(cmd_prompt(None), cmd_prompt(Some("")));
    assert_eq!(
        "$e]133;A$e\\$e]9;9;$P$e\\$T $P$G$e]133;B$e\\",
        cmd_prompt(Some("$T $P$G"))
    );
}

#[test]
fn cmd_puts_its_scripts_in_front_of_the_path_and_only_cmd() {
    let cmd = TerminalProfile::new("Command Prompt", "cmd.exe").with_id("cmd");
    let inputs = IntegrationInputs {
        path: Some(r"C:\Windows"),
        scripts: Some(r"C:\Dusk\shell"),
        prompt: Some("$P$G"),
        ..IntegrationInputs::bare(true)
    };
    let environment = integration_environment(&cmd, Some("ignored"), true, &inputs);
    assert_eq!(r"C:\Dusk\shell;C:\Windows", environment["PATH"]);
    assert!(
        !environment.contains_key("DUSK_COMMANDS_FILE"),
        "cmd has no script to write the commands: {environment:?}"
    );
    assert!(!environment.contains_key("DUSK_HOST"));

    let on_unix = IntegrationInputs {
        windows: false,
        ..inputs
    };
    assert_eq!(
        "/dusk/shell:/usr/bin",
        integration_environment(
            &cmd,
            None,
            true,
            &IntegrationInputs {
                scripts: Some("/dusk/shell"),
                path: Some("/usr/bin"),
                ..on_unix
            }
        )["PATH"]
    );
}

#[test]
fn the_unix_shells_say_which_side_they_are_on_and_wsl_passes_it_through() {
    let bash = TerminalProfile::new("Bash", "/usr/bin/bash").with_id("bash");
    let on_windows = IntegrationInputs::bare(true);
    let on_unix = IntegrationInputs::bare(false);
    assert_eq!(
        "windows",
        integration_environment(&bash, None, true, &on_windows)["DUSK_HOST"]
    );
    assert_eq!(
        "unix",
        integration_environment(&bash, None, true, &on_unix)["DUSK_HOST"]
    );

    let wsl = TerminalProfile::new("Ubuntu", "wsl.exe -d Ubuntu").with_id("wsl:Ubuntu");
    let inputs = IntegrationInputs {
        wslenv: Some("PATH/l"),
        ..on_windows
    };
    let environment = integration_environment(&wsl, Some("a/b.txt"), true, &inputs);
    assert_eq!(
        "PATH/l:DUSK_HOST:DUSK_COMMANDS_FILE/p",
        environment["WSLENV"]
    );

    // PowerShell writes its commands too, but is not in WSL and passes nothing along
    let pwsh = TerminalProfile::new("PowerShell", "pwsh.exe").with_id("pwsh");
    let environment = integration_environment(&pwsh, Some(r"C:\c.txt"), true, &on_windows);
    assert_eq!("C:/c.txt", environment["DUSK_COMMANDS_FILE"]);
    assert!(!environment.contains_key("WSLENV"));
    assert!(!environment.contains_key("DUSK_HOST"));
}

#[test]
fn zsh_reads_the_integrations_dotfiles_and_is_told_the_users() {
    let zsh = TerminalProfile::new("Zsh", "/bin/zsh").with_id("zsh");
    let inputs = IntegrationInputs {
        scripts: Some("/dusk/shell"),
        zsh_scripts: true,
        zdotdir: Some("/home/me/.config/zsh"),
        ..IntegrationInputs::bare(false)
    };
    let environment = integration_environment(&zsh, None, true, &inputs);
    assert_eq!("/home/me/.config/zsh", environment["DUSK_USER_ZDOTDIR"]);
    assert!(
        environment["ZDOTDIR"]
            .replace('\\', "/")
            .ends_with("/dusk/shell/zsh")
    );

    let without = IntegrationInputs {
        zsh_scripts: false,
        ..inputs
    };
    assert!(!integration_environment(&zsh, None, true, &without).contains_key("ZDOTDIR"));
}

#[test]
fn the_commands_file_is_named_by_the_profile_and_stays_short() {
    let short = TerminalProfile::new("Ubuntu", "wsl.exe").with_id("wsl:Ubuntu");
    let file = commands_file(&short, "/home/me/.dusk").replace('\\', "/");
    assert_eq!("/home/me/.dusk/cache/commands-wsl_Ubuntu.txt", file);

    let long_id = "x".repeat(200);
    let long = TerminalProfile::new("Long", "sh").with_id(long_id.clone());
    let named = commands_file(&long, "/u").replace('\\', "/");
    assert!(named.len() < 60, "{named}");
    assert_eq!(named, commands_file(&long, "/u").replace('\\', "/"));
    let other = TerminalProfile::new("Long", "sh").with_id(format!("{long_id}y"));
    assert_ne!(named, commands_file(&other, "/u").replace('\\', "/"));
}

#[test]
fn zsh_and_fish_read_sudo_as_a_keyword_like_bash() {
    for kind in ["zsh", "fish", ""] {
        let line = "sudo nope";
        let kinds = kinds(kind, line, &[]);
        assert_eq!("kkkk", under(&kinds, line, "sudo"), "{kind}");
        assert_eq!("mmmm", under(&kinds, line, "nope"), "{kind}");
        assert!(CommandLookup::new(kind).is_keyword("sudo"), "{kind}");
    }
    // powershell has none
    assert!(!CommandLookup::new("powershell").is_keyword("sudo"));
}

fn feed_all(screen: &mut Terminal, tracker: &mut BlockTracker, text: &str) {
    screen.feed_str(text);
    for event in screen.take_events() {
        tracker.track(&event);
    }
}

#[test]
fn a_shell_that_says_its_output_and_its_exit_keeps_what_it_said() {
    let mut screen = Terminal::new(40, 10);
    let mut tracker = BlockTracker::new();
    feed_all(
        &mut screen,
        &mut tracker,
        "\u{1b}]133;A\u{7}$ \u{1b}]133;B\u{7}false\r\n\u{1b}]133;C\u{7}boom\r\n\u{1b}]133;D;2\u{7}\
         \u{1b}]133;A\u{7}$ \u{1b}]133;B\u{7}",
    );
    assert!(tracker.marks_seen());
    let blocks = tracker.blocks(&screen);
    assert_eq!(2, blocks.len(), "{blocks:?}");
    assert_eq!(Some(1), blocks[0].output_row);
    assert_eq!(Some(2), blocks[0].exit);
    assert!(blocks[0].failed());
    assert_eq!("false", command_of(&screen, &blocks[0]));
    assert_eq!("boom", output_of(&screen, &blocks[0]));
    assert_eq!(None, blocks[1].exit);
}

#[test]
fn a_command_that_wrote_nothing_has_no_output_row() {
    let mut screen = Terminal::new(40, 10);
    let mut tracker = BlockTracker::new();
    feed_all(
        &mut screen,
        &mut tracker,
        "\u{1b}]133;A\u{7}> \u{1b}]133;B\u{7}\r\n\u{1b}]133;A\u{7}> \u{1b}]133;B\u{7}",
    );
    let blocks = tracker.blocks(&screen);
    assert_eq!(2, blocks.len(), "{blocks:?}");
    assert_eq!(
        None, blocks[0].output_row,
        "nothing between the typed line and the next prompt"
    );
    assert_eq!("", output_of(&screen, &blocks[0]));
}

#[test]
fn a_typed_line_that_wrapped_is_one_command_and_its_output_starts_after_it() {
    // Ten columns: "> " and a 14 character command wrap over two rows, whose output comes after both
    let mut screen = Terminal::new(10, 10);
    let mut tracker = BlockTracker::new();
    feed_all(
        &mut screen,
        &mut tracker,
        "\u{1b}]133;A\u{1b}\\> \u{1b}]133;B\u{1b}\\echo 12345678\r\nout\r\n\u{1b}]133;A\u{1b}\\> \u{1b}]133;B\u{1b}\\",
    );
    let blocks = tracker.blocks(&screen);
    assert_eq!(2, blocks.len(), "{blocks:?}");
    assert_eq!("echo 12345678", command_of(&screen, &blocks[0]));
    assert_eq!("out", output_of(&screen, &blocks[0]));
    assert!(
        blocks[0]
            .output_row
            .is_some_and(|row| row > blocks[0].input_row)
    );
}

#[test]
fn marks_of_the_alternate_screen_and_other_events_are_left_out() {
    use horizon_terminal::{ScreenEvent, TerminalMarkKind};
    let mut tracker = BlockTracker::new();
    tracker.track(&ScreenEvent::Bell);
    tracker.track(&ScreenEvent::Mark {
        kind: TerminalMarkKind::PromptStart,
        row: 0,
        column: 0,
        alternate_screen: true,
    });
    assert!(!tracker.marks_seen());
    let screen = Terminal::new(10, 4);
    assert!(tracker.blocks(&screen).is_empty());

    tracker.track(&ScreenEvent::Mark {
        kind: TerminalMarkKind::PromptStart,
        row: 0,
        column: 0,
        alternate_screen: false,
    });
    assert!(tracker.marks_seen());
    assert_eq!(1, tracker.blocks(&screen).len());
    tracker.clear();
    assert!(!tracker.marks_seen());
    assert!(tracker.blocks(&screen).is_empty());
}

/* ------------------------------------------------------------------------------------------------
 * Row 57 on a real folder, the launch plan, and the blocks' late marks, guesses, clears and lifetime
 * ---------------------------------------------------------------------------------------------- */

use horizon_terminal::{ScreenEvent, TerminalMarkKind};
use std::path::{Path, PathBuf};

/// A folder of the test's own under cargo's scratch folder, gone when it is dropped (file by file, only what the
/// test made).
struct Scratch {
    root: PathBuf,
    made: Vec<PathBuf>,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("{name}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).expect("the scratch folder");
        Self {
            root,
            made: Vec::new(),
        }
    }
    fn folder(&mut self, name: &str) {
        let path = self.root.join(name);
        std::fs::create_dir(&path).expect("a folder");
        self.made.push(path);
    }
    fn file(&mut self, name: &str) {
        let path = self.root.join(name);
        std::fs::write(&path, "a").expect("a file");
        self.made.push(path);
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for path in self.made.iter().rev() {
            let _ = if path.is_dir() {
                std::fs::remove_dir(path)
            } else {
                std::fs::remove_file(path)
            };
        }
        let _ = std::fs::remove_dir(&self.root);
    }
}

#[test]
fn a_file_or_folder_that_is_there_is_underlined_on_a_real_folder() {
    let mut scratch = Scratch::new("terminal-line");
    scratch.folder("sub");
    scratch.file("a.txt");
    let folder = scratch.root.to_string_lossy().into_owned();

    let lookup = Arc::new(CommandLookup::with_known("bash", ["cat".to_owned()], true));
    let host: Arc<dyn IntelliSenseHost + Send + Sync> =
        Arc::new(horizon_terminal::intellisense::SystemHost);
    let shell = ShellLine::new("bash", lookup, host);
    let line = "cat a.txt sub nothing";
    let kinds = kinds_text(&shell.colour(line, Some(&folder)));
    assert_eq!("uuuuu", under(&kinds, line, "a.txt"));
    assert_eq!("ddd", under(&kinds, line, "sub"));
    assert_eq!(".......", under(&kinds, line, "nothing"));
}

fn scripts_in<'a>(folder: &'a str, windows: bool, exists: &'a dyn Fn(&str) -> bool) -> Scripts<'a> {
    Scripts {
        folder,
        windows,
        exists,
    }
}

fn script_path(folder: &str, name: &str) -> String {
    Path::new(folder).join(name).to_string_lossy().into_owned()
}

#[test]
fn paths_are_written_the_way_git_bash_and_wsl_read_them() {
    assert_eq!("/c/Users/me/x.bash", msys_path(r"C:\Users\me\x.bash"));
    assert_eq!("/mnt/c/Users/me/x.bash", wsl_path(r"C:\Users\me\x.bash"));
    assert_eq!("/usr/local/x", msys_path("/usr/local/x"));
    assert_eq!("a/b", msys_path(r"a\b"));
}

#[test]
fn a_shell_without_its_script_has_no_marks_and_says_why() {
    let nothing = |_: &str| false;
    let everything = |_: &str| true;
    let profile = |command: &str, id: &str| TerminalProfile::new(id, command).with_id(id);
    let pwsh = profile("pwsh.exe", "pwsh");
    let bash = profile("/usr/bin/bash", "bash");
    let zsh = profile("/bin/zsh", "zsh");
    let fish = profile("/usr/bin/fish", "fish");
    let cmd = profile("cmd.exe", "cmd");
    let nu = profile("nu", "nu");
    let missing = Some("the shell integration scripts are missing");

    assert_eq!(
        Some("shell integration is disabled"),
        missing_marks_reason(&pwsh, false, &scripts_in("/s", false, &everything))
    );
    assert_eq!(
        None,
        missing_marks_reason(&cmd, true, &scripts_in("/s", false, &nothing))
    );
    assert_eq!(
        Some("this shell has no integration"),
        missing_marks_reason(&nu, true, &scripts_in("/s", false, &everything))
    );
    for shell in [&pwsh, &bash, &zsh, &fish] {
        assert_eq!(
            None,
            missing_marks_reason(shell, true, &scripts_in("/s", false, &everything))
        );
        assert_eq!(
            missing,
            missing_marks_reason(shell, true, &scripts_in("/s", false, &nothing))
        );
    }
    // zsh wants its three files, one of them gone is enough
    let without_env = |p: &str| !p.ends_with(".zshenv");
    assert_eq!(
        missing,
        missing_marks_reason(&zsh, true, &scripts_in("/s", false, &without_env))
    );
    let without_dusk = |p: &str| !p.ends_with("dusk.zsh");
    assert_eq!(
        missing,
        missing_marks_reason(&zsh, true, &scripts_in("/s", false, &without_dusk))
    );
}

#[test]
fn powershell_dot_sources_its_script_and_bypasses_the_policy_for_itself_only() {
    let there = |_: &str| true;
    let pwsh = TerminalProfile::new("PowerShell", "pwsh.exe -NoLogo").with_id("pwsh");
    let command = launch_command(&pwsh, &scripts_in("/dusk/shell", true, &there));
    let script = script_path("/dusk/shell", "dusk.ps1");
    assert_eq!(
        format!("pwsh.exe -NoLogo -ExecutionPolicy Bypass -NoExit -Command \". '{script}'\""),
        command
    );

    // one the profile picks is left alone, however PowerShell lets it be cut short
    for given in [
        "pwsh -ep Restricted",
        "pwsh -ExecutionPolicy AllSigned",
        "pwsh /exec x",
        "pwsh -ex x",
    ] {
        let profile = TerminalProfile::new("P", given).with_id("pwsh");
        let command = launch_command(&profile, &scripts_in("/dusk/shell", true, &there));
        assert!(!command.contains("Bypass"), "{command}");
        assert!(command.starts_with(given), "{command}");
    }

    // a quote in the folder is doubled, the script is in single quotes
    let quoted = launch_command(&pwsh, &scripts_in("/it's/shell", true, &there));
    assert!(quoted.contains("it''s"), "{quoted}");

    let gone = |_: &str| false;
    assert_eq!(
        "pwsh.exe -NoLogo",
        launch_command(&pwsh, &scripts_in("/dusk/shell", true, &gone))
    );
}

#[test]
fn bash_takes_its_script_as_its_init_file_by_the_path_its_side_reads() {
    let there = |_: &str| true;
    let git_bash =
        TerminalProfile::new("Git Bash", r"C:\Git\bin\bash.exe --login -i").with_id("git_bash");
    assert_eq!(
        r"C:\Git\bin\bash.exe --init-file '/c/Dusk/shell/dusk.bash' -i",
        launch_command(&git_bash, &scripts_in(r"C:\Dusk\shell", true, &there))
    );

    let unix = TerminalProfile::new("Bash", "/usr/bin/bash").with_id("bash");
    let command = launch_command(&unix, &scripts_in("/dusk/shell", false, &there));
    assert_eq!(
        format!(
            "/usr/bin/bash --init-file '{}' -i",
            script_path("/dusk/shell", "dusk.bash")
        ),
        command
    );

    // as the C# reads it: a command line that ends in an option is no bash by its program, only by its id
    let with_option = TerminalProfile::new("Bash", "/usr/bin/bash --login").with_id("bash");
    assert_eq!(ShellKind::Other, shell_kind_of(&with_option));
    assert_eq!(
        "/usr/bin/bash --login",
        launch_command(&with_option, &scripts_in("/dusk/shell", false, &there))
    );

    let wsl = TerminalProfile::new("Ubuntu", "wsl.exe -d Ubuntu").with_id("wsl:Ubuntu");
    assert_eq!(
        "wsl.exe -d Ubuntu -- bash --init-file '/mnt/c/Dusk/shell/dusk.bash' -i",
        launch_command(&wsl, &scripts_in(r"C:\Dusk\shell", true, &there))
    );
}

#[test]
fn fish_sources_its_script_and_the_shells_without_one_start_as_they_are() {
    let there = |_: &str| true;
    let fish = TerminalProfile::new("Fish", "/usr/bin/fish").with_id("fish");
    let command = launch_command(&fish, &scripts_in("/it's", false, &there));
    assert_eq!(
        format!(
            "/usr/bin/fish --init-command \"source '{}'\"",
            script_path("/it's", "dusk.fish").replace('\'', "\\'")
        ),
        command
    );
    for (command, id) in [("cmd.exe", "cmd"), ("/bin/zsh", "zsh"), ("nu", "nu")] {
        let profile = TerminalProfile::new(id, command).with_id(id);
        assert_eq!(
            command,
            launch_command(&profile, &scripts_in("/s", false, &there))
        );
    }
    let embedded = TerminalProfile::new("HIDL", "pwsh").with_kind(ProfileKind::Embedded);
    assert_eq!(
        "pwsh",
        launch_command(&embedded, &scripts_in("/s", false, &there))
    );
}

#[test]
fn the_scripts_of_the_repository_are_what_the_launch_plan_asks_for() {
    // the tracked assets, read through the caller's own file check
    let folder = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../Horizon.Terminal/Assets/terminal/shell"
    );
    let exists = |path: &str| Path::new(path).is_file();
    let scripts = scripts_in(folder, cfg!(windows), &exists);
    for (command, id) in [
        ("pwsh.exe", "pwsh"),
        ("/usr/bin/bash", "bash"),
        ("/bin/zsh", "zsh"),
        ("/usr/bin/fish", "fish"),
        ("cmd.exe", "cmd"),
    ] {
        let profile = TerminalProfile::new(id, command).with_id(id);
        assert_eq!(
            None,
            missing_marks_reason(&profile, true, &scripts),
            "{id}: the scripts are in the repository"
        );
    }
    let pwsh = TerminalProfile::new("pwsh", "pwsh.exe").with_id("pwsh");
    assert!(launch_command(&pwsh, &scripts).contains("dusk.ps1"));
    let bash = TerminalProfile::new("bash", "/usr/bin/bash").with_id("bash");
    assert!(launch_command(&bash, &scripts).contains("dusk.bash"));
}

fn event(kind: TerminalMarkKind, row: u64, column: usize) -> ScreenEvent {
    ScreenEvent::Mark {
        kind,
        row,
        column,
        alternate_screen: false,
    }
}

#[test]
fn d_goes_to_the_last_prompt_even_when_it_has_an_exit_already() {
    // TerminalBlocks.cs: `lastPrompt.Mark.Exit = code`, the last prompt and not the last one without an exit
    let mut screen = Terminal::new(30, 10);
    let mut tracker = BlockTracker::new();
    feed_all(
        &mut screen,
        &mut tracker,
        "\u{1b}]133;A\u{7}$ \u{1b}]133;B\u{7}a\r\n\u{1b}]133;C\u{7}x\r\n\u{1b}]133;D;0\u{7}\u{1b}]133;D;3\u{7}\
         \u{1b}]133;A\u{7}$ \u{1b}]133;B\u{7}b\r\n\u{1b}]133;C\u{7}y\r\n\u{1b}]133;D;5\u{7}",
    );
    let blocks = tracker.blocks(&screen);
    assert_eq!(2, blocks.len(), "{blocks:?}");
    assert_eq!(Some(3), blocks[0].exit, "the second D replaced the first");
    assert_eq!(
        Some(5),
        blocks[1].exit,
        "and did not go back to the first block"
    );
    assert_eq!("y", last_output(&screen, &blocks));
    assert_eq!(2, tracker.finished());
    assert_eq!(5, tracker.last_exit());
    // a D with no code is a 0
    let mut tracker = BlockTracker::new();
    tracker.track(&event(TerminalMarkKind::PromptStart, 0, 0));
    tracker.track(&event(TerminalMarkKind::CommandFinished(None), 0, 0));
    assert_eq!(Some(0), tracker.blocks(&Terminal::new(10, 3))[0].exit);
}

#[test]
fn late_marks_are_settled_where_the_text_put_the_cursor() {
    // Windows' ConPTY lets a mark through before it paints the text it is about
    let mut screen = Terminal::new(30, 10);
    let mut tracker = BlockTracker::new();
    tracker.set_late_marks(true);
    let feed = |screen: &mut Terminal, tracker: &mut BlockTracker, text: &str, now: u64| {
        screen.feed_str(text);
        for e in screen.take_events() {
            tracker.track_with(&e, now, screen);
        }
    };

    // the marks first, the prompt's text after
    feed(
        &mut screen,
        &mut tracker,
        "\u{1b}]133;A\u{7}\u{1b}]133;B\u{7}",
        1000,
    );
    assert!(
        tracker.blocks(&screen).is_empty(),
        "nothing is placed while it waits"
    );
    feed(&mut screen, &mut tracker, "$ ", 1001);
    tracker.sync(&screen, 1010);
    assert!(tracker.blocks(&screen).is_empty(), "not quiet yet");
    tracker.sync(&screen, 1100);
    let blocks = tracker.blocks(&screen);
    assert_eq!(1, blocks.len(), "{blocks:?}");
    assert_eq!((0, 2), (blocks[0].prompt_row, blocks[0].input_column));
    assert!(tracker.at_prompt());
    assert_eq!(Some((0, 2)), tracker.input(&screen));

    // a command, its output, the next prompt, each mark before its text
    feed(&mut screen, &mut tracker, "ls\r\n", 2000);
    feed(&mut screen, &mut tracker, "\u{1b}]133;C\u{7}", 2001);
    feed(&mut screen, &mut tracker, "out\r\n", 2002);
    feed(
        &mut screen,
        &mut tracker,
        "\u{1b}]133;D;0\u{7}\u{1b}]133;A\u{7}\u{1b}]133;B\u{7}",
        2003,
    );
    assert!(
        !tracker.command_running(),
        "D said, however late it is settled"
    );
    assert_eq!(1, tracker.finished());
    feed(&mut screen, &mut tracker, "$ ", 2004);
    tracker.sync(&screen, 2100);

    let blocks = tracker.blocks(&screen);
    assert_eq!(2, blocks.len(), "{blocks:?}");
    assert_eq!("ls", command_of(&screen, &blocks[0]));
    assert_eq!("out", output_of(&screen, &blocks[0]));
    assert_eq!(Some(0), blocks[0].exit);
    assert_eq!((2, 2), (blocks[1].prompt_row, blocks[1].input_column));
    assert!(tracker.at_prompt());
}

#[test]
fn a_prompt_of_two_rows_is_learned_from_the_first_and_a_prompt_waits_for_its_end() {
    let mut screen = Terminal::new(30, 10);
    let mut tracker = BlockTracker::new();
    tracker.set_late_marks(true);
    let feed = |screen: &mut Terminal, tracker: &mut BlockTracker, text: &str, now: u64| {
        screen.feed_str(text);
        for e in screen.take_events() {
            tracker.track_with(&e, now, screen);
        }
    };
    // a banner first, a blank row, then a prompt of two rows (Git Bash's): path above, $ below
    feed(
        &mut screen,
        &mut tracker,
        "banner\r\n\r\n\u{1b}]133;A\u{7}",
        100,
    );
    feed(&mut screen, &mut tracker, "~/work\r\n$ ", 101);
    // the prompt alone does not settle for a second, its end mark has not come
    tracker.sync(&screen, 300);
    assert!(tracker.blocks(&screen).is_empty());
    feed(&mut screen, &mut tracker, "\u{1b}]133;B\u{7}", 301);
    tracker.sync(&screen, 400);
    let blocks = tracker.blocks(&screen);
    assert_eq!(1, blocks.len(), "{blocks:?}");
    assert_eq!(
        2, blocks[0].prompt_row,
        "the prompt starts on its first row, under the blank one"
    );
    assert_eq!((3, 2), (blocks[0].input_row, blocks[0].input_column));
}

#[test]
fn a_shell_that_never_says_a_mark_has_its_prompts_guessed_from_return() {
    let mut screen = Terminal::new(30, 10);
    let mut tracker = BlockTracker::new();
    screen.feed_str("$ ls");
    tracker.guess_prompt(&screen);
    screen.feed_str("\r\nout\r\n$ pwd");
    tracker.guess_prompt(&screen);
    tracker.guess_prompt(&screen);
    let blocks = tracker.blocks(&screen);
    assert_eq!(2, blocks.len(), "asked twice, still one block: {blocks:?}");
    assert!(blocks.iter().all(|b| b.guessed));
    assert_eq!((0, 1), (blocks[0].prompt_row, blocks[0].end_row));
    assert!(!tracker.marks_seen());

    // once the shell has said a mark, nothing is guessed
    tracker.track(&event(TerminalMarkKind::PromptStart, 4, 0));
    screen.feed_str("\r\nmore");
    tracker.guess_prompt(&screen);
    assert_eq!(3, tracker.len(), "no guessed prompt after the shell spoke");
}

#[test]
fn rows_erased_whole_lose_their_marks_and_the_prompt_they_were() {
    let mut screen = Terminal::new(20, 6);
    let mut tracker = BlockTracker::new();
    feed_all(
        &mut screen,
        &mut tracker,
        "\u{1b}]133;A\u{7}p1 \u{1b}]133;B\u{7}a\r\nout\r\n\u{1b}]133;A\u{7}p2 \u{1b}]133;B\u{7}",
    );
    assert_eq!(2, tracker.blocks(&screen).len());
    // the first prompt's row erased whole, as ConPTY clears a screen it draws again
    screen.feed_str("\u{1b}[1;1H\u{1b}[2K\u{1b}[3;4H");
    tracker.sync(&screen, 0);
    let blocks = tracker.blocks(&screen);
    assert_eq!(1, blocks.len(), "{blocks:?}");
    assert_eq!(2, blocks[0].prompt_row);
    let serial = tracker.serial();
    tracker.sync(&screen, 0);
    assert_eq!(serial, tracker.serial(), "nothing changed, nothing counted");

    // the last prompt forgotten is not the one a D goes to: cls itself puts no bar on the blank row it was typed at
    let mut tracker = BlockTracker::new();
    tracker.track(&event(TerminalMarkKind::PromptStart, 0, 0));
    tracker.track(&event(TerminalMarkKind::PromptStart, 2, 0));
    tracker.forget_rows(2, 3);
    tracker.track(&event(TerminalMarkKind::CommandFinished(Some(1)), 3, 0));
    let blocks = tracker.blocks(&Terminal::new(10, 6));
    assert_eq!(1, blocks.len());
    assert_eq!(None, blocks[0].exit);
}

#[test]
fn a_screen_cleared_from_the_top_ends_the_block_above_it() {
    let mut screen = Terminal::new(20, 8);
    screen.feed_str("p1 a\r\nout\r\nout2\r\n\r\n\r\nmore");
    let mut tracker = BlockTracker::new();
    tracker.track(&event(TerminalMarkKind::PromptStart, 0, 0));
    tracker.track(&event(TerminalMarkKind::CommandStart, 0, 3));
    let open = tracker.blocks(&screen);
    assert_eq!(1, open.len());
    assert_eq!(5, open[0].end_row, "to the last row with anything on it");

    tracker.mark_cleared(3);
    let ended = tracker.blocks(&screen);
    assert_eq!(1, ended.len(), "{ended:?}");
    assert_eq!(2, ended[0].end_row, "ended on the row above the clear");
}

#[test]
fn marks_follow_the_rows_when_they_move_and_go_when_their_row_does() {
    let mut tracker = BlockTracker::new();
    tracker.track(&event(TerminalMarkKind::PromptStart, 0, 0));
    tracker.track(&event(TerminalMarkKind::CommandStart, 0, 2));
    tracker.track(&event(TerminalMarkKind::PromptStart, 2, 0));
    assert_eq!(2, tracker.len());
    let before = tracker.serial();
    tracker.relocate(|row, column| {
        if row == 2 {
            None
        } else {
            Some((row + 1, column + 1))
        }
    });
    assert!(tracker.serial() > before);
    assert_eq!(1, tracker.len());
    let blocks = tracker.blocks(&Terminal::new(20, 6));
    assert_eq!(1, blocks.len());
    assert_eq!(
        (1, 1, 3),
        (
            blocks[0].prompt_row,
            blocks[0].input_row,
            blocks[0].input_column
        )
    );

    // two rows that became one have their marks joined, the first's input kept
    let mut joined = BlockTracker::new();
    joined.track(&event(TerminalMarkKind::PromptStart, 0, 0));
    joined.track(&event(TerminalMarkKind::CommandStart, 1, 4));
    joined.relocate(|_, column| Some((5, column)));
    assert_eq!(1, joined.len());
    let blocks = joined.blocks(&Terminal::new(20, 8));
    assert_eq!(
        (5, 5, 4),
        (
            blocks[0].prompt_row,
            blocks[0].input_row,
            blocks[0].input_column
        )
    );
    assert!(!joined.is_empty());
}

#[test]
fn the_marks_kept_are_bounded_and_a_reset_forgets_them() {
    let mut tracker = BlockTracker::new();
    for row in 0..=MOST_MARKS as u64 {
        tracker.track(&event(TerminalMarkKind::PromptStart, row, 0));
    }
    assert_eq!(
        MOST_MARKS + 1 - MOST_MARKS / 4,
        tracker.len(),
        "a quarter of the oldest went"
    );
    tracker.set_late_marks(true);
    tracker.clear();
    assert!(tracker.is_empty() && !tracker.marks_seen());
    assert!(tracker.late_marks(), "the setting is not a mark");
}

#[test]
fn a_command_and_its_output_are_what_the_cells_say_wide_letters_and_combining_marks_too() {
    let mut screen = Terminal::new(24, 8);
    let mut tracker = BlockTracker::new();
    feed_all(
        &mut screen,
        &mut tracker,
        "\u{1b}]133;A\u{7}$ \u{1b}]133;B\u{7}echo \u{65e5}\u{672c}\u{8a9e} e\u{301}\r\n\u{65e5}\u{672c} \u{f1}\r\n\u{1b}]133;A\u{7}$ ",
    );
    let blocks = tracker.blocks(&screen);
    assert_eq!(2, blocks.len(), "{blocks:?}");
    assert_eq!(
        "echo \u{65e5}\u{672c}\u{8a9e} e\u{301}",
        command_of(&screen, &blocks[0])
    );
    assert_eq!("\u{65e5}\u{672c} \u{f1}", output_of(&screen, &blocks[0]));
}
