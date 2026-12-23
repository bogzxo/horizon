//! The terminal plugin host over real panes: tabs of `TerminalSplits` holding `TerminalWidget`s over the VT emulator, the
//! terminal settings in a settings file on disk, and an application whose services are recorded. Each test says what a
//! plugin's call did to a pane, a file or the strip, or why it was refused.
#![cfg(feature = "terminal-hidl")]

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_hidl::Value;
use horizon_terminal::hidl::{HostError, TerminalHostOptions};
use horizon_terminal::profiles::{ProfileSet, TerminalProfile};
use horizon_ui::settings::{FileSectionSource, SettingKind, UiSetting};
use horizon_ui::terminal_widget::TerminalWidget;
use horizon_ui::terminal_widget::plugin_host::{
    SettingsBridge, TerminalHostServices, TerminalPluginHost, TuiRequest,
};
use horizon_ui::{EventCtx, Widget};

fn s(text: &str) -> Value {
    Value::String(text.to_owned())
}

fn n(number: f64) -> Value {
    Value::Number(number)
}

/// What the application was asked, shared with the test since the host owns the services.
#[derive(Default)]
struct Log {
    opened: Vec<(PathBuf, usize)>,
    said: Vec<String>,
    notified: Vec<(String, bool)>,
    asked: Vec<(u64, String, Vec<String>)>,
    copied: Vec<String>,
    made: Vec<(Option<String>, Option<String>)>,
}

struct Services {
    log: Rc<RefCell<Log>>,
    /// Whether it has an editor, lists and a status bar.
    ui: bool,
}

impl TerminalHostServices for Services {
    fn new_pane(
        &mut self,
        profile: Option<&TerminalProfile>,
        folder: Option<&str>,
    ) -> Result<TerminalWidget, horizon_terminal::hidl::HostError> {
        self.log
            .borrow_mut()
            .made
            .push((profile.map(|p| p.id.clone()), folder.map(str::to_owned)));
        Ok(TerminalWidget::new(40, 6))
    }

    fn open_file(&mut self, path: &Path, line: usize) -> Result<(), HostError> {
        if !self.ui {
            return Err(HostError::unsupported("this program has no editor"));
        }
        self.log
            .borrow_mut()
            .opened
            .push((path.to_path_buf(), line));
        Ok(())
    }

    fn choose(
        &mut self,
        id: u64,
        title: &str,
        _message: &str,
        items: &[String],
    ) -> Result<(), HostError> {
        if !self.ui {
            return Err(HostError::unsupported("this program shows no lists"));
        }
        self.log
            .borrow_mut()
            .asked
            .push((id, title.to_owned(), items.to_vec()));
        Ok(())
    }

    fn copy_text(&mut self, text: &str) -> Result<(), HostError> {
        self.log.borrow_mut().copied.push(text.to_owned());
        Ok(())
    }

    fn say(&mut self, text: &str) -> Result<(), HostError> {
        if !self.ui {
            return Err(HostError::unsupported("no status bar"));
        }
        self.log.borrow_mut().said.push(text.to_owned());
        Ok(())
    }

    fn notify(&mut self, text: &str, error: bool) -> Result<(), HostError> {
        if !self.ui {
            return Err(HostError::unsupported("no cards"));
        }
        self.log
            .borrow_mut()
            .notified
            .push((text.to_owned(), error));
        Ok(())
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "horizon-ui-plugin-host-{name}-{}",
        std::process::id()
    ));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The terminal's settings as a section of a file on disk.
fn terminal_settings(file: &Path) -> SettingsBridge {
    let settings = vec![
        UiSetting::new(
            "highlight_output",
            "Highlight output",
            SettingKind::Flag,
            "Colours what programs write.",
        ),
        UiSetting::new(
            "cursor",
            "Cursor",
            SettingKind::Choice,
            "The shape of the cursor.",
        )
        .choices(["block", "bar", "underline"]),
        UiSetting::new(
            "text_scale",
            "Text size",
            SettingKind::Number,
            "How big the text is.",
        )
        .range(0.08, 0.5),
        UiSetting::new(
            "features",
            "Features",
            SettingKind::Flags,
            "Which extras are on.",
        )
        .choices(["ghost", "blocks", "links"]),
        UiSetting::new(
            "profile",
            "Shell",
            SettingKind::Text,
            "The shell a new tab opens.",
        ),
        UiSetting::new(
            "token",
            "Token",
            SettingKind::Secret,
            "Not for a program to show.",
        ),
    ];
    let usual = vec![
        ("highlight_output".to_owned(), Value::Bool(true)),
        ("cursor".to_owned(), s("block")),
        ("text_scale".to_owned(), n(0.16)),
        ("features".to_owned(), Value::Array(vec![s("ghost")])),
        ("profile".to_owned(), s("pwsh")),
    ];
    SettingsBridge::over(FileSectionSource::new(
        Some(file.to_path_buf()),
        "terminal",
        settings,
        usual,
    ))
}

struct Host {
    host: TerminalPluginHost,
    log: Rc<RefCell<Log>>,
    dir: PathBuf,
}

fn host_with(name: &str, ui: bool, options: impl FnOnce(&mut TerminalHostOptions, &Path)) -> Host {
    let dir = scratch(name);
    let log = Rc::new(RefCell::new(Log::default()));
    let mut profiles = ProfileSet::new();
    profiles.add(TerminalProfile::new("PowerShell", "pwsh").with_id("pwsh"));
    profiles.add(TerminalProfile::new("Bash", "bash").with_id("bash"));
    let mut opts = TerminalHostOptions {
        name: "horizon-test".to_owned(),
        version: "9.9".to_owned(),
        ..Default::default()
    };
    options(&mut opts, &dir);
    let host = TerminalPluginHost::new(
        opts,
        terminal_settings(&dir.join("settings.hor")),
        profiles,
        Box::new(Services {
            log: Rc::clone(&log),
            ui,
        }),
    );
    Host { host, log, dir }
}

fn host(name: &str) -> Host {
    host_with(name, true, |_, _| {})
}

impl Host {
    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, HostError> {
        self.host.call("", member, args)
    }

    fn ok(&mut self, member: &str, args: &[Value]) -> Value {
        self.call(member, args)
            .unwrap_or_else(|e| panic!("{member} failed: {e:?}"))
    }

    fn pane(&mut self) -> &mut TerminalWidget {
        let tab = self.host.tabs_mut().current_mut().expect("a tab");
        tab.splits_mut().active_pane_mut().expect("a pane")
    }

    /// Runs the layout the application runs every frame, so panes have somewhere to be and neighbours can be found.
    fn settle(&mut self) {
        let bounds = Rect::new(0., 0., 640., 320.);
        let mut ctx = EventCtx::new(bounds, bounds, true, false, false, true, Font::mono());
        for tab in self.host.tabs_mut().tabs_mut() {
            for _ in 0..3 {
                tab.splits_mut().tick(&mut ctx, 0.01);
            }
        }
    }

    fn start(&mut self) {
        self.host.open_tab(Some("pwsh"), None).unwrap();
        for tab in self.host.tabs_mut().tabs_mut() {
            tab.splits_mut().set_animated(false);
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

// ----- Tabs, panes and the focused terminal are the real ones ------------------------------------------------------------

#[test]
fn a_plugin_opens_tabs_of_real_panes_and_writes_and_feeds_the_one_in_focus() {
    let mut h = host("tabs");
    h.start();
    assert_eq!(h.ok("new_tab", &[s("bash"), s("C:/src")]), n(1.0));
    assert_eq!(
        h.ok("tabs", &[]),
        Value::Array(vec![s("PowerShell"), s("Bash")])
    );
    assert_eq!(
        h.log.borrow().made.last().unwrap(),
        &(Some("bash".to_owned()), Some("C:/src".to_owned()))
    );
    assert_eq!(h.ok("current_profile", &[]), s("bash"));

    h.ok("feed", &[s("hello \u{1b}[31mred\u{1b}[0m\r\nsecond line")]);
    let Value::String(screen) = h.ok("screen", &[]) else {
        panic!()
    };
    assert_eq!(screen, "hello red\nsecond line");
    h.ok("write", &[s("ls")]);
    h.ok("send", &[s("pwd")]);
    assert_eq!(h.pane().take_input(), b"lspwd\r");

    h.ok("select_tab", &[n(0.0)]);
    assert!(
        h.pane().take_input().is_empty(),
        "the other tab's pane was not typed into"
    );
    let Value::String(first) = h.ok("screen", &[]) else {
        panic!()
    };
    assert_eq!(first, "");
    assert_eq!(h.ok("columns", &[]), n(40.0));
    assert_eq!(h.ok("rows", &[]), n(6.0));

    h.ok("rename_tab", &[s("work")]);
    assert_eq!(h.ok("tabs", &[]), Value::Array(vec![s("work"), s("Bash")]));
    h.ok("move_tab", &[n(1.0)]);
    assert_eq!(h.ok("tabs", &[]), Value::Array(vec![s("Bash"), s("work")]));
    h.ok("close_tab", &[n(0.0)]);
    assert_eq!(h.ok("tabs", &[]), Value::Array(vec![s("work")]));
}

#[test]
fn what_a_program_titled_its_terminal_is_what_the_tab_and_the_pane_are_called() {
    let mut h = host("title");
    h.start();
    h.ok("feed", &[s("\u{1b}]0;compiling\u{7}")]);
    assert_eq!(h.ok("title", &[]), s("compiling"));
    assert_eq!(h.ok("tabs", &[]), Value::Array(vec![s("compiling")]));
    assert_eq!(h.ok("pane_title", &[]), s("compiling"));
    h.ok("rename_pane", &[s("build")]);
    assert_eq!(h.ok("pane_title", &[]), s("build"));
}

#[test]
fn panes_are_split_focused_swapped_zoomed_and_closed_in_the_real_tree() {
    let mut h = host("panes");
    h.start();
    assert_eq!(h.ok("panes", &[]), n(1.0));
    assert_eq!(h.ok("split", &[s("right"), s("bash")]), Value::Bool(true));
    assert_eq!(h.ok("panes", &[]), n(2.0));
    assert_eq!(
        h.ok("current_profile", &[]),
        s("bash"),
        "the new pane has the keyboard"
    );
    h.settle();
    assert_eq!(h.ok("focus", &[s("left")]), Value::Bool(true));
    assert_eq!(
        h.ok("current_profile", &[]),
        s("pwsh"),
        "the first pane keeps the profile the tab was opened with"
    );
    assert_eq!(h.ok("focus", &[s("left")]), Value::Bool(false));
    assert_eq!(h.ok("swap_pane", &[s("right")]), Value::Bool(true));
    h.ok("zoom_pane", &[]);
    assert!(h.host.tabs().current().unwrap().splits().zoomed().is_some());
    h.ok("zoom_pane", &[]);
    assert!(h.host.tabs().current().unwrap().splits().zoomed().is_none());
    assert_eq!(h.ok("split", &[s("down")]), Value::Bool(true));
    h.settle();
    assert_eq!(h.ok("panes", &[]), n(3.0));
    h.ok("close_pane", &[]);
    h.ok("close_pane", &[]);
    assert_eq!(h.ok("panes", &[]), n(1.0));
    h.ok("close_pane", &[]);
    assert!(
        h.host.tabs().is_empty(),
        "the last pane of a tab closes the tab"
    );
    assert!(matches!(
        h.call("focus", &[s("up")]).unwrap(),
        Value::Bool(false)
    ));
    assert!(matches!(
        h.call("write", &[s("x")]).unwrap_err(),
        HostError::NeedsFocusedView(_)
    ));
}

#[test]
fn the_selection_of_the_real_pane_is_read_and_copied_through_the_application() {
    let mut h = host("selection");
    h.start();
    h.ok("feed", &[s("copy me")]);
    assert_eq!(h.ok("selection", &[]), s(""));
    h.ok("copy", &[]);
    assert!(
        h.log.borrow().copied.is_empty(),
        "nothing selected, nothing copied"
    );
    h.pane().select((0, 0), (6, 0));
    assert_eq!(h.ok("selection", &[]), s("copy me"));
    h.ok("copy", &[]);
    assert_eq!(h.log.borrow().copied, ["copy me"]);
}

#[test]
fn broadcast_turns_what_the_application_types_into_every_pane_of_the_tab() {
    let mut h = host("broadcast");
    h.start();
    h.ok("split", &[]);
    h.host.tabs_mut().type_text("one");
    assert_eq!(h.pane().take_input(), b"one");
    assert_eq!(h.ok("broadcast", &[]), Value::Bool(true));
    // Through the host, which also passes on what the pane with the keyboard reports
    h.host.type_text("all");
    let tab = h.host.tabs_mut().current_mut().unwrap();
    let panes = tab.splits().panes();
    assert_eq!(panes.len(), 2);
    for id in panes {
        assert_eq!(tab.splits_mut().pane_mut(id).unwrap().take_input(), b"all");
    }
    assert_eq!(h.ok("broadcast", &[]), Value::Bool(false));
}

// ----- Commands of a shell as blocks, navigation and search ----------------------------------------------------------

const TWO_COMMANDS: &str = "\u{1b}]133;A\u{7}$ \u{1b}]133;B\u{7}echo hi\r\n\u{1b}]133;C\u{7}hi\r\n\u{1b}]133;D;0\u{7}\
\u{1b}]133;A\u{7}$ \u{1b}]133;B\u{7}false\r\n\u{1b}]133;C\u{7}\u{1b}]133;D;1\u{7}\u{1b}]133;A\u{7}$ \u{1b}]133;B\u{7}";

#[test]
fn the_commands_the_shell_marked_are_listed_and_their_output_is_read_and_copied() {
    let mut h = host("blocks");
    h.start();
    h.ok("feed", &[s(TWO_COMMANDS)]);
    let Value::Array(blocks) = h.ok("blocks", &[]) else {
        panic!()
    };
    assert!(blocks.len() >= 2, "{blocks:?}");
    assert_eq!(blocks[0].get("command"), Some(&s("echo hi")));
    assert_eq!(blocks[0].get("exit"), Some(&n(0.0)));
    assert_eq!(blocks[1].get("command"), Some(&s("false")));
    assert_eq!(blocks[1].get("exit"), Some(&n(1.0)));
    assert_eq!(h.ok("output_of", &[n(0.0)]), s("hi"));

    h.ok("select_output", &[]);
    h.ok("copy_output", &[]);
    assert!(h.log.borrow().copied.len() <= 1);
}

#[test]
fn what_is_typed_at_the_prompt_is_known_from_the_marks_and_put_on_prompt_replaces_it() {
    let mut h = host("prompt");
    h.start();
    h.ok("feed", &[s(TWO_COMMANDS)]);
    h.ok("feed", &[s("half typed")]);
    h.pane().take_input();
    h.ok("put_on_prompt", &[s("git status")]);
    let sent = String::from_utf8(h.pane().take_input()).unwrap();
    assert_eq!(
        sent,
        format!("{}git status", "\u{7f}".repeat("half typed".len()))
    );
}

#[test]
fn a_shell_that_says_nothing_of_its_prompt_cannot_have_a_line_put_on_it() {
    let mut h = host("unmarked");
    h.start();
    h.ok("feed", &[s("$ typed")]);
    let error = h.call("put_on_prompt", &[s("x")]).unwrap_err();
    assert!(matches!(error, HostError::Unsupported(_)), "{error:?}");
    assert!(h.pane().take_input().is_empty(), "nothing was sent");
    assert_eq!(h.ok("blocks", &[]), Value::Array(vec![]));
}

#[test]
fn scrolling_and_finding_move_the_real_pane() {
    let mut h = host("scroll");
    h.start();
    let mut text = String::new();
    for row in 0..30 {
        text.push_str(&format!("line {row} needle\r\n"));
    }
    h.ok("feed", &[s(&text)]);
    assert_eq!(h.pane().scrolled(), 0);
    h.ok("scroll", &[n(5.0)]);
    assert_eq!(h.pane().scrolled(), 5);
    h.ok("scroll", &[s("top")]);
    assert!(h.pane().scrolled() > 5);
    h.ok("scroll", &[s("bottom")]);
    assert_eq!(h.pane().scrolled(), 0);

    h.ok("find", &[s("needle")]);
    assert_eq!(h.pane().finding(), "needle");
    assert_eq!(h.pane().find_matches().len(), 30);
    assert!(
        h.log
            .borrow()
            .said
            .last()
            .unwrap()
            .starts_with("30 of needle")
    );
    h.ok("find_clear", &[]);
    assert!(h.pane().find_matches().is_empty());
}

// ----- Settings: the real source, on disk ----------------------------------------------------------------------------------

#[test]
fn a_setting_a_plugin_sets_is_checked_against_the_setting_and_written_to_the_file() {
    let mut h = host("settings");
    h.start();
    assert_eq!(h.ok("setting", &[s("text_scale")]), n(0.16));
    h.ok("set_setting", &[s("cursor"), s("bar")]);
    h.ok("set_setting", &[s("text_scale"), n(9.0)]);
    assert_eq!(
        h.ok("setting", &[s("text_scale")]),
        n(0.5),
        "kept as the setting keeps it, within its range"
    );
    let file = std::fs::read_to_string(h.dir.join("settings.hor")).unwrap();
    assert!(file.contains("cursor") && file.contains("bar"), "{file}");

    assert!(matches!(
        h.call("set_setting", &[s("cursor"), s("triangle")])
            .unwrap_err(),
        HostError::BadArguments(_)
    ));
    assert!(matches!(
        h.call("set_setting", &[s("flux"), n(1.0)]).unwrap_err(),
        HostError::BadArguments(_)
    ));
    assert!(matches!(
        h.call("setting", &[s("flux")]).unwrap_err(),
        HostError::BadArguments(_)
    ));
    assert_eq!(
        h.ok("setting", &[s("cursor")]),
        s("bar"),
        "a refused change left it alone"
    );
}

#[test]
fn the_default_profile_is_kept_in_the_settings_file() {
    let mut h = host("profile");
    h.start();
    assert_eq!(h.ok("default_profile", &[s("bash")]), s("bash"));
    assert_eq!(h.ok("setting", &[s("profile")]), s("bash"));
    assert!(
        std::fs::read_to_string(h.dir.join("settings.hor"))
            .unwrap()
            .contains("bash")
    );
    h.ok("new_tab", &[]);
    assert_eq!(h.ok("current_profile", &[]), s("bash"));
}

#[test]
fn the_settings_program_shows_the_real_settings_and_a_change_it_makes_is_the_files() {
    let mut h = host("tui-settings");
    h.start();
    let bridge = h.host.settings().clone();
    let form = bridge.form().expect("a form");
    let keys: Vec<&str> = form.fields.iter().map(|f| f.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "highlight_output",
            "cursor",
            "text_scale",
            "features",
            "profile"
        ],
        "a secret has no field"
    );
    let kinds: Vec<&str> = form.fields.iter().map(|f| f.kind.as_str()).collect();
    assert_eq!(kinds, ["flag", "choice", "number", "flags", "text"]);
    assert_eq!(form.fields[1].choices, ["block", "bar", "underline"]);
    assert!(
        form.values.contains(&("features".to_owned(), s("ghost"))),
        "flags as the text a | b"
    );

    // The program is started by a plugin and drives the same source
    assert_eq!(h.ok("tui", &[s("settings")]), Value::Bool(true));
    assert_eq!(
        h.ok("tabs", &[]),
        Value::Array(vec![s("PowerShell"), s("settings")])
    );
    let Value::String(screen) = h.ok("screen", &[]) else {
        panic!()
    };
    assert!(screen.contains("Highlight output"), "{screen}");
    // Enter on the first field flips the flag
    h.pane().type_text("\r");
    assert_eq!(
        horizon_terminal::hidl::HostSettings::get(&bridge, "highlight_output"),
        Some(Value::Bool(false))
    );
    assert!(
        std::fs::read_to_string(h.dir.join("settings.hor"))
            .unwrap()
            .contains("highlight_output")
    );
    let Value::String(after) = h.ok("screen", &[]) else {
        panic!()
    };
    assert!(
        after.contains("is false now") || after.contains("no"),
        "{after}"
    );
}

#[test]
fn the_settings_program_is_refused_what_the_settings_refuse() {
    let h = host("tui-refuse");
    let bridge = h.host.settings().clone();
    assert!(bridge.change_from_program("features", &s("blocks | links")));
    assert_eq!(
        horizon_terminal::hidl::HostSettings::get(&bridge, "features"),
        Some(Value::Array(vec![s("blocks"), s("links")]))
    );
    assert!(!bridge.change_from_program("features", &s("blocks | nothing")));
    assert!(!bridge.change_from_program("cursor", &s("triangle")));
    assert!(!bridge.change_from_program("flux", &s("x")));
    assert!(
        !bridge.change_from_program("token", &s("secret")),
        "a secret is not the program's to set"
    );
    assert!(!bridge.change_from_program("highlight_output", &s("maybe")));
    assert_eq!(
        horizon_terminal::hidl::HostSettings::get(&bridge, "cursor"),
        Some(s("block"))
    );
}

// ----- Programs with a screen of their own ----------------------------------------------------------------------------------

const REQUESTING: &str = "
let program = { name: \"Asks\" }
func on_start(tui) {
  tui.say(\"hello from the program\")
  tui.type(\"typed by the program\")
  tui.open(tui.join(tui.folder(), \"inside.txt\"), 3)
  tui.open(\"C:/Windows/win.ini\", 1)
}
func on_key(tui, key) { tui.exit(0) }
func draw(tui) { tui.clear() }
";

#[test]
fn what_a_program_of_the_users_asks_is_carried_out_inside_the_places_a_plugin_may_reach() {
    let mut h = host_with("tui-asks", true, |options, dir| {
        options.tui_folders = vec![dir.join("tui")];
        options.open_roots = vec![dir.join("work")];
    });
    std::fs::create_dir_all(h.dir.join("tui")).unwrap();
    std::fs::create_dir_all(h.dir.join("work")).unwrap();
    std::fs::write(h.dir.join("tui").join("asks.hor"), REQUESTING).unwrap();
    std::fs::write(h.dir.join("work").join("inside.txt"), "x").unwrap();
    h.start();
    h.ok("feed", &[s("\u{1b}]7;file:///localhost/placeholder\u{7}")]);

    assert_eq!(h.ok("tui", &[s("asks"), s("split")]), Value::Bool(true));
    assert_eq!(
        h.host.tabs().current().unwrap().splits().pane_count(),
        2,
        "in a split of the tab it was started from"
    );

    // What it asked is waiting for the application
    let served = h.host.serve_tui_requests();
    assert!(served >= 2, "{served}");
    let log = h.log.borrow();
    assert!(log.said.contains(&"hello from the program".to_owned()));
    assert!(
        log.said
            .iter()
            .any(|said| said.contains("win.ini") && said.contains("not a place")),
        "{:?}",
        log.said
    );
    assert!(
        log.opened
            .iter()
            .all(|(path, _)| !path.ends_with("win.ini")),
        "{:?}",
        log.opened
    );
    drop(log);
    // The text it typed went to the first pane, the shell it was started from
    let tab = h.host.tabs_mut().current_mut().unwrap();
    let first = tab.splits().panes()[0];
    assert_eq!(
        tab.splits_mut().pane_mut(first).unwrap().take_input(),
        b"typed by the program"
    );
}

#[test]
fn what_a_program_asked_is_not_typed_anywhere_once_the_tab_it_was_started_from_is_gone() {
    let mut h = host_with("tui-gone", true, |options, dir| {
        options.tui_folders = vec![dir.join("tui")]
    });
    std::fs::create_dir_all(h.dir.join("tui")).unwrap();
    std::fs::write(h.dir.join("tui").join("asks.hor"), REQUESTING).unwrap();
    h.start();
    h.ok("new_tab", &[s("bash")]);
    assert_eq!(h.ok("tui", &[s("asks"), s("split")]), Value::Bool(true));
    // The tab the program was started from closes before the application serves what it asked
    h.ok("close_tab", &[n(1.0)]);
    h.host.serve_tui_requests();
    for tab in h.host.tabs_mut().tabs_mut() {
        for id in tab.splits().panes() {
            assert!(
                tab.splits_mut()
                    .pane_mut(id)
                    .unwrap()
                    .take_input()
                    .is_empty(),
                "nothing is typed into another tab"
            );
        }
    }
    let log = h.log.borrow();
    assert!(
        log.notified
            .iter()
            .any(|(text, error)| *error && text.contains("is gone")),
        "the user is told: {:?}",
        log.notified
    );
}

#[test]
fn a_program_that_is_not_there_and_one_outside_the_folders_are_not_started() {
    let mut h = host_with("tui-denied", true, |options, dir| {
        options.tui_folders = vec![dir.join("tui")]
    });
    std::fs::create_dir_all(h.dir.join("tui")).unwrap();
    std::fs::write(h.dir.join("elsewhere.hor"), "let program = { name: \"x\" }").unwrap();
    h.start();
    assert_eq!(h.ok("tui", &[s("nothing")]), Value::Bool(false));
    let outside = h.dir.join("elsewhere.hor");
    assert!(matches!(
        h.call("tui", &[s(outside.to_str().unwrap())]).unwrap_err(),
        HostError::Denied(_)
    ));
    assert_eq!(h.host.tabs().len(), 1);
}

#[test]
fn a_program_lists_a_real_folder_inside_the_places_it_may_look_and_nothing_outside_them() {
    let mut h = host_with("tui-files", true, |options, dir| {
        options.tui_folders = vec![dir.join("tui")]
    });
    let tui = h.dir.join("tui");
    std::fs::create_dir_all(&tui).unwrap();
    std::fs::write(tui.join("data.txt"), "12345").unwrap();
    std::fs::create_dir_all(tui.join("sub")).unwrap();
    let inside = tui.to_string_lossy().replace('\\', "/");
    let outside = h.dir.to_string_lossy().replace('\\', "/");
    let program = format!(
        "let program = {{ name: \"Lister\" }}\nfunc on_start(tui) {{\n  let names = \"\"\n  for (let e in tui.files(\"{inside}\")) {{ names = names + e.name + (e.folder ? \"/\" : \"\") + \";\" }}\n  tui.say(\"inside \" + names)\n  tui.say(\"outside \" + tui.files(\"{outside}\").count)\n}}\nfunc on_key(tui, key) {{ tui.exit(0) }}\nfunc draw(tui) {{ tui.clear() }}\n"
    );
    std::fs::write(tui.join("lister.hor"), program).unwrap();
    h.start();
    assert_eq!(h.ok("tui", &[s("lister")]), Value::Bool(true));
    h.host.serve_tui_requests();
    let said = h.log.borrow().said.clone();
    let listing = said
        .iter()
        .find(|line| line.starts_with("inside "))
        .expect("what it listed");
    for name in ["data.txt;", "sub/;", "lister.hor;"] {
        assert!(listing.contains(name), "{listing}");
    }
    assert!(said.contains(&"outside 0".to_owned()), "{said:?}");
}

// ----- Plugins, their commands, hooks and what goes wrong with them ------------------------------------------------------------

#[test]
fn a_plugin_command_runs_in_the_frame_and_types_into_the_pane_in_focus() {
    let mut h = host("command");
    h.start();
    assert!(h.host.load_plugin_source(
        h.dir.join("plugins").join("hello"),
        "terminal.command(\"hello\", \"Hello\", func(t) { t.send(\"echo hello \" + t.host) }, \"Ctrl+Shift+H\")"
    ));
    assert!(h.host.core().commands().contains("hello"));
    assert_eq!(h.ok("run", &[s("hello")]), Value::Bool(true));
    assert!(h.pane().take_input().is_empty(), "not from inside the call");
    assert_eq!(h.host.update(0.016), 1);
    assert_eq!(h.pane().take_input(), b"echo hello horizon-test\r");
}

#[test]
fn hooks_and_ticks_reach_a_plugin_from_the_application() {
    let mut h = host("hooks");
    h.start();
    let source = "
func on_start(terminal) { terminal.say(\"up\") }
func on_line(terminal, line) { terminal.say(\"ran \" + line) }
func on_exit(terminal, code) { terminal.say(\"ended\") }
terminal.every_tick(func(t, seconds) { t.feed(\"t\") })
";
    assert!(
        h.host
            .load_plugin_source(h.dir.join("plugins").join("hooks"), source)
    );
    h.host.started();
    assert!(h.host.line_run("cargo build"));
    h.host.shell_exited(2);
    h.host.update(0.1);
    h.host.update(0.1);
    assert_eq!(h.log.borrow().said, ["up", "ran cargo build", "ended"]);
    let Value::String(screen) = h.ok("screen", &[]) else {
        panic!()
    };
    assert_eq!(screen, "tt");
    assert_eq!(h.ok("history", &[]), Value::Array(vec![s("cargo build")]));
}

#[test]
fn a_plugin_that_goes_wrong_is_switched_off_and_the_user_is_told() {
    let mut h = host("wrong");
    h.start();
    assert!(h.host.load_plugin_source(
        h.dir.join("plugins").join("bad"),
        "terminal.command(\"boom\", \"Boom\", func(t) { t.select_tab(40) })"
    ));
    h.ok("run", &[s("boom")]);
    h.host.update(0.0);
    assert!(!h.host.core().commands().contains("boom"));
    let notified = h.log.borrow().notified.clone();
    assert_eq!(notified.len(), 1);
    assert!(notified[0].1 && notified[0].0.contains("switched off"));
}

#[test]
fn a_plugin_in_a_folder_on_disk_is_loaded_and_may_open_only_its_own_files_and_the_listed_ones() {
    let mut h = host_with("plugin-files", true, |options, dir| {
        options.open_roots = vec![dir.join("work")]
    });
    std::fs::create_dir_all(h.dir.join("work")).unwrap();
    std::fs::write(h.dir.join("work").join("a.rs"), "x").unwrap();
    let folder = h.dir.join("plugins").join("opener");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("notes.txt"), "x").unwrap();
    std::fs::write(
        folder.join("plugin.hor"),
        "let plugin = { name: \"Opener\" }",
    )
    .unwrap();
    assert_eq!(h.host.load_plugins(&h.dir.join("plugins"), false), 1);
    h.start();

    let work = h.dir.join("work").join("a.rs");
    assert!(
        h.host
            .call("opener", "open", &[s("notes.txt"), n(2.0)])
            .is_ok()
    );
    assert!(
        h.host
            .call("opener", "open", &[s(work.to_str().unwrap())])
            .is_ok()
    );
    let outside = h.dir.join("settings.hor");
    assert!(matches!(
        h.host
            .call("opener", "open", &[s(outside.to_str().unwrap())])
            .unwrap_err(),
        HostError::Denied(_)
    ));
    assert!(matches!(
        h.host
            .call("opener", "open", &[s("../settings.hor")])
            .unwrap_err(),
        HostError::Denied(_)
    ));
    assert_eq!(h.log.borrow().opened.len(), 2);
}

#[test]
fn an_application_without_an_editor_or_lists_has_what_it_cannot_do_refused() {
    let mut h = host_with("bare", false, |_, _| {});
    h.start();
    assert!(matches!(
        h.call("choose", &[]).unwrap_err(),
        HostError::BadArguments(_)
    ));
    for member in ["palette", "open_settings", "keys", "plugins", "ask_rename"] {
        let args: &[Value] = &[];
        let error = h.call(member, args).unwrap_err();
        assert!(
            matches!(error, HostError::Unsupported(_) | HostError::Failed(_)),
            "{member}: {error:?}"
        );
    }
    assert!(matches!(
        h.call("zoom", &[n(1.0)]).unwrap_err(),
        HostError::Unsupported(_)
    ));
    // What it can't show it keeps for the application
    h.ok("say", &[s("hello")]);
    let kept = h.host.take_messages();
    assert!(kept.iter().any(|m| m.text == "hello"), "{kept:?}");
}

#[test]
fn output_rules_and_problem_matchers_a_plugin_adds_reach_every_pane() {
    let mut h = host("rules");
    h.start();
    h.ok("split", &[]);
    h.ok(
        "output_rule",
        &[s("ticket"), s("TICKET-\\d+"), s("magenta")],
    );
    h.ok(
        "problem_matcher",
        &[
            s("mine"),
            s("^(?<file>[\\w./]+):(?<line>\\d+): (?<message>.+)$"),
        ],
    );
    h.host.update(0.0);
    let tab = h.host.tabs_mut().current_mut().unwrap();
    for id in tab.splits().panes() {
        let pane = tab.splits_mut().pane_mut(id).unwrap();
        let rules = pane.output_highlighter_mut().expect("rules on the pane");
        assert!(rules.rules().iter().any(|rule| rule.name == "ticket"));
    }
    h.ok("feed", &[s("lib.x:12: it broke\r\n")]);
    let problems = h.host.take_problems();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].line, 12);
    assert_eq!(problems[0].message, "it broke");

    // The setting that turns the colours off leaves the panes' output as it was written
    h.ok("set_setting", &[s("highlight_output"), Value::Bool(false)]);
    h.host.update(0.0);
    let tab = h.host.tabs_mut().current_mut().unwrap();
    let id = tab.splits().panes()[0];
    assert!(
        tab.splits_mut()
            .pane_mut(id)
            .unwrap()
            .output_highlighter_mut()
            .is_none()
    );
}

#[test]
fn a_list_the_application_shows_is_answered_through_the_host() {
    let mut h = host("answer");
    h.start();
    h.host.line_run("cargo test");
    h.host.line_run("git status");
    h.ok("feed", &[s(TWO_COMMANDS)]);
    h.ok("history_search", &[]);
    let (id, title, items) = h.log.borrow().asked[0].clone();
    assert_eq!(title, "History");
    assert_eq!(items, ["git status", "cargo test"]);
    h.pane().take_input();
    assert!(h.host.answer_choice(id, Some(1)));
    let sent = String::from_utf8(h.pane().take_input()).unwrap();
    assert!(sent.ends_with("cargo test"), "{sent:?}");
    assert!(
        !h.host.answer_choice(id, Some(0)),
        "an answer is taken once"
    );
}

#[test]
fn the_requests_a_program_makes_are_a_public_type_an_application_can_match_on() {
    let request = TuiRequest::Say("x".to_owned());
    assert!(matches!(request, TuiRequest::Say(text) if text == "x"));
}
